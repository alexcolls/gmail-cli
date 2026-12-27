//! IMAP and SMTP, used by accounts that sign in with an app password.
//!
//! Gmail adds to IMAP what its API has: the same message IDs, labels and search.
//! See <https://developers.google.com/workspace/gmail/imap/imap-extensions>.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use async_imap::imap_proto::{
    AttributeValue, MailboxDatum, NameAttribute, Response, Status, StatusAttribute,
};
use async_imap::{Client, Session};
use base64::Engine as _;
use base64::alphabet::Alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use chrono::DateTime;
use lettre::address::Envelope;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{SmtpTransport, Transport};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::auth::test_server;
use crate::mail::{
    DRAFT, IMPORTANT, INBOX, Message, Person, SPAM, STARRED, Summary, TRASH, UNREAD, clean_line,
};
use crate::mailbox::{Label, Place};

const PATIENCE: Duration = Duration::from_secs(60);
/// Gmail ends quiet connections, so an older one is replaced before use.
const FRESH: Duration = Duration::from_secs(4 * 60);
/// Messages named in one command.
const BATCH: usize = 200;

trait Stream: AsyncRead + AsyncWrite + Debug + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Debug + Unpin + Send> Stream for T {}

type Connection = Session<Box<dyn Stream>>;

/// A folder that holds messages no other folder has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Folder {
    All,
    Trash,
    Spam,
}

/// A name as the server writes it, and what it is for.
struct Name {
    raw: String,
    uses: Option<Use>,
}

#[derive(Clone, Copy, PartialEq)]
enum Use {
    Folder(Folder),
    Drafts,
    /// Any other folder of Gmail's own, and the label it stands for.
    System(&'static str),
    /// Only there to hold others.
    Empty,
}

pub struct Imap {
    runtime: Runtime,
    session: Connection,
    used: Instant,
    email: String,
    password: String,
    names: Vec<Name>,
    selected: Option<Folder>,
    /// Where the messages seen so far are, by ID.
    known: HashMap<u64, (Folder, u32)>,
}

impl Imap {
    pub fn connect(email: &str, password: &str) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let session = runtime.block_on(open(email, password))?;
        let mut imap = Self {
            runtime,
            session,
            used: Instant::now(),
            email: email.to_owned(),
            password: password.to_owned(),
            names: Vec::new(),
            selected: None,
            known: HashMap::new(),
        };
        imap.load_names()?;
        Ok(imap)
    }

