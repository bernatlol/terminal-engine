//! `te.Sound`, `te.Voice`, `te.music`, `te.beep`, `te.synth` and `te.audio` (`docs/API.md` §9).

use te_api::audio::{self, Bus, Sound, Synth, Voice};
use tern_lang::{
    Args, ClassSpec, Construct, HostValue, ModuleSpec, Native, PropertySpec, Value, Vm, VmResult,
};

use crate::context::{ctx, define_class, functions, held, module, object};
use crate::convert::{
    absent, items, number, number_or, optional_string, raise, string, truth_or, type_error,
};
use crate::memory;

fn new_voice(vm: &mut Vm, voice: Voice) -> Value {
    object(vm, "Voice", voice)
}

fn voice_this(vm: &mut Vm, args: &Args) -> VmResult<Voice> {
    Ok(vm.receiver::<Voice>(args.positional[0], "Voice")?.clone())
}

fn voice_stop(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Voice.stop", 1, &[], 0, &[])?;
    voice_this(vm, &args)?.stop();
    Ok(Value::None)
}

fn voice_volume(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Float(voice_this(vm, &args)?.volume()))
}

fn set_voice_volume(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let voice = voice_this(vm, &args)?;
    voice.set_volume(number(vm, args.positional[1], "Voice.volume")?);
    Ok(Value::None)
}

fn voice_pitch(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Float(voice_this(vm, &args)?.pitch()))
}

fn set_voice_pitch(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let voice = voice_this(vm, &args)?;
    voice.set_pitch(number(vm, args.positional[1], "Voice.pitch")?);
    Ok(Value::None)
}

macro_rules! property {
    ($name:literal, $get:expr, $set:expr) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: $get,
            },
            set: Some(Native {
                name: $name,
                func: $set,
            }),
        }
    };
}

macro_rules! method {
    ($name:literal, $function:expr) => {
        Native {
            name: $name,
            func: $function,
        }
    };
}

static VOICE: ClassSpec = ClassSpec {
    methods: &[method!("stop", voice_stop)],
    properties: &[
        property!("volume", voice_volume, set_voice_volume),
        property!("pitch", voice_pitch, set_voice_pitch),
    ],
    ..ClassSpec::new("Voice")
};

// ----- Sounds -----

fn load(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.Sound.load", 0, &["path"], 1, &[])?;
    let path = string(vm, values[0], "te.Sound.load: path")?;
    let sound = Sound::load(&ctx(vm).shared, &path).map_err(raise)?;
    let (bytes, shared) = sound.memory();
    let new = object(vm, "Sound", sound);
    memory::count(vm, new, bytes, Some(shared));
    Ok(new)
}

fn play(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let sound = vm.receiver::<Sound>(args.positional[0], "Sound")?.clone();
    let names = &["volume", "pitch", "loop", "pan"];
    let values = args.bind("Sound.play", 1, names, 0, &[])?;
    let volume = number_or(vm, values[0], "Sound.play: volume", 1.0)?;
    let pitch = number_or(vm, values[1], "Sound.play: pitch", 1.0)?;
    let looping = truth_or(vm, values[2], false)?;
    let pan = number_or(vm, values[3], "Sound.play: pan", 0.0)?;
    let voice = sound.play(&ctx(vm).shared, volume, pitch, looping, pan);
    Ok(new_voice(vm, voice))
}

static SOUND: ClassSpec = ClassSpec {
    methods: &[method!("play", play)],
    static_methods: &[method!("load", load)],
    ..ClassSpec::new("Sound")
};

fn beep(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["freq", "dur", "wave", "volume"];
    let values = args.bind("te.beep", 0, names, 0, &[])?;
    let freq = number_or(vm, values[0], "te.beep: freq", 440.0)?;
    let dur = number_or(vm, values[1], "te.beep: dur", 0.1)?;
    let wave = optional_string(vm, values[2], "te.beep: wave")?;
    let volume = number_or(vm, values[3], "te.beep: volume", 0.5)?;
    let wave = wave.as_deref().unwrap_or("square");
    audio::beep(&ctx(vm).shared, freq, dur, wave, volume).map_err(raise)?;
    Ok(Value::None)
}

// ----- te.music -----

fn music_play(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.music.play", 1, &["path", "loop", "fade"], 1, &[])?;
    let path = string(vm, values[0], "te.music.play: path")?;
    let looping = truth_or(vm, values[1], true)?;
    let fade = number_or(vm, values[2], "te.music.play: fade", 0.5)?;
    audio::music_play(&ctx(vm).shared, &path, looping, fade).map_err(raise)?;
    Ok(Value::None)
}

