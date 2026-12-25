//! A scripting language made of Rust closures, to test the engine and the areas built on it without
//! a real one.
//!
//! Its objects count references like a real language's, but it has no collector: two objects that keep
//! each other are never freed.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};

use te_scene::NodeKind;

use crate::engine::Shared;
use crate::error::ApiError;
use crate::host::{
    Arg, Change, Obj, Resumed, ScriptError, ScriptHost, TargetKey, Virtual, VirtualSet, WeakObj,
};
use crate::node::{self, NodeHandle, NodeId};
use crate::session::Reloaded;

/// The body of a function or method.
pub type Body = Rc<dyn Fn(&mut MockHost, &[Arg]) -> Result<Arg, ScriptError>>;
/// The body of a coroutine: one call per resumption.
pub type Coroutine = Rc<dyn Fn(&mut MockHost, &[Arg]) -> Result<Resumed, ScriptError>>;
/// What a reload does.
pub type Reload = Rc<dyn Fn(&mut MockHost, &[Change]) -> Option<Result<(), ScriptError>>>;

/// An object of the mock language.
pub struct MockObj {
    /// What it is called in the log.
    pub name: String,
    body: Option<Body>,
    coroutine: Option<Coroutine>,
    closed: Cell<bool>,
    /// What closing a coroutine runs, as its `finally` would.
    finally: RefCell<Option<Body>>,
    attrs: RefCell<BTreeMap<String, Arg>>,
    methods: RefCell<HashMap<Virtual, Body>>,
    kept: RefCell<Vec<Obj>>,
    /// What is connected to its signals.
    signals: RefCell<HashMap<String, Body>>,
    /// What a binding would keep in the object, such as a node's handle.
    payload: RefCell<Option<Box<dyn Any>>>,
}

impl MockObj {
    fn named(name: &str) -> Self {
        MockObj {
            name: name.to_string(),
            body: None,
            coroutine: None,
            closed: Cell::new(false),
            finally: RefCell::new(None),
            attrs: RefCell::default(),
            methods: RefCell::default(),
            kept: RefCell::default(),
            signals: RefCell::default(),
            payload: RefCell::new(None),
        }
    }
}

/// The mock object behind an [`Obj`]. Panics on an object of another language.
pub fn mock(object: &Obj) -> &MockObj {
    object.downcast_ref().expect("an object of the mock")
}

/// The error of a script that raised.
pub fn raise(message: &str) -> ScriptError {
    ApiError::runtime(message).into()
}

/// The host.
#[derive(Default)]
pub struct MockHost {
    /// What happened, in order: the tests write into it from their closures too.
    pub log: Vec<String>,
    /// Makes [`ScriptHost::poll_reload`] do something.
    pub reload: Option<Reload>,
}

impl MockHost {
    /// A host with an empty log.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the log and empties it.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// A function.
    pub fn function(
        name: &str,
        body: impl Fn(&mut MockHost, &[Arg]) -> Result<Arg, ScriptError> + 'static,
    ) -> Obj {
        let mut object = MockObj::named(name);
        object.body = Some(Rc::new(body));
        Obj::new(object)
    }

    /// A function that only writes its name and arguments in the log.
    pub fn logger(name: &str) -> Obj {
        let shown = name.to_string();
        Self::function(name, move |host, args| {
            host.log.push(match args {
                [] => shown.clone(),
                args => format!("{shown} {args:?}"),
            });
            Ok(Arg::None)
        })
    }

    /// A coroutine.
    pub fn coroutine(
        name: &str,
        body: impl Fn(&mut MockHost, &[Arg]) -> Result<Resumed, ScriptError> + 'static,
    ) -> Obj {
        let mut object = MockObj::named(name);
        object.coroutine = Some(Rc::new(body));
        Obj::new(object)
    }

    /// Gives a coroutine a `finally` clause, run when it is closed.
    pub fn finally(
        coroutine: &Obj,
        body: impl Fn(&mut MockHost, &[Arg]) -> Result<Arg, ScriptError> + 'static,
    ) {
        *mock(coroutine).finally.borrow_mut() = Some(Rc::new(body));
    }

    /// An object with no attributes.
    pub fn object(name: &str) -> Obj {
        Obj::new(MockObj::named(name))
    }

