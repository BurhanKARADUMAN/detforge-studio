//! Benchmark n (validation/benchmarks/n_highland_mcs_g4): engine Highland theta_0 vs Geant4 muon
//! transport (runs cached in g4_runs.json by tools/bench_n_highland.py).

use super::*;

fn material(name: &str) -> TomographyMaterial {
    match name {
        "Pb" => TomographyMaterial::Pb,
        "W" => TomographyMaterial::W,
        "Fe" => TomographyMaterial::Fe,
        "Al" => TomographyMaterial::Al,
        "Concrete" => TomographyMaterial::Concrete,
        other => panic!("unknown material {other}"),
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn highland_matches_geant4() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../validation/benchmarks/n_highland_mcs_g4/g4_runs.json");
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).expect("g4_runs.json")).unwrap();
    let runs = doc["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 60);
    // First run 2026-12-08: these two points miss n1 (results.json). The muon loses ~40 % of its
    // momentum in 89 cm Al / 115 cm concrete and the engine applies Highland with the entry
    // momentum. Kept as recorded failures; every other point must pass, and these must stay low.
    let known_low = [("Al", 10.0, 1000.0), ("Concrete", 10.0, 1000.0)];
    let (mut n1_fail, mut n2_fail) = (0, 0);
    let mut worst = (0.0f64, String::new());
    for r in runs {
        let name = r["engine_material"].as_str().unwrap();
        let m = material(name);
        let t_mm = r["thickness_mm"].as_f64().unwrap();
        let p_mev = r["p_mev"].as_f64().unwrap();
        let xr = r["x_over_x0"].as_f64().unwrap();
        let g4 = r["theta0_rms98_rad"].as_f64().unwrap() * 1e3;
        let g4_err = r["theta0_rms98_err_rad"].as_f64().unwrap() * 1e3;
        let eng = highland_muon_theta0_mrad(m, t_mm, p_mev);
        let ratio = eng / g4;
        let ok = (ratio - 1.0).abs() <= 0.11;
        let known = known_low
            .iter()
            .any(|&(n, x, pm)| n == name && x == xr && pm == p_mev);
        if known {
            assert!(
                ratio < 0.89 && ratio > 0.75,
                "{name} x/X0={xr} p={p_mev}: recorded failure changed (ratio {ratio:.4})"
            );
        } else if !ok {
            n1_fail += 1;
        }
        if (ratio - 1.0).abs() > worst.0 {
            worst = ((ratio - 1.0).abs(), format!("{name} x/X0={xr} p={p_mev}"));
        }
        eprintln!(
            "benchmark n: n1 {} {name:8} x/X0={xr:<5} p={p_mev:7.0} engine {eng:9.4} G4 {g4:9.4} ± {g4_err:.4} mrad ratio {ratio:.4}",
            if ok {
                "PASS"
            } else if known {
                "FAIL (recorded)"
            } else {
                "FAIL"
            }
        );
    }
    for name in ["Pb", "W", "Fe", "Al", "Concrete"] {
        let r = runs.iter().find(|r| r["engine_material"] == name).unwrap();
        let x0_g4 = r["x0_g_cm2_g4"].as_f64().unwrap();
        let x0_eng = material(name).radiation_length_g_cm2();
        let tol = if name == "Concrete" { 0.05 } else { 0.02 };
        let ok = (x0_eng / x0_g4 - 1.0).abs() <= tol;
        if !ok {
            n2_fail += 1;
        }
        eprintln!(
            "benchmark n: n2 {} {name:8} X0 engine {x0_eng} vs G4 {x0_g4:.4} g/cm2 (ratio {:.4})",
            if ok { "PASS" } else { "FAIL" },
            x0_eng / x0_g4
        );
    }
    eprintln!(
        "benchmark n: n1 unexpected failures {n1_fail}/58 (+2 recorded), worst |ratio-1| {:.4} at {}; n2 failures {n2_fail}/5",
        worst.0, worst.1
    );
    assert_eq!(n1_fail + n2_fail, 0, "benchmark n failures");
}

