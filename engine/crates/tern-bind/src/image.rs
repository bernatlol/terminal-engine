//! `te.Image`, `te.SpriteSheet`, `te.image` and `te.sprite` (`docs/API.md` §3).

use te_api::draw::{self, ImageOptions};
use te_api::image::{Image, SpriteSheet};
use tern_lang::{Args, ClassSpec, Construct, HostValue, Native, PropertySpec, Value, Vm, VmResult};

use crate::context::{ctx, define_class, functions, object};
use crate::convert::{
    absent, color, integer, number, number_or, raise, rectangle, string, truth_or, type_error,
};
use crate::math::new_color;
use crate::memory::{self, Kind};

/// The object of an image: the one it has, or a new one with its pixels counted.
pub(crate) fn new_image(vm: &mut Vm, image: Image) -> Value {
    let id = image.id();
    if let Some(found) = memory::find(vm, Kind::Image, id) {
        return found;
    }
    let (bytes, shared) = image.memory();
    let new = object(vm, "Image", image);
    memory::count(vm, new, bytes, shared);
    memory::remember(vm, Kind::Image, id, new);
    new
}

pub(crate) fn image_of(vm: &mut Vm, value: Value, what: &str) -> VmResult<Image> {
    match vm.payload::<Image>(value) {
        Some(image) => Ok(image.clone()),
        None => Err(type_error(format!("{what} must be an Image"))),
    }
}

/// An image or `None`.
pub(crate) fn optional_image(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<Image>> {
    if absent(value) {
        return Ok(None);
    }
    image_of(vm, value, what).map(Some)
}

fn this(vm: &mut Vm, args: &Args) -> VmResult<Image> {
    Ok(vm.receiver::<Image>(args.positional[0], "Image")?.clone())
}

fn integers<const N: usize>(
    vm: &mut Vm,
    values: &[Value],
    function: &str,
    names: [&str; N],
) -> VmResult<[i64; N]> {
    let mut out = [0; N];
    for ((out, value), name) in out.iter_mut().zip(values).zip(names) {
        // A position may be a float, such as half a width.
        *out = match *value {
            Value::Float(f) if f.is_finite() => f.floor() as i64,
            value => integer(vm, value, &format!("{function}: {name}"))?,
        };
    }
    Ok(out)
}

fn load(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Image.load", 0, &["path"], 1, &[])?;
    let path = string(vm, values[0], "Image.load: path")?;
    let image = Image::load(&ctx(vm).shared, &path).map_err(raise)?;
    Ok(new_image(vm, image))
}

fn new(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Image.new", 0, &["w", "h", "c"], 3, &[])?;
    let [w, h] = integers(vm, &values, "Image.new", ["w", "h"])?;
    let c = color(vm, values[2], "Image.new: c")?;
    let image = Image::new(w, h, c).map_err(raise)?;
    Ok(new_image(vm, image))
}

fn from_frame(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Image.from_frame", 0, &[], 0, &[])?;
    let image = Image::from_frame(&ctx(vm).shared);
    Ok(new_image(vm, image))
}

fn get(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let image = this(vm, &args)?;
    let values = args.bind("Image.get", 1, &["x", "y"], 2, &[])?;
    let [x, y] = integers(vm, &values, "Image.get", ["x", "y"])?;
    Ok(new_color(vm, image.get(x, y)))
}

fn set(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let image = this(vm, &args)?;
    let values = args.bind("Image.set", 1, &["x", "y", "c"], 3, &[])?;
    let [x, y] = integers(vm, &values, "Image.set", ["x", "y"])?;
    let c = color(vm, values[2], "Image.set: c")?;
    let shared = image.memory().1.is_some();
    image.set(x, y, c);
    // The first write of a picture of a file makes a copy of its own.
    let (bytes, still_shared) = image.memory();
    if shared && still_shared.is_none() {
        vm.grow_payload(args.positional[0], bytes);
    }
    Ok(Value::None)
}

fn crop(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let image = this(vm, &args)?;
    let values = args.bind("Image.crop", 1, &["x", "y", "w", "h"], 4, &[])?;
    let [x, y, w, h] = integers(vm, &values, "Image.crop", ["x", "y", "w", "h"])?;
    let cropped = image.crop(x, y, w, h).map_err(raise)?;
    Ok(new_image(vm, cropped))
}

fn scaled(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let image = this(vm, &args)?;
    let values = args.bind("Image.scaled", 1, &["w", "h", "smooth"], 2, &[])?;
    let [w, h] = integers(vm, &values, "Image.scaled", ["w", "h"])?;
    let smooth = truth_or(vm, values[2], true)?;
    let scaled = image.scaled(w, h, smooth).map_err(raise)?;
    Ok(new_image(vm, scaled))
}

fn save(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let image = this(vm, &args)?;
    let values = args.bind("Image.save", 1, &["path"], 1, &[])?;
    let path = string(vm, values[0], "Image.save: path")?;
    image.save(&ctx(vm).shared, &path).map_err(raise)?;
    Ok(Value::None)
}

fn width(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Int(this(vm, &args)?.width().into()))
}

fn height(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Int(this(vm, &args)?.height().into()))
}

