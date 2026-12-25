//! `te.run`, `te.quit`, `te.App` and `te.on_resize` (`docs/API.md` §1 and §2).

use te_api::Obj;
use te_api::app::{self, AppId};
use te_api::config::{ColorChoice, ModeChoice, RunArgs, check_fixed_hz, check_fps, check_size};
use te_api::session::{self, Callbacks};
use tern_lang::{
    Args, ClassSpec, Construct, HostValue, Native, PropertySpec, Value, Vm, VmResult, WeakHandle,
};

use crate::context::{ctx, define_class, functions};
use crate::convert::{
    absent, callback, engine_error, integer, items, optional_string, raise, truth_or, type_error,
};
use crate::host::TernHost;
use crate::reload::{self, Flow};

/// The settings that `te.run` and `te.App` share, from their arguments in this order: `title`,
/// `mode`, `fps`, `colors`, `size`, `fixed_hz`, `headless`. One that was left out stays unset, so
/// that `tern.toml` applies.
fn run_args(vm: &mut Vm, values: &[Value], function: &str) -> VmResult<RunArgs> {
    let [title, mode, fps, colors, size, fixed_hz, headless] = values else {
        unreachable!("seven settings");
    };
    let what = |name: &str| format!("{function}: {name}");
    let mut args = RunArgs {
        title: optional_string(vm, *title, &what("title"))?,
        ..RunArgs::default()
    };
    if let Some(mode) = optional_string(vm, *mode, &what("mode"))? {
        args.mode = Some(ModeChoice::parse(&mode).map_err(raise)?);
    }
    if !absent(*fps) {
        let fps = integer(vm, *fps, &what("fps"))?;
        args.fps = Some(check_fps(fps).map_err(raise)?);
    }
    if let Some(colors) = optional_string(vm, *colors, &what("colors"))? {
        args.colors = Some(ColorChoice::parse(&colors).map_err(raise)?);
    }
    if !absent(*size) {
        let parts = items(vm, *size)?;
        let [cols, rows] = &parts[..] else {
            return Err(type_error(what("size must be (cols, rows)")));
        };
        let cols = vm.to_value(cols);
        let cols = integer(vm, cols, &what("size"))?;
        let rows = vm.to_value(rows);
        let rows = integer(vm, rows, &what("size"))?;
        args.size = Some(check_size(cols, rows).map_err(raise)?);
    }
    if !absent(*fixed_hz) {
        let hz = integer(vm, *fixed_hz, &what("fixed_hz"))?;
        args.fixed_hz = Some(check_fixed_hz(hz).map_err(raise)?);
    }
    if !absent(*headless) {
        args.headless = Some(truth_or(vm, *headless, false)?);
    }
    Ok(args)
}

fn run(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind(
        "te.run",
        0,
        &["update", "draw"],
        0,
        &[
            "title", "mode", "fps", "colors", "size", "fixed_hz", "headless",
        ],
    )?;
    let callbacks = Callbacks {
        update: callback(vm, values[0], "te.run: update")?,
        draw: callback(vm, values[1], "te.run: draw")?,
    };
    let settings = run_args(vm, &values[2..], "te.run")?;
    let shared = ctx(vm).shared.clone();
    let (update, draw) = (callbacks.update.as_ref(), callbacks.draw.as_ref());
    match reload::run_called(vm, update, draw, &settings) {
        Flow::Open => {}
        Flow::Skip => return Ok(Value::None),
        Flow::Stop(stop) => return Err(stop),
    }
    let ran = session::run(&shared, &mut TernHost::new(vm), callbacks, settings);
    reload::run_returned(vm);
    ran.map_err(|e| engine_error(vm, e))?;
    Ok(Value::None)
}

fn quit(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te.quit", 0, &[], 0, &[])?;
    app::quit(&ctx(vm).shared);
    Ok(Value::None)
}

fn on_resize(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.on_resize", 0, &["fn"], 1, &[])?;
    let function = callback(vm, values[0], "te.on_resize: fn")?;
    if let Some(function) = &function {
        reload::resize(vm, &crate::host::held(function));
    }
    app::on_resize(&ctx(vm).shared, function);
    Ok(Value::None)
}

