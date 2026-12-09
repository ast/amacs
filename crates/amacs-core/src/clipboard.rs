//! The kill ring and the selections of the system: the clipboard, and the
//! primary selection, which is what is selected and what the middle button
//! pastes.
//!
//! The editor is told what happens and does not look: a kill or a copy of
//! its own marks the kill ring as changed, and its newest entry is given to
//! the clipboard when the command is over. What another program copies is
//! said by whoever keeps the clipboard, with [`Editor::clipboard_copied`],
//! and goes on the kill ring at once, so that the ring is a history of what
//! was copied, here and elsewhere.

use std::time::{Duration, Instant};

use amacs_proto::SELECTION_MAX;

use crate::editor::Editor;
use crate::kill_ring::Yanked;
use crate::script::Value;

/// How long the region has to be left alone before it becomes the primary
/// selection, so that moving point with the keys does not make one per key.
const PRIMARY_DELAY: Duration = Duration::from_millis(250);

/// What keeps the system's selections for the editor. It is given what the
/// editor kills and selects; what other programs copy and select, it says
/// to the editor with [`Editor::clipboard_copied`] and
/// [`Editor::primary_selected`].
pub trait Clipboard {
    /// Whether anything keeps the selections now. Without, kills stay on
    /// the kill ring only.
    fn available(&self) -> bool {
        true
    }
    /// Makes text the clipboard.
    fn set(&mut self, text: &str);
    /// Makes a secret, such as a password, the clipboard, with the hint to
    /// programs that keep what was on it that this is not to be kept, if
    /// such a hint can be given.
    fn set_secret(&mut self, text: &str) {
        self.set(text);
    }
    /// Makes the clipboard hold nothing.
    fn clear(&mut self);
    /// Makes text the primary selection, where there is one.
    fn set_primary(&mut self, _text: &str) {}
}

/// What the editor knows of the system's selections.
#[derive(Default)]
pub(crate) struct Selections {
    keeper: Option<Box<dyn Clipboard>>,
    /// What another program copied, as the editor was last told. Told the
    /// same again, as when a window gets the focus back, it is no new copy.
    /// `None` once the editor has put something of its own in its place.
    foreign: Option<String>,
    /// A secret that the editor put on the clipboard, for as long as the
    /// clipboard is known to hold it.
    secret: Option<String>,
    /// Whether a yank gives that secret, as a paste anywhere else would:
    /// until the editor kills or copies something, which is then what a
    /// yank gives, also where the clipboard was not given it.
    yank_secret: bool,
    /// The primary selection, whoever made it.
    primary: Option<String>,
    /// Whether the editor made it.
    primary_is_ours: bool,
    /// When the active region becomes the primary selection, if it is left
    /// as it is until then.
    primary_due: Option<Instant>,
}

impl Selections {
    pub(crate) fn primary_due(&self) -> Option<Instant> {
        self.primary_due
    }

    /// The keeper, if it keeps the selections now.
    fn keeper(&mut self) -> Option<&mut Box<dyn Clipboard>> {
        self.keeper.as_mut().filter(|keeper| keeper.available())
    }
}

