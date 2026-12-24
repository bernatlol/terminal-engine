//! Every name of `docs/API.md`, by area. A binding can check that it registered all the names of a
//! group, and the lists can seed type stubs.
//!
//! Each area module owns its own list; a new name is added there.

/// The part of the API a name belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Applications, the screen, drawing, text, input, time, math, the node tree, 3D, audio, files and
    /// debugging.
    Base,
    /// 2D nodes, game nodes, shapes and physics.
    Scene2d,
    /// `te.ui`.
    Ui,
    /// Networking, the web and video, which come after those.
    Later,
}

/// A name, as `te.screen.width` or `Node.add`, with its group.
pub type Name = (&'static str, Group);

/// Networking, web and multimedia (`docs/API.md` §11).
pub const LATER: &[Name] = &[
    ("te.net.get", Group::Later),
    ("te.net.post", Group::Later),
    ("te.net.websocket", Group::Later),
    ("te.net.Server", Group::Later),
    ("te.net.Client", Group::Later),
    ("te.web.open", Group::Later),
    ("te.media.Video", Group::Later),
];

/// All the lists.
const LISTS: [&[Name]; 17] = [
    crate::app::NAMES,
    crate::screen::NAMES,
    crate::draw::NAMES,
    crate::image::NAMES,
    crate::text::NAMES,
    crate::input::NAMES,
    crate::time::NAMES,
    crate::math::NAMES,
    crate::node::NAMES,
    crate::node2d::NAMES,
    crate::node3d::NAMES,
    crate::mesh::NAMES,
    crate::audio::NAMES,
    crate::fs::NAMES,
    crate::debug::NAMES,
    crate::physics::NAMES,
    crate::ui::NAMES,
];

/// Every name.
pub fn all() -> impl Iterator<Item = Name> {
    LISTS.into_iter().chain([LATER]).flatten().copied()
}
