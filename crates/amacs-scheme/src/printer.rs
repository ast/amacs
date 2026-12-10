//! Values as text.

use std::collections::HashSet;
use std::fmt::Write;

use crate::deep;
use crate::error::Error;
use crate::state::Core;
use crate::value::{Handle, Object, Value};

/// How many items are written, for people to look at, before the rest is
/// left out. Data can be circular.
const LIMIT: usize = 100_000;

/// How long the text may get that a program is given of a value. Data
/// that shares its parts many times over is short and its text is not.
const WRITTEN_MAX: usize = 1 << 30;

/// A float the way Scheme writes it.
pub fn float_string(value: f64) -> String {
    if value.is_nan() {
        "+nan.0".to_owned()
    } else if value.is_infinite() {
        if value > 0.0 { "+inf.0" } else { "-inf.0" }.to_owned()
    } else {
        // Rust writes very large and small floats with an exponent, as
        // 5e-324; Scheme has a point in the mantissa and a sign on the
        // exponent: 5.0e-324, 1.0e+300.
        let shown = format!("{value:?}");
        match shown.split_once('e') {
            Some((mantissa, exponent)) => {
                let point = if mantissa.contains('.') { "" } else { ".0" };
                let sign = if exponent.starts_with('-') { "" } else { "+" };
                format!("{mantissa}{point}e{sign}{exponent}")
            }
            None => shown,
        }
    }
}

/// A complex number as text: `1.5-2.0i`, `+2.0i` where the real part is
/// zero. The imaginary part always has a sign.
pub fn complex_string(re: f64, im: f64) -> String {
    let real = if re.to_bits() == 0 {
        String::new()
    } else {
        float_string(re)
    };
    let imag = float_string(im);
    let sign = if imag.starts_with(['+', '-']) {
        ""
    } else {
        "+"
    };
    format!("{real}{sign}{imag}i")
}

/// Whether a symbol's name is written between bars: one that would be read
/// back as something else, as a number, a dot or more than one datum, and
/// one that is no identifier as R7RS writes them, which starts with a
/// digit or looks like the start of a number. This reader takes those as
/// symbols without bars; another one need not.
fn needs_bars(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name.contains(|c: char| c.is_whitespace() || "()[]\"';`,|\\".contains(c))
        // A keyword is written as it is read: #:name.
        || (name.starts_with('#') && !(name.starts_with("#:") && name.len() > 2))
        || crate::reader::parse_number(name, 10).is_some()
    {
        return true;
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap_or(' ');
    let rest = chars.as_str();
    let lower = rest.to_lowercase();
    first.is_ascii_digit()
        || (first == '.' && rest.starts_with(|c: char| c.is_ascii_digit()))
        || (matches!(first, '+' | '-')
            && (rest.starts_with(|c: char| c.is_ascii_digit())
                || (rest.starts_with('.') && rest[1..].starts_with(|c: char| c.is_ascii_digit()))))
        || (matches!(first, '+' | '-')
            && (lower == "i" || lower.starts_with("inf.") || lower.starts_with("nan.")))
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\x{:x};", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_char(out: &mut String, c: char) {
    out.push_str("#\\");
    match c {
        ' ' => out.push_str("space"),
        '\n' => out.push_str("newline"),
        '\t' => out.push_str("tab"),
        '\r' => out.push_str("return"),
        '\0' => out.push_str("null"),
        '\u{7f}' => out.push_str("delete"),
        '\u{1b}' => out.push_str("escape"),
        '\u{7}' => out.push_str("alarm"),
        '\u{8}' => out.push_str("backspace"),
        c if c.is_control() => {
            let _ = write!(out, "x{:x}", c as u32);
        }
        c => out.push(c),
    }
}

struct Printer<'a> {
    core: &'a Core,
    out: String,
    /// Whether strings and chars are written as they are read.
    readable: bool,
    left: usize,
    /// For text that a program is given, where nothing is left out: the
    /// objects with parts that the printer is inside of. One that is met
    /// again there holds itself.
    path: Option<HashSet<Handle>>,
    /// Why the text is not whole, if it is not.
    failed: Option<&'static str>,
}

