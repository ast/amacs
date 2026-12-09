//! The kill ring and the system clipboard: the options in
//! `runtime/core/clipboard.scm`, and the primary selection.

mod common;

use amacs_proto::Mods;
use common::Harness;
use common::crypt::FakeClipboard;

#[test]
fn a_selection_made_with_the_pointer_is_the_primary_selection() {
    let mut h = Harness::new(40, 8);
    let clipboard = FakeClipboard::for_editor(&mut h);
    h.paste("hello world\n");
    h.press("<mouse-1>", 0, 0)
        .drag_to(5, 0)
        .release(5, 0, Mods::empty());
    assert_eq!(clipboard.1.borrow().as_deref(), Some("hello"));
    assert_eq!(clipboard.text(), "", "the clipboard is left alone");

    // The middle button pastes it where it is pressed.
    h.press("<mouse-2>", 11, 0);
    assert_eq!(h.text(), "hello worldhello\n");
}

#[test]
fn the_middle_button_without_a_selection_says_so() {
    let mut h = Harness::new(40, 8);
    FakeClipboard::for_editor(&mut h);
    h.paste("text");
    h.press("<mouse-2>", 1, 0);
    assert_eq!(h.text(), "text");
    assert!(h.echo().contains("No selection"), "{}", h.echo());
}

#[test]
fn the_options_turn_the_primary_selection_and_the_clipboard_off() {
    let mut h = Harness::new(40, 8);
    let clipboard = FakeClipboard::for_editor(&mut h);
    h.eval("(set-option! 'select-enable-primary #f)");
    h.eval("(set-option! 'select-enable-clipboard #f)");
    h.paste("hello world\n");
    h.press("<mouse-1>", 0, 0)
        .drag_to(5, 0)
        .release(5, 0, Mods::empty());
    assert_eq!(clipboard.1.borrow().as_deref(), None);
    h.keys("M-DEL");
    assert_eq!(clipboard.0.borrow().as_deref(), None);
}

#[test]
fn the_kill_ring_keeps_as_many_entries_as_it_is_told() {
    let mut h = Harness::new(40, 8);
    h.eval("(set-option! 'kill-ring-max 2)");
    for word in ["a", "b", "c"] {
        h.eval(&format!("(kill-new {word:?})"));
        h.keys("C-x C-x");
    }
    h.keys("C-y");
    assert_eq!(h.text(), "c");
    h.keys("M-y");
    assert_eq!(h.text(), "b");
    h.keys("M-y");
    assert_eq!(h.text(), "c", "the oldest entry is gone: c, b, c again");
}

#[test]
fn a_hook_between_commands_does_not_end_a_yank() {
    let mut h = Harness::new(40, 8);
    h.eval("(add-hook! 'post-command-hook (lambda () #t))");
    h.eval("(kill-new \"a\") (kill-new \"b\")");
    h.keys("C-y M-y");
    assert_eq!(h.text(), "a");
}

#[test]
fn a_region_made_with_the_keys_becomes_the_primary_selection_when_left_alone() {
    let mut h = Harness::new(40, 8);
    let clipboard = FakeClipboard::for_editor(&mut h);
    h.paste("hello world\n");
    h.keys("M-< C-SPC M-f");
    assert_eq!(
        clipboard.1.borrow().as_deref(),
        None,
        "not at once: a key may follow"
    );
    let primary = clipboard.1.clone();
    h.wait_until(|_| primary.borrow().is_some());
    assert_eq!(clipboard.1.borrow().as_deref(), Some("hello"));
}
