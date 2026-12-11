//! One account: its connection to the server, and what is asked of it.
//!
//! The connection is made when it is first needed and kept. Reading
//! changes nothing on the server: a mailbox is opened to read only, and a
//! message is fetched without the server noting it as seen. Two requests
//! change something, and only what they say: "flag" and "move".
//!
//! A second connection of its own waits in the inbox for the server to
//! say that something happened (IDLE): a connection that waits can do
//! nothing else.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex as SyncMutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_imap::extensions::idle::IdleResponse;
use async_imap::types::{Fetch, Flag, NameAttribute};
use async_imap::{Client, Session};
use futures_util::TryStreamExt as _;

use crate::cache::Cache;
use crate::connect::{Stream, Tls, dial, starts_secure};
use crate::names;
use crate::parse::{self, Flags};
use crate::protocol::{
    AccountParams, MailboxInfo, Message, OutgoingParams, Output, Security, Summary, log,
};
use crate::{compose, search, smtp};

/// How many messages a list has when the editor names no number, and how
/// many it may ask for at once.
const PAGE: u32 = 50;
const PAGE_MAX: u32 = 500;

/// What a list asks for of each message.
const LIST_ITEMS: &str = "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])";

/// The mailbox that is watched for new mail.
const INBOX: &str = "INBOX";

/// How long the watching connection waits before it says to the server
/// anew that it waits. The rules of IDLE say less than half an hour; a
/// connection through a router that forgets is safer with less.
const IDLE_FOR: Duration = Duration::from_secs(9 * 60);

/// How long to wait before the watching connection is made again after it
/// failed: at first, and at most.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MOST: Duration = Duration::from_secs(300);

/// How long a server has to let the program in, to answer one request,
/// and to say goodbye. A server that is silent for longer is taken to be
/// gone: without an end to the waiting, one that stalls would hold up
/// every request of its account for good.
const CONNECT_IN: Duration = Duration::from_secs(30);
const ANSWER_IN: Duration = Duration::from_secs(300);
const GOODBYE_IN: Duration = Duration::from_secs(5);

/// Uids as a command names several: with commas, and a colon for those
/// that follow each other.
fn uid_set(uids: &[u32]) -> String {
    let mut sorted = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out = String::new();
    let mut index = 0;
    while index < sorted.len() {
        let first = sorted[index];
        let mut last = first;
        while index + 1 < sorted.len() && sorted[index + 1] == last + 1 {
            index += 1;
            last = sorted[index];
        }
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(&first.to_string());
        if last > first {
            out.push(':');
            out.push_str(&last.to_string());
        }
        index += 1;
    }
    out
}

fn summaries(fetched: &[Fetch]) -> Vec<Summary> {
    fetched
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
        .collect()
}

/// Of uids that a search found, the highest ones, the highest first: so
/// many at most, and only those before one of them if that is asked. And
/// whether there are more of them than these.
fn newest(
    found: impl IntoIterator<Item = u32>,
    count: u32,
    before: Option<u32>,
) -> (Vec<u32>, bool) {
    let mut uids: Vec<u32> = found
        .into_iter()
        .filter(|uid| before.is_none_or(|before| *uid < before))
        .collect();
    uids.sort_unstable_by(|a, b| b.cmp(a));
    let more = uids.len() > count as usize;
    uids.truncate(count as usize);
    (uids, more)
}

/// What a list shows of the messages with some uids of the open mailbox.
async fn listed(
    session: &mut Session<Stream>,
    uids: &[u32],
) -> Result<Vec<Fetch>, async_imap::error::Error> {
    if uids.is_empty() {
        return Ok(Vec::new());
    }
    session
        .uid_fetch(uid_set(uids), LIST_ITEMS)
        .await?
        .try_collect()
        .await
}

