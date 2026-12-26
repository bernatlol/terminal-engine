//! Example: a small first-person shooter made of 3D nodes. Walls, crates, stairs and a ramp
//! with collisions, a character controller, a camera on the player, rays to shoot and to see,
//! enemies whose decisions are coroutines, areas to pick things up, signals, and a door that
//! opens when the last enemy falls. Level and textures are made in code.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example arena -- [--headless] [--frames N]
//!       [--mode NAME] [--snapshot FILE.png]
//!
//! W A S D or the up and down arrows walk, the mouse or the side arrows look around, space
//! jumps, F, Enter or a click shoots, 1 to 7 change the drawing mode, R starts again, Q quits.
//! `--headless` uses no terminal and a robot plays; `--snapshot` implies it and saves the last
//! frame as a picture.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

use te_3d::{Environment as Sky3, Fog, Material, Mesh, Shading, Sky, Texture, Vec2, Vec3};
use te_core::logging;
use te_gfx::encode::Mode;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{
    Area, Behavior, Body, BodyKind, Camera3D, Control, DVec3, DirectionalLight, Environment, Game,
    GameOptions, Input, MeshInstance, NodeId, PointLight, Screen, Shape, Stage, Step, TaskId,
    run_game,
};
use te_term::{Color, CrosstermBackend, HeadlessBackend, Key, MouseButton, Style};

const USAGE: &str = "Usage: arena [--headless] [--frames N] [--mode NAME] [--snapshot FILE.png]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (120, 40);

/// The level from above, squares of 2 × 2 meters. `#` wall, `c` crate, `e` enemy, `S` start,
/// `h` health, `s` stairs and `r` ramp going up towards the east, `P` platform, `a` ammunition
/// on the platform, `D` the door, `X` the way out.
const LEVEL: [&str; 12] = [
    "##############",
    "#S....#....h.#",
    "#.....#......#",
    "#..c.......e.#",
    "#.....#..c...#",
    "##.####......#",
    "#.....#..sPPP#",
    "#..e.....rPaP#",
    "#.....#......#",
    "#.c...#...e.##",
    "#.....#....DX#",
    "##############",
];

const CELL: f64 = 2.0;
const WALL: f64 = 3.0;
/// Height of the platform.
const RAISE: f64 = 0.75;

const WORLD: u32 = 0b1;
const PLAYER: u32 = 0b10;
const ENEMY: u32 = 0b100;

const SPEED: f64 = 4.0;
const JUMP: f64 = 5.5;
const GRAVITY: f64 = 18.0;
/// Where the eyes are, above the middle of the body.
const EYE: f64 = 0.65;

fn at(cx: i32, cz: i32) -> u8 {
    usize::try_from(cz)
        .ok()
        .and_then(|z| LEVEL.get(z))
        .and_then(|row| row.as_bytes().get(usize::try_from(cx).ok()?))
        .copied()
        .unwrap_or(b'#')
}

fn middle(cx: i32, cz: i32, y: f64) -> DVec3 {
    DVec3::new(
        (f64::from(cx) + 0.5) * CELL,
        y,
        (f64::from(cz) + 0.5) * CELL,
    )
}

