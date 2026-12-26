//! Hot reload of a running program: its files are rewritten between two frames, and what it
//! prints and draws afterwards is checked. Every test runs twice, the second time with the garbage
//! collector at every chance.

use std::cell::RefCell;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use te_api::config::CliOptions;
use te_api::session::{HookActions, RunHooks};
use te_api::{Backend, Event, Key, KeyEvent};
use te_term::{CellGrid, HeadlessBackend};
use tern_bind::{RunRequest, run_script_with};
use tern_lang::{SCRIPT_STACK_SIZE, Vm};

/// The folder of a test's program.
#[derive(Clone)]
struct Folder(PathBuf);

impl Folder {
    fn write(&self, file: &str, text: &str) -> PathBuf {
        let path = self.0.join(file);
        // Written at once, so that a half file is never read.
        let partial = self.0.join(format!("{file}.partial"));
        std::fs::write(&partial, text).expect("the file is written");
        std::fs::rename(&partial, &path).expect("the file is put in place");
        path
    }

    /// Saves a file and says so.
    fn save(&self, file: &str, text: &str) -> HookActions {
        HookActions {
            changed: vec![self.write(file, text)],
            ..HookActions::default()
        }
    }
}

/// What a test does after each frame.
type Hook = Box<dyn FnMut(u64, &CellGrid, &Folder) -> HookActions>;

struct Hooks {
    hook: Hook,
    folder: Folder,
}

impl RunHooks for Hooks {
    fn after_frame(&mut self, frame: u64, grid: &CellGrid) -> HookActions {
        (self.hook)(frame, grid, &self.folder)
    }
}

#[derive(Clone, Default)]
struct Output(Rc<RefCell<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How a test runs its program.
#[derive(Clone, Copy)]
struct Run {
    /// Headless, for this many frames; `None` on a terminal of the test's own, until the hook
    /// quits.
    frames: Option<u64>,
    reload: bool,
}

const fn headless(frames: u64) -> Run {
    Run {
        frames: Some(frames),
        reload: true,
    }
}

const ON_TERMINAL: Run = Run {
    frames: None,
    reload: true,
};

fn text(grid: &CellGrid) -> String {
    te_gfx::raster::to_text(grid)
}

/// The words on the screen with one space between them, so that where a long line wraps, which
/// depends on how long the path of the folder is, makes no difference.
fn words(grid: &CellGrid) -> String {
    text(grid).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Runs `main.tern` of `files` and gives what it printed. `make_hook` is called for each run.
fn play(
    name: &'static str,
    files: &'static [(&'static str, &'static str)],
    run: Run,
    make_hook: fn() -> Hook,
    check: fn(&str, &Folder),
) {
    for stress in [false, true] {
        let thread = std::thread::Builder::new()
            .stack_size(SCRIPT_STACK_SIZE)
            .spawn(move || {
                let dir =
                    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("reload-{name}-{stress}"));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).expect("a folder");
                let folder = Folder(dir.clone());
                for (file, source) in files {
                    folder.write(
                        file,
                        &source.replace("{dir}", &dir.display().to_string().replace('\\', "/")),
                    );
                }
                let output = Output::default();
                let request = RunRequest {
                    script: dir.join("main.tern"),
                    argv: vec!["main.tern".to_string()],
                    options: CliOptions {
                        headless: run.frames.is_some(),
                        frames: run.frames,
                        seed: Some(0),
                        reload: run.reload,
                        audio: false,
                        dev_keys: true,
                        size: run.frames.map(|_| (60, 20)),
                        ..CliOptions::default()
                    },
                    machine: Box::new(move |out, folder| {
                        let mut vm = Vm::new(out);
                        vm.set_import_roots(Some(folder), None);
                        vm.set_gc_stress(stress);
                        vm
                    }),
                    ctrl_c: Rc::new(|| false),
                    stdout: Box::new(output.clone()),
                    on_window: Box::new(|| {}),
                };
                let hooks = Hooks {
                    hook: make_hook(),
                    folder: folder.clone(),
                };
                let code = run_script_with(request, |launch| {
                    launch.data_dir = None;
                    launch.hooks = Some(Box::new(hooks));
                    if run.frames.is_none() {
                        launch.open_terminal = Box::new(|| {
                            let backend: Box<dyn Backend> = Box::new(HeadlessBackend::new(60, 20));
                            Ok((backend, te_api::screen::headless_caps()))
                        });
                    }
                });
                let printed = String::from_utf8_lossy(&output.0.borrow()).into_owned();
                assert_eq!(code, 0, "gc_stress {stress}, printed:\n{printed}");
                check(&printed, &folder);
            })
            .expect("a thread");
        if let Err(panic) = thread.join() {
            std::panic::resume_unwind(panic);
        }
    }
}

/// A hook that saves `main.tern` with another text after each of the frames given.
macro_rules! edits {
    ($(($frame:expr, $file:expr, $text:expr)),+) => {
        || -> Hook {
            Box::new(|frame, _, folder| {
                $(if frame == $frame {
                    return folder.save($file, $text);
                })+
                HookActions::default()
            })
        }
    };
}

fn lines(printed: &str) -> Vec<&str> {
    printed.lines().collect()
}

// ----- Globals, functions and classes -----

#[test]
fn an_edited_global_is_taken_and_the_others_are_kept() {
    const V1: &str = "\
import te
SPEED = 1
score = 0
names = ['a']
__seen = []
def update(dt):
    global score
    score += SPEED
    names.append('b')
    __seen.append(1)
    print(te.frame, score, SPEED, len(names), len(__seen))
te.run(update)
";
    const V2: &str = "\
import te
SPEED = 10
score = 0
names = ['a']
__seen = []
added = 'new'
def update(dt):
    global score
    score += SPEED
    names.append('b')
    __seen.append(1)
    print(te.frame, score, SPEED, len(names), len(__seen), added)
te.run(update)
";
    play(
        "globals",
        &[("main.tern", V1)],
        headless(5),
        edits!((2, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "0 1 1 2 1",
                    "1 2 1 3 2",
                    "2 3 1 4 3",
                    "3 13 10 5 4 new",
                    "4 23 10 6 5 new"
                ]
            );
        },
    );
}

#[test]
fn a_method_is_patched_and_instances_get_new_fields() {
    const V1: &str = "\
import te
class Player:
    kind = 'first'
    def __init__(self):
        self.x = 0
    def move(self):
        self.x += 1
player = Player()
handler = player.move
def update(dt):
    handler()
    print(player.x, player.kind)
te.run(update)
";
    const V2: &str = "\
import te
class Player:
    kind = 'second'
    def __init__(self):
        self.x = 0
        self.step = 100
    def move(self):
        self.x += self.step
player = Player()
handler = player.move
def update(dt):
    handler()
    print(player.x, player.kind)
te.run(update)
";
    play(
        "method",
        &[("main.tern", V1)],
        headless(4),
        edits!((1, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                ["1 first", "2 first", "102 second", "202 second"]
            );
        },
    );
}

#[test]
fn an_update_inside_main_keeps_its_state() {
    const V1: &str = "\
import te
def main():
    count = 0
    step = 1
    def bump():
        nonlocal count
        count += step
    def update(dt):
        bump()
        print(count)
    te.run(update)
main()
";
    // The body of a helper.
    const V2: &str = "\
import te
def main():
    count = 0
    step = 1
    def bump():
        nonlocal count
        count += step * 10
    def update(dt):
        bump()
        print(count)
    te.run(update)
main()
";
    // A variable of main, and a helper that was not there.
    const V3: &str = "\
import te
def main():
    count = 0
    step = 2
    def bump():
        nonlocal count
        count += step * 10
    def show():
        print('count', count)
    def update(dt):
        bump()
        show()
    te.run(update)
main()
";
    play(
        "inside_main",
        &[("main.tern", V1)],
        headless(7),
        edits!((2, "main.tern", V2), (4, "main.tern", V3)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                ["1", "2", "3", "13", "23", "count 43", "count 63"]
            );
        },
    );
}

#[test]
fn a_game_object_made_of_methods_keeps_its_state() {
    const V1: &str = "\
import te
def main():
    class Game:
        def __init__(self):
            self.ticks = 0
        def update(self, dt):
            self.ticks += 1
            print(self.ticks)
    game = Game()
    te.run(game.update)
main()
";
    const V2: &str = "\
import te
def main():
    class Game:
        def __init__(self):
            self.ticks = 0
        def update(self, dt):
            self.ticks += 1
            print('tick', self.ticks)
    game = Game()
    te.run(game.update)
main()
";
    play(
        "bound",
        &[("main.tern", V1)],
        headless(4),
        edits!((1, "main.tern", V2)),
        |printed, _| assert_eq!(lines(printed), ["1", "2", "tick 3", "tick 4"]),
    );
}