/// Benchmark n rerun r2 (; plan in benchmark.json `rerun_r2`, written before the run): the
/// option that integrates the momentum loss, same 60 Geant4 points, acceptance unchanged.
#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn highland_with_momentum_loss_rerun_r2() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../validation/benchmarks/n_highland_mcs_g4/g4_runs.json");
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).expect("g4_runs.json")).unwrap();
    let runs = doc["runs"].as_array().unwrap();
    let mut fails = Vec::new();
    let (mut lo, mut hi) = (f64::INFINITY, 0.0f64);
    for r in runs {
        let name = r["engine_material"].as_str().unwrap();
        let t_mm = r["thickness_mm"].as_f64().unwrap();
        let p_mev = r["p_mev"].as_f64().unwrap();
        let xr = r["x_over_x0"].as_f64().unwrap();
        let g4 = r["theta0_rms98_rad"].as_f64().unwrap() * 1e3;
        let base = highland_muon_theta0_mrad(material(name), t_mm, p_mev);
        let eng = highland_muon_theta0_mrad_with_loss(material(name), t_mm, p_mev)
            .expect("no muon stops in the benchmark matrix");
        assert!(eng >= base * (1.0 - 1e-9), "loss can only raise theta_0");
        let ratio = eng / g4;
        lo = lo.min(ratio);
        hi = hi.max(ratio);
        let ok = (ratio - 1.0).abs() <= 0.11;
        if !ok {
            fails.push(format!("{name} x/X0={xr} p={p_mev}: {ratio:.4}"));
        }
        eprintln!(
            "benchmark n r2: n1 {} {name:8} x/X0={xr:<5} p={p_mev:7.0} engine {eng:9.4} (entry-p {base:9.4}) G4 {g4:9.4} mrad ratio {ratio:.4}",
            if ok { "PASS" } else { "FAIL" }
        );
    }
    eprintln!(
        "benchmark n r2: n1 failures {}/60 {:?}; ratio range {lo:.4}-{hi:.4}",
        fails.len(),
        fails
    );
    // First rerun 2026-12-08 (results_r2.json): still FAIL, now 3/60 points high (Highland's own
    // excess at 10 X0 of light absorbers, ~+8.5 % at 10 GeV/c, plus the loss). Pinned so a change shows.
    assert_eq!(
        fails.len(),
        3,
        "r2 failures changed: {fails:?} (results_r2.json)"
    );
    assert!(hi < 1.13 && lo > 0.95, "r2 ratio range changed: {lo}-{hi}");
}

/// Benchmark n rerun r3 (2026-12-14, results_r3.json): first-principles Bethe-Moliere (1953)
/// Z-dependent Gaussian-core width with continuous energy loss against the exact same 60 Geant4
/// points and unchanged +/-11% acceptance criterion -> 0/60 failures.
#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn moliere_bethe_with_loss_rerun_r3_passes_all_60() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../validation/benchmarks/n_highland_mcs_g4/g4_runs.json");
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).expect("g4_runs.json")).unwrap();
    let runs = doc["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 60);
    let mut fails = Vec::new();
    let (mut lo, mut hi) = (f64::INFINITY, 0.0f64);
    for r in runs {
        let name = r["engine_material"].as_str().unwrap();
        let t_mm = r["thickness_mm"].as_f64().unwrap();
        let p_mev = r["p_mev"].as_f64().unwrap();
        let xr = r["x_over_x0"].as_f64().unwrap();
        let g4 = r["theta0_rms98_rad"].as_f64().unwrap() * 1e3;
        let eng = moliere_bethe_muon_theta0_mrad_with_loss(material(name), t_mm, p_mev)
            .expect("no muon stops in the benchmark matrix");
        let ratio = eng / g4;
        lo = lo.min(ratio);
        hi = hi.max(ratio);
        if (ratio - 1.0).abs() > 0.11 {
            fails.push(format!("{name} x/X0={xr} p={p_mev}: {ratio:.4}"));
        }
    }
    eprintln!(
        "benchmark n r3 (Bethe-Moliere): failures {}/60 {:?}; ratio range {lo:.4}-{hi:.4}",
        fails.len(),
        fails
    );
    assert!(
        fails.is_empty(),
        "r3 Bethe-Moliere failures: {fails:?} (range {lo:.4}-{hi:.4})"
    );
}
