#!/usr/bin/env python3
"""Fetch openly licensed (CC BY 4.0) neutron/gamma PSD datasets for DetForge Stage 5 validation.

Datasets (stored under git-ignored `validation/data/` — NOT committed to git):
  1. Zenodo 6611420 (ConceptDOI 10.5281/zenodo.6611419, CC BY 4.0):
     NE 213A and EJ-305 tagged-neutron PSD files (ONLY the 4 small *_PS_Tn.zip and
     *_PS_thresholds.zip files, ~1.8 MB total — NOT the 19.2 GB full archive).
  2. Zenodo 7754573 (DOI 10.5281/zenodo.7754573, CC BY 4.0, arXiv:2305.18242):
     Raw neutron/gamma radiation pulse signals (`Dataset.zip`, 206 MB,
     md5=04d57a04a8fd2221264de21fb6730bf5).

Security rule: This script NEVER executes any code/scripts found inside downloaded archives.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DATA_ROOT = REPO_ROOT / "validation" / "data"

ZENODO_6611420_FILES = [
    ("EJ305_DATA_PS_Tn.zip", "4c29ba0f5ab3d6293f19d953384f7a68"),
    ("NE213A_DATA_PS_Tn.zip", "e3e3c5461ae99463ae391fae6e7cacc3"),
    ("EJ305_DATA_PS_thresholds.zip", "a4922334bc8f1695e9f098b349ef31b4"),
    ("NE213A_DATA_PS_thresholds.zip", "ec13efc554b5d3590f0f469605a46a46"),
]

ZENODO_7754573_FILES = [
    ("Dataset.zip", "04d57a04a8fd2221264de21fb6730bf5"),
]


def download_and_hash(url: str, dst: Path, expected_md5: str | None = None) -> dict:
    dst.parent.mkdir(parents=True, exist_ok=True)
    if not dst.is_file():
        print(f"Downloading {url} -> {dst.name} ...")
        req = urllib.request.Request(url, headers={"User-Agent": "DetForge-Validation/1.0"})
        with urllib.request.urlopen(req, timeout=300) as resp, dst.open("wb") as out:
            while True:
                chunk = resp.read(1 << 20)
                if not chunk:
                    break
                out.write(chunk)
    h_sha = hashlib.sha256()
    h_md5 = hashlib.md5()
    size = 0
    with dst.open("rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            h_sha.update(chunk)
            h_md5.update(chunk)
            size += len(chunk)
    md5_hex = h_md5.hexdigest()
    sha_hex = h_sha.hexdigest()
    if expected_md5 and md5_hex.lower() != expected_md5.lower():
        raise RuntimeError(f"MD5 mismatch on {dst.name}: expected {expected_md5}, got {md5_hex}")
    print(f"[OK] {dst.name:34s} {size:>11d} B  sha256={sha_hex}")
    return {
        "filename": dst.name,
        "url": url,
        "bytes": size,
        "md5": md5_hex,
        "sha256": sha_hex,
        "accessed_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-7754573", action="store_true", help="Skip 206 MB Zenodo 7754573 download")
    args = ap.parse_args()

    out_661 = DATA_ROOT / "zenodo_6611420"
    prov_661 = {
        "doi": "10.5281/zenodo.6611420",
        "concept_doi": "10.5281/zenodo.6611419",
        "license": "CC-BY-4.0",
        "detectors": ["NE 213A", "EJ-305"],
        "files": [],
    }
    for fname, md5 in ZENODO_6611420_FILES:
        url = f"https://zenodo.org/api/records/6611420/files/{fname}/content"
        prov_661["files"].append(download_and_hash(url, out_661 / fname, md5))
    (out_661 / "PROVENANCE.json").write_text(json.dumps(prov_661, indent=2) + "\n", encoding="utf-8")

    if not args.skip_7754573:
        out_775 = DATA_ROOT / "zenodo_7754573"
        prov_775 = {
            "doi": "10.5281/zenodo.7754573",
            "paper": "arXiv:2305.18242",
            "license": "CC-BY-4.0",
            "files": [],
        }
        for fname, md5 in ZENODO_7754573_FILES:
            url = f"https://zenodo.org/api/records/7754573/files/{fname}/content"
            prov_775["files"].append(download_and_hash(url, out_775 / fname, md5))
        (out_775 / "PROVENANCE.json").write_text(json.dumps(prov_775, indent=2) + "\n", encoding="utf-8")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
