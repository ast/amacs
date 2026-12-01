//! A picture alone in a buffer, looked at closely.

mod common;

use std::path::{Path, PathBuf};

use amacs_proto::InputEvent;
use common::Harness;

/// Writes a picture of a size in pixels.
fn picture(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
    let path = dir.join(name);
    let file = std::fs::File::create(&path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = (0..width * height).flat_map(|_| [30, 30, 200]).collect();
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&data))
        .unwrap();
    path
}

/// A frame of 60 columns and 14 rows that draws pictures in cells of 8 by
/// 16 pixels: a window has 12 rows, of which a picture alone gets 11, and
/// 59 columns for it. That is room for 472 by 176 pixels.
fn harness() -> Harness {
    let mut h = Harness::new(60, 14);
    h.session.handle_event(InputEvent::Resize {
        cols: 60,
        rows: 14,
        cell: Some((8, 16)),
    });
    h.redisplay();
    h
}

fn visit(h: &mut Harness, file: &Path) {
    h.eval(&format!("(find-file {:?})", file.display().to_string()));
    h.redisplay();
}

/// The rows of the frame that show a band of a picture.
fn picture_rows(h: &Harness) -> Vec<usize> {
    (0..12)
        .filter(|row| !h.screen.bands(*row).is_empty())
        .collect()
}

/// What is seen of the picture of the buffer.
fn seen(h: &mut Harness) -> String {
    h.eval("(image-view (car (car (buffer-images))))")
}

#[test]
fn a_file_that_is_a_picture_is_shown_and_looked_at_closely() {
    let dir = tempfile::tempdir().unwrap();
    let file = picture(dir.path(), "big.png", 800, 800);
    let mut h = harness();
    visit(&mut h, &file);
    assert_eq!(h.eval("(buffer-name)"), "\"*big.png*\"");
    assert_eq!(h.eval("(major-mode)"), "image-mode");
    assert!(h.screen.row(0).ends_with("big.png"), "{}", h.screen.row(0));
    // All of it, in the 11 rows under the line of its name.
    assert_eq!(picture_rows(&h), (1..12).collect::<Vec<_>>());
    assert_eq!(seen(&mut h), "(22.0 400 400 800 800 800 800)");
    assert!(h.mode_line().contains("all"), "{}", h.mode_line());

    // At its own size the window shows a part, around the middle.
    h.keys("1");
    assert_eq!(seen(&mut h), "(100.0 400 400 472 176 800 800)");
    assert!(h.mode_line().contains("100%"), "{}", h.mode_line());
    let band = h.screen.bands(1)[0];
    assert_eq!(h.screen.image_size(band.id), Some((472, 176)));
    // The arrow keys move over it, as far as it reaches.
    h.keys("<right>");
    assert_eq!(seen(&mut h), "(100.0 518 400 472 176 800 800)");
    h.keys("<right> <right> <right> <right>");
    assert_eq!(seen(&mut h), "(100.0 564 400 472 176 800 800)");
    h.keys("<up>");
    assert_eq!(seen(&mut h), "(100.0 564 356 472 176 800 800)");
    // Larger than it is, around the same point.
    h.keys("+");
    assert_eq!(seen(&mut h), "(125.0 564 356 378 141 800 800)");
    assert!(h.mode_line().contains("125%"), "{}", h.mode_line());
    h.keys("- -");
    assert_eq!(seen(&mut h), "(80.0 505 356 590 220 800 800)");
    // All of it again.
    h.keys("0");
    assert_eq!(seen(&mut h), "(22.0 400 400 800 800 800 800)");

    // The buffer is not typed into, and q closes it.
    h.keys("x");
    assert!(h.echo().contains("read-only"), "{}", h.echo());
    h.keys("q");
    assert_ne!(h.eval("(buffer-name)"), "\"*big.png*\"");
    assert_eq!(h.eval("(member \"*big.png*\" (buffer-list))"), "#f");
}

#[test]
fn a_small_picture_is_made_larger_than_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let file = picture(dir.path(), "dot.png", 16, 16);
    let mut h = harness();
    visit(&mut h, &file);
    // It is not made larger to fill the window.
    assert_eq!(picture_rows(&h), [1]);
    assert_eq!(seen(&mut h), "(100.0 8 8 16 16 16 16)");
    h.eval("(image-zoom-in)");
    h.eval("(%image-zoom! 800)");
    h.redisplay();
    assert_eq!(seen(&mut h), "(800.0 8 8 16 16 16 16)");
    assert_eq!(picture_rows(&h), (1..9).collect::<Vec<_>>());
    let band = h.screen.bands(1)[0];
    assert_eq!(h.screen.image_size(band.id), Some((128, 128)));
}

