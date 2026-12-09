use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::SystemTime;

use amacs_proto::FaceAttrs;
use amacs_text::{Edit, MarkerId, MarkerSet, Text, Transaction, UndoTree};
use amacs_treesit::{Highlights, IndentParams, Language, Syntax};
use slotmap::new_key_type;

use crate::error::{CmdError, CmdResult};
use crate::faces::Severity;
use crate::fold::Folds;
use crate::lsp::{Document, TextChange, lsp_position};
use crate::script::{FUNDAMENTAL_MODE, Value};
use crate::undo_journal::{self, UndoJournal};

new_key_type! {
    pub struct BufferId;
}

/// Consecutive single-char insertions are undone in groups of this size.
const AMALGAMATION_LIMIT: usize = 20;

/// Whether and how line numbers are shown beside the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineNumbers {
    #[default]
    Off,
    Absolute,
    /// Distances from the line that point is on, which shows its own number.
    Relative,
}

/// Something a language server has to say about a stretch of text.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    start: MarkerId,
    end: MarkerId,
    pub severity: Severity,
    pub message: String,
    /// Who says so, such as `rustc`.
    pub source: String,
    /// The diagnostic as the server sent it, which is how it wants to be
    /// told about it again.
    pub raw: serde_json::Value,
}

/// A diagnostic to put on a buffer, with its range in chars.
pub struct NewDiagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    pub source: String,
    pub raw: serde_json::Value,
}

/// Text being edited, with the state that belongs to the text rather than to
/// any window showing it.
#[derive(Debug)]
pub struct Buffer {
    pub name: String,
    pub file: Option<PathBuf>,
    /// Modification time of `file` when it was last read or written, to
    /// notice changes made by other programs.
    pub disk_mtime: Option<SystemTime>,
    /// The buffer was read from its file without being shown, so the hooks
    /// that choose its mode have yet to run.
    pub(crate) needs_file_hook: bool,
    /// Tokens of the clients waiting for this buffer to be finished.
    pub waiters: Vec<u64>,
    /// The text's tick when it was last auto-saved, if it has been.
    pub auto_saved_tick: Option<u64>,
    pub read_only: bool,
    /// The directory that relative file names are taken from in this
    /// buffer, when that is not the directory of its file: for buffers
    /// that show a directory or what a program wrote about one.
    pub directory: Option<PathBuf>,
    /// Text that the mode line shows after the modes, for code that has
    /// something to say about the buffer: the state of an agent, the title
    /// of a terminal.
    pub mode_line: Option<String>,
    /// A face whose colours are the buffer's default, in place of the
    /// theme's: the background of a terminal, say. `None` is the theme.
    default_face: Option<String>,
    /// Faces laid over stretches of the text by code, with their names.
    text_faces: Vec<(Range<usize>, String)>,
    /// Colours and attributes laid over stretches of the text without a
    /// face of a name: sorted by start and never overlapping, so that the
    /// one at a position is found by bisection. A terminal's screen is
    /// drawn with these.
    spans: Vec<(Range<usize>, FaceAttrs)>,
    /// Marks beside lines, by line counted from 0, each the name of the
    /// face it is drawn in: what differs from the last commit, for one.
    line_signs: HashMap<usize, String>,
    /// The lines that are not shown.
    folds: Folds,
    /// The part of the text that is all there is while the buffer is
    /// narrowed: markers at its start, which stays before text inserted at
    /// it, and at its end, which goes after such text.
    restriction: Option<(MarkerId, MarkerId)>,
    /// Restrictions kept by `save-restriction` to be put back, by number:
    /// markers that follow the edits made meanwhile, or `None` for none.
    saved_restrictions: HashMap<u64, Option<(MarkerId, MarkerId)>>,
    next_saved_restriction: u64,
    /// The pictures shown under lines, in the order of their anchors.
    images: Vec<crate::image::BufferImage>,
    /// Copied from the `tab-width` option whenever options change.
    pub tab_width: usize,
    /// Copied from the `body-width` option: how wide the column in the
    /// middle of the window is that the text is shown in, or `None` for
    /// text across the window.
    pub body_width: Option<usize>,
    /// Copied from the `line-numbers` option.
    pub line_numbers: LineNumbers,
    /// Copied from the `indent-offset` option: columns per level.
    pub indent_offset: usize,
    /// Copied from the `indent-tabs-mode` option: indent with tabs.
    pub indent_tabs: bool,
    /// The language of the text, which decides highlighting and indentation.
    language: Option<&'static Language>,
    syntax: Option<Syntax>,
    /// The buffer's link to a language server, if it has one.
    pub(crate) document: Option<Document>,
    diagnostics: Vec<Diagnostic>,
    pub major_mode: String,
    /// Buffer-local minor modes, in the order they were enabled.
    pub minor_modes: Vec<String>,
    /// Buffer-local option values.
    pub locals: HashMap<String, Value>,
    text: Text,
    markers: MarkerSet,
    undo: UndoTree,
    /// Where the undo history is written, for a buffer whose history is
    /// kept on disk.
    undo_journal: Option<UndoJournal>,
    /// The state that the text was in when the editor last had this file
    /// and stopped without saving it: what `recover-this-file` goes to.
    unsaved_state: Option<usize>,
    /// Edits made by the command that is currently running.
    pending: Option<Transaction>,
    /// Point when the running command started, for the undo record.
    undo_point: Option<usize>,
    amalgamated: usize,
    /// Point and window start to use when the buffer is next shown in a window.
    saved_point: MarkerId,
    saved_start: MarkerId,
    mark: MarkerId,
    mark_set: bool,
    pub mark_active: bool,
    /// The active region is the rectangle whose corners are point and mark.
    pub rectangle_mark: bool,
    /// Incremented on every change to the text.
    tick: u64,
}

