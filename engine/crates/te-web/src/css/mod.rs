//! Style sheets: the rules, the conditions of `@media`, `@supports` and `@import`, and blocks of
//! declarations.

mod selector;
mod values;

use std::sync::Arc;

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
};

pub(crate) use selector::{Generated, Matcher, Selector, name_hash};
pub(crate) use values::{
    Align, CssColor, Display, Float, Justify, Len, ListStyle, Position, Prop, Track, Tracks,
    Transform, Val, WhiteSpace, color, declare, parts,
};

/// Deepest nesting of conditional rules.
const MAX_DEPTH: usize = 8;
/// Most declarations of one rule.
const MAX_DECLARATIONS: usize = 1000;

#[derive(Debug, Clone)]
pub(crate) enum What {
    Set(Prop, Val),
    /// A custom property, `--name`. Shared, as every element it reaches refers to it.
    Custom(Arc<str>, Arc<str>),
    /// A value that uses `var()`: it can only be read once the variables are known.
    WithVar(String, String),
}

#[derive(Debug, Clone)]
pub(crate) struct Declaration {
    pub(crate) important: bool,
    pub(crate) what: What,
}

/// One condition of a media query.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Feature {
    MinWidth(f32),
    MaxWidth(f32),
    /// `prefers-color-scheme`: dark or light.
    Dark(bool),
    /// Something that is never true here.
    Never,
}

#[derive(Debug, Clone, Default)]
struct Query {
    negated: bool,
    features: Vec<Feature>,
}

/// A media query list: true when any of its queries is.
#[derive(Debug, Clone, Default)]
pub(crate) struct Media {
    queries: Vec<Query>,
}

/// What a media query is asked about.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Screen {
    /// Width in CSS pixels.
    pub(crate) width: f32,
    pub(crate) dark: bool,
}

