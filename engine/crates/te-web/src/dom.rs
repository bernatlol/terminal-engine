//! The document tree, built by `html5ever`. Nodes live in one list, so that neither building nor dropping
//! a deep document recurses.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Instant;

use html5ever::interface::TokenizerResult;
use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts};
use html5ever::{Attribute, LocalName, Namespace, QualName, local_name, ns};
use icu_normalizer::ComposingNormalizerBorrowed;

use crate::limits::Limits;

pub(crate) type NodeId = u32;

/// The document node.
pub(crate) const ROOT: NodeId = 0;

#[derive(Debug)]
pub(crate) struct Element {
    pub(crate) name: LocalName,
    /// An HTML element, not SVG or MathML.
    pub(crate) html: bool,
    pub(crate) attrs: Vec<(LocalName, String)>,
}

impl Element {
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| &**n == name)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn has_class(&self, class: &str) -> bool {
        self.attr("class")
            .is_some_and(|c| c.split_ascii_whitespace().any(|c| c == class))
    }
}

#[derive(Debug)]
pub(crate) enum Data {
    Document,
    Element(Element),
    Text(String),
    /// Comments, processing instructions and the contents of `<template>`.
    Other,
}

#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) parent: Option<NodeId>,
    pub(crate) first: Option<NodeId>,
    pub(crate) last: Option<NodeId>,
    pub(crate) prev: Option<NodeId>,
    pub(crate) next: Option<NodeId>,
    depth: u32,
    pub(crate) data: Data,
}

#[derive(Debug)]
pub(crate) struct Dom {
    nodes: Vec<Node>,
    /// The document was cut: too large, too many nodes or too slow to parse.
    pub(crate) truncated: bool,
    /// The form of the controls that the parser found outside their form element, as happens with
    /// forms written across the cells of a table.
    owners: HashMap<NodeId, NodeId>,
}

impl Dom {
    /// The form that `id` belongs to though it is not inside it.
    pub(crate) fn form_owner(&self, id: NodeId) -> Option<NodeId> {
        self.owners.get(&id).copied()
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    pub(crate) fn element(&self, id: NodeId) -> Option<&Element> {
        match &self.node(id).data {
            Data::Element(e) => Some(e),
            _ => None,
        }
    }

    /// The name of an HTML element; empty for anything else.
    pub(crate) fn tag(&self, id: NodeId) -> &str {
        match self.element(id) {
            Some(e) if e.html => &e.name,
            _ => "",
        }
    }

    pub(crate) fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.element(id).and_then(|e| e.attr(name))
    }

    pub(crate) fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = self.node(id).first;
        std::iter::from_fn(move || {
            let current = next?;
            next = self.node(current).next;
            Some(current)
        })
    }

    /// `id` and everything below it, in document order.
    pub(crate) fn descendants(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = Some(id);
        std::iter::from_fn(move || {
            let current = next?;
            next = self.node(current).first.or_else(|| {
                let mut at = current;
                loop {
                    if at == id {
                        return None;
                    }
                    let node = self.node(at);
                    if let Some(sibling) = node.next {
                        return Some(sibling);
                    }
                    at = node.parent?;
                }
            });
            Some(current)
        })
    }

    /// The text below a node, up to `limit` bytes.
    pub(crate) fn text(&self, id: NodeId, limit: usize) -> String {
        let mut text = String::new();
        for node in self.descendants(id) {
            if let Data::Text(t) = &self.node(node).data {
                text.push_str(t);
                if text.len() >= limit {
                    truncate_at_boundary(&mut text, limit);
                    break;
                }
            }
        }
        text
    }

    /// The first HTML element called `tag`, in document order.
    pub(crate) fn find(&self, tag: &str) -> Option<NodeId> {
        self.descendants(ROOT).find(|&n| self.tag(n) == tag)
    }

    /// The closest ancestor of `id`, itself included, that is an HTML element called `tag`.
    pub(crate) fn closest(&self, id: NodeId, tag: &str) -> Option<NodeId> {
        let mut at = Some(id);
        while let Some(node) = at {
            if self.tag(node) == tag {
                return Some(node);
            }
            at = self.node(node).parent;
        }
        None
    }
}

