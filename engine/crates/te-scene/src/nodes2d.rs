//! The 2D nodes. Positions are in pixels, with Y growing downward.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::DVec2;
use te_gfx::sprite::SpriteSheet;
use te_gfx::{Framebuffer, Rgba};
use te_physics::Tile;
use te_term::{Color, Style};

use crate::draw::Painter;
use crate::tree::{NodeId, NodeKind, Place, StepContext, Transform2};

fn place2() -> Place {
    Place::D2(Transform2::default())
}

/// A node with a 2D position.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Node2D;

impl NodeKind for Node2D {
    fn type_name(&self) -> &'static str {
        "Node2D"
    }

    fn place(&self) -> Place {
        place2()
    }
}

/// A picture cut into frames, shared by the nodes that show it.
pub type Sheet = Arc<SpriteSheet>;

/// A whole picture as a sheet of one frame. `None` for an empty picture.
pub fn single_frame(image: Framebuffer) -> Option<Sheet> {
    let (w, h) = (image.width(), image.height());
    SpriteSheet::new(image, w, h).map(Arc::new)
}

/// A part of the picture with every channel multiplied by `tint`.
fn tinted(image: &Framebuffer, source: te_gfx::Rect, tint: Rgba) -> Framebuffer {
    let mut out = Framebuffer::new(source.w, source.h);
    let mix = |a: u8, b: u8| ((u16::from(a) * u16::from(b) + 127) / 255) as u8;
    let width = out.width().max(1) as usize;
    for (at, pixel) in out.pixels_mut().iter_mut().enumerate() {
        let p = image.pget(
            source.x + (at % width) as i32,
            source.y + (at / width) as i32,
        );
        *pixel = Rgba {
            r: mix(p.r, tint.r),
            g: mix(p.g, tint.g),
            b: mix(p.b, tint.b),
            a: mix(p.a, tint.a),
        };
    }
    out
}

/// One frame of a sheet, drawn as the node is placed.
fn draw_frame(
    painter: &mut Painter<'_>,
    sheet: &SpriteSheet,
    frame: u32,
    centered: bool,
    flip: (bool, bool),
    tint: Rgba,
) {
    let Some(source) = sheet.frame(frame) else {
        return;
    };
    let center = if centered {
        DVec2::ZERO
    } else {
        DVec2::new(f64::from(source.w), f64::from(source.h)) * 0.5
    };
    if tint == Rgba::WHITE {
        painter.picture(sheet.image(), source, center, flip, 1.0);
    } else {
        // Only the frame that shows is tinted, not the whole sheet.
        let part = tinted(sheet.image(), source, tint);
        let whole = te_gfx::Rect::new(0, 0, part.width(), part.height());
        painter.picture(&part, whole, center, flip, 1.0);
    }
}

/// A picture, or one frame of a sheet.
#[derive(Debug, Clone)]
pub struct Sprite {
    /// The sheet; `None` draws nothing.
    pub image: Option<Sheet>,
    /// Which frame of the sheet.
    pub frame: u32,
    /// Mirrored left to right.
    pub flip_x: bool,
    /// Mirrored top to bottom.
    pub flip_y: bool,
    /// Multiplies the picture.
    pub tint: Rgba,
    /// The position is the middle of the picture, not its top left corner.
    pub centered: bool,
}

impl Sprite {
    /// A centered sprite of a sheet, showing its first frame.
    pub fn new(image: Sheet) -> Self {
        Self {
            image: Some(image),
            ..Self::default()
        }
    }
}

impl Default for Sprite {
    fn default() -> Self {
        Self {
            image: None,
            frame: 0,
            flip_x: false,
            flip_y: false,
            tint: Rgba::WHITE,
            centered: true,
        }
    }
}

impl NodeKind for Sprite {
    fn type_name(&self) -> &'static str {
        "Sprite"
    }

    fn place(&self) -> Place {
        place2()
    }

    fn draw(&self, painter: &mut Painter<'_>) {
        if let Some(sheet) = &self.image {
            let flip = (self.flip_x, self.flip_y);
            draw_frame(painter, sheet, self.frame, self.centered, flip, self.tint);
        }
    }
}

