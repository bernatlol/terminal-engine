//! [`ScriptHost`] over the Tern machine: how the engine calls scripts.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;

use te_api::math::Vector;
use te_api::math::vec::VecRef;
use te_api::node::NodeHandle;
use te_api::session::Reloaded;
use te_api::{
    ApiError, Arg, Change, ErrorClass, ErrorFrame, Interrupt, MemoryStats, Obj, Resumed,
    ScriptError, ScriptHost, TargetKey, Virtual, VirtualSet, WeakObj,
};
use tern_lang::{Args, HostValue, Native, Resume, TraceEntry, Value, Vm, VmResult, WeakHandle};

use crate::context::{Ctx, ctx};
use crate::math::{ColorObject, new_color, new_vector};

/// An error of the machine as the engine keeps it, with the machine's own error inside to raise it
/// again.
pub(crate) fn engine_side(error: tern_lang::ScriptError) -> ScriptError {
    let class = match error.class {
        tern_lang::ErrorClass::Error => ErrorClass::Error,
        tern_lang::ErrorClass::Exit(status) => ErrorClass::Exit(status),
        tern_lang::ErrorClass::Interrupted(code) => {
            ErrorClass::Interrupted(Interrupt::from_code(code).unwrap_or(Interrupt::CtrlC))
        }
    };
    let frames = error
        .frames
        .iter()
        .map(|frame| ErrorFrame {
            file: frame.file.clone(),
            line: frame.line,
            function: frame.function.clone(),
        })
        .collect();
    ScriptError {
        message: error.message.clone(),
        traceback: error.traceback.clone(),
        frames,
        class,
        raised: Some(Obj::new(error)),
        kind: None,
    }
}

/// The value that a reference of the engine holds.
pub(crate) fn held(object: &Obj) -> HostValue {
    object
        .downcast_ref::<HostValue>()
        .cloned()
        .unwrap_or(HostValue::None)
}

/// A value that the engine passes to a script, as an object of the script. It is held, so that
/// several can be made one after another.
pub(crate) fn from_arg(vm: &mut Vm, arg: &Arg) -> HostValue {
    let value = match arg {
        Arg::None => Value::None,
        Arg::Bool(b) => return HostValue::Bool(*b),
        Arg::Int(i) => return HostValue::Int(*i),
        Arg::Float(f) => return HostValue::Float(*f),
        Arg::Str(text) => return HostValue::Str(text.clone()),
        Arg::Vec2(v) => new_vector(vm, Vector::V2(*v)),
        Arg::Vec3(v) => new_vector(vm, Vector::V3(*v)),
        Arg::Vec4(v) => new_vector(vm, Vector::V4(*v)),
        Arg::Color(color) => new_color(vm, *color),
        Arg::Obj(object) => return held(object),
        Arg::Event(event) => crate::input::event_object(vm, event.clone()),
        // Nothing of the engine gives these to a script yet.
        Arg::Bytes(_) | Arg::Native(_) => Value::None,
    };
    vm.to_host(value)
}

/// A value of a script as the engine takes it: vectors and colors by value, anything else by
/// reference.
pub(crate) fn to_arg(vm: &mut Vm, value: HostValue) -> Arg {
    match value {
        HostValue::None => Arg::None,
        HostValue::Bool(b) => Arg::Bool(b),
        HostValue::Int(i) => Arg::Int(i),
        HostValue::Float(f) => Arg::Float(f),
        HostValue::Str(text) => Arg::Str(text),
        HostValue::Object(ref handle) => {
            let object = vm.object_value(handle);
            if let Some(vector) = vm.payload::<VecRef>(object) {
                if let Ok(vector) = vector.get(&ctx(vm).shared) {
                    return vector.to_arg();
                }
            } else if let Some(color) = vm.payload::<ColorObject>(object) {
                return Arg::Color(color.0);
            }
            Arg::Obj(Obj::new(value))
        }
    }
}