impl Printer<'_> {
    /// Goes into an object with parts. False if the printer is in it
    /// already, or the text is too long: nothing more is written then.
    fn enter(&mut self, handle: Handle) -> bool {
        let Some(path) = &mut self.path else {
            return true;
        };
        let failed = if !path.insert(handle) {
            "the data holds itself"
        } else if self.out.len() > WRITTEN_MAX {
            "the text of the data is too long"
        } else {
            return true;
        };
        self.failed.get_or_insert(failed);
        self.left = 0;
        false
    }

    fn leave(&mut self, handle: Handle) {
        if let Some(path) = &mut self.path {
            path.remove(&handle);
        }
    }

    fn items(&mut self, items: &[Value]) {
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                self.out.push(' ');
            }
            self.value(*item);
        }
    }

    fn value(&mut self, value: Value) {
        if self.left == 0 {
            self.out.push_str("...");
            return;
        }
        self.left -= 1;
        let core = self.core;
        match value {
            Value::Nil => self.out.push_str("()"),
            Value::Void => self.out.push_str("#<void>"),
            Value::Unbound => self.out.push_str("#<unbound>"),
            Value::Eof => self.out.push_str("#<eof>"),
            Value::Bool(true) => self.out.push_str("#t"),
            Value::Bool(false) => self.out.push_str("#f"),
            Value::Int(value) => {
                let _ = write!(self.out, "{value}");
            }
            Value::Float(value) => self.out.push_str(&float_string(value)),
            Value::Char(c) if self.readable => write_char(&mut self.out, c),
            Value::Char(c) => self.out.push(c),
            Value::Sym(symbol) => {
                let name = core.symbols.name(symbol);
                if self.readable && needs_bars(name) {
                    self.out.push('|');
                    for c in name.chars() {
                        if c == '|' || c == '\\' {
                            self.out.push('\\');
                        }
                        self.out.push(c);
                    }
                    self.out.push('|');
                } else {
                    self.out.push_str(name);
                }
            }
            Value::Obj(handle) => match core.heap.get(handle) {
                Object::Str(text) if self.readable => write_string(&mut self.out, text),
                Object::Str(text) => self.out.push_str(text),
                Object::Pair(..) => {
                    if self.enter(handle) {
                        deep(|| self.list(value));
                        self.leave(handle);
                    }
                }
                Object::Vector(items) => {
                    if self.enter(handle) {
                        self.out.push_str("#(");
                        deep(|| self.items(items));
                        self.out.push(')');
                        self.leave(handle);
                    }
                }
                Object::Port(port) => {
                    self.out
                        .push_str(match (port.is_input(), port.is_binary()) {
                            (true, false) => "#<input port>",
                            (true, true) => "#<binary input port>",
                            (false, false) => "#<output port>",
                            (false, true) => "#<binary output port>",
                        })
                }
                Object::Exact(value) => self.out.push_str(&value.to_string()),
                Object::Complex(re, im) => self.out.push_str(&complex_string(*re, *im)),
                Object::Bytevector(bytes) => {
                    // Each byte is an item, of which so many are written.
                    self.out.push_str("#u8(");
                    for (index, byte) in bytes.iter().enumerate() {
                        if index > 0 {
                            self.out.push(' ');
                        }
                        if self.left == 0 {
                            self.out.push_str("...");
                            break;
                        }
                        self.left -= 1;
                        let _ = write!(self.out, "{byte}");
                    }
                    self.out.push(')');
                }
                Object::Closure(closure) => match closure.proto.name {
                    Some(name) => {
                        let _ = write!(self.out, "#<procedure {}>", core.symbols.name(name));
                    }
                    None => self.out.push_str("#<procedure>"),
                },
                Object::Native(native) => {
                    let _ = write!(self.out, "#<procedure {}>", core.symbols.name(native.name));
                }
                Object::Cell(_) => self.out.push_str("#<cell>"),
                Object::Table(table) => {
                    let _ = write!(self.out, "#<hash-table {}>", table.entries.len());
                }
                Object::RecordType { name, .. } => {
                    let _ = write!(self.out, "#<record-type {}>", core.symbols.name(*name));
                }
                Object::Record { kind, fields } => {
                    let name = match core.heap.get(*kind) {
                        Object::RecordType { name, .. } => core.symbols.name(*name),
                        _ => "record",
                    };
                    if self.enter(handle) {
                        let _ = write!(self.out, "#<{}", name.trim_matches(['<', '>']));
                        for field in fields {
                            self.out.push(' ');
                            deep(|| self.value(*field));
                        }
                        self.out.push('>');
                        self.leave(handle);
                    }
                }
                Object::Values(items) => deep(|| self.items(items)),
                Object::Parameter { .. } => self.out.push_str("#<parameter>"),
                Object::Fiber(_) => self.out.push_str("#<coroutine>"),
                Object::Error(error) => {
                    self.out.push_str("#<error ");
                    write_string(&mut self.out, &error.message);
                    for irritant in &error.irritants {
                        self.out.push(' ');
                        deep(|| self.value(*irritant));
                    }
                    self.out.push('>');
                }
                Object::Escape(..) => self.out.push_str("#<escape>"),
                Object::Foreign(foreign) => {
                    self.out.push_str("#<");
                    self.out.push_str(foreign.type_name());
                    self.out.push('>');
                }
            },
        }
    }

    fn list(&mut self, mut list: Value) {
        // 'x and its relatives are written the short way.
        if let Some((Value::Sym(head), rest)) = self.core.as_pair(list)
            && let Some((quoted, Value::Nil)) = self.core.as_pair(rest)
        {
            // Not a comma before a symbol that starts with @, which would
            // read as the mark for splicing.
            let splice_like = matches!(quoted, Value::Sym(symbol)
                if self.core.symbols.name(symbol).starts_with('@'));
            let prefix = match self.core.symbols.name(head) {
                "quote" => Some("'"),
                "quasiquote" => Some("`"),
                "unquote" if !splice_like => Some(","),
                "unquote-splicing" => Some(",@"),
                _ => None,
            };
            if let Some(prefix) = prefix {
                self.out.push_str(prefix);
                self.value(quoted);
                return;
            }
        }
        self.out.push('(');
        let mut first = true;
        // The pairs after the first, which the caller went into.
        let mut walked = Vec::new();
        loop {
            match self.core.as_pair(list) {
                Some((car, cdr)) => {
                    if !first {
                        self.out.push(' ');
                    }
                    first = false;
                    self.value(car);
                    list = cdr;
                    if self.path.is_some()
                        && let Value::Obj(next) = cdr
                        && self.core.as_pair(cdr).is_some()
                    {
                        if !self.enter(next) {
                            break;
                        }
                        walked.push(next);
                    }
                    // More follows, and is not written.
                    if self.left == 0 && self.core.as_pair(list).is_some() {
                        self.out.push_str(" ...");
                        break;
                    }
                }
                None => {
                    if list != Value::Nil {
                        self.out.push_str(" . ");
                        self.value(list);
                    }
                    break;
                }
            }
        }
        self.out.push(')');
        for pair in walked {
            self.leave(pair);
        }
    }
}

