# Tern for VS Code

Colors for `.tern` files, live errors (syntax and undefined names), completion of `te.` and
`Format Document`. It is plain JavaScript with no dependencies: there is nothing to `npm install`.

The completion of `te.` follows the planned scripting API (`docs/API.md` in the repository). Scripts
cannot use `te` yet: `tern run` finds no module of that name.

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
