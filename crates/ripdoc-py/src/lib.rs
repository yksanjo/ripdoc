//! Python bindings. Heavy work runs with the GIL released, across all cores.

use std::path::PathBuf;

use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyUserWarning, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString};
use ripdoc_core::{self as core, Block, BlockKind, Chunk, ChunkOptions, Document};

create_exception!(
    _ripdoc,
    RipdocError,
    PyException,
    "Raised when a document can't be extracted."
);

fn to_py_err(e: core::Error) -> PyErr {
    RipdocError::new_err(e.to_string())
}

fn block_dict<'py>(py: Python<'py>, b: &Block) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    let (kind, level) = match &b.kind {
        BlockKind::Heading { level } => ("heading", Some(*level)),
        BlockKind::Paragraph => ("paragraph", None),
        BlockKind::ListItem => ("list_item", None),
        BlockKind::Table => ("table", None),
        BlockKind::Code => ("code", None),
    };
    d.set_item("kind", kind)?;
    d.set_item("text", &b.text)?;
    d.set_item("level", level)?;
    d.set_item("page", b.page)?;
    Ok(d)
}

fn doc_dict<'py>(py: Python<'py>, doc: &Document) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    d.set_item("source", &doc.source)?;
    d.set_item("format", doc.format.as_str())?;
    d.set_item("doc_id", &doc.doc_id)?;
    d.set_item("pages", doc.pages)?;
    let blocks = PyList::empty(py);
    for b in &doc.blocks {
        blocks.append(block_dict(py, b)?)?;
    }
    d.set_item("blocks", blocks)?;
    Ok(d)
}

fn chunk_dict<'py>(py: Python<'py>, c: &Chunk) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    d.set_item("doc_id", &c.doc_id)?;
    d.set_item("source", &c.source)?;
    d.set_item("index", c.index)?;
    d.set_item("text", &c.text)?;
    d.set_item("heading_path", &c.heading_path)?;
    d.set_item("page_start", c.page_start)?;
    d.set_item("page_end", c.page_end)?;
    d.set_item("n_tokens", c.n_tokens)?;
    Ok(d)
}

fn paths_arg(paths: &Bound<'_, PyAny>) -> PyResult<Vec<PathBuf>> {
    if paths.is_instance_of::<PyString>() || paths.hasattr("__fspath__")? {
        return Ok(vec![paths.extract::<PathBuf>()?]);
    }
    paths.extract::<Vec<PathBuf>>()
}

/// Extract one file into its structure.
///
/// Returns a dict with ``source``, ``format``, ``doc_id``, ``pages`` and
/// ``blocks`` (each block has ``kind``, ``text``, ``level`` and ``page``).
#[pyfunction]
fn extract<'py>(py: Python<'py>, path: PathBuf) -> PyResult<Bound<'py, PyDict>> {
    let doc = py.detach(|| core::extract_path(&path)).map_err(to_py_err)?;
    doc_dict(py, &doc)
}

/// Extract and chunk files and/or directories in parallel.
///
/// Returns a flat list of chunk dicts in sorted path order. ``on_error``
/// controls files that fail: ``"warn"`` (default) skips them with a
/// warning, ``"raise"`` raises :class:`RipdocError`, ``"ignore"`` skips them
/// silently.
#[pyfunction]
#[pyo3(signature = (paths, max_tokens=512, overlap=64, include_headings=false, threads=None, on_error="warn"))]
fn ingest<'py>(
    py: Python<'py>,
    paths: &Bound<'py, PyAny>,
    max_tokens: usize,
    overlap: usize,
    include_headings: bool,
    threads: Option<usize>,
    on_error: &str,
) -> PyResult<Bound<'py, PyList>> {
    if !matches!(on_error, "warn" | "raise" | "ignore") {
        return Err(PyValueError::new_err(
            "on_error must be 'warn', 'raise' or 'ignore'",
        ));
    }
    let inputs = paths_arg(paths)?;
    let opts = ChunkOptions {
        max_tokens,
        overlap_tokens: overlap,
        include_headings,
    };
    let results = py.detach(|| match threads {
        Some(n) => match rayon::ThreadPoolBuilder::new()
            .num_threads(n.max(1))
            .build()
        {
            Ok(pool) => pool.install(|| core::ingest_paths(&inputs, &opts)),
            Err(_) => core::ingest_paths(&inputs, &opts),
        },
        None => core::ingest_paths(&inputs, &opts),
    });

    let out = PyList::empty(py);
    let mut errors = Vec::new();
    for r in &results {
        match &r.outcome {
            Ok(chunks) => {
                for c in chunks {
                    out.append(chunk_dict(py, c)?)?;
                }
            }
            Err(e) => errors.push(format!("{}: {e}", r.source)),
        }
    }
    if !errors.is_empty() {
        match on_error {
            "raise" => return Err(RipdocError::new_err(errors.join("\n"))),
            "warn" => {
                for e in &errors {
                    let msg =
                        std::ffi::CString::new(format!("ripdoc skipped {e}")).unwrap_or_default();
                    PyErr::warn(py, &py.get_type::<PyUserWarning>(), &msg, 1)?;
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Chunk a string you already have (paragraphs separated by blank lines).
#[pyfunction]
#[pyo3(signature = (text, max_tokens=512, overlap=64))]
fn chunk_text(py: Python<'_>, text: String, max_tokens: usize, overlap: usize) -> Vec<String> {
    let opts = ChunkOptions {
        max_tokens,
        overlap_tokens: overlap,
        include_headings: false,
    };
    py.detach(|| core::chunk_text(&text, &opts))
}

/// Approximate LLM token count (max of words and chars/4).
#[pyfunction]
fn approx_tokens(text: &str) -> usize {
    core::approx_tokens(text)
}

#[pymodule]
fn _ripdoc(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(extract, m)?)?;
    m.add_function(wrap_pyfunction!(ingest, m)?)?;
    m.add_function(wrap_pyfunction!(chunk_text, m)?)?;
    m.add_function(wrap_pyfunction!(approx_tokens, m)?)?;
    m.add("RipdocError", m.py().get_type::<RipdocError>())?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
