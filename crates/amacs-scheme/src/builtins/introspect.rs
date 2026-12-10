//! The program looking at itself: what a procedure is called, takes and
//! says of itself, where a name was defined, and the names there are.
//! `describe` and `apropos` are made of this.

use std::fmt::Write;
use std::rc::Rc;

use super::{optional_string, symbol, text, wrong};
use crate::error::Error;
use crate::state::{Core, NO_FILE};
use crate::value::{Object, Symbol, Value};

/// What can be said about a procedure.
struct Signature {
    name: Option<Symbol>,
    doc: Option<String>,
    min: usize,
    /// `None` for any number.
    max: Option<usize>,
    /// The parameters' names, the one that takes the rest last if there is
    /// one. Procedures written in Rust have none.
    parameters: Option<Vec<Symbol>>,
    /// The text of the default of each parameter that has one.
    defaults: Vec<Option<Rc<str>>>,
    rest: bool,
    location: Option<String>,
    source: Option<String>,
}

/// The most arguments that a procedure takes whose parameters are written
/// with `#:optional`, `#:key` or `#:rest`: one for each that is required or
/// optional and two for each keyword, or `None` with a rest. To the
/// machine such a procedure takes any number, and sorts them itself.
fn written_max(core: &Core, parameters: &[Symbol]) -> Option<usize> {
    let (mut most, mut each) = (0, 1);
    for parameter in parameters {
        match core.symbols.name(*parameter) {
            "#:optional" => each = 1,
            "#:key" => each = 2,
            "#:rest" => return None,
            _ => most += each,
        }
    }
    Some(most)
}

fn signature(core: &Core, who: &str, value: Value) -> Result<Signature, Error> {
    match core.object(value) {
        Some(Object::Closure(closure)) => {
            let proto = &closure.proto;
            let known = proto.span.file != NO_FILE;
            Ok(Signature {
                name: proto.name,
                doc: proto.doc.as_ref().map(ToString::to_string),
                min: usize::from(proto.required),
                max: if proto.written {
                    written_max(core, &proto.parameters)
                } else {
                    (!proto.rest).then_some(usize::from(proto.required))
                },
                parameters: Some(proto.parameters.clone()),
                defaults: proto.defaults.clone(),
                // Parameters as written show their own rest, if any.
                rest: proto.rest && !proto.written,
                location: core
                    .sources
                    .location(proto.span)
                    .filter(|_| known)
                    .map(|location| location.to_string()),
                source: core
                    .sources
                    .text(proto.span)
                    .filter(|_| known)
                    .map(str::to_owned),
            })
        }
        Some(Object::Native(native)) => Ok(Signature {
            name: Some(native.name),
            doc: Some(native.doc.to_owned()).filter(|doc| !doc.is_empty()),
            min: native.min_args,
            max: native.max_args,
            parameters: None,
            defaults: Vec::new(),
            rest: native.max_args.is_none(),
            location: None,
            source: None,
        }),
        Some(Object::Parameter { .. }) => Ok(Signature {
            name: None,
            doc: None,
            min: 0,
            max: Some(0),
            parameters: Some(Vec::new()),
            defaults: Vec::new(),
            rest: false,
            location: None,
            source: None,
        }),
        _ => Err(wrong(core, who, "a procedure", value)),
    }
}

/// How a procedure is called, as it would be written: `(name a b . rest)`.
fn call_form(core: &Core, name: &str, signature: &Signature) -> String {
    let mut form = format!("({name}");
    match &signature.parameters {
        Some(parameters) => {
            for (index, parameter) in parameters.iter().enumerate() {
                let dot = if signature.rest && index + 1 == parameters.len() {
                    ". "
                } else {
                    ""
                };
                let name = core.symbols.name(*parameter);
                match signature.defaults.get(index).and_then(Option::as_ref) {
                    Some(default) => {
                        let _ = write!(form, " ({name} {default})");
                    }
                    None => {
                        let _ = write!(form, " {dot}{name}");
                    }
                }
            }
        }
        None => {
            for index in 0..signature.min {
                let _ = write!(form, " arg{}", index + 1);
            }
            match signature.max {
                None => form.push_str(" ..."),
                Some(max) if max > signature.min => {
                    let _ = write!(form, " [{} more]", max - signature.min);
                }
                Some(_) => {}
            }
        }
    }
    form.push(')');
    form
}

