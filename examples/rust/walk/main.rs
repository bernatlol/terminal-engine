//! Example: a first-person walk through a small level drawn with triangles: brick walls,
//! pillars, lamps, fog and a few things that move. Level and textures are made in code.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example walk -- [--mode NAME] [--headless] [--frames N]
//!       [--seconds S] [--snapshot FILE.png] [--tour FOLDER] [--at X,Z,YAW] [--size COLSxROWS]
//!
//! W A S D or the up and down arrows walk, the mouse or the left and right arrows look around, V
//! looks level again, 1 to 8 change the drawing mode (8: real pixels), F3 shows frame times, Q quits.
//! `--headless` uses no terminal and walks forward on its own; `--snapshot` implies it and saves
//! the last frame as a picture. `--tour` uses no terminal either: it walks a fixed round that ends
//! where it starts, in equal steps of time, and saves every frame in a folder (the pictures of the
//! README are made with it). `--at` uses no terminal either: instead of walking, it stands at that
//! place of the level, looking that way (yaw in radians: 0 is north, positive turns left).
//! `--size` sets the size of the screen of these runs.

use std::f32::consts::TAU;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use te_3d::{
    Camera3D, Environment, Fog, GridMap, Light, Mat4, Material, Mesh, MeshInstance, Renderer,
    Scene, Shading, Sky, Texture, Vec2, Vec3,
};
use te_core::logging;
use te_gfx::encode::Mode;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{Control, Game, GameOptions, Input, Screen, run_game};
use te_term::{Color, CrosstermBackend, Event, HeadlessBackend, Key, KeyEvent, RunStats, Style};

const USAGE: &str = "Usage: walk [--mode NAME] [--headless] [--frames N] [--seconds S] \
    [--snapshot FILE.png] [--tour FOLDER] [--at X,Z,YAW] [--size COLSxROWS]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (120, 40);

/// The level seen from above, one character per square of the world. `#` wall, `o` pillar,
/// `c` floating crate, `S` sphere on a pedestal, `d` doorway with a lintel.
const LEVEL: [&str; 15] = [
    "#################",
    "#...#.......#...#",
    "#.c.#...S...#.c.#",
    "#...#.......#...#",
    "#...............#",
    "#...#.o...o.#...#",
    "#####.......#####",
    "#...#.o...o.#...#",
    "#.c...........c.#",
    "#...#.......#...#",
    "#####..ddd..#####",
    "#####.......#####",
    "#####.......#####",
    "#####.......#####",
    "#################",
];

/// Height of the walls, of the eyes and of the doorways.
const WALL: f32 = 2.6;
const EYE: f32 = 1.5;
const DOOR: f32 = 2.05;
/// How close the walker gets to things.
const RADIUS: f32 = 0.25;
/// Walking speed, in world units per second.
const SPEED: f32 = 3.0;

/// The round of `--tour`, between the pillars: at which second, where (x, z) and looking which way
/// (yaw). In between, the walker eases from one line to the next. The last line is the first again, so
/// the frames can be played in a circle. It steps in, looks towards the blue room, turns to the red
/// one and backs out, always looking past a pillar into the depth of the level. It starts and ends
/// just past the doorway, so that the lintel is never in view. It lasts three half-periods of the
/// floating sphere, so the sphere does not jump when the round starts over.
const TOUR: [(f32, f32, f32, f32); 8] = [
    (0.0, 8.5, 9.9, 0.0),
    (2.2, 8.5, 8.8, 0.0),
    (3.4, 8.2, 8.5, 0.9),
    (4.3, 7.9, 8.6, 1.05),
    (6.2, 9.2, 8.7, -0.7),
    (7.0, 9.4, 8.6, -0.9),
    (8.2, 8.5, 8.8, 0.0),
    (9.4, 8.5, 9.9, 0.0),
];
/// Frames of the tour in each second.
const TOUR_RATE: u32 = 12;

struct Walk {
    scene: Scene,
    renderer: Renderer,
    mode: Mode,
    /// The walls, for collisions.
    walls: GridMap,
    /// Round things that cannot be walked through: center on the ground and radius.
    obstacles: Vec<(Vec2, f32)>,
    /// The things that move: index in the scene and where they float.
    crates: Vec<(usize, Vec3)>,
    ball: Option<(usize, Vec3)>,
    position: Vec2,
    yaw: f32,
    pitch: f32,
    walked: f32,
    time: f32,
    /// Cell where the mouse was in the last step.
    pointer: Option<(u16, u16)>,
    triangles: u32,
}

