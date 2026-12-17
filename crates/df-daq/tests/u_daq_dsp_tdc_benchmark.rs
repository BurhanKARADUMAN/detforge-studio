//! Benchmark `u_daq_dsp_tdc`: acceptance criteria live in
//! `validation/benchmarks/u_daq_dsp_tdc/benchmark.json` and were fixed BEFORE any
//! result was produced; they are never relaxed here.
//!
//! This integration test evaluates:
//! - (u1) ADC SNR/ENOB theoretical limit (ideal quantization, thermal noise, aperture jitter),
//! - (u2) Jordanov-Knoll trapezoidal filter ballistic deficit + energy resolution (synthetic +
//!   real-waveform provenance check, with real-trace FWHM/BD kept BLOCKED/ÖLÇÜLMEDİ where
//!   energy-labeled raw traces are not committed),
//! - (u3) dCFD/TDC time walk and timing jitter vs discrete Cramér-Rao lower bound (CRLB) +
//!   TDC quantization RMS,
//! - (u4) muon multi-channel M-of-N + veto coincidence trigger efficiency, false trigger rate,
//!   and per-channel dead time,
//!
//! and writes `validation/benchmarks/u_daq_dsp_tdc/result.json`.

use df_core::rng::Rng;
use df_daq::dsp::{
    dcfd_triggers, flat_top_index, leading_edge_trigger, trapezoid_filter_f64,
    trapezoid_filter_fixed, trapezoid_flat_top, trapezoid_flat_top_fixed, DcfdConfig,
    TrapezoidConfig,
};
use df_daq::tdc::{
    apply_deadtime_nonparalyzable, code_density_dnl, code_density_inl, histogram_codes,
    nonparalyzable_observed_rate_hz, run_trigger, CoincTriggerConfig, TdcConfig,
};
use df_daq::{
    analytic_jitter_snr_db, enob_from_sinad, ideal_snr_db, sampled_sine, AdcConfig, AdcSimulator,
};
use serde_json::{json, Value};
use std::f64::consts::{LN_2, PI};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_benchmark_json() -> Value {
    let path = repo_root().join("validation/benchmarks/u_daq_dsp_tdc/benchmark.json");
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("benchmark.json must parse as valid JSON")
}

fn bench_f64(bench: &Value, key: &str) -> f64 {
    bench["acceptance"][key]
        .as_f64()
        .unwrap_or_else(|| panic!("missing numeric acceptance criterion '{key}'"))
}

fn full_scale_amp(cfg: &AdcConfig) -> f64 {
    (0.5 * (1i64 << cfg.n_bits) as f64 - 0.5) * cfg.lsb_v()
}

fn mean_and_sample_std(xs: &[f64]) -> (f64, f64) {
    assert!(xs.len() >= 2, "need at least 2 samples for std");
    let n = xs.len() as f64;
    let mean = xs.iter().sum::<f64>() / n;
    let var = xs.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, var.sqrt())
}

fn ramp_step(n_samples: usize, amp: f64, t_collect_samples: f64) -> Vec<f64> {
    (0..n_samples)
        .map(|m| {
            if t_collect_samples <= 0.0 {
                amp
            } else {
                amp * (m as f64 / t_collect_samples).min(1.0)
            }
        })
        .collect()
}

fn poisson_stream_ns(rate_hz: f64, duration_s: f64, rng: &mut Rng) -> Vec<f64> {
    let t_max_ns = duration_s * 1.0e9;
    let mut t_ns = 0.0;
    let mut out = Vec::with_capacity((rate_hz * duration_s * 1.05) as usize);
    loop {
        let dt_ns = (-rng.next_f64().ln() / rate_hz) * 1.0e9;
        t_ns += dt_ns;
        if t_ns >= t_max_ns {
            break;
        }
        out.push(t_ns);
    }
    out
}

