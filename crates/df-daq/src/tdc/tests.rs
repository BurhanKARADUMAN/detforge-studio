//! tests for the TDC core and the multi-channel M-of-N/veto trigger
//! engine. All tests are deterministic (fixed seeds); rate measurements use
//! analytic Poisson statistics with generous but non-vacuous tolerances.

use super::*;
use df_core::rng::Rng;

fn cfg(bin_ps: f64, n_codes: u64) -> TdcConfig {
    TdcConfig {
        bin_width_ps: bin_ps,
        n_codes,
        start_time_ps: 0.0,
    }
}

#[test]
fn tdc_bin_width_bounds_are_enforced() {
    // Bounds are inclusive: 5 ps and 1000 ps (1 ns) are legal LSBs.
    assert!(cfg(TDC_BIN_WIDTH_MIN_PS, 64).validate().is_ok());
    assert!(cfg(TDC_BIN_WIDTH_MAX_PS, 64).validate().is_ok());
    assert!(cfg(TDC_BIN_WIDTH_MIN_PS - 0.1, 64).validate().is_err());
    assert!(cfg(TDC_BIN_WIDTH_MAX_PS + 1.0, 64).validate().is_err());
    assert!(cfg(f64::NAN, 64).validate().is_err());
    assert!(cfg(f64::INFINITY, 64).validate().is_err());
    // Code-count bounds.
    assert!(cfg(50.0, TDC_CODES_MIN).validate().is_ok());
    assert!(cfg(50.0, TDC_CODES_MIN - 1).validate().is_err());
    assert!(cfg(50.0, TDC_CODES_MAX + 1).validate().is_err());
    // Full scale = bin * n_codes.
    assert!((cfg(50.0, 1024).full_scale_range_ps() - 51_200.0).abs() < 1e-9);
}

#[test]
fn time_to_code_ring_wraps_including_negative_times() {
    let c = cfg(100.0, 8); // full scale 800 ps
    assert_eq!(c.time_to_code(0.0), 0);
    assert_eq!(c.time_to_code(99.9), 0);
    assert_eq!(c.time_to_code(100.0), 1);
    assert_eq!(c.time_to_code(799.0), 7);
    assert_eq!(c.time_to_code(800.0), 0); // wraps
    assert_eq!(c.time_to_code(-1.0), 7); // negative times wrap, no panic
    assert_eq!(c.time_to_code(-801.0), 7);
    // code -> time center round-trip keeps the hit inside its own bin.
    for code in 0..8 {
        let t = c.code_to_time_center_ps(code);
        assert_eq!(c.time_to_code(t), code);
        let lo = c.start_time_ps + code as f64 * c.bin_width_ps;
        assert!((t - (lo + 50.0)).abs() < 1e-9);
    }
}

#[test]
fn histogram_counts_codes_and_rejects_nan() {
    let c = cfg(100.0, 8);
    let times = [0.0, 50.0, 100.0, 150.0, 850.0, -50.0];
    let h = histogram_codes(&c, &times).unwrap();
    assert_eq!(h.len(), 8);
    // 850 ps -> floor(8.5) = 8 -> mod 8 = 0; -50 ps -> floor(-0.5) = -1 -> mod 8 = 7.
    assert_eq!(h[0], 3); // 0, 50 and wrapped 850
    assert_eq!(h[1], 2); // 100, 150
    assert_eq!(h[7], 1); // -50
    assert!(histogram_codes(&c, &[f64::NAN]).is_err());
    assert!(histogram_codes(&cfg(4.0, 8), &[0.0]).is_err()); // invalid config rejected
}

