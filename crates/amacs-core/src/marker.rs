//! Markers that scripts hold: places in buffers that move with the text
//! around them, as the buffers' own marks do.
//!
//! A [`Marker`] is a marker of a buffer's [`amacs_text::MarkerSet`] and a
//! handle that a script keeps. When the last handle goes, as when the
//! script's collector frees it, the marker is put on a list, and the
//! editor takes it out of its buffer when a command is over, or before the
//! next marker is made.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use amacs_text::MarkerId;

use crate::buffer::BufferId;
use crate::editor::Editor;
use crate::error::{CmdError, CmdResult};

/// Markers that no script holds any longer, to be taken out of their
/// buffers.
pub(crate) type Released = Rc<RefCell<Vec<(BufferId, MarkerId)>>>;

/// A place in a buffer that moves with the text, for a script to hold.
/// Clones are the same marker.
#[derive(Clone)]
pub struct Marker(Rc<Inner>);

struct Inner {
    /// The buffer and the marker in it. A marker that is set to a place
    /// in another buffer is made anew there.
    place: Cell<(BufferId, MarkerId)>,
    /// Whether text inserted exactly at the marker goes before it.
    advances: bool,
    released: Released,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.released.borrow_mut().push(self.place.get());
    }
}

impl fmt::Debug for Marker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("#<marker>")
    }
}

impl PartialEq for Marker {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Marker {
    /// Whether text inserted exactly at the marker goes before it, so that
    /// the marker stays after the text.
    pub fn advances(&self) -> bool {
        self.0.advances
    }
}

impl Editor {
    /// A marker at a position of a buffer. With `advances`, text inserted
    /// exactly at it goes before it.
    pub fn make_marker(
        &mut self,
        buffer: BufferId,
        pos: usize,
        advances: bool,
    ) -> CmdResult<Marker> {
        self.release_markers();
        let id = self
            .buffers
            .get_mut(buffer)
            .ok_or_else(|| CmdError::msg("the buffer is gone"))?
            .create_marker_with(pos, advances);
        Ok(Marker(Rc::new(Inner {
            place: Cell::new((buffer, id)),
            advances,
            released: self.released_markers.clone(),
        })))
    }

    /// Where a marker is, or `None` if its buffer is gone.
    pub fn marker_position(&self, marker: &Marker) -> Option<usize> {
        let (buffer, id) = marker.0.place.get();
        self.buffers.get(buffer).map(|buffer| buffer.marker(id))
    }

    /// The buffer a marker is in, or `None` if it is gone.
    pub fn marker_buffer(&self, marker: &Marker) -> Option<BufferId> {
        let (buffer, _) = marker.0.place.get();
        self.buffers.contains_key(buffer).then_some(buffer)
    }

    /// Puts a marker at a position of a buffer, which may be another than
    /// the one it was in.
    pub fn set_marker(&mut self, marker: &Marker, buffer: BufferId, pos: usize) -> CmdResult {
        let (old, id) = marker.0.place.get();
        if old == buffer
            && let Some(buffer) = self.buffers.get_mut(buffer)
        {
            buffer.set_marker(id, pos);
            return Ok(());
        }
        let new = self
            .buffers
            .get_mut(buffer)
            .ok_or_else(|| CmdError::msg("the buffer is gone"))?
            .create_marker_with(pos, marker.0.advances);
        if let Some(old) = self.buffers.get_mut(old) {
            old.remove_marker(id);
        }
        marker.0.place.set((buffer, new));
        Ok(())
    }

    /// Takes the markers that no script holds any more out of their
    /// buffers. Done when a marker is made and after every command and
    /// call into Scheme: a buffer moves each of its markers at every edit,
    /// so those that nobody asks about are not to stay.
    pub(crate) fn release_markers(&mut self) {
        let released = std::mem::take(&mut *self.released_markers.borrow_mut());
        for (buffer, id) in released {
            if let Some(buffer) = self.buffers.get_mut(buffer) {
                buffer.remove_marker(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::editor::Editor;

    #[test]
    fn a_marker_that_nothing_holds_leaves_its_buffer() {
        let mut ed = Editor::new(40, 10);
        let buffer = ed.window().buffer;
        let before = ed.buffers[buffer].marker_count();
        let kept = ed.make_marker(buffer, 0, false).unwrap();
        for _ in 0..100 {
            drop(ed.make_marker(buffer, 0, false).unwrap());
        }
        // The last one dropped is taken out when the next is made.
        let _another = ed.make_marker(buffer, 0, false).unwrap();
        assert_eq!(ed.buffers[buffer].marker_count(), before + 2);
        drop(kept);
        let _third = ed.make_marker(buffer, 0, false).unwrap();
        assert_eq!(ed.buffers[buffer].marker_count(), before + 2);
    }

    #[test]
    fn markers_that_nothing_holds_are_gone_after_the_next_command() {
        use amacs_proto::{InputEvent, Key};

        let mut ed = Editor::new(40, 10);
        let buffer = ed.window().buffer;
        let before = ed.buffers[buffer].marker_count();
        for _ in 0..100 {
            drop(ed.make_marker(buffer, 0, false).unwrap());
        }
        // No marker is made after them: a command is what lets them go.
        ed.handle_event(InputEvent::Key(Key::char('a')));
        assert_eq!(ed.buffers[buffer].marker_count(), before);
    }

    #[test]
    fn a_marker_moved_to_another_buffer_leaves_the_first() {
        let mut ed = Editor::new(40, 10);
        let first = ed.window().buffer;
        let second = ed.add_buffer(crate::buffer::Buffer::new("second"));
        let before = ed.buffers[first].marker_count();
        let marker = ed.make_marker(first, 0, false).unwrap();
        ed.set_marker(&marker, second, 0).unwrap();
        assert_eq!(ed.buffers[first].marker_count(), before);
        assert_eq!(ed.marker_buffer(&marker), Some(second));
    }
}
