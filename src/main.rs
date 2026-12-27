//! Gmail in the terminal.

mod api;
mod auth;
mod imap;
mod mail;
mod mailbox;
mod mcp;
mod store;
mod tui;

use std::collections::HashSet;
use std::io::{ErrorKind, IsTerminal, Read, Write, stderr, stdin, stdout};
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use serde::Serialize;
use serde_json::json;

use crate::api::{Action, Criteria, Filter, Vacation};
use crate::mail::{
    DRAFT, Draft, File, IMPORTANT, INBOX, Mark, Message, SPAM, STARRED, Summary, TRASH, UNREAD,
    clean, clean_line, fit, long_date, people, short_date, size,
};
use crate::mailbox::{Mailbox, Place, check_id};
use crate::store::{Account, Method, Store};

pub const RED: &str = "31";
pub const GREEN: &str = "32";
pub const YELLOW: &str = "33";
pub const BLUE: &str = "34";
const BOLD: &str = "1";
const DIM: &str = "2";

/// Said when the connection broke while a message was on its way.
pub const UNCLEAR: &str = "the connection broke, so the message may or may not be sent. Look in Sent before you try again";

/// Gmail in your terminal. Run it without a command to open the inbox.
///
/// Unofficial, and not affiliated with Google.
#[derive(Parser)]
#[command(name = "gmail", version, max_term_width = 100)]
struct Cli {
    /// The account to use: its address, or part of it
    #[arg(short, long, global = true, env = "GMAIL_ACCOUNT")]
    account: Option<String>,
    /// Print JSON, for scripts
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in to a Gmail account
    Login {
        /// How to sign in. Asked for if left out
        #[arg(long, value_enum)]
        method: Option<LoginMethod>,
        /// The JSON file that Google gives for your own app
        #[arg(long, value_name = "FILE")]
        client_file: Option<PathBuf>,
        /// Show links instead of opening them, for a computer without a browser
        #[arg(long)]
        no_browser: bool,
        /// Also ask for permission to delete messages for good
        #[arg(long)]
        allow_permanent_delete: bool,
    },
    /// Sign out, and end the access at Google
    Logout {
        /// The current account if left out
        account: Option<String>,
    },
    /// List the accounts you are signed in to
    Accounts,
    /// Choose the current account
    Use {
        /// Its address, or part of it
        account: String,
    },

    /// List the inbox
    #[command(alias = "ls")]
    Inbox {
        /// Only unread messages
        #[arg(short, long)]
        unread: bool,
        #[command(flatten)]
        max: Max,
    },
    /// Search all mail, with the same words as in Gmail
    ///
    /// For example: gmail search from:ana has:attachment newer_than:7d
    Search {
        #[arg(required = true)]
        query: Vec<String>,
        #[command(flatten)]
        max: Max,
    },
    /// Show a message, and mark it as read
    #[command(alias = "show")]
    Read {
        id: String,
        /// Print the message exactly as it was sent
        #[arg(long)]
        raw: bool,
        /// Do not mark it as read
        #[arg(long)]
        keep_unread: bool,
    },
    /// Show the whole conversation around a message
    Thread { id: String },
    /// Save the attachments of a message
    Download {
        id: String,
        /// The folder to save them in
        #[arg(long, default_value = ".", value_name = "FOLDER")]
        to: PathBuf,
    },
    /// Count the messages in each part of the mailbox
    Stats,

    /// Write a message. Opens your editor if you leave out the body
    #[command(alias = "compose")]
    Send {
        /// Who gets it, separated by commas
        #[arg(long)]
        to: Option<String>,
        #[arg(short, long)]
        subject: Option<String>,
        #[command(flatten)]
        write: Compose,
    },
    /// Answer a message
    Reply {
        id: String,
        /// Answer everyone who got it
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        write: Compose,
    },
    /// Send a message on to someone else, with its attachments
    Forward {
        id: String,
        /// Who gets it, separated by commas
        #[arg(long)]
        to: Option<String>,
        #[command(flatten)]
        write: Compose,
    },
    /// List, change, send or delete drafts
    Drafts {
        #[command(subcommand)]
        command: Option<DraftsCommand>,
    },

    /// Take messages out of the inbox, and keep them
    Archive(Targets),
    /// Move messages to Trash, which Gmail empties after 30 days
    Trash(Targets),
    /// Move messages back to the inbox, from Trash, Spam or the archive
    Restore(Targets),
    /// Report messages as spam
    Spam(Targets),
    /// Mark messages as read, starred and so on
    Mark {
        #[arg(value_enum)]
        mark: Mark,
        #[command(flatten)]
        targets: Targets,
    },
    /// Put a label on messages, or take it off
    Label {
        #[command(subcommand)]
        command: LabelCommand,
    },
    /// Delete messages for good. There is no way back
    Delete {
        /// Needed, so that nobody deletes for good by accident
        #[arg(long, required = true)]
        forever: bool,
        #[command(flatten)]
        targets: Targets,
    },

