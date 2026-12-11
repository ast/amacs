//! The pointer. What is done with it becomes keys, such as `<mouse-1>` and
//! `<drag-mouse-1>`, that are looked up in the keymaps like any others, so
//! that a mode can give them a meaning of its own. The commands they run
//! ask the editor where the pointer is and where its button went down.

use std::ops::Range;
use std::time::{Duration, Instant};

use amacs_proto::{DragPayload, DropKind, Key, KeyCode, Mods, MouseEvent, NamedKey, PointerShape};
use amacs_text::Text;

use crate::buffer::BufferId;
use crate::editor::Editor;
use crate::error::{CmdError, CmdResult};
use crate::frame::FrameId;
use crate::script::{CLICK_TIME, Value};
use crate::window::WindowId;

/// Where the pointer of a frame is and what was last done with it. Each
/// frame has its own: they are the pointers of different screens, or of
/// one that is over one window at a time.
pub(crate) struct Mouse {
    /// The cell of the frame that the pointer was last known to be at.
    cell: (u16, u16),
    /// The modifiers held when the pointer last did something.
    mods: Mods,
    press: Option<Press>,
    /// What the pointer carries while its button is held, which another
    /// program gets if the pointer leaves the frame with it, and whether
    /// the frontend has yet to be told of it.
    carried: Option<DragPayload>,
    carried_changed: bool,
    /// What code said the pointer looks like where it is and with what
    /// it is doing, as a mode that drags things does, or one that knows
    /// what is under the pointer: gone when the pointer does the next
    /// thing but drag on.
    said_shape: Option<PointerShape>,
    /// What the frontend was last told the pointer looks like.
    shown_shape: PointerShape,
}

impl Default for Mouse {
    fn default() -> Self {
        Self {
            cell: (0, 0),
            mods: Mods::empty(),
            press: None,
            carried: None,
            carried_changed: false,
            said_shape: None,
            shown_shape: PointerShape::default(),
        }
    }
}

/// How long a command waits for a program before the pointer says so: a
/// program that is done at once does not make the pointer flicker.
const WAITING_SHOWN_AFTER: Duration = Duration::from_millis(250);

/// Whether a command is waiting for a program, as the pointer knows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Waiting {
    #[default]
    No,
    /// Since then, and the pointer does not say so yet.
    Since(Instant),
    /// And the pointer says so.
    Shown,
}

/// The last press of a button.
struct Press {
    button: u8,
    clicks: u8,
    window: WindowId,
    buffer: BufferId,
    pos: usize,
    /// Whether the button is still down.
    held: bool,
    /// Whether the pointer has moved to another cell since.
    moved: bool,
    /// When the button went down.
    at: Instant,
    /// What stays selected wherever the pointer is dragged: nothing after
    /// one click, a word after two, a line after three.
    anchor: Range<usize>,
}

/// The word that a position is in or beside, or the one char there.
fn word_around(text: &Text, pos: usize) -> Range<usize> {
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    let start = pos - text.chars_before(pos).take_while(is_word).count();
    let end = pos + text.chars_from(pos).take_while(is_word).count();
    if start == end {
        pos..(pos + 1).min(text.len())
    } else {
        start..end
    }
}

