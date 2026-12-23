//! Completion. After `te.` (or an alias of it) come the names of `docs/API.md`; elsewhere the words
//! of the file, the built-ins and the keywords.
//!
//! It works on the text and not on the tree, because a file being typed rarely parses.

use std::collections::BTreeSet;

use crate::names::BUILTINS;
use crate::text::LineIndex;

/// What a completion is, which decides its icon in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Function,
    Class,
    Module,
    Property,
    Constant,
    Variable,
    Keyword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub kind: CompletionKind,
}

use CompletionKind::{Class, Constant, Function, Module, Property};

type Group = (CompletionKind, &'static str);

/// The members of each object of the `te` API, as `docs/API.md` names them. A test checks that
/// every name here is in that document.
pub(crate) const API: &[(&str, &[Group])] = &[
    (
        "te",
        &[
            (
                Function,
                "run quit on_resize cls pset pget line rect rectfill circ circfill ellipse tri \
                 trifill poly image sprite pixel_text clip camera2d text box fill_cells \
                 text_width key_down key_pressed key_released axis bind action_down \
                 action_pressed action_released gamepads text_input after every spawn wait \
                 next_frame until tween lerp clamp remap smoothstep deg rad sign approach noise \
                 fbm ease get_group beep save load color vec2 vec3 vec4 quat mat4",
            ),
            (
                Class,
                "App Image SpriteSheet Node Node2D Sprite AnimatedSprite Label TileMap Camera2D \
                 Node3D Camera3D MeshInstance Mesh Material DirectionalLight PointLight \
                 SpotLight AmbientLight Billboard Environment Particles Area Area3D Body Body3D \
                 AudioSource Timer Signal Sound",
            ),
            (
                Module,
                "ui shapes physics music synth audio net web media fs debug",
            ),
            (Property, "screen caps mouse clipboard time dt frame fps"),
            (Constant, "WHITE BLACK"),
        ],
    ),
    (
        "te.screen",
        &[
            (
                Property,
                "width height cols rows mode pixel_aspect colors dither palette",
            ),
            (Function, "set_mode"),
        ],
    ),
    (
        "te.caps",
        &[(Property, "sixel kitty truecolor key_release glyphs")],
    ),
    (
        "te.mouse",
        &[
            (Property, "x y col row dx dy wheel"),
            (Function, "down pressed released capture"),
        ],
    ),
    ("te.clipboard", &[(Function, "get set")]),
    (
        "te.ui",
        &[
            (
                Class,
                "Panel VBox HBox Grid Label Button TextInput TextArea Checkbox Slider List Table \
                 Tabs ScrollView ImageView ProgressBar Dialog Menu WebView",
            ),
            (Property, "theme"),
        ],
    ),
    ("te.shapes", &[(Class, "Rect Circle Box Sphere Capsule")]),
    ("te.physics", &[(Function, "raycast overlap")]),
    ("te.music", &[(Function, "play stop"), (Property, "volume")]),
    ("te.synth", &[(Class, "Voice")]),
    ("te.audio", &[(Function, "bus")]),
    (
        "te.net",
        &[(Function, "get post websocket"), (Class, "Server Client")],
    ),
    ("te.web", &[(Function, "open")]),
    ("te.media", &[(Class, "Video")]),
    ("te.fs", &[(Function, "read_text write_text exists list")]),
    (
        "te.debug",
        &[(Function, "overlay log draw_line3d watch snapshot")],
    ),
    ("te.Image", &[(Function, "load new from_frame")]),
    ("te.Sound", &[(Function, "load")]),
    (
        "te.Mesh",
        &[(Function, "cube sphere plane cylinder load from_arrays")],
    ),
    ("te.quat", &[(Function, "from_euler look_at")]),
    ("te.mat4", &[(Function, "perspective translation rotation")]),
];

const KEYWORDS: &str = "False None True and as assert async await break class continue def del \
    elif else except finally for from global if import in is lambda nonlocal not or pass raise \
    return try while with yield";

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether the end of `text` is inside a comment or a string. It reads from the start of the file,
/// because a docstring spans many lines.
fn in_comment_or_string(text: &str) -> bool {
    /// The string being read.
    struct Open {
        quote: char,
        triple: bool,
        formatted: bool,
        braces: u32,
    }
    let mut string: Option<Open> = None;
    let mut comment = false;
    let mut escaped = false;
    let mut previous = [' ', ' '];
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let is_triple = |quote| {
            let mut ahead = chars.clone();
            ahead.next() == Some(quote) && ahead.next() == Some(quote)
        };
        if comment {
            comment = !matches!(c, '\n' | '\r');
        } else if let Some(open) = &mut string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if open.formatted && c == '{' {
                open.braces += 1;
            } else if open.formatted && c == '}' {
                open.braces = open.braces.saturating_sub(1);
            } else if c == open.quote && open.braces == 0 && (!open.triple || is_triple(c)) {
                if open.triple {
                    chars.nth(1);
                }
                string = None;
            } else if !open.triple && matches!(c, '\n' | '\r') {
                // Left unterminated: the next line is code again.
                string = None;
            }
        } else if c == '#' {
            comment = true;
        } else if c == '"' || c == '\'' {
            let triple = is_triple(c);
            if triple {
                chars.nth(1);
            }
            let formatted = previous.iter().any(|p| matches!(p, 'f' | 'F'));
            string = Some(Open {
                quote: c,
                triple,
                formatted,
                braces: 0,
            });
        }
        previous = [previous[1], c];
    }
    // Inside the braces of an f-string it is code again.
    comment || string.is_some_and(|open| open.braces == 0)
}

