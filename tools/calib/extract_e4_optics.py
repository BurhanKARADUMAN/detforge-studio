"""Reproducible extraction of open optical reference tables into calibration/derived/e4_optics_reference/.

Reads ONLY verified local archives/tables (never fabricates measurements):
  1. #4 lyso_ctr_ncn (Zenodo 21915527, CC0-1.0) -> timing trace summary (sampled & total inventory)
  2. #5 dinot_pmt_n2014 (Zenodo 23512976, CC-BY-4.0) -> BGO 5x5x5 mm3 Teflon-wrapped Cs-137 spectrum summary
  3. #27 scint_fibre_fastsim_optics (Zenodo 24418805, Apache-2.0) -> Geant4 11 CRVStandalone optical comparison pulls
"""
from __future__ import annotations

import csv
import hashlib
import json
import math
import zipfile
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / "calibration" / "cache"
DERIVED = ROOT / "calibration" / "derived"
OUT = DERIVED / "e4_optics_reference"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def md5_file(path: Path) -> str:
    h = hashlib.md5()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def extract_lyso_ctr_ncn(out_dir: Path) -> dict:
    """Summarize #4 lyso_ctr_ncn (Zenodo 21915527, CC0-1.0) LeCroy trace archive."""
    zpath = CACHE / "lyso_ctr_ncn" / "raw_data_experiment.zip"
    if not zpath.exists():
        alt = CACHE / "e4_lyso_timing_21915527" / "raw_data_experiment.zip"
        if alt.exists():
            zpath = alt
    if not zpath.exists():
        return {"present": False, "reason": "raw_data_experiment.zip not found in calibration/cache"}

    zip_sha256 = sha256_file(zpath)
    zip_md5 = md5_file(zpath)
    rows = []
    counts = {"raw": 0, "cfd": 0, "energy_cut_roi": 0, "other": 0}

    with zipfile.ZipFile(zpath) as zf:
        names = zf.namelist()
        for n in names:
            if n.endswith("/"):
                continue
            if n.startswith("raw/"):
                counts["raw"] += 1
            elif n.startswith("cfd/"):
                counts["cfd"] += 1
            elif n.startswith("energy_cut_roi/"):
                counts["energy_cut_roi"] += 1
            else:
                counts["other"] += 1

        # Compute deterministic statistics across the first 250 paired CFD traces (C2 vs )
        cfd_c2 = sorted(n for n in names if n.startswith("cfd/C2Trace") and n.endswith(".txt"))[:250]
        for c2_name in cfd_c2:
            c3_name = c2_name.replace("C2Trace", "C3Trace")
            if c3_name not in names:
                continue

            def parse_cfd(member: str) -> tuple[float, float, float] | None:
                ts, vs = [], []
                for line in zf.read(member).decode("utf-8", errors="replace").splitlines():
                    parts = line.strip().split(",")
                    if len(parts) != 2:
                        continue
                    try:
                        t_val = float(parts[0])
                        v_val = float(parts[1])
                    except ValueError:
                        continue
                    if math.isfinite(t_val) and math.isfinite(v_val):
                        ts.append(t_val)
                        vs.append(v_val)
                if len(ts) < 5:
                    return None
                # Signal pulses are negative-going on LeCroy traces; track min voltage & half-max crossing
                vmin = min(vs)
                v0 = vs[0]
                half = v0 + 0.5 * (vmin - v0)
                t_half = ts[vs.index(vmin)]
                for i in range(1, len(ts)):
                    if (vs[i - 1] >= half >= vs[i]) or (vs[i - 1] <= half <= vs[i]):
                        dv = vs[i] - vs[i - 1]
                        frac = 0.0 if abs(dv) < 1e-12 else (half - vs[i - 1]) / dv
                        t_half = ts[i - 1] + frac * (ts[i] - ts[i - 1])
                        break
                dt_ns = abs(ts[1] - ts[0])
                return t_half, vmin, dt_ns

            r2 = parse_cfd(c2_name)
            r3 = parse_cfd(c3_name)
            if r2 is None or r3 is None:
                continue
            rows.append({
                "trace": Path(c2_name).name.replace("C2Trace", "").replace(".txt", ""),
                "c2_t_half_ns": round(r2[0], 6),
                "c3_t_half_ns": round(r3[0], 6),
                "dt_c2_minus_c3_ns": round(r2[0] - r3[0], 6),
                "c2_min_v": round(r2[1], 6),
                "c3_min_v": round(r3[1], 6),
                "sample_dt_ns": round(r2[2], 6),
            })

    csv_path = out_dir / "lyso_ctr_ncn_traces_summary.csv"
    with csv_path.open("w", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(
            f,
            fieldnames=[
                "trace", "c2_t_half_ns", "c3_t_half_ns", "dt_c2_minus_c3_ns",
                "c2_min_v", "c3_min_v", "sample_dt_ns",
            ],
        )
        writer.writeheader()
        writer.writerows(rows)

    dts = [r["dt_c2_minus_c3_ns"] for r in rows]
    mean_dt = sum(dts) / len(dts) if dts else float("nan")
    var_dt = sum((x - mean_dt) ** 2 for x in dts) / max(len(dts) - 1, 1) if dts else float("nan")
    std_dt_ns = math.sqrt(var_dt) if math.isfinite(var_dt) else float("nan")

    return {
        "present": True,
        "dataset_id": "lyso_ctr_ncn",
        "dataset_number": 4,
        "doi": "10.5281/zenodo.21915527",
        "license": "CC0-1.0",
        "gate_role_note": "Excluded from crystal/SiPM fit (missing setup metadata); valid electronics/picogen timing trace reference.",
        "source_zip": str(zpath.relative_to(ROOT)).replace("\\", "/"),
        "source_sha256": zip_sha256,
        "source_md5": zip_md5,
        "archive_file_counts": counts,
        "sampled_cfd_pairs": len(rows),
        "sample_dt_ns": rows[0]["sample_dt_ns"] if rows else None,
        "dt_c2_minus_c3_mean_ns": round(mean_dt, 6) if math.isfinite(mean_dt) else None,
        "dt_c2_minus_c3_std_ps": round(std_dt_ns * 1000.0, 3) if math.isfinite(std_dt_ns) else None,
        "derived_csv": csv_path.name,
    }


def extract_bgo_spectrum_ref() -> dict:
    """Summarize #5 dinot_pmt_n2014 BGO 5x5x5mm Teflon-wrapped Cs-137 derived table."""
    csv_path = DERIVED / "dinot_pmt_n2014" / "bgo_cs137_spectrum.csv"
    if not csv_path.exists():
        return {"present": False}
    bins = 0
    total_counts = 0.0
    max_counts = -1.0
    peak_x = None
    with csv_path.open(encoding="utf-8") as f:
        reader = csv.DictReader(f)
        for row in reader:
            vals = list(row.values())
            if len(vals) < 2:
                continue
            try:
                x = float(vals[0])
                y = float(vals[1])
            except ValueError:
                continue
            bins += 1
            total_counts += y
            if y > max_counts:
                max_counts = y
                peak_x = x
    return {
        "present": True,
        "dataset_id": "dinot_pmt_n2014",
        "dataset_number": 5,
        "doi": "10.5281/zenodo.23512976",
        "license": "CC-BY-4.0",
        "crystal": "BGO 5x5x5 mm3, Teflon wrapped, silicone grease (Cs-137)",
        "source_csv": "calibration/derived/dinot_pmt_n2014/bgo_cs137_spectrum.csv",
        "source_sha256": sha256_file(csv_path),
        "bins": bins,
        "total_counts": total_counts,
        "peak_channel": peak_x,
        "peak_counts": max_counts,
    }


def extract_scint_fibre_fastsim(out_dir: Path) -> dict:
    """Extract Geant4 11 CRVStandalone optical comparison pulls from #27."""
    zpath = CACHE / "scint_fibre_fastsim_optics" / "scint-fibre-fastsim-v0.1.6.zip"
    if not zpath.exists():
        return {"present": False, "reason": "scint-fibre-fastsim-v0.1.6.zip not found in calibration/cache"}

    with zipfile.ZipFile(zpath) as zf:
        rec = json.loads(zf.read("RobMina-scint-fibre-fastsim-8dc73d0/validation/crvstandalone/record.json").decode("utf-8"))
        crit = json.loads(zf.read("RobMina-scint-fibre-fastsim-8dc73d0/validation/crvstandalone/criteria.json").decode("utf-8"))

    ref_out = {
        "dataset_id": "scint_fibre_fastsim_optics",
        "dataset_number": 27,
        "doi": "10.5281/zenodo.24418805",
        "license": "Apache-2.0",
        "oracle": "Mu2e/CRVStandalone (Geant4 11 table mode)",
        "source_sha256": sha256_file(zpath),
        "criteria": crit,
        "scintillation_float64": rec["simtypes"]["scintillation"]["dtypes"]["float64"],
        "cherenkov_float64": rec["simtypes"].get("cherenkov", {}).get("dtypes", {}).get("float64"),
    }
    out_json = out_dir / "scint_fibre_fastsim_g4_ref.json"
    out_json.write_text(json.dumps(ref_out, indent=2), encoding="utf-8")
    return {
        "present": True,
        "dataset_id": "scint_fibre_fastsim_optics",
        "dataset_number": 27,
        "doi": "10.5281/zenodo.24418805",
        "license": "Apache-2.0",
        "source_zip": str(zpath.relative_to(ROOT)).replace("\\", "/"),
        "source_sha256": ref_out["source_sha256"],
        "prob_ratio_weighted": ref_out["scintillation_float64"]["prob_ratio_weighted"],
        "prob_ratio_err": ref_out["scintillation_float64"]["prob_ratio_err"],
        "derived_json": out_json.name,
    }


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    lyso = extract_lyso_ctr_ncn(OUT)
    bgo = extract_bgo_spectrum_ref()
    g4_ref = extract_scint_fibre_fastsim(OUT)

    prov = {
        "schema": "detforge.derived.optics_reference/v1",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "generator": "tools/calib/extract_e4_optics.py",
        "sources": {
            "lyso_ctr_ncn": lyso,
            "dinot_pmt_n2014_bgo": bgo,
            "scint_fibre_fastsim_optics": g4_ref,
            "geant4_realsurface_davis_lut": {
                "present": False,
                "dataset_id": "geant4_realsurface_davis_lut",
                "dataset_number": 28,
                "status": "blocked_allowlist_and_license",
                "reason": "cern.ch is outside tools/fetch_allowed.py ALLOWED domains and Geant4-1.0 is outside df-calib OPEN_LICENSES; not fabricated.",
            },
        },
    }
    (OUT / "provenance.json").write_text(json.dumps(prov, indent=2, ensure_ascii=False), encoding="utf-8")
    (OUT / "e4_optics_summary.json").write_text(json.dumps(prov, indent=2, ensure_ascii=False), encoding="utf-8")

    readme = """# calibration/derived/e4_optics_reference/

Açık optik deneysel ve simülasyon referans tabloları (`tools/calib/extract_e4_optics.py` tarafından üretildi):

1. `#4 lyso_ctr_ncn` (`10.5281/zenodo.21915527`, `CC0-1.0`): `lyso_ctr_ncn_traces_summary.csv` — önbellekteki gerçek `raw_data_experiment.zip` içindeki ilk 250 `cfd/C2Trace`–`C3Trace` çiftinin yarı-yükseklik zamanlama ve genlik özeti (düzenek meta verisi eksik olduğu için fit dışında, zamanlama izi referansı olarak).
2. `#5 dinot_pmt_n2014` (`10.5281/zenodo.23512976`, `CC-BY-4.0`): mevcut `calibration/derived/dinot_pmt_n2014/bgo_cs137_spectrum.csv` (BGO 5x5x5 mm³, Teflon sarımlı, Cs-137) özet kontrolü.
3. `#27 scint_fibre_fastsim_optics` (`10.5281/zenodo.24418805`, `Apache-2.0`): `scint_fibre_fastsim_g4_ref.json` — `fetch_allowed.py` ile canlı indirilen Arşivden çıkarılan Geant4 11 (`CRVStandalone`) optik foton varış olasılık/zaman pull referansı.
4. `#28 geant4_realsurface_davis_lut`: `cern.ch` izin listesi dışında olduğu ve Geant4-1.0 `OPEN_LICENSES` içinde yer almadığı için indirilmedi (`qualitative`/`unverified` olarak kaydedildi; uydurma yok).
"""
    (OUT / "README.md").write_text(readme, encoding="utf-8")
    print("Optical reference extraction OK ->", OUT)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
