//! The 2D nodes and the game nodes (`docs/API.md` §8): `Node2D`, `Sprite`, `AnimatedSprite`,
//! `Label`, `TileMap`, `Camera2D`, `Particles`, `AudioSource` and `Timer`.
//!
//! Each constructor takes what the class is mostly made of by position, and any of the properties of
//! the class by name, as `Sprite(img, position=vec2(8, 8))`.
//!
//! What a node is given as an object (a picture, a sheet, a sound) is read back as that very
//! object, which the node's object keeps alive ([`give`]).

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;

use te_api::audio::Sound;
use te_api::image::Image;
use te_api::math::Field;
use te_api::node::{self, NodeId};
use te_api::node2d::{
    self, AnimationValue, Kind2D, PixelFont, Property, PropertyValue, SpriteImage,
};
use tern_lang::{
    Args, ClassSpec, Construct, HostValue, Native, PropertySpec, Value, Vm, VmResult, WeakHandle,
};

use crate::context::{ctx, define_class};
use crate::convert::{
    absent, color, integer, items, number, number_or, raise, string, text_value, type_error,
};
use crate::image::{new_image, sheet_of};
use crate::math::{ColorObject, new_color};
use crate::node::{UNNAMED, this};
use crate::node3d::{NODE, assign, init, view};

// ----- The objects a node was given -----

/// The objects that nodes were given, by node and attribute, without keeping them alive: the node's
/// own object does.
#[derive(Default)]
pub(crate) struct Given {
    objects: RefCell<HashMap<(NodeId, &'static str), WeakHandle>>,
    /// The size at which the entries of collected objects are thrown out.
    prune_at: RefCell<usize>,
}

/// The object `owner`, of the node `id`, now has `value` as its `slot`; `None` empties it.
pub(crate) fn give(
    vm: &mut Vm,
    owner: Value,
    id: NodeId,
    slot: &'static str,
    value: Option<Value>,
) -> VmResult<()> {
    let ctx = ctx(vm);
    let owner = vm.to_host(owner);
    // The new one first: it may be the old one.
    let new = match value.filter(|&value| !absent(value)) {
        Some(value) => {
            let value = vm.to_host(value);
            vm.keep(&owner, &value).map_err(|e| vm.reraise(&e))?;
            match &value {
                HostValue::Object(handle) => Some(vm.downgrade(handle)),
                _ => None,
            }
        }
        None => None,
    };
    let old = ctx.given.objects.borrow_mut().remove(&(id, slot));
    if let Some(old) = old.and_then(|weak| vm.upgrade(&weak)) {
        vm.unkeep(&owner, &HostValue::Object(old));
    }
    let Some(new) = new else {
        return Ok(());
    };
    let full = {
        let mut objects = ctx.given.objects.borrow_mut();
        objects.insert((id, slot), new);
        objects.len() >= (*ctx.given.prune_at.borrow()).max(64)
    };
    if full {
        let mut entries = std::mem::take(&mut *ctx.given.objects.borrow_mut());
        entries.retain(|_, weak| vm.upgrade(weak).is_some());
        *ctx.given.prune_at.borrow_mut() = 2 * entries.len();
        *ctx.given.objects.borrow_mut() = entries;
    }
    Ok(())
}

/// What a node was given as its `slot`, or `None`.
pub(crate) fn given(vm: &mut Vm, id: NodeId, slot: &'static str) -> Value {
    let weak = ctx(vm).given.objects.borrow().get(&(id, slot)).cloned();
    match weak.and_then(|weak| vm.upgrade(&weak)) {
        Some(handle) => vm.object_value(&handle),
        None => Value::None,
    }
}

// ----- Constructors -----

/// The names every node of the 2D tree takes.
pub(crate) const PLACE: [&str; 5] = ["position", "global_position", "rotation", "scale", "z"];

macro_rules! constructor {
    ($function:ident, $positional:expr, $($group:expr),+) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            init(vm, args, &$positional, &[$(&$group),+])
        }
    };
}

