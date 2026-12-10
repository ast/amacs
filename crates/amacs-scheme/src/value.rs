//! Values and the objects on the heap.

use std::any::Any;
use std::rc::Rc;

use indexmap::IndexMap;

use crate::code::Proto;
use crate::error::Error;
use crate::fiber::Fiber;
use crate::state::Core;

/// An interned symbol. Two symbols are the same if their numbers are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Symbol(pub(crate) u32);

/// A reference to an object on the heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Handle(pub(crate) u32);

/// A Scheme value. Small things are held directly; everything else is a
/// handle to an object that the garbage collector manages.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    /// The empty list.
    Nil,
    /// What procedures called for effect return.
    Void,
    /// A variable that has no value yet. Never seen by programs.
    Unbound,
    Eof,
    Bool(bool),
    Int(i64),
    Float(f64),
    Char(char),
    Sym(Symbol),
    Obj(Handle),
}

impl Value {
    /// Everything but `#f` counts as true.
    pub fn is_true(self) -> bool {
        self != Value::Bool(false)
    }

    pub fn handle(self) -> Option<Handle> {
        match self {
            Value::Obj(handle) => Some(handle),
            _ => None,
        }
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Value::Int(value)
    }
}

impl From<usize> for Value {
    fn from(value: usize) -> Self {
        Value::Int(value as i64)
    }
}

/// A value of the program that embeds the interpreter, such as a marker
/// of the editor.
pub trait Foreign: Any {
    /// What kind of thing it is: it is written `#<name>`, and errors call
    /// it so.
    fn type_name(&self) -> &'static str;

    fn as_any(&self) -> &dyn Any;

    /// Whether another value of the program is the same thing as this
    /// one, though it is an object of its own to the interpreter, as when
    /// the program handed the same thing over twice. Such two are `eqv?`
    /// and `equal?`; they are not `eq?`, and are two keys of a hash table.
    fn same(&self, _other: &dyn Foreign) -> bool {
        false
    }
}

/// A procedure written in Rust. It gets the interpreter's state and its
/// arguments; it cannot call back into Scheme, which keeps every call
/// stack in one place where it can be shown and suspended.
pub type NativeFn = dyn Fn(&mut Core, &[Value]) -> Result<Value, Error>;

/// What a native procedure is, besides its code.
pub struct Native {
    pub name: Symbol,
    pub doc: &'static str,
    pub min_args: usize,
    /// `None` for any number.
    pub max_args: Option<usize>,
    pub run: NativeKind,
}

/// Natives the machine carries out itself, because they change what runs
/// next rather than compute a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Apply,
    Eval,
    /// `eval-string`: read a text and run everything in it.
    EvalString,
    Raise,
    RaiseContinuable,
    /// `error`: make an error of a message and raise it.
    Error,
    Resume,
    Yield,
    /// Hand control to the program that embeds the interpreter.
    Suspend,
    CallWithCatch,
    /// Call a thunk and catch the escape with a tag.
    CallWithEscape,
    /// Call a thunk as the body of a `dynamic-wind`.
    CallWithWind,
    WithExceptionHandler,
}

pub enum NativeKind {
    Function(Box<NativeFn>),
    Control(Control),
}

/// A procedure made by `lambda`: its code and the variables it closed over.
pub struct Closure {
    pub proto: Rc<Proto>,
    pub captured: Box<[Value]>,
}

/// The key of a hash table entry. Numbers, symbols, chars, booleans and
/// strings are keys by value; every other object by identity.
#[derive(Debug, Clone, Eq)]
pub enum Key {
    Nil,
    Void,
    Eof,
    Bool(bool),
    Int(i64),
    /// The bits of a float.
    Float(u64),
    Char(char),
    Sym(Symbol),
    Str(String),
    /// Boxed, so that keys of the usual kinds stay small.
    Exact(Box<num_rational::BigRational>),
    /// The bits of the real and the imaginary part.
    Complex(u64, u64),
    Obj(Handle),
}

/// A [`Key`] that borrows its string: for looking a value up without
/// copying it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyRef<'a> {
    Nil,
    Void,
    Eof,
    Bool(bool),
    Int(i64),
    Float(u64),
    Char(char),
    Sym(Symbol),
    Str(&'a str),
    /// The top and the bottom of the fraction, which is in lowest terms.
    /// Not the fraction itself: the library compares and hashes one in
    /// steps that call themselves, more of them than there is stack for.
    Exact(&'a num_bigint::BigInt, &'a num_bigint::BigInt),
    Complex(u64, u64),
    Obj(Handle),
}

impl Key {
    pub fn borrowed(&self) -> KeyRef<'_> {
        match self {
            Key::Nil => KeyRef::Nil,
            Key::Void => KeyRef::Void,
            Key::Eof => KeyRef::Eof,
            Key::Bool(value) => KeyRef::Bool(*value),
            Key::Int(value) => KeyRef::Int(*value),
            Key::Float(bits) => KeyRef::Float(*bits),
            Key::Char(c) => KeyRef::Char(*c),
            Key::Sym(symbol) => KeyRef::Sym(*symbol),
            Key::Str(text) => KeyRef::Str(text),
            Key::Exact(value) => KeyRef::Exact(value.numer(), value.denom()),
            Key::Complex(re, im) => KeyRef::Complex(*re, *im),
            Key::Obj(handle) => KeyRef::Obj(*handle),
        }
    }
}

