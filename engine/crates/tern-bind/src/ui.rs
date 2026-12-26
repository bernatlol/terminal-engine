//! `te.ui` (`docs/API.md` §10): the widgets, which are nodes, and `shortcut`, `theme` and
//! `auto_focus`.
//!
//! A constructor takes what the widget is mostly made of by position, and any property or callback of
//! the widget by name, with `children` for the widgets that hold others:
//! `ui.Panel(title="Options", children=[ui.Button("Save", on_click=save)])`.
//!
//! `te.ui` is an object rather than a module, so that assigning `ui.theme` reaches the engine; it is
//! also entered in `sys.modules`, so that `import te.ui` and `from te.ui import Button` work.

use std::any::Any;

use te_api::image::Image;
use te_api::node::NodeId;
use te_api::ui::{self, Callback, Property, UiValue, WidgetClass};
use te_api::{ApiError, Obj};
use tern_lang::{Args, ClassSpec, Construct, HostValue, Native, PropertySpec, Value, Vm, VmResult};

use crate::context::ctx;
use crate::convert::{
    absent, callback, integer, items, raise, string, text_value, truth_or, type_error,
};
use crate::host::{TernHost, held as object_of};
use crate::image::{new_image, optional_image};
use crate::math::{ColorObject, new_color};
use crate::memory::{self, Kind};
use crate::node::{UNNAMED, node_of, this};
use crate::node3d::{NODE, init};

