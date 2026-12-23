//! The pages the browser writes itself: the start page, bookmarks, history, help, errors, and what stands
//! for files that are not web pages. Everything that comes from outside is escaped.

use url::form_urlencoded;

use crate::store::Store;

/// Most visits the history page lists.
const LISTED: usize = 500;

/// `text` as HTML text or attribute value.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = "<style>body { max-width: 640px; margin: 0 auto; padding: 0 8px }\
    h1 { border-bottom: 1px solid #999 } dt { font-weight: bold }</style>";

fn page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><title>{}</title>{STYLE}<h1>{}</h1>{body}",
        escape(title),
        escape(title)
    )
}

/// The keys. An embedded browser leaves those of what it does not have to the program around it.
fn help(embedded: bool) -> String {
    let own = |entry: &'static str| if embedded { "" } else { entry };
    let address =
        own("<dt>Address</dt><dd>o or Ctrl+L: an address, a file, or words to search</dd>");
    let tabs = own("<dt>Tabs</dt><dd>t new, x close, u reopen, J and K or [ and ] change</dd>");
    let new_tab = own(" (F opens in a new tab)");
    let kept = own(
        "<dt>Bookmarks and history</dt><dd>d marks this page, b lists the marks, v the history</dd>",
    );
    let pixels = own(", with real pixels where the terminal can");
    let quit = own("<dt>Quit</dt><dd>q or Ctrl+C</dd>");
    format!(
        "<h2>Moving</h2>\
         <dl><dt>Scroll</dt><dd>arrows, j and k, PageUp and PageDown, Space, Home and End, g and G, \
         wheel</dd>\
         <dt>Main text</dt><dd>m jumps to it, R shows only it (reader mode)</dd>{address}\
         <dt>Back and forward</dt><dd>Backspace or H, L, Alt+arrows</dd>\
         <dt>Reload and stop</dt><dd>r or F5, Esc</dd>{tabs}</dl>\
         <h2>Links and forms</h2>\
         <dl><dt>Numbers</dt><dd>f numbers what can be chosen{new_tab}; type the number</dd>\
         <dt>One by one</dt><dd>Tab and Shift+Tab, then Enter; or click</dd>\
         <dt>Fields</dt><dd>type when one is chosen; Enter sends the form, Esc leaves the field</dd></dl>\
         <h2>More</h2>\
         <dl><dt>Find</dt><dd>/ then the words; n and N go from one match to another</dd>{kept}\
         <dt>Pictures</dt><dd>i shows one on the whole page{pixels}</dd>\
         <dt>Colors</dt><dd>c switches between the colors of the page and those of the terminal</dd>\
         {quit}</dl>"
    )
}

fn link(url: &str, title: &str) -> String {
    let text = if title.trim().is_empty() { url } else { title };
    format!("<a href=\"{}\">{}</a>", escape(url), escape(text))
}

fn bookmarks(store: &Store) -> String {
    if store.bookmarks().is_empty() {
        return "<p>No bookmarks yet: press d on a page to add it.".into();
    }
    let items: String = store
        .bookmarks()
        .iter()
        .map(|b| {
            let remove: String = form_urlencoded::byte_serialize(b.url.as_bytes()).collect();
            format!(
                "<li>{} <small><a href=\"about:bookmarks?remove={remove}\">[remove]</a></small>",
                link(&b.url, &b.title)
            )
        })
        .collect();
    format!("<ul>{items}</ul>")
}

/// A day and time, in UTC.
fn date(time: u64) -> String {
    let days = (time / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let (hour, minute) = (time % 86_400 / 3600, time % 3600 / 60);
    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn history(store: &Store) -> String {
    if store.history().is_empty() {
        return "<p>No pages visited yet.".into();
    }
    let items: String = store
        .history()
        .iter()
        .rev()
        .take(LISTED)
        .map(|p| format!("<li>{} {}", date(p.time), link(&p.url, &p.title)))
        .collect();
    format!(
        "<p><a href=\"about:history?clear\">[clear the history]</a> · times are in UTC<ul>{items}</ul>"
    )
}

/// The `about:` page called `name`.
pub(crate) fn about(name: &str, store: &Store, embedded: bool) -> Option<String> {
    match name {
        "blank" => Some(String::new()),
        "home" if embedded => Some(page(
            "Terminal Engine browser",
            "<p>Choose a link with Tab and Enter, or click it.<p><a href=about:help>Help</a>",
        )),
        "home" => Some(page(
            "Terminal Engine browser",
            &format!(
                "<p>Press o to open an address or to search, and ? for the keys.\
                 <p><a href=about:help>Help</a> · <a href=about:history>History</a>\
                 <h2>Bookmarks</h2>{}",
                bookmarks(store)
            ),
        )),
        "help" => Some(page(
            "Help",
            &format!(
                "<p>A light browser for the terminal. It shows text, links, tables, forms and \
                 pictures; it runs no JavaScript.{}",
                help(embedded)
            ),
        )),
        "bookmarks" => Some(page("Bookmarks", &bookmarks(store))),
        "history" => Some(page("History", &history(store))),
        _ => None,
    }
}

pub(crate) fn error(url: &str, why: &str) -> String {
    page(
        "This page cannot be opened",
        &format!("<p>{}<p><code>{}</code>", escape(why), escape(url)),
    )
}

/// A file shown as it is.
pub(crate) fn plain(title: &str, text: &str) -> String {
    format!(
        "<!DOCTYPE html><title>{}</title><pre>\n{}</pre>",
        escape(title),
        escape(text)
    )
}

/// A picture on its own.
pub(crate) fn image(title: &str, url: &str) -> String {
    format!(
        "<!DOCTYPE html><title>{}</title><img src=\"{}\" alt=\"{}\">",
        escape(title),
        escape(url),
        escape(title)
    )
}

/// Something that cannot be shown.
pub(crate) fn unsupported(title: &str, mime: &str, size: usize) -> String {
    page(
        title,
        &format!(
            "<p>This kind of file cannot be shown.<p>{}, {} KB",
            escape(mime),
            size.div_ceil(1024)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_listed_is_escaped() {
        let mut store = Store::open(None, 10);
        store.toggle_bookmark("https://a.org/?q=\"<x>&", "<script>title</script>");
        store.visit("https://a.org/", "<b>");
        for name in ["home", "bookmarks", "history"] {
            let html = about(name, &store, false).unwrap();
            assert!(!html.contains("<script>"), "{html}");
            assert!(!html.contains("\"<x>"), "{html}");
        }
        assert_eq!(about("nothing", &store, false), None);
        assert_eq!(date(0), "1970-01-01 00:00");
        assert_eq!(date(1_623_233_894), "2021-06-09 10:18");
        assert_eq!(date(1_709_164_800), "2024-02-29 00:00");
    }
}
