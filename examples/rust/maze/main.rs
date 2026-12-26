//! Example: a maze drawn with the raycaster. Collect the orbs and find the way out. Each maze
//! and every texture are made in code.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example maze -- [--seed N] [--mode NAME] [--headless]
//!       [--frames N] [--seconds S] [--snapshot FILE.png] [--at X,Z,YAW] [--size COLSxROWS]
//!
//! W A S D or the up and down arrows walk, the mouse or the left and right arrows look around,
//! P walks to the exit on its own, M hides the map, N makes a new maze, 1 to 8 change the drawing
//! mode (8: real pixels), F3 shows frame times, Q quits. `--headless` uses no terminal and walks on
//! its own; `--snapshot` implies it and saves the last frame as a picture. `--at` uses no terminal
//! either: instead of walking, it stands at that place of the maze, looking that way (yaw in
//! radians: 0 is north, positive turns left). `--size` sets the size of the screen of these runs.

use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use te_3d::{
    Billboard, Camera3D, Environment, Fog, GridMap, Paint, Raycaster, Scene, Sky, Texture, Vec2,
    Vec3, Wrap,
};
use te_core::logging;
use te_gfx::encode::Mode;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{Control, Game, GameOptions, Input, Screen, run_game};
use te_term::{Color, CrosstermBackend, HeadlessBackend, Key, RunStats, Style};

const USAGE: &str = "Usage: maze [--seed N] [--mode NAME] [--headless] [--frames N] [--seconds S] [--snapshot FILE.png] \
    [--at X,Z,YAW] [--size COLSxROWS]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (120, 40);
/// Rooms along each side. The map has a wall around every room, so it is twice as wide plus one.
const ROOMS: i32 = 9;
const SIDE: i32 = ROOMS * 2 + 1;
/// How close the walker gets to walls.
const RADIUS: f32 = 0.2;
/// Walking speed, in cells per second.
const SPEED: f32 = 2.2;
/// Wall number of the way out.
const DOOR: u8 = 4;
const NEIGHBORS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

/// A xorshift generator: the same seed gives the same maze.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// Carves a maze in which there is exactly one way between any two places.
fn carve(seed: u64) -> GridMap {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut map = GridMap::new(SIDE as u32, SIDE as u32);
    for z in 0..SIDE {
        for x in 0..SIDE {
            // Patches of three kinds of wall.
            let kind = ((x / 5) * 7 + (z / 5) * 11) % 3 + 1;
            map.set(x, z, kind as u8);
        }
    }
    let mut path = vec![(1, 1)];
    map.set(1, 1, 0);
    while let Some(&(x, z)) = path.last() {
        let next: Vec<_> = NEIGHBORS
            .iter()
            .map(|&(dx, dz)| (dx, dz, x + dx * 2, z + dz * 2))
            .filter(|&(_, _, nx, nz)| {
                (1..SIDE).contains(&nx) && (1..SIDE).contains(&nz) && map.get(nx, nz) != 0
            })
            .collect();
        if next.is_empty() {
            path.pop();
            continue;
        }
        let (dx, dz, nx, nz) = next[random.below(next.len())];
        map.set(x + dx, z + dz, 0);
        map.set(nx, nz, 0);
        path.push((nx, nz));
    }
    map
}

/// Steps from every open cell to `goal`; `u32::MAX` in walls.
fn distances(map: &GridMap, goal: (i32, i32)) -> Vec<u32> {
    let mut out = vec![u32::MAX; (SIDE * SIDE) as usize];
    out[(goal.1 * SIDE + goal.0) as usize] = 0;
    let mut queue = VecDeque::from([goal]);
    while let Some((x, z)) = queue.pop_front() {
        let here = out[(z * SIDE + x) as usize];
        for (dx, dz) in NEIGHBORS {
            let (nx, nz) = (x + dx, z + dz);
            if map.get(nx, nz) == 0 && out[(nz * SIDE + nx) as usize] == u32::MAX {
                out[(nz * SIDE + nx) as usize] = here + 1;
                queue.push_back((nx, nz));
            }
        }
    }
    out
}

