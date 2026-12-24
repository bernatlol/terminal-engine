//! Programs of several files: each folder of `tests/lang/modules` is one, whose `main.tern` imports
//! the others. It must print the same, and fail the same way, in Tern and in CPython, which runs a
//! copy with the files named `.py`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use common::{Report, repository};

fn programs() -> Vec<PathBuf> {
    let directory = repository().join("tests/lang/modules");
    let mut folders: Vec<PathBuf> = std::fs::read_dir(&directory)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", directory.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.join("main.tern").is_file())
        .collect();
    folders.sort();
    assert!(folders.len() >= 20, "the programs are missing");
    folders
}

fn copy_folder(from: &Path, to: &Path, extension: &str) {
    std::fs::create_dir_all(to).expect("a folder");
    for entry in std::fs::read_dir(from).expect("the folder is read") {
        let entry = entry.expect("an entry");
        let path = entry.path();
        if path.is_dir() {
            copy_folder(&path, &to.join(entry.file_name()), extension);
        } else {
            let mut name = to.join(entry.file_name());
            if name.extension().is_some_and(|e| e == "tern") {
                name.set_extension(extension);
            }
            std::fs::copy(&path, name).expect("a file is copied");
        }
    }
}

/// Takes out of the report what only says where the copy was.
fn normalize(report: Report, folder: &Path) -> Report {
    let prefix = format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR);
    let clean = |text: String| {
        text.replace("\r\n", "\n")
            .replace(&prefix, "")
            .replace(".py\"", ".tern\"")
            .replace(".py)", ".tern)")
            .replace(".py'", ".tern'")
            .replace('\\', "/")
    };
    Report {
        stdout: clean(report.stdout),
        stderr: clean(report.stderr),
        status: report.status,
    }
}

fn run_tern(folder: &Path, gc_stress: bool) -> Report {
    let folder = folder.to_path_buf();
    let report = std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn({
            let folder = folder.clone();
            move || {
                let path = folder.join("main.tern");
                let source = std::fs::read_to_string(&path).expect("main.tern");
                let name = path.display().to_string();
                let module = tern_lang::parse(&source, &name).expect("it parses");
                let program = tern_lang::compile(&module).expect("it compiles");
                let output = tern_lang::SharedBuffer::default();
                let mut vm = tern_lang::Vm::new(Box::new(output.clone()));
                vm.set_import_roots(Some(&folder), None);
                vm.set_gc_stress(gc_stress);
                let (stderr, status) = match vm.run(&program, &name, &source) {
                    Ok(()) => (String::new(), 0),
                    Err(e) => {
                        let mut text = e.to_string();
                        let status = e.exit_status();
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
            }
        })
        .expect("a thread")
        .join()
        .expect("the program does not panic");
    normalize(report, &folder)
}

#[test]
fn programs_of_several_files_behave_as_in_cpython() {
    let python = common::python();
    let temporary = Path::new(env!("CARGO_TARGET_TMPDIR")).join("modules");
    let _ = std::fs::remove_dir_all(&temporary);
    let mut failures = Vec::new();
    for program in programs() {
        let name = program.file_name().expect("a folder").to_string_lossy();
        let ours_folder = temporary.join("tern").join(&*name);
        copy_folder(&program, &ours_folder, "tern");
        let ours = run_tern(&ours_folder, false);
        if run_tern(&ours_folder, true) != ours {
            failures.push(format!(
                "{name}: differs with the collector running all the time"
            ));
        }
        let Some(python) = python else {
            continue;
        };
        let theirs_folder = temporary.join("python").join(&*name);
        copy_folder(&program, &theirs_folder, "py");
        let theirs_folder = theirs_folder.canonicalize().expect("the copy is there");
        // Not `-I`, which leaves the folder of the script out of the path.
        let output = python
            .command()
            .args(["-E", "-s", "-B", "-X", "utf8", "-X", "no_debug_ranges"])
            .arg(theirs_folder.join("main.py"))
            .stdin(Stdio::null())
            .output()
            .expect("CPython runs");
        let theirs = normalize(
            Report {
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                status: output.status.code().unwrap_or(-1),
            },
            &theirs_folder,
        );
        if ours != theirs {
            failures.push(format!(
                "{name}\n--- tern (status {})\n{}{}\n--- cpython (status {})\n{}{}",
                ours.status, ours.stdout, ours.stderr, theirs.status, theirs.stdout, theirs.stderr
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
