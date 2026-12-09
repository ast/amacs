//! What other programs drag over the window and drop on it: files and
//! text. The server is told which cell the drag is over, so that the
//! editor can show where a drop would go, and then what was dropped.

use std::io::Read;

use amacs_gui::dnd;
use amacs_proto::{DropKind, InputEvent, SELECTION_MAX};
use smithay_client_toolkit::data_device_manager::data_device::DataDeviceHandler;
use smithay_client_toolkit::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use smithay_client_toolkit::reexports::client::protocol::wl_data_device::WlDataDevice;
use smithay_client_toolkit::reexports::client::protocol::wl_data_device_manager::DndAction;
use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
use smithay_client_toolkit::reexports::client::{Connection as WaylandConnection, QueueHandle};

use super::App;
use crate::clipboard::Which;

/// A drag from another program, while it is over the window.
#[derive(Default)]
pub struct Drag {
    /// Where it is, in surface units.
    at: (f64, f64),
    /// What it carries and the type to ask for it by, if it is something
    /// that the editor takes.
    kind: Option<(DropKind, &'static str)>,
    /// The cell that the server was last told it is over.
    told: Option<(u16, u16)>,
}

/// What was read of a drop, and the offer it came from, to be finished.
pub struct Dropped {
    cell: (u16, u16),
    kind: DropKind,
    text: String,
    offer: DragOffer,
}

impl App {
    fn drag_offer(&self) -> Option<DragOffer> {
        self.data_device.as_ref()?.data().drag_offer()
    }

    /// Tells the server which cell the drag is over, when that is another
    /// than it was last told.
    fn drag_moved(&mut self) {
        let Some((kind, _)) = self.drag.kind else {
            return;
        };
        let cell = self.cell_at(self.drag.at.0, self.drag.at.1);
        if self.drag.told != Some(cell) {
            self.drag.told = Some(cell);
            self.send(InputEvent::DropHover(Some((cell.0, cell.1, kind))));
        }
    }

    /// Tells the server that the drag is over nothing any more, if it was
    /// told that it is over something.
    fn drag_gone(&mut self) {
        self.drag.kind = None;
        if self.drag.told.take().is_some() {
            self.send(InputEvent::DropHover(None));
        }
    }

    /// Tells the server what was dropped, once it has been read. A list of
    /// addresses of which none is a file here, as of a link from a browser,
    /// is dropped as the text that it is.
    pub(super) fn finish_drop(&mut self, dropped: Dropped) {
        let Dropped {
            cell: (col, row),
            kind,
            text,
            offer,
        } = dropped;
        offer.finish();
        offer.destroy();
        let (paths, text) = match kind {
            DropKind::Files => {
                let paths = dnd::paths(&text);
                let text = if paths.is_empty() {
                    dnd::addresses(&text)
                } else {
                    String::new()
                };
                (paths, text)
            }
            DropKind::Text => (Vec::new(), text),
        };
        // Each of these ends what the server showed for the drag.
        if !paths.is_empty() {
            self.send(InputEvent::Drop { col, row, paths });
        } else if !text.is_empty() {
            self.send(InputEvent::DropText { col, row, text });
        } else {
            self.send(InputEvent::DropHover(None));
        }
    }
}

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        x: f64,
        y: f64,
        _: &WlSurface,
    ) {
        self.drag = Drag {
            at: (x, y),
            ..Drag::default()
        };
        let Some(offer) = self.drag_offer() else {
            return;
        };
        // Says whether what is dragged is welcome here: files and text
        // are, and they would be copied.
        let chosen = offer.with_mime_types(dnd::choose);
        offer.accept_mime_type(offer.serial, chosen.map(|(_, mime)| mime.to_owned()));
        if chosen.is_some() {
            offer.set_actions(DndAction::Copy, DndAction::Copy);
        }
        self.drag.kind = chosen;
        self.drag_moved();
    }

    fn leave(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        self.drag_gone();
    }

    fn motion(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        x: f64,
        y: f64,
    ) {
        self.drag.at = (x, y);
        self.drag_moved();
    }

    fn selection(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        if self.control_watches() {
            return;
        }
        let offer = self
            .data_device
            .as_ref()
            .and_then(|device| device.data().selection_offer());
        self.read_selection(Which::Clipboard, offer.as_ref().map(|offer| offer as _));
    }

    fn drop_performed(&mut self, _: &WaylandConnection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        let offer = self.drag_offer();
        let kind = self.drag.kind.take();
        let pipe = match (&offer, kind) {
            (Some(offer), Some((_, mime))) => offer.receive(mime.to_owned()).ok(),
            _ => None,
        };
        let (Some(offer), Some((kind, _)), Some(pipe)) = (offer, kind, pipe) else {
            // Nothing that the editor takes, or it cannot be read.
            if let Some(offer) = self.drag_offer() {
                offer.destroy();
            }
            self.drag_gone();
            return;
        };
        // The server ends what it showed for the drag when the drop
        // arrives: it is not told that the drag is gone.
        self.drag.told = None;
        let cell = self.cell_at(self.drag.at.0, self.drag.at.1);
        let sender = self.dropped.clone();
        // The program that it comes from writes when it likes; the event
        // loop does not wait for it. More than a selection may be is not
        // taken.
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = pipe.take(SELECTION_MAX as u64 + 1).read_to_end(&mut bytes);
            let text = read
                .ok()
                .filter(|_| bytes.len() <= SELECTION_MAX)
                .and_then(|_| String::from_utf8(bytes).ok())
                .unwrap_or_default();
            let _ = sender.send(Dropped {
                cell,
                kind,
                text,
                offer,
            });
        });
    }
}

impl DataOfferHandler for App {
    fn source_actions(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}
