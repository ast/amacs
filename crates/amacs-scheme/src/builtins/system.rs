//! Control: the procedures that change what runs next, coroutines, errors
//! and escapes, keyword arguments, the environment and the clock.

use std::fmt::Write;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::{optional_string, text, wrong};
use crate::error::Error;
use crate::fiber::{Fiber, FiberState};
use crate::state::Core;
use crate::value::{Control, ErrorObject, NativeKind, Object, Value};

fn error_object<'a>(core: &'a Core, who: &str, value: Value) -> Result<&'a ErrorObject, Error> {
    match core.object(value) {
        Some(Object::Error(error)) => Ok(error),
        _ => Err(wrong(core, who, "an error", value)),
    }
}

/// See `%keyword-arguments`.
fn keyword_arguments(core: &mut Core, args: &[Value]) -> Result<Value, Error> {
    let who = match args[4] {
        Value::Sym(name) => core.symbols.name(name).to_owned(),
        _ => "procedure".to_owned(),
    };
    let further = core
        .list_to_vec(args[0])
        .ok_or_else(|| Error::new("%keyword-arguments: the further arguments are not a list"))?;
    let Value::Int(optional) = args[1] else {
        return Err(wrong(core, "%keyword-arguments", "a number", args[1]));
    };
    let keys = core
        .list_to_vec(args[2])
        .ok_or_else(|| Error::new("%keyword-arguments: the keys are not a list"))?;
    let rest = args[3].is_true();
    let is_keyword = |core: &Core, value: Value| match value {
        Value::Sym(symbol) => core.symbols.name(symbol).starts_with("#:"),
        _ => false,
    };
    // No procedure has more parameters than this.
    let optional = usize::try_from(optional)
        .ok()
        .filter(|count| *count <= 255)
        .ok_or_else(|| wrong(core, "%keyword-arguments", "a count of parameters", args[1]))?;
    let mut out = Vec::with_capacity(2 * (optional + keys.len()) + 1);
    // The optional ones by place, up to a keyword where keywords are taken.
    let mut at = 0;
    for _ in 0..optional {
        let given = at < further.len() && !(!keys.is_empty() && is_keyword(core, further[at]));
        if given {
            out.extend([Value::Bool(true), further[at]]);
            at += 1;
        } else {
            out.extend([Value::Bool(false), Value::Bool(false)]);
        }
    }
    let keyed = out.len();
    out.extend(std::iter::repeat_n(Value::Bool(false), 2 * keys.len()));
    let remaining = &further[at..];
    let names = |core: &Core| {
        keys.iter()
            .map(|key| core.write(*key))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !keys.is_empty() {
        let mut index = 0;
        while index < remaining.len() {
            let item = remaining[index];
            let slot = keys.iter().position(|key| *key == item);
            match slot {
                Some(slot) => {
                    let Some(value) = remaining.get(index + 1) else {
                        return Err(Error::new(format!(
                            "{who}: {} needs a value after it",
                            core.write(item)
                        )));
                    };
                    out[keyed + 2 * slot] = Value::Bool(true);
                    out[keyed + 2 * slot + 1] = *value;
                    index += 2;
                }
                // With a rest, what is not a known keyword is left to it,
                // and so is the value after a keyword: it is not looked
                // at as if it were a keyword itself.
                None if rest => index += if is_keyword(core, item) { 2 } else { 1 },
                None if is_keyword(core, item) => {
                    return Err(Error::new(format!(
                        "{who}: there is no keyword {}; it takes {}",
                        core.write(item),
                        names(core)
                    )));
                }
                None => {
                    return Err(Error::new(format!(
                        "{who}: expected a keyword ({}), got {}",
                        names(core),
                        core.write(item)
                    )));
                }
            }
        }
    } else if !rest && !remaining.is_empty() {
        return Err(Error::new(format!(
            "{who}: too many arguments, {} more than it takes",
            remaining.len()
        )));
    }
    if rest {
        let list = core.list(remaining);
        out.push(list);
    }
    Ok(core.alloc(Object::Vector(out)))
}

#[allow(clippy::too_many_lines)]
pub(super) fn install(core: &mut Core) {
    let controls = [
        (
            "apply",
            2,
            None,
            Control::Apply,
            "(apply procedure arg ... list) Calls the procedure with the args and the items of the list as arguments.",
        ),
        (
            "eval",
            1,
            Some(2),
            Control::Eval,
            "(eval datum) Runs a datum as code at the top level.",
        ),
        (
            "eval-string",
            1,
            Some(2),
            Control::EvalString,
            "(eval-string text [name]) Reads the text and runs everything in it, at the top level. Returns the last value. The name is what errors call the text; a file's path, when it comes from a file.",
        ),
        (
            "raise",
            1,
            Some(1),
            Control::Raise,
            "(raise object) Hands the object to the nearest handler, as an error that cannot be continued from.",
        ),
        (
            "raise-continuable",
            1,
            Some(1),
            Control::RaiseContinuable,
            "(raise-continuable object) Calls the nearest handler with the object; what it returns is returned here.",
        ),
        (
            "error",
            1,
            None,
            Control::Error,
            "(error message irritant ...) Raises an error with a message and the values it is about.",
        ),
        (
            "coroutine-resume",
            1,
            Some(2),
            Control::Resume,
            "(coroutine-resume coroutine [value]) Runs the coroutine until it yields or ends, and returns what it yielded or returned. The value is what its yield returns.",
        ),
        (
            "yield",
            0,
            Some(1),
            Control::Yield,
            "(yield [value]) Stops the running coroutine and hands the value to whoever resumed it. Returns what it is resumed with.",
        ),
        (
            "%suspend",
            1,
            Some(1),
            Control::Suspend,
            "Stops the running code and hands the value to the host program, which may continue it later.",
        ),
        (
            "%call-with-catch",
            2,
            Some(2),
            Control::CallWithCatch,
            "(%call-with-catch handler thunk) Calls thunk; if something is raised that is no escape, leaves it and calls handler with what was raised.",
        ),
        (
            "%call-with-escape",
            3,
            Some(3),
            Control::CallWithEscape,
            "(%call-with-escape tag handler thunk) Calls thunk; if the escape with that tag is raised, leaves it and calls handler with the escape.",
        ),
        (
            "%call-with-wind",
            2,
            Some(2),
            Control::CallWithWind,
            "(%call-with-wind after thunk) Calls thunk; if something raised leaves it, calls after on the way out. Not if it returns.",
        ),
        (
            "with-exception-handler",
            2,
            Some(2),
            Control::WithExceptionHandler,
            "(with-exception-handler handler thunk) Calls thunk with handler in force: it is called, where the error is, with whatever is raised.",
        ),
    ];
    for (name, min, max, control, doc) in controls {
        core.define_native_kind(name, min, max, doc, NativeKind::Control(control));
    }

    core.define_native(
        "%keyword-arguments",
        5,
        Some(5),
        "(%keyword-arguments further optional keys rest? name) Sorts out the further arguments of a procedure whose parameters have #:optional or #:key: so many optional ones by place, then keywords with values. A vector of whether each was given and its value, the optional ones first, and last the further arguments if rest? says the procedure takes them.",
        keyword_arguments,
    );
    core.define_native(
        "get-environment-variable",
        1,
        Some(1),
        "(get-environment-variable name) The value of a variable of the process's environment, or #f.",
        |core, args| {
            let name = text(core, "get-environment-variable", args[0])?;
            match std::env::var(name) {
                Ok(value) => Ok(core.string(value)),
                Err(_) => Ok(Value::Bool(false)),
            }
        },
    );
    core.define_native(
        "module?",
        1,
        Some(1),
        "(module? name) Whether there is a module of this name, a symbol: whether a file that starts with (module name ...) was read.",
        |core, args| {
            Ok(Value::Bool(matches!(
                args[0],
                Value::Sym(name) if core.modules.contains_key(&name)
            )))
        },
    );
    core.define_native(
        "get-environment-variables",
        0,
        Some(0),
        "(get-environment-variables) The variables of the process's environment, as (name . value) pairs.",
        |core, _| {
            // A name or a value that is not text is given as near to it
            // as text comes: the system allows any bytes.
            let mut pairs = Vec::new();
            for (name, value) in std::env::vars_os() {
                let name = core.string(name.to_string_lossy().into_owned());
                let value = core.string(value.to_string_lossy().into_owned());
                pairs.push(core.cons(name, value));
            }
            Ok(core.list(&pairs))
        },
    );
    core.define_native(
        "command-line",
        0,
        Some(0),
        "(command-line) The program's name and the arguments it was started with, as strings.",
        |core, _| {
            let args: Vec<Value> = std::env::args_os()
                .map(|arg| core.string(arg.to_string_lossy().into_owned()))
                .collect();
            Ok(core.list(&args))
        },
    );
    core.define_native(
        "procedure?",
        1,
        Some(1),
        "(procedure? x) Whether x can be called.",
        |core, args| Ok(Value::Bool(core.is_procedure(args[0]))),
    );
    core.define_native(
        "void",
        0,
        None,
        "(void) The value that stands for no value.",
        |_, _| Ok(Value::Void),
    );
    core.define_native(
        "void?",
        1,
        Some(1),
        "(void? x) Whether x is the value that stands for no value.",
        |_, args| Ok(Value::Bool(args[0] == Value::Void)),
    );
    core.define_native(
        "eof-object",
        0,
        Some(0),
        "(eof-object) The value that marks the end of input.",
        |_, _| Ok(Value::Eof),
    );
    core.define_native(
        "eof-object?",
        1,
        Some(1),
        "(eof-object? x) Whether x marks the end of input.",
        |_, args| Ok(Value::Bool(args[0] == Value::Eof)),
    );
    core.define_native(
        "values",
        0,
        None,
        "(values x ...) Returns several values at once, for call-with-values and its like.",
        |core, args| {
            Ok(match args {
                [one] => *one,
                _ => core.alloc(Object::Values(args.to_vec())),
            })
        },
    );
    core.define_native(
        "%values->list",
        1,
        Some(1),
        "What a call returned, as a list of its values.",
        |core, args| match core.object(args[0]) {
            Some(Object::Values(values)) => {
                let values = values.clone();
                Ok(core.list(&values))
            }
            _ => Ok(core.list(&args[..1])),
        },
    );

    // Coroutines

    core.define_native(
        "make-coroutine",
        1,
        Some(1),
        "(make-coroutine thunk) A coroutine that will run thunk when first resumed. Inside it, (yield value) hands a value back and waits.",
        |core, args| {
            if !core.is_procedure(args[0]) {
                return Err(wrong(core, "make-coroutine", "a procedure", args[0]));
            }
            let mut fiber = Fiber::new();
            fiber.state = FiberState::New;
            fiber.stack = vec![Value::Obj(core.call0), args[0]];
            let coroutine = core.alloc(Object::Fiber(Box::new(fiber)));
            if let Some(handle) = coroutine.handle()
                && let Object::Fiber(fiber) = core.heap.get_mut(handle)
            {
                fiber.object = Some(handle);
            }
            Ok(coroutine)
        },
    );
    core.define_native(
        "coroutine?",
        1,
        Some(1),
        "(coroutine? x) Whether x is a coroutine.",
        |core, args| {
            Ok(Value::Bool(matches!(
                core.object(args[0]),
                Some(Object::Fiber(_))
            )))
        },
    );
    core.define_native(
        "coroutine-state",
        1,
        Some(1),
        "(coroutine-state coroutine) One of new, running, suspended and done.",
        |core, args| {
            let Some(Object::Fiber(fiber)) = core.object(args[0]) else {
                return Err(wrong(core, "coroutine-state", "a coroutine", args[0]));
            };
            let state = match fiber.state {
                FiberState::New => "new",
                FiberState::Running => "running",
                FiberState::Suspended => "suspended",
                FiberState::Done => "done",
            };
            Ok(core.symbol(state))
        },
    );

    // Errors and escapes

    core.define_native(
        "error-object?",
        1,
        Some(1),
        "(error-object? x) Whether x is an error, as made by error or by a failing procedure.",
        |core, args| {
            Ok(Value::Bool(matches!(
                core.object(args[0]),
                Some(Object::Error(_))
            )))
        },
    );
    for (name, kind, doc) in [
        (
            "read-error?",
            crate::error::ErrorKind::Read,
            "(read-error? x) Whether x is an error of read, about text that is not a datum.",
        ),
        (
            "file-error?",
            crate::error::ErrorKind::File,
            "(file-error? x) Whether x is an error about a file that could not be opened or read.",
        ),
    ] {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            Ok(Value::Bool(matches!(
                core.object(args[0]),
                Some(Object::Error(error)) if error.kind == kind
            )))
        });
    }
    core.define_native(
        "error-object-message",
        1,
        Some(1),
        "(error-object-message error) The error's message.",
        |core, args| {
            let message = error_object(core, "error-object-message", args[0])?
                .message
                .clone();
            Ok(core.string(message))
        },
    );
    core.define_native(
        "error-object-irritants",
        1,
        Some(1),
        "(error-object-irritants error) The values the error is about.",
        |core, args| {
            let irritants = error_object(core, "error-object-irritants", args[0])?
                .irritants
                .clone();
            Ok(core.list(&irritants))
        },
    );
    core.define_native(
        "error-object->string",
        1,
        Some(1),
        "(error-object->string error) The message and irritants as one line.",
        |core, args| {
            let error = error_object(core, "error-object->string", args[0])?;
            let mut line = error.message.clone();
            for irritant in &error.irritants {
                let _ = write!(line, " {}", core.write(*irritant));
            }
            Ok(core.string(line))
        },
    );
    core.define_native(
        "error-object-trace",
        1,
        Some(1),
        "(error-object-trace error) Where the error was raised: a list of (procedure-name . location) pairs, the innermost call first. Either part is #f if unknown.",
        |core, args| {
            let trace = error_object(core, "error-object-trace", args[0])?.trace.clone();
            let mut frames = Vec::new();
            for frame in trace {
                let name = frame.name.map_or(Value::Bool(false), |name| core.symbol(&name));
                let location = frame
                    .span
                    .and_then(|span| core.sources.location(span))
                    .map(|location| location.to_string());
                let location = optional_string(core, location);
                frames.push(core.cons(name, location));
            }
            Ok(core.list(&frames))
        },
    );
    core.define_native(
        "%make-escape",
        2,
        Some(2),
        "Makes what an escape procedure raises.",
        |core, args| Ok(core.alloc(Object::Escape(args[0], args[1]))),
    );
    core.define_native(
        "%escape?",
        1,
        Some(1),
        "Whether something raised is an escape rather than an error.",
        |core, args| {
            Ok(Value::Bool(matches!(
                core.object(args[0]),
                Some(Object::Escape(..))
            )))
        },
    );
    core.define_native(
        "%escape-tag",
        1,
        Some(1),
        "Which escape something raised is.",
        |core, args| match core.object(args[0]) {
            Some(Object::Escape(tag, _)) => Ok(*tag),
            _ => Err(wrong(core, "%escape-tag", "an escape", args[0])),
        },
    );
    core.define_native(
        "%escape-value",
        1,
        Some(1),
        "What an escape delivers.",
        |core, args| match core.object(args[0]) {
            Some(Object::Escape(_, value)) => Ok(*value),
            _ => Err(wrong(core, "%escape-value", "an escape", args[0])),
        },
    );

    // Time

    let started = Instant::now();
    core.define_native(
        "current-jiffy",
        0,
        Some(0),
        "(current-jiffy) Microseconds since the interpreter started.",
        move |_, _| Ok(Value::Int(started.elapsed().as_micros() as i64)),
    );
    core.define_native(
        "jiffies-per-second",
        0,
        Some(0),
        "(jiffies-per-second) How many jiffies make a second.",
        |_, _| Ok(Value::Int(1_000_000)),
    );
    core.define_native(
        "current-second",
        0,
        Some(0),
        "(current-second) Seconds since 1970, as a float.",
        |_, _| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            Ok(Value::Float(now.as_secs_f64()))
        },
    );
}
