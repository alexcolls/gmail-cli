//! Messages: reading them, writing them, and showing them safely.

use std::fmt::{self, Write as _};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Datelike, Local};
use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address;
use mail_builder::headers::date::Date;
use mail_parser::{MessageParser, PartKind};
use serde::{Serialize, Serializer};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The largest message Gmail accepts, attachments included.
const MAX_SIZE: usize = 35 * 1024 * 1024;

pub const INBOX: &str = "INBOX";
pub const UNREAD: &str = "UNREAD";
pub const STARRED: &str = "STARRED";
pub const IMPORTANT: &str = "IMPORTANT";
pub const SPAM: &str = "SPAM";
pub const TRASH: &str = "TRASH";
pub const DRAFT: &str = "DRAFT";

/// Someone who sends or gets mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub email: String,
}

impl Person {
    fn is(&self, email: &str) -> bool {
        self.email.eq_ignore_ascii_case(email)
    }

    /// The name, or the address of someone who gives none.
    pub fn short(&self) -> &str {
        if self.name.is_empty() {
            &self.email
        } else {
            &self.name
        }
    }

    fn header(&self) -> Address<'_> {
        if self.name.is_empty() {
            self.email.as_str().into()
        } else {
            (self.name.as_str(), self.email.as_str()).into()
        }
    }
}

impl fmt::Display for Person {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.name.is_empty() {
            return f.write_str(&self.email);
        }
        // So that what is shown can be typed back.
        if self
            .name
            .contains(['"', ',', '<', '>', '(', ')', ';', ':', '@', '\\'])
        {
            let name = self.name.replace('\\', "\\\\").replace('"', "\\\"");
            return write!(f, "\"{name}\" <{}>", self.email);
        }
        write!(f, "{} <{}>", self.name, self.email)
    }
}

impl Serialize for Person {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// The addresses in what someone typed, such as `Ana <ana@example.com>, bo@example.com`.
pub fn people(text: &str) -> Result<Vec<Person>> {
    let text = clean_line(text);
    let text = text.trim_matches([',', ' ']);
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let header = format!("To: {text}\r\n\r\n");
    let parsed = MessageParser::default().parse(header.as_bytes());
    let found = parsed.as_ref().map(|m| list(m.to())).unwrap_or_default();
    let is_plain = |part: &str| {
        !part.is_empty()
            && !part.contains(|c: char| c.is_whitespace() || "<>,;:\"()[]\\@".contains(c))
    };
    let is_valid = |p: &Person| {
        p.email.rsplit_once('@').is_some_and(|(user, domain)| {
            is_plain(user) && is_plain(domain) && domain.contains('.')
        })
    };
    let bad = found.iter().find(|p| !is_valid(p));
    ensure!(
        !found.is_empty() && bad.is_none(),
        "\"{}\" is not an email address",
        bad.map_or(text, |p| p.email.as_str())
    );
    Ok(found)
}

pub fn join(people: &[Person]) -> String {
    let people: Vec<_> = people.iter().map(ToString::to_string).collect();
    people.join(", ")
}

fn list(addresses: Option<mail_parser::AddressList<'_>>) -> Vec<Person> {
    let Some(addresses) = addresses else {
        return Vec::new();
    };
    addresses
        .mailboxes()
        .filter_map(|a| {
            Some(Person {
                name: a.name().map(clean_line).unwrap_or_default(),
                email: clean_line(a.address()?),
            })
        })
        .collect()
}

/// A message as a list shows it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Summary {
    pub id: String,
    pub thread: String,
    /// Seconds since 1970.
    pub date: i64,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub snippet: String,
    /// `INBOX`, `UNREAD` and so on, and the names of the user's own labels.
    pub labels: Vec<String>,
}

impl Summary {
    pub fn has(&self, label: &str) -> bool {
        self.labels.iter().any(|l| l == label)
    }

    /// Fills in what the headers of a message say.
    pub fn read_headers(&mut self, headers: &[u8]) {
        let parsed = MessageParser::default().parse(headers).unwrap_or_default();
        self.from = join(&list(parsed.from()));
        self.to = join(&list(parsed.to()));
        self.subject = subject(parsed.subject());
        if self.date == 0 {
            self.date = parsed.date().map_or(0, |d| d.to_timestamp());
        }
    }
}

