//! Names and what they mean where they are written: the local variables,
//! the scopes that bind them, and the way from an identifier, with the
//! marks that macros gave it, to its binding.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::expand::Macro;
use crate::syntax::{Ident, Mark};
use crate::value::Symbol;

/// A local variable.
#[derive(Debug)]
pub struct Var {
    pub name: Symbol,
    /// The function whose frame holds the variable. It changes when a
    /// loop becomes part of the function around it.
    pub func: Cell<u32>,
    pub slot: Cell<u16>,
    /// Whether an inner function refers to it.
    pub captured: Cell<bool>,
    /// Whether `set!` assigns to it.
    pub mutated: Cell<bool>,
    /// Whether it is in scope before it has a value, as the variables of
    /// `letrec` and of definitions inside a body are.
    pub recursive: bool,
}

impl Var {
    /// Whether the variable lives in a cell of its own rather than in its
    /// slot: when closures share it and it changes after they were made.
    pub fn in_cell(&self) -> bool {
        self.captured.get() && (self.mutated.get() || self.recursive)
    }
}

#[derive(Debug, Clone)]
pub enum Binding {
    Var(Rc<Var>),
    Macro(Rc<Macro>),
}

/// The names visible at a place in the source, innermost first.
#[derive(Debug)]
pub struct Scope {
    parent: Option<Rc<Scope>>,
    bindings: RefCell<Vec<(Ident, Binding)>>,
}

pub(crate) type Env = Option<Rc<Scope>>;

impl Scope {
    pub(crate) fn child(parent: &Env) -> Rc<Scope> {
        Rc::new(Scope {
            parent: parent.clone(),
            bindings: RefCell::new(Vec::new()),
        })
    }

    pub(crate) fn bind(&self, ident: Ident, binding: Binding) {
        self.bindings.borrow_mut().push((ident, binding));
    }

    pub(crate) fn find(&self, ident: &Ident) -> Option<Binding> {
        // The latest binding of a name in a scope is the one that counts.
        self.bindings
            .borrow()
            .iter()
            .rev()
            .find(|(bound, _)| bound.same(ident))
            .map(|(_, binding)| binding.clone())
    }
}

/// What a name means where it is used.
pub(crate) enum Resolved {
    Var(Rc<Var>),
    Macro(Rc<Macro>),
    /// Not bound locally: a name of the top level.
    Global(Symbol),
}

pub(crate) fn resolve_in(ident: &Ident, env: &Env) -> Resolved {
    resolve_from(ident, env).0
}

/// What a name means, and for a name of the top level, the mark of the
/// macro whose text it was written in: `None` if it was written in the
/// code that is compiled, and not put there by a macro.
pub(crate) fn resolve_from(ident: &Ident, env: &Env) -> (Resolved, Option<Rc<Mark>>) {
    let mut scope = env.clone();
    while let Some(current) = scope {
        match current.find(ident) {
            Some(Binding::Var(var)) => return (Resolved::Var(var), None),
            Some(Binding::Macro(found)) => return (Resolved::Macro(found), None),
            None => scope = current.parent.clone(),
        }
    }
    // A name a macro introduced means what it meant where the macro was
    // defined.
    match &ident.mark {
        Some(mark) => {
            let written = Ident {
                name: ident.name,
                mark: mark.inner.clone(),
            };
            let (resolved, deeper) = resolve_from(&written, &mark.scope);
            (resolved, deeper.or_else(|| Some(mark.clone())))
        }
        None => (Resolved::Global(ident.name), None),
    }
}
