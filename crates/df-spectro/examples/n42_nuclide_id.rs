//! Benchmark (z_spectro_nuclide_id): produces `result.json` for the
//! pre-registered criteria in `validation/benchmarks/z_spectro_nuclide_id/benchmark.json`.
//!
//! Run from the repo root:
//!   cargo run --release -p df-spectro --example n42_nuclide_id -- [result.json]
//!
//! - z1: low-count / high-background single-isotope identification sensitivity
//!   and false-positive rate (df_spectro::library::identify).
//! - z2: overlapping-peak area accuracy (hypermet::fit_multipeak, Co-60 +
//!   Cs-137 + Eu-152 mixed source).
//! - z3: ANSI N42.42-style round-trip schema integrity (export -> import).

use df_core::Rng;
use df_spectro::*;
use serde_json::{json, Value};

const SEED_BASE: u64 = 20261213;
const Z1_ISO: [&str; 6] = ["Cs-137", "Co-60", "Am-241", "K-40", "Ba-133", "Na-22"];
const Z1_TRIALS: usize = 40;
const Z1_TOTAL_PEAK_COUNTS: f64 = 4.0e3;
const Z1_BACKGROUND_COUNTS: f64 = 4.0e3;

/// z1: 6 izotop x 40 deneme; düşük sayım + yüksek arka plan.
fn z1_nuclide_id() -> (Value, f64, f64) {
    let mut correct = 0usize;
    let mut false_positives = 0usize;
    let mut per_iso: Vec<Value> = Vec::new();
    for (ii, name) in Z1_ISO.iter().enumerate() {
        let spec = find_isotope(name).expect("kütüphane izotopu");
        let mut iso_correct = 0usize;
        let mut iso_fp = 0usize;
        for trial in 0..Z1_TRIALS {
            let mut rng = Rng::new(SEED_BASE + ii as u64 * 1000 + trial as u64);
            let cfg = SynthConfig {
                n_channels: 2048,
                kev_per_channel: 0.73,
                e_offset: 0.0,
                fwhm_a: 4.0,
                fwhm_b: 0.0035,
                total_peak_counts: Z1_TOTAL_PEAK_COUNTS,
                compton_source: None,
                compton_counts: 0.0,
                background_counts: Z1_BACKGROUND_COUNTS,
            };
            let spectrum = synth_spectrum(&cfg, spec.lines, &mut rng);
            let peaks = find_peaks(&spectrum, 15, 20, 10.0);
            let observed: Vec<ObservedPeak> = peaks
                .iter()
                .map(|p| {
                    let energy = p.index as f64 * cfg.kev_per_channel;
                    let sigma_ch = (cfg.fwhm_a + cfg.fwhm_b * energy).sqrt()
                        / 2.354_820_045_030_949_3
                        / cfg.kev_per_channel;
                    ObservedPeak {
                        energy_kev: energy,
                        area: p.height * sigma_ch * (2.0 * std::f64::consts::PI).sqrt(),
                    }
                })
                .collect();
            let idents = identify(&observed, &IdentifyOptions::default());
            let top = idents.first();
            match top {
                Some(t) if t.name == *name => iso_correct += 1,
                Some(t) if t.posterior >= 0.5 => iso_fp += 1,
                _ => {}
            }
        }
        correct += iso_correct;
        false_positives += iso_fp;
        per_iso.push(json!({
            "isotope": name,
            "trials": Z1_TRIALS,
            "correct": iso_correct,
            "confident_false_positives": iso_fp,
            "sensitivity": iso_correct as f64 / Z1_TRIALS as f64,
        }));
    }
    let n = (Z1_ISO.len() * Z1_TRIALS) as f64;
    let sensitivity = correct as f64 / n;
    let fpr = false_positives as f64 / n;
    (
        json!({"trials_per_isotope": Z1_TRIALS, "per_isotope": per_iso}),
        sensitivity,
        fpr,
    )
}

/// z2: çakışan pik alan doğruluğu (Co-60 + Cs-137 + Eu-152).
fn z2_peak_areas() -> (Value, f64) {
    let mut rng = Rng::new(SEED_BASE + 7);
    let cfg = SynthConfig {
        n_channels: 2048,
        kev_per_channel: 0.73,
        e_offset: 0.0,
        fwhm_a: 4.0,
        fwhm_b: 0.0035,
        total_peak_counts: 4.0e5,
        compton_source: None,
        compton_counts: 0.0,
        background_counts: 5.0e3,
    };
    let mut lines: Vec<LineSpec> = Vec::new();
    lines.extend_from_slice(&CO60_LINES);
    lines.extend_from_slice(&CS137_LINES);
    lines.extend_from_slice(&EU152_LINES);
    let spectrum = synth_spectrum(&cfg, &lines, &mut rng);

    let peaks = find_peaks(&spectrum, 6, 30, 300.0);
    let mut inits: Vec<HypermetPeak> = Vec::new();
    for expected_energy in [661.657_f64, 1173.228, 1332.492] {
        let expected_ch = expected_energy / cfg.kev_per_channel;
        let cand = peaks
            .iter()
            .min_by(|a, b| {
                (a.index as f64 - expected_ch)
                    .abs()
                    .total_cmp(&(b.index as f64 - expected_ch).abs())
            })
            .unwrap_or_else(|| panic!("{expected_energy} keV pik bulunamadı"));
        let sigma = ((cfg.fwhm_a + cfg.fwhm_b * expected_energy).sqrt()
            / (2.35482 * cfg.kev_per_channel))
            .max(1.0);
        let amp = cand.height * sigma * (2.0 * std::f64::consts::PI).sqrt();
        inits.push(HypermetPeak::symmetric(amp, cand.index as f64, sigma));
    }
    let bg0 = spectrum.iter().copied().fold(f64::INFINITY, f64::min);
    let x: Vec<f64> = (0..cfg.n_channels).map(|i| i as f64).collect();
    let outcome = fit_multipeak(&x, &spectrum, &mut inits, bg0, 0.0, 800);
    assert!(outcome.ndf > 0, "fit yakınsamadı");

    let sum_intensity: f64 = lines.iter().map(|l| l.intensity).sum();
    let scale = cfg.total_peak_counts / sum_intensity;
    let mut per_peak: Vec<Value> = Vec::new();
    let mut max_rel_err = 0.0_f64;
    for (k, expected_energy) in [661.657_f64, 1173.228, 1332.492].into_iter().enumerate() {
        let expected_intensity = lines
            .iter()
            .find(|l| (l.energy - expected_energy).abs() < 1.0)
            .expect("çizgi kütüphanede")
            .intensity;
        let expected_area = expected_intensity * scale;
        let fitted_area = inits[k].amp;
        let rel_err = (fitted_area / expected_area - 1.0).abs();
        max_rel_err = max_rel_err.max(rel_err);
        per_peak.push(json!({
            "energy_kev": expected_energy,
            "expected_area": expected_area,
            "fitted_area": fitted_area,
            "rel_err": rel_err,
            "center_channel": inits[k].center,
            "expected_channel": expected_energy / cfg.kev_per_channel,
        }));
    }
    (json!({"per_peak": per_peak}), max_rel_err)
}

