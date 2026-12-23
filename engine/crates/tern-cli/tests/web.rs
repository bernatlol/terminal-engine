//! `tern web` rendering a page to files, as a process.

use std::process::{Command, Output};

fn tern(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tern"))
        .arg("web")
        .args(args)
        // The log is written under the current folder.
        .current_dir(dir)
        .output()
        .expect("tern runs")
}

#[test]
fn a_page_rendered_to_files() {
    let dir = std::env::temp_dir().join(format!("tern-web-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    std::fs::write(
        dir.join("page.html"),
        "<title>A page</title><p>Hello &#x1b;[2J<a href=x.html>link</a>",
    )
    .expect("written");

    let output = tern(
        &dir,
        &[
            "page.html",
            "--size",
            "40x6",
            "--snapshot",
            "shot.png",
            "--text",
            "shot.txt",
            "--ansi",
            "shot.ans",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(dir.join("shot.txt")).expect("the text");
    assert!(text.contains("A page"), "{text}");
    assert!(text.contains("Hello [2Jlink"), "{text}");
    let png = std::fs::read(dir.join("shot.png")).expect("the picture");
    assert!(png.starts_with(b"\x89PNG"));
    // The only commands in the colored text are those that set colors and attributes.
    let ansi = std::fs::read_to_string(dir.join("shot.ans")).expect("the colored text");
    for command in ansi.split('\x1b').skip(1) {
        let end = command
            .find(|c: char| c.is_ascii_alphabetic())
            .expect("a whole command");
        assert_eq!(&command[end..=end], "m", "{command:?}");
    }

    // A page that cannot be loaded is saved as such, and said.
    let output = tern(&dir, &["missing.html\u{1b}", "--text", "error.txt"]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.starts_with("error: "), "{error:?}");
    assert!(!error.contains('\u{1b}'), "{error:?}");

    std::fs::remove_dir_all(&dir).expect("removed");
}
