//! The threads that carry what a decoder gives: pictures to the player, samples to the mixer.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use te_audio::{FileDecoder, StreamWriter};

use crate::Tools;
use crate::probe::{MOST_PIXELS, Seeking, restrictions};
use crate::process::{Process, input_name};

/// Samples per second asked of `ffmpeg`.
pub(crate) const SAMPLE_RATE: u32 = 48_000;
/// Pictures decoded ahead of time.
pub(crate) const AHEAD: usize = 3;
/// Stereo frames handed to the mixer at a time.
const PIECE: usize = 2048;

/// One picture: its number since the decoder started, and RGB bytes.
pub(crate) type RawPicture = (u64, Vec<u8>);

/// Seconds decoded ahead of a place that cannot be gone to directly: more than the time between
/// two pictures that stand on their own, which encoders keep to about 10 s.
const LEAD: f64 = 20.0;

/// What both decoders are given up to their file, and the time of what they read from which their
/// output is wanted, if they are to leave out what comes before it.
fn before_input(path: &Path, start: f64, seeking: Seeking) -> (Vec<OsString>, Option<f64>) {
    let mut args: Vec<OsString> = vec!["-nostdin".into()];
    args.extend(restrictions("file,pipe"));
    args.push("-max_pixels".into());
    args.push(MOST_PIXELS.to_string().into());
    let (mut jump, mut from) = (0.0, None);
    if start > 0.0 {
        match seeking {
            Seeking::Direct => jump = start,
            Seeking::Before { zero } => {
                // The times of the file are kept as they are, so the place is known by them.
                args.push("-copyts".into());
                jump = start - LEAD;
                from = Some(zero + start);
            }
            Seeking::FromTheStart => from = Some(start),
        }
    }
    if jump > 0.0 {
        args.push("-ss".into());
        args.push(format!("{jump:.6}").into());
    }
    args.push("-i".into());
    args.push(input_name(path));
    (args, from)
}

/// What `ffmpeg` is asked for the pictures of `stream` from `start` seconds on, `fps` of them per
/// second of the file, at `width` x `height`.
pub(crate) fn picture_args(
    path: &Path,
    stream: u64,
    start: f64,
    seeking: Seeking,
    fps: f64,
    (width, height): (u32, u32),
) -> Vec<OsString> {
    let (mut args, from) = before_input(path, start, seeking);
    let trim = from.map_or_else(String::new, |at| {
        format!("trim=start={at:.6},setpts=PTS-({at:.6})/TB,")
    });
    let filter =
        format!("{trim}fps=fps={fps:.6}:start_time=0,scale={width}:{height}:flags=bicubic");
    let map = format!("0:{stream}");
    for arg in [
        "-map", &map, "-an", "-sn", "-dn", "-vf", &filter, "-pix_fmt", "rgb24", "-f", "rawvideo",
        "pipe:1",
    ] {
        args.push(arg.into());
    }
    args
}

/// What `ffmpeg` is asked for the sound of `stream` from `start` seconds on, played `speed` times
/// as fast at the same tone.
pub(crate) fn sound_args(
    path: &Path,
    stream: u64,
    start: f64,
    seeking: Seeking,
    speed: f64,
) -> Vec<OsString> {
    let (mut args, from) = before_input(path, start, seeking);
    let mut filter = from.map_or_else(String::new, |at| {
        format!("atrim=start={at:.6},asetpts=PTS-({at:.6})/TB,")
    });
    filter.push_str(&format!("aresample={SAMPLE_RATE}:async=1:first_pts=0"));
    // One `atempo` changes the speed by half at the least.
    let mut left = speed;
    while left < 0.5 {
        filter.push_str(",atempo=0.5");
        left /= 0.5;
    }
    if (left - 1.0).abs() > 1e-9 {
        filter.push_str(&format!(",atempo={left:.6}"));
    }
    let map = format!("0:{stream}");
    let rate = SAMPLE_RATE.to_string();
    for arg in [
        "-map", &map, "-vn", "-sn", "-dn", "-af", &filter, "-ac", "2", "-ar", &rate, "-f", "f32le",
        "pipe:1",
    ] {
        args.push(arg.into());
    }
    args
}

/// Starts decoding pictures. The thread that calls this must outlive the program.
pub(crate) fn pictures(
    tools: &Tools,
    args: &[OsString],
    (width, height): (u32, u32),
) -> io::Result<(Process, Receiver<RawPicture>)> {
    let (process, mut output) = Process::start(&tools.ffmpeg, args)?;
    let (send, pictures) = mpsc::sync_channel(AHEAD);
    let size = width as usize * height as usize * 3;
    thread::Builder::new()
        .name("te-media-pictures".into())
        .spawn(move || {
            for number in 0.. {
                let mut picture = vec![0; size];
                // A picture cut short is the end too.
                if output.read_exact(&mut picture).is_err() || send.send((number, picture)).is_err()
                {
                    break;
                }
            }
        })?;
    Ok((process, pictures))
}

/// Starts decoding sound into `writer`. The thread that calls this must outlive the program.
pub(crate) fn sound(tools: &Tools, args: &[OsString], writer: StreamWriter) -> io::Result<Process> {
    let (process, output) = Process::start(&tools.ffmpeg, args)?;
    thread::Builder::new()
        .name("te-media-sound".into())
        .spawn(move || carry_samples(output, &writer))?;
    Ok(process)
}

/// Reads stereo `f32le` samples until the end.
fn carry_samples(mut input: impl Read, writer: &StreamWriter) {
    let mut bytes = vec![0u8; PIECE * 8];
    let mut held = 0;
    let mut frames = Vec::with_capacity(PIECE);
    loop {
        match input.read(&mut bytes[held..]) {
            Ok(0) => return,
            Ok(n) => held += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
        let (whole, _) = bytes[..held].as_chunks::<8>();
        frames.clear();
        frames.extend(whole.iter().map(|&[a, b, c, d, e, f, g, h]| {
            [
                f32::from_le_bytes([a, b, c, d]),
                f32::from_le_bytes([e, f, g, h]),
            ]
        }));
        if !writer.push(&frames) {
            return;
        }
        let used = frames.len() * 8;
        bytes.copy_within(used..held, 0);
        held -= used;
    }
}

/// Starts carrying the samples of a file decoded here, from `start` seconds on.
pub(crate) fn built_in(mut file: FileDecoder, start: f64, writer: StreamWriter) -> io::Result<()> {
    thread::Builder::new()
        .name("te-media-sound".into())
        .spawn(move || {
            let skip = (start * f64::from(file.rate())) as u64;
            for _ in 0..skip {
                if file.frame().is_none() {
                    return;
                }
            }
            let mut frames = Vec::with_capacity(PIECE);
            loop {
                frames.clear();
                frames.extend(std::iter::from_fn(|| file.frame()).take(PIECE));
                if frames.is_empty() || !writer.push(&frames) {
                    return;
                }
            }
        })?;
    Ok(())
}
