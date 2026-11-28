//! What is laid over the text of a window besides its syntax colours: the
//! current line, other occurrences of the symbol at point, words such as
//! TODO, whitespace that should not be there, diagnostics, and the labels
//! of places to jump to.

use std::collections::HashMap;
use std::ops::Range;

use amacs_proto::{FaceAttrs, FaceId};
use amacs_treesit::{Highlight, Highlights};

use crate::buffer::Buffer;
use crate::display::column_of;
use crate::editor::Editor;
use crate::faces::{self, Faces};
use crate::spell;
use crate::window::WindowId;

pub const HL_LINE_MODE: &str = "hl-line-mode";
pub const SYMBOL_HIGHLIGHT_MODE: &str = "symbol-highlight-mode";
pub const HL_TODO_MODE: &str = "hl-todo-mode";
pub const WHITESPACE_MODE: &str = "whitespace-mode";
pub const SHOW_PAREN_MODE: &str = "show-paren-mode";
pub const RAINBOW_DELIMITERS_MODE: &str = "rainbow-delimiters-mode";
/// How many faces there are for the depths of brackets, which are gone
/// through again from the first for deeper ones.
const RAINBOW_FACES: usize = 9;

/// The faces of a bracket and its partner, and of a bracket that has none
/// or one of another shape.
const PAREN_MATCH: &str = "show-paren-match";
const PAREN_MISMATCH: &str = "show-paren-mismatch";
/// How many lines before and after point are read for the partner of a
/// bracket where the syntax tree does not say.
const PAREN_REACH: usize = 400;

/// The brackets to mark for a place in a text, as last worked out: the
/// buffer, its tick and point, and the positions with whether they match.
pub(crate) type ParenMemo = Option<((crate::buffer::BufferId, u64, usize), Vec<(usize, bool)>)>;

/// The brackets with the faces of their depths that were last read from
/// a text without a syntax tree: the buffer, its tick and the chars shown,
/// and the brackets.
pub(crate) type RainbowMemo = Option<(
    (crate::buffer::BufferId, u64, Range<usize>),
    Vec<(usize, FaceId)>,
)>;

/// Words that stand out in comments.
const TODO_WORDS: &[&str] = &[
    "TODO", "FIXME", "HACK", "XXX", "BUG", "NOTE", "DONE", "FAIL", "TEMP", "REVIEW",
];

/// A key sequence shown over the text, to jump to where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Label {
    pub window: WindowId,
    /// Where in the window's buffer, or `None` for the window itself, whose
    /// label goes in its corner.
    pub pos: Option<usize>,
    /// The keys still to be pressed.
    pub keys: String,
}

/// The labels showing while the user picks a place.
#[derive(Debug, Default)]
pub(crate) struct Labels {
    pub entries: Vec<Label>,
    /// Whether the text under the labels is dimmed.
    pub dim: bool,
}

/// Whether a char is part of a symbol: a word char, or in Lisp also the
/// punctuation that names are made of there.
pub(crate) fn is_symbol_char(c: char, lisp: bool) -> bool {
    c.is_alphanumeric() || c == '_' || (lisp && "-?!*<>=/+:%&$~^.".contains(c))
}

/// The region as columns of lines, when it is a rectangle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rectangle {
    pub lines: Range<usize>,
    pub columns: Range<usize>,
}

/// Everything laid over one window's text.
pub(crate) struct Decorations<'a> {
    faces: &'a Faces,
    /// Faces laid over ranges of chars.
    ranges: Vec<(Range<usize>, FaceId)>,
    /// The buffer's spans that reach into what is shown, in order.
    spans: &'a [(Range<usize>, FaceAttrs)],
    /// The buffer's own default face, under everything, or the theme's.
    default: FaceId,
    /// The brackets that have the colour of their depth, in order of
    /// position, each with the face of that depth.
    rainbow: Vec<(usize, FaceId)>,
    /// The line to mark as current.
    hl_line: Option<usize>,
    /// The column that lines should end before, when whitespace is shown.
    whitespace: Option<usize>,
    /// Point, where trailing whitespace is still being typed.
    point: usize,
    pub region: Range<usize>,
    pub rectangle: Option<Rectangle>,
    /// Labels in this window, by position, and whether the text is dimmed.
    pub labels: Vec<(Option<usize>, &'a str)>,
    dim: bool,
    /// Combined faces already looked up: by base face, a bit for each of
    /// the built-in faces laid over it, and the one other face, if any.
    memo: HashMap<(FaceId, u64, Option<FaceId>), FaceId>,
}

