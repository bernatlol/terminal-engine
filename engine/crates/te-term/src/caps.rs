//! Terminal capabilities: colors, graphics protocols, and glyphs that render correctly.
//!
//! Detection uses environment variables and the kind of console we are attached to (see
//! `docs/decisions/001-terminal-capabilities-by-env.md` and `002-detect-windows-terminal-by-conpty.md`),
//! and then asks the terminal itself about real pictures (see `011-real-pictures.md`). Both are cheap, so
//! they run every time. The glyph test is answered by a person and depends on the font, so its answers are
//! kept in `~/.tern/caps.toml`, next to a copy of the last detection and of the last answers of the
//! terminal, which are used when a terminal that has answered before stays silent.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::probe::{self, Answer};

/// Sets of block glyphs the engine can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphSet {
    /// Quadrant blocks: ▖▗▘▝▚▞▙▛▜▟.
    Quadrants,
    /// Sextants (Unicode 13, U+1FB00–U+1FB3B).
    Sextants,
    /// Braille (U+2800–U+28FF).
    Braille,
    /// Octants (Unicode 16, U+1CD00–U+1CDE5).
    Octants,
}

impl GlyphSet {
    /// The four sets, in test order.
    pub const ALL: [GlyphSet; 4] = [
        GlyphSet::Quadrants,
        GlyphSet::Sextants,
        GlyphSet::Braille,
        GlyphSet::Octants,
    ];

    /// Name shown to the user.
    pub fn name(self) -> &'static str {
        match self {
            GlyphSet::Quadrants => "quadrants",
            GlyphSet::Sextants => "sextants",
            GlyphSet::Braille => "braille",
            GlyphSet::Octants => "octants",
        }
    }

    /// Sample characters for the test. Octants and braille are shown partially.
    pub fn chars(self) -> Vec<char> {
        match self {
            GlyphSet::Quadrants => "▖▗▘▝▚▞▙▛▜▟".chars().collect(),
            GlyphSet::Sextants => (0x1FB00..=0x1FB3B).filter_map(char::from_u32).collect(),
            GlyphSet::Braille => (0x2800..=0x283F).filter_map(char::from_u32).collect(),
            GlyphSet::Octants => (0x1CD00..=0x1CD3B).filter_map(char::from_u32).collect(),
        }
    }
}

/// Result of the glyph test: `None` = not tested.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glyphs {
    /// Quadrants.
    pub quadrants: Option<bool>,
    /// Sextants.
    pub sextants: Option<bool>,
    /// Braille.
    pub braille: Option<bool>,
    /// Octants.
    pub octants: Option<bool>,
}

impl Glyphs {
    /// Result for one set.
    pub fn get(&self, set: GlyphSet) -> Option<bool> {
        match set {
            GlyphSet::Quadrants => self.quadrants,
            GlyphSet::Sextants => self.sextants,
            GlyphSet::Braille => self.braille,
            GlyphSet::Octants => self.octants,
        }
    }

    /// Stores the result for one set.
    pub fn set(&mut self, set: GlyphSet, ok: bool) {
        let slot = match set {
            GlyphSet::Quadrants => &mut self.quadrants,
            GlyphSet::Sextants => &mut self.sextants,
            GlyphSet::Braille => &mut self.braille,
            GlyphSet::Octants => &mut self.octants,
        };
        *slot = Some(ok);
    }

    /// `true` if all four sets have been tested.
    pub fn is_complete(&self) -> bool {
        GlyphSet::ALL.iter().all(|s| self.get(*s).is_some())
    }
}

/// What the terminal supports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caps {
    /// Terminal name, for display.
    pub terminal: String,
    /// 24-bit color.
    pub truecolor: bool,
    /// 256-color palette.
    pub color256: bool,
    /// Synchronized output (mode 2026).
    pub sync_output: bool,
    /// Sixel (real images).
    pub sixel: bool,
    /// Kitty graphics protocol.
    pub kitty_graphics: bool,
    /// iTerm2 images (OSC 1337).
    pub iterm2_images: bool,
    /// The terminal delivers key-release events.
    pub key_release: bool,
    /// Result of the glyph test.
    pub glyphs: Glyphs,
    /// Pixels of a cell, (width, height), as the terminal said.
    #[serde(default)]
    pub cell_pixels: Option<(u16, u16)>,
}

