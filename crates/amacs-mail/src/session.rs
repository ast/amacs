//! One account: its connection to the server, and what is asked of it.
//!
//! The connection is made when it is first needed and kept. Nothing here
//! changes anything on the server: mailboxes are opened to read only, and
//! a message is fetched without the server noting it as seen.

use std::collections::HashMap;
use std::sync::Mutex as SyncMutex;
use std::sync::PoisonError;

use async_imap::types::{Fetch, Flag, NameAttribute};
use async_imap::{Client, Session};
use futures_util::TryStreamExt as _;

use crate::cache::Cache;
use crate::connect::{Stream, Tls, dial, starts_secure};
use crate::names;
use crate::parse::{self, Flags};
use crate::protocol::{AccountParams, MailboxInfo, Message, Security, Summary};

/// How many messages a list has when the editor names no number, and how
/// many it may ask for at once.
const PAGE: u32 = 50;
const PAGE_MAX: u32 = 500;

/// The messages that a request for a list gave.
pub struct Listing {
    pub messages: Vec<Summary>,
    /// How many the mailbox has.
    pub total: u32,
    /// Whether there are messages before these.
    pub more: bool,
}

pub struct Account {
    params: AccountParams,
    tls: Tls,
    cache: Option<Cache>,
    session: tokio::sync::Mutex<Option<Session<Stream>>>,
    /// The uidvalidity that each mailbox had when it was last opened.
    validity: SyncMutex<HashMap<String, u32>>,
}

/// A sentence for what the library says went wrong.
fn problem(what: &str, error: &async_imap::error::Error) -> String {
    format!("{what}: {error}.")
}

/// Whether the connection is of no more use after this error.
fn broken(error: &async_imap::error::Error) -> bool {
    use async_imap::error::Error;
    matches!(error, Error::Io(_) | Error::ConnectionLost)
}

