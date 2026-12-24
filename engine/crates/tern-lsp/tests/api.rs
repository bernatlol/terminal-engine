//! The reference behind `tern doc`, completion and hover has every name of the API, and says the
//! truth about what a script finds: the members and the names of the parameters are compared with
//! those of a machine that has the module `te`.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;

use te_api::config::CliOptions;
use te_api::names::{self, Group};
use te_api::project::Project;
use te_api::{Launch, Shared};
use tern_lang::{SCRIPT_STACK_SIZE, SharedBuffer, Vm};
use tern_lsp::{Entry, EntryKind, api};

/// Names of the lists of te-api that the reference spells otherwise: what `te.after` returns is not
/// a `te.Timer` node, and the instruments of `te.synth.Voice` are not the voices that play.
const SPELLED: &[(&str, &str)] = &[
    ("Timer.cancel", "TimerHandle.cancel"),
    ("Synth.play", "synth.Voice.play"),
];

fn entry_of(name: &str) -> Option<&'static Entry> {
    let name = SPELLED
        .iter()
        .find(|(listed, _)| *listed == name)
        .map_or(name, |(_, written)| *written);
    let Some((owner, member)) = name.rsplit_once('.') else {
        return api().owner(name);
    };
    let owner = api().class_of(owner).unwrap_or_else(|| owner.to_string());
    api().member(&owner, member)
}

#[test]
fn every_name_of_the_api_has_an_entry() {
    let missing: Vec<&str> = names::all()
        .map(|(name, _)| name)
        .filter(|name| entry_of(name).is_none())
        .collect();
    assert_eq!(
        missing, [""; 0],
        "add them to crates/tern-lsp/src/reference.txt"
    );
}

#[test]
fn what_is_not_built_says_so() {
    for (name, group) in names::all() {
        let entry = entry_of(name).expect("every name has one");
        assert_eq!(entry.is_planned(), group == Group::Later, "{name}");
    }
}

#[test]
fn every_entry_has_a_sentence_and_a_name_of_its_own() {
    let mut seen = BTreeSet::new();
    for entry in api().entries() {
        assert!(entry.doc.ends_with('.'), "{}: {}", entry.name, entry.doc);
        assert!(seen.insert(&entry.name), "{} is twice", entry.name);
        if let Some(base) = &entry.base {
            assert!(api().class_of(base).is_some(), "{}: {base}", entry.name);
        }
    }
}

/// Makes one object of each class that a script can get without a terminal or a gamepad:
/// `(class, variable)`, and the lines that do it.
const INSTANCES: &[(&str, &str, &str)] = &[
    ("te.App", "app", "te.App(headless=True)"),
    ("te.Image", "image", "te.Image.new(2, 2, te.WHITE)"),
    ("te.SpriteSheet", "sheet", "te.SpriteSheet(image, 1, 1)"),
    ("te.Signal", "signal", "te.Signal()"),
    ("te.vec2", "v2", "te.vec2()"),
    ("te.vec3", "v3", "te.vec3()"),
    ("te.vec4", "v4", "te.vec4()"),
    ("te.quat", "q", "te.quat()"),
    ("te.mat4", "m", "te.mat4()"),
    ("te.color", "col", "te.color(1, 2, 3)"),
    ("rect", "box", "te.rect(0, 0, 1, 1)"),
    ("te.Node", "node", "te.Node()"),
    ("te.Node2D", "node2d", "te.Node2D()"),
    ("te.Sprite", "sprite", "te.Sprite()"),
    ("te.AnimatedSprite", "animated", "te.AnimatedSprite()"),
    ("te.Label", "label2d", "te.Label()"),
    ("te.TileMap", "tiles", "te.TileMap()"),
    ("te.Camera2D", "camera2d", "te.Camera2D()"),
    ("te.Particles", "particles", "te.Particles()"),
    ("te.AudioSource", "source", "te.AudioSource()"),
    ("te.Timer", "timer", "te.Timer()"),
    ("te.Node3D", "node3d", "te.Node3D()"),
    ("te.Camera3D", "camera", "te.Camera3D()"),
    ("Ray", "ray", "camera.screen_to_ray(1, 1)"),
    ("te.Mesh", "mesh", "te.Mesh.cube()"),
    ("te.Material", "material", "te.Material()"),
    ("te.MeshInstance", "instance", "te.MeshInstance()"),
    ("te.DirectionalLight", "sun", "te.DirectionalLight()"),
    ("te.PointLight", "lamp", "te.PointLight()"),
    ("te.SpotLight", "spot", "te.SpotLight()"),
    ("te.AmbientLight", "ambient", "te.AmbientLight()"),
    ("te.Billboard", "billboard", "te.Billboard()"),
    ("te.Environment", "environment", "te.Environment()"),
    ("te.GridMap", "grid", "te.GridMap([\"1\"])"),
    ("te.Area", "area", "te.Area()"),
    ("te.Area3D", "area3d", "te.Area3D()"),
    ("te.Body", "body", "te.Body()"),
    ("te.Body3D", "body3d", "te.Body3D()"),
    ("TimerHandle", "handle", "te.after(1, print)"),
    ("Task", "task", "te.spawn(nothing())"),
    ("Tween", "tween", "te.tween(node2d, \"rotation\", 1, 1)"),
    ("te.synth.Voice", "synth", "te.synth.Voice(\"square\")"),
    ("Voice", "voice", "synth.play(440)"),
    ("Bus", "bus", "te.audio.bus(\"sfx\")"),
    ("te.ui.Panel", "panel", "te.ui.Panel()"),
    ("te.ui.VBox", "vbox", "te.ui.VBox()"),
    ("te.ui.HBox", "hbox", "te.ui.HBox()"),
    ("te.ui.Grid", "columns", "te.ui.Grid()"),
    ("te.ui.Label", "label", "te.ui.Label()"),
    ("te.ui.Button", "button", "te.ui.Button()"),
    ("te.ui.TextInput", "field", "te.ui.TextInput()"),
    ("te.ui.TextArea", "area_of_text", "te.ui.TextArea()"),
    ("te.ui.Checkbox", "check", "te.ui.Checkbox()"),
    ("te.ui.Slider", "slider", "te.ui.Slider()"),
    ("te.ui.ProgressBar", "progress", "te.ui.ProgressBar()"),
    ("te.ui.List", "choices", "te.ui.List()"),
    ("te.ui.Table", "table", "te.ui.Table()"),
    ("te.ui.Tabs", "tabs", "te.ui.Tabs()"),
    ("te.ui.ScrollView", "scroll", "te.ui.ScrollView()"),
    ("te.ui.ImageView", "picture", "te.ui.ImageView()"),
    ("te.ui.Dialog", "dialog", "te.ui.Dialog()"),
    ("te.ui.Menu", "menu", "te.ui.Menu()"),
    ("te.ui.WebView", "page", "te.ui.WebView()"),
];

