//! Finding the text a page is about, apart from what surrounds it.

use crate::dom::{Dom, NodeId, ROOT};

/// Less text than this is not the main part of anything.
const ENOUGH: usize = 200;
/// How much text is counted of one element.
const COUNTED: usize = 100_000;

fn length(dom: &Dom, node: NodeId) -> usize {
    dom.text(node, COUNTED).trim().len()
}

/// The element with the main text: the longest `article`, else `main`, else the one whose paragraphs
/// hold the most.
pub(crate) fn main_part(dom: &Dom) -> Option<NodeId> {
    let elements = || dom.descendants(ROOT).filter(|&n| dom.element(n).is_some());
    let main = || {
        elements()
            .find(|&n| dom.tag(n) == "main" || dom.attr(n, "role") == Some("main"))
            .filter(|&n| length(dom, n) >= ENOUGH)
    };
    // A front page is a list of articles: then none of them is the whole of it.
    let articles: Vec<NodeId> = elements()
        .filter(|&n| dom.tag(n) == "article")
        .take(50)
        .collect();
    let article = match articles.as_slice() {
        &[only] => Some(only).filter(|&n| length(dom, n) >= ENOUGH),
        _ => None,
    };
    article.or_else(main).or_else(|| {
        // The paragraphs each element holds directly.
        let mut held = std::collections::HashMap::new();
        for p in elements().filter(|&n| dom.tag(n) == "p") {
            if let Some(parent) = dom.node(p).parent {
                *held.entry(parent).or_insert(0) += length(dom, p);
            }
        }
        held.into_iter()
            .filter(|&(_, text)| text >= ENOUGH)
            .max_by_key(|&(node, text)| (text, std::cmp::Reverse(node)))
            .map(|(node, _)| node)
    })
}

/// The title of the page, if the main part does not hold it.
pub(crate) fn heading(dom: &Dom, main: NodeId) -> Option<NodeId> {
    if dom.descendants(main).any(|n| dom.tag(n) == "h1") {
        return None;
    }
    dom.find("h1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;

    #[test]
    fn the_main_text_is_found() {
        let read = |html: &str| {
            let dom = crate::dom::parse(html, &Limits::default(), || false);
            let main = main_part(&dom);
            main.map(|n| dom.attr(n, "id").unwrap_or("").to_string())
        };
        let text = "word ".repeat(60);
        assert_eq!(
            read(&format!(
                "<nav><a>x</a></nav><article id=a><p>{text}</article>"
            )),
            Some("a".into())
        );
        assert_eq!(
            read(&format!(
                "<main id=m><article><p>{text}</article><article><p>{text}</article></main>"
            )),
            Some("m".into())
        );
        assert_eq!(
            read(&format!(
                "<div id=menu><p>short</div><div id=body><p>{text}<p>{text}</div>"
            )),
            Some("body".into())
        );
        assert_eq!(read("<p>hardly anything"), None);
    }
}
