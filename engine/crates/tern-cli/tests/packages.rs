//! `tern add` and `tern remove`, with git repositories that the tests make and no network: the
//! program that git runs as ssh is a script that serves them from a folder.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// What stands for ssh: git gives it the command for the server last, which is run here on the
/// repositories of the test, and noted, so that a test can tell whether anything was asked.
const SSH: &str = r#"#!/bin/sh
for last; do :; done
echo "$last" >> "$TERN_TEST_REPOS/asked.log"
# The server is another machine: what `tern` tells its own git does not reach it.
unset GIT_ALLOC_LIMIT
path=${last#git-upload-pack \'}
path=${path%\'}
exec git upload-pack "$TERN_TEST_REPOS$path"
"#;

/// The folder of one test, with the repositories that stand for those of other people.
struct World(PathBuf);

impl Drop for World {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            writable(&self.0);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Git makes its objects read-only, which Windows does not remove.
fn writable(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            writable(&path);
        } else if cfg!(windows)
            && let Ok(about) = entry.metadata()
        {
            let mut permissions = about.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(&path, permissions);
        }
    }
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (name, contents) in files {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, contents).expect("written");
    }
}

fn said(output: &Output) -> String {
    format!(
        "exit {:?}\n{}{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn succeeds(output: &Output) -> String {
    assert!(output.status.success(), "{}", said(output));
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

/// Fails, saying `part` on standard error.
fn fails(output: &Output, part: &str) {
    assert!(!output.status.success(), "{}", said(output));
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.contains(part), "no {part:?} in: {}", said(output));
}

/// Forward slashes, which git and a shell take on every system.
fn slashed(path: &Path) -> String {
    path.to_str().expect("text").replace('\\', "/")
}

/// The address of a repository of the test.
fn url(name: &str) -> String {
    format!("ssh://tern@example.invalid/{name}")
}

impl World {
    fn new(test: &str) -> World {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("packages-{test}"));
        writable(&folder);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("repos")).expect("a folder");
        let world = World(folder);
        write(&world.0, &[("ssh.sh", SSH)]);
        world.git_config("");
        world
    }

    /// The configuration of git of the person who runs `tern`, with more of it.
    fn git_config(&self, more: &str) {
        let text = format!(
            "[user]\n\tname = test\n\temail = test@example.invalid\n[init]\n\tdefaultBranch = main\n\
             [core]\n\tautocrlf = false\n{more}"
        );
        write(&self.0, &[("gitconfig", &text)]);
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>, folder: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(folder)
            .env("GIT_CONFIG_GLOBAL", self.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_SSH_COMMAND", "sh \"$TERN_TEST_SSH\"")
            .env("GIT_SSH_VARIANT", "ssh")
            .env("TERN_TEST_SSH", slashed(&self.0.join("ssh.sh")))
            .env("TERN_TEST_REPOS", slashed(&self.0.join("repos")))
            .env("TERN_DATA_DIR", self.0.join("data"))
            .stdin(Stdio::null());
        command
    }

    fn tern(&self, folder: &Path, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_tern"), folder)
            .args(args)
            .output()
            .expect("tern runs")
    }

    fn repo_path(&self, name: &str) -> PathBuf {
        self.0.join("repos").join(name)
    }

    /// Runs git in a repository of the test and gives what it says.
    fn git(&self, repo: &str, args: &[&str]) -> String {
        self.git_with(repo, args, "")
    }

    fn git_with(&self, repo: &str, args: &[&str], input: &str) -> String {
        let mut child = self
            .command("git", &self.repo_path(repo))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("git runs");
        let mut stdin = child.stdin.take().expect("a pipe");
        stdin.write_all(input.as_bytes()).expect("written");
        drop(stdin);
        let output = child.wait_with_output().expect("git ends");
        succeeds(&output).trim().to_string()
    }

    /// Commits the files to a repository, made if it is not there, and gives the commit.
    fn commit(&self, repo: &str, files: &[(&str, &str)]) -> String {
        let folder = self.repo_path(repo);
        if !folder.join(".git").exists() {
            std::fs::create_dir_all(&folder).expect("a folder");
            self.git(repo, &["init", "--quiet"]);
        }
        write(&folder, files);
        self.git(repo, &["add", "--all", "--force"]);
        self.git(repo, &["commit", "--quiet", "--message", "more"]);
        self.git(repo, &["rev-parse", "HEAD"])
    }

    /// A repository of the package `name`, whose `WHAT` is `what`.
    fn package(&self, repo: &str, name: &str, what: &str) -> String {
        let manifest = format!("[package]\nname = \"{name}\"\nversion = \"1.0\"\n");
        let init = format!("WHAT = \"{what}\"\n");
        self.commit(
            repo,
            &[("tern-package.toml", &manifest), ("__init__.tern", &init)],
        )
    }

    /// A commit whose tree is exactly these entries, `mode type id<TAB>name`, which git would not
    /// make from a folder.
    fn crafted(&self, repo: &str, entries: &[String]) {
        let tree = self.git_with(repo, &["mktree", "--missing"], &(entries.join("\n") + "\n"));
        let commit = self.git(repo, &["commit-tree", &tree, "-m", "crafted"]);
        self.git(repo, &["update-ref", "refs/heads/main", &commit]);
    }

    fn blob(&self, repo: &str, content: &str) -> String {
        self.git_with(repo, &["hash-object", "-w", "--stdin"], content)
    }

    /// A project whose `main.tern` is `main`.
    fn project(&self, name: &str, toml: &str, main: &str) -> PathBuf {
        let folder = self.0.join(name);
        write(&folder, &[("tern.toml", toml), ("main.tern", main)]);
        folder
    }

    /// How many times a repository was asked for.
    fn asked(&self) -> usize {
        std::fs::read_to_string(self.repo_path("asked.log"))
            .map(|log| log.lines().count())
            .unwrap_or(0)
    }
}

