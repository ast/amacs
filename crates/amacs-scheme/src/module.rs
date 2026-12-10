//! Modules: a file's own names, kept apart from those of other files.
//!
//! A file that starts with `(module dired (export dired dired-jump))`
//! is the module `dired`. What it defines with `define`, `define-values`,
//! `define-record-type`, `define-syntax` or `define-syntax-rule` and does
//! not export is private: at the top level it is `dired:name`, and code of
//! the file that says `name` means that. Everything else stays as it is,
//! among it what other forms define, such as commands and options, which
//! are public by nature. A private name is still a name of the top level,
//! under its long name, so that `describe`, `apropos` and redefining it
//! work as for any other.
//!
//! The names are known before the file's forms are compiled, from a
//! reading of the rest of the file when the `module` form is compiled,
//! so that a procedure can use a private one defined further down.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::reader::read_next;
use crate::state::Core;
use crate::syntax::{Datum, Syntax};
use crate::value::Symbol;

#[derive(Debug)]
pub struct Module {
    pub name: Symbol,
    pub exports: HashSet<Symbol>,
    /// Each private name, and the name it has at the top level.
    pub private: RefCell<HashMap<Symbol, Symbol>>,
}

impl Module {
    /// The name a name of the module's code has at the top level.
    pub fn global(&self, name: Symbol) -> Symbol {
        self.private.borrow().get(&name).copied().unwrap_or(name)
    }

    /// Makes a name private, unless it is exported, and returns its name
    /// at the top level.
    pub fn make_private(&self, core: &mut Core, name: Symbol) -> Symbol {
        if self.exports.contains(&name) {
            return name;
        }
        if let Some(global) = self.private.borrow().get(&name) {
            return *global;
        }
        let global = core.symbols.intern(&format!(
            "{}:{}",
            core.symbols.name(self.name),
            core.symbols.name(name)
        ));
        self.private.borrow_mut().insert(name, global);
        global
    }
}

/// The names that the forms of a text from `pos` on define, as far as
/// can be told without running them. What cannot be read ends the
/// reading.
pub fn defined_names(core: &mut Core, file: u32, pos: usize) -> Vec<Symbol> {
    let Some(text) = core.sources.whole(file) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    // Read from the start, though only the forms from `pos` on count: a
    // `#!fold-case` before them says how their names are read.
    let (from, mut pos, mut fold_case) = (pos, 0, false);
    while let Ok(Some((form, after))) =
        read_next(&text, file, pos, &mut core.symbols, &mut fold_case)
    {
        pos = after;
        if after > from {
            defined_by(core, &form, &mut names);
        }
    }
    names
}

/// The names that one form defines, as far as can be told without
/// running it, added to `names`.
pub fn defined_by(core: &Core, form: &Syntax, names: &mut Vec<Symbol>) {
    let Some(items) = form.list() else {
        return;
    };
    let Some(head) = items.first().and_then(Syntax::ident) else {
        return;
    };
    let ident_name = |syntax: &Syntax| syntax.ident().map(|ident| ident.name);
    match core.symbols.name(head.name) {
        "begin" => {
            for item in &items[1..] {
                defined_by(core, item, names);
            }
        }
        "define" | "define-syntax-rule" => {
            // (define name ...), (define (name ...) ...), and curried
            // (define ((name a) b) ...).
            let mut target = items.get(1);
            while let Some(syntax) = target {
                match &syntax.datum {
                    Datum::Ident(ident) => {
                        names.push(ident.name);
                        break;
                    }
                    Datum::List(parts) | Datum::Dotted(parts, _) => target = parts.first(),
                    _ => break,
                }
            }
        }
        "define-syntax" => names.extend(items.get(1).and_then(ident_name)),
        "define-values" => {
            if let Some(formals) = items.get(1) {
                match &formals.datum {
                    Datum::Ident(ident) => names.push(ident.name),
                    Datum::List(parts) => names.extend(parts.iter().filter_map(ident_name)),
                    Datum::Dotted(parts, rest) => {
                        names.extend(parts.iter().filter_map(ident_name));
                        names.extend(ident_name(rest));
                    }
                    _ => {}
                }
            }
        }
        "define-record-type" => {
            // (define-record-type type (make field ...) type? (field get set) ...),
            // where the type may be written (type more ...).
            names.extend(items.get(1).and_then(|name| {
                ident_name(name).or_else(|| name.list()?.first().and_then(ident_name))
            }));
            if let Some(constructor) = items.get(2) {
                names.extend(
                    constructor
                        .list()
                        .and_then(|parts| parts.first())
                        .and_then(ident_name),
                );
                names.extend(ident_name(constructor));
            }
            names.extend(items.get(3).and_then(ident_name));
            for field in items.iter().skip(4) {
                if let Some(parts) = field.list() {
                    names.extend(parts.iter().skip(1).filter_map(ident_name));
                }
            }
        }
        _ => {}
    }
}
