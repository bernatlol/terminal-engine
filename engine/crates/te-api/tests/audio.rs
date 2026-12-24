//! Sound, listened to without a sound card: headless runs move a mixer in memory, frame by frame.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use common::{Folder, headless};
use te_api::audio::{self, Sound, Synth};
use te_api::config::RunArgs;
use te_api::engine::Launch;
use te_api::mock::MockHost;
use te_api::project::Project;
use te_api::session::{self, Callbacks};
use te_api::{Arg, ErrorKind, Shared, node};

/// A mono WAV of `seconds` of a square wave at 8000 samples a second.
fn wav(seconds: f64) -> Vec<u8> {
    let samples = (seconds * 8000.0) as u32;
    let data = samples * 2;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&8000u32.to_le_bytes());
    out.extend_from_slice(&16000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for i in 0..samples {
        let v: i16 = if (i / 10) % 2 == 0 { 8000 } else { -8000 };
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn project(name: &str) -> Folder {
    let folder = Folder::new(name);
    folder.write("short.wav", wav(0.1));
    folder.write("long.wav", wav(2.0));
    folder.write("broken.wav", b"RIFF....WAVE nothing else");
    folder
}

fn engine_in(folder: &Folder, frames: u64) -> Shared {
    let mut launch = Launch::headless(Project::bare(folder.path()));
    launch.options.frames = Some(frames);
    Shared::new(launch)
}

/// Runs a window whose `update` gets the frame number.
fn run(shared: &Shared, update: impl Fn(&Shared, u64) + 'static) {
    let mut host = MockHost::new();
    let engine = shared.clone();
    let count = Cell::new(0);
    let update = MockHost::function("update", move |_, _| {
        update(&engine, count.get());
        count.set(count.get() + 1);
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    session::run(shared, &mut host, callbacks, RunArgs::default()).unwrap();
}

#[test]
fn sounds_play_and_end_with_the_frames_of_a_headless_run() {
    let folder = project("sound");
    let shared = engine_in(&folder, 40);
    let sound = Sound::load(&shared, "short.wav").unwrap();
    assert!(!audio::is_open(&shared), "loading opens no device");
    assert_eq!(sound.path(), "short.wav");

    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let voice = Rc::new(RefCell::new(None));
    let kept = voice.clone();
    run(&shared, move |shared, frame| {
        if frame == 2 {
            *kept.borrow_mut() = Some(sound.play(shared, 1.0, 1.0, false, 0.0));
        }
        log.borrow_mut().push(audio::voices(shared));
    });
    let seen = seen.borrow();
    assert_eq!(seen[1], 0);
    assert_eq!(seen[2], 1);
    assert_eq!(seen[6], 1, "0.1 s is six frames: {seen:?}");
    assert_eq!(seen[10], 0, "{seen:?}");
    assert!(!voice.borrow().as_ref().unwrap().is_playing());
}

#[test]
fn a_voice_is_stopped_and_changed_while_it_plays() {
    let folder = project("voice");
    let shared = engine_in(&folder, 1);
    let sound = Sound::load(&shared, "long.wav").unwrap();
    let voice = sound.play(&shared, 0.7, 2.0, true, -0.5);
    assert_eq!((voice.volume(), voice.pitch()), (0.7, 2.0));
    voice.set_volume(0.3);
    voice.set_pitch(1.5);
    assert_eq!((voice.volume(), voice.pitch()), (0.3, 1.5));
    assert!(voice.is_playing());
    voice.stop();
    assert!(!voice.is_playing());
}

#[test]
fn hostile_numbers_are_brought_into_range() {
    let folder = project("hostile-sound");
    let shared = engine_in(&folder, 20);
    let sound = Sound::load(&shared, "short.wav").unwrap();
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300] {
        let voice = sound.play(&shared, x, x, false, x);
        assert!((0.0..=4.0).contains(&voice.volume()), "{x}");
        assert!((0.01..=100.0).contains(&voice.pitch()), "{x}");
        voice.set_volume(x);
        voice.set_pitch(x);
        assert!((0.0..=4.0).contains(&voice.volume()), "{x}");
        audio::beep(&shared, x, x, "square", x).unwrap();
        audio::set_music_volume(&shared, x);
        assert!((0.0..=4.0).contains(&audio::music_volume(&shared)));
        let bus = audio::bus("sfx").unwrap();
        bus.set_volume(&shared, x);
        assert!((0.0..=4.0).contains(&bus.volume(&shared)));
        let synth = Synth::new("saw", Some([x, x, x, x])).unwrap();
        synth.play(&shared, x, x).stop();
        audio::music_play(&shared, "short.wav", true, x).unwrap();
        audio::music_stop(&shared, x);
    }
    run(&shared, |_, _| {});
}

#[test]
fn files_that_are_missing_damaged_or_not_allowed() {
    let folder = project("bad-sound");
    let outside = Folder::new("bad-sound-outside");
    let away = outside.write("away.wav", wav(0.1));
    let shared = engine_in(&folder, 1);
    let kind = |path: &str| Sound::load(&shared, path).unwrap_err().kind;
    assert_eq!(kind("none.wav"), ErrorKind::FileNotFound);
    assert_eq!(kind("broken.wav"), ErrorKind::Value);
    assert_eq!(kind(away.to_str().unwrap()), ErrorKind::Permission);
    assert_eq!(kind(""), ErrorKind::Value);
    let music = |path: &str| {
        audio::music_play(&shared, path, true, 0.5)
            .unwrap_err()
            .kind
    };
    assert_eq!(music("none.wav"), ErrorKind::FileNotFound);
    assert_eq!(music(away.to_str().unwrap()), ErrorKind::Permission);

    // Music that cannot be played leaves what was on.
    audio::music_play(&shared, "long.wav", true, 0.0).unwrap();
    assert_eq!(music("broken.wav"), ErrorKind::Value);
    assert!(audio::music_playing(&shared));
}

#[test]
fn beeps_and_synth_notes() {
    let folder = project("synth");
    let shared = engine_in(&folder, 60);
    let note = Synth::new("triangle", Some([0.01, 0.01, 0.5, 0.1])).unwrap();
    for wave in ["square", "saw", "triangle", "noise"] {
        assert!(Synth::new(wave, None).is_ok());
    }
    let error = Synth::new("sine", None).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Value);
    assert!(error.message.contains("\"sine\""), "{error}");
    let error = audio::beep(&shared, 440.0, 0.1, "Square", 0.5).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Value);

    let voice = Rc::new(RefCell::new(None));
    let kept = voice.clone();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    run(&shared, move |shared, frame| {
        match frame {
            0 => {
                audio::beep(shared, 440.0, 0.1, "square", 0.5).unwrap();
                *kept.borrow_mut() = Some(note.play(shared, 220.0, 0.8));
            }
            30 => kept.borrow().as_ref().unwrap().stop(),
            _ => {}
        }
        log.borrow_mut().push(audio::voices(shared));
    });
    let seen = seen.borrow();
    assert_eq!(seen[0], 2);
    assert_eq!(seen[20], 1, "the beep is over, the note holds: {seen:?}");
    assert_eq!(seen[32], 1, "the release takes 0.1 s: {seen:?}");
    assert_eq!(seen[50], 0, "{seen:?}");
}

#[test]
fn music_fades_and_stops() {
    let folder = project("music");
    let shared = engine_in(&folder, 60);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    run(&shared, move |shared, frame| {
        match frame {
            0 => audio::music_play(shared, "long.wav", true, 0.5).unwrap(),
            10 => audio::music_stop(shared, 0.5),
            _ => {}
        }
        log.borrow_mut().push(audio::music_playing(shared));
    });
    let seen = seen.borrow();
    assert!(seen[0] && seen[9]);
    assert!(!seen[10] && !seen[59]);
}

#[test]
fn buses_have_their_own_volumes() {
    let folder = project("bus");
    let shared = engine_in(&folder, 1);
    for name in ["master", "music", "sfx"] {
        let bus = audio::bus(name).unwrap();
        assert_eq!(bus.volume(&shared), 1.0);
        bus.set_volume(&shared, 0.7);
        assert_eq!(bus.volume(&shared), 0.7);
    }
    audio::set_music_volume(&shared, 0.2);
    assert_eq!(audio::music_volume(&shared), 0.2);
    assert_eq!(audio::bus("music").unwrap().volume(&shared), 0.7);
    let error = audio::bus("voice").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Value);
}