/// Access to environment variables. Passed as a parameter so it can be tested.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Facts about the system that do not come from environment variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Host {
    /// The system is Windows.
    pub windows: bool,
    /// The console is a pseudo console (ConPTY): a modern terminal is showing it.
    pub pseudo_console: bool,
}

impl Host {
    /// Facts about the running program.
    pub fn current() -> Self {
        Self {
            windows: cfg!(windows),
            pseudo_console: crate::console::is_pseudo_console(),
        }
    }
}

/// Capabilities of Windows Terminal.
fn windows_terminal(name: &str) -> Caps {
    Caps {
        terminal: name.into(),
        truecolor: true,
        color256: true,
        sync_output: true,
        sixel: true,
        key_release: true,
        ..Caps::default()
    }
}

/// Detects capabilities from `env` and `host`.
pub fn detect_with(env: Env<'_>, host: Host) -> Caps {
    let term = env("TERM").unwrap_or_default();
    let program = env("TERM_PROGRAM").unwrap_or_default();
    let term_256 = term.contains("256color");
    let mut caps = if env("WT_SESSION").is_some() {
        windows_terminal("Windows Terminal")
    } else if program == "vscode" {
        Caps {
            terminal: "VS Code (xterm.js)".into(),
            truecolor: true,
            color256: true,
            sync_output: true,
            ..Caps::default()
        }
    } else if program == "iTerm.app" {
        Caps {
            terminal: "iTerm2".into(),
            truecolor: true,
            color256: true,
            sync_output: true,
            iterm2_images: true,
            ..Caps::default()
        }
    } else if program == "WezTerm" {
        Caps {
            terminal: "WezTerm".into(),
            truecolor: true,
            color256: true,
            sync_output: true,
            sixel: true,
            kitty_graphics: true,
            iterm2_images: true,
            ..Caps::default()
        }
    } else if env("KITTY_WINDOW_ID").is_some() || term == "xterm-kitty" {
        Caps {
            terminal: "Kitty".into(),
            truecolor: true,
            color256: true,
            sync_output: true,
            kitty_graphics: true,
            key_release: true,
            ..Caps::default()
        }
    } else if program == "ghostty" || term == "xterm-ghostty" {
        Caps {
            terminal: "Ghostty".into(),
            truecolor: true,
            color256: true,
            sync_output: true,
            kitty_graphics: true,
            key_release: true,
            ..Caps::default()
        }
    } else if term == "alacritty" || program == "Alacritty" || env("ALACRITTY_WINDOW_ID").is_some()
    {
        Caps {
            terminal: "Alacritty".into(),
            truecolor: true,
            color256: true,
            key_release: true,
            ..Caps::default()
        }
    } else if env("TERMINAL_EMULATOR").is_some_and(|v| v.contains("JetBrains")) {
        Caps {
            terminal: "JetBrains terminal".into(),
            truecolor: true,
            color256: true,
            key_release: true,
            ..Caps::default()
        }
    } else if host.windows && host.pseudo_console {
        // A program started by double click and shown by Windows Terminal does not get WT_SESSION.
        windows_terminal("Windows Terminal (probably)")
    } else if host.windows {
        Caps {
            terminal: "Windows console (conhost)".into(),
            truecolor: true,
            color256: true,
            key_release: true,
            ..Caps::default()
        }
    } else {
        Caps {
            terminal: if term.is_empty() {
                "unknown".into()
            } else {
                term.clone()
            },
            color256: term_256,
            ..Caps::default()
        }
    };
    // iTerm2 passes this on through ssh.
    if env("LC_TERMINAL").is_some_and(|v| v == "iTerm2") {
        caps.iterm2_images = true;
    }
    // Inside tmux the variables are those of the terminal outside, and its protocols do not get through.
    if env("TMUX").is_some() {
        caps.kitty_graphics = false;
        caps.iterm2_images = false;
        caps.sixel = false;
    }
    // COLORTERM announces 24-bit color in any terminal that says so.
    let colorterm = env("COLORTERM").unwrap_or_default().to_ascii_lowercase();
    if colorterm == "truecolor" || colorterm == "24bit" {
        caps.truecolor = true;
        caps.color256 = true;
    }
    caps
}

