//! Sounds and music read from files, good and bad.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::{Temp, assert_close, listen, peak, upward_crossings, wav};
use te_audio::{Audio, PlayOptions, Sound};

const RATE: u32 = 1000;

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

/// A WAV whose every sample is `value`.
fn flat(name: &str, value: f32, frames: usize) -> Temp {
    let samples = vec![(value * 32768.0) as i16; frames];
    Temp::new(name, &wav(RATE, 1, &samples))
}

#[test]
fn a_wav_is_read_sample_by_sample() {
    let file = Temp::new("two.wav", &wav(RATE, 2, &[16384, -16384, 8192, 0]));
    let sound = Sound::load(&file.0).unwrap();
    assert_eq!(sound.duration(), 0.002);
    let audio = Audio::offline(RATE);
    sound.play(&audio);
    let (left, right) = listen(&audio, 3);
    assert_close(&left, &[0.5, 0.25, 0.0]);
    assert_close(&right, &[-0.5, 0.0, 0.0]);
}

#[test]
fn ogg_mp3_and_flac_are_read() {
    // Each holds a quarter of a second of a 441 Hz square wave at half volume.
    for name in ["tone.ogg", "tone.mp3", "tone.flac"] {
        let sound = Sound::load(data(name)).unwrap();
        // MP3 pads the ends a little.
        assert!(
            (0.24..0.36).contains(&sound.duration()),
            "{name}: {}",
            sound.duration()
        );
        let audio = Audio::offline(22_050);
        sound.play(&audio);
        let (left, _) = listen(&audio, 5000);
        let middle = &left[1000..4000];
        let crossings = upward_crossings(middle);
        assert!((55..=66).contains(&crossings), "{name}: {crossings}");
        assert!(
            (0.3..0.8).contains(&peak(middle)),
            "{name}: {}",
            peak(middle)
        );

        let music = Audio::offline(22_050);
        music.music().play(data(name), false, 0.0).unwrap();
        let (left, _) = listen(&music, 5000);
        let crossings = upward_crossings(&left[1000..4000]);
        assert!((55..=66).contains(&crossings), "{name}: {crossings}");
    }
}

/// The encoder pads the end of an Ogg with whole blocks, and the file says where the sound ends.
/// Left in, the padding is a gap in every turn of a loop.
#[test]
fn an_ogg_is_as_long_as_it_declares() {
    // `tone.ogg` has all its sound in one page and `pages.ogg` in several.
    for (name, frames) in [("tone.ogg", 5512), ("pages.ogg", 5513)] {
        let sound = Sound::load(data(name)).unwrap();
        let got = (sound.duration() * 22_050.0).round() as usize;
        assert_eq!(got, frames, "{name}");

        // Looped, as a sound and as music, each turn is the first one again.
        let looped = PlayOptions {
            looping: true,
            ..PlayOptions::default()
        };
        let audio = Audio::offline(22_050);
        sound.play_with(&audio, looped);
        let (as_sound, _) = listen(&audio, frames * 3);
        let audio = Audio::offline(22_050);
        audio.music().play(data(name), true, 0.0).unwrap();
        let (as_music, _) = listen(&audio, frames * 3);
        for (how, out) in [("sound", as_sound), ("music", as_music)] {
            assert!(
                out[..frames] == out[frames..frames * 2] && out[..frames] == out[frames * 2..],
                "{name} as {how}"
            );
        }

        // Played once as music, nothing comes after its end.
        let audio = Audio::offline(22_050);
        audio.music().play(data(name), false, 0.0).unwrap();
        let (out, _) = listen(&audio, frames + 200);
        assert!(peak(&out[frames - 50..frames]) > 0.1, "{name}");
        assert_eq!(peak(&out[frames..]), 0.0, "{name}");
    }
}

#[test]
fn music_plays_once_or_loops() {
    let file = Temp::new("steps.wav", &wav(RATE, 1, &[16384, 8192, -8192]));
    let audio = Audio::offline(RATE);
    audio.music().play(&file.0, false, 0.0).unwrap();
    assert!(audio.music().is_playing());
    assert_close(&listen(&audio, 5).0, &[0.5, 0.25, -0.25, 0.0, 0.0]);
    assert!(!audio.music().is_playing());

    audio.music().play(&file.0, true, 0.0).unwrap();
    assert_close(
        &listen(&audio, 7).0,
        &[0.5, 0.25, -0.25, 0.5, 0.25, -0.25, 0.5],
    );
    assert!(audio.music().is_playing());
}

