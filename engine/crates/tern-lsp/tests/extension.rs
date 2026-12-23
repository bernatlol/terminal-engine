//! The files of the VS Code extension agree with each other and with the language document. The
//! extension itself is JavaScript and is not run here.

const PACKAGE: &str = include_str!("../../../../tools/vscode-tern/package.json");
const MANIFEST: &str = include_str!("../../../../tools/vscode-tern/vsix/extension.vsixmanifest");
const INSTALLER: &str = include_str!("../../../../play/Install VS Code extension.bat");
const GRAMMAR: &str = include_str!("../../../../tools/vscode-tern/syntaxes/tern.tmLanguage.json");
const LANGUAGE: &str = include_str!("../../../../docs/LANGUAGE.md");

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).expect("valid JSON")
}

#[test]
fn the_version_is_the_same_everywhere() {
    let version = json(PACKAGE)["version"]
        .as_str()
        .expect("a version")
        .to_string();
    assert!(MANIFEST.contains(&format!("Version=\"{version}\"")));
    assert!(INSTALLER.contains(&format!("terminal-engine.tern-{version}")));
}

#[test]
fn the_grammar_colors_every_builtin() {
    let grammar = json(GRAMMAR);
    assert_eq!(grammar["scopeName"], "source.tern");
    let names = grammar["repository"]["name"].to_string();
    let words: Vec<&str> = names
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .collect();
    let list = LANGUAGE
        .split("## 7. Built-in functions")
        .nth(1)
        .and_then(|rest| rest.split('`').nth(1))
        .expect("the list in §7");
    for name in list.split_whitespace() {
        // `\b` of the pattern sticks to the first word of each group.
        let found = words
            .iter()
            .any(|w| *w == name || w.strip_prefix('b') == Some(name));
        assert!(found, "{name} is not in the grammar");
    }
}

#[test]
fn the_installer_is_ascii_with_windows_line_endings() {
    assert!(INSTALLER.is_ascii());
    assert_eq!(
        INSTALLER.matches('\n').count(),
        INSTALLER.matches("\r\n").count()
    );
}
