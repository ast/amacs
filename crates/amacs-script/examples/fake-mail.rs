//! The program that speaks to mail servers, for tests: it speaks to the
//! editor as `amacs-mail` does, in lines of JSON on standard input and
//! output, and to no server. Each account that "start" names has an inbox
//! of five messages, of which two are not read, mailboxes for the archive,
//! the trash and what was sent, a mailbox "Folders" that holds none and
//! one in it. The account "broken@example.org" does not work. "messages"
//! gives two at a time when it is asked for two; "message" gives the text
//! of the message, and for the uid 3 a file with it.
//!
//! "flag" and "move" are kept, so that what is listed after them shows
//! them: the messages that are moved are gone from the inbox. To move the
//! message with the uid 1 fails. When the message with the uid 2 is marked
//! as not read, mail comes: a message with the uid 6.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

fn send(message: &Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{message}").expect("the editor is reading");
    out.flush().expect("the editor is reading");
}

fn mailbox(id: &str, role: Option<&str>, selectable: bool, messages: u64, unseen: u64) -> Value {
    let mut parts: Vec<&str> = id.split('/').collect();
    let name = parts.pop().unwrap_or(id);
    let mut mailbox = json!({
        "id": id, "name": name, "path": parts, "selectable": selectable,
        "messages": messages, "unseen": unseen,
    });
    if let Some(role) = role {
        mailbox["role"] = json!(role);
    }
    mailbox
}

/// What was changed since the program started.
#[derive(Default)]
struct Changes {
    seen: HashMap<u64, bool>,
    flagged: HashMap<u64, bool>,
    gone: Vec<u64>,
    /// The highest uid of the inbox.
    last: u64,
}

impl Changes {
    /// The uids of the inbox, the lowest first.
    fn there(&self) -> Vec<u64> {
        (1..=self.last)
            .filter(|uid| !self.gone.contains(uid))
            .collect()
    }

    fn unseen(&self) -> u64 {
        self.there()
            .iter()
            .filter(|uid| summary(**uid, self)["seen"] == false)
            .count() as u64
    }
}

fn mailboxes(account: &str, changes: &Changes) {
    let gone = changes.gone.len() as u64;
    let mailboxes = [
        mailbox("Folders", None, false, 0, 0),
        mailbox("Archive", Some("archive"), true, gone, 0),
        mailbox("Trash", Some("trash"), true, 0, 0),
        mailbox("Sent", Some("sent"), true, 1, 0),
        mailbox("Folders/Bills", None, true, 0, 0),
        mailbox(
            "INBOX",
            Some("inbox"),
            true,
            changes.there().len() as u64,
            changes.unseen(),
        ),
    ];
    send(&json!({"event": "mailboxes", "account": account, "mailboxes": mailboxes}));
}

/// The messages of the inbox, by their uids.
fn summary(uid: u64, changes: &Changes) -> Value {
    let (from, subject, seen): (&str, &str, bool) = match uid {
        6 => ("Dee", "News", false),
        5 => ("Ada Lovelace", "Tea on Thursday", false),
        4 => ("Brook", "Re: The kettle", true),
        3 => ("Cy", "The report, with a rather long subject line", false),
        2 => ("Ada Lovelace", "The kettle", true),
        _ => ("", "", true),
    };
    let sender = if from.is_empty() {
        json!({"address": "nobody@example.org"})
    } else {
        let local = from.split(' ').next().unwrap_or(from).to_lowercase();
        json!({"name": from, "address": format!("{local}@example.org")})
    };
    json!({
        "uid": uid, "subject": subject, "from": [sender],
        "to": [{"address": "me@example.org"}], "cc": [],
        // The second day of 2026 and the days after, at noon.
        "date": 1_767_355_200 + uid * 86_400, "size": 1000 * uid,
        "seen": changes.seen.get(&uid).copied().unwrap_or(seen),
        "flagged": changes.flagged.get(&uid).copied().unwrap_or(uid == 4),
        "answered": uid == 2, "draft": false,
    })
}

