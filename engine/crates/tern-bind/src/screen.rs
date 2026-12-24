//! `te.screen` and `te.caps` (`docs/API.md` §2).

use te_api::screen;
use tern_lang::{Args, ClassSpec, HostValue, Native, PropertySpec, Value, Vm, VmResult};

use crate::context::{ctx, define_class, held};
use crate::convert::{absent, color, items, raise, string, text_value};
use crate::math::ColorObject;

macro_rules! reader {
    ($function:ident, $shared:ident, $value:expr) => {
        fn $function(vm: &mut Vm, _args: Args) -> VmResult<Value> {
            let $shared = &ctx(vm).shared;
            Ok($value)
        }
    };
}

reader!(width, shared, Value::Int(screen::width(shared).into()));
reader!(height, shared, Value::Int(screen::height(shared).into()));
reader!(cols, shared, Value::Int(screen::cols(shared).into()));
reader!(rows, shared, Value::Int(screen::rows(shared).into()));
reader!(
    pixel_aspect,
    shared,
    Value::Float(screen::pixel_aspect(shared))
);

fn mode(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let name = screen::mode(&ctx(vm).shared);
    Ok(text_value(vm, name))
}

fn set_mode(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.screen.set_mode", 1, &["m"], 1, &[])?;
    let name = string(vm, values[0], "te.screen.set_mode: m")?;
    screen::set_mode(&ctx(vm).shared, &name).map_err(raise)?;
    Ok(Value::None)
}

fn colors(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let name = screen::colors(&ctx(vm).shared);
    Ok(text_value(vm, name))
}

fn set_colors(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let name = string(vm, args.positional[1], "te.screen.colors")?;
    screen::set_colors(&ctx(vm).shared, &name).map_err(raise)?;
    Ok(Value::None)
}

fn dither(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let name = screen::dither(&ctx(vm).shared);
    Ok(text_value(vm, name))
}

fn set_dither(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let name = string(vm, args.positional[1], "te.screen.dither")?;
    screen::set_dither(&ctx(vm).shared, &name).map_err(raise)?;
    Ok(Value::None)
}

fn palette(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let Some(colors) = screen::palette(&ctx(vm).shared) else {
        return Ok(Value::None);
    };
    let colors: Vec<HostValue> = colors
        .into_iter()
        .map(|color| held(vm, "color", ColorObject(color)))
        .collect();
    let list = vm.new_list(&colors);
    Ok(vm.to_value(&list))
}

fn set_palette(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = args.positional[1];
    let colors = if absent(value) {
        None
    } else {
        let parts = items(vm, value)?;
        let mut colors = Vec::with_capacity(parts.len().min(256));
        for part in &parts {
            let part = vm.to_value(part);
            colors.push(color(vm, part, "te.screen.palette")?);
        }
        Some(colors)
    };
    screen::set_palette(&ctx(vm).shared, colors.as_deref()).map_err(raise)?;
    Ok(Value::None)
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

static SCREEN: ClassSpec = ClassSpec {
    methods: &[Native {
        name: "set_mode",
        func: set_mode,
    }],
    properties: &[
        property!("width", width),
        property!("height", height),
        property!("cols", cols),
        property!("rows", rows),
        property!("mode", mode),
        property!("pixel_aspect", pixel_aspect),
        property!("colors", colors, set_colors),
        property!("dither", dither, set_dither),
        property!("palette", palette, set_palette),
    ],
    ..ClassSpec::new("Screen")
};

macro_rules! capability {
    ($function:ident, $field:ident) => {
        fn $function(vm: &mut Vm, _args: Args) -> VmResult<Value> {
            Ok(Value::Bool(screen::caps(&ctx(vm).shared).$field))
        }
    };
}

capability!(sixel, sixel);
capability!(kitty, kitty_graphics);
capability!(truecolor, truecolor);
capability!(key_release, key_release);

fn glyphs(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let glyphs = screen::caps(&ctx(vm).shared).glyphs;
    let entries: Vec<(HostValue, HostValue)> = [
        ("quadrants", glyphs.quadrants),
        ("sextants", glyphs.sextants),
        ("braille", glyphs.braille),
        ("octants", glyphs.octants),
    ]
    .into_iter()
    .map(|(name, known)| {
        let known = known.map_or(HostValue::None, HostValue::Bool);
        (HostValue::Str(name.to_string()), known)
    })
    .collect();
    let dict = vm.new_dict_of(&entries).map_err(|e| vm.reraise(&e))?;
    Ok(vm.to_value(&dict))
}

static CAPS: ClassSpec = ClassSpec {
    properties: &[
        property!("sixel", sixel),
        property!("kitty", kitty),
        property!("truecolor", truecolor),
        property!("key_release", key_release),
        property!("glyphs", glyphs),
    ],
    ..ClassSpec::new("Caps")
};

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    define_class(vm, None, &SCREEN, None);
    define_class(vm, None, &CAPS, None);
    for (name, class) in [("screen", "Screen"), ("caps", "Caps")] {
        let object = held(vm, class, ());
        vm.define_attribute(te, name, &object);
    }
}