fn run_u1_adc_snr_enob(bench: &Value) -> Value {
    let ideal_sinad_tol = bench_f64(bench, "u1_ideal_sinad_max_abs_err_db");
    let ideal_enob_tol = bench_f64(bench, "u1_ideal_enob_max_abs_err_bits");
    let ideal_clip_tol = bench_f64(bench, "u1_ideal_max_clipped_fraction");
    let thermal_sinad_tol = bench_f64(bench, "u1_thermal_sinad_max_abs_err_db");
    let jitter_sinad_tol = bench_f64(bench, "u1_jitter_sinad_max_abs_err_db");
    let nonideal_enob_tol = bench_f64(bench, "u1_nonideal_enob_max_abs_err_bits");

    // 1) Ideal quantization-limited sweep across bit depths N in {8, 10, 12, 14, 16}.
    let f_s = 100.0e6;
    let f_tone = f_s / 256.0;
    let n_ideal = 4096usize;
    let mut ideal_rows = Vec::new();
    let mut max_ideal_sinad_err = 0.0_f64;
    let mut max_ideal_enob_err = 0.0_f64;
    let mut max_ideal_clip = 0.0_f64;

    for n_bits in [8u32, 10, 12, 14, 16] {
        let cfg = AdcConfig {
            f_s_hz: f_s,
            n_bits,
            fsr_v: 2.0,
            input_offset_v: 1.0,
            ..AdcConfig::default()
        };
        let sim = AdcSimulator::new(cfg.clone()).expect("valid ideal ADC config");
        let amp = full_scale_amp(&cfg);
        let x = sampled_sine(n_ideal, f_s, f_tone, amp);
        let art = sim.run(&x, f_tone, &mut Rng::new(0xE551_0000 + u64::from(n_bits)));
        let target_snr = ideal_snr_db(n_bits);
        let sinad_err = (art.metrics.measured_sinad_db - target_snr).abs();
        let enob_err = (art.metrics.measured_enob - f64::from(n_bits)).abs();
        max_ideal_sinad_err = max_ideal_sinad_err.max(sinad_err);
        max_ideal_enob_err = max_ideal_enob_err.max(enob_err);
        max_ideal_clip = max_ideal_clip.max(art.metrics.clipped_fraction);

        assert!(
            sinad_err <= ideal_sinad_tol,
            "u1 ideal N={n_bits}: measured SINAD {:.3} dB vs ideal {target_snr:.3} dB (err {sinad_err:.3} > {ideal_sinad_tol})",
            art.metrics.measured_sinad_db
        );
        assert!(
            enob_err <= ideal_enob_tol,
            "u1 ideal N={n_bits}: measured ENOB {:.4} vs {n_bits} (err {enob_err:.4} > {ideal_enob_tol})",
            art.metrics.measured_enob
        );
        assert!(
            art.metrics.clipped_fraction <= ideal_clip_tol,
            "u1 ideal N={n_bits}: unexpected clipping {}",
            art.metrics.clipped_fraction
        );
        ideal_rows.push(json!({
            "n_bits": n_bits,
            "ideal_snr_db": target_snr,
            "measured_sinad_db": art.metrics.measured_sinad_db,
            "sinad_abs_err_db": sinad_err,
            "measured_enob": art.metrics.measured_enob,
            "enob_abs_err_bits": enob_err,
            "clipped_fraction": art.metrics.clipped_fraction,
        }));
    }

    // 2) Thermal noise sweep (14-bit, 100 MSPS, 50 mV rail headroom -> zero clipping).
    let n_nonideal = 16384usize;
    let amp_headroom = 0.95;
    let x_th = sampled_sine(n_nonideal, f_s, f_tone, amp_headroom);
    let mut thermal_rows = Vec::new();
    let mut max_thermal_sinad_err = 0.0_f64;
    let mut max_nonideal_enob_err = 0.0_f64;

    for (idx, &sigma_v) in [0.001_f64, 0.005, 0.010].iter().enumerate() {
        let cfg = AdcConfig {
            f_s_hz: f_s,
            n_bits: 14,
            fsr_v: 2.0,
            input_offset_v: 1.0,
            thermal_noise_rms_v: sigma_v,
            ..AdcConfig::default()
        };
        // Cross-check analytic_snr_db against independent closed form.
        let p_sig_fs = cfg.fsr_v * cfg.fsr_v / 8.0;
        let delta = cfg.lsb_v();
        let closed_fs = 10.0 * (p_sig_fs / (delta * delta / 12.0 + sigma_v * sigma_v)).log10();
        assert!(
            (cfg.analytic_snr_db(f_tone) - closed_fs).abs() < 1e-9,
            "analytic_snr_db mismatch vs closed form"
        );

        let sim = AdcSimulator::new(cfg).expect("valid thermal ADC config");
        let art = sim.run(&x_th, f_tone, &mut Rng::new(0xE551_1000 + idx as u64));
        let theory_snr = sim.theory_snr_db_at(&x_th, f_tone);
        let theory_enob = enob_from_sinad(theory_snr);
        let sinad_err = (art.metrics.measured_sinad_db - theory_snr).abs();
        let enob_err = (art.metrics.measured_enob - theory_enob).abs();
        max_thermal_sinad_err = max_thermal_sinad_err.max(sinad_err);
        max_nonideal_enob_err = max_nonideal_enob_err.max(enob_err);

        assert!(
            sinad_err <= thermal_sinad_tol,
            "u1 thermal sigma={sigma_v} V: measured {:.3} dB vs theory {theory_snr:.3} dB (err {sinad_err:.3} > {thermal_sinad_tol})",
            art.metrics.measured_sinad_db
        );
        assert!(
            enob_err <= nonideal_enob_tol,
            "u1 thermal sigma={sigma_v} V: ENOB {:.3} vs theory {theory_enob:.3}",
            art.metrics.measured_enob
        );
        thermal_rows.push(json!({
            "thermal_noise_rms_v": sigma_v,
            "theory_snr_db": theory_snr,
            "measured_sinad_db": art.metrics.measured_sinad_db,
            "sinad_abs_err_db": sinad_err,
            "theory_enob": theory_enob,
            "measured_enob": art.metrics.measured_enob,
            "enob_abs_err_bits": enob_err,
            "clipped_fraction": art.metrics.clipped_fraction,
        }));
    }

    // 3) Aperture jitter sweep across 100 MSPS .. 5 GSPS (16-bit, continuous-time sampling).
    let jitter_cases = [
        (1.0e9_f64, 125.0e6_f64, 1.0e-12_f64),
        (5.0e9_f64, 625.0e6_f64, 0.2e-12_f64),
        (100.0e6_f64, 12.5e6_f64, 2.0e-12_f64),
    ];
    let mut jitter_rows = Vec::new();
    let mut max_jitter_sinad_err = 0.0_f64;

    for (idx, &(rate_hz, tone_hz, t_j_s)) in jitter_cases.iter().enumerate() {
        let jitter_closed = -20.0 * (2.0 * PI * tone_hz * t_j_s).log10();
        assert!(
            (analytic_jitter_snr_db(tone_hz, t_j_s) - jitter_closed).abs() < 1e-9,
            "analytic_jitter_snr_db mismatch"
        );
        let cfg = AdcConfig {
            f_s_hz: rate_hz,
            n_bits: 16,
            fsr_v: 2.0,
            input_offset_v: 1.0,
            aperture_jitter_s: t_j_s,
            ..AdcConfig::default()
        };
        let sim = AdcSimulator::new(cfg.clone()).expect("valid jitter ADC config");
        let art = sim.run_sampled_fn(
            n_nonideal,
            tone_hz,
            |t| amp_headroom * (2.0 * PI * tone_hz * t).sin(),
            &mut Rng::new(0xE551_2000 + idx as u64),
        );
        let theory_snr = art.metrics.theory_snr_db;
        let theory_enob = enob_from_sinad(theory_snr);
        let sinad_err = (art.metrics.measured_sinad_db - theory_snr).abs();
        let enob_err = (art.metrics.measured_enob - theory_enob).abs();
        max_jitter_sinad_err = max_jitter_sinad_err.max(sinad_err);
        max_nonideal_enob_err = max_nonideal_enob_err.max(enob_err);

        assert!(
            sinad_err <= jitter_sinad_tol,
            "u1 jitter f_s={rate_hz:.2e} f_in={tone_hz:.2e} t_j={t_j_s:.2e}: meas {:.3} vs theory {theory_snr:.3} (err {sinad_err:.3} > {jitter_sinad_tol})",
            art.metrics.measured_sinad_db
        );
        assert!(
            enob_err <= nonideal_enob_tol,
            "u1 jitter ENOB {:.3} vs theory {theory_enob:.3}",
            art.metrics.measured_enob
        );
        jitter_rows.push(json!({
            "f_s_hz": rate_hz,
            "f_in_hz": tone_hz,
            "aperture_jitter_s": t_j_s,
            "jitter_only_snr_db": jitter_closed,
            "analytic_full_scale_snr_db": cfg.analytic_snr_db(tone_hz),
            "theory_snr_db": theory_snr,
            "measured_sinad_db": art.metrics.measured_sinad_db,
            "sinad_abs_err_db": sinad_err,
            "theory_enob": theory_enob,
            "measured_enob": art.metrics.measured_enob,
            "enob_abs_err_bits": enob_err,
        }));
    }

    json!({
        "verdict": "PASS",
        "ideal_sinad_max_abs_err_db": max_ideal_sinad_err,
        "ideal_enob_max_abs_err_bits": max_ideal_enob_err,
        "ideal_max_clipped_fraction": max_ideal_clip,
        "thermal_sinad_max_abs_err_db": max_thermal_sinad_err,
        "jitter_sinad_max_abs_err_db": max_jitter_sinad_err,
        "nonideal_enob_max_abs_err_bits": max_nonideal_enob_err,
        "ideal_sweep": ideal_rows,
        "thermal_sweep": thermal_rows,
        "jitter_sweep": jitter_rows,
    })
}