struct Maze {
    scene: Scene,
    raycaster: Raycaster,
    mode: Mode,
    seed: u64,
    map: GridMap,
    exit: (i32, i32),
    /// Steps from each cell to the exit, to walk there on its own.
    to_exit: Vec<u32>,
    /// Centers of the cells of the orbs still to be collected, and how many there were.
    orbs: Vec<Vec2>,
    orb_count: usize,
    position: Vec2,
    yaw: f32,
    pitch: f32,
    time: f32,
    finished: Option<f32>,
    /// The cell being walked to when walking on its own.
    autopilot: Option<(i32, i32)>,
    show_map: bool,
    /// Cell where the mouse was in the last step.
    pointer: Option<(u16, u16)>,
    orb_texture: Arc<Texture>,
    exit_texture: Arc<Texture>,
}

impl Maze {
    fn new(mode: Mode, seed: u64) -> Self {
        let mut scene = Scene::new(Camera3D::default());
        scene.camera.fov = 62f32.to_radians();
        scene.camera.near = 0.05;
        let night = Rgba::rgb(20, 16, 36);
        scene.environment = Environment {
            sky: Sky::Gradient {
                top: Rgba::rgb(6, 8, 24),
                horizon: Rgba::rgb(104, 62, 108),
                bottom: night,
            },
            fog: Some(Fog::linear(night, 2.0, 13.0)),
            ambient: Rgba::WHITE,
        };
        let paint = |texture: Texture| Paint::Texture(Arc::new(texture.mipmapped()));
        let mut raycaster = Raycaster::new();
        raycaster.walls = vec![
            paint(brick_texture()),
            paint(stone_texture()),
            paint(moss_texture()),
            paint(door_texture()),
        ];
        raycaster.floor = paint(floor_texture());
        raycaster.ceiling = None;

        let mut maze = Self {
            scene,
            raycaster,
            mode,
            seed,
            map: GridMap::new(1, 1),
            exit: (1, 1),
            to_exit: Vec::new(),
            orbs: Vec::new(),
            orb_count: 0,
            position: Vec2::splat(1.5),
            yaw: 0.0,
            pitch: 0.0,
            time: 0.0,
            finished: None,
            autopilot: None,
            show_map: true,
            pointer: None,
            orb_texture: Arc::new(orb_texture()),
            exit_texture: Arc::new(Texture::text("EXIT", Rgba::rgb(255, 250, 180))),
        };
        maze.build();
        maze
    }

