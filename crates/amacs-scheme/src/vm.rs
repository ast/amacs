//! The virtual machine: the interpreter's state and the loop that runs
//! compiled code.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::code::{Capture, Intrinsic, Op, Proto};
use crate::codegen::{Intrinsics, generate};
use crate::compile::{Compiler, Keywords, SPECIAL_FORMS, Special};
use crate::error::{Error, Report, TraceFrame};
use crate::expand::{Macro, Names};
use crate::fiber::{Cleanup, FIBERS_MAX, Fiber, FiberState, Frame, Handler, Takes};
use crate::heap::Heap;
use crate::module::Module;
use crate::reader::read_next;
use crate::source::{Sources, Span};
use crate::symbol::Interner;
use crate::syntax::{Datum, Ident, Syntax};
use crate::value::{
    Closure, Control, ErrorObject, Handle, Native, NativeKind, Object, Symbol, Value,
};

/// The file number of code that has no source text.
pub const NO_FILE: u32 = u32::MAX;

/// A variable of the top level.
pub struct Global {
    pub name: Symbol,
    pub value: Value,
    /// Where the latest `define` of it is.
    pub defined_at: Option<Span>,
}

#[derive(Default)]
struct Roots {
    values: Vec<Option<Value>>,
    free: Vec<usize>,
}

/// A value that the program embedding the interpreter holds on to. The
/// collector leaves it alone for as long as this exists.
pub struct Rooted {
    index: usize,
    roots: Rc<RefCell<Roots>>,
}

impl Rooted {
    pub fn value(&self) -> Value {
        self.roots.borrow().values[self.index].expect("a rooted value stays until dropped")
    }
}

impl Drop for Rooted {
    fn drop(&mut self) {
        let mut roots = self.roots.borrow_mut();
        roots.values[self.index] = None;
        roots.free.push(self.index);
    }
}

impl std::fmt::Debug for Rooted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rooted({:?})", self.value())
    }
}

/// Everything about the interpreter except the code that is running: what
/// procedures written in Rust get to work with.
pub struct Core {
    pub heap: Heap,
    pub symbols: Interner,
    pub sources: Sources,
    pub globals: Vec<Global>,
    global_index: HashMap<Symbol, u32>,
    pub macros: HashMap<Symbol, Rc<Macro>>,
    pub specials: HashMap<Symbol, Special>,
    /// The modules there are, by name; see [`crate::module`].
    pub modules: HashMap<Symbol, Rc<Module>>,
    /// The module each source text is in, by its number.
    pub file_modules: HashMap<u32, Rc<Module>>,
    /// Documentation given to names that cannot carry their own: macros
    /// and variables.
    pub docs: HashMap<Symbol, String>,
    pub keywords: Keywords,
    marks: u32,
    functions: u32,
    roots: Rc<RefCell<Roots>>,
    /// What `display` and its like have written, until someone takes it.
    pub output: String,
    /// The parameters that `parameterize` has given values in the code
    /// that runs, each with the value that it had before, in the order of
    /// the giving. A parameter holds one value, which is that of the code
    /// that runs: code that stops for a time, a coroutine that yields or
    /// a command that waits, takes its values with it and the parameters
    /// have those from before again, until it goes on.
    pub(crate) bindings: Vec<(Value, Value)>,
    /// Calls a procedure of no arguments; used where a call needs a frame
    /// of its own to hang something on.
    pub(crate) call0: Handle,
    /// The same for one argument.
    pub(crate) call1: Handle,
    pub(crate) interrupt_tag: Symbol,
    /// Set from outside to stop the code that runs. The machine looks at
    /// it at every call; a procedure of the host that may take long, as
    /// arithmetic with long fractions does, looks at it too and gives up,
    /// and leaves it set for the machine to see.
    pub(crate) interrupt: Arc<AtomicBool>,
    /// For each entry of [`Intrinsic::ALL`]: the variable that holds the
    /// procedure, and the procedure. Code compiled to the instruction
    /// checks that the variable still holds it.
    intrinsics: Vec<(u32, Value)>,
    intrinsic_slots: Intrinsics,
    /// One bit for each entry of [`Intrinsic::ALL`]: whether its variable
    /// still holds the procedure.
    intact: u32,
    /// The highest number of a variable that holds such a procedure.
    intrinsic_last: u32,
}

impl Core {
    /// Gives a parameter a value for a time, as `parameterize` does.
    pub(crate) fn bind_parameter(&mut self, parameter: Value, value: Value) -> bool {
        match parameter.handle().map(|handle| self.heap.get_mut(handle)) {
            Some(Object::Parameter { value: held, .. }) => {
                let before = std::mem::replace(held, value);
                self.bindings.push((parameter, before));
                true
            }
            _ => false,
        }
    }

    /// Ends the time of the parameter that was last given a value.
    pub(crate) fn unbind_parameter(&mut self) {
        if let Some((parameter, before)) = self.bindings.pop()
            && let Some(Object::Parameter { value, .. }) =
                parameter.handle().map(|handle| self.heap.get_mut(handle))
        {
            *value = before;
        }
    }

    /// Ends the time of every parameter given a value from a place on.
    pub(crate) fn unbind_from(&mut self, base: usize) {
        while self.bindings.len() > base {
            self.unbind_parameter();
        }
    }

    /// For the parameters given values from a place on: each has the
    /// value that is kept for it, and what it had is kept. Code that
    /// stops does that with the newest first, and each parameter is as it
    /// was before the code; code that goes on, with the oldest first.
    pub(crate) fn exchange_bindings(&mut self, base: usize, newest_first: bool) {
        let Self { bindings, heap, .. } = self;
        let mut exchange = |(parameter, kept): &mut (Value, Value)| {
            if let Some(Object::Parameter { value, .. }) =
                parameter.handle().map(|handle| heap.get_mut(handle))
            {
                std::mem::swap(value, kept);
            }
        };
        let from = base.min(bindings.len());
        if newest_first {
            bindings[from..].iter_mut().rev().for_each(&mut exchange);
        } else {
            bindings[from..].iter_mut().for_each(&mut exchange);
        }
    }

    fn new() -> Self {
        let mut symbols = Interner::default();
        let mut heap = Heap::new();
        let keywords = Keywords {
            names: Names {
                ellipsis: symbols.intern("..."),
                underscore: symbols.intern("_"),
                syntax_rules: symbols.intern("syntax-rules"),
            },
            else_: symbols.intern("else"),
            arrow: symbols.intern("=>"),
            unquote: symbols.intern("unquote"),
            unquote_splicing: symbols.intern("unquote-splicing"),
            quasiquote: symbols.intern("quasiquote"),
        };
        let specials = SPECIAL_FORMS
            .iter()
            .map(|(name, special)| (symbols.intern(name), *special))
            .collect();
        let mut trampoline = |args: u16| {
            let mut code: Vec<Op> = (0..=args).map(Op::Local).collect();
            code.extend([Op::Call(args as u8), Op::Return]);
            let proto = Rc::new(Proto {
                code,
                constants: Vec::new(),
                protos: Vec::new(),
                captures: Vec::new(),
                required: args + 1,
                rest: false,
                locals: args + 1,
                name: None,
                doc: None,
                parameters: Vec::new(),
                defaults: Vec::new(),
                written: false,
                span: Span {
                    file: NO_FILE,
                    start: 0,
                    end: 0,
                },
                spans: Vec::new(),
                epoch: std::cell::Cell::new(0),
            });
            heap.alloc(Object::Closure(Closure {
                proto,
                captured: Box::new([]),
            }))
        };
        let call0 = trampoline(0);
        let call1 = trampoline(1);
        let interrupt_tag = symbols.intern("interrupt");
        Self {
            heap,
            symbols,
            sources: Sources::default(),
            globals: Vec::new(),
            global_index: HashMap::new(),
            macros: HashMap::new(),
            modules: HashMap::new(),
            file_modules: HashMap::new(),
            specials,
            docs: HashMap::new(),
            keywords,
            marks: 0,
            functions: 0,
            roots: Rc::default(),
            output: String::new(),
            bindings: Vec::new(),
            call0,
            call1,
            interrupt_tag,
            interrupt: Arc::default(),
            intrinsics: Vec::new(),
            intrinsic_slots: Intrinsics::new(),
            intact: 0,
            intrinsic_last: 0,
        }
    }

