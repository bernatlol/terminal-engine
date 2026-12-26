//! `tern view model.obj`: a 3D model that turns with the mouse.
//!
//! Drag with the left button to go around it, turn the wheel to come closer or move away. The model is
//! drawn with Phong shading and a light that follows the camera, so that every side is seen. Key 8 or
//! `--mode pixel` shows it in real pixels, where the terminal can.

use std::f32::consts::{FRAC_PI_2, PI};
use std::io;
use std::path::Path;
use std::sync::Arc;

use te_3d::{Camera3D, Light, Material, Mesh, MeshInstance, Renderer, Scene, Shading, Sky, Vec3};
use te_gfx::dither::Dither;
use te_gfx::encode::{ColorDepth, EncodeOptions, Encoder, Mode};
use te_gfx::pixel::{self, PictureOptions};
use te_gfx::{Framebuffer, Rgba};
use te_term::cell::{CellGrid, Color, Style};
use te_term::{
    App, Caps, Control, CrosstermBackend, Event, FrameInfo, Graphics, Key, KeyKind, MouseButton,
    MouseKind, Picture, RunOptions, probe, run,
};

use super::{
    Settings, ViewArgs, has_sextants, settings_for, terminal_caps, viewer_graphics, wants_files,
    without_pictures,
};

/// Vertical field of view of the camera.
const FOV: f32 = 45.0 * PI / 180.0;
/// Radians the model turns for each cell the pointer moves across or down: cells are about twice as
/// tall as wide.
const TURN_PER_COLUMN: f32 = 0.06;
const TURN_PER_ROW: f32 = 0.12;
/// How fast the model spins when left alone, in radians per second.
const SPIN: f32 = 0.5;
/// What one step of the wheel does to the distance.
const ZOOM_STEP: f32 = 0.9;
/// The model can be seen from this fraction of its fitting distance, and from this many times as far.
const ZOOM_RANGE: (f32, f32) = (0.08, 6.0);

/// `true` if the file is a model and not a picture.
pub fn is_model(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["obj", "gltf", "glb"]
            .iter()
            .any(|model| extension.eq_ignore_ascii_case(model))
    })
}

/// A model ready to be drawn.
#[derive(Debug)]
struct Model {
    mesh: Arc<Mesh>,
    center: Vec3,
    radius: f32,
}

/// Loads the model and makes every material Phong shaded and visible from both sides, so that models
/// with flipped faces or without materials still look right.
fn load(path: &Path) -> io::Result<Model> {
    let mut mesh = Mesh::load_fitted(path).map_err(io::Error::other)?;
    if mesh.triangles() == 0 {
        return Err(io::Error::other(format!(
            "{}: the model has no triangles",
            path.display()
        )));
    }
    for slot in mesh.materials_mut() {
        let material = slot.get_or_insert_with(|| Material::new(Rgba::rgb(170, 174, 186)));
        material.shading = Shading::Phong;
        material.double_sided = true;
    }
    let (center, radius) = mesh.bounds();
    Ok(Model {
        mesh: Arc::new(mesh),
        center,
        radius: if radius > 1e-6 { radius } else { 1.0 },
    })
}

/// The mode to start in when none is asked for: the finest one the font is known to have.
fn default_mode(caps: &Caps) -> Mode {
    if caps.glyphs.octants == Some(true) {
        Mode::Octant
    } else if has_sextants(caps) {
        Mode::Sextant
    } else {
        Mode::Half
    }
}

/// Runs `tern view` on a model.
pub fn run_model(args: &ViewArgs) -> io::Result<()> {
    let model = load(&args.file)?;
    let caps = terminal_caps(args);
    if probe::interrupted() {
        return Ok(());
    }
    let settings = settings_for(args, &caps, default_mode(&caps));
    let name = args
        .file
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut viewer = ModelViewer::new(name, model, settings);

    if wants_files(args) {
        return super::save(args, &caps, |graphics, grid| {
            viewer.graphics = graphics;
            viewer.paint(grid)
        });
    }
    viewer.graphics = viewer_graphics(args, &caps);
    viewer.note = without_pictures(args, viewer.graphics, &mut viewer.settings);

    let mut backend = CrosstermBackend::enter()?;
    let options = RunOptions {
        fps: 60,
        max_frames: None,
        max_duration: None,
    };
    run(&mut backend, &mut viewer, options)?;
    Ok(())
}

