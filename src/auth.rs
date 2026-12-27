//! Signing in: with Google in the browser, or with an app password.

use std::fmt;
use std::io::{ErrorKind, IsTerminal, Read, Write, stdin};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::http::Method as HttpMethod;
use url::Url;

use crate::api;
use crate::imap::Imap;
use crate::mail::{self, clean_line};
use crate::store::{Access, Account, Client, Method, Secret, Store};
use crate::{BLUE, GREEN, YELLOW, ask, confirm, say};

/// Read, send, label, archive and trash. It cannot delete for good.
const MODIFY: &str = "https://www.googleapis.com/auth/gmail.modify";
/// Filters, the vacation reply and signatures.
const SETTINGS: &str = "https://www.googleapis.com/auth/gmail.settings.basic";
/// Everything, permanent deletion included.
const FULL: &str = "https://mail.google.com/";

const PERSONAL_PAGE: &str = "https://console.cloud.google.com/auth/overview/personal";
/// The same, for an app that AI agents sign in with. It also turns on Google's MCP servers.
const AGENT_PAGE: &str = "https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp&clientType=desktop&isAgent=true";
const APP_PASSWORDS_PAGE: &str = "https://myaccount.google.com/apppasswords";
const CONNECTIONS_PAGE: &str = "https://myaccount.google.com/connections";

/// How long the browser may take.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// The app this project registered with Google. Google does not allow its credentials in public
/// code, so only the builds made for a release have them.
fn shared_client() -> Option<Client> {
    let id = option_env!("GMAIL_CLI_CLIENT_ID").filter(|v| !v.is_empty())?;
    let secret = option_env!("GMAIL_CLI_CLIENT_SECRET").filter(|v| !v.is_empty())?;
    Some(Client {
        id: id.to_owned(),
        secret: secret.to_owned(),
    })
}

/// The app of this project for AI agents. Google wants agents to sign in with an app of their own.
fn shared_agent_client() -> Option<Client> {
    let id = option_env!("GMAIL_CLI_AGENT_CLIENT_ID").filter(|v| !v.is_empty())?;
    let secret = option_env!("GMAIL_CLI_AGENT_CLIENT_SECRET").filter(|v| !v.is_empty())?;
    Some(Client {
        id: id.to_owned(),
        secret: secret.to_owned(),
    })
}

/// A request that did not work.
#[derive(Debug)]
pub struct Failure {
    /// The HTTP status, or 0 if no answer came.
    pub status: u16,
    reason: String,
    message: String,
    /// Where to turn on the Gmail API, if that is what is missing.
    activate: Option<String>,
    /// The request may have been carried out all the same.
    unclear: bool,
}

impl std::error::Error for Failure {}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            0 => write!(f, "cannot reach Google: {}", self.message),
            _ if self.message.is_empty() => write!(f, "Google answered with error {}", self.status),
            _ => write!(f, "Google says: {}", self.message),
        }
    }
}

impl Failure {
    #[expect(clippy::needless_pass_by_value, reason = "passed to map_err")]
    pub fn network(e: ureq::Error) -> Self {
        let never_left = match &e {
            ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
            ureq::Error::Io(e) => matches!(
                e.kind(),
                ErrorKind::ConnectionRefused
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::HostUnreachable
            ),
            ureq::Error::Timeout(which) => {
                matches!(which, ureq::Timeout::Resolve | ureq::Timeout::Connect)
            }
            _ => false,
        };
        Self {
            status: 0,
            reason: String::new(),
            message: e.to_string(),
            activate: None,
            unclear: !never_left,
        }
    }

    pub fn unreadable(status: u16) -> Self {
        Self {
            status,
            reason: String::new(),
            message: "something that is not an answer".to_owned(),
            activate: None,
            unclear: true,
        }
    }

