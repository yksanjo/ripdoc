//! PDF extraction.
//!
//! Text comes from `pdf-extract`, one string per page. We then rebuild
//! structure that PDFs don't store explicitly:
//!
//! * paragraphs from blank-line gaps, with hyphenation repaired;
//! * running headers/footers (lines repeated on most pages) and bare page
//!   numbers are dropped, since they pollute every chunk;
//! * headings are detected conservatively (numbered sections like
//!   "2.1 Results", ALL-CAPS lines, or short Title Case lines followed by
//!   body text).

use std::collections::HashMap;

use crate::{Block, BlockKind, Error, Format, Result};

pub fn extract(bytes: &[u8]) -> Result<(Vec<Block>, Option<u32>)> {
    let pages = pdf_extract::extract_text_from_mem_by_pages(bytes).map_err(|e| Error::Parse {
        format: Format::Pdf,
        message: e.to_string(),
    })?;
    let page_count = pages.len() as u32;

    let mut per_page: Vec<Vec<String>> = pages.iter().map(|p| raw_paragraphs(p)).collect();
    strip_running_lines(&mut per_page);

    let mut blocks = Vec::new();
    for (i, paras) in per_page.into_iter().enumerate() {
        let page = i as u32 + 1;
        let n = paras.len();
        for (j, text) in paras.iter().enumerate() {
            let next_is_body = paras
                .get(j + 1)
                .map(|t| t.len() > text.len())
                .unwrap_or(false)
                && j + 1 < n;
            // A paragraph that runs over a page break arrives as the last
            // block of one page and the first of the next. Rejoin it.
            if j == 0 {
                if let Some(prev) = blocks.last_mut() {
                    if continues_across_page(prev, text) {
                        let joined = super::join_lines([prev.text.as_str(), text.as_str()]);
                        prev.text = joined;
                        continue;
                    }
                }
            }
            let kind = match heading_level(text, next_is_body) {
                Some(level) => BlockKind::Heading { level },
                None if super::is_list_item(text) => BlockKind::ListItem,
                None => BlockKind::Paragraph,
            };
            blocks.push(Block::new(kind, text.clone()).on_page(page));
        }
    }
    Ok((blocks, Some(page_count)))
}

/// True if `next` (first paragraph of a page) continues `prev` (last block of
/// the previous page): prev is body text that stops mid-sentence and next
/// starts in lowercase, or prev ends with a hyphenated word.
fn continues_across_page(prev: &Block, next: &str) -> bool {
    if prev.kind != BlockKind::Paragraph {
        return false;
    }
    let ends_open = !prev
        .text
        .trim_end()
        .ends_with(['.', '!', '?', ':', ';', '"', ')']);
    let next_lower = next
        .chars()
        .next()
        .map(|c| c.is_lowercase())
        .unwrap_or(false);
    let hyphenated = prev.text.ends_with('-');
    ends_open && (next_lower || hyphenated)
}

/// Split one page into paragraphs (blank-line separated groups of lines).
fn raw_paragraphs(page: &str) -> Vec<String> {
    super::paragraphs(page)
        .into_iter()
        .map(|b| b.text)
        .filter(|t| !is_page_number(t))
        .collect()
}

fn is_page_number(text: &str) -> bool {
    let t = text.trim();
    let t = t
        .strip_prefix("Page ")
        .or_else(|| t.strip_prefix("page "))
        .unwrap_or(t);
    let core: String = t
        .chars()
        .filter(|c| !matches!(c, '-' | '–' | ' ' | '/'))
        .collect();
    let core = core.split("of").collect::<String>();
    !core.is_empty() && core.len() <= 8 && core.chars().all(|c| c.is_ascii_digit())
}

/// Remove lines that repeat at the top or bottom of most pages (running
/// headers and footers). Digits are masked so "Report - page 3" and
/// "Report - page 4" count as the same line.
fn strip_running_lines(pages: &mut [Vec<String>]) {
    if pages.len() < 3 {
        return;
    }
    let mask = |s: &str| {
        s.chars()
            .map(|c| if c.is_ascii_digit() { '#' } else { c })
            .collect::<String>()
    };
    let mut counts: HashMap<String, usize> = HashMap::new();
    for page in pages.iter() {
        let mut seen = std::collections::HashSet::new();
        for text in page.iter().take(2).chain(page.iter().rev().take(2)) {
            let key = mask(text);
            if seen.insert(key.clone()) {
                *counts.entry(key).or_default() += 1;
            }
        }
    }
    let threshold = (pages.len() as f32 * 0.6).ceil() as usize;
    let running: std::collections::HashSet<String> = counts
        .into_iter()
        .filter(|(k, c)| *c >= threshold && k.len() < 120)
        .map(|(k, _)| k)
        .collect();
    if running.is_empty() {
        return;
    }
    for page in pages.iter_mut() {
        let len = page.len();
        let mut idx = 0;
        page.retain(|text| {
            let edge = idx < 2 || idx + 2 >= len;
            idx += 1;
            !(edge && running.contains(&mask(text)))
        });
    }
}

