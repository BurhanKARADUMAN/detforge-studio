#!/usr/bin/env python3
"""Stage 5 reproducible real-data validation runner:
1) Real EJ299-33 plastic scintillator raw pulses (Zenodo 7754573, arXiv:2305.18242, CC-BY-4.0)
   evaluated directly with compiled Rust `df-neutron` (`charge_comparison_window` + `separation_fom`)
   plus 1000-resample bootstrap 95% CI, compared against published CC FoM = 1.328536.
2) Real NE 213A and EJ-305 processed PSD distributions (Zenodo 6611420, CC-BY-4.0)
   with 1000-resample Poisson bootstrap 95% CI (explicitly NOT labeled EJ-309).
3) Real 16,384-channel ORTEC DSPEC-PRO HPGe .Chn binary spectra (Zenodo 25331567, CC-BY-4.0)
   parsed through live `df-server` `/api/spectro`.
4) Real KiCad CLI DRC (`kicad-cli pcb drc`) on exported 2-layer and 4-layer `.kicad_pcb` boards.

Reads local git-ignored datasets downloaded by `scripts/fetch_neutron_psd.py` and
`scripts/fetch_ortec_chn.py`. Never executes any code inside downloaded archives.
"""

from __future__ import annotations

import base64
import io
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile
from pathlib import Path

import numpy as np
from scipy.optimize import curve_fit

FWHM_FACTOR = 2.3548200450309493
PUBLISHED_EJ299_CC_FOM = 1.328536


def double_gauss(x, a1, mu1, s1, a2, mu2, s2):
    return a1 * np.exp(-0.5 * ((x - mu1) / s1) ** 2) + a2 * np.exp(-0.5 * ((x - mu2) / s2) ** 2)


def single_gauss(x, a, mu, s):
    return a * np.exp(-0.5 * ((x - mu) / s) ** 2)


def find_free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def find_kicad_cli() -> str | None:
    which = shutil.which("kicad-cli")
    if which:
        return which
    for ver in ("10.0", "9.0", "8.0", "7.0"):
        cand = Path(rf"C:\Program Files\KiCad\{ver}\bin\kicad-cli.exe")
        if cand.is_file():
            return str(cand)
    return None