fn subject(text: Option<&str>) -> String {
    text.map(clean_line)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(no subject)".to_owned())
}

/// A file that comes with a message.
#[derive(Clone, Debug, Serialize)]
pub struct File {
    pub name: String,
    pub kind: String,
    pub size: usize,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

impl File {
    pub fn open(path: &Path) -> Result<Self> {
        let path = expand_home(path);
        let bytes = fs::read(&path).with_context(|| format!("cannot attach {}", path.display()))?;
        let name = path
            .file_name()
            .context("an attachment needs a file name")?;
        Ok(Self {
            name: name.to_string_lossy().into_owned(),
            kind: kind_of(&path).to_owned(),
            size: bytes.len(),
            bytes,
        })
    }

    /// Saves it in `dir` under a name that is not taken yet.
    pub fn save(&self, dir: &Path) -> Result<PathBuf> {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let name = safe_name(&self.name);
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
            _ => (name.as_str(), String::new()),
        };
        for n in 0..1000 {
            let path = dir.join(match n {
                0 => name.clone(),
                n => format!("{stem} ({n}){extension}"),
            });
            // Fails if the file exists, even as a link to somewhere else.
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    file.write_all(&self.bytes)
                        .with_context(|| format!("cannot write {}", path.display()))?;
                    return Ok(path);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => {
                    return Err(e).with_context(|| format!("cannot create {}", path.display()));
                }
            }
        }
        bail!("too many files called {name} in {}", dir.display())
    }
}

fn expand_home(path: &Path) -> PathBuf {
    match (path.strip_prefix("~"), std::env::home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_owned(),
    }
}

/// A file name chosen by a stranger, made harmless on every system.
fn safe_name(name: &str) -> String {
    let name = clean_line(name);
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.replace([':', '*', '?', '"', '<', '>', '|'], "_");
    let name = name.trim_matches(['.', ' ']);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.len() <= 10 => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    // Every file system takes 255 bytes. This leaves room for a number.
    let stem = &stem[..stem.floor_char_boundary(200)];
    let device = stem.split('.').next().unwrap_or_default().to_uppercase();
    let is_device = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (device.len() == 4
            && (device.starts_with("COM") || device.starts_with("LPT"))
            && device.ends_with(|c: char| c.is_ascii_digit()));
    match stem {
        "" => format!("attachment{extension}"),
        _ if is_device => format!("attachment {stem}{extension}"),
        _ => format!("{stem}{extension}"),
    }
}