fn uids_of(params: &Value) -> Vec<u64> {
    params["uids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect()
}

fn start(params: &Value, changes: &Changes) {
    for account in params["accounts"].as_array().into_iter().flatten() {
        let address = account["address"].as_str().unwrap_or("");
        send(&json!({"event": "account", "account": address, "state": "connecting"}));
        let problem = if address == "broken@example.org" {
            Some("The mail server does not let broken@example.org in.")
        } else if account["password"] != "secret" {
            Some("The password is not the one of the tests.")
        } else {
            None
        };
        match problem {
            Some(problem) => send(&json!({
                "event": "account", "account": address, "state": "error", "message": problem,
            })),
            None => {
                send(&json!({"event": "account", "account": address, "state": "ready"}));
                mailboxes(address, changes);
            }
        }
    }
}

fn main() {
    let mut changes = Changes {
        last: 5,
        ..Changes::default()
    };
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = &request["id"];
        let params = &request["params"];
        let account = params["account"].as_str().unwrap_or("");
        let mut news = None;
        let result: Result<Value, String> = match request["method"].as_str().unwrap_or("") {
            "start" => {
                start(params, &changes);
                Ok(Value::Null)
            }
            "mailboxes" => {
                mailboxes(account, &changes);
                Ok(Value::Null)
            }
            "messages" if params["mailbox"] == "INBOX" => {
                let count = params["count"].as_u64().unwrap_or(50);
                let before = params["before"].as_u64().unwrap_or(changes.last + 1);
                let there = changes.there();
                let uids: Vec<u64> = there
                    .iter()
                    .copied()
                    .filter(|uid| *uid < before)
                    .rev()
                    .take(count as usize)
                    .collect();
                let listed: Vec<Value> = uids.iter().map(|uid| summary(*uid, &changes)).collect();
                Ok(json!({
                    "messages": listed,
                    "total": there.len(),
                    "more": uids.last() > there.first(),
                }))
            }
            "messages" => Ok(json!({"messages": [], "total": 0, "more": false})),
            "flag" => {
                let uids = uids_of(params);
                for uid in &uids {
                    if let Some(seen) = params["seen"].as_bool() {
                        changes.seen.insert(*uid, seen);
                    }
                    if let Some(flagged) = params["flagged"].as_bool() {
                        changes.flagged.insert(*uid, flagged);
                    }
                }
                if params["seen"] == false && uids == [2] && changes.last == 5 {
                    changes.last = 6;
                    news = Some(json!({
                        "event": "new-mail", "account": account, "mailbox": "INBOX",
                        "messages": [summary(6, &changes)],
                    }));
                }
                mailboxes(account, &changes);
                Ok(Value::Null)
            }
            "move" if uids_of(params).contains(&1) => {
                Err("The messages cannot be moved: no.".to_owned())
            }
            "move" => {
                changes.gone.extend(uids_of(params));
                mailboxes(account, &changes);
                Ok(Value::Null)
            }
            "message" => match params["uid"]
                .as_u64()
                .filter(|uid| changes.there().contains(uid))
            {
                Some(uid) => {
                    let mut message = summary(uid, &changes);
                    message["text"] = json!(match uid {
                        5 => "Hello,\n\nWill you come for tea on Thursday?\n\nAda",
                        1 => "",
                        _ => "The text of the message.",
                    });
                    message["html"] = json!(false);
                    message["attachments"] = if uid == 3 {
                        json!([{"name": "report.pdf", "kind": "application/pdf", "size": 2048}])
                    } else {
                        json!([])
                    };
                    Ok(message)
                }
                None => Err("The message is not in the mailbox any more.".to_owned()),
            },
            other => Err(format!("The mail program has no method “{other}”.")),
        };
        send(&match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(error) => json!({"id": id, "error": error}),
        });
        if let Some(news) = news {
            send(&news);
        }
    }
}
