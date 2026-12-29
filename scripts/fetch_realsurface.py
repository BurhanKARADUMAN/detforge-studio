#!/usr/bin/env python3
"""Download and verify Geant4 RealSurface 2.2 optical surface LUT dataset (~126 MB).

Official source:
  URL:     https://cern.ch/geant4-data/datasets/G4RealSurface.2.2.tar.gz
  Version: RealSurface 2.2 (Geant4 11.2.2)
  MD5:     ea8f1cfa8d8aafd64b71fb30b3e8a6d9 (from Geant4 v11.2.2 G4DatasetDefinitions.cmake)
  License: Geant4 Software License (https://cern.ch/geant4/license) — NOT redistributed in git.

Extracts files into `data/RealSurface2.2/` (git-ignored) and writes `PROVENANCE.json` with
both MD5 and SHA-256 verification.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import tarfile
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

URL = "https://cern.ch/geant4-data/datasets/G4RealSurface.2.2.tar.gz"
EXPECTED_MD5 = "ea8f1cfa8d8aafd64b71fb30b3e8a6d9"
EXPECTED_SHA256 = "9954dee0012f5331267f783690e912e72db5bf52ea9babecd12ea22282176820"

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_DATA_DIR = REPO_ROOT / "data"


def sha256_and_md5(path: Path) -> tuple[str, str, int]:
    h_sha = hashlib.sha256()
    h_md5 = hashlib.md5()
    size = 0
    with path.open("rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            h_sha.update(chunk)
            h_md5.update(chunk)
            size += len(chunk)
    return h_sha.hexdigest(), h_md5.hexdigest(), size


def main() -> int:
    ap = argparse.ArgumentParser(description="Fetch Geant4 RealSurface 2.2 DAVIS LUT data.")
    ap.add_argument("--dest", type=Path, default=DEFAULT_DATA_DIR, help="Parent data directory")
    ap.add_argument("--keep-archive", action="store_true", help="Keep downloaded .tar.gz archive")
    args = ap.parse_args()

    dest_dir: Path = args.dest
    dest_dir.mkdir(parents=True, exist_ok=True)
    target_dir = dest_dir / "RealSurface2.2"
    archive = dest_dir / "G4RealSurface.2.2.tar.gz"

    if (target_dir / "PolishedESR_LUT.z").is_file() and (target_dir / "RoughTeflon_LUT.z").is_file():
        print(f"RealSurface2.2 already present at {target_dir}")
        return 0

    print(f"Downloading {URL} (~126 MB) -> {archive} ...")
    req = urllib.request.Request(URL, headers={"User-Agent": "DetForge-Studio/1.0"})
    with urllib.request.urlopen(req, timeout=180) as resp, archive.open("wb") as out:
        while True:
            chunk = resp.read(1 << 20)
            if not chunk:
                break
            out.write(chunk)

    sha256_hex, md5_hex, size = sha256_and_md5(archive)
    print(f"Downloaded {size} bytes | MD5={md5_hex} | SHA256={sha256_hex}")
    if md5_hex.lower() != EXPECTED_MD5.lower():
        print(
            f"ERROR: MD5 mismatch! Expected {EXPECTED_MD5}, got {md5_hex}",
            file=sys.stderr,
        )
        return 2
    if sha256_hex.lower() != EXPECTED_SHA256.lower():
        print(
            f"ERROR: SHA-256 mismatch! Expected {EXPECTED_SHA256}, got {sha256_hex}",
            file=sys.stderr,
        )
        return 2

    print(f"Extracting safe members into {dest_dir} ...")
    with tarfile.open(archive, "r:gz") as tf:
        for member in tf.getmembers():
            p = Path(member.name)
            if p.is_absolute() or ".." in p.parts:
                raise RuntimeError(f"Unsafe tar member path: {member.name}")
        tf.extractall(dest_dir, filter="data")

    if not (target_dir / "PolishedESR_LUT.z").is_file():
        print(f"ERROR: Expected {target_dir / 'PolishedESR_LUT.z'} after extract.", file=sys.stderr)
        return 2

    prov = {
        "dataset": "Geant4 RealSurface 2.2 (DAVIS LUT)",
        "url": URL,
        "license": "Geant4 Software License (https://cern.ch/geant4/license)",
        "accessed_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "archive_bytes": size,
        "archive_md5": md5_hex,
        "archive_sha256": sha256_hex,
        "scope_note": "DAVIS LUTs in RealSurface 2.2 were measured/computed for LSO/LYSO surfaces (n=1.82).",
    }
    (target_dir / "PROVENANCE.json").write_text(json.dumps(prov, indent=2) + "\n", encoding="utf-8")
    if not args.keep_archive:
        archive.unlink(missing_ok=True)
    print(f"OK: Geant4 RealSurface 2.2 ready at {target_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
