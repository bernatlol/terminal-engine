//! `Mesh`, `Material` and `GridMap` (`docs/API.md` §8).
//!
//! A mesh is a shape that does not change; a material does, and every `MeshInstance` that has it looks
//! as it does now. A `GridMap` is a node that holds the level of the raycaster.

use std::cell::RefCell;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use glam::{DVec2, DVec3, Vec3};
use te_3d::{GridMap, Shading};
use te_gfx::Rgba;
use te_scene::{NodeKind, Tree};

use crate::assets::{self, Source};
use crate::engine::{Setup, Shared};
use crate::error::{ApiError, ApiResult};
use crate::host::Change;
use crate::image::Image;
use crate::node::{self, NodeHandle, NodeId};
use crate::permissions;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Mesh", Group::Base),
    ("Mesh.cube", Group::Base),
    ("Mesh.sphere", Group::Base),
    ("Mesh.plane", Group::Base),
    ("Mesh.cylinder", Group::Base),
    ("Mesh.load", Group::Base),
    ("Mesh.from_arrays", Group::Base),
    ("te.Material", Group::Base),
    ("Material.color", Group::Base),
    ("Material.texture", Group::Base),
    ("Material.shading", Group::Base),
    ("Material.emissive", Group::Base),
    ("Material.double_sided", Group::Base),
    ("Material.wireframe", Group::Base),
    ("te.GridMap", Group::Base),
    ("GridMap.get", Group::Base),
    ("GridMap.set", Group::Base),
    ("GridMap.slide", Group::Base),
];

/// Most triangles of a mesh made from arrays, as of a loaded model.
const MOST_TRIANGLES: usize = 2_000_000;
/// Largest size of a primitive shape, and largest coordinate of a vertex.
const LARGEST: f64 = 1.0e9;
/// Most cells along a side of a `GridMap`.
const MOST_CELLS: usize = 4096;
/// Segments around a sphere when none are asked for.
const SPHERE_SEGMENTS: i64 = 24;

/// The meshes of a run. Meshes and materials belong to the script objects that hold them.
pub(crate) struct State {
    /// The models that were loaded, to load them again when their files change.
    models: Vec<Model>,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State { models: Vec::new() }
    }
}

/// The shape of a mesh, which a changed model file replaces.
type Shape = RefCell<Arc<te_3d::Mesh>>;

/// A model that was loaded from a file.
struct Model {
    shape: Weak<Shape>,
    file: PathBuf,
    /// Every file that loading it read: the model, its materials and their textures.
    read: Vec<PathBuf>,
}

/// A `te.Mesh`. Clones are the same shape.
#[derive(Debug, Clone)]
pub struct Mesh(Rc<Shape>);

/// A measure of a primitive shape.
fn measure(function: &str, what: &str, value: Option<f64>, default: f64) -> ApiResult<f32> {
    let value = value.unwrap_or(default);
    if !(0.0..=LARGEST).contains(&value) {
        return Err(ApiError::value(format!(
            "{function}: {what} must be a number from 0 to 1000000000"
        )));
    }
    Ok(value as f32)
}

/// A point or direction given by a script, in the precision of the renderer.
fn point(function: &str, v: DVec3) -> ApiResult<glam::Vec3> {
    if !(v.is_finite() && v.abs().max_element() <= LARGEST) {
        return Err(ApiError::value(format!(
            "{function}: a coordinate is not a number from -1000000000 to 1000000000"
        )));
    }
    Ok(v.as_vec3())
}

impl Mesh {
    /// The shape itself, for the renderer.
    pub(crate) fn shape(&self) -> Arc<te_3d::Mesh> {
        self.0.borrow().clone()
    }

    /// Tells meshes apart: clones are the same mesh.
    pub fn id(&self) -> u64 {
        Rc::as_ptr(&self.0) as u64
    }

    /// A number that stands for the vertices, triangles, colors and materials of the shape.
    pub fn content_key(&self) -> u64 {
        self.0.borrow().content_hash()
    }

