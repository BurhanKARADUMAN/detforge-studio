#!/usr/bin/env python3
"""Fetch the CV1-A dataset (Round 3 pre-registration) into the git-ignored `validation/data/`.

Dataset: Zenodo 22799602, DOI 10.5281/zenodo.22799602, licence CC-BY-4.0.
"Germanium energy spectra from a Th-228 source measurement at HADES" (BEGe B00000B).
Criteria are locked in `validation/PRE_REGISTERED_CRITERIA_R3.md` (section CV1-A) BEFORE this
script is run; the downloaded counts must not be used to change any threshold or window.

Total size is about 16 kB (two CSV files + README). Data is NOT committed to git.

Safety rules:
  * Only https://zenodo.org is contacted; every redirect hop must stay on zenodo.org.
  * Each file is verified against the md5 published in the Zenodo record metadata.
  * Nothing inside the downloaded files is executed.

Usage:  python scripts/fetch_hades_th228.py [--out DIR]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import urlparse

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = REPO_ROOT / "validation" / "data" / "zenodo_22799602"

RECORD_ID = "22799602"
DOI = "10.5281/zenodo.22799602"
LICENSE = "CC-BY-4.0"

# (filename, md5 from Zenodo record metadata, expected size in bytes or None)
FILES = [
    ("README.md", "5f532ffc854d7c50cf6f758c5e8f784f", None),
    ("hades-th228-source-run.csv", "2ca3201649cfa030d597d7280963842b", 9642),
    ("hades-background-run.csv", "b6d3f1e12b0b88248b73f7ee46e280cf", 6647),
]

# SHA-256 pins. README value was recorded in CV.1 (before any model run). The CSV pins are None
# until the first download (CV.2); the runner then records the observed SHA-256 in PROVENANCE.json
# (md5 from the Zenodo record still guards the content).
SHA256_PINS = {
    "README.md": "5523eb84e1e5f2828c255800e6266941a4ced782cdc481171f4bddf18ade33d2",
    "hades-th228-source-run.csv": "0d8b596446ba516e4d5d2e05c64ee428b4b319123041353775c04dcdd00133bd",
    "hades-background-run.csv": "5608e2be711a56bb078ff2024fad5c38d5236d36a1fc85316a9351dfcef47989",
}

ALLOWED_HOST = "zenodo.org"
MAX_BYTES = 1 << 20  # 1 MiB hard cap per file; the record is ~16 kB in total


def _allowed(url: str) -> bool:
    u = urlparse(url)
    host = (u.hostname or "").lower()
    return u.scheme == "https" and (host == ALLOWED_HOST or host.endswith("." + ALLOWED_HOST))


class _Guard(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not _allowed(newurl):
            raise urllib.error.URLError(f"redirect to non-allowed host refused: {newurl}")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def _download(url: str, dst: Path) -> bytes:
    if not _allowed(url):
        raise ValueError(f"non-allowed URL: {url}")
    req = urllib.request.Request(url, headers={"User-Agent": "DetForge-Validation/1.0"})
    with urllib.request.build_opener(_Guard).open(req, timeout=60) as resp:
        body = resp.read(MAX_BYTES + 1)
    if len(body) > MAX_BYTES:
        raise RuntimeError(f"{dst.name}: larger than {MAX_BYTES} B cap, refusing")
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(body)
    return body


def fetch(out_dir: Path) -> dict:
    prov = {
        "doi": DOI,
        "record": f"https://zenodo.org/records/{RECORD_ID}",
        "license": LICENSE,
        "pre_registration": "validation/PRE_REGISTERED_CRITERIA_R3.md#cv1-a",
        "files": [],
    }
    for name, md5_expected, size_expected in FILES:
        dst = out_dir / name
        url = f"https://zenodo.org/api/records/{RECORD_ID}/files/{name}/content"
        body = dst.read_bytes() if dst.is_file() else _download(url, dst)
        md5 = hashlib.md5(body).hexdigest()
        if md5 != md5_expected:
            dst.unlink(missing_ok=True)
            raise RuntimeError(f"{name}: md5 mismatch (expected {md5_expected}, got {md5})")
        if size_expected is not None and len(body) != size_expected:
            raise RuntimeError(f"{name}: size {len(body)} B != expected {size_expected} B")
        sha = hashlib.sha256(body).hexdigest()
        pin = SHA256_PINS.get(name)
        if pin is not None and sha != pin:
            dst.unlink(missing_ok=True)
            raise RuntimeError(f"{name}: sha256 mismatch (expected {pin}, got {sha})")
        print(f"[OK] {name:30s} {len(body):>7d} B  sha256={sha}")
        prov["files"].append({
            "filename": name,
            "url": url,
            "bytes": len(body),
            "md5": md5,
            "sha256": sha,
        })
    prov["accessed_utc"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    (out_dir / "PROVENANCE.json").write_text(json.dumps(prov, indent=2) + "\n", encoding="utf-8")
    return prov


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT, help="output directory (git-ignored)")
    args = ap.parse_args()
    fetch(args.out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
