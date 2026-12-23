//! Differential test: tern and CPython must build the same tree, with the same positions, for every
//! program of `tests/lang/parse`.

mod common;

use tern_lang::{dump_module, parse};

fn ours(source: &str, name: &str) -> String {
    match parse(source, name) {
        Ok(module) => dump_module(&module, true),
        Err(errors) => panic!("{}", errors[0].render(source)),
    }
}

#[test]
fn trees_match_cpython() {
    let Some(python) = common::python() else {
        return;
    };
    let files = common::corpus();
    let args: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    let theirs = common::run_dump_script(python, &args, b"");
    // Each dump starts after a "=== N" line.
    let mut dumps: Vec<String> = Vec::new();
    for line in theirs.split_inclusive('\n') {
        if line.strip_prefix("=== ").is_some() {
            dumps.push(String::new());
        } else if let Some(dump) = dumps.last_mut() {
            dump.push_str(line);
        }
    }
    assert_eq!(dumps.len(), files.len());

    let mut lines = 0;
    for (file, theirs) in files.iter().zip(&dumps) {
        let source = std::fs::read_to_string(file).expect("readable corpus file");
        let name = file.display().to_string();
        let ours = ours(&source, &name);
        for (number, (a, b)) in ours.lines().zip(theirs.lines()).enumerate() {
            assert_eq!(
                a,
                b,
                "{name}: dump line {} differs (left is tern)",
                number + 1
            );
        }
        assert_eq!(ours.lines().count(), theirs.lines().count(), "{name}");
        lines += ours.lines().count();
    }
    println!("compared {} files, {lines} lines of tree", files.len());
}

#[test]
fn every_line_ending_gives_the_same_tree() {
    for file in common::corpus() {
        let source = std::fs::read_to_string(&file).expect("readable corpus file");
        let name = file.display().to_string();
        let unix = source.replace("\r\n", "\n");
        let module = parse(&unix, &name).expect("valid corpus file");
        for newline in ["\r\n", "\r"] {
            let converted = unix.replace('\n', newline);
            let other = parse(&converted, &name)
                .unwrap_or_else(|e| panic!("{name} with {newline:?}: {}", e[0]));
            assert_eq!(module, other, "{name} with {newline:?}");
        }
        let marked = format!("\u{feff}{unix}");
        let other = parse(&marked, &name).expect("a byte order mark is skipped");
        assert_eq!(
            dump_module(&module, true),
            dump_module(&other, true),
            "{name}"
        );
    }
}
