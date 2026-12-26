//! `tern build`: the standalone program runs copied alone into an empty folder, reads its files from
//! inside itself, writes only in its own folder of the user's, is held to its permissions and fails
//! cleanly when damaged.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use te_pak::{Pak, Writer};

/// A folder of its own for one test. The built programs in it are large, so it is removed when the
/// test passes; what a failing one leaves can be looked at.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = PathBuf;

    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn scratch(name: &str) -> Scratch {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("build-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    Scratch(folder)
}

/// Makes the files of a project.
fn write(folder: &Path, files: &[(&str, &[u8])]) {
    for (name, contents) in files {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, contents).expect("written");
    }
}

fn said(output: &Output) -> String {
    format!(
        "exit {:?}\n{}{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Runs a program. One that was just written may be held for a moment by a process that another
/// test is starting, and then it cannot be run yet.
fn run(command: &mut Command) -> Output {
    let start = Instant::now();
    loop {
        match command.output() {
            Ok(output) => return output,
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && start.elapsed() < Duration::from_secs(60) =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("cannot run {command:?}: {e}"),
        }
    }
}

/// A command that keeps what a program saves in the work folder, and opens no terminal of its own.
fn command(program: &Path, work: &Path, current: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(current)
        .env("TERN_DATA_DIR", work.join("data"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
    command
}

fn tern(work: &Path, args: &[&str]) -> Output {
    let tern = Path::new(env!("CARGO_BIN_EXE_tern"));
    run(command(tern, work, work).args(args))
}

fn succeeds(output: &Output) -> String {
    assert!(output.status.success(), "{}", said(output));
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

/// Builds `project` and moves the standalone program, alone, into an empty folder of `work`.
fn build_alone(work: &Path, project: &Path) -> PathBuf {
    let dist = work.join("dist");
    let project = project.to_str().expect("text");
    succeeds(&tern(
        work,
        &["build", project, "--out", dist.to_str().expect("text")],
    ));
    let mut programs: Vec<PathBuf> = std::fs::read_dir(&dist)
        .expect("the output")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_none_or(|e| e != "ternpak"))
        .collect();
    assert_eq!(programs.len(), 1, "{programs:?}");
    let built = programs.remove(0);
    let alone = work.join("an empty folder, ñ");
    std::fs::create_dir_all(&alone).expect("a folder");
    let program = alone.join(built.file_name().expect("a name"));
    std::fs::rename(built, &program).expect("moved");
    program
}

/// A link to a folder. On Windows a junction, which needs no special rights. `false` where the
/// system says it made one and there is none, as under Wine: then the test has nothing to try.
fn link_folder(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).expect("a link");
    #[cfg(windows)]
    {
        // `mklink` takes no `/` between folders.
        let [target, link] = [target, link].map(|path| path.components().collect::<PathBuf>());
        let mut mklink = Command::new("cmd");
        mklink.args(["/C", "mklink", "/J"]).arg(&link).arg(&target);
        succeeds(&run(&mut mklink));
    }
    let made = std::fs::symlink_metadata(link).is_ok();
    if !made {
        eprintln!("skipped: this system makes no junctions");
    }
    made
}

/// The names of the files of a pak, without what `tern build` notes about the game.
fn packed(pak: &Path) -> Vec<String> {
    let pak = Pak::open(pak).expect("a pak");
    let files = pak.files().map(|(name, _)| name.to_string());
    files.filter(|name| name != te_pak::BUILD_INFO).collect()
}

/// The names in a folder.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("a folder")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn examples() -> Vec<PathBuf> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/tern");
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .expect("the examples")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.is_dir())
        .collect();
    found.sort();
    assert!(found.len() >= 11, "{found:?}");
    found
}

/// The last frame of a headless run, as text with its colors.
fn frame(folder: &Path) -> String {
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("a snapshot");
    read("frame.txt") + &read("frame.ans")
}

const HEADLESS: &[&str] = &[
    "--headless",
    "--size",
    "80x24",
    "--frames",
    "40",
    "--keys",
    "2:space,5:enter,10:+right,20:-right",
    "--snapshot",
    "shot",
];

#[test]
fn every_example_runs_alone_and_looks_as_it_does_under_tern_run() {
    for project in examples() {
        let name = project.file_name().expect("a name").to_string_lossy();
        let work = scratch(&format!("example-{name}"));
        let program = build_alone(&work, &project);
        let alone = program.parent().expect("a folder");

        let output = run(command(&program, &work, alone).args(HEADLESS));
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{name}: {}",
            said(&output)
        );
        // Relative to where the player was, and nothing else is left beside the program.
        let built = frame(&alone.join("shot"));
        std::fs::remove_dir_all(alone.join("shot")).expect("removed");
        assert_eq!(names(alone).len(), 1, "{name}: {:?}", names(alone));

        let under_run = work.join("run");
        std::fs::create_dir_all(&under_run).expect("a folder");
        let mut args = vec!["run"];
        args.extend(HEADLESS);
        args.push(project.to_str().expect("text"));
        let tern_program = Path::new(env!("CARGO_BIN_EXE_tern"));
        let mut plain = command(tern_program, &work, &under_run);
        plain.env("TERN_DATA_DIR", work.join("data-of-run"));
        succeeds(&run(plain.args(args)));
        assert_eq!(built, frame(&under_run.join("shot")), "{name}");

        // The pak by itself plays the same.
        let pak = std::fs::read_dir(work.join("dist"))
            .expect("the output")
            .map(|entry| entry.expect("an entry").path())
            .find(|path| path.extension().is_some_and(|e| e == "ternpak"))
            .expect("a pak");
        let from_pak = work.join("pak");
        std::fs::create_dir_all(&from_pak).expect("a folder");
        let mut args = vec!["run"];
        args.extend(HEADLESS);
        args.push(pak.to_str().expect("text"));
        let mut packed = command(tern_program, &work, &from_pak);
        // The built game saved something, which this run would otherwise go on from.
        packed.env("TERN_DATA_DIR", work.join("data-of-pak"));
        succeeds(&run(packed.args(args)));
        assert_eq!(built, frame(&from_pak.join("shot")), "{name}");
    }
}

