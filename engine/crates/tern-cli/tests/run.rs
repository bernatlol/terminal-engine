//! `tern run` as a program: what it does with its streams and its exit code.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Writes a script of this test run and returns its path.
fn script(name: &str, source: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, source).expect("the script is written");
    path
}

/// The traceback cannot be written when whoever read standard error is gone. The script still failed.
#[test]
fn a_failing_script_exits_with_1_when_standard_error_is_closed() {
    let path = script("closed_stderr.tern", "input()\nprint(1 // 0)\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_tern"))
        .arg("run")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("tern starts");
    // The script waits for a line, so the pipe is closed before anything is written to it.
    drop(child.stderr.take());
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(b"\n")
        .expect("the script reads its line");
    assert_eq!(child.wait().expect("tern finishes").code(), Some(1));
}

/// A script that fills the memory fails with `MemoryError`: a list, a tuple or the heap that grows
/// asks for the room first, where growing without asking would abort the process.
#[cfg(target_os = "linux")]
#[test]
fn running_out_of_memory_is_a_memory_error() {
    for (name, source) in [
        ("extend_itself", "a = [0]\nwhile True:\n    a += a\n"),
        ("add_tuples", "a = (0,)\nwhile True:\n    a = a + a\n"),
        (
            "add_lists",
            "a = [0]\nwhile True:\n    b = a + a\n    a = b\n",
        ),
        (
            "extend_by_chunks",
            "a = []\nchunk = [0] * 100000\nwhile True:\n    a.extend(chunk)\n",
        ),
        ("long_iterable", "a = list(map(abs, range(10**8)))\n"),
        ("many_objects", "a = list(map(str, range(10**8)))\n"),
    ] {
        let path = script(&format!("memory_{name}.tern"), source);
        // The address space is limited for the shell, and `tern` inherits it.
        let output = Command::new("sh")
            .arg("-c")
            .arg("ulimit -v 600000 && exec \"$0\" run \"$1\"")
            .arg(env!("CARGO_BIN_EXE_tern"))
            .arg(path)
            .output()
            .expect("the shell starts");
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{name}: {message}");
        assert!(message.contains("MemoryError"), "{name}: {message}");
    }
}

/// Everything after the script is its own, as with `python`; the options of `tern run` go before.
#[test]
fn the_arguments_after_the_script_are_in_sys_argv() {
    let path = script("argv.tern", "import sys\nprint(sys.argv[1:])\n");
    let output = Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(["run", "--memory-limit", "64M"])
        .arg(&path)
        .args(["a b", "-x", "--help", "--memory-limit", "2M", "--"])
        .output()
        .expect("tern runs");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        "['a b', '-x', '--help', '--memory-limit', '2M', '--']",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn an_uncaught_keyboard_interrupt_of_the_scripts_own_exits_as_ctrl_c_does() {
    let path = script(
        "own_interrupt",
        "class Stopped(KeyboardInterrupt):\n    pass\n\nraise Stopped(\"by hand\")\n",
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tern"))
        .arg("run")
        .arg(&path)
        .output()
        .expect("tern runs");
    assert_eq!(output.status.code(), Some(130));
}
