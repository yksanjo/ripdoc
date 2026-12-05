//! Structure-aware chunking.
//!
//! Rules, in priority order:
//!
//! 1. A chunk never crosses a section heading. Each section starts a new
//!    chunk, beginning with its heading line(s).
//! 2. Blocks (paragraphs, list items, tables, code) are packed whole until
//!    the next one would exceed `max_tokens`.
//! 3. A block larger than `max_tokens` is split at sentence boundaries, and
//!    a sentence larger than that at word boundaries.
//! 4. When a section spills into a new chunk, the last `overlap_tokens`
//!    worth of text is repeated at the start of the next chunk, so a fact
//!    split across the boundary is still retrievable.

use serde::{Deserialize, Serialize};

use crate::tokens::approx_tokens;
use crate::{formats, Block, BlockKind, Chunk, Document};

/// Options controlling how documents are split into chunks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkOptions {
    /// Target maximum size of a chunk, in approximate tokens.
    pub max_tokens: usize,
    /// Tokens of trailing context repeated when a section spills over.
    pub overlap_tokens: usize,
    /// Prefix every chunk with its heading breadcrumb
    /// ("Guide > Install > Linux") instead of repeating the heading lines in
    /// the body. Helps embeddings for deep documents. If a breadcrumb alone
    /// exceeds `max_tokens`, chunks under it may run over budget.
    pub include_headings: bool,
}

impl Default for ChunkOptions {
    fn default() -> Self {
        ChunkOptions {
            max_tokens: 512,
            overlap_tokens: 64,
            include_headings: false,
        }
    }
}

impl ChunkOptions {
    fn sanitized(&self) -> ChunkOptions {
        let max_tokens = self.max_tokens.max(16);
        ChunkOptions {
            max_tokens,
            overlap_tokens: self.overlap_tokens.min(max_tokens / 2),
            ..self.clone()
        }
    }
}

struct Piece {
    text: String,
    chars: usize,
    words: usize,
    page: Option<u32>,
    is_body: bool,
    /// Set for buffered heading lines.
    heading_level: Option<u8>,
}

impl Piece {
    fn new(text: String, page: Option<u32>, is_body: bool) -> Self {
        Piece {
            chars: text.chars().count(),
            words: text.split_whitespace().count(),
            text,
            page,
            is_body,
            heading_level: None,
        }
    }

    fn heading(level: u8, text: &str, page: Option<u32>) -> Self {
        Piece {
            heading_level: Some(level),
            ..Piece::new(format!("{HEADING_MARK}{text}"), page, false)
        }
    }
}

/// Separator between pieces in a chunk.
const SEP: &str = "\n\n";

struct Builder<'a> {
    doc: &'a Document,
    opts: ChunkOptions,
    headings: Vec<(u8, String)>,
    current: Vec<Piece>,
    chunks: Vec<Chunk>,
}

impl<'a> Builder<'a> {
    fn has_body(&self) -> bool {
        self.current.iter().any(|p| p.is_body)
    }

    fn heading_path(&self) -> Vec<String> {
        self.headings.iter().map(|(_, t)| t.clone()).collect()
    }

    /// Tokens reserved for the breadcrumb prefix, if enabled.
    fn reserve(&self) -> usize {
        if self.opts.include_headings && !self.headings.is_empty() {
            approx_tokens(&self.heading_path().join(" > ")) + 1
        } else {
            0
        }
    }

    fn budget(&self) -> usize {
        self.opts.max_tokens.saturating_sub(self.reserve()).max(8)
    }

    /// Token estimate of the current chunk text, plus `extra` if given.
    /// Uses the same formula as [`approx_tokens`] on the joined text, so the
    /// budget check matches the final `n_tokens` exactly.
    fn tokens_with(&self, extra: Option<&Piece>) -> usize {
        let pieces = self.current.iter().chain(extra);
        let (mut chars, mut words, mut n) = (0usize, 0usize, 0usize);
        for p in pieces {
            chars += p.chars;
            words += p.words;
            n += 1;
        }
        chars += SEP.len() * n.saturating_sub(1);
        words.max(chars.div_ceil(4))
    }

