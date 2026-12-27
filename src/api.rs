//! Gmail's own API, used by accounts that sign in with Google.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ureq::http::{Method, Request};
use url::Url;

use crate::auth::{self, Failure, Grant};
use crate::mail::{Summary, clean_line};
use crate::mailbox::Label;
use crate::store::{Access, Account, Store};

/// Requests at the same time. Google limits each user to about 50 messages a second.
const WORKERS: usize = 8;
/// The most messages one change can name.
const BATCH: usize = 1000;
/// Room for the largest message, encoded twice.
const MAX_REPLY: u64 = 100 * 1024 * 1024;

pub struct Api {
    agent: ureq::Agent,
    base: Url,
    store: Store,
    account: Account,
    grant: Grant,
    access: Mutex<Option<Access>>,
    labels: OnceLock<Vec<ApiLabel>>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiLabel {
    id: String,
    name: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    messages_total: u64,
    #[serde(default)]
    messages_unread: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiMessage {
    id: String,
    thread_id: String,
    #[serde(default)]
    label_ids: Vec<String>,
    #[serde(default)]
    snippet: String,
    #[serde(default)]
    internal_date: String,
    #[serde(default)]
    payload: Payload,
    #[serde(default)]
    raw: String,
}

#[derive(Default, Deserialize)]
struct Payload {
    #[serde(default)]
    headers: Vec<Header>,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Filter {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub criteria: Criteria,
    pub action: Action,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Criteria {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negated_query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_attachment: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Action {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub add_label_ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove_label_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forward: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Vacation {
    pub enable_auto_reply: bool,
    pub response_subject: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub response_body_plain_text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub response_body_html: String,
    pub restrict_to_contacts: bool,
    pub restrict_to_domain: bool,
    /// Milliseconds since 1970, as text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_time: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendAs {
    send_as_email: String,
    #[serde(default)]
    signature: String,
    #[serde(default)]
    is_default: bool,
}

/// What a request may do when it fails without a clear answer.
#[derive(Clone, Copy, PartialEq)]
enum Retry {
    Yes,
    /// Trying again could do it twice.
    No,
}

impl Api {
    pub fn new(store: Store, account: Account, grant: Grant) -> Result<Self> {
        Ok(Self {
            agent: auth::agent(),
            base: auth::api_url()?,
            access: Mutex::new(store.access(&account)),
            store,
            account,
            grant,
            labels: OnceLock::new(),
        })
    }

    /// A token that is good for at least another minute.
    fn token(&self) -> Result<String> {
        let mut access = self.access.lock().unwrap_or_else(PoisonError::into_inner);
        let soon = chrono::Utc::now().timestamp() + 60;
        if let Some(access) = access.as_ref().filter(|a| a.expires > soon) {
            return Ok(access.token.clone());
        }
        let new = self.grant.refresh(&self.agent)?;
        self.store.set_access(&self.account, &new);
        Ok(access.insert(new).token.clone())
    }

    /// Google no longer takes `token`, so the next request gets another.
    fn drop_token(&self, token: &str) {
        let mut access = self.access.lock().unwrap_or_else(PoisonError::into_inner);
        if access.as_ref().is_some_and(|a| a.token == token) {
            *access = None;
        }
    }

    fn url(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Url> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| anyhow!("not a web address"))?
            .extend(["gmail", "v1", "users", "me"])
            .extend(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T> {
        let value = self.call(&Method::GET, &self.url(path, query)?, None, Retry::Yes)?;
        serde_json::from_value(value).context("Google sent something unexpected")
    }

    /// A change that has the same effect when done twice.
    fn change(&self, method: &Method, path: &[&str], body: Option<&Value>) -> Result<Value> {
        let body = body.map(|b| ("application/json", b.to_string().into_bytes()));
        self.call(method, &self.url(path, &[])?, body.as_ref(), Retry::Yes)
    }

    fn create(&self, path: &[&str], body: &Value) -> Result<Value> {
        let body = ("application/json", body.to_string().into_bytes());
        self.call(&Method::POST, &self.url(path, &[])?, Some(&body), Retry::No)
    }

    fn call(
        &self,
        method: &Method,
        url: &Url,
        body: Option<&(&str, Vec<u8>)>,
        retry: Retry,
    ) -> Result<Value> {
        let mut wait = Duration::from_secs(1);
        let mut had_new_token = false;
        for attempt in 0.. {
            let token = self.token()?;
            let reply = request(&self.agent, &token, method, url, body);
            let failure = match reply {
                Ok(value) => return Ok(value),
                Err(failure) => failure,
            };
            if failure.status == 401 && !had_new_token {
                had_new_token = true;
                self.drop_token(&token);
                continue;
            }
            let can_retry = failure.is_busy() || (failure.is_unclear() && retry == Retry::Yes);
            if !can_retry || attempt >= 4 {
                return Err(failure.into());
            }
            thread::sleep(wait);
            wait *= 2;
        }
        unreachable!("the loop only ends by returning")
    }

    /// The IDs of the messages that match, newest first, each with its conversation.
    pub fn ids(&self, query: &str, max: usize) -> Result<Vec<(String, String)>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            #[serde(default)]
            messages: Vec<Found>,
            next_page_token: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Found {
            id: String,
            thread_id: String,
        }
        let mut found = Vec::new();
        let mut token = None::<String>;
        while found.len() < max {
            let size = (max - found.len()).min(500).to_string();
            let mut params = vec![("q", query), ("maxResults", size.as_str())];
            if let Some(token) = &token {
                params.push(("pageToken", token));
            }
            let page: Page = self.get(&["messages"], &params)?;
            found.extend(page.messages.into_iter().map(|m| (m.id, m.thread_id)));
            token = page.next_page_token;
            if token.is_none() {
                break;
            }
        }
        found.truncate(max);
        Ok(found)
    }

    pub fn list(&self, query: &str, max: usize) -> Result<Vec<Summary>> {
        let ids = self.ids(query, max)?;
        self.labels()?;
        let query = [
            ("format", "metadata"),
            ("metadataHeaders", "From"),
            ("metadataHeaders", "To"),
            ("metadataHeaders", "Subject"),
        ];
        let found = each(&ids, |(id, _)| {
            match self.get::<ApiMessage>(&["messages", id], &query) {
                Ok(message) => Ok(Some(self.summary(&message)?)),
                // Deleted a moment ago, from somewhere else.
                Err(e) if status(&e) == Some(404) => Ok(None),
                Err(e) => Err(e),
            }
        })?;
        Ok(found.into_iter().flatten().collect())
    }

    fn summary(&self, message: &ApiMessage) -> Result<Summary> {
        let labels = self.labels()?;
        let name = |id: &String| {
            let known = labels.iter().find(|l| l.id == *id && l.kind == "user");
            clean_line(known.map_or(id, |l| &l.name))
        };
        let mut summary = Summary {
            id: message.id.clone(),
            thread: message.thread_id.clone(),
            date: message.internal_date.parse::<i64>().unwrap_or(0) / 1000,
            snippet: snippet(&message.snippet),
            labels: message.label_ids.iter().map(name).collect(),
            ..Summary::default()
        };
        let headers: String = (message.payload.headers.iter())
            .map(|h| format!("{}: {}\r\n", h.name, h.value.replace(['\r', '\n'], " ")))
            .collect();
        summary.read_headers(format!("{headers}\r\n").as_bytes());
        Ok(summary)
    }

    pub fn raw(&self, id: &str) -> Result<(Summary, Vec<u8>)> {
        let message: ApiMessage = self
            .get(&["messages", id], &[("format", "raw")])
            .map_err(|e| missing(e, id))?;
        let raw = URL_SAFE_NO_PAD
            .decode(message.raw.trim_end_matches('='))
            .context("Google sent a message that cannot be decoded")?;
        Ok((self.summary(&message)?, raw))
    }

    /// The conversation a message is in.
    pub fn thread_of(&self, id: &str) -> Result<String> {
        let message: ApiMessage = self
            .get(&["messages", id], &[("format", "minimal")])
            .map_err(|e| missing(e, id))?;
        Ok(message.thread_id)
    }

    /// The messages of a conversation, oldest first.
    pub fn thread(&self, thread: &str) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Thread {
            #[serde(default)]
            messages: Vec<ApiMessage>,
        }
        let thread: Thread = self
            .get(&["threads", thread], &[("format", "minimal")])
            .map_err(|e| missing(e, thread))?;
        Ok(thread.messages.into_iter().map(|m| m.id).collect())
    }

    /// Puts labels on messages and takes others off, all by name.
    pub fn modify(&self, ids: &[String], add: &[&str], remove: &[&str]) -> Result<()> {
        let to_ids = |names: &[&str]| -> Result<Vec<String>> {
            names.iter().map(|name| self.label_id(name)).collect()
        };
        let (add, remove) = (to_ids(add)?, to_ids(remove)?);
        for ids in ids.chunks(BATCH) {
            let body = json!({ "ids": ids, "addLabelIds": add, "removeLabelIds": remove });
            self.change(&Method::POST, &["messages", "batchModify"], Some(&body))?;
        }
        Ok(())
    }

    pub fn delete(&self, ids: &[String]) -> Result<()> {
        for ids in ids.chunks(BATCH) {
            let body = json!({ "ids": ids });
            self.change(&Method::POST, &["messages", "batchDelete"], Some(&body))
                .map_err(|e| {
                    if status(&e) == Some(403) {
                        e.context(
                            "this account cannot delete permanently. To allow it: \
                             gmail login --allow-permanent-delete",
                        )
                    } else {
                        e
                    }
                })?;
        }
        Ok(())
    }

    /// Sends a message, or saves it as a draft, and gives its ID.
    fn upload(&self, path: &[&str], info: &Value, raw: &[u8]) -> Result<Value> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| anyhow!("not a web address"))?
            .extend(["upload", "gmail", "v1", "users", "me"])
            .extend(path);
        url.set_query(Some("uploadType=multipart"));
        let boundary = auth::random()?;
        let mut body = format!(
            "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{info}\r\n\
             --{boundary}\r\nContent-Type: message/rfc822\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(raw);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let kind = format!("multipart/related; boundary={boundary}");
        let body = (kind.as_str(), body);
        self.call(&Method::POST, &url, Some(&body), Retry::No)
    }

    pub fn send(&self, raw: &[u8], thread: Option<&str>) -> Result<String> {
        let info = thread.map_or_else(|| json!({}), |thread| json!({ "threadId": thread }));
        match self.upload(&["messages", "send"], &info, raw) {
            Ok(sent) => id_in(&sent["id"]),
            // The conversation may be gone, or belong to another account.
            Err(e) if thread.is_some() && status(&e) == Some(404) => self.send(raw, None),
            Err(e) => Err(maybe_sent(e)),
        }
    }

    pub fn save_draft(&self, raw: &[u8], thread: Option<&str>) -> Result<String> {
        let message = thread.map_or_else(|| json!({}), |thread| json!({ "threadId": thread }));
        let saved = self.upload(&["drafts"], &json!({ "message": message }), raw)?;
        id_in(&saved["message"]["id"])
    }

    /// Google gives drafts an ID of their own, next to that of the message.
    fn draft_id(&self, message: &str) -> Result<String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            #[serde(default)]
            drafts: Vec<Value>,
            next_page_token: Option<String>,
        }
        let mut token = String::new();
        loop {
            let mut params = vec![("maxResults", "500")];
            if !token.is_empty() {
                params.push(("pageToken", &token));
            }
            let page: Page = self.get(&["drafts"], &params)?;
            if let Some(draft) = page.drafts.iter().find(|d| d["message"]["id"] == *message) {
                return id_in(&draft["id"]);
            }
            token = page
                .next_page_token
                .with_context(|| format!("no draft {message}, see: gmail drafts"))?;
        }
    }

    pub fn send_draft(&self, message: &str) -> Result<String> {
        let id = self.draft_id(message)?;
        let sent = self
            .create(&["drafts", "send"], &json!({ "id": id }))
            .map_err(maybe_sent)?;
        id_in(&sent["id"])
    }

    pub fn delete_draft(&self, message: &str) -> Result<()> {
        let id = self.draft_id(message)?;
        self.change(&Method::DELETE, &["drafts", &id], None)?;
        Ok(())
    }

    fn labels(&self) -> Result<&[ApiLabel]> {
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            labels: Vec<ApiLabel>,
        }
        if let Some(labels) = self.labels.get() {
            return Ok(labels);
        }
        let list: List = self.get(&["labels"], &[])?;
        Ok(self.labels.get_or_init(|| list.labels))
    }

    /// All labels, with how many messages each has.
    pub fn count_labels(&self) -> Result<Vec<Label>> {
        each(self.labels()?, |label| {
            let label: ApiLabel = self.get(&["labels", &label.id], &[])?;
            let is_system = label.kind != "user";
            Ok(Label {
                name: clean_line(if is_system { &label.id } else { &label.name }),
                is_system,
                total: label.messages_total,
                unread: label.messages_unread,
            })
        })
    }

    pub fn label_id(&self, name: &str) -> Result<String> {
        let labels = self.labels()?;
        let label = labels
            .iter()
            .find(|l| l.id == name || l.name == name)
            .or_else(|| labels.iter().find(|l| l.name.eq_ignore_ascii_case(name)))
            .with_context(|| format!("no label is called \"{name}\", see: gmail labels"))?;
        Ok(label.id.clone())
    }

    pub fn label_name(&self, id: &str) -> String {
        let known = self
            .labels()
            .ok()
            .and_then(|l| l.iter().find(|l| l.id == id));
        clean_line(known.map_or(id, |l| &l.name))
    }

    fn user_label(&self, name: &str) -> Result<String> {
        let id = self.label_id(name)?;
        let is_user = self
            .labels()?
            .iter()
            .any(|l| l.id == id && l.kind == "user");
        ensure!(is_user, "\"{name}\" belongs to Gmail and cannot be changed");
        Ok(id)
    }

    pub fn create_label(&self, name: &str) -> Result<()> {
        let body = json!({
            "name": name,
            "labelListVisibility": "labelShow",
            "messageListVisibility": "show",
        });
        self.create(&["labels"], &body).map_err(|e| {
            if status(&e) == Some(409) {
                anyhow!("the label \"{name}\" already exists")
            } else {
                e
            }
        })?;
        Ok(())
    }

    pub fn rename_label(&self, from: &str, to: &str) -> Result<()> {
        let id = self.user_label(from)?;
        self.change(
            &Method::PATCH,
            &["labels", &id],
            Some(&json!({ "name": to })),
        )?;
        Ok(())
    }

    pub fn delete_label(&self, name: &str) -> Result<()> {
        let id = self.user_label(name)?;
        self.change(&Method::DELETE, &["labels", &id], None)?;
        Ok(())
    }

    /// How many messages the account has in all.
    pub fn total(&self) -> Result<u64> {
        let profile: Value = self.get(&["profile"], &[])?;
        Ok(profile["messagesTotal"].as_u64().unwrap_or(0))
    }

    pub fn filters(&self) -> Result<Vec<Filter>> {
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            filter: Vec<Filter>,
        }
        let list: List = self.get(&["settings", "filters"], &[])?;
        Ok(list.filter)
    }