#[test]
fn code_density_dnl_inl_tables_match_definitions() {
    // Uniform histogram: every DNL entry is 0, INL is 0.
    let uniform = vec![100; 16];
    let dnl = code_density_dnl(&uniform);
    assert!(dnl.iter().all(|&d| d.abs() < 1e-12));
    assert!(code_density_inl(&uniform).iter().all(|&i| i.abs() < 1e-12));

    // One dead code: DNL = -1 there, INL drops by 1 and stays down.
    let mut counts = vec![100; 16];
    counts[5] = 0;
    let dnl = code_density_dnl(&counts);
    // mean = 1500/16 = 93.75: the dead code gives DNL = -1, every live code
    // gives 100/93.75 - 1 = +1/15.
    assert!((dnl[5] - (-1.0)).abs() < 1e-12);
    assert!(dnl.iter().enumerate().all(|(i, &d)| if i == 5 {
        (d + 1.0).abs() < 1e-12
    } else {
        (d - 1.0 / 15.0).abs() < 1e-12
    }));
    let inl = code_density_inl(&counts);
    // INL is cumulative: INL[5] = 5*(1/15) - 1 = -2/3; the full cumulative
    // sum closes at 0 because sum(DNL) = sum(counts)/mean - n = 0.
    assert!((inl[5] - (-2.0 / 3.0)).abs() < 1e-12);
    assert!(inl[15].abs() < 1e-12);

    // Exact small case: counts [1, 2, 1, 2], mean 1.5 -> DNL = -1/3, +1/3.
    let counts3 = vec![1, 2, 1, 2];
    let dnl3 = code_density_dnl(&counts3);
    assert!((dnl3[0] - (-1.0 / 3.0)).abs() < 1e-12);
    assert!((dnl3[1] - (1.0 / 3.0)).abs() < 1e-12);
    // Degenerate inputs do not panic.
    assert!(code_density_dnl(&[]).is_empty());
    assert!(code_density_dnl(&[0; 4]).iter().all(|&d| d == 0.0));
}

#[test]
fn deadtime_rate_formulas_match_analytic_values() {
    // Non-paralyzable: R_obs = R / (1 + R*tau).
    let r = 1.0e6;
    let tau = 1.0e-7; // 100 ns
    let obs = nonparalyzable_observed_rate_hz(r, tau);
    assert!((obs - r / (1.0 + r * tau)).abs() < 1e-6);
    assert!((obs - 1.0e6 / 1.1).abs() < 1e-3);
    // Paralyzable: R_obs = R * exp(-R*tau).
    let obs_p = paralyzable_observed_rate_hz(r, tau);
    assert!((obs_p - r * (-r * tau).exp()).abs() < 1e-6);
    // Zero dead time is transparent; negative inputs clamp to zero.
    assert!((nonparalyzable_observed_rate_hz(r, 0.0) - r).abs() < 1e-9);
    assert!((paralyzable_observed_rate_hz(r, 0.0) - r).abs() < 1e-9);
    assert!((nonparalyzable_observed_rate_hz(r, -1.0) - r).abs() < 1e-9);
    assert!((paralyzable_observed_rate_hz(-5.0, tau)).abs() < 1e-12);
}

#[test]
fn deadtime_filter_keeps_one_hit_per_dead_time_window() {
    // Burst of 10 hits 10 ns apart, 50 ns dead time -> every 6th hit survives
    // (hits at 0, 60, 120, ...: t - last_kept >= 50 keeps 0,60,120,...).
    let burst: Vec<f64> = (0..10).map(|k| k as f64 * 10.0).collect();
    let kept = apply_deadtime_nonparalyzable(&burst, 50.0);
    assert_eq!(kept, vec![0, 5]);
    // Unsorted input gives the same kept set (order-independent content).
    let mut shuffled = burst.clone();
    shuffled.reverse();
    let kept_rev = apply_deadtime_nonparalyzable(&shuffled, 50.0);
    let mut kept_times: Vec<f64> = kept_rev.iter().map(|&i| shuffled[i]).collect();
    let mut kept_times_fwd: Vec<f64> = kept.iter().map(|&i| burst[i]).collect();
    kept_times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    kept_times_fwd.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(kept_times, kept_times_fwd);
    // Zero/negative dead time is transparent; empty input is fine.
    assert_eq!(apply_deadtime_nonparalyzable(&burst, 0.0).len(), 10);
    assert!(apply_deadtime_nonparalyzable(&[], 50.0).is_empty());
}

#[test]
fn measured_poisson_rate_after_deadtime_matches_analytic() {
    // Simulate a Poisson stream at R = 200 kHz for T = 5 s (1e6 true hits)
    // through a 1 us non-paralyzable dead time. Analytic observed rate:
    // R / (1 + R*tau) = 200e3 / 1.2 = 166.667 kHz.
    let rate_hz = 2.0e5;
    let tau_s = 1.0e-6;
    let t_total_s = 5.0;
    let mut rng = Rng::new(0xE5E3);
    let mut t_ps = 0.0;
    let mut times_ps = Vec::with_capacity((rate_hz * t_total_s) as usize);
    while t_ps < t_total_s * 1.0e12 {
        let dt = -rng.next_f64().ln() / rate_hz; // exponential inter-arrival [s]
        t_ps += dt * 1.0e12;
        times_ps.push(t_ps);
    }
    let kept = apply_deadtime_nonparalyzable(&times_ps, tau_s * 1.0e12);
    let measured_hz = kept.len() as f64 / t_total_s;
    let expected_hz = nonparalyzable_observed_rate_hz(rate_hz, tau_s);
    let rel = (measured_hz - expected_hz).abs() / expected_hz;
    assert!(
        rel < 0.02,
        "measured {measured_hz:.1} Hz vs analytic {expected_hz:.1} Hz (rel {rel:.4})"
    );
}

