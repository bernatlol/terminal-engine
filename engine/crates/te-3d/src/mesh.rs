//! Triangle meshes: the primitive shapes and meshes made from arrays.
//!
//! Triangles are counter-clockwise seen from their front.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::fmt;
use std::path::Path;

use glam::{Mat3, Mat4, Vec2, Vec3};
use te_gfx::Rgba;

use crate::material::Material;

/// Segments around a [`Mesh::cylinder`].
const CYLINDER_SEGMENTS: u32 = 24;

/// Why a mesh could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshError(pub(crate) String);

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MeshError {}

/// A run of triangles of a mesh with its own material.
#[derive(Debug, Clone)]
pub struct Part {
    /// Index of its first triangle.
    pub first_triangle: u32,
    /// Number of triangles.
    pub triangles: u32,
    /// Its material, unless the instance brings another one.
    pub material: Option<Material>,
}

/// A shape made of triangles.
#[derive(Debug, Clone, Default)]
pub struct Mesh {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<Vec2>,
    /// Empty, or one color per vertex.
    colors: Vec<Rgba>,
    indices: Vec<u32>,
    parts: Vec<Part>,
    center: Vec3,
    radius: f32,
}

impl Mesh {
    /// A number that stands for what the mesh looks like: two meshes that differ in their
    /// vertices, triangles, colors or materials give different ones (within one run of a program).
    pub fn content_hash(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        for v in self.positions.iter().chain(&self.normals) {
            v.to_array().map(f32::to_bits).hash(&mut hasher);
        }
        for v in &self.uvs {
            v.to_array().map(f32::to_bits).hash(&mut hasher);
        }
        self.colors.len().hash(&mut hasher);
        for c in &self.colors {
            format!("{c:?}").hash(&mut hasher);
        }
        self.indices.hash(&mut hasher);
        for part in &self.parts {
            if let Some(material) = &part.material {
                format!(
                    "{:?} {:?} {:?} {} {}",
                    material.color,
                    material.emissive,
                    material.shading,
                    material.double_sided,
                    material.wireframe
                )
                .hash(&mut hasher);
                if let Some(texture) = &material.texture {
                    texture.hash_pixels(&mut hasher);
                }
            }
        }
        hasher.finish()
    }

    /// The bytes that the vertices, the triangles and the textures of the mesh take.
    pub fn bytes(&self) -> usize {
        let mut textures: Vec<&std::sync::Arc<crate::Texture>> = self
            .parts
            .iter()
            .filter_map(|part| part.material.as_ref()?.texture.as_ref())
            .collect();
        textures.sort_by_key(|texture| std::sync::Arc::as_ptr(texture));
        textures.dedup_by_key(|texture| std::sync::Arc::as_ptr(texture));
        size_of_val(&self.positions[..])
            + size_of_val(&self.normals[..])
            + size_of_val(&self.uvs[..])
            + size_of_val(&self.colors[..])
            + size_of_val(&self.indices[..])
            + size_of_val(&self.parts[..])
            + textures
                .iter()
                .map(|texture| texture.bytes())
                .sum::<usize>()
    }