/// Whether changes made one after the other all lie within a part of a
/// text: each is a position, how many chars are taken out there and how
/// many are put in. The part grows and shrinks with them.
fn steps_within(bounds: &Range<usize>, steps: impl Iterator<Item = (usize, usize, usize)>) -> bool {
    let mut end = bounds.end;
    for (pos, removed, added) in steps {
        if pos < bounds.start || pos + removed > end {
            return false;
        }
        end = end - removed + added;
    }
    true
}

impl Buffer {
    pub fn new(name: impl Into<String>) -> Self {
        Self::with_text(name, Text::new())
    }

    pub fn with_text(name: impl Into<String>, text: Text) -> Self {
        let mut markers = MarkerSet::new();
        Self {
            name: name.into(),
            file: None,
            disk_mtime: None,
            needs_file_hook: false,
            waiters: Vec::new(),
            auto_saved_tick: None,
            read_only: false,
            directory: None,
            mode_line: None,
            default_face: None,
            text_faces: Vec::new(),
            images: Vec::new(),
            spans: Vec::new(),
            line_signs: HashMap::new(),
            folds: Folds::new(),
            restriction: None,
            saved_restrictions: HashMap::new(),
            next_saved_restriction: 0,
            tab_width: 8,
            body_width: None,
            line_numbers: LineNumbers::Off,
            indent_offset: 4,
            indent_tabs: false,
            language: None,
            syntax: None,
            document: None,
            diagnostics: Vec::new(),
            major_mode: FUNDAMENTAL_MODE.to_owned(),
            minor_modes: Vec::new(),
            locals: HashMap::new(),
            saved_point: markers.create(0, false),
            saved_start: markers.create(0, false),
            mark: markers.create(0, false),
            mark_set: false,
            mark_active: false,
            rectangle_mark: false,
            text,
            markers,
            undo: UndoTree::new(),
            undo_journal: None,
            unsaved_state: None,
            pending: None,
            undo_point: None,
            amalgamated: 0,
            tick: 0,
        }
    }

