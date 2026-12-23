# 002 · Windows Terminal is also recognised by its pseudo console

**Status:** accepted (2026-12-19). Amends [001](001-terminal-capabilities-by-env.md); amended by
[011](011-real-pictures.md), which asks for Sixel.

## Context

When a program is started by double click and Windows Terminal is the default terminal (the Windows 11 default), the
program does **not** receive `WT_SESSION`. Detection by variables alone then reports the old console (conhost), with
no Sixel and no synchronized output. This was seen in practice: `tern doctor`, started with
`Terminal Engine.bat` inside a Windows Terminal window, was cached as conhost.

A console program can tell whether a modern terminal is showing it: under ConPTY, the console window has the class
`PseudoConsoleWindow`.

## Decision

- If no variable identifies the terminal and the console is a pseudo console, the terminal is taken to be Windows
  Terminal and reported as `Windows Terminal (probably)`.
- Terminals that also use ConPTY and can be recognised by their variables (VS Code, WezTerm, Alacritty, JetBrains)
  are checked first.
- Detection is no longer read from the cache: it is cheap and runs every time, so a change in the detection rules
  takes effect at once. `~/.tern/caps.toml` still keeps the glyph answers, plus a copy of the last detection.

## Consequences

- An unknown ConPTY host is taken for Windows Terminal. Nothing that exists today depends on the difference except
  the Sixel flag, and Sixel must be confirmed with a DA1 query before it is used.
- The console window check is Windows-only; other systems are not affected.
