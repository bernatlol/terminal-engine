# 015 · The light browser

**Status:** accepted (2026-12-23)

## Context

`docs/DESIGN.md` §5.10 names the parts of the light browser: the network, HTML, a subset of CSS, layout in cells,
pictures, forms, tabs, history, bookmarks, find and a reader mode, with no JavaScript. It does not say how a page
made for pixels becomes cells, what a page may make the program do, what is kept, or how the browser goes inside
an interface (`ui.WebView` in `docs/API.md`). Everything a server sends is untrusted.

## Decision

### Pages

- **Layout of its own.** Blocks, lines, lists, tables, floating boxes and a small form of flex and grid, all in
  whole cells. `taffy`, which DESIGN §2 meant to reuse, is not used here: making it measure text in cells takes
  more code than it saves. Flex columns and named grid areas simply stack.
- **One cell is 8 × 16 CSS pixels.** A page is laid out at most 125 columns wide and centred on wider screens, so
  that desktop layouts with several columns do not apply and lines stay readable. Reader mode uses 80.
- **A part of CSS**: the usual selectors, the cascade, `@media`, `@import`, custom properties and the old
  presentational attributes. What is not understood (`calc()` among it) is ignored.
- **Long menus fold.** A `<nav>` with more than 8 links becomes one line that opens on Enter. Without this, the
  menus of many sites fill the first screens. A closed `<details>` shows its summary and opens in the same way.
- **A table of data that is a little too wide is squeezed**, and may then run off to the side, where the arrows
  reach it. Squeezing does not cut figures, words of up to 12 columns or text that keeps its shape: the cells
  give up their padding first. Tables that only arrange a page stack their cells instead.
- **Spacer pictures** that a sheet for a narrow screen shrinks keep at least two fifths of the width their
  attribute asks for. In cells, the steps they were shrunk to round to the same column, and the depths of a
  thread of replies could not be told apart.
- **Colors** are those of the page, on a light canvas if it sets none. Text with a contrast under 4.5 against its
  background is drawn black or white instead. `c` switches to the colors of the terminal. All are reduced to what
  the terminal can show.
- **Pictures** (PNG, JPEG, the first frame of GIF, WebP and BMP) are loaded when near the screen and drawn with
  characters. Real pixels (Sixel, Kitty, iTerm2) are only used to show one picture on the whole page area: the
  terminal gets one real picture a frame, and Sixel would be encoded again at every scroll.
- **No JavaScript**, so `<noscript>` is shown. No downloads, no file uploads, nothing filled in by itself.
- Words typed in the address bar are searched at `html.duckduckgo.com`, which works without JavaScript.

### What a page may do

- **Everything is bounded**: addresses, redirects, time, sizes after decompression, nodes and depth of the
  document, style rules and work, table cells, rows, pictures, cookies and cache. The numbers are in
  `te-web/src/limits.rs`. Styling work counts the selectors tested, the rules passed over and the declarations
  applied; past its limit the sheets of the page are not used.
- **Its text reaches the screen only through the cell grid**, which holds no control characters.
- **Addresses.** `http` and `https`. `file:` only when the user writes it, or follows a link to it in a local file
  or in the bookmarks and history, and never for a network share or a device: opening a share on Windows sends the
  user's credentials to its server. A path or an address of another kind is never searched for.
- **The local network.** A public page cannot make the browser ask anything of this computer or a private
  address: not for a style sheet or picture, a form or a redirect. With an HTTP proxy from the environment, of
  what goes through it only addresses written as numbers or `localhost` can be checked; what `NO_PROXY` sends
  direct is checked as without a proxy.
- **Asking again is never freer.** An entry of a tab's history keeps the request as it was made: who asked for
  it, how, what a form sent, whether it was held to public addresses and whether it had left its site. Reload,
  back and forward to a page no longer kept and reopening a closed tab ask that way again, so a refused address
  stays refused and `SameSite` cookies stay held back. A form answered with a redirect is not sent again. A
  refused address cannot be bookmarked and the address bar does not start with it; writing it is the user's
  choice.
- **HTTPS is always verified** against the certificates of the system, with no way around it. What a secure page
  loads is loaded securely. The browser asks before it sends a password without encryption, sends a form from a
  secure page to an insecure one, or sends a form again. A redirect never takes what was posted on to another
  server without encryption.
- **Cookies are first party only**: a resource of another site gets and sets none. `SameSite` is `Lax` unless
  said. The jar is our own, with the public suffix list (`psl`), so that the rules apply to every redirect.

### Network, and what is kept

- `ureq` and `rustls` with `ring`: the default, `aws-lc-rs`, needs CMake and an assembler to build. The resolver
  and TLS settings used are outside the version promise of `ureq`, which is therefore held at 3.6. Redirects are
  followed by the browser.
- The cache is in memory only (32 MiB) and follows `no-store`, `no-cache` and `max-age`.
- Bookmarks, history and the cookies that have a date of expiry are kept in `~/.tern/web/` (`bookmarks.toml`,
  `history.tsv`, `cookies.tsv`; readable only by their owner on Linux) and written at each change. `--private`
  and rendering to files keep and read nothing.
- The history does not keep the answers to forms, nor an address that a form put a password in (sent with
  `GET`); such an address cannot be bookmarked either.
- The `User-Agent` says `Mozilla/5.0 (compatible; TerminalEngine/<version>; text browser)`.

### Inside an interface

- **`te-ui` has no network code.** `Widget::web_view_with` takes anything that implements `WebSurface`: it
  draws on a grid the size of the widget, takes keys and mouse, and says its address. `te_web::widget` makes one
  with this browser. A web view without one only shows its address.
- **An embedded browser** has a status line but no tabs or address bar, keeps nothing and opens no local files.
  It leaves to the program the keys of what it does not have, and those that would do nothing: Tab past the last
  link and an arrow at the end of the page move the focus on, and the wheel goes on to what holds the view.
- **The address** is the text of the widget. The program writes it to go somewhere, and writing the same again
  does not load it again; `UiEvent::Change` says that the page went elsewhere, and `Ui::is_loading` that it is
  on its way.

## Consequences

- Sites that only work with JavaScript do not work: the full browser mode of DESIGN §5.10 is for them.
- Layout is approximate. Pages read well more than they look like their design.
- The scripting names stay those of `docs/API.md` (`te.web.open`, `ui.WebView`); scripts cannot reach the
  browser yet.
- `te-web` brings the network, TLS and HTML crates, and uses `serde` and `toml` for bookmarks. `ring` builds
  with the C compiler the other requirements already give.