/// Which side of a square of the level a wall faces.
#[derive(Clone, Copy)]
enum Side {
    East,
    West,
    South,
    North,
}

/// The upright face on one side of the square (`x`, `z`), from height `low` to `high`.
fn face(side: Side, x: f32, z: f32, low: f32, high: f32) -> Mesh {
    // The two lower corners, left one first as seen by someone facing the wall.
    let (left, right) = match side {
        Side::East => ((x + 1.0, z + 1.0), (x + 1.0, z)),
        Side::West => ((x, z), (x, z + 1.0)),
        Side::South => ((x, z + 1.0), (x + 1.0, z + 1.0)),
        Side::North => ((x + 1.0, z), (x, z)),
    };
    Mesh::quad(
        [
            Vec3::new(left.0, low, left.1),
            Vec3::new(right.0, low, right.1),
            Vec3::new(right.0, high, right.1),
            Vec3::new(left.0, high, left.1),
        ],
        Vec2::new(1.0, high - low),
    )
}

impl Walk {
    fn new(mode: Mode) -> Self {
        let at = |x: i32, z: i32| {
            usize::try_from(z)
                .ok()
                .and_then(|z| LEVEL.get(z))
                .and_then(|row| row.as_bytes().get(usize::try_from(x).ok()?))
                .copied()
                .unwrap_or(b'#')
        };
        let (width, depth) = (LEVEL[0].len() as f32, LEVEL.len() as f32);

        let mut scene = Scene::new(Camera3D::default());
        scene.camera.fov = 68f32.to_radians();
        scene.camera.near = 0.08;
        let haze = Rgba::rgb(96, 92, 128);
        scene.environment = Environment {
            sky: Sky::Gradient {
                top: Rgba::rgb(14, 20, 58),
                horizon: haze,
                bottom: haze,
            },
            fog: Some(Fog::linear(haze, 7.0, 24.0)),
            ambient: Rgba::rgb(78, 76, 92),
        };
        scene.lights.push(Light::Directional {
            direction: Vec3::new(-0.45, -1.0, -0.3),
            color: Rgba::rgb(190, 200, 255),
            energy: 0.45,
        });
        for (position, color, range) in [
            (Vec3::new(8.5, 2.3, 3.6), Rgba::rgb(255, 196, 120), 7.0),
            (Vec3::new(8.5, 2.3, 9.0), Rgba::rgb(255, 170, 90), 6.0),
            (Vec3::new(2.5, 2.2, 8.5), Rgba::rgb(90, 170, 255), 5.0),
            (Vec3::new(14.5, 2.2, 8.5), Rgba::rgb(255, 90, 90), 5.0),
        ] {
            scene.lights.push(Light::Point {
                position,
                color,
                energy: 1.1,
                range,
            });
        }

        let textured = |texture: Texture| {
            Material::textured(Arc::new(texture.mipmapped())).with_shading(Shading::Phong)
        };
        let mut bricks = Mesh::default();
        let mut walls = GridMap::new(width as u32, depth as u32);
        let mut obstacles = Vec::new();
        let mut crates = Vec::new();
        let mut ball = None;
        let pillar = Arc::new(Mesh::cylinder(0.3, WALL));
        let pillar_material = textured(stone_texture());
        let box_mesh = Arc::new(Mesh::cube(0.6));
        let box_material = textured(crate_texture());
        for z in 0..depth as i32 {
            for x in 0..width as i32 {
                let (fx, fz) = (x as f32, z as f32);
                let middle = Vec2::new(fx + 0.5, fz + 0.5);
                match at(x, z) {
                    b'#' => {
                        walls.set(x, z, 1);
                        for (side, nx, nz) in [
                            (Side::East, x + 1, z),
                            (Side::West, x - 1, z),
                            (Side::South, x, z + 1),
                            (Side::North, x, z - 1),
                        ] {
                            if at(nx, nz) != b'#' {
                                bricks.append(&face(side, fx, fz, 0.0, WALL), Mat4::IDENTITY);
                            }
                        }
                    }
                    b'd' => {
                        for side in [Side::South, Side::North] {
                            bricks.append(&face(side, fx, fz, DOOR, WALL), Mat4::IDENTITY);
                        }
                        for (side, nx) in [(Side::East, x + 1), (Side::West, x - 1)] {
                            if at(nx, z) != b'd' {
                                bricks.append(&face(side, fx, fz, DOOR, WALL), Mat4::IDENTITY);
                            }
                        }
                        // The underside of the lintel.
                        let under = Mesh::quad(
                            [
                                Vec3::new(fx, DOOR, fz),
                                Vec3::new(fx + 1.0, DOOR, fz),
                                Vec3::new(fx + 1.0, DOOR, fz + 1.0),
                                Vec3::new(fx, DOOR, fz + 1.0),
                            ],
                            Vec2::ONE,
                        );
                        bricks.append(&under, Mat4::IDENTITY);
                    }
                    b'o' => {
                        obstacles.push((middle, 0.3));
                        scene.meshes.push(
                            MeshInstance::new(pillar.clone(), pillar_material.clone())
                                .at(Vec3::new(middle.x, WALL * 0.5, middle.y)),
                        );
                    }
                    b'c' => {
                        obstacles.push((middle, 0.45));
                        let place = Vec3::new(middle.x, 1.1, middle.y);
                        crates.push((scene.meshes.len(), place));
                        scene.meshes.push(
                            MeshInstance::new(box_mesh.clone(), box_material.clone()).at(place),
                        );
                    }
                    b'S' => {
                        obstacles.push((middle, 0.55));
                        let base = Vec3::new(middle.x, 0.4, middle.y);
                        scene.meshes.push(
                            MeshInstance::new(
                                Arc::new(Mesh::cylinder(0.45, 0.8)),
                                pillar_material.clone(),
                            )
                            .at(base),
                        );
                        let place = Vec3::new(middle.x, 1.4, middle.y);
                        let mut gold = Material::new(Rgba::rgb(255, 204, 64));
                        gold.shading = Shading::Phong;
                        gold.emissive = Rgba::rgb(48, 30, 0);
                        ball = Some((scene.meshes.len(), place));
                        scene.meshes.push(
                            MeshInstance::new(Arc::new(Mesh::sphere(0.45, 20)), gold).at(place),
                        );
                    }
                    _ => {}
                }
            }
        }
        scene.meshes.push(MeshInstance::new(
            Arc::new(bricks),
            textured(brick_texture()),
        ));
        let ground = Mesh::quad(
            [
                Vec3::new(0.0, 0.0, depth),
                Vec3::new(width, 0.0, depth),
                Vec3::new(width, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 0.0),
            ],
            Vec2::new(width, depth),
        );
        scene.meshes.push(MeshInstance::new(
            Arc::new(ground),
            textured(floor_texture()),
        ));

        let mut walk = Self {
            scene,
            renderer: Renderer::new(),
            mode,
            walls,
            obstacles,
            crates,
            ball,
            position: Vec2::new(8.5, 13.3),
            yaw: 0.0,
            pitch: 0.0,
            walked: 0.0,
            time: 0.0,
            pointer: None,
            triangles: 0,
        };
        walk.animate();
        walk
    }

