//! The Scheme host: the interpreter with the editor's primitives in it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use amacs_core::{
    Editor, Marker, ScriptCall, ScriptFn, ScriptObject, ScriptOutcome, ScriptTarget, Value,
};
use amacs_scheme::{Carried, Core, Error, Foreign, Object, Outcome, Report, Rooted, Vm};

use crate::api::API;
use crate::host::{CurrentEditor, EvalError, EvalResult, InterruptHandle, current_editor};
use crate::runtime;

type Scheme = amacs_scheme::Value;

/// A marker of the editor, as Scheme holds it.
struct ForeignMarker(Marker);

impl Foreign for ForeignMarker {
    fn type_name(&self) -> &'static str {
        "marker"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// A marker that the editor kept and gave back is a new object to
    /// Scheme each time, and the same marker.
    fn same(&self, other: &dyn Foreign) -> bool {
        other
            .as_any()
            .downcast_ref::<ForeignMarker>()
            .is_some_and(|other| other.0 == self.0)
    }
}

/// How deep lists and vectors may be within each other in what the editor
/// is given. Data that holds itself has no end, and is stopped here too.
const DEPTH_MAX: usize = 1000;

/// A Scheme value as the editor sees it.
fn from_scheme(core: &Core, value: Scheme) -> Result<Value, Error> {
    from_scheme_at(core, value, 0)
}

fn from_scheme_at(core: &Core, value: Scheme, depth: usize) -> Result<Value, Error> {
    if depth > DEPTH_MAX {
        return Err(Error::new(format!(
            "the editor cannot use data that is nested more than {DEPTH_MAX} deep, or that holds itself"
        )));
    }
    amacs_scheme::deep(|| from_scheme_here(core, value, depth))
}

fn from_scheme_here(core: &Core, value: Scheme, depth: usize) -> Result<Value, Error> {
    Ok(match value {
        Scheme::Void => Value::Void,
        Scheme::Nil => Value::List(Vec::new()),
        Scheme::Bool(b) => Value::Bool(b),
        Scheme::Int(n) => Value::Int(n),
        Scheme::Float(n) => Value::Float(n),
        Scheme::Char(c) => Value::Str(c.to_string()),
        Scheme::Sym(name) => Value::Sym(core.symbols.name(name).to_owned()),
        _ => match core.object(value) {
            Some(Object::Str(text)) => Value::Str(text.clone()),
            // A big integer or a fraction is the nearest float to the
            // editor, as integers that overflowed were before there were
            // such numbers.
            Some(Object::Exact(_)) => {
                Value::Float(amacs_scheme::exact_to_float(core, value).unwrap_or(f64::NAN))
            }
            Some(Object::Pair(..)) => {
                let items = core.list_to_vec(value).ok_or_else(|| {
                    Error::new(format!(
                        "the editor cannot use a list that does not end: {}",
                        core.write(value)
                    ))
                })?;
                Value::List(
                    items
                        .into_iter()
                        .map(|item| from_scheme_at(core, item, depth + 1))
                        .collect::<Result<_, _>>()?,
                )
            }
            Some(Object::Vector(items)) => Value::List(
                items
                    .iter()
                    .map(|item| from_scheme_at(core, *item, depth + 1))
                    .collect::<Result<_, _>>()?,
            ),
            _ if core.is_procedure(value) => Value::Func(ScriptFn(Rc::new(core.root(value)))),
            Some(Object::Foreign(foreign))
                if let Some(ForeignMarker(marker)) = foreign.as_any().downcast_ref() =>
            {
                Value::Marker(marker.clone())
            }
            // What the editor does not look into it keeps, and gives back
            // as the same object.
            Some(
                Object::Table(_)
                | Object::Bytevector(_)
                | Object::Port(_)
                | Object::Record { .. }
                | Object::RecordType { .. }
                | Object::Error(_)
                | Object::Parameter { .. }
                | Object::Fiber(_)
                | Object::Foreign(_),
            ) => Value::Object(ScriptObject(Rc::new(core.root(value)))),
            _ => {
                return Err(Error::new(format!(
                    "the editor cannot use this value: {}",
                    core.write(value)
                )));
            }
        },
    })
}