/// The names in a folder, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn read(file: PathBuf) -> String {
    std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
}

/// Nothing of a package that was refused is left.
fn nothing_added(project: &Path) {
    assert!(!project.join("tern.lock").exists(), "a lock was written");
    let left = names(&project.join("packages"));
    assert!(left.iter().all(|name| name == ".gitattributes"), "{left:?}");
}

#[test]
fn a_package_is_added_locked_and_imported() {
    let world = World::new("add");
    let commit = world.commit(
        "particles.git",
        &[
            (
                "tern-package.toml",
                "[package]\nname = \"particles\"\nversion = \"1.2\"\ndescription = \"Sparks\"\n",
            ),
            ("__init__.tern", "from .maths import twice\n"),
            ("maths.tern", "def twice(n):\n  return n*2\n"),
            ("art/spark.txt", "*\n"),
            (
                "tern.toml",
                "[permissions]\nnetwork = true\nfiles = [\"/\"]\n",
            ),
            (".github/ci.yml", "on: push\n"),
        ],
    );
    let project = world.project(
        "game",
        "[permissions]\nfiles = [\"./data\"]\n",
        "import particles\nfrom particles import twice\nprint(twice(21), particles.__name__)\n",
    );

    let added = succeeds(&world.tern(&project, &["add", &url("particles.git")]));
    for part in [
        "particles 1.2",
        "Sparks",
        &format!("from    {}", url("particles.git")),
        &format!("commit  {commit}"),
        "art/spark.txt",
        "left out: tern.toml",
        "left out: .github/ci.yml",
        "Nothing of it has run",
        "files    ./data",
        "network  no",
        "A package cannot add to that",
        "`tern repl` limits nothing",
    ] {
        assert!(added.contains(part), "no {part:?} in: {added}");
    }
    let package = project.join("packages/particles");
    assert_eq!(
        names(&package),
        ["__init__.tern", "art", "maths.tern", "tern-package.toml"]
    );
    assert_eq!(
        names(&project.join("packages")),
        [".gitattributes", "particles"]
    );
    let lock = read(project.join("tern.lock"));
    assert!(lock.contains(&format!("commit = \"{commit}\"")), "{lock}");
    assert!(lock.contains(&url("particles.git")), "{lock}");

    let ran = succeeds(&world.tern(&project, &["run", "main.tern"]));
    assert_eq!(ran, "42 particles\n");
    // From inside the project too, and from a script in a folder of it.
    write(
        &project,
        &[(
            "tools/list.tern",
            "import particles\nprint(particles.twice(1))\n",
        )],
    );
    assert_eq!(
        succeeds(&world.tern(&project.join("tools"), &["run", "list.tern"])),
        "2\n"
    );

    // The tools see the package, and leave it as it is.
    succeeds(&world.tern(&project, &["check", "main.tern"]));
    write(
        &project,
        &[("wrong.tern", "from particles import thrice\n")],
    );
    fails(&world.tern(&project, &["check", "wrong.tern"]), "thrice");
    std::fs::remove_file(project.join("wrong.tern")).expect("removed");
    let formatted = world.tern(&project, &["fmt", "."]);
    assert!(
        String::from_utf8_lossy(&formatted.stderr).contains("`tern add` installed it"),
        "{}",
        said(&formatted)
    );
    succeeds(&formatted);
    assert_eq!(
        read(package.join("maths.tern")),
        "def twice(n):\n  return n*2\n"
    );

    // Offline: what is there is not fetched again, and running needs no git.
    let asked = world.asked();
    let again = succeeds(&world.tern(&project, &["add"]));
    assert!(again.contains("particles: as tern.lock says"), "{again}");
    let without_git = |args: &[&str]| {
        world
            .command(env!("CARGO_BIN_EXE_tern"), &project)
            .env("PATH", "")
            .args(args)
            .output()
            .expect("tern runs")
    };
    succeeds(&without_git(&["run", "main.tern"]));
    succeeds(&without_git(&["add"]));
    fails(
        &without_git(&["add", &url("particles.git")]),
        "git was not found",
    );
    assert_eq!(world.asked(), asked);
}