    /// Puts the camera on the walker and moves what moves.
    fn animate(&mut self) {
        let camera = &mut self.scene.camera;
        let bob = (self.walked * TAU / 1.5).sin() * 0.035;
        camera.position = Vec3::new(self.position.x, EYE + bob, self.position.y);
        camera.rotation = Vec3::new(self.pitch, self.yaw, 0.0);
        for &(index, place) in &self.crates {
            let float = Vec3::Y * (self.time * 1.7 + place.x).sin() * 0.12;
            self.scene.meshes[index].transform = Mat4::from_translation(place + float)
                * Mat4::from_rotation_y(self.time * 0.9)
                * Mat4::from_rotation_x(0.35);
        }
        if let Some((index, place)) = self.ball {
            let float = Vec3::Y * (self.time * 2.0).sin() * 0.1;
            self.scene.meshes[index].transform = Mat4::from_translation(place + float);
        }
    }

    /// Puts the walker where the tour is at `time` seconds.
    fn tour(&mut self, time: f32) {
        let next = TOUR
            .iter()
            .position(|&(at, ..)| at > time)
            .unwrap_or(TOUR.len() - 1)
            .max(1);
        let ((from, x0, z0, yaw0), (to, x1, z1, yaw1)) = (TOUR[next - 1], TOUR[next]);
        let part = ((time - from) / (to - from)).clamp(0.0, 1.0);
        let eased = part * part * (3.0 - 2.0 * part);
        self.position = Vec2::new(x0, z0).lerp(Vec2::new(x1, z1), eased);
        self.yaw = yaw0 + (yaw1 - yaw0) * eased;
        // The head bobs with the place, so it is the same when the round starts over.
        self.walked = self.position.distance(Vec2::new(TOUR[0].1, TOUR[0].2));
        self.time = time;
        self.animate();
    }

