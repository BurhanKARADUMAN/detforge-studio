#!/usr/bin/env python3
"""Writes validation/benchmarks/c_sipm_noise_open_data/result.json from the DCR(T) fits.

Inputs: calibration/results/flexray_sipm_dcr_temperature/<table>/sensor.dfcomp.json
(tools/calib/run_fits.sh) and calibration/derived/flexray_sipm_dcr_temperature/<table>.csv.
The committed result.json lets paper/make_figures evaluate the benchmark in a clean clone.
"""
import csv
import json
import sys
from pathlib import Path

ds = "flexray_sipm_dcr_temperature"
res = Path("calibration/results") / ds
der = Path("calibration/derived") / ds
out = Path("validation/benchmarks/c_sipm_noise_open_data/result.json")
tables = {
    "dcr_s13360-1375cs_keysight": {"role": "primary", "sensor": "S13360-1375CS", "bias_v": 55},
    "dcr_s13360-3075cs_keysight": {"role": "primary", "sensor": "S13360-3075CS", "bias_v": 56},
    "dcr_s13360-1375cs_tektronix": {
        "role": "cross-check",
        "sensor": "S13360-1375CS",
        "bias_v": 55,
        "why": "15 windows per point; plateau at 15-25 degC and a floor at low temperature disagree with the "
        "Keysight scan of the same sensor by up to a factor 6",
    },
}
fits = {}
for name, meta in tables.items():
    sugg = json.load(open(next((res / name).glob("*.json")), encoding="utf-8"))
    f = sugg["fits"][0]
    p = {k: v["value"] for k, v in f["params"].items()}
    e = {k: v["error"] for k, v in f["params"].items()}
    rows = list(csv.DictReader(open(der / f"{name}.csv", encoding="utf-8")))
    resid = []
    for r in rows:
        model = p["dark_count_rate_kcps"] * 2 ** ((float(r["temperature_k"]) - p["reference_temperature_k"]) / p["dcr_doubling_temperature_k"])
        resid.append({"temperature_c": float(r["temperature_c"]), "rel_dev_pct": round(100 * (float(r["dcr_kcps"]) / model - 1), 2)})
    fits[name] = dict(meta) | {
        "dcr_kcps_at_25c": [p["dark_count_rate_kcps"], e["dark_count_rate_kcps"]],
        "doubling_temperature_k": [p["dcr_doubling_temperature_k"], e["dcr_doubling_temperature_k"]],
        "chi2": f["chi2"],
        "ndf": f["ndf"],
        "chi2_ndf": f["chi2"] / f["ndf"],
        "max_abs_rel_dev_pct": max(abs(x["rel_dev_pct"]) for x in resid),
        "residuals": resid,
    }
crit = json.load(open(out.parent / "benchmark.json", encoding="utf-8"))["acceptance"]["fit_chi2_ndf_max"]
primary = [k for k, v in fits.items() if v["role"] == "primary"]
result = {
    "schema": "detforge.benchmark.result/v1",
    "evaluated": ["dcr_kcps vs T"],
    "not_evaluated": {
        "crosstalk_prob": "no gated data set (#1 metadata only in the paper)",
        "afterpulse_prob": "no gated SiPM data set",
        "non-linearity vs photon number": "no gated data set (#2 is a holdout and fails the gate)",
    },
    "model": "DCR(T) = DCR(T_ref) * 2^((T - T_ref)/T2), T_ref = 298.15 K (crates/df-engine-lod0, assumption P6)",
    "errors": "statistical only (window std / sqrt(n)); the temperature uncertainty is not stated in the data set",
    "criterion": f"chi2/ndf <= {crit} for every primary table",
    "pass": all(fits[k]["chi2_ndf"] <= crit for k in primary),
    "fits": fits,
}
out.write_text(json.dumps(result, indent=1, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
sys.stdout.reconfigure(encoding="utf-8")
for k in primary:
    print(k, "chi2/ndf %.1f" % fits[k]["chi2_ndf"], "max dev %.1f %%" % fits[k]["max_abs_rel_dev_pct"])
print("pass:", result["pass"])
