//! Selectors and matching them against the document, from right to left.

use std::sync::atomic::{AtomicBool, Ordering};

use cssparser::{Parser, Token};

use crate::dom::{Data, Dom, NodeId, ROOT};

/// Most compounds of one selector.
const MAX_COMPOUNDS: usize = 32;
/// Most simple selectors of one compound: names, classes, attributes and pseudo classes.
const MAX_SIMPLE: usize = 64;
/// Deepest nesting of `:not`, `:is` and `:where`.
const MAX_NESTING: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Combinator {
    Descendant,
    Child,
    NextSibling,
    LaterSibling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttrOp {
    Exists,
    Equals,
    Includes,
    Dash,
    Prefix,
    Suffix,
    Substring,
}

#[derive(Debug, Clone)]
pub(crate) struct AttrTest {
    name: String,
    op: AttrOp,
    value: String,
    ignore_case: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum Pseudo {
    Root,
    Empty,
    Link,
    Checked,
    Disabled,
    Enabled,
    /// `An+B`, counted from the start or the end, among all siblings or those of the same name.
    Nth {
        a: i32,
        b: i32,
        from_end: bool,
        of_type: bool,
    },
    Not(Vec<Selector>),
    Is(Vec<Selector>),
    /// `:hover` and the like, and what is not supported: nothing matches.
    Never,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Compound {
    /// Lower case.
    pub(crate) tag: Option<String>,
    pub(crate) id: Option<String>,
    pub(crate) classes: Vec<String>,
    attrs: Vec<AttrTest>,
    pseudos: Vec<Pseudo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Generated {
    Before,
    After,
}

#[derive(Debug, Clone)]
pub(crate) struct Selector {
    /// The subject first, then each compound to its left.
    pub(crate) compounds: Vec<Compound>,
    /// `combinators[i]` joins `compounds[i + 1]`, on the left, to `compounds[i]`.
    combinators: Vec<Combinator>,
    pub(crate) specificity: u32,
    pub(crate) generated: Option<Generated>,
    /// Hashes of names that ancestors must have: a selector is skipped when one of them is not there.
    pub(crate) ancestors: Vec<u32>,
}

/// A hash of a tag (`0`), an id (`#`) or a class (`.`).
pub(crate) fn name_hash(kind: u8, name: &str) -> u32 {
    name.bytes()
        .fold(2_166_136_261u32 ^ u32::from(kind), |h, b| {
            (h ^ u32::from(b)).wrapping_mul(16_777_619)
        })
}

type Error = cssparser::ParseError<()>;

/// Reads a selector list. A list with a selector that cannot be read is dropped whole.
pub(crate) fn parse_list<'i>(input: &mut Parser<'i>) -> Result<Vec<Selector>, Error> {
    let list = input.parse_comma_separated(|input| parse_one(input, 0))?;
    Ok(list)
}

fn fail<T>() -> Result<T, Error> {
    Err(Error::custom(()))
}

fn parse_one<'i>(input: &mut Parser<'i>, depth: usize) -> Result<Selector, Error> {
    // Left to right, then turned around.
    let mut compounds = Vec::new();
    let mut combinators = Vec::new();
    let mut current = Compound::default();
    // The simple selectors of the compound being read.
    let mut simple = 0;
    let mut empty = true;
    let mut pending: Option<Combinator> = None;
    let mut generated = None;
    let mut specificity = 0u32;
    input.skip_whitespace();
    while let Ok(token) = input.next_including_whitespace().cloned() {
        if let Token::WhiteSpace(_) = token {
            if !empty {
                pending.get_or_insert(Combinator::Descendant);
            }
            continue;
        }
        let combinator = match token {
            Token::Delim('>') => Some(Combinator::Child),
            Token::Delim('+') => Some(Combinator::NextSibling),
            Token::Delim('~') => Some(Combinator::LaterSibling),
            _ => None,
        };
        if let Some(combinator) = combinator {
            if empty || matches!(pending, Some(c) if c != Combinator::Descendant) {
                return fail();
            }
            pending = Some(combinator);
            continue;
        }
        // Nothing follows a pseudo element.
        if generated.is_some() {
            return fail();
        }
        if let Some(combinator) = pending.take() {
            compounds.push(std::mem::take(&mut current));
            combinators.push(combinator);
            if compounds.len() >= MAX_COMPOUNDS {
                return fail();
            }
            simple = 0;
        }
        empty = false;
        simple += 1;
        if simple > MAX_SIMPLE {
            return fail();
        }
        match token {
            Token::Ident(name) => {
                current.tag = Some(name.to_ascii_lowercase());
                specificity = specificity.saturating_add(1);
            }
            Token::Delim('*') => {}
            Token::IDHash(id) => {
                current.id = Some(id.to_string());
                specificity = specificity.saturating_add(1 << 20);
            }
            Token::Delim('.') => match input.next_including_whitespace()?.clone() {
                Token::Ident(class) => {
                    current.classes.push(class.to_string());
                    specificity = specificity.saturating_add(1 << 10);
                }
                _ => return fail(),
            },
            Token::SquareBracketBlock => {
                let test = input.parse_nested_block(parse_attribute)?;
                current.attrs.push(test);
                specificity = specificity.saturating_add(1 << 10);
            }
            Token::Colon => match input.next_including_whitespace()?.clone() {
                Token::Colon => match input.next_including_whitespace()?.clone() {
                    Token::Ident(name) => {
                        generated = Some(match name.to_ascii_lowercase().as_str() {
                            "before" => Generated::Before,
                            "after" => Generated::After,
                            _ => return fail(),
                        });
                        specificity = specificity.saturating_add(1);
                    }
                    _ => return fail(),
                },
                Token::Ident(name) => {
                    let name = name.to_ascii_lowercase();
                    let nth = |b: i32, from_end, of_type| Pseudo::Nth {
                        a: 0,
                        b,
                        from_end,
                        of_type,
                    };
                    // The old spelling of the pseudo elements.
                    if name == "before" || name == "after" {
                        generated = Some(if name == "before" {
                            Generated::Before
                        } else {
                            Generated::After
                        });
                        specificity = specificity.saturating_add(1);
                        continue;
                    }
                    let pseudo = match name.as_str() {
                        "root" => Pseudo::Root,
                        "empty" => Pseudo::Empty,
                        "link" | "any-link" => Pseudo::Link,
                        "checked" => Pseudo::Checked,
                        "disabled" => Pseudo::Disabled,
                        "enabled" => Pseudo::Enabled,
                        "first-child" => nth(1, false, false),
                        "last-child" => nth(1, true, false),
                        "first-of-type" => nth(1, false, true),
                        "last-of-type" => nth(1, true, true),
                        "only-child" => {
                            current.pseudos.push(nth(1, false, false));
                            nth(1, true, false)
                        }
                        "only-of-type" => {
                            current.pseudos.push(nth(1, false, true));
                            nth(1, true, true)
                        }
                        "hover" | "focus" | "active" | "visited" | "focus-within"
                        | "focus-visible" | "target" => Pseudo::Never,
                        _ => return fail(),
                    };
                    current.pseudos.push(pseudo);
                    specificity = specificity.saturating_add(1 << 10);
                }
                Token::Function(name) => {
                    let name = name.to_ascii_lowercase();
                    let (pseudo, own) =
                        input.parse_nested_block(|input| parse_function(&name, input, depth))?;
                    current.pseudos.push(pseudo);
                    specificity = specificity.saturating_add(own);
                }
                _ => return fail(),
            },
            _ => return fail(),
        }
    }
    if empty || pending.is_some_and(|c| c != Combinator::Descendant) {
        return fail();
    }
    compounds.push(current);
    compounds.reverse();
    combinators.reverse();
    let mut ancestors = Vec::new();
    for (i, compound) in compounds.iter().enumerate().skip(1) {
        if !matches!(
            combinators[i - 1],
            Combinator::Child | Combinator::Descendant
        ) {
            continue;
        }
        ancestors.extend(compound.id.iter().map(|id| name_hash(b'#', id)));
        ancestors.extend(compound.classes.iter().map(|c| name_hash(b'.', c)));
        ancestors.extend(compound.tag.iter().map(|t| name_hash(b'0', t)));
    }
    ancestors.truncate(4);
    Ok(Selector {
        compounds,
        combinators,
        specificity,
        generated,
        ancestors,
    })
}

fn parse_function<'i>(
    name: &str,
    input: &mut Parser<'i>,
    depth: usize,
) -> Result<(Pseudo, u32), Error> {
    let of = |from_end, of_type, input: &mut Parser<'i>| {
        let (a, b) = cssparser::parse_nth(input)?;
        Ok((
            Pseudo::Nth {
                a,
                b,
                from_end,
                of_type,
            },
            1 << 10,
        ))
    };
    match name {
        "nth-child" => of(false, false, input),
        "nth-last-child" => of(true, false, input),
        "nth-of-type" => of(false, true, input),
        "nth-last-of-type" => of(true, true, input),
        "not" | "is" | "where" | "-webkit-any" | "-moz-any" if depth < MAX_NESTING => {
            let list = input.parse_comma_separated(|input| parse_one(input, depth + 1))?;
            let specificity = list.iter().map(|s| s.specificity).max().unwrap_or(0);
            Ok(match name {
                "not" => (Pseudo::Not(list), specificity),
                "where" => (Pseudo::Is(list), 0),
                _ => (Pseudo::Is(list), specificity),
            })
        }
        _ => fail(),
    }
}

