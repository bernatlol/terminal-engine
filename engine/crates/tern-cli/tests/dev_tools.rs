//! `tern lsp` over its real standard input and output, and the exit codes of `tern check`.

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn tern() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tern"))
}

fn lsp(messages: &[&str]) -> Output {
    let mut child = tern()
        .args(["lsp", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("tern lsp starts");
    let mut input = child.stdin.take().expect("its input");
    for message in messages {
        write!(input, "Content-Length: {}\r\n\r\n{message}", message.len()).expect("it reads");
    }
    drop(input);
    child.wait_with_output().expect("it ends")
}

#[test]
fn the_server_speaks_the_protocol_on_standard_output() {
    let output = lsp(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a.tern","text":"prnt(1)\n"}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
        r#"{"jsonrpc":"2.0","method":"exit"}"#,
    ]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    assert!(text.starts_with("Content-Length: "), "{text}");
    assert!(text.contains("documentFormattingProvider"), "{text}");
    assert!(text.contains("name 'prnt' is not defined"), "{text}");
}

#[test]
fn check_exit_codes() {
    let folder = std::env::temp_dir().join(format!("tern-check-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let good = folder.join("good.tern");
    let bad = folder.join("bad.tern");
    std::fs::write(&good, "import te\nte.cls()\n").expect("written");
    std::fs::write(&bad, "print(nothing)\n").expect("written");
    let code = |files: &[&std::path::PathBuf]| {
        let output = tern().arg("check").args(files).output().expect("it runs");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    assert_eq!(code(&[&good]), (Some(0), String::new()));
    let (status, report) = code(&[&good, &bad]);
    assert_eq!(status, Some(1));
    assert!(
        report.contains("NameError: name 'nothing' is not defined"),
        "{report}"
    );
    assert_eq!(code(&[&folder.join("missing.tern"), &bad]).0, Some(2));
    std::fs::remove_dir_all(&folder).expect("removed");
}

#[test]
fn check_takes_folders_and_knows_the_modules_of_a_project() {
    let folder = std::env::temp_dir().join(format!("tern-check-folder-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("lib")).expect("a folder");
    let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).expect("written");
    write("tern.toml", "");
    write("lib/__init__.tern", "");
    write("lib/math2.tern", "def half(x):\n    return x / 2\n");
    write(
        "main.tern",
        "import te\nfrom lib.math2 import half\nte.cls()\nprint(half(1))\n",
    );
    let check = || {
        let output = tern().arg("check").arg(&folder).output().expect("it runs");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    assert_eq!(check(), (Some(0), String::new()));
    write(
        "lib/other.tern",
        "from lib.math2 import whole\nimport te\nte.clss()\n",
    );
    let (code, report) = check();
    assert_eq!(code, Some(1));
    assert!(report.contains("cannot import name 'whole'"), "{report}");
    assert!(report.contains("has no attribute 'clss'"), "{report}");
    std::fs::remove_dir_all(&folder).expect("removed");
}

#[test]
fn doc_prints_the_reference_and_writes_it_as_markdown() {
    let doc = |args: &[&str]| {
        let output = tern().arg("doc").args(args).output().expect("it runs");
        (
            output.status.code(),
            String::from_utf8(output.stdout).expect("UTF-8"),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let (code, everything, errors) = doc(&[]);
    assert_eq!((code, errors.as_str()), (Some(0), ""));
    assert!(everything.contains("te.run") && everything.contains("te.ui.Button"));
    for name in ["te.circfill", "circfill", "CircFill"] {
        let (code, out, _) = doc(&[name]);
        assert_eq!(code, Some(0), "{name}");
        assert!(out.starts_with("te.circfill(x, y, r, c)\n"), "{out}");
    }
    let (_, button, _) = doc(&["ui.Button"]);
    assert!(button.contains("ui.Button.on_click()") && button.contains("from te.Node:"));
    let (code, out, errors) = doc(&["circfil"]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert!(errors.contains("te.circfill"), "{errors}");

    let file = std::env::temp_dir().join(format!("tern-doc-{}.md", std::process::id()));
    let path = file.to_str().expect("a plain path");
    let (code, out, errors) = doc(&["--markdown", path]);
    assert_eq!((code, out.as_str(), errors.as_str()), (Some(0), "", ""));
    let written = std::fs::read_to_string(&file).expect("written");
    assert!(written.starts_with("# Reference of the `te` module\n"));
    assert!(written.contains("| `te.circfill(x, y, r, c)` | Draws a filled circle. |"));
    assert_eq!(doc(&["--markdown", "-"]).1, written);
    std::fs::remove_file(&file).expect("removed");
}