/// One named animation: frames of a sheet shown at a speed.
#[derive(Debug, Clone)]
pub struct Animation {
    /// The sheet.
    pub sheet: Sheet,
    /// The frames, in order.
    pub frames: Vec<u32>,
    /// Frames per second.
    pub fps: f64,
}

/// A sprite that plays animations. They start over when they end, and `finished` is emitted each
/// time one ends.
#[derive(Debug, Clone)]
pub struct AnimatedSprite {
    /// The animations by name.
    pub animations: BTreeMap<String, Animation>,
    /// Mirrored left to right.
    pub flip_x: bool,
    /// Mirrored top to bottom.
    pub flip_y: bool,
    /// Multiplies the picture.
    pub tint: Rgba,
    /// The position is the middle of the picture, not its top left corner.
    pub centered: bool,
    current: String,
    /// Frames shown since the animation started over, with the part of the next one.
    elapsed: f64,
}

impl Default for AnimatedSprite {
    fn default() -> Self {
        Self {
            animations: BTreeMap::new(),
            flip_x: false,
            flip_y: false,
            tint: Rgba::WHITE,
            centered: true,
            current: String::new(),
            elapsed: 0.0,
        }
    }
}

impl AnimatedSprite {
    /// Starts the animation `name`, unless it is already playing. False if there is none.
    pub fn play(&mut self, name: &str) -> bool {
        if !self.animations.contains_key(name) {
            return false;
        }
        if self.current != name {
            name.clone_into(&mut self.current);
            self.elapsed = 0.0;
        }
        true
    }

    /// The animation being played ("" if none).
    pub fn current(&self) -> &str {
        &self.current
    }

    /// The frame of the sheet shown now.
    pub fn frame(&self) -> Option<u32> {
        let animation = self.animations.get(&self.current)?;
        let count = animation.frames.len();
        let index = (self.elapsed as usize).min(count.checked_sub(1)?);
        animation.frames.get(index).copied()
    }
}

impl NodeKind for AnimatedSprite {
    fn type_name(&self) -> &'static str {
        "AnimatedSprite"
    }

    fn place(&self) -> Place {
        place2()
    }

    fn step(&mut self, context: &mut StepContext<'_>, dt: f64) {
        let Some(animation) = self.animations.get(&self.current) else {
            return;
        };
        let count = animation.frames.len() as f64;
        if count == 0.0 || !animation.fps.is_finite() || animation.fps <= 0.0 {
            return;
        }
        // The small extra keeps a frame from lasting one step too long through rounding.
        self.elapsed += animation.fps * dt + 1.0e-9;
        if self.elapsed >= count {
            self.elapsed %= count;
            context.emit("finished");
        }
    }

    fn draw(&self, painter: &mut Painter<'_>) {
        let (Some(animation), Some(frame)) = (self.animations.get(&self.current), self.frame())
        else {
            return;
        };
        let flip = (self.flip_x, self.flip_y);
        draw_frame(
            painter,
            &animation.sheet,
            frame,
            self.centered,
            flip,
            self.tint,
        );
    }
}

/// Where the text of a label sits relative to its position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// Starts there.
    #[default]
    Left,
    /// Is centered there.
    Center,
    /// Ends there.
    Right,
}

/// A line or more of text in the world: in cells, sharp, or with the pixel font.
#[derive(Debug, Clone, Default)]
pub struct Label {
    /// The text; `\n` starts a new line.
    pub text: String,
    /// Color of the letters; white by default.
    pub fg: Option<Rgba>,
    /// Color behind them; by default the picture shows through.
    pub bg: Option<Rgba>,
    /// Alignment.
    pub align: Align,
    /// Draw with the pixel font instead of cells.
    pub pixel_font: bool,
}

impl Label {
    /// A label with this text.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

impl NodeKind for Label {
    fn type_name(&self) -> &'static str {
        "Label"
    }

    fn place(&self) -> Place {
        place2()
    }