    /// List, create, rename or delete labels
    Labels {
        #[command(subcommand)]
        command: Option<LabelsCommand>,
    },
    /// List, create or delete filters
    Filters {
        #[command(subcommand)]
        command: Option<FiltersCommand>,
    },
    /// Show or change the automatic reply for when you are away
    Vacation {
        #[command(subcommand)]
        command: Option<VacationCommand>,
    },
    /// Show or change your signature
    Signature {
        #[command(subcommand)]
        command: Option<SignatureCommand>,
    },
    /// Print a script that completes commands in your shell
    Completions { shell: Shell },
    /// Let AI agents use this account, through Google's Gmail MCP server
    ///
    /// Agents run this as an MCP server on standard input and output. Sign them in first with:
    /// gmail mcp login
    Mcp {
        #[command(subcommand)]
        command: Option<McpCommand>,
    },
}

#[derive(Subcommand)]
enum McpCommand {
    /// Sign AI agents in, with a Google app of their own as Google asks
    Login {
        /// The JSON file that Google gives for your app for agents
        #[arg(long, value_name = "FILE")]
        client_file: Option<PathBuf>,
        /// Show links instead of opening them, for a computer without a browser
        #[arg(long)]
        no_browser: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum LoginMethod {
    /// Approve in your browser
    Google,
    /// Use your own free Google app
    Personal,
    /// Use a password that Google makes for one app
    AppPassword,
}

#[derive(Args)]
struct Max {
    /// How many to show
    #[arg(short = 'n', long, default_value_t = 20, value_name = "NUMBER")]
    max: usize,
}

#[derive(Args)]
struct Compose {
    /// Who gets a copy, separated by commas
    #[arg(long)]
    cc: Option<String>,
    /// Who gets a copy that nobody else sees
    #[arg(long)]
    bcc: Option<String>,
    /// The text. Also read from a pipe
    #[arg(short, long)]
    body: Option<String>,
    /// A file to send along. Can be used several times
    #[arg(long, value_name = "FILE")]
    attach: Vec<PathBuf>,
    /// Save it as a draft instead of sending it
    #[arg(long)]
    draft: bool,
}

#[derive(Args)]
#[group(id = "which", required = true, multiple = false)]
struct Which {
    /// The IDs of the messages, as the lists show them
    #[arg(value_name = "ID")]
    ids: Vec<String>,
    /// All messages that match a search instead
    #[arg(short, long)]
    query: Option<String>,
}

#[derive(Args)]
struct Targets {
    #[command(flatten)]
    which: Which,
    /// The whole conversation of each message
    #[arg(long)]
    thread: bool,
    /// Do not ask for confirmation
    #[arg(short, long)]
    yes: bool,
}

#[derive(Subcommand)]
enum DraftsCommand {
    /// Continue a draft in your editor
    Edit { id: String },
    /// Send a draft as it is
    Send { id: String },
    /// Delete a draft
    Delete { id: String },
}

#[derive(Subcommand)]
enum LabelCommand {
    /// Put a label on messages
    Add {
        label: String,
        #[command(flatten)]
        targets: Targets,
    },
    /// Take a label off messages
    Remove {
        label: String,
        #[command(flatten)]
        targets: Targets,
    },
}

#[derive(Subcommand)]
enum LabelsCommand {
    /// Create a label. Use / to put it inside another: Work/Invoices
    Create { name: String },
    /// Rename a label
    Rename { from: String, to: String },
    /// Delete a label. Its messages stay
    Delete {
        name: String,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum FiltersCommand {
    /// Create a filter for new mail
    ///
    /// For example: gmail filters create --from news@example.com --label News --archive
    Create(Box<NewFilter>),
    /// Delete a filter
    Delete { id: String },
}

#[derive(Args)]
struct NewFilter {
    #[command(flatten)]
    what: FilterWhat,
    #[command(flatten)]
    then: FilterThen,
}

/// Which messages.
#[derive(Args)]
#[group(required = true, multiple = true)]
struct FilterWhat {
    #[arg(long)]
    from: Option<String>,
    #[arg(long)]
    to: Option<String>,
    #[arg(long)]
    subject: Option<String>,
    /// Any search, as in Gmail
    #[arg(long)]
    query: Option<String>,
    #[arg(long)]
    has_attachment: bool,
}

/// What to do with them.
#[derive(Args)]
#[group(required = true, multiple = true)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is an option of the command"
)]
struct FilterThen {
    /// Put a label on them
    #[arg(long)]
    label: Option<String>,
    /// Keep them out of the inbox
    #[arg(long)]
    archive: bool,
    #[arg(long)]
    mark_read: bool,
    #[arg(long)]
    star: bool,
    #[arg(long)]
    important: bool,
    /// Never send them to Spam
    #[arg(long)]
    never_spam: bool,
    #[arg(long)]
    trash: bool,
}

#[derive(Subcommand)]
enum VacationCommand {
    /// Answer new mail automatically
    On {
        #[arg(short, long, default_value = "")]
        subject: String,
        #[arg(short, long)]
        message: String,
        /// The first day, as 2027-01-31. Today if left out
        #[arg(long, value_name = "DATE")]
        from: Option<chrono::NaiveDate>,
        /// The last day, as 2027-01-31
        #[arg(long, value_name = "DATE")]
        until: Option<chrono::NaiveDate>,
        /// Only answer people in your contacts
        #[arg(long)]
        contacts_only: bool,
    },
    /// Stop answering
    Off,
}

#[derive(Subcommand)]
enum SignatureCommand {
    /// Change the signature
    #[command(group = clap::ArgGroup::new("what").required(true))]
    Set {
        #[arg(group = "what")]
        text: Option<String>,
        /// Use the HTML in a file
        #[arg(long, value_name = "FILE", group = "what")]
        html: Option<PathBuf>,
    },
    /// Remove the signature
    Clear,
}

fn main() -> ExitCode {
    // Fails only if one is chosen already.
    let _ = tls().install_default();
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            say(RED, &format!("✗ {}", clean(&format!("{e:#}"))));
            ExitCode::FAILURE
        }
    }
}

