//! Everything kept on this computer: the list of accounts and their secrets.
//!
//! Secrets live in the system keyring. Where there is none, such as on a server, they go in files
//! that only the user can read.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

const SERVICE: &str = "gmail-cli";

/// How an account signs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Method {
    /// The app registered with Google by this project.
    Google,
    /// The user's own Google Cloud project.
    Personal,
    AppPassword,
}

impl Method {
    pub fn says(self) -> &'static str {
        match self {
            Self::Google => "Google sign-in",
            Self::Personal => "personal setup",
            Self::AppPassword => "app password",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub email: String,
    pub method: Method,
    /// The secret is in a file because this computer has no keyring.
    #[serde(default)]
    pub in_file: bool,
}

/// The app that asks Google for access.
#[derive(Clone, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Secret {
    Oauth {
        client: Client,
        refresh_token: String,
    },
    AppPassword(String),
}

/// A short-lived token. Losing one only costs a request for another.
#[derive(Clone, Serialize, Deserialize)]
pub struct Access {
    pub token: String,
    /// Seconds since 1970.
    pub expires: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Accounts {
    current: Option<String>,
    accounts: Vec<Account>,
}

#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn open() -> Result<Self> {
        let dir = match std::env::var_os("GMAIL_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => config_home()?.join("gmail-cli"),
        };
        make_dir(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn list_path(&self) -> PathBuf {
        self.dir.join("accounts.json")
    }

    fn load(&self) -> Result<Accounts> {
        let path = self.list_path();
        match read_optional(&path)? {
            Some(json) => serde_json::from_slice(&json)
                .with_context(|| format!("{} is damaged", path.display())),
            None => Ok(Accounts::default()),
        }
    }

    fn save(&self, list: &Accounts) -> Result<()> {
        write(&self.list_path(), &serde_json::to_vec_pretty(list)?)
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        Ok(self.load()?.accounts)
    }

    pub fn current(&self) -> Result<Option<String>> {
        Ok(self.load()?.current)
    }

    /// The account called `query`, or part of it, or the current one.
    pub fn find(&self, query: Option<&str>) -> Result<Account> {
        let list = self.load()?;
        ensure!(
            !list.accounts.is_empty(),
            "you are not signed in, start with: gmail login"
        );
        let Some(query) = query.or(list.current.as_deref()) else {
            bail!("no account is selected, choose one with: gmail use <email>");
        };
        let query = query.to_lowercase();
        if let Some(exact) = list.accounts.iter().find(|a| a.email == query) {
            return Ok(exact.clone());
        }
        let mut found = list.accounts.iter().filter(|a| a.email.contains(&query));
        let account = found
            .next()
            .with_context(|| format!("no account matches \"{query}\", see: gmail accounts"))?;
        ensure!(
            found.next().is_none(),
            "several accounts match \"{query}\", type more of the address"
        );
        Ok(account.clone())
    }

    pub fn set_current(&self, email: &str) -> Result<()> {
        let mut list = self.load()?;
        list.current = Some(email.to_owned());
        self.save(&list)
    }

    /// Adds an account, or replaces how it signs in, and makes it the current one.
    pub fn add(&self, email: &str, method: Method, secret: &Secret) -> Result<Account> {
        let email = email.to_lowercase();
        let json = serde_json::to_vec(secret)?;
        self.forget_access(&email);
        let in_file = !keyring_set(&email, &json);
        if in_file {
            self.write_file(&email, &json)?;
        } else {
            // One left from when there was no keyring would be a stray copy.
            remove(&self.secret_path(&email)?)?;
        }
        let account = Account {
            email: email.clone(),
            method,
            in_file,
        };
        let mut list = self.load()?;
        list.accounts.retain(|a| a.email != email);
        list.accounts.push(account.clone());
        list.accounts.sort_by(|a, b| a.email.cmp(&b.email));
        list.current = Some(email);
        self.save(&list)?;
        Ok(account)
    }

    pub fn remove(&self, email: &str) -> Result<()> {
        self.forget_access(email);
        if let Some(entry) = keyring_entry(email) {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::v1::Error::NoEntry) => {}
                Err(e) => return Err(e).context("cannot remove the secret from the keyring"),
            }
        }
        remove(&self.secret_path(email)?)?;
        let agents = agent_name(email);
        self.forget_access(&agents);
        if let Some(entry) = keyring_entry(&agents) {
            let _ = entry.delete_credential();
        }
        remove(&self.secret_path(&agents)?)?;
        let mut list = self.load()?;
        list.accounts.retain(|a| a.email != email);
        if list.current.as_deref() == Some(email) {
            list.current = list.accounts.first().map(|a| a.email.clone());
        }
        self.save(&list)
    }

    pub fn secret(&self, account: &Account) -> Result<Secret> {
        let email = &account.email;
        let json = if account.in_file {
            read_optional(&self.secret_path(email)?)?
        } else {
            let entry = keyring_entry(email).context(
                "the system keyring is not available. Unlock it, or sign in again with: gmail login",
            )?;
            match entry.get_secret() {
                Ok(json) => Some(json),
                Err(keyring::v1::Error::NoEntry) => None,
                Err(e) => return Err(e).context("cannot read from the system keyring"),
            }
        };
        let json = json.with_context(|| format!("the sign-in for {email} is gone, {LOGIN}"))?;
        serde_json::from_slice(&json)
            .with_context(|| format!("the sign-in for {email} is damaged, {LOGIN}"))
    }

    pub fn access(&self, account: &Account) -> Option<Access> {
        let name = access_name(&account.email);
        let json = if account.in_file {
            read_optional(&self.secret_path(&name).ok()?).ok()??
        } else {
            keyring_entry(&name)?.get_secret().ok()?
        };
        parse(&json)
    }

    /// Only saves a request later, so a failure is not worth stopping for.
    pub fn set_access(&self, account: &Account, access: &Access) {
        let name = access_name(&account.email);
        let Ok(json) = serde_json::to_vec(access) else {
            return;
        };
        if account.in_file {
            let _ = self.write_file(&name, &json);
        } else {
            keyring_set(&name, &json);
        }
    }

    /// The sign-in of AI agents to this account, which Google wants apart from the account's own.
    pub fn agent(&self, account: &Account) -> Result<Option<Secret>> {
        let json = self.get_named(&agent_name(&account.email))?;
        json.map(|json| serde_json::from_slice(&json))
            .transpose()
            .with_context(|| {
                format!("the sign-in of agents to {} is damaged, sign them in again with: gmail mcp login", account.email)
            })
    }

    pub fn set_agent(&self, account: &Account, secret: &Secret) -> Result<()> {
        let name = agent_name(&account.email);
        self.forget_access(&name);
        self.put_named(&name, &serde_json::to_vec(secret)?)
    }

    pub fn agent_access(&self, account: &Account) -> Option<Access> {
        parse(
            &self
                .get_named(&access_name(&agent_name(&account.email)))
                .ok()??,
        )
    }

    /// Only saves a request later, so a failure is not worth stopping for.
    pub fn set_agent_access(&self, account: &Account, access: &Access) {
        if let Ok(json) = serde_json::to_vec(access) {
            let _ = self.put_named(&access_name(&agent_name(&account.email)), &json);
        }
    }

    /// From the keyring, or from the file where it goes without one.
    fn get_named(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match keyring_entry(name).map(|entry| entry.get_secret()) {
            Some(Ok(json)) => Ok(Some(json)),
            _ => read_optional(&self.secret_path(name)?),
        }
    }

    fn put_named(&self, name: &str, json: &[u8]) -> Result<()> {
        if keyring_set(name, json) {
            remove(&self.secret_path(name)?)
        } else {
            self.write_file(name, json)
        }
    }

    fn forget_access(&self, email: &str) {
        let name = access_name(email);
        if let Some(entry) = keyring_entry(&name) {
            let _ = entry.delete_credential();
        }
        if let Ok(path) = self.secret_path(&name) {
            let _ = fs::remove_file(path);
        }
    }

    fn write_file(&self, name: &str, json: &[u8]) -> Result<()> {
        let path = self.secret_path(name)?;
        make_dir(&self.dir.join("secrets"))?;
        write(&path, json)
    }

    fn secret_path(&self, name: &str) -> Result<PathBuf> {
        // The address comes from a server, and must not lead to another folder.
        ensure!(
            !name.is_empty() && !name.contains(['/', '\\', ':', '\0']) && !name.starts_with('.'),
            "\"{}\" is not a usable address",
            name.escape_debug()
        );
        Ok(self.dir.join("secrets").join(format!("{name}.json")))
    }
}