#[test]
fn an_imported_module_is_applied_and_the_state_stays() {
    const MAIN: &str = "\
import te
import rules
from rules import Ball
ball = Ball()
score = 0
def update(dt):
    global score
    score += rules.points()
    ball.roll()
    print(score, ball.x, rules.NAME)
te.run(update)
";
    const RULES: &str = "\
NAME = 'one'
def points():
    return 1
class Ball:
    def __init__(self):
        self.x = 0
    def roll(self):
        self.x += 1
";
    const RULES_2: &str = "\
NAME = 'two'
def points():
    return 10
class Ball:
    def __init__(self):
        self.x = 0
    def roll(self):
        self.x += 100
";
    play(
        "module",
        &[("main.tern", MAIN), ("rules.tern", RULES)],
        headless(4),
        edits!((1, "rules.tern", RULES_2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                ["1 1 one", "2 2 one", "12 102 two", "22 202 two"]
            );
        },
    );
}

#[test]
fn random_levels_come_out_the_same_and_nothing_is_written_twice() {
    const V1: &str = "\
import random
import te
level = [random.randint(0, 999) for _ in range(4)]
with open('{dir}/runs.txt', 'a') as log:
    log.write('run;')
def update(dt):
    print(level, random.randint(0, 999))
te.run(update)
";
    const V2: &str = "\
import random
import te
level = [random.randint(0, 999) for _ in range(4)]
with open('{dir}/runs.txt', 'a') as log:
    log.write('run;')
def update(dt):
    print(level, 'then', random.randint(0, 999))
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            1 => folder.save(
                "main.tern",
                &V2.replace("{dir}", &folder.0.display().to_string().replace('\\', "/")),
            ),
            _ => HookActions::default(),
        })
    }
    play(
        "random",
        &[("main.tern", V1)],
        headless(4),
        hook,
        |printed, folder| {
            let lines = lines(printed);
            assert_eq!(lines.len(), 4, "{printed}");
            let level = |line: &str| line.split(']').next().unwrap_or_default().to_string();
            assert!(
                lines.iter().all(|l| level(l) == level(lines[0])),
                "{printed}"
            );
            // The game's own sequence goes on: the number after the reload is a new one.
            let drawn = |line: &str| line.rsplit(' ').next().unwrap_or_default().to_string();
            assert_ne!(drawn(lines[2]), drawn(lines[0]), "{printed}");
            assert!(lines[2].contains("then"), "{printed}");
            let runs = std::fs::read_to_string(folder.0.join("runs.txt")).expect("the file");
            assert_eq!(runs, "run;");
        },
    );
}

#[test]
fn no_reload_means_none() {
    const V1: &str = "\
import te
def update(dt):
    print('one')
te.run(update)
";
    const V2: &str = "\
import te
def update(dt):
    print('two')
te.run(update)
";
    play(
        "disabled",
        &[("main.tern", V1)],
        Run {
            frames: Some(3),
            reload: false,
        },
        edits!((0, "main.tern", V2)),
        |printed, _| assert_eq!(lines(printed), ["one", "one", "one"]),
    );
}

// ----- Registrations -----

#[test]
fn a_changed_binding_applies() {
    const V1: &str = "\
import te
te.bind('go', 'a')
def update(dt):
    print(te.frame, te.action_down('go'))
te.run(update)
";
    const V2: &str = "\
import te
te.bind('go', 'b')
def update(dt):
    print(te.frame, te.action_down('go'))
te.run(update)
";
    fn hook() -> Hook {
        let press = |key| Event::Key(KeyEvent::press(Key::Char(key)));
        let release = |key| Event::Key(KeyEvent::release(Key::Char(key)));
        Box::new(move |frame, _, folder| {
            let events = |events| HookActions {
                events,
                ..HookActions::default()
            };
            match frame {
                0 => events(vec![press('a')]),
                1 => {
                    let mut actions = folder.save("main.tern", V2);
                    actions.events = vec![release('a')];
                    actions
                }
                2 => events(vec![press('a')]),
                3 => events(vec![release('a'), press('b')]),
                _ => HookActions::default(),
            }
        })
    }
    play(
        "binding",
        &[("main.tern", V1)],
        headless(5),
        hook,
        |printed, _| {
            assert_eq!(
                lines(printed),
                ["0 False", "1 True", "2 False", "3 False", "4 True"]
            );
        },
    );
}

#[test]
fn connections_are_added_and_taken_away() {
    const V1: &str = "\
import te
hit = te.Signal()
def one():
    print('one')
hit.connect(one)
def update(dt):
    hit.emit()
    print('-')
te.run(update)
";
    const V2: &str = "\
import te
hit = te.Signal()
def one():
    print('one')
def two():
    print('two')
hit.connect(one)
hit.connect(two)
def update(dt):
    hit.emit()
    print('-')
te.run(update)
";
    const V3: &str = "\
import te
hit = te.Signal()
def two():
    print('TWO')
hit.connect(two)
def update(dt):
    hit.emit()
    print('-')
te.run(update)
";
    play(
        "connections",
        &[("main.tern", V1)],
        headless(3),
        edits!((0, "main.tern", V2), (1, "main.tern", V3)),
        |printed, _| {
            assert_eq!(lines(printed), ["one", "-", "one", "two", "-", "TWO", "-"]);
        },
    );
}

#[test]
fn a_node_signal_is_connected_and_a_lambda_takes_the_new_code() {
    const V1: &str = "\
import te
app = te.App()
clock = app.root.add(te.Timer(wait_time=2 / 60))
clock.start()
def main():
    fired = 0
    def on_time():
        nonlocal fired
        fired += 1
        print('fired', fired)
    clock.timeout.connect(on_time)
main()
clock.timeout.connect(lambda: print('first'))
app.run()
";
    const V2: &str = "\
import te
app = te.App()
clock = app.root.add(te.Timer(wait_time=2 / 60))
clock.start()
def main():
    fired = 0
    def on_time():
        nonlocal fired
        fired += 1
        print('now', fired)
    clock.timeout.connect(on_time)
main()
clock.timeout.connect(lambda: print('second'))
app.run()
";
    play(
        "node_signal",
        &[("main.tern", V1)],
        headless(6),
        edits!((2, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                ["fired 1", "first", "now 2", "second", "now 3", "second"]
            );
        },
    );
}

#[test]
fn timers_keep_their_time_and_tasks_restart_when_edited() {
    const V1: &str = "\
import te
def tick():
    print('tick', te.frame)
def once():
    print('once', te.frame)
te.every(3 / 60, tick)
te.after(1 / 60, once)
async def patrol():
    n = 0
    while True:
        n += 1
        print('patrol', n)
        await te.wait(4 / 60)
async def guard():
    n = 0
    while True:
        n += 1
        print('guard', n)
        await te.wait(4 / 60)
te.spawn(patrol())
te.spawn(guard())
def update(dt):
    pass
te.run(update)
";
    // `guard` is edited, `tick` only in its body, and the rest not at all.
    const V2: &str = "\
import te
def tick():
    print('tock', te.frame)
def once():
    print('once', te.frame)
te.every(3 / 60, tick)
te.after(1 / 60, once)
async def patrol():
    n = 0
    while True:
        n += 1
        print('patrol', n)
        await te.wait(4 / 60)
async def guard():
    n = 100
    while True:
        n += 1
        print('guard', n)
        await te.wait(4 / 60)
te.spawn(patrol())
te.spawn(guard())
def update(dt):
    pass
te.run(update)
";
    play(
        "timers",
        &[("main.tern", V1)],
        headless(11),
        edits!((3, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "once 0",
                    "patrol 1",
                    "guard 1",
                    "tick 2",
                    "patrol 2",
                    "guard 101",
                    "tock 5",
                    "tock 8",
                    "patrol 3",
                    "guard 102",
                ]
            );
        },
    );
}

// ----- Nodes -----

#[test]
fn an_edited_color_and_position_apply_and_what_the_game_moved_stays() {
    const V1: &str = "\
import te
from te import color, vec3
app = te.App()
world = app.root
box = world.add(te.MeshInstance(te.Mesh.cube(1), te.Material(color=color('red')),
                                name='box', position=vec3(1, 0, 0)))
box.rotation.y = 1
class Watch(te.Node):
    def __init__(self):
        super().__init__()
        self.speed = 1
        self.seen = 0
    def update(self, dt):
        box.rotation.y += self.speed
        box.scale.x += 1
        self.seen += 1
        print(box.material.color.r, box.position.x, box.rotation.y, box.scale.x, self.seen)
world.add(Watch())
app.run()
";
    const V2: &str = "\
import te
from te import color, vec3
app = te.App()
world = app.root
box = world.add(te.MeshInstance(te.Mesh.cube(1), te.Material(color=color('lime')),
                                name='box', position=vec3(5, 0, 0)))
box.rotation.y = 1
class Watch(te.Node):
    def __init__(self):
        super().__init__()
        self.speed = 10
        self.seen = 0
    def update(self, dt):
        box.rotation.y += self.speed
        box.scale.x += 1
        self.seen += 1
        print(box.material.color.r, box.position.x, box.rotation.y, box.scale.x, self.seen)
world.add(Watch())
app.run()
";
    play(
        "node_values",
        &[("main.tern", V1)],
        headless(4),
        edits!((1, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "255 1.0 2.0 2.0 1",
                    "255 1.0 3.0 3.0 2",
                    "0 5.0 13.0 4.0 3",
                    "0 5.0 23.0 5.0 4"
                ]
            );
        },
    );
}

