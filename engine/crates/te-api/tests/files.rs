//! The project's files: permissions, `te.fs`, saving, and loading assets.

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::Folder;
use te_api::engine::Launch;
use te_api::fs::{self, Data};
use te_api::image::{Image, SpriteSheet};
use te_api::permissions::{self, Access, Answer, Asker, Question};
use te_api::project::Project;
use te_api::{ApiResult, ErrorKind, Rgba, Shared};

/// Answers each question with the next of its answers, and keeps the questions.
struct Script {
    answers: Vec<Answer>,
    asked: Rc<RefCell<Vec<Question>>>,
}

impl Asker for Script {
    fn ask(&mut self, question: &Question) -> Option<Answer> {
        self.asked.borrow_mut().push(question.clone());
        (!self.answers.is_empty()).then(|| self.answers.remove(0))
    }
}

/// An engine of the project in `folder`, not headless, that asks a script of answers.
fn launch(folder: &Path, answers: &[Answer]) -> (Launch, Rc<RefCell<Vec<Question>>>) {
    let mut launch = Launch::headless(Project::in_folder(folder).unwrap());
    launch.options.headless = false;
    let asked = Rc::new(RefCell::new(Vec::new()));
    launch.asker = Box::new(Script {
        answers: answers.to_vec(),
        asked: asked.clone(),
    });
    (launch, asked)
}

fn engine(folder: &Path) -> Shared {
    Shared::new(Launch::headless(Project::in_folder(folder).unwrap()))
}

fn kind<T: std::fmt::Debug>(result: ApiResult<T>) -> ErrorKind {
    result.unwrap_err().kind
}

/// A project with a data folder it declares, and a folder next to it that it does not own.
fn project(manifest: &str) -> (Folder, std::path::PathBuf) {
    let base = Folder::new("files");
    let game = base.path().join("game");
    base.write("game/tern.toml", manifest);
    base.write("game/data/a.txt", "inside");
    base.write("game/secret.txt", "of the project");
    base.write("other/b.txt", "outside");
    (base, game)
}

const DECLARED: &str = "[permissions]\nfiles = [\"./data\"]\n";

#[test]
fn a_listed_folder_is_read_and_written_and_nothing_else() {
    let (base, game) = project(DECLARED);
    let shared = engine(&game);
    assert_eq!(fs::read_text(&shared, "data/a.txt").unwrap(), "inside");
    fs::write_text(&shared, "data/new.txt", "made").unwrap();
    assert_eq!(fs::read_text(&shared, "./data/new.txt").unwrap(), "made");
    assert_eq!(fs::exists(&shared, "data/none"), Ok(false));
    assert_eq!(fs::list(&shared, "data").unwrap(), ["a.txt", "new.txt"]);
    assert_eq!(
        kind(fs::read_text(&shared, "data/none")),
        ErrorKind::FileNotFound
    );
    assert_eq!(
        kind(fs::write_text(&shared, "data/no/such.txt", "")),
        ErrorKind::FileNotFound
    );
    assert_eq!(kind(fs::write_text(&shared, "data", "")), ErrorKind::Os);
    assert_eq!(kind(fs::read_text(&shared, "data")), ErrorKind::Os);
    base.write("game/data/bin", [0xff, 0xfe]);
    assert_eq!(kind(fs::read_text(&shared, "data/bin")), ErrorKind::Value);

    for path in [
        "secret.txt",
        "data/../secret.txt",
        "../other/b.txt",
        "data/../../other/b.txt",
        "tern.toml",
        ".",
    ] {
        let error = fs::read_text(&shared, path).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Permission, "{path}: {error}");
        assert_eq!(
            kind(fs::write_text(&shared, path, "x")),
            ErrorKind::Permission,
            "{path}"
        );
        assert_eq!(kind(fs::exists(&shared, path)), ErrorKind::Permission);
    }
    let error = fs::read_text(&shared, "secret.txt").unwrap_err();
    assert!(
        error.message.contains("add \"./secret.txt\" to files"),
        "{error}"
    );
    let outside = fs::read_text(&shared, "../other/b.txt").unwrap_err();
    assert!(outside.message.contains("--allow files="), "{outside}");
    assert_eq!(kind(fs::read_text(&shared, "")), ErrorKind::Value);
    assert_eq!(kind(fs::read_text(&shared, "a\0b")), ErrorKind::Value);
}

