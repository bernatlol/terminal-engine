//! Which runs of `tern` give text a hash of their own: the hash is keyed so that nobody can choose
//! keys that collide, and a run that has to be reproducible has a fixed key.

use std::path::Path;
use std::process::Command;

/// What `tern` prints of a hash, run with these arguments before the script.
fn hash_in(folder: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(args)
        .arg("main.tern")
        .current_dir(folder)
        .env("TERN_DATA_DIR", folder.join("data"))
        .output()
        .expect("tern runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn the_hash_of_text_is_fixed_only_in_reproducible_runs_without_the_network() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hashes");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("main.tern"), "print(hash('a name'))\n").expect("a script");

    let headless = &["run", "--headless"];
    assert_eq!(hash_in(&folder, headless), hash_in(&folder, headless));
    let seeded = &["run", "--seed", "3"];
    assert_eq!(hash_in(&folder, seeded), hash_in(&folder, seeded));
    assert_ne!(hash_in(&folder, seeded), hash_in(&folder, headless));
    // Two processes draw the same key once in 2 to the 64.
    assert_ne!(hash_in(&folder, &["run"]), hash_in(&folder, &["run"]));

    std::fs::write(folder.join("tern.toml"), "[permissions]\nnetwork = true\n").expect("a project");
    assert_ne!(hash_in(&folder, headless), hash_in(&folder, headless));
    assert_ne!(hash_in(&folder, seeded), hash_in(&folder, seeded));
}