    pub fn create_filter(&self, filter: &Filter) -> Result<String> {
        let made = self.create(&["settings", "filters"], &serde_json::to_value(filter)?)?;
        id_in(&made["id"])
    }

    pub fn delete_filter(&self, id: &str) -> Result<()> {
        self.change(&Method::DELETE, &["settings", "filters", id], None)
            .map_err(|e| {
                if status(&e) == Some(404) {
                    anyhow!("no filter {id}, see: gmail filters")
                } else {
                    e
                }
            })?;
        Ok(())
    }

    pub fn vacation(&self) -> Result<Vacation> {
        self.get(&["settings", "vacation"], &[])
    }

    pub fn set_vacation(&self, vacation: &Vacation) -> Result<()> {
        let body = serde_json::to_value(vacation)?;
        self.change(&Method::PUT, &["settings", "vacation"], Some(&body))?;
        Ok(())
    }

    fn send_as(&self) -> Result<SendAs> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct List {
            #[serde(default)]
            send_as: Vec<SendAs>,
        }
        let list: List = self.get(&["settings", "sendAs"], &[])?;
        let mut all = list.send_as;
        all.sort_by_key(|s| !s.is_default);
        all.into_iter()
            .next()
            .context("Google names no address to send from")
    }

    /// The signature of the address that new mail is sent from, as HTML.
    pub fn signature(&self) -> Result<String> {
        Ok(self.send_as()?.signature)
    }

    pub fn set_signature(&self, html: &str) -> Result<()> {
        let address = self.send_as()?.send_as_email;
        let body = json!({ "signature": html });
        self.change(
            &Method::PATCH,
            &["settings", "sendAs", &address],
            Some(&body),
        )?;
        Ok(())
    }
}

