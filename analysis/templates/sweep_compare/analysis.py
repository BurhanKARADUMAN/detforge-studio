"""Sweep comparison plots.

Input : sweep.csv / sweep.json of a sweep run (one row per parameter value).
Output: sweep_summary.csv (points + log-log sensitivities), sweep_compare.png/svg, report.md.

Sensitivity of a quantity y to the swept parameter x at each point:
    S = d ln y / d ln x   (central differences on the sorted points; S = 1 means y ~ x)
A point counts as clipped if SPICE reported rail-clipped events or more than MAX_NEAR_RAIL_PCT
of the pulse peaks are within 8 % of the output rail (clipped_fraction_pct; compression there
makes the resolution look artificially good). The best point is the lowest resolution among
the unclipped points (all points if every point clips). COMPARE_RUNS overlays other sweep runs of the same parameter.
"""

import numpy as np
import matplotlib.pyplot as plt

import detforge as df

# ---- settings ---------------------------------------------------------------------------
COMPARE_RUNS = []   # other sweep run ids, e.g. ["20261206-110322-000"]
LOG_X = None        # None: automatic (log if max/min > 10)
MAX_NEAR_RAIL_PCT = 1.0  # more near-rail peaks than this marks the point as clipped

QUANTITIES = [      # (column, axis label)
    ("photopeak_mv", "photopeak [mV]"),
    ("fwhm_mv", "FWHM [mV]"),
    ("resolution_pct", "resolution FWHM/mean [%]"),
    ("mean_charge_pc", "mean charge [pC]"),
]

run = df.load_run()
if run.kind != "sweep":
    raise SystemExit("sweep_compare needs a sweep run (this is a %s run)" % run.kind)
meta = run.json("sweep.json")
param, unit = meta.get("parameter", "value"), meta.get("unit", "")
xlabel = "%s [%s]" % (param, unit) if unit else param


def sorted_points(r):
    t = r.sweep().sort_values("value").reset_index(drop=True)
    near = t["clipped_fraction_pct"] if "clipped_fraction_pct" in t else 0.0  # older archives
    t["near_rail_pct"] = near
    t["clipped"] = (t["clipped_events"] > 0) | (t["near_rail_pct"] > MAX_NEAR_RAIL_PCT)
    return t


def log_slope(x, y):
    x, y = np.asarray(x, float), np.asarray(y, float)
    ok = (x > 0) & (y > 0)
    out = np.full(len(x), np.nan)
    if ok.sum() >= 2:
        out[ok] = np.gradient(np.log(y[ok]), np.log(x[ok]))
    return out


pts = sorted_points(run)
x = pts["value"].to_numpy(float)
summary = {"value": x}
for col, _ in QUANTITIES:
    summary[col] = pts[col].to_numpy(float)
    summary["S_" + col] = log_slope(x, pts[col])
summary["clipped_events"] = pts["clipped_events"].to_numpy(int)
summary["near_rail_pct"] = pts["near_rail_pct"].to_numpy(float)
summary["clipped"] = pts["clipped"].to_numpy(bool)
df.save_table(summary, "sweep_summary", title="Sweep points and log-log sensitivities")

clean = pts[~pts["clipped"]]
cand = clean if len(clean) else pts
best = cand.loc[cand["resolution_pct"].idxmin()]

others = []
runs_dir = run.path.parent
for rid in COMPARE_RUNS:
    o = df.load_run(rid, runs_dir=runs_dir)
    if o.kind != "sweep" or o.json("sweep.json").get("parameter") != param:
        print("skipping %s: not a sweep of %s" % (rid, param))
        continue
    others.append((rid, sorted_points(o)))

log_x = LOG_X if LOG_X is not None else (x.min() > 0 and x.max() / x.min() > 10)

# ---- plots ---------------------------------------------------------------------------------
fig, axes = plt.subplots(2, 3, figsize=(13, 7.5))
axes = axes.ravel()
series = [(run.run_id, pts)] + others
for k, (col, label) in enumerate(QUANTITIES):
    ax = axes[k]
    for i, (rid, t) in enumerate(series):
        ax.plot(t["value"], t[col], "o-", ms=4, color="C%d" % i, label=rid)
        clip = t[t["clipped"]]
        if len(clip):
            ax.plot(clip["value"], clip[col], "x", ms=8, color="C3")
    ax.axvline(best["value"], color="0.6", ls=":", lw=1)
    ax.set_ylabel(label)
    ax.set_xlabel(xlabel)
    if log_x:
        ax.set_xscale("log")
axes[0].legend(frameon=False, fontsize=8)
ax = axes[4]
for i, (rid, t) in enumerate(series):
    ax.plot(t["value"], t["near_rail_pct"], "o-", ms=4, color="C%d" % i)
ax.axhline(MAX_NEAR_RAIL_PCT, color="C3", ls=":", lw=1)
ax.set_xlabel(xlabel)
ax.set_ylabel("peaks near the rail [%]")
if log_x:
    ax.set_xscale("log")
ax = axes[5]
for col, label in QUANTITIES[:3]:
    ax.plot(x, summary["S_" + col], "o-", ms=4, label=col)
ax.axhline(0, color="0.6", lw=0.8)
ax.axhline(1, color="0.8", lw=0.8, ls=":")
ax.set_xlabel(xlabel)
ax.set_ylabel("d ln y / d ln %s" % param)
ax.legend(frameon=False, fontsize=8)
if log_x:
    ax.set_xscale("log")
fig.suptitle("Sweep of %s — best resolution %.3f %% at %g %s (x = clipped)"
             % (param, best["resolution_pct"], best["value"], unit), fontsize=11)
fig.tight_layout()
df.save_figure(fig, "sweep_compare")

lines = [
    "# Sweep of %s" % param,
    "",
    "| %s | photopeak [mV] | FWHM [mV] | resolution [%%] | S(photopeak) | near rail [%%] | clipped |" % xlabel,
    "|---|---|---|---|---|---|---|",
]
for i in range(len(x)):
    lines.append("| %g | %.2f | %.2f | %.3f | %.3f | %.1f | %s |" % (
        x[i], summary["photopeak_mv"][i], summary["fwhm_mv"][i], summary["resolution_pct"][i],
        summary["S_photopeak_mv"][i], summary["near_rail_pct"][i],
        "yes" if summary["clipped"][i] else "no"))
lines += ["", "Best resolution without clipping: **%.3f %%** at %s = %g %s."
          % (best["resolution_pct"], param, best["value"], unit)]
if len(clean) == 0:
    lines.append("Every point is clipped; the best point is taken over all points.")
if others:
    lines.append("Compared with: " + ", ".join(r for r, _ in others) + ".")
df.report("\n".join(lines))
df.progress(1, 1)
print("points %d best %g res %.4f" % (len(x), best["value"], best["resolution_pct"]))
