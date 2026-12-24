//! Drawing the 3D world of the running tree into the canvas, before the 2D layer.
//!
//! With a camera the canvas starts black (or with the sky of the `Environment`) each frame. A camera
//! whose `renderer` is `"raycaster"` draws the `GridMap` of the tree, with the billboards, the lights
//! and the fog; it does not draw meshes or debug lines.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use te_3d::{
    Billboard, Fog, Light, Line3D, MeshInstance, Paint, Raycaster, Renderer, Scene, Sky, Texture,
};
use te_gfx::{Framebuffer, Rgba};
use te_scene::{
    AmbientLight, DirectionalLight, NodeId, PointLight, SpotLight, Tree, current_camera, draw_2d,
    view_camera,
};

use crate::engine::{Engine, Setup, Shared};
use crate::image::Image;
use crate::mesh::{GridNode, Surface};
use crate::node3d::{self, BillboardNode, EnvironmentNode, MeshNode, RendererKind, SkyValue};

/// Most debug lines kept for one frame.
const MOST_LINES: usize = 20_000;

/// The textures made of images, while something in the world shows them.
#[derive(Default)]
struct Textures {
    /// By image: its version, the texture, and the last frame that used it.
    made: HashMap<u64, (u64, Arc<Texture>, u64)>,
    frame: u64,
}

impl Textures {
    fn of(&mut self, image: &Image) -> Arc<Texture> {
        let (id, version, frame) = (image.id(), image.version(), self.frame);
        let make = || Arc::new(Texture::new(&image.pixels()).mipmapped());
        let entry = self
            .made
            .entry(id)
            .or_insert_with(|| (version, make(), frame));
        if entry.0 != version {
            (entry.0, entry.1) = (version, make());
        }
        entry.2 = frame;
        entry.1.clone()
    }

    fn forget_unused(&mut self) {
        let frame = self.frame;
        self.made.retain(|_, entry| entry.2 == frame);
        self.frame += 1;
    }
}

/// The lines of `te.debug.draw_line3d`.
#[derive(Default)]
struct Lines {
    /// Asked for since the last frame.
    added: Vec<Line3D>,
    /// Those of the last logic step, which stay until another one runs.
    shown: Vec<Line3D>,
    /// The time of the logic when they were first shown.
    at: f64,
}

/// The renderer of a run.
pub(crate) struct State {
    renderer: Renderer,
    raycaster: Raycaster,
    textures: Textures,
    lines: Lines,
    /// The texture of a billboard that has none.
    white: Arc<Texture>,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {
            renderer: Renderer::new(),
            raycaster: Raycaster::default(),
            textures: Textures::default(),
            lines: Lines::default(),
            white: Arc::new(Texture::new(&Framebuffer::filled(1, 1, Rgba::WHITE))),
        }
    }

    pub(crate) fn add_line(&mut self, from: Vec3, to: Vec3, color: Rgba) {
        if self.lines.added.len() < MOST_LINES {
            self.lines.added.push(Line3D { from, to, color });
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
        let lines = &mut e.render3d.lines;
        if !lines.added.is_empty() {
            lines.shown = std::mem::take(&mut lines.added);
            lines.at = e.time.time;
        } else if lines.at != e.time.time {
            lines.shown.clear();
        }
        if has_nodes {
            node3d::choose_camera(e);
            world(e);
            // The 2D nodes that draw themselves.
            draw_2d(&e.node.tree, &mut e.screen.screen);
            e.screen.screen.canvas.set_clip(None);
        }
        e.render3d.textures.forget_unused();
    });
}

/// What the renderers are given.
struct World {
    scene: Scene,
    /// The `GridMap` of the tree, the last visible one.
    grid: Option<NodeId>,
}

fn world(e: &mut Engine) {
    let aspect = e.screen.screen.pixel_aspect();
    let canvas = &mut e.screen.screen.canvas;
    canvas.clear(Rgba::BLACK);
    let tree = &e.node.tree;
    let Some(camera) = current_camera(tree) else {
        return;
    };
    let Some(view) = view_camera(tree, camera) else {
        return;
    };
    // A camera under a node of size zero is nowhere.
    if !(view.position.is_finite() && view.rotation.is_finite()) {
        return;
    }
    let state = &mut e.render3d;
    let mut world = collect(tree, Scene::new(view), &mut state.textures, &state.white);
    if e.node3d.renderer(camera) == RendererKind::Raycaster {
        if let Some(grid) = world.grid.and_then(|id| tree.get::<GridNode>(id)) {
            let textures = &mut state.textures;
            let mut paint = |surface: &Surface| match surface {
                Surface::Color(color) => Paint::Color(*color),
                Surface::Image(image) => Paint::Texture(textures.of(image)),
            };
            state.raycaster.walls = grid.walls.iter().map(&mut paint).collect();
            state.raycaster.floor = paint(&grid.floor);
            state.raycaster.ceiling = grid.ceiling.as_ref().map(&mut paint);
            state
                .raycaster
                .render(&grid.map, &world.scene, canvas, aspect);
            return;
        }
        // Without a map there is the sky and what stands in it.
        world.scene.meshes.clear();
    } else {
        world.scene.lines.clone_from(&state.lines.shown);
    }
    state.renderer.render(&world.scene, canvas, aspect);
}

