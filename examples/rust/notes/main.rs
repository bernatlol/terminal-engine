//! Example: a notes app with a list, an editor and saving, made of `te-ui` widgets.
//!
//! Usage, from the root of the repository:
//!   cargo run --release --manifest-path engine/Cargo.toml -p te-examples --example notes --
//!       [--dir FOLDER] [--headless] [--frames N] [--snapshot FILE.png]
//!
//! Each note is a text file in FOLDER (`out/notes` if not given): its first line is the title.
//!
//! Tab and the arrows move between the controls, the mouse works everywhere. Ctrl+S saves, Ctrl+N makes a
//! new note, Ctrl+Q leaves. Changes that were not saved are asked about, and Ctrl+C writes them.
//!
//! `--headless` uses no terminal: a script writes, saves and deletes notes in a folder of its own, which
//! it removes, and fails unless the files end up as expected. `--snapshot` implies it, and `--frames`
//! asks for at least that many frames.

use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use te_core::logging;
use te_term::cell::{CellGrid, Color};
use te_term::{
    App, Backend, Control, CrosstermBackend, Event, FrameInfo, HeadlessBackend, Key, KeyEvent,
    MouseButton, MouseEvent, MouseKind, RunOptions, run,
};
use te_ui::editor::MAX_TEXT;
use te_ui::{Align, Border, Ui, UiEvent, Widget, WidgetId};

const USAGE: &str = "Usage: notes [--dir FOLDER] [--headless] [--frames N] [--snapshot FILE.png]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (90, 26);
/// Larger files in the folder are not read. A title and a text of the longest a field holds (4 MiB
/// each) still fit, so that nothing written here is refused later.
const MAX_FILE: u64 = 9 * 1024 * 1024;
/// Characters of a title shown in a question.
const QUESTION_TITLE: usize = 40;

#[derive(Debug, Clone, Default)]
struct Note {
    title: String,
    body: String,
    /// The file it was read from or saved to.
    file: Option<PathBuf>,
    changed: bool,
}

impl Note {
    fn contents(&self) -> String {
        format!("{}\n{}", self.title, self.body)
    }

    /// The line of the list.
    fn entry(&self) -> String {
        let mark = if self.changed { "* " } else { "" };
        let title = if self.title.trim().is_empty() {
            "(untitled)"
        } else {
            &self.title
        };
        format!("{mark}{title}")
    }
}

/// Whether a field holds all of `text`: it writes each tab as four spaces, and cuts what is too long.
fn fits(text: &str) -> bool {
    text.len() + 3 * text.matches('\t').count() <= MAX_TEXT
}

/// The notes of `folder`, by file name, and what could not be read.
fn load(folder: &Path) -> (Vec<Note>, Vec<String>) {
    let mut files: Vec<PathBuf> = match fs::read_dir(folder) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "txt") && p.is_file())
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    let mut notes = Vec::new();
    let mut problems = Vec::new();
    for file in files {
        let read = fs::metadata(&file).and_then(|m| {
            if m.len() > MAX_FILE {
                Err(io::Error::other("the file is too large"))
            } else {
                fs::read_to_string(&file)
            }
        });
        match read {
            Ok(text) => {
                let text = text.replace("\r\n", "\n");
                let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
                // A note that the editor would cut is not opened: saving it would lose the rest.
                if !fits(title) || !fits(body) {
                    problems.push(format!("{}: too long to edit", file.display()));
                    continue;
                }
                notes.push(Note {
                    title: title.to_string(),
                    body: body.to_string(),
                    file: Some(file),
                    changed: false,
                });
            }
            Err(e) => problems.push(format!("{}: {e}", file.display())),
        }
    }
    (notes, problems)
}

/// A file name in `folder` that nothing uses.
fn new_file(folder: &Path) -> PathBuf {
    (1..)
        .map(|n| folder.join(format!("note-{n:04}.txt")))
        .find(|p| !p.exists())
        .expect("the folder cannot hold every number")
}

