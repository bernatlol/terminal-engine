# 023 · The full browser

**Status:** accepted (2026-12-24)

## Context

The light browser (ADR 015) runs no JavaScript, so many sites do not work in it. `docs/DESIGN.md` §5.10 names a
full mode that drives Edge or Chrome, which needs a way to control them, a way to show their pages in cells and
rules for a program that runs whatever a site sends.

## Decision

### The browser

- `tern web --full` starts Edge, Chrome or Chromium without a window (`--headless=new`) and drives it over the
  Chrome DevTools Protocol. The code is the crate `te-chrome`.
- The browser is looked for only where its installers put it (Edge first on Windows), never in the current
  folder or on the `PATH`. `--browser` names another by its full path.
- **A small client of our own**, not `chromiumoxide`: about twenty commands and events are needed, over pipes,
  and it would bring an asynchronous runtime and the whole protocol.

### Keeping it to ourselves

- **The control connection is two inherited pipes** (`--remote-debugging-pipe`). No port is opened, so no other
  program, user or web page can reach it, and there is nothing for DNS rebinding to aim at. On Windows the
  handles are named with `--remote-debugging-io-pipes` and also given as descriptors 3 and 4 of the C runtime,
  and only they and `NUL` are inherited.
- **A new profile for each run**, `tern-browser-<process>-<random>` in the temporary folder, readable only by
  its owner, and deleted at the end. The user's profile is never used, and nothing is kept between runs: no
  history, bookmarks, cookies or passwords.
- **Addresses never reach the command line of the browser**: it starts on an empty page and everything is
  opened over the pipe, so an address cannot pass for a switch. What is typed, in the address bar or after
  `tern web`, becomes an address by the rules of the light browser (ADR 015): words are searched at
  `html.duckduckgo.com`, and `javascript:`, `chrome:` and network shares are refused.
- **Downloads are refused.** Should one get through, the profile says to put it in a folder inside itself.
- **Nothing is left running.** The browser is in a process group of its own on Unix and in a job on Windows.
  Leaving, an error, a panic, Ctrl+C, a signal or closing the console window kills it and deletes the profile.
  If the program is killed outright, the browser ends because its pipes close (and by the job on Windows, and
  the parent death signal on Linux), and the next run deletes the profile left behind.
  Where the profile's path is short enough, the browser's temporary folder is inside it, so that what it leaves
  there when killed goes too.
- **Its sandbox stays on.** `--no-sandbox` is never added. Where the sandbox cannot start (as root on Linux,
  or where the system forbids it), the browser does not start and the program says why.
- **Only the command line.** `te-api` and the widgets do not use `te-chrome`: scripts cannot start it. A full
  browser reaches this computer and the local network as any browser does, without the limits of ADR 015, so
  `te.web.open(url, full=True)` and a full web view need the `browser` permission of DESIGN §5.14 first.

### The page on the screen

- The browser sends a JPEG picture of the page when it changes (`Page.startScreencast`), and the next one only
  after the last has been taken, so a slow terminal slows the browser down and nothing piles up.
- Where the terminal shows **real pictures**, they are used, at the size of the terminal's cells. Elsewhere the
  picture is drawn with characters (`--mode`, `mosaic` if not said).
- **Sharp text.** Drawn with characters, the words of a page are too small to read, so they are read from the
  page (`DOMSnapshot.captureSnapshot`) and written with the terminal's characters over the picture, in their
  color over the color behind them. The cells a piece covers are cleared, and a piece that needs more room than
  it has pushes what follows on its row; clicks and hover on a written word go to where that word is on the
  page, not to what is under its cell. The values of fields, the text of areas of several lines and the choice
  of a list are written too, and passwords are written as dots. What the page does not show is left out, as far
  as this can be told: invisible or transparent text, what is cut away by `overflow` or a simple `clip-path`,
  what a positioned box with an opaque background covers, and words where the picture shows nothing. Text hidden
  in other ways, such as under a picture, may still show through. This is on unless `--no-sharp-text` or Alt+S
  turn it off. Only the page itself is read, not its frames. A page that holds more than one message of the
  protocol may carry (64 MiB) is shown without it: the answer is dropped as it comes and the browser goes on.
- **One column is 7 page pixels** and a row 14, about a letter of body text, so that lines of sharp text fit.
  Alt+= and Alt+- change it.
- Keys and the mouse go to the page. The browser's own keys use Ctrl, Alt or function keys.
- A page that crashes is loaded again once; after a second crash it says so.
- A question of a page (`alert`, `confirm`, `prompt`) is shown marked as the page's, so that it cannot pass for
  the browser's. The keys that open, close and change tabs
  still work then, so a page that asks for ever can be closed. A link that asks for a new tab gets one; there are at most 20.

## Consequences

- Sites that need JavaScript work, and videos play, at the size and speed the terminal can show. The browser's
  sound is left on, so it should come out as from any browser, which has not been heard yet; `--mute` turns it
  off.
- Pages run their code on this computer, inside the browser's sandbox. Keeping the browser up to date is the
  system's job.
- Sites may treat a browser without a window as a robot: its `User-Agent` says `HeadlessChrome` and is not
  changed.
- There is no find in page, no bookmarks and no file uploads. The list of a `<select>` does not show in a
  browser without a window: after a click on it, the arrows move in it and Enter takes the choice.
- It has been run with a browser on Linux only. On Windows, the way it is started and ended has been checked
  under Wine with a stand-in; Edge and Chrome there have not been tried.
- Tests need a browser: they say so and pass without one. `TE_BROWSER` names it and `TE_REQUIRE_BROWSER=1`
  makes it required.
