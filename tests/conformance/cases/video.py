# tern run: --allow files=../../examples/assets
# te.media.Video over a sound file, which needs no ffmpeg: its values, and what wrong calls say.
import te


def check(call):
    try:
        print(call())
    except Exception as e:
        print(type(e).__name__ + ":", e)


song = te.media.Video("../../examples/assets/jukebox/music.ogg")


def state():
    print(song.playing, song.ended, round(song.position, 1), song.width, song.height)


state()
print(round(song.duration, 1))
song.play()
state()
song.seek(1)
song.pause()
state()
song.seek(-5)
state()
te.image(song, 0, 0, w=10)

check(lambda: te.media.Video("none.ogg"))
check(lambda: te.media.Video("res://song.ogg"))
check(lambda: te.media.Video(3))
check(lambda: te.media.Video())
check(lambda: te.media.Video("a", "b"))
check(lambda: song.play(1))
check(lambda: song.seek())
check(lambda: song.seek("a"))
check(lambda: te.image(song, "a", 0))


def write(name):
    if name == "width":
        song.width = 1
    elif name == "height":
        song.height = 1
    elif name == "playing":
        song.playing = True
    elif name == "position":
        song.position = 1.0
    elif name == "duration":
        song.duration = 1.0
    else:
        song.ended = True


for name in ("width", "height", "playing", "position", "duration", "ended"):
    check(lambda: write(name))

frames = [0]


def update(dt):
    frames[0] += 1
    if frames[0] == 1:
        song.play()
    if frames[0] == 30:
        state()
        song.seek(1000)
    if frames[0] == 40:
        state()
        te.quit()


te.run(update)
