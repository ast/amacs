//! The reader: text to syntax.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};

use crate::builtins::numbers::fraction as lowest_terms;
use crate::error::Error;
use crate::source::Span;
use crate::symbol::Interner;
use crate::syntax::{Datum, Ident, Syntax};
use crate::value::EXACT_BITS;

/// The number that hex digits write, as in `\x41;`: digits only, where
/// the library would take a sign before them.
fn hex_number(digits: &str) -> Option<u32> {
    digits
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit())
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

struct Reader<'a> {
    text: &'a str,
    file: u32,
    pos: usize,
    symbols: &'a mut Interner,
    /// How many brackets are open.
    depth: usize,
    /// Whether names are read in lower case, after `#!fold-case`.
    fold_case: bool,
}

/// How deep brackets can be nested. Code that deep is a mistake, and what
/// works on the code can then count on an end to it.
const MAX_DEPTH: usize = 1000;

fn is_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '"' | ';' | '\'' | '`' | ',')
}

/// A text with case folded away, as `string-foldcase`, the comparisons
/// that ignore case and `#!fold-case` do: lower case, with the sharp s, the
/// final sigma and the long s, whose folding is not their lower case,
/// folded as Unicode says. Not all of Unicode's foldings: the few other
/// letters that it folds to something else than their lower case are
/// lower case here.
pub fn fold_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ς' => out.push('σ'),
            'ſ' => out.push('s'),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// A real number as it is read: exact, or a float.
enum Real {
    Exact(BigRational),
    Float(f64),
}

/// Reads a number written in `radix`, or `None` if the text is not one.
/// Prefixes may say another radix (`#x`, `#o`, `#b`, `#d`) and whether the
/// number is exact (`#e`) or not (`#i`), in either order. Exact numbers
/// that are not integers of 64 bits are [`Datum::Exact`].
pub fn parse_number(text: &str, radix: u32) -> Option<Datum> {
    let (mut text, mut radix) = (text, radix);
    let (mut radix_given, mut exactness) = (false, None);
    while let Some(prefix) = text.get(..2).filter(|prefix| prefix.starts_with('#')) {
        match prefix.to_ascii_lowercase().as_str() {
            "#x" | "#o" | "#b" | "#d" if !radix_given => {
                radix = match &prefix[1..].to_ascii_lowercase()[..] {
                    "x" => 16,
                    "o" => 8,
                    "b" => 2,
                    _ => 10,
                };
                radix_given = true;
            }
            "#e" if exactness.is_none() => exactness = Some(true),
            "#i" if exactness.is_none() => exactness = Some(false),
            _ => return None,
        }
        text = &text[2..];
    }
    // A real number first: in a radix above 18 the letter i is a digit,
    // and what ends in it is not for that a complex number.
    let Some(real) = parse_real(text, radix, exactness == Some(true)) else {
        return parse_complex(text, radix, exactness);
    };
    Some(match (real, exactness) {
        (Real::Float(value), Some(true)) => Datum::Exact(BigRational::from_float(value)?),
        (Real::Exact(value), Some(false)) => Datum::Float(value.to_f64()?),
        (Real::Exact(value), _) => exact_datum(value),
        (Real::Float(value), _) => Datum::Float(value),
    })
    .map(|datum| match datum {
        Datum::Exact(value) => exact_datum(value),
        other => other,
    })
}