    /// Runs a command, and gives every answer to `on`.
    fn run(&mut self, command: &str, mut on: impl FnMut(&Response<'_>)) -> Result<()> {
        if self.used.elapsed() > FRESH {
            self.session = self.runtime.block_on(open(&self.email, &self.password))?;
            if let Some(folder) = self.selected.take() {
                self.used = Instant::now();
                self.select(folder)?;
            }
        }
        // Whole messages can be large, and connections slow.
        let patience = PATIENCE
            * if command.contains("BODY.PEEK[]") {
                10
            } else {
                1
            };
        let session = &mut self.session;
        let done = self.runtime.block_on(async {
            let tag = timeout(PATIENCE, session.run_command(command)).await??;
            loop {
                let reply = timeout(patience, session.read_response()).await??;
                let reply = reply.context("Gmail closed the connection")?;
                match reply.parsed() {
                    Response::Done {
                        tag: done,
                        status,
                        outcome,
                    } if *done == tag => {
                        if *status == Status::Ok {
                            return Ok(());
                        }
                        let why = outcome.information.as_deref().unwrap_or("no reason given");
                        return Err(Refused(clean_line(why)).into());
                    }
                    reply => on(reply),
                }
            }
        });
        match done {
            // The connection still works after a refusal, but not after anything else.
            Err(e) if !anyhow::Error::is::<Refused>(&e) => {
                self.used = Instant::now().checked_sub(FRESH * 2).unwrap_or(self.used);
                Err(e.context("lost the connection to Gmail"))
            }
            done => {
                self.used = Instant::now();
                done
            }
        }
    }

    fn load_names(&mut self) -> Result<()> {
        let mut names = Vec::new();
        self.run("LIST \"\" \"*\"", |reply| {
            if let Response::MailboxData(MailboxDatum::List(found)) = reply {
                let raw = unescape(&found.name);
                let uses = found.name_attributes.iter().find_map(|a| match a {
                    NameAttribute::All => Some(Use::Folder(Folder::All)),
                    NameAttribute::Trash => Some(Use::Folder(Folder::Trash)),
                    NameAttribute::Junk => Some(Use::Folder(Folder::Spam)),
                    NameAttribute::Drafts => Some(Use::Drafts),
                    NameAttribute::Flagged => Some(Use::System(STARRED)),
                    NameAttribute::Sent => Some(Use::System("SENT")),
                    NameAttribute::Extension(name) if name.eq_ignore_ascii_case("\\Important") => {
                        Some(Use::System(IMPORTANT))
                    }
                    NameAttribute::NoSelect => Some(Use::Empty),
                    _ => None,
                });
                let uses = uses.or_else(|| {
                    raw.eq_ignore_ascii_case(INBOX)
                        .then_some(Use::System(INBOX))
                });
                names.push(Name { raw, uses });
            }
        })?;
        self.names = names;
        Ok(())
    }

    fn name_of(&self, wanted: Use) -> Result<String> {
        let found = self.names.iter().find(|n| n.uses == Some(wanted));
        let what = match wanted {
            Use::Folder(Folder::All) => "All Mail",
            Use::Folder(Folder::Trash) => "Trash",
            Use::Folder(Folder::Spam) => "Spam",
            _ => "Drafts",
        };
        Ok(found
            .with_context(|| {
                format!(
                    "Gmail hides the folder {what} from other apps. Open Settings > Labels in \
                     Gmail and tick \"Show in IMAP\" next to it"
                )
            })?
            .raw
            .clone())
    }

    fn select(&mut self, folder: Folder) -> Result<()> {
        if self.selected != Some(folder) {
            let name = quote(&self.name_of(Use::Folder(folder))?)?;
            self.run(&format!("SELECT {name}"), |_| {})?;
            self.selected = Some(folder);
        }
        Ok(())
    }

    /// The numbers of the messages in a folder that match, newest first.
    fn search(&mut self, folder: Folder, what: &str) -> Result<Vec<u32>> {
        self.select(folder)?;
        let mut found = Vec::new();
        self.run(&format!("UID SEARCH {what}"), |reply| {
            if let Response::MailboxData(MailboxDatum::Search(uids)) = reply {
                found.extend_from_slice(uids);
            }
        })?;
        found.sort_unstable_by(|a, b| b.cmp(a));
        Ok(found)
    }

    /// Gets `parts` of messages in a folder, in the order asked for.
    fn fetch(&mut self, folder: Folder, uids: &[u32], parts: &str) -> Result<Vec<Fetched>> {
        self.select(folder)?;
        let mut found = HashMap::new();
        for uids in uids.chunks(BATCH) {
            let command = format!("UID FETCH {} (UID X-GM-MSGID {parts})", set(uids));
            self.run(&command, |reply| {
                if let Response::Fetch(_, values) = reply {
                    let message = Fetched::new(values);
                    // A change made elsewhere can add an answer without the rest.
                    if message.id != 0 {
                        found.insert(message.uid, message);
                    }
                }
            })?;
        }
        for message in found.values() {
            self.known.insert(message.id, (folder, message.uid));
        }
        Ok(uids.iter().filter_map(|uid| found.remove(uid)).collect())
    }

    /// Searches as Gmail does, so without Spam and Trash unless the search names them.
    fn find(&mut self, query: &str, max: usize) -> Result<Vec<(Folder, Vec<u32>)>> {
        let lower = query.to_lowercase();
        let names = |place: &str| lower.contains(&format!("in:{place}"));
        let folders: &[Folder] = if names("anywhere") {
            &[Folder::All, Folder::Spam, Folder::Trash]
        } else if names("trash") {
            &[Folder::Trash]
        } else if names("spam") {
            &[Folder::Spam]
        } else {
            &[Folder::All]
        };
        let what = if query.trim().is_empty() {
            "ALL".to_owned()
        } else if query.is_ascii() {
            format!("X-GM-RAW {}", quote(query)?)
        } else {
            let query = clean_line(query);
            format!("CHARSET UTF-8 X-GM-RAW {{{}+}}\r\n{query}", query.len())
        };
        let mut found = Vec::new();
        for folder in folders {
            let mut uids = self.search(*folder, &what)?;
            uids.truncate(max);
            found.push((*folder, uids));
        }
        Ok(found)
    }

    pub fn list(&mut self, query: &str, max: usize) -> Result<Vec<Summary>> {
        let mut list = Vec::new();
        for (folder, uids) in self.find(query, max)? {
            let messages = self.fetch(
                folder,
                &uids,
                "X-GM-THRID X-GM-LABELS FLAGS INTERNALDATE \
                 BODY.PEEK[HEADER.FIELDS (FROM TO SUBJECT DATE)]",
            )?;
            list.extend(messages.into_iter().map(|m| m.summary(folder)));
        }
        list.sort_by_key(|s| std::cmp::Reverse(s.date));
        list.truncate(max);
        Ok(list)
    }

    pub fn ids(&mut self, query: &str, max: usize) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for (folder, uids) in self.find(query, max)? {
            let messages = self.fetch(folder, &uids, "FLAGS")?;
            ids.extend(messages.iter().map(|m| hex(m.id)));
        }
        ids.truncate(max);
        Ok(ids)
    }