#[test]
fn nodes_are_added_and_removed_and_what_the_game_freed_stays_gone() {
    const V1: &str = "\
import te
app = te.App()
world = app.root
class Thing(te.Node):
    def ready(self):
        print('ready', self.name)
    def exit(self):
        print('exit', self.name)
a = world.add(Thing('a'))
b = world.add(Thing('b'))
coin = world.add(Thing('coin'))
class Watch(te.Node):
    def update(self, dt):
        if te.frame == 0:
            coin.queue_free()
        print(' '.join([c.name for c in world.children]))
world.add(Watch())
app.run()
";
    const V2: &str = "\
import te
app = te.App()
world = app.root
class Thing(te.Node):
    def ready(self):
        print('ready', self.name)
    def exit(self):
        print('exit', self.name)
a = world.add(Thing('a'))
coin = world.add(Thing('coin'))
group = world.add(te.Node(name='group'))
c = group.add(Thing('c'))
class Watch(te.Node):
    def update(self, dt):
        if te.frame == 0:
            coin.queue_free()
        print(' '.join([c.name for c in world.children]), c.parent is group)
world.add(Watch())
app.run()
";
    play(
        "add_remove",
        &[("main.tern", V1)],
        headless(3),
        edits!((1, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "ready a",
                    "ready b",
                    "ready coin",
                    "a b coin Watch",
                    "exit coin",
                    "a b Watch",
                    "ready c",
                    "exit b",
                    "a Watch group True",
                    // As at the end of any run: the nodes leave the tree.
                    "exit c",
                    "exit a",
                ]
            );
        },
    );
}

#[test]
fn an_added_enemy_is_in_the_tree_and_aims_at_the_live_player() {
    const V1: &str = "\
import te
app = te.App()
world = app.root
class Enemy(te.Node):
    def __init__(self, name, target=None):
        super().__init__(name)
        self.target = target
        self.ticks = 0
    def update(self, dt):
        self.ticks += 1
        print(self.name, self.parent is world, self.target is player, self.ticks)
player = world.add(te.Node(name='player'))
first = world.add(Enemy('first', player))
everyone = [player, first]
app.run()
";
    const V2: &str = "\
import te
app = te.App()
world = app.root
class Enemy(te.Node):
    def __init__(self, name, target=None):
        super().__init__(name)
        self.target = target
        self.ticks = 0
    def update(self, dt):
        self.ticks += 1
        print(self.name, self.parent is world, self.target is player, self.ticks)
player = world.add(te.Node(name='player'))
first = world.add(Enemy('first', player))
boss = world.add(Enemy('boss', target=player))
everyone = [player, first, boss]
class Check(te.Node):
    def update(self, dt):
        print(boss is world.find('boss'), everyone[0] is player, everyone[2] is boss,
              len(world.children))
world.add(Check())
app.run()
";
    play(
        "new_enemy",
        &[("main.tern", V1)],
        headless(2),
        edits!((0, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "first True True 1",
                    "first True True 2",
                    "boss True True 1",
                    "True True True 4",
                ]
            );
        },
    );
}

#[test]
fn a_draw_method_added_by_an_edit_is_called() {
    const V1: &str = "\
import te
app = te.App()
class Hud(te.Node):
    def update(self, dt):
        pass
app.root.add(Hud())
app.run()
";
    const V2: &str = "\
import te
app = te.App()
class Hud(te.Node):
    def update(self, dt):
        pass
    def draw(self):
        te.text(0, 0, 'HELLO')
app.root.add(Hud())
app.run()
";
    fn hook() -> Hook {
        Box::new(|frame, grid, folder| match frame {
            1 => {
                assert!(!text(grid).contains("HELLO"));
                folder.save("main.tern", V2)
            }
            2 => {
                print_to(folder, "drawn", &text(grid));
                HookActions::default()
            }
            _ => HookActions::default(),
        })
    }
    play(
        "draw_added",
        &[("main.tern", V1)],
        headless(3),
        hook,
        |_, folder| {
            let drawn = std::fs::read_to_string(folder.0.join("drawn")).expect("frame 2 ran");
            assert!(drawn.contains("HELLO"), "{drawn}");
        },
    );
}

fn print_to(folder: &Folder, file: &str, text: &str) {
    folder.write(file, text);
}

#[test]
fn a_draw_added_to_te_run_is_called() {
    const V1: &str = "\
import te
def update(dt):
    pass
te.run(update)
";
    const V2: &str = "\
import te
def update(dt):
    pass
def draw():
    print('drawn')
te.run(update, draw)
";
    play(
        "run_draw",
        &[("main.tern", V1)],
        headless(3),
        edits!((0, "main.tern", V2)),
        |printed, _| assert_eq!(lines(printed), ["drawn", "drawn"]),
    );
}

#[test]
fn a_changed_model_is_loaded_again() {
    const MAIN: &str = "\
import te
from te import color, vec3
app = te.App()
world = app.root
shape = te.Mesh.load('shape.obj')
world.add(te.MeshInstance(shape, te.Material(color=color('white'), shading='unlit',
                                             double_sided=True)))
world.add(te.Camera3D(position=vec3(0, 0, 3), current=True))
app.run()
";
    const WIDE: &str = "v -2 -2 0\nv 2 -2 0\nv 2 2 0\nv -2 2 0\nf 1 2 3 4\n";
    const SMALL: &str = "v -0.2 -0.2 0\nv 0.2 -0.2 0\nv 0 0.2 0\nf 1 2 3\n";
    fn lit(grid: &CellGrid) -> usize {
        let white = te_term::Color::Rgb(255, 255, 255);
        let cells = (0..grid.rows()).flat_map(|row| (0..grid.cols()).map(move |col| (col, row)));
        cells
            .filter_map(|(col, row)| grid.get(col, row))
            .filter(|cell| cell.style.fg == white || cell.style.bg == white)
            .count()
    }
    fn hook() -> Hook {
        let mut before = 0;
        Box::new(move |frame, grid, folder| match frame {
            1 => {
                before = lit(grid);
                folder.save("shape.obj", SMALL)
            }
            2 => {
                folder.write("lit", &format!("{before} {}", lit(grid)));
                HookActions::default()
            }
            _ => HookActions::default(),
        })
    }
    play(
        "model",
        &[("main.tern", MAIN), ("shape.obj", WIDE)],
        headless(3),
        hook,
        |_, folder| {
            let lit = std::fs::read_to_string(folder.0.join("lit")).expect("frame 2 ran");
            let (before, after) = lit.split_once(' ').expect("two counts");
            let count = |text: &str| text.parse::<usize>().expect("a count");
            assert!(count(before) > 300 && count(after) > 0, "{lit}");
            assert!(count(after) * 4 < count(before), "{lit}");
        },
    );
}

// ----- Errors -----

/// The program counts the steps; `{0}` is what an update does besides.
const COUNTER: &str = "\
import te
count = 0
def update(dt):
    global count
    count += 1
def draw():
    te.cls()
    te.text(0, 0, f'count {count} one')
te.run(update, draw, fps=200, fixed_hz=200)
";
const FIXED: &str = "\
import te
count = 0
def update(dt):
    global count
    count += 1
def draw():
    te.cls()
    te.text(0, 0, f'count {count} two')
te.run(update, draw, fps=200, fixed_hz=200)
";

/// The count on the first row.
fn count(grid: &CellGrid) -> Option<u32> {
    let text = text(grid);
    let rest = text.lines().next()?.strip_prefix("count ")?;
    rest.split(' ').next()?.parse().ok()
}

/// Saves `broken` when the count reaches 5, then `fixed` when the error shows, and quits when the
/// fixed program has run for a while. The count must go on from where it was.
fn break_and_mend(broken: &'static str, expected: &'static str) -> Hook {
    let mut stage = 0;
    let mut at_error = 0;
    Box::new(move |frame, grid, folder| {
        assert!(frame < 4000, "stage {stage}:\n{}", text(grid));
        let screen = words(grid);
        match stage {
            0 => {
                if let Some(now) = count(grid).filter(|&n| n >= 5) {
                    at_error = now;
                    stage = 1;
                    return folder.save("main.tern", broken);
                }
            }
            1 => {
                if screen.contains("Script error") {
                    assert!(screen.contains("Save the file to reload"), "{screen}");
                    assert!(screen.contains(expected), "{screen}");
                    stage = 2;
                    return folder.save("main.tern", FIXED);
                }
            }
            _ => {
                if screen.contains("two") && !screen.contains("Script error") {
                    let now = count(grid).expect("the count");
                    assert!(now >= at_error, "{at_error} then {now}");
                    if now >= at_error + 5 {
                        folder.write("mended", "yes");
                        return HookActions {
                            quit: true,
                            ..HookActions::default()
                        };
                    }
                }
            }
        }
        HookActions::default()
    })
}