    /// Makes the maze of the current seed and puts the walker at its start.
    fn build(&mut self) {
        let mut map = carve(self.seed);
        // The way out is as far from the start as it can be.
        let from_start = distances(&map, (1, 1));
        let far = (0..SIDE * SIDE)
            .filter(|&i| from_start[i as usize] != u32::MAX)
            .max_by_key(|&i| from_start[i as usize])
            .unwrap_or(SIDE + 1);
        self.exit = (far % SIDE, far / SIDE);
        self.to_exit = distances(&map, self.exit);
        // A door on the wall across from where one arrives.
        let open = |x: i32, z: i32| map.get(x, z) == 0;
        let (x, z) = self.exit;
        if let Some(&(dx, dz)) = NEIGHBORS.iter().find(|&&(dx, dz)| open(x - dx, z - dz)) {
            map.set(x + dx, z + dz, DOOR);
        }

        // Orbs in dead ends.
        let mut random = Random(self.seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
        let mut ends = Vec::new();
        for z in (1..SIDE).step_by(2) {
            for x in (1..SIDE).step_by(2) {
                let ways = NEIGHBORS
                    .iter()
                    .filter(|&&(dx, dz)| map.get(x + dx, z + dz) == 0)
                    .count();
                if ways == 1 && (x, z) != (1, 1) && (x, z) != self.exit {
                    ends.push(Vec2::new(x as f32 + 0.5, z as f32 + 0.5));
                }
            }
        }
        while ends.len() > 6 {
            ends.swap_remove(random.below(ends.len()));
        }
        self.orb_count = ends.len();
        self.orbs = ends;

        self.map = map;
        self.position = Vec2::splat(1.5);
        let first = self.next_cell((1, 1));
        self.yaw = heading(Vec2::new(first.0 as f32 - 1.0, first.1 as f32 - 1.0));
        self.pitch = 0.0;
        self.time = 0.0;
        self.finished = None;
        self.autopilot = None;
        self.look();
    }

    /// The cell that follows `from` on the way to the exit.
    fn next_cell(&self, from: (i32, i32)) -> (i32, i32) {
        let steps = |(x, z): (i32, i32)| self.to_exit[(z * SIDE + x) as usize];
        NEIGHBORS
            .iter()
            .map(|&(dx, dz)| (from.0 + dx, from.1 + dz))
            .filter(|&(x, z)| (0..SIDE).contains(&x) && (0..SIDE).contains(&z))
            .find(|&cell| steps(cell) < steps(from))
            .unwrap_or(from)
    }

    /// Stands at `place`, looking `yaw`. No walls there, and not outside the maze.
    fn stand(&mut self, place: Vec2, yaw: f32) -> Result<(), String> {
        let inside = |v: f32| (0.0..SIDE as f32).contains(&v);
        if !inside(place.x) || !inside(place.y) || self.map.get(place.x as i32, place.y as i32) != 0
        {
            return Err(format!("--at {},{} is not on the floor", place.x, place.y));
        }
        (self.position, self.yaw) = (place, yaw);
        self.look();
        Ok(())
    }

    fn cell(&self) -> (i32, i32) {
        (self.position.x as i32, self.position.y as i32)
    }

    /// Puts the camera on the walker, and the orbs and the sign where they are now.
    fn look(&mut self) {
        let camera = &mut self.scene.camera;
        camera.position = Vec3::new(self.position.x, 0.5, self.position.y);
        camera.rotation = Vec3::new(self.pitch, self.yaw, 0.0);
        self.scene.billboards.clear();
        for orb in &self.orbs {
            let height = 0.4 + (self.time * 3.0 + orb.x + orb.y).sin() * 0.05;
            self.scene.billboards.push(Billboard::new(
                Vec3::new(orb.x, height, orb.y),
                Vec2::splat(0.26),
                self.orb_texture.clone(),
            ));
        }
        self.scene.billboards.push(Billboard::new(
            Vec3::new(self.exit.0 as f32 + 0.5, 0.72, self.exit.1 as f32 + 0.5),
            Vec2::new(0.56, 0.16),
            self.exit_texture.clone(),
        ));
    }

    /// Cells the mouse moved since the last step.
    fn mouse_moved(&mut self, input: &Input) -> (f32, f32) {
        let mouse = input.mouse();
        // Before the first mouse event the position is zero, not a place the pointer was at.
        if mouse.x <= 0.0 {
            return (0.0, 0.0);
        }
        let now = (mouse.col, mouse.row);
        let last = self.pointer.replace(now).unwrap_or(now);
        (
            f32::from(now.0) - f32::from(last.0),
            f32::from(now.1) - f32::from(last.1),
        )
    }

    fn go(&mut self, movement: Vec2) {
        let from = Vec3::new(self.position.x, 0.0, self.position.y);
        let to = self
            .map
            .slide(from, Vec3::new(movement.x, 0.0, movement.y), RADIUS);
        self.position = Vec2::new(to.x, to.z);
    }

    /// One step of walking to the exit: turn towards the next cell, then go.
    fn follow(&mut self, mut target: (i32, i32), dt: f32) {
        let center = |(x, z): (i32, i32)| Vec2::new(x as f32 + 0.5, z as f32 + 0.5);
        if self.position.distance(center(target)) < 0.05 {
            target = self.next_cell(target);
        }
        self.autopilot = Some(target);
        let to = center(target) - self.position;
        if to.length() < 0.01 {
            return;
        }
        let turn = (heading(to) - self.yaw + PI).rem_euclid(TAU) - PI;
        let most = 5.0 * dt;
        self.yaw += turn.clamp(-most, most);
        if turn.abs() < 0.2 {
            self.go(to.clamp_length_max(SPEED * dt));
        }
    }
}

/// The yaw of a camera that looks along `direction` on the ground.
fn heading(direction: Vec2) -> f32 {
    (-direction.x).atan2(-direction.y)
}

impl Game for Maze {
    fn update(&mut self, input: &Input, dt: f32) -> Control {
        if input.key_pressed(Key::Char('q')) || input.key_pressed(Key::Esc) {
            return Control::Quit;
        }
        for (key, mode) in ('1'..).zip(Mode::ALL.into_iter().chain([Mode::Pixel])) {
            if input.key_pressed(Key::Char(key)) {
                self.mode = mode;
            }
        }
        if input.key_pressed(Key::Char('m')) {
            self.show_map = !self.show_map;
        }
        if input.key_pressed(Key::Char('n')) {
            self.seed = self.seed.wrapping_add(1);
            self.build();
        }
        if input.key_pressed(Key::Char('p')) {
            self.autopilot = match self.autopilot {
                Some(_) => None,
                None => Some(self.cell()),
            };
        }
        if self.finished.is_none() {
            self.time += dt;
        }

        let (dx, dy) = self.mouse_moved(input);
        // A cell of the screen is twice as tall as wide.
        self.yaw -= dx * 0.05 + input.axis("left", "right") * 2.4 * dt;
        self.pitch = (self.pitch - dy * 0.06).clamp(-0.6, 0.6);

        let ahead = (input.axis("s", "w") + input.axis("down", "up")).clamp(-1.0, 1.0);
        let aside = input.axis("a", "d");
        if ahead != 0.0 || aside != 0.0 {
            // The keys take over.
            self.autopilot = None;
            let (sin, cos) = self.yaw.sin_cos();
            let movement = Vec2::new(-sin, -cos) * ahead + Vec2::new(cos, -sin) * aside;
            self.go(movement.clamp_length_max(1.0) * SPEED * dt);
        } else if let Some(target) = self.autopilot {
            self.follow(target, dt);
        }

        let position = self.position;
        self.orbs.retain(|orb| orb.distance(position) > 0.4);
        if self.finished.is_none() && self.cell() == self.exit {
            self.finished = Some(self.time);
            self.autopilot = None;
        }
        self.look();
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, _input: &Input) {
        screen.set_mode(self.mode);
        let aspect = screen.pixel_aspect();
        screen.canvas.cls(Rgba::BLACK);
        self.raycaster
            .render(&self.map, &self.scene, &mut screen.canvas, aspect);
        if self.show_map {
            self.draw_map(&mut screen.canvas, aspect);
        }

        let style = Style {
            fg: Color::Rgb(255, 255, 255),
            ..Style::default()
        };
        const KEYS: &str =
            "WASD walk · mouse or side arrows look · P autopilot · M map · N new maze · Q quit";
        const FEW_KEYS: &str =
            "WASD walk · arrows look · P autopilot · M map · N new maze · Q quit";
        // What would be cut off at the right edge is how to quit.
        let keys = if usize::from(screen.cols()) > KEYS.chars().count() {
            KEYS
        } else {
            FEW_KEYS
        };
        screen.text(1, 0, keys, style);
        let row = screen.rows().saturating_sub(1);
        let status = format!(
            "Find the EXIT · orbs {}/{} · {:.0} s · {} mode",
            self.orb_count - self.orbs.len(),
            self.orb_count,
            self.finished.unwrap_or(self.time),
            screen.mode().name()
        );
        screen.text(1, row, status, style);
        if let Some(time) = self.finished {
            let text = format!(" You found the way out in {time:.0} s. N: another maze ");
            let col = screen.cols().saturating_sub(text.chars().count() as u16) / 2;
            let banner = Style {
                fg: Color::Rgb(20, 20, 20),
                bg: Color::Rgb(255, 214, 90),
                ..Style::default()
            };
            screen.text(col, screen.rows() / 2, text, banner);
        }
    }
}

impl Maze {
    /// The maze seen from above, in the top right corner.
    fn draw_map(&self, canvas: &mut Framebuffer, pixel_aspect: f32) {
        // A third of the height of the picture, with squares that look square.
        let tall = (canvas.height() / 3 / SIDE as u32).max(1);
        let wide = ((tall as f32 / pixel_aspect).round() as u32).max(1);
        let left = canvas.width() as i32 - (wide as i32 * SIDE) - wide as i32;
        // Below the line of text.
        let top = (canvas.height() / 12) as i32;
        let mut square = |x: i32, z: i32, color: Rgba| {
            canvas.rectfill(
                left + x * wide as i32,
                top + z * tall as i32,
                wide,
                tall,
                color,
            );
        };
        for z in 0..SIDE {
            for x in 0..SIDE {
                let color = match self.map.get(x, z) {
                    0 => Rgba::rgb(28, 24, 40),
                    DOOR => Rgba::rgb(90, 230, 120),
                    _ => Rgba::rgb(150, 140, 170),
                };
                square(x, z, color);
            }
        }
        for orb in &self.orbs {
            square(orb.x as i32, orb.y as i32, Rgba::rgb(80, 220, 255));
        }
        let (x, z) = self.cell();
        let (sin, cos) = self.yaw.sin_cos();
        let ahead = (x - sin.round() as i32, z - cos.round() as i32);
        square(ahead.0, ahead.1, Rgba::rgb(190, 110, 40));
        square(x, z, Rgba::rgb(255, 190, 60));
    }
}

/// A small random number for each pixel of a texture, the same every time.
fn speckle(x: u32, y: u32, spread: u32) -> i32 {
    let mut n = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) % (spread * 2 + 1)) as i32 - spread as i32
}