constructor!(node2d_init, ["name"], NODE, PLACE);
constructor!(
    sprite_init,
    ["image"],
    NODE,
    PLACE,
    ["image", "frame", "flip_x", "flip_y", "tint", "centered"]
);
constructor!(
    animated_init,
    ["animations"],
    NODE,
    PLACE,
    ["animations", "flip_x", "flip_y", "tint", "centered"]
);
constructor!(
    label_init,
    ["text"],
    NODE,
    PLACE,
    ["text", "fg", "bg", "align", "pixel_font"]
);
constructor!(
    tile_map_init,
    ["tileset"],
    NODE,
    PLACE,
    ["tileset", "solid_ids", "layer"]
);
constructor!(camera_init, ["name"], NODE, PLACE, ["zoom"]);
constructor!(
    particles_init,
    ["name"],
    NODE,
    PLACE,
    [
        "amount",
        "lifetime",
        "velocity",
        "spread",
        "gravity",
        "color_ramp",
        "emitting"
    ]
);
constructor!(
    audio_init,
    ["sound"],
    NODE,
    ["sound", "volume", "pitch", "loop", "spatial"]
);
constructor!(timer_init, ["wait_time"], NODE, ["wait_time", "one_shot"]);

fn payload(vm: &mut Vm, kind: Kind2D) -> VmResult<Box<dyn Any>> {
    let handle = node2d::create(&ctx(vm).shared, kind, kind.name(), Some(UNNAMED));
    Ok(Box::new(handle))
}

// ----- Vectors, numbers, booleans, colors and text -----

macro_rules! view_property {
    ($name:literal, $field:ident) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: |vm, args| view(vm, &args, Field::$field),
            },
            set: Some(Native {
                name: $name,
                func: |vm, args| assign(vm, &args, Field::$field),
            }),
        }
    };
}

fn property_value(vm: &mut Vm, value: Value, property: Property) -> VmResult<PropertyValue> {
    Ok(match value {
        Value::None => PropertyValue::None,
        Value::Bool(b) => PropertyValue::Bool(b),
        Value::Int(i) => PropertyValue::Int(i),
        Value::Float(f) => PropertyValue::Number(f),
        _ => {
            if let Some(color) = vm.payload::<ColorObject>(value) {
                PropertyValue::Color(color.0)
            } else if let HostValue::Str(text) = vm.to_host(value) {
                PropertyValue::Str(text)
            } else {
                // Such as a member of an `IntEnum`.
                PropertyValue::Int(integer(vm, value, property.name())?)
            }
        }
    })
}

fn read(vm: &mut Vm, args: &Args, property: Property) -> VmResult<Value> {
    let id = this(vm, args)?;
    Ok(
        match node2d::get(&ctx(vm).shared, id, property).map_err(raise)? {
            PropertyValue::None => Value::None,
            PropertyValue::Int(i) => Value::Int(i),
            PropertyValue::Number(n) => Value::Float(n),
            PropertyValue::Bool(b) => Value::Bool(b),
            PropertyValue::Color(c) => new_color(vm, c),
            PropertyValue::Str(text) => text_value(vm, &text),
        },
    )
}

fn write(vm: &mut Vm, args: &Args, property: Property) -> VmResult<Value> {
    let id = this(vm, args)?;
    let value = property_value(vm, args.positional[1], property)?;
    node2d::set(&ctx(vm).shared, id, property, value).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! value_property {
    ($name:literal, $property:ident) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: |vm, args| read(vm, &args, Property::$property),
            },
            set: Some(Native {
                name: $name,
                func: |vm, args| write(vm, &args, Property::$property),
            }),
        }
    };
}