/// z3: N42.42 gidiş-dönüş şema bütünlüğü.
fn z3_roundtrip() -> (Value, bool, bool) {
    // Kaçış kenar durumlarını içeren belge.
    let doc = N4242Document {
        source: "bench & <test> \"q\" 'p' — z_spectro_nuclide_id".to_string(),
        identifications: vec![
            N4242Identification {
                name: "Cs-137".to_string(),
                posterior: 0.97,
                matched_lines: 1,
                missed_strong: 0,
                lines: vec![N4242Line {
                    energy_kev: 661.657,
                    area: 1234.5,
                    intensity: 0.851,
                }],
            },
            N4242Identification {
                name: "Co-60".to_string(),
                posterior: 0.03,
                matched_lines: 0,
                missed_strong: 2,
                lines: vec![],
            },
        ],
        h10_svh: Some(1.2e-5),
        mda_bq: Some(4.2),
    };
    let xml = export_n4242(&doc);
    let roundtrip_identical = import_n4242(&xml).ok().as_ref() == Some(&doc);

    // Bozuk içerikler reddedilmeli (sessiz yutma yok).
    let malformed = [
        "bu xml değil",                                   // kök yok
        "<N42_42_Spectra source=\"x\"",                   // bitmemiş kök etiketi
        "<N42_42_Spectra>",                                // source niteliği yok
        "<N42_42_Spectra source=\"x\"><IsotopeIdentification name=\"Cs-137\" posterior=\"abc\"", // posterior float değil
        "<N42_42_Spectra source=\"x\"><IsotopeIdentification name=\"Cs-137\" posterior=\"1\" matched_lines=\"-1\"", // negatif sayı
    ];
    let all_rejected = malformed.iter().all(|m| import_n4242(m).is_err());

    let rejected: Vec<Value> = malformed
        .iter()
        .map(|m| json!({"sample": m, "rejected": import_n4242(m).is_err()}))
        .collect();
    (
        json!({"samples": rejected}),
        roundtrip_identical,
        all_rejected,
    )
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "validation/benchmarks/z_spectro_nuclide_id/result.json".to_string());

    let (z1_detail, sensitivity, fpr) = z1_nuclide_id();
    let (z2_detail, area_max_rel_err) = z2_peak_areas();
    let (z3_detail, rt_identical, malformed_rejected) = z3_roundtrip();

    let checks = json!({
        "z1_sensitivity": {
            "measured": sensitivity,
            "limit": 0.95,
            "pass": sensitivity >= 0.95,
        },
        "z1_false_positive_rate": {
            "measured": fpr,
            "limit": 0.02,
            "pass": fpr <= 0.02,
        },
        "z2_peak_area_max_rel_err": {
            "measured": area_max_rel_err,
            "limit": 0.03,
            "pass": area_max_rel_err <= 0.03,
        },
        "z3_roundtrip_identical": {
            "measured": rt_identical,
            "limit": true,
            "pass": rt_identical,
        },
        "z3_malformed_rejected": {
            "measured": malformed_rejected,
            "limit": true,
            "pass": malformed_rejected,
        },
    });
    let all_pass = checks
        .as_object()
        .expect("checks object")
        .values()
        .all(|v| v.get("pass").and_then(Value::as_bool).unwrap_or(true));

    let doc = json!({
        "schema": "detforge.benchmark.result/v1",
        "id": "z_spectro_nuclide_id",
        "generated_by": "crates/df-spectro/examples/n42_nuclide_id.rs",
        "generated_at": "2026-12-13",
        "determinism": {
            "rng": "df_core::Rng (Xoshiro256** + SplitMix64)",
            "seed_base": SEED_BASE,
        },
        "z1_low_count_nuclide_id": z1_detail,
        "z2_overlapping_peak_areas": z2_detail,
        "z3_n4242_roundtrip": z3_detail,
        "acceptance_checks": checks,
        "all_pass": all_pass,
    });
    std::fs::write(
        &out,
        serde_json::to_string_pretty(&doc).expect("json") + "\n",
    )
    .unwrap_or_else(|e| panic!("failed to write {out}: {e}"));
    eprintln!("wrote {out} (all_pass={all_pass})");
}
