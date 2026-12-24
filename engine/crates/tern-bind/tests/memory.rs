//! The pictures, shapes and sounds that the engine holds for a script count against the memory
//! limit of the script, once each, and the collector knows their size.

use std::path::{Path, PathBuf};

use te_api::config::CliOptions;
use te_api::project::Project;
use te_api::{Launch, Shared};
use tern_lang::{MemoryStats, SCRIPT_STACK_SIZE, SharedBuffer, Vm};

const LIMIT: usize = 100 << 20;

/// An empty project folder of its own for one test.
fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("memory-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    folder
}

/// Runs a script headless in `folder` under [`LIMIT`], for at most `frames` frames. Gives what it
/// printed and the memory at its end.
fn run(folder: PathBuf, frames: u64, source: String) -> (String, MemoryStats) {
    let work = move || {
        let path = folder.join("main.tern");
        std::fs::write(&path, &source).expect("the script");
        let mut launch = Launch::headless(Project::of_script(&path).expect("a project"));
        launch.options = CliOptions {
            headless: true,
            frames: Some(frames),
            ..CliOptions::default()
        };
        let shared = Shared::new(launch);
        let out = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(out.clone()));
        vm.set_memory_limit(Some(LIMIT));
        tern_bind::register(&mut vm, shared);
        let name = path.display().to_string();
        let module = tern_lang::parse(&source, &name).expect("it parses");
        let program = tern_lang::compile(&module).expect("it compiles");
        if let Err(error) = vm.run(&program, &name, &source) {
            panic!("{error}\n{}", out.text());
        }
        (out.text(), vm.memory())
    };
    std::thread::Builder::new()
        .stack_size(SCRIPT_STACK_SIZE)
        .spawn(work)
        .expect("a thread")
        .join()
        .expect("the script passes")
}

/// A script that keeps what `make` gives, 4 MB or so each, until memory runs out: it must, well
/// before the 200 that it asks for.
fn kept(name: &str, make: &str) {
    let source = format!(
        "import te\n\
         def make(i):\n\
         {make}\
         x = []\n\
         try:\n\
         \x20   for i in range(200):\n\
         \x20       x.append(make(i))\n\
         except MemoryError:\n\
         \x20   n = len(x)\n\
         \x20   x.clear()\n\
         \x20   print(10 <= n <= 40 or n)\n"
    );
    assert_eq!(run(folder(name), 1, source).0, "True\n", "{name}");
}

#[test]
fn images_that_are_kept_run_out_of_memory() {
    kept("new", "    return te.Image.new(1000, 1000, te.RED)\n");
    kept(
        "crop",
        "    return te.Image.new(1, 1, te.RED).crop(0, 0, 1000, 1000)\n",
    );
    kept(
        "scaled",
        "    return te.Image.new(1, 1, te.RED).scaled(1000, 1000)\n",
    );
}

#[test]
fn meshes_that_are_kept_run_out_of_memory() {
    kept("mesh", "    return te.Mesh.sphere(1.0, 500)\n");
}

/// What only a node, a material or a sheet uses counts too.
#[test]
fn what_the_engine_holds_counts() {
    let image = "te.Image.new(1000, 1000, te.RED)";
    let holders = [
        ("billboard", format!("te.Billboard(texture={image})")),
        ("material", format!("te.Material(texture={image})")),
        (
            "node-material",
            format!("te.MeshInstance(material=te.Material(texture={image}))"),
        ),
        (
            "node-mesh",
            "te.MeshInstance(mesh=te.Mesh.sphere(1.0, 500))".to_string(),
        ),
        ("sheet", format!("te.SpriteSheet({image}, 8, 8)")),
        ("grid", format!("te.GridMap(['1'], walls=[{image}])")),
        ("sky", format!("te.Environment(sky=({image},) * 6)")),
    ];
    for (name, make) in holders {
        kept(name, &format!("    return {make}\n"));
    }
    // A sheet, a material and a node keep what they are given later, too.
    for (name, holder, property) in [
        ("later-material", "te.Material()", "texture"),
        ("later-billboard", "te.Billboard()", "texture"),
    ] {
        kept(
            name,
            &format!(
                "    h = {holder}\n    h.{property} = te.Image.new(1000, 1000, te.RED)\n    return h\n"
            ),
        );
    }
}

