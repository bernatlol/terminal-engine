//! Real pictures in this terminal: which protocol to use, how big a cell is, and removing the pictures
//! when the terminal is given back.
//!
//! The variable `TERN_GRAPHICS` overrides the choice: `sixel`, `kitty`, `iterm2`, or `none` to draw with
//! characters.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use te_core::graphics::KITTY_REMOVE;
pub use te_core::graphics::{Graphics, PictureSize, Protocol};

use crate::caps::{self, Caps};
use crate::probe::Answer;

/// Size of a cell when nothing says: the one Sixel terminals that imitate the VT340, such as Windows
/// Terminal, use.
const DEFAULT_CELL: (u16, u16) = (10, 20);
/// Name of the variable that overrides the choice of protocol.
const OVERRIDE: &str = "TERN_GRAPHICS";

/// A Kitty picture has been sent and not removed.
static KITTY_SHOWN: AtomicBool = AtomicBool::new(false);

/// The protocol for these capabilities, or `None` to draw with characters.
pub fn protocol(caps: &Caps) -> Option<Protocol> {
    protocol_with(caps, std::env::var(OVERRIDE).ok().as_deref())
}

pub(crate) fn protocol_with(caps: &Caps, forced: Option<&str>) -> Option<Protocol> {
    match forced.map(str::to_ascii_lowercase).as_deref() {
        Some("none" | "off") => return None,
        Some(name) => {
            if let Some(forced) = Protocol::from_name(name) {
                return Some(forced);
            }
        }
        None => {}
    }
    // iTerm2 and WezTerm also answer to the others, less well.
    if caps.iterm2_images {
        Some(Protocol::Iterm2)
    } else if caps.kitty_graphics {
        Some(Protocol::Kitty)
    } else if caps.sixel {
        Some(Protocol::Sixel)
    } else {
        None
    }
}

/// A cell size that can be true.
fn sane(cell: (u16, u16)) -> Option<(u16, u16)> {
    ((2..=128).contains(&cell.0) && (4..=256).contains(&cell.1)).then_some(cell)
}

/// The size of a cell from the size of the whole area in pixels and in cells.
fn divided(area: (u32, u32), cells: (u16, u16)) -> Option<(u16, u16)> {
    let side = |pixels: u32, cells: u16| {
        pixels
            .checked_div(u32::from(cells))
            .and_then(|v| u16::try_from(v).ok())
    };
    sane((side(area.0, cells.0)?, side(area.1, cells.1)?))
}

/// The best knowledge of the size of a cell: what the terminal said when asked; if the system has since
/// reported another size (the font was zoomed), the new one.
///
/// `system` is the size from the pixels the system reports, now and when the terminal was asked.
fn cell_size(
    answer: Option<&Answer>,
    system: Option<(u16, u16)>,
    system_then: Option<(u16, u16)>,
    cells: Option<(u16, u16)>,
) -> (u16, u16) {
    let said = answer.and_then(|a| a.cell).and_then(sane);
    let zoomed = system.filter(|_| system != system_then);
    let from_area = || divided(answer?.area?, cells?);
    zoomed
        .or(said)
        .or(system)
        .or_else(from_area)
        .unwrap_or(DEFAULT_CELL)
}

/// Columns and rows, or width and height in pixels.
type Size = (u16, u16);

/// What the system says about the size of the terminal: cells, and the pixels of a cell. Windows says
/// nothing of pixels.
fn system_sizes() -> (Option<Size>, Option<Size>) {
    let cells = crossterm::terminal::size().ok();
    let cell = crossterm::terminal::window_size().ok().and_then(|w| {
        divided(
            (u32::from(w.width), u32::from(w.height)),
            (w.columns, w.rows),
        )
    });
    (cells, cell)
}

/// The pixels of a cell as the system reports them, if it does.
pub(crate) fn system_cell() -> Option<(u16, u16)> {
    system_sizes().1
}

/// What was found out about the terminal, asked the first time.
fn found() -> &'static Found {
    static FOUND: OnceLock<Found> = OnceLock::new();
    FOUND.get_or_init(|| {
        let (caps, answer) = caps::load_with_answer();
        let system_then = system_sizes().1;
        Found {
            caps,
            answer,
            system_then,
        }
    })
}