macro_rules! method {
    ($name:literal, $function:expr) => {
        Native {
            name: $name,
            func: $function,
        }
    };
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

// ----- Values -----

/// The items of a tuple or a list, or nothing for another value.
fn sequence(vm: &mut Vm, value: Value) -> VmResult<Option<Vec<HostValue>>> {
    let held = vm.to_host(value);
    let class = vm.class_name(&held);
    if !matches!(held, HostValue::Object(_)) || (class != "list" && class != "tuple") {
        return Ok(None);
    }
    items(vm, value).map(Some)
}

fn text_item(vm: &mut Vm, item: &HostValue, what: &str) -> VmResult<String> {
    let item = vm.to_value(item);
    string(vm, item, what)
}

fn texts(vm: &mut Vm, value: Value, what: &str) -> VmResult<Vec<String>> {
    let parts =
        sequence(vm, value)?.ok_or_else(|| type_error(format!("{what} must be a list of str")))?;
    parts.iter().map(|part| text_item(vm, part, what)).collect()
}

/// The items of a menu or a list: labels, or `(label, hint)` for a menu.
fn entries(vm: &mut Vm, value: Value) -> VmResult<UiValue> {
    let what = "items: each one";
    let parts = sequence(vm, value)?.ok_or_else(|| type_error("items must be a list"))?;
    let mut labels = Vec::with_capacity(parts.len());
    let mut pairs = Vec::new();
    let mut hinted = false;
    for part in &parts {
        let part_value = vm.to_value(part);
        match sequence(vm, part_value)? {
            Some(pair) => {
                let [label, hint] = &pair[..] else {
                    return Err(type_error("items: a pair is (label, hint)"));
                };
                hinted = true;
                let label = text_item(vm, label, what)?;
                pairs.push((label.clone(), text_item(vm, hint, what)?));
                labels.push(label);
            }
            None => {
                let label = text_item(vm, part, what)?;
                pairs.push((label.clone(), String::new()));
                labels.push(label);
            }
        }
    }
    Ok(if hinted {
        UiValue::Pairs(pairs)
    } else {
        UiValue::Strs(labels)
    })
}

/// A value of the script as the property takes it.
fn ui_value(vm: &mut Vm, value: Value, property: Property) -> VmResult<UiValue> {
    use Property as P;
    let name = property.name();
    if absent(value) {
        return Ok(UiValue::None);
    }
    match property {
        P::Items => return entries(vm, value),
        P::Rows => {
            let rows = sequence(vm, value)?.ok_or_else(|| type_error("rows must be a list"))?;
            let mut out = Vec::with_capacity(rows.len());
            for row in &rows {
                let row = vm.to_value(row);
                out.push(texts(vm, row, "rows: each row")?);
            }
            return Ok(UiValue::Rows(out));
        }
        P::Columns => {
            if sequence(vm, value)?.is_some() {
                return texts(vm, value, name).map(UiValue::Strs);
            }
        }
        P::Padding | P::Margin => {
            if let Some(parts) = sequence(vm, value)? {
                let mut sides = Vec::with_capacity(parts.len());
                for part in &parts {
                    let part = vm.to_value(part);
                    sides.push(integer(vm, part, name)?);
                }
                return Ok(UiValue::Ints(sides));
            }
        }
        _ => {}
    }
    Ok(match value {
        Value::Bool(b) => UiValue::Bool(b),
        Value::Int(i) => UiValue::Int(i),
        Value::Float(f) => UiValue::Float(f),
        _ => {
            if let Some(color) = vm.payload::<ColorObject>(value) {
                UiValue::Color(color.0)
            } else if let HostValue::Str(text) = vm.to_host(value) {
                UiValue::Str(text)
            } else {
                // Such as a member of an `IntEnum`.
                UiValue::Int(integer(vm, value, name)?)
            }
        }
    })
}

fn str_list(vm: &mut Vm, texts: &[String]) -> HostValue {
    let texts: Vec<HostValue> = texts.iter().map(|t| HostValue::Str(t.clone())).collect();
    vm.new_list(&texts)
}

/// A value of a property as the script sees it. Lists and tuples are new each time.
fn script_value(vm: &mut Vm, value: UiValue) -> Value {
    let held = match value {
        UiValue::None => return Value::None,
        UiValue::Bool(b) => return Value::Bool(b),
        UiValue::Int(i) => return Value::Int(i),
        UiValue::Float(f) => return Value::Float(f),
        UiValue::Str(text) => return text_value(vm, &text),
        UiValue::Color(color) => return new_color(vm, color),
        UiValue::Ints(sides) => {
            let sides: Vec<HostValue> = sides.into_iter().map(HostValue::Int).collect();
            vm.new_tuple(&sides)
        }
        UiValue::Strs(texts) => str_list(vm, &texts),
        UiValue::Pairs(pairs) => {
            let pairs: Vec<HostValue> = pairs
                .into_iter()
                .map(|(label, hint)| vm.new_tuple(&[HostValue::Str(label), HostValue::Str(hint)]))
                .collect();
            vm.new_list(&pairs)
        }
        UiValue::Rows(rows) => {
            let rows: Vec<HostValue> = rows.iter().map(|row| str_list(vm, row)).collect();
            vm.new_list(&rows)
        }
    };
    vm.to_value(&held)
}

fn read(vm: &mut Vm, args: &Args, property: Property) -> VmResult<Value> {
    let id = this(vm, args)?;
    let value = ui::get(&ctx(vm).shared, id, property).map_err(raise)?;
    Ok(script_value(vm, value))
}

fn write(vm: &mut Vm, args: &Args, property: Property) -> VmResult<Value> {
    let id = this(vm, args)?;
    let value = ui_value(vm, args.positional[1], property)?;
    ui::set(&ctx(vm).shared, id, property, value).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! value {
    ($name:literal, $property:ident) => {
        property!(
            $name,
            |vm, args| read(vm, &args, Property::$property),
            |vm, args| write(vm, &args, Property::$property)
        )
    };
}

macro_rules! read_only {
    ($name:literal, $property:ident) => {
        property!($name, |vm, args| read(vm, &args, Property::$property))
    };
}

// ----- Callbacks -----

/// What a callback that the class of the script defines finds in the class of the widget, so that
/// `super().on_click()` does nothing.
fn nothing(_vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::None)
}

static NOTHING: Native = method!("callback", nothing);

fn get_callback(vm: &mut Vm, args: &Args, which: Callback) -> VmResult<Value> {
    let id = this(vm, args)?;
    let target = vm.to_host(args.positional[0]);
    // The property is only reached past a definition of the script through `super()`: what the
    // widget keeps is that very definition, and giving it back would call itself.
    if vm.overrides(&target, which.name()) {
        return Ok(Value::Native(&NOTHING));
    }
    let shared = ctx(vm).shared.clone();
    let function = ui::callback(&shared, &mut TernHost::new(vm), id, which).map_err(raise)?;
    Ok(function.map_or(Value::None, |f| vm.to_value(&object_of(&f))))
}

/// Gives the engine the function of a callback of a widget object.
fn give_callback(
    vm: &mut Vm,
    object: Value,
    id: NodeId,
    which: Callback,
    function: Value,
) -> VmResult<()> {
    let what = which.name();
    let function = callback(vm, function, what)?;
    let object = Obj::new(vm.to_host(object));
    let shared = ctx(vm).shared.clone();
    ui::set_callback(
        &shared,
        &mut TernHost::new(vm),
        (id, &object),
        which,
        function,
    )
    .map_err(raise)
}

fn set_callback(vm: &mut Vm, args: &Args, which: Callback) -> VmResult<Value> {
    let id = this(vm, args)?;
    give_callback(vm, args.positional[0], id, which, args.positional[1])?;
    Ok(Value::None)
}

macro_rules! called {
    ($name:literal, $callback:ident) => {
        property!(
            $name,
            |vm, args| get_callback(vm, &args, Callback::$callback),
            |vm, args| set_callback(vm, &args, Callback::$callback)
        )
    };
}

/// A callback that a class of the script defines as a method, or that was assigned over one, is what
/// the widget calls.
fn adopt_method(vm: &mut Vm, object: Value, id: NodeId, which: Callback) -> VmResult<()> {
    let target = vm.to_host(object);
    let function = vm
        .get_attr(&target, which.name())
        .map_err(|e| vm.reraise(&e))?;
    let function = vm.to_value(&function);
    give_callback(vm, object, id, which, function)
}

/// An assignment to a widget: as for any node, and a callback that a method of the class hides is
/// still the engine's to call.
fn setattr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let &[object, name, _] = &args.positional[..] else {
        return Err(type_error("__setattr__() takes a name and a value"));
    };
    let positional = args.positional.clone();
    crate::node::setattr(vm, args)?;
    let HostValue::Str(name) = vm.to_host(name) else {
        return Ok(Value::None);
    };
    let Some(which) = Callback::from_name(&name) else {
        return Ok(Value::None);
    };
    let target = vm.to_host(positional[0]);
    let id = node_of(vm, object, "self")?;
    let belongs = ui::class(&ctx(vm).shared, id).is_some_and(|class| which.belongs(class));
    if belongs && vm.overrides(&target, which.name()) {
        adopt_method(vm, object, id, which)?;
    }
    Ok(Value::None)
}

