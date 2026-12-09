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
    // Nor does what another program copies come in.
    h.session
        .editor_mut()
        .clipboard_copied(Some("theirs".to_owned()));
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"hello\")");

    // On again, what was killed meanwhile is not sent after the fact: the
    // clipboard is given what is killed from now on.
    h.eval("(set-option! 'select-enable-clipboard #t)");
    h.keys("C-f");
    assert_eq!(clipboard.0.borrow().as_deref(), None);
    h.keys("M-DEL");
    assert_eq!(clipboard.0.borrow().as_deref(), Some(" "));
}

#[test]
fn what_another_program_selects_is_what_the_middle_button_pastes() {
    let mut h = Harness::new(40, 8);
    let clipboard = FakeClipboard::for_editor(&mut h);
    h.paste("hello world\n");
    let select_hello = |h: &mut Harness| {
        h.press("<mouse-1>", 0, 0)
            .drag_to(5, 0)
            .release(5, 0, Mods::empty());
    };
    select_hello(&mut h);
    h.session
        .editor_mut()
        .primary_selected(Some("theirs".to_owned()));
    h.press("<mouse-2>", 11, 0);
    assert_eq!(h.text(), "hello worldtheirs\n");

    // The same text selected here again is ours again: the other
    // program's selection is not what stays.
    *clipboard.1.borrow_mut() = None;
    select_hello(&mut h);
    assert_eq!(clipboard.1.borrow().as_deref(), Some("hello"));
}

#[test]
fn a_secret_buffer_and_a_rectangle_are_not_made_the_primary_selection() {
    let mut h = Harness::new(40, 8);
    let clipboard = FakeClipboard::for_editor(&mut h);
    h.paste("hello world\nsecond line\n");
    // A rectangle is not the text between point and mark.
    h.keys("M-< C-x SPC C-n C-f C-f");
    std::thread::sleep(std::time::Duration::from_millis(400));
    h.redisplay();
    assert_eq!(clipboard.1.borrow().as_deref(), None);
    h.keys("C-g");

    h.eval("(set-local! 'buffer-secret #t)");
    h.press("<mouse-1>", 0, 0)
        .drag_to(5, 0)
        .release(5, 0, Mods::empty());
    assert_eq!(clipboard.1.borrow().as_deref(), None);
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

#[test]
fn a_secret_on_the_clipboard_does_not_hide_what_is_killed_after_it() {
    let mut h = Harness::new(40, 8);
    let clipboard = FakeClipboard::for_editor(&mut h);
    // The clipboard is not given what is killed, so it holds the secret
    // still: a yank gives the kill all the same.
    h.eval("(set-option! 'select-enable-clipboard #f)");
    assert_eq!(h.eval("(clipboard-set! \"hunter2\")"), "#t");
    h.type_text("word");
    h.keys("M-DEL");
    assert_eq!(clipboard.text(), "hunter2");
    h.keys("C-y");
    assert_eq!(h.text(), "word");
    // The secret is still there to be cleared.
    assert_eq!(h.eval("(clipboard-clear!)"), "#t");
}

#[test]
fn what_is_copied_elsewhere_while_the_option_is_off_comes_in_when_said_again() {
    let mut h = Harness::new(40, 8);
    FakeClipboard::for_editor(&mut h);
    h.eval("(set-option! 'select-enable-clipboard #f)");
    h.session
        .editor_mut()
        .clipboard_copied(Some("theirs".to_owned()));
    assert_eq!(h.eval("(kill-ring-entries)"), "()");
    h.eval("(set-option! 'select-enable-clipboard #t)");
    h.session
        .editor_mut()
        .clipboard_copied(Some("theirs".to_owned()));
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"theirs\")");
}
