//! The Scheme that amacs is extended in.
//!
//! Source text is read into syntax with positions, macros are expanded and
//! names resolved, and the result is compiled to instructions for a stack
//! machine. The dialect is close to R7RS-small, with these differences:
//! there are coroutines and escape procedures rather than full
//! continuations; strings cannot be changed in place; complex numbers are
//! of floats only; and in place of libraries there are modules, which keep
//! names to a file, and parameters with keywords. `docs/scheme.md` says
//! the rest.
//!
//! Made to be changed while it runs: a new definition of a name is seen by
//! every caller at once, every procedure knows its name, documentation,
//! parameters and source, and errors say where they happened and how the
//! program got there.

mod builtins;
mod code;
mod codegen;
mod compile;
mod datum;
mod error;
mod expand;
mod fiber;
mod heap;
mod module;
mod printer;
mod reader;
mod scope;
mod source;
mod state;
mod symbol;
mod syntax;
mod value;
mod vm;

pub use error::{Error, ErrorKind, Report};
pub use source::Location;
pub use state::{Core, Rooted};
pub use value::{Foreign, Handle, Object, Symbol, Value};
pub use vm::{Carried, Outcome, Vm};

/// Definitions written in Scheme itself, loaded into every interpreter.
pub(crate) const PRELUDE: &str = include_str!("prelude.scm");

/// Runs something that may recurse deeply, on more stack if what is left is
/// little. Source code and data can be nested without limit. For the
/// program that embeds the interpreter too, where it walks into data.
pub fn deep<R>(run: impl FnOnce() -> R) -> R {
    stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, run)
}

/// The nearest float to a number: also to a big integer or a fraction,
/// which the program embedding the interpreter may have no other way to
/// take. `None` for what is no number.
pub fn exact_to_float(core: &Core, value: Value) -> Option<f64> {
    builtins::to_float(core, value)
}