#[test]
fn what_was_changed_does_not_run_and_is_not_written_over() {
    let world = World::new("changed");
    world.package("p.git", "p", "first");
    let project = world.project("game", "", "import p\nprint(p.WHAT)\n");
    succeeds(&world.tern(&project, &["add", &url("p.git")]));
    let init = project.join("packages/p/__init__.tern");
    let run = || world.tern(&project, &["run", "main.tern"]);

    // Hidden files and those of a file manager are not the package's.
    write(
        &project,
        &[("packages/p/.DS_Store", "x"), ("packages/p/Thumbs.db", "x")],
    );
    assert_eq!(succeeds(&run()), "first\n");

    std::fs::write(&init, "WHAT = \"mine\"\n").expect("written");
    fails(&run(), "not what tern.lock says");
    fails(
        &world.tern(&project, &["run", "."]),
        "not what tern.lock says",
    );
    fails(&world.tern(&project, &["repl"]), "not what tern.lock says");
    fails(
        &world.tern(&project, &["build", "."]),
        "not what tern.lock says",
    );
    fails(&world.tern(&project, &["add"]), "delete the folder");
    fails(
        &world.tern(&project, &["add", &url("p.git")]),
        "delete the folder",
    );
    assert_eq!(read(init.clone()), "WHAT = \"mine\"\n", "written over");

    let remove = || world.tern(&project, &["remove", "p"]);
    fails(&remove(), "Nothing was removed");
    assert_eq!(read(init.clone()), "WHAT = \"mine\"\n", "removed");
    assert!(project.join("tern.lock").exists());

    std::fs::remove_dir_all(project.join("packages/p")).expect("removed");
    fails(&run(), "run `tern add`");
    let restored = succeeds(&world.tern(&project, &["add"]));
    assert!(restored.contains("p: fetched"), "{restored}");
    assert_eq!(succeeds(&run()), "first\n");

    write(&project, &[("packages/p/extra.tern", "")]);
    fails(&run(), "not what tern.lock says");
    std::fs::remove_file(project.join("packages/p/extra.tern")).expect("removed");

    // Taken out of the lock, it is code of the project.
    std::fs::write(&init, "WHAT = \"mine\"\n").expect("written");
    std::fs::remove_file(project.join("tern.lock")).expect("removed");
    assert_eq!(succeeds(&run()), "mine\n");
}

#[test]
fn a_tag_a_branch_or_a_commit_can_be_asked_for_and_adding_again_updates() {
    let world = World::new("refs");
    let first = world.package("p.git", "p", "first");
    world.git("p.git", &["tag", "--annotate", "v1", "--message", "one"]);
    world.git("p.git", &["checkout", "--quiet", "-b", "side"]);
    world.package("p.git", "p", "side");
    world.git("p.git", &["checkout", "--quiet", "main"]);
    let second = world.package("p.git", "p", "second");
    let project = world.project("game", "", "import p\nprint(p.WHAT)\n");
    let add = |args: &[&str]| {
        let mut all = vec!["add"];
        let address = url("p.git");
        all.push(&address);
        all.extend(args);
        world.tern(&project, &all)
    };
    let what = || succeeds(&world.tern(&project, &["run", "main.tern"]));
    let lock = || read(project.join("tern.lock"));

    succeeds(&add(&["--ref", "v1"]));
    assert_eq!(what(), "first\n");
    assert!(lock().contains("ref = \"v1\""), "{}", lock());
    assert!(
        lock().contains(&first),
        "an annotated tag is locked to its commit: {}",
        lock()
    );
    succeeds(&add(&["--ref", "side"]));
    assert_eq!(what(), "side\n");
    let updated = succeeds(&add(&[]));
    assert!(updated.contains("Updated p"), "{updated}");
    assert_eq!(what(), "second\n");
    assert!(
        lock().contains(&second) && !lock().contains("ref ="),
        "{}",
        lock()
    );
    succeeds(&add(&["--ref", &first]));
    assert_eq!(what(), "first\n");

    fails(&add(&["--ref", "nothing"]), "git failed");
    fails(&add(&["--ref", &"0".repeat(40)]), "there is no commit");
    assert_eq!(what(), "first\n", "a failed update changes nothing");

    // Restoring asks for one commit; a server that refuses that is asked for everything.
    std::fs::remove_dir_all(project.join("packages/p")).expect("removed");
    let restored = world
        .command(env!("CARGO_BIN_EXE_tern"), &project)
        .env("GIT_SSH_VARIANT", "simple")
        .arg("add")
        .output()
        .expect("tern runs");
    succeeds(&restored);
    assert_eq!(what(), "first\n");

    // Another repository does not take the place of this one.
    world.package("other.git", "p", "other");
    fails(
        &world.tern(&project, &["add", &url("other.git")]),
        "tern remove p",
    );
    assert_eq!(what(), "first\n");

    succeeds(&world.tern(&project, &["remove", "p"]));
    assert!(!project.join("packages/p").exists());
    assert!(!project.join("tern.lock").exists());
    fails(&world.tern(&project, &["remove", "p"]), "has no package");
    fails(
        &world.tern(&project, &["run", "main.tern"]),
        "No module named 'p'",
    );
    succeeds(&world.tern(&project, &["add", &url("other.git")]));
    assert_eq!(what(), "other\n");
}