fn kind_of(path: &Path) -> &'static str {
    let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
    match extension.to_str().unwrap_or_default() {
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "ics" => "text/calendar",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// A whole message. Nothing in its text can control the terminal.
#[derive(Clone, Debug, Serialize)]
pub struct Message {
    #[serde(flatten)]
    pub summary: Summary,
    pub cc: String,
    pub body: String,
    pub attachments: Vec<File>,
    #[serde(skip)]
    pub from: Vec<Person>,
    #[serde(skip)]
    pub to: Vec<Person>,
    #[serde(skip)]
    pub cc_list: Vec<Person>,
    #[serde(skip)]
    pub bcc: Vec<Person>,
    #[serde(skip)]
    pub reply_to: Vec<Person>,
    #[serde(skip)]
    pub message_id: Option<String>,
    #[serde(skip)]
    pub references: Vec<String>,
}

impl Message {
    pub fn parse(mut summary: Summary, raw: &[u8]) -> Result<Self> {
        let parsed = MessageParser::default()
            .parse(raw)
            .context("this message cannot be read")?;
        summary.read_headers(raw);

        // An HTML part converted here keeps its links, unlike the parser's own text.
        let mut body = String::new();
        for part in parsed.text_body() {
            let Some(text) = part.text() else { continue };
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            match part.kind() {
                PartKind::Html => match html2text::from_read(text.as_bytes(), 90) {
                    Ok(text) => body.push_str(&text),
                    Err(_) => body.push_str(&text),
                },
                _ => body.push_str(&text),
            }
        }

        let attachments = parsed
            .attachments()
            .enumerate()
            .map(|(n, part)| {
                let kind = part.content_type().map_or_else(
                    || "application/octet-stream".to_owned(),
                    |c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")),
                );
                let kind = clean_line(&kind);
                let name = part.attachment_name().map(clean_line);
                let is_message = kind == "message/rfc822";
                let bytes = part.decoded().into_owned();
                File {
                    name: name.filter(|n| !n.is_empty()).unwrap_or_else(|| {
                        format!(
                            "attachment-{}{}",
                            n + 1,
                            if is_message { ".eml" } else { "" }
                        )
                    }),
                    kind,
                    size: bytes.len(),
                    bytes,
                }
            })
            .collect();

        Ok(Self {
            cc: join(&list(parsed.cc())),
            body: clean(&body).trim().to_owned(),
            attachments,
            from: list(parsed.from()),
            to: list(parsed.to()),
            cc_list: list(parsed.cc()),
            bcc: list(parsed.bcc()),
            reply_to: list(parsed.reply_to()),
            message_id: parsed.message_id().map(clean_line),
            references: parsed
                .references()
                .or_else(|| parsed.in_reply_to())
                .map(|list| list.iter().map(clean_line).collect())
                .unwrap_or_default(),
            summary,
        })
    }

    /// An answer to this message, from `me`.
    pub fn reply(&self, me: &str, all: bool) -> Draft {
        let is_mine = self.from.iter().any(|p| p.is(me));
        let mut to = if is_mine {
            self.to.clone()
        } else if self.reply_to.is_empty() {
            self.from.clone()
        } else {
            self.reply_to.clone()
        };
        let mut cc = Vec::new();
        if all {
            let others = self.to.iter().chain(&self.cc_list);
            for person in others.filter(|p| !p.is(me)) {
                if !to.iter().chain(&cc).any(|p: &Person| p.is(&person.email)) {
                    cc.push(person.clone());
                }
            }
        }
        // Unless it is a note to myself.
        if to.iter().any(|p| !p.is(me)) {
            to.retain(|p| !p.is(me));
        }
        let mut body = format!(
            "\n\nOn {}, {} wrote:\n",
            long_date(self.summary.date),
            self.summary.from
        );
        for line in self.body.lines() {
            let space = if line.starts_with('>') || line.is_empty() {
                ""
            } else {
                " "
            };
            let _ = writeln!(body, ">{space}{line}");
        }
        Draft {
            to,
            cc,
            subject: prefixed("Re: ", &self.summary.subject),
            body,
            in_reply_to: self.message_id.clone(),
            references: self
                .references
                .iter()
                .chain(&self.message_id)
                .cloned()
                .collect(),
            thread: Some(self.summary.thread.clone()),
            ..Draft::default()
        }
    }

    /// This message for someone else, with its attachments.
    pub fn forward(&self) -> Draft {
        let mut body = format!(
            "\n\n---------- Forwarded message ---------\nFrom: {}\nDate: {}\nSubject: {}\nTo: {}\n",
            self.summary.from,
            long_date(self.summary.date),
            self.summary.subject,
            self.summary.to
        );
        if !self.cc.is_empty() {
            let _ = writeln!(body, "Cc: {}", self.cc);
        }
        let _ = write!(body, "\n{}\n", self.body);
        Draft {
            subject: prefixed("Fwd: ", &self.summary.subject),
            body,
            files: self.attachments.clone(),
            ..Draft::default()
        }
    }

    /// The draft that this message was saved from.
    pub fn draft(&self) -> Draft {
        let subject = &self.summary.subject;
        Draft {
            to: self.to.clone(),
            cc: self.cc_list.clone(),
            bcc: self.bcc.clone(),
            subject: if subject == "(no subject)" {
                String::new()
            } else {
                subject.clone()
            },
            body: self.body.clone(),
            files: self.attachments.clone(),
            in_reply_to: self.references.last().cloned(),
            references: self.references.clone(),
            thread: (!self.references.is_empty()).then(|| self.summary.thread.clone()),
        }
    }
}

fn addresses(people: &[Person]) -> Address<'_> {
    Address::new_list(people.iter().map(Person::header).collect())
}

fn prefixed(prefix: &str, subject: &str) -> String {
    let has_it = subject
        .get(..prefix.len() - 1)
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix.trim_end()));
    if has_it {
        subject.to_owned()
    } else {
        format!("{prefix}{subject}")
    }
}

/// A message being written.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub bcc: Vec<Person>,
    pub subject: String,
    pub body: String,
    pub files: Vec<File>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// The conversation it belongs to.
    pub thread: Option<String>,
}

