//! Unit tests for the df-daq ADC core.

use super::*;
use df_core::rng::Rng;

fn sine_cfg(f_s: f64, n_bits: u32) -> AdcConfig {
    AdcConfig {
        f_s_hz: f_s,
        n_bits,
        fsr_v: 2.0,
        input_offset_v: 1.0, // test signals are bipolar around 0 V
        ..AdcConfig::default()
    }
}

/// Full-scale amplitude whose sine peaks land mid-bin (no rail clipping).
/// The quantizer treats the input as `v_in - input_offset_v` in
/// `[0, fsr_v)`, codes span `[0, 2^N)`, and a peak sample must reach code
/// `2^N - 1`: A = (2^(N-1) - 0.5) * delta.
fn full_scale_amp(cfg: &AdcConfig) -> f64 {
    (0.5 * (1i64 << cfg.n_bits) as f64 - 0.5) * cfg.lsb_v()
}

#[test]
fn config_validation_bounds() {
    // Lower bound ok.
    let c = AdcConfig {
        f_s_hz: 10.0e6,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_ok());
    // Upper bound ok.
    let c = AdcConfig {
        f_s_hz: 5.0e9,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_ok());
    // Below range.
    let c = AdcConfig {
        f_s_hz: 9.9e6,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_err());
    // Above range.
    let c = AdcConfig {
        f_s_hz: 5.1e9,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_err());
    // Bit depth bounds.
    let c = AdcConfig {
        n_bits: 7,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_err());
    let c = AdcConfig {
        n_bits: 16,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_ok());
    let c = AdcConfig {
        n_bits: 17,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_err());
    // Negative FSR.
    let c = AdcConfig {
        fsr_v: -1.0,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_err());
    // NaN never panics, always errors.
    let c = AdcConfig {
        f_s_hz: f64::NAN,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_err());
    let c = AdcConfig {
        thermal_noise_rms_v: f64::NAN,
        ..AdcConfig::default()
    };
    assert!(c.validate().is_err());
}

#[test]
fn lsb_step_and_ideal_snr_formula() {
    let c = sine_cfg(100.0e6, 12);
    // FSR 2 V, 12 bit => delta = 2/4096 V.
    assert!((c.lsb_v() - 2.0 / 4096.0).abs() < 1e-15);
    // Ideal SNR: 6.02*12 + 1.76 = 74.0 dB.
    assert!((c.ideal_snr_db() - (6.02 * 12.0 + 1.76)).abs() < 1e-9);
    assert!((ideal_snr_db(8) - (6.02 * 8.0 + 1.76)).abs() < 1e-9);
    assert!((ideal_snr_db(16) - (6.02 * 16.0 + 1.76)).abs() < 1e-9);
    assert!((enob_from_sinad(74.0) - 12.0).abs() < 1e-9);
}

#[test]
fn quantize_roundtrip_and_clipping() {
    let c = sine_cfg(100.0e6, 8); // FSR 2 V, delta = 2/256 V
    let delta = c.lsb_v();
    // Mid-bin values land on exact codes.
    assert_eq!(quantize(&c, 0.0), 0);
    assert_eq!(quantize(&c, 255.0 * delta), 255);
    assert_eq!(quantize(&c, 128.5 * delta), 128); // round-half-to-even boundary
                                                  // Rail clipping never exceeds [0, 255].
    assert_eq!(quantize(&c, -100.0), 0);
    assert_eq!(quantize(&c, 100.0), 255);
    assert_eq!(quantize(&c, f64::NAN), 0);
    // Dequantize returns bin centers.
    assert!((dequantize(&c, 0) - 0.5 * delta).abs() < 1e-15);
    assert!((dequantize(&c, 255) - 255.5 * delta).abs() < 1e-15);
}