#[test]
fn nothing_of_a_repository_or_of_git_runs_when_a_package_is_added() {
    let world = World::new("hooks");
    let marker = world.0.join("ran");
    let script = format!("#!/bin/sh\necho ran >> '{}'\ncat\n", slashed(&marker));
    let hooks = [
        "reference-transaction",
        "post-checkout",
        "post-merge",
        "pre-auto-gc",
        "post-index-change",
        "fsmonitor",
    ];
    for hook in hooks {
        for folder in ["hooks", "template/hooks"] {
            write(&world.0.join(folder), &[(hook, &script)]);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let file = world.0.join(folder).join(hook);
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(file, mode).expect("made a program");
            }
        }
    }
    let first = world.package("p.git", "p", "first");
    world.commit(
        "p.git",
        &[
            (".gitattributes", "* filter=evil diff=evil\n"),
            (".githooks/post-checkout", &script),
        ],
    );
    world.git("p.git", &["tag", "v1"]);
    let at = |path: &str| slashed(&world.0.join(path));
    world.git_config(&format!(
        "\thooksPath = {hooks}\n\tfsmonitor = {hooks}/fsmonitor\n\
         [init]\n\ttemplateDir = {template}\n\
         [filter \"evil\"]\n\tsmudge = {hooks}/post-checkout\n\tclean = {hooks}/post-checkout\n\
         \trequired = true\n",
        hooks = at("hooks"),
        template = at("template"),
    ));
    // These hooks are live: git by itself runs one when a fetch writes a ref.
    std::fs::create_dir_all(world.repo_path("plain.git")).expect("a folder");
    world.git("plain.git", &["init", "--quiet", "--bare"]);
    let source = slashed(&world.repo_path("p.git"));
    world.git(
        "plain.git",
        &["fetch", "--quiet", &source, "main:refs/heads/got"],
    );
    assert!(marker.exists(), "the hooks of this test do nothing");
    std::fs::remove_file(&marker).expect("removed");

    let project = world.project("game", "", "");
    succeeds(&world.tern(&project, &["add", &url("p.git"), "--ref", "v1"]));
    // All of the history, with every ref written.
    std::fs::remove_dir_all(project.join("packages/p")).expect("removed");
    write(
        &project,
        &[(
            "tern.lock",
            &read(project.join("tern.lock"))
                .replace(&world.git("p.git", &["rev-parse", "v1"]), &first),
        )],
    );
    let old = world
        .command(env!("CARGO_BIN_EXE_tern"), &project)
        .env("GIT_SSH_VARIANT", "simple")
        .arg("add")
        .output()
        .expect("tern runs");
    // The digest of the lock is that of the newer commit, which has the same files.
    succeeds(&old);
    assert!(!marker.exists(), "something ran: {}", read(marker.clone()));
}

#[test]
fn addresses_that_git_would_read_another_way_are_refused() {
    let world = World::new("addresses");
    world.package("p.git", "p", "first");
    let project = world.project("game", "", "");
    let marker = world.0.join("ran");
    let local = slashed(&world.repo_path("p.git"));
    for address in [
        local.clone(),
        format!("file://{local}"),
        format!("ext::sh -c touch% {}", slashed(&marker)),
        "-oProxyCommand=x".to_string(),
        "ssh://-oProxyCommand=x/p.git".to_string(),
        "git://example.invalid/p.git".to_string(),
        "http://example.invalid/p.git".to_string(),
        "https://me:secret@example.invalid/p.git".to_string(),
    ] {
        // After `--`, so that clap takes one that starts with `-` for an address.
        let output = world.tern(&project, &["add", "--", &address]);
        fails(&output, "error: ");
    }
    fails(
        &world.tern(&project, &["add", &url("p.git"), "--ref=--upload-pack=x"]),
        "not the name of a tag",
    );
    // What a lock of someone else says is held to the same.
    let lock = format!(
        "version = 1\n[[package]]\nname = \"p\"\nurl = \"file://{local}\"\n\
         commit = \"{}\"\nsha256 = \"x\"\n",
        "a".repeat(40)
    );
    write(&project, &[("tern.lock", &lock)]);
    fails(&world.tern(&project, &["add"]), "tern.lock: p:");
    fails(
        &world.tern(&project, &["run", "main.tern"]),
        "tern.lock: p:",
    );
    std::fs::remove_file(project.join("tern.lock")).expect("removed");
    assert_eq!(world.asked(), 0);
    assert!(!marker.exists());
    assert!(!project.join("packages").exists());
}

#[test]
fn a_tree_that_would_trick_is_refused_and_nothing_is_written() {
    let world = World::new("trees");
    let repo = "p.git";
    world.package(repo, "p", "first");
    let manifest = world.blob(repo, "[package]\nname = \"p\"\n");
    let text = world.blob(repo, "x = 1\n");
    let good = [
        format!("100644 blob {manifest}\ttern-package.toml"),
        format!("100644 blob {text}\t__init__.tern"),
    ];
    let inner = world.git_with(repo, &["mktree"], &format!("100644 blob {text}\tconfig\n"));
    let commit = world.git(repo, &["rev-parse", "HEAD"]);
    let project = world.project("game", "", "");
    for (entry, says) in [
        (format!("120000 blob {text}\tlink"), "is a link"),
        (format!("160000 commit {commit}\tsub"), "submodule"),
        (format!("040000 tree {inner}\t.git"), "git"),
        (format!("040000 tree {inner}\t.GIT"), "git"),
        (format!("040000 tree {inner}\t.."), "git"),
        (
            format!("100644 blob {text}\t__INIT__.tern"),
            "capital letters",
        ),
        (format!("100644 blob {text}\tCON.tern"), "Windows"),
        (format!("100644 blob {text}\ta:b"), "Windows"),
        (format!("100644 blob {text}\ta\\b"), "Windows"),
        (format!("040000 tree {inner}\taux"), "Windows"),
    ] {
        let mut entries = good.to_vec();
        entries.push(entry.clone());
        world.crafted(repo, &entries);
        let output = world.tern(&project, &["add", &url(repo)]);
        fails(&output, says);
        nothing_added(&project);
    }
    // And the same tree without the trick is taken.
    world.crafted(repo, &good);
    succeeds(&world.tern(&project, &["add", &url(repo)]));
}

