//! The bridge between the tree and `te-physics`: bodies, areas and tile maps become colliders.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::{DVec2, DVec3};
use te_physics::{
    Collider, ColliderId, Filter, Hit, MoveResult, Shape, Tile, TileGrid, TileGridId, World,
    move_and_slide,
};

use crate::nodes_game::{Area, Body, BodyKind};
use crate::nodes2d::TileMap;
use crate::tree::{NodeId, Tree};

/// Where a ray met a node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeHit {
    /// The body, or the tile map.
    pub node: Option<NodeId>,
    /// Where (Z is 0 in 2D).
    pub point: DVec3,
    /// Outward normal of the surface.
    pub normal: DVec3,
    /// Distance from the start of the ray.
    pub distance: f64,
}

/// What a tile map looked like when its collision grid was made.
#[derive(Debug, Clone, PartialEq)]
struct MapState {
    grid: TileGridId,
    revision: u64,
    origin: DVec2,
    tile: DVec2,
    layer: u32,
    /// These two are public fields of the map, which change without a new revision.
    solid_ids: BTreeSet<u32>,
    slopes: BTreeMap<u32, Tile>,
}

/// The 2D and 3D collision worlds of a tree.
#[derive(Debug)]
pub struct Space {
    world2: World,
    world3: World,
    colliders: BTreeMap<NodeId, (bool, ColliderId)>,
    maps: HashMap<NodeId, MapState>,
    /// Bodies inside each area after the last step.
    areas: BTreeMap<NodeId, BTreeSet<NodeId>>,
    /// Acceleration of dynamic 2D bodies, in pixels per second squared.
    pub gravity_2d: DVec2,
    /// Acceleration of dynamic 3D bodies.
    pub gravity_3d: DVec3,
}

impl Default for Space {
    fn default() -> Self {
        Self {
            world2: World::new_2d(),
            world3: World::new_3d(),
            colliders: BTreeMap::new(),
            maps: HashMap::new(),
            areas: BTreeMap::new(),
            gravity_2d: DVec2::new(0.0, 900.0),
            gravity_3d: DVec3::new(0.0, -20.0, 0.0),
        }
    }
}

/// The collider a body or an area of the running tree should have.
fn collider_of(tree: &Tree, id: NodeId) -> Option<(bool, Collider)> {
    let (planar, shape, layer, mask, sensor) = if let Some(body) = tree.get::<Body>(id) {
        (body.is_2d(), body.shape, body.layer, body.mask, false)
    } else {
        let area = tree.get::<Area>(id)?;
        (area.is_2d(), area.shape, area.layer, area.mask, true)
    };
    // A shape of no size is nothing: it stops nothing and notices nothing.
    if shape.is_empty() {
        return None;
    }
    let position = if planar {
        tree.global_position2(id).extend(0.0)
    } else {
        tree.global_position3(id)
    };
    let collider = Collider {
        shape,
        position,
        layer,
        mask,
        sensor,
        user: id.to_bits(),
    };
    Some((planar, collider))
}

/// The collision grid of a tile map: the rectangle around its filled cells.
fn grid_of(map: &TileMap, origin: DVec2, tile: DVec2) -> TileGrid {
    let solid = || {
        map.filled()
            .map(|(cell, _)| cell)
            .filter(|&(x, y)| map.collision(x, y) != Tile::Empty)
    };
    let low = solid().fold((i32::MAX, i32::MAX), |a, c| (a.0.min(c.0), a.1.min(c.1)));
    let high = solid().fold((i32::MIN, i32::MIN), |a, c| (a.0.max(c.0), a.1.max(c.1)));
    let span =
        |low: i32, high: i32| (i64::from(high) - i64::from(low) + 1).clamp(0, 1 << 22) as u32;
    let (columns, rows) = (span(low.0, high.0), span(low.1, high.1));
    let mut grid = TileGrid::new(columns, rows, tile);
    grid.layer = map.layer;
    if low.0 <= high.0 && (grid.columns() < columns || grid.rows() < rows) {
        tracing::warn!(
            "tile map too spread out: collisions only in {} x {} of its {columns} x {rows} cells",
            grid.columns(),
            grid.rows()
        );
    }
    if low.0 <= high.0 {
        grid.origin = origin + DVec2::new(f64::from(low.0), f64::from(low.1)) * tile;
        for (x, y) in solid() {
            grid.set(
                x.saturating_sub(low.0),
                y.saturating_sub(low.1),
                map.collision(x, y),
            );
        }
    }
    grid
}

