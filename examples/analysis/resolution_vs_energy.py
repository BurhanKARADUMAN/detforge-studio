"""Example analysis (docs/manual/analiz.md): pulse-height spread vs. deposited energy.

Bins the events of a study run in deposited energy and reports, per bin, the mean pulse height
and its relative spread (FWHM/mean of a Gaussian approximation, 2.355 * std / mean). For a
photon-statistics-limited detector the spread follows a / sqrt(E); the fit of that law is
written to the report.

Run it on an archived study:
    df-studio analyze <run_id> examples/analysis/resolution_vs_energy.py
or open it in the Studio Analysis tab ("empty script", paste, Run).
"""
import numpy as np
import matplotlib.pyplot as plt

import detforge as df

N_BINS = 12            # energy bins between MIN_KEV and the source energy
MIN_KEV = 30.0         # below this the bins hold too few photoelectrons to be meaningful
MIN_EVENTS = 30        # bins with fewer events are skipped

run = df.load_run()
if run.kind != "study":
    raise SystemExit("needs a study run")
ev = run.events().dropna(subset=["edep_kev", "peak_mv"])
e_max = float(run.summary.get("source_energy_kev") or ev.edep_kev.max())
edges = np.linspace(MIN_KEV, e_max * 1.01, N_BINS + 1)

rows = []
for i, (lo, hi) in enumerate(zip(edges[:-1], edges[1:])):
    sel = ev[(ev.edep_kev >= lo) & (ev.edep_kev < hi)]
    if len(sel) >= MIN_EVENTS:
        # remove the energy slope inside the bin before measuring the spread
        k, c = np.polyfit(sel.edep_kev, sel.peak_mv, 1)
        resid = sel.peak_mv - (k * sel.edep_kev + c)
        mean = float(sel.peak_mv.mean())
        rows.append({
            "e_center_kev": float(sel.edep_kev.mean()),
            "events": len(sel),
            "mean_peak_mv": mean,
            "fwhm_rel_pct": 100.0 * 2.3548 * float(resid.std(ddof=1)) / mean,
        })
    df.progress(i + 1, N_BINS)

if len(rows) < 3:
    raise SystemExit("fewer than 3 populated energy bins")
e = np.array([r["e_center_kev"] for r in rows])
r = np.array([r["fwhm_rel_pct"] for r in rows])
# least squares for r = a / sqrt(E)
a = float(np.sum(r / np.sqrt(e)) / np.sum(1.0 / e))
df.save_table(rows, "resolution_vs_energy", title="Relative pulse-height spread per energy bin")

fig, ax = plt.subplots(figsize=(6.5, 4))
ax.plot(e, r, "o", label="events")
et = np.linspace(e.min(), e.max(), 200)
ax.plot(et, a / np.sqrt(et), "-", label="a/√E, a = %.1f %%·√keV" % a)
ax.set_xlabel("deposited energy [keV]")
ax.set_ylabel("FWHM / mean [%]")
ax.legend(frameon=False)
df.save_figure(fig, "resolution_vs_energy")

r_src = a / np.sqrt(e_max)
df.report("\n".join([
    "# Resolution vs. energy",
    "",
    "Fit r(E) = a/√E: a = %.2f %%·√keV → %.2f %% at %.0f keV (%d bins)." % (a, r_src, e_max, len(rows)),
]))
print("a %.4f r_src %.4f bins %d" % (a, r_src, len(rows)))
