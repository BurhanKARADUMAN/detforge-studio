"""Evaluate benchmark h from g4_runs.json against the criteria in benchmark.json.

Usage (repo root): py tools/eval_bench_h.py
Writes validation/benchmarks/h_shielding_build_up/results.json (metrics h1, h3; h2/h4 are recorded
by hand in the "manual" block below because they have no Geant4-matrix input).
"""

import json
import math
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
BENCH = ROOT / "validation/benchmarks/h_shielding_build_up"


def main_r2() -> None:
    """Re-run: h1 per physics list for Pb 2 MeV + water cases; criteria unchanged."""
    crit = json.loads((BENCH / "benchmark.json").read_text(encoding="utf-8"))["acceptance"]
    tol = crit["h1_log_transmission_rel_max"]
    runs = json.loads((ROOT / "target/bench_h/g4_runs_r2.json").read_text(encoding="utf-8"))["runs"]
    cases = []
    for r in runs:
        devs, stats = [], []
        for slab, d in zip(r["slab"], r["depths_mfp"]):
            p = slab["points"][0]
            t = p["uncollided"]
            devs.append(abs(math.log(t) + d) / d)
            stats.append(p["uncollided_sem"] / t / d)
        row = {
            "case": f"{r['material']} {r['energy_mev']} MeV",
            "physics": r["physics"],
            "h1_log_rel_dev_max": round(max(devs), 5),
            "h1_stat_max": round(max(stats), 5),
            "h1_verdict": "PASS" if max(devs) <= tol else "FAIL",
            "h1_per_depth_dev": [round(x, 5) for x in devs],
            "mu_g4_over_nist_minus_1": round(slab["mu_g4_per_cm"] / r["mu_nist_per_cm"] - 1.0, 5),
        }
        sph = r.get("sphere")
        if sph:
            b = [(p["build_up_analytic"], p["build_up_analytic_sem"]) for p in sph["points"]]
            fails = []
            for i, (bi, si) in enumerate(b):
                if bi < 1.0 - 3.0 * si:
                    fails.append(f"B<1 at {r['depths_mfp'][i]} mfp")
                if i > 0 and bi < b[i - 1][0] - 3.0 * math.hypot(si, b[i - 1][1]):
                    fails.append(f"B decreases at {r['depths_mfp'][i]} mfp")
            row["h3_failures"] = fails
            row["h2_B_not_judged"] = [{"depth_mfp": d, "B": round(bi, 4), "sem": round(si, 4)}
                                      for d, (bi, si) in zip(r["depths_mfp"], b)]
        cases.append(row)
    out = {
        "benchmark": "h_shielding_build_up (r2 re-run)",
        "criteria": f"unchanged: h1 ln T rel dev <= {tol}; h2 not evaluated (no public table, S1); h3 as in results.json",
        "raw": "target/bench_h/ (gitignored)",
        "cases": cases,
    }
    (BENCH / "results_r2.json").write_text(json.dumps(out, indent=1) + "\n", encoding="utf-8", newline="\n")
    print(json.dumps([{k: c[k] for k in ("case", "physics", "h1_log_rel_dev_max", "h1_stat_max", "h1_verdict")}
                      for c in cases], indent=1))


