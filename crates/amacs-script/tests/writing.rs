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
fn point_is_drawn_in_the_column_and_a_press_in_the_margin_goes_to_its_line() {
    let mut h = setup(80, 30);
    h.keys("M-f M-f");
    assert_eq!(h.screen.cursor(), Some((0, 25 + 9)));
    h.type_text("!");
    assert_eq!(h.screen.cursor(), Some((0, 25 + 10)));
    assert!(h.screen.row(0).contains("the quick! brown"));
    // In the margin to the left of the second row of the column: the
    // start of that row, not a place counted from the edge of the window.
    h.press("<mouse-1>", 3, 1);
    assert_eq!(h.eval("(= (point) (line-beginning-position))"), "#f");
    assert_eq!(h.screen.cursor(), Some((1, 25)));
}

#[test]
fn a_column_has_no_line_numbers_and_any_mode_can_have_one() {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(switch-to-buffer "notes.txt")"#);
    h.paste(PROSE);
    h.eval("(set-local! 'line-numbers #t)");
    h.keys("M-<");
    assert!(h.screen.row(0).trim_start().starts_with("1 the quick"));
    // The column is an option of the buffer, which writing-mode sets and
    // which is not the mode's alone.
    h.eval("(set-local! 'body-width 20)");
    assert!(
        h.screen
            .row(0)
            .starts_with(&format!("{:20}the quick brown", "")),
        "{}",
        h.screen.row(0)
    );
    h.eval("(set-local! 'body-width #f)");
    assert!(h.screen.row(0).trim_start().starts_with("1 the quick"));
    // What is no width is said, and changes nothing.
    assert!(h.session.eval("(set-local! 'body-width 0)").is_err());
    assert!(h.session.eval("(set-local! 'body-width -5)").is_err());
    assert!(
        h.session
            .eval("(set-option! 'body-width \"wide\")")
            .is_err()
    );
}

#[test]
fn two_windows_on_one_buffer_each_have_the_column_in_their_middle() {
    let mut h = setup(81, 20);
    h.keys("C-x 3");
    // Each window is 40 columns, and the column of 20 starts 10 in.
    let row = h.screen.row(0);
    let windows: Vec<&str> = row.split('│').collect();
    assert_eq!(windows.len(), 2, "{row}");
    for window in windows {
        assert!(window.starts_with(&format!("{:10}the quick", "")), "{row}");
    }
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
    // A command that leaves point where it is leaves the window where it
    // was scrolled to.
    h.eval("(scroll-lines 2)");
    let (scrolled, _) = h.screen.cursor().unwrap();
    assert_eq!(scrolled, 3);
    h.keys("C-g");
    assert_eq!(h.screen.cursor().unwrap().0, 3);
}

/// An editor with a buffer in which the helpers for prose are on.
fn helped() -> Harness {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.eval("(set-option! 'writing-prose-helpers #t) (enable-mode! 'writing-mode)");
    h
}

#[test]
fn prose_helpers_curl_quotes_and_dashes_and_count_words() {
    let mut h = helped();
    assert!(h.mode_line().contains("0 words"), "{}", h.mode_line());
    h.type_text("He said \"it's -- fine\"");
    assert_eq!(h.text(), "He said “it’s — fine”");
    // The words are counted when the text is left alone, not at each key.
    h.wait_until(|h| h.mode_line().contains("5 words"));
}

#[test]
fn hyphens_that_start_a_line_stay_hyphens() {
    let mut h = helped();
    // A rule, or the fence of what is before the text of a file.
    h.type_text("---");
    h.keys("RET");
    h.type_text("a--b ---");
    assert_eq!(h.text(), "---\na—b —-");
    // What a key says is typed with C-q before it.
    h.keys("RET C-q \" C-q - C-q -");
    assert_eq!(h.text(), "---\na—b —-\n\"--");
}

#[test]
fn without_the_helpers_the_keys_are_the_keys() {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.eval("(enable-mode! 'writing-mode)");
    h.type_text("\"it's\" --");
    assert_eq!(h.text(), "\"it's\" --");
    // No command of the mode stands between the key and the letter.
    assert_eq!(h.eval("(key-binding \"-\")"), "#f");
    assert_eq!(h.eval("(minor-mode-enabled? 'spell-mode)"), "#f");
    assert_eq!(h.eval("(mode-line-text)"), "#f");
    // Typed in one go, it is undone in one go.
    h.keys("C-/");
    assert_eq!(h.text(), "");
}

