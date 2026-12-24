//! The `te` API of Terminal Engine in plain Rust: what a script can do, with no scripting language in
//! it. Tern and Python bind to it, so both get the same behaviour, defaults, rounding and messages.
//!
//! - [`host`] is the boundary: values that cross it, and the [`ScriptHost`] trait through which the
//!   engine calls scripts.
//! - [`Shared`] is the engine's state. Every function of the API takes it, borrows it for a moment and
//!   never while a script runs (see [`engine`]).
//! - Each area of `docs/API.md` is a module with its own state and functions; [`names`] lists which
//!   names belong to which.
//! - [`session`] is the loop behind `te.run`, on a terminal or [`headless`].

pub mod app;
pub mod assets;
pub mod audio;
pub mod config;
pub mod console;
pub mod debug;
pub mod draw;
pub mod engine;
pub mod error;
pub mod error_overlay;
pub mod fs;
pub mod headless;
pub mod host;
pub mod image;
pub mod input;
pub mod ledger;
pub mod math;
pub mod mesh;
pub mod mock;
pub mod names;
pub mod node;
pub mod node2d;
pub mod node3d;
pub mod permissions;
pub mod physics;
pub mod project;
pub mod render3d;
pub mod screen;
pub mod session;
pub mod text;
pub mod time;
pub mod ui;
pub mod video;
pub mod watchdog;

pub use engine::{Launch, Shared};
pub use error::{ApiError, ApiResult, Error, ErrorKind, Result};
pub use host::{
    Arg, Change, ErrorClass, ErrorFrame, Interrupt, MemoryStats, Obj, Resumed, ScriptError,
    ScriptHost, TargetKey, Virtual, VirtualSet, Wait, WeakObj,
};

pub use glam::{DMat4, DQuat, DVec2, DVec3, DVec4};
pub use te_core::color::Rgba;
pub use te_term::{Backend, Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};
