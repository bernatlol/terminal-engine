//! What can be collided with, and the queries over it: rays, sweeps and overlaps.

use glam::{DVec2, DVec3};

use crate::cast;
use crate::grid::{Cells, Grid};
use crate::shape::Shape;
use crate::tiles::TileGrid;

/// Identifies a collider. It stops being valid when the collider is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ColliderId {
    index: u32,
    generation: u32,
}

/// Identifies a tile map of a world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TileGridId(usize);

/// A shape placed in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Collider {
    /// Its form.
    pub shape: Shape,
    /// Its center.
    pub position: DVec3,
    /// The layers it is in, one bit each.
    pub layer: u32,
    /// The layers it looks at.
    pub mask: u32,
    /// A sensor is found by overlaps but stops nothing.
    pub sensor: bool,
    /// Whatever the owner wants to remember about it.
    pub user: u64,
}

impl Collider {
    /// A solid collider in layer 1 that looks at layer 1.
    pub fn new(shape: Shape, position: DVec3) -> Self {
        Self {
            shape,
            position,
            layer: 1,
            mask: 1,
            sensor: false,
            user: 0,
        }
    }
}

/// Which colliders a query sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filter {
    /// Only what is in one of these layers.
    pub mask: u32,
    /// Not this one (usually the one that moves).
    pub exclude: Option<ColliderId>,
    /// Sensors too.
    pub sensors: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            mask: u32::MAX,
            exclude: None,
            sensors: false,
        }
    }
}

impl Filter {
    /// Sees the solid colliders of the layers of `mask`.
    pub fn mask(mask: u32) -> Self {
        Self {
            mask,
            ..Self::default()
        }
    }
}

/// Where a ray or a moving shape met something.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// The collider, unless it was a tile.
    pub collider: Option<ColliderId>,
    /// The map and cell, if it was a tile.
    pub tile: Option<(TileGridId, i32, i32)>,
    /// Where the ray met the surface; for a shape, the position of its center at that moment.
    pub point: DVec3,
    /// Outward normal of the surface.
    pub normal: DVec3,
    /// How far it went before meeting it.
    pub distance: f64,
    /// The same as a part of the whole movement, from 0 to 1.
    pub fraction: f64,
}

#[derive(Debug, Clone)]
struct Slot {
    generation: u32,
    item: Option<(Collider, Cells)>,
}

/// A set of colliders and tile maps.
#[derive(Debug, Clone)]
pub struct World {
    planar: bool,
    slots: Vec<Slot>,
    free: Vec<u32>,
    grid: Grid,
    maps: Vec<Option<TileGrid>>,
}

impl World {
    /// An empty world with a broad-phase grid of cells of `cell` units.
    pub fn with_cell_size(cell: f64, planar: bool) -> Self {
        Self {
            planar,
            slots: Vec::new(),
            free: Vec::new(),
            grid: Grid::new(cell, planar),
            maps: Vec::new(),
        }
    }

    /// A 2D world, measured in pixels.
    pub fn new_2d() -> Self {
        Self::with_cell_size(64.0, true)
    }

    /// A 3D world, measured in meters or so.
    pub fn new_3d() -> Self {
        Self::with_cell_size(4.0, false)
    }

    /// Whether this is a 2D world.
    pub fn is_2d(&self) -> bool {
        self.planar
    }