/// Everything known about what a name means at the top level, as text.
fn describe(core: &Core, name: Symbol) -> String {
    let text = core.symbols.name(name);
    let noted = core.docs.get(&name);
    let with_note = |mut out: String| {
        if let Some(doc) = noted {
            let _ = write!(out, "\n{doc}");
        }
        out
    };
    if core.macros.contains_key(&name) {
        return with_note(format!("{text} is a macro."));
    }
    if core.specials.contains_key(&name) {
        return with_note(format!("{text} is a special form."));
    }
    let Some(global) = core.global(name) else {
        return format!("{text} is not defined.");
    };
    let defined_at = global
        .defined_at
        .and_then(|span| core.sources.location(span))
        .map(|location| location.to_string());
    let Ok(signature) = signature(core, "describe", global.value) else {
        let mut out = with_note(format!(
            "{text} is a variable. Its value is {}",
            core.write(global.value)
        ));
        if let Some(location) = defined_at {
            let _ = write!(out, "\nDefined at {location}");
        }
        return out;
    };
    let kind = if signature.parameters.is_some() {
        "a procedure"
    } else {
        "a procedure built in"
    };
    let mut out = format!("{text} is {kind}: {}", call_form(core, text, &signature));
    if let Some(doc) = signature.doc.as_ref().or(noted) {
        let _ = write!(out, "\n{doc}");
    }
    if let Some(location) = signature.location.or(defined_at) {
        let _ = write!(out, "\nDefined at {location}");
    }
    out
}

fn sorted_symbols(core: &mut Core, mut names: Vec<Symbol>) -> Value {
    names.sort_by(|a, b| core.symbols.name(*a).cmp(core.symbols.name(*b)));
    names.dedup();
    let names: Vec<Value> = names.into_iter().map(Value::Sym).collect();
    core.list(&names)
}