/// The interactive viewer of a model.
struct ModelViewer {
    name: String,
    triangles: usize,
    renderer: Renderer,
    encoder: Encoder,
    picture: Framebuffer,
    scene: Scene,
    center: Vec3,
    radius: f32,
    /// Where the camera is, as angles around the model and a multiple of the fitting distance.
    yaw: f32,
    pitch: f32,
    zoom: f32,
    spinning: bool,
    wire: bool,
    settings: Settings,
    /// Where the pointer was when it last moved with the left button down.
    dragging: Option<(u16, u16)>,
    /// Real pictures on this terminal, if it can show them.
    graphics: Option<Graphics>,
    /// What is drawn, and the size and settings it was drawn with. `None` when it is out of date.
    cache: Option<(CellGrid, Settings, Option<Graphics>, Option<Picture>)>,
    note: Option<&'static str>,
    fps: f32,
}

impl ModelViewer {
    fn new(name: String, model: Model, settings: Settings) -> Self {
        let mut scene = Scene::new(Camera3D::new(Vec3::ZERO));
        scene.environment.sky = Sky::Gradient {
            top: Rgba::rgb(38, 44, 70),
            horizon: Rgba::rgb(70, 74, 96),
            bottom: Rgba::rgb(22, 24, 32),
        };
        scene.environment.ambient = Rgba::rgb(60, 60, 72);
        scene
            .meshes
            .push(MeshInstance::new(model.mesh.clone(), Material::default()));
        scene.meshes[0].material = None;
        let mut viewer = Self {
            name,
            triangles: model.mesh.triangles(),
            renderer: Renderer::new(),
            encoder: Encoder::new(),
            picture: Framebuffer::new(0, 0),
            scene,
            center: model.center,
            radius: model.radius,
            yaw: 0.6,
            pitch: 0.35,
            zoom: 1.0,
            spinning: true,
            wire: false,
            settings,
            dragging: None,
            graphics: None,
            cache: None,
            note: None,
            fps: 0.0,
        };
        viewer.reset();
        viewer
    }

    /// Back to the first view.
    fn reset(&mut self) {
        self.yaw = 0.6;
        self.pitch = 0.35;
        self.zoom = 1.0;
        self.cache = None;
    }

    /// How far the camera must be for the whole model to fit a picture with this proportion.
    fn fitting_distance(&self, aspect: f32) -> f32 {
        let half_vertical = FOV * 0.5;
        let half_horizontal = (half_vertical.tan() * aspect).atan();
        self.radius / half_vertical.min(half_horizontal).sin() * 1.05
    }

