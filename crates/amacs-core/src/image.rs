//! Pictures in buffers.
//!
//! A picture is of a file and is anchored at a position of a buffer. It is
//! no text: it is drawn in rows of its own under the line that its anchor
//! is on, in frames whose frontend draws pictures, and takes whole cells.
//! The file is read and decoded on a thread, scaled down to the cells that
//! it gets, and sent to a frontend once.
//!
//! A picture can also be looked at closely: at a size that is given, which
//! can be larger than its own, and around a point of it. What is sent to
//! the frontend is then the part that its cells show, made here: a frontend
//! takes no picture that is much larger than a window.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::SystemTime;

use amacs_proto::ImageId;

use crate::buffer::Buffer;
use crate::editor::Editor;

/// No larger file is read as a picture.
const MAX_FILE: u64 = 32 << 20;
/// No picture of more pixels is decoded: what a file says of its size
/// is from whoever made the file.
const MAX_PIXELS: u64 = 64 << 20;
/// The longer side that a decoded picture is kept with, in pixels. More
/// than a window shows, and little enough to scale again at once.
const KEEP_SIDE: u32 = 2048;
/// The longer side that a picture that is looked at closely is kept with.
const VIEW_SIDE: u32 = 8192;
/// The smallest and the largest size that a picture is looked at with, in
/// thousandths of its own.
const ZOOM: (u32, u32) = (10, 32_000);
/// How many scaled pictures are kept beyond those that are shown.
const KEEP_SCALED: usize = 64;
/// The rows a picture gets at most, where the code that showed it did
/// not say.
pub(crate) const DEFAULT_MAX_ROWS: usize = 16;

/// Pixels, four bytes each of red, green, blue and opacity, by rows from
/// the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A picture in a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferImage {
    pub id: u64,
    /// The char that it is anchored at. It is shown under that char's line.
    pub pos: usize,
    pub file: PathBuf,
    /// The rows and columns that it gets at most. Without a number of
    /// columns, as many as the window has.
    pub max_rows: usize,
    pub max_cols: Option<usize>,
    /// How it is looked at, if it is not only shown.
    pub view: Option<View>,
    /// What it is drawn as in the frame that was last laid out, if it is.
    pub placed: Option<Placed>,
    /// How it was looked at when that frame was laid out: `view` may have
    /// changed since, and what is drawn is then not what was asked for.
    pub placed_view: Option<View>,
}

/// How a picture is looked at: at a size, around a point of it. Its cells
/// then show the part of it that they have room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// The size in thousandths of the picture's own: 1000 is a pixel of
    /// the screen for each of the picture. 0 is the size at which all of
    /// it fits, and no larger than it is.
    pub zoom: u32,
    /// The point that is in the middle, across and down in pixels of the
    /// file's picture. Without one of the two, the middle of the picture
    /// that way.
    pub at: (Option<u32>, Option<u32>),
}

/// What is seen of a picture that is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// The size, as [`View::zoom`], but never 0.
    pub zoom: u32,
    /// The point in the middle and the size of the part that is seen, in
    /// pixels of the file's picture.
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// The size of the file's picture.
    pub natural: (u32, u32),
}

/// The cells that a picture takes, and the scaled picture that fills them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub image: ImageId,
    pub cols: u16,
    pub rows: u16,
    /// Of a picture that is looked at: what is seen of it.
    pub shown: Option<Shown>,
}

impl BufferImage {
    /// The rows that the picture takes under its line.
    pub fn rows(&self) -> usize {
        self.placed.map_or(0, |placed| usize::from(placed.rows))
    }
}

enum Source {
    /// Being read on a thread.
    Loading,
    Ready {
        picture: Arc<Picture>,
        modified: Option<SystemTime>,
        /// The size of the picture in the file: `picture` can be smaller.
        natural: (u32, u32),
        /// Whether it was read to be looked at closely.
        whole: bool,
    },
    /// Not a picture that can be shown. Said once, when it was found.
    Failed(Option<SystemTime>),
}

struct Scaled {
    id: ImageId,
    picture: Arc<Picture>,
    /// The layout that last used it.
    used: u64,
}