    fn draw(&self, painter: &mut Painter<'_>) {
        let at = painter.transform.translation;
        if !at.is_finite() {
            return;
        }
        let fg = self.fg.unwrap_or(Rgba::WHITE);
        // The size of a cell in pixels, from the screen: it is not the same in every mode.
        let cells = (painter.screen.cols(), painter.screen.rows());
        if cells.0 == 0 || cells.1 == 0 {
            return;
        }
        let cell = DVec2::new(
            f64::from(painter.screen.width()) / f64::from(cells.0),
            f64::from(painter.screen.height()) / f64::from(cells.1),
        );
        for (n, line) in self.text.lines().enumerate() {
            let length = line.chars().count();
            // The pixel font is 8 pixels wide per letter.
            let wide = if self.pixel_font { 8.0 } else { cell.x };
            let shift = match self.align {
                Align::Left => 0.0,
                Align::Center => length as f64 * wide * 0.5,
                Align::Right => length as f64 * wide,
            };
            if self.pixel_font {
                let y = at.y.round() as i32 + n as i32 * 8;
                let x = (at.x - shift).round() as i32;
                painter.screen.canvas.pixel_text(x, y, line, fg, 1);
                continue;
            }
            // To the nearest pixel first, as pictures are placed.
            let col = ((at.x - shift).round() / cell.x).floor();
            let row = (at.y.round() / cell.y).floor() + n as f64;
            let rows = f64::from(painter.screen.rows());
            if row < 0.0 || row >= rows || col >= f64::from(painter.screen.cols()) {
                continue;
            }
            // Letters left of the screen are cut off.
            let skip = (-col).max(0.0) as usize;
            let visible: String = line.chars().skip(skip).collect();
            let color = |c: Rgba| Color::Rgb(c.r, c.g, c.b);
            let style = Style {
                fg: color(fg),
                bg: self.bg.map_or(Color::Default, color),
                ..Style::default()
            };
            painter
                .screen
                .text(col.max(0.0) as u16, row as u16, visible, style);
        }
    }
}

/// A grid of tiles taken from a sheet. Tiles whose number is in `solid_ids` are walls.
#[derive(Debug, Clone)]
pub struct TileMap {
    /// The pictures: tile number `n` is frame `n` of the sheet. Without one the map is not drawn
    /// and collides with nothing.
    pub tileset: Option<Sheet>,
    /// Numbers of the tiles that collide.
    pub solid_ids: BTreeSet<u32>,
    /// Numbers of the tiles that are slopes (not part of the script API).
    pub slopes: BTreeMap<u32, Tile>,
    /// Collision layer.
    pub layer: u32,
    cells: BTreeMap<(i32, i32), u32>,
    revision: u64,
}

impl TileMap {
    /// An empty map drawn with `tileset`.
    pub fn new(tileset: Sheet) -> Self {
        Self {
            tileset: Some(tileset),
            ..Self::default()
        }
    }
}

impl Default for TileMap {
    /// An empty map with no tileset yet.
    fn default() -> Self {
        Self {
            tileset: None,
            solid_ids: BTreeSet::new(),
            slopes: BTreeMap::new(),
            layer: 1,
            cells: BTreeMap::new(),
            revision: 0,
        }
    }
}

impl TileMap {
    /// Number of filled cells.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Whether no cell is filled.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Puts tile `id` in a cell, or empties it with `None`.
    pub fn set(&mut self, cx: i32, cy: i32, id: Option<u32>) {
        // Counted over all maps, so that two different maps never have the same revision.
        static REVISIONS: AtomicU64 = AtomicU64::new(0);
        self.revision = REVISIONS.fetch_add(1, Ordering::Relaxed) + 1;
        match id {
            Some(id) => self.cells.insert((cx, cy), id),
            None => self.cells.remove(&(cx, cy)),
        };
    }

    /// The tile of a cell.
    pub fn get(&self, cx: i32, cy: i32) -> Option<u32> {
        self.cells.get(&(cx, cy)).copied()
    }

    /// Changes whenever the cells do, also when the map is replaced by another one.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Width and height of one tile.
    pub fn tile_size(&self) -> DVec2 {
        self.tileset.as_ref().map_or(DVec2::ZERO, |sheet| {
            DVec2::new(
                f64::from(sheet.frame_width()),
                f64::from(sheet.frame_height()),
            )
        })
    }

    /// What a cell is to collisions.
    pub fn collision(&self, cx: i32, cy: i32) -> Tile {
        let Some(id) = self.get(cx, cy) else {
            return Tile::Empty;
        };
        match self.slopes.get(&id) {
            Some(&slope) => slope,
            None if self.solid_ids.contains(&id) => Tile::Solid,
            None => Tile::Empty,
        }
    }

