//! Report for `tern doctor`: what this terminal supports and what is missing on the machine.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::caps::{Caps, GlyphSet};

/// Terminal size in cells, or `None` if there is no terminal (e.g. output redirected to a file).
pub fn terminal_size() -> Option<(u16, u16)> {
    crossterm::terminal::size().ok()
}

/// `true` if `ffmpeg` runs from the PATH. Video will use it.
pub fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Text of the report, in plain text with no colors so it can be copied.
pub fn report(caps: &Caps, size: Option<(u16, u16)>, ffmpeg: bool, cache: Option<&Path>) -> String {
    let yes_no = |b: bool| if b { "yes" } else { "no" };
    let line = |label: &str, value: &str| format!("{label:<24}{value}");

    let size_text = match size {
        Some((c, r)) => format!("{c} x {r} cells"),
        None => "unknown (no terminal)".to_string(),
    };
    let glyph = |set: GlyphSet| match caps.glyphs.get(set) {
        Some(true) => "looks right",
        Some(false) => "LOOKS WRONG",
        None => "not tested",
    };
    let cache_text = cache.map_or("not available".to_string(), |p| p.display().to_string());
    let cell_text = caps
        .cell_pixels
        .map_or("unknown".to_string(), |(w, h)| format!("{w} x {h}"));
    let pictures_text = crate::graphics::protocol(caps)
        .map_or("no, drawn with characters".to_string(), |p| {
            format!("yes, with {}", p.name())
        });

    let mut lines = vec![
        format!(
            "Terminal Engine · diagnostic (tern {})",
            env!("CARGO_PKG_VERSION")
        ),
        String::new(),
        line("Terminal:", &caps.terminal),
        line("Size:", &size_text),
        line("24-bit color:", yes_no(caps.truecolor)),
        line("256 color:", yes_no(caps.color256)),
        line("Synchronized output:", yes_no(caps.sync_output)),
        line("Sixel images:", yes_no(caps.sixel)),
        line("Kitty images:", yes_no(caps.kitty_graphics)),
        line("iTerm2 images:", yes_no(caps.iterm2_images)),
        line("Cell size in pixels:", &cell_text),
        line("Real pictures:", &pictures_text),
        line("Key release events:", yes_no(caps.key_release)),
        line("Video (ffmpeg):", yes_no(ffmpeg)),
        String::new(),
        "Block glyphs:".to_string(),
    ];
    for set in GlyphSet::ALL {
        lines.push(format!("  {:<12}{}", set.name(), glyph(set)));
    }
    lines.push(String::new());
    lines.push(format!("Capabilities cache: {cache_text}"));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_shows_terminal_and_untested_glyphs() {
        let caps = Caps {
            terminal: "Windows Terminal".into(),
            truecolor: true,
            ..Caps::default()
        };
        let text = report(&caps, Some((200, 60)), false, None);
        assert!(text.contains("Windows Terminal"));
        assert!(text.contains("200 x 60 cells"));
        assert!(text.contains("not tested"));
        assert!(text.contains("Video (ffmpeg):"));
    }
}