/// The local names that stand for `te` or something in it: `(local name, full path)`.
fn aliases(source: &str) -> Vec<(String, String)> {
    let mut found = vec![("te".to_string(), "te".to_string())];
    let pair = |item: &str| -> Option<(String, String)> {
        let mut words = item.split_whitespace();
        let name = words.next()?.to_string();
        let local = match words.next() {
            Some("as") => words.next()?.to_string(),
            _ => name.clone(),
        };
        Some((name, local))
    };
    for line in statements(source) {
        let line = line.as_str();
        if let Some(rest) = line.strip_prefix("import ") {
            for (name, local) in rest.split(',').filter_map(pair) {
                if name == "te" {
                    found.push((local, name));
                }
            }
        } else if let Some((module, rest)) = from_te(line) {
            let rest = rest.trim_matches(['(', ')', ' ']);
            for (name, local) in rest.split(',').filter_map(pair) {
                found.push((local, format!("{module}.{name}")));
            }
        }
    }
    found
}

/// The lines of the source without comments, with each import that goes on in parentheses or after
/// a backslash joined into one.
fn statements(source: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    // Whether the last statement is an import that is not finished.
    let mut open = false;
    for line in source.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        // Anything but a list of names ends it, so that an unclosed `(` does not take the rest.
        let goes_on = open
            && !line.starts_with("from ")
            && !line.starts_with("import ")
            && line
                .chars()
                .all(|c| is_word(c) || c.is_whitespace() || "(),\\".contains(c));
        let text = line.strip_suffix('\\').unwrap_or(line);
        match found.last_mut() {
            Some(last) if goes_on => {
                last.push(' ');
                last.push_str(text);
            }
            _ => found.push(text.to_string()),
        }
        let whole = found.last().map_or("", String::as_str);
        let import = whole.starts_with("from ") || whole.starts_with("import ");
        open = import && (line.ends_with('\\') || (whole.contains('(') && !whole.contains(')')));
    }
    found
}

/// `from te.ui import Button` gives `("te.ui", "Button")`.
fn from_te(line: &str) -> Option<(&str, &str)> {
    let (module, names) = line.strip_prefix("from ")?.split_once(" import ")?;
    let module = module.trim();
    (module == "te" || module.starts_with("te.")).then_some((module, names))
}

fn members(path: &str) -> Vec<Completion> {
    API.iter()
        .filter(|(owner, _)| *owner == path)
        .flat_map(|(_, groups)| groups.iter())
        .flat_map(|(kind, names)| {
            names.split_whitespace().map(|name| Completion {
                label: name.to_string(),
                kind: *kind,
            })
        })
        .collect()
}

