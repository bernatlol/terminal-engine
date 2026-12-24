//! Forms: the controls of a page, what the user puts in them and what is sent.
//!
//! What the page says stays in [`Forms`], read once from the document. What the user changes is a
//! [`State`] kept with each entry of the history, so that going back finds it again.

use std::borrow::Cow;
use std::collections::HashMap;

use encoding_rs::{Encoding, UTF_8};
use te_ui::text::{cluster_width, text_width, truncate, wrap};
use unicode_segmentation::UnicodeSegmentation;
use url::Url;

use crate::address;
use crate::dom::{Dom, NodeId, ROOT};

/// Longest value a field starts with, in characters.
const MAX_VALUE: usize = 64 * 1024;
/// Most options of one list and controls of one page.
const MAX_CHOICES: usize = 2000;
const MAX_CONTROLS: usize = 5000;
/// Widest field, list and button, in columns.
const MAX_WIDTH: usize = 40;

/// What a control is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlKind {
    Text,
    Password,
    Hidden,
    Area,
    Checkbox,
    Radio,
    Select,
    Submit,
    Image,
    Reset,
    Button,
    File,
}

impl ControlKind {
    /// Whether the user writes in it.
    pub(crate) fn writes(self) -> bool {
        matches!(
            self,
            ControlKind::Text | ControlKind::Password | ControlKind::Area
        )
    }
}

/// One option of a list.
#[derive(Debug, Clone)]
pub(crate) struct Choice {
    pub(crate) label: String,
    value: String,
    selected: bool,
    pub(crate) disabled: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Control {
    form: Option<u32>,
    pub(crate) kind: ControlKind,
    name: String,
    value: String,
    checked: bool,
    pub(crate) choices: Vec<Choice>,
    pub(crate) multiple: bool,
    pub(crate) disabled: bool,
    pub(crate) readonly: bool,
    pub(crate) maxlength: Option<usize>,
    placeholder: String,
    /// The words on a button.
    label: String,
    /// Columns of what is inside the brackets.
    width: usize,
    /// Rows of a text area.
    pub(crate) rows: u16,
    formaction: Option<String>,
    formmethod: Option<String>,
    formenctype: Option<String>,
}

#[derive(Debug, Clone)]
struct Form {
    action: String,
    method: String,
    enctype: String,
    charset: Option<&'static Encoding>,
}

/// What the user put in a control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    Text(String),
    Checked(bool),
    Chosen(Vec<usize>),
}

/// The controls changed by the user.
pub(crate) type State = HashMap<u32, Value>;

/// The page a form is sent from.
pub(crate) struct Sender<'a> {
    pub(crate) url: &'a Url,
    pub(crate) base: &'a Url,
    pub(crate) encoding: &'static Encoding,
    /// The most bytes that may be sent.
    pub(crate) limit: usize,
}

/// What sending a form asks for.
#[derive(Debug)]
pub(crate) struct Submission {
    pub(crate) url: Url,
    /// The content type and body of a `POST`; `None` for `GET`.
    pub(crate) post: Option<(String, Vec<u8>)>,
    /// A password travels in it.
    pub(crate) password: bool,
    /// The passwords, as typed and as encoded for this form.
    pub(crate) passwords: Vec<Vec<u8>>,
}

/// The forms and controls of a document.
#[derive(Debug, Default)]
pub(crate) struct Forms {
    controls: Vec<Control>,
    forms: Vec<Form>,
    by_node: HashMap<NodeId, u32>,
    /// The control each `label` speaks of.
    labels: HashMap<NodeId, u32>,
}

