//! The clipboard and the primary selection of the editor, held through the
//! data devices of the compositor.
//!
//! What the editor kills or selects is offered as a source that serves it
//! until another program takes the selection over. What other programs
//! copy or select is read as soon as the compositor says so and said to
//! the server, which is how the editor has it for yanking. A selection of
//! the editor's own, from this window or another one of the same server,
//! carries a type that says so and is not read back.

use std::io::{Read, Write};

use amacs_gui::mime::{SECRET_HINT, TEXT_TYPES, text_type};
use amacs_proto::{ClientMsg, SELECTION_MAX};
use smithay_client_toolkit::data_device_manager::data_offer::SelectionOffer;
use smithay_client_toolkit::data_device_manager::data_source::{
    CopyPasteSource, DataSourceHandler,
};
use smithay_client_toolkit::data_device_manager::{ReadPipe, WritePipe};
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

use super::App;

/// Which of the system's two selections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Clipboard,
    Primary,
}

/// What the window holds of the selections, and what it is reading of them.
pub struct Selections {
    /// The type that marks a selection as the editor's own.
    own_type: String,
    /// What the editor made the clipboard, for as long as it is: the
    /// source, and the text that it serves.
    clipboard: Option<(CopyPasteSource, String)>,
    primary: Option<(PrimarySelectionSource, String)>,
    /// How many times each selection has changed. A reading that ends
    /// after the selection changed again is of what is no longer there.
    changes: [u64; 2],
}

impl Selections {
    pub fn new(own_type: String) -> Self {
        Self {
            own_type,
            clipboard: None,
            primary: None,
            changes: [0; 2],
        }
    }
}

/// What a thread read of a selection that another program made.
pub struct Reading {
    which: Which,
    /// The count of changes of the selection when the reading began.
    change: u64,
    text: Option<String>,
}

/// What is offered as a selection by another program, whichever selection
/// it is of.
pub(super) trait Offered {
    fn types(&self) -> Vec<String>;
    fn pipe(&self, mime: &str) -> Option<ReadPipe>;
}

impl Offered for SelectionOffer {
    fn types(&self) -> Vec<String> {
        self.with_mime_types(<[String]>::to_vec)
    }

    fn pipe(&self, mime: &str) -> Option<ReadPipe> {
        self.receive(mime.to_owned()).ok()
    }
}

impl Offered for PrimarySelectionOffer {
    fn types(&self) -> Vec<String> {
        self.with_mime_types(<[String]>::to_vec)
    }

    fn pipe(&self, mime: &str) -> Option<ReadPipe> {
        self.receive(mime.to_owned()).ok()
    }
}

/// Writes what a type asks for of a text of ours to the program that
/// pastes, on a thread of its own: that program reads when it likes.
fn serve(text: &str, mime: &str, mut pipe: WritePipe) {
    let bytes = match mime {
        SECRET_HINT => b"secret".to_vec(),
        // The type that marks it as ours says so by being there.
        mime if !TEXT_TYPES.contains(&mime) => Vec::new(),
        _ => text.as_bytes().to_vec(),
    };
    std::thread::spawn(move || {
        let _ = pipe.write_all(&bytes);
    });
}

impl App {
    /// Makes this the clipboard, or the primary selection, as the server
    /// asks; with no text, makes it hold nothing. A secret is marked by one
    /// more type that it is offered as.
    pub(super) fn set_selection(&mut self, which: Which, text: Option<String>, secret: bool) {
        let serial = self.input_serial;
        let held = &mut self.selections;
        let types = TEXT_TYPES
            .into_iter()
            .chain([held.own_type.as_str()])
            .chain(secret.then_some(SECRET_HINT));
        match which {
            Which::Clipboard => {
                let (Some(manager), Some(device)) = (&self.data_device_manager, &self.data_device)
                else {
                    return;
                };
                held.clipboard = match text {
                    Some(text) => {
                        let source = manager.create_copy_paste_source(&self.qh, types);
                        source.set_selection(device, serial);
                        Some((source, text))
                    }
                    None => {
                        device.unset_selection(serial);
                        None
                    }
                };
            }
            Which::Primary => {
                let (Some(manager), Some(device)) = (&self.primary_manager, &self.primary_device)
                else {
                    return;
                };
                held.primary = match text {
                    Some(text) => {
                        let source = manager.create_selection_source(&self.qh, types);
                        source.set_selection(device, serial);
                        Some((source, text))
                    }
                    None => {
                        device.unset_selection(serial);
                        None
                    }
                };
            }
        }
    }

    /// Takes note that a selection changed, and unless it is the editor's
    /// own, reads its text and says it to the server: `None` when it holds
    /// no text that can be taken.
    pub(super) fn read_selection(&mut self, which: Which, offer: Option<&dyn Offered>) {
        let held = &mut self.selections;
        held.changes[which as usize] += 1;
        let change = held.changes[which as usize];
        let types = offer.map(Offered::types).unwrap_or_default();
        if types.contains(&held.own_type) {
            return;
        }
        let pipe = offer.and_then(|offer| offer.pipe(text_type(&types)?));
        let sender = self.readings.clone();
        let report = move |text| {
            let _ = sender.send(Reading {
                which,
                change,
                text,
            });
        };
        let Some(pipe) = pipe else {
            report(None);
            return;
        };
        // The program writes when it likes, and the event loop does not
        // wait for it. More than a selection may be is not taken.
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = pipe.take(SELECTION_MAX as u64 + 1).read_to_end(&mut bytes);
            let text = read
                .ok()
                .filter(|_| bytes.len() <= SELECTION_MAX)
                .and_then(|_| String::from_utf8(bytes).ok())
                .filter(|text| !text.is_empty());
            report(text);
        });
    }

    /// Says to the server what was read of a selection, unless the
    /// selection has changed again since the reading began.
    pub(super) fn finish_reading(&mut self, reading: Reading) {
        let Reading {
            which,
            change,
            text,
        } = reading;
        if self.selections.changes[which as usize] == change {
            self.send_msg(ClientMsg::Selection {
                primary: which == Which::Primary,
                text,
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
        if let Some((ours, text)) = &self.selections.clipboard
            && ours.inner() == source
        {
            serve(text, &mime, pipe);
        }
    }

    fn cancelled(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, source: &WlDataSource) {
        let held = &mut self.selections.clipboard;
        if held
            .as_ref()
            .is_some_and(|(ours, _)| ours.inner() == source)
        {
            *held = None;
        }
    }

    fn dnd_dropped(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, _: &WlDataSource) {}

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
        if let Some((ours, text)) = &self.selections.primary
            && ours.inner() == source
        {
            serve(text, &mime, pipe);
        }
    }

    fn cancelled(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
    ) {
        let held = &mut self.selections.primary;
        if held
            .as_ref()
            .is_some_and(|(ours, _)| ours.inner() == source)
        {
            *held = None;
        }
    }
}
