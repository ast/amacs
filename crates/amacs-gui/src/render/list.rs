//! What a row looks like, as rectangles and glyphs in pixels: the display
//! list that every backend draws from. How text looks is decided here and
//! nowhere else.

use amacs_proto::{Color, CursorShape, DisplayLine, ImageId, PaneRect};

use super::Rect;
use super::scene::{Images, Scene};
use super::text::{Fonts, GlyphKey, GlyphSource};

/// A rectangle filled with one colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quad {
    pub rect: Rect,
    pub color: Color,
}

/// A glyph with its origin, on the baseline, at a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphQuad {
    pub key: GlyphKey,
    pub x: i32,
    pub y: i32,
    /// The colour of the text, for a glyph that has none of its own.
    pub color: Color,
}

/// A picture and where the whole of it is, in pixels. A row shows the part
/// of it that is in the row's area: its top can be above that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageQuad {
    pub id: ImageId,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// One row of a pane. The backgrounds and pictures of every row are drawn
/// first, then the glyphs of every row, then the overlays of every row.
/// Everything but the glyphs stays in the row's area. A glyph can reach
/// into the rows above and below, as an accent on a capital or a tall
/// icon does, and is cut only at [`Row::ink_area`] and where no row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub area: Rect,
    /// What is behind the text. Together they cover the area.
    pub backgrounds: Vec<Quad>,
    /// The pictures that the row shows a band of.
    pub images: Vec<ImageQuad>,
    pub glyphs: Vec<GlyphQuad>,
    /// What is over the text: underlines, the lines of a box.
    pub overlays: Vec<Quad>,
}

impl Row {
    /// Where the row's glyphs can reach: its own columns, from a row's
    /// height above it to a row's height below it. Sideways a glyph stays
    /// in its pane.
    pub fn ink_area(&self) -> Rect {
        let y = self.area.y.saturating_sub(self.area.h);
        Rect {
            y,
            h: self.area.y + 2 * self.area.h - y,
            ..self.area
        }
    }
}

/// Where the glyphs of `rows[index]` show: the parts of rows, its own and
/// those around it, that its ink area covers, for which `keep` holds of the
/// row's index. Parts one under the other are joined, so that a glyph is
/// mostly drawn once. Nothing shows where no row is, as in the margin at
/// the edge of the window.
pub fn ink_clips(rows: &[Row], index: usize, keep: impl Fn(usize) -> bool) -> Vec<Rect> {
    let ink = rows[index].ink_area();
    let mut clips: Vec<Rect> = Vec::new();
    for (other, row) in rows.iter().enumerate() {
        let Some(part) = row.area.intersect(ink) else {
            continue;
        };
        if !keep(other) {
            continue;
        }
        match clips.last_mut() {
            Some(last) if last.x == part.x && last.w == part.w && last.y + last.h == part.y => {
                last.h += part.h;
            }
            _ => clips.push(part),
        }
    }
    clips
}

/// The cursor as it is drawn, after everything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    /// The cell that it is in. What is drawn of the cursor stays in it.
    pub cell: Rect,
    /// What it covers: the whole cell for a block, a bar at its left for a
    /// bar.
    pub area: Rect,
    /// The colour that it is filled with, or `None` for the colours of
    /// what it covers inverted.
    pub color: Option<Color>,
    /// For a block of a colour, the glyphs of its row again, in the colour
    /// of the background under the cursor, to be drawn over it and only in
    /// [`Cursor::area`], so that the letter it is on can be read.
    pub glyphs: Vec<GlyphQuad>,
}