fn music_stop(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.music.stop", 1, &["fade"], 0, &[])?;
    let fade = number_or(vm, values[0], "te.music.stop: fade", 0.5)?;
    audio::music_stop(&ctx(vm).shared, fade);
    Ok(Value::None)
}

fn music_volume(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::Float(audio::music_volume(&ctx(vm).shared)))
}

fn set_music_volume(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let volume = number(vm, args.positional[1], "te.music.volume")?;
    audio::set_music_volume(&ctx(vm).shared, volume);
    Ok(Value::None)
}

static MUSIC: ClassSpec = ClassSpec {
    methods: &[method!("play", music_play), method!("stop", music_stop)],
    properties: &[property!("volume", music_volume, set_music_volume)],
    ..ClassSpec::new("Music")
};

// ----- te.synth -----

/// The payload of a `te.synth.Voice`: nothing until `__init__`.
struct Instrument(Option<Synth>);

fn synth_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.synth.Voice", 1, &["wave", "adsr"], 1, &[])?;
    let wave = string(vm, values[0], "te.synth.Voice: wave")?;
    let adsr = if absent(values[1]) {
        None
    } else {
        let parts = items(vm, values[1])?;
        let mut numbers = Vec::new();
        for part in parts.iter().take(5) {
            let part = vm.to_value(part);
            numbers.push(number(vm, part, "te.synth.Voice: adsr")?);
        }
        let adsr: [f64; 4] = numbers
            .try_into()
            .map_err(|_| type_error("te.synth.Voice: adsr is (a, d, s, r)"))?;
        Some(adsr)
    };
    let synth = Synth::new(&wave, adsr).map_err(raise)?;
    vm.receiver::<Instrument>(args.positional[0], "__init__")?.0 = Some(synth);
    Ok(Value::None)
}

fn synth_play(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let synth = vm
        .receiver::<Instrument>(args.positional[0], "play")?
        .0
        .ok_or_else(|| type_error("this Voice was not initialized"))?;
    let values = args.bind("Voice.play", 1, &["freq", "volume"], 1, &[])?;
    let freq = number(vm, values[0], "Voice.play: freq")?;
    let volume = number_or(vm, values[1], "Voice.play: volume", 1.0)?;
    let voice = synth.play(&ctx(vm).shared, freq, volume);
    Ok(new_voice(vm, voice))
}

static SYNTH: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(Instrument(None)))),
    methods: &[method!("__init__", synth_init), method!("play", synth_play)],
    ..ClassSpec::new("Synth")
};

static SYNTH_MODULE: ModuleSpec = ModuleSpec {
    name: "te.synth",
    functions: &[],
    computed: &[],
};

// ----- te.audio -----

fn bus(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.audio.bus", 0, &["name"], 1, &[])?;
    let name = string(vm, values[0], "te.audio.bus: name")?;
    let bus = audio::bus(&name).map_err(raise)?;
    Ok(object(vm, "Bus", bus))
}

fn bus_volume(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let bus = *vm.receiver::<Bus>(args.positional[0], "Bus")?;
    Ok(Value::Float(bus.volume(&ctx(vm).shared)))
}

fn set_bus_volume(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let bus = *vm.receiver::<Bus>(args.positional[0], "Bus")?;
    let volume = number(vm, args.positional[1], "Bus.volume")?;
    bus.set_volume(&ctx(vm).shared, volume);
    Ok(Value::None)
}

static BUS: ClassSpec = ClassSpec {
    properties: &[property!("volume", bus_volume, set_bus_volume)],
    ..ClassSpec::new("Bus")
};

static AUDIO_MODULE: ModuleSpec = ModuleSpec {
    name: "te.audio",
    functions: &[],
    computed: &[],
};

static AUDIO_FUNCTIONS: [Native; 1] = [method!("bus", bus)];
static FUNCTIONS: [Native; 1] = [method!("beep", beep)];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    define_class(vm, None, &VOICE, None);
    define_class(vm, Some(te), &SOUND, None);
    define_class(vm, None, &MUSIC, None);
    define_class(vm, None, &BUS, None);
    functions(vm, te, &FUNCTIONS);

    let music = held(vm, "Music", ());
    vm.define_attribute(te, "music", &music);

    let synth = module(vm, &SYNTH_MODULE);
    let class = define_class(vm, None, &SYNTH, None);
    vm.define_attribute(&synth, "Voice", &class);
    vm.define_attribute(te, "synth", &synth);

    let audio = module(vm, &AUDIO_MODULE);
    functions(vm, &audio, &AUDIO_FUNCTIONS);
    vm.define_attribute(te, "audio", &audio);
}