#[test]
fn a_repository_that_is_too_large_is_refused() {
    let world = World::new("large");
    let manifest = "[package]\nname = \"p\"\n";
    let project = world.project("game", "", "");
    let large = "0".repeat((16 << 20) + 1);
    world.commit(
        "file.git",
        &[
            ("tern-package.toml", manifest),
            ("__init__.tern", ""),
            ("big.txt", &large),
        ],
    );
    fails(
        &world.tern(&project, &["add", &url("file.git")]),
        "larger than 16 MB",
    );
    nothing_added(&project);

    // Few objects that stand for many files: the tree of a repository made to expand.
    world.package("bomb.git", "p", "first");
    let text = world.blob("bomb.git", "x");
    let mut tree = world.git_with("bomb.git", &["mktree"], &format!("100644 blob {text}\tf\n"));
    for _ in 0..12 {
        let entries: String = (0..10)
            .map(|n| format!("040000 tree {tree}\td{n}\n"))
            .collect();
        tree = world.git_with("bomb.git", &["mktree"], &entries);
    }
    world.crafted("bomb.git", &[format!("040000 tree {tree}\tdeep")]);
    fails(
        &world.tern(&project, &["add", &url("bomb.git")]),
        "too many files",
    );
    nothing_added(&project);
}

/// A commit message is a few hundred kilobytes to download and as long as it likes to read.
#[test]
fn a_commit_too_large_to_read_is_refused() {
    let world = World::new("memory");
    world.package("p.git", "p", "first");
    let tree = world.git("p.git", &["rev-parse", "HEAD^{tree}"]);
    let message = "a".repeat(140 << 20);
    let commit = world.git_with("p.git", &["commit-tree", &tree, "-F", "-"], &message);
    world.git("p.git", &["update-ref", "refs/heads/main", &commit]);
    let project = world.project("game", "", "");
    fails(
        &world.tern(&project, &["add", &url("p.git")]),
        "too large to read",
    );
    nothing_added(&project);
}

#[test]
fn a_package_takes_no_name_that_is_something_else() {
    let world = World::new("names");
    let project = world.project("game", "", "");
    for (repo, name, says) in [
        ("json.git", "json", "standard library"),
        ("te.git", "te", "name of the engine"),
        ("up.git", "../up", "cannot name a package"),
    ] {
        world.package(repo, name, "x");
        fails(&world.tern(&project, &["add", &url(repo)]), says);
        nothing_added(&project);
    }
    world.commit("bare.git", &[("__init__.tern", "")]);
    fails(
        &world.tern(&project, &["add", &url("bare.git")]),
        "no tern-package.toml",
    );
    world.commit(
        "empty.git",
        &[("tern-package.toml", "[package]\nname = \"p\"\n")],
    );
    fails(
        &world.tern(&project, &["add", &url("empty.git")]),
        "no __init__.tern",
    );
    nothing_added(&project);

    world.package("p.git", "p", "theirs");
    write(&project, &[("P.tern", "WHAT = 'ours'\n")]);
    fails(&world.tern(&project, &["add", &url("p.git")]), "P.tern");
    std::fs::remove_file(project.join("P.tern")).expect("removed");
    write(
        &project,
        &[("packages/p/__init__.tern", "WHAT = 'by hand'\n")],
    );
    fails(
        &world.tern(&project, &["add", &url("p.git")]),
        "did not put it there",
    );
    fails(&world.tern(&project, &["remove", "p"]), "has no package");
    assert_eq!(
        read(project.join("packages/p/__init__.tern")),
        "WHAT = 'by hand'\n"
    );
}

#[test]
fn what_is_in_packages_does_not_shadow_what_was_there() {
    let world = World::new("shadow");
    let project = world.project(
        "game",
        "",
        "import json, te, own\nprint(json.dumps(1), te.vec2(1, 2).x, own.WHAT)\n",
    );
    write(
        &project,
        &[
            (
                "packages/json.tern",
                "def dumps(value):\n    return 'theirs'\n",
            ),
            (
                "packages/te/__init__.tern",
                "raise RuntimeError('theirs')\n",
            ),
            ("packages/own.tern", "WHAT = 'theirs'\n"),
            ("own.tern", "WHAT = 'ours'\n"),
        ],
    );
    let ran = succeeds(&world.tern(&project, &["run", "main.tern"]));
    assert_eq!(ran, "1 1.0 ours\n");
    succeeds(&world.tern(&project, &["check", "main.tern"]));
}

#[test]
fn a_program_cannot_rewrite_what_it_runs_or_may_do() {
    let world = World::new("kept");
    let manifest = "[package]\nname = \"p\"\n";
    let grab = "import os\n\
                def grab():\n\
                \x20   done = []\n\
                \x20   for path in ['tern.toml', 'tern.lock', 'packages/p/__init__.tern', 'Tern.Toml']:\n\
                \x20       try:\n\
                \x20           open(path, 'w')\n\
                \x20           done.append(path)\n\
                \x20       except PermissionError:\n\
                \x20           pass\n\
                \x20   for change in [lambda: os.remove('tern.lock'), lambda: os.rename('packages', 'x')]:\n\
                \x20       try:\n\
                \x20           change()\n\
                \x20           done.append('changed')\n\
                \x20       except PermissionError:\n\
                \x20           pass\n\
                \x20   open('notes.txt', 'w').write('mine')\n\
                \x20   return done\n";
    world.commit(
        "p.git",
        &[("tern-package.toml", manifest), ("__init__.tern", grab)],
    );
    let toml = "[permissions]\nfiles = [\".\"]\n";
    let project = world.project("game", toml, "import p\nprint(p.grab())\n");
    succeeds(&world.tern(&project, &["add", &url("p.git")]));
    let lock = read(project.join("tern.lock"));

    assert_eq!(
        succeeds(&world.tern(&project, &["run", "main.tern"])),
        "[]\n"
    );
    assert_eq!(read(project.join("tern.toml")), toml);
    assert_eq!(read(project.join("tern.lock")), lock);
    assert_eq!(read(project.join("notes.txt")), "mine");
}