    fn flush(&mut self, keep_overlap: bool) {
        if !self.has_body() {
            return;
        }
        let pieces = std::mem::take(&mut self.current);

        let body: Vec<&str> = pieces.iter().map(|p| p.text.as_str()).collect();
        let body = body.join(SEP);
        let heading_path = self.heading_path();
        let text = if self.opts.include_headings && !heading_path.is_empty() {
            format!("{}{SEP}{}", heading_path.join(" > "), body)
        } else {
            body.clone()
        };
        let pages: Vec<u32> = pieces.iter().filter_map(|p| p.page).collect();
        self.chunks.push(Chunk {
            doc_id: self.doc.doc_id.clone(),
            source: self.doc.source.clone(),
            index: self.chunks.len(),
            n_tokens: approx_tokens(&text),
            text,
            heading_path,
            page_start: pages.iter().copied().min(),
            page_end: pages.iter().copied().max(),
        });

        if keep_overlap && self.opts.overlap_tokens > 0 {
            let tail = tail_words(&body, self.opts.overlap_tokens);
            if !tail.is_empty() {
                let page = pieces.last().and_then(|p| p.page);
                self.current.push(Piece::new(tail, page, false));
            }
        }
    }

    fn add_body(&mut self, text: String, page: Option<u32>) {
        let mut queue: std::collections::VecDeque<String> =
            split_to_fit(&text, self.budget()).into();
        while let Some(part) = queue.pop_front() {
            let piece = Piece::new(part, page, true);
            if self.tokens_with(Some(&piece)) <= self.budget() {
                self.current.push(piece);
                continue;
            }
            if self.has_body() {
                self.flush(true);
            } else if self.current.iter().any(|p| !is_heading_piece(p)) {
                // Drop carried-over overlap before splitting real content.
                self.current.retain(is_heading_piece);
            } else {
                // Only headings are buffered: split the part to fill the
                // room that's left beside them.
                let used = self.tokens_with(None) + 1;
                let room = self.budget().saturating_sub(used);
                if room < 8 {
                    // The heading lines leave no room for content. Drop
                    // them from the body; they stay in `heading_path`.
                    self.current.clear();
                    queue.push_front(piece.text);
                    continue;
                }
                let mut sub = split_to_fit(&piece.text, room);
                let first = sub.remove(0);
                if !sub.is_empty() {
                    queue.push_front(sub.join(" "));
                }
                self.current.push(Piece::new(first, page, true));
                continue;
            }
            queue.push_front(piece.text);
        }
    }

    fn add_heading(&mut self, level: u8, text: &str, page: Option<u32>) {
        self.flush(false);
        // Consecutive headings ("2 Methods" then "2.1 Data") stay together;
        // drop any overlap carried from the previous section, and any
        // buffered heading this one replaces (an empty sibling section).
        self.current
            .retain(|p| p.heading_level.is_some_and(|l| l < level));
        while self
            .headings
            .last()
            .map(|(l, _)| *l >= level)
            .unwrap_or(false)
        {
            self.headings.pop();
        }
        self.headings.push((level, text.to_string()));
        // With breadcrumbs on, the heading is already in the prefix; don't
        // repeat it in the body.
        if !self.opts.include_headings {
            self.current.push(Piece::heading(level, text, page));
        }
    }
}

/// Heading pieces are tagged internally so they survive overlap cleanup;
/// the tag is stripped before text is emitted.
const HEADING_MARK: &str = "\u{0}";

fn is_heading_piece(p: &Piece) -> bool {
    p.text.starts_with(HEADING_MARK)
}