impl Dom {
    fn add(&mut self, parent: NodeId, data: Data) -> NodeId {
        let id = self.nodes.len() as NodeId;
        let depth = self.node(parent).depth + 1;
        self.nodes.push(Node {
            parent: Some(parent),
            first: None,
            last: None,
            prev: None,
            next: None,
            depth,
            data,
        });
        id
    }

    /// Puts a paragraph with a link at the start of the body.
    pub(crate) fn add_notice(&mut self, text: &str, href: &str) {
        let Some(body) = self.find("body") else {
            return;
        };
        let element = |name: LocalName, attrs| {
            Data::Element(Element {
                name,
                html: true,
                attrs,
            })
        };
        let p = self.add(body, element(local_name!("p"), Vec::new()));
        let link = vec![(local_name!("href"), href.to_string())];
        let a = self.add(p, element(local_name!("a"), link));
        let t = self.add(a, Data::Text(text.to_string()));
        for (parent, child) in [(p, a), (a, t)] {
            self.nodes[parent as usize].first = Some(child);
            self.nodes[parent as usize].last = Some(child);
        }
        let first = self.nodes[body as usize].first;
        self.nodes[p as usize].next = first;
        match first {
            Some(f) => self.nodes[f as usize].prev = Some(p),
            None => self.nodes[body as usize].last = Some(p),
        }
        self.nodes[body as usize].first = Some(p);
    }
}

