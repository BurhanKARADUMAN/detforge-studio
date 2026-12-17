"""Light collection efficiency and photoelectron statistics.

Input : events.csv (edep_kev, interaction, n_optical_photons, n_pe), project.dfproj.json
        (sensor.optical_collection_eff), report.json (engine resolution).
Quantities (ratios of sums over events, so large deposits weigh more, as in a measurement):
    light yield          Y   = sum(n_optical_photons) / sum(edep)   [photons/keV]
    photoelectron yield  Ype = sum(n_pe) / sum(edep)                [p.e./keV]
    detection efficiency eps = sum(n_pe) / sum(n_optical_photons)   = LCE x PDE_eff
    PDE_eff = eps / LCE, with LCE = optical_collection_eff of the project (if set)
Photopeak events (|E - E_source| < PHOTOPEAK_WINDOW_KEV):
    statistical limit  R_stat = 2.355 / sqrt(<N_pe>)
    excess noise       ENF = var(N_pe) / <N_pe>  (1 for pure Poisson, >1 with extra spread)
Output: light_collection.csv, light_by_interaction.csv, light_collection.png/svg, report.md.
"""
import math

import numpy as np
import matplotlib.pyplot as plt

import detforge as df

# ---- settings ---------------------------------------------------------------------------
PHOTOPEAK_WINDOW_KEV = 5.0

run = df.load_run()
ev = run.events().dropna(subset=["edep_kev", "n_optical_photons", "n_pe"])
ev = ev[ev["edep_kev"] > 0]
if len(ev) < 10:
    raise SystemExit("fewer than 10 events with a deposit")
e = ev["edep_kev"].to_numpy(float)
nph = ev["n_optical_photons"].to_numpy(float)
npe = ev["n_pe"].to_numpy(float)

ly = nph.sum() / e.sum()
pey = npe.sum() / e.sum()
eps = npe.sum() / nph.sum()
lce = run.project.get("sensor", {}).get("optical_collection_eff")
pde_eff = eps / lce if lce else float("nan")

e_src = float(run.summary.get("source_energy_kev") or e.max())
pk = np.abs(e - e_src) < PHOTOPEAK_WINDOW_KEV
n_pk = int(pk.sum())
if n_pk >= 10:
    mean_pk = float(npe[pk].mean())
    var_pk = float(npe[pk].var(ddof=1))
    r_stat = 100.0 * 2.3548 / math.sqrt(mean_pk)
    enf = var_pk / mean_pk
    r_npe = 100.0 * 2.3548 * math.sqrt(var_pk) / mean_pk
else:
    mean_pk = var_pk = r_stat = enf = r_npe = float("nan")
fit = run.photopeak() or {}
r_meas = fit.get("resolution_pct", float("nan"))

df.save_table({
    "quantity": ["light_yield_ph_per_kev", "pe_yield_per_kev", "detection_eff", "lce_project",
                 "pde_eff", "photopeak_events", "photopeak_mean_npe", "photopeak_var_npe",
                 "excess_noise_factor", "resolution_stat_limit_pct", "resolution_npe_pct",
                 "resolution_measured_pct"],
    "value": [ly, pey, eps, lce if lce else float("nan"), pde_eff, n_pk, mean_pk, var_pk, enf,
              r_stat, r_npe, r_meas],
}, "light_collection", title="Light collection")

groups = ev.groupby("interaction")
by = {"interaction": [], "events": [], "light_yield_ph_per_kev": [], "pe_yield_per_kev": [],
      "detection_eff": []}
for name, g in groups:
    by["interaction"].append(name)
    by["events"].append(len(g))
    by["light_yield_ph_per_kev"].append(g.n_optical_photons.sum() / g.edep_kev.sum())
    by["pe_yield_per_kev"].append(g.n_pe.sum() / g.edep_kev.sum())
    by["detection_eff"].append(g.n_pe.sum() / g.n_optical_photons.sum())
df.save_table(by, "light_by_interaction", title="Light collection by interaction")

# ---- plots ---------------------------------------------------------------------------------
fig, axes = plt.subplots(1, 3, figsize=(13, 4))
sub = np.random.default_rng(0).choice(len(e), size=min(3000, len(e)), replace=False)
for i, (name, g) in enumerate(groups):
    s = g.sample(min(len(g), 2000), random_state=0)
    axes[0].plot(s.edep_kev, s.n_pe, ".", ms=2, alpha=0.5, color="C%d" % i, label=name)
et = np.linspace(0, e.max(), 50)
axes[0].plot(et, pey * et, color="0.2", lw=1, label="%.2f p.e./keV" % pey)
axes[0].set_xlabel("deposited energy [keV]")
axes[0].set_ylabel("photoelectrons")
axes[0].legend(frameon=False, fontsize=8, markerscale=4)
ratio = npe / np.maximum(nph, 1)
axes[1].hist(ratio[sub], bins=50, color="C2", alpha=0.8)
axes[1].axvline(eps, color="0.2", ls="--", lw=1)
axes[1].set_xlabel("n_pe / n_optical_photons (per event)")
axes[1].set_ylabel("events")
axes[1].set_title("detection efficiency %.3f" % eps, fontsize=10)
if n_pk >= 10:
    axes[2].hist(npe[pk], bins=40, color="C0", alpha=0.8, density=True)
    x = np.linspace(npe[pk].min(), npe[pk].max(), 200)
    # Poisson with the same mean (normal approximation, variance = mean)
    axes[2].plot(x, np.exp(-0.5 * (x - mean_pk) ** 2 / mean_pk) / math.sqrt(2 * math.pi * mean_pk),
                 color="C3", lw=1.5, label="Poisson, same mean")
    axes[2].set_ylabel("density")
    axes[2].legend(frameon=False, fontsize=8)
    axes[2].set_title("photopeak: ENF %.2f, R_stat %.2f %%" % (enf, r_stat), fontsize=10)
axes[2].set_xlabel("photoelectrons (photopeak events)")
fig.tight_layout()
df.save_figure(fig, "light_collection")

lines = [
    "# Light collection",
    "",
    "| quantity | value |",
    "|---|---|",
    "| light yield | %.1f photons/keV |" % ly,
    "| photoelectron yield | %.3f p.e./keV |" % pey,
    "| detection efficiency (LCE × PDE) | %.4f |" % eps,
]
if lce:
    lines.append("| → effective PDE (project LCE = %.3f) | %.4f |" % (lce, pde_eff))
lines += [
    "| photopeak events | %d (|E − %.0f keV| < %.0f keV) |" % (n_pk, e_src, PHOTOPEAK_WINDOW_KEV),
    "| mean N_pe at the photopeak | %.1f |" % mean_pk,
    "| excess noise factor var/mean | %.3f |" % enf,
    "| statistical limit 2.355/√N | %.3f %% |" % r_stat,
    "| N_pe spread (FWHM/mean) | %.3f %% |" % r_npe,
    "| measured resolution (engine fit) | %.3f %% |" % r_meas,
    "",
    "The difference between the measured resolution and the photoelectron spread comes from the "
    "electronics (noise, non-linearity, clipping) and the energy dependence of the pulse height.",
]
df.report("\n".join(lines))
df.progress(1, 1)
print("ly %.4f pey %.5f eps %.6f enf %.4f rstat %.4f" % (ly, pey, eps, enf, r_stat))
