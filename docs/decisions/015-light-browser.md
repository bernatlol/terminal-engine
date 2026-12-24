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
  `te-web/src/limits.rs`.
- **Styling work** counts each test of a selector, with what it has to look through (a long list of
  classes, a long value, the children of an element), the nodes passed over, the rules passed over, the
  declarations applied and what expanding `var()` looks through and produces. A compound selector holds at
  most 64 names, classes, attributes and pseudo classes; a rule with more is ignored. Past the limit of
  work, the sheets of the page are applied to no further element and no more `var()` is expanded: what was
  styled until then keeps its look and the rest is styled as without them. Cancelling a page also stops the
  matching of selectors and the expanding of variables.
- **Its text reaches the screen only through the cell grid**, which holds no control characters.
- **Addresses.** `http` and `https`. `file:` only when the user writes it, or follows a link to it in a local file
  or in the bookmarks and history, and never for a network share or a device: opening a share on Windows sends the
  user's credentials to its server. A path or an address of another kind is never searched for.
- **The local network.** A page from the internet cannot make the browser ask anything of this computer
  or of the local network by itself: not for a style sheet or a picture, a form, a redirect or a refresh.
  What a style sheet from the internet imports is held to the same, whatever page uses it, and may not be
  a local file. Following a link is the choice of the user and is not held back, and neither are the pages
  of this computer or of the local network.
  - What counts is the address connected to, not the name. Local are the loopback, private, link-local and
    other special ranges, every address of this computer, and an IPv6 address whose first 64 bits are those
    of the address this computer would send to it from.
  - `198.18.0.0/15` and `fc00::/18` count as public, except for an address in them given to this computer on
    its own, such as that of a tunnel. VPN and DNS tools make addresses up in these ranges to stand for
    names that they look up themselves, so that every site seems to be there. Its pages are held back like
    any other from the internet, and can still load what is theirs.
  - Each connection is marked when it is made and keeps the mark for as long as it is used again, whatever
    its name resolves to by then. A name with public and local addresses counts as public for what it
    serves, and a request held to the internet is refused if any address of the name is local.
  - **What is not covered.** With a proxy, names are looked up by the proxy: only addresses written as
    numbers and `localhost` can be checked, so a name that the proxy resolves to a local address is reached.
    The same goes for a tool that makes addresses up. A transparent gateway or a name server that resolves
    public names to private addresses is not covered either: their pages count as local ones, as they do
    under a tool that makes up addresses in other ranges than the two above. A device of the local network
    with a public IPv4 address, one in those two ranges, or an IPv6 one outside those 64 bits cannot be told
    from the internet; nor can the public address of a router that leads back into the network. On a system
    set to let programs listen on addresses that are not its own, only the address it sends from is known
    to be this computer's.
- **Proxies** are those of the environment. The first of `ALL_PROXY`, `HTTPS_PROXY` and `HTTP_PROXY`, each
  also in lower case, that is not empty names the proxy of every web request. Only HTTP and HTTPS proxies
  can be used: with a SOCKS proxy, or a value that cannot be read, web pages are not loaded and the browser
  says why, and it never connects another way instead. What `NO_PROXY` lists goes direct and is checked as
  without a proxy: names and addresses as written, `.example.org` or `*.example.org` for what is under a
  name, a start such as `10.*`, and `*`; not ranges written with `/`. The proxy settings of Windows are not
  read.
- **Asking again is never freer.** An entry of a tab's history keeps the request as it was made: who asked for
  it, how, what a form sent, whether it was held to public addresses and whether it had left its site. Reload,
  back and forward to a page no longer kept and reopening a closed tab ask that way again, so a refused address
  stays refused and `SameSite` cookies stay held back. A form answered with a redirect is not sent again. A
  refused address cannot be bookmarked and the address bar does not start with it; writing it is the user's
  choice.
- **HTTPS is always verified** against the certificates of the system, with no way around it. What a secure page
  loads is loaded securely, also where a redirect sends it, unless it is asked of this computer by
  `localhost` or a loopback address. The browser asks before it sends a password without encryption, sends a
  form from a secure page to an insecure one, or sends a form again. A redirect never takes what was posted
  on to another server without encryption.
- **Cookies are first party only**: a resource of another site gets and sets none. `SameSite` is `Lax` unless
  said. The jar is our own, with the public suffix list (`psl`), so that the rules apply to every redirect.

### Network, and what is kept

- `ureq` and `rustls` with `ring`: the default, `aws-lc-rs`, needs CMake and an assembler to build. The resolver,
  connector and TLS settings used are outside the version promise of `ureq`, which is therefore held at
  3.6. Redirects are followed by the browser.
- The cache is in memory only (32 MiB) and follows `no-store`, `no-cache` and `max-age`.
- Bookmarks, history and the cookies that have a date of expiry are kept in `~/.tern/web/` (`bookmarks.toml`,
  `history.tsv`, `cookies.tsv`; readable only by their owner on Linux) and written at each change. `--private`
  and rendering to files keep and read nothing.
- The history does not keep the answers to forms, nor an address that a form put a password in (sent with
  `GET`) or where that led, also when the page is asked for again. Nor does it keep any address whose query
  or fragment says a password that was sent, also when percent encoded several times over (one of fewer than
  4 bytes only as a whole value). An address with a password cannot be bookmarked either. A password in the
  path of an address, or written some other way (in base 64, say), is not recognised. Passwords are
  remembered only while the browser runs.
- The `User-Agent` says `Mozilla/5.0 (compatible; TerminalEngine/<version>; text browser)`.

### Addresses that a program gives

The address bar and the command line are the user's word. The `url` of a `ui.WebView` is not: it comes from a
script, which may come from anyone. With `network = true` alone it is held to the public internet, like what a web
page asks for by itself, so that a program cannot reach this computer or the local network with it: not at
once, nor by a redirect, a refresh or a reload. A project that means to, such as a panel for a server of its
own, says `local_network = true` under `[permissions]`. Links that the user follows in the view are the user's
choice, as in the browser. In Rust, `Config::public_only` says which of the two an embedded browser is; it is off
by default, where the address is written by the program's own author in compiled code.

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
