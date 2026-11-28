//! Narrowing: a buffer seen, searched and changed only in a part of its
//! text, by `narrow-to-region` and its kin in `runtime/lib/simple.scm` and
//! `runtime/lib/outline.scm`.

mod common;

use common::Harness;

fn with_text(text: &str) -> Harness {
    let mut h = Harness::new(60, 10);
    h.eval(&format!("(insert {text:?}) (goto-char 0)"));
    h
}

fn text(h: &mut Harness) -> String {
    let shown = h.eval("(buffer-string)");
    serde_json::from_str(&shown).unwrap_or(shown)
}

#[test]
fn only_the_narrowed_part_is_shown_and_moved_in() {
    let mut h = with_text("one\ntwo\nthree\nfour\n");
    h.keys("C-n C-SPC C-n C-n C-x n n");
    assert_eq!(
        h.eval("(list (point-min) (point-max) (buffer-narrowed?))"),
        "(4 14 #t)"
    );
    assert_eq!(h.eval("(region-active?)"), "#f");
    assert_eq!(h.screen.row(0), "two");
    assert_eq!(h.screen.row(1), "three");
    assert_eq!(h.screen.row(2), "");
    assert!(h.mode_line().contains("Narrow"), "{}", h.mode_line());
    h.keys("M->");
    assert_eq!(h.eval("(point)"), "14");
    h.keys("C-n");
    assert_eq!(h.eval("(point)"), "14");
    h.keys("M-<");
    assert_eq!(h.eval("(point)"), "4");
    h.keys("C-p C-b");
    assert_eq!(h.eval("(point)"), "4");
    // goto-char brings a place outside to the nearest end; buffer-string
    // is still the whole text, so that places in it are places in the
    // buffer.
    h.eval("(goto-char 18)");
    assert_eq!(h.eval("(point)"), "14");
    h.eval("(goto-char 0)");
    assert_eq!(h.eval("(point)"), "4");
    assert_eq!(text(&mut h), "one\ntwo\nthree\nfour\n");
    assert_eq!(h.eval("(buffer-size)"), "19");
    h.keys("C-x n w");
    assert_eq!(
        h.eval("(list (point-min) (point-max) (buffer-narrowed?))"),
        "(0 19 #f)"
    );
    // The window stays where it was, as in Emacs, and the text above can
    // be gone to.
    h.keys("M-<");
    assert_eq!(h.screen.row(0), "one");
    assert!(!h.mode_line().contains("Narrow"), "{}", h.mode_line());
}

#[test]
fn text_outside_is_not_changed() {
    let mut h = with_text("one\ntwo\nthree\n");
    h.eval("(narrow-to-region 4 8)");
    h.keys("M-> C-d");
    assert!(
        h.echo().contains("End of the narrowed part"),
        "{}",
        h.echo()
    );
    h.keys("M-< DEL");
    assert_eq!(text(&mut h), "one\ntwo\nthree\n");
    // What is typed at the end goes into the narrowed part, which grows.
    h.keys("M->").type_text("more\n");
    assert_eq!(h.eval("(list (point-min) (point-max))"), "(4 13)");
    assert_eq!(text(&mut h), "one\ntwo\nmore\nthree\n");
    // Killing the whole part leaves the rest; undo brings it back.
    h.keys("M-< C-SPC M-> C-w");
    assert_eq!(text(&mut h), "one\nthree\n");
    assert_eq!(h.eval("(list (point-min) (point-max))"), "(4 4)");
    h.keys("C-/");
    assert_eq!(text(&mut h), "one\ntwo\nmore\nthree\n");
    // Edits before the part move it.
    h.eval("(%widen) (narrow-to-region 4 8) (save-restriction (%widen) (goto-char 0) (insert \"zero\\n\"))");
    assert_eq!(
        h.eval("(list (point-min) (point-max) (buffer-narrowed?))"),
        "(9 13 #t)"
    );
    assert_eq!(
        h.eval("(buffer-substring (point-min) (point-max))"),
        "\"two\\n\""
    );
}

#[test]
fn search_and_replace_keep_to_the_narrowed_part() {
    let mut h = with_text("cat\ncat dog\ncat\n");
    h.eval("(narrow-to-region 4 12)");
    h.keys("C-s").type_text("cat");
    assert!(h.prompt().contains("1/1"), "{}", h.prompt());
    h.keys("C-g M-<");
    h.keys("M-%")
        .type_text("cat")
        .keys("RET")
        .type_text("cow")
        .keys("RET !");
    assert!(h.echo().contains("Replaced 1"), "{}", h.echo());
    assert_eq!(text(&mut h), "cat\ncow dog\ncat\n");
}

#[test]
fn save_restriction_puts_back_what_was() {
    let mut h = with_text("one\ntwo\nthree\n");
    h.eval("(save-restriction (narrow-to-region 0 3) (insert \"x\"))");
    assert_eq!(h.eval("(buffer-narrowed?)"), "#f");
    h.eval("(narrow-to-region 5 9)");
    h.eval("(save-restriction (%widen) (goto-char (point-max)) (insert \"end\"))");
    assert_eq!(h.eval("(list (point-min) (point-max))"), "(5 9)");
    // Also when the body fails.
    let failed = h.session.eval("(save-restriction (%widen) (error \"no\"))");
    assert!(failed.is_err());
    assert_eq!(h.eval("(list (point-min) (point-max))"), "(5 9)");
}

