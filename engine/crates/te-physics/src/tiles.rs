//! Collision with tilemaps: a grid of squares in a 2D world.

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

/// A rectangle of tiles. Cell (0, 0) has its top left corner at `origin`.
#[derive(Debug, Clone, PartialEq)]
pub struct TileGrid {
    /// Position of the top left corner of the map.
    pub origin: DVec2,
    /// Width and height of one tile.
    pub tile: DVec2,
    /// Collision layer of the whole map.
    pub layer: u32,
    columns: u32,
    rows: u32,
    tiles: Vec<Tile>,
}

/// Largest number of tiles of a map.
const MOST_TILES: u64 = 1 << 22;

impl TileGrid {
    /// An empty map of `columns` × `rows` tiles of `tile` size. Sizes that would need more than
    /// four million tiles are cut down.
    pub fn new(columns: u32, rows: u32, tile: DVec2) -> Self {
        let columns = u64::from(columns).min(MOST_TILES);
        let rows = u64::from(rows).min(MOST_TILES / columns.max(1));
        let side = |v: f64| if v.is_finite() && v > 0.0 { v } else { 1.0 };
        Self {
            origin: DVec2::ZERO,
            tile: DVec2::new(side(tile.x), side(tile.y)),
            layer: 1,
            columns: columns as u32,
            rows: rows as u32,
            tiles: vec![Tile::Empty; (columns * rows) as usize],
        }
    }

    /// Number of columns.
    pub fn columns(&self) -> u32 {
        self.columns
    }

    /// Number of rows.
    pub fn rows(&self) -> u32 {
        self.rows
    }

    fn index(&self, cx: i32, cy: i32) -> Option<usize> {
        let (x, y) = (u32::try_from(cx).ok()?, u32::try_from(cy).ok()?);
        (x < self.columns && y < self.rows).then(|| y as usize * self.columns as usize + x as usize)
    }

    /// The tile of a cell; `Empty` outside the map.
    pub fn get(&self, cx: i32, cy: i32) -> Tile {
        self.index(cx, cy).map_or(Tile::Empty, |i| self.tiles[i])
    }

    /// Changes a cell; outside the map nothing happens.
    pub fn set(&mut self, cx: i32, cy: i32, tile: Tile) {
        if let Some(i) = self.index(cx, cy) {
            self.tiles[i] = tile;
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

    /// The cells that the box from `low` to `high` may touch, cut to the map.
    pub(crate) fn cells(&self, low: DVec3, high: DVec3) -> impl Iterator<Item = (i32, i32)> {
        // A hair more on each side: a ray along the line between two rows needs both.
        let hair = self.tile * 1.0e-6;
        let (x0, y0) = self.cell_at(low.truncate() - hair);
        let (x1, y1) = self.cell_at(high.truncate() + hair);
        let clamp = |v: i32, n: u32| v.clamp(0, (n as i32 - 1).max(0));
        let empty = x1 < 0
            || y1 < 0
            || x0 >= self.columns as i32
            || y0 >= self.rows as i32
            || self.tiles.is_empty();
        let (xs, xe) = (clamp(x0, self.columns), clamp(x1, self.columns));
        let ys = clamp(y0, self.rows);
        let ye = if empty { ys - 1 } else { clamp(y1, self.rows) };
        (ys..=ye).flat_map(move |y| (xs..=xe).map(move |x| (x, y)))
    }
}