#[test]
fn deskew_subtracts_measured_channel_offsets() {
    let ch0 = vec![10.0, 20.0, 30.0];
    let ch1 = vec![12.5, 22.5, 32.5]; // ch1 arrives 2.5 ns late (cable skew)
    let deskewed = deskew_channels(&[ch0.clone(), ch1.clone()], &[0.0, 2.5]).unwrap();
    assert_eq!(deskewed[1], ch0); // aligned within tolerance below
    for (a, b) in deskewed[1].iter().zip(ch0.iter()) {
        assert!((a - b).abs() < 1e-12);
    }
    // Length mismatch and non-finite offsets are rejected, not panicked on.
    let ch0_only = vec![ch0.clone()];
    assert!(deskew_channels(&ch0_only, &[0.0, 1.0]).is_err());
    assert!(deskew_channels(&[ch0], &[f64::NAN]).is_err());
}

#[test]
fn m_of_n_coincidence_accepts_only_qualifying_clusters() {
    // Two channels: ch0 hits every 100 ns, ch1 hits every 100 ns offset by 10 ns.
    let ch0: Vec<f64> = (0..20).map(|k| k as f64 * 100.0).collect();
    let ch1: Vec<f64> = (0..20).map(|k| k as f64 * 100.0 + 10.0).collect();
    // M-of-2 with a 50 ns window: all 20 true pairs accepted.
    let rep = run_trigger(
        &[ch0.clone(), ch1.clone()],
        &CoincTriggerConfig::new(2, 50.0),
    )
    .unwrap();
    assert_eq!(rep.accepted.len(), 20);
    assert_eq!(rep.n_input_hits, 40);
    assert_eq!(rep.n_after_deadtime, 40);
    assert_eq!(rep.n_rejected_m_of_n, 0);
    assert!(rep.accepted.iter().all(|e| e.channels == vec![0, 1]));
    assert!((rep.accepted[0].t_ns - 0.0).abs() < 1e-12);

    // M-of-3 on 2 channels is rejected at validation.
    assert!(run_trigger(
        &[ch0.clone(), ch1.clone()],
        &CoincTriggerConfig::new(3, 50.0)
    )
    .is_err());

    // M-of-1 (any single hit triggers): all 40 hits form 40 events.
    let rep1 = run_trigger(&[ch0, ch1], &CoincTriggerConfig::new(1, 50.0)).unwrap();
    assert_eq!(rep1.accepted.len(), 20); // clusters: (0,10),(100,110)... wait window 50: 0 and 10 cluster, next 100 -> 20 clusters
    assert!(rep1.accepted.iter().all(|e| e.channels.len() == 2));
}

#[test]
fn veto_rejects_events_with_veto_hit_in_window_only() {
    // ch0, ch1 form M-of-2 events at t = 0, 100, ..., 900 ns; ch2 is a veto
    // channel. Veto rejection is two-sided: |t_veto - t_event| <= veto_window.
    let ch0: Vec<f64> = (0..10).map(|k| k as f64 * 100.0).collect();
    let ch1: Vec<f64> = ch0.clone();
    let mut cfg = CoincTriggerConfig::new(2, 50.0);
    cfg.veto_channels = vec![2];
    cfg.veto_window_ns = 50.0;
    // Veto hit at t=45 -> within [-50, 50] of event t=0 -> rejects event 0 only.
    let veto_hits = vec![45.0];
    let rep = run_trigger(&[ch0.clone(), ch1.clone(), veto_hits], &cfg).unwrap();
    assert_eq!(rep.accepted.len(), 9);
    assert_eq!(rep.n_rejected_veto, 1);

    // A veto hit 55 ns from event t=100 is inside that event's [-50, +50]
    // window but outside every other event's window -> exactly one rejection.
    let rep2 = run_trigger(&[ch0.clone(), ch1.clone(), vec![55.0]], &cfg).unwrap();
    assert_eq!(rep2.accepted.len(), 9);
    assert_eq!(rep2.n_rejected_veto, 1);

    // With a 5 ns veto window and a veto hit at 960 ns (50+ ns after the last
    // event at 900): no event window contains it -> nothing vetoed. The lone
    // veto hit forms its own 1-channel cluster, rejected by M-of-N instead.
    let mut cfg_narrow = cfg.clone();
    cfg_narrow.veto_window_ns = 5.0;
    let rep3 = run_trigger(&[ch0.clone(), ch1.clone(), vec![960.0]], &cfg_narrow).unwrap();
    assert_eq!(rep3.accepted.len(), 10);
    assert_eq!(rep3.n_rejected_veto, 0);
    assert_eq!(rep3.n_rejected_m_of_n, 1);

    // Veto index out of range and zero veto window are validation errors.
    let mut bad = cfg.clone();
    bad.veto_channels = vec![3];
    assert!(run_trigger(&[ch0.clone(), ch1.clone(), vec![0.0]], &bad).is_err());
    let mut bad2 = cfg;
    bad2.veto_window_ns = 0.0;
    assert!(run_trigger(&[ch0.clone(), ch1.clone(), vec![0.0]], &bad2).is_err());
}