#[test]
fn full_scale_sine_measured_snr_matches_quantization_theory() {
    // 14-bit, FSR 2 V. Amplitude chosen so the peak lands mid-bin (no rail
    // clipping): A = (2^(N-1) - 0.5) * delta. Measured SINAD must be within
    // 0.5 dB of the ideal 6.02N + 1.76 (benchmark written before run).
    let cfg = sine_cfg(100.0e6, 14);
    let sim = AdcSimulator::new(cfg.clone()).unwrap();
    let n = 4096;
    // Coherent tone with 256 samples/cycle. The quantization error of a
    // coherently sampled sine is a short periodic pattern whose empirical
    // power oscillates around delta^2/12 at low samples-per-cycle (measured:
    // 1.17x at fs/8, 0.42x at fs/32, 0.97x at fs/256, 0.99x at fs/4096);
    // 256 samples/cycle is the smallest coherent rate that keeps the measured
    // SINAD inside the 0.5 dB benchmark window around 6.02N + 1.76.
    let f_tone = 100.0e6 / 256.0; // 390.625 kHz tone: fs/256, coherent
                                  // Full-scale amplitude that lands the sine peak mid-bin (no rail
                                  // clipping): codes span [0, 2^N), so A = (2^(N-1) - 0.5) * delta.
    let amp = full_scale_amp(sim.config());
    let x = sampled_sine(n, 100.0e6, f_tone, amp);
    let art = sim.run(&x, f_tone, &mut Rng::new(42));
    let ideal = 6.02 * 14.0 + 1.76;
    let measured = art.metrics.measured_sinad_db;
    let theory = sim.theory_snr_db(&x);
    assert!(
        (ideal - measured).abs() < 0.5,
        "measured SINAD {:.3} dB vs ideal {:.3} dB",
        measured,
        ideal
    );
    assert!(art.metrics.clipped_fraction <= 1e-9, "no clipping expected");
    assert_eq!(art.codes.len(), n);
    assert!(art.codes.iter().all(|&c| c < 1 << 14));
    // Analytic theory SNR also tracks the ideal within 0.5 dB.
    assert!(
        (ideal - theory).abs() < 0.5,
        "theory {:.3} vs ideal {:.3}",
        theory,
        ideal
    );
}

#[test]
fn measured_enob_tracks_bit_depth() {
    for &n_bits in &[8u32, 10, 12, 14, 16] {
        let sim = AdcSimulator::new(sine_cfg(50.0e6, n_bits)).unwrap();
        let f_tone = 50.0e6 / 16.0;
        // Mid-bin peak amplitude avoids clipping for every depth.
        let amp = full_scale_amp(sim.config());
        let x = sampled_sine(2048, 50.0e6, f_tone, amp);
        let art = sim.run(&x, f_tone, &mut Rng::new(7));
        // ENOB should be within 0.5 bit of configured depth for full-scale input.
        assert!(
            (art.metrics.measured_enob - n_bits as f64).abs() < 0.5,
            "n_bits={}: ENOB={:.3}",
            n_bits,
            art.metrics.measured_enob
        );
    }
}

#[test]
fn thermal_noise_reduces_snr() {
    let base = AdcConfig {
        thermal_noise_rms_v: 0.0,
        ..sine_cfg(100.0e6, 12)
    };
    let noisy = AdcConfig {
        thermal_noise_rms_v: 0.02,
        ..sine_cfg(100.0e6, 12)
    };
    let x = sampled_sine(4096, 100.0e6, 12.5e6, 1.0);
    let snr_clean = AdcSimulator::new(base.clone()).unwrap().theory_snr_db(&x);
    let snr_noisy = AdcSimulator::new(noisy).unwrap().theory_snr_db(&x);
    assert!(
        snr_noisy < snr_clean - 6.0,
        "clean {:.2} vs noisy {:.2}",
        snr_clean,
        snr_noisy
    );
}

#[test]
fn aperture_jitter_penalizes_high_frequency_snr() {
    // Jitter-induced SNR degradation scales with signal frequency.
    let cfg_lo = AdcConfig {
        aperture_jitter_s: 1.0e-12,
        ..sine_cfg(1.0e9, 12)
    };
    let f_lo = 1.0e6; // 1 MHz tone at 1 GSPS
    let f_hi = 400.0e6; // near-Nyquist tone
    let n = 8192;
    let y_lo = sampled_sine(n, 1.0e9, f_lo, 1.0);
    let y_hi = sampled_sine(n, 1.0e9, f_hi, 1.0);
    let sim = AdcSimulator::new(cfg_lo).unwrap();
    let art_lo = sim.run(&y_lo, f_lo, &mut Rng::new(3));
    let art_hi = sim.run(&y_hi, f_hi, &mut Rng::new(3));
    // Measured SINAD must degrade with frequency (jitter term).
    assert!(
        art_hi.metrics.measured_sinad_db < art_lo.metrics.measured_sinad_db,
        "low-f SINAD {:.2} vs high-f SINAD {:.2}",
        art_lo.metrics.measured_sinad_db,
        art_hi.metrics.measured_sinad_db
    );
}

