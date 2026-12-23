//! What the mixer puts out, sample by sample, with no sound card.

mod common;

use common::{assert_close, listen, peak, upward_crossings};
use te_audio::synth::Voice as Instrument;
use te_audio::{Audio, PlayOptions, Sound, Status, Wave};

const RATE: u32 = 1000;

fn audio() -> Audio {
    Audio::offline(RATE)
}

/// Mono samples at the rate of the mixer, so that they come out as they are.
fn sound(samples: &[f32]) -> Sound {
    Sound::from_samples(RATE, 1, samples).unwrap()
}

fn options() -> PlayOptions {
    PlayOptions::default()
}

#[test]
fn a_sound_comes_out_as_it_is_and_then_ends() {
    let audio = audio();
    assert_eq!(audio.status(), Status::Offline);
    let voice = sound(&[0.1, -0.2, 0.3]).play(&audio);
    assert!(voice.is_playing());
    let (left, right) = listen(&audio, 5);
    assert_close(&left, &[0.1, -0.2, 0.3, 0.0, 0.0]);
    assert_close(&right, &left);
    assert!(!voice.is_playing());
    assert_eq!(audio.voices(), 0);
}

#[test]
fn stereo_sounds_keep_their_sides() {
    let audio = audio();
    Sound::from_samples(RATE, 2, &[0.5, -0.5, 0.25, 0.0])
        .unwrap()
        .play(&audio);
    let (left, right) = listen(&audio, 2);
    assert_close(&left, &[0.5, 0.25]);
    assert_close(&right, &[-0.5, 0.0]);
}

#[test]
fn sounds_at_once_are_added_and_kept_within_range() {
    let audio = audio();
    sound(&[0.25, 0.75]).play(&audio);
    sound(&[0.25, 0.75]).play(&audio);
    assert_close(&listen(&audio, 2).0, &[0.5, 1.0]);
}

#[test]
fn volume_of_the_voice_and_of_every_bus_multiply() {
    let audio = audio();
    let voice = sound(&[0.8; 10]).play_with(
        &audio,
        PlayOptions {
            volume: 0.5,
            ..options()
        },
    );
    assert_close(&listen(&audio, 1).0, &[0.4]);
    audio.bus("sfx").unwrap().set_volume(0.5);
    assert_close(&listen(&audio, 1).0, &[0.2]);
    audio.bus("master").unwrap().set_volume(0.5);
    assert_close(&listen(&audio, 1).0, &[0.1]);
    // The music bus does not touch sounds.
    audio.bus("music").unwrap().set_volume(0.0);
    assert_close(&listen(&audio, 1).0, &[0.1]);
    voice.set_volume(1.0);
    assert_close(&listen(&audio, 1).0, &[0.2]);
    assert_eq!(voice.volume(), 1.0);
    assert_eq!(audio.bus("sfx").unwrap().volume(), 0.5);
    assert!(audio.bus("voices").is_none());
}

#[test]
fn pan_turns_down_the_far_side() {
    let audio = audio();
    let voice = sound(&[0.8; 10]).play_with(
        &audio,
        PlayOptions {
            pan: -1.0,
            ..options()
        },
    );
    let (left, right) = listen(&audio, 1);
    assert_close(&[left[0], right[0]], &[0.8, 0.0]);
    voice.set_pan(0.5);
    let (left, right) = listen(&audio, 1);
    assert_close(&[left[0], right[0]], &[0.4, 0.8]);
    voice.set_pan(7.0);
    assert_eq!(voice.pan(), 1.0);
}

#[test]
fn pitch_changes_speed() {
    let ramp: Vec<f32> = (0..8).map(|i| i as f32 / 10.0).collect();
    let audio = audio();
    let fast = PlayOptions {
        pitch: 2.0,
        ..options()
    };
    sound(&ramp).play_with(&audio, fast);
    assert_close(&listen(&audio, 5).0, &[0.0, 0.2, 0.4, 0.6, 0.0]);
    let slow = sound(&ramp).play_with(
        &audio,
        PlayOptions {
            pitch: 0.5,
            ..options()
        },
    );
    assert_close(&listen(&audio, 4).0, &[0.0, 0.05, 0.1, 0.15]);
    slow.set_pitch(1.0);
    assert_close(&listen(&audio, 3).0, &[0.2, 0.3, 0.4]);
}

