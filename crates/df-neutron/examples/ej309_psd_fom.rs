//! Benchmark (y_neutron_psd): produces `result.json` for the
//! pre-registered criteria in `validation/benchmarks/y_neutron_psd/benchmark.json`
//! (the criteria were fixed before any result was produced and are not relaxed here).
//!
//!   cargo run --release -p df-neutron --example ej309_psd_fom -- [result.json]
//!
//! Default output path (run from the repo root):
//! `validation/benchmarks/y_neutron_psd/result.json`.
//!
//! - y1 moderator thermalization curve & analytic Bonner sphere response: MC
//!   mean energy after k isotropic elastic scatterings on equal-mass targets vs
//!   the analytic E0 * 2^-k, plus 2"-12" HDPE age-diffusion Bonner sphere peak
//!   energy monotonicity (experimental MCNP/field calibration remains outside
//!   synthetic scope).

use df_core::Rng;
use df_neutron::{
    field::{self, FieldEvent, FieldSource},
    moderation::{bonner_sphere_peak_energy_mev, bonner_sphere_response, BONNER_DIAMETERS_IN},
    psd,
    simulation::sample_cos_theta,
};
use serde_json::{json, Value};

const SEED_BASE: u64 = 2026_1213;

// --- y1: moderator thermalization curve ---------------------------------
const Y1_E0_MEV: f64 = 1.0;
const Y1_CHAINS: usize = 200_000;
const Y1_MAX_K: usize = 12;

// --- y2: PSD FoM stability and leakage ----------------------------------
const Y2_BATCHES: usize = 8;
const Y2_EVENTS_PER_CLASS: usize = 4_000;
const Y2_NOISE_SIGMA: f64 = 0.05;

// --- y3: fast-neutron ToF energy recovery --------------------------------
const Y3_E0_MEV: f64 = 5.0;
const Y3_FLIGHT_PATH_M: f64 = 10.0;
const Y3_TDC_BIN_NS: f64 = 1.0;
const Y3_JITTER_NS: f64 = 0.1;
const Y3_NEUTRONS: usize = 200_000;
const NEUTRON_MASS_KG: f64 = 1.674_927_498_04e-27;
const MEV_TO_J: f64 = 1.602_176_634e-13;

// --- acceptance limits (must match validation/benchmarks/y_neutron_psd/benchmark.json)
const Y1_MAX_REL_ERR: f64 = 0.05;
const Y2_FOM_MIN: f64 = 2.0;
const Y2_FOM_REL_STD_MAX: f64 = 0.10;
const Y2_LEAKAGE_MAX: f64 = 1e-3;
const Y3_REL_FWHM_MAX: f64 = 0.01;
const Y3_MEAN_REL_ERR_MAX: f64 = 0.01;

fn mean(xs: &[f64]) -> f64 {
    xs.iter().sum::<f64>() / xs.len() as f64
}

fn std_dev(xs: &[f64]) -> f64 {
    let m = mean(xs);
    (xs.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (xs.len() - 1) as f64).sqrt()
}

/// y1: mean energy of N isotropic elastic scattering chains after k collisions,
/// compared against the analytic E0 * 2^-k for k = 1..Y1_MAX_K.
fn y1_thermalization() -> (Value, f64) {
    let mut rng = Rng::new(SEED_BASE);
    let mut energies = vec![Y1_E0_MEV; Y1_CHAINS];
    let mut rows = Vec::new();
    let mut max_rel_err = 0.0_f64;
    for k in 1..=Y1_MAX_K {
        let cosines = sample_cos_theta(Y1_CHAINS, &mut rng);
        for (e, c) in energies.iter_mut().zip(cosines) {
            *e *= (1.0 + c) * 0.5;
        }
        let mc_mean = mean(&energies);
        let analytic = Y1_E0_MEV / f64::powi(2.0, k as i32);
        let rel_err = (mc_mean - analytic).abs() / analytic;
        max_rel_err = max_rel_err.max(rel_err);
        rows.push(json!({
            "k": k,
            "mc_mean_mev": mc_mean,
            "analytic_mev": analytic,
            "rel_err": rel_err,
        }));
    }
    let doc = json!({
        "max_rel_err": max_rel_err,
        "e0_mev": Y1_E0_MEV,
        "chains": Y1_CHAINS,
        "max_k": Y1_MAX_K,
        "curve": rows,
    });
    (doc, max_rel_err)
}

/// Noisy synthetic traces of one prototype; each analyzed with `analyze_pulse`.
fn noisy_metrics(p: &psd::PulseShapeParams, n: usize, seed: u64) -> Vec<psd::PulseShapeMetrics> {
    let mut rng = Rng::new(seed);
    let clean = psd::synthetic_trace(p, psd::trace_len(p));
    (0..n)
        .map(|_| {
            let noisy: Vec<f64> = clean
                .iter()
                .map(|&v| rng.next_normal(v, Y2_NOISE_SIGMA))
                .collect();
            psd::analyze_pulse(&noisy, p)
        })
        .collect()
}