#[test]
fn the_picture_of_a_line_is_shown_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = picture(dir.path(), "blue.png", 24, 32);
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, "# Notes\n\n![blue](blue.png)\n").unwrap();
    let mut h = harness();
    visit(&mut h, &notes);
    // The line names the picture, whether or not it is shown under it.
    h.keys("C-c C-v");
    assert!(h.echo().contains("no picture here"), "{}", h.echo());
    h.keys("M-> C-p C-c C-v");
    h.redisplay();
    assert_eq!(h.eval("(buffer-name)"), "\"*blue.png*\"");
    assert_eq!(
        h.eval("(caddr (car (buffer-images)))"),
        format!("{:?}", file.display().to_string())
    );
    assert_eq!(picture_rows(&h), [1, 2]);
    h.keys("q");
    assert_eq!(h.eval("(buffer-name)"), "\"notes.md\"");
}

#[test]
fn a_terminal_says_that_it_shows_no_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let file = picture(dir.path(), "blue.png", 24, 32);
    let mut h = Harness::new(60, 14);
    visit(&mut h, &file);
    assert_eq!(h.eval("(major-mode)"), "image-mode");
    assert!(
        h.screen
            .row(1)
            .starts_with("This frame does not show pictures."),
        "{}",
        h.screen.row(1)
    );
    // Nothing is seen, and nothing fails.
    h.keys("+");
    assert!(h.echo().contains("not shown"), "{}", h.echo());
}

#[test]
fn the_picture_fits_the_window_when_its_size_changes() {
    let dir = tempfile::tempdir().unwrap();
    let file = picture(dir.path(), "big.png", 800, 800);
    let mut h = harness();
    visit(&mut h, &file);
    assert_eq!(picture_rows(&h), (1..12).collect::<Vec<_>>());
    // A frame of 10 rows: the window has 8, and the picture 7 of them.
    h.session.handle_event(InputEvent::Resize {
        cols: 60,
        rows: 10,
        cell: Some((8, 16)),
    });
    h.redisplay();
    h.redisplay();
    assert_eq!(picture_rows(&h), (1..8).collect::<Vec<_>>());
    assert_eq!(seen(&mut h), "(14.0 400 400 800 800 800 800)");
}

#[test]
fn a_picture_is_known_by_what_it_holds_and_not_by_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let named = picture(dir.path(), "blue.png", 24, 32);
    let plain = dir.path().join("blue");
    std::fs::rename(&named, &plain).unwrap();
    let notes = dir.path().join("notes.png");
    std::fs::write(&notes, "no picture\n").unwrap();
    let mut h = harness();

    // A picture without a suffix is shown.
    visit(&mut h, &plain);
    assert_eq!(h.eval("(major-mode)"), "image-mode");
    assert_eq!(h.eval("(buffer-name)"), "\"*blue*\"");

    // Text that is called a picture is text.
    visit(&mut h, &notes);
    assert_eq!(h.eval("(buffer-name)"), "\"notes.png\"");
    assert_eq!(h.text(), "no picture\n");
    assert_eq!(
        h.eval(&format!(
            "(list (car (file-viewer {:?})) (file-viewer {:?}))",
            plain.display().to_string(),
            notes.display().to_string()
        )),
        "(\"image/png\" #f)"
    );
}

#[test]
fn a_large_picture_stays_shown_when_it_is_looked_at_no_more() {
    // Larger than what is kept of a picture that is only shown: it is
    // read again to be looked at, and once more when that is over.
    let dir = tempfile::tempdir().unwrap();
    picture(dir.path(), "wide.png", 2400, 600);
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, "# Notes\n\n![wide](wide.png)\n").unwrap();
    let mut h = harness();
    visit(&mut h, &notes);
    h.keys("M-x").type_text("inline-images-mode").keys("RET");
    h.keys("M-> C-p");
    h.redisplay();
    let shown = picture_rows(&h);
    assert!(!shown.is_empty(), "the picture is shown under its line");

    h.keys("C-c C-v");
    h.redisplay();
    assert_eq!(h.eval("(buffer-name)"), "\"*wide.png*\"");
    h.keys("q");
    assert_eq!(picture_rows(&h), shown);
    assert_eq!(h.eval("(buffer-name)"), "\"notes.md\"");
}

#[test]
fn a_view_keeps_the_point_that_was_asked_for_where_one_is_not_given() {
    let dir = tempfile::tempdir().unwrap();
    let file = picture(dir.path(), "big.png", 800, 800);
    let mut h = harness();
    visit(&mut h, &file);
    // Twice, with nothing drawn between: the second keeps the point of
    // the first, and the size is its own.
    h.eval(
        "(let ((id (car (car (buffer-images)))))
           (set-image-view! id 200 640 80)
           (set-image-view! id 400))",
    );
    h.redisplay();
    assert_eq!(seen(&mut h), "(400.0 640 80 118 44 800 800)");
    // One of the two alone: the other stays.
    h.eval("(set-image-view! (car (car (buffer-images))) 400 #f 400)");
    h.redisplay();
    assert_eq!(seen(&mut h), "(400.0 640 400 118 44 800 800)");
    // A picture that is only shown is not looked at.
    h.eval("(set-image-view! (car (car (buffer-images))) #f)");
    assert_eq!(seen(&mut h), "#f");
}