    /// The number of the top-level variable with a name, which is made if
    /// it does not exist yet. Compiled code refers to variables by number,
    /// so a new definition of a name is seen by all code that uses it.
    pub fn global_slot(&mut self, name: Symbol) -> u32 {
        *self.global_index.entry(name).or_insert_with(|| {
            self.globals.push(Global {
                name,
                value: Value::Unbound,
                defined_at: None,
            });
            self.globals.len() as u32 - 1
        })
    }

    pub(crate) fn note_definition(&mut self, slot: u32, span: Span) {
        self.globals[slot as usize].defined_at = Some(span);
    }

    pub(crate) fn fresh_mark(&mut self) -> u32 {
        self.marks += 1;
        self.marks
    }

    pub(crate) fn fresh_function(&mut self) -> u32 {
        self.functions += 1;
        self.functions
    }

    /// Gives a top-level variable a value.
    pub fn define(&mut self, name: &str, value: Value) {
        let symbol = self.symbols.intern(name);
        let slot = self.global_slot(symbol);
        self.set_global(slot, value);
    }

    /// Gives the top-level variable with a number a value. Every change of
    /// such a variable goes through here, which keeps note of whether the
    /// procedures that have instructions of their own still have their
    /// names.
    pub fn set_global(&mut self, slot: u32, value: Value) {
        self.globals[slot as usize].value = value;
        if slot <= self.intrinsic_last
            && let Some((index, _)) = self.intrinsic_slots.get(&slot)
        {
            let bit = 1 << index;
            if self.intrinsics[usize::from(*index)].1 == value {
                self.intact |= bit;
            } else {
                self.intact &= !bit;
            }
        }
    }

    /// Whether the name of a procedure with an instruction of its own
    /// still means that procedure.
    #[inline]
    fn intact(&self, kind: Intrinsic) -> bool {
        self.intact & (1 << kind as u32) != 0
    }

    /// The value of a top-level variable, if it has one.
    pub fn lookup(&self, name: Symbol) -> Option<Value> {
        let slot = *self.global_index.get(&name)?;
        Some(self.globals[slot as usize].value).filter(|value| *value != Value::Unbound)
    }

    pub fn global(&self, name: Symbol) -> Option<&Global> {
        let slot = *self.global_index.get(&name)?;
        Some(&self.globals[slot as usize]).filter(|global| global.value != Value::Unbound)
    }

    /// Defines a procedure written in Rust. `max_args` of `None` means any
    /// number.
    pub fn define_native(
        &mut self,
        name: &str,
        min_args: usize,
        max_args: Option<usize>,
        doc: &'static str,
        run: impl Fn(&mut Core, &[Value]) -> Result<Value, Error> + 'static,
    ) {
        self.define_native_kind(
            name,
            min_args,
            max_args,
            doc,
            NativeKind::Function(Box::new(run)),
        );
    }

    pub(crate) fn define_native_kind(
        &mut self,
        name: &str,
        min_args: usize,
        max_args: Option<usize>,
        doc: &'static str,
        run: NativeKind,
    ) {
        let symbol = self.symbols.intern(name);
        let native = Native {
            name: symbol,
            doc,
            min_args,
            max_args,
            run,
        };
        let value = self.alloc(Object::Native(Rc::new(native)));
        self.define(name, value);
    }

    /// Keeps a value alive for as long as the returned handle exists.
    pub fn root(&self, value: Value) -> Rooted {
        let mut roots = self.roots.borrow_mut();
        let index = match roots.free.pop() {
            Some(index) => {
                roots.values[index] = Some(value);
                index
            }
            None => {
                roots.values.push(Some(value));
                roots.values.len() - 1
            }
        };
        Rooted {
            index,
            roots: self.roots.clone(),
        }
    }

    // Making values

    pub fn alloc(&mut self, object: Object) -> Value {
        Value::Obj(self.heap.alloc(object))
    }

    pub fn string(&mut self, text: impl Into<String>) -> Value {
        self.alloc(Object::Str(text.into()))
    }

    pub fn symbol(&mut self, name: &str) -> Value {
        Value::Sym(self.symbols.intern(name))
    }

    pub fn cons(&mut self, car: Value, cdr: Value) -> Value {
        self.alloc(Object::Pair(car, cdr))
    }

    pub fn list(&mut self, items: &[Value]) -> Value {
        self.list_with_tail(items, Value::Nil)
    }

    pub fn list_with_tail(&mut self, items: &[Value], tail: Value) -> Value {
        let mut list = tail;
        for item in items.iter().rev() {
            list = self.cons(*item, list);
        }
        list
    }

    // Looking at values

    pub fn object(&self, value: Value) -> Option<&Object> {
        value.handle().map(|handle| self.heap.get(handle))
    }

    pub fn as_str(&self, value: Value) -> Option<&str> {
        match self.object(value)? {
            Object::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_pair(&self, value: Value) -> Option<(Value, Value)> {
        match self.object(value)? {
            Object::Pair(car, cdr) => Some((*car, *cdr)),
            _ => None,
        }
    }

    /// The number of elements of a list, or `None` if it does not end in
    /// the empty list (which includes going round in a circle).
    pub fn list_length(&self, mut list: Value) -> Option<usize> {
        let most = self.heap.len();
        let mut count = 0;
        while list != Value::Nil {
            list = self.as_pair(list)?.1;
            count += 1;
            if count > most {
                return None;
            }
        }
        Some(count)
    }

    /// The elements of a list, or `None` if it does not end in the empty
    /// list (which includes going round in a circle).
    pub fn list_to_vec(&self, mut list: Value) -> Option<Vec<Value>> {
        let mut items = Vec::new();
        loop {
            match list {
                Value::Nil => return Some(items),
                _ => {
                    let (car, cdr) = self.as_pair(list)?;
                    items.push(car);
                    list = cdr;
                    if items.len() > self.heap.len() {
                        return None;
                    }
                }
            }
        }
    }

    pub fn is_procedure(&self, value: Value) -> bool {
        matches!(
            self.object(value),
            Some(Object::Closure(_) | Object::Native(_) | Object::Parameter { .. })
        )
    }

    /// An error with its message and irritants as one line, where it is,
    /// and the calls that led to it.
    pub fn report(&self, error: &Error) -> Report {
        let mut message = error.message.clone();
        for irritant in &error.irritants {
            message.push(' ');
            message.push_str(&self.write(*irritant));
        }
        let first = error.trace.iter().find_map(|frame| frame.span);
        Report {
            message,
            location: error
                .span
                .or(first)
                .and_then(|span| self.sources.location(span)),
            trace: error
                .trace
                .iter()
                .map(|frame| {
                    (
                        frame.name.clone(),
                        frame.span.and_then(|span| self.sources.location(span)),
                    )
                })
                .collect(),
            escape: match error.payload.and_then(|payload| self.object(payload)) {
                Some(Object::Escape(Value::Sym(tag), _)) => {
                    Some(self.symbols.name(*tag).to_owned())
                }
                _ => None,
            },
        }
    }
}

/// What the start of a source text says of the rest of it, for a rest
/// that is run by itself, as after a form that waited.
#[derive(Debug, Clone, Copy, Default)]
pub struct Carried {
    /// The module that the text is the code of, as a `module` form said.
    pub module: Option<Symbol>,
    /// Whether names are read without regard to case, as `#!fold-case`
    /// said.
    pub fold_case: bool,
}

/// How running some code ended.
#[derive(Debug)]
pub enum Outcome {
    Done(Value),
    /// The code asked to wait for something, giving a value that says for
    /// what. [`Vm::resume`] continues it.
    Suspended {
        fiber: Rooted,
        value: Value,
    },
}

/// What a call did to the machine.
enum Flow {
    /// The value is on the stack; the running code goes on.
    Value,
    /// What runs next is not what follows the call: another call is the
    /// innermost, or another fiber runs, with its value on its stack.
    Frame,
    Suspended(Outcome),
}

pub struct Vm {
    pub core: Core,
    fiber: Fiber,
    interrupt: Arc<AtomicBool>,
    /// How many calls can be in progress at once, in one fiber.
    pub max_depth: usize,
    /// How many more calls may be made before the code is interrupted, if
    /// there is a limit. For running code that may not end.
    pub fuel: Option<u64>,
    /// The last thing raised that is no error object, and the calls that
    /// were in progress where it was raised: such a thing cannot say that
    /// itself when nobody handles it and the calls are gone.
    raised: Option<(Value, Vec<TraceFrame>)>,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

fn arity_error(
    core: &Core,
    name: Option<Symbol>,
    min: usize,
    max: Option<usize>,
    got: usize,
) -> Error {
    let name = name.map_or("a procedure", |name| core.symbols.name(name));
    let expected = match max {
        Some(max) if max == min => format!("{min}"),
        Some(max) => format!("{min} to {max}"),
        None => format!("at least {min}"),
    };
    let plural = if expected == "1" { "" } else { "s" };
    Error::new(format!(
        "{name}: expected {expected} argument{plural}, got {got}"
    ))
}

fn too_deep() -> Error {
    Error::new("too many calls are in progress at once; is a recursion missing its end?")
}

/// The sum, difference or product of two numbers of the same usual kind.
/// `None` is for everything else, which the procedure itself sees to.
#[inline(always)]
fn arithmetic(kind: Intrinsic, a: Value, b: Value) -> Option<Value> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => match kind {
            Intrinsic::Add => x.checked_add(y),
            Intrinsic::Sub => x.checked_sub(y),
            Intrinsic::Mul => x.checked_mul(y),
            _ => None,
        }
        .map(Value::Int),
        (Value::Float(x), Value::Float(y)) => match kind {
            Intrinsic::Add => Some(Value::Float(x + y)),
            Intrinsic::Sub => Some(Value::Float(x - y)),
            Intrinsic::Mul => Some(Value::Float(x * y)),
            _ => None,
        },
        _ => None,
    }
}

/// How two numbers of the same usual kind compare.
#[inline(always)]
fn comparison(kind: Intrinsic, a: Value, b: Value) -> Option<bool> {
    macro_rules! compare {
        ($x:expr, $y:expr) => {
            match kind {
                Intrinsic::Less => Some($x < $y),
                Intrinsic::Greater => Some($x > $y),
                Intrinsic::LessEqual => Some($x <= $y),
                Intrinsic::GreaterEqual => Some($x >= $y),
                Intrinsic::NumberEqual => Some($x == $y),
                _ => None,
            }
        };
    }
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => compare!(x, y),
        (Value::Float(x), Value::Float(y)) => compare!(x, y),
        _ => None,
    }
}

