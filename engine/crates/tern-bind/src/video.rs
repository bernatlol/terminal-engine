//! `te.media.Video` (`docs/API.md` §11).

use te_api::video::Video;
use tern_lang::{
    Args, ClassSpec, Construct, HostValue, ModuleSpec, Native, PropertySpec, Value, Vm, VmResult,
};

use crate::context::{ctx, define_class, module};
use crate::convert::{number, raise, string, type_error};

/// The payload of a `Video`: nothing until `__init__`.
struct Held(Option<Video>);

/// The video of a value, if it is one.
pub(crate) fn video_of(vm: &mut Vm, value: Value) -> Option<Video> {
    vm.payload::<Held>(value).and_then(|held| held.0.clone())
}

fn this(vm: &mut Vm, args: &Args) -> VmResult<Video> {
    vm.receiver::<Held>(args.positional[0], "Video")?
        .0
        .clone()
        .ok_or_else(|| type_error("this Video was not initialized"))
}

fn init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.media.Video", 1, &["path"], 1, &[])?;
    let path = string(vm, values[0], "te.media.Video: path")?;
    let video = Video::open(&ctx(vm).shared, &path).map_err(raise)?;
    vm.receiver::<Held>(args.positional[0], "__init__")?.0 = Some(video);
    Ok(Value::None)
}

fn play(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Video.play", 1, &[], 0, &[])?;
    this(vm, &args)?.play(&ctx(vm).shared);
    Ok(Value::None)
}

fn pause(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Video.pause", 1, &[], 0, &[])?;
    this(vm, &args)?.pause(&ctx(vm).shared);
    Ok(Value::None)
}

fn seek(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Video.seek", 1, &["s"], 1, &[])?;
    let seconds = number(vm, values[0], "Video.seek: s")?;
    this(vm, &args)?.seek(seconds);
    Ok(Value::None)
}

fn width(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Int(this(vm, &args)?.width().into()))
}

fn height(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Int(this(vm, &args)?.height().into()))
}

static VIDEO: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(Held(None)))),
    methods: &[
        Native {
            name: "__init__",
            func: init,
        },
        Native {
            name: "play",
            func: play,
        },
        Native {
            name: "pause",
            func: pause,
        },
        Native {
            name: "seek",
            func: seek,
        },
    ],
    properties: &[
        PropertySpec {
            get: Native {
                name: "width",
                func: width,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "height",
                func: height,
            },
            set: None,
        },
    ],
    ..ClassSpec::new("Video")
};

static MEDIA_MODULE: ModuleSpec = ModuleSpec {
    name: "te.media",
    functions: &[],
    computed: &[],
};

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    let media = module(vm, &MEDIA_MODULE);
    let class = define_class(vm, None, &VIDEO, None);
    vm.define_attribute(&media, "Video", &class);
    vm.define_attribute(te, "media", &media);
}
