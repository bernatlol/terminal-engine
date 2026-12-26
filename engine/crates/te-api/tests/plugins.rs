//! Whether a native plugin may be loaded: what a `tern.toml` says, what the user answers, and which
//! file the answer is for. Nothing is loaded here, so a file of any contents stands for a plugin.

mod common;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use common::Folder;
use te_api::engine::Launch;
use te_api::fs;
use te_api::permissions::{self, Answer, Asker, PluginQuestion, Question};
use te_api::project::Project;
use te_api::{ErrorKind, Shared};

/// Answers each question about a plugin with the next of its answers, and keeps the questions.
struct Script {
    answers: Vec<Answer>,
    asked: Rc<RefCell<Vec<PluginQuestion>>>,
}

impl Asker for Script {
    fn ask(&mut self, question: &Question) -> Option<Answer> {
        panic!("a plugin is not asked about as a file: {question:?}");
    }

    fn ask_plugin(&mut self, question: &PluginQuestion) -> Option<Answer> {
        self.asked.borrow_mut().push(question.clone());
        (!self.answers.is_empty()).then(|| self.answers.remove(0))
    }
}

type Asked = Rc<RefCell<Vec<PluginQuestion>>>;

const DECLARED: &str = "[permissions]\nnative_plugins = true\n";

/// The file of a plugin called `name` in the folder of a project.
fn file_of(name: &str) -> String {
    format!("game/plugins/{name}{}", std::env::consts::DLL_SUFFIX)
}

fn project(manifest: &str) -> (Folder, PathBuf) {
    let base = Folder::new("plugins");
    let game = base.path().join("game");
    base.write("game/tern.toml", manifest);
    base.write(&file_of("good"), "the first version");
    (base, game)
}

/// An engine of the project that is not headless, with a user folder, that answers as said.
fn engine(base: &Folder, answers: &[Answer]) -> (Shared, Asked) {
    let mut launch = Launch::headless(Project::in_folder(base.path().join("game")).unwrap());
    launch.options.headless = false;
    launch.data_dir = Some(base.path().join("user"));
    let asked = Asked::default();
    launch.asker = Box::new(Script {
        answers: answers.to_vec(),
        asked: asked.clone(),
    });
    (Shared::new(launch), asked)
}

/// What asking for a plugin comes to: its digest, or the kind and message of the refusal.
fn load(shared: &Shared, name: &str) -> Result<String, (ErrorKind, String)> {
    permissions::plugin(shared, "load", name)
        .map(|file| file.sha256)
        .map_err(|e| (e.kind, e.message))
}

fn refused(result: Result<String, (ErrorKind, String)>, part: &str) {
    let (kind, message) = result.expect_err("refused");
    assert_eq!(kind, ErrorKind::Permission, "{message}");
    assert!(message.contains(part), "no {part:?} in: {message}");
}

#[test]
fn the_project_has_to_declare_plugins() {
    for manifest in ["", "[permissions]\nnative_plugins = false\n"] {
        let (base, _) = project(manifest);
        let (shared, asked) = engine(&base, &[Answer::Always]);
        refused(load(&shared, "good"), "native_plugins = true");
        assert!(asked.borrow().is_empty(), "nothing to ask about");
    }
    // A folder with no tern.toml declares nothing.
    let (base, game) = project("");
    std::fs::remove_file(game.join("tern.toml")).unwrap();
    let (shared, asked) = engine(&base, &[Answer::Always]);
    refused(load(&shared, "good"), "native_plugins = true");
    assert!(asked.borrow().is_empty());
}