    /// Puts the camera and its light where the angles say.
    fn aim(&mut self, aspect: f32) {
        let distance = self.fitting_distance(aspect) * self.zoom;
        let direction = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        );
        let camera = &mut self.scene.camera;
        *camera = Camera3D::looking_at(self.center + direction * distance, self.center);
        camera.fov = FOV;
        camera.near = (distance * 0.02)
            .min(self.radius * 0.5)
            .max(self.radius * 0.002);
        camera.far = (distance + self.radius) * 2.0;
        // A light over the left shoulder of the camera, shining forwards, and a weak one from the right
        // so that the sides turned away from the first one are not lost in the dark.
        let main = camera.forward() + camera.right() * 0.5 - camera.up() * 0.6;
        let fill = camera.forward() - camera.right();
        let light = |direction, energy| Light::Directional {
            direction,
            color: Rgba::WHITE,
            energy,
        };
        self.scene.lights = vec![light(main, 0.95), light(fill, 0.3)];
    }

    /// The graphics to draw a real picture with, in pixel mode.
    fn real(&self) -> Option<Graphics> {
        self.graphics.filter(|_| self.settings.mode == Mode::Pixel)
    }

    /// Draws the model into `grid`, whose cells hold the pixels of the current mode, or into the real
    /// picture that goes over it, which is then returned.
    fn paint(&mut self, grid: &mut CellGrid) -> Option<Picture> {
        let mode = self.settings.mode;
        let real = self
            .real()
            .map(|graphics| (graphics, graphics.picture(grid.cols(), grid.rows())))
            .filter(|(_, size)| size.width > 0);
        let (width, height) = match real {
            Some((_, size)) => (size.width, size.height),
            None => {
                let (pw, ph) = mode.cell_pixels();
                (u32::from(grid.cols()) * pw, u32::from(grid.rows()) * ph)
            }
        };
        if width == 0 || height == 0 {
            return None;
        }
        if (self.picture.width(), self.picture.height()) != (width, height) {
            self.picture.resize(width, height);
        }
        let aspect = if real.is_some() {
            1.0
        } else {
            mode.pixel_aspect()
        };
        self.aim(width as f32 * aspect / height as f32);
        self.renderer.render(&self.scene, &mut self.picture, aspect);
        if let Some((graphics, size)) = real {
            grid.clear();
            let options = PictureOptions {
                cells: (size.cols, size.rows),
                colors: graphics.colors,
                dither: self.settings.dither,
            };
            let mut data = Vec::new();
            pixel::encode(graphics.protocol, &self.picture, &options, &mut data);
            return Some(Picture {
                col: 0,
                row: 0,
                cols: size.cols,
                rows: size.rows,
                protocol: graphics.protocol,
                data: Arc::new(data),
            });
        }
        let options = EncodeOptions {
            colors: self.settings.colors,
            dither: self.settings.dither,
            mosaic_sextants: self.settings.sextants,
            mosaic_octants: self.settings.octants,
            ..EncodeOptions::default()
        };
        self.encoder.encode(&self.picture, mode, &options, grid);
        None
    }

    fn orbit(&mut self, yaw: f32, pitch: f32) {
        self.spinning = false;
        self.yaw = (self.yaw + yaw).rem_euclid(2.0 * PI);
        self.pitch = (self.pitch + pitch).clamp(-FRAC_PI_2 * 0.97, FRAC_PI_2 * 0.97);
        self.cache = None;
    }

    fn zoom_by(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        self.cache = None;
    }

    fn set_wire(&mut self, wire: bool) {
        self.wire = wire;
        self.scene.meshes[0].material = wire.then(|| {
            let mut material = Material::new(Rgba::rgb(230, 235, 245)).with_shading(Shading::Unlit);
            material.wireframe = true;
            material.double_sided = true;
            material
        });
        self.cache = None;
    }

    /// The status line: as much about the model and its keys as fits in `cols`.
    fn status(&self, cols: u16) -> String {
        let s = &self.settings;
        let name = &self.name;
        let mode = match self.real() {
            Some(graphics) => format!("pixel ({})", graphics.protocol.name()),
            None => s.mode.name().to_string(),
        };
        if let Some(note) = self.note {
            return format!(" {name} · {mode} · {note} ");
        }
        let fps = self.fps;
        let details = format!(
            " {name} · {} triangles · {mode} · {} colors · dither {} · {fps:.0} fps ",
            self.triangles,
            s.colors.name(),
            s.dither.name()
        );
        let brief = format!(" {name} · {mode} · {fps:.0} fps ");
        let keys = "· drag turn · wheel zoom · 1-8 mode · D dither · C colors · W wires · Space spin · \
                    Q quit ";
        let few = "· drag · wheel · 1-8 · Q quit ";
        let fits = |text: &String| super::width_of(text) <= usize::from(cols);
        [
            format!("{details}{keys}"),
            format!("{brief}{keys}"),
            format!(" {name} {keys}"),
            format!("{details}{few}"),
            format!("{brief}{few}"),
        ]
        .into_iter()
        .find(fits)
        // A name as long as the screen: what says how to leave comes first.
        .unwrap_or_else(|| format!(" Q quit · {name}"))
    }

    fn key(&mut self, key: Key, kind: KeyKind) -> Control {
        // Held arrows repeat; everything else acts once.
        let press = kind == KeyKind::Press;
        self.note = None;
        match key {
            Key::Esc | Key::Char('q' | 'Q') if press => return Control::Quit,
            Key::Left => self.orbit(-0.1, 0.0),
            Key::Right => self.orbit(0.1, 0.0),
            Key::Up => self.orbit(0.0, 0.1),
            Key::Down => self.orbit(0.0, -0.1),
            Key::Char('+' | '=') => self.zoom_by(ZOOM_STEP),
            Key::Char('-' | '_') => self.zoom_by(1.0 / ZOOM_STEP),
            Key::Char(c @ '1'..='7') if press => {
                self.settings.mode = Mode::ALL[(c as usize) - ('1' as usize)];
                self.cache = None;
            }
            Key::Char('8') if press => {
                if self.graphics.is_some() {
                    self.settings.mode = Mode::Pixel;
                    self.cache = None;
                } else {
                    self.note = Some("8: this terminal cannot show real pictures");
                }
            }
            Key::Char('d' | 'D') if press => {
                self.settings.dither = Dither::ALL[(Dither::ALL
                    .iter()
                    .position(|&d| d == self.settings.dither)
                    .unwrap_or(0)
                    + 1)
                    % Dither::ALL.len()];
                self.cache = None;
            }
            Key::Char('c' | 'C') if press => {
                self.settings.colors = ColorDepth::ALL[(ColorDepth::ALL
                    .iter()
                    .position(|&c| c == self.settings.colors)
                    .unwrap_or(0)
                    + 1)
                    % ColorDepth::ALL.len()];
                self.cache = None;
            }
            Key::Char('w' | 'W') if press => self.set_wire(!self.wire),
            Key::Char(' ') if press => self.spinning = !self.spinning,
            Key::Char('r' | 'R') if press => {
                self.reset();
                self.spinning = true;
            }
            _ => {}
        }
        Control::Continue
    }

    /// The mouse: `Moved` is both hovering and dragging, so the button is followed by hand.
    fn mouse(&mut self, col: u16, row: u16, kind: MouseKind) {
        match kind {
            MouseKind::Down(MouseButton::Left) => self.dragging = Some((col, row)),
            MouseKind::Up(MouseButton::Left) => self.dragging = None,
            MouseKind::Moved => {
                if let Some((from_col, from_row)) = self.dragging {
                    let dx = f32::from(col) - f32::from(from_col);
                    let dy = f32::from(row) - f32::from(from_row);
                    self.orbit(-dx * TURN_PER_COLUMN, dy * TURN_PER_ROW);
                    self.dragging = Some((col, row));
                }
            }
            MouseKind::WheelUp => self.zoom_by(ZOOM_STEP),
            MouseKind::WheelDown => self.zoom_by(1.0 / ZOOM_STEP),
            _ => {}
        }
    }
}

