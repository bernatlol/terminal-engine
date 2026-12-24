#!/usr/bin/env python3
"""Makes the sounds and pictures of the jukebox example, the songs of the music player, and the tones the
decoder tests read.

Everything is computed here: no one else's material. The files are committed, so this only needs to
run after a change. It needs Python and, for the OGG, MP3 and FLAC files, ffmpeg on the PATH.

Usage: python scripts/make-sample-sounds.py
"""

import math
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import wave
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
JUKEBOX = ROOT / "examples" / "assets" / "jukebox"
SONGS = ROOT / "examples" / "tern" / "music" / "songs"
TEST_DATA = ROOT / "engine" / "crates" / "te-audio" / "tests" / "data"
RATE = 22050


def write_wav(path, samples, rate=RATE):
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(rate)
        data = (int(max(-1.0, min(1.0, s)) * 32767) for s in samples)
        out.writeframes(b"".join(struct.pack("<h", s) for s in data))


def tone(seconds, frequency, shape, volume, rate=RATE):
    """One note. `frequency` is a number or a function of the time."""
    phase = 0.0
    samples = []
    count = int(seconds * rate)
    for i in range(count):
        t = i / rate
        phase = (phase + (frequency(t) if callable(frequency) else frequency) / rate) % 1.0
        if shape == "square":
            value = 1.0 if phase < 0.5 else -1.0
        elif shape == "pulse":
            value = 1.0 if phase < 0.25 else -1.0
        else:  # triangle
            value = 1.0 - 4.0 * abs(phase - 0.5)
        # Soft edges, so that nothing clicks.
        edge = min(1.0, i / (0.004 * rate), (count - i) / (0.02 * rate))
        samples.append(value * volume * edge)
    return samples


def coin():
    return tone(0.08, 987.8, "square", 0.35) + tone(0.28, 1318.5, "square", 0.35)


def jump():
    return tone(0.25, lambda t: 220.0 + 2200.0 * t, "pulse", 0.35)


def laser():
    return tone(0.22, lambda t: 1760.0 * 0.5 ** (t / 0.07), "square", 0.35)


def note_frequency(semitones_from_a4):
    return 440.0 * 2.0 ** (semitones_from_a4 / 12.0)


def music():
    """Eight bars of a chiptune that loops: a melody, a bass and a little drum."""
    beat = 0.25
    chords = [(-9, -5, -2), (-12, -9, -5), (-16, -12, -9), (-14, -10, -7)] * 2
    melody, bass, drum = [], [], []
    noise = random.Random(7)
    for bar, chord in enumerate(chords):
        steps = [0, 1, 2, 1, 0, 2, 1, 2] if bar % 2 == 0 else [2, 1, 0, 1, 2, 0, 1, 0]
        for eighth, step in enumerate(steps):
            high = 12 if bar >= 4 and eighth % 4 == 0 else 0
            melody += tone(beat, note_frequency(chord[step] + 12 + high), "pulse", 0.20)
            bass += tone(beat, note_frequency(chord[0] - 12), "triangle", 0.35)
            hit = [noise.uniform(-1, 1) for _ in range(int(beat * RATE))]
            loud = 0.18 if eighth % 4 == 2 else 0.05
            drum += [s * loud * math.exp(-i / (0.02 * RATE)) for i, s in enumerate(hit)]
    return [a + b + c for a, b, c in zip(melody, bass, drum)]


def song(beat, chords, steps, lead):
    """A short tune over `chords`, one per bar: the notes of `steps` on top and a bass under them."""
    melody, bass = [], []
    for bar, chord in enumerate(chords):
        for i, step in enumerate(steps[bar % len(steps)]):
            if step is None:
                melody += [0.0] * int(beat * RATE)
            else:
                melody += tone(beat, note_frequency(chord[step % 3] + 12 * (step // 3)), lead, 0.22)
            bass += tone(beat, note_frequency(chord[0] - 12), "triangle", 0.30 if i % 4 == 0 else 0.18)
    return [a + b for a, b in zip(melody, bass)]


def songs():
    c, g, am, f = (-9, -5, -2), (-14, -10, -7), (-12, -9, -5), (-16, -12, -9)
    return {
        "1 morning": song(0.2, [c, g, am, f] * 3, [[3, 4, 5, 4, 3, None, 5, None], [5, 4, 3, 4, 5, 6, 5, None]], "pulse"),
        "2 lullaby": song(0.4, [f, c, g, c] * 2, [[5, None, 4, 3], [4, None, 3, None]], "triangle"),
        "3 chase": song(0.12, [am, am, f, g] * 4, [[3, 5, 4, 5, 6, 5, 4, 5], [7, 6, 5, 4, 3, 4, 5, 6]], "square"),
    }


def write_png(path, width, height, pixel):
    rows = b"".join(
        b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(width)) for y in range(height)
    )

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows, 9))
        + chunk(b"IEND", b"")
    )


