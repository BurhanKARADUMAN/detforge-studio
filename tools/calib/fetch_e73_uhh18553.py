"""download the small open subset of Hamburg ZFDM record 18553 (uhhfdm.18553).

Record 10.25592/uhhfdm.18553 (Neumann, Antonello, Brinkmann, Garutti, Schwandt;
CC BY 4.0) backs JINST 21 C05024 "Effect of increased DCR on the detection of
MIPs with SiPMs". The raw HDF5 files are 0.7-2.0 GB each (large download, needs
a K decision), so only the small figure-data CSVs, the I-V files and README.pdf
(~0.8 MB total) are fetched here, via fetch_allowed.py per.

Usage: py -I tools/calib/fetch_e73_uhh18553.py
"""
import hashlib
import subprocess
import sys
from pathlib import Path

FETCH = "C:/Users/burha/Documents/ai-orchestrator/tools/fetch_allowed.py"
PY = sys.executable
BASE = "https://www.fdr.uni-hamburg.de/record/18553/files/"
DEST = Path("C:/Users/burha/detforge-agent/calibration/cache/uhh_sipm_dcr_mip")

FILES = [f"Fig{a}{b}.csv" for a in "2345" for b in "ab"] + [
    "9766_1_m20_LEDoff_2025-04-15_1.iv",
    "9766_2_m20_LEDoff_2025-04-15_1.iv",
    "9766_5_m20_LEDoff_2025-04-29_1.iv",
    "README.pdf",
]


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    DEST.mkdir(parents=True, exist_ok=True)
    for name in FILES:
        target = DEST / name
        if target.exists():
            print("skip", name, target.stat().st_size, sha256(target))
            continue
        r = subprocess.run([PY, "-I", FETCH, BASE + name + "?download=1", str(target)])
        if r.returncode != 0:
            print("FAIL", name)
            return 1
        print("ok", name, target.stat().st_size, sha256(target))
    return 0


if __name__ == "__main__":
    sys.exit(main())