/// White space collapsed, as labels are shown.
fn words(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

/// A label of a button: icon fonts leave characters no terminal has.
fn readable(text: &str) -> bool {
    text.chars()
        .any(|c| !c.is_whitespace() && !matches!(c, '\u{e000}'..='\u{f8ff}'))
}

fn number(dom: &Dom, node: NodeId, name: &str) -> Option<usize> {
    dom.attr(node, name)?.trim().parse().ok()
}

fn choices(dom: &Dom, select: NodeId) -> Vec<Choice> {
    dom.descendants(select)
        .filter(|&n| dom.tag(n) == "option")
        .take(MAX_CHOICES)
        .map(|n| {
            let text = words(&dom.text(n, 1000));
            let label = dom
                .attr(n, "label")
                .filter(|l| !l.is_empty())
                .map_or_else(|| text.clone(), words);
            let group_disabled = dom
                .node(n)
                .parent
                .is_some_and(|p| dom.tag(p) == "optgroup" && dom.attr(p, "disabled").is_some());
            Choice {
                label,
                value: dom.attr(n, "value").map_or(text, str::to_string),
                selected: dom.attr(n, "selected").is_some(),
                disabled: group_disabled || dom.attr(n, "disabled").is_some(),
            }
        })
        .collect()
}

fn control(dom: &Dom, node: NodeId) -> Option<Control> {
    let attr = |name: &str| dom.attr(node, name);
    let tag = dom.tag(node);
    let written = attr("type").unwrap_or("").trim().to_ascii_lowercase();
    let kind = match tag {
        "textarea" => ControlKind::Area,
        "select" => ControlKind::Select,
        "button" => match written.as_str() {
            "reset" => ControlKind::Reset,
            "button" => ControlKind::Button,
            _ => ControlKind::Submit,
        },
        "input" => match written.as_str() {
            "password" => ControlKind::Password,
            "hidden" => ControlKind::Hidden,
            "checkbox" => ControlKind::Checkbox,
            "radio" => ControlKind::Radio,
            "submit" => ControlKind::Submit,
            "image" => ControlKind::Image,
            "reset" => ControlKind::Reset,
            "button" => ControlKind::Button,
            "file" => ControlKind::File,
            // Text, search, email, number, date and the rest are written.
            _ => ControlKind::Text,
        },
        _ => return None,
    };
    let mut value = match kind {
        ControlKind::Area => dom.text(node, MAX_VALUE),
        ControlKind::Checkbox | ControlKind::Radio => attr("value").unwrap_or("on").to_string(),
        _ => attr("value").unwrap_or("").to_string(),
    };
    if let Some((at, _)) = value.char_indices().nth(MAX_VALUE) {
        value.truncate(at);
    }
    let choices = if kind == ControlKind::Select {
        choices(dom, node)
    } else {
        Vec::new()
    };
    let label = match kind {
        ControlKind::Submit | ControlKind::Reset | ControlKind::Button if tag == "button" => {
            let text = words(&dom.text(node, 200));
            let other = || {
                attr("aria-label")
                    .or_else(|| attr("title"))
                    .or_else(|| {
                        dom.descendants(node)
                            .find(|&n| dom.tag(n) == "img")
                            .and_then(|n| dom.attr(n, "alt"))
                    })
                    .map(words)
            };
            Some(text)
                .filter(|t| readable(t))
                .or_else(other)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "button".into())
        }
        ControlKind::Submit | ControlKind::Reset | ControlKind::Button => {
            attr("value").filter(|v| readable(v)).map_or_else(
                || match kind {
                    ControlKind::Reset => "Reset".into(),
                    ControlKind::Button => "button".into(),
                    _ => "Submit".into(),
                },
                words,
            )
        }
        ControlKind::Image => attr("alt")
            .filter(|v| readable(v))
            .map_or_else(|| "Submit".into(), words),
        _ => String::new(),
    };
    let width = match kind {
        ControlKind::Text | ControlKind::Password => {
            number(dom, node, "size").unwrap_or(20).clamp(1, MAX_WIDTH)
        }
        ControlKind::Area => number(dom, node, "cols").unwrap_or(40).clamp(10, 60),
        ControlKind::Select => choices
            .iter()
            .map(|c| text_width(&c.label))
            .max()
            .unwrap_or(1)
            .clamp(1, MAX_WIDTH),
        _ => text_width(&label).clamp(1, MAX_WIDTH),
    };
    let fieldset_disabled = || {
        let mut at = dom.node(node).parent;
        while let Some(up) = at {
            if dom.tag(up) == "fieldset" && dom.attr(up, "disabled").is_some() {
                return true;
            }
            at = dom.node(up).parent;
        }
        false
    };
    Some(Control {
        form: None,
        kind,
        name: attr("name").unwrap_or("").to_string(),
        checked: attr("checked").is_some(),
        multiple: kind == ControlKind::Select && attr("multiple").is_some(),
        disabled: attr("disabled").is_some() || fieldset_disabled(),
        readonly: attr("readonly").is_some(),
        maxlength: number(dom, node, "maxlength"),
        placeholder: words(attr("placeholder").unwrap_or("")),
        rows: number(dom, node, "rows").unwrap_or(3).clamp(1, 8) as u16,
        formaction: attr("formaction").map(str::to_string),
        formmethod: attr("formmethod").map(str::to_string),
        formenctype: attr("formenctype").map(str::to_string),
        value,
        choices,
        label,
        width,
    })
}

