//! Complex numbers: a real and an imaginary part that are floats.

use super::*;

pub(super) fn is_complex(core: &Core, value: Value) -> bool {
    matches!(value, Value::Obj(_)) && matches!(core.object(value), Some(Object::Complex(..)))
}

pub(super) fn any_complex(core: &Core, args: &[Value]) -> bool {
    args.iter().any(|arg| is_complex(core, *arg))
}

/// A complex number as a value: a float if its imaginary part is zero.
pub(super) fn complex_value(core: &mut Core, z: C) -> Value {
    if z.1 == 0.0 {
        Value::Float(z.0)
    } else {
        core.alloc(Object::Complex(z.0, z.1))
    }
}

/// The parts of a value that is a complex number.
pub(super) fn complex_of(core: &Core, value: Value) -> Option<C> {
    match core.object(value) {
        Some(Object::Complex(re, im)) if matches!(value, Value::Obj(_)) => Some(C(*re, *im)),
        _ => None,
    }
}

/// A complex number: the real and the imaginary part.
#[derive(Clone, Copy)]
pub(super) struct C(pub(super) f64, pub(super) f64);

impl C {
    pub(super) fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }

    pub(super) fn sub(self, o: C) -> C {
        C(self.0 - o.0, self.1 - o.1)
    }

    pub(super) fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }

    /// Division by Smith's method, with the numbers halved where a step
    /// of it is too large for a float though the result is not.
    pub(super) fn div(self, o: C) -> C {
        let result = self.smith(o);
        let finite = |z: C| z.0.is_finite() && z.1.is_finite();
        if !finite(result) && finite(self) && finite(o) && (o.0 != 0.0 || o.1 != 0.0) {
            return self.scale(0.5).smith(o.scale(0.5));
        }
        result
    }

    pub(super) fn smith(self, o: C) -> C {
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

    pub(super) fn scale(self, k: f64) -> C {
        C(self.0 * k, self.1 * k)
    }

    pub(super) fn magnitude(self) -> f64 {
        self.0.hypot(self.1)
    }

    pub(super) fn angle(self) -> f64 {
        self.1.atan2(self.0)
    }

    pub(super) fn exp(self) -> C {
        let m = self.0.exp();
        C(m * self.1.cos(), m * self.1.sin())
    }

    pub(super) fn ln(self) -> C {
        C(self.magnitude().ln(), self.angle())
    }

    pub(super) fn sqrt(self) -> C {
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

    pub(super) fn sin(self) -> C {
        C(self.0.sin() * self.1.cosh(), self.0.cos() * self.1.sinh())
    }

    pub(super) fn cos(self) -> C {
        C(self.0.cos() * self.1.cosh(), -self.0.sin() * self.1.sinh())
    }

    /// The tangent, by way of the hyperbolic tangent of the number times
    /// i, which comes to 1 for a large imaginary part where the sine and
    /// the cosine both go beyond what a float holds.
    pub(super) fn tan(self) -> C {
        // tanh(a + bi) = (tanh a + i tan b) / (1 + i tanh a tan b), and
        // tan z = -i tanh(iz), where iz = -im + i re.
        let (t, tangent) = ((-self.1).tanh(), self.0.tan());
        let C(re, im) = C(t, tangent).div(C(1.0, t * tangent));
        C(im, -re)
    }

    pub(super) fn i_times(self) -> C {
        C(-self.1, self.0)
    }

    pub(super) fn conjugate(self) -> C {
        C(self.0, -self.1)
    }

    /// The roots of one less the number and of one more than it, which
    /// the inverse sine and cosine are made of. The square of the number
    /// is never taken: it is beyond a float for a large number, and
    /// nothing beside the one for a small.
    pub(super) fn roots_about_one(self) -> (C, C) {
        let one = C(1.0, 0.0);
        (one.sub(self).sqrt(), one.add(self).sqrt())
    }

    // The three that follow are Kahan's, from "Branch cuts for complex
    // elementary functions" (1987).

    pub(super) fn asin(self) -> C {
        let (less, more) = self.roots_about_one();
        C(
            self.0.atan2(less.mul(more).0),
            less.conjugate().mul(more).1.asinh(),
        )
    }

    pub(super) fn acos(self) -> C {
        let (less, more) = self.roots_about_one();
        C(
            2.0 * less.0.atan2(more.0),
            more.conjugate().mul(less).1.asinh(),
        )
    }

    pub(super) fn atan(self) -> C {
        // -i atanh(iz), and of w = x + iy the inverse hyperbolic tangent
        // is a quarter of ln(1 + 4x / ((1 - x)^2 + y^2)) with half the
        // angle of the point (1 - x)(1 + x) - y^2, 2y.
        let C(x, y) = self.i_times();
        let re = (4.0 * x / ((1.0 - x) * (1.0 - x) + y * y)).ln_1p() / 4.0;
        let im = (2.0 * y).atan2((1.0 - x) * (1.0 + x) - y * y) / 2.0;
        C(im, -re)
    }

    /// A power by repeated squaring, for a whole number of times.
    pub(super) fn powi(self, n: i64) -> C {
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

    pub(super) fn pow(self, power: C) -> C {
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
pub(super) fn parts(core: &Core, who: &str, value: Value) -> Result<(C, bool), Error> {
    match core.object(value) {
        Some(Object::Complex(re, im)) if matches!(value, Value::Obj(_)) => Ok((C(*re, *im), false)),
        _ => match real(core, value) {
            Some(number) => Ok((C(number.float(), 0.0), true)),
            None => Err(wrong(core, who, "a number", value)),
        },
    }
}

pub(super) fn complex_arg(core: &Core, who: &str, value: Value) -> Result<C, Error> {
    Ok(parts(core, who, value)?.0)
}

/// Adds, subtracts, multiplies or divides numbers, one of which at least
/// is complex. A real operand scales instead of being taken for a complex
/// number, so that infinities and zeros do not turn into not-a-numbers.
pub(super) fn complex_fold(core: &mut Core, op: Fold, args: &[Value]) -> Result<Value, Error> {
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

/// What numbers of which one at least is complex are folded with.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Fold {
    Add,
    Sub,
    Mul,
    Div,
}

impl Fold {
    pub(super) fn name(self) -> &'static str {
        match self {
            Fold::Add => "+",
            Fold::Sub => "-",
            Fold::Mul => "*",
            Fold::Div => "/",
        }
    }
}