#[expect(
    deprecated,
    reason = "ring has no post-quantum key exchange, but the other choice needs more tools to build"
)]
pub fn tls() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// What every command that opens a mailbox needs.
struct App {
    store: Store,
    account: Account,
    mailbox: Mailbox,
    json: bool,
}

fn run(cli: Cli) -> Result<()> {
    let store = Store::open()?;
    let wanted = cli.account.as_deref();
    let Some(command) = cli.command else {
        if !stdout().is_terminal() || !stdin().is_terminal() {
            Cli::command().print_help()?;
            return Ok(());
        }
        if store.accounts()?.is_empty() {
            say(BLUE, "Welcome! First, sign in to your Gmail account.\n");
            login(&store, None, None, false, false)?;
        }
        return tui::run(&store, store.find(wanted)?);
    };
    // These need no mailbox.
    let command = match command {
        Command::Login {
            method,
            client_file,
            no_browser,
            allow_permanent_delete,
        } => {
            return login(
                &store,
                method,
                client_file,
                no_browser,
                allow_permanent_delete,
            );
        }
        Command::Logout { account } => {
            return auth::logout(&store, &store.find(account.as_deref().or(wanted))?);
        }
        Command::Accounts => return accounts(&store, cli.json),
        Command::Use { account } => {
            let account = store.find(Some(&account))?;
            store.set_current(&account.email)?;
            say(GREEN, &format!("✓ Now using {}", account.email));
            return Ok(());
        }
        Command::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "gmail", &mut script);
            return emit(&String::from_utf8(script)?);
        }
        Command::Mcp { command } => {
            let account = store.find(wanted)?;
            return match command {
                None => mcp::serve(&store, &account),
                Some(McpCommand::Login {
                    client_file,
                    no_browser,
                }) => auth::agent_login(&store, &account, client_file.as_deref(), no_browser),
            };
        }
        command => command,
    };
    let account = store.find(wanted)?;
    let mailbox = Mailbox::open(&store, &account)?;
    let app = App {
        store,
        account,
        mailbox,
        json: cli.json,
    };
    app.run(command)
}

fn login(
    store: &Store,
    method: Option<LoginMethod>,
    client_file: Option<PathBuf>,
    no_browser: bool,
    permanent_delete: bool,
) -> Result<()> {
    let options = auth::Options {
        method: method.map(|m| match m {
            LoginMethod::Google => Method::Google,
            LoginMethod::Personal => Method::Personal,
            LoginMethod::AppPassword => Method::AppPassword,
        }),
        client_file,
        no_browser,
        permanent_delete,
    };
    auth::login(store, &options).map(drop)
}

fn accounts(store: &Store, json: bool) -> Result<()> {
    let accounts = store.accounts()?;
    let current = store.current()?;
    let is_current = |a: &Account| current.as_ref() == Some(&a.email);
    if json {
        let list: Vec<_> = accounts
            .iter()
            .map(|a| json!({"email": a.email, "method": a.method, "current": is_current(a)}))
            .collect();
        return emit_json(&list);
    }
    if accounts.is_empty() {
        say(YELLOW, "No accounts yet. Sign in with: gmail login");
    }
    let mut text = String::new();
    for account in &accounts {
        let line = format!("{}  ({})", account.email, account.method.says());
        text += &if is_current(account) {
            paint(GREEN, &format!("➤ {line}\n"), stdout().is_terminal())
        } else {
            format!("  {line}\n")
        };
    }
    emit(&text)
}