#[test]
fn the_helpers_take_back_what_they_turned_on_and_nothing_else() {
    let mut h = helped();
    assert_eq!(h.eval("(minor-mode-enabled? 'writing-helpers-mode)"), "#t");
    assert_eq!(h.eval("(minor-mode-enabled? 'spell-mode)"), "#t");
    h.eval("(disable-mode! 'writing-mode)");
    assert_eq!(h.eval("(minor-mode-enabled? 'writing-helpers-mode)"), "#f");
    assert_eq!(h.eval("(minor-mode-enabled? 'spell-mode)"), "#f");
    assert_eq!(h.eval("(mode-line-text)"), "#f");
    assert_eq!(h.eval("(option 'body-width)"), "#f");

    // Spelling that was on before stays on, and what other code put in
    // the mode line is left there and not written over.
    h.eval("(enable-mode! 'spell-mode) (set-mode-line-text! \"[template]\")");
    h.eval("(enable-mode! 'writing-mode)");
    h.type_text("some words");
    std::thread::sleep(std::time::Duration::from_millis(400));
    h.redisplay();
    assert_eq!(h.eval("(mode-line-text)"), "\"[template]\"");
    h.eval("(disable-mode! 'writing-mode)");
    assert_eq!(h.eval("(minor-mode-enabled? 'spell-mode)"), "#t");
    assert_eq!(h.eval("(mode-line-text)"), "\"[template]\"");

    // The helpers can be on by themselves, without the column.
    h.eval("(set-mode-line-text! #f) (enable-mode! 'writing-helpers-mode)");
    h.type_text(" \"more\"");
    assert!(h.text().ends_with("“more”"));
    assert_eq!(h.eval("(option 'body-width)"), "#f");
}

#[test]
fn words_are_counted_between_two_positions_or_in_all_of_the_buffer() {
    let mut h = Harness::new(60, 12);
    h.paste("one two  three\n\nfour");
    assert_eq!(h.eval("(word-count)"), "4");
    assert_eq!(h.eval("(word-count 0 7)"), "2");
    assert_eq!(h.eval("(word-count 7 0)"), "2", "in either order");
    assert_eq!(h.eval("(word-count 1 2)"), "1", "a part of a word is one");
    assert_eq!(h.eval("(word-count 3 4)"), "0");
    // One position is neither all of the buffer nor a range.
    let error = h.session.eval("(word-count 5)").expect_err("one end");
    assert!(error.report.contains("both ends"), "{}", error.report);
    // What cannot be reached is not counted.
    h.eval("(narrow-to-region 0 7)");
    assert_eq!(h.eval("(word-count)"), "2");
}

#[test]
fn another_major_mode_leaves_the_column_where_the_mode_is_still_on() {
    let mut h = setup(80, 30);
    h.eval("(markdown-mode)");
    assert_eq!(h.eval("(minor-mode-enabled? 'writing-mode)"), "#t");
    assert_eq!(h.eval("(option 'body-width)"), "30");
    assert!(h.screen.row(0).starts_with(&format!("{:25}the quick", "")));
}