impl Forms {
    pub(crate) fn read(dom: &Dom) -> Forms {
        let mut forms = Forms::default();
        let mut form_nodes = HashMap::new();
        let mut ids = HashMap::new();
        for node in dom.descendants(ROOT) {
            if let Some(id) = dom.attr(node, "id") {
                ids.entry(id.to_string()).or_insert(node);
            }
            if dom.tag(node) == "form" {
                form_nodes.insert(node, forms.forms.len() as u32);
                forms.forms.push(Form {
                    action: dom.attr(node, "action").unwrap_or("").to_string(),
                    method: dom.attr(node, "method").unwrap_or("").to_string(),
                    enctype: dom.attr(node, "enctype").unwrap_or("").to_string(),
                    charset: dom.attr(node, "accept-charset").and_then(|list| {
                        list.split_ascii_whitespace()
                            .find_map(|l| Encoding::for_label(l.as_bytes()))
                    }),
                });
            }
        }
        for node in dom.descendants(ROOT) {
            if forms.controls.len() >= MAX_CONTROLS {
                break;
            }
            let Some(mut found) = control(dom, node) else {
                continue;
            };
            // The `form` attribute, then the form around it, then what the parser noted.
            found.form = match dom.attr(node, "form") {
                Some(id) => ids.get(id).and_then(|n| form_nodes.get(n)).copied(),
                None => dom
                    .closest(node, "form")
                    .or_else(|| dom.form_owner(node))
                    .and_then(|n| form_nodes.get(&n))
                    .copied(),
            };
            forms.by_node.insert(node, forms.controls.len() as u32);
            forms.controls.push(found);
        }
        for node in dom.descendants(ROOT) {
            if dom.tag(node) != "label" {
                continue;
            }
            let found = match dom.attr(node, "for") {
                Some(id) => ids.get(id).and_then(|n| forms.by_node.get(n)),
                None => dom.descendants(node).find_map(|n| forms.by_node.get(&n)),
            };
            if let Some(&control) = found {
                forms.labels.insert(node, control);
            }
        }
        forms
    }

    pub(crate) fn control(&self, index: u32) -> Option<&Control> {
        self.controls.get(index as usize)
    }

    /// The control of an element.
    pub(crate) fn of(&self, node: NodeId) -> Option<u32> {
        self.by_node.get(&node).copied()
    }

    /// The control a `label` element speaks of.
    pub(crate) fn label(&self, node: NodeId) -> Option<u32> {
        self.labels.get(&node).copied()
    }

    /// The text of a field.
    pub(crate) fn text<'a>(&'a self, index: u32, state: &'a State) -> &'a str {
        match state.get(&index) {
            Some(Value::Text(text)) => text,
            _ => self.control(index).map_or("", |c| &c.value),
        }
    }