impl App {
    fn run(mut self, command: Command) -> Result<()> {
        match command {
            Command::Inbox { unread, max } => {
                let query = if unread {
                    "in:inbox is:unread"
                } else {
                    "in:inbox"
                };
                self.list(query, max.max)
            }
            Command::Search { query, max } => self.list(&query.join(" "), max.max),
            Command::Read {
                id,
                raw,
                keep_unread,
            } => self.read(&check_id(&id)?, raw, keep_unread),
            Command::Thread { id } => self.thread(&check_id(&id)?),
            Command::Download { id, to } => self.download(&check_id(&id)?, &to),
            Command::Stats => self.stats(),
            Command::Send { to, subject, write } => {
                let draft = Draft {
                    to: people(&to.unwrap_or_default())?,
                    subject: subject.unwrap_or_default(),
                    ..Draft::default()
                };
                self.write(draft, write)
            }
            Command::Reply { id, all, write } => {
                let message = self.mailbox.read(&check_id(&id)?)?;
                self.write(message.reply(&self.account.email, all), write)
            }
            Command::Forward { id, to, write } => {
                let mut draft = self.mailbox.read(&check_id(&id)?)?.forward();
                draft.to = people(&to.unwrap_or_default())?;
                self.write(draft, write)
            }
            Command::Drafts { command } => self.drafts(command),
            Command::Archive(targets) => self.move_to(&targets, Place::Archive, "archive"),
            Command::Trash(targets) => self.move_to(&targets, Place::Trash, "move to Trash"),
            Command::Restore(targets) => self.move_to(&targets, Place::Inbox, "move to the inbox"),
            Command::Spam(targets) => self.move_to(&targets, Place::Spam, "report as spam"),
            Command::Mark { mark, targets } => {
                let name = format!("{mark:?}").to_lowercase();
                self.change(&targets, &format!("mark as {name}"), |mailbox, ids| {
                    mailbox.mark(ids, mark)
                })
            }
            Command::Label { command } => {
                let (label, targets, on) = match command {
                    LabelCommand::Add { label, targets } => (label, targets, true),
                    LabelCommand::Remove { label, targets } => (label, targets, false),
                };
                // The others have their own commands, which know what else has to change.
                ensure!(
                    ![SPAM, TRASH, DRAFT, UNREAD].contains(&label.to_uppercase().as_str()),
                    "{label} is not a label you can put on messages. See: gmail help"
                );
                let what = if on {
                    "put the label on"
                } else {
                    "take the label off"
                };
                self.change(&targets, what, |mailbox, ids| {
                    mailbox.label(ids, &label, on)
                })
            }
            Command::Delete { targets, .. } => self.delete(&targets),
            Command::Labels { command } => self.labels(command),
            Command::Filters { command } => self.filters(command),
            Command::Vacation { command } => self.vacation(command),
            Command::Signature { command } => self.signature(command),
            Command::Login { .. }
            | Command::Logout { .. }
            | Command::Accounts
            | Command::Use { .. }
            | Command::Completions { .. }
            | Command::Mcp { .. } => unreachable!("done without a mailbox"),
        }
    }

    fn list(&mut self, query: &str, max: usize) -> Result<()> {
        let list = self.mailbox.list(query, max)?;
        if self.json {
            return emit_json(&list);
        }
        if list.is_empty() {
            say(YELLOW, "No messages");
        }
        emit(&table(&list))
    }

    fn read(&mut self, id: &str, raw: bool, keep_unread: bool) -> Result<()> {
        let (summary, bytes) = self.mailbox.raw(id)?;
        let is_unread = summary.has(UNREAD);
        if raw {
            emit_bytes(&bytes)?;
        } else {
            let message = Message::parse(summary, &bytes)?;
            if self.json {
                emit_json(&message)?;
            } else {
                emit(&show(&message))?;
            }
        }
        if is_unread && !keep_unread {
            self.mailbox.mark(&[id.to_owned()], Mark::Read)?;
        }
        Ok(())
    }

    fn thread(&mut self, id: &str) -> Result<()> {
        let messages = self
            .mailbox
            .conversation(id)?
            .iter()
            .map(|id| self.mailbox.read(id))
            .collect::<Result<Vec<_>>>()?;
        if self.json {
            return emit_json(&messages);
        }
        let shown: Vec<_> = messages.iter().map(show).collect();
        emit(&shown.join(&format!("\n{}\n\n", "─".repeat(width().min(80)))))
    }

    fn download(&mut self, id: &str, to: &Path) -> Result<()> {
        let message = self.mailbox.read(id)?;
        let mut saved = Vec::new();
        for file in &message.attachments {
            saved.push(file.save(to)?);
        }
        if self.json {
            return emit_json(&saved);
        }
        if saved.is_empty() {
            say(YELLOW, "This message has no attachments");
        }
        for (path, file) in saved.iter().zip(&message.attachments) {
            say(
                GREEN,
                &format!("✓ {} ({})", path.display(), size(file.size)),
            );
        }
        Ok(())
    }

    fn stats(&mut self) -> Result<()> {
        let total = self.mailbox.total()?;
        let labels = self.mailbox.labels()?;
        let parts = [
            (INBOX, "Inbox"),
            (STARRED, "Starred"),
            (IMPORTANT, "Important"),
            ("SENT", "Sent"),
            (DRAFT, "Drafts"),
            (SPAM, "Spam"),
            (TRASH, "Trash"),
        ];
        let parts: Vec<_> = parts
            .iter()
            .filter_map(|(id, name)| Some((name, labels.iter().find(|l| l.name == *id)?)))
            .collect();
        if self.json {
            let parts: serde_json::Map<_, _> = parts
                .iter()
                .map(|(name, l)| {
                    (
                        name.to_lowercase(),
                        json!({"total": l.total, "unread": l.unread}),
                    )
                })
                .collect();
            return emit_json(&json!({
                "email": self.account.email, "messages": total, "folders": parts
            }));
        }
        let mut text = format!(
            "{}\n\n{:<12}{:>10}{:>10}\n",
            self.account.email, "", "Messages", "Unread"
        );
        for (name, label) in parts {
            text += &format!("{name:<12}{:>10}{:>10}\n", label.total, label.unread);
        }
        text += &format!("{:<12}{total:>10}\n", "All mail");
        emit(&text)
    }