impl Editor {
    pub(crate) fn handle_mouse(&mut self, event: MouseEvent) {
        self.relayout();
        match event {
            MouseEvent::Scroll { col, row, lines } => {
                let Some((id, _, _)) = self.window_at(col, row) else {
                    return;
                };
                // The window under the pointer scrolls, whichever is selected.
                let selected = self.selected();
                self.frame_mut().selected = id;
                let result = self.scroll_lines(i64::from(lines));
                self.frame_mut().selected = selected;
                self.report(result);
            }
            MouseEvent::Press {
                col,
                row,
                button,
                mods,
                clicks,
            } => {
                self.frame_mut().mouse.press = None;
                self.frame_mut().mouse.said_shape = None;
                self.frame_mut().mouse.cell = (col, row);
                self.frame_mut().mouse.mods = mods;
                if self.in_minibuffer() || self.key_prompt.is_some() {
                    return;
                }
                let Some((id, row, col)) = self.window_at(col, row) else {
                    return;
                };
                self.frame_mut().echo = None;
                self.cancel_pending();
                // A press is in the window it is made in: the keys of that
                // window's buffer say what it does.
                self.frame_mut().selected = id;
                let pos = self.position_at(id, row, col);
                self.frame_mut().mouse.press = Some(Press {
                    button,
                    clicks,
                    window: id,
                    buffer: self.window().buffer,
                    pos,
                    held: true,
                    moved: false,
                    at: Instant::now(),
                    anchor: pos..pos,
                });
                let key = match clicks {
                    0 | 1 => NamedKey::Mouse(button),
                    2 => NamedKey::DoubleMouse(button),
                    _ => NamedKey::TripleMouse(button),
                };
                // A press that has no meaning of its own with these
                // modifiers or this many clicks is still a press.
                let single = NamedKey::Mouse(button);
                let found = [
                    (key, mods),
                    (single, mods),
                    (key, Mods::empty()),
                    (single, Mods::empty()),
                ]
                .into_iter()
                .any(|(key, mods)| self.run_mouse_key(Key::new(KeyCode::Named(key), mods)));
                if found && clicks > 1 {
                    self.export_primary();
                }
                if !found {
                    self.frame_mut().mouse.press = None;
                }
            }
            MouseEvent::Drag { col, row, mods } => {
                self.frame_mut().mouse.cell = (col, row);
                self.frame_mut().mouse.mods = mods;
                let Some(button) = self.held_button() else {
                    return;
                };
                if let Some(press) = &mut self.frame_mut().mouse.press {
                    press.moved = true;
                }
                self.run_mouse_key(Key::named(NamedKey::MotionMouse(button)));
            }
            MouseEvent::Release { col, row, mods } => {
                self.frame_mut().mouse.cell = (col, row);
                self.frame_mut().mouse.mods = mods;
                let click_time = self.click_time();
                if let Some(button) = self.held_button()
                    && let Some(press) = &mut self.frame_mut().mouse.press
                {
                    press.held = false;
                    if press.moved {
                        self.run_mouse_key(Key::named(NamedKey::DragMouse(button)));
                        self.export_primary();
                    } else if press.clicks <= 1 && press.at.elapsed() < click_time {
                        // Pressed once and soon let go at the same place.
                        // The key has the modifiers of the press.
                        let key = Key::new(KeyCode::Named(NamedKey::ClickMouse(button)), mods);
                        self.run_mouse_key(key);
                    }
                }
                // Let go, the pointer carries nothing, whatever became of
                // what it was pressed on, and looks as it does where it is.
                self.set_drag_payload(None);
                self.frame_mut().mouse.said_shape = None;
            }
            MouseEvent::Move { col, row } => {
                // What was said of the place that it was at is not said of
                // this one. Code that knows what is here says so.
                self.frame_mut().mouse.cell = (col, row);
                self.frame_mut().mouse.said_shape = None;
                self.run_hook("pointer-move-hook", Vec::new());
            }
            MouseEvent::DragOut => {
                // What the pointer carried is another program's now, and no
                // release will come. The buffer that the button was pressed
                // in is told, so that it forgets what it was doing with it.
                if self.held_button().is_some() {
                    self.run_mouse_key(Key::named(NamedKey::DragOut));
                }
                self.frame_mut().mouse.press = None;
                self.frame_mut().mouse.said_shape = None;
                self.set_drag_payload(None);
            }
        }
    }

    /// Says what the pointer looks like where it is now: as a command
    /// that drags something does at each move, and what is on the hook
    /// for the pointer's moves does for what is under it. `None` is for
    /// what it looks like anyway. It is forgotten when the pointer moves
    /// on with no button held, and when a button is pressed or let go.
    pub fn set_pointer_shape(&mut self, shape: Option<PointerShape>) {
        self.frame_mut().mouse.said_shape = shape;
    }

    /// A frame whose pointer looks other than its frontend was last told,
    /// and what it looks like now. `None` when there is no such frame
    /// left.
    pub fn take_pointer_shape(&mut self) -> Option<(FrameId, PointerShape)> {
        self.note_waiting(Instant::now());
        let frames: Vec<FrameId> = self.frames.keys().collect();
        frames.into_iter().find_map(|id| {
            let shape = self.pointer_shape_in(id);
            let shown = &mut self.frames[id].mouse.shown_shape;
            (*shown != shape).then(|| {
                *shown = shape;
                (id, shape)
            })
        })
    }

