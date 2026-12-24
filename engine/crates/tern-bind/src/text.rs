//! Text on the cell layer (`docs/API.md` §4).

use te_api::Rgba;
use te_api::text::{self, Border, TextStyle};
use tern_lang::{Args, HostValue, Native, Value, Vm, VmResult};

use crate::context::{ctx, functions};
use crate::convert::{color_or, number, optional_color, optional_string, raise, string, truth_or};

fn te_text(vm: &mut Vm, args: Args) -> VmResult<Value> {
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
    let values = args.bind("te.text", 0, names, 3, &[])?;
    let col = number(vm, values[0], "te.text: col")?;
    let row = number(vm, values[1], "te.text: row")?;
    let s = string(vm, values[2], "te.text: s")?;
    let style = TextStyle {
        fg: color_or(vm, values[3], "te.text: fg", Rgba::WHITE)?,
        bg: optional_color(vm, values[4], "te.text: bg")?,
        bold: truth_or(vm, values[5], false)?,
        italic: truth_or(vm, values[6], false)?,
        underline: truth_or(vm, values[7], false)?,
        blink: truth_or(vm, values[8], false)?,
    };
    text::text(&ctx(vm).shared, col, row, &s, style);
    Ok(Value::None)
}

fn te_box(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["col", "row", "w", "h", "style", "fg", "bg", "title"];
    let values = args.bind("te.box", 0, names, 4, &[])?;
    let col = number(vm, values[0], "te.box: col")?;
    let row = number(vm, values[1], "te.box: row")?;
    let w = number(vm, values[2], "te.box: w")?;
    let h = number(vm, values[3], "te.box: h")?;
    let border = match optional_string(vm, values[4], "te.box: style")? {
        Some(name) => Border::parse(&name).map_err(raise)?,
        None => Border::default(),
    };
    let fg = color_or(vm, values[5], "te.box: fg", Rgba::WHITE)?;
    let bg = optional_color(vm, values[6], "te.box: bg")?;
    let title = optional_string(vm, values[7], "te.box: title")?;
    let shared = ctx(vm).shared.clone();
    text::boxed(&shared, col, row, w, h, border, fg, bg, title.as_deref());
    Ok(Value::None)
}

fn fill_cells(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["col", "row", "w", "h", "ch", "fg", "bg"];
    let values = args.bind("te.fill_cells", 0, names, 4, &[])?;
    let col = number(vm, values[0], "te.fill_cells: col")?;
    let row = number(vm, values[1], "te.fill_cells: row")?;
    let w = number(vm, values[2], "te.fill_cells: w")?;
    let h = number(vm, values[3], "te.fill_cells: h")?;
    let ch = optional_string(vm, values[4], "te.fill_cells: ch")?;
    let style = TextStyle {
        fg: color_or(vm, values[5], "te.fill_cells: fg", Rgba::WHITE)?,
        bg: optional_color(vm, values[6], "te.fill_cells: bg")?,
        ..TextStyle::default()
    };
    let shared = ctx(vm).shared.clone();
    let ch = ch.as_deref().unwrap_or(" ");
    text::fill_cells(&shared, col, row, w, h, ch, style).map_err(raise)?;
    Ok(Value::None)
}

fn text_width(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.text_width", 0, &["s"], 1, &[])?;
    let s = string(vm, values[0], "te.text_width: s")?;
    let width = text::text_width(&s);
    Ok(Value::Int(i64::try_from(width).unwrap_or(i64::MAX)))
}

static FUNCTIONS: [Native; 4] = [
    Native {
        name: "text",
        func: te_text,
    },
    Native {
        name: "box",
        func: te_box,
    },
    Native {
        name: "fill_cells",
        func: fill_cells,
    },
    Native {
        name: "text_width",
        func: text_width,
    },
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    functions(vm, te, &FUNCTIONS);
}