    pub fn from_reply(status: u16, text: &[u8]) -> Self {
        let reply: Value = serde_json::from_slice(text).unwrap_or_default();
        let error = &reply["error"];
        let text = |value: &Value| value.as_str().map(clean_line).unwrap_or_default();
        // The API sends an object here, and the sign-in service a word.
        let (reason, message) = match error {
            Value::String(reason) => (clean_line(reason), text(&reply["error_description"])),
            _ => (text(&error["errors"][0]["reason"]), text(&error["message"])),
        };
        let details = || error["details"].as_array().into_iter().flatten();
        // The older APIs say it with a word of their own, and the newer ones in the details.
        let is_off =
            reason == "accessNotConfigured" || details().any(|d| d["reason"] == "SERVICE_DISABLED");
        let link = details()
            .find_map(|d| d["metadata"]["activationUrl"].as_str())
            .or_else(|| error["errors"][0]["extendedHelp"].as_str())
            .filter(|link| link.starts_with("https://console."));
        Self {
            status,
            activate: is_off.then(|| {
                link.unwrap_or("https://console.cloud.google.com/apis/library/gmail.googleapis.com")
                    .to_owned()
            }),
            reason,
            message,
            unclear: status >= 500,
        }
    }

    /// Google asks to slow down, and did nothing.
    pub fn is_busy(&self) -> bool {
        self.status == 429
            || matches!(
                self.reason.as_str(),
                "rateLimitExceeded" | "userRateLimitExceeded"
            )
    }

    /// The request may have been carried out all the same.
    pub fn is_unclear(&self) -> bool {
        self.unclear
    }
}

/// Where a test sends requests instead. Only in builds for development, because whoever chooses
/// the server gets the password.
pub fn test_server(name: &str) -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    } else {
        None
    }
}

fn server(default: &str) -> Result<Url> {
    let address = test_server("GMAIL_TEST_API").unwrap_or_else(|| default.to_owned());
    Url::parse(&address).with_context(|| format!("{address} is not a web address"))
}

