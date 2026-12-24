//! Drawing the 3D world of the running tree into the canvas, before the 2D layer.

use te_scene::{draw_2d, scene_of};

use crate::engine::{Setup, Shared};

/// The renderer of a run.
pub(crate) struct State {
    renderer: te_3d::Renderer,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {
            renderer: te_3d::Renderer::new(),
        }
    }
}

/// Draws the 3D world if there is a current camera. Without one, a tree with nodes starts each frame
/// black; with no nodes (immediate mode) the canvas is kept.
pub(crate) fn draw(shared: &Shared) {
    shared.with(|e| {
        let tree = &e.node.tree;
        let apps = tree.children(tree.root());
        let has_nodes = apps.iter().any(|&app| !tree.children(app).is_empty());
        if !has_nodes {
            return;
        }
        let screen = &mut e.screen.screen;
        match scene_of(tree) {
            Some(scene) => {
                let aspect = screen.pixel_aspect();
                e.render3d
                    .renderer
                    .render(&scene, &mut screen.canvas, aspect);
            }
            None => screen.canvas.clear(te_gfx::Rgba::BLACK),
        }
        // The 2D nodes that draw themselves.
        draw_2d(&e.node.tree, screen);
        screen.canvas.set_clip(None);
    });
}
