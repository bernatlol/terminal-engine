# 011 · Real pictures: asking the terminal, the protocols, and text over them

**Status:** accepted (2026-12-23). Amends [001](001-terminal-capabilities-by-env.md) and
[002](002-detect-windows-terminal-by-conpty.md).

## Context

This adds the `pixel` mode of `docs/DESIGN.md` §5.2: Sixel, Kitty graphics and iTerm2 images. ADR 001 left the queries
to the terminal for this work, and ADR 002 asked for Sixel to be confirmed by the terminal before it is used.

## Decision

### Asking the terminal

- One write asks everything: the Kitty query (`a=q`), XTVERSION, the cell and text area sizes (`CSI 16 t`,
  `CSI 14 t`), the Sixel color registers and geometry (XTSMGRAPHICS), and last DA1 (`CSI c`). Every terminal
  answers DA1 and answers come in order, so once it is in nothing else is coming.
- The wait is 2 s for a terminal that says nothing. Once it has started to answer, it goes on until 2 s of
  silence, 10 s at most. What has arrived and is unread after a time out is thrown away.
- Keys typed meanwhile arrive mixed with the answers: they are given to the program when it starts to read
  input. Ctrl+C ends the wait at once, and `tern view` then leaves without taking the screen.
- An answer can still come after that, when the program is running. For 30 s after an unanswered question,
  the strings among them (`ESC P ... ESC \` and `ESC _ ... ESC \`, which crossterm gives as keys) are
  recognized and dropped; crossterm knows the other answers and drops them itself. A late answer that
  arrives in pieces far apart, or on Windows, can still be taken for typing.
- Outside Windows the question is asked while the terminal is being entered, by every program, before
  crossterm asks about the keyboard. That question ends with DA1 too: asked first, its answer from a
  terminal more than 2 s away would be taken for the end of the question about pictures, and the real
  answers would arrive as typing.
- Nothing is asked when input or output is not a terminal, in the background (Unix) or with `TERM=dumb`, nor
  by `tern view` when it only writes files (`--snapshot`, `--text`, `--ansi`): those go by the last answers
  kept for this terminal and by the environment, and Sixel when `--mode pixel` finds no protocol. The
  Kitty query is left out for the classic console, the Linux console and Apple Terminal, which would print it,
  and inside tmux and screen, which keep it as the title of the window (`TERM` starting with `tmux` or
  `screen`, or `TMUX` set and `TERM` not Kitty's or Ghostty's).
  The line is wiped after the queries in case some other terminal prints part of one.
- On Windows the console is put in virtual terminal input and output mode for the question only, and put
  back. The keyboard code of [003](003-read-the-windows-console-input-directly.md) is not touched.
- The terminal is asked on every run: it takes milliseconds, and the same environment variables do not mean
  the same terminal. `~/.tern/caps.toml` keeps the last complete answers, and they are used only when a
  terminal with the same variables stays silent.
- Sixel is used only when DA1 says so. Kitty and iTerm2 can also be taken from the environment when there is
  no answer. With a whole answer, iTerm2 images are used only if the name in it is iTerm2's or WezTerm's:
  `TERM_PROGRAM` and `LC_TERMINAL` are inherited by terminals started from their shells, which would get
  pictures they ignore. An iTerm2 too old to give its name gets Sixel, which it reports. Inside tmux the variables of the outer terminal are ignored.
- tmux (XTVERSION starts with `tmux`) is not believed about Sixel. tmux 3.4 built with it puts attribute 4
  in its DA1 whatever the attached terminal can draw, and shows a box of `+` where the picture would be
  (seen with tmux 3.4). Inside it pictures are drawn with characters, unless `TERN_GRAPHICS=sixel` or
  `tern view --mode pixel` asks for Sixel. Asking tmux about its client (`#{client_termfeatures}`) would
  mean running a program, and was left out.

### Choosing

- iTerm2 (iTerm2 and WezTerm), else Kitty, else Sixel, else characters.
- The variable `TERN_GRAPHICS` (`sixel`, `kitty`, `iterm2`, `none`) overrides the choice. It is new, for the
  person whose terminal says something that is not so.
- Cell size: the answer to `CSI 16 t`; the new size the system reports if the font has been zoomed since (not
  on Windows); the system's; the text area divided by the cells; 10 × 20, which Windows Terminal uses.
- `tern view`: `--mode auto` (the default) shows a picture in real pixels when the terminal can, unless
  `--colors` is given, and in mosaic otherwise. Models start in a cell mode, as they redraw constantly.
  `--mode pixel` insists: on a terminal that says nothing it sends Sixel. One that answered, without any
  protocol, is believed (and so is `TERN_GRAPHICS=none`): the viewer draws mosaic and says
  "no real pictures here".
- Games ask for `pixel` by name and get `mosaic` where it is not possible; `screen.mode` says which one they
  got. `auto` in a game, when `te.run` exists, should pick a character mode (Sixel on every frame is
  heavy, `docs/DESIGN.md` §8).
- The classic console gets no sextants in mosaic unless the glyph test says its font has them.

### Sending

- Sixel is our own encoder. A picture with no more colors than the terminal has registers (up to 256) keeps
  them; otherwise a palette is made for it by median cut over a histogram. Its cells are boxes of 8 x 8 x 8
  colors, each cut into 8, 64 or 512 when the picture has colors in few boxes (65536 cells at most): a dark
  picture or a sky would otherwise get one color per box and show bands. Dithering is the viewer's choice
  and off by default. Bands are encoded in parallel.
- Kitty and iTerm2 carry a PNG (the `image` crate, fast compression), so there is no new dependency. Kitty
  always uses the same image and placement numbers, which replaces the previous picture, asks for no answers,
  and places it below the cell backgrounds. The image is removed when the terminal is given back, however
  the program ends; on Unix the leaving sequences start with the end of a string, as a signal can cut a
  picture short (see [008](008-restore-the-terminal-on-unix.md)).
- The cells of a picture's area that are blank show it. With Sixel and iTerm2, writing on a cell wipes the
  picture there, so text is written after the picture, blank cells under it are never written, and the picture
  is sent again when text leaves it. A character there with no background of its own gets the average color of
  the pixels behind it. With Kitty the picture is a layer under the text.
- A picture is sent only when it changes.

### Sizes

- A Sixel picture's height is cut to a multiple of 6.
- With Sixel and iTerm2 a picture over the whole screen leaves the last row out: a Sixel picture that reaches
  it scrolls the screen (seen in xterm). A game's canvas is that much shorter, and the row left out is black like the rest of
  a cleared canvas.
- A game gets `mosaic` when the largest picture would leave more than a tenth of the columns or of the rows
  out, as in an xterm window wider than its 1000 pixels: the canvas, the cells and the text go together.
  `tern view` shows a smaller picture, centered.
- The pixels of the last row of a Sixel picture that the cut to a multiple of 6 leaves out, up to 5, have
  the background of the terminal. Filling them means reaching the row below, which can scroll the screen.
- A side is at most 4096 pixels. The Sixel geometry a terminal reports is often just the size of the window
  when asked, so it is kept only when it is smaller than the window (for xterm, at least 1000 × 1000).

## Consequences

- Checked on Linux with xterm (Sixel), Kitty 0.32 (its own protocol), xterm.js 5.5 with its image add-on
  (Sixel and iTerm2), libsixel and by decoding our own output. Windows Terminal, the classic console, iTerm2
  and WezTerm have not been tried.
- On a terminal without synchronized output (xterm), text over a moving Sixel picture can flicker.
- xterm.js shows nothing when several iTerm2 images over the same cells arrive in one piece. It is given
  Sixel, so this does not reach users.
- A Sixel frame of 1200 × 798 pixels with more colors than fit takes about 10 ms to encode and 200 KB to
  send, on 4 cores. Busier pictures take more: the walk example was measured at about 500 KB a frame at
  1200 x 800, and 1.1 MB at 2000 x 1200. Full-screen games at 60 fps depend on the terminal keeping up.
- A PNG made for speed is two to three times that size, for Kitty and iTerm2: at 1200 x 800 the walk
  example takes 0.9 to 1.5 MB a frame, depending on what is in view, and the sample house in `tern view`
  about 400 KB (250 KB with Sixel). The walk example at 60 fps is then up to 90 MB/s, which a local
  terminal may keep up with and a connection over ssh will not: there, a character mode is the one to use.
- While the terminal is being asked in raw mode that nobody else turned on, SIGHUP, SIGINT, SIGQUIT and
  SIGTERM are held back and raised again once the modes are restored. Only `SIGKILL` and the like can leave
  the terminal in raw mode there.