/// A part of a picture, in its pixels: left, top, width, height.
type Part = (u32, u32, u32, u32);
/// A scaled picture: the file, the size, and the part of the picture that
/// it is of where that is not all of it.
type ScaledKey = (PathBuf, u32, u32, Option<Part>);
/// A file that a thread has read: whether to be looked at closely, and the
/// picture with the size that it has in the file.
type Read = (PathBuf, bool, Result<(Picture, (u32, u32)), String>);

/// The pictures that are read, and those scaled for the frames.
pub(crate) struct ImageStore {
    sender: mpsc::Sender<Read>,
    done: mpsc::Receiver<Read>,
    sources: HashMap<PathBuf, Source>,
    /// The files that are shown and are being read again, larger.
    reloading: HashSet<PathBuf>,
    scaled: HashMap<ScaledKey, Scaled>,
    by_id: HashMap<ImageId, ScaledKey>,
    next_image: u32,
    next_handle: u64,
    layout: u64,
}

impl Default for ImageStore {
    fn default() -> Self {
        let (sender, done) = mpsc::channel();
        Self {
            sender,
            done,
            sources: HashMap::new(),
            reloading: HashSet::new(),
            scaled: HashMap::new(),
            by_id: HashMap::new(),
            next_image: 0,
            next_handle: 0,
            layout: 0,
        }
    }
}

impl ImageStore {
    /// The pixels of a scaled picture, to send to a frontend.
    pub fn picture(&self, id: ImageId) -> Option<&Arc<Picture>> {
        let key = self.by_id.get(&id)?;
        self.scaled.get(key).map(|scaled| &scaled.picture)
    }

    /// The picture of a file, or a part of it, at a size: scaled now if it
    /// was not before.
    fn scaled(
        &mut self,
        file: &Path,
        source: &Arc<Picture>,
        (width, height): (u32, u32),
        part: Option<Part>,
    ) -> ImageId {
        let key = (file.to_owned(), width, height, part);
        if let Some(scaled) = self.scaled.get_mut(&key) {
            scaled.used = self.layout;
            return scaled.id;
        }
        let id = ImageId(self.next_image);
        self.next_image += 1;
        let picture = match part {
            Some(part) => Arc::new(scale_part(source, part, width, height)),
            None if (source.width, source.height) == (width, height) => Arc::clone(source),
            None => Arc::new(scale(source, width, height)),
        };
        self.by_id.insert(id, key.clone());
        self.scaled.insert(
            key,
            Scaled {
                id,
                picture,
                used: self.layout,
            },
        );
        id
    }

    /// Forgets scaled pictures that no layout has used for a while, when
    /// there are many. The parts of pictures that are looked at are as
    /// large as windows and change with each step: they are not kept.
    fn trim(&mut self) {
        let many = self.scaled.len() > KEEP_SCALED;
        let layout = self.layout;
        let by_id = &mut self.by_id;
        self.scaled.retain(|key, scaled| {
            let keep = scaled.used + 2 > layout || (!many && key.3.is_none());
            if !keep {
                by_id.remove(&scaled.id);
            }
            keep
        });
    }

    /// Forgets what was read of a file, and what was scaled from it.
    fn forget(&mut self, file: &Path) {
        self.sources.remove(file);
        self.reloading.remove(file);
        self.forget_scaled(file);
    }

    /// Forgets what was scaled from a file.
    fn forget_scaled(&mut self, file: &Path) {
        let by_id = &mut self.by_id;
        self.scaled.retain(|key, scaled| {
            let keep = key.0 != file;
            if !keep {
                by_id.remove(&scaled.id);
            }
            keep
        });
    }
}

fn modified(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file)
        .and_then(|meta| meta.modified())
        .ok()
}

/// Reads a file as a picture, with a longer side of no more than `keep`
/// pixels. With it, the size that the picture has in the file.
fn read(file: &Path, keep: u32) -> Result<(Picture, (u32, u32)), String> {
    let size = std::fs::metadata(file)
        .map_err(|err| err.to_string())?
        .len();
    if size > MAX_FILE {
        return Err("the file is too large for a picture".to_owned());
    }
    let bytes = std::fs::read(file).map_err(|err| err.to_string())?;
    let picture = decode(&bytes)?;
    let natural = (picture.width, picture.height);
    let longer = picture.width.max(picture.height);
    if longer <= keep {
        return Ok((picture, natural));
    }
    let side = |side: u32| ((u64::from(side) * u64::from(keep)) / u64::from(longer)).max(1);
    Ok((
        scale(
            &picture,
            side(picture.width) as u32,
            side(picture.height) as u32,
        ),
        natural,
    ))
}

