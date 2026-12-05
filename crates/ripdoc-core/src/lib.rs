//! # ripdoc-core
//!
//! Fast document extraction and structure-aware chunking for RAG pipelines.
//!
//! The pipeline has two stages:
//!
//! 1. **Extract**: turn a file (PDF, DOCX, HTML, Markdown, plain text) into a
//!    [`Document`]: an ordered list of typed [`Block`]s (headings, paragraphs,
//!    list items, tables, code) with page numbers where the format has them.
//! 2. **Chunk**: walk the blocks and pack them into [`Chunk`]s that respect a
//!    token budget, never straddle a section heading, and carry their heading
//!    path so retrieval keeps context.
//!
//! [`ingest_paths`] runs both stages over many files in parallel.
//!
//! ```no_run
//! use ripdoc_core::{ingest_paths, ChunkOptions};
//!
//! let results = ingest_paths(&["docs/".into()], &ChunkOptions::default());
//! for r in results {
//!     match r.outcome {
//!         Ok(chunks) => println!("{}: {} chunks", r.source, chunks.len()),
//!         Err(e) => eprintln!("{}: {e}", r.source),
//!     }
//! }
//! ```

mod chunk;
mod formats;
mod tokens;

use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub use chunk::{chunk_document, chunk_text, ChunkOptions};
pub use tokens::approx_tokens;

/// Errors produced while extracting a document.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported file type: {0}")]
    Unsupported(String),
    #[error("failed to parse {format} document: {message}")]
    Parse { format: Format, message: String },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Supported input formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Pdf,
    Docx,
    Html,
    Markdown,
    Text,
}

impl Format {
    /// Guess the format from a file extension (case-insensitive).
    pub fn from_path(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "pdf" => Format::Pdf,
            "docx" => Format::Docx,
            "html" | "htm" | "xhtml" => Format::Html,
            "md" | "markdown" | "mdx" => Format::Markdown,
            "txt" | "text" | "rst" | "log" => Format::Text,
            _ => return None,
        })
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Docx => "docx",
            Format::Html => "html",
            Format::Markdown => "markdown",
            Format::Text => "text",
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The structural role of a block of text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockKind {
    /// A section heading. `level` is 1 for the top level.
    Heading {
        level: u8,
    },
    Paragraph,
    ListItem,
    /// A table rendered as rows of `cell | cell | cell`.
    Table,
    Code,
}

/// One structural unit of a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    #[serde(flatten)]
    pub kind: BlockKind,
    pub text: String,
    /// 1-based page number, for formats that have pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
}

impl Block {
    pub fn new(kind: BlockKind, text: impl Into<String>) -> Self {
        Block {
            kind,
            text: text.into(),
            page: None,
        }
    }

    pub fn on_page(mut self, page: u32) -> Self {
        self.page = Some(page);
        self
    }
}

/// An extracted document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    /// Where the document came from (usually a file path).
    pub source: String,
    pub format: Format,
    /// Content hash (first 16 hex chars of BLAKE3). Identical files get the
    /// same id regardless of path, which makes deduplication trivial.
    pub doc_id: String,
    /// Number of pages, for paged formats.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
    pub blocks: Vec<Block>,
}

impl Document {
    /// All block text joined with blank lines.
    pub fn text(&self) -> String {
        let parts: Vec<&str> = self.blocks.iter().map(|b| b.text.as_str()).collect();
        parts.join("\n\n")
    }
}

/// A retrieval-ready chunk of a document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chunk {
    pub doc_id: String,
    pub source: String,
    /// Position of this chunk within its document (0-based).
    pub index: usize,
    pub text: String,
    /// Headings enclosing this chunk, outermost first.
    pub heading_path: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_end: Option<u32>,
    /// Approximate token count (see [`approx_tokens`]).
    pub n_tokens: usize,
}

/// Compute the content id used for [`Document::doc_id`].
pub fn content_id(bytes: &[u8]) -> String {
    let hash = blake3::hash(bytes);
    hash.to_hex()[..16].to_string()
}

/// Extract a document from in-memory bytes.
pub fn extract_bytes(bytes: &[u8], format: Format, source: impl Into<String>) -> Result<Document> {
    let source = source.into();
    let doc_id = content_id(bytes);
    // Some third-party parsers panic on malformed input. Contain that so one
    // bad file never takes down a whole batch.
    let parsed = catch_unwind(AssertUnwindSafe(|| match format {
        Format::Pdf => formats::pdf::extract(bytes),
        Format::Docx => formats::docx::extract(bytes),
        Format::Html => formats::html::extract(&decode_utf8(bytes)),
        Format::Markdown => Ok((formats::markdown::extract(&decode_utf8(bytes)), None)),
        Format::Text => Ok((formats::text::extract(&decode_utf8(bytes)), None)),
    }));
    let (blocks, pages) = match parsed {
        Ok(result) => result?,
        Err(payload) => {
            return Err(Error::Parse {
                format,
                message: format!("parser panicked: {}", panic_message(&payload)),
            })
        }
    };
    Ok(Document {
        source,
        format,
        doc_id,
        pages,
        blocks,
    })
}

/// Extract a document from a file, detecting the format from its extension.
pub fn extract_path(path: impl AsRef<Path>) -> Result<Document> {
    let path = path.as_ref();
    let format =
        Format::from_path(path).ok_or_else(|| Error::Unsupported(path.display().to_string()))?;
    let bytes = std::fs::read(path)?;
    extract_bytes(&bytes, format, path.display().to_string())
}

/// The outcome of ingesting one file.
#[derive(Debug)]
pub struct IngestResult {
    pub source: String,
    pub outcome: Result<Vec<Chunk>>,
}

/// Expand a list of files and directories into the supported files they
/// contain, sorted for deterministic output. Hidden files and directories are
/// skipped when walking a directory.
pub fn collect_files(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for input in inputs {
        if input.is_dir() {
            let walker = walkdir::WalkDir::new(input)
                .follow_links(true)
                .into_iter()
                .filter_entry(|e| {
                    e.depth() == 0
                        || !e
                            .file_name()
                            .to_str()
                            .map(|n| n.starts_with('.'))
                            .unwrap_or(false)
                });
            for entry in walker.flatten() {
                if entry.file_type().is_file() && Format::from_path(entry.path()).is_some() {
                    files.push(entry.into_path());
                }
            }
        } else {
            files.push(input.clone());
        }
    }
    files.sort();
    files.dedup();
    files
}

/// Extract and chunk many files in parallel. Directories are walked
/// recursively. Results come back in sorted path order, one per file; a
/// failure in one file never affects the others.
pub fn ingest_paths(inputs: &[PathBuf], opts: &ChunkOptions) -> Vec<IngestResult> {
    let files = collect_files(inputs);
    files
        .par_iter()
        .map(|path| IngestResult {
            source: path.display().to_string(),
            outcome: extract_path(path).map(|doc| chunk_document(&doc, opts)),
        })
        .collect()
}

fn decode_utf8(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// Collapse runs of whitespace into single spaces and trim.
pub(crate) fn normalize_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}
