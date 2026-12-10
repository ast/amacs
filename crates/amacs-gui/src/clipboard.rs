//! The clipboard and the primary selection of the editor, held through the
//! compositor's data control where it has one ([`crate::data_control`]),
//! and else through its data devices, which serve only the window that has
//! the keyboard.
//!
//! What the editor kills or selects is offered as a source that serves it
//! until another program takes the selection over. What other programs
//! copy or select is read as soon as the compositor says so and said to
//! the server, which is how the editor has it for yanking. Both go
//! through pipes that the event loop reads and writes
//! ([`amacs_gui::transfer`]).
//!
//! A selection that an amacs made carries one more type, by which a token
//! is read that says which request of which server made it. The newest of
//! the editor's own, from this window or another one of the same server,
//! is not read back as a copy of another program. Any other is: the kill
//! of another server, and an older kill of this one that a program with a
//! history of the clipboard has put back.

use std::os::fd::OwnedFd;
use std::sync::Arc;

use amacs_gui::mime::{OWN_TYPE, SECRET_HINT, TEXT_TYPES, TOKEN_MAX, Token, text_type};
use amacs_gui::transfer::{Bytes, Id};
use amacs_proto::{ClientMsg, SELECTION_MAX};
use smithay_client_toolkit::data_device_manager::WritePipe;
use smithay_client_toolkit::data_device_manager::data_offer::SelectionOffer;
use smithay_client_toolkit::data_device_manager::data_source::{
    CopyPasteSource, DataSourceHandler,
};
use smithay_client_toolkit::primary_selection::device::PrimarySelectionDeviceHandler;
use smithay_client_toolkit::primary_selection::offer::PrimarySelectionOffer;
use smithay_client_toolkit::primary_selection::selection::{
    PrimarySelectionSource, PrimarySelectionSourceHandler,
};
use smithay_client_toolkit::reexports::client::protocol::wl_data_device_manager::DndAction;
use smithay_client_toolkit::reexports::client::protocol::wl_data_source::WlDataSource;
use smithay_client_toolkit::reexports::client::{Connection as WaylandConnection, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
    zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
};

use smithay_client_toolkit::reexports::protocols::ext::data_control::v1::client::ext_data_control_source_v1::ExtDataControlSourceV1;

use super::App;
use crate::data_control::{ControlSource, DataControl};

/// Which of the system's two selections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Clipboard,
    Primary,
}

/// What the window holds of the selections, and what it is reading of them.
pub struct Selections {
    /// The number of the server, which the tokens of its selections have.
    server: u64,
    /// What the editor made the clipboard and the primary selection, for
    /// as long as they are that: the source, and what it serves.
    held: [Option<(Source, Kept)>; 2],
    /// The reading of each selection that is under way. There is one at
    /// most: a selection that changes again is read anew, and what was
    /// being read of it is given up.
    reading: [Option<Id>; 2],
    /// How many times each selection has changed, by another program or
    /// by a request of the server. A reading that ends after the selection
    /// changed again is of what is no longer there.
    changes: [u64; 2],
    /// The number of the last request of the server that was done for
    /// each selection, by this window or, as its token said, by another:
    /// the server is told it with what is read after.
    done: [u64; 2],
    /// The number of the newest request of the server for each selection
    /// that this window knows of. A selection of the server's with an
    /// older one is not what the editor has now.
    newest: [u64; 2],
}

/// What a selection of ours serves: the text, which programs that paste
/// share, and the token that says whose it is.
pub struct Kept {
    text: Arc<str>,
    token: Token,
}

impl Selections {
    pub fn new(server: u64) -> Self {
        Self {
            server,
            newest: [0; 2],
            held: [None, None],
            reading: [None; 2],
            changes: [0; 2],
            done: [0; 2],
        }
    }

    /// The text that a source of the data control serves, if it is one of
    /// ours that still holds a selection.
    pub fn kept_by_control(&self, source: &ExtDataControlSourceV1) -> Option<&Kept> {
        self.held
            .iter()
            .flatten()
            .find_map(|(held, kept)| match held {
                Source::Control(ours) if ours.is(source) => Some(kept),
                _ => None,
            })
    }

    /// Takes note that the server asked for a selection with this number.
    fn made(&mut self, which: Which, number: u64) {
        let newest = &mut self.newest[which as usize];
        *newest = number.max(*newest);
    }