fn cell_of(p: DVec3) -> (i32, i32) {
    ((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
}

fn cells() -> impl Iterator<Item = (i32, i32, u8)> {
    (0..LEVEL.len() as i32).flat_map(|z| (0..LEVEL[0].len() as i32).map(move |x| (x, z, at(x, z))))
}

/// The angle around Y that looks along `d`.
fn yaw_of(d: DVec3) -> f64 {
    libm::atan2(-d.x, -d.z)
}

/// The shortest turn from one angle to another.
fn turn(from: f64, to: f64) -> f64 {
    (to - from + PI).rem_euclid(TAU) - PI
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Controls {
    /// Forward and to the right, -1 to 1.
    ahead: f64,
    aside: f64,
    /// Turns of this step, in radians.
    yaw: f64,
    pitch: f64,
    jump: bool,
    fire: bool,
}

#[derive(Debug, Default)]
struct State {
    controls: Controls,
    health: i32,
    ammo: u32,
    enemies: u32,
    shots: u32,
    hits: u32,
    /// Seconds left of the muzzle flash and of the red of being hurt.
    flash: f64,
    pain: f64,
    door_open: bool,
    won: bool,
}

impl State {
    fn over(&self) -> bool {
        self.won || self.health <= 0
    }
}

type Shared = Rc<RefCell<State>>;

struct Player {
    state: Shared,
    camera: NodeId,
    cooldown: f64,
}

impl Behavior for Player {
    fn fixed_update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, dt: f64) {
        let (controls, over) = {
            let state = self.state.borrow();
            (state.controls, state.over())
        };
        let controls = if over { Controls::default() } else { controls };
        let Some(t) = stage.tree.transform3_mut(node) else {
            return;
        };
        let yaw = t.rotation().y + controls.yaw;
        t.set_rotation(DVec3::new(0.0, yaw, 0.0));
        if let Some(t) = stage.tree.transform3_mut(self.camera) {
            let pitch = (t.rotation().x + controls.pitch).clamp(-1.2, 1.2);
            t.set_rotation(DVec3::new(pitch, 0.0, 0.0));
        }
        let forward = stage.tree.forward(node);
        let right = stage.tree.right(node);
        let walk = (forward * controls.ahead + right * controls.aside).clamp_length_max(1.0);
        if let Some(body) = stage.tree.get_mut::<Body>(node) {
            body.velocity.x = walk.x * SPEED;
            body.velocity.z = walk.z * SPEED;
            body.velocity.y -= GRAVITY * dt;
            if controls.jump && body.on_floor {
                body.velocity.y = JUMP;
            }
        }
        stage.space.move_and_slide(&mut stage.tree, node, dt);

        self.cooldown -= dt;
        if controls.fire && self.cooldown <= 0.0 && self.state.borrow().ammo > 0 {
            self.cooldown = 0.3;
            {
                let mut state = self.state.borrow_mut();
                state.ammo -= 1;
                state.shots += 1;
                state.flash = 0.08;
            }
            let eye = stage.tree.global_position3(self.camera);
            let aim = stage.tree.forward(self.camera);
            let hit =
                stage
                    .space
                    .raycast_3d(&stage.tree, eye, aim, 40.0, WORLD | ENEMY, Some(node));
            if let Some(target) = hit.and_then(|hit| hit.node)
                && stage.tree.is_in_group(target, "enemies")
            {
                self.state.borrow_mut().hits += 1;
                stage.emit(target, "hit", Some(node));
            }
        }
    }
}

/// Where an enemy wants to go; its coroutine decides, its behaviour walks there.
#[derive(Debug, Default)]
struct Mind {
    goal: Option<DVec3>,
    awake: bool,
}

struct Walker {
    mind: Rc<RefCell<Mind>>,
}

impl Behavior for Walker {
    fn fixed_update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, dt: f64) {
        let here = stage.tree.global_position3(node);
        let goal = self.mind.borrow().goal;
        let mut walk = DVec3::ZERO;
        if let Some(goal) = goal {
            let gap = DVec3::new(goal.x - here.x, 0.0, goal.z - here.z);
            if gap.length() > 0.2 {
                walk = gap.normalize() * 2.0;
                stage.tree.look_at(node, DVec3::new(goal.x, here.y, goal.z));
            }
        }
        if let Some(body) = stage.tree.get_mut::<Body>(node) {
            body.velocity = DVec3::new(walk.x, body.velocity.y - GRAVITY * dt, walk.z);
        }
        stage.space.move_and_slide(&mut stage.tree, node, dt);
    }
}

/// Whether nothing solid is between the eyes of an enemy and those of the player.
fn sees(stage: &mut Stage, enemy: NodeId, player: NodeId) -> bool {
    let from = stage.tree.global_position3(enemy) + DVec3::Y * 0.5;
    let to = stage.tree.global_position3(player) + DVec3::Y * EYE;
    let gap = to - from;
    gap.length() < 16.0
        && stage
            .space
            .raycast_3d(&stage.tree, from, gap, gap.length(), WORLD, None)
            .is_none()
}

/// What an enemy is doing.
#[derive(Debug, Clone, Copy)]
enum Mood {
    Waiting,
    Chasing,
    Striking,
}

/// The decisions of an enemy, as a coroutine: wait until the player is seen, chase it, strike
/// when close, rest, and go on.
fn think(
    stage: &mut Stage,
    state: Shared,
    mind: Rc<RefCell<Mind>>,
    enemy: NodeId,
    player: NodeId,
) -> TaskId {
    let mut mood = Mood::Waiting;
    stage.spawn(move |stage, _| {
        if !stage.tree.contains(enemy) || state.borrow().over() {
            mind.borrow_mut().goal = None;
            return Step::Done;
        }
        let here = stage.tree.global_position3(enemy);
        let there = stage.tree.global_position3(player);
        let near = here.distance(there) < 1.3;
        match mood {
            Mood::Waiting => {
                mood = Mood::Chasing;
                let mind = mind.clone();
                Step::until(move |stage| mind.borrow().awake || sees(stage, enemy, player))
            }
            Mood::Chasing if near => {
                mood = Mood::Striking;
                mind.borrow_mut().goal = None;
                // The time the player has to step back.
                Step::seconds(0.5)
            }
            Mood::Chasing => {
                mind.borrow_mut().awake = true;
                // Where the player was last seen.
                if sees(stage, enemy, player) {
                    mind.borrow_mut().goal = Some(there);
                }
                Step::seconds(0.2)
            }
            Mood::Striking => {
                mood = Mood::Chasing;
                if near {
                    let mut state = state.borrow_mut();
                    state.health -= 10;
                    state.pain = 0.3;
                }
                Step::seconds(0.8)
            }
        }
    })
}

/// Turns and bobs a thing that can be picked up.
struct Spin {
    time: f64,
    height: f64,
}

impl Behavior for Spin {
    fn update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, dt: f64) {
        self.time += dt;
        let y = self.height + libm::sin(self.time * 3.0) * 0.1;
        if let Some(t) = stage.tree.transform3_mut(node) {
            t.position.y = y;
            t.set_rotation(DVec3::new(0.5, self.time * 2.0, 0.0));
        }
    }
}

/// A small random number for each pixel of a texture, the same every time.
fn speckle(x: u32, y: u32, spread: u32) -> i32 {
    let mut n = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) % (2 * spread + 1)) as i32 - spread as i32
}

