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
