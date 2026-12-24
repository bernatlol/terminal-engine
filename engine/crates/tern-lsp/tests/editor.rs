//! What the editor asks while a file is being typed: completion after a dot, hover, go to definition
//! and the errors of imports.

use std::fs;
use std::path::PathBuf;

use tern_lsp::{Completion, check, check_in, complete, complete_in, definition, hover};

/// Where `|` is in the source, and the source without it.
fn cursor(source: &str) -> (String, usize, usize) {
    let at = source.find('|').expect("a cursor");
    let before = &source[..at];
    let line = before.matches('\n').count();
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .encode_utf16()
        .count();
    (source.replacen('|', "", 1), line, column)
}

fn completions(source: &str) -> Vec<Completion> {
    let (source, line, column) = cursor(source);
    complete(&source, line, column)
}

#[track_caller]
fn offers(source: &str, names: &[&str], not: &[&str]) {
    let found: Vec<String> = completions(source).into_iter().map(|c| c.label).collect();
    for name in names {
        assert!(found.iter().any(|f| f == name), "{name} in {found:?}");
    }
    for name in not {
        assert!(found.iter().all(|f| f != name), "{name} in {found:?}");
    }
}

#[test]
fn objects_of_te_have_their_members() {
    offers(
        "import te\ns = te.Sprite()\ns.|",
        &["frame", "position", "add"],
        &["zoom"],
    );
    offers(
        "import te\napp = te.App()\napp.|",
        &["root", "run", "paused"],
        &[],
    );
    offers(
        "import te\napp = te.App()\napp.root.|",
        &["add", "find"],
        &["run"],
    );
    offers("import te\nte.vec3(1, 2, 3).|", &["cross", "length"], &[]);
    offers(
        "import te as t\nv = t.vec2()\nw = v.normalized()\nw.|",
        &["rotated"],
        &["cross"],
    );
    offers(
        "from te import Image\nimg = Image.load(\"a.png\")\nimg.|",
        &["width", "scaled"],
        &[],
    );
    offers(
        "from te import Image\nImage.|",
        &["load", "new"],
        &["width", "crop"],
    );
    offers(
        "from te import ui\nb = ui.Button(\"ok\")\nb.|",
        &["on_click", "text", "focus", "name"],
        &[],
    );
    offers("import te\nx = te.mouse\nx.|", &["col", "wheel"], &[]);
    offers(
        "import te\ndef f(s: te.Camera3D):\n    s.|",
        &["fov", "look_at"],
        &[],
    );
    // What is not known has no members.
    offers("import te\nx = 1\nx.|", &[], &["run"]);
    offers("import te\nx = x.y\nx.|", &[], &["run"]);
    offers("import te\nxs[0].|", &[], &["run"]);
}

const PLAYER: &str = "\
from te import Node3D, Camera3D, vec3

class Walker(Node3D):
    step = 2

    def ready(self):
        self.camera = self.add(Camera3D())
        self.speed = vec3()

    def turn(self, angle):
        pass

class Player(Walker):
    def input(self, ev):
        ev.button

    def update(self, dt):
        pass
";

#[test]
fn a_class_of_the_file_has_its_own_members_and_those_of_its_base() {
    let source = format!("{PLAYER}        self.|\n");
    offers(
        &source,
        &[
            "speed", "camera", "turn", "step", "update", "position", "look_at", "add",
        ],
        &["zoom"],
    );
    offers(&format!("{PLAYER}        self.speed.|"), &["cross"], &[]);
    offers(
        &format!("{PLAYER}p = Player()\np.|"),
        &["turn", "speed", "forward"],
        &[],
    );
    let event = PLAYER.replace("ev.button", "ev.|");
    offers(&event, &["type", "key", "consume"], &["speed"]);
}

#[test]
fn a_half_typed_line_does_not_hide_the_rest() {
    offers(
        "import te\nclass A(te.Node):\n    def f(self):\n        te.text(1, 1, self.|\n\n    def g(self):\n        pass\n",
        &["g", "f", "name"],
        &[],
    );
}