    /// Fills in what the options say, then sends the message or opens the editor.
    fn write(&mut self, mut draft: Draft, options: Compose) -> Result<()> {
        draft.cc.extend(people(&options.cc.unwrap_or_default())?);
        draft.bcc.extend(people(&options.bcc.unwrap_or_default())?);
        for path in &options.attach {
            draft.files.push(File::open(path)?);
        }
        let body = match options.body {
            Some(body) => Some(body),
            None if stdin().is_terminal() => None,
            None => {
                let mut body = String::new();
                stdin()
                    .read_to_string(&mut body)
                    .context("the text is not UTF-8")?;
                Some(body)
            }
        };
        let Some(body) = body else {
            return self.write_in_editor(draft, options.draft, None);
        };
        // The quoted message, if any, comes after it.
        draft.body = format!("{}{}", body.trim_end(), draft.body);
        if draft.recipients().next().is_none() && !options.draft {
            ensure!(
                stdin().is_terminal(),
                "nobody to send it to, add: --to <address>"
            );
            draft.to = people(&ask("To: ")?)?;
        }
        self.post(&draft, options.draft)
    }

    fn post(&mut self, draft: &Draft, only_save: bool) -> Result<()> {
        let from = &self.account.email;
        if only_save {
            self.mailbox.save_draft(from, draft)?;
            say(GREEN, "✓ Draft saved");
        } else {
            self.mailbox.send(from, draft)?;
            let to: Vec<_> = draft.recipients().map(|p| p.email.as_str()).collect();
            say(GREEN, &format!("✓ Sent to {}", to.join(", ")));
        }
        Ok(())
    }

    /// Lets the user write, and sends it when they say so. `old` is the saved draft it replaces.
    fn write_in_editor(&mut self, start: Draft, only_save: bool, old: Option<&str>) -> Result<()> {
        let name = format!("draft-{}.txt", &auth::random()?[..8]);
        let path = self.store.dir().join(name);
        store::write(&path, start.to_text().as_bytes())?;
        let result = self.finish_draft(&start, &path, only_save);
        match result {
            Ok(is_done) => {
                let _ = std::fs::remove_file(&path);
                if let (true, Some(old)) = (is_done, old) {
                    self.mailbox.delete_draft(old)?;
                }
                Ok(())
            }
            // Whatever went wrong, the text must not be lost.
            Err(e) => Err(e.context(format!("your text is kept in {}", path.display()))),
        }
    }

    /// Whether the message was sent or saved, rather than thrown away.
    fn finish_draft(&mut self, start: &Draft, path: &Path, only_save: bool) -> Result<bool> {
        loop {
            edit(path)?;
            let text = std::fs::read_to_string(path).context("the text is not UTF-8")?;
            let mut draft = start.clone();
            if let Err(e) = draft.edit(&text) {
                say(YELLOW, &format!("{e:#}"));
                ask("Press Enter to go back to the editor: ")?;
                continue;
            }
            if only_save {
                self.post(&draft, true)?;
                return Ok(true);
            }
            eprintln!("\nTo:      {}", mail::join(&draft.to));
            for (name, people) in [("Cc", &draft.cc), ("Bcc", &draft.bcc)] {
                if !people.is_empty() {
                    eprintln!("{:<9}{}", format!("{name}:"), mail::join(people));
                }
            }
            eprintln!("Subject: {}", clean_line(&draft.subject));
            for file in &draft.files {
                eprintln!("File:    {} ({})", file.name, size(file.size));
            }
            let choice = ask("\nSend it? [y]es, [e]dit, save as [d]raft, [n]o: ")?;
            match choice.to_lowercase().as_str() {
                "y" | "yes" if draft.recipients().next().is_none() => {
                    say(
                        YELLOW,
                        "Nobody to send it to. Fill in \"To:\" in the editor.",
                    );
                    ask("Press Enter to go back to the editor: ")?;
                }
                "y" | "yes" => {
                    self.post(&draft, false)?;
                    return Ok(true);
                }
                "d" | "draft" => {
                    self.post(&draft, true)?;
                    return Ok(true);
                }
                "n" | "no" if confirm("Throw this text away?")? => return Ok(false),
                _ => {}
            }
        }
    }

    fn drafts(&mut self, command: Option<DraftsCommand>) -> Result<()> {
        match command {
            None => self.list("in:drafts", 100),
            Some(DraftsCommand::Edit { id }) => {
                let id = check_id(&id)?;
                let message = self.mailbox.read(&id)?;
                ensure!(
                    message.summary.has(DRAFT),
                    "{id} is not a draft, see: gmail drafts"
                );
                self.write_in_editor(message.draft(), false, Some(&id))
            }
            Some(DraftsCommand::Send { id }) => {
                self.mailbox.send_draft(&check_id(&id)?)?;
                say(GREEN, "✓ Sent");
                Ok(())
            }
            Some(DraftsCommand::Delete { id }) => {
                self.mailbox.delete_draft(&check_id(&id)?)?;
                say(GREEN, "✓ Draft deleted");
                Ok(())
            }
        }
    }