/// How the cursor looks in a cell of a row, the row being the one it is
/// on if it is on one.
pub fn build_cursor(
    row: Option<&Row>,
    cell: Rect,
    shape: CursorShape,
    color: Option<Color>,
) -> Cursor {
    let area = match shape {
        CursorShape::Block => cell,
        CursorShape::Bar => Rect {
            w: (cell.h / 9).clamp(1, cell.w.max(1)),
            ..cell
        },
    };
    let glyphs = match (row, shape, color) {
        (Some(row), CursorShape::Block, Some(_)) => {
            // The background that the cursor hides is the colour of the text
            // on it.
            let under = row
                .backgrounds
                .iter()
                .find(|quad| cell.intersect(quad.rect).is_some())
                .map(|quad| quad.color);
            match under {
                Some(under) => row
                    .glyphs
                    .iter()
                    .map(|glyph| GlyphQuad {
                        color: under,
                        ..*glyph
                    })
                    .collect(),
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    Cursor {
        cell,
        area,
        color,
        glyphs,
    }
}

/// What is to be on screen.
pub struct Frame<'a> {
    /// The size of what is drawn on, in pixels.
    pub size: (u32, u32),
    /// The colour of what no row covers.
    pub background: Color,
    /// Everything is to be drawn afresh, as after a resize: what was drawn
    /// before says nothing about this frame.
    pub full: bool,
    /// Every row of every pane.
    pub rows: &'a [Row],
    /// The pictures that rows show.
    pub images: &'a Images,
    /// Which of them changed since the last paint, in rising order. In a
    /// full frame, all.
    pub changed: &'a [usize],
    /// The cursor, if it is shown.
    pub cursor: Option<&'a Cursor>,
}

/// What a backend that keeps its picture between paints remembers of what
/// it drew, so as to tell which rows to draw again.
#[derive(Default)]
pub struct Kept {
    /// For each row, by its index in the frame, whether its glyphs as last
    /// drawn reach into the row above and into the row below.
    overhangs: Vec<(bool, bool)>,
    /// The cursor as it was drawn.
    cursor: Option<Cursor>,
}

/// What to draw of a frame over the picture of the last one.
pub struct Repaint {
    /// By index in the frame, the rows to draw afresh: backgrounds,
    /// pictures and overlays whole, and the glyphs of every row only where
    /// they are over one of these.
    pub rows: Vec<bool>,
    /// Whether the cursor is to be drawn, last.
    pub cursor: bool,
}

impl Repaint {
    /// Whether nothing is to be drawn.
    pub fn is_empty(&self) -> bool {
        !self.cursor && !self.rows.contains(&true)
    }

    /// The part of a picture of `width` by `height` pixels that drawing
    /// this changes: all of it when `full`, else what holds the rows drawn
    /// afresh and the cursor. `None` when that is nothing.
    pub fn damage(&self, frame: &Frame, full: bool, width: u32, height: u32) -> Option<Rect> {
        let whole = Rect {
            x: 0,
            y: 0,
            w: width,
            h: height,
        };
        if width == 0 || height == 0 {
            return None;
        }
        if full {
            return Some(whole);
        }
        let rows = frame
            .rows
            .iter()
            .zip(&self.rows)
            .filter(|(_, again)| **again)
            .map(|(row, _)| row.area);
        let cursor = frame
            .cursor
            .filter(|_| self.cursor)
            .map(|cursor| cursor.cell);
        rows.chain(cursor)
            .reduce(Rect::union)
            .and_then(|rect| rect.intersect(whole))
    }
}

impl Kept {
    /// What to draw of `frame` over what was drawn of the frames before,
    /// or of all of it when `full`. It is then taken as drawn.
    ///
    /// The rows drawn afresh are those that changed, the row that the
    /// cursor left, and the rows that a changed row's glyphs reach or
    /// reached into, which may hold ink of it that is to go. The cursor is
    /// drawn over its cell when it moved or changed, or when its row was
    /// drawn afresh and lost it.
    pub fn repaint(&mut self, frame: &Frame, full: bool, glyphs: &mut dyn GlyphSource) -> Repaint {
        let rows = frame.rows;
        let mut repaint = vec![full; rows.len()];
        let cursor_moved = frame.cursor != self.cursor.as_ref();
        // Rows of another count than were kept come with a whole frame, as
        // the frame is laid out anew. Should they come without, all are
        // drawn, since what was kept says nothing of them.
        if full || self.overhangs.len() != rows.len() {
            repaint.fill(true);
            self.overhangs = rows.iter().map(|row| overhang(row, glyphs)).collect();
        } else {
            for &index in frame.changed {
                let row = &rows[index];
                let was = self.overhangs[index];
                let is = overhang(row, glyphs);
                self.overhangs[index] = is;
                let (up, down) = (was.0 || is.0, was.1 || is.1);
                repaint[index] = true;
                if !(up || down) {
                    continue;
                }
                let ink = row.ink_area();
                for (other, neighbour) in rows.iter().enumerate() {
                    if neighbour.area.intersect(ink).is_some() {
                        let above = neighbour.area.y < row.area.y;
                        let below = neighbour.area.y > row.area.y;
                        repaint[other] |= (above && up) || (below && down);
                    }
                }
            }
            // Rows of windows side by side are at one height: the row that
            // held the cursor is the one that its cell is in.
            if cursor_moved && let Some(old) = &self.cursor {
                for (index, row) in rows.iter().enumerate() {
                    repaint[index] |= row.area.intersect(old.cell).is_some();
                }
            }
        }
        let cursor = frame.cursor.is_some_and(|cursor| {
            cursor_moved
                || full
                || rows
                    .iter()
                    .zip(&repaint)
                    .any(|(row, &again)| again && row.area.intersect(cursor.cell).is_some())
        });
        self.cursor = frame.cursor.cloned();
        Repaint {
            rows: repaint,
            cursor,
        }
    }
}

/// Whether the glyphs of a row reach above it and below it.
fn overhang(row: &Row, glyphs: &mut dyn GlyphSource) -> (bool, bool) {
    let (top, bottom) = (row.area.y as i32, (row.area.y + row.area.h) as i32);
    let mut reach = (false, false);
    for glyph in &row.glyphs {
        let Some(image) = glyphs.image(glyph.key) else {
            continue;
        };
        if image.width == 0 || image.height == 0 {
            continue;
        }
        let y = glyph.y - image.top;
        reach.0 |= y < top;
        reach.1 |= y + image.height as i32 > bottom;
    }
    reach
}

/// Lays out one row of a pane.
pub fn build_row(
    scene: &Scene,
    fonts: &mut Fonts,
    rect: PaneRect,
    row: u16,
    line: &DisplayLine,
) -> Row {
    let (cell_w, cell_h) = fonts.cell_size();
    let area = Rect {
        x: u32::from(rect.x) * cell_w,
        y: (u32::from(rect.y) + u32::from(row)) * cell_h,
        w: u32::from(rect.w) * cell_w,
        h: cell_h,
    };

    // Backgrounds come first, so that a glyph reaching into the next cell,
    // as ligatures do, is not painted over.
    let mut backgrounds = Vec::new();
    let mut underlines = Vec::new();
    // Thin lines along the top and bottom of boxed text.
    let mut boxes: Vec<(Rect, Color)> = Vec::new();
    let mut col = 0;
    for (text, face) in line.segments() {
        let index = face.0 as usize;
        let cells = amacs_proto::text_cells(text) as u32;
        let cells = cells.min(u32::from(rect.w).saturating_sub(col));
        let span = Rect {
            x: area.x + col * cell_w,
            w: cells * cell_w,
            ..area
        };
        let (fg, bg) = scene.colors(index);
        backgrounds.push(Quad {
            rect: span,
            color: bg,
        });
        let face = scene.face(index);
        if face.underline {
            let color = face.underline_color.unwrap_or(fg);
            underlines.push((span, color, face.undercurl));
        }
        if let Some(color) = face.box_color {
            boxes.push((span, color));
        }
        col += cells;
    }
    let rest = Rect {
        x: area.x + col * cell_w,
        w: area.w - col * cell_w,
        ..area
    };
    let fill = line.fill.0 as usize;
    backgrounds.push(Quad {
        rect: rest,
        color: scene.colors(fill).1,
    });
    if let Some(color) = scene.face(fill).box_color {
        boxes.push((rest, color));
    }

    // A picture is as large as fits in its cells, and no larger than it is.
    let images = line
        .images
        .iter()
        .filter_map(|slice| {
            let image = scene.images().get(&slice.id)?;
            let room_w = u64::from(slice.cols) * u64::from(cell_w);
            let room_h = u64::from(slice.bands) * u64::from(cell_h);
            let (width, height) = (u64::from(image.width), u64::from(image.height));
            if width == 0 || height == 0 || room_w == 0 || room_h == 0 {
                return None;
            }
            let (w, h) = if width <= room_w && height <= room_h {
                (width, height)
            } else if width * room_h > height * room_w {
                (room_w, (height * room_w / width).max(1))
            } else {
                ((width * room_h / height).max(1), room_h)
            };
            Some(ImageQuad {
                id: slice.id,
                x: (area.x + u32::from(slice.col) * cell_w) as i32,
                y: area.y as i32 - (u32::from(slice.band) * cell_h) as i32,
                w: w as u32,
                h: h as u32,
            })
        })
        .collect();

    let baseline = area.y as i32 + fonts.baseline();
    let glyphs = fonts
        .shape(line, scene.faces())
        .iter()
        .map(|glyph| GlyphQuad {
            key: glyph.key,
            x: (area.x + glyph.col * cell_w) as i32 + glyph.dx,
            y: baseline + glyph.dy,
            color: scene.colors(glyph.face).0,
        })
        .collect();

    let mut overlays = Vec::new();
    let border = (cell_h / 20).max(1).min(area.h);
    for (span, color) in boxes {
        overlays.push(Quad {
            rect: Rect { h: border, ..span },
            color,
        });
        overlays.push(Quad {
            rect: Rect {
                y: span.y + span.h - border,
                h: border,
                ..span
            },
            color,
        });
    }
    for (span, color, wavy) in underlines {
        let thickness = (cell_h / 14).max(1);
        let y = (baseline as u32 + thickness).min(area.y + area.h - thickness);
        if !wavy {
            overlays.push(Quad {
                rect: Rect {
                    y,
                    h: thickness,
                    ..span
                },
                color,
            });
            continue;
        }
        // A wave is a row of squares that step down and up again. Where a
        // square is depends on where it is on the screen, not in its run,
        // so that the waves of neighbouring runs join.
        let lowest = area.y + area.h - thickness;
        let mut x = span.x;
        while x < span.x + span.w {
            let step = x / thickness;
            let w = ((step + 1) * thickness).min(span.x + span.w) - x;
            let drop = [0, 1, 2, 1][(step % 4) as usize] * thickness;
            overlays.push(Quad {
                rect: Rect {
                    x,
                    y: (y + drop).min(lowest),
                    w,
                    h: thickness,
                },
                color,
            });
            x += w;
        }
    }
    Row {
        area,
        backgrounds,
        images,
        glyphs,
        overlays,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::DEFAULT_BG;
    use crate::render::text::GlyphImage;

    /// No glyph has a picture: the rows here hold none.
    struct NoGlyphs;

    impl GlyphSource for NoGlyphs {
        fn image(&mut self, _: GlyphKey) -> Option<GlyphImage<'_>> {
            None
        }
    }

    fn row(x: u32, y: u32) -> Row {
        Row {
            area: Rect {
                x,
                y,
                w: 100,
                h: 20,
            },
            backgrounds: Vec::new(),
            images: Vec::new(),
            glyphs: Vec::new(),
            overlays: Vec::new(),
        }
    }

    /// A cursor that inverts what it covers, in the cell at a place.
    fn cursor(x: u32, y: u32) -> Cursor {
        let cell = Rect { x, y, w: 10, h: 20 };
        Cursor {
            cell,
            area: cell,
            color: None,
            glyphs: Vec::new(),
        }
    }

    fn repaint(kept: &mut Kept, rows: &[Row], changed: &[usize], cursor: &Cursor) -> Repaint {
        let frame = Frame {
            size: (200, 40),
            background: DEFAULT_BG,
            full: false,
            rows,
            images: &Images::default(),
            changed,
            cursor: Some(cursor),
        };
        kept.repaint(&frame, false, &mut NoGlyphs)
    }

    /// Two windows side by side, two rows each: the rows of the left one
    /// and then of the right one.
    fn side_by_side() -> Vec<Row> {
        vec![row(0, 0), row(0, 20), row(100, 0), row(100, 20)]
    }

    #[test]
    fn a_row_beside_the_cursor_s_row_does_not_draw_the_cursor_again() {
        let rows = side_by_side();
        let mut kept = Kept::default();
        let at = cursor(30, 0);
        let frame = Frame {
            size: (200, 40),
            background: DEFAULT_BG,
            full: true,
            rows: &rows,
            images: &Images::default(),
            changed: &[0, 1, 2, 3],
            cursor: Some(&at),
        };
        assert!(kept.repaint(&frame, true, &mut NoGlyphs).cursor);

        // The row at the cursor's height in the other window changes. A
        // cursor that inverts, drawn again over itself, would be gone.
        let drawn = repaint(&mut kept, &rows, &[2], &at);
        assert_eq!(drawn.rows, [false, false, true, false]);
        assert!(!drawn.cursor, "its own row was not drawn afresh");

        // Its own row changes: the cursor is lost with it and drawn again.
        let drawn = repaint(&mut kept, &rows, &[0], &at);
        assert_eq!(drawn.rows, [true, false, false, false]);
        assert!(drawn.cursor);
    }

    #[test]
    fn the_row_that_the_cursor_left_is_drawn_again_and_not_the_one_beside_it() {
        let rows = side_by_side();
        let mut kept = Kept::default();
        repaint(&mut kept, &rows, &[], &cursor(30, 0));
        let drawn = repaint(&mut kept, &rows, &[], &cursor(30, 20));
        assert_eq!(drawn.rows, [true, false, false, false]);
        assert!(drawn.cursor);
    }

    #[test]
    fn the_damage_is_what_holds_the_rows_and_the_cursor_that_are_drawn() {
        let rows = side_by_side();
        let at = cursor(130, 20);
        let frame = Frame {
            size: (200, 40),
            background: DEFAULT_BG,
            full: false,
            rows: &rows,
            images: &Images::default(),
            changed: &[],
            cursor: Some(&at),
        };
        let drawn = Repaint {
            rows: vec![true, false, false, false],
            cursor: true,
        };
        // The first row, and the cursor's cell in the last.
        assert_eq!(
            drawn.damage(&frame, false, 200, 40),
            Some(Rect {
                x: 0,
                y: 0,
                w: 140,
                h: 40
            })
        );
        // Cut to a picture that is smaller than the rows say.
        assert_eq!(
            drawn.damage(&frame, false, 120, 30),
            Some(Rect {
                x: 0,
                y: 0,
                w: 120,
                h: 30
            })
        );
        let whole = Some(Rect {
            x: 0,
            y: 0,
            w: 200,
            h: 40,
        });
        assert_eq!(drawn.damage(&frame, true, 200, 40), whole);
        let nothing = Repaint {
            rows: vec![false; 4],
            cursor: false,
        };
        assert_eq!(nothing.damage(&frame, false, 200, 40), None);
        assert_eq!(nothing.damage(&frame, true, 200, 40), whole);
        assert_eq!(drawn.damage(&frame, true, 0, 40), None);
    }
}