fn paint(shade: impl Fn(u32, u32, i32) -> (i32, i32, i32)) -> Material {
    let mut image = Framebuffer::new(32, 32);
    for y in 0..32 {
        for x in 0..32 {
            let (r, g, b) = shade(x, y, speckle(x, y, 8));
            let c = |v: i32| v.clamp(0, 255) as u8;
            image.set(x as i32, y as i32, Rgba::rgb(c(r), c(g), c(b)));
        }
    }
    Material::textured(Arc::new(Texture::new(&image).mipmapped())).with_shading(Shading::Phong)
}

fn wall_material() -> Material {
    paint(|x, y, n| {
        // Large blocks of blue-grey stone.
        let row = y / 16;
        if y % 16 < 1 || (x + row * 8) % 16 < 1 {
            (48 + n, 52 + n, 62 + n)
        } else {
            (104 + n, 116 + n, 138 + n)
        }
    })
}

fn floor_material() -> Material {
    paint(|x, y, n| {
        if (x / 16 + y / 16) % 2 == 0 {
            (112 + n, 100 + n, 88 + n)
        } else {
            (84 + n, 76 + n, 70 + n)
        }
    })
}

fn crate_material() -> Material {
    paint(|x, y, n| {
        let frame = !(3..29).contains(&x) || !(3..29).contains(&y);
        if frame || x.abs_diff(y) < 2 {
            (120 + n, 80 + n, 42 + n)
        } else {
            (188 + n, 138 + n, 74 + n)
        }
    })
}

fn step_material() -> Material {
    paint(|_, y, n| {
        if y % 8 < 1 {
            (60 + n, 110 + n, 96 + n)
        } else {
            (86 + n, 156 + n, 134 + n)
        }
    })
}

fn door_material() -> Material {
    paint(|x, y, n| {
        if (x + y) / 6 % 2 == 0 {
            (232 + n, 186 + n, 40 + n)
        } else {
            (52 + n, 46 + n, 40 + n)
        }
    })
}

/// The faces of a box from `low` to `high`, except the bottom one, with one repetition of the
/// texture per 1.5 meters.
fn box_mesh(low: Vec3, high: Vec3) -> Mesh {
    let p = |x: bool, y: bool, z: bool| {
        Vec3::new(
            if x { high.x } else { low.x },
            if y { high.y } else { low.y },
            if z { high.z } else { low.z },
        )
    };
    let size = high - low;
    let (w, h, d) = (size.x / 1.5, size.y / 1.5, size.z / 1.5);
    let (no, yes) = (false, true);
    let mut mesh = Mesh::default();
    for (corners, repeat) in [
        // South, north, east, west and top, each from its bottom left corner.
        (
            [
                p(no, no, yes),
                p(yes, no, yes),
                p(yes, yes, yes),
                p(no, yes, yes),
            ],
            Vec2::new(w, h),
        ),
        (
            [
                p(yes, no, no),
                p(no, no, no),
                p(no, yes, no),
                p(yes, yes, no),
            ],
            Vec2::new(w, h),
        ),
        (
            [
                p(yes, no, yes),
                p(yes, no, no),
                p(yes, yes, no),
                p(yes, yes, yes),
            ],
            Vec2::new(d, h),
        ),
        (
            [
                p(no, no, no),
                p(no, no, yes),
                p(no, yes, yes),
                p(no, yes, no),
            ],
            Vec2::new(d, h),
        ),
        (
            [
                p(no, yes, yes),
                p(yes, yes, yes),
                p(yes, yes, no),
                p(no, yes, no),
            ],
            Vec2::new(w, d),
        ),
    ] {
        mesh.append(&Mesh::quad(corners, repeat), te_3d::Mat4::IDENTITY);
    }
    mesh
}

/// A wedge that rises towards +X, filling a box of half size `half` around the origin.
fn ramp_mesh(half: Vec3) -> Mesh {
    let v = |x: f32, y: f32, z: f32| Vec3::new(x * half.x, y * half.y, z * half.z);
    let mut mesh = Mesh::quad(
        [
            v(-1.0, -1.0, 1.0),
            v(1.0, 1.0, 1.0),
            v(1.0, 1.0, -1.0),
            v(-1.0, -1.0, -1.0),
        ],
        Vec2::splat(2.0),
    );
    for side in [
        [v(-1.0, -1.0, 1.0), v(1.0, -1.0, 1.0), v(1.0, 1.0, 1.0)],
        [v(1.0, -1.0, -1.0), v(-1.0, -1.0, -1.0), v(1.0, 1.0, -1.0)],
    ] {
        // Three finite points and three indices in range: this cannot fail.
        if let Ok(triangle) = Mesh::from_arrays(
            side.to_vec(),
            vec![0, 1, 2],
            vec![],
            vec![(side[1] - side[0]).cross(side[2] - side[0]).normalize(); 3],
            vec![],
        ) {
            mesh.append(&triangle, te_3d::Mat4::IDENTITY);
        }
    }
    mesh
}

/// A solid box of the level: what is seen and what is bumped into.
fn solid(stage: &mut Stage, name: &str, low: DVec3, high: DVec3, material: &Material) -> NodeId {
    let shape = Shape::cuboid(high - low);
    let node = stage.add_root(name, Body::new_3d(shape, BodyKind::Static));
    let center = (low + high) * 0.5;
    if let Some(t) = stage.tree.transform3_mut(node) {
        t.position = center;
    }
    let mesh = box_mesh((low - center).as_vec3(), (high - center).as_vec3());
    let picture = MeshInstance::new(Arc::new(mesh), material.clone());
    stage.add(node, "Picture", picture);
    node
}

