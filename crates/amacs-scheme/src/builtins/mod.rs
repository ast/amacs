//! The procedures that are written in Rust.

mod bytes;
mod data;
mod introspect;
mod json;
mod lists;
pub(crate) mod numbers;
mod ports;
mod system;
mod text;

use crate::deep;
use crate::error::Error;
use std::collections::HashSet;

use crate::state::Core;
use crate::value::{Handle, KeyRef, Object, Symbol, Value};

pub(crate) type Outcome = Result<Value, Error>;

/// See [`crate::exact_to_float`].
pub(crate) fn to_float(core: &Core, value: Value) -> Option<f64> {
    numbers::real(core, value).map(|number| number.float())
}

pub(crate) fn install(core: &mut Core) {
    numbers::install(core);
    lists::install(core);
    text::install(core);
    data::install(core);
    bytes::install(core);
    json::install(core);
    system::install(core);
    introspect::install(core);
    ports::install(core);
}

/// A string, or `#f` where there is none.
pub(crate) fn optional_string(core: &mut Core, text: Option<String>) -> Value {
    match text {
        Some(text) => core.string(text),
        None => Value::Bool(false),
    }
}

/// The error for an argument of the wrong kind.
pub(crate) fn wrong(core: &Core, who: &str, expected: &str, got: Value) -> Error {
    Error::new(format!(
        "{who}: expected {expected}, got {}",
        shown(core, got)
    ))
}

/// A value as an error message shows it: the start of it, if it is long.
/// A message is read by a person, in a line of the screen.
pub(crate) fn shown(core: &Core, value: Value) -> String {
    const MOST: usize = 300;
    let mut text = core.write(value);
    if let Some((cut, _)) = text.char_indices().nth(MOST) {
        text.truncate(cut);
        text.push_str("...");
    }
    text
}

pub(crate) fn int(core: &Core, who: &str, value: Value) -> Result<i64, Error> {
    match value {
        Value::Int(value) => Ok(value),
        Value::Float(value) if value.fract() == 0.0 && value.abs() < 9.0e15 => Ok(value as i64),
        // An integer, but one that is too large to be used here.
        _ if matches!(core.object(value), Some(Object::Exact(exact)) if exact.is_integer()) => {
            Err(wrong(core, who, "an integer of 64 bits at most", value))
        }
        // A float that is whole, as all large ones are, but which stands
        // for a number that it may not be exactly.
        Value::Float(float) if float.fract() == 0.0 => Err(wrong(
            core,
            who,
            "an exact integer, or a float that is one below 9e15",
            value,
        )),
        _ => Err(wrong(core, who, "an integer", value)),
    }
}

/// How many bytes one call may ask for at most, for what it makes of a
/// count that it is given: a number that is a mistake, as a count often
/// is, would else end the program when the memory is not there.
const ROOM: usize = 1 << 30;

/// An argument that says how many items to make, each of so many bytes.
pub(crate) fn room(core: &Core, who: &str, value: Value, each: usize) -> Result<usize, Error> {
    let count = index(core, who, value)?;
    if count.saturating_mul(each) > ROOM {
        return Err(Error::new(format!(
            "{who}: {count} are more than can be made at once"
        )));
    }
    Ok(count)
}

/// An argument that is a position or a count.
pub(crate) fn index(core: &Core, who: &str, value: Value) -> Result<usize, Error> {
    match value {
        Value::Int(value) if value >= 0 => Ok(value as usize),
        _ => Err(wrong(core, who, "a non-negative integer", value)),
    }
}

pub(crate) fn text<'a>(core: &'a Core, who: &str, value: Value) -> Result<&'a str, Error> {
    core.as_str(value)
        .ok_or_else(|| wrong(core, who, "a string", value))
}

pub(crate) fn symbol(core: &Core, who: &str, value: Value) -> Result<Symbol, Error> {
    match value {
        Value::Sym(symbol) => Ok(symbol),
        _ => Err(wrong(core, who, "a symbol", value)),
    }
}

pub(crate) fn character(core: &Core, who: &str, value: Value) -> Result<char, Error> {
    match value {
        Value::Char(c) => Ok(c),
        _ => Err(wrong(core, who, "a char", value)),
    }
}

pub(crate) fn list(core: &Core, who: &str, value: Value) -> Result<Vec<Value>, Error> {
    core.list_to_vec(value)
        .ok_or_else(|| wrong(core, who, "a list", value))
}

pub(crate) fn pair(core: &Core, who: &str, value: Value) -> Result<(Value, Value), Error> {
    core.as_pair(value)
        .ok_or_else(|| wrong(core, who, "a pair", value))
}

/// The start and end that optional arguments give for a sequence of
/// `len` items.
pub(crate) fn range(
    core: &Core,
    who: &str,
    args: &[Value],
    len: usize,
) -> Result<(usize, usize), Error> {
    let start = args.first().map_or(Ok(0), |arg| index(core, who, *arg))?;
    let end = args.get(1).map_or(Ok(len), |arg| index(core, who, *arg))?;
    if start > end || end > len {
        return Err(Error::new(format!(
            "{who}: the range {start} to {end} is not within the {len} items there are"
        )));
    }
    Ok((start, end))
}