/// One request, with nothing tried again.
pub fn request(
    agent: &ureq::Agent,
    token: &str,
    method: &Method,
    url: &Url,
    body: Option<&(&str, Vec<u8>)>,
) -> Result<Value, Failure> {
    let builder = Request::builder()
        .method(method)
        .uri(url.as_str())
        .header("Authorization", format!("Bearer {token}"));
    let reply = match body {
        Some((kind, bytes)) => builder
            .header("Content-Type", *kind)
            .body(bytes.as_slice())
            .map_err(ureq::Error::from)
            .and_then(|r| agent.run(r)),
        None => builder
            .body(())
            .map_err(ureq::Error::from)
            .and_then(|r| agent.run(r)),
    };
    let mut reply = reply.map_err(Failure::network)?;
    let status = reply.status().as_u16();
    let text = reply
        .body_mut()
        .with_config()
        .limit(MAX_REPLY)
        .read_to_vec()
        .map_err(Failure::network)?;
    if (200..300).contains(&status) {
        if text.is_empty() {
            return Ok(Value::Null);
        }
        return serde_json::from_slice(&text).map_err(|_| Failure::unreadable(status));
    }
    Err(Failure::from_reply(status, &text))
}

fn status(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<Failure>().map(|f| f.status)
}

fn maybe_sent(e: anyhow::Error) -> anyhow::Error {
    if e.downcast_ref::<Failure>().is_some_and(Failure::is_unclear) {
        e.context(crate::UNCLEAR)
    } else {
        e
    }
}

