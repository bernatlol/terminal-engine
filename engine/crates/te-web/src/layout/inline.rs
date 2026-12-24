//! Lines of inline content: collapsing spaces, breaking where allowed, and aligning.

use te_ui::text::{cluster_width, shown};
use unicode_segmentation::UnicodeSegmentation;

use super::boxes::Item;
use super::{Look, Span};
use crate::css::{Align, WhiteSpace};

/// Widest word counted when deciding how narrow a column may be: longer ones are cut.
const MAX_WORD: u32 = 30;

#[derive(Default)]
pub(super) struct Lines {
    pub(super) lines: Vec<Vec<Span>>,
    /// The line of each anchor.
    pub(super) anchors: Vec<(String, usize)>,
    /// The width of the widest line.
    pub(super) widest: u32,
    /// The widest piece that cannot be broken.
    pub(super) longest_word: u32,
    /// The widest of those that hold text kept in its shape, which is not to be cut either.
    pub(super) longest_fixed: u32,
    /// Where each line starts and how wide its place is.
    pub(super) places: Vec<(u32, u32)>,
}

/// The place for each line: how far in it starts and its width, which is 0 where there is no room.
pub(super) type Room<'a> = dyn Fn(usize) -> (u32, u32) + 'a;

struct Breaker<'a> {
    room: &'a Room<'a>,
    /// Of the line being filled.
    width: u32,
    out: Lines,
    line: Vec<Span>,
    used: u32,
    /// Pieces that must stay together, waiting for a place to break, each with whether it may be cut.
    word: Vec<(Span, bool)>,
    word_width: u32,
    /// A space was seen: it goes before the next word, unless the line breaks there.
    space: Option<(Look, Option<u32>)>,
    /// The text being read may break at its spaces.
    wrap: bool,
    /// A word wider than the line is cut. Only preformatted text runs past the edge.
    cut: bool,
    /// A line may break before the next word to start.
    breakable: bool,
    /// The waiting word may move to the next line: a line could break before it, whatever its own text
    /// says.
    movable: bool,
    /// Anchors waiting for the next thing placed.
    anchors: Vec<String>,
    /// Columns left empty at the start of the first line.
    indent: u32,
}

/// The characters CJK text may break between.
fn breaks_anywhere(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ff60}' | '\u{20000}'..='\u{3fffd}')
}

/// The text of a cluster as cells will show it.
fn visible(cluster: &str, out: &mut String) {
    for c in shown(cluster) {
        match c {
            // Soft hyphens only show where a word is cut.
            '\u{ad}' => {}
            '\u{a0}' => out.push(' '),
            c => out.push(c),
        }
    }
}

fn append(line: &mut Vec<Span>, piece: Span) {
    if let Some(last) = line.last_mut()
        && last.look == piece.look
        && last.target == piece.target
        && last.x + last.width == piece.x
    {
        last.text.push_str(&piece.text);
        last.width += piece.width;
    } else {
        line.push(piece);
    }
}

