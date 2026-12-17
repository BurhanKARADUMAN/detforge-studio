"""Photopeak Gaussian fit and energy resolution (FWHM).

Input : spectrum.csv (coarse MCA, used to locate the peak), events.csv (per-event peak_mv,
        histogrammed finely around the peak for the fit) and report.json (engine fit, clipping).
Model : A * exp(-(x - mu)^2 / (2 sigma^2)) + b0 + b1 * (x - mu), fitted with Poisson weights
        inside mu +/- WINDOW_SIGMA * sigma (two passes: the window follows the fit).
        The fit histogram has BINS_PER_SIGMA bins per sigma, so the result does not depend on
        the MCA bin count of the project.
Output: photopeak_fit.csv (parameters + 1-sigma errors), photopeak.png/svg, report.md.

Resolution R = FWHM / mu with FWHM = 2 sqrt(2 ln 2) sigma ~ 2.3548 sigma.
"""
import math

import matplotlib.pyplot as plt
import numpy as np
from scipy.optimize import curve_fit

import detforge as df

# ---- settings ---------------------------------------------------------------------------
WINDOW_SIGMA = 2.5        # fit window half-width in units of sigma
MIN_PEAK_FRACTION = 0.2   # a peak candidate must reach this fraction of the tallest bin
BINS_PER_SIGMA = 4        # fit histogram resolution
FWHM_FACTOR = 2.0 * math.sqrt(2.0 * math.log(2.0))

run = df.load_run()
if run.kind != "study":
    raise SystemExit("photopeak_fwhm needs a study run (this is a %s run)" % run.kind)

spec = run.spectrum()
x = spec["bin_center_mv"].to_numpy(float)
y = spec["counts"].to_numpy(float)
bin_w = x[1] - x[0]


def find_photopeak(x, y):
    """Highest-energy local maximum of the 3-bin smoothed spectrum above MIN_PEAK_FRACTION."""
    ys = np.convolve(y, np.ones(3) / 3.0, mode="same")
    floor = MIN_PEAK_FRACTION * ys.max()
    cands = [i for i in range(1, len(ys) - 1)
             if ys[i] >= ys[i - 1] and ys[i] >= ys[i + 1] and ys[i] >= floor]
    if not cands:
        raise SystemExit("no photopeak candidate found")
    i = max(cands)
    # width guess from the half-maximum points around the candidate
    half = ys[i] / 2.0
    lo = i
    while lo > 0 and ys[lo] > half:
        lo -= 1
    hi = i
    while hi < len(ys) - 1 and ys[hi] > half:
        hi += 1
    sigma = max((x[hi] - x[lo]) / FWHM_FACTOR, bin_w)
    return x[i], sigma, ys[i]


def model(x, a, mu, sigma, b0, b1):
    return a * np.exp(-0.5 * ((x - mu) / sigma) ** 2) + b0 + b1 * (x - mu)


mu, sigma, _ = find_photopeak(x, y)

peaks = run.events()["peak_mv"].dropna().to_numpy(float)


def fine_histogram(mu, sigma):
    """Histogram of the per-event pulse heights, BINS_PER_SIGMA bins per sigma."""
    width = sigma / BINS_PER_SIGMA
    edges = np.arange(mu - 6 * sigma, mu + 6 * sigma + width, width)
    counts, edges = np.histogram(peaks, bins=edges)
    return 0.5 * (edges[1:] + edges[:-1]), counts.astype(float), width


params, cov = None, None
for _ in range(3):
    # rebin around the current estimate, then fit
    xs, ys, width = fine_histogram(mu, sigma)
    amp = ys.max()
    m = (xs > mu - WINDOW_SIGMA * sigma) & (xs < mu + WINDOW_SIGMA * sigma)
    if m.sum() < 6:
        raise SystemExit("fit window has fewer than 6 bins; increase WINDOW_SIGMA")
    p0 = [amp, mu, sigma, max(np.min(ys[m]), 0.0), 0.0]
    err = np.sqrt(np.maximum(ys[m], 1.0))  # Poisson; empty bins weighted as 1 count
    params, cov = curve_fit(model, xs[m], ys[m], p0=p0, sigma=err, absolute_sigma=True, maxfev=20000)
    amp, mu, sigma = params[0], params[1], abs(params[2])