pub fn api_url() -> Result<Url> {
    server("https://gmail.googleapis.com/")
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .https_only(test_server("GMAIL_TEST_API").is_none())
        .user_agent(concat!("gmail-cli/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_send_body(Some(Duration::from_secs(300)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_recv_body(Some(Duration::from_secs(300)))
        .build()
        .into()
}

/// 32 random bytes as text.
pub fn random() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).context("no random numbers")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The lasting permission of one account.
#[derive(Clone)]
pub struct Grant {
    client: Client,
    refresh_token: String,
}

impl Grant {
    pub fn new(client: Client, refresh_token: String) -> Self {
        Self {
            client,
            refresh_token,
        }
    }

    pub fn refresh(&self, agent: &ureq::Agent) -> Result<Access> {
        let form = [
            ("client_id", self.client.id.as_str()),
            ("client_secret", &self.client.secret),
            ("refresh_token", &self.refresh_token),
            ("grant_type", "refresh_token"),
        ];
        match ask_token(agent, &form) {
            Ok(tokens) => Ok(tokens.access()),
            Err(e) if e.reason == "invalid_grant" => Err(anyhow!(
                "Google no longer accepts this sign-in: it expired or was revoked. \
                 Sign in again with: gmail login"
            )),
            Err(e) => Err(e.into()),
        }
    }
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    #[serde(default)]
    scope: String,
}

impl Tokens {
    fn access(&self) -> Access {
        Access {
            token: self.access_token.clone(),
            expires: chrono::Utc::now().timestamp() + self.expires_in,
        }
    }
}

fn ask_token(agent: &ureq::Agent, form: &[(&str, &str)]) -> Result<Tokens, Failure> {
    let url = server("https://oauth2.googleapis.com/")
        .and_then(|url| Ok(url.join("token")?))
        .map_err(|_| Failure::unreadable(0))?;
    let mut reply = agent
        .post(url.as_str())
        .send_form(form.iter().copied())
        .map_err(Failure::network)?;
    let status = reply.status().as_u16();
    let text = reply.body_mut().read_to_vec().map_err(Failure::network)?;
    if status != 200 {
        return Err(Failure::from_reply(status, &text));
    }
    serde_json::from_slice(&text).map_err(|_| Failure::unreadable(status))
}

pub struct Options {
    pub method: Option<Method>,
    /// The file that Google gives for a personal app.
    pub client_file: Option<PathBuf>,
    pub no_browser: bool,
    pub permanent_delete: bool,
}

/// Signs an account in, and saves it.
pub fn login(store: &Store, options: &Options) -> Result<Account> {
    let method = match options.method {
        Some(method) => method,
        None if options.client_file.is_some() => Method::Personal,
        None => choose_method()?,
    };
    let account = match method {
        Method::AppPassword => with_app_password(store, options)?,
        Method::Google => {
            let client = shared_client().context(
                "this build has no Google app of its own. Use one of the other two ways: \
                 gmail login --method personal, or --method app-password",
            )?;
            with_google(store, options, method, client, None)?
        }
        Method::Personal => {
            let (client, file) =
                personal_client(options.client_file.as_deref(), options.no_browser, false)?;
            with_google(store, options, method, client, file.as_deref())?
        }
    };
    say(GREEN, &format!("✓ Signed in as {}", account.email));
    if account.in_file {
        say(
            YELLOW,
            &format!(
                "This computer has no system keyring, so the sign-in is in a file that only you \
                 can read:\n  {}",
                store.dir().join("secrets").display()
            ),
        );
    }
    Ok(account)
}

fn choose_method() -> Result<Method> {
    ensure!(
        stdin().is_terminal(),
        "choose how to sign in: gmail login --method google, personal or app-password"
    );
    let has_shared = shared_client().is_some();
    println!("How do you want to sign in?\n");
    println!(
        "  1  Sign in with Google   Approve in your browser{}",
        if has_shared {
            ""
        } else {
            " (not available in this build)"
        }
    );
    println!("  2  Personal setup        Create your own free Google app first, once per account");
    println!("  3  App password          Paste a password from Google. Needs 2-step verification,");
    println!("                           and cannot change filters, vacation reply or signature\n");
    let default = if has_shared { "1" } else { "2" };
    loop {
        let choice = ask(&format!("Choose 1, 2 or 3 [{default}]: "))?;
        match if choice.is_empty() { default } else { &choice } {
            "1" if has_shared => return Ok(Method::Google),
            "1" => say(YELLOW, "This build cannot do that yet. Choose 2 or 3."),
            "2" => return Ok(Method::Personal),
            "3" => return Ok(Method::AppPassword),
            _ => {}
        }
    }
}

/// Opens a page for the user, and always shows where it is.
fn open(link: &str, no_browser: bool) {
    if no_browser || !start_browser(link) {
        println!("Open this page in a browser:\n\n  {link}\n");
    } else {
        println!("Opening your browser. If nothing happens, open this page:\n\n  {link}\n");
    }
}

fn start_browser(link: &str) -> bool {
    // A browser that was not running yet starts as part of this terminal, and would close with it.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let started = Command::new("xdg-open")
            .arg(link)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if started.is_ok() {
            return true;
        }
    }
    webbrowser::open(link).is_ok()
}

/// Whether the browser would open on another computer than the one in front of the user.
fn is_remote() -> bool {
    let is_set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    is_set("SSH_CONNECTION") && !is_set("DISPLAY") && !is_set("WAYLAND_DISPLAY")
}