    /// Defines a virtual method of an object. Do it before [`MockHost::node`] binds it.
    pub fn method(
        object: &Obj,
        method: Virtual,
        body: impl Fn(&mut MockHost, &[Arg]) -> Result<Arg, ScriptError> + 'static,
    ) {
        mock(object)
            .methods
            .borrow_mut()
            .insert(method, Rc::new(body));
    }

    /// Defines virtual methods that write `name.method` in the log.
    pub fn log_methods(object: &Obj, methods: &[Virtual]) {
        for &method in methods {
            let line = format!("{}.{}", mock(object).name, method.name());
            Self::method(object, method, move |host, _| {
                host.log.push(line.clone());
                Ok(Arg::None)
            });
        }
    }

    /// Makes a node of `kind` whose script object is `object`, which holds it: when the object is
    /// dropped, the node can be collected.
    pub fn node<K: NodeKind>(&mut self, shared: &Shared, object: &Obj, kind: K) -> Rc<NodeHandle> {
        let handle = node::create(shared, "Node", Some(&mock(object).name), kind);
        node::bind(shared, self, handle.id(), object);
        *mock(object).payload.borrow_mut() = Some(Box::new(handle.clone()));
        handle
    }

    /// Ties a node made by one of the `create` functions of the API to `object`, which holds it.
    pub fn adopt(&mut self, shared: &Shared, object: &Obj, handle: Rc<NodeHandle>) {
        node::bind(shared, self, handle.id(), object);
        *mock(object).payload.borrow_mut() = Some(Box::new(handle));
    }

    /// Runs `body` when the engine emits `signal` of `object`, such as `body_entered`.
    pub fn connect(
        object: &Obj,
        signal: &str,
        body: impl Fn(&mut MockHost, &[Arg]) -> Result<Arg, ScriptError> + 'static,
    ) {
        mock(object)
            .signals
            .borrow_mut()
            .insert(signal.to_string(), Rc::new(body));
    }

    /// [`node::add`] with the script objects the engine has for both nodes, which [`MockHost::node`]
    /// made.
    pub fn add(&mut self, shared: &Shared, parent: NodeId, child: NodeId) -> crate::Result<()> {
        let found = node::object(shared, self, parent).zip(node::object(shared, self, child));
        let (parent_object, child_object) = found.ok_or_else(|| {
            ApiError::runtime("the mock can only add nodes that have their objects")
        })?;
        node::add(
            shared,
            self,
            (parent, &parent_object),
            (child, &child_object),
        )
    }

    /// Whether a coroutine was closed.
    pub fn closed(object: &Obj) -> bool {
        mock(object).closed.get()
    }

    /// The names of what an object keeps alive.
    pub fn kept(object: &Obj) -> Vec<String> {
        mock(object)
            .kept
            .borrow()
            .iter()
            .map(|o| mock(o).name.clone())
            .collect()
    }

    /// An attribute of an object, as set by the engine or a test.
    pub fn attr(object: &Obj, name: &str) -> Option<Arg> {
        mock(object).attrs.borrow().get(name).cloned()
    }

    /// Sets an attribute without going through the trait.
    pub fn put(object: &Obj, name: &str, value: Arg) {
        mock(object)
            .attrs
            .borrow_mut()
            .insert(name.to_string(), value);
    }

    fn run(&mut self, object: &Obj, body: Option<Body>, args: &[Arg]) -> Result<Arg, ScriptError> {
        match body {
            Some(body) => body(self, args),
            None => Err(ApiError::type_error(format!(
                "'{}' object is not callable",
                mock(object).name
            ))
            .into()),
        }
    }
}

impl ScriptHost for MockHost {
    fn call(&mut self, function: &Obj, args: &[Arg]) -> Result<(), ScriptError> {
        if mock(function).coroutine.is_some() {
            mock(function).closed.set(true);
            return Err(ApiError::type_error(
                "an async function cannot be called here: use te.spawn",
            )
            .into());
        }
        self.run(function, mock(function).body.clone(), args)
            .map(|_| ())
    }

    fn call_truthy(&mut self, function: &Obj) -> Result<bool, ScriptError> {
        let result = self.run(function, mock(function).body.clone(), &[])?;
        Ok(!matches!(
            result,
            Arg::None | Arg::Bool(false) | Arg::Int(0)
        ))
    }