fn parse_attribute<'i>(input: &mut Parser<'i>) -> Result<AttrTest, Error> {
    let name = input.expect_ident()?.to_ascii_lowercase();
    let mut test = AttrTest {
        name,
        op: AttrOp::Exists,
        value: String::new(),
        ignore_case: false,
    };
    let Ok(token) = input.next().cloned() else {
        return Ok(test);
    };
    test.op = match token {
        Token::Delim('=') => AttrOp::Equals,
        Token::IncludeMatch => AttrOp::Includes,
        Token::DashMatch => AttrOp::Dash,
        Token::PrefixMatch => AttrOp::Prefix,
        Token::SuffixMatch => AttrOp::Suffix,
        Token::SubstringMatch => AttrOp::Substring,
        _ => return fail(),
    };
    test.value = input.expect_ident_or_string()?.to_string();
    test.ignore_case = input.try_parse(|i| i.expect_ident_matching("i")).is_ok();
    if test.ignore_case {
        test.value = test.value.to_lowercase();
    }
    Ok(test)
}

/// Where an element stands among its siblings, counted from 1.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Place {
    index: u32,
    count: u32,
    type_index: u32,
    type_count: u32,
}

/// What matching needs to know of the whole document.
pub(crate) struct Matcher<'a> {
    dom: &'a Dom,
    places: Vec<Place>,
    /// What matching has cost so far: compounds, the tests they are made of and the nodes passed over.
    pub(crate) work: u64,
    /// Past this much work, or once `cancel` is set, nothing more is tested and what is being tested
    /// does not count.
    pub(crate) limit: u64,
    pub(crate) cancel: Option<&'a AtomicBool>,
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Yes,
    /// Try the next candidate of the closest sibling combinator.
    Sibling,
    /// Try the next candidate of the closest descendant combinator.
    Descendant,
    /// No candidate further on can match either.
    No,
}

