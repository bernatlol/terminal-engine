//! The triangle renderer.
//!
//! Vertices are moved to the screen, triangles are cut at the near plane and sorted into square
//! tiles, and the tiles are filled in parallel. Each tile has its own color and depth buffers and
//! draws its triangles in the order they were given, so the picture does not depend on how many
//! threads there are.

use std::sync::Arc;

use glam::{Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use rayon::prelude::*;
use te_gfx::{Framebuffer, Rgba};

use crate::camera::Viewport;
use crate::clip::{Vertex, clip_line, clip_triangle, invisible};
use crate::environment::{Fog, Sky};
use crate::light::{Lighting, factors};
use crate::material::{Material, Shading};
use crate::mesh::normal_matrix;
use crate::raster::Triangle;
use crate::scene::{Billboard, MeshInstance, Scene};
use crate::texture::Texture;

/// Side of a tile, in pixels.
const TILE: i32 = 32;

/// What the last picture was made of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderStats {
    /// Mesh instances in the scene.
    pub meshes: u32,
    /// Instances skipped because they were wholly out of view.
    pub culled: u32,
    /// Triangles of the instances that were not skipped.
    pub triangles: u32,
    /// Triangles filled on screen, after removing hidden faces and cutting.
    pub drawn: u32,
}

/// How the triangles of one material are colored.
struct Surface<'a> {
    /// Factors of the texture, or the color itself.
    color: Vec3,
    alpha: f32,
    /// Added at the end, from 0 to 255.
    emissive: Vec3,
    texture: Option<&'a Texture>,
    shading: Shading,
    double_sided: bool,
}

impl<'a> Surface<'a> {
    fn of(material: &'a Material, lit: bool) -> Self {
        Self {
            color: factors(material.color),
            alpha: 1.0,
            emissive: factors(material.emissive) * 255.0,
            texture: material.texture.as_deref(),
            shading: if lit {
                material.shading
            } else {
                Shading::Unlit
            },
            double_sided: material.double_sided,
        }
    }
}

/// A triangle on screen. Values that change across it are kept as the value at corner 0 and what
/// corners 1 and 2 add to it; all but the depth are divided by `w`, so that they can be blended on
/// screen and still follow the perspective.
struct Primitive {
    triangle: Triangle,
    surface: u32,
    depth: [f32; 3],
    /// `1 / w`.
    q: [f32; 3],
    uv: [Vec2; 3],
    color: [Vec3; 3],
    normal: [Vec3; 3],
    world: [Vec3; 3],
}

/// A line on screen.
struct Segment {
    from: Vec2,
    to: Vec2,
    depth: [f32; 2],
    color: Rgba,
}

/// Value at corner 0 and the differences of the other two.
#[inline]
fn spread<T: Copy + std::ops::Sub<Output = T>>(v: [T; 3]) -> [T; 3] {
    [v[0], v[1] - v[0], v[2] - v[0]]
}

#[inline]
fn blend_at<T>(v: &[T; 3], l1: f32, l2: f32) -> T
where
    T: Copy + std::ops::Add<Output = T> + std::ops::Mul<f32, Output = T>,
{
    v[0] + v[1] * l1 + v[2] * l2
}

/// What the camera does to a point after the clip coordinates.
#[derive(Clone, Copy)]
struct Screen {
    width: u32,
    height: u32,
    orthographic: bool,
    near: f32,
    far: f32,
    /// How much farther than the surface under it a line may be and still be drawn, in the depth of
    /// an orthographic view: the size of one pixel.
    line_slack: f32,
}

impl Screen {
    /// Position in pixels, the depth to compare (bigger is closer) and `1 / w`.
    #[inline]
    fn project(&self, clip: Vec4) -> (Vec2, f32, f32) {
        let q = 1.0 / clip.w;
        let ndc = clip.xyz() * q;
        let point = Vec2::new(
            (ndc.x + 1.0) * 0.5 * self.width as f32,
            (1.0 - ndc.y) * 0.5 * self.height as f32,
        );
        // Depth that changes evenly across the screen and is precise far away.
        let depth = if self.orthographic {
            1.0 - ndc.z
        } else {
            self.near * q
        };
        (point, depth, q)
    }

    /// The depth of an empty pixel: that of the far plane.
    fn empty(&self) -> f32 {
        if self.orthographic {
            0.0
        } else {
            self.near / self.far
        }
    }
}

