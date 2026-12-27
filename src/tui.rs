//! The full-screen inbox. It shows conversations and changes them. To write, it runs `gmail` itself
//! in the terminal with the inbox out of the way, so writing works as it does on the command line.

use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState};
use ratatui::{DefaultTerminal, Frame};
use unicode_width::UnicodeWidthChar;

use crate::mail::{DRAFT, Mark, Message, STARRED, Summary, UNREAD, long_date, short_date, size};
use crate::mailbox::{Mailbox, Place};
use crate::store::{Account, Store};
use crate::{ask, auth, names};

/// How often to look for new mail.
const EVERY: Duration = Duration::from_secs(60);
const MAX: usize = 100;
/// From this width on, the message is next to the list.
const WIDE: u16 = 120;

const VIEWS: [(&str, &str); 7] = [
    ("Inbox", "in:inbox"),
    ("Starred", "is:starred"),
    ("Sent", "in:sent"),
    ("Drafts", "in:drafts"),
    ("All mail", ""),
    ("Spam", "in:spam"),
    ("Trash", "in:trash"),
];

const KEYS: &str = "↵ open  c write  r reply  e archive  # trash  s star  / search  tab next view  ? all keys  q quit";
const HELP: &str = "\
 ↑ ↓  j k      move, or scroll
 Enter         open
 Esc           back
 Tab           next view: Inbox, Starred, Sent...
 /             search, as in Gmail

 c             write a message
 r   a         reply, reply to all
 f             forward
 D             save attachments

 e             archive
 #             move to Trash
 i             move to the inbox
 !             report as spam
 s             star
 u             mark as read or unread
 l             add a label, or remove it with -name

 R             refresh
 A             next account
 q             quit";

/// Something for the thread that talks to Google.
enum Job {
    List(String),
    Open(String),
    Move(String, Place),
    Mark(String, Mark),
    Label(String, String, bool),
    Save(Vec<String>),
}

enum Done {
    Listed(String, Vec<Summary>),
    Opened(String, Vec<Message>),
    Changed(String),
    Failed(String),
}

