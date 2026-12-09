//! The system's selections, kept for the editor by a graphical frontend.
//!
//! The server has no connection to the compositor, so that it can outlive
//! one. A graphical client says that it keeps the clipboard
//! ([`amacs_proto::ClientMsg::OwnsClipboard`]). The server then asks it to
//! hold what the editor kills and selects, and tells the editor what the
//! client says other programs copied. With no such client there is no
//! system clipboard, and kills stay on the kill ring.

use std::sync::{Arc, Mutex, MutexGuard};

use amacs_core::Clipboard;
use amacs_proto::ServerMsg;

/// What the editor asked for since the server last looked, and whether
/// anybody is there to be asked.
#[derive(Default)]
struct State {
    /// How many clients keep the clipboard.
    owners: usize,
    /// The newest request for the clipboard and for the primary selection:
    /// an older one that was not sent yet is of no use to anyone.
    clipboard: Option<ServerMsg>,
    primary: Option<ServerMsg>,
}

/// The server's end of the editor's clipboard.
#[derive(Clone, Default)]
pub struct ClipboardLink(Arc<Mutex<State>>);

impl ClipboardLink {
    fn state(&self) -> MutexGuard<'_, State> {
        // A panic elsewhere must not take the clipboard with it.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The clipboard that the editor is given.
    pub fn clipboard(&self) -> WindowClipboard {
        WindowClipboard(self.clone())
    }

    pub fn owner_connected(&self) {
        self.state().owners += 1;
    }

    pub fn owner_gone(&self) {
        let mut state = self.state();
        state.owners = state.owners.saturating_sub(1);
        if state.owners == 0 {
            state.clipboard = None;
            state.primary = None;
        }
    }

    /// What the editor has asked a client to do since the last call: for
    /// the clipboard, then for the primary selection.
    pub fn take_requests(&self) -> impl Iterator<Item = ServerMsg> {
        let mut state = self.state();
        [state.clipboard.take(), state.primary.take()]
            .into_iter()
            .flatten()
    }
}

/// The editor's clipboard: a client's window, asked through the server.
pub struct WindowClipboard(ClipboardLink);

impl WindowClipboard {
    fn ask(&self, primary: bool, text: Option<&str>, secret: bool) {
        let mut state = self.0.state();
        if state.owners == 0 {
            return;
        }
        let request = Some(ServerMsg::SetSelection {
            primary,
            text: text.map(str::to_owned),
            secret,
        });
        if primary {
            state.primary = request;
        } else {
            state.clipboard = request;
        }
    }
}

impl Clipboard for WindowClipboard {
    fn available(&self) -> bool {
        self.0.state().owners > 0
    }

    fn set(&mut self, text: &str) {
        self.ask(false, Some(text), false);
    }

    fn set_secret(&mut self, text: &str) {
        self.ask(false, Some(text), true);
    }

    fn clear(&mut self) {
        self.ask(false, None, false);
    }

    fn set_primary(&mut self, text: &str) {
        self.ask(true, Some(text), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(text: &str) -> ServerMsg {
        ServerMsg::SetSelection {
            primary: false,
            text: Some(text.to_owned()),
            secret: false,
        }
    }

    #[test]
    fn only_the_newest_request_is_kept_and_none_without_an_owner() {
        let link = ClipboardLink::default();
        let mut clipboard = link.clipboard();
        assert!(!clipboard.available());
        clipboard.set("nobody hears this");
        assert_eq!(link.take_requests().count(), 0);

        link.owner_connected();
        assert!(clipboard.available());
        clipboard.set("one");
        clipboard.set_primary("selected");
        clipboard.set("two");
        let requests: Vec<ServerMsg> = link.take_requests().collect();
        assert_eq!(
            requests,
            [
                set("two"),
                ServerMsg::SetSelection {
                    primary: true,
                    text: Some("selected".to_owned()),
                    secret: false,
                }
            ]
        );
        assert_eq!(link.take_requests().count(), 0);

        // The owner goes before it was told: the request goes with it.
        clipboard.set("three");
        link.owner_gone();
        assert_eq!(link.take_requests().count(), 0);
        assert!(!clipboard.available());
    }
}
