//! Between code and data: syntax as the value that `quote` gives, and a
//! value as the syntax that `eval` compiles. The two are each other's
//! inverse for all that can be written.

use crate::error::Error;
use crate::source::Span;
use crate::state::Core;
use crate::syntax::{Datum, Ident, Syntax};
use crate::value::{Object, Value};

impl Core {
    /// The value that a piece of syntax is when quoted.
    pub fn datum_value(&mut self, syntax: &Syntax) -> Value {
        crate::deep(|| self.datum_value_here(syntax))
    }

    fn datum_value_here(&mut self, syntax: &Syntax) -> Value {
        match &syntax.datum {
            Datum::Bool(value) => Value::Bool(*value),
            Datum::Int(value) => Value::Int(*value),
            Datum::Float(value) => Value::Float(*value),
            Datum::Char(value) => Value::Char(*value),
            Datum::Str(text) => Value::Obj(self.heap.alloc(Object::Str(text.to_string()))),
            Datum::Ident(ident) => Value::Sym(ident.name),
            Datum::Keyword(name) => {
                // A keyword is a symbol whose name starts with `#:`.
                let name = format!("#:{}", self.symbols.name(*name));
                Value::Sym(self.symbols.intern(&name))
            }
            Datum::List(items) => {
                let mut list = Value::Nil;
                for item in items.iter().rev() {
                    let car = self.datum_value(item);
                    list = Value::Obj(self.heap.alloc(Object::Pair(car, list)));
                }
                list
            }
            Datum::Dotted(items, tail) => {
                let mut list = self.datum_value(tail);
                for item in items.iter().rev() {
                    let car = self.datum_value(item);
                    list = Value::Obj(self.heap.alloc(Object::Pair(car, list)));
                }
                list
            }
            Datum::Vector(items) => {
                let items = items.iter().map(|item| self.datum_value(item)).collect();
                Value::Obj(self.heap.alloc(Object::Vector(items)))
            }
            Datum::Bytevector(bytes) => {
                Value::Obj(self.heap.alloc(Object::Bytevector(bytes.clone())))
            }
            Datum::Exact(value) => {
                Value::Obj(self.heap.alloc(Object::Exact(Box::new(value.clone()))))
            }
            Datum::Complex(re, im) => Value::Obj(self.heap.alloc(Object::Complex(*re, *im))),
        }
    }
}

impl Core {
    /// A value as source code, for `eval`.
    pub fn value_syntax(&mut self, value: Value) -> Result<Syntax, Error> {
        self.value_syntax_at(value, 0)
    }

    fn value_syntax_at(&mut self, value: Value, depth: usize) -> Result<Syntax, Error> {
        // The same limit as for code that is read.
        if depth > 1000 {
            return Err(Error::new("eval: this code is nested too deeply"));
        }
        let span = Span {
            file: crate::state::NO_FILE,
            start: 0,
            end: 0,
        };
        let datum = match value {
            Value::Nil => Datum::List(Vec::new()),
            Value::Bool(value) => Datum::Bool(value),
            Value::Int(value) => Datum::Int(value),
            Value::Float(value) => Datum::Float(value),
            Value::Char(value) => Datum::Char(value),
            // A keyword is a symbol whose name starts with `#:`, as
            // `datum_value` makes it: in code it is a keyword again.
            Value::Sym(name) => match self.symbols.name(name).strip_prefix("#:") {
                Some(keyword) if !keyword.is_empty() => {
                    let keyword = keyword.to_owned();
                    Datum::Keyword(self.symbols.intern(&keyword))
                }
                _ => Datum::Ident(Ident::plain(name)),
            },
            Value::Void | Value::Unbound | Value::Eof => {
                return Err(Error::new("eval: this value cannot be written as code")
                    .with_irritants(vec![value]));
            }
            Value::Obj(handle) => match self.heap.get(handle) {
                Object::Str(text) => Datum::Str(text.as_str().into()),
                Object::Bytevector(bytes) => Datum::Bytevector(bytes.clone()),
                Object::Exact(value) => Datum::Exact((**value).clone()),
                Object::Complex(re, im) => Datum::Complex(*re, *im),
                Object::Vector(items) => {
                    let items = items.clone();
                    Datum::Vector(
                        items
                            .into_iter()
                            .map(|item| crate::deep(|| self.value_syntax_at(item, depth + 1)))
                            .collect::<Result<_, _>>()?,
                    )
                }
                Object::Pair(..) => {
                    let mut items = Vec::new();
                    let mut rest = value;
                    while let Some((car, cdr)) = self.as_pair(rest) {
                        items.push(crate::deep(|| self.value_syntax_at(car, depth + 1))?);
                        rest = cdr;
                        if items.len() > self.heap.len() {
                            return Err(Error::new("eval: the code is a list that never ends"));
                        }
                    }
                    match rest {
                        Value::Nil => Datum::List(items),
                        tail => {
                            Datum::Dotted(items, Box::new(self.value_syntax_at(tail, depth + 1)?))
                        }
                    }
                }
                _ => {
                    return Err(Error::new("eval: this value cannot be written as code")
                        .with_irritants(vec![value]));
                }
            },
        };
        Ok(Syntax::new(datum, span))
    }
}
