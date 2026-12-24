use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use url::Url;

use super::*;
use crate::css::{Rules, Screen, parse_sheet};
use crate::style::cascade;

fn laid_with(html: &str, cols: u16, limits: &Limits) -> Layout {
    laid_as(html, cols, limits, true)
}

fn laid_as(html: &str, cols: u16, limits: &Limits, images: bool) -> Layout {
    let dom = crate::dom::parse(html, limits, || false);
    let mut rules = Rules {
        rules: Vec::new(),
        limit: limits.css_rules,
    };
    for style in dom.descendants(0).filter(|&n| dom.tag(n) == "style") {
        parse_sheet(&dom.text(style, 1 << 20), &[], &mut rules);
    }
    let screen = Screen {
        width: f32::from(page_width(cols)) * CELL_WIDTH,
        dark: false,
    };
    let styles = cascade(
        &dom,
        &rules,
        screen,
        limits.style_work,
        &AtomicBool::new(false),
    );
    let base = Url::parse("https://example.org/dir/page.html").unwrap();
    let forms = Forms::read(&dom);
    let expanded = HashSet::new();
    let options = Options {
        forms: &forms,
        sizes: Default::default(),
        images,
        expanded: &expanded,
        root: None,
        heading: None,
        hidden: None,
    };
    let cancel = AtomicBool::new(false);
    layout(&dom, &styles, &base, cols, limits, &cancel, &options)
}

/// The rows of the page as plain text.
fn text(layout: &Layout) -> Vec<String> {
    (0u32..)
        .zip(&layout.lines)
        .map(|(row, line)| {
            let mut spans = line.spans.clone();
            for side in &layout.sides {
                if (side.y0..side.y1).contains(&row) {
                    spans.push(Span {
                        x: side.x,
                        text: "│".into(),
                        width: 1,
                        look: Look::default(),
                        target: None,
                    });
                }
            }
            spans.sort_by_key(|s| s.x);
            let mut out = String::new();
            let mut at = 0;
            for span in spans {
                out.extend(std::iter::repeat_n(
                    ' ',
                    (span.x.saturating_sub(at)) as usize,
                ));
                out.push_str(&span.text);
                at = span.x + span.width;
            }
            out.trim_end().to_string()
        })
        .collect()
}

fn show(html: &str, cols: u16) -> String {
    text(&laid_with(html, cols, &Limits::default())).join("\n")
}

#[test]
fn paragraphs_wrap_and_margins_collapse() {
    let html = "<body style=margin:0><h1>Title</h1><p>one  two\n three four</p><p></p>\
                <div><p>five</p></div><br><br>six";
    assert_eq!(
        show(html, 10),
        "Title\n\none two\nthree four\n\nfive\n\n\n\nsix"
    );
}

#[test]
fn long_words_and_wide_characters_break() {
    assert_eq!(
        show("<body style=margin:0>abcdefghij k", 4),
        "abcd\nefgh\nij k"
    );
    assert_eq!(
        show("<body style=margin:0>漢字漢字 ab", 5),
        "漢字\n漢字\nab"
    );
    assert_eq!(
        show("<body style=margin:0>a<b>b</b>c d<i> e </i>f", 4),
        "abc\nd e\nf"
    );
}

#[test]
fn preformatted_text_keeps_its_shape() {
    let html = "<body style=margin:0><pre>a  b\n\tc\n\nlonger than the screen</pre>";
    let layout = laid_with(html, 10, &Limits::default());
    assert_eq!(
        text(&layout),
        ["a  b", "        c", "", "longer than the screen"]
    );
    assert_eq!(layout.content_width, 22);
}

#[test]
fn lists_have_markers() {
    let html = "<body style=margin:0><ul><li>a</li><li>b<ol start=3><li>c</li><li value=9>d</li>\
                <li>e</li></ol></li></ul><ol type=a style='list-style-type: upper-roman'><li>x</li></ol>";
    assert_eq!(
        show(html, 30),
        "  • a\n  • b\n     3. c\n     9. d\n    10. e\n\n I. x"
    );
}