def main() -> None:
    if "--r2" in sys.argv:
        return main_r2()
    crit = json.loads((BENCH / "benchmark.json").read_text(encoding="utf-8"))["acceptance"]
    runs = json.loads((BENCH / "g4_runs.json").read_text(encoding="utf-8"))["runs"]
    h1_tol = crit["h1_log_transmission_rel_max"]
    rows = []
    h1_max, h1_stat_max = 0.0, 0.0
    h2_stat_max = 0.0
    h3_fail = []
    mu_dev = []
    for r in runs:
        tag = f"{r['material']} {r['energy_mev']} MeV"
        sph = r["sphere"]
        mu_dev.append(sph["mu_g4_per_cm"] / r["mu_nist_per_cm"] - 1.0)
        h1 = []
        for slab, d in zip(r["slab"], r["depths_mfp"]):
            p = slab["points"][0]
            t = p["uncollided"]
            dev = abs(math.log(t) + d) / d
            stat = p["uncollided_sem"] / t / d
            h1_max, h1_stat_max = max(h1_max, dev), max(h1_stat_max, stat)
            h1.append({"depth_mfp": d, "uncollided": t, "log_rel_dev": round(dev, 5),
                       "log_rel_stat": round(stat, 5), "slab_number_build_up": round(p["build_up"], 4)})
        b = [(p["build_up_analytic"], p["build_up_analytic_sem"]) for p in sph["points"]]
        for i, (bi, si) in enumerate(b):
            h2_stat_max = max(h2_stat_max, si / bi)
            if bi < 1.0 - 3.0 * si:
                h3_fail.append(f"{tag}: B<1 at {r['depths_mfp'][i]} mfp")
            if i > 0 and bi < b[i - 1][0] - 3.0 * math.hypot(si, b[i - 1][1]):
                h3_fail.append(f"{tag}: B decreases at {r['depths_mfp'][i]} mfp")
        rows.append({
            "case": tag,
            "mu_g4_over_nist_minus_1": round(sph["mu_g4_per_cm"] / r["mu_nist_per_cm"] - 1.0, 5),
            "h1_slab": h1,
            "h2_point_isotropic_exposure_build_up": [
                {"depth_mfp": d, "B": round(bi, 4), "sem": round(si, 4)}
                for d, (bi, si) in zip(r["depths_mfp"], b)
            ],
        })
    out = {
        "benchmark": "h_shielding_build_up",
        "date": "2026-12-08",
        "h1": {
            "log_transmission_rel_max": round(h1_max, 5),
            "statistical_rel_max": round(h1_stat_max, 5),
            "statistics_rule": "1-sigma of ln T relative to |ln T| <= 0.01",
            "verdict": "PASS" if h1_max <= h1_tol else "FAIL",
            "mu_g4_vs_nist_rel_range": [round(min(mu_dev), 5), round(max(mu_dev), 5)],
            "interpretation": "Systematic, not statistical: Pb and W at 2 MeV transmit more uncollided photons than "
                              "NIST predicts at every depth (Pb 1 mfp: ln T off by 2.06% with 0.23% 1-sigma). The "
                              "transported attenuation is also ~1.3% below Geant4's own G4EmCalculator mu (sum of "
                              "phot, compt, conv, Rayl), so part of the gap is between Geant4's tables and its "
                              "transport, not only Geant4 vs NIST. Origin not resolved (candidate: pair production "
                              "or Compton model near 2 MeV in option4). The LOD-0 engine uses the NIST table "
                              "(benchmark g) and is not affected; Geant4 broad-beam numbers in Pb/W at 2 MeV carry "
                              "this ~2% bias. Some 7 mfp points miss the statistics rule (up to 0.011 > 0.01).",
        },
        "h2": {
            "verdict": "NOT EVALUATED",
            "reason": "No public-domain point-isotropic build-up table was obtained: NYO-3075 full text not found on "
                      "OSTI; APEX-510 (OSTI 4201795) has no digital full text; ANSI/ANS-6.4.3 is copyrighted "
                      "The Geant4 B values below are reported as computed, not judged.",
            "geant4_statistical_rel_max": round(h2_stat_max, 5),
        },
        "h3": {"verdict": "PASS" if not h3_fail else "FAIL", "failures": h3_fail},
        "h4": {
            "source": "cargo test -p df-g4-bridge real_runner_5mm_pb_attenuates_662kev_with_buildup_and_fluorescence "
                      "-- --ignored --nocapture (8000 primaries, 662 keV flood beam, 5 mm Pb, 2026-12-08)",
            "observed_g4_transmission": 0.6311,
            "narrow_beam": 0.5323,
            "build_up_factor": 1.1857,
            "sigma": 0.0101,
            "verdict": "PASS (B >= 1 - 3 sigma); advisory now labels B as geometry-specific",
        },
        "cases": rows,
    }
    (BENCH / "results.json").write_text(json.dumps(out, indent=1) + "\n", encoding="utf-8", newline="\n")
    print(json.dumps({k: out[k] for k in ("h1", "h3")}, indent=1))
    print("h2 stat max", out["h2"]["geant4_statistical_rel_max"])


if __name__ == "__main__":
    main()