/// The widgets the program reads and changes.
struct Ids {
    list: WidgetId,
    title: WidgetId,
    body: WidgetId,
    new: WidgetId,
    delete: WidgetId,
    save: WidgetId,
    quit: WidgetId,
    status: WidgetId,
    confirm_delete: WidgetId,
    question: WidgetId,
    yes_delete: WidgetId,
    keep: WidgetId,
    confirm_quit: WidgetId,
    save_quit: WidgetId,
    discard: WidgetId,
    stay: WidgetId,
}

struct Notes {
    ui: Ui,
    ids: Ids,
    folder: PathBuf,
    notes: Vec<Note>,
    /// The note in the editor.
    current: usize,
    /// The user wrote something.
    touched: bool,
    /// Set when the user chose to leave without saving.
    discarded: bool,
    quit: bool,
    /// The events of a headless run, one for each frame.
    script: VecDeque<Event>,
}

fn build(ui: &mut Ui) -> Ids {
    let root = ui.root();
    let main = ui.add(root, Widget::hbox().grow(1.0));
    ui.add(
        main,
        Widget::panel("Notes")
            .width(28)
            // Narrow terminals squeeze it, but not its two buttons.
            .min_width(20)
            .padding(0)
            .border(Border::Round)
            .children([
                Widget::list(Vec::<String>::new()).grow(1.0).name("list"),
                Widget::hbox().gap(1).justify(Align::Center).children([
                    Widget::button("New").name("new"),
                    Widget::button("Delete").name("delete"),
                ]),
            ]),
    );
    ui.add(
        main,
        Widget::panel("Editor")
            .grow(1.0)
            .border(Border::Round)
            .children([
                Widget::text_input("").placeholder("Title").name("title"),
                Widget::label("").height(1),
                Widget::text_area("")
                    .placeholder("Write here...")
                    .grow(1.0)
                    .name("body"),
            ]),
    );
    ui.add(
        root,
        Widget::hbox().gap(1).children([
            Widget::button("Save").name("save"),
            Widget::button("Quit").name("quit"),
            // One line, cut short: a long message must not move the panels.
            Widget::label("").wrap(false).grow(1.0).name("status"),
        ]),
    );
    ui.add(
        root,
        Widget::label("Tab: next control · Ctrl+S save · Ctrl+N new · Ctrl+Q quit")
            .wrap(false)
            .color(Color::Rgb(135, 142, 165))
            .name("help"),
    );
    ui.add(
        root,
        Widget::dialog("Delete")
            .name("confirm_delete")
            .visible(false)
            .children([
                Widget::label("").name("question"),
                Widget::hbox().gap(1).justify(Align::Center).children([
                    Widget::button("Keep it").name("keep"),
                    Widget::button("Delete it").name("yes_delete"),
                ]),
            ]),
    );
    ui.add(
        root,
        Widget::dialog("Unsaved changes")
            .name("confirm_quit")
            .visible(false)
            .children([
                Widget::label("Save before leaving?"),
                Widget::hbox().gap(1).justify(Align::Center).children([
                    Widget::button("Save").name("save_quit"),
                    Widget::button("Discard").name("discard"),
                    Widget::button("Cancel").name("stay"),
                ]),
            ]),
    );
    ui.add_shortcut("ctrl+s", "save");
    ui.add_shortcut("ctrl+n", "new");
    ui.add_shortcut("ctrl+q", "quit");
    let id = |name: &str| ui.find(name).expect("just added");
    Ids {
        list: id("list"),
        title: id("title"),
        body: id("body"),
        new: id("new"),
        delete: id("delete"),
        save: id("save"),
        quit: id("quit"),
        status: id("status"),
        confirm_delete: id("confirm_delete"),
        question: id("question"),
        yes_delete: id("yes_delete"),
        keep: id("keep"),
        confirm_quit: id("confirm_quit"),
        save_quit: id("save_quit"),
        discard: id("discard"),
        stay: id("stay"),
    }
}