fn move_to(stage: &mut Stage, node: NodeId, position: DVec3) {
    if let Some(t) = stage.tree.transform3_mut(node) {
        t.position = position;
    }
}

fn enemy_picture(stage: &mut Stage, enemy: NodeId) {
    let flat = |color: Rgba| Material::new(color).with_shading(Shading::Phong);
    let mut glow = flat(Rgba::rgb(20, 20, 10));
    glow.emissive = Rgba::rgb(255, 230, 60);
    for (mesh, material, position) in [
        (
            Mesh::cylinder(0.35, 1.0),
            flat(Rgba::rgb(190, 60, 70)),
            DVec3::new(0.0, -0.25, 0.0),
        ),
        (
            Mesh::sphere(0.32, 14),
            flat(Rgba::rgb(226, 110, 96)),
            DVec3::new(0.0, 0.5, 0.0),
        ),
        (
            Mesh::cube(0.11),
            glow.clone(),
            DVec3::new(-0.13, 0.56, -0.3),
        ),
        (Mesh::cube(0.11), glow, DVec3::new(0.13, 0.56, -0.3)),
    ] {
        let part = stage.add(enemy, "Part", MeshInstance::new(Arc::new(mesh), material));
        move_to(stage, part, position);
    }
}

/// Lowers the door into the floor, one step at a time, and takes it away.
fn open_door(stage: &mut Stage, door: NodeId) {
    let mut sunk: f64 = 0.0;
    stage.spawn(move |stage, _| {
        sunk += 0.06;
        if sunk >= WALL {
            stage.tree.queue_free(door);
            return Step::Done;
        }
        if let Some(t) = stage.tree.transform3_mut(door) {
            t.position.y -= 0.06;
        }
        Step::seconds(0.0)
    });
}

/// A thing to pick up: an area with a turning cube.
fn pickup(
    stage: &mut Stage,
    name: &str,
    position: DVec3,
    color: Rgba,
    state: Shared,
    take: impl Fn(&mut State) + 'static,
) {
    let mut area = Area::new_3d(Shape::sphere(0.6));
    area.mask = PLAYER;
    let node = stage.add_root(name, area);
    move_to(stage, node, position);
    let mut material = Material::new(color).with_shading(Shading::Flat);
    material.emissive = Rgba::rgb(color.r / 4, color.g / 4, color.b / 4);
    let cube = MeshInstance::new(Arc::new(Mesh::cube(0.35)), material);
    let cube = stage.add(node, "Cube", cube);
    stage.attach(
        cube,
        Spin {
            time: 0.0,
            height: 0.0,
        },
    );
    let mut taken = false;
    stage.connect(node, "body_entered", move |stage, node, _| {
        if !std::mem::replace(&mut taken, true) {
            take(&mut state.borrow_mut());
            stage.tree.queue_free(node);
        }
    });
}

struct Arena {
    stage: Stage,
    state: Shared,
    player: NodeId,
    camera: NodeId,
    mode: Mode,
    headless: bool,
    /// Cell where the mouse was in the last step.
    pointer: Option<(u16, u16)>,
}