/// Split a document into retrieval-ready chunks.
pub fn chunk_document(doc: &Document, opts: &ChunkOptions) -> Vec<Chunk> {
    let mut b = Builder {
        doc,
        opts: opts.sanitized(),
        headings: Vec::new(),
        current: Vec::new(),
        chunks: Vec::new(),
    };
    for block in &doc.blocks {
        match &block.kind {
            BlockKind::Heading { level } => b.add_heading(*level, &block.text, block.page),
            _ => b.add_body(block.text.clone(), block.page),
        }
    }
    b.flush(false);
    for chunk in &mut b.chunks {
        if chunk.text.contains(HEADING_MARK) {
            chunk.text = chunk.text.replace(HEADING_MARK, "");
            chunk.n_tokens = approx_tokens(&chunk.text);
        }
    }
    b.chunks
}

/// Chunk a plain string (paragraphs separated by blank lines). Convenience
/// wrapper for text you already have in memory.
pub fn chunk_text(text: &str, opts: &ChunkOptions) -> Vec<String> {
    let blocks: Vec<Block> = formats::text::extract(text);
    let doc = Document {
        source: String::new(),
        format: crate::Format::Text,
        doc_id: String::new(),
        pages: None,
        blocks,
    };
    chunk_document(&doc, opts)
        .into_iter()
        .map(|c| c.text)
        .collect()
}