fn to_scheme(core: &mut Core, value: &Value) -> Scheme {
    match value {
        Value::Void => Scheme::Void,
        Value::Bool(b) => Scheme::Bool(*b),
        Value::Int(n) => Scheme::Int(*n),
        Value::Float(n) => Scheme::Float(*n),
        Value::Str(s) => core.string(s.as_str()),
        Value::Sym(s) => core.symbol(s),
        Value::List(items) => {
            let items: Vec<Scheme> = items.iter().map(|item| to_scheme(core, item)).collect();
            core.list(&items)
        }
        Value::Func(ScriptFn(func)) => func
            .downcast_ref::<Rooted>()
            .map(Rooted::value)
            // Not a procedure of this interpreter.
            .unwrap_or(Scheme::Void),
        Value::Marker(marker) => {
            core.alloc(Object::Foreign(Rc::new(ForeignMarker(marker.clone()))))
        }
        Value::Object(ScriptObject(object)) => object
            .downcast_ref::<Rooted>()
            .map(Rooted::value)
            // Not an object of this interpreter.
            .unwrap_or(Scheme::Void),
    }
}

fn eval_error(report: &Report, located: bool) -> EvalError {
    EvalError {
        summary: if located {
            report.summary()
        } else {
            report.message.clone()
        },
        report: report.to_string(),
        message: report.message.clone(),
        location: report.location.as_ref().map(ToString::to_string),
        trace: report
            .trace
            .iter()
            .map(|(name, location)| (name.clone(), location.as_ref().map(ToString::to_string)))
            .collect(),
    }
}

/// Code that waits for a promise.
struct Waiting {
    fiber: Rooted,
    /// The forms that came after the one that waits, to evaluate when the
    /// code is done.
    then: Option<Rest>,
}

/// What is left of a source text after a form of it that waits.
struct Rest {
    /// The text, with what has run blanked out.
    source: String,
    name: String,
    /// What its start said of it: the module that it is of, and how its
    /// names are read.
    carried: Carried,
}

/// How running some code went.
enum Ran {
    Done(Scheme),
    /// It waits for this promise.
    Waiting(i64),
    /// It was left because what it waited for will not come.
    Abandoned,
}

pub struct SchemeHost {
    vm: Vm,
    running: Arc<AtomicBool>,
    /// Code that waits for a promise, by the promise's number.
    waiting: Rc<RefCell<HashMap<i64, Waiting>>>,
    /// What code has written since it was last taken.
    output: String,
}

