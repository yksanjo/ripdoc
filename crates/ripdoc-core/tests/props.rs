//! Property tests for the chunker's guarantees.

use std::collections::HashSet;

use proptest::prelude::*;
use ripdoc_core::{approx_tokens, chunk_document, ChunkOptions};
use ripdoc_core::{Block, BlockKind, Document, Format};

const VOCAB: &[&str] = &[
    "sensor",
    "battery",
    "pairing",
    "range",
    "gateway",
    "firmware",
    "the",
    "a",
    "of",
    "to",
    "calibration",
    "warranty",
    "solar",
    "reset",
    "minutes",
    "Error",
    "Charge",
    "Hold",
    "E3",
    "30",
];

fn sentence() -> impl Strategy<Value = String> {
    (
        prop::collection::vec(prop::sample::select(VOCAB), 1..14),
        prop::sample::select(vec![".", "!", "?", ""]),
    )
        .prop_map(|(ws, end)| {
            let mut s = ws.join(" ");
            s.push_str(end);
            s
        })
}

fn block() -> impl Strategy<Value = Block> {
    prop_oneof![
        1 => (1u8..4, prop::collection::vec(prop::sample::select(VOCAB), 1..4))
            .prop_map(|(level, ws)| Block::new(BlockKind::Heading { level }, ws.join(" "))),
        4 => prop::collection::vec(sentence(), 1..8)
            .prop_map(|ss| Block::new(BlockKind::Paragraph, ss.join(" "))),
    ]
}

fn document() -> impl Strategy<Value = Document> {
    prop::collection::vec(block(), 0..20).prop_map(|blocks| Document {
        source: "doc.md".into(),
        format: Format::Markdown,
        doc_id: "d".into(),
        pages: None,
        blocks,
    })
}

fn options() -> impl Strategy<Value = ChunkOptions> {
    (16usize..120, 0usize..40, any::<bool>()).prop_map(
        |(max_tokens, overlap_tokens, include_headings)| ChunkOptions {
            max_tokens,
            overlap_tokens,
            include_headings,
        },
    )
}

fn words(text: &str) -> HashSet<String> {
    text.split_whitespace().map(str::to_string).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Nothing is lost: every word of the document shows up in some chunk's
    /// text or heading path.
    #[test]
    fn every_word_is_kept(doc in document(), opts in options()) {
        let chunks = chunk_document(&doc, &opts);
        let mut seen = HashSet::new();
        for c in &chunks {
            seen.extend(words(&c.text));
            for h in &c.heading_path {
                seen.extend(words(h));
            }
        }
        // Headings with no body under them produce no chunk, so only body
        // words are guaranteed.
        for b in doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Paragraph)) {
            for w in words(&b.text) {
                prop_assert!(seen.contains(&w), "lost word {:?}", w);
            }
        }
    }

    /// Without breadcrumbs, no chunk exceeds max_tokens. (Every vocabulary
    /// word fits on its own, so the single-oversized-word exception never
    /// applies.)
    #[test]
    fn chunks_fit_the_budget(doc in document(), opts in options()) {
        let opts = ChunkOptions { include_headings: false, ..opts };
        for c in chunk_document(&doc, &opts) {
            prop_assert!(c.n_tokens <= opts.max_tokens.max(16), "{} > {}: {:?}", c.n_tokens, opts.max_tokens, c.text);
        }
    }

    #[test]
    fn chunks_are_well_formed(doc in document(), opts in options()) {
        let chunks = chunk_document(&doc, &opts);
        for (i, c) in chunks.iter().enumerate() {
            prop_assert_eq!(c.index, i);
            prop_assert_eq!(c.n_tokens, approx_tokens(&c.text));
            prop_assert!(!c.text.trim().is_empty());
            prop_assert!(!c.text.contains('\u{0}'), "internal heading marker leaked");
        }
    }

    #[test]
    fn chunking_is_deterministic(doc in document(), opts in options()) {
        let a: Vec<String> = chunk_document(&doc, &opts).into_iter().map(|c| c.text).collect();
        let b: Vec<String> = chunk_document(&doc, &opts).into_iter().map(|c| c.text).collect();
        prop_assert_eq!(a, b);
    }
}