/// Modules and single objects, whose members are asked for by their own name.
const NAMESPACES: &[&str] = &[
    "te",
    "te.screen",
    "te.caps",
    "te.mouse",
    "te.clipboard",
    "te.ui",
    "te.shapes",
    "te.physics",
    "te.music",
    "te.synth",
    "te.audio",
    "te.fs",
    "te.debug",
    "te.net",
    "te.web",
    "te.media",
];

/// What the reference has and reading it from an object does not list.
const UNLISTED: &[&str] = &[
    // The module keeps what changes as it runs apart from its other names.
    "te.time",
    "te.dt",
    "te.frame",
    "te.fps",
    // The swizzles of vectors are read like components and not listed.
    "vec2.xy",
    "vec3.xy",
    "vec3.xz",
    // A script defines these: the engine calls them.
    "Node.ready",
    "Node.update",
    "Node.fixed_update",
    "Node.draw",
    "Node.input",
    "Node.exit",
];

fn prelude() -> String {
    let mut source = String::from("import te\nasync def nothing():\n    pass\n");
    for (_, variable, made) in INSTANCES {
        let _ = writeln!(source, "{variable} = {made}");
    }
    source
}

/// A WAV file with a tenth of a second of silence.
fn tone() -> Vec<u8> {
    let (rate, samples) = (8000u32, 800u32);
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + samples * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    wav
}

/// Runs the script on a machine with `te`, headless, and then `look` at the machine.
fn with_te<T: Send + 'static>(
    name: &str,
    source: String,
    look: impl FnOnce(&mut Vm, tern_lang::ModuleId, &SharedBuffer) -> T + Send + 'static,
) -> T {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("reference-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    let work = move || {
        let path = folder.join("main.tern");
        std::fs::write(&path, &source).expect("the script");
        std::fs::write(folder.join("tone.wav"), tone()).expect("the sound");
        let mut launch = Launch::headless(Project::of_script(&path).expect("a project"));
        launch.options = CliOptions {
            headless: true,
            frames: Some(1),
            ..CliOptions::default()
        };
        launch.data_dir = Some(folder.join("data"));
        let out = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(out.clone()));
        tern_bind::register(&mut vm, Shared::new(launch));
        let name = path.display().to_string();
        let parsed = tern_lang::parse(&source, &name).expect("it parses");
        let program = tern_lang::compile(&parsed).expect("it compiles");
        let module = vm.load_module(&program, "__main__", &name, &source);
        if let Err(error) = vm.execute(module) {
            panic!("{error}\n{}", out.text());
        }
        look(&mut vm, module, &out)
    };
    std::thread::Builder::new()
        .stack_size(SCRIPT_STACK_SIZE)
        .spawn(work)
        .expect("a thread")
        .join()
        .expect("the script runs")
}

