"""MCA energy calibration: pulse height [mV] -> deposited energy [keV].

A simulation knows the true deposit of every event, so the response can be fitted directly:
    peak_mv = gain * E + offset            (linear)
    peak_mv = c2 * E^2 + gain2 * E + off2   (quadratic, shows non-linearity, e.g. SiPM saturation)
Events clipped at the output rail are excluded. The integral non-linearity (INL) is the largest
deviation of the event-averaged response (per energy bin) from the straight line, relative to
full scale.

A measurement only has known lines. The "line" calibration mimics that: the photopeak position
of each line in LINES_KEV (default: the source energy) plus the origin give a two-point (or
least-squares) line. Comparing both shows how good a one-line calibration is.

Output: calibration.csv, calibrated_spectrum.csv (keV), calibration.png/svg, report.md.
"""
import numpy as np
import matplotlib.pyplot as plt

import detforge as df

# ---- settings ---------------------------------------------------------------------------
LINES_KEV = []        # known lines [keV]; empty -> the source energy of the run
BIN_KEV = 5.0         # bin width of the calibrated spectrum
CLIP_MARGIN = 0.995   # peak >= CLIP_MARGIN * rail counts as clipped
LINE_WINDOW_KEV = 15  # events with |E - line| < window define the line's peak position

run = df.load_run()
if run.kind != "study":
    raise SystemExit("mca_calibration needs a study run (this is a %s run)" % run.kind)
ev = run.events()
rail_mv = run.report["sample_waveform"]["rail_v"] * 1000.0
e = ev["edep_kev"].to_numpy(float)
v = ev["peak_mv"].to_numpy(float)
ok = np.isfinite(e) & np.isfinite(v) & (v < CLIP_MARGIN * rail_mv) & (e > 0)
n_clipped = int(np.sum(np.isfinite(v) & (v >= CLIP_MARGIN * rail_mv)))
if ok.sum() < 20:
    raise SystemExit("fewer than 20 unclipped events; cannot calibrate")
e_ok, v_ok = e[ok], v[ok]

# ---- direct response fits ------------------------------------------------------------------
gain, offset = np.polyfit(e_ok, v_ok, 1)
c2, gain2, off2 = np.polyfit(e_ok, v_ok, 2)
resid = v_ok - (gain * e_ok + offset)
noise_mv = float(np.std(resid))

# INL from the mean response in energy bins (removes the per-event statistical spread)
bins = np.linspace(e_ok.min(), e_ok.max(), 21)
idx = np.digitize(e_ok, bins) - 1
centers, means = [], []
for k in range(len(bins) - 1):
    sel = idx == k
    if sel.sum() >= 5:
        centers.append(e_ok[sel].mean())
        means.append(v_ok[sel].mean())
centers, means = np.array(centers), np.array(means)
full_scale = gain * e_ok.max() + offset
inl_pct = 100.0 * np.max(np.abs(means - (gain * centers + offset))) / full_scale

# ---- line calibration (what a measurement would do) ------------------------------------------
lines = list(LINES_KEV) or [float(run.summary.get("source_energy_kev", 0.0))]
pos = []
for line in lines:
    sel = ok & (np.abs(e - line) < LINE_WINDOW_KEV)
    if sel.sum() < 10:
        raise SystemExit("line %.1f keV: fewer than 10 events near it" % line)
    pos.append(float(np.median(v[sel])))
xs = np.array([0.0] + lines)
ys = np.array([0.0] + pos)
line_gain, line_off = np.polyfit(xs, ys, 1)
# energy error of the line calibration over the deposited-energy range
e_test = np.linspace(e_ok.min(), e_ok.max(), 50)
true_v = c2 * e_test ** 2 + gain2 * e_test + off2
e_from_line = (true_v - line_off) / line_gain
line_err_kev = float(np.max(np.abs(e_from_line - e_test)))

df.save_table({
    "quantity": ["gain_mv_per_kev", "offset_mv", "quad_c2_mv_per_kev2", "quad_gain_mv_per_kev",
                 "quad_offset_mv", "inl_pct", "residual_rms_mv", "line_gain_mv_per_kev",
                 "line_offset_mv", "line_cal_max_error_kev", "events_used", "events_clipped"],
    "value": [gain, offset, c2, gain2, off2, inl_pct, noise_mv, line_gain, line_off,
              line_err_kev, int(ok.sum()), n_clipped],
}, "calibration", title="Energy calibration")

# calibrated spectrum with the linear response fit (all events, clipped ones included)
e_cal = (v[np.isfinite(v)] - offset) / gain
edges = np.arange(0.0, max(e_cal.max(), 1.0) + BIN_KEV, BIN_KEV)
counts, edges = np.histogram(e_cal, bins=edges)
centers_kev = 0.5 * (edges[1:] + edges[:-1])
df.save_table({"energy_kev": centers_kev, "counts": counts}, "calibrated_spectrum",
              title="Calibrated spectrum (keV)")

# ---- plots -------------------------------------------------------------------------------
fig, axes = plt.subplots(1, 3, figsize=(13, 4))
sub = np.random.default_rng(0).choice(len(e_ok), size=min(3000, len(e_ok)), replace=False)
axes[0].plot(e_ok[sub], v_ok[sub], ".", ms=2, alpha=0.4, color="0.4", label="events")
et = np.linspace(0, e_ok.max(), 200)
axes[0].plot(et, gain * et + offset, color="C3", label="linear fit")
axes[0].plot(et, c2 * et ** 2 + gain2 * et + off2, "--", color="C0", label="quadratic fit")
axes[0].plot(xs, ys, "s", color="C2", label="line calibration points")
axes[0].set_xlabel("deposited energy [keV]")
axes[0].set_ylabel("pulse height [mV]")
axes[0].legend(frameon=False, fontsize=8)
axes[1].plot(centers, means - (gain * centers + offset), "o-", color="C3")
axes[1].axhline(0, color="0.6", lw=0.8)
axes[1].set_xlabel("deposited energy [keV]")
axes[1].set_ylabel("mean residual [mV]")
axes[1].set_title("INL %.2f %% of full scale" % inl_pct, fontsize=10)
axes[2].step(centers_kev, counts, where="mid", color="0.3")
for line in lines:
    axes[2].axvline(line, color="C2", ls=":")
axes[2].set_xlabel("calibrated energy [keV]")
axes[2].set_ylabel("counts / %.0f keV" % BIN_KEV)
fig.tight_layout()
df.save_figure(fig, "calibration")

df.report("\n".join([
    "# Energy calibration",
    "",
    "| quantity | value |",
    "|---|---|",
    "| gain (linear fit) | %.5f mV/keV |" % gain,
    "| offset | %.3f mV |" % offset,
    "| quadratic term | %.3e mV/keV² |" % c2,
    "| integral non-linearity | %.2f %% of full scale |" % inl_pct,
    "| residual RMS (per event) | %.2f mV |" % noise_mv,
    "| line calibration (%s keV + origin) | %.5f mV/keV, offset %.3f mV |"
    % (", ".join("%.1f" % l for l in lines), line_gain, line_off),
    "| max energy error of the line calibration | %.1f keV |" % line_err_kev,
    "| events used / clipped | %d / %d |" % (ok.sum(), n_clipped),
]))
df.progress(1, 1)
print("gain %.6f mV/keV offset %.4f mV INL %.3f %% line_gain %.6f" % (gain, offset, inl_pct, line_gain))
