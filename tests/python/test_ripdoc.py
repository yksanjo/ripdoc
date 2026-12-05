from pathlib import Path

import pytest

import ripdoc

FIXTURES = Path(__file__).resolve().parent.parent / "fixtures"


def test_extract_pdf_structure():
    doc = ripdoc.extract(FIXTURES / "report.pdf")
    assert doc["format"] == "pdf"
    assert doc["pages"] == 3
    headings = [b["text"] for b in doc["blocks"] if b["kind"] == "heading"]
    assert headings == ["1 Introduction", "2 Methods", "2.1 Data Collection", "3 Results"]


def test_ingest_directory_skips_broken_file_with_warning():
    with pytest.warns(UserWarning, match="broken.pdf"):
        chunks = ripdoc.ingest(str(FIXTURES))
    sources = {Path(c["source"]).name for c in chunks}
    assert sources == {"api.html", "guide.docx", "notes.md", "readme.txt", "report.pdf"}
    first = chunks[0]
    assert set(first) == {"doc_id", "source", "index", "text", "heading_path", "page_start", "page_end", "n_tokens"}


def test_ingest_raise_mode():
    with pytest.raises(ripdoc.RipdocError, match="broken.pdf"):
        ripdoc.ingest([FIXTURES / "broken.pdf"], on_error="raise")


def test_ingest_ignore_mode_and_threads():
    chunks = ripdoc.ingest([FIXTURES / "broken.pdf", FIXTURES / "notes.md"], on_error="ignore", threads=1)
    assert all(c["source"].endswith("notes.md") for c in chunks)


def test_bad_on_error_value():
    with pytest.raises(ValueError):
        ripdoc.ingest(str(FIXTURES), on_error="explode")


def test_chunk_text_respects_budget():
    text = "\n\n".join(f"Paragraph {i} has some words in it." for i in range(200))
    chunks = ripdoc.chunk_text(text, max_tokens=100, overlap=10)
    assert len(chunks) > 5
    assert all(ripdoc.approx_tokens(c) <= 100 for c in chunks)


def test_page_numbers_on_chunks():
    chunks = ripdoc.ingest(FIXTURES / "report.pdf")
    assert chunks[0]["page_start"] == 1
    assert chunks[-1]["page_end"] == 3


def test_missing_file():
    with pytest.raises(ripdoc.RipdocError):
        ripdoc.extract(FIXTURES / "nope.pdf")
