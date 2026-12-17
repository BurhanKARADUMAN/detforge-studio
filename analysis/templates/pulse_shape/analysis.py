"""Pulse shape analysis: rise/fall time, time over threshold and CFD timing.

Input : waveform.csv (sample pulse at the electronics output: t_ns, current_ua, voltage_mv)
        and events.csv (per-event tau_rise_ns / tau_fall_ns of the scintillation pulse).
Method: baseline = median of the samples before the pulse (the first sample if the pulse starts
        at t = 0); polarity follows the largest excursion. Crossing times are interpolated
        linearly between samples.
        - rise time 10-90 %, fall time 90-10 % of the amplitude
        - leading edge (LE) time and time over threshold (ToT) at LE_THRESHOLD_MV
        - CFD: s(t) = f * v(t) - v(t - d); the timing point is the zero crossing of s on the
          leading edge. Its slope gives the noise-induced jitter: sigma_t = sigma_V / |ds/dt|.
Output: pulse_shape.csv, pulse_shape.png/svg, report.md.
"""
import numpy as np
import matplotlib.pyplot as plt

import detforge as df

# ---- settings ---------------------------------------------------------------------------
CFD_FRACTION = 0.3
CFD_DELAY_NS = None      # None or <= 0: use the measured 10-90 % rise time
LE_THRESHOLD_MV = None   # None: 5 % of the amplitude

run = df.load_run()
wf = run.waveform()
t = wf["t_ns"].to_numpy(float)
v = wf["voltage_mv"].to_numpy(float)
dt = t[1] - t[0]

i_ext = int(np.argmax(np.abs(v - v[0])))
pol = 1.0 if v[i_ext] >= v[0] else -1.0
# baseline: samples before the pulse leaves the noise band
pre = v[: max(1, int(np.argmax(np.abs(v - v[0]) > 0.02 * abs(v[i_ext] - v[0]))))]
base = float(np.median(pre))
y = pol * (v - base)                    # positive-going pulse
i_pk = int(np.argmax(y))
amp = float(y[i_pk])


def cross(level, start, stop, step):
    """First time y crosses `level` walking from `start` towards `stop` (linear interpolation)."""
    for i in range(start, stop, step):
        j = i + step
        if j < 0 or j >= len(y):
            break
        if (y[i] - level) * (y[j] - level) <= 0 and y[i] != y[j]:
            return t[i] + (level - y[i]) * (t[j] - t[i]) / (y[j] - y[i])
    return float("nan")


t10r = cross(0.1 * amp, i_pk, -1, -1)
t90r = cross(0.9 * amp, i_pk, -1, -1)
t90f = cross(0.9 * amp, i_pk, len(y), 1)
t10f = cross(0.1 * amp, i_pk, len(y), 1)
rise = t90r - t10r
fall = t10f - t90f
thr = LE_THRESHOLD_MV if LE_THRESHOLD_MV else 0.05 * amp
t_le = cross(thr, i_pk, -1, -1)
t_te = cross(thr, i_pk, len(y), 1)
tot = t_te - t_le

# ---- CFD -----------------------------------------------------------------------------------
delay = CFD_DELAY_NS if CFD_DELAY_NS and CFD_DELAY_NS > 0 else rise
y_del = np.interp(t - delay, t, y, left=0.0)
s = CFD_FRACTION * y - y_del
t_cfd, slope = float("nan"), float("nan")
for i in range(1, i_pk + int(round(delay / dt)) + 1):
    if i >= len(s):
        break
    if s[i - 1] > 0 >= s[i] or (s[i - 1] >= 0 > s[i]):
        t_cfd = t[i - 1] + s[i - 1] * dt / (s[i - 1] - s[i])
        slope = abs(s[i] - s[i - 1]) / dt
        break
jitter_per_mv = 1.0 / slope if slope == slope and slope > 0 else float("nan")
le_slope = np.interp(t_le, t[1:], np.diff(y) / dt) if t_le == t_le else float("nan")

ev = run.events()
taur = ev["tau_rise_ns"].dropna().to_numpy(float)
tauf = ev["tau_fall_ns"].dropna().to_numpy(float)