fn listed_nothing(owner: &str) -> bool {
    api().members(owner).is_empty()
}

#[test]
fn the_members_are_those_that_a_script_finds() {
    with_te("members", prelude(), |vm, module, _| {
        let mut wrong = Vec::new();
        let owners = NAMESPACES.iter().map(|&name| (name, name)).chain(
            INSTANCES
                .iter()
                .map(|&(class, variable, _)| (class, variable)),
        );
        for (owner, written) in owners {
            assert!(api().owner(owner).is_some(), "{owner} has no entry");
            let (_, found) = vm.completions(module, &format!("{written}."));
            assert!(
                !found.is_empty() || listed_nothing(owner),
                "{owner}: nothing"
            );
            let listed: BTreeSet<&str> = api()
                .members(owner)
                .into_iter()
                .map(|e| e.member.as_str())
                .collect();
            for name in &found {
                // Special methods are of the language, and `args` and the like of exceptions.
                if !name.starts_with('_') && !listed.contains(name.as_str()) {
                    wrong.push(format!("{owner}.{name} is not in the reference"));
                }
            }
            for entry in api().members(owner) {
                let here = found.contains(&entry.member);
                if !here && !entry.is_static && !UNLISTED.contains(&entry.name.as_str()) {
                    wrong.push(format!(
                        "{owner}.{} is not there ({})",
                        entry.member, entry.name
                    ));
                }
            }
        }
        wrong.sort();
        wrong.dedup();
        assert_eq!(wrong, [""; 0]);
    });
}

/// The names of the parameters that a declaration writes, up to what takes any.
fn parameters(entry: &Entry) -> Vec<&str> {
    let written = entry.params.as_deref().unwrap_or_default();
    let mut names = Vec::new();
    for part in written.split(',').map(str::trim) {
        if part.starts_with("**") {
            break;
        }
        let name = part.split('=').next().unwrap_or_default().trim();
        // A default may hold commas: what is left of it is not a name.
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            names.push(name);
        }
    }
    names
}

#[test]
fn the_parameters_have_the_names_that_calls_accept() {
    let mut source = prelude();
    source.push_str(
        "def probe(label, call, names):\n\
         \x20   for name in names:\n\
         \x20       try:\n\
         \x20           call(**{name: None})\n\
         \x20       except BaseException as e:\n\
         \x20           text = str(e)\n\
         \x20           if \"keyword argument\" in text and \"'\" + name + \"'\" in text:\n\
         \x20               print(label, name, \"::\", text)\n\
         \x20           elif \"takes no keyword\" in text or \"positional-only\" in text:\n\
         \x20               print(label, name, \"::\", text)\n",
    );
    let mut probed = 0;
    for entry in api().entries() {
        let callable = matches!(entry.kind, EntryKind::Function | EntryKind::Class);
        let names = parameters(entry);
        if !callable || names.is_empty() || entry.is_planned() {
            continue;
        }
        let target = if entry.name.starts_with("te.") {
            entry.name.clone()
        } else if entry.is_static {
            format!("te.{}", entry.name)
        } else {
            let variable = INSTANCES
                .iter()
                .find(|(class, ..)| *class == entry.owner)
                .map(|(_, variable, _)| *variable);
            match variable {
                Some(variable) => format!("{variable}.{}", entry.member),
                // No terminal, no gamepad and nothing to hit.
                None => continue,
            }
        };
        let list: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
        let _ = writeln!(
            source,
            "probe(\"{}\", {target}, [{}])",
            entry.name,
            list.join(", ")
        );
        probed += 1;
    }
    assert!(probed > 150, "only {probed}");
    let printed = with_te("parameters", source, |_, _, out| out.text());
    assert_eq!(printed, "");
}