/// What can be written at a position (line from 0, column in UTF-16 units).
pub fn complete(source: &str, line: usize, column: usize) -> Vec<Completion> {
    let index = LineIndex::new(source);
    let end = index.offset(source, line, column);
    let start = source[..end].rfind(['\n', '\r']).map_or(0, |i| i + 1);
    let before = &source[start..end];
    if in_comment_or_string(&source[..end]) {
        return Vec::new();
    }
    let partial = before.trim_end_matches(is_word);
    // The statement the cursor is in: an import may have begun some lines above.
    if let Some((module, _)) = statements(&source[..end]).last().and_then(|s| from_te(s)) {
        return members(module);
    }
    if let Some(mut rest) = partial.trim_end().strip_suffix('.') {
        // The dotted chain to the left of the last dot.
        let mut chain = Vec::new();
        loop {
            rest = rest.trim_end();
            let head = rest.trim_end_matches(is_word);
            chain.push(&rest[head.len()..]);
            match head.trim_end().strip_suffix('.') {
                Some(next) => rest = next,
                None => break,
            }
        }
        chain.reverse();
        let root = chain[0];
        let Some((_, path)) = aliases(source).into_iter().rev().find(|(l, _)| l == root) else {
            return Vec::new();
        };
        let mut path = path;
        for part in &chain[1..] {
            path.push('.');
            path.push_str(part);
        }
        return members(&path);
    }
    let typed = &before[partial.len()..];
    if typed.starts_with(|c: char| c.is_ascii_digit()) {
        return Vec::new();
    }
    let mut words: BTreeSet<&str> = source.split(|c| !is_word(c)).collect();
    // The word being typed is not a suggestion unless it is also somewhere else.
    if !typed.is_empty()
        && source
            .split(|c| !is_word(c))
            .filter(|w| *w == typed)
            .count()
            == 1
    {
        words.remove(typed);
    }
    let keywords: BTreeSet<&str> = KEYWORDS.split_whitespace().collect();
    let builtins = BUILTINS.iter().copied().filter(|n| !n.starts_with("__"));
    words.extend(builtins);
    words
        .into_iter()
        .filter(|w| !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()))
        .filter(|w| !keywords.contains(w))
        .map(|w| Completion {
            label: w.to_string(),
            kind: if BUILTINS.contains(&w) {
                Function
            } else {
                CompletionKind::Variable
            },
        })
        .chain(keywords.iter().map(|w| Completion {
            label: w.to_string(),
            kind: CompletionKind::Keyword,
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(source: &str) -> Vec<String> {
        let line = source.matches('\n').count();
        let column = source.rsplit('\n').next().unwrap_or_default().len();
        complete(source, line, column)
            .into_iter()
            .map(|c| c.label)
            .collect()
    }

    #[test]
    fn imports_over_several_lines_give_their_names() {
        for import in [
            "from te import (\n    ui,\n    screen,  # why\n)\n",
            "from te import (ui,\n    screen)\n",
            "from te import ui, \\\n    screen\n",
            "from te import (\r\n    screen as screen,\r\n)\r\n",
        ] {
            let found = labels(&format!("{import}screen."));
            assert!(
                found.contains(&"width".to_string()),
                "{import:?}: {found:?}"
            );
        }
        // Inside the parentheses the names of the module are offered.
        let inside = labels("from te import (\n    ui,\n    sc");
        assert!(inside.contains(&"screen".to_string()), "{inside:?}");
        assert!(!inside.contains(&"def".to_string()), "{inside:?}");
        // A parenthesis left open does not swallow what follows.
        let found = labels("from te import (\n    ui,\nx.y = 1\nfrom te import mouse\nmouse.");
        assert!(found.contains(&"wheel".to_string()), "{found:?}");
        let after = labels("from te import (\n    ui,\nx = ");
        assert!(after.contains(&"def".to_string()), "{after:?}");
    }

    #[test]
    fn every_api_name_is_in_the_api_document() {
        let document = include_str!("../../../../docs/API.md");
        let words: BTreeSet<&str> = document.split(|c| !is_word(c)).collect();
        for (owner, groups) in API {
            for part in owner.split('.') {
                assert!(words.contains(part), "{owner} is not in docs/API.md");
            }
            for (_, names) in groups.iter() {
                for name in names.split_whitespace() {
                    assert!(words.contains(name), "{owner}.{name} is not in docs/API.md");
                }
            }
        }
    }

    #[test]
    fn every_builtin_of_the_language_document_is_known() {
        let document = include_str!("../../../../docs/LANGUAGE.md");
        let list = document
            .split("## 7. Built-in functions")
            .nth(1)
            .and_then(|rest| rest.split('`').nth(1))
            .expect("the list in §7");
        assert!(list.split_whitespace().count() > 40);
        for name in list.split_whitespace() {
            assert!(BUILTINS.contains(&name), "{name} is missing");
        }
    }
}
