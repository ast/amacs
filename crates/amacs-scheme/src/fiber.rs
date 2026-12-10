//! A thread of execution: a stack, the calls in progress on it, and the
//! handlers for errors. The machine runs one fiber at a time; coroutines
//! are fibers that are waiting.

use std::rc::Rc;

use crate::code::Proto;
use crate::heap::Marker;
use crate::value::{Handle, Value};

/// What to do when a call returns, besides returning.
#[derive(Debug, Clone)]
pub enum Cleanup {
    None,
    /// The call put something on the list of handlers that is there for
    /// as long as it runs: the body of a form that handles or of a
    /// `dynamic-wind`, or a handler called where the error is, with the
    /// mark that says it runs. Take that off. It is the last on the list:
    /// what the call itself put there, it took off the same way.
    PopHandler,
    /// The call was a handler that was given what cannot be continued
    /// from: when it returns, that goes on to the handlers outside it.
    Reraise(Value),
    /// The call was what a `dynamic-wind` does on the way out of
    /// something raised, which goes on leaving when the call returns.
    Leave(Value),
}

/// A call in progress.
#[derive(Debug)]
pub struct Frame {
    pub closure: Handle,
    pub proto: Rc<Proto>,
    /// The next instruction.
    pub pc: usize,
    /// Where on the stack the call's local variables start. The closure
    /// itself is in the slot before.
    pub base: usize,
    pub cleanup: Cleanup,
}

/// What a call that catches takes of what is raised.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Takes {
    /// Everything but escapes, as `guard` does.
    Errors,
    /// The escape with this tag, as the call of `call/cc` that made the
    /// escape procedure does.
    Escape(Value),
}

/// Something that is in force while a call is in progress, and that what
/// is raised meets on its way out, innermost first.
#[derive(Debug, Clone)]
pub enum Handler {
    /// Unwind to a call and call a procedure with what was raised there.
    Catch {
        /// Number of frames to keep.
        frames: usize,
        /// Where on the stack the result goes.
        slot: usize,
        handler: Value,
        takes: Takes,
    },
    /// Call a procedure with the error where it was raised.
    Procedure(Value),
    /// A procedure of `with-exception-handler` is running, the one at
    /// this place in the list. It and the handlers after it are not for
    /// the errors of its own code, which go to those before it. Nothing
    /// is unwound while it runs: what the code that raised had set up is
    /// still there, for it to return to or to leave.
    Running(usize),
    /// The body of a `dynamic-wind`: when the call is left by something
    /// raised, `after` is called on the way. It takes nothing.
    Wind {
        frames: usize,
        slot: usize,
        after: Value,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FiberState {
    /// Made but not started: its stack holds the procedure to call.
    New,
    Running,
    /// Waiting to be resumed.
    Suspended,
    Done,
}

#[derive(Debug)]
pub struct Fiber {
    pub stack: Vec<Value>,
    pub frames: Vec<Frame>,
    pub handlers: Vec<Handler>,
    pub state: FiberState,
    /// The fiber that resumed this one and waits for it to yield or end.
    pub parent: Option<Box<Fiber>>,
    /// The coroutine object this fiber belongs to, if it is a coroutine.
    pub object: Option<Handle>,
    /// While it runs: where, among the parameters that `parameterize` has
    /// given values, those start that were given in this fiber.
    pub binding_base: usize,
    /// While it does not run: the parameters that were given values in it
    /// and are to have them again when it goes on, each with that value.
    /// For code that waits for the host, those of the fibers that resumed
    /// it are here too.
    pub bindings: Vec<(Value, Value)>,
    /// How many fibers wait for this one, each for the next: the length
    /// of the chain of parents.
    pub depth: usize,
}

/// How many coroutines may wait for each other at most. The limit on
/// calls is for one fiber, and coroutines that each resume a new one
/// would else go on until the memory ends.
pub const FIBERS_MAX: usize = 10_000;

impl Fiber {
    pub fn new() -> Self {
        Self {
            stack: Vec::new(),
            frames: Vec::new(),
            handlers: Vec::new(),
            state: FiberState::Running,
            parent: None,
            object: None,
            binding_base: 0,
            bindings: Vec::new(),
            depth: 0,
        }
    }

    /// Marks what this fiber and those that wait for it hold.
    pub fn mark(&self, marker: &mut Marker) {
        let mut fiber = Some(self);
        while let Some(this) = fiber {
            this.mark_own(marker);
            fiber = this.parent.as_deref();
        }
    }

    fn mark_own(&self, marker: &mut Marker) {
        marker.values(&self.stack);
        for frame in &self.frames {
            marker.handle(frame.closure);
            if let Cleanup::Reraise(payload) | Cleanup::Leave(payload) = &frame.cleanup {
                marker.value(*payload);
            }
        }
        mark_handlers(&self.handlers, marker);
        if let Some(object) = self.object {
            marker.handle(object);
        }
        for (parameter, value) in &self.bindings {
            marker.value(*parameter);
            marker.value(*value);
        }
    }
}

impl Drop for Fiber {
    /// Lets go of the fibers that wait for this one in a loop: a long
    /// chain of them dropped each by the one before is a call for each.
    fn drop(&mut self) {
        let mut parent = self.parent.take();
        while let Some(mut fiber) = parent {
            parent = fiber.parent.take();
        }
    }
}

impl Default for Fiber {
    fn default() -> Self {
        Self::new()
    }
}

fn mark_handlers(handlers: &[Handler], marker: &mut Marker) {
    for handler in handlers {
        match handler {
            Handler::Catch { handler, takes, .. } => {
                marker.value(*handler);
                if let Takes::Escape(tag) = takes {
                    marker.value(*tag);
                }
            }
            Handler::Procedure(handler) | Handler::Wind { after: handler, .. } => {
                marker.value(*handler);
            }
            Handler::Running(_) => {}
        }
    }
}
