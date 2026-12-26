//! OBJ models with their MTL materials and textures.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Vec2, Vec3};
use te_gfx::resample::{Filter, resize};
use te_gfx::{Framebuffer, Rgba};

use crate::material::Material;
use crate::mesh::{Mesh, MeshError, Part, crease_normals};
use crate::texture::{Texture, TextureFilter};
use crate::wavefront::{Definition, Geometry, read_materials};

/// Largest model file that is read, in bytes.
const MODEL_LIMIT: u64 = 512 << 20;
/// Bytes of material files that are read for one model, all of them together. Real ones are a few
/// kilobytes.
const MATERIALS_LIMIT: u64 = 16 << 20;
/// Largest texture file that is read, in bytes.
const TEXTURE_FILE_LIMIT: u64 = 64 << 20;
/// Longest side of a texture of a model. A bigger picture is made smaller: a terminal cannot show it.
const TEXTURE_SIDE: u32 = 2048;
/// Pixels that all the textures of one model may hold together, without their smaller copies: a small
/// file can hold a huge picture, and a model can name many of them.
const MODEL_TEXELS: u64 = 64 << 20;
/// With less room than this left, no more pictures are read.
const LEAST_TEXELS: u64 = 64 * 64;

/// Says whether a file may be read.
type Allow<'a> = &'a dyn Fn(&Path) -> bool;

/// Loads the model. With `fit`, it is moved to the origin and scaled to a radius of 1.
pub(crate) fn load(path: &Path, fit: bool) -> Result<Mesh, MeshError> {
    load_filtered(path, fit, &|_| true)
}

/// [`load`] that asks `allow` before reading any file: the model, and the materials and textures it
/// names.
pub(crate) fn load_filtered(path: &Path, fit: bool, allow: Allow<'_>) -> Result<Mesh, MeshError> {
    let name = path.display();
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match extension.as_deref() {
        Some("obj") => {}
        Some("gltf" | "glb") => {
            return Err(MeshError(format!(
                "{name}: glTF models are not supported yet, only OBJ"
            )));
        }
        _ => return Err(MeshError(format!("{name}: not an OBJ file"))),
    }
    let fail = |what: String| MeshError(format!("{name}: {what}"));
    if !allow(path) {
        return Err(fail("reading this file is not allowed".to_string()));
    }
    let file = Bounded::open(path, MODEL_LIMIT).map_err(fail)?;
    let geometry = Geometry::read(BufReader::new(file)).map_err(fail)?;
    if geometry.corners.is_empty() {
        return Err(fail("the file has no faces".to_string()));
    }
    let folder = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    let mut materials = Materials::new(MATERIALS_LIMIT);
    materials.allow = Some(allow);
    for library in &geometry.libraries {
        materials.add(&folder, library);
    }
    let definitions = materials.definitions;
    let mut points: Vec<[f64; 3]> = geometry
        .corners
        .iter()
        .map(|c| geometry.positions[c.position])
        .collect();
    if fit {
        fit_in_the_unit_ball(&mut points);
    }
    let positions = points
        .iter()
        .map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32))
        .collect();
    let mut textures = Textures::new(MODEL_TEXELS);
    textures.allow = Some(allow);
    build(&geometry, positions, &definitions, &folder, textures).map_err(|e| fail(e.0))
}

/// Moves the middle of the box around `points` to the origin and scales them so that the farthest one
/// is 1 away. Points that are not numbers are left as they are, to be reported.
fn fit_in_the_unit_ball(points: &mut [[f64; 3]]) {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for p in points.iter() {
        if p.iter().any(|c| !c.is_finite()) {
            return;
        }
        for k in 0..3 {
            low[k] = low[k].min(p[k]);
            high[k] = high[k].max(p[k]);
        }
    }
    // Halves first, and the longest side before any square: huge numbers must not overflow.
    let middle = [0, 1, 2].map(|k| low[k] * 0.5 + high[k] * 0.5);
    let half = (0..3).fold(0.0, |half: f64, k| half.max(high[k] * 0.5 - low[k] * 0.5));
    let half = if half > 0.0 { half } else { 1.0 };
    for p in points.iter_mut() {
        *p = [0, 1, 2].map(|k| (p[k] - middle[k]) / half);
    }
    let radius = points
        .iter()
        .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
        .fold(0.0, f64::max);
    if radius > 0.0 {
        for p in points.iter_mut() {
            *p = p.map(|c| c / radius);
        }
    }
}

