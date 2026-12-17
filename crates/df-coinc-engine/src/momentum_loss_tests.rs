//! Benchmark r3 (validation/benchmarks/r_diagnostics_thresholds): momentum-loss estimate and the
//! warning vs the Geant4 mean exit momentum of benchmark n.

use super::*;

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn momentum_loss_warning_matches_geant4() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let txt =
        std::fs::read_to_string(root.join("validation/benchmarks/n_highland_mcs_g4/g4_runs.json"))
            .unwrap();
    let doc: serde_json::Value = serde_json::from_str(&txt).unwrap();
    let runs = doc["runs"].as_array().unwrap();
    let (mut ratio_bad, mut flag_bad, mut n_ratio) = (Vec::new(), Vec::new(), 0usize);
    for r in runs {
        let m = TomographyMaterial::parse(r["engine_material"].as_str().unwrap()).unwrap();
        let p = r["p_mev"].as_f64().unwrap();
        let t_mm = r["thickness_mm"].as_f64().unwrap();
        let g4 = 1.0 - r["mean_p_exit_mev"].as_f64().unwrap() / p;
        let est = estimated_muon_momentum_loss_fraction(m, t_mm, p);
        let tag = format!(
            "{m:?} {t_mm:.1} mm {p} MeV/c: est {:.1} % vs G4 {:.1} %",
            100.0 * est,
            100.0 * g4
        );
        if g4 >= 0.05 {
            n_ratio += 1;
            eprintln!("benchmark r: r3 point {tag} (ratio {:.3})", est / g4);
            if (est / g4 - 1.0).abs() > 0.30 {
                ratio_bad.push(tag.clone());
            }
        }
        if !(0.17..=0.23).contains(&g4) && (est > MOMENTUM_LOSS_WARN_FRACTION) != (g4 > 0.20) {
            flag_bad.push(tag);
        }
    }
    let ok = ratio_bad.is_empty() && flag_bad.is_empty();
    eprintln!(
        "benchmark r: r3 {} {n_ratio} points with G4 loss >= 5 %, ratio outside ±30 %: {ratio_bad:?}; warning flag mismatches: {flag_bad:?}",
        if ok { "PASS" } else { "FAIL" }
    );
    assert!(ok, "benchmark r3 failed");
}