/// A picture of `side` × `side` pixels, each one the color that `pixel` gives.
fn paint(side: u32, pixel: impl Fn(u32, u32) -> Rgba) -> Texture {
    let mut image = Framebuffer::new(side, side);
    for y in 0..side {
        for x in 0..side {
            image.pset(x as i32, y as i32, pixel(x, y));
        }
    }
    Texture::new(&image)
}

fn rgb(r: i32, g: i32, b: i32) -> Rgba {
    let fit = |c: i32| c.clamp(0, 255) as u8;
    Rgba::rgb(fit(r), fit(g), fit(b))
}

fn brick_texture() -> Texture {
    paint(64, |x, y| {
        let row = y / 16;
        let shifted = (x + row % 2 * 16) % 64;
        let n = speckle(x, y, 10);
        if y % 16 < 2 || shifted % 32 < 2 {
            rgb(160 + n, 150 + n, 140 + n)
        } else {
            let tone = speckle(shifted / 32, row, 18);
            rgb(178 + tone + n, 72 + tone / 2 + n, 56 + n)
        }
    })
}

fn stone_texture() -> Texture {
    paint(64, |x, y| {
        let row = y / 21;
        let shifted = x + row * 13;
        let n = speckle(x, y, 12);
        if y % 21 < 2 || shifted % 26 < 2 {
            rgb(62, 62, 72)
        } else {
            let tone = 138 + speckle(shifted / 26, row, 24) + n;
            rgb(tone, tone, tone + 12)
        }
    })
}