    /// The filled cells, in order of column and then row.
    pub fn filled(&self) -> impl Iterator<Item = ((i32, i32), u32)> + '_ {
        self.cells.iter().map(|(&cell, &id)| (cell, id))
    }
}

impl NodeKind for TileMap {
    fn type_name(&self) -> &'static str {
        "TileMap"
    }

    fn place(&self) -> Place {
        place2()
    }

    fn draw(&self, painter: &mut Painter<'_>) {
        // Tiles are not turned: only the position and the scale of the map and the camera.
        let origin = painter.transform.translation;
        let x = painter.transform.matrix2.x_axis.length();
        let y = painter.transform.matrix2.y_axis.length();
        let tile = self.tile_size() * DVec2::new(x, y);
        let Some(tileset) = &self.tileset else {
            return;
        };
        if !(origin.is_finite() && tile.x >= 0.5 && tile.y >= 0.5) {
            return;
        }
        let screen = DVec2::new(
            f64::from(painter.screen.width()),
            f64::from(painter.screen.height()),
        );
        let first = (-origin / tile).floor();
        let last = ((screen - origin) / tile).floor();
        for (&(cx, cy), &id) in self.cells.range((first.x as i32, i32::MIN)..) {
            if f64::from(cx) > last.x {
                break;
            }
            if f64::from(cy) < first.y || f64::from(cy) > last.y {
                continue;
            }
            let Some(source) = tileset.frame(id) else {
                continue;
            };
            // Both edges are rounded, so that no gap opens between tiles.
            let cell = DVec2::new(f64::from(cx), f64::from(cy));
            let from = (origin + cell * tile).round();
            let to = (origin + (cell + 1.0) * tile).round();
            let size = to - from;
            let options = te_gfx::blit::BlitOptions {
                size: Some((size.x as u32, size.y as u32)),
                src: Some(source),
                filter: crate::draw::filter(source, size.x as u32, size.y as u32),
                ..Default::default()
            };
            painter
                .screen
                .canvas
                .image(tileset.image(), from.x as i32, from.y as i32, &options);
        }
    }
}

/// The 2D camera: the middle of the screen shows its position. Without one, the world and the
/// screen are the same.
#[derive(Debug, Clone, PartialEq)]
pub struct Camera2D {
    /// Magnification.
    pub zoom: f64,
    /// Area of the world, from and to, that the view stays inside.
    pub limits: Option<(DVec2, DVec2)>,
    target: Option<NodeId>,
    smooth: f64,
    shake: f64,
    shake_left: f64,
    shake_total: f64,
    steps: u32,
    offset: DVec2,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            limits: None,
            target: None,
            smooth: 0.0,
            shake: 0.0,
            shake_left: 0.0,
            shake_total: 0.0,
            steps: 0,
            offset: DVec2::ZERO,
        }
    }
}

impl Camera2D {
    /// Follows a node. `smooth` is how quickly it catches up (0 = at once).
    pub fn follow(&mut self, target: NodeId, smooth: f64) {
        self.target = Some(target);
        self.smooth = smooth;
    }

    /// Stops following.
    pub fn unfollow(&mut self) {
        self.target = None;
    }

    /// Shakes by up to `amount` pixels for `duration` seconds, fading out.
    pub fn shake(&mut self, amount: f64, duration: f64) {
        self.shake = amount.max(0.0);
        self.shake_left = duration.max(0.0);
        self.shake_total = self.shake_left;
    }

    /// How far the shake has the view moved.
    pub fn offset(&self) -> DVec2 {
        self.offset
    }
}

impl NodeKind for Camera2D {
    fn type_name(&self) -> &'static str {
        "Camera2D"
    }

    fn place(&self) -> Place {
        place2()
    }

    fn step(&mut self, context: &mut StepContext<'_>, dt: f64) {
        if let Some(target) = self.target.filter(|&t| context.tree.contains(t)) {
            let from = context.tree.global_position2(context.node);
            let mut to = context.tree.global_position2(target);
            if self.smooth > 0.0 {
                to = from + (to - from) * (1.0 - libm::exp(-self.smooth * dt));
            }
            if let Some((low, high)) = self.limits {
                to = to.min(high).max(low);
            }
            context.tree.set_global_position2(context.node, to);
        }
        self.offset = DVec2::ZERO;
        if self.shake_left > 0.0 {
            self.shake_left -= dt;
            self.steps = self.steps.wrapping_add(1);
            let strength = self.shake * (self.shake_left / self.shake_total).clamp(0.0, 1.0);
            // Turning by the golden angle each step: no two in a row look alike.
            let angle = f64::from(self.steps) * 2.399_963;
            self.offset = DVec2::new(libm::cos(angle), libm::sin(angle)) * strength;
        }
    }
}