#[test]
fn a_sound_at_another_rate_is_stretched_to_fit() {
    let audio = Audio::offline(2 * RATE);
    Sound::from_samples(RATE, 1, &[0.0, 0.4, 0.8])
        .unwrap()
        .play(&audio);
    assert_close(&listen(&audio, 7).0, &[0.0, 0.2, 0.4, 0.6, 0.8, 0.8, 0.0]);
}

#[test]
fn a_looping_sound_goes_on_until_stopped() {
    let audio = audio();
    let voice = sound(&[0.1, 0.2, 0.3]).play_with(
        &audio,
        PlayOptions {
            looping: true,
            ..options()
        },
    );
    assert_close(&listen(&audio, 7).0, &[0.1, 0.2, 0.3, 0.1, 0.2, 0.3, 0.1]);
    assert!(voice.is_playing());
    voice.stop();
    assert!(!voice.is_playing());
    // Five thousandths of a second of fade: five samples here, going down.
    let (tail, _) = listen(&audio, 10);
    assert!(tail[0] > 0.0 && peak(&tail[5..]) == 0.0, "{tail:?}");
    assert_eq!(audio.voices(), 0);
}

#[test]
fn a_sound_stopped_before_it_was_heard_is_not_heard() {
    let audio = audio();
    sound(&[0.5; 100]).play(&audio).stop();
    assert_eq!(peak(&listen(&audio, 10).0), 0.0);
    assert_eq!(audio.voices(), 0);
}

#[test]
fn one_sound_too_many_pushes_out_the_oldest() {
    let audio = audio();
    let long = sound(&[0.001; 1000]);
    let first = long.play(&audio);
    let voices: Vec<_> = (0..200).map(|_| long.play(&audio)).collect();
    assert_eq!(audio.voices(), 64);
    assert!(!first.is_playing());
    assert!(voices[199].is_playing() && !voices[0].is_playing());
}

#[test]
fn silly_numbers_do_no_harm() {
    let audio = audio();
    let voice = sound(&[0.5; 10]).play_with(
        &audio,
        PlayOptions {
            volume: f32::NAN,
            pitch: f32::INFINITY,
            looping: true,
            pan: f32::NAN,
        },
    );
    assert_eq!(
        (voice.volume(), voice.pitch(), voice.pan()),
        (0.0, 100.0, 0.0)
    );
    voice.set_volume(f32::INFINITY);
    voice.set_pitch(0.0);
    assert_eq!((voice.volume(), voice.pitch()), (4.0, 0.01));
    audio.bus("master").unwrap().set_volume(-3.0);
    assert_eq!(peak(&listen(&audio, 100).0), 0.0);
    for freq in [f32::NAN, -5.0, 1e30] {
        audio.beep(freq, f32::INFINITY, Wave::Square, f32::NAN);
    }
    audio.music().stop(f32::NAN);
    assert_eq!(peak(&listen(&audio, 100).0), 0.0);
    let odd = Sound::from_samples(RATE, 1, &[f32::NAN, f32::INFINITY]).unwrap();
    audio.bus("master").unwrap().set_volume(1.0);
    odd.play(&audio);
    assert!(listen(&audio, 2).0.iter().all(|s| s.abs() <= 1.0));
    assert!(Sound::from_samples(0, 1, &[0.0]).is_err());
    assert!(Sound::from_samples(RATE, 0, &[0.0]).is_err());
    assert!(Sound::from_samples(RATE, 2, &[0.0]).is_err());
}

#[test]
fn a_beep_is_a_wave_of_the_asked_frequency_and_length() {
    let audio = Audio::offline(8000);
    let voice = audio.beep(1000.0, 0.1, Wave::Square, 0.5);
    let (left, right) = listen(&audio, 1000);
    assert_eq!(left, right);
    // Eight samples per period: four up and four down, after the 5 ms (40 samples) of the attack.
    assert_close(
        &left[400..408],
        &[0.5, 0.5, 0.5, 0.5, -0.5, -0.5, -0.5, -0.5],
    );
    assert!(left[0].abs() < 0.01, "it starts softly: {}", left[0]);
    assert!(left[20].abs() > 0.2 && left[20].abs() < 0.3, "{}", left[20]);
    assert!(peak(&left[780..800]) < 0.3, "it ends softly");
    assert_eq!(peak(&left[801..]), 0.0, "it lasts a tenth of a second");
    assert!(!voice.is_playing());
}

