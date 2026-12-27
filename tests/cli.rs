//! End to end: the real program against servers on this computer that act like Google's.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

const ME: &str = "me@gmail.com";
const PASSWORD: &str = "abcdefghijklmnop";
const SCOPES: &str = "https://www.googleapis.com/auth/gmail.modify \
                      https://www.googleapis.com/auth/gmail.settings.basic";

/// From Ana to me and Bob, with a file whose name tries to leave its folder, and with codes that
/// would change the title of the terminal.
const FIRST: &str = "From: Ana <ana@example.com>\r\n\
    To: me@gmail.com, Bob <bob@example.com>\r\n\
    Subject: =?utf-8?q?Caf=C3=A9?=\r\n\
    Message-ID: <first@example.com>\r\n\
    Date: Fri, 2 Jan 2026 10:00:00 +0000\r\n\
    MIME-Version: 1.0\r\n\
    Content-Type: multipart/mixed; boundary=b\r\n\r\n\
    --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello \x1b]0;evil\x07there\r\n\
    --b\r\nContent-Type: text/plain\r\n\
    Content-Disposition: attachment; filename=\"../../notes.txt\"\r\n\r\nthe notes\r\n--b--\r\n";
const SECOND: &str = "From: Shop <shop@example.com>\r\nTo: me@gmail.com\r\nSubject: Offers\r\n\
    Date: Thu, 1 Jan 2026 10:00:00 +0000\r\n\r\nBuy now\r\n";

#[derive(Clone)]
struct Mail {
    id: u64,
    thread: u64,
    labels: Vec<String>,
    raw: String,
}

impl Mail {
    fn new(id: u64, labels: &[&str], raw: &str) -> Self {
        Self {
            id,
            thread: id,
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            raw: raw.to_owned(),
        }
    }

    fn has(&self, label: &str) -> bool {
        self.labels.iter().any(|l| l == label)
    }

    fn set(&mut self, label: &str, on: bool) {
        self.labels.retain(|l| l != label);
        if on {
            self.labels.push(label.to_owned());
        }
    }

    fn json(&self, format: &str) -> Value {
        let headers: Vec<_> = (self.raw.split("\r\n\r\n").next().unwrap().lines())
            .filter_map(|l| l.split_once(": "))
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect();
        let mut all = json!({
            "id": format!("{:x}", self.id), "threadId": format!("{:x}", self.thread),
            "labelIds": self.labels, "internalDate": "1767348000000", "snippet": "It&#39;s here",
        });
        match format {
            "raw" => all["raw"] = URL_SAFE_NO_PAD.encode(&self.raw).into(),
            "metadata" => all["payload"] = json!({ "headers": headers }),
            _ => {}
        }
        all
    }
}

/// What the servers know, and what they were asked.
#[derive(Default)]
struct Google {
    mail: Vec<Mail>,
    log: Vec<String>,
    /// Messages handed over for sending: who gets it, and the text.
    sent: Vec<(Vec<String>, String)>,
    challenge: String,
    tokens: u32,
    /// Answers to give in place of the real one, by the end of the path.
    broken: HashMap<&'static str, (u16, Value)>,
    settings: HashMap<String, Value>,
    /// Whether the MCP server answers with a stream of events, rather than plain JSON.
    stream: bool,
}

