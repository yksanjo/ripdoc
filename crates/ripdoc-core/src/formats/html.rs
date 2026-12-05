//! HTML extraction.
//!
//! Walks the DOM in document order, emitting headings, paragraphs, list
//! items, code blocks and tables. Boilerplate that rarely helps retrieval
//! (scripts, styles, navigation, footers, forms, hidden elements) is skipped.

use ego_tree::NodeRef;
use scraper::{ElementRef, Html, Node, Selector};

use crate::{normalize_ws, Block, BlockKind, Result};

const SKIP: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "nav", "footer", "iframe", "form", "button",
    "select", "head", "canvas", "object", "embed",
];
const PARAGRAPH: &[&str] = &[
    "p",
    "blockquote",
    "dt",
    "dd",
    "figcaption",
    "caption",
    "address",
    "summary",
];

pub fn extract(html: &str) -> Result<(Vec<Block>, Option<u32>)> {
    let doc = Html::parse_document(html);
    let mut blocks = Vec::new();
    let mut loose = String::new();
    walk(doc.tree.root(), &mut blocks, &mut loose);
    flush(&mut loose, &mut blocks);
    Ok((blocks, None))
}

/// ARIA landmark roles that mark site chrome rather than content.
const CHROME_ROLES: &[&str] = &["banner", "navigation", "contentinfo", "search"];

/// Class name fragments for screen-reader-only text and skip links.
const CHROME_CLASSES: &[&str] = &[
    "sr-only",
    "visually-hidden",
    "visuallyhidden",
    "screen-reader-text",
    "skip-link",
    "skip-to-content",
];

/// Hidden elements and page chrome: site headers, navigation, skip links.
fn is_hidden(el: &scraper::node::Element) -> bool {
    el.attr("hidden").is_some()
        || el.attr("aria-hidden") == Some("true")
        || el
            .attr("style")
            .map(|s| s.replace(' ', "").contains("display:none"))
            .unwrap_or(false)
        || el
            .attr("role")
            .is_some_and(|r| CHROME_ROLES.contains(&r.trim()))
        || el.attr("class").is_some_and(|c| {
            let c = c.to_ascii_lowercase();
            CHROME_CLASSES.iter().any(|k| c.contains(k))
        })
}

fn flush(loose: &mut String, blocks: &mut Vec<Block>) {
    let text = normalize_ws(loose);
    if !text.is_empty() {
        blocks.push(Block::new(BlockKind::Paragraph, text));
    }
    loose.clear();
}

fn walk(node: NodeRef<Node>, blocks: &mut Vec<Block>, loose: &mut String) {
    match node.value() {
        Node::Text(t) => loose.push_str(t),
        Node::Element(el) => {
            let name = el.name();
            if SKIP.contains(&name) || is_hidden(el) {
                return;
            }
            match name {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    flush(loose, blocks);
                    let level = name[1..].parse().unwrap_or(1);
                    push(blocks, BlockKind::Heading { level }, text_of(node));
                }
                n if PARAGRAPH.contains(&n) => {
                    flush(loose, blocks);
                    push(blocks, BlockKind::Paragraph, text_of(node));
                }
                "li" => {
                    flush(loose, blocks);
                    // Text belonging to this item, then any nested lists as
                    // their own items.
                    let mut own = String::new();
                    let mut nested = Vec::new();
                    for child in node.children() {
                        match child.value() {
                            Node::Element(e) if matches!(e.name(), "ul" | "ol") => {
                                nested.push(child)
                            }
                            _ => collect_text(child, &mut own),
                        }
                    }
                    push(blocks, BlockKind::ListItem, normalize_ws(&own));
                    for list in nested {
                        walk(list, blocks, loose);
                    }
                }
                "pre" => {
                    flush(loose, blocks);
                    let mut raw = String::new();
                    collect_text(node, &mut raw);
                    let code = raw.trim_matches('\n').to_string();
                    if !code.trim().is_empty() {
                        blocks.push(Block::new(BlockKind::Code, code));
                    }
                }
                "table" => {
                    flush(loose, blocks);
                    if let Some(table) = ElementRef::wrap(node) {
                        let rows = table_rows(table);
                        if !rows.is_empty() {
                            blocks.push(Block::new(BlockKind::Table, rows.join("\n")));
                        }
                    }
                }
                "br" => loose.push('\n'),
                "div" | "section" | "article" | "main" | "body" | "html" | "header" | "aside"
                | "ul" | "ol" | "dl" | "figure" | "details" | "fieldset" | "hr" => {
                    flush(loose, blocks);
                    for child in node.children() {
                        walk(child, blocks, loose);
                    }
                    flush(loose, blocks);
                }
                _ => {
                    for child in node.children() {
                        walk(child, blocks, loose);
                    }
                }
            }
        }
        _ => {
            for child in node.children() {
                walk(child, blocks, loose);
            }
        }
    }
}