/// A file of the examples.
fn asset(path: &str) -> Vec<u8> {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/tern");
    std::fs::read(examples.join(path)).expect("an asset of the examples")
}

const READS: &str = r#"
import os
import os.path
import sys

import helpers
import te
from levels import first

print(helpers.hello(), first.VALUE)
picture = te.Image.load("pictures/ñ one.png")
print(picture.width > 0, picture.height > 0)
sound = te.Sound.load("sounds/coin.wav")
print(te.fs.read_text("data/level.txt").strip())
print(te.fs.list("data"), te.fs.exists("data/level.txt"), te.fs.exists("data/none"))
print(os.path.isfile("data/level.txt"), os.path.isdir("data"), os.path.exists("data/none"))
print(os.path.getsize("data/level.txt"), sorted(os.listdir("data")))
with open("data/level.txt") as f:
    print(f.read().strip())
with open(os.path.join(os.path.dirname(__file__), "data", "level.txt")) as f:
    print(f.read().strip())
print(sys.argv[1:])
"#;

#[test]
fn a_built_game_reads_its_files_from_inside_itself() {
    let work = scratch("reads");
    let project = work.join("project");
    write(
        &project,
        &[
            (
                "tern.toml",
                b"[project]\nname = \"reads\"\n[permissions]\nfiles = [\"./data\"]\n",
            ),
            ("main.tern", READS.as_bytes()),
            ("helpers.tern", b"def hello():\n    return 'hello'\n"),
            ("levels/__init__.tern", b""),
            ("levels/first.tern", b"VALUE = 7\n"),
            ("data/level.txt", b"###\n"),
            ("sounds/coin.wav", &asset("breakout/assets/coin.wav")),
        ],
    );
    let picture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/tern/viewer/images");
    let picture = std::fs::read_dir(picture)
        .expect("pictures")
        .map(|entry| entry.expect("an entry").path())
        .find(|path| path.extension().is_some_and(|e| e == "png"))
        .expect("a picture");
    write(
        &project,
        &[("pictures/ñ one.png", &std::fs::read(picture).expect("read"))],
    );
    let program = build_alone(&work, &project);
    // Nothing of the project is left to be read.
    std::fs::remove_dir_all(&project).expect("removed");

    let player = work.join("player");
    write(&player, &[("mine.txt", b"")]);
    let output =
        run(command(&program, &work, &player).args(["--headless", "mine.txt", "-x", "no"]));
    let out = succeeds(&output);
    let mine = player.join("mine.txt");
    // As Python shows a path: a backslash is written twice.
    let mine = std::path::absolute(mine)
        .expect("a path")
        .display()
        .to_string()
        .replace('\\', "\\\\");
    let expected = format!(
        "hello 7\nTrue True\n###\n['level.txt'] True False\nTrue True False\n4 ['level.txt']\n\
         ###\n###\n['{mine}', '-x', 'no']\n"
    );
    assert_eq!(out, expected, "{}", said(&output));
    assert_eq!(names(program.parent().expect("a folder")).len(), 1);
}

const SCENE: &str = r#"
import te
from te import Camera3D, Mesh, MeshInstance, Sprite, vec2, vec3

app = te.App(mode="half")
app.root.add(Camera3D(position=vec3(0, 0, 3), current=True))
app.root.add(MeshInstance(Mesh.load("models/quad.obj")))
app.root.add(Sprite(te.Image.load("models/checks.png"), position=vec2(4, 4), centered=False))
app.run()
"#;

const QUAD: &str = "mtllib quad.mtl\nv -1 -1 0\nv 1 -1 0\nv 1 1 0\nv -1 1 0\nvt 0 0\nvt 1 0\n\
                    vt 1 1\nvt 0 1\nusemtl paint\nf 1/1 2/2 3/3 4/4\n";

#[test]
fn a_model_with_its_material_and_texture_comes_from_the_pak() {
    let work = scratch("model");
    let project = work.join("project");
    // A texture of two colors, made by a headless run.
    let checks = r#"
import te
image = te.Image.new(8, 8, te.color("red"))
for y in range(8):
    for x in range(8):
        if (x + y) % 2:
            image.set(x, y, te.color("yellow"))
image.save("out/checks.png")
"#;
    write(
        &project,
        &[("tern.toml", b""), ("make.tern", checks.as_bytes())],
    );
    succeeds(&tern(
        &work,
        &[
            "run",
            "--headless",
            "--allow",
            "files=project/out",
            "project/make.tern",
        ],
    ));
    let checks = std::fs::read(project.join("out/checks.png")).expect("made");
    write(
        &project,
        &[
            ("main.tern", SCENE.as_bytes()),
            ("models/quad.obj", QUAD.as_bytes()),
            (
                "models/quad.mtl",
                b"newmtl paint\nKd 1 1 1\nmap_Kd checks.png\n",
            ),
            ("models/checks.png", &checks),
        ],
    );
    let shot = [
        "--headless",
        "--size",
        "40x20",
        "--frames",
        "3",
        "--colors",
        "truecolor",
        "--snapshot",
    ];
    let mut args = vec!["run"];
    args.extend(shot);
    args.extend(["from-folder", "project"]);
    succeeds(&tern(&work, &args));

    // Without the texture it looks different, so the frame does tell whether it was loaded.
    std::fs::rename(project.join("models/quad.mtl"), work.join("quad.mtl")).expect("moved");
    let mut args = vec!["run"];
    args.extend(shot);
    args.extend(["without", "project"]);
    succeeds(&tern(&work, &args));
    std::fs::rename(work.join("quad.mtl"), project.join("models/quad.mtl")).expect("moved");
    assert_ne!(
        frame(&work.join("from-folder")),
        frame(&work.join("without"))
    );

    let program = build_alone(&work, &project);
    std::fs::remove_dir_all(&project).expect("removed");
    let mut built = command(&program, &work, &work);
    built.args(shot).arg("from-pak");
    let output = run(&mut built);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{}",
        said(&output)
    );
    assert_eq!(
        frame(&work.join("from-folder")),
        frame(&work.join("from-pak"))
    );
}