// ----- The widgets -----

fn focus(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("focus", 1, &[], 0, &[])?;
    let id = this(vm, &args)?;
    ui::focus(&ctx(vm).shared, id).map_err(raise)?;
    Ok(Value::None)
}

/// What every widget has; the class of each widget derives from it.
static WIDGET: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    methods: &[method!("__setattr__", setattr), method!("focus", focus)],
    properties: &[
        value!("enabled", Enabled),
        read_only!("focused", Focused),
        value!("grow", Grow),
        value!("width", Width),
        value!("height", Height),
        value!("min_width", MinWidth),
        value!("min_height", MinHeight),
        value!("max_width", MaxWidth),
        value!("max_height", MaxHeight),
        value!("padding", Padding),
        value!("margin", Margin),
        value!("gap", Gap),
        value!("align", Align),
        value!("justify", Justify),
        value!("align_self", AlignSelf),
        value!("color", Color),
        value!("background", Background),
        value!("border", Border),
        value!("shadow", Shadow),
    ],
    ..ClassSpec::new("Widget")
};

const COMMON: [&str; 18] = [
    "enabled",
    "grow",
    "width",
    "height",
    "min_width",
    "min_height",
    "max_width",
    "max_height",
    "padding",
    "margin",
    "gap",
    "align",
    "justify",
    "align_self",
    "color",
    "background",
    "border",
    "shadow",
];

fn payload(vm: &mut Vm, kind: WidgetClass) -> VmResult<Box<dyn Any>> {
    let handle = ui::create(&ctx(vm).shared, kind, kind.name(), Some(UNNAMED));
    Ok(Box::new(handle))
}