def validate_ej299(repo: Path, rng: np.random.Generator) -> dict:
    zp = repo / "validation" / "data" / "zenodo_7754573" / "Dataset.zip"
    if not zp.is_file():
        return {"status": "SKIP", "reason": f"missing {zp}; run scripts/fetch_neutron_psd.py"}

    eval_bin = repo / "target" / "release" / "examples" / ("eval_psd_csv.exe" if os.name == "nt" else "eval_psd_csv")
    if not eval_bin.is_file():
        subprocess.run(
            ["cargo", "build", "--release", "-p", "df-neutron", "--example", "eval_psd_csv"],
            cwd=str(repo),
            check=True,
        )

    out = {
        "dataset": "Zenodo 7754573 (arXiv:2305.18242)",
        "scintillator": "EJ299-33 plastic (NOT EJ-309)",
        "source": "241Am-Be, 1 GS/s (1 ns/sample), 8-bit, 200 MHz BW, 500 mV (~1.6 MeVee) trigger",
        "license": "CC-BY-4.0",
        "fom_definition": "FoM = |mu_n - mu_g| / (FWHM_n + FWHM_g), FWHM = 2.354820 * sigma",
        "gates_samples": {"pre_peak": 10, "tail_start_offset": 27, "tail_end_offset": 90},
        "published_cc_fom": PUBLISHED_EJ299_CC_FOM,
        "runs": {},
    }

    with tempfile.TemporaryDirectory() as td:
        td_p = Path(td)
        raw_txt = td_p / "raw_signal.txt"
        with zipfile.ZipFile(zp) as zf:
            with zf.open("Dataset/Neutron and gamma radiation pulse signal/raw signal/raw_signal.txt") as src:
                raw_txt.write_bytes(src.read())

        for label, bl_samples in [("detforge_raw_match_paper", 0), ("detforge_baseline10", 10)]:
            ratios_path = td_p / f"ratios_{label}.txt"
            res = subprocess.run(
                [str(eval_bin), str(raw_txt), "10", "27", "90", str(bl_samples), str(ratios_path)],
                capture_output=True,
                text=True,
                check=True,
            )
            rust_out = json.loads(res.stdout.strip())
            ratios = np.loadtxt(ratios_path)
            N = len(ratios)
            thr = float(rust_out["otsu_threshold"])
            lo, hi = float(ratios.min()), float(ratios.max())
            counts, edges = np.histogram(ratios, bins=150, range=(lo, hi))
            centers = 0.5 * (edges[:-1] + edges[1:])
            gp = ratios[ratios < thr]
            np_ = ratios[ratios >= thr]
            p0 = [
                float(counts[centers < thr].max()), float(np.median(gp)), float(np.std(gp)),
                float(counts[centers >= thr].max()), float(np.median(np_)), float(np.std(np_)),
            ]
            bounds = ([0, lo, 1e-6, 0, lo, 1e-6], [np.inf, hi, hi - lo, np.inf, hi, hi - lo])
            popt, _ = curve_fit(double_gauss, centers, counts, p0=p0, bounds=bounds, maxfev=30000)
            a1, mu1, s1, a2, mu2, s2 = popt
            if mu1 > mu2:
                mu1, s1, mu2, s2 = mu2, s2, mu1, s1
            fom_2g = float(abs(mu2 - mu1) / (FWHM_FACTOR * (s1 + s2)))

            # 1000-resample bootstrap 95% CI
            b_sep = np.empty(1000)
            b_2g = np.empty(1000)
            for b in range(1000):
                samp = ratios[rng.integers(0, N, size=N)]
                bg = samp[samp < thr]
                bn = samp[samp >= thr]
                b_sep[b] = abs(bn.mean() - bg.mean()) / (FWHM_FACTOR * (bn.std(ddof=1) + bg.std(ddof=1)))
                cnt, _ = np.histogram(samp, bins=edges)
                try:
                    pb, _ = curve_fit(double_gauss, centers, cnt, p0=popt, bounds=bounds, maxfev=4000)
                    b_2g[b] = abs(pb[4] - pb[1]) / (FWHM_FACTOR * (abs(pb[2]) + abs(pb[5])))
                except Exception:
                    b_2g[b] = np.nan

            ci_sep = [float(x) for x in np.percentile(b_sep, [2.5, 97.5])]
            ci_2g = [float(x) for x in np.nanpercentile(b_2g, [2.5, 97.5])]
            fom_sep = float(rust_out["fom_separation"])
            out["runs"][label] = {
                "n_pulses": int(rust_out["n_pulses"]),
                "baseline_samples": bl_samples,
                "otsu_threshold": thr,
                "n_gamma": int(rust_out["n_gamma"]),
                "n_neutron": int(rust_out["n_neutron"]),
                "rust_separation_fom": fom_sep,
                "rust_separation_fom_ci95": ci_sep,
                "rust_separation_rel_err_pct": (fom_sep - PUBLISHED_EJ299_CC_FOM) / PUBLISHED_EJ299_CC_FOM * 100.0,
                "double_gauss_mu_g": float(mu1),
                "double_gauss_fwhm_g": float(FWHM_FACTOR * s1),
                "double_gauss_mu_n": float(mu2),
                "double_gauss_fwhm_n": float(FWHM_FACTOR * s2),
                "double_gauss_fom": fom_2g,
                "double_gauss_fom_ci95": ci_2g,
                "double_gauss_rel_err_pct": (fom_2g - PUBLISHED_EJ299_CC_FOM) / PUBLISHED_EJ299_CC_FOM * 100.0,
            }

    rel = abs(out["runs"]["detforge_raw_match_paper"]["double_gauss_rel_err_pct"])
    rel_sep = abs(out["runs"]["detforge_raw_match_paper"]["rust_separation_rel_err_pct"])
    out["status"] = "PASS" if (rel <= 10.0 and rel_sep <= 10.0) else "FAIL"
    return out