impl Space {
    /// Brings the worlds up to date with the running tree. Every query does this by itself.
    ///
    /// A tree is followed by one `Space`: it takes note of what changed since it last looked.
    pub fn sync(&mut self, tree: &Tree) {
        let changes = tree.take_changes();
        if changes.all {
            let mut seen = BTreeSet::new();
            for id in tree.subtree(tree.root()) {
                if self.place(tree, id) {
                    seen.insert(id);
                }
            }
            let (world2, world3) = (&mut self.world2, &mut self.world3);
            self.colliders.retain(|id, &mut (planar, collider)| {
                let keep = seen.contains(id);
                if !keep {
                    let world = if planar { &mut *world2 } else { &mut *world3 };
                    world.remove(collider);
                }
                keep
            });
            self.maps.retain(|id, state| {
                let keep = seen.contains(id);
                if !keep {
                    world2.remove_tiles(state.grid);
                }
                keep
            });
            return;
        }
        for changed in changes.nodes {
            // Loose nodes are not in the worlds, and entering or leaving redoes everything.
            if tree.is_inside_tree(changed) {
                for id in tree.subtree(changed) {
                    if !self.place(tree, id)
                        && let Some((planar, collider)) = self.colliders.remove(&id)
                    {
                        let world = if planar {
                            &mut self.world2
                        } else {
                            &mut self.world3
                        };
                        world.remove(collider);
                    }
                }
            }
        }
    }

    /// Puts the collider or the tile map of one running node where it belongs. False if the node
    /// has neither.
    fn place(&mut self, tree: &Tree, id: NodeId) -> bool {
        if let Some((planar, collider)) = collider_of(tree, id) {
            let world = if planar {
                &mut self.world2
            } else {
                &mut self.world3
            };
            match self.colliders.get(&id) {
                Some(&(_, old)) if world.get(old) == Some(&collider) => {}
                Some(&(_, old)) => {
                    world.update(old, collider);
                }
                None => {
                    let new = world.insert(collider);
                    self.colliders.insert(id, (planar, new));
                }
            }
            return true;
        }
        let Some(map) = tree.get::<TileMap>(id) else {
            return false;
        };
        if map.tileset.is_none() {
            // No tiles yet: an old grid of this map goes.
            if let Some(old) = self.maps.remove(&id) {
                self.world2.remove_tiles(old.grid);
            }
            return false;
        }
        let global = tree.global2(id);
        let scale = DVec2::new(
            global.matrix2.x_axis.length(),
            global.matrix2.y_axis.length(),
        );
        let mut state = MapState {
            grid: TileGridId::default(),
            revision: map.revision(),
            origin: global.translation,
            tile: map.tile_size() * scale,
            layer: map.layer,
            solid_ids: map.solid_ids.clone(),
            slopes: map.slopes.clone(),
        };
        if let Some(old) = self.maps.get(&id) {
            state.grid = old.grid;
            if *old == state {
                return true;
            }
            self.world2.remove_tiles(old.grid);
        }
        state.grid = self
            .world2
            .add_tiles(grid_of(map, state.origin, state.tile));
        self.maps.insert(id, state);
        true
    }

    fn filter(&self, mask: u32, exclude: Option<NodeId>) -> Filter {
        Filter {
            mask,
            exclude: exclude.and_then(|id| self.colliders.get(&id)).map(|c| c.1),
            sensors: false,
        }
    }

    /// Moves a body with its velocity during `dt` seconds, sliding on what it meets, and records
    /// `on_floor`, `on_wall` and `on_ceiling`. `None` if the node is not a body.
    pub fn move_and_slide(&mut self, tree: &mut Tree, node: NodeId, dt: f64) -> Option<MoveResult> {
        self.sync(tree);
        let body = tree.get::<Body>(node)?;
        let planar = body.is_2d();
        let world = if planar { &self.world2 } else { &self.world3 };
        let position = if planar {
            tree.global_position2(node).extend(0.0)
        } else {
            tree.global_position3(node)
        };
        let result = if body.shape.is_empty() {
            // With no shape there is nothing to meet.
            let moved = position + body.velocity * dt.max(0.0);
            MoveResult {
                position: if moved.is_finite() { moved } else { position },
                velocity: body.velocity,
                ..MoveResult::default()
            }
        } else {
            move_and_slide(
                world,
                &body.shape,
                position,
                body.velocity,
                dt,
                body.on_floor,
                &body.config,
                &self.filter(body.mask, Some(node)),
            )
        };
        if planar {
            tree.set_global_position2(node, result.position.truncate());
        } else {
            tree.set_global_position3(node, result.position);
        }
        if let Some(body) = tree.get_mut::<Body>(node) {
            body.velocity = result.velocity;
            body.on_floor = result.on_floor;
            body.on_wall = result.on_wall;
            body.on_ceiling = result.on_ceiling;
        }
        Some(result)
    }

