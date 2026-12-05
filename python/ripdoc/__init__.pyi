import os
from typing import List, Literal, Optional, Sequence, TypedDict, Union

__version__: str

StrPath = Union[str, os.PathLike[str]]

class RipdocError(Exception): ...

class Block(TypedDict):
    kind: Literal["heading", "paragraph", "list_item", "table", "code"]
    text: str
    level: Optional[int]
    page: Optional[int]

class Document(TypedDict):
    source: str
    format: Literal["pdf", "docx", "html", "markdown", "text"]
    doc_id: str
    pages: Optional[int]
    blocks: List[Block]

class Chunk(TypedDict):
    doc_id: str
    source: str
    index: int
    text: str
    heading_path: List[str]
    page_start: Optional[int]
    page_end: Optional[int]
    n_tokens: int

def extract(path: StrPath) -> Document:
    """Extract one file (pdf, docx, html, md, txt) into structured blocks."""

def ingest(
    paths: Union[StrPath, Sequence[StrPath]],
    max_tokens: int = 512,
    overlap: int = 64,
    include_headings: bool = False,
    threads: Optional[int] = None,
    on_error: Literal["warn", "raise", "ignore"] = "warn",
) -> List[Chunk]:
    """Extract and chunk files and directories in parallel (GIL released)."""

def chunk_text(text: str, max_tokens: int = 512, overlap: int = 64) -> List[str]:
    """Chunk a string you already have; paragraphs are separated by blank lines."""

def approx_tokens(text: str) -> int:
    """Approximate LLM token count: max(words, chars / 4)."""