#[test]
fn each_wave_has_its_shape() {
    let shape = |wave| {
        let audio = Audio::offline(800);
        let flat = Instrument::new(wave, (0.0, 0.0, 1.0, 0.0));
        flat.play(&audio, 100.0, 1.0);
        listen(&audio, 800).0
    };
    assert_close(
        &shape(Wave::Square)[..8],
        &[1.0, 1.0, 1.0, 1.0, -1.0, -1.0, -1.0, -1.0],
    );
    assert_close(
        &shape(Wave::Saw)[..8],
        &[-1.0, -0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75],
    );
    assert_close(
        &shape(Wave::Triangle)[..8],
        &[-1.0, -0.5, 0.0, 0.5, 1.0, 0.5, 0.0, -0.5],
    );
    let noise = shape(Wave::Noise);
    assert_eq!(noise, shape(Wave::Noise), "the same every time");
    assert!(peak(&noise) <= 1.0 && peak(&noise) > 0.9);
    let mean = noise.iter().sum::<f32>() / noise.len() as f32;
    assert!(mean.abs() < 0.1, "{mean}");
    assert!(upward_crossings(&noise) > 100);
    for name in ["square", "saw", "triangle", "noise"] {
        assert_eq!(Wave::from_name(name).map(Wave::name), Some(name));
    }
    assert_eq!(Wave::from_name("sine"), None);
}

#[test]
fn an_instrument_follows_its_envelope() {
    let audio = audio();
    // At 1 Hz the square wave is up for half a second, so the samples are the envelope.
    let instrument = Instrument::new(Wave::Square, (0.01, 0.02, 0.5, 0.04));
    let voice = instrument.play(&audio, 1.0, 1.0);
    let (held, _) = listen(&audio, 100);
    assert_close(&[held[0], held[5], held[10]], &[0.0, 0.5, 1.0]);
    assert_close(&[held[20], held[30], held[99]], &[0.75, 0.5, 0.5]);
    voice.stop();
    let (release, _) = listen(&audio, 60);
    assert_close(&[release[0], release[20]], &[0.5, 0.25]);
    assert_eq!(peak(&release[41..]), 0.0);
    assert_eq!(audio.voices(), 0);
}

#[test]
fn a_note_without_sustain_ends_by_itself() {
    let audio = audio();
    let voice = Instrument::new(Wave::Square, (0.0, 0.05, 0.0, 1.0)).play(&audio, 1.0, 1.0);
    let (out, _) = listen(&audio, 100);
    assert!(out[1] > 0.9 && peak(&out[51..]) == 0.0);
    assert!(!voice.is_playing());
}

#[test]
fn pitch_bends_a_note() {
    let audio = Audio::offline(8000);
    let voice = Instrument::new(Wave::Square, (0.0, 0.0, 1.0, 0.0)).play(&audio, 100.0, 1.0);
    assert_eq!(upward_crossings(&listen(&audio, 8000).0), 99);
    voice.set_pitch(2.0);
    let crossings = upward_crossings(&listen(&audio, 8000).0);
    assert!((199..=200).contains(&crossings), "{crossings}");
}

#[test]
fn the_same_calls_give_the_same_samples_in_pieces_or_at_once() {
    let play = |audio: &Audio| {
        sound(&[0.3, -0.3, 0.2, 0.1]).play_with(
            audio,
            PlayOptions {
                looping: true,
                pitch: 1.3,
                ..options()
            },
        );
        audio.beep(120.0, 0.3, Wave::Noise, 0.4);
    };
    let (once, pieces) = (audio(), audio());
    play(&once);
    play(&pieces);
    let whole = listen(&once, 500).0;
    let mut parts = Vec::new();
    for size in [1, 7, 92, 400] {
        parts.extend(listen(&pieces, size).0);
    }
    assert_eq!(whole, parts);
}

#[test]
fn only_an_offline_audio_is_rendered_by_hand() {
    let silent = Audio::silent("for the test");
    sound(&[1.0; 100]).play(&silent);
    let mut out = [1.0; 8];
    assert!(!silent.render(&mut out));
    assert_eq!(out, [0.0; 8]);
    assert_eq!(silent.offline_rate(), None);
    assert_eq!(audio().offline_rate(), Some(RATE));
}

#[test]
fn sounds_end_in_real_time_when_nobody_listens() {
    let silent = Audio::silent("for the test");
    assert_eq!(silent.status(), Status::Silent("for the test".into()));
    let voice = silent.beep(440.0, 0.1, Wave::Square, 0.5);
    let started = std::time::Instant::now();
    while voice.is_playing() {
        assert!(started.elapsed().as_secs() < 5, "the beep never ended");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        started.elapsed().as_millis() >= 60,
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn audio_and_sounds_can_cross_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<Audio>();
    shared::<Sound>();
    shared::<te_audio::Voice>();
}