#[test]
fn alignment_width_and_centering() {
    let html = "<body style=margin:0><p style='text-align:right'>r</p><center><div style='width:40px'>mid</div>\
                </center><div style='margin:0 auto; max-width:80px; text-align:center'>c</div>";
    assert_eq!(
        show(html, 20),
        "                   r\n\n        mid\n         c"
    );
}

#[test]
fn borders_backgrounds_and_rules() {
    let html =
        "<body style=margin:0><hr><div style='border:1px solid; background:#eee'>boxed</div>";
    let layout = laid_with(html, 9, &Limits::default());
    assert_eq!(
        text(&layout),
        ["─────────", "", "┌───────┐", "│boxed  │", "└───────┘"]
    );
    assert_eq!(
        layout.areas,
        [Area {
            x0: 0,
            x1: 9,
            y0: 2,
            y1: 5,
            color: (238, 238, 238)
        }]
    );
}

#[test]
fn hidden_things_take_no_room() {
    let html = "<body style=margin:0><div hidden>a</div><p style=display:none>b</p>\
                <span style='position:absolute;left:-9999px'>c</span><noscript>d</noscript>\
                <details><summary>e</summary>f</details><dialog>g</dialog>\
                <span style=visibility:hidden>h<span style=visibility:visible>i</span></span>";
    // Closed details show their summary only.
    assert_eq!(show(html, 20), "d\n▸ e\ni");
}

#[test]
fn a_data_table_shares_the_width() {
    let html = "<body style=margin:0><table><tr><th>Name</th><th>Kind of thing</th></tr>\
                <tr><td>ab</td><td>a much longer description that has to wrap</td></tr></table>";
    assert_eq!(
        show(html, 24),
        "Name    Kind of thing\n\
         ab   a much longer\n     description that\n     has to wrap"
    );
}

#[test]
fn spans_rows_and_spacers_in_tables() {
    let html = "<body style=margin:0><table><tr><td rowspan=2>A</td><td colspan=2>wide cell</td></tr>\
                <tr><td>b</td><td>c</td></tr><tr><td><img src=s.gif width=40 height=1></td><td>d</td></tr></table>";
    assert_eq!(show(html, 40), "A     wide cell\n      b  c\n      d");
}

#[test]
fn a_table_without_room_is_taken_apart() {
    let html = "<body style=margin:0><table><tr><td>abcdefgh</td><td>ijklmnop</td><td>qr</td></tr></table>";
    assert_eq!(show(html, 10), "abcdefgh\nijklmnop\nqr");
}

#[test]
fn links_controls_and_anchors() {
    let html = "<body style=margin:0><p id=top><a href='a b'>one</a> <a href=#x><div>two</div></a>\
                <a href='javascript:x()'>no</a><p id=x><input type=submit value=Go> \
                <input type=hidden><input value=v size=3><input type=checkbox checked>\
                <select><option>first<option selected>second</select><a name=here></a>";
    let layout = laid_with(html, 40, &Limits::default());
    assert_eq!(
        text(&layout),
        ["one", "", "two", "no", "", "[ Go ] [v__][x][second ▾]"]
    );
    let mut links: Vec<String> = layout
        .targets
        .iter()
        .filter_map(|t| match t {
            Target::Link(url) => Some(url.to_string()),
            _ => None,
        })
        .collect();
    // A block inside a link in a paragraph ends the paragraph: the parser splits the link in two.
    links.dedup();
    assert_eq!(
        links,
        [
            "https://example.org/dir/a%20b",
            "https://example.org/dir/page.html#x",
            // Choosing it says that it needs JavaScript.
            "javascript:x()"
        ]
    );
    assert_eq!(layout.anchors["top"], 0);
    assert_eq!(layout.anchors["x"], 5);
    assert_eq!(layout.anchors["here"], 5);
}

#[test]
fn images_show_their_text() {
    let html = "<body style=margin:0><img src=a alt='A cat'> <a href=x><img src=b></a> \
                <img src=c alt=''><img src=d><img src=e width=2 height=50>";
    let words = laid_as(html, 40, &Limits::default(), false);
    assert_eq!(text(&words).join("\n"), "[A cat] [image]");
    assert!(words.pictures.is_empty());
    // With pictures on, each takes its own rows until it arrives.
    let slots = laid_with(html, 40, &Limits::default());
    let urls: Vec<&str> = slots.pictures.iter().map(|p| p.url.path()).collect();
    assert_eq!(urls, ["/dir/a", "/dir/b", "/dir/c", "/dir/d"]);
    assert!(slots.pictures.iter().all(|p| p.unsized_until_loaded));
    assert_eq!(slots.pictures[0].alt, "[A cat]");
}

