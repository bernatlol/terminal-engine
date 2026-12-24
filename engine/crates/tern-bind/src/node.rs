//! `te.Node`, the base of the node tree (`docs/API.md` §8). A node object holds its
//! [`NodeHandle`] as payload; the engine holds the object weakly.

use std::rc::Rc;

use te_api::node::{self, NodeHandle, NodeId};
use te_api::{Obj, Virtual};
use tern_lang::{Args, ClassSpec, Construct, HostValue, Native, PropertySpec, Value, Vm, VmResult};

use crate::context::{ctx, define_class, functions, held};
use crate::convert::{engine_error, optional_string, string, text_value, truth_or, type_error};
use crate::host::{TernHost, held as object_of};

/// A new node of the plain kind and its object, of the class `te.Node`.
pub(crate) fn new_node(vm: &mut Vm, name: Option<&str>) -> (NodeId, HostValue) {
    let handle = node::create(&ctx(vm).shared, "Node", name, te_scene::Plain);
    let id = handle.id();
    (id, held(vm, "Node", handle))
}

/// The name of a node until its `__init__` gives it one: a class that derives from a node and
/// does not call that of its base has the name of the class anyway.
pub(crate) const UNNAMED: &str = "";

/// The node of a node object.
pub(crate) fn node_of(vm: &mut Vm, value: Value, what: &str) -> VmResult<NodeId> {
    match vm.payload::<Rc<NodeHandle>>(value) {
        Some(handle) => Ok(handle.id()),
        None => Err(type_error(format!("{what} must be a node"))),
    }
}

/// The receiver of a method or property of a node.
pub(crate) fn this(vm: &mut Vm, args: &Args) -> VmResult<NodeId> {
    Ok(vm
        .receiver::<Rc<NodeHandle>>(args.positional[0], "Node")?
        .id())
}

/// The values of node objects that the engine holds, as a list.
fn list_of(vm: &mut Vm, objects: &[Obj]) -> Value {
    let objects: Vec<HostValue> = objects.iter().map(object_of).collect();
    let list = vm.new_list(&objects);
    vm.to_value(&list)
}

fn maybe(vm: &mut Vm, object: Option<Obj>) -> Value {
    object.map_or(Value::None, |object| vm.to_value(&object_of(&object)))
}

fn init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node", 1, &["name"], 0, &[])?;
    let id = this(vm, &args)?;
    let name = match optional_string(vm, values[0], "Node: name")? {
        Some(name) => name,
        None => {
            let object = vm.to_host(args.positional[0]);
            vm.class_name(&object)
        }
    };
    node::set_name(&ctx(vm).shared, id, &name);
    Ok(Value::None)
}

fn add(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.add", 1, &["n"], 1, &[])?;
    let parent = this(vm, &args)?;
    let child = node_of(vm, values[0], "Node.add: n")?;
    if node::name(&ctx(vm).shared, child) == UNNAMED {
        let name = class_of(vm, values[0]);
        node::set_name(&ctx(vm).shared, child, &name);
    }
    let parent_object = Obj::new(vm.to_host(args.positional[0]));
    let child_object = Obj::new(vm.to_host(values[0]));
    let shared = ctx(vm).shared.clone();
    let added = node::add(
        &shared,
        &mut TernHost::new(vm),
        (parent, &parent_object),
        (child, &child_object),
    );
    added.map_err(|e| engine_error(vm, e))?;
    Ok(values[0])
}

fn remove(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.remove", 1, &["n"], 1, &[])?;
    let parent = this(vm, &args)?;
    let child = node_of(vm, values[0], "Node.remove: n")?;
    let shared = ctx(vm).shared.clone();
    let removed = node::remove(&shared, &mut TernHost::new(vm), parent, child);
    removed.map_err(|e| engine_error(vm, e))?;
    Ok(Value::None)
}

fn find(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.find", 1, &["path"], 1, &[])?;
    let id = this(vm, &args)?;
    let path = string(vm, values[0], "Node.find: path")?;
    let shared = ctx(vm).shared.clone();
    let found = node::find(&shared, &mut TernHost::new(vm), id, &path);
    Ok(maybe(vm, found))
}

fn find_all(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.find_all", 1, &["type"], 1, &[])?;
    let id = this(vm, &args)?;
    let class = vm.to_host(values[0]);
    if vm.class_name(&class) != "type" {
        return Err(type_error("Node.find_all: type must be a class"));
    }
    let shared = ctx(vm).shared.clone();
    let all = node::descendants(&shared, &mut TernHost::new(vm), id);
    let found: Vec<Obj> = all
        .into_iter()
        .filter(|object| vm.is_instance_of(&object_of(object), &class))
        .collect();
    Ok(list_of(vm, &found))
}