/// Everything the tiles read.
struct Frame<'a> {
    screen: Screen,
    surfaces: &'a [Surface<'a>],
    primitives: &'a [Primitive],
    segments: &'a [Segment],
    lighting: Lighting,
    fog: Option<Fog>,
    sky: &'a Sky,
    /// Where the pixels of each column and row look, in camera coordinates at distance 1.
    columns: &'a [f32],
    rows: &'a [f32],
    forward: Vec3,
    right: Vec3,
    up: Vec3,
}

impl Frame<'_> {
    /// Distance from the camera of the point seen at pixel (`x`, `y`) with that depth.
    #[inline]
    fn distance(&self, x: i32, y: i32, depth: f32) -> f32 {
        let s = &self.screen;
        if s.orthographic {
            s.near + (1.0 - depth) * (s.far - s.near)
        } else {
            let (cx, cy) = (self.columns[x as usize], self.rows[y as usize]);
            s.near / depth * (1.0 + cx * cx + cy * cy).sqrt()
        }
    }

    #[inline]
    fn fogged(&self, color: Vec3, x: i32, y: i32, depth: f32) -> Vec3 {
        match &self.fog {
            Some(fog) => {
                let amount = fog.amount(self.distance(x, y, depth));
                color + (factors(fog.color) * 255.0 - color) * amount
            }
            None => color,
        }
    }

    /// Color (0 to 255) and opacity of a triangle at one pixel, or `None` where its texture has a
    /// hole.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn shade(
        &self,
        p: &Primitive,
        surface: &Surface,
        steps: (Vec2, Vec2),
        x: i32,
        y: i32,
        (l1, l2): (f32, f32),
        depth: f32,
        holes_below: u8,
    ) -> Option<(Vec3, f32)> {
        let w = 1.0 / blend_at(&p.q, l1, l2);
        let mut color = surface.color * 255.0;
        let mut alpha = surface.alpha;
        if let Some(texture) = surface.texture {
            let uv = blend_at(&p.uv, l1, l2) * w;
            let level = if texture.levels() > 1 {
                // How far the coordinates move from this pixel to its neighbors, in texels.
                let size = Vec2::new(texture.width() as f32, texture.height() as f32);
                let change = |step: Vec2| {
                    let uv_step = p.uv[1] * step.x + p.uv[2] * step.y;
                    let q_step = p.q[1] * step.x + p.q[2] * step.y;
                    ((uv_step - uv * q_step) * w * size).length_squared()
                };
                texture.level_for(change(steps.0).max(change(steps.1)))
            } else {
                0
            };
            let texel = texture.sample(uv.x, uv.y, level);
            if texel.a < holes_below {
                return None;
            }
            color = surface.color
                * Vec3::new(f32::from(texel.r), f32::from(texel.g), f32::from(texel.b));
            alpha *= f32::from(texel.a) / 255.0;
        }
        color *= blend_at(&p.color, l1, l2) * w;
        if surface.shading == Shading::Phong {
            let normal = blend_at(&p.normal, l1, l2).normalize_or_zero();
            let world = blend_at(&p.world, l1, l2) * w;
            color *= self.lighting.at(world, normal);
        }
        color += surface.emissive;
        Some((self.fogged(color, x, y, depth), alpha))
    }
}

#[inline]
fn to_rgba(color: Vec3) -> Rgba {
    // The cast saturates at 0 and 255.
    Rgba::rgb(
        (color.x + 0.5) as u8,
        (color.y + 0.5) as u8,
        (color.z + 0.5) as u8,
    )
}

/// A square of the picture with its own buffers.
struct Tile {
    /// `[x0, y0, x1, y1)`.
    area: [i32; 4],
    color: Vec<Rgba>,
    depth: Vec<f32>,
    solid: Vec<u32>,
    lines: Vec<u32>,
    blended: Vec<u32>,
}

impl Tile {
    fn new(area: [i32; 4]) -> Self {
        let size = ((area[2] - area[0]) * (area[3] - area[1])) as usize;
        Self {
            area,
            color: vec![Rgba::BLACK; size],
            depth: vec![0.0; size],
            solid: Vec::new(),
            lines: Vec::new(),
            blended: Vec::new(),
        }
    }