impl Breaker<'_> {
    fn piece(&mut self, text: String, width: u32, look: Look, target: Option<u32>) {
        if width == 0 {
            return;
        }
        if self.word.is_empty() {
            self.movable = self.breakable;
            self.breakable = false;
        }
        self.word_width += width;
        let x = self.word_width - width;
        let piece = Span {
            x,
            text,
            width,
            look,
            target,
        };
        match self.word.last_mut() {
            Some((last, cut))
                if *cut == self.cut && last.look == piece.look && last.target == piece.target =>
            {
                last.text.push_str(&piece.text);
                last.width += piece.width;
            }
            _ => self.word.push((piece, self.cut)),
        }
    }

    fn new_line(&mut self) {
        self.out.widest = self.out.widest.max(self.used);
        let (start, _) = (self.room)(self.out.lines.len());
        self.out.places.push((start, self.width));
        self.out.lines.push(std::mem::take(&mut self.line));
        self.used = 0;
        self.space = None;
        self.width = (self.room)(self.out.lines.len()).1;
    }

    /// Leaves empty the lines that have no room at all.
    fn skip_full_lines(&mut self) {
        while self.width == 0 && self.line.is_empty() {
            self.new_line();
        }
    }

    /// Puts the waiting word on the line, moving to the next one first if it does not fit.
    fn place(&mut self) {
        if self.word.is_empty() {
            return;
        }
        self.skip_full_lines();
        self.out.longest_word = self.out.longest_word.max(self.word_width);
        if self.out.lines.is_empty() && self.line.is_empty() {
            self.used = self.indent.min(self.width / 2);
        }
        let space = u32::from(self.space.is_some() && !self.line.is_empty());
        if self.movable && !self.line.is_empty() && self.used + space + self.word_width > self.width
        {
            self.new_line();
            self.skip_full_lines();
        }
        if let Some((look, target)) = self.space.take()
            && !self.line.is_empty()
        {
            // A space between two links, or a link and text, belongs to neither.
            let next = self.word.first().map(|(p, _)| (p.look, p.target));
            let (look, target) = match next {
                Some((next_look, next_target)) if next_target != target => (
                    Look {
                        underline: false,
                        bg: if next_look.bg == look.bg {
                            look.bg
                        } else {
                            None
                        },
                        ..look
                    },
                    None,
                ),
                _ => (look, target),
            };
            append(
                &mut self.line,
                Span {
                    x: self.used,
                    text: " ".into(),
                    width: 1,
                    look,
                    target,
                },
            );
            self.used += 1;
        }
        for anchor in self.anchors.drain(..) {
            self.out.anchors.push((anchor, self.out.lines.len()));
        }
        let word = std::mem::take(&mut self.word);
        if word.iter().any(|(_, cut)| !cut) {
            self.out.longest_fixed = self.out.longest_fixed.max(self.word_width);
        }
        self.word_width = 0;
        for (piece, cut) in word {
            if !cut || self.used + piece.width <= self.width {
                let x = self.used;
                self.used += piece.width;
                append(&mut self.line, Span { x, ..piece });
                continue;
            }
            // Wider than what is left of the line.
            self.cut_piece(&piece);
        }
    }

    /// Puts text that does not fit on several lines, breaking after a space or the punctuation of
    /// addresses where it can, and anywhere where it cannot.
    fn cut_piece(&mut self, piece: &Span) {
        let breaks = [' ', '/', '-', '_', '.', '?', '&', '='];
        for part in piece.text.split_inclusive(breaks) {
            let whole = te_ui::text::text_width(part) as u32;
            if self.used + whole > self.width && whole <= self.width && self.used > 0 {
                self.new_line();
            }
            let mut text = String::new();
            let mut width = 0;
            for cluster in part.graphemes(true) {
                let w = cluster_width(cluster) as u32;
                if self.used + width + w > self.width && self.used + width > 0 {
                    self.add(piece, std::mem::take(&mut text), std::mem::take(&mut width));
                    self.new_line();
                }
                text.push_str(cluster);
                width += w;
            }
            self.add(piece, text, width);
        }
    }

    /// Puts text with the look of `piece` at the end of the line.
    fn add(&mut self, piece: &Span, text: String, width: u32) {
        if width == 0 {
            return;
        }
        let x = self.used;
        self.used += width;
        append(
            &mut self.line,
            Span {
                x,
                text,
                width,
                look: piece.look,
                target: piece.target,
            },
        );
    }

    /// Text where runs of white space count as one.
    fn collapsed(&mut self, text: &str, look: Look, target: Option<u32>, space: WhiteSpace) {
        self.wrap = space != WhiteSpace::NoWrap;
        self.cut = true;
        let mut word = String::new();
        let mut width = 0;
        for cluster in text.graphemes(true) {
            let first = cluster.chars().next().unwrap_or(' ');
            if first.is_ascii_whitespace() {
                self.piece(
                    std::mem::take(&mut word),
                    std::mem::take(&mut width),
                    look,
                    target,
                );
                if space == WhiteSpace::PreLine && cluster.contains('\n') {
                    self.place();
                    self.new_line();
                    continue;
                }
                if self.wrap {
                    self.place();
                    self.space = Some((look, target));
                    self.breakable = true;
                } else if !self.word.is_empty() || !self.line.is_empty() && self.space.is_none() {
                    // Kept with its neighbors.
                    if self.word.last().is_none_or(|(p, _)| !p.text.ends_with(' ')) {
                        self.piece(" ".into(), 1, look, target);
                    }
                }
                continue;
            }
            if breaks_anywhere(first) && self.wrap {
                self.piece(
                    std::mem::take(&mut word),
                    std::mem::take(&mut width),
                    look,
                    target,
                );
                self.place();
                self.breakable = true;
                let mut text = String::new();
                visible(cluster, &mut text);
                self.piece(text, cluster_width(cluster) as u32, look, target);
                self.place();
                self.breakable = true;
                continue;
            }
            let before = word.len();
            visible(cluster, &mut word);
            if word.len() > before {
                width += te_ui::text::text_width(&word[before..]) as u32;
            }
        }
        self.piece(word, width, look, target);
    }

    /// Text shown as written.
    fn preformatted(&mut self, text: &str, look: Look, target: Option<u32>, wrap: bool) {
        self.wrap = wrap;
        self.cut = wrap;
        let mut word = String::new();
        let mut width = 0;
        for cluster in text.graphemes(true) {
            match cluster {
                "\n" | "\r\n" | "\r" => {
                    self.piece(
                        std::mem::take(&mut word),
                        std::mem::take(&mut width),
                        look,
                        target,
                    );
                    self.place();
                    self.new_line();
                }
                "\t" => {
                    self.piece(
                        std::mem::take(&mut word),
                        std::mem::take(&mut width),
                        look,
                        target,
                    );
                    let at = self.used + self.word_width;
                    let spaces = 8 - at % 8;
                    self.piece(" ".repeat(spaces as usize), spaces, look, target);
                }
                " " => {
                    word.push(' ');
                    width += 1;
                    if wrap {
                        self.piece(
                            std::mem::take(&mut word),
                            std::mem::take(&mut width),
                            look,
                            target,
                        );
                        self.place();
                        self.breakable = true;
                    }
                }
                _ => {
                    let before = word.len();
                    visible(cluster, &mut word);
                    width += te_ui::text::text_width(&word[before..]) as u32;
                }
            }
        }
        self.piece(word, width, look, target);
    }
}