    /// A mesh from its vertices and the indices of the corners of each triangle.
    ///
    /// `uvs`, `normals` and `colors` are empty or hold one value per vertex. Without normals, they
    /// are computed, smooth across the triangles that share a vertex.
    pub fn from_arrays(
        positions: Vec<Vec3>,
        indices: Vec<u32>,
        uvs: Vec<Vec2>,
        normals: Vec<Vec3>,
        colors: Vec<Rgba>,
    ) -> Result<Self, MeshError> {
        let count = positions.len();
        let fail = |what: &str| Err(MeshError(what.to_string()));
        if !indices.len().is_multiple_of(3) {
            return fail("the number of indices is not a multiple of 3");
        }
        if count > u32::MAX as usize || indices.len() > u32::MAX as usize {
            return fail("the mesh is too large");
        }
        if indices.iter().any(|&i| i as usize >= count) {
            return fail("an index points outside the vertices");
        }
        if positions.iter().any(|p| !p.is_finite()) {
            return fail("a vertex is not a number");
        }
        for (length, what) in [
            (uvs.len(), "texture coordinates"),
            (normals.len(), "normals"),
            (colors.len(), "colors"),
        ] {
            if length != 0 && length != count {
                return Err(MeshError(format!("{length} {what} for {count} vertices")));
            }
        }
        let normals = if normals.is_empty() {
            smooth_normals(&positions, &indices)
        } else {
            normals
        };
        let uvs = if uvs.is_empty() {
            vec![Vec2::ZERO; count]
        } else {
            uvs
        };
        let triangles = (indices.len() / 3) as u32;
        let mut mesh = Self {
            positions,
            normals,
            uvs,
            colors,
            indices,
            parts: vec![Part {
                first_triangle: 0,
                triangles,
                material: None,
            }],
            center: Vec3::ZERO,
            radius: 0.0,
        };
        mesh.bound();
        Ok(mesh)
    }

