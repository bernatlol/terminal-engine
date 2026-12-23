# 001 · Terminal capabilities from the environment

**Status:** accepted (2026-12-14), amended by [002](002-detect-windows-terminal-by-conpty.md) and
[011](011-real-pictures.md), which adds the queries

## Context

The design (`docs/DESIGN.md` §5.1) asks for capabilities to be detected from environment variables **and with queries to the terminal as
a fallback** (DA1 `CSI c` for Sixel, `a=q` for Kitty, `CSI 16 t` for the cell size). Those queries mean sending a
sequence and reading the answer from the input with a timeout. crossterm has no clean way to read arbitrary answers
from the terminal, and the result depends on each terminal and on the input mode.

## Decision

In the first version, detection uses **only environment variables** (`WT_SESSION`, `TERM_PROGRAM`, `TERM`, `COLORTERM`,
`KITTY_WINDOW_ID`) and the operating system. Queries to the terminal are left **for later**, when Sixel and Kitty are
actually used, with their own ADR if needed.

The result is saved in `~/.tern/caps.toml` with a fingerprint of the environment. If the fingerprint changes, the
detection runs again. The glyph test (`tern doctor`) is kept separately, because it depends on the font and not on
the terminal.

## Consequences

- Sixel and Kitty are reported as supported based on the name of the terminal, **without checking**. If a terminal
  announces something it does not do, [011](011-real-pictures.md) fixes it.
- Synchronized output (mode 2026) is always sent. Terminals that do not know it ignore it, so it does not need to be
  detected in order to write.
- Glyphs cannot be detected without looking at them: a person answers the test.
- Drawing real pictures has to add the queries, or confirm that the environment is enough.