/// Short description of what the detection saw, stored with the cache to help diagnose it.
pub fn ident_with(env: Env<'_>, host: Host) -> String {
    let present = |k: &str| if env(k).is_some() { "1" } else { "0" };
    let wt = present("WT_SESSION");
    let kitty = present("KITTY_WINDOW_ID");
    let program = env("TERM_PROGRAM").unwrap_or_default();
    let term = env("TERM").unwrap_or_default();
    let colorterm = env("COLORTERM").unwrap_or_default();
    let lc = env("LC_TERMINAL").unwrap_or_default();
    let tmux = present("TMUX");
    let Host {
        windows,
        pseudo_console,
    } = host;
    format!(
        "win={windows};pty={pseudo_console};wt={wt};kitty={kitty};tp={program};term={term};colorterm={colorterm};lc={lc};tmux={tmux}"
    )
}

/// Contents of the cache file.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct CapsFile {
    ident: String,
    caps: Caps,
    /// The last complete answers of a terminal with this `ident`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<Answer>,
}

/// Cache path: `~/.tern/caps.toml`. `None` if there is no user folder.
pub fn cache_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".tern").join("caps.toml"))
}

fn read_cache(path: &Path) -> Option<CapsFile> {
    let text = fs::read_to_string(path).ok()?;
    toml::from_str(&text).ok()
}

fn write_cache(path: &Path, file: &CapsFile) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = toml::to_string_pretty(file).map_err(io::Error::other)?;
    fs::write(path, text)
}