impl Draft {
    pub fn recipients(&self) -> impl Iterator<Item = &Person> {
        self.to.iter().chain(&self.cc).chain(&self.bcc)
    }

    /// The message as it travels. `with_bcc` keeps the hidden recipients in it, which only Gmail's
    /// own API takes out again before delivery.
    pub fn build(&self, from: &str, with_bcc: bool) -> Result<Vec<u8>> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).context("no random numbers")?;
        let id = u128::from_ne_bytes(random);
        let domain = from.rsplit('@').next().unwrap_or("gmail.com");
        // Set here because the default would reveal the name of this computer.
        let mut message = MessageBuilder::new()
            .message_id(format!("{id:032x}@{domain}"))
            .date(Date::new(Local::now().timestamp()))
            .from(from)
            .subject(clean_line(&self.subject))
            .text_body(self.body.as_str());
        if !self.to.is_empty() {
            message = message.to(addresses(&self.to));
        }
        if !self.cc.is_empty() {
            message = message.cc(addresses(&self.cc));
        }
        if with_bcc && !self.bcc.is_empty() {
            message = message.bcc(addresses(&self.bcc));
        }
        if let Some(id) = &self.in_reply_to {
            message = message.in_reply_to(id.as_str());
        }
        if !self.references.is_empty() {
            message = message.references(self.references.as_slice());
        }
        for file in &self.files {
            message = message.attachment(
                file.kind.as_str(),
                file.name.as_str(),
                file.bytes.as_slice(),
            );
        }
        let raw = message.write_to_vec()?;
        ensure!(
            raw.len() <= MAX_SIZE,
            "the message is too large: {} with attachments, and Gmail takes up to {}",
            size(raw.len()),
            size(MAX_SIZE)
        );
        Ok(raw)
    }

    /// The draft as text to edit: headers, an empty line, then the message.
    pub fn to_text(&self) -> String {
        let mut text = format!("To: {}\nCc: {}\n", join(&self.to), join(&self.cc));
        if !self.bcc.is_empty() {
            let _ = writeln!(text, "Bcc: {}", join(&self.bcc));
        }
        let _ = write!(text, "Subject: {}\nAttach: \n\n{}", self.subject, self.body);
        text
    }

    /// Takes over what the user wrote in the text from [`Self::to_text`].
    pub fn edit(&mut self, text: &str) -> Result<()> {
        let text = text.replace("\r\n", "\n");
        let (headers, body) = text.split_once("\n\n").unwrap_or((&text, ""));
        let (mut to, mut cc, mut bcc) = (Vec::new(), Vec::new(), Vec::new());
        let (mut subject, mut files) = (String::new(), Vec::new());
        for line in headers.lines().filter(|l| !l.trim().is_empty()) {
            let (name, value) = line.split_once(':').with_context(|| {
                format!("\"{line}\" is not a header. Leave an empty line before the message")
            })?;
            let value = value.trim();
            match name.trim().to_lowercase().as_str() {
                "to" => to.extend(people(value)?),
                "cc" => cc.extend(people(value)?),
                "bcc" => bcc.extend(people(value)?),
                "subject" => value.clone_into(&mut subject),
                "attach" if value.is_empty() => {}
                "attach" => files.push(File::open(Path::new(value))?),
                _ => bail!("\"{name}:\" is not one of To, Cc, Bcc, Subject and Attach"),
            }
        }
        (self.to, self.cc, self.bcc, self.subject) = (to, cc, bcc, subject);
        body.trim_end().clone_into(&mut self.body);
        self.files.extend(files);
        Ok(())
    }
}

/// What to do to messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Mark {
    Read,
    Unread,
    Starred,
    Unstarred,
    Important,
    Unimportant,
}

impl Mark {
    /// The label this is about, and whether to put it on.
    pub fn label(self) -> (&'static str, bool) {
        match self {
            Self::Read => (UNREAD, false),
            Self::Unread => (UNREAD, true),
            Self::Starred => (STARRED, true),
            Self::Unstarred => (STARRED, false),
            Self::Important => (IMPORTANT, true),
            Self::Unimportant => (IMPORTANT, false),
        }
    }
}

fn local(date: i64) -> Option<DateTime<Local>> {
    Some(DateTime::from_timestamp(date, 0)?.with_timezone(&Local))
}