#[test]
fn music_in_memory_plays_the_same() {
    let bytes: Arc<[u8]> = wav(RATE, 1, &[16384, 8192]).into();
    let audio = Audio::offline(RATE);
    audio.music().play_bytes(bytes, true, 0.0).unwrap();
    assert_close(&listen(&audio, 4).0, &[0.5, 0.25, 0.5, 0.25]);
}

#[test]
fn music_fades_in_and_out() {
    let file = flat("fade.wav", 0.5, 50);
    let audio = Audio::offline(RATE);
    audio.music().play(&file.0, true, 0.1).unwrap();
    let (up, _) = listen(&audio, 200);
    assert_close(&[up[0], up[50], up[100], up[199]], &[0.0, 0.25, 0.5, 0.5]);
    audio.music().stop(0.1);
    assert!(!audio.music().is_playing());
    let (down, _) = listen(&audio, 200);
    assert_close(&[down[0], down[50], down[101]], &[0.5, 0.25, 0.0]);
    assert_eq!(peak(&down[101..]), 0.0);
}

#[test]
fn a_new_piece_takes_over_from_the_old_one() {
    let first = flat("first.wav", 0.5, 50);
    let second = flat("second.wav", -0.25, 50);
    let audio = Audio::offline(RATE);
    audio.music().play(&first.0, true, 0.0).unwrap();
    listen(&audio, 10);
    audio.music().play(&second.0, true, 0.1).unwrap();
    let (mix, _) = listen(&audio, 150);
    assert_close(&[mix[0], mix[50], mix[120]], &[0.5, 0.125, -0.25]);
    // With no fade the change is immediate, however many were fading.
    audio.music().play(&first.0, true, 0.0).unwrap();
    assert_close(&listen(&audio, 1).0, &[0.5]);
}

#[test]
fn music_has_its_own_volume_and_bus() {
    let file = flat("volume.wav", 0.5, 50);
    let audio = Audio::offline(RATE);
    audio.music().play(&file.0, true, 0.0).unwrap();
    audio.music().set_volume(0.5);
    assert_close(&listen(&audio, 1).0, &[0.25]);
    audio.bus("music").unwrap().set_volume(0.5);
    assert_close(&listen(&audio, 1).0, &[0.125]);
    audio.bus("master").unwrap().set_volume(0.0);
    assert_close(&listen(&audio, 1).0, &[0.0]);
    audio.bus("master").unwrap().set_volume(1.0);
    audio.bus("sfx").unwrap().set_volume(0.0);
    assert_close(&listen(&audio, 1).0, &[0.125]);
    assert_eq!(audio.music().volume(), 0.5);
}

#[test]
fn a_piece_that_cannot_be_played_leaves_the_old_one_on() {
    let file = flat("stays.wav", 0.5, 50);
    let junk = Temp::new("junk.ogg", b"this is not music at all");
    let audio = Audio::offline(RATE);
    audio.music().play(&file.0, true, 0.0).unwrap();
    for wrong in [&junk.0, &PathBuf::from("no-such-file.ogg")] {
        let error = audio
            .music()
            .play(wrong, true, 0.0)
            .unwrap_err()
            .to_string();
        assert!(error.contains(&*wrong.to_string_lossy()), "{error}");
    }
    assert!(audio.music().is_playing());
    assert_close(&listen(&audio, 1).0, &[0.5]);
}

#[test]
fn what_is_not_an_ordinary_file_is_refused_at_once() {
    let audio = Audio::offline(RATE);
    let mut wrong = vec![std::env::temp_dir()];
    if cfg!(unix) {
        wrong.push("/dev/zero".into());
        wrong.push("/dev/urandom".into());
    }
    for path in wrong {
        let error = Sound::load(&path).unwrap_err().to_string();
        assert!(error.contains("not a file"), "{error}");
        assert!(audio.music().play(&path, true, 0.0).is_err());
    }
}