fn missing(e: anyhow::Error, id: &str) -> anyhow::Error {
    // An ID of another account is "invalid" rather than unknown.
    if matches!(status(&e), Some(400 | 404)) {
        anyhow!("no message {id} in this account")
    } else {
        e
    }
}

fn id_in(value: &Value) -> Result<String> {
    match value.as_str() {
        Some(id) => Ok(id.to_owned()),
        None => bail!("Google did not say which message it made"),
    }
}

/// Google sends these as HTML text.
fn snippet(html: &str) -> String {
    let text = html
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    clean_line(&text)
}

/// Runs `f` for every item, several at a time, and keeps their order.
fn each<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Result<R> + Sync) -> Result<Vec<R>> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let n = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(n) else {
                return Ok(done);
            };
            match f(item) {
                Ok(result) => done.push((n, result)),
                Err(e) => {
                    // The others need not go on.
                    next.store(items.len(), Ordering::Relaxed);
                    return Err(e);
                }
            }
        }
    };
    let mut done = thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS.min(items.len()))
            .map(|_| scope.spawn(work))
            .collect();
        let mut done = Vec::with_capacity(items.len());
        for worker in workers {
            done.extend(worker.join().map_err(|_| anyhow!("a request crashed"))??);
        }
        Ok::<_, anyhow::Error>(done)
    })?;
    done.sort_by_key(|(n, _)| *n);
    Ok(done.into_iter().map(|(_, result)| result).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_keeps_its_order_and_stops_at_an_error() {
        let items: Vec<usize> = (0..100).collect();
        assert_eq!(each(&items, |n| Ok(n * 2)).unwrap()[99], 198);
        assert!(each(&items, |n| if *n == 5 { bail!("no") } else { Ok(()) }).is_err());
        assert!(each(&[] as &[u8], |_| Ok(())).unwrap().is_empty());
    }

    #[test]
    fn snippets_are_plain_text() {
        assert_eq!(snippet("I&#39;m &amp;lt; you\u{200b}"), "I'm &lt; you");
    }
}