    /// Number of colliders.
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// Whether there is no collider.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn cells_of(&self, collider: &Collider) -> Cells {
        let extent = collider.shape.extent();
        self.grid
            .range(collider.position - extent, collider.position + extent)
    }

    /// Adds a collider.
    pub fn insert(&mut self, collider: Collider) -> ColliderId {
        let cells = self.cells_of(&collider);
        let index = self.free.pop().unwrap_or_else(|| {
            self.slots.push(Slot {
                generation: 0,
                item: None,
            });
            (self.slots.len() - 1) as u32
        });
        self.grid.add(index, cells);
        let slot = &mut self.slots[index as usize];
        slot.item = Some((collider, cells));
        ColliderId {
            index,
            generation: slot.generation,
        }
    }

    /// The collider of `id`, if it is still there.
    pub fn get(&self, id: ColliderId) -> Option<&Collider> {
        let slot = self.slots.get(id.index as usize)?;
        (slot.generation == id.generation)
            .then_some(slot.item.as_ref())
            .flatten()
            .map(|(collider, _)| collider)
    }

    /// Replaces a collider; false if `id` is no longer there.
    pub fn update(&mut self, id: ColliderId, collider: Collider) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        let cells = self.cells_of(&collider);
        let slot = &mut self.slots[id.index as usize];
        if let Some((old, old_cells)) = &mut slot.item {
            if *old_cells != cells {
                self.grid.remove(id.index, *old_cells);
                self.grid.add(id.index, cells);
                *old_cells = cells;
            }
            *old = collider;
        }
        true
    }

    /// Moves a collider.
    pub fn set_position(&mut self, id: ColliderId, position: DVec3) {
        if let Some(&collider) = self.get(id) {
            self.update(
                id,
                Collider {
                    position,
                    ..collider
                },
            );
        }
    }

    /// Takes a collider away.
    pub fn remove(&mut self, id: ColliderId) -> Option<Collider> {
        self.get(id)?;
        let slot = &mut self.slots[id.index as usize];
        slot.generation = slot.generation.wrapping_add(1);
        let (collider, cells) = slot.item.take()?;
        self.grid.remove(id.index, cells);
        self.free.push(id.index);
        Some(collider)
    }

    /// Adds a tile map (2D worlds). The identifier of a map that was removed may be given again.
    pub fn add_tiles(&mut self, map: TileGrid) -> TileGridId {
        match self.maps.iter().position(Option::is_none) {
            Some(free) => {
                self.maps[free] = Some(map);
                TileGridId(free)
            }
            None => {
                self.maps.push(Some(map));
                TileGridId(self.maps.len() - 1)
            }
        }
    }

    /// A tile map of the world.
    pub fn tiles(&self, id: TileGridId) -> Option<&TileGrid> {
        self.maps.get(id.0)?.as_ref()
    }

    /// A tile map of the world, to change it.
    pub fn tiles_mut(&mut self, id: TileGridId) -> Option<&mut TileGrid> {
        self.maps.get_mut(id.0)?.as_mut()
    }

    /// Takes a tile map away.
    pub fn remove_tiles(&mut self, id: TileGridId) {
        if let Some(map) = self.maps.get_mut(id.0) {
            *map = None;
        }
    }

    /// Calls `visit` for every solid thing whose box may touch the box from `low` to `high`.
    fn each_near(
        &self,
        low: DVec3,
        high: DVec3,
        filter: &Filter,
        mut visit: impl FnMut(Option<ColliderId>, Option<(TileGridId, i32, i32)>, DVec3, &Shape),
    ) {
        let mut look = |index: u32| {
            let slot = &self.slots[index as usize];
            let Some((collider, _)) = &slot.item else {
                return;
            };
            let id = ColliderId {
                index,
                generation: slot.generation,
            };
            if collider.layer & filter.mask == 0
                || filter.exclude == Some(id)
                || (collider.sensor && !filter.sensors)
            {
                return;
            }
            visit(Some(id), None, collider.position, &collider.shape);
        };
        match self.grid.near(self.grid.range(low, high)) {
            Some(items) => items.into_iter().for_each(&mut look),
            None => (0..self.slots.len() as u32).for_each(&mut look),
        }
        for (n, map) in self.maps.iter().enumerate() {
            let Some(map) = map else { continue };
            if map.layer & filter.mask == 0 {
                continue;
            }
            for (cx, cy) in map.cells(low, high) {
                if let Some((center, shape)) = map.solid(cx, cy) {
                    visit(None, Some((TileGridId(n), cx, cy)), center, &shape);
                }
            }
        }
    }

    /// The part of `motion` after which a shape of half size `extent` has gone past everything
    /// in the world, at most 1; `None` if it moves away from all of it.
    fn leaves(&self, position: DVec3, motion: DVec3, extent: DVec3) -> Option<f64> {
        let none = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        // What is nowhere cannot be met, and `min` with a NaN would forget what came before it.
        let around = |(low, high): (DVec3, DVec3), a: DVec3, b: DVec3| {
            if a.is_finite() && b.is_finite() {
                (low.min(a), high.max(b))
            } else {
                (low, high)
            }
        };
        let colliders = self.slots.iter().filter_map(|slot| slot.item.as_ref());
        let bounds = colliders.fold(none, |bounds, (c, _)| {
            let half = c.shape.extent();
            around(bounds, c.position - half, c.position + half)
        });
        let (low, high) = self.maps.iter().flatten().fold(bounds, |bounds, map| {
            let size = DVec2::new(f64::from(map.columns()), f64::from(map.rows())) * map.tile;
            around(
                bounds,
                map.origin.extend(0.0),
                (map.origin + size).extend(0.0),
            )
        });
        let mut end: f64 = 1.0;
        for axis in 0..3 {
            if motion[axis] != 0.0 {
                let side = if motion[axis] > 0.0 {
                    high[axis] + extent[axis]
                } else {
                    low[axis] - extent[axis]
                };
                end = end.min((side - position[axis]) / motion[axis]);
            }
        }
        (end >= 0.0).then_some(end)
    }

    /// The first thing met by `shape` going from `position` along `motion`.
    pub fn sweep(
        &self,
        shape: &Shape,
        position: DVec3,
        motion: DVec3,
        filter: &Filter,
    ) -> Option<Hit> {
        if !position.is_finite() || !motion.is_finite() || motion == DVec3::ZERO {
            return None;
        }
        let extent = shape.extent();
        // A long movement is looked up piece by piece, so that a ray over a large level does not
        // look at everything in the rectangle around it, and stops at the first piece with a hit.
        // With few colliders and no tiles, looking at everything once is cheaper.
        let (mut end, mut pieces) = (1.0, 1.0);
        let long = motion.abs().max_element() / (self.grid.size() * 4.0);
        if long > 1.0 && !(self.maps.is_empty() && self.len() <= 64) {
            // Past the last thing of the world there is nothing to look for.
            end = self.leaves(position, motion, extent)?;
            pieces = (long * end).ceil().clamp(1.0, 4096.0);
            // Pieces too large for the grid would look at everything each: once is enough.
            let step = motion * (end / pieces);
            let (low, high) = (position.min(position + step), position.max(position + step));
            if !self.grid.fits(self.grid.range(low - extent, high + extent)) && self.maps.is_empty()
            {
                pieces = 1.0;
            }
        }
        let mut best: Option<Hit> = None;
        for piece in 0..pieces as u32 {
            let done = end * f64::from(piece + 1) / pieces;
            let from = position + motion * (end * f64::from(piece) / pieces);
            let to = position + motion * done;
            self.each_near(
                from.min(to) - extent,
                from.max(to) + extent,
                filter,
                |collider, tile, center, still| {
                    // Always the whole movement: the pieces only say where to look.
                    if let Some(entry) =
                        cast::sweep(shape, position - center, motion, still, self.planar)
                        && best.is_none_or(|b| entry.t < b.fraction)
                    {
                        best = Some(Hit {
                            collider,
                            tile,
                            point: position + motion * entry.t,
                            normal: entry.normal,
                            distance: motion.length() * entry.t,
                            fraction: entry.t,
                        });
                    }
                },
            );
            // Nothing farther on can be met earlier than this.
            if best.is_some_and(|b| b.fraction < done) {
                break;
            }
        }
        best
    }

    /// The first thing on the ray from `origin` towards `direction`, up to `max_distance`.
    pub fn raycast(
        &self,
        origin: DVec3,
        direction: DVec3,
        max_distance: f64,
        filter: &Filter,
    ) -> Option<Hit> {
        let direction = direction.try_normalize()?;
        if max_distance.is_nan() || max_distance <= 0.0 {
            return None;
        }
        // An endless ray is one long enough to leave any level.
        let length = max_distance.min(1.0e7);
        self.sweep(&Shape::point(), origin, direction * length, filter)
    }

    /// Every collider that `shape` at `position` overlaps, in order of creation slot.
    pub fn overlap(&self, shape: &Shape, position: DVec3, filter: &Filter) -> Vec<ColliderId> {
        let extent = shape.extent();
        let mut found = Vec::new();
        self.each_near(
            position - extent,
            position + extent,
            filter,
            |collider, _, center, still| {
                if let Some(id) = collider
                    && cast::penetration(shape, position - center, still).is_some()
                {
                    found.push(id);
                }
            },
        );
        found.sort_unstable();
        found
    }

    /// The tile maps with a solid tile that `shape` at `position` overlaps.
    pub fn overlap_tiles(
        &self,
        shape: &Shape,
        position: DVec3,
        filter: &Filter,
    ) -> Vec<TileGridId> {
        let extent = shape.extent();
        let mut found = Vec::new();
        self.each_near(
            position - extent,
            position + extent,
            filter,
            |_, tile, center, still| {
                if let Some((map, ..)) = tile
                    && !found.contains(&map)
                    && cast::penetration(shape, position - center, still).is_some()
                {
                    found.push(map);
                }
            },
        );
        found
    }

    /// The deepest overlap of `shape` at `position` with anything solid: depth and way out.
    pub fn deepest(&self, shape: &Shape, position: DVec3, filter: &Filter) -> Option<(f64, DVec3)> {
        let extent = shape.extent();
        let mut best: Option<(f64, DVec3)> = None;
        self.each_near(
            position - extent,
            position + extent,
            filter,
            |_, _, center, still| {
                if let Some(found) = cast::penetration(shape, position - center, still)
                    && best.is_none_or(|b| found.0 > b.0)
                {
                    best = Some(found);
                }
            },
        );
        best
    }
}
