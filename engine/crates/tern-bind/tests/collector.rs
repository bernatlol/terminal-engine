//! The scripts of `tests/engine/` with the garbage collector run at every chance, in a machine of
//! the test's own: an object of the engine that a native forgets to hold is freed under its feet.

use std::path::{Path, PathBuf};

use te_api::config::CliOptions;
use te_api::project::Project;
use te_api::{Launch, Shared};
use tern_lang::{SCRIPT_STACK_SIZE, SharedBuffer, Vm};

fn scripts() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/engine")
}

/// Runs `tests/engine/<name>.tern` headless and compares what it prints with `<name>.out`.
fn script(name: &'static str, frames: u64, keys: Option<&'static str>, size: Option<(u16, u16)>) {
    let run = move || {
        let folder = scripts();
        let path = folder.join(format!("{name}.tern"));
        let source = std::fs::read_to_string(&path).expect("the script");
        let project = Project::of_script(&path).expect("a project");
        let mut launch = Launch::headless(project);
        launch.options = CliOptions {
            headless: true,
            frames: Some(frames),
            keys: keys.map(str::to_string),
            size,
            allow_files: vec![folder.join("../../examples/assets")],
            ..CliOptions::default()
        };
        // What a script saves stays out of the user's folder, and every run starts without it.
        let data = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("collector-{name}"));
        let _ = std::fs::remove_dir_all(&data);
        launch.data_dir = Some(data);
        let shared = Shared::new(launch);
        let out = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(out.clone()));
        vm.set_gc_stress(true);
        vm.set_random_seed(0);
        tern_bind::register(&mut vm, shared);
        let file = format!("{name}.tern");
        let module = tern_lang::parse(&source, &file).expect("it parses");
        let program = tern_lang::compile(&module).expect("it compiles");
        if let Err(error) = vm.run(&program, &file, &source) {
            panic!("{name}: {error}\n{}", out.text());
        }
        let wanted = std::fs::read_to_string(folder.join(format!("{name}.out"))).expect("output");
        assert_eq!(
            out.text(),
            wanted.replace("\r\n", "\n"),
            "what {name} prints"
        );
    };
    std::thread::Builder::new()
        .stack_size(SCRIPT_STACK_SIZE)
        .spawn(run)
        .expect("a thread")
        .join()
        .expect("the script passes");
}

#[test]
fn math() {
    script("math", 1, None, None);
}

#[test]
fn nodes() {
    script("nodes", 20_000, None, None);
}

#[test]
fn time_and_signals() {
    script("timing", 20_000, None, None);
}

#[test]
fn input() {
    let keys = "1:space,3:x,5:click@3,4";
    script("input", 9, Some(keys), Some((60, 20)));
}

#[test]
fn pictures() {
    script("pictures", 1, None, Some((80, 30)));
}

#[test]
fn three_dimensions() {
    script("scene3d", 6, None, Some((80, 30)));
}

#[test]
fn grid_maps() {
    script("grid", 2, None, Some((60, 24)));
}

#[test]
fn screen() {
    script("screen", 20_000, None, None);
}

#[test]
fn nodes_2d_and_physics() {
    script("nodes2d", 40, None, Some((60, 20)));
}

#[test]
fn platformer() {
    let keys = "1:+right,25:space,130:space,178:space,258:-right,259:+left,299:-left";
    script("platformer", 316, Some(keys), Some((80, 32)));
}

#[test]
fn options_menu() {
    let keys = "2:tab,3:right,4:right,5:tab,6:space,7:tab,8:h,9:i,10:enter,11:tab,12:enter,\
                14:esc,16:enter,18:enter,22:f1,25:down,26:enter,30:f1,33:esc,36:f4,37:f4,40:f1";
    script("menu", 60, Some(keys), Some((60, 22)));
}

#[test]
fn notes_list() {
    let keys = "2:m,3:i,4:l,5:k,6:enter,8:e,9:g,10:g,11:s,12:enter,14:t,15:e,16:a,17:tab,\
                18:enter,20:tab,21:up,22:enter,26:tab,27:enter,30:enter";
    script("notes", 60, Some(keys), Some((60, 16)));
}

#[test]
fn every_widget() {
    let keys =
        "2:x,3:tab,5:space,6:tab,7:down,8:enter,10:tab,11:down,12:enter,13:tab,14:right,20:f1";
    script("widgets", 30, Some(keys), Some((60, 24)));
}

#[test]
fn deliveries_callbacks_and_tweens() {
    script("corners", 40, Some("3:ctrl+s"), Some((60, 20)));
}

#[test]
fn names_copies_and_signals() {
    script("details", 2000, None, None);
}