#[test]
fn declaring_is_not_enough_the_user_is_asked_about_the_file() {
    let (base, game) = project(DECLARED);
    let (shared, asked) = engine(&base, &[Answer::No]);
    refused(load(&shared, "good"), "did not allow");
    refused(load(&shared, "good"), "did not allow");
    let asked = asked.borrow();
    assert_eq!(asked.len(), 1, "a no is not asked about twice");
    assert_eq!(asked[0].project, game);
    assert_eq!(asked[0].file, base.path().join(file_of("good")));
    assert_eq!(asked[0].sha256.len(), 64);
    assert!(!asked[0].changed);
    let text = asked[0].text();
    assert!(
        text.contains(&asked[0].file.display().to_string()),
        "{text}"
    );
    assert!(text.contains(&asked[0].sha256), "{text}");
    assert!(text.contains("anything that you can"), "{text}");
    assert!(text.contains("not of the libraries"), "{text}");
    // The program had the screen before, and may have asked for the number.
    assert!(
        text.contains("whatever the program told you before"),
        "{text}"
    );
}

#[test]
fn once_is_for_this_run_and_always_for_the_file_as_it_is() {
    let (base, _) = project(DECLARED);
    let (shared, asked) = engine(&base, &[Answer::Once]);
    let first = load(&shared, "good").unwrap();
    assert_eq!(load(&shared, "good").as_ref(), Ok(&first));
    assert_eq!(asked.borrow().len(), 1);

    // Another run is asked again after "once".
    let (shared, asked) = engine(&base, &[Answer::Always]);
    load(&shared, "good").unwrap();
    assert_eq!(asked.borrow().len(), 1);

    // And not after "always".
    let (shared, asked) = engine(&base, &[]);
    assert_eq!(load(&shared, "good").as_ref(), Ok(&first));
    assert!(asked.borrow().is_empty());

    // Another file in its place is asked about, and says so. A no does not undo what was allowed.
    base.write(&file_of("good"), "another version");
    let (shared, asked) = engine(&base, &[Answer::No]);
    refused(load(&shared, "good"), "did not allow");
    assert!(asked.borrow()[0].changed);
    assert!(asked.borrow()[0].text().contains("it has changed"));
    assert_ne!(asked.borrow()[0].sha256, first);

    // Changed after the program loaded it: the system would give the library it has, so there is
    // nothing to ask about.
    base.write(&file_of("good"), "the first version");
    let (shared, asked) = engine(&base, &[Answer::Always]);
    load(&shared, "good").unwrap();
    base.write(&file_of("good"), "swapped");
    refused(
        load(&shared, "good"),
        "has changed since the program loaded it",
    );
    assert!(asked.borrow().is_empty());
}

#[test]
fn a_change_after_loading_is_said_as_such_without_a_terminal_too() {
    let (base, game) = project(DECLARED);
    let (kind, message) = {
        let launch = Launch::headless(Project::in_folder(&game).unwrap());
        load(&Shared::new(launch), "good").unwrap_err()
    };
    assert_eq!(kind, ErrorKind::Permission, "{message}");
    let digest = message
        .split("--allow plugin=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the digest is said")
        .to_string();
    let mut launch = Launch::headless(Project::in_folder(&game).unwrap());
    launch.options.allow_plugins = vec![digest];
    let shared = Shared::new(launch);
    load(&shared, "good").unwrap();
    base.write(&file_of("good"), "swapped");
    refused(
        load(&shared, "good"),
        "has changed since the program loaded it",
    );
}

/// Puts another file in the place of the plugin while the question is on the screen, as another
/// program could, and then says yes.
struct Swaps {
    file: PathBuf,
    by_rename: bool,
    answer: Answer,
    swapped: Rc<Cell<bool>>,
}

impl Asker for Swaps {
    fn ask(&mut self, question: &Question) -> Option<Answer> {
        panic!("a plugin is not asked about as a file: {question:?}");
    }

    fn ask_plugin(&mut self, _question: &PluginQuestion) -> Option<Answer> {
        let done = if self.by_rename {
            let other = self.file.with_extension("new");
            std::fs::write(&other, "swapped in").and_then(|()| std::fs::rename(&other, &self.file))
        } else {
            std::fs::write(&self.file, "swapped in")
        };
        self.swapped.set(done.is_ok());
        Some(self.answer)
    }
}

