use std::collections::VecDeque;
use std::ops::Range;

/// The length of the ring until the `kill-ring-max` option says another.
const KILL_RING_MAX: usize = 120;

/// Which end of the latest entry a consecutive kill extends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillDirection {
    Forward,
    Backward,
}

/// Killed text, newest first. Consecutive kills accumulate into one entry.
#[derive(Debug, Default)]
pub struct KillRing {
    entries: VecDeque<String>,
    /// Entry that the last yank inserted.
    yank_index: usize,
    /// Text inserted by the previous command if it was a yank, for `yank-pop`.
    last_yank: Option<Range<usize>>,
    killed_last_command: bool,
    killed_this_command: bool,
    yanked_this_command: bool,
    /// Whether the editor killed or copied something since this was last
    /// asked: what the system clipboard is then given.
    changed: bool,
    /// Entries kept, from the `kill-ring-max` option; 0 means the default.
    max: usize,
    /// Whether text equal to the newest entry is left out, from the
    /// `kill-do-not-save-duplicates` option.
    no_duplicates: bool,
}

impl KillRing {
    /// Takes the settings that the options give.
    pub fn configure(&mut self, max: usize, no_duplicates: bool) {
        self.max = max;
        self.no_duplicates = no_duplicates;
        self.truncate();
    }

    fn truncate(&mut self) {
        let max = if self.max == 0 {
            KILL_RING_MAX
        } else {
            self.max
        };
        self.entries.truncate(max);
    }

    /// Puts an entry in front of the others, unless it is the newest one
    /// over again and those are left out.
    fn add(&mut self, text: String) {
        if self.no_duplicates && self.entries.front() == Some(&text) {
            return;
        }
        self.entries.push_front(text);
        self.truncate();
        // The entry that was yanked is one further back now.
        if self.last_yank.is_some() {
            self.yank_index += 1;
        }
    }

    /// Makes the next kill add to the newest entry, as `C-M-w` does.
    pub fn append_next_kill(&mut self) {
        self.killed_this_command = true;
    }

    pub fn kill(&mut self, text: String, direction: KillDirection) {
        if text.is_empty() {
            return;
        }
        let appending = self.killed_last_command || self.killed_this_command;
        self.killed_this_command = true;
        self.changed = true;
        match self.entries.front_mut() {
            Some(front) if appending => match direction {
                KillDirection::Forward => front.push_str(&text),
                KillDirection::Backward => front.insert_str(0, &text),
            },
            _ => self.add(text),
        }
    }

    /// Adds an entry without making the next kill append to it, as a copy
    /// does.
    pub fn push(&mut self, text: String) {
        if !text.is_empty() {
            self.changed = true;
            self.add(text);
        }
    }

    /// Adds what another program copied. It is the newest entry, as it is
    /// what the system clipboard holds, and a kill that follows is an
    /// entry of its own and does not add to it. The editor did not kill
    /// it, so the clipboard is not given it back.
    pub fn push_foreign(&mut self, text: String) {
        if !text.is_empty() {
            self.killed_last_command = false;
            self.killed_this_command = false;
            self.add(text);
        }
    }

