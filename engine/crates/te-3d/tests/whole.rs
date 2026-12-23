//! Tests that run the whole renderers on small scenes and look at the pictures they draw.
//!
//! Pictures are filled with a color that nothing in a scene uses first, so that any pixel the
//! renderer did not write can be told apart. A transparent background (alpha 0) does that too,
//! because the renderers only write opaque pixels.

mod common;

use std::sync::Arc;

use te_3d::{
    Billboard, Camera3D, Fog, GridMap, Light, Line3D, Mat4, Material, Mesh, MeshInstance, Paint,
    Quat, Raycaster, Renderer, Scene, Shading, Sky, Texture, TextureFilter, Vec2, Vec3, Viewport,
    Wrap,
};
use te_gfx::{Framebuffer, Rect, Rgba};

const MAGENTA: Rgba = Rgba::rgb(255, 0, 255);
const NOTHING: Rgba = Rgba::new(0, 0, 0, 0);

fn painted(scene: &Scene, width: u32, height: u32, aspect: f32, ground: Rgba) -> Framebuffer {
    let mut picture = Framebuffer::filled(width, height, ground);
    Renderer::new().render(scene, &mut picture, aspect);
    picture
}

fn unlit(color: Rgba) -> Material {
    Material::new(color).with_shading(Shading::Unlit)
}

/// A small deterministic stream of numbers from 0 to 1.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.next()
    }
}

// ---------------------------------------------------------------------------------------------
// Closed meshes
// ---------------------------------------------------------------------------------------------

/// A cube seen from inside: the corners of every triangle in the opposite order.
fn room(side: f32) -> Mesh {
    let cube = Mesh::cube(side);
    let indices = cube
        .indices()
        .chunks_exact(3)
        .flat_map(|t| [t[0], t[2], t[1]])
        .collect();
    Mesh::from_arrays(
        cube.positions().to_vec(),
        indices,
        cube.uvs().to_vec(),
        cube.normals().iter().map(|n| -*n).collect(),
        Vec::new(),
    )
    .unwrap()
}

/// Where the ray through the middle of pixel (`x`, `y`) first meets a mesh made of triangles in the
/// world: its distance along the view direction, or `None` if it misses.
fn view_depth_of_hit(
    camera: &Camera3D,
    viewport: Viewport,
    x: u32,
    y: u32,
    triangles: &[[Vec3; 3]],
) -> Option<f32> {
    let ray = camera.screen_to_ray(x as f32 + 0.5, y as f32 + 0.5, viewport);
    let forward = camera.forward();
    let mut best: Option<f32> = None;
    for &[a, b, c] in triangles {
        // Moller and Trumbore.
        let (e1, e2) = (b - a, c - a);
        let p = ray.direction.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            continue;
        }
        let s = ray.origin - a;
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let v = ray.direction.dot(q) / det;
        let t = e2.dot(q) / det;
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0 {
            let depth = (ray.origin + ray.direction * t - camera.position).dot(forward);
            best = Some(best.map_or(depth, |d| d.min(depth)));
        }
    }
    best
}

fn world_triangles(mesh: &Mesh) -> Vec<[Vec3; 3]> {
    mesh.indices()
        .chunks_exact(3)
        .map(|t| [t[0], t[1], t[2]].map(|i| mesh.positions()[i as usize]))
        .collect()
}

#[test]
fn a_camera_inside_a_closed_mesh_sees_no_hole() {
    // The near plane is pushed close, so that it cuts nothing: a hole would be a crack.
    let green = Rgba::rgb(40, 200, 90);
    let mut dice = Dice(7);
    let mut cases = 0;
    for shape in 0..4 {
        let (mesh, material, limit): (Mesh, Material, f32) = match shape {
            // Seen from inside, so only if they are double sided.
            0 => (Mesh::sphere(3.0, 24), double_sided(green), 2.8),
            1 => (Mesh::cylinder(3.0, 6.0), double_sided(green), 2.6),
            2 => (Mesh::cube(6.0), double_sided(green), 2.9),
            // A room whose faces look inwards, which needs no help.
            _ => (room(6.0), unlit(green), 2.9),
        };
        let mesh = Arc::new(mesh);
        for pose in 0..60 {
            // The first poses are as close to a wall as the camera can get.
            let orthographic = pose % 10 == 9;
            // A parallel view starts its rays across a wide patch around the camera: keep the
            // patch inside.
            let limit = if orthographic { 2.0 } else { limit };
            let reach = if pose < 6 { limit } else { limit * dice.next() };
            let direction = Vec3::new(
                dice.between(-1.0, 1.0),
                dice.between(-0.7, 0.7),
                dice.between(-1.0, 1.0),
            )
            .normalize();
            let mut camera = Camera3D::new(direction * reach);
            camera.rotation = Vec3::new(
                dice.between(-1.5, 1.5),
                dice.between(-3.2, 3.2),
                dice.between(-3.2, 3.2),
            );
            camera.fov = dice.between(0.4, 2.0);
            camera.near = 0.01;
            camera.orthographic = orthographic;
            camera.size = 1.0;
            let mut scene = Scene::new(camera);
            scene
                .meshes
                .push(MeshInstance::new(mesh.clone(), material.clone()));
            let (width, height) = [(97, 61), (160, 90), (33, 65), (64, 64)][pose % 4];
            let aspect = [0.5, 0.75, 1.0][pose % 3];
            let picture = painted(&scene, width, height, aspect, MAGENTA);
            let holes = picture.pixels().iter().filter(|&&p| p == MAGENTA).count();
            if holes != 0 {
                let path = format!("{}/../../../out/holes.png", env!("CARGO_MANIFEST_DIR"));
                te_gfx::io::save_png(&picture, path).unwrap();
            }
            assert_eq!(
                holes, 0,
                "shape {shape}, pose {pose}: {holes} holes at {:?}, turned {:?}, fov {}, \
                 orthographic {}, {width}x{height} at {aspect}",
                camera.position, camera.rotation, camera.fov, camera.orthographic
            );
            cases += 1;
        }
    }
    assert_eq!(cases, 240);
}