/// The user's own app, and the file it came from.
fn personal_client(
    client_file: Option<&Path>,
    no_browser: bool,
    for_agents: bool,
) -> Result<(Client, Option<PathBuf>)> {
    if let Some(file) = client_file {
        return Ok((read_client(file)?, None));
    }
    let command = if for_agents {
        "gmail mcp login"
    } else {
        "gmail login"
    };
    ensure!(
        stdin().is_terminal(),
        "name the file that Google gave you: {command} --client-file <file>"
    );
    if for_agents {
        say(
            BLUE,
            "First, create a Google app for AI agents. It is free, and only you can use it.\n",
        );
    } else {
        say(
            BLUE,
            "First, create your own Google app. It is free, and only you can use it.\n",
        );
    }
    println!("  1. Sign in with the Gmail account you want to use here");
    println!("  2. Choose \"Desktop app\" as the application type");
    if for_agents {
        println!("     Keep \"Use this client for an AI-powered agent\" ticked");
    }
    println!("  3. Accept the terms and click Continue");
    println!("  4. Click \"Download JSON\" before you close the window\n");
    let began = SystemTime::now();
    let page = if for_agents {
        AGENT_PAGE
    } else {
        PERSONAL_PAGE
    };
    open(page, no_browser || is_remote());
    loop {
        let typed = ask("Press Enter when it is downloaded, or type where the file is: ")?;
        let file = if typed.is_empty() {
            match newest_download() {
                Some((file, changed)) => {
                    let question = format!("Use {}?", file.display());
                    if changed < began && !confirm(&question)? {
                        continue;
                    }
                    file
                }
                None => {
                    say(
                        YELLOW,
                        "There is no client_secret file in your downloads yet.",
                    );
                    continue;
                }
            }
        } else {
            PathBuf::from(typed.trim_matches(['"', '\'']))
        };
        match read_client(&file) {
            Ok(client) => return Ok((client, Some(file))),
            Err(e) => say(YELLOW, &format!("{e:#}")),
        }
    }
}

fn read_client(file: &Path) -> Result<Client> {
    #[derive(Deserialize)]
    struct Download {
        installed: Option<Installed>,
        web: Option<Value>,
    }
    #[derive(Deserialize)]
    struct Installed {
        client_id: String,
        client_secret: String,
    }
    let text = mail::File::open(file)?.bytes;
    let download: Download = serde_json::from_slice(&text).with_context(|| {
        format!(
            "{} is not the file that Google gives for an app",
            file.display()
        )
    })?;
    ensure!(
        download.web.is_none(),
        "this app is a \"Web application\". Create one of the type \"Desktop app\""
    );
    let app = download
        .installed
        .with_context(|| format!("{} has no \"Desktop app\" in it", file.display()))?;
    Ok(Client {
        id: app.client_id,
        secret: app.client_secret,
    })
}

fn newest_download() -> Option<(PathBuf, SystemTime)> {
    std::fs::read_dir(downloads()?)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let is_client = name.starts_with("client_secret") && name.ends_with(".json");
            let changed = entry.metadata().ok()?.modified().ok()?;
            is_client.then(|| (entry.path(), changed))
        })
        .max_by_key(|(_, changed)| *changed)
}

pub fn downloads() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    // The folder has another name on Linux in other languages.
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map_or_else(|| home.join(".config"), PathBuf::from)
        .join("user-dirs.dirs");
    let named = std::fs::read_to_string(config).ok().and_then(|text| {
        let line = (text.lines()).find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
        let path = line.trim_matches('"');
        Some(match path.strip_prefix("$HOME/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(path),
        })
    });
    Some(named.unwrap_or_else(|| home.join("Downloads")))
}

fn with_google(
    store: &Store,
    options: &Options,
    method: Method,
    client: Client,
    downloaded: Option<&Path>,
) -> Result<Account> {
    let agent = agent();
    let mailbox = if options.permanent_delete {
        FULL
    } else {
        MODIFY
    };
    let tokens = approve(&agent, &client, &[mailbox, SETTINGS], options.no_browser)?;
    let granted: Vec<&str> = tokens.scope.split(' ').collect();
    ensure!(
        [mailbox, SETTINGS].iter().all(|s| granted.contains(s)),
        "not all of the permissions were given. Sign in again and tick every box that Google shows"
    );
    let refresh_token = tokens
        .refresh_token
        .clone()
        .context("Google gave no lasting permission. Try to sign in again")?;

    let access = tokens.access();
    let email = whose(&agent, &access.token, options.no_browser)?;
    let secret = Secret::Oauth {
        client,
        refresh_token,
    };
    let account = store.add(&email, method, &secret)?;
    store.set_access(&account, &access);
    if let Some(file) = downloaded {
        say(
            BLUE,
            &format!(
                "You can delete this file now, it is saved: {}",
                file.display()
            ),
        );
    }
    Ok(account)
}

