# 004 · Snapshots draw text with a small built-in bitmap font

**Status:** accepted (2026-12-19)

## Context

The first design wanted `--snapshot` PNG files with block characters drawn by their shape and text drawn with an
embedded OFL font such as JetBrains Mono. That needs a font file in the repository and a font rasteriser.

## Decision

Text in snapshots uses the 8 × 8 bitmap font of the `font8x8` crate (public domain glyphs), stretched to 8 × 16.
Block, braille and shade characters are drawn exactly by their shape, as planned.

## Consequences

- Snapshots are deterministic and have no font files to ship. Letters do not look like the user's terminal.
- Characters outside the font (CJK, most symbols) appear as hollow boxes.
- A real font can replace it later without changing the callers of `te_gfx::raster`.
