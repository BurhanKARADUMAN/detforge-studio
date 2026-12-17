//! Deterministic unit tests for the `df-daq::dsp` digital trigger / filter chain.

use super::*;

/// Self-similar pulse shape used for trigger tests: smooth quadratic rise over
/// `n_rise` samples, then exponential decay with time constant `tau` samples.
fn pulse(n: usize, amplitude: f64, n_rise: usize, tau: f64) -> Vec<f64> {
    (0..n)
        .map(|k| {
            let kf = k as f64;
            let nr = n_rise.max(1) as f64;
            let rise = (kf / nr).min(1.0);
            let decay = (-((kf - nr).max(0.0)) / tau).exp();
            amplitude * rise * rise * decay
        })
        .collect()
}

#[test]
fn trapezoid_unit_dc_gain_step_settles_at_step_height() {
    let cfg = TrapezoidConfig::new(8, 16, 8);
    let x = vec![1.0f64; 256];
    let y = trapezoid_filter_f64(&x, &cfg).unwrap();
    // After the filter window is fully inside the step, output == step height.
    let start = cfg.length(); // first fully-covered output sample
    for &v in &y[start..] {
        assert!((v - 1.0).abs() < 1e-9, "step response {}", v);
    }
}

#[test]
fn trapezoid_fixed_point_weights_sum_exactly_and_are_bit_exact() {
    let cfg = TrapezoidConfig::new(8, 16, 8);
    for frac in [0u32, 8, 20, 40] {
        let w = cfg.weights_fixed(frac).unwrap();
        let scale = 1i64 << frac.min(FRAC_BITS_MAX);
        assert_eq!(w.iter().sum::<i64>(), scale, "frac {}", frac);
    }
    // Constant input c: flat-top readout is exactly c * 2^frac (integer math).
    let c = 1234i32;
    let frac = 20;
    let x = vec![c; 512];
    let y1 = trapezoid_filter_fixed(&x, &cfg, frac).unwrap();
    let y2 = trapezoid_filter_fixed(&x, &cfg, frac).unwrap();
    assert_eq!(y1, y2, "fixed-point must be bit-exact deterministic");
    let flat = trapezoid_flat_top_fixed(&y1, &cfg);
    assert_eq!(flat, (c as i64) << frac);
}

#[test]
fn trapezoid_fixed_matches_float_within_quantization_bound() {
    let cfg = TrapezoidConfig::new(10, 12, 6);
    let frac = 24;
    let x: Vec<i32> = pulse(512, 1000.0, 20, 40.0)
        .iter()
        .map(|&v| v.round() as i32)
        .collect();
    let xf: Vec<f64> = x.iter().map(|&v| v as f64).collect();
    let yf = trapezoid_filter_f64(&xf, &cfg).unwrap();
    let yx = trapezoid_filter_fixed(&x, &cfg, frac).unwrap();
    let scale = (1i64 << frac) as f64;
    // Weight quantization error <= 0.5 LSB per tap => bounded deviation.
    let bound = (cfg.length() as f64) * 0.5 * scale + 1.0;
    for (a, b) in yf.iter().zip(yx.iter()) {
        let bf = *b as f64;
        assert!((a * scale - bf).abs() <= bound, "float {} fixed {}", a, b);
    }
}

#[test]
fn trapezoid_energy_flat_top_equals_charge_for_plateau() {
    // Rectangular charge plateau of height A at the record start, longer than
    // the filter window: the flat-top readout equals the plateau height.
    let cfg = TrapezoidConfig::new(8, 24, 8);
    let a = 2.5;
    let mut x = vec![0.0f64; 200];
    for v in x.iter_mut().take(80) {
        *v = a;
    }
    let y = trapezoid_filter_f64(&x, &cfg).unwrap();
    let flat = trapezoid_flat_top(&y, &cfg);
    assert!((flat - a).abs() < 1e-9, "flat-top {}", flat);
    // Fixed-point readout in Q units: exactly c * 2^frac for a constant input.
    let xi: Vec<i32> = x.iter().map(|&v| (v * 1000.0).round() as i32).collect();
    let yx = trapezoid_filter_fixed(&xi, &cfg, 20).unwrap();
    let flatx = trapezoid_flat_top_fixed(&yx, &cfg);
    let expect = ((a * 1000.0).round() as i64) << 20;
    assert!(
        (flatx - expect).abs() <= cfg.length() as i64,
        "{} vs {}",
        flatx,
        expect
    );
}

