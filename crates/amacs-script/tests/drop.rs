//! Files dropped on the frame by another program.

mod common;

use amacs_proto::InputEvent;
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
    h.wait_until(|_| to.join("a.txt").exists());
    assert_eq!(std::fs::read_to_string(to.join("a.txt")).unwrap(), "a\n");
    assert!(file.exists(), "dropped files are copied, not moved");
}

fn hover(h: &mut Harness, at: Option<(u16, u16)>) {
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
