//! The program that speaks to mail servers, for tests: it speaks to the
//! editor as `amacs-mail` does, in lines of JSON on standard input and
//! output, and to no server. Each account that "start" names has an inbox
//! of five messages, of which two are not read, mailboxes for the archive,
//! the trash and what was sent, a mailbox "Folders" that holds none and
//! one in it. The account "broken@example.org" does not work. "messages"
//! gives two at a time when it is asked for two; "message" gives the text
//! of the message, and for the uid 3 two files with it. The message with
//! the uid 2 is HTML only, with a link and a picture, and the one with the
//! uid 4 has its text both plain and as HTML. "attachment" writes the
//! second file of the uid 3 where it is asked to, or into a directory for
//! what is not kept. "search" finds the messages of the inbox that have
//! the query in what they are about or in who they are from.
//!
//! "flag" and "move" are kept, so that what is listed after them shows
//! them: the messages that are moved are gone from the inbox. To move the
//! message with the uid 1 fails. When the message with the uid 2 is marked
//! as not read, mail comes: a message with the uid 6.
//!
//! "send" puts the message into the mailbox "Sent" and "draft" into
//! "Drafts", where they are listed and shown as they were given, the files
//! by their names; a message to an address with "refused" in it is not
//! taken. The message that one answers is marked as answered. A draft
//! gives who was hidden and what it answers back, and "attachment" writes
//! its files out. If
//! the environment variable `FAKE_MAIL_PICTURE` names a file, the message
//! with the uid 2 has that as the picture that its HTML names.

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
    answered: Vec<u64>,
    /// The messages that were sent and those that were kept as drafts,
    /// each with its uid: whole messages, as "message" gives them.
    sent: Vec<Value>,
    drafts: Vec<Value>,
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
        mailbox(
            "Drafts",
            Some("drafts"),
            true,
            changes.drafts.len() as u64,
            0,
        ),
        mailbox("Sent", Some("sent"), true, changes.sent.len() as u64, 0),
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
        // The third went to others too.
        "to": if uid == 3 {
            json!([{"address": "me@example.org"}, {"name": "Brook", "address": "brook@example.org"}])
        } else {
            json!([{"address": "me@example.org"}])
        },
        "cc": if uid == 3 { json!([{"address": "dee@example.org"}]) } else { json!([]) },
        // The second day of 2026 and the days after, at noon.
        "date": 1_767_355_200 + uid * 86_400, "size": 1000 * uid,
        "seen": changes.seen.get(&uid).copied().unwrap_or(seen),
        "flagged": changes.flagged.get(&uid).copied().unwrap_or(uid == 4),
        "answered": uid == 2 || changes.answered.contains(&uid), "draft": false,
        "message_id": format!("{uid}@example.org"),
        "references": if uid == 4 { json!(["2@example.org"]) } else { json!([]) },
    })
}