impl Google {
    fn with_mail() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            mail: vec![
                Mail::new(0x1a, &["INBOX", "UNREAD"], FIRST),
                Mail::new(0x2b, &["INBOX"], SECOND),
            ],
            ..Self::default()
        }))
    }

    fn mail(&mut self, id: &str) -> Option<&mut Mail> {
        let id = u64::from_str_radix(id, 16).unwrap();
        self.mail.iter_mut().find(|m| m.id == id)
    }

    fn count(&self, what: &str) -> usize {
        self.log.iter().filter(|l| l.contains(what)).count()
    }

    fn answer(&mut self, request: &Request) -> (u16, Value) {
        let Request {
            method, url, body, ..
        } = request;
        let path = url.path();
        self.log.push(format!("{method} {path}"));
        for (end, answer) in &self.broken {
            if path.ends_with(end) {
                return answer.clone();
            }
        }
        let form: HashMap<_, _> = url::form_urlencoded::parse(body).into_owned().collect();
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        match path {
            "/token" => {
                assert_eq!(
                    (&*form["client_id"], &*form["client_secret"]),
                    ("id", "secret")
                );
                if form["grant_type"] == "authorization_code" {
                    assert_eq!(form["code"], "4/good");
                    let verifier = Sha256::digest(&form["code_verifier"]);
                    assert_eq!(URL_SAFE_NO_PAD.encode(verifier), self.challenge);
                } else {
                    assert_eq!(form["refresh_token"], "lasting");
                }
                self.tokens += 1;
                return (
                    200,
                    json!({
                        "access_token": format!("token-{}", self.tokens), "expires_in": 3599,
                        "refresh_token": "lasting", "scope": SCOPES,
                    }),
                );
            }
            "/revoke" => {
                assert_eq!(form["token"], "lasting");
                return (200, json!({}));
            }
            _ => {}
        }
        if request.token != format!("token-{}", self.tokens) {
            return (
                401,
                json!({ "error": { "message": "Invalid Credentials" } }),
            );
        }
        if path.starts_with("/mcp/") {
            return self.mcp(path, request);
        }
        let json: Value = serde_json::from_slice(body).unwrap_or_default();
        let gone = || (404, json!({ "error": { "message": "Not found" } }));
        let (kind, path) = path.split_once("gmail/v1/users/me/").unwrap();
        let parts: Vec<_> = path.split('/').collect();
        let answer = match (method.as_str(), parts.as_slice()) {
            (_, ["profile"]) => json!({ "emailAddress": ME, "messagesTotal": self.mail.len() }),
            ("GET", ["labels"]) => json!({ "labels": [
                { "id": "INBOX", "name": "INBOX", "type": "system" },
                { "id": "UNREAD", "name": "UNREAD", "type": "system" },
                { "id": "STARRED", "name": "STARRED", "type": "system" },
                { "id": "TRASH", "name": "TRASH", "type": "system" },
                { "id": "SPAM", "name": "SPAM", "type": "system" },
                { "id": "Label_1", "name": "Work", "type": "user" },
            ]}),
            ("GET", ["labels", id]) => json!({
                "id": id, "name": if *id == "Label_1" { "Work" } else { id },
                "type": if *id == "Label_1" { "user" } else { "system" },
                "messagesTotal": self.mail.iter().filter(|m| m.has(id)).count(),
                "messagesUnread": 0,
            }),
            ("GET", ["messages"]) => {
                let wanted = match query["q"].as_str() {
                    "in:inbox" => "INBOX",
                    "in:drafts" => "DRAFT",
                    _ => "",
                };
                let found = self
                    .mail
                    .iter()
                    .filter(|m| wanted.is_empty() || m.has(wanted));
                json!({ "messages": found.map(|m| m.json("minimal")).collect::<Vec<_>>() })
            }
            ("GET", ["messages", id]) => match self.mail(id) {
                Some(mail) => mail.json(&query["format"]),
                None => return gone(),
            },
            ("GET", ["threads", id]) => {
                let id = u64::from_str_radix(id, 16).unwrap();
                let found = self.mail.iter().filter(|m| m.thread == id);
                json!({ "messages": found.map(|m| m.json("minimal")).collect::<Vec<_>>() })
            }
            ("POST", ["messages", "batchModify"]) => {
                for id in json["ids"].as_array().unwrap() {
                    let mail = self.mail(id.as_str().unwrap()).unwrap();
                    for (key, on) in [("addLabelIds", true), ("removeLabelIds", false)] {
                        for label in json[key].as_array().unwrap() {
                            mail.set(label.as_str().unwrap(), on);
                        }
                    }
                }
                json!({})
            }
            ("POST", ["messages", "send"]) => {
                assert_eq!(kind, "/upload/");
                let text = String::from_utf8(body.clone()).unwrap();
                let (info, message) = text.split_once("message/rfc822\r\n\r\n").unwrap();
                let end = message.rfind("\r\n--").unwrap();
                self.sent
                    .push((vec![info.to_owned()], message[..end].to_owned()));
                json!({ "id": "ff" })
            }
            ("GET", ["drafts"]) => {
                let drafts = self.mail.iter().filter(|m| m.has("DRAFT"));
                let draft = |m: &Mail| json!({ "id": "r-1", "message": m.json("minimal") });
                json!({ "drafts": drafts.map(draft).collect::<Vec<_>>() })
            }
            ("DELETE", ["drafts", "r-1"]) => {
                self.mail.retain(|m| !m.has("DRAFT"));
                json!({})
            }
            ("GET", ["settings", "sendAs"]) => json!({ "sendAs": [{
                "sendAsEmail": ME, "isDefault": true,
                "signature": self.settings.get("sendAs").map_or(&json!(""), |s| &s["signature"]),
            }]}),
            ("GET", ["settings", "filters"]) => json!({
                "filter": self.settings.get("filters").into_iter().collect::<Vec<_>>()
            }),
            ("GET", ["settings", name]) => self
                .settings
                .get(*name)
                .cloned()
                .unwrap_or_else(|| json!({})),
            ("POST" | "PUT" | "PATCH", ["settings", name, ..]) => {
                let mut value = json;
                if *name == "filters" {
                    value["id"] = json!("filter-1");
                }
                self.settings.insert((*name).to_owned(), value.clone());
                value
            }
            _ => panic!("nobody expected {method} {path}"),
        };
        (200, answer)
    }
}