#[cfg(unix)]
#[test]
fn links_are_followed_before_deciding() {
    use std::os::unix::fs::symlink;
    let (base, game) = project(DECLARED);
    let other = base.path().join("other");
    symlink(&other, game.join("data/out")).unwrap();
    symlink(other.join("b.txt"), game.join("data/file")).unwrap();
    symlink(other.join("not-yet"), game.join("data/dangling")).unwrap();
    symlink("../secret.txt", game.join("data/secret")).unwrap();
    symlink("loop", game.join("data/loop")).unwrap();
    let shared = engine(&game);
    for path in [
        "data/out/b.txt",
        "data/file",
        "data/secret",
        "data/out/../secret.txt",
    ] {
        assert_eq!(
            kind(fs::read_text(&shared, path)),
            ErrorKind::Permission,
            "{path}"
        );
    }
    for path in ["data/dangling", "data/out/new.txt", "data/file"] {
        assert_eq!(
            kind(fs::write_text(&shared, path, "x")),
            ErrorKind::Permission,
            "{path}"
        );
    }
    assert!(!other.join("not-yet").exists() && !other.join("new.txt").exists());
    assert_eq!(kind(fs::read_text(&shared, "data/loop")), ErrorKind::Os);
    // A link to a listed place is that place.
    symlink(game.join("data"), game.join("also")).unwrap();
    assert_eq!(fs::read_text(&shared, "also/a.txt").unwrap(), "inside");
}

#[test]
fn outside_the_project_a_listing_is_not_enough() {
    let (base, game) = project("[permissions]\nfiles = [\"../other\"]\n");
    let other = base.path().join("other");
    // Headless: nobody is asked.
    let shared = engine(&game);
    assert_eq!(
        kind(fs::read_text(&shared, "../other/b.txt")),
        ErrorKind::Permission
    );

    let (start, asked) = launch(&game, &[Answer::Once]);
    let shared = Shared::new(start);
    assert_eq!(fs::read_text(&shared, "../other/b.txt").unwrap(), "outside");
    fs::write_text(&shared, "../other/c.txt", "c").unwrap();
    let asked = asked.borrow();
    assert_eq!(asked.len(), 1, "once covers the listed folder: {asked:?}");
    // The question has the path as the system spells it, which on Windows is not how it was made.
    let resolved = std::fs::canonicalize(&other).unwrap();
    assert_eq!(
        (asked[0].path.as_path(), asked[0].declared),
        (resolved.as_path(), true)
    );
    assert!(asked[0].text().contains("tern.toml lists it"));
}

#[test]
fn a_question_can_be_refused_and_is_not_repeated() {
    let (_base, game) = project("");
    let (start, asked) = launch(&game, &[Answer::No]);
    let shared = Shared::new(start);
    for _ in 0..3 {
        assert_eq!(
            kind(fs::read_text(&shared, "secret.txt")),
            ErrorKind::Permission
        );
    }
    assert_eq!(asked.borrow().len(), 1);
    assert!(!asked.borrow()[0].declared);
    // Nobody to ask.
    assert_eq!(
        kind(fs::read_text(&shared, "data/a.txt")),
        ErrorKind::Permission
    );
}