/// A message that the editor wrote, as the program gives one back.
fn written(params: &Value, uid: u64, draft: bool) -> Value {
    let people = |key: &str| -> Vec<Value> {
        params[key]
            .as_str()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|person| !person.is_empty())
            .map(|person| match person.split_once(" <") {
                Some((name, address)) => {
                    json!({"name": name, "address": address.trim_end_matches('>')})
                }
                None => json!({"address": person}),
            })
            .collect()
    };
    let files: Vec<Value> = params["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|path| {
            let name = path.rsplit('/').next().unwrap_or(path);
            json!({"name": name, "kind": "application/octet-stream", "size": 1})
        })
        .collect();
    let mut message = json!({
        "uid": uid, "subject": params["subject"], "from": people("from"),
        "to": people("to"), "cc": people("cc"), "bcc": people("bcc"),
        "date": 1_767_355_200u64 + 10 * 86_400, "size": 100,
        "seen": true, "flagged": false, "answered": false, "draft": draft,
        "message_id": format!("{uid}@example.org"),
        "references": params.get("references").cloned().unwrap_or(json!([])),
        "text": params["text"], "attachments": files,
    });
    // A draft says what it answers.
    if draft && params["answers"].is_object() {
        message["answers"] = params["answers"].clone();
    }
    message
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
            "messages" if params["mailbox"] == "Sent" || params["mailbox"] == "Drafts" => {
                let kept = if params["mailbox"] == "Sent" {
                    &changes.sent
                } else {
                    &changes.drafts
                };
                let listed: Vec<&Value> = kept.iter().rev().collect();
                Ok(json!({"messages": listed, "total": kept.len(), "more": false}))
            }
            "messages" => Ok(json!({"messages": [], "total": 0, "more": false})),
            "search" => {
                let query = params["query"].as_str().unwrap_or("").to_lowercase();
                let count = params["count"].as_u64().unwrap_or(50) as usize;
                let before = params["before"].as_u64().unwrap_or(u64::MAX);
                let found: Vec<Value> = changes
                    .there()
                    .into_iter()
                    .rev()
                    .filter(|_| params["mailbox"] == "INBOX")
                    .map(|uid| summary(uid, &changes))
                    .filter(|message| {
                        let about = message["subject"].as_str().unwrap_or("");
                        let from = message["from"][0]["name"].as_str().unwrap_or("");
                        format!("{about}\n{from}").to_lowercase().contains(&query)
                    })
                    .collect();
                let listed: Vec<&Value> = found
                    .iter()
                    .filter(|message| message["uid"].as_u64().unwrap_or(0) < before)
                    .collect();
                Ok(json!({
                    "messages": listed.iter().take(count).collect::<Vec<_>>(),
                    "total": found.len(),
                    "more": listed.len() > count,
                }))
            }
            "attachment" if params["uid"] == 3 && params["index"] == 1 => {
                let to = match params["to"].as_str() {
                    Some(to) => std::path::PathBuf::from(to),
                    None => {
                        let dir =
                            std::env::temp_dir().join(format!("fake-mail-{}", std::process::id()));
                        std::fs::create_dir_all(&dir).expect("a directory can be made");
                        dir.join("notes.txt")
                    }
                };
                if params["to"].is_string() && params["replace"] != true && to.exists() {
                    Err(format!("There is a file {} already.", to.display()))
                } else {
                    std::fs::write(&to, "The notes.\n")
                        .map(|()| json!({"file": to.display().to_string()}))
                        .map_err(|error| error.to_string())
                }
            }
            "attachment" if params["uid"] == 2 && params["index"] == 0 => {
                std::env::var("FAKE_MAIL_PICTURE")
                    .map(|file| json!({"file": file}))
                    .map_err(|_| "The message has no such file.".to_owned())
            }
            // A file of a draft is written out with what its name says.
            "attachment" if params["mailbox"] == "Drafts" => changes
                .drafts
                .iter()
                .find(|draft| draft["uid"] == params["uid"])
                .and_then(|draft| {
                    draft["attachments"][params["index"].as_u64()? as usize]["name"].as_str()
                })
                .map(|name| {
                    let dir =
                        std::env::temp_dir().join(format!("fake-mail-{}", std::process::id()));
                    std::fs::create_dir_all(&dir).expect("a directory can be made");
                    let to = dir.join(name);
                    std::fs::write(&to, format!("kept: {name}\n")).expect("a file can be made");
                    json!({"file": to.display().to_string()})
                })
                .ok_or_else(|| "The message has no such file.".to_owned()),
            "attachment" => Err("The message has no such file.".to_owned()),
            "send"
                if params["to"]
                    .as_str()
                    .is_some_and(|to| to.contains("refused")) =>
            {
                Err(
                    "The mail server 127.0.0.1 did not take mail to the address: 550 nobody"
                        .to_owned(),
                )
            }
            "send" => {
                let uid = 100 + changes.sent.len() as u64;
                changes.sent.push(written(params, uid, false));
                if let Some(answered) = params["answers"]["uid"].as_u64() {
                    changes.answered.push(answered);
                }
                mailboxes(account, &changes);
                Ok(json!({"message_id": format!("{uid}@example.org"), "note": null}))
            }
            "draft" => {
                let uid = 200 + changes.drafts.len() as u64;
                changes.drafts.push(written(params, uid, true));
                mailboxes(account, &changes);
                Ok(Value::Null)
            }
            "move" if params["mailbox"] == "Drafts" => {
                let gone = uids_of(params);
                changes
                    .drafts
                    .retain(|draft| !gone.contains(&draft["uid"].as_u64().unwrap_or(0)));
                mailboxes(account, &changes);
                Ok(Value::Null)
            }
            "message" if params["mailbox"] == "Sent" || params["mailbox"] == "Drafts" => changes
                .sent
                .iter()
                .chain(&changes.drafts)
                .find(|message| message["uid"] == params["uid"])
                .cloned()
                .ok_or_else(|| "The message is not in the mailbox any more.".to_owned()),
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
                        1 | 2 => "",
                        _ => "The text of the message.",
                    });
                    match uid {
                        2 => {
                            message["html"] = json!(
                                "<h1>The kettle</h1><p>The kettle is <b>broken</b>. See \
                                 <a href=\"https://example.org/kettle\">the page</a>.</p>\
                                 <p><img src=\"cid:pic@example.org\" alt=\"kettle\"></p>\
                                 <p><a href=\"/ssh:evil.example.org:/x\">Unsubscribe</a> or \
                                 <a href=\"mail-file:0\">look</a> or \
                                 <a href=\"file:///etc/passwd\">read</a>.</p>"
                            );
                        }
                        4 => message["html"] = json!("<p>The <i>text</i> as HTML.</p>"),
                        _ => {}
                    }
                    if uid == 3 {
                        message["file"] = json!("/tmp/fake-mail/3.eml");
                    }
                    // With a picture to give, the second has the one that
                    // its HTML names.
                    let picture = std::env::var("FAKE_MAIL_PICTURE").is_ok();
                    message["attachments"] = if uid == 2 && picture {
                        json!([{"name": "kettle.png", "kind": "image/png", "size": 100,
                                "id": "pic@example.org"}])
                    } else if uid == 3 {
                        json!([
                            {"name": "report.pdf", "kind": "application/pdf", "size": 2048},
                            {"name": "notes.txt", "kind": "text/plain", "size": 11,
                             "id": "notes@example.org"},
                        ])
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
