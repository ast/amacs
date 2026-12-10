//! What is raised: finding who takes it, calling handlers where the error
//! is, and leaving the code as far as the call that catches, with what
//! `dynamic-wind` does on the way. Fibers end here when nothing in them
//! takes what was raised.

use super::Vm;
use crate::error::{Error, TraceFrame};
use crate::fiber::{Cleanup, Fiber, FiberState, Handler, Takes};
use crate::state::NO_FILE;
use crate::value::{ErrorObject, Object, Value};

impl Vm {
    /// The calls in progress, innermost first.
    pub(super) fn trace(&self) -> Vec<TraceFrame> {
        self.fiber
            .frames
            .iter()
            .rev()
            .filter(|frame| frame.proto.span.file != NO_FILE)
            .take(64)
            .map(|frame| TraceFrame {
                name: frame
                    .proto
                    .name
                    .map(|name| self.core.symbols.name(name).to_owned()),
                span: frame.proto.span_at(frame.pc.saturating_sub(1)),
            })
            .collect()
    }

    /// Hands an error to whoever in the program handles errors. Fails with
    /// the error if nobody does.
    pub(super) fn throw(&mut self, error: Error) -> Result<(), Error> {
        // A procedure of the host that gave up because the code is to be
        // stopped has left the request standing: it is the interruption
        // that goes out, which no handler of errors takes, and not the
        // procedure's own word for it.
        // Nothing is collected here: what the error holds is in no place
        // that the collector knows.
        let error = match error.payload {
            None => self.interruption().unwrap_or(error),
            Some(_) => error,
        };
        let payload = match error.payload {
            Some(payload) => payload,
            None => {
                let trace = self.trace();
                self.core.alloc(Object::Error(Box::new(ErrorObject {
                    message: error.message,
                    irritants: error.irritants,
                    trace,
                    span: error.span,
                    kind: error.kind,
                })))
            }
        };
        self.raise(payload, false)
    }

    /// What an error that nobody handled is, for outside the machine.
    pub(super) fn unhandled(&self, payload: Value) -> Error {
        let mut error = match self.core.object(payload) {
            Some(Object::Error(object)) => {
                let mut error = Error::new(object.message.clone());
                error.irritants.clone_from(&object.irritants);
                error.trace.clone_from(&object.trace);
                error.span = object.span;
                error
            }
            Some(Object::Escape(tag, _)) if *tag == Value::Sym(self.core.interrupt_tag) => {
                Error::new("interrupted")
            }
            Some(Object::Escape(..)) => Error::new(
                "an escape procedure was called after the call that made it had returned",
            ),
            _ => {
                let mut error =
                    Error::new(format!("uncaught exception: {}", self.core.write(payload)));
                error.trace = match &self.raised {
                    Some((raised, trace)) if *raised == payload => trace.clone(),
                    _ => self.trace(),
                };
                error
            }
        };
        error.payload = Some(payload);
        error
    }

    /// Whether a call waits for the escape with this tag, in the running
    /// fiber or in those that wait for it.
    pub(super) fn awaited(&self, tag: Value) -> bool {
        let mut fiber = Some(&self.fiber);
        while let Some(this) = fiber {
            let waits = this.handlers.iter().any(|handler| {
                matches!(handler, Handler::Catch { takes: Takes::Escape(theirs), .. } if *theirs == tag)
            });
            if waits {
                return true;
            }
            fiber = this.parent.as_deref();
        }
        false
    }

    /// Finds the handler for something raised and arranges for it to be
    /// called.
    pub(super) fn raise(&mut self, payload: Value, continuable: bool) -> Result<(), Error> {
        self.raise_on(payload, continuable, false)
    }

