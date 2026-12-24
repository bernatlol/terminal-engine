# A music player: the sample songs, or the files and folders named after the script. When a song
# ends, the next one starts.
# Run it with: python -m te run examples/tern/music
# Your own:    python -m te run --allow files=C:\Music examples/tern/music C:\Music
# WAV, OGG, MP3 and FLAC files play as they are; other kinds need ffmpeg.
import os.path
import sys

import te
from te import color, ui

KINDS = (".wav", ".ogg", ".mp3", ".flac", ".m4a", ".opus", ".aac")
KEYS = "Enter: play/pause  N: next  B: back  R: restart  +/-: volume  Q: quit"


def songs_in(folder):
    names = sorted(te.fs.list(folder))
    return [os.path.join(folder, name) for name in names if name.lower().endswith(KINDS)]


def gather(wanted):
    """The songs to show, those named and those in the folders named, and what to say about the
    names that gave none."""
    if not wanted:
        return songs_in("songs"), []
    found, complaints = [], []
    for name in wanted:
        # What is typed is read from where the program was started.
        path = os.path.abspath(name)
        short = os.path.basename(path) or path
        if path.lower().endswith(KINDS) and not os.path.isdir(path):
            found.append(path)
            continue
        # Listing is what asks for the right to read, when it was not given.
        try:
            inside = songs_in(path)
        except PermissionError:
            complaints.append(f"not allowed to read {short}")
        except FileNotFoundError:
            complaints.append(f"{short} was not found")
        except OSError:
            what = "is not a song" if os.path.isfile(path) else "cannot be read"
            complaints.append(f"{short} {what}")
        else:
            if not inside:
                complaints.append(f"there are no songs in {short}")
            found.extend(inside)
    return found, complaints


files, complaints = gather(sys.argv[1:])
chosen = -1         # the song that was asked for last
song = None         # its te.media.Video, or None if it could not be opened
problem = "; ".join(complaints)


def title(path):
    return os.path.splitext(os.path.basename(path))[0]


def clock(seconds):
    """1:05, or ? for a length that the file does not say."""
    if seconds is None:
        return "?"
    return f"{int(seconds) // 60}:{int(seconds) % 60:02d}"


def say():
    """Puts on the screen what is going on."""
    if not files:
        status.text = problem or "There are no songs here."
    elif chosen < 0:
        status.text = problem or "Choose a song and press Enter."
    elif song is None:
        status.text = problem
    else:
        word = "Playing" if song.playing else "Ended" if song.ended else "Paused"
        times = f"{clock(song.position)} / {clock(song.duration)}"
        status.text = f"{word}: {title(files[chosen])}  {times}"
    toggle_button.text = "Pause" if song and song.playing else "Play"


def play(index):
    global chosen, song, problem
    if not files:
        return
    if song:
        song.pause()
    chosen = index % len(files)
    songs.selected = chosen
    song, problem = None, ""
    try:
        song = te.media.Video(files[chosen])
    except PermissionError:
        problem = f"Not allowed to read {title(files[chosen])}."
    except (OSError, ValueError) as error:
        problem = str(error).replace("te.media.Video: ", "")
    else:
        song.play()
    say()


def follow():
    """A few times a second: the time, and the next song when one ends."""
    if song and song.ended:
        # Those that cannot be opened are passed over. After the last one it stays.
        for index in range(chosen + 1, len(files)):
            play(index)
            if song:
                return
    say()


def toggle():
    if song is None:
        play(max(0, songs.selected or 0))
        return
    if song.playing:
        song.pause()
    else:
        # From the start, if it had ended.
        song.play()
    say()


def choose(index):
    """Enter or a click on a song: play it, or pause it if it is the one playing."""
    if index == chosen and song:
        toggle()
    else:
        play(index)


def step(by):
    play(chosen + by if chosen >= 0 else songs.selected or 0)


def restart():
    if song:
        song.seek(0)
        song.play()
        say()


def set_volume(value):
    te.music.volume = value / 100


def louder(by):
    volume.value = te.clamp(volume.value + by, 0, 100)
    set_volume(volume.value)


app = te.App(title="Music player", fps=30)

status = ui.Label("", wrap=True, color=color("#ffd24a"))
songs = ui.List([title(path) for path in files], grow=1, on_activate=choose)
toggle_button = ui.Button("Play", on_click=toggle)
volume = ui.Slider(0, 100, value=100, step=5, grow=1, on_change=set_volume)

app.root.add(ui.VBox(width="100%", height="100%", children=[
    ui.Panel("Music player", grow=1, border="round", padding=(0, 1), children=[
        ui.VBox(grow=1, gap=1, children=[
            status,
            songs,
            ui.HBox(gap=2, children=[
                ui.Button("Back", on_click=lambda: step(-1)),
                toggle_button,
                ui.Button("Next", on_click=lambda: step(1)),
                ui.Button("Restart", on_click=restart),
            ]),
            ui.HBox(gap=1, children=[ui.Label("Volume"), volume]),
        ]),
    ]),
    ui.Label(KEYS, color=color("#8090b0")),
]))

ui.shortcut("q", te.quit)
ui.shortcut("esc", te.quit)
ui.shortcut("p", toggle)
ui.shortcut("n", lambda: step(1))
ui.shortcut("b", lambda: step(-1))
ui.shortcut("r", restart)
ui.shortcut("+", lambda: louder(10))
ui.shortcut("=", lambda: louder(10))
ui.shortcut("-", lambda: louder(-10))

say()
te.every(0.2, follow)
app.run()
