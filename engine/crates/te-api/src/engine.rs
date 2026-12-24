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
use std::path::{Path, PathBuf};
use std::rc::Rc;

use te_term::caps::{self, Caps};
use te_term::{Backend, CrosstermBackend};

use crate::config::CliOptions;
use crate::permissions::Asker;
use crate::project::Project;
use crate::session::RunHooks;
use crate::{
    app, assets, audio, console, debug, draw, fs, image, input, ledger, mesh, node, node2d, node3d,
    permissions, physics, render3d, screen, session, text, time, ui, video,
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
            asker: Box::new(permissions::StdinAsker::default()),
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
    data_dir: Option<PathBuf>,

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
    pub video: video::State,
}

/// What an area's `State::new` may need. Every area that is not built yet takes it, so that building
/// one does not change this file.
pub(crate) struct Setup<'a> {
    pub project: &'a Project,
    pub options: &'a CliOptions,
    /// For an area that keeps something of the user's.
    #[allow(dead_code)]
    pub data_dir: Option<&'a Path>,
}

/// The parts of the engine that belong to one run of the program: a restart makes them again.
struct Program {
    app: app::State,
    screen: screen::State,
    draw: draw::State,
    image: image::State,
    text: text::State,
    input: input::State,
    time: time::State,
    node: node::State,
    node2d: node2d::State,
    node3d: node3d::State,
    mesh: mesh::State,
    render3d: render3d::State,
    audio: audio::State,
    assets: assets::State,
    ledger: ledger::State,
    physics: physics::State,
    ui: ui::State,
    video: video::State,
}

impl Program {
    fn new(setup: &Setup<'_>) -> Self {
        Program {
            app: app::State::default(),
            screen: screen::State::new(setup.project, setup.options),
            draw: draw::State::default(),
            image: image::State::default(),
            text: text::State::default(),
            input: input::State::default(),
            time: time::State::new(setup.options),
            node: node::State::default(),
            node2d: node2d::State::new(setup),
            node3d: node3d::State::new(setup),
            mesh: mesh::State::new(setup),
            render3d: render3d::State::new(setup),
            audio: audio::State::new(setup.options),
            assets: assets::State::new(setup.project),
            ledger: ledger::State::default(),
            physics: physics::State::new(setup),
            ui: ui::State::new(setup),
            video: video::State::default(),
        }
    }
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
        let program = Program::new(&Setup {
            project: &project,
            options: &options,
            data_dir: data_dir.as_deref(),
        });
        let Program {
            app,
            screen,
            draw,
            image,
            text,
            input,
            time,
            node,
            node2d,
            node3d,
            mesh,
            render3d,
            audio,
            assets,
            ledger,
            physics,
            ui,
            video,
        } = program;
        Engine {
            app,
            session: session::State::new(open_terminal, hooks),
            screen,
            draw,
            image,
            text,
            input,
            time,
            node,
            node2d,
            node3d,
            mesh,
            render3d,
            audio,
            assets,
            fs: fs::State::new(&project, data_dir.as_deref()),
            permissions: permissions::State::new(&project, &options, data_dir.as_deref(), asker),
            console: console::State::new(stdout),
            debug: debug::State::default(),
            ledger,
            physics,
            ui,
            video,
            data_dir,
            project,
            options,
        }
    }

    /// Replaces the parts of the program by new ones and gives the old ones, to be dropped outside the
    /// borrow. The terminal, the console, the permissions, the saves and the debug settings stay.
    fn restart(&mut self) -> Program {
        let new = Program::new(&Setup {
            project: &self.project,
            options: &self.options,
            data_dir: self.data_dir.as_deref(),
        });
        use std::mem::replace;
        Program {
            app: replace(&mut self.app, new.app),
            screen: replace(&mut self.screen, new.screen),
            draw: replace(&mut self.draw, new.draw),
            image: replace(&mut self.image, new.image),
            text: replace(&mut self.text, new.text),
            input: replace(&mut self.input, new.input),
            time: replace(&mut self.time, new.time),
            node: replace(&mut self.node, new.node),
            node2d: replace(&mut self.node2d, new.node2d),
            node3d: replace(&mut self.node3d, new.node3d),
            mesh: replace(&mut self.mesh, new.mesh),
            render3d: replace(&mut self.render3d, new.render3d),
            audio: replace(&mut self.audio, new.audio),
            assets: replace(&mut self.assets, new.assets),
            ledger: replace(&mut self.ledger, new.ledger),
            physics: replace(&mut self.physics, new.physics),
            ui: replace(&mut self.ui, new.ui),
            video: replace(&mut self.video, new.video),
        }
    }
}

/// The engine, shared by everything that a binding creates. Cloning it gives another reference to the
/// same engine.
#[derive(Clone)]
pub struct Shared {
    engine: Rc<RefCell<Engine>>,
    /// The queues of the program that runs now.
    drops: Rc<RefCell<Rc<Drops>>>,
}

impl Shared {
    /// An engine for one program.
    pub fn new(launch: Launch) -> Self {
        Self {
            engine: Rc::new(RefCell::new(Engine::new(launch))),
            drops: Rc::default(),
        }
    }

    /// Borrows the engine for the length of `f`, which must not call a script, drop an [`crate::Obj`]
    /// or borrow again (see the rules of this module). Breaking the last one is a bug and panics.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut Engine) -> R) -> R {
        f(&mut self.engine.borrow_mut())
    }

    /// The queues of dropped values, which destructors can reach at any time.
    pub(crate) fn drops(&self) -> Rc<Drops> {
        self.drops.borrow().clone()
    }

    /// Makes the engine ready to run the program again from the start (F5), with a new machine of the
    /// language: every node, timer, app, asset and setting of the program goes. The terminal (if it
    /// was left open), the console, the permissions that were given and the command line stay.
    ///
    /// Drop the old machine before or after: what it still releases goes nowhere.
    pub fn restart(&self) {
        // New queues: the identifiers of the old program mean nothing in the new one.
        let old_drops = self.drops.replace(Rc::default());
        let old = self.with(Engine::restart);
        drop(old);
        drop(old_drops);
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
