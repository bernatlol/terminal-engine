//! 2D drawing on the pixel layer (`docs/API.md` §3). `te.image` and `te.sprite` are with the images.

use te_api::math::Rect;
use te_api::{DVec2, Rgba, draw};
use tern_lang::{Args, HostValue, Native, Value, Vm, VmResult};

use crate::context::{ctx, functions};
use crate::convert::{color, color_or, items, number, point, raise, string, truth_or, type_error};
use crate::math::{ColorObject, new_color, new_rect};

/// The arguments of a drawing call: `names` are numbers, then the color `c`.
fn shape<const N: usize>(
    vm: &mut Vm,
    args: &Args,
    function: &str,
    names: [&str; N],
) -> VmResult<([f64; N], Rgba)> {
    // The names and the messages are only made for a call that needs them: these run thousands
    // of times a frame.
    let values;
    let given: &[Value] = if args.keywords.is_empty() && args.positional.len() == N + 1 {
        &args.positional
    } else {
        let mut parameters = names.to_vec();
        parameters.push("c");
        values = args.bind(function, 0, &parameters, parameters.len(), &[])?;
        &values
    };
    let numbers = some_numbers(vm, given, function, names)?;
    let color = match vm.payload::<ColorObject>(given[N]) {
        Some(color) => color.0,
        None => color(vm, given[N], &format!("{function}: c"))?,
    };
    Ok((numbers, color))
}

fn some_numbers<const N: usize>(
    vm: &mut Vm,
    values: &[Value],
    function: &str,
    names: [&str; N],
) -> VmResult<[f64; N]> {
    let mut out = [0.0; N];
    for ((out, value), name) in out.iter_mut().zip(values).zip(names) {
        *out = match *value {
            // Without a message made for every number of every call.
            Value::Float(f) => f,
            Value::Int(i) => i as f64,
            value => number(vm, value, &format!("{function}: {name}"))?,
        };
    }
    Ok(out)
}

fn cls(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.cls", 0, &["c"], 0, &[])?;
    let color = color_or(vm, values[0], "te.cls: c", Rgba::BLACK)?;
    draw::cls(&ctx(vm).shared, color);
    Ok(Value::None)
}

fn pset(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ([x, y], c) = shape(vm, &args, "te.pset", ["x", "y"])?;
    draw::pset(&ctx(vm).shared, x, y, c);
    Ok(Value::None)
}

fn pget(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.pget", 0, &["x", "y"], 2, &[])?;
    let [x, y] = some_numbers(vm, &values, "te.pget", ["x", "y"])?;
    let color = draw::pget(&ctx(vm).shared, x, y);
    Ok(new_color(vm, color))
}

fn line(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["x0", "y0", "x1", "y1", "c", "aa"];
    let values = args.bind("te.line", 0, names, 5, &[])?;
    let [x0, y0, x1, y1] = some_numbers(vm, &values, "te.line", ["x0", "y0", "x1", "y1"])?;
    let c = color(vm, values[4], "te.line: c")?;
    let antialias = truth_or(vm, values[5], false)?;
    let (from, to) = (DVec2::new(x0, y0), DVec2::new(x1, y1));
    draw::line(&ctx(vm).shared, from, to, c, antialias);
    Ok(Value::None)
}

/// `te.rect(x, y, w, h, c)` draws an outline; `te.rect(x, y, w, h)` is a value.
fn rect(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.rect", 0, &["x", "y", "w", "h", "c"], 4, &[])?;
    let [x, y, w, h] = some_numbers(vm, &values, "te.rect", ["x", "y", "w", "h"])?;
    if values[4].is_undefined() {
        return Ok(new_rect(vm, Rect::new(x, y, w, h)));
    }
    let c = color(vm, values[4], "te.rect: c")?;
    draw::rect(&ctx(vm).shared, x, y, w, h, c);
    Ok(Value::None)
}

fn rectfill(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ([x, y, w, h], c) = shape(vm, &args, "te.rectfill", ["x", "y", "w", "h"])?;
    draw::rectfill(&ctx(vm).shared, x, y, w, h, c);
    Ok(Value::None)
}

fn circ(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ([x, y, r], c) = shape(vm, &args, "te.circ", ["x", "y", "r"])?;
    draw::circ(&ctx(vm).shared, x, y, r, c);
    Ok(Value::None)
}