/// Real pictures in the terminal the program runs in, or `None` to draw with characters. The terminal is
/// asked the first time; later calls only look up the size of a cell again.
pub fn of_terminal() -> Option<Graphics> {
    let found = found();
    let protocol = protocol(&found.caps)?;
    let (cells, system) = system_sizes();
    Some(describe(
        protocol,
        found.answer.as_ref(),
        system,
        found.system_then,
        cells,
    ))
}

/// Real pictures for someone who insists: [`of_terminal`] when it finds a protocol, and otherwise Sixel,
/// for a terminal that may draw it without saying so. `None` if `TERN_GRAPHICS` turns pictures off, or if
/// the terminal answered and has none.
pub fn insisted(cell: Option<(u16, u16)>) -> Option<Graphics> {
    if turned_off() {
        return None;
    }
    of_terminal()
        .or_else(|| (!has_said_no(found().answer.as_ref())).then(|| assumed(Protocol::Sixel, cell)))
}

/// `true` for a whole answer, which, when no protocol came out of it, means there is none. Not so for
/// tmux built with Sixel, which may or may not reach a terminal that draws it: that one is not used unless
/// asked for.
fn has_said_no(answer: Option<&Answer>) -> bool {
    answer.is_some_and(|a| a.complete && !(a.sixel && a.is_tmux()))
}

/// Real pictures for a file, without a word to the terminal: the protocol of `caps` (see
/// [`caps::load_without_asking`]), or Sixel. `None` if `TERN_GRAPHICS` turns pictures off.
pub fn for_file(caps: &Caps) -> Option<Graphics> {
    if turned_off() {
        return None;
    }
    let cell = caps.cell_pixels.or_else(system_cell);
    Some(assumed(protocol(caps).unwrap_or(Protocol::Sixel), cell))
}

fn turned_off() -> bool {
    std::env::var(OVERRIDE)
        .is_ok_and(|v| v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("off"))
}

/// What is taken for granted about a terminal that has said nothing.
fn assumed(protocol: Protocol, cell: Option<(u16, u16)>) -> Graphics {
    Graphics {
        protocol,
        cell: cell.and_then(sane).unwrap_or(DEFAULT_CELL),
        colors: 256,
        max_size: None,
    }
}

/// What was found out about the terminal the first time.
struct Found {
    caps: Caps,
    answer: Option<Answer>,
    /// The size of a cell the system reported then.
    system_then: Option<(u16, u16)>,
}

fn describe(
    protocol: Protocol,
    answer: Option<&Answer>,
    system: Option<(u16, u16)>,
    system_then: Option<(u16, u16)>,
    cells: Option<(u16, u16)>,
) -> Graphics {
    let colors = answer.and_then(|a| a.colors).unwrap_or(256).clamp(2, 256);
    Graphics {
        protocol,
        cell: cell_size(answer, system, system_then, cells),
        colors: colors as u16,
        max_size: answer.and_then(largest_picture),
    }
}

/// The limit on the size of Sixel pictures. Several terminals answer with the smaller of their limit and
/// the size of the window, which grows when the window does: an answer that reaches the window says
/// nothing, except for xterm, whose limit is 1000 x 1000 unless configured otherwise.
fn largest_picture(answer: &Answer) -> Option<(u32, u32)> {
    let (w, h) = answer.largest.filter(|&(w, h)| w > 0 && h > 0)?;
    let below_window = answer.area.is_none_or(|(aw, ah)| w < aw || h < ah);
    let xterm = answer
        .version
        .as_deref()
        .is_some_and(|v| v.starts_with("XTerm"));
    if below_window {
        Some((w, h))
    } else {
        xterm.then(|| (w.max(1000), h.max(1000)))
    }
}

/// Notes that a picture is about to be sent, so that it is removed when the terminal is given back.
pub(crate) fn sending(protocol: Protocol) {
    if protocol == Protocol::Kitty {
        KITTY_SHOWN.store(true, Ordering::SeqCst);
    }
}

