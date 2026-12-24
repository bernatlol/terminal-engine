//! The dispatch loop and the unwinding of errors.

use std::rc::Rc;

use crate::ast::{BinOp, CmpOp};
use crate::bytecode::{CodeKind, Instr};

use super::code::Code;

use super::containers::reserve;
use super::error::{ExcKind, Missing, PyError, TraceEntry, VmResult, error, overflow};
use super::exceptions::FrameNames;
use super::object::{Function, Object, TypeId};
use super::ops::check_length;
use super::value::Value;
use super::{Frame, Ret, Vm};

impl Vm {
    /// Runs the innermost frame, and the ones it calls, until only `floor` frames remain. Returns the
    /// value returned by the frame at that depth.
    pub(super) fn run_frames(&mut self, floor: usize) -> VmResult<Value> {
        self.run_frames_from(floor, None)
    }

    /// The same, starting with an error that the innermost frame raises where it is.
    pub(super) fn run_frames_from(
        &mut self,
        floor: usize,
        thrown: Option<Box<PyError>>,
    ) -> VmResult<Value> {
        // Between two instructions of these frames, the root list is as long as it is here: an
        // error that they catch leaves behind what it had rooted.
        let roots = self.roots.len();
        if let Some(mut e) = thrown
            && !self.unwind(floor, &mut e)
        {
            return Err(e);
        }
        loop {
            match self.dispatch(floor) {
                Ok(value) => return Ok(value),
                Err(mut e) => {
                    if !self.unwind(floor, &mut e) {
                        return Err(e);
                    }
                    self.roots.truncate(roots);
                }
            }
        }
    }

    /// Looks for a handler of the error, leaving frames until one is found. False when the error
    /// escapes the frames above `floor`.
    fn unwind(&mut self, floor: usize, e: &mut PyError) -> bool {
        // Where it was raised, before anything else runs.
        if !e.in_context && e.missing.is_some() {
            e.frame = Some(self.frame_names());
        }
        self.attach_context(e);
        while self.frames.len() > floor {
            let frame = self.frames.last().expect("a frame above the floor");
            let at = self.ip.saturating_sub(1);
            let handler = frame.code.handler(at);
            let base = frame.base;
            let locals = frame.code.slot_names.len();
            let line = frame.code.spans.get(at).map_or(0, |s| s.line);
            // The frames of the standard library do not show.
            if frame.code.hidden {
                e.inlined_line = None;
                e.reraise = false;
            // The frames of comprehensions do not show; the line of the innermost one does, as
            // in CPython, where they are inlined.
            } else if frame.code.kind == CodeKind::Comprehension {
                e.inlined_line.get_or_insert(line);
                // Raised again by its `async for`, it is still new to the frame around.
                e.reraise = false;
            } else {
                let line = e.inlined_line.take().unwrap_or(line);
                if !e.reraise {
                    let entry = TraceEntry {
                        source: frame.code.source.clone(),
                        line,
                        name: frame.code.name.clone(),
                    };
                    self.add_trace(e, entry);
                }
                e.reraise = false;
            }
            if let Some(handler) = handler
                && !e.passes_handlers()
            {
                let exception = self.materialize(e);
                let top = base + locals + handler.depth as usize;
                debug_assert!(self.stack.len() >= top, "a handler deeper than the stack");
                self.stack.truncate(top);
                self.push(exception);
                self.ip = handler.target as usize;
                return true;
            }
            let frame = self.frames.pop().expect("a frame above the floor");
            if frame.ret.resumes() {
                let generator = self.finish_generator(base - 1);
                // What is thrown into a generator that has not started (at its first
                // instruction) goes out as it is, as in CPython.
                if at > 0 && e.kind.is_a(ExcKind::StopIteration) {
                    self.escaped_stop(e, generator, frame.code.kind);
                }
            }
            // The callee is below the locals.
            self.stack.truncate(base - 1);
            if let Some(caller) = self.frames.last() {
                self.ip = caller.ip;
            }
        }
        false
    }

