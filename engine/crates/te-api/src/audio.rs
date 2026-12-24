//! Sound (`docs/API.md` §9) over `te_audio`: sounds, music, buses, `beep` and the synthesizer.
//!
//! The mixer is opened on first use. Headless runs, and programs run with sound off, get one that
//! plays into memory and is moved on by the loop, so that sounds end as they would. On a machine with
//! no sound device (or a build without the `device` feature) the same calls work and nothing is heard.
//!
//! Numbers out of range are not errors: a volume stays between 0 and 4, a pitch between 0.01 and 100, a
//! pan between -1 and 1, and what is not a number is taken as silence, pitch 1 or the middle.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use te_audio::synth::Voice as Instrument;
use te_audio::{Adsr, Audio, BusName, PlayOptions, Wave};
use te_scene::{AudioSource, Speakers};

use crate::assets::{self, Loaded};
use crate::config::CliOptions;
use crate::engine::{Engine, Shared};
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Sound", Group::Base),
    ("te.Sound.load", Group::Base),
    ("Sound.play", Group::Base),
    ("Voice.stop", Group::Base),
    ("Voice.volume", Group::Base),
    ("Voice.pitch", Group::Base),
    ("te.music.play", Group::Base),
    ("te.music.stop", Group::Base),
    ("te.music.volume", Group::Base),
    ("te.beep", Group::Base),
    ("te.synth.Voice", Group::Base),
    ("Synth.play", Group::Base),
    ("te.audio.bus", Group::Base),
    ("Bus.volume", Group::Base),
];

/// Samples per second of the silent mixer of headless runs.
const OFFLINE_RATE: u32 = 48_000;

/// The sound of a run.
pub(crate) struct State {
    audio: Option<Audio>,
    /// `--no-audio` or a headless command line: the sound card is never opened.
    silent: bool,
    /// Part of a sample of the silent mixer that is still to be played.
    owed: f64,
    /// Where the silent mixer writes.
    samples: Vec<f32>,
    /// What sounds for the `AudioSource` nodes, placed around the current camera.
    speakers: Speakers,
    /// The sounds those nodes name.
    named: HashMap<String, Loaded<te_audio::Sound>>,
    /// Some node sounded at the last frame.
    nodes_sounding: bool,
}

impl State {
    pub(crate) fn new(options: &CliOptions) -> Self {
        State {
            audio: None,
            silent: options.headless || !options.audio,
            owed: 0.0,
            samples: Vec::new(),
            speakers: Speakers::default(),
            named: HashMap::new(),
            nodes_sounding: false,
        }
    }

    /// Lets the `AudioSource` nodes that name `sound` by its path play it.
    pub(crate) fn name_sound(&mut self, sound: &Sound) {
        self.named
            .insert(sound.path.to_string(), sound.source.clone());
    }

    /// The mixer, opened now if it was not. Headless windows get one that plays into memory.
    fn mixer(&mut self, headless: bool) -> &Audio {
        let silent = self.silent || headless;
        let open = || {
            if silent {
                Audio::offline(OFFLINE_RATE)
            } else {
                Audio::open()
            }
        };
        // A run that asks for the other kind than the one already open: what was sounding stops,
        // and the volumes stay.
        if let Some(old) = &self.audio
            && old.offline_rate().is_some() != silent
        {
            let new = open();
            for bus in [BusName::Master, BusName::Music, BusName::Sfx] {
                new.bus_of(bus).set_volume(old.bus_of(bus).volume());
            }
            new.music().set_volume(old.music().volume());
            self.audio = Some(new);
        }
        self.audio.get_or_insert_with(open)
    }
}

/// The mixer of the engine, for the run that is going on.
fn mixer(e: &mut Engine) -> &Audio {
    let headless = e.options.headless || e.session.headless;
    e.audio.mixer(headless)
}

/// The mixer of the engine, for a video.
pub(crate) fn output(shared: &Shared) -> Audio {
    shared.with(|e| mixer(e).clone())
}

/// Whether sounds are not to be started now: the body of a module is being run again by a reload.
fn muted(shared: &Shared) -> bool {
    shared.with(|e| e.ledger.discards_writes())
}

/// Once per frame of `dt` seconds: moves a silent mixer on, so that its sounds end, and places the
/// sounds of the `AudioSource` nodes.
pub(crate) fn frame(shared: &Shared, dt: f64) {
    shared.with(|e| {
        nodes(e);
        if e.session.headless && e.audio.audio.is_some() {
            mixer(e);
        }
        let state = &mut e.audio;
        let Some(audio) = &state.audio else {
            return;
        };
        if audio.offline_rate().is_none() {
            return;
        }
        // Never more than a second in one go.
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 1.0)
        } else {
            0.0
        };
        state.owed += dt * f64::from(OFFLINE_RATE);
        let frames = (state.owed + 1.0e-6).floor().max(0.0);
        state.owed -= frames;
        // Stereo.
        state.samples.resize(frames as usize * 2, 0.0);
        audio.render(&mut state.samples);
    });
}

