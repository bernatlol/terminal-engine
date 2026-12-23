//! What the `with` and `async with` statements do: finding the two methods of a context manager,
//! entering it and telling it of an exception.

use super::Vm;
use super::error::{VmResult, type_error};
use super::object::Object;
use super::special::Special;
use super::value::Value;

impl Vm {
    /// A special method of the class of `object`, bound to it as a value that can be called later.
    fn bound_special(&mut self, object: Value, special: Special) -> VmResult<Option<Value>> {
        let Some(method) = self.special(object, special) else {
            return Ok(None);
        };
        let class = self.class_of(object);
        let (function, receiver) = self.bind_member(method, object, class)?;
        Ok(Some(if receiver.is_undefined() {
            function
        } else {
            self.heap.value(Object::BoundMethod { receiver, function })
        }))
    }

    /// `[manager]` becomes `[__exit__, what __enter__ returned]`, or the same of `__aexit__`
    /// and `__aenter__`.
    pub(super) fn before_with(&mut self, is_async: bool) -> VmResult<()> {
        let manager = *self.stack.last().expect("the context manager");
        let (protocol, leave, leave_name, enter, enter_name) = if is_async {
            let protocol = "asynchronous context manager";
            let (leave, enter) = (Special::AExit, Special::AEnter);
            (protocol, leave, "__aexit__", enter, "__aenter__")
        } else {
            let (leave, enter) = (Special::Exit, Special::Enter);
            ("context manager", leave, "__exit__", enter, "__enter__")
        };
        let missing = |vm: &mut Vm, what: &str| {
            // CPython suggests the other statement when the object has both of its methods.
            let (first, second, other, statement) = if is_async {
                (Special::Exit, Special::Enter, "context manager", "with")
            } else {
                let other = "asynchronous context manager";
                (Special::AExit, Special::AEnter, other, "async with")
            };
            let hint = if vm.special(manager, first).is_some()
                && vm.special(manager, second).is_some()
            {
                format!(" but it supports the {other} protocol. Did you mean to use '{statement}'?")
            } else {
                String::new()
            };
            type_error(format!(
                "'{}' object does not support the {protocol} protocol (missed {what} method){hint}",
                vm.type_name(manager)
            ))
        };
        // Both are looked up before anything is entered.
        let Some(exit) = self.bound_special(manager, leave)? else {
            return Err(missing(self, leave_name));
        };
        self.stack.push(exit);
        let Some(enter) = self.special(manager, enter) else {
            return Err(missing(self, enter_name));
        };
        // The manager stays on the stack, rooted, while it is entered.
        let value = self.call_special(manager, enter, &[])?;
        let top = self.stack.len();
        self.stack[top - 2] = exit;
        self.stack[top - 1] = value;
        Ok(())
    }

    /// `[__exit__, previous, exception]` gets on top what `__exit__` says about the exception.
    pub(super) fn with_except_start(&mut self) -> VmResult<()> {
        let top = self.stack.len();
        let (exit, exception) = (self.stack[top - 3], self.stack[top - 1]);
        let class = Value::Obj(self.class_of(exception));
        // Tern has no traceback objects.
        let answer = self.call_value(exit, &[class, exception, Value::None])?;
        self.stack.push(answer);
        Ok(())
    }
}