/// Asks the user for permission in the browser.
fn approve(
    agent: &ureq::Agent,
    client: &Client,
    scopes: &[&str],
    no_browser: bool,
) -> Result<Tokens> {
    let no_browser = no_browser || is_remote();
    let listener = TcpListener::bind(("127.0.0.1", 0)).context("cannot wait for the browser")?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let (state, verifier) = (random()?, random()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    let mut link = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    link.query_pairs_mut().extend_pairs([
        ("client_id", client.id.as_str()),
        ("redirect_uri", &redirect),
        ("response_type", "code"),
        ("scope", &scopes.join(" ")),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
        ("access_type", "offline"),
        ("prompt", "consent select_account"),
    ]);

    say(BLUE, "Now allow gmail-cli to use your mailbox.\n");
    open(link.as_str(), no_browser);
    let code = if no_browser {
        println!("At the end, the browser shows a page that cannot be reached. That is expected.");
        let address = ask("Copy the whole address of that page and paste it here: ")?;
        let address = Url::parse(&address).context("this is not the address of a page")?;
        code_in(&address, &state).context("this address is not from this sign-in")??
    } else {
        println!("Waiting for you to finish in the browser...");
        wait_for_code(&listener, &state)?
    };
    let form = [
        ("client_id", client.id.as_str()),
        ("client_secret", &client.secret),
        ("code", &code),
        ("code_verifier", &verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", &redirect),
    ];
    ask_token(agent, &form).map_err(|e| anyhow::Error::from(e).context("cannot finish signing in"))
}

/// What Google sent along with the user, unless the address is about something else.
fn code_in(address: &Url, state: &str) -> Option<Result<String>> {
    let get = |name: &str| {
        let pair = address.query_pairs().find(|(key, _)| key == name)?;
        Some(pair.1.into_owned())
    };
    // Any page the user has open can send requests here, but cannot know this.
    if get("state")? != state {
        return None;
    }
    Some(match (get("code"), get("error").as_deref()) {
        (Some(code), None) => Ok(code),
        (_, Some("access_denied")) => Err(anyhow!("you did not give permission")),
        (_, error) => Err(anyhow!(
            "Google refused the sign-in: {}",
            clean_line(error.unwrap_or("no reason given"))
        )),
    })
}

fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String> {
    listener.set_nonblocking(true)?;
    let began = Instant::now();
    while began.elapsed() < PATIENCE {
        match listener.accept() {
            Ok((stream, _)) => {
                // Browsers also open connections that they never use.
                if let Ok(Some(answer)) = serve(stream, state) {
                    return answer;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e).context("cannot wait for the browser"),
        }
    }
    bail!("nobody finished the sign-in in the browser")
}

/// Answers one request of the browser.
fn serve(mut stream: TcpStream, state: &str) -> std::io::Result<Option<Result<String>>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut request = Vec::new();
    let mut buffer = [0; 2048];
    while !request.windows(2).any(|w| w == b"\r\n") && request.len() < 16 * 1024 {
        match stream.read(&mut buffer)? {
            0 => break,
            n => request.extend_from_slice(&buffer[..n]),
        }
    }
    let request = String::from_utf8_lossy(&request);
    let path = request.split(' ').nth(1).unwrap_or("/");
    let address = Url::parse("http://127.0.0.1").and_then(|base| base.join(path));
    let answer = address.ok().and_then(|address| code_in(&address, state));
    let (status, text) = match &answer {
        Some(Ok(_)) => (
            "200 OK",
            "You can close this page and go back to the terminal.",
        ),
        Some(Err(_)) => ("200 OK", "Not signed in. Go back to the terminal."),
        None => ("404 Not Found", "Nothing here."),
    };
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>gmail-cli</title>\
         <body style=\"font:18px system-ui;margin:20vh auto;max-width:30em;text-align:center\">\
         <p>{text}</p>"
    );
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
        page.len()
    )?;
    stream.flush()?;
    Ok(answer)
}

