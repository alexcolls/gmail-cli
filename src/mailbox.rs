//! One mailbox, whichever way the account signs in.

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

use crate::api::{Api, Filter, Vacation};
use crate::auth::Grant;
use crate::imap::Imap;
use crate::mail::{Draft, INBOX, Mark, Message, SPAM, Summary, TRASH};
use crate::store::{Account, Secret, Store};

pub enum Mailbox {
    Api(Box<Api>),
    Imap(Box<Imap>),
}

#[derive(Clone, Debug, Serialize)]
pub struct Label {
    pub name: String,
    /// Made by Gmail rather than the user.
    pub is_system: bool,
    pub total: u64,
    pub unread: u64,
}

/// Where messages can be moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Inbox,
    /// Out of the inbox, and kept.
    Archive,
    Spam,
    Trash,
}

/// The ID of a message, as Gmail shows it. Checked because it becomes part of requests.
pub fn check_id(id: &str) -> Result<String> {
    let id = id.trim().to_lowercase();
    ensure!(
        (1..=16).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit()),
        "\"{}\" is not a message ID. The lists show them, such as in: gmail inbox",
        id.escape_debug()
    );
    Ok(id)
}

impl Mailbox {
    pub fn open(store: &Store, account: &Account) -> Result<Self> {
        Ok(match store.secret(account)? {
            Secret::Oauth {
                client,
                refresh_token,
            } => {
                let grant = Grant::new(client, refresh_token);
                Self::Api(Box::new(Api::new(store.clone(), account.clone(), grant)?))
            }
            Secret::AppPassword(password) => {
                Self::Imap(Box::new(Imap::connect(&account.email, &password)?))
            }
        })
    }

    /// The newest messages that match a search, written as in Gmail itself.
    pub fn list(&mut self, query: &str, max: usize) -> Result<Vec<Summary>> {
        match self {
            Self::Api(api) => api.list(query, max),
            Self::Imap(imap) => imap.list(query, max),
        }
    }

    pub fn ids(&mut self, query: &str, max: usize) -> Result<Vec<String>> {
        match self {
            Self::Api(api) => Ok(api.ids(query, max)?.into_iter().map(|(id, _)| id).collect()),
            Self::Imap(imap) => imap.ids(query, max),
        }
    }

    pub fn raw(&mut self, id: &str) -> Result<(Summary, Vec<u8>)> {
        match self {
            Self::Api(api) => api.raw(id),
            Self::Imap(imap) => imap.raw(id),
        }
    }

    pub fn read(&mut self, id: &str) -> Result<Message> {
        let (summary, raw) = self.raw(id)?;
        Message::parse(summary, &raw)
    }

    /// The messages in the same conversation as this one, oldest first.
    pub fn conversation(&mut self, id: &str) -> Result<Vec<String>> {
        match self {
            Self::Api(api) => api.thread(&api.thread_of(id)?),
            Self::Imap(imap) => imap.conversation(id),
        }
    }

    pub fn mark(&mut self, ids: &[String], mark: Mark) -> Result<()> {
        let (label, on) = mark.label();
        self.label(ids, label, on)
    }

    /// Puts one label on messages, or takes it off.
    pub fn label(&mut self, ids: &[String], label: &str, on: bool) -> Result<()> {
        match (self, on) {
            (Self::Api(api), true) => api.modify(ids, &[label], &[]),
            (Self::Api(api), false) => api.modify(ids, &[], &[label]),
            (Self::Imap(imap), on) => imap.label(ids, label, on),
        }
    }

    pub fn move_to(&mut self, ids: &[String], place: Place) -> Result<()> {
        match self {
            Self::Api(api) => match place {
                Place::Inbox => api.modify(ids, &[INBOX], &[TRASH, SPAM]),
                Place::Archive => api.modify(ids, &[], &[INBOX]),
                Place::Spam => api.modify(ids, &[SPAM], &[INBOX]),
                Place::Trash => api.modify(ids, &[TRASH], &[INBOX]),
            },
            Self::Imap(imap) => match place {
                Place::Archive => imap.label(ids, INBOX, false),
                _ => imap.move_to(ids, place),
            },
        }
    }

    pub fn delete_forever(&mut self, ids: &[String]) -> Result<()> {
        match self {
            Self::Api(api) => api.delete(ids),
            Self::Imap(imap) => imap.delete(ids),
        }
    }