/// `_raise(kind, message)`: raises it. It is how the machine gets an exception object for an error
/// that the engine makes, to throw it into a coroutine.
fn raise_named(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let kind = crate::convert::integer(vm, args.positional[0], "kind")?;
    let message = crate::convert::string(vm, args.positional[1], "message")?;
    let kind = usize::try_from(kind).ok().and_then(|at| KINDS.get(at));
    let kind = *kind.unwrap_or(&te_api::ErrorKind::Runtime);
    let mut error = ApiError::runtime(message);
    error.kind = kind;
    Err(crate::convert::raise(error))
}

const KINDS: [te_api::ErrorKind; 9] = {
    use te_api::ErrorKind as K;
    [
        K::Type,
        K::Value,
        K::Index,
        K::ZeroDivision,
        K::Runtime,
        K::Permission,
        K::FileNotFound,
        K::Os,
        K::NotImplemented,
    ]
};

static RAISE: Native = Native {
    name: "_raise",
    func: raise_named,
};

/// The machine as the engine sees it. It has no state of its own: a native called from a callback
/// makes another one over the same machine.
pub(crate) struct TernHost<'a> {
    pub vm: &'a mut Vm,
    ctx: Rc<Ctx>,
}

impl<'a> TernHost<'a> {
    pub fn new(vm: &'a mut Vm) -> Self {
        let ctx = ctx(vm);
        TernHost { vm, ctx }
    }

    fn invoke(&mut self, function: &HostValue, args: &[Arg]) -> Result<HostValue, ScriptError> {
        let _deadline = self.ctx.watchdog.scope(1);
        // Held while the others are made.
        let args: Vec<HostValue> = args.iter().map(|arg| from_arg(self.vm, arg)).collect();
        self.vm.invoke(function, &args, &[]).map_err(engine_side)
    }

    /// The exception of an error that the engine makes, as if a script had raised it.
    fn raise(&mut self, kind: te_api::ErrorKind, message: &str) -> Option<tern_lang::ScriptError> {
        let kind = KINDS.iter().position(|&k| k == kind).unwrap_or(4);
        let raise = self.vm.to_host(Value::Native(&RAISE));
        let args = [
            HostValue::Int(kind as i64),
            HostValue::Str(message.to_string()),
        ];
        self.vm.invoke(&raise, &args, &[]).err()
    }

    /// A result of a function that must not be `async`.
    fn not_a_coroutine(&mut self, result: HostValue, what: &str) -> Result<(), ScriptError> {
        if !matches!(result, HostValue::Object(_)) || !self.vm.is_coroutine_value(&result) {
            return Ok(());
        }
        self.vm.close(&result).map_err(engine_side)?;
        Err(ApiError::type_error(format!(
            "{what} must be a plain function, not an async one: start a coroutine with te.spawn()"
        ))
        .into())
    }

    fn name_of(&mut self, function: &HostValue) -> String {
        match self.vm.get_attr(function, "__name__") {
            Ok(HostValue::Str(name)) => format!("{name}()"),
            _ => "the callback".to_string(),
        }
    }

    fn coroutine_step(
        &mut self,
        coroutine: &HostValue,
        step: Result<Resume, tern_lang::ScriptError>,
    ) -> Result<Resumed, ScriptError> {
        match step.map_err(engine_side)? {
            Resume::Returned(_) => Ok(Resumed::Done),
            Resume::Yielded(value) => {
                if let Some(wait) = crate::time::wait_of(self.vm, &value) {
                    return Ok(Resumed::Await(wait));
                }
                self.vm.close(coroutine).map_err(engine_side)?;
                Err(ApiError::runtime(
                    "a task can only await what the engine gives: te.wait, te.next_frame, \
                     te.until, a signal or a tween",
                )
                .into())
            }
        }
    }
}