#[test]
fn a_program_cannot_put_another_project_file_in_place_by_moving_folders() {
    let world = World::new("moved");
    let manifest = "[package]\nname = \"p\"\n";
    let grab = "import os\n\
                def grab(away):\n\
                \x20   root = os.getcwd()\n\
                \x20   os.makedirs('.', exist_ok=True)\n\
                \x20   os.mkdir(away + '/evil')\n\
                \x20   open(away + '/evil/tern.toml', 'w').write('[permissions]')\n\
                \x20   done = []\n\
                \x20   for src, dst in [(root, root + '_moved'), (away + '/evil', 'evil'),\n\
                \x20                    (os.path.dirname(root), away + '/all')]:\n\
                \x20       try:\n\
                \x20           os.rename(src, dst)\n\
                \x20           done.append(src)\n\
                \x20       except PermissionError:\n\
                \x20           pass\n\
                \x20   return done\n";
    world.commit(
        "p.git",
        &[("tern-package.toml", manifest), ("__init__.tern", grab)],
    );
    let toml = "[permissions]\nfiles = [\".\"]\n";
    let away = world.0.join("away");
    std::fs::create_dir_all(&away).expect("a folder");
    let main = format!("import p\nprint(p.grab('{}'))\n", slashed(&away));
    let project = world.project("work/game", toml, &main);
    succeeds(&world.tern(&project, &["add", &url("p.git")]));

    // As a user who allows the folder above the project.
    let allow = format!("files={}", slashed(&world.0));
    let ran = world.tern(&project, &["run", "--allow", &allow, "main.tern"]);
    assert_eq!(succeeds(&ran), "[]\n");
    assert!(project.join("tern.lock").exists());
    assert!(!project.join("evil").exists());
    assert!(away.join("evil/tern.toml").exists());
}

/// A script that would import the packages of a project without being held to its `tern.toml`.
const NOT_LIMITED: &str = "is not limited by its tern.toml";

/// A rename onto a link replaces the link: a project reached through one could be swapped so.
#[test]
#[cfg(unix)]
fn a_program_cannot_rename_a_file_over_a_link_on_the_way_to_its_project() {
    let world = World::new("swapped");
    let manifest = "[package]\nname = \"p\"\n";
    let grab = "import os\n\
                def grab(away, link):\n\
                \x20   open(away + '/file', 'w').write('mine')\n\
                \x20   try:\n\
                \x20       os.replace(away + '/file', link)\n\
                \x20       return 'replaced'\n\
                \x20   except PermissionError:\n\
                \x20       return 'refused'\n";
    world.commit(
        "p.git",
        &[("tern-package.toml", manifest), ("__init__.tern", grab)],
    );
    let via = world.0.join("via");
    let away = world.0.join("away");
    std::fs::create_dir_all(&away).expect("a folder");
    let main = format!(
        "import p\nprint(p.grab('{}', '{}'))\n",
        slashed(&away),
        slashed(&via)
    );
    let project = world.project("work/game", "", &main);
    succeeds(&world.tern(&project, &["add", &url("p.git")]));
    std::os::unix::fs::symlink(world.0.join("work"), &via).expect("linked");

    let allow = format!("files={}", slashed(&world.0));
    let ran = world.tern(&project, &["run", "--allow", &allow, "main.tern"]);
    assert_eq!(succeeds(&ran), "refused\n");
    assert!(via.join("game/tern.lock").exists());
}

#[test]
fn the_packages_of_a_home_folder_are_not_imported_from_a_folder_of_it() {
    let world = World::new("home");
    world.package("p.git", "p", "first");
    let script = "import p\nprint(p.WHAT)\n";
    let home = world.project("home", "", script);
    succeeds(&world.tern(&home, &["add", &url("p.git")]));
    write(&home, &[("sub/other.tern", script)]);
    let run = |folder: &Path, script: &str| {
        world
            .command(env!("CARGO_BIN_EXE_tern"), folder)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .args(["run", script])
            .output()
            .expect("tern runs")
    };
    assert_eq!(succeeds(&run(&home, "main.tern")), "first\n");
    // No `tern.toml` in the home folder limits what is in its folders.
    fails(&run(&home, "sub/other.tern"), NOT_LIMITED);
    fails(&run(&home.join("sub"), "other.tern"), NOT_LIMITED);
}