    /// Takes note of whether a command is waiting for a program, and for
    /// how long: after a moment of it the pointer says so.
    fn note_waiting(&mut self, now: Instant) {
        match (self.holds_input(), self.waiting) {
            (true, Waiting::No) => self.waiting = Waiting::Since(now),
            (true, Waiting::Since(since)) if now.duration_since(since) >= WAITING_SHOWN_AFTER => {
                self.waiting = Waiting::Shown;
            }
            (false, _) => self.waiting = Waiting::No,
            _ => {}
        }
    }

    /// When the pointer is to say that a command is waiting, if it is
    /// waiting and the pointer does not say so yet.
    pub(crate) fn waiting_deadline(&self) -> Option<Instant> {
        match self.waiting {
            Waiting::Since(since) => Some(since + WAITING_SHOWN_AFTER),
            _ => None,
        }
    }

    /// What the pointer of a frame looks like: what the code that drags
    /// with it says; that the editor waits for a program, if it does;
    /// what code said of the place; and else what is under it. Over the
    /// text of a window
    /// that is what the buffer's `pointer-shape` says, and over a mode
    /// line and the numbers of the lines an arrow. Under the windows,
    /// where the questions are answered, it is over text.
    fn pointer_shape_in(&self, id: FrameId) -> PointerShape {
        let frame = &self.frames[id];
        let mouse = &frame.mouse;
        let held = mouse.press.as_ref().is_some_and(|press| press.held);
        match mouse.said_shape {
            Some(shape) if held => return shape,
            _ if self.waiting == Waiting::Shown => return PointerShape::Progress,
            Some(shape) => return shape,
            None => {}
        }
        let (col, row) = mouse.cell;
        let under = frame.layout.leaves().into_iter().find(|leaf| {
            let rect = self.windows[*leaf].rect;
            (rect.x..rect.x + rect.w).contains(&col) && (rect.y..rect.y + rect.h).contains(&row)
        });
        let Some(window) = under else {
            return PointerShape::Text;
        };
        let rect = self.windows[window].rect;
        let (gutter, _) = self.text_area_of(window);
        if row + 1 == rect.y + rect.h || usize::from(col - rect.x) < gutter {
            return PointerShape::Arrow;
        }
        self.buffer_pointer_shape(self.windows[window].buffer)
    }

    /// What another program drags is over a cell, or with `None` has left
    /// the frame. The window under it is selected, as the drop would
    /// select it, and what its buffer binds to `<drop-hover>`, or to
    /// `<drop-text-hover>` for text, shows where the drop would go. The
    /// window that was selected before is selected again when the drag is
    /// gone.
    pub(crate) fn handle_drop_hover(&mut self, at: Option<(u16, u16, DropKind)>) {
        let Some((col, row, kind)) = at else {
            self.end_drop_hover();
            return;
        };
        self.relayout();
        self.frame_mut().mouse.cell = (col, row);
        self.frame_mut().mouse.mods = Mods::empty();
        if self.in_minibuffer() || self.key_prompt.is_some() {
            return;
        }
        let Some((id, _, _)) = self.window_at(col, row) else {
            return;
        };
        let selected = self.selected();
        self.frame_mut().drop_restore.get_or_insert(selected);
        self.frame_mut().selected = id;
        let key = Key::named(match kind {
            DropKind::Files => NamedKey::DropHover,
            DropKind::Text => NamedKey::DropTextHover,
        });
        if let Some(command) = self.key_binding(&[key]) {
            self.last_key = Some(key);
            self.execute(&command);
        }
    }

    /// Ends what a drag showed: selects the window that was selected
    /// before, if it is still there, and clears the echo area.
    fn end_drop_hover(&mut self) {
        let Some(window) = self.frame_mut().drop_restore.take() else {
            return;
        };
        if self.frame().layout.leaves().contains(&window) {
            self.frame_mut().selected = window;
        }
        self.frame_mut().echo = None;
    }