    /// Whether the editor killed or copied something since this was last
    /// asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// All entries, newest first.
    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(String::as_str)
    }

    /// Removes the entry at an index, newest first, if there is one.
    pub fn remove(&mut self, index: usize) {
        if index < self.entries.len() {
            self.entries.remove(index);
            self.yank_index = 0;
        }
    }

    /// The newest entry.
    pub fn head(&self) -> Option<&str> {
        self.entries.front().map(String::as_str)
    }

    /// The entry before the one last yanked, wrapping around, for `yank-pop`.
    pub fn rotate(&mut self) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        self.yank_index = (self.yank_index + 1) % self.entries.len();
        self.entries.get(self.yank_index).map(String::as_str)
    }

    /// Says that the text of a range was yanked. `fresh` is for `yank`,
    /// which starts with the newest entry; `yank-pop` goes on from there.
    pub fn set_yanked(&mut self, range: Range<usize>, fresh: bool) {
        if fresh {
            self.yank_index = 0;
        }
        self.last_yank = Some(range);
        self.yanked_this_command = true;
    }

    pub fn last_yank(&self) -> Option<Range<usize>> {
        self.last_yank.clone()
    }

    /// Called after every command to age the per-command flags.
    pub fn end_command(&mut self) {
        self.killed_last_command = std::mem::take(&mut self.killed_this_command);
        if !std::mem::take(&mut self.yanked_this_command) {
            self.last_yank = None;
        }
    }

    /// Called after code that is no command of the user: a hook, a timer,
    /// what a program wrote, or a command going on after it waited. What
    /// it killed is not what the user's next kill adds to, and it does not
    /// end the user's kills or yank either: the flags of the command that
    /// was before stay as they are.
    pub fn end_callback(&mut self) {
        self.killed_this_command = false;
        self.yanked_this_command = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_kills_accumulate() {
        let mut ring = KillRing::default();
        ring.kill("b".into(), KillDirection::Forward);
        ring.end_command();
        ring.kill("c".into(), KillDirection::Forward);
        ring.end_command();
        ring.kill("a".into(), KillDirection::Backward);
        ring.end_command();
        assert_eq!(ring.head(), Some("abc"));

        ring.end_command(); // some other command
        ring.kill("x".into(), KillDirection::Forward);
        assert_eq!(ring.head(), Some("x"));
        assert_eq!(ring.rotate(), Some("abc"));
        assert_eq!(ring.rotate(), Some("x"));
    }

    #[test]
    fn a_kill_after_what_another_program_copied_is_an_entry_of_its_own() {
        let mut ring = KillRing::default();
        ring.kill("one".into(), KillDirection::Forward);
        ring.end_command();
        assert!(ring.take_changed());
        // No command of the editor ran in between, yet the kills are apart.
        ring.push_foreign("theirs".into());
        assert!(!ring.take_changed(), "it is not ours to give back");
        ring.kill("two".into(), KillDirection::Forward);
        let entries: Vec<&str> = ring.entries().collect();
        assert_eq!(entries, ["two", "theirs", "one"]);
    }

    #[test]
    fn the_same_text_again_is_one_entry_but_is_said_to_have_changed() {
        let mut ring = KillRing::default();
        ring.configure(0, true);
        ring.push("a".into());
        assert!(ring.take_changed());
        // Copied again: the clipboard may hold something else by now, and
        // is to be given it again.
        ring.push("a".into());
        assert!(ring.take_changed());
        assert_eq!(ring.entries().count(), 1);
        ring.push_foreign("a".into());
        assert_eq!(ring.entries().count(), 1);

        ring.configure(0, false);
        ring.push("a".into());
        assert_eq!(ring.entries().count(), 2);
    }

    #[test]
    fn what_a_callback_kills_or_yanks_is_not_the_user_s_last_command() {
        let mut ring = KillRing::default();
        // A timer kills something between two commands of the user.
        ring.kill("timer".into(), KillDirection::Forward);
        ring.end_callback();
        ring.end_command(); // the user moves point
        ring.kill("user".into(), KillDirection::Forward);
        assert_eq!(ring.entries().collect::<Vec<_>>(), ["user", "timer"]);

        // The user's own kills still add up across a callback.
        ring.end_command();
        ring.end_callback();
        ring.kill("s".into(), KillDirection::Forward);
        assert_eq!(ring.head(), Some("users"));

        // And a yank is still what `yank-pop` follows.
        ring.end_command();
        ring.set_yanked(0..5, true);
        ring.end_command();
        ring.end_callback();
        assert_eq!(ring.last_yank(), Some(0..5));
        ring.end_command(); // another command: the yank is over
        assert_eq!(ring.last_yank(), None);
    }

    #[test]
    fn an_entry_that_comes_between_a_yank_and_a_yank_pop_is_stepped_over() {
        let mut ring = KillRing::default();
        ring.push("old".into());
        ring.push("new".into());
        assert_eq!(ring.head(), Some("new"));
        ring.set_yanked(0..3, true);
        ring.end_command();
        // Another program copies before `M-y`.
        ring.push_foreign("theirs".into());
        assert_eq!(ring.rotate(), Some("old"), "not the entry just yanked");
    }

    #[test]
    fn the_ring_holds_as_many_as_it_is_told() {
        let mut ring = KillRing::default();
        ring.configure(1, true);
        ring.push("a".into());
        ring.push_foreign("b".into());
        assert_eq!(ring.entries().collect::<Vec<_>>(), ["b"]);
    }
}
