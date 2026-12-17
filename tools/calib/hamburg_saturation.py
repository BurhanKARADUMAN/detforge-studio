"""V10: SiPM saturation fit on Hamburg #1 (KETEK PM1125, 25 um, N_pix=2304). WSL detforge env.

Usage: hamburg_saturation.py <hamburg_dir> <out_json>

Acceptance (written BEFORE the first run, never relaxed; same chi2 limit as benchmark C):
  A1 corner (T=20 C, Vov=5 V) fit:  chi2/ndf <= 3.0
  A2 corner fit: max |relative deviation| <= 5 % over points with I_ph >= 5 sigma_I
  A3 matrix scan (same file family, other T/V; NOT the #2 holdout): per-condition fit
     chi2/ndf <= 3.0 for every condition (reported, gate = all)
Model (physical, no ML): I_ph(T) = I_sat * (1 - exp(-T/T0)) + I_d, T = wheel transmission.
Error: sigma_I = std of the current readings (not divided by sqrt(n): n unknown) plus the
wheel-transmission error propagated with the local slope.
Dataset #2 (uhh_sipm_systematic) is a holdout and is never read here.
"""
import glob
import json
import os
import sys

import h5py
import numpy as np
from scipy.optimize import least_squares

CHI2_MAX = 3.0
DEV_MAX_PCT = 5.0
SIGMA_MIN = 5.0


def model(p, t):
    return p[0] * (1.0 - np.exp(-t / p[1])) + p[2]


def fit(t, st, i, si):
    """Fit |I| vs T with propagated T error (one iteration of effective variance)."""
    p = np.array([i.max() - i.min(), 0.1, i.min()])
    for _ in range(3):
        slope = p[0] / p[1] * np.exp(-t / p[1])
        sig = np.sqrt(si**2 + (slope * st) ** 2)
        r = least_squares(lambda q: (model(q, t) - i) / sig, p, x_scale=np.abs(p) + 1e-12, method="lm")
        p = r.x
    ndf = len(t) - 3
    chi2 = float(np.sum(r.fun**2))
    cov = np.linalg.pinv(r.jac.T @ r.jac)
    err = np.sqrt(np.diag(cov))
    resid = (i - model(p, t)) / np.maximum(i - p[2], 1e-30)
    mask = (i - p[2]) >= SIGMA_MIN * sig
    dev = float(np.max(np.abs(resid[mask]))) * 100.0 if mask.any() else float("nan")
    return {
        "I_sat_A": float(p[0]), "I_sat_err": float(err[0]),
        "T0": float(p[1]), "T0_err": float(err[1]),
        "I_dark_A": float(p[2]), "I_dark_err": float(err[2]),
        "chi2": chi2, "ndf": ndf, "chi2_ndf": chi2 / ndf,
        "max_dev_pct": dev, "n_points_ge_5sigma": int(mask.sum()),
    }


def read_current(g):
    # current is negative for the negative-bias convention; use the magnitude
    ang = g["wheel angle"][:].astype(int)  # wheel_attenuation_data.dat column 0 is the angle index
    return (ang, np.abs(g["current/laser only mean"][:]).astype(float), g["current/laser only std"][:].astype(float))


def main(hdir, out):
    w = np.loadtxt(os.path.join(hdir, "wheel_attenuation_data.dat"))
    res = {"model": "I = I_sat*(1-exp(-T/T0)) + I_d",
           "acceptance": {"chi2_ndf_max": CHI2_MAX, "max_dev_pct": DEV_MAX_PCT, "min_sigma": SIGMA_MIN}}
    corner = glob.glob(os.path.join(hdir, "corner_*.h5"))[0]
    with h5py.File(corner, "r") as f:
        g = f["measurements/temperature00/biasvoltage01/timedelta00"]
        ang, i, si = read_current(g)
        t, st = w[ang, 1], w[ang, 2]
        res["corner"] = {"file": os.path.basename(corner), "bias_V": float(g["biasvoltage"][()]),
                         "temperature_C": float(g["temperature"][()]), **fit(t, st, i, si)}
        pa = g["peakamp laser only"]
        amp = np.array([float(np.mean(pa[k])) for k in range(pa.shape[0])])
        res["corner"]["peakamp_fit"] = fit(t, st, amp, np.maximum(0.01 * amp, 1e-6))
        res["corner"]["peakamp_fit_note"] = "mean peak amplitude, 1% error assumed (std not read); cross-check of T0 only"
    matrix = glob.glob(os.path.join(hdir, "matrix_*.h5"))[0]
    conds = []
    with h5py.File(matrix, "r") as f:
        for tk in sorted(f["measurements"]):
            for bk in sorted(f["measurements"][tk]):
                g = f["measurements"][tk][bk]["timedelta00"]
                ang, i, si = read_current(g)
                t, st = w[ang, 1], w[ang, 2]
                conds.append({"group": f"{tk}/{bk}", "bias_V": float(g["biasvoltage"][()]),
                              "temperature_C": float(g["temperature"][()]), **fit(t, st, i, si)})
    res["matrix"] = {"file": os.path.basename(matrix), "conditions": conds}
    c = res["corner"]
    res["verdict"] = {
        "A1": c["chi2_ndf"] <= CHI2_MAX,
        "A2": bool(c["max_dev_pct"] <= DEV_MAX_PCT),
        "A3": all(x["chi2_ndf"] <= CHI2_MAX for x in conds),
    }
    with open(out, "w") as fh:
        json.dump(res, fh, indent=1)
    print(json.dumps(res["verdict"]), "corner chi2/ndf", round(c["chi2_ndf"], 2), "dev%", round(c["max_dev_pct"], 2),
          "T0", c["T0"], "peakamp T0", c["peakamp_fit"]["T0"])
    for x in conds:
        print(x["group"], x["bias_V"], x["temperature_C"], round(x["chi2_ndf"], 2), round(x["T0"], 4), x["I_sat_A"])


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