fn truncate_at_boundary(text: &mut String, limit: usize) {
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

/// The name of an element as the parser asks for it.
#[derive(Debug)]
pub(crate) struct Name(Namespace, LocalName);

impl html5ever::interface::ElemName for Name {
    fn ns(&self) -> &Namespace {
        &self.0
    }

    fn local_name(&self) -> &LocalName {
        &self.1
    }
}

/// What the parser writes into.
struct Sink {
    nodes: RefCell<Vec<Node>>,
    /// The names of elements by node, which the parser asks for all the time.
    names: RefCell<Vec<Option<(Namespace, LocalName)>>>,
    templates: RefCell<HashMap<NodeId, NodeId>>,
    owners: RefCell<HashMap<NodeId, NodeId>>,
    created: Cell<Option<NodeId>>,
    max_depth: u32,
    max_attributes: usize,
    max_attribute_bytes: usize,
}

impl Sink {
    fn push(&self, data: Data) -> NodeId {
        let mut nodes = self.nodes.borrow_mut();
        let id = nodes.len() as NodeId;
        nodes.push(Node {
            parent: None,
            first: None,
            last: None,
            prev: None,
            next: None,
            depth: 0,
            data,
        });
        id
    }

    fn attributes(&self, attrs: Vec<Attribute>) -> Vec<(LocalName, String)> {
        attrs
            .into_iter()
            .take(self.max_attributes)
            .map(|a| {
                let mut value = String::from(&*a.value);
                if value.len() > self.max_attribute_bytes {
                    truncate_at_boundary(&mut value, self.max_attribute_bytes);
                }
                (a.name.local, value)
            })
            .collect()
    }

    fn detach(&self, id: NodeId) {
        let mut nodes = self.nodes.borrow_mut();
        let (parent, prev, next) = {
            let n = &nodes[id as usize];
            (n.parent, n.prev, n.next)
        };
        let Some(parent) = parent else { return };
        match prev {
            Some(p) => nodes[p as usize].next = next,
            None => nodes[parent as usize].first = next,
        }
        match next {
            Some(n) => nodes[n as usize].prev = prev,
            None => nodes[parent as usize].last = prev,
        }
        let n = &mut nodes[id as usize];
        (n.parent, n.prev, n.next) = (None, None, None);
    }

    /// How many ancestors `id` has, counted up to `most`.
    fn depth(&self, id: NodeId, most: u32) -> u32 {
        let nodes = self.nodes.borrow();
        let mut depth = 0;
        let mut at = nodes[id as usize].parent;
        while let Some(up) = at
            && depth < most
        {
            depth += 1;
            at = nodes[up as usize].parent;
        }
        depth
    }

    /// Puts `child` under `parent`, before `before` or at the end. A node that would go deeper than the
    /// limit is attached higher up; what it holds is seen to once the document is complete.
    fn attach(&self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        self.detach(child);
        let mut nodes = self.nodes.borrow_mut();
        let (mut parent, mut before) = (parent, before);
        // A node never goes inside itself.
        let mut ancestors = 0;
        let mut above = Some(parent);
        while let Some(a) = above {
            if a == child {
                return;
            }
            above = nodes[a as usize].parent;
            ancestors += u32::from(above.is_some());
        }
        for _ in self.max_depth..=ancestors {
            let Some(up) = nodes[parent as usize].parent else {
                break;
            };
            (parent, before) = (up, None);
        }
        let prev = match before {
            Some(b) => nodes[b as usize].prev,
            None => nodes[parent as usize].last,
        };
        match prev {
            Some(p) => nodes[p as usize].next = Some(child),
            None => nodes[parent as usize].first = Some(child),
        }
        match before {
            Some(b) => nodes[b as usize].prev = Some(child),
            None => nodes[parent as usize].last = Some(child),
        }
        let n = &mut nodes[child as usize];
        (n.parent, n.prev, n.next) = (Some(parent), prev, before);
    }

    /// Appends text, joining it to a text node just before.
    fn text(&self, parent: NodeId, text: &str, before: Option<NodeId>) {
        {
            let mut nodes = self.nodes.borrow_mut();
            let previous = match before {
                Some(b) => nodes[b as usize].prev,
                None => nodes[parent as usize].last,
            };
            if let Some(p) = previous
                && let Data::Text(existing) = &mut nodes[p as usize].data
            {
                existing.push_str(text);
                return;
            }
        }
        let id = self.push(Data::Text(text.to_string()));
        self.attach(parent, id, before);
    }
}

impl TreeSink for Sink {
    type Handle = NodeId;
    type Output = Self;
    type ElemName<'a> = Name;

    fn finish(self) -> Self {
        self
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> NodeId {
        ROOT
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn elem_name<'a>(&'a self, target: &'a NodeId) -> Name {
        let names = self.names.borrow();
        match names.get(*target as usize).and_then(Option::as_ref) {
            Some((ns, local)) => Name(ns.clone(), local.clone()),
            None => Name(ns!(html), local_name!("")),
        }
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> NodeId {
        let element = Element {
            name: name.local.clone(),
            html: name.ns == ns!(html),
            attrs: self.attributes(attrs),
        };
        let id = self.push(Data::Element(element));
        let mut names = self.names.borrow_mut();
        names.resize(id as usize + 1, None);
        names[id as usize] = Some((name.ns, name.local));
        drop(names);
        if flags.template {
            let contents = self.push(Data::Other);
            self.templates.borrow_mut().insert(id, contents);
        }
        self.created.set(Some(id));
        id
    }

    fn associate_with_form(
        &self,
        target: &NodeId,
        form: &NodeId,
        _nodes: (&NodeId, Option<&NodeId>),
    ) {
        self.owners.borrow_mut().insert(*target, *form);
    }

    fn create_comment(&self, _text: StrTendril) -> NodeId {
        self.push(Data::Other)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> NodeId {
        self.push(Data::Other)
    }

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        self.templates
            .borrow()
            .get(target)
            .copied()
            .unwrap_or(*target)
    }

    fn same_node(&self, x: &NodeId, y: &NodeId) -> bool {
        x == y
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        match child {
            NodeOrText::AppendNode(node) => self.attach(*parent, node, None),
            NodeOrText::AppendText(text) => self.text(*parent, &text, None),
        }
    }

    fn append_before_sibling(&self, sibling: &NodeId, child: NodeOrText<NodeId>) {
        let Some(parent) = self.nodes.borrow()[*sibling as usize].parent else {
            return;
        };
        match child {
            NodeOrText::AppendNode(node) => self.attach(parent, node, Some(*sibling)),
            NodeOrText::AppendText(text) => self.text(parent, &text, Some(*sibling)),
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        prev_element: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        if self.nodes.borrow()[*element as usize].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<Attribute>) {
        let attrs = self.attributes(attrs);
        if let Data::Element(e) = &mut self.nodes.borrow_mut()[*target as usize].data {
            for (name, value) in attrs {
                if e.attrs.len() < self.max_attributes && !e.attrs.iter().any(|(n, _)| *n == name) {
                    e.attrs.push((name, value));
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &NodeId) {
        self.detach(*target);
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        loop {
            let first = self.nodes.borrow()[*node as usize].first;
            let Some(child) = first else { break };
            self.attach(*new_parent, child, None);
        }
    }
}

/// Stands between the tokenizer and the tree builder. The builder looks through all its open elements
/// for most tags, so their number has to stay bounded: an element opened too deep is closed at once.
struct Bounded {
    builder: TreeBuilder<NodeId, Sink>,
    max_depth: u32,
    max_nodes: usize,
    full: Cell<bool>,
}

/// Elements that have no end tag, or whose contents the tokenizer reads in its own way.
fn stays_open(name: &str) -> bool {
    !matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "source"
            | "track"
            | "wbr"
            | "script"
            | "style"
            | "textarea"
            | "title"
            | "xmp"
            | "iframe"
            | "noembed"
            | "noframes"
            | "plaintext"
            | "html"
            | "head"
            | "body"
    )
}

impl TokenSink for Bounded {
    type Handle = NodeId;

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<NodeId> {
        if self.full.get() && !matches!(token, Token::EOFToken) {
            return TokenSinkResult::Continue;
        }
        let opened = match &token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag && stays_open(&tag.name) => {
                Some(tag.name.clone())
            }
            _ => None,
        };
        self.builder.sink.created.set(None);
        let result = self.builder.process_token(token, line);
        let depth = self
            .builder
            .sink
            .created
            .get()
            .map_or(0, |id| self.builder.sink.depth(id, self.max_depth));
        if self.builder.sink.nodes.borrow().len() >= self.max_nodes {
            self.full.set(true);
        }
        if let Some(name) = opened
            && depth >= self.max_depth
        {
            let end = Tag {
                kind: TagKind::EndTag,
                name,
                self_closing: false,
                attrs: Vec::new(),
                had_duplicate_attributes: false,
            };
            let _ = self.builder.process_token(Token::TagToken(end), line);
        }
        result
    }

    fn end(&self) {
        self.builder.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.builder
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

/// How much text the parser is given before the clock is looked at again.
const CHUNK: usize = 4 * 1024;

/// Parses a document. It never fails: what goes beyond the limits is left out.
pub(crate) fn parse(html: &str, limits: &Limits, stop: impl Fn() -> bool) -> Dom {
    let sink = Sink {
        nodes: RefCell::new(Vec::new()),
        names: RefCell::new(Vec::new()),
        templates: RefCell::new(HashMap::new()),
        owners: RefCell::new(HashMap::new()),
        created: Cell::new(None),
        max_depth: limits.dom_depth.max(8) as u32,
        max_attributes: limits.attributes,
        max_attribute_bytes: limits.attribute_bytes,
    };
    sink.push(Data::Document);
    let options = TreeBuilderOpts {
        // There is no JavaScript: what `<noscript>` holds is the page.
        scripting_enabled: false,
        ..TreeBuilderOpts::default()
    };
    let bounded = Bounded {
        builder: TreeBuilder::new(sink, options),
        max_depth: limits.dom_depth.max(8) as u32,
        max_nodes: limits.dom_nodes,
        full: Cell::new(false),
    };
    let tokenizer = Tokenizer::new(bounded, TokenizerOpts::default());
    let input = BufferQueue::default();
    let started = Instant::now();
    let mut rest = html;
    let mut cut = false;
    while !rest.is_empty() {
        if tokenizer.sink.full.get() || started.elapsed() > limits.parse_time || stop() {
            cut = true;
            break;
        }
        let mut end = CHUNK.min(rest.len());
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        input.push_back(StrTendril::from_slice(&rest[..end]));
        rest = &rest[end..];
        while !matches!(tokenizer.feed(&input), TokenizerResult::Done) {}
    }
    tokenizer.end();
    let full = tokenizer.sink.full.get();
    let sink = tokenizer.sink.builder.sink;
    let mut nodes = sink.nodes.into_inner();
    limit_depth(&mut nodes, limits.dom_depth.max(8) as u32);
    normalize(&mut nodes);
    Dom {
        owners: sink.owners.into_inner(),
        nodes,
        truncated: cut || full,
    }
}

/// Gives each node of the document its depth, and moves what is deeper than `most` up to that depth,
/// keeping the order of the document. Everything that walks the tree may then recurse: the parser moves
/// whole branches around when tags are badly nested, so the depth cannot be kept while it builds.
fn limit_depth(nodes: &mut [Node], most: u32) {
    // Each node with the one it goes under; the next in document order is on top.
    let mut waiting = Vec::new();
    let take_children = |nodes: &mut [Node], of: NodeId, under: NodeId, waiting: &mut Vec<_>| {
        let mut child = nodes[of as usize].last;
        (nodes[of as usize].first, nodes[of as usize].last) = (None, None);
        while let Some(c) = child {
            waiting.push((c, under));
            child = nodes[c as usize].prev;
        }
    };
    take_children(nodes, ROOT, ROOT, &mut waiting);
    while let Some((node, parent)) = waiting.pop() {
        let depth = nodes[parent as usize].depth + 1;
        let prev = nodes[parent as usize].last.replace(node);
        match prev {
            Some(p) => nodes[p as usize].next = Some(node),
            None => nodes[parent as usize].first = Some(node),
        }
        let n = &mut nodes[node as usize];
        (n.parent, n.prev, n.next, n.depth) = (Some(parent), prev, None, depth);
        // What a node at the limit holds goes after it instead.
        let under = if depth >= most { parent } else { node };
        take_children(nodes, node, under, &mut waiting);
    }
}

/// Composes accented letters written as letter and mark: a cell holds one character, and the mark
/// would be lost.
fn normalize(nodes: &mut [Node]) {
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    let compose = |text: &mut String| {
        if !text.is_ascii() && !nfc.is_normalized(text) {
            *text = nfc.normalize(text).into_owned();
        }
    };
    for node in nodes {
        match &mut node.data {
            Data::Text(text) => compose(text),
            Data::Element(e) => {
                for (name, value) in &mut e.attrs {
                    if matches!(&**name, "alt" | "title" | "value" | "placeholder" | "label") {
                        compose(value);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dom(html: &str) -> Dom {
        parse(html, &Limits::default(), || false)
    }

    #[test]
    fn a_document_is_a_tree() {
        let dom =
            dom("<title>T</title><p class='a b'>one <b>two</b></p><template><p>no</p></template>");
        let p = dom.find("p").unwrap();
        assert!(dom.element(p).unwrap().has_class("b"));
        assert_eq!(dom.text(p, 100), "one two");
        assert_eq!(dom.text(dom.find("title").unwrap(), 100), "T");
        // What is in a template is not part of the page.
        assert_eq!(
            dom.descendants(ROOT).filter(|&n| dom.tag(n) == "p").count(),
            1
        );
        assert!(!dom.truncated);
    }

    #[test]
    fn noscript_is_read_and_accents_are_composed() {
        let dom = dom("<noscript><p>e\u{301}</p></noscript><img alt='n\u{303}'>");
        assert_eq!(dom.text(dom.find("p").unwrap(), 100), "\u{e9}");
        assert_eq!(dom.attr(dom.find("img").unwrap(), "alt"), Some("\u{f1}"));
    }

    #[test]
    fn deep_wide_and_long_documents_are_bounded() {
        let limits = Limits {
            dom_nodes: 5000,
            dom_depth: 32,
            attributes: 4,
            attribute_bytes: 10,
            ..Limits::default()
        };
        for tag in ["div", "span", "b", "a", "table><tr><td", "ul><li", "font"] {
            let html = format!("<{tag}>x").repeat(20_000);
            let dom = parse(&html, &limits, || false);
            assert!(dom.len() <= 5200, "{tag}: {}", dom.len());
            let deepest = dom.descendants(ROOT).map(|n| dom.node(n).depth).max();
            assert!(deepest <= Some(32), "{tag}: {deepest:?}");
            assert!(dom.truncated, "{tag}");
        }
        let dom = parse(
            "<p a=1 b=2 c=3 d=4 e=5 f='\u{f1}\u{f1}\u{f1}\u{f1}\u{f1}\u{f1}'>",
            &limits,
            || false,
        );
        let p = dom.element(dom.find("p").unwrap()).unwrap();
        assert_eq!(p.attrs.len(), 4);
        let long = parse("<p title='0123456789abc'>", &limits, || false);
        assert_eq!(
            long.attr(long.find("p").unwrap(), "title"),
            Some("0123456789")
        );
    }

    /// The real depth of the deepest node, counting its ancestors.
    fn deepest(dom: &Dom) -> usize {
        dom.descendants(ROOT)
            .map(|n| std::iter::successors(dom.node(n).parent, |&up| dom.node(up).parent).count())
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn badly_nested_tags_cannot_deepen_the_tree() {
        let limits = Limits {
            dom_depth: 32,
            ..Limits::default()
        };
        // Each makes the parser move whole branches to deeper places.
        for soup in [
            "<font><i><em><font><dd></i></a></dd><em></button></a></i><font><i>",
            "<em><font><dd></i></a></dd><em></button></a></i><font><i>",
            "<a><b><div></a></b><i><p></i>",
        ] {
            let html = soup.repeat(2000);
            let dom = parse(&html, &limits, || false);
            assert!(deepest(&dom) <= 32, "{soup}: {}", deepest(&dom));
            let stored = dom.descendants(ROOT).map(|n| dom.node(n).depth).max();
            assert_eq!(stored, Some(deepest(&dom) as u32), "{soup}");
        }
    }

    #[test]
    fn flattening_keeps_the_order_of_the_document() {
        let limits = Limits {
            dom_depth: 8,
            ..Limits::default()
        };
        let html = "<div>a<div>b<div>c<div>d<div>e<div>f<div>g<div>h<div>i<div>j</div>k</div>l\
                    </div>m</div>n</div>o</div>p</div>q</div>r</div>s</div>t</div>u";
        let dom = parse(html, &limits, || false);
        assert_eq!(dom.text(ROOT, 100), "abcdefghijklmnopqrstu");
        assert!(deepest(&dom) <= 8, "{}", deepest(&dom));
    }

    #[test]
    fn many_formatting_elements_stay_bounded_in_time() {
        let html: String = (0..20_000)
            .map(|i| format!("<p><b id={i}><i class=c{i}>x</p>"))
            .collect();
        let started = Instant::now();
        let dom = parse(&html, &Limits::default(), || false);
        assert!(dom.len() <= 201_000);
        assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
    }
}
