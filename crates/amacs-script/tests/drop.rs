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