#[test]
fn a_file_replaced_while_it_is_asked_about_is_not_loaded() {
    for by_rename in [false, true] {
        for answer in [Answer::Once, Answer::Always] {
            let (base, game) = project(DECLARED);
            let swapped = Rc::new(Cell::new(false));
            let mut launch = Launch::headless(Project::in_folder(&game).unwrap());
            launch.options.headless = false;
            launch.data_dir = Some(base.path().join("user"));
            launch.asker = Box::new(Swaps {
                file: base.path().join(file_of("good")),
                by_rename,
                answer,
                swapped: swapped.clone(),
            });
            let result = load(&Shared::new(launch), "good");
            if swapped.get() {
                refused(result, "changed while it was being allowed");
                // Nothing was remembered, not even the file that was asked about.
                base.write(&file_of("good"), "the first version");
                let (shared, asked) = engine(&base, &[Answer::No]);
                refused(load(&shared, "good"), "did not allow");
                assert!(!asked.borrow()[0].changed);
            } else {
                // Windows holds the file while it is asked about, so it cannot be replaced.
                assert_eq!(std::env::consts::OS, "windows", "the file was not replaced");
                result.expect("the file that was asked about");
            }
        }
    }
}

#[test]
fn an_answer_is_for_one_project_and_one_name() {
    let (base, _) = project(DECLARED);
    base.write(&file_of("other"), "the first version");
    let (shared, _) = engine(&base, &[Answer::Always]);
    load(&shared, "good").unwrap();
    let (shared, asked) = engine(&base, &[]);
    refused(load(&shared, "other"), "there is no terminal to ask in");
    assert_eq!(asked.borrow().len(), 1);

    // The same files in another folder.
    let elsewhere = Folder::new("plugins-copy");
    elsewhere.write("game/tern.toml", DECLARED);
    elsewhere.write(&file_of("good"), "the first version");
    let mut launch = Launch::headless(Project::in_folder(elsewhere.path().join("game")).unwrap());
    launch.options.headless = false;
    launch.data_dir = Some(base.path().join("user"));
    let shared = Shared::new(launch);
    refused(load(&shared, "good"), "have not said yes");
}

#[test]
fn without_a_terminal_only_what_the_command_line_or_the_memory_allows() {
    let (base, game) = project(DECLARED);
    let headless = |allow: Vec<String>, remember: bool| {
        let mut launch = Launch::headless(Project::in_folder(&game).unwrap());
        launch.options.allow_plugins = allow;
        launch.data_dir = remember.then(|| base.path().join("user"));
        Shared::new(launch)
    };
    let (kind, message) = load(&headless(Vec::new(), true), "good").unwrap_err();
    assert_eq!(kind, ErrorKind::Permission);
    let digest = message
        .split("--allow plugin=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the digest is said")
        .to_string();
    assert_eq!(
        load(&headless(vec![digest.clone()], true), "good"),
        Ok(digest.clone())
    );
    // It is that file that the digest allows.
    let wrong = "0".repeat(64);
    refused(
        load(&headless(vec![wrong], true), "good"),
        "have not said yes",
    );
    base.write(&file_of("good"), "another version");
    refused(
        load(&headless(vec![digest], true), "good"),
        "have not said yes",
    );

    // What was answered in a terminal holds without one.
    let (shared, _) = engine(&base, &[Answer::Always]);
    let digest = load(&shared, "good").unwrap();
    assert_eq!(load(&headless(Vec::new(), true), "good"), Ok(digest));
    refused(
        load(&headless(Vec::new(), false), "good"),
        "have not said yes",
    );
}