    /// Loads an OBJ file with its materials and textures.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, MeshError> {
        crate::obj::load(path.as_ref(), false)
    }

    /// [`Mesh::load`] that asks `allow` before it reads any file: the model, and then the materials
    /// and textures the model names. A file that is not allowed is left out with a warning, and
    /// refusing the model itself is an error. It also tells the caller which files a mesh came from.
    pub fn load_filtered(
        path: impl AsRef<Path>,
        allow: &dyn Fn(&Path) -> bool,
    ) -> Result<Self, MeshError> {
        crate::obj::load_filtered(path.as_ref(), false, allow)
    }

    /// Loads an OBJ file for a viewer: moved so that its middle is at the origin and scaled to a radius
    /// of 1. This is done before the numbers are rounded to single precision, so a model of any size,
    /// however far from the origin it was drawn, keeps its shape.
    pub fn load_fitted(path: impl AsRef<Path>) -> Result<Self, MeshError> {
        crate::obj::load(path.as_ref(), true)
    }

    /// A cube of side `side` centered at the origin. Each face shows the whole texture.
    pub fn cube(side: f32) -> Self {
        let h = side * 0.5;
        // Normal, right and up of each face, with right × up = normal.
        let faces = [
            (Vec3::Z, Vec3::X, Vec3::Y),
            (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
            (Vec3::X, Vec3::NEG_Z, Vec3::Y),
            (Vec3::NEG_X, Vec3::Z, Vec3::Y),
            (Vec3::Y, Vec3::X, Vec3::NEG_Z),
            (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        ];
        let mut builder = Builder::default();
        for (normal, right, up) in faces {
            let corner = |x: f32, y: f32| (normal + right * x + up * y) * h;
            builder.quad(
                [
                    corner(-1.0, -1.0),
                    corner(1.0, -1.0),
                    corner(1.0, 1.0),
                    corner(-1.0, 1.0),
                ],
                normal,
                Vec2::ONE,
            );
        }
        builder.finish()
    }

    /// A flat square of side `side` on the ground (the XZ plane), facing up.
    pub fn plane(side: f32) -> Self {
        let h = side * 0.5;
        Self::quad(
            [
                Vec3::new(-h, 0.0, h),
                Vec3::new(h, 0.0, h),
                Vec3::new(h, 0.0, -h),
                Vec3::new(-h, 0.0, -h),
            ],
            Vec2::ONE,
        )
    }

    /// Two triangles between four corners, given counter-clockwise from the bottom left one. The
    /// texture is repeated `repeat` times across it.
    pub fn quad(corners: [Vec3; 4], repeat: Vec2) -> Self {
        let normal = (corners[1] - corners[0])
            .cross(corners[3] - corners[0])
            .normalize_or_zero();
        let mut builder = Builder::default();
        builder.quad(corners, normal, repeat);
        builder.finish()
    }

    /// A ball of radius `radius` with `segments` slices around and half as many from pole to pole.
    pub fn sphere(radius: f32, segments: u32) -> Self {
        let segments = segments.clamp(3, 512);
        let rings = (segments / 2).max(2);
        let mut builder = Builder::default();
        for ring in 0..=rings {
            let (sin, cos) = if ring == 0 {
                (0.0, 1.0)
            } else if ring == rings {
                (0.0, -1.0)
            } else {
                libm::sincosf(std::f32::consts::PI * ring as f32 / rings as f32)
            };
            for segment in 0..=segments {
                // The last column sits exactly on the first one, so that there is no seam.
                let (s, c) = libm::sincosf(TAU * (segment % segments) as f32 / segments as f32);
                let normal = Vec3::new(sin * s, cos, sin * c);
                let uv = Vec2::new(
                    segment as f32 / segments as f32,
                    1.0 - ring as f32 / rings as f32,
                );
                builder.vertex(normal * radius, normal, uv);
            }
        }
        let row = segments + 1;
        for ring in 0..rings {
            for segment in 0..segments {
                let a = ring * row + segment;
                let (b, c, d) = (a + row, a + row + 1, a + 1);
                if ring + 1 < rings {
                    builder.triangle(a, b, c);
                }
                if ring > 0 {
                    builder.triangle(a, c, d);
                }
            }
        }
        builder.finish()
    }

    /// An upright cylinder of radius `radius` and height `height`, with both ends closed.
    pub fn cylinder(radius: f32, height: f32) -> Self {
        let n = CYLINDER_SEGMENTS;
        let h = height * 0.5;
        let around = |i: u32| {
            let (s, c) = libm::sincosf(TAU * (i % n) as f32 / n as f32);
            Vec3::new(s, 0.0, c)
        };
        let mut builder = Builder::default();
        for i in 0..=n {
            let normal = around(i);
            let u = i as f32 / n as f32;
            builder.vertex(normal * radius + Vec3::Y * h, normal, Vec2::new(u, 1.0));
            builder.vertex(normal * radius - Vec3::Y * h, normal, Vec2::new(u, 0.0));
        }
        for i in 0..n {
            let top = i * 2;
            builder.triangle(top, top + 1, top + 3);
            builder.triangle(top, top + 3, top + 2);
        }
        for (normal, y) in [(Vec3::Y, h), (Vec3::NEG_Y, -h)] {
            let center = builder.vertex(Vec3::Y * y, normal, Vec2::splat(0.5));
            for i in 0..n {
                let d = around(i);
                let uv = Vec2::new(0.5 + d.x * 0.5, 0.5 - d.z * 0.5 * normal.y);
                builder.vertex(d * radius + Vec3::Y * y, normal, uv);
            }
            for i in 0..n {
                let (a, b) = (center + 1 + i, center + 1 + (i + 1) % n);
                if normal.y > 0.0 {
                    builder.triangle(center, a, b);
                } else {
                    builder.triangle(center, b, a);
                }
            }
        }
        builder.finish()
    }

    /// Adds the triangles of `other`, moved by `transform`, keeping their materials.
    pub fn append(&mut self, other: &Mesh, transform: Mat4) {
        let base = self.positions.len() as u32;
        let triangles = (self.indices.len() / 3) as u32;
        let (turn, mirrored) = normal_matrix(transform);
        let count = self.positions.len() + other.positions.len();
        if !self.colors.is_empty() || !other.colors.is_empty() {
            self.colors.resize(self.positions.len(), Rgba::WHITE);
            self.colors.extend_from_slice(&other.colors);
            self.colors.resize(count, Rgba::WHITE);
        }
        self.positions.extend(
            other
                .positions
                .iter()
                .map(|&p| transform.transform_point3(p)),
        );
        self.normals.extend(
            other
                .normals
                .iter()
                .map(|&n| (turn * n).normalize_or_zero()),
        );
        self.uvs.extend_from_slice(&other.uvs);
        // A mirroring transform turns faces inside out: swap two corners to keep their front.
        for t in other.indices.chunks_exact(3) {
            let (a, b) = if mirrored { (t[2], t[1]) } else { (t[1], t[2]) };
            self.indices.extend([t[0] + base, a + base, b + base]);
        }
        self.parts.extend(other.parts.iter().map(|part| Part {
            first_triangle: part.first_triangle + triangles,
            ..part.clone()
        }));
        self.bound();
    }

    /// The same mesh with `material` on all of it.
    pub fn with_material(mut self, material: Material) -> Self {
        for part in &mut self.parts {
            part.material = Some(material.clone());
        }
        self
    }

    /// Position of each vertex.
    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }

    /// Normal of each vertex.
    pub fn normals(&self) -> &[Vec3] {
        &self.normals
    }

    /// Texture coordinates of each vertex.
    pub fn uvs(&self) -> &[Vec2] {
        &self.uvs
    }

    /// Color of each vertex, or nothing if the mesh has none.
    pub fn colors(&self) -> &[Rgba] {
        &self.colors
    }

    /// Three indices per triangle.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// The runs of triangles with their materials.
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// The runs of triangles, to change their materials.
    pub fn materials_mut(&mut self) -> impl Iterator<Item = &mut Option<Material>> {
        self.parts.iter_mut().map(|part| &mut part.material)
    }

    /// Number of triangles.
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// Center and radius of a sphere that holds the whole mesh.
    pub fn bounds(&self) -> (Vec3, f32) {
        (self.center, self.radius)
    }

    pub(crate) fn set_parts(&mut self, parts: Vec<Part>) {
        self.parts = parts;
    }

    fn bound(&mut self) {
        let mut low = Vec3::splat(f32::MAX);
        let mut high = Vec3::splat(f32::MIN);
        for &p in &self.positions {
            low = low.min(p);
            high = high.max(p);
        }
        self.center = if self.positions.is_empty() {
            Vec3::ZERO
        } else {
            (low + high) * 0.5
        };
        self.radius = self
            .positions
            .iter()
            .map(|p| p.distance_squared(self.center))
            .fold(0.0, f32::max)
            .sqrt();
    }
}

