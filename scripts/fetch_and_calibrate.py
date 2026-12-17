#!/usr/bin/env python3
"""
DetForge Studio — Real Open-Dataset Calibration Runner (DATASETS.md)
Downloads open-license calibration datasets (Zenodo / GitHub), verifies license & metadata,
extracts clean [x, y] CSV files, runs `df-studio calib-fit`, and writes
`calibration/calibration_report.json` with full DOI and SHA-256 provenance.

Holdout sets (#2 Hamburg multi-SiPM, #10 PHITS 3x3 NaI) are NEVER used during calibration.
"""
import hashlib
import json
import os
import re
import subprocess
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DATA_DIR = ROOT / "calibration" / "datasets"
REPORT_PATH = ROOT / "calibration" / "calibration_report.json"
HEADERS = {"User-Agent": "DetForge-Studio-Calibrator/0.9"}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch_json(url: str) -> dict:
    req = urllib.request.Request(url, headers=HEADERS)
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def download_file(url: str, dest: Path) -> Path:
    dest.parent.mkdir(parents=True, exist_ok=True)
    if not dest.exists():
        req = urllib.request.Request(url, headers=HEADERS)
        with urllib.request.urlopen(req, timeout=60) as resp, dest.open("wb") as out:
            out.write(resp.read())
    return dest


def col_letters_to_idx(ref: str) -> int:
    m = re.match(r"([A-Za-z]+)", ref or "")
    if not m:
        return 0
    idx = 0
    for ch in m.group(1).upper():
        idx = idx * 26 + (ord(ch) - ord("A") + 1)
    return idx - 1


def read_xlsx_sheets(xlsx_path: Path) -> dict[str, list[dict[int, str]]]:
    """Dependency-free XLSX reader preserving exact column indices via cell `r` references."""
    with zipfile.ZipFile(xlsx_path) as zf:
        shared = []
        if "xl/sharedStrings.xml" in zf.namelist():
            root = ET.fromstring(zf.read("xl/sharedStrings.xml"))
            for si in root.iter():
                if si.tag.endswith("}si") or si.tag == "si":
                    shared.append(
                        "".join(
                            t.text or ""
                            for t in si.iter()
                            if t.tag.endswith("}t") or t.tag == "t"
                        )
                    )
        sheet_titles = []
        if "xl/workbook.xml" in zf.namelist():
            wb = ET.fromstring(zf.read("xl/workbook.xml"))
            for sh in wb.iter():
                if sh.tag.endswith("}sheet") or sh.tag == "sheet":
                    sheet_titles.append(sh.attrib.get("name", ""))

        sheet_files = sorted(
            n
            for n in zf.namelist()
            if n.startswith("xl/worksheets/sheet") and n.endswith(".xml")
        )
        out: dict[str, list[dict[int, str]]] = {}
        for i, sf in enumerate(sheet_files):
            title = sheet_titles[i] if i < len(sheet_titles) else sf
            sroot = ET.fromstring(zf.read(sf))
            rows: list[dict[int, str]] = []
            for row in sroot.iter():
                if not (row.tag.endswith("}row") or row.tag == "row"):
                    continue
                row_map: dict[int, str] = {}
                for c in row:
                    if not (c.tag.endswith("}c") or c.tag == "c"):
                        continue
                    cidx = col_letters_to_idx(c.attrib.get("r", ""))
                    ctype = c.attrib.get("t", "")
                    vnode = next(
                        (ch for ch in c if ch.tag.endswith("}v") or ch.tag == "v"),
                        None,
                    )
                    if vnode is None or vnode.text is None:
                        continue
                    if ctype == "s":
                        si_idx = int(vnode.text)
                        row_map[cidx] = shared[si_idx] if si_idx < len(shared) else ""
                    else:
                        row_map[cidx] = vnode.text
                if row_map:
                    rows.append(row_map)
            out[title] = rows
        return out


