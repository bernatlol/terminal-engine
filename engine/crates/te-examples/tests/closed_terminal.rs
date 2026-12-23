//! Linux: an example that cannot print its error, because the terminal it would go to is closed, still
//! ends with a failure of its own and not with a panic.
//!
//! `cargo test` builds the examples; this runs them.
#![cfg(target_os = "linux")]

use std::fs::File;
use std::process::{Command, Stdio};

/// Every write to it fails, as to a terminal that has been closed.
fn unwritable() -> Stdio {
    Stdio::from(File::options().write(true).open("/dev/full").unwrap())
}

#[test]
fn an_error_that_cannot_be_printed_is_not_a_panic() {
    let built = std::env::current_exe().unwrap();
    let examples = built.parent().unwrap().with_file_name("examples");
    for name in ["noise", "square"] {
        let status = Command::new(examples.join(name))
            .current_dir(env!("CARGO_TARGET_TMPDIR"))
            .stdin(Stdio::null())
            .stdout(unwritable())
            .stderr(unwritable())
            .status()
            .expect("the examples are built by `cargo test`");
        assert_eq!(status.code(), Some(1), "{name}: {status}");
    }
}