    pub(crate) fn checked(&self, index: u32, state: &State) -> bool {
        match state.get(&index) {
            Some(&Value::Checked(on)) => on,
            _ => self.control(index).is_some_and(|c| c.checked),
        }
    }

    /// The options chosen in a list.
    pub(crate) fn chosen(&self, index: u32, state: &State) -> Vec<usize> {
        if let Some(Value::Chosen(chosen)) = state.get(&index) {
            return chosen.clone();
        }
        let Some(control) = self.control(index) else {
            return Vec::new();
        };
        let selected = |c: &&(usize, &Choice)| c.1.selected;
        let all: Vec<(usize, &Choice)> = control.choices.iter().enumerate().collect();
        let mut marked = all.iter().filter(selected).map(|c| c.0);
        if control.multiple {
            return marked.collect();
        }
        // A list of one choice shows the last one marked, or the first that can be chosen.
        marked
            .next_back()
            .or_else(|| control.choices.iter().position(|c| !c.disabled))
            .into_iter()
            .collect()
    }

    /// Ticks or clears a box. Ticking a radio button clears the others of its group.
    pub(crate) fn check(&self, index: u32, on: bool, state: &mut State) {
        let Some(control) = self.control(index) else {
            return;
        };
        if control.kind == ControlKind::Radio && on && !control.name.is_empty() {
            for (i, other) in self.controls.iter().enumerate() {
                if other.kind == ControlKind::Radio
                    && other.form == control.form
                    && other.name == control.name
                {
                    state.insert(i as u32, Value::Checked(false));
                }
            }
        }
        state.insert(index, Value::Checked(on));
    }

    /// Puts the controls of the form of `button` back as the page had them.
    pub(crate) fn reset(&self, button: u32, state: &mut State) {
        let Some(form) = self.control(button).and_then(|c| c.form) else {
            return;
        };
        state.retain(|&i, _| self.control(i).is_none_or(|c| c.form != Some(form)));
    }

    /// The button that Enter in a field presses: `Some(None)` sends the form without one, `None` does
    /// nothing.
    pub(crate) fn implicit_submitter(&self, field: u32) -> Option<Option<u32>> {
        let form = self.control(field)?.form?;
        let of_form = || {
            self.controls
                .iter()
                .enumerate()
                .filter(move |(_, c)| c.form == Some(form))
        };
        let button =
            of_form().find(|(_, c)| matches!(c.kind, ControlKind::Submit | ControlKind::Image));
        if let Some((i, button)) = button {
            return (!button.disabled).then_some(Some(i as u32));
        }
        let fields = of_form().filter(|(_, c)| c.kind.writes()).count();
        (fields == 1).then_some(None)
    }

    /// Whether the control sends a form when pressed.
    pub(crate) fn submits(&self, index: u32) -> bool {
        self.control(index).is_some_and(|c| {
            matches!(c.kind, ControlKind::Submit | ControlKind::Image) && c.form.is_some()
        })
    }

    /// What the form of `field` sends when `submitter` is pressed, in the encoding of the page.
    pub(crate) fn submit(
        &self,
        field: u32,
        submitter: Option<u32>,
        state: &State,
        from: &Sender,
    ) -> Result<Submission, &'static str> {
        let index = self
            .control(field)
            .and_then(|c| c.form)
            .ok_or("this is not part of a form")?;
        let form = &self.forms[index as usize];
        let button = submitter.and_then(|b| self.control(b));
        let choose = |of_button: Option<&Option<String>>, of_form: &str| -> String {
            of_button
                .and_then(Option::as_deref)
                .unwrap_or(of_form)
                .trim()
                .to_string()
        };
        let action = choose(button.map(|b| &b.formaction), &form.action);
        let method = choose(button.map(|b| &b.formmethod), &form.method).to_ascii_lowercase();
        let enctype = choose(button.map(|b| &b.formenctype), &form.enctype).to_ascii_lowercase();
        if method == "dialog" {
            return Err("this form does not send anything");
        }
        let mut url = if action.is_empty() {
            from.url.clone()
        } else {
            address::resolve(from.base, &action).ok_or("the form has a broken address")?
        };
        let encoding = form.charset.unwrap_or(from.encoding).output_encoding();