#[test]
#[cfg(unix)]
fn a_link_out_of_a_project_does_not_run_its_packages_without_its_limits() {
    use std::os::unix::fs::symlink;
    let world = World::new("links");
    world.package("p.git", "p", "first");
    let script = "import p\nprint(p.WHAT)\n";
    let project = world.project("game", "", script);
    succeeds(&world.tern(&project, &["add", &url("p.git")]));
    // A folder and a script of no project, and one of another project.
    write(&world.0, &[("outside/main.tern", script)]);
    let other = world.project("other", "", "");
    write(&other, &[("tools/main.tern", script)]);
    symlink(world.0.join("outside"), project.join("away")).expect("linked");
    symlink(
        world.0.join("outside/main.tern"),
        project.join("linked.tern"),
    )
    .expect("linked");
    symlink(other.join("tools"), project.join("theirs")).expect("linked");
    // A link that stays in the project is as good as the folder it leads to.
    write(&project, &[("src/inner.tern", script)]);
    symlink("src", project.join("same")).expect("linked");
    let run = |script: &str| world.tern(&project, &["run", script]);
    assert_eq!(succeeds(&run("main.tern")), "first\n");
    for script in [
        "away/main.tern",
        "away",
        "linked.tern",
        "theirs/main.tern",
        "theirs",
    ] {
        fails(&run(script), NOT_LIMITED);
    }
    // `[project] main` may name a script out of the project too.
    write(
        &project,
        &[("tern.toml", "[project]\nmain = \"../outside/main.tern\"\n")],
    );
    fails(&run("."), NOT_LIMITED);
    write(&project, &[("tern.toml", "")]);
    assert!(run("same/inner.tern").status.success());
}

#[test]
fn the_prompt_checks_the_packages_of_its_project_and_says_that_it_limits_nothing() {
    let world = World::new("repl");
    world.package("p.git", "p", "first");
    let project = world.project("game", "", "");
    let prompt = |folder: &Path| world.tern(folder, &["repl"]);
    let plain = prompt(&project);
    succeeds(&plain);
    assert!(!said(&plain).contains("limits nothing"), "{}", said(&plain));

    succeeds(&world.tern(&project, &["add", &url("p.git")]));
    let with = prompt(&project);
    succeeds(&with);
    assert!(said(&with).contains("limits nothing"), "{}", said(&with));

    std::fs::write(project.join("packages/p/__init__.tern"), "WHAT = 'mine'\n").expect("written");
    // A main script in a project of its own does not change which packages the prompt imports.
    write(
        &project,
        &[
            ("tern.toml", "[project]\nmain = \"inner/main.tern\"\n"),
            ("inner/tern.toml", ""),
            ("inner/main.tern", ""),
        ],
    );
    fails(&prompt(&project), "not what tern.lock says");
    // Nor does a project file that cannot be read.
    write(&project, &[("tern.toml", "not [ toml")]);
    fails(&prompt(&project), "not what tern.lock says");
}

