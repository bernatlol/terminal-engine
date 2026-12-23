//! The bounds on what a page may make the browser do. Everything a server sends is untrusted.

use std::time::Duration;

/// Bounds on the size and time of everything read from a page. The defaults suit real pages; tests
/// shrink them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Longest address, in bytes.
    pub url_length: usize,
    /// Most redirects followed one after another, `<meta http-equiv=refresh>` included.
    pub redirects: usize,
    /// Time to connect to a server.
    pub connect_timeout: Duration,
    /// Longest silence while reading from a server.
    pub read_timeout: Duration,
    /// Time for a whole page with its style sheets.
    pub page_timeout: Duration,
    /// Largest response headers, in bytes.
    pub header_bytes: usize,
    /// Largest document after decompression. What is beyond is cut off.
    pub html_bytes: usize,
    /// Largest style sheet.
    pub css_bytes: usize,
    /// Largest total of the style sheets of one page.
    pub css_total_bytes: usize,
    /// Most style sheets of one page.
    pub stylesheets: usize,
    /// Deepest chain of `@import`.
    pub import_depth: usize,
    /// Most style rules of one page.
    pub css_rules: usize,
    /// Most work done to style one page, counted in selector tests and declarations applied; the style
    /// sheets of the page are ignored after it.
    pub style_work: u64,
    /// Most nodes of a document.
    pub dom_nodes: usize,
    /// Deepest element. What is deeper is attached at this depth.
    pub dom_depth: usize,
    /// Most attributes of an element.
    pub attributes: usize,
    /// Longest attribute value, in bytes.
    pub attribute_bytes: usize,
    /// Time to parse the document.
    pub parse_time: Duration,
    /// Most cells of one table.
    pub table_cells: usize,
    /// Most rows of a laid out page.
    pub rows: usize,
    /// Time for a layout. After it the page is laid out again as plain text blocks.
    pub layout_time: Duration,
    /// Total size of the cookies kept.
    pub cookies: usize,
    /// Most cookies of one site.
    pub cookies_per_site: usize,
    /// Largest cookie, name and value together.
    pub cookie_bytes: usize,
    /// Memory for cached responses.
    pub cache_bytes: usize,
    /// Largest image file.
    pub image_bytes: usize,
    /// Most pixels of one image.
    pub image_pixels: u64,
    /// Most images of one page that are loaded.
    pub images_per_page: usize,
    /// Memory for decoded images.
    pub image_memory: usize,
    /// Largest body of a form that is sent.
    pub form_bytes: usize,
    /// Most tabs open at once.
    pub tabs: usize,
    /// Most pages a tab can go back through.
    pub tab_history: usize,
    /// Most entries of the history file.
    pub history: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            url_length: 8 * 1024,
            redirects: 10,
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(15),
            page_timeout: Duration::from_secs(30),
            header_bytes: 64 * 1024,
            html_bytes: 8 << 20,
            css_bytes: 2 << 20,
            css_total_bytes: 4 << 20,
            stylesheets: 20,
            import_depth: 3,
            css_rules: 50_000,
            style_work: 60_000_000,
            dom_nodes: 200_000,
            dom_depth: 256,
            attributes: 64,
            attribute_bytes: 64 * 1024,
            parse_time: Duration::from_secs(10),
            table_cells: 20_000,
            rows: 100_000,
            layout_time: Duration::from_secs(2),
            cookies: 3000,
            cookies_per_site: 50,
            cookie_bytes: 4096,
            cache_bytes: 32 << 20,
            image_bytes: 5 << 20,
            image_pixels: 16 << 20,
            images_per_page: 200,
            image_memory: 128 << 20,
            form_bytes: 1 << 20,
            tabs: 20,
            tab_history: 100,
            history: 5000,
        }
    }
}