/// The address of the mailbox, once the Gmail API is on for the user's app.
fn whose(agent: &ureq::Agent, token: &str, no_browser: bool) -> Result<String> {
    let url = api_url()?.join("gmail/v1/users/me/profile")?;
    let look = || api::request(agent, token, &HttpMethod::GET, &url, None);
    let profile = when_on("the Gmail API", no_browser, look)?;
    let email = profile["emailAddress"].as_str();
    Ok(email
        .context("Google did not say whose mailbox this is")?
        .to_owned())
}

/// What `look` gives once `what` is turned on for the user's app, which they are asked to do.
fn when_on<T>(what: &str, no_browser: bool, look: impl Fn() -> Result<T, Failure>) -> Result<T> {
    let mut found = look();
    while let Err(Failure {
        activate: Some(link),
        ..
    }) = &found
    {
        ensure!(
            stdin().is_terminal(),
            "{what} is off for this app. Turn it on, then sign in again: {link}"
        );
        say(
            BLUE,
            &format!("\nOne last step: turn on {what} for your app. Click Enable.\n"),
        );
        open(link, no_browser || is_remote());
        ask("Press Enter when it is on: ")?;
        println!("Checking. Google can take a minute or two to notice...");
        for _ in 0..12 {
            found = look();
            if !matches!(&found, Err(e) if e.activate.is_some()) {
                break;
            }
            thread::sleep(Duration::from_secs(5));
        }
    }
    Ok(found?)
}

/// Signs AI agents in to an account, with an app of their own as Google asks.
pub fn agent_login(
    store: &Store,
    account: &Account,
    client_file: Option<&Path>,
    no_browser: bool,
) -> Result<()> {
    let (client, downloaded) = match (shared_agent_client(), client_file) {
        (Some(client), None) => (client, None),
        _ => personal_client(client_file, no_browser, true)?,
    };
    let agent = agent();
    say(
        BLUE,
        &format!(
            "Sign in as {}, the account that agents will use.\n",
            account.email
        ),
    );
    let tokens = approve(&agent, &client, &[MODIFY, SETTINGS], no_browser)?;
    let granted: Vec<&str> = tokens.scope.split(' ').collect();
    ensure!(
        [MODIFY, SETTINGS].iter().all(|s| granted.contains(s)),
        "not all of the permissions were given. Sign in again and tick every box that Google shows"
    );
    let refresh_token = tokens
        .refresh_token
        .clone()
        .context("Google gave no lasting permission. Try to sign in again")?;
    let access = tokens.access();
    let email = whose(&agent, &access.token, no_browser)?;
    ensure!(
        email.eq_ignore_ascii_case(&account.email),
        "you signed in as {email}, but agents were to use {}. Sign in again with that account",
        account.email
    );
    when_on("Google's Gmail MCP server", no_browser, || {
        crate::mcp::check(&agent, &access.token)
    })
    .map_err(|e| {
        e.context(
            "Google's Gmail MCP server refused this app. In Google's console, check that \
             \"Use this client for an AI-powered agent\" is ticked for it",
        )
    })?;
    let secret = Secret::Oauth {
        client,
        refresh_token,
    };
    store.set_agent(account, &secret)?;
    store.set_agent_access(account, &access);
    say(GREEN, &format!("✓ AI agents can now use {}", account.email));
    if let Some(file) = downloaded {
        say(
            BLUE,
            &format!(
                "You can delete this file now, it is saved: {}",
                file.display()
            ),
        );
    }
    println!(
        "\nAdd it to your agent as an MCP server that runs: gmail -a {email} mcp\n\
         For Claude Code: claude mcp add gmail -- gmail -a {email} mcp",
        email = account.email
    );
    Ok(())
}

