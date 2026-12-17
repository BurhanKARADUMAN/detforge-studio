//! example: end-to-end muon DAQ chain — analog TIA pulse train →
//! ADC digitizer (anti-alias, jitter, thermal noise, quantization) →
//! FPGA DSP (BLR, float & Q24 fixed trapezoid, dCFD vs leading-edge, PUR) →
//! TDC arrival-time histogram (25 ps LSB, DNL) → 3-of-4 + veto muon telescope trigger.
//!
//! This mirrors the exact pipeline exposed by `POST /api/daq` in `df-server`
//! and the workbench `DAQ / DSP` tab.
//!
//! Run with: `cargo run -p df-daq --example daq_muon_trigger`

use df_core::rng::Rng;
use df_daq::dsp::{
    baseline_restore, dcfd_triggers, leading_edge_trigger, pileup_reject, trapezoid_filter_f64,
    trapezoid_filter_fixed, DcfdConfig, TrapezoidConfig,
};
use df_daq::tdc::{
    code_density_dnl, histogram_codes, nonparalyzable_observed_rate_hz, run_trigger,
    CoincTriggerConfig, TdcConfig,
};
use df_daq::{AdcConfig, AdcSimulator, DqError};

/// Unit-peak bi-exponential analog TIA pulse shape for `t_ns >= 0`.
fn tia_pulse_unit(t_ns: f64, tau_rise_ns: f64, tau_fall_ns: f64) -> f64 {
    if t_ns <= 0.0 {
        return 0.0;
    }
    let t_peak = (tau_rise_ns * tau_fall_ns / (tau_fall_ns - tau_rise_ns))
        * (tau_fall_ns / tau_rise_ns).ln();
    let peak = ((-t_peak / tau_fall_ns).exp() - (-t_peak / tau_rise_ns).exp())
        .abs()
        .max(1e-9);
    (((-t_ns / tau_fall_ns).exp() - (-t_ns / tau_rise_ns).exp()) / peak).max(0.0)
}

