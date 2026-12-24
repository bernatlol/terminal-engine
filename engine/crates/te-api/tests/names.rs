//! The name lists against the document they answer to.

use std::collections::BTreeSet;
use std::path::PathBuf;

use te_api::names;

/// Every `te.x.y` written in the text.
fn mentioned(text: &str) -> BTreeSet<String> {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut found = BTreeSet::new();
    for (at, _) in text.match_indices("te.") {
        // Not the end of a longer word, as in "crate.obj".
        if text[..at].chars().next_back().is_some_and(part) {
            continue;
        }
        let name: String = text[at + 3..]
            .chars()
            .take_while(|&c| part(c) || c == '.')
            .collect();
        let name = name.trim_end_matches('.');
        if !name.is_empty() {
            found.insert(format!("te.{name}"));
        }
    }
    found
}

#[test]
fn every_name_of_the_document_is_listed() {
    let document = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/API.md");
    let text = std::fs::read_to_string(document).unwrap();
    let listed: BTreeSet<&str> = names::all().map(|(name, _)| name).collect();
    let missing: Vec<String> = mentioned(&text)
        .into_iter()
        .filter(|name| {
            let prefix = format!("{name}.");
            !listed.contains(name.as_str()) && !listed.iter().any(|l| l.starts_with(&prefix))
        })
        .collect();
    assert!(missing.is_empty(), "not listed: {missing:?}");
}

#[test]
fn no_name_is_listed_twice() {
    let mut seen = BTreeSet::new();
    for (name, _) in names::all() {
        assert!(seen.insert(name), "{name} twice");
    }
    assert!(seen.len() > 200, "{}", seen.len());
}

#[test]
fn the_fields_of_events_and_the_members_of_the_math_types_are_listed() {
    let listed: BTreeSet<&str> = names::all().map(|(name, _)| name).collect();
    for name in [
        "Event.button",
        "Event.wheel",
        "Event.text",
        "Event.col",
        "Event.row",
        "vec2.length",
        "vec2.angle",
        "vec3.cross",
        "vec4.w",
        "quat.from_euler",
        "quat.slerp",
        "mat4.inverse",
        "color.rgb",
        "rect.intersects",
        "Ray.at",
    ] {
        assert!(listed.contains(name), "{name}");
    }
}
