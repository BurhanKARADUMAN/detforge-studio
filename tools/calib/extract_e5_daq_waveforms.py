#!/usr/bin/env python3
"""derive small summary tables from the open DAQ/waveform datasets.

Reads the raw files downloaded by `tools/fetch_allowed.py` into `target/e5_4/`
(never from calibration/cache) and writes committed summaries to
`calibration/derived/e5_daq_waveforms/`:

  - xie_four_ch_test_summary.csv   (Zenodo 22806284, CC-BY-4.0: per-channel
                                     statistics of the 4x121 detector waveform test split)
  - conca_tdc_figs_sheets.csv      (Zenodo 14795603, CC-BY-4.0: per-worksheet
                                     geometry of the measured digital-SiPM TDC figure data)
  - provenance.json                 (source records, DOIs, licenses, raw SHA-256s)

No numbers are invented: every value is computed from the raw files by this
script; fields the records do not state stay `hint: true` in dataset.json.

Usage (repo root):
    python -I tools/calib/extract_e5_daq_waveforms.py target/e5_4 calibration/derived/e5_daq_waveforms
"""
import hashlib
import json
import sys
import zipfile
import xml.etree.ElementTree as ET
from pathlib import Path

import numpy as np


def sha256_file(p: Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


NS = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"


def xlsx_sheet_stats(path: Path):
    """Return [(sheet_name, n_rows, n_cols, n_numeric, min, max), ...]."""
    out = []
    RID = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"
    with zipfile.ZipFile(path) as z:
        wb = ET.fromstring(z.read("xl/workbook.xml"))
        rels = ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))
        rel_target = {
            r.get("Id"): r.get("Target").lstrip("/") for r in rels.iter() if r.get("Target")
        }
        sheets = [(s.get("name"), s.get(RID)) for s in wb.iter(NS + "sheet")]
        members = []
        for name, rid in sheets:
            target = rel_target.get(rid)
            if target is None:
                raise SystemExit(f"no relationship for sheet '{name}' in {path}")
            members.append((name, "xl/" + target if not target.startswith("xl/") else target))
        for name, member in members:
            root = ET.fromstring(z.read(member))
            rows = root.iter(NS + "row")
            n_rows = n_cols = n_numeric = 0
            vmin = vmax = None
            for row in rows:
                n_rows += 1
                cells = list(row.iter(NS + "c"))
                n_cols = max(n_cols, len(cells))
                for c in cells:
                    # Only true numeric cells (t absent or "n"); shared strings and
                    # inline strings carry indices/text in <v> and must not pollute
                    # the numeric summary.
                    if c.get("t") not in (None, "n"):
                        continue
                    v = c.find(NS + "v")
                    if v is None or v.text is None:
                        continue
                    try:
                        x = float(v.text)
                    except ValueError:
                        continue
                    n_numeric += 1
                    vmin = x if vmin is None else min(vmin, x)
                    vmax = x if vmax is None else max(vmax, x)
            out.append((name, n_rows, n_cols, n_numeric, vmin, vmax))
    return out


def main() -> None:
    raw = Path(sys.argv[1] if len(sys.argv) > 1 else "target/e5_4")
    out = Path(sys.argv[2] if len(sys.argv) > 2 else "calibration/derived/e5_daq_waveforms")
    out.mkdir(parents=True, exist_ok=True)

    provenance = {
        "schema": "detforge.calibration.provenance/v1",
        "generated_by": "tools/calib/extract_e5_daq_waveforms.py",
        "generated_on": "2026-12-12",
        "sources": [],
    }

    # --- Zenodo 22806284 (Xie et al.): 4-channel detector waveform test split ---
    npz_path = raw / "test_data_four_ch.npz"
    if not npz_path.is_file():
        raise SystemExit(f"missing {npz_path} (download with fetch_allowed.py first)")
    z = np.load(npz_path)
    x = z["X"]
    y = z["y"]
    lines = ["channel,n_events,n_samples,x_min,x_max,x_mean,x_std,y_all_zero"]
    for ch in range(x.shape[1]):
        c = x[:, ch, :]
        flat = c.reshape(-1)
        lines.append(
            f"{ch},{x.shape[0]},{x.shape[2]},{flat.min():.9g},{flat.max():.9g},"
            f"{flat.mean():.9g},{flat.std():.9g},"
            f"{bool((y == 0).all())}"
        )
    (out / "xie_four_ch_test_summary.csv").write_text("\n".join(lines) + "\n", encoding="utf-8")
    provenance["sources"].append(
        {
            "id": "xie_siamese_timing_waveforms",
            "zenodo_record": 22806284,
            "doi": "10.5281/zenodo.22806284",
            "license": "CC-BY-4.0",
            "raw_file": "test_data_four_ch.npz",
            "size_bytes": npz_path.stat().st_size,
            "sha256": sha256_file(npz_path),
            "derived": ["xie_four_ch_test_summary.csv"],
        }
    )

    # --- Zenodo 14795603 (Conca et al., JSSC 55(11) 2020): measured TDC figure data ---
    xlsx_path = raw / "digital_sipm_tdc_figs.xlsx"
    readme_path = raw / "digital_sipm_tdc_readme.txt"
    if not xlsx_path.is_file():
        raise SystemExit(f"missing {xlsx_path} (download with fetch_allowed.py first)")
    stats = xlsx_sheet_stats(xlsx_path)
    lines = ["sheet,n_rows,n_cols,n_numeric_cells,value_min,value_max"]
    for name, n_rows, n_cols, n_numeric, vmin, vmax in stats:
        lo = "" if vmin is None else f"{vmin:.9g}"
        hi = "" if vmax is None else f"{vmax:.9g}"
        lines.append(f"{name},{n_rows},{n_cols},{n_numeric},{lo},{hi}")
    (out / "conca_tdc_figs_sheets.csv").write_text("\n".join(lines) + "\n", encoding="utf-8")
    src = {
        "id": "conca_digital_sipm_tdc_figs",
        "zenodo_record": 14795603,
        "doi": "10.5281/zenodo.14795603",
        "license": "CC-BY-4.0",
        "raw_files": [],
        "derived": ["conca_tdc_figs_sheets.csv"],
    }
    for p in (xlsx_path, readme_path):
        if p.is_file():
            src["raw_files"].append(
                {"name": p.name, "size_bytes": p.stat().st_size, "sha256": sha256_file(p)}
            )
    provenance["sources"].append(src)

    (out / "provenance.json").write_text(
        json.dumps(provenance, indent=2) + "\n", encoding="utf-8"
    )
    print(f"wrote {len(list(out.iterdir()))} files to {out}")


if __name__ == "__main__":
    main()