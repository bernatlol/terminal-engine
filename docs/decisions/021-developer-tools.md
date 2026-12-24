# 021 · What `tern fmt` may write, and where the help of `te` comes from

**Status:** accepted (2026-12-24).

## Context

`tern fmt` writes over the files of users, so a mistake of the formatter costs them their text. `tern doc`,
completion and hover need, for every name of `te`, its parameters and a sentence. The names are listed in
`te-api` and explained in [API.md](../API.md), but neither holds them in a form that a program can show: the
lists have no parameters, and the document is prose and tables.

## Decision

**The formatter checks its own work.** A file is written only if the result parses to the same tree, spells
the same names, keywords and literals in the same order, has every comment after the same words, and does not
change if formatted again. Otherwise it is left as it is, with the reason. For files it also keeps what the
tree does not hold: parentheses, the layout of headers and decorators of several lines, `else:` with an `if`
in it, the order of arguments and the column of aligned comments. The file is replaced by renaming a complete
new one over it.

**One file describes `te`.** `tern-lsp/src/reference.txt` has a line for each name: how it is declared and
one sentence. `tern doc`, completion, hover and the check of names of `te` read it. API.md stays the contract.
The tests of `tern-lsp` fail when a name of `te-api` has no line, when a member or a parameter name differs
from what a script finds, or when a name is not in API.md.

**Editors read text, not trees.** A file being typed rarely parses, so completion, hover and go to definition
work on its lines. They follow what the text says (a constructor, an annotation, `self.x = ...`, an import)
and offer nothing where it does not say.

## Consequences

- A new name of the API needs its line in `reference.txt`; the tests say which.
- A few correct files are not formatted, such as one that writes a name with compatibility letters (`ﬁ`).
- Completion can miss members that only running the program would tell, and never looks into subscripts.
- `tern check` reports `te.` names and project modules that are not there. It says nothing where the file
  tries them (`try`, `hasattr`) or where a module makes names up as it runs.