    /// Files dropped by another program: the window under them is
    /// selected, and what its buffer binds to `<drop>` takes the paths
    /// from `last-drop`.
    pub(crate) fn handle_drop(&mut self, col: u16, row: u16, paths: Vec<String>) {
        self.drop_on(col, row, NamedKey::Drop, |ed| ed.last_drop = paths);
    }

    /// Text dropped by another program: the same, for `<drop-text>` and
    /// `last-drop-text`.
    pub(crate) fn handle_drop_text(&mut self, col: u16, row: u16, text: String) {
        self.drop_on(col, row, NamedKey::DropText, |ed| ed.last_drop_text = text);
    }

    /// A drop at a cell: ends what the drag showed, and runs what the
    /// buffer of the window there binds to `key`, after `keep` has put
    /// what was dropped where the command finds it. Where nothing takes
    /// it, the window that was selected stays selected.
    fn drop_on(&mut self, col: u16, row: u16, key: NamedKey, keep: impl FnOnce(&mut Self)) {
        self.end_drop_hover();
        self.relayout();
        self.frame_mut().mouse.press = None;
        self.frame_mut().mouse.cell = (col, row);
        self.frame_mut().mouse.mods = Mods::empty();
        if self.in_minibuffer() || self.key_prompt.is_some() {
            self.message("Nothing can be dropped while a question is open");
            return;
        }
        let Some((id, _, _)) = self.window_at(col, row) else {
            // A mode line, or the row under the windows.
            self.message("Nothing can be dropped here");
            return;
        };
        self.frame_mut().echo = None;
        self.cancel_pending();
        let before = self.selected();
        self.frame_mut().selected = id;
        let key = Key::named(key);
        match self.key_binding(&[key]) {
            Some(command) => {
                keep(self);
                self.last_key = Some(key);
                self.execute(&command);
            }
            None => {
                self.frame_mut().selected = before;
                self.message("Nothing here takes what was dropped");
            }
        }
    }

    /// Says what the pointer carries while its button is held, for the
    /// frontend to hand to another program if the pointer leaves the frame.
    /// It carries nothing again when the button is let go.
    pub fn set_drag_payload(&mut self, payload: Option<DragPayload>) {
        let mouse = &mut self.frame_mut().mouse;
        if mouse.carried != payload {
            mouse.carried = payload;
            mouse.carried_changed = true;
        }
    }

    /// A frame whose pointer carries something other than when this was
    /// last asked of it, and what it carries now: for whoever tells the
    /// frontend of that frame. `None` when there is no such frame left.
    pub fn take_drag_payload(&mut self) -> Option<(FrameId, Option<DragPayload>)> {
        self.frames.iter_mut().find_map(|(id, frame)| {
            std::mem::take(&mut frame.mouse.carried_changed)
                .then(|| (id, frame.mouse.carried.clone()))
        })
    }

    /// How long a button may be held for its press to be a click.
    fn click_time(&self) -> Duration {
        match self.option(CLICK_TIME) {
            Ok(Value::Int(milliseconds)) => {
                Duration::from_millis(u64::try_from(milliseconds).unwrap_or(0))
            }
            _ => Duration::ZERO,
        }
    }

    /// The button that is down, if what it was pressed on is still there:
    /// the window may be gone since, or show another buffer, or a prompt
    /// may have come up.
    fn held_button(&mut self) -> Option<u8> {
        let press = self
            .frame()
            .mouse
            .press
            .as_ref()
            .filter(|press| press.held)?;
        let stale = !self.frame().layout.leaves().contains(&press.window)
            || self.windows[press.window].buffer != press.buffer
            || self.selected() != press.window
            || self.in_minibuffer()
            || self.key_prompt.is_some();
        if stale {
            self.frame_mut().mouse.press = None;
            return None;
        }
        Some(press.button)
    }

    /// Runs the command that a key of the pointer is bound to. Returns
    /// whether it is bound.
    fn run_mouse_key(&mut self, key: Key) -> bool {
        let Some(command) = self.key_binding(&[key]) else {
            return false;
        };
        self.last_key = Some(key);
        self.execute(&command);
        true
    }

    // What commands and Scheme code ask