#[test]
fn always_is_remembered_for_that_project_only() {
    let (base, game) = project("");
    let data_dir = base.path().join("user");
    let (mut start, asked) = launch(&game, &[Answer::Always]);
    start.data_dir = Some(data_dir.clone());
    let shared = Shared::new(start);
    fs::read_text(&shared, "secret.txt").unwrap();
    assert_eq!(asked.borrow().len(), 1);
    let store = std::fs::read_to_string(data_dir.join("permissions.toml")).unwrap();
    assert!(store.contains("secret.txt"), "{store}");

    let (mut start, asked) = launch(&game, &[]);
    start.data_dir = Some(data_dir.clone());
    let shared = Shared::new(start);
    fs::read_text(&shared, "secret.txt").unwrap();
    assert!(asked.borrow().is_empty());
    assert_eq!(
        kind(fs::read_text(&shared, "data/a.txt")),
        ErrorKind::Permission
    );

    base.write("second/secret.txt", "x");
    let (mut start, _) = launch(&base.path().join("second"), &[]);
    start.data_dir = Some(data_dir.clone());
    let shared = Shared::new(start);
    assert_eq!(
        kind(fs::read_text(&shared, "secret.txt")),
        ErrorKind::Permission
    );

    // Even with everything allowed, a program cannot write the answers.
    let (mut start, _) = launch(&game, &[]);
    start.data_dir = Some(data_dir.clone());
    start.options.allow_files = vec![base.path().to_path_buf()];
    let shared = Shared::new(start);
    fs::read_text(&shared, "../user/permissions.toml").unwrap();
    assert_eq!(
        kind(fs::write_text(&shared, "../user/permissions.toml", "")),
        ErrorKind::Permission
    );
}

#[test]
fn allow_on_the_command_line() {
    let (base, game) = project("");
    let mut start = Launch::headless(Project::in_folder(&game).unwrap());
    start.options.allow_files = vec![base.path().join("other")];
    let shared = Shared::new(start);
    assert_eq!(fs::read_text(&shared, "../other/b.txt").unwrap(), "outside");
    assert_eq!(
        kind(fs::read_text(&shared, "secret.txt")),
        ErrorKind::Permission
    );
}

#[test]
fn allow_read_on_the_command_line_is_not_leave_to_write() {
    let (base, game) = project("");
    let mut start = Launch::headless(Project::in_folder(&game).unwrap());
    start.options.allow_read = vec![base.path().join("other")];
    let shared = Shared::new(start);
    assert_eq!(fs::read_text(&shared, "../other/b.txt").unwrap(), "outside");
    assert_eq!(fs::list(&shared, "../other").unwrap(), ["b.txt"]);
    assert_eq!(
        kind(fs::write_text(&shared, "../other/b.txt", "changed")),
        ErrorKind::Permission
    );
    assert_eq!(
        kind(fs::write_text(&shared, "../other/new.txt", "")),
        ErrorKind::Permission
    );
    assert_eq!(
        kind(fs::read_text(&shared, "secret.txt")),
        ErrorKind::Permission
    );
}

fn png(width: u32, height: u32, color: Rgba) -> Vec<u8> {
    let folder = Folder::new("png");
    let file = folder.path().join("p.png");
    te_gfx::io::save_png(&te_gfx::Framebuffer::filled(width, height, color), &file).unwrap();
    std::fs::read(file).unwrap()
}

#[test]
fn assets_of_the_project_are_free_and_outside_ones_are_not() {
    let (base, game) = project("");
    let red = Rgba::rgb(255, 0, 0);
    base.write("game/img/red.png", png(4, 2, red));
    base.write("other/blue.png", png(2, 2, Rgba::rgb(0, 0, 255)));
    base.write("game/broken.png", "not a picture");
    let shared = engine(&game);
    let image = Image::load(&shared, "img/red.png").unwrap();
    assert_eq!(
        (image.width(), image.height(), image.get(1, 1)),
        (4, 2, red)
    );
    assert_eq!(image.get(4, 0), Rgba::TRANSPARENT);
    assert_eq!(
        kind(Image::load(&shared, "img/none.png")),
        ErrorKind::FileNotFound
    );
    assert_eq!(kind(Image::load(&shared, "broken.png")), ErrorKind::Value);
    assert_eq!(
        kind(Image::load(&shared, "../other/blue.png")),
        ErrorKind::Permission
    );

    let mut start = Launch::headless(Project::in_folder(&game).unwrap());
    start.options.allow_files = vec![base.path().join("other")];
    let shared = Shared::new(start);
    let image = Image::load(&shared, "../other/blue.png").unwrap();
    assert_eq!(image.get(0, 0), Rgba::rgb(0, 0, 255));
    assert_eq!(
        kind(Image::load(&shared, "../other/none.png")),
        ErrorKind::FileNotFound
    );
}

