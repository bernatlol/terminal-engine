# 020 · Video and sound files through ffmpeg

**Status:** accepted (2026-12-24)

## Context

The design (`docs/DESIGN.md` §5.11) plays video with `ffmpeg` as an external program, with the sound as the
clock, and animated pictures without it. Many computers do not have `ffmpeg`, so what can be done without it
should be done. The files may come from anywhere: a name must not be able to act as an option or a protocol of
`ffmpeg`, and a file must not be able to make it open other files or the network. `docs/API.md` §11 gives
`te.media.Video(path)` with `.play()`, `.pause()`, `.seek(s)`, drawable with `te.image`.

## Decision

### Playing

1. `te-media` looks for `ffmpeg` and `ffprobe` in the folders of `PATH`, skipping relative ones, so that a
   program of that name lying next to a downloaded file is never run.
2. Two `ffmpeg` processes: one gives the pictures as raw RGB of the size they are drawn at, at most 30 a
   second; one gives the sound as stereo samples at 48 kHz, which go into a new kind of source of the mixer,
   a stream. It has a fixed size, so a decoder that is ahead waits.
3. The sound is the clock. The mixer counts the frames it takes, and the picture shown is the last one whose
   time has come; earlier ones are dropped. A sound card takes samples in pieces ahead of time, so the clock
   stays one piece behind the count and moves evenly through it. A stream that runs dry stops the count, and
   the picture waits with it. Without a sound, or after it ends, the clock is the program's.
   How far ahead a card takes its samples beyond one piece is not measured: it shifts the picture by a fixed
   few hundredths of a second, without drift.
4. Seeking, changing the speed and changing the size start the decoders again at the new place (the size only
   once it has stayed for a moment). The speed changes keep the tone (`atempo`). Pictures more than two
   seconds late have their decoder started again, further on.
5. Headless runs have no clock: the player is "stepped" there, waits for its decoders, and the mixer is moved
   on by the frames, so a run shows the same thing every time.
6. Without `ffmpeg`, WAV, OGG Vorbis, MP3 and FLAC files play through the engine's own decoders (where a
   faster speed is also a higher tone). Other files say what to install. Animated GIF and PNG never need it.

### Files that cannot be trusted

7. `ffmpeg` gets no input (`-nostdin`), no shell is involved, and the file is named as an absolute path after
   `file:`. It may only use the `file` and `pipe` protocols, and only the demuxers of formats that hold their
   own sound and pictures: playlists and the like (`concat`, HLS, DASH, SDP, numbered pictures) are refused.
8. Sizes are bounded: pictures of more than 40 million pixels are refused, single allocations are limited,
   the queues between the programs are small, and only the end of what `ffmpeg` complains is kept, without
   control characters.
9. A decoder ends when its player is dropped, also while a panic unwinds. For a signal or a closed window,
   where nothing is run, Linux sends it a death signal and Windows ends it with the job object of the program.
10. `ffmpeg` still reads the file, so a flaw of its decoders is a flaw here: it should be kept up to date.

### In scripts

11. `te.media.Video` has the names of the API, and `.width` and `.height` (0 for a sound), without which a
    script cannot draw it in proportion. `te.image` takes it with the keywords it takes for an image. A sound
    file is a video with no picture. Its sound is music: `te.music.volume` and the `"music"` bus apply.
12. A video that is playing goes on when the script lets go of it, like a sound. At most 8 play at once (one
    more pauses the oldest) and at most 8 have decoders running; a paused one that is not drawn lets them go.
13. A file outside the project needs permission to read it, as any other. The `process` permission is not
    asked: the script cannot choose what is run or with which options.

## Consequences

- The API names no way to ask where a video is, how long it lasts or whether it has ended. A script cannot
  show a time or move on by itself; the music player of the examples changes song only when asked. Adding
  these is a decision for later.
- `tern view` shows all of it (position, length, speed), since it uses `te-media` directly, and takes
  `--at SECONDS`.
- Playing on a terminal with real pictures is drawn with characters unless `--mode pixel` is asked for: a new
  Sixel picture for every frame is a lot to send.
- With no sound device the sound is silent and timed as usual (ADR 009).
