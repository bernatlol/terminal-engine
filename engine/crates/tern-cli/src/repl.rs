//! `tern repl`: the interactive prompt. On a terminal it edits lines with history and completion;
//! on anything else it reads its input as it comes, without prompts.

use std::borrow::Cow;
use std::cell::RefCell;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use rustyline::completion::Completer;
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{CompletionType, Config, Context, DefaultEditor, Editor, Helper};
use tern_lang::{InputReader, ModuleId, SCRIPT_STACK_SIZE, Vm, needs_more};

use crate::{packages, script};

/// Where the entries come from in the tracebacks.
const FILENAME: &str = "<stdin>";

/// Arguments of `tern repl`.
#[derive(clap::Args)]
pub struct ReplArgs {
    /// The most memory the session may take, such as 512M or 4G; 0 sets no limit
    #[arg(long, default_value = script::DEFAULT_MEMORY_LIMIT, value_parser = script::parse_size)]
    memory_limit: usize,
}

pub fn run_repl(args: &ReplArgs) -> ExitCode {
    let memory_limit = args.memory_limit;
    // What the prompt imports is held to tern.lock as what a script imports is. The project is the
    // one that `import` takes `packages` from, here: not that of the script of `[project] main`.
    if let Some(root) = script::project_root(Path::new("")) {
        if let Err(message) = packages::verify(&root) {
            say(&format!("error: {message}"));
            return ExitCode::FAILURE;
        }
        // Nothing here is limited, so what `tern add` says of the program does not hold.
        if packages::listed(&root).is_ok_and(|names| !names.is_empty()) {
            say(
                "note: the prompt limits nothing: a package imported here may use any file that \
                 you can, whatever tern.toml says",
            );
        }
    }
    script::catch_ctrl_c();
    let worker = std::thread::Builder::new()
        .name("tern-repl".into())
        .stack_size(SCRIPT_STACK_SIZE)
        .spawn(move || session(memory_limit));
    match worker.map(|handle| handle.join()) {
        Ok(Ok(code)) => ExitCode::from(code),
        Ok(Err(_)) => {
            say("error: the prompt stopped unexpectedly");
            ExitCode::from(70)
        }
        Err(e) => {
            say(&format!("error: cannot start the prompt: {e}"));
            ExitCode::from(70)
        }
    }
}

/// A line on standard error, which does not panic when it cannot be written.
fn say(message: &str) {
    let _ = writeln!(io::stderr(), "{message}");
}

struct Session {
    vm: Rc<RefCell<Vm>>,
    main: ModuleId,
}

impl Session {
    fn new(memory_limit: usize) -> Option<Session> {
        let mut vm = script::machine(Box::new(io::stdout()), Path::new(""), memory_limit);
        vm.set_argv(vec![String::new()]);
        // `exit` and `quit` are there only at the prompt, as in Python.
        let start = "def exit(code=None):\n    raise SystemExit(code)\nquit = exit\n";
        let entry = tern_lang::parse(start, FILENAME).ok()?;
        let program = tern_lang::compile(&entry).ok()?;
        let main = vm.load_module(&program, "__main__", FILENAME, start);
        vm.execute(main).ok()?;
        Some(Session {
            vm: Rc::new(RefCell::new(vm)),
            main,
        })
    }

    /// Runs one entry. `Some` is the status to end the session with.
    fn run(&self, source: &str) -> Option<u8> {
        if source.trim().is_empty() {
            return None;
        }
        let entry = match tern_lang::parse(source, FILENAME) {
            Ok(entry) => entry,
            Err(errors) => {
                for error in errors {
                    let _ = write!(io::stderr(), "{}", error.render(source));
                }
                return None;
            }
        };
        let mut vm = self.vm.borrow_mut();
        let program = match vm.compile_entry(self.main, &entry) {
            Ok(program) => program,
            Err(error) => {
                let _ = write!(io::stderr(), "{}", error.render(source));
                return None;
            }
        };
        script::forget_ctrl_c();
        let result = vm.run_entry(self.main, &program, FILENAME, source);
        let Err(e) = result else {
            return None;
        };
        let _ = vm.flush();
        match e.exit_status() {
            // `KeyboardInterrupt` raised by the code does not end the session.
            Some(status) if !e.to_string().starts_with("Traceback") => {
                let text = e.to_string();
                if !text.is_empty() {
                    say(&text);
                }
                Some(status as u8)
            }
            _ => {
                say(&e.to_string());
                None
            }
        }
    }
}

/// Reads the lines of `input()` with an editor too. Reading them from the standard input on the
/// side would take keys from the editor of the prompt after a Ctrl+C.
fn input_reader() -> Option<InputReader> {
    let mut editor = DefaultEditor::new().ok()?;
    Some(Box::new(move |prompt| match editor.readline(prompt) {
        Ok(line) => Ok(Some(line)),
        Err(ReadlineError::Eof) => Ok(None),
        Err(ReadlineError::Interrupted) => Err(io::ErrorKind::Interrupted.into()),
        Err(e) => Err(io::Error::other(e)),
    }))
}