/// Breaks `items` into lines, each in the place `room` gives it. With a width of `u32::MAX` nothing is
/// broken, which measures them.
pub(super) fn break_lines(items: &[Item], room: &Room, indent: u32) -> Lines {
    let mut breaker = Breaker {
        room,
        width: room(0).1,
        out: Lines::default(),
        line: Vec::new(),
        used: 0,
        word: Vec::new(),
        word_width: 0,
        space: None,
        wrap: true,
        cut: true,
        breakable: true,
        movable: true,
        anchors: Vec::new(),
        indent,
    };
    for item in items {
        match item {
            Item::Text {
                text,
                look,
                target,
                space,
            } => match space {
                WhiteSpace::Pre => breaker.preformatted(text, *look, *target, false),
                WhiteSpace::PreWrap => breaker.preformatted(text, *look, *target, true),
                _ => breaker.collapsed(text, *look, *target, *space),
            },
            Item::Atom { text, look, target } => {
                breaker.place();
                let mut shown = String::new();
                for cluster in text.graphemes(true) {
                    visible(cluster, &mut shown);
                }
                let width = te_ui::text::text_width(&shown) as u32;
                breaker.wrap = true;
                breaker.cut = true;
                breaker.breakable = true;
                breaker.piece(shown, width, *look, *target);
                breaker.place();
                breaker.breakable = true;
            }
            Item::Gap(cells) => {
                let look = Look::default();
                breaker.piece(" ".repeat(*cells as usize), *cells, look, None);
            }
            Item::Break => {
                breaker.place();
                breaker.new_line();
            }
            Item::Anchor(name) => breaker.anchors.push(name.clone()),
            Item::Room(_) => {}
        }
    }
    breaker.place();
    if !breaker.line.is_empty() {
        breaker.new_line();
    }
    let last = breaker.out.lines.len().saturating_sub(1);
    for anchor in breaker.anchors.drain(..) {
        breaker.out.anchors.push((anchor, last));
    }
    breaker.out
}

/// The narrowest and the widest these items would like to be.
pub(super) fn measure(items: &[Item], indent: u32) -> (u32, u32) {
    let lines = break_lines(items, &|_| (0, u32::MAX), indent);
    // Text that keeps its shape is whole up to where it may break; long words are cut.
    let min = lines.longest_word.min(MAX_WORD).max(lines.longest_fixed);
    let room = items.iter().filter_map(|item| match item {
        Item::Room(cells) => Some(*cells),
        _ => None,
    });
    (min, room.fold(lines.widest.max(min), u32::max))
}

/// Moves the lines to where their places and the alignment put them.
pub(super) fn align(lines: &mut [Vec<Span>], places: &[(u32, u32)], align: Align) {
    for (line, &(start, width)) in lines.iter_mut().zip(places) {
        let used = line.iter().map(|s| s.x + s.width).max().unwrap_or(0);
        let free = width.saturating_sub(used);
        let shift = start
            + match align {
                Align::Left => 0,
                Align::Center => free / 2,
                Align::Right => free,
            };
        for span in line {
            span.x += shift;
        }
    }
}