    fn add_trace(&mut self, e: &mut PyError, entry: TraceEntry) {
        match self.instance_mut(e.value).and_then(|i| i.exc.as_mut()) {
            Some(exception) => {
                exception.traceback.push(entry);
                // A deep traceback is far bigger than its exception: the collector must know.
                self.heap.grew(size_of::<TraceEntry>());
            }
            None => e.traceback.push(entry),
        }
    }

    /// The names of the innermost frame, for the suggestion of a name that was not found.
    fn frame_names(&self) -> Box<FrameNames> {
        let mut names = Box::new(FrameNames {
            module: 0,
            locals: Vec::new(),
            self_value: Value::Undefined,
        });
        let Some(frame) = self.frames.last() else {
            return names;
        };
        names.module = frame.module;
        for (slot, name) in frame.code.slot_names.iter().enumerate() {
            let mut value = self.stack[frame.base + slot];
            if let Some(&Object::Cell(content)) = self.heap.object(value) {
                value = content;
            }
            if value.is_undefined() || name.starts_with('.') {
                continue;
            }
            if &**name == "self" {
                names.self_value = value;
            }
            names.locals.push(name.clone());
        }
        names
    }

    #[inline]
    fn pop(&mut self) -> Value {
        self.stack.pop().expect("the compiler balances the stack")
    }

    #[inline]
    fn top(&self) -> Value {
        *self.stack.last().expect("the compiler balances the stack")
    }

    #[inline]
    fn push(&mut self, value: Value) {
        self.stack.push(value);
    }

    /// Replaces the two values on top with a result. The operands stay on the stack, so rooted,
    /// while the result is computed.
    #[inline]
    fn binary(
        &mut self,
        result: impl FnOnce(&mut Vm, Value, Value) -> VmResult<Value>,
    ) -> VmResult<()> {
        let n = self.stack.len();
        let (a, b) = (self.stack[n - 2], self.stack[n - 1]);
        let value = result(self, a, b)?;
        self.stack.truncate(n - 1);
        self.stack[n - 2] = value;
        Ok(())
    }

    /// Takes the last `n` values of the stack.
    fn take(&mut self, n: usize) -> Vec<Value> {
        self.stack.split_off(self.stack.len() - n)
    }

    fn unbound(name: &str, free: bool) -> Box<PyError> {
        if free {
            let mut e = error(
                ExcKind::NameError,
                format!(
                    "cannot access free variable '{name}' where it is not associated with a value in enclosing scope"
                ),
            );
            e.missing = Some(Box::new(Missing {
                name: name.into(),
                object: None,
            }));
            e
        } else {
            error(
                ExcKind::UnboundLocalError,
                format!(
                    "cannot access local variable '{name}' where it is not associated with a value"
                ),
            )
        }
    }

    fn undefined_global(&self, module: u32, slot: u32) -> Box<PyError> {
        let name = &self.modules[module as usize].names[slot as usize];
        let mut e = error(ExcKind::NameError, format!("name '{name}' is not defined"));
        e.missing = Some(Box::new(Missing {
            name: name.clone(),
            object: None,
        }));
        e
    }