    /// How the text flows into rows in a window: by the width of its tabs,
    /// and between words while `visual-line-mode` is on in the buffer.
    pub fn flow(&self) -> crate::display::Flow<'_> {
        let on = |name: &str| self.minor_modes.iter().any(|mode| mode == name);
        let hide_markup = on(crate::display::HIDE_MARKUP_MODE);
        crate::display::Flow {
            headings: match &self.syntax {
                Some(syntax) if on(crate::display::ORG_INDENT_MODE) => syntax.headings(),
                _ => &[],
            },
            folds: &self.folds,
            images: &self.images,
            hidden: match &self.syntax {
                Some(syntax) if hide_markup => syntax.markup(),
                _ => &[],
            },
            reveal: (0, 0),
            bounds: {
                let bounds = self.bounds();
                (bounds.start, bounds.end)
            },
            indent_step: crate::display::DEFAULT_INDENT_STEP,
            tab_width: self.tab_width,
            // A column is narrow: its lines are broken between words.
            words: self.body_width.is_some()
                || self
                    .minor_modes
                    .iter()
                    .any(|mode| mode == crate::display::VISUAL_LINE_MODE),
        }
    }

    pub fn text(&self) -> &Text {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn is_modified(&self) -> bool {
        self.pending.is_some() || !self.undo.is_at_saved()
    }

    pub fn mark_saved(&mut self) {
        let text = &self.text;
        self.undo.mark_saved(|| text.content_hash());
    }

    /// Makes the buffer count as modified even with no edits, for text that
    /// does not match any file on disk.
    pub fn mark_unsaved(&mut self) {
        self.undo.clear_saved();
    }

    // Syntax

    pub fn language(&self) -> Option<&'static Language> {
        self.language
    }

    /// Sets the language of the text. Its syntax tree is built when next
    /// needed.
    pub fn set_language(&mut self, language: Option<&'static Language>) {
        self.language = language;
        self.syntax = language.and_then(Syntax::new);
    }

    /// Says which words mark a heading as still to do and which as done,
    /// for a language that has such headings, as Org has. Setting the
    /// language anew forgets them.
    pub fn set_syntax_keywords(&mut self, not_done: Vec<String>, done: Vec<String>) {
        if let Some(syntax) = &mut self.syntax {
            syntax.set_keywords(not_done, done);
        }
    }

    /// Whether the text has a syntax tree, which takes a language with a
    /// grammar.
    pub fn has_syntax(&self) -> bool {
        self.syntax.is_some()
    }

    /// Brings the syntax tree up to date with the text.
    pub fn update_syntax(&mut self) {
        let hide_markup = self.minor_modes.iter().any(|mode| {
            mode == crate::display::HIDE_MARKUP_MODE || mode == crate::display::ORG_INDENT_MODE
        });
        if let Some(syntax) = &mut self.syntax {
            syntax.update(&self.text);
            if hide_markup {
                syntax.update_markup(&self.text);
            }
        }
    }

    /// Brings the syntax tree up to date for drawing, without waiting for
    /// a parse that takes long: text with syntax errors is parsed on
    /// another thread, which calls `notify` when the tree is there, and
    /// is drawn from the tree of before until then.
    pub fn update_syntax_soon(&mut self, notify: &amacs_treesit::Notify) {
        let hide_markup = self.minor_modes.iter().any(|mode| {
            mode == crate::display::HIDE_MARKUP_MODE || mode == crate::display::ORG_INDENT_MODE
        });
        if let Some(syntax) = &mut self.syntax {
            syntax.update_soon(&self.text, notify);
            if hide_markup {
                syntax.update_markup(&self.text);
            }
        }
    }

    /// Whether another thread is parsing the text for its syntax tree.
    pub fn is_parsing(&self) -> bool {
        self.syntax.as_ref().is_some_and(Syntax::is_parsing)
    }

    /// Syntax highlights for a range of bytes. The tree must be up to date.
    pub fn highlights(&self, range: Range<usize>) -> Option<Highlights> {
        Some(self.syntax.as_ref()?.highlights(&self.text, range))
    }

    /// The named nodes of the syntax tree that hold a position, from the
    /// innermost out: each with its kind and its range. Empty for a buffer
    /// without a grammar, or while the tree is being made anew.
    pub fn syntax_nodes_at(&self, pos: usize) -> Vec<(String, Range<usize>)> {
        let Some(syntax) = &self.syntax else {
            return Vec::new();
        };
        let pos = pos.min(self.text.len());
        let byte = self.text.char_to_byte(pos);
        syntax
            .nodes_at(byte)
            .into_iter()
            .map(|(kind, bytes)| {
                let start = self.text.byte_to_char(bytes.start);
                let end = self.text.byte_to_char(bytes.end.min(self.text.len_bytes()));
                (kind, start..end)
            })
            .collect()
    }

    /// Where the bracket at a position has its partner, by the syntax
    /// tree: see [`Syntax::bracket_partner`]. `None` also for a buffer
    /// without a grammar.
    pub fn syntax_bracket_partner(&self, pos: usize) -> Option<usize> {
        let syntax = self.syntax.as_ref()?;
        if pos >= self.text.len() {
            return None;
        }
        let byte = syntax.bracket_partner(self.text.char_to_byte(pos))?;
        Some(self.text.byte_to_char(byte))
    }

    /// How many pairs of brackets are open at a position, by the syntax
    /// tree: see [`Syntax::bracket_depth`]. `None` for a buffer without a
    /// grammar, and while its tree is made anew.
    pub fn syntax_bracket_depth(&self, pos: usize) -> Option<usize> {
        let syntax = self.syntax.as_ref()?;
        syntax.bracket_depth(self.text.char_to_byte(pos.min(self.text.len())))
    }

    pub fn indent_params(&self) -> IndentParams {
        IndentParams {
            offset: self.indent_offset,
            tab_width: self.tab_width,
        }
    }

    /// The column that the syntax tree says a line should be indented to.
    /// The tree must be up to date.
    pub fn syntax_indent(&self, line: usize) -> Option<usize> {
        self.syntax
            .as_ref()?
            .indent_column(&self.text, line, self.indent_params())
    }

    // Diagnostics

    /// Replaces the buffer's diagnostics.
    pub fn set_diagnostics(&mut self, diagnostics: Vec<NewDiagnostic>) {
        for old in std::mem::take(&mut self.diagnostics) {
            self.markers.remove(old.start);
            self.markers.remove(old.end);
        }
        let len = self.text.len();
        self.diagnostics = diagnostics
            .into_iter()
            .map(|new| Diagnostic {
                start: self.markers.create(new.range.start.min(len), true),
                end: self.markers.create(new.range.end.min(len), false),
                severity: new.severity,
                message: new.message,
                source: new.source,
                raw: new.raw,
            })
            .collect();
    }

    /// The diagnostics with where they are now, in the order they came.
    pub fn diagnostics(&self) -> impl Iterator<Item = (Range<usize>, &Diagnostic)> {
        self.diagnostics.iter().map(|diagnostic| {
            let start = self.markers.get(diagnostic.start);
            // Text deleted around a diagnostic can leave its end before
            // its start.
            let end = self.markers.get(diagnostic.end).max(start);
            (start..end, diagnostic)
        })
    }

    /// The diagnostics that cover `pos`, most serious first. One with no
    /// extent covers the char at its position.
    pub fn diagnostics_at(&self, pos: usize) -> Vec<&Diagnostic> {
        let mut found: Vec<&Diagnostic> = self
            .diagnostics()
            .filter(|(range, _)| range.start <= pos && pos < range.end.max(range.start + 1))
            .map(|(_, diagnostic)| diagnostic)
            .collect();
        found.sort_by_key(|diagnostic| diagnostic.severity);
        found
    }

    // Markers

    pub fn create_marker(&mut self, pos: usize) -> MarkerId {
        self.markers.create(pos.min(self.len()), false)
    }

    /// Creates a marker that, with `advances`, stays after text inserted
    /// exactly at it.
    pub fn create_marker_with(&mut self, pos: usize, advances: bool) -> MarkerId {
        self.markers.create(pos.min(self.len()), advances)
    }

    /// How many markers the buffer has, its own among them.
    #[cfg(test)]
    pub(crate) fn marker_count(&self) -> usize {
        self.markers.len()
    }

    pub fn remove_marker(&mut self, id: MarkerId) {
        self.markers.remove(id);
    }

    pub fn marker(&self, id: MarkerId) -> usize {
        self.markers.get(id)
    }

    pub fn set_marker(&mut self, id: MarkerId, pos: usize) {
        self.markers.set(id, pos.min(self.text.len()));
    }

    // Narrowing

    /// The part of the text that commands see: all of it, or the part the
    /// buffer is narrowed to.
    pub fn bounds(&self) -> Range<usize> {
        match self.restriction {
            Some((start, end)) => self.markers.get(start)..self.markers.get(end),
            None => 0..self.text.len(),
        }
    }

    /// Whether the buffer is narrowed to a part of its text.
    pub fn is_narrowed(&self) -> bool {
        self.restriction.is_some()
    }

    /// Narrows the buffer to a part of its text, which is then all that
    /// commands see and windows show until [`Buffer::widen`]. The part is
    /// taken within the whole text, not within an earlier restriction.
    pub fn narrow(&mut self, range: Range<usize>) {
        self.widen();
        let len = self.text.len();
        let (a, b) = (range.start.min(len), range.end.min(len));
        let start = self.markers.create(a.min(b), false);
        let end = self.markers.create(a.max(b), true);
        self.restriction = Some((start, end));
    }

    /// Makes the whole text seen again.
    pub fn widen(&mut self) {
        if let Some((start, end)) = self.restriction.take() {
            self.markers.remove(start);
            self.markers.remove(end);
        }
    }

    /// Keeps the restriction as it is, to be put back by
    /// [`Buffer::restore_restriction`] with the number returned. Its ends
    /// follow the edits made in between.
    pub fn save_restriction(&mut self) -> u64 {
        let kept = self.restriction.map(|(start, end)| {
            let (start, end) = (self.markers.get(start), self.markers.get(end));
            (
                self.markers.create(start, false),
                self.markers.create(end, true),
            )
        });
        let number = self.next_saved_restriction;
        self.next_saved_restriction += 1;
        self.saved_restrictions.insert(number, kept);
        number
    }

    /// Puts back a restriction kept by [`Buffer::save_restriction`].
    /// Returns false for a number that is not kept.
    pub fn restore_restriction(&mut self, number: u64) -> bool {
        let Some(kept) = self.saved_restrictions.remove(&number) else {
            return false;
        };
        self.widen();
        self.restriction = kept;
        true
    }

    /// A position brought within the part of the text that commands see.
    pub fn clamp(&self, pos: usize) -> usize {
        let bounds = self.bounds();
        pos.clamp(bounds.start, bounds.end)
    }

    fn check_within(&self, range: &Range<usize>) -> CmdResult {
        let bounds = self.bounds();
        if range.start < bounds.start || range.end > bounds.end {
            let place = if range.start < bounds.start {
                "Beginning"
            } else {
                "End"
            };
            Err(CmdError::msg(if self.is_narrowed() {
                format!("{place} of the narrowed part of the buffer")
            } else {
                format!("{place} of buffer")
            }))
        } else {
            Ok(())
        }
    }

    pub fn saved_point(&self) -> usize {
        self.marker(self.saved_point)
    }

    pub fn saved_start(&self) -> usize {
        self.marker(self.saved_start)
    }

    pub fn save_view(&mut self, point: usize, start: usize) {
        self.set_marker(self.saved_point, point);
        self.set_marker(self.saved_start, start);
    }

    pub fn mark(&self) -> Option<usize> {
        self.mark_set.then(|| self.marker(self.mark))
    }

    pub fn set_mark(&mut self, pos: usize) {
        self.set_marker(self.mark, pos);
        self.mark_set = true;
    }

    // Editing

    pub(crate) fn check_writable(&self) -> CmdResult {
        if self.read_only {
            Err(CmdError::msg(format!("Buffer is read-only: {}", self.name)))
        } else {
            Ok(())
        }
    }

    pub fn insert(&mut self, pos: usize, s: &str) -> CmdResult {
        if s.is_empty() {
            return Ok(());
        }
        self.check_writable()?;
        self.check_within(&(pos..pos))?;
        self.raw_insert(pos, s);
        self.record(Edit {
            pos,
            deleted: String::new(),
            inserted: s.to_owned(),
        });
        Ok(())
    }

    pub fn delete(&mut self, range: Range<usize>) -> CmdResult<String> {
        if range.is_empty() {
            return Ok(String::new());
        }
        self.check_writable()?;
        self.check_within(&range)?;
        let deleted = self.raw_delete(range.clone());
        self.record(Edit {
            pos: range.start,
            deleted: deleted.clone(),
            inserted: String::new(),
        });
        Ok(deleted)
    }

    /// Replaces the whole text and forgets the undo history.
    pub fn reset(&mut self, text: Text) {
        self.widen();
        self.markers.on_delete(0..self.text.len());
        self.text = text;
        if let Some(syntax) = &mut self.syntax {
            syntax.reset();
        }
        if let Some(document) = &mut self.document {
            document.resend = true;
        }
        self.set_diagnostics(Vec::new());
        // A history that is kept on disk starts anew there too.
        self.undo = if self.undo.is_logged() {
            UndoTree::logged(self.text.content_hash())
        } else {
            UndoTree::new()
        };
        self.unsaved_state = None;
        self.pending = None;
        self.text_faces.clear();
        self.images.clear();
        self.spans.clear();
        self.line_signs.clear();
        self.folds.clear();
        self.mark_set = false;
        self.mark_active = false;
        self.tick += 1;
    }

    /// Appends a line of text regardless of the read-only flag and without
    /// recording undo, for buffers that the editor itself writes to.
    pub fn append_log(&mut self, text: &str) {
        let end = self.len();
        self.raw_insert(end, text);
        if !text.ends_with('\n') {
            self.raw_insert(self.len(), "\n");
        }
    }

    fn parts(&mut self) -> Parts<'_> {
        Parts {
            text: &mut self.text,
            markers: &mut self.markers,
            syntax: &mut self.syntax,
            document: &mut self.document,
            folds: &mut self.folds,
        }
    }

    fn raw_insert(&mut self, pos: usize, s: &str) {
        if !self.line_signs.is_empty() {
            let added = s.matches('\n').count();
            if added > 0 {
                // A line that is pushed down takes its mark with it.
                let line = self.text.line_of(pos);
                let from = if self.text.line_start(line) == pos {
                    line
                } else {
                    line + 1
                };
                self.line_signs = std::mem::take(&mut self.line_signs)
                    .into_iter()
                    .map(|(at, face)| (if at >= from { at + added } else { at }, face))
                    .collect();
            }
        }
        self.parts().insert(pos, s);
        self.tick += 1;
        if !self.images.is_empty() {
            // A picture stays with the char that it is anchored at.
            let added = s.chars().count();
            for image in &mut self.images {
                if image.pos >= pos {
                    image.pos += added;
                }
            }
        }
        if !self.text_faces.is_empty() || !self.spans.is_empty() {
            let added = s.chars().count();
            for (range, _) in &mut self.text_faces {
                if range.start >= pos {
                    range.start += added;
                }
                if range.end > pos {
                    range.end += added;
                }
            }
            // The spans are in order and apart, so their ends are in order
            // too: those that end at or before the insertion stay.
            let first = self.spans.partition_point(|(range, _)| range.end <= pos);
            for (range, _) in &mut self.spans[first..] {
                if range.start >= pos {
                    range.start += added;
                }
                range.end += added;
            }
        }
    }

    fn raw_delete(&mut self, range: Range<usize>) -> String {
        self.tick += 1;
        if !self.line_signs.is_empty() {
            let (first, last) = (self.text.line_of(range.start), self.text.line_of(range.end));
            if last > first {
                // The lines that are joined into the first lose their marks.
                self.line_signs = std::mem::take(&mut self.line_signs)
                    .into_iter()
                    .filter(|(at, _)| *at <= first || *at > last)
                    .map(|(at, face)| (if at > last { at - (last - first) } else { at }, face))
                    .collect();
            }
        }
        if !self.images.is_empty() {
            // A picture goes with the char that it is anchored at.
            self.images
                .retain(|image| !(range.start <= image.pos && image.pos < range.end));
            for image in &mut self.images {
                if image.pos >= range.end {
                    image.pos -= range.len();
                }
            }
        }
        if !self.text_faces.is_empty() {
            // A position in what is deleted ends up where that started.
            let moved = |pos: usize| {
                if pos >= range.end {
                    pos - range.len()
                } else {
                    pos.min(range.start)
                }
            };
            for (face, _) in &mut self.text_faces {
                *face = moved(face.start)..moved(face.end);
            }
            self.text_faces.retain(|(face, _)| !face.is_empty());
        }
        if !self.spans.is_empty() {
            let moved = |pos: usize| {
                if pos >= range.end {
                    pos - range.len()
                } else {
                    pos.min(range.start)
                }
            };
            let first = self
                .spans
                .partition_point(|(span, _)| span.end <= range.start);
            for (span, _) in &mut self.spans[first..] {
                *span = moved(span.start)..moved(span.end);
            }
            self.spans.retain(|(span, _)| !span.is_empty());
        }
        self.parts().delete(range)
    }

    // Pictures

    /// The pictures shown under lines, in the order of their anchors.
    pub fn images(&self) -> &[crate::image::BufferImage] {
        &self.images
    }

    pub(crate) fn add_image(&mut self, image: crate::image::BufferImage) {
        let index = self.images.partition_point(|other| other.pos <= image.pos);
        self.images.insert(index, image);
    }

    /// Takes a picture away. Returns whether there was one of that number.
    pub fn remove_image(&mut self, id: u64) -> bool {
        let before = self.images.len();
        self.images.retain(|image| image.id != id);
        self.images.len() != before
    }

    pub fn clear_images(&mut self) {
        self.images.clear();
    }

    /// Looks at a picture in a way, or only shows it again. Returns
    /// whether there is such a picture.
    pub(crate) fn set_image_view(&mut self, id: u64, view: Option<crate::image::View>) -> bool {
        match self.images.iter_mut().find(|image| image.id == id) {
            Some(image) => {
                image.view = view;
                true
            }
            None => false,
        }
    }

    pub(crate) fn place_image(&mut self, index: usize, placed: Option<crate::image::Placed>) {
        let image = &mut self.images[index];
        image.placed = placed;
        image.placed_view = image.view;
    }

    // Lines that are not shown

    /// The lines that are not shown.
    pub fn folds(&self) -> &Folds {
        &self.folds
    }

    /// Hides the lines that the text between two positions touches, as
    /// [`Folds::hide`] has it. The text is not changed by it, nor is the
    /// buffer modified. Returns the fold.
    pub fn hide_lines(&mut self, range: Range<usize>) -> Option<Range<usize>> {
        let fold = self.folds.hide(&self.text, range.start, range.end)?;
        // Where point is when the buffer is next shown is not hidden.
        let saved = self.folds.visible(self.markers.get(self.saved_point));
        self.markers.set(self.saved_point, saved);
        Some(fold)
    }

    /// Shows the lines of the folds that start in a range of positions, or
    /// of all folds.
    pub fn show_lines(&mut self, range: Option<Range<usize>>) {
        match range {
            Some(range) => self.folds.show(range),
            None => self.folds.clear(),
        }
    }

    /// Opens the folds around a position. Returns whether there was one.
    pub fn reveal(&mut self, pos: usize) -> bool {
        self.folds.reveal(pos)
    }

    // Faces laid over the text

    /// Lays a face, by name, over a stretch of the text. It stays on that
    /// text as the text around it changes.
    pub fn add_text_face(&mut self, range: Range<usize>, face: &str) {
        let range = range.start.min(self.len())..range.end.min(self.len());
        if !range.is_empty() {
            self.text_faces.push((range, face.to_owned()));
        }
    }

    /// Takes away the faces laid over the text that touch a range, or all.
    pub fn clear_text_faces(&mut self, range: Option<Range<usize>>) {
        match range {
            Some(range) => self
                .text_faces
                .retain(|(face, _)| face.end <= range.start || face.start >= range.end),
            None => self.text_faces.clear(),
        }
    }

    pub fn text_faces(&self) -> &[(Range<usize>, String)] {
        &self.text_faces
    }

    /// The name of the buffer's default face, if it has one of its own.
    pub fn default_face(&self) -> Option<&str> {
        self.default_face.as_deref()
    }

    /// Gives the buffer a default face of its own, or `None` for the
    /// theme's default.
    pub fn set_default_face(&mut self, face: Option<String>) {
        self.default_face = face;
    }

    /// Replaces a stretch of the text regardless of the read-only flag and
    /// without recording undo, for buffers that the editor itself writes,
    /// such as a terminal's. Markers and spans move as for any edit.
    pub fn splice_raw(&mut self, range: Range<usize>, text: &str) {
        let len = self.len();
        let range = range.start.min(len)..range.end.min(len);
        if !range.is_empty() {
            self.raw_delete(range.clone());
        }
        if !text.is_empty() {
            self.raw_insert(range.start, text);
        }
    }

    // Spans: colours without a face

    /// Lays colours and attributes over a stretch of the text, in place of
    /// whatever spans covered it. `None` colours leave those under them.
    pub fn add_span(&mut self, range: Range<usize>, attrs: FaceAttrs) {
        self.replace_spans(range.clone(), [(range, attrs)]);
    }

    /// Replaces the spans within `range` with `spans`, which must be in
    /// order, apart, and within `range`. Spans that reach into `range`
    /// from either side are cut at its edge.
    pub fn replace_spans(
        &mut self,
        range: Range<usize>,
        spans: impl IntoIterator<Item = (Range<usize>, FaceAttrs)>,
    ) {
        let len = self.len();
        let range = range.start.min(len)..range.end.min(len);
        let first = self
            .spans
            .partition_point(|(span, _)| span.end <= range.start);
        let last = self
            .spans
            .partition_point(|(span, _)| span.start < range.end);
        let mut replaced: Vec<(Range<usize>, FaceAttrs)> = Vec::new();
        if let Some((before, attrs)) = self.spans.get(first)
            && before.start < range.start
        {
            replaced.push((before.start..range.start, *attrs));
        }
        let after = (first < last)
            .then(|| self.spans[last - 1].clone())
            .filter(|(span, _)| span.end > range.end)
            .map(|(span, attrs)| (range.end..span.end, attrs));
        replaced.extend(
            spans
                .into_iter()
                .map(|(span, attrs)| (span.start.max(range.start)..span.end.min(range.end), attrs))
                .filter(|(span, _)| !span.is_empty()),
        );
        replaced.extend(after);
        self.spans.splice(first..last.max(first), replaced);
    }

    /// Takes away the spans that touch a range, or all of them.
    pub fn clear_spans(&mut self, range: Option<Range<usize>>) {
        match range {
            Some(range) => self.replace_spans(range, []),
            None => self.spans.clear(),
        }
    }

    /// The spans, in order.
    pub fn spans(&self) -> &[(Range<usize>, FaceAttrs)] {
        &self.spans
    }

    /// Replaces the marks beside lines: the line, counted from 0, and the
    /// name of the face to draw the mark in. They are shown where line
    /// numbers are.
    pub fn set_line_signs(&mut self, signs: impl IntoIterator<Item = (usize, String)>) {
        self.line_signs = signs.into_iter().collect();
    }

    pub fn line_sign(&self, line: usize) -> Option<&str> {
        self.line_signs.get(&line).map(String::as_str)
    }

    // Undo

    fn record(&mut self, edit: Edit) {
        let point_before = self.undo_point.unwrap_or(edit.pos);
        self.pending
            .get_or_insert_with(|| Transaction {
                point_before,
                ..Transaction::default()
            })
            .edits
            .push(edit);
    }

    /// Called before a command runs with point in this buffer.
    pub fn begin_command(&mut self, point: usize) {
        self.undo_point = Some(point);
    }

    /// Called after every command. Moves the command's edits into the undo
    /// tree. With `amalgamate`, they join the previous transaction, so that a
    /// run of typed chars is undone together.
    pub fn end_command(&mut self, point: usize, amalgamate: bool) {
        self.undo_point = None;
        let Some(mut txn) = self.pending.take() else {
            if !amalgamate {
                self.amalgamated = 0;
            }
            return;
        };
        txn.point_after = point;
        if amalgamate
            && self.amalgamated < AMALGAMATION_LIMIT
            && self.undo.amend(&mut txn.edits, point)
        {
            self.amalgamated += 1;
            return;
        }
        self.amalgamated = 1;
        self.undo.push(txn);
    }

    /// Moves the edits that the running command has made so far into the
    /// undo tree, as a step of their own, so that the state they lead to
    /// can be marked as saved.
    pub fn commit_edits(&mut self, point: usize) {
        if self.pending.is_some() {
            let in_command = self.undo_point.is_some();
            self.end_command(point, false);
            if in_command {
                self.undo_point = Some(point);
            }
        }
    }

    /// Undoes one transaction. Returns where point should go.
    pub fn undo(&mut self) -> CmdResult<Option<usize>> {
        self.check_writable()?;
        let bounds = self.restriction.is_some().then(|| self.bounds());
        let Some(txn) = self.undo.undo() else {
            return Ok(None);
        };
        // What is outside the narrowed part is not changed, as in Emacs:
        // the history stays where it was.
        let steps = txn.edits.iter().rev().map(|edit| {
            (
                edit.pos,
                edit.inserted.chars().count(),
                edit.deleted.chars().count(),
            )
        });
        if bounds.is_some_and(|bounds| !steps_within(&bounds, steps)) {
            self.undo.redo();
            return Err(CmdError::msg(
                "The changes to undo are outside the narrowed part of the buffer",
            ));
        }
        for edit in txn.edits.iter().rev() {
            let inserted = edit.inserted.chars().count();
            let mut parts = Parts {
                text: &mut self.text,
                markers: &mut self.markers,
                syntax: &mut self.syntax,
                document: &mut self.document,
                folds: &mut self.folds,
            };
            parts.delete(edit.pos..edit.pos + inserted);
            parts.insert(edit.pos, &edit.deleted);
        }
        self.tick += 1;
        self.amalgamated = 0;
        Ok(Some(txn.point_before))
    }

    /// The history of the text.
    pub fn undo_tree(&self) -> &UndoTree {
        &self.undo
    }

    /// Keeps the undo history on disk from now on, in the journal at
    /// `path`. A buffer that was just read from its file, with no history
    /// yet, takes the history that the journal has of that file, if it is
    /// of the text as it is on disk now.
    pub(crate) fn keep_undo_journal(&mut self, path: PathBuf, hash: Option<u64>) {
        if let Some(journal) = &mut self.undo_journal {
            journal.move_to(path);
            return;
        }
        if !self.undo.is_empty() || self.is_modified() {
            // The history so far is written as it is.
            self.undo.start_log();
            self.undo_journal = Some(UndoJournal::new(path));
            return;
        }
        // The text's hash, which whoever read the text may have worked
        // out already, away from the thread that the editor runs on.
        let hash = hash.unwrap_or_else(|| self.text.content_hash());
        let read = UndoJournal::open(path.clone(), undo_journal::READ_LIMIT)
            .and_then(|(journal, records)| Some((journal, UndoTree::from_records(records)?)))
            .filter(|(_, tree)| tree.saved_hash() == Some(hash));
        match read {
            Some((journal, mut tree)) => {
                self.unsaved_state = tree.rewind_to_saved();
                self.undo = tree;
                self.undo_journal = Some(journal);
            }
            None => {
                self.undo = UndoTree::logged(hash);
                self.undo_journal = Some(UndoJournal::new(path));
            }
        }
    }

    /// Says in the history that the text is as it is on disk, for a buffer
    /// that is done with while it has changes: they were given up, and are
    /// not to be offered when the file is next visited. The history no
    /// longer fits the text after this.
    pub(crate) fn give_up_changes(&mut self) {
        self.undo.rewind_to_saved();
    }

    /// Stops keeping the undo history on disk. What is in the journal
    /// stays there.
    pub(crate) fn drop_undo_journal(&mut self) {
        if self.undo_journal.take().is_some() {
            self.undo.take_log();
        }
    }

    /// Whether the undo history has changes that are not on disk yet.
    pub(crate) fn undo_journal_due(&self) -> bool {
        self.undo_journal.is_some() && self.undo.has_log()
    }

    /// Writes the changes to the undo history that are not on disk yet.
    pub(crate) fn write_undo_journal(&mut self) -> std::io::Result<()> {
        match &mut self.undo_journal {
            Some(journal) => journal.write(&mut self.undo),
            None => Ok(()),
        }
    }

    /// The state with the changes that were not saved when the editor last
    /// had this file, if the history that was read from disk has one.
    pub(crate) fn unsaved_state(&self) -> Option<usize> {
        self.unsaved_state
    }

    /// Takes the text to any state of its history, undoing and redoing as
    /// needed. Returns where point should go, if anything changed.
    pub fn undo_goto(&mut self, state: usize) -> CmdResult<Option<usize>> {
        let path = self.undo.path_to(state);
        let mut point = None;
        // Back to where the way to the state branches off.
        while !path.contains(&self.undo.current()) {
            point = self.undo()?;
        }
        let reached = path
            .iter()
            .position(|on_path| *on_path == self.undo.current())
            .unwrap_or(0);
        for next in &path[reached + 1..] {
            self.undo.choose_branch(*next);
            point = self.redo()?;
        }
        Ok(point)
    }

    /// Redoes one transaction. Returns where point should go.
    pub fn redo(&mut self) -> CmdResult<Option<usize>> {
        self.check_writable()?;
        let bounds = self.restriction.is_some().then(|| self.bounds());
        let Some(txn) = self.undo.redo() else {
            return Ok(None);
        };
        let steps = txn.edits.iter().map(|edit| {
            (
                edit.pos,
                edit.deleted.chars().count(),
                edit.inserted.chars().count(),
            )
        });
        if bounds.is_some_and(|bounds| !steps_within(&bounds, steps)) {
            self.undo.undo();
            return Err(CmdError::msg(
                "The changes to redo are outside the narrowed part of the buffer",
            ));
        }
        for edit in &txn.edits {
            let deleted = edit.deleted.chars().count();
            let mut parts = Parts {
                text: &mut self.text,
                markers: &mut self.markers,
                syntax: &mut self.syntax,
                document: &mut self.document,
                folds: &mut self.folds,
            };
            parts.delete(edit.pos..edit.pos + deleted);
            parts.insert(edit.pos, &edit.inserted);
        }
        self.tick += 1;
        self.amalgamated = 0;
        Ok(Some(txn.point_after))
    }
}