/// The stone wall with patches of moss that grow from the floor.
fn moss_texture() -> Texture {
    paint(64, |x, y| {
        let row = y / 21;
        let shifted = x + row * 13;
        let n = speckle(x, y, 12);
        let reach = 26 + speckle(x / 6, 3, 14);
        if (y as i32) > 64 - reach + speckle(x / 2, y / 2, 6) {
            rgb(58 + n, 128 + n * 2, 52 + n)
        } else if y % 21 < 2 || shifted % 26 < 2 {
            rgb(48, 54, 48)
        } else {
            let tone = 122 + speckle(shifted / 26, row, 20) + n;
            rgb(tone - 8, tone + 4, tone - 8)
        }
    })
}

fn door_texture() -> Texture {
    paint(64, |x, y| {
        let n = speckle(x, y, 8);
        let inside = (10..54).contains(&x) && y >= 10;
        if !inside {
            rgb(214 + n, 176 + n, 80 + n)
        } else if (41..47).contains(&x) && (34..40).contains(&y) {
            rgb(255, 226, 120)
        } else {
            let plank = if x % 11 < 1 { -40 } else { 0 };
            rgb(40 + n + plank / 2, 150 + n + plank, 88 + n + plank)
        }
    })
}

fn floor_texture() -> Texture {
    paint(32, |x, y| {
        let n = speckle(x, y, 8);
        if x % 16 < 1 || y % 16 < 1 {
            rgb(44, 40, 44)
        } else {
            rgb(96 + n, 84 + n, 72 + n)
        }
    })
}