    /// Where a message is.
    fn locate(&mut self, id: &str) -> Result<(Folder, u32)> {
        let number = u64::from_str_radix(id, 16).context("not a message ID")?;
        if let Some(place) = self.known.get(&number) {
            return Ok(*place);
        }
        for folder in [Folder::All, Folder::Trash, Folder::Spam] {
            let found = self.search(folder, &format!("X-GM-MSGID {number}"))?;
            if let Some(uid) = found.first() {
                self.known.insert(number, (folder, *uid));
                return Ok((folder, *uid));
            }
        }
        bail!("no message {id} in this account")
    }

    fn locate_all(&mut self, ids: &[String]) -> Result<BTreeMap<Folder, Vec<u32>>> {
        let mut places = BTreeMap::<_, Vec<_>>::new();
        for id in ids {
            let (folder, uid) = self.locate(id)?;
            places.entry(folder).or_default().push(uid);
        }
        Ok(places)
    }

    pub fn raw(&mut self, id: &str) -> Result<(Summary, Vec<u8>)> {
        let (folder, uid) = self.locate(id)?;
        let parts = "X-GM-THRID X-GM-LABELS FLAGS INTERNALDATE BODY.PEEK[]";
        let message = self.fetch(folder, &[uid], parts)?.pop();
        let mut message = message.with_context(|| format!("no message {id} in this account"))?;
        let raw = std::mem::take(&mut message.data);
        Ok((message.summary(folder), raw))
    }

    pub fn conversation(&mut self, id: &str) -> Result<Vec<String>> {
        let (folder, uid) = self.locate(id)?;
        let message = self.fetch(folder, &[uid], "X-GM-THRID")?.pop();
        let thread = message
            .with_context(|| format!("no message {id} in this account"))?
            .thread;
        let mut uids = self.search(folder, &format!("X-GM-THRID {thread}"))?;
        uids.reverse();
        let messages = self.fetch(folder, &uids, "FLAGS")?;
        Ok(messages.iter().map(|m| hex(m.id)).collect())
    }

    pub fn label(&mut self, ids: &[String], label: &str, on: bool) -> Result<()> {
        // What the API calls a label is a flag here, and unread is the lack of one.
        let (item, value, on) = match label {
            UNREAD => ("FLAGS.SILENT", "\\Seen".to_owned(), !on),
            STARRED => ("FLAGS.SILENT", "\\Flagged".to_owned(), on),
            INBOX => ("X-GM-LABELS", "\\Inbox".to_owned(), on),
            IMPORTANT => ("X-GM-LABELS", "\\Important".to_owned(), on),
            name => ("X-GM-LABELS", quote(&self.label_named(name)?)?, on),
        };
        let sign = if on { '+' } else { '-' };
        for (folder, uids) in self.locate_all(ids)? {
            self.store(folder, &uids, &format!("{sign}{item} ({value})"))?;
        }
        Ok(())
    }