#[test]
fn a_completion_says_what_it_is() {
    let found = completions("import te\nte.rect|");
    let found = if found.iter().any(|c| c.label == "rectfill") {
        found
    } else {
        completions("import te\nte.|")
    };
    let rectfill = found.iter().find(|c| c.label == "rectfill").expect("there");
    assert_eq!(
        rectfill.detail.as_deref(),
        Some("te.rectfill(x, y, w, h, c)")
    );
    assert_eq!(
        rectfill.documentation.as_deref(),
        Some("Draws a filled rectangle.")
    );
}

#[track_caller]
fn hovered(source: &str) -> String {
    let (source, line, column) = cursor(source);
    hover(&source, line, column, None).map_or_else(String::new, |h| h.markdown)
}

#[test]
fn hover_explains_te_and_the_file() {
    assert!(hovered("import te\nte.circ|fill(1, 2, 3, c)").contains("te.circfill(x, y, r, c)"));
    assert!(hovered("import te\ns = te.Sprite()\ns.fra|me = 1").contains("Sprite.frame -> int"));
    assert!(hovered("import te\nfrom te import color\nx = col|or(1, 2, 3)").contains("te.color("));
    assert!(hovered("import te\nprint(f\"{te.d|t}\")").contains("te.dt"));
    let own = "def add(a, b=2):\n    \"\"\"Adds two numbers.\n    Both of them.\"\"\"\n    return a + b\n\nad|d(1)\n";
    let text = hovered(own);
    assert!(text.contains("def add(a, b=2)"), "{text}");
    assert!(text.contains("Adds two numbers.\nBoth of them."), "{text}");
    assert!(hovered("import te\np = te.vec2()\nprint(p|)").contains("p: te.vec2"));
    assert_eq!(hovered("import te\n# te.cls|"), "");
    assert_eq!(hovered("x = 'te.cls|'"), "");
    assert_eq!(hovered("x = 12|3"), "");
}

fn defined(source: &str) -> Option<String> {
    let (source, line, column) = cursor(source);
    let found = definition(&source, line, column, None)?;
    assert_eq!(found.file, None);
    let line = source[..found.start].matches('\n').count();
    Some(format!("{line} {}", &source[found.start..found.end]))
}

#[test]
fn a_definition_is_found_in_the_file() {
    assert_eq!(
        defined("x = 1\ndef f():\n    pass\nf|()\n"),
        Some("1 f".into())
    );
    assert_eq!(
        defined("x = 1\ndef f(x):\n    return x|\n"),
        Some("1 x".into()),
        "the parameter hides the global"
    );
    assert_eq!(
        defined("x = 1\ndef f():\n    return x|\n"),
        Some("0 x".into())
    );
    assert_eq!(
        defined(
            "class A:\n    def go(self):\n        self.n = 1\n\n    def f(self):\n        self.go()\n        return self.n|\n"
        ),
        Some("2 n".into())
    );
    assert_eq!(
        defined("class A:\n    def go(self):\n        pass\n\na = A()\na.g|o()\n"),
        Some("1 go".into())
    );
    // The names of the engine have no file.
    assert_eq!(defined("import te\nte.cl|s()\n"), None);
}