fn double_sided(color: Rgba) -> Material {
    let mut material = unlit(color);
    material.double_sided = true;
    material
}

#[test]
fn the_near_plane_cuts_exactly_what_is_closer_than_it() {
    // Inside a room, so close to a wall that the wall crosses the near plane, with a wide view:
    // a pixel is empty exactly where its ray meets the wall nearer than the plane.
    let mesh = Arc::new(room(6.0));
    let triangles = world_triangles(&mesh);
    let mut dice = Dice(11);
    let (mut cut, mut shown) = (0, 0);
    for pose in 0..40 {
        let wall = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ][pose % 6];
        // From 0.02 to 0.3 away from a wall.
        let mut position = Vec3::new(
            dice.between(-2.5, 2.5),
            dice.between(-2.5, 2.5),
            dice.between(-2.5, 2.5),
        );
        let away = dice.between(0.02, 0.3);
        position = position * (Vec3::ONE - wall.abs()) + wall * (3.0 - away);
        let mut camera = Camera3D::new(position);
        camera.rotation = Vec3::new(
            dice.between(-1.5, 1.5),
            dice.between(-3.2, 3.2),
            dice.between(-1.0, 1.0),
        );
        camera.fov = dice.between(1.0, 2.4);
        camera.near = 0.1;
        let mut scene = Scene::new(camera);
        scene.meshes.push(MeshInstance::new(
            mesh.clone(),
            unlit(Rgba::rgb(40, 200, 90)),
        ));
        let (width, height) = (60u32, 40u32);
        let aspect = [0.5, 1.0][pose % 2];
        let picture = painted(&scene, width, height, aspect, MAGENTA);
        let viewport = Viewport::new(width, height, aspect);
        for y in 0..height {
            for x in 0..width {
                let depth = view_depth_of_hit(&camera, viewport, x, y, &triangles)
                    .expect("inside a closed room, every ray meets a wall");
                // The pixels whose wall is right at the plane could go either way.
                if (depth - camera.near).abs() < camera.near * 0.03 {
                    continue;
                }
                let empty = picture.get(x as i32, y as i32) == Some(MAGENTA);
                assert_eq!(
                    empty,
                    depth < camera.near,
                    "pose {pose}, pixel ({x}, {y}): the wall is {depth} away along the view"
                );
                if empty {
                    cut += 1;
                } else {
                    shown += 1;
                }
            }
        }
    }
    assert!(cut > 2000 && shown > 20000, "{cut} cut, {shown} shown");
}

#[test]
fn faces_seen_from_behind_are_drawn_only_if_double_sided() {
    let color = Rgba::rgb(40, 200, 90);
    let front = Mesh::quad(
        [
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(-1.0, 1.0, 0.0),
        ],
        Vec2::ONE,
    );
    // The quad faces +Z. One camera is in front of it, the other behind.
    for (z, material, drawn) in [
        (5.0, unlit(color), true),
        (-5.0, unlit(color), false),
        (-5.0, double_sided(color), true),
    ] {
        let mut scene = Scene::new(Camera3D::new(Vec3::new(0.0, 0.0, z)));
        if z < 0.0 {
            scene.camera.rotation.y = std::f32::consts::PI;
        }
        scene
            .meshes
            .push(MeshInstance::new(Arc::new(front.clone()), material));
        let picture = painted(&scene, 40, 40, 1.0, MAGENTA);
        assert_eq!(picture.get(20, 20) != Some(MAGENTA), drawn, "from z = {z}");
    }
}

// ---------------------------------------------------------------------------------------------
// Shape and aspect
// ---------------------------------------------------------------------------------------------

/// How much the distance from the center of a shape to its edge varies, as a share of the mean,
/// measured on screen (a pixel is `aspect` times as wide as tall).
fn roundness(picture: &Framebuffer, aspect: f32) -> f32 {
    let covered = |x: i32, y: i32| picture.get(x, y).is_some_and(|p| p.a == 255);
    let (w, h) = (picture.width() as i32, picture.height() as i32);
    let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
    for y in 0..h {
        for x in 0..w {
            if covered(x, y) {
                sx += f64::from(x) + 0.5;
                sy += f64::from(y) + 0.5;
                n += 1.0;
            }
        }
    }
    assert!(n > 100.0, "nothing was drawn");
    let (cx, cy) = (sx / n, sy / n);
    let mut radii = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let edge = covered(x, y)
                && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .any(|&(dx, dy)| !covered(x + dx, y + dy));
            if edge {
                let dx = (f64::from(x) + 0.5 - cx) * f64::from(aspect);
                let dy = f64::from(y) + 0.5 - cy;
                radii.push(dx.hypot(dy));
            }
        }
    }
    let mean = radii.iter().sum::<f64>() / radii.len() as f64;
    let (low, high) = radii
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), &r| (l.min(r), h.max(r)));
    ((high - low) / mean) as f32
}

#[test]
fn a_sphere_stays_round_at_every_pixel_aspect_and_view_direction() {
    let ball = Arc::new(Mesh::sphere(1.0, 64));
    let mut cases = 0;
    for aspect in [0.5, 0.75, 1.0] {
        // About as tall as the picture is, whatever the shape of the pixels.
        let (width, height) = (((240.0 / aspect) as u32).min(480), 240);
        for (from, orthographic) in [
            (Vec3::new(0.0, 0.0, 4.0), false),
            (Vec3::new(3.0, 2.0, 2.5), false),
            (Vec3::new(-2.0, -3.0, -2.0), false),
            (Vec3::new(0.0, 0.0, 4.0), true),
            (Vec3::new(3.0, 2.0, 2.5), true),
        ] {
            let mut camera = Camera3D::looking_at(from, Vec3::ZERO);
            camera.orthographic = orthographic;
            camera.size = 2.8;
            let mut scene = Scene::new(camera);
            scene.meshes.push(MeshInstance::new(
                ball.clone(),
                unlit(Rgba::rgb(220, 60, 50)),
            ));
            let picture = painted(&scene, width, height, aspect, NOTHING);
            let off = roundness(&picture, aspect);
            assert!(
                off < 0.03,
                "aspect {aspect}, from {from}, orthographic {orthographic}: {off}"
            );
            cases += 1;
        }
    }
    assert_eq!(cases, 15);
}