/// The sequence that removes the pictures that outlive the text, the Kitty ones, if any was sent since
/// the last call; empty otherwise. The others go away with the alternate screen.
pub(crate) fn take_removal() -> &'static [u8] {
    if KITTY_SHOWN.swap(false, Ordering::SeqCst) {
        KITTY_REMOVE
    } else {
        b""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(sixel: bool, kitty: bool, iterm2: bool) -> Caps {
        Caps {
            sixel,
            kitty_graphics: kitty,
            iterm2_images: iterm2,
            ..Caps::default()
        }
    }

    #[test]
    fn the_best_protocol_is_chosen_and_the_variable_overrides_it() {
        let choose = |c: &Caps| protocol_with(c, None);
        assert_eq!(choose(&caps(false, false, false)), None);
        assert_eq!(choose(&caps(true, false, false)), Some(Protocol::Sixel));
        assert_eq!(choose(&caps(true, true, false)), Some(Protocol::Kitty));
        assert_eq!(choose(&caps(true, true, true)), Some(Protocol::Iterm2));
        let all = caps(true, true, true);
        assert_eq!(protocol_with(&all, Some("none")), None);
        assert_eq!(protocol_with(&all, Some("OFF")), None);
        assert_eq!(protocol_with(&all, Some("Sixel")), Some(Protocol::Sixel));
        assert_eq!(protocol_with(&all, Some("typo")), Some(Protocol::Iterm2));
        let none = caps(false, false, false);
        assert_eq!(protocol_with(&none, Some("kitty")), Some(Protocol::Kitty));
    }

    #[test]
    fn the_cell_size_comes_from_the_best_source() {
        let answer = Answer {
            cell: Some((9, 18)),
            area: Some((800, 480)),
            ..Answer::default()
        };
        let cells = Some((80, 24));
        let size = |a, s, t| cell_size(a, s, t, cells);
        assert_eq!(size(Some(&answer), None, None), (9, 18));
        // The system reports what it did when the terminal was asked: the answer is more exact.
        assert_eq!(size(Some(&answer), Some((10, 19)), Some((10, 19))), (9, 18));
        // It reports something new: the font was zoomed.
        assert_eq!(size(Some(&answer), Some((12, 24)), Some((9, 18))), (12, 24));
        let area_only = Answer {
            cell: None,
            ..answer.clone()
        };
        assert_eq!(size(Some(&area_only), None, None), (10, 20));
        assert_eq!(size(None, Some((7, 14)), Some((7, 14))), (7, 14));
        assert_eq!(size(None, None, None), DEFAULT_CELL);
        // Nonsense is not believed.
        let nonsense = Answer {
            cell: Some((0, 60_000)),
            area: Some((1, 1)),
            ..Answer::default()
        };
        assert_eq!(size(Some(&nonsense), None, None), DEFAULT_CELL);
        assert_eq!(cell_size(None, None, None, Some((0, 0))), DEFAULT_CELL);
    }

    #[test]
    fn a_kitty_picture_is_removed_once() {
        // Nothing else takes the removal in the tests, though others send pictures.
        sending(Protocol::Kitty);
        sending(Protocol::Sixel);
        assert_eq!(take_removal(), KITTY_REMOVE);
    }

    #[test]
    fn who_insists_gets_sixel_is_tmux_that_says_it_has_it() {
        let whole = |sixel, version: &str| Answer {
            complete: true,
            sixel,
            version: Some(version.into()),
            ..Answer::default()
        };
        assert!(!has_said_no(Some(&whole(true, "tmux 3.4"))));
        assert!(has_said_no(Some(&whole(false, "tmux 3.3a"))));
        assert!(has_said_no(Some(&whole(false, "XTerm(390)"))));
    }

    #[test]
    fn colors_and_the_largest_picture_come_from_the_answer() {
        let answer = Answer {
            colors: Some(1024),
            largest: Some((1000, 1000)),
            ..Answer::default()
        };
        let g = describe(Protocol::Sixel, Some(&answer), None, None, None);
        assert_eq!((g.colors, g.max_size), (256, Some((1000, 1000))));
        let g = describe(Protocol::Sixel, None, None, None, None);
        assert_eq!((g.colors, g.max_size, g.cell), (256, None, DEFAULT_CELL));
    }

    #[test]
    fn a_limit_that_is_only_the_window_is_not_kept() {
        let mut answer = Answer {
            largest: Some((990, 684)),
            area: Some((990, 684)),
            ..Answer::default()
        };
        assert_eq!(largest_picture(&answer), None);
        answer.version = Some("XTerm(390)".into());
        assert_eq!(largest_picture(&answer), Some((1000, 1000)));
        // Below the window: a real limit.
        answer.area = Some((1920, 1080));
        assert_eq!(largest_picture(&answer), Some((990, 684)));
        answer.largest = Some((0, 0));
        assert_eq!(largest_picture(&answer), None);
    }
}
