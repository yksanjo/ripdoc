pub mod docx;
pub mod html;
pub mod markdown;
pub mod pdf;
pub mod text;

use crate::{Block, BlockKind};

/// Join wrapped lines into one paragraph, repairing words hyphenated across
/// line breaks ("infor-\nmation" -> "information").
pub(crate) fn join_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if out.is_empty() {
            out.push_str(line);
            continue;
        }
        let starts_lower = line
            .chars()
            .next()
            .map(|c| c.is_lowercase())
            .unwrap_or(false);
        let prev_is_hyphenated = out.ends_with('-')
            && out[..out.len() - 1]
                .chars()
                .last()
                .map(|c| c.is_alphabetic())
                .unwrap_or(false);
        if prev_is_hyphenated && starts_lower {
            out.pop();
            out.push_str(line);
        } else {
            out.push(' ');
            out.push_str(line);
        }
    }
    crate::normalize_ws(&out)
}

/// Split plain text into blocks on blank lines, recognising simple bullet and
/// numbered list items.
pub(crate) fn paragraphs(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let flush = |current: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if current.is_empty() {
            return;
        }
        let joined = join_lines(current.drain(..));
        if !joined.is_empty() {
            let kind = if is_list_item(&joined) {
                BlockKind::ListItem
            } else {
                BlockKind::Paragraph
            };
            blocks.push(Block::new(kind, joined));
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut current, &mut blocks);
        } else {
            // A new bullet starts a new block even without a blank line.
            if is_list_item(trimmed) && !current.is_empty() {
                flush(&mut current, &mut blocks);
            }
            current.push(trimmed);
        }
    }
    flush(&mut current, &mut blocks);
    blocks
}

pub(crate) fn is_list_item(line: &str) -> bool {
    let line = line.trim_start();
    if let Some(rest) = line.strip_prefix(['-', '*', '•', '◦', '▪', '–']) {
        return rest.starts_with(' ');
    }
    let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && digits.len() <= 3 {
        let rest = &line[digits.len()..];
        return rest.starts_with(". ") || rest.starts_with(") ");
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_hyphenated_words() {
        assert_eq!(
            join_lines(["The infor-", "mation age"]),
            "The information age"
        );
        assert_eq!(join_lines(["well-", "Known"]), "well- Known");
        assert_eq!(
            join_lines(["state-of-the-art", "systems"]),
            "state-of-the-art systems"
        );
    }

    #[test]
    fn splits_paragraphs_and_lists() {
        let blocks = paragraphs("First para\ncontinues here.\n\n- item one\n- item two\n\nLast.");
        let kinds: Vec<_> = blocks.iter().map(|b| b.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                BlockKind::Paragraph,
                BlockKind::ListItem,
                BlockKind::ListItem,
                BlockKind::Paragraph
            ]
        );
        assert_eq!(blocks[0].text, "First para continues here.");
    }
}
