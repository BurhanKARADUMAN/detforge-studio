"""naive PDF text extraction (no third-party libs).

Decompresses FlateDecode streams and pulls text out of Tj/TJ operators. Good
enough for reading record READMEs and paper metadata tables; not a full PDF
parser. Usage: py -I tools/calib/pdf_text.py <file.pdf> [max_chars]
"""
import re
import sys
import zlib


def streams(data: bytes):
    for m in re.finditer(rb"stream\r?\n", data):
        start = m.end()
        end = data.find(b"endstream", start)
        if end < 0:
            continue
        raw = data[start:end].rstrip(b"\r\n")
        try:
            yield zlib.decompress(raw)
        except zlib.error:
            pass


def text_of(stream: bytes) -> str:
    out = []
    # strings inside ( ) with escapes, and [ ... ] TJ arrays
    for m in re.finditer(rb"\(((?:[^()\\]|\\.)*)\)\s*Tj|\[((?:[^\[\]]|\\.)*)\]\s*TJ", stream):
        if m.group(1) is not None:
            out.append(m.group(1))
        else:
            parts = re.findall(rb"\(((?:[^()\\]|\\.)*)\)|(-?[0-9.]+)", m.group(2))
            for s, num in parts:
                if s:
                    out.append(s)
    txt = b" ".join(out)
    txt = txt.replace(b"\\(", b"(").replace(b"\\)", b")").replace(b"\\\\", b"\\")
    txt = re.sub(rb"\\[0-7]{1,3}", b" ", txt)
    return txt.decode("latin-1", errors="replace")


def main() -> int:
    path = sys.argv[1]
    limit = int(sys.argv[2]) if len(sys.argv) > 2 else 20000
    with open(path, "rb") as fh:
        data = fh.read()
    chunks = []
    for s in streams(data):
        t = text_of(s)
        if t.strip():
            chunks.append(t)
    full = "\n".join(chunks)
    full = re.sub(r"[ \t]+", " ", full)
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    print(full[:limit])
    return 0


if __name__ == "__main__":
    sys.exit(main())