/// The mesh with one vertex per corner: simple, and positions shared by triangles stay identical.
fn build(
    geometry: &Geometry,
    positions: Vec<Vec3>,
    definitions: &HashMap<String, Definition>,
    folder: &Path,
    mut textures: Textures<'_>,
) -> Result<Mesh, MeshError> {
    let corners = &geometry.corners;
    // Normals are only worked out if some corner brings none.
    let creased = if corners.iter().all(|c| c.normal.is_some()) {
        Vec::new()
    } else {
        crease_normals(&positions)
    };
    let normals = corners
        .iter()
        .enumerate()
        .map(|(i, c)| match c.normal {
            Some(n) => geometry.normals[n].normalize_or_zero(),
            None => creased[i],
        })
        .collect();
    let uvs = corners
        .iter()
        .map(|c| c.uv.map_or(Vec2::ZERO, |uv| geometry.uvs[uv]))
        .collect();
    let colors = if geometry.colors.is_empty() {
        Vec::new()
    } else {
        corners
            .iter()
            .map(|c| geometry.colors[c.position].map_or(Rgba::WHITE, rgb))
            .collect()
    };
    let indices = (0..corners.len() as u32).collect();
    let mut mesh = Mesh::from_arrays(positions, indices, uvs, normals, colors)?;

    let mut materials: HashMap<&str, Material> = HashMap::new();
    let mut parts = Vec::new();
    for (i, (first, used)) in geometry.runs.iter().enumerate() {
        let end = geometry.runs.get(i + 1).map_or(corners.len() / 3, |r| r.0);
        let material = used.as_deref().and_then(|used| {
            let definition = definitions.get(used)?;
            Some(
                materials
                    .entry(used)
                    .or_insert_with(|| material(definition, folder, &mut textures))
                    .clone(),
            )
        });
        parts.push(Part {
            first_triangle: *first as u32,
            triangles: (end - first) as u32,
            material,
        });
    }
    mesh.set_parts(parts);
    Ok(mesh)
}

/// The file that a model or a material calls `name`, if it is an ordinary file. Programs on Windows
/// write `\` between folders, a comment may follow the name, and options such as `-s 1 1 1` may come
/// before it. A place on the network is not looked at.
fn find_file(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut names = vec![name];
    if let Some((before, _)) = name.split_once(" #") {
        names.push(before.trim_end());
    }
    if name.starts_with('-') {
        names.extend(name.split_whitespace().last());
    }
    names
        .iter()
        .filter(|n| !is_remote(n))
        .flat_map(|n| [folder.join(n), folder.join(n.replace('\\', "/"))])
        .find(|path| !links_to_network(path) && te_pak::is_file(path))
}

/// `true` when `path` goes through a link to a place on the network. Following such a link, even only
/// to ask whether there is a file, would give that host the sign-in of the user.
fn links_to_network(path: &Path) -> bool {
    let mut prefix = PathBuf::new();
    for part in path.components() {
        prefix.push(part);
        let mut at = prefix.clone();
        // A link may lead to another link; a chain longer than this leads nowhere useful.
        for _ in 0..8 {
            let Ok(target) = std::fs::read_link(&at) else {
                break;
            };
            if is_remote(&target.to_string_lossy()) {
                return true;
            }
            at = at
                .parent()
                .map_or_else(|| target.clone(), |p| p.join(&target));
        }
    }
    false
}

/// `true` for a name that Windows reads as a place on the network: `\\host\share`, or the same written
/// `\??\UNC\host\share`, with either slash. The model chooses its names, and only asking whether there
/// is such a file would already give that host the sign-in of the user.
fn is_remote(name: &str) -> bool {
    let name = name.replace('\\', "/");
    name.starts_with("//") || name.starts_with("/??/")
}

/// A file that is being read, which fails instead of giving more than a limit.
struct Bounded<R> {
    inner: R,
    limit: u64,
    /// Bytes given so far.
    read: u64,
}

impl Bounded<File> {
    /// Opens `path` if it is an ordinary file with something in it and no longer than `limit`. A
    /// device or a pipe could be read forever; so could the files Linux makes up under `/proc`, which
    /// call themselves empty.
    fn open(path: &Path, limit: u64) -> Result<Self, String> {
        let path = te_pak::real(path).map_err(|e| e.to_string())?;
        let metadata = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        if !metadata.is_file() {
            return Err("not an ordinary file".to_string());
        }
        match metadata.len() {
            0 => Err("the file is empty".to_string()),
            size if size > limit => Err(format!("larger than {limit} bytes")),
            _ => File::open(path)
                .map(|file| Bounded::new(file, limit))
                .map_err(|e| e.to_string()),
        }
    }
}

impl<R: Read> Bounded<R> {
    fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            limit,
            read: 0,
        }
    }
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // One byte more than is left is asked for, to tell a file that ends here from a longer one.
        let ask = (self.limit - self.read).saturating_add(1);
        let ask = usize::try_from(ask).map_or(buffer.len(), |ask| ask.min(buffer.len()));
        let count = self.inner.read(&mut buffer[..ask])?;
        self.read += count as u64;
        if self.read > self.limit {
            self.read = self.limit;
            return Err(io::Error::other(format!(
                "larger than {} bytes",
                self.limit
            )));
        }
        Ok(count)
    }
}

/// The materials of one model: each file is read once, however it is called, and all of them together
/// stay within a limit.
struct Materials<'a> {
    /// Asked before a file is read; `None` reads any.
    allow: Option<Allow<'a>>,
    definitions: HashMap<String, Definition>,
    /// The names that have been looked up, and the files they led to.
    names: HashSet<String>,
    files: HashSet<PathBuf>,
    /// Bytes that may still be read.
    room: u64,
}