/// A conversation in the list.
struct Conversation {
    /// Its newest message in this view.
    last: Summary,
    count: usize,
    is_unread: bool,
    is_starred: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Asking {
    Search,
    Label,
}

/// What to do after a key.
#[derive(Debug, PartialEq)]
enum Next {
    Stay,
    Quit,
    /// Run `gmail` with these arguments in the terminal.
    Run(Vec<String>),
    /// Go on with the next account.
    Switch,
}

struct App {
    account: String,
    jobs: Sender<Job>,
    done: Receiver<Done>,
    /// Jobs that are not done yet.
    waiting: usize,
    title: String,
    query: String,
    list: Vec<Conversation>,
    is_loaded: bool,
    state: TableState,
    looked: Instant,
    open: Option<Vec<Message>>,
    scroll: usize,
    /// Rows of the message that fit, and rows there are, as last drawn.
    page: (usize, usize),
    asking: Option<(Asking, String)>,
    help: bool,
    said: String,
}

pub fn run(store: &Store, mut account: Account) -> Result<()> {
    let mut terminal = ratatui::init();
    let result = loop {
        let mut app = App::start(store, &account);
        match app.run(&mut terminal) {
            Ok(false) => break Ok(()),
            Ok(true) => match next_account(store, &account) {
                Ok(next) => account = next,
                Err(e) => break Err(e),
            },
            Err(e) => break Err(e),
        }
    };
    ratatui::restore();
    result
}

fn next_account(store: &Store, account: &Account) -> Result<Account> {
    let all = store.accounts()?;
    let at = all.iter().position(|a| a.email == account.email);
    let next = at.map_or(0, |at| (at + 1) % all.len().max(1));
    all.into_iter().nth(next).context("you are not signed in")
}

/// Does the jobs in order, until nobody sends more.
fn work(store: &Store, account: &Account, jobs: &Receiver<Job>, done: &Sender<Done>) {
    let mut mailbox = None;
    for job in jobs {
        let result = (|| {
            let mailbox = match &mut mailbox {
                Some(mailbox) => mailbox,
                none => none.insert(Mailbox::open(store, account)?),
            };
            do_job(mailbox, job)
        })();
        let result = result.unwrap_or_else(|e| Done::Failed(format!("{e:#}")));
        if done.send(result).is_err() {
            return;
        }
    }
}

fn do_job(mailbox: &mut Mailbox, job: Job) -> Result<Done> {
    Ok(match job {
        Job::List(query) => {
            let list = mailbox.list(&query, MAX)?;
            Done::Listed(query, list)
        }
        Job::Open(id) => {
            let mut messages = Vec::new();
            for id in mailbox.conversation(&id)? {
                messages.push(mailbox.read(&id)?);
            }
            let unread: Vec<_> = messages
                .iter()
                .filter(|m| m.summary.has(UNREAD))
                .map(|m| m.summary.id.clone())
                .collect();
            if !unread.is_empty() {
                mailbox.mark(&unread, Mark::Read)?;
            }
            Done::Opened(id, messages)
        }
        Job::Move(id, place) => {
            let ids = mailbox.conversation(&id)?;
            mailbox.move_to(&ids, place)?;
            Done::Changed(
                match place {
                    Place::Inbox => "Moved to the inbox",
                    Place::Archive => "Archived",
                    Place::Spam => "Reported as spam",
                    Place::Trash => "Moved to Trash",
                }
                .to_owned(),
            )
        }
        Job::Mark(id, mark) => {
            // A star is on one message, and the rest is about all of them.
            let ids = match mark {
                Mark::Starred => vec![id],
                _ => mailbox.conversation(&id)?,
            };
            mailbox.mark(&ids, mark)?;
            Done::Changed(String::new())
        }
        Job::Label(id, label, on) => {
            let ids = mailbox.conversation(&id)?;
            mailbox.label(&ids, &label, on)?;
            Done::Changed(format!(
                "Label \"{label}\" {}",
                if on { "added" } else { "removed" }
            ))
        }
        Job::Save(ids) => {
            let folder = auth::downloads().context("there is no downloads folder")?;
            let mut saved = 0;
            for id in ids {
                for file in mailbox.read(&id)?.attachments {
                    file.save(&folder)?;
                    saved += 1;
                }
            }
            Done::Changed(match saved {
                0 => "No attachments to save".to_owned(),
                n => format!("Saved {n} file(s) in {}", folder.display()),
            })
        }
    })
}

fn group(list: Vec<Summary>) -> Vec<Conversation> {
    let mut groups: Vec<Conversation> = Vec::new();
    for message in list {
        let (is_unread, is_starred) = (message.has(UNREAD), message.has(STARRED));
        match groups.iter_mut().find(|g| g.last.thread == message.thread) {
            Some(group) => {
                group.count += 1;
                group.is_unread |= is_unread;
                group.is_starred |= is_starred;
            }
            None => groups.push(Conversation {
                last: message,
                count: 1,
                is_unread,
                is_starred,
            }),
        }
    }
    groups
}

impl App {
    fn new(account: &str, jobs: Sender<Job>, done: Receiver<Done>) -> Self {
        Self {
            account: account.to_owned(),
            jobs,
            done,
            waiting: 0,
            title: VIEWS[0].0.to_owned(),
            query: VIEWS[0].1.to_owned(),
            list: Vec::new(),
            is_loaded: false,
            state: TableState::new().with_selected(0),
            looked: Instant::now(),
            open: None,
            scroll: 0,
            page: (0, 0),
            asking: None,
            help: false,
            said: String::new(),
        }
    }

    fn start(store: &Store, account: &Account) -> Self {
        let (jobs, todo) = channel();
        let (result, done) = channel();
        let mut app = Self::new(&account.email, jobs, done);
        let (store, account) = (store.clone(), account.clone());
        thread::spawn(move || work(&store, &account, &todo, &result));
        app.refresh();
        app
    }

    /// Whether to go on with the next account, rather than quit.
    fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<bool> {
        loop {
            while let Ok(done) = self.done.try_recv() {
                self.take(done);
            }
            if self.looked.elapsed() >= EVERY && self.waiting == 0 {
                self.refresh();
            }
            terminal.draw(|frame| self.draw(frame))?;
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match self.on_key(key) {
                Next::Stay => {}
                Next::Quit => {
                    self.finish(terminal)?;
                    return Ok(false);
                }
                Next::Switch => {
                    self.finish(terminal)?;
                    return Ok(true);
                }
                Next::Run(args) => self.gmail(terminal, &args)?,
            }
        }
    }