struct Project(PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let root = std::env::temp_dir().join(format!("tern-lsp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            fs::write(path, text).expect("written");
        }
        Project(root)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const FILES: &[(&str, &str)] = &[
    ("tern.toml", ""),
    (
        "util.tern",
        "SIZE = 3\n\ndef twice(x):\n    \"\"\"Doubles.\"\"\"\n    return x * 2\n",
    ),
    ("game/__init__.tern", "LEVEL = 1\n"),
    ("game/hero.tern", "from util import twice\n"),
    ("packages/extra.tern", "value = 1\n"),
    ("math.tern", "mine = 1\n"),
];

#[test]
fn the_modules_of_a_project_are_known() {
    let project = Project::new("modules", FILES);
    let root = project.0.as_path();
    let found = |source: &str| {
        let (source, line, column) = cursor(source);
        complete_in(&source, line, column, Some(root))
            .into_iter()
            .map(|c| c.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(found("import util\nutil.|"), ["SIZE", "twice"]);
    assert_eq!(found("from util import |"), ["SIZE", "twice"]);
    // A built-in module keeps its name whatever the files are called.
    assert!(found("import math\nmath.|").contains(&"sqrt".to_string()));
    let modules = found("import |");
    for name in ["util", "game", "te", "math"] {
        assert!(modules.iter().any(|m| m == name), "{modules:?}");
    }

    let (source, line, column) = cursor("import util\nutil.tw|ice(1)\n");
    let target = definition(&source, line, column, Some(root)).expect("found");
    assert_eq!(target.file, Some(root.join("util.tern")));
    assert_eq!(
        target.text.as_deref().map(|t| &t[target.start..target.end]),
        Some("twice")
    );
    let shown = hover(&source, line, column, Some(root)).expect("explained");
    assert!(shown.markdown.contains("Doubles."), "{}", shown.markdown);

    let (source, line, column) = cursor("from util import twice\ntw|ice(1)\n");
    let shown = hover(&source, line, column, Some(root)).expect("explained");
    assert!(
        shown.markdown.contains("def twice(x)"),
        "{}",
        shown.markdown
    );
    let target = definition(&source, line, column, Some(root)).expect("found");
    assert_eq!(target.file, Some(root.join("util.tern")));
}

fn problems(folder: Option<&std::path::Path>, source: &str) -> Vec<String> {
    check_in(source, "t.tern", folder)
        .into_iter()
        .map(|p| format!("{} {}: {}", p.span.line, p.kind, p.message))
        .collect()
}

#[test]
fn what_te_does_not_have_is_reported() {
    let found = |source: &str| problems(None, source);
    assert_eq!(
        found("import te\nte.rectfil(1, 2, 3, 4, te.RED)\n"),
        ["2 AttributeError: module 'te' has no attribute 'rectfil'"]
    );
    assert_eq!(
        check("import te\nte.ui.Buton()\n", "t.tern")[0]
            .help
            .as_deref(),
        Some("did you mean 'Button'?")
    );
    assert_eq!(
        found("from te import nothing\nfrom te.ui import Nope\nimport te.screen\n"),
        [
            "1 ImportError: cannot import name 'nothing' from 'te'",
            "2 ImportError: cannot import name 'Nope' from 'te.ui'",
            "3 ModuleNotFoundError: No module named 'te.screen'",
        ]
    );
    // What is set, asked for, tried or hidden is not reported.
    for source in [
        "import te\nte.mine = 1\nprint(te.mine)\n",
        "import te\nif hasattr(te, \"later\"):\n    te.later()\n",
        "import te\ntry:\n    te.later()\nexcept AttributeError:\n    pass\n",
        "try:\n    from te import later\nexcept ImportError:\n    later = None\n",
        "import te\ndef f(te):\n    return te.anything\n",
        "te = 1\nprint(te.real)\n",
        "import te\nprint(te.__name__, te.ui.__class__)\n",
        "from te import ui, color\nimport te.fs\nprint(te.fs.exists, ui.Label, color)\n",
    ] {
        assert_eq!(found(source), [""; 0], "{source}");
    }
}

#[test]
fn imports_of_the_project_are_checked() {
    let project = Project::new("imports", FILES);
    let root = project.0.as_path();
    let right = "import util, math, os.path\nimport game.hero\nimport extra\nfrom util import twice, SIZE\n\
                 from game import LEVEL, hero\nfrom collections import deque\n";
    assert_eq!(problems(Some(root), right), [""; 0]);
    // A file of a package finds the modules of the project.
    let inside = root.join("game");
    assert_eq!(
        problems(
            Some(&inside),
            "import util\nfrom . import hero\nfrom .hero import twice\n"
        ),
        [""; 0]
    );
    assert_eq!(
        problems(
            Some(root),
            "import utils\nimport game.villain\nfrom util import thrice\nimport math.more\n"
        ),
        [
            "1 ModuleNotFoundError: No module named 'utils'",
            "2 ModuleNotFoundError: No module named 'game.villain'",
            "3 ImportError: cannot import name 'thrice' from 'util'",
            "4 ModuleNotFoundError: No module named 'math.more'",
        ]
    );
    // A file of the project may take the name of a module of the standard library, or of `te`.
    let shadowing = Project::new(
        "shadowing",
        &[("random/__init__.tern", ""), ("random/extra.tern", "")],
    );
    assert_eq!(
        problems(
            Some(&shadowing.0),
            "import random.extra\nfrom random import extra\n"
        ),
        [""; 0]
    );
    let own = Project::new("own-te", &[("te.tern", "def hello():\n    pass\n")]);
    assert_eq!(
        problems(
            Some(&own.0),
            "import te\nfrom te import hello\nte.hello()\n"
        ),
        [""; 0]
    );
    // Without a folder nothing is known of the project.
    assert_eq!(problems(None, "import utils\n"), [""; 0]);
    assert_eq!(
        problems(
            Some(root),
            "try:\n    import utils\nexcept ImportError:\n    pass\n"
        ),
        [""; 0]
    );
}

fn tern_files(folder: &std::path::Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            tern_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "tern") {
            found.push(path);
        }
    }
}

#[test]
fn the_examples_and_templates_have_no_errors() {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    for folder in [
        "examples",
        "engine/crates/tern-cli/templates",
        "tests/engine",
        "scripts",
    ] {
        tern_files(&repository.join(folder), &mut files);
    }
    assert!(files.len() > 20, "{}", files.len());
    for file in files {
        let source = fs::read_to_string(&file).expect("readable");
        let found = problems(file.parent(), &source);
        assert_eq!(found, [""; 0], "{}", file.display());
    }
}

const PACKAGE: &[(&str, &str)] = &[
    ("tern.toml", ""),
    ("pkg/__init__.tern", ""),
    (
        "pkg/base.tern",
        "class Base:\n    def rest(self):\n        \"\"\"Sits down.\"\"\"\n",
    ),
    (
        "pkg/util.tern",
        "import te\nfrom .base import Base\n\nclass Thing(Base):\n    def ready(self):\n        \
         self.size = 1\n\n    def go(self):\n        \"\"\"Goes.\"\"\"\n\n\
         class Ship(te.Node2D):\n    pass\n\ndef helper():\n    \"\"\"Helps.\"\"\"\n",
    ),
];

/// What an editor asks in a file of the package, at the `|`.
fn in_package<T>(
    project: &Project,
    source: &str,
    ask: impl FnOnce(&str, usize, usize, Option<&std::path::Path>) -> T,
) -> T {
    let (source, line, column) = cursor(source);
    ask(&source, line, column, Some(&project.0.join("pkg")))
}

#[test]
fn relative_imports_are_followed() {
    let project = Project::new("relative", PACKAGE);
    let util = project.0.join("pkg/util.tern");
    for source in [
        "from .util import helper\nhel|per()\n",
        "from . import util\nutil.hel|per()\n",
        "from ..pkg.util import helper\nhel|per()\n",
    ] {
        let shown = in_package(&project, source, hover).expect(source);
        assert!(shown.markdown.contains("Helps."), "{}", shown.markdown);
        let target = in_package(&project, source, definition).expect(source);
        assert_eq!(target.file.as_deref(), Some(util.as_path()), "{source}");
        let text = target.text.as_deref().expect("its text");
        assert_eq!(&text[target.start..target.end], "helper");
    }
    let names = |source: &str| -> Vec<String> {
        let found = in_package(&project, source, complete_in);
        found.into_iter().map(|c| c.label).collect()
    };
    assert!(names("from .util import |").contains(&"Thing".to_string()));
    assert!(names("from . import util\nutil.|").contains(&"helper".to_string()));
}

#[test]
fn objects_of_an_imported_class_have_its_members() {
    let project = Project::new("foreign", PACKAGE);
    let names = |source: &str| -> Vec<String> {
        let found = in_package(&project, source, complete_in);
        found.into_iter().map(|c| c.label).collect()
    };
    for source in [
        "from .util import Thing\nt = Thing()\nt.|",
        "from pkg.util import Thing as T\nt = T()\nt.|",
        "from . import util\nt = util.Thing()\nt.|",
        "from .util import Thing\nclass Mine(Thing):\n    def f(self):\n        self.|\n",
        "from .util import Thing\nclass Mine(Thing):\n    def go(self):\n        super().|\n",
    ] {
        let found = names(source);
        for name in ["go", "size", "rest"] {
            assert!(found.iter().any(|f| f == name), "{source}: {found:?}");
        }
    }
    // A class of another file that derives from one of te.
    let found = names("from .util import Ship\nShip().|");
    assert!(found.contains(&"position".to_string()), "{found:?}");

    let source = "from .util import Thing\nt = Thing()\nt.g|o()\n";
    let shown = in_package(&project, source, hover).expect("explained");
    assert!(shown.markdown.contains("Goes."), "{}", shown.markdown);
    let target = in_package(&project, source, definition).expect("found");
    assert_eq!(target.file, Some(project.0.join("pkg/util.tern")));
    // And through the base of that class, in a third file.
    let source = "from .util import Thing\nThing().re|st()\n";
    let target = in_package(&project, source, definition).expect("found");
    assert_eq!(target.file, Some(project.0.join("pkg/base.tern")));
    let shown = in_package(&project, source, hover).expect("explained");
    assert!(shown.markdown.contains("Sits down."), "{}", shown.markdown);
}

#[test]
fn two_files_that_import_from_each_other_do_not_hang_the_editor() {
    let project = Project::new(
        "cycle",
        &[
            ("a.tern", "from b import X, Y\nclass Z(Y):\n    pass\n"),
            ("b.tern", "from a import X, Z\nclass Y(Z):\n    pass\n"),
        ],
    );
    let root = Some(project.0.as_path());
    for source in ["from a import X\nX.|", "from a import Z\nZ().|"] {
        let (source, line, column) = cursor(source);
        complete_in(&source, line, column, root);
        hover(&source, line, column.saturating_sub(1), root);
        definition(&source, line, column.saturating_sub(1), root);
    }
}

#[test]
fn more_of_what_is_before_a_dot_is_known() {
    offers(
        "import te\nclass P(te.Node2D):\n    def ready(self):\n        \
         self.s = self.add(te.Sprite())\n    def update(self, dt):\n        self.s.|\n",
        &["frame", "flip_x"],
        &[],
    );
    offers(
        "import te\napp = te.App()\ns = app.root.add(te.Label(\"a\"))\ns.|",
        &["text", "align"],
        &[],
    );
    offers(
        "import te\nclass P(te.Node2D):\n    def ready(self):\n        super().|\n",
        &["add", "position"],
        &[],
    );
    offers(
        "class A:\n    def go(self):\n        pass\nclass B(A):\n    def run(self):\n        \
         super().|\n",
        &["go"],
        &["run"],
    );
    offers("import math\nmath.|", &["sqrt", "pi"], &["upper"]);
    offers("import os\nos.path.|", &["join", "exists"], &[]);
    offers("from os import path as p\np.|", &["join"], &[]);
    for source in [
        "s = \"abc\"\ns.|",
        "s = f'{1}'\ns.|",
        "\"abc\".|",
        "def f(s: str):\n    s.|",
        "str.|",
    ] {
        offers(source, &["upper", "split", "join"], &["append"]);
    }
    for source in [
        "l = []\nl.|",
        "l = [1,\n     2]\nl.|",
        "l = list(range(3))\nl.|",
        "def f(l: list[int]):\n    l.|",
    ] {
        offers(source, &["append", "sort"], &["upper"]);
    }
    offers("d = {}\nd.|", &["items", "get"], &["append"]);
    offers("d = {\"a\": 1}\nd.|", &["items"], &["add"]);
    offers("d = {1, 2}\nd.|", &["add"], &["items"]);
    offers("x = \"a\" in \"b\"\nx.|", &[], &["upper"]);
    offers("x = [1][0]\nx.|", &[], &["append"]);
}