#[test]
fn an_image_is_copied_on_its_first_write_and_saved_where_allowed() {
    let (base, game) = project(DECLARED);
    base.write("game/img.png", png(3, 3, Rgba::WHITE));
    let shared = engine(&game);
    let first = Image::load(&shared, "img.png").unwrap();
    let second = Image::load(&shared, "img.png").unwrap();
    let version = first.version();
    first.set(1, 1, Rgba::BLACK);
    first.set(-1, 0, Rgba::BLACK);
    first.set(3, 0, Rgba::BLACK);
    assert_eq!(first.get(1, 1), Rgba::BLACK);
    assert_eq!(second.get(1, 1), Rgba::WHITE);
    assert!(first.version() > version);
    let same = first.clone();
    same.set(0, 0, Rgba::BLACK);
    assert_eq!(first.get(0, 0), Rgba::BLACK);
    assert_eq!(same.id(), first.id());

    first.save(&shared, "data/out.png").unwrap();
    let saved = te_gfx::io::load(game.join("data/out.png")).unwrap();
    assert_eq!(saved.get(1, 1), Some(Rgba::BLACK));
    assert_eq!(kind(first.save(&shared, "out.png")), ErrorKind::Permission);

    let part = first.crop(1, 1, 3, 3).unwrap();
    assert_eq!(part.get(0, 0), Rgba::BLACK);
    assert_eq!(part.get(2, 2), Rgba::TRANSPARENT);
    let big = first.scaled(6, 6, false).unwrap();
    assert_eq!((big.width(), big.get(2, 2)), (6, Rgba::BLACK));
    for (w, h) in [(0, 1), (1, -1), (20_000, 1), (10_000, 10_000)] {
        assert_eq!(kind(Image::new(w, h, Rgba::BLACK)), ErrorKind::Value);
        assert_eq!(kind(first.crop(0, 0, w, h)), ErrorKind::Value);
        assert_eq!(kind(first.scaled(w, h, true)), ErrorKind::Value);
    }

    let sheet = SpriteSheet::new(first.clone(), 1, 3).unwrap();
    assert_eq!(sheet.frame_count(), 3);
    assert_eq!(sheet.frame(2).unwrap(), te_gfx::Rect::new(2, 0, 1, 3));
    assert_eq!(kind(sheet.frame(3)), ErrorKind::Index);
    assert_eq!(kind(sheet.frame(-1)), ErrorKind::Index);
    assert_eq!(
        kind(SpriteSheet::new(first.clone(), 4, 1)),
        ErrorKind::Value
    );
    assert_eq!(kind(SpriteSheet::new(first, 0, 1)), ErrorKind::Value);
}

#[test]
fn a_snapshot_folder_needs_no_permission() {
    let (_base, game) = project("");
    let shared = engine(&game);
    let allowed = |path| permissions::check(&shared, "f", path, Access::Snapshot).is_ok();
    assert!(allowed("out/shot.png"));
    assert!(!allowed("shot.png"));
    assert!(!allowed("out/../shot.png"));
}