    fn store(&mut self, folder: Folder, uids: &[u32], change: &str) -> Result<()> {
        self.select(folder)?;
        for uids in uids.chunks(BATCH) {
            self.run(&format!("UID STORE {} {change}", set(uids)), |_| {})?;
        }
        Ok(())
    }

    pub fn move_to(&mut self, ids: &[String], place: Place) -> Result<()> {
        let (to, name) = match place {
            Place::Inbox => (None, INBOX.to_owned()),
            Place::Archive => (Some(Folder::All), self.name_of(Use::Folder(Folder::All))?),
            Place::Spam => (Some(Folder::Spam), self.name_of(Use::Folder(Folder::Spam))?),
            Place::Trash => (
                Some(Folder::Trash),
                self.name_of(Use::Folder(Folder::Trash))?,
            ),
        };
        let name = quote(&name)?;
        for (folder, uids) in self.locate_all(ids)? {
            if to == Some(folder) {
                continue;
            }
            // All Mail is not a folder to leave: what is archived only lacks the label.
            if to.is_none() && folder == Folder::All {
                self.store(folder, &uids, "+X-GM-LABELS (\\Inbox)")?;
                continue;
            }
            self.select(folder)?;
            for uids in uids.chunks(BATCH) {
                self.run(&format!("UID MOVE {} {name}", set(uids)), |_| {})?;
            }
        }
        for id in ids {
            // They have another number in their new folder.
            self.known.remove(&u64::from_str_radix(id, 16)?);
        }
        Ok(())
    }

    /// Gmail only deletes for good what is in Trash.
    pub fn delete(&mut self, ids: &[String]) -> Result<()> {
        self.move_to(ids, Place::Trash)?;
        for (folder, uids) in self.locate_all(ids)? {
            ensure!(
                folder == Folder::Trash,
                "Gmail did not move the messages to Trash"
            );
            self.select(folder)?;
            for uids in uids.chunks(BATCH) {
                let uids = set(uids);
                self.run(
                    &format!("UID STORE {uids} +FLAGS.SILENT (\\Deleted)"),
                    |_| {},
                )?;
                self.run(&format!("UID EXPUNGE {uids}"), |_| {})?;
            }
        }
        Ok(())
    }