/// Whether two values are the same, as `eq?` and `eqv?` have it. Two
/// objects that are not one are left to `eqv?` itself, which looks at
/// numbers that are objects.
#[inline(always)]
fn same(kind: Intrinsic, a: Value, b: Value) -> Option<bool> {
    if kind == Intrinsic::Eqv && a != b && matches!((a, b), (Value::Obj(_), Value::Obj(_))) {
        return None;
    }
    Some(crate::builtins::eqv(a, b))
}

impl Core {
    /// What a procedure of one argument with an instruction of its own
    /// says about a value, where it can say it without failing.
    #[inline(always)]
    fn about(&self, kind: Intrinsic, value: Value) -> Option<Value> {
        Some(match kind {
            Intrinsic::Car | Intrinsic::Cdr => match self.heap.get(value.handle()?) {
                Object::Pair(car, _) if kind == Intrinsic::Car => *car,
                Object::Pair(_, cdr) => *cdr,
                _ => return None,
            },
            Intrinsic::IsNull => Value::Bool(value == Value::Nil),
            Intrinsic::IsPair => Value::Bool(matches!(
                value.handle().map(|handle| self.heap.get(handle)),
                Some(Object::Pair(..))
            )),
            Intrinsic::Not => Value::Bool(value == Value::Bool(false)),
            _ => return None,
        })
    }
}

impl Vm {
    /// An interpreter with the standard procedures defined.
    pub fn new() -> Self {
        let core = Core::new();
        let mut vm = Self {
            interrupt: core.interrupt.clone(),
            core,
            fiber: Fiber::new(),
            max_depth: 200_000,
            fuel: None,
            raised: None,
        };
        crate::builtins::install(&mut vm.core);
        for (index, (_, name, count)) in Intrinsic::ALL.iter().enumerate() {
            let symbol = vm.core.symbols.intern(name);
            let slot = vm.core.global_slot(symbol);
            let original = vm.core.globals[slot as usize].value;
            vm.core.intrinsics.push((slot, original));
            vm.core.intrinsic_slots.insert(slot, (index as u8, *count));
            vm.core.intrinsic_last = vm.core.intrinsic_last.max(slot);
            vm.core.intact |= 1 << index;
        }
        if let Err(report) = vm.eval(crate::PRELUDE, "prelude.scm") {
            panic!("the prelude does not load: {report}");
        }
        vm
    }

    /// A flag that makes the running code stop when set, from any thread.
    pub fn interrupt_handle(&self) -> Arc<AtomicBool> {
        self.interrupt.clone()
    }

    /// Reads and runs every form in a text and gives the value of the last.
    pub fn eval(&mut self, source: &str, name: &str) -> Result<Outcome, Report> {
        let mut last = Ok(Outcome::Done(Value::Void));
        self.eval_each(source, name, |result, _| {
            let go_on = matches!(result, Ok(Outcome::Done(_)));
            last = result;
            go_on
        });
        last
    }

    /// Reads a text and runs its forms one by one, handing each result to
    /// `each` with where in the text the form ended; `each` says whether
    /// to go on with the next.
    pub fn eval_each(
        &mut self,
        source: &str,
        name: &str,
        each: impl FnMut(Result<Outcome, Report>, usize) -> bool,
    ) {
        self.eval_each_in(source, name, Carried::default(), each);
    }

    /// The same for a text that is the rest of one whose start has run
    /// already, as when a form of a file waited for something: its code is
    /// read and compiled as the start of the text said. Returns what the
    /// text says when its forms have run, for what may be left of it in
    /// turn.
    pub fn eval_each_in(
        &mut self,
        source: &str,
        name: &str,
        carried: Carried,
        mut each: impl FnMut(Result<Outcome, Report>, usize) -> bool,
    ) -> Carried {
        let file = self.core.sources.add(name, source);
        let module = carried.module.and_then(|name| self.core.modules.get(&name));
        if let Some(module) = module {
            self.core.file_modules.insert(file, module.clone());
        }
        let mut fold_case = carried.fold_case;
        self.eval_forms(source, file, &mut fold_case, &mut each);
        Carried {
            module: self.core.file_modules.get(&file).map(|module| module.name),
            fold_case,
        }
    }

    fn eval_forms(
        &mut self,
        source: &str,
        file: u32,
        fold_case: &mut bool,
        each: &mut impl FnMut(Result<Outcome, Report>, usize) -> bool,
    ) {
        let mut pos = 0;
        loop {
            // A form is read when the ones before it have run, so that a
            // mistake further down does not stop what comes before it.
            let next = read_next(source, file, pos, &mut self.core.symbols, fold_case);
            let form = match next {
                Ok(Some((form, after))) => {
                    pos = after;
                    form
                }
                Ok(None) => return,
                Err(error) => {
                    each(Err(self.core.report(&error)), source.len());
                    return;
                }
            };
            let result = self
                .compile(form)
                .and_then(|closure| self.start(closure, &[]))
                .map_err(|error| self.core.report(&error));
            if !each(result, pos) {
                return;
            }
        }
    }

    fn compile(&mut self, form: Syntax) -> Result<Value, Error> {
        // Code is a tree that can be some thousand levels deep, and taking
        // such a tree apart when done with it needs stack like building it.
        let proto = stacker::maybe_grow(2 * 1024 * 1024, 16 * 1024 * 1024, || {
            let lambda = Compiler::new(&mut self.core).toplevel(&form)?;
            drop(form);
            generate(&lambda, &self.core.intrinsic_slots)
        })?;
        Ok(self.core.alloc(Object::Closure(Closure {
            proto,
            captured: Box::new([]),
        })))
    }

    /// Calls a procedure.
    pub fn call(&mut self, procedure: Value, args: &[Value]) -> Result<Outcome, Report> {
        self.start(procedure, args)
            .map_err(|error| self.core.report(&error))
    }

    /// Continues code that was suspended, with the value it waited for.
    pub fn resume(&mut self, fiber: &Rooted, value: Value) -> Result<Outcome, Report> {
        let waiting =
            fiber
                .value()
                .handle()
                .and_then(|handle| match self.core.heap.get_mut(handle) {
                    Object::Fiber(fiber) if fiber.state == FiberState::Suspended => {
                        Some(std::mem::take(&mut **fiber))
                    }
                    _ => None,
                });
        let Some(mut waiting) = waiting else {
            return Err(self.core.report(&Error::new("this is not suspended code")));
        };
        // The emptied fiber left behind says that this one is used up.
        if let Some(handle) = fiber.value().handle()
            && let Object::Fiber(left) = self.core.heap.get_mut(handle)
        {
            left.state = FiberState::Done;
        }
        waiting.state = FiberState::Running;
        waiting.stack.push(value);
        // Its parameters have its values again.
        self.core.unbind_from(0);
        self.core.bindings = std::mem::take(&mut waiting.bindings);
        self.core.exchange_bindings(0, false);
        self.fiber = waiting;
        self.run().map_err(|error| self.core.report(&error))
    }