impl Google {
    /// Google's Gmail MCP server: /mcp/v1 with sending, which asks for approval, and /mcp/v1self
    /// without.
    fn mcp(&mut self, path: &str, request: &Request) -> (u16, Value) {
        let json: Value = serde_json::from_slice(&request.body).unwrap();
        let (headers, params) = (&request.headers, &json["params"]);
        let meta = &params["_meta"];
        assert_eq!(headers["mcp-protocol-version"], "2026-07-28");
        assert_eq!(headers["mcp-method"], json["method"].as_str().unwrap());
        assert_eq!(
            meta["io.modelcontextprotocol/protocolVersion"],
            "2026-07-28"
        );
        let can_ask = path == "/mcp/v1";
        let id = json["id"].clone();
        let done = |text: &str, failed: bool| {
            json!({ "resultType": "complete", "isError": failed,
                    "content": [{ "type": "text", "text": text }] })
        };
        let result = match (json["method"].as_str().unwrap(), params["name"].as_str()) {
            ("tools/list", _) => {
                let mut tools = vec!["search_threads", "create_draft"];
                if can_ask {
                    tools.push("send_message");
                }
                let tool =
                    |name: &&str| json!({ "name": name, "inputSchema": { "type": "object" } });
                json!({ "tools": tools.iter().map(tool).collect::<Vec<_>>() })
            }
            ("tools/call", Some(name)) => {
                assert_eq!(headers["mcp-name"], name);
                let asked = &params["inputResponses"]["approval_choice"];
                match name {
                    "send_message" if !can_ask => panic!("sent without a way to ask"),
                    "send_message" if asked.is_null() => {
                        let capabilities = &meta["io.modelcontextprotocol/clientCapabilities"];
                        assert!(capabilities["elicitation"]["form"].is_object());
                        json!({ "resultType": "input_required", "requestState": "state-1",
                            "inputRequests": { "approval_choice": {
                                "method": "elicitation/create",
                                "params": { "mode": "form", "message": "Send to ana?",
                                    "requestedSchema": { "type": "object" } } } } })
                    }
                    "send_message" => {
                        assert_eq!(params["requestState"], "state-1");
                        assert_ne!(id, json!(3), "a try with the same ID");
                        if asked["content"]["approval_choice"] == "ALLOW_ONCE" {
                            self.sent.push((vec![], "through MCP".to_owned()));
                            done("Sent", false)
                        } else {
                            done("Action canceled.", true)
                        }
                    }
                    name => done(&format!("did {name}"), false),
                }
            }
            (method, _) => panic!("nobody expected {method}"),
        };
        (200, json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }
}

struct Request {
    method: String,
    url: Url,
    token: String,
    /// By lowercase name.
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut words = line.split(' ');
    let method = words.next()?.to_owned();
    let url = Url::parse("http://localhost")
        .unwrap()
        .join(words.next()?)
        .ok()?;
    let (mut length, mut token, mut headers) = (0, String::new(), HashMap::new());
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim().split_once(": ") else {
            break;
        };
        match name.to_lowercase().as_str() {
            "content-length" => length = value.parse().unwrap(),
            "authorization" => value.trim_start_matches("Bearer ").clone_into(&mut token),
            _ => {}
        }
        headers.insert(name.to_lowercase(), value.to_owned());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Request {
        method,
        url,
        token,
        headers,
        body,
    })
}

/// Listens on a free port, and runs `on` for each connection.
fn listen(on: impl Fn(TcpStream) + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let on = Arc::new(on);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let on = Arc::clone(&on);
            thread::spawn(move || on(stream.unwrap()));
        }
    });
    address
}

fn serve_api(google: &Arc<Mutex<Google>>) -> String {
    let google = Arc::clone(google);
    let address = listen(move |mut stream| {
        let Some(request) = read_request(&stream) else {
            return;
        };
        let mut google = google.lock().unwrap();
        let (status, answer) = google.answer(&request);
        if google.stream && request.url.path().starts_with("/mcp/") {
            let progress = json!({ "jsonrpc": "2.0", "method": "notifications/progress",
                                   "params": { "progress": 1 } });
            let events =
                format!("event: message\r\ndata: {progress}\r\n\r\ndata: {answer}\r\n\r\n");
            let _ = write!(
                stream,
                "HTTP/1.1 200 x\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{events}",
                events.len()
            );
            return;
        }
        drop(google);
        let answer = answer.to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 {status} x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{answer}",
            answer.len()
        );
    });
    format!("http://{address}/")
}

const FOLDERS: [(&str, &str); 6] = [
    ("INBOX", "\\HasNoChildren"),
    ("[Gmail]/Todos", "\\All"),
    ("[Gmail]/Papelera", "\\Trash"),
    ("[Gmail]/Spam", "\\Junk"),
    ("[Gmail]/Borradores", "\\Drafts"),
    ("A&APE-o", "\\HasNoChildren"),
];

