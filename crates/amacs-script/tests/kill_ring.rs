//! Browsing the kill ring: `runtime/lib/kill-ring.scm`.

mod common;

use common::Harness;
use common::crypt::FakeClipboard;

#[test]
fn the_kill_ring_is_shown_and_an_entry_is_inserted() {
    let mut h = Harness::new(60, 14);
    h.eval(r#"(kill-new "first") (kill-new "second\nline")"#);
    h.keys("C-c y");
    assert_eq!(h.eval("(buffer-name)"), "\"*Kill Ring*\"");
    let text = h.text();
    assert!(
        text.contains("second\nline") && text.contains("first"),
        "{text}"
    );
    assert!(
        text.find("second").unwrap() < text.find("first").unwrap(),
        "newest first"
    );

    // The second entry, inserted where we came from.
    h.keys("n RET");
    assert_eq!(h.eval("(buffer-name)"), "\"*scratch*\"");
    assert_eq!(h.text(), "first");
}

#[test]
fn an_entry_is_the_one_under_its_heading() {
    // What `RET` inserts after some keys in the buffer of the ring.
    let inserted = |keys: &str| {
        let mut h = Harness::new(60, 14);
        h.eval(r#"(kill-new "first") (kill-new "second")"#);
        h.keys("C-c y");
        h.keys(keys);
        h.keys("RET");
        h.text()
    };
    // On the heading of the second entry, and on the empty line after its
    // text: both are the second entry, not the first.
    assert_eq!(inserted("n C-p"), "first");
    assert_eq!(inserted("n C-n"), "first");
    // On the heading of the first entry, at the start of the buffer, and
    // on the empty line between the two.
    assert_eq!(inserted("M-<"), "second");
    assert_eq!(inserted("C-n"), "second");
}

#[test]
fn the_newest_entry_can_be_taken_off_while_the_clipboard_holds_it() {
    let mut h = Harness::new(60, 14);
    FakeClipboard::for_editor(&mut h);
    h.eval(r#"(kill-new "first") (kill-new "second")"#);
    h.keys("C-c y d");
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"first\")");
    assert!(!h.text().contains("second"));
}

#[test]
fn what_is_copied_while_the_ring_is_shown_does_not_move_the_entries() {
    let mut h = Harness::new(60, 14);
    FakeClipboard::for_editor(&mut h);
    h.eval(r#"(kill-new "first") (kill-new "second")"#);
    h.keys("C-c y");
    // Another program copies: it is the newest entry of the ring, and the
    // buffer still shows the ring as it was.
    h.session
        .editor_mut()
        .clipboard_copied(Some("theirs".to_owned()));
    // `d` takes the entry that point is on, which is "second".
    h.keys("d");
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"theirs\" \"first\")");
    // And the buffer is drawn anew, with the copy in it.
    assert!(h.text().contains("theirs"));
    // `RET` inserts the entry that is shown under point, "theirs", though
    // it is the second of the ring by now.
    h.session
        .editor_mut()
        .clipboard_copied(Some("more".to_owned()));
    h.keys("RET");
    assert_eq!(h.text(), "theirs");
}

#[test]
fn a_long_entry_is_cut_in_the_view_and_whole_when_inserted() {
    let mut h = Harness::new(60, 20);
    let long = (1..=20)
        .map(|n| format!("line{n}"))
        .collect::<Vec<_>>()
        .join("\n");
    h.eval(&format!("(kill-new {long:?})"));
    h.keys("C-c y");
    let text = h.text();
    assert!(text.contains("line8") && !text.contains("line9"), "{text}");
    assert!(text.contains("[12 more lines]"));
    h.keys("RET");
    assert_eq!(h.text(), long);
}

#[test]
fn the_lines_left_out_are_counted_as_lines() {
    let mut h = Harness::new(60, 30);
    let lines = |count: usize| "line\n".repeat(count);
    // As many lines as are shown, the last one ended: nothing is left out.
    h.eval(&format!("(kill-new {:?})", lines(8)));
    h.keys("C-c y");
    assert!(!h.text().contains("more line"), "{}", h.text());
    h.eval(&format!("(kill-new {:?})", lines(9)));
    h.keys("g");
    assert!(h.text().contains("[1 more line]"), "{}", h.text());
}

#[test]
fn the_commands_of_the_ring_s_buffer_are_for_that_buffer() {
    let mut h = Harness::new(60, 14);
    h.eval(r#"(kill-new "first")"#);
    h.keys("M-x");
    h.type_text("kill-ring-delete");
    h.keys("RET");
    assert!(
        h.echo().contains("for the buffer that shows"),
        "{}",
        h.echo()
    );
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"first\")");

    // The buffer it was shown from is gone: nothing is inserted anywhere.
    h.eval(r#"(switch-to-buffer "notes")"#);
    h.keys("C-c y");
    h.eval(r#"(kill-buffer "notes")"#);
    h.keys("RET");
    assert!(h.echo().contains("is gone"), "{}", h.echo());
    assert_eq!(h.eval("(member \"notes\" (buffer-list))"), "#f");
}

#[test]
fn of_a_text_that_is_on_the_ring_twice_the_entry_at_point_is_taken_off() {
    let mut h = Harness::new(60, 20);
    FakeClipboard::for_editor(&mut h);
    h.eval(r#"(kill-new "a") (kill-new "b") (kill-new "a")"#);
    // On the third entry, the older "a".
    h.keys("C-c y n n d");
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"a\" \"b\")");

    // And with a copy made elsewhere since the ring was shown.
    h.eval(r#"(kill-new "b")"#);
    h.keys("q C-c y");
    h.session
        .editor_mut()
        .clipboard_copied(Some("a".to_owned()));
    // The ring is a b a b; the buffer shows b a b, and point is on its
    // first, the newer "b".
    h.keys("d");
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"a\" \"a\" \"b\")");
}

/// Runs a command by its name, as `M-x` does.
fn by_name(h: &mut Harness, name: &str) {
    h.keys("M-x");
    h.type_text(name);
    h.keys("RET");
}

#[test]
fn a_command_that_is_named_is_the_command_that_the_next_one_follows() {
    // The kill after `M-x append-next-kill` adds to the entry before it,
    // though point moved in between.
    let mut h = Harness::new(60, 14);
    h.type_text("alpha beta");
    h.keys("C-a M-d C-e");
    by_name(&mut h, "append-next-kill");
    h.keys("M-DEL");
    // A kill backwards goes in front of what is there.
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"betaalpha\")");

    // A kill that is named adds to the kill before `M-x`, as one that
    // is run by a key does.
    let mut h = Harness::new(60, 14);
    h.type_text("one two three");
    h.keys("C-a M-d");
    by_name(&mut h, "kill-word");
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"one two\")");
    assert_eq!(h.text(), " three");

    // `M-x yank-pop` after a yank puts the entry before in its place.
    let mut h = Harness::new(60, 14);
    h.eval(r#"(begin (kill-new "older") (kill-new "newer"))"#);
    h.keys("C-y");
    assert_eq!(h.text(), "newer");
    by_name(&mut h, "yank-pop");
    assert_eq!(h.text(), "older");

    // And `M-y` after `M-x yank` does, with no question about which.
    let mut h = Harness::new(60, 14);
    h.eval(r#"(begin (kill-new "older") (kill-new "newer"))"#);
    by_name(&mut h, "yank");
    assert_eq!(h.text(), "newer");
    h.keys("M-y");
    assert_eq!(h.prompt(), "", "nothing is asked");
    assert_eq!(h.text(), "older");
}
