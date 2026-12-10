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

/// What a yank inserted, for `yank-pop` to go on from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Yanked {
    /// The newest entry, as `yank` does.
    Newest,
    /// The entry that `yank-pop` went on to.
    Next,
    /// Something that is not on the ring, as a secret on the clipboard.
    Other,
}

/// What a command leaves for the next one to follow.
#[derive(Debug, Clone)]
pub struct Followed {
    killed: bool,
    yanked: Option<Range<usize>>,
}

/// Killed text, newest first. Consecutive kills accumulate into one entry.
#[derive(Debug)]
pub struct KillRing {
    entries: VecDeque<String>,
    /// Entry that the last yank inserted.
    yank_index: usize,
    /// Text inserted by the previous command if it was a yank, for `yank-pop`.
    last_yank: Option<Range<usize>>,
    /// Whether a command of the user is running: only its kills add to the
    /// kill before them. What a hook or a timer kills is an entry by itself.
    in_command: bool,
    killed_last_command: bool,
    killed_this_command: bool,
    yanked_this_command: bool,
    /// Whether the newest entry is the one that the user's last kill made
    /// or added to, and nothing was put on the ring since: the entry that
    /// a kill which follows adds to.
    front_is_kill: bool,
    /// Whether the editor killed or copied something since this was last
    /// asked: what the system clipboard is then given.
    changed: bool,
    /// Entries kept, from the `kill-ring-max` option; 0 means the default.
    max: usize,
    /// Whether text equal to the newest entry is left out, from the
    /// `kill-do-not-save-duplicates` option.
    no_duplicates: bool,
}

