# Helping with Terminal Engine

You do not need to know how to program: telling well what fails is already a big help.

## Telling us about a problem or an idea

[Open an issue](https://github.com/bernatlol/terminal-engine/issues/new/choose) and pick **Something fails**
or **I have an idea**. First look whether it is [already there](https://github.com/bernatlol/terminal-engine/issues).

- Say which terminal you use. Many problems only happen in one.
- A screenshot or a photo of the screen helps more than a description.

## Changing the code

The project is under the [GPL-3.0](LICENSE) with the [additional terms](NOTICE.md) of its notice. What you send
is shared under the same license and terms.

For something big, open an issue first in any case, so that you do not spend time on something that does
not fit.
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) explains how to build it, where everything is and how to check it.
[docs/DESIGN.md](docs/DESIGN.md) says how it is designed, and [ROADMAP.md](ROADMAP.md) what is still missing.

What a change needs:

- **English** in the code, the comments, the documents and the commit messages.
- **The checks pass**: `scripts\check.ps1` on Windows or `bash scripts/check.sh` on Linux.
- **New names or syntax** in the scripting API or the language need a short
  [decision record](docs/decisions/) first, and an update to [docs/API.md](docs/API.md) or
  [docs/LANGUAGE.md](docs/LANGUAGE.md).
- **The terminal is always given back** as it was, also after an error or Ctrl+C.
- **Nothing is written to the screen** while the engine draws: logs go to `logs/`.
- **Only your own work**: no pictures, characters, models or music of others.

## What automatic checks cannot see

Much of this engine is checked without a terminal. How something looks, feels or sounds on a real screen is
worth telling, even when nothing fails.