/// A slider made with its ends the wrong way round would not move, so it is refused. Ends that are
/// not numbers are left to the properties to refuse.
fn check_ends(args: &Args) -> VmResult<()> {
    let end = |at: usize, name: &str, otherwise: f64| {
        let keyword = args.keywords.iter().find(|(n, _)| &**n == name);
        let given = args.positional.get(at).copied();
        match given.or(keyword.map(|&(_, value)| value)) {
            Some(Value::Int(i)) => i as f64,
            Some(Value::Float(f)) => f,
            _ => otherwise,
        }
    };
    let (min, max) = (end(1, "min", 0.0), end(2, "max", 100.0));
    if max < min {
        return Err(raise(ApiError::value(format!(
            "ui.Slider: max must not be less than min, and min is {min} and max is {max}"
        ))));
    }
    Ok(())
}

/// The constructor of a widget: the properties, then the children, then the callbacks that the class
/// of the script defines.
fn widget_init(
    vm: &mut Vm,
    mut args: Args,
    positional: &[&str],
    own: &[&str],
    holds: bool,
) -> VmResult<Value> {
    let object = args.positional[0];
    let id = this(vm, &args)?;
    if ui::class(&ctx(vm).shared, id) == Some(WidgetClass::Slider) {
        check_ends(&args)?;
    }
    let mut children = Vec::new();
    if holds && let Some(at) = args.keywords.iter().position(|(n, _)| &**n == "children") {
        let (_, value) = args.keywords.remove(at);
        if !absent(value) {
            children = items(vm, value)?;
        }
    }
    init(vm, args, positional, &[&NODE, &COMMON, own])?;
    if !children.is_empty() {
        let target = vm.to_host(object);
        for child in &children {
            vm.invoke_method(&target, "add", std::slice::from_ref(child))
                .map_err(|e| vm.reraise(&e))?;
        }
    }
    let target = vm.to_host(object);
    let class = ui::class(&ctx(vm).shared, id);
    for which in Callback::ALL {
        if class.is_some_and(|class| which.belongs(class)) && vm.overrides(&target, which.name()) {
            adopt_method(vm, object, id, which)?;
        }
    }
    Ok(Value::None)
}

macro_rules! widget {
    (
        $static:ident, $init:ident, $kind:ident, $positional:expr, $holds:literal,
        [$($keyword:literal),*], [$($method:expr),*], [$($property:expr),*]
    ) => {
        fn $init(vm: &mut Vm, args: Args) -> VmResult<Value> {
            widget_init(vm, args, &$positional, &[$($keyword),*], $holds)
        }

        static $static: ClassSpec = ClassSpec {
            subclassable: true,
            dictionary: true,
            construct: Construct::Payload(|vm| payload(vm, WidgetClass::$kind)),
            methods: &[method!("__init__", $init), $($method),*],
            properties: &[$($property),*],
            ..ClassSpec::new(stringify!($kind))
        };
    };
}

