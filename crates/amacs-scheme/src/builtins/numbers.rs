//! Numbers: exact integers of any size, exact fractions, and floats.
//!
//! An exact integer that fits in 64 bits is a [`Value::Int`]; any other
//! exact number is an [`Object::Exact`], a fraction whose denominator is 1
//! for a big integer. Results are made the smallest kind that holds them,
//! so code that stays within 64 bits never sees the other.

use std::cmp::Ordering;

use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{One, Pow, Signed, ToPrimitive, Zero};

use super::{index, int, text, wrong};
use crate::error::Error;
use crate::printer::float_string;
use crate::reader::parse_number;
use crate::syntax::Datum;
use crate::value::{Object, Value};
use crate::vm::Core;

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

    fn is_exact(&self) -> bool {
        !matches!(self, Num::Float(_))
    }

    /// The number as a fraction, if it is exact.
    fn ratio(&self) -> Option<BigRational> {
        match self {
            Num::Int(value) => Some(BigRational::from_integer(BigInt::from(*value))),
            Num::Exact(value) => Some(value.clone()),
            Num::Float(_) => None,
        }
    }

    /// The number as an exact integer, if it is one.
    fn integer(&self) -> Option<BigInt> {
        match self {
            Num::Int(value) => Some(BigInt::from(*value)),
            Num::Exact(value) if value.is_integer() => Some(value.numer().clone()),
            _ => None,
        }
    }

    fn signum(&self) -> Ordering {
        match self {
            Num::Int(value) => value.cmp(&0),
            Num::Exact(value) => value.cmp(&BigRational::zero()),
            Num::Float(value) => value.partial_cmp(&0.0).unwrap_or(Ordering::Equal),
        }
    }

    fn value(self, core: &mut Core) -> Value {
        match self {
            Num::Int(value) => Value::Int(value),
            Num::Exact(value) => exact_value(core, value),
            Num::Float(value) => Value::Float(value),
        }
    }
}

/// A fraction as the nearest float, also where its parts are too large
/// for one.
fn ratio_float(value: &BigRational) -> f64 {
    if let Some(float) = value.to_f64()
        && float.is_finite()
    {
        return float;
    }
    // Both parts too large: scale them down together.
    let (numer, denom) = (value.numer(), value.denom());
    let shift = numer.bits().max(denom.bits()).saturating_sub(1000);
    let numer = (numer >> shift).to_f64().unwrap_or(f64::NAN);
    let denom = (denom >> shift).to_f64().unwrap_or(f64::NAN);
    numer / denom
}

/// An exact number as the smallest kind of value that holds it.
pub(crate) fn exact_value(core: &mut Core, value: BigRational) -> Value {
    if value.is_integer()
        && let Some(small) = value.numer().to_i64()
    {
        return Value::Int(small);
    }
    core.alloc(Object::Exact(value))
}

fn integer_value(core: &mut Core, value: BigInt) -> Value {
    match value.to_i64() {
        Some(small) => Value::Int(small),
        None => core.alloc(Object::Exact(BigRational::from_integer(value))),
    }
}

pub(crate) fn num(core: &Core, who: &str, value: Value) -> Result<Num, Error> {
    match value {
        Value::Int(value) => Ok(Num::Int(value)),
        Value::Float(value) => Ok(Num::Float(value)),
        _ => match core.object(value) {
            Some(Object::Exact(exact)) => Ok(Num::Exact(exact.clone())),
            _ => Err(wrong(core, who, "a number", value)),
        },
    }
}

fn is_number(core: &Core, value: Value) -> bool {
    matches!(value, Value::Int(_) | Value::Float(_))
        || matches!(core.object(value), Some(Object::Exact(_)))
}

#[derive(Clone, Copy)]
enum Op {
    Add,
    Sub,
    Mul,
}

fn arithmetic(op: Op, a: &Num, b: &Num) -> Num {
    if let (Num::Int(x), Num::Int(y)) = (a, b) {
        let small = match op {
            Op::Add => x.checked_add(*y),
            Op::Sub => x.checked_sub(*y),
            Op::Mul => x.checked_mul(*y),
        };
        if let Some(result) = small {
            return Num::Int(result);
        }
    }
    match (a.ratio(), b.ratio()) {
        (Some(x), Some(y)) => Num::Exact(match op {
            Op::Add => x + y,
            Op::Sub => x - y,
            Op::Mul => x * y,
        }),
        _ => {
            let (x, y) = (a.float(), b.float());
            Num::Float(match op {
                Op::Add => x + y,
                Op::Sub => x - y,
                Op::Mul => x * y,
            })
        }
    }
}