fn queue_free(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Node.queue_free", 1, &[], 0, &[])?;
    let id = this(vm, &args)?;
    node::queue_free(&ctx(vm).shared, id);
    Ok(Value::None)
}

fn add_to_group(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.add_to_group", 1, &["g"], 1, &[])?;
    let id = this(vm, &args)?;
    let group = string(vm, values[0], "Node.add_to_group: g")?;
    node::add_to_group(&ctx(vm).shared, id, &group);
    Ok(Value::None)
}

fn get_group(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.get_group", 0, &["g"], 1, &[])?;
    let group = string(vm, values[0], "te.get_group: g")?;
    let shared = ctx(vm).shared.clone();
    let nodes = node::group(&shared, &mut TernHost::new(vm), &group);
    Ok(list_of(vm, &nodes))
}

/// The virtual methods of the base class do nothing, so that `super().update(dt)` works.
fn nothing(_vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::None)
}

/// An assignment: the engine is told when a method it calls is replaced on a node.
pub(crate) fn setattr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let &[object, name, value] = &args.positional[..] else {
        return Err(type_error("__setattr__() takes a name and a value"));
    };
    ctx(vm).plain_setattr(vm, object, name, value)?;
    let held = vm.to_host(name);
    if let HostValue::Str(name) = held
        && Virtual::ALL.iter().any(|v| v.name() == name)
    {
        let id = this(vm, &args)?;
        let shared = ctx(vm).shared.clone();
        let object = Obj::new(vm.to_host(object));
        node::assigned(&shared, &mut TernHost::new(vm), id, &object, &name);
    }
    Ok(Value::None)
}

fn class_of(vm: &mut Vm, object: Value) -> String {
    let object = vm.to_host(object);
    vm.class_name(&object)
}

fn name(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let mut name = node::name(&ctx(vm).shared, id);
    if name == UNNAMED {
        name = class_of(vm, args.positional[0]);
    }
    Ok(text_value(vm, &name))
}

fn set_name(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let name = string(vm, args.positional[1], "Node.name")?;
    node::set_name(&ctx(vm).shared, id, &name);
    Ok(Value::None)
}

fn parent(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let shared = ctx(vm).shared.clone();
    let parent = node::parent(&shared, &mut TernHost::new(vm), id);
    Ok(maybe(vm, parent))
}

fn children(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let shared = ctx(vm).shared.clone();
    let children = node::children(&shared, &mut TernHost::new(vm), id);
    Ok(list_of(vm, &children))
}

fn visible(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(Value::Bool(node::visible(&ctx(vm).shared, id)))
}

fn set_visible(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let on = truth_or(vm, args.positional[1], true)?;
    node::set_visible(&ctx(vm).shared, id, on);
    Ok(Value::None)
}

fn paused(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(Value::Bool(node::paused(&ctx(vm).shared, id)))
}

fn set_paused(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let on = truth_or(vm, args.positional[1], false)?;
    node::set_paused(&ctx(vm).shared, id, on);
    Ok(Value::None)
}

fn is_inside_tree(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(Value::Bool(node::is_inside_tree(&ctx(vm).shared, id)))
}

macro_rules! property {
    ($name:literal, $get:expr) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: $get,
            },
            set: None,
        }
    };
    ($name:literal, $get:expr, $set:expr) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: $get,
            },
            set: Some(Native {
                name: $name,
                func: $set,
            }),
        }
    };
}

macro_rules! method {
    ($name:literal, $function:expr) => {
        Native {
            name: $name,
            func: $function,
        }
    };
}

static NODE: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| {
        let handle = node::create(&ctx(vm).shared, "Node", Some(UNNAMED), te_scene::Plain);
        Ok(Box::new(handle))
    }),
    methods: &[
        method!("__init__", init),
        method!("__setattr__", setattr),
        method!("add", add),
        method!("remove", remove),
        method!("find", find),
        method!("find_all", find_all),
        method!("queue_free", queue_free),
        method!("add_to_group", add_to_group),
        method!("ready", nothing),
        method!("update", nothing),
        method!("fixed_update", nothing),
        method!("draw", nothing),
        method!("input", nothing),
        method!("exit", nothing),
    ],
    properties: &[
        property!("name", name, set_name),
        property!("parent", parent),
        property!("children", children),
        property!("visible", visible, set_visible),
        property!("paused", paused, set_paused),
        property!("is_inside_tree", is_inside_tree),
    ],
    ..ClassSpec::new("Node")
};

static FUNCTIONS: [Native; 1] = [method!("get_group", get_group)];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    define_class(vm, Some(te), &NODE, None);
    functions(vm, te, &FUNCTIONS);
}
