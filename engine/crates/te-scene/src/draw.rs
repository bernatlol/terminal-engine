//! Drawing the 2D nodes, through the camera, in the order of their `z`.

use glam::{DAffine2, DVec2};
use te_gfx::{Rgba, blit::BlitOptions, resample::Filter};

use crate::game::Screen;
use crate::nodes2d::Camera2D;
use crate::tree::{NodeId, Tree};

/// Sharp when enlarged, as pixel art wants, and averaged when shrunk.
pub(crate) fn filter(source: te_gfx::Rect, width: u32, height: u32) -> Filter {
    if width < source.w || height < source.h {
        Filter::Smooth
    } else {
        Filter::Nearest
    }
}

/// What a node draws with.
pub struct Painter<'a> {
    /// The picture and its text.
    pub screen: &'a mut Screen,
    /// The tree being drawn.
    pub tree: &'a Tree,
    /// From world coordinates to pixels of the screen.
    pub view: DAffine2,
    /// From coordinates of the node to pixels of the screen.
    pub transform: DAffine2,
}

/// A size in whole pixels, at least zero and not absurd.
fn pixels(v: f64) -> u32 {
    v.round().clamp(0.0, 4096.0) as u32
}

impl Painter<'_> {
    /// Draws a part of a picture: `size` pixels of the node's world, around `center` of the node,
    /// turned and scaled as the node is.
    pub fn picture(
        &mut self,
        image: &te_gfx::Framebuffer,
        source: te_gfx::Rect,
        center: DVec2,
        flip: (bool, bool),
        alpha: f32,
    ) {
        let x = self.transform.matrix2.x_axis;
        let y = self.transform.matrix2.y_axis;
        let size = DVec2::new(
            f64::from(source.w) * x.length(),
            f64::from(source.h) * y.length(),
        );
        let middle = self.transform.transform_point2(center);
        let corner = middle - size * 0.5;
        if !corner.is_finite() || !size.is_finite() {
            return;
        }
        let options = BlitOptions {
            size: Some((pixels(size.x), pixels(size.y))),
            filter: filter(source, pixels(size.x), pixels(size.y)),
            rot: libm::atan2(x.y, x.x) as f32,
            flip_x: flip.0,
            // A mirrored node, from a negative scale.
            flip_y: flip.1 != (self.transform.matrix2.determinant() < 0.0),
            alpha,
            src: Some(source),
            ..BlitOptions::default()
        };
        self.screen.canvas.image(
            image,
            corner.x.round() as i32,
            corner.y.round() as i32,
            &options,
        );
    }

    /// Fills a square of `side` pixels centered on a point of the world.
    pub fn dot(&mut self, point: DVec2, side: u32, color: Rgba) {
        let at = self.view.transform_point2(point) - DVec2::splat(f64::from(side) * 0.5);
        if at.is_finite() {
            let (x, y) = (at.x.round() as i32, at.y.round() as i32);
            self.screen.canvas.rectfill(x, y, side, side, color);
        }
    }
}

/// From the 2D world to the pixels of a `width` × `height` screen, as seen by the first camera of
/// the running tree. Without a camera they are the same.
pub fn view_of(tree: &Tree, width: u32, height: u32) -> DAffine2 {
    let camera = tree
        .subtree(tree.root())
        .into_iter()
        .find_map(|id| tree.get::<Camera2D>(id).map(|camera| (id, camera)));
    let Some((id, camera)) = camera else {
        return DAffine2::IDENTITY;
    };
    let middle = DVec2::new(f64::from(width), f64::from(height)) * 0.5;
    let zoom = if camera.zoom > 0.0 { camera.zoom } else { 1.0 };
    let eye = tree.global_position2(id) + camera.offset();
    // Whole pixels of the screen, so that still things do not shimmer while the camera moves.
    let shift = (middle - eye * zoom).round();
    DAffine2::from_translation(shift) * DAffine2::from_scale(DVec2::splat(zoom))
}

/// One node in the order it is drawn in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawItem {
    /// The node.
    pub node: NodeId,
    /// Its `z`, added up along the branch.
    pub z: f64,
    /// From coordinates of the node to those of the 2D world.
    pub global: DAffine2,
}

/// The visible nodes of the running tree in drawing order: by `z` (added up along the branch), and
/// then in tree order. For a caller that draws more than the nodes' own pictures and wants each
/// thing at its node's place in the order; [`draw_2d`] is the whole job for one that does not.
pub fn draw_order(tree: &Tree) -> Vec<DrawItem> {
    // The `z` and the transform of each node are carried down: asking the tree for them node by
    // node would walk up to the root every time.
    let mut order: Vec<DrawItem> = Vec::new();
    let mut pending = vec![(tree.root(), 0.0, DAffine2::IDENTITY)];
    while let Some((id, mut z, mut global)) = pending.pop() {
        if !tree.visible(id) {
            continue;
        }
        if let Some(t) = tree.transform2(id) {
            z += t.z;
            global *= t.affine();
        }
        order.push(DrawItem {
            node: id,
            z,
            global,
        });
        pending.extend(tree.children(id).iter().rev().map(|&c| (c, z, global)));
    }
    order.sort_by(|a, b| a.z.total_cmp(&b.z));
    order
}

/// Draws one node of a [`draw_order`] through the camera's `view` (see [`view_of`]).
pub fn draw_node(tree: &Tree, screen: &mut Screen, view: DAffine2, item: &DrawItem) {
    let Some(kind) = tree.kind(item.node) else {
        return;
    };
    kind.draw(&mut Painter {
        screen,
        tree,
        view,
        transform: view * item.global,
    });
}

/// Draws every visible node of the running tree, in the order of [`draw_order`].
pub fn draw_2d(tree: &Tree, screen: &mut Screen) {
    let view = view_of(tree, screen.width(), screen.height());
    for item in draw_order(tree) {
        draw_node(tree, screen, view, &item);
    }
}