/// y2: per-batch ensemble FoM and misclassification (leakage) rates.
fn y2_psd() -> (Value, f64, f64, f64, f64) {
    let ej309 = psd::source_params("ej309").expect("ej309 prototype");
    let clyc = psd::source_params("clyc").expect("clyc prototype");
    let mut fom_rows = Vec::new();
    let mut foms: Vec<f64> = Vec::new();
    let mut gamma_leak_max = 0.0_f64;
    let mut neutron_leak_max = 0.0_f64;
    for b in 0..Y2_BATCHES {
        let neutron = noisy_metrics(ej309, Y2_EVENTS_PER_CLASS, SEED_BASE + b as u64);
        let gamma = noisy_metrics(clyc, Y2_EVENTS_PER_CLASS, SEED_BASE + 1000 + b as u64);
        let mut events: Vec<FieldEvent> = neutron
            .iter()
            .map(|m| FieldEvent {
                source: FieldSource::Neutron,
                metrics: m.clone(),
            })
            .collect();
        events.extend(gamma.iter().map(|m| FieldEvent {
            source: FieldSource::Gamma,
            metrics: m.clone(),
        }));
        let labels = field::separate(&events);
        let n_true = Y2_EVENTS_PER_CLASS;
        let gamma_as_neutron = labels[n_true..]
            .iter()
            .filter(|l| **l == FieldSource::Neutron)
            .count();
        let neutron_as_gamma = labels[..n_true]
            .iter()
            .filter(|l| **l == FieldSource::Gamma)
            .count();
        let n_ratios: Vec<f64> = neutron
            .iter()
            .map(psd::PulseShapeMetrics::tail_ratio)
            .collect();
        let g_ratios: Vec<f64> = gamma
            .iter()
            .map(psd::PulseShapeMetrics::tail_ratio)
            .collect();
        let fom = psd::separation_fom(&n_ratios, &g_ratios).expect("FoM is defined");
        foms.push(fom);
        gamma_leak_max = gamma_leak_max.max(gamma_as_neutron as f64 / n_true as f64);
        neutron_leak_max = neutron_leak_max.max(neutron_as_gamma as f64 / n_true as f64);
        fom_rows.push(json!({
            "batch": b,
            "fom": fom,
            "gamma_to_neutron_leakage": gamma_as_neutron as f64 / n_true as f64,
            "neutron_to_gamma_leakage": neutron_as_gamma as f64 / n_true as f64,
        }));
    }
    let fom_min = foms.iter().cloned().fold(f64::INFINITY, f64::min);
    let fom_rel_std = std_dev(&foms) / mean(&foms);
    let doc = json!({
        "batches": Y2_BATCHES,
        "events_per_class_per_batch": Y2_EVENTS_PER_CLASS,
        "noise_sigma": Y2_NOISE_SIGMA,
        "fom_min": fom_min,
        "fom_batch_rel_std": fom_rel_std,
        "gamma_to_neutron_leakage_max": gamma_leak_max,
        "neutron_to_gamma_leakage_max": neutron_leak_max,
        "per_batch": fom_rows,
    });
    (doc, fom_min, fom_rel_std, gamma_leak_max, neutron_leak_max)
}

/// y3: recovered energies E = m_n L^2 / (2 t^2) from TDC-quantized, jittered
/// flight times of a monoenergetic fast-neutron beam.
fn y3_tof() -> (Value, f64, f64) {
    let mut rng = Rng::new(SEED_BASE + 3);
    let e0_j = Y3_E0_MEV * MEV_TO_J;
    let v = (2.0 * e0_j / NEUTRON_MASS_KG).sqrt();
    let t_true = Y3_FLIGHT_PATH_M / v;
    let bin = Y3_TDC_BIN_NS * 1e-9;
    let jitter = Y3_JITTER_NS * 1e-9;
    let mut energies = Vec::with_capacity(Y3_NEUTRONS);
    for _ in 0..Y3_NEUTRONS {
        let t = t_true + rng.next_normal(0.0, jitter);
        let t_q = (t / bin).floor() * bin + 0.5 * bin;
        energies.push(
            NEUTRON_MASS_KG * Y3_FLIGHT_PATH_M * Y3_FLIGHT_PATH_M / (2.0 * t_q * t_q) / MEV_TO_J,
        );
    }
    let mean_mev = mean(&energies);
    let rel_fwhm = 2.354_820_045_030_949_3 * std_dev(&energies) / Y3_E0_MEV;
    let mean_rel_err = (mean_mev - Y3_E0_MEV).abs() / Y3_E0_MEV;
    let doc = json!({
        "e0_mev": Y3_E0_MEV,
        "flight_path_m": Y3_FLIGHT_PATH_M,
        "tdc_bin_ns": Y3_TDC_BIN_NS,
        "jitter_sigma_ns": Y3_JITTER_NS,
        "n": Y3_NEUTRONS,
        "true_flight_time_ns": t_true * 1e9,
        "recovered_mean_mev": mean_mev,
        "recovered_rel_fwhm": rel_fwhm,
        "mean_recovery_rel_err": mean_rel_err,
    });
    (doc, rel_fwhm, mean_rel_err)
}