const LOGIN: &str = "sign in again with: gmail login";

fn agent_name(email: &str) -> String {
    format!("{email}#agent")
}

fn access_name(email: &str) -> String {
    format!("{email}#access")
}

fn parse<T: DeserializeOwned>(json: &[u8]) -> Option<T> {
    serde_json::from_slice(json).ok()
}

fn keyring_entry(name: &str) -> Option<keyring::v1::Entry> {
    if std::env::var_os("GMAIL_NO_KEYRING").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    keyring::v1::Entry::new(SERVICE, name).ok()
}

/// Whether the keyring took it, and gives it back.
fn keyring_set(name: &str, value: &[u8]) -> bool {
    keyring_entry(name).is_some_and(|entry| {
        entry.set_secret(value).is_ok() && entry.get_secret().is_ok_and(|saved| saved == value)
    })
}

fn config_home() -> Result<PathBuf> {
    let set = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        return set("APPDATA").context("APPDATA is not set");
    }
    match set("XDG_CONFIG_HOME") {
        Some(dir) => Ok(dir),
        None => Ok(std::env::home_dir()
            .context("no home directory")?
            .join(".config")),
    }
}

pub fn make_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(path)
        .with_context(|| format!("cannot create {}", path.display()))
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("cannot remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Writes a private file so that a crash never leaves half of it behind.
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path))
        .with_context(|| format!("cannot write {}", path.display()))
}
