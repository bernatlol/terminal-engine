//! A renderer in the style of Wolfenstein 3D for maps made of square cells: one ray per column of
//! the picture finds the wall, and floors, ceilings and flat figures are drawn around it.
//!
//! It takes the same camera, lights, fog, sky and billboards as the triangle renderer. Cell
//! (`x`, `z`) of the map covers `x..x + 1` by `z..z + 1` of the world, walls go from height 0 to
//! height 1 and the eye is somewhere in between. Turning is exact; looking up and down slides the
//! picture, as in the games of that time, so walls stay upright. Roll is ignored.

use std::sync::Arc;

use glam::{Vec2, Vec3};
use rayon::prelude::*;
use te_gfx::{Framebuffer, Rgba};

use crate::camera::Viewport;
use crate::light::{Lighting, factors};
use crate::render::far_to_near;
use crate::scene::Scene;
use crate::texture::Texture;

/// Most cells a ray walks through.
const MAX_STEPS: u32 = 4096;

/// A level seen from above: a grid of cells, each empty (0) or holding a wall (1 to 255).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridMap {
    width: u32,
    depth: u32,
    cells: Vec<u8>,
}

impl GridMap {
    /// An empty map of `width` cells along X and `depth` cells along Z (at most 4096 each).
    pub fn new(width: u32, depth: u32) -> Self {
        let (width, depth) = (width.min(4096), depth.min(4096));
        Self {
            width,
            depth,
            cells: vec![0; width as usize * depth as usize],
        }
    }

    /// A map from text: each line is a row of cells with the same Z, the first one at Z = 0, and
    /// `wall` says what each character stands for. Short lines end in empty cells.
    pub fn from_rows(rows: &[&str], wall: impl Fn(char) -> u8) -> Self {
        let width = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
        let mut map = Self::new(width as u32, rows.len() as u32);
        for (z, row) in (0..).zip(rows) {
            for (x, c) in (0..).zip(row.chars()) {
                map.set(x, z, wall(c));
            }
        }
        map
    }

    /// Cells along X.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Cells along Z.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// What is in a cell. Everything outside the map is wall 1.
    #[inline]
    pub fn get(&self, x: i32, z: i32) -> u8 {
        if x < 0 || z < 0 || x as u32 >= self.width || z as u32 >= self.depth {
            1
        } else {
            self.cells[z as usize * self.width as usize + x as usize]
        }
    }

    /// Changes a cell of the map. Ignored outside.
    pub fn set(&mut self, x: i32, z: i32, wall: u8) {
        if x >= 0 && z >= 0 && (x as u32) < self.width && (z as u32) < self.depth {
            self.cells[z as usize * self.width as usize + x as usize] = wall;
        }
    }

    /// `true` if a square of half side `radius` around (`x`, `z`) touches a wall.
    fn blocked(&self, x: f32, z: f32, radius: f32) -> bool {
        let cells = |v: f32| (v - radius).floor() as i32..=(v + radius).floor() as i32;
        cells(z).any(|cz| cells(x).any(|cx| self.get(cx, cz) != 0))
    }

    /// Where something of half side `radius` (below 0.5) at `from` ends up when it tries to move by
    /// `movement`: walls stop it, and it slides along them. The height does not matter.
    pub fn slide(&self, from: Vec3, movement: Vec3, radius: f32) -> Vec3 {
        let radius = radius.clamp(0.01, 0.49);
        // Small steps, so that nothing jumps through a wall.
        let steps = (movement.length() / radius).ceil().clamp(1.0, 1000.0);
        let step = movement / steps;
        let mut at = from;
        for _ in 0..steps as u32 {
            at.x += self.reach(at.x, step.x, |x| self.blocked(x, at.z, radius));
            at.z += self.reach(at.z, step.z, |z| self.blocked(at.x, z, radius));
        }
        at
    }

    /// How much of `delta` can be added to `from` before `blocked` says so: all of it, or as close
    /// to the wall as a few halvings get.
    fn reach(&self, from: f32, delta: f32, blocked: impl Fn(f32) -> bool) -> f32 {
        if delta == 0.0 || !blocked(from + delta) {
            return delta;
        }
        let (mut free, mut stuck) = (0.0, 1.0);
        for _ in 0..8 {
            let middle = (free + stuck) * 0.5;
            if blocked(from + delta * middle) {
                stuck = middle;
            } else {
                free = middle;
            }
        }
        delta * free
    }
}

/// What a wall, a floor or a ceiling is covered with.
#[derive(Debug, Clone)]
pub enum Paint {
    /// One color.
    Color(Rgba),
    /// A picture, once per cell.
    Texture(Arc<Texture>),
}