fn env_real(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

/// Corrects what the environment suggests with what the terminal said. `None` is a terminal that could
/// not be asked: the suggestions stay. One that did not answer the queries gets no Sixel, which is only
/// used when confirmed (ADR 002).
fn confirm(caps: &mut Caps, answer: Option<&Answer>) {
    let Some(answer) = answer else {
        return;
    };
    if !answer.complete {
        caps.sixel = false;
        return;
    }
    // tmux says Sixel without knowing what shows its screen: only for who insists (see
    // `graphics::insisted`).
    caps.sixel = answer.sixel && !answer.is_tmux();
    caps.kitty_graphics = answer.kitty;
    // iTerm2 and WezTerm both give their names. The variables that stand for them are inherited by any
    // terminal started from their shells, so a whole answer has the last word here too.
    let version = answer.version.as_deref().unwrap_or_default();
    caps.iterm2_images = version.contains("iTerm2") || version.starts_with("WezTerm");
    caps.cell_pixels = answer.cell;
}

/// Whether to ask about Kitty pictures: not the terminals that are known to print the question, nor tmux
/// and screen, which take it for the title of the window and keep it. No picture gets through them.
fn may_ask_kitty(env: Env<'_>, host: Host) -> bool {
    let term = env("TERM").unwrap_or_default();
    let conhost = host.windows && !host.pseudo_console && env("WT_SESSION").is_none();
    let apple = env("TERM_PROGRAM").is_some_and(|p| p == "Apple_Terminal");
    // A terminal started from a shell inside tmux inherits TMUX, but Kitty and Ghostty name themselves.
    let own_name = term == "xterm-kitty" || term == "xterm-ghostty";
    let multiplexer = term.starts_with("screen")
        || term.starts_with("tmux")
        || (env("TMUX").is_some() && !own_name);
    !(conhost || term == "linux" || apple || multiplexer)
}

/// Capabilities of this terminal: detected now and confirmed by the terminal when there is one to ask,
/// plus the glyph answers saved earlier.
pub fn load_or_detect() -> Caps {
    load_with_answer().0
}

/// Like [`load_or_detect`] without a word to the terminal, for output that goes to files: what the last
/// terminal with the same variables answered, if one did, and otherwise what the variables suggest.
pub fn load_without_asking() -> Caps {
    let host = Host::current();
    let mut caps = detect_with(&env_real, host);
    if let Some(old) = cache_path().as_deref().and_then(read_cache) {
        caps.glyphs = old.caps.glyphs;
        if old.ident == ident_with(&env_real, host) {
            confirm(&mut caps, old.answer.as_ref());
        }
    }
    caps
}

/// [`load_or_detect`] and the answers of the terminal they rest on.
pub(crate) fn load_with_answer() -> (Caps, Option<Answer>) {
    let host = Host::current();
    let mut caps = detect_with(&env_real, host);
    let path = cache_path();
    let previous = path.as_deref().and_then(read_cache);
    if let Some(old) = &previous {
        caps.glyphs = old.caps.glyphs.clone();
    }
    let ident = ident_with(&env_real, host);
    let asked = if env_real("TERM").is_some_and(|t| t == "dumb") {
        None
    } else {
        probe::ask_once(may_ask_kitty(&env_real, host))
    };
    let remembered = previous
        .as_ref()
        .filter(|old| old.ident == ident)
        .and_then(|old| old.answer.clone());
    // A terminal that answered before and is silent now is taken at its earlier word.
    let answer = match asked {
        Some(a) if a.complete => Some(a.clone()),
        Some(a) => Some(remembered.clone().unwrap_or_else(|| a.clone())),
        None => None,
    };
    confirm(&mut caps, answer.as_ref());
    // Some terminals only tell the system the size of their cells.
    if answer.is_some() {
        caps.cell_pixels = caps.cell_pixels.or_else(crate::graphics::system_cell);
    }
    let file = CapsFile {
        ident,
        caps: caps.clone(),
        answer: answer.clone().filter(|a| a.complete).or(remembered),
    };
    if let Some(path) = path
        && previous.as_ref() != Some(&file)
        && let Err(e) = write_cache(&path, &file)
    {
        tracing::warn!("could not save the capabilities cache: {e}");
    }
    (caps, answer)
}

/// Stores the glyph test result in the cache.
pub fn save_glyphs(glyphs: &Glyphs) -> io::Result<()> {
    let path = cache_path().ok_or_else(|| io::Error::other("cannot find the user folder"))?;
    let previous = read_cache(&path);
    let host = Host::current();
    let ident = ident_with(&env_real, host);
    let answer = previous
        .filter(|old| old.ident == ident)
        .and_then(|old| old.answer);
    let mut caps = detect_with(&env_real, host);
    confirm(&mut caps, answer.as_ref());
    caps.glyphs = glyphs.clone();
    write_cache(
        &path,
        &CapsFile {
            ident,
            caps,
            answer,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key: &str| map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    const WINDOWS: Host = Host {
        windows: true,
        pseudo_console: false,
    };
    const CONPTY: Host = Host {
        windows: true,
        pseudo_console: true,
    };
    const UNIX: Host = Host {
        windows: false,
        pseudo_console: false,
    };

    #[test]
    fn windows_terminal_from_wt_session() {
        let caps = detect_with(&environment(&[("WT_SESSION", "x")]), WINDOWS);
        assert_eq!(caps.terminal, "Windows Terminal");
        assert!(caps.truecolor && caps.sync_output && caps.sixel && caps.key_release);
        assert!(!caps.kitty_graphics);
    }

    #[test]
    fn pseudo_console_without_variables_is_windows_terminal() {
        let caps = detect_with(&environment(&[]), CONPTY);
        assert_eq!(caps.terminal, "Windows Terminal (probably)");
        assert!(caps.sync_output && caps.sixel);
    }

    #[test]
    fn known_hosts_of_pseudo_consoles_are_not_taken_for_windows_terminal() {
        for (key, value, name) in [
            ("TERM_PROGRAM", "vscode", "VS Code (xterm.js)"),
            ("ALACRITTY_WINDOW_ID", "1", "Alacritty"),
            (
                "TERMINAL_EMULATOR",
                "JetBrains-JediTerm",
                "JetBrains terminal",
            ),
        ] {
            let caps = detect_with(&environment(&[(key, value)]), CONPTY);
            assert_eq!(caps.terminal, name);
        }
    }

    #[test]
    fn xterm_256_without_truecolor() {
        let caps = detect_with(&environment(&[("TERM", "xterm-256color")]), UNIX);
        assert_eq!(caps.terminal, "xterm-256color");
        assert!(caps.color256);
        assert!(!caps.truecolor);
    }

    #[test]
    fn colorterm_enables_truecolor() {
        let caps = detect_with(
            &environment(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]),
            UNIX,
        );
        assert!(caps.truecolor);
    }

    #[test]
    fn conhost_on_windows_without_variables() {
        let caps = detect_with(&environment(&[]), WINDOWS);
        assert!(caps.terminal.contains("conhost"));
        assert!(caps.truecolor && caps.key_release);
        assert!(!caps.sync_output);
    }

    #[test]
    fn fingerprint_changes_with_environment() {
        let without = ident_with(&environment(&[]), WINDOWS);
        let with = ident_with(&environment(&[("WT_SESSION", "x")]), WINDOWS);
        assert_ne!(without, with);
        assert_ne!(without, ident_with(&environment(&[]), CONPTY));
    }

    #[test]
    fn the_answers_of_the_terminal_override_the_guesses() {
        let guessed = detect_with(&environment(&[("WT_SESSION", "x")]), WINDOWS);
        assert!(guessed.sixel);
        // An old Windows Terminal answers without Sixel.
        let mut caps = guessed.clone();
        let answer = Answer {
            complete: true,
            cell: Some((10, 20)),
            ..Answer::default()
        };
        confirm(&mut caps, Some(&answer));
        assert!(!caps.sixel);
        assert_eq!(caps.cell_pixels, Some((10, 20)));
        // No terminal to ask: the guess stays. A silent one: Sixel is not risked.
        let mut caps = guessed.clone();
        confirm(&mut caps, None);
        assert_eq!(caps, guessed);
        confirm(&mut caps, Some(&Answer::default()));
        assert!(!caps.sixel);
        // A plain terminal name that turns out to draw.
        let mut caps = detect_with(&environment(&[("TERM", "xterm-256color")]), UNIX);
        let answer = Answer {
            complete: true,
            sixel: true,
            kitty: true,
            version: Some("WezTerm 2024".into()),
            ..Answer::default()
        };
        confirm(&mut caps, Some(&answer));
        assert!(caps.sixel && caps.kitty_graphics && caps.iterm2_images);
    }

    #[test]
    fn an_inherited_name_does_not_beat_a_whole_answer() {
        let env = environment(&[("LC_TERMINAL", "iTerm2"), ("TERM_PROGRAM", "WezTerm")]);
        let guessed = detect_with(&env, UNIX);
        assert!(guessed.iterm2_images);
        for reply in [
            &b"\x1bP>|XTerm(390)\x1b\\\x1b[?63;1;2;4c"[..],
            b"\x1b_Gi=31;OK\x1b\\\x1bP>|kitty(0.32.2)\x1b\\\x1b[?62;c",
            // Alacritty and others give no name.
            b"\x1b[?62;22c",
        ] {
            let answer = probe::parse(reply);
            assert!(answer.complete);
            let mut caps = guessed.clone();
            confirm(&mut caps, Some(&answer));
            assert!(!caps.iterm2_images, "{reply:?}");
        }
        // iTerm2 itself, also when it says it takes Kitty pictures, and a terminal that is silent.
        let itself = probe::parse(b"\x1b_Gi=31;OK\x1b\\\x1bP>|iTerm2 3.5\x1b\\\x1b[?62;4c");
        for answer in [Some(&itself), Some(&Answer::default()), None] {
            let mut caps = guessed.clone();
            confirm(&mut caps, answer);
            assert!(caps.iterm2_images, "{answer:?}");
        }
    }

    #[test]
    fn protocols_of_the_outer_terminal_are_not_assumed_inside_tmux() {
        let caps = detect_with(
            &environment(&[("KITTY_WINDOW_ID", "1"), ("TMUX", "/tmp/t")]),
            UNIX,
        );
        assert!(!caps.kitty_graphics);
        let over_ssh = detect_with(&environment(&[("LC_TERMINAL", "iTerm2")]), UNIX);
        assert!(over_ssh.iterm2_images);
    }

    #[test]
    fn the_sixel_of_tmux_is_not_taken_on_its_word() {
        // What tmux 3.4 built with Sixel answers on a terminal that has none.
        let answer = probe::parse(b"\x1bP>|tmux 3.4\x1b\\\x1b[?1;2;4c");
        assert!(answer.complete && answer.sixel);
        let env = environment(&[("TMUX", "/tmp/t"), ("TERM", "tmux-256color")]);
        let mut caps = detect_with(&env, UNIX);
        confirm(&mut caps, Some(&answer));
        assert!(!caps.sixel);
        assert_eq!(crate::graphics::protocol_with(&caps, None), None);
        // Over ssh from inside tmux there is only the version to tell by.
        let mut caps = detect_with(&environment(&[("TERM", "screen")]), UNIX);
        confirm(&mut caps, Some(&answer));
        assert!(!caps.sixel);
        // TERN_GRAPHICS still has the last word.
        assert_eq!(
            crate::graphics::protocol_with(&caps, Some("sixel")),
            Some(crate::Protocol::Sixel)
        );
    }

    #[test]
    fn terminals_that_would_print_the_kitty_question_are_not_asked_it() {
        let ask = |pairs: &[(&str, &str)], host| may_ask_kitty(&environment(pairs), host);
        assert!(!ask(&[], WINDOWS));
        assert!(!ask(&[("TERM", "linux")], UNIX));
        assert!(!ask(&[("TERM_PROGRAM", "Apple_Terminal")], UNIX));
        assert!(ask(&[("WT_SESSION", "x")], WINDOWS));
        assert!(ask(&[], CONPTY));
        assert!(ask(&[("TERM", "xterm-256color")], UNIX));
        // tmux and screen keep the question as a title.
        let inside = [("TMUX", "/tmp/t"), ("TERM", "xterm-256color")];
        assert!(!ask(&inside, UNIX));
        assert!(!ask(&[("TERM", "tmux-256color")], UNIX));
        assert!(!ask(&[("TERM", "screen")], UNIX));
        // Kitty started from a shell that runs inside tmux.
        assert!(ask(&[("TMUX", "/tmp/t"), ("TERM", "xterm-kitty")], UNIX));
    }

    #[test]
    fn the_cache_keeps_the_answers_and_reads_files_from_before_them() {
        let file = CapsFile {
            ident: "x".into(),
            caps: Caps {
                cell_pixels: Some((9, 18)),
                ..Caps::default()
            },
            answer: Some(Answer {
                complete: true,
                sixel: true,
                cell: Some((9, 18)),
                area: Some((900, 450)),
                largest: Some((1000, 1000)),
                version: Some("x".into()),
                ..Answer::default()
            }),
        };
        let text = toml::to_string_pretty(&file).unwrap();
        assert_eq!(toml::from_str::<CapsFile>(&text).unwrap(), file);
        let old = "ident = \"x\"\n[caps]\nterminal = \"t\"\ntruecolor = true\ncolor256 = true\n\
                   sync_output = true\nsixel = false\nkitty_graphics = false\niterm2_images = false\n\
                   key_release = true\n[caps.glyphs]\n";
        let read: CapsFile = toml::from_str(old).unwrap();
        assert_eq!((read.answer, read.caps.cell_pixels), (None, None));
    }

    #[test]
    fn glyph_test_completes_at_once() {
        let mut g = Glyphs::default();
        assert!(!g.is_complete());
        for set in GlyphSet::ALL {
            g.set(set, true);
        }
        assert!(g.is_complete());
        assert_eq!(g.get(GlyphSet::Braille), Some(true));
    }
}