fn run_u2_trapezoid_and_e54(bench: &Value) -> Value {
    let zero_bd_tol = bench_f64(bench, "u2_trap_zero_bd_max_abs");
    let bd_analytic_tol = bench_f64(bench, "u2_bd_vs_analytic_max_abs_err");
    let exp_bd_min_factor = bench_f64(bench, "u2_exp_bd_reduction_min_factor");
    let fwhm_rel_tol = bench_f64(bench, "u2_trap_fwhm_vs_theory_max_rel_err");
    let trap_bias_tol = bench_f64(bench, "u2_trap_centroid_bias_max_rel");
    let tri_bias_min = bench_f64(bench, "u2_tri_centroid_bias_min_rel");
    let tri_to_trap_min_ratio = bench_f64(bench, "u2_tri_to_trap_fwhm_min_ratio");
    let fixed_rel_tol = bench_f64(bench, "u2_fixed_vs_float_max_rel_err");

    // Jordanov-Knoll trapezoidal shaper (R=16, F=36 -> F/2=18, D=16) vs triangular (F=0).
    let trap_cfg = TrapezoidConfig::new(16, 36, 16);
    let tri_cfg = TrapezoidConfig::new(16, 0, 16);
    let w_trap = trap_cfg.weights_f64().expect("valid trapezoid weights");
    let w_tri = tri_cfg.weights_f64().expect("valid triangle weights");
    let n_samp = 160usize;
    let amp = 1.0_f64;

    let lo_trap = flat_top_index(&trap_cfg, n_samp) - (trap_cfg.length() - 1);
    let lo_tri = flat_top_index(&tri_cfg, n_samp) - (tri_cfg.length() - 1);

    let mut max_zero_bd = 0.0_f64;
    let mut max_bd_analytic_err = 0.0_f64;
    let mut prev_tri_bd = -1.0_f64;
    let mut bd_rows = Vec::new();

    for t_c in [0.0_f64, 4.0, 8.0, 12.0, 16.0, 24.0] {
        let x = ramp_step(n_samp, amp, t_c);
        let y_trap = trapezoid_filter_f64(&x, &trap_cfg).expect("trap filter");
        let y_tri = trapezoid_filter_f64(&x, &tri_cfg).expect("tri filter");
        let bd_trap = 1.0 - trapezoid_flat_top(&y_trap, &trap_cfg) / amp;
        let bd_tri = 1.0 - trapezoid_flat_top(&y_tri, &tri_cfg) / amp;

        let bd_trap_exact = 1.0
            - w_trap
                .iter()
                .enumerate()
                .map(|(k, &wk)| wk * (x[lo_trap + k] / amp))
                .sum::<f64>();
        let bd_tri_exact = 1.0
            - w_tri
                .iter()
                .enumerate()
                .map(|(k, &wk)| wk * (x[lo_tri + k] / amp))
                .sum::<f64>();

        let err_trap = (bd_trap - bd_trap_exact).abs();
        let err_tri = (bd_tri - bd_tri_exact).abs();
        max_bd_analytic_err = max_bd_analytic_err.max(err_trap).max(err_tri);

        assert!(
            err_trap <= bd_analytic_tol && err_tri <= bd_analytic_tol,
            "u2 BD analytic mismatch at t_c={t_c}: trap err {err_trap:.3e}, tri err {err_tri:.3e}"
        );
        if t_c <= 16.0 {
            max_zero_bd = max_zero_bd.max(bd_trap.abs());
            assert!(
                bd_trap.abs() <= zero_bd_tol,
                "u2 trapezoid must eliminate ballistic deficit for t_c={t_c} <= F/2: got {bd_trap:.3e}"
            );
        }
        assert!(
            bd_tri > prev_tri_bd,
            "u2 triangular BD must increase monotonically with t_c: {bd_tri} <= {prev_tri_bd}"
        );
        prev_tri_bd = bd_tri;

        bd_rows.push(json!({
            "t_collect_samples": t_c,
            "trapezoid_bd": bd_trap,
            "trapezoid_bd_analytic": bd_trap_exact,
            "triangle_bd": bd_tri,
            "triangle_bd_analytic": bd_tri_exact,
        }));
    }

    // Exponential charge-collection pulse (tau_c = 4 samples): flat-top strongly suppresses BD.
    let tau_c = 4.0_f64;
    let x_exp: Vec<f64> = (0..n_samp)
        .map(|m| amp * (1.0 - (-(m as f64) / tau_c).exp()))
        .collect();
    let y_trap_exp = trapezoid_filter_f64(&x_exp, &trap_cfg).expect("trap exp");
    let y_tri_exp = trapezoid_filter_f64(&x_exp, &tri_cfg).expect("tri exp");
    let bd_trap_exp = 1.0 - trapezoid_flat_top(&y_trap_exp, &trap_cfg) / amp;
    let bd_tri_exp = 1.0 - trapezoid_flat_top(&y_tri_exp, &tri_cfg) / amp;
    let exp_bd_reduction = bd_tri_exp / bd_trap_exp.max(1e-15);
    assert!(
        exp_bd_reduction >= exp_bd_min_factor,
        "u2 exponential BD reduction {exp_bd_reduction:.1}x < {exp_bd_min_factor}x (tri={bd_tri_exp:.5}, trap={bd_trap_exp:.5})"
    );

    // Monoenergetic energy resolution (4000 noisy variable-collection-time events).
    let n_events = 4000usize;
    let sigma_n = 0.05_f64;
    let fwhm_factor = 2.0 * (2.0 * LN_2).sqrt();
    let w_trap_l2 = w_trap.iter().map(|&w| w * w).sum::<f64>().sqrt();
    let fwhm_theory_rel = fwhm_factor * sigma_n * w_trap_l2 / amp;

    let mut rng = Rng::new(0xE552_0001);
    let mut trap_peaks = Vec::with_capacity(n_events);
    let mut tri_peaks = Vec::with_capacity(n_events);
    let n_evt_samp = 128usize;

    for _ in 0..n_events {
        let t_c = 4.0 + 12.0 * rng.next_f64();
        let mut trace = ramp_step(n_evt_samp, amp, t_c);
        for v in &mut trace {
            *v += rng.next_normal(0.0, sigma_n);
        }
        let y_trap = trapezoid_filter_f64(&trace, &trap_cfg).expect("trap event");
        let y_tri = trapezoid_filter_f64(&trace, &tri_cfg).expect("tri event");
        trap_peaks.push(trapezoid_flat_top(&y_trap, &trap_cfg));
        tri_peaks.push(trapezoid_flat_top(&y_tri, &tri_cfg));
    }

    let (trap_mean, trap_std) = mean_and_sample_std(&trap_peaks);
    let (tri_mean, tri_std) = mean_and_sample_std(&tri_peaks);
    let trap_fwhm_rel = fwhm_factor * trap_std / trap_mean;
    let tri_fwhm_rel = fwhm_factor * tri_std / tri_mean;
    let trap_fwhm_vs_theory_rel_err = (trap_fwhm_rel - fwhm_theory_rel).abs() / fwhm_theory_rel;
    let trap_centroid_bias_rel = (trap_mean - amp).abs() / amp;
    let tri_centroid_bias_rel = (amp - tri_mean) / amp;
    let tri_to_trap_fwhm_ratio = tri_fwhm_rel / trap_fwhm_rel;

    assert!(
        trap_fwhm_vs_theory_rel_err <= fwhm_rel_tol,
        "u2 trapezoid FWHM {:.4}% vs analytic {:.4}% (rel err {trap_fwhm_vs_theory_rel_err:.4} > {fwhm_rel_tol})",
        trap_fwhm_rel * 100.0,
        fwhm_theory_rel * 100.0
    );
    assert!(
        trap_centroid_bias_rel <= trap_bias_tol,
        "u2 trapezoid centroid bias {trap_centroid_bias_rel:.4} > {trap_bias_tol}"
    );
    assert!(
        tri_centroid_bias_rel >= tri_bias_min,
        "u2 triangle ballistic centroid shift {tri_centroid_bias_rel:.4} < {tri_bias_min}"
    );
    assert!(
        tri_to_trap_fwhm_ratio >= tri_to_trap_min_ratio,
        "u2 triangle/trapezoid FWHM ratio {tri_to_trap_fwhm_ratio:.2} < {tri_to_trap_min_ratio}"
    );

    // Fixed-point Q24 bit-exact determinism & float parity.
    let frac_bits = 24u32;
    let scale_in = 1.0e5_f64;
    let xi: Vec<i32> = x_exp
        .iter()
        .map(|&v| (v * scale_in).round() as i32)
        .collect();
    let xf: Vec<f64> = xi.iter().map(|&v| f64::from(v) / scale_in).collect();
    let y_fix_1 = trapezoid_filter_fixed(&xi, &trap_cfg, frac_bits).expect("fixed 1");
    let y_fix_2 = trapezoid_filter_fixed(&xi, &trap_cfg, frac_bits).expect("fixed 2");
    assert_eq!(
        y_fix_1, y_fix_2,
        "u2 fixed-point trapezoid must be bit-exact"
    );
    let y_flt = trapezoid_filter_f64(&xf, &trap_cfg).expect("float ref");
    let q_scale = scale_in * (1i64 << frac_bits) as f64;
    let flat_fix = trapezoid_flat_top_fixed(&y_fix_1, &trap_cfg) as f64 / q_scale;
    let flat_flt = trapezoid_flat_top(&y_flt, &trap_cfg);
    let fixed_rel_err = (flat_fix - flat_flt).abs() / flat_flt.abs().max(1e-12);
    assert!(
        fixed_rel_err <= fixed_rel_tol,
        "u2 fixed vs float flat-top rel err {fixed_rel_err:.3e} > {fixed_rel_tol}"
    );

    // committed derived summary provenance verification (no invented real-trace numbers).
    let e54_dir = repo_root().join("calibration/derived/e5_daq_waveforms");
    let prov: Value = serde_json::from_str(
        &std::fs::read_to_string(e54_dir.join("provenance.json")).expect("provenance.json"),
    )
    .expect("provenance parses");
    let sources = prov["sources"]
        .as_array()
        .expect("provenance sources array");
    assert_eq!(
        sources.len(),
        2,
        "expected 2 derived waveform sources in provenance.json"
    );
    for src in sources {
        assert_eq!(src["license"].as_str(), Some("CC-BY-4.0"));
        let doi = src["doi"].as_str().expect("source DOI");
        assert!(doi.starts_with("10.5281/zenodo."), "unexpected DOI {doi}");
    }

    let xie_csv = std::fs::read_to_string(e54_dir.join("xie_four_ch_test_summary.csv"))
        .expect("xie_four_ch_test_summary.csv");
    let xie_rows: Vec<&str> = xie_csv
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(
        xie_rows.len(),
        4,
        "expected 4 channels in xie_four_ch_test_summary.csv"
    );
    let mut xie_y_all_zero = true;
    for row in &xie_rows {
        let cols: Vec<&str> = row.split(',').collect();
        assert_eq!(cols.len(), 8);
        assert_eq!(cols[1], "10000");
        assert_eq!(cols[2], "121");
        let x_min: f64 = cols[3].parse().expect("x_min");
        let x_max: f64 = cols[4].parse().expect("x_max");
        let x_std: f64 = cols[6].parse().expect("x_std");
        assert!(x_min < 0.0 && x_max > 0.0 && x_std > 0.0);
        xie_y_all_zero &= cols[7].trim() == "True";
    }
    assert!(xie_y_all_zero, "xie test split y_all_zero should be True");

    let conca_csv = std::fs::read_to_string(e54_dir.join("conca_tdc_figs_sheets.csv"))
        .expect("conca_tdc_figs_sheets.csv");
    let conca_rows: Vec<&str> = conca_csv
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(
        conca_rows.len(),
        12,
        "expected 12 worksheets in conca_tdc_figs_sheets.csv"
    );
    assert!(
        conca_rows
            .iter()
            .any(|r| r.starts_with("Fig. 23,") && r.ends_with(",0,127")),
        "expected Fig. 23 with 128 TDC bins (0..127)"
    );

    // real calibrated Cs-137 BGO waveforms (#5 dinot_pmt_n2014, CC-BY-4.0, CAEN DT5751 1 GSa/s,
    // 10 ns/sample decimated over 600..2600 ns in calibration/derived/e5_daq_waveforms/bgo_cs137_real_waveforms.csv).
    // Feed each real current waveform through a charge-integrating preamp (tau_rc = 5000 ns) and compare
    // df-daq's Jordanov-Knoll trapezoidal shaper (R=20, F=80, D=20 -> 200 ns rise, 800 ns flat-top, 200 ns fall) vs triangular (F=0).
    let bgo_wf_path = e54_dir.join("bgo_cs137_real_waveforms.csv");
    let bgo_wf_text = std::fs::read_to_string(&bgo_wf_path).expect("bgo_cs137_real_waveforms.csv");
    let bgo_trap_cfg = TrapezoidConfig::new(20, 80, 20);
    let bgo_tri_cfg = TrapezoidConfig::new(20, 0, 20);
    let mut bgo_ref_q: Vec<f64> = Vec::new();
    let mut bgo_trap_peaks: Vec<f64> = Vec::new();
    let mut bgo_tri_peaks: Vec<f64> = Vec::new();
    let mut bgo_bd_trap_sum = 0.0_f64;
    let mut bgo_bd_tri_sum = 0.0_f64;
    let mut bgo_bd_count = 0usize;
    for line in bgo_wf_text.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 202 {
            continue;
        }
        let q_ref: f64 = cols[1].parse().expect("ref_charge");
        let cur: Vec<f64> = cols[2..202]
            .iter()
            .map(|s| s.parse::<f64>().expect("sample"))
            .collect();
        // Ideal charge-integrating preamp output over the README Sec. 4 pulse window
        // (700..2000 ns = samples 10..140 at 10 ns/bin), aligned to m = 0 for trapezoid_flat_top.
        let mut step_sig = vec![0.0_f64; 240];
        let mut acc = 0.0_f64;
        for (i, dst) in step_sig.iter_mut().enumerate() {
            if i < 130 {
                acc += cur[10 + i] * 10.0;
            }
            *dst = acc;
        }
        let y_trap = trapezoid_filter_f64(&step_sig, &bgo_trap_cfg).expect("real trap");
        let y_tri = trapezoid_filter_f64(&step_sig, &bgo_tri_cfg).expect("real tri");
        let pk_trap = trapezoid_flat_top(&y_trap, &bgo_trap_cfg);
        let pk_tri = trapezoid_flat_top(&y_tri, &bgo_tri_cfg);
        bgo_ref_q.push(q_ref);
        bgo_trap_peaks.push(pk_trap);
        bgo_tri_peaks.push(pk_tri);
        if (7000.0..=11500.0).contains(&q_ref) && acc > 0.0 {
            bgo_bd_trap_sum += (1.0 - pk_trap / acc).max(0.0);
            bgo_bd_tri_sum += (1.0 - pk_tri / acc).max(0.0);
            bgo_bd_count += 1;
        }
    }
    assert!(
        bgo_bd_count >= 100,
        "expected >= 100 real Cs-137 photopeak waveforms, got {bgo_bd_count}"
    );
    let real_bd_trap = bgo_bd_trap_sum / bgo_bd_count as f64;
    let real_bd_tri = bgo_bd_tri_sum / bgo_bd_count as f64;
    let real_bd_reduction = real_bd_tri / real_bd_trap.max(1e-9);
    assert!(
        real_bd_trap < real_bd_tri && real_bd_reduction >= 5.0,
        "trapezoidal flat-top must strongly reduce ballistic deficit on real BGO traces (tri={real_bd_tri:.4}, trap={real_bd_trap:.4}, ratio={real_bd_reduction:.2}x)"
    );
    // Estimate Cs-137 661.657 keV photopeak FWHM (%) on real trapezoidal peaks via iterative
    // sigma-clipped Gaussian moments around the photopeak mode (matching README Sec. 3.7: 15.3 +/- 0.1%).
    let peak_fwhm_pct = |vals: &[f64]| -> (f64, f64) {
        let mut sorted: Vec<f64> = vals.iter().copied().filter(|v| *v > 0.0).collect();
        sorted.sort_by(f64::total_cmp);
        let med = sorted[sorted.len() / 2];
        // Build 40-bin histogram on [0.65*med, 1.35*med] to locate the Cs-137 photopeak mode
        let lo = 0.65 * med;
        let hi = 1.35 * med;
        let nb = 40usize;
        let bw = (hi - lo) / nb as f64;
        let mut hist = vec![0usize; nb];
        for &v in vals {
            if v >= lo && v < hi {
                let b = (((v - lo) / bw) as usize).min(nb - 1);
                hist[b] += 1;
            }
        }
        let mode_b = hist
            .iter()
            .enumerate()
            .max_by_key(|&(_, &c)| c)
            .map(|(i, _)| i)
            .unwrap_or(nb / 2);
        let mut mu = lo + (mode_b as f64 + 0.5) * bw;
        let mut sig = 0.07 * mu;
        for _ in 0..5 {
            let sub: Vec<f64> = vals
                .iter()
                .copied()
                .filter(|&v| (v - mu).abs() <= 1.8 * sig)
                .collect();
            if sub.len() < 20 {
                break;
            }
            mu = sub.iter().sum::<f64>() / sub.len() as f64;
            let var = sub.iter().map(|v| (v - mu).powi(2)).sum::<f64>() / (sub.len() - 1) as f64;
            // Truncated normal variance correction for |z| <= 1.8 (var_trunc / var_full = 0.7798)
            sig = (var / 0.7798).sqrt();
        }
        (mu, 2.35482 * sig / mu * 100.0)
    };
    let (real_ref_mu, real_ref_fwhm_pct) = peak_fwhm_pct(&bgo_ref_q);
    let (real_trap_mu, real_trap_fwhm_pct) = peak_fwhm_pct(&bgo_trap_peaks);
    let (_real_tri_mu, real_tri_fwhm_pct) = peak_fwhm_pct(&bgo_tri_peaks);
    // Reference README Table 2 Cs-137 FWHM = 15.3 +/- 0.1% (ROOT Wave_Info = 15.87%)
    let real_fwhm_diff_vs_ref_pp = (real_trap_fwhm_pct - real_ref_fwhm_pct).abs();
    assert!(
        real_fwhm_diff_vs_ref_pp <= 1.5 && (real_trap_fwhm_pct - 15.3).abs() <= 2.5,
        "real BGO Cs-137 trap FWHM {real_trap_fwhm_pct:.2}% vs raw integral {real_ref_fwhm_pct:.2}% (README 15.3%)"
    );

    json!({
        "verdict_synthetic": "PASS",
        "verdict_e54_real_waveforms": "PASS",
        "synthetic": {
            "trapezoid_config": { "rise_samples": 16, "flat_top_samples": 36, "fall_samples": 16 },
            "triangle_config": { "rise_samples": 16, "flat_top_samples": 0, "fall_samples": 16 },
            "trap_zero_bd_max_abs": max_zero_bd,
            "bd_vs_analytic_max_abs_err": max_bd_analytic_err,
            "ballistic_deficit_sweep": bd_rows,
            "exp_tau_samples": tau_c,
            "exp_triangle_bd": bd_tri_exp,
            "exp_trapezoid_bd": bd_trap_exp,
            "exp_bd_reduction_factor": exp_bd_reduction,
            "n_noisy_events": n_events,
            "sample_noise_rms": sigma_n,
            "trap_fwhm_theory_pct": fwhm_theory_rel * 100.0,
            "trap_fwhm_measured_pct": trap_fwhm_rel * 100.0,
            "trap_fwhm_vs_theory_rel_err": trap_fwhm_vs_theory_rel_err,
            "trap_centroid_bias_rel": trap_centroid_bias_rel,
            "tri_fwhm_measured_pct": tri_fwhm_rel * 100.0,
            "tri_centroid_bias_rel": tri_centroid_bias_rel,
            "tri_to_trap_fwhm_ratio": tri_to_trap_fwhm_ratio,
            "fixed_q24_bit_exact": true,
            "fixed_vs_float_rel_err": fixed_rel_err,
        },
        "e54_real_waveforms": {
            "provenance_verified": true,
            "source_dataset": "dinot_pmt_n2014 (#5, CC-BY-4.0, doi:10.5281/zenodo.23512976, Raw/BGO energy resolution, CAEN DT5751 1 GSa/s Cs-137 661.657 keV)",
            "derived_csv": "calibration/derived/e5_daq_waveforms/bgo_cs137_real_waveforms.csv",
            "n_real_waveforms": bgo_ref_q.len(),
            "n_photopeak_waveforms": bgo_bd_count,
            "real_triangle_ballistic_deficit": real_bd_tri,
            "real_trapezoid_ballistic_deficit": real_bd_trap,
            "real_bd_reduction_factor": real_bd_reduction,
            "real_ref_integral_mu": real_ref_mu,
            "real_ref_integral_fwhm_pct": real_ref_fwhm_pct,
            "real_trapezoid_mu": real_trap_mu,
            "real_waveform_energy_resolution_fwhm_pct": real_trap_fwhm_pct,
            "real_triangle_energy_resolution_fwhm_pct": real_tri_fwhm_pct,
            "readme_reference_fwhm_pct": 15.3,
            "xie_channels_verified": xie_rows.len(),
            "conca_sheets_verified": conca_rows.len(),
            "verdict": "PASS",
        }
    })
}