    fn call_method(
        &mut self,
        object: &Obj,
        method: Virtual,
        args: &[Arg],
    ) -> Result<(), ScriptError> {
        let body = mock(object).methods.borrow().get(&method).cloned();
        self.run(object, body, args).map(|_| ())
    }

    fn overrides(&mut self, object: &Obj) -> VirtualSet {
        mock(object).methods.borrow().keys().copied().collect()
    }

    fn is_coroutine(&mut self, value: &Obj) -> bool {
        mock(value).coroutine.is_some()
    }

    fn resume(&mut self, coroutine: &Obj, values: &[Arg]) -> Result<Resumed, ScriptError> {
        match mock(coroutine).coroutine.clone() {
            Some(body) if !mock(coroutine).closed.get() => body(self, values),
            _ => Ok(Resumed::Done),
        }
    }

    /// The body is called with the error as one string, as a script that catches it would go on.
    fn throw(&mut self, coroutine: &Obj, error: &ApiError) -> Result<Resumed, ScriptError> {
        self.resume(coroutine, &[Arg::Str(format!("raised {error}"))])
    }

    fn close(&mut self, coroutine: &Obj) -> Result<(), ScriptError> {
        mock(coroutine).closed.set(true);
        self.log.push(format!("close {}", mock(coroutine).name));
        if let Some(finally) = mock(coroutine).finally.borrow_mut().take() {
            finally(self, &[])?;
        }
        Ok(())
    }

    fn emit(&mut self, owner: &Obj, signal: &str, args: &[Arg]) -> Result<(), ScriptError> {
        let line = format!("{}.{signal} emitted ({})", mock(owner).name, args.len());
        self.log.push(line);
        let body = mock(owner).signals.borrow().get(signal).cloned();
        match body {
            Some(body) => body(self, args).map(|_| ()),
            None => Ok(()),
        }
    }

    fn keep(&mut self, owner: &Obj, value: &Obj) {
        mock(owner).kept.borrow_mut().push(value.clone());
    }

    fn unkeep(&mut self, owner: &Obj, value: &Obj) {
        let removed = {
            let mut kept = mock(owner).kept.borrow_mut();
            kept.iter()
                .position(|k| std::ptr::eq(mock(k), mock(value)))
                .map(|at| kept.swap_remove(at))
        };
        drop(removed);
    }

    fn downgrade(&mut self, object: &Obj) -> WeakObj {
        let weak: Weak<dyn Any> = Rc::downgrade(&object.0);
        WeakObj(Rc::new(weak))
    }

    fn upgrade(&mut self, weak: &WeakObj) -> Option<Obj> {
        weak.0.downcast_ref::<Weak<dyn Any>>()?.upgrade().map(Obj)
    }

    fn target_key(&mut self, object: &Obj) -> TargetKey {
        TargetKey(std::ptr::from_ref(mock(object)) as u64, 0)
    }

    fn get_attr(&mut self, object: &Obj, name: &str) -> Result<Arg, ScriptError> {
        Self::attr(object, name).ok_or_else(|| {
            raise(&format!(
                "'{}' object has no attribute '{name}'",
                mock(object).name
            ))
        })
    }

    fn set_attr(&mut self, object: &Obj, name: &str, value: Arg) -> Result<(), ScriptError> {
        Self::put(object, name, value);
        Ok(())
    }

    fn value_key(&mut self, value: &Arg) -> u64 {
        // By content, which is what `Debug` shows of everything but objects.
        format!("{value:?}")
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            })
    }

    fn terminal_owned(&mut self, owned: bool) {
        self.log.push(
            if owned {
                "terminal taken"
            } else {
                "terminal given back"
            }
            .to_string(),
        );
    }

    /// The mock is a host that can reload.
    fn reloads(&self) -> bool {
        true
    }

    fn poll_reload(
        &mut self,
        changes: &[Change],
        _errored: bool,
    ) -> Option<Result<Reloaded, ScriptError>> {
        let applied = self.reload.clone().and_then(|reload| reload(self, changes));
        applied.map(|applied| applied.map(|()| Reloaded::default()))
    }
}