widget!(
    PANEL,
    panel_init,
    Panel,
    ["title"],
    true,
    ["title"],
    [],
    [value!("title", Title)]
);
widget!(VBOX, vbox_init, VBox, [], true, [], [], []);
widget!(HBOX, hbox_init, HBox, [], true, [], [], []);
widget!(
    GRID,
    grid_init,
    Grid,
    ["columns"],
    true,
    ["columns"],
    [],
    [value!("columns", Columns)]
);
widget!(
    LABEL,
    label_init,
    Label,
    ["text"],
    false,
    ["text", "wrap", "text_align"],
    [],
    [
        value!("text", Text),
        value!("wrap", Wrap),
        value!("text_align", TextAlign)
    ]
);
widget!(
    BUTTON,
    button_init,
    Button,
    ["text"],
    false,
    ["text", "shortcut", "on_click"],
    [],
    [
        value!("text", Text),
        value!("shortcut", Shortcut),
        called!("on_click", Click)
    ]
);
widget!(
    TEXT_INPUT,
    text_input_init,
    TextInput,
    ["value"],
    false,
    [
        "value",
        "text",
        "placeholder",
        "password",
        "on_change",
        "on_submit"
    ],
    [],
    [
        value!("value", Value),
        value!("text", Text),
        value!("placeholder", Placeholder),
        value!("password", Password),
        called!("on_change", Change),
        called!("on_submit", Submit)
    ]
);
widget!(
    TEXT_AREA,
    text_area_init,
    TextArea,
    ["value"],
    false,
    [
        "value",
        "text",
        "placeholder",
        "wrap",
        "tab_indents",
        "on_change"
    ],
    [],
    [
        value!("value", Value),
        value!("text", Text),
        value!("placeholder", Placeholder),
        value!("wrap", Wrap),
        value!("tab_indents", TabIndents),
        called!("on_change", Change)
    ]
);
widget!(
    CHECKBOX,
    checkbox_init,
    Checkbox,
    ["text"],
    false,
    ["text", "checked", "value", "shortcut", "on_change"],
    [],
    [
        value!("text", Text),
        value!("checked", Checked),
        value!("value", Value),
        value!("shortcut", Shortcut),
        called!("on_change", Change)
    ]
);
widget!(
    SLIDER,
    slider_init,
    Slider,
    ["min", "max"],
    false,
    ["min", "max", "value", "step", "on_change"],
    [],
    [
        value!("min", Min),
        value!("max", Max),
        value!("value", Value),
        value!("step", Step),
        called!("on_change", Change)
    ]
);
widget!(
    PROGRESS_BAR,
    progress_bar_init,
    ProgressBar,
    ["value"],
    false,
    ["value"],
    [],
    [value!("value", Value)]
);
widget!(
    LIST,
    list_init,
    List,
    ["items"],
    false,
    ["items", "selected", "value", "on_select", "on_activate"],
    [],
    [
        value!("items", Items),
        value!("selected", Selected),
        value!("value", Value),
        called!("on_select", Select),
        called!("on_activate", Activate)
    ]
);
widget!(
    TABLE,
    table_init,
    Table,
    ["columns", "rows"],
    false,
    [
        "columns",
        "rows",
        "selected",
        "value",
        "on_select",
        "on_activate"
    ],
    [],
    [
        value!("columns", Columns),
        value!("rows", Rows),
        value!("selected", Selected),
        value!("value", Value),
        called!("on_select", Select),
        called!("on_activate", Activate)
    ]
);
widget!(
    TABS,
    tabs_init,
    Tabs,
    [],
    true,
    ["selected", "value", "on_change"],
    [method!("add_tab", add_tab)],
    [
        value!("selected", Selected),
        value!("value", Value),
        called!("on_change", Change)
    ]
);
widget!(
    SCROLL_VIEW,
    scroll_view_init,
    ScrollView,
    [],
    true,
    [],
    [],
    []
);
widget!(
    IMAGE_VIEW,
    image_view_init,
    ImageView,
    ["image"],
    false,
    ["image"],
    [],
    [property!("image", image, set_image)]
);
widget!(
    DIALOG,
    dialog_init,
    Dialog,
    ["title"],
    true,
    ["title", "on_close"],
    [],
    [value!("title", Title), called!("on_close", Close)]
);
widget!(
    MENU,
    menu_init,
    Menu,
    ["items"],
    false,
    ["items", "selected", "value", "on_activate", "on_close"],
    [],
    [
        value!("items", Items),
        value!("selected", Selected),
        value!("value", Value),
        called!("on_activate", Activate),
        called!("on_close", Close)
    ]
);
widget!(
    WEB_VIEW,
    web_view_init,
    WebView,
    ["url"],
    false,
    ["url", "on_change"],
    [],
    [
        value!("url", Url),
        read_only!("loading", Loading),
        called!("on_change", Change)
    ]
);

fn add_tab(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let tabs = this(vm, &args)?;
    let values = args.bind("Tabs.add_tab", 1, &["title", "widget"], 2, &[])?;
    let title = string(vm, values[0], "Tabs.add_tab: title")?;
    let page = node_of(vm, values[1], "Tabs.add_tab: widget")?;
    // As `add` does for a page whose `__init__` gave it no name.
    if te_api::node::name(&ctx(vm).shared, page) == UNNAMED {
        let page = vm.to_host(values[1]);
        let class = vm.class_name(&page);
        let id = node_of(vm, values[1], "Tabs.add_tab: widget")?;
        te_api::node::set_name(&ctx(vm).shared, id, &class);
    }
    let tabs_object = Obj::new(vm.to_host(args.positional[0]));
    let page_object = Obj::new(vm.to_host(values[1]));
    let shared = ctx(vm).shared.clone();
    let added = ui::add_tab(
        &shared,
        &mut TernHost::new(vm),
        (tabs, &tabs_object),
        &title,
        (page, &page_object),
    );
    added.map_err(|e| crate::convert::engine_error(vm, e))?;
    Ok(values[1])
}