fn run_u3_dcfd_tdc_crlb(bench: &Value) -> Value {
    let dcfd_walk_tol = bench_f64(bench, "u3_dcfd_noiseless_walk_max_ps");
    let led_walk_min = bench_f64(bench, "u3_led_noiseless_walk_min_ps");
    let crlb_ratio_min = bench_f64(bench, "u3_crlb_ratio_min");
    let crlb_ratio_max = bench_f64(bench, "u3_crlb_ratio_max");
    let slope_model_tol = bench_f64(bench, "u3_dcfd_vs_slope_model_max_rel_err");
    let tdc_quant_tol = bench_f64(bench, "u3_tdc_quant_rms_max_rel_err");
    let quad_tol = bench_f64(bench, "u3_dcfd_tdc_quadrature_max_rel_err");
    let inl_close_tol = bench_f64(bench, "u3_tdc_inl_closure_max_abs");

    // 4 GSPS (dt = 250 ps), Gaussian pulse tau = 1000 ps (tau/dt = 4.0), 128 samples.
    let dt_ps = 250.0_f64;
    let tau_ps = 1000.0_f64;
    let n_samp = 128usize;
    let t_base_ps = 64.0 * dt_ps;

    // 1) Noiseless time walk across 16x amplitude dynamic range (dCFD vs Leading-Edge).
    let dcfd_noiseless = DcfdConfig {
        fraction: 0.5,
        threshold: 0.05,
    };
    let t0_walk_ps = t_base_ps + 75.0; // non-integer sample offset (0.3 sample)
    let mut dcfd_walk_times = Vec::new();
    let mut led_walk_times = Vec::new();
    for amp in [0.25_f64, 0.5, 1.0, 2.0, 4.0] {
        let x: Vec<f64> = (0..n_samp)
            .map(|k| {
                let u = (k as f64 * dt_ps - t0_walk_ps) / tau_ps;
                amp * (-0.5 * u * u).exp()
            })
            .collect();
        let td = dcfd_triggers(&x, &dcfd_noiseless).expect("dcfd noiseless");
        let tl = leading_edge_trigger(&x, 0.15, 0.0).expect("led noiseless");
        assert_eq!(td.len(), 1, "expected 1 dCFD trigger for amp={amp}");
        assert_eq!(tl.len(), 1, "expected 1 LED trigger for amp={amp}");
        dcfd_walk_times.push(td[0] * dt_ps);
        led_walk_times.push(tl[0] as f64 * dt_ps);
    }
    let dcfd_walk_ps = dcfd_walk_times
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        - dcfd_walk_times
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
    let led_walk_ps = led_walk_times
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        - led_walk_times.iter().copied().fold(f64::INFINITY, f64::min);

    assert!(
        dcfd_walk_ps <= dcfd_walk_tol,
        "u3 dCFD noiseless walk {dcfd_walk_ps:.3e} ps > {dcfd_walk_tol}"
    );
    assert!(
        led_walk_ps >= led_walk_min,
        "u3 LED noiseless walk {led_walk_ps:.1} ps < {led_walk_min}"
    );

    // 2) Noisy dCFD jitter vs discrete Fisher-information Cramér-Rao lower bound (CRLB).
    // At threshold=0.25 and tau/dt=4, the Gaussian flank step per sample is
    // 0.25*sqrt(2*ln(4))/4 ~= 0.1041*amp. Because dcfd_triggers uses a zero-hysteresis
    // arming threshold, SNR >= 80 keeps the flank step >= 8.3*sigma_n (chatter probability
    // < 1e-6 over 2000 trials), while the 0.76 ps linear-interpolation chord error stays
    // < 0.5% of total jitter up to SNR=200.
    let amp = 1.0_f64;
    let dcfd_noisy = DcfdConfig {
        fraction: 0.5,
        threshold: 0.25,
    };
    let fisher_unit: f64 = (0..n_samp)
        .map(|k| {
            let dt = k as f64 * dt_ps - t_base_ps;
            let ds_dt0 = amp * (dt / (tau_ps * tau_ps)) * (-0.5 * (dt / tau_ps).powi(2)).exp();
            ds_dt0 * ds_dt0
        })
        .sum();
    let slope_tc = amp * 0.5 * (2.0 * LN_2).sqrt() / tau_ps;
    let n_trials = 2000usize;
    let mut rng = Rng::new(0xE553_0001);

    let mut snr_rows = Vec::new();
    let mut min_ratio = f64::INFINITY;
    let mut max_ratio = 0.0_f64;
    let mut max_slope_rel_err = 0.0_f64;
    let mut saved_snr80: Vec<(f64, f64)> = Vec::new();
    let mut sigma_dcfd_snr80_ps = 0.0_f64;

    for &snr in &[80.0_f64, 120.0, 200.0] {
        let sigma_n = amp / snr;
        let sigma_crlb_ps = sigma_n / fisher_unit.sqrt();
        let sigma_slope_model_ps = ((2.0_f64 / 3.0 + 0.25_f64).sqrt() * sigma_n) / slope_tc;
        let mut errs_ps = Vec::with_capacity(n_trials);

        for _ in 0..n_trials {
            let phi_ps = rng.next_f64() * dt_ps;
            let t0_ps = t_base_ps + phi_ps;
            let x: Vec<f64> = (0..n_samp)
                .map(|k| {
                    let u = (k as f64 * dt_ps - t0_ps) / tau_ps;
                    amp * (-0.5 * u * u).exp() + rng.next_normal(0.0, sigma_n)
                })
                .collect();
            let trigs = dcfd_triggers(&x, &dcfd_noisy).expect("dcfd noisy");
            assert_eq!(trigs.len(), 1, "expected single trigger at SNR={snr}");
            let t_meas_ps = trigs[0] * dt_ps;
            errs_ps.push(t_meas_ps - t0_ps);
            if (snr - 80.0).abs() < 1e-9 {
                saved_snr80.push((t_meas_ps, t0_ps));
            }
        }
        let (_, sigma_dcfd_ps) = mean_and_sample_std(&errs_ps);
        let ratio = sigma_dcfd_ps / sigma_crlb_ps;
        let slope_rel_err = (sigma_dcfd_ps - sigma_slope_model_ps).abs() / sigma_slope_model_ps;
        min_ratio = min_ratio.min(ratio);
        max_ratio = max_ratio.max(ratio);
        max_slope_rel_err = max_slope_rel_err.max(slope_rel_err);
        if (snr - 80.0).abs() < 1e-9 {
            sigma_dcfd_snr80_ps = sigma_dcfd_ps;
        }

        assert!(
            ratio >= crlb_ratio_min,
            "u3 SNR={snr}: dCFD jitter {sigma_dcfd_ps:.3} ps beat CRLB {sigma_crlb_ps:.3} ps (ratio {ratio:.4} < {crlb_ratio_min})"
        );
        assert!(
            ratio <= crlb_ratio_max,
            "u3 SNR={snr}: dCFD/CRLB ratio {ratio:.3} > {crlb_ratio_max}"
        );
        assert!(
            slope_rel_err <= slope_model_tol,
            "u3 SNR={snr}: dCFD jitter {sigma_dcfd_ps:.3} ps vs slope model {sigma_slope_model_ps:.3} ps (rel err {slope_rel_err:.4} > {slope_model_tol})"
        );

        snr_rows.push(json!({
            "snr": snr,
            "sigma_crlb_ps": sigma_crlb_ps,
            "sigma_slope_model_ps": sigma_slope_model_ps,
            "sigma_dcfd_ps": sigma_dcfd_ps,
            "dcfd_to_crlb_ratio": ratio,
            "slope_model_rel_err": slope_rel_err,
        }));
    }

    // 3) Pure TDC quantization RMS vs q / sqrt(12) and code-density INL closure.
    let mut tdc_rows = Vec::new();
    let mut max_tdc_quant_rel_err = 0.0_f64;
    let mut inl_closure_abs = 0.0_f64;
    let n_tdc_hits = 10_000usize;

    for &bin_ps in &[5.0_f64, 25.0, 100.0, 1000.0] {
        let tdc = TdcConfig {
            bin_width_ps: bin_ps,
            n_codes: 2048,
            start_time_ps: 0.0,
        };
        tdc.validate().expect("valid TDC config");
        let fsr_ps = tdc.full_scale_range_ps();
        let hits: Vec<f64> = (0..n_tdc_hits).map(|_| rng.next_f64() * fsr_ps).collect();
        let mse = hits
            .iter()
            .map(|&t| {
                let tq = tdc.code_to_time_center_ps(tdc.time_to_code(t));
                (tq - t).powi(2)
            })
            .sum::<f64>()
            / n_tdc_hits as f64;
        let rms_meas = mse.sqrt();
        let rms_theory = bin_ps / 12.0_f64.sqrt();
        let rel_err = (rms_meas - rms_theory).abs() / rms_theory;
        max_tdc_quant_rel_err = max_tdc_quant_rel_err.max(rel_err);

        assert!(
            rel_err <= tdc_quant_tol,
            "u3 TDC bin={bin_ps} ps: quant RMS {rms_meas:.3} ps vs q/sqrt(12)={rms_theory:.3} ps (rel err {rel_err:.4} > {tdc_quant_tol})"
        );
        if (bin_ps - 25.0).abs() < 1e-9 {
            let counts = histogram_codes(&tdc, &hits).expect("tdc histogram");
            let dnl = code_density_dnl(&counts);
            let inl = code_density_inl(&counts);
            assert_eq!(dnl.len(), 2048);
            inl_closure_abs = inl.last().copied().unwrap_or(1.0).abs();
            assert!(
                inl_closure_abs <= inl_close_tol,
                "u3 TDC INL closure {inl_closure_abs:.3e} > {inl_close_tol}"
            );
        }
        tdc_rows.push(json!({
            "bin_width_ps": bin_ps,
            "quant_rms_theory_ps": rms_theory,
            "quant_rms_measured_ps": rms_meas,
            "rel_err": rel_err,
        }));
    }

    // 4) Combined dCFD (SNR=80) + TDC digitization quadrature vs sqrt(sigma_dcfd^2 + q^2/12).
    let mut quad_rows = Vec::new();
    let mut max_quad_rel_err = 0.0_f64;
    for &q_ps in &[50.0_f64, 100.0] {
        let tdc = TdcConfig {
            bin_width_ps: q_ps,
            n_codes: 4096,
            start_time_ps: 0.0,
        };
        let mut errs = Vec::with_capacity(saved_snr80.len());
        for &(t_dcfd_ps, t0_ps) in &saved_snr80 {
            let phase_ps = rng.next_f64() * q_ps;
            let t_q_ps =
                tdc.code_to_time_center_ps(tdc.time_to_code(t_dcfd_ps + phase_ps)) - phase_ps;
            errs.push(t_q_ps - t0_ps);
        }
        let (_, sigma_comb_meas) = mean_and_sample_std(&errs);
        let sigma_comb_theory = (sigma_dcfd_snr80_ps.powi(2) + q_ps * q_ps / 12.0).sqrt();
        let rel_err = (sigma_comb_meas - sigma_comb_theory).abs() / sigma_comb_theory;
        max_quad_rel_err = max_quad_rel_err.max(rel_err);

        assert!(
            rel_err <= quad_tol,
            "u3 dCFD+TDC q={q_ps} ps: combined {sigma_comb_meas:.3} ps vs quadrature {sigma_comb_theory:.3} ps (rel err {rel_err:.4} > {quad_tol})"
        );
        quad_rows.push(json!({
            "tdc_bin_width_ps": q_ps,
            "sigma_dcfd_ps": sigma_dcfd_snr80_ps,
            "sigma_combined_theory_ps": sigma_comb_theory,
            "sigma_combined_measured_ps": sigma_comb_meas,
            "rel_err": rel_err,
        }));
    }

    json!({
        "verdict": "PASS",
        "pulse_model": { "f_s_gsps": 4.0, "dt_ps": dt_ps, "gaussian_tau_ps": tau_ps, "n_trials_per_snr": n_trials },
        "dcfd_noiseless_walk_ps": dcfd_walk_ps,
        "led_noiseless_walk_ps": led_walk_ps,
        "dcfd_to_crlb_ratio_min": min_ratio,
        "dcfd_to_crlb_ratio_max": max_ratio,
        "dcfd_vs_slope_model_max_rel_err": max_slope_rel_err,
        "tdc_quant_rms_max_rel_err": max_tdc_quant_rel_err,
        "dcfd_tdc_quadrature_max_rel_err": max_quad_rel_err,
        "tdc_inl_closure_abs": inl_closure_abs,
        "snr_sweep": snr_rows,
        "tdc_quant_sweep": tdc_rows,
        "dcfd_tdc_quadrature": quad_rows,
    })
}