    /// Hands a message to Gmail, which keeps a copy in Sent.
    pub fn send<'a>(&self, to: impl Iterator<Item = &'a Person>, raw: &[u8]) -> Result<()> {
        let from = self
            .email
            .parse()
            .context("cannot send from this address")?;
        let to = to
            .map(|p| {
                p.email
                    .parse()
                    .with_context(|| format!("cannot send to {}", p.email))
            })
            .collect::<Result<Vec<_>>>()?;
        let envelope = Envelope::new(Some(from), to).context("nobody to send it to")?;
        let smtp = match test_server("GMAIL_TEST_SMTP") {
            Some(address) => {
                let (host, port) = address.split_once(':').context("not host:port")?;
                SmtpTransport::builder_dangerous(host).port(port.parse()?)
            }
            None => SmtpTransport::relay("smtp.gmail.com")?,
        };
        let smtp = smtp
            .credentials(Credentials::new(self.email.clone(), self.password.clone()))
            .timeout(Some(PATIENCE))
            .build();
        smtp.send_raw(&envelope, raw).map_err(|e| {
            let was_refused = e.is_permanent() || e.is_transient();
            let e = anyhow::Error::from(e);
            if was_refused {
                e.context("Gmail refused the message, it was not sent")
            } else {
                e.context(crate::UNCLEAR)
            }
        })?;
        Ok(())
    }

    pub fn save_draft(&mut self, raw: &[u8]) -> Result<()> {
        // Reconnects first if needed, because this does not go through `run`.
        self.run("NOOP", |_| {})?;
        let drafts = self.name_of(Use::Drafts)?;
        let save = self
            .session
            .append(drafts, Some("(\\Draft \\Seen)"), None, raw);
        self.runtime
            .block_on(async { timeout(PATIENCE * 5, save).await })?
            .context("Gmail did not save the draft")
    }

    pub fn send_draft(&mut self, id: &str) -> Result<()> {
        let (summary, raw) = self.raw(id)?;
        ensure!(summary.has(DRAFT), "{id} is not a draft, see: gmail drafts");
        let message = Message::parse(summary, &raw)?;
        let draft = message.draft();
        ensure!(
            draft.recipients().next().is_some(),
            "this draft has no recipients"
        );
        self.send(draft.recipients(), &without_bcc(&raw))?;
        self.move_to(&[id.to_owned()], Place::Trash)
            .context("the message was sent, but its draft is still there")
    }

    /// The user's own label with this name, as the server writes it.
    fn label_named(&self, name: &str) -> Result<String> {
        let own = || self.names.iter().filter(|n| n.uses.is_none());
        let found = own()
            .find(|n| decode(&n.raw) == name)
            .or_else(|| own().find(|n| decode(&n.raw).to_lowercase() == name.to_lowercase()));
        Ok(found
            .with_context(|| format!("no label is called \"{name}\", see: gmail labels"))?
            .raw
            .clone())
    }

    fn count(&mut self, raw: &str) -> Result<(u64, u64)> {
        let (mut total, mut unread) = (0, 0);
        self.run(
            &format!("STATUS {} (MESSAGES UNSEEN)", quote(raw)?),
            |reply| {
                if let Response::MailboxData(MailboxDatum::Status { status, .. }) = reply {
                    for item in status {
                        match item {
                            StatusAttribute::Messages(n) => total = u64::from(*n),
                            StatusAttribute::Unseen(n) => unread = u64::from(*n),
                            _ => {}
                        }
                    }
                }
            },
        )?;
        Ok((total, unread))
    }

    pub fn labels(&mut self) -> Result<Vec<Label>> {
        let names: Vec<_> = self
            .names
            .iter()
            .filter_map(|n| {
                let system = match n.uses {
                    None => None,
                    Some(Use::System(name)) => Some(name),
                    Some(Use::Drafts) => Some(DRAFT),
                    Some(Use::Folder(Folder::Trash)) => Some(TRASH),
                    Some(Use::Folder(Folder::Spam)) => Some(SPAM),
                    // Not labels.
                    Some(Use::Folder(Folder::All) | Use::Empty) => return None,
                };
                Some((n.raw.clone(), system))
            })
            .collect();
        let mut labels = Vec::new();
        for (raw, system) in names {
            let (total, unread) = self.count(&raw)?;
            labels.push(Label {
                name: system.map_or_else(|| clean_line(&decode(&raw)), str::to_owned),
                is_system: system.is_some(),
                total,
                unread,
            });
        }
        Ok(labels)
    }

    pub fn total(&mut self) -> Result<u64> {
        let all = self.name_of(Use::Folder(Folder::All))?;
        Ok(self.count(&all)?.0)
    }

    pub fn create_label(&mut self, name: &str) -> Result<()> {
        self.run(&format!("CREATE {}", quote(&encode(name))?), |_| {})
            .with_context(|| format!("cannot create the label \"{name}\""))?;
        self.load_names()
    }

    pub fn rename_label(&mut self, from: &str, to: &str) -> Result<()> {
        let (from, to) = (quote(&self.label_named(from)?)?, quote(&encode(to))?);
        self.run(&format!("RENAME {from} {to}"), |_| {})?;
        self.load_names()
    }

    pub fn delete_label(&mut self, name: &str) -> Result<()> {
        let name = quote(&self.label_named(name)?)?;
        self.run(&format!("DELETE {name}"), |_| {})?;
        self.load_names()
    }
}

/// Gmail understood a command, and said no.
#[derive(Debug)]
struct Refused(String);

impl std::error::Error for Refused {}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gmail says: {}", self.0)
    }
}

async fn open(email: &str, password: &str) -> Result<Connection> {
    timeout(PATIENCE, sign_in(email, password))
        .await
        .context("Gmail does not answer")?
}

