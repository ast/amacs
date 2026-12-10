//! Ports: where `read` and its like take from and `write` and its like put
//! to. A port reads a string or bytes, or collects what is written as a
//! string or bytes; the console port writes to the output that the
//! program embedding the interpreter takes, as `display` always has.
//! Files are read whole when their port is opened.

use std::rc::Rc;

use super::bytes::{byte, bytes, bytevector};
use super::{character, index, range, text, wrong};
use crate::error::{Error, ErrorKind};
use crate::reader::read_next;
use crate::state::{Core, NO_FILE};
use crate::value::{Object, Port, PortKind, Value};

fn port<'a>(core: &'a Core, who: &str, value: Value) -> Result<&'a Port, Error> {
    match core.object(value) {
        Some(Object::Port(port)) => Ok(port),
        _ => Err(wrong(core, who, "a port", value)),
    }
}

fn port_mut<'a>(core: &'a mut Core, who: &str, value: Value) -> Result<&'a mut Port, Error> {
    port(core, who, value)?;
    match value.handle().map(|handle| core.heap.get_mut(handle)) {
        Some(Object::Port(port)) => Ok(port),
        _ => unreachable!("checked to be a port"),
    }
}

fn new_port(core: &mut Core, kind: PortKind) -> Value {
    core.alloc(Object::Port(Box::new(Port {
        kind,
        open: true,
        fold_case: false,
        shared: false,
    })))
}

/// The port that an optional argument names, or else the value of the
/// parameter of a name, such as `current-output-port`. `None` if nothing
/// has that name yet, as while the procedures that are written in Scheme
/// are being defined; a name that was given another meaning is an error.
fn port_arg(
    core: &mut Core,
    args: &[Value],
    at: usize,
    current: &str,
) -> Result<Option<Value>, Error> {
    if let Some(port) = args.get(at) {
        return Ok(Some(*port));
    }
    let name = core.symbols.intern(current);
    let Some(parameter) = core.lookup(name) else {
        return Ok(None);
    };
    match core.object(parameter) {
        Some(Object::Parameter { value, .. }) => Ok(Some(*value)),
        _ => Err(Error::new(format!(
            "{current} is not the parameter that holds a port any more: it was defined anew. To write somewhere else for a time, use parameterize"
        ))),
    }
}

/// The port to write to: an argument, or the current output port.
fn output_arg(core: &mut Core, args: &[Value], at: usize) -> Result<Option<Value>, Error> {
    port_arg(core, args, at, "current-output-port")
}

/// The port to read from: an argument, or the current input port.
fn input_arg(core: &mut Core, args: &[Value], at: usize) -> Result<Value, Error> {
    port_arg(core, args, at, "current-input-port")?
        .ok_or_else(|| Error::new("there is no port to read from"))
}

/// Writes text to an output port, or with no port to the console, which
/// is where output goes before there are ports.
fn put(core: &mut Core, who: &str, target: Option<Value>, text: &str) -> Result<(), Error> {
    let Some(target) = target else {
        core.output.push_str(text);
        return Ok(());
    };
    let port = port_mut(core, who, target)?;
    if !port.open {
        return Err(Error::new(format!("{who}: the port is closed")));
    }
    match &mut port.kind {
        PortKind::TextOut(out) => out.push_str(text),
        PortKind::Console => core.output.push_str(text),
        _ => return Err(wrong(core, who, "a textual output port", target)),
    }
    Ok(())
}

fn put_bytes(core: &mut Core, who: &str, target: Option<Value>, data: &[u8]) -> Result<(), Error> {
    let target =
        target.ok_or_else(|| Error::new(format!("{who}: there is no port to write bytes to")))?;
    let port = port_mut(core, who, target)?;
    if !port.open {
        return Err(Error::new(format!("{who}: the port is closed")));
    }
    match &mut port.kind {
        PortKind::BytesOut(out) => out.extend_from_slice(data),
        _ => return Err(wrong(core, who, "a binary output port", target)),
    }
    Ok(())
}

/// The text that a textual input port has left, and where it is in it.
fn text_in(core: &Core, who: &str, source: Value) -> Result<(Rc<str>, usize), Error> {
    let port = port(core, who, source)?;
    if !port.open {
        return Err(Error::new(format!("{who}: the port is closed")));
    }
    match &port.kind {
        PortKind::TextIn { text, pos } => Ok((text.clone(), *pos)),
        _ => Err(wrong(core, who, "a textual input port", source)),
    }
}