impl<'a> Matcher<'a> {
    pub(crate) fn new(dom: &'a Dom) -> Self {
        let mut places = vec![Place::default(); dom.len()];
        let mut types = std::collections::HashMap::new();
        for parent in dom.descendants(ROOT) {
            types.clear();
            let mut count = 0;
            for child in dom.children(parent) {
                if let Some(e) = dom.element(child) {
                    count += 1;
                    let seen = types.entry(e.name.clone()).or_insert(0);
                    *seen += 1;
                    places[child as usize] = Place {
                        index: count,
                        type_index: *seen,
                        ..Place::default()
                    };
                }
            }
            for child in dom.children(parent) {
                if let Some(e) = dom.element(child) {
                    let place = &mut places[child as usize];
                    place.count = count;
                    place.type_count = types[&e.name];
                }
            }
        }
        Matcher {
            dom,
            places,
            work: 0,
            limit: u64::MAX,
            cancel: None,
        }
    }

    pub(crate) fn matches(&mut self, selector: &Selector, node: NodeId) -> bool {
        self.from(selector, 0, node) == Outcome::Yes
    }

    fn parent_element(&self, node: NodeId) -> Option<NodeId> {
        self.dom
            .node(node)
            .parent
            .filter(|&p| self.dom.element(p).is_some())
    }