static IMAGE: ClassSpec = ClassSpec {
    methods: &[
        Native {
            name: "get",
            func: get,
        },
        Native {
            name: "set",
            func: set,
        },
        Native {
            name: "crop",
            func: crop,
        },
        Native {
            name: "scaled",
            func: scaled,
        },
        Native {
            name: "save",
            func: save,
        },
    ],
    static_methods: &[
        Native {
            name: "load",
            func: load,
        },
        Native {
            name: "new",
            func: new,
        },
        Native {
            name: "from_frame",
            func: from_frame,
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
    ..ClassSpec::new("Image")
};

// ----- Sprite sheets -----

/// The payload of a `SpriteSheet`: nothing until `__init__`.
pub(crate) struct Sheet(pub(crate) Option<SpriteSheet>);

pub(crate) fn sheet_of(vm: &mut Vm, value: Value, what: &str) -> VmResult<SpriteSheet> {
    match vm.payload::<Sheet>(value) {
        Some(Sheet(Some(sheet))) => Ok(sheet.clone()),
        _ => Err(type_error(format!("{what} must be a SpriteSheet"))),
    }
}

fn sheet_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["img", "frame_w", "frame_h"];
    let values = args.bind("SpriteSheet", 1, names, 3, &[])?;
    let image = image_of(vm, values[0], "SpriteSheet: img")?;
    let [w, h] = integers(vm, &values[1..], "SpriteSheet", ["frame_w", "frame_h"])?;
    let sheet = SpriteSheet::new(image, w, h).map_err(raise)?;
    let held = vm.receiver::<Sheet>(args.positional[0], "__init__")?;
    let old = held.0.replace(sheet).map(|sheet| sheet.image().id());
    memory::replace(vm, args.positional[0], Kind::Image, old, Some(values[0]))?;
    Ok(Value::None)
}

static SHEET: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(Sheet(None)))),
    methods: &[Native {
        name: "__init__",
        func: sheet_init,
    }],
    ..ClassSpec::new("SpriteSheet")
};

// ----- Drawing them -----

/// The keyword arguments that `te.image` and `te.sprite` share, in this order.
const OPTIONS: [&str; 8] = ["w", "h", "rot", "flip_x", "flip_y", "alpha", "src", ""];

fn options(vm: &mut Vm, values: &[Value], function: &str) -> VmResult<ImageOptions> {
    let [w, h, rot, flip_x, flip_y, alpha, src] = values else {
        unreachable!("seven options");
    };
    let size = |vm: &mut Vm, value: Value, name: &str| {
        if absent(value) {
            return Ok(None);
        }
        number(vm, value, &format!("{function}: {name}")).map(Some)
    };
    Ok(ImageOptions {
        w: size(vm, *w, OPTIONS[0])?,
        h: size(vm, *h, OPTIONS[1])?,
        rot: number_or(vm, *rot, &format!("{function}: rot"), 0.0)?,
        flip_x: truth_or(vm, *flip_x, false)?,
        flip_y: truth_or(vm, *flip_y, false)?,
        alpha: number_or(vm, *alpha, &format!("{function}: alpha"), 1.0)?,
        src: if absent(*src) {
            None
        } else {
            Some(rectangle(vm, *src, &format!("{function}: src"))?)
        },
    })
}

fn te_image(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let keywords = &["w", "h", "rot", "flip_x", "flip_y", "alpha", "src"];
    let values = args.bind("te.image", 0, &["img", "x", "y"], 3, keywords)?;
    // A video is drawn as the picture it shows now.
    let video = crate::video::video_of(vm, values[0]);
    let image = match video {
        Some(_) => None,
        None => Some(image_of(vm, values[0], "te.image: img")?),
    };
    let x = number(vm, values[1], "te.image: x")?;
    let y = number(vm, values[2], "te.image: y")?;
    let options = options(vm, &values[3..], "te.image")?;
    let shared = &ctx(vm).shared;
    match (video, image) {
        (Some(video), _) => {
            te_api::video::draw(shared, &video, x, y, &options);
            crate::video::count_pictures(vm, values[0]);
        }
        (None, Some(image)) => draw::image(shared, &image, x, y, &options),
        (None, None) => {}
    }
    Ok(Value::None)
}

fn sprite(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let keywords = &["w", "h", "rot", "flip_x", "flip_y", "alpha", "src"];
    let names = &["sheet", "index", "x", "y"];
    let values = args.bind("te.sprite", 0, names, 4, keywords)?;
    let sheet = sheet_of(vm, values[0], "te.sprite: sheet")?;
    let index = integer(vm, values[1], "te.sprite: index")?;
    let x = number(vm, values[2], "te.sprite: x")?;
    let y = number(vm, values[3], "te.sprite: y")?;
    let options = options(vm, &values[4..], "te.sprite")?;
    draw::sprite(&ctx(vm).shared, &sheet, index, x, y, &options).map_err(raise)?;
    Ok(Value::None)
}

static FUNCTIONS: [Native; 2] = [
    Native {
        name: "image",
        func: te_image,
    },
    Native {
        name: "sprite",
        func: sprite,
    },
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    define_class(vm, Some(te), &IMAGE, None);
    define_class(vm, Some(te), &SHEET, None);
    functions(vm, te, &FUNCTIONS);
}