fn check_size(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("the picture is empty".to_owned());
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("the picture has too many pixels".to_owned());
    }
    Ok(())
}

/// Decodes a PNG, JPEG, WebP or GIF file. Of a picture that moves, the
/// first frame.
pub fn decode(bytes: &[u8]) -> Result<Picture, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_png(bytes)
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        decode_jpeg(bytes)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        decode_webp(bytes)
    } else if bytes.starts_with(b"GIF8") {
        decode_gif(bytes)
    } else {
        Err("not a PNG, JPEG, WebP or GIF picture".to_owned())
    }
}

fn decode_png(bytes: &[u8]) -> Result<Picture, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|err| err.to_string())?;
    let (width, height) = (reader.info().width, reader.info().height);
    check_size(width, height)?;
    let size = reader
        .output_buffer_size()
        .ok_or("the picture has too many pixels")?;
    let mut data = vec![0; size];
    let info = reader
        .next_frame(&mut data)
        .map_err(|err| err.to_string())?;
    data.truncate(info.buffer_size());
    let pixels = width as usize * height as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return Err("the picture's colours are not known".to_owned()),
    };
    if rgba.len() != pixels * 4 {
        return Err("the picture is not of its size".to_owned());
    }
    Ok(Picture {
        width,
        height,
        rgba,
    })
}

fn decode_jpeg(bytes: &[u8]) -> Result<Picture, String> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(|err| err.to_string())?;
    let info = decoder.info().ok_or("the picture has no size")?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    check_size(width, height)?;
    let rgba = decoder.decode().map_err(|err| err.to_string())?;
    if rgba.len() != width as usize * height as usize * 4 {
        return Err("the picture is not of its size".to_owned());
    }
    Ok(Picture {
        width,
        height,
        rgba,
    })
}

fn decode_webp(bytes: &[u8]) -> Result<Picture, String> {
    let mut decoder =
        image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(|err| err.to_string())?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    let size = decoder
        .output_buffer_size()
        .ok_or("the picture has too many pixels")?;
    let mut data = vec![0; size];
    decoder
        .read_image(&mut data)
        .map_err(|err| err.to_string())?;
    let rgba = if decoder.has_alpha() {
        data
    } else {
        data.as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    };
    if rgba.len() != width as usize * height as usize * 4 {
        return Err("the picture is not of its size".to_owned());
    }
    Ok(Picture {
        width,
        height,
        rgba,
    })
}

fn decode_gif(bytes: &[u8]) -> Result<Picture, String> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options
        .read_info(Cursor::new(bytes))
        .map_err(|err| err.to_string())?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    check_size(width, height)?;
    let frame = decoder
        .read_next_frame()
        .map_err(|err| err.to_string())?
        .ok_or("the picture has no frame")?;
    // The frame is a part of the whole picture, which is clear around it.
    let mut rgba = vec![0; width as usize * height as usize * 4];
    let (left, top) = (usize::from(frame.left), usize::from(frame.top));
    let (frame_w, frame_h) = (usize::from(frame.width), usize::from(frame.height));
    if frame.buffer.len() != frame_w * frame_h * 4 {
        return Err("the picture is not of its size".to_owned());
    }
    for y in 0..frame_h.min((height as usize).saturating_sub(top)) {
        let w = frame_w.min((width as usize).saturating_sub(left));
        let from = y * frame_w * 4;
        let to = ((top + y) * width as usize + left) * 4;
        rgba[to..to + w * 4].copy_from_slice(&frame.buffer[from..from + w * 4]);
    }
    Ok(Picture {
        width,
        height,
        rgba,
    })
}

/// A picture made smaller: each pixel is the mean of those that it is
/// made of, weighted by how opaque they are.
pub fn scale(picture: &Picture, width: u32, height: u32) -> Picture {
    scale_part(
        picture,
        (0, 0, picture.width, picture.height),
        width,
        height,
    )
}

