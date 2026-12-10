//! Bytevectors: sequences of bytes, as files and programs hold data.

use super::{index, range, room, text, wrong};
use crate::error::Error;
use crate::state::Core;
use crate::value::{Object, Value};

pub(crate) fn bytes<'a>(core: &'a Core, who: &str, value: Value) -> Result<&'a [u8], Error> {
    match core.object(value) {
        Some(Object::Bytevector(bytes)) => Ok(bytes),
        _ => Err(wrong(core, who, "a bytevector", value)),
    }
}

fn bytes_mut<'a>(core: &'a mut Core, who: &str, value: Value) -> Result<&'a mut Vec<u8>, Error> {
    if !matches!(core.object(value), Some(Object::Bytevector(_))) {
        return Err(wrong(core, who, "a bytevector", value));
    }
    match value.handle().map(|handle| core.heap.get_mut(handle)) {
        Some(Object::Bytevector(bytes)) => Ok(bytes),
        _ => unreachable!("checked above"),
    }
}

pub(crate) fn byte(core: &Core, who: &str, value: Value) -> Result<u8, Error> {
    match value {
        Value::Int(n) => u8::try_from(n).map_err(|_| wrong(core, who, "a byte, 0 to 255", value)),
        _ => Err(wrong(core, who, "a byte, 0 to 255", value)),
    }
}

pub(crate) fn bytevector(core: &mut Core, bytes: Vec<u8>) -> Value {
    core.alloc(Object::Bytevector(bytes))
}

pub(crate) fn install(core: &mut Core) {
    core.define_native(
        "bytevector?",
        1,
        Some(1),
        "(bytevector? x) Whether x is a bytevector.",
        |core, args| {
            Ok(Value::Bool(matches!(
                core.object(args[0]),
                Some(Object::Bytevector(_))
            )))
        },
    );
    core.define_native(
        "bytevector",
        0,
        None,
        "(bytevector byte ...) A bytevector of the bytes given.",
        |core, args| {
            let bytes = args
                .iter()
                .map(|arg| byte(core, "bytevector", *arg))
                .collect::<Result<Vec<u8>, _>>()?;
            Ok(bytevector(core, bytes))
        },
    );
    core.define_native(
        "make-bytevector",
        1,
        Some(2),
        "(make-bytevector k [byte]) A bytevector of k bytes, each the byte given or 0.",
        |core, args| {
            let len = room(core, "make-bytevector", args[0], 1)?;
            let fill = args
                .get(1)
                .map_or(Ok(0), |arg| byte(core, "make-bytevector", *arg))?;
            Ok(bytevector(core, vec![fill; len]))
        },
    );
    core.define_native(
        "bytevector-length",
        1,
        Some(1),
        "(bytevector-length bytevector) How many bytes it holds.",
        |core, args| {
            Ok(Value::from(
                bytes(core, "bytevector-length", args[0])?.len(),
            ))
        },
    );
    core.define_native(
        "bytevector-u8-ref",
        2,
        Some(2),
        "(bytevector-u8-ref bytevector k) The byte at index k.",
        |core, args| {
            let at = index(core, "bytevector-u8-ref", args[1])?;
            let bytes = bytes(core, "bytevector-u8-ref", args[0])?;
            bytes
                .get(at)
                .map(|byte| Value::Int(i64::from(*byte)))
                .ok_or_else(|| {
                    Error::new(format!(
                        "bytevector-u8-ref: index {at} is past the {} bytes there are",
                        bytes.len()
                    ))
                })
        },
    );
    core.define_native(
        "bytevector-u8-set!",
        3,
        Some(3),
        "(bytevector-u8-set! bytevector k byte) Sets the byte at index k.",
        |core, args| {
            let at = index(core, "bytevector-u8-set!", args[1])?;
            let value = byte(core, "bytevector-u8-set!", args[2])?;
            let bytes = bytes_mut(core, "bytevector-u8-set!", args[0])?;
            let len = bytes.len();
            let slot = bytes.get_mut(at).ok_or_else(|| {
                Error::new(format!(
                    "bytevector-u8-set!: index {at} is past the {len} bytes there are"
                ))
            })?;
            *slot = value;
            Ok(Value::Void)
        },
    );
    core.define_native(
        "bytevector-copy",
        1,
        Some(3),
        "(bytevector-copy bytevector [start [end]]) A new bytevector of the bytes from start to end.",
        |core, args| {
            let source = bytes(core, "bytevector-copy", args[0])?;
            let (start, end) = range(core, "bytevector-copy", &args[1..], source.len())?;
            let copy = source[start..end].to_vec();
            Ok(bytevector(core, copy))
        },
    );
    core.define_native(
        "bytevector-copy!",
        3,
        Some(5),
        "(bytevector-copy! to at from [start [end]]) Copies the bytes of from, between start and end, into to from index at on.",
        |core, args| {
            let at = index(core, "bytevector-copy!", args[1])?;
            let source = bytes(core, "bytevector-copy!", args[2])?;
            let (start, end) = range(core, "bytevector-copy!", &args[3..], source.len())?;
            let part = source[start..end].to_vec();
            let target = bytes_mut(core, "bytevector-copy!", args[0])?;
            if at + part.len() > target.len() {
                return Err(Error::new(format!(
                    "bytevector-copy!: {} bytes do not fit from index {at} in {}",
                    part.len(),
                    target.len()
                )));
            }
            target[at..at + part.len()].copy_from_slice(&part);
            Ok(Value::Void)
        },
    );
    core.define_native(
        "bytevector-append",
        0,
        None,
        "(bytevector-append bytevector ...) A new bytevector of the bytes of each in turn.",
        |core, args| {
            let mut out = Vec::new();
            for arg in args {
                out.extend_from_slice(bytes(core, "bytevector-append", *arg)?);
            }
            Ok(bytevector(core, out))
        },
    );
    core.define_native(
        "utf8->string",
        1,
        Some(3),
        "(utf8->string bytevector [start [end]]) The text that the bytes from start to end are in UTF-8.",
        |core, args| {
            let source = bytes(core, "utf8->string", args[0])?;
            let (start, end) = range(core, "utf8->string", &args[1..], source.len())?;
            let text = std::str::from_utf8(&source[start..end])
                .map_err(|_| Error::new("utf8->string: the bytes are not UTF-8"))?
                .to_owned();
            Ok(core.string(text))
        },
    );
    core.define_native(
        "string->utf8",
        1,
        Some(3),
        "(string->utf8 string [start [end]]) The bytes of the chars from start to end, in UTF-8.",
        |core, args| {
            let string = text(core, "string->utf8", args[0])?;
            let count = string.chars().count();
            let (start, end) = range(core, "string->utf8", &args[1..], count)?;
            let part: String = string.chars().skip(start).take(end - start).collect();
            Ok(bytevector(core, part.into_bytes()))
        },
    );
}