impl Notes {
    fn open(folder: &Path) -> Notes {
        let mut ui = Ui::new();
        let ids = build(&mut ui);
        let (mut notes, problems) = load(folder);
        if notes.is_empty() {
            notes.push(Note {
                title: "Welcome".into(),
                body: "These notes are plain text files.\n\nPress New to write another one.".into(),
                file: None,
                // Written to disk only if it is edited.
                changed: false,
            });
        }
        let mut app = Notes {
            ui,
            ids,
            folder: folder.to_path_buf(),
            notes,
            current: 0,
            touched: false,
            discarded: false,
            quit: false,
            script: VecDeque::new(),
        };
        app.show(0);
        app.status(&match problems.first() {
            Some(problem) if problems.len() > 1 => {
                format!("Not read ({} files): {problem}", problems.len())
            }
            Some(problem) => format!("Not read: {problem}"),
            None => format!("Folder: {}", folder.display()),
        });
        app
    }

    fn status(&mut self, text: &str) {
        self.ui.set_text(self.ids.status, text);
    }

    fn unsaved(&self) -> usize {
        self.notes.iter().filter(|n| n.changed).count()
    }

    fn refresh_list(&mut self) {
        let entries: Vec<String> = self.notes.iter().map(Note::entry).collect();
        self.ui.set_items(self.ids.list, entries);
        let selected = (!self.notes.is_empty()).then_some(self.current);
        self.ui.set_selected(self.ids.list, selected);
    }

    /// Puts a note in the editor.
    fn show(&mut self, index: usize) {
        self.current = index.min(self.notes.len().saturating_sub(1));
        let note = self.notes.get(self.current).cloned().unwrap_or_default();
        self.ui.set_text(self.ids.title, &note.title);
        self.ui.set_text(self.ids.body, &note.body);
        let any = !self.notes.is_empty();
        for id in [self.ids.title, self.ids.body, self.ids.delete] {
            self.ui.set_enabled(id, any);
        }
        self.refresh_list();
    }

    /// Takes the field that changed into the note. The other one stays as it was read, tabs and all.
    fn typed(&mut self, field: WidgetId) {
        let text = self.ui.text(field).unwrap_or_default().to_string();
        let title = field == self.ids.title;
        if let Some(note) = self.notes.get_mut(self.current) {
            *(if title {
                &mut note.title
            } else {
                &mut note.body
            }) = text;
            note.changed = true;
            self.touched = true;
        }
        self.refresh_list();
    }

    fn new_note(&mut self) {
        self.touched = true;
        self.notes.push(Note {
            changed: true,
            ..Note::default()
        });
        self.show(self.notes.len() - 1);
        self.ui.set_focus(Some(self.ids.title));
    }

    /// Writes every changed note. A file is written whole beside the old one and then takes its place, so
    /// that a failure does not lose the old text.
    fn save(&mut self) -> bool {
        let mut written = 0;
        let mut failure = None;
        if let Err(e) = fs::create_dir_all(&self.folder) {
            self.status(&format!("Could not make the folder: {e}"));
            return false;
        }
        for note in self.notes.iter_mut().filter(|n| n.changed) {
            let file = note.file.clone().unwrap_or_else(|| new_file(&self.folder));
            let temporary = file.with_extension("tmp");
            let done =
                fs::write(&temporary, note.contents()).and_then(|()| fs::rename(&temporary, &file));
            match done {
                Ok(()) => {
                    note.file = Some(file);
                    note.changed = false;
                    written += 1;
                }
                // The reason first: the path may not fit in the line.
                Err(e) => failure = Some(format!("{e} ({})", file.display())),
            }
        }
        self.refresh_list();
        match failure {
            None => {
                self.status(&format!("Saved ({written} written)"));
                true
            }
            Some(failure) => {
                self.status(&format!("Not saved: {failure}"));
                false
            }
        }
    }

    fn delete(&mut self) {
        if self.current >= self.notes.len() {
            return;
        }
        if let Some(file) = &self.notes[self.current].file
            && let Err(e) = fs::remove_file(file)
            && e.kind() != io::ErrorKind::NotFound
        {
            let message = format!("Could not delete {}: {e}", file.display());
            self.status(&message);
            return;
        }
        self.notes.remove(self.current);
        self.show(self.current);
        self.status("Deleted");
    }