    /// Stands on the ground at `place`, looking `yaw`. No walls there, and not outside the level.
    fn stand(&mut self, place: Vec2, yaw: f32) -> Result<(), String> {
        let inside = place.x >= 0.0
            && place.y >= 0.0
            && (place.x as usize) < LEVEL[0].len()
            && (place.y as usize) < LEVEL.len();
        if !inside || self.walls.get(place.x as i32, place.y as i32) != 0 {
            return Err(format!("--at {},{} is not on the floor", place.x, place.y));
        }
        (self.position, self.yaw) = (place, yaw);
        self.animate();
        Ok(())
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

    /// Moves by `movement` on the ground, sliding along walls and around round things.
    fn go(&mut self, movement: Vec2) {
        let from = Vec3::new(self.position.x, 0.0, self.position.y);
        let mut to = self
            .walls
            .slide(from, Vec3::new(movement.x, 0.0, movement.y), RADIUS);
        for &(center, radius) in &self.obstacles {
            let away = Vec2::new(to.x, to.z) - center;
            let room = radius + RADIUS;
            if away.length_squared() < room * room {
                let out = center + away.normalize_or(Vec2::Y) * room;
                (to.x, to.z) = (out.x, out.y);
            }
        }
        let to = Vec2::new(to.x, to.z);
        self.walked += to.distance(self.position);
        self.position = to;
    }
}

impl Game for Walk {
    fn update(&mut self, input: &Input, dt: f32) -> Control {
        if input.key_pressed(Key::Char('q')) || input.key_pressed(Key::Esc) {
            return Control::Quit;
        }
        for (key, mode) in ('1'..).zip(Mode::ALL.into_iter().chain([Mode::Pixel])) {
            if input.key_pressed(Key::Char(key)) {
                self.mode = mode;
            }
        }
        self.time += dt;

        let (dx, dy) = self.mouse_moved(input);
        // A cell is twice as tall as wide.
        self.yaw -= dx * 0.05 + input.axis("left", "right") * 2.2 * dt;
        self.pitch = (self.pitch - dy * 0.08).clamp(-1.2, 1.2);
        if input.key_pressed(Key::Char('v')) {
            self.pitch = 0.0;
        }

        let ahead = (input.axis("s", "w") + input.axis("down", "up")).clamp(-1.0, 1.0);
        let aside = input.axis("a", "d");
        if ahead != 0.0 || aside != 0.0 {
            let (sin, cos) = self.yaw.sin_cos();
            let movement = Vec2::new(-sin, -cos) * ahead + Vec2::new(cos, -sin) * aside;
            self.go(movement.clamp_length_max(1.0) * SPEED * dt);
        }
        self.animate();
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, _input: &Input) {
        screen.set_mode(self.mode);
        let aspect = screen.pixel_aspect();
        let stats = self
            .renderer
            .render(&self.scene, &mut screen.canvas, aspect);
        self.triangles = stats.drawn;

        let style = Style {
            fg: Color::Rgb(255, 255, 255),
            ..Style::default()
        };
        const KEYS: &str =
            "WASD walk · mouse or side arrows look · V level view · 1-8 mode · F3 numbers · Q quit";
        const FEW_KEYS: &str =
            "WASD walk · arrows look · V level view · 1-8 mode · F3 numbers · Q quit";
        // What would be cut off at the right edge is how to quit.
        let keys = if usize::from(screen.cols()) > KEYS.chars().count() {
            KEYS
        } else {
            FEW_KEYS
        };
        screen.text(1, 0, keys, style);
        let row = screen.rows().saturating_sub(1);
        screen.text(
            1,
            row,
            format!(
                "{} mode · {} triangles",
                screen.mode().name(),
                self.triangles
            ),
            style,
        );
    }
}

/// A small random number for each pixel of a texture, the same every time.
fn speckle(x: u32, y: u32, spread: u32) -> i32 {
    let mut n = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) % (spread * 2 + 1)) as i32 - spread as i32
}