/// What is known about a row when its chars are drawn.
pub(crate) struct RowContext {
    /// Index of the line the row is part of.
    pub line: usize,
    /// Display column of the row's first char in its line.
    pub base_column: usize,
    /// Where the line's trailing whitespace starts, and where the line ends.
    pub trailing_from: usize,
    pub line_end: usize,
}

impl Editor {
    fn mode_on(&self, buffer: &Buffer, mode: &str) -> bool {
        buffer.minor_modes.iter().any(|name| name == mode)
            || self
                .script
                .global_minor_modes
                .iter()
                .any(|name| name == mode)
    }

    /// The symbol that point is in or next to, in the current buffer.
    pub(crate) fn symbol_range_at(&self, buffer: &Buffer, point: usize) -> Range<usize> {
        let lisp = buffer
            .language()
            .is_some_and(|language| language.indent == amacs_treesit::IndentStyle::Lisp);
        let text = buffer.text();
        let before = text
            .chars_before(point)
            .take_while(|c| is_symbol_char(*c, lisp))
            .count();
        let after = text
            .chars_from(point)
            .take_while(|c| is_symbol_char(*c, lisp))
            .count();
        point - before..point + after
    }

    /// The brackets to mark when point is at `point`: the closing bracket
    /// before point with the one that opens it, or else the opening
    /// bracket at point with the one that closes it, each with whether the
    /// two match. A bracket without a partner is marked alone, as not
    /// matching. Nothing for a bracket in a string or a comment, nor where
    /// the partner may be further away than is read.
    fn paren_marks(&self, id: crate::buffer::BufferId, point: usize) -> Vec<(usize, bool)> {
        let buffer = &self.buffers[id];
        let text = buffer.text();
        let is_closer = |c| matches!(c, ')' | ']' | '}');
        let is_opener = |c| matches!(c, '(' | '[' | '{');
        let at = if point > 0 && text.char_at(point - 1).is_some_and(is_closer) {
            point - 1
        } else if text.char_at(point).is_some_and(is_opener) {
            point
        } else {
            return Vec::new();
        };
        let key = (id, buffer.tick(), point);
        if let Some((known, marks)) = &*self.paren_memo.borrow()
            && *known == key
        {
            return marks.clone();
        }
        // The syntax tree knows the partner at once, if it has one. Where
        // there is no tree, or it has none, as in code with errors, the
        // text around is read, not far: a partner further away is not
        // found, and then nothing is marked.
        let marks = if let Some(other) = buffer.syntax_bracket_partner(at) {
            vec![(at, true), (other, true)]
        } else {
            let syntax = crate::sexp::SexpSyntax::of(buffer);
            let tree = crate::sexp::Tree::within(text, &syntax, at, PAREN_REACH);
            match tree.bracket_at(text, at) {
                Some(crate::sexp::Bracket::Partner(other)) => vec![(at, true), (other, true)],
                Some(crate::sexp::Bracket::Wrong(other)) => vec![(at, false), (other, false)],
                Some(crate::sexp::Bracket::Alone) => vec![(at, false)],
                None => Vec::new(),
            }
        };
        *self.paren_memo.borrow_mut() = Some((key, marks.clone()));
        marks
    }