/// A glowing ball on a transparent ground.
fn orb_texture() -> Texture {
    let texture = paint(32, |x, y| {
        let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
        let far = (dx * dx + dy * dy).sqrt() / 15.5;
        if far > 1.0 {
            Rgba::TRANSPARENT
        } else if far > 0.6 {
            let fade = ((1.0 - far) / 0.4 * 200.0) as u8;
            Rgba::new(60, 190, 255, fade)
        } else {
            let white = (1.0 - far / 0.6).max(0.0);
            let mix = |low: f32| (low + (255.0 - low) * white) as u8;
            Rgba::rgb(mix(70.0), mix(210.0), 255)
        }
    });
    texture.wrapped(Wrap::Clamp)
}

/// What the command line asks for.
struct Args {
    options: GameOptions,
    headless: bool,
    snapshot: Option<PathBuf>,
    seed: Option<u64>,
    /// Where `--at` stands, and which way it looks.
    at: Option<(Vec2, f32)>,
    /// Size of the virtual screen, in cells.
    size: (u16, u16),
}

fn read_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        options: GameOptions::default(),
        headless: false,
        snapshot: None,
        seed: None,
        at: None,
        size: HEADLESS,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--headless" => out.headless = true,
            "--snapshot" => {
                out.snapshot = Some(PathBuf::from(value()?));
                out.headless = true;
            }
            "--at" => {
                let numbers: Vec<f32> = value()?
                    .split(',')
                    .map(|n| n.parse().ok().filter(|n: &f32| n.is_finite()))
                    .collect::<Option<_>>()
                    .unwrap_or_default();
                let &[x, z, yaw] = numbers.as_slice() else {
                    return Err("--at needs X,Z,YAW".into());
                };
                out.at = Some((Vec2::new(x, z), yaw));
                out.headless = true;
            }
            "--size" => {
                let size = value()?;
                out.size = size
                    .split_once('x')
                    .and_then(|(c, r)| Some((c.parse().ok()?, r.parse().ok()?)))
                    .filter(|&(c, r): &(u16, u16)| {
                        (1..=1000).contains(&c) && (1..=1000).contains(&r)
                    })
                    .ok_or("--size needs COLSxROWS, each from 1 to 1000")?;
            }
            "--mode" => {
                let name = value()?;
                out.options.mode =
                    Mode::from_name(&name).ok_or_else(|| format!("unknown mode: {name}"))?;
            }
            "--seed" => out.seed = Some(value()?.parse().map_err(|_| "--seed needs a number")?),
            "--frames" => {
                let frames = value()?.parse().map_err(|_| "--frames needs a number")?;
                out.options.max_frames = Some(frames);
            }
            "--seconds" => {
                let seconds: f64 = value()?.parse().map_err(|_| "--seconds needs a number")?;
                out.options.max_duration = Duration::try_from_secs_f64(seconds.max(0.0)).ok();
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if out.headless && out.options.max_frames.is_none() && out.options.max_duration.is_none() {
        out.options.max_frames = Some(120);
    }
    Ok(out)
}

