//! Generators and coroutines: functions whose frame leaves the stack at each `yield` and comes
//! back later. A coroutine is a generator that `await` may delegate to and that nothing iterates
//! over; `await` is `yield from` over what `__await__` gives.
//!
//! A suspended generator keeps its locals and temporaries, the instruction to go on with and the
//! exception it is handling. Resuming puts them back on the value stack above the generator object,
//! which takes the place of the callee. `for`, `yield from` resume it on a frame of the machine
//! ([`Ret::ForIter`], [`Ret::Send`]), so chains of generators do not recurse in Rust; native code
//! resumes it with [`Vm::resume`], which runs the frame until it is left.
//!
//! The exception that an `except` clause is handling belongs to its generator: while one runs, the
//! handled exception of its caller waits in `outer_handled`, where it is still seen by a bare
//! `raise` and by the `__context__` of a new error, as in CPython.

use std::rc::Rc;

use crate::bytecode::{Awaited, CodeKind, Suspends};

use super::code::Code;
use super::error::{ExcKind, PyError, VmResult, error, type_error, value_error};
use super::object::Object;
use super::special::Special;
use super::value::{ObjRef, Value};
use super::{Frame, NATIVE_DEPTH_LIMIT, RECURSION_LIMIT, Ret, Vm};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenState {
    /// Not started: it holds only the arguments.
    Created,
    Suspended,
    Running,
    Finished,
}

#[derive(Debug)]
pub struct Generator {
    pub state: GenState,
    /// The function it is a call of.
    pub function: Value,
    pub code: Rc<Code>,
    pub module: u32,
    /// The next instruction.
    pub ip: usize,
    /// The slots and temporaries of the frame while it is suspended.
    pub saved: Vec<Value>,
    /// The exception that its own clauses are handling.
    pub handled: Value,
    /// Set while it is suspended inside a `yield from`, whose receiver is then the last saved
    /// value: the instruction that the expression ends at.
    pub delegating: Option<u32>,
}

/// How a resumed generator stopped.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    Yielded(Value),
    Returned(Value),
}

/// What a generator is resumed with.
pub enum Input {
    /// The value of the `yield` expression it stopped at.
    Send(Value),
    /// An error that the `yield` raises.
    Throw(Box<PyError>),
    /// Nothing: its frame is ready to go on.
    Continue,
}

/// `StopIteration` with what a generator returned.
pub(super) fn stop_iteration(value: Value) -> Box<PyError> {
    let mut e = error(ExcKind::StopIteration, "");
    if !matches!(value, Value::None) {
        e.payload = value;
    }
    e
}

impl Vm {
    pub(super) fn generator(&self, r: ObjRef) -> &Generator {
        match self.heap.get(r) {
            Object::Generator(generator) => generator,
            _ => unreachable!("the object is a generator"),
        }
    }

    fn generator_mut(&mut self, r: ObjRef) -> &mut Generator {
        match self.heap.get_mut(r) {
            Object::Generator(generator) => generator,
            _ => unreachable!("the object is a generator"),
        }
    }

    pub(super) fn is_coroutine(&self, r: ObjRef) -> bool {
        self.generator(r).code.suspends == Suspends::Coroutine
    }

    /// The generator or coroutine that a value drives: itself, or the coroutine of what its
    /// `__await__` gave.
    pub(super) fn as_driven(&self, value: Value) -> Option<ObjRef> {
        match value {
            Value::Obj(r) => match self.heap.get(r) {
                Object::Generator(_) => Some(r),
                &Object::CoroutineWrapper(coroutine) => Some(coroutine),
                _ => None,
            },
            _ => None,
        }
    }

    /// The generator or coroutine that a value is.
    pub(super) fn as_generator(&self, value: Value) -> Option<ObjRef> {
        match value {
            Value::Obj(r) if matches!(self.heap.get(r), Object::Generator(_)) => Some(r),
            _ => None,
        }
    }

    /// The same for what is an iterator: a coroutine by itself is not.
    pub(super) fn as_iterating(&self, value: Value) -> Option<ObjRef> {
        let r = self.as_driven(value)?;
        let itself = matches!(value, Value::Obj(v) if v == r);
        (!itself || !self.is_coroutine(r)).then_some(r)
    }

