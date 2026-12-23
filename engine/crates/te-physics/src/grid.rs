//! The broad phase: which things are near a box, found through a grid of cells.

use std::collections::HashMap;

use glam::DVec3;

/// Things covering more cells than this go in a list that is always looked at.
const MANY: i64 = 64;

/// A range of cells, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cells {
    low: [i32; 3],
    high: [i32; 3],
}

impl Cells {
    fn count(&self) -> i64 {
        (0..3).fold(1i64, |n, axis| {
            n.saturating_mul(i64::from(self.high[axis]) - i64::from(self.low[axis]) + 1)
        })
    }

    fn keys(self) -> impl Iterator<Item = [i32; 3]> {
        let Cells { low, high } = self;
        (low[0]..=high[0]).flat_map(move |x| {
            (low[1]..=high[1]).flat_map(move |y| (low[2]..=high[2]).map(move |z| [x, y, z]))
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Grid {
    size: f64,
    /// 2D worlds have a single layer of cells.
    planar: bool,
    cells: HashMap<[i32; 3], Vec<u32>>,
    large: Vec<u32>,
}

impl Grid {
    pub(crate) fn new(size: f64, planar: bool) -> Self {
        let size = if size.is_finite() && size > 1.0e-6 {
            size
        } else {
            1.0
        };
        Self {
            size,
            planar,
            cells: HashMap::new(),
            large: Vec::new(),
        }
    }

    pub(crate) fn size(&self) -> f64 {
        self.size
    }

    /// The cells touched by the box from `low` to `high`.
    pub(crate) fn range(&self, low: DVec3, high: DVec3) -> Cells {
        // `as` saturates, and turns a number that is none into 0.
        let cell = |v: f64| (v / self.size).floor() as i32;
        let mut cells = Cells {
            low: [cell(low.x), cell(low.y), cell(low.z)],
            high: [cell(high.x), cell(high.y), cell(high.z)],
        };
        if self.planar {
            (cells.low[2], cells.high[2]) = (0, 0);
        }
        cells
    }

    pub(crate) fn add(&mut self, item: u32, cells: Cells) {
        if cells.count() > MANY {
            self.large.push(item);
            return;
        }
        for key in cells.keys() {
            self.cells.entry(key).or_default().push(item);
        }
    }

    pub(crate) fn remove(&mut self, item: u32, cells: Cells) {
        if cells.count() > MANY {
            self.large.retain(|&i| i != item);
            return;
        }
        for key in cells.keys() {
            if let Some(list) = self.cells.get_mut(&key) {
                list.retain(|&i| i != item);
                if list.is_empty() {
                    self.cells.remove(&key);
                }
            }
        }
    }

    /// Whether `cells` is small enough to be looked up cell by cell.
    pub(crate) fn fits(&self, cells: Cells) -> bool {
        cells.count() <= MANY * 4
    }

    /// The items near `cells`, each once and in order. `None` means the area is so large that
    /// everything should be looked at.
    pub(crate) fn near(&self, cells: Cells) -> Option<Vec<u32>> {
        if !self.fits(cells) {
            return None;
        }
        let mut found = self.large.clone();
        for key in cells.keys() {
            if let Some(list) = self.cells.get(&key) {
                found.extend_from_slice(list);
            }
        }
        found.sort_unstable();
        found.dedup();
        Some(found)
    }
}