macro_rules! property {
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

// ----- Node2D -----

fn z(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let z = node::z(&ctx(vm).shared, id).ok_or_else(|| type_error("this node has no z"))?;
    Ok(Value::Float(z))
}

fn set_z(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let z = number(vm, args.positional[1], "z")?;
    node::set_z(&ctx(vm).shared, id, z).map_err(raise)?;
    Ok(Value::None)
}

static NODE2D: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::Node2D)),
    methods: &[method!("__init__", node2d_init)],
    properties: &[
        view_property!("position", Position),
        view_property!("global_position", GlobalPosition),
        view_property!("scale", Scale),
        value_property!("rotation", Rotation),
        property!("z", z, set_z),
    ],
    ..ClassSpec::new("Node2D")
};

// ----- Sprites -----

fn image(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match node2d::image(&ctx(vm).shared, id).map_err(raise)? {
        // A picture has one object; a sheet is the one that was given.
        Some(SpriteImage::Image(image)) => new_image(vm, image),
        Some(SpriteImage::Sheet(_)) => given(vm, id, "image"),
        None => Value::None,
    })
}

fn set_image(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let value = args.positional[1];
    let picture = if absent(value) {
        None
    } else if let Some(image) = vm.payload::<Image>(value) {
        Some(SpriteImage::Image(image.clone()))
    } else {
        let sheet = sheet_of(vm, value, "Sprite.image")
            .map_err(|_| type_error("Sprite.image must be an Image, a SpriteSheet or None"))?;
        Some(SpriteImage::Sheet(sheet))
    };
    node2d::set_image(&ctx(vm).shared, id, picture).map_err(raise)?;
    give(vm, args.positional[0], id, "image", Some(value))?;
    Ok(Value::None)
}

static SPRITE: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::Sprite)),
    methods: &[method!("__init__", sprite_init)],
    properties: &[
        property!("image", image, set_image),
        value_property!("frame", Frame),
        value_property!("flip_x", FlipX),
        value_property!("flip_y", FlipY),
        value_property!("tint", Tint),
        value_property!("centered", Centered),
    ],
    ..ClassSpec::new("Sprite")
};

// ----- AnimatedSprite -----

const ANIMATIONS: &str =
    "AnimatedSprite.animations must be a dict of name: (sheet, frames, frames per second)";

/// The animations as a new dict, of the sheets that were given.
fn animations(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    node2d::animations(&ctx(vm).shared, id).map_err(raise)?;
    let kept = given(vm, id, "animations");
    let kept = vm.to_host(kept);
    let mut entries = vm.dict_entries(&kept).unwrap_or_default();
    // The lists of frames are new too: changing what was read changes nothing.
    for (_, entry) in &mut entries {
        let value = vm.to_value(entry);
        let parts = items(vm, value)?;
        let [sheet, frames, fps] = &parts[..] else {
            continue;
        };
        let frames = vm.to_value(frames);
        let frames = items(vm, frames)?;
        let frames = vm.new_list(&frames);
        *entry = vm.new_tuple(&[sheet.clone(), frames, fps.clone()]);
    }
    let dict = vm.new_dict_of(&entries).map_err(|e| vm.reraise(&e))?;
    Ok(vm.to_value(&dict))
}