impl Arena {
    fn new(mode: Mode, headless: bool) -> Self {
        let mut stage = Stage::default();
        let state: Shared = Rc::new(RefCell::new(State {
            health: 100,
            ammo: 24,
            ..State::default()
        }));
        let haze = Rgba::rgb(58, 60, 84);
        stage.add_root(
            "Sky",
            Environment(Sky3 {
                sky: Sky::Gradient {
                    top: Rgba::rgb(10, 14, 40),
                    horizon: haze,
                    bottom: haze,
                },
                fog: Some(Fog::linear(haze, 9.0, 30.0)),
                ambient: Rgba::rgb(96, 94, 110),
            }),
        );
        let sun = stage.add_root(
            "Sun",
            DirectionalLight {
                color: Rgba::rgb(220, 225, 255),
                energy: 0.6,
            },
        );
        if let Some(t) = stage.tree.transform3_mut(sun) {
            t.set_rotation(DVec3::new(-1.0, 0.6, 0.0));
        }
        for (cx, cz, color) in [
            (3, 2, Rgba::rgb(255, 190, 120)),
            (10, 2, Rgba::rgb(120, 180, 255)),
            (3, 8, Rgba::rgb(255, 120, 100)),
            (10, 8, Rgba::rgb(160, 255, 170)),
        ] {
            let lamp = stage.add_root(
                "Lamp",
                PointLight {
                    color,
                    energy: 0.9,
                    range: 9.0,
                },
            );
            move_to(&mut stage, lamp, middle(cx, cz, 2.6));
        }

        let (width, depth) = (LEVEL[0].len() as f64 * CELL, LEVEL.len() as f64 * CELL);
        solid(
            &mut stage,
            "Floor",
            DVec3::new(0.0, -1.0, 0.0),
            DVec3::new(width, 0.0, depth),
            &floor_material(),
        );
        let walls = wall_material();
        let crates = crate_material();
        let steps = step_material();
        let mut door = None;
        for (cx, cz, c) in cells() {
            let low = DVec3::new(f64::from(cx) * CELL, 0.0, f64::from(cz) * CELL);
            let high = low + DVec3::new(CELL, WALL, CELL);
            match c {
                b'#' => {
                    solid(&mut stage, "Wall", low, high, &walls);
                }
                b'c' => {
                    let center = middle(cx, cz, 0.0);
                    let half = DVec3::new(0.5, 0.0, 0.5);
                    let top = center + half + DVec3::Y * 1.0;
                    solid(&mut stage, "Crate", center - half, top, &crates);
                }
                b'P' | b'a' => {
                    let top = DVec3::new(high.x, RAISE, high.z);
                    solid(&mut stage, "Platform", low, top, &steps);
                }
                b's' => {
                    // Three steps of 25 cm.
                    for n in 0..3 {
                        let near = low + DVec3::X * (f64::from(n) * CELL / 3.0);
                        let far = DVec3::new(high.x, f64::from(n + 1) * RAISE / 3.0, high.z);
                        solid(&mut stage, "Step", near, far, &steps);
                    }
                }
                b'r' => {
                    let extent = DVec3::new(CELL, RAISE, CELL);
                    let shape = Shape::ramp(extent, DVec3::Y, DVec3::X);
                    let node = stage.add_root("Ramp", Body::new_3d(shape, BodyKind::Static));
                    move_to(&mut stage, node, middle(cx, cz, RAISE / 2.0));
                    let mesh = ramp_mesh((extent * 0.5).as_vec3());
                    let mut material = steps.clone();
                    material.double_sided = true;
                    let picture = MeshInstance::new(Arc::new(mesh), material);
                    stage.add(node, "Picture", picture);
                }
                b'D' => {
                    door = Some(solid(&mut stage, "Door", low, high, &door_material()));
                }
                _ => {}
            }
        }

        let start = cells()
            .find(|c| c.2 == b'S')
            .map_or(DVec3::ZERO, |(cx, cz, _)| middle(cx, cz, 0.86));
        let mut body = Body::new_3d(Shape::capsule(0.35, 1.7), BodyKind::Kinematic);
        body.layer = PLAYER;
        body.mask = WORLD | ENEMY;
        let player = stage.add_root("Player", body);
        move_to(&mut stage, player, start);
        if let Some(t) = stage.tree.transform3_mut(player) {
            // Looking south-east, into the room.
            t.set_rotation(DVec3::new(0.0, -2.3, 0.0));
        }
        let eyes = Camera3D {
            current: true,
            fov: 68f64.to_radians(),
            near: 0.08,
            ..Camera3D::default()
        };
        let camera = stage.add(player, "Eyes", eyes);
        move_to(&mut stage, camera, DVec3::new(0.0, EYE, 0.0));
        stage.attach(
            player,
            Player {
                state: state.clone(),
                camera,
                cooldown: 0.0,
            },
        );

        for (cx, cz, c) in cells() {
            match c {
                b'e' => {
                    let mut body = Body::new_3d(Shape::capsule(0.4, 1.6), BodyKind::Kinematic);
                    body.layer = ENEMY;
                    body.mask = WORLD | PLAYER | ENEMY;
                    let enemy = stage.add_root("Enemy", body);
                    move_to(&mut stage, enemy, middle(cx, cz, 0.81));
                    stage.tree.add_to_group(enemy, "enemies");
                    enemy_picture(&mut stage, enemy);
                    let mind = Rc::new(RefCell::new(Mind::default()));
                    stage.attach(enemy, Walker { mind: mind.clone() });
                    let task = think(&mut stage, state.clone(), mind.clone(), enemy, player);
                    state.borrow_mut().enemies += 1;
                    let mut health = 3;
                    let shared = state.clone();
                    stage.connect(enemy, "hit", move |stage, enemy, _| {
                        mind.borrow_mut().awake = true;
                        mind.borrow_mut().goal = Some(stage.tree.global_position3(player));
                        health -= 1;
                        if health == 0 {
                            stage.cancel(task);
                            stage.tree.queue_free(enemy);
                            let left = {
                                let mut state = shared.borrow_mut();
                                state.enemies -= 1;
                                state.enemies
                            };
                            if left == 0
                                && let Some(door) = door
                            {
                                shared.borrow_mut().door_open = true;
                                open_door(stage, door);
                            }
                        }
                    });
                }
                b'h' => {
                    let color = Rgba::rgb(90, 230, 110);
                    pickup(
                        &mut stage,
                        "Health",
                        middle(cx, cz, 0.8),
                        color,
                        state.clone(),
                        |s| s.health = (s.health + 40).min(100),
                    );
                }
                b'a' => {
                    let color = Rgba::rgb(255, 210, 60);
                    pickup(
                        &mut stage,
                        "Ammo",
                        middle(cx, cz, RAISE + 0.8),
                        color,
                        state.clone(),
                        |s| s.ammo += 12,
                    );
                }
                b'X' => {
                    let mut area = Area::new_3d(Shape::cuboid(DVec3::new(1.0, 2.0, 1.0)));
                    area.mask = PLAYER;
                    let exit = stage.add_root("Exit", area);
                    move_to(&mut stage, exit, middle(cx, cz, 1.0));
                    let shared = state.clone();
                    stage.connect(exit, "body_entered", move |_, _, _| {
                        shared.borrow_mut().won = true;
                    });
                }
                _ => {}
            }
        }

        Self {
            stage,
            state,
            player,
            camera,
            mode,
            headless,
            pointer: None,
        }
    }

