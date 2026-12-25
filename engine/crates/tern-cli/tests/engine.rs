//! The module `te` as a program sees it: the scripts of `tests/engine/` run with `tern run`.
//!
//! - `<name>.tern` must print exactly `<name>.out`. A folder `<name>/` with a `main.tern` is a
//!   project of its own, run from a copy.
//! - A line `# tern run: ...` at the top of a script gives its options; `--headless` is always
//!   there. With `--snapshot {out}` the picture must be `tests/golden/te-<name>.png`.
//!
//! `TE_UPDATE_GOLDEN=1` writes the expected files again.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use te_api::names::{self, Group};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// An empty folder of its own for one test.
fn scratch(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("engine-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    folder
}

/// The options of a script, as its `# tern run:` line writes them. A part in quotes is one.
fn options(source: &str) -> Vec<String> {
    let Some(line) = source.lines().find_map(|l| l.strip_prefix("# tern run:")) else {
        return Vec::new();
    };
    line.split('"')
        .enumerate()
        .flat_map(|(at, part)| {
            if at % 2 == 1 {
                vec![part.to_string()]
            } else {
                part.split_whitespace().map(str::to_string).collect()
            }
        })
        .collect()
}

fn tern(folder: &Path, data: &Path, args: &[String]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tern"));
    command.arg("run").arg("--headless");
    // A script that never quits must fail, not hang.
    if !args.iter().any(|arg| arg == "--frames") {
        command.args(["--frames", "20000"]);
    }
    command
        .args(args)
        .current_dir(folder)
        // What a script saves stays out of the user's folder.
        .env("TERN_DATA_DIR", data)
        .output()
        .expect("tern runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn succeeded(name: &str, output: &Output) -> String {
    assert!(
        output.status.success(),
        "{name} failed ({:?}):\n{}{}",
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr)
    );
    text(&output.stdout)
}

fn updating() -> bool {
    std::env::var_os("TE_UPDATE_GOLDEN").is_some()
}

fn check_output(name: &str, printed: &str) {
    let expected = repository().join(format!("tests/engine/{name}.out"));
    if updating() {
        std::fs::write(&expected, printed).expect("the expected output is written");
        return;
    }
    let wanted = std::fs::read_to_string(&expected).unwrap_or_default();
    assert_eq!(printed, wanted.replace("\r\n", "\n"), "what {name} prints");
}

fn check_picture(name: &str, snapshot: &Path) {
    let reference = repository().join(format!("tests/golden/te-{name}.png"));
    let picture = te_gfx::io::load(snapshot.join("frame.png")).expect("a snapshot");
    if updating() {
        te_gfx::io::save_png(&picture, &reference).expect("the reference is written");
        return;
    }
    if te_gfx::io::load(&reference).ok().as_ref() != Some(&picture) {
        let out = repository().join("out/golden");
        std::fs::create_dir_all(&out).expect("a folder");
        te_gfx::io::save_png(&picture, out.join(format!("te-{name}.png"))).expect("written");
        panic!(
            "te-{name} differs from the reference; see {}",
            out.display()
        );
    }
}

/// Runs `tests/engine/<name>.tern`, or the project `tests/engine/<name>/`.
fn script(name: &str) {
    let scripts = repository().join("tests/engine");
    let work = scratch(name);
    let (folder, file) = if scripts.join(name).is_dir() {
        let copy = work.join("project");
        std::fs::create_dir_all(&copy).expect("a folder");
        for entry in std::fs::read_dir(scripts.join(name)).expect("the project") {
            let entry = entry.expect("an entry");
            if entry.path().is_file() {
                std::fs::copy(entry.path(), copy.join(entry.file_name())).expect("a copy");
            }
        }
        std::fs::create_dir_all(copy.join("data")).expect("a folder");
        (copy, "main.tern".to_string())
    } else {
        (scripts, format!("{name}.tern"))
    };
    let source = std::fs::read_to_string(folder.join(&file)).expect("the script");
    let snapshot = work.join("snapshot");
    let mut args: Vec<String> = options(&source)
        .into_iter()
        .map(|arg| arg.replace("{out}", &snapshot.to_string_lossy()))
        .collect();
    let pictured = args.iter().any(|a| a == "--snapshot");
    args.push(file);
    let output = tern(&folder, &work.join("data"), &args);
    check_output(name, &succeeded(name, &output));
    if pictured {
        check_picture(name, &snapshot);
    }
}

macro_rules! scripts {
    ($($test:ident: $name:literal,)*) => {
        $(
            #[test]
            fn $test() {
                script($name);
            }
        )*
    };
}

scripts! {
    math: "math",
    wrong_calls: "demo_errors",
    immediate_mode: "immediate",
    drawing: "drawing",
    text_in_cells: "cells",
    pictures: "pictures",
    screen: "screen",
    input: "input",
    time_and_signals: "timing",
    nodes: "nodes",
    sound: "sound",
    files_and_saves: "files",
    not_built_yet: "later",
    three_dimensions: "scene3d",
    grid_maps_and_billboards: "grid",
    nodes_2d_and_physics: "nodes2d",
    platformer_with_a_tile_map: "platformer",
    options_menu: "menu",
    notes_list: "notes",
    every_widget: "widgets",
    names_copies_and_signals: "details",
    deliveries_callbacks_and_tweens: "corners",
    the_widgets_imported_on_their_own: "import_ui",
}

/// An error at a later step of a tween says where the tween was made.
#[test]
fn errors_of_a_tween_are_at_its_line() {
    let setter = "\
import te


class Limited:
    def __init__(self):
        self.level = 0

    @property
    def v(self):
        return self.level

    @v.setter
    def v(self, value):
        if value > 5:
            raise ValueError(\"too much\")
        self.level = value


def start():
    te.tween(Limited(), \"v\", 30, 0.2)


app = te.App()
start()
app.run()
";
    // Refused by the engine itself: the attribute is not a number any more.
    let changed = "\
import te


class Box:
    x = 0


app = te.App()
box = Box()
te.tween(box, \"x\", 1, 0.1)
box.x = \"gone\"
app.run()
";
    // Refused by a property of the engine.
    let frame = "\
import te

app = te.App()
sprite = app.root.add(te.Sprite(te.SpriteSheet(te.Image.new(8, 4, te.color(\"#ffffff\")), 4, 4)))
te.tween(sprite, \"frame\", 5, 0.1)
app.run()
";
    for (name, source, wanted) in [
        (
            "tween_setter",
            setter,
            "line 25, in <module>\n    app.run()\n  File \"main.tern\", line 20, in start\n    \
             te.tween(Limited(), \"v\", 30, 0.2)\n  File \"main.tern\", line 15, in v\n",
        ),
        (
            "tween_changed",
            changed,
            "line 12, in <module>\n    app.run()\n  File \"main.tern\", line 10, in <module>\n    \
             te.tween(box, \"x\", 1, 0.1)\nTypeError: te.tween: x is not a number",
        ),
        (
            "tween_frame",
            frame,
            "line 6, in <module>\n    app.run()\n  File \"main.tern\", line 5, in <module>\n    \
             te.tween(sprite, \"frame\", 5, 0.1)\nIndexError: ",
        ),
    ] {
        let work = scratch(name);
        std::fs::write(work.join("main.tern"), source).expect("the script");
        let output = tern(&work, &work.join("data"), &["main.tern".to_string()]);
        let said = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{name}: {said}");
        assert!(said.contains(wanted), "{name}: {said}");
    }
}

/// The code block that follows a heading of a document.
fn example(document: &str, heading: &str) -> String {
    let text = std::fs::read_to_string(repository().join(document)).expect("the document");
    let text = text.replace("\r\n", "\n");
    let after = text.split_once(heading).expect("the heading").1;
    let block = after.split_once("```python\n").expect("a code block").1;
    block.split_once("```").expect("its end").0.to_string()
}

/// Runs a program of a document as it is written there.
fn documented(name: &str, source: &str, args: &[&str], files: &[&str]) {
    let work = scratch(name);
    std::fs::create_dir_all(work.join("assets")).expect("a folder");
    for file in files {
        let from = repository().join("examples/assets").join(file);
        std::fs::copy(from, work.join("assets").join(file)).expect("an asset");
    }
    std::fs::write(work.join("main.tern"), source).expect("the script");
    let snapshot = work.join("snapshot");
    let mut all: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    all.extend(["--snapshot".to_string(), snapshot.display().to_string()]);
    all.push("main.tern".to_string());
    let output = tern(&work, &work.join("data"), &all);
    assert_eq!(succeeded(name, &output), "");
    check_picture(name, &snapshot);
}

#[test]
fn the_immediate_program_of_the_api() {
    let source = example("docs/API.md", "### 1.1 ");
    let args = ["--frames", "30", "--keys", "5:+right,25:-right"];
    documented("api-immediate", &source, &args, &[]);
}

#[test]
fn the_node_tree_program_of_the_api() {
    let source = example("docs/API.md", "### 1.2 ");
    let files = [
        "house.obj",
        "house.mtl",
        "house-brick.png",
        "house-door.png",
        "house-roof.png",
    ];
    documented("api-nodes", &source, &["--frames", "3"], &files);
}

#[test]
fn the_snake_of_the_language_document() {
    let source = example("docs/LANGUAGE.md", "## 12. ");
    let args = ["--frames", "100", "--keys", "20:down,40:left"];
    documented("snake", &source, &args, &[]);
}

/// Every name of the API can be reached from a script, and those that are not built yet say so.
#[test]
fn every_name_of_the_api_is_there() {
    let mut source = String::from(
        "import te\n\
         events = []\n\
         class Catch(te.Node):\n\
         \x20   def input(self, ev):\n\
         \x20       events.append(ev)\n\
         app = te.App()\n\
         app.root.add(Catch())\n\
         camera = te.Camera3D()\n\
         body = app.root.add(te.Body(te.shapes.Rect(4, 4), position=te.vec2(10, 0)))\n\
         hits = []\n\
         def cast():\n\
         \x20   hits.append(te.physics.raycast(te.vec2(0, 0), te.vec2(1, 0)))\n\
         te.after(0.02, cast)\n\
         te.after(0.05, app.quit)\n\
         app.run()\n\
         async def nothing():\n\
         \x20   pass\n\
         samples = {\n\
         \x20   'te': te, 'App': app, 'Node': te.Node(), 'vec2': te.vec2(), 'vec3': te.vec3(),\n\
         \x20   'vec4': te.vec4(), 'quat': te.quat, 'mat4': te.mat4, 'color': te.WHITE,\n\
         \x20   'rect': te.rect(0, 0, 1, 1), 'Ray': camera.screen_to_ray(0, 0), 'Event': events[0],\n\
         \x20   'Timer': te.after(1, app.quit), 'Task': te.spawn(nothing()), 'Signal': te.Signal(),\n\
         \x20   'Node3D': te.Node3D(), 'Camera3D': camera, 'MeshInstance': te.MeshInstance(),\n\
         \x20   'DirectionalLight': te.DirectionalLight(), 'PointLight': te.PointLight(),\n\
         \x20   'SpotLight': te.SpotLight(), 'AmbientLight': te.AmbientLight(),\n\
         \x20   'Billboard': te.Billboard(), 'Environment': te.Environment(), 'Mesh': te.Mesh,\n\
         \x20   'Material': te.Material(), 'GridMap': te.GridMap(['1']),\n\
         \x20   'Image': te.Image, 'Sound': te.Sound, 'Voice': te.synth.Voice('square').play(440),\n\
         \x20   'Synth': te.synth.Voice('square'), 'Bus': te.audio.bus('master'),\n\
         \x20   'Video': te.media.Video('song.ogg'),\n\
         }\n\
         nodes = {\n\
         \x20   'te': te, 'Hit': hits[0], 'Node2D': te.Node2D(), 'Sprite': te.Sprite(),\n\
         \x20   'AnimatedSprite': te.AnimatedSprite(), 'Label': te.Label(), 'TileMap': te.TileMap(),\n\
         \x20   'Camera2D': te.Camera2D(), 'Particles': te.Particles(), 'Timer': te.Timer(),\n\
         \x20   'AudioSource': te.AudioSource(), 'Area': te.Area(), 'Body': body,\n\
         }\n\
         missing = []\n\
         def has(sample, path):\n\
         \x20   for part in path:\n\
         \x20       if not hasattr(sample, part):\n\
         \x20           missing.append('.'.join(path))\n\
         \x20           return\n\
         \x20       if part != path[-1]:\n\
         \x20           sample = getattr(sample, part)\n\
         def later(name, value):\n\
         \x20   try:\n\
         \x20       value()\n\
         \x20   except NotImplementedError:\n\
         \x20       return\n\
         \x20   missing.append(name + ' does not say it is not built')\n",
    );
    for (name, group) in names::all() {
        let parts: Vec<&str> = name.split('.').collect();
        match group {
            // There is no gamepad to ask in a headless run.
            Group::Base if parts[0] == "Gamepad" => {}
            Group::Base => {
                let rest: Vec<String> = parts[1..].iter().map(|p| format!("'{p}'")).collect();
                source.push_str(&format!(
                    "has(samples['{}'], [{}])\n",
                    parts[0],
                    rest.join(", ")
                ));
            }
            Group::Scene2d | Group::Ui => {
                // Of a node, a widget (`ui.Panel.title`) or the module itself.
                let (sample, from) = match parts[0] {
                    // Every widget has these, a label too.
                    "ui" if parts[1] == "Widget" => ("te.ui.Label()".to_string(), 2),
                    "ui" => (format!("te.ui.{}()", parts[1]), 2),
                    class => (format!("nodes['{class}']"), 1),
                };
                let rest: Vec<String> = parts[from..].iter().map(|p| format!("'{p}'")).collect();
                source.push_str(&format!("has({sample}, [{}])\n", rest.join(", ")));
            }
            Group::Later => source.push_str(&format!("later('{name}', {name})\n")),
        }
    }
    source.push_str("print(missing)\n");
    let work = scratch("names");
    std::fs::write(work.join("names.tern"), source).expect("the script");
    // A sound plays without ffmpeg, as a `Video` with no pictures.
    let song =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/assets/jukebox/music.ogg");
    std::fs::copy(song, work.join("song.ogg")).expect("a sound");
    let args = ["--keys", "0:a", "names.tern"].map(str::to_string);
    let output = tern(&work, &work.join("data"), &args);
    assert_eq!(succeeded("names", &output), "[]\n");
}

/// An error of the script leaves `te.run` as it was raised, with the lines it went through.
#[test]
fn an_error_in_a_callback_is_a_traceback_and_status_1() {
    let work = scratch("traceback");
    let source = "import te\n\
                  def update(dt):\n\
                  \x20   print(te.frame)\n\
                  \x20   if te.frame == 2:\n\
                  \x20       boom()\n\
                  def boom():\n\
                  \x20   raise ValueError(\"bad thing\")\n\
                  te.run(update)\n\
                  print(\"not here\")\n";
    std::fs::write(work.join("error.tern"), source).expect("the script");
    let output = tern(&work, &work.join("data"), &["error.tern".to_string()]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "0\n1\n2\n");
    assert_eq!(
        text(&output.stderr),
        "Traceback (most recent call last):\n\
         \x20 File \"error.tern\", line 8, in <module>\n\
         \x20   te.run(update)\n\
         \x20 File \"error.tern\", line 5, in update\n\
         \x20   boom()\n\
         \x20 File \"error.tern\", line 7, in boom\n\
         \x20   raise ValueError(\"bad thing\")\n\
         ValueError: bad thing\n"
    );
}

#[test]
fn sys_exit_in_a_callback_ends_the_program_with_its_status() {
    let work = scratch("exit");
    let source = "import sys\nimport te\nte.run(lambda dt: sys.exit(3))\n";
    std::fs::write(work.join("exit.tern"), source).expect("the script");
    let output = tern(&work, &work.join("data"), &["exit.tern".to_string()]);
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    assert_eq!(text(&output.stderr), "");
}

/// A callback that does not come back is stopped by the watchdog.
#[test]
fn a_loop_without_an_end_is_stopped() {
    let work = scratch("blocked");
    let source = "import te\ndef update(dt):\n    while True:\n        pass\nte.run(update)\n";
    std::fs::write(work.join("main.tern"), source).expect("the script");
    let settings = "[debug]\nwatchdog_ms = 200\n";
    std::fs::write(work.join("tern.toml"), settings).expect("the settings");
    // With no file named, the project's main.tern runs.
    let output = tern(&work, &work.join("data"), &[]);
    let errors = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(errors.starts_with("script blocked"), "{errors}");
}

#[test]
fn a_folder_runs_its_main_script() {
    let work = scratch("folder");
    std::fs::create_dir_all(work.join("game")).expect("a folder");
    let source = "import sys\nimport te\nprint(sys.argv[1:], te.screen.cols)\n";
    std::fs::write(work.join("game/start.tern"), source).expect("the script");
    let settings = "[project]\nmain = \"start.tern\"\n[window]\nsize = [33, 9]\n";
    std::fs::write(work.join("game/tern.toml"), settings).expect("the settings");
    let args = ["game", "--frames", "x"].map(str::to_string);
    let output = tern(&work, &work.join("data"), &args);
    assert_eq!(succeeded("folder", &output), "['--frames', 'x'] 33\n");
}

/// A press is seen once by `update` and once by `draw`, with fewer, as many and more frames than
/// steps.
#[test]
fn presses_are_seen_once_in_update_and_once_in_draw() {
    for fps in [20, 60, 144] {
        let work = scratch(&format!("draw-input-{fps}"));
        let source = format!(
            "import te\n\
             seen = []\n\
             def note(where):\n\
             \x20   if te.key_pressed('enter'): seen.append(where + ' enter')\n\
             \x20   if te.mouse.pressed('left'): seen.append(where + ' click')\n\
             \x20   if te.text_input(): seen.append(where + ' ' + te.text_input())\n\
             def update(dt):\n\
             \x20   note('update')\n\
             def draw():\n\
             \x20   note('draw')\n\
             te.run(update, draw, fps={fps})\n\
             print(sorted(seen))\n"
        );
        std::fs::write(work.join("main.tern"), source).expect("the script");
        let args = [
            "--frames",
            "60",
            "--keys",
            "5:enter,20:x,30:click@3,3,40:enter",
            "main.tern",
        ]
        .map(str::to_string);
        let output = tern(&work, &work.join("data"), &args);
        assert_eq!(
            succeeded("draw-input", &output),
            "['draw click', 'draw enter', 'draw enter', 'draw x', 'update click', \
             'update enter', 'update enter', 'update x']\n",
            "fps {fps}"
        );
    }
}

/// Connecting and disconnecting takes the same time however many connections there are.
#[test]
fn a_signal_takes_many_connections() {
    let work = scratch("many-connections");
    let source = "import te\n\
        signal = te.Signal()\n\
        class Listener:\n\
        \x20   def hear(self):\n\
        \x20       pass\n\
        listeners = [Listener() for n in range(30000)]\n\
        for listener in listeners:\n\
        \x20   signal.connect(listener.hear)\n\
        for listener in listeners:\n\
        \x20   signal.disconnect(listener.hear)\n\
        print('done')\n";
    std::fs::write(work.join("main.tern"), source).expect("the script");
    let started = std::time::Instant::now();
    let output = tern(&work, &work.join("data"), &["main.tern".to_string()]);
    assert_eq!(succeeded("many-connections", &output), "done\n");
    // A second or two; looking at each connection to make the next takes many minutes.
    let took = started.elapsed();
    assert!(took.as_secs() < 90, "{took:?}");
}

/// Every program of the API document is one that Tern reads.
#[test]
fn every_code_block_of_the_api_parses() {
    let document = std::fs::read_to_string(repository().join("docs/API.md")).expect("the document");
    let document = document.replace("\r\n", "\n");
    let blocks: Vec<&str> = document
        .split("```python\n")
        .skip(1)
        .map(|rest| rest.split_once("```").expect("its end").0)
        .collect();
    assert!(blocks.len() >= 3, "{}", blocks.len());
    let work = scratch("api-blocks");
    for (at, block) in blocks.iter().enumerate() {
        let file = work.join(format!("block{at}.tern"));
        std::fs::write(&file, block).expect("the script");
        let output = Command::new(env!("CARGO_BIN_EXE_tern"))
            .arg("check")
            .arg(&file)
            .output()
            .expect("tern runs");
        assert!(
            output.status.success(),
            "block {at}:\n{}{}",
            text(&output.stdout),
            text(&output.stderr)
        );
    }
}
