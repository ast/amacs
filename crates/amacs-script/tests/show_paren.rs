//! `show-paren-mode`: the bracket at point and its partner are marked, in
//! `crates/amacs-core/src/decorate.rs`.

mod common;

use common::Harness;

fn with_text(text: &str) -> Harness {
    let mut h = Harness::new(40, 8);
    h.eval(&format!("(insert {text:?}) (goto-char 0)"));
    h.redisplay();
    h
}

/// The columns of the first row that have a face.
fn columns(h: &Harness, face: &str, width: usize) -> Vec<usize> {
    let wanted = h.face(face);
    (0..width)
        .filter(|col| h.screen.face_at(0, *col) == wanted)
        .collect()
}

fn at(h: &mut Harness, pos: usize) {
    h.eval(&format!("(goto-char {pos})"));
    h.redisplay();
}

#[test]
fn the_bracket_at_point_and_its_partner_are_marked() {
    let mut h = with_text("f(a, [b]) {c}");
    assert_eq!(h.eval("(minor-mode-enabled? 'show-paren-mode)"), "#t");
    // Point on an opening bracket.
    at(&mut h, 1);
    assert_eq!(columns(&h, "show-paren-match", 13), [1, 8]);
    // Point after a closing bracket.
    at(&mut h, 9);
    assert_eq!(columns(&h, "show-paren-match", 13), [1, 8]);
    at(&mut h, 8);
    assert_eq!(columns(&h, "show-paren-match", 13), [5, 7]);
    // The closing bracket before point comes before the opening one at it.
    h.eval("(goto-char (point-max)) (insert \"()\")");
    at(&mut h, 13);
    assert_eq!(columns(&h, "show-paren-match", 15), [10, 12]);
    // Nowhere near a bracket, nothing is marked.
    at(&mut h, 3);
    assert_eq!(columns(&h, "show-paren-match", 15), Vec::<usize>::new());
    // Nor when the mode is off.
    h.eval("(disable-mode! 'show-paren-mode)");
    at(&mut h, 1);
    assert_eq!(columns(&h, "show-paren-match", 15), Vec::<usize>::new());
}

#[test]
fn brackets_that_do_not_fit_are_marked_as_such() {
    let mut h = with_text("(a] (b");
    at(&mut h, 0);
    assert_eq!(columns(&h, "show-paren-mismatch", 6), [0, 2]);
    assert_eq!(columns(&h, "show-paren-match", 6), Vec::<usize>::new());
    // An opening bracket that nothing closes.
    at(&mut h, 4);
    assert_eq!(columns(&h, "show-paren-mismatch", 6), [4]);
    // A closing bracket that nothing opened.
    let mut h = with_text("a) b");
    at(&mut h, 2);
    assert_eq!(columns(&h, "show-paren-mismatch", 4), [1]);
}

#[test]
fn brackets_in_strings_and_comments_are_text() {
    let mut h = Harness::new(40, 8);
    h.eval("(switch-to-buffer \"a.rs\") (rust-mode)");
    h.eval("(insert \"f(\\\")\\\", x) // (y)\") (goto-char 0)");
    // The bracket of the code pairs with the one after the string.
    at(&mut h, 1);
    assert_eq!(columns(&h, "show-paren-match", 20), [1, 8]);
    // The one in the string, and those in the comment, pair with nothing.
    at(&mut h, 4);
    assert_eq!(columns(&h, "show-paren-match", 20), Vec::<usize>::new());
    assert_eq!(columns(&h, "show-paren-mismatch", 20), Vec::<usize>::new());
    at(&mut h, 13);
    assert_eq!(columns(&h, "show-paren-match", 20), Vec::<usize>::new());
}

#[test]
fn only_the_selected_window_marks_its_brackets() {
    let mut h = with_text("(a (b) c)");
    at(&mut h, 0);
    h.keys("C-x 2 C-x o");
    at(&mut h, 3);
    // The other window, above, shows no mark of its own point.
    assert_eq!(columns(&h, "show-paren-match", 9), Vec::<usize>::new());
    h.keys("C-x 1");
    at(&mut h, 3);
    assert_eq!(columns(&h, "show-paren-match", 9), [3, 5]);
}

