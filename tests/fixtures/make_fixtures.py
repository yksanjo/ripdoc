"""Regenerate the test fixtures. Requires reportlab and python-docx.

    pip install reportlab python-docx
    python tests/fixtures/make_fixtures.py
"""

from pathlib import Path

from docx import Document
from reportlab.lib.pagesizes import letter
from reportlab.pdfgen import canvas

HERE = Path(__file__).parent

SECTIONS = [
    ("1 Introduction", [
        "Retrieval augmented generation depends on clean input. When a parser "
        "loses structure, retrieval quality drops no matter how good the "
        "embedding model is.",
        "This report measures extraction speed and chunk quality across "
        "common document formats.",
    ]),
    ("2 Methods", [
        "We processed a corpus of reports, manuals and web pages. Each docu-",
        "ment was split into chunks of at most 512 tokens.",
    ]),
    ("2.1 Data Collection", [
        "Documents were collected from public sources and deduplicated by "
        "content hash before processing.",
    ]),
    ("3 Results", [
        "Structure-aware chunking kept every table row intact and never mixed "
        "two sections in a single chunk.",
    ]),
]


def make_pdf(path: Path) -> None:
    c = canvas.Canvas(str(path), pagesize=letter)
    width, height = letter
    page = 1
    for i, (heading, paras) in enumerate(SECTIONS):
        if i in (0, 2):
            if i:
                c.showPage()
                page += 1
            c.setFont("Helvetica", 9)
            c.drawString(72, height - 40, "ACME Research Report")
            c.drawString(width / 2, 30, str(page))
            y = height - 90
        c.setFont("Helvetica-Bold", 14)
        c.drawString(72, y, heading)
        y -= 28
        c.setFont("Helvetica", 11)
        for para in paras:
            words, line = para.split(), ""
            for w in words:
                if c.stringWidth(line + " " + w, "Helvetica", 11) > width - 144:
                    c.drawString(72, y, line)
                    y -= 15
                    line = w
                else:
                    line = (line + " " + w).strip()
            c.drawString(72, y, line)
            y -= 15
            if not para.endswith("-"):
                y -= 15
        y -= 10
    # A third page so running-header detection has enough evidence.
    c.showPage()
    c.setFont("Helvetica", 9)
    c.drawString(72, height - 40, "ACME Research Report")
    c.drawString(width / 2, 30, "3")
    c.setFont("Helvetica", 11)
    c.drawString(72, height - 90, "Appendix material is summarised here for completeness.")
    c.save()


def make_docx(path: Path) -> None:
    d = Document()
    d.add_heading("Product Guide", level=1)
    d.add_paragraph("ripdoc turns documents into retrieval-ready chunks.")
    d.add_heading("Installation", level=2)
    d.add_paragraph("Install with pip.", style="List Bullet")
    d.add_paragraph("Or build from source with cargo.", style="List Bullet")
    d.add_heading("Benchmarks", level=2)
    t = d.add_table(rows=3, cols=2)
    for r, (a, b) in enumerate([("Tool", "Files/s"), ("ripdoc", "fast"), ("baseline", "slow")]):
        t.cell(r, 0).text = a
        t.cell(r, 1).text = b
    d.add_paragraph("Numbers vary by hardware.")
    d.save(str(path))


HTML = """<!doctype html><html><head><title>Docs</title><script>var x=1;</script></head>
<body><nav><a href="/">Home</a> <a href="/docs">Docs</a></nav>
<main><h1>API Reference</h1><p>The <code>ingest</code> function processes files in parallel.</p>
<h2>Parameters</h2><ul><li><b>paths</b>: files or directories</li><li><b>max_tokens</b>: chunk budget</li></ul>
<h2>Example</h2><pre>chunks = ripdoc.ingest("docs/")</pre>
<table><tr><th>Option</th><th>Default</th></tr><tr><td>overlap</td><td>64</td></tr></table></main>
<footer>&copy; 2026 Example</footer></body></html>
"""

MARKDOWN = """---
title: Notes
---
# Field Notes

Chunking is the step where most RAG pipelines quietly lose quality.

## Observations

- Tables were flattened by naive parsers.
- Headers and footers repeated in every chunk.

## Next Steps

| Task | Owner |
|------|-------|
| Benchmark | Ana |
"""

TEXT = """Plain text files are split on blank lines.

Each paragraph becomes a block, and blocks are packed into chunks.
"""


if __name__ == "__main__":
    make_pdf(HERE / "report.pdf")
    make_docx(HERE / "guide.docx")
    (HERE / "api.html").write_text(HTML)
    (HERE / "notes.md").write_text(MARKDOWN)
    (HERE / "readme.txt").write_text(TEXT)
    (HERE / "broken.pdf").write_bytes(b"%PDF-1.4\nthis is not really a pdf\n")
    print("fixtures written to", HERE)