        let mut entries: Vec<(String, String)> = Vec::new();
        let mut files = Vec::new();
        let mut password = false;
        let mut secrets = Vec::new();
        for (i, control) in self.controls.iter().enumerate() {
            let i = i as u32;
            if control.form != Some(index) || control.disabled {
                continue;
            }
            let is_submitter = submitter == Some(i);
            let name = control.name.as_str();
            if control.kind == ControlKind::Image {
                if is_submitter {
                    let prefix = if name.is_empty() {
                        String::new()
                    } else {
                        format!("{name}.")
                    };
                    entries.push((format!("{prefix}x"), "0".into()));
                    entries.push((format!("{prefix}y"), "0".into()));
                }
                continue;
            }
            if name.is_empty() {
                continue;
            }
            let value = match control.kind {
                ControlKind::Checkbox | ControlKind::Radio => {
                    if !self.checked(i, state) {
                        continue;
                    }
                    control.value.clone()
                }
                ControlKind::Submit => {
                    if !is_submitter {
                        continue;
                    }
                    control.value.clone()
                }
                ControlKind::Reset | ControlKind::Button | ControlKind::Image => continue,
                ControlKind::Select => {
                    for choice in self.chosen(i, state) {
                        if let Some(c) = control.choices.get(choice).filter(|c| !c.disabled) {
                            entries.push((name.to_string(), c.value.clone()));
                        }
                    }
                    continue;
                }
                ControlKind::File => {
                    files.push(name.to_string());
                    continue;
                }
                ControlKind::Hidden if name.eq_ignore_ascii_case("_charset_") => {
                    encoding.name().to_string()
                }
                ControlKind::Area => self
                    .text(i, state)
                    .replace("\r\n", "\n")
                    .replace('\n', "\r\n"),
                ControlKind::Password => {
                    let typed = self.text(i, state);
                    if !typed.is_empty() {
                        password = true;
                        secrets.push(typed.to_string());
                    }
                    typed.to_string()
                }
                ControlKind::Text | ControlKind::Hidden => self.text(i, state).to_string(),
            };
            entries.push((name.to_string(), value));
        }