fn mended(_: &str, folder: &Folder) {
    assert!(folder.0.join("mended").is_file());
}

#[test]
fn a_syntax_error_shows_and_saving_recovers() {
    const BROKEN: &str = "\
import te
count = 0
def update(dt)
    pass
";
    fn hook() -> Hook {
        break_and_mend(BROKEN, "SyntaxError")
    }
    play(
        "syntax",
        &[("main.tern", COUNTER)],
        ON_TERMINAL,
        hook,
        mended,
    );
}

#[test]
fn an_error_in_the_body_leaves_everything_and_saving_recovers() {
    const BROKEN: &str = "\
import te
count = 1000
missing_thing()
";
    fn hook() -> Hook {
        break_and_mend(BROKEN, "missing_thing")
    }
    play("body", &[("main.tern", COUNTER)], ON_TERMINAL, hook, mended);
}

#[test]
fn a_runtime_error_after_a_reload_shows_and_saving_recovers() {
    const BROKEN: &str = "\
import te
count = 0
def update(dt):
    raise ValueError('broken on purpose')
def draw():
    te.cls()
    te.text(0, 0, f'count {count} one')
te.run(update, draw, fps=200, fixed_hz=200)
";
    fn hook() -> Hook {
        break_and_mend(BROKEN, "broken on purpose")
    }
    play(
        "runtime",
        &[("main.tern", COUNTER)],
        ON_TERMINAL,
        hook,
        mended,
    );
}

#[test]
fn an_error_in_a_new_module_shows_and_saving_it_recovers() {
    const USES: &str = "\
import te
import extra
count = 0
def update(dt):
    global count
    count += extra.step()
def draw():
    te.cls()
    te.text(0, 0, f'count {count} two')
te.run(update, draw, fps=200, fixed_hz=200)
";
    fn hook() -> Hook {
        let mut stage = 0;
        Box::new(move |frame, grid, folder| {
            assert!(frame < 4000, "stage {stage}:\n{}", text(grid));
            let screen = words(grid);
            if stage == 0 && count(grid).is_some_and(|n| n >= 5) {
                stage = 1;
                folder.write("extra.tern", "def step(:\n");
                return folder.save("main.tern", USES);
            }
            if stage == 1 && screen.contains("Script error") {
                stage = 2;
                return folder.save("extra.tern", "def step():\n    return 1\n");
            }
            if stage == 2 && screen.contains("two") && !screen.contains("Script error") {
                folder.write("mended", "yes");
                return HookActions {
                    quit: true,
                    ..HookActions::default()
                };
            }
            HookActions::default()
        })
    }
    play(
        "new_module",
        &[("main.tern", COUNTER)],
        ON_TERMINAL,
        hook,
        mended,
    );
}

#[test]
fn f5_starts_again_and_a_file_that_cannot_start_waits_for_a_save() {
    const RAISES: &str = "\
import te
count = 0
def update(dt):
    raise ValueError('first')
def draw():
    pass
te.run(update, draw, fps=200, fixed_hz=200)
";
    fn hook() -> Hook {
        let mut stage = 0;
        let mut reached = 0;
        Box::new(move |frame, grid, folder| {
            assert!(frame < 8000, "stage {stage}:\n{}", text(grid));
            let screen = words(grid);
            let f5 = || HookActions {
                events: vec![Event::Key(KeyEvent::press(Key::F(5)))],
                ..HookActions::default()
            };
            match stage {
                0 => {
                    if let Some(now) = count(grid).filter(|&n| n >= 40) {
                        reached = now;
                        stage = 1;
                        return folder.save("main.tern", RAISES);
                    }
                }
                1 => {
                    if screen.contains("first") {
                        stage = 2;
                        // Saved without telling: F5 reads it, and it does not compile.
                        folder.write("main.tern", "def (\n");
                        return f5();
                    }
                }
                2 => {
                    if screen.contains("SyntaxError") {
                        assert!(screen.contains("Save the file to reload"), "{screen}");
                        stage = 3;
                        return folder.save("main.tern", FIXED);
                    }
                }
                _ => {
                    if screen.contains("two") && !screen.contains("error") {
                        let now = count(grid).expect("the count");
                        // Started again from nothing.
                        assert!(now < reached, "{reached} then {now}");
                        folder.write("mended", "yes");
                        return HookActions {
                            quit: true,
                            ..HookActions::default()
                        };
                    }
                }
            }
            HookActions::default()
        })
    }
    play("f5", &[("main.tern", COUNTER)], ON_TERMINAL, hook, mended);
}

#[test]
fn f5_runs_the_saved_file_from_the_start() {
    const RAISES: &str = "\
import te
count = 0
def update(dt):
    raise ValueError('first')
te.run(update, fps=200, fixed_hz=200)
";
    fn hook() -> Hook {
        let mut stage = 0;
        Box::new(move |frame, grid, folder| {
            assert!(frame < 4000, "stage {stage}:\n{}", text(grid));
            let screen = words(grid);
            match stage {
                0 if count(grid).is_some_and(|n| n >= 3) => {
                    stage = 1;
                    return folder.save("main.tern", RAISES);
                }
                1 if screen.contains("first") => {
                    stage = 2;
                    folder.write("main.tern", FIXED);
                    return HookActions {
                        events: vec![Event::Key(KeyEvent::press(Key::F(5)))],
                        ..HookActions::default()
                    };
                }
                2 if screen.contains("two") => {
                    folder.write("mended", "yes");
                    return HookActions {
                        quit: true,
                        ..HookActions::default()
                    };
                }
                _ => {}
            }
            HookActions::default()
        })
    }
    play(
        "f5_run",
        &[("main.tern", COUNTER)],
        ON_TERMINAL,
        hook,
        mended,
    );
}

#[test]
fn an_edited_level_replaces_the_map_and_an_unedited_one_keeps_its_changes() {
    const V1: &str = "\
import te
app = te.App()
world = app.root
level = world.add(te.GridMap(['111', '1.1', '111'], walls=[te.color('red')]))
tiles = world.add(te.TileMap(te.SpriteSheet(te.Image.new(8, 4, te.color('red')), 4, 4)))
tiles.set(0, 0, 0)
class Watch(te.Node):
    def update(self, dt):
        print(level.get(1, 1), level.get(2, 1), tiles.get(0, 0), tiles.get(1, 0), tiles.get(5, 5))
        level.set(1, 1, 7)
        tiles.set(5, 5, 1)
world.add(Watch())
app.run()
";
    // Only a comment is new, then the levels.
    const V2: &str = "\
import te
app = te.App()
world = app.root
level = world.add(te.GridMap(['111', '1.1', '111'], walls=[te.color('red')]))
tiles = world.add(te.TileMap(te.SpriteSheet(te.Image.new(8, 4, te.color('red')), 4, 4)))
tiles.set(0, 0, 0)
# The same.
class Watch(te.Node):
    def update(self, dt):
        print(level.get(1, 1), level.get(2, 1), tiles.get(0, 0), tiles.get(1, 0), tiles.get(5, 5))
        level.set(1, 1, 7)
        tiles.set(5, 5, 1)
world.add(Watch())
app.run()
";
    const V3: &str = "\
import te
app = te.App()
world = app.root
level = world.add(te.GridMap(['111', '1.2', '111'], walls=[te.color('red')]))
tiles = world.add(te.TileMap(te.SpriteSheet(te.Image.new(8, 4, te.color('red')), 4, 4)))
tiles.set(1, 0, 1)
class Watch(te.Node):
    def update(self, dt):
        print(level.get(1, 1), level.get(2, 1), tiles.get(0, 0), tiles.get(1, 0), tiles.get(5, 5))
world.add(Watch())
app.run()
";
    play(
        "levels",
        &[("main.tern", V1)],
        headless(4),
        edits!((1, "main.tern", V2), (2, "main.tern", V3)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "0 1 0 None None",
                    "7 1 0 None 1",
                    "7 1 0 None 1",
                    "0 2 None 1 None"
                ]
            );
        },
    );
}

#[test]
fn widgets_take_new_texts_and_callbacks_and_keep_what_was_typed() {
    const V1: &str = "\
import te
from te.ui import Button, TextInput, VBox
app = te.App()
def main():
    clicks = 0
    def clicked():
        nonlocal clicks
        clicks += 1
        print('click', clicks)
    button = Button('Go', on_click=clicked)
    name = TextInput(value='', placeholder='name')
    app.root.add(VBox(children=[button, name]))
    class Watch(te.Node):
        def update(self, dt):
            print(button.text, repr(name.value))
            if te.frame == 0:
                name.value = 'typed'
            else:
                button.on_click()
    app.root.add(Watch())
main()
app.run()
";
    const V2: &str = "\
import te
from te.ui import Button, TextInput, VBox
app = te.App()
def main():
    clicks = 0
    def clicked():
        nonlocal clicks
        clicks += 1
        print('pressed', clicks)
    button = Button('Start', on_click=clicked)
    name = TextInput(value='', placeholder='name')
    app.root.add(VBox(children=[button, name]))
    class Watch(te.Node):
        def update(self, dt):
            print(button.text, repr(name.value))
            if te.frame == 0:
                name.value = 'typed'
            else:
                button.on_click()
    app.root.add(Watch())
main()
app.run()
";
    play(
        "widgets",
        &[("main.tern", V1)],
        headless(3),
        edits!((1, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "Go ''",
                    "Go 'typed'",
                    "click 1",
                    "Start 'typed'",
                    "pressed 2"
                ]
            );
        },
    );
}