    /// The bytes that its vertices, triangles and textures take.
    pub fn bytes(&self) -> usize {
        self.0.borrow().bytes()
    }

    /// The number of triangles.
    pub fn triangles(&self) -> usize {
        self.0.borrow().triangles()
    }

    fn made(mesh: te_3d::Mesh) -> Mesh {
        Mesh(Rc::new(RefCell::new(Arc::new(mesh))))
    }

    /// `Mesh.cube(s=1)`: a cube of side `s`.
    pub fn cube(size: Option<f64>) -> ApiResult<Mesh> {
        let size = measure("Mesh.cube", "the side", size, 1.0)?;
        Ok(Mesh::made(te_3d::Mesh::cube(size)))
    }

    /// `Mesh.sphere(r=0.5, seg=24)`: a ball of radius `r` with `seg` slices around (3 to 512).
    pub fn sphere(radius: Option<f64>, segments: Option<i64>) -> ApiResult<Mesh> {
        let radius = measure("Mesh.sphere", "the radius", radius, 0.5)?;
        let segments = segments.unwrap_or(SPHERE_SEGMENTS).clamp(3, 512) as u32;
        Ok(Mesh::made(te_3d::Mesh::sphere(radius, segments)))
    }

    /// `Mesh.plane(s=1)`: a square of side `s` on the ground.
    pub fn plane(size: Option<f64>) -> ApiResult<Mesh> {
        let size = measure("Mesh.plane", "the side", size, 1.0)?;
        Ok(Mesh::made(te_3d::Mesh::plane(size)))
    }

    /// `Mesh.cylinder(r=0.5, h=1)`: an upright cylinder.
    pub fn cylinder(radius: Option<f64>, height: Option<f64>) -> ApiResult<Mesh> {
        let radius = measure("Mesh.cylinder", "the radius", radius, 0.5)?;
        let height = measure("Mesh.cylinder", "the height", height, 1.0)?;
        Ok(Mesh::made(te_3d::Mesh::cylinder(radius, height)))
    }

    /// `Mesh.from_arrays(vertices, indices, uvs, normals, colors)`: three indices per triangle,
    /// counter-clockwise seen from the front; the last three lists are empty or have one value per
    /// vertex.
    pub fn from_arrays(
        vertices: &[DVec3],
        indices: &[i64],
        uvs: &[DVec2],
        normals: &[DVec3],
        colors: &[Rgba],
    ) -> ApiResult<Mesh> {
        let function = "Mesh.from_arrays";
        if indices.len() / 3 > MOST_TRIANGLES || vertices.len() > 3 * MOST_TRIANGLES {
            return Err(ApiError::value(format!(
                "{function}: more than {MOST_TRIANGLES} triangles"
            )));
        }
        let points = |list: &[DVec3]| -> ApiResult<Vec<glam::Vec3>> {
            list.iter().map(|&v| point(function, v)).collect()
        };
        let uvs = uvs
            .iter()
            .map(|&v| point(function, v.extend(0.0)).map(|v| v.truncate()))
            .collect::<ApiResult<Vec<_>>>()?;
        let indices = indices
            .iter()
            .map(|&i| {
                u32::try_from(i).map_err(|_| {
                    ApiError::value(format!("{function}: an index points outside the vertices"))
                })
            })
            .collect::<ApiResult<Vec<_>>>()?;
        te_3d::Mesh::from_arrays(
            points(vertices)?,
            indices,
            uvs,
            points(normals)?,
            colors.to_vec(),
        )
        .map(Mesh::made)
        .map_err(|e| ApiError::value(format!("{function}: {e}")))
    }