/// Gmail's IMAP, as far as it is used. A message's number is its ID, and its folder is a label.
fn serve_imap(google: &Arc<Mutex<Google>>) -> String {
    let google = Arc::clone(google);
    listen(move |mut stream| {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut folder = String::new();
        stream.write_all(b"* OK ready\r\n").unwrap();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            // Longer text follows its size.
            if let Some((start, size)) = line.trim_end().rsplit_once('{') {
                let size = size.trim_end_matches('}');
                if !size.ends_with('+') {
                    stream.write_all(b"+ go ahead\r\n").unwrap();
                }
                let mut text = vec![0; size.trim_end_matches('+').parse().unwrap()];
                reader.read_exact(&mut text).unwrap();
                line = format!("{start}{}", String::from_utf8(text).unwrap());
                let mut rest = String::new();
                reader.read_line(&mut rest).unwrap();
                line += rest.trim_end();
            }
            let (tag, command) = line.trim_end().split_once(' ').unwrap();
            let mut google = google.lock().unwrap();
            google.log.push(command.to_owned());
            let mut reply = String::new();
            let mut done = "OK done";
            let words: Vec<_> = command.split(' ').collect();
            let uids =
                |set: &str| -> Vec<u64> { set.split(',').map(|n| n.parse().unwrap()).collect() };
            match words.as_slice() {
                ["LOGIN", user, password] => {
                    let right = (format!("\"{ME}\""), format!("\"{PASSWORD}\""));
                    if (*user, *password) != (right.0.as_str(), right.1.as_str()) {
                        done = "NO [AUTHENTICATIONFAILED] Invalid credentials";
                    }
                }
                ["LIST", ..] => {
                    for (name, uses) in FOLDERS {
                        reply += &format!("* LIST ({uses}) \"/\" \"{name}\"\r\n");
                    }
                }
                ["SELECT", name] => folder = name.trim_matches('"').to_owned(),
                ["STATUS", name, ..] => {
                    reply += &format!("* STATUS {name} (MESSAGES 7 UNSEEN 3)\r\n");
                }
                ["UID", "SEARCH", what @ ..] => {
                    let found = google.mail.iter().filter(|m| m.has(&folder));
                    let found = found.filter(|m| match what {
                        ["X-GM-MSGID", id] => m.id.to_string() == *id,
                        ["X-GM-THRID", id] => m.thread.to_string() == *id,
                        ["X-GM-RAW", "\"in:inbox\""] => m.has("\\Inbox"),
                        _ => true,
                    });
                    let found: String = found.map(|m| format!(" {}", m.id)).collect();
                    reply += &format!("* SEARCH{found}\r\n");
                }
                ["UID", "FETCH", set, ..] => {
                    for uid in uids(set) {
                        let mail = google.mail.iter().find(|m| m.id == uid).unwrap();
                        assert!(mail.has(&folder));
                        let labels: Vec<_> = (mail.labels.iter())
                            .filter(|l| !l.starts_with("[Gmail]") && *l != "\\Seen")
                            .map(|l| format!("\"{}\"", l.replace('\\', "\\\\")))
                            .collect();
                        let headers = mail.raw.split_inclusive("\r\n\r\n").next().unwrap();
                        let (part, text) = if command.contains("BODY.PEEK[]") {
                            ("", mail.raw.as_str())
                        } else {
                            ("HEADER.FIELDS (FROM TO SUBJECT DATE)", headers)
                        };
                        reply += &format!(
                            "* 1 FETCH (UID {uid} X-GM-MSGID {} X-GM-THRID {} X-GM-LABELS ({}) \
                             FLAGS ({}) INTERNALDATE \"02-Jan-2026 10:00:00 +0000\" \
                             BODY[{part}] {{{}}}\r\n{text})\r\n",
                            mail.id,
                            mail.thread,
                            labels.join(" "),
                            if mail.has("\\Seen") { "\\Seen" } else { "" },
                            text.len()
                        );
                    }
                }
                ["UID", "STORE", set, item, value] => {
                    for uid in uids(set) {
                        let mail = google.mail.iter_mut().find(|m| m.id == uid).unwrap();
                        let value = value.trim_matches(['(', ')', '"']);
                        mail.set(value, item.starts_with('+'));
                    }
                }
                ["UID", "MOVE", set, to] => {
                    for uid in uids(set) {
                        let mail = google.mail.iter_mut().find(|m| m.id == uid).unwrap();
                        mail.set(&folder, false);
                        mail.set(to.trim_matches('"'), true);
                    }
                }
                ["UID", "EXPUNGE", set] => {
                    let uids = uids(set);
                    google
                        .mail
                        .retain(|m| !uids.contains(&m.id) || !m.has("\\Deleted"));
                }
                ["APPEND", ..] => {}
                _ => done = "BAD what?",
            }
            reply += &format!("{tag} {done}\r\n");
            let _ = stream.write_all(reply.as_bytes());
        }
    })
}

fn serve_smtp(google: &Arc<Mutex<Google>>) -> String {
    let google = Arc::clone(google);
    listen(move |mut stream| {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut to = Vec::new();
        stream.write_all(b"220 ready\r\n").unwrap();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let answer = match line.split([' ', ':']).next().unwrap().trim() {
                "EHLO" => "250-fake\r\n250 AUTH PLAIN",
                "AUTH" => "235 welcome",
                "RCPT" => {
                    to.push(line.trim().to_owned());
                    "250 ok"
                }
                "DATA" => {
                    stream.write_all(b"354 go ahead\r\n").unwrap();
                    let mut text = String::new();
                    while !text.ends_with("\r\n.\r\n") {
                        reader.read_line(&mut text).unwrap();
                    }
                    google
                        .lock()
                        .unwrap()
                        .sent
                        .push((std::mem::take(&mut to), text));
                    "250 ok"
                }
                _ => "250 ok",
            };
            let _ = write!(stream, "{answer}\r\n");
        }
    })
}

