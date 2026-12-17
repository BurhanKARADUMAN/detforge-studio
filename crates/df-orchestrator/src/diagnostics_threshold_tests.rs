//! Benchmark r1/r2 (validation/benchmarks/r_diagnostics_thresholds): every documented threshold of
//! the six checks (docs/manual/diagnostics.md) on both sides, and the physics behind two of them.

use super::*;
use df_catalog::Catalog;
use df_engine_lod0::DeadTimeReport;
use df_schema::DeadTimeModel;
use std::path::PathBuf;
use DiagnosticSeverity::{Critical, Ok as Good, Warning};

const PMT_ID: &str = "hamamatsu.r9880u_110";

fn cat() -> Catalog {
    Catalog::load_from_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../library"))
        .unwrap()
}

fn sev(d: &PhysicsDiagnostics, code: &str) -> DiagnosticSeverity {
    d.items.iter().find(|i| i.code == code).unwrap().severity
}

fn dt_report(loss: f64, pu: f64) -> DeadTimeReport {
    DeadTimeReport {
        model: DeadTimeModel::NonParalyzable,
        activity_bq: 1e5,
        distance_mm: 50.0,
        solid_angle_fraction: 0.1,
        dead_time_ns: 100.0,
        pileup_resolving_ns: 50.0,
        true_rate_hz: 1e4,
        analytic_observed_rate_hz: 1e4 * (1.0 - loss / 100.0),
        mc_observed_rate_hz: 1e4,
        dead_time_loss_pct: loss,
        pileup_probability_pct: pu,
        input_events: 0,
        recorded_events: 0,
        pileup_events: 0,
        rejected_dead_events: 0,
        paralyzable_peak_true_rate_hz: 1e9,
        paralyzable_max_observed_rate_hz: 1e9,
        non_paralyzable_asymptote_hz: 1e7,
        curve: Vec::new(),
    }
}

