//! Running without a terminal: virtual time, scripted keys and snapshots of what would be seen.
//!
//! After `k` frames exactly `floor(k * fixed_hz / fps)` logic steps have run, whatever the machine.
//! Nothing sleeps.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use te_gfx::raster;
use te_term::{
    CellGrid, Control, Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind,
};
use te_ui::Shortcut;

use crate::config::HEADLESS_SIZE;
use crate::error::{ApiError, ApiResult, Result};
use crate::session::{Session, Timing};

/// Events by frame number (from 0), as `--keys` gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyScript(BTreeMap<u64, Vec<Event>>);

impl KeyScript {
    /// The events delivered before frame `frame`.
    pub fn events(&self, frame: u64) -> &[Event] {
        self.0.get(&frame).map_or(&[], Vec::as_slice)
    }

    fn add(&mut self, frame: u64, event: Event) {
        self.0.entry(frame).or_default().push(event);
    }

    /// Gives each key the modifiers that are held when it comes, and the text that a terminal would
    /// send with them: none with Ctrl or Alt, a capital with Shift.
    fn hold_modifiers(&mut self) {
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        for event in self.0.values_mut().flatten() {
            let Event::Key(key) = event else {
                continue;
            };
            let down = key.kind != KeyKind::Release;
            match key.key {
                Key::Ctrl => ctrl = down,
                Key::Alt => alt = down,
                Key::Shift => shift = down,
                _ => {}
            }
            key.ctrl |= ctrl;
            key.alt |= alt;
            key.shift |= shift;
            if key.ctrl || key.alt {
                key.text = None;
            } else if key.shift {
                key.text = key.text.map(|c| c.to_ascii_uppercase());
            }
        }
    }
}

fn click(col: u16, row: u16, down: bool) -> Event {
    let kind = if down {
        MouseKind::Down(MouseButton::Left)
    } else {
        MouseKind::Up(MouseButton::Left)
    };
    Event::Mouse(MouseEvent { col, row, kind })
}

/// Reads `--keys`: a list like `10:space,20:+right,60:-right,70:click@12,8`. Each item is
/// `frame:key` (a tap: pressed before that frame, released before the next one), `frame:+key` (held),
/// `frame:-key` (let go) or `frame:click@col,row` (a left click). A key may come with its modifiers,
/// as `ctrl+t` or `ctrl+shift+n`, and the keys that come while `ctrl`, `alt` or `shift` are held have
/// them too.
pub fn parse_keys(spec: &str) -> ApiResult<KeyScript> {
    let wrong = |item: &str| ApiError::value(format!("--keys: cannot read {item:?}"));
    let mut script = KeyScript::default();
    let mut parts = spec.split(',').map(str::trim).peekable();
    while let Some(part) = parts.next() {
        if part.is_empty() {
            continue;
        }
        let (frame, what) = part.split_once(':').ok_or_else(|| wrong(part))?;
        let frame: u64 = frame.trim().parse().map_err(|_| wrong(part))?;
        if let Some(col) = what.strip_prefix("click@") {
            // The row is after the comma that the split took.
            let row = parts.next().ok_or_else(|| wrong(part))?;
            let col = col.parse().map_err(|_| wrong(part))?;
            let row = row.parse().map_err(|_| wrong(part))?;
            script.add(frame, click(col, row, true));
            script.add(frame.saturating_add(1), click(col, row, false));
            continue;
        }
        let (name, press, release) = match what.chars().next() {
            Some('+') if what.len() > 1 => (&what[1..], true, false),
            Some('-') if what.len() > 1 => (&what[1..], false, true),
            _ => (what, true, true),
        };
        let chord = Shortcut::parse(name).ok_or_else(|| wrong(part))?;
        let held = |event: KeyEvent| KeyEvent {
            ctrl: chord.ctrl,
            alt: chord.alt,
            shift: chord.shift,
            ..event
        };
        let key = chord.key;
        if press {
            script.add(frame, Event::Key(held(KeyEvent::press(key))));
        }
        if release {
            let at = if press {
                frame.saturating_add(1)
            } else {
                frame
            };
            script.add(at, Event::Key(held(KeyEvent::release(key))));
        }
    }
    script.hold_modifiers();
    Ok(script)
}

/// The colored text of a grid, one line per row, to print or `type` later.
pub fn ansi(grid: &CellGrid) -> Vec<u8> {
    let mut out = Vec::new();
    for row in 0..grid.rows() {
        let mut line = CellGrid::new(grid.cols(), 1);
        for col in 0..grid.cols() {
            if let Some(&cell) = grid.get(col, row) {
                line.set(col, 0, cell);
            }
        }
        let mut bytes = Vec::new();
        te_term::diff::encode(None, &line, &mut bytes);
        // Without the cursor position of the first cell: the lines follow each other.
        out.extend_from_slice(bytes.strip_prefix(b"\x1b[1;1H").unwrap_or(&bytes));
        out.extend_from_slice(b"\x1b[0m\r\n");
    }
    out
}