    /// The next square on the way to `goal`, going around walls and crates.
    fn path(from: (i32, i32), goal: (i32, i32)) -> (i32, i32) {
        let open = |c: u8| matches!(c, b'.' | b'S' | b'e' | b'h' | b'D' | b'X');
        if from == goal {
            return goal;
        }
        // Searched backwards, so that the first step is read off directly.
        let mut seen = vec![goal];
        let mut pending = VecDeque::from([goal]);
        while let Some((x, z)) = pending.pop_front() {
            for next in [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)] {
                if next == from {
                    return (x, z);
                }
                if open(at(next.0, next.1)) && !seen.contains(&next) {
                    seen.push(next);
                    pending.push_back(next);
                }
            }
        }
        goal
    }

    /// What a robot would press: shoot what it sees, or else walk to what is left.
    fn robot(&mut self) -> Controls {
        let tree = &self.stage.tree;
        let here = tree.global_position3(self.player);
        let yaw = tree.transform3(self.player).map_or(0.0, |t| t.rotation().y);
        let pitch = tree.transform3(self.camera).map_or(0.0, |t| t.rotation().x);
        let eye = tree.global_position3(self.camera);
        let mut enemies: Vec<(NodeId, DVec3)> = tree
            .group("enemies")
            .into_iter()
            .map(|id| (id, tree.global_position3(id)))
            .collect();
        enemies.sort_by(|a, b| a.1.distance(here).total_cmp(&b.1.distance(here)));
        let mut controls = Controls::default();
        // At most this much turn per step.
        let steer = |wanted: f64, now: f64| turn(now, wanted).clamp(-0.08, 0.08);
        for &(enemy, at) in &enemies {
            let gap = at - eye;
            let seen = self
                .stage
                .space
                .raycast_3d(
                    &self.stage.tree,
                    eye,
                    gap,
                    6.5,
                    WORLD | ENEMY,
                    Some(self.player),
                )
                .is_some_and(|hit| hit.node == Some(enemy));
            if !seen {
                continue;
            }
            let wanted = yaw_of(gap);
            controls.yaw = steer(wanted, yaw);
            controls.pitch = steer(libm::atan2(gap.y, gap.x.hypot(gap.z)), pitch);
            controls.fire = turn(yaw, wanted).abs() < 0.05;
            if gap.length() < 2.5 {
                controls.ahead = -1.0;
            }
            return controls;
        }
        let goal = match enemies.first() {
            Some(&(_, at)) => cell_of(at),
            None => cells()
                .find(|c| c.2 == b'X')
                .map_or((1, 1), |(x, z, _)| (x, z)),
        };
        let from = cell_of(here);
        let next = Self::path(from, goal);
        let target = middle(next.0, next.1, here.y);
        let wanted = yaw_of(target - here);
        controls.yaw = steer(wanted, yaw);
        controls.pitch = steer(0.0, pitch);
        // Turn first, then walk.
        if turn(yaw, wanted).abs() < 0.5 {
            controls.ahead = 1.0;
        }
        controls
    }

    /// Cells the mouse moved since the last step.
    fn mouse_moved(&mut self, input: &Input) -> (f64, f64) {
        let mouse = input.mouse();
        // Before the first mouse event the position is zero, not a place the pointer was at.
        if mouse.x <= 0.0 {
            return (0.0, 0.0);
        }
        let now = (mouse.col, mouse.row);
        let last = self.pointer.replace(now).unwrap_or(now);
        (
            f64::from(now.0) - f64::from(last.0),
            f64::from(now.1) - f64::from(last.1),
        )
    }

    fn step(&mut self, input: &Input, dt: f64) {
        let controls = if self.headless {
            self.robot()
        } else {
            let (dx, dy) = self.mouse_moved(input);
            let axis = |low: &str, high: &str| f64::from(input.axis(low, high));
            let shoot = [Key::Char('f'), Key::Enter];
            Controls {
                ahead: (axis("s", "w") + axis("down", "up")).clamp(-1.0, 1.0),
                aside: axis("a", "d"),
                // A cell is twice as tall as wide.
                yaw: -dx * 0.05 - axis("left", "right") * 2.4 * dt,
                pitch: -dy * 0.08,
                jump: input.action_down("jump"),
                fire: shoot.iter().any(|&k| input.key_down(k))
                    || input.mouse().down(MouseButton::Left),
            }
        };
        {
            let mut state = self.state.borrow_mut();
            state.controls = controls;
            state.flash -= dt;
            state.pain -= dt;
        }
        self.stage.step(input, dt);
    }

    fn hud(&self, screen: &mut Screen) {
        let state = self.state.borrow();
        let (w, h) = (screen.width() as i32, screen.height() as i32);
        let canvas = &mut screen.canvas;
        // The gun, and its flash.
        let (x, size) = (w / 2 + w / 12, h / 5);
        if state.flash > 0.0 {
            canvas.circfill(
                x,
                h - size - 2,
                (size / 3).max(1) as u32,
                Rgba::rgb(255, 232, 120),
            );
        }
        // A hand, the body of the gun and its barrel, light enough to show against dark walls.
        let (hand, metal, shine) = (
            Rgba::rgb(214, 156, 112),
            Rgba::rgb(128, 136, 156),
            Rgba::rgb(198, 206, 224),
        );
        let part = |v: i32| v.max(1) as u32;
        canvas.trifill(x - size / 2, h, x, h - size / 2, x + size / 2, h, hand);
        canvas.rectfill(
            x - size / 6,
            h - size,
            part(size / 3),
            part(size * 2 / 3),
            metal,
        );
        canvas.rectfill(
            x - size / 6,
            h - size,
            part(size / 9),
            part(size * 2 / 3),
            shine,
        );
        canvas.rectfill(
            x - size / 4,
            h - size / 2,
            part(size / 2),
            part(size / 8),
            metal,
        );
        if state.pain > 0.0 {
            for inset in 0..3 {
                let size = ((w - 2 * inset).max(0) as u32, (h - 2 * inset).max(0) as u32);
                canvas.rect(inset, inset, size.0, size.1, Rgba::rgb(220, 30, 30));
            }
        }
        let style = Style {
            fg: Color::Rgb(255, 255, 255),
            bg: Color::Rgb(16, 16, 28),
            ..Style::default()
        };
        screen.text(
            screen.cols() / 2,
            screen.rows() / 2,
            "+",
            Style {
                fg: Color::Rgb(255, 255, 255),
                ..Style::default()
            },
        );
        let top = format!(
            " health {}  ammo {}  enemies {} · beat them, then find the way out ",
            state.health.max(0),
            state.ammo,
            state.enemies
        );
        screen.text(1, 0, top, style);
        screen.text(
            1,
            screen.rows().saturating_sub(1),
            " WASD walk · mouse or arrows look · space jump · F shoot · R again · Q quit ",
            style,
        );
        let message = if state.won {
            Some(" YOU GOT OUT!  R to play again ")
        } else if state.health <= 0 {
            Some(" YOU FELL  R to try again ")
        } else if state.door_open {
            Some(" The door is open: find the way out ")
        } else {
            None
        };
        if let Some(message) = message {
            let col = screen.cols().saturating_sub(message.len() as u16) / 2;
            screen.text(col, screen.rows() / 4, message, style);
        }
    }
}

