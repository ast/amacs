//! The procedures of numbers, by their names.

use super::*;
use crate::builtins::{index, int, text};
use crate::reader::parse_number;
use crate::syntax::Datum;

#[allow(clippy::too_many_lines)]
pub(crate) fn install(core: &mut Core) {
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
