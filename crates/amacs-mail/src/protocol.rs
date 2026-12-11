//! The lines of JSON that the editor and this program exchange.
//!
//! The editor writes requests, one object on a line of standard input:
//! `{"id": n, "method": "...", "params": {...}}`. This program answers each
//! with `{"id": n, "result": ...}` or `{"id": n, "error": "text"}`, and tells
//! what happens meanwhile with `{"event": "...", ...}`. Standard output
//! carries nothing else: what is for a person to read goes to standard error,
//! which the editor logs. `docs/mail.md` has the methods and the events.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A request of the editor. The id goes back as it came, whatever it is, so
/// that the editor finds the answer's request.
#[derive(Debug, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: Value,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl Request {
    /// The request of a line, or why the line is none.
    pub fn parse(line: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(line).map_err(|error| error.to_string())?;
        if !value.is_object() {
            return Err("a request is an object".to_owned());
        }
        serde_json::from_value(value).map_err(|error| error.to_string())
    }

    /// The parameters as a method wants them, or a sentence for the editor.
    pub fn params<T: for<'de> Deserialize<'de>>(&self) -> Result<T, String> {
        // A request without parameters may leave them out.
        let params = if self.params.is_null() {
            json!({})
        } else {
            self.params.clone()
        };
        serde_json::from_value(params).map_err(|error| {
            format!(
                "The parameters of “{}” are not as they must be: {error}.",
                self.method
            )
        })
    }
}

/// How the connection to a server is kept from others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte, as on port 993.
    Tls,
    /// Plain at first, then TLS when the server has said that it can.
    #[default]
    Starttls,
    /// Not at all: for a server on this computer that has no TLS.
    None,
}

/// A server of an account: where it is and how it is spoken to.
#[derive(Clone, Debug, Deserialize)]
pub struct ServerParams {
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub security: Security,
}

fn yes() -> bool {
    true
}

/// One account of "start": where its mail is and who asks for it. All of
/// it is the editor's to say, from its options; this program knows of no
/// server.
#[derive(Clone, Debug, Deserialize)]
pub struct AccountParams {
    /// The address, which is the account's name in every request.
    pub address: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub security: Security,
    /// The name to log in with.
    pub user: String,
    pub password: String,
    /// The SHA-256 of the one certificate that the server may show, in hex,
    /// with or without colons. Without it the certificate must be one that
    /// the system trusts for the host.
    #[serde(default)]
    pub certificate: Option<String>,
    /// The server that takes mail to send. Without it the account can only
    /// read. The name, the password and the certificate are those above.
    #[serde(default)]
    pub smtp: Option<ServerParams>,
    /// Whether a message that was sent is put into the mailbox for what
    /// was sent. Some servers do that themselves, and then it is twice.
    #[serde(default = "yes")]
    pub save_sent: bool,
}

/// The parameters of "start".
#[derive(Deserialize)]
pub struct StartParams {
    pub accounts: Vec<AccountParams>,
}

/// The parameters of "mailboxes".
#[derive(Deserialize)]
pub struct AccountOnly {
    pub account: String,
}

/// The parameters of "messages".
#[derive(Deserialize)]
pub struct MessagesParams {
    pub account: String,
    /// The mailbox by its id, the name as the server has it.
    pub mailbox: String,
    /// How many, the newest ones.
    #[serde(default)]
    pub count: Option<u32>,
    /// Only those before the message with this uid: the ones that a list
    /// which ends with it goes on with.
    #[serde(default)]
    pub before: Option<u32>,
}

/// The parameters of "message".
#[derive(Deserialize)]
pub struct MessageParams {
    pub account: String,
    pub mailbox: String,
    pub uid: u32,
}

/// The parameters of "search": the messages of a mailbox that a query
/// finds, as "messages" gives them.
#[derive(Deserialize)]
pub struct SearchParams {
    pub account: String,
    pub mailbox: String,
    /// What to find, as `search::criteria` reads it.
    pub query: String,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub before: Option<u32>,
}

/// The parameters of "attachment": one of the files of a message, to
/// write as a file here.
#[derive(Deserialize)]
pub struct AttachmentParams {
    pub account: String,
    pub mailbox: String,
    pub uid: u32,
    /// Its place among the files of the message, from 0.
    pub index: usize,
    /// The file to write. Without it the file is written into the cache,
    /// under the name that it came with.
    #[serde(default)]
    pub to: Option<String>,
    /// Whether a file that is there may be written over.
    #[serde(default)]
    pub replace: bool,
}

/// The parameters of "flag": what to say of some messages of a mailbox.
/// What is left out stays as it is.
#[derive(Deserialize)]
pub struct FlagParams {
    pub account: String,
    pub mailbox: String,
    pub uids: Vec<u32>,
    /// Whether they are read.
    #[serde(default)]
    pub seen: Option<bool>,
    /// Whether they are starred.
    #[serde(default)]
    pub flagged: Option<bool>,
    /// Whether they are answered.
    #[serde(default)]
    pub answered: Option<bool>,
}

/// The parameters of "move".
#[derive(Deserialize)]
pub struct MoveParams {
    pub account: String,
    pub mailbox: String,
    pub uids: Vec<u32>,
    /// The mailbox that they go to, by its id.
    pub to: String,
}

