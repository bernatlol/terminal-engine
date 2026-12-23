//! Boxes floating at a side, which text and other boxes go around.

/// The room a floating box takes, in cells; the ends are not included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Floated {
    pub(super) x0: u32,
    pub(super) x1: u32,
    pub(super) y0: u32,
    pub(super) y1: u32,
    pub(super) left: bool,
}

/// The part of the `width` columns at `x` that is free on row `y`: where it starts and its width. A
/// column is left between a floating box and what goes beside it.
pub(super) fn room(floats: &[Floated], y: u32, x: u32, width: u32) -> (u32, u32) {
    let (mut start, mut end) = (x, x.saturating_add(width));
    for f in floats {
        if y < f.y0 || y >= f.y1 || f.x1 <= x || f.x0 >= x.saturating_add(width) {
            continue;
        }
        if f.left {
            start = start.max(f.x1 + 1);
        } else {
            end = end.min(f.x0.saturating_sub(1));
        }
    }
    (start, end.saturating_sub(start))
}

/// The part that is free from row `y` to the end, for what cannot go around a box that starts further
/// down.
pub(super) fn room_from(floats: &[Floated], y: u32, x: u32, width: u32) -> (u32, u32) {
    let (mut start, mut end) = (x, x.saturating_add(width));
    for f in floats.iter().filter(|f| f.y1 > y) {
        let (from, free) = room(std::slice::from_ref(f), f.y0.max(y), x, width);
        start = start.max(from);
        end = end.min(from + free);
    }
    (start, end.saturating_sub(start))
}

/// The first row below the boxes floating at the sides asked about.
pub(super) fn bottom(floats: &[Floated], left: bool, right: bool) -> u32 {
    floats
        .iter()
        .filter(|f| if f.left { left } else { right })
        .map(|f| f.y1)
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_between_floating_boxes() {
        let float = |x0, x1, left| Floated {
            x0,
            x1,
            y0: 2,
            y1: 5,
            left,
        };
        let floats = [float(0, 10, true), float(30, 40, false)];
        assert_eq!(room(&floats, 1, 0, 40), (0, 40));
        assert_eq!(room(&floats, 2, 0, 40), (11, 18));
        assert_eq!(room(&floats, 4, 12, 10), (12, 10));
        assert_eq!(room(&floats, 5, 0, 40), (0, 40));
        assert_eq!(room_from(&floats, 0, 0, 40), (11, 18));
        assert_eq!(room_from(&floats, 5, 0, 40), (0, 40));
        assert_eq!(bottom(&floats, true, false), 5);
        assert_eq!(bottom(&[], true, true), 0);
    }
}