perr = np.sqrt(np.diag(cov))
mu_err, sigma_err = perr[1], perr[2]
fwhm = FWHM_FACTOR * sigma
fwhm_err = FWHM_FACTOR * sigma_err
res = 100.0 * fwhm / mu
res_err = res * math.hypot(sigma_err / sigma, mu_err / mu)
m = (xs > mu - WINDOW_SIGMA * sigma) & (xs < mu + WINDOW_SIGMA * sigma)
resid = (ys[m] - model(xs[m], *params)) / np.sqrt(np.maximum(ys[m], 1.0))
ndf = int(m.sum()) - len(params)
chi2 = float(np.sum(resid ** 2))
peak_counts = float(np.sum(ys[m]))

rows = [
    ("mean_mv", mu, mu_err),
    ("sigma_mv", sigma, sigma_err),
    ("fwhm_mv", fwhm, fwhm_err),
    ("resolution_pct", res, res_err),
    ("amplitude", params[0], perr[0]),
    ("background_b0", params[3], perr[3]),
    ("background_b1_per_mv", params[4], perr[4]),
    ("chi2", chi2, float("nan")),
    ("ndf", ndf, float("nan")),
    ("window_counts", peak_counts, math.sqrt(peak_counts)),
]
df.save_table({"quantity": [r[0] for r in rows],
               "value": [r[1] for r in rows],
               "error": [r[2] for r in rows]},
              "photopeak_fit", title="Photopeak fit")

# ---- plot --------------------------------------------------------------------------------
fig, (ax, axr) = plt.subplots(2, 1, figsize=(7, 5.5), sharex=True,
                              gridspec_kw={"height_ratios": [3, 1]})
ax.step(xs, ys, where="mid", color="0.35", lw=1, label="events, %.2f mV bins" % width)
xf = np.linspace(xs[m][0], xs[m][-1], 400)
ax.plot(xf, model(xf, *params), color="C3", lw=2,
        label="fit: FWHM %.1f mV, R = %.2f %%" % (fwhm, res))
ax.axvspan(mu - fwhm / 2, mu + fwhm / 2, color="C3", alpha=0.08)
ax.set_ylabel("counts / %.2f mV" % width)
ax.set_title("%s — photopeak" % run.manifest.get("project_name", run.run_id), fontsize=10)
ax.legend(frameon=False)
axr.axhline(0, color="0.6", lw=0.8)
axr.plot(xs[m], resid, "o", ms=3, color="C0")
axr.set_ylabel("pull")
axr.set_xlabel("pulse height [mV]")
df.save_figure(fig, "photopeak")

# ---- report ------------------------------------------------------------------------------
lines = [
    "# Photopeak fit",
    "",
    "| quantity | value |",
    "|---|---|",
    "| mean | %.3f ± %.3f mV |" % (mu, mu_err),
    "| sigma | %.3f ± %.3f mV |" % (sigma, sigma_err),
    "| FWHM | %.3f ± %.3f mV |" % (fwhm, fwhm_err),
    "| resolution (FWHM/mean) | %.3f ± %.3f %% |" % (res, res_err),
    "| chi2 / ndf | %.1f / %d |" % (chi2, ndf),
]
energy = run.summary.get("source_energy_kev")
if energy:
    lines.append("| FWHM in energy (linear scale through 0) | %.1f keV at %.0f keV |" % (res / 100 * energy, energy))
eng = run.photopeak()
if eng:
    lines += ["", "Engine fit: mean %.3f mV, FWHM %.3f mV, R = %.3f %% (difference in R: %+.3f points)."
              % (eng["mean_mv"], eng["fwhm_mv"], eng["resolution_pct"], res - eng["resolution_pct"])]
clipped = run.report.get("analysis", {}).get("clipped_fraction_pct", 0.0)
if clipped > 1.0:
    lines += ["", "**Warning:** %.1f %% of the pulses are clipped at the output rail; "
              "the peak position and width are not reliable." % clipped]
df.report("\n".join(lines))
df.progress(1, 1)
print("mean %.4f mV  FWHM %.4f mV  R %.4f %%  chi2/ndf %.1f/%d" % (mu, fwhm, res, chi2, ndf))