/// The bits of a float as `eqv?` and hash tables tell floats apart: 0.0
/// and -0.0 are two, and what is not a number is one, whichever of its
/// many bit patterns it has. No program can tell those apart, and a
/// table could not find the key again that it was given.
#[inline]
pub(crate) fn float_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

/// `eqv?`: the same object, or the same number or char.
#[inline]
pub(crate) fn eqv(a: Value, b: Value) -> bool {
    match (a, b) {
        (Value::Float(a), Value::Float(b)) => float_bits(a) == float_bits(b),
        _ => a == b,
    }
}

/// `eqv?` as programs see it: also two numbers of the same value that are
/// objects of their own, as big integers, fractions and complex numbers
/// are, and two values of the host that it says are one thing.
pub(crate) fn eqv_in(core: &Core, a: Value, b: Value) -> bool {
    if eqv(a, b) {
        return true;
    }
    // Only objects are left to tell apart, and most pairs of values that
    // are asked about are not two of them.
    let (Value::Obj(_), Value::Obj(_)) = (a, b) else {
        return false;
    };
    match (core.object(a), core.object(b)) {
        (Some(Object::Exact(x)), Some(Object::Exact(y))) => numbers::same_ratio(x, y),
        (Some(Object::Complex(a, b)), Some(Object::Complex(c, d))) => {
            float_bits(*a) == float_bits(*c) && float_bits(*b) == float_bits(*d)
        }
        (Some(Object::Foreign(x)), Some(Object::Foreign(y))) => x.same(y.as_ref()),
        _ => false,
    }
}

/// `equal?`: the same structure with the same contents. It ends also for
/// data that holds itself: two such are equal if no walk through both
/// finds a difference.
pub(crate) fn equal(core: &Core, a: Value, b: Value) -> bool {
    Equal {
        core,
        steps: 0,
        met: None,
    }
    .same(a, b)
}

/// How many pairs and vectors `equal?` compares before it begins to keep
/// those that it has met. Data that does not hold itself is seldom larger,
/// and pays nothing for the data that does.
const EQUAL_UNKEPT: usize = 100_000;

struct Equal<'a> {
    core: &'a Core,
    steps: usize,
    /// The objects that were set side by side, once there have been many.
    /// Two that are met again are in a circle, and are the same as far as
    /// that walk can tell.
    met: Option<HashSet<(Handle, Handle)>>,
}

impl Equal<'_> {
    /// Whether two objects with parts were side by side before.
    fn met_before(&mut self, a: Value, b: Value) -> bool {
        self.steps += 1;
        if self.steps < EQUAL_UNKEPT {
            return false;
        }
        let (Value::Obj(a), Value::Obj(b)) = (a, b) else {
            return false;
        };
        !self.met.get_or_insert_with(HashSet::new).insert((a, b))
    }

    fn same(&mut self, mut a: Value, mut b: Value) -> bool {
        let core = self.core;
        loop {
            if eqv_in(core, a, b) {
                return true;
            }
            let (Some(left), Some(right)) = (core.object(a), core.object(b)) else {
                return false;
            };
            match (left, right) {
                (Object::Str(left), Object::Str(right)) => return left == right,
                (Object::Bytevector(left), Object::Bytevector(right)) => return left == right,
                (Object::Pair(car_a, cdr_a), Object::Pair(car_b, cdr_b)) => {
                    if self.met_before(a, b) {
                        return true;
                    }
                    if !deep(|| self.same(*car_a, *car_b)) {
                        return false;
                    }
                    a = *cdr_a;
                    b = *cdr_b;
                }
                (Object::Vector(left), Object::Vector(right)) => {
                    if self.met_before(a, b) {
                        return true;
                    }
                    return left.len() == right.len()
                        && left
                            .iter()
                            .zip(right)
                            .all(|(a, b)| deep(|| self.same(*a, *b)));
                }
                _ => return false,
            }
        }
    }
}

/// What a value is as the key of a hash table.
pub(crate) fn key(core: &Core, value: Value) -> KeyRef<'_> {
    match value {
        Value::Nil => KeyRef::Nil,
        Value::Void | Value::Unbound => KeyRef::Void,
        Value::Eof => KeyRef::Eof,
        Value::Bool(value) => KeyRef::Bool(value),
        Value::Int(value) => KeyRef::Int(value),
        Value::Float(value) => KeyRef::Float(float_bits(value)),
        Value::Char(c) => KeyRef::Char(c),
        Value::Sym(symbol) => KeyRef::Sym(symbol),
        Value::Obj(handle) => match core.heap.get(handle) {
            Object::Str(text) => KeyRef::Str(text),
            Object::Exact(value) => KeyRef::Exact(value.numer(), value.denom()),
            Object::Complex(re, im) => KeyRef::Complex(float_bits(*re), float_bits(*im)),
            _ => KeyRef::Obj(handle),
        },
    }
}
