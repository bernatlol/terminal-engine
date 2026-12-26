//! Example: a spinning textured cube over a checkered floor. The texture is made in code.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example cube -- [--mode NAME] [--headless] [--frames N]
//!       [--seconds S] [--snapshot FILE.png]
//!
//! Drag with the mouse or use the arrows to turn the cube, the wheel zooms, Space pauses, F shows
//! the wireframe, 1 to 8 change the drawing mode (8: real pixels), F3 shows frame times, Q quits.
//! `--headless` uses no terminal; `--snapshot` implies it and saves the last frame as a picture.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use te_3d::{
    Camera3D, Environment, Fog, Light, Mat4, Material, Mesh, MeshInstance, Renderer, Scene, Sky,
    Texture, Vec2, Vec3,
};
use te_core::logging;
use te_gfx::encode::Mode;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{Control, Game, GameOptions, Input, Screen, run_game};
use te_term::{Color, CrosstermBackend, HeadlessBackend, Key, MouseButton, RunStats, Style};

const USAGE: &str =
    "Usage: cube [--mode NAME] [--headless] [--frames N] [--seconds S] [--snapshot FILE.png]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (120, 40);

/// Turning speed of the cube on its own, around Y, in radians per second.
const SPIN: f32 = 0.8;

struct Cube {
    scene: Scene,
    renderer: Renderer,
    mode: Mode,
    yaw: f32,
    pitch: f32,
    /// Time spun on its own, which rocks the cube from side to side.
    spun: f32,
    distance: f32,
    paused: bool,
    wireframe: bool,
    /// Cell where the mouse was in the last step.
    pointer: Option<(u16, u16)>,
    triangles: u32,
}

impl Cube {
    fn new(mode: Mode) -> Self {
        let mut scene = Scene::new(Camera3D::default());
        scene.camera.fov = 50f32.to_radians();
        let horizon = Rgba::rgb(74, 54, 104);
        scene.environment = Environment {
            sky: Sky::Gradient {
                top: Rgba::rgb(8, 10, 30),
                horizon,
                bottom: horizon,
            },
            fog: Some(Fog::linear(horizon, 5.0, 14.0)),
            ambient: Rgba::rgb(92, 92, 110),
        };
        scene.lights.push(Light::Directional {
            direction: Vec3::new(-0.4, -0.7, -0.6),
            color: Rgba::rgb(255, 244, 224),
            energy: 0.85,
        });

        let crate_material = Material::textured(Arc::new(crate_texture()));
        scene
            .meshes
            .push(MeshInstance::new(Arc::new(Mesh::cube(1.5)), crate_material));
        let tiles = Texture::checker(64, 2, Rgba::rgb(120, 110, 150), Rgba::rgb(58, 52, 84));
        let (half, floor) = (16.0, -1.45);
        let ground = Mesh::quad(
            [
                Vec3::new(-half, floor, half),
                Vec3::new(half, floor, half),
                Vec3::new(half, floor, -half),
                Vec3::new(-half, floor, -half),
            ],
            Vec2::splat(half),
        );
        scene.meshes.push(MeshInstance::new(
            Arc::new(ground),
            Material::textured(Arc::new(tiles.mipmapped())),
        ));

        let mut cube = Self {
            scene,
            renderer: Renderer::new(),
            mode,
            yaw: 0.6,
            pitch: 0.4,
            spun: 0.0,
            distance: 4.0,
            paused: false,
            wireframe: false,
            pointer: None,
            triangles: 0,
        };
        cube.place();
        cube
    }

