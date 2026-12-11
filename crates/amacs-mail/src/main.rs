//! The program through which amacs reads mail.
//!
//! The editor starts this program and talks to it in lines of JSON on
//! standard input and output (see `protocol`). This program speaks IMAP to
//! the servers of the accounts that the editor names (`session`, over
//! `connect`), reads the messages (`parse`), finds them (`search`) and
//! keeps those that it fetched (`cache`). It knows of no server and no
//! account by itself, and keeps nothing else between runs. It stops when
//! standard input ends.
//!
//! A request names a method; [`dispatch`] has an arm for each. Requests
//! run beside each other, so that a slow server does not hold up another
//! account; those of one account take their turns on its one connection.
//! All of it is one thread: the waiting is for servers, not for work.

mod cache;
mod compose;
mod connect;
mod names;
mod parse;
mod protocol;
mod search;
mod session;
mod smtp;
#[cfg(test)]
mod testserver;

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::sync::Mutex;

use cache::Cache;
use protocol::{
    AccountOnly, AttachmentParams, FlagParams, MessageParams, MessagesParams, MoveParams,
    OutgoingParams, Output, Request, SearchParams, StartParams, State, log,
};
use session::Account;

/// How long the program goes on after the editor is gone, to end what is
/// under way and to say goodbye to the servers.
const GOODBYE: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a message that was fetched is kept: ninety days.
const KEPT_FOR: std::time::Duration = std::time::Duration::from_secs(90 * 24 * 3600);

/// What all requests share.
struct App {
    out: Output,
    /// Where fetched messages are kept, if there is such a place.
    cache: Option<Cache>,
    /// The accounts that "start" named, by their addresses.
    accounts: Mutex<HashMap<String, Arc<Account>>>,
}

impl App {
    async fn account(&self, address: &str) -> Result<Arc<Account>, String> {
        self.accounts
            .lock()
            .await
            .get(address)
            .cloned()
            .ok_or_else(|| format!("There is no mail account {address}."))
    }

    /// Takes the accounts, and connects each beside the others: the editor
    /// is told how each one goes, and its mailboxes when it is ready.
    async fn start(self: &Arc<Self>, params: StartParams) -> Result<Value, String> {
        let mut accounts = self.accounts.lock().await;
        // The accounts from before are closed beside the new ones: a
        // server that is slow to say goodbye holds nothing up.
        for (_, old) in accounts.drain() {
            tokio::task::spawn_local(async move { old.close().await });
        }
        for params in params.accounts {
            let address = params.address.clone();
            let account = match Account::new(params, self.cache.clone()) {
                Ok(account) => Arc::new(account),
                Err(problem) => {
                    self.out.account(&address, State::Error, Some(&problem));
                    continue;
                }
            };
            accounts.insert(address.clone(), account.clone());
            let app = self.clone();
            tokio::task::spawn_local(async move {
                app.out.account(&address, State::Connecting, None);
                let listed = match account.ready().await {
                    Ok(()) => account.mailboxes().await,
                    Err(problem) => Err(problem),
                };
                match listed {
                    // Closed while it connected: nothing more is said of it.
                    Ok(_) if account.is_closed() => {}
                    Ok(mailboxes) => {
                        app.out.account(&address, State::Ready, None);
                        app.out.mailboxes(&address, &mailboxes);
                        // From here on, for as long as the account is one
                        // of the program's.
                        let watch = account.watch(app.out.clone());
                        tokio::select! {
                            () = watch => {}
                            () = account.ended() => {}
                        }
                    }
                    Err(problem) => app.out.account(&address, State::Error, Some(&problem)),
                }
            });
        }
        Ok(Value::Null)
    }
}