    /// The brackets among the chars `shown` of a buffer, each with the
    /// face of its depth: 1 for a bracket that no other is around, and
    /// both brackets of a pair the same. Brackets in strings and comments
    /// are text. With a syntax tree, the depth at the first char is the
    /// tree's and the brackets are those that the highlights do not have
    /// as text. Without, the text around is read, not far: in a very long
    /// list the depths are then counted from where the reading starts.
    fn rainbow_marks(
        &self,
        id: crate::buffer::BufferId,
        shown: Range<usize>,
        highlights: Option<&Highlights>,
    ) -> Vec<(usize, FaceId)> {
        let buffer = &self.buffers[id];
        let text = buffer.text();
        let faces: Vec<FaceId> = (1..=RAINBOW_FACES)
            .filter_map(|depth| {
                self.faces
                    .face_id(&format!("rainbow-delimiters-depth-{depth}"))
            })
            .collect();
        if faces.is_empty() {
            return Vec::new();
        }
        let face = |depth: usize| faces[(depth.max(1) - 1) % faces.len()];
        let mut marks = Vec::new();
        match (buffer.syntax_bracket_depth(shown.start), highlights) {
            (Some(mut depth), Some(highlights)) => {
                let mut byte = text.char_to_byte(shown.start);
                for (offset, c) in text.chars_from(shown.start).take(shown.len()).enumerate() {
                    let opener = matches!(c, '(' | '[' | '{');
                    if (opener || matches!(c, ')' | ']' | '}'))
                        && !matches!(
                            highlights.get(byte),
                            Some(
                                Highlight::String
                                    | Highlight::Comment
                                    | Highlight::Doc
                                    | Highlight::Escape
                                    | Highlight::Regexp
                            )
                        )
                    {
                        if opener {
                            depth += 1;
                            marks.push((shown.start + offset, face(depth)));
                        } else {
                            marks.push((shown.start + offset, face(depth)));
                            depth = depth.saturating_sub(1);
                        }
                    }
                    byte += c.len_utf8();
                }
            }
            _ => {
                // What was read is good until the text or what is shown of
                // it changes: moving point costs nothing.
                let key = (id, buffer.tick(), shown.clone());
                if let Some((known, marks)) = &*self.rainbow_memo.borrow()
                    && *known == key
                {
                    return marks.clone();
                }
                let syntax = crate::sexp::SexpSyntax::of(buffer);
                let tree = crate::sexp::Tree::within(text, &syntax, shown.start, PAREN_REACH);
                marks = tree
                    .brackets()
                    .into_iter()
                    .filter(|(pos, _)| shown.contains(pos))
                    .map(|(pos, depth)| (pos, face(depth)))
                    .collect();
                marks.sort_unstable_by_key(|(pos, _)| *pos);
                *self.rainbow_memo.borrow_mut() = Some((key, marks.clone()));
            }
        }
        marks
    }

    /// Says in the echo area what the closing bracket before point opens
    /// with, when that is above what the selected window shows: the line
    /// of the opening bracket, and the line before it where the bracket
    /// is alone on its own. Nothing is said over a message that is there,
    /// nor while the minibuffer is in use.
    pub(crate) fn show_paren_context(&mut self) {
        let id = self.selected();
        if self.echo().is_some() || self.minibuffer.is_some() || id == self.minibuffer_window() {
            return;
        }
        let window = &self.windows[id];
        let buffer_id = window.buffer;
        let buffer = &self.buffers[buffer_id];
        if !self.mode_on(buffer, SHOW_PAREN_MODE) {
            return;
        }
        let point = buffer.marker(window.point);
        let text = buffer.text();
        if point == 0 || !matches!(text.char_at(point - 1), Some(')' | ']' | '}')) {
            return;
        }
        let Some(&(open, true)) = self.paren_marks(buffer_id, point).get(1) else {
            return;
        };
        // Where the window starts once point is in sight.
        self.scroll_to_point(id);
        let window = &self.windows[id];
        let buffer = &self.buffers[buffer_id];
        let text = buffer.text();
        if open >= buffer.marker(window.start).max(buffer.bounds().start) {
            return;
        }
        let line = text.line_of(open);
        let of = |line: usize| text.slice(text.line_start(line)..text.line_end(line));
        let mut context = of(line).trim().to_owned();
        // A bracket alone on its line says little: the line before says
        // what it opens.
        if context.chars().count() == 1
            && let Some(before) = (0..line).rev().map(of).find(|line| !line.trim().is_empty())
        {
            context = format!("{} {context}", before.trim());
        }
        self.message(format!("Matches {context}"));
    }

    /// Works out what is laid over the chars `shown` of a window.
    pub(crate) fn decorations(
        &self,
        id: WindowId,
        shown: Range<usize>,
        highlights: Option<&Highlights>,
    ) -> Decorations<'_> {
        let window = &self.windows[id];
        let buffer = &self.buffers[window.buffer];
        let text = buffer.text();
        let point = buffer.marker(window.point);
        let selected = id == self.selected();
        let mut ranges: Vec<(Range<usize>, FaceId)> = Vec::new();