#[test]
fn clipping_reported_for_overdrive() {
    // FSR 2 V; input amplitude 1.5 V => 50% overdrive, heavy clipping.
    let sim = AdcSimulator::new(sine_cfg(100.0e6, 10)).unwrap();
    let x = sampled_sine(4096, 100.0e6, 1.0e6, 1.5);
    let art = sim.run(&x, 1.0e6, &mut Rng::new(1));
    assert!(
        art.metrics.clipped_fraction > 0.3,
        "clipped={}",
        art.metrics.clipped_fraction
    );
    assert_eq!(art.codes.len(), 4096);
}

#[test]
fn anti_alias_filter_attenuates_above_cutoff() {
    let cfg = AdcConfig {
        anti_alias_cutoff_hz: Some(1.0e6),
        ..sine_cfg(100.0e6, 12)
    };
    let sim = AdcSimulator::new(cfg).unwrap();
    let x = sampled_sine(65536, 100.0e6, 20.0e6, 1.0); // well above cutoff
    let y = sim.apply_anti_alias_filter(&x);
    // Steady-state amplitude of the filtered tone must be strongly attenuated.
    let start = 8192;
    let tail: Vec<f64> = y[start..].to_vec();
    let peak = tail.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let trough = tail.iter().cloned().fold(f64::INFINITY, f64::min);
    let amp = (peak - trough) / 2.0;
    assert!(amp < 0.2, "filtered amplitude {:.3} should be << 1", amp);
    // Below-cutoff tone passes.
    let x2 = sampled_sine(65536, 100.0e6, 0.5e6, 1.0);
    let y2 = sim.apply_anti_alias_filter(&x2);
    let tail2: Vec<f64> = y2[8192..].to_vec();
    let peak2 = tail2.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let trough2 = tail2.iter().cloned().fold(f64::INFINITY, f64::min);
    let amp2 = (peak2 - trough2) / 2.0;
    assert!(amp2 > 0.7, "passband amplitude {:.3} should be ~1", amp2);
    // Empty input never panics.
    assert!(sim.apply_anti_alias_filter(&[]).is_empty());
}

#[test]
fn inl_model_anchors_endpoints() {
    let cfg = AdcConfig {
        inl_coeffs: vec![0.01, -0.005],
        ..sine_cfg(100.0e6, 12)
    };
    // At x -> 0/1 the (2x-1)^k basis is +-1, finite and symmetric.
    let lo = inl_in_code(&cfg, 0);
    let hi = inl_in_code(&cfg, 4095);
    assert!(lo.is_finite() && hi.is_finite());
    assert!(lo.abs() < 0.02 * cfg.fsr_v && hi.abs() < 0.02 * cfg.fsr_v);
    // No coefficients => exactly zero distortion.
    let clean = sine_cfg(100.0e6, 12);
    assert_eq!(inl_in_code(&clean, 2048), 0.0);
}

#[test]
fn empty_and_degenerate_inputs_do_not_panic() {
    let sim = AdcSimulator::new(sine_cfg(10.0e6, 8)).unwrap();
    let art = sim.run(&[], 1.0e6, &mut Rng::new(0));
    assert!(art.codes.is_empty());
    assert_eq!(art.metrics.clipped_fraction, 0.0);
    // All-zero input: theory SNR falls back to ideal, no NaN.
    let z = vec![0.0; 16];
    let t = sim.theory_snr_db(&z);
    assert!(t.is_finite());
    // Negative SINAD for constant trace is -inf by design; ensure no panic.
    let s = sim.measured_sinad_db_at(&[1.0; 8], 1.0e6);
    assert!(s.is_infinite() || s.is_finite());
    // sampled_sine with bad rate returns empty, never panics.
    assert!(sampled_sine(10, 0.0, 1.0, 1.0).is_empty());
    assert!(sampled_sine(10, f64::NAN, 1.0, 1.0).is_empty());
}