#[test]
fn a_subtree_is_narrowed_to() {
    let mut h = Harness::new(40, 10);
    h.eval(r#"(switch-to-buffer "notes.md") (markdown-mode)"#);
    h.paste("intro\n# One\none\n## Sub\nsub\n# Two\ntwo\n");
    h.eval("(goto-char (string-search (buffer-string) \"sub\\n\"))");
    h.keys("C-x n s");
    assert_eq!(
        h.eval("(buffer-substring (point-min) (point-max))"),
        "\"## Sub\\nsub\\n\""
    );
    assert_eq!(h.screen.row(0), "## Sub");
    // Headings outside are not gone to.
    h.keys("C-c C-n");
    assert_eq!(h.eval("(map caddr (outline-headings))"), "(\"Sub\")");
    h.keys("C-x n w C-x n s");
    assert_eq!(h.screen.row(0), "## Sub");
}

#[test]
fn a_definition_is_narrowed_to_and_moved_over() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    std::fs::write(
        &file,
        "fn one() {\n    1\n}\n\nimpl S {\n    fn two() {\n        2\n    }\n}\n",
    )
    .unwrap();
    let mut h = Harness::new(40, 12);
    h.eval(&format!("(find-file {:?})", file.display().to_string()));
    h.wait_until(|h| h.eval("(pair? (syntax-nodes-at 1))") == "#t");
    h.eval("(goto-char (string-search (buffer-string) \"2\"))");
    h.keys("C-M-a");
    assert_eq!(
        h.eval("(buffer-substring (point) (line-end-position))"),
        "\"fn two() {\""
    );
    h.keys("C-x n d");
    assert_eq!(
        h.eval("(buffer-substring (point-min) (point-max))"),
        "\"fn two() {\\n        2\\n    }\""
    );
    h.keys("C-x n w M-< C-M-e");
    assert_eq!(h.eval("(point)"), "18");
    h.keys("C-M-h");
    assert_eq!(
        h.eval("(list (point) (mark) (region-active?))"),
        "(0 18 #t)"
    );
}

#[test]
fn scrolling_stops_at_the_ends_of_the_narrowed_part() {
    let lines: String = (1..=60).map(|n| format!("line {n}\n")).collect();
    let mut h = with_text(&lines);
    h.eval("(narrow-to-region (string-search (buffer-string) \"line 20\") (string-search (buffer-string) \"line 41\"))");
    h.keys("M->");
    assert_eq!(h.eval("(line-number-at-pos)"), "41");
    h.keys("M-v M-v M-v M-v");
    assert_eq!(h.screen.row(0), "line 20");
    h.keys("C-v C-v C-v C-v C-v");
    let shown: Vec<String> = (0..8).map(|row| h.screen.row(row)).collect();
    assert!(
        !shown.iter().any(|row| row.starts_with("line")),
        "{shown:?}"
    );
    h.keys("M-v");
    let shown: Vec<String> = (0..8).map(|row| h.screen.row(row)).collect();
    assert!(shown.contains(&"line 40".to_owned()), "{shown:?}");
    assert!(!shown.contains(&"line 41".to_owned()), "{shown:?}");
    h.keys("M-< C-l");
    let shown: Vec<String> = (0..8).map(|row| h.screen.row(row)).collect();
    assert_eq!(shown[0], "line 20", "{shown:?}");
}

#[test]
fn undo_does_not_reach_outside_the_narrowed_part() {
    let mut h = with_text("one\ntwo\nthree\n");
    h.keys("X");
    h.eval("(narrow-to-region 5 9)");
    h.keys("M-<").type_text("ab");
    h.keys("C-/");
    assert_eq!(text(&mut h), "Xone\ntwo\nthree\n");
    // The next change to undo is outside: it stays, and is said.
    h.keys("C-/");
    assert!(
        h.echo().contains("outside the narrowed part"),
        "{}",
        h.echo()
    );
    assert_eq!(text(&mut h), "Xone\ntwo\nthree\n");
    // Widened, it is undone.
    h.keys("C-x n w C-/");
    assert_eq!(text(&mut h), "one\ntwo\nthree\n");
}

#[test]
fn a_statement_or_a_name_of_a_type_is_no_definition() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    let source = "fn one(x: String) -> u8 {\n    let y = 1;\n    println!(\"{x}\");\n    y\n}\n";
    std::fs::write(&file, source).unwrap();
    let mut h = Harness::new(60, 12);
    h.eval(&format!("(find-file {:?})", file.display().to_string()));
    h.wait_until(|h| h.eval("(pair? (syntax-nodes-at 1))") == "#t");
    let whole = format!("(0 {})", source.len() - 1);
    for place in ["String", "let y", "println", "    y"] {
        assert_eq!(
            h.eval(&format!(
                "(definition-at (string-search (buffer-string) {place:?}))"
            )),
            whole,
            "{place}"
        );
    }
}
