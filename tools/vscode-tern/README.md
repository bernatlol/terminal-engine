# Tern for VS Code

For `.tern` files:

- colors;
- live errors: syntax, undefined names, modules that are not there, names that `te` does not have, and
  literals that do not fit their annotation;
- completion after a dot: everything in `te`, the members of the objects whose class the text tells
  (`s = te.Sprite()`, then `s.`), those of your classes and of the modules of the project;
- hover help for `te` and for your functions and classes, and go to definition in the project;
- `Format Document`, which does what `tern fmt` does.

It is plain JavaScript with no dependencies: there is nothing to `npm install`. What it knows of a name
comes from reading the file, so it says nothing about what only running the program would tell.

## Install

On Windows, close VS Code and double-click `Install VS Code extension.bat` in the `play` folder of
the repository. It builds `tern`, puts it inside the extension and installs both.

By hand: build `tern` (`cargo build --release -p tern-cli` in `engine/`), then in VS Code run
`Developer: Install Extension from Location...` and choose this folder. Either put `tern` in the
`PATH`, set `tern.serverPath`, or copy the program to `bin/` inside this folder.

## Parts

| File | What it is |
|---|---|
| `syntaxes/tern.tmLanguage.json` | The TextMate grammar. |
| `language-configuration.json` | Comments, brackets and indentation. |
| `extension.js` | Connects VS Code with the language server. |
| `lsp.js` | The protocol client, usable without VS Code. |
| `vsix/` | The two files that turn this folder into an installable package. |

The server is `tern lsp` (crate `tern-lsp`). The output panel `Tern` shows what goes wrong.