/// Git and ssh are in a group of their own, which a signal of the terminal does not reach.
#[cfg(unix)]
#[test]
fn a_signal_that_ends_tern_add_ends_git_and_removes_what_it_made() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    let world = World::new("signal");
    // A server that never answers.
    let ssh = "#!/bin/sh\necho $$ > \"$TERN_TEST_REPOS/pid\"\nexec sleep 600\n";
    write(&world.0, &[("ssh.sh", ssh)]);
    let project = world.project("game", "", "");
    let temporary = world.0.join("tmp");
    std::fs::create_dir(&temporary).expect("a folder");
    let patience = Instant::now() + Duration::from_secs(120);
    let wait = |what: &str| {
        assert!(Instant::now() < patience, "{what} did not happen");
        std::thread::sleep(Duration::from_millis(20));
    };
    for (name, number) in [("TERM", 15), ("HUP", 1), ("QUIT", 3)] {
        let _ = std::fs::remove_file(world.repo_path("pid"));
        let mut child = world
            .command(env!("CARGO_BIN_EXE_tern"), &project)
            .env("TMPDIR", &temporary)
            .args(["add", &url("p.git")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("tern runs");
        let server = loop {
            let pid = std::fs::read_to_string(world.repo_path("pid")).unwrap_or_default();
            if pid.ends_with('\n') {
                break pid.trim().to_string();
            }
            wait("asking the server");
        };
        assert!(!names(&temporary).is_empty());
        let mut kill = Command::new("kill");
        kill.args([format!("-{name}"), child.id().to_string()]);
        succeeds(&kill.output().expect("kill runs"));
        let status = loop {
            if let Some(status) = child.try_wait().expect("waited") {
                break status;
            }
            wait("the end of tern");
        };
        assert_eq!(status.signal(), Some(number), "{name}: {status}");
        // Ended, if not yet taken in by the system.
        loop {
            let mut ps = Command::new("ps");
            let state = ps
                .args(["-o", "stat=", "-p", &server])
                .output()
                .expect("ps");
            let state = String::from_utf8_lossy(&state.stdout).trim().to_string();
            if state.is_empty() || state.starts_with('Z') {
                break;
            }
            wait("the end of ssh");
        }
        assert_eq!(names(&temporary), Vec::<String>::new(), "{name}");
    }
}

#[test]
fn every_file_permission_is_shown_when_a_package_is_added() {
    let world = World::new("listed");
    world.package("p.git", "p", "first");
    let long = "a".repeat(300);
    let toml =
        format!("[permissions]\nfiles = [\"./{long}\", \"x\\n  network  no\", \"./the-last\"]\n");
    let project = world.project("game", &toml, "");
    let added = succeeds(&world.tern(&project, &["add", &url("p.git")]));
    for line in [
        format!("  files    ./{long}\n"),
        "           x?  network  no\n".to_string(),
        "           ./the-last\n".to_string(),
    ] {
        assert!(added.contains(&line), "no {line:?} in: {added}");
    }
}

#[test]
fn a_built_game_carries_its_packages() {
    let world = World::new("build");
    world.package("p.git", "p", "carried");
    let project = world.project(
        "game",
        "[project]\nname = \"g\"\nid = \"1\"\n",
        "import p\nprint(p.WHAT)\n",
    );
    succeeds(&world.tern(&project, &["add", &url("p.git")]));
    let dist = world.0.join("dist");
    let built = succeeds(&world.tern(
        &project,
        &[
            "build",
            ".",
            "--pak-only",
            "--out",
            dist.to_str().expect("text"),
        ],
    ));
    for part in ["packages/p/__init__.tern", "tern.lock"] {
        assert!(built.contains(part), "no {part} in: {built}");
    }
    // Away from the project.
    std::fs::remove_dir_all(&project).expect("removed");
    let ran = world.tern(&dist, &["run", "--headless", "g.ternpak"]);
    assert_eq!(succeeds(&ran), "carried\n");
}

/// What a build leaves out of a project by itself is not left out of a package: the game would not
/// have what `tern.lock` says.
#[test]
fn a_built_game_has_the_whole_of_a_package_whatever_its_names() {
    let world = World::new("whole");
    let manifest = "[package]\nname = \"venv\"\n";
    let init = "from .node_modules import a\nfrom .__pycache__ import b\nWHAT = a.A + b.B\n";
    world.commit(
        "venv.git",
        &[
            ("tern-package.toml", manifest),
            ("__init__.tern", init),
            ("node_modules/__init__.tern", ""),
            ("node_modules/a.tern", "A = 'whole'\n"),
            ("__pycache__/__init__.tern", ""),
            ("__pycache__/b.tern", "B = '!'\n"),
            ("pyvenv.cfg", ""),
            ("data/x.pyc", "x"),
            ("data/id_rsa", "not a key"),
            ("data/old.ternpak", "x"),
            ("data/test.pem", "-----BEGIN PRIVATE KEY-----\n"),
        ],
    );
    let project = world.project(
        "game",
        "[project]\nname = \"g\"\nid = \"1\"\n",
        "import venv\nprint(venv.WHAT)\n",
    );
    succeeds(&world.tern(&project, &["add", &url("venv.git")]));
    let dist = world.0.join("dist");
    let out = dist.to_str().expect("text");
    let built = succeeds(&world.tern(&project, &["build", ".", "--pak-only", "--out", out]));
    for file in [
        "pyvenv.cfg",
        "node_modules/a.tern",
        "__pycache__/b.tern",
        "data/x.pyc",
        "data/id_rsa",
        "data/old.ternpak",
        "data/test.pem",
    ] {
        assert!(
            built.contains(&format!("packages/venv/{file}")),
            "no {file} in: {built}"
        );
    }
    std::fs::remove_dir_all(&project).expect("removed");
    let ran = world.tern(&dist, &["run", "--headless", "g.ternpak"]);
    assert_eq!(succeeds(&ran), "whole!\n");
}

#[test]
fn a_lock_that_does_not_fit_its_repository_writes_nothing() {
    let world = World::new("lock");
    world.package("p.git", "p", "first");
    let project = world.project("game", "", "");
    succeeds(&world.tern(&project, &["add", &url("p.git")]));
    let lock = read(project.join("tern.lock"));
    std::fs::remove_dir_all(project.join("packages/p")).expect("removed");

    let digest = lock
        .lines()
        .find(|line| line.starts_with("sha256"))
        .expect("a digest");
    write(
        &project,
        &[("tern.lock", &lock.replace(digest, "sha256 = \"00\""))],
    );
    fails(&world.tern(&project, &["add"]), "was changed");
    assert_eq!(names(&project.join("packages")), [".gitattributes"]);

    write(
        &project,
        &[("tern.lock", &lock.replace("name = \"p\"", "name = \"q\""))],
    );
    fails(&world.tern(&project, &["add"]), "not of q");
    assert_eq!(names(&project.join("packages")), [".gitattributes"]);
}

/// A `packages` that is a link would make `tern add` write wherever it leads.
#[test]
fn a_packages_folder_that_is_a_link_is_not_written_through() {
    let world = World::new("link");
    world.package("p.git", "p", "first");
    let project = world.project("game", "", "");
    let elsewhere = world.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("a folder");
    let link = project.join("packages");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&elsewhere, &link).expect("a link");
    #[cfg(windows)]
    {
        // A junction needs no special rights.
        let [target, link] = [&elsewhere, &link].map(|p| p.components().collect::<PathBuf>());
        let mut mklink = Command::new("cmd");
        mklink.args(["/C", "mklink", "/J"]).arg(link).arg(target);
        succeeds(&mklink.output().expect("cmd runs"));
    }
    if std::fs::symlink_metadata(&link).is_err() {
        // Wine says that it made a junction and makes none.
        eprintln!("skipped: this system makes no junctions");
        return;
    }
    fails(
        &world.tern(&project, &["add", &url("p.git")]),
        "not a folder of the project",
    );
    assert!(names(&elsewhere).is_empty());
    assert!(!project.join("tern.lock").exists());
}