/// The folder where the game called `name` keeps its files.
fn game_folder(work: &Path, name: &str) -> PathBuf {
    let games = work.join("data/games");
    let found: Vec<String> = names(&games)
        .into_iter()
        .filter(|folder| folder.starts_with(name))
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    games.join(&found[0])
}

const WRITES: &str = r#"
import os

import helpers
import te

print(helpers.hello())
with open("data/level.txt", "a") as f:
    f.write("more\n")
te.fs.write_text("data/new.txt", "new")
os.makedirs("data/deep/er", exist_ok=True)
with open("data/deep/er/x", "w") as f:
    f.write("x")
print(te.fs.read_text("data/level.txt").split(), sorted(os.listdir("data")))
te.save("slot", te.load("slot", 0) + 1)
print("run", te.load("slot"))
for doomed in ["data/shipped.txt", "helpers.tern"]:
    try:
        os.remove(doomed)
        print("removed", doomed)
    except OSError as e:
        print("kept", doomed)
# What a game writes over its own code is not what it runs.
te.fs.write_text("helpers.tern", "raise ValueError('not this one')")
te.fs.write_text("main.tern", "raise ValueError('nor this')")
"#;

#[test]
fn what_a_built_game_writes_stays_in_its_own_folder() {
    let work = scratch("writes");
    let project = work.join("project");
    write(
        &project,
        &[
            (
                "tern.toml",
                b"[project]\nname = \"writer\"\n[permissions]\nfiles = [\".\"]\n",
            ),
            ("main.tern", WRITES.as_bytes()),
            ("helpers.tern", b"def hello():\n    return 'hello'\n"),
            ("data/level.txt", b"shipped\n"),
            ("data/shipped.txt", b"x"),
        ],
    );
    let program = build_alone(&work, &project);
    let alone = program.parent().expect("a folder");
    let player = work.join("player");
    std::fs::create_dir_all(&player).expect("a folder");
    for run_number in 1..=2 {
        let out = succeeds(&run(command(&program, &work, &player).arg("--headless")));
        let more = vec!["'more'"; run_number].join(", ");
        // The second time there is a copy of helpers.tern, which the first run wrote, to remove.
        let helpers = if run_number == 1 { "kept" } else { "removed" };
        let expected = format!(
            "hello\n['shipped', {more}] ['deep', 'level.txt', 'new.txt', 'shipped.txt']\n\
             run {run_number}\nkept data/shipped.txt\n{helpers} helpers.tern\n"
        );
        assert_eq!(out, expected);
    }
    assert_eq!(names(alone).len(), 1);
    assert_eq!(names(&player), Vec::<String>::new());
    let folder = game_folder(&work, "writer");
    assert_eq!(
        std::fs::read_to_string(folder.join("data/new.txt")).expect("written"),
        "new"
    );
    // The pak is as it was: only what was written has a copy outside it.
    assert!(!folder.join("data/shipped.txt").exists());
}

const KEEPS: &str = r#"
import os

for folder in ["data/kept", "levels", "saves", "out"]:
    with open(folder + "/new.txt", "w") as f:
        f.write(folder)
    print(sorted(os.listdir(folder)))
print(os.path.exists("saves/old.json"), os.path.exists("target"))
"#;

#[test]
fn a_built_game_can_write_into_the_empty_folders_of_its_project() {
    let work = scratch("empty-folders");
    let project = work.join("project");
    write(
        &project,
        &[
            (
                "tern.toml",
                b"[project]\nname = \"keeps\"\n[permissions]\nfiles = [\".\"]\n",
            ),
            ("main.tern", KEEPS.as_bytes()),
            // Folders that are in the repository of a project only by a hidden file.
            ("data/kept/.gitkeep", b""),
            ("saves/old.json", b"1"),
            ("out/frame.txt", b"frame"),
            ("target/x", b"x"),
        ],
    );
    std::fs::create_dir_all(project.join("levels")).expect("a folder");
    let program = build_alone(&work, &project);
    let pak = Pak::open(&work.join("dist/keeps.ternpak")).expect("a pak");
    assert!(pak.is_folder("data/kept") && pak.is_folder("saves") && !pak.is_folder("target"));
    let output = run(command(&program, &work, &work).arg("--headless"));
    assert_eq!(
        succeeds(&output),
        "['new.txt']\n['new.txt']\n['new.txt']\n['new.txt']\nFalse False\n"
    );
    // The folder that is built into is not a folder of the game, the second time either.
    for _ in 0..2 {
        succeeds(&tern(
            &work,
            &["build", "project", "--pak-only", "--out", "project/build"],
        ));
        let pak = Pak::open(&project.join("build/keeps.ternpak")).expect("a pak");
        assert!(!pak.is_folder("build"));
    }
}

const IMPORTS: &str = r#"
import shipped
import root_module

print(shipped.WHERE, root_module.WHERE)
try:
    import planted
except ImportError:
    print("not found")
"#;