/// A message as the server or the cache gave it.
struct Raw {
    bytes: Vec<u8>,
    /// Its file in the cache, if it is kept.
    file: Option<PathBuf>,
    flags: Flags,
    received: i64,
    /// The uidvalidity of its mailbox.
    validity: Option<u32>,
}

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
    /// Whether the account is no longer one of the program's, and what
    /// tells the one that waits for that.
    closed: AtomicBool,
    ended: tokio::sync::Notify,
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
    use async_imap::imap_proto::{Response, Status};
    match client.read_response().await {
        // A server that is too busy, or that lets this address in no
        // more, says goodbye at once.
        Ok(Some(response))
            if matches!(
                response.parsed(),
                Response::Data {
                    status: Status::Bye,
                    ..
                }
            ) =>
        {
            Err(format!(
                "The mail server {host} does not take connections now."
            ))
        }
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
            closed: AtomicBool::new(false),
            ended: tokio::sync::Notify::new(),
        })
    }

    /// Connects and logs in, if the server does so in time.
    async fn connect(&self) -> Result<Session<Stream>, String> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(format!(
                "The account {} is not in use any more.",
                self.params.address
            ));
        }
        match tokio::time::timeout(CONNECT_IN, self.connect_now()).await {
            Ok(connected) => connected,
            Err(_) => Err(format!(
                "The mail server {} did not answer in {} seconds.",
                self.params.host,
                CONNECT_IN.as_secs()
            )),
        }
    }

    async fn connect_now(&self) -> Result<Session<Stream>, String> {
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
        self.run(what, 2, run).await
    }

    /// As [`Account::with`], for what must not be done twice: to put a
    /// message into a mailbox, to move messages. Whether the connection
    /// is still there is asked first, with something that changes
    /// nothing, and then the thing is tried once: when a connection breaks
    /// in the middle, nobody knows whether the server did it.
    async fn once<T>(
        &self,
        what: &str,
        run: impl AsyncFn(&mut Session<Stream>) -> Result<T, async_imap::error::Error>,
    ) -> Result<T, String> {
        self.ready().await?;
        self.run(what, 1, run).await
    }

    async fn run<T>(
        &self,
        what: &str,
        attempts: u8,
        run: impl AsyncFn(&mut Session<Stream>) -> Result<T, async_imap::error::Error>,
    ) -> Result<T, String> {
        let mut slot = self.session.lock().await;
        for attempt in 1..=attempts {
            let fresh = slot.is_none();
            if fresh {
                *slot = Some(self.connect().await?);
            }
            let session = slot.as_mut().expect("just made");
            match tokio::time::timeout(ANSWER_IN, run(session)).await {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(error)) if broken(&error) => {
                    *slot = None;
                    if fresh || attempt == attempts {
                        return Err(problem(what, &error));
                    }
                }
                Ok(Err(error)) => return Err(problem(what, &error)),
                // What the connection is in the middle of is not known:
                // the next request gets a new one.
                Err(_) => {
                    *slot = None;
                    return Err(format!(
                        "{what}: the mail server did not answer in {} seconds.",
                        ANSWER_IN.as_secs()
                    ));
                }
            }
        }
        unreachable!("the last attempt returns")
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
                    match session.status(name.name(), "(MESSAGES UNSEEN)").await {
                        Ok(status) => (status.exists, status.unseen.unwrap_or(0)),
                        Err(error) if broken(&error) => return Err(error),
                        // One mailbox that the server does not count, as
                        // one that went a moment ago or that this user
                        // may not read, is no reason to list none.
                        Err(_) => (0, 0),
                    }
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
                let fetched: Vec<Fetch> = match before {
                    // By their place in the mailbox: the last ones.
                    None if opened.exists == 0 => Vec::new(),
                    None => {
                        let first = opened.exists.saturating_sub(count - 1).max(1);
                        let range = format!("{first}:{}", opened.exists);
                        session
                            .fetch(range, LIST_ITEMS)
                            .await?
                            .try_collect()
                            .await?
                    }
                    Some(before) if before <= 1 => Vec::new(),
                    // The uids before it are not known, and need not
                    // follow each other: the server is asked which there
                    // are, and the highest of them are fetched.
                    Some(before) => {
                        // Where that message is in the mailbox says which
                        // are before it, by their places.
                        let at: Vec<Fetch> = session
                            .uid_fetch(before.to_string(), "(UID)")
                            .await?
                            .try_collect()
                            .await?;
                        let place = at
                            .iter()
                            .find(|fetch| fetch.uid == Some(before))
                            .map(|fetch| fetch.message);
                        match place {
                            Some(place) if place <= 1 => Vec::new(),
                            Some(place) => {
                                let first = place.saturating_sub(count).max(1);
                                session
                                    .fetch(format!("{first}:{}", place - 1), LIST_ITEMS)
                                    .await?
                                    .try_collect()
                                    .await?
                            }
                            // It is gone, as one that was moved is: the
                            // server is asked which uids are below it,
                            // which is slow in a mailbox with very many.
                            None => {
                                let found =
                                    session.uid_search(format!("UID 1:{}", before - 1)).await?;
                                let (uids, _) = newest(found, count, Some(before));
                                listed(session, &uids).await?
                            }
                        }
                    }
                };
                Ok((opened, fetched))
            })
            .await?;
        self.note_validity(mailbox, opened.uid_validity);
        fetched.sort_unstable_by_key(|fetch| std::cmp::Reverse(fetch.uid));
        let lowest_place = fetched.iter().map(|fetch| fetch.message).min();
        let messages = summaries(&fetched);
        Ok(Listing {
            more: lowest_place.is_some_and(|place| place > 1),
            total: opened.exists,
            messages,
        })
    }

    /// One message as it was sent, from the cache if it is there.
    async fn raw(&self, mailbox: &str, uid: u32) -> Result<Raw, String> {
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
        Ok(Raw {
            bytes: raw,
            file,
            flags: flags_of(fetch),
            received: received(fetch),
            validity: opened.uid_validity,
        })
    }

    /// One message, from the cache if it is there.
    pub async fn message(&self, mailbox: &str, uid: u32) -> Result<Message, String> {
        let raw = self.raw(mailbox, uid).await?;
        let mut message = parse::message(&raw.bytes, uid, raw.flags, raw.received)
            .ok_or("The message cannot be read: it is not written as mail is.")?;
        message.file = raw.file.map(|path| path.display().to_string());
        Ok(message)
    }

    /// Writes one of the files that came with a message as a file here,
    /// and gives its name: the one that is asked for, or else one in the
    /// cache, under the name that the file came with.
    pub async fn attachment(
        &self,
        mailbox: &str,
        uid: u32,
        index: usize,
        to: Option<&str>,
        replace: bool,
    ) -> Result<String, String> {
        let raw = self.raw(mailbox, uid).await?;
        let (name, bytes) =
            parse::attachment(&raw.bytes, index).ok_or("The message has no such file.")?;
        let (path, replace) = match to {
            Some(to) => {
                let path = PathBuf::from(to);
                if !path.is_absolute() {
                    return Err(format!("“{to}” does not say where the file goes."));
                }
                (path, replace)
            }
            // Its own place, which nothing else writes to.
            None => {
                let dir = match (&self.cache, raw.validity) {
                    (Some(cache), Some(validity)) => {
                        cache.files(&self.params.address, mailbox, validity, uid)
                    }
                    _ => return Err("There is no place to keep the file: save it.".to_owned()),
                };
                // Two files of a message can have one name: each has a
                // directory of its own, by its place among them.
                let dir = dir.join(index.to_string());
                std::fs::create_dir_all(&dir).map_err(|error| {
                    format!("The directory {} cannot be made: {error}.", dir.display())
                })?;
                (dir.join(name), true)
            }
        };
        let mut options = std::fs::OpenOptions::new();
        options.write(true);
        if replace {
            options.create(true).truncate(true);
        } else {
            options.create_new(true);
        }
        let written = options
            .open(&path)
            .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes));
        match written {
            Ok(()) => Ok(path.display().to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(format!("There is a file {} already.", path.display()))
            }
            Err(error) => Err(format!(
                "The file {} cannot be written: {error}.",
                path.display()
            )),
        }
    }

    /// The messages of a mailbox that a query finds, the newest first: so
    /// many at most, and only those before one of them if that is asked.
    /// The total is how many the query finds.
    pub async fn search(
        &self,
        mailbox: &str,
        query: &str,
        count: Option<u32>,
        before: Option<u32>,
    ) -> Result<Listing, String> {
        // Written in both ways: which one the server takes is known when
        // it says what it can do.
        let quoted = search::criteria(query, false)?;
        let literal = search::criteria(query, true)?;
        let count = count.unwrap_or(PAGE).clamp(1, PAGE_MAX);
        let (opened, total, more, mut fetched) = self
            .with("The search did not work", async |session| {
                let opened = session.examine(mailbox).await?;
                let criteria =
                    if quoted != literal && session.capabilities().await?.has_str("LITERAL+") {
                        &literal
                    } else {
                        &quoted
                    };
                let found = session.uid_search(criteria).await?;
                let total = u32::try_from(found.len()).unwrap_or(u32::MAX);
                let (uids, more) = newest(found, count, before);
                Ok((opened, total, more, listed(session, &uids).await?))
            })
            .await?;
        self.note_validity(mailbox, opened.uid_validity);
        fetched.sort_unstable_by_key(|fetch| std::cmp::Reverse(fetch.uid));
        Ok(Listing {
            messages: summaries(&fetched),
            total,
            more,
        })
    }

    /// Says of messages that they are read or not, starred or not.
    pub async fn flag(
        &self,
        mailbox: &str,
        uids: &[u32],
        seen: Option<bool>,
        flagged: Option<bool>,
        answered: Option<bool>,
    ) -> Result<(), String> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        self.with("The messages cannot be marked", async |session| {
            session.select(mailbox).await?;
            for (change, flag) in [
                (seen, "\\Seen"),
                (flagged, "\\Flagged"),
                (answered, "\\Answered"),
            ] {
                let Some(on) = change else { continue };
                // Silent: the server need not say back what was asked.
                let query = format!("{}FLAGS.SILENT ({flag})", if on { '+' } else { '-' });
                let _: Vec<Fetch> = session.uid_store(&set, query).await?.try_collect().await?;
            }
            Ok(())
        })
        .await
    }

    /// Moves messages to another mailbox.
    pub async fn move_to(&self, mailbox: &str, uids: &[u32], to: &str) -> Result<(), String> {
        if uids.is_empty() {
            return Ok(());
        }
        if mailbox == to {
            return Err("The messages are in that mailbox already.".to_owned());
        }
        let set = uid_set(uids);
        let moved = self
            .once("The messages cannot be moved", async |session| {
                session.select(mailbox).await?;
                let capabilities = session.capabilities().await?;
                if capabilities.has_str("MOVE") {
                    session.uid_mv(&set, to).await?;
                    return Ok(true);
                }
                // A server without MOVE: a copy, and the old ones removed,
                // which only a server with UIDPLUS does for these alone.
                if !capabilities.has_str("UIDPLUS") {
                    return Ok(false);
                }
                session.uid_copy(&set, to).await?;
                let _: Vec<Fetch> = session
                    .uid_store(&set, "+FLAGS.SILENT (\\Deleted)")
                    .await?
                    .try_collect()
                    .await?;
                let _: Vec<u32> = session.uid_expunge(&set).await?.try_collect().await?;
                Ok(true)
            })
            .await?;
        if moved {
            // What was kept of them is of no mailbox now.
            let validity = self
                .validity
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(mailbox)
                .copied();
            if let (Some(cache), Some(validity)) = (&self.cache, validity) {
                for uid in uids {
                    cache.forget(&self.params.address, mailbox, validity, *uid);
                }
            }
            Ok(())
        } else {
            Err("The mail server cannot move messages: it has neither MOVE nor UIDPLUS.".to_owned())
        }
    }

    /// The mailbox that the server says is for something, by its id.
    async fn mailbox_for(&self, wanted: &'static str) -> Result<Option<String>, String> {
        self.with("The mailboxes cannot be listed", async |session| {
            let names: Vec<_> = session
                .list(Some(""), Some("*"))
                .await?
                .try_collect()
                .await?;
            Ok(names
                .iter()
                .find(|name| role(name.name(), name.attributes()) == Some(wanted))
                .map(|name| name.name().to_owned()))
        })
        .await
    }

    /// Puts a message into a mailbox, with flags.
    async fn append(&self, mailbox: &str, flags: &str, raw: &[u8]) -> Result<(), String> {
        self.once(
            "The message cannot be put into the mailbox",
            async |session| session.append(mailbox, Some(flags), None, raw).await,
        )
        .await
    }

    /// Sends a message: hands it to the server that takes mail, then puts
    /// it with what was sent, and marks the message that it answers. The
    /// result is the id that the message got, and what did not go well
    /// after it was sent, which is then no reason to send it again.
    pub async fn send(&self, params: &OutgoingParams) -> Result<(String, Option<String>), String> {
        let Some(smtp) = &self.params.smtp else {
            return Err(format!(
                "The account {} has no server to send with: give it (smtp host port) in mail-accounts.",
                self.params.address
            ));
        };
        let outgoing = compose::build(params, false)?;
        let sent = smtp::send(
            smtp,
            &self.tls,
            &self.params.user,
            &self.params.password,
            &outgoing.from,
            &outgoing.recipients,
            &outgoing.raw,
        );
        match tokio::time::timeout(ANSWER_IN, sent).await {
            Ok(sent) => sent?,
            Err(_) => {
                return Err(format!(
                    "The mail server {} did not answer in {} seconds. Whether it took the \
                     message is not known: look in the mailbox of what was sent.",
                    smtp.host,
                    ANSWER_IN.as_secs()
                ));
            }
        }
        // It is sent. From here a failure is told, and is not one of the
        // sending.
        let mut notes = Vec::new();
        if self.params.save_sent {
            let kept = match self.mailbox_for("sent").await {
                Ok(Some(sent)) => self.append(&sent, "(\\Seen)", &outgoing.raw).await,
                Ok(None) => Err("The server names no mailbox for what was sent.".to_owned()),
                Err(problem) => Err(problem),
            };
            if let Err(problem) = kept {
                notes.push(format!(
                    "It was sent, but not put with what was sent. {problem}"
                ));
            }
        }
        if let Some(answered) = &params.answers
            && let Err(problem) = self
                .flag(&answered.mailbox, &[answered.uid], None, None, Some(true))
                .await
        {
            notes.push(problem);
        }
        Ok((
            outgoing.message_id,
            (!notes.is_empty()).then(|| notes.join(" ")),
        ))
    }

    /// Keeps a message that is not finished, in the mailbox for drafts.
    pub async fn draft(&self, params: &OutgoingParams) -> Result<(), String> {
        let outgoing = compose::build(params, true)?;
        let drafts = self
            .mailbox_for("drafts")
            .await?
            .ok_or("The server names no mailbox for drafts.")?;
        self.append(&drafts, "(\\Draft \\Seen)", &outgoing.raw)
            .await
    }

    /// Waits in the inbox, on a connection of its own, for the server to
    /// say that something happened, for as long as the program runs. Then
    /// the editor is told the mailboxes anew, and the messages that came.
    pub async fn watch(&self, out: Output) {
        let address = self.params.address.clone();
        let mut retry = RETRY_FIRST;
        loop {
            match self.watch_once(&out, &mut retry).await {
                // The connection ended in good order: at once again.
                Ok(()) => {}
                Err(problem) => {
                    log(format!(
                        "amacs-mail: {address}: waiting for new mail stopped: {problem} \
                         It starts again in {} seconds.",
                        retry.as_secs()
                    ));
                    tokio::time::sleep(retry).await;
                    retry = (retry * 2).min(RETRY_MOST);
                }
            }
        }
    }

    /// One connection's worth of [`Account::watch`].
    async fn watch_once(&self, out: &Output, retry: &mut Duration) -> Result<(), String> {
        let failed = |error: async_imap::error::Error| problem("The mail server", &error);
        let mut session = self.connect().await?;
        let opened = session.examine(INBOX).await.map_err(failed)?;
        // The uid that the next message gets: what has that or more is new.
        let mut next = opened.uid_next.unwrap_or(1);
        let late = || {
            format!(
                "The mail server did not answer in {} seconds.",
                CONNECT_IN.as_secs()
            )
        };
        loop {
            let mut idle = session.idle();
            tokio::time::timeout(CONNECT_IN, idle.init())
                .await
                .map_err(|_| late())?
                .map_err(failed)?;
            let (wait, _stop) = idle.wait_with_timeout(IDLE_FOR);
            let response = wait.await.map_err(failed)?;
            session = tokio::time::timeout(CONNECT_IN, idle.done())
                .await
                .map_err(|_| late())?
                .map_err(failed)?;
            // The server waited as asked: a failure after this is a new
            // one. Before it, as with a server that cannot wait at all,
            // each try is later than the one before.
            *retry = RETRY_FIRST;
            let told = matches!(response, IdleResponse::NewData(_));
            // What happened is asked for, not read off what the server
            // sent: a message came, went, or was marked. It is asked also
            // when the server said nothing in all that time, for what it
            // said while the connection was not waiting.
            let opened = session.examine(INBOX).await.map_err(failed)?;
            let now = opened.uid_next.unwrap_or(next);
            if !told && now <= next {
                continue;
            }
            if now > next {
                let fetched: Vec<Fetch> = session
                    .uid_fetch(format!("{next}:*"), LIST_ITEMS)
                    .await
                    .map_err(failed)?
                    .try_collect()
                    .await
                    .map_err(failed)?;
                // `n:*` names the last message also when n is past it.
                let mut new: Vec<Summary> = summaries(&fetched)
                    .into_iter()
                    .filter(|summary| summary.uid >= next)
                    .collect();
                new.sort_unstable_by_key(|summary| std::cmp::Reverse(summary.uid));
                next = now;
                if !new.is_empty() {
                    out.new_mail(&self.params.address, INBOX, &new);
                }
            }
            match self.mailboxes().await {
                Ok(mailboxes) => out.mailboxes(&self.params.address, &mailboxes),
                Err(problem) => log(format!("amacs-mail: {problem}")),
            }
        }
    }

    /// Says goodbye to the server, if there is a connection.
    /// A request that is under way is waited for, but not for long.
    pub async fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        // Kept for the one that waits, if it does not wait yet.
        self.ended.notify_one();
        let _ = tokio::time::timeout(GOODBYE_IN, async {
            if let Some(mut session) = self.session.lock().await.take() {
                let _ = session.logout().await;
            }
        })
        .await;
    }

    /// Whether the account is closed.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Returns when the account is closed.
    pub async fn ended(&self) {
        if !self.closed.load(Ordering::Relaxed) {
            self.ended.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use serde_json::Value;

    use super::*;
    use crate::testserver::{Server, mail};

    /// Runs a test with its server, on one thread as the program runs.
    fn with_server(test: impl AsyncFnOnce(Server, Account)) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tasks = tokio::task::LocalSet::new();
        tasks.block_on(&runtime, async {
            let server = Server::start().await;
            let account = Account::new(server.account(), None).unwrap();
            let run = tokio::time::timeout(Duration::from_secs(20), test(server, account));
            run.await.expect("the test ends in time");
        });
    }

    #[test]
    fn uids_are_named_in_runs() {
        assert_eq!(uid_set(&[5]), "5");
        assert_eq!(uid_set(&[3, 1, 2, 2, 7, 9, 8]), "1:3,7:9");
        assert_eq!(uid_set(&[10, 30, 20]), "10,20,30");
        assert_eq!(uid_set(&[]), "");
    }

    #[test]
    fn mailboxes_and_messages_are_read_and_nothing_is_changed() {
        with_server(async |server, account| {
            for n in 1..=5 {
                server.deliver(
                    "INBOX",
                    mail("Ada <ada@example.org>", &format!("Number {n}"), "Hello"),
                );
            }
            let mailboxes = account.mailboxes().await.unwrap();
            let seen: Vec<_> = mailboxes
                .iter()
                .map(|mailbox| {
                    (
                        mailbox.id.as_str(),
                        mailbox.role,
                        mailbox.messages,
                        mailbox.unseen,
                    )
                })
                .collect();
            assert_eq!(
                seen,
                [
                    ("Archive", Some("archive"), 0, 0),
                    ("Drafts", Some("drafts"), 0, 0),
                    ("INBOX", Some("inbox"), 5, 5),
                    ("Sent", Some("sent"), 0, 0),
                    ("Trash", Some("trash"), 0, 0)
                ]
            );
            // The newest two, then those before them.
            let listing = account.messages("INBOX", Some(2), None).await.unwrap();
            let uids =
                |listing: &Listing| listing.messages.iter().map(|m| m.uid).collect::<Vec<_>>();
            assert_eq!(
                (uids(&listing), listing.total, listing.more),
                (vec![5, 4], 5, true)
            );
            assert_eq!(listing.messages[0].subject, "Number 5");
            assert_eq!(listing.messages[0].from[0].name.as_deref(), Some("Ada"));
            let earlier = account.messages("INBOX", Some(10), Some(4)).await.unwrap();
            assert_eq!((uids(&earlier), earlier.more), (vec![3, 2, 1], false));
            let message = account.message("INBOX", 3).await.unwrap();
            assert_eq!(
                (message.summary.subject.as_str(), message.text.as_str()),
                ("Number 3", "Hello")
            );

            // Read only: the mailbox was never opened to be written to,
            // and the messages are as they were.
            let commands = server.commands();
            assert!(
                commands.iter().any(|command| command == "EXAMINE INBOX"),
                "{commands:?}"
            );
            assert!(
                !commands
                    .iter()
                    .any(|command| command.starts_with("SELECT") || command.contains("STORE")),
                "{commands:?}"
            );
            assert!(server.messages("INBOX").iter().all(|message| !message.seen));
        });
    }

    #[test]
    fn the_certificate_that_the_account_names_is_believed_and_no_other() {
        with_server(async |server, _| {
            let shown = crate::connect::fingerprint(&crate::testserver::Server::certificate());
            let secure = server.account_with_tls().await;
            // Nothing vouches for the certificate: an account that names
            // none does not get in, and is told what the server shows.
            let account = Account::new(secure.clone(), None).unwrap();
            let problem = account.ready().await.unwrap_err();
            assert!(
                problem.contains("is not trusted") && problem.contains(&shown),
                "{problem}"
            );
            // Nor does one that names another.
            let other = AccountParams {
                certificate: Some("AB".repeat(32)),
                ..secure.clone()
            };
            let problem = Account::new(other, None)
                .unwrap()
                .ready()
                .await
                .unwrap_err();
            assert!(
                problem.contains("shows another certificate") && problem.contains(&shown),
                "{problem}"
            );
            assert!(!server.commands().iter().any(|command| command == "LOGIN"));
            // The one that names it does, however it writes the name.
            let named = AccountParams {
                certificate: Some(shown.replace(':', " ").to_lowercase()),
                ..secure
            };
            let account = Account::new(named, None).unwrap();
            account.ready().await.unwrap();
            assert_eq!(account.mailboxes().await.unwrap().len(), 5);
        });
    }

    #[test]
    fn a_message_is_fetched_once_and_then_read_from_the_cache() {
        with_server(async |server, _| {
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().to_owned());
            let account = Account::new(server.account(), Some(cache)).unwrap();
            server.deliver("INBOX", mail("a@example.org", "Kept", "The text"));
            let first = account.message("INBOX", 1).await.unwrap();
            let file = first.file.clone().unwrap();
            assert!(file.ends_with("me@example.org/INBOX/7/1.eml"), "{file}");
            server.commands();
            let again = account.message("INBOX", 1).await.unwrap();
            assert_eq!(again.text, "The text");
            let commands = server.commands();
            assert!(
                !commands.iter().any(|command| command.contains("BODY")),
                "{commands:?}"
            );
            // A message that is gone says so.
            let problem = account.message("INBOX", 9).await.err().unwrap();
            assert_eq!(problem, "The message is not in the mailbox any more.");
        });
    }

    #[test]
    fn messages_are_found_by_what_they_say() {
        with_server(async |server, account| {
            server.deliver("INBOX", mail("ada@example.org", "Tea", "On Thursday?"));
            server.deliver(
                "INBOX",
                mail("brook@example.org", "The kettle", "It is broken."),
            );
            server.deliver(
                "INBOX",
                mail("ada@example.org", "Re: The kettle", "På torsdag."),
            );
            let subjects = async |query: &str| -> Vec<String> {
                let found = account.search("INBOX", query, None, None).await.unwrap();
                found.messages.into_iter().map(|m| m.subject).collect()
            };
            // The newest first.
            assert_eq!(subjects("kettle").await, ["Re: The kettle", "The kettle"]);
            assert_eq!(subjects("from:ada").await, ["Re: The kettle", "Tea"]);
            assert_eq!(
                subjects("from:ada subject:kettle").await,
                ["Re: The kettle"]
            );
            assert_eq!(subjects("\"is broken\"").await, ["The kettle"]);
            // Other letters go as bytes to a server that takes them so,
            // and between quotes to one that does not say so.
            server.commands();
            assert_eq!(subjects("på").await, ["Re: The kettle"]);
            assert!(
                server
                    .commands()
                    .iter()
                    .any(|command| command.contains("UID SEARCH CHARSET UTF-8 OR TEXT på")),
                "the words were sent"
            );
            server.without_literal();
            assert_eq!(subjects("på").await, ["Re: The kettle"]);
            assert!(subjects("coffee").await.is_empty());
            // So many at a time, and then those before the last.
            let first = account
                .search("INBOX", "is:unread", Some(2), None)
                .await
                .unwrap();
            assert_eq!((first.total, first.more), (3, true));
            assert_eq!(first.messages.len(), 2);
            let rest = account
                .search("INBOX", "is:unread", Some(2), Some(first.messages[1].uid))
                .await
                .unwrap();
            assert_eq!((rest.messages.len(), rest.more), (1, false));
            assert_eq!(rest.messages[0].subject, "Tea");
            // A query that asks nothing does not reach the server.
            server.commands();
            let problem = account
                .search("INBOX", " ", None, None)
                .await
                .err()
                .unwrap();
            assert_eq!(problem, "Write what to search for.");
            assert!(server.commands().is_empty());
        });
    }

    #[test]
    fn a_file_of_a_message_is_written_where_asked_or_kept() {
        with_server(async |server, _| {
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().join("cache"));
            let account = Account::new(server.account(), Some(cache)).unwrap();
            let raw = "From: a@example.org\r\nSubject: Report\r\nMIME-Version: 1.0\r\n\
                Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
                --b\r\nContent-Type: text/plain\r\n\r\nSee the file.\r\n\
                --b\r\nContent-Type: text/plain; name=\"../notes.txt\"\r\n\
                Content-Disposition: attachment; filename=\"../notes.txt\"\r\n\r\n\
                The notes.\r\n--b--\r\n";
            server.deliver("INBOX", raw.to_owned());
            let listed = account.message("INBOX", 1).await.unwrap();
            assert_eq!(listed.attachments[0].name, "_notes.txt");

            // Without a place it goes into the cache, beside the message.
            let kept = account
                .attachment("INBOX", 1, 0, None, false)
                .await
                .unwrap();
            assert!(
                kept.ends_with("me@example.org/INBOX/7/1.files/0/_notes.txt"),
                "{kept}"
            );
            assert_eq!(
                std::fs::read_to_string(&kept).unwrap().trim_end(),
                "The notes."
            );
            // And again, over what is there.
            account
                .attachment("INBOX", 1, 0, None, false)
                .await
                .unwrap();

            let to = dir.path().join("mine.txt");
            let to = to.to_str().unwrap();
            let saved = account
                .attachment("INBOX", 1, 0, Some(to), false)
                .await
                .unwrap();
            assert_eq!(saved, to);
            assert_eq!(
                std::fs::read_to_string(to).unwrap().trim_end(),
                "The notes."
            );
            // A file that is there stays, unless it is said that it may go.
            std::fs::write(to, "mine").unwrap();
            let problem = account
                .attachment("INBOX", 1, 0, Some(to), false)
                .await
                .err()
                .unwrap();
            assert_eq!(problem, format!("There is a file {to} already."));
            assert_eq!(std::fs::read_to_string(to).unwrap(), "mine");
            account
                .attachment("INBOX", 1, 0, Some(to), true)
                .await
                .unwrap();
            assert_eq!(
                std::fs::read_to_string(to).unwrap().trim_end(),
                "The notes."
            );

            let problem = account
                .attachment("INBOX", 1, 4, None, false)
                .await
                .err()
                .unwrap();
            assert_eq!(problem, "The message has no such file.");
            let problem = account
                .attachment("INBOX", 1, 0, Some("notes.txt"), false)
                .await
                .err()
                .unwrap();
            assert!(problem.contains("does not say where"), "{problem}");
        });
    }

    #[test]
    fn messages_are_marked_and_moved() {
        with_server(async |server, account| {
            for n in 1..=4 {
                server.deliver("INBOX", mail("a@example.org", &format!("Number {n}"), "x"));
            }
            account
                .flag("INBOX", &[1, 2, 4], Some(true), None, None)
                .await
                .unwrap();
            account
                .flag("INBOX", &[2], Some(false), Some(true), None)
                .await
                .unwrap();
            let state: Vec<_> = server
                .messages("INBOX")
                .iter()
                .map(|message| (message.uid, message.seen, message.flagged))
                .collect();
            assert_eq!(
                state,
                [
                    (1, true, false),
                    (2, false, true),
                    (3, false, false),
                    (4, true, false)
                ]
            );
            let listing = account.messages("INBOX", None, None).await.unwrap();
            assert!(listing.messages[0].seen && listing.messages[2].flagged);

            account.move_to("INBOX", &[1, 2], "Archive").await.unwrap();
            assert_eq!(server.messages("INBOX").len(), 2);
            assert_eq!(server.messages("Archive").len(), 2);
            let commands = server.commands();
            assert!(
                commands
                    .iter()
                    .any(|command| command == "UID MOVE 1:2 Archive"),
                "{commands:?}"
            );

            assert!(account.move_to("INBOX", &[3], "INBOX").await.is_err());
            let problem = account
                .move_to("INBOX", &[3], "Nowhere")
                .await
                .err()
                .unwrap();
            assert!(
                problem.starts_with("The messages cannot be moved"),
                "{problem}"
            );
            assert_eq!(server.messages("INBOX").len(), 2);
        });
    }

    #[test]
    fn a_server_without_move_gets_a_copy_and_the_old_ones_removed() {
        with_server(async |server, account| {
            server.without_move();
            for n in 1..=3 {
                server.deliver("INBOX", mail("a@example.org", &format!("Number {n}"), "x"));
            }
            account.move_to("INBOX", &[2], "Trash").await.unwrap();
            let left: Vec<u32> = server.messages("INBOX").iter().map(|m| m.uid).collect();
            assert_eq!(left, [1, 3]);
            assert_eq!(server.messages("Trash").len(), 1);
        });
    }

    #[test]
    fn a_wrong_password_is_a_sentence() {
        with_server(async |server, _| {
            let mut params = server.account();
            params.password = "wrong".to_owned();
            let account = Account::new(params, None).unwrap();
            let problem = account.ready().await.err().unwrap();
            assert!(
                problem.starts_with("The mail server does not let me@example.org in"),
                "{problem}"
            );
        });
    }

    fn outgoing(to: &str) -> OutgoingParams {
        OutgoingParams {
            account: "me@example.org".to_owned(),
            from: "Me <me@example.org>".to_owned(),
            to: to.to_owned(),
            cc: String::new(),
            bcc: "hidden@example.org".to_owned(),
            subject: "Re: Number 1".to_owned(),
            text: "Yes.\n.A line that starts with a dot.\n".to_owned(),
            in_reply_to: None,
            references: Vec::new(),
            attachments: Vec::new(),
            answers: Some(crate::protocol::Answered {
                mailbox: "INBOX".to_owned(),
                uid: 1,
            }),
        }
    }

    #[test]
    fn a_message_is_sent_kept_and_what_it_answers_marked() {
        with_server(async |server, _| {
            let account = Account::new(server.account_that_sends().await, None).unwrap();
            server.deliver("INBOX", mail("ada@example.org", "Number 1", "x"));
            let (id, note) = account
                .send(&outgoing("Ada <ada@example.org>"))
                .await
                .unwrap();
            assert!(id.ends_with("@example.org"), "{id}");
            assert_eq!(note, None);
            let sent = server.sent();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].from, "me@example.org");
            assert_eq!(sent[0].to, ["ada@example.org", "hidden@example.org"]);
            // As it was written, the line with the dot too, and without
            // who was hidden.
            assert!(
                sent[0].raw.contains("\r\n.A line that starts with a dot."),
                "{}",
                sent[0].raw
            );
            assert!(!sent[0].raw.contains("hidden"));
            // The same message is with what was sent, as read.
            let kept = server.messages("Sent");
            assert_eq!(kept.len(), 1);
            assert!(kept[0].seen);
            assert_eq!(kept[0].raw, sent[0].raw);
            assert!(server.messages("INBOX")[0].answered);
        });
    }

    #[test]
    fn what_cannot_be_sent_is_said_and_nothing_is_kept() {
        with_server(async |server, account| {
            // An account that only reads.
            let problem = account
                .send(&outgoing("ada@example.org"))
                .await
                .unwrap_err();
            assert!(problem.contains("has no server to send with"), "{problem}");
            let account = Account::new(server.account_that_sends().await, None).unwrap();
            let problem = account
                .send(&outgoing("x@refused.example"))
                .await
                .unwrap_err();
            assert!(
                problem.contains("did not take mail to x@refused.example: 550"),
                "{problem}"
            );
            let mut nobody = outgoing("");
            nobody.bcc = String::new();
            let problem = account.send(&nobody).await.unwrap_err();
            assert!(problem.contains("to nobody"), "{problem}");
            assert!(server.sent().is_empty());
            assert!(server.messages("Sent").is_empty());
            // A wrong password.
            let mut params = server.account_that_sends().await;
            params.password = "wrong".to_owned();
            // The reading side would refuse first: only the sending is tried.
            let outgoing = compose::build(&outgoing("ada@example.org"), false).unwrap();
            let tls = Tls::new(&params).unwrap();
            let problem = smtp::send(
                params.smtp.as_ref().unwrap(),
                &tls,
                &params.user,
                &params.password,
                &outgoing.from,
                &outgoing.recipients,
                &outgoing.raw,
            )
            .await
            .unwrap_err();
            assert!(
                problem.contains("did not let me@example.org in: 535"),
                "{problem}"
            );
        });
    }

    #[test]
    fn a_draft_is_kept_in_the_mailbox_for_drafts() {
        with_server(async |server, account| {
            let mut unfinished = outgoing("");
            unfinished.bcc = String::new();
            account.draft(&unfinished).await.unwrap();
            let drafts = server.messages("Drafts");
            assert_eq!(drafts.len(), 1);
            assert!(drafts[0].draft && drafts[0].seen);
            assert!(drafts[0].raw.contains("Subject: Re: Number 1"));
            assert!(server.sent().is_empty());
        });
    }

    /// Where a test reads what the program would tell the editor.
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Lines {
        fn events(&self) -> Vec<Value> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    #[test]
    fn mail_that_comes_is_told_while_the_program_waits() {
        with_server(async |server, account| {
            server.deliver("INBOX", mail("a@example.org", "Old", "x"));
            let lines = Lines::default();
            let out = Output::to(Box::new(lines.clone()));
            let account = Arc::new(account);
            let watching = account.clone();
            tokio::task::spawn_local(async move { watching.watch(out).await });
            // Until the connection waits.
            let waits = async || {
                loop {
                    if server.commands().iter().any(|command| command == "IDLE") {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            waits().await;
            assert!(lines.events().is_empty());
            server.deliver("INBOX", mail("Brook <brook@example.org>", "New", "y"));
            loop {
                if lines.events().len() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let events = lines.events();
            assert_eq!(events[0]["event"], "new-mail");
            assert_eq!(events[0]["mailbox"], "INBOX");
            let new = events[0]["messages"].as_array().unwrap();
            assert_eq!(new.len(), 1);
            assert_eq!(
                (&new[0]["uid"], &new[0]["subject"]),
                (&Value::from(2), &Value::from("New"))
            );
            assert_eq!(events[1]["event"], "mailboxes");
            assert_eq!(events[1]["mailboxes"][2]["unseen"], 2);
            // It waits again, and tells of the next one too, and only it.
            waits().await;
            server.deliver("INBOX", mail("c@example.org", "Newer", "z"));
            loop {
                if lines.events().len() >= 4 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let new = lines.events()[2]["messages"].as_array().unwrap().clone();
            assert_eq!(new.len(), 1);
            assert_eq!(new[0]["subject"], "Newer");
        });
    }
}
