//! Collision with tilemaps: a grid of squares in a 2D world.

use std::collections::BTreeMap;

use glam::{DVec2, DVec3};

use crate::shape::Shape;

/// What a tile is to collisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tile {
    /// Nothing there.
    #[default]
    Empty,
    /// A full square.
    Solid,
    /// A 2D slope that goes up to the right (Y grows downward).
    RampRight,
    /// A 2D slope that goes up to the left.
    RampLeft,
}

/// Cells on each side of a chunk of a map without bounds.
const CHUNK: i32 = 8;

/// A square of cells of a map without bounds, by row.
type Chunk = [Tile; (CHUNK * CHUNK) as usize];

/// Where the tiles of a map are kept.
#[derive(Debug, Clone, PartialEq)]
enum Store {
    /// Every cell of `columns` x `rows`, row by row.
    Dense(Vec<Tile>),
    /// Only the chunks that have had a tile, by their row and column, so that the tiles may be
    /// as far apart as cell numbers go.
    Sparse {
        chunks: BTreeMap<(i32, i32), Chunk>,
        /// The first and the last cell that have had a tile, per axis.
        low: (i32, i32),
        high: (i32, i32),
    },
}

/// The chunk of a cell and its place in it.
fn chunk_of(cx: i32, cy: i32) -> ((i32, i32), usize) {
    let key = (cy.div_euclid(CHUNK), cx.div_euclid(CHUNK));
    let at = cy.rem_euclid(CHUNK) * CHUNK + cx.rem_euclid(CHUNK);
    (key, at as usize)
}

/// A grid of tiles: a rectangle, or without bounds ([`TileGrid::sparse`]). Cell (0, 0) has its
/// top left corner at `origin`.
#[derive(Debug, Clone, PartialEq)]
pub struct TileGrid {
    /// Position of the top left corner of cell (0, 0).
    pub origin: DVec2,
    /// Width and height of one tile.
    pub tile: DVec2,
    /// Collision layer of the whole map.
    pub layer: u32,
    columns: u32,
    rows: u32,
    store: Store,
}

/// Largest number of tiles of a rectangular map.
const MOST_TILES: u64 = 1 << 22;

impl TileGrid {
    /// Largest number of cells of a rectangular map: a larger or emptier one is better made with
    /// [`TileGrid::sparse`].
    pub const MOST_CELLS: u64 = MOST_TILES;

    fn with(tile: DVec2, columns: u32, rows: u32, store: Store) -> Self {
        let side = |v: f64| if v.is_finite() && v > 0.0 { v } else { 1.0 };
        Self {
            origin: DVec2::ZERO,
            tile: DVec2::new(side(tile.x), side(tile.y)),
            layer: 1,
            columns,
            rows,
            store,
        }
    }

    /// An empty map of `columns` x `rows` tiles of `tile` size. Sizes that would need more than
    /// four million tiles are cut down.
    pub fn new(columns: u32, rows: u32, tile: DVec2) -> Self {
        let columns = u64::from(columns).min(MOST_TILES);
        let rows = u64::from(rows).min(MOST_TILES / columns.max(1));
        let tiles = vec![Tile::Empty; (columns * rows) as usize];
        Self::with(tile, columns as u32, rows as u32, Store::Dense(tiles))
    }

    /// An empty map without bounds: any cell may be set, also with negative numbers. It takes
    /// room for the places that have tiles, not for what lies between them.
    pub fn sparse(tile: DVec2) -> Self {
        let store = Store::Sparse {
            chunks: BTreeMap::new(),
            low: (i32::MAX, i32::MAX),
            high: (i32::MIN, i32::MIN),
        };
        Self::with(tile, 0, 0, store)
    }

    /// Number of columns; 0 in a map without bounds.
    pub fn columns(&self) -> u32 {
        self.columns
    }

    /// Number of rows; 0 in a map without bounds.
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// The first and last cell that can have a tile; `None` if there is none.
    fn limits(&self) -> Option<((i32, i32), (i32, i32))> {
        match &self.store {
            Store::Dense(tiles) => (!tiles.is_empty())
                .then(|| ((0, 0), (self.columns as i32 - 1, self.rows as i32 - 1))),
            Store::Sparse { low, high, .. } => (low.0 <= high.0).then_some((*low, *high)),
        }
    }

    /// The corners of the box around the cells that can have a tile.
    pub(crate) fn bounds(&self) -> Option<(DVec2, DVec2)> {
        let (low, high) = self.limits()?;
        let low = DVec2::new(f64::from(low.0), f64::from(low.1));
        let high = DVec2::new(f64::from(high.0), f64::from(high.1)) + 1.0;
        Some((
            self.origin + low * self.tile,
            self.origin + high * self.tile,
        ))
    }

    fn index(&self, cx: i32, cy: i32) -> Option<usize> {
        let (x, y) = (u32::try_from(cx).ok()?, u32::try_from(cy).ok()?);
        (x < self.columns && y < self.rows).then(|| y as usize * self.columns as usize + x as usize)
    }