#[test]
fn boxes_go_side_by_side_where_they_fit() {
    let body = "<body style=margin:0>";
    let row = format!("{body}<div style=display:flex><div>one</div><div>two</div></div>");
    assert_eq!(show(&row, 40), "one two");
    let spread = format!(
        "{body}<div style='display:flex;justify-content:space-between'><b>a</b><b>b</b></div>"
    );
    assert_eq!(show(&spread, 20), format!("a{}b", " ".repeat(18)));
    let grid = format!(
        "{body}<div style='display:grid;grid-template-columns:1fr 1fr;gap:8px'>\
         <p>a<p>b<p>c</div>"
    );
    let shown = show(&grid, 21);
    let rows: Vec<&str> = shown.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(rows, ["a          b", "c"]);
    // Text goes around a box floating at a side of a wide page.
    let floating = format!(
        "{body}<div style='float:right;width:160px'>side note</div><p style=margin:0>{}",
        "word ".repeat(40)
    );
    let shown = show(&floating, 80);
    let lines: Vec<&str> = shown.lines().collect();
    assert!(lines[0].ends_with("side note"), "{shown}");
    assert!(lines[0].starts_with("word word"), "{shown}");
    assert!(lines[0].len() <= 80 && lines[1].len() > 60, "{shown}");
    // On a narrow one it takes its own rows.
    let narrow = show(&floating, 40);
    assert_eq!(narrow.lines().next(), Some("side note"), "{narrow}");
}

#[test]
fn floats_that_clear_stack_while_the_text_goes_on_beside_them() {
    let html = "<body style=margin:0><style>div{float:right;clear:right;width:160px} p{margin:0}</style>\
        <div>first<br>aside</div><div>second<br>aside</div>\
        <p>one two three<br>four<br>five<br>six<table><tr><td>a table as wide as there is room for, \
        which is not all of the page, and goes on long enough to need several rows of it</table>";
    let shown = show(html, 80);
    let rows: Vec<&str> = shown.lines().collect();
    assert!(
        rows[0].starts_with("one two three") && rows[0].ends_with("first"),
        "{shown}"
    );
    assert!(
        rows[1].starts_with("four") && rows[1].ends_with("aside"),
        "{shown}"
    );
    assert!(
        rows[2].starts_with("five") && rows[2].ends_with("second"),
        "{shown}"
    );
    assert!(
        rows[3].starts_with("six") && rows[3].ends_with("aside"),
        "{shown}"
    );
}

#[test]
fn a_floating_table_keeps_its_caption() {
    let html = format!(
        "<body style=margin:0><table style='float:right'><caption style='caption-side:bottom'>\
         a rather long caption under the table</caption><tr><td>twenty columns here!</table>\
         <p style=margin:0>{}",
        "word ".repeat(60)
    );
    let shown = show(&html, 80);
    let lines: Vec<&str> = shown.lines().collect();
    assert!(lines[0].ends_with("twenty columns here!"), "{shown}");
    assert!(
        lines[1].contains("word") && lines[1].contains("a rather long"),
        "{shown}"
    );
    assert!(lines[3].ends_with("table"), "{shown}");
}

#[test]
fn generated_content_and_text_transform() {
    let html = "<style>p::before { content: '> ' } q::after { content: '!'; color: red }\
                .u { text-transform: uppercase } .c { text-transform: capitalize }</style>\
                <body style=margin:0><p><q class=u>hi</q> <span class=c>to all</span>";
    assert_eq!(show(html, 40), "> HI! To All");
}

#[test]
fn the_row_limit_cuts_the_page() {
    let limits = Limits {
        rows: 50,
        ..Limits::default()
    };
    let layout = laid_with(&"<p>x</p>".repeat(100), 20, &limits);
    assert!(layout.truncated);
    assert!(layout.lines.len() <= 50);
}