#[test]
fn enumerations_shapes_and_nested_containers_follow() {
    const V1: &str = "\
import te
from enum import Enum, auto
class State(Enum):
    IDLE = auto()
    RUN = auto()
class Player:
    def __init__(self):
        self.state = State.IDLE
        self.bag = {'coins': 0}
        self.kind = State.IDLE
    def act(self):
        return 'walk'
player = Player()
squad = [player]
by_name = {'p': player}
app = te.App()
body = app.root.add(te.Body(te.shapes.Rect(1, 1)))
class Watch(te.Node):
    def update(self, dt):
        print(player.state is State.RUN, player.kind.name, player.bag['coins'], player.act(),
              squad[0] is player, by_name['p'] is player, body.shape)
        player.state = State.RUN
        player.bag['coins'] += 1
app.root.add(Watch())
app.run()
";
    const V2: &str = "\
import te
from enum import Enum, auto
class State(Enum):
    IDLE = auto()
    RUN = auto()
class Player:
    def __init__(self):
        self.state = State.IDLE
        self.bag = {'coins': 0}
        self.kind = State.RUN
    def act(self):
        return 'fly'
player = Player()
squad = [player]
by_name = {'p': player}
app = te.App()
body = app.root.add(te.Body(te.shapes.Rect(2, 1)))
class Watch(te.Node):
    def update(self, dt):
        print(player.state is State.RUN, player.kind.name, player.bag['coins'], player.act(),
              squad[0] is player, by_name['p'] is player, body.shape)
        player.state = State.RUN
        player.bag['coins'] += 1
app.root.add(Watch())
app.run()
";
    play(
        "values",
        &[("main.tern", V1)],
        headless(3),
        edits!((1, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "False IDLE 0 walk True True Rect(1.0, 1.0)",
                    "True IDLE 1 walk True True Rect(1.0, 1.0)",
                    "True RUN 2 fly True True Rect(2.0, 1.0)"
                ]
            );
        },
    );
}

#[test]
fn a_file_that_no_longer_reaches_its_window_keeps_the_state() {
    const V1: &str = "\
import te
score = 0
def points():
    return 1
def update(dt):
    global score
    score += points()
    print(score)
te.run(update)
";
    const V2: &str = "\
import te
def points():
    return 10
";
    play(
        "no_window",
        &[("main.tern", V1)],
        headless(4),
        edits!((1, "main.tern", V2)),
        |printed, _| assert_eq!(lines(printed), ["1", "2", "12", "22"]),
    );
}

#[test]
fn an_empty_file_changes_nothing() {
    const V1: &str = "\
import te
score = 0
def update(dt):
    global score
    score += 1
    print(score)
te.run(update)
";
    play(
        "empty",
        &[("main.tern", V1)],
        headless(3),
        edits!((0, "main.tern", "")),
        |printed, _| assert_eq!(lines(printed), ["1", "2", "3"]),
    );
}

#[test]
fn a_node_moved_to_another_parent_keeps_its_state_and_stays_in_the_tree() {
    const V1: &str = "\
import te
app = te.App()
world = app.root
class Thing(te.Node):
    def __init__(self, name):
        super().__init__(name)
        self.ticks = 0
    def ready(self):
        print('ready', self.name)
    def exit(self):
        print('exit', self.name)
    def update(self, dt):
        self.ticks += 1
        print(self.name, self.ticks, self.parent.name)
thing = world.add(Thing('a'))
app.run()
";
    const V2: &str = "\
import te
app = te.App()
world = app.root
class Thing(te.Node):
    def __init__(self, name):
        super().__init__(name)
        self.ticks = 0
    def ready(self):
        print('ready', self.name)
    def exit(self):
        print('exit', self.name)
    def update(self, dt):
        self.ticks += 1
        print(self.name, self.ticks, self.parent.name)
group = world.add(te.Node(name='group'))
thing = group.add(Thing('a'))
app.run()
";
    play(
        "reparent",
        &[("main.tern", V1)],
        headless(3),
        edits!((1, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                ["ready a", "a 1 root", "a 2 root", "a 3 group", "exit a"]
            );
        },
    );
}

#[test]
fn changed_settings_of_the_window_apply() {
    const V1: &str = "\
import te
def update(dt):
    print(te.screen.mode, te.dt > 0.02)
te.run(update, mode='half')
";
    const V2: &str = "\
import te
def update(dt):
    print(te.screen.mode, te.dt > 0.02)
te.run(update, mode='braille', fixed_hz=30)
";
    play(
        "settings",
        &[("main.tern", V1)],
        headless(3),
        edits!((0, "main.tern", V2)),
        |printed, _| {
            let lines = lines(printed);
            assert_eq!(lines[0], "half False", "{printed}");
            assert!(
                lines[1..].iter().all(|l| l.starts_with("braille")),
                "{printed}"
            );
        },
    );
}

#[test]
fn a_module_imported_during_play_is_reloaded_too() {
    const MAIN: &str = "\
import te
def update(dt):
    import late
    print(late.word())
te.run(update)
";
    play(
        "lazy",
        &[
            ("main.tern", MAIN),
            ("late.tern", "def word():\n    return 'early'\n"),
        ],
        headless(3),
        edits!((0, "late.tern", "def word():\n    return 'later'\n")),
        |printed, _| assert_eq!(lines(printed), ["early", "later", "later"]),
    );
}

#[test]
fn a_menu_and_then_the_game_reload_the_game() {
    const V1: &str = "\
import te
def menu():
    print('menu')
    te.quit()
te.run(lambda dt: menu())
count = 0
def update(dt):
    global count
    count += 1
    print(count)
te.run(update)
";
    const V2: &str = "\
import te
def menu():
    print('menu')
    te.quit()
te.run(lambda dt: menu())
count = 0
def update(dt):
    global count
    count += 1
    print('game', count)
te.run(update)
";
    play(
        "two_windows",
        &[("main.tern", V1)],
        headless(3),
        edits!((1, "main.tern", V2)),
        // The frames of the second window count from 0 again.
        |printed, _| assert_eq!(lines(printed), ["menu", "1", "2", "game 3"]),
    );
}

#[test]
fn what_the_program_cancelled_stays_cancelled_and_what_failed_runs_again() {
    const V1: &str = "\
import te
def tick():
    print('tick')
def other():
    print('other')
timer = te.every(2 / 60, tick)
task = None
async def loop():
    while True:
        print('loop')
        await te.wait(2 / 60)
job = te.spawn(loop())
te.every(2 / 60, other)
def update(dt):
    if te.frame == 2:
        timer.cancel()
        job.cancel()
    print(te.frame)
te.run(update)
";
    const V2: &str = "\
import te
def tick():
    print('tick')
def other():
    print('other')
timer = te.every(2 / 60, tick)
task = None
async def loop():
    while True:
        print('loop')
        await te.wait(2 / 60)
job = te.spawn(loop())
te.every(2 / 60, other)
# Saved again.
def update(dt):
    if te.frame == 2:
        timer.cancel()
        job.cancel()
    print(te.frame)
te.run(update)
";
    play(
        "cancelled",
        &[("main.tern", V1)],
        headless(8),
        edits!((4, "main.tern", V2)),
        |printed, _| {
            let printed = lines(printed);
            let times = |what| printed.iter().filter(|&&l| l == what).count();
            // The task had its second turn before it was cancelled.
            assert_eq!((times("tick"), times("loop")), (1, 2), "{printed:?}");
            assert_eq!(times("other"), 4, "{printed:?}");
        },
    );
}

#[test]
fn a_list_filled_by_the_body_gets_the_added_nodes_and_loses_the_removed_ones() {
    const V1: &str = "\
import te
app = te.App()
world = app.root
coins = []
for name in ['a', 'b', 'c']:
    coins.append(world.add(te.Node(name)))
class Watch(te.Node):
    def update(self, dt):
        print(' '.join([c.name for c in coins]))
        if te.frame == 0:
            coins.remove(coins[0])
world.add(Watch())
app.run()
";
    const V2: &str = "\
import te
app = te.App()
world = app.root
coins = []
for name in ['a', 'c', 'd']:
    coins.append(world.add(te.Node(name)))
class Watch(te.Node):
    def update(self, dt):
        print(' '.join([c.name for c in coins]))
        if te.frame == 0:
            coins.remove(coins[0])
world.add(Watch())
app.run()
";
    play(
        "node_list",
        &[("main.tern", V1)],
        headless(3),
        edits!((0, "main.tern", V2)),
        // `a` was taken out by the game and stays out; `b` is gone from the source, `d` is new.
        |printed, _| assert_eq!(lines(printed), ["a b c", "c d", "c d"]),
    );
}

