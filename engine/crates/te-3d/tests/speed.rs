//! Speed targets of the 3D renderer, from `docs/DESIGN.md` section 6: a scene of 20,000 textured triangles at
//! 240 x 136 pixels (`half` mode) and the raycaster at 320 x 180 pixels (`sextant` and `octant`
//! modes), both at 60 frames per second or better.
//!
//! A frame here is everything the engine does between the scene and the bytes for the terminal:
//! draw it, turn the pixels into characters and work out what changed since the last frame. Only
//! meaningful in release, so the tests are ignored by default: run them with `scripts\bench.ps1`.

mod common;

use std::sync::Arc;
use std::time::Instant;

use te_3d::{
    Camera3D, Fog, GridMap, Light, Material, Mesh, MeshInstance, Raycaster, Renderer, Scene,
    Shading, Texture, TextureFilter, Vec3,
};
use te_core::cell::CellGrid;
use te_gfx::encode::{EncodeOptions, Encoder, Mode};
use te_gfx::{Framebuffer, Rgba};
use te_term::diff;

/// Frames to measure, after a few to warm up.
const FRAMES: usize = 120;
/// One frame at 60 frames per second, in milliseconds.
const BUDGET: f64 = 1000.0 / 60.0;

/// Median milliseconds of each stage over the frames, and of the whole frame.
struct Times {
    draw: f64,
    encode: f64,
    diff: f64,
    frame: f64,
    bytes: usize,
    threads: usize,
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// Runs the whole pipeline for `FRAMES` frames. `draw(frame, picture)` draws frame number `frame`.
fn measure(
    mode: Mode,
    (width, height): (u32, u32),
    mut draw: impl FnMut(usize, &mut Framebuffer),
) -> Times {
    let (pw, ph) = mode.cell_pixels();
    let (cols, rows) = ((width / pw) as u16, (height / ph) as u16);
    let mut picture = Framebuffer::filled(width, height, Rgba::BLACK);
    let (mut shown, mut next) = (CellGrid::new(cols, rows), CellGrid::new(cols, rows));
    let mut encoder = Encoder::new();
    let options = EncodeOptions::default();
    let mut out = Vec::new();
    let (mut draws, mut encodes, mut diffs, mut frames) = (vec![], vec![], vec![], vec![]);
    let mut bytes = Vec::new();
    for frame in 0..FRAMES + 8 {
        let start = Instant::now();
        draw(frame, &mut picture);
        let drawn = Instant::now();
        encoder.encode(&picture, mode, &options, &mut next);
        let encoded = Instant::now();
        out.clear();
        let stats = diff::encode(Some(&shown), &next, &mut out);
        let done = Instant::now();
        std::mem::swap(&mut shown, &mut next);
        if frame >= 8 {
            let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1000.0;
            draws.push(ms(start, drawn));
            encodes.push(ms(drawn, encoded));
            diffs.push(ms(encoded, done));
            frames.push(ms(start, done));
            bytes.push(stats.bytes);
        }
    }
    bytes.sort_unstable();
    Times {
        draw: median(draws),
        encode: median(encodes),
        diff: median(diffs),
        frame: median(frames),
        bytes: bytes[bytes.len() / 2],
        threads: rayon::current_num_threads(),
    }
}

fn show(name: &str, t: &Times) {
    println!(
        "{name:<34} draw {:6.2}  encode {:6.2}  diff {:6.2}  frame {:6.2} ms  ({:5.0} fps, {} KB per frame, {} threads)",
        t.draw,
        t.encode,
        t.diff,
        t.frame,
        1000.0 / t.frame,
        t.bytes / 1000,
        t.threads
    );
}

/// About 20,000 triangles of textured, lit balls over a floor, all in view.
fn crowded(shading: Shading) -> (Scene, usize) {
    let mut scene = Scene::new(Camera3D::new(Vec3::ZERO));
    scene.environment.ambient = Rgba::rgb(50, 50, 60);
    scene.environment.fog = Some(Fog::linear(Rgba::rgb(20, 20, 40), 8.0, 40.0));
    scene.lights.push(Light::Directional {
        direction: Vec3::new(-0.4, -1.0, -0.5),
        color: Rgba::WHITE,
        energy: 0.8,
    });
    scene.lights.push(Light::Point {
        position: Vec3::new(0.0, 4.0, -6.0),
        color: Rgba::rgb(255, 180, 120),
        energy: 1.2,
        range: 20.0,
    });
    let texture = Arc::new(
        Texture::checker(128, 16, Rgba::rgb(230, 190, 90), Rgba::rgb(90, 60, 40))
            .filtered(TextureFilter::Bilinear)
            .mipmapped(),
    );
    let ball = Arc::new(Mesh::sphere(0.9, 32));
    let material = Material::textured(texture).with_shading(shading);
    // Seven across and three deep: 21 balls of 960 triangles.
    for row in 0..3 {
        for column in 0..7 {
            scene.meshes.push(
                MeshInstance::new(ball.clone(), material.clone()).at(Vec3::new(
                    (column as f32 - 3.0) * 2.0,
                    0.0,
                    -6.0 - row as f32 * 3.0,
                )),
            );
        }
    }
    let floor = Mesh::plane(60.0);
    scene.meshes.push(
        MeshInstance::new(
            Arc::new(floor),
            Material::textured(Arc::new(
                Texture::checker(64, 8, Rgba::rgb(160, 160, 160), Rgba::rgb(70, 70, 80))
                    .mipmapped(),
            )),
        )
        .at(Vec3::new(0.0, -1.0, -10.0)),
    );
    let triangles = scene.meshes.iter().map(|m| m.mesh.triangles()).sum();
    (scene, triangles)
}

fn orbit(scene: &mut Scene, frame: usize) {
    let angle = frame as f32 * 0.02;
    scene.camera.position = Vec3::new(angle.sin() * 2.0, 1.5, 3.0 + angle.cos());
    scene.camera.look_at(Vec3::new(0.0, 0.0, -9.0));
}

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn twenty_thousand_textured_triangles_at_240_by_136_run_at_60_fps() {
    let mut worst = 0.0f64;
    for (name, shading) in [
        ("20,000 triangles, Gouraud", Shading::Gouraud),
        ("20,000 triangles, Phong", Shading::Phong),
        ("20,000 triangles, unlit", Shading::Unlit),
    ] {
        let (mut scene, triangles) = crowded(shading);
        assert!(triangles >= 20_000, "{triangles} triangles");
        let mut renderer = Renderer::new();
        let mut last = Default::default();
        let times = measure(Mode::Half, (240, 136), |frame, picture| {
            orbit(&mut scene, frame);
            last = renderer.render(&scene, picture, Mode::Half.pixel_aspect());
        });
        show(name, &times);
        println!(
            "    {} instances, {} triangles, {} drawn",
            last.meshes, last.triangles, last.drawn
        );
        assert!(last.triangles >= 20_000, "{last:?}: part of it was culled");
        if shading == Shading::Gouraud {
            worst = times.frame;
        }
    }
    assert!(
        worst <= BUDGET,
        "a frame took {worst:.2} ms; 60 fps needs {BUDGET:.2} ms"
    );

    // For information: how it goes on a slower processor, with fewer threads. Not a target.
    for threads in [4, 1] {
        let (mut scene, _) = crowded(Shading::Gouraud);
        let times = common::on_threads(threads, || {
            let mut renderer = Renderer::new();
            measure(Mode::Half, (240, 136), |frame, picture| {
                orbit(&mut scene, frame);
                renderer.render(&scene, picture, Mode::Half.pixel_aspect());
            })
        });
        show(&format!("20,000 triangles on {threads} thread(s)"), &times);
    }
}

/// The maze of the tests, with textured walls, a lamp, fog and two figures.
fn corridors() -> (GridMap, Raycaster, Scene) {
    let (_, raycaster, mut scene) = common::maze();
    let map = GridMap::from_rows(&common::MAZE, |c| match c {
        '#' => 1,
        '%' => 2,
        _ => 0,
    });
    scene.camera = Camera3D::new(Vec3::new(1.5, 0.5, 7.5));
    (map, raycaster, scene)
}

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn the_raycaster_at_320_by_180_runs_at_60_fps() {
    let mut worst = 0.0f64;
    for mode in [Mode::Sextant, Mode::Octant] {
        let (map, mut raycaster, mut scene) = corridors();
        let times = measure(mode, (320, 180), |frame, picture| {
            scene.camera.rotation.y = frame as f32 * 0.03;
            raycaster.render(&map, &scene, picture, mode.pixel_aspect());
        });
        show(&format!("raycaster, {}", mode.name()), &times);
        worst = worst.max(times.frame);
    }
    assert!(
        worst <= BUDGET,
        "a frame took {worst:.2} ms; 60 fps needs {BUDGET:.2} ms"
    );

    // For information: the same on one thread. Not a target.
    let (map, mut raycaster, mut scene) = corridors();
    let times = common::on_threads(1, || {
        measure(Mode::Octant, (320, 180), |frame, picture| {
            scene.camera.rotation.y = frame as f32 * 0.03;
            raycaster.render(&map, &scene, picture, Mode::Octant.pixel_aspect());
        })
    });
    show("raycaster, octant, 1 thread", &times);
}
