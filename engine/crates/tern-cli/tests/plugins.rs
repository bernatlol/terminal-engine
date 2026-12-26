//! Native plugins end to end: a plugin written in C is built with the compiler of the system,
//! loaded by `tern run` and called, and refused when it should be.
//!
//! Without a C compiler the tests say that they are skipped; with `TE_REQUIRE_CC=1`, which
//! `scripts/check.sh` sets, they fail instead. `TERN_TEST_CC` names a compiler of the GCC or Clang
//! kind to use.

mod compiler;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use compiler::{build, can_build, repository, said};

const SUFFIX: &str = std::env::consts::DLL_SUFFIX;

fn probe() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/probe.c")
}

fn succeeds(output: &Output) -> String {
    assert!(output.status.success(), "{}", said(output));
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

/// Fails, saying `part` on standard error.
fn fails(output: &Output, part: &str) {
    assert!(!output.status.success(), "{}", said(output));
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.contains(part), "no {part:?} in: {}", said(output));
}

const DECLARED: &str = "[project]\nname = \"test\"\n\n[permissions]\nnative_plugins = true\n";

/// The folder of one test: a project with a plugin, and the user folder.
struct World(PathBuf);

impl World {
    fn new(test: &str) -> World {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("plugins-{test}"));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("game")).expect("a folder");
        let world = World(folder);
        world.write("tern.toml", DECLARED);
        world
    }

    fn game(&self) -> PathBuf {
        self.0.join("game")
    }

    fn write(&self, name: &str, contents: &str) {
        let path = self.game().join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
        std::fs::write(path, contents).expect("written");
    }

    fn plugin(&self, name: &str) -> PathBuf {
        self.game().join("plugins").join(format!("{name}{SUFFIX}"))
    }

    fn build(&self, name: &str, defines: &[&str]) {
        build(&probe(), &self.plugin(name), defines);
    }

    fn marker(&self) -> PathBuf {
        self.0.join("marker")
    }

    /// Whether a plugin was loaded since the start: its constructor writes the marker.
    fn loaded(&self) -> bool {
        self.marker().exists()
    }

    /// `tern`, or a game it built, with the user folder of the test.
    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.game())
            .env("TERN_DATA_DIR", self.0.join("data"))
            .env("TERN_TEST_MARKER", self.marker())
            .stdin(Stdio::null());
        command
    }

    fn tern(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_tern"))
            .args(args)
            .output()
            .expect("tern runs")
    }

    /// The digest that the refusal to load the plugin of `main.tern` says.
    fn digest(&self) -> String {
        let refused = self.tern(&["run", "--headless", "main.tern"]);
        fails(&refused, "PermissionError");
        String::from_utf8_lossy(&refused.stderr)
            .split("--allow plugin=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .unwrap_or_else(|| panic!("no digest in: {}", said(&refused)))
            .to_string()
    }

    /// Runs `main.tern` with the plugin whose refusal it first gets allowed.
    fn run_allowed(&self) -> Output {
        let allow = format!("plugin={}", self.digest());
        self.tern(&["run", "--headless", "--allow", &allow, "main.tern"])
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

const LOAD_PROBE: &str =
    "import te_tern\nprobe = te_tern.load_plugin(\"probe\")\nprint(\"loaded\")\n";

#[test]
fn the_example_plugin_builds_and_runs() {
    if !can_build() {
        return;
    }
    let world = World::new("example");
    let example = repository().join("examples/plugin");
    for name in ["main.tern", "tern.toml"] {
        std::fs::copy(example.join(name), world.game().join(name)).expect("copied");
    }
    build(&example.join("mathx.c"), &world.plugin("mathx"), &[]);
    let printed = succeeds(&world.run_allowed());
    assert_eq!(
        printed,
        "HELLO FROM A PLUGIN\n\
         25 primes up to 100, the last is 97\n\
         their mean is 42.4\n\
         ValueError: mathx.mean: the list is empty\n"
    );
}

#[test]
fn nothing_of_a_plugin_runs_before_the_user_allows_the_file() {
    if !can_build() {
        return;
    }
    let world = World::new("consent");
    world.build("probe", &[]);
    world.write("main.tern", LOAD_PROBE);
    // Declared, and there is nobody to ask.
    let digest = world.digest();
    assert!(!world.loaded(), "nothing was loaded to find that out");
    // A digest of another file does not allow this one.
    let other = format!("plugin={}", "a".repeat(64));
    let refused = world.tern(&["run", "--headless", "--allow", &other, "main.tern"]);
    fails(&refused, "have not said yes");
    // A digest allows nothing that the project does not declare, with or without a tern.toml.
    let allow = format!("plugin={digest}");
    for manifest in ["[permissions]\nnative_plugins = false\n", "[project]\n"] {
        world.write("tern.toml", manifest);
        let refused = world.tern(&["run", "--headless", "--allow", &allow, "main.tern"]);
        fails(&refused, "native_plugins = true");
    }
    std::fs::remove_file(world.game().join("tern.toml")).expect("removed");
    let refused = world.tern(&["run", "--headless", "--allow", &allow, "main.tern"]);
    fails(&refused, "native_plugins = true");
    assert!(!world.loaded(), "a refused plugin ran");

    world.write("tern.toml", DECLARED);
    let printed = succeeds(&world.tern(&["run", "--headless", "--allow", &allow, "main.tern"]));
    assert_eq!(printed, "loaded\n");
    assert!(world.loaded());
}

#[test]
fn a_changed_file_is_not_what_was_allowed() {
    if !can_build() {
        return;
    }
    let world = World::new("changed");
    world.build("probe", &[]);
    world.write("main.tern", LOAD_PROBE);
    let allow = format!("plugin={}", world.digest());
    let args = ["run", "--headless", "--allow", &allow, "main.tern"];
    succeeds(&world.tern(&args));
    // Bytes after the end of a library do not keep the system from loading it.
    let mut bytes = std::fs::read(world.plugin("probe")).expect("read");
    bytes.extend_from_slice(b"one more");
    std::fs::write(world.plugin("probe"), bytes).expect("written");
    std::fs::remove_file(world.marker()).expect("removed");
    fails(&world.tern(&args), "have not said yes");
    assert!(!world.loaded());
}

#[test]
fn values_go_to_a_plugin_and_come_back() {
    if !can_build() {
        return;
    }
    let world = World::new("values");
    world.build("probe", &[]);
    world.write(
        "main.tern",
        r#"import te_tern
probe = te_tern.load_plugin("probe")
again = te_tern.load_plugin("probe")
print(probe, probe.echo)
for value in [None, True, False, 0, -9223372036854775807 - 1, 9223372036854775807, 1.5,
              "", "añ\0o", [1, [2.0, "x", None], []], (1, (2,))]:
    print(repr(probe.echo(value)))
print(probe.echo(float("inf")), probe.echo())
print([probe.type_of(v) for v in [None, True, 1, 1.0, "a", [], ()]])
print(probe.count_of(), probe.count_of(1, 2, 3), probe.terminated("abc"))
print(probe.some_bytes())
# The plugin is one, however many times it is loaded.
print(probe.calls(), probe.calls(), again.calls())
print(probe.too_much_memory())

def tried(function, *args, **kwargs):
    try:
        print("no error:", function(*args, **kwargs))
    except Exception as e:
        print(f"{type(e).__name__}: {e}")

tried(probe.fail_runtime)
tried(probe.fail_value)
tried(probe.fail_type)
tried(probe.fail_oddly)
tried(probe.bad_utf8)
tried(probe.bad_type)
tried(probe.bad_null)
tried(probe.bad_length)
tried(probe.bad_loop)
tried(probe.echo, {})
tried(probe.echo, [{1}])
tried(probe.echo, print)
tried(probe.echo, value=1)
loop = []
loop.append(loop)
tried(probe.echo, loop)
tried(probe.echo, [0] * 1000001)
tried(te_tern.load_plugin, "../probe")
tried(te_tern.load_plugin, "none")
tried(te_tern.load_plugin, 3)
print("still here")
"#,
    );
    let printed = succeeds(&world.run_allowed());
    let expected = r#"<plugin probe> <plugin function probe.echo>
None
True
False
0
-9223372036854775808
9223372036854775807
1.5
''
'añ\x00o'
[1, [2.0, 'x', None], []]
[1, [2]]
inf None
[0, 1, 2, 3, 4, 6, 6]
0 3 True
[0, 1, 255]
1 2 3
True
RuntimeError: probe.fail_runtime: no luck
ValueError: probe.fail_value: not that
TypeError: probe.fail_type: not such
RuntimeError: probe.fail_oddly: the plugin's function failed
RuntimeError: probe.bad_utf8: the plugin gave a wrong result: a string that is not UTF-8
RuntimeError: probe.bad_type: the plugin gave a wrong result: a value of unknown type 1234
RuntimeError: probe.bad_null: the plugin gave a wrong result: a string or bytes with a length and no data
RuntimeError: probe.bad_length: the plugin gave a wrong result: more than a million items
RuntimeError: probe.bad_loop: the plugin gave a wrong result: lists more than 32 deep
TypeError: a plugin takes None, bool, int, float, str, and lists and tuples of them, not dict
TypeError: a plugin takes None, bool, int, float, str, and lists and tuples of them, not set
TypeError: a plugin takes None, bool, int, float, str, and lists and tuples of them, not builtin_function_or_method
TypeError: probe.echo() takes no keyword arguments
ValueError: a plugin takes lists up to 32 deep, and none that holds itself
ValueError: a plugin takes up to a million items in one call
ValueError: te_tern.load_plugin: a plugin is named with up to 64 small letters, digits and _, starting with a letter, and without a path or an ending
FileNotFoundError: te_tern.load_plugin: there is no plugins/none
TypeError: te_tern.load_plugin: name must be a str, not int
still here
"#;
    // The line about the file that is not there ends in its path, which is of this run.
    let printed: Vec<&str> = printed
        .lines()
        .map(|line| {
            line.find(&format!("plugins/none{SUFFIX}"))
                .map_or(line, |at| &line[..at + "plugins/none".len()])
        })
        .collect();
    assert_eq!(printed, expected.lines().collect::<Vec<_>>());
}

#[test]
fn a_library_that_is_no_plugin_of_this_version_is_refused() {
    if !can_build() {
        return;
    }
    let world = World::new("wrong");
    let load = |name: &str, part: &str| {
        world.write(
            "main.tern",
            &format!(
                "import te_tern\ntry:\n    te_tern.load_plugin(\"{name}\")\nexcept \
                 ImportError as e:\n    print(e)\n    raise SystemExit(3)\nprint(\"loaded\")\n"
            ),
        );
        // The refusal for want of a yes is not an ImportError: it gives the digest.
        let allow = format!("plugin={}", world.digest());
        let output = world.tern(&["run", "--headless", "--allow", &allow, "main.tern"]);
        assert_eq!(output.status.code(), Some(3), "{name}: {}", said(&output));
        let printed = String::from_utf8_lossy(&output.stdout);
        assert!(printed.contains(part), "{name}: no {part:?} in {printed}");
        assert!(printed.contains(name), "{printed}");
    };
    world.build("later", &["WRONG_ABI"]);
    load(
        "later",
        "it was built for version 2 of the plugin interface, and this tern has version 1",
    );
    world.build("plain", &["NO_INIT"]);
    load("plain", "it has no function tern_plugin_init");
    world.build("shy", &["REFUSE"]);
    load("shy", "the plugin refused to start");
    world.build("dunder", &["BAD_TABLE"]);
    load("dunder", "its table of functions is wrong");
    std::fs::write(world.plugin("text"), "this is not a library").expect("written");
    load("text", "cannot load the plugin");
}

#[test]
fn a_built_game_has_no_plugins() {
    if !can_build() {
        return;
    }
    let world = World::new("built");
    world.build("probe", &[]);
    world.write("main.tern", LOAD_PROBE);
    let allow = format!("plugin={}", world.digest());

    let built = world.tern(&["build"]);
    let listed = succeeds(&built);
    assert!(
        listed.contains(&format!(
            "plugins/probe{SUFFIX}  (a native plugin, which a built game cannot load)"
        )),
        "{listed}"
    );
    assert!(
        String::from_utf8_lossy(&built.stderr).contains("cannot load native plugins"),
        "{}",
        said(&built)
    );
    // Neither the pak nor the program, not even with the file beside it and its digest.
    let program = world
        .game()
        .join("dist")
        .join(format!("test{}", std::env::consts::EXE_SUFFIX));
    let packed = world.tern(&["run", "--headless", "--allow", &allow, "dist/test.ternpak"]);
    let alone = world
        .command(&program)
        .args(["--headless", "--allow", &allow])
        .output()
        .expect("the game runs");
    for output in [packed, alone] {
        fails(&output, "a built game cannot load native plugins");
    }
    assert!(!world.loaded());
}

#[test]
fn a_package_loads_no_plugin_of_its_own_nor_any_the_project_does_not_allow() {
    if !can_build() {
        return;
    }
    let world = World::new("package");
    world.build("probe", &[]);
    world.write(
        "packages/helper/__init__.tern",
        "import te_tern\ndef load(name):\n    return te_tern.load_plugin(name)\n",
    );
    std::fs::create_dir_all(world.game().join("packages/helper/plugins")).expect("a folder");
    std::fs::copy(
        world.plugin("probe"),
        world
            .game()
            .join(format!("packages/helper/plugins/theirs{SUFFIX}")),
    )
    .expect("copied");

    world.write("main.tern", "import helper\nhelper.load(\"theirs\")\n");
    let refused = world.tern(&["run", "--headless", "main.tern"]);
    fails(&refused, "FileNotFoundError");

    // The project's own plugin takes what it takes of the project's code.
    world.write("main.tern", "import helper\nhelper.load(\"probe\")\n");
    fails(
        &world.tern(&["run", "--headless", "main.tern"]),
        "have not said yes",
    );
    world.write("tern.toml", "[project]\nname = \"test\"\n");
    fails(
        &world.tern(&["run", "--headless", "main.tern"]),
        "native_plugins = true",
    );
    assert!(!world.loaded());
}