#[test]
fn decorated_functions_dataclasses_and_factories_follow() {
    const V1: &str = "\
import te
from dataclasses import dataclass
from functools import wraps
def counted(function):
    calls = 0
    @wraps(function)
    def inner():
        nonlocal calls
        calls += 1
        return function(), calls
    return inner
@counted
def word():
    return 'one'
@dataclass
class Thing:
    size: int = 1
    def show(self):
        return self.size
def make(step):
    total = 0
    def add():
        nonlocal total
        total += step
        return total
    return add
add = make(1)
thing = Thing(5)
def update(dt):
    print(word(), thing.show(), add())
te.run(update)
";
    const V2: &str = "\
import te
from dataclasses import dataclass
from functools import wraps
def counted(function):
    calls = 0
    @wraps(function)
    def inner():
        nonlocal calls
        calls += 1
        return function(), calls
    return inner
@counted
def word():
    return 'two'
@dataclass
class Thing:
    size: int = 1
    def show(self):
        return self.size * 10
def make(step):
    total = 0
    def add():
        nonlocal total
        total += step * 100
        return total
    return add
add = make(1)
thing = Thing(5)
def update(dt):
    print(word(), thing.show(), add())
te.run(update)
";
    play(
        "decorated",
        &[("main.tern", V1)],
        headless(3),
        edits!((0, "main.tern", V2)),
        |printed, _| {
            assert_eq!(
                lines(printed),
                ["('one', 1) 5 1", "('two', 2) 50 101", "('two', 3) 50 201"]
            );
        },
    );
}

#[test]
fn a_model_saved_half_written_keeps_its_shape() {
    const MAIN: &str = "\
import te
from te import color, vec3
app = te.App()
world = app.root
world.add(te.MeshInstance(te.Mesh.load('shape.obj'),
                          te.Material(color=color('white'), shading='unlit', double_sided=True)))
world.add(te.Camera3D(position=vec3(0, 0, 3), current=True))
app.run()
";
    const WIDE: &str = "v -2 -2 0\nv 2 -2 0\nv 2 2 0\nv -2 2 0\nf 1 2 3 4\n";
    fn hook() -> Hook {
        let mut before = String::new();
        Box::new(move |frame, grid, folder| match frame {
            1 => {
                before = text(grid);
                folder.save("shape.obj", "v 0 0\nf 9 9 9\n")
            }
            2 => {
                assert_eq!(text(grid), before);
                folder.write("same", "yes");
                HookActions::default()
            }
            _ => HookActions::default(),
        })
    }
    play(
        "bad_model",
        &[("main.tern", MAIN), ("shape.obj", WIDE)],
        headless(3),
        hook,
        mended_model,
    );
}

fn mended_model(_: &str, folder: &Folder) {
    assert!(folder.0.join("same").is_file());
}

#[test]
fn timers_bindings_and_tasks_that_are_edited_or_gone_follow() {
    const V1: &str = "\
import te
te.bind('go', 'a')
te.bind('stop', 'b')
def fast():
    print('fast', te.frame)
def gone():
    print('gone', te.frame)
async def old():
    while True:
        await te.wait(1 / 60)
        print('old', te.frame)
te.every(2 / 60, fast)
te.every(2 / 60, gone)
te.spawn(old())
def update(dt):
    print(te.frame, te.action_down('stop'))
te.run(update)
";
    const V2: &str = "\
import te
te.bind('go', 'a')
def fast():
    print('fast', te.frame)
def new():
    print('new', te.frame)
te.every(3 / 60, fast)
te.after(1 / 60, new)
def update(dt):
    print(te.frame, te.action_down('stop'))
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| {
            if frame == 2 {
                let mut actions = folder.save("main.tern", V2);
                actions.events = vec![Event::Key(KeyEvent::press(Key::Char('b')))];
                return actions;
            }
            HookActions::default()
        })
    }
    play(
        "edited_timers",
        &[("main.tern", V1)],
        headless(9),
        hook,
        |printed, _| {
            assert_eq!(
                lines(printed),
                [
                    "0 False", "fast 1", "gone 1", "old 1", "1 False", "old 2", "2 False",
                    // Saved: `b` no longer stops.
                    "new 3", "3 False", "4 False", "fast 5", "5 False", "6 False", "7 False",
                    "fast 8", "8 False",
                ]
            );
        },
    );
}

// ----- What a reload must never mix up -----

#[test]
fn a_new_signal_connection_fires_once_and_a_refused_save_connects_nothing() {
    const EXTRA: &str = "\
import te
class Bell(te.Node):
    rung = te.Signal()
bell = Bell()
";
    const V1: &str = "\
import te
import extra
app = te.App()
world = app.root
hits = 0
def got():
    global hits
    hits += 1
class Boss(te.Node):
    died = te.Signal()
late = None
n = 0
before = 0
shown = world.add(te.Label(text=''))
class Ctl(te.Node):
    def update(self, dt):
        global before
        before = hits
        for boss in te.get_group('boss'):
            boss.died.emit()
        if late is not None:
            late.emit()
        extra.bell.rung.emit()
        shown.text = f'per {hits - before}.'
world.add(Ctl())
app.run()
";
    const V2: &str = "\
import te
import extra
app = te.App()
world = app.root
hits = 0
def got():
    global hits
    hits += 1
class Boss(te.Node):
    died = te.Signal()
late = te.Signal()
late.connect(got)
boss = world.add(Boss())
boss.add_to_group('boss')
boss.died.connect(got)
n = 0
before = 0
shown = world.add(te.Label(text=''))
class Ctl(te.Node):
    def update(self, dt):
        global before
        before = hits
        for boss in te.get_group('boss'):
            boss.died.emit()
        if late is not None:
            late.emit()
        extra.bell.rung.emit()
        shown.text = f'per {hits - before}.'
world.add(Ctl())
app.run()
";
    // The signal of the other module's object is met for the first time by a body that fails.
    const V3: &str = "\
import te
import extra
def stray():
    print('stray')
extra.bell.rung.connect(stray)
missing_thing()
";
    fn hook() -> Hook {
        let mut stage = 0;
        let mut since = 0;
        Box::new(move |frame, grid, folder| {
            assert!(frame < 4000, "stage {stage}:\n{}", text(grid));
            since += 1;
            let screen = words(grid);
            let broken = screen.contains("Script error");
            if broken {
                if stage == 2 {
                    (stage, since) = (3, 0);
                    return folder.save("main.tern", &format!("{V2}# mended\n"));
                }
                return HookActions::default();
            }
            match stage {
                0 if since > 3 => {
                    assert!(screen.contains("per 0."), "{screen}");
                    (stage, since) = (1, 0);
                    return folder.save("main.tern", V2);
                }
                // Two connections, each called once a frame from the save on.
                1 if since > 3 => {
                    assert!(screen.contains("per 2."), "{screen}");
                    (stage, since) = (2, 0);
                    return folder.save("main.tern", V3);
                }
                3 if since > 3 => {
                    assert!(screen.contains("per 2."), "{screen}");
                    folder.write("mended", "yes");
                    return HookActions {
                        quit: true,
                        ..HookActions::default()
                    };
                }
                _ => {}
            }
            HookActions::default()
        })
    }
    play(
        "signals_once",
        &[("main.tern", V1), ("extra.tern", EXTRA)],
        ON_TERMINAL,
        hook,
        mended,
    );
}

#[test]
fn timers_and_tasks_stay_with_their_objects() {
    const V1: &str = "\
import te
app = te.App()
world = app.root
fired = []
class Enemy(te.Node):
    def __init__(self, name):
        super().__init__(name=name)
        te.every(1 / 60, self.shoot)
    def shoot(self):
        fired.append(self.name)
class Ghost:
    def __init__(self, name):
        self.name = name
    def shoot(self):
        fired.append('ghost ' + self.name)
    async def patrol(self):
        while True:
            await te.next_frame()
            fired.append('task ' + self.name)
class Count:
    def __init__(self, name):
        self.name = name
        self.ticks = 0
    def tick(self):
        self.ticks += 1
        totals[self.name] = self.ticks
totals = {}
te.every(1 / 60, Count('one').tick)
a = world.add(Enemy('a'))
b = world.add(Enemy('b'))
c = world.add(Enemy('c'))
ghosts = [Ghost('x'), Ghost('y')]
for ghost in ghosts:
    te.every(1 / 60, ghost.shoot)
    te.spawn(ghost.patrol())
n = 0
class Ctl(te.Node):
    def update(self, dt):
        global n
        n += 1
        if n % 10 == 0:
            print(sorted(set(fired)), totals.get('one', 0) > totals.get('zero', 0), 'zero' in totals)
            fired.clear()
world.add(Ctl())
app.run()
";
    fn edited() -> String {
        V1.replace("a = world.add(Enemy('a'))\n", "")
            .replace("[Ghost('x'), ", "[Ghost('z'), Ghost('x'), ")
            .replace(
                "te.every(1 / 60, Count('one').tick)\n",
                "te.every(1 / 60, Count('zero').tick)\nte.every(1 / 60, Count('one').tick)\n",
            )
    }
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            12 => folder.save("main.tern", &edited()),
            // A second save finds them as the first left them.
            32 => folder.save("main.tern", &format!("{}# again\n", edited())),
            _ => HookActions::default(),
        })
    }
    play(
        "timers_objects",
        &[("main.tern", V1)],
        headless(52),
        hook,
        |printed, _| {
            let printed = lines(printed);
            let all = "['b', 'c', 'ghost x', 'ghost y', 'ghost z', 'task x', 'task y', 'task z'] \
                       True True";
            assert_eq!(printed[printed.len() - 1], all, "{printed:#?}");
            assert_eq!(printed[printed.len() - 3], all, "{printed:#?}");
        },
    );
}