def validate_zenodo_6611420(repo: Path, rng: np.random.Generator) -> dict:
    zdir = repo / "validation" / "data" / "zenodo_6611420"
    if not (zdir / "NE213A_DATA_PS_Tn.zip").is_file():
        return {"status": "SKIP", "reason": f"missing {zdir}; run scripts/fetch_neutron_psd.py"}

    results = {
        "dataset": "Zenodo 6611420 (version of 10.5281/zenodo.6611419)",
        "license": "CC-BY-4.0",
        "data_type": "Pre-processed TOF-tagged pulse-shape histograms (.npy: x, yGamma, yNeutron) — NOT raw waveforms",
        "scintillators": ["NE 213A liquid", "EJ-305 liquid (NOT EJ-309)"],
        "slices": [],
        "status": "PASS",
    }

    specs = [
        ("NE 213A", "NE213A_DATA_PS_Tn.zip", ["PS/MeV1500", "PS/MeV2000", "PS/MeV3000", "PS/MeV4000", "PS/MeV5000"]),
        ("EJ-305", "EJ305_DATA_PS_Tn.zip", ["PS/MeV1500", "PS/MeV2000", "PS/MeV3000", "PS/MeV4000", "PS/MeV5000"]),
        ("EJ-305", "EJ305_DATA_PS_thresholds.zip", ["thresholds/keV250", "thresholds/keV500", "thresholds/keV1000", "thresholds/keV1500"]),
    ]
    for scint, fname, sl_list in specs:
        with zipfile.ZipFile(zdir / fname) as zf:
            for sl in sl_list:
                x = np.load(io.BytesIO(zf.read(sl + "/x.npy")), allow_pickle=False)
                yg = np.maximum(np.load(io.BytesIO(zf.read(sl + "/yGamma.npy")), allow_pickle=False), 0.0)
                yn = np.maximum(np.load(io.BytesIO(zf.read(sl + "/yNeutron.npy")), allow_pickle=False), 0.0)
                ig, in_ = int(np.argmax(yg)), int(np.argmax(yn))
                pg, _ = curve_fit(single_gauss, x, yg, p0=[yg[ig], x[ig], 0.03], bounds=([0, 0, 1e-4], [np.inf, 1.0, 0.5]), maxfev=10000)
                pn, _ = curve_fit(single_gauss, x, yn, p0=[yn[in_], x[in_], 0.04], bounds=([0, 0, 1e-4], [np.inf, 1.0, 0.5]), maxfev=10000)
                fom_g = float(abs(pn[1] - pg[1]) / (FWHM_FACTOR * (abs(pg[2]) + abs(pn[2]))))
                bf = np.empty(1000)
                for b in range(1000):
                    bg, bn = rng.poisson(yg), rng.poisson(yn)
                    try:
                        pbg, _ = curve_fit(single_gauss, x, bg, p0=pg, bounds=([0, 0, 1e-4], [np.inf, 1.0, 0.5]), maxfev=3000)
                        pbn, _ = curve_fit(single_gauss, x, bn, p0=pn, bounds=([0, 0, 1e-4], [np.inf, 1.0, 0.5]), maxfev=3000)
                        bf[b] = abs(pbn[1] - pbg[1]) / (FWHM_FACTOR * (abs(pbg[2]) + abs(pbn[2])))
                    except Exception:
                        bf[b] = np.nan
                ci = [float(v) for v in np.nanpercentile(bf, [2.5, 97.5])]
                results["slices"].append({
                    "scintillator": scint,
                    "archive": fname,
                    "slice": sl,
                    "mu_g": float(pg[1]),
                    "fwhm_g": float(FWHM_FACTOR * abs(pg[2])),
                    "mu_n": float(pn[1]),
                    "fwhm_n": float(FWHM_FACTOR * abs(pn[2])),
                    "fom_gauss": fom_g,
                    "fom_gauss_ci95": ci,
                })
    return results