#[test]
fn per_channel_deadtime_feeds_the_trigger() {
    // ch0 has an 11-hit burst 5 ns apart (t = 0..50 ns); a 50 ns non-
    // paralyzable dead time keeps exactly the first hit of each tau window:
    // t=0 and t=50.
    let ch0: Vec<f64> = (0..11).map(|k| k as f64 * 5.0).collect();
    let ch1 = vec![0.0, 500.0]; // two clean hits on ch1
    let mut cfg = CoincTriggerConfig::new(2, 10.0);
    cfg.per_channel_dead_time_ns = vec![50.0, 0.0];
    let rep = run_trigger(&[ch0, ch1], &cfg).unwrap();
    // After dead time: ch0 keeps {0, 50}; ch1 keeps {0, 500}.
    assert_eq!(rep.per_channel_counts, vec![2, 2]);
    assert_eq!(rep.n_after_deadtime, 4);
    assert_eq!(rep.n_input_hits, 13);
    // Cluster at t=0 (ch0=0, ch1=0) accepted; t=50 and t=500 single-channel
    // clusters rejected.
    assert_eq!(rep.accepted.len(), 1);
    assert_eq!(rep.accepted[0].channels, vec![0, 1]);
    assert_eq!(rep.n_rejected_m_of_n, 2);
}

#[test]
fn engine_config_validation_covers_all_fields() {
    let ch = vec![vec![0.0], vec![1.0]];
    // m_of_n < 1
    assert!(run_trigger(&ch, &CoincTriggerConfig::new(0, 10.0)).is_err());
    // window <= 0
    assert!(run_trigger(&ch, &CoincTriggerConfig::new(1, 0.0)).is_err());
    assert!(run_trigger(&ch, &CoincTriggerConfig::new(1, f64::NAN)).is_err());
    // dead-time vector length mismatch and negative entries
    let mut cfg = CoincTriggerConfig::new(2, 10.0);
    cfg.per_channel_dead_time_ns = vec![1.0];
    assert!(run_trigger(&ch, &cfg).is_err());
    cfg.per_channel_dead_time_ns = vec![1.0, -1.0];
    assert!(run_trigger(&ch, &cfg).is_err());
    cfg.per_channel_dead_time_ns = vec![1.0, 2.0];
    assert!(run_trigger(&ch, &cfg).is_ok());
    // zero channels -> error, not panic
    assert!(run_trigger(&[], &CoincTriggerConfig::new(1, 10.0)).is_err());
}

#[test]
fn event_formation_is_deterministic_and_non_overlapping() {
    // Each hit participates in at most one event: 4 ch0 hits at 0, 60, 120, 180
    // with a 50 ns window form clusters {0}, {60}, {120}, {180} -> M-of-1 gives
    // 4 events; adding ch1 at 10, 70, 130, 190 makes them 2-fold.
    let ch0: Vec<f64> = (0..4).map(|k| k as f64 * 60.0).collect();
    let ch1: Vec<f64> = ch0.iter().map(|&t| t + 10.0).collect();
    let rep = run_trigger(
        &[ch0.clone(), ch1.clone()],
        &CoincTriggerConfig::new(2, 50.0),
    )
    .unwrap();
    assert_eq!(rep.accepted.len(), 4);
    assert_eq!(rep.n_input_hits, 8);
    // Two identical runs give bit-identical reports (determinism).
    let rep2 = run_trigger(&[ch0, ch1], &CoincTriggerConfig::new(2, 50.0)).unwrap();
    assert_eq!(rep, rep2);
}