    #[inline]
    fn index(area: [i32; 4], x: i32, y: i32) -> usize {
        ((y - area[1]) * (area[2] - area[0]) + (x - area[0])) as usize
    }

    fn draw(&mut self, frame: &Frame, background: &[Rgba]) {
        let area = self.area;
        let width = (area[2] - area[0]) as usize;
        for (y, row) in (area[1]..area[3]).zip(self.color.chunks_mut(width)) {
            let start = y as usize * frame.screen.width as usize + area[0] as usize;
            row.copy_from_slice(&background[start..start + width]);
        }
        let empty = frame.screen.empty();
        self.depth.fill(empty);
        let Self {
            color,
            depth,
            solid,
            lines,
            blended,
            ..
        } = self;
        for &index in solid.iter() {
            let p = &frame.primitives[index as usize];
            let surface = &frame.surfaces[p.surface as usize];
            let steps = p.triangle.weight_steps();
            p.triangle.cover(area, |x, y, l1, l2| {
                let i = Self::index(area, x, y);
                let d = blend_at(&p.depth, l1, l2);
                if d > depth[i]
                    && let Some((c, _)) = frame.shade(p, surface, steps, x, y, (l1, l2), d, 128)
                {
                    color[i] = to_rgba(c);
                    depth[i] = d;
                }
            });
        }
        if !matches!(frame.sky, Sky::None) {
            for y in area[1]..area[3] {
                for x in area[0]..area[2] {
                    let i = Self::index(area, x, y);
                    if depth[i] != empty {
                        continue;
                    }
                    let direction = if frame.screen.orthographic {
                        frame.forward
                    } else {
                        frame.forward
                            + frame.right * frame.columns[x as usize]
                            + frame.up * frame.rows[y as usize]
                    };
                    if let Some(sky) = frame.sky.color(direction) {
                        color[i] = sky.over(color[i]);
                    }
                }
            }
        }
        for &index in lines.iter() {
            draw_segment(frame, &frame.segments[index as usize], area, color, depth);
        }
        for &index in blended.iter() {
            let p = &frame.primitives[index as usize];
            let surface = &frame.surfaces[p.surface as usize];
            let steps = p.triangle.weight_steps();
            p.triangle.cover(area, |x, y, l1, l2| {
                let i = Self::index(area, x, y);
                let d = blend_at(&p.depth, l1, l2);
                if d > depth[i]
                    && let Some((c, alpha)) = frame.shade(p, surface, steps, x, y, (l1, l2), d, 1)
                {
                    let a = (alpha * 255.0 + 0.5) as u8;
                    let c = to_rgba(c);
                    color[i] = Rgba::new(c.r, c.g, c.b, a).over(color[i]);
                    if a == 255 {
                        depth[i] = d;
                    }
                }
            });
        }
    }
}