fn set_animations(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let value = vm.to_host(args.positional[1]);
    let entries = vm
        .dict_entries(&value)
        .ok_or_else(|| type_error(ANIMATIONS))?;
    let mut list = Vec::with_capacity(entries.len());
    let mut kept = Vec::with_capacity(entries.len());
    for (name, entry) in entries {
        let HostValue::Str(name_text) = &name else {
            return Err(type_error(ANIMATIONS));
        };
        let entry = vm.to_value(&entry);
        let parts = items(vm, entry)?;
        let [sheet, frames, fps] = &parts[..] else {
            return Err(type_error(ANIMATIONS));
        };
        let sheet_value = vm.to_value(sheet);
        let sheet_given = sheet_of(vm, sheet_value, "AnimatedSprite.animations: the sheet")?;
        let frames_value = vm.to_value(frames);
        let frames = items(vm, frames_value)?;
        let mut numbers = Vec::with_capacity(frames.len());
        for frame in &frames {
            let frame = vm.to_value(frame);
            numbers.push(integer(vm, frame, "AnimatedSprite.animations: a frame")?);
        }
        let fps_value = vm.to_value(fps);
        let fps_number = number(vm, fps_value, "AnimatedSprite.animations: fps")?;
        let numbered: Vec<HostValue> = numbers.iter().map(|&n| HostValue::Int(n)).collect();
        let numbered = vm.new_list(&numbered);
        let copy = vm.new_tuple(&[sheet.clone(), numbered, fps.clone()]);
        list.push((
            name_text.clone(),
            AnimationValue {
                sheet: sheet_given,
                frames: numbers,
                fps: fps_number,
            },
        ));
        kept.push((name, copy));
    }
    let kept = vm.new_dict_of(&kept).map_err(|e| vm.reraise(&e))?;
    node2d::set_animations(&ctx(vm).shared, id, list).map_err(raise)?;
    // The dict keeps the sheets.
    let kept = vm.to_value(&kept);
    give(vm, args.positional[0], id, "animations", Some(kept))?;
    Ok(Value::None)
}

fn play(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("AnimatedSprite.play", 1, &["name"], 1, &[])?;
    let name = string(vm, values[0], "AnimatedSprite.play: name")?;
    node2d::play_animation(&ctx(vm).shared, id, &name).map_err(raise)?;
    Ok(Value::None)
}

static ANIMATED: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::AnimatedSprite)),
    methods: &[method!("__init__", animated_init), method!("play", play)],
    properties: &[
        property!("animations", animations, set_animations),
        value_property!("flip_x", FlipX),
        value_property!("flip_y", FlipY),
        value_property!("tint", Tint),
        value_property!("centered", Centered),
    ],
    ..ClassSpec::new("AnimatedSprite")
};

// ----- Label -----

fn pixel_font(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(
        match node2d::pixel_font(&ctx(vm).shared, id).map_err(raise)? {
            PixelFont::Off => Value::Bool(false),
            PixelFont::BuiltIn => Value::Bool(true),
            PixelFont::File(path) => text_value(vm, &path),
        },
    )
}

fn set_pixel_font(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let choice = match args.positional[1] {
        Value::Bool(false) | Value::None => PixelFont::Off,
        Value::Bool(true) => PixelFont::BuiltIn,
        value => PixelFont::File(string(vm, value, "Label.pixel_font")?),
    };
    node2d::set_pixel_font(&ctx(vm).shared, id, choice).map_err(raise)?;
    Ok(Value::None)
}

static LABEL: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::Label)),
    methods: &[method!("__init__", label_init)],
    properties: &[
        value_property!("text", Text),
        value_property!("fg", Fg),
        value_property!("bg", Bg),
        value_property!("align", Align),
        property!("pixel_font", pixel_font, set_pixel_font),
    ],
    ..ClassSpec::new("Label")
};

// ----- TileMap -----

fn tileset(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match node2d::tileset(&ctx(vm).shared, id).map_err(raise)? {
        Some(_) => given(vm, id, "tileset"),
        None => Value::None,
    })
}

fn set_tileset(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let value = args.positional[1];
    let sheet = if absent(value) {
        None
    } else {
        Some(sheet_of(vm, value, "TileMap.tileset")?)
    };
    node2d::set_tileset(&ctx(vm).shared, id, sheet).map_err(raise)?;
    give(vm, args.positional[0], id, "tileset", Some(value))?;
    Ok(Value::None)
}

fn set_tile(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("TileMap.set", 1, &["cx", "cy", "id"], 3, &[])?;
    let cx = integer(vm, values[0], "TileMap.set: cx")?;
    let cy = integer(vm, values[1], "TileMap.set: cy")?;
    let tile = if absent(values[2]) {
        None
    } else {
        Some(integer(vm, values[2], "TileMap.set: id")?)
    };
    node2d::set_tile(&ctx(vm).shared, id, cx, cy, tile).map_err(raise)?;
    Ok(Value::None)
}