impl Materials<'_> {
    fn new(room: u64) -> Self {
        Self {
            allow: None,
            definitions: HashMap::new(),
            names: HashSet::new(),
            files: HashSet::new(),
            room,
        }
    }

    /// Reads what a `mtllib` line names, unless it has been read already.
    fn add(&mut self, folder: &Path, line: &str) {
        if !self.names.insert(line.to_string()) {
            return;
        }
        // One line may name several files. The whole of it is tried first: a name may have spaces.
        if find_file(folder, line).is_none() {
            let names = line.split_once(" #").map_or(line, |(names, _)| names);
            let several: Vec<&str> = names
                .split_whitespace()
                .filter(|word| word.to_ascii_lowercase().ends_with(".mtl"))
                .collect();
            if !several.is_empty() {
                for name in several {
                    self.file(folder, name);
                }
                return;
            }
        }
        self.file(folder, line);
    }

    fn file(&mut self, folder: &Path, name: &str) {
        if let Err(e) = self.read(folder, name) {
            tracing::warn!("the materials in {name} could not be read: {e}");
        }
    }

    fn read(&mut self, folder: &Path, name: &str) -> Result<(), String> {
        let path = find_file(folder, name).ok_or("there is no such ordinary file")?;
        if self.allow.is_some_and(|allow| !allow(&path)) {
            return Err("reading this file is not allowed".to_string());
        }
        let file = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !self.files.insert(file) {
            return Ok(());
        }
        let mut reader = BufReader::new(Bounded::open(&path, self.room)?);
        let result = read_materials(&mut reader, &mut self.definitions);
        self.room -= reader.get_ref().read;
        result
    }
}

fn rgb(color: Vec3) -> Rgba {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    Rgba::rgb(channel(color.x), channel(color.y), channel(color.z))
}

fn material(definition: &Definition, folder: &Path, textures: &mut Textures<'_>) -> Material {
    let texture = definition
        .texture
        .as_deref()
        .and_then(|name| textures.get(folder, name));
    Material {
        color: definition.color.map_or(Rgba::WHITE, rgb),
        texture,
        emissive: definition.emissive.map_or(Rgba::BLACK, rgb),
        ..Material::default()
    }
}

/// The textures of one model: each file is read once, however it is called, and all of them together
/// stay within a limit.
struct Textures<'a> {
    /// Asked before a file is read; `None` reads any.
    allow: Option<Allow<'a>>,
    loaded: HashMap<PathBuf, Option<Arc<Texture>>>,
    /// Pixels that may still be used.
    room: u64,
}

impl Textures<'_> {
    fn new(room: u64) -> Self {
        Self {
            allow: None,
            loaded: HashMap::new(),
            room,
        }
    }

    /// The texture that a material calls `name`, relative to the folder of the model.
    fn get(&mut self, folder: &Path, name: &str) -> Option<Arc<Texture>> {
        // The model chooses the name, so the picture is only decoded if the file passes the same
        // checks as the others.
        let found = find_file(folder, name)
            .ok_or_else(|| "there is no such ordinary file".into())
            .and_then(|path| match self.allow {
                Some(allow) if !allow(&path) => Err("reading this file is not allowed".to_string()),
                _ => Ok(path),
            });
        let path =
            match found.and_then(|path| Bounded::open(&path, TEXTURE_FILE_LIMIT).map(|_| path)) {
                Ok(path) => path,
                Err(e) => {
                    tracing::warn!("texture {name} left out: {e}");
                    return None;
                }
            };
        let file = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if let Some(texture) = self.loaded.get(&file) {
            return texture.clone();
        }
        let texture = self.read(&path);
        self.loaded.insert(file, texture.clone());
        texture
    }

    fn read(&mut self, path: &Path) -> Option<Arc<Texture>> {
        if self.room < LEAST_TEXELS {
            tracing::warn!(
                "texture {} left out: the model has too many textures",
                path.display()
            );
            return None;
        }
        let loaded = te_pak::real(path)
            .map_err(|e| e.to_string())
            .and_then(|real| te_gfx::io::load(&real).map_err(|e| e.to_string()));
        match loaded {
            Ok(image) => {
                let image = fitted(image, self.room);
                let used = u64::from(image.width()) * u64::from(image.height());
                self.room = self.room.saturating_sub(used);
                Some(Arc::new(
                    Texture::new(&image)
                        .filtered(TextureFilter::Bilinear)
                        .mipmapped(),
                ))
            }
            Err(e) => {
                tracing::warn!("texture left out: {e}");
                None
            }
        }
    }
}