/// A part of a picture at another size. Made smaller, each pixel is the
/// mean of those that it is made of, weighted by how opaque they are; made
/// larger, each pixel of the picture is a square of pixels, so that what is
/// in the file is what is seen.
pub fn scale_part(picture: &Picture, part: Part, width: u32, height: u32) -> Picture {
    let (width, height) = (width.max(1), height.max(1));
    let stride = picture.width as usize;
    let left = (part.0 as usize).min(stride.saturating_sub(1));
    let top = (part.1 as usize).min((picture.height as usize).saturating_sub(1));
    let from_w = (part.2 as usize).clamp(1, stride - left);
    let from_h = (part.3 as usize).clamp(1, picture.height as usize - top);
    let (to_w, to_h) = (width as usize, height as usize);
    let mut rgba = Vec::with_capacity(to_w * to_h * 4);
    // The pixels that one of the new ones is made of: at least one.
    let span = |index: usize, to: usize, from: usize| {
        let first = index * from / to;
        let last = ((index + 1) * from / to).max(first + 1).min(from);
        first.min(from - 1)..last
    };
    for y in 0..to_h {
        let rows = span(y, to_h, from_h);
        for x in 0..to_w {
            let cols = span(x, to_w, from_w);
            let (mut r, mut g, mut b, mut a) = (0u64, 0u64, 0u64, 0u64);
            for row in rows.clone() {
                let line = &picture.rgba[((top + row) * stride + left + cols.start) * 4..];
                for pixel in line.as_chunks::<4>().0.iter().take(cols.len()) {
                    let alpha = u64::from(pixel[3]);
                    r += u64::from(pixel[0]) * alpha;
                    g += u64::from(pixel[1]) * alpha;
                    b += u64::from(pixel[2]) * alpha;
                    a += alpha;
                }
            }
            let count = (rows.len() * cols.len()) as u64;
            // Where nothing is seen there is no colour to give.
            let mean = |sum: u64| sum.checked_div(a).unwrap_or(0) as u8;
            rgba.extend_from_slice(&[mean(r), mean(g), mean(b), (a / count) as u8]);
        }
    }
    Picture {
        width,
        height,
        rgba,
    }
}

/// The size in pixels and in cells of a picture that is to fit in so many
/// columns and rows of cells of a size, no larger than it is.
pub(crate) fn fit(
    picture: (u32, u32),
    cell: (u16, u16),
    max_cols: usize,
    max_rows: usize,
) -> ((u32, u32), (u16, u16)) {
    let (cell_w, cell_h) = (u64::from(cell.0.max(1)), u64::from(cell.1.max(1)));
    let (width, height) = (u64::from(picture.0.max(1)), u64::from(picture.1.max(1)));
    let room_w = cell_w * max_cols.clamp(1, usize::from(u16::MAX)) as u64;
    let room_h = cell_h * max_rows.clamp(1, usize::from(u16::MAX)) as u64;
    // Whichever of the two sides fits the worse decides the scale.
    let (w, h) = if width <= room_w && height <= room_h {
        (width, height)
    } else if width * room_h > height * room_w {
        (room_w, (height * room_w / width).max(1))
    } else {
        ((width * room_h / height).max(1), room_h)
    };
    let cols = w.div_ceil(cell_w) as u16;
    let rows = h.div_ceil(cell_h) as u16;
    ((w as u32, h as u32), (cols, rows))
}

/// What is seen of a picture that is looked at, in a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Look {
    /// The part that is seen, in pixels of the picture that is kept.
    pub part: Part,
    /// The size that the part is drawn with, in pixels and in cells.
    pub size: (u32, u32),
    pub cells: (u16, u16),
    pub shown: Shown,
}