fn get_tile(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("TileMap.get", 1, &["cx", "cy"], 2, &[])?;
    let cx = integer(vm, values[0], "TileMap.get: cx")?;
    let cy = integer(vm, values[1], "TileMap.get: cy")?;
    let tile = node2d::tile(&ctx(vm).shared, id, cx, cy).map_err(raise)?;
    Ok(tile.map_or(Value::None, Value::Int))
}

fn solid_ids(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let ids = node2d::solid_ids(&ctx(vm).shared, id).map_err(raise)?;
    let ids: Vec<HostValue> = ids.into_iter().map(HostValue::Int).collect();
    let list = vm.new_list(&ids);
    Ok(vm.to_value(&list))
}

fn set_solid_ids(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let parts = items(vm, args.positional[1])?;
    let mut ids = Vec::with_capacity(parts.len());
    for part in &parts {
        let part = vm.to_value(part);
        ids.push(integer(vm, part, "TileMap.solid_ids: a tile")?);
    }
    node2d::set_solid_ids(&ctx(vm).shared, id, &ids).map_err(raise)?;
    Ok(Value::None)
}

static TILE_MAP: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::TileMap)),
    methods: &[
        method!("__init__", tile_map_init),
        method!("set", set_tile),
        method!("get", get_tile),
    ],
    properties: &[
        property!("tileset", tileset, set_tileset),
        property!("solid_ids", solid_ids, set_solid_ids),
        value_property!("layer", Layer),
    ],
    ..ClassSpec::new("TileMap")
};

// ----- Camera2D -----

fn follow(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("Camera2D.follow", 1, &["node", "smooth"], 1, &[])?;
    let target = if absent(values[0]) {
        None
    } else {
        Some(crate::node::node_of(
            vm,
            values[0],
            "Camera2D.follow: node",
        )?)
    };
    let smooth = number_or(vm, values[1], "Camera2D.follow: smooth", 0.0)?;
    node2d::follow(&ctx(vm).shared, id, target, smooth).map_err(raise)?;
    Ok(Value::None)
}

fn shake(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("Camera2D.shake", 1, &["amount", "dur"], 2, &[])?;
    let amount = number(vm, values[0], "Camera2D.shake: amount")?;
    let duration = number(vm, values[1], "Camera2D.shake: dur")?;
    node2d::shake(&ctx(vm).shared, id, amount, duration).map_err(raise)?;
    Ok(Value::None)
}

static CAMERA: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::Camera2D)),
    methods: &[
        method!("__init__", camera_init),
        method!("follow", follow),
        method!("shake", shake),
    ],
    properties: &[value_property!("zoom", Zoom)],
    ..ClassSpec::new("Camera2D")
};

// ----- Particles -----

fn color_ramp(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let colors = node2d::color_ramp(&ctx(vm).shared, id).map_err(raise)?;
    let colors: Vec<HostValue> = colors
        .into_iter()
        .map(|c| crate::context::held(vm, "color", ColorObject(c)))
        .collect();
    let list = vm.new_list(&colors);
    Ok(vm.to_value(&list))
}

fn set_color_ramp(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let parts = items(vm, args.positional[1])?;
    let mut colors = Vec::with_capacity(parts.len());
    for part in &parts {
        let part = vm.to_value(part);
        colors.push(color(vm, part, "Particles.color_ramp: a color")?);
    }
    node2d::set_color_ramp(&ctx(vm).shared, id, &colors).map_err(raise)?;
    Ok(Value::None)
}

fn burst(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("Particles.burst", 1, &["n"], 1, &[])?;
    let n = integer(vm, values[0], "Particles.burst: n")?;
    node2d::burst(&ctx(vm).shared, id, n).map_err(raise)?;
    Ok(Value::None)
}