impl Core {
    fn print(&self, value: Value, readable: bool) -> String {
        let mut printer = Printer {
            core: self,
            out: String::new(),
            readable,
            left: LIMIT,
            path: None,
            failed: None,
        };
        printer.value(value);
        printer.out
    }

    /// The value as text for a program: all of it, as `write` shows it if
    /// `readable` and else as `display` does. An error for data that
    /// holds itself, which has no such text, in the name of `who`.
    pub fn written(&self, who: &str, value: Value, readable: bool) -> Result<String, Error> {
        let mut printer = Printer {
            core: self,
            out: String::new(),
            readable,
            left: usize::MAX,
            path: Some(HashSet::new()),
            failed: None,
        };
        printer.value(value);
        match printer.failed {
            Some(why) => Err(Error::new(format!(
                "{who}: {why}, and cannot be written out"
            ))),
            None => Ok(printer.out),
        }
    }

    /// The value as `display` shows it: strings and chars as themselves.
    /// For people to look at: of long or circular data the rest is left
    /// out after many items. [`Core::written`] is all of it.
    pub fn display(&self, value: Value) -> String {
        self.print(value, false)
    }

    /// The value as `write` shows it, with the same cut for people.
    pub fn write(&self, value: Value) -> String {
        self.print(value, true)
    }
}