#[test]
fn dcfd_is_time_walk_free_across_amplitudes() {
    let cfg = DcfdConfig {
        fraction: 0.5,
        threshold: 0.0,
    };
    let base = pulse(400, 1.0, 12, 60.0);
    let mut times: Vec<Vec<f64>> = Vec::new();
    for amp in [0.5f64, 1.0, 2.0, 8.0] {
        let x: Vec<f64> = base.iter().map(|&v| v * amp).collect();
        let t = dcfd_triggers(&x, &cfg).unwrap();
        assert_eq!(t.len(), 1, "one event for amp {}", amp);
        times.push(t);
    }
    for t in &times[1..] {
        assert!(
            (t[0] - times[0][0]).abs() < 1e-9,
            "time walk: {} vs {}",
            t[0],
            times[0][0]
        );
    }
    // Leading-edge at fixed threshold *does* walk with amplitude.
    let x_small: Vec<f64> = base.iter().map(|&v| v * 1.0).collect();
    let x_big: Vec<f64> = base.iter().map(|&v| v * 8.0).collect();
    let t_small = leading_edge_trigger(&x_small, 0.4, 0.0).unwrap();
    let t_big = leading_edge_trigger(&x_big, 0.4, 0.0).unwrap();
    assert_eq!(t_small.len(), 1);
    assert_eq!(t_big.len(), 1);
    assert_ne!(t_small[0], t_big[0], "leading edge must show time walk");
}

#[test]
fn dcfd_rejects_invalid_fraction_and_threshold() {
    let cfg = DcfdConfig {
        fraction: 0.0,
        threshold: 0.0,
    };
    assert!(dcfd_triggers(&[1.0, 2.0], &cfg).is_err());
    let cfg = DcfdConfig {
        fraction: 1.0,
        threshold: 0.0,
    };
    assert!(dcfd_triggers(&[1.0, 2.0], &cfg).is_err());
    let cfg = DcfdConfig {
        fraction: 0.5,
        threshold: -1.0,
    };
    assert!(dcfd_triggers(&[1.0, 2.0], &cfg).is_err());
    assert!(dcfd_triggers(&[], &DcfdConfig::default())
        .unwrap()
        .is_empty());
}

#[test]
fn leading_edge_hysteresis_prevents_chatter() {
    // Signal oscillating around the threshold: without hysteresis every wiggle
    // fires; with hysteresis the re-arm requires a full dip below threshold.
    let mut x = Vec::new();
    for k in 0..200 {
        let wiggle = 0.05 * ((k as f64 * 0.7).sin());
        x.push(1.0 + wiggle); // permanently above threshold=1.0
    }
    let no_hyst = leading_edge_trigger(&x, 1.0, 0.0).unwrap();
    let with_hyst = leading_edge_trigger(&x, 1.0, 0.5).unwrap();
    // Signal oscillates around the threshold: every negative wiggle re-fires
    // without hysteresis; with hysteresis 0.5 the signal never dips below
    // threshold - hysteresis, so exactly one fire.
    assert!(
        no_hyst.len() > with_hyst.len(),
        "hysteresis must reduce fires"
    );
    assert_eq!(with_hyst.len(), 1);
    // Chatter case: alternate above/below threshold by tiny amounts.
    let chatter: Vec<f64> = (0..100)
        .map(|k| if k % 2 == 0 { 1.1 } else { 0.9 })
        .collect();
    let n_no_hyst = leading_edge_trigger(&chatter, 1.0, 0.0).unwrap().len();
    let n_hyst = leading_edge_trigger(&chatter, 1.0, 0.5).unwrap().len();
    assert!(n_no_hyst > n_hyst, "hysteresis must reduce chatter");
    assert_eq!(n_hyst, 1);
}

