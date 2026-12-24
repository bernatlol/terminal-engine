//! What the 2D nodes put on the screen: order, camera, tiles and labels.

use std::time::Instant;

use te_gfx::encode::Mode;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{
    Camera2D, Control, DVec2, Game, GameOptions, Input, Label, Node2D, Screen, Sprite, Stage,
    TileMap, run_game, single_frame,
};
use te_term::HeadlessBackend;

const RED: Rgba = Rgba::rgb(255, 0, 0);
const GREEN: Rgba = Rgba::rgb(0, 255, 0);
const BLUE: Rgba = Rgba::rgb(0, 0, 255);

/// Draws a stage once and keeps a copy of the pixels.
struct Shot {
    stage: Stage,
    picture: Framebuffer,
}

impl Game for Shot {
    fn update(&mut self, _: &Input, _: f32) -> Control {
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, input: &Input) {
        screen.set_mode(Mode::Half);
        self.stage.step(input, 1.0 / 60.0);
        self.stage.draw(screen);
        self.picture = screen.canvas.clone();
    }
}

fn shoot(stage: Stage) -> (Framebuffer, String) {
    let mut shot = Shot {
        stage,
        picture: Framebuffer::new(0, 0),
    };
    let mut backend = HeadlessBackend::new(40, 12);
    let options = GameOptions {
        fps: 0,
        max_frames: Some(1),
        ..GameOptions::default()
    };
    run_game(&mut backend, &mut shot, options).expect("a headless run");
    let text = te_gfx::raster::to_text(backend.screen());
    (shot.picture, text)
}

fn square(color: Rgba) -> Sprite {
    let image = Framebuffer::filled(4, 4, color);
    Sprite::new(single_frame(image).expect("it has a size"))
}

fn put(stage: &mut Stage, node: te_scene::NodeId, x: f64, y: f64, z: f64) {
    let t = stage.tree.transform2_mut(node).expect("a 2D node");
    (t.position, t.z) = (DVec2::new(x, y), z);
}

#[test]
fn sprites_are_drawn_by_z_then_tree_order_and_hidden_ones_are_not() {
    let mut stage = Stage::default();
    let red = stage.add_root("red", square(RED));
    put(&mut stage, red, 10.0, 10.0, 1.0);
    let green = stage.add_root("green", square(GREEN));
    put(&mut stage, green, 10.0, 10.0, 0.0);
    let blue = stage.add_root("blue", square(BLUE));
    put(&mut stage, blue, 20.0, 10.0, 0.0);
    let child = stage.add(blue, "child", square(GREEN));
    put(&mut stage, child, 0.0, 0.0, 0.0);
    let hidden = stage.add_root("hidden", square(RED));
    put(&mut stage, hidden, 30.0, 10.0, 0.0);
    stage.tree.set_visible(hidden, false);
    let (picture, _) = shoot(stage);
    assert_eq!(picture.get(10, 10), Some(RED));
    assert_eq!(picture.get(20, 10), Some(GREEN));
    assert_eq!(picture.get(30, 10), Some(Rgba::BLACK));
    // Centered: from 8 to 11.
    assert_eq!(picture.get(8, 8), Some(RED));
    assert_eq!(picture.get(12, 8), Some(Rgba::BLACK));
}

#[test]
fn the_camera_centers_and_zooms_and_tiles_leave_no_gaps() {
    let mut stage = Stage::default();
    let mut camera = Camera2D::default();
    camera.zoom = 1.5;
    let camera = stage.add_root("camera", camera);
    put(&mut stage, camera, 1000.0, 500.0, 0.0);
    let mut map = TileMap::new(single_frame(Framebuffer::filled(8, 8, BLUE)).unwrap());
    for cx in 100..160 {
        for cy in 55..80 {
            map.set(cx, cy, Some(0));
        }
    }
    // A frame the sheet does not have draws nothing.
    map.set(123, 61, Some(9));
    stage.add_root("map", map);
    let dot = stage.add_root("dot", square(RED));
    put(&mut stage, dot, 1000.0, 500.0, 2.0);
    let (picture, _) = shoot(stage);
    // The screen is 40 × 24 pixels: what the camera looks at is in the middle.
    assert_eq!(picture.get(20, 12), Some(RED));
    assert_eq!(picture.get(23, 12), Some(BLUE));
    assert_eq!(picture.get(16, 12), Some(BLUE));
    // Below the camera everything is tiles, with no seam.
    for x in 0..40 {
        for y in 16..24 {
            assert_eq!(picture.get(x, y), Some(BLUE), "{x} {y}");
        }
    }
    assert_eq!(picture.get(2, 2), Some(Rgba::BLACK));
    assert_eq!(picture.get(38, 2), Some(BLUE));
}

#[test]
fn labels_write_in_cells_where_the_node_is() {
    let mut stage = Stage::default();
    let label = stage.add_root("label", Label::new("hello\nworld"));
    put(&mut stage, label, 5.0, 6.0, 0.0);
    let cut = stage.add_root("cut", Label::new("abcdef"));
    put(&mut stage, cut, -3.0, 0.0, 0.0);
    let gone = stage.add_root("gone", Label::new("never"));
    put(&mut stage, gone, 5.0, 1.0e9, 0.0);
    let (_, text) = shoot(stage);
    let rows: Vec<&str> = text.lines().collect();
    assert!(
        rows[3].starts_with("▀▀▀▀▀hello") || rows[3][..].contains("hello"),
        "{text}"
    );
    assert!(rows[4].contains("world"), "{text}");
    assert!(rows[0].starts_with("def"), "{text}");
    assert!(!text.contains("never"), "{text}");
}

#[test]
fn a_very_deep_branch_is_built_and_drawn_without_walking_up_for_every_node() {
    let start = Instant::now();
    let mut stage = Stage::default();
    let mut last = stage.tree.root();
    for _ in 0..30_000 {
        last = stage.add(last, "link", Node2D);
    }
    let dot = stage.add(last, "dot", square(RED));
    put(&mut stage, last, 10.0, 8.0, 0.0);
    put(&mut stage, dot, 10.0, 2.0, 0.0);
    let (picture, _) = shoot(stage);
    assert_eq!(picture.get(20, 10), Some(RED));
    // Walking up from every node takes minutes here; carrying things down, well under a second.
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

#[test]
fn a_label_rounds_its_place_as_a_sprite_does() {
    let mut stage = Stage::default();
    let label = stage.add_root("label", Label::new("here"));
    put(&mut stage, label, 3.999, 5.99, 0.0);
    let (_, text) = shoot(stage);
    let row = text.lines().position(|line| line.contains("here"));
    assert_eq!(row, Some(3), "{text}");
    let line = text.lines().nth(3).unwrap();
    assert_eq!(line.chars().position(|c| c == 'h'), Some(4), "{text}");
}