#[test]
fn saving_and_loading() {
    let (base, game) = project("[project]\nname = \"My Game!\"\n");
    let data_dir = base.path().join("user");
    let start = || {
        let mut start = Launch::headless(Project::in_folder(&game).unwrap());
        start.data_dir = Some(data_dir.clone());
        Shared::new(start)
    };
    let shared = start();
    assert_eq!(fs::load(&shared, "best"), Ok(None));
    let data = Data::Dict(vec![
        ("z".into(), Data::Int(3)),
        ("a".into(), Data::Float(1.0)),
        (
            "list".into(),
            Data::List(vec![
                Data::None,
                Data::Bool(true),
                Data::Str("é \"q\"\n".into()),
                Data::Float(-2.5e-9),
                Data::Int(i64::MIN),
            ]),
        ),
    ]);
    fs::save(&shared, "best", &data).unwrap();
    // The order of a dict is kept, and a float stays a float.
    assert_eq!(fs::load(&start(), "best"), Ok(Some(data)));
    let folder = std::fs::read_dir(data_dir.join("saves"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("My_Game_-"),
        "{folder:?}"
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

    for key in [
        "",
        "a/b",
        "..",
        "a.json",
        "é",
        &"x".repeat(65),
        "CON",
        "lpt1",
    ] {
        assert_eq!(kind(fs::save(&shared, key, &Data::None)), ErrorKind::Value);
        assert_eq!(kind(fs::load(&shared, key)), ErrorKind::Value);
    }
    assert_eq!(
        kind(fs::save(&shared, "k", &Data::Float(f64::NAN))),
        ErrorKind::Value
    );
    let mut deep = Data::None;
    for _ in 0..=fs::MAX_DEPTH {
        deep = Data::List(vec![deep]);
    }
    assert_eq!(kind(fs::save(&shared, "k", &deep)), ErrorKind::Value);
    std::fs::write(folder.join("bad.json"), "{ not json").unwrap();
    assert_eq!(kind(fs::load(&shared, "bad")), ErrorKind::Value);
    std::fs::write(folder.join("deep.json"), "[".repeat(100_000)).unwrap();
    assert_eq!(kind(fs::load(&shared, "deep")), ErrorKind::Value);

    // No user folder.
    let shared = engine(&game);
    assert_eq!(kind(fs::save(&shared, "k", &Data::None)), ErrorKind::Os);
}

#[test]
fn a_yes_to_reading_is_not_a_yes_to_writing() {
    let (_base, game) = project("");
    let (start, asked) = launch(&game, &[Answer::Once, Answer::No]);
    let shared = Shared::new(start);
    fs::read_text(&shared, "secret.txt").unwrap();
    assert_eq!(
        kind(fs::write_text(&shared, "secret.txt", "over")),
        ErrorKind::Permission
    );
    assert_eq!(
        std::fs::read_to_string(game.join("secret.txt")).unwrap(),
        "of the project"
    );
    // Writing was asked apart, and its refusal leaves reading as it was.
    fs::read_text(&shared, "secret.txt").unwrap();
    assert_eq!(
        kind(fs::write_text(&shared, "secret.txt", "over")),
        ErrorKind::Permission
    );
    let asked = asked.borrow();
    let writes: Vec<bool> = asked.iter().map(|q| q.write).collect();
    assert_eq!(writes, [false, true]);
    assert!(asked[1].text().contains("wants to read and write"));
}

#[test]
fn a_refused_write_can_still_be_asked_to_be_read_and_a_refused_read_covers_writing() {
    let (_base, game) = project("");
    let (start, asked) = launch(&game, &[Answer::No, Answer::Once, Answer::No]);
    let shared = Shared::new(start);
    assert_eq!(
        kind(fs::write_text(&shared, "secret.txt", "over")),
        ErrorKind::Permission
    );
    fs::read_text(&shared, "secret.txt").unwrap();
    assert_eq!(asked.borrow().len(), 2);
    assert_eq!(
        kind(fs::read_text(&shared, "data/a.txt")),
        ErrorKind::Permission
    );
    assert_eq!(
        kind(fs::write_text(&shared, "data/a.txt", "over")),
        ErrorKind::Permission
    );
    assert_eq!(asked.borrow().len(), 3);
}

#[test]
fn always_keeps_reading_and_writing_apart() {
    let (base, game) = project("");
    let data_dir = base.path().join("user");
    let start = |answers: &[Answer]| {
        let (mut start, asked) = launch(&game, answers);
        start.data_dir = Some(data_dir.clone());
        (Shared::new(start), asked)
    };
    let (shared, _) = start(&[Answer::Always]);
    fs::read_text(&shared, "secret.txt").unwrap();

    let (shared, asked) = start(&[]);
    fs::read_text(&shared, "secret.txt").unwrap();
    assert_eq!(
        kind(fs::write_text(&shared, "secret.txt", "over")),
        ErrorKind::Permission
    );
    assert_eq!(asked.borrow().len(), 1);
    assert!(asked.borrow()[0].write);

    let (shared, _) = start(&[Answer::Always]);
    fs::write_text(&shared, "secret.txt", "new").unwrap();
    let (shared, asked) = start(&[]);
    fs::write_text(&shared, "secret.txt", "newer").unwrap();
    assert_eq!(fs::read_text(&shared, "secret.txt").unwrap(), "newer");
    assert!(asked.borrow().is_empty());
}

#[test]
fn a_listed_place_outside_is_asked_for_reading_and_writing() {
    let (_base, game) = project("[permissions]\nfiles = [\"../other\"]\n");
    let (start, asked) = launch(&game, &[Answer::Once]);
    let shared = Shared::new(start);
    fs::read_text(&shared, "../other/b.txt").unwrap();
    fs::write_text(&shared, "../other/b.txt", "new").unwrap();
    let asked = asked.borrow();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].write && asked[0].text().contains("read and write"),
        "{asked:?}"
    );
}

