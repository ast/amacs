//! The clipboard and the primary selection of the editor, held through the
//! data device of the compositor.
//!
//! What the editor kills is offered as a source that serves it until
//! another program takes the selection over. What other programs copy is
//! read as soon as the compositor says so and reported to the server, which
//! keeps it for yanking. A copy that is marked as a secret, as password
//! managers mark theirs, is not read.

use std::io::{Read, Write};

use smithay_client_toolkit::data_device_manager::WritePipe;
use smithay_client_toolkit::data_device_manager::data_source::DataSourceHandler;
use smithay_client_toolkit::primary_selection::device::PrimarySelectionDeviceHandler;
use smithay_client_toolkit::primary_selection::selection::PrimarySelectionSourceHandler;
use smithay_client_toolkit::reexports::client::protocol::wl_data_device_manager::DndAction;
use smithay_client_toolkit::reexports::client::protocol::wl_data_source::WlDataSource;
use smithay_client_toolkit::reexports::client::{Connection as WaylandConnection, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
    zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
};

use super::App;

/// What password managers add to a copy that is not to be kept.
const SECRET_HINT: &str = "x-kde-passwordManagerHint";
/// The types that text is offered and taken as, the one we like best first.
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];
/// More than this of a copy is not taken: it is not what a kill ring is for.
const MAX_TEXT: u64 = 4 << 20;

/// What a source of ours serves.
pub struct ServedText {
    text: String,
    /// Whether it is marked as a secret.
    secret: bool,
}

impl ServedText {
    /// Writes what the type asks for to a program that pastes, on a thread
    /// of its own: it reads when it likes.
    fn serve(&self, mime: &str, mut pipe: WritePipe) {
        let bytes = if mime == SECRET_HINT {
            b"secret".to_vec()
        } else {
            self.text.clone().into_bytes()
        };
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
}

fn offered_types(secret: bool) -> Vec<&'static str> {
    let mut types = TEXT_TYPES.to_vec();
    if secret {
        types.push(SECRET_HINT);
    }
    types
}

/// The type to read text by, if the offer has any and is not a secret.
/// `Err` is a secret, which is not read; `Ok(None)` is no text.
fn text_type(offered: &[String]) -> Result<Option<&'static str>, ()> {
    if offered.iter().any(|offer| offer == SECRET_HINT) {
        return Err(());
    }
    Ok(TEXT_TYPES
        .into_iter()
        .find(|wanted| offered.iter().any(|offer| offer == wanted)))
}

impl App {
    /// Makes this the clipboard, or the primary selection, as the server
    /// asks; with no text, makes it hold nothing.
    pub(super) fn set_selection(&mut self, primary: bool, text: Option<String>, secret: bool) {
        let serial = self.input_serial;
        if primary {
            let (Some(manager), Some(device)) = (&self.primary_manager, &self.primary_device)
            else {
                return;
            };
            match text {
                Some(text) => {
                    let source = manager.create_selection_source(&self.qh, TEXT_TYPES);
                    source.set_selection(device, serial);
                    self.primary_source = Some((source, ServedText { text, secret }));
                }
                None => {
                    device.unset_selection(serial);
                    self.primary_source = None;
                }
            }
        } else {
            let (Some(manager), Some(device)) = (&self.data_device_manager, &self.data_device)
            else {
                return;
            };
            match text {
                Some(text) => {
                    let source = manager.create_copy_paste_source(&self.qh, offered_types(secret));
                    source.set_selection(device, serial);
                    self.clipboard_source = Some((source, ServedText { text, secret }));
                }
                None => {
                    device.unset_selection(serial);
                    self.clipboard_source = None;
                }
            }
        }
    }

    /// Reads the selection that another program made and reports it.
    pub(super) fn read_selection(&mut self, primary: bool) {
        // The compositor may tell us of our own secret, which we know
        // already: the server keeps it, and nothing is to be reported.
        let own_secret = if primary {
            self.primary_source
                .as_ref()
                .is_some_and(|(_, served)| served.secret)
        } else {
            self.clipboard_source
                .as_ref()
                .is_some_and(|(_, served)| served.secret)
        };
        let offered_secret = if primary {
            self.primary_device
                .as_ref()
                .and_then(|device| device.data().selection_offer())
                .is_some_and(|offer| offer.with_mime_types(|types| text_type(types).is_err()))
        } else {
            self.data_device
                .as_ref()
                .and_then(|device| device.data().selection_offer())
                .is_some_and(|offer| offer.with_mime_types(|types| text_type(types).is_err()))
        };
        if own_secret && offered_secret {
            return;
        }
        let sender = self.selections.clone();
        let report = move |text| {
            let _ = sender.send((primary, text));
        };
        let pipe: Option<Box<dyn Read + Send>> = if primary {
            self.primary_device
                .as_ref()
                .and_then(|device| device.data().selection_offer())
                .and_then(|offer| match offer.with_mime_types(text_type) {
                    Ok(Some(mime)) => offer
                        .receive(mime.to_owned())
                        .ok()
                        .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
                    _ => None,
                })
        } else {
            self.data_device
                .as_ref()
                .and_then(|device| device.data().selection_offer())
                .and_then(|offer| match offer.with_mime_types(text_type) {
                    Ok(Some(mime)) => offer
                        .receive(mime.to_owned())
                        .ok()
                        .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
                    _ => None,
                })
        };
        let Some(pipe) = pipe else {
            report(None);
            return;
        };
        // The program writes when it likes, and not more than we take.
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = pipe.take(MAX_TEXT + 1).read_to_end(&mut bytes);
            let text = read
                .ok()
                .filter(|_| bytes.len() as u64 <= MAX_TEXT)
                .and_then(|_| String::from_utf8(bytes).ok())
                .filter(|text| !text.is_empty());
            report(text);
        });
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
        if let Some((ours, served)) = &self.clipboard_source
            && ours.inner() == source
        {
            served.serve(&mime, pipe);
        }
    }

    fn cancelled(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if self
            .clipboard_source
            .as_ref()
            .is_some_and(|(ours, _)| ours.inner() == source)
        {
            self.clipboard_source = None;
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
        self.read_selection(true);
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
        if let Some((ours, served)) = &self.primary_source
            && ours.inner() == source
        {
            served.serve(&mime, pipe);
        }
    }

    fn cancelled(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
    ) {
        if self
            .primary_source
            .as_ref()
            .is_some_and(|(ours, _)| ours.inner() == source)
        {
            self.primary_source = None;
        }
    }
}