/// One particle, in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Particle {
    position: DVec2,
    velocity: DVec2,
    age: f64,
}

/// Largest number of particles of one node.
const MOST_PARTICLES: usize = 10_000;

/// Many small dots thrown from the node.
#[derive(Debug, Clone, PartialEq)]
pub struct Particles {
    /// How many are alive while emitting.
    pub amount: usize,
    /// Seconds each one lasts.
    pub lifetime: f64,
    /// Speed at birth, in pixels per second.
    pub velocity: DVec2,
    /// Angle over which the directions vary, in radians.
    pub spread: f64,
    /// Acceleration.
    pub gravity: DVec2,
    /// Colors over the life of a particle.
    pub color_ramp: Vec<Rgba>,
    /// Keeps making particles.
    pub emitting: bool,
    /// Side of each particle in pixels.
    pub size: u32,
    alive: Vec<Particle>,
    owed: f64,
    burst: usize,
    seed: u64,
}

impl Default for Particles {
    fn default() -> Self {
        Self {
            amount: 32,
            lifetime: 1.0,
            velocity: DVec2::new(0.0, -40.0),
            spread: 0.8,
            gravity: DVec2::new(0.0, 80.0),
            color_ramp: vec![Rgba::WHITE],
            emitting: true,
            size: 1,
            alive: Vec::new(),
            owed: 0.0,
            burst: 0,
            seed: 0x2545_f491_4f6c_dd1d,
        }
    }
}

impl Particles {
    /// Throws `n` particles at once in the next step.
    pub fn burst(&mut self, n: usize) {
        self.burst = self.burst.saturating_add(n).min(MOST_PARTICLES);
    }

    /// Particles alive now.
    pub fn count(&self) -> usize {
        self.alive.len()
    }

    /// A number from 0 to 1, the same sequence in every run.
    fn chance(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl NodeKind for Particles {
    fn type_name(&self) -> &'static str {
        "Particles"
    }

    fn place(&self) -> Place {
        place2()
    }

    fn step(&mut self, context: &mut StepContext<'_>, dt: f64) {
        for p in &mut self.alive {
            p.velocity += self.gravity * dt;
            p.position += p.velocity * dt;
            p.age += dt;
        }
        let lifetime = self.lifetime;
        self.alive.retain(|p| p.age < lifetime);
        let amount = self.amount.min(MOST_PARTICLES);
        let mut born = 0;
        if self.emitting && lifetime > 0.0 {
            self.owed += amount as f64 * dt / lifetime;
            born = (self.owed as usize).min(amount.saturating_sub(self.alive.len()));
            // A lifetime next to nothing makes this endless, and its fraction not a number.
            self.owed = if self.owed.is_finite() {
                self.owed.fract()
            } else {
                0.0
            };
        }
        born += std::mem::take(&mut self.burst);
        let from = context.tree.global_position2(context.node);
        for _ in 0..born.min(MOST_PARTICLES - self.alive.len()) {
            let turn = (self.chance() - 0.5) * self.spread;
            let speed = 0.6 + 0.4 * self.chance();
            let (sin, cos) = (libm::sin(turn), libm::cos(turn));
            let v = self.velocity * speed;
            self.alive.push(Particle {
                position: from,
                velocity: DVec2::new(v.x * cos - v.y * sin, v.x * sin + v.y * cos),
                age: 0.0,
            });
        }
    }

    fn draw(&self, painter: &mut Painter<'_>) {
        let Some(&last) = self.color_ramp.last() else {
            return;
        };
        for p in &self.alive {
            let at = (p.age / self.lifetime * self.color_ramp.len() as f64) as usize;
            let color = self.color_ramp.get(at).copied().unwrap_or(last);
            painter.dot(p.position, self.size.min(64), color);
        }
    }
}