    /// Whether a token is that of the newest selection that the server of
    /// this window asked for, which is then done.
    fn is_our_newest(&mut self, which: Which, token: Option<Token>) -> bool {
        let Some(token) = token.filter(|token| token.server == self.server) else {
            return false;
        };
        // One with a number that this window has not been told of yet is
        // newer than all that it has.
        if token.number < self.newest[which as usize] {
            return false;
        }
        self.newest[which as usize] = token.number;
        self.done[which as usize] = token.number.max(self.done[which as usize]);
        true
    }

    /// Lets go of a source of the data control that holds no selection any
    /// more.
    pub fn forget_control(&mut self, source: &ExtDataControlSourceV1) {
        for held in &mut self.held {
            if matches!(held, Some((Source::Control(ours), _)) if ours.is(source)) {
                *held = None;
            }
        }
    }
}

/// What a selection of ours is offered through. Each lets go of what it
/// offers when it is dropped.
enum Source {
    Control(ControlSource),
    Clipboard(CopyPasteSource),
    Primary(PrimarySelectionSource),
}

/// What was read of a selection that another program made.
struct Reading {
    which: Which,
    /// The count of changes of the selection when the reading began.
    change: u64,
    text: Option<String>,
}

/// What is offered as a selection by another program, whichever selection
/// it is of.
pub(super) trait Offered {
    /// The types that it is offered as.
    fn types(&self) -> Vec<String>;
    /// Asks for it as one of them, and gives where it can be read from.
    fn pipe(&self, mime: &str) -> Option<OwnedFd>;
    /// The same offer, to ask it for more later.
    fn kept(&self) -> Box<dyn Offered>;
}

impl Offered for SelectionOffer {
    fn types(&self) -> Vec<String> {
        self.with_mime_types(<[String]>::to_vec)
    }

    fn pipe(&self, mime: &str) -> Option<OwnedFd> {
        Some(self.receive(mime.to_owned()).ok()?.into())
    }

    fn kept(&self) -> Box<dyn Offered> {
        Box::new(self.clone())
    }
}

impl Offered for PrimarySelectionOffer {
    fn types(&self) -> Vec<String> {
        self.with_mime_types(<[String]>::to_vec)
    }

    fn pipe(&self, mime: &str) -> Option<OwnedFd> {
        Some(self.receive(mime.to_owned()).ok()?.into())
    }

    fn kept(&self) -> Box<dyn Offered> {
        Box::new(self.clone())
    }
}

/// What a type asks for of a selection of ours, to be written to the
/// program that pastes.
pub(super) fn served(kept: &Kept, mime: &str) -> Bytes {
    match mime {
        SECRET_HINT => Bytes::Owned(b"secret".to_vec()),
        OWN_TYPE => Bytes::Owned(kept.token.text().into_bytes()),
        mime if !TEXT_TYPES.contains(&mime) => Bytes::Owned(Vec::new()),
        _ => Bytes::Text(kept.text.clone()),
    }
}

impl App {
    /// Makes this the clipboard, or the primary selection, as the server
    /// asks; with no text, makes it hold nothing. A secret is marked by one
    /// more type that it is offered as. `number` is the server's for the
    /// request.
    pub(super) fn set_selection(
        &mut self,
        which: Which,
        text: Option<String>,
        secret: bool,
        number: u64,
    ) {
        // What is being read of the selection as it was is not what the
        // selection is from now on.
        self.selections.changes[which as usize] += 1;
        self.stop_reading(which);
        self.selections.done[which as usize] = number;
        self.selection_made(which, number);
        // To hold nothing is to let go of what is held: the selection is
        // then nobody's, if it was ours. What another program has made
        // the selection meanwhile is not ours to take away.
        if text.is_none() {
            self.selections.held[which as usize] = None;
            return;
        }
        let types = text.is_some().then(|| {
            TEXT_TYPES
                .into_iter()
                .chain([OWN_TYPE])
                .chain(secret.then_some(SECRET_HINT))
        });
        let source = match &self.data_control {
            Some(control) if control.is_ready() => {
                control.set(which, types, &self.qh).map(Source::Control)
            }
            _ => self.set_through_device(which, types),
        };
        let token = Token {
            server: self.selections.server,
            number,
        };
        self.selections.held[which as usize] = source.zip(text.map(|text| Kept {
            text: text.into(),
            token,
        }));
    }

