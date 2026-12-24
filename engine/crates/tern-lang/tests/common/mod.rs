//! Shared helpers: running CPython for the differential tests.

// Each test binary uses a different part of this module.
#![allow(dead_code)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The programs of `tests/lang/parse`, sorted by name.
pub fn corpus() -> Vec<PathBuf> {
    let directory = repository().join("tests/lang/parse");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", directory.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "tern" || e == "py"))
        .collect();
    files.sort();
    assert!(files.len() >= 10, "the corpus is missing");
    files
}

/// The CPython that Tern follows: its behaviour, its messages and its Unicode tables are those of
/// this version.
const CPYTHON: (u32, u32) = (3, 14);

/// How to start CPython: a program and the arguments that pick the version.
#[derive(Clone, Copy, Debug)]
pub struct Python {
    program: &'static str,
    selector: &'static [&'static str],
}

impl Python {
    pub fn command(self) -> Command {
        let mut command = Command::new(self.program);
        command.args(self.selector);
        command
    }
}

fn find_python() -> Option<Python> {
    let candidates: [Python; 4] = [
        ("python", &[] as &[&str]),
        ("python3", &[]),
        ("python3.14", &[]),
        // The Windows launcher.
        ("py", &["-3.14"]),
    ]
    .map(|(program, selector)| Python { program, selector });
    let probe = format!(
        "import sys; sys.exit(sys.version_info[:2] != ({}, {}))",
        CPYTHON.0, CPYTHON.1
    );
    candidates.into_iter().find(|python| {
        python
            .command()
            .args(["-I", "-c", &probe])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// Whether the environment says that the comparisons with CPython must run.
fn cpython_required() -> bool {
    ["CI", "TE_REQUIRE_CPYTHON"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// CPython 3.14, if there is one. Without it the comparisons are skipped, except when `CI` or
/// `TE_REQUIRE_CPYTHON` is set: then the test fails, so that nothing passes without being compared.
pub fn python() -> Option<Python> {
    let found = find_python();
    if found.is_none() {
        let missing = format!("CPython {}.{} is not available", CPYTHON.0, CPYTHON.1);
        assert!(
            !cpython_required(),
            "{missing}, and CI or TE_REQUIRE_CPYTHON asks for the comparison"
        );
        eprintln!("SKIPPED: {missing}");
    }
    found
}

/// Runs `tests/dump_ast.py` and returns what it printed.
pub fn run_dump_script(python: Python, args: &[String], input: &[u8]) -> String {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/dump_ast.py");
    let mut child = python
        .command()
        .env("PYTHONIOENCODING", "utf-8")
        .arg("-X")
        .arg("utf8")
        .arg(script)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("CPython starts");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input)
        .expect("CPython reads its input");
    let output = child.wait_with_output().expect("CPython finishes");
    assert!(output.status.success(), "dump_ast.py failed");
    String::from_utf8(output.stdout)
        .expect("the dump is UTF-8")
        .replace("\r\n", "\n")
}

/// What a script did: what it printed, and whether it stopped with an error, with the last line of
/// the message.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub stdout: String,
    /// `None` when the script finished; else the last line of its error (`ZeroDivisionError: ...`).
    pub error: Option<String>,
}

/// The scripts of a folder under `tests/lang`, sorted by name.
pub fn scripts(folder: &str) -> Vec<PathBuf> {
    let directory = repository().join("tests/lang").join(folder);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", directory.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "tern"))
        .collect();
    files.sort();
    files
}

/// Everything that running a script leaves: what `tern run` and `python` show and return.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
}

/// Runs a script in a Tern machine on a thread with a roomy stack, as `tern run` does.
pub fn report_of_tern(source: &str, name: &str, gc_stress: bool) -> Report {
    let (source, name) = (source.to_string(), name.to_string());
    std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(move || {
            let program = tern_lang::parse(&source, &name)
                .map_err(|errors| Box::new(errors[0].clone()))
                .and_then(|module| tern_lang::compile(&module));
            let program = match program {
                Ok(program) => program,
                // Nothing runs, as in CPython: only the message is left to compare.
                Err(error) => {
                    return Report {
                        stdout: String::new(),
                        stderr: format!("{}: {}\n", error.kind, error.message),
                        status: 1,
                    };
                }
            };
            let output = tern_lang::SharedBuffer::default();
            let mut vm = tern_lang::Vm::new(Box::new(output.clone()));
            vm.set_gc_stress(gc_stress);
            let (stderr, status) = match vm.run(&program, &name, &source) {
                Ok(()) => (String::new(), 0),
                Err(e) => {
                    let mut text = e.to_string();
                    let status = e.exit_status();
                    // An uncaught `SystemExit` may have nothing to say.
                    if status.is_none() || !text.is_empty() {
                        text.push('\n');
                    }
                    (text, status.unwrap_or(1))
                }
            };
            Report {
                stdout: output.text(),
                stderr,
                status,
            }
        })
        .expect("a thread")
        .join()
        .expect("the script does not panic")
}

/// What a script did: its output and the last line of its error.
pub fn run_tern(source: &str, name: &str, gc_stress: bool) -> Outcome {
    let report = report_of_tern(source, name, gc_stress);
    Outcome {
        stdout: report.stdout,
        // `SystemExit(0)` ends a script without an error.
        error: (report.status != 0).then(|| last_line(&report.stderr)),
    }
}

pub fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .to_string()
}

/// Runs a script with CPython without the `^^^^` marker lines of its tracebacks, which Tern does
/// not print, and with the file named as the one Tern was given.
pub fn report_of_python(python: Python, path: &std::path::Path) -> Report {
    // Spelled as CPython names it in its tracebacks: on Windows it applies `..` and writes `\`.
    let path = &std::path::absolute(path).expect("an absolute path");
    let output = python
        .command()
        .args(["-I", "-X", "utf8", "-X", "no_debug_ranges"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .expect("CPython runs");
    let name = path.file_name().expect("a file").to_string_lossy();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    Report {
        stdout: text(&output.stdout),
        stderr: text(&output.stderr).replace(&*path.display().to_string(), &name),
        status: status_of(output.status),
    }
}

/// The exit status as a shell shows it. CPython ends an uncaught `KeyboardInterrupt` as Ctrl+C
/// would: by the signal SIGINT, or on Windows with `STATUS_CONTROL_C_EXIT`. Both are 130.
fn status_of(status: std::process::ExitStatus) -> i32 {
    const INTERRUPTED: i32 = 130;
    #[cfg(unix)]
    if std::os::unix::process::ExitStatusExt::signal(&status) == Some(2) {
        return INTERRUPTED;
    }
    match status.code() {
        Some(code) if cfg!(windows) && code as u32 == 0xC000_013A => INTERRUPTED,
        code => code.unwrap_or(-1),
    }
}

/// Runs a script with CPython the way `scripts/diff_python.ps1` does.
pub fn run_python(python: Python, path: &std::path::Path) -> Outcome {
    let output = python
        .command()
        .args(["-I", "-X", "utf8"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .expect("CPython runs");
    Outcome {
        stdout: String::from_utf8(output.stdout)
            .expect("the output is UTF-8")
            .replace("\r\n", "\n"),
        error: (!output.status.success())
            .then(|| last_line(&String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"))),
    }
}