#[test]
fn a_damaged_answers_file_is_not_written_over() {
    let (base, game) = project("");
    let store = base.write("user/permissions.toml", "[\"/elsewhere\"]\nfiles = [");
    let (mut start, _) = launch(&game, &[Answer::Always]);
    start.data_dir = Some(base.path().join("user"));
    let shared = Shared::new(start);
    // Allowed, though it cannot be remembered.
    fs::read_text(&shared, "secret.txt").unwrap();
    assert_eq!(
        std::fs::read_to_string(store).unwrap(),
        "[\"/elsewhere\"]\nfiles = ["
    );
}

#[test]
fn a_question_does_not_show_marks_that_reorder_text() {
    let (_base, game) = project("");
    let (start, asked) = launch(&game, &[Answer::No]);
    let shared = Shared::new(start);
    let name = "gpj.\u{202e}txt\u{2066}\u{200f}\u{2029}.a";
    let _ = fs::read_text(&shared, name);
    let text = asked.borrow()[0].text();
    assert!(text.contains("gpj.?txt???.a"), "{text:?}");
}

#[cfg(unix)]
#[test]
fn a_link_put_where_a_file_was_allowed_is_not_allowed() {
    let (base, game) = project("");
    let data_dir = base.path().join("user");
    base.write("game/notes.txt", "mine");
    let (mut start, _) = launch(&game, &[Answer::Always]);
    start.data_dir = Some(data_dir.clone());
    fs::write_text(&Shared::new(start), "notes.txt", "still mine").unwrap();

    std::fs::remove_file(game.join("notes.txt")).unwrap();
    std::os::unix::fs::symlink("../other/b.txt", game.join("notes.txt")).unwrap();
    let (mut start, asked) = launch(&game, &[]);
    start.data_dir = Some(data_dir);
    let shared = Shared::new(start);
    assert_eq!(
        kind(fs::write_text(&shared, "notes.txt", "over")),
        ErrorKind::Permission
    );
    assert_eq!(
        kind(fs::read_text(&shared, "notes.txt")),
        ErrorKind::Permission
    );
    assert_eq!(asked.borrow().len(), 2, "asked about where it leads now");
}

