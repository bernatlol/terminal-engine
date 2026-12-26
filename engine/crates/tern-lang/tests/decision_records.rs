//! Every mention of a decision record, anywhere in the project, names a file that is there.

use std::path::Path;

/// The record names mentioned in `text`: what follows `decisions/` and looks like `NNN-name.md`.
fn mentioned(text: &str) -> impl Iterator<Item = &str> {
    text.split("decisions")
        .skip(1)
        .filter_map(|after| after.strip_prefix(['/', '\\']))
        .filter_map(|after| {
            let name = &after[..after.find(".md")? + 3];
            let number = name.get(..4)?.strip_suffix('-')?;
            (number.bytes().all(|b| b.is_ascii_digit())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
            .then_some(name)
        })
}

fn check(folder: &Path, records: &Path, missing: &mut Vec<String>, seen: &mut usize) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let (path, kind) = (entry.path(), entry.file_type().unwrap());
        let name = entry.file_name();
        if kind.is_dir() {
            if !["target", ".git", "out", "logs", "node_modules"]
                .iter()
                .any(|skipped| name == *skipped)
            {
                check(&path, records, missing, seen);
            }
        } else if kind.is_file()
            // What is not text mentions nothing.
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            for record in mentioned(&text) {
                *seen += 1;
                if !records.join(record).is_file() {
                    missing.push(format!("{}: {record}", path.display()));
                }
            }
        }
    }
}

#[test]
fn decision_records_that_are_mentioned_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (mut missing, mut seen) = (Vec::new(), 0);
    check(&root, &root.join("docs/decisions"), &mut missing, &mut seen);
    assert!(seen > 20, "only {seen} mentions were found");
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}