impl SchemeHost {
    /// Creates an interpreter with the editor primitives and the Scheme
    /// runtime loaded. Loading the runtime runs Scheme code that calls
    /// primitives, so it needs the editor.
    pub fn new(editor: &Rc<RefCell<Editor>>) -> Result<Self, EvalError> {
        let mut vm = Vm::new();
        for api in API {
            vm.core.define_native(
                api.name,
                api.min_args,
                api.max_args,
                api.doc,
                move |core, args| {
                    let args: Vec<Value> = args
                        .iter()
                        .map(|arg| from_scheme(core, *arg))
                        .collect::<Result<_, _>>()?;
                    let editor = current_editor().ok_or_else(|| {
                        Error::new(format!("{}: no editor is attached", api.name))
                    })?;
                    let mut editor = editor
                        .try_borrow_mut()
                        .map_err(|_| Error::new(format!("{}: the editor is busy", api.name)))?;
                    // A program does nothing in a buffer that is secret
                    // but leave it or ask what it is.
                    if !PROGRAM_MAY_IN_SECRET.contains(&api.name) {
                        let current = editor.window().buffer;
                        editor
                            .keep_from_program(current)
                            .map_err(|error| Error::new(format!("{}: {error}", api.name)))?;
                    }
                    let result = (api.run)(&mut editor, &args)
                        .map_err(|error| Error::new(format!("{}: {error}", api.name)))?;
                    Ok(to_scheme(core, &result))
                },
            );
        }
        vm.core.define_native(
            "format-current-time",
            1,
            Some(1),
            "(format-current-time format) The local time now, written as the strftime directives in format say.",
            |core, args| {
                let Some(format) = core.as_str(args[0]) else {
                    return Err(Error::new("format-current-time: expected a string"));
                };
                let formatted = jiff::fmt::strtime::format(format, &jiff::ZonedDateTime::now())
                    .map_err(|error| Error::new(format!("format-current-time: {error}")))?;
                Ok(core.string(formatted))
            },
        );
        vm.core.define_native(
            "format-time",
            2,
            Some(2),
            "(format-time seconds format) A time, given in seconds since 1970, written in local time as the strftime directives in format say.",
            |core, args| {
                let (Scheme::Int(seconds), Some(format)) = (args[0], core.as_str(args[1])) else {
                    return Err(Error::new("format-time: expected seconds and a format string"));
                };
                let time = jiff::Timestamp::from_second(seconds)
                    .map_err(|error| Error::new(format!("format-time: {error}")))?
                    .to_zoned_datetime(jiff::tz::TimeZone::system());
                let formatted = jiff::fmt::strtime::format(format, &time)
                    .map_err(|error| Error::new(format!("format-time: {error}")))?;
                Ok(core.string(formatted))
            },
        );
        define_dates(&mut vm.core);
        let waiting: Rc<RefCell<HashMap<i64, Waiting>>> = Rc::default();
        let count = waiting.clone();
        vm.core.define_native(
            "%waiting-count",
            0,
            Some(0),
            "How many pieces of code are waiting for a promise.",
            move |_, _| Ok(Scheme::Int(count.borrow().len() as i64)),
        );
        let mut host = Self {
            vm,
            running: Arc::default(),
            waiting,
            output: String::new(),
        };
        for (name, source) in runtime::sources() {
            host.eval_source(editor, &source, &format!("runtime/{name}"))
                .map_err(|report| EvalError {
                    summary: format!("runtime/{name}: {}", report.message),
                    ..eval_error(&report, true)
                })?;
        }
        Ok(host)
    }

    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.output)
    }

    pub fn interrupt_handle(&self) -> InterruptHandle {
        let flag = self.vm.interrupt_handle();
        InterruptHandle::new(self.running.clone(), move || {
            flag.store(true, Ordering::SeqCst);
        })
    }

    /// Runs `body` with the editor as the target of primitives and the
    /// interpreter marked as running, and deals with what it leaves.
    fn guarded(
        &mut self,
        editor: &Rc<RefCell<Editor>>,
        body: impl FnOnce(&mut Vm) -> Result<Outcome, Report>,
    ) -> Result<Ran, Report> {
        let started = std::time::Instant::now();
        let collections = self.vm.core.heap.collections;
        let collecting = self.vm.core.heap.collect_time;
        let outcome = {
            let _current = CurrentEditor::enter(editor);
            // An interrupt that arrived just after the previous run ended
            // must not stop this one.
            self.vm.interrupt_handle().store(false, Ordering::SeqCst);
            self.running.store(true, Ordering::SeqCst);
            let outcome = body(&mut self.vm);
            self.running.store(false, Ordering::SeqCst);
            outcome
        };
        // How much of the time the interpreter spent collecting garbage.
        let heap = &self.vm.core.heap;
        let collections = heap.collections - collections;
        let collecting = heap.collect_time.saturating_sub(collecting);
        let ran = started.elapsed();
        {
            let mut editor = editor.borrow_mut();
            editor.note_time("scheme", "run", ran);
            editor.note_times("scheme", "collect", collections, collecting);
        }
        // What the code wrote with `display` goes to the message log.
        let written = std::mem::take(&mut self.vm.core.output);
        if !written.is_empty() {
            editor.borrow_mut().log(written.trim_end_matches('\n'));
            self.output.push_str(&written);
            // Nobody may ever ask for it.
            if self.output.len() > 1 << 20 {
                let keep = self.output.len() - (1 << 19);
                let cut = (keep..self.output.len())
                    .find(|at| self.output.is_char_boundary(*at))
                    .unwrap_or(self.output.len());
                self.output.drain(..cut);
            }
        }
        match outcome {
            Ok(Outcome::Done(value)) => Ok(Ran::Done(value)),
            Ok(Outcome::Suspended { fiber, value }) => match value {
                Scheme::Int(promise) => {
                    self.waiting
                        .borrow_mut()
                        .insert(promise, Waiting { fiber, then: None });
                    Ok(Ran::Waiting(promise))
                }
                other => Err(Report {
                    message: format!(
                        "await: expected a promise, got {}",
                        self.vm.core.write(other)
                    ),
                    location: None,
                    trace: Vec::new(),
                    escape: None,
                }),
            },
            // The code was waiting for something that will not come, as
            // when the user quits a prompt: it has been left, in order.
            Err(report) if report.escape.as_deref() == Some("quit") => Ok(Ran::Abandoned),
            Err(report) => Err(report),
        }
    }

    /// Evaluates source text. The value is that of the last form that has
    /// one. If a form waits for something, the forms after it run when
    /// that has come, and the value is none.
    fn eval_source(
        &mut self,
        editor: &Rc<RefCell<Editor>>,
        source: &str,
        name: &str,
    ) -> Result<Scheme, Report> {
        self.eval_rest(editor, source, name, Carried::default())
    }

    /// Evaluates source text that is, or is what is left of, the code of a
    /// module: of none unless the text itself says one.
    fn eval_rest(
        &mut self,
        editor: &Rc<RefCell<Editor>>,
        source: &str,
        name: &str,
        carried: Carried,
    ) -> Result<Scheme, Report> {
        let mut stopped = source.len();
        let mut carried = carried;
        let ran = self.guarded(editor, |vm| {
            let mut last = Ok(Outcome::Done(Scheme::Void));
            carried = vm.eval_each_in(source, name, carried, |result, after| {
                let go_on = matches!(result, Ok(Outcome::Done(_)));
                stopped = after;
                match result {
                    // A form without a value leaves the last one standing.
                    Ok(Outcome::Done(Scheme::Void)) => {}
                    other => last = other,
                }
                go_on
            });
            last
        })?;
        match ran {
            Ran::Done(value) => Ok(value),
            Ran::Abandoned => Ok(Scheme::Void),
            Ran::Waiting(promise) => {
                let rest = &source[stopped.min(source.len())..];
                if !rest.trim().is_empty()
                    && let Some(waiting) = self.waiting.borrow_mut().get_mut(&promise)
                {
                    // What has run is blanked out rather than cut off, so
                    // that errors in the rest are placed where they are.
                    let done: String = source[..stopped]
                        .chars()
                        .map(|c| if c == '\n' { '\n' } else { ' ' })
                        .collect();
                    // The `module` form and a `#!fold-case` are blanked
                    // out with the rest, so what follows is told whose
                    // code it is and how it is read.
                    waiting.then = Some(Rest {
                        source: format!("{done}{rest}"),
                        name: name.to_owned(),
                        carried,
                    });
                }
                Ok(Scheme::Void)
            }
        }
    }

    fn printed(&self, value: Scheme) -> String {
        match value {
            Scheme::Void => String::new(),
            value => self.vm.core.write(value),
        }
    }

    /// Evaluates source text at top level. Returns the printed form of the
    /// last value, or an empty string if there is none.
    pub fn eval(
        &mut self,
        editor: &Rc<RefCell<Editor>>,
        source: &str,
        path: Option<&Path>,
    ) -> EvalResult {
        let name = path.map_or_else(|| "eval".to_owned(), |path| path.display().to_string());
        match self.eval_source(editor, source, &name) {
            Ok(value) => Ok(self.printed(value)),
            Err(report) => Err(eval_error(&report, path.is_some())),
        }
    }

    /// Evaluates source text at top level and converts the last value.
    pub fn eval_value(
        &mut self,
        editor: &Rc<RefCell<Editor>>,
        source: &str,
    ) -> Result<Value, EvalError> {
        let value = self
            .eval_source(editor, source, "eval")
            .map_err(|report| eval_error(&report, false))?;
        from_scheme(&self.vm.core, value).map_err(|error| EvalError::plain(error.message))
    }

    /// Runs a call that the editor queued.
    pub fn run(&mut self, editor: &Rc<RefCell<Editor>>, call: &ScriptCall) -> ScriptOutcome {
        let result = match &call.target {
            ScriptTarget::Eval(source) => self.eval(editor, source, None),
            ScriptTarget::Func(func) => {
                let procedure = to_scheme(&mut self.vm.core, &Value::Func(func.clone()));
                self.call(editor, procedure, &call.args)
            }
            // The editor settles promises by these two names.
            ScriptTarget::Named(name) if *name == "%promise-resolve" => {
                self.settle(editor, &call.args, true)
            }
            ScriptTarget::Named(name) if *name == "%promise-reject" => {
                self.settle(editor, &call.args, false)
            }
            ScriptTarget::Named(name) => {
                let symbol = self.vm.core.symbols.intern(name);
                match self.vm.core.lookup(symbol) {
                    Some(procedure) => self.call(editor, procedure, &call.args),
                    None => Err(EvalError::plain(format!("unbound variable: {name}"))),
                }
            }
        };
        match result {
            Ok(printed) => ScriptOutcome::Returned(printed),
            Err(error) => ScriptOutcome::Failed {
                summary: error.summary,
                report: error.report,
            },
        }
    }

    fn call(
        &mut self,
        editor: &Rc<RefCell<Editor>>,
        procedure: Scheme,
        args: &[Value],
    ) -> EvalResult {
        // The arguments are kept from the collector by being rooted until
        // the call has them.
        let args: Vec<Rooted> = args
            .iter()
            .map(|arg| {
                let value = to_scheme(&mut self.vm.core, arg);
                self.vm.core.root(value)
            })
            .collect();
        let values: Vec<Scheme> = args.iter().map(Rooted::value).collect();
        match self.guarded(editor, |vm| vm.call(procedure, &values)) {
            Ok(Ran::Done(value)) => Ok(self.printed(value)),
            Ok(Ran::Waiting(_) | Ran::Abandoned) => Ok(String::new()),
            Err(report) => Err(eval_error(&report, false)),
        }
    }

    /// Continues the code that waits for a promise: with the promise's
    /// value, or, if the promise was rejected, by making it leave.
    fn settle(
        &mut self,
        editor: &Rc<RefCell<Editor>>,
        args: &[Value],
        resolved: bool,
    ) -> EvalResult {
        let Some(Value::Int(promise)) = args.first() else {
            return Ok(String::new());
        };
        let Some(Waiting { fiber, then }) = self.waiting.borrow_mut().remove(promise) else {
            return Ok(String::new());
        };
        let value = if resolved {
            to_scheme(&mut self.vm.core, args.get(1).unwrap_or(&Value::Void))
        } else {
            let quit = self.vm.core.symbol("quit");
            self.vm.core.alloc(Object::Escape(quit, Scheme::Void))
        };
        let ran = self
            .guarded(editor, |vm| vm.resume(&fiber, value))
            .map_err(|report| eval_error(&report, false))?;
        match (ran, then) {
            // It waits again, and what is to follow waits with it.
            (Ran::Waiting(next), then) => {
                if let Some(waiting) = self.waiting.borrow_mut().get_mut(&next) {
                    waiting.then = then;
                }
                Ok(String::new())
            }
            (Ran::Done(_), Some(rest)) => self
                .eval_rest(editor, &rest.source, &rest.name, rest.carried)
                .map(|value| self.printed(value))
                .map_err(|report| eval_error(&report, false)),
            (Ran::Done(value), None) => Ok(self.printed(value)),
            (Ran::Abandoned, _) => Ok(String::new()),
        }
    }
}