/// What a view shows of a picture that is `natural` pixels in its file and
/// is kept with `kept` pixels, where it has room for so many columns and
/// rows of cells of a size.
pub(crate) fn look(
    natural: (u32, u32),
    kept: (u32, u32),
    cell: (u16, u16),
    max_cols: usize,
    max_rows: usize,
    view: View,
) -> Look {
    let (cell_w, cell_h) = (u32::from(cell.0.max(1)), u32::from(cell.1.max(1)));
    let (nat_w, nat_h) = (f64::from(natural.0.max(1)), f64::from(natural.1.max(1)));
    let room_w = f64::from(cell_w) * max_cols.clamp(1, usize::from(u16::MAX)) as f64;
    let room_h = f64::from(cell_h) * max_rows.clamp(1, usize::from(u16::MAX)) as f64;
    let scale = if view.zoom == 0 {
        (room_w / nat_w).min(room_h / nat_h).min(1.0)
    } else {
        f64::from(view.zoom.clamp(ZOOM.0, ZOOM.1)) / 1000.0
    };
    // The pixels of the screen that it takes: all of it, or the room.
    let width = (nat_w * scale).round().clamp(1.0, room_w);
    let height = (nat_h * scale).round().clamp(1.0, room_h);
    // The pixels of the picture that those show, and where they are: the
    // point of the view in their middle, as far as the picture reaches.
    let seen_w = (width / scale).clamp(1.0, nat_w);
    let seen_h = (height / scale).clamp(1.0, nat_h);
    let middle = |at: u32, seen: f64, all: f64| f64::from(at).clamp(seen / 2.0, all - seen / 2.0);
    // All of a picture that fits is seen, whatever point is asked for.
    let at = |at: Option<u32>, seen: f64, all: f64| match at {
        Some(at) if view.zoom != 0 => middle(at, seen, all),
        _ => all / 2.0,
    };
    let (x, y) = (at(view.at.0, seen_w, nat_w), at(view.at.1, seen_h, nat_h));
    let part = |from: f64, seen: f64, kept: u32, all: f64| {
        let ratio = f64::from(kept.max(1)) / all;
        let start = ((from * ratio).floor() as u32).min(kept.max(1) - 1);
        let length = ((seen * ratio).round() as u32).clamp(1, kept.max(1) - start);
        (start, length)
    };
    let (left, part_w) = part(x - seen_w / 2.0, seen_w, kept.0, nat_w);
    let (top, part_h) = part(y - seen_h / 2.0, seen_h, kept.1, nat_h);
    let size = (width as u32, height as u32);
    Look {
        part: (left, top, part_w, part_h),
        size,
        cells: (
            size.0.div_ceil(cell_w) as u16,
            size.1.div_ceil(cell_h) as u16,
        ),
        shown: Shown {
            zoom: ((scale * 1000.0).round() as u32).max(1),
            x: x.round() as u32,
            y: y.round() as u32,
            width: seen_w.round() as u32,
            height: seen_h.round() as u32,
            natural,
        },
    }
}

impl Editor {
    /// Shows the picture of a file under the line of a position of the
    /// current buffer. Returns a number by which it is removed again.
    pub fn add_image(
        &mut self,
        pos: usize,
        file: &Path,
        max_rows: Option<usize>,
        max_cols: Option<usize>,
    ) -> u64 {
        // A file that was written again since it was read is read again.
        let now = modified(file);
        let stale = match self.images.sources.get(file) {
            Some(Source::Ready { modified: then, .. } | Source::Failed(then)) => *then != now,
            Some(Source::Loading) | None => false,
        };
        if stale {
            self.images.forget(file);
        }
        let id = self.images.next_handle;
        self.images.next_handle += 1;
        let pos = pos.min(self.buffer().len());
        self.buffer_mut().add_image(BufferImage {
            id,
            pos,
            file: file.to_owned(),
            max_rows: max_rows.unwrap_or(DEFAULT_MAX_ROWS).max(1),
            max_cols: max_cols.map(|cols| cols.max(1)),
            view: None,
            placed: None,
            placed_view: None,
        });
        id
    }

    /// Looks at a picture of the current buffer at a size, in thousandths
    /// of its own as [`View::zoom`], around a point of it, or only shows
    /// it again if there is no size. Where the point is not given, across
    /// or down, it stays where it is: the point that is drawn in the
    /// middle, or the one that was asked for last if that is not drawn
    /// yet, or else the middle of the picture. Returns whether there is
    /// such a picture.
    pub fn look_at_image(
        &mut self,
        id: u64,
        zoom: Option<u32>,
        (x, y): (Option<u32>, Option<u32>),
    ) -> bool {
        let Some(image) = self.buffer().images().iter().find(|image| image.id == id) else {
            return false;
        };
        let drawn = (image.view == image.placed_view)
            .then_some(image.placed)
            .flatten()
            .and_then(|placed| placed.shown)
            .map(|shown| (Some(shown.x), Some(shown.y)));
        let now = drawn
            .or(image.view.map(|view| view.at))
            .unwrap_or((None, None));
        let view = zoom.map(|zoom| View {
            zoom,
            at: (x.or(now.0), y.or(now.1)),
        });
        self.buffer_mut().set_image_view(id, view)
    }