impl KeyRef<'_> {
    pub fn owned(self) -> Key {
        match self {
            KeyRef::Nil => Key::Nil,
            KeyRef::Void => Key::Void,
            KeyRef::Eof => Key::Eof,
            KeyRef::Bool(value) => Key::Bool(value),
            KeyRef::Int(value) => Key::Int(value),
            KeyRef::Float(bits) => Key::Float(bits),
            KeyRef::Char(c) => Key::Char(c),
            KeyRef::Sym(symbol) => Key::Sym(symbol),
            KeyRef::Str(text) => Key::Str(text.to_owned()),
            KeyRef::Exact(numer, denom) => Key::Exact(Box::new(
                num_rational::BigRational::new_raw(numer.clone(), denom.clone()),
            )),
            KeyRef::Complex(re, im) => Key::Complex(re, im),
            KeyRef::Obj(handle) => Key::Obj(handle),
        }
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.borrowed() == other.borrowed()
    }
}

// A key and what borrows it must hash alike for the lookup to find it.
impl std::hash::Hash for Key {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.borrowed().hash(state);
    }
}

impl indexmap::Equivalent<Key> for KeyRef<'_> {
    fn equivalent(&self, key: &Key) -> bool {
        *self == key.borrowed()
    }
}

/// A mutable hash table, which remembers the order things were put in.
/// Entries keep the key as it was given.
#[derive(Default)]
pub struct Table {
    pub entries: IndexMap<Key, (Value, Value)>,
}

/// Where `read` and its like take from, or `write` and its like put to.
pub struct Port {
    pub kind: PortKind,
    pub open: bool,
    /// Whether `read` takes names from it without regard to case, as
    /// after `#!fold-case` in its text.
    pub fold_case: bool,
    /// Whether the port is everybody's, as the first value of
    /// `current-input-port` is: closing it closes nothing.
    pub shared: bool,
}

pub enum PortKind {
    /// The chars of a text, from a byte offset in it on.
    TextIn { text: Rc<str>, pos: usize },
    /// What is written, kept as text.
    TextOut(String),
    /// Bytes, from an offset in them on.
    BytesIn { bytes: Rc<[u8]>, pos: usize },
    /// What is written, kept as bytes.
    BytesOut(Vec<u8>),
    /// The output that the program which embeds the interpreter takes:
    /// where `display` and its like write unless told otherwise.
    Console,
}

impl Port {
    pub fn is_input(&self) -> bool {
        matches!(
            self.kind,
            PortKind::TextIn { .. } | PortKind::BytesIn { .. }
        )
    }

    pub fn is_binary(&self) -> bool {
        matches!(self.kind, PortKind::BytesIn { .. } | PortKind::BytesOut(_))
    }
}

/// An error as a Scheme value.
pub struct ErrorObject {
    pub message: String,
    pub irritants: Vec<Value>,
    /// Where it was raised: the innermost call first.
    pub trace: Vec<crate::error::TraceFrame>,
    /// Where in the source the mistake is, when that is somewhere other
    /// than where the innermost call had got to: in code being read or
    /// compiled.
    pub span: Option<crate::source::Span>,
    pub kind: crate::error::ErrorKind,
}

/// How many bits the numerator or the denominator of an exact number has
/// at most. An operation whose result would have more is an error: a
/// loop that squares a number would else take all memory, and all time
/// before that, in steps that are not interrupted.
pub const EXACT_BITS: u64 = 1 << 20;

pub enum Object {
    Pair(Value, Value),
    Str(String),
    Vector(Vec<Value>),
    Bytevector(Vec<u8>),
    /// An exact number that is not an integer of 64 bits: a big integer,
    /// whose denominator is 1, or a fraction. Never one that would fit in
    /// [`Value::Int`]. In a box, so that every other object is not as
    /// large as the two big integers of a fraction.
    Exact(Box<num_rational::BigRational>),
    /// A complex number whose imaginary part is not zero: the real part
    /// and the imaginary part, both floats.
    Complex(f64, f64),
    Port(Box<Port>),
    Closure(Closure),
    Native(Rc<Native>),
    /// A variable that is both captured by a closure and assigned to.
    Cell(Value),
    Table(Box<Table>),
    RecordType {
        name: Symbol,
        fields: Box<[Symbol]>,
    },
    Record {
        kind: Handle,
        fields: Box<[Value]>,
    },
    /// Several values returned at once.
    Values(Vec<Value>),
    Parameter {
        value: Value,
        converter: Value,
    },
    Fiber(Box<Fiber>),
    Error(Box<ErrorObject>),
    /// What an escape procedure raises to get to where it was made: which
    /// escape it is, and the values to deliver.
    Escape(Value, Value),
    /// A value of the program that embeds the interpreter.
    Foreign(Rc<dyn Foreign>),
}

impl Object {
    /// What kind of thing this is, for error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Object::Pair(..) => "pair",
            Object::Str(_) => "string",
            Object::Vector(_) => "vector",
            Object::Bytevector(_) => "bytevector",
            Object::Exact(_) | Object::Complex(..) => "number",
            Object::Port(_) => "port",
            Object::Closure(_) | Object::Native(_) => "procedure",
            Object::Cell(_) => "cell",
            Object::Table(_) => "hash table",
            Object::RecordType { .. } => "record type",
            Object::Record { .. } => "record",
            Object::Values(_) => "multiple values",
            Object::Parameter { .. } => "parameter",
            Object::Fiber(_) => "coroutine",
            Object::Error(_) => "error",
            Object::Escape(..) => "escape",
            Object::Foreign(foreign) => foreign.type_name(),
        }
    }
}