fn bytes_in(core: &Core, who: &str, source: Value) -> Result<(Rc<[u8]>, usize), Error> {
    let port = port(core, who, source)?;
    if !port.open {
        return Err(Error::new(format!("{who}: the port is closed")));
    }
    match &port.kind {
        PortKind::BytesIn { bytes, pos } => Ok((bytes.clone(), *pos)),
        _ => Err(wrong(core, who, "a binary input port", source)),
    }
}

/// Moves an input port on to a new place.
fn advance(core: &mut Core, source: Value, to: usize) {
    if let Ok(port) = port_mut(core, "", source) {
        match &mut port.kind {
            PortKind::TextIn { pos, .. } | PortKind::BytesIn { pos, .. } => *pos = to,
            _ => {}
        }
    }
}

/// The bytes of a file, which is read whole. Only of a file that is one:
/// a device or a pipe has no end to read to, or none that comes.
fn read_file(core: &Core, who: &str, value: Value) -> Result<Vec<u8>, Error> {
    use std::io::Read;
    let path = text(core, who, value)?;
    let failed = |why: String| {
        Error::new(format!("{who}: cannot read {path}: {why}")).of_kind(ErrorKind::File)
    };
    // What is asked of the file is asked of the one that is open, which
    // is then the one that is read, whatever becomes of the name.
    let file = std::fs::File::open(path).map_err(|error| failed(error.to_string()))?;
    let metadata = file.metadata().map_err(|error| failed(error.to_string()))?;
    if !metadata.is_file() {
        return Err(failed("it is not a file".to_owned()));
    }
    // A port holds all of its file, and positions in a text are numbers
    // of 32 bits.
    if metadata.len() > FILE_MAX {
        return Err(failed(format!(
            "it has {} bytes, and a port holds {FILE_MAX} at most",
            metadata.len()
        )));
    }
    let mut bytes = Vec::new();
    file.take(FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| failed(error.to_string()))?;
    if bytes.len() as u64 > FILE_MAX {
        return Err(failed(format!("it has more than {FILE_MAX} bytes")));
    }
    Ok(bytes)
}

/// How many bytes of a file a port holds at most.
const FILE_MAX: u64 = 1 << 30;

/// A procedure that asks something of a port: its name, documentation and
/// test.
type Question = (&'static str, &'static str, fn(&Port) -> bool);

