# 009 · Audio and assets

**Status:** accepted (2026-12-23)

## Context

The design asks for `te-audio` on `rodio` (on top of `cpal`, `docs/DESIGN.md` §5.5), for `te-assets` with a
virtual file system (§5.6), shared assets and hot reload, and `docs/API.md` §9 gives the names scripts will see.
A program must work, and its tests must check what it plays, on a machine with no sound card. A
missing or failing device must never crash or block it.

## Decision

### Mixing

1. `te-audio` has its own mixer, which produces stereo samples. `rodio` is used for two things only:
   opening the output device and decoding WAV, OGG Vorbis, MP3 and FLAC (through `symphonia`). So
   the same code is heard and tested: `Audio::offline` renders into memory, sample for sample the
   same on every machine (no maths library is involved).
2. Effects are decoded whole (at most about six minutes); music is decoded as it plays. The music
   file itself (at most 256 MB) is read into memory by `play`, so a loop does not depend on the file
   being there, or whole, when it starts again. At most 64 sounds at once: one more pushes out the
   oldest.
3. A voice is heard at `voice.volume × bus "sfx" × bus "master"`; music at
   `music.volume × bus "music" × bus "master"`. `music.volume` and the music bus are separate, so
   that a game can turn the music down for a moment without losing the player's setting.
4. Pan turns down the far side only (at the middle a sound is as loud as its file). The volume of
   `beep` and of synth notes is the peak of the wave. The noise wave takes eight random values per
   period of its frequency. A stopped sound fades in 5 ms so that it does not click.
5. `te.synth.Voice(wave, adsr)` is an instrument; `docs/API.md` gave it no way to make a sound, so it
   gets `.play(freq, volume=1) -> Voice`, like `Sound.play`. `.stop()` starts the release.
6. Positional sound (for `AudioSource.spatial`) is a function, `spatial::hear`, that gives the
   volume and pan of a place around a listener: linear fading with distance.

An Ogg ends at the length its last page declares (the granule position): the encoder pads the sound
with whole blocks, and `symphonia` leaves the padding in when all the sound is in one page, as in a
short effect, which put a gap in every turn of a loop.

### The device

7. `Audio::open` returns at once. One thread opens the device and holds it; another moves the mixer on
   when the device does not ask for samples (none, still opening after 3 s, stalled, or lost), so that
   sounds always end. A lost device is opened again every 2 s; a machine that never had one is not
   asked again. A device that asks for more than it can be playing (the "null" device of ALSA
   never waits) is held back inside its request once it is a second ahead of the clock, or sounds
   would end at once and a processor would be busy with it.
8. ALSA writes its complaints to the screen; those made while opening are collected and logged.
9. `TE_AUDIO=off` in the environment opens no device.
10. The device is the cargo feature `device` of `te-audio`, on by default. Without it nothing needs
    `libasound2-dev` to build. `te-assets` does not turn it on.

### Damaged files

11. Sound and picture files may come from anywhere, and `symphonia` does panic on some damaged ones.
    `te_core::panic::contain` catches such a panic, and the panic hook of the terminal leaves the
    screen alone for a caught one (it only logs it). Builds must keep panics unwinding. Sample rates
    outside 1,000 to 384,000 Hz are refused: a damaged header could otherwise stall the mixer.
    `symphonia` also allocates whatever size a file declares, and a failed allocation is not a panic:
    the process aborts and the terminal is not restored. So `te-audio` cuts a file down to what
    decoding needs before the decoder sees it (`clean.rs`): ID3v2 tags, the metadata of a FLAC other
    than its STREAMINFO, the comments of a Vorbis file and the chunks of a WAV other than `fmt ` and
    `data` are left out, and the size of the Vorbis codebooks is bounded. It follows that of an OGG
    only the first Vorbis stream is played (not streams chained after it, nor FLAC or Opus inside
    OGG), and that a file must start with its format (after any tags), except an MP3, whose first
    frame is looked for in the first megabyte. `tests/hostile.rs` fails on a request over 64 MB. A
    new version of `symphonia` needs this looked at again.

### Assets

12. Names are relative to the project folder, with `/` (a `\` is accepted); `res://` names the files
    built into the program. A name cannot leave the project: absolute paths, drive letters and `..`
    that climbs out are refused, and so is a file that a symbolic link or a junction takes out of the
    folder (a project folder may come from someone else). Links that stay inside are followed. A file
    of the folder wins over the same name in a `.ternpak`, and a
    later mounted archive over an earlier one. Nothing is built in yet.
13. Assets are shared by type and name and forgotten with their last handle (the cache holds weak
    references).
14. Hot reload is off until `Assets::watch`. Changes are reported by `notify` and, as a safety net,
    found by looking at the files twice a second. A file is read once it has been still for 100 ms. If
    the new contents cannot be loaded, the old ones stay and the next change is tried again. Files are
    applied in `Assets::poll`, on the thread of the program, once per frame.

## Consequences

- The script bindings can follow `Sound`, `Voice`, `Music`, `Bus`, `synth::Voice` and `Audio::beep` almost one
  to one, and use `Assets::watch_file` to reload scripts.
- Models are not reloaded yet: `Mesh::load` reads its materials and textures itself, so following
  them needs `te-3d` to say which files it read. This is planned together with the reloading of scripts.
- A music file that changes on disk is heard the next time it is played, not at the next loop.
- `symphonia` is under the MPL-2.0 licence (the other new dependencies are MIT or Apache-2.0, and
  `notify` CC0): to be kept in mind when the project chooses its own.
- ALSA may still write to the screen if a working device fails during play.