/// Not a check: prints what a frame costs at a bracket in a long file,
/// with a syntax tree and without, to look at with `--nocapture`.
#[test]
fn timing_in_a_long_file() {
    for (name, mode) in [("big.rs", "(rust-mode)"), ("big.txt", "")] {
        let mut h = Harness::new(100, 30);
        h.eval(&format!("(switch-to-buffer {name:?}) {mode}"));
        h.paste(&"fn f(a: u8) { g(1, [2, 3]); }\n".repeat(20_000));
        h.eval("(goto-char (+ 4 (* 30 10000)))");
        h.redisplay();
        assert_eq!(columns(&h, "show-paren-match", 40).len(), 2, "{name}");
        for state in ["on", "off"] {
            if state == "off" {
                h.eval("(disable-mode! 'show-paren-mode)");
            }
            let start = std::time::Instant::now();
            for step in 0..40 {
                h.eval(if step % 2 == 0 {
                    "(goto-char (+ (point) 30))"
                } else {
                    "(goto-char (- (point) 30))"
                });
                h.redisplay();
            }
            eprintln!(
                "{name}, show-paren {state}: {:?} a frame",
                start.elapsed() / 40
            );
        }
    }
}

#[test]
fn a_partner_far_away_is_found_by_the_syntax_tree_only() {
    let body = "    g(1);\n".repeat(2000);
    let text = format!("fn f() {{\n{body}}}\n");
    let open = 7;
    let close = text.len() - 2;
    // With a tree, the partner is known however far it is.
    let mut h = Harness::new(40, 8);
    h.eval("(switch-to-buffer \"far.rs\") (rust-mode)");
    h.paste(&text);
    h.wait_until(|h| h.eval("(pair? (syntax-nodes-at 3))") == "#t");
    at(&mut h, open);
    assert_eq!(columns(&h, "show-paren-match", 10), [7]);
    assert_eq!(
        h.session.editor().buffer().syntax_bracket_partner(open),
        Some(close)
    );
    // Without one, it is too far to read: nothing is marked, and nothing
    // is called wrong.
    let mut h = Harness::new(40, 8);
    h.paste(&text);
    at(&mut h, open);
    assert_eq!(columns(&h, "show-paren-match", 10), Vec::<usize>::new());
    assert_eq!(columns(&h, "show-paren-mismatch", 10), Vec::<usize>::new());
}

#[test]
fn the_line_of_a_bracket_that_is_out_of_sight_is_said() {
    let body = "    g(1);\n".repeat(30);
    let mut h = Harness::new(60, 10);
    h.eval("(switch-to-buffer \"far.rs\") (rust-mode)");
    h.paste(&format!(
        "fn far(a: u8) {{\n{body}}}\n\nfn brace()\n{{\n{body}}}\n"
    ));
    h.wait_until(|h| h.eval("(pair? (syntax-nodes-at 3))") == "#t");
    // After the bracket that closes the first function, whose start is
    // above the window.
    h.eval("(goto-char (string-search (buffer-string) \"}\"))");
    h.keys("C-f");
    assert_eq!(h.echo(), "Matches fn far(a: u8) {");
    // The next command says nothing of it.
    h.keys("C-f");
    assert_eq!(h.echo(), "");
    // A bracket alone on its line is said with the line before it.
    h.keys("M-> C-b");
    assert_eq!(h.echo(), "Matches fn brace() {");
    // A partner in sight is marked and not said.
    h.eval("(goto-char (string-search (buffer-string) \"g(1)\"))");
    h.keys("C-f C-f C-f C-f");
    assert_eq!(h.echo(), "");
    assert_eq!(columns(&h, "show-paren-match", 12).len(), 2);
    // What a command says itself stays.
    h.eval("(define-command (say) \"Say.\" (goto-char (+ 1 (string-search (buffer-string) \"}\"))) (message \"said\"))");
    h.keys("M-x").type_text("say").keys("RET");
    assert_eq!(h.echo(), "said");
    // And nothing is said with the mode off.
    h.eval("(disable-mode! 'show-paren-mode)");
    h.keys("C-b C-f");
    assert_eq!(h.echo(), "");
}