fn image(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match ui::image(&ctx(vm).shared, id).map_err(raise)? {
        Some(image) => new_image(vm, image),
        None => Value::None,
    })
}

fn set_image(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let picture = optional_image(vm, args.positional[1], "ImageView.image")?;
    let old = ui::image(&ctx(vm).shared, id)
        .map_err(raise)?
        .map(|image| Image::id(&image));
    let new = picture.is_some().then_some(args.positional[1]);
    ui::set_image(&ctx(vm).shared, id, picture).map_err(raise)?;
    memory::replace(vm, args.positional[0], Kind::Image, old, new)?;
    Ok(Value::None)
}

// ----- te.ui -----

fn theme(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let name = ui::theme(&ctx(vm).shared);
    Ok(text_value(vm, name))
}

fn set_theme(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let name = string(vm, args.positional[1], "te.ui.theme")?;
    ui::set_theme(&ctx(vm).shared, &name).map_err(raise)?;
    Ok(Value::None)
}

fn auto_focus(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::Bool(ui::auto_focus(&ctx(vm).shared)))
}

fn set_auto_focus(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let on = truth_or(vm, args.positional[1], true)?;
    ui::set_auto_focus(&ctx(vm).shared, on);
    Ok(Value::None)
}

fn shortcut(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.ui.shortcut", 1, &["keys", "fn"], 2, &[])?;
    let keys = string(vm, values[0], "te.ui.shortcut: keys")?;
    let function = crate::convert::function(vm, values[1], "te.ui.shortcut: fn")?;
    ui::shortcut(&ctx(vm).shared, &keys, function).map_err(raise)?;
    Ok(Value::None)
}

fn remove_shortcut(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.ui.remove_shortcut", 1, &["keys"], 1, &[])?;
    let keys = string(vm, values[0], "te.ui.remove_shortcut: keys")?;
    ui::remove_shortcut(&ctx(vm).shared, &keys).map_err(raise)?;
    Ok(Value::None)
}

static INTERFACE: ClassSpec = ClassSpec {
    methods: &[
        method!("shortcut", shortcut),
        method!("remove_shortcut", remove_shortcut),
    ],
    properties: &[
        property!("theme", theme, set_theme),
        property!("auto_focus", auto_focus, set_auto_focus),
    ],
    ..ClassSpec::new("ui")
};

/// Enters an object in `sys.modules` under a name.
const AS_MODULE: &str = "\
import sys

def enter(name, value):
    sys.modules[name] = value
";

fn enter_as_module(vm: &mut Vm, name: &str, value: &HostValue) {
    let parsed = tern_lang::parse(AS_MODULE, "<te.ui>").expect("it parses");
    let program = tern_lang::compile(&parsed).expect("it compiles");
    let module = vm.load_module(&program, "te._ui", "<te.ui>", AS_MODULE);
    vm.execute(module).expect("it runs");
    let enter = vm.global(module, "enter").expect("enter");
    vm.invoke(
        &enter,
        &[HostValue::Str(name.to_string()), value.clone()],
        &[],
    )
    .expect("sys.modules takes it");
}

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    // The names of widget classes are also those of other things (`te.Label`): they are not entered
    // in the list of classes of the binding.
    let node = ctx(vm).class("Node");
    let widget = vm.register_class(&WIDGET, "te.ui", Some(&node));
    let interface = vm.register_class(&INTERFACE, "te", None);
    for spec in [
        &PANEL,
        &VBOX,
        &HBOX,
        &GRID,
        &LABEL,
        &BUTTON,
        &TEXT_INPUT,
        &TEXT_AREA,
        &CHECKBOX,
        &SLIDER,
        &PROGRESS_BAR,
        &LIST,
        &TABLE,
        &TABS,
        &SCROLL_VIEW,
        &IMAGE_VIEW,
        &DIALOG,
        &MENU,
        &WEB_VIEW,
    ] {
        let class = vm.register_class(spec, "te.ui", Some(&widget));
        vm.define_attribute(&interface, spec.name, &class);
    }
    let object = vm.new_object(&interface, Box::new(()));
    vm.define_attribute(te, "ui", &object);
    enter_as_module(vm, "te.ui", &object);
}