/// The payload of a `te.App`: nothing until `__init__` makes it.
#[derive(Default)]
pub(crate) struct AppObject(Option<(AppId, WeakHandle)>);

fn app_this(vm: &mut Vm, args: &Args) -> VmResult<(AppId, WeakHandle)> {
    let this = vm.receiver::<AppObject>(args.positional[0], "App")?;
    this.0
        .clone()
        .ok_or_else(|| type_error("this App was not initialized"))
}

fn app_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind(
        "te.App",
        1,
        &["title", "mode", "fps", "colors", "fixed_hz", "headless"],
        0,
        &[],
    )?;
    let settings = [
        values[0],
        values[1],
        values[2],
        values[3],
        Value::Undefined,
        values[4],
        values[5],
    ];
    let settings = run_args(vm, &settings, "te.App")?;
    let shared = ctx(vm).shared.clone();
    let (node, root) = crate::node::new_node(vm, Some("root"));
    let app_object = vm.to_host(args.positional[0]);
    let root_object = Obj::new(root.clone());
    te_api::node::bind(&shared, &mut TernHost::new(vm), node, &root_object);
    let id = app::new_app(&shared, node, settings.clone());
    vm.keep(&app_object, &root).map_err(|e| vm.reraise(&e))?;
    reload::app_made(vm, &app_object, &root, id, &settings);
    let HostValue::Object(root) = root else {
        unreachable!("a node is an object");
    };
    let root = vm.downgrade(&root);
    vm.receiver::<AppObject>(args.positional[0], "__init__")?.0 = Some((id, root));
    Ok(Value::None)
}

fn app_root(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let (_, root) = app_this(vm, &args)?;
    let root = vm
        .upgrade(&root)
        .ok_or_else(|| type_error("this App has no root"))?;
    Ok(vm.object_value(&root))
}

fn app_run(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("App.run", 1, &[], 0, &[])?;
    let (id, root) = app_this(vm, &args)?;
    let root = vm
        .upgrade(&root)
        .ok_or_else(|| type_error("this App has no root"))?;
    let root = Obj::new(HostValue::Object(root));
    let shared = ctx(vm).shared.clone();
    // The settings of the call are the app's, which were noted when it was made.
    match reload::run_called(vm, None, None, &RunArgs::default()) {
        Flow::Open => {}
        Flow::Skip => return Ok(Value::None),
        Flow::Stop(stop) => return Err(stop),
    }
    let ran = session::run_app(&shared, &mut TernHost::new(vm), id, root);
    reload::run_returned(vm);
    ran.map_err(|e| engine_error(vm, e))?;
    Ok(Value::None)
}

fn app_quit(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("App.quit", 1, &[], 0, &[])?;
    let (id, _) = app_this(vm, &args)?;
    app::quit_app(&ctx(vm).shared, id);
    Ok(Value::None)
}

fn app_paused(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let (id, _) = app_this(vm, &args)?;
    Ok(Value::Bool(app::paused(&ctx(vm).shared, id)))
}

fn app_set_paused(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let (id, _) = app_this(vm, &args)?;
    let paused = truth_or(vm, args.positional[1], false)?;
    app::set_paused(&ctx(vm).shared, id, paused);
    Ok(Value::None)
}

static APP: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(AppObject::default()))),
    dictionary: true,
    methods: &[
        Native {
            name: "__init__",
            func: app_init,
        },
        Native {
            name: "run",
            func: app_run,
        },
        Native {
            name: "quit",
            func: app_quit,
        },
    ],
    properties: &[
        PropertySpec {
            get: Native {
                name: "root",
                func: app_root,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "paused",
                func: app_paused,
            },
            set: Some(Native {
                name: "paused",
                func: app_set_paused,
            }),
        },
    ],
    ..ClassSpec::new("App")
};

static FUNCTIONS: [Native; 3] = [
    Native {
        name: "run",
        func: run,
    },
    Native {
        name: "quit",
        func: quit,
    },
    Native {
        name: "on_resize",
        func: on_resize,
    },
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    functions(vm, te, &FUNCTIONS);
    define_class(vm, Some(te), &APP, None);
}