    /// `Mesh.load(path)`: an OBJ model with its materials and textures. A file that the model names
    /// and the program may not read is left out (the user is not asked about those).
    pub fn load(shared: &Shared, path: &str) -> ApiResult<Mesh> {
        let function = "Mesh.load";
        let missing = || ApiError::file_not_found(format!("{function}: no such file: {path}"));
        let file = match assets::source(shared, function, path)? {
            // Nothing is built into the program.
            Source::Project(name) if name.starts_with("res://") => return Err(missing()),
            Source::Project(name) => shared.project().root.join(name),
            Source::Outside(file) => file,
        };
        if !file.is_file() {
            return Err(missing());
        }
        let (mesh, read) = read_model(shared, &file);
        let mesh = mesh
            .ok_or_else(|| {
                ApiError::value(format!("{function}: {path}: this file cannot be decoded"))
            })?
            .map(Mesh::made)
            .map_err(|e| ApiError::value(format!("{function}: {e}")))?;
        let model = Model {
            shape: Rc::downgrade(&mesh.0),
            file,
            read,
        };
        shared.with(|e| {
            let models = &mut e.mesh.models;
            models.retain(|m| m.shape.strong_count() > 0);
            models.push(model);
        });
        Ok(mesh)
    }
}

/// Reads a model, and gives with it every file that was read for it. `None` when the decoder could
/// not cope with the file.
#[allow(clippy::type_complexity)]
fn read_model(
    shared: &Shared,
    file: &Path,
) -> (Option<Result<te_3d::Mesh, te_3d::MeshError>>, Vec<PathBuf>) {
    let read = RefCell::new(vec![file.to_path_buf()]);
    let allow = |named: &Path| {
        let allowed = permissions::permitted(shared, named);
        if allowed {
            read.borrow_mut().push(named.to_path_buf());
        }
        allowed
    };
    let mesh = te_core::panic::contain(|| te_3d::Mesh::load_filtered(file, &allow));
    (mesh, read.into_inner())
}

/// The files that the models in use were read from.
pub(crate) fn files(shared: &Shared) -> Vec<PathBuf> {
    shared.with(|e| {
        let models = e.mesh.models.iter();
        models
            .filter(|m| m.shape.strong_count() > 0)
            .flat_map(|m| m.read.iter().cloned())
            .collect()
    })
}

/// Loads again the models of which a file changed. One that cannot be read keeps its shape.
pub(crate) fn reload(shared: &Shared, changes: &[Change]) {
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let changed: Vec<PathBuf> = changes.iter().map(|c| real(&c.path)).collect();
    let stale: Vec<(Weak<Shape>, PathBuf)> = shared.with(|e| {
        let models = e.mesh.models.iter();
        models
            .filter(|m| m.read.iter().any(|file| changed.contains(&real(file))))
            .map(|m| (m.shape.clone(), m.file.clone()))
            .collect()
    });
    for (weak, file) in stale {
        let Some(shape) = weak.upgrade() else {
            continue;
        };
        let (mesh, read) = read_model(shared, &file);
        match mesh {
            Some(Ok(mesh)) => *shape.borrow_mut() = Arc::new(mesh),
            Some(Err(error)) => tracing::warn!("keeping the old model: {error}"),
            None => tracing::warn!("keeping the old model: {} cannot be read", file.display()),
        }
        // The files it names now, which may be others.
        shared.with(|e| {
            let mut models = e.mesh.models.iter_mut();
            if let Some(model) = models.find(|m| m.shape.ptr_eq(&weak)) {
                model.read = read;
            }
        });
    }
}

/// What a `Material` is like.
#[derive(Debug, Clone)]
struct Look {
    color: Rgba,
    texture: Option<Image>,
    shading: Shading,
    emissive: Rgba,
    double_sided: bool,
    wireframe: bool,
}

/// The keyword arguments of `te.Material(...)`. `None` is "not given".
#[derive(Debug, Clone, Default)]
pub struct MaterialArgs<'a> {
    /// `color`, white by default.
    pub color: Option<Rgba>,
    /// `texture`.
    pub texture: Option<Image>,
    /// `shading`, `"gouraud"` by default.
    pub shading: Option<&'a str>,
    /// `emissive`, black (none) by default.
    pub emissive: Option<Rgba>,
    /// `double_sided`.
    pub double_sided: bool,
    /// `wireframe`.
    pub wireframe: bool,
}

/// A `te.Material`. Clones are the same material.
#[derive(Clone)]
pub struct Material(Rc<RefCell<Look>>);