/// The matrix that turns the normals of a shape moved by `transform` (they still have to be brought to
/// length 1), and whether the transform turns faces inside out.
///
/// It is made of the cofactors, which are the inverse transposed times the determinant: unlike the
/// inverse, they exist when a scale of zero flattens the shape.
pub(crate) fn normal_matrix(transform: Mat4) -> (Mat3, bool) {
    let mut m = Mat3::from_mat4(transform);
    // Brought near 1 first, or the products of two tiny or huge scales would be lost. Dividing by a
    // power of two changes no direction.
    let largest = m
        .to_cols_array()
        .iter()
        .fold(0.0, |most: f32, v| most.max(v.abs()));
    let unit = f32::from_bits(largest.to_bits() & 0xff80_0000);
    if unit > 0.0 && unit.is_finite() {
        m *= unit.recip();
    }
    let cofactors = Mat3::from_cols(
        m.y_axis.cross(m.z_axis),
        m.z_axis.cross(m.x_axis),
        m.x_axis.cross(m.y_axis),
    );
    let mirrored = m.x_axis.dot(cofactors.x_axis) < 0.0;
    (if mirrored { -cofactors } else { cofactors }, mirrored)
}

/// Collects vertices and triangles of a mesh that is known to be right.
#[derive(Default)]
struct Builder {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<Vec2>,
    indices: Vec<u32>,
}