    /// Puts the camera and the cube where the angles and the distance say.
    fn place(&mut self) {
        let from = Vec3::new(0.0, 0.34, 1.0).normalize() * self.distance;
        self.scene.camera.position = from;
        self.scene.camera.look_at(Vec3::new(0.0, -0.15, 0.0));
        self.scene.meshes[0].transform = Mat4::from_rotation_x(self.pitch)
            * Mat4::from_rotation_z((self.spun * 0.9).sin() * 0.3)
            * Mat4::from_rotation_y(self.yaw);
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
}

impl Game for Cube {
    fn update(&mut self, input: &Input, dt: f32) -> Control {
        if input.key_pressed(Key::Char('q')) || input.key_pressed(Key::Esc) {
            return Control::Quit;
        }
        for (key, mode) in ('1'..).zip(Mode::ALL.into_iter().chain([Mode::Pixel])) {
            if input.key_pressed(Key::Char(key)) {
                self.mode = mode;
            }
        }
        if input.key_pressed(Key::Char(' ')) {
            self.paused = !self.paused;
        }
        if input.key_pressed(Key::Char('f')) {
            self.wireframe = !self.wireframe;
            if let Some(material) = &mut self.scene.meshes[0].material {
                material.wireframe = self.wireframe;
            }
        }

        let (dx, dy) = self.mouse_moved(input);
        if input.mouse().down(MouseButton::Left) {
            // A cell is twice as tall as wide.
            self.yaw += dx * 0.06;
            self.pitch += dy * 0.12;
        } else if !self.paused {
            self.yaw += SPIN * dt;
            self.spun += dt;
        }
        self.yaw += (input.axis("left", "right") + input.axis("a", "d")) * 2.5 * dt;
        self.pitch += (input.axis("up", "down") + input.axis("w", "s")) * 2.5 * dt;
        self.distance = (self.distance - input.mouse().wheel as f32 * 0.35).clamp(2.6, 9.0);
        self.place();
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
            "Drag or arrow keys turn · wheel zoom · Space pause · F wireframe · 1-8 mode · Q quit";
        const FEW_KEYS: &str =
            "Drag or arrows turn · wheel zoom · Space pause · F wires · 1-8 mode · Q quit";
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

/// A 64 × 64 wooden crate with its frame, a brace, nails and the initials of the engine.
fn crate_texture() -> Texture {
    const SIDE: u32 = 64;
    let mut image = Framebuffer::filled(SIDE, SIDE, Rgba::BLACK);
    let mut seed = 0x2545_F491u32;
    let planks = [
        (176, 122, 66),
        (158, 106, 56),
        (186, 132, 74),
        (164, 112, 60),
    ];
    for y in 0..SIDE {
        let (r, g, b) = planks[(y / 16) as usize % planks.len()];
        for x in 0..SIDE {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let grain = (seed % 19) as i32 - 9 - if y % 16 == 0 { 50 } else { 0 };
            let shade = |c: i32| (c + grain).clamp(0, 255) as u8;
            image.pset(x as i32, y as i32, Rgba::rgb(shade(r), shade(g), shade(b)));
        }
    }
    let frame = Rgba::rgb(104, 66, 34);
    let edge = Rgba::rgb(214, 164, 100);
    for offset in -3..=3 {
        image.line(6, 58 + offset, 58, 6 + offset, frame, false);
    }
    image.rectfill(0, 0, SIDE, 7, frame);
    image.rectfill(0, 57, SIDE, 7, frame);
    image.rectfill(0, 0, 7, SIDE, frame);
    image.rectfill(57, 0, 7, SIDE, frame);
    image.rect(7, 7, 50, 50, edge);
    image.rect(0, 0, SIDE, SIDE, Rgba::rgb(56, 34, 16));
    for (x, y) in [(3, 3), (60, 3), (3, 60), (60, 60)] {
        image.circfill(x, y, 1, Rgba::rgb(220, 220, 232));
    }
    image.pixel_text(17, 25, "TE", Rgba::rgb(52, 30, 14), 2);
    image.pixel_text(16, 24, "TE", Rgba::rgb(255, 236, 190), 2);
    Texture::new(&image).mipmapped()
}

/// What the command line asks for.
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
fn play(game: &mut Cube, args: &Args) -> io::Result<RunStats> {
    if !args.headless {
        let mut backend = CrosstermBackend::enter()?;
        return run_game(&mut backend, game, args.options);
    }
    let mut backend = HeadlessBackend::new(HEADLESS.0, HEADLESS.1);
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
    let mut game = Cube::new(args.options.mode);
    match play(&mut game, &args) {
        Ok(stats) => {
            println!(
                "Frames: {}, average fps: {:.1}, calculation per frame: {:.2} ms, {} triangles on screen",
                stats.frames, stats.avg_fps, stats.avg_cpu_ms, game.triangles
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
    fn how_to_quit_is_written_in_80_columns() {
        let mut backend = HeadlessBackend::new(80, 24);
        let options = GameOptions {
            max_frames: Some(2),
            ..GameOptions::default()
        };
        run_game(&mut backend, &mut Cube::new(Mode::Half), options).expect("it runs");
        let top: String = backend.screen().cells()[..80]
            .iter()
            .map(|c| c.ch)
            .collect();
        assert!(top.contains("Q quit"), "{top:?}");
    }
}