    fn start(&mut self, procedure: Value, args: &[Value]) -> Result<Outcome, Error> {
        // What code that ended badly left the parameters with.
        self.core.unbind_from(0);
        self.raised = None;
        self.fiber = Fiber::new();
        self.fiber.stack.push(procedure);
        self.fiber.stack.extend_from_slice(args);
        let flow = match self.call_value(args.len(), false) {
            Ok(flow) => flow,
            Err(error) => {
                self.throw(error)?;
                Flow::Frame
            }
        };
        match flow {
            Flow::Value => Ok(Outcome::Done(self.fiber.stack.pop().unwrap_or(Value::Void))),
            Flow::Suspended(outcome) => Ok(outcome),
            Flow::Frame => self.run(),
        }
    }

    fn run(&mut self) -> Result<Outcome, Error> {
        loop {
            match self.execute() {
                Ok(outcome) => return Ok(outcome),
                Err(error) => self.throw(error)?,
            }
        }
    }

    // Garbage collection

    fn collect(&mut self) {
        let Self {
            core,
            fiber,
            raised,
            ..
        } = self;
        let Core {
            heap,
            globals,
            roots,
            bindings,
            call0,
            call1,
            intrinsics,
            ..
        } = core;
        heap.collect(|marker| {
            fiber.mark(marker);
            if let Some((payload, _)) = raised {
                marker.value(*payload);
            }
            for (parameter, value) in bindings.iter() {
                marker.value(*parameter);
                marker.value(*value);
            }
            for global in globals.iter() {
                marker.value(global.value);
            }
            for value in roots.borrow().values.iter().flatten() {
                marker.value(*value);
            }
            marker.handle(*call0);
            marker.handle(*call1);
            for (_, original) in intrinsics.iter() {
                marker.value(*original);
            }
        });
    }

    /// Collects garbage now, whether or not it is time.
    pub fn collect_garbage(&mut self) {
        self.collect();
    }

    // Errors

    /// The calls in progress, innermost first.
    fn trace(&self) -> Vec<TraceFrame> {
        self.fiber
            .frames
            .iter()
            .rev()
            .filter(|frame| frame.proto.span.file != NO_FILE)
            .take(64)
            .map(|frame| TraceFrame {
                name: frame
                    .proto
                    .name
                    .map(|name| self.core.symbols.name(name).to_owned()),
                span: frame.proto.span_at(frame.pc.saturating_sub(1)),
            })
            .collect()
    }

    /// Hands an error to whoever in the program handles errors. Fails with
    /// the error if nobody does.
    fn throw(&mut self, error: Error) -> Result<(), Error> {
        // A procedure of the host that gave up because the code is to be
        // stopped has left the request standing: it is the interruption
        // that goes out, which no handler of errors takes, and not the
        // procedure's own word for it.
        // Nothing is collected here: what the error holds is in no place
        // that the collector knows.
        let error = match error.payload {
            None => self.interruption().unwrap_or(error),
            Some(_) => error,
        };
        let payload = match error.payload {
            Some(payload) => payload,
            None => {
                let trace = self.trace();
                self.core.alloc(Object::Error(Box::new(ErrorObject {
                    message: error.message,
                    irritants: error.irritants,
                    trace,
                    span: error.span,
                    kind: error.kind,
                })))
            }
        };
        self.raise(payload, false)
    }

    /// What an error that nobody handled is, for outside the machine.
    fn unhandled(&self, payload: Value) -> Error {
        let mut error = match self.core.object(payload) {
            Some(Object::Error(object)) => {
                let mut error = Error::new(object.message.clone());
                error.irritants.clone_from(&object.irritants);
                error.trace.clone_from(&object.trace);
                error.span = object.span;
                error
            }
            Some(Object::Escape(tag, _)) if *tag == Value::Sym(self.core.interrupt_tag) => {
                Error::new("interrupted")
            }
            Some(Object::Escape(..)) => Error::new(
                "an escape procedure was called after the call that made it had returned",
            ),
            _ => {
                let mut error =
                    Error::new(format!("uncaught exception: {}", self.core.write(payload)));
                error.trace = match &self.raised {
                    Some((raised, trace)) if *raised == payload => trace.clone(),
                    _ => self.trace(),
                };
                error
            }
        };
        error.payload = Some(payload);
        error
    }

    /// Whether a call waits for the escape with this tag, in the running
    /// fiber or in those that wait for it.
    fn awaited(&self, tag: Value) -> bool {
        let mut fiber = Some(&self.fiber);
        while let Some(this) = fiber {
            let waits = this.handlers.iter().any(|handler| {
                matches!(handler, Handler::Catch { takes: Takes::Escape(theirs), .. } if *theirs == tag)
            });
            if waits {
                return true;
            }
            fiber = this.parent.as_deref();
        }
        false
    }

    /// Finds the handler for something raised and arranges for it to be
    /// called.
    fn raise(&mut self, payload: Value, continuable: bool) -> Result<(), Error> {
        self.raise_on(payload, continuable, false)
    }

    /// The same for what is raised anew and, with `leaving`, for what is
    /// on its way out of the code already. That has been by the handlers
    /// that are called where the error is: only a call that catches it
    /// is looked for, in this fiber.
    fn raise_on(
        &mut self,
        payload: Value,
        continuable: bool,
        mut leaving: bool,
    ) -> Result<(), Error> {
        let mut continuable = continuable;
        let escape = match self.core.object(payload) {
            Some(Object::Escape(tag, _)) => Some(*tag),
            _ => None,
        };
        loop {
            // Who takes it, from the innermost out. An escape passes by
            // all but the call that it is for. An error raised by a
            // handler that is running passes by that handler and those
            // inside it.
            let handlers = &self.fiber.handlers;
            let mut found = None;
            let mut index = handlers.len();
            while index > 0 {
                index -= 1;
                match &handlers[index] {
                    Handler::Catch { takes, .. } => {
                        let taken = match (takes, escape) {
                            (Takes::Errors, None) => true,
                            (Takes::Escape(tag), Some(raised)) => *tag == raised,
                            _ => false,
                        };
                        if taken {
                            found = Some(index);
                            break;
                        }
                    }
                    Handler::Procedure(_) if escape.is_none() && !leaving => {
                        found = Some(index);
                        break;
                    }
                    Handler::Running(place) if escape.is_none() && !leaving => {
                        index = (*place).min(index);
                    }
                    _ => {}
                }
            }
            let call1 = Value::Obj(self.core.call1);
            if let Some(index) = found
                && let Handler::Procedure(handler) = handlers[index]
            {
                // It is called where the error is, with nothing left:
                // if it returns, the code that raised goes on, and what
                // `dynamic-wind` does on the way out is not done before
                // the code is in fact left.
                self.fiber.handlers.push(Handler::Running(index));
                self.fiber.stack.extend([call1, handler, payload]);
                let base = self.fiber.stack.len() - 2;
                let cleanup = if continuable {
                    Cleanup::PopHandler
                } else {
                    Cleanup::Reraise(payload)
                };
                self.push_own_frame(self.core.call1, base, cleanup);
                return Ok(());
            }
            // The code is left, as far as the call that catches, or all
            // of it. The innermost `dynamic-wind` on the way is left
            // first: its `after` is called where its body was, and then
            // what was raised goes on from there.
            let kept = found.map_or(0, |index| index + 1);
            let wind = handlers[kept..]
                .iter()
                .rposition(|handler| matches!(handler, Handler::Wind { .. }))
                .map(|index| kept + index);
            if let Some(index) = wind
                && let Handler::Wind {
                    frames,
                    slot,
                    after,
                } = handlers[index]
            {
                self.fiber.handlers.truncate(index);
                self.fiber.frames.truncate(frames);
                self.fiber.stack.truncate(slot);
                self.fiber
                    .stack
                    .extend([Value::Obj(self.core.call0), after]);
                self.push_own_frame(self.core.call0, slot + 1, Cleanup::Leave(payload));
                return Ok(());
            }
            let Some(index) = found else {
                // Nobody in this fiber: on to the one that resumed it.
                // The coroutine is ended by it, and the code that resumed
                // it cannot be gone back into: there it is raised anew, as
                // what cannot be continued from.
                if !self.end_fiber() {
                    return Err(self.unhandled(payload));
                }
                leaving = false;
                continuable = false;
                continue;
            };
            if let Handler::Catch {
                frames,
                slot,
                handler,
                ..
            } = handlers[index]
            {
                self.fiber.handlers.truncate(index);
                self.fiber.frames.truncate(frames);
                self.fiber.stack.truncate(slot);
                self.fiber.stack.extend([call1, handler, payload]);
                let base = self.fiber.stack.len() - 2;
                self.push_own_frame(self.core.call1, base, Cleanup::None);
            }
            return Ok(());
        }
    }

