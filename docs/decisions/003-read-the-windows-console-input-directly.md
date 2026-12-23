# 003 · Windows keyboard and mouse input is read from the console directly

**Status:** accepted (2026-12-19)

## Context

The design (`docs/DESIGN.md` §2) uses `crossterm` for the terminal, including input. For games it is not enough on Windows:

- It drops Shift, Ctrl and Alt pressed on their own, so `key_down("shift")` cannot work.
- It identifies a key by the character it types. If Shift changes between press and release, the release names a
  different key and the first one stays held for ever.

## Decision

- On Windows, `te-term` reads the input records itself (`console_input.rs`). A key is identified by its virtual
  key code; the typed character travels separately in `KeyEvent::text`. Losing the focus releases every key.
- `crossterm` is still used for raw mode, the screen, and all input on other systems (with the kitty keyboard
  protocol when the terminal has it). It is also the fallback if the console cannot be opened.
- The event types live in `te-core::input`.

## Consequences

- One more piece of Windows code to maintain, covered by unit tests on the translation and checked by sending
  key sequences to a real pseudo console (`scripts/conpty.py`).
- The mouse is reported in cells. Pixel positions (SGR-pixels) are not available through the
  Windows console; `Input` gives the center of the cell.
- Gamepads use XInput through `gilrs`: its default backend gives nothing to a program without its own window.
  Rumble (`docs/API.md` §5) is not implemented yet.