    /// The messages to change, once the user agrees. None if they do not, or if there are none.
    fn pick(&mut self, targets: &Targets, what: &str, ask_always: bool) -> Result<Vec<String>> {
        let mut ids = match &targets.which.query {
            // A search for nothing would be the whole mailbox.
            Some(query) if query.trim().is_empty() => bail!("the search is empty"),
            Some(query) => self.mailbox.ids(query, usize::MAX)?,
            None => (targets.which.ids.iter())
                .map(|id| check_id(id))
                .collect::<Result<_>>()?,
        };
        if targets.thread {
            let mut all = Vec::new();
            let mut seen = HashSet::new();
            for id in &ids {
                if !seen.contains(id) {
                    let thread = self.mailbox.conversation(id)?;
                    all.extend(thread.into_iter().filter(|id| seen.insert(id.clone())));
                }
            }
            ids = all;
        }
        if ids.is_empty() {
            say(YELLOW, "No messages match");
            return Ok(ids);
        }
        if (targets.which.query.is_some() || ask_always) && !targets.yes {
            ensure!(
                stdin().is_terminal(),
                "this would {what} {}. To go ahead, add: --yes",
                count(ids.len())
            );
            let mut question = what.to_owned();
            question[..1].make_ascii_uppercase();
            if !confirm(&format!("{question}: {}?", count(ids.len())))? {
                ids.clear();
            }
        }
        Ok(ids)
    }

    fn change(
        &mut self,
        targets: &Targets,
        what: &str,
        change: impl FnOnce(&mut Mailbox, &[String]) -> Result<()>,
    ) -> Result<()> {
        let ids = self.pick(targets, what, false)?;
        if !ids.is_empty() {
            change(&mut self.mailbox, &ids)?;
            say(GREEN, &format!("✓ Done: {what}, {}", count(ids.len())));
        }
        Ok(())
    }

    fn move_to(&mut self, targets: &Targets, place: Place, what: &str) -> Result<()> {
        self.change(targets, what, |mailbox, ids| mailbox.move_to(ids, place))
    }

    fn delete(&mut self, targets: &Targets) -> Result<()> {
        let ids = self.pick(targets, "delete for good", true)?;
        if !ids.is_empty() {
            self.mailbox.delete_forever(&ids)?;
            say(GREEN, &format!("✓ Deleted for good: {}", count(ids.len())));
        }
        Ok(())
    }

    fn labels(&mut self, command: Option<LabelsCommand>) -> Result<()> {
        match command {
            None => {
                let mut labels = self.mailbox.labels()?;
                labels.sort_by_key(|l| (!l.is_system, l.name.to_lowercase()));
                if self.json {
                    return emit_json(&labels);
                }
                let widest = labels.iter().map(|l| l.name.chars().count()).max();
                let widest = widest.unwrap_or(0).max(12);
                let mut text = format!("{}{:>10}{:>10}\n", fit("", widest), "Messages", "Unread");
                for l in &labels {
                    text += &format!("{}{:>10}{:>10}\n", fit(&l.name, widest), l.total, l.unread);
                }
                return emit(&text);
            }
            Some(LabelsCommand::Create { name }) => {
                self.mailbox.create_label(&name)?;
                say(GREEN, &format!("✓ Label \"{name}\" created"));
            }
            Some(LabelsCommand::Rename { from, to }) => {
                self.mailbox.rename_label(&from, &to)?;
                say(GREEN, &format!("✓ Label \"{from}\" is now \"{to}\""));
            }
            Some(LabelsCommand::Delete { name, yes }) => {
                if yes || confirm(&format!("Delete the label \"{name}\"? Its messages stay."))? {
                    self.mailbox.delete_label(&name)?;
                    say(GREEN, &format!("✓ Label \"{name}\" deleted"));
                }
            }
        }
        Ok(())
    }

    fn filters(&mut self, command: Option<FiltersCommand>) -> Result<()> {
        match command {
            None => {
                let filters = self.mailbox.filters()?;
                if self.json {
                    return emit_json(&filters);
                }
                if filters.is_empty() {
                    say(YELLOW, "No filters");
                }
                emit(&filters.iter().map(describe).collect::<String>())
            }
            Some(FiltersCommand::Create(new)) => {
                let id = self.mailbox.create_filter(new.filter())?;
                say(
                    GREEN,
                    &format!("✓ Filter {id} created. It applies to new mail"),
                );
                Ok(())
            }
            Some(FiltersCommand::Delete { id }) => {
                self.mailbox.delete_filter(&id)?;
                say(GREEN, "✓ Filter deleted");
                Ok(())
            }
        }
    }

    fn vacation(&mut self, command: Option<VacationCommand>) -> Result<()> {
        let mut vacation = self.mailbox.vacation()?;
        match command {
            None if self.json => emit_json(&vacation),
            None => {
                let day = |ms: &Option<String>| {
                    let ms = ms.as_ref()?.parse::<i64>().ok()?;
                    Some(long_date(ms / 1000))
                };
                let mut text = format!(
                    "Vacation reply: {}\n",
                    if vacation.enable_auto_reply {
                        "on"
                    } else {
                        "off"
                    }
                );
                if let Some(from) = day(&vacation.start_time) {
                    text += &format!("From:    {from}\n");
                }
                if let Some(until) = day(&vacation.end_time) {
                    text += &format!("Until:   {until}\n");
                }
                if !vacation.response_subject.is_empty() {
                    text += &format!("Subject: {}\n", clean_line(&vacation.response_subject));
                }
                let body = if vacation.response_body_html.is_empty() {
                    vacation.response_body_plain_text
                } else {
                    plain(&vacation.response_body_html)
                };
                if !body.is_empty() {
                    text += &format!("\n{}\n", clean(&body).trim());
                }
                emit(&text)
            }
            Some(VacationCommand::On {
                subject,
                message,
                from,
                until,
                contacts_only,
            }) => {
                let new = Vacation {
                    enable_auto_reply: true,
                    response_subject: subject,
                    response_body_plain_text: message,
                    restrict_to_contacts: contacts_only,
                    start_time: from.map(midnight).transpose()?,
                    // The last day counts in full.
                    end_time: until
                        .map(|d| midnight(d.succ_opt().context("that date is too far away")?))
                        .transpose()?,
                    ..Vacation::default()
                };
                self.mailbox.set_vacation(&new)?;
                say(GREEN, "✓ Vacation reply is on");
                Ok(())
            }
            Some(VacationCommand::Off) => {
                // The text stays, for the next time.
                vacation.enable_auto_reply = false;
                self.mailbox.set_vacation(&vacation)?;
                say(GREEN, "✓ Vacation reply is off");
                Ok(())
            }
        }
    }

