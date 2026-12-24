//! Asking `ffprobe` what a file holds.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::process::{Process, input_name};
use crate::{FORMATS, MediaError, Tools, printable};

/// How long `ffprobe` is given for one file.
const TIMEOUT: Duration = Duration::from_secs(20);
/// Most of its answer that is read.
const MOST_ANSWER: u64 = 1 << 20;
/// Largest picture that is decoded, in pixels: more than 8K.
pub(crate) const MOST_PIXELS: u64 = 40_000_000;
/// Largest single piece of memory `ffmpeg` may ask for.
pub(crate) const MOST_ALLOCATION: u64 = 512 << 20;

/// The pictures of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    /// Its stream in the file.
    pub(crate) stream: u64,
    /// Width in square pixels, as it is to be shown (turned, if the file says so).
    pub width: u32,
    /// Height in square pixels, as it is to be shown.
    pub height: u32,
    /// Frames per second.
    pub fps: f64,
    /// The name of the codec.
    pub codec: String,
    /// Where the pictures end, in seconds from the start of the file, if it says. A file may hold
    /// more sound than pictures.
    pub(crate) end: Option<f64>,
}

/// How a place in a file is found.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) enum Seeking {
    /// `ffmpeg` goes straight there.
    #[default]
    Direct,
    /// Going straight there lands on pictures that cannot be decoded on their own (MPEG
    /// transport and program streams, OGG): `ffmpeg` goes some way before it and what comes until
    /// the place is left out. `zero` is the time the file gives to its own start.
    Before { zero: f64 },
    /// A bare stream, which says no times: it is decoded from its start.
    FromTheStart,
}

/// The sound of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioInfo {
    /// Its stream in the file.
    pub(crate) stream: u64,
    /// The name of the codec.
    pub codec: String,
}

/// What a file holds: one stream of pictures, one of sound, or both.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Info {
    /// Length in seconds, if the file says.
    pub duration: Option<f64>,
    /// The pictures. The cover of a piece of music is not counted.
    pub video: Option<VideoInfo>,
    /// The sound.
    pub audio: Option<AudioInfo>,
    /// How a place in it is found.
    pub(crate) seeking: Seeking,
}

