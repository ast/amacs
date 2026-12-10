//! The arithmetic of fractions, and the greatest common divisor.
//!
//! The fractions of the library are not used for this. They order two
//! fractions by their continued fractions, with a call inside a call for
//! each term that the two share, which for two fractions that are near
//! each other is more calls than there is stack. And they bring every
//! result to lowest terms by a greatest common divisor that takes a pass
//! over the longer number for each of its bits, however short the other is.
//!
//! Every fraction here is in lowest terms with a positive bottom, given
//! and returned. Nothing here knows of the interpreter: what takes long
//! looks at a flag that says to stop.

use std::cmp::Ordering;
use std::sync::atomic::{self, AtomicBool};

use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};

use crate::error::Error;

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
pub(super) fn gcd_until(a: &BigInt, b: &BigInt, stop: &AtomicBool) -> Result<BigInt, Error> {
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
pub(super) fn add_ratios(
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
pub(super) fn multiply_ratios(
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
pub(super) fn divide_ratios(
    x: &BigRational,
    y: &BigRational,
    stop: &AtomicBool,
) -> Result<BigRational, Error> {
    multiply_ratios(x, &over(y.denom().clone(), y.numer().clone()), stop)
}

/// A fraction of a top and a bottom that have no common divisor, the
/// bottom not zero.
pub(super) fn over(numer: BigInt, denom: BigInt) -> BigRational {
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
pub(super) fn compare_ratios(a: &BigRational, b: &BigRational) -> Ordering {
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

/// The nearest whole number, halfway going to the even one.
pub(super) fn round_ratio(value: &BigRational) -> BigInt {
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
pub(super) fn simplest_positive(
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

pub(super) fn simplest_between(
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

    #[test]
    fn the_arithmetic_of_fractions_is_what_the_library_says() {
        let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
        let stop = AtomicBool::new(false);
        let fraction_of = |noise: &mut Noise| {
            let (top, bottom) = (noise.next() % 400, noise.next() % 400 + 1);
            let numer = noise.integer(top);
            let denom = noise.integer(bottom) + 1;
            let value = BigRational::new(numer, denom);
            if noise.next().is_multiple_of(2) {
                -value
            } else {
                value
            }
        };
        // In lowest terms with a positive bottom, as the library keeps
        // its own: then the same number has the same parts.
        let lowest = |value: &BigRational| {
            value.denom().is_positive() && value.numer().gcd(value.denom()).is_one()
        };
        for round in 0..2000 {
            let x = fraction_of(&mut noise);
            // Often with the bottom of the other, or a part of it, where
            // the common divisors are.
            let y = match round % 3 {
                0 => BigRational::new(noise.integer(200), x.denom().clone()),
                1 => &fraction_of(&mut noise) / x.denom(),
                _ => fraction_of(&mut noise),
            };
            let sum = add_ratios(&x, &y, false, &stop).unwrap();
            let difference = add_ratios(&x, &y, true, &stop).unwrap();
            let product = multiply_ratios(&x, &y, &stop).unwrap();
            assert!(same_ratio(&sum, &(&x + &y)), "{x} + {y} gave {sum}");
            assert!(same_ratio(&difference, &(&x - &y)), "{x} - {y}");
            assert!(same_ratio(&product, &(&x * &y)), "{x} * {y}");
            assert!(lowest(&sum) && lowest(&difference) && lowest(&product));
            if !y.is_zero() {
                let quotient = divide_ratios(&x, &y, &stop).unwrap();
                assert!(same_ratio(&quotient, &(&x / &y)), "{x} / {y}");
                assert!(lowest(&quotient));
            }
            // The order by the products across, which is what it means.
            let across = (x.numer() * y.denom()).cmp(&(y.numer() * x.denom()));
            assert_eq!(compare_ratios(&x, &y), across, "{x} and {y}");
            assert_eq!(compare_ratios(&x, &x), Ordering::Equal);
        }
    }

    #[test]
    fn the_gcd_gives_up_when_told_to_stop() {
        let stop = AtomicBool::new(true);
        let long = BigInt::one() << 500;
        assert!(gcd_until(&(&long + 1), &(&long - 1), &stop).is_err());
        assert!(
            add_ratios(
                &BigRational::new(BigInt::one(), &long + 1),
                &BigRational::new(BigInt::one(), &long - 1),
                false,
                &stop
            )
            .is_err()
        );
    }
}