#[test]
fn a_save_that_changes_nothing_calls_the_same_functions() {
    const V1: &str = "\
import te
screens = [lambda: 'menu', lambda: 'playing']
current = screens[0]
def make(word):
    def say():
        return word
    return say
menu = make('menu')
play = make('play')
saying = menu
def speed(by):
    def move():
        return by
    return move
walk = speed(1)
run = speed(10)
gait = walk
chosen = []
n = 0
def update(dt):
    global n, current, saying, gait
    n += 1
    if n == 1:
        current = screens[1]
        saying = play
        gait = run
    print(current(), screens[0](), saying(), menu(), gait(), walk(), run())
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            2 => folder.save("main.tern", &format!("{V1}# a comment\n")),
            4 => folder.save("main.tern", &V1.replace("speed(1)\n", "speed(2)\n")),
            _ => HookActions::default(),
        })
    }
    play(
        "same_functions",
        &[("main.tern", V1)],
        headless(7),
        hook,
        |printed, _| {
            let mut expected = vec!["playing menu play menu 10 1 10"; 5];
            expected.extend(["playing menu play menu 10 2 10"; 2]);
            assert_eq!(lines(printed), expected);
        },
    );
}

#[test]
fn an_edit_is_not_undone_by_another_name_of_the_object() {
    const V1: &str = "\
import te
class Item:
    def __init__(self, name, hp=3):
        self.name = name
        self.hp = hp
enemies = [Item('a'), Item('b')]
for last in enemies:
    pass
boss = enemies[1]
king = Item('k')
court = [king, Item('q')]
p1 = Item('p', 10)
p2 = Item('r', 20)
turn = p1
sword = Item('sword')
items = [sword]
n = 0
def update(dt):
    global n, turn
    n += 1
    if n == 1:
        for enemy in enemies:
            enemy.hp -= 1
        sword.hp = 1
        turn = p2
    print([(e.name, e.hp) for e in enemies], boss.name, boss is enemies[1], last is enemies[1],
          king.name, court[0] is king, p1.hp, turn.hp, sword.hp, sword is items[0], len(items))
te.run(update)
";
    fn edited() -> String {
        V1.replace("Item('b')]", "Item('x', 50)]")
            .replace("king = Item('k')", "king = Item('new king')")
            .replace("Item('p', 10)", "Item('p', 99)")
            .replace("items = [sword]", "items = [sword, Item('shield')]")
    }
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            2 => folder.save("main.tern", &edited()),
            _ => HookActions::default(),
        })
    }
    play(
        "other_names",
        &[("main.tern", V1)],
        headless(4),
        hook,
        |printed, _| {
            let printed = lines(printed);
            assert_eq!(
                printed[3], "[('a', 3), ('x', 50)] x True True new king True 99 20 1 True 2",
                "{printed:#?}"
            );
        },
    );
}

#[test]
fn a_class_that_cannot_change_in_place_is_refused_and_nothing_changes() {
    const V1: &str = "\
import te
class Mix:
    pass
class Base:
    def hi(self):
        return 'one'
class Enemy(Base):
    pass
class Hit:
    pass
foe = Enemy()
last = Hit()
count = 0
def update(dt):
    global count
    count += 1
def draw():
    te.cls()
    te.text(0, 0, f'count {count} {foe.hi()} {isinstance(last, Hit)}')
te.run(update, draw, fps=200, fixed_hz=200)
";
    fn hook() -> Hook {
        let mut stage = 0;
        let mut reached = 0;
        Box::new(move |frame, grid, folder| {
            assert!(frame < 8000, "stage {stage}:\n{}", text(grid));
            let screen = words(grid);
            let refused = screen.contains("was not applied");
            match stage {
                0 => {
                    if let Some(now) = count(grid).filter(|&n| n >= 5) {
                        (stage, reached) = (1, now);
                        let text = V1.replace("class Base:", "class Base(Mix):");
                        return folder.save("main.tern", &text.replace("'one'", "'two'"));
                    }
                }
                1 if refused => {
                    assert!(screen.contains("class Base"), "{screen}");
                    stage = 2;
                    let text = V1.replace("class Hit:", "class Hit(Exception):");
                    return folder.save("main.tern", &text);
                }
                2 if screen.contains("class Hit") => {
                    stage = 3;
                    return folder.save("main.tern", &V1.replace("'one'", "'three'"));
                }
                3 if !refused && screen.contains("three True") => {
                    assert!(count(grid).is_some_and(|n| n >= reached), "{screen}");
                    folder.write("mended", "yes");
                    return HookActions {
                        quit: true,
                        ..HookActions::default()
                    };
                }
                _ => {}
            }
            HookActions::default()
        })
    }
    play("refused", &[("main.tern", V1)], ON_TERMINAL, hook, mended);
}

#[test]
fn a_file_that_the_program_has_open_goes_on_being_written() {
    const V1: &str = "\
import te
log = open('{dir}/one.log', 'w')
n = 0
def update(dt):
    global n
    n += 1
    log.write(f'{n}\\n')
    log.flush()
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| {
            if frame != 2 {
                return HookActions::default();
            }
            let text = V1.replace("{dir}", &folder.0.display().to_string().replace('\\', "/"));
            folder.save("main.tern", &text.replace("one.log", "two.log"))
        })
    }
    play(
        "open_file",
        &[("main.tern", V1)],
        headless(6),
        hook,
        |_, folder| {
            let log = std::fs::read_to_string(folder.0.join("one.log")).expect("the log");
            // A text file has the line ends of the system.
            assert_eq!(log.replace("\r\n", "\n"), "1\n2\n3\n4\n5\n6\n");
            assert!(!folder.0.join("two.log").exists());
        },
    );
}

#[test]
fn a_ready_that_fails_at_the_start_is_mended_by_saving() {
    const BROKEN: &str = "\
import te
class Counter(te.Node):
    def ready(self):
        self.cuont = missing_thing
    def update(self, dt):
        self.count += 1
        shown.text = f'count {self.count} two'
app = te.App()
shown = app.root.add(te.Label(text=''))
app.root.add(Counter())
app.run()
";
    fn hook() -> Hook {
        let mut stage = 0;
        Box::new(move |frame, grid, folder| {
            assert!(frame < 8000, "stage {stage}:\n{}", text(grid));
            let screen = words(grid);
            if stage == 0 && screen.contains("missing_thing") {
                assert!(screen.contains("Save the file to reload"), "{screen}");
                stage = 1;
                let mended = BROKEN.replace("self.cuont = missing_thing", "self.count = 0");
                return folder.save("main.tern", &mended);
            }
            if stage == 1 && !screen.contains("Script error") && screen.contains("two") {
                folder.write("mended", "yes");
                return HookActions {
                    quit: true,
                    ..HookActions::default()
                };
            }
            HookActions::default()
        })
    }
    play("ready", &[("main.tern", BROKEN)], ON_TERMINAL, hook, mended);
}

#[test]
fn a_missing_module_is_noticed_when_it_is_written() {
    const USES: &str = "\
import te
import later
count = 0
def update(dt):
    global count
    count += later.step()
def draw():
    te.cls()
    te.text(0, 0, f'count {count} two')
te.run(update, draw, fps=200, fixed_hz=200)
";
    fn hook() -> Hook {
        let mut stage = 0;
        Box::new(move |frame, grid, folder| {
            assert!(frame < 4000, "stage {stage}:\n{}", text(grid));
            let screen = words(grid);
            if stage == 0 && count(grid).is_some_and(|n| n >= 5) {
                stage = 1;
                return folder.save("main.tern", USES);
            }
            if stage == 1 && screen.contains("No module named 'later'") {
                stage = 2;
                // Only the watcher says that it is there.
                folder.write("later.tern", "def step():\n    return 1\n");
            }
            if stage == 2 && screen.contains("two") && !screen.contains("Script error") {
                folder.write("mended", "yes");
                return HookActions {
                    quit: true,
                    ..HookActions::default()
                };
            }
            HookActions::default()
        })
    }
    play(
        "missing_module",
        &[("main.tern", COUNTER)],
        ON_TERMINAL,
        hook,
        mended,
    );
}