/// A picture of `side` × `side` pixels, each one the color that `pixel` gives.
fn paint(side: u32, pixel: impl Fn(u32, u32) -> (i32, i32, i32)) -> Texture {
    let mut image = Framebuffer::filled(side, side, Rgba::BLACK);
    for y in 0..side {
        for x in 0..side {
            let (r, g, b) = pixel(x, y);
            let fit = |c: i32| c.clamp(0, 255) as u8;
            image.pset(x as i32, y as i32, Rgba::rgb(fit(r), fit(g), fit(b)));
        }
    }
    Texture::new(&image)
}

fn brick_texture() -> Texture {
    paint(64, |x, y| {
        let row = y / 16;
        let shifted = (x + row % 2 * 16) % 64;
        let n = speckle(x, y, 10);
        if y % 16 < 2 || shifted % 32 < 2 {
            (150 + n, 142 + n, 134 + n)
        } else {
            let tone = speckle(shifted / 32, row, 18);
            (168 + tone + n, 78 + tone / 2 + n, 58 + n)
        }
    })
}

fn floor_texture() -> Texture {
    paint(64, |x, y| {
        let n = speckle(x, y, 8);
        if x % 32 < 1 || y % 32 < 1 {
            (58, 56, 60)
        } else {
            let tone = if (x / 32 + y / 32) % 2 == 0 { 126 } else { 100 };
            (tone + n, tone - 4 + n, tone - 8 + n)
        }
    })
}

fn stone_texture() -> Texture {
    paint(64, |x, y| {
        let n = speckle(x, y, 9);
        // Grooves down the column.
        let groove = if x % 8 < 2 { -34 } else { 0 };
        let band = if !(5..59).contains(&y) { 30 } else { 0 };
        let tone = 158 + n + groove + band;
        (tone, tone - 6, tone - 16)
    })
}

fn crate_texture() -> Texture {
    paint(32, |x, y| {
        let n = speckle(x, y, 10);
        let border = !(4..28).contains(&x) || !(4..28).contains(&y);
        if border || x.abs_diff(31 - y) < 3 {
            (112 + n, 72 + n, 36 + n)
        } else {
            (190 + n, 138 + n, 76 + n)
        }
    })
}

/// Draws the walk as it stands: no time passes and no key does anything.
struct Still<'a>(&'a mut Walk);

impl Game for Still<'_> {
    fn update(&mut self, _input: &Input, _dt: f32) -> Control {
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, input: &Input) {
        self.0.draw(screen, input);
    }
}

/// Walks the tour on a virtual screen and saves its frames as `000.png`, `001.png` and so on.
fn record(game: &mut Walk, args: &Args, folder: &Path) -> io::Result<u32> {
    std::fs::create_dir_all(folder)?;
    let (cols, rows) = args.size;
    let mut backend = HeadlessBackend::new(cols, rows);
    let options = GameOptions {
        max_frames: Some(1),
        max_duration: None,
        ..args.options
    };
    let seconds = TOUR[TOUR.len() - 1].0;
    let frames = (seconds * TOUR_RATE as f32).round() as u32;
    for frame in 0..frames {
        game.tour(frame as f32 / TOUR_RATE as f32);
        run_game(&mut backend, &mut Still(game), options)?;
        let picture = te_gfx::raster::render(backend.screen());
        let path = folder.join(format!("{frame:03}.png"));
        te_gfx::io::save_png(&picture, &path).map_err(io::Error::other)?;
    }
    Ok(frames)
}