/// `image`, made smaller if its longest side or its number of pixels is too big.
fn fitted(image: Framebuffer, room: u64) -> Framebuffer {
    let (width, height) = (image.width(), image.height());
    let longest = width.max(height).max(1);
    let mut scale = (f64::from(TEXTURE_SIDE) / f64::from(longest)).min(1.0);
    let pixels = f64::from(width) * f64::from(height) * scale * scale;
    if pixels > room as f64 {
        scale *= (room as f64 / pixels).sqrt();
    }
    if scale >= 1.0 {
        return image;
    }
    // A little is added so that a side that comes out whole is not rounded down to one less.
    let side = |length: u32| ((f64::from(length) * scale + 1e-6) as u32).max(1);
    resize(&image, side(width), side(height), Filter::Smooth)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test, emptied first.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("te-3d-obj-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_place_on_the_network_is_not_followed() {
        let dir = folder("network-link");
        std::os::unix::fs::symlink("//host/share/skin.png", dir.join("direct.png")).unwrap();
        std::os::unix::fs::symlink("direct.png", dir.join("twice.png")).unwrap();
        std::os::unix::fs::symlink("//host/share", dir.join("there")).unwrap();
        std::fs::write(dir.join("real.png"), "x").unwrap();
        for bad in ["direct.png", "twice.png", "there/skin.png"] {
            assert!(links_to_network(&dir.join(bad)), "{bad}");
            assert_eq!(find_file(&dir, bad), None, "{bad}");
        }
        assert_eq!(find_file(&dir, "real.png"), Some(dir.join("real.png")));
    }

    #[test]
    fn a_model_keeps_its_materials_and_textures() {
        let dir = folder("materials");
        let skin = te_gfx::Framebuffer::filled(2, 2, Rgba::rgb(10, 200, 30));
        te_gfx::io::save_png(&skin, dir.join("skin.png")).unwrap();
        std::fs::write(
            dir.join("thing.mtl"),
            "newmtl red\nKd 1 0 0\nKe 0 0.5 0\nnewmtl painted\nKd 1 1 1\nmap_Kd skin.png\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("thing.obj"),
            "mtllib thing.mtl\n\
             v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 -1\n\
             vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n\
             usemtl painted\nf 1/1 2/2 3/3 4/4\n\
             usemtl red\nf 1 5 2\n",
        )
        .unwrap();
        let mesh = load(&dir.join("thing.obj"), false).unwrap();
        // The square is split in two triangles.
        assert_eq!(mesh.triangles(), 3);
        let materials: Vec<&Material> = mesh
            .parts()
            .iter()
            .filter(|p| p.triangles > 0)
            .map(|p| p.material.as_ref().unwrap())
            .collect();
        assert_eq!(materials.len(), 2);
        let painted = materials.iter().find(|m| m.texture.is_some()).unwrap();
        assert_eq!(painted.texture.as_ref().unwrap().width(), 2);
        let red = materials.iter().find(|m| m.texture.is_none()).unwrap();
        assert_eq!(red.color, Rgba::rgb(255, 0, 0));
        assert_eq!(red.emissive, Rgba::rgb(0, 128, 0));
        // The square has no normals of its own: they are computed and face the viewer.
        assert_eq!(mesh.normals()[0], Vec3::Z);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_and_unknown_files_give_errors() {
        let dir = folder("broken");
        let write = |name: &str, text: &str| {
            std::fs::write(dir.join(name), text).unwrap();
            load(&dir.join(name), false)
        };
        assert!(write("empty.obj", "v 0 0 0\n").is_err());
        assert!(write("outside.obj", "v 0 0 0\nf 1 2 3\n").is_err());
        assert!(
            write("model.stl", "")
                .unwrap_err()
                .to_string()
                .contains("OBJ")
        );
        assert!(
            write("model.gltf", "{}")
                .unwrap_err()
                .to_string()
                .contains("glTF")
        );
        assert!(load(&dir.join("missing.obj"), false).is_err());
        // A missing material file or texture is not fatal.
        let obj = "mtllib none.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        assert_eq!(write("bare.obj", obj).unwrap().triangles(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_material_file_that_is_no_ordinary_file_is_left_out() {
        let dir = folder("devices");
        std::fs::create_dir_all(dir.join("folder.mtl")).unwrap();
        let huge = std::fs::File::create(dir.join("huge.mtl")).unwrap();
        huge.set_len(MATERIALS_LIMIT + 1).unwrap();
        let mut named = vec!["folder.mtl", "huge.mtl"];
        if cfg!(unix) {
            named.push("/dev/zero");
        }
        for file in named {
            let obj = format!("mtllib {file}\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl a\nf 1 2 3\n");
            std::fs::write(dir.join("thing.obj"), obj).unwrap();
            let mesh = load(&dir.join("thing.obj"), false).unwrap();
            assert_eq!(mesh.triangles(), 1, "{file}");
            assert!(mesh.parts().iter().all(|p| p.material.is_none()), "{file}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Writes `obj` (and `mtl` as `thing.mtl`) in a folder of its own and loads it.
    fn load_text(dir: &Path, obj: &str, mtl: &str) -> Result<Mesh, MeshError> {
        std::fs::write(dir.join("thing.mtl"), mtl).unwrap();
        std::fs::write(dir.join("thing.obj"), obj).unwrap();
        load(&dir.join("thing.obj"), false)
    }

    /// The material of the first part that has triangles.
    fn first_material(mesh: &Mesh) -> &Material {
        let part = mesh.parts().iter().find(|p| p.triangles > 0).unwrap();
        part.material.as_ref().expect("a material")
    }

    const ONE_TRIANGLE: &str = "mtllib thing.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl a\nf 1 2 3\n";

    #[test]
    fn short_or_odd_color_lines_do_not_panic() {
        let dir = folder("colors");
        for key in ["Ka", "Kd", "Ks", "Ke"] {
            for values in ["", "1", "1 2", "spectral file.rfl", "x y z"] {
                let mtl = format!("newmtl a\n{key} {values}\n");
                let mesh = load_text(&dir, ONE_TRIANGLE, &mtl).unwrap();
                first_material(&mesh);
            }
        }
        // One number stands for all three.
        let mesh = load_text(&dir, ONE_TRIANGLE, "newmtl a\nKd 0.5\nKe 1\n").unwrap();
        assert_eq!(first_material(&mesh).color, Rgba::rgb(128, 128, 128));
        assert_eq!(first_material(&mesh).emissive, Rgba::WHITE);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn texture_coordinates_stay_with_their_own_faces() {
        let dir = folder("mixed-uv");
        let quads = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 2 0 0\nv 3 0 0\nv 3 1 0\nv 2 1 0\n\
                     vt 0.25 0.25\nvt 0.75 0.25\nvt 0.75 0.75\nvt 0.25 0.75\n";
        let plain = "f 1 2 3 4\n";
        let textured = "f 5/1 6/2 7/3 8/4\n";
        for faces in [[plain, textured], [textured, plain]] {
            let obj = format!("{quads}{}{}", faces[0], faces[1]);
            let mesh = load_text(&dir, &obj, "").unwrap();
            for (p, uv) in mesh.positions().iter().zip(mesh.uvs()) {
                let wanted = if p.x < 1.5 {
                    Vec2::ZERO
                } else {
                    Vec2::new(0.25 + 0.5 * (p.x - 2.0), 0.25 + 0.5 * p.y)
                };
                assert_eq!(*uv, wanted, "at {p}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ordinary_variants_of_the_text_are_understood() {
        let dir = folder("variants");
        let mtl = "\u{feff}newmtl Material #25\nNs\nd\nillum\nmap_Ks\nKd 1 0 0 # red\n";
        for obj in [
            // A byte order mark, as some Windows editors add.
            "\u{feff}v 0 0 0\nmtllib thing.mtl\nv 1 0 0\nv 0 1 0\nusemtl Material #25\nf 1 2 3\n",
            // Comments after the numbers, and tabs after the keywords.
            "mtllib\tthing.mtl\nv 0 0 0 # a\nv\t1 0 0 #b\nv 0 1 0\nusemtl\tMaterial #25\nf 1 2 3 # tri\n",
            // A line that goes on, and Windows line ends.
            "mtllib thing.mtl\r\nv 0 0 0\r\nv 1 0 \\\r\n0\r\nv 0 1 0\r\nusemtl Material #25\r\nf 1 \\\r\n2 3\r\n",
        ] {
            let mesh = load_text(&dir, obj, mtl).unwrap();
            assert_eq!(mesh.triangles(), 1, "{obj:?}");
            assert_eq!(mesh.positions()[1], Vec3::X, "{obj:?}");
            assert_eq!(first_material(&mesh).color, Rgba::rgb(255, 0, 0), "{obj:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn indices_far_out_of_range_are_errors() {
        let dir = folder("indices");
        let start = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvn 0 0 1\n";
        // A 0 after the vertex means that the corner has none, as some programs write it.
        let mesh = load_text(&dir, &format!("{start}f 1/1 2/0 3/1/0\n"), "").unwrap();
        assert_eq!(mesh.triangles(), 1);
        for face in [
            "f 1 2 9\n",
            "f 1 2 0\n",
            "f 1 2 -4\n",
            "f 1/9 2 3\n",
            "f 1/-100 2 3\n",
            "f 1/9223372036854775809 2 3\n",
            "f 1//6148914691236517206 2 3\n",
            "f 1 2 18446744073709551617\n",
        ] {
            assert!(
                load_text(&dir, &format!("{start}{face}"), "").is_err(),
                "{face}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_picture_under_several_names_is_loaded_once() {
        let dir = folder("names");
        let picture = te_gfx::Framebuffer::filled(2, 2, Rgba::rgb(10, 200, 30));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        te_gfx::io::save_png(&picture, dir.join("sub/t.png")).unwrap();
        // Programs on Windows write the second way.
        let names = ["sub/t.png", "sub\\t.png", "./sub/t.png", "sub/../sub/t.png"];
        let mut obj = String::from("mtllib thing.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\n");
        let mut mtl = String::new();
        for (i, name) in names.iter().enumerate() {
            obj += &format!("usemtl m{i}\nf 1 2 3\n");
            mtl += &format!("newmtl m{i}\nmap_Kd {name}\n");
        }
        let mesh = load_text(&dir, &obj, &mtl).unwrap();
        let textures: Vec<&Arc<Texture>> = mesh
            .parts()
            .iter()
            .map(|p| p.material.as_ref().unwrap().texture.as_ref().unwrap())
            .collect();
        assert_eq!(textures.len(), names.len());
        assert!(textures.iter().all(|t| Arc::ptr_eq(t, textures[0])));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_huge_texture_is_made_smaller() {
        let dir = folder("huge-texture");
        let picture = te_gfx::Framebuffer::filled(4000, 40, Rgba::rgb(10, 200, 30));
        te_gfx::io::save_png(&picture, dir.join("t.png")).unwrap();
        let mesh = load_text(&dir, ONE_TRIANGLE, "newmtl a\nmap_Kd t.png\n").unwrap();
        let texture = first_material(&mesh).texture.as_ref().unwrap();
        assert_eq!((texture.width(), texture.height()), (2048, 20));
        assert_eq!(texture.sample(0.5, 0.5, 0), Rgba::rgb(10, 200, 30));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_named_as_a_texture_does_not_stop_the_loader() {
        let dir = folder("pipe");
        let made = std::process::Command::new("mkfifo")
            .arg(dir.join("pipe.png"))
            .status()
            .unwrap();
        assert!(made.success());
        let (sender, receiver) = std::sync::mpsc::channel();
        let inside = dir.clone();
        std::thread::spawn(move || {
            let mesh = load_text(&inside, ONE_TRIANGLE, "newmtl a\nmap_Kd pipe.png\n");
            let textured = first_material(&mesh.unwrap()).texture.is_some();
            sender.send(textured).unwrap();
        });
        let textured = receiver.recv_timeout(std::time::Duration::from_secs(10));
        assert_eq!(textured, Ok(false), "the loader waits for the pipe");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_textures_of_a_model_share_a_limited_room() {
        let dir = folder("room");
        for name in ["a.png", "b.png"] {
            let picture = te_gfx::Framebuffer::filled(200, 200, Rgba::WHITE);
            te_gfx::io::save_png(&picture, dir.join(name)).unwrap();
        }
        let mut textures = Textures::new(10_000);
        // The first one is made to fit what there is, which leaves nothing for the second.
        let first = textures.get(&dir, "a.png").unwrap();
        assert_eq!((first.width(), first.height()), (100, 100));
        assert!(textures.get(&dir, "b.png").is_none());
        // The same file again costs nothing.
        assert!(textures.get(&dir, "./a.png").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_face_with_a_notch_keeps_it() {
        let dir = folder("notch");
        // An L of area 5, its corners given from three starting points, and an arrow head of area 2.
        let l = "v 0 0 0\nv 3 0 0\nv 3 1 0\nv 1 1 0\nv 1 3 0\nv 0 3 0\n";
        let arrow = "v 0 0 0\nv 4 1 0\nv 0 2 0\nv 2 1 0\n";
        for (points, face, area) in [
            (l, "f 1 2 3 4 5 6", 5.0),
            (l, "f 3 4 5 6 1 2", 5.0),
            (l, "f 5 6 1 2 3 4", 5.0),
            (arrow, "f 1 2 3 4", 2.0),
            (arrow, "f 2 3 4 1", 2.0),
        ] {
            // As written, seen from behind, and standing in the other two planes.
            for swap in [[0, 1, 2], [1, 2, 0], [2, 0, 1]] {
                for backwards in [false, true] {
                    let points: String = points
                        .lines()
                        .map(|line| {
                            let v: Vec<&str> = line.split_whitespace().skip(1).collect();
                            format!("v {} {} {}\n", v[swap[0]], v[swap[1]], v[swap[2]])
                        })
                        .collect();
                    let mut corners: Vec<&str> = face.split_whitespace().skip(1).collect();
                    if backwards {
                        corners.reverse();
                    }
                    let obj = format!("{points}f {}\n", corners.join(" "));
                    let mesh = load_text(&dir, &obj, "").unwrap();
                    let triangles: Vec<Vec3> = mesh
                        .positions()
                        .chunks_exact(3)
                        .map(|t| (t[1] - t[0]).cross(t[2] - t[0]) * 0.5)
                        .collect();
                    assert_eq!(triangles.len(), corners.len() - 2, "{obj}");
                    // The triangles cover the shape and nothing else, and all face the same way.
                    let sum: f32 = triangles.iter().map(|t| t.length()).sum();
                    assert_eq!(sum, area, "{obj}");
                    assert_eq!(triangles.iter().sum::<Vec3>().length(), area, "{obj}");
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_fitted_model_keeps_its_shape_however_far_it_was_drawn() {
        let dir = folder("fitted");
        // A square of side 2, thirty million units away: single precision has steps of 2 there.
        let obj = "v 30000000 0 0\nv 30000001 0 0\nv 30000001 1 0\nv 30000000 1 0\nf 1 2 3 4\n";
        std::fs::write(dir.join("far.obj"), obj).unwrap();
        let mesh = load(&dir.join("far.obj"), true).unwrap();
        let (center, radius) = mesh.bounds();
        assert!(
            center.length() < 1e-6 && (radius - 1.0).abs() < 1e-6,
            "{center} {radius}"
        );
        let side = std::f32::consts::FRAC_1_SQRT_2;
        for p in mesh.positions() {
            assert!(
                (p.x.abs() - side).abs() < 1e-6 && (p.y.abs() - side).abs() < 1e-6,
                "{p}"
            );
        }
        // Without fitting it stays where it was drawn.
        assert!(load(&dir.join("far.obj"), false).unwrap().bounds().0.x > 2.9e7);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Runs `work` on another thread and fails if it takes more than `seconds`.
    fn within<T: Send + 'static>(seconds: u64, work: impl FnOnce() -> T + Send + 'static) -> T {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send(work()));
        receiver
            .recv_timeout(std::time::Duration::from_secs(seconds))
            .expect("the loader takes too long or fails")
    }

    /// Linux calls these files empty, and gives bytes for as long as they are read.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_that_calls_itself_empty_and_never_ends_is_not_read() {
        let dir = folder("endless");
        let endless = "/proc/self/pagemap";
        for link in ["model.obj", "skin.jpg"] {
            std::os::unix::fs::symlink(endless, dir.join(link)).unwrap();
        }
        let inside = dir.clone();
        within(20, move || {
            let mesh = load_text(
                &inside,
                &format!("mtllib {endless}\n{ONE_TRIANGLE}"),
                "newmtl a\nKd 1 0 0\n",
            )
            .unwrap();
            assert_eq!(first_material(&mesh).color, Rgba::rgb(255, 0, 0));
            let error = load(&inside.join("model.obj"), false).unwrap_err();
            assert!(error.to_string().contains("empty"), "{error}");
        });
        // A picture that calls itself empty is not handed to the decoder, which would read it all.
        let mut textures = Textures::new(MODEL_TEXELS);
        assert!(textures.get(&dir, "skin.jpg").is_none());
        assert!(textures.loaded.is_empty(), "the decoder was given the file");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_longer_than_its_limit_is_not_read_past_it() {
        let read = |length: usize| {
            let mut out = Vec::new();
            Bounded::new(io::repeat(b'x').take(length as u64), 100)
                .read_to_end(&mut out)
                .map(|_| out.len())
        };
        assert_eq!(read(100).unwrap(), 100);
        assert!(read(101).is_err());
        // It fails at the limit, so an endless one ends too.
        assert!(
            Bounded::new(io::repeat(b'x'), 100)
                .read_to_end(&mut Vec::new())
                .is_err()
        );
    }

    #[test]
    fn a_material_file_named_again_and_again_is_read_once() {
        let dir = folder("repeated");
        let mtl: String = (0..5000)
            .map(|i| format!("newmtl m{i}\nKd 1 0 0\n"))
            .collect();
        let obj = "mtllib thing.mtl\nmtllib ./thing.mtl\n".repeat(20_000)
            + "v 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl m1\nf 1 2 3\n";
        let inside = dir.clone();
        let mesh = within(60, move || load_text(&inside, &obj, &mtl).unwrap());
        assert_eq!(first_material(&mesh).color, Rgba::rgb(255, 0, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_material_files_of_a_model_share_a_limited_room() {
        let dir = folder("material-room");
        let padding = "#".repeat(MATERIALS_LIMIT as usize / 2);
        for (file, name) in [("a.mtl", "a"), ("b.mtl", "b")] {
            let mtl = format!("newmtl {name}\nKd 1 0 0\n{padding}\n");
            std::fs::write(dir.join(file), mtl).unwrap();
        }
        let obj = "mtllib a.mtl\nmtllib b.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\n\
                   usemtl a\nf 1 2 3\nusemtl b\nf 1 2 3\n";
        let mesh = load_text(&dir, obj, "").unwrap();
        let read: Vec<bool> = mesh.parts().iter().map(|p| p.material.is_some()).collect();
        assert_eq!(read, [true, false]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn long_runs_of_continued_lines_and_long_names_take_no_longer_than_their_size() {
        let dir = folder("slow");
        let corners = "v 0 0 0\nv 1 0 0\nv 0 1 0\n";
        // Lines that only go on, alone and after a long first word.
        let blank = format!("{corners}f 1 2 3\n{}", "\\\n".repeat(400_000));
        let word = format!(
            "{corners}f 1 2 3\n{}{}",
            "x".repeat(1 << 20),
            "\\\n".repeat(400_000)
        );
        // A long name used by many faces, and followed by many lines in the material file.
        let name = "n".repeat(2 << 20);
        let faces = format!("{corners}usemtl {name}\n{}", "f 1 2 3\n".repeat(200_000));
        let lines = format!("newmtl {name}\n{}", "Kd 1 0 0\n".repeat(200_000));
        for (obj, mtl, triangles) in [
            (blank, String::new(), 1),
            (word, String::new(), 1),
            (faces, String::new(), 200_000),
            (format!("mtllib thing.mtl\n{corners}f 1 2 3\n"), lines, 1),
        ] {
            let inside = dir.clone();
            let mesh = within(30, move || load_text(&inside, &obj, &mtl).unwrap());
            assert_eq!(mesh.triangles(), triangles);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_vertex_that_is_not_a_number_is_reported_with_the_file_and_line() {
        let dir = folder("not-numbers");
        let rest = "v 1 0 0\nv 0 1 0\nf 1 2 3\n";
        for vertex in ["v nan 0 0", "v 0 inf 0", "v 0 0 -1e400", "v 1 1 1 nan"] {
            let error = load_text(&dir, &format!("# a\n{vertex}\n{rest}"), "").unwrap_err();
            let error = error.to_string();
            assert!(error.contains("thing.obj: line 2: "), "{vertex}: {error}");
        }
        // Too large only once it is rounded to single precision: the file is still named.
        let error = load_text(&dir, &format!("v 1e39 0 0\n{rest}"), "").unwrap_err();
        assert!(error.to_string().contains("thing.obj: "), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_model_of_too_many_triangles_is_refused() {
        let dir = folder("too-many");
        // One face of a few million corners: a file of a few megabytes.
        let corners = "1 ".repeat(2_000_003);
        let obj = format!("v 0 0 0\nf {corners}\n");
        let error = load_text(&dir, &obj, "").unwrap_err().to_string();
        assert!(error.contains("thing.obj: line 2: more than"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_of_places_on_the_network_are_told_apart() {
        for name in [
            "//host/share/a.mtl",
            "\\\\host\\share\\a.mtl",
            "\\/host/share/a.mtl",
            "/\\host\\share\\a.mtl",
            "\\\\?\\UNC\\host\\share\\a.mtl",
            "\\??\\UNC\\host\\share\\a.mtl",
        ] {
            assert!(is_remote(name), "{name}");
        }
        for name in [
            "a.mtl",
            "sub//a.mtl",
            "sub\\\\a.mtl",
            "/a.mtl",
            "\\a.mtl",
            "../a.mtl",
            "C:\\a.mtl",
        ] {
            assert!(!is_remote(name), "{name}");
        }
    }

    /// On Windows a name that starts with two slashes is a place on the network, and asking whether
    /// there is a file there already talks to that host. Linux reads it as an ordinary path, which
    /// shows that it is not looked at.
    #[cfg(unix)]
    #[test]
    fn a_model_cannot_name_a_place_on_the_network() {
        let dir = folder("network");
        let skin = te_gfx::Framebuffer::filled(2, 2, Rgba::WHITE);
        te_gfx::io::save_png(&skin, dir.join("skin.png")).unwrap();
        std::fs::write(dir.join("away.mtl"), "newmtl a\nKd 1 0 0\n").unwrap();
        let here = dir.display().to_string();
        for start in [here.clone(), here.replace('/', "\\")] {
            let slash = &start[..1];
            let library = format!("{slash}{start}{slash}away.mtl");
            for line in [
                library.clone(),
                format!("{library} # a"),
                format!("x.mtl {library}"),
            ] {
                let obj = ONE_TRIANGLE.replace("thing.mtl", &line);
                let mesh = load_text(&dir, &obj, "").unwrap();
                assert!(mesh.parts().iter().all(|p| p.material.is_none()), "{line}");
            }
            let picture = format!("{slash}{start}{slash}skin.png");
            for line in [picture.clone(), format!("-s 1 1 1 {picture}")] {
                let mtl = format!("newmtl a\nmap_Kd {line}\n");
                let mesh = load_text(&dir, ONE_TRIANGLE, &mtl).unwrap();
                assert!(first_material(&mesh).texture.is_none(), "{line}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn several_material_files_may_be_named_on_one_line() {
        let dir = folder("several");
        std::fs::write(dir.join("a.mtl"), "newmtl red\nKd 1 0 0\n").unwrap();
        std::fs::write(dir.join("b.MTL"), "newmtl green\nKd 0 1 0\n").unwrap();
        std::fs::write(dir.join("two words.mtl"), "newmtl blue\nKd 0 0 1\n").unwrap();
        let faces = "v 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl red\nf 1 2 3\n\
                     usemtl green\nf 1 2 3\nusemtl blue\nf 1 2 3\n";
        let obj = format!("mtllib a.mtl b.MTL # both\nmtllib two words.mtl\n{faces}");
        let mesh = load_text(&dir, &obj, "").unwrap();
        let colors: Vec<Option<Rgba>> = mesh
            .parts()
            .iter()
            .map(|p| p.material.as_ref().map(|m| m.color))
            .collect();
        let rgb = |r, g, b| Some(Rgba::rgb(r, g, b));
        assert_eq!(colors, [rgb(255, 0, 0), rgb(0, 255, 0), rgb(0, 0, 255)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_filter_decides_which_files_are_read_and_sees_them() {
        let dir = std::env::temp_dir().join(format!("te-3d-filter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("thing.mtl"),
            "newmtl a\nKd 1 0 0\nmap_Kd skin.png\n",
        )
        .unwrap();
        let skin = Framebuffer::filled(2, 2, Rgba::WHITE);
        te_gfx::io::save_png(&skin, dir.join("skin.png")).unwrap();
        std::fs::write(
            dir.join("thing.obj"),
            "mtllib thing.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl a\nf 1 2 3\n",
        )
        .unwrap();
        let path = dir.join("thing.obj");

        let seen = std::cell::RefCell::new(Vec::new());
        let mesh = load_filtered(&path, false, &|file| {
            seen.borrow_mut()
                .push(file.file_name().unwrap().to_string_lossy().into_owned());
            true
        })
        .unwrap();
        assert_eq!(*seen.borrow(), ["thing.obj", "thing.mtl", "skin.png"]);
        assert!(mesh.parts()[0].material.as_ref().unwrap().texture.is_some());

        // Without the materials the mesh loads, with no material of its own.
        let mesh = load_filtered(&path, false, &|file| file.extension().unwrap() == "obj").unwrap();
        assert!(mesh.parts()[0].material.is_none());
        let mesh = load_filtered(&path, false, &|file| file.extension().unwrap() != "png").unwrap();
        assert!(mesh.parts()[0].material.as_ref().unwrap().texture.is_none());
        assert!(load_filtered(&path, false, &|_| false).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