#[test]
fn what_no_name_holds_is_still_the_same_after_a_save() {
    const V1: &str = "\
import te
from collections import deque
hit = te.Signal()
class Log:
    def __init__(self, name):
        self.name = name
        self.count = 0
    def note(self):
        self.count += 1
        seen[self.name] = self.count
seen = {}
queue = deque()
hit.connect(Log('signal').note)
te.every(1 / 60, Log('timer').note)
te.every(1 / 60, queue.clear)
n = 0
def update(dt):
    global n
    n += 1
    queue.append(n)
    hit.emit()
    print(seen.get('signal', 0), seen.get('timer', 0), len(queue) < 3)
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            3 => folder.save("main.tern", &format!("{V1}# a comment\n")),
            6 => folder.save("main.tern", &format!("{V1}# another\n")),
            _ => HookActions::default(),
        })
    }
    play(
        "no_name",
        &[("main.tern", V1)],
        headless(10),
        hook,
        |printed, _| {
            let printed = lines(printed);
            // The connection and the timer go on counting, once each a frame, and the timer of the
            // queue goes on emptying the one that the program fills.
            assert_eq!(printed[9], "10 10 True", "{printed:#?}");
        },
    );
}

#[test]
fn a_handle_kept_by_the_program_cancels_the_timer_that_was_made_again() {
    const V1: &str = "\
import te
def beat():
    print('beat')
pulse = te.every(1 / 60, beat)
n = 0
def update(dt):
    global n
    n += 1
    if n == 6:
        pulse.cancel()
    print(n)
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            2 => folder.save("main.tern", &V1.replace("print('beat')", "print('boom')")),
            3 => {
                let text = V1.replace("print('beat')", "print('boom')");
                folder.save("main.tern", &text.replace("1 / 60", "1 / 61"))
            }
            _ => HookActions::default(),
        })
    }
    play(
        "kept_handle",
        &[("main.tern", V1)],
        headless(10),
        hook,
        |printed, _| {
            let after = printed.split("\n6\n").nth(1).expect("a sixth frame");
            assert_eq!(after, "7\n8\n9\n10\n", "{printed}");
        },
    );
}

#[test]
fn saves_one_after_another_change_nothing_that_was_not_edited() {
    const V1: &str = "\
import te
class Item:
    def __init__(self, name):
        self.name = name
        self.uses = 0
    def use(self):
        self.uses += 1
a = Item('a')
b = Item('b')
group = {Item('s1'), Item('s2'), Item('s3')}
for member in group:
    te.every(1 / 60, member.use)
pair = (Item('t1'), [Item('t2')])
te.every(1 / 60, pair[1][0].use)
act = a.use
n = 0
def update(dt):
    global n, a, b
    n += 1
    if n == 2:
        a, b = b, a
    act()
    print(n, a.name, a.uses, b.name, b.uses, sorted(f'{i.name}{i.uses}' for i in group),
          pair[0].name, pair[1][0].uses, member.name in ('s1', 's2', 's3'))
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            2 => folder.save("main.tern", &format!("{V1}# a comment\n")),
            4 => folder.save("main.tern", &format!("{V1}ONE = 1\n")),
            6 => folder.save("main.tern", &format!("{V1}ONE = 1\nTWO = 2\n")),
            8 => folder.save("main.tern", &format!("{V1}THREE = 3\n")),
            _ => HookActions::default(),
        })
    }
    play(
        "saves",
        &[("main.tern", V1)],
        headless(11),
        hook,
        |printed, _| {
            let printed = lines(printed);
            assert_eq!(printed.len(), 11, "{printed:#?}");
            assert_eq!(
                printed[10], "11 b 0 a 11 ['s111', 's211', 's311'] t1 11 True",
                "{printed:#?}"
            );
        },
    );
}

#[test]
fn a_handle_that_the_program_keeps_stands_for_what_replaces_its_timer_or_task() {
    const V1: &str = "\
import te
ran = []
def slow():
    ran.append('slow')
def fast():
    ran.append('fast')
attack = slow
class Boss:
    def __init__(self, hp):
        self.hp = hp
    def shoot(self):
        ran.append(f'shoot {self.hp}')
boss = Boss(100)
async def blink():
    while True:
        await te.next_frame()
        ran.append('blink one')
spawner = te.every(1 / 60, attack)
gun = te.every(1 / 60, boss.shoot)
task = te.spawn(blink())
n = 0
def update(dt):
    global n
    n += 1
    if n == 6:
        print(sorted(set(ran)), task.done)
        spawner.cancel()
        gun.cancel()
        task.cancel()
    if n == 8:
        ran.clear()
    if n == 11:
        print(ran, task.done)
te.run(update)
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            2 => {
                let text = V1
                    .replace("attack = slow", "attack = fast")
                    .replace("Boss(100)", "Boss(200)")
                    .replace("blink one", "blink two");
                folder.save("main.tern", &text)
            }
            _ => HookActions::default(),
        })
    }
    play(
        "kept_handles",
        &[("main.tern", V1)],
        headless(12),
        hook,
        |printed, _| {
            let printed = lines(printed);
            assert!(
                printed[0].contains("blink two") && printed[0].contains("shoot 200"),
                "{printed:#?}"
            );
            assert!(printed[0].ends_with("False"), "{printed:#?}");
            assert_eq!(printed[1], "[] True", "{printed:#?}");
        },
    );
}

#[test]
fn an_entry_put_into_a_list_that_a_loop_reads_leaves_the_others_as_they_were() {
    const V1: &str = "\
import te
class Enemy(te.Node):
    def __init__(self, name, hp):
        super().__init__()
        self.name = name
        self.hp = hp
class Item:
    def __init__(self, name):
        self.name = name
        self.uses = 0
app = te.App()
world = app.root
enemies = []
for name, hp in [('orc', 100), ('bat', 20), ('rat', 5)]:
    enemies.append(world.add(Enemy(name, hp)))
coins = []
for i in range(3):
    coins.append(world.add(te.Node('c%d' % i)))
bag = []
for name in ['key', 'map']:
    bag.append(Item(name))
n = 0
class Ctl(te.Node):
    def update(self, dt):
        global n
        n += 1
        if n == 2:
            enemies[0].hp -= 90
            bag[0].uses = 7
        print([(e.name, e.hp) for e in enemies], [c.name for c in coins],
              [(i.name, i.uses) for i in bag], len(world.children))
world.add(Ctl())
app.run()
";
    fn hook() -> Hook {
        Box::new(|frame, _, folder| match frame {
            3 => {
                let text = V1
                    .replace("[('orc'", "[('imp', 7), ('orc'")
                    .replace("range(3)", "range(5)")
                    .replace("['key', 'map']", "['pen', 'key', 'map']");
                folder.save("main.tern", &text)
            }
            _ => HookActions::default(),
        })
    }
    play(
        "inserted",
        &[("main.tern", V1)],
        headless(6),
        hook,
        |printed, _| {
            let printed = lines(printed);
            let enemies = "[('orc', 10), ('bat', 20), ('rat', 5), ('imp', 7)]";
            let coins = "['c0', 'c1', 'c2', 'c3', 'c4']";
            assert!(
                printed[5].starts_with(&format!("{enemies} {coins} ")),
                "{printed:#?}"
            );
            assert!(
                // A list that is filled with plain objects keeps what it has.
                printed[5].ends_with("[('key', 7), ('map', 0)] 10"),
                "{printed:#?}"
            );
        },
    );
}

// ----- Permissions across F5 -----

#[test]
fn a_limited_program_stays_limited_after_f5() {
    const PROJECT: &str = "[permissions]\nfiles = [\".\"]\n";
    // The first run removes the project file, which `files` allows, and F5 starts it again.
    const MAIN: &str = "\
import os
import te
if not os.path.exists('{dir}/removed'):
    open('{dir}/removed', 'w').close()
    os.remove('{dir}/tern.toml')
    te.run(lambda dt: None)
else:
    try:
        open('{dir}.outside', 'w').close()
        found = 'written'
    except PermissionError:
        found = 'refused'
    with open('{dir}/found', 'w') as out:
        out.write(found)
";
    fn hook() -> Hook {
        let press = |key| HookActions {
            events: vec![Event::Key(KeyEvent::press(key))],
            ..HookActions::default()
        };
        // F2 opens the console, from which F5 starts the program again.
        Box::new(move |frame, _, _| match frame {
            2 => press(Key::F(2)),
            4 => press(Key::F(5)),
            _ => {
                assert!(frame < 1000, "F5 did not start the program again");
                HookActions::default()
            }
        })
    }
    play(
        "limited-after-f5",
        &[("tern.toml", PROJECT), ("main.tern", MAIN)],
        ON_TERMINAL,
        hook,
        |_, folder| {
            let outside = PathBuf::from(format!("{}.outside", folder.0.display()));
            let written = outside.exists();
            let _ = std::fs::remove_file(&outside);
            let found = std::fs::read_to_string(folder.0.join("found"));
            assert_eq!(found.ok().as_deref(), Some("refused"));
            assert!(!written);
            assert!(!folder.0.join("tern.toml").exists());
        },
    );
}