impl Game for Arena {
    fn start(&mut self, input: &mut Input) {
        // "space" is a key name, so the binding cannot fail.
        let _ = input.bind("jump", &["space"]);
    }

    fn update(&mut self, input: &Input, dt: f32) -> Control {
        if input.key_pressed(Key::Char('q')) || input.key_pressed(Key::Esc) {
            return Control::Quit;
        }
        if input.key_pressed(Key::Char('r')) {
            *self = Self::new(self.mode, self.headless);
        }
        for (key, mode) in ('1'..).zip(Mode::ALL) {
            if input.key_pressed(Key::Char(key)) {
                self.mode = mode;
            }
        }
        if !self.headless {
            self.step(input, f64::from(dt));
        }
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, input: &Input) {
        screen.set_mode(self.mode);
        // A headless run plays one step per frame, so that it is the same every time.
        if self.headless {
            self.step(input, 1.0 / 60.0);
        }
        self.stage.draw(screen);
        self.hud(screen);
    }
}

struct Args {
    options: GameOptions,
    headless: bool,
    snapshot: Option<PathBuf>,
}

fn read_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        options: GameOptions::default(),
        headless: false,
        snapshot: None,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--headless" => out.headless = true,
            "--snapshot" => {
                out.snapshot = Some(PathBuf::from(value()?));
                out.headless = true;
            }
            "--mode" => {
                let name = value()?;
                out.options.mode =
                    Mode::from_name(&name).ok_or_else(|| format!("unknown mode: {name}"))?;
            }
            "--frames" => {
                let frames = value()?.parse().map_err(|_| "--frames needs a number")?;
                out.options.max_frames = Some(frames);
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if out.headless {
        out.options.fps = 0;
        out.options.max_frames.get_or_insert(120);
    }
    Ok(out)
}