    pub fn send(&mut self, from: &str, draft: &Draft) -> Result<()> {
        ensure!(draft.recipients().next().is_some(), "nobody to send it to");
        match self {
            Self::Api(api) => {
                api.send(&draft.build(from, true)?, draft.thread.as_deref())?;
            }
            Self::Imap(imap) => imap.send(draft.recipients(), &draft.build(from, false)?)?,
        }
        Ok(())
    }

    pub fn save_draft(&mut self, from: &str, draft: &Draft) -> Result<()> {
        let raw = draft.build(from, true)?;
        match self {
            Self::Api(api) => {
                api.save_draft(&raw, draft.thread.as_deref())?;
            }
            Self::Imap(imap) => imap.save_draft(&raw)?,
        }
        Ok(())
    }

    pub fn send_draft(&mut self, id: &str) -> Result<()> {
        match self {
            Self::Api(api) => {
                api.send_draft(id)?;
            }
            Self::Imap(imap) => imap.send_draft(id)?,
        }
        Ok(())
    }

    pub fn delete_draft(&mut self, id: &str) -> Result<()> {
        match self {
            Self::Api(api) => api.delete_draft(id),
            Self::Imap(imap) => {
                let (summary, _) = imap.raw(id)?;
                ensure!(summary.has(crate::mail::DRAFT), "{id} is not a draft");
                imap.move_to(&[id.to_owned()], Place::Trash)
            }
        }
    }

    pub fn labels(&mut self) -> Result<Vec<Label>> {
        match self {
            Self::Api(api) => api.count_labels(),
            Self::Imap(imap) => imap.labels(),
        }
    }

    pub fn create_label(&mut self, name: &str) -> Result<()> {
        match self {
            Self::Api(api) => api.create_label(name),
            Self::Imap(imap) => imap.create_label(name),
        }
    }

    pub fn rename_label(&mut self, from: &str, to: &str) -> Result<()> {
        match self {
            Self::Api(api) => api.rename_label(from, to),
            Self::Imap(imap) => imap.rename_label(from, to),
        }
    }

    pub fn delete_label(&mut self, name: &str) -> Result<()> {
        match self {
            Self::Api(api) => api.delete_label(name),
            Self::Imap(imap) => imap.delete_label(name),
        }
    }

    /// How many messages there are in all.
    pub fn total(&mut self) -> Result<u64> {
        match self {
            Self::Api(api) => api.total(),
            Self::Imap(imap) => imap.total(),
        }
    }

    /// Settings only exist in Google's own API.
    fn settings(&self) -> Result<&Api> {
        match self {
            Self::Api(api) => Ok(api),
            Self::Imap(_) => bail!(
                "an app password cannot reach the settings. Sign in another way: \
                 gmail login --method personal"
            ),
        }
    }

    /// The filters, with label names in place of their IDs.
    pub fn filters(&self) -> Result<Vec<Filter>> {
        let api = self.settings()?;
        let mut filters = api.filters()?;
        for filter in &mut filters {
            let action = &mut filter.action;
            for id in action
                .add_label_ids
                .iter_mut()
                .chain(&mut action.remove_label_ids)
            {
                *id = api.label_name(id);
            }
        }
        Ok(filters)
    }

    /// Creates a filter whose labels are given by name.
    pub fn create_filter(&self, mut filter: Filter) -> Result<String> {
        let api = self.settings()?;
        let action = &mut filter.action;
        for name in action
            .add_label_ids
            .iter_mut()
            .chain(&mut action.remove_label_ids)
        {
            *name = api.label_id(name)?;
        }
        api.create_filter(&filter)
    }

    pub fn delete_filter(&self, id: &str) -> Result<()> {
        self.settings()?.delete_filter(id)
    }

    pub fn vacation(&self) -> Result<Vacation> {
        self.settings()?.vacation()
    }

    pub fn set_vacation(&self, vacation: &Vacation) -> Result<()> {
        self.settings()?
            .set_vacation(vacation)
            .context("cannot change the vacation reply")
    }

    pub fn signature(&self) -> Result<String> {
        self.settings()?.signature()
    }

    pub fn set_signature(&self, html: &str) -> Result<()> {
        self.settings()?.set_signature(html)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_ids_get_into_requests() {
        assert_eq!(check_id(" 19B2f0c4d5e6a7b8 ").unwrap(), "19b2f0c4d5e6a7b8");
        for bad in ["", "../labels", "19b2?x=1", "+1", "19b2f0c4d5e6a7b8f"] {
            assert!(check_id(bad).is_err(), "{bad} was accepted");
        }
    }
}