impl Editor {
    /// Connects the kill ring to the system's selections.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn Clipboard>) {
        self.selections.keeper = Some(clipboard);
    }

    pub(crate) fn bool_option(&self, name: &str, default: bool) -> bool {
        match self.global_option(name) {
            Some(Value::Bool(value)) => value,
            _ => default,
        }
    }

    /// Gives the kill ring the settings of its options.
    pub(crate) fn configure_kill_ring(&mut self) {
        let max = match self.global_option("kill-ring-max") {
            Some(Value::Int(max)) => usize::try_from(max).unwrap_or(0),
            _ => 0,
        };
        let no_duplicates = self.bool_option("kill-do-not-save-duplicates", true);
        self.kill_ring.configure(max, no_duplicates);
    }

    /// Gives the newest kill to the clipboard, if the editor killed or
    /// copied something since the last time. A kill too long to hand over
    /// stays on the kill ring only.
    pub(crate) fn export_kill(&mut self) {
        if !self.kill_ring.take_changed() {
            return;
        }
        // The newest kill is what a yank gives from now on, whether or not
        // the clipboard takes it.
        self.selections.yank_secret = false;
        if !self.bool_option("select-enable-clipboard", true) {
            return;
        }
        let Some(head) = self
            .kill_ring
            .head()
            .filter(|head| head.len() <= SELECTION_MAX)
        else {
            return;
        };
        if let Some(keeper) = self.selections.keeper() {
            keeper.set(head);
            // The clipboard is ours now: whatever another program copies
            // next is new, and a secret is no longer on it.
            self.selections.foreign = None;
            self.selections.secret = None;
        }
    }

    /// Another program copied this, or with `None` the clipboard holds no
    /// text any more. A copy goes on the kill ring as its newest entry.
    pub fn clipboard_copied(&mut self, text: Option<String>) {
        self.selections.secret = None;
        self.selections.yank_secret = false;
        if self.selections.foreign == text {
            return;
        }
        // While the option is off, what is copied elsewhere is not taken
        // note of: said again when the option is on, it is new.
        if !self.bool_option("select-enable-clipboard", true) {
            return;
        }
        self.selections.foreign.clone_from(&text);
        if let Some(text) = text {
            self.kill_ring.push_foreign(text);
        }
    }

    /// Nothing keeps the selections any more: what was known of them is
    /// not known of what a later keeper finds.
    pub fn clipboard_keeper_gone(&mut self) {
        let selections = &mut self.selections;
        selections.foreign = None;
        selections.secret = None;
        selections.yank_secret = false;
        if !selections.primary_is_ours {
            selections.primary = None;
        }
    }

    /// Another program made this the primary selection, or with `None`
    /// there is none any more.
    pub fn primary_selected(&mut self, text: Option<String>) {
        self.selections.primary = text;
        self.selections.primary_is_ours = false;
    }

    /// The primary selection, which the middle button pastes.
    pub(crate) fn primary_selection(&self) -> Option<&str> {
        self.selections.primary.as_deref()
    }

    /// Makes the region the primary selection, as selecting with the
    /// pointer does, if it is not that already. Not a rectangle, whose
    /// text the region is not, nor the text of a buffer that is a secret,
    /// nor more than can be handed over.
    pub(crate) fn export_primary(&mut self) {
        self.selections.primary_due = None;
        if !self.bool_option("select-enable-primary", true) {
            return;
        }
        let buffer = self.buffer();
        if !buffer.mark_active || buffer.rectangle_mark || self.is_secret(self.window().buffer) {
            return;
        }
        let Ok(region) = self.region() else {
            return;
        };
        // A char is a byte at least: more chars than this are too many.
        if region.is_empty() || region.len() > SELECTION_MAX {
            return;
        }
        let text = self.text().slice(region);
        let selections = &mut self.selections;
        if text.len() > SELECTION_MAX
            || (selections.primary_is_ours && selections.primary.as_deref() == Some(text.as_str()))
        {
            return;
        }
        if let Some(keeper) = selections.keeper() {
            keeper.set_primary(&text);
        }
        // Without a keeper it is still what the middle button pastes here.
        selections.primary = Some(text);
        selections.primary_is_ours = true;
    }

    /// After a command: a region made with the keys is the primary
    /// selection once it has stood still for a moment, as with Emacs's
    /// `select-active-regions`.
    pub(crate) fn schedule_primary(&mut self) {
        self.selections.primary_due = (self.buffer().mark_active
            && self.bool_option("select-enable-primary", true))
        .then(|| Instant::now() + PRIMARY_DELAY);
    }

    /// Makes the region the primary selection if it has stood still long
    /// enough.
    pub(crate) fn primary_poll(&mut self, now: Instant) {
        if self.selections.primary_due.is_some_and(|due| due <= now) {
            self.export_primary();
        }
    }

    /// Puts a secret, such as a password, on the clipboard and not on the
    /// kill ring. Returns whether there is a clipboard to put it on.
    pub fn set_clipboard_secret(&mut self, text: &str) -> bool {
        if text.len() > SELECTION_MAX {
            return false;
        }
        let Some(keeper) = self.selections.keeper() else {
            return false;
        };
        keeper.set_secret(text);
        self.selections.foreign = None;
        self.selections.secret = Some(text.to_owned());
        self.selections.yank_secret = true;
        true
    }

    /// Takes the secret that [`Editor::set_clipboard_secret`] put on the
    /// clipboard off it, if the clipboard still holds it: not if the
    /// editor or another program has copied something since. Returns
    /// whether the clipboard was cleared.
    pub fn clear_clipboard_secret(&mut self) -> bool {
        self.selections.yank_secret = false;
        if self.selections.secret.take().is_none() {
            return false;
        }
        match self.selections.keeper() {
            Some(keeper) => {
                keeper.clear();
                true
            }
            None => false,
        }
    }

    /// What `yank` inserts, and what that is to `yank-pop`: the secret that
    /// the editor put on the clipboard, while the clipboard holds it and
    /// the editor has killed nothing since, as a paste anywhere else would
    /// give it; else the newest entry of the kill ring. `current-kill` is
    /// the newest entry always: a secret is not handed to code.
    pub(crate) fn text_to_yank(&mut self) -> Option<(String, Yanked)> {
        let secret = self.selections.yank_secret && self.selections.keeper().is_some();
        match &self.selections.secret {
            Some(secret_text) if secret => Some((secret_text.clone(), Yanked::Other)),
            _ => self
                .kill_ring
                .head()
                .map(|head| (head.to_owned(), Yanked::Newest)),
        }
    }

    /// Puts text on the kill ring as a new entry.
    pub fn kill_new(&mut self, text: String) {
        self.kill_ring.push(text);
    }

    /// The entries of the kill ring, newest first.
    pub fn kill_ring_entries(&self) -> Vec<String> {
        self.kill_ring.entries().map(str::to_owned).collect()
    }

    /// Takes the entry at an index, newest first, off the kill ring.
    pub fn kill_ring_remove(&mut self, index: usize) {
        self.kill_ring.remove(index);
    }

    /// The newest kill ring entry.
    pub fn current_kill(&self) -> Option<String> {
        self.kill_ring.head().map(str::to_owned)
    }
}
