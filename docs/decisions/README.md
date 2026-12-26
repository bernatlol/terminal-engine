# Decision records

Why parts of the engine and the language are the way they are. Each record gives the context, the decision
and its consequences. Numbers 012, 024, 026 and 027 are not used.

- [001 · Terminal capabilities from the environment](001-terminal-capabilities-by-env.md)
- [002 · Windows Terminal is also recognised by its pseudo console](002-detect-windows-terminal-by-conpty.md)
- [003 · Windows keyboard and mouse input is read from the console directly](003-read-the-windows-console-input-directly.md)
- [004 · Snapshots draw text with a small built-in bitmap font](004-snapshot-text-uses-a-bitmap-font.md)
- [005 · Tern error messages are drawn by our own small renderer](005-own-error-renderer-for-tern.md)
- [006 · Choices in the 3D API where the design is silent](006-3d-api-choices.md)
- [007 · Tern runs on a typed bytecode enum, a handle-based heap and CPython's set layout](007-tern-vm-design.md)
- [008 · On Linux the terminal is also restored on signals, `abort` and `exit`](008-restore-the-terminal-on-unix.md)
- [009 · Audio and assets](009-audio-and-assets.md)
- [010 · Exceptions, classes, generators and coroutines in Tern](010-classes-exceptions-and-coroutines.md)
- [011 · Real pictures: asking the terminal, the protocols, and text over them](011-real-pictures.md)
- [013 · Node tree and physics](013-nodes-and-physics.md)
- [014 · How the interface widgets work](014-ui-widgets.md)
- [015 · The light browser](015-light-browser.md)
- [016 · Modules, the standard library, the prompt and the limits of a script](016-modules-standard-library-and-interruption.md)
- [017 · The engine's public API, in Rust](017-engine-api.md)
- [018 · What the machine gives a host that runs an edited module again](018-hot-reload-primitives.md)
- [019 · Reload on save](019-hot-reload.md)
- [020 · Video and sound files through ffmpeg](020-multimedia.md)
- [021 · What `tern fmt` may write, and where the help of `te` comes from](021-developer-tools.md)
- [022 · The Python package](022-python-package.md)
- [023 · The full browser](023-full-browser.md)
- [025 · Standalone builds](025-standalone-builds.md)
- [028 · Tern Home](028-tern-home.md)