    /// Ends the running fiber, if it is a coroutine: the one that resumed
    /// it runs again, without the values that the coroutine gave
    /// parameters. False for the fiber that nothing resumed.
    fn end_fiber(&mut self) -> bool {
        let Some(parent) = self.fiber.parent.take() else {
            return false;
        };
        let done = std::mem::replace(&mut self.fiber, *parent);
        self.core.unbind_from(done.binding_base);
        self.retire(done, FiberState::Done);
        true
    }

    /// Puts a fiber that has stopped running back into its coroutine.
    fn retire(&mut self, mut fiber: Fiber, state: FiberState) {
        fiber.state = state;
        if state == FiberState::Done {
            fiber.stack = Vec::new();
            fiber.frames = Vec::new();
            fiber.handlers = Vec::new();
        }
        if let Some(object) = fiber.object {
            *self.core.heap.get_mut(object) = Object::Fiber(Box::new(fiber));
        }
    }

    // Calls

    /// Starts a call of a closure whose arguments are on the stack from
    /// `base`.
    fn push_frame(&mut self, closure: Handle, base: usize, cleanup: Cleanup) -> Result<(), Error> {
        if self.fiber.frames.len() >= self.max_depth {
            return Err(too_deep());
        }
        self.push_own_frame(closure, base, cleanup);
        Ok(())
    }

    /// The same for a call that the machine itself makes to deal with
    /// something raised: of a handler, or of what a `dynamic-wind` does on
    /// the way out. The limit on calls does not count it. An error that
    /// says that there are too many calls is raised at the limit, and
    /// must come to its handlers all the same; what they call is counted.
    fn push_own_frame(&mut self, closure: Handle, base: usize, cleanup: Cleanup) {
        let Object::Closure(Closure { proto, .. }) = self.core.heap.get(closure) else {
            unreachable!("only closures get frames");
        };
        let proto = proto.clone();
        self.fiber
            .stack
            .resize(base + usize::from(proto.locals), Value::Unbound);
        self.fiber.frames.push(Frame {
            closure,
            proto,
            pc: 0,
            base,
            cleanup,
        });
    }

    /// Whether nothing waits to be seen to before the next call: garbage
    /// to collect, a limit on the number of calls, a request to stop.
    #[inline]
    fn calm(&self) -> bool {
        !self.core.heap.wants_collection()
            && self.fuel.is_none()
            && !self.interrupt.load(Ordering::Relaxed)
    }

    /// Sees to what [`Vm::calm`] found. Every call comes by here, and every
    /// turn of a loop, so that code that does not end can be stopped.
    #[cold]
    fn attend(&mut self) -> Result<(), Error> {
        if self.core.heap.wants_collection() {
            self.collect();
        }
        if let Some(fuel) = &mut self.fuel {
            if *fuel == 0 {
                // Stopped once: what the code does on its way out, as the
                // afters of `dynamic-wind`, runs without a limit.
                self.interrupt.store(true, Ordering::Relaxed);
                self.fuel = None;
            } else {
                *fuel -= 1;
            }
        }
        match self.interruption() {
            Some(interrupted) => Err(interrupted),
            None => Ok(()),
        }
    }

    /// Takes the request to stop the code, if there is one: what is to be
    /// raised for it.
    fn interruption(&mut self) -> Option<Error> {
        if !self.interrupt.swap(false, Ordering::Relaxed) {
            return None;
        }
        let tag = Value::Sym(self.core.interrupt_tag);
        let mut error = Error::new("interrupted");
        error.payload = Some(self.core.alloc(Object::Escape(tag, Value::Void)));
        Some(error)
    }

    /// Calls the procedure that is on the stack under `nargs` arguments.
    /// With `tail`, a closure takes the place of the running call.
    fn call_value(&mut self, mut nargs: usize, tail: bool) -> Result<Flow, Error> {
        if !self.calm() {
            self.attend()?;
        }
        loop {
            let slot = self.fiber.stack.len() - nargs - 1;
            let callee = self.fiber.stack[slot];
            let object = callee.handle().map(|handle| self.core.heap.get(handle));
            match object {
                Some(Object::Closure(closure)) => {
                    let required = usize::from(closure.proto.required);
                    let rest = closure.proto.rest;
                    if nargs < required || (nargs > required && !rest) {
                        let max = (!rest).then_some(required);
                        return Err(arity_error(
                            &self.core,
                            closure.proto.name,
                            required,
                            max,
                            nargs,
                        ));
                    }
                    let handle = callee.handle().expect("a closure is an object");
                    if rest {
                        let extra = self.fiber.stack.split_off(slot + 1 + required);
                        let list = self.core.list(&extra);
                        self.fiber.stack.push(list);
                    }
                    let Object::Closure(closure) = self.core.heap.get(handle) else {
                        unreachable!("it was a closure a moment ago");
                    };
                    let proto = &closure.proto;
                    let stack = &mut self.fiber.stack;
                    if tail && let Some(frame) = self.fiber.frames.last_mut() {
                        // The new call's values move down over the old
                        // one's, and the frame is used again.
                        let moved = stack.len() - slot;
                        stack.copy_within(slot.., frame.base - 1);
                        stack.truncate(frame.base - 1 + moved);
                        stack.resize(frame.base + usize::from(proto.locals), Value::Unbound);
                        frame.closure = handle;
                        if !Rc::ptr_eq(&frame.proto, proto) {
                            frame.proto = proto.clone();
                        }
                        frame.pc = 0;
                    } else {
                        if self.fiber.frames.len() >= self.max_depth {
                            return Err(too_deep());
                        }
                        stack.resize(slot + 1 + usize::from(proto.locals), Value::Unbound);
                        self.fiber.frames.push(Frame {
                            closure: handle,
                            proto: proto.clone(),
                            pc: 0,
                            base: slot + 1,
                            cleanup: Cleanup::None,
                        });
                    }
                    return Ok(Flow::Frame);
                }
                Some(Object::Native(native)) => {
                    let native = native.clone();
                    if nargs < native.min_args || native.max_args.is_some_and(|max| nargs > max) {
                        return Err(arity_error(
                            &self.core,
                            Some(native.name),
                            native.min_args,
                            native.max_args,
                            nargs,
                        ));
                    }
                    match &native.run {
                        NativeKind::Function(run) => {
                            let result = run(&mut self.core, &self.fiber.stack[slot + 1..])?;
                            self.fiber.stack.truncate(slot);
                            self.fiber.stack.push(result);
                            return Ok(Flow::Value);
                        }
                        NativeKind::Control(Control::Apply) => {
                            let last = self.fiber.stack.pop().expect("apply has arguments");
                            let Some(spread) = self.core.list_to_vec(last) else {
                                return Err(Error::new("apply: the last argument must be a list")
                                    .with_irritants(vec![last]));
                            };
                            // The procedure and the arguments move down over
                            // `apply` itself, and the call starts over.
                            self.fiber.stack.remove(slot);
                            self.fiber.stack.extend(spread);
                            nargs = self.fiber.stack.len() - slot - 1;
                        }
                        NativeKind::Control(control) => return self.control(*control, slot, nargs),
                    }
                }
                Some(Object::Parameter { value, .. }) if nargs == 0 => {
                    let value = *value;
                    self.fiber.stack.truncate(slot);
                    self.fiber.stack.push(value);
                    return Ok(Flow::Value);
                }
                _ => {
                    return Err(Error::new(format!(
                        "this is not a procedure and cannot be called: {}",
                        self.core.write(callee)
                    )));
                }
            }
        }
    }

    /// Calls `procedure` through the helper of no arguments, so that the
    /// call has a frame with `cleanup` on it. The result goes to `slot`.
    fn call_guarded(
        &mut self,
        slot: usize,
        procedure: Value,
        cleanup: Cleanup,
    ) -> Result<Flow, Error> {
        self.fiber.stack.truncate(slot);
        self.fiber
            .stack
            .extend([Value::Obj(self.core.call0), procedure]);
        self.push_frame(self.core.call0, slot + 1, cleanup)?;
        Ok(Flow::Frame)
    }