impl Default for KillRing {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            yank_index: 0,
            last_yank: None,
            in_command: false,
            killed_last_command: false,
            killed_this_command: false,
            yanked_this_command: false,
            front_is_kill: false,
            changed: false,
            max: 0,
            // As the option is unless set, also before it is first read.
            no_duplicates: true,
        }
    }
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
    /// over again and those are left out. Returns whether it was put there.
    fn add(&mut self, text: String) -> bool {
        if self.no_duplicates && self.entries.front() == Some(&text) {
            return false;
        }
        self.entries.push_front(text);
        self.truncate();
        // The entry that was yanked is one further back now.
        if self.last_yank.is_some() {
            self.yank_index += 1;
        }
        true
    }

    /// Makes the next kill add to the newest entry, as `C-M-w` does,
    /// whatever put that entry there.
    pub fn append_next_kill(&mut self) {
        self.killed_this_command = true;
        self.front_is_kill = true;
    }

    /// A command of the user starts: its kills may add to the kill of the
    /// command before it.
    pub fn begin_command(&mut self) {
        self.in_command = true;
    }

    pub fn kill(&mut self, text: String, direction: KillDirection) {
        if text.is_empty() {
            return;
        }
        let appending = self.in_command
            && self.front_is_kill
            && (self.killed_last_command || self.killed_this_command);
        self.killed_this_command |= self.in_command;
        self.changed = true;
        match self.entries.front_mut() {
            Some(front) if appending => match direction {
                KillDirection::Forward => front.push_str(&text),
                KillDirection::Backward => front.insert_str(0, &text),
            },
            _ => {
                self.add(text);
            }
        }
        // What other code than a command killed is an entry of its own,
        // which the user's next kill does not add to.
        self.front_is_kill = self.in_command;
    }

    /// Adds an entry that no kill adds to, as a copy does.
    pub fn push(&mut self, text: String) {
        if !text.is_empty() {
            self.changed = true;
            self.add(text);
            self.front_is_kill = false;
        }
    }

    /// Adds what another program copied. It is the newest entry, as it is
    /// what the system clipboard holds, and a kill that follows is an
    /// entry of its own and does not add to it. The editor did not kill
    /// it, so the clipboard is not given it back.
    pub fn push_foreign(&mut self, text: String) {
        if !text.is_empty() && self.add(text) {
            self.front_is_kill = false;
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
            // Another entry is the newest now, which no kill is adding to.
            self.front_is_kill &= index != 0;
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

    /// Says that the text of a range was yanked, and what it was.
    pub fn set_yanked(&mut self, range: Range<usize>, what: Yanked) {
        match what {
            Yanked::Newest => self.yank_index = 0,
            // The entry before the newest: `yank-pop` goes on to the newest.
            Yanked::Other => self.yank_index = self.entries.len().saturating_sub(1),
            Yanked::Next => {}
        }
        self.last_yank = Some(range);
        self.yanked_this_command = true;
    }

    pub fn last_yank(&self) -> Option<Range<usize>> {
        self.last_yank.clone()
    }

    /// What the command before this one left for it to follow: whether it
    /// killed, and what it yanked.
    pub fn followed(&self) -> Followed {
        Followed {
            killed: self.killed_last_command,
            yanked: self.last_yank.clone(),
        }
    }

    /// Makes the command that runs now follow what another one would
    /// have followed: the command that `M-x` names follows what was done
    /// before `M-x`, and not the typing of its name.
    pub fn follow(&mut self, followed: Followed) {
        self.killed_last_command = followed.killed;
        self.last_yank = followed.yanked;
    }

    /// Called after every command to age the per-command flags.
    pub fn end_command(&mut self) {
        self.in_command = false;
        self.killed_last_command = std::mem::take(&mut self.killed_this_command);
        if !std::mem::take(&mut self.yanked_this_command) {
            self.last_yank = None;
        }
    }

    /// Called after code that is no command of the user: a hook, a timer,
    /// what a program wrote, or a command going on after it waited. Its
    /// kills were entries of their own, and it does not end the user's
    /// kills or yank: the flags of the command that was before stay as they
    /// are. What it yanked is not what the user's `yank-pop` follows.
    pub fn end_callback(&mut self) {
        self.in_command = false;
        self.yanked_this_command = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command of the user that kills something, forward.
    fn kill(ring: &mut KillRing, text: &str) {
        ring.begin_command();
        ring.kill(text.into(), KillDirection::Forward);
        ring.end_command();
    }

    /// A command of the user that kills nothing.
    fn other_command(ring: &mut KillRing) {
        ring.begin_command();
        ring.end_command();
    }

    fn entries(ring: &KillRing) -> Vec<&str> {
        ring.entries().collect()
    }

    #[test]
    fn consecutive_kills_accumulate() {
        let mut ring = KillRing::default();
        kill(&mut ring, "b");
        kill(&mut ring, "c");
        ring.begin_command();
        ring.kill("a".into(), KillDirection::Backward);
        ring.end_command();
        assert_eq!(ring.head(), Some("abc"));

        other_command(&mut ring);
        kill(&mut ring, "x");
        assert_eq!(ring.head(), Some("x"));
        assert_eq!(ring.rotate(), Some("abc"));
        assert_eq!(ring.rotate(), Some("x"));
    }

    #[test]
    fn a_kill_after_what_another_program_copied_is_an_entry_of_its_own() {
        let mut ring = KillRing::default();
        kill(&mut ring, "one");
        assert!(ring.take_changed());
        // No command of the editor ran in between, yet the kills are apart.
        ring.push_foreign("theirs".into());
        assert!(!ring.take_changed(), "it is not ours to give back");
        kill(&mut ring, "two");
        assert_eq!(entries(&ring), ["two", "theirs", "one"]);
    }

    #[test]
    fn what_is_told_again_does_not_part_kills_that_follow_each_other() {
        // A program that keeps the clipboard offers our own kill again,
        // as its own: it is the newest entry already.
        let mut ring = KillRing::default();
        kill(&mut ring, "one ");
        ring.push_foreign("one ".into());
        kill(&mut ring, "two");
        assert_eq!(entries(&ring), ["one two"]);
    }

    #[test]
    fn the_same_text_again_is_one_entry_but_is_said_to_have_changed() {
        let mut ring = KillRing::default();
        ring.push("a".into());
        assert!(ring.take_changed());
        // Copied again: the clipboard may hold something else by now, and
        // is to be given it again.
        ring.push("a".into());
        assert!(ring.take_changed());
        assert_eq!(ring.entries().count(), 1, "as the option is unless set");
        ring.push_foreign("a".into());
        assert_eq!(ring.entries().count(), 1);

        ring.configure(0, false);
        ring.push("a".into());
        assert_eq!(ring.entries().count(), 2);
    }

    #[test]
    fn a_kill_adds_only_to_the_kill_of_the_command_before_it() {
        // A copy between two kills: the second kill is not added to it.
        let mut ring = KillRing::default();
        kill(&mut ring, "one");
        ring.push("copied".into());
        kill(&mut ring, "two");
        assert_eq!(entries(&ring), ["two", "copied", "one"]);

        // The newest entry is taken off between two kills.
        let mut ring = KillRing::default();
        ring.push("old".into());
        kill(&mut ring, "one");
        ring.remove(0);
        kill(&mut ring, "two");
        assert_eq!(entries(&ring), ["two", "old"]);
    }

    #[test]
    fn what_other_code_kills_is_apart_from_what_the_user_kills() {
        // A timer kills something between two kills of the user: it is
        // not added to the user's kill, nor the user's next kill to it.
        let mut ring = KillRing::default();
        kill(&mut ring, "one");
        ring.kill("timer".into(), KillDirection::Forward);
        ring.end_callback();
        kill(&mut ring, "two");
        assert_eq!(entries(&ring), ["two", "timer", "one"]);

        // Code that kills nothing does not part the user's kills.
        let mut ring = KillRing::default();
        kill(&mut ring, "one ");
        ring.end_callback();
        kill(&mut ring, "two");
        assert_eq!(entries(&ring), ["one two"]);

        // A timer's kill, a command that kills nothing, a kill: apart.
        let mut ring = KillRing::default();
        ring.kill("timer".into(), KillDirection::Forward);
        ring.end_callback();
        other_command(&mut ring);
        kill(&mut ring, "user");
        assert_eq!(entries(&ring), ["user", "timer"]);
    }

    #[test]
    fn a_yank_is_what_yank_pop_follows_across_other_code() {
        let mut ring = KillRing::default();
        ring.push("old".into());
        ring.begin_command();
        ring.set_yanked(0..3, Yanked::Newest);
        ring.end_command();
        ring.end_callback();
        assert_eq!(ring.last_yank(), Some(0..3));
        other_command(&mut ring);
        assert_eq!(ring.last_yank(), None, "another command: it is over");

        // What other code yanked is not the user's yank.
        ring.set_yanked(0..3, Yanked::Newest);
        ring.end_callback();
        other_command(&mut ring);
        assert_eq!(ring.last_yank(), None);
    }

    #[test]
    fn append_next_kill_adds_to_whatever_is_the_newest_entry() {
        let mut ring = KillRing::default();
        ring.push("copied ".into());
        ring.begin_command();
        ring.append_next_kill();
        ring.end_command();
        kill(&mut ring, "killed");
        assert_eq!(entries(&ring), ["copied killed"]);
    }

    #[test]
    fn an_entry_that_comes_between_a_yank_and_a_yank_pop_is_stepped_over() {
        let mut ring = KillRing::default();
        ring.push("old".into());
        ring.push("new".into());
        ring.begin_command();
        ring.set_yanked(0..3, Yanked::Newest);
        ring.end_command();
        // Another program copies before `M-y`.
        ring.push_foreign("theirs".into());
        assert_eq!(ring.rotate(), Some("old"), "not the entry just yanked");
    }

    #[test]
    fn after_a_yank_of_what_is_not_on_the_ring_yank_pop_gives_the_newest() {
        let mut ring = KillRing::default();
        ring.push("old".into());
        ring.push("new".into());
        ring.set_yanked(0..6, Yanked::Other);
        assert_eq!(ring.rotate(), Some("new"));
        assert_eq!(ring.rotate(), Some("old"));

        let mut empty = KillRing::default();
        empty.set_yanked(0..6, Yanked::Other);
        assert_eq!(empty.rotate(), None);
    }

    #[test]
    fn the_ring_holds_as_many_as_it_is_told() {
        let mut ring = KillRing::default();
        ring.configure(1, true);
        ring.push("a".into());
        ring.push_foreign("b".into());
        assert_eq!(entries(&ring), ["b"]);
    }
}