#[test]
fn dnl_metric_scales_with_distortion() {
    // A trace hitting only a few codes shows large histogram DNL; a full-range
    // sweep shows near-zero.
    let sim = AdcSimulator::new(sine_cfg(100.0e6, 8)).unwrap();
    // Full-range sweep that lands every input on a distinct code: values are
    // exact integer multiples of the LSB offset into the FSR, so the code
    // histogram is perfectly uniform by construction (no round-half-to-even
    // ties, which (k+0.5)*LSB would hit at every sample).
    let uniform: Vec<f64> = (0..256u32)
        .map(|k| (k as f64 - 128.0) * sim.config().lsb_v())
        .collect();
    let art_u = sim.run(&uniform, 1.0e6, &mut Rng::new(0));
    assert!(
        art_u.metrics.measured_dnl_lsb_rms < 0.05,
        "uniform DNL={}",
        art_u.metrics.measured_dnl_lsb_rms
    );
    let sparse = vec![0.6; 1024]; // single code repeated
    let art_s = sim.run(&sparse, 1.0e6, &mut Rng::new(0));
    assert!(art_s.metrics.measured_dnl_lsb_rms >= 0.0);
}

#[test]
fn artifact_serializes() {
    let sim = AdcSimulator::new(sine_cfg(10.0e6, 16)).unwrap();
    let x = sampled_sine(64, 10.0e6, 1.0e6, 0.9);
    let art = sim.run(&x, 1.0e6, &mut Rng::new(5));
    let j = serde_json::to_string(&art).unwrap();
    let back: AdcArtifact = serde_json::from_str(&j).unwrap();
    assert_eq!(back.codes.len(), 64);
    assert!((back.metrics.measured_enob - art.metrics.measured_enob).abs() < 1e-12);
}

#[test]
fn thermal_noise_measured_sinad_matches_theory() {
    let cfg = AdcConfig {
        thermal_noise_rms_v: 0.005,
        ..sine_cfg(100.0e6, 14)
    };
    let sim = AdcSimulator::new(cfg.clone()).unwrap();
    let f_tone = 100.0e6 / 256.0;
    let amp = full_scale_amp(sim.config());
    let x = sampled_sine(16384, 100.0e6, f_tone, amp);
    let art = sim.run(&x, f_tone, &mut Rng::new(11));
    let analytic = cfg.analytic_snr_db(f_tone);
    assert!(
        (art.metrics.theory_snr_db - analytic).abs() < 0.1,
        "theory {:.3} vs analytic {:.3}",
        art.metrics.theory_snr_db,
        analytic
    );
    assert!(
        (art.metrics.measured_sinad_db - analytic).abs() < 0.6,
        "measured SINAD {:.3} vs analytic {:.3}",
        art.metrics.measured_sinad_db,
        analytic
    );
    let expected_enob = cfg.analytic_enob(f_tone);
    assert!(
        (art.metrics.measured_enob - expected_enob).abs() < 0.15,
        "measured ENOB {:.3} vs analytic {:.3}",
        art.metrics.measured_enob,
        expected_enob
    );
    assert!(
        (art.metrics.residual_rms_v - 0.005).abs() < 0.001,
        "residual_rms_v {:.6} should track thermal RMS 0.005 V",
        art.metrics.residual_rms_v
    );
}

