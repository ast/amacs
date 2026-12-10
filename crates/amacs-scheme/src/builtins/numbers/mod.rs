//! Numbers: exact integers of any size, exact fractions, floats, and
//! complex numbers.
//!
//! An exact integer that fits in 64 bits is a [`Value::Int`]; any other
//! exact number is an [`Object::Exact`], a fraction whose denominator is 1
//! for a big integer. Results are made the smallest kind that holds them,
//! so code that stays within 64 bits never sees the other.
//!
//! A complex number is an [`Object::Complex`], a real and an imaginary part
//! that are floats; there are no exact ones. A result whose imaginary part
//! is zero is a real number again.
//!
//! The parts: `ratio` is the arithmetic of fractions and the greatest
//! common divisor, on its own numbers and nothing of the interpreter;
//! `complex` the complex numbers; `roots` the roots, powers and logarithms
//! of exact numbers; `install` gives the procedures their names. Here is
//! the real number as the procedures see it, and the arithmetic of two.

mod complex;
mod install;
mod ratio;
mod roots;

use std::cmp::Ordering;
use std::sync::atomic::{self, AtomicBool};

use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{One, Pow, Signed, ToPrimitive, Zero};

use self::complex::*;
pub(crate) use self::install::install;
use self::ratio::*;
pub(crate) use self::ratio::{fraction, same_ratio};
use self::roots::*;
use super::wrong;
use crate::error::Error;
use crate::printer::{complex_string, float_string};
use crate::state::Core;
use crate::value::{EXACT_BITS, Object, Value};

#[derive(Clone)]
pub(crate) enum Num {
    Int(i64),
    /// An exact number that is not an `Int`.
    Exact(BigRational),
    Float(f64),
}

impl Num {
    pub(crate) fn float(&self) -> f64 {
        match self {
            Num::Int(value) => *value as f64,
            Num::Exact(value) => ratio_float(value),
            Num::Float(value) => *value,
        }
    }

    pub(super) fn is_exact(&self) -> bool {
        !matches!(self, Num::Float(_))
    }

    /// The number as a fraction, if it is exact.
    pub(super) fn ratio(&self) -> Option<BigRational> {
        match self {
            Num::Int(value) => Some(BigRational::from_integer(BigInt::from(*value))),
            Num::Exact(value) => Some(value.clone()),
            Num::Float(_) => None,
        }
    }

    /// The number as an exact integer, if it is one.
    pub(super) fn integer(&self) -> Option<BigInt> {
        match self {
            Num::Int(value) => Some(BigInt::from(*value)),
            Num::Exact(value) if value.is_integer() => Some(value.numer().clone()),
            _ => None,
        }
    }

    pub(super) fn signum(&self) -> Ordering {
        match self {
            Num::Int(value) => value.cmp(&0),
            // The sign of its top: the bottom is positive always.
            Num::Exact(value) => value.numer().cmp(&BigInt::zero()),
            Num::Float(value) => value.partial_cmp(&0.0).unwrap_or(Ordering::Equal),
        }
    }

    /// The number with the other sign. Of a float that is the float with
    /// its sign turned, which zero less the float is not: of zero that is
    /// zero, and not the negative one.
    pub(super) fn negated(self) -> Num {
        match self {
            Num::Int(value) => match value.checked_neg() {
                Some(negated) => Num::Int(negated),
                None => Num::Exact(BigRational::from_integer(-BigInt::from(value))),
            },
            Num::Exact(value) => Num::Exact(-value),
            Num::Float(value) => Num::Float(-value),
        }
    }

    pub(super) fn value(self, core: &mut Core) -> Value {
        match self {
            Num::Int(value) => Value::Int(value),
            Num::Exact(value) => exact_value(core, value),
            Num::Float(value) => Value::Float(value),
        }
    }
}

/// A fraction as the nearest float: an infinity or zero where it is
/// beyond what a float holds. Its parts may each be beyond that while it
/// is not, which the conversion takes care of.
pub(super) fn ratio_float(value: &BigRational) -> f64 {
    value.to_f64().unwrap_or(f64::NAN)
}

/// An exact number as the smallest kind of value that holds it.
pub(crate) fn exact_value(core: &mut Core, value: BigRational) -> Value {
    if value.is_integer()
        && let Some(small) = value.numer().to_i64()
    {
        return Value::Int(small);
    }
    core.alloc(Object::Exact(Box::new(value)))
}

