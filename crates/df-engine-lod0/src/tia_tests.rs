//! Benchmark q1/q2 (validation/benchmarks/q_tia_daq_bridge): behavioral TIA vs the closed-form
//! response of a single-pole transimpedance to a bi-exponential current, and its Johnson noise.

use super::*;

/// v(t) / q [V/C] for i(t) = q/(tf - tr)(e^{-t/tf} - e^{-t/tr}) through Rf/(1 + s tau).
fn closed_form_v_per_c(t: f64, rf: f64, tr: f64, tf: f64, tau: f64) -> f64 {
    let lp = |a: f64| a / (a - tau) * ((-t / a).exp() - (-t / tau).exp());
    rf / (tf - tr) * (lp(tf) - lp(tr))
}

fn closed_form_peak(rf: f64, tr: f64, tf: f64, tau: f64) -> f64 {
    let f = |t: f64| closed_form_v_per_c(t, rf, tr, tf, tau);
    // coarse scan, then golden-section refinement
    let n: usize = 20_000;
    let tmax = 10.0 * tf;
    let k = (0..=n)
        .max_by(|&a, &b| f(tmax * a as f64 / n as f64).total_cmp(&f(tmax * b as f64 / n as f64)))
        .unwrap();
    let (mut a, mut b) = (
        tmax * (k.saturating_sub(1)) as f64 / n as f64,
        tmax * (k + 1) as f64 / n as f64,
    );
    let g = 0.5 * (5f64.sqrt() - 1.0);
    for _ in 0..200 {
        let c = b - g * (b - a);
        let d = a + g * (b - a);
        if f(c) > f(d) {
            b = d;
        } else {
            a = c;
        }
    }
    f(0.5 * (a + b))
}

fn sensor(n: usize, q_pc: f64, tr_ns: f64, tf_ns: f64) -> SensorArtifact {
    SensorArtifact {
        sensor_id: "bench-q".to_string(),
        effective_qe_or_pde: 1.0,
        operating_point: None,
        effective_gain: 1.0,
        tts_sigma_ns: 0.0,
        events: (0..n)
            .map(|i| SensorPulseEvent {
                event_id: i,
                n_optical_photons: 0,
                n_fired_or_pe: 0,
                total_charge_pc: q_pc,
                tau_rise_ns: tr_ns,
                tau_fall_ns: tf_ns,
            })
            .collect(),
    }
}

#[test]
fn behavioral_tia_matches_closed_form() {
    let rf = 1000.0;
    let mut fails: Vec<String> = Vec::new();
    let mut q1_msg = String::new();
    let mut q1_ok = true;
    for (tr, tf, bw) in [(1.0, 40.0, 150.0), (2.0, 50.0, 20.0), (0.5, 10.0, 300.0)] {
        // 4 K: noise negligible (the engine floors T at 4 K)
        let e = run_lod0_electronics(&sensor(1, 1.0, tr, tf), rf, bw, 4.0, 1e12, 1);
        let eng = e.peak_voltages_mv[0] * 1e-3 / 1e-12;
        let tau = 1.0 / (2.0 * PI * bw * 1e6);
        let exact = closed_form_peak(rf, tr * 1e-9, tf * 1e-9, tau);
        let d = eng / exact - 1.0;
        q1_ok &= d.abs() <= 0.01;
        q1_msg += &format!(
            "(tr {tr}, tf {tf} ns, BW {bw} MHz, tau {:.3} ns): engine {eng:.4e} vs {exact:.4e} V/C ({:+.2} %); ",
            tau * 1e9,
            100.0 * d
        );
    }
    eprintln!(
        "benchmark q: q1 {} {q1_msg}",
        if q1_ok { "PASS" } else { "FAIL" }
    );
    if !q1_ok {
        fails.push("q1".into());
    }

    // q2
    let (bw, t) = (150.0, 300.0);
    let e = run_lod0_electronics(&sensor(20_000, 1.0, 1.0, 40.0), rf, bw, t, 1e12, 7);
    let n = e.peak_voltages_mv.len() as f64;
    let m = e.peak_voltages_mv.iter().sum::<f64>() / n;
    let sd = (e
        .peak_voltages_mv
        .iter()
        .map(|v| (v - m).powi(2))
        .sum::<f64>()
        / (n - 1.0))
        .sqrt();
    let formula = (4.0 * K_BOLTZMANN * t * rf * 0.5 * PI * bw * 1e6).sqrt() * 1e3;
    let q2_ok = (sd / e.baseline_noise_rms_mv - 1.0).abs() <= 0.03
        && (e.baseline_noise_rms_mv / formula - 1.0).abs() <= 1e-6;
    eprintln!(
        "benchmark q: q2 {} peak spread {sd:.5e} mV vs reported rms {:.5e} mV (ratio {:.4}); formula sqrt(4kTR (π/2)BW) {formula:.5e} mV",
        if q2_ok { "PASS" } else { "FAIL" },
        e.baseline_noise_rms_mv,
        sd / e.baseline_noise_rms_mv
    );
    if !q2_ok {
        fails.push("q2".into());
    }
    assert!(fails.is_empty(), "benchmark q failures: {fails:?}");
}