#[test]
fn layout_out_of_time_takes_tables_apart() {
    let limits = Limits {
        layout_time: Duration::ZERO,
        ..Limits::default()
    };
    let html = "<table><tr><td>a</td><td>b</td></tr></table>".repeat(200);
    let layout = laid_with(&html, 40, &limits);
    let all = text(&layout).join(" ");
    assert_eq!(all.matches('a').count(), 200);
    assert!(!all.contains("a b"));
}

#[test]
fn nested_tables_are_quick_and_narrow_screens_do_not_fail() {
    let html = "<table><tr><td>x<td>".repeat(60);
    for cols in [1, 2, 7, 80, 300] {
        let layout = laid_with(&html, cols, &Limits::default());
        assert!(layout.width <= MAX_WIDTH);
    }
}

/// Like [`show`], without the margin of the body.
fn bare(html: &str, cols: u16) -> String {
    show(&format!("<body style=margin:0>{html}"), cols)
}

#[test]
fn relative_font_sizes_do_not_hide_text() {
    for size in ["1em", "1rem", "100%", "0.875em", "medium", "12px"] {
        let html = format!("<p style='font-size:{size}'>text</p>");
        assert_eq!(bare(&html, 20), "text", "{size}");
    }
    for size in ["0", "0px", "1px", "0%"] {
        let html = format!("<p style='font-size:{size}'>text</p>");
        assert_eq!(bare(&html, 20), "", "{size}");
    }
}

#[test]
fn text_that_may_not_wrap_is_still_kept_on_screen() {
    let html = "<p style='white-space:nowrap'>one two three four</p>";
    assert_eq!(bare(html, 10), "one two\nthree four");
    let html = "<p>see http://example.org/a-rather/long/address</p>";
    assert_eq!(
        bare(html, 16),
        "see\nhttp://example.\norg/a-rather/\nlong/address"
    );
}

#[test]
fn borders_that_cannot_be_seen_or_frame_nothing() {
    for border in ["1px solid transparent", "1px solid #fff", "1px solid white"] {
        let html = format!("<div style='border:{border}'>x</div>");
        assert_eq!(bare(&html, 10), "x", "{border}");
    }
    let html = "<div style='border:1px solid;border-color:transparent'>x</div>";
    assert_eq!(bare(html, 10), "x");
    let html = "<div style='border:1px solid'><span></span></div><p>y</p>";
    assert_eq!(bare(html, 10), "y");
}

#[test]
fn captions_go_where_they_say() {
    let html = "<table><caption>above</caption><tr><td>cell</td></tr></table>";
    assert_eq!(bare(html, 10), "  above\ncell");
    let html =
        "<table><caption style='caption-side:bottom'>below</caption><tr><td>cell</td></tr></table>";
    assert_eq!(bare(html, 10), "cell\n  below");
}

#[test]
fn nested_borders_over_a_long_page_take_little_room() {
    let html = format!(
        "<style>div{{border:1px solid}}</style>{}{}",
        "<div>".repeat(100),
        "<br>".repeat(5000)
    );
    let layout = laid_with(&html, 80, &Limits::default());
    assert!(layout.lines.len() >= 5000, "{}", layout.lines.len());
    let spans: usize = layout.lines.iter().map(|l| l.spans.len()).sum();
    assert!(spans <= 400, "{spans}");
    assert!(layout.sides.len() <= 200, "{}", layout.sides.len());
}