#[test]
fn a_plugin_is_a_file_of_the_plugins_folder_and_is_named_without_a_path() {
    let (base, game) = project(DECLARED);
    base.write(&format!("outside{}", std::env::consts::DLL_SUFFIX), "bad");
    let (shared, asked) = engine(&base, &[Answer::Always; 20]);
    for name in [
        "",
        ".",
        "..",
        "../good",
        "../../outside",
        "plugins/good",
        r"a\b",
        "/etc/good",
        "C:good",
        "good.so",
        "Good",
        "con",
        "_good",
        "1good",
        &"a".repeat(65),
    ] {
        let (kind, message) = load(&shared, name).expect_err(name);
        assert_eq!(kind, ErrorKind::Value, "{name}: {message}");
    }
    let (kind, _) = load(&shared, "none").unwrap_err();
    assert_eq!(kind, ErrorKind::FileNotFound);
    std::fs::create_dir(game.join(format!("plugins/folder{}", std::env::consts::DLL_SUFFIX)))
        .unwrap();
    let (kind, _) = load(&shared, "folder").unwrap_err();
    assert_eq!(kind, ErrorKind::FileNotFound);
    // Not from the project folder itself, nor from a package.
    base.write(&format!("game/top{}", std::env::consts::DLL_SUFFIX), "no");
    base.write(
        &format!(
            "game/packages/p/plugins/theirs{}",
            std::env::consts::DLL_SUFFIX
        ),
        "no",
    );
    for name in ["top", "theirs"] {
        let (kind, _) = load(&shared, name).unwrap_err();
        assert_eq!(kind, ErrorKind::FileNotFound, "{name}");
    }
    assert!(asked.borrow().is_empty(), "nothing was asked about");
}

#[cfg(unix)]
#[test]
fn a_link_is_not_a_plugin() {
    use std::os::unix::fs::symlink;

    let (base, game) = project(DECLARED);
    let outside = base.write("outside.so", "bad");
    let suffix = std::env::consts::DLL_SUFFIX;
    symlink(&outside, game.join(format!("plugins/away{suffix}"))).unwrap();
    symlink(
        format!("good{suffix}"),
        game.join(format!("plugins/again{suffix}")),
    )
    .unwrap();
    symlink("nowhere", game.join(format!("plugins/broken{suffix}"))).unwrap();
    let (shared, asked) = engine(&base, &[Answer::Always; 4]);
    for name in ["away", "again", "broken"] {
        refused(load(&shared, name), "a link");
    }
    // The folder as a link, too.
    std::fs::rename(game.join("plugins"), game.join("real")).unwrap();
    symlink("real", game.join("plugins")).unwrap();
    let (shared2, asked2) = engine(&base, &[Answer::Always]);
    refused(load(&shared2, "good"), "a link");
    assert!(asked.borrow().is_empty() && asked2.borrow().is_empty());
}

#[test]
fn a_program_of_a_project_with_plugins_does_not_write_them() {
    let everything = "[permissions]\nfiles = [\".\"]\n";
    let (base, game) = project(&format!("{everything}native_plugins = true\n"));
    let (shared, _) = engine(&base, &[]);
    let suffix = std::env::consts::DLL_SUFFIX;
    for name in [
        format!("plugins/good{suffix}"),
        format!("plugins/new{suffix}"),
        "plugins/notes.txt".to_string(),
        "PLUGINS/notes.txt".to_string(),
    ] {
        // On a disk that tells capital letters apart the last is another folder, and is refused
        // all the same.
        let e = fs::write_text(&shared, &name, "x").expect_err(&name);
        assert_eq!(e.kind, ErrorKind::Permission, "{name}: {}", e.message);
    }
    assert_eq!(
        std::fs::read_to_string(base.path().join(file_of("good"))).unwrap(),
        "the first version"
    );
    fs::write_text(&shared, "notes.txt", "x").unwrap();

    // A project that does not declare them has an ordinary folder of that name.
    std::fs::write(game.join("tern.toml"), everything).unwrap();
    let (shared, _) = engine(&base, &[]);
    fs::write_text(&shared, "plugins/notes.txt", "x").unwrap();
}

#[test]
fn an_asker_that_says_nothing_of_plugins_loads_none() {
    /// One made before there were plugins, which says yes to every file.
    struct Yes;
    impl Asker for Yes {
        fn ask(&mut self, _question: &Question) -> Option<Answer> {
            Some(Answer::Always)
        }
    }
    let (base, game) = project(DECLARED);
    let mut launch = Launch::headless(Project::in_folder(&game).unwrap());
    launch.options.headless = false;
    launch.asker = Box::new(Yes);
    let shared = Shared::new(launch);
    refused(load(&shared, "good"), "have not said yes");
    drop(base);
}