impl Builder {
    fn vertex(&mut self, position: Vec3, normal: Vec3, uv: Vec2) -> u32 {
        self.positions.push(position);
        self.normals.push(normal);
        self.uvs.push(uv);
        self.positions.len() as u32 - 1
    }

    fn triangle(&mut self, a: u32, b: u32, c: u32) {
        self.indices.extend([a, b, c]);
    }

    /// Corners counter-clockwise from the bottom left one.
    fn quad(&mut self, corners: [Vec3; 4], normal: Vec3, repeat: Vec2) {
        let uvs = [
            Vec2::ZERO,
            Vec2::new(repeat.x, 0.0),
            repeat,
            Vec2::new(0.0, repeat.y),
        ];
        let a = self.vertex(corners[0], normal, uvs[0]);
        for i in 1..4 {
            self.vertex(corners[i], normal, uvs[i]);
        }
        self.triangle(a, a + 1, a + 2);
        self.triangle(a, a + 2, a + 3);
    }

    fn finish(self) -> Mesh {
        let triangles = (self.indices.len() / 3) as u32;
        let mut mesh = Mesh {
            positions: self.positions,
            normals: self.normals,
            uvs: self.uvs,
            colors: Vec::new(),
            indices: self.indices,
            parts: vec![Part {
                first_triangle: 0,
                triangles,
                material: None,
            }],
            center: Vec3::ZERO,
            radius: 0.0,
        };
        mesh.bound();
        mesh
    }
}

/// One normal per vertex: the mean of the faces that use it, weighted by their area.
fn smooth_normals(positions: &[Vec3], indices: &[u32]) -> Vec<Vec3> {
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
        let face = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
        for i in [a, b, c] {
            normals[i] += face;
        }
    }
    normals.iter().map(|n| n.normalize_or_zero()).collect()
}