impl Media {
    pub(crate) fn matches(&self, screen: Screen) -> bool {
        self.queries.is_empty()
            || self.queries.iter().any(|q| {
                let all = q.features.iter().all(|&f| match f {
                    Feature::MinWidth(w) => screen.width >= w,
                    Feature::MaxWidth(w) => screen.width <= w,
                    Feature::Dark(dark) => screen.dark == dark,
                    Feature::Never => false,
                });
                all != q.negated
            })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Rule {
    pub(crate) selector: Selector,
    pub(crate) declarations: Arc<[Declaration]>,
    /// Every one of these must match.
    pub(crate) media: Vec<Arc<Media>>,
}

#[derive(Debug, Clone)]
pub(crate) struct Import {
    pub(crate) url: String,
    pub(crate) media: Arc<Media>,
}

fn media_feature(parser: &mut Parser) -> Feature {
    let Ok(name) = parser.expect_ident().map(|n| n.to_ascii_lowercase()) else {
        return Feature::Never;
    };
    if parser.expect_colon().is_err() {
        return Feature::Never;
    }
    let pixels = |parser: &mut Parser| match parser.next() {
        Ok(Token::Dimension { value, unit, .. }) => match &*unit.to_ascii_lowercase() {
            "px" => Some(*value),
            "em" | "rem" => Some(*value * 16.0),
            _ => None,
        },
        Ok(Token::Number { value: 0.0, .. }) => Some(0.0),
        _ => None,
    };
    match name.as_str() {
        "min-width" | "min-device-width" => pixels(parser).map(Feature::MinWidth),
        "max-width" | "max-device-width" => pixels(parser).map(Feature::MaxWidth),
        "prefers-color-scheme" => parser
            .expect_ident()
            .ok()
            .map(|v| Feature::Dark(v.eq_ignore_ascii_case("dark"))),
        _ => None,
    }
    .unwrap_or(Feature::Never)
}

fn media_query(parser: &mut Parser) -> Query {
    let mut query = Query::default();
    while let Ok(token) = parser.next().cloned() {
        match token {
            Token::Ident(word) => match &*word.to_ascii_lowercase() {
                "not" => query.negated = true,
                "only" | "and" | "screen" | "all" => {}
                _ => query.features.push(Feature::Never),
            },
            Token::ParenthesisBlock => {
                let feature = parser
                    .parse_nested_block(|p| Ok::<_, ParseError<()>>(media_feature(p)))
                    .unwrap_or(Feature::Never);
                query.features.push(feature);
            }
            _ => query.features.push(Feature::Never),
        }
    }
    query
}

fn media_list(parser: &mut Parser) -> Media {
    let queries = parser
        .parse_comma_separated(|p| Ok::<_, ParseError<()>>(media_query(p)))
        .unwrap_or_default();
    Media { queries }
}

/// The condition of a `media` attribute.
pub(crate) fn parse_media(text: &str) -> Media {
    if text.trim().is_empty() {
        return Media::default();
    }
    media_list(&mut Parser::new(text))
}

/// Whether an `@supports` condition holds: a declaration holds when this browser reads it.
fn supports(parser: &mut Parser, depth: usize) -> bool {
    let mut result = None;
    let mut any = false;
    let mut negate = false;
    while let Ok(token) = parser.next().cloned() {
        match token {
            Token::Ident(word) if word.eq_ignore_ascii_case("not") => negate = true,
            Token::Ident(word) if word.eq_ignore_ascii_case("or") => any = true,
            Token::Ident(word) if word.eq_ignore_ascii_case("and") => {}
            Token::ParenthesisBlock => {
                let inner = parser
                    .parse_nested_block(|p| {
                        let start = p.state();
                        if depth < MAX_DEPTH
                            && let Ok(name) = p.expect_ident().map(|n| n.to_string())
                            && p.expect_colon().is_ok()
                        {
                            let value = raw_value(p);
                            let mut out = Vec::new();
                            declare(&name.to_ascii_lowercase(), &value, &mut out);
                            return Ok::<_, ParseError<()>>(
                                name.starts_with("--") || !out.is_empty(),
                            );
                        }
                        p.reset(&start);
                        Ok(depth < MAX_DEPTH && supports(p, depth + 1))
                    })
                    .unwrap_or(false);
                let inner = inner != negate;
                negate = false;
                result = Some(match result {
                    None => inner,
                    Some(previous) if any => previous || inner,
                    Some(previous) => previous && inner,
                });
            }
            // `selector()` and the rest: not claimed.
            _ => return false,
        }
    }
    result.unwrap_or(false)
}

/// The rest of the input as written.
fn raw_value(parser: &mut Parser) -> String {
    let start = parser.position();
    while parser.next_including_whitespace().is_ok() {}
    parser.slice_from(start).to_string()
}

fn declaration(name: &str, raw: &str, out: &mut Vec<Declaration>) {
    let mut value = raw.trim();
    let mut important = false;
    if let Some(bang) = value.rfind('!')
        && value[bang + 1..].trim().eq_ignore_ascii_case("important")
    {
        important = true;
        value = value[..bang].trim_end();
    }
    if value.len() > values::MAX_VALUE || out.len() >= MAX_DECLARATIONS {
        return;
    }
    let mut add = |what| out.push(Declaration { important, what });
    if name.starts_with("--") {
        add(What::Custom(name.into(), value.into()));
        return;
    }
    let name = name.to_ascii_lowercase();
    if value.to_ascii_lowercase().contains("var(") {
        add(What::WithVar(name, value.to_string()));
        return;
    }
    let mut set = Vec::new();
    declare(&name, value, &mut set);
    for (prop, val) in set {
        add(What::Set(prop, val));
    }
}

struct Block<'a> {
    out: &'a mut Vec<Declaration>,
}

impl<'i> DeclarationParser<'i> for Block<'_> {
    type Declaration = ();
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _start: &ParserState,
    ) -> Result<(), ParseError<()>> {
        let value = raw_value(input);
        declaration(&name, &value, self.out);
        Ok(())
    }
}

impl<'i> AtRuleParser<'i> for Block<'_> {
    type Prelude = ();
    type AtRule = ();
    type Error = ();
}