impl fmt::Debug for Material {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Material")
    }
}

const SHADINGS: [(&str, Shading); 4] = [
    ("unlit", Shading::Unlit),
    ("flat", Shading::Flat),
    ("gouraud", Shading::Gouraud),
    ("phong", Shading::Phong),
];

fn shading(name: &str) -> ApiResult<Shading> {
    SHADINGS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|&(_, shading)| shading)
        .ok_or_else(|| {
            ApiError::value(format!(
                "shading must be \"unlit\", \"flat\", \"gouraud\" or \"phong\", not {name:?}"
            ))
        })
}

impl Material {
    /// `te.Material(...)`.
    pub fn new(args: MaterialArgs<'_>) -> ApiResult<Material> {
        let shading = args.shading.map(shading).transpose()?;
        Ok(Material(Rc::new(RefCell::new(Look {
            color: args.color.unwrap_or(Rgba::WHITE),
            texture: args.texture,
            shading: shading.unwrap_or_default(),
            emissive: args.emissive.unwrap_or(Rgba::BLACK),
            double_sided: args.double_sided,
            wireframe: args.wireframe,
        }))))
    }

    /// Tells materials apart: clones are the same material.
    pub fn id(&self) -> u64 {
        Rc::as_ptr(&self.0) as u64
    }

    /// `.color`.
    pub fn color(&self) -> Rgba {
        self.0.borrow().color
    }

    /// `.color = ...`.
    pub fn set_color(&self, color: Rgba) {
        self.0.borrow_mut().color = color;
    }

    /// `.texture`.
    pub fn texture(&self) -> Option<Image> {
        self.0.borrow().texture.clone()
    }

    /// `.texture = ...`.
    pub fn set_texture(&self, texture: Option<Image>) {
        let old = std::mem::replace(&mut self.0.borrow_mut().texture, texture);
        drop(old);
    }

    /// `.shading`.
    pub fn shading(&self) -> &'static str {
        let now = self.0.borrow().shading;
        SHADINGS
            .iter()
            .find(|(_, s)| *s == now)
            .map_or("gouraud", |(name, _)| name)
    }

    /// `.shading = ...`.
    pub fn set_shading(&self, name: &str) -> ApiResult<()> {
        let shading = shading(name)?;
        self.0.borrow_mut().shading = shading;
        Ok(())
    }

    /// `.emissive`.
    pub fn emissive(&self) -> Rgba {
        self.0.borrow().emissive
    }

    /// `.emissive = ...`.
    pub fn set_emissive(&self, color: Rgba) {
        self.0.borrow_mut().emissive = color;
    }

    /// `.double_sided`.
    pub fn double_sided(&self) -> bool {
        self.0.borrow().double_sided
    }

    /// `.double_sided = ...`.
    pub fn set_double_sided(&self, on: bool) {
        self.0.borrow_mut().double_sided = on;
    }

    /// `.wireframe`.
    pub fn wireframe(&self) -> bool {
        self.0.borrow().wireframe
    }

    /// `.wireframe = ...`.
    pub fn set_wireframe(&self, on: bool) {
        self.0.borrow_mut().wireframe = on;
    }

    /// The material of the renderer, with the texture that `texture` makes of the image.
    pub(crate) fn render(
        &self,
        texture: impl FnOnce(&Image) -> Arc<te_3d::Texture>,
    ) -> te_3d::Material {
        let look = self.0.borrow();
        te_3d::Material {
            color: look.color,
            texture: look.texture.as_ref().map(texture),
            shading: look.shading,
            emissive: look.emissive,
            double_sided: look.double_sided,
            wireframe: look.wireframe,
        }
    }
}

/// What covers a wall, the floor or the ceiling of a `GridMap`.
#[derive(Debug, Clone)]
pub enum Surface {
    /// One color.
    Color(Rgba),
    /// A picture, once per cell.
    Image(Image),
}