fn session(memory_limit: usize) -> u8 {
    let Some(session) = Session::new(memory_limit) else {
        say("error: the prompt could not start");
        return 70;
    };
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        if let Some(reader) = input_reader() {
            session.vm.borrow_mut().set_input_reader(reader);
        }
        interactive(&session)
    } else {
        piped(&session)
    }
}

/// Entries read from a pipe or a file, run as they are completed.
fn piped(session: &Session) -> u8 {
    let mut entry = String::new();
    loop {
        let mut line = String::new();
        let read = match io::stdin().lock().read_line(&mut line) {
            Ok(read) => read,
            Err(e) => {
                say(&format!("error: cannot read the input: {e}"));
                return 1;
            }
        };
        if read > 0 {
            let line = line.strip_suffix('\n').unwrap_or(&line);
            let line = line.strip_suffix('\r').unwrap_or(line);
            // A line at the margin ends the block before it, unless it goes on with it.
            let goes_on = ["elif", "else", "except", "finally"]
                .iter()
                .any(|word| line.starts_with(word));
            if !line.starts_with([' ', '\t']) && !line.trim().is_empty() && !goes_on {
                let closed = format!("{entry}\n");
                if !entry.is_empty() && needs_more(&entry) && !needs_more(&closed) {
                    if let Some(status) = session.run(&entry) {
                        return status;
                    }
                    entry.clear();
                }
            }
            entry.push_str(line);
            entry.push('\n');
            if needs_more(&entry) {
                continue;
            }
        }
        if let Some(status) = session.run(&entry) {
            return status;
        }
        entry.clear();
        if read == 0 {
            return 0;
        }
    }
}

/// What the editor asks the machine: the names that complete a line.
struct Completion {
    vm: Rc<RefCell<Vm>>,
    main: ModuleId,
}

impl Completer for Completion {
    type Candidate = String;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _context: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<String>)> {
        let before = &line[..pos];
        // At the start of a line, Tab indents.
        if before.trim().is_empty() {
            return Ok((pos, vec!["    ".to_string()]));
        }
        let Ok(mut vm) = self.vm.try_borrow_mut() else {
            return Ok((pos, Vec::new()));
        };
        let (replaced, names) = vm.completions(self.main, before);
        Ok((pos - replaced, names))
    }
}

impl Hinter for Completion {
    type Hint = String;
}

impl Highlighter for Completion {
    fn highlight_prompt<'b, 's: 'b, 'p: 'b>(
        &'s self,
        prompt: &'p str,
        _default: bool,
    ) -> Cow<'b, str> {
        Cow::Borrowed(prompt)
    }
}

impl Validator for Completion {}

impl Helper for Completion {}

/// Where the lines typed are kept between sessions.
fn history_file() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("TERN_HISTORY") {
        return (!path.is_empty()).then(|| PathBuf::from(path));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    Some(PathBuf::from(home).join(".tern_history"))
}

/// The indentation that the line after this one starts with.
fn next_indent(line: &str) -> String {
    let mut indent: String = line
        .chars()
        .take_while(|&c| c == ' ' || c == '\t')
        .collect();
    if line.trim_end().ends_with(':') {
        indent.push_str("    ");
    }
    indent
}

fn interactive(session: &Session) -> u8 {
    let config = Config::builder()
        .completion_type(CompletionType::List)
        .auto_add_history(false)
        .build();
    let mut editor: Editor<Completion, DefaultHistory> = match Editor::with_config(config) {
        Ok(editor) => editor,
        Err(e) => {
            say(&format!("warning: no line editing: {e}"));
            return piped(session);
        }
    };
    editor.set_helper(Some(Completion {
        vm: session.vm.clone(),
        main: session.main,
    }));
    let history = history_file();
    if let Some(history) = &history {
        // There is none the first time.
        let _ = editor.load_history(history);
    }
    println!(
        "Tern {} - type exit() or press Ctrl-{} to leave",
        env!("CARGO_PKG_VERSION"),
        if cfg!(windows) { "Z Enter" } else { "D" }
    );
    let mut entry = String::new();
    let status = loop {
        let (prompt, indent) = if entry.is_empty() {
            (">>> ", String::new())
        } else {
            let last = entry.lines().next_back().unwrap_or_default();
            ("... ", next_indent(last))
        };
        match editor.readline_with_initial(prompt, (&indent, "")) {
            Ok(line) => {
                // A line of blanks only ends a block.
                if !line.trim().is_empty() {
                    entry.push_str(&line);
                }
                entry.push('\n');
                if needs_more(&entry) {
                    continue;
                }
                let typed = entry.trim_end();
                if !typed.is_empty() {
                    // A history that cannot grow is not worth stopping for.
                    let _ = editor.add_history_entry(typed);
                }
                let done = session.run(&entry);
                entry.clear();
                if let Some(status) = done {
                    break status;
                }
            }
            // Ctrl+C drops what was typed.
            Err(ReadlineError::Interrupted) => {
                say("KeyboardInterrupt");
                entry.clear();
            }
            Err(ReadlineError::Eof) => break 0,
            Err(e) => {
                say(&format!("error: cannot read the input: {e}"));
                break 1;
            }
        }
    };
    if let Some(history) = &history
        && let Err(e) = editor.save_history(history)
    {
        say(&format!("warning: the history was not saved: {e}"));
    }
    status
}