/// Break text that exceeds `max_tokens` into pieces that fit, preferring
/// sentence boundaries, then word boundaries.
fn split_to_fit(text: &str, max_tokens: usize) -> Vec<String> {
    if approx_tokens(text) <= max_tokens {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut current = String::new();
    for sentence in sentences(text) {
        let candidate = if current.is_empty() {
            sentence.to_string()
        } else {
            format!("{current} {sentence}")
        };
        if approx_tokens(&candidate) <= max_tokens {
            current = candidate;
            continue;
        }
        let lead_in = approx_tokens(&current);
        if !current.is_empty() && lead_in > 0 && lead_in <= max_tokens / 4 {
            // A short lead-in ("Claims.", "Questions?") would end up a chunk
            // on its own; split it together with the next sentence instead.
            let mut pieces = split_words(&candidate, max_tokens);
            current = pieces.pop().unwrap_or_default();
            out.extend(pieces);
        } else if approx_tokens(sentence) <= max_tokens {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            current = sentence.to_string();
        } else {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            out.extend(split_words(sentence, max_tokens));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Split at word boundaries into as few pieces as fit, with sizes balanced
/// so the last piece isn't a scrap ("to warranty@kestrel.example.").
fn split_words(text: &str, max_tokens: usize) -> Vec<String> {
    let greedy = split_words_greedy(text, max_tokens);
    if greedy.len() < 2 {
        return greedy;
    }
    let target = approx_tokens(text).div_ceil(greedy.len());
    (target..max_tokens)
        .map(|t| split_words_greedy(text, t))
        .find(|pieces| pieces.len() <= greedy.len())
        .unwrap_or(greedy)
}

fn split_words_greedy(text: &str, max_tokens: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if approx_tokens(&candidate) > max_tokens && !current.is_empty() {
            out.push(std::mem::replace(&mut current, word.to_string()));
        } else {
            current = candidate;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Split on sentence-ending punctuation followed by whitespace and an
/// uppercase letter, digit or quote. Avoids splitting "e.g. this" or "3.14".
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes: Vec<(usize, char)> = text.char_indices().collect();
    for w in 0..bytes.len() {
        let (idx, c) = bytes[w];
        if !matches!(c, '.' | '!' | '?' | '\n') {
            continue;
        }
        let next = bytes.get(w + 1).map(|&(_, c)| c);
        let after = bytes.get(w + 2).map(|&(_, c)| c);
        let boundary = c == '\n'
            || (next.map(|n| n.is_whitespace()).unwrap_or(false)
                && after
                    .map(|a| a.is_uppercase() || a.is_ascii_digit() || a == '"' || a == '(')
                    .unwrap_or(false));
        if boundary {
            let end = idx + c.len_utf8();
            let s = text[start..end].trim();
            if !s.is_empty() {
                out.push(s);
            }
            start = end;
        }
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// The trailing context of `text` that fits within `budget` tokens. Prefers
/// whole trailing sentences so overlap reads naturally; falls back to
/// trailing words when the last sentence alone is too long.
fn tail_words(text: &str, budget: usize) -> String {
    let text = text.replace(HEADING_MARK, "");
    let mut whole: Vec<&str> = Vec::new();
    for sentence in sentences(&text).into_iter().rev() {
        let candidate = std::iter::once(sentence)
            .chain(whole.iter().rev().copied())
            .collect::<Vec<_>>()
            .join(" ");
        if approx_tokens(&candidate) > budget {
            break;
        }
        whole.push(sentence);
    }
    // Only use sentence-aligned overlap if it carries a meaningful amount.
    if !whole.is_empty() {
        whole.reverse();
        let joined = whole.join(" ");
        if approx_tokens(&joined) * 3 >= budget {
            return joined;
        }
    }

    let words: Vec<&str> = text.split_whitespace().collect();
    let mut taken = 0;
    let mut chars = 0;
    for word in words.iter().rev() {
        let next_chars = chars + word.chars().count() + 1;
        if (taken + 1).max(next_chars.div_ceil(4)) > budget {
            break;
        }
        taken += 1;
        chars = next_chars;
    }
    words[words.len() - taken..].join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, BlockKind, Format};

    fn doc(blocks: Vec<Block>) -> Document {
        Document {
            source: "t".into(),
            format: Format::Markdown,
            doc_id: "id".into(),
            pages: None,
            blocks,
        }
    }

    #[test]
    fn short_lead_in_sentence_is_not_its_own_chunk() {
        let text = "Claims. To file a claim, send the serial number printed under the solar \
                    panel and a photo of the fault to warranty@kestrel.example.";
        let opts = ChunkOptions {
            max_tokens: 24,
            overlap_tokens: 0,
            include_headings: false,
        };
        let chunks = chunk_text(text, &opts);
        assert!(chunks.len() > 1, "{chunks:?}");
        assert!(chunks[0].starts_with("Claims. To file"), "{chunks:?}");
        for c in &chunks {
            assert!(approx_tokens(c) >= 8, "scrap chunk {c:?} in {chunks:?}");
        }
    }

    /// Found by proptest: an empty sibling section's heading stayed in the
    /// buffer and pushed the next chunk over budget.
    #[test]
    fn empty_sibling_heading_is_dropped() {
        let d = doc(vec![
            Block::new(BlockKind::Heading { level: 1 }, "sensor"),
            Block::new(BlockKind::Heading { level: 1 }, "sensor calibration sensor"),
            Block::new(
                BlockKind::Paragraph,
                "calibration sensor sensor sensor sensor.",
            ),
        ]);
        let opts = ChunkOptions {
            max_tokens: 16,
            overlap_tokens: 0,
            include_headings: false,
        };
        for c in chunk_document(&d, &opts) {
            assert!(c.n_tokens <= 16, "{} tokens: {:?}", c.n_tokens, c.text);
        }
    }

    fn h(level: u8, t: &str) -> Block {
        Block::new(BlockKind::Heading { level }, t)
    }
    fn p(t: &str) -> Block {
        Block::new(BlockKind::Paragraph, t)
    }

    #[test]
    fn chunks_never_cross_headings() {
        let d = doc(vec![
            h(1, "Intro"),
            p("Alpha."),
            h(1, "Methods"),
            p("Beta."),
        ]);
        let chunks = chunk_document(&d, &ChunkOptions::default());
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].text, "Intro\n\nAlpha.");
        assert_eq!(chunks[0].heading_path, vec!["Intro"]);
        assert_eq!(chunks[1].text, "Methods\n\nBeta.");
        assert_eq!(chunks[1].heading_path, vec!["Methods"]);
        assert_eq!(chunks[1].index, 1);
    }

    #[test]
    fn nested_headings_build_paths_and_merge_empty_sections() {
        let d = doc(vec![
            h(1, "Guide"),
            h(2, "Install"),
            p("Run it."),
            h(2, "Use"),
            p("Call it."),
        ]);
        let chunks = chunk_document(&d, &ChunkOptions::default());
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].text, "Guide\n\nInstall\n\nRun it.");
        assert_eq!(chunks[0].heading_path, vec!["Guide", "Install"]);
        assert_eq!(chunks[1].heading_path, vec!["Guide", "Use"]);
    }

    #[test]
    fn respects_budget_and_overlaps() {
        let para = "word ".repeat(60);
        let d = doc((0..10).map(|_| p(para.trim())).collect());
        let opts = ChunkOptions {
            max_tokens: 150,
            overlap_tokens: 20,
            include_headings: false,
        };
        let chunks = chunk_document(&d, &opts);
        assert!(chunks.len() >= 4, "got {}", chunks.len());
        for c in &chunks {
            assert!(c.n_tokens <= 150, "chunk has {} tokens", c.n_tokens);
        }
        // The second chunk starts with overlap from the first.
        assert!(chunks[1].text.starts_with("word word"));
    }

    #[test]
    fn splits_oversized_paragraphs_at_sentences() {
        let text = (0..40)
            .map(|i| format!("Sentence number {i} is here."))
            .collect::<Vec<_>>()
            .join(" ");
        let d = doc(vec![p(&text)]);
        let opts = ChunkOptions {
            max_tokens: 50,
            overlap_tokens: 0,
            include_headings: false,
        };
        let chunks = chunk_document(&d, &opts);
        assert!(chunks.len() > 3);
        for c in &chunks {
            assert!(c.n_tokens <= 50);
            assert!(
                c.text.ends_with('.'),
                "chunk should end on a sentence: {:?}",
                c.text
            );
        }
    }

    #[test]
    fn budget_always_respected() {
        // Mixed block sizes, many short paragraphs, deep headings, and
        // breadcrumbs: n_tokens must never exceed max_tokens.
        let mut blocks = Vec::new();
        for s in 0..6u8 {
            blocks.push(h(1 + s % 3, &format!("Part {s}")));
            for i in 0..30 {
                let len = (i * 7 + s as usize * 13) % 90 + 1;
                blocks.push(p(&format!("{}.", "lorem ipsum dolor ".repeat(len).trim())));
                blocks.push(p("Short."));
            }
        }
        let d = doc(blocks);
        for max_tokens in [24, 50, 128, 512] {
            for include_headings in [false, true] {
                let opts = ChunkOptions {
                    max_tokens,
                    overlap_tokens: max_tokens / 4,
                    include_headings,
                };
                for c in chunk_document(&d, &opts) {
                    assert!(
                        c.n_tokens <= max_tokens,
                        "max={max_tokens} headings={include_headings}: chunk {} has {} tokens",
                        c.index,
                        c.n_tokens
                    );
                }
            }
        }
    }

    #[test]
    fn include_headings_prefixes_breadcrumb() {
        let d = doc(vec![h(1, "A"), h(2, "B"), p("text")]);
        let opts = ChunkOptions {
            include_headings: true,
            ..Default::default()
        };
        let chunks = chunk_document(&d, &opts);
        assert_eq!(chunks[0].text, "A > B\n\ntext");
    }

    #[test]
    fn tracks_page_ranges() {
        let d = doc(vec![
            p("one").on_page(1),
            p("two").on_page(2),
            p("three").on_page(3),
        ]);
        let chunks = chunk_document(&d, &ChunkOptions::default());
        assert_eq!(chunks[0].page_start, Some(1));
        assert_eq!(chunks[0].page_end, Some(3));
    }

    #[test]
    fn sentence_splitter_avoids_abbreviations() {
        assert_eq!(
            sentences("Use e.g. this one. Then 3.14 is pi. Done"),
            vec!["Use e.g. this one.", "Then 3.14 is pi.", "Done"]
        );
    }

    #[test]
    fn chunk_text_helper() {
        let chunks = chunk_text("Para one.\n\nPara two.", &ChunkOptions::default());
        assert_eq!(chunks, vec!["Para one.\n\nPara two."]);
    }
}
