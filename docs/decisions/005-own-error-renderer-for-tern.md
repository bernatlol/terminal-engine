# 005 · Tern error messages are drawn by our own small renderer

**Status:** accepted (2026-12-19)

## Context

The first design named the `ariadne` crate for error messages with line, column and underline.

## Decision

`tern-lang` has its own `Diagnostic::render`, without `ariadne`. The language crate then depends only on
`unicode-ident` and `unicode-normalization`, which it needs to read names as Python does.

## Consequences

- Errors show one place with its underline. Notes that point at a second place would need more code, or a
  renderer crate later; callers only use `Diagnostic::render`, so that change stays inside `tern-lang`.