fn with_app_password(store: &Store, options: &Options) -> Result<Account> {
    let is_terminal = stdin().is_terminal();
    let email = loop {
        match one_address(&ask("Gmail address: ")?) {
            Ok(email) => break email,
            Err(e) if is_terminal => say(YELLOW, &format!("{e:#}")),
            Err(e) => return Err(e),
        }
    };
    if is_terminal {
        println!(
            "\nCreate an app password for gmail-cli. Google asks for 2-step verification first."
        );
        open(APP_PASSWORDS_PAGE, options.no_browser || is_remote());
        println!("Copy it, and paste it here. {PASTE}\n");
    }
    loop {
        let typed = if is_terminal {
            ask_secret("App password: ")?
        } else {
            ask("App password: ")?
        };
        let checked = app_password(&typed)
            .and_then(|password| Imap::connect(&email, &password).map(|_| password));
        match checked {
            Ok(password) => {
                return store.add(&email, Method::AppPassword, &Secret::AppPassword(password));
            }
            Err(e) if is_terminal => say(
                YELLOW,
                &format!("{e:#}\nTry again, or press Ctrl+C to stop.\n"),
            ),
            Err(e) => return Err(e),
        }
    }
}

const PASTE: &str = if cfg!(target_os = "macos") {
    "Command+V pastes."
} else {
    "In most terminals, Ctrl+Shift+V or the right mouse button pastes, and Ctrl+V does not."
};

/// Asks for something that must not be shown, with a star for each character so that it is clear
/// that something arrived.
fn ask_secret(question: &str) -> Result<String> {
    eprint!("{question}");
    std::io::stderr().flush()?;
    let stars = rpassword::ConfigBuilder::new()
        .password_feedback_mask('*')
        .build();
    rpassword::read_password_with_config(stars).context("cannot read the password")
}

fn one_address(text: &str) -> Result<String> {
    match mail::people(text)?.as_slice() {
        [person] => Ok(person.email.clone()),
        _ => bail!("type one email address"),
    }
}

/// An app password as Gmail takes it. Google shows it in groups of four.
fn app_password(typed: &str) -> Result<String> {
    let password: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    ensure!(!password.is_empty(), "nothing was pasted. {PASTE}");
    ensure!(
        password.len() == 16 && password.chars().all(|c| c.is_ascii_alphanumeric()),
        "an app password has 16 letters, and this has {}. Your normal password does not work here",
        password.chars().count()
    );
    Ok(password)
}

/// Ends the access of an account, here and at Google.
pub fn logout(store: &Store, account: &Account) -> Result<()> {
    let email = &account.email;
    let revoked = match store.secret(account) {
        Ok(Secret::Oauth { refresh_token, .. }) => revoke(&refresh_token),
        Ok(Secret::AppPassword(_)) => Err(anyhow!("only you can remove an app password")),
        Err(e) => Err(e),
    };
    // The sign-in of AI agents ends with that of the account.
    let agents = match store.agent(account) {
        Ok(Some(Secret::Oauth { refresh_token, .. })) => Some(revoke(&refresh_token)),
        _ => None,
    };
    store.remove(email)?;
    if let Some(Err(e)) = agents {
        say(
            YELLOW,
            &format!("Google may still allow AI agents in: {e:#}\nEnd it here: {CONNECTIONS_PAGE}"),
        );
    }
    say(GREEN, &format!("✓ Signed out of {email} on this computer"));
    match (revoked, account.method) {
        (Ok(()), _) => println!("Google has ended the access of the app."),
        (Err(_), Method::AppPassword) => {
            println!("The app password still works. Remove it here: {APP_PASSWORDS_PAGE}");
        }
        (Err(e), _) => say(
            YELLOW,
            &format!("Google may still allow access: {e:#}\nEnd it here: {CONNECTIONS_PAGE}"),
        ),
    }
    Ok(())
}