def run_df_calib_fit(mode: str, csv_path: Path) -> str:
    env = os.environ.copy()
    env["CARGO_BUILD_JOBS"] = "2"
    proc = subprocess.run(
        ["cargo", "run", "--quiet", "--bin", "df-studio", "--", "calib-fit", mode, str(csv_path)],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    return proc.stdout.strip()


def calibrate_flexray_dcr() -> list[dict]:
    rec = fetch_json("https://zenodo.org/api/records/10639136")
    lic = rec.get("metadata", {}).get("license", {}).get("id", "unknown")
    files = rec.get("files", [])
    xlsx_entry = next((f for f in files if f["key"].lower().endswith(".xlsx")), None)
    if not xlsx_entry:
        return [{"dataset": "#3 FleX-RAY", "status": "skipped", "reason": "xlsx not found"}]

    xlsx_path = download_file(xlsx_entry["links"]["self"], DATA_DIR / xlsx_entry["key"])
    xlsx_sha = sha256_file(xlsx_path)
    sheets = read_xlsx_sheets(xlsx_path)
    results = []

    # A) Hamamatsu S13360-3075CS (V_bias = 56 V, 5 ms window, 500+ captures/point, kcps row)
    sh_3075 = sheets.get("KeysightDSOX1204G-S13360-3075cs", [])
    temp_row = next((r for r in sh_3075 if str(r.get(0, "")).strip().lower() == "temp"), None)
    kcps_row = next((r for r in sh_3075 if str(r.get(0, "")).strip().lower() == "kcps"), None)
    if temp_row and kcps_row:
        pairs_3075 = []
        for col_idx in sorted(temp_row.keys()):
            if col_idx == 0 or col_idx not in kcps_row:
                continue
            try:
                t_c = float(temp_row[col_idx])
                dcr_cps = float(kcps_row[col_idx]) * 1000.0
                if dcr_cps > 0.0:
                    pairs_3075.append((t_c + 273.15, dcr_cps))
            except ValueError:
                pass
        pairs_3075.sort(key=lambda x: x[0])
        csv_3075 = DATA_DIR / "flexray_s13360_3075cs_dcr_temp.csv"
        csv_3075.write_text(
            "# FleX-RAY Hamamatsu S13360-3075CS (V_bias=56V, 5ms, Zenodo 10639136, CC-BY-4.0)\n"
            "# temp_K, dcr_cps\n"
            + "\n".join(f"{t:.2f},{d:.2f}" for t, d in pairs_3075)
            + "\n",
            encoding="utf-8",
        )
        results.append(
            {
                "dataset": "#3 FleX-RAY · Hamamatsu S13360-3075CS (V_bias=56 V)",
                "doi": "https://doi.org/10.5281/zenodo.10639136",
                "license": lic,
                "source_file": xlsx_entry["key"],
                "sheet": "KeysightDSOX1204G-S13360-3075cs",
                "role": "primary",
                "sha256": xlsx_sha,
                "points": len(pairs_3075),
                "temp_range_C": [round(pairs_3075[0][0] - 273.15, 1), round(pairs_3075[-1][0] - 273.15, 1)],
                "csv_file": str(csv_3075.relative_to(ROOT)),
                "fit_output": run_df_calib_fit("dcr-temp", csv_3075),
            }
        )

    # B) Hamamatsu S13360-1375CS primary scan (KeysightDSOX1204G-S13360-1375cs, V_bias = 55 V,
    #    ~500 windows/point; skip the abandoned 4-point partial scan in the upper rows and pick
    #    the complete summary block with the most temperature columns, matching tools/calib/extract.py)
    sh_1375_ks = sheets.get("KeysightDSOX1204G-S13360-1375cs", [])
    ks_temp_candidates = [
        (idx, r)
        for idx, r in enumerate(sh_1375_ks)
        if str(r.get(0, "")).strip().lower() == "temp"
    ]
    if ks_temp_candidates:
        best_idx, best_t_row = max(
            ks_temp_candidates,
            key=lambda item: sum(1 for c in item[1] if c > 0),
        )
        ks_kcps_row = next(
            (r for r in sh_1375_ks[best_idx + 1 :] if str(r.get(0, "")).strip().lower() == "kcps"),
            None,
        )
        if ks_kcps_row:
            pairs_1375_ks = []
            for col_idx in sorted(best_t_row.keys()):
                if col_idx == 0 or col_idx not in ks_kcps_row:
                    continue
                try:
                    t_c = float(best_t_row[col_idx])
                    dcr_cps = float(ks_kcps_row[col_idx]) * 1000.0
                    if dcr_cps > 0.0:
                        pairs_1375_ks.append((t_c + 273.15, dcr_cps))
                except ValueError:
                    pass
            pairs_1375_ks.sort(key=lambda x: x[0])
            if len(pairs_1375_ks) >= 3:
                csv_1375_ks = DATA_DIR / "flexray_s13360_1375cs_keysight_dcr_temp.csv"
                csv_1375_ks.write_text(
                    "# FleX-RAY Hamamatsu S13360-1375CS (V_bias=55V, 5ms Keysight, doi:10.5281/zenodo.10639136, CC-BY-4.0)\n"
                    "# temp_K, dcr_cps\n"
                    + "\n".join(f"{t:.2f},{d:.2f}" for t, d in pairs_1375_ks)
                    + "\n",
                    encoding="utf-8",
                )
                results.append(
                    {
                        "dataset": "#3 FleX-RAY · Hamamatsu S13360-1375CS (V_bias=55 V, Keysight primary)",
                        "doi": "https://doi.org/10.5281/zenodo.10639136",
                        "license": lic,
                        "source_file": xlsx_entry["key"],
                        "sheet": "KeysightDSOX1204G-S13360-1375cs",
                        "role": "primary",
                        "sha256": xlsx_sha,
                        "points": len(pairs_1375_ks),
                        "temp_range_C": [
                            round(pairs_1375_ks[0][0] - 273.15, 1),
                            round(pairs_1375_ks[-1][0] - 273.15, 1),
                        ],
                        "csv_file": str(csv_1375_ks.relative_to(ROOT)),
                        "fit_output": run_df_calib_fit("dcr-temp", csv_1375_ks),
                    }
                )

    # C) Hamamatsu S13360-1375CS cross-check scan (TektronixOscil, V_bias = 55 V, 15 windows of 5 ms).
    #    C1 fix: stop at summary rows (non-empty col 0 label or > 15 sample rows); previously all
    #    trailing summary rows (average, kcps) were averaged into `buckets`, scaling DCR by ~0.953.
    sh_tek = sheets.get("TektronixOscil", [])
    tek_temp_idx = next(
        (idx for idx, r in enumerate(sh_tek) if str(r.get(0, "")).strip().lower() == "temp"),
        None,
    )
    if tek_temp_idx is not None:
        t_row = sh_tek[tek_temp_idx]
        t_cols = {}
        for c_idx, val in t_row.items():
            if c_idx == 0:
                continue
            if str(val).strip().lower().startswith("datasheet"):
                break
            try:
                t_cols[c_idx] = float(val)
            except ValueError:
                pass
        buckets: dict[int, list[float]] = {c: [] for c in t_cols}
        sample_rows = 0
        for r in sh_tek[tek_temp_idx + 1 :]:
            label = str(r.get(0, "")).strip()
            if label and not label.replace(".", "", 1).isdigit():
                break
            row_vals = 0
            for c_idx in t_cols:
                if c_idx in r:
                    try:
                        buckets[c_idx].append(float(r[c_idx]))
                        row_vals += 1
                    except ValueError:
                        pass
            if row_vals > 0:
                sample_rows += 1
                if sample_rows >= 15:
                    break
        pairs_1375 = []
        for c_idx, t_c in t_cols.items():
            vals = buckets[c_idx]
            if vals:
                mean_counts_5ms = sum(vals) / len(vals)
                dcr_cps = mean_counts_5ms / 0.005
                pairs_1375.append((t_c + 273.15, dcr_cps))
        pairs_1375.sort(key=lambda x: x[0])
        if len(pairs_1375) >= 3:
            csv_1375 = DATA_DIR / "flexray_s13360_1375cs_tektronix_dcr_temp.csv"
            csv_1375.write_text(
                "# FleX-RAY Hamamatsu S13360-1375CS (V_bias=55V, 5ms Tektronix cross-check, doi:10.5281/zenodo.10639136, CC-BY-4.0)\n"
                "# temp_K, dcr_cps\n"
                + "\n".join(f"{t:.2f},{d:.2f}" for t, d in pairs_1375)
                + "\n",
                encoding="utf-8",
            )
            results.append(
                {
                    "dataset": "#3 FleX-RAY · Hamamatsu S13360-1375CS (V_bias=55 V, Tektronix cross-check)",
                    "doi": "https://doi.org/10.5281/zenodo.10639136",
                    "license": lic,
                    "source_file": xlsx_entry["key"],
                    "sheet": "TektronixOscil",
                    "role": "cross-check",
                    "sha256": xlsx_sha,
                    "points": len(pairs_1375),
                    "temp_range_C": [round(pairs_1375[0][0] - 273.15, 1), round(pairs_1375[-1][0] - 273.15, 1)],
                    "csv_file": str(csv_1375.relative_to(ROOT)),
                    "fit_output": run_df_calib_fit("dcr-temp", csv_1375),
                }
            )

    return results


def fetch_npes_examples() -> dict:
    base = "https://raw.githubusercontent.com/OpenGammaProject/NPES-JSON/main/examples"
    ex1 = download_file(f"{base}/example1.json", DATA_DIR / "npes_example1.json")
    mini = download_file(f"{base}/minimal.json", DATA_DIR / "npes_minimal.json")
    v1 = json.loads(ex1.read_text(encoding="utf-8"))
    vm = json.loads(mini.read_text(encoding="utf-8"))
    return {
        "dataset": "#13 NPES-JSON Official Examples (Open Gamma Project)",
        "url": "https://github.com/OpenGammaProject/NPES-JSON",
        "example1_keys": list(v1.keys()),
        "example1_data0_keys": list(v1["data"][0].keys()) if isinstance(v1.get("data"), list) and v1["data"] else [],
        "minimal_keys": list(vm.keys()),
        "example1_sha256": sha256_file(ex1),
    }


def main():
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    report = {
        "policy": "Holdout datasets (#2 Hamburg multi-SiPM, #10 PHITS 3x3 NaI) excluded from all fits.",
        "results": [],
    }
    report["results"].extend(calibrate_flexray_dcr())
    try:
        report["npes_schema_probe"] = fetch_npes_examples()
    except Exception as exc:
        report["npes_schema_probe"] = {"status": "error", "error": str(exc)}

    REPORT_PATH.parent.mkdir(parents=True, exist_ok=True)
    REPORT_PATH.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Wrote {REPORT_PATH}\n")
    print(json.dumps(report, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()