fn play(args: &Args) -> io::Result<()> {
    let mut game = Arena::new(args.options.mode, args.headless);
    if !args.headless {
        let mut backend = CrosstermBackend::enter()?;
        run_game(&mut backend, &mut game, args.options)?;
        return Ok(());
    }
    let mut backend = HeadlessBackend::new(HEADLESS.0, HEADLESS.1);
    let stats = run_game(&mut backend, &mut game, args.options)?;
    let state = game.state.borrow();
    println!(
        "Frames: {}, calculation per frame: {:.2} ms, {} nodes",
        stats.frames,
        stats.avg_cpu_ms,
        game.stage.tree.len()
    );
    let at = game.stage.tree.global_position3(game.player);
    println!(
        "Robot at {:.1}, {:.1}, health {}, shots {}, hits {}, enemies left {}, won: {}",
        at.x, at.z, state.health, state.shots, state.hits, state.enemies, state.won
    );
    if let Some(path) = &args.snapshot {
        let picture = te_gfx::raster::render(backend.screen());
        te_gfx::io::save_png(&picture, path).map_err(io::Error::other)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = match read_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = logging::init_file(Path::new("logs/tern.log")) {
        eprintln!("warning: no event log: {e}");
    }
    match play(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 60.0;

    /// A game driven by hand: no robot, and no enemies in the way.
    fn empty() -> Arena {
        let mut game = Arena::new(Mode::Half, false);
        for enemy in game.stage.tree.group("enemies") {
            game.stage.tree.queue_free(enemy);
        }
        game.stage.step(&Input::new(), DT);
        game
    }

    /// Walks east from the middle of a square for some steps.
    fn walk_east(game: &mut Arena, cx: i32, cz: i32, steps: u32) -> DVec3 {
        move_to(&mut game.stage, game.player, middle(cx, cz, 0.86));
        if let Some(t) = game.stage.tree.transform3_mut(game.player) {
            t.set_rotation(DVec3::new(0.0, -PI / 2.0, 0.0));
        }
        for _ in 0..steps {
            game.state.borrow_mut().controls = Controls {
                ahead: 1.0,
                ..Controls::default()
            };
            game.stage.step(&Input::new(), DT);
        }
        game.stage.tree.global_position3(game.player)
    }

    #[test]
    fn every_row_of_the_level_is_as_wide() {
        assert!(LEVEL.iter().all(|row| row.len() == LEVEL[0].len()));
    }

    #[test]
    fn the_stairs_and_the_ramp_lead_up_to_the_platform() {
        for row in [6, 7] {
            let mut game = empty();
            let at = walk_east(&mut game, 8, row, 60);
            assert!(at.x > 20.0, "row {row}: {at}");
            assert!((at.y - (0.85 + RAISE)).abs() < 0.02, "row {row}: {at}");
        }
    }

    #[test]
    fn walls_crates_and_the_shut_door_stop_the_player() {
        let mut game = empty();
        // The crate of the second room is 1 m wide in the middle of its square.
        let at = walk_east(&mut game, 7, 4, 120);
        assert!((at.x - (18.5 - 0.35)).abs() < 0.01, "{at}");
        let at = walk_east(&mut game, 8, 10, 120);
        assert!((at.x - (22.0 - 0.35)).abs() < 0.01, "{at}");
        assert!(!game.state.borrow().won);
    }

    #[test]
    fn an_enemy_that_sees_the_player_comes_and_strikes() {
        let mut game = Arena::new(Mode::Half, false);
        move_to(&mut game.stage, game.player, middle(9, 3, 0.86));
        for _ in 0..300 {
            game.stage.step(&Input::new(), DT);
        }
        assert!(game.state.borrow().health < 100);
    }

    #[test]
    fn the_robot_beats_the_enemies_and_gets_out() {
        let mut game = Arena::new(Mode::Half, true);
        let input = Input::new();
        let mut steps = 0;
        while !game.state.borrow().over() && steps < 60 * 120 {
            game.step(&input, DT);
            steps += 1;
            if steps % 120 == 0 {
                let at = game.stage.tree.global_position3(game.player);
                println!("{steps}: {at:?} {:?}", game.state.borrow());
            }
        }
        let state = game.state.borrow();
        assert!(state.won, "{state:?}");
        assert_eq!(state.enemies, 0);
        assert!(state.hits >= 9, "{state:?}");
    }

    /// The keys and the mouse of a player, through the same input as in a terminal.
    #[test]
    fn the_keys_and_the_mouse_walk_look_jump_and_shoot() {
        use std::time::Instant;
        use te_term::{Event, KeyEvent, MouseEvent, MouseKind};

        let mut game = empty();
        let mut input = Input::new();
        game.start(&mut input);
        let run = |game: &mut Arena, input: &mut Input, steps: u32| {
            for _ in 0..steps {
                game.step(input, DT);
                input.advance();
            }
        };
        run(&mut game, &mut input, 30);
        let from = game.stage.tree.global_position3(game.player);
        for key in [Key::Char('w'), Key::Char(' '), Key::Char('f')] {
            input.handle(&Event::Key(KeyEvent::press(key)), Instant::now());
        }
        run(&mut game, &mut input, 10);
        let to = game.stage.tree.global_position3(game.player);
        assert!(to.x > from.x + 0.3, "{from} {to}");
        assert!(to.y > from.y + 0.3, "{from} {to}");
        assert!(game.state.borrow().shots > 0);
        let angles = |game: &Arena| {
            let yaw = game
                .stage
                .tree
                .transform3(game.player)
                .unwrap()
                .rotation()
                .y;
            let pitch = game
                .stage
                .tree
                .transform3(game.camera)
                .unwrap()
                .rotation()
                .x;
            (yaw, pitch)
        };
        let before = angles(&game);
        for (col, row) in [(40, 10), (30, 8)] {
            let moved = MouseEvent {
                col,
                row,
                kind: MouseKind::Moved,
            };
            input.handle(&Event::Mouse(moved), Instant::now());
            run(&mut game, &mut input, 1);
        }
        let after = angles(&game);
        // Left is a larger yaw, up is a larger pitch.
        assert!(
            after.0 > before.0 + 0.3 && after.1 > before.1 + 0.1,
            "{after:?}"
        );
    }

    #[test]
    fn the_screen_says_what_the_game_asks_for() {
        let mut backend = HeadlessBackend::new(80, 24);
        let options = GameOptions {
            max_frames: Some(2),
            ..GameOptions::default()
        };
        run_game(&mut backend, &mut Arena::new(Mode::Half, true), options).expect("it runs");
        let row: String = backend.screen().cells()[80 * 0..][..80]
            .iter()
            .map(|c| c.ch)
            .collect();
        assert!(row.contains("then find the way out"), "{row:?}");
    }
}
