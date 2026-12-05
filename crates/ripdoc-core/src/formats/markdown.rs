//! Markdown extraction (CommonMark-ish, line based, no dependencies).
//!
//! Handles ATX and setext headings, fenced code, lists, block quotes, pipe
//! tables and YAML front matter. Links and images are reduced to their text
//! so URLs don't eat into the token budget.

use crate::{normalize_ws, Block, BlockKind};

pub fn extract(src: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut list_item: Option<String> = None;
    let mut table: Vec<String> = Vec::new();

    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;

    // YAML front matter.
    if lines.first().map(|l| l.trim() == "---").unwrap_or(false) {
        if let Some(end) = lines
            .iter()
            .skip(1)
            .position(|l| matches!(l.trim(), "---" | "..."))
        {
            i = end + 2;
        }
    }

    macro_rules! flush_all {
        () => {
            flush_para(&mut para, &mut blocks);
            if let Some(item) = list_item.take() {
                push(&mut blocks, BlockKind::ListItem, &item);
            }
            if !table.is_empty() {
                blocks.push(Block::new(BlockKind::Table, table.join("\n")));
                table.clear();
            }
        };
    }

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Fenced code block.
        if let Some(fence) = fence_marker(trimmed) {
            flush_all!();
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            let body = code.join("\n");
            if !body.trim().is_empty() {
                blocks.push(Block::new(BlockKind::Code, body));
            }
            i += 1;
            continue;
        }

        if trimmed.is_empty() {
            flush_all!();
            i += 1;
            continue;
        }

        if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            i += 1;
            continue;
        }

        // ATX heading.
        if let Some((level, text)) = atx_heading(trimmed) {
            flush_all!();
            push(&mut blocks, BlockKind::Heading { level }, &text);
            i += 1;
            continue;
        }

        // Setext heading: a single paragraph line underlined with === or ---.
        if para.len() == 1 && list_item.is_none() && is_underline(trimmed) {
            let level = if trimmed.starts_with('=') { 1 } else { 2 };
            let text = para.pop().unwrap_or_default();
            push(&mut blocks, BlockKind::Heading { level }, &text);
            i += 1;
            continue;
        }

        // Thematic break.
        if is_rule(trimmed) {
            flush_all!();
            i += 1;
            continue;
        }

        // Pipe table.
        if trimmed.starts_with('|') {
            flush_para(&mut para, &mut blocks);
            if let Some(item) = list_item.take() {
                push(&mut blocks, BlockKind::ListItem, &item);
            }
            if !is_table_separator(trimmed) {
                let cells: Vec<String> = trimmed
                    .trim_matches('|')
                    .split('|')
                    .map(|c| inline(c.trim()))
                    .collect();
                table.push(cells.join(" | "));
            }
            i += 1;
            continue;
        } else if !table.is_empty() {
            blocks.push(Block::new(BlockKind::Table, table.join("\n")));
            table.clear();
        }

        // List items (with indented continuation lines).
        if let Some(rest) = list_marker(trimmed) {
            flush_para(&mut para, &mut blocks);
            if let Some(item) = list_item.take() {
                push(&mut blocks, BlockKind::ListItem, &item);
            }
            list_item = Some(rest.to_string());
            i += 1;
            continue;
        }
        if let Some(item) = list_item.as_mut() {
            if line.starts_with(' ') || line.starts_with('\t') {
                item.push(' ');
                item.push_str(trimmed);
                i += 1;
                continue;
            }
            let done = list_item.take().unwrap_or_default();
            push(&mut blocks, BlockKind::ListItem, &done);
        }

        // Block quote lines join into a paragraph.
        let text = trimmed.trim_start_matches('>').trim_start();
        para.push(text.to_string());
        i += 1;
    }
    flush_all!();
    blocks
}

fn push(blocks: &mut Vec<Block>, kind: BlockKind, text: &str) {
    let text = normalize_ws(&inline(text));
    if !text.is_empty() {
        blocks.push(Block::new(kind, text));
    }
}

fn flush_para(para: &mut Vec<String>, blocks: &mut Vec<Block>) {
    if !para.is_empty() {
        let joined = para.join(" ");
        push(blocks, BlockKind::Paragraph, &joined);
        para.clear();
    }
}

fn fence_marker(line: &str) -> Option<&'static str> {
    if line.starts_with("```") {
        Some("```")
    } else if line.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

fn atx_heading(line: &str) -> Option<(u8, String)> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim();
    Some((hashes as u8, text.to_string()))
}

fn is_underline(line: &str) -> bool {
    line.len() >= 2 && (line.chars().all(|c| c == '=') || line.chars().all(|c| c == '-'))
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn is_table_separator(line: &str) -> bool {
    line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn list_marker(line: &str) -> Option<&str> {
    for marker in ["- [ ] ", "- [x] ", "- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(rest);
        }
    }
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 9 {
        let rest = &line[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some(r);
        }
    }
    None
}

/// Reduce inline markup: `![alt](src)` -> alt, `[text](url)` -> text,
/// and strip `**` / `__` emphasis markers.
fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let image = chars[i] == '!' && chars.get(i + 1) == Some(&'[');
        if chars[i] == '[' || image {
            let start = if image { i + 2 } else { i + 1 };
            if let Some(close) = chars[start..]
                .iter()
                .position(|&c| c == ']')
                .map(|p| p + start)
            {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close + 2..]
                        .iter()
                        .position(|&c| c == ')')
                        .map(|p| p + close + 2)
                    {
                        out.extend(&chars[start..close]);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.replace("**", "").replace("__", "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(blocks: &[Block]) -> Vec<String> {
        blocks
            .iter()
            .map(|b| format!("{:?}: {}", b.kind, b.text))
            .collect()
    }

    #[test]
    fn full_document() {
        let md = "---\ntitle: x\n---\n# Title\n\nSome **bold** text with a [link](http://x.y).\nSecond line.\n\nSub\n---\n\n- a\n  continued\n- b\n\n```rust\nlet x = 1;\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n> quoted\n";
        let blocks = extract(md);
        assert_eq!(
            kinds(&blocks),
            vec![
                "Heading { level: 1 }: Title",
                "Paragraph: Some bold text with a link. Second line.",
                "Heading { level: 2 }: Sub",
                "ListItem: a continued",
                "ListItem: b",
                "Code: let x = 1;",
                "Table: A | B\n1 | 2",
                "Paragraph: quoted",
            ]
        );
    }

    #[test]
    fn hash_without_space_is_not_heading() {
        let blocks = extract("#hashtag text");
        assert_eq!(blocks[0].kind, BlockKind::Paragraph);
    }
}