        let size: usize = entries.iter().map(|(n, v)| n.len() + v.len()).sum();
        if size > from.limit {
            return Err("there is too much to send");
        }
        let encode = in_encoding(move |text| encoding.encode(text).0);
        let urlencoded = || {
            let mut out = url::form_urlencoded::Serializer::new(String::new());
            out.encoding_override(Some(&encode));
            for (name, value) in &entries {
                out.append_pair(name, value);
            }
            for name in &files {
                out.append_pair(name, "");
            }
            out.finish()
        };
        let post = if method != "post" {
            // A form sent to a local file or an internal page only goes there.
            if !matches!(url.scheme(), "about" | "data" | "javascript" | "mailto") {
                url.set_query(Some(&urlencoded()));
            }
            None
        } else if enctype.starts_with("multipart/") {
            Some(multipart(&entries, &files, &encode))
        } else {
            Some((
                "application/x-www-form-urlencoded".to_string(),
                urlencoded().into_bytes(),
            ))
        };
        let passwords = secrets
            .iter()
            .flat_map(|s| [s.as_bytes().to_vec(), encode(s).into_owned()])
            .collect();
        Ok(Submission {
            url,
            post,
            password,
            passwords,
        })
    }

    /// Columns the control takes on a line.
    #[cfg(test)]
    fn columns(&self, index: u32) -> usize {
        self.control(index).map_or(0, |c| match c.kind {
            ControlKind::Checkbox | ControlKind::Radio => 3,
            ControlKind::Select
            | ControlKind::Submit
            | ControlKind::Reset
            | ControlKind::Button
            | ControlKind::Image => c.width + 4,
            ControlKind::File => text_width(FILE),
            ControlKind::Text | ControlKind::Password | ControlKind::Area => c.width + 2,
            ControlKind::Hidden => 0,
        })
    }

    /// One row of a control as it shows, as wide as its kind asks. `cursor` is where the user is
    /// writing, in bytes of the text; with it the second value is the column of the cursor.
    /// Whether an empty field shows the words that stand for its value.
    pub(crate) fn shows_placeholder(&self, index: u32, state: &State) -> bool {
        self.control(index).is_some_and(|c| {
            matches!(
                c.kind,
                ControlKind::Text | ControlKind::Password | ControlKind::Area
            ) && !c.placeholder.is_empty()
                && self.text(index, state).is_empty()
        })
    }

    pub(crate) fn render(
        &self,
        index: u32,
        line: u16,
        state: &State,
        cursor: Option<usize>,
    ) -> (String, Option<usize>) {
        let Some(control) = self.control(index) else {
            return (String::new(), None);
        };
        let text = match control.kind {
            ControlKind::Checkbox => {
                if self.checked(index, state) {
                    "[x]".into()
                } else {
                    "[ ]".into()
                }
            }
            ControlKind::Radio => {
                if self.checked(index, state) {
                    "(•)".into()
                } else {
                    "( )".into()
                }
            }
            ControlKind::Select => {
                let labels: Vec<&str> = self
                    .chosen(index, state)
                    .iter()
                    .filter_map(|&i| control.choices.get(i))
                    .map(|c| c.label.as_str())
                    .collect();
                format!("[{} ▾]", fit(&labels.join(", "), control.width))
            }
            ControlKind::Submit | ControlKind::Reset | ControlKind::Button | ControlKind::Image => {
                format!("[ {} ]", fit(&control.label, control.width))
            }
            ControlKind::File => FILE.into(),
            ControlKind::Hidden => String::new(),
            ControlKind::Text | ControlKind::Password => {
                let value = self.text(index, state);
                let hidden = control.kind == ControlKind::Password;
                let shown: String = if value.is_empty() && cursor.is_none() {
                    control.placeholder.clone()
                } else if hidden {
                    "•".repeat(value.graphemes(true).count())
                } else {
                    value.to_string()
                };
                let column = cursor.map(|at| {
                    let before = value.get(..at).unwrap_or(value);
                    if hidden {
                        before.graphemes(true).count()
                    } else {
                        text_width(before)
                    }
                });
                // Scrolled so that the cursor shows.
                let skip = column.map_or(0, |c| (c + 1).saturating_sub(control.width));
                let (window, skipped) = window(&shown, skip, control.width);
                let room = control.width - text_width(&window);
                let column = column.map(|c| 1 + c.saturating_sub(skipped));
                return (format!("[{window}{}]", "_".repeat(room)), column);
            }
            ControlKind::Area => {
                let value = self.text(index, state);
                let value = if value.is_empty() && cursor.is_none() {
                    control.placeholder.as_str()
                } else {
                    value
                };
                let lines = wrap(value, control.width);
                let at = cursor.map(|at| {
                    let row = lines.iter().rposition(|l| l.start <= at).unwrap_or(0);
                    let before = value.get(lines[row].start..at).unwrap_or("");
                    (row, text_width(before))
                });
                let top = at.map_or(0, |(row, _)| {
                    (row + 1).saturating_sub(usize::from(control.rows))
                });
                let row = top + usize::from(line);
                let part = lines.get(row).map_or("", |r| &value[r.clone()]);
                let (window, _) = window(part, 0, control.width);
                let room = control.width - text_width(&window);
                let column = at
                    .filter(|&(r, _)| r == row)
                    .map(|(_, c)| 1 + c.min(control.width - 1));
                return (format!("[{window}{}]", " ".repeat(room)), column);
            }
        };
        (text, None)
    }
}