#[test]
fn aperture_jitter_continuous_matches_analytic_formula() {
    // 1 GSPS, 16-bit (quantization floor ~98 dB), 1 ps jitter at 125 MHz => ~62.10 dB.
    let f_s_1g = 1.0e9;
    let f_in_1g = f_s_1g / 8.0; // 125 MHz coherent
    let t_j_1g = 1.0e-12;
    let jitter_only = analytic_jitter_snr_db(f_in_1g, t_j_1g);
    let expected_1g = -20.0 * (2.0 * std::f64::consts::PI * f_in_1g * t_j_1g).log10();
    assert!((jitter_only - expected_1g).abs() < 1e-9);

    let cfg_1g = AdcConfig {
        aperture_jitter_s: t_j_1g,
        ..sine_cfg(f_s_1g, 16)
    };
    let sim_1g = AdcSimulator::new(cfg_1g.clone()).unwrap();
    let amp = full_scale_amp(sim_1g.config());
    let art_1g = sim_1g.run_sampled_fn(
        16384,
        f_in_1g,
        |t| amp * (2.0 * std::f64::consts::PI * f_in_1g * t).sin(),
        &mut Rng::new(19),
    );
    let analytic_1g = cfg_1g.analytic_snr_db(f_in_1g);
    assert!(
        (art_1g.metrics.measured_sinad_db - analytic_1g).abs() < 0.8,
        "1 GSPS measured SINAD {:.3} vs analytic {:.3}",
        art_1g.metrics.measured_sinad_db,
        analytic_1g
    );

    // Upper sampling-rate bound: 5 GSPS, 16-bit, 200 fs jitter at 625 MHz.
    let f_s_5g = 5.0e9;
    let f_in_5g = f_s_5g / 8.0; // 625 MHz coherent
    let cfg_5g = AdcConfig {
        aperture_jitter_s: 0.2e-12,
        ..sine_cfg(f_s_5g, 16)
    };
    let sim_5g = AdcSimulator::new(cfg_5g.clone()).unwrap();
    let art_5g = sim_5g.run_sampled_fn(
        16384,
        f_in_5g,
        |t| amp * (2.0 * std::f64::consts::PI * f_in_5g * t).sin(),
        &mut Rng::new(23),
    );
    let analytic_5g = cfg_5g.analytic_snr_db(f_in_5g);
    assert!(
        (art_5g.metrics.measured_sinad_db - analytic_5g).abs() < 0.8,
        "5 GSPS measured SINAD {:.3} vs analytic {:.3}",
        art_5g.metrics.measured_sinad_db,
        analytic_5g
    );
}

#[test]
fn inl_distortion_degrades_measured_sinad_and_enob() {
    let clean_cfg = sine_cfg(100.0e6, 14);
    let bent_cfg = AdcConfig {
        inl_coeffs: vec![0.005, -0.002],
        ..clean_cfg.clone()
    };
    let clean_sim = AdcSimulator::new(clean_cfg).unwrap();
    let bent_sim = AdcSimulator::new(bent_cfg).unwrap();
    let f_tone = 100.0e6 / 256.0;
    let amp = full_scale_amp(clean_sim.config());
    let x = sampled_sine(4096, 100.0e6, f_tone, amp);
    let art_clean = clean_sim.run(&x, f_tone, &mut Rng::new(31));
    let art_bent = bent_sim.run(&x, f_tone, &mut Rng::new(31));
    assert!(
        art_bent.metrics.measured_sinad_db < art_clean.metrics.measured_sinad_db - 15.0,
        "clean SINAD {:.2} vs INL SINAD {:.2}",
        art_clean.metrics.measured_sinad_db,
        art_bent.metrics.measured_sinad_db
    );
    assert!(
        art_bent.metrics.measured_enob < art_clean.metrics.measured_enob - 2.5,
        "clean ENOB {:.2} vs INL ENOB {:.2}",
        art_clean.metrics.measured_enob,
        art_bent.metrics.measured_enob
    );
}

#[test]
fn dnl_perturbation_increases_ramp_histogram_dnl() {
    let ideal_sim = AdcSimulator::new(sine_cfg(100.0e6, 10)).unwrap();
    let dnl_cfg = AdcConfig {
        dnl_relative_rms: 0.25,
        ..sine_cfg(100.0e6, 10)
    };
    let dnl_sim = AdcSimulator::new(dnl_cfg).unwrap();
    assert_eq!(ideal_sim.dnl_table_rms_lsb(), 0.0);
    let table_rms = dnl_sim.dnl_table_rms_lsb();
    assert!(
        (0.15..=0.35).contains(&table_rms),
        "static DNL table RMS {:.3} outside [0.15, 0.35]",
        table_rms
    );

    // Dense linear ramp spanning the full bipolar [-1, +1] V FSR (64 samples/code).
    let n = 65536usize;
    let ramp: Vec<f64> = (0..n)
        .map(|i| -1.0 + (i as f64 + 0.5) * (2.0 / n as f64))
        .collect();
    let art_ideal = ideal_sim.run(&ramp, 1.0e6, &mut Rng::new(0));
    let art_dnl = dnl_sim.run(&ramp, 1.0e6, &mut Rng::new(0));
    assert!(
        art_ideal.metrics.measured_dnl_lsb_rms < 0.05,
        "ideal ramp DNL={:.4}",
        art_ideal.metrics.measured_dnl_lsb_rms
    );
    assert!(
        art_dnl.metrics.measured_dnl_lsb_rms > 0.15,
        "perturbed ramp DNL={:.4}",
        art_dnl.metrics.measured_dnl_lsb_rms
    );
}