fn revoke(token: &str) -> Result<()> {
    let url = server("https://oauth2.googleapis.com/")?.join("revoke")?;
    let mut reply = agent()
        .post(url.as_str())
        .send_form([("token", token)])
        .map_err(Failure::network)?;
    let status = reply.status().as_u16();
    let failure = Failure::from_reply(status, &reply.body_mut().read_to_vec()?);
    // Already revoked is just as good.
    if status == 200 || failure.reason == "invalid_token" {
        return Ok(());
    }
    Err(failure.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> Url {
        Url::parse(address).unwrap()
    }

    #[test]
    fn only_an_answer_to_this_sign_in_counts() {
        let code = |address: &str| code_in(&at(address), "right");
        assert_eq!(
            code("http://127.0.0.1/?state=right&code=4%2Fx")
                .unwrap()
                .unwrap(),
            "4/x"
        );
        assert!(code("http://127.0.0.1/?state=wrong&code=x").is_none());
        assert!(code("http://127.0.0.1/?code=x").is_none());
        assert!(code("http://127.0.0.1/favicon.ico").is_none());
        assert!(
            code("http://127.0.0.1/?state=right&error=access_denied")
                .unwrap()
                .is_err()
        );
    }

    #[test]
    fn the_browser_can_ask_for_other_things_first() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let browser = thread::spawn(move || {
            let ask = |path: &str| {
                let mut stream = TcpStream::connect(address).unwrap();
                write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                let mut reply = String::new();
                stream.read_to_string(&mut reply).unwrap();
                reply
            };
            drop(TcpStream::connect(address).unwrap());
            assert!(ask("/favicon.ico").contains("404"));
            assert!(ask("/?state=evil&code=evil").contains("404"));
            assert!(ask("/?state=s&code=good").contains("You can close"));
        });
        assert_eq!(wait_for_code(&listener, "s").unwrap(), "good");
        browser.join().unwrap();
    }

    #[test]
    fn says_where_to_turn_the_api_on() {
        let reply = br#"{"error": {"code": 403, "message": "Gmail API has not been used",
            "errors": [{"reason": "accessNotConfigured",
                "extendedHelp": "https://console.developers.google.com"}],
            "details": [{"reason": "SERVICE_DISABLED", "metadata":
                {"activationUrl": "https://console.developers.google.com/x?project=1"}}]}}"#;
        let failure = Failure::from_reply(403, reply);
        assert_eq!(
            failure.activate.as_deref(),
            Some("https://console.developers.google.com/x?project=1")
        );
        assert!(!failure.is_busy() && !failure.is_unclear());

        let reply = br#"{"error": "invalid_grant", "error_description": "Expired"}"#;
        let failure = Failure::from_reply(400, reply);
        assert_eq!(failure.reason, "invalid_grant");
        assert_eq!(failure.to_string(), "Google says: Expired");
    }

    #[test]
    fn app_passwords_are_taken_as_google_shows_them() {
        let good = "abcdefghijklmnop";
        for typed in [
            good,
            "abcd efgh ijkl mnop",
            "abcd\u{a0}efgh\u{a0}ijkl\u{a0}mnop\r",
        ] {
            assert_eq!(app_password(typed).unwrap(), good);
        }
        // What Ctrl+V sends in a terminal.
        assert!(
            app_password("\u{16}")
                .unwrap_err()
                .to_string()
                .contains("nothing was pasted")
        );
        assert!(app_password("my password").is_err());
    }

    #[test]
    fn only_desktop_apps_are_accepted() {
        let dir = std::env::temp_dir().join(format!("gmail-cli-client-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("client_secret_1.json");
        let read = |json: &str| {
            std::fs::write(&file, json).unwrap();
            read_client(&file)
        };
        let app = read(r#"{"installed": {"client_id": "id", "client_secret": "s"}}"#).unwrap();
        assert_eq!((app.id.as_str(), app.secret.as_str()), ("id", "s"));
        assert!(read(r#"{"web": {"client_id": "id", "client_secret": "s"}}"#).is_err());
        assert!(read("hello").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
