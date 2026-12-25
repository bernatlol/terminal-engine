//! 2D drawing on the pixel layer, text on the cell layer, `te.screen` and `te.caps`
//! (`docs/API.md` §2 to §4).

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};
use te_api::math::Rect;
use te_api::text::{self, Border, TextStyle};
use te_api::{DVec2, Rgba, draw, screen};

use crate::convert::{
    self, bind, color, color_or, given, number, optional_color, optional_string, raise, string,
    truth_or, type_error,
};
use crate::engine::shared;
use crate::values::{PyColor, PyRect};

/// The arguments of a drawing call: `names` are numbers, then the color `c`.
fn shape<const N: usize>(
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
    function: &str,
    names: [&str; N],
) -> PyResult<([f64; N], Rgba)> {
    // The names and the messages are only made for a call that needs them: these run thousands
    // of times a frame.
    let mut out = [0.0; N];
    if kwargs.is_none() && args.len() == N + 1 {
        for (at, out) in out.iter_mut().enumerate() {
            let value = args.get_borrowed_item(at)?;
            // Without a message made for every number of every call.
            *out = if let Ok(f) = value.cast_exact::<pyo3::types::PyFloat>() {
                f.value()
            } else if let Ok(i) = value.cast_exact::<pyo3::types::PyInt>()
                && let Ok(n) = i.extract::<f64>()
            {
                n
            } else {
                number(&value, &format!("{function}: {}", names[at]))?
            };
        }
        let c = args.get_borrowed_item(N)?;
        let c = match c.cast_exact::<PyColor>() {
            Ok(c) => c.get().0,
            Err(_) => color(&c, &format!("{function}: c"))?,
        };
        return Ok((out, c));
    }
    let mut parameters = names.to_vec();
    parameters.push("c");
    let values = bind(args, kwargs, function, &parameters, parameters.len(), &[])?;
    for ((out, value), name) in out.iter_mut().zip(&values).zip(names) {
        let value = given(value)?;
        *out = match value.cast_exact::<pyo3::types::PyFloat>() {
            Ok(f) => f.value(),
            Err(_) => number(value, &format!("{function}: {name}"))?,
        };
    }
    let c = color(given(&values[N])?, &format!("{function}: c"))?;
    Ok((out, c))
}