def landscape(night):
    """A hill, a house and the sun, or the same at night with a moon and stars."""
    width, height = 96, 64
    stars = {(random.Random(i).randrange(width), random.Random(i + 99).randrange(30)) for i in range(45)}

    def pixel(x, y):
        hill = 42 + 7 * math.sin(x / 15.0) + 3 * math.sin(x / 5.0)
        # The house: walls, roof, door and a window.
        if 56 <= x < 76 and 34 <= y < 48:
            if 63 <= x < 69 and y >= 40:
                return (74, 44, 30)
            if 58 <= x < 62 and 37 <= y < 41:
                return (255, 214, 90) if night else (120, 180, 230)
            return (150, 92, 80) if night else (214, 120, 96)
        if 25 <= y < 34 and abs(x - 66) <= y - 22:
            return (86, 40, 60) if night else (150, 54, 54)
        if y >= hill:
            stripe = (x + y) % 7 == 0
            if night:
                return (22, 66, 56) if stripe else (16, 50, 46)
            return (92, 178, 70) if stripe else (74, 158, 62)
        if night:
            # A crescent: a disc with another one, of the colour of the sky, taken out of it.
            lit = (x - 20) ** 2 + (y - 13) ** 2 <= 49 and (x - 23) ** 2 + (y - 11) ** 2 > 36
            if lit:
                return (232, 236, 255)
            if (x, y) in stars and (x - 20) ** 2 + (y - 13) ** 2 > 49:
                return (210, 215, 255)
            return (16 + y // 3, 20 + y // 3, 52 + y)
        if (x - 20) ** 2 + (y - 13) ** 2 <= 49:
            return (255, 226, 92)
        return (108 + y * 2, 178 + y, 255)

    return width, height, pixel


def convert(source, target, *codec):
    subprocess.run(
        ["ffmpeg", "-v", "error", "-y", "-i", str(source), "-map_metadata", "-1",
         "-fflags", "+bitexact", "-flags:a", "+bitexact", *codec, str(target)],
        check=True,
    )


def main():
    if shutil.which("ffmpeg") is None:
        sys.exit("ffmpeg is needed for the OGG, MP3 and FLAC files")
    JUKEBOX.mkdir(parents=True, exist_ok=True)
    TEST_DATA.mkdir(parents=True, exist_ok=True)
    SONGS.mkdir(parents=True, exist_ok=True)
    write_wav(JUKEBOX / "coin.wav", coin())
    write_wav(JUKEBOX / "jump.wav", jump())
    write_wav(JUKEBOX / "laser.wav", laser())
    write_png(JUKEBOX / "picture.png", *landscape(False))
    write_png(JUKEBOX / "picture-night.png", *landscape(True))
    with tempfile.TemporaryDirectory() as work:
        source = Path(work) / "music.wav"
        write_wav(source, music())
        convert(source, JUKEBOX / "music.ogg", "-c:a", "libvorbis", "-q:a", "2")
        for name, samples in songs().items():
            source = Path(work) / "song.wav"
            write_wav(source, samples)
            convert(source, SONGS / f"{name}.ogg", "-c:a", "libvorbis", "-q:a", "2")
        # A quarter of a second of a 441 Hz square wave: 50 samples per period.
        source = Path(work) / "tone.wav"
        write_wav(source, [0.5 if i % 50 < 25 else -0.5 for i in range(RATE // 4)])
        convert(source, TEST_DATA / "tone.ogg", "-c:a", "libvorbis", "-q:a", "4")
        convert(source, TEST_DATA / "tone.mp3", "-c:a", "libmp3lame", "-b:a", "64k")
        convert(source, TEST_DATA / "tone.flac", "-c:a", "flac")
    for folder in (JUKEBOX, SONGS, TEST_DATA):
        for path in sorted(folder.iterdir()):
            print(f"{path.relative_to(ROOT)}: {path.stat().st_size} bytes")


if __name__ == "__main__":
    main()