/// Covers a wall that has nothing else to be covered with.
const PLAIN: Paint = Paint::Color(Rgba::WHITE);

impl Paint {
    /// The color at (`u`, `v`) where one pixel of the picture spans `cells` cells of the map.
    #[inline]
    fn at(&self, u: f32, v: f32, cells: f32) -> Vec3 {
        let c = match self {
            Paint::Color(c) => *c,
            Paint::Texture(t) => {
                let texels = cells * t.width() as f32;
                t.sample(u, v, t.level_for(texels * texels))
            }
        };
        Vec3::new(f32::from(c.r), f32::from(c.g), f32::from(c.b))
    }
}

/// The wall seen in one column of the picture.
#[derive(Debug, Clone, Copy, Default)]
struct Column {
    /// Distance to the wall, measured along the view direction. Infinite without one.
    distance: f32,
    /// First and one past the last picture row of the wall.
    top: f32,
    bottom: f32,
    /// Across the face of the wall, from its left.
    u: f32,
    wall: u8,
    /// Which way the face looks.
    normal: Vec3,
}

/// A billboard as it falls on the picture.
struct Figure<'a> {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    distance: f32,
    tint: Rgba,
    texture: &'a Texture,
}

/// Draws grid maps. Keep one and reuse it.
#[derive(Debug, Clone)]
pub struct Raycaster {
    /// Cell value `n` is covered with `walls[n - 1]`, starting over past the end.
    pub walls: Vec<Paint>,
    /// The floor.
    pub floor: Paint,
    /// The ceiling, or `None` to see the sky.
    pub ceiling: Option<Paint>,
    /// In scenes without lights, how much darker the walls that face along X are, so that corners
    /// show (1 = the same).
    pub side_shade: f32,
    columns: Vec<Column>,
}

impl Default for Raycaster {
    fn default() -> Self {
        Self {
            walls: vec![Paint::Color(Rgba::rgb(170, 170, 170))],
            floor: Paint::Color(Rgba::rgb(70, 66, 60)),
            ceiling: None,
            side_shade: 0.7,
            columns: Vec::new(),
        }
    }
}

/// The view, worked out once per picture.
struct View {
    eye: Vec3,
    /// Directions on the ground, one unit long.
    forward: Vec2,
    right: Vec2,
    /// Tangent of half the horizontal field of view.
    tangent: f32,
    /// Picture rows per unit of height at distance 1.
    focal: f32,
    /// Picture row level with the eye.
    horizon: f32,
    width: f32,
}

impl View {
    /// How far to the side column `x` looks, at distance 1.
    #[inline]
    fn across(&self, x: usize) -> f32 {
        ((x as f32 + 0.5) / self.width * 2.0 - 1.0) * self.tangent
    }

    /// The ray of a column on the ground: one unit long along the view direction.
    #[inline]
    fn ray(&self, x: usize) -> Vec2 {
        self.forward + self.right * self.across(x)
    }

    /// Walks the grid along the ray of column `x` up to the first wall.
    fn cast(&self, map: &GridMap, x: usize, far: f32) -> Column {
        let ray = self.ray(x);
        let start = Vec2::new(self.eye.x, self.eye.z);
        let mut cell = [start.x.floor() as i32, start.y.floor() as i32];
        let step = [ray.x, ray.y].map(|d| if d < 0.0 { -1 } else { 1 });
        // Distance along the ray between two grid lines, and to the first one.
        let between = [ray.x, ray.y].map(|d| {
            if d == 0.0 {
                f32::INFINITY
            } else {
                (1.0 / d).abs()
            }
        });
        let mut next = [0, 1].map(|i| {
            let (p, d) = (start[i], ray[i]);
            if d == 0.0 {
                f32::INFINITY
            } else if d < 0.0 {
                (p - p.floor()) * between[i]
            } else {
                (p.floor() + 1.0 - p) * between[i]
            }
        });
        let mut column = Column {
            distance: f32::INFINITY,
            top: self.horizon,
            bottom: self.horizon,
            ..Column::default()
        };
        for _ in 0..MAX_STEPS {
            let axis = usize::from(next[1] < next[0]);
            let distance = next[axis];
            if distance > far {
                break;
            }
            cell[axis] = cell[axis].saturating_add(step[axis]);
            next[axis] += between[axis];
            let wall = map.get(cell[0], cell[1]);
            if wall == 0 {
                continue;
            }
            let distance = distance.max(1e-4);
            let hit = start + ray * distance;
            let along = if axis == 0 { hit.y } else { hit.x };
            let along = along - along.floor();
            // Left to right as seen by someone facing the wall.
            let mirrored = if axis == 0 { ray.x < 0.0 } else { ray.y > 0.0 };
            column = Column {
                distance,
                top: self.horizon - (1.0 - self.eye.y) * self.focal / distance,
                bottom: self.horizon + self.eye.y * self.focal / distance,
                u: if mirrored { 1.0 - along } else { along },
                wall,
                normal: if axis == 0 {
                    Vec3::X * -(step[0] as f32)
                } else {
                    Vec3::Z * -(step[1] as f32)
                },
            };
            break;
        }
        column
    }
}