    /// Takes note that the server asked for a selection with this number,
    /// of this window or of another.
    pub(super) fn selection_made(&mut self, which: Which, number: u64) {
        self.selections.made(which, number);
    }

    /// The same through the data devices, which take it only on the
    /// strength of input that the window was given: the serial of the last.
    fn set_through_device<'a>(
        &self,
        which: Which,
        types: Option<impl Iterator<Item = &'a str>>,
    ) -> Option<Source> {
        let serial = self.input_serial;
        match which {
            Which::Clipboard => {
                let manager = self.data_device_manager.as_ref()?;
                let device = self.data_device.as_ref()?;
                let Some(types) = types else {
                    device.unset_selection(serial);
                    return None;
                };
                let source = manager.create_copy_paste_source(&self.qh, types);
                source.set_selection(device, serial);
                Some(Source::Clipboard(source))
            }
            Which::Primary => {
                let manager = self.primary_manager.as_ref()?;
                let device = self.primary_device.as_ref()?;
                let Some(types) = types else {
                    device.unset_selection(serial);
                    return None;
                };
                let source = manager.create_selection_source(&self.qh, types);
                source.set_selection(device, serial);
                Some(Source::Primary(source))
            }
        }
    }

    /// Whether the data control says what the selections are, so that what
    /// the data devices say of them, to the window with the keyboard, is
    /// said twice and not heeded.
    pub(super) fn control_watches(&self) -> bool {
        self.data_control
            .as_ref()
            .is_some_and(DataControl::is_ready)
    }

    /// Takes note that a selection changed, and unless it is the editor's
    /// own newest, reads its text and says it to the server: `None` when
    /// it holds no text that can be taken.
    pub(super) fn read_selection(&mut self, which: Which, offer: Option<&dyn Offered>) {
        self.stop_reading(which);
        let held = &mut self.selections;
        held.changes[which as usize] += 1;
        let change = held.changes[which as usize];
        let types = offer.map(Offered::types).unwrap_or_default();
        // One that an amacs made says by its token whose it is. The text
        // is asked for after that, if it is wanted: the offer is kept
        // until then, and is not asked if the selection changes first.
        let marked = types.iter().any(|offered| offered == OWN_TYPE);
        if let Some(offer) = offer.filter(|_| marked)
            && let Some(pipe) = offer.pipe(OWN_TYPE)
        {
            let offer = offer.kept();
            let done = Box::new(move |app: &mut App, bytes: Option<Vec<u8>>| {
                app.selections.reading[which as usize] = None;
                let token = bytes.as_deref().and_then(Token::parse);
                if !app.selections.is_our_newest(which, token) {
                    app.read_text(which, change, Some(&*offer));
                }
            });
            match self.transfers.read(pipe, TOKEN_MAX, done) {
                Ok(id) => self.selections.reading[which as usize] = Some(id),
                Err(done) => done(self, None),
            }
            return;
        }
        self.read_text(which, change, offer);
    }

    /// Reads the text of a selection that another program made, the
    /// `change`th of that selection, and says it to the server.
    fn read_text(&mut self, which: Which, change: u64, offer: Option<&dyn Offered>) {
        let types = offer.map(Offered::types).unwrap_or_default();
        let pipe = offer.and_then(|offer| offer.pipe(text_type(&types)?));
        // The program writes when it likes, and the event loop does not
        // wait for it. More than a selection may be is not taken, nor
        // what is not text.
        let done = Box::new(move |app: &mut App, bytes: Option<Vec<u8>>| {
            app.selections.reading[which as usize] = None;
            let text = bytes
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .filter(|text| !text.is_empty());
            app.finish_reading(Reading {
                which,
                change,
                text,
            });
        });
        let Some(pipe) = pipe else {
            done(self, None);
            return;
        };
        match self.transfers.read(pipe, SELECTION_MAX, done) {
            Ok(id) => self.selections.reading[which as usize] = Some(id),
            Err(done) => done(self, None),
        }
    }

    /// Lets go of the selections that the window holds and of what it is
    /// reading of them: the seat that they were of is gone.
    pub(super) fn leave_selections(&mut self) {
        for which in [Which::Clipboard, Which::Primary] {
            self.stop_reading(which);
            self.selections.held[which as usize] = None;
        }
    }

    /// Gives up what is being read of a selection.
    fn stop_reading(&mut self, which: Which) {
        if let Some(reading) = self.selections.reading[which as usize].take() {
            self.transfers.cancel(reading);
        }
    }

    /// Says to the server what was read of a selection, unless the
    /// selection has changed again since the reading began.
    fn finish_reading(&mut self, reading: Reading) {
        let Reading {
            which,
            change,
            text,
        } = reading;
        if self.selections.changes[which as usize] == change {
            self.send_msg(ClientMsg::Selection {
                primary: which == Which::Primary,
                text,
                after: self.selections.done[which as usize],
            });
        }
    }
}

