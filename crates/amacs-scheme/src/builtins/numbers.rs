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

use std::cmp::Ordering;
use std::sync::atomic::{self, AtomicBool};

use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{One, Pow, Signed, ToPrimitive, Zero};

use super::{index, int, text, wrong};
use crate::error::Error;
use crate::printer::{complex_string, float_string};
use crate::reader::parse_number;
use crate::state::Core;
use crate::syntax::Datum;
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
            // The sign of its top: the bottom is positive always.
            Num::Exact(value) => value.numer().cmp(&BigInt::zero()),
            Num::Float(value) => value.partial_cmp(&0.0).unwrap_or(Ordering::Equal),
        }
    }

    /// The number with the other sign. Of a float that is the float with
    /// its sign turned, which zero less the float is not: of zero that is
    /// zero, and not the negative one.
    fn negated(self) -> Num {
        match self {
            Num::Int(value) => match value.checked_neg() {
                Some(negated) => Num::Int(negated),
                None => Num::Exact(BigRational::from_integer(-BigInt::from(value))),
            },
            Num::Exact(value) => Num::Exact(-value),
            Num::Float(value) => Num::Float(-value),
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

/// A fraction as the nearest float: an infinity or zero where it is
/// beyond what a float holds. Its parts may each be beyond that while it
/// is not, which the conversion takes care of.
fn ratio_float(value: &BigRational) -> f64 {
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

fn integer_value(core: &mut Core, value: BigInt) -> Value {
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

fn is_real(core: &Core, value: Value) -> bool {
    matches!(value, Value::Int(_) | Value::Float(_))
        || matches!(core.object(value), Some(Object::Exact(_)))
}

fn is_number(core: &Core, value: Value) -> bool {
    is_real(core, value) || is_complex(core, value)
}

fn is_complex(core: &Core, value: Value) -> bool {
    matches!(value, Value::Obj(_)) && matches!(core.object(value), Some(Object::Complex(..)))
}

fn any_complex(core: &Core, args: &[Value]) -> bool {
    args.iter().any(|arg| is_complex(core, *arg))
}

/// A complex number as a value: a float if its imaginary part is zero.
fn complex_value(core: &mut Core, z: C) -> Value {
    if z.1 == 0.0 {
        Value::Float(z.0)
    } else {
        core.alloc(Object::Complex(z.0, z.1))
    }
}

/// The parts of a value that is a complex number.
fn complex_of(core: &Core, value: Value) -> Option<C> {
    match core.object(value) {
        Some(Object::Complex(re, im)) if matches!(value, Value::Obj(_)) => Some(C(*re, *im)),
        _ => None,
    }
}

/// A complex number: the real and the imaginary part.
#[derive(Clone, Copy)]
struct C(f64, f64);

impl C {
    fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }

    fn sub(self, o: C) -> C {
        C(self.0 - o.0, self.1 - o.1)
    }

    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }

    /// Division by Smith's method, with the numbers halved where a step
    /// of it is too large for a float though the result is not.
    fn div(self, o: C) -> C {
        let result = self.smith(o);
        let finite = |z: C| z.0.is_finite() && z.1.is_finite();
        if !finite(result) && finite(self) && finite(o) && (o.0 != 0.0 || o.1 != 0.0) {
            return self.scale(0.5).smith(o.scale(0.5));
        }
        result
    }

    fn smith(self, o: C) -> C {
        if o.0.abs() >= o.1.abs() {
            let r = o.1 / o.0;
            let d = o.0 + o.1 * r;
            C((self.0 + self.1 * r) / d, (self.1 - self.0 * r) / d)
        } else {
            let r = o.0 / o.1;
            let d = o.0 * r + o.1;
            C((self.0 * r + self.1) / d, (self.1 * r - self.0) / d)
        }
    }

    fn scale(self, k: f64) -> C {
        C(self.0 * k, self.1 * k)
    }

    fn magnitude(self) -> f64 {
        self.0.hypot(self.1)
    }

    fn angle(self) -> f64 {
        self.1.atan2(self.0)
    }

    fn exp(self) -> C {
        let m = self.0.exp();
        C(m * self.1.cos(), m * self.1.sin())
    }

    fn ln(self) -> C {
        C(self.magnitude().ln(), self.angle())
    }

    fn sqrt(self) -> C {
        let (a, b) = (self.0, self.1);
        if a == 0.0 && b == 0.0 {
            return C(0.0, b);
        }
        // An infinite imaginary part takes the root out along the
        // diagonal, whatever the real part is.
        if b.is_infinite() {
            return C(f64::INFINITY, b);
        }
        let m = self.magnitude();
        if (m + a.abs()).is_infinite() && a.is_finite() && b.is_finite() {
            // The root of a quarter of it, doubled: the distance from
            // zero is too large for a float, and that of the root is not.
            return self.scale(0.25).sqrt().scale(2.0);
        }
        if a >= 0.0 {
            let re = ((m + a) / 2.0).sqrt();
            C(re, b / (2.0 * re))
        } else {
            let im = ((m - a) / 2.0).sqrt();
            C(
                b.abs() / (2.0 * im),
                im.copysign(if b == 0.0 { 1.0 } else { b }),
            )
        }
    }

    fn sin(self) -> C {
        C(self.0.sin() * self.1.cosh(), self.0.cos() * self.1.sinh())
    }

    fn cos(self) -> C {
        C(self.0.cos() * self.1.cosh(), -self.0.sin() * self.1.sinh())
    }

    /// The tangent, by way of the hyperbolic tangent of the number times
    /// i, which comes to 1 for a large imaginary part where the sine and
    /// the cosine both go beyond what a float holds.
    fn tan(self) -> C {
        // tanh(a + bi) = (tanh a + i tan b) / (1 + i tanh a tan b), and
        // tan z = -i tanh(iz), where iz = -im + i re.
        let (t, tangent) = ((-self.1).tanh(), self.0.tan());
        let C(re, im) = C(t, tangent).div(C(1.0, t * tangent));
        C(im, -re)
    }

    fn i_times(self) -> C {
        C(-self.1, self.0)
    }

    fn conjugate(self) -> C {
        C(self.0, -self.1)
    }

    /// The roots of one less the number and of one more than it, which
    /// the inverse sine and cosine are made of. The square of the number
    /// is never taken: it is beyond a float for a large number, and
    /// nothing beside the one for a small.
    fn roots_about_one(self) -> (C, C) {
        let one = C(1.0, 0.0);
        (one.sub(self).sqrt(), one.add(self).sqrt())
    }

    // The three that follow are Kahan's, from "Branch cuts for complex
    // elementary functions" (1987).

    fn asin(self) -> C {
        let (less, more) = self.roots_about_one();
        C(
            self.0.atan2(less.mul(more).0),
            less.conjugate().mul(more).1.asinh(),
        )
    }

    fn acos(self) -> C {
        let (less, more) = self.roots_about_one();
        C(
            2.0 * less.0.atan2(more.0),
            more.conjugate().mul(less).1.asinh(),
        )
    }

    fn atan(self) -> C {
        // -i atanh(iz), and of w = x + iy the inverse hyperbolic tangent
        // is a quarter of ln(1 + 4x / ((1 - x)^2 + y^2)) with half the
        // angle of the point (1 - x)(1 + x) - y^2, 2y.
        let C(x, y) = self.i_times();
        let re = (4.0 * x / ((1.0 - x) * (1.0 - x) + y * y)).ln_1p() / 4.0;
        let im = (2.0 * y).atan2((1.0 - x) * (1.0 + x) - y * y) / 2.0;
        C(im, -re)
    }

    /// A power by repeated squaring, for a whole number of times.
    fn powi(self, n: i64) -> C {
        let (mut base, mut n, mut result) = (self, n.unsigned_abs(), C(1.0, 0.0));
        while n > 0 {
            if n & 1 == 1 {
                result = result.mul(base);
            }
            base = base.mul(base);
            n >>= 1;
        }
        result
    }

    fn pow(self, power: C) -> C {
        if self.0 == 0.0 && self.1 == 0.0 {
            return if power.0 > 0.0 {
                C(0.0, 0.0)
            } else {
                C(f64::NAN, f64::NAN)
            };
        }
        power.mul(self.ln()).exp()
    }
}

/// A number of either kind as the parts of a complex number, and whether
/// it is real.
fn parts(core: &Core, who: &str, value: Value) -> Result<(C, bool), Error> {
    match core.object(value) {
        Some(Object::Complex(re, im)) if matches!(value, Value::Obj(_)) => Ok((C(*re, *im), false)),
        _ => match real(core, value) {
            Some(number) => Ok((C(number.float(), 0.0), true)),
            None => Err(wrong(core, who, "a number", value)),
        },
    }
}

fn complex_arg(core: &Core, who: &str, value: Value) -> Result<C, Error> {
    Ok(parts(core, who, value)?.0)
}

/// Adds, subtracts, multiplies or divides numbers, one of which at least
/// is complex. A real operand scales instead of being taken for a complex
/// number, so that infinities and zeros do not turn into not-a-numbers.
fn complex_fold(core: &mut Core, op: Fold, args: &[Value]) -> Result<Value, Error> {
    let who = op.name();
    let apply = |a: (C, bool), b: (C, bool)| -> (C, bool) {
        match op {
            Fold::Add => (a.0.add(b.0), a.1 && b.1),
            Fold::Sub => (a.0.sub(b.0), a.1 && b.1),
            Fold::Mul => match (a.1, b.1) {
                (true, true) => (C(a.0.0 * b.0.0, 0.0), true),
                (true, false) => (b.0.scale(a.0.0), false),
                (false, true) => (a.0.scale(b.0.0), false),
                _ => (a.0.mul(b.0), false),
            },
            Fold::Div => match (a.1, b.1) {
                (_, true) => (C(a.0.0 / b.0.0, a.0.1 / b.0.0), a.1),
                _ => (a.0.div(b.0), false),
            },
        }
    };
    // By an exact zero nothing is divided, complex or not.
    let divisors = if args.len() == 1 { args } else { &args[1..] };
    if op == Fold::Div && divisors.contains(&Value::Int(0)) {
        return Err(Error::new("/: division by zero"));
    }
    let first = parts(core, who, args[0])?;
    let mut total = match (args.len(), op) {
        // Of one number, the negation and the inverse.
        (1, Fold::Sub) => apply((C(0.0, 0.0), true), first),
        (1, Fold::Div) => apply((C(1.0, 0.0), true), first),
        _ => first,
    };
    for arg in &args[1..] {
        total = apply(total, parts(core, who, *arg)?);
    }
    Ok(complex_value(core, total.0))
}

#[derive(Clone, Copy)]
enum Op {
    Add,
    Sub,
    Mul,
}

/// What numbers of which one at least is complex are folded with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fold {
    Add,
    Sub,
    Mul,
    Div,
}

impl Fold {
    fn name(self) -> &'static str {
        match self {
            Fold::Add => "+",
            Fold::Sub => "-",
            Fold::Mul => "*",
            Fold::Div => "/",
        }
    }
}

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "-",
            Op::Mul => "*",
        }
    }
}