/// Folds integers of 64 bits with an operation, as long as they all are
/// such and nothing overflows; `None` if not.
#[inline]
fn small_fold(args: &[Value], start: i64, op: Op) -> Option<i64> {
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

fn divide(a: &Num, b: &Num) -> Result<Num, Error> {
    match (a, b) {
        (Num::Int(x), Num::Int(y)) if *y != 0 && x.checked_rem(*y) == Some(0) => {
            return Ok(Num::Int(x / y));
        }
        _ => {}
    }
    match (a.ratio(), b.ratio()) {
        (Some(_), Some(y)) if y.is_zero() => Err(Error::new("/: division by zero")),
        (Some(x), Some(y)) => Ok(Num::Exact(x / y)),
        _ => Ok(Num::Float(a.float() / b.float())),
    }
}

/// How two numbers compare, exactly also between a float and an exact
/// number. `None` where one is not a number at all.
fn compare(a: &Num, b: &Num) -> Option<Ordering> {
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
            } else {
                Some(exact.ratio()?.cmp(&BigRational::from_float(*y)?))
            }
        }
        (x, y) => Some(x.ratio()?.cmp(&y.ratio()?)),
    }
}

/// A number in a radix, as text.
pub(crate) fn number_string(core: &Core, value: Value, radix: u32) -> Option<String> {
    match value {
        Value::Int(value) => Some(BigInt::from(value).to_str_radix(radix)),
        Value::Float(value) => Some(float_string(value)),
        _ => match core.object(value) {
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

/// The nearest whole number, halfway going to the even one.
fn round_ratio(value: &BigRational) -> BigInt {
    let floor = value.floor().to_integer();
    let rest = value - BigRational::from_integer(floor.clone());
    let half = BigRational::new(BigInt::one(), BigInt::from(2));
    match rest.cmp(&half) {
        Ordering::Less => floor,
        Ordering::Greater => floor + 1,
        Ordering::Equal if floor.is_even() => floor,
        Ordering::Equal => floor + 1,
    }
}

/// The simplest fraction from `low` to `high`, both positive: the one
/// with the smallest denominator, and of those the smallest numerator.
fn simplest_positive(low: &BigRational, high: &BigRational) -> BigRational {
    let floor = low.floor();
    if &floor == low {
        floor
    } else if floor < high.floor() {
        floor + BigRational::one()
    } else {
        let below = simplest_positive(&(high - &floor).recip(), &(low - &floor).recip());
        floor + below.recip()
    }
}

fn simplest_between(low: &BigRational, high: &BigRational) -> BigRational {
    if low.is_positive() {
        simplest_positive(low, high)
    } else if high.is_negative() {
        -simplest_positive(&-high, &-low)
    } else {
        BigRational::zero()
    }
}

/// An exact integer's square root and what is left, where the integer is
/// not negative.
fn integer_sqrt(value: &BigInt) -> (BigInt, BigInt) {
    let root = value.sqrt();
    let rest = value - &root * &root;
    (root, rest)
}

/// An exact square root of an exact number, where there is one.
fn exact_sqrt(value: &BigRational) -> Option<BigRational> {
    if value.is_negative() {
        return None;
    }
    let (numer, rest) = integer_sqrt(value.numer());
    let (denom, rest_denom) = integer_sqrt(value.denom());
    (rest.is_zero() && rest_denom.is_zero()).then(|| BigRational::new(numer, denom))
}

/// Integer division of exact integers, as the procedures of that name do
/// it, or `None` if they are not both integers.
fn divide_integers(a: &Num, b: &Num, floor: bool) -> Option<(BigInt, BigInt)> {
    let (x, y) = (a.integer()?, b.integer()?);
    Some(if floor {
        x.div_mod_floor(&y)
    } else {
        x.div_rem(&y)
    })
}

#[allow(clippy::too_many_lines)]
pub(super) fn install(core: &mut Core) {
    for (name, unit, op, doc) in [
        ("+", 0, Op::Add, "(+ number ...) The sum."),
        ("*", 1, Op::Mul, "(* number ...) The product."),
    ] {
        core.define_native(name, 0, None, doc, move |core, args| {
            if let Some(total) = small_fold(args, unit, op) {
                return Ok(Value::Int(total));
            }
            let mut total = Num::Int(unit);
            for arg in args {
                total = arithmetic(op, &total, &num(core, name, *arg)?);
            }
            Ok(total.value(core))
        });
    }
    core.define_native(
        "-",
        1,
        None,
        "(- number ...) The first less the others; the negation of one.",
        |core, args| {
            if let [Value::Int(first), rest @ ..] = args
                && let Some(total) = small_fold(rest, *first, Op::Sub)
                && !rest.is_empty()
            {
                return Ok(Value::Int(total));
            }
            let first = num(core, "-", args[0])?;
            if args.len() == 1 {
                return Ok(arithmetic(Op::Sub, &Num::Int(0), &first).value(core));
            }
            let mut total = first;
            for arg in &args[1..] {
                total = arithmetic(Op::Sub, &total, &num(core, "-", *arg)?);
            }
            Ok(total.value(core))
        },
    );
    core.define_native(
        "/",
        1,
        None,
        "(/ number ...) The first divided by the others. Exact numbers that do not divide evenly give a fraction, such as 1/3; with a float among them the result is a float.",
        |core, args| {
            let first = num(core, "/", args[0])?;
            if args.len() == 1 {
                return Ok(divide(&Num::Int(1), &first)?.value(core));
            }
            let mut total = first;
            for arg in &args[1..] {
                total = divide(&total, &num(core, "/", *arg)?)?;
            }
            Ok(total.value(core))
        },
    );

    type Test = fn(Ordering) -> bool;
    let comparisons: [(&str, Test, &str); 5] = [
        (
            "=",
            Ordering::is_eq,
            "(= number number ...) Whether all are equal.",
        ),
        (
            "<",
            Ordering::is_lt,
            "(< number number ...) Whether each is less than the next.",
        ),
        (
            ">",
            Ordering::is_gt,
            "(> number number ...) Whether each is greater than the next.",
        ),
        (
            "<=",
            Ordering::is_le,
            "(<= number number ...) Whether none is greater than the next.",
        ),
        (
            ">=",
            Ordering::is_ge,
            "(>= number number ...) Whether none is less than the next.",
        ),
    ];
    for (name, test, doc) in comparisons {
        core.define_native(name, 1, None, doc, move |core, args| {
            // Integers of 64 bits, the usual case, are compared as they are.
            if args.iter().all(|arg| matches!(arg, Value::Int(_))) {
                let holds = args.windows(2).all(|pair| match pair {
                    [Value::Int(a), Value::Int(b)] => test(a.cmp(b)),
                    _ => false,
                });
                return Ok(Value::Bool(holds));
            }
            let mut holds = true;
            let mut previous = num(core, name, args[0])?;
            for arg in &args[1..] {
                let next = num(core, name, *arg)?;
                holds &= compare(&previous, &next).is_some_and(test);
                previous = next;
            }
            Ok(Value::Bool(holds))
        });
    }

    // Division of integers: the quotient, or the remainder, rounded
    // towards zero or down.
    for (name, floor, remainder, doc) in [
        (
            "quotient",
            false,
            false,
            "(quotient n d) n divided by d, rounded towards zero.",
        ),
        (
            "truncate-quotient",
            false,
            false,
            "(truncate-quotient n d) n divided by d, rounded towards zero.",
        ),
        (
            "remainder",
            false,
            true,
            "(remainder n d) What is left of n after dividing by d; has the sign of n.",
        ),
        (
            "truncate-remainder",
            false,
            true,
            "(truncate-remainder n d) What is left of n after dividing by d; has the sign of n.",
        ),
        (
            "modulo",
            true,
            true,
            "(modulo n d) What is left of n after dividing by d; has the sign of d.",
        ),
        (
            "floor-remainder",
            true,
            true,
            "(floor-remainder n d) What is left of n after dividing by d; has the sign of d.",
        ),
        (
            "floor-quotient",
            true,
            false,
            "(floor-quotient n d) n divided by d, rounded down.",
        ),
    ] {
        core.define_native(name, 2, Some(2), doc, move |core, args| {
            let (a, b) = (num(core, name, args[0])?, num(core, name, args[1])?);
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
                return Ok(Value::Int(if remainder { rest } else { quotient }));
            }
            if let Some((quotient, rest)) = divide_integers(&a, &b, floor) {
                return Ok(integer_value(core, if remainder { rest } else { quotient }));
            }
            if a.float().fract() != 0.0 || b.float().fract() != 0.0 {
                return Err(wrong(
                    core,
                    name,
                    "integers",
                    if a.float().fract() != 0.0 {
                        args[0]
                    } else {
                        args[1]
                    },
                ));
            }
            let (x, y) = (a.float(), b.float());
            let quotient = if floor {
                (x / y).floor()
            } else {
                (x / y).trunc()
            };
            Ok(Value::Float(if remainder {
                x - y * quotient
            } else {
                quotient
            }))
        });
    }

    core.define_native(
        "number?",
        1,
        Some(1),
        "(number? x) Whether x is a number.",
        |core, args| Ok(Value::Bool(is_number(core, args[0]))),
    );
    core.define_native(
        "real?",
        1,
        Some(1),
        "(real? x) Whether x is a number; every number here is real.",
        |core, args| Ok(Value::Bool(is_number(core, args[0]))),
    );
    core.define_native(
        "complex?",
        1,
        Some(1),
        "(complex? x) Whether x is a number; there are no others than the real ones here.",
        |core, args| Ok(Value::Bool(is_number(core, args[0]))),
    );
    type Predicate = fn(&Num) -> bool;
    let predicates: [(&str, Predicate, &str); 7] = [
        (
            "rational?",
            |n| !matches!(n, Num::Float(f) if !f.is_finite()),
            "(rational? x) Whether x is a number that is neither infinite nor not a number.",
        ),
        (
            "integer?",
            |n| match n {
                Num::Int(_) => true,
                Num::Exact(value) => value.is_integer(),
                Num::Float(value) => value.is_finite() && value.fract() == 0.0,
            },
            "(integer? x) Whether x is a whole number.",
        ),
        (
            "exact?",
            Num::is_exact,
            "(exact? x) Whether x is exact: an integer or a fraction, not a float.",
        ),
        (
            "inexact?",
            |n| !n.is_exact(),
            "(inexact? x) Whether x is a float.",
        ),
        (
            "exact-integer?",
            |n| n.integer().is_some(),
            "(exact-integer? x) Whether x is an exact integer.",
        ),
        (
            "exact-rational?",
            Num::is_exact,
            "(exact-rational? x) Whether x is an exact integer or fraction.",
        ),
        (
            "nan?",
            |n| matches!(n, Num::Float(f) if f.is_nan()),
            "(nan? x) Whether x is the float that is not a number.",
        ),
    ];
    for (name, test, doc) in predicates {
        let strict = matches!(name, "exact?" | "inexact?" | "nan?");
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            match num(core, name, args[0]) {
                Ok(number) => Ok(Value::Bool(test(&number))),
                // Asking whether a number is exact is an error for what is
                // no number; asking whether it is an integer is not.
                Err(error) if strict => Err(error),
                Err(_) => Ok(Value::Bool(false)),
            }
        });
    }

    type Sign = fn(Ordering) -> bool;
    let signs: [(&str, Sign, &str); 3] = [
        (
            "zero?",
            Ordering::is_eq,
            "(zero? number) Whether it is zero.",
        ),
        (
            "positive?",
            Ordering::is_gt,
            "(positive? number) Whether it is greater than zero.",
        ),
        (
            "negative?",
            Ordering::is_lt,
            "(negative? number) Whether it is less than zero.",
        ),
    ];
    for (name, test, doc) in signs {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            let number = num(core, name, args[0])?;
            if matches!(number, Num::Float(f) if f.is_nan()) {
                return Ok(Value::Bool(false));
            }
            Ok(Value::Bool(test(number.signum())))
        });
    }
    for (name, test, doc) in [
        (
            "infinite?",
            f64::is_infinite as fn(f64) -> bool,
            "(infinite? number) Whether it is an infinity.",
        ),
        (
            "finite?",
            f64::is_finite,
            "(finite? number) Whether it is neither an infinity nor not a number.",
        ),
    ] {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            Ok(Value::Bool(match num(core, name, args[0])? {
                Num::Float(value) => test(value),
                _ => test(0.0),
            }))
        });
    }
    for (name, odd, doc) in [
        ("odd?", true, "(odd? integer) Whether it is odd."),
        ("even?", false, "(even? integer) Whether it is even."),
    ] {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            if let Value::Int(value) = args[0] {
                return Ok(Value::Bool((value % 2 != 0) == odd));
            }
            let number = num(core, name, args[0])?;
            let is_odd = match &number {
                Num::Float(value) if value.fract() == 0.0 => value % 2.0 != 0.0,
                other => other
                    .integer()
                    .ok_or_else(|| wrong(core, name, "an integer", args[0]))?
                    .is_odd(),
            };
            Ok(Value::Bool(is_odd == odd))
        });
    }

    core.define_native(
        "abs",
        1,
        Some(1),
        "(abs number) The number without its sign.",
        |core, args| {
            let number = num(core, "abs", args[0])?;
            Ok(match number {
                Num::Float(value) => Value::Float(value.abs()),
                exact if exact.signum() == Ordering::Less => {
                    arithmetic(Op::Sub, &Num::Int(0), &exact).value(core)
                }
                _ => args[0],
            })
        },
    );
    for (name, wanted, doc) in [
        (
            "min",
            Ordering::Less,
            "(min number ...) The smallest; a float if any is.",
        ),
        (
            "max",
            Ordering::Greater,
            "(max number ...) The largest; a float if any is.",
        ),
    ] {
        core.define_native(name, 1, None, doc, move |core, args| {
            let mut best = num(core, name, args[0])?;
            let mut inexact = !best.is_exact();
            for arg in &args[1..] {
                let next = num(core, name, *arg)?;
                inexact |= !next.is_exact();
                // Not a number wins, as it would in any comparison.
                let nan = matches!(next, Num::Float(f) if f.is_nan());
                if nan || compare(&next, &best) == Some(wanted) {
                    best = next;
                }
            }
            Ok(if inexact {
                Value::Float(best.float())
            } else {
                best.value(core)
            })
        });
    }
    for (name, doc) in [
        ("gcd", "(gcd integer ...) The greatest common divisor."),
        ("lcm", "(lcm integer ...) The least common multiple."),
    ] {
        core.define_native(name, 0, None, doc, move |core, args| {
            let mut result = if name == "gcd" {
                BigInt::zero()
            } else {
                BigInt::one()
            };
            let mut inexact = false;
            for arg in args {
                let number = num(core, name, *arg)?;
                inexact |= !number.is_exact();
                let integer = match &number {
                    Num::Float(value) if value.fract() == 0.0 => {
                        BigRational::from_float(*value).map(|value| value.to_integer())
                    }
                    other => other.integer(),
                }
                .ok_or_else(|| wrong(core, name, "an integer", *arg))?;
                result = if name == "gcd" {
                    result.gcd(&integer)
                } else {
                    result.lcm(&integer)
                };
            }
            Ok(if inexact {
                Value::Float(result.to_f64().unwrap_or(f64::INFINITY))
            } else {
                integer_value(core, result)
            })
        });
    }

    type Rounding = (fn(f64) -> f64, fn(&BigRational) -> BigInt);
    let roundings: [(&str, Rounding, &str); 4] = [
        (
            "floor",
            (f64::floor, |r| r.floor().to_integer()),
            "(floor number) The nearest whole number that is not greater.",
        ),
        (
            "ceiling",
            (f64::ceil, |r| r.ceil().to_integer()),
            "(ceiling number) The nearest whole number that is not less.",
        ),
        (
            "truncate",
            (f64::trunc, |r| r.trunc().to_integer()),
            "(truncate number) The number without its fraction.",
        ),
        (
            "round",
            (f64::round_ties_even, round_ratio),
            "(round number) The nearest whole number; halfway goes to the even one.",
        ),
    ];
    for (name, (inexact, exact), doc) in roundings {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            Ok(match num(core, name, args[0])? {
                Num::Int(_) => args[0],
                Num::Exact(value) => integer_value(core, exact(&value)),
                Num::Float(value) => Value::Float(inexact(value)),
            })
        });
    }
    for name in ["exact", "inexact->exact"] {
        core.define_native(
            name,
            1,
            Some(1),
            "(exact number) The number exactly: a float becomes the integer or fraction that it is.",
            move |core, args| match num(core, name, args[0])? {
                Num::Float(value) => match BigRational::from_float(value) {
                    Some(exact) => Ok(exact_value(core, exact)),
                    None => Err(wrong(core, name, "a finite number", args[0])),
                },
                _ => Ok(args[0]),
            },
        );
    }
    for name in ["inexact", "exact->inexact"] {
        core.define_native(
            name,
            1,
            Some(1),
            "(inexact number) The number as a float.",
            move |core, args| Ok(Value::Float(num(core, name, args[0])?.float())),
        );
    }
    for (name, top, doc) in [
        (
            "numerator",
            true,
            "(numerator number) The numerator of the number as a fraction in lowest terms.",
        ),
        (
            "denominator",
            false,
            "(denominator number) The denominator of the number as a fraction in lowest terms.",
        ),
    ] {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            let number = num(core, name, args[0])?;
            let exact = match &number {
                Num::Float(value) => BigRational::from_float(*value)
                    .ok_or_else(|| wrong(core, name, "a finite number", args[0]))?,
                other => other.ratio().expect("exact"),
            };
            let part = if top {
                exact.numer().clone()
            } else {
                exact.denom().clone()
            };
            Ok(if number.is_exact() {
                integer_value(core, part)
            } else {
                Value::Float(part.to_f64().unwrap_or(f64::INFINITY))
            })
        });
    }
    core.define_native(
        "rationalize",
        2,
        Some(2),
        "(rationalize x y) The simplest fraction that differs from x by no more than y.",
        |core, args| {
            let (x, y) = (
                num(core, "rationalize", args[0])?,
                num(core, "rationalize", args[1])?,
            );
            let inexact = !x.is_exact() || !y.is_exact();
            if inexact && (!x.float().is_finite() || !y.float().is_finite()) {
                return Ok(Value::Float(if y.float().is_infinite() {
                    if x.float().is_finite() { 0.0 } else { f64::NAN }
                } else {
                    x.float()
                }));
            }
            let exact = |n: &Num| match n {
                Num::Float(value) => BigRational::from_float(*value).unwrap_or_default(),
                other => other.ratio().expect("exact"),
            };
            let (x, y) = (exact(&x), exact(&y).abs());
            let simplest = simplest_between(&(&x - &y), &(&x + &y));
            Ok(if inexact {
                Value::Float(ratio_float(&simplest))
            } else {
                exact_value(core, simplest)
            })
        },
    );

    type Function = fn(f64) -> f64;
    let functions: [(&str, Function, &str); 6] = [
        ("exp", f64::exp, "(exp x) e to the power of x."),
        ("sin", f64::sin, "(sin x) The sine of x radians."),
        ("cos", f64::cos, "(cos x) The cosine of x radians."),
        ("tan", f64::tan, "(tan x) The tangent of x radians."),
        ("asin", f64::asin, "(asin x) The angle whose sine is x."),
        ("acos", f64::acos, "(acos x) The angle whose cosine is x."),
    ];
    for (name, function, doc) in functions {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            let number = num(core, name, args[0])?;
            // Exact zero gives exact results where they are exact.
            if number.is_exact() && number.signum() == Ordering::Equal {
                match name {
                    "exp" => return Ok(Value::Int(1)),
                    "sin" | "tan" | "asin" => return Ok(Value::Int(0)),
                    _ => {}
                }
            }
            Ok(Value::Float(function(number.float())))
        });
    }
    core.define_native(
        "log",
        1,
        Some(2),
        "(log x [base]) The logarithm of x, natural unless a base is given.",
        |core, args| {
            let number = num(core, "log", args[0])?;
            // Exact numbers too large for a float are taken apart first.
            let ln = |n: &Num| match n {
                Num::Exact(value) if !value.is_negative() && ratio_float(value).is_infinite() => {
                    let bits = value.numer().bits() as f64 - value.denom().bits() as f64;
                    ratio_float(
                        &(value
                            / BigRational::from_integer(BigInt::one() << (bits.max(0.0) as usize))),
                    )
                    .ln()
                        + bits.max(0.0) * std::f64::consts::LN_2
                }
                other => other.float().ln(),
            };
            Ok(Value::Float(match args.get(1) {
                Some(base) => ln(&number) / ln(&num(core, "log", *base)?),
                None => ln(&number),
            }))
        },
    );
    core.define_native(
        "atan",
        1,
        Some(2),
        "(atan y [x]) The angle whose tangent is y, or y/x.",
        |core, args| {
            let y = num(core, "atan", args[0])?.float();
            Ok(Value::Float(match args.get(1) {
                Some(x) => y.atan2(num(core, "atan", *x)?.float()),
                None => y.atan(),
            }))
        },
    );
    core.define_native(
        "sqrt",
        1,
        Some(1),
        "(sqrt number) The square root; exact if the number is exact and has one.",
        |core, args| {
            let number = num(core, "sqrt", args[0])?;
            if let Some(root) = number.ratio().as_ref().and_then(exact_sqrt) {
                return Ok(exact_value(core, root));
            }
            Ok(Value::Float(number.float().sqrt()))
        },
    );
    core.define_native(
        "exact-integer-sqrt",
        1,
        Some(1),
        "(exact-integer-sqrt n) Two values: the largest integer whose square is at most n, and what is left.",
        |core, args| {
            let number = num(core, "exact-integer-sqrt", args[0])?;
            let integer = number
                .integer()
                .filter(|value| !value.is_negative())
                .ok_or_else(|| wrong(core, "exact-integer-sqrt", "a non-negative integer", args[0]))?;
            let (root, rest) = integer_sqrt(&integer);
            let (root, rest) = (integer_value(core, root), integer_value(core, rest));
            Ok(core.alloc(Object::Values(vec![root, rest])))
        },
    );
    core.define_native(
        "expt",
        2,
        Some(2),
        "(expt base power) The base raised to the power; exact if the base is exact and the power an exact integer.",
        |core, args| {
            let (base, power) = (num(core, "expt", args[0])?, num(core, "expt", args[1])?);
            if let (Some(base), Some(power)) = (base.ratio(), power.integer()) {
                if power.is_zero() {
                    return Ok(Value::Int(1));
                }
                if base.is_zero() {
                    if power.is_negative() {
                        return Err(Error::new("expt: zero to a negative power"));
                    }
                    return Ok(Value::Int(0));
                }
                // A result of more than some million digits is too large
                // to be of use.
                let magnitude = power.magnitude().to_u64().unwrap_or(u64::MAX);
                let bits = base.numer().bits().max(base.denom().bits());
                if bits.saturating_mul(magnitude) <= 1 << 23 || bits <= 1 {
                    let result: BigRational = Pow::pow(&base, &power);
                    return Ok(exact_value(core, result));
                }
            }
            Ok(Value::Float(base.float().powf(power.float())))
        },
    );
    core.define_native(
        "square",
        1,
        Some(1),
        "(square number) The number times itself.",
        |core, args| {
            let number = num(core, "square", args[0])?;
            Ok(arithmetic(Op::Mul, &number, &number).value(core))
        },
    );
    core.define_native(
        "number->string",
        1,
        Some(2),
        "(number->string number [radix]) The number as text, in base ten unless a radix is given.",
        |core, args| {
            let radix = args
                .get(1)
                .map_or(Ok(10), |arg| index(core, "number->string", *arg))?;
            if !(2..=36).contains(&radix) {
                return Err(Error::new("number->string: the radix must be from 2 to 36"));
            }
            let text = number_string(core, args[0], radix as u32)
                .ok_or_else(|| wrong(core, "number->string", "a number", args[0]))?;
            Ok(core.string(text))
        },
    );
    core.define_native(
        "string->number",
        1,
        Some(2),
        "(string->number string [radix]) The number the text spells, or #f if it spells none.",
        |core, args| {
            let radix = args
                .get(1)
                .map_or(Ok(10), |arg| index(core, "string->number", *arg))?;
            if !(2..=36).contains(&radix) {
                return Err(Error::new("string->number: the radix must be from 2 to 36"));
            }
            Ok(
                match parse_number(text(core, "string->number", args[0])?, radix as u32) {
                    Some(Datum::Int(value)) => Value::Int(value),
                    Some(Datum::Float(value)) => Value::Float(value),
                    Some(Datum::Exact(value)) => exact_value(core, value),
                    _ => Value::Bool(false),
                },
            )
        },
    );
    let state = std::cell::Cell::new(0x9E37_79B9_7F4A_7C15_u64);
    core.define_native(
        "random",
        1,
        Some(1),
        "(random n) A random integer from 0 up to but not including n.",
        move |core, args| {
            let bound = int(core, "random", args[0])?;
            if bound <= 0 {
                return Err(wrong(core, "random", "a positive integer", args[0]));
            }
            // xorshift64*: plenty for an editor, useless for secrets.
            let mut x = state.get();
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            state.set(x);
            let random = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 1;
            Ok(Value::Int((random % bound as u64) as i64))
        },
    );
}