    /// Waits for changes that are on their way, so that none is lost.
    fn finish(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let began = Instant::now();
        self.said = "Finishing...".to_owned();
        terminal.draw(|frame| self.draw(frame))?;
        while self.waiting > 0 && began.elapsed() < Duration::from_secs(10) {
            match self.done.recv_timeout(Duration::from_secs(10)) {
                Ok(_) => self.waiting -= 1,
                Err(_) => break,
            }
        }
        Ok(())
    }

    /// Runs `gmail` in the terminal with the inbox out of the way, then comes back.
    fn gmail(&mut self, terminal: &mut DefaultTerminal, args: &[String]) -> Result<()> {
        ratatui::restore();
        let done = std::env::current_exe().and_then(|own| {
            Command::new(own)
                .args(["--account", &self.account])
                .args(args)
                .status()
        });
        let failed = !matches!(&done, Ok(status) if status.success());
        if let Err(e) = done {
            eprintln!("{e}");
        }
        if failed {
            let _ = ask("\nPress Enter to go back to the inbox: ");
        }
        *terminal = ratatui::init();
        self.refresh();
        Ok(())
    }

    fn send(&mut self, job: Job) {
        // The other side only ends when this one does, or when it crashed.
        if self.jobs.send(job).is_ok() {
            self.waiting += 1;
        } else {
            self.said = "Something broke. Close the inbox and open it again".to_owned();
        }
    }

    fn refresh(&mut self) {
        self.looked = Instant::now();
        self.send(Job::List(self.query.clone()));
    }

    fn view(&mut self, title: &str, query: &str) {
        (self.title, self.query) = (title.to_owned(), query.to_owned());
        self.list.clear();
        self.state.select(Some(0));
        self.is_loaded = false;
        self.open = None;
        self.refresh();
    }

    fn take(&mut self, done: Done) {
        self.waiting = self.waiting.saturating_sub(1);
        match done {
            // Not if the user went somewhere else in the meantime, or a change is on its way.
            Done::Listed(query, list) if query == self.query && self.waiting == 0 => {
                let selected = self.selected().map(|c| c.last.thread.clone());
                self.list = group(list);
                self.is_loaded = true;
                let at = selected.and_then(|t| self.list.iter().position(|c| c.last.thread == t));
                let last = self.list.len().saturating_sub(1);
                let at = at.unwrap_or_else(|| self.state.selected().unwrap_or(0).min(last));
                self.state.select(Some(at));
            }
            Done::Listed(..) => {}
            Done::Opened(id, messages) => {
                if self.selected().is_some_and(|c| c.last.id == id) {
                    if let Some(at) = self.state.selected() {
                        self.list[at].is_unread = false;
                    }
                    self.open = Some(messages);
                    self.scroll = 0;
                    self.said.clear();
                }
            }
            Done::Changed(said) => {
                self.said = said;
                self.refresh();
            }
            Done::Failed(why) => {
                self.said = why;
                self.is_loaded = true;
                // What was shown as done was not.
                self.looked = Instant::now();
            }
        }
    }

    fn selected(&self) -> Option<&Conversation> {
        self.list.get(self.state.selected()?)
    }

