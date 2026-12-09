//! The system's selections, kept for the editor by a graphical frontend.
//!
//! The server has no connection to the compositor, so that it can outlive
//! one. A graphical client says that it keeps the clipboard
//! ([`amacs_proto::ClientMsg::OwnsClipboard`]). The server then asks it to
//! hold what the editor kills and selects, and tells the editor what the
//! client says other programs copied. With no such client there is no
//! system clipboard, and kills stay on the kill ring.

use std::cell::RefCell;
use std::rc::Rc;

use amacs_core::Clipboard;
use amacs_proto::ServerMsg;

/// What the editor asked for since the server last looked, and whether
/// anybody is there to be asked.
#[derive(Default)]
struct State {
    /// Whether a client keeps the clipboard.
    kept: bool,
    /// The newest request for the clipboard and for the primary selection:
    /// an older one that was not sent yet is of no use to anyone.
    pending: [Option<ServerMsg>; 2],
    /// How many requests were made, which numbers them.
    made: u64,
    /// The number of the newest request for each of the two. What a client
    /// says another program copied before it did that request is older
    /// than what the editor put there, and is not new.
    newest: [u64; 2],
}

/// The server's end of the editor's clipboard. The editor's end is the
/// [`WindowClipboard`]; both are used by the one thread that has the
/// editor.
#[derive(Clone, Default)]
pub struct ClipboardLink(Rc<RefCell<State>>);

impl ClipboardLink {
    /// The clipboard that the editor is given.
    pub fn clipboard(&self) -> WindowClipboard {
        WindowClipboard(self.clone())
    }

    /// Says whether a client keeps the clipboard now. When none does any
    /// more, what was asked and not yet sent is dropped.
    pub fn set_kept(&self, kept: bool) {
        let mut state = self.0.borrow_mut();
        state.kept = kept;
        if !kept {
            state.pending = [None, None];
        }
    }

    /// Whether what a client says of a selection is news: whether the
    /// client had done the editor's newest request for that selection when
    /// the other program copied.
    pub fn is_news(&self, primary: bool, after: u64) -> bool {
        after >= self.0.borrow().newest[usize::from(primary)]
    }

    /// What the editor has asked a client to do since the last call: for
    /// the clipboard, then for the primary selection.
    pub fn take_requests(&self) -> impl Iterator<Item = ServerMsg> {
        let mut state = self.0.borrow_mut();
        std::mem::take(&mut state.pending).into_iter().flatten()
    }
}

/// The editor's clipboard: a client's window, asked through the server.
pub struct WindowClipboard(ClipboardLink);

impl WindowClipboard {
    fn ask(&self, primary: bool, text: Option<&str>, secret: bool) {
        let mut state = self.0.0.borrow_mut();
        if !state.kept {
            return;
        }
        state.made += 1;
        let number = state.made;
        state.newest[usize::from(primary)] = number;
        state.pending[usize::from(primary)] = Some(ServerMsg::SetSelection {
            primary,
            text: text.map(str::to_owned),
            secret,
            number,
        });
    }
}

impl Clipboard for WindowClipboard {
    fn available(&self) -> bool {
        self.0.0.borrow().kept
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

    fn set(text: &str, number: u64) -> ServerMsg {
        ServerMsg::SetSelection {
            primary: false,
            text: Some(text.to_owned()),
            secret: false,
            number,
        }
    }

    #[test]
    fn only_the_newest_request_is_kept_and_none_without_a_keeper() {
        let link = ClipboardLink::default();
        let mut clipboard = link.clipboard();
        assert!(!clipboard.available());
        clipboard.set("nobody hears this");
        assert_eq!(link.take_requests().count(), 0);

        link.set_kept(true);
        assert!(clipboard.available());
        clipboard.set("one");
        clipboard.set_primary("selected");
        clipboard.set("two");
        let requests: Vec<ServerMsg> = link.take_requests().collect();
        assert_eq!(
            requests,
            [
                set("two", 3),
                ServerMsg::SetSelection {
                    primary: true,
                    text: Some("selected".to_owned()),
                    secret: false,
                    number: 2,
                }
            ]
        );
        assert_eq!(link.take_requests().count(), 0);

        // The keeper goes before it was told: the request goes with it.
        clipboard.set("three");
        link.set_kept(false);
        assert_eq!(link.take_requests().count(), 0);
        assert!(!clipboard.available());
    }

    #[test]
    fn what_was_copied_before_the_editor_s_newest_request_is_not_news() {
        let link = ClipboardLink::default();
        let mut clipboard = link.clipboard();
        link.set_kept(true);
        assert!(link.is_news(false, 0), "nothing was asked yet");
        clipboard.set("one");
        clipboard.set_primary("selected");
        // A client that has not done the request yet says what it saw
        // before: that is older than what the editor asked for.
        assert!(!link.is_news(false, 0));
        assert!(link.is_news(false, 1));
        // Each selection is counted by itself.
        assert!(!link.is_news(true, 1));
        assert!(link.is_news(true, 2));
    }
}