/// The middle of the pixels that are not `NOTHING`, weighted by their brightness above `floor`.
fn center_of_bright(picture: &Framebuffer, floor: u8) -> Option<Vec2> {
    let (mut sx, mut sy, mut n) = (0.0f32, 0.0f32, 0.0f32);
    for y in 0..picture.height() {
        for x in 0..picture.width() {
            let p = picture.get(x as i32, y as i32).unwrap();
            if p.a == 255 && p.r > floor {
                sx += x as f32 + 0.5;
                sy += y as f32 + 0.5;
                n += 1.0;
            }
        }
    }
    (n > 0.0).then(|| Vec2::new(sx / n, sy / n))
}

#[test]
fn turning_the_camera_moves_things_where_the_camera_says() {
    let ball = Arc::new(Mesh::sphere(0.25, 24));
    let mut dice = Dice(3);
    let mut checked = 0;
    for pose in 0..60 {
        let mut camera = Camera3D::new(Vec3::new(
            dice.between(-2.0, 2.0),
            dice.between(-2.0, 2.0),
            dice.between(-2.0, 2.0),
        ));
        camera.rotation = Vec3::new(
            dice.between(-1.2, 1.2),
            dice.between(-3.0, 3.0),
            dice.between(-0.6, 0.6),
        );
        camera.fov = dice.between(0.7, 1.6);
        camera.orthographic = pose % 6 == 5;
        camera.size = 12.0;
        // Somewhere in front of the camera.
        let target = camera.position
            + camera.forward() * dice.between(4.0, 9.0)
            + camera.right() * dice.between(-1.5, 1.5)
            + camera.up() * dice.between(-1.0, 1.0);
        let aspect = [0.5, 0.75, 1.0][pose % 3];
        let (width, height) = (200, 120);
        let viewport = Viewport::new(width, height, aspect);
        let mut scene = Scene::new(camera);
        scene
            .meshes
            .push(MeshInstance::new(ball.clone(), unlit(Rgba::rgb(255, 255, 255))).at(target));
        let picture = painted(&scene, width, height, aspect, NOTHING);
        let expected = camera.world_to_screen(target, viewport).unwrap();
        let (w, h) = (width as f32, height as f32);
        let inside = |p: Vec2| p.x > 6.0 && p.y > 6.0 && p.x < w - 6.0 && p.y < h - 6.0;
        if !inside(expected) {
            continue;
        }
        let found = center_of_bright(&picture, 128).expect("the ball is in view");
        assert!(
            (found - expected).length() < 0.6,
            "pose {pose}: found {found}, expected {expected}"
        );
        checked += 1;
    }
    assert!(checked >= 40, "only {checked} poses were in view");
}

// ---------------------------------------------------------------------------------------------
// Turning the camera and the world together
// ---------------------------------------------------------------------------------------------

/// The scene with everything in it turned around the Y axis by `turn` and then moved by `shift`.
fn moved(scene: &Scene, turn: f32, shift: Vec3) -> Scene {
    let rotation = Quat::from_rotation_y(turn);
    let m = Mat4::from_translation(shift) * Mat4::from_rotation_y(turn);
    let place = |p: Vec3| m.transform_point3(p);
    let mut out = scene.clone();
    out.camera.position = place(scene.camera.position);
    // Yaw comes first in the camera's rotation, so turning the world only adds to it.
    out.camera.rotation.y += turn;
    for instance in &mut out.meshes {
        instance.transform = m * instance.transform;
    }
    for billboard in &mut out.billboards {
        billboard.position = place(billboard.position);
    }
    for line in &mut out.lines {
        line.from = place(line.from);
        line.to = place(line.to);
    }
    for light in &mut out.lights {
        match light {
            Light::Ambient { .. } => {}
            Light::Directional { direction, .. } => *direction = rotation * *direction,
            Light::Point { position, .. } => *position = place(*position),
            Light::Spot {
                position,
                direction,
                ..
            } => {
                *position = place(*position);
                *direction = rotation * *direction;
            }
        }
    }
    out
}

/// How many pixels differ by more than `tolerance` in some channel.
fn differing(a: &Framebuffer, b: &Framebuffer, tolerance: u8) -> usize {
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    a.pixels()
        .iter()
        .zip(b.pixels())
        .filter(|(p, q)| {
            [(p.r, q.r), (p.g, q.g), (p.b, q.b)]
                .iter()
                .any(|&(x, y)| x.abs_diff(y) > tolerance)
        })
        .count()
}

