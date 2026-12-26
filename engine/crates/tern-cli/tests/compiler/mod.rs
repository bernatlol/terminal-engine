//! Building a plugin written in C with the compiler of the system, for the tests that load one.
//!
//! Without a C compiler they say that they are skipped; with `TE_REQUIRE_CC=1`, which
//! `scripts/check.sh` sets, they fail instead. `TERN_TEST_CC` names a compiler of the GCC or Clang
//! kind to use.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

/// The root of the repository.
pub fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Whether the machine a compiler says it builds for has this processor. Apple calls `aarch64`
/// `arm64`.
fn for_this_processor(machine: &str) -> bool {
    let named = machine.trim().split('-').next().unwrap_or_default();
    let named = if named == "arm64" { "aarch64" } else { named };
    named == std::env::consts::ARCH
}

/// A compiler that makes libraries for this machine, if there is one.
fn compiler() -> Option<&'static str> {
    static FOUND: OnceLock<Option<String>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let named = std::env::var("TERN_TEST_CC").ok();
            let usual: &[&str] = if cfg!(windows) {
                &["gcc", "clang", "x86_64-w64-mingw32-gcc"]
            } else {
                &["cc", "gcc", "clang"]
            };
            let candidates: Vec<String> = match named {
                Some(named) => vec![named],
                None => usual.iter().map(|name| name.to_string()).collect(),
            };
            // One of another processor makes libraries that cannot be loaded.
            candidates.into_iter().find(|name| {
                Command::new(name)
                    .arg("-dumpmachine")
                    .output()
                    .is_ok_and(|said| {
                        said.status.success()
                            && for_this_processor(&String::from_utf8_lossy(&said.stdout))
                    })
            })
        })
        .as_deref()
}

/// Whether the test can build plugins, saying so when it cannot.
pub fn can_build() -> bool {
    if compiler().is_some() {
        return true;
    }
    assert!(
        std::env::var_os("TE_REQUIRE_CC").is_none(),
        "TE_REQUIRE_CC is set and there is no C compiler"
    );
    // Written past the capture of the test runner, so that it is seen.
    let test = std::thread::current();
    let _ = writeln!(
        std::io::stderr(),
        "SKIPPED {}: no C compiler to build a plugin with (set TERN_TEST_CC to one)",
        test.name().unwrap_or("a test")
    );
    false
}

/// Builds `source` into the library `to`.
pub fn build(source: &Path, to: &Path, defines: &[&str]) {
    let compiler = compiler().expect("can_build said so");
    std::fs::create_dir_all(to.parent().expect("a folder")).expect("a folder");
    let mut command = Command::new(compiler);
    command.args(["-shared", "-O1", "-Wall", "-Wextra"]);
    if cfg!(windows) {
        // All it needs is in itself or in Windows: nothing is looked for elsewhere.
        if !compiler.contains("clang") {
            command.arg("-static-libgcc");
        }
    } else {
        command.arg("-fPIC");
    }
    command.args(defines.iter().map(|define| format!("-D{define}")));
    let built = command
        .arg("-I")
        .arg(repository().join("include"))
        .arg(source)
        .arg("-o")
        .arg(to)
        .output()
        .expect("the compiler runs");
    assert!(built.status.success(), "{compiler}: {}", said(&built));
}

pub fn said(output: &Output) -> String {
    format!(
        "exit {:?}\n{}{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
