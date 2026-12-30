//! A mail server for the tests of this program: enough of IMAP for what
//! the program asks, over plain TCP on a port of this computer, with its
//! mailboxes in memory. It notes every command that it is given. It can
//! be reached with TLS too, on another port, where it shows a certificate
//! that nothing vouches for, as a bridge on this computer does.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

use crate::protocol::{AccountParams, Security};

/// The certificate that the server shows, and its key: made for the tests
/// and of no other use. Both are DER in base64.
const CERTIFICATE: &str = "\
    MIIBrTCCAVKgAwIBAgIUbQCLgXG/h4nMf3KdClJKzIPB6C4wCgYIKoZIzj0EAwIwIjEgMB4GA1UE\
    AwwXdGhlIHNlcnZlciBvZiB0aGUgdGVzdHMwIBcNMjYxMjExMTUwMzEzWhgPMjEyNjExMTcxNTAz\
    MTNaMCIxIDAeBgNVBAMMF3RoZSBzZXJ2ZXIgb2YgdGhlIHRlc3RzMFkwEwYHKoZIzj0CAQYIKoZI\
    zj0DAQcDQgAEV8ZWO53ez7aKAKdAO02cRubF5smcVMaEFpPlscLzh+/TGMkI+jtueqtxiL0t+EPE\
    V/5196RGacz9qf45o3W9NqNkMGIwHQYDVR0OBBYEFGwQq+yZPz5RgnyEfmpFuULUEvcGMB8GA1Ud\
    IwQYMBaAFGwQq+yZPz5RgnyEfmpFuULUEvcGMA8GA1UdEwEB/wQFMAMBAf8wDwYDVR0RBAgwBocE\
    fwAAATAKBggqhkjOPQQDAgNJADBGAiEA/VzJ8s1tCI+uOvb0utwv9unzISl6+Wi6nfQ3TVRdxY0C\
    IQCq7w0P2MpLz0zIF5t8L7LMVVjDn2H5noJKhsxfoS1n8g==";
const KEY: &str = "\
    MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgFOazEex5wNS0bOhTEqbkaEzvGnjN\
    d+U5GtovxoiWZ/ShRANCAARXxlY7nd7PtooAp0A7TZxG5sXmyZxUxoQWk+WxwvOH79MYyQj6O256\
    q3GIvS34Q8RX/nX3pEZpzP2p/jmjdb02";

/// A message of the server.
#[derive(Clone)]
pub struct Stored {
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
    pub raw: String,
}