#[test]
fn places_on_the_network_are_refused_without_asking() {
    let (_base, game) = project("");
    let (mut start, asked) = launch(&game, &[Answer::Once, Answer::Once]);
    // Everything of this machine allowed: only the network is left to refuse.
    if cfg!(unix) {
        start.options.allow_files = vec!["/".into()];
    }
    let shared = Shared::new(start);
    for path in [
        r"\\host.invalid\share\x",
        "//host.invalid/share/x",
        r"\??\UNC\host.invalid\share\x",
        r"\\?\UNC\host.invalid\share\x",
    ] {
        for error in [
            fs::read_text(&shared, path).unwrap_err(),
            fs::exists(&shared, path).unwrap_err(),
            fs::write_text(&shared, path, "x").unwrap_err(),
            Image::load(&shared, path).unwrap_err(),
        ] {
            assert_eq!(error.kind, ErrorKind::Permission, "{path}: {error}");
            assert!(error.message.contains("on the network"), "{error}");
        }
    }
    assert!(asked.borrow().is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_to_the_network_is_not_followed() {
    let (_base, game) = project("");
    let away = "//host.invalid/share";
    std::os::unix::fs::symlink(away, game.join("away")).unwrap();
    let mut start = Launch::headless(Project::in_folder(&game).unwrap());
    start.options.allow_files = vec!["/".into()];
    let shared = Shared::new(start);
    let error = fs::exists(&shared, "away/x").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Permission);
    assert!(error.message.contains("on the network"), "{error}");

    // Nor is a project file that is such a link.
    std::fs::remove_file(game.join("tern.toml")).unwrap();
    std::os::unix::fs::symlink(away, game.join("tern.toml")).unwrap();
    assert_eq!(kind(Project::in_folder(&game)), ErrorKind::Os);
    assert_eq!(
        kind(Project::of_script(game.join("main.tern"))),
        ErrorKind::Os
    );
}

/// Takes its time to say yes.
struct Slow;

impl Asker for Slow {
    fn ask(&mut self, _question: &Question) -> Option<Answer> {
        std::thread::sleep(std::time::Duration::from_millis(300));
        Some(Answer::Once)
    }
}

#[test]
fn the_time_to_answer_is_not_the_programs() {
    let (_base, game) = project("");
    let (mut start, _) = launch(&game, &[]);
    start.asker = Box::new(Slow);
    let shared = Shared::new(start);
    let watchdog = te_api::watchdog::watchdog(&shared);
    watchdog.set_budget(Some(std::time::Duration::from_millis(200)));
    let _running = watchdog.scope(1);
    fs::read_text(&shared, "secret.txt").unwrap();
    assert!(!watchdog.expired());
}

#[test]
fn a_path_with_dots_has_the_project_of_where_it_leads() {
    let base = Folder::new("dots");
    base.write("trusted/tern.toml", "");
    base.write("trusted/sub/a.tern", "");
    base.write("downloads/evil.tern", "");
    let path = base.path().join("trusted/sub/../../downloads/evil.tern");
    let project = Project::of_script(path).unwrap();
    assert_eq!(project.root, base.path().join("downloads"));
    assert_eq!(
        project.script,
        Some(base.path().join("downloads/evil.tern"))
    );
    #[cfg(unix)]
    {
        let link = base.path().join("trusted/link");
        std::os::unix::fs::symlink("../downloads", &link).unwrap();
        let project = Project::of_script(link.join("evil.tern")).unwrap();
        assert_eq!(project.root, base.path().join("downloads"));
    }
}

#[test]
fn saves_do_not_depend_on_how_the_program_is_spelled() {
    let (base, game) = project("");
    base.write("game/main.tern", "");
    let data_dir = base.path().join("user");
    let start = |script: std::path::PathBuf| {
        let mut start = Launch::headless(Project::of_script(script).unwrap());
        start.data_dir = Some(data_dir.clone());
        Shared::new(start)
    };
    fs::save(&start(game.join("main.tern")), "k", &Data::Int(1)).unwrap();
    let mut spellings = vec![game.join("data/../main.tern")];
    if cfg!(unix) {
        let link = base.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&game, &link).unwrap();
        spellings.push(link.join("main.tern"));
    }
    for script in spellings {
        let found = fs::load(&start(script.clone()), "k");
        assert_eq!(found, Ok(Some(Data::Int(1))), "{script:?}");
    }
}