    /// The procedures that change what runs next.
    fn control(&mut self, control: Control, slot: usize, nargs: usize) -> Result<Flow, Error> {
        let arg = |vm: &Self, index: usize| vm.fiber.stack[slot + 1 + index];
        match control {
            Control::Apply => unreachable!("handled by the caller"),
            Control::Eval => {
                let syntax = self.core.value_syntax(arg(self, 0))?;
                let closure = self.compile(syntax)?;
                self.fiber.stack.truncate(slot);
                self.fiber.stack.push(closure);
                self.call_value(0, false)
            }
            Control::EvalString => {
                let Some(source) = self.core.as_str(arg(self, 0)).map(str::to_owned) else {
                    return Err(Error::new("eval-string: expected a string")
                        .with_irritants(vec![arg(self, 0)]));
                };
                let name = match (nargs > 1).then(|| self.core.as_str(arg(self, 1))) {
                    Some(Some(name)) => name.to_owned(),
                    Some(None) => {
                        return Err(Error::new("eval-string: expected a string as the name")
                            .with_irritants(vec![arg(self, 1)]));
                    }
                    None => "eval-string".to_owned(),
                };
                // The forms become one `begin`, which at the top level is
                // the same as the forms one after the other.
                let file = self.core.sources.add(&name, &source);
                let begin = self.core.symbols.intern("begin");
                let whole = Span {
                    file,
                    start: 0,
                    end: source.len() as u32,
                };
                let mut forms = vec![Syntax::new(Datum::Ident(Ident::plain(begin)), whole)];
                let (mut pos, mut fold_case) = (0, false);
                while let Some((form, after)) =
                    read_next(&source, file, pos, &mut self.core.symbols, &mut fold_case)?
                {
                    forms.push(form);
                    pos = after;
                }
                let closure = self.compile(Syntax::new(Datum::List(forms), whole))?;
                self.fiber.stack.truncate(slot);
                self.fiber.stack.push(closure);
                self.call_value(0, false)
            }
            Control::Raise | Control::RaiseContinuable => {
                let payload = arg(self, 0);
                match self.core.object(payload) {
                    Some(Object::Escape(tag, _)) => {
                        // Nothing is left for an escape that no call
                        // waits for: it is an error here, where the
                        // escape procedure was called. Not one with a
                        // symbol for its tag: such are the host's, made
                        // to leave all of the code, as when the user
                        // dismisses a question that the code waits on.
                        if !matches!(tag, Value::Sym(_)) && !self.awaited(*tag) {
                            let mut error = Error::new(
                                "an escape procedure was called after the call that made it had returned",
                            );
                            // The place is that of its call, not the one
                            // in the procedure itself, where it raises.
                            error.span = self.fiber.frames.iter().rev().nth(1).and_then(|caller| {
                                caller.proto.span_at(caller.pc.saturating_sub(1))
                            });
                            return Err(error);
                        }
                    }
                    Some(Object::Error(_)) => {}
                    // What is no error has no place of its own to say
                    // where it was raised.
                    _ => self.raised = Some((payload, self.trace())),
                }
                self.fiber.stack.truncate(slot);
                self.raise(payload, control == Control::RaiseContinuable)?;
                Ok(Flow::Frame)
            }
            Control::Error => {
                let first = arg(self, 0);
                let message = match self.core.as_str(first) {
                    Some(text) => text.to_owned(),
                    None => self.core.display(first),
                };
                let irritants = self.fiber.stack[slot + 2..].to_vec();
                let trace = self.trace();
                let payload = self.core.alloc(Object::Error(Box::new(ErrorObject {
                    message,
                    irritants,
                    trace,
                    span: None,
                    kind: crate::error::ErrorKind::Other,
                })));
                self.raise(payload, false)?;
                Ok(Flow::Frame)
            }
            Control::CallWithCatch
            | Control::CallWithEscape
            | Control::CallWithWind
            | Control::WithExceptionHandler => {
                let frames = self.fiber.frames.len();
                let (handler, thunk) = match control {
                    Control::CallWithCatch => (
                        Handler::Catch {
                            frames,
                            slot,
                            handler: arg(self, 0),
                            takes: Takes::Errors,
                        },
                        arg(self, 1),
                    ),
                    Control::CallWithEscape => (
                        Handler::Catch {
                            frames,
                            slot,
                            handler: arg(self, 1),
                            takes: Takes::Escape(arg(self, 0)),
                        },
                        arg(self, 2),
                    ),
                    Control::CallWithWind => (
                        Handler::Wind {
                            frames,
                            slot,
                            after: arg(self, 0),
                        },
                        arg(self, 1),
                    ),
                    _ => (Handler::Procedure(arg(self, 0)), arg(self, 1)),
                };
                self.fiber.handlers.push(handler);
                self.call_guarded(slot, thunk, Cleanup::PopHandler)
            }
            Control::Suspend => {
                let value = arg(self, 0);
                self.fiber.stack.truncate(slot);
                self.fiber.state = FiberState::Suspended;
                // The parameters have the values from before all of this
                // code, which keeps its own for when it goes on.
                self.core.exchange_bindings(0, true);
                self.fiber.bindings = std::mem::take(&mut self.core.bindings);
                let fiber = std::mem::take(&mut self.fiber);
                let object = self.core.alloc(Object::Fiber(Box::new(fiber)));
                Ok(Flow::Suspended(Outcome::Suspended {
                    fiber: self.core.root(object),
                    value,
                }))
            }
            Control::Yield => {
                let value = if nargs > 0 { arg(self, 0) } else { Value::Void };
                let Some(parent) = self.fiber.parent.take() else {
                    return Err(Error::new("yield: no coroutine is running"));
                };
                self.fiber.stack.truncate(slot);
                let mut yielding = std::mem::replace(&mut self.fiber, *parent);
                // The values that the coroutine gave parameters are its
                // own: they go with it, and come back when it goes on.
                self.core.exchange_bindings(yielding.binding_base, true);
                yielding.bindings = self.core.bindings.split_off(yielding.binding_base);
                self.retire(yielding, FiberState::Suspended);
                self.fiber.stack.push(value);
                Ok(Flow::Frame)
            }
            Control::Resume => {
                let coroutine = arg(self, 0);
                let value = if nargs > 1 { arg(self, 1) } else { Value::Void };
                let taken =
                    coroutine
                        .handle()
                        .and_then(|handle| match self.core.heap.get_mut(handle) {
                            Object::Fiber(fiber)
                                if matches!(
                                    fiber.state,
                                    FiberState::New | FiberState::Suspended
                                ) && fiber.object == Some(handle) =>
                            {
                                let taken = std::mem::take(&mut **fiber);
                                fiber.state = FiberState::Running;
                                Some(taken)
                            }
                            _ => None,
                        });
                let Some(mut child) = taken else {
                    return Err(Error::new(
                        "coroutine-resume: expected a coroutine that is waiting",
                    )
                    .with_irritants(vec![coroutine]));
                };
                if self.fiber.depth >= FIBERS_MAX {
                    // It was taken out to run: it waits again.
                    let state = child.state;
                    self.retire(child, state);
                    return Err(Error::new(format!(
                        "coroutine-resume: more than {FIBERS_MAX} coroutines wait for each other"
                    )));
                }
                child.depth = self.fiber.depth + 1;
                self.fiber.stack.truncate(slot);
                let started = child.state == FiberState::Suspended;
                child.state = FiberState::Running;
                child.binding_base = self.core.bindings.len();
                self.core.bindings.append(&mut child.bindings);
                self.core.exchange_bindings(child.binding_base, false);
                let parent = std::mem::replace(&mut self.fiber, child);
                self.fiber.parent = Some(Box::new(parent));
                if started {
                    self.fiber.stack.push(value);
                } else {
                    // Its stack holds the call that starts it.
                    self.push_frame(self.core.call0, 1, Cleanup::None)?;
                }
                Ok(Flow::Frame)
            }
        }
    }

