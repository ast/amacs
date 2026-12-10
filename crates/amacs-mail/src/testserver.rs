//! A mail server for the tests of this program: enough of IMAP for what
//! the program asks, over plain TCP on a port of this computer, with its
//! mailboxes in memory. It notes every command that it is given.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

use crate::protocol::{AccountParams, Security};

/// A message of the server.
#[derive(Clone)]
pub struct Stored {
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub raw: String,
}

#[derive(Default)]
struct State {
    /// The mailboxes by their names, each with its messages in order.
    mailboxes: BTreeMap<String, Vec<Stored>>,
    next_uid: u32,
    commands: Vec<String>,
    /// Whether the server says that it can move messages.
    no_move: bool,
}

#[derive(Clone)]
pub struct Server {
    state: Arc<Mutex<State>>,
    /// Told when something came, for a connection that waits.
    news: Arc<Notify>,
    port: u16,
}

/// A message as it is sent, from someone, about something.
pub fn mail(from: &str, subject: &str, body: &str) -> String {
    format!(
        "From: {from}\r\nTo: me@example.org\r\nSubject: {subject}\r\n\
         Date: Thu, 10 Dec 2026 09:30:00 +0100\r\n\r\n{body}\r\n"
    )
}

impl Server {
    /// Starts a server with an inbox and two other mailboxes.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            state: Arc::new(Mutex::new(State {
                next_uid: 1,
                ..State::default()
            })),
            news: Arc::new(Notify::new()),
            port: listener.local_addr().unwrap().port(),
        };
        for name in ["INBOX", "Archive", "Trash"] {
            server
                .state
                .lock()
                .unwrap()
                .mailboxes
                .insert(name.to_owned(), Vec::new());
        }
        let accepting = server.clone();
        tokio::task::spawn_local(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let server = accepting.clone();
                tokio::task::spawn_local(async move { server.serve(stream).await });
            }
        });
        server
    }

    /// The account that reaches this server.
    pub fn account(&self) -> AccountParams {
        AccountParams {
            address: "me@example.org".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: self.port,
            security: Security::None,
            user: "me@example.org".to_owned(),
            password: "secret".to_owned(),
            certificate: None,
        }
    }

    /// Puts a message into a mailbox, as when mail comes, and tells the
    /// connections that wait.
    pub fn deliver(&self, mailbox: &str, raw: String) -> u32 {
        let mut state = self.state.lock().unwrap();
        let uid = state.next_uid;
        state.next_uid += 1;
        state.mailboxes.get_mut(mailbox).unwrap().push(Stored {
            uid,
            seen: false,
            flagged: false,
            raw,
        });
        drop(state);
        self.news.notify_waiters();
        uid
    }

    pub fn without_move(&self) {
        self.state.lock().unwrap().no_move = true;
    }

    pub fn messages(&self, mailbox: &str) -> Vec<Stored> {
        self.state.lock().unwrap().mailboxes[mailbox].clone()
    }

    /// The commands so far, without their tags, and forgets them.
    pub fn commands(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().commands)
    }

    fn fetch_line(place: usize, message: &Stored, items: &str) -> String {
        let mut flags = Vec::new();
        if message.seen {
            flags.push("\\Seen");
        }
        if message.flagged {
            flags.push("\\Flagged");
        }
        let mut line = format!(
            "* {place} FETCH (UID {} FLAGS ({}) RFC822.SIZE {} INTERNALDATE \"10-Dec-2026 09:30:00 +0100\"",
            message.uid,
            flags.join(" "),
            message.raw.len()
        );
        if items.contains("BODY.PEEK[HEADER]") {
            let header = message.raw.split("\r\n\r\n").next().unwrap().to_owned() + "\r\n\r\n";
            line.push_str(&format!(" BODY[HEADER] {{{}}}\r\n{header}", header.len()));
        }
        if items.contains("BODY.PEEK[]") {
            line.push_str(&format!(
                " BODY[] {{{}}}\r\n{}",
                message.raw.len(),
                message.raw
            ));
        }
        line.push_str(")\r\n");
        line
    }

    /// The numbers that a set names, of those up to `last`.
    fn in_set(set: &str, number: u32, last: u32) -> bool {
        set.split(',').any(|part| {
            let bound = |text: &str| {
                if text == "*" {
                    last
                } else {
                    text.parse().unwrap_or(0)
                }
            };
            match part.split_once(':') {
                Some((from, to)) => {
                    let (from, to) = (bound(from), bound(to));
                    (from.min(to)..=from.max(to)).contains(&number)
                }
                None => bound(part) == number,
            }
        })
    }

    async fn serve(self, stream: TcpStream) {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut selected: Option<String> = None;
        write.write_all(b"* OK ready\r\n").await.unwrap();
        while let Ok(Some(line)) = lines.next_line().await {
            let (tag, command) = line.split_once(' ').unwrap_or((&line, ""));
            let command = command.replace('"', "");
            self.state
                .lock()
                .unwrap()
                .commands
                .push(if command.starts_with("LOGIN") {
                    "LOGIN".to_owned()
                } else {
                    command.clone()
                });
            let words: Vec<&str> = command.split(' ').collect();
            let mut out = String::new();
            let mut status = "OK done".to_owned();
            match words.as_slice() {
                ["LOGIN", user, password] => {
                    if *user != "me@example.org" || *password != "secret" {
                        status = "NO wrong".to_owned();
                    }
                }
                ["CAPABILITY"] => {
                    let moves = if self.state.lock().unwrap().no_move {
                        ""
                    } else {
                        " MOVE"
                    };
                    out = format!("* CAPABILITY IMAP4rev1 IDLE UIDPLUS{moves}\r\n");
                }
                ["LIST", ..] => {
                    for name in self.state.lock().unwrap().mailboxes.keys() {
                        let attribute = match name.as_str() {
                            "Archive" => "\\Archive",
                            "Trash" => "\\Trash",
                            _ => "",
                        };
                        out.push_str(&format!("* LIST ({attribute}) \"/\" \"{name}\"\r\n"));
                    }
                }
                ["STATUS", name, ..] => {
                    let state = self.state.lock().unwrap();
                    let messages = &state.mailboxes[*name];
                    out = format!(
                        "* STATUS \"{name}\" (MESSAGES {} UNSEEN {})\r\n",
                        messages.len(),
                        messages.iter().filter(|message| !message.seen).count()
                    );
                }
                ["EXAMINE" | "SELECT", name] => {
                    let state = self.state.lock().unwrap();
                    match state.mailboxes.get(*name) {
                        Some(messages) => {
                            out = format!(
                                "* {} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 7] ok\r\n\
                                 * OK [UIDNEXT {}] ok\r\n* FLAGS (\\Seen \\Flagged \\Deleted)\r\n",
                                messages.len(),
                                state.next_uid
                            );
                            selected = Some((*name).to_owned());
                        }
                        None => status = "NO no such mailbox".to_owned(),
                    }
                }
                ["FETCH", set, ..] | ["UID", "FETCH", set, ..] => {
                    let by_uid = words[0] == "UID";
                    let state = self.state.lock().unwrap();
                    let messages = &state.mailboxes[selected.as_ref().unwrap()];
                    let last = if by_uid {
                        messages.last().map_or(0, |message| message.uid)
                    } else {
                        messages.len() as u32
                    };
                    for (index, message) in messages.iter().enumerate() {
                        let number = if by_uid {
                            message.uid
                        } else {
                            index as u32 + 1
                        };
                        if Self::in_set(set, number, last) {
                            out.push_str(&Self::fetch_line(index + 1, message, &command));
                        }
                    }
                }
                ["UID", "SEARCH", "UID", set] => {
                    let state = self.state.lock().unwrap();
                    let messages = &state.mailboxes[selected.as_ref().unwrap()];
                    let last = messages.last().map_or(0, |message| message.uid);
                    out = "* SEARCH".to_owned();
                    for message in messages {
                        if Self::in_set(set, message.uid, last) {
                            out.push_str(&format!(" {}", message.uid));
                        }
                    }
                    out.push_str("\r\n");
                }
                ["UID", "STORE", set, change, flag] => {
                    let mut state = self.state.lock().unwrap();
                    let messages = state.mailboxes.get_mut(selected.as_ref().unwrap()).unwrap();
                    let last = messages.last().map_or(0, |message| message.uid);
                    let on = change.starts_with('+');
                    for message in messages.iter_mut() {
                        if Self::in_set(set, message.uid, last) {
                            match *flag {
                                "(\\Seen)" => message.seen = on,
                                "(\\Flagged)" => message.flagged = on,
                                _ => {}
                            }
                        }
                    }
                }
                ["UID", "MOVE" | "COPY", set, to] => {
                    let mut state = self.state.lock().unwrap();
                    let from = selected.clone().unwrap();
                    let last = state.mailboxes[&from]
                        .last()
                        .map_or(0, |message| message.uid);
                    let (going, staying): (Vec<Stored>, Vec<Stored>) = state.mailboxes[&from]
                        .iter()
                        .cloned()
                        .partition(|message| Self::in_set(set, message.uid, last));
                    if !state.mailboxes.contains_key(*to) {
                        status = "NO no such mailbox".to_owned();
                    } else {
                        if words[1] == "MOVE" {
                            state.mailboxes.insert(from, staying);
                        }
                        for mut message in going {
                            message.uid = state.next_uid;
                            state.next_uid += 1;
                            state.mailboxes.get_mut(*to).unwrap().push(message);
                        }
                    }
                }
                ["UID", "EXPUNGE", set] => {
                    let mut state = self.state.lock().unwrap();
                    let messages = state.mailboxes.get_mut(selected.as_ref().unwrap()).unwrap();
                    let last = messages.last().map_or(0, |message| message.uid);
                    messages.retain(|message| !Self::in_set(set, message.uid, last));
                }
                ["IDLE"] => {
                    write.write_all(b"+ idling\r\n").await.unwrap();
                    // Until the client says that it is done, tell of what
                    // comes.
                    loop {
                        tokio::select! {
                            () = self.news.notified() => {
                                let count = self.state.lock().unwrap()
                                    .mailboxes[selected.as_ref().unwrap()].len();
                                write.write_all(format!("* {count} EXISTS\r\n").as_bytes())
                                    .await.unwrap();
                            }
                            line = lines.next_line() => {
                                if !matches!(line, Ok(Some(ref done)) if done == "DONE") {
                                    return;
                                }
                                break;
                            }
                        }
                    }
                }
                ["NOOP"] => {}
                ["LOGOUT"] => {
                    let _ = write
                        .write_all(format!("* BYE\r\n{tag} OK bye\r\n").as_bytes())
                        .await;
                    return;
                }
                _ => status = "BAD not known to the server of the tests".to_owned(),
            }
            out.push_str(&format!("{tag} {status}\r\n"));
            if write.write_all(out.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}