/// A message that was handed to the server to send.
#[derive(Clone, Debug)]
pub struct Sent {
    pub from: String,
    pub to: Vec<String>,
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
    /// Whether it says that it takes text as bytes without being asked.
    no_literal: bool,
    /// What was handed over to send.
    sent: Vec<Sent>,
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
        for name in ["INBOX", "Archive", "Drafts", "Sent", "Trash"] {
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
            smtp: None,
            save_sent: true,
        }
    }

    /// The certificate that the server shows with TLS, as it is sent.
    pub fn certificate() -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(CERTIFICATE)
            .unwrap()
    }

    /// The account that reaches this server with TLS from the first byte,
    /// on another port, and names no certificate to believe.
    pub async fn account_with_tls(&self) -> AccountParams {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        let key = base64::engine::general_purpose::STANDARD
            .decode(KEY)
            .unwrap();
        // The provider that the program itself uses; see `connect.rs`.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(Self::certificate())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = self.clone();
        tokio::task::spawn_local(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (server, acceptor) = (server.clone(), acceptor.clone());
                tokio::task::spawn_local(async move {
                    // A client that does not believe the certificate
                    // ends the handshake.
                    if let Ok(stream) = acceptor.accept(stream).await {
                        server.serve(stream).await;
                    }
                });
            }
        });
        AccountParams {
            port,
            security: Security::Tls,
            ..self.account()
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
            answered: false,
            draft: false,
            raw,
        });
        drop(state);
        self.news.notify_waiters();
        uid
    }

    /// The account with a server to send with too: this one's other port.
    pub async fn account_that_sends(&self) -> AccountParams {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = self.clone();
        tokio::task::spawn_local(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let server = server.clone();
                tokio::task::spawn_local(async move { server.take_mail(stream).await });
            }
        });
        AccountParams {
            smtp: Some(crate::protocol::ServerParams {
                host: "127.0.0.1".to_owned(),
                port,
                security: Security::None,
            }),
            ..self.account()
        }
    }

    /// What was handed over to send, so far.
    pub fn sent(&self) -> Vec<Sent> {
        self.state.lock().unwrap().sent.clone()
    }

    /// Enough of SMTP to take a message from who logs in rightly. It takes
    /// none for an address at refused.example.
    async fn take_mail(self, stream: TcpStream) {
        use base64::Engine as _;
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let login = base64::engine::general_purpose::STANDARD.encode("\0me@example.org\0secret");
        let (mut from, mut to) = (String::new(), Vec::new());
        write.write_all(b"220 ready\r\n").await.unwrap();
        while let Ok(Some(line)) = lines.next_line().await {
            let between = |line: &str| {
                line.split_once('<')
                    .and_then(|(_, rest)| rest.split_once('>'))
                    .map(|(address, _)| address.to_owned())
                    .unwrap_or_default()
            };
            let answer = if line.starts_with("EHLO") {
                "250-hello\r\n250-8BITMIME\r\n250 AUTH PLAIN LOGIN\r\n".to_owned()
            } else if let Some(given) = line.strip_prefix("AUTH PLAIN ") {
                if given == login {
                    "235 welcome\r\n"
                } else {
                    "535 no\r\n"
                }
                .to_owned()
            } else if line.starts_with("MAIL FROM:") {
                from = between(&line);
                "250 ok\r\n".to_owned()
            } else if line.starts_with("RCPT TO:") {
                let address = between(&line);
                if address.ends_with("@refused.example") {
                    "550 nobody of that name here\r\n".to_owned()
                } else {
                    to.push(address);
                    "250 ok\r\n".to_owned()
                }
            } else if line == "DATA" {
                write.write_all(b"354 go on\r\n").await.unwrap();
                let mut raw = String::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    if line == "." {
                        break;
                    }
                    raw.push_str(line.strip_prefix('.').unwrap_or(&line));
                    raw.push_str("\r\n");
                }
                self.state.lock().unwrap().sent.push(Sent {
                    from: std::mem::take(&mut from),
                    to: std::mem::take(&mut to),
                    raw,
                });
                "250 taken\r\n".to_owned()
            } else if line == "QUIT" {
                let _ = write.write_all(b"221 bye\r\n").await;
                return;
            } else {
                "500 not known\r\n".to_owned()
            };
            if write.write_all(answer.as_bytes()).await.is_err() {
                return;
            }
        }
    }

    pub fn without_move(&self) {
        self.state.lock().unwrap().no_move = true;
    }

    pub fn without_literal(&self) {
        self.state.lock().unwrap().no_literal = true;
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

    /// The keys of a SEARCH command as it was sent, each with its text
    /// if it has one, without the quotes.
    fn search_keys(line: &str) -> Vec<(String, String)> {
        let rest = line.split_once("SEARCH ").map_or("", |(_, rest)| rest);
        let rest = rest.strip_prefix("CHARSET UTF-8 ").unwrap_or(rest);
        let mut keys = Vec::new();
        let mut rest = rest.trim();
        while !rest.is_empty() {
            let (key, after) = rest.split_once(' ').unwrap_or((rest, ""));
            let mut text = String::new();
            rest = after;
            if let Some(quoted) = after.strip_prefix('"') {
                let mut chars = quoted.char_indices();
                let mut end = quoted.len();
                while let Some((index, c)) = chars.next() {
                    match c {
                        '\\' => text.extend(chars.next().map(|(_, c)| c)),
                        '"' => {
                            end = index + 1;
                            break;
                        }
                        c => text.push(c),
                    }
                }
                rest = quoted[end..].trim_start();
            }
            keys.push((key.to_owned(), text));
        }
        keys
    }

    /// Whether a message is one that all keys of a search ask for. After
    /// OR come two keys, of which one is enough.
    fn found_all(message: &Stored, keys: &[(String, String)]) -> bool {
        match keys {
            [] => true,
            [(or, _), first, second, rest @ ..] if or == "OR" => {
                (Self::found(message, first) || Self::found(message, second))
                    && Self::found_all(message, rest)
            }
            [key, rest @ ..] => Self::found(message, key) && Self::found_all(message, rest),
        }
    }

    /// Whether a message is one that a key of a search asks for.
    fn found(message: &Stored, (key, text): &(String, String)) -> bool {
        let (header, body) = message
            .raw
            .split_once("\r\n\r\n")
            .unwrap_or((&message.raw, ""));
        let has = |all: &str| all.to_lowercase().contains(&text.to_lowercase());
        let field = |name: &str| {
            header
                .lines()
                .any(|line| line.starts_with(name) && has(&line[name.len()..]))
        };
        match key.as_str() {
            "TEXT" => has(&message.raw),
            "BODY" => has(body),
            "FROM" => field("From:"),
            "TO" => field("To:"),
            "SUBJECT" => field("Subject:"),
            "UNSEEN" => !message.seen,
            "SEEN" => message.seen,
            "FLAGGED" => message.flagged,
            _ => false,
        }
    }

    async fn serve(self, stream: impl AsyncRead + AsyncWrite + Unpin) {
        let (read, mut write) = tokio::io::split(stream);
        let mut lines = BufReader::new(read).lines();
        let mut selected: Option<String> = None;
        write.write_all(b"* OK ready\r\n").await.unwrap();
        while let Ok(Some(mut line)) = lines.next_line().await {
            // Text that is sent as a count of bytes and then the bytes,
            // without waiting to be asked (LITERAL+), goes on in the next
            // line: it is put between quotes, as other text is.
            while let Some((before, count)) = line
                .strip_suffix("+}")
                .and_then(|line| line.rsplit_once('{'))
            {
                let count: usize = count.parse().unwrap();
                let before = before.to_owned();
                let next = lines.next_line().await.unwrap().unwrap();
                let (text, after) = next.split_at(count);
                line = format!("{before}\"{text}\"{after}");
            }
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
                    let literal = if self.state.lock().unwrap().no_literal {
                        ""
                    } else {
                        " LITERAL+"
                    };
                    out = format!("* CAPABILITY IMAP4rev1 IDLE UIDPLUS{moves}{literal}\r\n");
                }
                ["LIST", ..] => {
                    for name in self.state.lock().unwrap().mailboxes.keys() {
                        let attribute = match name.as_str() {
                            "Archive" => "\\Archive",
                            "Drafts" => "\\Drafts",
                            "Sent" => "\\Sent",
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
                ["UID", "SEARCH", ..] => {
                    let keys = Self::search_keys(&line);
                    let state = self.state.lock().unwrap();
                    out = "* SEARCH".to_owned();
                    for message in &state.mailboxes[selected.as_ref().unwrap()] {
                        if Self::found_all(message, &keys) {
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
                                "(\\Answered)" => message.answered = on,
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
                ["APPEND", name, ..] => {
                    // The message follows, when the server has said to
                    // go on: so many bytes as the command says.
                    let size: usize = command
                        .rsplit_once('{')
                        .and_then(|(_, size)| size.trim_end_matches('}').parse().ok())
                        .unwrap();
                    write.write_all(b"+ go on\r\n").await.unwrap();
                    let mut raw = vec![0; size];
                    let reader = lines.get_mut();
                    tokio::io::AsyncReadExt::read_exact(reader, &mut raw)
                        .await
                        .unwrap();
                    // The line of the command ends after the message.
                    let _ = lines.next_line().await;
                    let mut state = self.state.lock().unwrap();
                    let uid = state.next_uid;
                    match state.mailboxes.get_mut(*name) {
                        Some(messages) => {
                            messages.push(Stored {
                                uid,
                                seen: command.contains("\\Seen"),
                                flagged: false,
                                answered: false,
                                draft: command.contains("\\Draft"),
                                raw: String::from_utf8(raw).unwrap(),
                            });
                            state.next_uid += 1;
                        }
                        None => status = "NO no such mailbox".to_owned(),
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