    /// The same for what is raised anew and, with `leaving`, for what is
    /// on its way out of the code already. That has been by the handlers
    /// that are called where the error is: only a call that catches it
    /// is looked for, in this fiber.
    pub(super) fn raise_on(
        &mut self,
        payload: Value,
        continuable: bool,
        mut leaving: bool,
    ) -> Result<(), Error> {
        let mut continuable = continuable;
        let escape = match self.core.object(payload) {
            Some(Object::Escape(tag, _)) => Some(*tag),
            _ => None,
        };
        loop {
            // Who takes it, from the innermost out. An escape passes by
            // all but the call that it is for. An error raised by a
            // handler that is running passes by that handler and those
            // inside it.
            let handlers = &self.fiber.handlers;
            let mut found = None;
            let mut index = handlers.len();
            while index > 0 {
                index -= 1;
                match &handlers[index] {
                    Handler::Catch { takes, .. } => {
                        let taken = match (takes, escape) {
                            (Takes::Errors, None) => true,
                            (Takes::Escape(tag), Some(raised)) => *tag == raised,
                            _ => false,
                        };
                        if taken {
                            found = Some(index);
                            break;
                        }
                    }
                    Handler::Procedure(_) if escape.is_none() && !leaving => {
                        found = Some(index);
                        break;
                    }
                    Handler::Running(place) if escape.is_none() && !leaving => {
                        index = (*place).min(index);
                    }
                    _ => {}
                }
            }
            let call1 = Value::Obj(self.core.call1);
            if let Some(index) = found
                && let Handler::Procedure(handler) = handlers[index]
            {
                // It is called where the error is, with nothing left:
                // if it returns, the code that raised goes on, and what
                // `dynamic-wind` does on the way out is not done before
                // the code is in fact left.
                self.fiber.handlers.push(Handler::Running(index));
                self.fiber.stack.extend([call1, handler, payload]);
                let base = self.fiber.stack.len() - 2;
                let cleanup = if continuable {
                    Cleanup::PopHandler
                } else {
                    Cleanup::Reraise(payload)
                };
                self.push_own_frame(self.core.call1, base, cleanup);
                return Ok(());
            }
            // The code is left, as far as the call that catches, or all
            // of it. The innermost `dynamic-wind` on the way is left
            // first: its `after` is called where its body was, and then
            // what was raised goes on from there.
            let kept = found.map_or(0, |index| index + 1);
            let wind = handlers[kept..]
                .iter()
                .rposition(|handler| matches!(handler, Handler::Wind { .. }))
                .map(|index| kept + index);
            if let Some(index) = wind
                && let Handler::Wind {
                    frames,
                    slot,
                    after,
                } = handlers[index]
            {
                self.fiber.handlers.truncate(index);
                self.fiber.frames.truncate(frames);
                self.fiber.stack.truncate(slot);
                self.fiber
                    .stack
                    .extend([Value::Obj(self.core.call0), after]);
                self.push_own_frame(self.core.call0, slot + 1, Cleanup::Leave(payload));
                return Ok(());
            }
            let Some(index) = found else {
                // Nobody in this fiber: on to the one that resumed it.
                // The coroutine is ended by it, and the code that resumed
                // it cannot be gone back into: there it is raised anew, as
                // what cannot be continued from.
                if !self.end_fiber() {
                    return Err(self.unhandled(payload));
                }
                leaving = false;
                continuable = false;
                continue;
            };
            if let Handler::Catch {
                frames,
                slot,
                handler,
                ..
            } = handlers[index]
            {
                self.fiber.handlers.truncate(index);
                self.fiber.frames.truncate(frames);
                self.fiber.stack.truncate(slot);
                self.fiber.stack.extend([call1, handler, payload]);
                let base = self.fiber.stack.len() - 2;
                self.push_own_frame(self.core.call1, base, Cleanup::None);
            }
            return Ok(());
        }
    }

    /// Ends the running fiber, if it is a coroutine: the one that resumed
    /// it runs again, without the values that the coroutine gave
    /// parameters. False for the fiber that nothing resumed.
    pub(super) fn end_fiber(&mut self) -> bool {
        let Some(parent) = self.fiber.parent.take() else {
            return false;
        };
        let done = std::mem::replace(&mut self.fiber, *parent);
        self.core.unbind_from(done.binding_base);
        self.retire(done, FiberState::Done);
        true
    }

    /// Puts a fiber that has stopped running back into its coroutine.
    pub(super) fn retire(&mut self, mut fiber: Fiber, state: FiberState) {
        fiber.state = state;
        if state == FiberState::Done {
            fiber.stack = Vec::new();
            fiber.frames = Vec::new();
            fiber.handlers = Vec::new();
        }
        if let Some(object) = fiber.object {
            *self.core.heap.get_mut(object) = Object::Fiber(Box::new(fiber));
        }
    }
}