#[allow(clippy::too_many_lines)]
pub(super) fn install(core: &mut Core) {
    core.define_native(
        "procedure-name",
        1,
        Some(1),
        "(procedure-name procedure) The name the procedure was defined with, or #f.",
        |core, args| {
            Ok(signature(core, "procedure-name", args[0])?
                .name
                .map_or(Value::Bool(false), Value::Sym))
        },
    );
    core.define_native(
        "procedure-documentation",
        1,
        Some(1),
        "(procedure-documentation procedure) The string its body starts with, or #f.",
        |core, args| {
            let doc = signature(core, "procedure-documentation", args[0])?.doc;
            Ok(optional_string(core, doc))
        },
    );
    core.define_native(
        "procedure-arity",
        1,
        Some(1),
        "(procedure-arity procedure) A pair of the fewest and the most arguments it takes; the most is #f for any number.",
        |core, args| {
            let signature = signature(core, "procedure-arity", args[0])?;
            let max = signature.max.map_or(Value::Bool(false), Value::from);
            Ok(core.cons(Value::from(signature.min), max))
        },
    );
    core.define_native(
        "procedure-parameters",
        1,
        Some(1),
        "(procedure-parameters procedure) The parameters as written in its lambda, or #f for a procedure built in.",
        |core, args| {
            let signature = signature(core, "procedure-parameters", args[0])?;
            let Some(parameters) = signature.parameters else {
                return Ok(Value::Bool(false));
            };
            let mut names: Vec<Value> = parameters.into_iter().map(Value::Sym).collect();
            let tail = if signature.rest { names.pop().unwrap_or(Value::Nil) } else { Value::Nil };
            Ok(core.list_with_tail(&names, tail))
        },
    );
    core.define_native(
        "procedure-location",
        1,
        Some(1),
        "(procedure-location procedure) Where it is defined, as \"file:line:column\", or #f.",
        |core, args| {
            let location = signature(core, "procedure-location", args[0])?.location;
            Ok(optional_string(core, location))
        },
    );
    core.define_native(
        "procedure-source",
        1,
        Some(1),
        "(procedure-source procedure) The text of its lambda as it was read, or #f.",
        |core, args| {
            let source = signature(core, "procedure-source", args[0])?.source;
            Ok(optional_string(core, source))
        },
    );
    core.define_native(
        "describe",
        1,
        Some(1),
        "(describe 'name) What a name means at the top level, as text: how it is called, its documentation and where it is defined.",
        |core, args| {
            let described = describe(core, symbol(core, "describe", args[0])?);
            Ok(core.string(described))
        },
    );
    core.define_native(
        "set-documentation!",
        2,
        Some(2),
        "(set-documentation! 'name text) Gives documentation to a name that cannot carry its own: a macro or a variable. `describe` shows it.",
        |core, args| {
            let name = symbol(core, "set-documentation!", args[0])?;
            let doc = text(core, "set-documentation!", args[1])?.to_owned();
            core.docs.insert(name, doc);
            Ok(Value::Void)
        },
    );
    core.define_native(
        "documentation",
        1,
        Some(1),
        "(documentation 'name) The documentation of what a name means at the top level, or #f: a procedure's own, or what `set-documentation!` gave.",
        |core, args| {
            let name = symbol(core, "documentation", args[0])?;
            let own = core
                .global(name)
                .and_then(|global| signature(core, "documentation", global.value).ok())
                .and_then(|signature| signature.doc);
            let doc = own.or_else(|| core.docs.get(&name).cloned());
            Ok(optional_string(core, doc))
        },
    );
    core.define_native(
        "apropos",
        1,
        Some(1),
        "(apropos part) The names defined at the top level that contain part, a string or symbol: variables, macros and special forms.",
        |core, args| {
            let part = match args[0] {
                Value::Sym(symbol) => core.symbols.name(symbol).to_owned(),
                other => text(core, "apropos", other)?.to_owned(),
            };
            let names: Vec<Symbol> = core
                .symbols
                .all()
                .filter(|name| core.symbols.name(*name).contains(&part))
                .filter(|name| {
                    core.global(*name).is_some()
                        || core.macros.contains_key(name)
                        || core.specials.contains_key(name)
                })
                .collect();
            Ok(sorted_symbols(core, names))
        },
    );
    core.define_native(
        "global-names",
        0,
        Some(0),
        "(global-names) Every variable defined at the top level.",
        |core, _| {
            let names: Vec<Symbol> = core
                .globals
                .iter()
                .filter(|global| global.value != Value::Unbound)
                .map(|global| global.name)
                .collect();
            Ok(sorted_symbols(core, names))
        },
    );
    core.define_native(
        "bound?",
        1,
        Some(1),
        "(bound? 'name) Whether the name is a variable defined at the top level.",
        |core, args| {
            Ok(Value::Bool(
                core.global(symbol(core, "bound?", args[0])?).is_some(),
            ))
        },
    );
    core.define_native(
        "macro?",
        1,
        Some(1),
        "(macro? 'name) Whether the name is a macro or special form.",
        |core, args| {
            let name = symbol(core, "macro?", args[0])?;
            Ok(Value::Bool(
                core.macros.contains_key(&name) || core.specials.contains_key(&name),
            ))
        },
    );
    core.define_native(
        "global-ref",
        1,
        Some(2),
        "(global-ref 'name [default]) The value of a top-level variable.",
        |core, args| {
            let name = symbol(core, "global-ref", args[0])?;
            match (core.lookup(name), args.get(1)) {
                (Some(value), _) => Ok(value),
                (None, Some(default)) => Ok(*default),
                (None, None) => Err(Error::new(format!(
                    "unbound variable: {}",
                    core.symbols.name(name)
                ))),
            }
        },
    );
    core.define_native(
        "global-set!",
        2,
        Some(2),
        "(global-set! 'name value) Defines or redefines a top-level variable. Everything that uses the name sees the new value.",
        |core, args| {
            let name = symbol(core, "global-set!", args[0])?;
            let slot = core.global_slot(name);
            core.set_global(slot, args[1]);
            Ok(Value::Void)
        },
    );
    core.define_native(
        "global-location",
        1,
        Some(1),
        "(global-location 'name) Where the name was last defined, as \"file:line:column\", or #f.",
        |core, args| {
            let name = symbol(core, "global-location", args[0])?;
            let location = core
                .global(name)
                .and_then(|global| global.defined_at)
                .and_then(|span| core.sources.location(span))
                .map(|location| location.to_string());
            Ok(optional_string(core, location))
        },
    );
}
