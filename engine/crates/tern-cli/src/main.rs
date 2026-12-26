//! The `tern` binary: command-line interface of Terminal Engine.
//!
//! There are `tern doctor`, `tern view`, `tern web`, `tern run`, `tern new`, `tern build`, `tern add`,
//! `tern remove`, `tern repl`, `tern check`, `tern fmt`, `tern doc`, `tern lsp` and `tern home`. A copy
//! of the binary with a game at its end, as `tern build` makes it, is that game and has no commands.
//! The other commands are not built yet (see `docs/DESIGN.md` §5.15).

mod build;
mod check;
mod doc;
mod fmt;
mod game;
mod git;
mod home;
mod new;
mod output;
mod packages;
mod repl;
mod run;
mod script;
mod view;
mod web;
mod web_full;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use te_core::logging;
use te_term::caps;
use te_term::doctor;
use te_term::{GlyphSet, Glyphs, Utf8Console};

/// Command-line interface of `tern`.
#[derive(Parser)]
#[command(
    name = "tern",
    version,
    about = "Terminal Engine: game and app engine for the terminal",
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// Available commands.
#[derive(Subcommand)]
enum Commands {
    /// Diagnostic: what this terminal supports, plus a glyph test
    Doctor {
        /// Repeat the glyph test even if it is already saved
        #[arg(long)]
        glyphs: bool,
    },
    /// Show a picture, a video, a sound or an OBJ model: keys 1-7 change the drawing mode, D the dithering,
    /// C the colors
    View(view::ViewArgs),
    /// Browse the web: a light browser without JavaScript, or with --full Edge or Chrome shown in the
    /// terminal
    Web(web::WebArgs),
    /// Run a Tern script (.tern); it prints to the terminal like any program
    Run(run::RunArgs),
    /// Make a new project: a 2D game, a 3D scene or a program with a list
    New(new::NewArgs),
    /// Pack a project into a .ternpak and a standalone program that needs no `tern` to be played
    Build(build::BuildArgs),
    /// Add a package, a git repository of Tern code, to a project; without an address, fetch what
    /// tern.lock lists
    Add(packages::AddArgs),
    /// Remove a package that `tern add` put in a project
    Remove(packages::RemoveArgs),
    /// Type Tern at a prompt, which runs each entry and shows its value
    Repl(repl::ReplArgs),
    /// Find the errors of Tern files without running them: syntax, undefined names and annotated types
    Check(check::CheckArgs),
    /// Rewrite Tern files in the standard layout, or list those that would change
    Fmt(fmt::FmtArgs),
    /// Documentation of the module te: every name, its parameters and what it does
    Doc(doc::DocArgs),
    /// Start the Tern language server on standard input and output (used by editors)
    Lsp(check::LspArgs),
    /// Tern Home, a desktop in the terminal: games, apps, your files and projects, and an editor
    Home(home::HomeArgs),
}

fn main() -> ExitCode {
    if let Some(code) = game::run_if_packed() {
        return code;
    }
    let cli = Cli::parse();
    match &cli.command {
        Commands::Run(args) => return run::run_script(args),
        Commands::New(args) => return new::run_new(args),
        Commands::Build(args) => return build::run_build(args),
        Commands::Add(args) => return packages::run_add(args),
        Commands::Remove(args) => return packages::run_remove(args),
        Commands::Repl(args) => return repl::run_repl(args),
        Commands::Check(args) => return check::run_check(args),
        Commands::Fmt(args) => return fmt::run_fmt(args),
        Commands::Doc(args) => return doc::run_doc(args),
        Commands::Lsp(_) => return check::run_lsp(),
        Commands::Home(args) => return home::run_home(args),
        Commands::Web(args) => {
            init_log();
            return web::run_web(args);
        }
        Commands::Doctor { .. } | Commands::View(_) => {}
    }
    let result = match cli.command {
        Commands::Doctor { glyphs } => doctor(glyphs),
        Commands::View(args) => {
            init_log();
            view::run_view(&args)
        }
        Commands::Web(_)
        | Commands::Run(_)
        | Commands::New(_)
        | Commands::Build(_)
        | Commands::Add(_)
        | Commands::Remove(_)
        | Commands::Repl(_)
        | Commands::Check(_)
        | Commands::Fmt(_)
        | Commands::Doc(_)
        | Commands::Lsp(_)
        | Commands::Home(_) => {
            unreachable!("handled above")
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn init_log() {
    // Under `tern home`, what is not a program of the user's own writes where Home does.
    let path = std::env::var_os(home::LOG_VARIABLE)
        .map_or_else(|| PathBuf::from("logs/tern.log"), PathBuf::from);
    if let Err(e) = logging::init_file(&path) {
        eprintln!("warning: no event log: {e}");
    }
}

fn doctor(repeat_glyphs: bool) -> io::Result<()> {
    let _utf8 = Utf8Console::enable();
    init_log();
    tracing::info!("tern doctor");

    let mut caps = caps::load_or_detect();
    let size = doctor::terminal_size();
    // Both programs that video needs, looked for where the player looks.
    let ffmpeg = te_media::Tools::find().is_some();
    let cache = caps::cache_path();
    let report = doctor::report(&caps, size, ffmpeg, cache.as_deref());
    println!("{report}");

    if repeat_glyphs || !caps.glyphs.is_complete() {
        glyph_test(&mut caps.glyphs)?;
        caps::save_glyphs(&caps.glyphs)?;
        println!("\nGlyph test saved.");
    }
    Ok(())
}

/// Shows each glyph set and asks whether it looks right.
fn glyph_test(glyphs: &mut Glyphs) -> io::Result<()> {
    println!("\nGlyph test. Look at each row and say whether it looks right.");
    println!(
        "\"Looks right\" = you see drawings. If you see empty squares or question marks, answer n.\n"
    );
    for set in GlyphSet::ALL {
        let name = set.name();
        println!("{name}:");
        let chars = set.chars();
        for row in chars.chunks(30) {
            let text: String = row.iter().collect();
            println!("  {text}");
        }
        let ok = ask(&format!("Do the {name} look right? [y/n]: "))?;
        glyphs.set(set, ok);
    }
    Ok(())
}

/// Asks a yes/no question. Accepts y/yes and n/no.
fn ask(question: &str) -> io::Result<bool> {
    loop {
        print!("{question}");
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "no answer on standard input",
            ));
        }
        match line.trim().to_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => println!("Please answer y or n."),
        }
    }
}
