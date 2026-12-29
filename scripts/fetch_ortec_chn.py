#!/usr/bin/env python3
"""Download open-licensed (CC-BY-4.0) real ORTEC DSPEC-PRO HPGe .Chn spectra
from Zenodo record 25331567 for binary ORTEC .chn parser validation.

Downloaded data is placed under validation/data/ortec_chn/ (git-ignored) with
full URL, DOI, license, access date, byte size, MD5, and SHA-256 provenance.
No Python scripts inside the downloaded archive are ever executed.
"""

from __future__ import annotations

import hashlib
import json
import sys
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

RECORD_ID = 25331567
DOI = "10.5281/zenodo.25331567"
LICENSE = "CC-BY-4.0"
URL = (
    "https://zenodo.org/api/records/25331567/files/"
    "Gamma%20Spectra%20and%20Analysis%20Code%20for%20Instrumental%20Neutron%20"
    "Activation%20Analysis%20of%20Soils%20from%20Rio%20de%20Janeiro.zip/content"
)
FILENAME = "zenodo_25331567_rio_soils.zip"
EXPECTED_MD5 = "e2d1cb0e3b77397936ca19bdf0fc23c9"
EXPECTED_SHA256 = "adcbf21b57cc55e5e47afc3d39740b8ed4c4fef358cfac05407d527d35162483"


def main() -> int:
    repo_root = Path(__file__).resolve().parent.parent
    out_dir = repo_root / "validation" / "data" / "ortec_chn"
    out_dir.mkdir(parents=True, exist_ok=True)
    dest = out_dir / FILENAME

    if not dest.is_file():
        print(f"Downloading {URL} -> {dest} ...")
        req = urllib.request.Request(URL, headers={"User-Agent": "DetForge-Validation/1.0"})
        with urllib.request.urlopen(req, timeout=60) as resp:
            data = resp.read()
        dest.write_bytes(data)
    else:
        data = dest.read_bytes()

    md5 = hashlib.md5(data).hexdigest()
    sha256 = hashlib.sha256(data).hexdigest()
    if md5 != EXPECTED_MD5 or sha256 != EXPECTED_SHA256:
        print(
            f"[FAIL] Checksum mismatch for {dest}: md5={md5} sha256={sha256}",
            file=sys.stderr,
        )
        return 1

    prov = {
        "record_id": RECORD_ID,
        "doi": DOI,
        "url": URL,
        "license": LICENSE,
        "accessed_utc": datetime.now(timezone.utc).isoformat(),
        "filename": FILENAME,
        "bytes": len(data),
        "md5": md5,
        "sha256": sha256,
        "notes": "22 real ORTEC DSPEC-PRO SN 6181113 16384-channel HPGe .Chn spectra; archive code is never executed.",
    }
    (out_dir / "PROVENANCE.json").write_text(json.dumps(prov, indent=2), encoding="utf-8")
    print(f"[OK] {FILENAME}  {len(data)} B  md5={md5}  sha256={sha256}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
