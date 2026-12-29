#!/usr/bin/env python3
"""Fetch JRC Plutonium CdZnTe gamma-ray spectra dataset (DOI 10.2905/JRC.VB9VP18, CC BY 4.0).

Source metadata (verified via DataCite & data.europa.eu):
  DOI:      10.2905/JRC.VB9VP18
  Record:   https://data.jrc.ec.europa.eu/dataset/7aa3c096-e245-44b3-9a03-63798f58cb56
  Download: https://research-data.ec.europa.eu/records/xtx50-6f130/latest
  FTP:      https://jeodpp.jrc.ec.europa.eu/ftp/jrc-opendata/UPu-Gamma/
  License:  CC-BY-4.0 (Creative Commons Attribution 4.0 International)

Note: Do NOT commit downloaded raw spectra unless redistribution policy and size limits are
verified. This script downloads into `validation/data/jrc_czt/` and records SHA-256 checksums.
"""

from __future__ import annotations

import hashlib
import json
import sys
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

RECORD_API = "https://research-data.ec.europa.eu/api/records/xtx50-6f130"
LANDING_URL = "https://data.jrc.ec.europa.eu/dataset/7aa3c096-e245-44b3-9a03-63798f58cb56"
OUT_DIR = Path(__file__).resolve().parent.parent / "validation" / "data" / "jrc_czt"


def main() -> int:
    req = urllib.request.Request(
        RECORD_API,
        headers={"User-Agent": "DetForge-Validation/1.0", "Accept": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            final_url = resp.geturl()
            raw = resp.read()
    except Exception as exc:
        print(f"ERROR: Could not contact JRC repository: {exc}", file=sys.stderr)
        return 2

    if "temporary-unavailability" in final_url or raw.lstrip().startswith(b"<!DOCTYPE html"):
        print(
            f"UNAVAILABLE: JRC portal redirected to {final_url} "
            "(maintenance outage reported by EC Joint Research Centre).",
            file=sys.stderr,
        )
        return 3

    meta = json.loads(raw.decode("utf-8"))
    entries = meta.get("files", {}).get("entries", {})
    if not entries:
        print("ERROR: No file entries listed in JRC record JSON.", file=sys.stderr)
        return 2

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    manifest = {
        "doi": "10.2905/JRC.VB9VP18",
        "landing_url": LANDING_URL,
        "license": "CC-BY-4.0",
        "accessed_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "files": [],
    }
    for fname, info in entries.items():
        dl_url = info.get("links", {}).get("content")
        if not dl_url:
            continue
        f_req = urllib.request.Request(dl_url, headers={"User-Agent": "DetForge-Validation/1.0"})
        with urllib.request.urlopen(f_req, timeout=60) as r:
            blob = r.read()
        target = OUT_DIR / Path(fname).name
        target.write_bytes(blob)
        sha = hashlib.sha256(blob).hexdigest()
        manifest["files"].append(
            {"filename": target.name, "url": dl_url, "bytes": len(blob), "sha256": sha}
        )
        print(f"[OK] {target.name} ({len(blob)} bytes, sha256={sha})")

    (OUT_DIR / "PROVENANCE.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