fn some_numbers<const N: usize>(
    values: &[convert::Bound_<'_>],
    function: &str,
    names: [&str; N],
) -> PyResult<[f64; N]> {
    let mut out = [0.0; N];
    for ((out, value), name) in out.iter_mut().zip(values).zip(names) {
        *out = number(given(value)?, &format!("{function}: {name}"))?;
    }
    Ok(out)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn cls(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.cls", &["c"], 0, &[])?;
    let color = color_or(&values[0], "te.cls: c", Rgba::BLACK)?;
    draw::cls(&shared()?, color);
    Ok(())
}

macro_rules! shape_function {
    ($name:ident, [$($p:ident : $n:literal),+], |$s:ident, $c:ident| $call:expr) => {
        #[pyfunction]
        #[pyo3(signature = (*args, **kwargs))]
        fn $name(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
            let ([$($p),+], $c) =
                shape(args, kwargs, concat!("te.", stringify!($name)), [$($n),+])?;
            let $s = &shared()?;
            $call;
            Ok(())
        }
    };
}

shape_function!(pset, [x: "x", y: "y"], |s, c| draw::pset(s, x, y, c));
shape_function!(rectfill, [x: "x", y: "y", w: "w", h: "h"], |s, c| {
    draw::rectfill(s, x, y, w, h, c)
});
shape_function!(circ, [x: "x", y: "y", r: "r"], |s, c| draw::circ(s, x, y, r, c));
shape_function!(circfill, [x: "x", y: "y", r: "r"], |s, c| draw::circfill(s, x, y, r, c));
shape_function!(ellipse, [x: "x", y: "y", rx: "rx", ry: "ry"], |s, c| {
    draw::ellipse(s, x, y, rx, ry, c)
});
shape_function!(
    tri,
    [a: "x0", b: "y0", d: "x1", e: "y1", f: "x2", g: "y2"],
    |s, c| draw::tri(s, [DVec2::new(a, b), DVec2::new(d, e), DVec2::new(f, g)], c)
);
shape_function!(
    trifill,
    [a: "x0", b: "y0", d: "x1", e: "y1", f: "x2", g: "y2"],
    |s, c| draw::trifill(s, [DVec2::new(a, b), DVec2::new(d, e), DVec2::new(f, g)], c)
);

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn pget(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<PyColor> {
    let values = bind(args, kwargs, "te.pget", &["x", "y"], 2, &[])?;
    let [x, y] = some_numbers(&values, "te.pget", ["x", "y"])?;
    Ok(PyColor(draw::pget(&shared()?, x, y)))
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn line(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["x0", "y0", "x1", "y1", "c", "aa"];
    let values = bind(args, kwargs, "te.line", names, 5, &[])?;
    let [x0, y0, x1, y1] = some_numbers(&values, "te.line", ["x0", "y0", "x1", "y1"])?;
    let c = color(given(&values[4])?, "te.line: c")?;
    let antialias = truth_or(&values[5], false)?;
    let (from, to) = (DVec2::new(x0, y0), DVec2::new(x1, y1));
    draw::line(&shared()?, from, to, c, antialias);
    Ok(())
}

/// `te.rect(x, y, w, h, c)` draws an outline; `te.rect(x, y, w, h)` is a value.
#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn rect(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Option<PyRect>> {
    let values = bind(args, kwargs, "te.rect", &["x", "y", "w", "h", "c"], 4, &[])?;
    let [x, y, w, h] = some_numbers(&values, "te.rect", ["x", "y", "w", "h"])?;
    let Some(c) = &values[4] else {
        return Ok(Some(PyRect(Rect::new(x, y, w, h))));
    };
    let c = color(c, "te.rect: c")?;
    draw::rect(&shared()?, x, y, w, h, c);
    Ok(None)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn poly(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.poly", &["points", "c", "fill"], 2, &[])?;
    let items = convert::items(given(&values[0])?)
        .map_err(|_| type_error("te.poly: points must be a list of points"))?;
    let mut points = Vec::with_capacity(items.len().min(100_000));
    for item in &items {
        points.push(convert::point(item, "te.poly: each point")?);
    }
    let c = color(given(&values[1])?, "te.poly: c")?;
    let fill = truth_or(&values[2], false)?;
    draw::poly(&shared()?, &points, c, fill).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn pixel_text(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["x", "y", "s", "c", "font", "scale"];
    let values = bind(args, kwargs, "te.pixel_text", names, 4, &[])?;
    let [x, y] = some_numbers(&values, "te.pixel_text", ["x", "y"])?;
    let text = string(given(&values[2])?, "te.pixel_text: s")?;
    let c = color(given(&values[3])?, "te.pixel_text: c")?;
    let font = optional_string(&values[4], "te.pixel_text: font")?;
    let scale = convert::integer_or(&values[5], "te.pixel_text: scale", 1)?;
    draw::pixel_text(&shared()?, x, y, &text, c, font.as_deref(), scale).map_err(raise)
}

/// `te.clip(x, y, w, h)` limits drawing to a rectangle; `te.clip()` lifts the limit.
#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn clip(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.clip", &["x", "y", "w", "h"], 0, &[])?;
    let area = match values.iter().filter(|v| v.is_some()).count() {
        0 => None,
        4 => {
            let [x, y, w, h] = some_numbers(&values, "te.clip", ["x", "y", "w", "h"])?;
            Some(Rect::new(x, y, w, h))
        }
        _ => return Err(type_error("te.clip() takes x, y, w and h, or nothing")),
    };
    draw::clip(&shared()?, area);
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn camera2d(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.camera2d", &["x", "y"], 2, &[])?;
    let [x, y] = some_numbers(&values, "te.camera2d", ["x", "y"])?;
    draw::camera2d(&shared()?, x, y);
    Ok(())
}

// ----- Text -----

#[pyfunction]
#[pyo3(name = "text", signature = (*args, **kwargs))]
fn text_(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &[
        "col",
        "row",
        "s",
        "fg",
        "bg",
        "bold",
        "italic",
        "underline",
        "blink",
    ];
    let values = bind(args, kwargs, "te.text", names, 3, &[])?;
    let col = number(given(&values[0])?, "te.text: col")?;
    let row = number(given(&values[1])?, "te.text: row")?;
    let s = string(given(&values[2])?, "te.text: s")?;
    let style = TextStyle {
        fg: color_or(&values[3], "te.text: fg", Rgba::WHITE)?,
        bg: optional_color(&values[4], "te.text: bg")?,
        bold: truth_or(&values[5], false)?,
        italic: truth_or(&values[6], false)?,
        underline: truth_or(&values[7], false)?,
        blink: truth_or(&values[8], false)?,
    };
    text::text(&shared()?, col, row, &s, style);
    Ok(())
}

#[pyfunction]
#[pyo3(name = "box", signature = (*args, **kwargs))]
fn box_(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["col", "row", "w", "h", "style", "fg", "bg", "title"];
    let values = bind(args, kwargs, "te.box", names, 4, &[])?;
    let col = number(given(&values[0])?, "te.box: col")?;
    let row = number(given(&values[1])?, "te.box: row")?;
    let w = number(given(&values[2])?, "te.box: w")?;
    let h = number(given(&values[3])?, "te.box: h")?;
    let border = match optional_string(&values[4], "te.box: style")? {
        Some(name) => Border::parse(&name).map_err(raise)?,
        None => Border::default(),
    };
    let fg = color_or(&values[5], "te.box: fg", Rgba::WHITE)?;
    let bg = optional_color(&values[6], "te.box: bg")?;
    let title = optional_string(&values[7], "te.box: title")?;
    text::boxed(&shared()?, col, row, w, h, border, fg, bg, title.as_deref());
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn fill_cells(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["col", "row", "w", "h", "ch", "fg", "bg"];
    let values = bind(args, kwargs, "te.fill_cells", names, 4, &[])?;
    let col = number(given(&values[0])?, "te.fill_cells: col")?;
    let row = number(given(&values[1])?, "te.fill_cells: row")?;
    let w = number(given(&values[2])?, "te.fill_cells: w")?;
    let h = number(given(&values[3])?, "te.fill_cells: h")?;
    let ch = optional_string(&values[4], "te.fill_cells: ch")?;
    let style = TextStyle {
        fg: color_or(&values[5], "te.fill_cells: fg", Rgba::WHITE)?,
        bg: optional_color(&values[6], "te.fill_cells: bg")?,
        ..TextStyle::default()
    };
    let ch = ch.as_deref().unwrap_or(" ");
    text::fill_cells(&shared()?, col, row, w, h, ch, style).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn text_width(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<usize> {
    let values = bind(args, kwargs, "te.text_width", &["s"], 1, &[])?;
    let s = string(given(&values[0])?, "te.text_width: s")?;
    Ok(text::text_width(&s))
}

// ----- te.screen and te.caps -----

#[pyfunction]
fn screen_get(py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
    let shared = shared()?;
    let value = match name {
        "width" => screen::width(&shared).into_pyobject(py)?.into_any(),
        "height" => screen::height(&shared).into_pyobject(py)?.into_any(),
        "cols" => screen::cols(&shared).into_pyobject(py)?.into_any(),
        "rows" => screen::rows(&shared).into_pyobject(py)?.into_any(),
        "pixel_aspect" => screen::pixel_aspect(&shared).into_pyobject(py)?.into_any(),
        "mode" => screen::mode(&shared).into_pyobject(py)?.into_any(),
        "colors" => screen::colors(&shared).into_pyobject(py)?.into_any(),
        "dither" => screen::dither(&shared).into_pyobject(py)?.into_any(),
        "palette" => match screen::palette(&shared) {
            None => py.None().into_bound(py),
            Some(colors) => {
                let colors: PyResult<Vec<_>> = colors
                    .into_iter()
                    .map(|c| Bound::new(py, PyColor(c)))
                    .collect();
                colors?.into_pyobject(py)?
            }
        },
        _ => return Err(type_error(format!("te.screen has no {name}"))),
    };
    Ok(value.unbind())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn set_mode(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.screen.set_mode", &["m"], 1, &[])?;
    let name = string(given(&values[0])?, "te.screen.set_mode: m")?;
    screen::set_mode(&shared()?, &name).map_err(raise)
}

#[pyfunction]
fn screen_set(name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let shared = shared()?;
    match name {
        "colors" => {
            let name = string(value, "te.screen.colors")?;
            screen::set_colors(&shared, &name).map_err(raise)
        }
        "dither" => {
            let name = string(value, "te.screen.dither")?;
            screen::set_dither(&shared, &name).map_err(raise)
        }
        "palette" => {
            let colors = if value.is_none() {
                None
            } else {
                let parts = convert::items(value)?;
                let mut colors = Vec::with_capacity(parts.len().min(256));
                for part in &parts {
                    colors.push(color(part, "te.screen.palette")?);
                }
                Some(colors)
            };
            screen::set_palette(&shared, colors.as_deref()).map_err(raise)
        }
        _ => Err(type_error(format!("te.screen.{name} cannot be set"))),
    }
}

#[pyfunction]
fn caps_get(py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
    let caps = screen::caps(&shared()?);
    let value = match name {
        "sixel" => caps.sixel,
        "kitty" => caps.kitty_graphics,
        "truecolor" => caps.truecolor,
        "key_release" => caps.key_release,
        "glyphs" => {
            let glyphs = caps.glyphs;
            let dict = PyDict::new(py);
            for (name, known) in [
                ("quadrants", glyphs.quadrants),
                ("sextants", glyphs.sextants),
                ("braille", glyphs.braille),
                ("octants", glyphs.octants),
            ] {
                dict.set_item(name, known)?;
            }
            return Ok(dict.into_any().unbind());
        }
        _ => return Err(type_error(format!("te.caps has no {name}"))),
    };
    Ok(value.into_pyobject(py)?.to_owned().into_any().unbind())
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    macro_rules! add {
        ($($f:ident),*) => {
            $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
        };
    }
    add!(
        cls, pset, pget, line, rect, rectfill, circ, circfill, ellipse, tri, trifill, poly,
        pixel_text, clip, camera2d, box_, fill_cells, text_width, screen_get, screen_set, set_mode,
        caps_get, text_
    );
    Ok(())
}
