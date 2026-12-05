# ripdoc

**Fast document extraction and structure-aware chunking for RAG pipelines.** Written in Rust, usable from Python.

![ripdoc vs pypdf + a fixed-size splitter on 200 PDFs](https://raw.githubusercontent.com/yksanjo/ripdoc/main/demo/ripdoc-demo.gif)

<sub>Recorded in CI (`.github/workflows/demo.yml`) on a GitHub Actions runner: 200 synthetic PDFs, ripdoc on all cores vs pypdf in one process. For single-core numbers see [Benchmark](#benchmark).</sub>

Most RAG quality problems start before the first query: parsers flatten tables, page headers repeat in every chunk, and fixed-size splitters cut sections in half. ripdoc turns PDFs, Word files, HTML, Markdown and text into clean, retrieval-ready chunks, and does it several times faster than the usual Python pipeline.

```python
import ripdoc

chunks = ripdoc.ingest("docs/", max_tokens=512)
chunks[0]
# {'doc_id': '3f9a1c...', 'source': 'docs/report.pdf', 'index': 0,
#  'text': '1 Introduction\n\nRetrieval augmented generation depends on ...',
#  'heading_path': ['1 Introduction'], 'page_start': 1, 'page_end': 1, 'n_tokens': 61}
```

## Benchmark

200 synthetic PDFs, 2,000 pages, on a 2-core cloud VM (`python bench/bench.py`):

| pipeline | seconds | pages/s | speedup |
|---|---:|---:|---:|
| pypdf + fixed-size splitter (1 core) | 5.99 | 334 | 1.0x |
| ripdoc (1 core) | 1.47 | 1,361 | **4.1x** |
| ripdoc (2 cores) | 0.74 | 2,717 | **8.1x** |

ripdoc does *more* work than the baseline (structure detection, header and footer removal, heading-aware chunking) and still wins. It scales with cores because the work runs in Rust with the GIL released. Run the script on your own hardware and documents; numbers vary.

## What it does

**Extraction** turns each file into typed blocks (heading, paragraph, list item, table, code) with page numbers:

| Format | Notes |
|---|---|
| PDF | Paragraphs rebuilt from layout, hyphenation repaired ("infor-/mation" → "information"), running headers/footers and page numbers removed, numbered/caps/title-case headings detected |
| DOCX | Streams `document.xml` without a DOM; heading levels from styles (including custom ones), bullets, tables as `cell \| cell` rows, deleted tracked changes ignored |
| HTML | Skips nav, footers, scripts, forms and hidden elements; keeps headings, lists, code and tables |
| Markdown | Headings, fenced code, lists, pipe tables; front matter dropped, links reduced to their text |
| Text | Paragraphs and list items |

**Chunking** packs blocks into chunks that:

1. never cross a section heading,
2. keep paragraphs, list items and tables whole when they fit,
3. split oversized blocks at sentence boundaries, then word boundaries,
4. repeat trailing context (sentence-aligned) when a section spills over, and
5. carry their `heading_path` (and optionally a breadcrumb prefix) so retrieval keeps context.

Every chunk gets a `doc_id` (BLAKE3 content hash), so identical files dedupe for free. One broken file never sinks a batch: its error is reported and the rest carry on.

## Install

```bash
pip install ripdoc-rag        # Python package, imported as `ripdoc`
cargo install ripdoc-cli     # the `ripdoc` CLI
```

Prebuilt `ripdoc` binaries for Linux, macOS and Windows are attached to each [GitHub release](https://github.com/yksanjo/ripdoc/releases). Wheels are abi3, so one wheel covers Python 3.9+.

From source (needs Rust 1.80+):

```bash
pip install maturin && maturin develop --release
cargo install --path crates/ripdoc-cli
```

## Python API

```python
ripdoc.ingest(paths, max_tokens=512, overlap=64, include_headings=False,
              threads=None, on_error="warn")   # -> list[Chunk]
ripdoc.extract(path)                           # -> Document with blocks
ripdoc.chunk_text(text, max_tokens=512, overlap=64)  # -> list[str]
ripdoc.approx_tokens(text)                     # -> int
```

`paths` can be a file, a directory (searched recursively) or a list of either. `on_error` is `"warn"`, `"raise"` or `"ignore"`. Type stubs are included.

Drop into an existing pipeline, for example with LangChain:

```python
from langchain_core.documents import Document
docs = [Document(page_content=c["text"], metadata={k: v for k, v in c.items() if k != "text"})
        for c in ripdoc.ingest("docs/")]
```

## CLI

```bash
ripdoc ingest docs/ -o chunks.jsonl --max-tokens 512 --overlap 64
# ripdoc: 6 files → 14 chunks (~358 tokens) in 0.02s · 310 files/s · 1 failed · 0 empty

ripdoc extract report.pdf            # structure as Markdown (or --format json|text)
ripdoc chunk report.pdf --max-tokens 256   # preview chunk boundaries
```

## Rust API

```rust
use ripdoc_core::{ingest_paths, extract_path, chunk_document, ChunkOptions};

let doc = extract_path("report.pdf")?;
let chunks = chunk_document(&doc, &ChunkOptions::default());
```

## Limitations

- **Token counts are approximate** (max of words and chars/4), within about 10-15% of real tokenizers on English prose. Leave headroom or re-count with your model's tokenizer.
- **Scanned PDFs have no text layer.** ripdoc reports them as empty; run OCR first.
- **PDF tables** come out as lines of text, since PDFs don't store table structure. DOCX, HTML and Markdown tables are preserved.
- Multi-column PDF layouts may interleave columns.
- PDF structure is rebuilt with heuristics: short Title Case or ALL-CAPS lines can be mistaken for headings, and a short line that genuinely repeats at the top or bottom of most pages is treated as a running header and dropped. Use `ripdoc extract` to check how a document comes out.

## Development

```bash
cargo test                                   # Rust unit + fixture tests
maturin develop && pytest tests/python       # Python tests
python tests/fixtures/make_fixtures.py       # regenerate fixtures (reportlab, python-docx)
python bench/bench.py --docs 200 --pages 10  # benchmark
```

Layout: `crates/ripdoc-core` (library), `crates/ripdoc-cli` (binary), `crates/ripdoc-py` (PyO3 bindings), `python/ripdoc` (package and stubs).

## Roadmap

- Exact tokenizer option (tiktoken / Hugging Face `tokenizers`)
- PDF table detection from text positions
- PPTX, EPUB and XLSX
- Streaming output for corpora larger than memory
- Optional OCR hook for scanned pages

## License

MIT OR Apache-2.0