fn main() -> Result<(), DqError> {
    println!("=== df-daq muon trigger chain ===\n");

    // 1. ADC front-end: 100 MSPS, 12 bit, 2.0 V FSR, 0.2 V input offset so
    //    baseline thermal noise never clips on the negative rail.
    let adc_cfg = AdcConfig {
        f_s_hz: 100.0e6,
        n_bits: 12,
        fsr_v: 2.0,
        input_offset_v: 0.2,
        thermal_noise_rms_v: 0.8e-3,
        aperture_jitter_s: 5.0e-12,
        anti_alias_cutoff_hz: Some(40.0e6),
        ..AdcConfig::default()
    };
    let adc = AdcSimulator::new(adc_cfg)?;
    let f_s = adc.config().f_s_hz;
    let dt_ns = 1.0e9 / f_s;
    let lsb_mv = adc.config().lsb_v() * 1.0e3;
    println!(
        "1) ADC: {:.0} MSPS (dt = {:.1} ns), {} bit, FSR = {:.1} V (1 LSB = {:.3} mV), ideal SNR = {:.2} dB",
        f_s * 1.0e-6,
        dt_ns,
        adc.config().n_bits,
        adc.config().fsr_v,
        lsb_mv,
        adc.config().ideal_snr_db()
    );

    // 2. Analog TIA muon pulse train: 16 pulses with mild slow baseline wander
    //    and 5% amplitude dispersion.
    let mut rng = Rng::new(0xE5601);
    let n_pulses = 16usize;
    let spacing_ns = 350.0;
    let total_ns = spacing_ns * (n_pulses as f64 + 1.0);
    let n_samples = (total_ns / dt_ns).ceil() as usize;
    let tau_rise_ns = 12.0;
    let tau_fall_ns = 65.0;

    let mut pulse_starts_ns = Vec::with_capacity(n_pulses);
    let mut pulse_amps_v = Vec::with_capacity(n_pulses);
    for p in 0..n_pulses {
        let t_start = (p as f64 + 0.4) * spacing_ns + rng.next_normal(0.0, 12.0);
        let amp_v = (0.45 * (1.0 + rng.next_normal(0.0, 0.05))).clamp(0.15, 0.95);
        pulse_starts_ns.push(t_start);
        pulse_amps_v.push(amp_v);
    }

    let mut raw_v = Vec::with_capacity(n_samples);
    for i in 0..n_samples {
        let t = i as f64 * dt_ns;
        let drift_v = 0.02 * (t / total_ns); // 20 mV slow drift for BLR
        let mut v = drift_v;
        for (&ts, &amp) in pulse_starts_ns.iter().zip(pulse_amps_v.iter()) {
            if t > ts && (t - ts) < 12.0 * tau_fall_ns {
                v += amp * tia_pulse_unit(t - ts, tau_rise_ns, tau_fall_ns);
            }
        }
        raw_v.push(v);
    }

    // 3. Digitize through the ADC model (anti-alias + jitter + thermal noise + quantization).
    let ref_tone_hz = 1.0 / (std::f64::consts::TAU * tau_rise_ns * 1.0e-9);
    let artifact = adc.run(&raw_v, ref_tone_hz, &mut rng);
    let digitized_mv: Vec<f64> = artifact
        .samples_v
        .iter()
        .map(|&v| (v - adc.config().input_offset_v) * 1.0e3)
        .collect();
    println!(
        "2) Digitized: {} samples, clipped = {:.4}, residual RMS = {:.3} mV, analytic full-scale ENOB = {:.2} bit",
        digitized_mv.len(),
        artifact.clipped_fraction,
        artifact.metrics.residual_rms_v * 1.0e3,
        adc.config().analytic_enob(ref_tone_hz)
    );

    // 4. FPGA DSP: BLR + Jordanov-Knoll trapezoid (both f64 and bit-exact Q24 fixed-point).
    let blr_mv = baseline_restore(&digitized_mv, 600.0e-9, f_s)?;
    let trap = TrapezoidConfig::new(6, 4, 6);
    trap.validate()?;
    let shaped_f64 = trapezoid_filter_f64(&blr_mv, &trap)?;
    let blr_codes_i32: Vec<i32> = blr_mv
        .iter()
        .map(|&mv| (mv / lsb_mv).round() as i32)
        .collect();
    let frac_bits = 24u32;
    let shaped_q24 = trapezoid_filter_fixed(&blr_codes_i32, &trap, frac_bits)?;
    let q_scale = (1i64 << frac_bits) as f64;
    let max_fixed_diff_mv = shaped_q24
        .iter()
        .zip(shaped_f64.iter())
        .map(|(&q, &f)| ((q as f64 / q_scale) * lsb_mv - f).abs())
        .fold(0.0f64, f64::max);
    let peak_shaped_mv = shaped_f64.iter().copied().fold(0.0f64, f64::max);
    println!(
        "3) FPGA DSP (BLR + trap {}/{}/{}): peak = {:.2} mV, Q24 fixed vs f64 max |Δ| = {:.4} mV",
        trap.rise_samples,
        trap.flat_top_samples,
        trap.fall_samples,
        peak_shaped_mv,
        max_fixed_diff_mv
    );

    // 5. Discriminator (dCFD vs leading-edge) + pile-up rejection (PUR) + energy readout.
    let threshold_mv = 60.0;
    let dcfd_cfg = DcfdConfig {
        fraction: 0.4,
        threshold: threshold_mv,
    };
    let dcfd_samples = dcfd_triggers(&shaped_f64, &dcfd_cfg)?;
    let led_samples = leading_edge_trigger(&shaped_f64, threshold_mv, 10.0)?;
    let dcfd_idx: Vec<usize> = dcfd_samples.iter().map(|&s| s.round() as usize).collect();
    let pur_accepted = pileup_reject(&dcfd_idx, 12);
    let mut energies_mv = Vec::with_capacity(pur_accepted.len());
    for &idx in &pur_accepted {
        let end = (idx + trap.length() + 16).min(shaped_f64.len());
        let e = shaped_f64[idx.min(shaped_f64.len())..end]
            .iter()
            .copied()
            .fold(0.0f64, f64::max);
        energies_mv.push(e);
    }
    let mean_e_mv = if energies_mv.is_empty() {
        0.0
    } else {
        energies_mv.iter().sum::<f64>() / energies_mv.len() as f64
    };
    println!(
        "4) Trigger + PUR: dCFD = {} hits (LED = {}), PUR accepted = {}, mean shaped peak = {:.2} mV",
        dcfd_samples.len(),
        led_samples.len(),
        pur_accepted.len(),
        mean_e_mv
    );

    // 6. TDC quantization (25 ps LSB) on trigger timing residuals (ns -> ps via * 1e3).
    let tdc = TdcConfig {
        bin_width_ps: 25.0,
        n_codes: 512,
        start_time_ps: -6_400.0,
    };
    tdc.validate()?;
    let trigger_times_ns: Vec<f64> = dcfd_samples.iter().map(|&s| s * dt_ns).collect();
    let raw_residuals_ps: Vec<f64> = trigger_times_ns
        .iter()
        .zip(pulse_starts_ns.iter())
        .map(|(&t_meas, &t_true)| (t_meas - t_true) * 1.0e3)
        .collect();
    let mean_res_ps = if raw_residuals_ps.is_empty() {
        0.0
    } else {
        raw_residuals_ps.iter().sum::<f64>() / raw_residuals_ps.len() as f64
    };
    let centered_residuals_ps: Vec<f64> =
        raw_residuals_ps.iter().map(|&r| r - mean_res_ps).collect();
    let hist = histogram_codes(&tdc, &centered_residuals_ps)?;
    let dnl = code_density_dnl(&hist);
    let peak_code = hist
        .iter()
        .enumerate()
        .max_by_key(|&(_, c)| c)
        .map(|(i, _)| i)
        .unwrap_or(0);
    println!(
        "5) TDC ({:.0} ps LSB, {} codes): {} timing hits, peak code = {} ({:.1} ps), max |DNL| = {:.2} LSB",
        tdc.bin_width_ps,
        tdc.n_codes,
        centered_residuals_ps.len(),
        peak_code,
        tdc.code_to_time_center_ps(peak_code as u64),
        dnl.iter().map(|d| d.abs()).fold(0.0f64, f64::max)
    );

    // 7. M-of-N coincidence trigger (3-of-4 muon telescope + anti-coincidence veto channel).
    let window_ns = 20.0;
    let dead_time_ns = 50.0;
    let n_planes = 4usize;
    let veto_ch = n_planes;
    let mut channels_ns: Vec<Vec<f64>> = vec![Vec::new(); n_planes + 1];
    for (ev, &t0) in trigger_times_ns.iter().enumerate() {
        for plane in channels_ns.iter_mut().take(n_planes) {
            if rng.next_f64() < 0.92 {
                plane.push((t0 + rng.next_normal(0.0, 0.35)).max(0.0));
            }
        }
        // Inject correlated veto hits on 1 in 4 events to exercise veto rejection.
        if ev % 4 == 3 {
            channels_ns[veto_ch].push((t0 + rng.next_normal(0.0, 1.0)).max(0.0));
        }
    }
    let coinc_cfg = CoincTriggerConfig {
        m_of_n: 3,
        window_ns,
        veto_channels: vec![veto_ch],
        veto_window_ns: 25.0,
        per_channel_dead_time_ns: vec![dead_time_ns; n_planes + 1],
    };
    coinc_cfg.validate(n_planes + 1)?;
    let report = run_trigger(&channels_ns, &coinc_cfg)?;
    let obs_rate_hz = nonparalyzable_observed_rate_hz(1.0e5, dead_time_ns * 1.0e-9);
    println!(
        "6) 3-of-4 + veto trigger: {} input hits -> {} after dead time, {} accepted, {} rejected (m-of-n), {} rejected (veto), counts = {:?}",
        report.n_input_hits,
        report.n_after_deadtime,
        report.accepted.len(),
        report.n_rejected_m_of_n,
        report.n_rejected_veto,
        report.per_channel_counts
    );
    println!(
        "   Non-paralyzable rate check (R_true = 100 kHz, tau = {:.0} ns): R_obs = {:.1} Hz",
        dead_time_ns, obs_rate_hz
    );

    println!("\nDone.");
    Ok(())
}
