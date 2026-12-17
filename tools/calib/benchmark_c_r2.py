#!/usr/bin/env python3
"""V1: benchmark c rerun (r2). Writes results_r2.json and a .dfcomp proposal.

Criterion and model are registered in benchmark.json -> rerun_r2 (before this run).
result.json (first run) is not touched. Run from the repository root with `py -I`.
"""
import csv
import json
import sys
from pathlib import Path

import numpy as np
from scipy.optimize import least_squares

K_B = 8.617333262e-5  # eV/K
T_REF = 298.15
ds = Path("calibration/derived/flexray_sipm_dcr_temperature")
bdir = Path("validation/benchmarks/c_sipm_noise_open_data")
first = json.load(open(bdir / "result.json", encoding="utf-8"))
reg = json.load(open(bdir / "benchmark.json", encoding="utf-8"))["rerun_r2"]["acceptance"]
crit = reg["fit_chi2_ndf_max"]


def model(t, p):
    a, ea, g, b = p
    th = a * (t / T_REF) ** 1.5 * np.exp(-(ea / K_B) * (1 / t - 1 / T_REF))
    return th * (1 + g * (T_REF - t)) + b


def fit(t, y, e):
    best = None
    for ea0 in (0.3, 0.5, 0.7, 0.9, 1.1, 1.4):
        for g0 in (0.0, 0.002, 0.01, 0.03):
            p0 = [y[0], ea0, g0, 0.01 * y[0]]
            r = least_squares(
                lambda p: (model(t, p) - y) / e,
                p0,
                bounds=([0, 0.2, 0, 0], [np.inf, 1.5, 1.0, np.inf]),
                x_scale="jac",
                xtol=1e-14,
                ftol=1e-14,
                gtol=1e-14,
                max_nfev=5000,
            )
            if best is None or r.cost < best.cost:
                best = r
    r = best
    chi2 = 2 * r.cost
    ndf = len(y) - 4
    jac = r.jac
    try:
        cov = np.linalg.inv(jac.T @ jac)
        err = np.sqrt(np.diag(cov))
    except np.linalg.LinAlgError:
        err = np.full(4, float("nan"))
    return r.x, err, chi2, ndf


fits = {}
for name, meta in first["fits"].items():
    rows = list(csv.DictReader(open(ds / f"{name}.csv", encoding="utf-8")))
    t = np.array([float(r["temperature_k"]) for r in rows])
    y = np.array([float(r["dcr_kcps"]) for r in rows])
    e = np.array([float(r["dcr_err_kcps"]) for r in rows])
    p, err, chi2, ndf = fit(t, y, e)
    k = 4
    aic_new = chi2 + 2 * k
    aic_old = meta["chi2"] + 2 * 2
    resid = [
        {"temperature_c": round(float(tt - 273.15), 2), "rel_dev_pct": round(float(100 * (yy / model(tt, p) - 1)), 2)}
        for tt, yy in zip(t, y)
    ]
    pull_runs = int(sum(1 for i in range(1, len(resid)) if resid[i]["rel_dev_pct"] * resid[i - 1]["rel_dev_pct"] < 0))
    # Diagnostic only (not an acceptance): relative systematic error per point that, added in
    # quadrature to the statistical error, gives chi2/ndf = 1 for the FIRST model's residuals.
    from scipy.optimize import brentq

    dev = np.array([x["rel_dev_pct"] for x in meta["residuals"]]) / 100
    stat_rel = e / y
    ndf1 = meta["ndf"]
    sys_rel = brentq(lambda s: float(np.sum(dev**2 / (stat_rel**2 + s**2))) - ndf1, 0.0, 1.0)
    fits[name] = {
        "diagnostic_first_model_sys_rel_pct_for_chi2ndf_1": round(100 * sys_rel, 2),
        "role": meta["role"],
        "sensor": meta["sensor"],
        "bias_v": meta["bias_v"],
        "params": {
            "dark_count_rate_kcps_at_25c": [p[0], err[0]],
            "activation_energy_ev": [p[1], err[1]],
            "overvoltage_slope_per_k": [p[2], err[2]],
            "tunnelling_floor_kcps": [p[3], err[3]],
        },
        "at_bound": [bool(p[1] <= 0.2001 or p[1] >= 1.4999), bool(p[2] <= 1e-9), bool(p[3] <= 1e-9)],
        "chi2": float(chi2),
        "ndf": ndf,
        "chi2_ndf": float(chi2 / ndf),
        "first_chi2_ndf": meta["chi2_ndf"],
        "delta_aic_vs_first": float(aic_old - aic_new),
        "max_abs_rel_dev_pct": max(abs(x["rel_dev_pct"]) for x in resid),
        "sign_changes_in_residuals": pull_runs,
        "residuals": resid,
    }

primary = [k for k, v in fits.items() if v["role"] == "primary"]
passed = all(fits[k]["chi2_ndf"] <= crit for k in primary)
supported = {k: fits[k]["delta_aic_vs_first"] > 10 for k in primary}
result = {
    "schema": "detforge.benchmark.result/v1",
    "benchmark": "c_sipm_noise_open_data",
    "run": "r2",
    "date": "2026-12-09",
    "task": "V1",
    "registered_in": "benchmark.json -> rerun_r2 (written before this run)",
    "first_run": "result.json, kept unchanged (chi2/ndf 18.3 and 726, FAIL)",
    "model": "DCR(T) = A*(T/Tref)^1.5*exp(-(Ea/k)(1/T-1/Tref))*(1+g*(Tref-T)) + B",
    "not_measured": "dVbr/dT and Vov are NOT in the data set; g = (dVbr/dT)/Vov is fitted, not derived, and is degenerate with Ea",
    "errors": "statistical only, same as the first run",
    "criterion": f"chi2/ndf <= {crit} for every primary table, and delta-AIC > 10 vs the first model",
    "pass": passed,
    "aic_supported": supported,
    "fits": fits,
}
(bdir / "results_r2.json").write_text(json.dumps(result, indent=1, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")

prop = Path("calibration/proposals")
prop.mkdir(parents=True, exist_ok=True)
dfcomp = {
    "schema": "detforge.calibration.suggestion/v1",
    "status": "PROPOSAL, not applied, benchmark c r2 pass=%s" % passed,
    "note": "engine (df-engine-lod0) has no T^1.5/Arrhenius/Vov/tunnelling terms; adopting needs a K decision",
    "component": "hamamatsu_s13360 (sensor)",
    "source": "validation/benchmarks/c_sipm_noise_open_data/results_r2.json",
    "fits": {k: v["params"] | {"chi2_ndf": v["chi2_ndf"]} for k, v in fits.items()},
}
(prop / "sipm_dcr_temperature_r2.dfcomp.json").write_text(json.dumps(dfcomp, indent=1) + "\n", encoding="utf-8", newline="\n")

sys.stdout.reconfigure(encoding="utf-8")
for k, v in fits.items():
    print(k, "chi2/ndf %.2f (first %.1f)" % (v["chi2_ndf"], v["first_chi2_ndf"]), "dAIC %.1f" % v["delta_aic_vs_first"],
          "max dev %.1f%%" % v["max_abs_rel_dev_pct"], "bounds", v["at_bound"], [round(x[0], 4) for x in v["params"].values()])
print("pass:", passed)