impl<'i> QualifiedRuleParser<'i> for Block<'_> {
    type Prelude = ();
    type QualifiedRule = ();
    type Error = ();
}

impl<'i> RuleBodyItemParser<'i, (), ()> for Block<'_> {
    fn parse_declarations(&self) -> bool {
        true
    }

    // Nested rules are not read.
    fn parse_qualified(&self) -> bool {
        false
    }
}

fn block(input: &mut Parser) -> Vec<Declaration> {
    let mut out = Vec::new();
    let mut parser = Block { out: &mut out };
    for _ in RuleBodyParser::new(input, &mut parser) {}
    out
}

/// The declarations of a `style` attribute.
pub(crate) fn parse_inline(text: &str) -> Vec<Declaration> {
    block(&mut Parser::new(text))
}

/// The rules of the sheets of a page, in the order they apply.
#[derive(Debug, Default)]
pub(crate) struct Rules {
    pub(crate) rules: Vec<Rule>,
    /// Most rules kept.
    pub(crate) limit: usize,
}

struct Top<'a> {
    rules: &'a mut Rules,
    imports: &'a mut Vec<Import>,
    media: Vec<Arc<Media>>,
    depth: usize,
}

enum AtPrelude {
    Media(Media),
    Supports(bool),
    Layer,
    Import(Import),
}

impl<'i> QualifiedRuleParser<'i> for Top<'_> {
    type Prelude = Vec<Selector>;
    type QualifiedRule = ();
    type Error = ();

    fn parse_prelude(&mut self, input: &mut Parser<'i>) -> Result<Vec<Selector>, ParseError<()>> {
        selector::parse_list(input)
    }

    fn parse_block(
        &mut self,
        selectors: Vec<Selector>,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<(), ParseError<()>> {
        let declarations: Arc<[Declaration]> = block(input).into();
        if declarations.is_empty() {
            return Ok(());
        }
        for selector in selectors {
            if self.rules.rules.len() >= self.rules.limit {
                break;
            }
            self.rules.rules.push(Rule {
                selector,
                declarations: declarations.clone(),
                media: self.media.clone(),
            });
        }
        Ok(())
    }
}

impl<'i> AtRuleParser<'i> for Top<'_> {
    type Prelude = AtPrelude;
    type AtRule = ();
    type Error = ();

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> Result<AtPrelude, ParseError<()>> {
        match &*name.to_ascii_lowercase() {
            "media" => Ok(AtPrelude::Media(media_list(input))),
            "supports" => Ok(AtPrelude::Supports(supports(input, 0))),
            "layer" => {
                while input.next().is_ok() {}
                Ok(AtPrelude::Layer)
            }
            "import" => {
                let url = input.expect_url_or_string()?.to_string();
                let mut media = Media::default();
                // `layer` and `supports()` may come before the media query.
                let state = input.state();
                if input.expect_ident_matching("layer").is_err() {
                    input.reset(&state);
                }
                if !input.is_exhausted() {
                    media = media_list(input);
                }
                Ok(AtPrelude::Import(Import {
                    url,
                    media: Arc::new(media),
                }))
            }
            _ => Err(ParseError::custom(())),
        }
    }

    fn rule_without_block(&mut self, prelude: AtPrelude, _start: &ParserState) -> Result<(), ()> {
        match prelude {
            AtPrelude::Import(import) => {
                // Only before the first rule.
                if self.depth == 0 && self.rules.rules.is_empty() && self.imports.len() < 64 {
                    self.imports.push(import);
                }
                Ok(())
            }
            AtPrelude::Layer => Ok(()),
            _ => Err(()),
        }
    }

    fn parse_block(
        &mut self,
        prelude: AtPrelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<(), ParseError<()>> {
        if self.depth >= MAX_DEPTH {
            return Ok(());
        }
        let added = match prelude {
            AtPrelude::Media(media) => Some(Arc::new(media)),
            AtPrelude::Supports(true) | AtPrelude::Layer => None,
            AtPrelude::Supports(false) | AtPrelude::Import(_) => return Ok(()),
        };
        let mut media = self.media.clone();
        media.extend(added);
        let mut inner = Top {
            rules: self.rules,
            imports: self.imports,
            media,
            depth: self.depth + 1,
        };
        for _ in StyleSheetParser::new(input, &mut inner) {}
        Ok(())
    }
}