#[test]
fn a_built_game_imports_only_what_is_inside_it() {
    let work = scratch("imports");
    let project = work.join("project");
    // No tern.toml, and the main script in a folder of its own.
    write(
        &project,
        &[
            ("src/main.tern", IMPORTS.as_bytes()),
            ("src/shipped.tern", b"WHERE = 'inside'\n"),
            ("root_module.tern", b"WHERE = 'inside too'\n"),
            (
                "tern.toml",
                b"[project]\nname = \"imports\"\nmain = \"src/main.tern\"\n",
            ),
        ],
    );
    let with = build_alone(&work, &project);
    std::fs::remove_file(project.join("tern.toml")).expect("removed");
    write(&project, &[("main.tern", IMPORTS.as_bytes())]);
    write(&project, &[("shipped.tern", b"WHERE = 'inside'\n")]);
    let second = work.join("second");
    std::fs::create_dir_all(&second).expect("a folder");
    let without = build_alone(&second, &project);

    for (program, work) in [(with, work.to_path_buf()), (without, second)] {
        // What someone else left around the folders of games.
        write(
            &work.join("data"),
            &[
                ("games/tern.toml", b""),
                ("games/planted.tern", b"raise ValueError('from outside')\n"),
                (
                    "games/packages/planted.tern",
                    b"raise ValueError('from outside')\n",
                ),
                ("tern.toml", b""),
                (
                    "packages/planted.tern",
                    b"raise ValueError('from outside')\n",
                ),
            ],
        );
        let output = run(command(&program, &work, &work).arg("--headless"));
        assert_eq!(succeeds(&output), "inside inside too\nnot found\n");
    }
}

const PERMISSIONS: &str = r#"
import os.path
import sys

import te

def attempt(what, do):
    try:
        print(what, do())
    except PermissionError:
        print(what, "refused")

for path in sys.argv[1:]:
    attempt("fs", lambda: te.fs.read_text(path))
    attempt("open", lambda: open(path).read())
    attempt("write", lambda: te.fs.write_text(path, "changed"))
    print("seen", os.path.exists(path))
attempt("sibling", lambda: te.fs.write_text("../escaped.txt", "x"))
attempt("own", lambda: te.fs.read_text("own.txt"))
"#;

#[test]
fn a_built_game_is_held_to_its_permissions() {
    let work = scratch("permissions");
    let secret = work.join("secret.txt");
    write(&work, &[("secret.txt", b"secret")]);
    let ask = secret.to_str().expect("text");
    let everything_refused =
        "fs refused\nopen refused\nwrite refused\nseen False\nsibling refused\nown refused\n";

    // Without a tern.toml, where `tern run` would not hold the script back at all.
    let bare = work.join("bare");
    write(
        &bare,
        &[("main.tern", PERMISSIONS.as_bytes()), ("own.txt", b"own")],
    );
    let program = build_alone(&work, &bare);
    let output = run(command(&program, &work, &work).args(["--headless", ask]));
    assert_eq!(succeeds(&output), everything_refused);

    // Places written from the project folder upwards lead nowhere in a game, and are left out
    // rather than taken to be in the user's folder.
    let climbing = work.join("climbing");
    write(
        &climbing,
        &[
            (
                "tern.toml",
                b"[project]\nname = \"climbing\"\n[permissions]\nfiles = [\"..\", \"../..\", \"./x/../..\"]\n",
            ),
            ("main.tern", PERMISSIONS.as_bytes()),
            ("own.txt", b"own"),
        ],
    );
    let second = work.join("second");
    std::fs::create_dir_all(&second).expect("a folder");
    let program = build_alone(&second, &climbing);
    let output = run(command(&program, &second, &work).args(["--headless", ask]));
    assert_eq!(succeeds(&output), everything_refused);
    let warned = String::from_utf8_lossy(&output.stderr);
    assert!(warned.contains("leads out of the game"), "{warned}");
    assert!(!second.join("data/games/escaped.txt").exists());

    // What the player allows is the player's choice, named from where the player is.
    let output = run(command(&program, &second, &work).args([
        "--headless",
        "--allow",
        "files=secret.txt",
        ask,
    ]));
    assert!(
        succeeds(&output).starts_with("fs secret\nopen secret\nwrite None\nseen True\n"),
        "{}",
        said(&output)
    );
    assert_eq!(std::fs::read_to_string(&secret).expect("there"), "changed");

    let output = run(command(&program, &second, &work).args([
        "--headless",
        "--allow",
        "read=secret.txt",
        ask,
    ]));
    assert!(
        succeeds(&output).starts_with("fs changed\nopen changed\nwrite refused\nseen True\n"),
        "{}",
        said(&output)
    );
}

#[test]
fn some_files_never_go_in_and_more_can_be_left_out() {
    let work = scratch("left-out");
    let project = work.join("project");
    write(
        &project,
        &[
            (
                "tern.toml",
                b"[project]\nname = \"left\"\n[build]\nexclude = [\"*.psd\", \"drafts/\"]\n",
            ),
            ("main.tern", b"print('in')\n"),
            ("assets/a.txt", b"a"),
            ("assets/a.psd", b"big"),
            ("assets/raw.xcf", b"raw"),
            ("drafts/idea.tern", b"this does not compile ("),
            (".git/config", b"[core]"),
            (".env", b"KEY=secret"),
            ("logs/tern.log", b"log"),
            ("out/frame.txt", b"frame"),
            ("saves/slot.json", b"1"),
            ("target/debug/x", b"x"),
            ("dist/old.ternpak", b"old"),
            ("__pycache__/a.pyc", b"py"),
            ("older.ternpak", b"old"),
        ],
    );
    write(&work, &[("outside/private.txt", b"private")]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(work.join("outside"), project.join("away")).expect("a link");
        symlink(
            work.join("outside/private.txt"),
            project.join("private.txt"),
        )
        .expect("a link");
        symlink(project.join(".env"), project.join("env.txt")).expect("a link");
        symlink(&project, project.join("assets/round")).expect("a link");
        symlink(project.join("assets/a.txt"), project.join("again.txt")).expect("a link");
    }

    // Built into the project itself, where the next build finds what this one wrote.
    for _ in 0..2 {
        let out = succeeds(&tern(&work, &["build", "project", "--exclude", "*.xcf"]));
        for listed in ["main.tern", "assets/a.txt", "Left out:", ".git/", "drafts/"] {
            assert!(out.contains(listed), "{listed}:\n{out}");
        }
    }
    let pak = Pak::open(&project.join("dist/left.ternpak")).expect("a pak");
    let files: Vec<&str> = pak.files().map(|(name, _)| name).collect();
    let mut expected = vec![".tern-build.toml"];
    if cfg!(unix) {
        expected.push("again.txt");
    }
    expected.extend(["assets/a.txt", "main.tern", "tern.toml"]);
    assert_eq!(files, expected);

    // Also when the output is the project folder itself.
    succeeds(&tern(&work, &["build", "project", "--out", "project"]));
    let out = succeeds(&tern(&work, &["build", "project", "--out", "project"]));
    assert!(out.contains("(a built game)"), "{out}");
    let pak = Pak::open(&project.join("left.ternpak")).expect("a pak");
    assert!(pak.files().all(|(name, _)| !name.starts_with("left")));
}