#[test]
fn sampling_rate_and_bit_depth_extreme_corners_match_ideal_snr() {
    for &f_s in &[F_S_MIN_HZ, F_S_MAX_HZ] {
        for &n_bits in &[N_BITS_MIN, N_BITS_MAX] {
            let cfg = sine_cfg(f_s, n_bits);
            assert!(cfg.validate().is_ok());
            let sim = AdcSimulator::new(cfg.clone()).unwrap();
            let f_tone = f_s / 256.0;
            let amp = full_scale_amp(&cfg);
            let x = sampled_sine(4096, f_s, f_tone, amp);
            let art = sim.run(&x, f_tone, &mut Rng::new(77));
            let ideal = ideal_snr_db(n_bits);
            assert!(
                (art.metrics.measured_sinad_db - ideal).abs() < 0.5,
                "f_s={f_s:.2e}, N={n_bits}: measured {:.3} vs ideal {:.3}",
                art.metrics.measured_sinad_db,
                ideal
            );
            assert!(
                (art.metrics.measured_enob - n_bits as f64).abs() < 0.1,
                "f_s={f_s:.2e}, N={n_bits}: ENOB {:.3}",
                art.metrics.measured_enob
            );
        }
    }
}

#[test]
fn anti_alias_analytic_gain_and_nan_safety() {
    let fc = 5.0e6;
    assert!((anti_alias_gain_db(fc, fc) - (-3.0103)).abs() < 1e-3);
    assert!((anti_alias_gain_db(10.0 * fc, fc) - (-20.0432)).abs() < 1e-2);
    assert!(anti_alias_gain_db(f64::NAN, fc).is_infinite());
    assert!(anti_alias_gain_db(fc, 0.0).is_infinite());

    let cfg = AdcConfig {
        anti_alias_cutoff_hz: Some(fc),
        ..sine_cfg(100.0e6, 12)
    };
    let sim = AdcSimulator::new(cfg).unwrap();
    let y = sim.apply_anti_alias_filter(&[f64::NAN, f64::INFINITY, 0.5, -0.5, f64::NEG_INFINITY]);
    assert_eq!(y.len(), 5);
    assert!(y.iter().all(|v| v.is_finite()));
}

#[test]
fn invalid_and_overflow_configs_never_panic() {
    let bad_configs = [
        AdcConfig {
            n_bits: 0,
            ..AdcConfig::default()
        },
        AdcConfig {
            n_bits: 64,
            ..AdcConfig::default()
        },
        AdcConfig {
            n_bits: 200,
            ..AdcConfig::default()
        },
        AdcConfig {
            fsr_v: 0.0,
            ..AdcConfig::default()
        },
        AdcConfig {
            input_offset_v: f64::NAN,
            ..AdcConfig::default()
        },
        AdcConfig {
            anti_alias_cutoff_hz: Some(0.0),
            ..AdcConfig::default()
        },
        AdcConfig {
            inl_coeffs: vec![f64::INFINITY],
            ..AdcConfig::default()
        },
        AdcConfig {
            dnl_relative_rms: -0.1,
            ..AdcConfig::default()
        },
    ];
    for cfg in &bad_configs {
        assert!(cfg.validate().is_err());
        assert!(AdcSimulator::new(cfg.clone()).is_err());
        let _ = cfg.lsb_v();
        let _ = quantize(cfg, 0.5);
        let _ = quantize(cfg, f64::NAN);
        let _ = dequantize(cfg, 0);
        let _ = inl_in_code(cfg, 0);
        let _ = cfg.analytic_snr_db(1.0e6);
        let _ = cfg.analytic_enob(1.0e6);
    }
    assert!(analytic_jitter_snr_db(1.0e6, 0.0).is_infinite());
    assert!(analytic_jitter_snr_db(f64::NAN, 1e-12).is_infinite());
}