    /// Returns from the innermost call. Gives the outcome if that was the
    /// last one.
    fn ret(&mut self) -> Result<Option<Outcome>, Error> {
        let result = self.fiber.stack.pop().expect("a call leaves a value");
        let frame = self.fiber.frames.pop().expect("a call is in progress");
        self.fiber.stack.truncate(frame.base - 1);
        match frame.cleanup {
            Cleanup::None => {}
            Cleanup::PopHandler => {
                self.fiber.handlers.pop();
            }
            // The handler did not deal with the error by leaving, so
            // the error goes on to the handlers outside it.
            Cleanup::Reraise(payload) => {
                self.raise(payload, false)?;
                return Ok(None);
            }
            Cleanup::Leave(payload) => {
                self.raise_on(payload, false, true)?;
                return Ok(None);
            }
        }
        if !self.fiber.frames.is_empty() {
            self.fiber.stack.push(result);
            return Ok(None);
        }
        if self.end_fiber() {
            self.fiber.stack.push(result);
            Ok(None)
        } else {
            Ok(Some(Outcome::Done(result)))
        }
    }

    fn save_pc(&mut self, pc: usize) {
        self.fiber
            .frames
            .last_mut()
            .expect("a call is in progress")
            .pc = pc;
    }

    fn unbound(&mut self, pc: usize, slot: u32, what: &str) -> Error {
        self.save_pc(pc);
        let name = self
            .core
            .symbols
            .name(self.core.globals[slot as usize].name);
        Error::new(format!("{what}{name}"))
    }

    fn no_value_yet(&mut self, pc: usize) -> Error {
        self.save_pc(pc);
        Error::new("a variable is used before its definition has been reached")
    }

