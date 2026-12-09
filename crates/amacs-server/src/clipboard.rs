//! The system clipboard, kept for the editor by a graphical frontend.
//!
//! The server has no connection to the compositor, so that it can outlive
//! one. A graphical client says that it owns the clipboard
//! ([`amacs_proto::ClientMsg::OwnsClipboard`]); the server then asks it to
//! hold what is killed, and is told what other programs copy. What was
//! last reported is kept here, so that yanking is no round trip. With no
//! such client there is no system clipboard and kills stay on the kill ring.

use std::sync::{Arc, Mutex, MutexGuard};

use amacs_core::Clipboard;
use amacs_proto::ServerMsg;

/// What is shared between the editor, which uses [`FrameClipboard`], and the
/// server's loop, which talks to the client.
#[derive(Default)]
struct State {
    clipboard: Option<String>,
    primary: Option<String>,
    /// How many clients own the clipboard.
    owners: usize,
    /// What the client is to be sent.
    outbox: Vec<ServerMsg>,
}

/// The server's end of the clipboard.
#[derive(Clone, Default)]
pub struct ClipboardLink(Arc<Mutex<State>>);

impl ClipboardLink {
    fn state(&self) -> MutexGuard<'_, State> {
        // A panic elsewhere must not take the clipboard with it.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The clipboard that the editor uses.
    pub fn clipboard(&self) -> FrameClipboard {
        FrameClipboard(self.clone())
    }

    pub fn owner_connected(&self) {
        self.state().owners += 1;
    }

    pub fn owner_gone(&self) {
        let mut state = self.state();
        state.owners = state.owners.saturating_sub(1);
        if state.owners == 0 {
            // Nothing holds it any more, and what was cached is not
            // what a later owner would find.
            state.clipboard = None;
            state.primary = None;
            state.outbox.clear();
        }
    }

    /// Another program changed the clipboard or the primary selection.
    pub fn reported(&self, primary: bool, text: Option<String>) {
        let mut state = self.state();
        if primary {
            state.primary = text;
        } else {
            state.clipboard = text;
        }
    }

    /// What the editor has asked the client to do since last time.
    pub fn take_outbox(&self) -> Vec<ServerMsg> {
        std::mem::take(&mut self.state().outbox)
    }
}

pub struct FrameClipboard(ClipboardLink);

impl FrameClipboard {
    fn put(&self, primary: bool, text: Option<&str>, secret: bool) {
        let mut state = self.0.state();
        if state.owners == 0 {
            return;
        }
        let cached = text.map(str::to_owned);
        if primary {
            state.primary.clone_from(&cached);
        } else {
            state.clipboard.clone_from(&cached);
        }
        state.outbox.push(ServerMsg::SetSelection {
            primary,
            text: cached,
            secret,
        });
    }
}

impl Clipboard for FrameClipboard {
    fn set(&mut self, text: &str) {
        self.put(false, Some(text), false);
    }

    fn get(&mut self) -> Option<String> {
        self.0.state().clipboard.clone()
    }

    fn set_secret(&mut self, text: &str) {
        self.put(false, Some(text), true);
    }

    fn clear(&mut self) {
        self.put(false, None, false);
    }

    fn available(&self) -> bool {
        self.0.state().owners > 0
    }

    fn set_primary(&mut self, text: &str) {
        self.put(true, Some(text), false);
    }

    fn get_primary(&mut self) -> Option<String> {
        self.0.state().primary.clone()
    }
}