// The fractions of the library are not used for what follows. They order
// two fractions by their continued fractions, with a call inside a call
// for each term that the two share, which for two fractions that are near
// each other is more calls than there is stack. And they bring every
// result to lowest terms by a greatest common divisor that takes a pass
// over the longer number for each of its bits, however short the other is.

/// The greatest common divisor, which is not negative.
///
/// This is Lehmer's way of Euclid's algorithm (Knuth, volume 2, 4.5.2,
/// algorithm L). The quotients of the divisions are nearly always small,
/// and the top bits of two numbers say what they are. So the steps are
/// worked out with the top 126 bits of each, in machine arithmetic, for
/// as long as those are sure of the quotient, and then all of them are
/// done to the long numbers at once, which makes them some 60 bits
/// shorter in two passes. The library's way takes a pass for each bit.
///
/// It still takes time that grows with the square of the length, seconds
/// for the longest numbers there may be. So it looks at `stop` in each
/// step, and gives up with an error when that is set.
fn gcd_until(a: &BigInt, b: &BigInt, stop: &AtomicBool) -> Result<BigInt, Error> {
    /// What the factors of a step stay below, to be of 64 bits.
    const FACTOR: i128 = 1 << 62;
    let (mut a, mut b) = (a.abs(), b.abs());
    if a < b {
        std::mem::swap(&mut a, &mut b);
    }
    // Here and after each step, a is not less than b and neither is
    // negative.
    while b.bits() > 64 {
        if stop.load(atomic::Ordering::Relaxed) {
            return Err(Error::new("interrupted"));
        }
        let shift = a.bits().saturating_sub(126);
        let top = |value: &BigInt| (value >> shift).to_i128().unwrap_or(0);
        let (mut x, mut y) = (top(&a), top(&b));
        // After the steps so far a would be p a + q b, and b would be
        // r a + s b. The true quotient of the next step is between the
        // two that are worked out; when they differ the top bits do not
        // say what it is.
        let (mut p, mut q, mut r, mut s) = (1_i128, 0_i128, 0_i128, 1_i128);
        while y + r != 0 && y + s != 0 {
            let quotient = (x + p) / (y + r);
            if quotient != (x + q) / (y + s) {
                break;
            }
            let (next_r, next_s) = (p - quotient * r, q - quotient * s);
            if next_r.abs() >= FACTOR || next_s.abs() >= FACTOR {
                break;
            }
            (p, r) = (r, next_r);
            (q, s) = (s, next_s);
            (x, y) = (y, x - quotient * y);
        }
        let stepped = (q != 0)
            .then(|| {
                let factors = [p, q, r, s].map(|factor| i64::try_from(factor).ok());
                let [Some(p), Some(q), Some(r), Some(s)] = factors else {
                    return None;
                };
                let (next_a, next_b) = (&a * p + &b * q, &a * r + &b * s);
                // Which the algorithm sees to. A step that broke it
                // would give a wrong divisor, so it is not taken.
                (!next_b.is_negative() && next_a >= next_b).then_some((next_a, next_b))
            })
            .flatten();
        (a, b) = match stepped {
            Some(next) => next,
            // The top bits were sure of no step, as when a is far longer
            // than b or a quotient is large: one step with all the bits.
            None => {
                let rest = &a % &b;
                (b, rest)
            }
        };
    }
    let Some(mut x) = b.to_u64().filter(|small| *small != 0) else {
        return Ok(a);
    };
    let mut y = (&a % &b).to_u64().unwrap_or(0);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    Ok(BigInt::from(x))
}