    fn dispatch(&mut self, floor: usize) -> VmResult<Value> {
        'frame: loop {
            let frame = self.frames.last().expect("a running frame");
            let code = frame.code.clone();
            let base = frame.base;
            let module = frame.module;
            let free_start = code.slot_names.len() - code.free as usize;
            loop {
                self.safepoint()?;
                let instr = code.instrs[self.ip];
                self.ip += 1;
                match instr {
                    Instr::LoadConst(i) => self.push(code.consts[i as usize]),
                    Instr::LoadNone => self.push(Value::None),
                    Instr::LoadTrue => self.push(Value::Bool(true)),
                    Instr::LoadFalse => self.push(Value::Bool(false)),

                    Instr::LoadFast(i) => {
                        let value = self.stack[base + i as usize];
                        if value.is_undefined() {
                            return Err(Self::unbound(&code.slot_names[i as usize], false));
                        }
                        self.push(value);
                    }
                    Instr::StoreFast(i) => {
                        let value = self.pop();
                        self.stack[base + i as usize] = value;
                    }
                    Instr::DeleteFast(i) => {
                        if self.stack[base + i as usize].is_undefined() {
                            return Err(Self::unbound(&code.slot_names[i as usize], false));
                        }
                        self.stack[base + i as usize] = Value::Undefined;
                    }
                    Instr::LoadDeref(i) => {
                        let value = self.cell(base + i as usize);
                        if value.is_undefined() {
                            let free = i as usize >= free_start && !code.outer_locals.contains(&i);
                            return Err(Self::unbound(&code.slot_names[i as usize], free));
                        }
                        self.push(value);
                    }
                    Instr::StoreDeref(i) => {
                        let value = self.pop();
                        self.set_cell(base + i as usize, value);
                    }
                    Instr::DeleteDeref(i) => {
                        if self.cell(base + i as usize).is_undefined() {
                            let free = i as usize >= free_start && !code.outer_locals.contains(&i);
                            return Err(Self::unbound(&code.slot_names[i as usize], free));
                        }
                        self.set_cell(base + i as usize, Value::Undefined);
                    }
                    Instr::LoadClosure(i) => self.push(self.stack[base + i as usize]),
                    Instr::LoadGlobal(slot) => {
                        let data = &self.modules[module as usize];
                        let mut value = data.values[slot as usize];
                        if value.is_undefined() {
                            value = data.fallback[slot as usize];
                            if value.is_undefined() {
                                return Err(self.undefined_global(module, slot));
                            }
                        }
                        self.push(value);
                    }
                    Instr::StoreGlobal(slot) => {
                        let value = self.pop();
                        self.modules[module as usize].values[slot as usize] = value;
                    }
                    Instr::DeleteGlobal(slot) => {
                        let value = &mut self.modules[module as usize].values[slot as usize];
                        if value.is_undefined() {
                            return Err(self.undefined_global(module, slot));
                        }
                        *value = Value::Undefined;
                    }

                    Instr::LoadAttr(name) => {
                        let (site, name) = (&code.sites[name as usize], &code.names[name as usize]);
                        let object = self.top();
                        let value = match self.cached_member(object, site, name)? {
                            Some((value, Value::Undefined)) => value,
                            Some((function, receiver)) => {
                                self.heap.value(Object::BoundMethod { receiver, function })
                            }
                            None => self.get_attribute(object, name)?,
                        };
                        *self.stack.last_mut().expect("the object") = value;
                    }
                    Instr::StoreAttr(name) => {
                        let n = self.stack.len();
                        let (value, object) = (self.stack[n - 2], self.stack[n - 1]);
                        if !self.cached_store(object, &code.sites[name as usize], value) {
                            self.set_attribute(object, &code.names[name as usize], value)?;
                        }
                        self.stack.truncate(n - 2);
                    }
                    Instr::DeleteAttr(name) => {
                        let object = self.top();
                        self.delete_attribute(object, &code.names[name as usize])?;
                        self.pop();
                    }
                    Instr::LoadMethod(name) => {
                        let (site, name) = (&code.sites[name as usize], &code.names[name as usize]);
                        let object = self.top();
                        let (callable, receiver) = match self.cached_member(object, site, name)? {
                            Some(member) => member,
                            None => self.get_method(object, name)?,
                        };
                        *self.stack.last_mut().expect("the object") = callable;
                        self.push(receiver);
                    }

                    Instr::PopTop => {
                        self.pop();
                    }
                    Instr::Dup => self.push(self.top()),
                    Instr::DupTwo => {
                        let n = self.stack.len();
                        self.stack.extend_from_within(n - 2..);
                    }
                    Instr::Swap => {
                        let n = self.stack.len();
                        self.stack.swap(n - 2, n - 1);
                    }
                    Instr::RotThree => {
                        let n = self.stack.len();
                        self.stack[n - 3..].rotate_right(1);
                    }

                    Instr::Unary(op) => {
                        let value = self.unary(op, self.top())?;
                        *self.stack.last_mut().expect("the operand") = value;
                    }
                    Instr::Binary(op) => {
                        let n = self.stack.len();
                        if let (Value::Int(a), Value::Int(b)) =
                            (self.stack[n - 2], self.stack[n - 1])
                            && let Some(result) = match op {
                                BinOp::Add => Some(a.checked_add(b)),
                                BinOp::Sub => Some(a.checked_sub(b)),
                                BinOp::Mul => Some(a.checked_mul(b)),
                                _ => None,
                            }
                        {
                            self.stack.truncate(n - 1);
                            self.stack[n - 2] = Value::Int(result.ok_or_else(overflow)?);
                        } else {
                            self.binary(|vm, a, b| vm.binary_op(op, a, b, false))?;
                        }
                    }
                    Instr::Inplace(op) => {
                        self.binary(|vm, a, b| vm.binary_op(op, a, b, true))?;
                    }
                    Instr::Compare(op) => {
                        let n = self.stack.len();
                        if let (Value::Int(a), Value::Int(b)) =
                            (self.stack[n - 2], self.stack[n - 1])
                            && let Some(result) = match op {
                                CmpOp::Eq => Some(a == b),
                                CmpOp::NotEq => Some(a != b),
                                CmpOp::Lt => Some(a < b),
                                CmpOp::LtE => Some(a <= b),
                                CmpOp::Gt => Some(a > b),
                                CmpOp::GtE => Some(a >= b),
                                _ => None,
                            }
                        {
                            self.stack.truncate(n - 1);
                            self.stack[n - 2] = Value::Bool(result);
                        } else {
                            self.binary(|vm, a, b| vm.compare_value(op, a, b))?;
                        }
                    }

                    Instr::Jump(target) => {
                        // A jump back is a turn of a loop.
                        if (target as usize) < self.ip {
                            self.tick()?;
                        }
                        self.ip = target as usize;
                    }
                    // The value stays on the stack, so rooted, while its truth is asked.
                    Instr::PopJumpIfFalse(target) => {
                        let truth = self.truthy(self.top())?;
                        self.pop();
                        if !truth {
                            self.ip = target as usize;
                        }
                    }
                    Instr::PopJumpIfTrue(target) => {
                        let truth = self.truthy(self.top())?;
                        self.pop();
                        if truth {
                            self.ip = target as usize;
                        }
                    }
                    Instr::JumpIfFalseOrPop(target) => {
                        if self.truthy(self.top())? {
                            self.pop();
                        } else {
                            self.ip = target as usize;
                        }
                    }
                    Instr::JumpIfTrueOrPop(target) => {
                        if self.truthy(self.top())? {
                            self.ip = target as usize;
                        } else {
                            self.pop();
                        }
                    }

                    Instr::GetIter => {
                        let iterator = self.iterator(self.top())?;
                        *self.stack.last_mut().expect("the iterable") = iterator;
                    }
                    Instr::ForIter(target) => {
                        let iterator = self.top();
                        if let Some(generator) = self.as_iterating(iterator) {
                            self.for_generator(generator, target)?;
                            continue 'frame;
                        }
                        match self.next_item(iterator)? {
                            Some(value) => self.push(value),
                            None => {
                                self.pop();
                                self.ip = target as usize;
                            }
                        }
                    }

                    Instr::BuildTuple(n) => {
                        let items = self.take(n as usize);
                        let tuple = self.tuple(items);
                        self.push(tuple);
                    }
                    Instr::BuildList(n) => {
                        let items = self.take(n as usize);
                        let list = self.list(items);
                        self.push(list);
                    }
                    Instr::BuildSet(n) => {
                        // The items stay on the stack, rooted, while the set is filled.
                        let first = self.stack.len() - n as usize;
                        let set = self.new_set(false);
                        self.push(set);
                        for i in first..first + n as usize {
                            self.set_add(set, self.stack[i])?;
                        }
                        self.stack.truncate(first);
                        self.push(set);
                    }
                    Instr::BuildMap(n) => {
                        let first = self.stack.len() - 2 * n as usize;
                        let dict = self.new_dict();
                        self.push(dict);
                        for i in (first..first + 2 * n as usize).step_by(2) {
                            self.dict_set(dict, self.stack[i], self.stack[i + 1])?;
                        }
                        self.stack.truncate(first);
                        self.push(dict);
                    }
                    Instr::ListAppend(depth) => {
                        let value = self.pop();
                        let list = self.stack[self.stack.len() - 1 - depth as usize];
                        if let Value::Obj(r) = list
                            && let Object::List(items) = self.heap.get_mut(r)
                        {
                            reserve(items, 1)?;
                            items.push(value);
                            self.heap.grew(size_of::<Value>());
                        }
                    }
                    Instr::SetAdd(depth) => {
                        let n = self.stack.len();
                        let set = self.stack[n - 2 - depth as usize];
                        self.set_add(set, self.stack[n - 1])?;
                        self.pop();
                    }
                    Instr::MapAdd(depth) => {
                        let n = self.stack.len();
                        let dict = self.stack[n - 3 - depth as usize];
                        self.dict_set(dict, self.stack[n - 2], self.stack[n - 1])?;
                        self.stack.truncate(n - 2);
                    }
                    Instr::ListExtend(depth) => {
                        let n = self.stack.len();
                        let list = self.stack[n - 2 - depth as usize];
                        self.extend_display(list, self.stack[n - 1])?;
                        self.pop();
                    }
                    Instr::SetUpdate(depth) => {
                        let n = self.stack.len();
                        let set = self.stack[n - 2 - depth as usize];
                        self.set_update(set, self.stack[n - 1])?;
                        self.pop();
                    }
                    Instr::MapMerge(mode) => {
                        let n = self.stack.len();
                        let (dict, other) = (self.stack[n - 2], self.stack[n - 1]);
                        // In a call, the function is below the list of arguments and the dict.
                        let function = (mode != 0).then(|| self.stack[n - 4]);
                        self.merge_mapping(dict, other, function)?;
                        self.pop();
                    }
                    Instr::ListToTuple => {
                        let items = self.sequence_items(self.top())?;
                        let tuple = self.tuple(items);
                        *self.stack.last_mut().expect("the list") = tuple;
                    }

                    Instr::Subscr => {
                        let n = self.stack.len();
                        // A list or a tuple at an integer, the common case, needs no more.
                        if let (Value::Obj(r), Value::Int(i)) =
                            (self.stack[n - 2], self.stack[n - 1])
                            && let Some(item) = self.heap.item(r, i)
                        {
                            self.stack.truncate(n - 1);
                            self.stack[n - 2] = item;
                        } else {
                            self.binary(|vm, object, index| vm.get_item(object, index))?;
                        }
                    }
                    Instr::StoreSubscr => {
                        let n = self.stack.len();
                        let (value, object, index) =
                            (self.stack[n - 3], self.stack[n - 2], self.stack[n - 1]);
                        self.set_item(object, index, value)?;
                        self.stack.truncate(n - 3);
                    }
                    Instr::DeleteSubscr => {
                        let n = self.stack.len();
                        self.delete_item(self.stack[n - 2], self.stack[n - 1])?;
                        self.stack.truncate(n - 2);
                    }
                    Instr::BuildSlice => {
                        let step = self.pop();
                        let upper = self.pop();
                        let lower = self.pop();
                        let slice = self
                            .heap
                            .value(Object::Slice(Box::new([lower, upper, step])));
                        self.push(slice);
                    }

                    Instr::Unpack(n) => self.unpack(n as usize)?,
                    Instr::UnpackEx { before, after } => {
                        self.unpack_starred(before as usize, after as usize)?;
                    }

                    Instr::FormatValue {
                        conversion,
                        has_spec,
                    } => {
                        let spec = if has_spec { Some(self.pop()) } else { None };
                        let value = self.top();
                        let text = self.format_field(value, conversion, spec)?;
                        *self.stack.last_mut().expect("the value") = text;
                    }
                    Instr::BuildString(n) => {
                        let first = self.stack.len() - n as usize;
                        let mut text = String::new();
                        for &part in &self.stack[first..] {
                            if let Some(s) = self.heap.as_str(part) {
                                check_length(text.len() + s.len())?;
                                // A step is 64 bytes, as in `Vm::work_bytes`.
                                self.heap.charge(s.len() / 64);
                                text.push_str(&s);
                                if text.len() > 1 << 16 && self.heap.too_big(text.len()) {
                                    self.heap.pending.set(true);
                                    return Err(Self::memory_error());
                                }
                            }
                        }
                        self.check_memory(text.len())?;
                        self.stack.truncate(first);
                        let text = self.string(text);
                        self.push(text);
                    }

                    Instr::LoadName(slot) => {
                        let value = self.load_name(base, module, slot)?;
                        self.push(value);
                    }
                    Instr::StoreName(slot) => {
                        let key = self.global_name(module, slot);
                        let namespace = self.stack[base];
                        self.dict_set(namespace, key, self.top())?;
                        self.pop();
                    }
                    Instr::DeleteName(slot) => {
                        let key = self.global_name(module, slot);
                        if self.dict_remove(self.stack[base], key)?.is_none() {
                            return Err(self.undefined_global(module, slot));
                        }
                    }
                    Instr::LoadClassDeref(i) => {
                        let value = self.load_class_deref(base, &code, i)?;
                        self.push(value);
                    }

                    Instr::MakeClass { name, has_base } => {
                        self.class_statement(&code.names[name as usize], has_base)?;
                    }
                    Instr::LoadSuper {
                        class_slot,
                        self_slot,
                    } => {
                        let built_in = self.type_object(TypeId::Super);
                        if !self.top().identical(built_in) {
                            // A global of the program's own.
                            self.call(0, &[])?;
                            continue 'frame;
                        }
                        let value = self.zero_argument_super(base, class_slot, self_slot)?;
                        *self.stack.last_mut().expect("the built-in") = value;
                    }

                    Instr::ImportName { name, level, top } => {
                        let value =
                            self.import_statement(module, &code.names[name as usize], level, top)?;
                        self.push(value);
                    }
                    Instr::ImportFrom(name) => {
                        let value = self.import_from(self.top(), &code.names[name as usize])?;
                        self.push(value);
                    }
                    Instr::PrintExpr => {
                        self.print_expression(self.top())?;
                        self.pop();
                    }
                    Instr::MakeFunction(child) => {
                        let function = self.make_function(&code.children[child as usize], module);
                        self.push(function);
                    }
                    Instr::Call(argc) => {
                        self.call(argc as usize, &[])?;
                        continue 'frame;
                    }
                    Instr::CallKw { argc, names } => {
                        self.call(argc as usize, &code.kwnames[names as usize])?;
                        continue 'frame;
                    }
                    Instr::CallMethod(argc) => {
                        let argc = self.method_arguments(argc as usize);
                        self.call(argc, &[])?;
                        continue 'frame;
                    }
                    Instr::CallMethodKw { argc, names } => {
                        let argc = self.method_arguments(argc as usize);
                        self.call(argc, &code.kwnames[names as usize])?;
                        continue 'frame;
                    }
                    Instr::CallEx => {
                        self.call_unpacked()?;
                        continue 'frame;
                    }
                    Instr::Return => {
                        let mut value = self.pop();
                        let frame = self.frames.pop().expect("a running frame");
                        if let Some(caller) = self.frames.last() {
                            self.ip = caller.ip;
                        }
                        if frame.ret.resumes() {
                            self.finish_generator(frame.base - 1);
                        }
                        self.stack.truncate(frame.base - 1);
                        match frame.ret {
                            Ret::Call | Ret::Resume => {}
                            Ret::Init => {
                                self.check_init_result(value)?;
                                value = self.pop();
                            }
                            Ret::ForIter(done) => {
                                self.pop();
                                self.ip = done as usize;
                                continue 'frame;
                            }
                            Ret::Send(done) => {
                                *self.stack.last_mut().expect("the generator") = value;
                                self.ip = done as usize;
                                continue 'frame;
                            }
                        }
                        if self.frames.len() == floor {
                            return Ok(value);
                        }
                        self.push(value);
                        continue 'frame;
                    }

                    Instr::AssertFail { has_message } => {
                        let mut e = error(ExcKind::AssertionError, "");
                        if has_message {
                            // The argument is the value itself, whatever it is.
                            e.payload = self.top();
                        }
                        return Err(e);
                    }

                    Instr::PushExcInfo => {
                        let exception = self.top();
                        *self.stack.last_mut().expect("the exception") = self.handled;
                        self.push(exception);
                        self.handled = exception;
                    }
                    Instr::CheckExcMatch => {
                        let n = self.stack.len();
                        let matches =
                            self.exception_matches(self.stack[n - 2], self.stack[n - 1])?;
                        self.stack[n - 1] = Value::Bool(matches);
                    }
                    Instr::PopExcept => self.handled = self.pop(),
                    Instr::Raise(argc) => return Err(self.raise_statement(argc)?),
                    Instr::Reraise => {
                        let exception = self.pop();
                        return Err(self.reraised(exception));
                    }

                    Instr::YieldValue => {
                        let value = self.pop();
                        match self.suspend(value, None) {
                            Some(value) => return Ok(value),
                            None => continue 'frame,
                        }
                    }
                    Instr::YieldDelegate(done) => {
                        let value = self.pop();
                        match self.suspend(value, Some(done)) {
                            Some(value) => return Ok(value),
                            None => continue 'frame,
                        }
                    }
                    Instr::Send(done) => {
                        if self.delegate(done)? {
                            continue 'frame;
                        }
                    }
                    Instr::GetYieldFromIter => self.get_yield_from_iter()?,
                    Instr::GetAwaitable(from) => self.get_awaitable(from)?,
                    Instr::GetAIter => self.get_aiter()?,
                    Instr::GetANext => self.get_anext()?,
                    Instr::EndAsyncFor => {
                        let exception = self.pop();
                        let ends = self.exception_kind(exception);
                        if !ends.is_some_and(|kind| kind.is_a(ExcKind::StopAsyncIteration)) {
                            return Err(self.reraised(exception));
                        }
                        self.pop();
                    }

                    Instr::BeforeWith => self.before_with(false)?,
                    Instr::BeforeAsyncWith => self.before_with(true)?,
                    Instr::WithExceptStart => self.with_except_start()?,
                }
            }
        }
    }

    /// The name of a global, as a key of a namespace.
    fn global_name(&mut self, module: u32, slot: u32) -> Value {
        let name = self.modules[module as usize].names[slot as usize].clone();
        self.intern(&name)
    }

    /// A name read by a class body: its namespace, the globals, the built-ins.
    fn load_name(&mut self, base: usize, module: u32, slot: u32) -> VmResult<Value> {
        let key = self.global_name(module, slot);
        if let Some(value) = self.dict_get(self.stack[base], key)? {
            return Ok(value);
        }
        let data = &self.modules[module as usize];
        let mut value = data.values[slot as usize];
        if value.is_undefined() {
            value = data.fallback[slot as usize];
        }
        if value.is_undefined() {
            return Err(self.undefined_global(module, slot));
        }
        Ok(value)
    }

    /// A name read by a class body that an enclosing function has too.
    fn load_class_deref(&mut self, base: usize, code: &Code, slot: u32) -> VmResult<Value> {
        let name = &code.slot_names[slot as usize];
        let key = self.intern(name);
        if let Some(value) = self.dict_get(self.stack[base], key)? {
            return Ok(value);
        }
        let value = self.cell(base + slot as usize);
        if value.is_undefined() {
            return Err(Self::unbound(name, true));
        }
        Ok(value)
    }

    /// The end of a `class` statement: `[base?, namespace, __class__ cell or None] -> [class]`.
    fn class_statement(&mut self, name: &str, has_base: bool) -> VmResult<()> {
        let n = self.stack.len();
        let (namespace, cell) = (self.stack[n - 2], self.stack[n - 1]);
        let first = n - 2 - usize::from(has_base);
        let base = has_base.then(|| self.stack[first]);
        let class = self.make_class(name, base, namespace)?;
        self.stack.truncate(first);
        self.push(Value::Obj(class));
        if let Value::Obj(r) = cell
            && let Object::Cell(content) = self.heap.get_mut(r)
        {
            *content = Value::Obj(class);
        }
        self.init_subclass(class)
    }

    /// The value of the cell held by a stack slot.
    fn cell(&self, slot: usize) -> Value {
        match self.heap.object(self.stack[slot]) {
            Some(Object::Cell(value)) => *value,
            _ => unreachable!("the slot holds a cell"),
        }
    }

    fn set_cell(&mut self, slot: usize, value: Value) {
        if let Value::Obj(r) = self.stack[slot]
            && let Object::Cell(cell) = self.heap.get_mut(r)
        {
            *cell = value;
        }
    }

    fn make_function(&mut self, code: &Rc<Code>, module: u32) -> Value {
        let signature = &code.signature;
        // Pushed in this order: positional defaults, keyword-only defaults, cells.
        let closure = self
            .take(code.free as usize)
            .into_iter()
            .map(|cell| match cell {
                Value::Obj(r) => r,
                _ => unreachable!("the compiler pushes cells"),
            })
            .collect();
        let present = signature.kwonly_defaults.iter().filter(|&&d| d).count();
        let mut given = self.take(present).into_iter();
        let kwdefaults = signature
            .kwonly_defaults
            .iter()
            .map(|&has| {
                if has {
                    given.next().unwrap_or_default()
                } else {
                    Value::Undefined
                }
            })
            .collect();
        let defaults = self.take(signature.defaults as usize).into_boxed_slice();
        self.heap.value(Object::Function(Box::new(Function {
            code: code.clone(),
            module,
            defaults,
            kwdefaults,
            closure,
            attributes: None,
        })))
    }

    /// Calls a value from native code and waits for its result.
    pub(super) fn call_value(&mut self, callee: Value, args: &[Value]) -> VmResult<Value> {
        self.call_with(callee, Value::Undefined, args, &[])
    }

    /// The same for a method, which gets `receiver` before the arguments unless it is
    /// `Undefined`. The last `names.len()` arguments are keywords.
    pub(super) fn call_with(
        &mut self,
        callee: Value,
        receiver: Value,
        args: &[Value],
        names: &[Rc<str>],
    ) -> VmResult<Value> {
        if self.native_depth >= super::NATIVE_DEPTH_LIMIT {
            return Err(error(
                ExcKind::RecursionError,
                "maximum recursion depth exceeded",
            ));
        }
        let start = self.stack.len();
        let roots = self.roots.len();
        self.push(callee);
        if !receiver.is_undefined() {
            self.push(receiver);
        }
        self.stack.extend_from_slice(args);
        let argc = self.stack.len() - start - 1;
        let depth = self.frames.len();
        let ip = self.ip;
        self.native_depth += 1;
        let mut result = self.call(argc, names);
        if result.is_ok() && self.frames.len() > depth {
            result = self.run_frames(depth).map(|value| self.push(value));
        }
        self.native_depth -= 1;
        self.ip = ip;
        self.roots.truncate(roots);
        match result {
            Ok(()) => Ok(self.pop()),
            Err(e) => {
                self.stack.truncate(start);
                Err(e)
            }
        }
    }

    /// Whether the recursion limit is reached. The frames of the standard library do not count,
    /// as the functions of CPython written in C do not, but there is a limit on all of them too.
    #[cold]
    fn too_many_frames(&self) -> bool {
        self.frames.len() >= 4 * super::RECURSION_LIMIT
            || self.frames.iter().filter(|f| !f.code.hidden).count() >= super::RECURSION_LIMIT
    }

    /// Adds a frame for code whose locals are already on the stack from `base`.
    pub(super) fn enter(&mut self, frame: Frame) -> VmResult<()> {
        if self.frames.len() >= super::RECURSION_LIMIT && self.too_many_frames() {
            return Err(error(
                ExcKind::RecursionError,
                "maximum recursion depth exceeded",
            ));
        }
        if let Some(caller) = self.frames.last_mut() {
            caller.ip = self.ip;
        }
        self.frames.push(frame);
        self.ip = 0;
        Ok(())
    }
}