    /// The node of a hit.
    fn node_hit(&self, world: &World, hit: Hit) -> NodeHit {
        let body = hit
            .collider
            .and_then(|id| world.get(id))
            .map(|c| NodeId::from_bits(c.user));
        let map = hit.tile.and_then(|(grid, ..)| self.map_node(grid));
        NodeHit {
            node: body.or(map),
            point: hit.point,
            normal: hit.normal,
            distance: hit.distance,
        }
    }

    /// The first body or tile on a ray of the 2D world.
    pub fn raycast_2d(
        &mut self,
        tree: &Tree,
        origin: DVec2,
        direction: DVec2,
        max_distance: f64,
        mask: u32,
        exclude: Option<NodeId>,
    ) -> Option<NodeHit> {
        self.sync(tree);
        let filter = self.filter(mask, exclude);
        let (origin, direction) = (origin.extend(0.0), direction.extend(0.0));
        let hit = self
            .world2
            .raycast(origin, direction, max_distance, &filter)?;
        Some(self.node_hit(&self.world2, hit))
    }

    /// The first body on a ray of the 3D world.
    pub fn raycast_3d(
        &mut self,
        tree: &Tree,
        origin: DVec3,
        direction: DVec3,
        max_distance: f64,
        mask: u32,
        exclude: Option<NodeId>,
    ) -> Option<NodeHit> {
        self.sync(tree);
        let filter = self.filter(mask, exclude);
        let hit = self
            .world3
            .raycast(origin, direction, max_distance, &filter)?;
        Some(self.node_hit(&self.world3, hit))
    }

    /// The tile map node of a collision grid.
    fn map_node(&self, grid: TileGridId) -> Option<NodeId> {
        let found = self.maps.iter().find(|(_, state)| state.grid == grid);
        found.map(|(&node, _)| node)
    }

    /// The bodies that a shape of the 2D world at `at` overlaps, and the tile maps with a solid
    /// tile under it.
    pub fn overlap_2d(&mut self, tree: &Tree, shape: &Shape, at: DVec2, mask: u32) -> Vec<NodeId> {
        self.sync(tree);
        let filter = Filter::mask(mask);
        let found = self.world2.overlap(shape, at.extend(0.0), &filter);
        let maps = self.world2.overlap_tiles(shape, at.extend(0.0), &filter);
        found
            .into_iter()
            .filter_map(|id| Some(NodeId::from_bits(self.world2.get(id)?.user)))
            .chain(maps.into_iter().filter_map(|grid| self.map_node(grid)))
            .collect()
    }

    /// The bodies that a shape of the 3D world at `at` overlaps.
    pub fn overlap_3d(&mut self, tree: &Tree, shape: &Shape, at: DVec3, mask: u32) -> Vec<NodeId> {
        self.sync(tree);
        let found = self.world3.overlap(shape, at, &Filter::mask(mask));
        found
            .into_iter()
            .filter_map(|id| Some(NodeId::from_bits(self.world3.get(id)?.user)))
            .collect()
    }

    /// One logic step: dynamic bodies fall and move, and areas notice who came and went.
    pub fn step(&mut self, tree: &mut Tree, dt: f64) {
        let active = tree.active();
        for &id in &active {
            let Some(body) = tree.get::<Body>(id) else {
                continue;
            };
            if body.kind != BodyKind::Dynamic {
                continue;
            }
            let gravity = if body.is_2d() {
                self.gravity_2d.extend(0.0)
            } else {
                self.gravity_3d
            };
            if let Some(body) = tree.get_mut::<Body>(id) {
                body.velocity += gravity * dt;
            }
            self.move_and_slide(tree, id, dt);
        }
        self.sync(tree);
        // An area that left the tree or has no shape any more sees nothing: what was in it has
        // left, and whoever kept it for the signal can let go.
        let colliders = &self.colliders;
        self.areas.retain(|&id, inside| {
            let watches = tree.is_inside_tree(id) && colliders.contains_key(&id);
            if !watches {
                for &gone in inside.iter() {
                    tree.emit(id, "body_exited", Some(gone));
                }
            }
            watches
        });
        for &id in &active {
            let Some(area) = tree.get::<Area>(id) else {
                continue;
            };
            let world = if area.is_2d() {
                &self.world2
            } else {
                &self.world3
            };
            let Some(own) = self.colliders.get(&id).and_then(|c| world.get(c.1)) else {
                continue;
            };
            let filter = self.filter(area.mask, Some(id));
            let now: BTreeSet<NodeId> = world
                .overlap(&area.shape, own.position, &filter)
                .into_iter()
                .filter_map(|c| Some(NodeId::from_bits(world.get(c)?.user)))
                .collect();
            let before = self.areas.entry(id).or_default();
            for &gone in before.difference(&now) {
                tree.emit(id, "body_exited", Some(gone));
            }
            for &new in now.difference(before) {
                tree.emit(id, "body_entered", Some(new));
            }
            *before = now;
        }
    }
}