static PARTICLES: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::Particles)),
    methods: &[method!("__init__", particles_init), method!("burst", burst)],
    properties: &[
        value_property!("amount", Amount),
        value_property!("lifetime", Lifetime),
        view_property!("velocity", Velocity),
        value_property!("spread", Spread),
        view_property!("gravity", Gravity),
        property!("color_ramp", color_ramp, set_color_ramp),
        value_property!("emitting", Emitting),
    ],
    ..ClassSpec::new("Particles")
};

// ----- AudioSource -----

fn sound(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match node2d::sound(&ctx(vm).shared, id).map_err(raise)? {
        Some(_) => given(vm, id, "sound"),
        None => Value::None,
    })
}

fn set_sound(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let value = args.positional[1];
    let sound = if absent(value) {
        None
    } else {
        match vm.payload::<Sound>(value) {
            Some(sound) => Some(sound.clone()),
            None => return Err(type_error("AudioSource.sound must be a Sound or None")),
        }
    };
    node2d::set_sound(&ctx(vm).shared, id, sound).map_err(raise)?;
    give(vm, args.positional[0], id, "sound", Some(value))?;
    Ok(Value::None)
}

fn play_source(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("AudioSource.play", 1, &[], 0, &[])?;
    let id = this(vm, &args)?;
    node2d::play_source(&ctx(vm).shared, id).map_err(raise)?;
    Ok(Value::None)
}

fn stop_source(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("AudioSource.stop", 1, &[], 0, &[])?;
    let id = this(vm, &args)?;
    node2d::stop_source(&ctx(vm).shared, id).map_err(raise)?;
    Ok(Value::None)
}

static AUDIO_SOURCE: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::AudioSource)),
    methods: &[
        method!("__init__", audio_init),
        method!("play", play_source),
        method!("stop", stop_source),
    ],
    properties: &[
        property!("sound", sound, set_sound),
        value_property!("volume", Volume),
        value_property!("pitch", Pitch),
        value_property!("loop", Loop),
        value_property!("spatial", Spatial),
    ],
    ..ClassSpec::new("AudioSource")
};

// ----- Timer -----

fn start(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Timer.start", 1, &[], 0, &[])?;
    let id = this(vm, &args)?;
    node2d::start_timer(&ctx(vm).shared, id).map_err(raise)?;
    Ok(Value::None)
}

fn stop(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Timer.stop", 1, &[], 0, &[])?;
    let id = this(vm, &args)?;
    node2d::stop_timer(&ctx(vm).shared, id).map_err(raise)?;
    Ok(Value::None)
}

static TIMER: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind2D::Timer)),
    methods: &[
        method!("__init__", timer_init),
        method!("start", start),
        method!("stop", stop),
    ],
    properties: &[
        value_property!("wait_time", WaitTime),
        value_property!("one_shot", OneShot),
    ],
    ..ClassSpec::new("Timer")
};

/// Gives every object of a native class a signal of its own under `name`.
pub(crate) fn signal(vm: &mut Vm, class: &HostValue, name: &str) {
    let signals = ctx(vm).class("Signal");
    let signal = vm
        .invoke(&signals, &[], &[])
        .expect("a signal can always be made");
    vm.define_attribute(class, name, &signal);
}

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    define_class(vm, Some(te), &NODE2D, Some("Node"));
    for spec in [&SPRITE, &LABEL, &TILE_MAP, &CAMERA, &PARTICLES] {
        define_class(vm, Some(te), spec, Some("Node2D"));
    }
    let animated = define_class(vm, Some(te), &ANIMATED, Some("Node2D"));
    signal(vm, &animated, "finished");
    define_class(vm, Some(te), &AUDIO_SOURCE, Some("Node"));
    // `te.after` gives a timer of its own kind, known to the binding by the same name: this class
    // is not entered in its list of classes.
    let node = ctx(vm).class("Node");
    let timer = vm.register_class(&TIMER, "te", Some(&node));
    vm.define_attribute(te, "Timer", &timer);
    signal(vm, &timer, "timeout");
}