    /// Whether matching has to stop.
    pub(crate) fn stopped(&self) -> bool {
        self.work > self.limit || self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// Counts work about to be done. `false` if it must not be.
    pub(crate) fn spend(&mut self, work: u64) -> bool {
        self.work = self.work.saturating_add(work);
        !self.stopped()
    }

    fn previous_element(&mut self, node: NodeId) -> Option<NodeId> {
        let mut at = self.dom.node(node).prev;
        while let Some(n) = at {
            if self.dom.element(n).is_some() {
                break;
            }
            // There may be any number of comments and pieces of text in between.
            if !self.spend(1) {
                return None;
            }
            at = self.dom.node(n).prev;
        }
        at
    }

    fn from(&mut self, selector: &Selector, i: usize, node: NodeId) -> Outcome {
        if !self.spend(1) {
            return Outcome::No;
        }
        if !self.compound(&selector.compounds[i], node) {
            return Outcome::Sibling;
        }
        let Some(&combinator) = selector.combinators.get(i) else {
            return Outcome::Yes;
        };
        let upward = matches!(combinator, Combinator::Descendant | Combinator::Child);
        let next = |matcher: &mut Self, node| {
            if upward {
                matcher.parent_element(node)
            } else {
                matcher.previous_element(node)
            }
        };
        let mut candidate = next(self, node);
        while let Some(other) = candidate {
            let outcome = self.from(selector, i + 1, other);
            match (outcome, combinator) {
                (Outcome::Yes | Outcome::No, _) => return outcome,
                (_, Combinator::NextSibling) => return outcome,
                (_, Combinator::Child) => return Outcome::Descendant,
                (Outcome::Descendant, Combinator::LaterSibling) => return outcome,
                _ => {}
            }
            if !self.spend(1) {
                return Outcome::No;
            }
            candidate = next(self, other);
        }
        if upward {
            Outcome::No
        } else {
            Outcome::Descendant
        }
    }

    fn compound(&mut self, compound: &Compound, node: NodeId) -> bool {
        let dom = self.dom;
        let Some(element) = dom.element(node) else {
            return false;
        };
        if compound
            .tag
            .as_ref()
            .is_some_and(|t| !(*element.name).eq_ignore_ascii_case(t))
            || compound
                .id
                .as_ref()
                .is_some_and(|id| element.attr("id") != Some(id))
        {
            return false;
        }
        // A long list of classes takes long to look through, for each class that is asked for.
        let listed = element.attr("class").map_or(0, str::len) as u64;
        for class in &compound.classes {
            if !self.spend(1 + listed / 32) || !element.has_class(class) {
                return false;
            }
        }
        for test in &compound.attrs {
            let value = element.attr(&test.name);
            // So does a long value, and longer when it is copied in lower case first.
            let length = value.map_or(0, str::len) + test.value.len();
            let step = if test.ignore_case { 8 } else { 64 };
            if !self.spend(1 + length as u64 / step) {
                return false;
            }
            if !value.is_some_and(|value| attribute_matches(test, value)) {
                return false;
            }
        }
        compound
            .pseudos
            .iter()
            .all(|p| self.spend(1) && self.pseudo(p, node))
    }

    fn pseudo(&mut self, pseudo: &Pseudo, node: NodeId) -> bool {
        let dom = self.dom;
        let Some(element) = dom.element(node) else {
            return false;
        };
        match pseudo {
            Pseudo::Root => dom.node(node).parent == Some(ROOT),
            Pseudo::Empty => dom.children(node).all(|c| {
                self.spend(1)
                    && match &dom.node(c).data {
                        Data::Element(_) => false,
                        Data::Text(t) => t.is_empty(),
                        _ => true,
                    }
            }),
            Pseudo::Link => {
                matches!(&*element.name, "a" | "area") && element.attr("href").is_some()
            }
            Pseudo::Checked => match &*element.name {
                "input" => element.attr("checked").is_some(),
                "option" => element.attr("selected").is_some(),
                _ => false,
            },
            Pseudo::Disabled => element.attr("disabled").is_some(),
            Pseudo::Enabled => {
                matches!(
                    &*element.name,
                    "input" | "button" | "select" | "textarea" | "option"
                ) && element.attr("disabled").is_none()
            }
            &Pseudo::Nth {
                a,
                b,
                from_end,
                of_type,
            } => {
                let place = self.places[node as usize];
                let (index, count) = if of_type {
                    (place.type_index, place.type_count)
                } else {
                    (place.index, place.count)
                };
                let position = if from_end {
                    i64::from(count) - i64::from(index) + 1
                } else {
                    i64::from(index)
                };
                let (a, offset) = (i64::from(a), position - i64::from(b));
                if a == 0 {
                    offset == 0
                } else {
                    offset % a == 0 && offset / a >= 0
                }
            }
            Pseudo::Not(list) => !list.iter().any(|s| self.matches(s, node)),
            Pseudo::Is(list) => list.iter().any(|s| self.matches(s, node)),
            Pseudo::Never => false,
        }
    }
}

fn attribute_matches(test: &AttrTest, value: &str) -> bool {
    if test.op == AttrOp::Exists {
        return true;
    }
    let lowered;
    // What is wanted was lowered when it was read.
    let (value, wanted) = if test.ignore_case {
        lowered = value.to_lowercase();
        (lowered.as_str(), test.value.as_str())
    } else {
        (value, test.value.as_str())
    };
    match test.op {
        AttrOp::Exists => true,
        AttrOp::Equals => value == wanted,
        AttrOp::Includes => value.split_ascii_whitespace().any(|v| v == wanted),
        AttrOp::Dash => value
            .strip_prefix(wanted)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
        AttrOp::Prefix => !wanted.is_empty() && value.starts_with(wanted),
        AttrOp::Suffix => !wanted.is_empty() && value.ends_with(wanted),
        AttrOp::Substring => !wanted.is_empty() && value.contains(wanted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;

    fn selector(text: &str) -> Option<Selector> {
        let mut parser = Parser::new(text);
        parser
            .parse_entirely(parse_list)
            .ok()
            .and_then(|mut l| l.pop())
    }

    /// The ids of the elements that match.
    fn matched(html: &str, text: &str) -> String {
        let dom = crate::dom::parse(html, &Limits::default(), || false);
        let selector = selector(text).unwrap_or_else(|| panic!("{text}"));
        let mut matcher = Matcher::new(&dom);
        let ids: Vec<&str> = dom
            .descendants(ROOT)
            .filter(|&n| matcher.matches(&selector, n))
            .filter_map(|n| dom.attr(n, "id"))
            .collect();
        ids.join(" ")
    }

    const PAGE: &str = "<div id=a class='x y'><p id=b lang=en-GB>t</p><ul id=c>\
        <li id=d></li><li id=e class=x data-k='Ab cd'></li><li id=f>z</li></ul></div>\
        <a id=g href=/>l</a><a id=h>n</a>";

    #[test]
    fn selectors_match() {
        for (text, ids) in [
            ("div p", "b"),
            ("div > li", ""),
            ("ul > li", "d e f"),
            ("div li.x", "e"),
            (".x", "a e"),
            (".x.y", "a"),
            ("#c li + li", "e f"),
            ("#d ~ li", "e f"),
            ("p + ul li:first-child", "d"),
            ("li:last-child", "f"),
            ("li:nth-child(odd)", "d f"),
            ("li:nth-last-child(-n+2)", "e f"),
            ("li:not(.x, :empty)", "f"),
            ("li:is(#d, #f)", "d f"),
            ("[lang|=en]", "b"),
            ("[data-k~=cd]", "e"),
            ("[data-k^=ab i]", "e"),
            ("[data-k$=cd]", "e"),
            ("a:link", "g"),
            ("body > a:hover", ""),
            ("html div ul li", "d e f"),
        ] {
            assert_eq!(matched(PAGE, text), ids, "{text}");
        }
    }

    #[test]
    fn what_is_not_understood_is_refused() {
        for bad in [
            "",
            "a:has(b)",
            "a >",
            "> a",
            "a::first-line",
            "a..b",
            "::before x",
            "a + + b",
        ] {
            assert!(selector(bad).is_none(), "{bad}");
        }
        assert!(selector(&"a ".repeat(40)).is_none());
        let spec = |t: &str| selector(t).unwrap().specificity;
        assert!(spec("#a") > spec(".a.b.c.d"));
        assert!(spec(".a") > spec("div span em"));
        assert_eq!(spec(":where(#a) p"), spec("p"));
        assert_eq!(spec(":not(#a)"), spec("#a"));
        assert_eq!(
            selector("p::after").unwrap().generated,
            Some(Generated::After)
        );
    }

    #[test]
    fn a_compound_holds_only_so_many_selectors() {
        for part in [".a", ":empty", "[a]", ":not(b)", "#a", "*"] {
            assert!(selector(&part.repeat(64)).is_some(), "{part}");
            assert!(selector(&part.repeat(65)).is_none(), "{part}");
        }
        // Counted anew for each compound, and specificity does not run over.
        assert!(selector(&vec!["#a".repeat(64); 32].join(" ")).is_some());
        let many = format!(":is({0}){0}", "#a".repeat(63));
        assert!(selector(&format!(":is({many}){}", "#a".repeat(63))).is_some());
    }

    #[test]
    fn each_test_is_work_and_stops_at_the_limit_or_when_cancelled() {
        let long = "k ".repeat(1000);
        let html = format!("<b class='{long}a'>{}</b>", "<!---->".repeat(1000));
        let dom = crate::dom::parse(&html, &Limits::default(), || false);
        let b = dom.descendants(ROOT).find(|&n| dom.tag(n) == "b").unwrap();
        for text in ["b:empty", "b.a", "b:not(.x, .y)", "[class~=a]"] {
            let selector = selector(text).unwrap();
            let mut matcher = Matcher::new(&dom);
            assert!(matcher.matches(&selector, b), "{text}");
            assert!(matcher.work > 30, "{text}: {}", matcher.work);
            matcher.work = 0;
            matcher.limit = 10;
            // Not `matches`, which the caller must not believe either: that it stops.
            matcher.matches(&selector, b);
            assert!(
                matcher.stopped() && matcher.work < 100,
                "{text}: {}",
                matcher.work
            );
        }
        // Comments between two siblings are passed over one by one.
        let html = format!("<i></i>{}<b></b>", "<!---->".repeat(1000));
        let dom = crate::dom::parse(&html, &Limits::default(), || false);
        let apart = selector("i + b").unwrap();
        let mut matcher = Matcher::new(&dom);
        assert!(dom.descendants(ROOT).any(|n| matcher.matches(&apart, n)));
        assert!(matcher.work > 1000, "{}", matcher.work);

        let cancel = AtomicBool::new(true);
        let mut matcher = Matcher::new(&dom);
        matcher.cancel = Some(&cancel);
        let b = dom.descendants(ROOT).find(|&n| dom.tag(n) == "b").unwrap();
        assert!(!matcher.matches(&apart, b));
        assert!(matcher.work < 100, "{}", matcher.work);
    }

    #[test]
    fn a_hostile_selector_on_a_deep_tree_stays_quick() {
        let html = "<div>".repeat(250);
        let dom = crate::dom::parse(&html, &Limits::default(), || false);
        let selector = selector("p div div div div div div div div div div div").unwrap();
        let mut matcher = Matcher::new(&dom);
        for node in dom.descendants(ROOT) {
            assert!(!matcher.matches(&selector, node));
        }
        assert!(matcher.work < 250 * 250 * 12, "{}", matcher.work);
    }
}