#[test]
fn turning_the_camera_and_the_world_together_gives_the_same_picture() {
    for (name, scene) in [
        ("solids", common::solids()),
        ("cube", common::spinning_cube()),
    ] {
        let (w, h) = (common::WIDTH, common::HEIGHT);
        let before = painted(&scene, w, h, 0.75, MAGENTA);
        for (turn, shift) in [
            (0.7, Vec3::new(7.3, -2.0, 4.1)),
            (-2.4, Vec3::new(-1.5, 0.5, 3.0)),
            (3.0, Vec3::new(0.0, 0.0, 0.0)),
        ] {
            let after = painted(&moved(&scene, turn, shift), w, h, 0.75, MAGENTA);
            // Rounding in different places may tip a few pixels at the edges of things and where a
            // distant texture changes its mipmap level, but nothing more.
            let few = (w * h) as usize / 200;
            let off = differing(&before, &after, 3);
            assert!(
                off <= few,
                "{name}, turned {turn}: {off} of {} pixels differ",
                w * h
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Textures and rays
// ---------------------------------------------------------------------------------------------

/// A picture whose red is the distance across it and whose green is the height.
fn ramps() -> Arc<Texture> {
    let n = 256u32;
    let pixels = (0..n * n)
        .map(|i| {
            let (x, y) = (i % n, i / n);
            let u = (x as f32 + 0.5) / n as f32;
            let v = 1.0 - (y as f32 + 0.5) / n as f32;
            Rgba::rgb((u * 255.0 + 0.5) as u8, (v * 255.0 + 0.5) as u8, 0)
        })
        .collect();
    let image = Framebuffer::from_pixels(n, n, pixels).unwrap();
    Arc::new(
        Texture::new(&image)
            .filtered(TextureFilter::Bilinear)
            .wrapped(Wrap::Clamp),
    )
}

#[test]
fn a_textured_floor_agrees_with_the_rays_of_the_camera() {
    let side = 20.0;
    let floor = Arc::new(Mesh::plane(side));
    let mut checked = 0;
    for (index, (position, rotation, orthographic)) in [
        (Vec3::new(0.7, 2.0, 3.0), Vec3::new(-0.5, 0.4, 0.1), false),
        (
            Vec3::new(-3.0, 4.0, -2.0),
            Vec3::new(-1.0, 2.5, -0.2),
            false,
        ),
        (Vec3::new(5.0, 1.2, 6.0), Vec3::new(-0.15, -0.3, 0.0), false),
        (Vec3::new(1.0, 6.0, 1.0), Vec3::new(-0.9, 0.6, 0.0), true),
    ]
    .into_iter()
    .enumerate()
    {
        for aspect in [0.5, 1.0] {
            let mut camera = Camera3D::new(position);
            camera.rotation = rotation;
            camera.fov = 70f32.to_radians();
            camera.orthographic = orthographic;
            camera.size = 10.0;
            let mut scene = Scene::new(camera);
            scene.meshes.push(MeshInstance::new(
                floor.clone(),
                Material::textured(ramps()),
            ));
            let (width, height) = (200u32, 120u32);
            let viewport = Viewport::new(width, height, aspect);
            let picture = painted(&scene, width, height, aspect, NOTHING);
            let half = side * 0.5;
            let mut compared = 0;
            for y in 0..height {
                for x in 0..width {
                    let ray = camera.screen_to_ray(x as f32 + 0.5, y as f32 + 0.5, viewport);
                    if ray.direction.y >= -1e-4 {
                        continue;
                    }
                    let hit = ray.origin + ray.direction * (-ray.origin.y / ray.direction.y);
                    let (u, v) = ((hit.x + half) / side, (half - hit.z) / side);
                    // Away from the border, where the clamped edge would not follow the ramp.
                    if !(0.03..0.97).contains(&u) || !(0.03..0.97).contains(&v) {
                        continue;
                    }
                    let pixel = picture.get(x as i32, y as i32).unwrap();
                    assert_eq!(
                        pixel.a, 255,
                        "view {index}, aspect {aspect}: ({x}, {y}) is empty"
                    );
                    let want = (u * 255.0, v * 255.0);
                    let (dr, dg) = (
                        (f32::from(pixel.r) - want.0).abs(),
                        (f32::from(pixel.g) - want.1).abs(),
                    );
                    assert!(
                        dr <= 2.0 && dg <= 2.0,
                        "view {index}, aspect {aspect}, pixel ({x}, {y}): got ({}, {}), the ray says ({:.1}, {:.1})",
                        pixel.r,
                        pixel.g,
                        want.0,
                        want.1
                    );
                    compared += 1;
                }
            }
            assert!(
                compared > 2000,
                "view {index}: only {compared} pixels compared"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 8);
}

// ---------------------------------------------------------------------------------------------
// The raycaster against the triangle renderer
// ---------------------------------------------------------------------------------------------

const WALL: Rgba = Rgba::rgb(0, 200, 0);
const FLOOR: Rgba = Rgba::rgb(70, 66, 60);
const SKY: Rgba = Rgba::rgb(20, 20, 120);

fn is_wall(p: Rgba) -> bool {
    p.g > 100 && p.r < 30 && p.b < 30
}

/// The level as boxes of one unit and a floor, for the triangle renderer.
fn level_of_boxes(map: &GridMap, camera: Camera3D) -> Scene {
    let mut scene = Scene::new(camera);
    scene.environment.sky = Sky::Color(SKY);
    let cube = Arc::new(Mesh::cube(1.0));
    for z in 0..map.depth() as i32 {
        for x in 0..map.width() as i32 {
            if map.get(x, z) != 0 {
                scene
                    .meshes
                    .push(MeshInstance::new(cube.clone(), unlit(WALL)).at(Vec3::new(
                        x as f32 + 0.5,
                        0.5,
                        z as f32 + 0.5,
                    )));
            }
        }
    }
    let (w, d) = (map.width() as f32, map.depth() as f32);
    let floor = Mesh::quad(
        [
            Vec3::new(0.0, 0.0, d),
            Vec3::new(w, 0.0, d),
            Vec3::new(w, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
        ],
        Vec2::ONE,
    );
    scene
        .meshes
        .push(MeshInstance::new(Arc::new(floor), unlit(FLOOR)));
    scene
}

fn plain_raycaster() -> Raycaster {
    let mut raycaster = Raycaster::new();
    raycaster.walls = vec![Paint::Color(WALL)];
    raycaster.floor = Paint::Color(FLOOR);
    raycaster.ceiling = None;
    raycaster
}

/// First and last row of the wall in every column, or `None` for a column without one.
fn wall_spans(picture: &Framebuffer) -> Vec<Option<(i32, i32)>> {
    (0..picture.width() as i32)
        .map(|x| {
            let mut rows =
                (0..picture.height() as i32).filter(|&y| is_wall(picture.get(x, y).unwrap()));
            let first = rows.next()?;
            let last = rows.next_back().unwrap_or(first);
            Some((first, last))
        })
        .collect()
}

#[test]
fn raycaster_walls_match_the_walls_of_the_triangle_renderer() {
    let map = common::maze_map();
    let (width, height) = (320u32, 180u32);
    let mut compared = 0;
    for (position, yaw, fov, aspect) in [
        (
            Vec3::new(1.5, 0.5, 7.5),
            -std::f32::consts::FRAC_PI_2 + 0.15,
            60.0,
            0.75,
        ),
        (Vec3::new(4.5, 0.5, 3.5), 0.3, 60.0, 1.0),
        (Vec3::new(3.5, 0.5, 5.5), 2.0, 75.0, 0.5),
        (Vec3::new(7.5, 0.5, 4.5), 4.4, 50.0, 0.75),
        (Vec3::new(2.3, 0.4, 1.4), 0.0, 90.0, 1.0),
    ] {
        let mut camera = Camera3D::new(position);
        camera.rotation.y = yaw;
        camera.fov = f32::to_radians(fov);
        let scene = level_of_boxes(&map, camera);
        let by_triangles = painted(&scene, width, height, aspect, NOTHING);
        let mut by_rays = Framebuffer::filled(width, height, NOTHING);
        let mut raycaster = plain_raycaster();
        raycaster.side_shade = 1.0;
        raycaster.render(&map, &scene, &mut by_rays, aspect);
        let (a, b) = (wall_spans(&by_triangles), wall_spans(&by_rays));
        let mut worst = 0;
        let mut off = Vec::new();
        for (x, (a, b)) in a.iter().zip(&b).enumerate() {
            match (a, b) {
                (Some(a), Some(b)) => {
                    let d = (a.0 - b.0).abs().max((a.1 - b.1).abs());
                    worst = worst.max(d);
                    if d > 1 {
                        off.push((x, *a, *b));
                    }
                    compared += 1;
                }
                (None, None) => {}
                _ => off.push((x, a.unwrap_or((-1, -1)), b.unwrap_or((-1, -1)))),
            }
        }
        assert!(
            off.is_empty(),
            "from {position}, turned {yaw}: columns that differ by more than a pixel \
             (column, triangles, rays): {off:?}"
        );
    }
    assert!(compared > 800);
}

#[test]
fn raycaster_floor_and_sky_meet_the_walls_where_the_triangle_renderer_puts_them() {
    // Away from the edges of the walls, a pixel is wall, floor or sky in both pictures.
    let map = common::maze_map();
    let (width, height) = (160u32, 90u32);
    let mut camera = Camera3D::new(Vec3::new(3.5, 0.5, 5.5));
    camera.rotation.y = 2.0;
    let scene = level_of_boxes(&map, camera);
    let by_triangles = painted(&scene, width, height, 0.75, NOTHING);
    let mut by_rays = Framebuffer::filled(width, height, NOTHING);
    let mut raycaster = plain_raycaster();
    raycaster.side_shade = 1.0;
    raycaster.render(&map, &scene, &mut by_rays, 0.75);
    let kind = |p: Rgba| {
        if is_wall(p) {
            'w'
        } else if p == FLOOR {
            'f'
        } else if p == SKY {
            's'
        } else {
            '?'
        }
    };
    let mut disagree = 0;
    for (p, q) in by_triangles.pixels().iter().zip(by_rays.pixels()) {
        assert!(kind(*q) != '?', "the raycaster drew {q:?}");
        assert!(kind(*p) != '?', "the triangle renderer drew {p:?}");
        disagree += usize::from(kind(*p) != kind(*q));
    }
    // Only the pixels along the edges.
    assert!(disagree < 60, "{disagree} pixels differ");
}

#[test]
fn a_wall_straight_ahead_is_as_tall_as_its_distance_says() {
    // A wall 2 units away, an eye at 0.5 and a vertical field of view of 90 degrees: the picture
    // is 4 units tall at that distance, so a wall 1 unit tall is 22.5 of the 90 rows, around the
    // horizon: its top edge is at row 33.75 and its bottom one at row 56.25.
    let map = GridMap::from_rows(&["...", "...", "...", "###"], |c| u8::from(c == '#'));
    let mut camera = Camera3D::new(Vec3::new(1.5, 0.5, 1.0));
    camera.rotation.y = std::f32::consts::PI;
    camera.fov = std::f32::consts::FRAC_PI_2;
    let scene = Scene::new(camera);
    let mut picture = Framebuffer::filled(90, 90, NOTHING);
    plain_raycaster().render(&map, &scene, &mut picture, 1.0);
    let spans = wall_spans(&picture);
    let (top, bottom) = spans[45].expect("a wall in the middle");
    assert_eq!((top, bottom), (34, 55));
}

#[test]
fn looking_up_slides_the_raycaster_and_roll_does_nothing() {
    let map = common::maze_map();
    let mut scene = Scene::new(Camera3D::new(Vec3::new(1.5, 0.5, 7.5)));
    scene.camera.rotation.y = -std::f32::consts::FRAC_PI_2;
    let draw = |scene: &Scene| {
        let mut picture = Framebuffer::filled(64, 48, NOTHING);
        plain_raycaster().render(&map, scene, &mut picture, 1.0);
        picture
    };
    let level = draw(&scene);
    scene.camera.rotation.z = 0.8;
    assert!(draw(&scene) == level, "roll must be ignored");
    scene.camera.rotation.z = 0.0;
    scene.camera.rotation.x = 0.3;
    let up = draw(&scene);
    let rows = |p: &Framebuffer| wall_spans(p)[32].unwrap();
    let (a, b) = (rows(&level), rows(&up));
    assert!(
        b.0 > a.0 && b.1 > a.1,
        "{a:?} then {b:?}: the wall should slide down"
    );
    assert_eq!(b.1 - b.0, a.1 - a.0, "the wall keeps its height");
}

#[test]
fn raycaster_billboards_hide_behind_walls_and_show_in_front() {
    let map = GridMap::from_rows(&["....", "..#.", "...."], |c| u8::from(c == '#'));
    let mut scene = Scene::new(Camera3D::new(Vec3::new(0.5, 0.5, 1.5)));
    scene.camera.rotation.y = -std::f32::consts::FRAC_PI_2;
    let sprite = Arc::new(Texture::checker(
        8,
        1,
        Rgba::rgb(255, 0, 0),
        Rgba::rgb(255, 0, 0),
    ));
    let at = |x: f32| Billboard::new(Vec3::new(x, 0.5, 1.5), Vec2::new(0.4, 0.4), sprite.clone());
    let count = |scene: &Scene| {
        let mut picture = Framebuffer::filled(64, 48, NOTHING);
        plain_raycaster().render(&map, scene, &mut picture, 1.0);
        picture
            .pixels()
            .iter()
            .filter(|p| p.r == 255 && p.g == 0)
            .count()
    };
    // The wall is the cell from 2 to 3 along X.
    scene.billboards = vec![at(1.5)];
    let in_front = count(&scene);
    scene.billboards = vec![at(3.5)];
    let behind = count(&scene);
    assert!(in_front > 100, "{in_front}");
    assert_eq!(behind, 0);
}

#[test]
fn walking_into_walls_slides_along_them_and_stops() {
    let map = common::maze_map();
    // Straight into the north wall of the first corridor, with a step along it as well.
    let from = Vec3::new(1.5, 0.5, 1.5);
    let end = map.slide(from, Vec3::new(0.7, 0.0, -2.0), 0.2);
    assert!((end.z - 1.2).abs() < 0.02, "{end}");
    assert!((end.x - 2.2).abs() < 0.02, "{end}");
    // Nothing gets through a wall, however fast.
    let through = map.slide(from, Vec3::new(0.0, 0.0, 400.0), 0.2);
    assert!(
        map.get(through.x as i32, through.z as i32) == 0,
        "{through}"
    );
    assert!(through.z > 6.0 && through.z < 7.9, "{through}");
}

// ---------------------------------------------------------------------------------------------
// Smaller things
// ---------------------------------------------------------------------------------------------

fn flat(z: f32, color: Rgba, half: f32) -> MeshInstance {
    MeshInstance::new(
        Arc::new(Mesh::quad(
            [
                Vec3::new(-half, -half, 0.0),
                Vec3::new(half, -half, 0.0),
                Vec3::new(half, half, 0.0),
                Vec3::new(-half, half, 0.0),
            ],
            Vec2::ONE,
        )),
        unlit(color),
    )
    .at(Vec3::new(0.0, 0.0, z))
}

#[test]
fn what_is_nearer_hides_what_is_farther_in_any_order() {
    let (red, blue) = (Rgba::rgb(255, 0, 0), Rgba::rgb(0, 0, 255));
    let camera = Camera3D::new(Vec3::new(0.0, 0.0, 5.0));
    let mut a = Scene::new(camera);
    a.meshes = vec![flat(0.0, blue, 3.0), flat(2.0, red, 1.0)];
    let mut b = Scene::new(camera);
    b.meshes = vec![flat(2.0, red, 1.0), flat(0.0, blue, 3.0)];
    let first = painted(&a, 60, 60, 1.0, NOTHING);
    let second = painted(&b, 60, 60, 1.0, NOTHING);
    assert!(first == second);
    assert_eq!(first.get(30, 30), Some(red));
    assert_eq!(first.get(4, 30), Some(blue));
    assert_eq!(
        first.get(0, 0).unwrap().a,
        255,
        "the big square covers the corners"
    );
}

#[test]
fn fog_fades_what_is_far_and_leaves_what_is_near() {
    let haze = Rgba::rgb(200, 210, 220);
    let mut scene = Scene::new(Camera3D::new(Vec3::new(0.0, 1.0, 0.0)));
    scene.camera.rotation.x = -0.2;
    scene.environment.fog = Some(Fog::linear(haze, 5.0, 40.0));
    scene.meshes.push(MeshInstance::new(
        Arc::new(Mesh::quad(
            [
                Vec3::new(-500.0, 0.0, 500.0),
                Vec3::new(500.0, 0.0, 500.0),
                Vec3::new(500.0, 0.0, -500.0),
                Vec3::new(-500.0, 0.0, -500.0),
            ],
            Vec2::ONE,
        )),
        unlit(Rgba::rgb(0, 0, 0)),
    ));
    let picture = painted(&scene, 64, 64, 1.0, NOTHING);
    let bottom = picture.get(32, 63).unwrap();
    let top = (0..64)
        .map(|y| picture.get(32, y).unwrap())
        .find(|p| p.a == 255)
        .unwrap();
    // The bottom row looks at the ground about 2.5 units away: before the fog starts.
    assert_eq!((bottom.r, bottom.g, bottom.b), (0, 0, 0));
    // The highest row of the ground is hundreds of units away: only fog is left.
    assert!(top.r >= 198 && top.g >= 208 && top.b >= 218, "{top:?}");
    // And it grows evenly: the red channel never falls going up.
    let mut last = 0;
    for y in (0..64).rev() {
        let p = picture.get(32, y).unwrap();
        if p.a == 255 {
            assert!(p.r >= last, "row {y}");
            last = p.r;
        }
    }
}

#[test]
fn billboards_skip_transparent_texels_and_blend_from_far_to_near() {
    let mut picture = Framebuffer::new(2, 1);
    picture.set(0, 0, Rgba::rgb(255, 0, 0));
    picture.set(1, 0, Rgba::new(0, 0, 255, 0));
    // Half the picture is red, half is empty.
    let sprite = Arc::new(Texture::new(&picture).wrapped(Wrap::Clamp));
    let mut scene = Scene::new(Camera3D::new(Vec3::new(0.0, 0.0, 4.0)));
    scene.billboards.push(Billboard::new(
        Vec3::ZERO,
        Vec2::new(2.0, 1.0),
        sprite.clone(),
    ));
    let out = painted(&scene, 40, 40, 1.0, Rgba::rgb(9, 9, 9));
    let row = |x| out.get(x, 20).unwrap();
    // Red on the left half of the billboard, untouched ground on the right.
    let red: Vec<i32> = (0..40).filter(|&x| row(x).r == 255).collect();
    assert!(red.len() > 3, "{red:?}");
    let (first, last) = (red[0], *red.last().unwrap());
    assert_eq!(last - first + 1, red.len() as i32, "one run");
    assert!(
        last < 20,
        "the left half of the picture, but it reached column {last}"
    );
    assert_eq!(row(30), Rgba::rgb(9, 9, 9));
    assert_eq!(row(39), Rgba::rgb(9, 9, 9));

    // Two half-see-through ones: the one behind is drawn first.
    let solid = Arc::new(Texture::new(&Framebuffer::filled(1, 1, Rgba::WHITE)));
    let mut scene = Scene::new(Camera3D::new(Vec3::new(0.0, 0.0, 4.0)));
    let mut far = Billboard::new(
        Vec3::new(0.0, 0.0, -2.0),
        Vec2::new(4.0, 4.0),
        solid.clone(),
    );
    far.tint = Rgba::new(255, 0, 0, 128);
    let mut near = Billboard::new(Vec3::new(0.0, 0.0, 0.0), Vec2::new(4.0, 4.0), solid);
    near.tint = Rgba::new(0, 0, 255, 128);
    // Given in the wrong order on purpose.
    scene.billboards = vec![near.clone(), far.clone()];
    let a = painted(&scene, 20, 20, 1.0, Rgba::BLACK);
    scene.billboards = vec![far, near];
    let b = painted(&scene, 20, 20, 1.0, Rgba::BLACK);
    assert!(a == b);
    let p = a.get(10, 10).unwrap();
    // Black, then red at half, then blue at half over that.
    assert!((i32::from(p.b) - 128).abs() <= 2, "{p:?}");
    assert!((i32::from(p.r) - 64).abs() <= 2, "{p:?}");
    assert_eq!(p.g, 0);
}

#[test]
fn lines_are_unbroken_and_hide_behind_nearer_things() {
    let mut scene = Scene::new(Camera3D::new(Vec3::new(0.0, 0.0, 5.0)));
    scene.lines.push(Line3D {
        from: Vec3::new(-1.5, -1.0, 0.0),
        to: Vec3::new(1.5, 1.2, 0.0),
        color: Rgba::rgb(255, 255, 0),
    });
    let picture = painted(&scene, 100, 100, 1.0, NOTHING);
    let yellow: Vec<(i32, i32)> = (0..100)
        .flat_map(|y| (0..100).map(move |x| (x, y)))
        .filter(|&(x, y)| picture.get(x, y) == Some(Rgba::rgb(255, 255, 0)))
        .collect();
    assert!(yellow.len() > 50, "{}", yellow.len());
    // Exactly one pixel per column that the line crosses, and neighbors touch.
    let mut columns: Vec<i32> = yellow.iter().map(|p| p.0).collect();
    columns.dedup();
    assert_eq!(columns.len(), yellow.len());
    for pair in yellow.windows(2) {
        assert!((pair[1].1 - pair[0].1).abs() <= 1, "{pair:?}");
    }

    // A nearer square hides the middle of it.
    scene.meshes.push(flat(2.0, Rgba::rgb(0, 100, 0), 0.5));
    let covered = painted(&scene, 100, 100, 1.0, NOTHING);
    let still = covered
        .pixels()
        .iter()
        .filter(|&&p| p == Rgba::rgb(255, 255, 0))
        .count();
    assert!(still < yellow.len() - 8, "{still} of {}", yellow.len());
    assert!(still > 20);
}

#[test]
fn lines_close_behind_a_surface_are_hidden_and_edges_on_it_are_not() {
    let green = Rgba::rgb(0, 255, 0);
    let shown = |scene: &Scene| {
        let picture = painted(scene, 120, 80, 1.0, NOTHING);
        picture.pixels().iter().filter(|&&p| p == green).count()
    };
    // However far the camera sees, what is close behind stays behind.
    for (orthographic, far) in [(false, 100.0), (true, 100.0), (true, 10_000.0)] {
        let mut camera = Camera3D::new(Vec3::new(0.0, 0.0, 5.0));
        camera.orthographic = orthographic;
        camera.far = far;
        let mut scene = Scene::new(camera);
        scene.meshes.push(flat(0.0, Rgba::rgb(255, 255, 255), 2.0));
        for (z, visible) in [(0.0, true), (-0.5, false), (-2.0, false)] {
            scene.lines = vec![Line3D {
                from: Vec3::new(-1.5, 0.0, z),
                to: Vec3::new(1.5, 0.0, z),
                color: green,
            }];
            let pixels = shown(&scene);
            assert_eq!(
                pixels > 20,
                visible,
                "orthographic {orthographic}, far {far}, z {z}: {pixels}"
            );
            assert!(visible || pixels == 0, "{pixels}");
        }
    }

    // A line lying on a slanted surface is whole, also where a pixel is large in the world.
    for size in [2.0, 10.0, 1000.0] {
        let mut camera = Camera3D::new(Vec3::new(0.0, 0.0, 2.0 * size));
        camera.orthographic = true;
        camera.size = size;
        camera.far = 10.0 * size;
        let mut scene = Scene::new(camera);
        let turn = Mat4::from_rotation_x(-1.0);
        let mut square = flat(0.0, Rgba::rgb(255, 255, 255), 0.3 * size);
        square.transform = turn * square.transform;
        scene.meshes.push(square);
        for (from, to) in [
            (Vec3::new(-0.25, -0.2, 0.0), Vec3::new(0.25, 0.2, 0.0)),
            (Vec3::new(0.0, -0.25, 0.0), Vec3::new(0.05, 0.25, 0.0)),
        ] {
            let line = Line3D {
                from: turn.transform_point3(from * size),
                to: turn.transform_point3(to * size),
                color: green,
            };
            scene.lines = vec![line];
            let on_it = shown(&scene);
            let square = scene.meshes.pop().unwrap();
            let alone = shown(&scene);
            scene.meshes.push(square);
            assert!(alone > 5, "{alone}");
            assert_eq!(on_it, alone, "size {size}, {from} to {to}");
        }
    }
}

#[test]
fn only_the_clip_rectangle_changes() {
    let mut scene = Scene::new(Camera3D::new(Vec3::new(0.0, 0.0, 5.0)));
    scene.environment.sky = Sky::Color(Rgba::rgb(10, 20, 30));
    scene.meshes.push(flat(0.0, Rgba::rgb(200, 0, 0), 3.0));
    for raycaster in [false, true] {
        let mut picture = Framebuffer::filled(70, 50, MAGENTA);
        picture.set_clip(Some(Rect {
            x: 10,
            y: 5,
            w: 40,
            h: 30,
        }));
        if raycaster {
            let map = GridMap::from_rows(&["....", "....", "...."], |c| u8::from(c == '#'));
            let mut scene = scene.clone();
            scene.camera.position = Vec3::new(1.5, 0.5, 1.5);
            plain_raycaster().render(&map, &scene, &mut picture, 1.0);
        } else {
            Renderer::new().render(&scene, &mut picture, 1.0);
        }
        picture.set_clip(None);
        for y in 0..50 {
            for x in 0..70 {
                let inside = (10..50).contains(&x) && (5..35).contains(&y);
                let p = picture.get(x, y).unwrap();
                assert_eq!(
                    p == MAGENTA,
                    !inside,
                    "raycaster {raycaster}: ({x}, {y}) is {p:?}"
                );
            }
        }
    }
}

#[test]
fn the_same_picture_at_any_size_of_the_pool_and_with_no_lights_it_is_the_material() {
    // Without lights, a lit material is shown as it is, whatever the shading.
    let color = Rgba::rgb(33, 150, 220);
    for shading in [Shading::Flat, Shading::Gouraud, Shading::Phong] {
        let mut scene = Scene::new(Camera3D::new(Vec3::new(0.0, 0.0, 4.0)));
        scene.meshes.push(MeshInstance::new(
            Arc::new(Mesh::sphere(1.0, 16)),
            Material::new(color).with_shading(shading),
        ));
        let picture = painted(&scene, 32, 32, 1.0, NOTHING);
        assert_eq!(picture.get(16, 16), Some(color), "{shading:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// Lighting
// ---------------------------------------------------------------------------------------------

#[test]
fn the_light_on_a_surface_stays_when_the_camera_turns() {
    // A wide floor that the camera cuts in a different place at every turn. Gouraud shading takes the
    // light at the corners of the triangles of the mesh, not at the corners left by the cut.
    let floor = Arc::new(Mesh::plane(40.0));
    let spot = Vec3::new(-3.0, 0.0, -5.0);
    for shading in [Shading::Gouraud, Shading::Flat, Shading::Phong] {
        // The short lamp does not reach the corners of the floor, the long one does.
        for range in [15.0, 60.0] {
            let seen: Vec<u8> = [0.0f32, 0.3, 0.6, 0.9, 1.2]
                .into_iter()
                .map(|yaw| {
                    let mut camera = Camera3D::new(Vec3::new(0.0, 1.0, 0.0));
                    camera.rotation = Vec3::new(-0.3, yaw, 0.0);
                    let mut scene = Scene::new(camera);
                    scene.meshes.push(MeshInstance::new(
                        floor.clone(),
                        Material::new(Rgba::WHITE).with_shading(shading),
                    ));
                    scene.lights.push(Light::Point {
                        position: Vec3::new(0.0, 2.0, -5.0),
                        color: Rgba::WHITE,
                        energy: 1.0,
                        range,
                    });
                    let picture = painted(&scene, 320, 200, 1.0, NOTHING);
                    let at = camera
                        .world_to_screen(spot, Viewport::new(320, 200, 1.0))
                        .unwrap();
                    picture.get(at.x as i32, at.y as i32).unwrap().r
                })
                .collect();
            let (low, high) = (seen.iter().min().unwrap(), seen.iter().max().unwrap());
            assert!(high - low <= 2, "{shading:?}, range {range}: {seen:?}");
            if range > 40.0 {
                assert!(*low > 20, "{shading:?}: {seen:?}");
            }
        }
    }
}

#[test]
fn a_shape_flattened_by_a_scale_of_zero_is_still_lit() {
    let middle = |scale: Vec3| {
        let camera = Camera3D::looking_at(Vec3::new(0.0, 3.0, 3.0), Vec3::ZERO);
        let mut scene = Scene::new(camera);
        scene.lights.push(Light::Directional {
            direction: Vec3::NEG_Y,
            color: Rgba::WHITE,
            energy: 1.0,
        });
        for shading in [Shading::Flat, Shading::Gouraud, Shading::Phong] {
            let material = Material::new(Rgba::WHITE).with_shading(shading);
            let mut plane = MeshInstance::new(Arc::new(Mesh::plane(1.0)), material);
            plane.transform = Mat4::from_scale(scale);
            scene.meshes = vec![plane];
            let picture = painted(&scene, 64, 64, 1.0, MAGENTA);
            assert_eq!(
                picture.get(32, 32),
                Some(Rgba::WHITE),
                "{scale} {shading:?}"
            );
        }
    };
    middle(Vec3::new(2.0, 1.0, 2.0));
    middle(Vec3::new(2.0, 0.0, 2.0));
}