fn role(name: &str, attributes: &[NameAttribute<'_>]) -> Option<&'static str> {
    if name.eq_ignore_ascii_case("INBOX") {
        return Some("inbox");
    }
    attributes.iter().find_map(|attribute| match attribute {
        NameAttribute::Sent => Some("sent"),
        NameAttribute::Drafts => Some("drafts"),
        NameAttribute::Trash => Some("trash"),
        NameAttribute::Junk => Some("junk"),
        NameAttribute::Archive => Some("archive"),
        NameAttribute::Flagged => Some("flagged"),
        NameAttribute::All => Some("all"),
        _ => None,
    })
}

fn flags_of(fetch: &Fetch) -> Flags {
    let mut flags = Flags::default();
    for flag in fetch.flags() {
        match flag {
            Flag::Seen => flags.seen = true,
            Flag::Flagged => flags.flagged = true,
            Flag::Answered => flags.answered = true,
            Flag::Draft => flags.draft = true,
            _ => {}
        }
    }
    flags
}

fn received(fetch: &Fetch) -> i64 {
    fetch.internal_date().map_or(0, |date| date.timestamp())
}

/// Reads what a server says first.
async fn greet(client: &mut Client<Stream>, host: &str) -> Result<(), String> {
    match client.read_response().await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(format!("The mail server {host} closed the connection.")),
        Err(error) => Err(format!("The mail server {host} did not answer: {error}.")),
    }
}

impl Account {
    pub fn new(params: AccountParams, cache: Option<Cache>) -> Result<Self, String> {
        Ok(Self {
            tls: Tls::new(&params)?,
            params,
            cache,
            session: tokio::sync::Mutex::new(None),
            validity: SyncMutex::default(),
        })
    }

    /// Connects and logs in.
    async fn connect(&self) -> Result<Session<Stream>, String> {
        let params = &self.params;
        let tcp = dial(params).await?;
        let client = if starts_secure(params) {
            let mut client = Client::new(self.tls.secure(&params.host, tcp).await?);
            greet(&mut client, &params.host).await?;
            client
        } else {
            let mut client = Client::new(Stream::Plain(tcp));
            greet(&mut client, &params.host).await?;
            if params.security == Security::Starttls {
                client
                    .run_command_and_check_ok("STARTTLS", None)
                    .await
                    .map_err(|error| problem("The mail server does not start TLS", &error))?;
                let Stream::Plain(tcp) = client.into_inner() else {
                    unreachable!("the connection was made plain");
                };
                // No greeting follows.
                Client::new(self.tls.secure(&params.host, tcp).await?)
            } else {
                client
            }
        };
        client
            .login(&params.user, &params.password)
            .await
            .map_err(|(error, _)| {
                format!(
                    "The mail server does not let {} in: {error}. Is the password of the account right?",
                    params.user
                )
            })
    }

    /// Runs something on the connection, which is made first if there is
    /// none, and made anew, once, if it turns out to be gone: a server
    /// closes one that was quiet for long.
    async fn with<T>(
        &self,
        what: &str,
        run: impl AsyncFn(&mut Session<Stream>) -> Result<T, async_imap::error::Error>,
    ) -> Result<T, String> {
        let mut slot = self.session.lock().await;
        for attempt in 0..2 {
            let fresh = slot.is_none();
            if fresh {
                *slot = Some(self.connect().await?);
            }
            let session = slot.as_mut().expect("just made");
            match run(session).await {
                Ok(value) => return Ok(value),
                Err(error) if broken(&error) => {
                    *slot = None;
                    if fresh || attempt == 1 {
                        return Err(problem(what, &error));
                    }
                }
                Err(error) => return Err(problem(what, &error)),
            }
        }
        unreachable!("the second attempt returns")
    }

    /// Connects, if that is not done: to say early that an account works.
    pub async fn ready(&self) -> Result<(), String> {
        self.with("The mail server does not answer", async |session| {
            session.noop().await
        })
        .await
    }

    /// The mailboxes, each with how many messages it has and how many are
    /// not read, in the order of the server.
    pub async fn mailboxes(&self) -> Result<Vec<MailboxInfo>, String> {
        self.with("The mailboxes cannot be listed", async |session| {
            let names: Vec<_> = session
                .list(Some(""), Some("*"))
                .await?
                .try_collect()
                .await?;
            let mut mailboxes = Vec::new();
            for name in &names {
                let selectable = !name
                    .attributes()
                    .iter()
                    .any(|attribute| matches!(attribute, NameAttribute::NoSelect));
                let (messages, unseen) = if selectable {
                    let status = session.status(name.name(), "(MESSAGES UNSEEN)").await?;
                    (status.exists, status.unseen.unwrap_or(0))
                } else {
                    (0, 0)
                };
                let mut path = names::path(name.name(), name.delimiter());
                let shown = path.pop().unwrap_or_default();
                mailboxes.push(MailboxInfo {
                    id: name.name().to_owned(),
                    name: shown,
                    path,
                    role: role(name.name(), name.attributes()),
                    selectable,
                    messages,
                    unseen,
                });
            }
            Ok(mailboxes)
        })
        .await
    }

    fn note_validity(&self, mailbox: &str, validity: Option<u32>) {
        let Some(validity) = validity else { return };
        let before = self
            .validity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(mailbox.to_owned(), validity);
        if before != Some(validity)
            && let Some(cache) = &self.cache
        {
            cache.forget_others(&self.params.address, mailbox, validity);
        }
    }

    /// The newest messages of a mailbox, or those before one of them, the
    /// newest first.
    pub async fn messages(
        &self,
        mailbox: &str,
        count: Option<u32>,
        before: Option<u32>,
    ) -> Result<Listing, String> {
        let count = count.unwrap_or(PAGE).clamp(1, PAGE_MAX);
        let (opened, mut fetched) = self
            .with("The messages cannot be listed", async |session| {
                let opened = session.examine(mailbox).await?;
                const ITEMS: &str = "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])";
                let fetched: Vec<Fetch> = match before {
                    // By their place in the mailbox: the last ones.
                    None if opened.exists == 0 => Vec::new(),
                    None => {
                        let first = opened.exists.saturating_sub(count - 1).max(1);
                        let range = format!("{first}:{}", opened.exists);
                        session.fetch(range, ITEMS).await?.try_collect().await?
                    }
                    Some(before) if before <= 1 => Vec::new(),
                    // The uids before it are not known, and need not
                    // follow each other: the server is asked which there
                    // are, and the highest of them are fetched.
                    Some(before) => {
                        let mut uids: Vec<u32> = session
                            .uid_search(format!("UID 1:{}", before - 1))
                            .await?
                            .into_iter()
                            .filter(|uid| *uid < before)
                            .collect();
                        uids.sort_unstable_by(|a, b| b.cmp(a));
                        uids.truncate(count as usize);
                        if uids.is_empty() {
                            Vec::new()
                        } else {
                            let set = uids
                                .iter()
                                .map(u32::to_string)
                                .collect::<Vec<_>>()
                                .join(",");
                            session.uid_fetch(set, ITEMS).await?.try_collect().await?
                        }
                    }
                };
                Ok((opened, fetched))
            })
            .await?;
        self.note_validity(mailbox, opened.uid_validity);
        fetched.sort_unstable_by_key(|fetch| std::cmp::Reverse(fetch.uid));
        let lowest_place = fetched.iter().map(|fetch| fetch.message).min();
        let messages: Vec<Summary> = fetched
            .iter()
            .filter_map(|fetch| {
                Some(parse::summary(
                    fetch.header().unwrap_or_default(),
                    fetch.uid?,
                    fetch.size.unwrap_or(0),
                    flags_of(fetch),
                    received(fetch),
                ))
            })
            .collect();
        Ok(Listing {
            more: lowest_place.is_some_and(|place| place > 1),
            total: opened.exists,
            messages,
        })
    }

    /// One message, from the cache if it is there.
    pub async fn message(&self, mailbox: &str, uid: u32) -> Result<Message, String> {
        let address = &self.params.address;
        let known = self
            .validity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(mailbox)
            .copied();
        let kept = known.and_then(|validity| {
            let cache = self.cache.as_ref()?;
            let raw = cache.read(address, mailbox, validity, uid)?;
            Some((raw, cache.path(address, mailbox, validity, uid)))
        });
        // The flags are asked for each time: they change. The message is
        // asked for when it is not kept.
        let items = if kept.is_some() {
            "(UID FLAGS INTERNALDATE)"
        } else {
            "(UID FLAGS INTERNALDATE BODY.PEEK[])"
        };
        let (opened, fetched) = self
            .with("The message cannot be fetched", async |session| {
                let opened = session.examine(mailbox).await?;
                let fetched: Vec<Fetch> = session
                    .uid_fetch(uid.to_string(), items)
                    .await?
                    .try_collect()
                    .await?;
                Ok((opened, fetched))
            })
            .await?;
        self.note_validity(mailbox, opened.uid_validity);
        let gone = || "The message is not in the mailbox any more.".to_owned();
        let fetch = fetched
            .iter()
            .find(|fetch| fetch.uid == Some(uid))
            .ok_or_else(gone)?;
        let (raw, file) = match kept {
            // Kept under the validity that the mailbox still has.
            Some((raw, path)) if known == opened.uid_validity => (raw, Some(path)),
            Some(_) => return Err(gone()),
            None => {
                let raw = fetch.body().ok_or_else(gone)?.to_vec();
                let file = match (&self.cache, opened.uid_validity) {
                    (Some(cache), Some(validity)) => {
                        match cache.write(address, mailbox, validity, uid, &raw) {
                            Ok(path) => Some(path),
                            Err(error) => {
                                crate::protocol::log(format!(
                                    "amacs-mail: a message cannot be kept: {error}"
                                ));
                                None
                            }
                        }
                    }
                    _ => None,
                };
                (raw, file)
            }
        };
        let mut message = parse::message(&raw, uid, flags_of(fetch), received(fetch))
            .ok_or("The message cannot be read: it is not written as mail is.")?;
        message.file = file.map(|path| path.display().to_string());
        Ok(message)
    }

    /// Says goodbye to the server, if there is a connection.
    pub async fn close(&self) {
        if let Some(mut session) = self.session.lock().await.take() {
            let _ = session.logout().await;
        }
    }
}