#[test]
fn long_numbered_lists_take_time_in_proportion() {
    let html = format!("<body style=margin:0><ol>{}</ol>", "<li>x".repeat(40_000));
    let started = std::time::Instant::now();
    let shown = show(&html, 20);
    assert!(
        shown.ends_with("39999. x\n40000. x"),
        "{}",
        &shown[shown.len() - 40..]
    );
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

#[test]
fn a_layout_that_takes_too_long_stops_floating_boxes() {
    let limits = Limits {
        layout_time: Duration::ZERO,
        ..Limits::default()
    };
    let html = "<body style=margin:0><div style=float:left>ab</div>".repeat(300);
    let layout = laid_with(&html, 80, &limits);
    assert_eq!(text(&layout), ["ab"; 300]);
}

#[test]
fn exponents_and_indices_are_not_flattened() {
    let html = "<body style=margin:0>10<sup>-9</sup> x<sup>2</sup> mc<sup><b>2</b></sup> H<sub>2</sub>O \
                e<sup>x</sup> a<sub>i</sub> 1<sup>st</sup> b<sup>[1]</sup> c<sup>[citation needed]</sup>";
    assert_eq!(
        show(html, 80),
        "10⁻⁹ x² mc² H₂O e^x a_i 1st b[1] c[citation needed]"
    );
}

#[test]
fn a_table_of_data_a_little_too_wide_stays_a_table() {
    let cells = |row: &str| {
        (1..=9)
            .map(|i| format!("<td>{row}{i} long-winded"))
            .collect::<String>()
    };
    let html = format!(
        "<body style=margin:0><table><tr>{}<tr>{}<tr>{}</table>",
        cells("h"),
        cells("a"),
        cells("b")
    );
    // Columns are narrowed: every row of the table starts on one line.
    let shown = show(&html, 80);
    assert!(shown.lines().next().unwrap().contains("h9"), "{shown}");
    // Narrower still, it scrolls sideways.
    let layout = laid_with(&html, 40, &Limits::default());
    assert!(layout.content_width > 40, "{}", layout.content_width);
    assert!(text(&layout)[0].contains("h9"), "{:?}", text(&layout));
    // Far too narrow for that, the cells go one after another, with the rows apart.
    let shown = show(&html, 12);
    assert!(shown.contains("h9\nlong-winded\n\na1"), "{shown}");
}

#[test]
fn a_box_holds_what_floats_in_it_when_it_says_so() {
    let page = |css: &str| {
        show(
            &format!(
                "<style>body{{margin:0}} .f{{float:left;width:80px}} {css}</style>\
                 <div class=h><div class=f>one<br>two</div></div><div>after</div>"
            ),
            80,
        )
    };
    assert_eq!(page(""), "one        after\ntwo");
    for css in [
        ".h::after{content:'';display:table;clear:both}",
        ".h::after{content:'.';display:block;clear:both;height:0;visibility:hidden}",
        ".h{overflow:hidden}",
    ] {
        assert_eq!(page(css), "one\ntwo\nafter", "{css}");
    }
}

#[test]
fn the_caption_of_a_floating_figure_is_as_wide_as_its_frame() {
    let html = "<style>body{margin:0} figure{display:table;float:right;margin:8px 0 8px 24px;\
                border:1px solid;border-bottom:0} figcaption{display:table-caption;\
                caption-side:bottom;border:1px solid;border-top:0}</style>\
                <figure><img src=a.png width=240 height=64 alt=A><figcaption>A caption long enough \
                to wrap under the picture</figcaption></figure><p>text";
    let layout = laid_with(html, 100, &Limits::default());
    let shown = text(&layout);
    let ends: Vec<usize> = shown
        .iter()
        .filter_map(|line| {
            line.chars()
                .collect::<Vec<_>>()
                .iter()
                .rposition(|&c| "┐│┘".contains(c))
        })
        .collect();
    assert!(ends.len() > 4, "{shown:#?}");
    assert!(ends.iter().all(|&end| end == ends[0]), "{shown:#?}");
}

#[test]
fn text_glued_to_what_keeps_its_shape_still_wraps() {
    let code = "<style>code{white-space:pre}</style>";
    let html =
        format!("{code}<p>aaaa bbbb cccc dddd eeee ffff gggg hhhh<code>.method()</code></p>");
    assert_eq!(
        bare(&html, 39),
        "aaaa bbbb cccc dddd eeee ffff gggg\nhhhh.method()"
    );
    // A space that may break is one, whatever may not after it.
    let html = "<p>one two <span style=white-space:nowrap>three four</span></p>";
    assert_eq!(bare(html, 12), "one two\nthree four");
    // Only the text that keeps its shape runs past the edge: a long word before it is still cut.
    let html = format!("{code}<p>abcdefghijkl<code> x</code></p>");
    assert_eq!(bare(&html, 8), "abcdefgh\nijkl x");
}

#[test]
fn a_piece_that_keeps_its_shape_does_not_widen_the_rest_of_its_paragraph() {
    let html = "<style>code{white-space:pre}</style><table><tr><th>Key<th>What it does\
                <tr><td>q<td>Press this key to stop the program, then read the message it prints \
                and decide what to do next about it. <code>q</code><tr><td>x<td>Closes the tab.</table>";
    let shown = bare(html, 80);
    assert!(
        shown.lines().next().unwrap().contains("What it does"),
        "{shown}"
    );
    assert!(shown.contains("\nq   Press this key"), "{shown}");
}

#[test]
fn narrowing_a_table_of_data_does_not_cut_figures_or_short_words() {
    let months = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec Total Average";
    let figures = "1200 1300 1400 1500 1600 1700 1800 1900 2000 2100 2200 2300 $21,000.50 1750";
    let row = |cell: &str, words: &str| -> String {
        words
            .split(' ')
            .map(|w| format!("<{cell}>{w}"))
            .collect::<String>()
    };
    let html = format!(
        "<style>td,th{{border:1px solid;padding:2px 8px}}</style><table><tr>{}<tr>{}</table>",
        row("th", months),
        row("td", figures)
    );
    for cols in [80, 90, 95, 100] {
        let shown = bare(&html, cols);
        for word in months.split(' ').chain(figures.split(' ')) {
            assert!(shown.contains(word), "{word} at {cols}:\n{shown}");
        }
    }
    // Where the room for the cells is all that is missing, the table still fits.
    assert!(laid_with(&html, 95, &Limits::default()).content_width <= 95);
}

#[test]
fn spacers_that_a_narrow_screen_shrinks_still_tell_the_depths_apart() {
    let mut html = String::from(
        "<style>img[src='s.gif'][width='40']{width:12px} img[src='s.gif'][width='80']{width:24px} \
         img[src='s.gif'][width='120']{width:36px} img[src='s.gif'][width='160']{width:48px}</style>\
         <table>",
    );
    for depth in 0..5 {
        html.push_str(&format!(
            "<tr><td><table><tr><td><img src=s.gif height=1 width={}><td>^<td>depth {depth}</table>",
            40 * depth
        ));
    }
    let shown = bare(&html, 80);
    let columns: Vec<usize> = shown.lines().filter_map(|l| l.find("depth")).collect();
    assert_eq!(columns.len(), 5, "{shown}");
    assert!(columns.windows(2).all(|w| w[1] >= w[0] + 2), "{columns:?}");
    // And evenly, after the first.
    let steps: Vec<usize> = columns.windows(2).skip(1).map(|w| w[1] - w[0]).collect();
    assert!(steps.iter().all(|&s| s == steps[0]), "{columns:?}");
}

#[test]
fn lists_are_numbered_as_their_type_says() {
    let html = "<ol type=a><li>one<li>two</ol><ol type=I><li>x<li>y</ol><ul type=square><li>z</ul>";
    assert_eq!(bare(html, 20), " a. one\n b. two\n\n I. x\nII. y\n\n  ▪ z");
}

#[test]
fn items_that_are_not_li_are_counted_too() {
    let style = "<style>.x>*{display:list-item;list-style-type:decimal}</style>";
    let html = format!("{style}<div class=x><div>a</div><div>b</div><li>c</li><div>d</div></div>");
    assert_eq!(bare(&html, 20), "1. a\n2. b\n3. c\n4. d");
    // In time in proportion to their number, as with `li`.
    let html = format!(
        "{style}<div class=x>{}</div>",
        "<div>x</div>".repeat(40_000)
    );
    let started = std::time::Instant::now();
    let shown = bare(&html, 20);
    assert!(
        shown.ends_with("40000. x"),
        "{}",
        &shown[shown.len() - 40..]
    );
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

#[test]
fn a_figure_keeps_its_width_without_its_picture() {
    let html = "<style>body{margin:0} figure{display:table;float:right;margin:0 0 0 16px} \
                figcaption{display:table-caption;caption-side:bottom}</style>\
                <figure><img src=a.png width=250 height=100 alt=A><figcaption>A Televideo terminal \
                of its day</figcaption></figure><p>Some text beside the figure.";
    let shown = text(&laid_as(html, 80, &Limits::default(), false)).join("\n");
    assert!(shown.contains("A Televideo terminal of its"), "{shown}");
}