#[test]
fn a_build_that_cannot_work_says_why() {
    let work = scratch("cannot");
    let fails = |args: &[&str], why: &str| {
        let output = tern(&work, args);
        assert_eq!(output.status.code(), Some(1), "{}", said(&output));
        assert!(said(&output).contains(why), "{why}: {}", said(&output));
    };
    fails(&["build", "nothing-here"], "not a project folder");
    write(&work, &[("empty/notes.txt", b"")]);
    fails(&["build", "empty"], "main.tern is not among its files");
    write(&work, &[("broken/main.tern", b"def f(:\n")]);
    fails(&["build", "broken"], "does not compile");
    assert!(!work.join("broken/dist/broken.ternpak").exists());
    write(
        &work,
        &[
            ("fine/main.tern", b"print(1)\n"),
            ("notes.txt", b"not a program"),
        ],
    );
    fails(
        &["build", "fine", "--runtime", "notes.txt"],
        "is not a program",
    );
    fails(
        &["build", "fine", "--exclude", "*.tern"],
        "not among its files",
    );
    if cfg!(unix) {
        write(&work, &[("odd/main.tern", b""), ("odd/what?.txt", b"")]);
        fails(&["build", "odd"], "what?.txt cannot be packed");
        write(&work, &[("twins/main.tern", b""), ("twins/Main.tern", b"")]);
        fails(&["build", "twins"], "capital letters");
    }

    // Not one that would give a game that does not play, as an older `tern` would.
    write(
        &work,
        &[("older.exe", b"MZ a tern that knows nothing of games")],
    );
    fails(
        &["build", "fine", "--runtime", "older.exe"],
        "cannot carry a game",
    );
    assert!(!work.join("fine/dist/fine.exe").exists());
    // This program itself is one that can.
    succeeds(&tern(
        &work,
        &[
            "build",
            "fine",
            "--runtime",
            env!("CARGO_BIN_EXE_tern"),
            "--out",
            "itself",
        ],
    ));

    // A runtime of another system, or one that is itself a built game: only the runtime is taken.
    let other = concat!(
        "MZ the runtime\0tern-runtime ",
        env!("CARGO_PKG_VERSION"),
        " pak1\0"
    )
    .as_bytes();
    write(&work, &[("windows.exe", other)]);
    succeeds(&tern(
        &work,
        &["build", "fine", "--runtime", "windows.exe", "--out", "w"],
    ));
    let first = std::fs::read(work.join("w/fine.exe")).expect("made");
    assert!(first.starts_with(other));
    succeeds(&tern(
        &work,
        &["build", "fine", "--runtime", "w/fine.exe", "--out", "w2"],
    ));
    assert_eq!(
        std::fs::read(work.join("w2/fine.exe")).expect("made"),
        first
    );

    succeeds(&tern(
        &work,
        &["build", "fine", "--pak-only", "--out", "only"],
    ));
    assert_eq!(names(&work.join("only")), ["fine.ternpak"]);
}

/// A file that cannot be read for as long as this is kept, or `None` where no file can be made so,
/// as for the root of Linux.
fn held_shut(file: &Path) -> Option<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    let held = options.open(file).expect("opened");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000)).expect("shut");
    }
    let shut = std::fs::File::open(file).is_err();
    if !shut {
        eprintln!("skipped: every file can be read here");
    }
    shut.then_some(held)
}