impl Raycaster {
    /// A raycaster with plain gray walls.
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws `map` over `target`, whose pixels are `pixel_aspect` times as wide as tall on screen,
    /// as seen by the camera of `scene`. Where there is neither wall, floor, ceiling nor sky, the
    /// target keeps what it had. Only its clip rectangle is changed.
    pub fn render(
        &mut self,
        map: &GridMap,
        scene: &Scene,
        target: &mut Framebuffer,
        pixel_aspect: f32,
    ) {
        let (width, height) = (target.width(), target.height());
        if width == 0 || height == 0 {
            return;
        }
        let camera = &scene.camera;
        let viewport = Viewport::new(width, height, pixel_aspect);
        let tangents = camera.half_tangents(viewport);
        let (near, far) = camera.range();
        let (sin, cos) = libm::sincosf(camera.rotation.y);
        let focal = height as f32 * 0.5 / tangents.y;
        let pitch = camera.rotation.x.clamp(-1.2, 1.2);
        let view = View {
            eye: Vec3::new(
                camera.position.x,
                camera.position.y.clamp(0.02, 0.98),
                camera.position.z,
            ),
            forward: Vec2::new(-sin, -cos),
            right: Vec2::new(cos, -sin),
            tangent: tangents.x,
            focal,
            horizon: height as f32 * 0.5 + libm::tanf(pitch) * focal,
            width: width as f32,
        };
        self.columns.clear();
        self.columns
            .extend((0..width as usize).map(|x| view.cast(map, x, far)));

        let figures: Vec<Figure> = far_to_near(scene)
            .into_iter()
            .filter_map(|b| {
                let relative = Vec2::new(b.position.x - view.eye.x, b.position.z - view.eye.z);
                let distance = relative.dot(view.forward);
                if distance <= near || distance >= far {
                    return None;
                }
                let columns_per_unit = width as f32 * 0.5 / (view.tangent * distance);
                let middle = width as f32 * 0.5 + relative.dot(view.right) * columns_per_unit;
                let size = Vec2::new(
                    b.size.x * columns_per_unit,
                    b.size.y * view.focal / distance,
                );
                let center = view.horizon - (b.position.y - view.eye.y) * view.focal / distance;
                Some(Figure {
                    left: middle - size.x * 0.5,
                    top: center - size.y * 0.5,
                    width: size.x,
                    height: size.y,
                    distance,
                    tint: b.tint,
                    texture: &b.texture,
                })
            })
            .collect();

        let painter = Painter {
            raycaster: self,
            scene,
            view,
            lighting: Lighting::new(&scene.lights, scene.environment.ambient),
            far,
            figures,
        };
        let clip = target.clip();
        let rows = clip.y..clip.bottom() as i32;
        let columns = clip.x as usize..clip.right() as usize;
        target
            .pixels_mut()
            .par_chunks_mut(width as usize)
            .enumerate()
            .filter(|(y, _)| rows.contains(&(*y as i32)))
            .for_each(|(y, row)| painter.row(y, &mut row[columns.clone()], columns.start));
    }
}

/// What the rows of the picture are drawn from.
struct Painter<'a> {
    raycaster: &'a Raycaster,
    scene: &'a Scene,
    view: View,
    lighting: Lighting,
    far: f32,
    figures: Vec<Figure<'a>>,
}