pub(super) fn integer_value(core: &mut Core, value: BigInt) -> Value {
    match value.to_i64() {
        Some(small) => Value::Int(small),
        None => core.alloc(Object::Exact(Box::new(BigRational::from_integer(value)))),
    }
}

/// A real number, for a procedure that takes such; an error that names
/// the procedure for what is none.
pub(crate) fn num(core: &Core, who: &str, value: Value) -> Result<Num, Error> {
    real(core, value).ok_or_else(|| {
        let expected = if is_complex(core, value) {
            "a real number"
        } else {
            "a number"
        };
        wrong(core, who, expected, value)
    })
}

/// A real number, or `None` for what is none: for asking, where what is
/// no number is no error and no message is to be made of it.
pub(crate) fn real(core: &Core, value: Value) -> Option<Num> {
    match value {
        Value::Int(value) => Some(Num::Int(value)),
        Value::Float(value) => Some(Num::Float(value)),
        Value::Obj(_) => match core.object(value) {
            Some(Object::Exact(exact)) => Some(Num::Exact((**exact).clone())),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn is_real(core: &Core, value: Value) -> bool {
    matches!(value, Value::Int(_) | Value::Float(_))
        || matches!(core.object(value), Some(Object::Exact(_)))
}

pub(super) fn is_number(core: &Core, value: Value) -> bool {
    is_real(core, value) || is_complex(core, value)
}

#[derive(Clone, Copy)]
pub(super) enum Op {
    Add,
    Sub,
    Mul,
}

impl Op {
    pub(super) fn name(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "-",
            Op::Mul => "*",
        }
    }
}

/// An exact result, unless it is larger than exact numbers may be.
pub(super) fn sized(who: &str, value: BigRational) -> Result<Num, Error> {
    if value.numer().bits().max(value.denom().bits()) > EXACT_BITS {
        return Err(Error::new(format!(
            "{who}: the result is too large for an exact number, which has {EXACT_BITS} bits at most"
        )));
    }
    Ok(Num::Exact(value))
}

/// Both numbers as fractions, if both are exact. Asked before either is
/// made one, so that arithmetic with a float makes no big number of the
/// other operand only to throw it away.
pub(super) fn both_exact(a: &Num, b: &Num) -> Option<(BigRational, BigRational)> {
    (a.is_exact() && b.is_exact())
        .then(|| a.ratio().zip(b.ratio()))
        .flatten()
}

pub(super) fn arithmetic(op: Op, a: &Num, b: &Num, stop: &AtomicBool) -> Result<Num, Error> {
    if let (Num::Int(x), Num::Int(y)) = (a, b) {
        let small = match op {
            Op::Add => x.checked_add(*y),
            Op::Sub => x.checked_sub(*y),
            Op::Mul => x.checked_mul(*y),
        };
        if let Some(result) = small {
            return Ok(Num::Int(result));
        }
    }
    match both_exact(a, b) {
        // Integers by themselves: as fractions over one, each result
        // would be brought to lowest terms, which for a large integer
        // over one takes far longer than the arithmetic.
        Some((x, y)) if x.is_integer() && y.is_integer() => {
            let (x, y) = (x.numer(), y.numer());
            sized(
                op.name(),
                BigRational::from_integer(match op {
                    Op::Add => x + y,
                    Op::Sub => x - y,
                    Op::Mul => x * y,
                }),
            )
        }
        // An integer with a fraction: the result is in lowest terms as
        // it is, or after the integer and the bottom are.
        Some((x, y)) if x.is_integer() != y.is_integer() => sized(
            op.name(),
            match op {
                Op::Add => BigRational::new_raw(
                    x.numer() * y.denom() + y.numer() * x.denom(),
                    x.denom() * y.denom(),
                ),
                Op::Sub => BigRational::new_raw(
                    x.numer() * y.denom() - y.numer() * x.denom(),
                    x.denom() * y.denom(),
                ),
                Op::Mul => {
                    let (whole, part) = if x.is_integer() { (&x, &y) } else { (&y, &x) };
                    let common = gcd_until(whole.numer(), part.denom(), stop)?;
                    BigRational::new_raw(
                        whole.numer() / &common * part.numer(),
                        part.denom() / &common,
                    )
                }
            },
        ),
        Some((x, y)) => sized(
            op.name(),
            match op {
                Op::Add => add_ratios(&x, &y, false, stop)?,
                Op::Sub => add_ratios(&x, &y, true, stop)?,
                Op::Mul => multiply_ratios(&x, &y, stop)?,
            },
        ),
        None => {
            let (x, y) = (a.float(), b.float());
            Ok(Num::Float(match op {
                Op::Add => x + y,
                Op::Sub => x - y,
                Op::Mul => x * y,
            }))
        }
    }
}

/// A start and so many steps from it, for a list of numbers at even
/// steps: of 64 bits while that holds them, and of any kind of real number.
pub(crate) fn stepped(
    core: &mut Core,
    who: &str,
    start: Value,
    step: Value,
    index: i64,
) -> Result<Value, Error> {
    if let (Value::Int(start), Value::Int(step)) = (start, step)
        && let Some(value) = index
            .checked_mul(step)
            .and_then(|way| way.checked_add(start))
    {
        return Ok(Value::Int(value));
    }
    let (start, step) = (num(core, who, start)?, num(core, who, step)?);
    let way = arithmetic(Op::Mul, &Num::Int(index), &step, &core.interrupt)?;
    Ok(arithmetic(Op::Add, &start, &way, &core.interrupt)?.value(core))
}

/// Folds integers of 64 bits with an operation, as long as they all are
/// such and nothing overflows; `None` if not.
#[inline]
pub(super) fn small_fold(args: &[Value], start: i64, op: Op) -> Option<i64> {
    let mut total = start;
    for arg in args {
        let Value::Int(value) = arg else {
            return None;
        };
        total = match op {
            Op::Add => total.checked_add(*value),
            Op::Sub => total.checked_sub(*value),
            Op::Mul => total.checked_mul(*value),
        }?;
    }
    Some(total)
}

pub(super) fn divide(a: &Num, b: &Num, stop: &AtomicBool) -> Result<Num, Error> {
    match (a, b) {
        (Num::Int(x), Num::Int(y)) if *y != 0 && x.checked_rem(*y) == Some(0) => {
            return Ok(Num::Int(x / y));
        }
        _ => {}
    }
    // By an exact zero nothing is divided, a float neither: the zero is
    // zero and not a small number that was rounded to it, as the float
    // 0.0 may be, by which a float gives an infinity.
    if b.is_exact() && b.signum() == Ordering::Equal {
        return Err(Error::new("/: division by zero"));
    }
    match both_exact(a, b) {
        // An integer that another divides evenly, without the way through
        // a fraction, for the reason that `arithmetic` gives.
        Some((x, y)) if x.is_integer() && y.is_integer() => {
            let (quotient, rest) = x.numer().div_rem(y.numer());
            if rest.is_zero() {
                Ok(Num::Exact(BigRational::from_integer(quotient)))
            } else {
                let common = gcd_until(x.numer(), y.numer(), stop)?;
                sized("/", over(x.numer() / &common, y.numer() / &common))
            }
        }
        // A fraction by an integer, or an integer by a fraction: only
        // the two tops, or the integer and the other's top, can have a
        // common divisor.
        Some((x, y)) if y.is_integer() => {
            let common = gcd_until(x.numer(), y.numer(), stop)?;
            sized(
                "/",
                over(x.numer() / &common, x.denom() * (y.numer() / &common)),
            )
        }
        Some((x, y)) if x.is_integer() => {
            let common = gcd_until(x.numer(), y.numer(), stop)?;
            sized(
                "/",
                over(x.numer() / &common * y.denom(), y.numer() / &common),
            )
        }
        Some((x, y)) => sized("/", divide_ratios(&x, &y, stop)?),
        None => Ok(Num::Float(a.float() / b.float())),
    }
}

/// How an integer of 64 bits compares with a float that is a number and
/// finite, exactly: the float is not rounded to the integer, nor the
/// integer to a float.
pub(super) fn compare_int_float(x: i64, y: f64) -> Ordering {
    // 2 to the power of 63: every float from here on is above every integer.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if y >= LIMIT {
        Ordering::Less
    } else if y < -LIMIT {
        Ordering::Greater
    } else {
        let whole = y.trunc();
        // In the range of the integers, so the cast is exact.
        x.cmp(&(whole as i64)).then_with(|| {
            let fraction = y - whole;
            if fraction > 0.0 {
                Ordering::Less
            } else if fraction < 0.0 {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
    }
}

/// How two numbers compare, exactly also between a float and an exact
/// number. `None` where one is not a number at all.
pub(super) fn compare(a: &Num, b: &Num) -> Option<Ordering> {
    match (a, b) {
        (Num::Int(x), Num::Int(y)) => Some(x.cmp(y)),
        (Num::Float(x), Num::Float(y)) => x.partial_cmp(y),
        (Num::Float(x), exact) => compare(exact, &Num::Float(*x)).map(Ordering::reverse),
        (exact, Num::Float(y)) => {
            if y.is_nan() {
                None
            } else if y.is_infinite() {
                Some(if *y > 0.0 {
                    Ordering::Less
                } else {
                    Ordering::Greater
                })
            } else if let Num::Int(x) = exact {
                Some(compare_int_float(*x, *y))
            } else {
                Some(compare_ratios(
                    &exact.ratio()?,
                    &BigRational::from_float(*y)?,
                ))
            }
        }
        (x, y) => Some(compare_ratios(&x.ratio()?, &y.ratio()?)),
    }
}

/// A number in a radix, as text.
pub(crate) fn number_string(core: &Core, value: Value, radix: u32) -> Option<String> {
    match value {
        Value::Int(value) if radix == 10 => Some(value.to_string()),
        Value::Int(value) => Some(BigInt::from(value).to_str_radix(radix)),
        Value::Float(value) => Some(float_string(value)),
        _ => match core.object(value) {
            Some(Object::Complex(re, im)) if radix == 10 => Some(complex_string(*re, *im)),
            Some(Object::Exact(value)) if value.is_integer() => {
                Some(value.numer().to_str_radix(radix))
            }
            Some(Object::Exact(value)) => Some(format!(
                "{}/{}",
                value.numer().to_str_radix(radix),
                value.denom().to_str_radix(radix)
            )),
            _ => None,
        },
    }
}

/// Integer division of exact integers, as the procedures of that name do
/// it, or `None` if they are not both integers.
pub(super) fn divide_integers(a: &Num, b: &Num, floor: bool) -> Option<(BigInt, BigInt)> {
    let (x, y) = (a.integer()?, b.integer()?);
    Some(if floor {
        x.div_mod_floor(&y)
    } else {
        x.div_rem(&y)
    })
}

/// One whole number divided by another: the quotient, rounded down if
/// `floor` and else towards zero, and what is left over.
pub(super) fn whole_division(
    core: &mut Core,
    name: &str,
    args: &[Value],
    floor: bool,
) -> Result<(Value, Value), Error> {
    let (a, b) = (num(core, name, args[0])?, num(core, name, args[1])?);
    // Whole numbers only: an exact one is asked as it is, and not as the
    // float nearest to it, which is whole for any large one.
    for (number, arg) in [(&a, args[0]), (&b, args[1])] {
        let whole = match number {
            Num::Float(value) => value.fract() == 0.0,
            exact => exact.integer().is_some(),
        };
        if !whole {
            return Err(wrong(core, name, "integers", arg));
        }
    }
    if b.signum() == Ordering::Equal {
        return Err(Error::new(format!("{name}: division by zero")));
    }
    if let (Num::Int(x), Num::Int(y)) = (&a, &b)
        && let (Some(quotient), Some(rest)) = (x.checked_div(*y), x.checked_rem(*y))
    {
        let (quotient, rest) = if floor && rest != 0 && (rest < 0) != (*y < 0) {
            (quotient - 1, rest + y)
        } else {
            (quotient, rest)
        };
        return Ok((Value::Int(quotient), Value::Int(rest)));
    }
    if let Some((quotient, rest)) = divide_integers(&a, &b, floor) {
        return Ok((integer_value(core, quotient), integer_value(core, rest)));
    }
    // A float among them. What is left over is worked out by itself and
    // not from the quotient, which is rounded.
    let (x, y) = (a.float(), b.float());
    // An exact integer beyond the floats, with a float: there is no float
    // to say what is left over.
    if x.is_infinite() || y.is_infinite() {
        return Err(Error::new(format!(
            "{name}: an integer too large for a float cannot be divided with a float"
        )));
    }
    let rest = x % y;
    let rest = if floor && rest != 0.0 && (rest < 0.0) != (y < 0.0) {
        rest + y
    } else {
        rest
    };
    // The quotient is the dividend less what is left over, divided: that
    // is a whole number but for the rounding of floats, and is made one.
    // The quotient of the two floats would be rounded before its whole
    // part is taken, to one too many for long numbers. Where the
    // difference is beyond a float, half of it is taken and the result
    // doubled, which loses nothing.
    let whole = x - rest;
    let quotient = if whole.is_finite() {
        (whole / y).round()
    } else {
        ((x / 2.0 - rest / 2.0) / y * 2.0).round()
    };
    Ok((Value::Float(quotient), Value::Float(rest)))
}
