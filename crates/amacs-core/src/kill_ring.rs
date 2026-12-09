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

    fn is_duplicate(&self, text: &str) -> bool {
        self.no_duplicates && self.entries.front().is_some_and(|front| front == text)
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
        match self.entries.front_mut() {
            Some(front) if appending => match direction {
                KillDirection::Forward => front.push_str(&text),
                KillDirection::Backward => front.insert_str(0, &text),
            },
            _ => {
                if !self.is_duplicate(&text) {
                    self.entries.push_front(text);
                    self.truncate();
                }
            }
        }
    }

    /// Adds an entry just behind the newest, as for text that was on the
    /// clipboard before a kill replaced it.
    pub fn push_behind(&mut self, text: String) {
        if text.is_empty() || self.entries.iter().any(|entry| *entry == text) {
            return;
        }
        let at = self.entries.len().min(1);
        self.entries.insert(at, text);
        self.truncate();
    }

    /// Adds an entry without making the next kill append to it.
    pub fn push(&mut self, text: String) {
        if !text.is_empty() && !self.is_duplicate(&text) {
            self.entries.push_front(text);
            self.truncate();
        }
    }

    /// Removes every entry that is this text, as when a secret that was
    /// yanked from the clipboard is to be forgotten.
    pub fn forget(&mut self, text: &str) {
        self.entries.retain(|entry| entry != text);
        self.yank_index = 0;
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

    /// The newest entry, without affecting what `yank-pop` does next.
    pub fn head(&self) -> Option<&str> {
        self.entries.front().map(String::as_str)
    }

    /// The newest entry, for `yank`.
    pub fn current(&mut self) -> Option<&str> {
        self.yank_index = 0;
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

    pub fn set_yanked(&mut self, range: Range<usize>) {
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
        assert_eq!(ring.current(), Some("abc"));

        ring.end_command(); // some other command
        ring.kill("x".into(), KillDirection::Forward);
        assert_eq!(ring.current(), Some("x"));
        assert_eq!(ring.rotate(), Some("abc"));
        assert_eq!(ring.rotate(), Some("x"));
    }
}
