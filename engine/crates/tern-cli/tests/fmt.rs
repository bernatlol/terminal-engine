//! `tern fmt`: what it writes, what it leaves alone and its exit codes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("tern-fmt-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a folder");
        Folder(path)
    }

    fn file(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("its folder");
        fs::write(&path, contents).expect("written");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fmt(args: &[&str], paths: &[&Path]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tern"))
        .arg("fmt")
        .args(args)
        .args(paths)
        .output()
        .expect("it runs");
    (
        output.status.code().expect("an exit code"),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn read(path: &Path) -> Vec<u8> {
    fs::read(path).expect("readable")
}

#[test]
fn a_folder_is_formatted_and_check_changes_nothing() {
    let folder = Folder::new("folder");
    let first = folder.file("main.tern", "x=1  # one\n");
    let second = folder.file("lib/util.tern", "def f( a ):\n  return a\n");
    let tidy = folder.file("tidy.tern", "y = 2\n");
    let other = folder.file("notes.txt", "x=1\n");
    let built = folder.file("target/made.tern", "x=1\n");
    let hidden = folder.file(".cache/made.tern", "x=1\n");
    // A folder with no script in it needs no word.
    folder.file("logs/run.log", "");
    let skipped = format!(
        "note: {} was not searched: name it to include what is in it\n",
        folder.0.join("target").display()
    );

    let (code, out, errors) = fmt(&["--check"], &[&folder.0]);
    assert_eq!((code, errors.as_str()), (1, skipped.as_str()));
    assert_eq!(out.lines().count(), 2, "{out}");
    assert!(out.contains("would reformat") && out.contains("util.tern"));
    assert_eq!(read(&first), b"x=1  # one\n");

    let (code, out, errors) = fmt(&[], &[&folder.0]);
    assert_eq!((code, errors.as_str()), (0, skipped.as_str()));
    assert_eq!(out.lines().count(), 2, "{out}");
    assert_eq!(read(&first), b"x = 1  # one\n");
    assert_eq!(read(&second), b"def f(a):\n    return a\n");
    assert_eq!(read(&tidy), b"y = 2\n");
    for left in [&other, &built, &hidden] {
        assert_eq!(read(left), b"x=1\n");
    }
    assert_eq!(
        fmt(&["--check"], &[&folder.0]),
        (0, String::new(), skipped)
    );
    // Nothing else is left behind.
    assert_eq!(fs::read_dir(&folder.0).expect("listed").count(), 7);
    // Named, it is searched.
    let (code, out, errors) = fmt(&[], &[&folder.0.join("target")]);
    assert_eq!((code, errors.as_str()), (0, ""), "{out}");
    assert_eq!(read(&built), b"x = 1\n");
}

#[test]
fn the_extension_counts_in_any_capitals() {
    let folder = Folder::new("capitals");
    let shouted = folder.file("MAIN.TERN", "x=1\n");
    let (code, out, errors) = fmt(&[], &[&folder.0]);
    assert_eq!((code, errors.as_str()), (0, ""), "{out}");
    assert_eq!(read(&shouted), b"x = 1\n");
}

#[test]
fn what_cannot_be_formatted_is_left_as_it_is() {
    let folder = Folder::new("broken");
    let broken = folder.file("broken.tern", "x=(1,\n");
    let latin = folder.file("latin.tern", b"x='\xe9'\n");
    let names = folder.file("names.tern", "\u{fb01}le=1\n");
    let good = folder.file("good.tern", "x=1\n");
    let (code, out, errors) = fmt(&[], &[&folder.0]);
    assert_eq!(code, 1, "{errors}");
    assert!(errors.contains("'(' was never closed"), "{errors}");
    assert!(errors.contains("is not valid UTF-8"), "{errors}");
    assert!(errors.contains("left as it is"), "{errors}");
    assert!(out.contains("good.tern"), "{out}");
    assert_eq!(read(&broken), b"x=(1,\n");
    assert_eq!(read(&latin), b"x='\xe9'\n");
    assert_eq!(read(&names), "\u{fb01}le=1\n".as_bytes());
    assert_eq!(read(&good), b"x = 1\n");

    let (code, _, errors) = fmt(&[], &[&folder.0.join("missing.tern")]);
    assert_eq!(code, 2, "{errors}");
}

#[test]
fn a_read_only_file_is_not_written() {
    let folder = Folder::new("readonly");
    let file = folder.file("a.tern", "x=1\n");
    let mut permissions = fs::metadata(&file).expect("about it").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions.clone()).expect("set");
    let (code, out, errors) = fmt(&[], &[&file]);
    assert_eq!((code, out.as_str()), (2, ""), "{errors}");
    assert!(errors.contains("read-only"), "{errors}");
    assert_eq!(read(&file), b"x=1\n");
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&file, permissions).expect("set");
}

#[cfg(unix)]
#[test]
fn a_link_stays_a_link_and_permissions_are_kept() {
    use std::os::unix::fs::PermissionsExt;

    let folder = Folder::new("link");
    let real = folder.file("real/a.tern", "x=1\n");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o750)).expect("set");
    let link = folder.0.join("link.tern");
    std::os::unix::fs::symlink(&real, &link).expect("linked");
    let (code, _, errors) = fmt(&[], &[&link]);
    assert_eq!(code, 0, "{errors}");
    assert!(fs::symlink_metadata(&link).expect("it").is_symlink());
    assert_eq!(read(&real), b"x = 1\n");
    let mode = fs::metadata(&real).expect("it").permissions().mode();
    assert_eq!(mode & 0o777, 0o750);
}