    fn ask_delete(&mut self) {
        let Some(note) = self.notes.get(self.current) else {
            return;
        };
        let entry = note.entry();
        let mut title: String = entry
            .trim_start_matches("* ")
            .chars()
            .take(QUESTION_TITLE + 1)
            .collect();
        if title.chars().count() > QUESTION_TITLE {
            title.pop();
            title.push('…');
        }
        let question = format!("Delete \"{title}\"?");
        self.ui.set_text(self.ids.question, &question);
        self.ui.set_visible(self.ids.confirm_delete, true);
        self.ui.set_focus(Some(self.ids.keep));
    }

    fn ask_quit(&mut self) {
        if self.unsaved() == 0 {
            self.quit = true;
        } else {
            self.ui.set_visible(self.ids.confirm_quit, true);
            self.ui.set_focus(Some(self.ids.save_quit));
        }
    }

    /// Writes what was not saved when the program ends. If the folder cannot be written, the notes go
    /// to `rescue`, and if that fails too they are in the error, to be printed.
    fn leave(&mut self, rescue: &Path) -> Result<String, String> {
        if !self.touched || self.discarded || self.unsaved() == 0 {
            return Ok(format!("The notes are in {}", self.folder.display()));
        }
        if self.save() {
            return Ok(format!(
                "Unsaved notes were written to {}",
                self.folder.display()
            ));
        }
        let why = self
            .ui
            .text(self.ids.status)
            .unwrap_or_default()
            .to_string();
        self.folder = rescue.to_path_buf();
        for note in self.notes.iter_mut().filter(|n| n.changed) {
            note.file = None;
        }
        if self.save() {
            return Err(format!(
                "{why}. The unsaved notes were written to {}",
                rescue.display()
            ));
        }
        let texts: Vec<String> = self
            .notes
            .iter()
            .filter(|n| n.changed)
            .map(Note::contents)
            .collect();
        Err(format!(
            "{why}. The unsaved notes:\n{}",
            texts.join("\n-----\n")
        ))
    }

    /// Does what the user did with the widgets.
    fn act(&mut self) {
        for event in self.ui.take_events() {
            match event {
                UiEvent::Select(id, row) if id == self.ids.list => self.show(row),
                UiEvent::Activate(id, _) if id == self.ids.list => {
                    self.ui.set_focus(Some(self.ids.body));
                }
                UiEvent::Change(id) if id == self.ids.title || id == self.ids.body => {
                    self.typed(id);
                }
                UiEvent::Submit(id) if id == self.ids.title => {
                    self.ui.set_focus(Some(self.ids.body));
                }
                UiEvent::Click(id) if id == self.ids.new => self.new_note(),
                UiEvent::Click(id) if id == self.ids.delete => self.ask_delete(),
                UiEvent::Click(id) if id == self.ids.save => {
                    self.save();
                }
                UiEvent::Click(id) if id == self.ids.quit => self.ask_quit(),
                UiEvent::Click(id) if id == self.ids.keep => {
                    self.ui.set_visible(self.ids.confirm_delete, false);
                }
                UiEvent::Click(id) if id == self.ids.yes_delete => {
                    self.ui.set_visible(self.ids.confirm_delete, false);
                    self.delete();
                }
                UiEvent::Click(id) if id == self.ids.save_quit => {
                    self.ui.set_visible(self.ids.confirm_quit, false);
                    self.quit = self.save();
                }
                UiEvent::Click(id) if id == self.ids.discard => {
                    self.discarded = true;
                    self.quit = true;
                }
                UiEvent::Click(id) if id == self.ids.stay => {
                    self.ui.set_visible(self.ids.confirm_quit, false);
                }
                UiEvent::Shortcut(name) => match name.as_str() {
                    "save" => {
                        self.save();
                    }
                    "new" => self.new_note(),
                    "quit" => self.ask_quit(),
                    _ => {}
                },
                _ => {}
            }
        }
    }
}

