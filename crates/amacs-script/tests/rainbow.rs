//! `rainbow-delimiters-mode`: brackets in the colours of their depths, in
//! `crates/amacs-core/src/decorate.rs`.

mod common;

use common::Harness;

/// The depth whose face each column of a row has, or 0 for none of them.
/// The first depth is left out where it looks as text does.
fn depths(h: &Harness, row: usize, width: usize) -> Vec<usize> {
    let faces: Vec<_> = (1..=9)
        .map(|depth| h.face(&format!("rainbow-delimiters-depth-{depth}")))
        .collect();
    (0..width)
        .map(|col| {
            let face = h.screen.face_at(row, col);
            faces
                .iter()
                .position(|known| known.fg == face.fg)
                .map_or(0, |index| index + 1)
        })
        .collect()
}

/// The depths of the brackets of a row, in order.
fn brackets(h: &Harness, row: usize) -> Vec<usize> {
    let text = h.screen.row(row);
    let all = depths(h, row, text.chars().count());
    text.chars()
        .zip(all)
        .filter(|(c, _)| "()[]{}".contains(*c))
        .map(|(_, depth)| depth)
        .collect()
}

fn rust(text: &str) -> Harness {
    let mut h = Harness::new(60, 10);
    h.eval("(switch-to-buffer \"a.rs\") (rust-mode) (disable-mode! 'show-paren-mode)");
    h.paste(text);
    h.wait_until(|h| h.eval("(pair? (syntax-nodes-at 1))") == "#t");
    h.eval("(enable-mode! 'rainbow-delimiters-mode) (goto-char (point-max))");
    h.redisplay();
    h
}

#[test]
fn brackets_have_the_colours_of_their_depths() {
    let h = rust("fn f(a: [u8; 2]) { g(h(1), \"(\"); } // (x\n");
    //            (  [     ] ) { (  ( )   "("  ) }
    assert_eq!(brackets(&h, 0)[..8], [1, 2, 2, 1, 1, 2, 3, 3]);
    assert_eq!(brackets(&h, 0)[9..11], [2, 1]);
    // The brackets in the string and in the comment have no colour of a
    // depth beyond the first, whatever is around them.
    let row = h.screen.row(0);
    let quote = row.find("\"(\"").unwrap() + 1;
    assert!(depths(&h, 0, 60)[quote] <= 1, "{row}");
}

#[test]
fn the_depth_is_known_where_the_window_starts_within_brackets() {
    let inner = "        g([1]);\n".repeat(30);
    let mut h = rust(&format!("mod m {{\n    fn f() {{\n{inner}    }}\n}}\n"));
    // The window shows the end: lines of the body, then the two brackets
    // that close the function and the module.
    h.eval("(goto-char (point-max))");
    h.keys("C-l");
    let rows: Vec<String> = (0..8).map(|row| h.screen.row(row)).collect();
    let body = rows.iter().position(|row| row.contains("g([1]);")).unwrap();
    assert_eq!(brackets(&h, body), [3, 4, 4, 3], "{rows:?}");
    let last = rows.iter().rposition(|row| row.trim() == "}").unwrap();
    assert_eq!(brackets(&h, last), [1], "{rows:?}");
    assert_eq!(brackets(&h, last - 1), [2], "{rows:?}");
    // With the mode off, no bracket has such a colour.
    h.eval("(disable-mode! 'rainbow-delimiters-mode)");
    h.redisplay();
    assert_eq!(brackets(&h, body).iter().filter(|d| **d > 1).count(), 0);
}

#[test]
fn text_without_a_grammar_is_read_for_its_brackets() {
    let mut h = Harness::new(60, 10);
    h.eval("(disable-mode! 'show-paren-mode) (enable-mode! 'rainbow-delimiters-mode)");
    h.paste("(a [b {c} d] e) (f)\n");
    h.redisplay();
    assert_eq!(brackets(&h, 0), [1, 2, 3, 3, 2, 1, 1, 1]);
    // After nine depths the colours start again.
    h.eval("(erase-buffer) (insert \"((((((((((x))))))))))\")");
    h.redisplay();
    let found = brackets(&h, 0);
    assert_eq!(found[..10], [1, 2, 3, 4, 5, 6, 7, 8, 9, 1]);
    assert_eq!(found[10..], [1, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
}

#[test]
fn the_bracket_at_point_is_still_marked() {
    let mut h = rust("fn f() { g(1) }\n");
    h.eval("(enable-mode! 'show-paren-mode) (goto-char 13)");
    h.redisplay();
    let wanted = h.face("show-paren-match");
    assert_eq!(h.screen.face_at(0, 10).bg, wanted.bg);
    assert_eq!(h.screen.face_at(0, 12).bg, wanted.bg);
}

/// Not a check: prints what a frame costs in a long file, to look at
/// with `--nocapture`.
#[test]
fn timing_in_a_long_file() {
    for (name, mode) in [("big.rs", "(rust-mode)"), ("big.txt", "")] {
        let mut h = Harness::new(100, 30);
        h.eval(&format!("(switch-to-buffer {name:?}) {mode}"));
        h.paste(&"fn f(a: u8) { g(1, [2, 3]); }\n".repeat(20_000));
        h.eval("(goto-char (* 30 10000))");
        h.redisplay();
        for state in ["off", "on"] {
            if state == "on" {
                h.eval("(enable-mode! 'rainbow-delimiters-mode)");
            }
            let start = std::time::Instant::now();
            for step in 0..40 {
                h.eval(if step % 2 == 0 {
                    "(goto-char (+ (point) 3000))"
                } else {
                    "(goto-char (- (point) 3000))"
                });
                h.redisplay();
            }
            eprintln!(
                "{name}, rainbow {state}: {:?} a frame",
                start.elapsed() / 40
            );
        }
    }
}
