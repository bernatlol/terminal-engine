# Notes: a list of notes and an editor, made of the widgets of te.ui. Every change is saved at once with
# te.save: a window that is closed gives a script no time to save anything. If another window of this
# program saved in between, its notes are added to the list instead of being written over.
# Run it with: tern run examples/tern/notes
import time

import te
from te import color, ui

SOFT = color("#8f89bd")
# If the saved notes cannot be read they are left as they are, and the next of these is used.
KEYS = ["notes", "notes-2", "notes-3", "notes-4"]

WELCOME = {
    "title": "Welcome 👋",
    "body": "This is a note. Write what you like: áéíóú ñ ç, and emoji too 🎉\n\n"
            "Ctrl+N makes a new note.\nEsc goes back to the list, and from the list it leaves.\n"
            "Everything is saved by itself.",
}


def parse(kept):
    """The notes in saved data. Data of another shape is an error."""
    found = []
    for note in kept["notes"]:
        title, body = note["title"], note["body"]
        if not (isinstance(title, str) and isinstance(body, str)):
            raise ValueError("a note that is not text")
        found.append({"title": title, "body": body})
    return found


def load(key):
    """te.load, trying again when the file cannot be opened: something else may hold it a moment."""
    for _ in range(4):
        try:
            return te.load(key)
        except OSError:
            time.sleep(0.25)
    return te.load(key)


def read_notes():
    """The saved notes, the key they are kept under, and what to tell about it."""
    warning = ""
    for key in KEYS:
        try:
            kept = load(key)
            if kept is None:
                return [dict(WELCOME)], 0, key, warning
            found = parse(kept)
            current = kept.get("current", 0)
            current = current if type(current) is int and 0 <= current < len(found) else 0
            return found, current, key, warning
        except OSError as error:
            # The file may well be fine: better to stop than to start another list.
            raise SystemExit(f"The saved notes cannot be opened now, try again: {error}")
        except (ValueError, TypeError, KeyError, AttributeError):
            warning = f"The saved notes \"{key}\" cannot be read and were left alone."
    raise SystemExit("None of the saved notes can be read: see ~/.tern/saves.")


notes, current, key, warning = read_notes()
on_disk = [dict(note) for note in notes]    # as this window last read or wrote them
dirty = False           # something is not on disk yet
failed = ""             # why the last save did not work
leaving = False         # Quit was asked for once while the notes could not be saved
joined = False          # notes of another window were added to the list


def others():
    """The notes another window saved since this one last did, that are not in the list."""
    try:
        kept = te.load(key)
        theirs = [] if kept is None else parse(kept)
    except (ValueError, TypeError, KeyError, AttributeError):
        return []
    if theirs == on_disk:
        return []
    known = {(note["title"], note["body"]) for note in on_disk + notes}
    return [note for note in theirs if (note["title"], note["body"]) not in known]


def entry(note):
    """The line of a note in the list."""
    words = note["title"].strip()
    if not words:
        lines = note["body"].strip().splitlines()
        words = lines[0].strip() if lines else "(empty note)"
    return words


def say(words, tint=None):
    status.text = words
    status.color = tint or SOFT


def counted():
    return f"{len(notes)} note" + ("" if len(notes) == 1 else "s")


def pull():
    """Takes what is written in the fields into the note. A widget calls its function a step later, so
    this is also done before anything that leaves the note or saves it."""
    global dirty
    if not notes:
        return
    note = notes[current]
    if note["title"] != title.value or note["body"] != body.value:
        note["title"], note["body"] = title.value, body.value
        dirty = True


def write():
    """Saves the notes if they changed. Says whether they are on disk now."""
    global dirty, failed, on_disk, joined
    pull()
    if not dirty:
        return True
    try:
        added = others()
        if added:
            empty = not notes
            notes.extend(added)
            if empty:
                show()
            else:
                listing.items = [entry(note) for note in notes]
                listing.selected = current
        te.save(key, {"notes": notes, "current": current})
    except (OSError, ValueError, TypeError) as error:
        failed = str(error)
        say(f"Not saved: {failed}", color("#ff6470"))
        return False
    dirty = False
    failed = ""
    on_disk = [dict(note) for note in notes]
    joined = joined or bool(added)
    if joined:
        # It stays said: two windows at once are worth noticing.
        say(f"Saved · {counted()}, with those of another window", color("#ffb454"))
    else:
        say(f"Saved · {counted()}")
    return True