/// A complex number: `1+2i`, `-i`, `3.5@0.25` (magnitude and angle).
/// Both parts become floats; a number whose imaginary part is zero is
/// real, as the datum it would otherwise be.
fn parse_complex(text: &str, radix: u32, exactness: Option<bool>) -> Option<Datum> {
    if exactness == Some(true) {
        return None;
    }
    let float = |text: &str| -> Option<f64> {
        let real = parse_real(text, radix, false)?;
        match real {
            Real::Float(value) => Some(value),
            Real::Exact(value) => value.to_f64(),
        }
    };
    let (re, im) = if let Some((magnitude, angle)) = text.split_once('@') {
        let (magnitude, angle) = (float(magnitude)?, float(angle)?);
        (magnitude * angle.cos(), magnitude * angle.sin())
    } else {
        let body = text.strip_suffix(['i', 'I'])?;
        // The imaginary part starts at the last sign that is not the
        // sign of an exponent.
        let bytes = body.as_bytes();
        let split = (0..bytes.len()).rev().find(|&at| {
            matches!(bytes[at], b'+' | b'-')
                && (at == 0 || radix != 10 || !matches!(bytes[at - 1], b'e' | b'E'))
        })?;
        let (real, imaginary) = body.split_at(split);
        let im = match imaginary {
            "+" => 1.0,
            "-" => -1.0,
            _ => float(imaginary)?,
        };
        let re = if real.is_empty() { 0.0 } else { float(real)? };
        (re, im)
    };
    Some(if im == 0.0 {
        Datum::Float(re)
    } else {
        Datum::Complex(re, im)
    })
}

/// An exact number as a datum: an integer where it is one of 64 bits.
pub fn exact_datum(value: BigRational) -> Datum {
    if value.is_integer()
        && let Some(small) = value.numer().to_i64()
    {
        return Datum::Int(small);
    }
    Datum::Exact(value)
}