/// Decide whether a paragraph is a heading, and at what level.
fn heading_level(text: &str, next_is_body: bool) -> Option<u8> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() || words.len() > 12 || text.chars().count() > 90 {
        return None;
    }
    if text.ends_with(['.', ',', ';', ':', '!', '?']) || !text.chars().any(|c| c.is_alphabetic()) {
        return None;
    }

    // "3 Methods", "2.1 Data collection", "4.2.1. Ablations"
    let first = words[0].trim_end_matches('.');
    let parts: Vec<&str> = first.split('.').collect();
    if words.len() >= 2
        && parts.len() <= 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()))
        && words[1]
            .chars()
            .next()
            .map(|c| c.is_uppercase())
            .unwrap_or(false)
    {
        return Some(parts.len() as u8);
    }

    if !next_is_body {
        return None;
    }

    let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() >= 3 && letters.iter().all(|c| c.is_uppercase()) {
        return Some(1);
    }

    // Title Case: most significant words capitalised.
    const SMALL: &[&str] = &[
        "a", "an", "and", "as", "at", "by", "for", "in", "of", "on", "or", "the", "to", "with",
        "vs",
    ];
    let significant: Vec<&&str> = words
        .iter()
        .filter(|w| !SMALL.contains(&w.to_lowercase().as_str()))
        .collect();
    let capitalised = significant
        .iter()
        .filter(|w| w.chars().next().map(|c| c.is_uppercase()).unwrap_or(false))
        .count();
    if words.len() <= 8 && !significant.is_empty() && capitalised == significant.len() {
        return Some(2);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_headings() {
        assert_eq!(heading_level("2.1 Data Collection", false), Some(2));
        assert_eq!(heading_level("3 Methods", false), Some(1));
        assert_eq!(heading_level("4.2.1. Ablations", false), Some(3));
        assert_eq!(heading_level("2019 was a good year for us.", true), None);
        assert_eq!(heading_level("100 Ways To Cook", false), None);
    }

    #[test]
    fn caps_and_title_case_need_body_after() {
        assert_eq!(heading_level("INTRODUCTION", true), Some(1));
        assert_eq!(heading_level("INTRODUCTION", false), None);
        assert_eq!(heading_level("Related Work and Background", true), Some(2));
        assert_eq!(
            heading_level("This is a normal sentence fragment", true),
            None
        );
    }

    #[test]
    fn page_numbers() {
        assert!(is_page_number("12"));
        assert!(is_page_number("- 3 -"));
        assert!(is_page_number("Page 4 of 10"));
        assert!(!is_page_number("12 apples"));
    }

    #[test]
    fn strips_running_headers() {
        let bodies = [
            "Revenue grew in every region.",
            "Costs fell slightly.",
            "Headcount was flat.",
            "Outlook is positive.",
        ];
        let mut pages: Vec<Vec<String>> = bodies
            .iter()
            .enumerate()
            .map(|(i, b)| vec![format!("ACME Annual Report {}", i + 1), b.to_string()])
            .collect();
        strip_running_lines(&mut pages);
        for (page, body) in pages.iter().zip(bodies) {
            assert_eq!(page, &vec![body.to_string()]);
        }
    }
}

#[cfg(test)]
mod page_break_tests {
    use super::*;

    #[test]
    fn rejoins_paragraphs_split_by_page_breaks() {
        let p = Block::new(BlockKind::Paragraph, "Latency improved and the");
        assert!(continues_across_page(&p, "fleet stayed healthy."));
        assert!(!continues_across_page(&p, "Fleet Report"));
        let done = Block::new(BlockKind::Paragraph, "Latency improved.");
        assert!(!continues_across_page(&done, "the next paragraph"));
        let hyph = Block::new(BlockKind::Paragraph, "the infor-");
        assert!(continues_across_page(&hyph, "mation age"));
        let heading = Block::new(BlockKind::Heading { level: 1 }, "Intro");
        assert!(!continues_across_page(&heading, "text"));
    }
}
