//! What `tern run` and `tern repl` share: the machine they set up, Ctrl+C and the memory limit.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tern_lang::Vm;

/// The memory that the objects of a script may take, unless the command says otherwise.
pub const DEFAULT_MEMORY_LIMIT: &str = "1G";

/// The code the script is stopped with after Ctrl+C.
const CTRL_C: u32 = 130;

/// Ctrl+C was pressed and the script has not been stopped for it yet.
static PRESSED: AtomicBool = AtomicBool::new(false);
/// Ctrl+C pressed again and again while nothing stops.
static IGNORED: AtomicU32 = AtomicU32::new(0);
/// Another program has the terminal (see [`away`]).
static AWAY: AtomicBool = AtomicBool::new(false);

/// A size such as `512M` or `2G`, in bytes; `0` is no limit.
pub fn parse_size(text: &str) -> Result<usize, String> {
    let lower = text.trim().to_ascii_lowercase();
    let digits = lower.trim_end_matches('b');
    let (number, unit) = match digits.char_indices().last() {
        Some((at, 'k')) => (&digits[..at], 1 << 10),
        Some((at, 'm')) => (&digits[..at], 1 << 20),
        Some((at, 'g')) => (&digits[..at], 1 << 30),
        _ => (digits, 1),
    };
    number
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .ok_or_else(|| format!("'{text}' is not a size: write something like 512M or 2G, or 0"))
}

/// Makes Ctrl+C stop the running script instead of the process. A third press with nothing
/// stopping ends the process, so that there is always a way out.
pub fn catch_ctrl_c() {
    let installed = ctrlc::set_handler(|| {
        if AWAY.load(Ordering::SeqCst) {
            return;
        }
        if PRESSED.swap(true, Ordering::SeqCst) && IGNORED.fetch_add(1, Ordering::SeqCst) >= 1 {
            std::process::exit(CTRL_C as i32);
        }
    });
    if let Err(e) = installed {
        let _ = writeln!(
            io::stderr(),
            "warning: Ctrl+C will not stop the script cleanly: {e}"
        );
    }
}

/// While another program runs in this terminal, Ctrl+C is its business: this process, which the
/// system tells too, does nothing with it until the value is dropped.
pub fn away() -> Away {
    AWAY.store(true, Ordering::SeqCst);
    Away
}

/// See [`away`].
pub struct Away;

impl Drop for Away {
    fn drop(&mut self) {
        forget_ctrl_c();
        AWAY.store(false, Ordering::SeqCst);
    }
}

/// Whether Ctrl+C arrived since the last time this was asked.
pub fn take_ctrl_c() -> bool {
    let pressed = PRESSED.load(Ordering::Relaxed);
    if pressed {
        forget_ctrl_c();
    }
    pressed
}

/// Forgets a Ctrl+C that arrived while no script was running.
pub fn forget_ctrl_c() {
    PRESSED.store(false, Ordering::SeqCst);
    IGNORED.store(0, Ordering::SeqCst);
}

/// The folder with a `tern.toml` that the folder is in, itself included.
pub fn project_root(folder: &Path) -> Option<PathBuf> {
    // A packed game is its own project: nothing above its folder is looked at.
    if let Some(game) = te_pak::game().filter(|game| game.name_of(&folder.join(".")).is_some()) {
        return Some(game.root().to_path_buf());
    }
    let absolute = std::path::absolute(if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    })
    .ok()?;
    absolute
        .ancestors()
        .find(|dir| dir.join("tern.toml").is_file())
        .map(Path::to_path_buf)
}

/// A machine that imports the files next to the script and in its project, stops on Ctrl+C and
/// has a memory limit.
pub fn machine(out: Box<dyn Write>, folder: &Path, memory_limit: usize) -> Vm {
    let mut vm = Vm::new(out);
    vm.set_import_roots(Some(folder), project_root(folder).as_deref());
    vm.set_memory_limit((memory_limit != 0).then_some(memory_limit));
    vm.set_interrupt_hook(
        1000,
        Box::new(|| {
            PRESSED.load(Ordering::Relaxed).then(|| {
                forget_ctrl_c();
                CTRL_C
            })
        }),
    );
    vm
}
