//! Browsing the kill ring: `runtime/lib/kill-ring.scm`.

mod common;

use common::Harness;

#[test]
fn the_kill_ring_is_shown_in_full_and_an_entry_is_inserted() {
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
fn an_entry_can_be_taken_off_the_ring() {
    let mut h = Harness::new(60, 14);
    h.eval(r#"(kill-new "first") (kill-new "second")"#);
    h.keys("C-c y d");
    assert_eq!(h.eval("(kill-ring-entries)"), "(\"first\")");
    assert!(!h.text().contains("second"));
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
