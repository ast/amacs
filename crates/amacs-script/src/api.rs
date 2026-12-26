//! The editor primitives that Scheme code can call.
//!
//! Each primitive is a plain function over the core's [`Value`] type, so this
//! table does not depend on the Scheme interpreter. Names starting with `%` are
//! building blocks for the Scheme runtime in `runtime/`, not for users.
//!
//! Buffer positions are zero-based char offsets: the first position is 0 and
//! the last is the buffer's length.

use amacs_core::file_system;
use amacs_core::{
    Buffer, BufferId, Candidate, CmdError, CmdResult, CommandBody, Completion, Editor, FaceSpec,
    Formatter, ServerConfig, Value, WindowId, expand_path, window_number,
};
use amacs_proto::{FaceAttrs, Mods, parse_keys};

/// One primitive.
pub struct ApiFn {
    pub name: &'static str,
    pub min_args: usize,
    /// `None` for any number of further arguments.
    pub max_args: Option<usize>,
    pub doc: &'static str,
    pub run: fn(&mut Editor, &[Value]) -> CmdResult<Value>,
}

macro_rules! api {
    ($( $name:literal ($min:literal, $max:expr) $doc:literal => $run:expr; )*) => {
        &[ $( ApiFn { name: $name, min_args: $min, max_args: $max, doc: $doc, run: $run } ),* ]
    };
}

fn wrong_type(index: usize, expected: &str, got: &Value) -> CmdError {
    CmdError::msg(format!(
        "argument {} must be {expected}, got {got:?}",
        index + 1
    ))
}

fn int(args: &[Value], index: usize) -> CmdResult<i64> {
    match &args[index] {
        Value::Int(n) => Ok(*n),
        other => Err(wrong_type(index, "an integer", other)),
    }
}

fn string(args: &[Value], index: usize) -> CmdResult<&str> {
    match &args[index] {
        Value::Str(s) => Ok(s),
        other => Err(wrong_type(index, "a string", other)),
    }
}

/// A name given as a symbol or a string.
fn name(args: &[Value], index: usize) -> CmdResult<&str> {
    args[index]
        .as_name()
        .ok_or_else(|| wrong_type(index, "a symbol or string", &args[index]))
}

fn boolean(args: &[Value], index: usize) -> bool {
    !matches!(args[index], Value::Bool(false))
}

fn marker(args: &[Value], index: usize) -> CmdResult<&amacs_core::Marker> {
    match &args[index] {
        Value::Marker(marker) => Ok(marker),
        other => Err(wrong_type(index, "a marker", other)),
    }
}

/// A process by its number.
fn process_id(args: &[Value], index: usize) -> CmdResult<u64> {
    u64::try_from(int(args, index)?).map_err(|_| wrong_type(index, "a process", &args[index]))
}

/// A procedure, or `#f` for none.
fn procedure_or_false(args: &[Value], index: usize) -> CmdResult<Option<amacs_core::ScriptFn>> {
    match &args[index] {
        Value::Bool(false) => Ok(None),
        Value::Func(func) => Ok(Some(func.clone())),
        other => Err(wrong_type(index, "a procedure or #f", other)),
    }
}

/// A position in the current buffer, given as a number or as a marker
/// in that buffer.
fn pos(ed: &Editor, args: &[Value], index: usize) -> CmdResult<usize> {
    let len = ed.buffer().len();
    let value = match &args[index] {
        Value::Marker(marker) => {
            if ed.marker_buffer(marker) != Some(ed.window().buffer) {
                return Err(CmdError::msg(format!(
                    "argument {} is a marker of another buffer",
                    index + 1
                )));
            }
            return Ok(ed.marker_position(marker).unwrap_or(0).min(len));
        }
        _ => int(args, index)?,
    };
    usize::try_from(value)
        .ok()
        .filter(|pos| *pos <= len)
        .ok_or_else(|| {
            CmdError::msg(format!(
                "position {value} is outside the buffer (0 to {len})"
            ))
        })
}

/// An optional position argument, defaulting to point.
fn pos_or_point(ed: &Editor, args: &[Value], index: usize) -> CmdResult<usize> {
    if index < args.len() {
        pos(ed, args, index)
    } else {
        Ok(ed.point())
    }
}

/// A path without `.` and `..` parts, worked out from the name alone.
fn tidy_path(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut tidy = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                tidy.pop();
            }
            other => tidy.push(other),
        }
    }
    tidy
}

/// [`tidy_path`] for a name that may be of a file on another host: the
/// part that names the host is left as it is, and so is the slash of
/// the top directory there, which is not the home directory.
fn tidy_name(path: &std::path::Path) -> std::path::PathBuf {
    match file_system::split(path) {
        Some((host, at)) => format!("{host}{}", tidy_path(&at).display()).into(),
        None => tidy_path(path),
    }
}

/// An optional window argument, defaulting to the selected window.
fn window_arg(ed: &Editor, args: &[Value], index: usize) -> CmdResult<WindowId> {
    if index < args.len() {
        ed.window_by_number(int(args, index)?)
    } else {
        Ok(ed.selected_window())
    }
}

/// Where a program is to run, as an optional argument says: `#f` or
/// nothing for the working directory, a directory, or the symbol `local`.
fn place_arg(ed: &Editor, args: &[Value], index: usize) -> CmdResult<amacs_core::Place> {
    use amacs_core::Place;
    Ok(match args.get(index) {
        None | Some(Value::Bool(false)) => Place::Working,
        Some(Value::Str(directory)) => Place::In(expand_path(directory, ed.working_directory())),
        Some(Value::Sym(name)) if name == "local" => Place::Here,
        Some(other) => {
            return Err(wrong_type(
                index,
                "a directory, #f or the symbol local",
                other,
            ));
        }
    })
}

/// An optional buffer-name argument, defaulting to the current buffer.
fn buffer_arg(ed: &Editor, args: &[Value], index: usize) -> CmdResult<BufferId> {
    if index >= args.len() {
        return Ok(ed.window().buffer);
    }
    let name = name(args, index)?;
    ed.find_buffer(name)
        .ok_or_else(|| CmdError::msg(format!("No such buffer: {name}")))
}

fn buffer<'a>(ed: &'a Editor, args: &[Value], index: usize) -> CmdResult<&'a Buffer> {
    let id = buffer_arg(ed, args, index)?;
    Ok(ed.buffer_by_id(id).expect("the buffer was just found"))
}

fn keys(args: &[Value], index: usize) -> CmdResult<Vec<amacs_proto::Key>> {
    parse_keys(string(args, index)?).map_err(|error| CmdError::msg(error.to_string()))
}

fn completion(args: &[Value], index: usize) -> CmdResult<Completion> {
    match name(args, index)? {
        "none" => Ok(Completion::None),
        "file" => Ok(Completion::File),
        "directory" => Ok(Completion::Directory),
        "buffer" => Ok(Completion::Buffer),
        "command" => Ok(Completion::Command),
        other => Err(CmdError::msg(format!("unknown completion kind: {other}"))),
    }
}

/// A list of strings, or a single string standing for a list of one.
fn strings(args: &[Value], index: usize) -> CmdResult<Vec<String>> {
    let expected = "a list of strings";
    match &args[index] {
        Value::List(items) => items
            .iter()
            .map(|item| {
                item.as_name()
                    .map(str::to_owned)
                    .ok_or_else(|| wrong_type(index, expected, item))
            })
            .collect(),
        other => other
            .as_name()
            .map(|name| vec![name.to_owned()])
            .ok_or_else(|| wrong_type(index, expected, other)),
    }
}

/// The rules of a language: a list of lists of a regular expression and
/// (group kind) lists.
fn rules(args: &[Value], index: usize) -> CmdResult<Vec<amacs_core::RuleSpec>> {
    let expected = "a list of (regexp (group kind) ...) lists";
    let Value::List(entries) = &args[index] else {
        return Err(wrong_type(index, expected, &args[index]));
    };
    entries
        .iter()
        .map(|entry| {
            let wrong = || wrong_type(index, expected, entry);
            let Value::List(parts) = entry else {
                return Err(wrong());
            };
            let Some((Value::Str(pattern), paints)) = parts.split_first() else {
                return Err(wrong());
            };
            let paints = paints
                .iter()
                .map(|paint| match paint {
                    Value::List(pair) if pair.len() == 2 => match (&pair[0], pair[1].as_name()) {
                        (Value::Int(group), Some(kind)) => usize::try_from(*group)
                            .map(|group| (group, kind.to_owned()))
                            .map_err(|_| wrong()),
                        _ => Err(wrong()),
                    },
                    _ => Err(wrong()),
                })
                .collect::<CmdResult<Vec<_>>>()?;
            Ok(amacs_core::RuleSpec {
                pattern: pattern.to_string(),
                paints,
            })
        })
        .collect()
}

/// A list of two-element lists of names, such as palette entries.
fn name_pairs(args: &[Value], index: usize) -> CmdResult<Vec<(String, String)>> {
    let expected = "a list of (name value) lists";
    let Value::List(entries) = &args[index] else {
        return Err(wrong_type(index, expected, &args[index]));
    };
    entries
        .iter()
        .map(|entry| match entry {
            Value::List(pair) if pair.len() == 2 => pair[0]
                .as_name()
                .zip(pair[1].as_name())
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .ok_or_else(|| wrong_type(index, expected, entry)),
            other => Err(wrong_type(index, expected, other)),
        })
        .collect()
}

/// Applies `attribute value ...` arguments to a face.
fn apply_face_attributes(spec: &mut FaceSpec, attributes: &[Value]) -> CmdResult {
    if !attributes.len().is_multiple_of(2) {
        return Err(CmdError::msg(
            "set-face! takes attributes and values in pairs",
        ));
    }
    for pair in attributes.chunks(2) {
        let on = !matches!(pair[1], Value::Bool(false));
        let color = || match &pair[1] {
            Value::Bool(false) => Ok(None),
            value => value
                .as_name()
                .map(|name| Some(name.to_owned()))
                .ok_or_else(|| CmdError::msg("a colour is a palette name, \"#rrggbb\" or #f")),
        };
        match pair[0].as_name() {
            Some("fg") => spec.fg = color()?,
            Some("bg") => spec.bg = color()?,
            Some("bold") => spec.bold = on,
            Some("italic") => spec.italic = on,
            Some("underline") => {
                spec.underline = on;
                spec.undercurl = pair[1].as_name() == Some("wavy");
            }
            Some("underline-color") => spec.underline_color = color()?,
            Some("box") => spec.box_color = color()?,
            _ => {
                return Err(CmdError::msg(format!(
                    "unknown face attribute {:?}; use fg, bg, bold, italic, underline, underline-color or box",
                    pair[0]
                )));
            }
        }
    }
    Ok(())
}

/// The attributes of a span from `attribute value ...` arguments, with the
/// colours resolved against the palette now.
fn span_attributes(ed: &Editor, attributes: &[Value]) -> CmdResult<FaceAttrs> {
    if !attributes.len().is_multiple_of(2) {
        return Err(CmdError::msg(
            "add-span! takes attributes and values in pairs",
        ));
    }
    let mut attrs = FaceAttrs::default();
    for pair in attributes.chunks(2) {
        let on = !matches!(pair[1], Value::Bool(false));
        let color = || match &pair[1] {
            Value::Bool(false) => Ok(None),
            value => {
                let name = value.as_name().ok_or_else(|| {
                    CmdError::msg("a colour is a palette name, \"#rrggbb\" or #f")
                })?;
                ed.faces()
                    .color(name)
                    .map(Some)
                    .ok_or_else(|| CmdError::msg(format!("unknown colour: {name}")))
            }
        };
        match pair[0].as_name() {
            Some("fg") => attrs.fg = color()?,
            Some("bg") => attrs.bg = color()?,
            Some("bold") => attrs.bold = on,
            Some("italic") => attrs.italic = on,
            Some("underline") => {
                attrs.underline = on;
                attrs.undercurl = pair[1].as_name() == Some("wavy");
            }
            Some("inverse") => attrs.inverse = on,
            Some("underline-color") => attrs.underline_color = color()?,
            _ => {
                return Err(CmdError::msg(format!(
                    "unknown span attribute {:?}; use fg, bg, bold, italic, underline, inverse or underline-color",
                    pair[0]
                )));
            }
        }
    }
    Ok(attrs)
}