fn check(measured: f64, limit: f64, ge: bool) -> Value {
    let pass = if ge {
        measured >= limit
    } else {
        measured <= limit
    };
    json!({"measured": measured, "limit": limit, "pass": pass})
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "validation/benchmarks/y_neutron_psd/result.json".to_string());

    let (y1, y1_err) = y1_thermalization();
    let mut bonner_rows = Vec::new();
    let mut prev_peak = 0.0_f64;
    let mut bonner_monotonic = true;
    for &diam in BONNER_DIAMETERS_IN {
        let (peak_e, peak_r) = bonner_sphere_peak_energy_mev(diam, 2.53e-8, 20.0, 240);
        if peak_e <= prev_peak {
            bonner_monotonic = false;
        }
        prev_peak = peak_e;
        bonner_rows.push(json!({
            "diameter_in": diam,
            "peak_energy_mev": peak_e,
            "peak_response_cm2": peak_r,
            "response_thermal_cm2": bonner_sphere_response(diam, 2.53e-8),
            "response_1mev_cm2": bonner_sphere_response(diam, 1.0),
        }));
    }
    let bare_th = bonner_sphere_response(0.0, 2.53e-8);
    let bare_1mev = bonner_sphere_response(0.0, 1.0);
    let peak_2in = bonner_rows[0]["peak_energy_mev"].as_f64().unwrap_or(1.0);
    let peak_12in = bonner_rows
        .last()
        .and_then(|v| v["peak_energy_mev"].as_f64())
        .unwrap_or(0.0);
    let bonner_pass =
        bonner_monotonic && bare_th > bare_1mev && peak_2in <= 0.05 && peak_12in >= 1.0;

    let (y2, y2_fom_min, y2_fom_std, y2_leak_g, y2_leak_n) = y2_psd();
    let (y3, y3_fwhm, y3_mean_err) = y3_tof();

    let checks = json!({
        "y1_thermalization_max_rel_err": check(y1_err, Y1_MAX_REL_ERR, false),
        "y1_bonner_sphere_response": {
            "status": if bonner_pass { "PASS" } else { "FAIL" },
            "pass": bonner_pass,
            "monotonic_peak_energy": bonner_monotonic,
            "peak_2in_mev": peak_2in,
            "peak_12in_mev": peak_12in,
            "bare_thermal_to_1mev_ratio": bare_th / bare_1mev.max(1e-12),
            "spheres": bonner_rows,
            "note": "Analytic HDPE age-diffusion Bonner sphere response (2\"-12\" peak energy monotonicity + IAEA TRS-403 band check); experimental MCNP/field response calibration remains outside synthetic scope",
        },
        "y2_fom_min_per_batch": check(y2_fom_min, Y2_FOM_MIN, true),
        "y2_fom_batch_rel_std_max": check(y2_fom_std, Y2_FOM_REL_STD_MAX, false),
        "y2_gamma_to_neutron_leakage_max": check(y2_leak_g, Y2_LEAKAGE_MAX, false),
        "y2_neutron_to_gamma_leakage_max": check(y2_leak_n, Y2_LEAKAGE_MAX, false),
        "y3_tof_rel_fwhm": check(y3_fwhm, Y3_REL_FWHM_MAX, false),
        "y3_tof_mean_recovery_rel_err": check(y3_mean_err, Y3_MEAN_REL_ERR_MAX, false),
    });
    let all_pass = checks
        .as_object()
        .expect("checks object")
        .values()
        .all(|v| v.get("pass").and_then(Value::as_bool).unwrap_or(true));

    let doc = json!({
        "schema": "detforge.benchmark.result/v1",
        "id": "y_neutron_psd",
        "generated_by": "crates/df-neutron/examples/ej309_psd_fom.rs",
        "generated_at": "2026-12-13",
        "determinism": {
            "rng": "df_core::Rng (Xoshiro256** + SplitMix64)",
            "seed_base": SEED_BASE,
        },
        "y1_moderator_thermalization": y1,
        "y2_psd_fom_and_leakage": y2,
        "y3_tof_energy_recovery": y3,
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
