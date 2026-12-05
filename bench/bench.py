"""Benchmark ripdoc against pypdf on a synthetic PDF corpus.

    pip install ripdoc-rag pypdf reportlab
    python bench/bench.py --docs 200 --pages 10

The baseline is what many RAG tutorials do: pypdf page text, then a simple
fixed-size character splitter, single process. ripdoc does more work
(structure detection, header/footer removal, heading-aware chunking) and
still has to beat it.
"""

import argparse
import os
import random
import shutil
import tempfile
import time
from pathlib import Path

WORDS = (
    "retrieval augmented generation pipeline document parser chunk embedding vector "
    "index latency throughput model context window token budget table header footer "
    "section results method analysis dataset benchmark quality recall precision"
).split()


def make_corpus(root: Path, docs: int, pages: int) -> None:
    from reportlab.lib.pagesizes import letter
    from reportlab.pdfgen import canvas

    rng = random.Random(42)
    width, height = letter
    for d in range(docs):
        c = canvas.Canvas(str(root / f"doc_{d:04}.pdf"), pagesize=letter)
        for p in range(pages):
            c.setFont("Helvetica", 9)
            c.drawString(72, height - 40, f"Synthetic Report {d}")
            c.drawString(width / 2, 30, str(p + 1))
            y = height - 90
            c.setFont("Helvetica-Bold", 13)
            c.drawString(72, y, f"{p + 1} Section Title {p + 1}")
            y -= 26
            c.setFont("Helvetica", 10)
            while y > 70:
                line = " ".join(rng.choice(WORDS) for _ in range(13))
                c.drawString(72, y, line.capitalize() + ".")
                y -= 14
                if rng.random() < 0.15:
                    y -= 14
            c.showPage()
        c.save()


def baseline(files, chunk_chars=2000, overlap=250):
    from pypdf import PdfReader

    chunks = []
    for f in files:
        text = "\n".join(page.extract_text() or "" for page in PdfReader(f).pages)
        step = chunk_chars - overlap
        for i in range(0, max(len(text), 1), step):
            chunks.append(text[i : i + chunk_chars])
    return chunks


def timed(fn):
    start = time.perf_counter()
    result = fn()
    return result, time.perf_counter() - start


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--docs", type=int, default=200)
    ap.add_argument("--pages", type=int, default=10)
    args = ap.parse_args()

    import ripdoc

    root = Path(tempfile.mkdtemp(prefix="ripdoc-bench-"))
    try:
        print(f"generating {args.docs} PDFs x {args.pages} pages...")
        make_corpus(root, args.docs, args.pages)
        files = sorted(str(p) for p in root.glob("*.pdf"))
        total_pages = args.docs * args.pages

        runs = []
        chunks, t = timed(lambda: baseline(files))
        runs.append(("pypdf + char splitter (1 core)", t, len(chunks)))
        chunks, t = timed(lambda: ripdoc.ingest(files, threads=1))
        runs.append(("ripdoc (1 core)", t, len(chunks)))
        cores = os.cpu_count() or 1
        chunks, t = timed(lambda: ripdoc.ingest(files))
        runs.append((f"ripdoc ({cores} cores)", t, len(chunks)))

        base = runs[0][1]
        print(f"\n{total_pages} pages, {args.docs} files\n")
        print(f"{'pipeline':34} {'seconds':>8} {'pages/s':>9} {'speedup':>8} {'chunks':>7}")
        for name, t, n in runs:
            print(f"{name:34} {t:8.2f} {total_pages / t:9.0f} {base / t:7.1f}x {n:7}")
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    main()
