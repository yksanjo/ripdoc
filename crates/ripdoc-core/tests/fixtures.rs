//! End-to-end tests against real files in `tests/fixtures/`.
//! Regenerate them with `python tests/fixtures/make_fixtures.py`.

use std::path::PathBuf;

use ripdoc_core::{
    chunk_document, extract_path, ingest_paths, BlockKind, ChunkOptions, Error, Format,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn headings(doc: &ripdoc_core::Document) -> Vec<(u8, String)> {
    doc.blocks
        .iter()
        .filter_map(|b| match b.kind {
            BlockKind::Heading { level } => Some((level, b.text.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn pdf_structure_headers_and_hyphenation() {
    let doc = extract_path(fixture("report.pdf")).unwrap();
    assert_eq!(doc.format, Format::Pdf);
    assert_eq!(doc.pages, Some(3));
    assert_eq!(
        headings(&doc),
        vec![
            (1, "1 Introduction".into()),
            (1, "2 Methods".into()),
            (2, "2.1 Data Collection".into()),
            (1, "3 Results".into()),
        ]
    );
    let text = doc.text();
    assert!(
        text.contains("Each document was split"),
        "hyphenation not repaired"
    );
    assert!(
        !text.contains("ACME Research Report"),
        "running header not stripped"
    );
    assert!(
        doc.blocks.iter().all(|b| b.text.trim() != "2"),
        "page number not stripped"
    );
    let data = doc
        .blocks
        .iter()
        .find(|b| b.text == "2.1 Data Collection")
        .unwrap();
    assert_eq!(data.page, Some(2));
}

#[test]
fn docx_headings_lists_tables() {
    let doc = extract_path(fixture("guide.docx")).unwrap();
    assert_eq!(
        headings(&doc),
        vec![
            (1, "Product Guide".into()),
            (2, "Installation".into()),
            (2, "Benchmarks".into()),
        ]
    );
    let lists = doc
        .blocks
        .iter()
        .filter(|b| b.kind == BlockKind::ListItem)
        .count();
    assert_eq!(lists, 2);
    let table = doc
        .blocks
        .iter()
        .find(|b| b.kind == BlockKind::Table)
        .unwrap();
    assert_eq!(table.text, "Tool | Files/s\nripdoc | fast\nbaseline | slow");
}

#[test]
fn html_skips_boilerplate() {
    let doc = extract_path(fixture("api.html")).unwrap();
    let text = doc.text();
    assert!(!text.contains("Home"), "nav leaked: {text}");
    assert!(!text.contains("2026 Example"), "footer leaked");
    assert!(!text.contains("var x"), "script leaked");
    assert!(doc.blocks.iter().any(|b| b.kind == BlockKind::Code));
    assert!(doc
        .blocks
        .iter()
        .any(|b| b.kind == BlockKind::Table && b.text == "Option | Default\noverlap | 64"));
}

#[test]
fn markdown_front_matter_is_dropped() {
    let doc = extract_path(fixture("notes.md")).unwrap();
    assert!(!doc.text().contains("title: Notes"));
    assert_eq!(headings(&doc)[0], (1, "Field Notes".into()));
}

#[test]
fn chunks_keep_sections_and_paths() {
    let doc = extract_path(fixture("report.pdf")).unwrap();
    let chunks = chunk_document(&doc, &ChunkOptions::default());
    assert_eq!(chunks.len(), 4);
    assert_eq!(
        chunks[2].heading_path,
        vec!["2 Methods", "2.1 Data Collection"]
    );
    assert!(chunks.iter().all(|c| c.doc_id == doc.doc_id));
    // The appendix on page 3 has no heading of its own, so it stays with
    // the last section.
    assert_eq!(chunks[3].page_start, Some(2));
    assert_eq!(chunks[3].page_end, Some(3));
}

#[test]
fn broken_files_fail_alone() {
    let results = ingest_paths(&[fixture("")], &ChunkOptions::default());
    assert_eq!(results.len(), 6);
    let failed: Vec<_> = results.iter().filter(|r| r.outcome.is_err()).collect();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].source.ends_with("broken.pdf"));
    assert!(matches!(
        failed[0].outcome,
        Err(Error::Parse {
            format: Format::Pdf,
            ..
        })
    ));
    // Results are sorted by path for deterministic output.
    let sources: Vec<_> = results.iter().map(|r| r.source.clone()).collect();
    let mut sorted = sources.clone();
    sorted.sort();
    assert_eq!(sources, sorted);
}

#[test]
fn identical_content_gets_identical_id() {
    let dir = std::env::temp_dir().join(format!("ripdoc-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "same content").unwrap();
    std::fs::write(&b, "same content").unwrap();
    let da = extract_path(&a).unwrap();
    let db = extract_path(&b).unwrap();
    assert_eq!(da.doc_id, db.doc_id);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unsupported_extension() {
    assert!(matches!(
        extract_path("thing.xyz"),
        Err(Error::Unsupported(_))
    ));
}