/// What the command line asks for.
struct Args {
    options: GameOptions,
    headless: bool,
    snapshot: Option<PathBuf>,
    tour: Option<PathBuf>,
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
        tour: None,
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
            "--tour" => {
                out.tour = Some(PathBuf::from(value()?));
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
fn play(game: &mut Walk, args: &Args) -> io::Result<RunStats> {
    if !args.headless {
        let mut backend = CrosstermBackend::enter()?;
        return run_game(&mut backend, game, args.options);
    }
    let mut backend = HeadlessBackend::new(args.size.0, args.size.1);
    let stats = if let Some((place, yaw)) = args.at {
        game.stand(place, yaw).map_err(io::Error::other)?;
        run_game(&mut backend, &mut Still(game), args.options)?
    } else {
        // Nobody is there to play: hold W.
        backend.push_event(Event::Key(KeyEvent::press(Key::Char('w'))));
        run_game(&mut backend, game, args.options)?
    };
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
    let mut game = Walk::new(args.options.mode);
    if let Some(folder) = &args.tour {
        return match record(&mut game, &args, folder) {
            Ok(frames) => {
                println!("Tour: {frames} frames, {TOUR_RATE} per second");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        };
    }
    match play(&mut game, &args) {
        Ok(stats) => {
            println!(
                "Frames: {}, average fps: {:.1}, calculation per frame: {:.2} ms, {} triangles on screen",
                stats.frames, stats.avg_fps, stats.avg_cpu_ms, game.triangles
            );
            println!(
                "Position: {:.1}, {:.1}, walked {:.1}",
                game.position.x, game.position.y, game.walked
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
    use std::time::Instant;

    use te_term::{MouseEvent, MouseKind};

    use super::*;

    fn steps(walk: &mut Walk, input: &mut Input, count: u32) {
        for _ in 0..count {
            walk.update(input, 1.0 / 60.0);
            input.advance();
        }
    }

    #[test]
    fn walking_goes_through_the_doorway_and_stops_at_the_pedestal() {
        let mut walk = Walk::new(Mode::Half);
        let mut input = Input::new();
        input.handle(&Event::Key(KeyEvent::press(Key::Char('w'))), Instant::now());
        steps(&mut walk, &mut input, 600);
        // The pedestal is at (8.5, 2.5): the walker stops in front of it.
        assert!(
            (walk.position.y - (2.5 + 0.55 + RADIUS)).abs() < 0.01,
            "{}",
            walk.position
        );
    }

    #[test]
    fn walls_stop_the_walker() {
        let mut walk = Walk::new(Mode::Half);
        let mut input = Input::new();
        input.handle(&Event::Key(KeyEvent::press(Key::Char('a'))), Instant::now());
        steps(&mut walk, &mut input, 600);
        // The west wall of the first room ends at x = 5.
        assert!(
            (walk.position.x - (5.0 + RADIUS)).abs() < 0.01,
            "{}",
            walk.position
        );
    }

    #[test]
    fn the_tour_stays_out_of_things_and_ends_where_it_starts() {
        let mut walk = Walk::new(Mode::Half);
        let mut before = None;
        let end = TOUR[TOUR.len() - 1].0;
        let frames = (end * TOUR_RATE as f32).round() as u32;
        for frame in 0..=frames {
            walk.tour(frame as f32 / TOUR_RATE as f32);
            let at = walk.position;
            for &(center, radius) in &walk.obstacles {
                assert!(at.distance(center) >= radius + RADIUS, "{frame}: {at}");
            }
            assert_eq!(walk.walls.get(at.x as i32, at.y as i32), 0, "{frame}");
            if let Some((place, yaw)) = before {
                let (step, turn): (f32, f32) = (at.distance(place), walk.yaw - yaw);
                assert!(step < 0.4 && turn.abs() < 0.3, "{frame}: {step} {turn}");
            }
            before = Some((at, walk.yaw));
        }
        let last = (walk.position, walk.yaw);
        walk.tour(0.0);
        assert_eq!(last, (walk.position, walk.yaw));
    }

    #[test]
    fn the_tour_always_looks_past_a_pillar_into_depth() {
        let mut walk = Walk::new(Mode::Half);
        let pillars: Vec<Vec2> = walk
            .obstacles
            .iter()
            .filter(|&&(_, radius)| radius == 0.3)
            .map(|&(center, _)| center)
            .collect();
        let frames = (TOUR[TOUR.len() - 1].0 * TOUR_RATE as f32).round() as u32;
        for frame in 0..frames {
            walk.tour(frame as f32 / TOUR_RATE as f32);
            let ahead = Vec2::new(-walk.yaw.sin(), -walk.yaw.cos());
            // A pillar well inside the picture, neither far to a side nor in the walker's face.
            assert!(
                pillars.iter().any(|&pillar| {
                    let to = pillar - walk.position;
                    to.length() > 1.5 && ahead.angle_to(to).abs() < 0.6
                }),
                "{frame}: no pillar in view from {} looking {}",
                walk.position,
                walk.yaw
            );
            // And no wall close in front.
            for step in 1..=20 {
                let at = walk.position + ahead * (step as f32 * 0.1);
                assert_eq!(walk.walls.get(at.x as i32, at.y as i32), 0, "{frame}: {at}");
            }
        }
    }

    #[test]
    fn the_tour_never_shows_the_lintel_of_the_doorway() {
        // Seen from the doorway itself, with the sky around it, the lintel looks like a strip of
        // bricks floating across the top of the picture.
        let mut walk = Walk::new(Mode::Half);
        // Half of what the camera takes in from side to side on a screen of `HEADLESS` size.
        let aspect = f32::from(HEADLESS.0) / (2.0 * f32::from(HEADLESS.1));
        let half_view = ((walk.scene.camera.fov / 2.0).tan() * aspect).atan();
        let mut lintel = Vec::new();
        for (z, row) in LEVEL.iter().enumerate() {
            for (x, _) in row.bytes().enumerate().filter(|&(_, what)| what == b'd') {
                for i in 0..=4 {
                    for k in 0..=4 {
                        lintel.push(Vec2::new(
                            x as f32 + i as f32 / 4.0,
                            z as f32 + k as f32 / 4.0,
                        ));
                    }
                }
            }
        }
        assert!(!lintel.is_empty());
        let frames = (TOUR[TOUR.len() - 1].0 * TOUR_RATE as f32).round() as u32;
        for frame in 0..frames {
            walk.tour(frame as f32 / TOUR_RATE as f32);
            let ahead = Vec2::new(-walk.yaw.sin(), -walk.yaw.cos());
            for &point in &lintel {
                assert!(
                    ahead.angle_to(point - walk.position).abs() > half_view,
                    "{frame}: the lintel at {point} is in view from {}",
                    walk.position
                );
            }
        }
    }

    #[test]
    fn at_stands_still_at_a_place_of_the_floor() {
        let args = |text: &str| read_args(["--at", text].into_iter().map(String::from));
        let mut asked = args("8.5,8.5,1.5").unwrap();
        assert!(asked.headless);
        asked.options.max_frames = Some(30);
        let mut walk = Walk::new(Mode::Half);
        play(&mut walk, &asked).unwrap();
        assert_eq!((walk.position, walk.yaw), (Vec2::new(8.5, 8.5), 1.5));

        for bad in [
            "8.5,8.5",
            "8.5,8.5,x",
            "8.5,8.5,inf",
            "1,2,3,4",
            "8.5,x,8.5,0",
        ] {
            assert!(args(bad).is_err(), "{bad}");
        }
        // In a wall, and outside the level on each side.
        for (x, z) in [(0.5, 0.5), (-0.5, 8.5), (40.0, 8.5), (8.5, 40.0)] {
            assert!(walk.stand(Vec2::new(x, z), 0.0).is_err(), "{x} {z}");
        }
    }

    #[test]
    fn moving_the_mouse_looks_around() {
        let mut walk = Walk::new(Mode::Half);
        let mut input = Input::new();
        for (col, row) in [(40, 10), (30, 8)] {
            input.handle(
                &Event::Mouse(MouseEvent {
                    col,
                    row,
                    kind: MouseKind::Moved,
                }),
                Instant::now(),
            );
            steps(&mut walk, &mut input, 1);
        }
        // Left is a larger yaw, up is a larger pitch.
        assert!(
            walk.yaw > 0.4 && walk.pitch > 0.1,
            "{} {}",
            walk.yaw,
            walk.pitch
        );
    }

    #[test]
    fn how_to_quit_is_written_in_80_columns() {
        let mut backend = HeadlessBackend::new(80, 24);
        let options = GameOptions {
            max_frames: Some(2),
            ..GameOptions::default()
        };
        run_game(&mut backend, &mut Walk::new(Mode::Half), options).expect("it runs");
        let top: String = backend.screen().cells()[..80]
            .iter()
            .map(|c| c.ch)
            .collect();
        assert!(top.contains("Q quit"), "{top:?}");
    }
}