    /// `generator` or `coroutine`, as the messages call it.
    fn kind_name(&self, r: ObjRef) -> &'static str {
        if self.is_coroutine(r) {
            "coroutine"
        } else {
            "generator"
        }
    }

    fn already_executing(&self, r: ObjRef) -> Box<PyError> {
        value_error(format!("{} already executing", self.kind_name(r)))
    }

    /// Fails for a coroutine that has finished: unlike a generator, it cannot be asked again.
    fn check_reuse(&self, r: ObjRef) -> VmResult<()> {
        if self.is_coroutine(r) {
            return Err(error(
                ExcKind::RuntimeError,
                "cannot reuse already awaited coroutine",
            ));
        }
        Ok(())
    }

    /// What calling a generator function gives: the frame that the call set up leaves the stack
    /// before it runs. Its slots are those from `callee_at + 1`.
    pub(super) fn make_generator(&mut self, code: Rc<Code>, module: u32, callee_at: usize) {
        let saved = self.stack.split_off(callee_at + 1);
        let bytes = saved.capacity() * size_of::<Value>();
        let function = self.stack[callee_at];
        let generator = self.heap.value(Object::Generator(Box::new(Generator {
            state: GenState::Created,
            function,
            code,
            module,
            ip: 0,
            saved,
            handled: Value::None,
            delegating: None,
        })));
        self.heap.grew(bytes);
        self.stack[callee_at] = generator;
    }

    /// Puts the frame of a generator back on the stack. `sent` is the value of the `yield` it
    /// stopped at, `None` when the frame raises an error instead or needs nothing.
    pub(super) fn enter_generator(
        &mut self,
        r: ObjRef,
        sent: Option<Value>,
        ret: Ret,
    ) -> VmResult<()> {
        if self.frames.len() >= RECURSION_LIMIT {
            return Err(error(
                ExcKind::RecursionError,
                "maximum recursion depth exceeded",
            ));
        }
        let generator = self.generator_mut(r);
        generator.state = GenState::Running;
        generator.delegating = None;
        let mut saved = std::mem::take(&mut generator.saved);
        let (code, module) = (generator.code.clone(), generator.module);
        let (ip, function, handled) = (generator.ip, generator.function, generator.handled);
        self.stack.push(Value::Obj(r));
        let base = self.stack.len();
        self.stack.extend_from_slice(&saved);
        // The buffer goes back, so that the next `yield` does not allocate.
        saved.clear();
        self.generator_mut(r).saved = saved;
        if let Some(value) = sent {
            self.stack.push(value);
        }
        self.outer_handled.push(self.handled);
        self.handled = handled;
        if let Some(caller) = self.frames.last_mut() {
            caller.ip = self.ip;
        }
        self.frames.push(Frame {
            code,
            module,
            base,
            ip,
            function,
            ret,
        });
        self.ip = ip;
        Ok(())
    }

    /// `yield`: takes the frame of the running generator off the stack. Gives the value when
    /// native code is waiting for it; else it is pushed for the frame below.
    pub(super) fn suspend(&mut self, value: Value, delegating: Option<u32>) -> Option<Value> {
        let frame = self.frames.pop().expect("a running generator");
        let Value::Obj(r) = self.stack[frame.base - 1] else {
            unreachable!("the generator is below its frame");
        };
        let handled = self.handled;
        let ip = self.ip;
        let Object::Generator(generator) = self.heap.get_mut(r) else {
            unreachable!("the generator is below its frame");
        };
        let held = generator.saved.capacity();
        generator.saved.extend_from_slice(&self.stack[frame.base..]);
        let grown = (generator.saved.capacity() - held) * size_of::<Value>();
        generator.ip = ip;
        generator.state = GenState::Suspended;
        generator.delegating = delegating;
        generator.handled = handled;
        self.heap.grew(grown);
        self.handled = self.outer_handled.pop().unwrap_or(Value::None);
        self.stack.truncate(frame.base - 1);
        if let Some(caller) = self.frames.last() {
            self.ip = caller.ip;
        }
        if matches!(frame.ret, Ret::Resume) {
            return Some(value);
        }
        self.stack.push(value);
        None
    }

    /// The frame of a generator is left for good: `at` is where the generator object is.
    pub(super) fn finish_generator(&mut self, at: usize) -> ObjRef {
        let Value::Obj(r) = self.stack[at] else {
            unreachable!("the generator is below its frame");
        };
        let generator = self.generator_mut(r);
        generator.state = GenState::Finished;
        generator.saved = Vec::new();
        generator.handled = Value::None;
        self.handled = self.outer_handled.pop().unwrap_or(Value::None);
        r
    }

    /// Drops the frames above the first `kept`, which a panic left behind. The generators that
    /// were running in them are over.
    pub(super) fn abandon_frames(&mut self, kept: usize) {
        while self.frames.len() > kept {
            let frame = self.frames.pop().expect("a frame above those kept");
            if frame.ret.resumes()
                && let Value::Obj(r) = self.stack[frame.base - 1]
            {
                let generator = self.generator_mut(r);
                generator.state = GenState::Finished;
                generator.saved = Vec::new();
                generator.handled = Value::None;
            }
        }
    }

    /// PEP 479: a `StopIteration` that leaves a generator would end the loop over it silently.
    pub(super) fn escaped_stop(&mut self, e: &mut PyError, r: ObjRef, kind: CodeKind) {
        // The comprehensions are part of the function around them.
        if kind == CodeKind::Comprehension {
            return;
        }
        let message = format!("{} raised StopIteration", self.kind_name(r));
        let replacement = self.caused_by(error(ExcKind::RuntimeError, message), e);
        *e = *replacement;
    }

    /// `raise new from original`, as the machine does when one error explains another.
    fn caused_by(&mut self, mut new: Box<PyError>, original: &mut PyError) -> Box<PyError> {
        let cause = self.materialize(original);
        let value = self.materialize(&mut new);
        if let Some(data) = self.exception_mut(value) {
            data.cause = cause;
            data.context = cause;
            data.suppress_context = true;
        }
        new.in_context = true;
        new
    }

    /// Runs a generator from native code until it yields or returns.
    pub(super) fn resume_generator(&mut self, r: ObjRef, mut input: Input) -> VmResult<Step> {
        match self.generator(r).state {
            GenState::Running => return Err(self.already_executing(r)),
            GenState::Finished => {
                self.check_reuse(r)?;
                return match input {
                    Input::Throw(mut e) => {
                        e.in_context = true;
                        Err(e)
                    }
                    Input::Send(_) | Input::Continue => Ok(Step::Returned(Value::None)),
                };
            }
            GenState::Created => {
                if let Input::Send(value) = input
                    && !matches!(value, Value::None)
                {
                    return Err(type_error(format!(
                        "can't send non-None value to a just-started {}",
                        self.kind_name(r)
                    )));
                }
            }
            GenState::Suspended => {}
        }
        if self.native_depth >= NATIVE_DEPTH_LIMIT {
            return Err(error(
                ExcKind::RecursionError,
                "maximum recursion depth exceeded",
            ));
        }
        let sent = match input {
            Input::Send(value) => Some(value),
            _ => None,
        };
        let roots = self.roots.len();
        self.roots.push(Value::Obj(r));
        let start = self.stack.len();
        let depth = self.frames.len();
        let ip = self.ip;
        let entered = self.enter_generator(r, sent, Ret::Resume);
        let result = entered.and_then(|()| {
            let error = match std::mem::replace(&mut input, Input::Continue) {
                Input::Throw(mut e) => {
                    // Only the exception that the generator itself handles becomes its context.
                    self.attach_context_of(&mut e, self.handled);
                    Some(e)
                }
                _ => None,
            };
            self.native_depth += 1;
            let result = self.run_frames_from(depth, error);
            self.native_depth -= 1;
            result
        });
        self.ip = ip;
        self.roots.truncate(roots);
        match result {
            Ok(value) => Ok(match self.generator(r).state {
                GenState::Suspended => Step::Yielded(value),
                _ => Step::Returned(value),
            }),
            Err(e) => {
                self.stack.truncate(start);
                Err(e)
            }
        }
    }

    // ----- throw and close -----

    /// What a suspended `yield from` is delegating to.
    fn receiver_of(&self, r: ObjRef) -> Option<(Value, u32)> {
        let generator = self.generator(r);
        let done = generator.delegating?;
        let receiver = *generator.saved.last()?;
        (generator.state == GenState::Suspended).then_some((receiver, done))
    }

    /// Runs code that works on the receiver of a `yield from`: meanwhile the generator counts as
    /// running, and one more level of recursion is taken.
    fn while_delegating<T>(
        &mut self,
        r: ObjRef,
        work: impl FnOnce(&mut Vm) -> VmResult<T>,
    ) -> VmResult<T> {
        if self.native_depth >= NATIVE_DEPTH_LIMIT {
            return Err(error(
                ExcKind::RecursionError,
                "maximum recursion depth exceeded",
            ));
        }
        self.generator_mut(r).state = GenState::Running;
        let roots = self.roots.len();
        self.roots.push(Value::Obj(r));
        self.native_depth += 1;
        let result = work(self);
        self.native_depth -= 1;
        self.roots.truncate(roots);
        self.generator_mut(r).state = GenState::Suspended;
        result
    }

    /// `throw()`: raises the exception at the `yield` the generator stopped at, after offering it
    /// to what a `yield from` delegates to. A `throw` method of the program gets `given`, the
    /// arguments as they were passed, as in CPython. The caller keeps them all rooted.
    pub(super) fn throw_into(
        &mut self,
        r: ObjRef,
        exception: Value,
        given: &[Value],
    ) -> VmResult<Step> {
        let mut thrown = self.raised(exception);
        if let Some((receiver, done)) = self.receiver_of(r) {
            if thrown.kind.is_a(ExcKind::GeneratorExit) {
                if let Err(e) = self.while_delegating(r, |vm| vm.close_receiver(receiver)) {
                    thrown = e;
                }
            } else {
                let outcome =
                    self.while_delegating(r, |vm| vm.throw_to_receiver(receiver, exception, given));
                match outcome {
                    Ok(None) => {}
                    Ok(Some(Step::Yielded(value))) => return Ok(Step::Yielded(value)),
                    Ok(Some(Step::Returned(value))) => {
                        // The `yield from` is over: its value takes the place of the receiver.
                        let generator = self.generator_mut(r);
                        if let Some(top) = generator.saved.last_mut() {
                            *top = value;
                        }
                        generator.ip = done as usize;
                        generator.delegating = None;
                        return self.resume_generator(r, Input::Continue);
                    }
                    Err(e) => thrown = e,
                }
            }
        }
        self.resume_generator(r, Input::Throw(thrown))
    }

    /// Throws into what is delegated to; `None` when it cannot take an exception.
    fn throw_to_receiver(
        &mut self,
        receiver: Value,
        exception: Value,
        given: &[Value],
    ) -> VmResult<Option<Step>> {
        if let Some(inner) = self.as_driven(receiver) {
            let step = self.throw_into(inner, exception, given);
            return match step {
                Err(e) if e.kind.is_a(ExcKind::StopIteration) => {
                    Ok(Some(Step::Returned(self.stop_value(&e))))
                }
                step => step.map(Some),
            };
        }
        let Some(method) = self.optional_method(receiver, "throw")? else {
            return Ok(None);
        };
        let roots = self.root_all(&[method]);
        let answer = self.call_value(method, given);
        self.roots.truncate(roots);
        match answer {
            Ok(value) => Ok(Some(Step::Yielded(value))),
            Err(e) if e.kind.is_a(ExcKind::StopIteration) => {
                Ok(Some(Step::Returned(self.stop_value(&e))))
            }
            Err(e) => Err(e),
        }
    }

    /// An attribute that may be missing.
    fn optional_method(&mut self, object: Value, name: &str) -> VmResult<Option<Value>> {
        match self.get_attribute(object, name) {
            Ok(method) => Ok(Some(method)),
            Err(e) if e.kind.is_a(ExcKind::AttributeError) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn close_receiver(&mut self, receiver: Value) -> VmResult<()> {
        if let Some(inner) = self.as_driven(receiver) {
            self.close_generator(inner)?;
        } else if let Some(method) = self.optional_method(receiver, "close")? {
            let roots = self.root_all(&[method]);
            let result = self.call_value(method, &[]);
            self.roots.truncate(roots);
            result?;
        }
        Ok(())
    }

    /// `close()`: raises `GeneratorExit` in a suspended generator, so that its `finally` clauses
    /// run. Gives what it returns, if it does. The caller keeps the generator rooted.
    pub(super) fn close_generator(&mut self, r: ObjRef) -> VmResult<Value> {
        match self.generator(r).state {
            GenState::Running => return Err(self.already_executing(r)),
            GenState::Finished => return Ok(Value::None),
            GenState::Created => {
                let generator = self.generator_mut(r);
                generator.state = GenState::Finished;
                generator.saved = Vec::new();
                return Ok(Value::None);
            }
            GenState::Suspended => {}
        }
        let mut thrown = None;
        if let Some((receiver, _)) = self.receiver_of(r) {
            thrown = self
                .while_delegating(r, |vm| vm.close_receiver(receiver))
                .err();
        }
        let thrown = thrown.unwrap_or_else(|| error(ExcKind::GeneratorExit, ""));
        match self.resume_generator(r, Input::Throw(thrown)) {
            Ok(Step::Yielded(_)) => {
                let message = format!("{} ignored GeneratorExit", self.kind_name(r));
                Err(error(ExcKind::RuntimeError, message))
            }
            Ok(Step::Returned(value)) => Ok(value),
            Err(e) if e.kind.is_a(ExcKind::GeneratorExit) => Ok(Value::None),
            Err(e) => Err(e),
        }
    }

    // ----- yield from -----

    /// The value of a `StopIteration`.
    pub(super) fn stop_value(&mut self, e: &PyError) -> Value {
        if !e.value.is_undefined() {
            return self
                .instance_attribute(e.value, "value")
                .unwrap_or(Value::None);
        }
        if !e.payload.is_undefined() {
            e.payload
        } else if e.message.is_empty() {
            Value::None
        } else {
            self.string(e.message.as_str())
        }
    }

    /// One turn of `yield from` over something that is not a generator: `None` takes the next
    /// item, any other value goes to its `send`.
    fn send_to(&mut self, receiver: Value, value: Value) -> VmResult<Step> {
        let result = if !matches!(value, Value::None) {
            let method = self.get_attribute(receiver, "send")?;
            let roots = self.root_all(&[method]);
            let result = self.call_value(method, &[value]);
            self.roots.truncate(roots);
            result
        } else if let Some(method) = self.special(receiver, super::special::Special::Next) {
            self.call_special(receiver, method, &[])
        } else {
            return Ok(match self.next_item(receiver)? {
                Some(item) => Step::Yielded(item),
                None => Step::Returned(Value::None),
            });
        };
        match result {
            Ok(item) => Ok(Step::Yielded(item)),
            Err(e) if e.kind.is_a(ExcKind::StopIteration) => {
                Ok(Step::Returned(self.stop_value(&e)))
            }
            Err(e) => Err(e),
        }
    }

    /// The `Send` instruction: `[receiver, value]`. True when it pushed a frame.
    pub(super) fn delegate(&mut self, done: u32) -> VmResult<bool> {
        let top = self.stack.len();
        let (receiver, value) = (self.stack[top - 2], self.stack[top - 1]);
        let step = if let Some(r) = self.as_driven(receiver) {
            match self.generator(r).state {
                GenState::Running => return Err(self.already_executing(r)),
                GenState::Finished => {
                    self.check_reuse(r)?;
                    Step::Returned(Value::None)
                }
                GenState::Created | GenState::Suspended => {
                    self.stack.pop();
                    self.enter_generator(r, Some(value), Ret::Send(done))?;
                    return Ok(true);
                }
            }
        } else {
            self.send_to(receiver, value)?
        };
        match step {
            Step::Yielded(item) => self.stack[top - 1] = item,
            Step::Returned(result) => {
                self.stack.truncate(top - 1);
                self.stack[top - 2] = result;
                self.ip = done as usize;
            }
        }
        Ok(false)
    }

    /// `ForIter` over a generator, which runs on a frame of the machine.
    pub(super) fn for_generator(&mut self, r: ObjRef, done: u32) -> VmResult<()> {
        match self.generator(r).state {
            GenState::Running => Err(self.already_executing(r)),
            GenState::Finished => {
                self.check_reuse(r)?;
                self.stack.pop();
                self.ip = done as usize;
                Ok(())
            }
            GenState::Created | GenState::Suspended => {
                self.enter_generator(r, Some(Value::None), Ret::ForIter(done))
            }
        }
    }

    /// What `yield from` delegates to, for the value on top of the stack.
    pub(super) fn get_yield_from_iter(&mut self) -> VmResult<()> {
        let value = *self.stack.last().expect("the iterable");
        if self.as_iterating(value).is_some() {
            // A generator stays as it is, and so does what drives a coroutine.
            return Ok(());
        }
        if self.as_generator(value).is_some() {
            return Err(type_error(
                "cannot 'yield from' a coroutine object in a non-coroutine generator",
            ));
        }
        let iterator = self.iterator(value)?;
        *self.stack.last_mut().expect("the iterable") = iterator;
        Ok(())
    }

    /// What `await` delegates to, for the value on top of the stack: a coroutine, or the iterator
    /// that `__await__` of an object gives.
    pub(super) fn get_awaitable(&mut self, from: Awaited) -> VmResult<()> {
        let value = *self.stack.last().expect("the awaitable");
        if let Some(r) = self.as_generator(value)
            && self.is_coroutine(r)
        {
            if self.generator(r).delegating.is_some() {
                return Err(error(
                    ExcKind::RuntimeError,
                    "coroutine is being awaited already",
                ));
            }
            return Ok(());
        }
        let Some(method) = self.special(value, Special::Await) else {
            let kind = self.type_name(value);
            let refused = |method: &str| {
                format!(
                    "'async with' received an object from {method} that does not implement \
                     __await__: {kind}"
                )
            };
            let mut cannot = type_error(format!("'{kind}' object can't be awaited"));
            return Err(match from {
                Awaited::Expression => cannot,
                Awaited::AEnter => type_error(refused("__aenter__")),
                Awaited::AExit => type_error(refused("__aexit__")),
                // CPython gives this one the other as its cause.
                Awaited::ANext => {
                    let message =
                        format!("'async for' received an invalid object from __anext__: {kind}");
                    self.caused_by(type_error(message), &mut cannot)
                }
            });
        };
        let iterator = self.call_special(value, method, &[])?;
        if self
            .as_generator(iterator)
            .is_some_and(|r| self.is_coroutine(r))
        {
            return Err(type_error("__await__() returned a coroutine"));
        }
        let iterates = self.as_iterating(iterator).is_some()
            || matches!(self.heap.object(iterator), Some(Object::Iter(_)))
            || self.special(iterator, Special::Next).is_some();
        if !iterates {
            return Err(type_error(format!(
                "__await__() returned non-iterator of type '{}'",
                self.type_name(iterator)
            )));
        }
        *self.stack.last_mut().expect("the awaitable") = iterator;
        Ok(())
    }

    /// `aiter()` of the value on top of the stack, for `async for`.
    pub(super) fn get_aiter(&mut self) -> VmResult<()> {
        let value = *self.stack.last().expect("the iterable");
        let Some(method) = self.special(value, Special::AIter) else {
            return Err(type_error(format!(
                "'async for' requires an object with __aiter__ method, got {}",
                self.type_name(value)
            )));
        };
        let iterator = self.call_special(value, method, &[])?;
        if self.special(iterator, Special::ANext).is_none() {
            return Err(type_error(format!(
                "'async for' received an object from __aiter__ that does not implement \
                 __anext__: {}",
                self.type_name(iterator)
            )));
        }
        *self.stack.last_mut().expect("the iterable") = iterator;
        Ok(())
    }

    /// Pushes what `__anext__` of the iterator on top gives.
    pub(super) fn get_anext(&mut self) -> VmResult<()> {
        let iterator = *self.stack.last().expect("the iterator");
        let Some(method) = self.special(iterator, Special::ANext) else {
            return Err(type_error(format!(
                "'async for' requires an iterator with __anext__ method, got {}",
                self.type_name(iterator)
            )));
        };
        let awaitable = self.call_special(iterator, method, &[])?;
        self.stack.push(awaitable);
        Ok(())
    }

    /// `next()` of a generator that native code loops over.
    pub(super) fn generator_next(&mut self, r: ObjRef) -> VmResult<Option<Value>> {
        Ok(match self.resume_generator(r, Input::Send(Value::None))? {
            Step::Yielded(value) => Some(value),
            Step::Returned(_) => None,
        })
    }
}
