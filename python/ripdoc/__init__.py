"""Fast document extraction and structure-aware chunking for RAG pipelines.

>>> import ripdoc
>>> chunks = ripdoc.ingest("docs/", max_tokens=512)
>>> chunks[0]["text"], chunks[0]["heading_path"]
"""

from ._ripdoc import (
    RipdocError,
    __version__,
    approx_tokens,
    chunk_text,
    extract,
    ingest,
)

__all__ = [
    "RipdocError",
    "__version__",
    "approx_tokens",
    "chunk_text",
    "extract",
    "ingest",
]
