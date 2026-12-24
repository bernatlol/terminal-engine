//! Video and audio for Terminal Engine, decoded by `ffmpeg` running as another program.
//!
//! [`Player::open`] plays a file: the pictures come from `ffmpeg` as raw frames of the size asked
//! for, and the sound goes to `te-audio` as samples. The sound is the clock: the picture shown is
//! the one that belongs to the samples the mixer has taken, and pictures that come too late are
//! dropped. Without sound the clock is the one the caller passes to [`Player::update`].
//!
//! Without `ffmpeg`, WAV, OGG Vorbis, MP3 and FLAC files still play, through `te-audio`'s own
//! decoders.
//!
//! Files may come from anywhere. `ffmpeg` is given an absolute `file:` name, may open nothing but
//! files, and only reads the formats of [`FORMATS`], none of which names other files to open. See
//! `docs/decisions/020-multimedia.md`.

mod clock;
mod decode;
mod player;
mod probe;
mod process;
mod tools;

use std::fmt;

pub use player::{Player, Stats};
pub use probe::{AudioInfo, Info, VideoInfo};
pub use tools::Tools;

/// The demuxers `ffmpeg` may use: files that hold their own sound and pictures. Playlists and the
/// like (`concat`, `hls`, `dash`, `sdp`, sequences of numbered pictures) are not among them.
pub const FORMATS: &str = "mov,matroska,avi,flv,mpeg,mpegts,mpegvideo,ogg,wav,w64,aiff,au,caf,mp3,\
                           flac,aac,ac3,eac3,asf,amr,ape,wv,tta,nut,ivf,h264,hevc,m4v,\
                           yuv4mpegpipe";

/// What to tell someone who lacks `ffmpeg`.
pub const INSTALL_HELP: &str = "install it (on Windows: winget install ffmpeg; on Debian or \
                                Ubuntu: sudo apt install ffmpeg), then open a new terminal";

/// Why a file cannot be played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    /// There is no such file.
    NotFound(String),
    /// Playing this file needs `ffmpeg`, which was not found.
    NeedsFfmpeg(String),
    /// It is not a file that can be played, or it is damaged.
    Unreadable(String),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MediaError::NotFound(name) => write!(f, "{name}: no such file"),
            MediaError::NeedsFfmpeg(name) => write!(
                f,
                "{name}: playing this file needs ffmpeg, which was not found: {INSTALL_HELP}"
            ),
            MediaError::Unreadable(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for MediaError {}

/// `text` with nothing in it that would act on a terminal: names of files and messages of `ffmpeg`
/// hold whatever the file's maker chose.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            let reorders = matches!(
                c,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            );
            if c.is_control() || reorders { '?' } else { c }
        })
        .collect()
}