/// The primitives that a program may call while the current buffer is a
/// secret one: those that leave the buffer, and those that say what the
/// buffer is and nothing of what is in it. A primitive that is not here
/// is refused there, so that one that is added later is safe without
/// being thought of.
const PROGRAM_MAY_IN_SECRET: [&str; 22] = [
    "%set-buffer",
    "switch-to-buffer",
    "kill-buffer",
    "buffer-name",
    "buffer-list",
    "buffer-file-name",
    "buffer-modified?",
    "buffer-read-only?",
    "buffer-tick",
    "major-mode",
    "option",
    "%message",
    "selected-window",
    "window-list",
    "window-buffer",
    "select-window",
    "working-directory",
    "expand-file-name",
    "abbreviate-file-name",
    "file-exists?",
    "file-remote?",
    "command-names",
];

/// The day of a date, counted from 1970-01-01: the days of the
/// proleptic Gregorian calendar, before that day negative.
pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The year, month and day of a day counted from 1970-01-01.
pub(crate) fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// The day of the week of a day counted from 1970-01-01, as ISO numbers
/// them: 1 for Monday to 7 for Sunday. 1970-01-01 was a Thursday.
pub(crate) fn weekday(days: i64) -> i64 {
    (days + 3).rem_euclid(7) + 1
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn int_arg(args: &[Scheme], index: usize, name: &str) -> Result<i64, Error> {
    match args.get(index) {
        Some(Scheme::Int(value)) => Ok(*value),
        _ => Err(Error::new(format!(
            "{name}: argument {} must be an integer",
            index + 1
        ))),
    }
}

/// Dates as numbers of days, for Org and whatever else counts days.
fn define_dates(core: &mut Core) {
    core.define_native(
        "current-date",
        0,
        Some(0),
        "(current-date) The local date and time now: a list of the year, the month, the day, the hour, the minute, and the day counted from 1970-01-01 as date->day counts it.",
        |core, _| {
            let now = jiff::ZonedDateTime::now();
            let day = days_from_civil(
                i64::from(now.year()),
                i64::from(now.month()),
                i64::from(now.day()),
            );
            let parts = [
                i64::from(now.year()),
                i64::from(now.month()),
                i64::from(now.day()),
                i64::from(now.hour()),
                i64::from(now.minute()),
                day,
            ];
            Ok(core.list(&parts.map(Scheme::Int)))
        },
    );
    core.define_native(
        "date->day",
        3,
        Some(3),
        "(date->day year month day) The day of a date, counted from 1970-01-01, which is day 0. A month or a day out of its range counts on into the next, or back: (date->day 2026 13 1) is the day of 2027-01-01 and (date->day 2026 3 0) that of the last day of February.",
        |_, args| {
            let (year, month, day) = (
                int_arg(args, 0, "date->day")?,
                int_arg(args, 1, "date->day")?,
                int_arg(args, 2, "date->day")?,
            );
            let year = year + (month - 1).div_euclid(12);
            let month = (month - 1).rem_euclid(12) + 1;
            Ok(Scheme::Int(days_from_civil(year, month, 1) + day - 1))
        },
    );
    core.define_native(
        "day->date",
        1,
        Some(1),
        "(day->date day) The date of a day counted from 1970-01-01: a list of the year, the month, the day of the month, and the day of the week from 1 for Monday to 7 for Sunday.",
        |core, args| {
            let days = int_arg(args, 0, "day->date")?;
            let (year, month, day) = civil_from_days(days);
            let parts = [year, month, day, weekday(days)];
            Ok(core.list(&parts.map(Scheme::Int)))
        },
    );
    core.define_native(
        "days-in-month",
        2,
        Some(2),
        "(days-in-month year month) How many days a month of a year has.",
        |_, args| {
            let (year, month) = (
                int_arg(args, 0, "days-in-month")?,
                int_arg(args, 1, "days-in-month")?,
            );
            if !(1..=12).contains(&month) {
                return Err(Error::new("days-in-month: a month is from 1 to 12"));
            }
            Ok(Scheme::Int(days_in_month(year, month)))
        },
    );
    core.define_native(
        "format-day",
        2,
        Some(2),
        "(format-day day format) A day counted from 1970-01-01, written as the strftime directives in format say: (format-day (date->day 2026 11 28) \"%Y-%m-%d %a\") is \"2026-11-28 Sat\". Names of days and months are in English.",
        |core, args| {
            let days = int_arg(args, 0, "format-day")?;
            let Some(format) = core.as_str(args[1]) else {
                return Err(Error::new("format-day: the format must be a string"));
            };
            let (year, month, day) = civil_from_days(days);
            let date = i16::try_from(year)
                .ok()
                .and_then(|year| {
                    jiff::civil::Date::new(year, month as i8, day as i8).ok()
                })
                .ok_or_else(|| Error::new("format-day: the day is out of range"))?;
            let formatted = jiff::fmt::strtime::format(format, date)
                .map_err(|error| Error::new(format!("format-day: {error}")))?;
            Ok(core.string(formatted))
        },
    );
    core.define_native(
        "parse-time",
        1,
        Some(1),
        "(parse-time string) The seconds since 1970 of a time written as RFC 3339 writes it, with its offset from UTC, as in \"2026-11-28T09:30:00Z\" or \"2026-11-28T10:30:00+01:00\"; or #f if the string is not such a time. format-time writes it in local time.",
        |core, args| {
            let Some(text) = core.as_str(args[0]) else {
                return Err(Error::new("parse-time: expected a string"));
            };
            Ok(match text.trim().parse::<jiff::Timestamp>() {
                Ok(time) => Scheme::Int(time.as_second()),
                Err(_) => Scheme::Bool(false),
            })
        },
    );
}

#[cfg(test)]
mod date_tests {
    use super::*;

    #[test]
    fn days_go_both_ways() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        for days in -800_000..800_000 {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        // 2026-11-28 is a Saturday.
        assert_eq!(weekday(days_from_civil(2026, 11, 28)), 6);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
    }
}