/// Reads a sheet, adding its rules to `rules`; `media` is the condition it was included under. Returns
/// what it imports.
pub(crate) fn parse_sheet(css: &str, media: &[Arc<Media>], rules: &mut Rules) -> Vec<Import> {
    let mut imports = Vec::new();
    let mut parser = Parser::new(css);
    let mut top = Top {
        rules,
        imports: &mut imports,
        media: media.to_vec(),
        depth: 0,
    };
    for _ in StyleSheetParser::new(&mut parser, &mut top) {}
    imports
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(css: &str) -> Rules {
        let mut rules = Rules {
            rules: Vec::new(),
            limit: 100,
        };
        parse_sheet(css, &[], &mut rules);
        rules
    }

    #[test]
    fn rules_and_conditions() {
        let sheet = rules(
            "@charset 'utf-8'; a { color: red; --x: 1 2 !important }\n\
             ??? { color: red } b:has(x) { color: red }\n\
             @media screen and (max-width: 600px) { c, d { margin: 0 } }\n\
             @media print { e { color: red } }\n\
             @supports (display: grid) { f { color: red } }\n\
             @supports not (display: grid) { g { color: red } }\n\
             @font-face { font-family: x } @keyframes k { from { color: red } }\n\
             h { color: var(--c, blue) !important }",
        );
        let screen = |width| Screen { width, dark: false };
        let active = |width: f32| -> Vec<String> {
            sheet
                .rules
                .iter()
                .filter(|r| r.media.iter().all(|m| m.matches(screen(width))))
                .map(|r| r.selector.compounds[0].tag.clone().unwrap())
                .collect()
        };
        assert_eq!(active(1000.0), ["a", "f", "h"]);
        assert_eq!(active(500.0), ["a", "c", "d", "f", "h"]);
        let a = &sheet.rules[0].declarations;
        assert_eq!(a.len(), 2);
        assert!(matches!(&a[1].what, What::Custom(n, v) if &**n == "--x" && &**v == "1 2"));
        assert!(a[1].important && !a[0].important);
        let h = &sheet.rules.last().unwrap().declarations[0];
        assert!(h.important);
        assert!(matches!(&h.what, What::WithVar(n, v) if n == "color" && v == "var(--c, blue)"));
    }

    #[test]
    fn media_and_imports() {
        let dark = parse_media("(prefers-color-scheme: dark)");
        assert!(!dark.matches(Screen {
            width: 100.0,
            dark: false
        }));
        assert!(dark.matches(Screen {
            width: 100.0,
            dark: true
        }));
        assert!(parse_media("not print").matches(Screen {
            width: 1.0,
            dark: false
        }));
        assert!(parse_media("print, screen").matches(Screen {
            width: 1.0,
            dark: false
        }));
        assert!(!parse_media("(orientation: portrait)").matches(Screen {
            width: 1.0,
            dark: false
        }));
        let mut sheet = Rules {
            rules: Vec::new(),
            limit: 2,
        };
        let imports = parse_sheet(
            "@import 'a.css'; @import url(b.css) screen; p{color:red} @import 'late.css'; q{color:red} r{color:red}",
            &[],
            &mut sheet,
        );
        let urls: Vec<&str> = imports.iter().map(|i| i.url.as_str()).collect();
        assert_eq!(urls, ["a.css", "b.css"]);
        assert_eq!(sheet.rules.len(), 2);
    }

    #[test]
    fn nesting_is_bounded() {
        let css = format!(
            "{}a{{color:red}}{}",
            "@media all{".repeat(10_000),
            "}".repeat(10_000)
        );
        assert!(rules(&css).rules.is_empty());
        let supports = format!(
            "@supports {}color:red{} {{a{{color:red}}}}",
            "(".repeat(10_000),
            ")".repeat(10_000)
        );
        rules(&supports);
    }
}