    /// Runs instructions until the code is done, suspends itself or fails.
    #[allow(clippy::too_many_lines)]
    fn execute(&mut self) -> Result<Outcome, Error> {
        'frame: loop {
            let Some(frame) = self.fiber.frames.last() else {
                // No call of code: the host called a procedure of the
                // machine itself, such as the one that resumes a
                // coroutine, and what that came to is the result.
                return Ok(Outcome::Done(self.fiber.stack.pop().unwrap_or(Value::Void)));
            };
            let proto = frame.proto.clone();
            let base = frame.base;
            let mut closure = frame.closure;
            let mut pc = frame.pc;
            let code = &proto.code[..];

            // Calls what the name of a procedure with an instruction of
            // its own means now, with the arguments that are on the stack.
            macro_rules! general {
                ($kind:expr) => {{
                    self.save_pc(pc);
                    match self.call_general($kind)? {
                        Flow::Value => {}
                        Flow::Frame => continue 'frame,
                        Flow::Suspended(outcome) => return Ok(outcome),
                    }
                }};
            }
            // The two values on top of the stack give way to what `$how`
            // makes of them.
            macro_rules! binary {
                ($kind:expr, $how:ident) => {{
                    let stack = &mut self.fiber.stack;
                    let top = stack.len() - 1;
                    if self.core.intact($kind)
                        && let Some(result) = $how($kind, stack[top - 1], stack[top])
                    {
                        stack[top - 1] = result.into();
                        stack.truncate(top);
                    } else {
                        general!($kind);
                    }
                }};
            }
            macro_rules! unary {
                ($kind:expr) => {{
                    let top = self.fiber.stack.len() - 1;
                    if self.core.intact($kind)
                        && let Some(result) = self.core.about($kind, self.fiber.stack[top])
                    {
                        self.fiber.stack[top] = result;
                    } else {
                        general!($kind);
                    }
                }};
            }
            // The same as a test: the values go, and the code jumps or
            // steps over the jump that follows.
            macro_rules! branch {
                ($kind:expr, $target:expr, $how:ident) => {{
                    let stack = &mut self.fiber.stack;
                    let top = stack.len() - 1;
                    if self.core.intact($kind)
                        && let Some(result) = $how($kind, stack[top - 1], stack[top])
                    {
                        stack.truncate(top - 1);
                        pc = if result { pc + 1 } else { $target as usize };
                    } else {
                        general!($kind);
                    }
                }};
            }
            macro_rules! branch_on {
                ($kind:expr, $target:expr) => {{
                    let top = self.fiber.stack.len() - 1;
                    if self.core.intact($kind)
                        && let Some(result) = self.core.about($kind, self.fiber.stack[top])
                    {
                        self.fiber.stack.truncate(top);
                        pc = if result == Value::Bool(false) {
                            $target as usize
                        } else {
                            pc + 1
                        };
                    } else {
                        general!($kind);
                    }
                }};
            }

            loop {
                let op = code[pc];
                pc += 1;
                match op {
                    Op::Const(index) => self.fiber.stack.push(proto.constants[index as usize]),
                    Op::Nil => self.fiber.stack.push(Value::Nil),
                    Op::Void => self.fiber.stack.push(Value::Void),
                    Op::True => self.fiber.stack.push(Value::Bool(true)),
                    Op::False => self.fiber.stack.push(Value::Bool(false)),
                    Op::Int(value) => self.fiber.stack.push(Value::Int(i64::from(value))),
                    Op::Local(slot) => {
                        let value = self.fiber.stack[base + usize::from(slot)];
                        self.fiber.stack.push(value);
                    }
                    Op::LocalChecked(slot) => {
                        let value = self.fiber.stack[base + usize::from(slot)];
                        if value == Value::Unbound {
                            return Err(self.no_value_yet(pc));
                        }
                        self.fiber.stack.push(value);
                    }
                    Op::SetLocal(slot) => {
                        let value = self.fiber.stack.pop().expect("a value to store");
                        self.fiber.stack[base + usize::from(slot)] = value;
                    }
                    Op::MakeCell(slot) => {
                        let value = self.fiber.stack[base + usize::from(slot)];
                        self.fiber.stack[base + usize::from(slot)] =
                            self.core.alloc(Object::Cell(value));
                    }
                    Op::LocalCell(slot) => {
                        let cell = self.fiber.stack[base + usize::from(slot)];
                        let value = self.cell(cell);
                        if value == Value::Unbound {
                            return Err(self.no_value_yet(pc));
                        }
                        self.fiber.stack.push(value);
                    }
                    Op::SetLocalCell(slot) => {
                        let value = self.fiber.stack.pop().expect("a value to store");
                        let cell = self.fiber.stack[base + usize::from(slot)];
                        self.set_cell(cell, value);
                    }
                    Op::Captured(index) => {
                        let value = self.captured(closure, index);
                        self.fiber.stack.push(value);
                    }
                    Op::CapturedCell(index) => {
                        let cell = self.captured(closure, index);
                        let value = self.cell(cell);
                        if value == Value::Unbound {
                            return Err(self.no_value_yet(pc));
                        }
                        self.fiber.stack.push(value);
                    }
                    Op::SetCapturedCell(index) => {
                        let value = self.fiber.stack.pop().expect("a value to store");
                        let cell = self.captured(closure, index);
                        self.set_cell(cell, value);
                    }
                    Op::Global(slot) => {
                        let value = self.core.globals[slot as usize].value;
                        if value == Value::Unbound {
                            return Err(self.unbound(pc, slot, "unbound variable: "));
                        }
                        self.fiber.stack.push(value);
                    }
                    Op::SetGlobal(slot) => {
                        if self.core.globals[slot as usize].value == Value::Unbound {
                            return Err(self.unbound(pc, slot, "set!: there is no variable "));
                        }
                        let value = self.fiber.stack.pop().expect("a value to store");
                        self.core.set_global(slot, value);
                    }
                    Op::DefineGlobal(slot) => {
                        let value = self.fiber.stack.pop().expect("a value to store");
                        self.core.set_global(slot, value);
                    }
                    Op::Pop => {
                        self.fiber.stack.pop();
                    }
                    Op::Jump(target) => pc = target as usize,
                    Op::JumpIfFalse(target) => {
                        if self.fiber.stack.pop() == Some(Value::Bool(false)) {
                            pc = target as usize;
                        }
                    }
                    Op::JumpIfFalseElsePop(target) => {
                        if self.fiber.stack.last() == Some(&Value::Bool(false)) {
                            pc = target as usize;
                        } else {
                            self.fiber.stack.pop();
                        }
                    }
                    Op::JumpIfTrueElsePop(target) => {
                        if self.fiber.stack.last() == Some(&Value::Bool(false)) {
                            self.fiber.stack.pop();
                        } else {
                            pc = target as usize;
                        }
                    }
                    Op::Call(nargs) | Op::TailCall(nargs) => {
                        self.save_pc(pc);
                        let tail = matches!(op, Op::TailCall(_));
                        let nargs = usize::from(nargs);
                        // The usual case first: a closure that takes just
                        // these arguments, and nothing else to see to.
                        let slot = self.fiber.stack.len() - nargs - 1;
                        if let Value::Obj(handle) = self.fiber.stack[slot]
                            && let Object::Closure(callee) = self.core.heap.get(handle)
                            && usize::from(callee.proto.required) == nargs
                            && !callee.proto.rest
                            && self.calm()
                        {
                            let locals = usize::from(callee.proto.locals);
                            let stack = &mut self.fiber.stack;
                            if tail {
                                // The new call's values move down over the
                                // old one's, and the frame is used again.
                                stack.copy_within(slot.., base - 1);
                                stack.truncate(base + nargs);
                                stack.resize(base + locals, Value::Unbound);
                                let frame =
                                    self.fiber.frames.last_mut().expect("a call is in progress");
                                frame.closure = handle;
                                frame.pc = 0;
                                if Rc::ptr_eq(&proto, &callee.proto) {
                                    // The same code, as when a procedure
                                    // calls itself: only start over.
                                    closure = handle;
                                    pc = 0;
                                    continue;
                                }
                                frame.proto = callee.proto.clone();
                                continue 'frame;
                            }
                            if self.fiber.frames.len() < self.max_depth {
                                stack.resize(slot + 1 + locals, Value::Unbound);
                                self.fiber.frames.push(Frame {
                                    closure: handle,
                                    proto: callee.proto.clone(),
                                    pc: 0,
                                    base: slot + 1,
                                    cleanup: Cleanup::None,
                                });
                                continue 'frame;
                            }
                        }
                        match self.call_value(nargs, tail)? {
                            Flow::Value => {}
                            Flow::Frame => continue 'frame,
                            Flow::Suspended(outcome) => return Ok(outcome),
                        }
                    }
                    Op::TailSelf => {
                        let required = usize::from(proto.required);
                        let stack = &mut self.fiber.stack;
                        let args = stack.len() - required;
                        stack.copy_within(args.., base);
                        // The other variables are without values again, as
                        // in a call that has just begun.
                        stack.truncate(base + required);
                        stack.resize(base + usize::from(proto.locals), Value::Unbound);
                        pc = 0;
                        if !self.calm() {
                            self.save_pc(pc);
                            self.attend()?;
                        }
                    }
                    Op::Loop {
                        target,
                        first,
                        count,
                    } => {
                        let stack = &mut self.fiber.stack;
                        let values = stack.len() - usize::from(count);
                        stack.copy_within(values.., base + usize::from(first));
                        stack.truncate(values);
                        pc = target as usize;
                        if !self.calm() {
                            self.save_pc(pc);
                            self.attend()?;
                        }
                    }
                    Op::ClearLocal(slot) => {
                        self.fiber.stack[base + usize::from(slot)] = Value::Unbound;
                    }
                    Op::Return => {
                        if let [.., _, frame] = &self.fiber.frames[..]
                            && matches!(frame.cleanup, Cleanup::None)
                        {
                            let stack = &mut self.fiber.stack;
                            let result = stack.pop().expect("a call leaves a value");
                            stack.truncate(base - 1);
                            stack.push(result);
                            self.fiber.frames.pop();
                            continue 'frame;
                        }
                        self.save_pc(pc);
                        match self.ret()? {
                            Some(outcome) => return Ok(outcome),
                            None => continue 'frame,
                        }
                    }
                    Op::Add => binary!(Intrinsic::Add, arithmetic),
                    Op::Sub => binary!(Intrinsic::Sub, arithmetic),
                    Op::Mul => binary!(Intrinsic::Mul, arithmetic),
                    Op::Less => binary!(Intrinsic::Less, comparison),
                    Op::Greater => binary!(Intrinsic::Greater, comparison),
                    Op::LessEqual => binary!(Intrinsic::LessEqual, comparison),
                    Op::GreaterEqual => binary!(Intrinsic::GreaterEqual, comparison),
                    Op::NumberEqual => binary!(Intrinsic::NumberEqual, comparison),
                    Op::Eq => binary!(Intrinsic::Eq, same),
                    Op::Eqv => binary!(Intrinsic::Eqv, same),
                    Op::Cons => {
                        if self.core.intact(Intrinsic::Cons) {
                            let stack = &mut self.fiber.stack;
                            let top = stack.len() - 1;
                            stack[top - 1] =
                                self.core.alloc(Object::Pair(stack[top - 1], stack[top]));
                            stack.truncate(top);
                        } else {
                            general!(Intrinsic::Cons);
                        }
                    }
                    Op::Car => unary!(Intrinsic::Car),
                    Op::Cdr => unary!(Intrinsic::Cdr),
                    Op::IsNull => unary!(Intrinsic::IsNull),
                    Op::IsPair => unary!(Intrinsic::IsPair),
                    Op::Not => unary!(Intrinsic::Not),
                    Op::AddInt(small) => {
                        let top = self.fiber.stack.len() - 1;
                        if let Value::Int(value) = self.fiber.stack[top]
                            && let Some(sum) = value.checked_add(i64::from(small))
                            && self.core.intact(Intrinsic::Add)
                        {
                            self.fiber.stack[top] = Value::Int(sum);
                        } else {
                            self.fiber.stack.push(Value::Int(i64::from(small)));
                            general!(Intrinsic::Add);
                        }
                    }
                    Op::SubInt(small) => {
                        let top = self.fiber.stack.len() - 1;
                        if let Value::Int(value) = self.fiber.stack[top]
                            && let Some(difference) = value.checked_sub(i64::from(small))
                            && self.core.intact(Intrinsic::Sub)
                        {
                            self.fiber.stack[top] = Value::Int(difference);
                        } else {
                            self.fiber.stack.push(Value::Int(i64::from(small)));
                            general!(Intrinsic::Sub);
                        }
                    }
                    Op::JumpUnlessLess(target) => branch!(Intrinsic::Less, target, comparison),
                    Op::JumpUnlessGreater(target) => {
                        branch!(Intrinsic::Greater, target, comparison);
                    }
                    Op::JumpUnlessLessEqual(target) => {
                        branch!(Intrinsic::LessEqual, target, comparison);
                    }
                    Op::JumpUnlessGreaterEqual(target) => {
                        branch!(Intrinsic::GreaterEqual, target, comparison);
                    }
                    Op::JumpUnlessNumberEqual(target) => {
                        branch!(Intrinsic::NumberEqual, target, comparison);
                    }
                    Op::JumpUnlessEq(target) => branch!(Intrinsic::Eq, target, same),
                    Op::JumpUnlessEqv(target) => branch!(Intrinsic::Eqv, target, same),
                    Op::JumpUnlessNull(target) => branch_on!(Intrinsic::IsNull, target),
                    Op::JumpUnlessPair(target) => branch_on!(Intrinsic::IsPair, target),
                    Op::JumpUnlessNot(target) => branch_on!(Intrinsic::Not, target),
                    Op::Closure(index) => {
                        let inner = proto.protos[index as usize].clone();
                        let captured = inner
                            .captures
                            .iter()
                            .map(|capture| match capture {
                                Capture::Local(slot) => self.fiber.stack[base + usize::from(*slot)],
                                Capture::Captured(index) => self.captured(closure, *index),
                            })
                            .collect();
                        let value = self.core.alloc(Object::Closure(Closure {
                            proto: inner,
                            captured,
                        }));
                        self.fiber.stack.push(value);
                    }
                }
            }
        }
    }

    /// Calls what the name of a procedure with an instruction of its own
    /// means now, with the arguments that are on the stack.
    #[cold]
    fn call_general(&mut self, kind: Intrinsic) -> Result<Flow, Error> {
        let (_, _, count) = Intrinsic::ALL[kind as usize];
        let (slot, _) = self.core.intrinsics[kind as usize];
        let callee = self.core.globals[slot as usize].value;
        let at = self.fiber.stack.len() - count;
        self.fiber.stack.insert(at, callee);
        self.call_value(count, false)
    }

    fn captured(&self, closure: Handle, index: u16) -> Value {
        match self.core.heap.get(closure) {
            Object::Closure(closure) => closure.captured[usize::from(index)],
            _ => unreachable!("a frame's closure is a closure"),
        }
    }

    fn cell(&self, cell: Value) -> Value {
        match self.core.object(cell) {
            Some(Object::Cell(value)) => *value,
            _ => unreachable!("the compiler put a cell here"),
        }
    }

    fn set_cell(&mut self, cell: Value, value: Value) {
        match cell.handle().map(|handle| self.core.heap.get_mut(handle)) {
            Some(Object::Cell(content)) => *content = value,
            _ => unreachable!("the compiler put a cell here"),
        }
    }
}