/// Starts, stops and places the sounds that the nodes of the tree ask for. The listener is the
/// camera.
fn nodes(e: &mut Engine) {
    let tree = &e.node.tree;
    let any = !tree.find_all::<AudioSource>(tree.root()).is_empty();
    if !any && !e.audio.nodes_sounding {
        return;
    }
    crate::node3d::choose_camera(e);
    let audio = mixer(e).clone();
    let State {
        speakers, named, ..
    } = &mut e.audio;
    let assets = &mut e.assets.assets;
    speakers.update(&mut e.node.tree, &audio, |name| {
        if !named.contains_key(name) {
            let sound = assets
                .sound(name)
                .inspect_err(|error| tracing::warn!("AudioSource: {error}"))
                .ok()?;
            named.insert(name.to_string(), Loaded::Asset(sound));
        }
        named.get(name).map(|sound| (*sound.get()).clone())
    });
    e.audio.nodes_sounding = any;
}

/// The window closed: the sounds of its nodes stop.
pub(crate) fn window_closed(shared: &Shared) {
    shared.with(|e| {
        if !e.audio.nodes_sounding {
            return;
        }
        if let Some(audio) = e.audio.audio.clone() {
            // With no nodes, everything they played stops.
            e.audio
                .speakers
                .update(&mut te_scene::Tree::new(), &audio, |_| None);
        }
        e.audio.nodes_sounding = false;
    });
}

/// A number of the mixer as a script reads it: the shortest one that rounds to it, so that 0.7 reads
/// as 0.7.
fn wide(value: f32) -> f64 {
    format!("{value}")
        .parse()
        .unwrap_or_else(|_| f64::from(value))
}

/// A sound that is playing.
#[derive(Debug, Clone)]
pub struct Voice(te_audio::Voice);

impl Voice {
    /// `.stop()`: a synthesized note plays the release of its envelope.
    pub fn stop(&self) {
        self.0.stop();
    }

    /// `.volume`.
    pub fn volume(&self) -> f64 {
        wide(self.0.volume())
    }

    /// `.volume = ...`.
    pub fn set_volume(&self, volume: f64) {
        self.0.set_volume(volume as f32);
    }

    /// `.pitch`.
    pub fn pitch(&self) -> f64 {
        wide(self.0.pitch())
    }

    /// `.pitch = ...`.
    pub fn set_pitch(&self, pitch: f64) {
        self.0.set_pitch(pitch as f32);
    }

    /// Whether it is still going: not stopped, not ended and not pushed out by newer ones.
    pub fn is_playing(&self) -> bool {
        self.0.is_playing()
    }
}

/// A voice that was never heard, for calls whose sound is thrown away.
fn unheard(shared: &Shared, sound: &te_audio::Sound) -> Voice {
    let options = PlayOptions {
        volume: 0.0,
        ..PlayOptions::default()
    };
    let voice = shared.with(|e| mixer(e).play(sound, options));
    voice.stop();
    Voice(voice)
}

/// A `te.Sound`: a WAV, OGG Vorbis, MP3 or FLAC file, decoded whole. Clones are the same sound.
#[derive(Debug, Clone)]
pub struct Sound {
    source: Loaded<te_audio::Sound>,
    path: Rc<str>,
}

impl Sound {
    /// `te.Sound.load(path)`.
    pub fn load(shared: &Shared, path: &str) -> ApiResult<Sound> {
        let source = assets::sound(shared, "te.Sound.load", path)?;
        Ok(Sound {
            source,
            path: path.into(),
        })
    }

    /// The bytes of the decoded samples and what tells one copy of them from another: sounds loaded
    /// from one file share one.
    pub fn memory(&self) -> (usize, usize) {
        let sound = self.source.get();
        (sound.bytes(), Arc::as_ptr(&sound) as usize)
    }

    /// The path it was loaded from, as the script gave it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// `.play(volume=1, pitch=1, loop=False, pan=0)`.
    pub fn play(&self, shared: &Shared, volume: f64, pitch: f64, looping: bool, pan: f64) -> Voice {
        let sound = self.source.get();
        if muted(shared) {
            return unheard(shared, &sound);
        }
        let options = PlayOptions {
            volume: volume as f32,
            pitch: pitch as f32,
            looping,
            pan: pan as f32,
        };
        Voice(shared.with(|e| mixer(e).play(&sound, options)))
    }
}