rows = [
    ("baseline_mv", base), ("amplitude_mv", amp), ("polarity", pol),
    ("peak_time_ns", t[i_pk]), ("rise_10_90_ns", rise), ("fall_90_10_ns", fall),
    ("le_threshold_mv", thr), ("le_time_ns", t_le), ("tot_ns", tot),
    ("cfd_fraction", CFD_FRACTION), ("cfd_delay_ns", delay), ("cfd_time_ns", t_cfd),
    ("cfd_slope_mv_per_ns", slope), ("cfd_jitter_ns_per_mv_noise", jitter_per_mv),
    ("le_jitter_ns_per_mv_noise", 1.0 / le_slope if le_slope > 0 else float("nan")),
    ("event_tau_rise_mean_ns", float(np.mean(taur)) if len(taur) else float("nan")),
    ("event_tau_fall_mean_ns", float(np.mean(tauf)) if len(tauf) else float("nan")),
]
df.save_table({"quantity": [r[0] for r in rows], "value": [r[1] for r in rows]},
              "pulse_shape", title="Pulse shape")

# ---- plots ---------------------------------------------------------------------------------
fig = plt.figure(figsize=(12, 7.5))
ax = fig.add_subplot(2, 2, (1, 2))
show = t <= min(t[-1], t10f + 3 * fall) if fall == fall else slice(None)
ax.plot(t[show], y[show], color="0.2", lw=1.3, label="pulse (baseline-subtracted)")
ax.plot(t[show], s[show], color="C0", lw=1, alpha=0.8, label="CFD signal f·v(t) − v(t−d)")
for lvl in (0.1, 0.9):
    ax.axhline(lvl * amp, color="0.75", lw=0.7, ls=":")
ax.axhline(thr, color="C2", lw=0.8, ls="--", label="LE threshold %.1f mV" % thr)
ax.axvspan(t10r, t90r, color="C3", alpha=0.12, label="rise %.2f ns" % rise)
ax.axvspan(t90f, t10f, color="C1", alpha=0.10, label="fall %.1f ns" % fall)
ax.axvline(t_cfd, color="C0", ls="--", lw=1, label="CFD t = %.2f ns" % t_cfd)
ax.axhline(0, color="0.6", lw=0.6)
ax.set_xlabel("t [ns]")
ax.set_ylabel("amplitude [mV]")
ax.legend(frameon=False, fontsize=8, ncol=2)


def tau_panel(ax, vals, color, label):
    """Histogram of a per-event time constant; a note instead if it does not vary (LOD-0)."""
    if len(vals) and np.ptp(vals) > 1e-9 * max(abs(vals).max(), 1.0):
        ax.hist(vals, bins=40, color=color, alpha=0.8)
        ax.set_ylabel("events")
    else:
        ax.text(0.5, 0.5, "%s constant: %.3f ns" % (label, vals[0]) if len(vals) else "no data",
                ha="center", va="center", transform=ax.transAxes)
        ax.set_yticks([])
    ax.set_xlabel("event %s [ns]" % label)


tau_panel(fig.add_subplot(2, 2, 3), taur, "C3", "τ_rise")
tau_panel(fig.add_subplot(2, 2, 4), tauf, "C1", "τ_fall")
fig.tight_layout()
df.save_figure(fig, "pulse_shape")

df.report("\n".join([
    "# Pulse shape",
    "",
    "| quantity | value |",
    "|---|---|",
    "| amplitude | %.2f mV (polarity %+d, baseline %.3f mV) |" % (amp, pol, base),
    "| rise time 10–90 %% | %.3f ns |" % rise,
    "| fall time 90–10 %% | %.2f ns |" % fall,
    "| leading edge @ %.1f mV | %.3f ns, ToT %.2f ns |" % (thr, t_le, tot),
    "| CFD (f = %.2f, d = %.2f ns) | %.3f ns, slope %.1f mV/ns |" % (CFD_FRACTION, delay, t_cfd, slope),
    "| timing jitter per 1 mV RMS noise | CFD %.4f ns, LE %.4f ns |"
    % (jitter_per_mv, 1.0 / le_slope if le_slope > 0 else float("nan")),
    "",
    "The sample waveform is a single representative event; the per-event τ_rise/τ_fall histograms "
    "show the spread of the scintillation pulse shape.",
]))
df.progress(1, 1)
print("rise %.4f ns fall %.4f ns cfd %.4f ns amp %.3f mV" % (rise, fall, t_cfd, amp))