/// One pixel per column (or per row, for steep lines), a little in front of what it lies on.
fn draw_segment(
    frame: &Frame,
    line: &Segment,
    area: [i32; 4],
    color: &mut [Rgba],
    depth: &mut [f32],
) {
    let steep = (line.to.y - line.from.y).abs() > (line.to.x - line.from.x).abs();
    let swap = |p: Vec2| if steep { Vec2::new(p.y, p.x) } else { p };
    let (mut from, mut to) = (swap(line.from), swap(line.to));
    let mut ends = line.depth;
    if from.x > to.x {
        std::mem::swap(&mut from, &mut to);
        ends.swap(0, 1);
    }
    let (low, high) = if steep {
        (area[1], area[3])
    } else {
        (area[0], area[2])
    };
    let first = (from.x.floor() as i32).max(low);
    let last = (to.x.floor() as i32).min(high - 1);
    let length = to.x - from.x;
    for major in first..=last {
        let t = if length > 0.0 {
            ((major as f32 + 0.5 - from.x) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let minor = (from.y + (to.y - from.y) * t).floor() as i32;
        let (x, y) = if steep {
            (minor, major)
        } else {
            (major, minor)
        };
        if x < area[0] || x >= area[2] || y < area[1] || y >= area[3] {
            continue;
        }
        let i = Tile::index(area, x, y);
        let d = ends[0] + (ends[1] - ends[0]) * t;
        // In perspective the depth is `near / z`, so this is 1% of the distance, about a pixel too.
        let slack = if frame.screen.orthographic {
            frame.screen.line_slack
        } else {
            d.abs() * 0.01
        };
        if d + slack + 1e-6 > depth[i] {
            let base = factors(line.color) * 255.0;
            let c = to_rgba(frame.fogged(base, x, y, d.max(1e-9)));
            color[i] = Rgba::new(c.r, c.g, c.b, line.color.a).over(color[i]);
            depth[i] = depth[i].max(d);
        }
    }
}

/// Draws scenes. Keep one and reuse it: it holds its buffers from one picture to the next.
#[derive(Default)]
pub struct Renderer {
    vertices: Vec<Vertex>,
    primitives: Vec<Primitive>,
    segments: Vec<Segment>,
    /// Indices of the primitives drawn first, and of those blended over them at the end.
    solid: Vec<u32>,
    blended: Vec<u32>,
    tiles: Vec<Tile>,
    size: (u32, u32),
    columns: Vec<f32>,
    rows: Vec<f32>,
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// What is needed to add the triangles of a scene.
struct Assembly<'a> {
    screen: Screen,
    view_projection: Mat4,
    lighting: &'a Lighting,
}

impl Renderer {
    /// A renderer with empty buffers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws `scene` over `target`, whose pixels are `pixel_aspect` times as wide as tall on screen.
    /// Where the scene has nothing and no sky, the target keeps what it had. Only its clip
    /// rectangle is changed.
    pub fn render(
        &mut self,
        scene: &Scene,
        target: &mut Framebuffer,
        pixel_aspect: f32,
    ) -> RenderStats {
        let mut stats = RenderStats::default();
        let (width, height) = (target.width(), target.height());
        if width == 0 || height == 0 {
            return stats;
        }
        self.resize(width, height);

        let camera = &scene.camera;
        let viewport = Viewport::new(width, height, pixel_aspect);
        let (near, far) = camera.range();
        let pixel = camera.half_extent(viewport) * 2.0 / Vec2::new(width as f32, height as f32);
        let screen = Screen {
            width,
            height,
            orthographic: camera.orthographic,
            near,
            far,
            line_slack: pixel.max_element() / (far - near),
        };
        let view_projection = camera.projection(viewport) * camera.view_matrix();
        let tangents = camera.half_tangents(viewport);
        for (x, column) in self.columns.iter_mut().enumerate() {
            *column = ((x as f32 + 0.5) / width as f32 * 2.0 - 1.0) * tangents.x;
        }
        for (y, row) in self.rows.iter_mut().enumerate() {
            *row = (1.0 - (y as f32 + 0.5) / height as f32 * 2.0) * tangents.y;
        }
        let lighting = Lighting::new(&scene.lights, scene.environment.ambient);

        self.primitives.clear();
        self.segments.clear();
        self.solid.clear();
        self.blended.clear();
        let default_material = Material::default();
        let mut surfaces = Vec::new();
        let assembly = Assembly {
            screen,
            view_projection,
            lighting: &lighting,
        };
        let planes = frustum(view_projection);
        for instance in &scene.meshes {
            stats.meshes += 1;
            if outside(&planes, instance) {
                stats.culled += 1;
                continue;
            }
            stats.triangles += instance.mesh.triangles() as u32;
            self.instance(&assembly, instance, &default_material, &mut surfaces);
        }
        self.billboards(&assembly, scene, &mut surfaces);
        for line in &scene.lines {
            self.segment(
                &assembly,
                view_projection * line.from.extend(1.0),
                view_projection * line.to.extend(1.0),
                line.color,
            );
        }
        stats.drawn = (self.solid.len() + self.blended.len()) as u32;
        self.sort_into_tiles();

        let rotation = camera.quaternion();
        let frame = Frame {
            screen,
            surfaces: &surfaces,
            primitives: &self.primitives,
            segments: &self.segments,
            lighting,
            fog: scene.environment.fog,
            sky: &scene.environment.sky,
            columns: &self.columns,
            rows: &self.rows,
            forward: rotation * Vec3::NEG_Z,
            right: rotation * Vec3::X,
            up: rotation * Vec3::Y,
        };
        let background = target.pixels();
        self.tiles
            .par_iter_mut()
            .for_each(|tile| tile.draw(&frame, background));

        let clip = target.clip();
        let pixels = target.pixels_mut();
        for tile in &self.tiles {
            let [x0, y0, x1, y1] = tile.area;
            let left = x0.max(clip.x);
            let right = i64::from(x1).min(clip.right()) as i32;
            if left >= right {
                continue;
            }
            for y in y0.max(clip.y)..(i64::from(y1).min(clip.bottom()) as i32) {
                let from = Tile::index(tile.area, left, y);
                let to = y as usize * width as usize + left as usize;
                let n = (right - left) as usize;
                pixels[to..to + n].copy_from_slice(&tile.color[from..from + n]);
            }
        }
        stats
    }

    fn resize(&mut self, width: u32, height: u32) {
        if self.size == (width, height) {
            return;
        }
        self.size = (width, height);
        self.columns = vec![0.0; width as usize];
        self.rows = vec![0.0; height as usize];
        self.tiles.clear();
        for y in (0..height as i32).step_by(TILE as usize) {
            for x in (0..width as i32).step_by(TILE as usize) {
                self.tiles.push(Tile::new([
                    x,
                    y,
                    (x + TILE).min(width as i32),
                    (y + TILE).min(height as i32),
                ]));
            }
        }
    }

    fn sort_into_tiles(&mut self) {
        for tile in &mut self.tiles {
            tile.solid.clear();
            tile.lines.clear();
            tile.blended.clear();
        }
        let across = (self.size.0 as i32 + TILE - 1) / TILE;
        let down = (self.size.1 as i32 + TILE - 1) / TILE;
        let tiles = &mut self.tiles;
        let mut bin = |bounds: [i32; 4], add: &mut dyn FnMut(&mut Tile)| {
            for row in bounds[1] / TILE..=((bounds[3] - 1) / TILE).min(down - 1) {
                for column in bounds[0] / TILE..=((bounds[2] - 1) / TILE).min(across - 1) {
                    add(&mut tiles[(row * across + column) as usize]);
                }
            }
        };
        for &i in &self.solid {
            let bounds = self.primitives[i as usize].triangle.bounds();
            bin(bounds, &mut |tile| tile.solid.push(i));
        }
        for &i in &self.blended {
            let bounds = self.primitives[i as usize].triangle.bounds();
            bin(bounds, &mut |tile| tile.blended.push(i));
        }
        let (width, height) = (self.size.0 as f32, self.size.1 as f32);
        for (i, line) in (0u32..).zip(&self.segments) {
            let low = line.from.min(line.to);
            let high = line.from.max(line.to);
            if high.x < 0.0 || high.y < 0.0 || low.x >= width || low.y >= height {
                continue;
            }
            let bounds = [
                low.x.max(0.0) as i32,
                low.y.max(0.0) as i32,
                (high.x.min(width - 1.0) as i32) + 1,
                (high.y.min(height - 1.0) as i32) + 1,
            ];
            bin(bounds, &mut |tile| tile.lines.push(i));
        }
    }

    fn instance<'a>(
        &mut self,
        assembly: &Assembly,
        instance: &'a MeshInstance,
        default_material: &'a Material,
        surfaces: &mut Vec<Surface<'a>>,
    ) {
        let mesh = &instance.mesh;
        let model = instance.transform;
        let (turn, mirrored) = normal_matrix(model);
        let colors = mesh.colors();
        self.vertices.clear();
        self.vertices
            .extend(mesh.positions().iter().enumerate().map(|(i, &position)| {
                let world = model.transform_point3(position);
                Vertex {
                    clip: assembly.view_projection * world.extend(1.0),
                    world,
                    normal: (turn * mesh.normals()[i]).normalize_or_zero(),
                    uv: mesh.uvs()[i],
                    color: colors.get(i).map_or(Vec3::ONE, |&c| factors(c)),
                    weights: Vec2::ZERO,
                }
            }));
        // A mirroring transform would turn the faces inside out.
        for part in mesh.parts() {
            let material = instance
                .material
                .as_ref()
                .or(part.material.as_ref())
                .unwrap_or(default_material);
            let surface = Surface::of(material, assembly.lighting.lit);
            let index = surfaces.len() as u32;
            let first = part.first_triangle as usize * 3;
            let last = first + part.triangles as usize * 3;
            for t in mesh.indices()[first..last].chunks_exact(3) {
                let (b, c) = if mirrored { (t[2], t[1]) } else { (t[1], t[2]) };
                let corners = [t[0], b, c].map(|i| self.vertices[i as usize]);
                if invisible(corners.map(|v| v.clip)) {
                    continue;
                }
                if material.wireframe {
                    self.wireframe(assembly, &surface, &corners, material);
                } else {
                    self.triangle(assembly, &surface, index, &corners, false);
                }
            }
            surfaces.push(surface);
        }
    }

    /// Cuts a triangle and adds what is left of it.
    fn triangle(
        &mut self,
        assembly: &Assembly,
        surface: &Surface,
        index: u32,
        corners: &[Vertex; 3],
        blended: bool,
    ) {
        let screen = assembly.screen;
        let mut corners = *corners;
        for (corner, weights) in corners.iter_mut().zip([Vec2::ZERO, Vec2::X, Vec2::Y]) {
            corner.weights = weights;
        }
        let polygon = clip_triangle(&corners);
        let polygon = polygon.corners();
        if polygon.len() < 3 {
            return;
        }
        // Flat shading looks at the whole triangle, before cutting.
        let flat = (surface.shading == Shading::Flat).then(|| {
            let [a, b, c] = corners.map(|v| v.world);
            ((b - a).cross(c - a).normalize_or_zero(), (a + b + c) / 3.0)
        });
        // Gouraud shading takes the light at the corners of the whole triangle too: the corners left
        // by the cut move with the camera, and the light on the surface would move with them.
        let mut lit = None;
        for i in 1..polygon.len() - 1 {
            let mut v = [&polygon[0], &polygon[i], &polygon[i + 1]];
            let projected = v.map(|v| screen.project(v.clip));
            let Some((triangle, front)) =
                Triangle::new(projected.map(|p| p.0), screen.width, screen.height)
            else {
                continue;
            };
            if !front && !surface.double_sided {
                continue;
            }
            let mut projected = projected;
            if front {
                v.swap(1, 2);
                projected.swap(1, 2);
            }
            // A face seen from behind is lit on the side that is seen.
            let side = if front { 1.0 } else { -1.0 };
            let q = projected.map(|p| p.2);
            let color = match surface.shading {
                Shading::Gouraud => {
                    let [a, b, c] = *lit.get_or_insert_with(|| {
                        corners.map(|v| v.color * assembly.lighting.at(v.world, v.normal * side))
                    });
                    v.map(|v| {
                        let w = v.weights;
                        a * (1.0 - w.x - w.y) + b * w.x + c * w.y
                    })
                }
                Shading::Flat => {
                    let (normal, middle) = flat.unwrap_or_default();
                    let light = assembly.lighting.at(middle, normal * side);
                    v.map(|v| v.color * light)
                }
                Shading::Unlit | Shading::Phong => v.map(|v| v.color),
            };
            let at = self.primitives.len() as u32;
            self.primitives.push(Primitive {
                triangle,
                surface: index,
                depth: spread(projected.map(|p| p.1)),
                q: spread(q),
                uv: spread([0, 1, 2].map(|k| v[k].uv * q[k])),
                color: spread([0, 1, 2].map(|k| color[k] * q[k])),
                normal: spread([0, 1, 2].map(|k| v[k].normal * side * q[k])),
                world: spread([0, 1, 2].map(|k| v[k].world * q[k])),
            });
            if blended {
                self.blended.push(at);
            } else {
                self.solid.push(at);
            }
        }
    }

    /// The edges of a triangle, unless it faces away.
    fn wireframe(
        &mut self,
        assembly: &Assembly,
        surface: &Surface,
        corners: &[Vertex; 3],
        material: &Material,
    ) {
        if !surface.double_sided {
            let polygon = clip_triangle(corners);
            let points: Vec<Vec2> = polygon
                .corners()
                .iter()
                .map(|v| assembly.screen.project(v.clip).0)
                .collect();
            // Twice the area on screen: positive means seen from behind (Y points down).
            let area: f32 = (0..points.len())
                .map(|i| points[i].perp_dot(points[(i + 1) % points.len()]))
                .sum();
            if area >= 0.0 {
                return;
            }
        }
        let c = factors(material.color) * 255.0 + surface.emissive;
        for i in 0..3 {
            self.segment(
                assembly,
                corners[i].clip,
                corners[(i + 1) % 3].clip,
                to_rgba(c),
            );
        }
    }

    fn segment(&mut self, assembly: &Assembly, from: Vec4, to: Vec4, color: Rgba) {
        let Some((from, to)) = clip_line(from, to) else {
            return;
        };
        let (a, b) = (assembly.screen.project(from), assembly.screen.project(to));
        if a.0.is_finite() && b.0.is_finite() {
            self.segments.push(Segment {
                from: a.0,
                to: b.0,
                depth: [a.1, b.1],
                color,
            });
        }
    }

    /// Billboards are pairs of triangles facing the camera, blended from the farthest to the
    /// closest.
    fn billboards<'a>(
        &mut self,
        assembly: &Assembly,
        scene: &'a Scene,
        surfaces: &mut Vec<Surface<'a>>,
    ) {
        for billboard in far_to_near(scene) {
            let corners = billboard_corners(billboard, scene);
            let uvs = [
                Vec2::ZERO,
                Vec2::new(1.0, 0.0),
                Vec2::ONE,
                Vec2::new(0.0, 1.0),
            ];
            let vertex = |i: usize| Vertex {
                clip: assembly.view_projection * corners[i].extend(1.0),
                world: corners[i],
                normal: Vec3::Y,
                uv: uvs[i],
                color: Vec3::ONE,
                weights: Vec2::ZERO,
            };
            let surface = Surface {
                color: factors(billboard.tint),
                alpha: f32::from(billboard.tint.a) / 255.0,
                emissive: Vec3::ZERO,
                texture: Some(Arc::as_ref(&billboard.texture)),
                shading: Shading::Unlit,
                double_sided: true,
            };
            let index = surfaces.len() as u32;
            for t in [[0, 1, 2], [0, 2, 3]] {
                let corners = t.map(vertex);
                if !invisible(corners.map(|v| v.clip)) {
                    self.triangle(assembly, &surface, index, &corners, true);
                }
            }
            surfaces.push(surface);
        }
    }
}

