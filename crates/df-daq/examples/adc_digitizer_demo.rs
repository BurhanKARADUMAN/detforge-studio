//! example: `df-daq` ADC digitizer sweep across bit depths (8..=16),
//! sampling rates (10 MSPS .. 5 GSPS), thermal noise, aperture jitter,
//! INL/DNL distortion, rail clipping, and single-pole anti-alias pre-filtering.
//!
//! Run with: `cargo run -p df-daq --example adc_digitizer_demo`

use df_core::rng::Rng;
use df_daq::{
    analytic_jitter_snr_db, anti_alias_gain_db, sampled_sine, AdcConfig, AdcSimulator, DqError,
    F_S_MAX_HZ, F_S_MIN_HZ,
};

fn full_scale_amp(cfg: &AdcConfig) -> f64 {
    (0.5 * (1i64 << cfg.n_bits) as f64 - 0.5) * cfg.lsb_v()
}

fn main() -> Result<(), DqError> {
    println!("=== df-daq ADC Digitizer Demo ===\n");

    // 1. Ideal quantization sweep: 8..=16 bits at 100 MSPS, FSR = 2.0 V.
    println!("1) Ideal full-scale sine sweep (f_s = 100 MSPS, FSR = 2.0 V):");
    println!("   N   | LSB (uV) | Ideal SNR (dB) | Meas SINAD (dB) | Meas ENOB | Residual (uV)");
    let f_s = 100.0e6;
    let f_tone = f_s / 256.0;
    for n_bits in [8u32, 10, 12, 14, 16] {
        let cfg = AdcConfig {
            f_s_hz: f_s,
            n_bits,
            fsr_v: 2.0,
            input_offset_v: 1.0,
            ..AdcConfig::default()
        };
        let sim = AdcSimulator::new(cfg.clone())?;
        let x = sampled_sine(4096, f_s, f_tone, full_scale_amp(&cfg));
        let art = sim.run(&x, f_tone, &mut Rng::new(42));
        println!(
            "  {:2}   | {:8.2} | {:14.2} | {:15.2} | {:9.2} | {:13.2}",
            n_bits,
            cfg.lsb_v() * 1.0e6,
            art.metrics.ideal_snr_db,
            art.metrics.measured_sinad_db,
            art.metrics.measured_enob,
            art.metrics.residual_rms_v * 1.0e6,
        );
    }

    // 2. Sampling-rate range (10 MSPS .. 5 GSPS) with aperture jitter.
    println!("\n2) Aperture jitter across 10 MSPS .. 5 GSPS (16-bit, continuous sampling):");
    for &(rate_hz, tone_hz, jitter_s) in &[
        (F_S_MIN_HZ, F_S_MIN_HZ / 16.0, 5.0e-12),
        (1.0e9, 125.0e6, 1.0e-12),
        (F_S_MAX_HZ, 625.0e6, 0.2e-12),
    ] {
        let cfg = AdcConfig {
            f_s_hz: rate_hz,
            n_bits: 16,
            fsr_v: 2.0,
            input_offset_v: 1.0,
            aperture_jitter_s: jitter_s,
            ..AdcConfig::default()
        };
        let sim = AdcSimulator::new(cfg.clone())?;
        let amp = full_scale_amp(&cfg);
        let art = sim.run_sampled_fn(
            8192,
            tone_hz,
            |t| amp * (2.0 * std::f64::consts::PI * tone_hz * t).sin(),
            &mut Rng::new(19),
        );
        println!(
            "  f_s = {:6.1} MSPS, f_in = {:6.2} MHz, t_j = {:4.2} ps => jitter_SNR = {:5.2} dB, analytic = {:5.2} dB, meas = {:5.2} dB (ENOB {:5.2})",
            rate_hz * 1.0e-6,
            tone_hz * 1.0e-6,
            jitter_s * 1.0e12,
            analytic_jitter_snr_db(tone_hz, jitter_s),
            cfg.analytic_snr_db(tone_hz),
            art.metrics.measured_sinad_db,
            art.metrics.measured_enob,
        );
    }

    // 3. Non-idealities: thermal noise, INL, DNL, clipping, anti-alias pre-filter.
    println!("\n3) Non-ideal effects (12-bit, 100 MSPS, FSR = 2.0 V):");
    let base = AdcConfig {
        f_s_hz: 100.0e6,
        n_bits: 12,
        fsr_v: 2.0,
        input_offset_v: 1.0,
        ..AdcConfig::default()
    };
    let amp12 = full_scale_amp(&base);
    let x12 = sampled_sine(8192, 100.0e6, f_tone, amp12);

    let th_cfg = AdcConfig {
        thermal_noise_rms_v: 0.005,
        ..base.clone()
    };
    let th_art = AdcSimulator::new(th_cfg.clone())?.run(&x12, f_tone, &mut Rng::new(7));
    println!(
        "  Thermal 5 mV RMS  : analytic = {:5.2} dB, meas SINAD = {:5.2} dB, ENOB = {:5.2}",
        th_cfg.analytic_snr_db(f_tone),
        th_art.metrics.measured_sinad_db,
        th_art.metrics.measured_enob,
    );

    let inl_cfg = AdcConfig {
        inl_coeffs: vec![0.005, -0.002],
        ..base.clone()
    };
    let inl_art = AdcSimulator::new(inl_cfg)?.run(&x12, f_tone, &mut Rng::new(7));
    println!(
        "  INL [0.005,-0.002]: meas SINAD = {:5.2} dB, ENOB = {:5.2}",
        inl_art.metrics.measured_sinad_db, inl_art.metrics.measured_enob,
    );

    let dnl_cfg = AdcConfig {
        n_bits: 10,
        dnl_relative_rms: 0.25,
        ..base.clone()
    };
    let dnl_sim = AdcSimulator::new(dnl_cfg)?;
    let ramp: Vec<f64> = (0..65536usize)
        .map(|i| -1.0 + (i as f64 + 0.5) * (2.0 / 65536.0))
        .collect();
    let dnl_art = dnl_sim.run(&ramp, 1.0e6, &mut Rng::new(0));
    println!(
        "  DNL 0.25 LSB RMS  : table RMS = {:.3} LSB, ramp histogram DNL = {:.3} LSB",
        dnl_sim.dnl_table_rms_lsb(),
        dnl_art.metrics.measured_dnl_lsb_rms,
    );

    let over = sampled_sine(4096, 100.0e6, 1.0e6, 1.5);
    let clip_art = AdcSimulator::new(base.clone())?.run(&over, 1.0e6, &mut Rng::new(1));
    println!(
        "  Overdrive 1.5 V   : clipped = {:5.1} %, meas SINAD = {:5.2} dB",
        clip_art.metrics.clipped_fraction * 100.0,
        clip_art.metrics.measured_sinad_db,
    );

    println!(
        "  Anti-alias (fc=1 MHz): |H(1 MHz)| = {:5.2} dB, |H(20 MHz)| = {:6.2} dB",
        anti_alias_gain_db(1.0e6, 1.0e6),
        anti_alias_gain_db(20.0e6, 1.0e6),
    );

    Ok(())
}