fn parse_real(text: &str, radix: u32, exact_decimals: bool) -> Option<Real> {
    let (negative, digits) = match text.as_bytes().first()? {
        b'+' => (false, &text[1..]),
        b'-' => (true, &text[1..]),
        _ => (false, text),
    };
    let signed = digits.len() < text.len();
    if signed {
        match digits.to_ascii_lowercase().as_str() {
            "inf.0" => {
                return Some(Real::Float(if negative {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                }));
            }
            "nan.0" => return Some(Real::Float(f64::NAN)),
            _ => {}
        }
    }
    if digits.is_empty() {
        return None;
    }
    // No larger than an exact number may be. So many digits that it is
    // larger for certain, as a digit is at least so many bits, are not
    // read at all.
    let least_bits = u64::from(31 - radix.leading_zeros());
    let too_long = |digits: usize| (digits as u64).saturating_mul(least_bits) > EXACT_BITS + 64;
    let integer = |part: &str| {
        if part.is_empty() || too_long(part.len()) || !part.chars().all(|c| c.is_digit(radix)) {
            return None;
        }
        BigInt::parse_bytes(part.as_bytes(), radix).filter(|value| value.bits() <= EXACT_BITS)
    };
    let sign = |value: BigRational| if negative { -value } else { value };
    if let Some((top, bottom)) = digits.split_once('/') {
        let (top, bottom) = (integer(top)?, integer(bottom)?);
        if bottom.is_zero() {
            return None;
        }
        return Some(Real::Exact(sign(lowest_terms(&top, &bottom))));
    }
    if let Some(value) = integer(digits) {
        return Some(Real::Exact(sign(BigRational::from_integer(value))));
    }
    // An integer of more digits than are read is no number at all: not a
    // float in its place, which would be an infinity.
    if radix != 10 || digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // A decimal: digits, a point, more digits, and an exponent after any
    // of the markers e, s, f, d and l. It starts with a digit or the
    // point, which most names that are asked here do not.
    if !digits.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let lower = digits.to_ascii_lowercase();
    let (mantissa, exponent) = match lower.find(['e', 's', 'f', 'd', 'l']) {
        Some(at) => (&lower[..at], Some(&lower[at + 1..])),
        None => (lower.as_str(), None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let is_digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    if !is_digits(whole) || !is_digits(fraction) || (whole.is_empty() && fraction.is_empty()) {
        return None;
    }
    let exponent: i64 = match exponent {
        Some(exponent) => {
            let unsigned = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            if unsigned.is_empty() || !is_digits(unsigned) {
                return None;
            }
            // More than fits is as good as the most that fits: the number
            // is an infinity or zero either way.
            exponent.parse().unwrap_or(if exponent.starts_with('-') {
                i64::MIN
            } else {
                i64::MAX
            })
        }
        None => 0,
    };
    if exact_decimals {
        if too_long(whole.len() + fraction.len()) {
            return None;
        }
        let digits = BigInt::parse_bytes(format!("{whole}{fraction}").as_bytes(), 10)?;
        let scale = exponent.saturating_sub(fraction.len() as i64);
        // A power of ten has more than three bits to the digit: one of
        // more digits is too large for certain.
        let tens = u32::try_from(scale.unsigned_abs())
            .ok()
            .filter(|tens| u64::from(*tens) <= EXACT_BITS / 3)?;
        let power = BigInt::from(10).pow(tens);
        let value = if scale >= 0 {
            BigRational::from_integer(digits * power)
        } else {
            lowest_terms(&digits, &power)
        };
        if value.numer().bits().max(value.denom().bits()) > EXACT_BITS {
            return None;
        }
        return Some(Real::Exact(sign(value)));
    }
    let shaped = format!(
        "{}{whole}.{fraction}e{exponent}",
        if negative { "-" } else { "" }
    );
    shaped.parse().ok().map(Real::Float)
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn span(&self, start: usize) -> Span {
        Span {
            file: self.file,
            start: start as u32,
            end: self.pos as u32,
        }
    }

    fn error(&self, start: usize, message: &str) -> Error {
        Error::new(message).at(self.span(start))
    }

    /// Passes over a directive if it is what comes next: its name, with
    /// nothing after it that would make it another name.
    fn directive(&mut self, name: &str) -> bool {
        let Some(after) = self.text[self.pos..].strip_prefix(name) else {
            return false;
        };
        if after.chars().next().is_some_and(|c| !is_delimiter(c)) {
            return false;
        }
        self.pos += name.len();
        true
    }

    /// Skips whitespace and comments. Fails on a comment that never ends.
    fn skip_blanks(&mut self) -> Result<(), Error> {
        loop {
            let start = self.pos;
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    self.bump();
                }
                Some(';') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.bump();
                    }
                }
                Some('#') if self.text[self.pos..].starts_with("#|") => {
                    self.pos += 2;
                    let mut depth = 1;
                    while depth > 0 {
                        if self.text[self.pos..].starts_with("|#") {
                            self.pos += 2;
                            depth -= 1;
                        } else if self.text[self.pos..].starts_with("#|") {
                            self.pos += 2;
                            depth += 1;
                        } else if self.bump().is_none() {
                            return Err(self.error(start, "this comment is never closed"));
                        }
                    }
                }
                // Directives that say how names are read from here on.
                Some('#') if self.directive("#!fold-case") => self.fold_case = true,
                Some('#') if self.directive("#!no-fold-case") => self.fold_case = false,
                Some('#') if self.text[self.pos..].starts_with("#;") => {
                    self.pos += 2;
                    // The datum after it is read and dropped.
                    self.skip_blanks()?;
                    if self.peek().is_some_and(|c| c == ')' || c == ']') {
                        return Err(self.error(start, "nothing follows #; to comment out"));
                    }
                    if self.datum()?.is_none() {
                        return Err(self.error(start, "nothing follows #; to comment out"));
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// Reads up to the next delimiter.
    fn token(&mut self) -> &str {
        let start = self.pos;
        while self.peek().is_some_and(|c| !is_delimiter(c)) {
            self.bump();
        }
        &self.text[start..self.pos]
    }

    fn list(&mut self, start: usize, close: char) -> Result<Syntax, Error> {
        let mut items = Vec::new();
        loop {
            self.skip_blanks()?;
            let here = self.pos;
            match self.peek() {
                None => return Err(self.error(start, "this bracket is never closed")),
                Some(c @ (')' | ']')) => {
                    self.bump();
                    if c != close {
                        return Err(self.error(
                            here,
                            &format!("expected `{close}` to close the bracket, found `{c}`"),
                        ));
                    }
                    return Ok(Syntax::new(Datum::List(items), self.span(start)));
                }
                // A dot on its own, before the last element.
                Some('.')
                    if self.text[self.pos + 1..]
                        .chars()
                        .next()
                        .is_none_or(is_delimiter) =>
                {
                    self.bump();
                    self.skip_blanks()?;
                    if self.peek().is_some_and(|c| c == ')' || c == ']') {
                        return Err(self.error(here, "nothing follows the dot"));
                    }
                    let Some(tail) = self.datum()? else {
                        return Err(self.error(here, "nothing follows the dot"));
                    };
                    self.skip_blanks()?;
                    if self.bump() != Some(close) {
                        return Err(self.error(here, "one datum must follow the dot"));
                    }
                    if items.is_empty() {
                        return Err(self.error(here, "nothing comes before the dot"));
                    }
                    // `(a . (b c))` is the list `(a b c)`.
                    return Ok(match tail.datum {
                        Datum::List(rest) => {
                            items.extend(rest);
                            Syntax::new(Datum::List(items), self.span(start))
                        }
                        Datum::Dotted(rest, last) => {
                            items.extend(rest);
                            Syntax::new(Datum::Dotted(items, last), self.span(start))
                        }
                        _ => Syntax::new(Datum::Dotted(items, Box::new(tail)), self.span(start)),
                    });
                }
                Some(_) => match self.datum()? {
                    Some(item) => items.push(item),
                    None => return Err(self.error(start, "this bracket is never closed")),
                },
            }
        }
    }

    fn string(&mut self, start: usize) -> Result<Syntax, Error> {
        let mut out = String::new();
        loop {
            match self.bump() {
                None => return Err(self.error(start, "this string is never closed")),
                Some('"') => break,
                Some('\\') => {
                    let escape = self.pos - 1;
                    match self.bump() {
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some('r') => out.push('\r'),
                        Some('a') => out.push('\u{7}'),
                        Some('b') => out.push('\u{8}'),
                        Some('0') => out.push('\0'),
                        Some('e') => out.push('\u{1b}'),
                        Some(c @ ('"' | '\\' | '|')) => out.push(c),
                        Some('x') => {
                            let digits_start = self.pos;
                            while self.peek().is_some_and(|c| c != ';' && c != '"') {
                                self.bump();
                            }
                            let digits = &self.text[digits_start..self.pos];
                            let c = hex_number(digits)
                                .and_then(char::from_u32)
                                .filter(|_| self.peek() == Some(';'));
                            let Some(c) = c else {
                                return Err(
                                    self.error(escape, "a char escape is written \\x41; in hex")
                                );
                            };
                            self.bump();
                            out.push(c);
                        }
                        // A backslash at the end of a line continues the
                        // string on the next, without the indentation.
                        Some(c) if c == '\n' || c == '\r' || c == ' ' || c == '\t' => {
                            let rest = &self.text[self.pos - 1..];
                            let line_end = rest.find('\n');
                            // The line may end as in a file from Windows.
                            let only_blanks = line_end.is_some_and(|end| {
                                let line = &rest[..end];
                                line.strip_suffix('\r')
                                    .unwrap_or(line)
                                    .chars()
                                    .all(|c| c == ' ' || c == '\t')
                            });
                            if !only_blanks {
                                return Err(self.error(escape, "unknown escape in a string"));
                            }
                            self.pos += line_end.unwrap_or(0);
                            while self.peek().is_some_and(|c| c == ' ' || c == '\t') {
                                self.bump();
                            }
                        }
                        _ => return Err(self.error(escape, "unknown escape in a string")),
                    }
                }
                Some(c) => out.push(c),
            }
        }
        Ok(Syntax::new(Datum::Str(out.into()), self.span(start)))
    }

    fn hash(&mut self, start: usize) -> Result<Syntax, Error> {
        // Past the `#`.
        match self.peek() {
            Some('u') if self.text[self.pos..].starts_with("u8(") => {
                self.pos += 3;
                let list = self.list(start, ')')?;
                let Datum::List(items) = list.datum else {
                    return Err(self.error(start, "a bytevector cannot have a dot in it"));
                };
                let bytes = items
                    .iter()
                    .map(|item| match item.datum {
                        Datum::Int(byte) => u8::try_from(byte).ok(),
                        _ => None,
                    })
                    .collect::<Option<Vec<u8>>>()
                    .ok_or_else(|| self.error(start, "a bytevector holds numbers from 0 to 255"))?;
                Ok(Syntax::new(Datum::Bytevector(bytes), self.span(start)))
            }
            Some('(') => {
                self.bump();
                let list = self.list(start, ')')?;
                let Datum::List(items) = list.datum else {
                    return Err(self.error(start, "a vector cannot have a dot in it"));
                };
                Ok(Syntax::new(Datum::Vector(items), self.span(start)))
            }
            Some('\\') => {
                self.bump();
                // The char itself may be a delimiter, as in `#\(`.
                let first = self
                    .bump()
                    .ok_or_else(|| self.error(start, "no char follows #\\"))?;
                let rest = self.token();
                let name = format!("{first}{rest}");
                let c = match name.as_str() {
                    _ if rest.is_empty() => first,
                    "space" => ' ',
                    "newline" | "linefeed" | "nl" => '\n',
                    "tab" => '\t',
                    "return" => '\r',
                    "null" | "nul" => '\0',
                    "alarm" => '\u{7}',
                    "backspace" => '\u{8}',
                    "delete" | "rubout" => '\u{7f}',
                    "escape" | "altmode" => '\u{1b}',
                    hex if first == 'x' || first == 'U' || first == 'u' => hex_number(&hex[1..])
                        .and_then(char::from_u32)
                        .ok_or_else(|| self.error(start, "no such char"))?,
                    _ => return Err(self.error(start, "no such char")),
                };
                Ok(Syntax::new(Datum::Char(c), self.span(start)))
            }
            Some(':') => {
                self.bump();
                let name = self.token().to_owned();
                if name.is_empty() {
                    return Err(self.error(start, "a keyword needs a name after #:"));
                }
                // Folded as the names are that it is to match.
                let name = if self.fold_case {
                    fold_case(&name)
                } else {
                    name
                };
                let symbol = self.symbols.intern(&name);
                Ok(Syntax::new(Datum::Keyword(symbol), self.span(start)))
            }
            _ => {
                self.pos = start;
                let token = self.token().to_owned();
                let datum = match token.as_str() {
                    "#t" | "#true" => Datum::Bool(true),
                    "#f" | "#false" => Datum::Bool(false),
                    other => parse_number(other, 10)
                        .ok_or_else(|| self.error(start, &format!("unknown syntax: {other}")))?,
                };
                Ok(Syntax::new(datum, self.span(start)))
            }
        }
    }

    /// Reads one datum, or `None` at the end of the text.
    fn datum(&mut self) -> Result<Option<Syntax>, Error> {
        if self.depth >= MAX_DEPTH {
            return Err(self.error(self.pos, "brackets are nested too deeply"));
        }
        self.depth += 1;
        let datum = crate::deep(|| self.datum_here());
        self.depth -= 1;
        datum
    }

    fn datum_here(&mut self) -> Result<Option<Syntax>, Error> {
        self.skip_blanks()?;
        let start = self.pos;
        let Some(c) = self.peek() else {
            return Ok(None);
        };
        let quoted = |reader: &mut Self, name: &str, len: usize| -> Result<Syntax, Error> {
            reader.pos += len;
            let head = reader.symbols.intern(name);
            let Some(inner) = reader.datum()? else {
                return Err(reader.error(start, "nothing follows the quote"));
            };
            let head = Syntax::new(Datum::Ident(Ident::plain(head)), reader.span(start));
            Ok(Syntax::new(
                Datum::List(vec![head, inner]),
                reader.span(start),
            ))
        };
        let syntax = match c {
            '(' => {
                self.bump();
                self.list(start, ')')?
            }
            '[' => {
                self.bump();
                self.list(start, ']')?
            }
            ')' | ']' => {
                self.bump();
                return Err(self.error(start, "this closes a bracket that was never opened"));
            }
            '"' => {
                self.bump();
                self.string(start)?
            }
            '\'' => quoted(self, "quote", 1)?,
            '`' => quoted(self, "quasiquote", 1)?,
            ',' if self.text[self.pos..].starts_with(",@") => quoted(self, "unquote-splicing", 2)?,
            ',' => quoted(self, "unquote", 1)?,
            '#' => {
                self.bump();
                self.hash(start)?
            }
            '|' => {
                // A symbol with any chars in it, between bars, where a
                // backslash starts an escape as in a string.
                self.bump();
                let mut name = String::new();
                loop {
                    match self.bump() {
                        None => return Err(self.error(start, "this symbol is never closed")),
                        Some('|') => break,
                        Some('\\') => {
                            let escape = self.pos - 1;
                            match self.bump() {
                                Some('n') => name.push('\n'),
                                Some('t') => name.push('\t'),
                                Some('r') => name.push('\r'),
                                Some('a') => name.push('\u{7}'),
                                Some('b') => name.push('\u{8}'),
                                Some('x') => {
                                    let digits_start = self.pos;
                                    while self.peek().is_some_and(|c| c != ';' && c != '|') {
                                        self.bump();
                                    }
                                    let c = hex_number(&self.text[digits_start..self.pos])
                                        .and_then(char::from_u32)
                                        .filter(|_| self.peek() == Some(';'));
                                    let Some(c) = c else {
                                        return Err(self.error(
                                            escape,
                                            "a char escape is written \\x41; in hex",
                                        ));
                                    };
                                    self.bump();
                                    name.push(c);
                                }
                                Some(c) => name.push(c),
                                None => {
                                    return Err(self.error(start, "this symbol is never closed"));
                                }
                            }
                        }
                        Some(c) => name.push(c),
                    }
                }
                let symbol = self.symbols.intern(&name);
                Syntax::new(Datum::Ident(Ident::plain(symbol)), self.span(start))
            }
            _ => {
                let token = self.token().to_owned();
                if token == "." {
                    return Err(
                        self.error(start, "a dot belongs between the last two items of a list")
                    );
                }
                let datum = match parse_number(&token, 10) {
                    Some(number) => number,
                    // Digits and nothing else are a number, and not the
                    // name that other things which are no number are.
                    None if Some(token.strip_prefix(['+', '-']).unwrap_or(&token)).is_some_and(
                        |digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
                    ) =>
                    {
                        return Err(
                            self.error(start, "the number is too large for an exact number")
                        );
                    }
                    None if self.fold_case => {
                        Datum::Ident(Ident::plain(self.symbols.intern(&fold_case(&token))))
                    }
                    None => Datum::Ident(Ident::plain(self.symbols.intern(&token))),
                };
                Syntax::new(datum, self.span(start))
            }
        };
        Ok(Some(syntax))
    }
}

/// Reads the next datum in a text from a position, and gives it with the
/// position after it; `None` at the end. `file` is the text's number among
/// the sources, which the positions will refer to. `fold_case` is whether
/// names are read without regard to case, which `#!fold-case` in the text
/// turns on for all that follows it: whoever reads a text datum by datum
/// keeps it from one to the next.
pub fn read_next(
    text: &str,
    file: u32,
    pos: usize,
    symbols: &mut Interner,
    fold_case: &mut bool,
) -> Result<Option<(Syntax, usize)>, Error> {
    let mut reader = Reader {
        text,
        file,
        pos,
        symbols,
        depth: 0,
        fold_case: *fold_case,
    };
    let datum = reader.datum();
    *fold_case = reader.fold_case;
    Ok(datum?.map(|datum| (datum, reader.pos)))
}

/// Reads every datum in a text.
#[cfg(test)]
pub fn read_all(text: &str, file: u32, symbols: &mut Interner) -> Result<Vec<Syntax>, Error> {
    let mut forms = Vec::new();
    let (mut pos, mut fold_case) = (0, false);
    while let Some((form, after)) = read_next(text, file, pos, symbols, &mut fold_case)? {
        forms.push(form);
        pos = after;
    }
    Ok(forms)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The datum written back out, to compare what was understood.
    fn show(syntax: &Syntax, symbols: &Interner) -> String {
        match &syntax.datum {
            Datum::Bool(true) => "#t".to_owned(),
            Datum::Bool(false) => "#f".to_owned(),
            Datum::Int(value) => value.to_string(),
            Datum::Float(value) => format!("{value:?}"),
            Datum::Char(c) => format!("#\\{c}"),
            Datum::Str(text) => format!("{text:?}"),
            Datum::Ident(ident) => symbols.name(ident.name).to_owned(),
            Datum::Keyword(name) => format!("#:{}", symbols.name(*name)),
            Datum::Bytevector(bytes) => format!("#u8{bytes:?}"),
            Datum::Exact(value) => value.to_string(),
            Datum::Complex(re, im) => crate::printer::complex_string(*re, *im),
            Datum::List(items) => {
                let items: Vec<String> = items.iter().map(|item| show(item, symbols)).collect();
                format!("({})", items.join(" "))
            }
            Datum::Dotted(items, tail) => {
                let items: Vec<String> = items.iter().map(|item| show(item, symbols)).collect();
                format!("({} . {})", items.join(" "), show(tail, symbols))
            }
            Datum::Vector(items) => {
                let items: Vec<String> = items.iter().map(|item| show(item, symbols)).collect();
                format!("#({})", items.join(" "))
            }
        }
    }

    fn read(text: &str) -> String {
        let mut symbols = Interner::default();
        match read_all(text, 0, &mut symbols) {
            Ok(forms) => forms
                .iter()
                .map(|form| show(form, &symbols))
                .collect::<Vec<_>>()
                .join(" "),
            Err(error) => format!("error at {}: {}", error.span.unwrap().start, error.message),
        }
    }

    #[test]
    fn data_are_read() {
        assert_eq!(read("(a [b 1] . c)"), "(a (b 1) . c)");
        assert_eq!(read("(a . (b c))"), "(a b c)");
        assert_eq!(
            read("'a `(b ,c ,@d)"),
            "(quote a) (quasiquote (b (unquote c) (unquote-splicing d)))"
        );
        assert_eq!(read("#(1 #t #false) #:key"), "#(1 #t #f) #:key");
        assert_eq!(read(r#""a\n\"b\"\x41;""#), r#""a\n\"b\"A""#);
        assert_eq!(read("\"one \\\n   two\""), "\"one two\"");
        assert_eq!(
            read(r"#\a #\space #\( #\x41 #\newline"),
            "#\\a #\\  #\\( #\\A #\\\n"
        );
        assert_eq!(read("|hello world| ... -> a.b"), "hello world ... -> a.b");
    }

    #[test]
    fn numbers_are_told_from_symbols() {
        assert_eq!(
            read("1 -2 +3 1.5 -.5 1e3 1s3 #x1F #b101 1/2 4/2 #x#e1/A #e1.5"),
            "1 -2 3 1.5 -0.5 1000.0 1000.0 31 5 1/2 2 1/10 3/2"
        );
        assert_eq!(
            read("+ - ... 1+ -a +inf.0 1.2.3 e"),
            "+ - ... 1+ -a inf 1.2.3 e"
        );
        assert_eq!(
            read("#e1.0 #i2 99999999999999999999 +InF.0"),
            "1 2.0 99999999999999999999 inf"
        );
    }

    #[test]
    fn comments_are_skipped() {
        assert_eq!(read("a ; b\n c #| d #| e |# f |# g #;(h i) j"), "a c g j");
    }

    #[test]
    fn mistakes_are_reported_where_they_are() {
        assert_eq!(read("(a (b)"), "error at 0: this bracket is never closed");
        assert_eq!(
            read("(a))"),
            "error at 3: this closes a bracket that was never opened"
        );
        assert_eq!(
            read("(a ]"),
            "error at 3: expected `)` to close the bracket, found `]`"
        );
        assert_eq!(read("\"abc"), "error at 0: this string is never closed");
        assert_eq!(read("(. a)"), "error at 1: nothing comes before the dot");
        assert_eq!(read("#|"), "error at 0: this comment is never closed");
        assert_eq!(read("#\\nosuch"), "error at 0: no such char");
        assert_eq!(read("#z"), "error at 0: unknown syntax: #z");
    }

    #[test]
    fn positions_cover_each_datum() {
        let mut symbols = Interner::default();
        let forms = read_all("  (ab  cd)", 3, &mut symbols).unwrap();
        assert_eq!((forms[0].span.start, forms[0].span.end), (2, 10));
        let inner = forms[0].list().unwrap();
        assert_eq!((inner[1].span.start, inner[1].span.end), (7, 9));
        assert_eq!(inner[1].span.file, 3);
    }
}
