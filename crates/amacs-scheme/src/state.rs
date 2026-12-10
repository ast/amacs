//! The interpreter's state: everything about it except the code that is
//! running. The variables of the top level, the heap, the names, the
//! source texts, and what the compiler keeps between forms. This is what
//! procedures written in Rust get to work with.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::code::{Intrinsic, Op, Proto};
use crate::codegen::Intrinsics;
use crate::compile::{Keywords, SPECIAL_FORMS, Special};
use crate::error::{Error, Report};
use crate::expand::{Macro, Names};
use crate::heap::Heap;
use crate::module::Module;
use crate::source::{Sources, Span};
use crate::symbol::Interner;
use crate::value::{Closure, Handle, Native, NativeKind, Object, Symbol, Value};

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
pub(crate) struct Roots {
    pub(crate) values: Vec<Option<Value>>,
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
    pub(crate) roots: Rc<RefCell<Roots>>,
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
    pub(crate) intrinsics: Vec<(u32, Value)>,
    pub(crate) intrinsic_slots: Intrinsics,
    /// One bit for each entry of [`Intrinsic::ALL`]: whether its variable
    /// still holds the procedure.
    pub(crate) intact: u32,
    /// The highest number of a variable that holds such a procedure.
    pub(crate) intrinsic_last: u32,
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

    pub(crate) fn new() -> Self {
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
    pub(crate) fn intact(&self, kind: Intrinsic) -> bool {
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

impl Core {
    /// What a procedure of one argument with an instruction of its own
    /// says about a value, where it can say it without failing.
    #[inline(always)]
    pub(crate) fn about(&self, kind: Intrinsic, value: Value) -> Option<Value> {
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
