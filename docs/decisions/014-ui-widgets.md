# 014 · How the interface widgets work

**Status:** accepted (2026-12-23)

## Context

`docs/DESIGN.md` §5.9 and `docs/API.md` §10 name the widgets and ask for flexbox layout in cells, wide characters that
align, keyboard and mouse navigation, shortcuts and themes. They do not say how the Rust side reports what the
user did, how the interface sits on a game, or what a cell grid with one character per cell does with a grapheme
made of several.

## Decision

- **A retained tree with ids.** `te_ui::Widget` describes widgets; `Ui` holds them and gives each a `WidgetId`
  that is never reused, so a script can keep a handle to a removed widget safely.
- **Events, not callbacks.** `Ui::take_events` returns what the user did (`Click`, `Change`, `Submit`,
  `Select`, `Activate`, `Close`, `Shortcut`). `te-ui` stores no closures; the scripting layer calls the
  script's functions from these events.
- **The interface is drawn over a grid of cells**, after the picture of the game has been encoded into it.
  `Ui::handle` returns whether it used the event, so a game takes only what is left. `te-ui` depends on
  `te-core`, `te-gfx` (image views) and `taffy`, not on the terminal or the game loop.
- **One cell holds one character.** A grapheme cluster is shown by its characters that take room; zero-width
  ones are not sent. An emoji sequence joined with U+200D, or with a skin tone, is shown by its first emoji.
  What is measured is what is drawn, so columns stay aligned on every terminal. Cursor movement and deletion
  still treat the whole cluster as one.
- **Focus.** Tab and Shift+Tab follow tree order; arrows that the focused widget does not use go to the nearest
  widget in that direction. The first widget takes the focus by itself unless `set_auto_focus(false)`, which a
  game with a button on screen needs so that it keeps its arrows. With it off, a click on a cell without a
  widget, or Esc, takes the focus away again.
- **Tab in a text area.** It moves the focus, as everywhere, so that a form is filled in with the keyboard. A
  text area that holds code sets `tab_indents`: there Tab indents (spaces up to the next multiple of four
  columns, or four more before each selected line) and Shift+Tab is the way out. It is opt-in, so that no
  program changes behaviour. A program that uses it says on screen how to leave the area.
- **Dialogs.** The one shown last is on top and takes all input. Closing a dialog gives the focus back to what
  had it when that dialog opened. A dialog with more than fits on the screen scrolls, like a scroll view: it
  follows the focus, the arrows and the wheel, and has a scroll bar on its right edge.
- **Releases.** The release of a key or mouse button belongs to whoever got its press, so a game never misses
  the release of something it saw go down.
- **Shortcuts.** `ctrl`, `alt` and function keys act before the focused widget; plain keys only if the widget
  did not use them, so typing is never stolen. A terminal that cannot tell Ctrl+Shift from Ctrl sends the
  latter.
- **Clipboard.** Ctrl+X and Ctrl+V use a clipboard inside the program. Ctrl+C always ends the program (the
  engine's rule), so there is no copy key; `te.clipboard` can feed it later.
- **What scrolls gives way.** A box that holds a list, table, text area, menu, scroll view or picture, at any
  depth, may be lower than all it holds, down to the rows of what does not scroll plus one, so that what follows
  it stays on screen. A menu takes no more rows than there are, and scrolls. On a page that scrolls, the wheel
  over a slider scrolls the page.
- **Boxes are kept.** Widgets other than frames paint only inside their rectangle. Centred or end-aligned
  content that does not fit starts at the start.
- **Narrow places.** A wrapped label is not squeezed under 8 cells (or its longest word, if shorter). A row
  of tab titles that does not fit starts where the selected one can be seen, with `‹` and `›` for the rest.
- **Themes without color.** `Theme::mono` marks disabled buttons with `( )` instead of `[ ]`, and writes
  placeholders in italics.
- **Limits.** Widgets nested more than 48 deep are not shown. A text field holds up to 4 MiB. A size in percent
  counts up to 10000 %, and no widget reaches further than a million cells.
- **References.** `tests/golden/ui-*` has a picture (colors) and a text grid (characters, since the built-in
  font has no ideographs or emoji, ADR 004) of each screen. Drawing uses no floating-point library functions
  that differ between systems.

## Consequences

- `docs/API.md` §10 names what scripts use, the callbacks, shortcuts and `add_tab` among it (see below).
- Zero-width characters are not shown: decomposed accents lose the accent, and the same happens to Thai and
  Devanagari vowel signs and to decomposed Hangul, of which only the leading consonant is seen. Showing them
  needs cells that hold a whole cluster (or a normalisation table for some cases); the text itself is kept as
  written.
- Flags made of two regional indicators are shown as their two letters' symbols, as many terminals do.
- `WebView` was a placeholder until there was a browser; now it shows the one given to it (ADR 015).

## In the scripting API

- **A widget is a node**, so that `app.root.add(panel)`, `find`, `visible` and the rest need nothing of their
  own. `te-api` keeps the widgets of one `Ui` arranged as the nodes are; `te-ui` can hold a widget that is
  nowhere (`Ui::create`, `Ui::set_children`), which keeps what it is set to until it comes on screen.
- **Callbacks** are kept alive by the widget's script object, not by the engine, so that a widget and the
  methods it calls are freed together. A shortcut's function is held by the engine until the window closes.
- **The web view** is the light browser of ADR 015, embedded (with `local_network` for addresses of this computer
  or the local network: see there). A program must declare `network = true` to give it
  an address: the question for what is not declared is not made yet, so the address is refused.