/// The `cells` of a `GridMap`: rows along Z, the first at Z = 0.
#[derive(Debug, Clone, Copy)]
pub enum Cells<'a> {
    /// Strings: a space, `.` or `0` is empty, the digits 1 to 9 are walls.
    Text(&'a [String]),
    /// Lists of integers from 0 (empty) to 255.
    Numbers(&'a [Vec<i64>]),
}

/// The node of a `GridMap`.
#[derive(Debug)]
pub(crate) struct GridNode {
    pub map: GridMap,
    pub walls: Vec<Surface>,
    pub floor: Surface,
    pub ceiling: Option<Surface>,
}

impl NodeKind for GridNode {
    fn type_name(&self) -> &'static str {
        "GridMap"
    }
}

/// A wall number, 0 being empty.
fn wall(function: &str, value: i64) -> ApiResult<u8> {
    u8::try_from(value)
        .map_err(|_| ApiError::value(format!("{function}: a cell is from 0 to 255, not {value}")))
}

fn grid(cells: Cells<'_>) -> ApiResult<GridMap> {
    let function = "te.GridMap";
    let too_large = || {
        ApiError::value(format!(
            "{function}: a map has at most {MOST_CELLS} cells a side"
        ))
    };
    let rows: Vec<Vec<u8>> = match cells {
        Cells::Text(rows) => {
            if rows.len() > MOST_CELLS {
                return Err(too_large());
            }
            rows.iter()
                .map(|row| {
                    row.chars()
                        .take(MOST_CELLS + 1)
                        .map(|c| match c {
                            ' ' | '.' => Ok(0),
                            '0'..='9' => Ok(c as u8 - b'0'),
                            _ => Err(ApiError::value(format!(
                                "{function}: a cell is a space, '.' or a digit, not {c:?}"
                            ))),
                        })
                        .collect()
                })
                .collect::<ApiResult<_>>()?
        }
        Cells::Numbers(rows) => {
            if rows.len() > MOST_CELLS || rows.iter().any(|row| row.len() > MOST_CELLS) {
                return Err(too_large());
            }
            rows.iter()
                .map(|row| row.iter().map(|&v| wall(function, v)).collect())
                .collect::<ApiResult<_>>()?
        }
    };
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width > MOST_CELLS {
        return Err(too_large());
    }
    let mut map = GridMap::new(width as u32, rows.len() as u32);
    for (z, row) in (0..).zip(&rows) {
        for (x, &value) in (0..).zip(row) {
            map.set(x, z, value);
        }
    }
    Ok(map)
}

/// `te.GridMap(cells, walls=[...], floor=, ceiling=None)`: a node for the raycaster. Cell (`x`, `z`)
/// covers `x..x + 1` by `z..z + 1` of the world and walls are 1 high; wall number `n` is covered
/// with `walls[n - 1]`, starting over past the end. Outside the map everything is wall 1.
pub fn create_grid_map(
    shared: &Shared,
    class: &str,
    name: Option<&str>,
    cells: Cells<'_>,
    walls: &[Surface],
    floor: Option<Surface>,
    ceiling: Option<Surface>,
) -> ApiResult<Rc<NodeHandle>> {
    let map = grid(cells)?;
    let walls = if walls.is_empty() {
        vec![Surface::Color(Rgba::rgb(170, 170, 170))]
    } else {
        walls.to_vec()
    };
    let kind = GridNode {
        map,
        walls,
        floor: floor.unwrap_or(Surface::Color(Rgba::rgb(70, 66, 60))),
        ceiling,
    };
    Ok(node::create(shared, class, name, kind))
}