impl Painter<'_> {
    /// Fades `color` by the fog at a point `distance` along the view, seen by a ray that goes
    /// `across` to the side and `up` for each unit of distance.
    #[inline]
    fn fogged(&self, color: Vec3, distance: f32, across: f32, up: f32) -> Vec3 {
        match &self.scene.environment.fog {
            Some(fog) => {
                let amount = fog.amount(distance * (1.0 + across * across + up * up).sqrt());
                color + (factors(fog.color) * 255.0 - color) * amount
            }
            None => color,
        }
    }

    /// Draws row `y`; `pixels` starts at column `first`.
    fn row(&self, y: usize, pixels: &mut [Rgba], first: usize) {
        let view = &self.view;
        let walls = &self.raycaster.walls;
        let ceiling = self.raycaster.ceiling.as_ref();
        let middle = y as f32 + 0.5;
        // How much the ray of this row goes up for each unit of distance.
        let up = (view.horizon - middle) / view.focal;
        // Distance at which this row meets the floor, or the ceiling.
        let flat = if up < 0.0 {
            view.eye.y / -up
        } else if up > 0.0 {
            (1.0 - view.eye.y) / up
        } else {
            f32::INFINITY
        };
        // Cells that one column spans there, to choose a mipmap.
        let spread = flat * view.tangent * 2.0 / view.width;
        for (x, pixel) in (first..).zip(pixels.iter_mut()) {
            let column = &self.raycaster.columns[x];
            let across = view.across(x);
            let ray = view.forward + view.right * across;
            let (base, point, normal, distance) = if middle >= column.top && middle < column.bottom
            {
                let height = view.eye.y + up * column.distance;
                let paint = walls
                    .get(usize::from(column.wall - 1) % walls.len().max(1))
                    .unwrap_or(&PLAIN);
                // A wall is one cell high.
                let base = paint.at(column.u, height, 1.0 / (column.bottom - column.top));
                let hit = Vec2::new(view.eye.x, view.eye.z) + ray * column.distance;
                let point = Vec3::new(hit.x, height, hit.y);
                (base, point, column.normal, column.distance)
            } else {
                let paint = if up < 0.0 {
                    Some(&self.raycaster.floor)
                } else {
                    ceiling
                };
                match paint.filter(|_| flat <= self.far) {
                    Some(paint) => {
                        let hit = Vec2::new(view.eye.x, view.eye.z) + ray * flat;
                        let v = if up < 0.0 { -hit.y } else { hit.y };
                        let base = paint.at(hit.x - hit.x.floor(), v - v.floor(), spread);
                        let height = if up < 0.0 { 0.0 } else { 1.0 };
                        let normal = if up < 0.0 { Vec3::Y } else { Vec3::NEG_Y };
                        (base, Vec3::new(hit.x, height, hit.y), normal, flat)
                    }
                    None => {
                        let direction = Vec3::new(ray.x, up, ray.y);
                        if let Some(sky) = self.scene.environment.sky.color(direction) {
                            *pixel = sky.over(*pixel);
                        }
                        continue;
                    }
                }
            };
            let light = if self.lighting.lit {
                self.lighting.at(point, normal)
            } else if normal.x != 0.0 {
                Vec3::splat(self.raycaster.side_shade)
            } else {
                Vec3::ONE
            };
            let color = self.fogged(base * light, distance, across, up);
            *pixel = to_rgba(color);
        }
        for figure in &self.figures {
            self.figure(figure, middle, up, pixels, first);
        }
    }

    /// The part of a billboard that falls on one row, where no wall, floor or ceiling hides it.
    fn figure(&self, figure: &Figure, middle: f32, up: f32, pixels: &mut [Rgba], first: usize) {
        let v = 1.0 - (middle - figure.top) / figure.height;
        if !(v > 0.0 && v <= 1.0) {
            return;
        }
        let height = self.view.eye.y + up * figure.distance;
        if height < 0.0 || (height > 1.0 && self.raycaster.ceiling.is_some()) {
            return;
        }
        // Columns whose center falls on the figure.
        let from = (figure.left - 0.5).ceil().max(first as f32) as usize;
        let to =
            ((figure.left + figure.width - 0.5).ceil().max(0.0) as usize).min(first + pixels.len());
        for x in from..to {
            if figure.distance >= self.raycaster.columns[x].distance {
                continue;
            }
            let u = (x as f32 + 0.5 - figure.left) / figure.width;
            let texels = figure.texture.width() as f32 / figure.width;
            let texel = figure
                .texture
                .sample(u, v, figure.texture.level_for(texels * texels));
            let alpha = u32::from(texel.a) * u32::from(figure.tint.a) / 255;
            if alpha == 0 {
                continue;
            }
            let tint = factors(figure.tint);
            let color =
                Vec3::new(f32::from(texel.r), f32::from(texel.g), f32::from(texel.b)) * tint;
            let color = to_rgba(self.fogged(color, figure.distance, self.view.across(x), up));
            let pixel = &mut pixels[x - first];
            *pixel = Rgba::new(color.r, color.g, color.b, alpha as u8).over(*pixel);
        }
    }
}

#[inline]
fn to_rgba(color: Vec3) -> Rgba {
    Rgba::rgb(
        (color.x + 0.5) as u8,
        (color.y + 0.5) as u8,
        (color.z + 0.5) as u8,
    )
}