    fn signature(&mut self, command: Option<SignatureCommand>) -> Result<()> {
        let html = match command {
            None => {
                let html = self.mailbox.signature()?;
                if self.json {
                    return emit_json(&json!({ "html": html }));
                }
                if html.is_empty() {
                    say(YELLOW, "No signature");
                    return Ok(());
                }
                return emit(&format!("{}\n", clean(&plain(&html)).trim()));
            }
            Some(SignatureCommand::Clear) => String::new(),
            Some(SignatureCommand::Set { text, html }) => match html {
                Some(file) => std::fs::read_to_string(&file)
                    .with_context(|| format!("cannot read {}", file.display()))?,
                None => to_html(&text.unwrap_or_default()),
            },
        };
        self.mailbox.set_signature(&html)?;
        say(
            GREEN,
            "✓ Signature changed. Gmail adds it to mail you write on its website",
        );
        Ok(())
    }
}

impl NewFilter {
    fn filter(self) -> Filter {
        let Self { what, then } = self;
        let mut action = Action::default();
        action.add_label_ids.extend(then.label);
        for (on, label) in [
            (then.star, STARRED),
            (then.important, IMPORTANT),
            (then.trash, TRASH),
        ] {
            if on {
                action.add_label_ids.push(label.to_owned());
            }
        }
        for (on, label) in [
            (then.archive, INBOX),
            (then.mark_read, UNREAD),
            (then.never_spam, SPAM),
        ] {
            if on {
                action.remove_label_ids.push(label.to_owned());
            }
        }
        Filter {
            criteria: Criteria {
                from: what.from,
                to: what.to,
                subject: what.subject,
                query: what.query,
                has_attachment: what.has_attachment.then_some(true),
                ..Criteria::default()
            },
            action,
            ..Filter::default()
        }
    }
}

fn describe(filter: &Filter) -> String {
    let c = &filter.criteria;
    let mut what: Vec<String> = [
        ("from", &c.from),
        ("to", &c.to),
        ("subject", &c.subject),
        ("search", &c.query),
        ("without", &c.negated_query),
    ]
    .iter()
    .filter_map(|(name, value)| Some(format!("{name}: {}", clean_line(value.as_ref()?))))
    .collect();
    if c.has_attachment == Some(true) {
        what.push("has an attachment".to_owned());
    }
    let mut then = Vec::new();
    for label in &filter.action.add_label_ids {
        then.push(match label.as_str() {
            TRASH => "move to Trash".to_owned(),
            STARRED => "star".to_owned(),
            IMPORTANT => "mark as important".to_owned(),
            label => format!("label \"{label}\""),
        });
    }
    for label in &filter.action.remove_label_ids {
        then.push(match label.as_str() {
            INBOX => "archive".to_owned(),
            UNREAD => "mark as read".to_owned(),
            SPAM => "never send to Spam".to_owned(),
            label => format!("remove label \"{label}\""),
        });
    }
    if let Some(to) = &filter.action.forward {
        then.push(format!("forward to {}", clean_line(to)));
    }
    format!(
        "{}\n  {}\n  → {}\n",
        clean_line(&filter.id),
        what.join(", "),
        then.join(", ")
    )
}

fn midnight(day: chrono::NaiveDate) -> Result<String> {
    let time = day.and_time(chrono::NaiveTime::MIN);
    let local = time.and_local_timezone(chrono::Local).earliest();
    // Some days start at one, where the clock changes at midnight.
    let local = local.unwrap_or_else(|| time.and_utc().into());
    Ok(local.timestamp_millis().to_string())
}

fn plain(html: &str) -> String {
    html2text::from_read(html.as_bytes(), 90).unwrap_or_else(|_| html.to_owned())
}

fn to_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace("\r\n", "\n")
        .replace('\n', "<br>")
}

fn count(n: usize) -> String {
    match n {
        1 => "1 message".to_owned(),
        n => format!("{n} messages"),
    }
}

fn width() -> usize {
    ratatui::crossterm::terminal::size().map_or(100, |(width, _)| usize::from(width))
}

