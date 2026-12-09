//! Dragging out of the window. The server says what the pointer carries
//! while its button is held, as the files of a listing that are being
//! dragged; when the pointer leaves the window with it, it is offered to
//! the program that the pointer comes over, and the server is told that
//! the drag is no longer one within the editor.

use amacs_gui::{dnd, mime};
use amacs_proto::{DragPayload, InputEvent, MouseEvent};
use smithay_client_toolkit::data_device_manager::data_source::DragSource;
use smithay_client_toolkit::reexports::client::protocol::wl_data_device_manager::DndAction;
use smithay_client_toolkit::reexports::client::protocol::wl_data_source::WlDataSource;
use smithay_client_toolkit::shell::WaylandSurface;

use super::App;

/// What goes out of the window with the pointer.
#[derive(Default)]
pub struct DragOut {
    /// What the server says the pointer carries while its button is held.
    pub carried: Option<DragPayload>,
    /// The serial of the last press of a button, which a compositor asks
    /// for before it lets a drag start.
    pub press_serial: u32,
    /// A drag that is under way: its source, and what it serves.
    under_way: Option<(DragSource, DragPayload)>,
}

impl App {
    /// Whether a place of the surface, in surface units, is beyond its
    /// edges, where the pointer is while its button is held on the way out.
    fn is_outside(&self, (x, y): (f64, f64)) -> bool {
        self.size.is_some_and(|(width, height)| {
            x < 0.0 || y < 0.0 || x >= f64::from(width) || y >= f64::from(height)
        })
    }

    /// Starts a drag to other programs if the pointer, with its button
    /// held, has left the window with something to carry. Returns whether
    /// it did: the compositor has the pointer from then on, and the
    /// server is told that its own drag is over, since no release comes.
    pub(super) fn drag_out_at(&mut self, position: (f64, f64)) -> bool {
        if self.dragging.is_none() || self.drag_out.carried.is_none() || !self.is_outside(position)
        {
            return false;
        }
        let (Some(manager), Some(device)) = (&self.data_device_manager, &self.data_device) else {
            return false;
        };
        let Some(payload) = self.drag_out.carried.take() else {
            return false;
        };
        let types: Vec<&str> = match &payload {
            DragPayload::Files(_) => vec![mime::URI_LIST],
            DragPayload::Text(_) => mime::TEXT_TYPES.to_vec(),
        };
        // What is dragged out is copied: the editor does not learn what
        // became of it, and so does not take it away here.
        let source = manager.create_drag_and_drop_source(&self.qh, types, DndAction::Copy);
        source.start_drag(
            device,
            self.window.wl_surface(),
            None,
            self.drag_out.press_serial,
        );
        self.drag_out.under_way = Some((source, payload));
        self.dragging = None;
        self.send(InputEvent::Mouse(MouseEvent::DragOut));
        true
    }

    /// What a type asks for of what is dragged out, if a source is that of
    /// the drag: `None` if it is another source.
    pub(super) fn dragged(&self, source: &WlDataSource, mime: &str) -> Option<Vec<u8>> {
        let (ours, payload) = self.drag_out.under_way.as_ref()?;
        if ours.inner() != source {
            return None;
        }
        Some(match payload {
            DragPayload::Files(paths) if mime == mime::URI_LIST => {
                dnd::uri_list(paths).into_bytes()
            }
            DragPayload::Text(text) if mime::TEXT_TYPES.contains(&mime) => {
                text.clone().into_bytes()
            }
            // A type that was not offered is not asked for.
            _ => Vec::new(),
        })
    }

    /// Lets go of the drag if a source is its: it was dropped and read, or
    /// it came to nothing.
    pub(super) fn drag_ended(&mut self, source: &WlDataSource) {
        if matches!(&self.drag_out.under_way, Some((ours, _)) if ours.inner() == source) {
            self.drag_out.under_way = None;
        }
    }
}