pub(crate) fn install(core: &mut Core) {
    // Making and closing ports.
    core.define_native(
        "open-input-string",
        1,
        Some(1),
        "(open-input-string string) A port that reads the chars of the string.",
        |core, args| {
            let text: Rc<str> = text(core, "open-input-string", args[0])?.into();
            Ok(new_port(core, PortKind::TextIn { text, pos: 0 }))
        },
    );
    core.define_native(
        "open-output-string",
        0,
        Some(0),
        "(open-output-string) A port that keeps what is written to it, for get-output-string.",
        |core, _| Ok(new_port(core, PortKind::TextOut(String::new()))),
    );
    core.define_native(
        "get-output-string",
        1,
        Some(1),
        "(get-output-string port) What was written to a port from open-output-string.",
        |core, args| match &port(core, "get-output-string", args[0])?.kind {
            PortKind::TextOut(out) => {
                let out = out.clone();
                Ok(core.string(out))
            }
            _ => Err(wrong(
                core,
                "get-output-string",
                "a port from open-output-string",
                args[0],
            )),
        },
    );
    core.define_native(
        "open-input-bytevector",
        1,
        Some(1),
        "(open-input-bytevector bytevector) A port that reads the bytes.",
        |core, args| {
            let data: Rc<[u8]> = bytes(core, "open-input-bytevector", args[0])?.into();
            Ok(new_port(
                core,
                PortKind::BytesIn {
                    bytes: data,
                    pos: 0,
                },
            ))
        },
    );
    core.define_native(
        "open-output-bytevector",
        0,
        Some(0),
        "(open-output-bytevector) A port that keeps the bytes written to it, for get-output-bytevector.",
        |core, _| Ok(new_port(core, PortKind::BytesOut(Vec::new()))),
    );
    core.define_native(
        "get-output-bytevector",
        1,
        Some(1),
        "(get-output-bytevector port) The bytes written to a port from open-output-bytevector.",
        |core, args| match &port(core, "get-output-bytevector", args[0])?.kind {
            PortKind::BytesOut(out) => {
                let out = out.clone();
                Ok(bytevector(core, out))
            }
            _ => Err(wrong(
                core,
                "get-output-bytevector",
                "a port from open-output-bytevector",
                args[0],
            )),
        },
    );
    core.define_native(
        "open-input-file",
        1,
        Some(1),
        "(open-input-file name) A port that reads the text of a file, which is read whole now.",
        |core, args| {
            let data = read_file(core, "open-input-file", args[0])?;
            // What is not text is not made to look like text: bytes are
            // read with open-binary-input-file.
            // The mark that some programs put at the start of a text
            // to say that it is UTF-8 is not of the text.
            let data = match data.strip_prefix(b"\xef\xbb\xbf") {
                Some(rest) => rest.to_vec(),
                None => data,
            };
            let text: Rc<str> = String::from_utf8(data)
                .map_err(|_| {
                    Error::new(format!(
                        "open-input-file: {} is not text in UTF-8",
                        core.display(args[0])
                    ))
                    .of_kind(ErrorKind::File)
                })?
                .into();
            Ok(new_port(core, PortKind::TextIn { text, pos: 0 }))
        },
    );
    core.define_native(
        "open-binary-input-file",
        1,
        Some(1),
        "(open-binary-input-file name) A port that reads the bytes of a file, which is read whole now.",
        |core, args| {
            let data: Rc<[u8]> = read_file(core, "open-binary-input-file", args[0])?.into();
            Ok(new_port(core, PortKind::BytesIn { bytes: data, pos: 0 }))
        },
    );
    core.define_native(
        "file-exists?",
        1,
        Some(1),
        "(file-exists? name) Whether there is a file of this name.",
        |core, args| {
            let path = text(core, "file-exists?", args[0])?;
            Ok(Value::Bool(std::path::Path::new(path).exists()))
        },
    );
    core.define_native(
        "delete-file",
        1,
        Some(1),
        "(delete-file name) Deletes a file.",
        |core, args| {
            let path = text(core, "delete-file", args[0])?;
            std::fs::remove_file(path).map_err(|error| {
                Error::new(format!("delete-file: cannot delete {path}: {error}"))
                    .of_kind(ErrorKind::File)
            })?;
            Ok(Value::Void)
        },
    );
    core.define_native(
        "%no-input-port",
        0,
        Some(0),
        "A port with nothing to read, which stays open when it is closed: what current-input-port holds at first.",
        |core, _| {
            let port = new_port(
                core,
                PortKind::TextIn {
                    text: Rc::from(""),
                    pos: 0,
                },
            );
            port_mut(core, "%no-input-port", port)?.shared = true;
            Ok(port)
        },
    );
    core.define_native(
        "%console-port",
        0,
        Some(0),
        "A port that writes to the output the host takes, as display does.",
        |core, _| Ok(new_port(core, PortKind::Console)),
    );
    // Which ports each of them closes: `None` is any.
    for (name, input, doc) in [
        (
            "close-port",
            None,
            "(close-port port) Closes a port: it can be used no more.",
        ),
        (
            "close-input-port",
            Some(true),
            "(close-input-port port) Closes an input port.",
        ),
        (
            "close-output-port",
            Some(false),
            "(close-output-port port) Closes an output port.",
        ),
    ] {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            let port = port_mut(core, name, args[0])?;
            let is_input = matches!(
                port.kind,
                PortKind::TextIn { .. } | PortKind::BytesIn { .. }
            );
            if input.is_some_and(|input| input != is_input) {
                let wanted = if is_input {
                    "an output port"
                } else {
                    "an input port"
                };
                return Err(wrong(core, name, wanted, args[0]));
            }
            // Everybody reads from it when given no other: closed, it
            // would be closed for all.
            if port.shared {
                return Ok(Value::Void);
            }
            match &mut port.kind {
                // The console is everybody's too: it is the output of the
                // session, which a closed port would end for all.
                PortKind::Console => return Ok(Value::Void),
                // What was left to read is of no use to anyone.
                PortKind::TextIn { text, pos } => {
                    *text = Rc::from("");
                    *pos = 0;
                }
                PortKind::BytesIn { bytes, pos } => {
                    *bytes = Rc::from([]);
                    *pos = 0;
                }
                PortKind::TextOut(_) | PortKind::BytesOut(_) => {}
            }
            port.open = false;
            Ok(Value::Void)
        });
    }

    // What a port is.
    core.define_native(
        "port?",
        1,
        Some(1),
        "(port? x) Whether x is a port.",
        |core, args| {
            Ok(Value::Bool(matches!(
                core.object(args[0]),
                Some(Object::Port(_))
            )))
        },
    );
    let questions: [Question; 6] = [
        (
            "input-port?",
            "(input-port? x) Whether x is a port to read from.",
            |port| port.is_input(),
        ),
        (
            "output-port?",
            "(output-port? x) Whether x is a port to write to.",
            |port| !port.is_input(),
        ),
        (
            "textual-port?",
            "(textual-port? x) Whether x is a port of chars.",
            |port| !port.is_binary(),
        ),
        (
            "binary-port?",
            "(binary-port? x) Whether x is a port of bytes.",
            Port::is_binary,
        ),
        (
            "input-port-open?",
            "(input-port-open? port) Whether a port can still be read from.",
            |port| port.is_input() && port.open,
        ),
        (
            "output-port-open?",
            "(output-port-open? port) Whether a port can still be written to.",
            |port| !port.is_input() && port.open,
        ),
    ];
    for (name, doc, test) in questions {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            Ok(Value::Bool(match core.object(args[0]) {
                Some(Object::Port(port)) => test(port),
                _ => false,
            }))
        });
    }

    // Writing.
    core.define_native(
        "display",
        1,
        Some(2),
        "(display x [port]) Writes x for people to read: strings without quotes.",
        |core, args| {
            let shown = core.written("display", args[0], false)?;
            let target = output_arg(core, args, 1)?;
            put(core, "display", target, &shown)?;
            Ok(Value::Void)
        },
    );
    for (name, doc) in [
        (
            "write",
            "(write x [port]) Writes x so that it can be read back: strings with quotes. All of it, however long; data that holds itself is an error.",
        ),
        (
            "write-shared",
            "(write-shared x [port]) Writes x as write does. Data that holds itself is not written with labels, which this Scheme does not have.",
        ),
        (
            "write-simple",
            "(write-simple x [port]) Writes x as write does.",
        ),
    ] {
        core.define_native(name, 1, Some(2), doc, move |core, args| {
            let shown = core.written(name, args[0], true)?;
            let target = output_arg(core, args, 1)?;
            put(core, name, target, &shown)?;
            Ok(Value::Void)
        });
    }
    core.define_native(
        "newline",
        0,
        Some(1),
        "(newline [port]) Ends the line of output.",
        |core, args| {
            let target = output_arg(core, args, 0)?;
            put(core, "newline", target, "\n")?;
            Ok(Value::Void)
        },
    );
    core.define_native(
        "write-string",
        1,
        Some(4),
        "(write-string string [port [start [end]]]) Writes the chars of the string from start to end.",
        |core, args| {
            let string = text(core, "write-string", args[0])?;
            let count = string.chars().count();
            let (start, end) = range(core, "write-string", args.get(2..).unwrap_or(&[]), count)?;
            let part: String = string.chars().skip(start).take(end - start).collect();
            let target = output_arg(core, args, 1)?;
            put(core, "write-string", target, &part)?;
            Ok(Value::Void)
        },
    );
    core.define_native(
        "write-char",
        1,
        Some(2),
        "(write-char char [port]) Writes the char.",
        |core, args| {
            let c = character(core, "write-char", args[0])?;
            let target = output_arg(core, args, 1)?;
            put(core, "write-char", target, c.encode_utf8(&mut [0; 4]))?;
            Ok(Value::Void)
        },
    );
    core.define_native(
        "write-u8",
        1,
        Some(2),
        "(write-u8 byte [port]) Writes the byte to a binary port.",
        |core, args| {
            let value = byte(core, "write-u8", args[0])?;
            let target = output_arg(core, args, 1)?;
            put_bytes(core, "write-u8", target, &[value])?;
            Ok(Value::Void)
        },
    );
    core.define_native(
        "write-bytevector",
        1,
        Some(4),
        "(write-bytevector bytevector [port [start [end]]]) Writes the bytes from start to end to a binary port.",
        |core, args| {
            let source = bytes(core, "write-bytevector", args[0])?;
            let (start, end) =
                range(core, "write-bytevector", args.get(2..).unwrap_or(&[]), source.len())?;
            let part = source[start..end].to_vec();
            let target = output_arg(core, args, 1)?;
            put_bytes(core, "write-bytevector", target, &part)?;
            Ok(Value::Void)
        },
    );
    core.define_native(
        "flush-output-port",
        0,
        Some(1),
        "(flush-output-port [port]) Nothing to do: what is written is there at once.",
        |core, args| match args.first() {
            Some(port) if !matches!(core.object(*port), Some(Object::Port(port)) if !port.is_input()) => {
                Err(wrong(core, "flush-output-port", "an output port", *port))
            }
            _ => Ok(Value::Void),
        },
    );

    // Reading chars.
    core.define_native(
        "read-char",
        0,
        Some(1),
        "(read-char [port]) The next char, or the end-of-file object.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            let (text, pos) = text_in(core, "read-char", source)?;
            match text[pos..].chars().next() {
                Some(c) => {
                    advance(core, source, pos + c.len_utf8());
                    Ok(Value::Char(c))
                }
                None => Ok(Value::Eof),
            }
        },
    );
    core.define_native(
        "peek-char",
        0,
        Some(1),
        "(peek-char [port]) The next char, which is still to be read, or the end-of-file object.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            let (text, pos) = text_in(core, "peek-char", source)?;
            Ok(text[pos..].chars().next().map_or(Value::Eof, Value::Char))
        },
    );
    core.define_native(
        "char-ready?",
        0,
        Some(1),
        "(char-ready? [port]) Whether a char can be read without waiting, which it always can.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            text_in(core, "char-ready?", source)?;
            Ok(Value::Bool(true))
        },
    );
    core.define_native(
        "read-line",
        0,
        Some(1),
        "(read-line [port]) The chars up to the end of the line, which is read but left out, or the end-of-file object.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            let (text, pos) = text_in(core, "read-line", source)?;
            let rest = &text[pos..];
            if rest.is_empty() {
                return Ok(Value::Eof);
            }
            // A line ends in a newline, or in a return and a newline.
            let (line, used) = match rest.find('\n') {
                Some(end) => {
                    let line = &rest[..end];
                    (line.strip_suffix('\r').unwrap_or(line), end + 1)
                }
                None => (rest, rest.len()),
            };
            let line = line.to_owned();
            advance(core, source, pos + used);
            Ok(core.string(line))
        },
    );
    core.define_native(
        "read-string",
        1,
        Some(2),
        "(read-string k [port]) The next k chars, or fewer at the end, or the end-of-file object.",
        |core, args| {
            let count = index(core, "read-string", args[0])?;
            let source = input_arg(core, args, 1)?;
            let (text, pos) = text_in(core, "read-string", source)?;
            let rest = &text[pos..];
            if rest.is_empty() && count > 0 {
                return Ok(Value::Eof);
            }
            let used = rest
                .char_indices()
                .nth(count)
                .map_or(rest.len(), |(at, _)| at);
            let part = rest[..used].to_owned();
            advance(core, source, pos + used);
            Ok(core.string(part))
        },
    );
    core.define_native(
        "read",
        0,
        Some(1),
        "(read [port]) The next datum written in the text, as quote would give it, or the end-of-file object.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            let (text, pos) = text_in(core, "read", source)?;
            let mut fold_case = port(core, "read", source)?.fold_case;
            let next = read_next(&text, NO_FILE, pos, &mut core.symbols, &mut fold_case);
            port_mut(core, "read", source)?.fold_case = fold_case;
            match next {
                Ok(Some((syntax, after))) => {
                    advance(core, source, after);
                    Ok(core.datum_value(&syntax))
                }
                Ok(None) => {
                    advance(core, source, text.len());
                    Ok(Value::Eof)
                }
                // The error says where in the port's text it is. Nothing
                // more is read from the port: where the datum that could
                // not be read ends is not known, and what is read from
                // inside it would be pieces of it, given out as data.
                Err(error) => {
                    let start = error.span.map_or(pos, |span| span.start as usize);
                    let before = text.get(..start).unwrap_or(&text);
                    let line = before.matches('\n').count() + 1;
                    let column = before.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
                    advance(core, source, text.len());
                    Err(Error::new(format!(
                        "read: {}, at line {line}, column {column} of the port, the rest of which is not read",
                        error.message
                    ))
                    .of_kind(ErrorKind::Read))
                }
            }
        },
    );

    // Reading bytes.
    core.define_native(
        "read-u8",
        0,
        Some(1),
        "(read-u8 [port]) The next byte, or the end-of-file object.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            let (data, pos) = bytes_in(core, "read-u8", source)?;
            match data.get(pos) {
                Some(value) => {
                    advance(core, source, pos + 1);
                    Ok(Value::Int(i64::from(*value)))
                }
                None => Ok(Value::Eof),
            }
        },
    );
    core.define_native(
        "peek-u8",
        0,
        Some(1),
        "(peek-u8 [port]) The next byte, which is still to be read, or the end-of-file object.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            let (data, pos) = bytes_in(core, "peek-u8", source)?;
            Ok(data
                .get(pos)
                .map_or(Value::Eof, |value| Value::Int(i64::from(*value))))
        },
    );
    core.define_native(
        "u8-ready?",
        0,
        Some(1),
        "(u8-ready? [port]) Whether a byte can be read without waiting, which it always can.",
        |core, args| {
            let source = input_arg(core, args, 0)?;
            bytes_in(core, "u8-ready?", source)?;
            Ok(Value::Bool(true))
        },
    );
    core.define_native(
        "read-bytevector",
        1,
        Some(2),
        "(read-bytevector k [port]) The next k bytes, or fewer at the end, or the end-of-file object.",
        |core, args| {
            let count = index(core, "read-bytevector", args[0])?;
            let source = input_arg(core, args, 1)?;
            let (data, pos) = bytes_in(core, "read-bytevector", source)?;
            let rest = &data[pos.min(data.len())..];
            if rest.is_empty() && count > 0 {
                return Ok(Value::Eof);
            }
            let part = rest[..count.min(rest.len())].to_vec();
            advance(core, source, pos + part.len());
            Ok(bytevector(core, part))
        },
    );
    core.define_native(
        "read-bytevector!",
        1,
        Some(4),
        "(read-bytevector! bytevector [port [start [end]]]) Reads bytes into the bytevector from start to end; returns how many, or the end-of-file object.",
        |core, args| {
            let len = bytes(core, "read-bytevector!", args[0])?.len();
            let (start, end) = range(core, "read-bytevector!", args.get(2..).unwrap_or(&[]), len)?;
            let source = input_arg(core, args, 1)?;
            let (data, pos) = bytes_in(core, "read-bytevector!", source)?;
            let rest = &data[pos.min(data.len())..];
            if rest.is_empty() && end > start {
                return Ok(Value::Eof);
            }
            let count = (end - start).min(rest.len());
            let part = rest[..count].to_vec();
            advance(core, source, pos + count);
            if let Some(Object::Bytevector(target)) =
                args[0].handle().map(|handle| core.heap.get_mut(handle))
            {
                target[start..start + count].copy_from_slice(&part);
            }
            Ok(Value::from(count))
        },
    );

    // To and from strings, without a port.

    core.define_native(
        "->string",
        1,
        Some(1),
        "(->string x) x as display shows it.",
        |core, args| {
            let shown = core.written("->string", args[0], false)?;
            Ok(core.string(shown))
        },
    );
    core.define_native(
        "write->string",
        1,
        Some(1),
        "(write->string x) x as write shows it.",
        |core, args| {
            let shown = core.written("write->string", args[0], true)?;
            Ok(core.string(shown))
        },
    );

    core.define_native(
        "read-from-string",
        1,
        Some(1),
        "(read-from-string string) The first datum written in the string, or the end-of-input value if there is none. With eval, a way to run text as code.",
        |core, args| {
            let source = text(core, "read-from-string", args[0])?.to_owned();
            match crate::reader::read_next(&source, NO_FILE, 0, &mut core.symbols, &mut false) {
                Ok(Some((datum, _))) => Ok(core.datum_value(&datum)),
                Ok(None) => Ok(Value::Eof),
                // An error of reading, as `read` gives, with the place in
                // the string.
                Err(error) => {
                    let start = error.span.map_or(0, |span| span.start as usize);
                    let before = source.get(..start).unwrap_or(&source);
                    let line = before.matches('\n').count() + 1;
                    let column =
                        before.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
                    Err(Error::new(format!(
                        "read-from-string: {}, at line {line}, column {column} of the string",
                        error.message
                    ))
                    .of_kind(crate::error::ErrorKind::Read))
                }
            }
        },
    );
}