        // Symbols and words: one pass over what is shown.
        let lisp = buffer
            .language()
            .is_some_and(|language| language.indent == amacs_treesit::IndentStyle::Lisp);
        let symbol = if selected && self.mode_on(buffer, SYMBOL_HIGHLIGHT_MODE) {
            let range = self.symbol_range_at(buffer, point);
            Some(text.slice(range)).filter(|symbol| symbol.chars().count() >= 2)
        } else {
            None
        };
        let todo = self.mode_on(buffer, HL_TODO_MODE);
        if symbol.is_some() || todo {
            let mut word = String::new();
            let (mut word_start, mut word_byte) = (shown.start, 0);
            let mut byte = text.char_to_byte(shown.start);
            let chars = text.chars_from(shown.start).take(shown.len());
            for (offset, c) in chars.chain(Some('\n')).enumerate() {
                if is_symbol_char(c, lisp) {
                    if word.is_empty() {
                        (word_start, word_byte) = (shown.start + offset, byte);
                    }
                    word.push(c);
                } else if !word.is_empty() {
                    let range = word_start..shown.start + offset;
                    if symbol.as_deref() == Some(word.as_str()) {
                        ranges.push((range.clone(), faces::SYMBOL_HIGHLIGHT));
                    }
                    // In code that is highlighted, only comments count.
                    let in_comment = highlights.is_none_or(|found| {
                        matches!(
                            found.get(word_byte),
                            Some(Highlight::Comment | Highlight::Doc)
                        )
                    });
                    if todo && in_comment && TODO_WORDS.contains(&word.as_str()) {
                        ranges.push((range, faces::TODO));
                    }
                    word.clear();
                }
                byte += c.len_utf8();
            }
        }

        // Words that no dictionary knows, as far as is known by now.
        if self.mode_on(buffer, spell::SPELL_MODE) && !buffer.read_only {
            let languages = self.spell_languages(window.buffer);
            let places = self.spell_places(window.buffer);
            let byte = text.char_to_byte(shown.start);
            let chars = text.chars_from(shown.start);
            let words = if languages.is_empty() {
                Vec::new()
            } else {
                spell::words(chars, shown.start, byte, shown.len())
            };
            for word in words {
                // A word that is being typed is not wrong yet.
                let typing = selected && word.range.end == point;
                if !typing
                    && places.has(highlights, word.byte)
                    && self.spell.wrong(&languages, window.buffer, &word.text)
                {
                    ranges.push((word.range, faces::MISSPELLED));
                }
            }
        }

        // The most serious diagnostic on a char is the one shown, so the
        // less serious go first and are laid under.
        let mut diagnostics: Vec<_> = buffer
            .diagnostics()
            .map(|(range, diagnostic)| {
                (
                    range.start..range.end.max(range.start + 1),
                    diagnostic.severity,
                )
            })
            .filter(|(range, _)| range.start <= shown.end && range.end > shown.start)
            .collect();
        diagnostics.sort_by_key(|(_, severity)| std::cmp::Reverse(*severity));
        ranges.extend(diagnostics.into_iter().map(|(range, severity)| {
            let face = FaceId(faces::DIAGNOSTIC_ERROR.0 + severity as u32);
            (range, face)
        }));

        // What code has laid over the text goes on top of the rest.
        ranges.extend(
            buffer
                .text_faces()
                .iter()
                .filter(|(range, _)| range.start < shown.end && range.end > shown.start)
                .filter_map(|(range, name)| Some((range.clone(), self.faces.face_id(name)?))),
        );

        // The bracket at point and its partner, over all else.
        if selected && self.mode_on(buffer, SHOW_PAREN_MODE) {
            for (pos, matches) in self.paren_marks(window.buffer, point) {
                let name = if matches { PAREN_MATCH } else { PAREN_MISMATCH };
                if shown.contains(&pos)
                    && let Some(face) = self.faces.face_id(name)
                {
                    ranges.push((pos..pos + 1, face));
                }
            }
        }