/// An engine of the project in `game` that was also allowed all of `allowed`.
fn allowed_all_of(game: &Path, allowed: &Path) -> Shared {
    let mut launch = Launch::headless(Project::in_folder(game).unwrap());
    launch.options.allow_files = vec![allowed.to_path_buf()];
    Shared::new(launch)
}

fn may(shared: &Shared, path: &Path, access: Access) -> bool {
    permissions::check(shared, "f", path.to_str().unwrap(), access).is_ok()
}

#[test]
fn a_project_with_packages_is_not_changed_by_way_of_a_folder() {
    let (base, game) = project("[permissions]\nfiles = [\".\"]\n");
    let top = base.path();
    base.write("evil/deep/er/tern.toml", "");
    base.write("locks/TERN.LOCK", "");
    base.write("repository/.git/config", "");
    let moved = [
        game.clone(),
        top.to_path_buf(),
        top.parent().unwrap().to_path_buf(),
        top.join("evil"),
        top.join("locks"),
        top.join("repository"),
    ];
    // Without packages these are folders as any other.
    let shared = allowed_all_of(&game, top.parent().unwrap());
    for path in &moved {
        assert!(may(&shared, path, Access::Delete), "{}", path.display());
    }
    base.write("game/tern.lock", "version = 1\n");
    let shared = allowed_all_of(&game, top.parent().unwrap());
    for path in &moved {
        assert!(!may(&shared, path, Access::Delete), "{}", path.display());
        // As `os.makedirs(path, exist_ok=True)` asks.
        assert!(may(&shared, path, Access::Write), "{}", path.display());
    }
    assert!(!may(&shared, Path::new("."), Access::Delete));
    assert!(!may(&shared, Path::new("data/.."), Access::Delete));
    for path in [
        top.join("other"),
        top.join("other/b.txt"),
        game.join("data"),
    ] {
        assert!(may(&shared, &path, Access::Delete), "{}", path.display());
    }
}

#[test]
#[cfg(unix)]
fn what_a_linked_project_file_leads_to_is_kept_with_it() {
    use std::os::unix::fs::symlink;
    let (base, game) = project("");
    let top = base.path();
    base.write("shared/tern.toml", "[permissions]\nfiles = [\".\"]\n");
    base.write("locks/the.lock", "version = 1\n");
    std::fs::remove_file(game.join("tern.toml")).unwrap();
    symlink("../shared/tern.toml", game.join("tern.toml")).unwrap();
    symlink("../locks/the.lock", game.join("tern.lock")).unwrap();
    let shared = allowed_all_of(&game, top);
    for name in ["tern.toml", "tern.lock"] {
        // The link and what it leads to.
        for access in [Access::Write, Access::Delete] {
            assert!(!may(&shared, &game.join(name), access), "{name} {access:?}");
        }
    }
    for target in ["shared/tern.toml", "locks/the.lock"] {
        assert!(!may(&shared, &top.join(target), Access::Write), "{target}");
        assert!(may(&shared, &top.join(target), Access::Read), "{target}");
    }
    assert!(!may(&shared, &top.join("locks"), Access::Delete));
    // A link elsewhere that leads to a kept file is not a way around.
    symlink("tern.toml", game.join("also")).unwrap();
    assert!(!may(&shared, &game.join("also"), Access::Write));
    assert!(may(&shared, &game.join("notes.txt"), Access::Write));
}

#[test]
fn the_folder_of_the_remembered_answers_is_not_moved() {
    let (base, game) = project("[permissions]\nfiles = [\".\"]\n");
    let top = base.path();
    base.write("user/engine/permissions.toml", "");
    let mut launch = Launch::headless(Project::in_folder(&game).unwrap());
    launch.options.allow_files = vec![top.to_path_buf()];
    launch.data_dir = Some(top.join("user/engine"));
    let shared = Shared::new(launch);
    for path in ["user", "user/engine", "user/engine/permissions.toml"] {
        assert!(!may(&shared, &top.join(path), Access::Delete), "{path}");
    }
    assert!(may(&shared, &top.join("other"), Access::Delete));
}