    /// The tile of a cell; `Empty` outside the map.
    pub fn get(&self, cx: i32, cy: i32) -> Tile {
        match &self.store {
            Store::Dense(tiles) => self.index(cx, cy).map_or(Tile::Empty, |i| tiles[i]),
            Store::Sparse { chunks, .. } => {
                let (key, at) = chunk_of(cx, cy);
                chunks.get(&key).map_or(Tile::Empty, |chunk| chunk[at])
            }
        }
    }

    /// Changes a cell; outside a rectangular map nothing happens.
    pub fn set(&mut self, cx: i32, cy: i32, tile: Tile) {
        let index = self.index(cx, cy);
        match &mut self.store {
            Store::Dense(tiles) => {
                if let Some(i) = index {
                    tiles[i] = tile;
                }
            }
            Store::Sparse { chunks, low, high } => {
                let (key, at) = chunk_of(cx, cy);
                if tile == Tile::Empty {
                    if let Some(chunk) = chunks.get_mut(&key) {
                        chunk[at] = tile;
                    }
                    return;
                }
                chunks
                    .entry(key)
                    .or_insert([Tile::Empty; (CHUNK * CHUNK) as usize])[at] = tile;
                *low = (low.0.min(cx), low.1.min(cy));
                *high = (high.0.max(cx), high.1.max(cy));
            }
        }
    }

    /// The cell that contains a point (it may be outside the map).
    pub fn cell_at(&self, point: DVec2) -> (i32, i32) {
        let cell = (point - self.origin) / self.tile;
        (cell.x.floor() as i32, cell.y.floor() as i32)
    }

    /// The solid of a cell: its center and shape.
    pub(crate) fn solid(&self, cx: i32, cy: i32) -> Option<(DVec3, Shape)> {
        let extent = DVec3::new(self.tile.x, self.tile.y, 0.0);
        let shape = match self.get(cx, cy) {
            Tile::Empty => return None,
            Tile::Solid => Shape::rect(self.tile.x, self.tile.y),
            Tile::RampRight => Shape::ramp(extent, DVec3::NEG_Y, DVec3::X),
            Tile::RampLeft => Shape::ramp(extent, DVec3::NEG_Y, DVec3::NEG_X),
        };
        let center = self.origin + (DVec2::new(f64::from(cx), f64::from(cy)) + 0.5) * self.tile;
        Some((center.extend(0.0), shape))
    }

    /// The cells that the box from `low` to `high` may touch and that can have a tile.
    pub(crate) fn cells(&self, low: DVec3, high: DVec3) -> impl Iterator<Item = (i32, i32)> {
        // A hair more on each side: a ray along the line between two rows needs both.
        let hair = self.tile * 1.0e-6;
        let (x0, y0) = self.cell_at(low.truncate() - hair);
        let (x1, y1) = self.cell_at(high.truncate() + hair);
        // What of the box lies where there can be tiles; empty ranges if nothing does.
        let (xs, xe, ys, ye) = match self.limits() {
            Some((low, high)) => (x0.max(low.0), x1.min(high.0), y0.max(low.1), y1.min(high.1)),
            None => (0, -1, 0, -1),
        };
        let area = if xs <= xe && ys <= ye {
            let span = |a: i32, b: i32| (i64::from(b) - i64::from(a)) as u64 + 1;
            span(xs, xe).saturating_mul(span(ys, ye))
        } else {
            0
        };
        // A box with more cells than a map without bounds has in its chunks goes chunk by chunk:
        // a long ray over a spread out map would otherwise look at all the nothing in between.
        let chunks = match &self.store {
            Store::Sparse { chunks, .. } if area > chunks.len() as u64 * (CHUNK * CHUNK) as u64 => {
                Some(chunks)
            }
            _ => None,
        };
        let by_cell = (area > 0 && chunks.is_none())
            .then(|| (ys..=ye).flat_map(move |y| (xs..=xe).map(move |x| (x, y))));
        let by_chunk = chunks.map(move |chunks| {
            let rows = (ys.div_euclid(CHUNK), i32::MIN)..=(ye.div_euclid(CHUNK), i32::MAX);
            let columns = xs.div_euclid(CHUNK)..=xe.div_euclid(CHUNK);
            chunks
                .range(rows)
                .filter(move |((_, kx), _)| columns.contains(kx))
                .flat_map(move |(&(ky, kx), _)| {
                    let (left, top) = (kx * CHUNK, ky * CHUNK);
                    (ys.max(top)..=ye.min(top + (CHUNK - 1))).flat_map(move |y| {
                        (xs.max(left)..=xe.min(left + (CHUNK - 1))).map(move |x| (x, y))
                    })
                })
        });
        by_cell
            .into_iter()
            .flatten()
            .chain(by_chunk.into_iter().flatten())
    }
}