#[test]
fn turning_the_mode_off_gives_back_the_column_that_holds_everywhere() {
    let mut h = Harness::new(80, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.paste(PROSE);
    h.eval("(set-option! 'body-width 50)");
    h.eval("(set-option! 'writing-width 30) (enable-mode! 'writing-mode)");
    assert_eq!(h.eval("(option 'body-width)"), "30");
    h.eval("(disable-mode! 'writing-mode)");
    assert_eq!(h.eval("(option 'body-width)"), "50");
    h.eval("(set-option! 'body-width #f)");
    assert_eq!(h.eval("(option 'body-width)"), "#f");
}

#[test]
fn a_width_that_is_none_is_said_and_the_mode_stays_off() {
    let mut h = Harness::new(80, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    for width in ["0", "\"wide\"", "20000"] {
        h.eval(&format!("(set-option! 'writing-width {width})"));
        let error = h
            .session
            .eval("(enable-mode! 'writing-mode)")
            .expect_err(width);
        assert!(
            error
                .report
                .contains("writing-width is not a number of columns"),
            "{}",
            error.report
        );
        assert_eq!(h.eval("(minor-mode-enabled? 'writing-mode)"), "#f");
        assert_eq!(h.eval("(option 'body-width)"), "#f");
    }
}

#[test]
fn with_the_typewriter_a_window_can_be_scrolled_as_far_as_one_likes() {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.paste(&"word word word\n".repeat(200));
    h.eval("(set-option! 'writing-width 30) (set-option! 'writing-typewriter #t) (enable-mode! 'writing-mode)");
    h.keys("M-<");
    h.keys("C-n C-n C-n C-n C-n C-n C-n C-n");
    let start = |h: &mut Harness| {
        h.eval("(line-number-at-pos (window-start))")
            .parse::<i64>()
            .unwrap()
    };
    // Each page scrolls the window by as much, though point has to come
    // along to stay in it: it is not brought back to the middle.
    let top = start(&mut h);
    h.keys("C-v");
    let page = start(&mut h) - top;
    assert!(page > 3, "a page is some lines: {page}");
    for pages in 2..=4 {
        h.keys("C-v");
        assert_eq!(start(&mut h), top + pages * page, "after {pages} pages");
    }
    // A command that moves point in the text brings it to the middle again.
    h.keys("C-n");
    assert_eq!(h.screen.cursor().unwrap().0, 5);
}

#[test]
fn the_words_of_a_buffer_are_counted_though_another_buffer_is_the_current_one() {
    let mut h = helped();
    h.type_text("one two three");
    // Before the words are counted, another buffer is switched to.
    h.eval(r#"(switch-to-buffer "elsewhere")"#);
    h.wait_until(|h| {
        h.eval(r#"(with-current-buffer "essay.txt" (mode-line-text))"#) == "\"3 words\""
    });
    assert_eq!(h.eval("(mode-line-text)"), "#f", "and not in this one");
}

#[test]
fn hyphens_stay_where_they_are_not_prose() {
    let mut h = helped();
    for (typed, text) in [
        ("|---|---|", "|---|---|"),
        ("<!-- note -->", "<!-- note -->"),
        ("`--flag`", "`--flag`"),
        ("  ---", "  ---"),
        ("a -- b", "a — b"),
        ("well--then", "well—then"),
    ] {
        h.eval("(delete-region (point-min) (point-max))");
        h.type_text(typed);
        assert_eq!(h.text(), text, "typing {typed}");
    }
    // A prefix argument is for the key as it is.
    h.eval("(delete-region (point-min) (point-max))");
    h.keys("C-u 3 - C-u 2 \"");
    assert_eq!(h.text(), "---\"\"");
}

#[test]
fn what_is_turned_on_again_by_hand_is_not_taken_back() {
    // The helpers, which writing-mode turned on, turned off and on by hand.
    let mut h = helped();
    h.eval("(disable-mode! 'writing-helpers-mode) (enable-mode! 'writing-helpers-mode)");
    h.eval("(disable-mode! 'writing-mode)");
    assert_eq!(h.eval("(minor-mode-enabled? 'writing-helpers-mode)"), "#t");
    // The spelling, which the helpers turned on, likewise.
    h.eval("(disable-mode! 'spell-mode) (enable-mode! 'spell-mode)");
    h.eval("(disable-mode! 'writing-helpers-mode)");
    assert_eq!(h.eval("(minor-mode-enabled? 'spell-mode)"), "#t");
}

#[test]
fn a_count_that_could_not_be_shown_is_shown_when_the_place_is_free() {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(switch-to-buffer "essay.txt")"#);
    h.paste("some words here");
    h.eval("(set-mode-line-text! \"[template]\") (enable-mode! 'writing-helpers-mode)");
    assert_eq!(h.eval("(mode-line-text)"), "\"[template]\"");
    // The other code is done with the mode line; nothing is typed.
    h.eval("(set-mode-line-text! #f)");
    h.keys("C-f");
    h.wait_until(|h| h.eval("(mode-line-text)") == "\"3 words\"");
}