/// The greatest common divisor, where nothing can stop the work: of the
/// numbers of a text that is read, which are short.
pub(crate) fn gcd(a: &BigInt, b: &BigInt) -> BigInt {
    static NEVER: AtomicBool = AtomicBool::new(false);
    gcd_until(a, b, &NEVER).unwrap_or_default()
}

/// The sum of two fractions, or the first less the second, in lowest
/// terms. The common divisors are looked for among the bottoms and not
/// in the sum of the products, which is twice as long (Knuth, volume 2,
/// 4.5.1).
fn add_ratios(
    x: &BigRational,
    y: &BigRational,
    subtract: bool,
    stop: &AtomicBool,
) -> Result<BigRational, Error> {
    let common = gcd_until(x.denom(), y.denom(), stop)?;
    let (x_bottom, y_bottom) = (x.denom() / &common, y.denom() / &common);
    let (left, right) = (x.numer() * &y_bottom, y.numer() * &x_bottom);
    let top = if subtract { left - right } else { left + right };
    if common.is_one() {
        return Ok(BigRational::new_raw(top, x_bottom * y_bottom));
    }
    let rest = gcd_until(&top, &common, stop)?;
    Ok(BigRational::new_raw(
        top / &rest,
        x_bottom * (y.denom() / &rest),
    ))
}

/// The product of two fractions in lowest terms: only a top and the
/// bottom of the other can have a common divisor.
fn multiply_ratios(
    x: &BigRational,
    y: &BigRational,
    stop: &AtomicBool,
) -> Result<BigRational, Error> {
    let first = gcd_until(x.numer(), y.denom(), stop)?;
    let second = gcd_until(y.numer(), x.denom(), stop)?;
    Ok(BigRational::new_raw(
        (x.numer() / &first) * (y.numer() / &second),
        (x.denom() / &second) * (y.denom() / &first),
    ))
}

/// One fraction divided by another that is not zero, in lowest terms.
fn divide_ratios(
    x: &BigRational,
    y: &BigRational,
    stop: &AtomicBool,
) -> Result<BigRational, Error> {
    multiply_ratios(x, &over(y.denom().clone(), y.numer().clone()), stop)
}

/// A fraction of a top and a bottom that have no common divisor, the
/// bottom not zero.
fn over(numer: BigInt, denom: BigInt) -> BigRational {
    if denom.is_negative() {
        BigRational::new_raw(-numer, -denom)
    } else {
        BigRational::new_raw(numer, denom)
    }
}

/// A fraction in lowest terms, of a top and a bottom that is not zero.
pub(crate) fn fraction(numer: &BigInt, denom: &BigInt) -> BigRational {
    let common = gcd(numer, denom);
    over(numer / &common, denom / &common)
}

/// How two fractions compare. Both are in lowest terms with a positive
/// bottom, as all are.
fn compare_ratios(a: &BigRational, b: &BigRational) -> Ordering {
    if a.denom() == b.denom() {
        return a.numer().cmp(b.numer());
    }
    let (sign_a, sign_b) = (a.numer().sign(), b.numer().sign());
    if sign_a != sign_b {
        return sign_a.cmp(&sign_b);
    }
    (a.numer() * b.denom()).cmp(&(b.numer() * a.denom()))
}

/// Whether two fractions are the same number: in lowest terms, they are
/// if their parts are.
pub(crate) fn same_ratio(a: &BigRational, b: &BigRational) -> bool {
    a.numer() == b.numer() && a.denom() == b.denom()
}