impl App for Notes {
    fn event(&mut self, event: &Event) -> Control {
        self.ui.handle(event);
        self.act();
        if self.quit {
            Control::Quit
        } else {
            Control::Continue
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, _info: &FrameInfo) -> Control {
        grid.clear();
        self.ui.draw(grid);
        if let Some(event) = self.script.pop_front()
            && self.event(&event) == Control::Quit
        {
            return Control::Quit;
        }
        // Show what the event did.
        grid.clear();
        self.ui.draw(grid);
        Control::Continue
    }
}

fn key(key: Key) -> Event {
    Event::Key(KeyEvent::press(key))
}

fn ctrl(c: char) -> Event {
    let mut event = KeyEvent::press(Key::Char(c));
    (event.ctrl, event.text) = (true, None);
    Event::Key(event)
}

fn typed(text: &str) -> impl Iterator<Item = Event> + '_ {
    text.chars().map(|c| {
        if c == '\n' {
            return key(Key::Enter);
        }
        let mut event = KeyEvent::press(Key::Char(te_core::input::lower(c)));
        event.text = Some(c);
        Event::Key(event)
    })
}

/// What a headless run does: it writes two notes, saves, deletes one with the mouse and writes a third.
fn script(app: &mut Notes, backend_size: (u16, u16)) {
    let mut events: Vec<Event> = Vec::new();
    events.push(ctrl('n'));
    events.extend(typed(
        "Shopping list\n- apples 🍎\n- 漢字 practice book\n- coffee",
    ));
    events.push(ctrl('n'));
    events.extend(typed("To throw away"));
    events.push(ctrl('s'));
    // The Delete button, found where the layout puts it.
    app.ui.layout(backend_size.0, backend_size.1);
    let delete = app.ui.rect(app.ids.delete);
    let (col, row) = (delete.x as u16 + 2, delete.y as u16);
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        events.push(Event::Mouse(MouseEvent { col, row, kind }));
    }
    // The dialog starts on "Keep it": one to the right is "Delete it".
    events.extend([key(Key::Right), key(Key::Enter)]);
    events.push(ctrl('n'));
    events.extend(typed("Ideas 💡\nA game where the menu is the level.\n\nA very long line that the editor wraps by itself, to show that nothing runs out of the box."));
    events.push(ctrl('s'));
    app.script = events.into();
}

/// What must be on disk after [`script`].
fn check(folder: &Path, app: &Notes) -> Result<String, String> {
    if !app.script.is_empty() {
        return Err(format!("too few frames: {} events left", app.script.len()));
    }
    let (notes, problems) = load(folder);
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let titles: Vec<&str> = notes.iter().map(|n| n.title.as_str()).collect();
    if titles != ["Shopping list", "Ideas 💡"] {
        return Err(format!("unexpected notes on disk: {titles:?}"));
    }
    if notes[0].body != "- apples 🍎\n- 漢字 practice book\n- coffee" {
        return Err(format!("the list was saved as {:?}", notes[0].body));
    }
    if app.unsaved() != 0 {
        return Err("changes were left unsaved".into());
    }
    Ok(
        "Three notes written, one deleted with the mouse, the other two read back from disk."
            .into(),
    )
}

struct Args {
    folder: Option<PathBuf>,
    headless: bool,
    frames: Option<u64>,
    snapshot: Option<PathBuf>,
}

fn read_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        folder: None,
        headless: false,
        frames: None,
        snapshot: None,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--headless" => out.headless = true,
            "--dir" => out.folder = Some(PathBuf::from(value()?)),
            "--snapshot" => {
                out.snapshot = Some(PathBuf::from(value()?));
                out.headless = true;
            }
            "--frames" => {
                out.frames = Some(value()?.parse().map_err(|_| "--frames needs a number")?);
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(out)
}

/// Runs the script on a virtual screen and checks the files.
fn headless(args: &Args) -> Result<String, String> {
    let own = args.folder.is_none();
    let folder = args
        .folder
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("te-notes-{}", std::process::id())));
    if own && folder.exists() {
        fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
    }
    let mut app = Notes::open(&folder);
    script(&mut app, HEADLESS);
    // Every step of the script takes a frame.
    let frames = args.frames.unwrap_or(0).max(app.script.len() as u64 + 2);
    let mut backend = HeadlessBackend::new(HEADLESS.0, HEADLESS.1);
    let options = RunOptions {
        fps: 0,
        max_frames: Some(frames),
        max_duration: None,
    };
    let stats = run(&mut backend, &mut app, options).map_err(|e| e.to_string())?;
    if let Some(path) = &args.snapshot {
        // A made-up folder name would change from run to run.
        app.status("Saved");
        let mut grid = CellGrid::new(backend.size().0, backend.size().1);
        app.ui.draw(&mut grid);
        let picture = te_gfx::raster::render(&grid);
        te_gfx::io::save_png(&picture, path).map_err(|e| e.to_string())?;
    }
    let report = check(&folder, &app);
    if own {
        fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
    }
    report.map(|r| format!("Frames: {}. {r}", stats.frames))
}