impl App for ModelViewer {
    fn event(&mut self, event: &Event) -> Control {
        match event {
            Event::Key(k) if k.kind != KeyKind::Release && !k.ctrl && !k.alt => {
                return self.key(k.key, k.kind);
            }
            Event::Mouse(m) => self.mouse(m.col, m.row, m.kind),
            Event::FocusLost => self.dragging = None,
            Event::Resize { .. } => self.cache = None,
            _ => {}
        }
        Control::Continue
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        self.fps = info.fps;
        self.graphics = info.graphics.or(self.graphics);
        if self.spinning && self.dragging.is_none() {
            self.yaw = (self.yaw + SPIN * info.dt.min(0.1)).rem_euclid(2.0 * PI);
            self.cache = None;
        }
        // The picture uses every row but the last, which is the status line.
        let size = (grid.cols(), grid.rows().saturating_sub(1));
        let stale = self
            .cache
            .as_ref()
            .is_none_or(|(cells, settings, graphics, _)| {
                (*settings, *graphics) != (self.settings, self.graphics)
                    || (cells.cols(), cells.rows()) != size
            });
        if stale {
            let mut cells = CellGrid::new(size.0, size.1);
            let real = self.paint(&mut cells);
            self.cache = Some((cells, self.settings, self.graphics, real));
        }
        grid.clear();
        if let Some((picture, ..)) = &self.cache {
            for row in 0..picture.rows() {
                for col in 0..picture.cols() {
                    if let Some(&cell) = picture.get(col, row) {
                        grid.set(col, row, cell);
                    }
                }
            }
        }
        let bar = Style {
            fg: Color::Indexed(15),
            bg: Color::Indexed(0),
            ..Style::default()
        };
        let status = self.status(grid.cols());
        grid.put_text(0, grid.rows().saturating_sub(1), &status, bar);
        Control::Continue
    }

    fn wants_pictures(&self) -> bool {
        true
    }