/// An exact result, unless it is larger than exact numbers may be.
fn sized(who: &str, value: BigRational) -> Result<Num, Error> {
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
fn both_exact(a: &Num, b: &Num) -> Option<(BigRational, BigRational)> {
    (a.is_exact() && b.is_exact())
        .then(|| a.ratio().zip(b.ratio()))
        .flatten()
}

fn arithmetic(op: Op, a: &Num, b: &Num, stop: &AtomicBool) -> Result<Num, Error> {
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

fn divide(a: &Num, b: &Num, stop: &AtomicBool) -> Result<Num, Error> {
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
fn compare_int_float(x: i64, y: f64) -> Ordering {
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

/// The nearest whole number, halfway going to the even one.
fn round_ratio(value: &BigRational) -> BigInt {
    // What is left over is less than a half if twice it is less than
    // the bottom.
    let (floor, rest) = value.numer().div_mod_floor(value.denom());
    match (rest * BigInt::from(2)).cmp(value.denom()) {
        Ordering::Less => floor,
        Ordering::Greater => floor + 1,
        Ordering::Equal if floor.is_even() => floor,
        Ordering::Equal => floor + 1,
    }
}

/// The simplest fraction from `low` to `high`, both positive: the one
/// with the smallest denominator, and of those the smallest numerator.
///
/// The two are taken apart as continued fractions for as long as their
/// terms are the same, with integers only and in a loop: the fractions
/// of the library would bring each step to lowest terms, and a procedure
/// that calls itself for each term has not the stack for a long fraction.
fn simplest_positive(
    low: &BigRational,
    high: &BigRational,
    stop: &AtomicBool,
) -> Result<BigRational, Error> {
    let (mut low, mut high) = (
        (low.numer().clone(), low.denom().clone()),
        (high.numer().clone(), high.denom().clone()),
    );
    let mut terms = Vec::new();
    let last = loop {
        // As many turns as the fractions have terms in common, each a
        // division of long numbers.
        if stop.load(atomic::Ordering::Relaxed) {
            return Err(Error::new("interrupted"));
        }
        let (floor, rest) = low.0.div_mod_floor(&low.1);
        if rest.is_zero() {
            break floor;
        }
        let (high_floor, high_rest) = high.0.div_mod_floor(&high.1);
        if floor < high_floor {
            break floor + 1;
        }
        // What is left of each, turned over, and the two change places.
        terms.push(floor);
        (low, high) = ((high.1, high_rest), (low.1, rest));
    };
    // Put together from the last term: each step is in lowest terms.
    let (mut numer, mut denom) = (last, BigInt::one());
    for term in terms.into_iter().rev() {
        if stop.load(atomic::Ordering::Relaxed) {
            return Err(Error::new("interrupted"));
        }
        (numer, denom) = (term * &numer + denom, numer);
    }
    Ok(BigRational::new_raw(numer, denom))
}

fn simplest_between(
    low: &BigRational,
    high: &BigRational,
    stop: &AtomicBool,
) -> Result<BigRational, Error> {
    Ok(if low.is_positive() {
        simplest_positive(low, high, stop)?
    } else if high.is_negative() {
        -simplest_positive(&-high, &-low, stop)?
    } else {
        BigRational::zero()
    })
}

/// An exact integer's square root and what is left, where the integer is
/// not negative.
fn integer_sqrt(value: &BigInt) -> (BigInt, BigInt) {
    let root = value.sqrt();
    let rest = value - &root * &root;
    (root, rest)
}

/// The natural logarithm of a positive integer of any size: of its top 64
/// bits, and of the power of two that the rest is.
fn ln_integer(value: &BigInt) -> f64 {
    let rest = value.bits().saturating_sub(64);
    let top = (value >> rest).to_f64().unwrap_or(f64::NAN);
    top.ln() + rest as f64 * std::f64::consts::LN_2
}

/// The square root, as a float, of a positive fraction that is itself too
/// large or too small to be a float: of its whole part after it is scaled
/// by a power of four to have bits enough, scaled back by the power of two.
fn sqrt_ratio(value: &BigRational) -> f64 {
    let (numer, denom) = (value.numer(), value.denom());
    // So that the whole part of the scaled fraction has some 128 bits.
    let half = (128 + denom.bits()).saturating_sub(numer.bits()) / 2 + 1;
    let (root, _) = integer_sqrt(&((numer << (2 * half)) / denom));
    ratio_float(&fraction(&root, &(BigInt::one() << half)))
}

/// The square root of a real number that is not negative, as a float:
/// also of an exact one that is too large or too small to be a float
/// itself, though its root is not.
fn float_sqrt(number: &Num) -> f64 {
    match number {
        Num::Exact(value) if !ratio_float(value).is_normal() => sqrt_ratio(value),
        other => other.float().sqrt(),
    }
}

/// The natural logarithm of a positive real number, as a float. An exact
/// one too large or too small for a float is taken apart first: the
/// logarithm of a fraction is that of its top less that of its bottom.
fn float_ln(number: &Num) -> f64 {
    match number {
        Num::Exact(value) if value.is_positive() && !ratio_float(value).is_normal() => {
            ln_integer(value.numer()) - ln_integer(value.denom())
        }
        other => other.float().ln(),
    }
}

/// An exact square root of an exact number, where there is one.
fn exact_sqrt(value: &BigRational) -> Option<BigRational> {
    if value.is_negative() {
        return None;
    }
    let (numer, rest) = integer_sqrt(value.numer());
    let (denom, rest_denom) = integer_sqrt(value.denom());
    // The roots of two numbers with no common divisor have none either.
    (rest.is_zero() && rest_denom.is_zero()).then(|| BigRational::new_raw(numer, denom))
}

/// An exact number to the power of an exact integer.
fn exact_power(base: &BigRational, power: &BigInt) -> Result<Num, Error> {
    if power.is_zero() {
        return Ok(Num::Int(1));
    }
    if base.is_zero() {
        if power.is_negative() {
            return Err(Error::new("expt: zero to a negative power"));
        }
        return Ok(Num::Int(0));
    }
    // That the result is too large is known before it is worked out,
    // which would take long: a number of so many bits is two to the power
    // of one bit less at least. One and minus one stay as small as they
    // are.
    let magnitude = power.magnitude().to_u64().unwrap_or(u64::MAX);
    let bits = base.numer().bits().max(base.denom().bits());
    if (bits - 1).saturating_mul(magnitude) > EXACT_BITS {
        return Err(Error::new(format!(
            "expt: the result is too large for an exact number, which has {EXACT_BITS} bits at most"
        )));
    }
    let result: BigRational = Pow::pow(base, power);
    sized("expt", result)
}

/// The exact root of that degree of an exact number that is not
/// negative, where there is one: the number of which the base is that
/// power.
fn exact_root(
    value: &BigRational,
    degree: &BigInt,
    stop: &AtomicBool,
) -> Result<Option<BigRational>, Error> {
    if value.is_negative() {
        return Ok(None);
    }
    let Some(degree) = degree.to_u32().filter(|degree| *degree > 0) else {
        return Ok(None);
    };
    let root = |part: &BigInt| -> Result<Option<BigInt>, Error> {
        let root = integer_root(part, degree, stop)?;
        Ok((Pow::pow(&root, degree) == *part).then_some(root))
    };
    // The roots of two numbers with no common divisor have none either.
    let Some(numer) = root(value.numer())? else {
        return Ok(None);
    };
    Ok(root(value.denom())?.map(|denom| BigRational::new_raw(numer, denom)))
}

/// The largest integer whose power of that degree is at most `value`,
/// which is not negative.
///
/// By Newton's way, from a first guess that the logarithm gives and that
/// is right in its top thirty bits: each step doubles those, and each is
/// a power and a division of long numbers, between which `stop` is looked
/// at. The library starts from a power of two and takes a step for each
/// part in `degree` that the guess is off by, which for a long number
/// and a high degree is seconds that nothing can end.
fn integer_root(value: &BigInt, degree: u32, stop: &AtomicBool) -> Result<BigInt, Error> {
    if degree == 1 || value.is_zero() || value.is_one() {
        return Ok(value.clone());
    }
    // Two to that power is more already.
    if u64::from(degree) >= value.bits() {
        return Ok(BigInt::one());
    }
    // The root in bits, with the bits of it that a float holds.
    let bits = ln_integer(value) / std::f64::consts::LN_2 / f64::from(degree);
    let whole = bits.floor();
    let top = ((bits - whole).exp2() * (1u64 << 52) as f64).ceil() as u64;
    // Not below the root: the float is off by less than this.
    let top = BigInt::from(top + (top >> 30) + 1);
    let shift = whole as i64 - 52;
    let mut root = if shift >= 0 {
        top << shift as u64
    } else {
        (top >> (-shift) as u64) + 1
    };
    // From above, each step comes nearer and never goes below; the first
    // that does not come nearer has found it.
    loop {
        if stop.load(atomic::Ordering::Relaxed) {
            return Err(Error::new("interrupted"));
        }
        let power: BigInt = Pow::pow(&root, degree - 1);
        let next = (&root * (degree - 1) + value / power) / degree;
        if next >= root {
            return Ok(root);
        }
        root = next;
    }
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

/// One whole number divided by another: the quotient, rounded down if
/// `floor` and else towards zero, and what is left over.
fn whole_division(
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

#[allow(clippy::too_many_lines)]
pub(super) fn install(core: &mut Core) {
    for (name, unit, op, fold, doc) in [
        ("+", 0, Op::Add, Fold::Add, "(+ number ...) The sum."),
        ("*", 1, Op::Mul, Fold::Mul, "(* number ...) The product."),
    ] {
        core.define_native(name, 0, None, doc, move |core, args| {
            if let Some(total) = small_fold(args, unit, op) {
                return Ok(Value::Int(total));
            }
            if any_complex(core, args) {
                return complex_fold(core, fold, args);
            }
            // From the first number, not from the sum or product of none:
            // zero and the negative zero are the negative zero.
            let Some((first, rest)) = args.split_first() else {
                return Ok(Value::Int(unit));
            };
            let mut total = num(core, name, *first)?;
            for arg in rest {
                total = arithmetic(op, &total, &num(core, name, *arg)?, &core.interrupt)?;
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
            if any_complex(core, args) {
                return complex_fold(core, Fold::Sub, args);
            }
            let first = num(core, "-", args[0])?;
            if args.len() == 1 {
                return Ok(first.negated().value(core));
            }
            let mut total = first;
            for arg in &args[1..] {
                total = arithmetic(Op::Sub, &total, &num(core, "-", *arg)?, &core.interrupt)?;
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
            if any_complex(core, args) {
                return complex_fold(core, Fold::Div, args);
            }
            let first = num(core, "/", args[0])?;
            if args.len() == 1 {
                return Ok(divide(&Num::Int(1), &first, &core.interrupt)?.value(core));
            }
            let mut total = first;
            for arg in &args[1..] {
                total = divide(&total, &num(core, "/", *arg)?, &core.interrupt)?;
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
        // Whether numbers are the same can be asked of complex ones, which
        // have no order.
        let sameness = test(Ordering::Equal) && !test(Ordering::Less) && !test(Ordering::Greater);
        core.define_native(name, 1, None, doc, move |core, args| {
            // Integers of 64 bits, the usual case, are compared as they are.
            if args.iter().all(|arg| matches!(arg, Value::Int(_))) {
                let holds = args.windows(2).all(|pair| match pair {
                    [Value::Int(a), Value::Int(b)] => test(a.cmp(b)),
                    _ => false,
                });
                return Ok(Value::Bool(holds));
            }
            if sameness && any_complex(core, args) {
                let first = complex_arg(core, name, args[0])?;
                for arg in &args[1..] {
                    let next = complex_arg(core, name, *arg)?;
                    if first.0 != next.0 || first.1 != next.1 {
                        return Ok(Value::Bool(false));
                    }
                }
                return Ok(Value::Bool(true));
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
            let (quotient, rest) = whole_division(core, name, args, floor)?;
            Ok(if remainder { rest } else { quotient })
        });
    }
    // Both at once, from one division.
    for (name, floor, doc) in [
        (
            "floor/",
            true,
            "(floor/ n d) Two values: n divided by d, rounded down, and what is left.",
        ),
        (
            "truncate/",
            false,
            "(truncate/ n d) Two values: n divided by d, rounded towards zero, and what is left.",
        ),
    ] {
        core.define_native(name, 2, Some(2), doc, move |core, args| {
            let (quotient, rest) = whole_division(core, name, args, floor)?;
            Ok(core.alloc(Object::Values(vec![quotient, rest])))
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
        "(real? x) Whether x is a number that is not complex.",
        |core, args| Ok(Value::Bool(is_real(core, args[0]))),
    );
    core.define_native(
        "complex?",
        1,
        Some(1),
        "(complex? x) Whether x is a number; every real number is also a complex one.",
        |core, args| Ok(Value::Bool(is_number(core, args[0]))),
    );
    type Predicate = fn(&Num) -> bool;
    let predicates: [(&str, Predicate, &str); 7] = [
        (
            "rational?",
            |n| !matches!(n, Num::Float(f) if !f.is_finite()),
            "(rational? x) Whether x is a real number that is neither infinite nor not a number.",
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
            "(exact? x) Whether x is exact: an integer or a fraction, not a float or a complex number.",
        ),
        (
            "inexact?",
            |n| !n.is_exact(),
            "(inexact? x) Whether x is a float or a complex number.",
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
        // What each says of a complex number, which is none of the kinds
        // of real number that they ask about, and whether what is no
        // number at all is an error to ask it of.
        let (strict, of_complex): (bool, fn(C) -> bool) = match name {
            "inexact?" => (true, |_| true),
            "nan?" => (true, |z| z.0.is_nan() || z.1.is_nan()),
            "exact?" => (true, |_| false),
            _ => (false, |_| false),
        };
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            if let Some(z) = complex_of(core, args[0]) {
                return Ok(Value::Bool(of_complex(z)));
            }
            match real(core, args[0]) {
                Some(number) => Ok(Value::Bool(test(&number))),
                // Asking whether a number is exact is an error for what is
                // no number; asking whether it is an integer is not.
                None if strict => Err(wrong(core, name, "a number", args[0])),
                None => Ok(Value::Bool(false)),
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
            // A complex number here has an imaginary part that is not
            // zero: it is not zero, and has no sign to ask for.
            if test(Ordering::Equal) && is_complex(core, args[0]) {
                return Ok(Value::Bool(false));
            }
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
            if let Some(C(re, im)) = complex_of(core, args[0]) {
                // Finite when both parts are; infinite when either is.
                return Ok(Value::Bool(if name == "finite?" {
                    test(re) && test(im)
                } else {
                    test(re) || test(im)
                }));
            }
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
                exact if exact.signum() == Ordering::Less => exact.negated().value(core),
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
    // Each with what it is of no numbers, and how it takes one more in.
    type Join = fn(&BigInt, &BigInt, &AtomicBool) -> Result<BigInt, Error>;
    let divisors: [(&str, i64, Join, &str); 2] = [
        (
            "gcd",
            0,
            gcd_until,
            "(gcd integer ...) The greatest common divisor.",
        ),
        (
            "lcm",
            1,
            |a, b, stop| {
                Ok(if a.is_zero() || b.is_zero() {
                    BigInt::zero()
                } else {
                    (a / gcd_until(a, b, stop)? * b).abs()
                })
            },
            "(lcm integer ...) The least common multiple.",
        ),
    ];
    for (name, of_none, fold, doc) in divisors {
        core.define_native(name, 0, None, doc, move |core, args| {
            let mut result = BigInt::from(of_none);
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
                result = fold(&result, &integer, &core.interrupt)?;
                if result.bits() > EXACT_BITS {
                    sized(name, BigRational::from_integer(result.clone()))?;
                }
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
            if name == "exact" {
                "(exact number) The number exactly: a float becomes the integer or fraction that it is."
            } else {
                "(inexact->exact number) The older name of exact."
            },
            move |core, args| {
                if is_complex(core, args[0]) {
                    return Err(Error::new(format!("{name}: there are no exact complex numbers")));
                }
                match num(core, name, args[0])? {
                Num::Float(value) => match BigRational::from_float(value) {
                    Some(exact) => Ok(exact_value(core, exact)),
                    None => Err(wrong(core, name, "a finite number", args[0])),
                },
                _ => Ok(args[0]),
            }
            },
        );
    }
    for name in ["inexact", "exact->inexact"] {
        core.define_native(
            name,
            1,
            Some(1),
            if name == "inexact" {
                "(inexact number) The number as a float; a complex number as it is."
            } else {
                "(exact->inexact number) The older name of inexact."
            },
            move |core, args| {
                if is_complex(core, args[0]) {
                    return Ok(args[0]);
                }
                Ok(Value::Float(num(core, name, args[0])?.float()))
            },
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
                return Ok(Value::Float(if x.float().is_nan() || y.float().is_nan() {
                    f64::NAN
                } else if y.float().is_infinite() {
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
            let stop = &core.interrupt;
            let (low, high) = (
                add_ratios(&x, &y, true, stop)?,
                add_ratios(&x, &y, false, stop)?,
            );
            let simplest = simplest_between(&low, &high, stop)?;
            Ok(if inexact {
                Value::Float(ratio_float(&simplest))
            } else {
                exact_value(core, simplest)
            })
        },
    );

    /// A function of one number: of a real one and of a complex one, the
    /// exact number of which it is an exact number and that number, and
    /// whether real numbers beyond -1 and 1 are outside of where it is
    /// real. Each has one such point among the fractions and no more.
    struct Function {
        name: &'static str,
        real: fn(f64) -> f64,
        complex: fn(C) -> C,
        exact: (i64, i64),
        within_one: bool,
        doc: &'static str,
    }
    let function = |name, real, complex, exact, within_one, doc| Function {
        name,
        real,
        complex,
        exact,
        within_one,
        doc,
    };
    let functions = [
        function(
            "exp",
            f64::exp,
            C::exp,
            (0, 1),
            false,
            "(exp x) e to the power of x. Of an exact 0 it is an exact 1.",
        ),
        function(
            "sin",
            f64::sin,
            C::sin,
            (0, 0),
            false,
            "(sin x) The sine of x radians. Of an exact 0 it is an exact 0.",
        ),
        function(
            "cos",
            f64::cos,
            C::cos,
            (0, 1),
            false,
            "(cos x) The cosine of x radians. Of an exact 0 it is an exact 1.",
        ),
        function(
            "tan",
            f64::tan,
            C::tan,
            (0, 0),
            false,
            "(tan x) The tangent of x radians. Of an exact 0 it is an exact 0.",
        ),
        function(
            "asin",
            f64::asin,
            C::asin,
            (0, 0),
            true,
            "(asin x) The angle whose sine is x. Of an exact 0 it is an exact 0.",
        ),
        function(
            "acos",
            f64::acos,
            C::acos,
            (1, 0),
            true,
            "(acos x) The angle whose cosine is x. Of an exact 1 it is an exact 0.",
        ),
    ];
    for Function {
        name,
        real: of_real,
        complex: of_complex,
        exact: (point, result),
        within_one,
        doc,
    } in functions
    {
        core.define_native(name, 1, Some(1), doc, move |core, args| {
            let (z, real) = parts(core, name, args[0])?;
            // A complex number, or a real one outside the domain of the
            // function, gives a complex result.
            if !real || (within_one && z.0.abs() > 1.0) {
                return Ok(complex_value(core, of_complex(z)));
            }
            let number = num(core, name, args[0])?;
            // An exact result where there is one.
            if matches!(number, Num::Int(value) if value == point) {
                return Ok(Value::Int(result));
            }
            Ok(Value::Float(of_real(number.float())))
        });
    }
    core.define_native(
        "log",
        1,
        Some(2),
        "(log x [base]) The logarithm of x, natural unless a base is given. Of an exact 1 it is an exact 0, and of an exact 0 an error; of 0.0 it is -inf.0.",
        |core, args| {
            match args {
                [Value::Int(0)] | [Value::Int(0), _] => {
                    return Err(Error::new("log: zero has no logarithm"));
                }
                // Nor is there one to the base 0 or 1 of any number: it
                // would be a division by the exact zero that the
                // logarithm of 1 is.
                [_, Value::Int(0 | 1)] => {
                    return Err(Error::new("log: the base cannot be an exact 0 or 1"));
                }
                [Value::Int(1)] => return Ok(Value::Int(0)),
                [Value::Int(1), base] => {
                    complex_arg(core, "log", *base)?;
                    return Ok(Value::Int(0));
                }
                _ => {}
            }
            let ln = float_ln;
            let negative = |core: &Core, value: Value| {
                real(core, value).is_some_and(|n| n.signum() == Ordering::Less)
            };
            if any_complex(core, args) || args.iter().any(|arg| negative(core, *arg)) {
                // That of a negative real number is that of the number
                // without its sign, and a half turn.
                let ln_of = |core: &Core, value: Value| match complex_of(core, value) {
                    Some(z) => Ok(z.ln()),
                    None => {
                        let number = num(core, "log", value)?;
                        Ok(if number.signum() == Ordering::Less {
                            C(ln(&number.negated()), std::f64::consts::PI)
                        } else {
                            C(ln(&number), 0.0)
                        })
                    }
                };
                let result = match args.get(1) {
                    Some(base) => ln_of(core, args[0])?.div(ln_of(core, *base)?),
                    None => ln_of(core, args[0])?,
                };
                return Ok(complex_value(core, result));
            }
            let number = num(core, "log", args[0])?;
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
        "(atan y [x]) The angle whose tangent is y, or of the point x y, which says in which quarter it is. Of an exact 0 it is an exact 0, as it is of an exact 0 and an exact x above 0. Of two exact zeros it is an error.",
        |core, args| {
            match args {
                [Value::Int(0)] => return Ok(Value::Int(0)),
                [Value::Int(0), Value::Int(0)] => {
                    return Err(Error::new("atan: the point 0 0 has no angle"));
                }
                [Value::Int(0), x]
                    if real(core, *x)
                        .is_some_and(|x| x.is_exact() && x.signum() == Ordering::Greater) =>
                {
                    return Ok(Value::Int(0));
                }
                _ => {}
            }
            if args.len() == 1 && is_complex(core, args[0]) {
                let z = complex_arg(core, "atan", args[0])?;
                return Ok(complex_value(core, z.atan()));
            }
            let y = num(core, "atan", args[0])?;
            let Some(x) = args.get(1) else {
                return Ok(Value::Float(y.float().atan()));
            };
            let x = num(core, "atan", *x)?;
            // Two exact numbers of which one is beyond what a float
            // holds: the angle is that of their quotient, which may not
            // be, in the quarter that their signs say.
            if x.is_exact()
                && y.is_exact()
                && x.signum() != Ordering::Equal
                && (x.float().is_infinite() || y.float().is_infinite())
            {
                let sign = |n: &Num| if n.signum() == Ordering::Less { -1.0 } else { 1.0 };
                let (up, along) = (sign(&y), sign(&x));
                let size = |n: Num| if n.signum() == Ordering::Less { n.negated() } else { n };
                let slope = divide(&size(y), &size(x), &core.interrupt)?.float();
                return Ok(Value::Float((up * slope).atan2(along)));
            }
            Ok(Value::Float(y.float().atan2(x.float())))
        },
    );
    core.define_native(
        "sqrt",
        1,
        Some(1),
        "(sqrt number) The square root; exact if the number is exact and has one. A negative number gives an imaginary one, such as +2.0i.",
        |core, args| {
            if let Some(z) = complex_of(core, args[0]) {
                return Ok(complex_value(core, z.sqrt()));
            }
            let number = num(core, "sqrt", args[0])?;
            let root = float_sqrt;
            if number.signum() == Ordering::Less {
                // The square root of a negative number is imaginary.
                let root = root(&number.negated());
                return Ok(complex_value(core, C(0.0, root)));
            }
            if let Some(root) = number.ratio().as_ref().and_then(exact_sqrt) {
                return Ok(exact_value(core, root));
            }
            Ok(Value::Float(root(&number)))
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
            if any_complex(core, args) {
                let (base, power) = (complex_arg(core, "expt", args[0])?, complex_arg(core, "expt", args[1])?);
                // An exact integer power is so many multiplications, which
                // keep what is exact in floats exact: i to the fourth is 1.
                let result = match args[1] {
                    Value::Int(n) => {
                        let result = base.powi(n);
                        if n < 0 { C(1.0, 0.0).div(result) } else { result }
                    }
                    _ => base.pow(power),
                };
                return Ok(complex_value(core, result));
            }
            let (base, power) = (num(core, "expt", args[0])?, num(core, "expt", args[1])?);
            if let (Some(base), Some(power)) = (base.ratio(), power.integer()) {
                return Ok(exact_power(&base, &power)?.value(core));
            }
            // An exact fraction as the power is a root and then a power,
            // which are exact where the base has such a root: 8 to the
            // power of 2/3 is 4.
            if let (Some(base), Num::Exact(power)) = (base.ratio(), &power) {
                if let Some(root) = exact_root(&base, power.denom(), &core.interrupt)? {
                    return Ok(exact_power(&root, power.numer())?.value(core));
                }
                // The square root of a negative number is imaginary, and
                // so is an odd power of it, as the top of a fraction over
                // two is: the root to that power, times i or minus i.
                if base.is_negative()
                    && *power.denom() == BigInt::from(2)
                    && let Some(times) = power.numer().to_i32()
                {
                    let root = match exact_sqrt(&-&base) {
                        Some(root) => ratio_float(&root),
                        None => float_sqrt(&Num::Exact(-base)),
                    };
                    let sign = if times.rem_euclid(4) == 1 { 1.0 } else { -1.0 };
                    return Ok(complex_value(core, C(0.0, sign * root.powi(times))));
                }
            }
            let (x, y) = (base.float(), power.float());
            // An exact base beyond what a float holds, whose power is
            // not: by its root, or by its logarithm, which are worked
            // out from its parts.
            if let Num::Exact(value) = &base
                && !value.is_zero()
                && !x.is_normal()
                && y.is_finite()
            {
                let size = Num::Exact(value.abs());
                let power = if y == 0.5 {
                    float_sqrt(&size)
                } else {
                    (y * float_ln(&size)).exp()
                };
                // Of a negative base, that of the base without its sign,
                // turned by half a turn for each one in the power: a
                // whole power gives a sign, a half an imaginary number.
                return Ok(if value.is_positive() {
                    Value::Float(power)
                } else if y.fract() == 0.0 {
                    Value::Float(if y % 2.0 == 0.0 { power } else { -power })
                } else if y == 0.5 {
                    complex_value(core, C(0.0, power))
                } else {
                    let turn = std::f64::consts::PI * y;
                    complex_value(core, C(power * turn.cos(), power * turn.sin()))
                });
            }
            if y == 0.5 {
                // The square root, which is rounded as it should be and
                // has no real part for a negative number.
                return Ok(if x < 0.0 {
                    complex_value(core, C(0.0, (-x).sqrt()))
                } else {
                    Value::Float(x.sqrt())
                });
            }
            if x < 0.0 && x.is_finite() && y.is_finite() && y.fract() != 0.0 {
                // A negative number to a fractional power is complex.
                return Ok(complex_value(core, C(x, 0.0).pow(C(y, 0.0))));
            }
            Ok(Value::Float(x.powf(y)))
        },
    );
    core.define_native(
        "square",
        1,
        Some(1),
        "(square number) The number times itself.",
        |core, args| {
            if let Some(z) = complex_of(core, args[0]) {
                return Ok(complex_value(core, z.mul(z)));
            }
            let number = num(core, "square", args[0])?;
            Ok(arithmetic(Op::Mul, &number, &number, &core.interrupt)?.value(core))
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
            if radix != 10 && (matches!(args[0], Value::Float(_)) || is_complex(core, args[0])) {
                return Err(Error::new(
                    "number->string: a number that is not exact is written in base ten only",
                ));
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
                    Some(Datum::Complex(re, im)) => core.alloc(Object::Complex(re, im)),
                    _ => Value::Bool(false),
                },
            )
        },
    );
    core.define_native(
        "make-rectangular",
        2,
        Some(2),
        "(make-rectangular re im) The complex number with real part re and imaginary part im, which are real numbers. With an exact zero for im the result is re.",
        |core, args| {
            let re = num(core, "make-rectangular", args[0])?;
            let im = num(core, "make-rectangular", args[1])?;
            if matches!(im, Num::Int(0)) {
                return Ok(args[0]);
            }
            Ok(complex_value(core, C(re.float(), im.float())))
        },
    );
    core.define_native(
        "make-polar",
        2,
        Some(2),
        "(make-polar magnitude angle) The complex number with the magnitude and the angle in radians given.",
        |core, args| {
            let m = num(core, "make-polar", args[0])?.float();
            let angle = num(core, "make-polar", args[1])?;
            if matches!(angle, Num::Int(0)) {
                return Ok(args[0]);
            }
            let a = angle.float();
            // A part that is nothing times the magnitude is nothing, an
            // infinite magnitude too, which times zero is no number.
            let times = |part: f64| if part == 0.0 { part } else { m * part };
            Ok(complex_value(core, C(times(a.cos()), times(a.sin()))))
        },
    );
    core.define_native(
        "real-part",
        1,
        Some(1),
        "(real-part z) The real part of a number.",
        |core, args| match complex_of(core, args[0]) {
            Some(z) => Ok(Value::Float(z.0)),
            None => num(core, "real-part", args[0]).map(|_| args[0]),
        },
    );
    core.define_native(
        "imag-part",
        1,
        Some(1),
        "(imag-part z) The imaginary part of a number: 0 for a real one.",
        |core, args| match complex_of(core, args[0]) {
            Some(z) => Ok(Value::Float(z.1)),
            None => num(core, "imag-part", args[0]).map(|_| Value::Int(0)),
        },
    );
    core.define_native(
        "magnitude",
        1,
        Some(1),
        "(magnitude z) The distance of a number from zero: its absolute value if real.",
        |core, args| match complex_of(core, args[0]) {
            Some(z) => Ok(Value::Float(z.magnitude())),
            None => match num(core, "magnitude", args[0])? {
                Num::Float(value) => Ok(Value::Float(value.abs())),
                exact if exact.signum() == Ordering::Less => Ok(exact.negated().value(core)),
                _ => Ok(args[0]),
            },
        },
    );
    core.define_native(
        "angle",
        1,
        Some(1),
        "(angle z) The angle of a number in radians, from the positive real axis, from -pi to pi.",
        |core, args| match complex_of(core, args[0]) {
            Some(z) => Ok(Value::Float(z.angle())),
            None => {
                let number = num(core, "angle", args[0])?;
                Ok(if matches!(number, Num::Float(value) if value.is_nan()) {
                    Value::Float(f64::NAN)
                } else if number.signum() == Ordering::Less
                    || matches!(number, Num::Float(value) if value.is_sign_negative())
                {
                    // The negative zero too, as the point on that side.
                    Value::Float(std::f64::consts::PI)
                } else if number.is_exact() {
                    Value::Int(0)
                } else {
                    Value::Float(0.0)
                })
            }
        },
    );
    core.define_native(
        "conjugate",
        1,
        Some(1),
        "(conjugate z) The number with the sign of its imaginary part changed.",
        |core, args| match complex_of(core, args[0]) {
            Some(z) => Ok(complex_value(core, C(z.0, -z.1))),
            None => num(core, "conjugate", args[0]).map(|_| args[0]),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random and are the same in every run.
    struct Noise(u64);

    impl Noise {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// An integer of so many bits at most, now and then with long
        /// runs of zeros or ones, where carries and borrows go far.
        fn integer(&mut self, bits: u64) -> BigInt {
            let mut value = BigInt::zero();
            for _ in 0..bits.div_ceil(64) {
                let word = match self.next() % 8 {
                    0 => 0,
                    1 => u64::MAX,
                    _ => self.next(),
                };
                value = (value << 64) + word;
            }
            value >> (self.next() % 64)
        }
    }

    #[test]
    fn the_greatest_common_divisor_is_what_the_library_says() {
        let mut noise = Noise(0x2545_f491_4f6c_dd1d);
        for round in 0..3000 {
            let (bits_a, bits_b) = (noise.next() % 700, noise.next() % 700);
            let (a, b) = (noise.integer(bits_a), noise.integer(bits_b));
            // Often with a common divisor that is long itself.
            let bits = noise.next() % 300;
            let common = if round % 2 == 0 {
                noise.integer(bits)
            } else {
                BigInt::one()
            };
            let (a, b) = (a * &common, b * &common);
            let (a, b) = match round % 4 {
                0 => (-a, b),
                1 => (a, -b),
                _ => (a, b),
            };
            assert_eq!(gcd(&a, &b), a.gcd(&b), "gcd of {a} and {b}");
        }
        // The edges of the machine word.
        let word = BigInt::from(u64::MAX);
        for a in [
            &word - 1,
            word.clone(),
            &word + 1,
            &word * &word,
            &word << 1,
        ] {
            for b in [
                BigInt::zero(),
                BigInt::one(),
                word.clone(),
                &word + 1,
                &word + 2,
            ] {
                assert_eq!(gcd(&a, &b), a.gcd(&b), "gcd of {a} and {b}");
                assert_eq!(gcd(&b, &a), a.gcd(&b), "gcd of {b} and {a}");
            }
        }
    }
}
