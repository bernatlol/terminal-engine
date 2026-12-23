//! Developer tool: prints the canonical tree of each file, in the format of `tests/dump_ast.py`.
//!
//! `cargo run -p tern-lang --example dump -- [--format | --round-trip] FILE...`
//! or, with many files, `-- [mode] --list FILE_WITH_PATHS`, or with many programs in one file
//! separated by U+0001, `-- [mode] --split FILE`.

use std::io::Write;

/// Parse, format and parse again must keep the tree and the comments, and formatting twice must not
/// change anything. The second check runs without the source, so every node is generated.
fn round_trip(module: &tern_lang::Module) -> Result<(), String> {
    let mut generated = module.clone();
    generated.source.clear();
    generated.comments.clear();
    for (mode, module) in [("kept", module), ("generated", &generated)] {
        let text = tern_lang::format_module(module);
        let again = tern_lang::parse(&text, "formatted")
            .map_err(|e| format!("{mode}: does not parse: {}\n{text}", e[0]))?;
        if again != *module {
            return Err(format!("{mode}: different tree\n{text}"));
        }
        let comments = |m: &tern_lang::Module| {
            let mut all: Vec<String> = m.comments.iter().map(|c| c.text.clone()).collect();
            all.sort();
            all
        };
        if comments(&again) != comments(module) {
            return Err(format!("{mode}: comments changed\n{text}"));
        }
        let twice = tern_lang::format_module(&again);
        if twice != text {
            return Err(format!("{mode}: not stable\n{text}---\n{twice}"));
        }
    }
    Ok(())
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mode = if args
        .first()
        .is_some_and(|a| a == "--format" || a == "--round-trip")
    {
        args.remove(0)
    } else {
        String::new()
    };
    // (name, source) of every program.
    let read = |path: &str| {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
    };
    let programs: Vec<(String, String)> = match args.first().map(String::as_str) {
        Some("--split") => read(args.get(1).map_or("", String::as_str))
            .split('\u{1}')
            .enumerate()
            .map(|(i, source)| (format!("program {i}"), source.to_string()))
            .collect(),
        Some("--list") => read(args.get(1).map_or("", String::as_str))
            .lines()
            .map(|path| (path.to_string(), read(path)))
            .collect(),
        _ => args.iter().map(|path| (path.clone(), read(path))).collect(),
    };
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for (number, (path, source)) in programs.iter().enumerate() {
        let _ = writeln!(out, "=== {number}");
        match tern_lang::parse(source, path) {
            Ok(module) if mode == "--format" => {
                let _ = write!(out, "{}", tern_lang::format_module(&module));
            }
            Ok(module) if mode == "--round-trip" => {
                if let Err(problem) = round_trip(&module) {
                    let _ = writeln!(out, "FAIL {path}: {problem}");
                }
            }
            Ok(module) => {
                let _ = write!(out, "{}", tern_lang::dump_module(&module, true));
            }
            Err(errors) if mode != "--round-trip" => {
                for error in errors {
                    let _ = write!(out, "{}", error.render(source));
                }
            }
            Err(_) => {}
        }
    }
}