/// The billboards of the scene from the farthest to the closest.
pub(crate) fn far_to_near(scene: &Scene) -> Vec<&Billboard> {
    let forward = scene.camera.forward();
    let position = scene.camera.position;
    let mut order: Vec<(f32, &Billboard)> = scene
        .billboards
        .iter()
        .map(|b| ((b.position - position).dot(forward), b))
        .collect();
    // The sort keeps the given order for billboards at the same depth.
    order.sort_by(|a, b| b.0.total_cmp(&a.0));
    order.into_iter().map(|(_, b)| b).collect()
}

/// Bottom left, bottom right, top right and top left.
fn billboard_corners(billboard: &Billboard, scene: &Scene) -> [Vec3; 4] {
    let camera = &scene.camera;
    let (right, up) = if billboard.upright {
        let right = camera
            .forward()
            .cross(Vec3::Y)
            .try_normalize()
            .unwrap_or_else(|| camera.right());
        (right, Vec3::Y)
    } else {
        (camera.right(), camera.up())
    };
    let right = right * billboard.size.x * 0.5;
    let up = up * billboard.size.y * 0.5;
    let p = billboard.position;
    [
        p - right - up,
        p + right - up,
        p + right + up,
        p - right + up,
    ]
}

/// The six faces of the view volume, pointing inwards, as `(normal, offset)`.
fn frustum(view_projection: Mat4) -> [Vec4; 6] {
    let [x, y, z, w] = [0, 1, 2, 3].map(|i| view_projection.row(i));
    [w + x, w - x, w + y, w - y, z, w - z].map(|plane| {
        let length = plane.xyz().length();
        if length > 1e-12 {
            plane / length
        } else {
            plane
        }
    })
}

/// `true` if the bounding sphere of the instance is wholly on the outer side of one face.
fn outside(planes: &[Vec4; 6], instance: &MeshInstance) -> bool {
    let (center, radius) = instance.mesh.bounds();
    let m = instance.transform;
    let center = m.transform_point3(center);
    // The most the transform can stretch a length is at most this.
    let stretch = (m.x_axis.xyz().length_squared()
        + m.y_axis.xyz().length_squared()
        + m.z_axis.xyz().length_squared())
    .sqrt();
    let radius = radius * stretch * 1.001 + 1e-4;
    planes.iter().any(|p| p.xyz().dot(center) + p.w < -radius)
}