/// Runs one request and gives its result.
async fn dispatch(app: &Arc<App>, request: &Request) -> Result<Value, String> {
    let value = |value: Result<Value, serde_json::Error>| {
        value.map_err(|error| format!("The answer cannot be written: {error}."))
    };
    match request.method.as_str() {
        "start" => app.start(request.params()?).await,
        "mailboxes" => {
            let params: AccountOnly = request.params()?;
            let mailboxes = app.account(&params.account).await?.mailboxes().await?;
            app.out.mailboxes(&params.account, &mailboxes);
            Ok(Value::Null)
        }
        "messages" => {
            let params: MessagesParams = request.params()?;
            let listing = app
                .account(&params.account)
                .await?
                .messages(&params.mailbox, params.count, params.before)
                .await?;
            Ok(json!({
                "messages": listing.messages,
                "total": listing.total,
                "more": listing.more,
            }))
        }
        "flag" => {
            let params: FlagParams = request.params()?;
            let account = app.account(&params.account).await?;
            account
                .flag(
                    &params.mailbox,
                    &params.uids,
                    params.seen,
                    params.flagged,
                    params.answered,
                )
                .await?;
            // How many are not read has changed.
            if params.seen.is_some() {
                app.out
                    .mailboxes(&params.account, &account.mailboxes().await?);
            }
            Ok(Value::Null)
        }
        "move" => {
            let params: MoveParams = request.params()?;
            let account = app.account(&params.account).await?;
            account
                .move_to(&params.mailbox, &params.uids, &params.to)
                .await?;
            app.out
                .mailboxes(&params.account, &account.mailboxes().await?);
            Ok(Value::Null)
        }
        "send" => {
            let params: OutgoingParams = request.params()?;
            let account = app.account(&params.account).await?;
            let (message_id, note) = account.send(&params).await?;
            if let Ok(mailboxes) = account.mailboxes().await {
                app.out.mailboxes(&params.account, &mailboxes);
            }
            Ok(json!({"message_id": message_id, "note": note}))
        }
        "draft" => {
            let params: OutgoingParams = request.params()?;
            let account = app.account(&params.account).await?;
            account.draft(&params).await?;
            if let Ok(mailboxes) = account.mailboxes().await {
                app.out.mailboxes(&params.account, &mailboxes);
            }
            Ok(Value::Null)
        }
        "message" => {
            let params: MessageParams = request.params()?;
            let message = app
                .account(&params.account)
                .await?
                .message(&params.mailbox, params.uid)
                .await?;
            value(serde_json::to_value(message))
        }
        "search" => {
            let params: SearchParams = request.params()?;
            let listing = app
                .account(&params.account)
                .await?
                .search(&params.mailbox, &params.query, params.count, params.before)
                .await?;
            Ok(json!({
                "messages": listing.messages,
                "total": listing.total,
                "more": listing.more,
            }))
        }
        "attachment" => {
            let params: AttachmentParams = request.params()?;
            let file = app
                .account(&params.account)
                .await?
                .attachment(
                    &params.mailbox,
                    params.uid,
                    params.index,
                    params.to.as_deref(),
                    params.replace,
                )
                .await?;
            Ok(json!({"file": file}))
        }
        other => Err(format!("The mail program has no method “{other}”.")),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let cache = match cache::root_of_environment() {
        Ok(root) => Some(Cache::new(root)),
        Err(problem) => {
            log(format!(
                "amacs-mail: {problem} Messages are fetched each time."
            ));
            None
        }
    };
    if let Some(cache) = &cache {
        cache.forget_old(KEPT_FOR);
    }
    let app = Arc::new(App {
        out: Output::stdout(),
        cache,
        accounts: Mutex::default(),
    });
    // Tasks of this one thread, which need not be able to move to another.
    let tasks = tokio::task::LocalSet::new();
    tasks
        .run_until(async {
            let mut lines = BufReader::new(tokio::io::stdin()).lines();
            loop {
                let line = match lines.next_line().await {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(error) => {
                        log(format!("amacs-mail: the input cannot be read: {error}"));
                        break;
                    }
                };
                if line.trim().is_empty() {
                    continue;
                }
                let request = match Request::parse(&line) {
                    Ok(request) => request,
                    Err(problem) => {
                        log(format!("amacs-mail: a line is no request: {problem}"));
                        continue;
                    }
                };
                let app = app.clone();
                tokio::task::spawn_local(async move {
                    let outcome = dispatch(&app, &request).await;
                    app.out.answer(&request.id, &outcome);
                });
            }
            // The editor is gone: the servers are told so, while what is
            // under way goes on, for a short time.
            let goodbye = async {
                let accounts: Vec<_> = app.accounts.lock().await.drain().collect();
                for (_, account) in accounts {
                    account.close().await;
                }
            };
            let _ = tokio::time::timeout(GOODBYE, goodbye).await;
        })
        .await;
    // Not by the end of `main`: that waits for what is still under way,
    // and for the thread that reads the input.
    std::process::exit(0);
}
