//! The files that make a double click on a `.tern` file run it. They cannot be run here, so what is
//! checked is what must hold of them: what `cmd` can read, that they only touch the current user,
//! and that what one adds the other removes.

const OPEN: &str = include_str!("../../../../play/Open .tern files with Tern.bat");
const STOP: &str = include_str!("../../../../play/Stop opening .tern files with Tern.bat");
const RUNNER: &str = include_str!("../../../../tools/windows/open-tern.bat");

/// The commands of a file that change or read the registry.
fn registry(file: &str) -> impl Iterator<Item = &str> {
    file.lines().filter(|line| line.starts_with("reg "))
}

#[test]
fn cmd_can_read_them() {
    for file in [OPEN, STOP, RUNNER] {
        assert!(file.is_ascii());
        assert_eq!(file.matches('\n').count(), file.matches("\r\n").count());
    }
    for file in [OPEN, STOP] {
        for line in file.lines().filter(|line| line.starts_with("goto ")) {
            let label = line.trim_start_matches("goto ").trim();
            assert!(
                file.lines().any(|l| l == label),
                "there is no label {label}"
            );
        }
    }
}

#[test]
fn only_the_current_user_is_changed() {
    let keys = |file: &str| {
        for name in ["EXT", "TYPE", "OURS"] {
            let line = format!("set \"{name}=HKCU\\Software\\");
            assert!(file.contains(&line), "{name}");
        }
        for line in registry(file) {
            let key = line.split('"').nth(1).expect("a quoted key");
            assert!(
                ["%EXT%", "%TYPE%", "%OURS%"]
                    .iter()
                    .any(|start| key.starts_with(start)),
                "{line}"
            );
        }
        assert!(!file.contains("HKLM") && !file.contains("HKCR") && !file.contains("HKEY_"));
    };
    keys(OPEN);
    keys(STOP);
    assert!(registry(RUNNER).next().is_none());
    // Nothing changes before the person says yes.
    let asked = OPEN.find("\nchoice /c YN").expect("it asks");
    assert!(OPEN.find("\nreg ").is_some_and(|first| first > asked));
    assert!(OPEN.find("\ncopy ").is_some_and(|first| first > asked));
}

#[test]
fn what_is_added_is_removed() {
    for added in ["open-tern.bat", "tern.exe"] {
        assert!(OPEN.contains(&format!("\"%DIR%\\{added}\"")), "{added}");
        assert!(
            STOP.lines()
                .any(|l| l.starts_with("del ") && l.contains(added))
        );
    }
    for removed in [
        "reg delete \"%TYPE%\" /f",
        "reg delete \"%OURS%\" /f",
        "reg delete \"%EXT%\" /ve /f",
        "reg delete \"%EXT%\\OpenWithProgids\" /v TerminalEngine.Tern /f",
        "reg copy \"%OURS%\\previous-tern\" \"%EXT%\" /f",
    ] {
        assert!(STOP.contains(removed), "{removed}");
    }
}

/// Where a line that is exactly this starts.
fn at(file: &str, line: &str) -> usize {
    file.find(&format!("\n{line}\r\n"))
        .unwrap_or_else(|| panic!("no line {line}"))
}

#[test]
fn a_failure_while_undoing_loses_nothing() {
    // What was saved goes back before anything of it or of ours is removed.
    let back = at(STOP, "reg copy \"%OURS%\\previous-tern\" \"%EXT%\" /f >nul");
    for later in [
        "reg delete \"%EXT%\" /ve /f >nul",
        "reg delete \"%TYPE%\" /f >nul 2>&1",
        "reg delete \"%OURS%\" /f >nul 2>&1",
    ] {
        assert!(at(STOP, later) > back, "{later}");
    }
    // Another program may keep values and keys of its own under .tern.
    assert!(!registry(STOP).any(|line| line.starts_with("reg delete \"%EXT%\" /f")));
}

#[test]
fn a_copy_that_fails_does_not_send_to_the_file_that_undoes() {
    for line in OPEN.lines().skip_while(|line| !line.starts_with("copy ")) {
        if line.starts_with("reg ") {
            break;
        }
        assert!(!line.ends_with("goto :failed"), "{line}");
    }
    let message = &OPEN[at(OPEN, ":nocopy")..at(OPEN, ":failed")];
    assert!(!message.contains("Stop opening"), "{message}");
}