        let region = match buffer.mark() {
            Some(mark) if buffer.mark_active && selected => mark.min(point)..mark.max(point),
            _ => 0..0,
        };
        let rectangle = (buffer.rectangle_mark && !region.is_empty()).then(|| {
            let tab = buffer.tab_width;
            let (a, b) = (
                column_of(text, region.start, tab),
                column_of(text, region.end, tab),
            );
            Rectangle {
                lines: text.line_of(region.start)..text.line_of(region.end) + 1,
                columns: a.min(b)..a.max(b),
            }
        });
        let whitespace = self.mode_on(buffer, WHITESPACE_MODE).then(|| {
            match self.option_for(window.buffer, "whitespace-line-column") {
                Some(crate::script::Value::Int(column)) if column > 0 => column as usize,
                _ => usize::MAX,
            }
        });
        let (labels, dim) = match &self.labels {
            Some(labels) => (
                labels
                    .entries
                    .iter()
                    .filter(|label| label.window == id)
                    .map(|label| (label.pos, label.keys.as_str()))
                    .collect(),
                labels.dim,
            ),
            None => (Vec::new(), false),
        };
        let spans = buffer.spans();
        let first = spans.partition_point(|(span, _)| span.end <= shown.start);
        let last = spans.partition_point(|(span, _)| span.start < shown.end);
        let default = buffer
            .default_face()
            .and_then(|name| self.faces.face_id(name))
            .unwrap_or(faces::DEFAULT);
        Decorations {
            faces: &self.faces,
            ranges,
            spans: &spans[first..last.max(first)],
            rainbow: if self.mode_on(buffer, RAINBOW_DELIMITERS_MODE) {
                self.rainbow_marks(window.buffer, shown.clone(), highlights)
            } else {
                Vec::new()
            },
            default,
            hl_line: self
                .mode_on(buffer, HL_LINE_MODE)
                .then(|| text.line_of(point)),
            whitespace,
            point,
            region,
            rectangle,
            labels,
            dim,
            memo: HashMap::new(),
        }
    }
}

impl Decorations<'_> {
    /// Whether a char is in the region. `column` is its column in its line.
    pub fn in_region(&self, pos: usize, line: usize, column: usize) -> bool {
        match &self.rectangle {
            Some(rectangle) => {
                rectangle.lines.contains(&line) && rectangle.columns.contains(&column)
            }
            None => self.region.contains(&pos),
        }
    }

    /// The face of `base` with `over` laid over it.
    fn combine(&mut self, base: FaceId, over: &[FaceId]) -> FaceId {
        if over.is_empty() {
            return base;
        }
        // The built-in faces have small ids and are remembered by a bit
        // each, with one other face beside them, as that of a bracket's
        // depth; more of the others are looked up every time.
        let mut other = None;
        for face in over.iter().filter(|face| face.0 >= 64) {
            if other.replace(*face).is_some() {
                return self.faces.overlay(base, over);
            }
        }
        let bits = over
            .iter()
            .filter(|face| face.0 < 64)
            .fold(0u64, |bits, face| bits | 1 << face.0);
        let faces = self.faces;
        *self
            .memo
            .entry((base, bits, other))
            .or_insert_with(|| faces.overlay(base, over))
    }

    /// The face a char is drawn in, given the face its syntax gives it.
    pub fn face(&mut self, base: FaceId, pos: usize, row: &RowContext, column: usize) -> FaceId {
        if self.in_region(pos, row.line, row.base_column + column) {
            return faces::REGION;
        }
        // A char with no syntax face of its own takes the buffer's default.
        let base = if base == faces::DEFAULT {
            self.default
        } else {
            base
        };
        let mut over = [faces::DEFAULT; 12];
        let mut count = 0;
        let mut add = |face: FaceId| {
            if count < over.len() {
                over[count] = face;
                count += 1;
            }
        };
        if self.dim {
            add(faces::JUMP_BACKGROUND);
        }
        if self.hl_line == Some(row.line) {
            add(faces::HL_LINE);
        }
        if let Some(limit) = self.whitespace {
            if row.base_column + column >= limit {
                add(faces::LONG_LINE);
            }
            // Not on the line where point is at the end of it, since
            // there the whitespace is still being typed.
            let typing = (row.trailing_from..=row.line_end).contains(&self.point);
            if pos >= row.trailing_from && !typing {
                add(faces::TRAILING_WHITESPACE);
            }
        }
        // Under what is laid over ranges, so that the bracket at point
        // and its partner are still marked.
        if !self.rainbow.is_empty()
            && let Ok(index) = self.rainbow.binary_search_by_key(&pos, |(at, _)| *at)
        {
            add(self.rainbow[index].1);
        }
        for (range, face) in &self.ranges {
            if range.contains(&pos) {
                add(*face);
            }
        }
        let face = self.combine(base, &over[..count]);
        // The span at the position, if any, by bisection: the spans are in
        // order and apart.
        let index = self.spans.partition_point(|(span, _)| span.end <= pos);
        match self.spans.get(index) {
            Some((span, attrs)) if span.contains(&pos) => self.faces.with_attrs(face, *attrs),
            _ => face,
        }
    }

    /// The face of the cells after the end of a line's text.
    pub fn fill(&mut self, line: usize) -> FaceId {
        if self.hl_line == Some(line) {
            self.combine(self.default, &[faces::HL_LINE])
        } else {
            self.default
        }
    }
}
