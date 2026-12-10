//! Roots, powers and logarithms of exact numbers, also of those that are
//! too large or too small to be floats themselves.

use super::*;

/// An exact integer's square root and what is left, where the integer is
/// not negative.
pub(super) fn integer_sqrt(value: &BigInt) -> (BigInt, BigInt) {
    let root = value.sqrt();
    let rest = value - &root * &root;
    (root, rest)
}

/// The natural logarithm of a positive integer of any size: of its top 64
/// bits, and of the power of two that the rest is.
pub(super) fn ln_integer(value: &BigInt) -> f64 {
    let rest = value.bits().saturating_sub(64);
    let top = (value >> rest).to_f64().unwrap_or(f64::NAN);
    top.ln() + rest as f64 * std::f64::consts::LN_2
}

/// The square root, as a float, of a positive fraction that is itself too
/// large or too small to be a float: of its whole part after it is scaled
/// by a power of four to have bits enough, scaled back by the power of two.
pub(super) fn sqrt_ratio(value: &BigRational) -> f64 {
    let (numer, denom) = (value.numer(), value.denom());
    // So that the whole part of the scaled fraction has some 128 bits.
    let half = (128 + denom.bits()).saturating_sub(numer.bits()) / 2 + 1;
    let (root, _) = integer_sqrt(&((numer << (2 * half)) / denom));
    ratio_float(&fraction(&root, &(BigInt::one() << half)))
}

/// The square root of a real number that is not negative, as a float:
/// also of an exact one that is too large or too small to be a float
/// itself, though its root is not.
pub(super) fn float_sqrt(number: &Num) -> f64 {
    match number {
        Num::Exact(value) if !ratio_float(value).is_normal() => sqrt_ratio(value),
        other => other.float().sqrt(),
    }
}

/// The natural logarithm of a positive real number, as a float. An exact
/// one too large or too small for a float is taken apart first: the
/// logarithm of a fraction is that of its top less that of its bottom.
pub(super) fn float_ln(number: &Num) -> f64 {
    match number {
        Num::Exact(value) if value.is_positive() && !ratio_float(value).is_normal() => {
            ln_integer(value.numer()) - ln_integer(value.denom())
        }
        other => other.float().ln(),
    }
}

/// An exact square root of an exact number, where there is one.
pub(super) fn exact_sqrt(value: &BigRational) -> Option<BigRational> {
    if value.is_negative() {
        return None;
    }
    let (numer, rest) = integer_sqrt(value.numer());
    let (denom, rest_denom) = integer_sqrt(value.denom());
    // The roots of two numbers with no common divisor have none either.
    (rest.is_zero() && rest_denom.is_zero()).then(|| BigRational::new_raw(numer, denom))
}

/// An exact number to the power of an exact integer.
pub(super) fn exact_power(base: &BigRational, power: &BigInt) -> Result<Num, Error> {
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
pub(super) fn exact_root(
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
pub(super) fn integer_root(
    value: &BigInt,
    degree: u32,
    stop: &AtomicBool,
) -> Result<BigInt, Error> {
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