/// Arguments that a call with every default left out takes, for the entries that need some.
const REQUIRED: &[(&str, &str)] = &[
    ("te.line", "0, 0, 1, 1, te.RED"),
    ("te.rect", "0, 0, 1, 1"),
    ("te.poly", "[(0, 0), (1, 1), (0, 1)], te.RED"),
    ("te.image", "image, 0, 0"),
    ("te.sprite", "sheet, 0, 0, 0"),
    ("te.pixel_text", "0, 0, \"a\", te.RED"),
    ("Image.scaled", "2, 2"),
    ("te.text", "0, 0, \"a\""),
    ("te.box", "0, 0, 4, 3"),
    ("te.fill_cells", "0, 0, 2, 2"),
    ("te.tween", "node2d, \"rotation\", 1, 1"),
    ("quat.look_at", "te.vec3(1, 0, 0)"),
    ("te.color", "1, 2, 3"),
    ("te.noise", "1"),
    ("te.fbm", "1"),
    ("Camera2D.follow", "node2d"),
    (
        "Mesh.from_arrays",
        "[te.vec3(0, 0, 0), te.vec3(1, 0, 0), te.vec3(0, 1, 0)], [0, 1, 2]",
    ),
    ("te.GridMap", "[\"1\"]"),
    ("te.physics.raycast", "te.vec2(0, 0), te.vec2(1, 0)"),
    ("te.physics.overlap", "te.shapes.Circle(1), te.vec2()"),
    ("te.music.play", "\"tone.wav\""),
    ("te.synth.Voice", "\"square\""),
    ("synth.Voice.play", "440"),
    ("te.load", "\"score\""),
];

/// The parameters of a declaration with their defaults, minding brackets.
fn written_parameters(params: &str) -> Vec<(&str, Option<&str>)> {
    let mut parts = Vec::new();
    let (mut depth, mut from) = (0, 0);
    for (at, c) in params.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&params[from..at]);
                from = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&params[from..]);
    parts
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.starts_with('*'))
        .map(|p| match p.split_once('=') {
            Some((name, default)) => (name, Some(default)),
            None => (p, None),
        })
        .collect()
}

/// A declaration that writes `name=value` promises that the call works without that argument and
/// with that value given: both are tried, as are the result types of what is read or called. With
/// `name=...` it may be left out and there is no value to write.
#[test]
fn the_defaults_and_the_result_types_are_true() {
    let mut source = prelude();
    source.push_str(
        "sound = te.Sound.load(\"tone.wav\")\n\
         def probe(label, result, call):\n\
         \x20   try:\n\
         \x20       value = call()\n\
         \x20   except BaseException as e:\n\
         \x20       print(label, \"::\", e)\n\
         \x20       return\n\
         \x20   if result and value is not None and type(value).__name__ != result:\n\
         \x20       print(label, \"gives\", type(value).__name__, \"and not\", result)\n",
    );
    let variable = |class: &str| {
        let sound = (class == "te.Sound").then_some("sound");
        INSTANCES
            .iter()
            .find(|(name, ..)| *name == class)
            .map(|(_, variable, _)| *variable)
            .or(sound)
    };
    let (mut defaults, mut read) = (0, 0);
    for entry in api().entries() {
        // `te.run` does not come back until the window closes.
        if entry.is_planned() || entry.name == "te.run" || entry.kind == EntryKind::Module {
            continue;
        }
        let target = if entry.name.starts_with("te.") {
            entry.name.clone()
        } else if entry.is_static {
            format!("te.{}", entry.name)
        } else {
            match variable(&entry.owner) {
                Some(variable) => format!("{variable}.{}", entry.member),
                None => continue,
            }
        };
        let result = entry
            .result
            .as_deref()
            .map_or("", |r| r.rsplit('.').next().unwrap_or(r));
        let mut calls = Vec::new();
        if let Some(params) = &entry.params {
            let params = written_parameters(params);
            if params.iter().all(|(_, default)| default.is_none()) {
                continue;
            }
            let given: Vec<String> = params
                .iter()
                .filter_map(|(name, default)| {
                    default
                        .filter(|d| *d != "...")
                        .map(|d| format!("{name}={d}"))
                })
                .collect();
            let required = REQUIRED
                .iter()
                .find(|(name, _)| *name == entry.name)
                .map_or("", |(_, arguments)| *arguments);
            let join = |more: &str| match (required, more) {
                ("", _) => more.to_string(),
                (_, "") => required.to_string(),
                _ => format!("{required}, {more}"),
            };
            calls.push(join(""));
            calls.extend(given.iter().map(|one| join(one)));
            if given.len() > 1 {
                calls.push(join(&given.join(", ")));
            }
            defaults += given.len();
            for arguments in calls {
                let label = format!("{target}({arguments})").replace(['\\', '"'], "'");
                let made = if entry.kind == EntryKind::Class {
                    ""
                } else {
                    result
                };
                let _ = writeln!(
                    source,
                    "probe(\"{label}\", \"{made}\", lambda: {target}({arguments}))"
                );
            }
        } else if !result.is_empty() {
            read += 1;
            let _ = writeln!(
                source,
                "probe(\"{}\", \"{result}\", lambda: {target})",
                entry.name
            );
        }
    }
    assert!(defaults > 100 && read > 100, "only {defaults} and {read}");
    let printed = with_te("defaults", source, |_, _, out| out.text());
    assert_eq!(printed, "");
}