async fn sign_in(email: &str, password: &str) -> Result<Connection> {
    let stream: Box<dyn Stream> = match test_server("GMAIL_TEST_IMAP") {
        Some(address) => {
            let stream = TcpStream::connect(address).await?;
            stream.set_nodelay(true)?;
            Box::new(stream)
        }
        None => {
            let host = "imap.gmail.com";
            let stream = TcpStream::connect((host, 993))
                .await
                .context("cannot reach Gmail")?;
            // Commands are written in pieces, and each would wait for the one before to arrive.
            stream.set_nodelay(true)?;
            let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = Arc::new(crate::tls());
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_no_client_auth();
            let tls = TlsConnector::from(Arc::new(config));
            Box::new(tls.connect(ServerName::try_from(host)?, stream).await?)
        }
    };
    let mut client = Client::new(stream);
    client
        .read_response()
        .await?
        .context("Gmail closed the connection")?;
    client.login(email, password).await.map_err(|(e, _)| match e {
        async_imap::error::Error::No(why) => anyhow!(
            "Gmail did not accept the app password for {email}. Check both, or create a new one: \
             https://myaccount.google.com/apppasswords ({})",
            // Only the words of the server, out of `code: None, info: Some("...")`.
            clean_line(why.split('"').nth(1).unwrap_or(&why))
        ),
        e => anyhow::Error::from(e).context("cannot sign in to Gmail"),
    })
}

/// What a server says about one message.
#[derive(Default)]
struct Fetched {
    uid: u32,
    id: u64,
    thread: u64,
    labels: Vec<String>,
    is_read: bool,
    is_starred: bool,
    is_draft: bool,
    date: i64,
    data: Vec<u8>,
}

impl Fetched {
    fn new(values: &[AttributeValue<'_>]) -> Self {
        let mut message = Self::default();
        for value in values {
            match value {
                AttributeValue::Uid(uid) => message.uid = *uid,
                AttributeValue::GmailMsgId(id) => message.id = *id,
                AttributeValue::GmailThrId(id) => message.thread = *id,
                AttributeValue::GmailLabels(labels) => {
                    message.labels = labels.iter().map(|l| label_name(&unescape(l))).collect();
                }
                AttributeValue::Flags(flags) => {
                    let has = |flag: &str| flags.iter().any(|f| f.eq_ignore_ascii_case(flag));
                    message.is_read = has("\\Seen");
                    message.is_starred = has("\\Flagged");
                    message.is_draft = has("\\Draft");
                }
                AttributeValue::InternalDate(date) => {
                    let date = DateTime::parse_from_str(date.trim(), "%d-%b-%Y %H:%M:%S %z");
                    message.date = date.map_or(0, |d| d.timestamp());
                }
                AttributeValue::BodySection { data, .. } => {
                    message.data = data.as_deref().unwrap_or_default().to_vec();
                }
                _ => {}
            }
        }
        message
    }

    fn summary(self, folder: Folder) -> Summary {
        let mut labels = self.labels;
        let mut set = |label: &str, on: bool| {
            labels.retain(|l| l != label);
            if on {
                labels.push(label.to_owned());
            }
        };
        set(UNREAD, !self.is_read);
        set(STARRED, self.is_starred);
        if self.is_draft {
            set(DRAFT, true);
        }
        set(TRASH, folder == Folder::Trash);
        set(SPAM, folder == Folder::Spam);
        let mut summary = Summary {
            id: hex(self.id),
            thread: hex(self.thread),
            date: self.date,
            labels,
            ..Summary::default()
        };
        summary.read_headers(&self.data);
        summary
    }
}

/// The name the API has for a label.
fn label_name(raw: &str) -> String {
    match raw {
        "\\Inbox" => INBOX.to_owned(),
        "\\Starred" => STARRED.to_owned(),
        "\\Important" => IMPORTANT.to_owned(),
        "\\Sent" => "SENT".to_owned(),
        "\\Draft" | "\\Drafts" => DRAFT.to_owned(),
        "\\Trash" => TRASH.to_owned(),
        "\\Spam" | "\\Junk" => SPAM.to_owned(),
        name => clean_line(&decode(name)),
    }
}

fn hex(id: u64) -> String {
    format!("{id:x}")
}

fn set(uids: &[u32]) -> String {
    let uids: Vec<_> = uids.iter().map(ToString::to_string).collect();
    uids.join(",")
}

/// Text as a command can hold it. A line break would start another command.
fn quote(text: &str) -> Result<String> {
    ensure!(
        !text.contains(|c: char| c.is_control()),
        "line breaks and control characters do not work here"
    );
    Ok(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some(&next @ ('\\' | '"'))) => {
                plain.push(next);
                chars.next();
            }
            _ => plain.push(c),
        }
    }
    plain
}