/// The same numbers on every run.
fn random(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// Damaged files give an error or some noise: never a panic, an endless wait or a huge allocation.
#[test]
fn damaged_files_are_survived() {
    let good = [
        wav(
            8000,
            2,
            &(0..400).map(|i| (i * 97) as i16).collect::<Vec<_>>(),
        ),
        std::fs::read(data("tone.ogg")).unwrap(),
        std::fs::read(data("tone.mp3")).unwrap(),
        std::fs::read(data("tone.flac")).unwrap(),
    ];
    let mut seed = 0x1234_5678_9abc_def1;
    let audio = Audio::offline(8000);
    let mut out = vec![0.0; 1600];
    for round in 0..1200 {
        let mut bytes = good[round % good.len()].clone();
        match round % 3 {
            // A few bytes changed, mostly in the headers.
            0 => {
                for _ in 0..1 + random(&mut seed) % 8 {
                    let reach = if random(&mut seed).is_multiple_of(4) {
                        bytes.len()
                    } else {
                        bytes.len().min(96)
                    };
                    let at = random(&mut seed) as usize % reach;
                    bytes[at] = random(&mut seed) as u8;
                }
            }
            // Cut short.
            1 => bytes.truncate(random(&mut seed) as usize % bytes.len()),
            // A run of one extreme value, which makes sizes and rates absurd.
            _ => {
                let at = random(&mut seed) as usize % bytes.len().min(64);
                let value = if random(&mut seed).is_multiple_of(2) {
                    0xff
                } else {
                    0
                };
                for byte in bytes.iter_mut().skip(at).take(4) {
                    *byte = value;
                }
            }
        }
        let t0 = std::time::Instant::now();
        if let Ok(sound) = Sound::from_bytes(bytes.clone()) {
            sound.play(&audio);
        }
        let t1 = std::time::Instant::now();
        let _ = audio.music().play_bytes(bytes.into(), round % 2 == 0, 0.0);
        let t2 = std::time::Instant::now();
        audio.render(&mut out);
        let t3 = std::time::Instant::now();
        if (t3 - t0).as_millis() > 100 {
            eprintln!(
                "round {round}: kind {} fmt {} load {:?} music {:?} render {:?}",
                round % 3,
                round % 4,
                t1 - t0,
                t2 - t1,
                t3 - t2
            );
        }
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }
    for empty in [Vec::new(), wav(8000, 1, &[]), vec![0; 4096]] {
        assert!(Sound::from_bytes(empty).is_err());
    }
}

#[test]
fn an_empty_piece_that_loops_does_not_hang() {
    let audio = Audio::offline(RATE);
    let empty: Arc<[u8]> = wav(RATE, 1, &[]).into();
    let _ = audio.music().play_bytes(empty, true, 0.0);
    assert_eq!(peak(&listen(&audio, 100).0), 0.0);
    assert!(!audio.music().is_playing());
}

#[test]
fn a_tiny_loop_and_an_absurd_rate_do_not_stall_the_mixer() {
    let started = std::time::Instant::now();
    let audio = Audio::offline(8000);
    // One sample, looped: it must not be opened again for every sample.
    let tiny: Arc<[u8]> = wav(384_000, 1, &[16384]).into();
    audio.music().play_bytes(tiny, true, 0.0).unwrap();
    assert_close(&listen(&audio, 8000).0[7990..], &[0.5; 10]);
    for rate in [999, 400_000, u32::MAX / 4] {
        let absurd: Arc<[u8]> = wav(rate, 1, &[0; 16]).into();
        assert!(
            audio.music().play_bytes(absurd, true, 0.0).is_err(),
            "{rate}"
        );
    }
    assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
}

#[test]
fn a_piece_longer_than_what_is_kept_loops_too() {
    // 40,000 frames: more than are held decoded, so the piece is decoded again.
    let samples: Vec<i16> = (0..40_000)
        .map(|i| if i < 20_000 { 16384 } else { -16384 })
        .collect();
    let file = Temp::new("long.wav", &wav(8000, 1, &samples));
    let audio = Audio::offline(8000);
    audio.music().play(&file.0, true, 0.0).unwrap();
    let (out, _) = listen(&audio, 100_000);
    assert_close(
        &[
            out[0],
            out[19_999],
            out[20_000],
            out[39_999],
            out[40_000],
            out[80_001],
        ],
        &[0.5, 0.5, -0.5, -0.5, 0.5, 0.5],
    );
}

/// A save in progress, or a file taken away, must not silence the music the next time it loops.
#[test]
fn a_loop_goes_on_whatever_happens_to_its_file() {
    // More than are held decoded, so that the piece is decoded again.
    let samples: Vec<i16> = (0..40_000)
        .map(|i| if i < 20_000 { 16384 } else { -16384 })
        .collect();
    let whole = wav(8000, 1, &samples);
    for (name, left) in [("gone.wav", None), ("half.wav", Some(&whole[..100]))] {
        let file = Temp::new(name, &whole);
        let audio = Audio::offline(8000);
        audio.music().play(&file.0, true, 0.0).unwrap();
        listen(&audio, 8000);
        match left {
            Some(bytes) => std::fs::write(&file.0, bytes).unwrap(),
            None => std::fs::remove_file(&file.0).unwrap(),
        }
        let (out, _) = listen(&audio, 100_000);
        assert!(audio.music().is_playing(), "{name}");
        // Frames 80,000 and 100,000 of the piece: the start of its third turn and the middle.
        assert_close(&[out[72_000], out[92_000]], &[0.5, -0.5]);
    }
}