#[test]
fn a_file_that_cannot_be_read_is_not_left_out_in_silence() {
    let work = scratch("unreadable");
    write(
        &work,
        &[
            ("project/main.tern", b"print(1)\n"),
            ("project/level.txt", b"level"),
        ],
    );
    let Some(held) = held_shut(&work.join("project/level.txt")) else {
        return;
    };
    let output = tern(&work, &["build", "project"]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert!(
        said(&output).contains("cannot read level.txt"),
        "{}",
        said(&output)
    );
    assert!(!work.join("project/dist/project.ternpak").exists());
    drop(held);
}

#[test]
fn a_damaged_game_fails_cleanly() {
    let work = scratch("damaged");
    write(
        &work,
        &[
            ("project/main.tern", b"print('played')\n"),
            ("project/data.txt", b"data"),
        ],
    );
    let program = build_alone(&work, &work.join("project"));
    let whole = std::fs::read(&program).expect("read");
    let alone = program.parent().expect("a folder");
    // A name of its own for each: Windows may still hold a program that has just run.
    let mut copies = 0;
    let mut attempt = |bytes: &[u8], args: &[&str]| {
        copies += 1;
        let ending = if cfg!(windows) { ".exe" } else { "" };
        let damaged = alone.join(format!("damaged-{copies}{ending}"));
        std::fs::copy(&program, &damaged).expect("copied");
        let mut file = std::fs::File::create(&damaged).expect("opened");
        file.write_all(bytes).expect("written");
        drop(file);
        let output = run(command(&damaged, &work, alone).args(args));
        // They are large. One that is still held is left for the end of the test.
        let _ = std::fs::remove_file(&damaged);
        output
    };
    // A download that stopped, with and without the end of the pak: never the commands of `tern`.
    for cut in [1, 30, 200] {
        let output = attempt(&whole[..whole.len() - cut], &[]);
        assert_eq!(output.status.code(), Some(2), "{cut}: {}", said(&output));
        assert!(said(&output).contains("damaged"), "{}", said(&output));
    }
    let mut holed = whole.clone();
    holed.remove(whole.len() - 100);
    let output = attempt(&holed, &["--headless"]);
    assert_eq!(output.status.code(), Some(2), "{}", said(&output));
    assert!(said(&output).contains("damaged"), "{}", said(&output));

    // Right in its shape, wrong inside.
    let mut wrong = whole.clone();
    let list = wrong
        .windows(4)
        .rposition(|w| w == b"PK\x01\x02")
        .expect("a list");
    wrong[list + 1] = b'?';
    let output = attempt(&wrong, &["--headless"]);
    assert_eq!(output.status.code(), Some(2), "{}", said(&output));
    assert!(said(&output).contains("damaged"), "{}", said(&output));
}

#[test]
fn a_hostile_pak_is_refused_and_writes_nothing() {
    let work = scratch("hostile");
    let inside = work.join("inside");
    std::fs::create_dir_all(&inside).expect("a folder");
    for name in [
        "../escaped.txt",
        "../../escaped.txt",
        "/escaped.txt",
        "a/../../escaped.txt",
    ] {
        let mut writer = Writer::new(std::io::Cursor::new(Vec::new()));
        writer.add("main.tern", b"print('ran')\n").expect("added");
        writer.add(name, b"gotcha").expect("added");
        let bytes = writer.finish().expect("made").into_inner();
        write(&inside, &[("bad.ternpak", &bytes)]);
        let tern_program = Path::new(env!("CARGO_BIN_EXE_tern"));
        let output =
            run(command(tern_program, &work, &inside).args(["run", "--headless", "bad.ternpak"]));
        assert_eq!(output.status.code(), Some(2), "{name}: {}", said(&output));
        assert!(said(&output).contains("not safe"), "{}", said(&output));
        assert_eq!(names(&work), ["inside"], "{name}");
        assert_eq!(names(&inside), ["bad.ternpak"]);
    }
    // One without the script it is to start, and one whose script is not of the pak.
    for manifest in ["", "[project]\nmain = \"../outside.tern\"\n"] {
        let mut writer = Writer::new(std::io::Cursor::new(Vec::new()));
        writer.add("tern.toml", manifest.as_bytes()).expect("added");
        let bytes = writer.finish().expect("made").into_inner();
        write(&inside, &[("empty.ternpak", &bytes)]);
        write(&work, &[("data/games/outside.tern", b"print('ran')\n")]);
        let tern_program = Path::new(env!("CARGO_BIN_EXE_tern"));
        let output =
            run(command(tern_program, &work, &inside).args(["run", "--headless", "empty.ternpak"]));
        assert_eq!(output.status.code(), Some(2), "{}", said(&output));
        assert!(said(&output).contains("in the game"), "{}", said(&output));
    }
    // What a stranger's pak names does not tell the terminal what to do.
    let mut writer = Writer::new(std::io::Cursor::new(Vec::new()));
    let manifest = b"[project]\nmain = \"\\u001b]0;owned\\u0007.tern\"\n";
    writer.add("tern.toml", manifest).expect("added");
    let bytes = writer.finish().expect("made").into_inner();
    write(&inside, &[("loud.ternpak", &bytes)]);
    let output = tern(&work, &["run", "inside/loud.ternpak"]);
    let heard = said(&output);
    assert!(heard.contains("]0;owned.tern in the game"), "{heard}");
    assert!(!heard.contains(['\u{1b}', '\u{7}']), "{heard:?}");
    // Nor what a stranger's folder names, to run it or to build it.
    write(&work, &[("folder/tern.toml", manifest)]);
    for command in ["run", "build"] {
        let output = tern(&work, &[command, "folder"]);
        let heard = said(&output);
        assert!(heard.contains("]0;owned.tern"), "{command}: {heard}");
        assert!(!heard.contains(['\u{1b}', '\u{7}']), "{command}: {heard:?}");
    }
}

#[test]
fn a_failing_game_says_so_and_keeps_it_in_its_log() {
    let work = scratch("failing");
    write(
        &work,
        &[
            ("project/tern.toml", b"[project]\nname = \"failing\"\n"),
            ("project/main.tern", b"import other\n\nother.boom()\n"),
            (
                "project/other.tern",
                b"def boom():\n    raise ValueError('it broke')\n",
            ),
        ],
    );
    let program = build_alone(&work, &work.join("project"));
    let output = run(command(&program, &work, &work)
        .arg("--headless")
        .stdin(Stdio::null()));
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    let error = String::from_utf8_lossy(&output.stderr);
    for told in [
        "ValueError: it broke",
        "other.tern",
        "line 2",
        "raise ValueError",
    ] {
        assert!(error.contains(told), "{told}: {error}");
    }
    let log = game_folder(&work, "failing").join("logs/tern.log");
    let log = std::fs::read_to_string(log).expect("a log");
    assert!(log.contains("ValueError: it broke"), "{log}");

    // The error screen shows the lines of the source, which it reads from the pak.
    write(
        &work,
        &[(
            "project/main.tern",
            b"import te
import other

def update(dt):
    other.boom()

te.run(update)
",
        )],
    );
    let second = work.join("second");
    std::fs::create_dir_all(&second).expect("a folder");
    let program = build_alone(&second, &work.join("project"));
    let output = run(command(&program, &second, &second).args([
        "--headless",
        "--frames",
        "3",
        "--overlay-on-error",
        "--snapshot",
        "shot",
    ]));
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    let screen = std::fs::read_to_string(second.join("shot/frame.txt")).expect("a snapshot");
    for shown in [
        "ValueError: it broke",
        "raise ValueError('it broke')",
        "other.tern:2",
    ] {
        assert!(screen.contains(shown), "{shown}:\n{screen}");
    }
}

#[test]
fn a_link_does_not_bring_in_what_is_left_out() {
    let work = scratch("links");
    let project = work.join("project");
    write(
        &project,
        &[
            (
                "tern.toml",
                // Capital letters do not matter in what is left out.
                b"[project]\nname = \"links\"\n[build]\nexclude = [\"Private/\", \"stuff/secret/\"]\n",
            ),
            ("main.tern", b"print(1)\n"),
            ("private/keys.txt", b"secret"),
            ("stuff/secret/deep.txt", b"secret"),
            ("stuff/fine.txt", b"fine"),
        ],
    );
    if !link_folder(&project.join("private"), &project.join("alias")) {
        return;
    }
    link_folder(&project.join("stuff"), &project.join("other"));
    // A link that goes through a link.
    link_folder(&project.join("other/secret"), &project.join("twice"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(project.join("private/keys.txt"), project.join("one.txt")).expect("a link");
        symlink(
            project.join("other/secret/deep.txt"),
            project.join("two.txt"),
        )
        .expect("a link");
    }

    let out = succeeds(&tern(&work, &["build", "project"]));
    assert_eq!(
        packed(&project.join("dist/links.ternpak")),
        ["main.tern", "other/fine.txt", "stuff/fine.txt", "tern.toml"],
        "{out}"
    );
    for told in ["alias/", "other/secret/", "twice/"] {
        let line = format!("{told}  (a link to something left out)");
        assert!(out.contains(&line), "{line}:\n{out}");
    }
}

#[test]
fn what_looks_private_stays_out() {
    let work = scratch("private");
    let project = work.join("project");
    let key: &[u8] = b"-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\n";
    write(
        &project,
        &[
            ("tern.toml", b"[project]\nname = \"private\"\n"),
            ("main.tern", b"print(1)\n"),
            ("id_rsa", b"x"),
            ("certs/store.p12", b"x"),
            ("certs/server.pem", key),
            ("certs/server.key", key),
            ("certs/deploy", key),
            (
                "certs/public.pem",
                b"-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----\n",
            ),
            ("levels/door.key", b"opens the red door"),
            ("venv/lib/a.py", b"x"),
            ("tools/env/pyvenv.cfg", b"home = /usr/bin"),
            ("tools/env/lib/a.py", b"x"),
            ("node_modules/left/index.js", b"x"),
            ("Saves/slot.json", b"1"),
            ("Logs/tern.log", b"log"),
            ("Dist/old.txt", b"old"),
        ],
    );
    let out = succeeds(&tern(
        &work,
        &["build", "project", "--pak-only", "--out", "built"],
    ));
    assert_eq!(
        packed(&work.join("built/private.ternpak")),
        [
            "certs/public.pem",
            "levels/door.key",
            "main.tern",
            "tern.toml"
        ],
        "{out}"
    );
    for told in [
        "certs/server.pem  (a private key)",
        "certs/deploy  (a private key)",
        "id_rsa  (a private key)",
        "tools/env/  (a Python environment)",
        "venv/  (a Python environment)",
        "node_modules/  (packages of Node.js)",
        "Saves/  (saved games)",
        "Logs/  (logs)",
    ] {
        assert!(out.contains(told), "{told}:\n{out}");
    }
}

#[test]
fn a_build_writes_over_nothing_but_an_earlier_build() {
    let work = scratch("over");
    let project = work.join("project");
    let refused = |args: &[&str], why: &str| {
        let output = tern(&work, args);
        assert_eq!(output.status.code(), Some(1), "{}", said(&output));
        assert!(said(&output).contains(why), "{why}: {}", said(&output));
    };
    let windows = if cfg!(windows) { ".exe" } else { "" };
    let program = format!("fine{windows}");
    let not_built = "not something tern build wrote";
    write(
        &project,
        &[
            ("tern.toml", b"[project]\nname = \"fine\"\n"),
            ("main.tern", b"print(1)\n"),
            (&program, b"my notes"),
        ],
    );
    let in_place = ["build", "project", "--out", "project"];
    refused(&in_place, not_built);
    let read = |name: &str| std::fs::read(project.join(name)).expect("there");
    assert_eq!(read(&program), b"my notes");
    assert!(!project.join("fine.ternpak").exists());

    // A zip of the author's own, under the name of the pak.
    std::fs::remove_file(project.join(&program)).expect("removed");
    let mut own = Writer::new(std::io::Cursor::new(Vec::new()));
    own.add("backup.txt", b"backup").expect("added");
    let own = own.finish().expect("made").into_inner();
    write(&project, &[("fine.ternpak", &own)]);
    refused(&in_place, not_built);
    assert_eq!(read("fine.ternpak"), own);

    // What an earlier build wrote is written again.
    std::fs::remove_file(project.join("fine.ternpak")).expect("removed");
    succeeds(&tern(&work, &in_place));
    succeeds(&tern(&work, &in_place));
}

#[test]
fn the_folder_to_build_into_holds_nothing_of_the_game() {
    let work = scratch("into");
    let project = work.join("project");
    write(
        &project,
        &[
            ("tern.toml", b"[project]\nname = \"into\"\n"),
            ("main.tern", b"print(1)\n"),
            ("assets/a.txt", b"a"),
        ],
    );
    let mut outs = vec!["project/assets"];
    if link_folder(&project.join("assets"), &project.join("shortcut")) {
        outs.push("project/shortcut");
    }
    for out in outs {
        let output = tern(&work, &["build", "project", "--out", out]);
        assert_eq!(output.status.code(), Some(1), "{}", said(&output));
        assert!(
            said(&output).contains("is in the folder to build into"),
            "{}",
            said(&output)
        );
        assert_eq!(names(&project.join("assets")), ["a.txt"]);
    }
    // A folder of its own inside the project, and one above it.
    for out in ["project/build", "project/build", "."] {
        succeeds(&tern(
            &work,
            &["build", "project", "--pak-only", "--out", out],
        ));
    }
    let mut expected = vec!["assets/a.txt", "main.tern", "tern.toml"];
    if project.join("shortcut").exists() {
        expected.insert(2, "shortcut/a.txt");
    }
    assert_eq!(packed(&work.join("into.ternpak")), expected);
}

#[test]
fn a_dist_that_is_a_link_does_not_lead_the_build_outside() {
    let work = scratch("dist-link");
    let project = work.join("project");
    write(&project, &[("main.tern", b"print(1)\n")]);
    let elsewhere = work.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("a folder");
    if !link_folder(&elsewhere, &project.join("dist")) {
        return;
    }
    let output = tern(&work, &["build", "project"]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert!(
        said(&output).contains("leads outside the project"),
        "{}",
        said(&output)
    );
    assert_eq!(names(&elsewhere), Vec::<String>::new());
    // Named on the command line, it is the choice of who builds.
    succeeds(&tern(
        &work,
        &["build", "project", "--pak-only", "--out", "project/dist"],
    ));
    assert_eq!(names(&elsewhere), ["project.ternpak"]);
}

#[test]
fn games_of_one_name_are_told_apart_by_their_id() {
    const COUNTS: &str = "import te\nn = te.load('n', 0) + 1\nte.save('n', n)\nprint(n)\n";
    let work = scratch("ids");
    // Builds the game `notes` with this id in a folder of its own and plays it once.
    let play = |folder: &str, id: Option<&str>| -> (String, String) {
        let mut manifest = String::from("[project]\nname = \"notes\"\n");
        if let Some(id) = id {
            manifest.push_str(&format!("id = \"{id}\"\n"));
        }
        let project = work.join(folder);
        write(
            &project,
            &[
                ("tern.toml", manifest.as_bytes()),
                ("main.tern", COUNTS.as_bytes()),
            ],
        );
        let output = tern(&work, &["build", folder, "--pak-only"]);
        succeeds(&output);
        let warned = String::from_utf8_lossy(&output.stderr).into_owned();
        let pak = format!("{folder}/dist/notes.ternpak");
        let played = succeeds(&tern(&work, &["run", "--headless", &pak]));
        (played, warned)
    };
    let (played, warned) = play("first", Some("aaaa"));
    assert_eq!((played.as_str(), warned.as_str()), ("1\n", ""));
    // Another game of the same name starts with nothing.
    assert_eq!(play("second", Some("bbbb")).0, "1\n");
    // A new version of the first, built somewhere else, goes on.
    assert_eq!(play("moved/first", Some("aaaa")).0, "2\n");

    // Without an id it is the name that counts, and the build says so and what to add.
    let (played, warned) = play("plain", None);
    assert_eq!(played, "1\n");
    let line = warned
        .lines()
        .find_map(|line| line.trim().strip_prefix("id = \""))
        .unwrap_or_else(|| panic!("no line to add: {warned}"));
    let id = line.strip_suffix('"').expect("quoted");
    assert!(
        id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()),
        "{id}"
    );
    assert_eq!(play("plain-too", None).0, "2\n");
}

/// A double click in a file manager of Linux gives a program no terminal: the game opens one.
#[cfg(target_os = "linux")]
#[test]
fn a_game_started_without_a_terminal_opens_one() {
    use std::os::unix::fs::PermissionsExt;

    let work = scratch("terminal");
    write(&work, &[("project/main.tern", b"print('played')\n")]);
    let program = build_alone(&work, &work.join("project"));
    let bin = work.join("bin");
    let asked = work.join("asked");
    let script = format!(
        "#!/bin/sh\necho \"$TERN_GAME_TERMINAL $*\" > '{0}.part'\n/bin/mv '{0}.part' '{0}'\n",
        asked.display()
    );
    write(&bin, &[("x-terminal-emulator", script.as_bytes())]);
    std::fs::set_permissions(
        bin.join("x-terminal-emulator"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("made runnable");

    let output = run(command(&program, &work, &work)
        .args(["level", "two"])
        .env("DISPLAY", ":0")
        .env("PATH", &bin)
        .stdin(Stdio::null()));
    assert!(
        output.status.success() && output.stdout.is_empty(),
        "{}",
        said(&output)
    );
    let start = Instant::now();
    while !asked.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no terminal was asked for"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let asked = std::fs::read_to_string(&asked).expect("read");
    assert_eq!(asked, format!("1 -e {} level two\n", program.display()));

    // Output that was sent to a file stays there, without input too.
    let log = work.join("output.txt");
    let file = std::fs::File::create(&log).expect("a file");
    succeeds(&run(command(&program, &work, &work)
        .env("DISPLAY", ":0")
        .env("PATH", &bin)
        .stdin(Stdio::null())
        .stdout(file)));
    assert_eq!(std::fs::read_to_string(&log).expect("read"), "played\n");

    // A desktop may send what all it starts says, errors too, to its log, which has lines
    // already: a double click there still opens a terminal.
    let asked = work.join("asked");
    std::fs::remove_file(&asked).expect("removed");
    let log = work.join("session-errors");
    std::fs::write(&log, "the session started\n").expect("written");
    let file = std::fs::File::options()
        .append(true)
        .open(&log)
        .expect("opened");
    let mut clicked = command(&program, &work, &work);
    clicked
        .env("DISPLAY", ":0")
        .env("PATH", &bin)
        .stdin(Stdio::null())
        .stdout(file.try_clone().expect("shared"))
        .stderr(file);
    let status = clicked.status().expect("run");
    assert!(status.success());
    let start = Instant::now();
    while !asked.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no terminal was asked for"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    // With input from a pipe, a script is running it: it plays where it is.
    let output = run(command(&program, &work, &work)
        .env("DISPLAY", ":0")
        .env("PATH", &bin)
        .stdin(Stdio::piped()));
    assert_eq!(succeeds(&output), "played\n");
}