/// The base64 inside folder names: with `,` for `/`, and never padded.
fn base64() -> GeneralPurpose {
    let alphabet =
        Alphabet::new("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,")
            .expect("64 different characters");
    let config = GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone);
    GeneralPurpose::new(&alphabet, config)
}

/// Writes a label as IMAP does: plain ASCII, and UTF-16 in base64 for the rest (RFC 3501, 5.1.3).
fn encode(name: &str) -> String {
    let mut encoded = String::new();
    let mut other = Vec::new();
    let flush = |other: &mut Vec<u8>, encoded: &mut String| {
        if !other.is_empty() {
            encoded.push('&');
            encoded.push_str(&base64().encode(&other));
            encoded.push('-');
            other.clear();
        }
    };
    for c in name.chars() {
        if matches!(c, ' '..='~') {
            flush(&mut other, &mut encoded);
            encoded.push(c);
            if c == '&' {
                encoded.push('-');
            }
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                other.extend(unit.to_be_bytes());
            }
        }
    }
    flush(&mut other, &mut encoded);
    encoded
}

/// Reads what [`encode`] writes. Anything else stays as it is.
fn decode(raw: &str) -> String {
    let mut name = String::new();
    let mut rest = raw;
    while let Some((plain, after)) = rest.split_once('&') {
        name.push_str(plain);
        let Some((encoded, after)) = after.split_once('-') else {
            return raw.to_owned();
        };
        if encoded.is_empty() {
            name.push('&');
        } else {
            let Ok(bytes) = base64().decode(encoded) else {
                return raw.to_owned();
            };
            let units = bytes.as_chunks().0.iter().map(|b| u16::from_be_bytes(*b));
            name.extend(
                char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)),
            );
        }
        rest = after;
    }
    name.push_str(rest);
    name
}

/// A message without the header that names its hidden recipients.
fn without_bcc(raw: &[u8]) -> Vec<u8> {
    let mut kept = Vec::with_capacity(raw.len());
    let mut skipping = false;
    let mut in_headers = true;
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if in_headers {
            let continues = line.starts_with(b" ") || line.starts_with(b"\t");
            in_headers = !matches!(line, b"\r\n" | b"\n");
            if !continues {
                skipping = line.len() >= 4 && line[..4].eq_ignore_ascii_case(b"bcc:");
            }
            if skipping {
                continue;
            }
        }
        kept.extend_from_slice(line);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_names_survive_the_trip() {
        assert_eq!(encode("Año & más"), "A&APE-o &- m&AOE-s");
        assert_eq!(decode("&U,BTFw-"), "台北");
        for name in ["Work", "a&b", "日本語", "🎉 party", "Año/Café", "&"] {
            assert_eq!(decode(&encode(name)), name);
        }
        assert_eq!(decode("broken &x"), "broken &x");
        assert_eq!(label_name(&unescape("\\\\Inbox")), "INBOX");
        assert_eq!(label_name("\\Inbox"), "INBOX");
    }

    #[test]
    fn text_cannot_leave_its_command() {
        assert_eq!(quote(r#"a "b" \c"#).unwrap(), r#""a \"b\" \\c""#);
        assert!(quote("a\r\nA1 DELETE INBOX").is_err());
        assert_eq!(unescape(r#"a \"b\" \\c"#), r#"a "b" \c"#);
    }

    #[test]
    fn hidden_recipients_are_taken_out_of_a_draft() {
        let raw = b"To: a@x.io\r\nBcc: b@x.io,\r\n c@x.io\r\nSubject: s\r\n\r\nBcc: stays\r\n";
        assert_eq!(
            without_bcc(raw),
            b"To: a@x.io\r\nSubject: s\r\n\r\nBcc: stays\r\n"
        );
    }
}