const FILE: &str = "[file: not supported]";

/// Tells the compiler that the closure works for text of any lifetime.
fn in_encoding<F: Fn(&str) -> Cow<'_, [u8]>>(encode: F) -> F {
    encode
}

/// `text` cut or filled to exactly `width` columns.
fn fit(text: &str, width: usize) -> String {
    let mut out = truncate(text, width);
    let room = width.saturating_sub(text_width(&out));
    out.extend(std::iter::repeat_n(' ', room));
    out
}

/// The part of `text` from column `skip` that fits in `width` columns, and the columns really skipped:
/// a wide character is never cut in two.
fn window(text: &str, skip: usize, width: usize) -> (String, usize) {
    let mut skipped = 0;
    let mut used = 0;
    let mut out = String::new();
    for cluster in text.graphemes(true) {
        let cluster = if cluster == "\n" || cluster == "\r\n" {
            continue;
        } else {
            cluster
        };
        let size = cluster_width(cluster);
        if skipped < skip {
            skipped += size;
        } else if used + size <= width {
            used += size;
            out.push_str(cluster);
        } else {
            break;
        }
    }
    (out, skipped)
}

/// The body of a `multipart/form-data` request. No files can be chosen, so they go empty.
fn multipart(
    entries: &[(String, String)],
    files: &[String],
    encode: &dyn Fn(&str) -> Cow<'_, [u8]>,
) -> (String, Vec<u8>) {
    // A boundary that is in none of the values.
    let mut number = 0u32;
    let boundary = loop {
        let candidate = format!("----terminal-engine-form-{number}");
        if entries.iter().all(|(_, v)| !v.contains(&candidate)) {
            break candidate;
        }
        number += 1;
    };
    let quoted = |name: &str| {
        name.replace('\r', "%0D")
            .replace('\n', "%0A")
            .replace('"', "%22")
    };
    let mut body = Vec::new();
    let mut part = |head: String, value: &str| {
        body.extend_from_slice(format!("--{boundary}\r\n{head}\r\n\r\n").as_bytes());
        body.extend_from_slice(&encode(value));
        body.extend_from_slice(b"\r\n");
    };
    for (name, value) in entries {
        let head = format!("Content-Disposition: form-data; name=\"{}\"", quoted(name));
        part(head, value);
    }
    for name in files {
        let head = format!(
            "Content-Disposition: form-data; name=\"{}\"; filename=\"\"\r\n\
             Content-Type: application/octet-stream",
            quoted(name)
        );
        part(head, "");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// The encoding forms of a page are sent in when they name none.
pub(crate) const DEFAULT_ENCODING: &Encoding = UTF_8;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;

    fn read(html: &str) -> (Dom, Forms) {
        let dom = crate::dom::parse(html, &Limits::default(), || false);
        let forms = Forms::read(&dom);
        (dom, forms)
    }

    fn sent(forms: &Forms, field: u32, button: Option<u32>, state: &State) -> Submission {
        let page = Url::parse("https://a.org/dir/page?old=1").unwrap();
        let from = Sender {
            url: &page,
            base: &page,
            encoding: DEFAULT_ENCODING,
            limit: 1 << 20,
        };
        forms.submit(field, button, state, &from).unwrap()
    }

    #[test]
    fn what_a_get_form_sends() {
        let (_, forms) = read(
            "<form action=find><input name=q value='a b'><input type=hidden name=h value=1>\
             <input type=checkbox name=c><input type=checkbox name=d value=yes checked>\
             <input type=radio name=r value=1 checked><input type=radio name=r value=2>\
             <select name=s><option>one<option value=2 selected>two</select>\
             <select name=m multiple><option selected>x<option selected disabled>y<option>z</select>\
             <textarea name=t>l1\nl2</textarea><input name=off value=no disabled>\
             <input value=nameless><input type=submit name=go value=Go>\
             <input type=submit name=other value=Other></form>",
        );
        let mut state = State::new();
        let submitter = forms.implicit_submitter(0).unwrap();
        let got = sent(&forms, 0, submitter, &state);
        assert!(got.post.is_none());
        assert_eq!(
            got.url.as_str(),
            "https://a.org/dir/find?q=a+b&h=1&d=yes&r=1&s=2&m=x&t=l1%0D%0Al2&go=Go"
        );
        state.insert(0, Value::Text("terminal & more".into()));
        forms.check(2, true, &mut state);
        forms.check(5, true, &mut state);
        state.insert(6, Value::Chosen(vec![0]));
        let got = sent(&forms, 0, None, &state);
        assert!(
            got.url
                .as_str()
                .ends_with("?q=terminal+%26+more&h=1&c=on&d=yes&r=2&s=one&m=x&t=l1%0D%0Al2"),
            "{}",
            got.url
        );
        forms.reset(0, &mut state);
        assert!(state.is_empty());
    }

    #[test]
    fn post_in_the_encoding_of_the_page_and_in_parts() {
        let (_, forms) = read(
            "<form method=POST accept-charset=ISO-8859-1><input name=_charset_ type=hidden>\
             <input name=n value='\u{f1}'><input type=password name=p value=s>\
             <button formenctype=multipart/form-data formaction=/up>Send</button></form>",
        );
        let got = sent(&forms, 1, None, &State::new());
        let (kind, body) = got.post.unwrap();
        assert_eq!(kind, "application/x-www-form-urlencoded");
        assert_eq!(body, b"_charset_=windows-1252&n=%F1&p=s");
        assert_eq!(got.url.as_str(), "https://a.org/dir/page?old=1");
        assert!(got.password);
        let got = sent(&forms, 1, Some(3), &State::new());
        assert_eq!(got.url.as_str(), "https://a.org/up");
        let (kind, body) = got.post.unwrap();
        assert!(kind.starts_with("multipart/form-data; boundary="), "{kind}");
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("name=\"p\"\r\n\r\ns\r\n"), "{body}");
    }

    #[test]
    fn forms_written_across_table_cells_keep_their_controls() {
        let (_, forms) = read(
            "<table><form action=/x><tr><td><input name=a></td><td><input type=submit>\
             </td></tr></form></table>",
        );
        assert!(forms.submits(1));
        let got = sent(&forms, 0, Some(1), &State::new());
        assert_eq!(got.url.as_str(), "https://a.org/x?a=");
    }

    #[test]
    fn controls_as_they_show() {
        let (_, forms) = read(
            "<input size=6 placeholder=Search><input type=password size=5 value=abc>\
             <input type=checkbox><select><option>aa<option>bbbb</select>\
             <textarea cols=10 rows=2>one two three four</textarea><button>OK</button>",
        );
        let state = State::new();
        let show = |i, line, cursor| forms.render(i, line, &state, cursor).0;
        assert_eq!(show(0, 0, None), "[Search]");
        assert_eq!(show(0, 0, Some(0)), "[______]");
        assert_eq!(show(1, 0, None), "[•••__]");
        assert_eq!(show(2, 0, None), "[ ]");
        assert_eq!(show(3, 0, None), "[aa   ▾]");
        assert_eq!(show(4, 0, None), "[one two   ]");
        assert_eq!(show(4, 1, None), "[three four]");
        assert_eq!(show(5, 0, None), "[ OK ]");
        let mut state = State::new();
        state.insert(0, Value::Text("abcdefghij".into()));
        let (text, column) = forms.render(0, 0, &state, Some(10));
        assert_eq!((text.as_str(), column), ("[fghij_]", Some(6)));
        for i in 0..6 {
            assert_eq!(text_width(&show(i, 0, None)), forms.columns(i), "{i}");
        }
    }
}