pub const API: &[ApiFn] = api! {
    // Text

    "point" (0, Some(0)) "Position of point in the current buffer." =>
        |ed, _| Ok(ed.point().into());
    "point-min" (0, Some(0)) "The first position in the buffer: 0, or the start of the part that it is narrowed to." =>
        |ed, _| Ok(ed.buffer().bounds().start.into());
    "point-max" (0, Some(0)) "The last position in the buffer: its length, or the end of the part that it is narrowed to." =>
        |ed, _| Ok(ed.buffer().bounds().end.into());
    "buffer-size" (0, Some(1)) "The number of chars in the current buffer, or in the named one: all of them, also while it is narrowed." =>
        |ed, args| Ok(buffer(ed, args, 0)?.len().into());
    "%narrow-to-region" (2, Some(2)) "Narrow the current buffer to the text between two positions: until widen, it is all that commands see, search and change, and all that windows show. The positions are those of the whole text, which keep counting from its start." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            ed.buffer_mut().narrow(a.min(b)..a.max(b));
            let point = ed.point();
            ed.set_point(point);
            Ok(Value::Void)
        };
    "%widen" (0, Some(0)) "Make all of the current buffer seen again, after narrow-to-region. See widen." =>
        |ed, _| {
            ed.buffer_mut().widen();
            Ok(Value::Void)
        };
    "%save-restriction" (0, Some(0)) "Keep the restriction of the current buffer, to be put back by %restore-restriction with the number this returns. See save-restriction." =>
        |ed, _| Ok(Value::Int(i64::try_from(ed.buffer_mut().save_restriction()).unwrap_or(i64::MAX)));
    "%restore-restriction" (2, Some(2)) "Put back the restriction of a buffer that %save-restriction kept under a number: the buffer's name, and the number." =>
        |ed, args| {
            let id = buffer_arg(ed, args, 0)?;
            let number = u64::try_from(int(args, 1)?).unwrap_or(u64::MAX);
            let restored = ed.buffer_by_id_mut(id).is_some_and(|buffer| buffer.restore_restriction(number));
            Ok(restored.into())
        };
    "buffer-narrowed?" (0, Some(1)) "Whether the current buffer, or the named one, is narrowed to a part of its text." =>
        |ed, args| Ok(buffer(ed, args, 0)?.is_narrowed().into());
    "goto-char" (1, Some(1)) "Move point to a position; one outside the part of the buffer that it is narrowed to goes to the nearest end of that part." =>
        |ed, args| {
            let pos = pos(ed, args, 0)?;
            ed.set_point(pos);
            Ok(Value::Void)
        };
    "insert" (0, None) "Insert strings at point, leaving point after them." =>
        |ed, args| {
            for index in 0..args.len() {
                ed.insert(string(args, index)?)?;
            }
            Ok(Value::Void)
        };
    "delete-region" (2, Some(2)) "Delete the text between two positions." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            ed.delete(a.min(b)..a.max(b))?;
            Ok(Value::Void)
        };
    "buffer-substring" (2, Some(2)) "The text between two positions." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            Ok(ed.text().slice(a.min(b)..a.max(b)).into())
        };
    "char-index->utf16" (2, Some(2)) "Where a position in a string, counted in chars, is when counted in the code units of UTF-16, as web browsers and language servers count: a char outside the basic plane, such as an emoji, takes two units. A position past the end counts as the end." =>
        |_, args| {
            let chars = usize::try_from(int(args, 1)?).unwrap_or(0);
            Ok(string(args, 0)?.chars().take(chars).map(char::len_utf16).sum::<usize>().into())
        };
    "utf16->char-index" (2, Some(2)) "Where a position in a string, counted in the code units of UTF-16, is when counted in chars. A position inside a char that takes two units is that char's start, and one past the end is the end." =>
        |_, args| {
            let units = usize::try_from(int(args, 1)?).unwrap_or(0);
            let mut seen = 0;
            let chars = string(args, 0)?
                .chars()
                .take_while(|c| {
                    seen += c.len_utf16();
                    seen <= units
                })
                .count();
            Ok(chars.into())
        };
    "string-difference" (2, Some(2)) "Where two strings differ: a list of the number of chars they share at the start and the number they share at the end after that. What lies between is what changing the one into the other must replace." =>
        |_, args| {
            let (a, b) = (string(args, 0)?, string(args, 1)?);
            let start = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
            let end = a
                .chars()
                .rev()
                .zip(b.chars().rev())
                .take(a.chars().count().min(b.chars().count()) - start)
                .take_while(|(x, y)| x == y)
                .count();
            Ok(Value::List(vec![start.into(), end.into()]))
        };
    "string-width" (1, Some(1)) "The number of columns a string takes on screen: two for a wide char such as a CJK ideograph, none for a combining mark." =>
        |_, args| Ok(amacs_core::string_cells(string(args, 0)?).into());
    "buffer-string" (0, Some(1)) "The whole text of the current buffer, or of the named one, also while it is narrowed, so that a place in the string is the same place in the buffer. (buffer-substring (point-min) (point-max)) is the part that is seen." =>
        |ed, args| {
            ed.keep_from_program(buffer_arg(ed, args, 0)?)?;
            Ok(buffer(ed, args, 0)?.text().to_string().into())
        };
    "erase-buffer" (0, Some(0)) "Delete all text in the current buffer: the whole of it, also while it is narrowed, which it then no longer is. A read-only buffer is an error and stays as it is, narrowed too." =>
        |ed, _| {
            ed.erase_buffer()?;
            Ok(Value::Void)
        };
    "char-after" (0, Some(1)) "The character at a position (default point) as a string, or #f at the end." =>
        |ed, args| {
            let pos = pos_or_point(ed, args, 0)?;
            Ok(ed.text().char_at(pos).map(String::from).into())
        };
    "line-beginning-position" (0, Some(1)) "Start of the line containing a position (default point)." =>
        |ed, args| {
            let pos = pos_or_point(ed, args, 0)?;
            let text = ed.text();
            Ok(text.line_start(text.line_of(pos)).into())
        };
    "line-end-position" (0, Some(1)) "End of the line containing a position (default point)." =>
        |ed, args| {
            let pos = pos_or_point(ed, args, 0)?;
            let text = ed.text();
            Ok(text.line_end(text.line_of(pos)).into())
        };
    "goto-line" (1, Some(1)) "Move point to the start of a line, counting from 1. A number beyond the last line goes to the last." =>
        |ed, args| {
            let line = usize::try_from(int(args, 0)?).unwrap_or(1).max(1);
            ed.goto_line(line, 0);
            Ok(Value::Void)
        };
    "line-number-at-pos" (0, Some(1)) "Line number of a position (default point), counting from 1." =>
        |ed, args| {
            let pos = pos_or_point(ed, args, 0)?;
            Ok((ed.text().line_of(pos) + 1).into())
        };
    "current-column" (0, Some(0)) "Characters between the start of the line and point." =>
        |ed, _| {
            let (text, point) = (ed.text(), ed.point());
            Ok((point - text.line_start(text.line_of(point))).into())
        };

    // Buffers

    "buffer-name" (0, Some(0)) "Name of the current buffer." =>
        |ed, _| Ok(ed.buffer().name.as_str().into());
    "buffer-file-name" (0, Some(1)) "File that a buffer visits, or #f." =>
        |ed, args| {
            let file = buffer(ed, args, 0)?.file.as_ref();
            Ok(file.map(|path| path.display().to_string()).into())
        };
    "buffer-modified?" (0, Some(1)) "Whether a buffer has unsaved changes." =>
        |ed, args| Ok(buffer(ed, args, 0)?.is_modified().into());
    "word-count" (0, Some(2)) "How many words the text between two positions has, or the whole of what can be reached of the buffer: a word is what stands between blanks. Both positions are given, or neither." =>
        |ed, args| {
            let (start, end) = match args.len() {
                0 => {
                    let bounds = ed.buffer().bounds();
                    (bounds.start, bounds.end)
                }
                2 => (pos(ed, args, 0)?, pos(ed, args, 1)?),
                _ => {
                    return Err(CmdError::msg(
                        "word-count: give both ends of the range, or neither",
                    ));
                }
            };
            let (start, end) = (start.min(end), start.max(end));
            // Counted where the text is: a long buffer is not copied for it.
            let (mut words, mut in_word) = (0, false);
            for c in ed.text().chars_from(start).take(end - start) {
                if c.is_whitespace() {
                    in_word = false;
                } else if !in_word {
                    in_word = true;
                    words += 1;
                }
            }
            Ok(Value::Int(words))
        };
    "buffer-tick" (0, Some(1)) "A number that grows each time the text of a buffer changes: equal ticks mean the same text." =>
        |ed, args| Ok(Value::Int(buffer(ed, args, 0)?.tick() as i64));
    "buffer-read-only?" (0, Some(1)) "Whether a buffer refuses edits." =>
        |ed, args| Ok(buffer(ed, args, 0)?.read_only.into());
    "set-buffer-read-only!" (1, Some(1)) "Make the current buffer read-only, or writable with #f." =>
        |ed, args| {
            ed.buffer_mut().read_only = boolean(args, 0);
            Ok(Value::Void)
        };
    "buffer-list" (0, Some(0)) "Names of all buffers, most recently selected first." =>
        |ed, _| {
            let names = ed.buffer_ids().filter_map(|id| ed.buffer_by_id(id));
            Ok(Value::List(names.map(|buffer| buffer.name.as_str().into()).collect()))
        };
    "%set-buffer-name!" (1, Some(2)) "Give a buffer (default the current one) another name, without running rename-buffer-hook. It is an error if another buffer has the name. Returns the old name. See set-buffer-name!." =>
        |ed, args| {
            let id = buffer_arg(ed, args, 1)?;
            Ok(ed.rename_buffer(id, string(args, 0)?)?.into())
        };
    "generate-new-buffer-name" (1, Some(1)) "A name that no buffer has: the one given if it is free, or else it with <2>, <3> and so on after it." =>
        |ed, args| Ok(ed.free_buffer_name(string(args, 0)?).into());
    "switch-to-buffer" (1, Some(1)) "Show the named buffer in the selected window, creating it if needed." =>
        |ed, args| {
            let name = name(args, 0)?;
            let id = match ed.find_buffer(name) {
                Some(id) => id,
                None => ed.add_buffer(Buffer::new(name)),
            };
            ed.switch_to_buffer(id);
            Ok(Value::Void)
        };
    "make-buffer" (1, Some(1)) "Make a new, empty buffer without showing it, and return its name: the name given, or that name with <2>, <3> and so on if it is taken." =>
        |ed, args| {
            let id = ed.add_buffer(Buffer::new(string(args, 0)?));
            Ok(ed.buffer_by_id(id).map(|buffer| buffer.name.clone()).into())
        };
    "kill-buffer" (0, Some(1)) "Remove a buffer without asking, even if it is modified." =>
        |ed, args| {
            let id = buffer_arg(ed, args, 0)?;
            ed.kill_buffer(id);
            Ok(Value::Void)
        };
    "file-remote?" (1, Some(1)) "Whether a file name is that of a file on another host, in tramp's syntax: /ssh:user@host:/path. A name that starts as one and is not whole counts as one." =>
        |ed, args| Ok(file_system::is_remote(&expand_path(string(args, 0)?, ed.working_directory())).into());
    "%fetch-file" (3, Some(3)) "Start reading a file into a buffer in the background, as files on other hosts are read, also one above large-file-threshold if the second argument is not #f. If the third is not #f, what is typed meanwhile waits for the file, as it does when a command asks for it. Returns a promise for a list: (buffer name note) with something to tell the user or #f, (directory name), (large description), or (error message). See %visit-remote." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            Ok(Value::Int(ed.fetch_file_promise(path, boolean(args, 1), boolean(args, 2)) as i64))
        };
    "%after-visit" (1, Some(1)) "Do what the editor left to be done in the buffer of a file when it is shown, as going to a place in it, if the current buffer is that of the file. See %visit-then." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            ed.after_visit(&path)?;
            Ok(Value::Void)
        };
    "%send-buffer" (1, Some(1)) "Start writing the current buffer to a file in the background, as files on other hosts are written, and make that its file when it is written, without running before-save-hook. Returns a promise for #t, or for a string that says what went wrong." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            Ok(Value::Int(ed.send_buffer_promise(path) as i64))
        };
    "remote-hosts" (0, Some(0)) "The hosts that files have been asked of since the editor started: for each a list of the start of the names of its files, such as \"/ssh:evo:\", and how its connection is: \"connected\", \"connecting\", or why there is none." =>
        |_, _| {
            let hosts = amacs_core::file_system::hosts();
            Ok(Value::List(hosts.into_iter().map(|(host, how)| Value::List(vec![host.into(), how.into()])).collect()))
        };
    "file-connected?" (1, Some(1)) "Whether a name is that of a file on a host that there is a working connection to, as far as is known without asking the host. A local name is not." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            Ok(amacs_core::file_system::is_connected(&path).into())
        };
    "remote-disconnect" (1, Some(1)) "End the connection to a host, named as remote-hosts names it. What is under way there fails, and the next file asked for connects again. Returns whether the host was known." =>
        |_, args| Ok(amacs_core::file_system::disconnect(string(args, 0)?).into());
    "%find-file" (1, Some(2)) "Visit a file in the selected window, as find-file does. A file on another host is shown when it has been read, after this returns." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            if args.get(1).is_some_and(|anyway| *anyway != Value::Bool(false)) {
                ed.find_file_anyway(&path)?;
            } else {
                ed.find_file(&path)?;
            }
            Ok(Value::Void)
        };
    "file-size" (1, Some(1)) "The size of a file in bytes." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            let meta = file_system::metadata(&path)
                .map_err(|error| CmdError::msg(format!("cannot look at {}: {error}", path.display())))?;
            Ok(Value::Int(meta.len as i64))
        };
    "file-text?" (1, Some(1)) "Whether a file is text, which a buffer can hold: its start has the signature of no format that is not text, such as that of a PDF, and holds no NUL byte. Only the start is read. A file that cannot be read is an error. See file-type." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            amacs_core::file_type(&path)
                .map(|found| found.text.into())
                .map_err(|error| CmdError::msg(format!("cannot read {}: {error}", path.display())))
        };
    "file-type" (1, Some(1)) "What kind of file a file is, by the signature at its start and not by its name: a media type such as \"application/pdf\" or \"image/png\", or #f for a file that has no signature that the editor knows, as most text has none. Only the start is read. A file that cannot be read is an error. See file-text?." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            amacs_core::file_type(&path)
                .map(|found| found.mime.map_or(Value::Bool(false), |mime| Value::Str(mime.into())))
                .map_err(|error| CmdError::msg(format!("cannot read {}: {error}", path.display())))
        };
    "%file-read-in-background?" (1, Some(1)) "Whether visiting a file reads it in the background: a file of this machine that no buffer visits and that is large enough for reading it to be felt." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            Ok(ed.reads_in_background(&path).into())
        };
    "file-large?" (1, Some(1)) "Whether a file is text above the size of the large-file-threshold option, which is read only when asked to in so many words." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            Ok(matches!(ed.file_kind(&path), amacs_core::FileKind::Large(_)).into())
        };
    "release-input!" (0, Some(0)) "From here on, the running command does not keep what is typed waiting while it runs programs. Without this, keys typed while a command waits for a program are handled when the command has gone on, since they may be for what it then asks or shows. For work that takes long and asks nothing after it." =>
        |ed, _| {
            ed.release_input();
            Ok(Value::Void)
        };
    "editor-program" (1, Some(1)) "The file name of a program that is part of the editor, such as \"amacsclient\": the one beside the editor that is running, so that it is of the same build, or the plain name, to be looked for on the PATH, if there is none there." =>
        |_, args| {
            let name = string(args, 0)?;
            let beside = std::env::current_exe()
                .ok()
                .and_then(|editor| Some(editor.parent()?.join(name)))
                .filter(|program| program.is_file());
            Ok(beside.map_or_else(|| name.to_owned(), |program| program.display().to_string()).into())
        };
    "start-process" (2, Some(2)) "Start a program, with its arguments as a list of strings, and leave it to itself: nothing waits for it and what it writes is thrown away. For programs that show something of their own, and so it runs on this machine, also where the working directory is on another host. An error if it cannot be started." =>
        |ed, args| {
            let Value::List(given) = &args[1] else {
                return Err(wrong_type(1, "a list of strings", &args[1]));
            };
            let arguments = given
                .iter()
                .map(|arg| match arg {
                    Value::Str(text) => Ok(text.clone()),
                    other => Err(wrong_type(1, "a list of strings", other)),
                })
                .collect::<CmdResult<Vec<String>>>()?;
            ed.start_process(string(args, 0)?, &arguments)?;
            Ok(Value::Void)
        };
    "%set-file-handler-keys!" (2, Some(2)) "Say which files Scheme reads and writes, and which it shows: two lists of keys, each key a media type, which has a slash and starts with neither a dot nor a slash, or the end of a name. Visiting such a file is handed to %visit-handled, and saving and reading again one of the first list to %save-handled and %revert-handled." =>
        |ed, args| {
            ed.set_file_handler_keys(strings(args, 0)?, strings(args, 1)?);
            Ok(Value::Void)
        };
    "%adopt-text!" (3, Some(3)) "Make a buffer visit a file with a text that a file handler made of the file: the file's name, the text, and whether the text is a secret. A buffer that visits the file already gets the text, as after reading the file again. The buffer is not shown. Returns its name." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            let id = ed.adopt_text(&path, string(args, 1)?, boolean(args, 2));
            Ok(ed.buffer_by_id(id).map(|buffer| buffer.name.as_str()).into())
        };
    "%mark-written!" (2, Some(2)) "Note that a file handler wrote the current buffer to a file: the file's name, and the tick that the buffer had when its text was taken. The buffer counts as saved if its text has not changed since." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            let tick = u64::try_from(int(args, 1)?)
                .map_err(|_| CmdError::msg("a tick is not negative"))?;
            let id = ed.window().buffer;
            ed.mark_written(id, &path, tick);
            Ok(Value::Void)
        };
    "%write-buffer" (1, Some(1)) "Write the current buffer to a file and make that its file, without running before-save-hook." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            ed.write_buffer_now(&path)?;
            Ok(Value::Void)
        };
    "read-file" (1, Some(1)) "The contents of a file, as a string. A relative name is taken from the working directory, and a leading ~ is the home directory." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            file_system::read_to_string(&path)
                .map(Value::from)
                .map_err(|error| CmdError::msg(format!("cannot read {}: {error}", path.display())))
        };
    "working-directory" (0, Some(0)) "Directory that relative file names are resolved against." =>
        |ed, _| Ok(ed.working_directory().display().to_string().into());

    // Mark and kill ring

    "mark" (0, Some(0)) "Position of the mark, or #f if it is not set." =>
        |ed, _| Ok(ed.buffer().mark().into());
    "set-mark!" (1, Some(1)) "Set the mark without activating the region." =>
        |ed, args| {
            let pos = pos(ed, args, 0)?;
            ed.buffer_mut().set_mark(pos);
            Ok(Value::Void)
        };
    "point-marker" (0, Some(0)) "A marker at point in the current buffer. A marker is a place that moves with the text around it; where a position is asked for, a marker in the current buffer does too." =>
        |ed, _| {
            let buffer = ed.window().buffer;
            let point = ed.point();
            Ok(Value::Marker(ed.make_marker(buffer, point, false)?))
        };
    "copy-marker" (1, Some(2)) "A new marker: at a position of the current buffer, or where another marker is, in its buffer. With a second argument that is true, text inserted exactly at the marker goes before it, so that the marker stays after the text; else after it. A marker is a place that moves with the text around it." =>
        |ed, args| {
            let advances = args.len() > 1 && boolean(args, 1);
            let (buffer, pos) = match &args[0] {
                Value::Marker(other) => {
                    let buffer = ed
                        .marker_buffer(other)
                        .ok_or_else(|| CmdError::msg("the marker's buffer is gone"))?;
                    (buffer, ed.marker_position(other).unwrap_or(0))
                }
                _ => (ed.window().buffer, pos(ed, args, 0)?),
            };
            Ok(Value::Marker(ed.make_marker(buffer, pos, advances)?))
        };
    "marker?" (1, Some(1)) "Whether a value is a marker." =>
        |_, args| Ok(matches!(args[0], Value::Marker(_)).into());
    "marker-position" (1, Some(1)) "Where a marker is in its buffer, or #f if the buffer is gone." =>
        |ed, args| {
            let marker = marker(args, 0)?;
            Ok(ed.marker_position(marker).into())
        };
    "marker-buffer" (1, Some(1)) "The name of the buffer a marker is in, or #f if the buffer is gone." =>
        |ed, args| {
            let marker = marker(args, 0)?;
            Ok(ed
                .marker_buffer(marker)
                .and_then(|id| ed.buffer_by_id(id))
                .map(|buffer| buffer.name.clone())
                .into())
        };
    "marker-advances?" (1, Some(1)) "Whether text inserted exactly at a marker goes before it, as copy-marker was told." =>
        |_, args| Ok(marker(args, 0)?.advances().into());
    "set-marker!" (2, Some(3)) "Put a marker at a position: of the buffer named by the third argument, or of the current buffer. The position may be another marker in that buffer." =>
        |ed, args| {
            let marker = marker(args, 0)?.clone();
            let buffer = buffer_arg(ed, args, 2)?;
            let len = ed.buffer_by_id(buffer).map_or(0, Buffer::len);
            let pos = match &args[1] {
                Value::Marker(other) if ed.marker_buffer(other) == Some(buffer) => {
                    ed.marker_position(other).unwrap_or(0)
                }
                Value::Int(n) if usize::try_from(*n).is_ok_and(|n| n <= len) => *n as usize,
                other => {
                    return Err(CmdError::msg(format!(
                        "argument 2 must be a position of the buffer (0 to {len}) or a marker in it, got {other:?}"
                    )));
                }
            };
            ed.set_marker(&marker, buffer, pos)?;
            Ok(Value::Void)
        };
    "region-active?" (0, Some(0)) "Whether the region is active." =>
        |ed, _| Ok((ed.buffer().mark_active && ed.buffer().mark().is_some()).into());
    "activate-mark!" (0, Some(0)) "Activate the region." =>
        |ed, _| {
            ed.buffer_mut().mark_active = true;
            Ok(Value::Void)
        };
    "deactivate-mark!" (0, Some(0)) "Deactivate the region." =>
        |ed, _| {
            ed.buffer_mut().mark_active = false;
            Ok(Value::Void)
        };
    "kill-region" (2, Some(2)) "Delete the text between two positions and put it on the kill ring." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            let text = ed.delete(a.min(b)..a.max(b))?;
            ed.kill_new(text);
            Ok(Value::Void)
        };
    "kill-new" (1, Some(1)) "Put a string on the kill ring." =>
        |ed, args| {
            ed.kill_new(string(args, 0)?.to_owned());
            Ok(Value::Void)
        };
    "kill-ring-entries" (0, Some(0)) "The strings on the kill ring, newest first. What other programs copied is among them." =>
        |ed, _| Ok(Value::List(ed.kill_ring_entries().into_iter().map(Value::from).collect()));
    "kill-ring-remove!" (1, Some(1)) "Take the entry at an index of the kill ring, counted from 0 for the newest, off it." =>
        |ed, args| {
            ed.kill_ring_remove(usize::try_from(int(args, 0)?).unwrap_or(usize::MAX));
            Ok(Value::Void)
        };
    "keep-from-program!" (1, Some(1)) "An error if the code that runs was asked for by a program and not by the user: Scheme that came over the socket to be evaluated, as from a language model, or what such code left to run. The argument says what is not given, for the message. For code that hands out a secret." =>
        |ed, args| {
            if ed.for_program() {
                return Err(CmdError::msg(format!("a program is not given {}", string(args, 0)?)));
            }
            Ok(Value::Void)
        };
    "clipboard-set!" (1, Some(1)) "Put a secret, such as a password, on the system clipboard and not on the kill ring, for the user to paste somewhere; C-y yanks it too while the clipboard holds it. Programs that keep what was on the clipboard are asked not to keep it. Returns whether there is a clipboard. (clipboard-clear!) takes it off again." =>
        |ed, args| Ok(ed.set_clipboard_secret(string(args, 0)?).into());
    "clipboard-clear!" (0, Some(0)) "Take what clipboard-set! put on the clipboard off it, if the clipboard still holds it: not if the editor or another program has copied something since. Returns whether the clipboard was cleared." =>
        |ed, _| Ok(ed.clear_clipboard_secret().into());
    "current-kill" (0, Some(0)) "The newest kill ring entry, or #f." =>
        |ed, _| Ok(ed.current_kill().into());

    // Commands and keys

    "%define-command" (3, Some(3)) "Define a command: name, documentation, procedure." =>
        |ed, args| {
            let Value::Func(func) = &args[2] else {
                return Err(wrong_type(2, "a procedure", &args[2]));
            };
            ed.define_command(name(args, 0)?, string(args, 1)?, CommandBody::Script(func.clone()));
            Ok(Value::Void)
        };
    "%script-command" (1, Some(1)) "The procedure of a command defined in Scheme, or #f." =>
        |ed, args| Ok(match ed.command(name(args, 0)?).map(|command| &command.body) {
            Some(CommandBody::Script(func)) => Value::Func(func.clone()),
            _ => Value::Bool(false),
        });
    "%call-native-command" (1, Some(1)) "Run a built-in command by name." =>
        |ed, args| {
            let name = name(args, 0)?;
            match ed.native_command(name) {
                Some(run) => run(ed).map(|()| Value::Void),
                None if ed.command(name).is_some() => {
                    Err(CmdError::msg(format!("{name} is not a built-in command")))
                }
                None => Err(CmdError::msg(format!("Unknown command: {name}"))),
            }
        };
    "%restore-native-command" (1, Some(1)) "Make a name stand for its built-in command again." =>
        |ed, args| {
            let name = name(args, 0)?;
            let Some(run) = ed.native_command(name) else {
                return Err(CmdError::msg(format!("{name} is not a built-in command")));
            };
            let doc = ed.command(name).map(|command| command.doc.clone()).unwrap_or_default();
            ed.define_command(name, &doc, CommandBody::Native(run));
            Ok(Value::Void)
        };
    "%native-command?" (1, Some(1)) "Whether there is a built-in command of this name, even if a command defined in Scheme has taken the name." =>
        |ed, args| Ok(ed.native_command(name(args, 0)?).is_some().into());
    "command-names" (0, Some(0)) "The names of all commands, as strings, in order." =>
        |ed, _| {
            let mut names: Vec<&str> = ed.command_names().collect();
            names.sort_unstable();
            Ok(Value::List(names.into_iter().map(Value::from).collect()))
        };
    "command?" (1, Some(1)) "Whether a command with this name exists." =>
        |ed, args| Ok(ed.command(name(args, 0)?).is_some().into());
    "command-documentation" (1, Some(1)) "Documentation of a command, or #f." =>
        |ed, args| Ok(ed.command(name(args, 0)?).map(|command| command.doc.as_str()).into());
    "command-summary" (1, Some(1)) "What help shows of a command: the first sentence of its documentation, on one line, or #f if there is no such command." =>
        |ed, args| Ok(ed.command(name(args, 0)?).map(|command| amacs_core::doc_summary(&command.doc)).into());
    "prefix-arg" (0, Some(0)) "Numeric prefix argument of the running command; 1 if none was given." =>
        |ed, _| Ok(Value::Int(ed.arg()));
    "prefix-arg-given?" (0, Some(0)) "Whether the running command was given a prefix argument." =>
        |ed, _| Ok(ed.raw_prefix().is_some().into());
    "%bind-key" (3, Some(3)) "Bind a key sequence in a keymap: keymap name, keys, command name. With #t for the keys, the command is the keymap's default: it runs for any single key that no active keymap binds." =>
        |ed, args| {
            let command = name(args, 2)?.to_owned();
            if args[1] == Value::Bool(true) {
                ed.keymap_mut(name(args, 0)?).set_default(Some(&command));
                return Ok(Value::Void);
            }
            let keys = keys(args, 1)?;
            ed.keymap_mut(name(args, 0)?).bind(&keys, &command);
            Ok(Value::Void)
        };
    "%unbind-key" (2, Some(2)) "Remove a key binding from a keymap: keymap name, keys; #t for the keys removes the default." =>
        |ed, args| {
            if args[1] == Value::Bool(true) {
                ed.keymap_mut(name(args, 0)?).set_default(None);
                return Ok(Value::Void);
            }
            let keys = keys(args, 1)?;
            ed.keymap_mut(name(args, 0)?).unbind(&keys);
            Ok(Value::Void)
        };
    "this-command" (0, Some(0)) "The name of the command that is running, as a symbol, or #f outside a command." =>
        |ed, _| Ok(ed.this_command().map(Value::sym).into());
    "last-key" (0, Some(0)) "The key that ran the command that is running, as a string such as \"a\", \"C-x\" or \"<paste>\"; for a command bound as a keymap's default, which key it was. #f before any key." =>
        |ed, _| Ok(ed.last_key().map(|key| key.to_string()).into());
    "set-drag-payload!" (1, Some(2)) "Say what the pointer carries while its button is held, which another program gets if the pointer leaves the window with it: (set-drag-payload! 'files list-of-file-names), (set-drag-payload! 'text string), or (set-drag-payload! #f) for nothing. It carries nothing again when the button is let go. A command bound to <drag-out> is run when the pointer has left with it." =>
        |ed, args| {
            let payload = match (&args[0], args.get(1)) {
                (Value::Bool(false), None) => None,
                (Value::Sym(kind), Some(_)) if kind == "files" => {
                    Some(amacs_proto::DragPayload::Files(strings(args, 1)?))
                }
                (Value::Sym(kind), Some(_)) if kind == "text" => {
                    let text = string(args, 1)?;
                    if text.len() > amacs_proto::SELECTION_MAX {
                        return Err(CmdError::msg("That is more text than can be dragged"));
                    }
                    Some(amacs_proto::DragPayload::Text(text.to_owned()))
                }
                _ => {
                    return Err(CmdError::msg(
                        "set-drag-payload! takes 'files and a list, 'text and a string, or #f",
                    ));
                }
            };
            ed.set_drag_payload(payload);
            Ok(Value::Void)
        };
    "set-pointer-shape!" (1, Some(1)) "Say what the pointer looks like where it is now, in a window of the system: the symbol hand over what a press follows, as a link; grabbing while it carries something that would be moved to where it is, copy where that would be copied, no-drop where it cannot be put; arrow, text or progress; or #f for what it looks like anyway. A command that drags something says so at each move, and a procedure on pointer-move-hook says so for what is under the pointer, which (mouse-position) gives. It is forgotten when the pointer moves on with no button held, and when a button is pressed or let go. Unsaid, the pointer looks as the pointer-shape option of the buffer under it says." =>
        |ed, args| {
            use amacs_proto::PointerShape;
            let shape = match &args[0] {
                Value::Bool(false) => None,
                Value::Sym(name) => Some(match name.as_str() {
                    "text" => PointerShape::Text,
                    "arrow" => PointerShape::Arrow,
                    "grabbing" => PointerShape::Grabbing,
                    "copy" => PointerShape::Copy,
                    "no-drop" => PointerShape::NoDrop,
                    "hand" => PointerShape::Hand,
                    "progress" => PointerShape::Progress,
                    _ => {
                        return Err(CmdError::msg(
                            "set-pointer-shape! takes text, arrow, hand, grabbing, copy, no-drop, progress or #f",
                        ));
                    }
                }),
                _ => {
                    return Err(CmdError::msg(
                        "set-pointer-shape! takes a symbol or #f",
                    ));
                }
            };
            ed.set_pointer_shape(shape);
            Ok(Value::Void)
        };
    "last-drop-text" (0, Some(0)) "The text last dropped on a window by another program, which the command bound to <drop-text> takes from here." =>
        |ed, _| Ok(Value::from(ed.last_drop_text()));
    "last-drop" (0, Some(0)) "The list of file names last dropped on a window by another program, which the command bound to <drop> takes from here." =>
        |ed, _| Ok(Value::List(ed.last_drop().iter().map(Value::str).collect()));
    "last-paste" (0, Some(0)) "The text last pasted into a buffer whose keymap binds <paste>, which the command bound to it takes from here. #f before any." =>
        |ed, _| Ok(ed.last_paste().map(str::to_owned).into());
    "keymap-bindings" (1, Some(1)) "Every key sequence that a keymap binds: lists of the keys, as a string such as \"C-x C-f\", and the name of the command, in the order of the keys. A keymap has the name of its mode; the keys that hold everywhere are in global." =>
        |ed, args| {
            let bindings = ed.keymap_bindings(name(args, 0)?);
            Ok(Value::List(
                bindings
                    .into_iter()
                    .map(|(keys, command)| Value::List(vec![keys.into(), command.into()]))
                    .collect(),
            ))
        };
    "active-keymaps" (0, Some(0)) "The names of the keymaps that a key is looked up in, in the current buffer, the first one first: those of the minor modes, of the major mode and of its parents, and then global." =>
        |ed, _| {
            let names: Vec<Value> = ed.active_keymaps().into_iter().map(Value::from).collect();
            Ok(Value::List(names))
        };
    "command-keys" (1, Some(1)) "The key sequences that run a command in the current buffer, as strings." =>
        |ed, args| {
            let keys = ed.keys_for(name(args, 0)?);
            Ok(Value::List(keys.into_iter().map(Value::from).collect()))
        };
    "key-binding" (1, Some(1)) "Name of the command a key sequence runs in the current buffer, or #f." =>
        |ed, args| {
            let keys = keys(args, 0)?;
            Ok(ed.key_binding(&keys).map(Value::Sym).unwrap_or(Value::Bool(false)))
        };

    // Messages and prompts

    "%message" (1, Some(1)) "Show a string in the echo area." =>
        |ed, args| {
            ed.message(string(args, 0)?);
            Ok(Value::Void)
        };
    "log-message" (1, Some(1)) "Append a string to the *Messages* buffer." =>
        |ed, args| {
            ed.log(string(args, 0)?);
            Ok(Value::Void)
        };
    "%queue-eval" (1, Some(1)) "Evaluate source text at top level once the running code has returned to the editor." =>
        |ed, args| {
            ed.queue_eval(string(args, 0)?, false)?;
            Ok(Value::Void)
        };
    "%read-string" (3, Some(3)) "Start reading a string: prompt, initial input, completion kind. Returns a promise." =>
        |ed, args| {
            let completion = completion(args, 2)?;
            let id = ed.read_string_promise(string(args, 0)?, string(args, 1)?, completion)?;
            Ok(Value::Int(id as i64))
        };
    "%read-secret" (1, Some(1)) "Start reading a secret, such as a password: the prompt. What is typed is drawn as stars, is in no history, and no hook sees it. Returns a promise." =>
        |ed, args| {
            if ed.for_program() {
                return Err(CmdError::msg("a program is not given what the user types as a secret"));
            }
            Ok(Value::Int(ed.read_secret_promise(string(args, 0)?)? as i64))
        };
    "%askpass-ticket" (3, Some(3)) "Make a ticket for a program that is about to be started and may ask the user something through the helper of the editor: who it is, in the words that start the question, and the host and the user that it may want a password for, each a string or #f. Its questions are shown in the frame that is current now. Returns the ticket, a string. An error if nobody can answer in this session, as in a batch run. See askpass-environment." =>
        |ed, args| {
            if ed.for_program() {
                return Err(CmdError::msg("a program is not given a ticket to ask the user with"));
            }
            let part = |index: usize| args[index].as_name().map(str::to_owned);
            Ok(ed.askpass_ticket(string(args, 0)?, part(1), part(2))?.into())
        };
    "%askpass-set-variables!" (1, Some(1)) "Set the environment variables that lead programs to the helper of the editor: a list of lists of a name and a value, where the value is a string or the symbol helper, which stands for the path of the helper. The two variables that lead the helper to the editor are added by the editor. See askpass-variables." =>
        |_, args| {
            let Value::List(items) = &args[0] else {
                return Err(wrong_type(0, "a list", &args[0]));
            };
            let variables = items.iter().map(|item| match item {
                Value::List(pair) if pair.len() == 2 => match (&pair[0], &pair[1]) {
                    (Value::Str(name), Value::Str(text)) => Ok((name.clone(), amacs_core::askpass::Setting::Text(text.clone()))),
                    (Value::Str(name), Value::Sym(hole)) if hole == "helper" => Ok((name.clone(), amacs_core::askpass::Setting::Helper)),
                    _ => Err(CmdError::msg("a variable is a list of a name and a string or the symbol helper")),
                },
                _ => Err(CmdError::msg("a variable is a list of a name and a string or the symbol helper")),
            }).collect::<CmdResult<Vec<_>>>()?;
            amacs_core::askpass::set_variables(variables);
            Ok(Value::Void)
        };
    "prompt-open?" (0, Some(0)) "Whether the user is asked something in the current frame: a prompt in the minibuffer, or a question that one key answers, such as y-or-n? asks." =>
        |ed, _| Ok(ed.prompt_open().into());
    "%prompt-abandon!" (1, Some(1)) "Close the prompt that a promise stands for, if it is the one that is open, as if the user had left it. Returns whether it was open." =>
        |ed, args| {
            let id = u64::try_from(int(args, 0)?).map_err(|_| wrong_type(0, "a promise", &args[0]))?;
            Ok(ed.abandon_prompt(id).into())
        };
    "%askpass-variables" (1, Some(1)) "The environment variables that a program with a ticket is started with, as a list of lists of a name and a value: they lead ssh, sudo -A and git to the helper of the editor, and the helper to the editor. See askpass-environment." =>
        |_, args| Ok(Value::List(
            amacs_core::askpass::environment(string(args, 0)?)
                .into_iter()
                .map(|(name, value)| Value::List(vec![name.into(), value.into()]))
                .collect(),
        ));
    "%askpass-release!" (1, Some(1)) "End a ticket that %askpass-ticket made: its program is done, and nothing can be asked with it any more. Returns whether the ticket was known. See askpass-done!." =>
        |_, args| Ok(amacs_core::askpass::release(string(args, 0)?).into());
    "askpass-served?" (0, Some(0)) "Whether the editor answers the questions of programs in this session: it does as a server and in a terminal, and not in a batch run." =>
        |_, _| Ok(amacs_core::askpass::is_served().into());
    "%askpass-answer" (2, Some(2)) "Answer a question that a program asked through the helper of the editor: the number of the question, and the answer, a string, or #f for none. Returns whether the question was open." =>
        |ed, args| {
            if ed.for_program() {
                return Err(CmdError::msg("a program does not answer what the user is asked"));
            }
            let id = u64::try_from(int(args, 0)?).map_err(|_| wrong_type(0, "a question", &args[0]))?;
            Ok(amacs_core::askpass::answer(id, args[1].as_name().map(str::to_owned)).into())
        };
    "%completing-read" (3, Some(3)) "Start choosing among candidates: prompt, candidates, category. A candidate is a string or a list of a string and its annotation. Returns a promise." =>
        |ed, args| {
            let Value::List(items) = &args[1] else {
                return Err(wrong_type(1, "a list", &args[1]));
            };
            let candidates = items
                .iter()
                .map(|item| match item {
                    Value::Str(text) => Ok(Candidate::new(text)),
                    Value::List(parts) => match parts.as_slice() {
                        [Value::Str(text), Value::Str(annotation)] => {
                            Ok(Candidate::annotated(text, annotation))
                        }
                        _ => Err(CmdError::msg("a candidate list must be (text annotation)")),
                    },
                    other => Err(wrong_type(1, "a list of strings or (text annotation) lists", other)),
                })
                .collect::<CmdResult<Vec<_>>>()?;
            let completion = Completion::Items {
                candidates,
                category: name(args, 2)?.to_owned(),
            };
            let id = ed.read_string_promise(string(args, 0)?, "", completion)?;
            Ok(Value::Int(id as i64))
        };
    "%y-or-n" (1, Some(1)) "Start asking a yes-or-no question. Returns a promise." =>
        |ed, args| Ok(Value::Int(ed.ask_yes_no_promise(string(args, 0)?) as i64));

    // Options, hooks and modes

    "define-option" (3, Some(3)) "Define a user option: name, default value, documentation." =>
        |ed, args| {
            ed.define_option(name(args, 0)?, args[1].clone(), string(args, 2)?);
            Ok(Value::Void)
        };
    "option" (1, Some(1)) "Value of an option in the current buffer." =>
        |ed, args| ed.option(name(args, 0)?);
    "option-names" (0, Some(0)) "The names of all options, as strings, in order." =>
        |ed, _| Ok(Value::List(ed.option_names().into_iter().map(Value::Str).collect()));
    "option-documentation" (1, Some(1)) "What an option is for, or #f if there is no such option." =>
        |ed, args| Ok(ed.option_doc(name(args, 0)?).map_or(Value::Bool(false), Value::str));
    "option-default" (1, Some(1)) "The value that an option has where it has not been set. An option that is not there is an error." =>
        |ed, args| {
            let name = name(args, 0)?;
            ed.option_default(name)
                .cloned()
                .ok_or_else(|| CmdError::msg(format!("Unknown option: {name}")))
        };
    "set-option!" (2, Some(2)) "Set the global value of an option." =>
        |ed, args| ed.set_option(name(args, 0)?, args[1].clone()).map(|()| Value::Void);
    "kill-local!" (1, Some(1)) "Take away the value that set-local! gave an option in the current buffer: the buffer has the value that holds everywhere again." =>
        |ed, args| {
            ed.kill_local_option(name(args, 0)?)?;
            Ok(Value::Void)
        };
    "set-local!" (2, Some(2)) "Set the value of an option in the current buffer only." =>
        |ed, args| ed.set_local_option(name(args, 0)?, args[1].clone()).map(|()| Value::Void);
    "%telemetry" (1, Some(1)) "What ran and how long it took, as lists of kind, name, count, microseconds in all, microseconds of the longest time, and count of slow times: of this session with #f, of every session of this editor with #t, and of every session of the editor that the user works in with 'everyday." =>
        |ed, args| {
            let entries = match &args[0] {
                Value::Bool(false) => ed.telemetry(),
                Value::Sym(scope) if scope == "everyday" => ed.telemetry_saved(true),
                _ => ed.telemetry_saved(false),
            };
            Ok(Value::List(
                entries
                    .into_iter()
                    .map(|(kind, name, stat)| {
                        let number = |n: u64| Value::Int(i64::try_from(n).unwrap_or(i64::MAX));
                        Value::List(vec![
                            Value::Sym(kind),
                            Value::Str(name),
                            number(stat.count),
                            number(stat.total),
                            number(stat.max),
                            number(stat.slow),
                        ])
                    })
                    .collect(),
            ))
        };
    "%telemetry-clear!" (0, Some(0)) "Forget what ran, in this session and in the state directory." =>
        |ed, _| ed.clear_telemetry().map(|()| Value::Void);
    "%hook-active!" (2, Some(2)) "Tell the editor whether a hook has any functions." =>
        |ed, args| {
            ed.set_hook_active(name(args, 0)?, boolean(args, 1));
            Ok(Value::Void)
        };
    "%define-mode" (3, Some(3)) "Register a mode: name, parent mode or #f, name for the mode line." =>
        |ed, args| {
            let parent = args[1].as_name().map(str::to_owned);
            ed.define_mode(name(args, 0)?, parent.as_deref(), string(args, 2)?);
            Ok(Value::Void)
        };
    "%mode-parent" (1, Some(1)) "Parent of a mode, or #f." =>
        |ed, args| Ok(ed.mode_parent(name(args, 0)?).map(Value::sym).unwrap_or(Value::Bool(false)));
    "%set-major-mode!" (1, Some(1)) "Set the current buffer's major mode." =>
        |ed, args| ed.set_major_mode(name(args, 0)?).map(|()| Value::Void);
    "major-mode" (0, Some(0)) "The current buffer's major mode, as a symbol." =>
        |ed, _| Ok(Value::sym(&ed.buffer().major_mode));
    "%set-minor-mode!" (3, Some(3)) "Turn a minor mode on or off: name, global?, enabled?." =>
        |ed, args| {
            ed.set_minor_mode(name(args, 0)?, boolean(args, 1), boolean(args, 2))
                .map(|()| Value::Void)
        };
    "minor-mode-enabled?" (1, Some(1)) "Whether a minor mode is on in the current buffer or globally." =>
        |ed, args| Ok(ed.minor_mode_enabled(name(args, 0)?).into());

    // Languages, faces and themes

    "set-buffer-language!" (1, Some(1)) "Set the language of the current buffer, which decides highlighting and indentation; #f for none." =>
        |ed, args| {
            ed.set_language(args[0].as_name())?;
            Ok(Value::Void)
        };
    "%define-rule-language" (3, Some(3)) "Define a language that is read by rules: its name, what starts a comment or #f, and a list of rules, each a list of a regular expression and (group kind) lists." =>
        |ed, args| {
            let comment = args[1].as_name().map(str::to_owned);
            ed.define_rule_language(name(args, 0)?, comment.as_deref(), rules(args, 2)?)?;
            Ok(Value::Void)
        };
    "set-syntax-keywords!" (2, Some(2)) "Say which words at the start of a heading mark it as still to do, and which as done, in the current buffer: two lists of strings. They are coloured as such where the language of the buffer has headings with states, as Org has. Setting the language of the buffer anew forgets them." =>
        |ed, args| {
            let (not_done, done) = (strings(args, 0)?, strings(args, 1)?);
            ed.buffer_mut().set_syntax_keywords(not_done, done);
            Ok(Value::Void)
        };
    "buffer-language" (0, Some(0)) "Name of the current buffer's language, or #f." =>
        |ed, _| Ok(ed.buffer().language().map(|language| language.name).into());
    "indent-line" (0, Some(0)) "Indent the current line as its language says." =>
        |ed, _| {
            ed.indent_current_line()?;
            Ok(Value::Void)
        };
    "load-theme" (1, Some(1)) "Switch to the named theme." =>
        |ed, args| {
            ed.faces_mut().load_theme(name(args, 0)?)?;
            Ok(Value::Void)
        };
    "current-theme" (0, Some(0)) "Name of the theme in use, as a symbol." =>
        |ed, _| Ok(Value::sym(ed.faces().theme()));
    "theme-names" (0, Some(0)) "Names of all themes, as strings." =>
        |ed, _| Ok(Value::List(ed.faces().theme_names().map(Value::from).collect()));
    "define-theme" (3, Some(3)) "Define a theme: its name, the theme it starts from, and a list of (name value) palette entries that differ. A value is \"#rrggbb\" or the name of another entry." =>
        |ed, args| {
            let entries = name_pairs(args, 2)?;
            let (theme, base) = (name(args, 0)?.to_owned(), name(args, 1)?.to_owned());
            ed.faces_mut().define_theme(&theme, &base, entries)?;
            Ok(Value::Void)
        };
    "set-palette-overrides!" (1, Some(1)) "Replace palette entries in every theme: a list of (name value) lists, such as '((comment yellow-faint))." =>
        |ed, args| {
            let entries = name_pairs(args, 0)?;
            ed.faces_mut().set_overrides(entries);
            Ok(Value::Void)
        };
    "set-face!" (1, None) "Change a face, or define a new one: its name, then attributes and values. The attributes are 'fg and 'bg (a palette name, \"#rrggbb\" or #f) 'bold and 'italic (booleans), 'underline (#t, #f, or 'wavy for a wave), 'underline-color for a line in another colour than the text, and 'box (the colour of thin lines above and below)." =>
        |ed, args| {
            let face = name(args, 0)?.to_owned();
            let mut spec = ed.faces().spec(&face).cloned().unwrap_or_default();
            apply_face_attributes(&mut spec, &args[1..])?;
            ed.faces_mut().set_face(&face, spec);
            Ok(Value::Void)
        };

    // Language servers, formatters and snippets

    "lsp-server!" (2, Some(3)) "Say which program is the language server for some languages: a language name or a list of them, the command as a list of strings, and optionally the server's initialization options as a string of JSON." =>
        |ed, args| {
            let command = strings(args, 1)?;
            let (program, rest) = command
                .split_first()
                .ok_or_else(|| CmdError::msg("the command needs a program"))?;
            let options = match args.get(2) {
                Some(Value::Str(json)) => serde_json::from_str(json)
                    .map_err(|error| CmdError::msg(format!("the options are not JSON: {error}")))?,
                Some(Value::Bool(false)) | None => serde_json::Value::Null,
                Some(other) => return Err(wrong_type(2, "a string of JSON", other)),
            };
            ed.lsp_define_server(ServerConfig {
                languages: strings(args, 0)?,
                program: program.clone(),
                args: rest.to_vec(),
                options,
            });
            Ok(Value::Void)
        };
    "lsp-ensure" (0, Some(0)) "Attach the current buffer to the language server for its language, starting the server if need be. Does nothing if there is none." =>
        |ed, _| {
            ed.lsp_ensure()?;
            Ok(Value::Void)
        };
    "lsp-busy?" (0, Some(0)) "Whether a language server is starting or has yet to answer something." =>
        |ed, _| Ok(ed.lsp_busy().into());
    "buffer-diagnostics" (0, Some(0)) "The diagnostics of the current buffer: lists of start, end, severity ('error, 'warning or 'note) and message." =>
        |ed, _| Ok(ed.diagnostics_value());
    "define-formatter" (3, Some(3)) "Define a formatter: its name, the program, and its arguments as a list of strings, in which \"{file}\" stands for the buffer's file name. The program reads the text on standard input and writes it formatted to standard output." =>
        |ed, args| {
            let formatter = Formatter {
                program: string(args, 1)?.to_owned(),
                args: strings(args, 2)?,
            };
            ed.define_formatter(name(args, 0)?, formatter);
            Ok(Value::Void)
        };
    "format-buffer" (0, Some(0)) "Format the current buffer with the formatter its `formatter` option names. Returns whether the text changed." =>
        |ed, _| Ok(ed.format_buffer()?.into());
    "%define-snippet" (3, Some(3)) "Define a snippet: mode, name, and the template as a list." =>
        |ed, args| {
            let Value::List(elements) = &args[2] else {
                return Err(wrong_type(2, "a list", &args[2]));
            };
            let (mode, snippet) = (name(args, 0)?.to_owned(), name(args, 1)?.to_owned());
            ed.define_snippet(&mode, &snippet, elements.clone());
            Ok(Value::Void)
        };
    "%expand-snippet-data" (1, Some(1)) "Expand a template, given as a list without procedures, at point." =>
        |ed, args| {
            let Value::List(elements) = &args[0] else {
                return Err(wrong_type(0, "a list", &args[0]));
            };
            ed.expand_snippet_elements(elements.clone())?;
            Ok(Value::Void)
        };
    "snippet-names" (0, Some(0)) "Names of the snippets that apply in the current buffer." =>
        |ed, _| {
            let names = ed.snippets_here();
            Ok(Value::List(names.into_iter().map(|(name, _)| Value::from(name)).collect()))
        };

    "scroll-lines" (1, Some(1)) "Scroll the selected window by a number of lines, forward if positive. Point moves only to stay in view." =>
        |ed, args| {
            ed.scroll_lines(int(args, 0)?)?;
            Ok(Value::Void)
        };
    "project-root" (0, Some(0)) "Root directory of the current buffer's project, or #f if it is in none." =>
        |ed, _| {
            let root = ed.project_of(ed.working_directory());
            Ok(root.map(|root| root.display().to_string()).into())
        };

    // Text that code writes and decorates

    "%replace-buffer-text!" (1, Some(1)) "Make a string the whole text of the current buffer, whether or not it is read-only. The undo history and the faces laid over the text are dropped, point goes to the start, and the buffer counts as unchanged." =>
        |ed, args| {
            let text = string(args, 0)?;
            let buffer = ed.buffer_mut();
            buffer.reset(text.into());
            buffer.mark_saved();
            ed.set_point(0);
            Ok(Value::Void)
        };
    "add-face!" (3, Some(3)) "Lay a face over the text between two positions of the current buffer. The face is a name, as given to set-face!. It stays on that text as the text around it changes." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            let face = name(args, 2)?.to_owned();
            ed.buffer_mut().add_text_face(a.min(b)..a.max(b), &face);
            Ok(Value::Void)
        };
    "add-image!" (2, Some(4)) "Show the picture of a file under the line of a position of the current buffer: a PNG, JPEG, WebP or GIF file on this host, named as expand-file-name takes it. The picture is no text. It is drawn in rows of its own, in a frame that draws pictures, as large as it is and no larger than the third argument in rows (default 16) and the fourth in columns (default the width of the window); #f is the default. It stays with the char at the position as the text changes, and goes when that char is deleted or the text is replaced. Returns a number for remove-image!. A file that is no picture shows nothing, and messages say why." =>
        |ed, args| {
            let at = pos(ed, args, 0)?;
            let file = expand_path(string(args, 1)?, ed.working_directory());
            let limit = |index: usize| match args.get(index) {
                None | Some(Value::Bool(false)) => Ok(None),
                Some(Value::Int(n)) if *n > 0 => Ok(Some(*n as usize)),
                Some(other) => Err(wrong_type(index, "a number above 0 or #f", other)),
            };
            let (rows, cols) = (limit(2)?, limit(3)?);
            Ok(Value::Int(ed.add_image(at, &file, rows, cols) as i64))
        };
    "remove-image!" (1, Some(1)) "Take a picture out of the current buffer: the one that add-image! returned this number for. Returns whether there was one." =>
        |ed, args| {
            let id = u64::try_from(int(args, 0)?).unwrap_or(u64::MAX);
            Ok(ed.buffer_mut().remove_image(id).into())
        };
    "clear-images!" (0, Some(0)) "Take every picture out of the current buffer." =>
        |ed, _| {
            ed.buffer_mut().clear_images();
            Ok(Value::Void)
        };
    "buffer-images" (0, Some(0)) "The pictures of the current buffer, in the order of their positions: a list of lists of the number that add-image! returned, the position, the file, and the rows that the picture takes in the frame last drawn, 0 where it is not shown." =>
        |ed, _| {
            Ok(Value::List(
                ed.buffer()
                    .images()
                    .iter()
                    .map(|image| {
                        Value::List(vec![
                            Value::Int(image.id as i64),
                            Value::Int(image.pos as i64),
                            image.file.display().to_string().into(),
                            Value::Int(image.rows() as i64),
                        ])
                    })
                    .collect(),
            ))
        };
    "set-image-view!" (2, Some(4)) "Look at a picture of the current buffer, the one that add-image! returned this number for, at a size and around a point. The size is in hundredths of the picture's own: 100 is a pixel of the screen for each pixel of the file, 400 is four times that, and 0 is the size at which all of the picture fits in its rows and columns, no larger than it is. The third and fourth arguments are the point of the picture that is in the middle, in pixels of the file from its left and its top (default the point that is in the middle now, and the middle of the picture before it is drawn): the rows and columns of the picture show what they have room for around it, and no more than the picture has. A picture that is looked at is read with more of its pixels than one that is only shown. #f as the size only shows the picture again. Returns whether there is such a picture. See image-view." =>
        |ed, args| {
            let id = u64::try_from(int(args, 0)?).unwrap_or(u64::MAX);
            let zoom = match &args[1] {
                Value::Bool(false) => None,
                Value::Int(n) if *n >= 0 => Some(*n as f64),
                Value::Float(n) if *n >= 0.0 => Some(*n),
                other => return Err(wrong_type(1, "a number that is not below 0, or #f", other)),
            };
            let at = |index: usize| match args.get(index) {
                None | Some(Value::Bool(false)) => Ok(None),
                Some(Value::Int(n)) if *n >= 0 => Ok(Some(u32::try_from(*n).unwrap_or(u32::MAX))),
                Some(Value::Float(n)) if *n >= 0.0 => Ok(Some(n.round() as u32)),
                Some(other) => Err(wrong_type(index, "a number that is not below 0, or #f", other)),
            };
            let point = (at(2)?, at(3)?);
            // A size that is asked for is never the one that fits.
            let zoom = zoom.map(|zoom| if zoom == 0.0 { 0 } else { ((zoom * 10.0).round() as u32).max(1) });
            Ok(ed.look_at_image(id, zoom, point).into())
        };
    "image-view" (1, Some(1)) "What is seen of a picture of the current buffer that set-image-view! looks at, in the frame last drawn: a list of the size in hundredths of the picture's own, the point of the picture that is in the middle, the width and height of the part that is seen, and the width and height of the picture, all in pixels of the file. #f for a picture that is not looked at or not drawn, as in a terminal or while its file is read." =>
        |ed, args| {
            let id = u64::try_from(int(args, 0)?).unwrap_or(u64::MAX);
            Ok(match ed.image_seen(id) {
                None => Value::Bool(false),
                Some(shown) => Value::List(vec![
                    Value::Float(f64::from(shown.zoom) / 10.0),
                    Value::Int(shown.x.into()),
                    Value::Int(shown.y.into()),
                    Value::Int(shown.width.into()),
                    Value::Int(shown.height.into()),
                    Value::Int(shown.natural.0.into()),
                    Value::Int(shown.natural.1.into()),
                ]),
            })
        };
    "frame-draws-images?" (0, Some(0)) "Whether the current frame draws pictures: a window does, a terminal does not." =>
        |ed, _| Ok(ed.frame_draws_images().into());
    "buffer-default-face" (0, Some(1)) "The name of the default face of a buffer (default the current one), or #f for the theme's default." =>
        |ed, args| Ok(buffer(ed, args, 0)?.default_face().map(Value::sym).into());
    "set-buffer-default-face!" (1, Some(2)) "Give a buffer (default the current one) a default face of its own, a name, in place of the theme's: the background and foreground of empty cells and of text with no face take its colours. #f restores the theme's default." =>
        |ed, args| {
            let face = match &args[0] {
                Value::Bool(false) => None,
                other => Some(other.as_name().ok_or_else(|| wrong_type(0, "a face name or #f", other))?.to_owned()),
            };
            let buffer = buffer_arg(ed, args, 1)?;
            ed.set_buffer_default_face(buffer, face);
            Ok(Value::Void)
        };
    "add-span!" (2, None) "Lay colours and attributes over the text between two positions of the current buffer, without a face of a name: after the positions come attributes and values in pairs, as set-face! takes them, among fg, bg, bold, italic, underline, underline-color and inverse. Colours are palette names or \"#rrggbb\", looked up now. The span stays on its text as the text around it changes, and takes the place of spans under it." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            let attrs = span_attributes(ed, &args[2..])?;
            ed.buffer_mut().add_span(a.min(b)..a.max(b), attrs);
            Ok(Value::Void)
        };
    "clear-spans!" (0, Some(2)) "Take away the spans that add-span! laid over the current buffer: those that touch the text between two positions, which are cut there, or all of them." =>
        |ed, args| {
            let range = match args.len() {
                0 => None,
                2 => {
                    let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
                    Some(a.min(b)..a.max(b))
                }
                _ => return Err(CmdError::msg("give both ends of the range, or neither")),
            };
            ed.buffer_mut().clear_spans(range);
            Ok(Value::Void)
        };
    "clear-faces!" (0, Some(2)) "Take away the faces that add-face! laid over the current buffer: those that touch the text between two positions, or all of them." =>
        |ed, args| {
            let range = match args.len() {
                0 => None,
                2 => {
                    let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
                    Some(a.min(b)..a.max(b))
                }
                _ => return Err(CmdError::msg("give both ends of the range, or neither")),
            };
            ed.buffer_mut().clear_text_faces(range);
            Ok(Value::Void)
        };
    "hide-lines!" (2, Some(2)) "Hide the lines of the current buffer that the text between two positions touches; an end at the start of a line leaves that line shown. The line before them shows a mark that lines are hidden after it. The first line of a buffer is never hidden. The lines stay hidden as the text changes, until show-lines! or reveal! shows them, or a command leaves point among them. Lines that are hidden within hidden lines stay so when the outer ones are shown. Point in a window moves to the line before what is hidden." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            ed.hide_lines(ed.window().buffer, a.min(b)..a.max(b));
            Ok(Value::Void)
        };
    "show-lines!" (0, Some(2)) "Show hidden lines of the current buffer again: those whose first line starts in the text between two positions, or all of them." =>
        |ed, args| {
            let range = match args.len() {
                0 => None,
                2 => {
                    let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
                    Some(a.min(b)..a.max(b))
                }
                _ => return Err(CmdError::msg("give both ends of the range, or neither")),
            };
            ed.buffer_mut().show_lines(range);
            Ok(Value::Void)
        };
    "reveal!" (0, Some(1)) "Show the line that a position (default point) is on, if it is hidden: all hidden lines around it are shown, and those that are hidden beside it stay so." =>
        |ed, args| {
            let pos = pos_or_point(ed, args, 0)?;
            ed.buffer_mut().reveal(pos);
            Ok(Value::Void)
        };
    "hidden?" (0, Some(1)) "Whether a position (default point) is on a hidden line." =>
        |ed, args| {
            let pos = pos_or_point(ed, args, 0)?;
            Ok(ed.buffer().folds().hidden(pos).into())
        };
    "hidden-ranges" (0, Some(0)) "The hidden lines of the current buffer, in order: a list of lists of the start of the first hidden line and the end of the last one with its newline, which is what hide-lines! takes. Lines that are hidden within others come after them." =>
        |ed, _| {
            let len = ed.buffer().len();
            Ok(Value::List(
                ed.buffer()
                    .folds()
                    .all()
                    .iter()
                    .map(|fold| {
                        Value::List(vec![
                            Value::Int((fold.start + 1) as i64),
                            Value::Int((fold.end + 1).min(len) as i64),
                        ])
                    })
                    .collect(),
            ))
        };
    "set-line-signs!" (1, Some(1)) "Replace the marks beside the lines of the current buffer: a list of lists of a line number, counting from 1, and the name of the face to draw its mark in. The marks are shown where the line numbers are." =>
        |ed, args| {
            let Value::List(entries) = &args[0] else {
                return Err(wrong_type(0, "a list", &args[0]));
            };
            let mut signs = Vec::new();
            for entry in entries {
                match entry {
                    Value::List(parts) if parts.len() == 2 => match (&parts[0], parts[1].as_name()) {
                        (Value::Int(line), Some(face)) if *line >= 1 => {
                            signs.push((*line as usize - 1, face.to_owned()));
                        }
                        _ => return Err(wrong_type(0, "a list of (line face)", entry)),
                    },
                    other => return Err(wrong_type(0, "a list of (line face)", other)),
                }
            }
            ed.buffer_mut().set_line_signs(signs);
            Ok(Value::Void)
        };
    "set-buffer-directory!" (1, Some(1)) "Set the directory that relative file names are taken from in the current buffer, for a buffer that visits no file; #f for the default." =>
        |ed, args| {
            let directory = match &args[0] {
                Value::Bool(false) => None,
                _ => Some(expand_path(string(args, 0)?, ed.working_directory())),
            };
            ed.buffer_mut().directory = directory;
            Ok(Value::Void)
        };
    "set-mode-line-text!" (1, Some(1)) "Set text that the mode line of the current buffer shows after its modes, for what code has to say about the buffer; #f for none." =>
        |ed, args| {
            let text = match &args[0] {
                Value::Bool(false) => None,
                _ => Some(string(args, 0)?.to_owned()),
            };
            ed.buffer_mut().mode_line = text;
            Ok(Value::Void)
        };
    "mode-line-text" (0, Some(0)) "The text that set-mode-line-text! gave the current buffer, or #f." =>
        |ed, _| Ok(ed.buffer().mode_line.clone().into());
    "set-global-mode-line-text!" (2, Some(2)) "Set text that the mode line of the selected window shows at its end, whatever its buffer: for what is of no one buffer, such as how much mail is not read. The first argument is a symbol or a string that names who says it, so that each feature has a text of its own; the texts are in the order of the names. #f or an empty string for none." =>
        |ed, args| {
            let name = name(args, 0)?.to_owned();
            match &args[1] {
                Value::Bool(false) => {
                    ed.global_mode_line.remove(&name);
                }
                _ => {
                    let text = string(args, 1)?;
                    if text.is_empty() {
                        ed.global_mode_line.remove(&name);
                    } else {
                        ed.global_mode_line.insert(name, text.to_owned());
                    }
                }
            }
            Ok(Value::Void)
        };
    "global-mode-line-text" (1, Some(1)) "The text that set-global-mode-line-text! gave under a name, or #f." =>
        |ed, args| {
            let name = name(args, 0)?.to_owned();
            Ok(ed.global_mode_line.get(&name).cloned().into())
        };

    // Files

    "expand-file-name" (1, Some(2)) "A file name made absolute: relative to the second argument, or to the working directory, with a leading ~ as the home directory and without . and .. parts." =>
        |ed, args| {
            let base = match args.get(1) {
                Some(_) => expand_path(string(args, 1)?, ed.working_directory()),
                None => ed.working_directory().to_owned(),
            };
            Ok(tidy_name(&expand_path(string(args, 0)?, &base)).display().to_string().into())
        };
    "abbreviate-file-name" (1, Some(1)) "A file name with the home directory written as ~." =>
        |_, args| Ok(amacs_core::abbreviate_path(std::path::Path::new(string(args, 0)?)).into());
    "file-name-directory" (1, Some(1)) "The directory part of a file name, without a slash at the end, or #f if it has none. Of a directory, that is its parent. The top directory of another host, /ssh:host:/, has none." =>
        |_, args| {
            let path = std::path::Path::new(string(args, 0)?);
            Ok(match file_system::split(path) {
                Some((host, at)) => at.parent().map(|parent| format!("{host}{}", parent.display())),
                None => path.parent().filter(|parent| !parent.as_os_str().is_empty()).map(|parent| parent.display().to_string()),
            }.into())
        };
    "file-name-nondirectory" (1, Some(1)) "The last part of a file name." =>
        |_, args| {
            let path = std::path::Path::new(string(args, 0)?);
            let path = file_system::split(path).map_or(path.to_owned(), |(_, at)| at);
            Ok(path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned()).into())
        };
    "%typed-file-name" (1, Some(1)) "A file name as a person typed it at a prompt, without what they typed over: as in Emacs, // and /~ start the name anew, so that \"~/src//ssh:evo:/etc\" is \"/ssh:evo:/etc\"." =>
        |_, args| Ok(amacs_core::typed_name(string(args, 0)?).into());
    "file-remote-prefix" (1, Some(1)) "The start of the name of a file on another host, which names the host: \"/ssh:evo:\" for \"/ssh:evo:/etc/hosts\". #f for a file of this machine." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            Ok(file_system::split(&path).map(|(host, _)| host).into())
        };
    "%define-remote-method" (8, Some(8)) "Put a way to reach a place into the table of methods, in place of one of the same name: its name, the command that enters the place, the whole command when it is the last step and has its own way to SFTP (or #f), how a step is written that the next one reaches through (or #f), whether what runs in the place is handed over as one line for a shell, whether a step may leave the host out, whom to be when a step names nobody (or #f), and whether the place has the files of the place before it. See define-remote-method." =>
        |_, args| {
            fn pieces(value: &Value) -> CmdResult<Vec<amacs_remote::Piece>> {
                use amacs_remote::Piece;
                let Value::List(parts) = value else {
                    return Err(CmdError::msg("a command is a list of strings, symbols and lists"));
                };
                parts.iter().map(|part| Ok(match part {
                    Value::Str(text) => Piece::Text(text.clone()),
                    Value::Sym(name) => match name.as_str() {
                        "host" => Piece::Host,
                        "user" => Piece::User,
                        "port" => Piece::Port,
                        "jumps" => Piece::Jumps,
                        other => return Err(CmdError::msg(format!("{other} is not a part of a command: host, user, port or jumps"))),
                    },
                    Value::List(inner) if matches!(inner.first(), Some(Value::Sym(name)) if name == "unasked") => {
                        Piece::Unasked(pieces(&Value::List(inner[1..].to_vec()))?)
                    }
                    Value::List(inner) if matches!(inner.first(), Some(Value::Sym(name)) if name == "terminal") => {
                        Piece::Terminal(pieces(&Value::List(inner[1..].to_vec()))?)
                    }
                    group @ Value::List(_) => Piece::Group(pieces(group)?),
                    _ => return Err(CmdError::msg("a command is a list of strings, symbols and lists")),
                })).collect()
            }
            let optional = |index: usize| match &args[index] {
                Value::Bool(false) => Ok(None),
                value => pieces(value).map(Some),
            };
            amacs_remote::define_method(amacs_remote::MethodDef {
                name: string(args, 0)?.to_owned(),
                command: pieces(&args[1])?,
                sftp: optional(2)?,
                jump: optional(3)?,
                line: boolean(args, 4),
                host_optional: boolean(args, 5),
                user: args[6].as_name().map(str::to_owned),
                stays: boolean(args, 7),
            });
            Ok(Value::Void)
        };
    "remote-method-names" (0, Some(0)) "The names of the ways to reach a place that file names can use, such as \"ssh\" and \"sudo\", in the order that they were defined. See define-remote-method." =>
        |_, _| Ok(Value::List(amacs_remote::method_names().into_iter().map(Value::from).collect()));
    "file-remote-steps" (1, Some(1)) "The name of a file on another host, taken apart: a list of its steps and its path there. Each step is a list of the method, the user or #f, the host (which may be empty) and the port or #f. For a name that starts as a remote one and is not whole, a list of the symbol error, a word for what is wrong (incomplete, unknown-method, no-host, bad-host or bad-port) and the text that is wrong. #f for the name of a file of this machine." =>
        |_, args| {
            use amacs_remote::{Location, ParseError};
            Ok(match Location::parse(string(args, 0)?) {
                Ok(Location::Local(_)) => Value::Bool(false),
                Ok(Location::Remote(remote)) => {
                    let steps = remote.hops.iter().map(|hop| Value::List(vec![
                        hop.method.as_str().into(),
                        hop.user.clone().into(),
                        hop.host.as_str().into(),
                        hop.port.map(i64::from).map_or(Value::Bool(false), Value::Int),
                    ])).collect();
                    Value::List(vec![Value::List(steps), remote.path.display().to_string().into()])
                }
                Err(error) => {
                    let (kind, text) = match &error {
                        ParseError::Incomplete => ("incomplete", String::new()),
                        ParseError::UnknownMethod(name) => ("unknown-method", name.clone()),
                        ParseError::NoHost(method) => ("no-host", method.clone()),
                        ParseError::BadHost(host) => ("bad-host", host.clone()),
                        ParseError::BadPort(port) => ("bad-port", port.clone()),
                    };
                    Value::List(vec![Value::sym("error"), Value::sym(kind), text.into()])
                }
            })
        };
    "remote-command" (1, Some(1)) "The command that the editor runs to reach the files of a place, as a list of the program and its arguments: for \"/ssh:evo:\" that is ssh with -s and what the method says. Its pipes speak SFTP. Nothing is run by this." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            let remote = file_system::remote(&path)
                .map_err(|error| CmdError::msg(error.to_string()))?
                .ok_or_else(|| CmdError::msg(format!("{} is a file of this machine", path.display())))?;
            let line = amacs_remote::command_line(&remote.hops, amacs_remote::Connections::global().asks()).map_err(|error| CmdError::msg(error.to_string()))?;
            Ok(Value::List(line.into_iter().map(Value::from).collect()))
        };
    "ssh-hosts" (0, Some(0)) "The hosts that the user's ssh knows by name: those that ~/.ssh/config and the files it includes name outright, then those of ~/.ssh/known_hosts. For each a list of its name, then what the configuration says of it, each a string or #f: the address behind the name, the user, the port and the host that it is reached through; and last whether it is only in known_hosts." =>
        |_, _| Ok(Value::List(amacs_remote::ssh_hosts().into_iter().map(|host| Value::List(vec![
            host.name.into(),
            host.host_name.into(),
            host.user.into(),
            host.port.into(),
            host.jump.into(),
            host.only_known.into(),
        ])).collect()));
    "set-prompt-hint!" (2, Some(2)) "Give the open prompt a line to show under its input: what the input means, or what to type next. The first argument is the input that the line is about, and the line shows while that is the input; the second is the line, or #f for none. A text of a few lines is shown as so many rows. For functions of prompt-change-hook." =>
        |ed, args| {
            ed.set_prompt_hint(string(args, 0)?, args[1].as_name().map(str::to_owned));
            Ok(Value::Void)
        };
    "set-prompt-offers!" (2, Some(5)) "Give the open prompt for a file name candidates for the last part of its input, besides the entries of the directory. The arguments: the input that they are for (nothing happens if the input is another by now); a name for what is offered, which stays the same while the candidates do, or #f to offer nothing; the text that narrows them; the candidates, each a list of its text, a few words about it, whether it is only the start of a name, which RET then goes on from, and, if it stands for a whole name and not for the last part of one, that name; and whether the entries of the directory are left out. For functions of prompt-change-hook." =>
        |ed, args| {
            let input = string(args, 0)?;
            let offers = match args.get(1).and_then(Value::as_name) {
                None => None,
                Some(stage) => {
                    let Some(Value::List(listed)) = args.get(3) else {
                        return Err(CmdError::msg("the candidates are a list"));
                    };
                    let candidates = listed.iter().map(|offer| match offer {
                        Value::List(parts) if !parts.is_empty() => Ok(amacs_core::Candidate {
                            text: parts[0].as_name().unwrap_or_default().to_owned(),
                            annotation: parts.get(1).and_then(Value::as_name).unwrap_or_default().to_owned(),
                            value: parts.get(3).and_then(Value::as_name).map(str::to_owned),
                            continues: parts.get(2).is_some_and(|more| *more != Value::Bool(false)),
                        }),
                        _ => Err(CmdError::msg("a candidate is a list of its text, its words and whether it goes on")),
                    }).collect::<CmdResult<Vec<_>>>()?;
                    Some(amacs_core::Offers {
                        stage: stage.to_owned(),
                        pattern: args.get(2).and_then(Value::as_name).unwrap_or_default().to_owned(),
                        candidates,
                        only: args.get(4).is_some_and(|only| *only != Value::Bool(false)),
                        input: input.to_owned(),
                    })
                }
            };
            ed.set_prompt_offers(input, offers);
            Ok(Value::Void)
        };
    "history-entries" (1, Some(1)) "What was answered before at prompts of a kind, the newest first: the kind is a symbol or a string, as completing-read takes for its category. The inputs are kept from one run of the editor to the next." =>
        |ed, args| {
            let kind = args[0].as_name().ok_or_else(|| CmdError::msg("the kind is a symbol or a string"))?;
            Ok(Value::List(ed.history_entries(kind).into_iter().map(Value::from).collect()))
        };
    "history-add!" (2, Some(2)) "Record a string as the newest answer of a kind of prompt, as if it had been typed there: see history-entries. One that is there already moves up." =>
        |ed, args| {
            let kind = args[0].as_name().ok_or_else(|| CmdError::msg("the kind is a symbol or a string"))?;
            ed.history_add(kind, string(args, 1)?.to_owned());
            Ok(Value::Void)
        };
    "remote-places" (0, Some(0)) "The places on other hosts whose files were reached before, the latest first, each as the start of the names of its files: \"/ssh:evo|sudo::\". They are kept from one run of the editor to the next, and offered first where the name of a file is typed." =>
        |ed, _| Ok(Value::List(ed.remote_places().into_iter().map(Value::from).collect()));
    "file-local-name" (1, Some(1)) "A file name as its own host knows it: \"/etc/hosts\" for \"/ssh:evo:/etc/hosts\", and the name itself for a file of this machine." =>
        |_, args| {
            let name = string(args, 0)?;
            Ok(match file_system::split(std::path::Path::new(name)) {
                Some((_, at)) => at.display().to_string(),
                None => name.to_owned(),
            }.into())
        };
    "file-exists?" (1, Some(1)) "Whether there is a file, directory or link of this name." =>
        |ed, args| Ok(file_system::symlink_metadata(&expand_path(string(args, 0)?, ed.working_directory())).is_ok().into());
    "file-directory?" (1, Some(1)) "Whether the name is that of a directory, or of a link to one." =>
        |ed, args| Ok(file_system::is_dir(&expand_path(string(args, 0)?, ed.working_directory())).into());
    "%directory-entries" (1, Some(1)) "What a directory holds, as directory-entries gives it, found before this returns." =>
        |ed, args| {
            let directory = expand_path(string(args, 0)?, ed.working_directory());
            let entries = amacs_core::list_directory(&directory)
                .map_err(|error| CmdError::msg(format!("cannot read {}: {error}", directory.display())))?;
            Ok(Value::List(entries.into_iter().map(Value::from).collect()))
        };
    "%start-file-job" (2, Some(3)) "Start work on files in the background, as what is on other hosts needs. The first argument says what: 'copy, 'move or 'rename with two names, 'delete with one, 'list with a directory, and 'directory with a name that should be one. Returns a promise for a list: #t and what the work gives, which is the entries for 'list and the whole name of the directory for 'directory, or #f and what went wrong. See copy-file, delete-file, rename-file and directory-entries." =>
        |ed, args| {
            use amacs_core::FileJob;
            let path = |index| Ok::<_, CmdError>(tidy_name(&expand_path(string(args, index)?, ed.working_directory())));
            let job = match (args[0].as_name(), args.len()) {
                (Some("copy"), 3) => FileJob::Copy(path(1)?, path(2)?),
                (Some("move"), 3) => FileJob::Move(path(1)?, path(2)?),
                (Some("rename"), 3) => FileJob::Rename(path(1)?, path(2)?),
                (Some("delete"), 2) => FileJob::Delete(path(1)?),
                (Some("list"), 2) => FileJob::List(path(1)?),
                (Some("directory"), 2) => FileJob::Directory(path(1)?),
                _ => return Err(CmdError::msg("no such work on files, or not with that many names")),
            };
            Ok(Value::Int(ed.file_job_promise(job) as i64))
        };
    "%file-job-progress" (1, Some(1)) "How far a copy or a move has come that %start-file-job started, by its promise: a list of the bytes copied, the bytes of the files found so far, the files that are whole, and whether the bytes found are all there is. #f once it is done, and for other work. See file-job-progress." =>
        |ed, args| {
            let promise = u64::try_from(int(args, 0)?).unwrap_or(0);
            Ok(match ed.file_job_progress(promise) {
                Some((bytes, total, files, whole)) => Value::List(vec![
                    Value::Int(bytes as i64),
                    Value::Int(total as i64),
                    Value::Int(files as i64),
                    whole.into(),
                ]),
                None => Value::Bool(false),
            })
        };
    "%cancel-file-job!" (1, Some(1)) "Stop a copy or a move that %start-file-job started, by its promise. Returns whether it was going on. See cancel-file-job!." =>
        |ed, args| {
            let promise = u64::try_from(int(args, 0)?).unwrap_or(0);
            Ok(ed.cancel_file_job(promise).into())
        };
    "write-file" (2, Some(2)) "Write a string to a file, replacing what the file held." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            file_system::write(&path, string(args, 1)?.as_bytes())
                .map(|()| Value::Void)
                .map_err(|error| CmdError::msg(format!("cannot write {}: {error}", path.display())))
        };
    "make-directory" (1, Some(1)) "Create a directory, and the directories above it that are missing." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            file_system::mkdir(&path)
                .map(|()| Value::Void)
                .map_err(|error| CmdError::msg(format!("cannot create {}: {error}", path.display())))
        };
    "%delete-file" (1, Some(1)) "Delete a file, as delete-file does, before this returns." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            file_system::delete(&path)
                .map(|()| Value::Void)
                .map_err(|error| CmdError::msg(format!("cannot delete {}: {error}", path.display())))
        };
    "replace-file" (2, Some(2)) "Give a file on this machine the name of another, which it then replaces in one step: what has the name is the old file or the new one, whole, whatever happens. For a file that was written under another name in the same directory first. A file that is replaced gives its permissions to the one that replaces it: what only its owner could read stays so. The directory is synced, so that the new file is the one after a power failure." =>
        |ed, args| {
            let from = expand_path(string(args, 0)?, ed.working_directory());
            let to = expand_path(string(args, 1)?, ed.working_directory());
            if file_system::is_remote(&from) || file_system::is_remote(&to) {
                return Err(CmdError::msg("a file on another host cannot replace one, or be replaced"));
            }
            if let Ok(replaced) = std::fs::metadata(&to) {
                std::fs::set_permissions(&from, replaced.permissions())
                    .map_err(|error| CmdError::msg(format!("Cannot replace {}: {error}", to.display())))?;
            }
            std::fs::rename(&from, &to)
                .map_err(|error| CmdError::msg(format!("Cannot replace {}: {error}", to.display())))?;
            if let Some(directory) = to.parent()
                && let Ok(directory) = std::fs::File::open(directory)
            {
                let _ = directory.sync_all();
            }
            Ok(Value::Void)
        };
    "%rename-file" (2, Some(2)) "Rename a file, as rename-file does, before this returns." =>
        |ed, args| {
            let from = expand_path(string(args, 0)?, ed.working_directory());
            let to = expand_path(string(args, 1)?, ed.working_directory());
            if file_system::symlink_metadata(&to).is_ok() {
                return Err(CmdError::msg(format!("{} exists already", to.display())));
            }
            file_system::rename(&from, &to)
                .map(|()| Value::Void)
                .map_err(|error| CmdError::msg(format!("cannot rename {}: {error}", from.display())))
        };

    // Spelling

    "spell-dictionaries" (0, Some(0)) "The names of the dictionaries there are, each a language such as \"en_US\": those with an .aff and a .dic file in the directories of the option spell-dictionary-path." =>
        |ed, _| Ok(Value::List(ed.spell_dictionaries().into_iter().map(Value::Str).collect()));
    "%spell-suggest" (2, Some(2)) "A promise of what a word may have been meant to be, in a list of languages: a list of words, the likeliest first." =>
        |ed, args| {
            let languages = strings(args, 1)?;
            Ok(Value::Int(ed.spell_suggest(string(args, 0)?, languages) as i64))
        };
    "%spell-misspellings" (2, Some(2)) "A promise of the misspelled words between two positions of the current buffer: a list of (start end) lists." =>
        |ed, args| {
            let (a, b) = (pos(ed, args, 0)?, pos(ed, args, 1)?);
            Ok(Value::Int(ed.spell_scan(a.min(b)..a.max(b)) as i64))
        };
    "spell-accept!" (1, Some(2)) "Take a word to be spelled right from now on, whatever the dictionaries say. With a second argument that is not #f, in the current buffer only. A word accepted in small letters is accepted with a capital too. Nothing is saved: spell-save-word does that." =>
        |ed, args| {
            let local = args.get(1).is_some_and(|value| !matches!(value, Value::Bool(false)));
            ed.spell_accept(string(args, 0)?, local);
            Ok(Value::Void)
        };
    "spell-forget!" (1, Some(1)) "No longer take a word to be spelled right because of spell-accept!, here or everywhere." =>
        |ed, args| {
            ed.spell_forget(string(args, 0)?);
            Ok(Value::Void)
        };
    "spell-accepted?" (1, Some(1)) "Whether a word was accepted with spell-accept!, everywhere or in the current buffer." =>
        |ed, args| Ok(Value::Bool(ed.spell_accepted(string(args, 0)?)));
    "spell-reload!" (0, Some(0)) "Forget what is known of words and read the dictionaries again when next needed, as after one was installed or spell-dictionary-path was changed." =>
        |ed, _| {
            ed.spell_reload();
            Ok(Value::Void)
        };
    "syntax-nodes-at" (0, Some(1)) "The named nodes of the syntax tree that hold a position (default point), from the innermost out and without the root: a list of lists of the kind of the node as a string, such as \"function_item\", its start and its end. Empty in a buffer without a grammar, or while its tree is being made anew after a change." =>
        |ed, args| {
            let pos = pos_or_point(ed, args, 0)?;
            let nodes = ed.buffer().syntax_nodes_at(pos);
            Ok(Value::List(
                nodes
                    .into_iter()
                    .map(|(kind, range)| {
                        Value::List(vec![kind.into(), range.start.into(), range.end.into()])
                    })
                    .collect(),
            ))
        };
    "syntax-at" (0, Some(1)) "The kind of syntax of the char at a position (default point), as the name of the face it is drawn in, such as \"comment\" or \"string\"; #f for text of no kind and in buffers without a grammar." =>
        |ed, args| {
            let at = pos_or_point(ed, args, 0)?;
            Ok(ed.syntax_at(at).map(Value::str).into())
        };

    // Windows

    "window-list" (0, Some(0)) "The windows of the frame, as numbers, the selected one first." =>
        |ed, _| Ok(Value::List(ed.window_list().into_iter().map(|id| Value::Int(window_number(id))).collect()));
    "buffer-windows" (0, Some(1)) "The windows that show a buffer (default the current one), in every frame, as numbers, those of the current frame first." =>
        |ed, args| {
            let buffer = buffer_arg(ed, args, 0)?;
            Ok(Value::List(ed.buffer_windows(buffer).into_iter().map(|id| Value::Int(window_number(id))).collect()))
        };
    "selected-window" (0, Some(0)) "The selected window, as a number." =>
        |ed, _| Ok(Value::Int(window_number(ed.selected_window())));
    "window-live?" (1, Some(1)) "Whether a window is still there, in any frame." =>
        |ed, args| Ok(ed.window_by_number(int(args, 0)?).is_ok_and(|window| ed.window_live(window)).into());
    "frame-selected-window" (1, Some(1)) "The selected window of the frame that a window is in, which need not be the current frame." =>
        |ed, args| {
            let window = ed.window_by_number(int(args, 0)?)?;
            Ok(Value::Int(window_number(ed.frame_selected_window(window)?)))
        };
    "select-window" (1, Some(1)) "Select a window. A window of another frame makes that frame the current one until the code is done, or until a window of the first frame is selected again, as with-selected-window does." =>
        |ed, args| {
            let window = ed.window_by_number(int(args, 0)?)?;
            ed.select_window(window)?;
            Ok(Value::Void)
        };
    "select-other-window" (0, Some(0)) "Select another window, to show something in, making one beside this if it is the only one." =>
        |ed, _| {
            ed.select_other_window()?;
            Ok(Value::Void)
        };
    "window-buffer" (0, Some(1)) "Name of the buffer that a window (default the selected one) shows." =>
        |ed, args| Ok(ed.window_state(window_arg(ed, args, 0)?).0.into());
    "window-point" (0, Some(1)) "Where point is in a window (default the selected one)." =>
        |ed, args| Ok(ed.window_state(window_arg(ed, args, 0)?).1.into());
    "window-width" (0, Some(1)) "Columns of a window (default the selected one) that show text: the line numbers are not counted." =>
        |ed, args| Ok(ed.window_width(window_arg(ed, args, 0)?).into());
    "window-height" (0, Some(1)) "Rows of a window (default the selected one) that show text: the mode line is not counted." =>
        |ed, args| Ok(ed.window_height(window_arg(ed, args, 0)?).into());
    "window-start" (0, Some(1)) "Position of the first char that a window (default the selected one) shows." =>
        |ed, args| Ok(ed.visible_range(window_arg(ed, args, 0)?).start.into());
    "window-end" (0, Some(1)) "Position after the last char that a window (default the selected one) shows." =>
        |ed, args| Ok(ed.visible_range(window_arg(ed, args, 0)?).end.into());
    "mouse-position" (0, Some(0)) "Where the pointer is: a list of the window it is in and the position in that window's buffer of the char it is at, or #f if it is in no window." =>
        |ed, _| Ok(mouse_place(ed.mouse_position()));
    "mouse-press-position" (0, Some(0)) "Where a button of the pointer was last pressed: a list of the window and the position in its buffer, or #f." =>
        |ed, _| Ok(mouse_place(ed.mouse_press_position()));
    "mouse-modifiers" (0, Some(0)) "The modifier keys that were held when the pointer last did something: a list of the symbols control, meta, shift and super." =>
        |ed, _| {
            let mods = ed.mouse_modifiers();
            let names = [
                (Mods::CTRL, "control"),
                (Mods::META, "meta"),
                (Mods::SHIFT, "shift"),
                (Mods::SUPER, "super"),
            ];
            Ok(Value::List(
                names
                    .into_iter()
                    .filter(|(flag, _)| mods.contains(*flag))
                    .map(|(_, name)| Value::sym(name))
                    .collect(),
            ))
        };
    "in-minibuffer?" (0, Some(0)) "Whether the minibuffer is selected." =>
        |ed, _| Ok(ed.in_minibuffer().into());
    "%set-buffer" (1, Some(1)) "Make the selected window show the named buffer for a moment, without what goes with switching to it." =>
        |ed, args| {
            // The way back from a buffer can be to the minibuffer, which
            // is not among the buffers that have names to find them by.
            let id = match ed.minibuffer_named(name(args, 0)?) {
                Some(id) => id,
                None => buffer_arg(ed, args, 0)?,
            };
            ed.set_current_buffer(id);
            Ok(Value::Void)
        };
    "show-labels!" (1, Some(2)) "Show key sequences over places on screen, as for jumping to them: a list of lists of a window, a position in its buffer or #f for the window itself, and the keys as a string. With a second argument that is not #f, the text under them is dimmed." =>
        |ed, args| {
            let Value::List(entries) = &args[0] else {
                return Err(wrong_type(0, "a list", &args[0]));
            };
            let mut labels = Vec::new();
            for entry in entries {
                let (window, pos, keys) = match entry {
                    Value::List(parts) => match parts.as_slice() {
                        [Value::Int(window), Value::Int(pos), Value::Str(keys)] => {
                            (*window, usize::try_from(*pos).ok(), keys)
                        }
                        [Value::Int(window), Value::Bool(false), Value::Str(keys)] => (*window, None, keys),
                        _ => return Err(wrong_type(0, "a list of (window position keys)", entry)),
                    },
                    other => return Err(wrong_type(0, "a list of (window position keys)", other)),
                };
                labels.push((ed.window_by_number(window)?, pos, keys.clone()));
            }
            ed.show_labels(labels, args.len() > 1 && boolean(args, 1));
            Ok(Value::Void)
        };
    "show-hint!" (1, Some(1)) "Show lines of text, a list of strings, under the echo area until the next key: what a menu of keys offers, for instance." =>
        |ed, args| {
            ed.show_hint(strings(args, 0)?);
            Ok(Value::Void)
        };
    "hide-labels!" (0, Some(0)) "Take away the labels that `show-labels!` put up." =>
        |ed, _| {
            ed.hide_labels();
            Ok(Value::Void)
        };

    // Waiting

    "%read-key" (1, Some(1)) "Start waiting for a key, with a prompt. Returns a promise for the key as a string such as \"a\" or \"C-x\"." =>
        |ed, args| Ok(Value::Int(ed.read_key_promise(string(args, 0)?) as i64));
    "%timer" (1, Some(1)) "A promise that resolves after a number of milliseconds." =>
        |ed, args| {
            let milliseconds = u64::try_from(int(args, 0)?)
                .map_err(|_| CmdError::msg("the time to wait cannot be negative"))?;
            Ok(Value::Int(ed.timer_promise(milliseconds) as i64))
        };
    "random-bytes" (1, Some(1)) "A list of that many numbers from 0 to 255, from the random numbers of the operating system, which are fit for passwords and keys: those of `random` are not." =>
        |_, args| {
            let count = usize::try_from(int(args, 0)?)
                .ok()
                .filter(|count| *count <= 1 << 16)
                .ok_or_else(|| CmdError::msg("the number of bytes must be from 0 to 65536"))?;
            let mut bytes = vec![0u8; count];
            std::fs::File::open("/dev/urandom")
                .and_then(|mut source| std::io::Read::read_exact(&mut source, &mut bytes))
                .map_err(|error| CmdError::msg(format!("Cannot read random numbers: {error}")))?;
            Ok(Value::List(bytes.into_iter().map(|byte| Value::Int(i64::from(byte))).collect()))
        };
    "%run-process" (3, Some(5)) "Start a program: its name, its arguments as a list of strings, the text for its standard input, and optionally environment variables to set, as a list of lists of a name and a value, and where to run: #f for the working directory, a directory, or the symbol local for this machine whatever host the working directory is on. Returns a promise for a list of the exit status, what it wrote to standard output and what it wrote to standard error." =>
        |ed, args| {
            let Value::List(given) = &args[1] else {
                return Err(wrong_type(1, "a list of strings", &args[1]));
            };
            let arguments = given
                .iter()
                .map(|arg| match arg {
                    Value::Str(text) => Ok(text.clone()),
                    other => Err(wrong_type(1, "a list of strings", other)),
                })
                .collect::<CmdResult<Vec<String>>>()?;
            let variables = match args.get(3) {
                None => Vec::new(),
                Some(Value::List(pairs)) => pairs
                    .iter()
                    .map(|pair| match pair {
                        Value::List(parts) if parts.len() == 2 => match (&parts[0], &parts[1]) {
                            (Value::Str(name), Value::Str(value)) => Ok((name.clone(), value.clone())),
                            _ => Err(wrong_type(3, "a list of lists of two strings", pair)),
                        },
                        other => Err(wrong_type(3, "a list of lists of two strings", other)),
                    })
                    .collect::<CmdResult<Vec<_>>>()?,
                Some(other) => return Err(wrong_type(3, "a list of lists of two strings", other)),
            };
            let place = place_arg(ed, args, 4)?;
            let id = ed.process_promise(
                string(args, 0)?,
                &arguments,
                string(args, 2)?.to_owned(),
                &variables,
                &place,
            );
            Ok(Value::Int(id as i64))
        };

    // Processes that go on running

    "%make-process" (8, Some(9)) "Start a program that goes on running: a name for it, the program, its arguments as a list of strings, the directory to run in, #f for the working directory or the symbol local for this machine whatever host the working directory is on, environment variables to set as a list of lists of a name and a value, a filter or #f, a sentinel or #f, #f for pipes or a list of columns and rows for a pseudo-terminal of that size, and optionally a filter for standard error or #f to merge it into the output. Returns the process's number. See `make-process`." =>
        |ed, args| {
            let pty = match &args[7] {
                Value::Bool(false) => None,
                Value::List(size) if size.len() == 2 => match (&size[0], &size[1]) {
                    (Value::Int(cols), Value::Int(rows)) => {
                        Some((u16::try_from(*cols).unwrap_or(80), u16::try_from(*rows).unwrap_or(24)))
                    }
                    _ => return Err(wrong_type(7, "#f or a list of columns and rows", &args[7])),
                },
                other => return Err(wrong_type(7, "#f or a list of columns and rows", other)),
            };
            let arguments = strings(args, 2)?;
            let place = place_arg(ed, args, 3)?;
            let environment = match &args[4] {
                Value::List(pairs) => pairs
                    .iter()
                    .map(|pair| match pair {
                        Value::List(parts) if parts.len() == 2 => match (&parts[0], &parts[1]) {
                            (Value::Str(name), Value::Str(value)) => Ok((name.clone(), value.clone())),
                            _ => Err(wrong_type(4, "an alist of strings", pair)),
                        },
                        other => Err(wrong_type(4, "an alist of strings", other)),
                    })
                    .collect::<CmdResult<Vec<_>>>()?,
                other => return Err(wrong_type(4, "an alist of strings", other)),
            };
            let id = ed.make_process(
                string(args, 0)?,
                string(args, 1)?,
                &arguments,
                &place,
                &environment,
                procedure_or_false(args, 5)?,
                if args.len() > 8 { procedure_or_false(args, 8)? } else { None },
                procedure_or_false(args, 6)?,
                pty,
            )?;
            Ok(Value::Int(id as i64))
        };
    "process-list" (0, Some(0)) "The processes started with `make-process` and not yet deleted, oldest first, as numbers." =>
        |ed, _| Ok(Value::List(ed.process_list().into_iter().map(|id| Value::Int(id as i64)).collect()));
    "process-name" (1, Some(1)) "The name a process was given." =>
        |ed, args| Ok(ed.process_name(process_id(args, 0)?)?.into());
    "process-program" (1, Some(1)) "The program a process runs." =>
        |ed, args| Ok(ed.process_program(process_id(args, 0)?)?.into());
    "process-id" (1, Some(1)) "The system's id of the program a process runs." =>
        |ed, args| Ok(Value::Int(i64::from(ed.process_pid(process_id(args, 0)?)?)));
    "process-live?" (1, Some(1)) "Whether the program of a process is still running." =>
        |ed, args| Ok(ed.process_live(process_id(args, 0)?)?.into());
    "process-exit-status" (1, Some(1)) "The exit status of a process whose program has ended, #f if a signal ended it, and 'running while it runs." =>
        |ed, args| Ok(match ed.process_exit_status(process_id(args, 0)?)? {
            None => Value::sym("running"),
            Some(status) => status.map(i64::from).into(),
        });
    "set-process-filter!" (2, Some(2)) "Give a process the procedure that gets what its program writes: it is called with the process and the text, on the editor's thread. #f throws the output away." =>
        |ed, args| {
            ed.set_process_filter(process_id(args, 0)?, procedure_or_false(args, 1)?)?;
            Ok(Value::Void)
        };
    "set-process-sentinel!" (2, Some(2)) "Give a process the procedure that is called when its program ends, with the process and the exit status, which is #f if a signal ended it. It is called after the filter has had all the output." =>
        |ed, args| {
            ed.set_process_sentinel(process_id(args, 0)?, procedure_or_false(args, 1)?)?;
            Ok(Value::Void)
        };
    "process-send-string" (2, Some(2)) "Send text to the input of a process's program. The text is handed to a thread, so a program slow to read does not hold the editor. An error if the program has ended or its input is closed." =>
        |ed, args| {
            ed.process_send(process_id(args, 0)?, string(args, 1)?)?;
            Ok(Value::Void)
        };
    "process-send-eof" (1, Some(1)) "Close the input of a process's program, which reads the end of its file." =>
        |ed, args| {
            ed.process_send_eof(process_id(args, 0)?)?;
            Ok(Value::Void)
        };
    "signal-process" (2, Some(2)) "Send a signal, by name, to a process's program and what it started: int, term, kill, hup or quit. The sentinel is called when the program ends. Nothing happens if it has ended already." =>
        |ed, args| {
            ed.signal_process(process_id(args, 0)?, name(args, 1)?)?;
            Ok(Value::Void)
        };
    "delete-process" (1, Some(1)) "End a process's program at once, without word to the sentinel, and forget the process." =>
        |ed, args| {
            ed.delete_process(process_id(args, 0)?)?;
            Ok(Value::Void)
        };
    "set-process-window-size!" (3, Some(3)) "Tell a program on a pseudo-terminal the size of its terminal: columns and rows." =>
        |ed, args| {
            let (cols, rows) = (int(args, 1)?, int(args, 2)?);
            ed.set_process_window_size(process_id(args, 0)?, cols.clamp(1, 65535) as u16, rows.clamp(1, 65535) as u16)?;
            Ok(Value::Void)
        };

    // Terminals

    // WebSocket servers

    "%make-websocket-server" (6, Some(6)) "Listen for WebSocket connections on a port of this machine: the port, or 0 for one that is free; the JSON text to answer a plain GET with, or #f; the starts of the origins to serve, as a list of strings; and three procedures or #f, called with a new connection and its origin, with a connection and each text message, and with a connection that has ended. Returns the server's number. See `make-websocket-server`." =>
        |ed, args| {
            let port = u16::try_from(int(args, 0)?)
                .map_err(|_| wrong_type(0, "a port, 0 to 65535", &args[0]))?;
            let reply = match &args[1] {
                Value::Bool(false) => None,
                Value::Str(reply) => Some(reply.clone()),
                other => return Err(wrong_type(1, "a string or #f", other)),
            };
            let id = ed.websocket_listen(
                port,
                reply,
                strings(args, 2)?,
                procedure_or_false(args, 3)?,
                procedure_or_false(args, 4)?,
                procedure_or_false(args, 5)?,
            )?;
            Ok(Value::Int(id as i64))
        };
    "websocket-server-list" (0, Some(0)) "The WebSocket servers that listen, oldest first, as numbers." =>
        |ed, _| Ok(Value::List(ed.websocket_server_list().into_iter().map(|id| Value::Int(id as i64)).collect()));
    "websocket-server-port" (1, Some(1)) "The port a WebSocket server listens on." =>
        |ed, args| Ok(Value::Int(i64::from(ed.websocket_server_port(process_id(args, 0)?)?)));
    "websocket-connections" (1, Some(1)) "The connections of a WebSocket server that are open, oldest first, as numbers." =>
        |ed, args| Ok(Value::List(ed.websocket_connections(process_id(args, 0)?).into_iter().map(|id| Value::Int(id as i64)).collect()));
    "set-websocket-server-reply!" (2, Some(2)) "Set the JSON text that a WebSocket server answers a plain GET with, or #f for none: for an answer that tells the port the server got." =>
        |ed, args| {
            let reply = match &args[1] {
                Value::Bool(false) => None,
                Value::Str(reply) => Some(reply.clone()),
                other => return Err(wrong_type(1, "a string or #f", other)),
            };
            ed.set_websocket_server_reply(process_id(args, 0)?, reply)?;
            Ok(Value::Void)
        };
    "delete-websocket-server" (1, Some(1)) "Stop a WebSocket server and close its connections, without word to its procedures." =>
        |ed, args| {
            ed.delete_websocket_server(process_id(args, 0)?)?;
            Ok(Value::Void)
        };
    "websocket-live?" (1, Some(1)) "Whether a WebSocket connection is open." =>
        |ed, args| Ok(ed.websocket_live(process_id(args, 0)?).into());
    "websocket-send" (2, Some(2)) "Send a text message on a WebSocket connection. The text is handed to a thread, so a client slow to read does not hold the editor. An error if the connection has ended." =>
        |ed, args| {
            ed.websocket_send(process_id(args, 0)?, string(args, 1)?)?;
            Ok(Value::Void)
        };
    "websocket-close" (1, Some(1)) "Close a WebSocket connection, after what was sent on it has gone out. The procedure of its server for the end is called when it has ended. Nothing happens if it has ended already." =>
        |ed, args| {
            ed.websocket_close(process_id(args, 0)?);
            Ok(Value::Void)
        };

    "%make-terminal" (5, Some(6)) "Make a buffer the screen of a process on a pseudo-terminal: the buffer's name, the process, columns, rows, the lines of scrollback to keep, and a procedure called with the buffer's name, an event and its argument when the program asks something of its terminal: 'title with the text or #f, 'bell, 'clipboard with the text, 'exit with the status. The buffer's text is taken over." =>
        |ed, args| {
            let buffer = buffer_arg(ed, args, 0)?;
            let (cols, rows) = (int(args, 2)?.max(1) as usize, int(args, 3)?.max(1) as usize);
            let scrollback = int(args, 4)?.max(0) as usize;
            let handler = if args.len() > 5 { procedure_or_false(args, 5)? } else { None };
            ed.make_terminal(buffer, process_id(args, 1)?, cols, rows, scrollback, handler)?;
            Ok(Value::Void)
        };
    "terminal-buffer?" (0, Some(1)) "Whether a buffer (default the current one) is the screen of a running program." =>
        |ed, args| Ok(ed.is_terminal(buffer_arg(ed, args, 0)?).into());
    "terminal-process" (0, Some(1)) "The process whose screen a buffer (default the current one) is, or #f." =>
        |ed, args| Ok(ed.terminal_process(buffer_arg(ed, args, 0)?).map(|id| id as i64).into());
    "terminal-send-key" (1, Some(2)) "Send a key, as a string such as \"C-c\" or \"<up>\", to the program of a terminal buffer (default the current one), encoded as a terminal would send it. #f if the key is one that sends nothing." =>
        |ed, args| {
            let key: amacs_proto::Key = string(args, 0)?.parse().map_err(|error| CmdError::msg(format!("{error}")))?;
            let buffer = buffer_arg(ed, args, 1)?;
            Ok(ed.terminal_send_key(buffer, &key)?.into())
        };
    "terminal-paste" (1, Some(2)) "Send text to the program of a terminal buffer (default the current one) as a paste: bracketed if the program asked for that." =>
        |ed, args| {
            let buffer = buffer_arg(ed, args, 1)?;
            ed.terminal_paste(buffer, string(args, 0)?)?;
            Ok(Value::Void)
        };
    "terminal-resize" (2, Some(3)) "Give the terminal of a buffer (default the current one), and its program, a size in columns and rows, each from 1 to 65535: a number outside that is taken as the nearest one in it." =>
        |ed, args| {
            let (cols, rows) = (int(args, 0)?.max(1) as usize, int(args, 1)?.max(1) as usize);
            let buffer = buffer_arg(ed, args, 2)?;
            ed.terminal_resize(buffer, cols, rows)?;
            Ok(Value::Void)
        };
    "terminal-size" (0, Some(1)) "The columns and rows of the terminal of a buffer (default the current one), as a list, or #f." =>
        |ed, args| Ok(ed.terminal_size(buffer_arg(ed, args, 0)?).map(|(cols, rows)| Value::List(vec![cols.into(), rows.into()])).into());
    "terminal-follows?" (0, Some(1)) "Whether point follows the program's cursor in a terminal buffer (default the current one). Any key sent to the program makes it follow again." =>
        |ed, args| Ok(ed.terminal_follows(buffer_arg(ed, args, 0)?).into());
    "set-terminal-follow!" (1, Some(2)) "Make point follow the program's cursor in a terminal buffer (default the current one), or stop it." =>
        |ed, args| {
            let buffer = buffer_arg(ed, args, 1)?;
            ed.set_terminal_follow(buffer, boolean(args, 0))?;
            Ok(Value::Void)
        };
    "terminal-cursor" (0, Some(1)) "Where the program's cursor is in a terminal buffer (default the current one), as a position, or #f while it is hidden." =>
        |ed, args| Ok(ed.terminal_cursor(buffer_arg(ed, args, 0)?).into());
    "terminal-alt-screen?" (0, Some(1)) "Whether the program of a terminal buffer (default the current one) has switched to the alternate screen, as full screen programs do." =>
        |ed, args| Ok(ed.terminal_alt_screen(buffer_arg(ed, args, 0)?).into());

    // The editor itself

    "regexp-search" (2, Some(3)) "Where a regular expression first matches in a string, at or after a position (default 0): a list of (start end) lists, the whole match and then each group, with #f for a group that took no part; or #f if there is no match. The syntax is that of the regex crate of Rust, with ^ and $ at the starts and ends of lines." =>
        |_, args| {
            let regex = amacs_core::regexp::compile(string(args, 0)?)?;
            let from = if args.len() > 2 {
                usize::try_from(int(args, 2)?).unwrap_or(0)
            } else {
                0
            };
            let Some(found) = amacs_core::regexp::search(&regex, string(args, 1)?, from) else {
                return Ok(Value::Bool(false));
            };
            Ok(Value::List(
                (0..found.groups())
                    .map(|group| match found.range(group) {
                        Some(range) => Value::List(vec![
                            Value::Int(range.start as i64),
                            Value::Int(range.end as i64),
                        ]),
                        None => Value::Bool(false),
                    })
                    .collect(),
            ))
        };
    "feed-parse-file" (1, Some(2)) "A feed of news read from a file: RSS, Atom or JSON Feed, in any character encoding that the feed says. The optional argument is the address it was fetched from, against which relative links are made whole. Returns a list of (key value) lists: title, link and entries, which is a list of entries, each with id, title, link, author, date (seconds since 1970) and content (HTML). A value that the feed does not give is #f. A file that is not a feed is an error." =>
        |ed, args| {
            let path = expand_path(string(args, 0)?, ed.working_directory());
            let bytes = file_system::read(&path)
                .map_err(|error| CmdError::msg(format!("cannot read {}: {error}", path.display())))?;
            let url = if args.len() > 1 { Some(string(args, 1)?) } else { None };
            let feed = amacs_core::feed::parse_feed(&bytes, url)
                .map_err(|error| CmdError::msg(format!("not a feed: {error}")))?;
            let field = |key: &str, value: Value| Value::List(vec![Value::sym(key), value]);
            let text = |value: Option<String>| value.map_or(Value::Bool(false), Value::Str);
            let entries = feed
                .entries
                .into_iter()
                .map(|entry| {
                    Value::List(vec![
                        field("id", Value::Str(entry.id)),
                        field("title", Value::Str(entry.title)),
                        field("link", text(entry.link)),
                        field("author", text(entry.author)),
                        field("date", entry.date.map_or(Value::Bool(false), Value::Int)),
                        field("content", text(entry.content)),
                    ])
                })
                .collect();
            Ok(Value::List(vec![
                field("title", text(feed.title)),
                field("link", text(feed.link)),
                field("entries", Value::List(entries)),
            ]))
        };
    "html-render" (2, Some(3)) "HTML laid out as text that fits in a width of columns, as a list of three: the text; the spans of faces over it, as (start end face) lists; and the links, as (start end target) lists. Positions count chars from 0. The faces are feeds-bold, feeds-italic, feeds-strikeout, feeds-code, feeds-heading and feeds-link. A picture is the text [image: its alt text], with a link to it. The optional argument is an address against which relative links are made whole." =>
        |_, args| {
            let width = usize::try_from(int(args, 1)?).unwrap_or(80);
            let base = if args.len() > 2 { Some(string(args, 2)?) } else { None };
            let out = amacs_core::html::render_html(string(args, 0)?, width, base);
            Ok(Value::List(vec![
                Value::Str(out.text),
                Value::List(
                    out.spans
                        .into_iter()
                        .map(|(start, end, face)| {
                            Value::List(vec![start.into(), end.into(), Value::sym(face)])
                        })
                        .collect(),
                ),
                Value::List(
                    out.links
                        .into_iter()
                        .map(|(start, end, target)| {
                            Value::List(vec![start.into(), end.into(), Value::Str(target)])
                        })
                        .collect(),
                ),
            ]))
        };
    "regexp-replace" (3, Some(3)) "A string with every match of a regular expression replaced: the expression, the string, the replacement, in which \\& is what matched, \\1 to \\9 what a group matched and \\\\ a backslash. Returns a list of the new string and how many matches there were." =>
        |_, args| {
            let regex = amacs_core::regexp::compile(string(args, 0)?)?;
            let (text, count) =
                amacs_core::regexp::replace_all(&regex, string(args, 1)?, string(args, 2)?);
            Ok(Value::List(vec![Value::Str(text), Value::Int(count as i64)]))
        };
    "last-kbd-macro" (0, Some(0)) "The keys of the keyboard macro last defined, as a string such as \"C-a M-d RET\", or #f if none is." =>
        |ed, _| {
            let keys: Vec<String> = ed.last_macro().iter().map(ToString::to_string).collect();
            Ok(if keys.is_empty() { Value::Bool(false) } else { Value::Str(keys.join(" ")) })
        };
    "execute-kbd-macro" (1, Some(2)) "Type the keys of a string such as \"C-a M-d RET\" as a keyboard macro, once the running code has returned: each key when the commands of the one before are done. The optional argument is how many times; 0 is until a command fails." =>
        |ed, args| {
            let times = if args.len() > 1 {
                usize::try_from(int(args, 1)?).unwrap_or(1)
            } else {
                1
            };
            ed.macro_run(keys(args, 0)?, times)?;
            Ok(Value::Void)
        };
    "defining-kbd-macro?" (0, Some(0)) "Whether a keyboard macro is being defined." =>
        |ed, _| Ok(Value::Bool(ed.defining_macro()));
    "press-keys" (1, Some(1)) "Feed a key sequence to the editor as if typed. Built-in commands run at once; commands defined in Scheme run after the caller returns." =>
        |ed, args| {
            for key in keys(args, 0)? {
                ed.handle_key(key);
            }
            Ok(Value::Void)
        };
    "system-name" (0, Some(0)) "Host name of the machine the editor runs on." =>
        |_, _| {
            let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
            Ok(name.trim().into())
        };
    "getenv" (1, Some(1)) "Value of an environment variable, or #f if it is not set." =>
        |_, args| Ok(std::env::var(string(args, 0)?).ok().into());
    "exit-editor" (0, Some(0)) "Exit without asking about unsaved buffers." =>
        |ed, _| {
            ed.request_exit();
            Ok(Value::Void)
        };
};

/// A window and a position in its buffer as Scheme sees them.
fn mouse_place(place: Option<(WindowId, usize)>) -> Value {
    match place {
        Some((window, pos)) => Value::List(vec![Value::Int(window_number(window)), pos.into()]),
        None => Value::Bool(false),
    }
}