def changed(_value=None):
    global leaving
    pull()
    if not dirty:
        return
    leaving = False
    listing.items = [entry(note) for note in notes]
    listing.selected = current
    write()


def show():
    """Puts the current note in the editor and the list."""
    note = notes[current] if notes else {"title": "", "body": ""}
    title.value = note["title"]
    body.value = note["body"]
    title.enabled = body.enabled = delete_button.enabled = bool(notes)
    listing.items = [entry(one) for one in notes]
    if notes:
        listing.selected = current


def select(index):
    global current
    if index != current and 0 <= index < len(notes):
        write()
        current = index
        show()


def edit(_index=None):
    if notes:
        body.focus()


def new_note():
    global current, dirty
    if confirm.visible:
        return
    pull()
    notes.append({"title": "", "body": ""})
    current = len(notes) - 1
    dirty = True
    show()
    write()
    title.focus()


def ask_delete():
    if notes and not confirm.visible:
        pull()
        question.text = f"Delete \"{entry(notes[current])[:30]}\"?"
        confirm.visible = True
        keep.focus()


def cancel_delete():
    confirm.visible = False
    listing.focus()


def delete_note():
    global current, dirty
    confirm.visible = False
    notes.pop(current)
    current = max(0, min(current, len(notes) - 1))
    dirty = True
    show()
    write()
    listing.focus()


def leave():
    global leaving
    # A second request leaves even when saving fails: the notes are printed then.
    if write() or leaving:
        te.quit()
    else:
        leaving = True
        say(f"Not saved: {failed}. Quit again to leave anyway.", color("#ff6470"))


def back():
    """Esc goes from the editor to the list, and from the list out."""
    if title.focused or body.focused:
        listing.focus()
        write()
    else:
        leave()


app = te.App(title="Notes", mode="half", fps=30)

listing = ui.List([], grow=1, on_select=select, on_activate=edit)
delete_button = ui.Button("Delete", on_click=ask_delete)
title = ui.TextInput(placeholder="Title", on_change=changed, on_submit=edit)
body = ui.TextArea(placeholder="Write here…", grow=1, wrap=True, on_change=changed)
status = ui.Label("", wrap=False, height=1, color=SOFT, margin=(0, 1))
help_line = ui.Label("", wrap=False, height=1, text_align="center", color=SOFT)
window = ui.VBox(width="100%", height="100%", background=color("#141228"), children=[
    ui.HBox(grow=1, children=[
        ui.Panel(title="Notes", border="round", width="32%", min_width=23, max_width=36, children=[
            listing,
            ui.HBox(gap=1, justify="center", children=[
                ui.Button("New", on_click=new_note), delete_button]),
        ]),
        ui.Panel(title="Editor", border="round", grow=1, children=[title, ui.Label(""), body]),
    ]),
    status,
    help_line,
])
question = ui.Label("", text_align="center")
keep = ui.Button("Keep it", on_click=cancel_delete)
confirm = ui.Dialog("Delete note", visible=False, width=40, border="round",
                    on_close=lambda: listing.focus(), children=[
    ui.VBox(gap=1, padding=(0, 1), children=[
        question,
        ui.HBox(gap=2, justify="center", children=[keep, ui.Button("Delete it", on_click=delete_note)]),
    ])])
app.root.add(window)
app.root.add(confirm)

def fit_help(cols, rows):
    """The keys, as many as the window has room for."""
    words = "Tab: move  Enter: edit  Esc: back  Ctrl+N: new  Ctrl+D: delete  Ctrl+Q: quit"
    if te.text_width(words) > cols:
        words = "Ctrl+N: new  Ctrl+D: del  Ctrl+Q: quit"
    help_line.text = words


fit_help(te.screen.cols, te.screen.rows)
te.on_resize(fit_help)
ui.shortcut("ctrl+n", new_note)
ui.shortcut("ctrl+d", ask_delete)
ui.shortcut("ctrl+s", write)
ui.shortcut("ctrl+q", leave)
ui.shortcut("esc", back)

show()
listing.focus()
say(warning or f"{counted()} · saved by itself", color("#ffb454") if warning else None)

try:
    app.run()
except KeyboardInterrupt:
    pass                # Ctrl+C is another way to leave
finally:
    # Also after Ctrl+C or an error: what was written must not be lost.
    if not write():
        print("The notes could not be saved. This is what they say:")
        for note in notes:
            print(f"\n--- {note['title']} ---\n{note['body']}")
