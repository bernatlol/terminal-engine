//! The game of Terminal Engine: the fixed-step loop, the node tree, signals, timers and
//! coroutines, and the node types. Collisions come from `te-physics`, 3D from `te-3d`. See
//! ADR 013.
//!
//! - [`Tree`] holds nodes; each node type is a [`NodeKind`].
//! - [`Scheduler`] keeps time in logic steps, and [`Signal`] the connections.
//! - [`Space`] turns bodies, areas and tile maps into collisions, and [`Speakers`] audio sources
//!   into sound.
//! - [`Stage`] puts it all together for a game written in Rust, run by [`run_game`].

mod draw;
mod game;
mod nodes2d;
mod nodes3d;
mod nodes_game;
mod sched;
mod signal;
mod space;
mod speakers;
mod stage;
mod tree;

pub use draw::{DrawItem, Painter, draw_2d, draw_node, draw_order, view_of};
pub use game::{Composer, Game, GameOptions, Screen, draw_panel, run_game};
pub use glam::{DAffine2, DAffine3, DMat3, DQuat, DVec2, DVec3};
pub use nodes_game::{Area, AudioSource, Body, BodyKind, Timer};
pub use nodes2d::{
    Align, AnimatedSprite, Animation, Camera2D, Label, Node2D, Particles, Sheet, Sprite, TileMap,
    single_frame,
};
pub use nodes3d::{
    AmbientLight, Billboard, Camera3D, DirectionalLight, Environment, MeshInstance, Node3D,
    PointLight, SpotLight, current_camera, scene_of, view_camera,
};
pub use sched::{Due, Scheduler, SignalId, TaskId, TimerId, Wait};
pub use signal::Signal;
pub use space::{NodeHit, Space};
pub use speakers::Speakers;
pub use stage::{Behavior, Callback, Connection, Coroutine, Stage, Step, Test};
pub use te_input::Input;
pub use te_physics::{CharacterConfig, MoveResult, Shape, Tile};
pub use te_term::Control;
pub use te_term::Event;
pub use tree::{
    Emitted, NodeId, NodeKind, Place, Plain, StepContext, Transform2, Transform3, Tree, TreeError,
    TreeEvent,
};