fn wave(function: &str, name: &str) -> ApiResult<Wave> {
    Wave::from_name(name).ok_or_else(|| {
        ApiError::value(format!(
            "{function}: wave must be \"square\", \"saw\", \"triangle\" or \"noise\", not {name:?}"
        ))
    })
}

/// `te.beep(freq=440, dur=0.1, wave="square", volume=0.5)`.
pub fn beep(shared: &Shared, freq: f64, dur: f64, wave_name: &str, volume: f64) -> ApiResult<()> {
    let wave = wave("te.beep", wave_name)?;
    if !muted(shared) {
        shared.with(|e| {
            mixer(e).beep(freq as f32, dur as f32, wave, volume as f32);
        });
    }
    Ok(())
}

/// A `te.synth.Voice`: an instrument, which makes no sound until a note is played.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Synth(Instrument);

impl Synth {
    /// `te.synth.Voice(wave, adsr=(a, d, s, r))`: attack, decay and release in seconds, and the level
    /// held from 0 to 1.
    pub fn new(wave_name: &str, adsr: Option<[f64; 4]>) -> ApiResult<Synth> {
        let wave = wave("te.synth.Voice", wave_name)?;
        let adsr = adsr.map_or_else(Adsr::default, |[attack, decay, sustain, release]| Adsr {
            attack: attack as f32,
            decay: decay as f32,
            sustain: sustain as f32,
            release: release as f32,
        });
        Ok(Synth(Instrument::new(wave, adsr)))
    }

    /// `.play(freq, volume=1)`: a note that sounds until the voice is stopped.
    pub fn play(&self, shared: &Shared, freq: f64, volume: f64) -> Voice {
        let discard = muted(shared);
        let volume = if discard { 0.0 } else { volume as f32 };
        let voice = shared.with(|e| self.0.play(mixer(e), freq as f32, volume));
        if discard {
            voice.stop();
        }
        Voice(voice)
    }
}

/// `te.music.play(path, loop=True, fade=0.5)`: what was playing fades out while this fades in. If the
/// file cannot be played, the music that was on stays on.
pub fn music_play(shared: &Shared, path: &str, looping: bool, fade: f64) -> ApiResult<()> {
    let function = "te.music.play";
    let file = assets::bytes(shared, function, path)?;
    if muted(shared) {
        return Ok(());
    }
    let bytes: std::sync::Arc<[u8]> = file.get().as_slice().into();
    // Decoding the start of the piece takes a moment: not while the engine is borrowed.
    let audio = shared.with(|e| mixer(e).clone());
    audio
        .music()
        .play_bytes(bytes, looping, fade as f32)
        .map_err(|error| ApiError::value(format!("{function}: {path}: {error}")))
}

/// `te.music.stop(fade=0.5)`.
pub fn music_stop(shared: &Shared, fade: f64) {
    if !muted(shared) {
        shared.with(|e| mixer(e).music().stop(fade as f32));
    }
}

/// `te.music.volume`.
pub fn music_volume(shared: &Shared) -> f64 {
    wide(shared.with(|e| mixer(e).music().volume()))
}

/// `te.music.volume = ...`.
pub fn set_music_volume(shared: &Shared, volume: f64) {
    shared.with(|e| mixer(e).music().set_volume(volume as f32));
}

/// A bus: one of the three volume controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bus(BusName);

/// `te.audio.bus(name)`: `"master"`, `"music"` or `"sfx"`.
pub fn bus(name: &str) -> ApiResult<Bus> {
    BusName::from_name(name).map(Bus).ok_or_else(|| {
        ApiError::value(format!(
            "te.audio.bus: a bus is \"master\", \"music\" or \"sfx\", not {name:?}"
        ))
    })
}

impl Bus {
    /// `.volume`, 1 at the start.
    pub fn volume(&self, shared: &Shared) -> f64 {
        wide(shared.with(|e| mixer(e).bus_of(self.0).volume()))
    }

    /// `.volume = ...`.
    pub fn set_volume(&self, shared: &Shared, volume: f64) {
        shared.with(|e| mixer(e).bus_of(self.0).set_volume(volume as f32));
    }
}

/// Whether the mixer has been opened.
pub fn is_open(shared: &Shared) -> bool {
    shared.with(|e| e.audio.audio.is_some())
}

/// The number of sounds and notes playing (not the music).
pub fn voices(shared: &Shared) -> usize {
    shared.with(|e| mixer(e).voices())
}

/// Whether music is playing and has not been told to stop.
pub fn music_playing(shared: &Shared) -> bool {
    shared.with(|e| mixer(e).music().is_playing())
}