    fn picture(&mut self) -> Option<Picture> {
        self.cache.as_ref().and_then(|cache| cache.3.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use te_term::{HeadlessBackend, KeyEvent};

    /// A small OBJ in a temporary folder: a pyramid with its own material and no normals.
    fn pyramid(folder: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tern-view-model-{folder}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("pyramid.mtl"),
            "newmtl red\nKd 0.9 0.2 0.2\nKe 0 0 0\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("pyramid.obj"),
            "mtllib pyramid.mtl\nusemtl red\n\
             v -1 0 -1\nv 1 0 -1\nv 1 0 1\nv -1 0 1\nv 0 1.5 0\n\
             f 1 2 5\nf 2 3 5\nf 3 4 5\nf 4 1 5\nf 1 4 3 2\n",
        )
        .unwrap();
        dir.join("pyramid.obj")
    }

    fn settings(mode: Mode) -> Settings {
        Settings {
            mode,
            colors: ColorDepth::TrueColor,
            dither: Dither::None,
            sextants: true,
            octants: true,
        }
    }

    #[test]
    fn models_are_told_apart_from_pictures() {
        assert!(is_model(Path::new("a/b/Tree.OBJ")) && is_model(Path::new("x.obj")));
        // Not loaded yet, but it is a model: the loader says so.
        for name in ["x.gltf", "x.GLB"] {
            assert!(is_model(Path::new(name)), "{name}");
            let error = load(Path::new(name)).unwrap_err().to_string();
            assert!(
                error.contains("glTF models are not supported yet"),
                "{error}"
            );
        }
        assert!(!is_model(Path::new("x.png")) && !is_model(Path::new("obj")));
    }

    #[test]
    fn a_model_is_loaded_with_phong_materials_seen_from_both_sides() {
        let path = pyramid("load");
        let model = load(&path).unwrap();
        assert_eq!(model.mesh.triangles(), 6);
        // Whatever its size, it is brought to the origin with a radius of 1.
        assert!(model.center.length() < 1e-6, "{}", model.center);
        assert!((model.radius - 1.0).abs() < 1e-6, "{}", model.radius);
        let mut mesh = Arc::try_unwrap(model.mesh).unwrap();
        for material in mesh.materials_mut() {
            let material = material.as_ref().expect("a material");
            assert_eq!(material.shading, Shading::Phong);
            assert!(material.double_sided);
        }
        let missing = load(Path::new("no/such/model.obj"))
            .unwrap_err()
            .to_string();
        assert!(missing.contains("model.obj"), "{missing}");
    }

    #[test]
    fn every_mode_draws_the_model_and_the_picture_changes_when_it_turns() {
        let path = pyramid("modes");
        for mode in Mode::ALL {
            let mut viewer = ModelViewer::new("p.obj".into(), load(&path).unwrap(), settings(mode));
            let mut first = CellGrid::new(40, 14);
            viewer.paint(&mut first);
            assert_ne!(first, CellGrid::new(40, 14), "{}", mode.name());
            viewer.orbit(1.0, 0.2);
            let mut second = CellGrid::new(40, 14);
            viewer.paint(&mut second);
            assert_ne!(first, second, "{}", mode.name());
            // Degenerate sizes must not panic.
            viewer.paint(&mut CellGrid::new(1, 1));
            viewer.paint(&mut CellGrid::new(5, 0));
        }
    }

    #[test]
    fn dragging_turns_the_model_and_the_wheel_zooms() {
        let path = pyramid("mouse");
        let mut viewer =
            ModelViewer::new("p.obj".into(), load(&path).unwrap(), settings(Mode::Half));
        let (yaw, pitch, zoom) = (viewer.yaw, viewer.pitch, viewer.zoom);
        // Moving without a button does nothing.
        viewer.mouse(10, 10, MouseKind::Moved);
        assert_eq!((viewer.yaw, viewer.pitch), (yaw, pitch));
        viewer.mouse(10, 10, MouseKind::Down(MouseButton::Left));
        viewer.mouse(20, 12, MouseKind::Moved);
        assert!(viewer.yaw != yaw && viewer.pitch != pitch);
        assert!(!viewer.spinning, "grabbing it stops the spin");
        // Back where it started: the pointer is followed, not remembered from the first press.
        let (yaw, pitch) = (viewer.yaw, viewer.pitch);
        viewer.mouse(20, 12, MouseKind::Moved);
        assert_eq!((viewer.yaw, viewer.pitch), (yaw, pitch));
        viewer.mouse(20, 12, MouseKind::Up(MouseButton::Left));
        viewer.mouse(40, 30, MouseKind::Moved);
        assert_eq!((viewer.yaw, viewer.pitch), (yaw, pitch));
        viewer.mouse(1, 1, MouseKind::WheelUp);
        assert!(viewer.zoom < zoom);
        for _ in 0..100 {
            viewer.mouse(1, 1, MouseKind::WheelDown);
        }
        assert_eq!(viewer.zoom, ZOOM_RANGE.1);
        for _ in 0..200 {
            viewer.mouse(1, 1, MouseKind::WheelUp);
        }
        assert_eq!(viewer.zoom, ZOOM_RANGE.0);
        // Looking straight up or down stays short of the pole.
        viewer.orbit(0.0, 100.0);
        assert!(viewer.pitch < FRAC_PI_2);
    }

    #[test]
    fn zooming_out_makes_the_model_smaller_on_screen() {
        let path = pyramid("size");
        let mut viewer =
            ModelViewer::new("p.obj".into(), load(&path).unwrap(), settings(Mode::Half));
        // The pyramid is the only red thing: the sky is blue grey.
        let red = |viewer: &mut ModelViewer| {
            viewer.paint(&mut CellGrid::new(60, 20));
            let picture = &viewer.picture;
            (0..picture.height() as i32)
                .flat_map(|y| (0..picture.width() as i32).map(move |x| (x, y)))
                .filter_map(|(x, y)| picture.get(x, y))
                .filter(|p| u16::from(p.r) > 2 * u16::from(p.g))
                .count()
        };
        let fitted = red(&mut viewer);
        assert!(fitted > 100, "{fitted}");
        for _ in 0..7 {
            viewer.mouse(1, 1, MouseKind::WheelDown);
        }
        // Seven steps are about twice as far: about a quarter of the pixels.
        let far = red(&mut viewer);
        assert!(far > 0 && far * 3 < fitted, "{far} of {fitted}");
    }

    #[test]
    fn keys_change_the_view() {
        let path = pyramid("keys");
        let mut viewer =
            ModelViewer::new("p.obj".into(), load(&path).unwrap(), settings(Mode::Half));
        viewer.key(Key::Char('6'), KeyKind::Press);
        assert_eq!(viewer.settings.mode, Mode::Octant);
        viewer.key(Key::Char('w'), KeyKind::Press);
        assert!(
            viewer.scene.meshes[0]
                .material
                .as_ref()
                .is_some_and(|m| m.wireframe)
        );
        viewer.key(Key::Char('w'), KeyKind::Press);
        assert!(viewer.scene.meshes[0].material.is_none());
        let yaw = viewer.yaw;
        viewer.key(Key::Right, KeyKind::Repeat);
        assert!(viewer.yaw > yaw);
        viewer.key(Key::Char('r'), KeyKind::Press);
        assert!(viewer.spinning);
        viewer.key(Key::Char('8'), KeyKind::Press);
        assert!(viewer.status(120).contains("cannot show real pictures"));
        viewer.graphics = Some(Graphics {
            protocol: te_term::Protocol::Sixel,
            cell: (10, 20),
            colors: 256,
            max_size: None,
        });
        viewer.key(Key::Char('8'), KeyKind::Press);
        assert_eq!(viewer.settings.mode, Mode::Pixel);
        let mut grid = CellGrid::new(30, 9);
        let picture = viewer.paint(&mut grid).unwrap();
        assert_eq!((picture.cols, picture.rows), (30, 9));
        let shown = te_gfx::pixel::decode::sixel(&picture.data).unwrap();
        assert_eq!((shown.width(), shown.height()), (300, 180));
        assert!(viewer.status(200).contains("pixel (sixel)"));
        viewer.key(Key::Char('6'), KeyKind::Press);
        viewer.key(Key::Char('d'), KeyKind::Press);
        viewer.key(Key::Char('c'), KeyKind::Press);
        assert_eq!(viewer.settings.dither, Dither::Bayer4);
        assert_eq!(viewer.settings.colors, ColorDepth::Palette256);
        // The way out stays visible in a narrow terminal.
        for cols in [60, 80, 120, 200] {
            let status = viewer.status(cols);
            assert!(status.contains("Q quit"), "{status}");
            assert!(
                status.chars().count() <= usize::from(cols),
                "{cols}: {status}"
            );
        }
        // Wide letters take two cells each.
        viewer.name = format!("{}.obj", "写真".repeat(14));
        for cols in [60, 80, 120] {
            let mut grid = CellGrid::new(cols, 1);
            grid.put_text(0, 0, &viewer.status(cols), Default::default());
            let shown: String = grid.cells().iter().map(|c| c.ch).collect();
            assert!(shown.contains("Q quit"), "{cols}: {shown}");
        }
        assert_eq!(viewer.key(Key::Char('q'), KeyKind::Press), Control::Quit);
        assert_eq!(viewer.key(Key::Esc, KeyKind::Press), Control::Quit);
    }

    #[test]
    fn it_runs_in_a_headless_terminal_and_a_still_model_sends_nothing() {
        let path = pyramid("headless");
        let mut viewer = ModelViewer::new(
            "p.obj".into(),
            load(&path).unwrap(),
            settings(Mode::Sextant),
        );
        let mut backend = HeadlessBackend::new(60, 20);
        for event in [
            Event::Mouse(te_term::MouseEvent {
                col: 5,
                row: 5,
                kind: MouseKind::Down(MouseButton::Left),
            }),
            Event::Mouse(te_term::MouseEvent {
                col: 15,
                row: 8,
                kind: MouseKind::Moved,
            }),
            Event::Key(KeyEvent::press(Key::Char('2'))),
        ] {
            backend.push_event(event);
        }
        let options = RunOptions {
            fps: 0,
            max_frames: Some(6),
            max_duration: None,
        };
        let stats = run(&mut backend, &mut viewer, options).unwrap();
        // The drag stopped the spin, so only the first of the six frames reaches the terminal.
        assert_eq!((stats.frames, backend.frames()), (6, 1));
        let screen = backend.screen();
        assert_ne!(screen, &CellGrid::new(60, 20));
        let bar: String = (0..60)
            .map(|c| screen.get(c, 19).map_or(' ', |cell| cell.ch))
            .collect();
        assert!(bar.contains("p.obj") && bar.contains("half"), "{bar}");
        assert!(viewer.status(200).contains("6 triangles"));
    }

    #[test]
    fn a_model_of_any_size_anywhere_is_seen_the_same() {
        let dir = std::env::temp_dir().join(format!("tern-view-model-far-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The same pyramid, `scale` times as big and moved `away` along every axis.
        let picture = |scale: f64, away: f64| {
            let points = [
                [-1.0, 0.0, -1.0],
                [1.0, 0.0, -1.0],
                [1.0, 0.0, 1.0],
                [-1.0, 0.0, 1.0],
                [0.0, 1.5, 0.0],
            ];
            let mut obj: String = points
                .iter()
                .map(|p| {
                    let [x, y, z] = p.map(|c: f64| c * scale + away);
                    format!("v {x} {y} {z}\n")
                })
                .collect();
            obj += "f 1 2 5\nf 2 3 5\nf 3 4 5\nf 4 1 5\nf 1 4 3 2\n";
            std::fs::write(dir.join("p.obj"), obj).unwrap();
            let model = load(&dir.join("p.obj")).unwrap();
            let mut viewer = ModelViewer::new("p.obj".into(), model, settings(Mode::Half));
            viewer.paint(&mut CellGrid::new(60, 20));
            viewer.picture.clone()
        };
        let usual = picture(1.0, 0.0);
        let empty = picture(1.0, 0.0).pixels()[0];
        assert!(usual.pixels().iter().any(|&p| p != empty), "nothing drawn");
        for (scale, away) in [
            (1e-7, 0.0),
            (1e20, 0.0),
            (1e37, 0.0),
            (1.0, 1e7),
            (0.001, -5e8),
        ] {
            let other = picture(scale, away);
            let differ = usual
                .pixels()
                .iter()
                .zip(other.pixels())
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                differ * 100 < usual.pixels().len(),
                "scale {scale}, moved {away}: {differ} pixels differ"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