/// Runs in the terminal. Returns what to say once it has been restored.
fn interactive(args: &Args) -> io::Result<String> {
    let folder = args.folder.clone().unwrap_or_else(|| "out/notes".into());
    let mut app = Notes::open(&folder);
    {
        let mut backend = CrosstermBackend::enter()?;
        let options = RunOptions {
            fps: 30,
            max_frames: args.frames,
            max_duration: None,
        };
        run(&mut backend, &mut app, options)?;
    }
    // Ctrl+C leaves without asking: what was written is not lost.
    let rescue = std::env::temp_dir().join(format!("te-notes-rescue-{}", std::process::id()));
    app.leave(&rescue).map_err(io::Error::other)
}

fn main() -> ExitCode {
    let args = match read_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = logging::init_file(Path::new("logs/tern.log")) {
        eprintln!("warning: no event log: {e}");
    }
    let result = if args.headless {
        headless(&args)
    } else {
        interactive(&args).map_err(|e| e.to_string())
    };
    match result {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("te-notes-{name}-{}", std::process::id()))
    }

    #[test]
    fn the_headless_script_writes_the_notes() {
        let args = read_args(["--headless".to_string()].into_iter()).unwrap();
        headless(&args).unwrap();
    }

    #[test]
    fn saved_notes_are_read_again_and_quitting_asks_about_changes() {
        let folder = folder("again");
        let _ = fs::remove_dir_all(&folder);
        let mut app = Notes::open(&folder);
        app.ui.layout(80, 24);
        app.event(&ctrl('s'));
        app.event(&ctrl('q'));
        assert!(app.quit, "nothing to ask about");

        let mut app = Notes::open(&folder);
        app.ui.layout(80, 24);
        assert_eq!(app.notes.len(), 1);
        assert_eq!(app.ui.text(app.ids.title), Some("Welcome"));
        app.ui.set_focus(Some(app.ids.title));
        app.ui.layout(80, 24);
        for event in typed("!") {
            app.event(&event);
        }
        app.event(&ctrl('q'));
        assert!(!app.quit && app.ui.is_visible(app.ids.confirm_quit));
        app.event(&key(Key::Esc));
        assert!(!app.quit && app.unsaved() == 1);
        app.event(&ctrl('q'));
        app.event(&key(Key::Enter));
        assert!(app.quit);
        let (notes, _) = load(&folder);
        assert_eq!(notes[0].title, "Welcome!");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn saving_loses_nothing_of_a_note() {
        let folder = folder("whole");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        // Longer than a field holds, as it is or once its tabs are spaces: left alone.
        let long = format!("big\n{}THE LAST LINE", "line\n".repeat(MAX_TEXT / 4));
        let tabs = format!("tabs\n{}", "\t".repeat(MAX_TEXT / 3));
        fs::write(folder.join("a.txt"), &long).unwrap();
        fs::write(folder.join("b.txt"), &tabs).unwrap();
        fs::write(folder.join("c.txt"), "title\n\tindented").unwrap();
        let mut app = Notes::open(&folder);
        assert_eq!(app.notes.len(), 1);
        let status = app.ui.text(app.ids.status).unwrap();
        assert!(status.contains("2 files"), "{status}");
        // Writing in the title leaves the text of the note as it was.
        app.ui.layout(80, 24);
        app.ui.set_focus(Some(app.ids.title));
        for event in typed("!") {
            app.event(&event);
        }
        app.event(&ctrl('s'));
        let saved = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!(saved("c.txt"), "title!\n\tindented");
        assert_eq!(saved("a.txt"), long);
        assert_eq!(saved("b.txt"), tabs);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_narrow_terminal_keeps_the_buttons_and_the_panels() {
        let mut app = Notes::open(&folder("narrow"));
        for (cols, rows) in [(30, 10), (24, 8)] {
            let mut grid = CellGrid::new(cols, rows);
            app.ui.draw(&mut grid);
            let screen = te_gfx::raster::to_text(&grid);
            assert!(screen.contains("[ New ] [ Delete ]"), "{screen}");
        }
        app.ui.layout(12, 5);
        assert!(app.ui.rect(app.ids.list).h > 0 || app.ui.rect(app.ids.body).h > 0);
        assert_eq!(app.ui.rect(app.ids.save).y, 3);
    }

    #[test]
    fn a_long_message_takes_one_line() {
        let mut app = Notes::open(&folder("status-of-a-folder-with-a-rather-long-name"));
        for (cols, rows) in [(24, 20), (50, 16), (80, 24)] {
            app.status("");
            app.ui.layout(cols, rows);
            let body = app.ui.rect(app.ids.body);
            app.status(&"Not saved: a long reason ".repeat(20));
            app.ui.layout(cols, rows);
            assert_eq!(app.ui.rect(app.ids.body), body, "{cols}x{rows}");
            assert_eq!(app.ui.rect(app.ids.status).h, 1);
        }
    }

    #[test]
    fn a_note_with_a_huge_title_can_be_deleted_and_read_again() {
        let folder = folder("huge");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let text = format!(
            "{}\n{}",
            "very long title ".repeat(200),
            "body\n".repeat(400_000)
        );
        fs::write(folder.join("b-long.txt"), text).unwrap();
        let mut app = Notes::open(&folder);
        assert_eq!(app.notes.len(), 1);
        app.ui.layout(80, 24);
        app.ui.set_focus(Some(app.ids.delete));
        app.ui.layout(80, 24);
        app.event(&key(Key::Enter));
        let mut grid = CellGrid::new(80, 24);
        app.ui.draw(&mut grid);
        let yes = app.ui.rect(app.ids.yes_delete);
        assert!(!yes.is_empty() && yes.bottom() <= 24, "{yes:?}");
        app.event(&key(Key::Right));
        app.event(&key(Key::Enter));
        assert!(app.notes.is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn notes_that_cannot_be_saved_on_the_way_out_are_not_lost() {
        let file = folder("not-a-folder");
        let rescue = folder("rescue");
        let _ = fs::remove_dir_all(&rescue);
        fs::write(&file, "in the way").unwrap();
        let mut app = Notes::open(&file);
        app.ui.layout(80, 24);
        app.event(&ctrl('n'));
        for event in typed("keep me") {
            app.event(&event);
        }
        let error = app.leave(&rescue).unwrap_err();
        assert!(error.contains(&rescue.display().to_string()), "{error}");
        assert_eq!(load(&rescue).0[0].title, "keep me");
        // With nowhere to write, the text is in the message.
        app.notes[app.current].changed = true;
        app.folder = file.clone();
        app.notes[app.current].file = None;
        let error = app.leave(&file).unwrap_err();
        assert!(error.contains("keep me"), "{error}");
        fs::remove_file(file).unwrap();
        fs::remove_dir_all(rescue).unwrap();
    }

    #[test]
    fn a_long_list_of_notes_leaves_the_buttons_on_screen() {
        let folder = folder("many");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        for n in 0..200 {
            let text = format!("note {n}\n{}", "line\n".repeat(100));
            fs::write(folder.join(format!("note-{n:04}.txt")), text).unwrap();
        }
        let mut app = Notes::open(&folder);
        for (cols, rows) in [(80, 24), (50, 12)] {
            app.ui.layout(cols, rows);
            for id in [app.ids.new, app.ids.save, app.ids.list, app.ids.body] {
                let r = app.ui.rect(id);
                assert!(
                    r.h > 0 && r.bottom() <= i32::from(rows),
                    "{r:?} on {rows} rows"
                );
            }
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