/// The visible nodes of the running tree as a scene.
fn collect(tree: &Tree, mut scene: Scene, textures: &mut Textures, white: &Arc<Texture>) -> World {
    let mut grid = None;
    let place = |id: NodeId| {
        let at = tree.global_position3(id).as_vec3();
        at.is_finite().then_some(at)
    };
    let mut pending = vec![tree.root()];
    while let Some(id) = pending.pop() {
        if !tree.visible(id) {
            continue;
        }
        pending.extend(tree.children(id).iter().rev());
        if let Some(node) = tree.get::<MeshNode>(id) {
            let Some(mesh) = &node.mesh else { continue };
            let global = tree.global3(id);
            let column = |v: glam::DVec3, w: f32| v.as_vec3().extend(w);
            let transform = Mat4::from_cols(
                column(global.matrix3.x_axis, 0.0),
                column(global.matrix3.y_axis, 0.0),
                column(global.matrix3.z_axis, 0.0),
                column(global.translation, 1.0),
            );
            if !transform.is_finite() {
                continue;
            }
            scene.meshes.push(MeshInstance {
                mesh: mesh.shape(),
                material: node
                    .material
                    .as_ref()
                    .map(|m| m.render(|image| textures.of(image))),
                transform,
            });
        } else if let Some(board) = tree.get::<BillboardNode>(id) {
            let Some(position) = place(id) else { continue };
            scene.billboards.push(Billboard {
                position,
                size: board.size.as_vec2(),
                texture: board
                    .texture
                    .as_ref()
                    .map_or_else(|| white.clone(), |image| textures.of(image)),
                tint: board.tint,
                upright: board.upright,
            });
        } else if let Some(light) = tree.get::<AmbientLight>(id) {
            scene.lights.push(Light::Ambient {
                color: light.color,
                energy: light.energy as f32,
            });
        } else if let Some(light) = tree.get::<DirectionalLight>(id) {
            scene.lights.push(Light::Directional {
                direction: tree.forward(id).as_vec3(),
                color: light.color,
                energy: light.energy as f32,
            });
        } else if let Some(light) = tree.get::<PointLight>(id) {
            let Some(position) = place(id) else { continue };
            scene.lights.push(Light::Point {
                position,
                color: light.color,
                energy: light.energy as f32,
                range: light.range as f32,
            });
        } else if let Some(light) = tree.get::<SpotLight>(id) {
            let Some(position) = place(id) else { continue };
            scene.lights.push(Light::Spot {
                position,
                direction: tree.forward(id).as_vec3(),
                color: light.color,
                energy: light.energy as f32,
                range: light.range as f32,
                angle: light.angle as f32,
            });
        } else if let Some(node) = tree.get::<EnvironmentNode>(id) {
            environment(&mut scene, node, textures);
        } else if tree.get::<GridNode>(id).is_some() {
            grid = Some(id);
        }
    }
    World { scene, grid }
}

fn environment(scene: &mut Scene, node: &EnvironmentNode, textures: &mut Textures) {
    let environment = &mut scene.environment;
    environment.sky = match &node.sky {
        SkyValue::None => Sky::None,
        SkyValue::Color(color) => Sky::Color(*color),
        SkyValue::Gradient {
            top,
            horizon,
            bottom,
        } => Sky::Gradient {
            top: *top,
            horizon: *horizon,
            bottom: *bottom,
        },
        SkyValue::Images(faces) => {
            Sky::Cubemap(Box::new(std::array::from_fn(|i| textures.of(&faces[i]))))
        }
    };
    environment.fog = node.fog.map(|fog| Fog {
        color: fog.color,
        start: fog.start as f32,
        end: fog.end as f32,
        density: fog.density as f32,
    });
    environment.ambient = node.ambient;
}