/// Stands for the cells of a grid map and for what covers them.
pub(crate) fn grid_key(grid: &GridNode) -> u64 {
    let mut hasher = DefaultHasher::new();
    let map = &grid.map;
    (map.width(), map.depth()).hash(&mut hasher);
    for z in 0..map.depth() as i32 {
        for x in 0..map.width() as i32 {
            map.get(x, z).hash(&mut hasher);
        }
    }
    let surfaces = grid.walls.iter().chain([&grid.floor]).chain(&grid.ceiling);
    grid.ceiling.is_some().hash(&mut hasher);
    for surface in surfaces {
        match surface {
            Surface::Color(color) => format!("{color:?}").hash(&mut hasher),
            Surface::Image(image) => {
                let pixels = image.pixels();
                (pixels.width(), pixels.height()).hash(&mut hasher);
                for y in 0..pixels.height() as i32 {
                    for x in 0..pixels.width() as i32 {
                        format!("{:?}", pixels.pget(x, y)).hash(&mut hasher);
                    }
                }
            }
        }
    }
    hasher.finish()
}

fn with_grid<R>(
    tree: &mut Tree,
    node: NodeId,
    function: &str,
    f: impl FnOnce(&mut GridMap) -> R,
) -> ApiResult<R> {
    let kind = tree.type_name(node);
    match tree.get_mut::<GridNode>(node) {
        Some(grid) => Ok(f(&mut grid.map)),
        None => Err(ApiError::type_error(format!("a {kind} has no {function}"))),
    }
}

/// A cell coordinate: far outside is as outside as just outside.
fn cell(v: i64) -> i32 {
    v.clamp(-1, MOST_CELLS as i64 + 1) as i32
}

/// The bytes of the cells of a `GridMap`.
pub fn grid_memory(shared: &Shared, node: NodeId) -> ApiResult<usize> {
    shared.with(|e| {
        with_grid(&mut e.node.tree, node, "cells", |map| {
            map.width() as usize * map.depth() as usize
        })
    })
}

/// `GridMap.get(x, z)`: the wall of a cell, 0 if it is empty and 1 outside the map.
pub fn grid_get(shared: &Shared, node: NodeId, x: i64, z: i64) -> ApiResult<i64> {
    shared.with(|e| {
        with_grid(&mut e.node.tree, node, "get", |map| {
            i64::from(map.get(cell(x), cell(z)))
        })
    })
}

/// `GridMap.set(x, z, wall)`: ignored outside the map.
pub fn grid_set(shared: &Shared, node: NodeId, x: i64, z: i64, value: i64) -> ApiResult<()> {
    let value = wall("GridMap.set", value)?;
    shared.with(|e| {
        with_grid(&mut e.node.tree, node, "set", |map| {
            map.set(cell(x), cell(z), value);
        })
    })
}

/// `GridMap.slide(from, move, radius)`: where something of half side `radius` (at most 0.49) ends up
/// when it moves from `from` by `movement`, with walls stopping it and sliding along them. The
/// height is not touched by walls.
pub fn grid_slide(
    shared: &Shared,
    node: NodeId,
    from: DVec3,
    movement: DVec3,
    radius: f64,
) -> ApiResult<DVec3> {
    let function = "GridMap.slide";
    let start = point(function, from)?;
    let step = point(function, movement)?;
    if !radius.is_finite() {
        return Err(ApiError::value(format!(
            "{function}: the radius is not a number"
        )));
    }
    let end = shared.with(|e| {
        with_grid(&mut e.node.tree, node, "slide", |map| {
            // A movement longer than the map would only skip over walls. The height plays no part,
            // so it must not shorten the rest.
            let longest = (map.width() + map.depth() + 2) as f32;
            let flat = Vec3::new(step.x, 0.0, step.z);
            map.slide(start, flat.clamp_length_max(longest), radius as f32)
        })
    })?;
    // The map works in single precision: an axis that no wall held back gets exactly what was asked,
    // and one that a wall did stop gets the place the map found, never a step into the wall. The
    // slack is only rounding: anything wider lets many small steps creep through a wall.
    let axis = |from: f64, asked: f64, start: f32, end: f32, step: f32| {
        let slack = 4.0 * f32::EPSILON * start.abs().max(1.0);
        if (end - start - step).abs() <= slack {
            from + asked
        } else {
            f64::from(end)
        }
    };
    Ok(DVec3::new(
        axis(from.x, movement.x, start.x, end.x, step.x),
        from.y + movement.y,
        axis(from.z, movement.z, start.z, end.z, step.z),
    ))
}
