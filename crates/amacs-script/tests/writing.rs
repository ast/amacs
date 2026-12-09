//! `writing-mode`: the text as a column in the middle of the window. The
//! margin is laid out in `crates/amacs-core/src/redisplay.rs`, the mode and
//! what goes with it are in `runtime/lib/writing.scm`.

mod common;

use common::Harness;

const PROSE: &str =
    "the quick brown fox jumps over the lazy dog and then it runs far away from here";

/// An editor with a buffer of text in a mode of writing, point at the start.
fn setup(cols: u16, width: i64) -> Harness {
    let mut h = Harness::new(cols, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.paste(PROSE);
    h.eval(&format!(
        "(set-option! 'writing-width {width}) (enable-mode! 'writing-mode)"
    ));
    h.keys("M-<");
    h
}

#[test]
fn text_is_a_centered_column_broken_between_words() {
    let h = setup(80, 30);
    // 25 columns of margin on each side, rows no wider than the column.
    assert_eq!(
        h.screen.row(0),
        format!("{}the quick brown fox jumps", " ".repeat(25))
    );
    assert_eq!(
        h.screen.row(1),
        format!("{}over the lazy dog and then", " ".repeat(25))
    );
    assert_eq!(h.screen.cursor(), Some((0, 25)));
    // The text is as it was.
    assert_eq!(h.text(), PROSE);
}

#[test]
fn a_window_narrower_than_the_column_is_all_text() {
    let h = setup(20, 30);
    assert!(
        h.screen.row(0).starts_with("the quick brown"),
        "{}",
        h.screen.row(0)
    );
    assert_eq!(h.screen.cursor(), Some((0, 0)));
}

#[test]
fn turning_the_mode_off_gives_the_window_back() {
    let mut h = setup(80, 30);
    h.eval("(disable-mode! 'writing-mode)");
    h.keys("M-<");
    assert!(
        h.screen
            .row(0)
            .starts_with("the quick brown fox jumps over the lazy dog")
    );
}

#[test]
fn typing_in_the_column_keeps_point_on_its_cell() {
    let mut h = setup(80, 30);
    h.keys("M-f M-f");
    assert_eq!(h.screen.cursor(), Some((0, 25 + 9)));
}

#[test]
fn typewriter_keeps_point_on_the_middle_row() {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.paste(&"word word word\n".repeat(60));
    h.eval("(set-option! 'writing-width 30) (set-option! 'writing-typewriter #t) (enable-mode! 'writing-mode)");
    h.keys("M-<");
    h.keys("C-n C-n C-n C-n C-n C-n C-n C-n");
    let (row, _) = h.screen.cursor().unwrap();
    assert_eq!(row, 5);
}

#[test]
fn prose_helpers_curl_quotes_and_dashes_and_count_words() {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.eval("(set-option! 'writing-prose-helpers #t) (enable-mode! 'writing-mode)");
    h.type_text("He said \"it's -- fine\"");
    assert_eq!(h.text(), "He said “it’s — fine”");
    assert!(h.mode_line().contains("5 words"), "{}", h.mode_line());
}