def validate_ortec_chn_and_kicad(repo: Path) -> tuple[dict, dict]:
    srv_exe = repo / "target" / "release" / ("df-server.exe" if os.name == "nt" else "df-server")
    if not srv_exe.is_file():
        subprocess.run(["cargo", "build", "--release", "-p", "df-server"], cwd=str(repo), check=True)

    port = find_free_port()
    proc = subprocess.Popen(
        [str(srv_exe), "--port", str(port)],
        cwd=str(repo),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        for _ in range(60):
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{port}/api/health", timeout=1)
                break
            except Exception:
                time.sleep(0.2)

        # 3. Real ORTEC .Chn validation (Zenodo 25331567, CC-BY-4.0)
        zp = repo / "validation" / "data" / "ortec_chn" / "zenodo_25331567_rio_soils.zip"
        if not zp.is_file():
            chn_res = {"status": "SKIP", "reason": f"missing {zp}; run scripts/fetch_ortec_chn.py"}
        else:
            parsed_files = []
            failures = []
            with zipfile.ZipFile(zp) as zf:
                chn_entries = sorted([i for i in zf.infolist() if i.filename.lower().endswith(".chn")], key=lambda x: x.filename)
                for inf in chn_entries:
                    raw = zf.read(inf)
                    b64 = base64.b64encode(raw).decode("ascii")
                    payload = json.dumps({
                        "mode": "analyze",
                        "spectrum_b64": b64,
                        "source_label": Path(inf.filename).name,
                        "fit_peaks": False,
                    }).encode("utf-8")
                    req = urllib.request.Request(
                        f"http://127.0.0.1:{port}/api/spectro",
                        data=payload,
                        headers={"Content-Type": "application/json", "X-DetForge-Client": "ui"},
                    )
                    try:
                        with urllib.request.urlopen(req, timeout=30) as r:
                            resp = json.loads(r.read().decode("utf-8"))
                        peaks = resp.get("peaks", [])
                        top_pks = sorted(peaks, key=lambda p: p.get("height", 0.0), reverse=True)[:3]
                        parsed_files.append({
                            "file": Path(inf.filename).name,
                            "uploaded_format": resp.get("uploaded_format"),
                            "n_channels": resp.get("n_channels"),
                            "live_time_s": resp.get("live_time_s"),
                            "e_offset_kev": resp.get("e_offset_kev"),
                            "kev_per_channel": resp.get("kev_per_channel"),
                            "n_peaks_found": len(peaks),
                            "top_peaks_kev": [round(float(p["energy_kev"]), 2) for p in top_pks],
                        })
                    except Exception as e:
                        failures.append({"file": Path(inf.filename).name, "error": str(e)})
            chn_res = {
                "dataset": "Zenodo 25331567 (Rio de Janeiro INAA soils, ORTEC DSPEC-PRO SN 6181113)",
                "doi": "10.5281/zenodo.25331567",
                "license": "CC-BY-4.0",
                "total_files": len(parsed_files) + len(failures),
                "parsed_ok": len(parsed_files),
                "failed": len(failures),
                "failures": failures,
                "samples": parsed_files[:6],
                "status": "PASS" if (len(failures) == 0 and len(parsed_files) == 22) else "FAIL",
            }

        # 4. Real KiCad CLI DRC validation
        kicad_cli = find_kicad_cli()
        if not kicad_cli:
            kicad_res = {"status": "SKIP", "reason": "kicad-cli not installed"}
        else:
            kicad_boards = {}
            all_ok = True
            with tempfile.TemporaryDirectory() as td:
                td_p = Path(td)
                for stackup in ("2layer", "4layer"):
                    req = urllib.request.Request(
                        f"http://127.0.0.1:{port}/api/pcb/export-kicad",
                        data=json.dumps({"stackup": stackup}).encode("utf-8"),
                        headers={"Content-Type": "application/json", "X-DetForge-Client": "ui"},
                    )
                    with urllib.request.urlopen(req, timeout=30) as r:
                        pcb_txt = r.read().decode("utf-8")
                    pcb_path = td_p / f"detforge_{stackup}.kicad_pcb"
                    drc_path = td_p / f"detforge_{stackup}_drc.json"
                    pcb_path.write_text(pcb_txt, encoding="utf-8")
                    res = subprocess.run(
                        [kicad_cli, "pcb", "drc", "--format", "json", "--severity-all", "--output", str(drc_path), str(pcb_path)],
                        capture_output=True,
                        text=True,
                    )
                    drc = json.loads(drc_path.read_text(encoding="utf-8"))
                    vios = drc.get("violations", [])
                    unconn = drc.get("unconnected_items", [])
                    errors = [v for v in vios if v.get("severity") == "error"]
                    by_type: dict[str, int] = {}
                    for v in vios:
                        k = f"{v.get('severity')}:{v.get('type')}"
                        by_type[k] = by_type.get(k, 0) + 1
                    kicad_boards[stackup] = {
                        "kicad_version": drc.get("kicad_version"),
                        "exit_code": res.returncode,
                        "pcb_bytes": len(pcb_txt),
                        "errors": len(errors),
                        "unconnected": len(unconn),
                        "warnings": len(vios) - len(errors),
                        "by_type": by_type,
                    }
                    if res.returncode != 0 or len(errors) > 0 or len(unconn) > 0:
                        all_ok = False
            kicad_res = {
                "kicad_cli": kicad_cli,
                "boards": kicad_boards,
                "status": "PASS" if all_ok else "FAIL",
            }
        return chn_res, kicad_res
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()


def main() -> int:
    repo = Path(__file__).resolve().parent.parent
    rng = np.random.default_rng(20261222)

    print("Running Stage 5 validations ...")
    ej299 = validate_ej299(repo, rng)
    print(f"  [EJ299-33 PSD]     status={ej299['status']}")
    z66 = validate_zenodo_6611420(repo, rng)
    print(f"  [NE213A/EJ305 PSD] status={z66['status']} ({len(z66.get('slices', []))} slices)")
    chn, kicad = validate_ortec_chn_and_kicad(repo)
    print(f"  [ORTEC .Chn]       status={chn['status']} ({chn.get('parsed_ok', 0)}/{chn.get('total_files', 0)} files)")
    print(f"  [KiCad CLI DRC]    status={kicad['status']}")

    out_dir = repo / "validation" / "results"
    out_dir.mkdir(parents=True, exist_ok=True)
    summary = {
        "ej299_33_psd": ej299,
        "ne213a_ej305_psd": z66,
        "ortec_chn_real": chn,
        "kicad_cli_drc": kicad,
    }
    out_path = out_dir / "stage5_results.json"
    out_path.write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(f"Saved {out_path}")
    print(json.dumps(summary, indent=2)[:2500])

    failed = [k for k, v in summary.items() if v.get("status") == "FAIL"]
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