/// Runs the game on the terminal, or on a virtual screen that is then checked and saved.
fn play(game: &mut Maze, args: &Args) -> io::Result<RunStats> {
    if !args.headless {
        let mut backend = CrosstermBackend::enter()?;
        return run_game(&mut backend, game, args.options);
    }
    let mut backend = HeadlessBackend::new(args.size.0, args.size.1);
    match args.at {
        Some((place, yaw)) => game.stand(place, yaw).map_err(io::Error::other)?,
        // Nobody is there to play.
        None => game.autopilot = Some(game.cell()),
    }
    let stats = run_game(&mut backend, game, args.options)?;
    let mut looks: Vec<String> = backend
        .screen()
        .cells()
        .iter()
        .map(|cell| format!("{cell:?}"))
        .collect();
    looks.sort();
    looks.dedup();
    if looks.len() < 16 {
        return Err(io::Error::other("the picture is almost blank"));
    }
    if let Some(path) = &args.snapshot {
        let picture = te_gfx::raster::render(backend.screen());
        te_gfx::io::save_png(&picture, path).map_err(io::Error::other)?;
    }
    Ok(stats)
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
    // Headless runs are repeatable; a game is different each time.
    let seed = args.seed.unwrap_or_else(|| {
        if args.headless {
            1
        } else {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(7, |t| t.as_nanos() as u64)
        }
    });
    let mut game = Maze::new(args.options.mode, seed);
    match play(&mut game, &args) {
        Ok(stats) => {
            println!(
                "Frames: {}, average fps: {:.1}, calculation per frame: {:.2} ms",
                stats.frames, stats.avg_fps, stats.avg_cpu_ms
            );
            println!(
                "Position: {:.1}, {:.1}, orbs {}/{}",
                game.position.x,
                game.position.y,
                game.orb_count - game.orbs.len(),
                game.orb_count
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_room_of_a_maze_can_be_reached() {
        for seed in 0..50 {
            let map = carve(seed);
            let steps = distances(&map, (1, 1));
            for z in (1..SIDE).step_by(2) {
                for x in (1..SIDE).step_by(2) {
                    assert_ne!(steps[(z * SIDE + x) as usize], u32::MAX, "{seed}: {x} {z}");
                }
            }
        }
    }

    #[test]
    fn at_stands_still_at_a_place_of_the_floor() {
        let args = |text: &str| read_args(["--at", text].into_iter().map(String::from));
        let mut asked = args("1.25,1.5,1.5").unwrap();
        assert!(asked.headless);
        asked.options.max_frames = Some(30);
        let mut maze = Maze::new(Mode::Half, 3);
        play(&mut maze, &asked).unwrap();
        assert_eq!((maze.position, maze.yaw), (Vec2::new(1.25, 1.5), 1.5));

        for bad in [
            "1.5,1.5",
            "1.5,1.5,x",
            "1.5,1.5,inf",
            "1,2,3,4",
            "1.5,x,1.5,0",
        ] {
            assert!(args(bad).is_err(), "{bad}");
        }
        // In a wall, and outside the maze on each side.
        for (x, z) in [
            (0.5, 0.5),
            (-0.5, 1.5),
            (40.0, 1.5),
            (1.5, -0.5),
            (1.5, 40.0),
        ] {
            assert!(maze.stand(Vec2::new(x, z), 0.0).is_err(), "{x} {z}");
        }
    }

    #[test]
    fn size_sets_the_screen_of_a_run_without_a_terminal() {
        let args = |line: &str| read_args(line.split(' ').map(String::from));
        let file = std::env::temp_dir().join(format!("te-maze-size-{}.png", std::process::id()));
        let asked = args(&format!(
            "--size 90x30 --at 1.5,1.5,0 --frames 1 --snapshot {}",
            file.display()
        ))
        .unwrap();
        play(&mut Maze::new(Mode::Ascii, 3), &asked).unwrap();
        let picture = te_gfx::io::load(&file);
        let _ = std::fs::remove_file(&file);
        let picture = picture.unwrap();
        assert_eq!((picture.width(), picture.height()), (90 * 8, 30 * 16));

        for bad in ["--size 90", "--size 0x30", "--size 90x0", "--size 1001x30"] {
            assert!(args(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn walking_on_its_own_finds_the_exit() {
        for seed in 0..10 {
            let mut maze = Maze::new(Mode::Half, seed);
            maze.autopilot = Some(maze.cell());
            let input = Input::new();
            for _ in 0..60 * 120 {
                maze.update(&input, 1.0 / 60.0);
                if maze.finished.is_some() {
                    break;
                }
            }
            assert!(maze.finished.is_some(), "{seed}: {}", maze.position);
        }
    }

    #[test]
    fn how_to_quit_is_written_in_80_columns() {
        let mut backend = HeadlessBackend::new(80, 24);
        let options = GameOptions {
            max_frames: Some(2),
            ..GameOptions::default()
        };
        run_game(&mut backend, &mut Maze::new(Mode::Half, 1), options).expect("it runs");
        let top: String = backend.screen().cells()[..80]
            .iter()
            .map(|c| c.ch)
            .collect();
        assert!(top.contains("Q quit"), "{top:?}");
    }
}