impl ScriptHost for TernHost<'_> {
    fn call(&mut self, function: &Obj, args: &[Arg]) -> Result<(), ScriptError> {
        let function = held(function);
        let result = self.invoke(&function, args)?;
        if matches!(result, HostValue::Object(_)) && self.vm.is_coroutine_value(&result) {
            let name = self.name_of(&function);
            return self.not_a_coroutine(result, &name);
        }
        Ok(())
    }

    fn call_truthy(&mut self, function: &Obj) -> Result<bool, ScriptError> {
        let function = held(function);
        let result = self.invoke(&function, &[])?;
        if matches!(result, HostValue::Object(_)) && self.vm.is_coroutine_value(&result) {
            let name = self.name_of(&function);
            self.not_a_coroutine(result, &name)?;
            return Ok(false);
        }
        let _deadline = self.ctx.watchdog.scope(1);
        self.vm.truth(&result).map_err(engine_side)
    }

    fn call_method(
        &mut self,
        object: &Obj,
        method: Virtual,
        args: &[Arg],
    ) -> Result<(), ScriptError> {
        let object = held(object);
        let function = self
            .vm
            .get_attr(&object, method.name())
            .map_err(engine_side)?;
        let result = self.invoke(&function, args)?;
        self.not_a_coroutine(result, &format!("{}()", method.name()))
    }

    fn overrides(&mut self, object: &Obj) -> VirtualSet {
        let object = held(object);
        Virtual::ALL
            .into_iter()
            .filter(|v| self.vm.overrides(&object, v.name()))
            .collect()
    }

    fn is_coroutine(&mut self, value: &Obj) -> bool {
        let value = held(value);
        self.vm.is_coroutine_value(&value)
    }

    fn resume(&mut self, coroutine: &Obj, values: &[Arg]) -> Result<Resumed, ScriptError> {
        let coroutine = held(coroutine);
        let _deadline = self.ctx.watchdog.scope(1);
        let mut values: Vec<HostValue> = values
            .iter()
            .map(|value| from_arg(self.vm, value))
            .collect();
        let sent = match values.len() {
            0 => HostValue::None,
            1 => values.remove(0),
            _ => self.vm.new_tuple(&values),
        };
        let step = self.vm.resume(&coroutine, &sent);
        self.coroutine_step(&coroutine, step)
    }

    fn throw(&mut self, coroutine: &Obj, error: &ApiError) -> Result<Resumed, ScriptError> {
        let coroutine = held(coroutine);
        let _deadline = self.ctx.watchdog.scope(1);
        let Some(raised) = self.raise(error.kind, &error.message) else {
            return Err(ApiError::runtime(error.message.clone()).into());
        };
        let step = self.vm.throw(&coroutine, &raised);
        self.coroutine_step(&coroutine, step)
    }

    fn close(&mut self, coroutine: &Obj) -> Result<(), ScriptError> {
        let coroutine = held(coroutine);
        let _deadline = self.ctx.watchdog.scope(1);
        self.vm.close(&coroutine).map_err(engine_side)
    }

    fn emit(&mut self, owner: &Obj, signal: &str, args: &[Arg]) -> Result<(), ScriptError> {
        let owner = held(owner);
        let _deadline = self.ctx.watchdog.scope(1);
        let signal = self.vm.get_attr(&owner, signal).map_err(engine_side)?;
        let args: Vec<HostValue> = args.iter().map(|arg| from_arg(self.vm, arg)).collect();
        // Through the `emit` of the script object, so that both ways are one.
        self.vm
            .invoke_method(&signal, "emit", &args)
            .map(drop)
            .map_err(engine_side)
    }

    fn keep(&mut self, owner: &Obj, value: &Obj) {
        let (owner, value) = (held(owner), held(value));
        if let Err(error) = self.vm.keep(&owner, &value) {
            tracing::error!("keep: {error}");
        }
    }

    fn unkeep(&mut self, owner: &Obj, value: &Obj) {
        let (owner, value) = (held(owner), held(value));
        self.vm.unkeep(&owner, &value);
    }

    fn downgrade(&mut self, object: &Obj) -> WeakObj {
        match held(object) {
            HostValue::Object(handle) => WeakObj(Rc::new(self.vm.downgrade(&handle))),
            value => WeakObj(Rc::new(value)),
        }
    }

    fn upgrade(&mut self, weak: &WeakObj) -> Option<Obj> {
        if let Some(handle) = weak.0.downcast_ref::<WeakHandle>() {
            let handle = self.vm.upgrade(handle)?;
            return Some(Obj::new(HostValue::Object(handle)));
        }
        weak.0.downcast_ref::<HostValue>().cloned().map(Obj::new)
    }

    fn target_key(&mut self, object: &Obj) -> TargetKey {
        let HostValue::Object(handle) = held(object) else {
            return TargetKey(0, 0);
        };
        let value = self.vm.object_value(&handle);
        if let Some(key) = self
            .vm
            .payload::<VecRef>(value)
            .and_then(VecRef::target_key)
        {
            return key;
        }
        if let Some(node) = self.vm.payload::<Rc<NodeHandle>>(value) {
            return TargetKey(node.id().to_bits(), 0);
        }
        // The machine does not move objects, so where one is stands for which it is.
        let mut hasher = DefaultHasher::new();
        format!("{value:?}").hash(&mut hasher);
        TargetKey(hasher.finish(), u32::MAX)
    }

    fn get_attr(&mut self, object: &Obj, name: &str) -> Result<Arg, ScriptError> {
        let object = held(object);
        let _deadline = self.ctx.watchdog.scope(1);
        let value = self.vm.get_attr(&object, name).map_err(engine_side)?;
        Ok(to_arg(self.vm, value))
    }

    fn set_attr(&mut self, object: &Obj, name: &str, value: Arg) -> Result<(), ScriptError> {
        let object = held(object);
        let _deadline = self.ctx.watchdog.scope(1);
        let value = from_arg(self.vm, &value);
        self.vm.set_attr(&object, name, &value).map_err(engine_side)
    }

    fn is_type_error(&mut self, error: &ScriptError) -> bool {
        error
            .raised
            .as_ref()
            .and_then(|raised| raised.downcast_ref::<tern_lang::ScriptError>())
            .is_some_and(|own| own.type_name == "TypeError")
    }

    fn call_site(&mut self) -> Option<Obj> {
        self.vm.call_site().map(Obj::new)
    }

    fn add_call_site(&mut self, site: &Obj, error: ScriptError) -> ScriptError {
        let Some(site) = site.downcast_ref::<TraceEntry>() else {
            return error;
        };
        let _deadline = self.ctx.watchdog.scope(1);
        let own = match error
            .raised
            .as_ref()
            .and_then(|raised| raised.downcast_ref::<tern_lang::ScriptError>())
        {
            Some(own) => own.clone(),
            // An error that the engine made: its exception object is made here.
            None => match error.kind {
                Some(kind) => match self.raise(kind, &error.message) {
                    Some(own) => own,
                    None => return error,
                },
                None => return error,
            },
        };
        // What stops the program is left as it is.
        if own.class != tern_lang::ErrorClass::Error {
            return error;
        }
        engine_side(self.vm.add_call_site(&own, site.clone()))
    }

    fn value_key(&mut self, value: &Arg) -> u64 {
        let value = from_arg(self.vm, value);
        crate::reload::key_of(self.vm, &value)
    }

    fn poll_reload(
        &mut self,
        changes: &[Change],
        errored: bool,
    ) -> Option<Result<Reloaded, ScriptError>> {
        crate::reload::poll(self.vm, changes, errored)
    }

    fn sources(&mut self) -> Vec<PathBuf> {
        crate::reload::sources(self.vm)
    }

    fn reloads(&self) -> bool {
        crate::reload::enabled(self.vm)
    }

    fn terminal_owned(&mut self, owned: bool) {
        self.vm.refuse_input(
            owned.then_some("input() and sys.stdin cannot be read while the game has the terminal"),
        );
    }

    fn memory(&self) -> MemoryStats {
        let memory = self.vm.memory();
        MemoryStats {
            live_objects: memory.live_objects,
            live_bytes: memory.live_bytes,
            collections: memory.collections,
        }
    }
}