/// A list of messages, one per line.
fn table(list: &[Summary]) -> String {
    let is_terminal = stdout().is_terminal();
    let mut text = String::new();
    for m in list {
        // In drafts and sent mail, the other side is who it goes to.
        let who = if m.has("SENT") || m.has(DRAFT) {
            format!("To: {}", names(&m.to))
        } else {
            names(&m.from)
        };
        let mut line = format!(
            "{:<16}  {}{}  {:>10}  {}  {}",
            m.id,
            if m.has(UNREAD) { "●" } else { " " },
            if m.has(STARRED) { "★" } else { " " },
            short_date(m.date),
            fit(&who, 24),
            m.subject
        );
        // A script or a file gets everything.
        if is_terminal {
            line = fit(&line, width().saturating_sub(1));
        }
        let color = if m.has(UNREAD) { BOLD } else { "0" };
        text += &paint(color, line.trim_end(), is_terminal);
        text.push('\n');
    }
    text
}

/// Only the names of people, where they have one.
pub fn names(list: &str) -> String {
    match people(list) {
        Ok(people) if !people.is_empty() => {
            let names: Vec<_> = people.iter().map(mail::Person::short).collect();
            names.join(", ")
        }
        _ => list.to_owned(),
    }
}

fn show(message: &Message) -> String {
    let is_terminal = stdout().is_terminal();
    let summary = &message.summary;
    let mut text = String::new();
    let mut header = |name: &str, value: &str| {
        if !value.is_empty() {
            let name = paint(DIM, &format!("{:<9}", format!("{name}:")), is_terminal);
            text += &format!("{name}{value}\n");
        }
    };
    header("From", &summary.from);
    header("To", &summary.to);
    header("Cc", &message.cc);
    header("Date", &long_date(summary.date));
    header("Subject", &paint(BOLD, &summary.subject, is_terminal));
    header("Labels", &summary.labels.join(", "));
    for file in &message.attachments {
        header("File", &format!("{} ({})", file.name, size(file.size)));
    }
    header("ID", &summary.id);
    format!("{text}\n{}\n", message.body)
}

/// Opens a file in the user's editor, and waits until they are done.
fn edit(path: &Path) -> Result<()> {
    let chosen = ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()));
    let editor = chosen.unwrap_or_else(|| {
        if cfg!(windows) {
            "notepad".to_owned()
        } else {
            let has_nano = std::env::var_os("PATH")
                .is_some_and(|path| std::env::split_paths(&path).any(|p| p.join("nano").is_file()));
            if has_nano { "nano" } else { "vi" }.to_owned()
        }
    });
    // ponytail: splits at spaces, so a path with one needs a wrapper script. Use a shell parser if
    // anyone is bothered by it.
    let mut words = editor.split_whitespace();
    let program = words.next().context("the editor has no name")?;
    let status = process::Command::new(program)
        .args(words)
        .arg(path)
        .status()
        .with_context(|| format!("cannot open the editor {program}. Set EDITOR to another one"))?;
    ensure!(status.success(), "the editor {program} ended with an error");
    Ok(())
}

pub fn paint(color: &str, text: &str, is_terminal: bool) -> String {
    if is_terminal && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) {
        format!("\x1b[{color}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

/// Tells the user something. Not on standard output, which is for what a command was asked for.
pub fn say(color: &str, text: &str) {
    eprintln!("{}", paint(color, text, stderr().is_terminal()));
}

pub fn ask(question: &str) -> Result<String> {
    eprint!("{question}");
    stderr().flush()?;
    let mut line = String::new();
    ensure!(stdin().read_line(&mut line)? > 0, "cancelled");
    Ok(line.trim().to_owned())
}

pub fn confirm(question: &str) -> Result<bool> {
    let answer = ask(&format!("{question} [y/N] "))?;
    Ok(matches!(answer.to_lowercase().as_str(), "y" | "yes"))
}

fn emit(text: &str) -> Result<()> {
    emit_bytes(text.as_bytes())
}

fn emit_json(value: &impl Serialize) -> Result<()> {
    emit(&format!("{}\n", serde_json::to_string_pretty(value)?))
}

/// Prints the result of a command.
fn emit_bytes(bytes: &[u8]) -> Result<()> {
    let mut out = stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        // Whoever was reading has seen enough, such as `head`.
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        done => done.context("cannot print"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_bulk_change_needs_ids_or_a_search() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["gmail"], args].concat());
        assert!(parse(&["archive"]).is_err());
        assert!(parse(&["archive", "1f", "--query", "x"]).is_err());
        assert!(parse(&["archive", "1f", "2f"]).is_ok());
        assert!(parse(&["archive", "--query", "x", "--thread"]).is_ok());
        assert!(parse(&["mark", "read", "1f"]).is_ok());
        assert!(
            parse(&["delete", "1f"]).is_err(),
            "deleted without --forever"
        );
        assert!(parse(&["filters", "create", "--from", "a"]).is_err());
        assert!(parse(&["filters", "create", "--from", "a", "--star"]).is_ok());
        assert!(parse(&["signature", "set"]).is_err());
    }

    #[test]
    fn a_filter_says_what_it_does() {
        let cli = Cli::parse_from([
            "gmail",
            "filters",
            "create",
            "--from",
            "news",
            "--label",
            "News",
            "--archive",
        ]);
        let Some(Command::Filters {
            command: Some(FiltersCommand::Create(new)),
        }) = cli.command
        else {
            panic!("not a filter");
        };
        let text = describe(&new.filter());
        assert!(
            text.contains("from: news\n  → label \"News\", archive"),
            "{text}"
        );
    }

    #[test]
    fn signatures_are_escaped() {
        assert_eq!(to_html("a <b>\n& c"), "a &lt;b&gt;<br>&amp; c");
    }
}