#[test]
fn diagnostics_thresholds_match_documentation() {
    let c = cat();
    let lyso = c.get("scint.lyso_ce").unwrap();
    let ej200 = c.get("scint.ej200").unwrap();
    let sipm = c.get("hamamatsu.s14160_3050hs").unwrap();
    let pmt = c.get(PMT_ID).unwrap();
    assert_eq!(pmt.manifest.category, ComponentCategory::Pmt);
    let nom_hv = pmt
        .manifest
        .parameters
        .get("nominal_hv_v")
        .copied()
        .unwrap_or(1000.0);
    let n_cells = sipm.manifest.parameters["num_microcells"];
    let v_br = sipm.manifest.parameters["breakdown_v"];

    // Nominal SiPM setup (all six OK); each case changes one input.
    #[derive(Clone)]
    struct In {
        pmt: bool,
        bias: f64,
        clip: f64,
        fired: u64,
        peak: f64,
        qe: f64,
        dcr_kcps: f64,
        dt: Option<(f64, f64)>,
    }
    let base = In {
        pmt: false,
        bias: v_br + 3.0,
        clip: 0.0,
        fired: 260,
        peak: 650.0,
        qe: 0.38,
        dcr_kcps: 120.0,
        dt: None,
    };
    let run = |i: &In| {
        let fired = vec![i.fired; 20];
        let dtr = i.dt.map(|(l, p)| dt_report(l, p));
        evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: if i.pmt { ej200 } else { lyso },
            sensor: if i.pmt { pmt } else { sipm },
            bias_v: i.bias,
            temp_k: 273.15,
            rf_ohm: 50.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: i.clip,
            mean_peak_mv: i.peak,
            fit_mean_mv: Some(i.peak),
            baseline_noise_rms_mv: 1.0,
            effective_qe_or_pde: i.qe,
            fired_counts: &fired,
            calibrated_dcr_kcps: Some(i.dcr_kcps),
            calibrated_dcr_alpha: Some(0.0),
            dead_time: dtr.as_ref(),
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        })
    };
    assert_eq!(run(&base).ok_count, 6, "nominal setup must pass all six");

    // DCR rate at a given pile-up probability: R = -ln(1 - p)/tau_dead, tau_dead = 3 max(decay,
    // sensor fall, TIA tau) (LYSO 40 ns, S14160 45 ns, 150 MHz -> 135 ns).
    let tau_dead_s = 3.0 * 45.0f64.max(40.0).max(1000.0 / (2.0 * PI * 150.0)) * 1e-9;
    let dcr_at = |p_pct: f64| -(1.0 - p_pct / 100.0).ln() / tau_dead_s / 1e3;

    let e = 1e-6;
    let cases: Vec<(&str, &str, In, DiagnosticSeverity)> = vec![
        // 1 bias, PMT
        (
            "PMT 200 V -",
            "bias_mismatch",
            In {
                pmt: true,
                bias: 200.0 - e,
                ..base.clone()
            },
            Critical,
        ),
        (
            "PMT 200 V +",
            "bias_mismatch",
            In {
                pmt: true,
                bias: 200.0,
                ..base.clone()
            },
            if (200.0f64 - nom_hv).abs() / nom_hv > 0.35 {
                Warning
            } else {
                Good
            },
        ),
        (
            "PMT 2500 V -",
            "bias_mismatch",
            In {
                pmt: true,
                bias: 2500.0,
                ..base.clone()
            },
            if (2500.0f64 - nom_hv).abs() / nom_hv > 0.35 {
                Warning
            } else {
                Good
            },
        ),
        (
            "PMT 2500 V +",
            "bias_mismatch",
            In {
                pmt: true,
                bias: 2500.0 + e,
                ..base.clone()
            },
            Critical,
        ),
        (
            "PMT nominal +35 % -",
            "bias_mismatch",
            In {
                pmt: true,
                bias: nom_hv * 1.35 - 1e-3,
                ..base.clone()
            },
            Good,
        ),
        (
            "PMT nominal +35 % +",
            "bias_mismatch",
            In {
                pmt: true,
                bias: nom_hv * 1.35 + 1e-3,
                ..base.clone()
            },
            Warning,
        ),
        // 1 bias, SiPM
        (
            "SiPM 120 V -",
            "bias_mismatch",
            In {
                bias: 120.0,
                ..base.clone()
            },
            Warning,
        ),
        (
            "SiPM 120 V +",
            "bias_mismatch",
            In {
                bias: 120.0 + e,
                ..base.clone()
            },
            Critical,
        ),
        (
            "SiPM Vov 0.05 -",
            "bias_mismatch",
            In {
                bias: v_br + 0.0499,
                ..base.clone()
            },
            Critical,
        ),
        (
            "SiPM Vov 0.05 +",
            "bias_mismatch",
            In {
                bias: v_br + 0.0501,
                ..base.clone()
            },
            Good,
        ),
        (
            "SiPM Vov 10 -",
            "bias_mismatch",
            In {
                bias: v_br + 9.999,
                ..base.clone()
            },
            Good,
        ),
        (
            "SiPM Vov 10 +",
            "bias_mismatch",
            In {
                bias: v_br + 10.001,
                ..base.clone()
            },
            Warning,
        ),
        // 2 rail clipping
        (
            "clip 1 % -",
            "rail_clipping",
            In {
                clip: 1.0 - e,
                ..base.clone()
            },
            Good,
        ),
        (
            "clip 1 % +",
            "rail_clipping",
            In {
                clip: 1.0,
                ..base.clone()
            },
            Warning,
        ),
        (
            "clip 10 % -",
            "rail_clipping",
            In {
                clip: 10.0 - e,
                ..base.clone()
            },
            Warning,
        ),
        (
            "clip 10 % +",
            "rail_clipping",
            In {
                clip: 10.0,
                ..base.clone()
            },
            Critical,
        ),
        // 3 SiPM occupancy (p95 fired / cells)
        (
            "occupancy 10 % -",
            "sipm_saturation",
            In {
                fired: (0.10 * n_cells).floor() as u64,
                ..base.clone()
            },
            Good,
        ),
        (
            "occupancy 10 % +",
            "sipm_saturation",
            In {
                fired: (0.10 * n_cells).ceil() as u64,
                ..base.clone()
            },
            Warning,
        ),
        (
            "occupancy 40 % -",
            "sipm_saturation",
            In {
                fired: (0.40 * n_cells).floor() as u64,
                ..base.clone()
            },
            Warning,
        ),
        (
            "occupancy 40 % +",
            "sipm_saturation",
            In {
                fired: (0.40 * n_cells).ceil() as u64,
                ..base.clone()
            },
            Critical,
        ),
        // 4 dead time / pile-up (source report) and DCR pile-up
        (
            "loss 5 % -",
            "pileup_deadtime",
            In {
                dt: Some((5.0 - e, 0.0)),
                ..base.clone()
            },
            Good,
        ),
        (
            "loss 5 % +",
            "pileup_deadtime",
            In {
                dt: Some((5.0, 0.0)),
                ..base.clone()
            },
            Warning,
        ),
        (
            "loss 25 % -",
            "pileup_deadtime",
            In {
                dt: Some((25.0 - e, 0.0)),
                ..base.clone()
            },
            Warning,
        ),
        (
            "loss 25 % +",
            "pileup_deadtime",
            In {
                dt: Some((25.0, 0.0)),
                ..base.clone()
            },
            Critical,
        ),
        (
            "pile-up 3 % -",
            "pileup_deadtime",
            In {
                dt: Some((0.0, 3.0 - e)),
                ..base.clone()
            },
            Good,
        ),
        (
            "pile-up 3 % +",
            "pileup_deadtime",
            In {
                dt: Some((0.0, 3.0)),
                ..base.clone()
            },
            Warning,
        ),
        (
            "pile-up 15 % -",
            "pileup_deadtime",
            In {
                dt: Some((0.0, 15.0 - e)),
                ..base.clone()
            },
            Warning,
        ),
        (
            "pile-up 15 % +",
            "pileup_deadtime",
            In {
                dt: Some((0.0, 15.0)),
                ..base.clone()
            },
            Critical,
        ),
        (
            "DCR pile-up 2 % -",
            "pileup_deadtime",
            In {
                dcr_kcps: dcr_at(2.0) * (1.0 - 1e-9),
                ..base.clone()
            },
            Good,
        ),
        (
            "DCR pile-up 2 % +",
            "pileup_deadtime",
            In {
                dcr_kcps: dcr_at(2.0) * (1.0 + 1e-9),
                ..base.clone()
            },
            Warning,
        ),
        (
            "DCR pile-up 10 % -",
            "pileup_deadtime",
            In {
                dcr_kcps: dcr_at(10.0) * (1.0 - 1e-9),
                ..base.clone()
            },
            Warning,
        ),
        (
            "DCR pile-up 10 % +",
            "pileup_deadtime",
            In {
                dcr_kcps: dcr_at(10.0) * (1.0 + 1e-9),
                ..base.clone()
            },
            Critical,
        ),
        // 5 SNR = peak / baseline rms (rms 1 mV)
        (
            "SNR 5 -",
            "noise_snr",
            In {
                peak: 5.0 - e,
                ..base.clone()
            },
            Critical,
        ),
        (
            "SNR 5 +",
            "noise_snr",
            In {
                peak: 5.0,
                ..base.clone()
            },
            Warning,
        ),
        (
            "SNR 15 -",
            "noise_snr",
            In {
                peak: 15.0 - e,
                ..base.clone()
            },
            Warning,
        ),
        (
            "SNR 15 +",
            "noise_snr",
            In {
                peak: 15.0,
                ..base.clone()
            },
            Good,
        ),
        // 6 effective QE/PDE
        (
            "QE 0.08 -",
            "spectral_overlap",
            In {
                qe: 0.08 - e,
                ..base.clone()
            },
            Critical,
        ),
        (
            "QE 0.08 +",
            "spectral_overlap",
            In {
                qe: 0.08,
                ..base.clone()
            },
            Warning,
        ),
        (
            "QE 0.15 -",
            "spectral_overlap",
            In {
                qe: 0.15 - e,
                ..base.clone()
            },
            Warning,
        ),
        (
            "QE 0.15 +",
            "spectral_overlap",
            In {
                qe: 0.15,
                ..base.clone()
            },
            Good,
        ),
    ];
    let mut bad = Vec::new();
    for (name, code, inp, want) in &cases {
        let got = sev(&run(inp), code);
        if got != *want {
            bad.push(format!("{name}: {got:?} (documented {want:?})"));
        }
    }
    let r1 = bad.is_empty();
    eprintln!(
        "benchmark r: r1 {} {} cases, mismatches {bad:?} (PMT {} nominal {nom_hv} V, SiPM {} cells, V_br {v_br} V)",
        if r1 { "PASS" } else { "FAIL" },
        cases.len(),
        pmt.manifest.part_number,
        n_cells
    );

    // r2: charge deficit stated in the SIPM_*_OCCUPANCY comment (10 % ≈ 5 %, 40 % ≈ 22 %; the first
    // run found "23 %" against 21.7 %, comment corrected, results.json)
    let nl = |o: f64| SipmSaturation::new(o * 10_000.0, 10_000.0, None).nonlinearity_pct;
    let (d10, d40) = (nl(SIPM_WARN_OCCUPANCY), nl(SIPM_CRITICAL_OCCUPANCY));
    let r2 = (d10 - 5.0).abs() <= 0.5 && (d40 - 22.0).abs() <= 0.5;
    eprintln!(
        "benchmark r: r2 {} charge deficit at 10 % occupancy {d10:.2} % (comment 5 %), at 40 % {d40:.2} % (comment 22 %); DCR pile-up 1 - exp(-R tau) checked through the r1 DCR boundary cases",
        if r2 { "PASS" } else { "FAIL" }
    );
    assert!(r1 && r2, "benchmark r1/r2 failed");
}