    /// The window that the pointer is in and the position in its buffer of
    /// the char that the pointer is at.
    pub fn mouse_position(&self) -> Option<(WindowId, usize)> {
        let (col, row) = self.frame().mouse.cell;
        let (id, row, col) = self.window_at(col, row)?;
        Some((id, self.position_at(id, row, col)))
    }

    /// The window and the position at which a button was last pressed.
    pub fn mouse_press_position(&self) -> Option<(WindowId, usize)> {
        let press = self.frame().mouse.press.as_ref()?;
        self.windows
            .contains_key(press.window)
            .then_some((press.window, press.pos))
    }

    /// The modifiers held when the pointer last did something.
    pub fn mouse_modifiers(&self) -> Mods {
        self.frame().mouse.mods
    }

    fn press(&mut self) -> CmdResult<&mut Press> {
        let window = self.selected();
        self.frame_mut()
            .mouse
            .press
            .as_mut()
            .filter(|press| press.window == window)
            .ok_or_else(|| CmdError::msg("This command is for a button of the pointer"))
    }
}

/// Puts point where the button was pressed. A second press in quick
/// succession takes the word there and a third the line.
pub(crate) fn mouse_set_point(ed: &mut Editor) -> CmdResult {
    let (pos, clicks) = {
        let press = ed.press()?;
        (press.pos, press.clicks)
    };
    let anchor = match clicks {
        0 | 1 => pos..pos,
        2 => word_around(ed.text(), pos),
        _ => {
            let text = ed.text();
            let line = text.line_of(pos);
            text.line_start(line)..(text.line_end(line) + 1).min(text.len())
        }
    };
    ed.set_point(anchor.end);
    let buffer = ed.buffer_mut();
    buffer.rectangle_mark = false;
    buffer.mark_active = !anchor.is_empty();
    if buffer.mark_active {
        buffer.set_mark(anchor.start);
    }
    ed.press()?.anchor = anchor;
    Ok(())
}

/// Makes the region reach from the mark, or from point if there is none,
/// to where the button was pressed.
pub(crate) fn mouse_extend_region(ed: &mut Editor) -> CmdResult {
    let pos = ed.press()?.pos;
    let point = ed.point();
    let mark = ed.buffer().mark().unwrap_or(point);
    ed.set_point(pos);
    let buffer = ed.buffer_mut();
    buffer.set_mark(mark);
    buffer.mark_active = mark != pos;
    ed.press()?.anchor = mark..mark;
    Ok(())
}

/// Makes the region reach from where the button was pressed to where the
/// pointer is now.
pub(crate) fn mouse_drag_region(ed: &mut Editor) -> CmdResult {
    let (window, anchor) = {
        let press = ed.press()?;
        (press.window, press.anchor.clone())
    };
    let (col, row) = ed.frame().mouse.cell;
    let rect = ed.windows[window].rect;
    let last = rect.y + rect.h.saturating_sub(2);
    // Beyond the top or the bottom of the window, the text follows.
    if row < rect.y {
        ed.scroll_lines(-1)?;
    } else if row > last {
        ed.scroll_lines(1)?;
    }
    let row = usize::from(row.clamp(rect.y, last) - rect.y);
    let col = usize::from(col.saturating_sub(rect.x));
    let pos = ed.position_at(window, row, col);
    let (mark, point) = if pos < anchor.start {
        (anchor.end, pos)
    } else {
        (anchor.start, pos.max(anchor.end))
    };
    ed.set_point(point);
    let buffer = ed.buffer_mut();
    buffer.set_mark(mark);
    buffer.mark_active = mark != point;
    Ok(())
}

/// Inserts the primary selection where the button was pressed, as the
/// middle button does in other programs.
pub(crate) fn mouse_yank_primary(ed: &mut Editor) -> CmdResult {
    let pos = ed.press()?.pos;
    let Some(text) = ed.primary_selection().map(str::to_owned) else {
        return Err(CmdError::msg("No selection is available"));
    };
    ed.set_point(pos);
    ed.buffer_mut().mark_active = false;
    let start = ed.point();
    ed.insert(&text)?;
    ed.buffer_mut().set_mark(start);
    Ok(())
}