    /// What is seen of a picture of the current buffer that is looked at,
    /// in the frame that was last laid out. None for a picture that is
    /// only shown, or is not drawn.
    pub fn image_seen(&self, id: u64) -> Option<Shown> {
        let image = self.buffer().images().iter().find(|image| image.id == id)?;
        image.view?;
        image.placed?.shown
    }

    /// Whether the current frame's frontend draws pictures.
    pub fn frame_draws_images(&self) -> bool {
        self.frame().cell.is_some()
    }

    /// Reads a file as a picture: on a thread, where there is an event
    /// loop to wake when that is done, and at once where there is none.
    /// `whole` is to read it to be looked at closely. A file that is read
    /// again stays shown as it is until that is done.
    fn load_image(&mut self, file: &Path, whole: bool) {
        let keep = if whole { VIEW_SIDE } else { KEEP_SIDE };
        if !self.parse_in_background {
            let outcome = read(file, keep);
            self.take_image(file.to_owned(), whole, outcome);
            return;
        }
        if self.images.sources.contains_key(file) {
            self.images.reloading.insert(file.to_owned());
        } else {
            self.images.sources.insert(file.to_owned(), Source::Loading);
        }
        let (sender, waker) = (self.images.sender.clone(), self.waker.clone());
        let file = file.to_owned();
        std::thread::spawn(move || {
            let outcome = read(&file, keep);
            if sender.send((file, whole, outcome)).is_ok() {
                waker();
            }
        });
    }

    fn take_image(
        &mut self,
        file: PathBuf,
        whole: bool,
        outcome: Result<(Picture, (u32, u32)), String>,
    ) {
        let source = match outcome {
            Ok((picture, natural)) => Source::Ready {
                picture: Arc::new(picture),
                modified: modified(&file),
                natural,
                whole,
            },
            Err(problem) => {
                self.log(&format!("{}: {problem}", file.display()));
                Source::Failed(modified(&file))
            }
        };
        // The parts that were made of the picture that was there are of
        // other pixels than those of this one.
        self.images.forget_scaled(&file);
        self.images.sources.insert(file, source);
    }

    /// Takes in the pictures that threads have read.
    pub(crate) fn images_poll(&mut self) {
        while let Ok((file, whole, outcome)) = self.images.done.try_recv() {
            // A file that was forgotten meanwhile is asked for again.
            let wanted = self.images.reloading.remove(&file)
                || matches!(self.images.sources.get(&file), Some(Source::Loading));
            if wanted {
                self.take_image(file, whole, outcome);
            }
        }
    }

    /// Gives the pictures of the buffers that the current frame shows the
    /// cells that they take in it: none in a frame whose frontend draws no
    /// pictures. Rows are counted with these from here on.
    pub(crate) fn place_images(&mut self) {
        // Before anything is placed: what is placed is drawn from what is
        // kept.
        self.forget_whole_images();
        let cell = self.frame().cell;
        let mut used = false;
        for id in self.frame().layout.leaves() {
            let buffer = self.windows[id].buffer;
            if self.buffers[buffer].images().is_empty() {
                continue;
            }
            if !used {
                used = true;
                self.images.layout += 1;
            }
            let width = self.text_width(id).saturating_sub(1).max(1);
            for index in 0..self.buffers[buffer].images().len() {
                let image = &self.buffers[buffer].images()[index];
                let placed = match cell {
                    None => None,
                    Some(cell) => {
                        let file = image.file.clone();
                        let max_cols = image.max_cols.map_or(width, |cols| cols.min(width));
                        let max_rows = image.max_rows;
                        let view = image.view;
                        // A picture that is looked at is read with more
                        // pixels than one that is only shown, if it has more.
                        let read_again = match self.images.sources.get(&file) {
                            None => true,
                            Some(Source::Ready {
                                picture,
                                natural,
                                whole: false,
                                ..
                            }) => {
                                view.is_some()
                                    && (picture.width, picture.height) != *natural
                                    && !self.images.reloading.contains(&file)
                            }
                            Some(_) => false,
                        };
                        if read_again {
                            self.load_image(&file, view.is_some());
                        }
                        match self.images.sources.get(&file) {
                            Some(Source::Ready {
                                picture, natural, ..
                            }) => {
                                let (picture, natural) = (Arc::clone(picture), *natural);
                                let kept = (picture.width, picture.height);
                                match view {
                                    None => {
                                        let (size, (cols, rows)) =
                                            fit(kept, cell, max_cols, max_rows);
                                        let image = self.images.scaled(&file, &picture, size, None);
                                        Some(Placed {
                                            image,
                                            cols,
                                            rows,
                                            shown: None,
                                        })
                                    }
                                    Some(view) => {
                                        let look =
                                            look(natural, kept, cell, max_cols, max_rows, view);
                                        // All of the picture at its own size
                                        // is the picture.
                                        let all = look.part == (0, 0, kept.0, kept.1);
                                        let part = (!all).then_some(look.part);
                                        let image =
                                            self.images.scaled(&file, &picture, look.size, part);
                                        Some(Placed {
                                            image,
                                            cols: look.cells.0,
                                            rows: look.cells.1,
                                            shown: Some(look.shown),
                                        })
                                    }
                                }
                            }
                            _ => None,
                        }
                    }
                };
                self.buffers[buffer].place_image(index, placed);
            }
        }
        if used {
            self.images.trim();
        }
    }