pub fn long_date(date: i64) -> String {
    // Senders pick these, so absurd ones must not panic.
    local(date).map_or_else(
        || "unknown date".to_owned(),
        |d| d.format("%a, %d %b %Y %H:%M").to_string(),
    )
}

/// The time for today, the day for this year, and the date for the rest.
pub fn short_date(date: i64) -> String {
    let (Some(date), now) = (local(date), Local::now()) else {
        return "?".to_owned();
    };
    let format = if date.date_naive() == now.date_naive() {
        "%H:%M"
    } else if date.year() == now.year() {
        "%d %b"
    } else {
        "%Y-%m-%d"
    };
    date.format(format).to_string()
}

pub fn size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!(
            "{}.{} MB",
            bytes / 1_048_576,
            bytes % 1_048_576 * 10 / 1_048_576
        ),
    }
}

/// Exactly `width` columns of text, cut or filled up.
pub fn fit(text: &str, width: usize) -> String {
    let full = text.width();
    if full <= width {
        return format!("{text}{}", " ".repeat(width - full));
    }
    let mut cut = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        cut.push(c);
        used += w;
    }
    if width > 0 {
        cut.push('…');
        used += 1;
    }
    cut.push_str(&" ".repeat(width - used));
    cut
}

/// Removes everything that could control a terminal or reorder its text.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            matches!(c, '\n' | '\t')
                || !(c.is_control()
                    || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{ad}' | '\u{34f}'))
        })
        .collect()
}