fn circfill(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ([x, y, r], c) = shape(vm, &args, "te.circfill", ["x", "y", "r"])?;
    draw::circfill(&ctx(vm).shared, x, y, r, c);
    Ok(Value::None)
}

fn ellipse(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ([x, y, rx, ry], c) = shape(vm, &args, "te.ellipse", ["x", "y", "rx", "ry"])?;
    draw::ellipse(&ctx(vm).shared, x, y, rx, ry, c);
    Ok(Value::None)
}

fn triangle(vm: &mut Vm, args: &Args, function: &str) -> VmResult<([DVec2; 3], Rgba)> {
    let names = ["x0", "y0", "x1", "y1", "x2", "y2"];
    let ([x0, y0, x1, y1, x2, y2], c) = shape(vm, args, function, names)?;
    let points = [DVec2::new(x0, y0), DVec2::new(x1, y1), DVec2::new(x2, y2)];
    Ok((points, c))
}

fn tri(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let (points, c) = triangle(vm, &args, "te.tri")?;
    draw::tri(&ctx(vm).shared, points, c);
    Ok(Value::None)
}

fn trifill(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let (points, c) = triangle(vm, &args, "te.trifill")?;
    draw::trifill(&ctx(vm).shared, points, c);
    Ok(Value::None)
}

fn poly(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.poly", 0, &["points", "c", "fill"], 2, &[])?;
    let given =
        items(vm, values[0]).map_err(|_| type_error("te.poly: points must be a list of points"))?;
    let mut points = Vec::with_capacity(given.len().min(100_000));
    for item in &given {
        let item = vm.to_value(item);
        points.push(point(vm, item, "te.poly: each point")?);
    }
    let c = color(vm, values[1], "te.poly: c")?;
    let fill = truth_or(vm, values[2], false)?;
    draw::poly(&ctx(vm).shared, &points, c, fill).map_err(raise)?;
    Ok(Value::None)
}

fn pixel_text(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["x", "y", "s", "c", "font", "scale"];
    let values = args.bind("te.pixel_text", 0, names, 4, &[])?;
    let [x, y] = some_numbers(vm, &values, "te.pixel_text", ["x", "y"])?;
    let text = string(vm, values[2], "te.pixel_text: s")?;
    let c = color(vm, values[3], "te.pixel_text: c")?;
    let font = crate::convert::optional_string(vm, values[4], "te.pixel_text: font")?;
    let scale = crate::convert::integer_or(vm, values[5], "te.pixel_text: scale", 1)?;
    let shared = ctx(vm).shared.clone();
    draw::pixel_text(&shared, x, y, &text, c, font.as_deref(), scale).map_err(raise)?;
    Ok(Value::None)
}

/// `te.clip(x, y, w, h)` limits drawing to a rectangle; `te.clip()` lifts the limit.
fn clip(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.clip", 0, &["x", "y", "w", "h"], 0, &[])?;
    let area = match values.iter().filter(|v| !v.is_undefined()).count() {
        0 => None,
        4 => {
            let [x, y, w, h] = some_numbers(vm, &values, "te.clip", ["x", "y", "w", "h"])?;
            Some(Rect::new(x, y, w, h))
        }
        _ => return Err(type_error("te.clip() takes x, y, w and h, or nothing")),
    };
    draw::clip(&ctx(vm).shared, area);
    Ok(Value::None)
}

fn camera2d(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.camera2d", 0, &["x", "y"], 2, &[])?;
    let [x, y] = some_numbers(vm, &values, "te.camera2d", ["x", "y"])?;
    draw::camera2d(&ctx(vm).shared, x, y);
    Ok(Value::None)
}

macro_rules! function {
    ($name:ident) => {
        Native {
            name: stringify!($name),
            func: $name,
        }
    };
}

static FUNCTIONS: [Native; 15] = [
    function!(cls),
    function!(pset),
    function!(pget),
    function!(line),
    function!(rect),
    function!(rectfill),
    function!(circ),
    function!(circfill),
    function!(ellipse),
    function!(tri),
    function!(trifill),
    function!(poly),
    function!(pixel_text),
    function!(clip),
    function!(camera2d),
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    functions(vm, te, &FUNCTIONS);
}
