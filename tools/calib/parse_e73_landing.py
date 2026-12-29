"""parse the RERO/ZFDM landing page (uhhfdm.18553) for file sizes.

Reads target/e73_search/uhh18553_landing.html and prints a filename -> size
mapping so the small CSV/README subset can be identified before download.
"""
import re
import sys
from pathlib import Path


def main() -> int:
    root = Path(__file__).resolve().parents[2]
    path = (
        Path(sys.argv[1])
        if len(sys.argv) > 1
        else root / "target" / "e73_search" / "uhh18553_landing.html"
    )
    with open(path, encoding="utf-8", errors="replace") as fh:
        t = fh.read()
    rows = re.findall(
        r'class="filename" href="/record/18553/files/([^"?]+)\?download=1">[^<]*</a>.*?'
        r'md5:([0-9a-f]{32}).*?class="nowrap">([0-9.,]+\s*[kKmMgG][Bb])</td>',
        t,
        re.S,
    )
    for name, md5, size in rows:
        print(name, "|", md5, "|", size)
    return 0


if __name__ == "__main__":
    sys.exit(main())