impl DataSourceHandler for App {
    fn accept_mime(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }

    fn send_request(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        pipe: WritePipe,
    ) {
        // A source of the data device is that of the clipboard or that
        // of a drag out of the window.
        let bytes = if let Some(bytes) = self.dragged(source, &mime) {
            Bytes::Owned(bytes)
        } else if let Some((Source::Clipboard(ours), kept)) =
            &self.selections.held[Which::Clipboard as usize]
            && ours.inner() == source
        {
            served(kept, &mime)
        } else {
            return;
        };
        self.transfers.write(pipe.into(), bytes);
    }

    fn cancelled(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, source: &WlDataSource) {
        self.drag_ended(source);
        let held = &mut self.selections.held[Which::Clipboard as usize];
        if matches!(held, Some((Source::Clipboard(ours), _)) if ours.inner() == source) {
            *held = None;
        }
    }

    fn dnd_dropped(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
    ) {
        self.drag_ended(source);
    }

    fn action(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: DndAction,
    ) {
    }
}

impl PrimarySelectionDeviceHandler for App {
    fn selection(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionDeviceV1,
    ) {
        if self.control_watches() {
            return;
        }
        let offer = self
            .primary_device
            .as_ref()
            .and_then(|device| device.data().selection_offer());
        self.read_selection(Which::Primary, offer.as_ref().map(|offer| offer as _));
    }
}

impl PrimarySelectionSourceHandler for App {
    fn send_request(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
        mime: String,
        pipe: WritePipe,
    ) {
        if let Some((Source::Primary(ours), kept)) = &self.selections.held[Which::Primary as usize]
            && ours.inner() == source
        {
            let bytes = served(kept, &mime);
            self.transfers.write(pipe.into(), bytes);
        }
    }

    fn cancelled(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
    ) {
        let held = &mut self.selections.held[Which::Primary as usize];
        if matches!(held, Some((Source::Primary(ours), _)) if ours.inner() == source) {
            *held = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_selection_of_this_server_is_the_editor_s_own() {
        let mut selections = Selections::new(7);
        let token = |server, number| Some(Token { server, number });
        let clipboard = Which::Clipboard;
        // No token, as of a program that kept the type and not its data,
        // and the token of another server.
        assert!(!selections.is_our_newest(clipboard, None));
        assert!(!selections.is_our_newest(clipboard, token(8, 1)));
        assert_eq!(selections.done, [0, 0]);

        // Another window did the third request, of which this one was
        // told: it is ours, and what is read from now on is after it.
        selections.made(clipboard, 3);
        assert!(selections.is_our_newest(clipboard, token(7, 3)));
        assert_eq!(selections.done, [3, 0]);
        // A program that keeps the clipboard offers the same again.
        assert!(selections.is_our_newest(clipboard, token(7, 3)));

        // An older kill, put back from a history, is new to the editor.
        assert!(!selections.is_our_newest(clipboard, token(7, 2)));
        assert_eq!(selections.done, [3, 0]);

        // One that this window sees before it is told of it.
        assert!(selections.is_our_newest(clipboard, token(7, 5)));
        assert_eq!((selections.done, selections.newest), ([5, 0], [5, 0]));
        selections.made(clipboard, 4);
        assert_eq!(selections.newest, [5, 0]);

        // Each selection is counted by itself.
        selections.made(Which::Primary, 6);
        assert!(!selections.is_our_newest(Which::Primary, token(7, 5)));
        assert!(selections.is_our_newest(Which::Primary, token(7, 6)));
        assert_eq!(selections.done, [5, 6]);
    }
}