#[test]
fn cr_rc_n_blocks_dc_and_cascade_delays() {
    let f_s = 100.0e6;
    let tau = 100e-9;
    let x = vec![1.0f64; 4096];
    for n in [1usize, 2, 4] {
        let y = cr_rc_n(&x, n, tau, f_s).unwrap();
        // CR stage blocks DC: the step response decays back to zero.
        let last = *y.last().unwrap();
        assert!(last.abs() < 1e-6, "DC blocked n={}: {}", n, last);
        // Unimodal: peaks once, then monotonically decays.
        let peak = y
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        assert!(
            y[peak..].windows(2).all(|w| w[0] >= w[1]),
            "tail must decay n={}",
            n
        );
    }
    // Impulse-response peak (from the step derivative) moves later with more stages.
    let imp = vec![0.0f64; 64];
    let imp = {
        let mut v = imp.clone();
        v[0] = 1.0;
        v
    };
    let h1 = cr_rc_n(&imp, 1, tau, f_s).unwrap();
    let h4 = cr_rc_n(&imp, 4, tau, f_s).unwrap();
    let peak = |h: &[f64]| {
        h.iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap()
    };
    assert!(peak(&h4) > peak(&h1), "cascade must delay the response");
    // Invalid configs are rejected, not panicked.
    assert!(cr_rc_n(&imp, 0, tau, f_s).is_err());
    assert!(cr_rc_n(&imp, 1, 0.0, f_s).is_err());
    assert!(cr_rc_n(&imp, 1, tau, 0.0).is_err());
    assert!(cr_rc_n(&[], 2, tau, f_s).unwrap().is_empty());
}

#[test]
fn moving_average_matches_naive_and_identity_window() {
    let x: Vec<f64> = (0..256).map(|k| ((k * 37) % 251) as f64 - 125.0).collect();
    let w = 7;
    let fast = moving_average(&x, w).unwrap();
    for (n, &v) in fast.iter().enumerate() {
        let lo = n.saturating_sub(w - 1);
        let expect = x[lo..=n].iter().sum::<f64>() / (n - lo + 1) as f64;
        assert!((v - expect).abs() < 1e-12, "n={}", n);
    }
    let ident = moving_average(&x, 1).unwrap();
    assert_eq!(ident, x, "window=1 is the identity");
    assert!(moving_average(&[], 4).unwrap().is_empty());
    assert!(moving_average(&x, 0).is_err());
}

