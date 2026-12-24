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
   once it has stayed for a moment). `ffmpeg` cannot go straight to a place everywhere: in MPEG transport and
   program streams and in OGG it lands on pictures that cannot be decoded on their own. There it goes 20 s
   before the place, keeps the times of the file (`-copyts`) and leaves out what comes before the place; where
   the pictures that stand on their own are further apart than that, the picture is wrong until the next one.
   Bare streams (`.h264`, `.m4v`, `.m2v`, `.hevc`) say no times and are decoded from their start. Past the last
   picture of a file with more sound, the last picture stays, where the file says how long its pictures are.
   The speed changes keep the tone (`atempo`). Pictures more than two seconds late have their decoder started
   again, further on.
5. Headless runs have no clock: the player is "stepped" there, waits for its decoders, and the mixer is moved
   on by the frames, so a run shows the same thing every time.
6. Without `ffmpeg`, WAV, OGG Vorbis, MP3 and FLAC files play through the engine's own decoders (where a
   faster speed is also a higher tone). Other files say what to install. Animated GIF and PNG never need it.
7. A decoder that ends with an error, or is ended, half way through the file stops picture and sound where
   they are, with a message; playing again starts them again. A file whose streams end well before its length
   (more than 5 % and a second) is said to be cut short or damaged. A length that is only an estimate, as in
   some MP3 files, can give that message wrongly.

### Files that cannot be trusted

8. `ffmpeg` gets no input (`-nostdin`), no shell is involved, and the file is named as an absolute path after
   `file:`. It may only use the `file` and `pipe` protocols, and only the demuxers of formats that hold their
   own sound and pictures: playlists and the like (`concat`, HLS, DASH, SDP, numbered pictures) are refused.
9. Sizes are bounded: files with pictures of more than 40 million pixels are refused, single allocations are
   limited, the queues between the programs are small, and only the end of what `ffmpeg` complains is kept, without
   control characters.
10. A decoder ends when its player is dropped, also while a panic unwinds. For a signal or a closed window,
   where nothing is run, Linux sends it a death signal and Windows ends it with the job object of the program.
11. `ffmpeg` still reads the file, so a flaw of its decoders is a flaw here: it should be kept up to date.

### In scripts

12. `te.media.Video` has `.play()`, `.pause()` and `.seek(s)`, `.width` and `.height` (0 for a sound),
    without which a script cannot draw it in proportion, and the read-only `.playing`, `.position`,
    `.duration` (`None` if unknown) and `.ended`, without which it cannot show a time or go on to the next.
    `te.image` takes it with the keywords it takes for an image. A sound file is a video with no picture. Its
    sound is music: `te.music.volume` and the `"music"` bus apply.
13. A video that is playing goes on when the script lets go of it, like a sound. At most 8 play at once (one
    more pauses the oldest), at most 8 have decoders running and at most 8 have pictures; a paused one that is
    not drawn lets its decoders go. Drawn at several sizes, a video is decoded at the largest of them.
14. The memory that the pictures of a video take (the one shown and the ones decoded ahead) counts against the
    memory limit of the script, as that of images does, and stays counted until the script lets go of the
    video. The memory of the `ffmpeg` programs themselves is not counted.
15. A file outside the project needs permission to read it, as any other. The `process` permission is not
    asked: the script cannot choose what is run or with which options.

## Consequences

- The music player of the examples shows the time and goes on to the next song by itself. Scripts are not
  told why a decoder stopped or that a file was cut short; the reason goes to the log.
- Seeking in MPEG and OGG files takes as long as decoding 20 s of them, and in a bare stream as long as
  decoding up to the place.
- `tern view` shows all of it (position, length, speed), since it uses `te-media` directly, and takes
  `--at SECONDS`.
- Playing on a terminal with real pictures is drawn with characters unless `--mode pixel` is asked for: a new
  Sixel picture for every frame is a lot to send.
- With no sound device the sound is silent and timed as usual (ADR 009).