    /// Lets go of the pictures that were read to be looked at closely and
    /// that no buffer looks at any more: they are large. One that a buffer
    /// still shows is read again with the pixels that showing it needs,
    /// and stays as it is until that is done.
    fn forget_whole_images(&mut self) {
        let large = |source: &Source| {
            matches!(source, Source::Ready { picture, whole: true, .. }
                if picture.width.max(picture.height) > KEEP_SIDE)
        };
        if !self.images.sources.values().any(large) {
            return;
        }
        let files = |looked_at: bool| -> HashSet<PathBuf> {
            self.buffers
                .values()
                .flat_map(Buffer::images)
                .filter(|image| image.view.is_some() == looked_at)
                .map(|image| image.file.clone())
                .collect()
        };
        let (looked_at, shown) = (files(true), files(false));
        let gone: Vec<PathBuf> = self
            .images
            .sources
            .iter()
            .filter(|(file, source)| large(source) && !looked_at.contains(*file))
            .map(|(file, _)| file.clone())
            .collect();
        for file in gone {
            if !shown.contains(&file) {
                self.images.forget(&file);
            } else if !self.images.reloading.contains(&file) {
                self.load_image(&file, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Eight by eight pixels of one red, as a JPEG file.
    const RED_JPEG: &[u8] = &[
        0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00, 0xff, 0xdb, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02,
        0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04,
        0x05, 0x0a, 0x07, 0x07, 0x06, 0x08, 0x0c, 0x0a, 0x0c, 0x0c, 0x0b, 0x0a, 0x0b, 0x0b, 0x0d,
        0x0e, 0x12, 0x10, 0x0d, 0x0e, 0x11, 0x0e, 0x0b, 0x0b, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14,
        0x15, 0x15, 0x15, 0x0c, 0x0f, 0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xff,
        0xdb, 0x00, 0x43, 0x01, 0x03, 0x04, 0x04, 0x05, 0x04, 0x05, 0x09, 0x05, 0x05, 0x09, 0x14,
        0x0d, 0x0b, 0x0d, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x08,
        0x00, 0x08, 0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xff, 0xc4, 0x00,
        0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x07, 0xff, 0xc4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xc4, 0x00, 0x15,
        0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x07, 0x08, 0xff, 0xc4, 0x00, 0x14, 0x11, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xda, 0x00, 0x0c,
        0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3f, 0x00, 0x02, 0x19, 0x2e, 0x37, 0xff,
        0xd9,
    ];

    #[test]
    fn a_jpeg_is_decoded_to_its_size_and_colour() {
        let picture = decode(RED_JPEG).unwrap();
        assert_eq!((picture.width, picture.height), (8, 8));
        assert_eq!(picture.rgba.len(), 8 * 8 * 4);
        for pixel in picture.rgba.as_chunks::<4>().0 {
            // JPEG does not keep a colour to the last bit.
            assert!(pixel[0].abs_diff(200) < 8, "{pixel:?}");
            assert!(pixel[1].abs_diff(30) < 8, "{pixel:?}");
            assert!(pixel[2].abs_diff(30) < 8, "{pixel:?}");
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn a_picture_that_fits_keeps_its_size() {
        assert_eq!(fit((40, 20), (8, 16), 80, 16), ((40, 20), (5, 2)));
    }

    #[test]
    fn a_picture_is_scaled_to_the_side_that_fits_worse() {
        // Too wide: 10 columns of 8 pixels.
        assert_eq!(fit((160, 160), (8, 16), 10, 16), ((80, 80), (10, 5)));
        // Too high: 2 rows of 16 pixels.
        assert_eq!(fit((160, 160), (8, 16), 80, 2), ((32, 32), (4, 2)));
    }

    #[test]
    fn scaling_takes_the_mean_of_what_is_seen() {
        let picture = Picture {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 255, 0, 0, 255, //
                0, 0, 0, 0, 0, 0, 0, 0,
            ],
        };
        let small = scale(&picture, 1, 1);
        // The clear pixels have no colour to give: only their opacity counts.
        assert_eq!(small.rgba, [255, 0, 0, 127]);
    }

    #[test]
    fn a_part_of_a_picture_is_made_larger_as_it_is() {
        // Two pixels by two: red, green, blue, white.
        let picture = Picture {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, //
                0, 0, 255, 255, 255, 255, 255, 255,
            ],
        };
        // The right column, each pixel twice as wide and as high.
        let large = scale_part(&picture, (1, 0, 1, 2), 2, 4);
        assert_eq!((large.width, large.height), (2, 4));
        let pixel = |x: usize, y: usize| large.rgba[(y * 2 + x) * 4..][..4].to_vec();
        assert_eq!(pixel(0, 0), [0, 255, 0, 255]);
        assert_eq!(pixel(1, 1), [0, 255, 0, 255]);
        assert_eq!(pixel(0, 2), [255, 255, 255, 255]);
        assert_eq!(pixel(1, 3), [255, 255, 255, 255]);
    }

    fn view(zoom: u32, x: u32, y: u32) -> View {
        View {
            zoom,
            at: (Some(x), Some(y)),
        }
    }

    #[test]
    fn a_picture_that_is_looked_at_fits_or_fills_its_room() {
        // Room for 80 by 32 pixels. All of a picture of 160 by 160 fits at
        // a fifth of its size.
        let all = look((160, 160), (160, 160), (8, 16), 10, 2, view(0, 0, 0));
        assert_eq!(all.part, (0, 0, 160, 160));
        assert_eq!((all.size, all.cells), ((32, 32), (4, 2)));
        assert_eq!(all.shown.zoom, 200);
        // A small picture is not made larger to fit.
        let small = look((16, 16), (16, 16), (8, 16), 10, 2, view(0, 0, 0));
        assert_eq!((small.size, small.shown.zoom), ((16, 16), 1000));

        // At twice its size the room shows 40 by 16 of its pixels, around
        // the point that is asked for.
        let near = look((160, 160), (160, 160), (8, 16), 10, 2, view(2000, 80, 80));
        assert_eq!(near.part, (60, 72, 40, 16));
        assert_eq!((near.size, near.cells), ((80, 32), (10, 2)));
        assert_eq!((near.shown.width, near.shown.height), (40, 16));
        // The view stops at the sides of the picture.
        let corner = look((160, 160), (160, 160), (8, 16), 10, 2, view(2000, 0, 500));
        assert_eq!(corner.part, (0, 144, 40, 16));
        assert_eq!((corner.shown.x, corner.shown.y), (20, 152));
        // Without a point, the middle of the picture is in the middle.
        let middle = View {
            zoom: 2000,
            at: (None, None),
        };
        assert_eq!(
            look((160, 160), (160, 160), (8, 16), 10, 2, middle).part,
            near.part
        );
        // And so it is across where only how far down is said.
        let down = View {
            zoom: 2000,
            at: (None, Some(500)),
        };
        assert_eq!(
            look((160, 160), (160, 160), (8, 16), 10, 2, down).part,
            (60, 144, 40, 16)
        );
    }

    #[test]
    fn a_view_is_in_the_pixels_of_the_file_whatever_is_kept() {
        // A file of 400 by 400 that is kept with 100 by 100.
        let near = look((400, 400), (100, 100), (8, 16), 10, 2, view(1000, 200, 200));
        assert_eq!((near.shown.width, near.shown.height), (80, 32));
        assert_eq!(near.part, (40, 46, 20, 8));
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        assert!(decode(b"hello").is_err());
        assert!(decode(b"\x89PNG\r\n\x1a\nnonsense").is_err());
    }
}