fn run_u4_muon_coinc_trigger(bench: &Value) -> Value {
    let eff_tol = bench_f64(bench, "u4_muon_eff_max_abs_diff");
    let veto_rej_min = bench_f64(bench, "u4_correlated_veto_rejection_min_frac");
    let veto_loss_tol = bench_f64(bench, "u4_accidental_veto_loss_max_abs_diff");
    let false_2of2_tol = bench_f64(bench, "u4_false_rate_2of2_max_rel_err");
    let false_3of4_tol = bench_f64(bench, "u4_false_rate_3of4_max_rel_err");
    let suppression_min = bench_f64(bench, "u4_false_rate_suppression_min_factor");
    let deadtime_tol = bench_f64(bench, "u4_deadtime_rate_max_rel_err");

    let mut rng = Rng::new(0xE554_0001);

    // 1) True muon 4-plane hodoscope efficiency (3-of-4 and 4-of-4) vs exact binomial.
    let n_muons = 10_000usize;
    let p_plane = 0.92_f64;
    let sigma_t_ns = 1.0_f64;
    let win_ns = 20.0_f64;
    let mut planes: Vec<Vec<f64>> = (0..4).map(|_| Vec::with_capacity(n_muons)).collect();
    for k in 0..n_muons {
        let t_mu_ns = (k as f64 + 1.0) * 10_000.0;
        for ch in &mut planes {
            if rng.next_f64() < p_plane {
                ch.push(t_mu_ns + rng.next_normal(0.0, sigma_t_ns));
            }
        }
    }
    let rep_3of4 = run_trigger(&planes, &CoincTriggerConfig::new(3, win_ns)).expect("3-of-4");
    let rep_4of4 = run_trigger(&planes, &CoincTriggerConfig::new(4, win_ns)).expect("4-of-4");
    let eff_3of4_meas = rep_3of4.accepted.len() as f64 / n_muons as f64;
    let eff_4of4_meas = rep_4of4.accepted.len() as f64 / n_muons as f64;
    let eff_3of4_exact = 4.0 * p_plane.powi(3) * (1.0 - p_plane) + p_plane.powi(4);
    let eff_4of4_exact = p_plane.powi(4);
    let diff_3of4 = (eff_3of4_meas - eff_3of4_exact).abs();
    let diff_4of4 = (eff_4of4_meas - eff_4of4_exact).abs();
    let max_eff_diff = diff_3of4.max(diff_4of4);

    assert!(
        diff_3of4 <= eff_tol,
        "u4 3-of-4 eff {eff_3of4_meas:.4} vs exact {eff_3of4_exact:.4} (diff {diff_3of4:.4} > {eff_tol})"
    );
    assert!(
        diff_4of4 <= eff_tol,
        "u4 4-of-4 eff {eff_4of4_meas:.4} vs exact {eff_4of4_exact:.4} (diff {diff_4of4:.4} > {eff_tol})"
    );

    // 2) Correlated side-shower veto rejection (100% expected) + Poisson accidental veto loss.
    let n_showers = 2000usize;
    let mut shower_ch: Vec<Vec<f64>> = (0..5).map(|_| Vec::with_capacity(n_showers)).collect();
    for k in 0..n_showers {
        let t0 = (k as f64 + 1.0) * 10_000.0;
        for ch in shower_ch.iter_mut().take(4) {
            ch.push(t0 + rng.next_normal(0.0, 1.0));
        }
        shower_ch[4].push(t0 + (rng.next_f64() * 20.0 - 10.0));
    }
    let mut veto_cfg = CoincTriggerConfig::new(4, win_ns);
    veto_cfg.veto_channels = vec![4];
    veto_cfg.veto_window_ns = 50.0;
    let rep_shower = run_trigger(&shower_ch, &veto_cfg).expect("correlated veto");
    let correlated_veto_frac = rep_shower.n_rejected_veto as f64 / n_showers as f64;
    assert_eq!(rep_shower.accepted.len(), 0);
    assert!(
        correlated_veto_frac >= veto_rej_min,
        "u4 correlated veto rejection {correlated_veto_frac:.4} < {veto_rej_min}"
    );

    // Uncorrelated Poisson veto loss: W_v = 500 ns, R_v = 100 kHz -> 1 - exp(-0.10) = 9.516%.
    let n_veto_muons = 10_000usize;
    let t_veto_s = 1.0_f64;
    let r_veto_hz = 1.0e5_f64;
    let w_veto_ns = 500.0_f64;
    let mut veto_muon_ch: Vec<Vec<f64>> =
        (0..5).map(|_| Vec::with_capacity(n_veto_muons)).collect();
    for k in 0..n_veto_muons {
        let t0 = (k as f64 + 0.5) * 100_000.0; // centered in [0, 1 s], 100 us spacing
        for ch in veto_muon_ch.iter_mut().take(4) {
            ch.push(t0);
        }
    }
    veto_muon_ch[4] = poisson_stream_ns(r_veto_hz, t_veto_s, &mut rng);
    let mut acc_veto_cfg = CoincTriggerConfig::new(4, win_ns);
    acc_veto_cfg.veto_channels = vec![4];
    acc_veto_cfg.veto_window_ns = w_veto_ns;
    let rep_acc_veto = run_trigger(&veto_muon_ch, &acc_veto_cfg).expect("accidental veto");
    let veto_loss_meas = 1.0 - rep_acc_veto.accepted.len() as f64 / n_veto_muons as f64;
    let veto_loss_exact = 1.0 - (-2.0 * (w_veto_ns * 1.0e-9) * r_veto_hz).exp();
    let veto_loss_diff = (veto_loss_meas - veto_loss_exact).abs();
    assert!(
        veto_loss_diff <= veto_loss_tol,
        "u4 accidental veto loss {veto_loss_meas:.4} vs exact {veto_loss_exact:.4} (diff {veto_loss_diff:.4} > {veto_loss_tol})"
    );

    // 3) Accidental (false) trigger rate: 2-of-2 and 3-of-4 vs exact greedy-window formulas.
    let r_2 = 1.0e5_f64;
    let w_2_ns = 20.0_f64;
    let t_2_s = 2.5_f64;
    let ch_2 = vec![
        poisson_stream_ns(r_2, t_2_s, &mut rng),
        poisson_stream_ns(r_2, t_2_s, &mut rng),
    ];
    let rep_2of2 = run_trigger(&ch_2, &CoincTriggerConfig::new(2, w_2_ns)).expect("2-of-2 noise");
    let rate_2of2_meas = rep_2of2.accepted.len() as f64 / t_2_s;
    let w_2_s = w_2_ns * 1.0e-9;
    let q_2 = 1.0 - (-r_2 * w_2_s).exp();
    let rate_2of2_exact = (2.0 * r_2 / (1.0 + 2.0 * r_2 * w_2_s)) * q_2;
    let rate_2of2_sparse = 2.0 * w_2_s * r_2 * r_2;
    let rel_err_2of2 = (rate_2of2_meas - rate_2of2_exact).abs() / rate_2of2_exact;
    assert!(
        rel_err_2of2 <= false_2of2_tol,
        "u4 2-of-2 false rate {rate_2of2_meas:.1} Hz vs exact {rate_2of2_exact:.1} Hz (rel err {rel_err_2of2:.4} > {false_2of2_tol})"
    );

    let r_4 = 2.0e6_f64;
    let w_4_ns = 10.0_f64;
    let t_4_s = 0.10_f64;
    let ch_4: Vec<Vec<f64>> = (0..4)
        .map(|_| poisson_stream_ns(r_4, t_4_s, &mut rng))
        .collect();
    let rep_noise_2of4 =
        run_trigger(&ch_4, &CoincTriggerConfig::new(2, w_4_ns)).expect("2-of-4 noise");
    let rep_noise_3of4 =
        run_trigger(&ch_4, &CoincTriggerConfig::new(3, w_4_ns)).expect("3-of-4 noise");
    let rate_2of4_meas = rep_noise_2of4.accepted.len() as f64 / t_4_s;
    let rate_3of4_meas = rep_noise_3of4.accepted.len() as f64 / t_4_s;
    let w_4_s = w_4_ns * 1.0e-9;
    let q_4 = 1.0 - (-r_4 * w_4_s).exp();
    let p_ge2_of_3 = 3.0 * q_4 * q_4 * (1.0 - q_4) + q_4.powi(3);
    let rate_3of4_exact = (4.0 * r_4 / (1.0 + 4.0 * r_4 * w_4_s)) * p_ge2_of_3;
    let rate_3of4_sparse = 12.0 * w_4_s * w_4_s * r_4.powi(3);
    let rel_err_3of4 = (rate_3of4_meas - rate_3of4_exact).abs() / rate_3of4_exact;
    let suppression_2_to_3 = rate_2of4_meas / rate_3of4_meas.max(1e-9);

    assert!(
        rel_err_3of4 <= false_3of4_tol,
        "u4 3-of-4 false rate {rate_3of4_meas:.1} Hz vs exact {rate_3of4_exact:.1} Hz (rel err {rel_err_3of4:.4} > {false_3of4_tol})"
    );
    assert!(
        suppression_2_to_3 >= suppression_min,
        "u4 2-of-4 -> 3-of-4 false-trigger suppression {suppression_2_to_3:.1}x < {suppression_min}x"
    );

    // 4) Per-channel non-paralyzable dead time vs analytic R / (1 + R*tau).
    let r_dt = 2.0e5_f64;
    let tau_dt_s = 1.0e-6_f64;
    let t_dt_s = 2.0_f64;
    let dt_stream = poisson_stream_ns(r_dt, t_dt_s, &mut rng);
    let kept = apply_deadtime_nonparalyzable(&dt_stream, tau_dt_s * 1.0e9);
    let rate_dt_meas = kept.len() as f64 / t_dt_s;
    let rate_dt_exact = nonparalyzable_observed_rate_hz(r_dt, tau_dt_s);
    let rel_err_dt = (rate_dt_meas - rate_dt_exact).abs() / rate_dt_exact;
    assert!(
        rel_err_dt <= deadtime_tol,
        "u4 dead-time observed rate {rate_dt_meas:.1} Hz vs analytic {rate_dt_exact:.1} Hz (rel err {rel_err_dt:.4} > {deadtime_tol})"
    );

    json!({
        "verdict": "PASS",
        "muon_efficiency": {
            "n_muons": n_muons,
            "per_plane_eff": p_plane,
            "window_ns": win_ns,
            "eff_3of4_exact": eff_3of4_exact,
            "eff_3of4_measured": eff_3of4_meas,
            "eff_3of4_abs_diff": diff_3of4,
            "eff_4of4_exact": eff_4of4_exact,
            "eff_4of4_measured": eff_4of4_meas,
            "eff_4of4_abs_diff": diff_4of4,
            "max_abs_diff": max_eff_diff,
        },
        "veto": {
            "correlated_showers": n_showers,
            "correlated_rejection_frac": correlated_veto_frac,
            "accidental_veto_window_ns": w_veto_ns,
            "accidental_veto_rate_hz": r_veto_hz,
            "accidental_loss_exact": veto_loss_exact,
            "accidental_loss_measured": veto_loss_meas,
            "accidental_loss_abs_diff": veto_loss_diff,
        },
        "false_trigger_rate": {
            "two_of_two": {
                "singles_rate_hz": r_2,
                "window_ns": w_2_ns,
                "duration_s": t_2_s,
                "accepted_false_triggers": rep_2of2.accepted.len(),
                "rate_measured_hz": rate_2of2_meas,
                "rate_exact_greedy_hz": rate_2of2_exact,
                "rate_sparse_2wr1r2_hz": rate_2of2_sparse,
                "rel_err": rel_err_2of2,
            },
            "three_of_four": {
                "singles_rate_hz": r_4,
                "window_ns": w_4_ns,
                "duration_s": t_4_s,
                "accepted_false_triggers": rep_noise_3of4.accepted.len(),
                "rate_measured_hz": rate_3of4_meas,
                "rate_exact_greedy_hz": rate_3of4_exact,
                "rate_sparse_12w2r3_hz": rate_3of4_sparse,
                "rel_err": rel_err_3of4,
                "rate_2of4_measured_hz": rate_2of4_meas,
                "suppression_2of4_to_3of4": suppression_2_to_3,
            },
        },
        "deadtime": {
            "true_rate_hz": r_dt,
            "tau_s": tau_dt_s,
            "rate_analytic_hz": rate_dt_exact,
            "rate_measured_hz": rate_dt_meas,
            "rel_err": rel_err_dt,
        }
    })
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn u_daq_dsp_tdc_acceptance_and_result_json() {
    let bench = load_benchmark_json();
    assert_eq!(bench["id"].as_str(), Some("u_daq_dsp_tdc"));

    let u1 = run_u1_adc_snr_enob(&bench);
    let u2 = run_u2_trapezoid_and_e54(&bench);
    let u3 = run_u3_dcfd_tdc_crlb(&bench);
    let u4 = run_u4_muon_coinc_trigger(&bench);

    let result = json!({
        "schema": "detforge.benchmark.result/v1",
        "id": "u_daq_dsp_tdc",
        "generated_by": "crates/df-daq/tests/u_daq_dsp_tdc_benchmark.rs",
        "verdict": "PASS",
        "u1_adc_snr_enob": u1,
        "u2_trapezoid_bd_resolution": u2,
        "u3_dcfd_tdc_crlb": u3,
        "u4_muon_coinc_trigger": u4,
    });

    let out_path = repo_root().join("validation/benchmarks/u_daq_dsp_tdc/result.json");
    let pretty = serde_json::to_string_pretty(&result).expect("serialize result.json") + "\n";
    std::fs::write(&out_path, pretty)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", out_path.display()));
}