pub fn clean_line(text: &str) -> String {
    clean(text).replace(['\n', '\t'], " ").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NESTED: &str = "From: \"Ana, Boss\" <ana@example.com>\r\n\
        To: me@gmail.com, Bo <bo@example.com>\r\n\
        Cc: cy@example.com\r\n\
        Subject: =?utf-8?Q?Caf=C3=A9_=1B[2Jplans?=\r\n\
        Date: Sun, 27 Dec 2026 10:00:00 +0000\r\n\
        Message-ID: <three@example.com>\r\n\
        References: <one@example.com> <two@example.com>\r\n\
        MIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=out\r\n\r\n\
        --out\r\nContent-Type: multipart/alternative; boundary=in\r\n\r\n\
        --in\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello \x1b]0;pwned\x07there\r\n\
        --in\r\nContent-Type: text/html\r\n\r\n<p>Hello <b>there</b></p>\r\n--in--\r\n\
        --out\r\nContent-Type: application/pdf; name=\"../../evil.pdf\"\r\n\
        Content-Disposition: attachment; filename=\"../../evil.pdf\"\r\n\
        Content-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--out--\r\n";

    fn nested() -> Message {
        let summary = Summary {
            thread: "t1".into(),
            ..Summary::default()
        };
        Message::parse(summary, NESTED.as_bytes()).unwrap()
    }

    #[test]
    fn reads_the_text_and_files_of_a_nested_message() {
        let message = nested();
        assert_eq!(message.body, "Hello ]0;pwnedthere");
        assert_eq!(message.summary.subject, "Café [2Jplans");
        assert_eq!(message.summary.date, 1_798_365_600);
        assert_eq!(message.attachments.len(), 1);
        assert_eq!(message.attachments[0].bytes, b"hello");
        assert_eq!(message.attachments[0].kind, "application/pdf");
    }

    #[test]
    fn html_only_mail_becomes_text_with_its_links() {
        let raw = b"Subject: x\r\nContent-Type: text/html\r\n\r\n\
            <style>p{}</style><p>Go <a href=\"https://example.com/a\">here</a></p>";
        let message = Message::parse(Summary::default(), raw).unwrap();
        assert!(
            message.body.contains("https://example.com/a"),
            "{}",
            message.body
        );
        assert!(!message.body.contains("p{}"), "{}", message.body);
    }

    #[test]
    fn a_reply_goes_to_the_right_people_in_the_same_conversation() {
        let message = nested();
        let one = message.reply("ME@gmail.com", false);
        assert_eq!(join(&one.to), "\"Ana, Boss\" <ana@example.com>");
        assert!(one.cc.is_empty());
        assert_eq!(one.subject, "Re: Café [2Jplans");

        let all = message.reply("me@gmail.com", true);
        assert_eq!(join(&all.cc), "Bo <bo@example.com>, cy@example.com");

        let raw = one.build("me@gmail.com", true).unwrap();
        let sent = Message::parse(Summary::default(), &raw).unwrap();
        assert_eq!(
            sent.references,
            ["one@example.com", "two@example.com", "three@example.com"]
        );
        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("In-Reply-To: <three@example.com>"), "{text}");
        assert!(sent.body.contains("> Hello"), "{}", sent.body);
    }

    #[test]
    fn answering_my_own_message_writes_to_the_same_person_again() {
        let message = nested();
        let reply = message.reply("ana@example.com", false);
        assert_eq!(join(&reply.to), "me@gmail.com, Bo <bo@example.com>");
    }

    #[test]
    fn hidden_recipients_stay_hidden() {
        let draft = Draft {
            to: people("a@example.com").unwrap(),
            bcc: people("secret@example.com").unwrap(),
            ..Draft::default()
        };
        let raw = String::from_utf8(draft.build("me@gmail.com", false).unwrap()).unwrap();
        assert!(!raw.contains("secret"), "{raw}");
        assert_eq!(draft.recipients().count(), 2);
    }

    #[test]
    fn a_subject_cannot_add_headers() {
        let draft = Draft {
            to: people("a@example.com").unwrap(),
            subject: "Hi\r\nBcc: spy@example.com".into(),
            ..Draft::default()
        };
        let raw = String::from_utf8(draft.build("me@gmail.com", true).unwrap()).unwrap();
        assert!(!raw.contains("\nBcc:"), "{raw}");
    }

    #[test]
    fn forwards_with_the_attachments() {
        let forward = nested().forward();
        let raw = forward.build("me@gmail.com", true).unwrap();
        let sent = Message::parse(Summary::default(), &raw).unwrap();
        assert_eq!(sent.attachments[0].bytes, b"hello");
        assert!(sent.body.contains("Forwarded message"));
    }

    #[test]
    fn typed_addresses_are_checked() {
        assert_eq!(
            people("Ana <ana@example.com>, bo@example.com")
                .unwrap()
                .len(),
            2
        );
        assert_eq!(people(" ").unwrap().len(), 0);
        for bad in [
            "ana",
            "ana@",
            "ana@localhost",
            "Ana <ana>",
            "a b@example.com",
        ] {
            assert!(people(bad).is_err(), "{bad} was accepted");
        }
        let shown = nested().summary.from;
        assert_eq!(join(&people(&shown).unwrap()), shown);
    }

    #[test]
    fn a_draft_survives_the_editor() {
        let mut draft = nested().reply("me@gmail.com", true);
        let before = draft.clone();
        draft.edit(&draft.to_text()).unwrap();
        assert_eq!((&draft.to, &draft.cc), (&before.to, &before.cc));
        assert_eq!(draft.subject, before.subject);
        assert_eq!(draft.references, before.references);
        assert!(draft.edit("To: a@example.com\nHello").is_err());
        assert!(
            draft
                .edit("To: a@example.com\nAttach: /no/such/file\n\nHi")
                .is_err()
        );
    }

    #[test]
    fn attachment_names_stay_in_their_folder() {
        assert_eq!(safe_name("../../evil.pdf"), "evil.pdf");
        assert_eq!(safe_name("..\\x:y"), "x_y");
        assert_eq!(safe_name("a/.."), "attachment");
        assert_eq!(safe_name(".."), "attachment");
        assert_eq!(safe_name("nul.txt"), "attachment nul.txt");
        assert!(safe_name(&format!("{}.pdf", "é".repeat(300))).ends_with(".pdf"));

        let dir = std::env::temp_dir().join(format!("gmail-cli-files-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = &nested().attachments[0];
        let (one, two) = (file.save(&dir).unwrap(), file.save(&dir).unwrap());
        assert_eq!(one.parent(), Some(dir.as_path()));
        assert_ne!(one, two, "a file was overwritten");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn text_fits_its_column() {
        assert_eq!(fit("abc", 5), "abc  ");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit("日本語", 4), "日… ");
        assert_eq!(fit("abc", 0), "");
    }

    #[test]
    fn absurd_dates_do_not_panic() {
        for date in [i64::MIN, -1, 0, i64::MAX] {
            long_date(date);
            short_date(date);
        }
    }
}