#[test]
fn without_a_window_sounds_end_by_the_clock() {
    // A program that is not headless: the device of the system, or silence if there is none.
    let folder = project("clock");
    let mut launch = Launch::headless(Project::bare(folder.path()));
    launch.options.headless = false;
    let shared = Shared::new(launch);
    let sound = Sound::load(&shared, "short.wav").unwrap();
    let voice = sound.play(&shared, 0.0, 1.0, false, 0.0);
    for _ in 0..500 {
        if !voice.is_playing() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!voice.is_playing());
    assert_eq!(audio::voices(&shared), 0);
}

#[test]
fn a_headless_window_takes_over_from_the_device_and_keeps_the_volumes() {
    let folder = project("swap");
    let mut launch = headless(30);
    launch.project = Project::bare(folder.path());
    launch.options.headless = false;
    let shared = Shared::new(launch);
    audio::set_music_volume(&shared, 0.25);
    audio::bus("sfx").unwrap().set_volume(&shared, 0.5);
    let sound = Sound::load(&shared, "long.wav").unwrap();
    sound.play(&shared, 0.0, 1.0, true, 0.0);

    let mut host = MockHost::new();
    let engine = shared.clone();
    let update = MockHost::function("update", move |_, _| {
        assert_eq!(audio::voices(&engine), 0, "what was sounding stopped");
        assert_eq!(audio::music_volume(&engine), 0.25);
        assert_eq!(audio::bus("sfx").unwrap().volume(&engine), 0.5);
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    let args = RunArgs {
        headless: Some(true),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, callbacks, args).unwrap();
}

#[test]
fn the_nodes_of_the_tree_are_heard_until_the_window_closes() {
    let folder = project("nodes-sound");
    let shared = engine_in(&folder, 20);
    let mut source = te_scene::AudioSource::new("long.wav");
    source.looped = true;
    source.spatial = true;
    source.play();
    let node = node::create(&shared, "AudioSource", None, source);
    let mut host = MockHost::new();
    let root_object = MockHost::object("root");
    let root = host.node(&shared, &root_object, te_scene::Plain);
    let app = te_api::app::new_app(&shared, root.id(), RunArgs::default());
    let node_object = MockHost::object("source");
    node::add(
        &shared,
        &mut host,
        (root.id(), &root_object),
        (node.id(), &node_object),
    )
    .unwrap();

    let seen = Rc::new(Cell::new(0));
    let count = seen.clone();
    let engine = shared.clone();
    MockHost::method(&root_object, te_api::Virtual::Update, move |_, _| {
        count.set(audio::voices(&engine).max(count.get()));
        Ok(Arg::None)
    });
    session::run_app(&shared, &mut host, app, root_object).unwrap();
    assert_eq!(seen.get(), 1);
    // Stopped sounds leave the mixer the next time it moves, which a frame would do.
    run(&shared, |_, _| {});
    assert_eq!(audio::voices(&shared), 0);
}
