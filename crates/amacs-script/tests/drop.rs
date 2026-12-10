//! Files dropped on the frame by another program.

mod common;

use amacs_proto::{DropKind, InputEvent};
use common::Harness;

fn drop_at(h: &mut Harness, col: u16, row: u16, paths: &[&std::path::Path]) {
    h.session.handle_event(InputEvent::Drop {
        col,
        row,
        paths: paths.iter().map(|p| p.display().to_string()).collect(),
    });
    h.redisplay();
}

#[test]
fn a_dropped_file_is_visited_in_the_window_it_is_dropped_on() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dropped.txt");
    std::fs::write(&file, "from outside\n").unwrap();
    let mut h = Harness::new(60, 10);
    drop_at(&mut h, 5, 2, &[&file]);
    assert_eq!(h.text(), "from outside\n");
    assert_eq!(h.eval("(buffer-name)"), "\"dropped.txt\"");
}

#[test]
fn files_dropped_on_a_listing_are_copied_into_its_directory() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("from"), dir.path().join("to"));
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&to).unwrap();
    let file = from.join("a.txt");
    std::fs::write(&file, "a\n").unwrap();
    let mut h = Harness::new(60, 10);
    h.eval("(set-option! 'dired-icons #f)");
    h.eval("(set-option! 'dired-confirm-drop #f)");
    h.eval(&format!("(dired-open {:?})", to.display().to_string()));
    drop_at(&mut h, 5, 3, &[&file]);
    // Until it is there whole: a file that is being copied is there, and
    // empty, before it has what it gets.
    h.wait_until(|_| std::fs::read_to_string(to.join("a.txt")).is_ok_and(|text| text == "a\n"));
    assert!(file.exists(), "dropped files are copied, not moved");
}

/// A drag of files is over a cell, or with `None` has left the frame.
fn hover(h: &mut Harness, at: Option<(u16, u16)>) {
    let at = at.map(|(col, row)| (col, row, DropKind::Files));
    h.session.handle_event(InputEvent::DropHover(at));
    h.redisplay();
}

#[test]
fn a_drag_over_a_listing_shows_where_the_files_would_go_and_leaves_no_trace() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let mut h = Harness::new(60, 12);
    h.eval("(set-option! 'dired-icons #f)");
    h.keys("C-x 2");
    let first = h.eval("(window-buffer)");
    h.keys("C-x o");
    h.eval(&format!(
        "(dired-open {:?})",
        dir.path().display().to_string()
    ));
    h.keys("C-x o");
    let before = h.eval("(selected-window)");

    // Over the listing in the lower window: it is selected and says where to.
    hover(&mut h, Some((5, 9)));
    assert_ne!(
        h.eval("(selected-window)"),
        before,
        "the window under it is selected"
    );
    assert!(h.echo().starts_with("Copy to "), "{}", h.echo());

    // Gone: the window that was selected is selected again, the echo area clear.
    hover(&mut h, None);
    assert_eq!(h.eval("(selected-window)"), before);
    assert_eq!(h.echo(), "");
    assert_eq!(h.eval("(window-buffer)"), first);
}

#[test]
fn a_drop_after_a_hover_goes_where_the_hover_showed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "a\n").unwrap();
    let to = dir.path().join("to");
    std::fs::create_dir(&to).unwrap();
    let mut h = Harness::new(60, 12);
    h.eval("(set-option! 'dired-icons #f)");
    h.eval("(set-option! 'dired-confirm-drop #f)");
    h.keys("C-x 2 C-x o");
    h.eval(&format!("(dired-open {:?})", to.display().to_string()));
    h.keys("C-x o");
    hover(&mut h, Some((5, 9)));
    drop_at(&mut h, 5, 9, &[&file]);
    h.wait_until(|_| to.join("a.txt").exists());
    assert!(to.join("a.txt").exists());
}

#[test]
fn dropped_text_is_inserted_where_it_is_dropped() {
    let mut h = Harness::new(60, 10);
    h.paste("hello world\n");
    h.session.handle_event(InputEvent::DropText {
        col: 5,
        row: 0,
        text: " big".to_owned(),
    });
    h.redisplay();
    assert_eq!(h.text(), "hello big world\n");
}

#[test]
fn a_file_is_visited_in_the_window_that_it_is_dropped_on() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dropped.txt");
    std::fs::write(&file, "from outside\n").unwrap();
    let mut h = Harness::new(60, 12);
    h.keys("C-x 2");
    let upper = h.eval("(selected-window)");
    // Dropped on the lower window, which is not the selected one.
    drop_at(&mut h, 5, 9, &[&file]);
    assert_ne!(h.eval("(selected-window)"), upper);
    assert_eq!(h.eval("(buffer-name)"), "\"dropped.txt\"");
    h.keys("C-x o");
    assert_eq!(h.eval("(buffer-name)"), "\"*scratch*\"");
}

#[test]
fn text_dragged_over_a_listing_is_not_said_to_be_copied_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(60, 12);
    h.eval("(set-option! 'dired-icons #f)");
    h.eval(&format!(
        "(dired-open {:?})",
        dir.path().display().to_string()
    ));
    h.session
        .handle_event(InputEvent::DropHover(Some((5, 3, DropKind::Text))));
    h.redisplay();
    assert_eq!(h.echo(), "");
    hover(&mut h, Some((5, 3)));
    assert!(h.echo().starts_with("Copy to "), "{}", h.echo());
}

#[test]
fn nothing_is_dropped_into_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dropped.txt");
    std::fs::write(&file, "from outside\n").unwrap();
    let mut h = Harness::new(60, 12);
    h.keys("M-x");
    hover(&mut h, Some((5, 2)));
    drop_at(&mut h, 5, 2, &[&file]);
    h.keys("C-g");
    assert_eq!(h.eval("(buffer-name)"), "\"*scratch*\"");
    assert_eq!(h.text(), "");
}

#[test]
fn text_dropped_on_a_terminal_goes_to_its_program() {
    let mut h = Harness::new(60, 12);
    h.eval(r#"(term-start "*cat*" '("cat"))"#);
    h.wait_until(|h| h.eval("(terminal-buffer?)") == "#t");
    h.session.handle_event(InputEvent::DropText {
        col: 5,
        row: 2,
        text: "dropped words".to_owned(),
    });
    h.wait_until(|h| h.screen.text().contains("dropped words"));
}

#[test]
fn a_drop_on_a_mode_line_is_said_to_go_nowhere() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dropped.txt");
    std::fs::write(&file, "from outside\n").unwrap();
    let mut h = Harness::new(60, 10);
    // The row above the echo area is the mode line of the one window.
    hover(&mut h, Some((5, 2)));
    drop_at(&mut h, 5, 8, &[&file]);
    assert_eq!(h.echo(), "Nothing can be dropped here");
    assert_eq!(h.eval("(buffer-name)"), "\"*scratch*\"");
}
