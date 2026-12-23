//! The pages the browser writes itself: the start page, errors, and what stands for files that are not
//! web pages. Everything that comes from outside is escaped.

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

/// The `about:` page called `name`.
pub(crate) fn about(name: &str) -> Option<String> {
    match name {
        "blank" => Some(String::new()),
        "home" | "help" => Some(page(
            "Terminal Engine browser",
            "<p>A light browser for the terminal. It shows text, links and tables; it runs no JavaScript.\
             <dl><dt>Scroll</dt><dd>arrows, j and k, PageUp and PageDown, Space, Home and End, wheel</dd>\
             <dt>Links</dt><dd>Tab and Shift+Tab choose, Enter follows, or click</dd>\
             <dt>Back</dt><dd>Backspace or H</dd><dt>Reload</dt><dd>r or F5</dd>\
             <dt>Colors</dt><dd>c switches between the colors of the page and those of the terminal</dd>\
             <dt>Quit</dt><dd>q or Ctrl+C</dd></dl>",
        )),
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