/// The options that limit what `ffmpeg` and `ffprobe` may do with a file.
pub(crate) fn restrictions(protocols: &str) -> Vec<OsString> {
    [
        "-hide_banner",
        "-loglevel",
        "error",
        "-max_alloc",
        &MOST_ALLOCATION.to_string(),
        "-protocol_whitelist",
        protocols,
        "-format_whitelist",
        FORMATS,
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

/// Asks what `path`, an absolute path, holds.
pub(crate) fn probe(tools: &Tools, path: &Path, shown: &str) -> Result<Info, MediaError> {
    let unreadable = |why: String| MediaError::Unreadable(format!("{shown}: {why}"));
    let mut args = restrictions("file");
    for arg in [
        "-show_entries",
        "format=format_name,start_time,duration:stream=index,codec_type,codec_name,width,height,\
         sample_aspect_ratio,avg_frame_rate,r_frame_rate,start_time,duration:\
         stream_tags=DURATION:stream_disposition=attached_pic:stream_side_data=rotation",
        "-of",
        "json",
        "-i",
    ] {
        args.push(arg.into());
    }
    args.push(input_name(path));
    // Started here, not on the reading thread: the program ends with the thread that starts it.
    let (mut process, output) = Process::start(&tools.ffprobe, &args)
        .map_err(|e| unreadable(format!("ffprobe could not be run: {e}")))?;
    let (send, answer) = mpsc::channel();
    thread::spawn(move || {
        let mut text = Vec::new();
        let read = output.take(MOST_ANSWER).read_to_end(&mut text);
        let _ = send.send(read.map(|_| text));
    });
    let text = match answer.recv_timeout(TIMEOUT) {
        Ok(Ok(text)) => text,
        _ => return Err(unreadable("ffprobe did not answer".into())),
    };
    let why = process.stop();
    // Said rather than played as if it held only sound.
    if let Some((width, height)) = too_large(&text) {
        return Err(unreadable(format!(
            "its pictures are {width} x {height}: more than {} million pixels are not decoded",
            MOST_PIXELS / 1_000_000
        )));
    }
    let info = read(&text).unwrap_or_default();
    if info.video.is_none() && info.audio.is_none() {
        // What ffprobe says starts with the name it was given, which is already in the message.
        let why = why.map(|line| {
            let line = line.rsplit_once(": ").map_or(line.as_str(), |(_, end)| end);
            format!(" ({line})")
        });
        return Err(unreadable(format!(
            "not a video or a sound that can be played{}",
            why.unwrap_or_default()
        )));
    }
    Ok(info)
}

/// A number that ffprobe writes as a number or as text.
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}

/// A ratio such as `30000/1001` or `4:3`.
fn ratio(value: &Value) -> Option<f64> {
    let (a, b) = value.as_str()?.split_once(['/', ':'])?;
    let ratio = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

/// The size of the pictures, if they are more than are decoded.
fn too_large(text: &[u8]) -> Option<(u64, u64)> {
    let all: Value = serde_json::from_slice(text).ok()?;
    let pictures = all["streams"].as_array()?.iter().find(|stream| {
        stream["codec_type"] == "video" && stream["disposition"]["attached_pic"] != 1
    })?;
    let side = |name: &str| number(&pictures[name]).filter(|&side| side >= 1.0);
    let (width, height) = (side("width")? as u64, side("height")? as u64);
    (width.saturating_mul(height) > MOST_PIXELS).then_some((width, height))
}

/// A time such as `00:01:02.500000000`.
fn timestamp(value: &Value) -> Option<f64> {
    let mut seconds = 0.0;
    for part in value.as_str()?.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    seconds.is_finite().then_some(seconds)
}

fn read(text: &[u8]) -> Option<Info> {
    let all: Value = serde_json::from_slice(text).ok()?;
    let mut info = Info {
        duration: number(&all["format"]["duration"]).filter(|&d| d > 0.0),
        ..Info::default()
    };
    let zero = number(&all["format"]["start_time"]).unwrap_or(0.0);
    info.seeking = match all["format"]["format_name"].as_str() {
        Some("mpegts" | "mpeg" | "ogg") => Seeking::Before { zero },
        Some("h264" | "hevc" | "m4v" | "mpegvideo") => Seeking::FromTheStart,
        _ => Seeking::Direct,
    };
    for stream in all["streams"].as_array()? {
        let Some(index) = stream["index"].as_u64() else {
            continue;
        };
        let codec = printable(stream["codec_name"].as_str().unwrap_or("unknown"));
        match stream["codec_type"].as_str() {
            Some("audio") if info.audio.is_none() => {
                info.audio = Some(AudioInfo {
                    stream: index,
                    codec,
                });
            }
            Some("video") if info.video.is_none() && stream["disposition"]["attached_pic"] != 1 => {
                info.video = video(stream, index, codec, zero);
            }
            _ => {}
        }
    }
    Some(info)
}

fn video(stream: &Value, index: u64, codec: String, zero: f64) -> Option<VideoInfo> {
    let side = |name: &str| {
        let side = number(&stream[name])?;
        (1.0..=65_535.0).contains(&side).then_some(side)
    };
    let (mut width, mut height) = (side("width")?, side("height")?);
    if (width * height) as u64 > MOST_PIXELS {
        return None;
    }
    // Pixels that are not square.
    let shape = ratio(&stream["sample_aspect_ratio"]).unwrap_or(1.0);
    width = (width * shape.clamp(0.1, 10.0)).round().max(1.0);
    let turned = stream["side_data_list"].as_array().is_some_and(|list| {
        list.iter()
            .filter_map(|data| number(&data["rotation"]))
            .any(|angle| (angle.rem_euclid(180.0) - 90.0).abs() < 1.0)
    });
    if turned {
        std::mem::swap(&mut width, &mut height);
    }
    let fps = ratio(&stream["avg_frame_rate"])
        .or_else(|| ratio(&stream["r_frame_rate"]))
        .unwrap_or(25.0);
    // The stream's own length, or the tag that Matroska files carry instead.
    let end = number(&stream["duration"])
        .map(|length| number(&stream["start_time"]).unwrap_or(zero) - zero + length)
        .or_else(|| timestamp(&stream["tags"]["DURATION"]))
        .filter(|&end| end > 0.0);
    Some(VideoInfo {
        stream: index,
        width: width as u32,
        height: height as u32,
        fps: fps.clamp(1.0, 1000.0),
        codec,
        end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_of_ffprobe_is_read() {
        let text = br#"{"streams": [
            {"index": 0, "codec_type": "video", "codec_name": "png", "width": 600, "height": 600,
             "disposition": {"attached_pic": 1}},
            {"index": 1, "codec_type": "video", "codec_name": "h264", "width": 720, "height": 576,
             "sample_aspect_ratio": "16:15", "avg_frame_rate": "25/1",
             "side_data_list": [{"rotation": -90}]},
            {"index": 2, "codec_type": "audio", "codec_name": "aac"}],
            "format": {"duration": "12.5"}}"#;
        let info = read(text).unwrap();
        assert_eq!(info.duration, Some(12.5));
        let video = info.video.unwrap();
        assert_eq!((video.stream, video.width, video.height), (1, 576, 768));
        assert_eq!(video.fps, 25.0);
        assert_eq!(info.audio.unwrap().stream, 2);
    }

    #[test]
    fn how_to_seek_and_where_the_pictures_end_are_read() {
        let file = |format: &str, stream: &str| {
            format!(
                r#"{{"streams": [{{"index": 0, "codec_type": "video", "width": 4, "height": 2{stream}}}],
                    "format": {{"format_name": "{format}", "start_time": "1.5"}}}}"#
            )
        };
        let read = |format, stream| read(file(format, stream).as_bytes()).unwrap();
        for format in ["mpegts", "mpeg", "ogg"] {
            assert_eq!(read(format, "").seeking, Seeking::Before { zero: 1.5 });
        }
        assert_eq!(read("h264", "").seeking, Seeking::FromTheStart);
        assert_eq!(read("matroska,webm", "").seeking, Seeking::Direct);
        let end = |stream| read("mpegts", stream).video.unwrap().end;
        assert_eq!(
            end(r#", "start_time": "2.0", "duration": "3.0""#),
            Some(3.5)
        );
        assert_eq!(
            end(r#", "tags": {"DURATION": "00:01:02.500000000"}"#),
            Some(62.5)
        );
        assert_eq!(end(""), None);
    }

    #[test]
    fn nonsense_from_ffprobe_is_left_out() {
        for text in [
            &b"not json"[..],
            b"{}",
            br#"{"streams": [{"index": 0, "codec_type": "video", "width": 1e9, "height": 2}]}"#,
            br#"{"streams": [{"index": 0, "codec_type": "video", "width": 60000, "height": 60000}]}"#,
            br#"{"streams": [{"codec_type": "audio"}], "format": {"duration": "nan"}}"#,
        ] {
            let info = read(text).unwrap_or_default();
            assert_eq!(info, Info::default(), "{}", String::from_utf8_lossy(text));
        }
        let text = br#"{"streams": [{"index": 0, "codec_type": "video", "width": 4, "height": 2,
            "avg_frame_rate": "0/0", "r_frame_rate": "1/0"}]}"#;
        assert_eq!(read(text).unwrap().video.unwrap().fps, 25.0);
    }
}