fn push(blocks: &mut Vec<Block>, kind: BlockKind, text: String) {
    if !text.is_empty() {
        blocks.push(Block::new(kind, text));
    }
}

fn collect_text(node: NodeRef<Node>, out: &mut String) {
    match node.value() {
        Node::Text(t) => out.push_str(t),
        Node::Element(el) => {
            if SKIP.contains(&el.name()) || is_hidden(el) {
                return;
            }
            if el.name() == "br" {
                out.push('\n');
            }
            for child in node.children() {
                collect_text(child, out);
            }
        }
        _ => {}
    }
}

fn text_of(node: NodeRef<Node>) -> String {
    let mut out = String::new();
    collect_text(node, &mut out);
    normalize_ws(&out)
}

fn table_rows(table: ElementRef) -> Vec<String> {
    let tr = Selector::parse("tr").expect("valid selector");
    let mut rows = Vec::new();
    for row in table.select(&tr) {
        let cells: Vec<String> = row
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|c| matches!(c.value().name(), "td" | "th"))
            .map(|c| text_of(*c))
            .collect();
        if cells.iter().any(|c| !c.is_empty()) {
            rows.push(cells.join(" | "));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_site_chrome_but_keeps_article_headers() {
        let html = r##"<html><body>
            <a href="#start" class="js-skip-to-content">Skip to content</a>
            <header role="banner"><h2 class="visuallyHidden_x">Navigation Menu</h2><a>Sign in</a></header>
            <div role="search">Search or jump to</div>
            <main id="start">
              <article><header><h1>Advisory</h1></header><p>Patched in 0.5.15.</p></article>
              <span class="sr-only">(opens in a new tab)</span>
            </main>
            <div role="contentinfo">Terms Privacy</div>
        </body></html>"##;
        let (blocks, _) = extract(html).unwrap();
        let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, vec!["Advisory", "Patched in 0.5.15."]);
    }

    #[test]
    fn extracts_structure_and_skips_boilerplate() {
        let html = r#"<html><head><title>T</title><style>p{}</style></head><body>
            <nav><a href="/">Home</a></nav>
            <h1>Guide</h1>
            <p>Hello <b>world</b>,
               friend.</p>
            <ul><li>one</li><li>two<ul><li>two-a</li></ul></li></ul>
            <pre><code>fn main() {
    println!("hi");
}</code></pre>
            <table><tr><th>k</th><th>v</th></tr><tr><td>a</td><td>1</td></tr></table>
            <div>Loose text <span>inside div</span></div>
            <p hidden>secret</p>
            <script>alert(1)</script>
            <footer>Copyright</footer>
        </body></html>"#;
        let (blocks, _) = extract(html).unwrap();
        let summary: Vec<(String, String)> = blocks
            .iter()
            .map(|b| (format!("{:?}", b.kind), b.text.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("Heading { level: 1 }".into(), "Guide".into()),
                ("Paragraph".into(), "Hello world, friend.".into()),
                ("ListItem".into(), "one".into()),
                ("ListItem".into(), "two".into()),
                ("ListItem".into(), "two-a".into()),
                (
                    "Code".into(),
                    "fn main() {\n    println!(\"hi\");\n}".into()
                ),
                ("Table".into(), "k | v\na | 1".into()),
                ("Paragraph".into(), "Loose text inside div".into()),
            ]
        );
    }
}