/// Someone's computer.
struct User {
    dir: PathBuf,
    google: Arc<Mutex<Google>>,
    servers: [(&'static str, String); 4],
}

impl Drop for User {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl User {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("gmail-cli-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let google = Google::with_mail();
        Self {
            dir,
            servers: [
                ("GMAIL_TEST_API", serve_api(&google)),
                ("GMAIL_TEST_IMAP", serve_imap(&google)),
                ("GMAIL_TEST_SMTP", serve_smtp(&google)),
                ("GMAIL_TEST_MCP", serve_api(&google)),
            ],
            google,
        }
    }

    /// Signed in with a personal app.
    fn with_google() -> Self {
        let user = Self::new();
        let out = user.login("4/good");
        assert!(out.status.success(), "{}", errors(&out));
        user
    }

    /// Signed in with an app password.
    fn with_app_password() -> Self {
        let user = Self::new();
        {
            // The labels of the API are something else over IMAP.
            let mut google = user.google();
            google.mail[0].labels = vec!["[Gmail]/Todos".into(), "\\Inbox".into()];
            google.mail[1].labels = vec!["[Gmail]/Todos".into(), "\\Inbox".into(), "\\Seen".into()];
        }
        let out = user.run_with(
            &["login", "--method", "app-password"],
            &format!("{ME}\nabcd efgh ijkl mnop\n"),
        );
        assert!(out.status.success(), "{}", errors(&out));
        user
    }

    fn google(&self) -> MutexGuard<'_, Google> {
        self.google.lock().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gmail"));
        command
            .args(args)
            .current_dir(&self.dir)
            .env("GMAIL_DIR", self.dir.join("config"))
            .env("GMAIL_NO_KEYRING", "1")
            .env_remove("GMAIL_ACCOUNT")
            .envs(self.servers.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run_with(&self, args: &[&str], input: &str) -> Output {
        finish(self.command(args), input)
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run_with(args, "");
        assert!(out.status.success(), "{args:?}: {}", errors(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run_with(args, "");
        assert!(!out.status.success(), "{args:?} worked");
        errors(&out)
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(&[args, &["--json"]].concat())).unwrap()
    }

    /// Signs in with a personal app.
    fn login(&self, code: &str) -> Output {
        let file = self.dir.join("client_secret_1.json");
        let client = json!({ "installed": { "client_id": "id", "client_secret": "secret" } });
        std::fs::write(&file, client.to_string()).unwrap();
        let args = [
            "login",
            "--no-browser",
            "--client-file",
            file.to_str().unwrap(),
        ];
        self.sign_in(&args, code)
    }

    /// Signs in as with a browser on another computer: opens the link, and pastes the address it
    /// ends at.
    fn sign_in(&self, args: &[&str], code: &str) -> Output {
        let mut child = self.command(args).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let link = lines
            .find_map(|l| Url::parse(l.unwrap().trim()).ok())
            .expect("no link");
        let asked: HashMap<_, _> = link.query_pairs().into_owned().collect();
        assert_eq!(link.host_str(), Some("accounts.google.com"));
        assert_eq!(asked["scope"], SCOPES);
        assert_eq!(asked["code_challenge_method"], "S256");
        self.google().challenge.clone_from(&asked["code_challenge"]);

        let mut address = Url::parse(&asked["redirect_uri"]).unwrap();
        address
            .query_pairs_mut()
            .append_pair("state", &asked["state"])
            .append_pair("code", code);
        writeln!(child.stdin.take().unwrap(), "{address}").unwrap();
        // The program must be able to print the rest.
        lines.for_each(drop);
        child.wait_with_output().unwrap()
    }
}

fn finish(mut command: Command, input: &str) -> Output {
    let mut child = command.spawn().unwrap();
    // Fails if the program ended without reading, which is fine.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn errors(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn signs_in_and_out() {
    let user = User::with_google();
    assert_eq!(
        user.json(&["accounts"]),
        json!([{ "email": ME, "method": "personal", "current": true }])
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let secret = user.dir.join("config/secrets").join(format!("{ME}.json"));
        let mode = std::fs::metadata(secret).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    user.ok(&["logout"]);
    assert_eq!(user.google().count("POST /revoke"), 1);
    assert_eq!(user.json(&["accounts"]), json!([]));
    assert!(user.fails(&["inbox"]).contains("gmail login"));
    let left = std::fs::read_dir(user.dir.join("config/secrets")).unwrap();
    assert_eq!(left.count(), 0);
}

/// The app of a release comes from the environment of the build, and here it is the one that the
/// server expects. Without it, the program must say what else to do.
#[test]
fn signs_in_with_the_app_of_the_build() {
    let user = User::new();
    let args = ["--method", "google"];
    if option_env!("GMAIL_CLI_CLIENT_ID") == Some("id") {
        let out = user.sign_in(&[&["login", "--no-browser"], &args[..]].concat(), "4/good");
        assert!(out.status.success(), "{}", errors(&out));
        assert_eq!(user.json(&["accounts"])[0]["method"], "google");
        assert_eq!(user.json(&["inbox"])[0]["id"], "1a");
    } else if option_env!("GMAIL_CLI_CLIENT_ID").is_none() {
        let error = user.fails(&[&["login"], &args[..]].concat());
        assert!(error.contains("--method personal"), "{error}");
    }
}

#[test]
fn a_failed_sign_in_saves_nothing() {
    let user = User::new();
    let refusal = json!({ "error": "invalid_grant", "error_description": "Bad code" });
    user.google().broken.insert("/token", (400, refusal));
    let out = user.login("4/good");
    assert!(errors(&out).contains("Bad code"), "{}", errors(&out));
    assert_eq!(user.json(&["accounts"]), json!([]));
}

#[test]
fn reads_mail_with_google() {
    let user = User::with_google();
    let list = user.json(&["inbox"]);
    assert_eq!(list[0]["id"], "1a");
    assert_eq!(list[0]["subject"], "Café");
    assert_eq!(list[0]["snippet"], "It's here");
    assert_eq!(list[1]["subject"], "Offers");
    assert!(user.ok(&["inbox"]).contains("Ana"));

    let text = user.ok(&["read", "1A"]);
    assert!(
        text.contains("there") && text.contains("notes.txt"),
        "{text}"
    );
    assert!(!text.contains(['\x1b', '\x07']), "{text:?}");
    assert!(!user.google().mail[0].has("UNREAD"));
    assert_eq!(user.ok(&["read", "1a", "--raw"]), FIRST);
    assert_eq!(user.json(&["thread", "1a"]).as_array().unwrap().len(), 1);
    assert!(user.fails(&["read", "99"]).contains("99"));

    let folder = user.dir.join("files");
    let to = folder.to_str().unwrap();
    user.ok(&["download", "1a", "--to", to]);
    user.ok(&["download", "1a", "--to", to]);
    assert_eq!(
        std::fs::read_to_string(folder.join("notes.txt")).unwrap(),
        "the notes"
    );
    // The second one is next to the first, and neither is anywhere else.
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    assert!(!user.dir.join("notes.txt").exists());

    assert_eq!(user.json(&["stats"])["folders"]["inbox"]["total"], 2);
}

#[test]
fn writes_mail_with_google() {
    let user = User::with_google();
    let out = user.run_with(
        &["reply", "1a", "--all", "--bcc", "eve@example.com"],
        "Thanks!\n",
    );
    assert!(out.status.success(), "{}", errors(&out));
    {
        let google = user.google();
        let (info, text) = &google.sent[0];
        assert!(info[0].contains(r#""threadId":"1a""#), "{info:?}");
        assert!(text.contains("In-Reply-To: <first@example.com>"), "{text}");
        for wanted in ["ana@example.com", "bob@example.com", "Bcc: ", "Thanks!"] {
            assert!(text.contains(wanted), "no {wanted} in {text}");
        }
    }

    // Nothing leaves if a file is missing.
    let send = ["send", "--to", "ana@example.com", "-s", "Hi", "-b", "x"];
    let error = user.fails(&[&send[..], &["--attach", "missing.pdf"]].concat());
    assert!(error.contains("missing.pdf"), "{error}");
    assert_eq!(user.google().sent.len(), 1);

    // If nobody knows whether it was sent, it must not be sent again.
    user.google().broken.insert("/send", (503, json!({})));
    let before = user.google().count("messages/send");
    assert!(user.fails(&send).contains("may or may not be sent"));
    assert_eq!(user.google().count("messages/send"), before + 1);
}

#[test]
fn organizes_mail_with_google() {
    let user = User::with_google();
    let labels = || user.google().mail[0].labels.clone();
    user.ok(&["archive", "1a"]);
    assert_eq!(labels(), ["UNREAD"]);
    user.ok(&["label", "add", "work", "1a"]);
    user.ok(&["mark", "starred", "1a"]);
    user.ok(&["mark", "read", "1a"]);
    assert_eq!(labels(), ["Label_1", "STARRED"]);
    user.ok(&["trash", "1a", "--thread"]);
    assert!(labels().contains(&"TRASH".to_owned()));
    user.ok(&["restore", "1a"]);
    assert_eq!(labels(), ["Label_1", "STARRED", "INBOX"]);

    // A search can match a lot, so nothing happens without a yes.
    let error = user.fails(&["trash", "--query", "in:inbox"]);
    assert!(
        error.contains("2 messages") && error.contains("--yes"),
        "{error}"
    );
    assert!(!user.google().mail[1].has("TRASH"));
    user.ok(&["trash", "--query", "in:inbox", "--yes"]);
    assert!(user.google().mail.iter().all(|m| m.has("TRASH")));

    let refusal = json!({ "error": { "message": "Insufficient Permission" } });
    user.google().broken.insert("/batchDelete", (403, refusal));
    let error = user.fails(&["delete", "--forever", "--yes", "1a"]);
    assert!(error.contains("--allow-permanent-delete"), "{error}");
}

#[test]
fn changes_settings_with_google() {
    let user = User::with_google();
    user.ok(&[
        "filters",
        "create",
        "--from",
        "shop",
        "--label",
        "Work",
        "--archive",
    ]);
    let saved = user.google().settings["filters"].clone();
    assert_eq!(saved["criteria"], json!({ "from": "shop" }));
    assert_eq!(
        saved["action"],
        json!({ "addLabelIds": ["Label_1"], "removeLabelIds": ["INBOX"] })
    );
    let list = user.ok(&["filters"]);
    assert!(list.contains("label \"Work\", archive"), "{list}");

    user.ok(&["vacation", "on", "-m", "Away", "--until", "2027-01-31"]);
    assert!(user.ok(&["vacation"]).contains("Away"));
    user.ok(&["vacation", "off"]);
    let vacation = user.json(&["vacation"]);
    assert_eq!(vacation["enableAutoReply"], false);
    assert_eq!(vacation["responseBodyPlainText"], "Away");

    user.ok(&["signature", "set", "Me <3"]);
    assert_eq!(user.json(&["signature"])["html"], "Me &lt;3");
    assert!(user.ok(&["signature"]).contains("Me <3"));
}

#[test]
fn keeps_the_sign_in_fresh() {
    let user = User::with_google();
    // As if Google had ended the token early.
    user.google().tokens += 1;
    user.ok(&["inbox"]);

    user.google().tokens += 1;
    let refusal = json!({ "error": "invalid_grant", "error_description": "Revoked" });
    user.google().broken.insert("/token", (400, refusal));
    assert!(user.fails(&["inbox"]).contains("gmail login"));
}

#[cfg(unix)]
#[test]
fn a_draft_is_edited_and_sent_or_kept() {
    use std::os::unix::fs::PermissionsExt;
    let user = User::with_google();
    let editor = user.dir.join("editor.sh");
    std::fs::write(&editor, "#!/bin/sh\necho 'More text' >> \"$1\"\n").unwrap();
    std::fs::set_permissions(&editor, PermissionsExt::from_mode(0o700)).unwrap();
    let raw = "To: ana@example.com\r\nSubject: Plan\r\n\r\nSome text\r\n";
    user.google().mail.push(Mail::new(0x3c, &["DRAFT"], raw));
    let edit = || {
        let mut command = user.command(&["drafts", "edit", "3c"]);
        command.env_remove("VISUAL").env("EDITOR", &editor);
        finish(command, "y\n")
    };

    user.google().broken.insert(
        "messages/send",
        (400, json!({ "error": { "message": "No" } })),
    );
    let error = errors(&edit());
    let (_, kept) = error
        .split_once("your text is kept in ")
        .expect("the text is lost");
    let kept = kept.split(": Google says").next().unwrap();
    let kept = std::fs::read_to_string(kept).unwrap();
    assert!(
        kept.contains("Some text") && kept.contains("More text"),
        "{kept}"
    );
    assert!(user.google().mail.iter().any(|m| m.has("DRAFT")));

    user.google().broken.clear();
    let out = edit();
    assert!(out.status.success(), "{}", errors(&out));
    let google = user.google();
    assert!(google.sent[0].1.contains("More text"));
    assert!(!google.mail.iter().any(|m| m.has("DRAFT")));
}

#[test]
fn a_wrong_app_password_saves_nothing() {
    let user = User::new();
    let login = |password: &str| {
        let input = format!("{ME}\n{password}\n");
        errors(&user.run_with(&["login", "--method", "app-password"], &input))
    };
    assert!(login("my usual password").contains("16 letters"));
    assert_eq!(user.google().count("LOGIN"), 0);
    assert!(login("aaaa bbbb cccc dddd").contains("did not accept"));
    assert_eq!(user.json(&["accounts"]), json!([]));
}

#[test]
fn does_the_same_with_an_app_password() {
    let user = User::with_app_password();
    let list = user.json(&["inbox"]);
    assert_eq!(list.as_array().unwrap().len(), 2);
    let first = list
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "1a")
        .unwrap();
    assert_eq!(first["subject"], "Café");
    assert_eq!(first["labels"], json!(["INBOX", "UNREAD"]));

    // Longer than a line, because of the accent.
    user.ok(&["search", "café"]);
    assert_eq!(user.google().count("CHARSET UTF-8 X-GM-RAW café"), 1);
    // A quote cannot end the text early.
    user.ok(&["search", "subject:\"a b\""]);
    assert_eq!(user.google().count(r#"X-GM-RAW "subject:\"a b\"""#), 1);

    assert!(user.ok(&["read", "1a"]).contains("there"));
    assert!(user.google().mail[0].has("\\Seen"));
    user.ok(&["label", "add", "Año", "1a"]);
    assert!(user.google().mail[0].has("A&APE-o"));
    user.ok(&["archive", "1a"]);
    assert!(!user.google().mail[0].has("\\Inbox"));
    user.ok(&["restore", "1a"]);
    assert!(user.google().mail[0].has("\\Inbox") && user.google().mail[0].has("[Gmail]/Todos"));
    user.ok(&["trash", "1a"]);
    assert!(user.google().mail[0].has("[Gmail]/Papelera"));
    user.ok(&["restore", "1a"]);
    assert!(user.google().mail[0].has("INBOX"));

    user.ok(&[
        "reply",
        "2b",
        "-b",
        "No, thanks",
        "--bcc",
        "eve@example.com",
    ]);
    {
        let google = user.google();
        let (to, text) = &google.sent[0];
        assert_eq!(to.len(), 2, "{to:?}");
        assert!(text.contains("No, thanks"));
        assert!(!text.contains("eve@"), "the hidden recipient shows: {text}");
    }

    user.ok(&["delete", "--forever", "--yes", "2b"]);
    assert_eq!(user.google().mail.len(), 1);
    assert_eq!(user.json(&["stats"])["messages"], 7);
    assert!(
        user.fails(&["filters"])
            .contains("gmail login --method personal")
    );

    let out = user.run_with(&["logout"], "");
    assert!(String::from_utf8_lossy(&out.stdout).contains("myaccount.google.com/apppasswords"));
    assert_eq!(user.json(&["accounts"]), json!([]));
}

/// An MCP client, such as an AI agent, that runs `gmail mcp`.
struct Agent {
    child: std::process::Child,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
}

impl Agent {
    fn start(user: &User, capabilities: Value) -> (Self, Value) {
        let mut child = user.command(&["mcp"]).spawn().unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut agent = Self { child, lines };
        let hello = agent.ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-11-25", "capabilities": capabilities,
                        "clientInfo": { "name": "test", "version": "1" } } }));
        agent.say(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        (agent, hello["result"].clone())
    }

    fn say(&mut self, message: Value) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
    }

    fn read(&mut self) -> Value {
        serde_json::from_str(&self.lines.next().expect("no answer").unwrap()).unwrap()
    }

    /// Sends a request, and gives what comes back that is not a notification.
    fn ask(&mut self, message: Value) -> Value {
        self.say(message);
        loop {
            let answer = self.read();
            if answer.get("id").is_some() {
                return answer;
            }
        }
    }

    fn tools(&mut self) -> Vec<String> {
        let list = self.ask(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
        let tools = list["result"]["tools"].as_array().unwrap().iter();
        tools
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    fn finish(mut self) {
        drop(self.child.stdin.take());
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn agents_use_gmail_through_google_mcp() {
    let user = User::with_google();
    assert!(user.fails(&["mcp"]).contains("gmail mcp login"));
    let file = user.dir.join("client_secret_1.json");
    let args = [
        "mcp",
        "login",
        "--no-browser",
        "--client-file",
        file.to_str().unwrap(),
    ];
    let out = user.sign_in(&args, "4/good");
    assert!(out.status.success(), "{}", errors(&out));

    let (mut agent, hello) = Agent::start(&user, json!({ "elicitation": {} }));
    assert_eq!(hello["protocolVersion"], "2025-11-25");
    assert!(hello["instructions"].as_str().unwrap().contains(ME));
    assert!(agent.tools().contains(&"send_message".to_owned()));

    // Sending asks the person first, through the client.
    let send = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": { "name": "send_message", "arguments": { "to": "ana@example.com" } } });
    let question = agent.ask(send.clone());
    assert_eq!(question["method"], "elicitation/create", "{question}");
    assert_eq!(question["params"]["message"], "Send to ana?");
    let allow = |id: &Value, choice: &str| {
        json!({ "jsonrpc": "2.0", "id": id,
        "result": { "action": "accept", "content": { "approval_choice": choice } } })
    };
    let sent = agent.ask(allow(&question["id"], "ALLOW_ONCE"));
    assert_eq!(
        (
            sent["id"].clone(),
            sent["result"]["content"][0]["text"].clone()
        ),
        (json!(3), json!("Sent"))
    );
    let question = agent.ask(send);
    let refused = agent.ask(allow(&question["id"], "DENY_ONCE"));
    assert_eq!(refused["result"]["isError"], true);
    assert_eq!(user.google().sent.len(), 1);

    // Answers can also come as a stream, with notifications before them.
    user.google().stream = true;
    agent.say(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": { "name": "search_threads", "arguments": { "query": "is:unread" } } }));
    assert_eq!(agent.read()["method"], "notifications/progress");
    assert_eq!(
        agent.read()["result"]["content"][0]["text"],
        "did search_threads"
    );
    agent.finish();

    // A client that cannot ask gets Google's tools without sending.
    let (mut agent, hello) = Agent::start(&user, json!({}));
    assert!(
        hello["instructions"]
            .as_str()
            .unwrap()
            .contains("Write drafts")
    );
    assert!(!agent.tools().contains(&"send_message".to_owned()));
    agent.finish();

    // Signing out ends the access of agents too.
    user.ok(&["logout"]);
    assert_eq!(user.google().count("POST /revoke"), 2);
    assert!(user.fails(&["mcp"]).contains("gmail login"));
}