#[test]
fn blr_removes_baseline_drift_and_preserves_pulses() {
    let f_s = 100.0e6;
    let tau = 2e-6; // 200 samples at 100 MSPS
                    // Drifting baseline ramp + periodic exponential pulses.
    let mut x = Vec::new();
    for k in 0..2000 {
        let baseline = 0.001 * k as f64; // 0 .. 2 V ramp
        let in_pulse = (k % 200) < 30;
        let v = if in_pulse {
            baseline + 1.0 * (-((k % 200) as f64 / 10.0)).exp()
        } else {
            baseline
        };
        x.push(v);
    }
    let y = baseline_restore(&x, tau, f_s).unwrap();
    // An exponential tracker converts a linear ramp into a constant offset of
    // slope * tau_samples (the drift is removed up to a constant, not to zero).
    // tau_samples = tau * f_s = 200, slope = 0.001 V/sample => residual ~0.2 V.
    let quiet: Vec<f64> = y[500..600].to_vec();
    let mean = quiet.iter().sum::<f64>() / quiet.len() as f64;
    let spread = quiet.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
        - quiet.iter().cloned().fold(f64::INFINITY, f64::min);
    assert!((mean - 0.2).abs() < 0.1, "BLR ramp residual mean {}", mean);
    assert!(
        spread < 0.05,
        "BLR residual must be constant after settling"
    );
    // Pulse height preserved within a few percent (tau >> pulse width).
    let mut peaks = Vec::new();
    for base in [600usize, 800, 1000, 1200, 1400, 1600] {
        let seg = &y[base..base + 40];
        peaks.push(seg.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    }
    let pmin = peaks.iter().cloned().fold(f64::INFINITY, f64::min);
    let pmax = peaks.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        (pmax - pmin).abs() < 0.1 * pmax,
        "pulse heights must stabilize: {:?}",
        peaks
    );
    assert!(pmax > 0.8 && pmax < 1.2, "pulse height {}", pmax);
    assert!(baseline_restore(&x, 0.0, f_s).is_err());
    assert!(baseline_restore(&[], 1e-6, f_s).unwrap().is_empty());
}

#[test]
fn pur_enforces_dead_time_gate() {
    let events = vec![0usize, 5, 50, 55, 60, 100, 120, 200, 201];
    let accepted = pileup_reject(&events, 20);
    // 0 accepts; 5 piles on 0; 50 accepts; 55/60 pile on 50; 100 accepts;
    // 120 is exactly at the gap (>= 100 + 20) so it accepts; 200 accepts;
    // 201 piles on 200.
    assert_eq!(accepted, vec![0, 50, 100, 120, 200]);
    // Every accepted pair respects the gap.
    for w in accepted.windows(2) {
        assert!(w[1] >= w[0] + 20);
    }
    assert!(pileup_reject(&[], 10).is_empty());
    assert_eq!(pileup_reject(&[7], 0), vec![7]);
}

#[test]
fn psd_fast_slow_ratio_is_monotone_in_pulse_decay() {
    let fast = TrapezoidConfig::new(4, 4, 4);
    let slow = TrapezoidConfig::new(64, 64, 64);
    let mut ratios = Vec::new();
    for tau in [5.0f64, 10.0, 20.0, 80.0] {
        let x = pulse(1024, 1.0, 1, tau);
        let r = psd_fast_slow(&x, &fast, &slow).unwrap();
        ratios.push(r);
    }
    for w in ratios.windows(2) {
        assert!(
            w[1] < w[0],
            "PSD ratio must fall with slower pulses: {:?}",
            ratios
        );
    }
    assert!(ratios[0] > ratios[3]);
    // Degenerate slow shaper input (all-zero trace) yields 0, not NaN/panic.
    let r = psd_fast_slow(&[0.0; 64], &fast, &slow).unwrap();
    assert_eq!(r, 0.0);
}

#[test]
fn trapezoid_config_validation_bounds() {
    assert!(TrapezoidConfig::new(0, 4, 4).validate().is_err());
    assert!(TrapezoidConfig::new(4, 0, 0).validate().is_err());
    assert!(TrapezoidConfig::new(4, 0, 4).validate().is_ok());
    assert!(trapezoid_filter_f64(&[1.0], &TrapezoidConfig::new(0, 1, 1)).is_err());
    assert!(trapezoid_filter_fixed(&[1], &TrapezoidConfig::new(0, 1, 1), 8).is_err());
    // Non-finite samples are treated as 0, never panic.
    let cfg = TrapezoidConfig::new(4, 4, 4);
    let y = trapezoid_filter_f64(&[f64::NAN, f64::INFINITY, 1.0, -1.0], &cfg).unwrap();
    assert_eq!(y.len(), 4);
    assert!(y.iter().all(|v| v.is_finite()));
    assert!(trapezoid_flat_top(&[], &cfg) == 0.0);
}
