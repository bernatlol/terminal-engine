//! The state of the engine: one part per area, behind one `RefCell`.
//!
//! # Borrow rules
//!
//! 1. The state is only reached through [`Shared`], whose closure keeps the borrow from escaping.
//! 2. Arguments are converted before borrowing: turning a script value into Rust data can run script.
//!    The functions of this crate take Rust data, so a binding does this by construction.
//! 3. No [`crate::ScriptHost`] method is called while the engine is borrowed. What both reads state and
//!    calls scripts takes `(&Shared, &mut dyn ScriptHost)` and borrows around each call.
//! 4. No [`crate::Obj`] is dropped while the engine is borrowed: take it out and drop it afterwards.
//! 5. Destructors of the values a binding holds never borrow the engine; they push to [`Drops`], which
//!    the engine empties between callbacks ([`crate::time::collect`], [`crate::node::collect`]).
//!
//! Each area module owns its `State` type and is the only one that changes what is inside, so that
//! areas grow without touching each other.

use std::cell::RefCell;
use std::io::{self, Write};
use std::path::PathBuf;
use std::rc::Rc;

use te_term::caps::{self, Caps};
use te_term::{Backend, CrosstermBackend};

use crate::config::CliOptions;
use crate::permissions::Asker;
use crate::project::Project;
use crate::session::RunHooks;
use crate::{
    app, assets, audio, console, debug, draw, fs, image, input, ledger, mesh, node, node2d, node3d,
    permissions, physics, render3d, screen, session, text, time, ui,
};

/// Opens the terminal when a window is first shown, and says what it supports.
pub type TerminalFactory = Box<dyn FnMut() -> io::Result<(Box<dyn Backend>, Caps)>>;

/// What the program that runs a script gives the engine.
pub struct Launch {
    /// The folder of the program and its `tern.toml`.
    pub project: Project,
    /// Command line settings.
    pub options: CliOptions,
    /// The user's folder for saves and permissions, `~/.tern`. `None` if there is none: then saving
    /// fails and no permission is remembered.
    pub data_dir: Option<PathBuf>,
    /// Where `print` goes while the engine does not own a terminal.
    pub stdout: Box<dyn Write>,
    /// Opens the terminal.
    pub open_terminal: TerminalFactory,
    /// Asks the user for permission while no window is open.
    pub asker: Box<dyn Asker>,
    /// Called after every frame, for tests and tools.
    pub hooks: Option<Box<dyn RunHooks>>,
}

impl Launch {
    /// A real program: the terminal, standard output, the user's folder.
    pub fn new(project: Project) -> Self {
        Self {
            project,
            options: CliOptions::default(),
            data_dir: crate::project::user_data_dir(),
            stdout: Box::new(io::stdout()),
            open_terminal: Box::new(|| {
                // Asked first: it talks to the terminal.
                let caps = caps::load_or_detect();
                let backend = CrosstermBackend::enter()?;
                Ok((Box::new(backend) as Box<dyn Backend>, caps))
            }),
            asker: Box::new(permissions::StdinAsker),
            hooks: None,
        }
    }

    /// A program with no terminal for tests: headless, no user folder, output thrown away and every
    /// question answered with no.
    pub fn headless(project: Project) -> Self {
        Self {
            project,
            options: CliOptions {
                headless: true,
                ..CliOptions::default()
            },
            data_dir: None,
            stdout: Box::new(io::sink()),
            open_terminal: Box::new(|| Err(io::Error::other("there is no terminal"))),
            asker: Box::new(permissions::Deny),
            hooks: None,
        }
    }
}

/// Identifiers of script values that were dropped and whose engine side has to go too. A binding's
/// destructors push here; they never borrow the engine.
#[derive(Debug, Default)]
pub struct Drops {
    pub(crate) nodes: RefCell<Vec<te_scene::NodeId>>,
    pub(crate) signals: RefCell<Vec<te_scene::SignalId>>,
}

/// The engine's state.
pub(crate) struct Engine {
    pub project: Project,
    pub options: CliOptions,

    pub app: app::State,
    pub session: session::State,
    pub screen: screen::State,
    pub draw: draw::State,
    pub image: image::State,
    pub text: text::State,
    pub input: input::State,
    pub time: time::State,
    pub node: node::State,
    // The areas that are not built yet have nothing to read.
    #[allow(dead_code)]
    pub node2d: node2d::State,
    #[allow(dead_code)]
    pub node3d: node3d::State,
    #[allow(dead_code)]
    pub mesh: mesh::State,
    pub render3d: render3d::State,
    pub audio: audio::State,
    pub assets: assets::State,
    pub fs: fs::State,
    pub permissions: permissions::State,
    pub console: console::State,
    pub debug: debug::State,
    pub ledger: ledger::State,
    pub physics: physics::State,
    pub ui: ui::State,
}

impl Engine {
    fn new(launch: Launch) -> Self {
        let Launch {
            project,
            options,
            data_dir,
            stdout,
            open_terminal,
            asker,
            hooks,
        } = launch;
        Engine {
            app: app::State::default(),
            session: session::State::new(open_terminal, hooks),
            screen: screen::State::new(&project, &options),
            draw: draw::State::default(),
            image: image::State::default(),
            text: text::State::default(),
            input: input::State::default(),
            time: time::State::new(&options),
            node: node::State::default(),
            node2d: node2d::State::default(),
            node3d: node3d::State::default(),
            mesh: mesh::State::default(),
            render3d: render3d::State::default(),
            audio: audio::State::new(&options),
            assets: assets::State::new(&project),
            fs: fs::State::new(&project, data_dir.as_deref()),
            permissions: permissions::State::new(&project, &options, data_dir.as_deref(), asker),
            console: console::State::new(stdout),
            debug: debug::State::default(),
            ledger: ledger::State::default(),
            physics: physics::State::default(),
            ui: ui::State::default(),
            project,
            options,
        }
    }
}

/// The engine, shared by everything that a binding creates. Cloning it gives another reference to the
/// same engine.
#[derive(Clone)]
pub struct Shared {
    engine: Rc<RefCell<Engine>>,
    drops: Rc<Drops>,
}

impl Shared {
    /// An engine for one program.
    pub fn new(launch: Launch) -> Self {
        let drops = Rc::new(Drops::default());
        Self {
            engine: Rc::new(RefCell::new(Engine::new(launch))),
            drops,
        }
    }

    /// Borrows the engine for the length of `f`, which must not call a script, drop an [`crate::Obj`]
    /// or borrow again (see the rules of this module). Breaking the last one is a bug and panics.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut Engine) -> R) -> R {
        f(&mut self.engine.borrow_mut())
    }

    /// The queues of dropped values, which destructors can reach at any time.
    pub(crate) fn drops(&self) -> Rc<Drops> {
        self.drops.clone()
    }

    /// The project of the running program.
    pub fn project(&self) -> Project {
        self.with(|e| e.project.clone())
    }

    /// The command line settings.
    pub fn options(&self) -> CliOptions {
        self.with(|e| e.options.clone())
    }
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shared")
    }
}