/// What is replaced or dropped is let go.
#[test]
fn what_is_no_longer_used_is_free() {
    let source = "import te\n\
        b = te.Billboard()\n\
        m = te.Material()\n\
        n = te.MeshInstance()\n\
        e = te.Environment()\n\
        for i in range(60):\n\
        \x20   b.texture = te.Image.new(1000, 1000, te.RED)\n\
        \x20   m.texture = te.Image.new(1000, 1000, te.RED)\n\
        \x20   n.mesh = te.Mesh.sphere(1.0, 500)\n\
        \x20   n.material = te.Material(texture=te.Image.new(1000, 1000, te.RED))\n\
        \x20   e.sky = (te.Image.new(500, 500, te.RED),) * 6\n\
        img = te.Image.new(8, 8, te.RED)\n\
        mesh = te.Mesh.cube()\n\
        b.texture = img\n\
        m.texture = img\n\
        n.mesh = mesh\n\
        n.material = m\n\
        print(b.texture is img, m.texture is img, n.mesh is mesh, n.material is m)\n\
        b.texture = None\n\
        e.sky = None\n\
        print(b.texture, m.texture is img)\n";
    let (printed, _) = run(folder("replaced"), 1, source.to_string());
    assert_eq!(printed, "True True True True\nNone True\n");
}

/// The pictures that a callback drops are collected while the window runs.
#[test]
fn images_made_every_frame_are_collected() {
    let source = "import te\n\
        def draw():\n\
        \x20   te.image(te.Image.new(1024, 1024, te.BLUE), 0, 0)\n\
        te.run(draw=draw)\n";
    let (_, memory) = run(folder("frames"), 100, source.to_string());
    // 400 MB were made under a limit of 100.
    assert!(memory.collections >= 4, "{memory:?}");
    assert!(
        memory.live_bytes + memory.allocated_bytes < LIMIT,
        "{memory:?}"
    );
}

/// The images of one file are one picture in memory, and count as one.
#[test]
fn a_file_loaded_many_times_counts_once() {
    let folder = folder("shared");
    let red = te_gfx::Framebuffer::filled(1000, 1000, te_gfx::Rgba::rgb(255, 0, 0));
    te_gfx::io::save_png(&red, folder.join("big.png")).expect("a picture");
    let source = "import te\n\
        x = [te.Image.load('big.png') for i in range(200)]\n\
        print(len(x))\n\
        x[0].set(0, 0, te.BLUE)\n\
        print(x[0].get(0, 0) == te.BLUE, x[1].get(0, 0) != te.BLUE)\n";
    let (printed, _) = run(folder, 1, source.to_string());
    assert_eq!(printed, "200\nTrue True\n");
}

#[test]
fn sounds_that_are_kept_run_out_of_memory() {
    let folder = folder("sounds");
    // Ten seconds of silence in mono, some 4 MB once decoded.
    let (rate, frames) = (48_000u32, 480_000u32);
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&(frames * 2).to_le_bytes());
    wav.resize(wav.len() + frames as usize * 2, 0);
    for i in 0..60 {
        std::fs::write(folder.join(format!("{i}.wav")), &wav).expect("a sound");
    }
    let source = "import te\n\
        x = []\n\
        try:\n\
        \x20   for i in range(60):\n\
        \x20       x.append(te.Sound.load(f'{i}.wav'))\n\
        except MemoryError:\n\
        \x20   n = len(x)\n\
        \x20   x.clear()\n\
        \x20   print(10 <= n <= 40 or n)\n";
    assert_eq!(run(folder, 1, source.to_string()).0, "True\n");
}