    /// The message that a reply answers.
    fn current(&self) -> Option<String> {
        match &self.open {
            Some(messages) => {
                let newest = messages.iter().rev().find(|m| !m.summary.has(DRAFT));
                newest.or(messages.last()).map(|m| m.summary.id.clone())
            }
            None => self.selected().map(|c| c.last.id.clone()),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Next {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return if key.code == KeyCode::Char('c') {
                Next::Quit
            } else {
                Next::Stay
            };
        }
        if self.asking.is_some() {
            self.on_answer(key.code);
            return Next::Stay;
        }
        if self.help {
            self.help = false;
            return Next::Stay;
        }
        self.said.clear();
        match key.code {
            KeyCode::Char('q') => return Next::Quit,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Left if self.open.is_some() => {
                self.open = None;
            }
            KeyCode::Esc if self.query != VIEWS[0].1 => self.view(VIEWS[0].0, VIEWS[0].1),
            KeyCode::Tab | KeyCode::BackTab => {
                let at = VIEWS.iter().position(|(title, _)| *title == self.title);
                let step = if key.code == KeyCode::Tab {
                    1
                } else {
                    VIEWS.len() - 1
                };
                let (title, query) = VIEWS[at.map_or(0, |at| (at + step) % VIEWS.len())];
                self.view(title, query);
            }
            KeyCode::Char('/') => self.asking = Some((Asking::Search, String::new())),
            KeyCode::Char('R') => {
                self.said = "Looking for new mail...".to_owned();
                self.refresh();
            }
            KeyCode::Char('A') => return Next::Switch,
            KeyCode::Char('c') => return Next::Run(vec!["send".to_owned()]),
            code => {
                if self.move_around(code) {
                    return Next::Stay;
                }
                return self.on_message_key(code);
            }
        }
        Next::Stay
    }

    /// Keys that move through the list or the open message.
    fn move_around(&mut self, code: KeyCode) -> bool {
        let page = self.page.0.max(2) - 1;
        if self.open.is_some() {
            let last = self.page.1.saturating_sub(self.page.0);
            self.scroll = match code {
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Enter => self.scroll + 1,
                KeyCode::Up | KeyCode::Char('k') => self.scroll.saturating_sub(1),
                KeyCode::PageDown | KeyCode::Char(' ') => self.scroll + page,
                KeyCode::PageUp => self.scroll.saturating_sub(page),
                KeyCode::Home => 0,
                KeyCode::End => last,
                _ => return false,
            }
            .min(last);
            return true;
        }
        let last = self.list.len().saturating_sub(1);
        let at = self.state.selected().unwrap_or(0);
        let at = match code {
            KeyCode::Down | KeyCode::Char('j') => at + 1,
            KeyCode::Up | KeyCode::Char('k') => at.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => at + 10,
            KeyCode::PageUp => at.saturating_sub(10),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        };
        self.state.select(Some(at.min(last)));
        true
    }

    /// Keys for the selected conversation.
    fn on_message_key(&mut self, code: KeyCode) -> Next {
        let Some(selected) = self.selected() else {
            return Next::Stay;
        };
        let id = selected.last.id.clone();
        let (is_draft, is_unread, is_starred) = (
            selected.last.has(DRAFT),
            selected.is_unread,
            selected.is_starred,
        );
        let current = self.current().unwrap_or_else(|| id.clone());
        let run = |args: &[&str]| Next::Run(args.iter().map(|a| (*a).to_owned()).collect());
        match code {
            KeyCode::Enter | KeyCode::Right if is_draft => return run(&["drafts", "edit", &id]),
            KeyCode::Enter | KeyCode::Right => {
                self.said = "Opening...".to_owned();
                self.send(Job::Open(id));
            }
            KeyCode::Char('r') => return run(&["reply", &current]),
            KeyCode::Char('a') => return run(&["reply", "--all", &current]),
            KeyCode::Char('f') => return run(&["forward", &current]),
            KeyCode::Char('e') => self.take_away(Place::Archive, "in:inbox"),
            KeyCode::Char('#') | KeyCode::Delete => self.take_away(Place::Trash, ""),
            KeyCode::Char('!') => self.take_away(Place::Spam, ""),
            KeyCode::Char('i') => self.take_away(Place::Inbox, "in:"),
            KeyCode::Char('s') => {
                let mark = if is_starred {
                    Mark::Unstarred
                } else {
                    Mark::Starred
                };
                self.update(|c| c.is_starred = !is_starred);
                self.send(Job::Mark(id, mark));
            }
            KeyCode::Char('u') => {
                let mark = if is_unread { Mark::Read } else { Mark::Unread };
                self.update(|c| c.is_unread = !is_unread);
                self.open = None;
                self.send(Job::Mark(id, mark));
            }
            KeyCode::Char('l') => self.asking = Some((Asking::Label, String::new())),
            KeyCode::Char('D') => {
                self.said = "Saving attachments...".to_owned();
                let ids = match &self.open {
                    Some(messages) => messages.iter().map(|m| m.summary.id.clone()).collect(),
                    None => vec![id],
                };
                self.send(Job::Save(ids));
            }
            _ => {}
        }
        Next::Stay
    }

    fn update(&mut self, change: impl FnOnce(&mut Conversation)) {
        if let Some(conversation) = self.state.selected().and_then(|at| self.list.get_mut(at)) {
            change(conversation);
        }
    }

    /// Moves the conversation. It leaves the list at once in the views that start with `gone_from`.
    fn take_away(&mut self, place: Place, gone_from: &str) {
        let Some(at) = self.state.selected().filter(|at| *at < self.list.len()) else {
            return;
        };
        let id = self.list[at].last.id.clone();
        let stays = place == Place::Inbox && self.query == "in:inbox";
        if self.query.starts_with(gone_from) && !stays {
            self.list.remove(at);
            self.state
                .select(Some(at.min(self.list.len().saturating_sub(1))));
        }
        self.open = None;
        self.send(Job::Move(id, place));
    }

    fn on_answer(&mut self, code: KeyCode) {
        let Some((asking, text)) = &mut self.asking else {
            return;
        };
        match code {
            KeyCode::Char(c) => text.push(c),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Esc => self.asking = None,
            KeyCode::Enter => {
                let (asking, text) = (*asking, text.trim().to_owned());
                self.asking = None;
                match (asking, text.as_str()) {
                    (_, "") => {}
                    (Asking::Search, query) => self.view(&format!("Search: {query}"), query),
                    (Asking::Label, label) => {
                        let Some(id) = self.selected().map(|c| c.last.id.clone()) else {
                            return;
                        };
                        let (label, on) = match label.strip_prefix('-') {
                            Some(label) => (label.trim(), false),
                            None => (label, true),
                        };
                        self.send(Job::Label(id, label.to_owned(), on));
                    }
                }
            }
            _ => {}
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [top, middle, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let muted = Style::new().fg(Color::DarkGray);

        let unread = self.list.iter().filter(|c| c.is_unread).count();
        let mut title = vec![
            Span::from(" ✉ ").style(Style::new().fg(Color::Red)),
            Span::from(self.title.clone()).style(Modifier::BOLD),
        ];
        if unread > 0 {
            title.push(Span::from(format!("  {unread} unread")));
        }
        title.push(Span::from(format!("   {}", self.account)).style(muted));
        if self.waiting > 0 {
            title.push(Span::from("   …").style(muted));
        }
        frame.render_widget(Line::from(title), top);

        let (list, message) = match (&self.open, middle.width >= WIDE) {
            (None, _) => (Some(middle), None),
            (Some(_), false) => (None, Some(middle)),
            (Some(_), true) => {
                let [left, right] =
                    Layout::horizontal([Constraint::Percentage(42), Constraint::Fill(1)])
                        .areas(middle);
                (Some(left), Some(right))
            }
        };
        if let Some(area) = list {
            self.draw_list(frame, area);
        }
        if let Some(area) = message {
            self.draw_message(frame, area);
        }

        let below = match &self.asking {
            Some((Asking::Search, text)) => Line::from(format!(" Search: {text}▏")),
            Some((Asking::Label, text)) => {
                Line::from(format!(" Label (-name removes it): {text}▏"))
            }
            None if self.said.is_empty() => Line::from(format!(" {KEYS}")).style(muted),
            None => Line::from(format!(" {}", self.said)),
        };
        frame.render_widget(below, bottom);
        if self.help {
            let height = u16::try_from(HELP.lines().count()).unwrap_or(u16::MAX) + 2;
            let area = middle.centered(Constraint::Length(56), Constraint::Length(height));
            frame.render_widget(Clear, area);
            let block = Block::new().borders(Borders::ALL).title(" Keys ");
            frame.render_widget(Paragraph::new(HELP).block(block), area);
        }
    }

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        if self.list.is_empty() {
            let text = if self.is_loaded {
                "Nothing here"
            } else {
                "Loading..."
            };
            frame.render_widget(Line::from(text).centered(), area);
            return;
        }
        self.page.0 = usize::from(area.height);
        let muted = Style::new().fg(Color::DarkGray);
        let rows = self.list.iter().map(|c| {
            let m = &c.last;
            let mut who = if m.has("SENT") || m.has(DRAFT) {
                format!("To: {}", names(&m.to))
            } else {
                names(&m.from)
            };
            if c.count > 1 {
                who = format!("({}) {who}", c.count);
            }
            let text = Line::from(vec![
                Span::from(m.subject.as_str()),
                Span::from(format!("  {}", m.snippet)).style(muted),
            ]);
            let style = if c.is_unread {
                Style::new().add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            Row::new([
                Cell::from(if c.is_unread { "●" } else { " " }).style(Style::new().fg(Color::Blue)),
                Cell::from(if c.is_starred { "★" } else { " " })
                    .style(Style::new().fg(Color::Yellow)),
                Cell::from(who),
                Cell::from(text),
                Cell::from(short_date(m.date)),
            ])
            .style(style)
        });
        let widths = [
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Percentage(24),
            Constraint::Fill(1),
            Constraint::Length(10),
        ];
        let table = Table::new(rows, widths)
            .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        frame.render_stateful_widget(table, area, &mut self.state);
    }

    fn draw_message(&mut self, frame: &mut Frame, area: Rect) {
        let Some(messages) = &self.open else { return };
        let width = usize::from(area.width).saturating_sub(4).max(10);
        let muted = Style::new().fg(Color::DarkGray);
        let mut lines = Vec::new();
        for (n, message) in messages.iter().enumerate() {
            let summary = &message.summary;
            if n > 0 {
                lines.push(Line::from("─".repeat(width)).style(muted));
            } else {
                for part in wrap(&summary.subject, width) {
                    lines.push(Line::from(part).style(Modifier::BOLD));
                }
                lines.push(Line::default());
            }
            for part in wrap(&summary.from, width) {
                lines.push(Line::from(part).style(Style::new().fg(Color::Cyan)));
            }
            for part in wrap(&format!("to {}", summary.to), width) {
                lines.push(Line::from(part).style(muted));
            }
            lines.push(Line::from(long_date(summary.date)).style(muted));
            for file in &message.attachments {
                let text = format!("📎 {} ({})", file.name, size(file.size));
                lines.extend(wrap(&text, width).into_iter().map(Line::from));
            }
            lines.push(Line::default());
            for line in message.body.lines() {
                let style = if line.starts_with('>') {
                    muted
                } else {
                    Style::new()
                };
                lines.extend(
                    wrap(line, width)
                        .into_iter()
                        .map(|l| Line::from(l).style(style)),
                );
            }
            lines.push(Line::default());
        }
        self.page = (usize::from(area.height), lines.len());
        self.scroll = self.scroll.min(lines.len().saturating_sub(self.page.0));
        let shown: Vec<_> = (lines.into_iter())
            .skip(self.scroll)
            .take(self.page.0)
            .collect();
        let block = Block::new()
            .borders(Borders::LEFT)
            .border_style(muted)
            .padding(ratatui::widgets::Padding::horizontal(1));
        frame.render_widget(Paragraph::new(shown).block(block), area);
    }
}

/// Breaks a line at spaces so that it fits, and longer words anywhere.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    // Where the last space in the line is, and how wide it is up to there.
    let mut space = None;
    for c in text.chars() {
        let c = if c == '\t' { ' ' } else { c };
        let w = c.width().unwrap_or(0);
        if used + w > width {
            if c == ' ' {
                lines.push(std::mem::take(&mut line));
                (used, space) = (0, None);
                continue;
            }
            let rest = match space.take() {
                Some((at, before)) => {
                    used -= before;
                    line.split_off(at)
                }
                None => {
                    used = 0;
                    String::new()
                }
            };
            line.truncate(line.trim_end().len());
            lines.push(std::mem::replace(&mut line, rest));
        }
        line.push(c);
        used += w;
        if c == ' ' {
            space = Some((line.len(), used));
        }
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::mail::INBOX;

    fn message(id: &str, thread: &str, labels: &[&str]) -> Summary {
        Summary {
            id: id.into(),
            thread: thread.into(),
            from: format!("Ana {id} <ana@example.com>"),
            to: "me@gmail.com".into(),
            subject: format!("Subject {id}"),
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            ..Summary::default()
        }
    }

    /// An inbox with two conversations, and the other end of its channels.
    fn app() -> (App, Receiver<Job>, Sender<Done>) {
        let (jobs, todo) = channel();
        let (result, done) = channel();
        let mut app = App::new("me@gmail.com", jobs, done);
        app.waiting = 1;
        app.take(Done::Listed(
            "in:inbox".into(),
            vec![
                message("3", "t1", &[INBOX, UNREAD]),
                message("2", "t2", &[INBOX, STARRED]),
                message("1", "t1", &[INBOX]),
            ],
        ));
        (app, todo, result)
    }

    fn press(app: &mut App, code: KeyCode) -> Next {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn screen(app: &mut App, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn shows_each_conversation_once() {
        let (mut app, _todo, _done) = app();
        let screen = screen(&mut app, 100);
        assert!(
            screen.contains("Inbox  1 unread   me@gmail.com"),
            "{screen}"
        );
        assert!(screen.contains("● "), "{screen}");
        assert!(screen.contains("(2) Ana 3"), "{screen}");
        assert!(screen.contains('★'), "{screen}");
        assert!(!screen.contains("Subject 1"), "{screen}");
    }

    #[test]
    fn archiving_moves_the_conversation_and_shows_it_at_once() {
        let (mut app, todo, _done) = app();
        assert_eq!(press(&mut app, KeyCode::Char('e')), Next::Stay);
        assert_eq!(app.list.len(), 1);
        assert!(matches!(todo.try_recv(), Ok(Job::Move(id, Place::Archive)) if id == "3"));

        // A list from before the change must not bring it back.
        app.waiting += 1;
        app.take(Done::Listed(
            "in:inbox".into(),
            vec![message("3", "t1", &[])],
        ));
        assert_eq!(app.selected().unwrap().last.id, "2");
    }

    #[test]
    fn a_reply_answers_the_newest_message() {
        let (mut app, todo, _done) = app();
        press(&mut app, KeyCode::Enter);
        assert!(matches!(todo.try_recv(), Ok(Job::Open(id)) if id == "3"));
        let open = |id: &str, labels: &[&str]| {
            let raw = b"From: Ana <ana@example.com>\r\nSubject: Hi\r\n\r\nHello there\r\n";
            Message::parse(message(id, "t1", labels), raw).unwrap()
        };
        let messages = vec![open("1", &[]), open("3", &[]), open("4", &[DRAFT])];
        app.take(Done::Opened("3".into(), messages));
        assert_eq!(
            press(&mut app, KeyCode::Char('r')),
            Next::Run(vec!["reply".into(), "3".into()])
        );
        for width in [80, 140] {
            let screen = screen(&mut app, width);
            assert!(screen.contains("Hello there"), "{screen}");
            assert_eq!(screen.contains("Subject 2"), width == 140, "{screen}");
        }
        press(&mut app, KeyCode::Esc);
        assert!(app.open.is_none());
    }

    #[test]
    fn typing_a_search_does_not_trigger_keys() {
        let (mut app, todo, _done) = app();
        for c in "/queue#e".chars() {
            assert_eq!(press(&mut app, KeyCode::Char(c)), Next::Stay);
        }
        press(&mut app, KeyCode::Enter);
        assert!(matches!(todo.try_recv(), Ok(Job::List(query)) if query == "queue#e"));
        assert_eq!(app.title, "Search: queue#e");
        assert!(screen(&mut app, 100).contains("Loading"));
    }

    #[test]
    fn the_help_fits_and_closes() {
        let (mut app, _todo, _done) = app();
        press(&mut app, KeyCode::Char('?'));
        assert!(screen(&mut app, 80).contains("next account"));
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.help);
    }

    #[test]
    fn long_lines_break_at_spaces() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("one two three", 8), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrap("a abcdef", 4), ["a", "abcd", "ef"]);
        assert_eq!(wrap("日本語", 4), ["日本", "語"]);
        assert_eq!(wrap("", 4), [""]);
    }
}
