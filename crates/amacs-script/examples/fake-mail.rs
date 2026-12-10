//! The program that speaks to mail servers, for tests: it speaks to the
//! editor as `amacs-mail` does, in lines of JSON on standard input and
//! output, and to no server. Each account that "start" names has an inbox
//! of five messages, of which two are not read, a mailbox for what was
//! sent, a mailbox "Folders" that holds none and one in it. The account
//! "broken@example.org" does not work. "messages" gives two at a time when
//! it is asked for two; "message" gives the text of the message, and for
//! the uid 3 a file with it.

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

fn mailboxes(account: &str) {
    send(
        &json!({"event": "mailboxes", "account": account, "mailboxes": [
            mailbox("Folders", None, false, 0, 0),
            mailbox("Sent", Some("sent"), true, 1, 0),
            mailbox("Folders/Bills", None, true, 0, 0),
            mailbox("INBOX", Some("inbox"), true, 5, 2),
        ]}),
    );
}

/// The messages of the inbox, by their uids.
fn summary(uid: u64) -> Value {
    let (from, subject, seen): (&str, &str, bool) = match uid {
        5 => ("Ada Lovelace", "Tea on Thursday", false),
        4 => ("Brook", "Re: The kettle", true),
        3 => ("Cy", "The report, with a rather long subject line", false),
        2 => ("Ada Lovelace", "The kettle", true),
        _ => ("", "", true),
    };
    json!({
        "uid": uid, "subject": subject,
        "from": [if from.is_empty() {
            json!({"address": "nobody@example.org"})
        } else {
            json!({"name": from, "address": format!("{}@example.org", from.split(' ').next().unwrap().to_lowercase())})
        }],
        "to": [{"address": "me@example.org"}], "cc": [],
        // The second day of 2026 and the days after, at noon.
        "date": 1_767_355_200 + uid * 86_400, "size": 1000 * uid,
        "seen": seen, "flagged": uid == 4, "answered": uid == 2, "draft": false,
    })
}

fn main() {
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = &request["id"];
        let params = &request["params"];
        let result = match request["method"].as_str().unwrap_or("") {
            "start" => {
                for account in params["accounts"].as_array().into_iter().flatten() {
                    let address = account["address"].as_str().unwrap_or("");
                    send(&json!({"event": "account", "account": address, "state": "connecting"}));
                    if address == "broken@example.org" {
                        send(
                            &json!({"event": "account", "account": address, "state": "error",
                            "message": "The mail server does not let broken@example.org in."}),
                        );
                    } else if account["password"] != "secret" {
                        send(
                            &json!({"event": "account", "account": address, "state": "error",
                            "message": "The password is not the one of the tests."}),
                        );
                    } else {
                        send(&json!({"event": "account", "account": address, "state": "ready"}));
                        mailboxes(address);
                    }
                }
                Ok(Value::Null)
            }
            "mailboxes" => {
                mailboxes(params["account"].as_str().unwrap_or(""));
                Ok(Value::Null)
            }
            "messages" if params["mailbox"] == "INBOX" => {
                let count = params["count"].as_u64().unwrap_or(50);
                let before = params["before"].as_u64().unwrap_or(6);
                let uids: Vec<u64> = (1..before).rev().take(count as usize).collect();
                Ok(json!({
                    "messages": uids.iter().map(|uid| summary(*uid)).collect::<Vec<_>>(),
                    "total": 5,
                    "more": uids.last().is_some_and(|uid| *uid > 1),
                }))
            }
            "messages" => Ok(json!({"messages": [], "total": 0, "more": false})),
            "message" => match params["uid"].as_u64() {
                Some(uid @ 1..=5) => {
                    let mut message = summary(uid);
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
                _ => Err("The message is not in the mailbox any more."),
            },
            other => {
                send(
                    &json!({"id": id, "error": format!("The mail program has no method “{other}”.")}),
                );
                continue;
            }
        };
        send(&match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(error) => json!({"id": id, "error": error}),
        });
    }
}