/// The parameters of "send" and "draft": a message as it is written.
#[derive(Clone, Debug, Deserialize)]
pub struct OutgoingParams {
    pub account: String,
    /// Who it is from, as a header has it: `Name <address>`.
    pub from: String,
    /// Who it is to, as headers have them, with commas between.
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub text: String,
    /// The id of the message that it answers.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    /// The ids of the talk that it is in, the first first.
    #[serde(default)]
    pub references: Vec<String>,
    /// Files to send with it, by their paths.
    #[serde(default)]
    pub attachments: Vec<String>,
    /// The message that it answers, to mark as answered when it is sent.
    #[serde(default)]
    pub answers: Option<Answered>,
}

/// A message of a mailbox that another answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    pub mailbox: String,
    pub uid: u32,
}

/// What an account is doing, as the "account" event tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Connecting,
    Ready,
    Error,
}

/// A mailbox of an account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MailboxInfo {
    /// The name as the server has it, which requests name it by.
    pub id: String,
    /// The name for people: the last part of it, decoded.
    pub name: String,
    /// The names of the mailboxes that it is in, outermost first.
    pub path: Vec<String>,
    /// What it is for, where the server says: `inbox`, `sent`, `drafts`,
    /// `trash`, `junk`, `archive`, `flagged` or `all`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<&'static str>,
    /// Whether it holds messages. One that does not is there for those
    /// under it.
    pub selectable: bool,
    pub messages: u32,
    pub unseen: u32,
}

/// Who a message is from or to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Person {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub address: String,
}

/// A message as a list shows it: what its header says, and its flags.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub uid: u32,
    pub subject: String,
    pub from: Vec<Person>,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    /// Seconds since 1970: when it says that it was written, or else when
    /// the server got it. 0 if neither is known.
    pub date: i64,
    pub size: u32,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
    /// Who an answer goes to, if that is not who it is from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reply_to: Vec<Person>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The ids of the messages that it answers, the first of the talk
    /// first: what threads are made of.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
}

/// A file that came with a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Attachment {
    pub name: String,
    /// The media type, as `application/pdf`.
    pub kind: String,
    pub size: usize,
    /// The name that the HTML of the message has for it, if it is a
    /// picture of that: what follows `cid:` there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// A message with what it says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Message {
    #[serde(flatten)]
    pub summary: Summary,
    /// The text of the message: of its parts that are plain text. Empty
    /// for a message that is HTML only.
    pub text: String,
    /// Who it also went to without the others being told: only a
    /// message that was not sent yet, a draft, still says so.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bcc: Vec<Person>,
    /// The message as HTML, if it has a part that is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
    /// The message that it answers, which a draft says, so that the one
    /// is marked as answered when the other is sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<Answered>,
    /// The file of the message as it was sent, in the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Where the lines for the editor go. All who write share one, so that each
/// line is written whole.
#[derive(Clone)]
pub struct Output(Arc<Mutex<Box<dyn Write + Send>>>);

impl Output {
    /// The output that the editor reads.
    pub fn stdout() -> Self {
        Self::to(Box::new(io::stdout()))
    }

    /// An output to somewhere else, which tests read.
    pub fn to(writer: Box<dyn Write + Send>) -> Self {
        Self(Arc::new(Mutex::new(writer)))
    }

    fn line(&self, message: &Value) {
        let mut out = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // When the editor is gone there is nobody to tell. The end of
        // standard input stops the program then.
        let _ = writeln!(out, "{message}").and_then(|()| out.flush());
    }

    pub fn answer(&self, id: &Value, outcome: &Result<Value, String>) {
        self.line(&match outcome {
            Ok(result) => json!({"id": id, "result": result}),
            Err(error) => json!({"id": id, "error": error}),
        });
    }

    /// Tells what an account is doing.
    pub fn account(&self, address: &str, state: State, message: Option<&str>) {
        let mut event = json!({"event": "account", "account": address, "state": state});
        if let Some(message) = message {
            event["message"] = json!(message);
        }
        self.line(&event);
    }

    /// Tells of messages that came to a mailbox while the program ran.
    pub fn new_mail(&self, address: &str, mailbox: &str, messages: &[Summary]) {
        self.line(&json!({
            "event": "new-mail", "account": address, "mailbox": mailbox, "messages": messages,
        }));
    }

    /// Tells the mailboxes of an account, all of them.
    pub fn mailboxes(&self, address: &str, mailboxes: &[MailboxInfo]) {
        self.line(&json!({"event": "mailboxes", "account": address, "mailboxes": mailboxes}));
    }
}

/// A line for the editor's log, on standard error.
pub fn log(text: impl std::fmt::Display) {
    eprintln!("{text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_an_object_with_a_method() {
        let request =
            Request::parse(r#"{"id": 3, "method": "mailboxes", "params": {"account": "a@b"}}"#)
                .unwrap();
        assert_eq!(request.id, json!(3));
        assert_eq!(request.method, "mailboxes");
        assert_eq!(request.params::<AccountOnly>().unwrap().account, "a@b");
        assert!(Request::parse("[1]").is_err());
        assert!(Request::parse("{").is_err());
        // Parameters that are not as they must be are a sentence.
        let request = Request::parse(r#"{"id": 1, "method": "message", "params": {}}"#).unwrap();
        let problem = request.params::<MessageParams>().err().unwrap();
        assert!(
            problem.starts_with("The parameters of “message”"),
            "{problem}"
        );
    }

    #[test]
    fn an_account_needs_no_more_than_where_and_who() {
        let account: AccountParams = serde_json::from_value(json!({
            "address": "a@example.org", "host": "127.0.0.1", "port": 1143,
            "user": "a@example.org", "password": "secret"
        }))
        .unwrap();
        assert_eq!(account.security, Security::Starttls);
        assert_eq!(account.certificate, None);
    }
}