/// Writes `name.txt`, `name.ans` and `name.png` in `folder`, which is created.
pub fn write_snapshot(folder: &Path, name: &str, grid: &CellGrid) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join(format!("{name}.txt")), raster::to_text(grid))?;
    std::fs::write(folder.join(format!("{name}.ans")), ansi(grid))?;
    te_gfx::io::save_png(&raster::render(grid), folder.join(format!("{name}.png")))
        .map_err(io::Error::other)
}

fn snapshot_error(e: io::Error) -> ApiError {
    ApiError::os(format!("cannot write the snapshot: {e}"))
}

/// The logic steps that frame `frame` brings.
fn steps_of(frame: u64, hz: u32, fps: u32) -> u32 {
    let done = |frames: u64| u128::from(frames) * u128::from(hz) / u128::from(fps);
    (done(frame.saturating_add(1)) - done(frame)) as u32
}

/// The frames of a headless run.
pub(crate) fn drive(session: &mut Session<'_>) -> Result<()> {
    let shared = session.shared();
    let options = shared.options();
    let keys = match &options.keys {
        Some(spec) => parse_keys(spec)?,
        None => KeyScript::default(),
    };
    let fps = if session.config.fps == 0 {
        60
    } else {
        session.config.fps
    };
    let (cols, rows) = session.config.size.unwrap_or(HEADLESS_SIZE);
    let mut grid = CellGrid::new(cols, rows);
    let mut from_hooks: Vec<Event> = Vec::new();
    let mut frame = 0u64;
    while !session.over() && options.frames.is_none_or(|n| frame < n) {
        for event in keys.events(frame).iter().chain(&from_hooks) {
            session.event(event);
        }
        if session.over() {
            break;
        }
        let timing = Timing::Steps {
            steps: steps_of(frame, session.config.fixed_hz, fps),
            dt: 1.0 / f64::from(fps),
            fps: f64::from(fps),
        };
        let control = session.frame(&mut grid, timing, None);
        frame += 1;
        if let (Some(folder), Some(every)) = (&options.snapshot, options.every)
            && every > 0
            && frame.is_multiple_of(every)
        {
            write_snapshot(folder, &format!("frame-{frame:06}"), &grid).map_err(snapshot_error)?;
        }
        if control == Control::Quit {
            break;
        }
        from_hooks = session.hooks(&grid);
    }
    if let Some(folder) = &options.snapshot {
        if options.overlay_on_error {
            session.error_picture(&mut grid);
        }
        write_snapshot(folder, "frame", &grid).map_err(snapshot_error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_scripts() {
        let script = parse_keys("10:space, 20:+right,60:-right,70:click@12,8,0:-").unwrap();
        let press = |k| Event::Key(KeyEvent::press(k));
        let release = |k| Event::Key(KeyEvent::release(k));
        assert_eq!(script.events(10), [press(Key::Char(' '))]);
        assert_eq!(script.events(11), [release(Key::Char(' '))]);
        assert_eq!(script.events(20), [press(Key::Right)]);
        assert_eq!(script.events(60), [release(Key::Right)]);
        assert_eq!(script.events(70), [click(12, 8, true)]);
        assert_eq!(script.events(71), [click(12, 8, false)]);
        assert_eq!(script.events(0), [press(Key::Char('-'))]);
        assert_eq!(script.events(5), []);
        for wrong in ["space", "x:space", "1:nokey", "1:click@3", "1:click@a,2"] {
            assert!(parse_keys(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn key_scripts_with_modifiers() {
        let spec = "1:ctrl+t,4:t,3:+ctrl,5:-ctrl,6:t,7:+shift,8:a,9:-shift,10:alt+ctrl++";
        let script = parse_keys(spec).unwrap();
        let key = |frame: u64, at: usize| match &script.events(frame)[at] {
            Event::Key(key) => *key,
            event => panic!("{event:?}"),
        };
        let t = key(1, 0);
        assert!(t.ctrl && !t.alt && !t.shift && t.key == Key::Char('t') && t.text.is_none());
        assert!(key(2, 0).ctrl && key(2, 0).kind == KeyKind::Release);
        // Listed before the frame where Ctrl goes down, and coming after it.
        assert!(key(4, 0).ctrl && key(4, 0).text.is_none());
        assert!(!key(6, 0).ctrl && key(6, 0).text == Some('t'));
        assert!(key(8, 0).shift && key(8, 0).text == Some('A'));
        let plus = key(10, 0);
        assert!(plus.ctrl && plus.alt && plus.key == Key::Char('+'));
        for wrong in ["1:ctrl+", "1:hyper+t"] {
            assert!(parse_keys(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn steps_add_up_exactly() {
        for (hz, fps) in [(60, 60), (60, 30), (60, 144), (100, 7), (1, 60)] {
            let mut total = 0u64;
            for frame in 0..1000u64 {
                total += u64::from(steps_of(frame, hz, fps));
                assert_eq!(total, (frame + 1) * u64::from(hz) / u64::from(fps));
            }
        }
    }
}