/// Normals for a mesh that brings none: smooth where faces meet at less than 60 degrees, sharp
/// elsewhere. `corners` holds three positions per triangle; the result, one normal per corner.
pub(crate) fn crease_normals(corners: &[Vec3]) -> Vec<Vec3> {
    let faces: Vec<Vec3> = corners
        .chunks_exact(3)
        .map(|t| (t[1] - t[0]).cross(t[2] - t[0]))
        .collect();
    let key = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
    let mut sharing: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    for (i, &p) in corners.iter().enumerate() {
        sharing.entry(key(p)).or_default().push(i / 3);
    }
    let limit = libm::cosf(60f32.to_radians());
    corners
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            let own = faces[i / 3].normalize_or_zero();
            let neighbors = sharing.get(&key(p)).map_or(&[][..], Vec::as_slice);
            // A vertex with a huge fan would make this slow: it keeps the normal of its face.
            if neighbors.len() > 64 {
                return own;
            }
            let sum: Vec3 = neighbors
                .iter()
                .map(|&f| faces[f])
                .filter(|f| f.normalize_or_zero().dot(own) >= limit)
                .sum();
            let sum = sum.normalize_or_zero();
            if sum == Vec3::ZERO { own } else { sum }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every face of a closed shape centered at the origin must look outwards.
    fn faces_point_outwards(mesh: &Mesh) {
        for t in mesh.indices().chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.positions()[t[i] as usize]);
            let normal = (b - a).cross(c - a);
            assert!(normal.length() > 0.0, "a degenerate triangle: {a} {b} {c}");
            let middle = (a + b + c) / 3.0;
            assert!(normal.dot(middle) > 0.0, "{a} {b} {c}");
            for i in t {
                let n = mesh.normals()[*i as usize];
                assert!(n.dot(normal) > 0.0, "vertex normal points inwards");
            }
        }
    }

    #[test]
    fn primitives_are_closed_and_face_outwards() {
        for mesh in [
            Mesh::cube(2.0),
            Mesh::sphere(1.5, 16),
            Mesh::cylinder(1.0, 3.0),
        ] {
            faces_point_outwards(&mesh);
            // Closed: every edge, by position, is used once in each direction.
            let mut edges: HashMap<[u32; 6], i32> = HashMap::new();
            for t in mesh.indices().chunks_exact(3) {
                for i in 0..3 {
                    let bits = |v: u32| {
                        let p = mesh.positions()[v as usize] + Vec3::ZERO;
                        [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]
                    };
                    let (a, b) = (bits(t[i]), bits(t[(i + 1) % 3]));
                    let (key, way) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
                    let (a, b) = key;
                    *edges
                        .entry([a[0], a[1], a[2], b[0], b[1], b[2]])
                        .or_default() += way;
                }
            }
            assert!(edges.values().all(|&n| n == 0));
        }
        let plane = Mesh::plane(4.0);
        assert_eq!(plane.triangles(), 2);
        assert_eq!(plane.normals()[0], Vec3::Y);
        assert_eq!(plane.bounds(), (Vec3::ZERO, 8f32.sqrt()));
    }

    #[test]
    fn wrong_arrays_are_rejected() {
        let points = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
        let build = |indices: Vec<u32>, uvs: Vec<Vec2>| {
            Mesh::from_arrays(points.clone(), indices, uvs, Vec::new(), Vec::new())
        };
        assert!(build(vec![0, 1], Vec::new()).is_err());
        assert!(build(vec![0, 1, 3], Vec::new()).is_err());
        assert!(build(vec![0, 1, 2], vec![Vec2::ZERO]).is_err());
        let mesh = build(vec![0, 1, 2], Vec::new()).unwrap();
        assert_eq!(mesh.normals(), [Vec3::Z; 3]);
        assert_eq!(mesh.triangles(), 1);
    }

    #[test]
    fn appending_moves_the_triangles_and_keeps_their_front() {
        let mut mesh = Mesh::cube(1.0);
        mesh.append(
            &Mesh::cube(1.0),
            Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)),
        );
        assert_eq!((mesh.triangles(), mesh.parts().len()), (24, 2));
        faces_point_outwards(&mesh);
    }

    #[test]
    fn appending_a_flattened_or_tiny_shape_keeps_its_normals() {
        for scale in [
            Vec3::new(2.0, 0.0, 2.0),
            Vec3::new(-2.0, 0.0, 2.0),
            Vec3::new(2.0, 0.0, -2.0),
            Vec3::splat(1e-25),
            Vec3::new(-1e-25, 1e-25, 1e-25),
            Vec3::splat(1e25),
        ] {
            let mut mesh = Mesh::default();
            mesh.append(&Mesh::plane(1.0), Mat4::from_scale(scale));
            // The normals look where the front of the triangles is.
            let [a, b, c] = [0, 1, 2].map(|i| mesh.positions()[mesh.indices()[i] as usize]);
            let span = (b - a).abs().max((c - a).abs()).max_element();
            let front = ((b - a) / span).cross((c - a) / span).normalize();
            assert_eq!(front.abs(), Vec3::Y, "{scale}");
            for n in mesh.normals() {
                assert_eq!(*n, front, "{scale}");
            }
        }
    }

    #[test]
    fn creases_stay_sharp_and_gentle_bends_are_smoothed() {
        let cube = Mesh::cube(2.0);
        let corners: Vec<Vec3> = cube
            .indices()
            .iter()
            .map(|&i| cube.positions()[i as usize])
            .collect();
        for (i, n) in crease_normals(&corners).iter().enumerate() {
            assert!((*n - cube.normals()[cube.indices()[i] as usize]).length() < 1e-5);
        }
        let ball = Mesh::sphere(1.0, 32);
        let corners: Vec<Vec3> = ball
            .indices()
            .iter()
            .map(|&i| ball.positions()[i as usize])
            .collect();
        for (p, n) in corners.iter().zip(crease_normals(&corners)) {
            assert!(n.dot(*p) > 0.97, "{p} {n}");
        }
    }
}