/// The parts of a buffer that every change to its text touches. Borrowed
/// apart from the rest, so that the undo history can be read meanwhile.
struct Parts<'a> {
    text: &'a mut Text,
    markers: &'a mut MarkerSet,
    syntax: &'a mut Option<Syntax>,
    document: &'a mut Option<Document>,
    folds: &'a mut Folds,
}

impl Parts<'_> {
    /// Notes a change for the language server, as positions in the text
    /// before the change.
    fn note_change(&mut self, range: Range<usize>, inserted: &str) {
        if let Some(document) = self.document.as_mut().filter(|document| document.open) {
            document.changes.push(TextChange {
                start: lsp_position(self.text, range.start, document.encoding),
                end: lsp_position(self.text, range.end, document.encoding),
                text: inserted.to_owned(),
            });
        }
    }

    fn insert(&mut self, pos: usize, s: &str) {
        if s.is_empty() {
            return;
        }
        self.note_change(pos..pos, s);
        if let Some(syntax) = self.syntax {
            syntax.before_insert(self.text, pos, s);
        }
        self.text.insert(pos, s);
        let inserted = s.chars().count();
        self.markers.on_insert(pos, inserted);
        self.folds.on_insert(pos, inserted);
    }

    fn delete(&mut self, range: Range<usize>) -> String {
        if range.is_empty() {
            return String::new();
        }
        self.note_change(range.clone(), "");
        if let Some(syntax) = self.syntax {
            syntax.before_delete(self.text, range.clone());
        }
        let deleted = self.text.remove(range.clone());
        self.folds.on_delete(range.clone());
        self.markers.on_delete(range);
        deleted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(buffer: &mut Buffer, amalgamate: bool, f: impl FnOnce(&mut Buffer)) {
        buffer.begin_command(0);
        f(buffer);
        buffer.end_command(0, amalgamate);
    }

    #[test]
    fn undo_and_redo_restore_text() {
        let mut buffer = Buffer::new("t");
        command(&mut buffer, false, |b| b.insert(0, "hello world").unwrap());
        command(&mut buffer, false, |b| {
            b.delete(0..6).unwrap();
            b.insert(5, "!").unwrap();
        });
        assert_eq!(buffer.text().to_string(), "world!");
        buffer.undo().unwrap();
        assert_eq!(buffer.text().to_string(), "hello world");
        buffer.undo().unwrap();
        assert_eq!(buffer.text().to_string(), "");
        assert!(!buffer.is_modified());
        assert_eq!(buffer.undo().unwrap(), None);
        buffer.redo().unwrap();
        buffer.redo().unwrap();
        assert_eq!(buffer.text().to_string(), "world!");
        assert!(buffer.is_modified());
    }

    #[test]
    fn typed_chars_are_undone_in_groups() {
        let mut buffer = Buffer::new("t");
        for i in 0..25 {
            command(&mut buffer, i > 0, |b| b.insert(i, "x").unwrap());
        }
        buffer.undo().unwrap();
        assert_eq!(buffer.len(), 20);
        buffer.undo().unwrap();
        assert_eq!(buffer.len(), 0);
    }

    #[test]
    fn read_only_buffers_reject_edits() {
        let mut buffer = Buffer::with_text("t", Text::from("abc"));
        buffer.read_only = true;
        assert!(buffer.insert(0, "x").is_err());
        assert!(buffer.delete(0..1).is_err());
        assert_eq!(buffer.text().to_string(), "abc");
    }

    #[test]
    fn markers_follow_edits_and_undo() {
        let mut buffer = Buffer::with_text("t", Text::from("abcdef"));
        let marker = buffer.create_marker(4);
        command(&mut buffer, false, |b| b.insert(1, "XY").unwrap());
        assert_eq!(buffer.marker(marker), 6);
        buffer.undo().unwrap();
        assert_eq!(buffer.marker(marker), 4);
    }

    fn red() -> FaceAttrs {
        FaceAttrs {
            fg: Some(amacs_proto::Color::rgb(255, 0, 0)),
            ..FaceAttrs::default()
        }
    }

    fn blue() -> FaceAttrs {
        FaceAttrs {
            bg: Some(amacs_proto::Color::rgb(0, 0, 255)),
            ..FaceAttrs::default()
        }
    }

    fn ranges(buffer: &Buffer) -> Vec<Range<usize>> {
        buffer
            .spans()
            .iter()
            .map(|(range, _)| range.clone())
            .collect()
    }

    #[test]
    fn a_span_takes_the_place_of_the_spans_under_it() {
        let mut buffer = Buffer::new("spans");
        buffer.reset("0123456789".into());
        buffer.add_span(0..4, red());
        buffer.add_span(6..10, red());
        // Over the middle: the first is cut short, the last starts later.
        buffer.add_span(2..8, blue());
        assert_eq!(ranges(&buffer), vec![0..2, 2..8, 8..10]);
        assert_eq!(buffer.spans()[1].1, blue());
        // Within one span: it is split around the new one.
        buffer.add_span(4..5, red());
        assert_eq!(ranges(&buffer), vec![0..2, 2..4, 4..5, 5..8, 8..10]);
        buffer.clear_spans(Some(3..9));
        assert_eq!(ranges(&buffer), vec![0..2, 2..3, 9..10]);
        buffer.clear_spans(None);
        assert!(buffer.spans().is_empty());
    }

    #[test]
    fn spans_stay_on_their_text_as_it_moves() {
        let mut buffer = Buffer::new("spans");
        buffer.reset("abcdef".into());
        buffer.add_span(1..3, red());
        buffer.add_span(4..6, blue());
        buffer.insert(0, "XX").unwrap();
        assert_eq!(ranges(&buffer), vec![3..5, 6..8]);
        // An insertion inside a span widens it.
        buffer.insert(4, "YY").unwrap();
        assert_eq!(ranges(&buffer), vec![3..7, 8..10]);
        // A deletion across spans shortens them, and one deleted whole goes.
        buffer.delete(5..9).unwrap();
        assert_eq!(ranges(&buffer), vec![3..5, 5..6]);
        buffer.delete(3..6).unwrap();
        assert!(buffer.spans().is_empty());
    }
}
