//! DAQ / DSP / TDC pipeline API for the DetForge workbench UI.
//!
//! - `POST /api/daq`: runs an analog TIA/SPICE waveform (either supplied directly
//!   by the caller via `analog_t_ns` + `analog_v_mv` or synthesized as a realistic
//!   multi-pulse TIA/muon train) through the full `df-daq` chain:
//!   `analog TIA/SPICE -> ADC (anti-alias, jitter, thermal noise, quantization) ->`
//!   `FPGA DSP (optional BLR, trapezoid float/Q24 fixed / CR-RC^n / moving average, PUR, dCFD / LED) ->`
//!   `TDC (bin quantization, code-density DNL) + M-of-N/veto trigger`.
//!
//! All public entry points are panic-free: invalid or hostile inputs return
//! `Err((400 | 422, message))` and bounded ceilings protect the server from
//! unbounded allocations or CPU time.

use df_core::rng::Rng;
use df_daq::dsp::{
    baseline_restore, cr_rc_n, dcfd_triggers, leading_edge_trigger, moving_average, pileup_reject,
    trapezoid_filter_f64, trapezoid_filter_fixed, DcfdConfig, TrapezoidConfig,
};
use df_daq::tdc::{
    code_density_dnl, histogram_codes, nonparalyzable_observed_rate_hz, run_trigger,
    CoincTriggerConfig, TdcConfig, TDC_BIN_WIDTH_MAX_PS, TDC_BIN_WIDTH_MIN_PS,
};
use df_daq::{AdcConfig, AdcSimulator, F_S_MAX_HZ, F_S_MIN_HZ, N_BITS_MAX, N_BITS_MIN};
use serde::Deserialize;
use serde_json::{json, Value};

/// Accepted FPGA DSP filter modes.
pub const FILTER_KINDS: [&str; 4] = ["trapezoid", "trapezoid_fixed", "cr_rc_n", "moving_average"];
/// Accepted discriminator trigger modes.
pub const TRIGGER_KINDS: [&str; 2] = ["dcfd", "leading_edge"];
/// Hard ceiling on caller-supplied analog waveform samples.
pub const MAX_ANALOG_INPUT_SAMPLES: usize = 32_768;
/// Hard ceiling on resampled/synthesized ADC clock samples per request.
pub const MAX_SIM_SAMPLES: usize = 16_384;
/// Maximum waveform preview points returned to the browser canvas.
pub const MAX_PREVIEW_POINTS: usize = 1_024;
/// Hard ceiling on synthetic pulse count in one trace.
pub const MAX_PULSES: usize = 64;
/// Hard ceiling on TDC ring codes requested via the UI API.
pub const MAX_TDC_CODES: u64 = 4_096;
/// Hard ceiling on energy / time histogram bins.
pub const MAX_HIST_BINS: usize = 256;
/// Hard ceiling on M-of-N trigger channels.
pub const MAX_N_CHANNELS: usize = 8;
/// Fixed-point Q-format fractional bits used by `"trapezoid_fixed"`.
const FIXED_FRAC_BITS: u32 = 24;
/// Ensemble size used to populate statistically informative energy/TDC histograms
/// even when a single analog TIA/SPICE pulse is passed in.
const ENSEMBLE_EVENTS: usize = 240;

/// Request body of `POST /api/daq`.
///
/// Missing fields fall back to [`DaqRequest::default`] (`#[serde(default)]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DaqRequest {
    /// Source mode label (`"synthetic_tia"` or `"analog_trace"`).
    /// When `analog_t_ns` and `analog_v_mv` are non-empty, they are used directly.
    pub source_mode: String,
    /// Optional analog TIA/SPICE timestamps in ns (must match `analog_v_mv` length).
    pub analog_t_ns: Vec<f64>,
    /// Optional analog TIA/SPICE voltages in mV.
    pub analog_v_mv: Vec<f64>,
    /// Automatically invert predominantly negative (inverting TIA) input waveforms.
    pub auto_invert_negative: bool,
    /// Number of pulses in synthetic TIA train (1..=64).
    pub n_pulses: usize,
    /// Peak amplitude of synthetic TIA pulses in mV.
    pub pulse_amp_mv: f64,
    /// Synthetic TIA pulse rise time constant in ns.
    pub tau_rise_ns: f64,
    /// Synthetic TIA pulse fall time constant in ns.
    pub tau_fall_ns: f64,
    /// Slow baseline drift added across synthetic trace in mV (demonstrates BLR).
    pub baseline_drift_mv: f64,
    /// Pulse-to-pulse amplitude spread (1-sigma %) for energy histogram.
    pub amp_spread_pct: f64,
    /// Deterministic PRNG seed.
    pub seed: u64,

    // --- ADC parameters ---
    /// ADC sampling rate in MHz (10..=5000 MHz).
    pub f_s_mhz: f64,
    /// ADC bit depth (8..=16).
    pub n_bits: u32,
    /// ADC full-scale input range in volts (> 0, <= 20 V).
    pub fsr_v: f64,
    /// ADC input offset in volts added before quantization (keeps baseline noise off 0 V rail).
    pub input_offset_v: f64,
    /// Analog front-end input-referred RMS thermal noise in mV (>= 0).
    pub thermal_noise_rms_mv: f64,
    /// Clock aperture jitter in ps (>= 0).
    pub aperture_jitter_ps: f64,
    /// Optional 1-pole analog anti-alias cutoff in MHz (`None` disables filter).
    pub anti_alias_cutoff_mhz: Option<f64>,

    // --- FPGA DSP parameters ---
    /// Shaper / filter kind: `trapezoid` | `trapezoid_fixed` | `cr_rc_n` | `moving_average`.
    pub filter_kind: String,
    /// Trapezoid rise length in samples (>= 1).
    pub trap_rise: usize,
    /// Trapezoid flat-top length in samples (>= 0).
    pub trap_flat_top: usize,
    /// Trapezoid fall length in samples (>= 1).
    pub trap_fall: usize,
    /// CR-RC^n RC stage count (1..=8).
    pub cr_rc_stages: usize,
    /// CR-RC^n shaping time constant in ns (> 0).
    pub cr_rc_tau_ns: f64,
    /// Moving-average boxcar window in samples (1..=512).
    pub ma_window: usize,
    /// Enable exponential baseline restorer (BLR) before shaping.
    pub blr_enabled: bool,
    /// BLR decay time constant in ns (> 0 when enabled).
    pub blr_tau_ns: f64,
    /// Discriminator kind: `dcfd` | `leading_edge`.
    pub trigger_kind: String,
    /// dCFD constant fraction in `(0, 1)`.
    pub dcfd_fraction: f64,
    /// Discriminator arming / firing threshold in mV (>= 0).
    pub threshold_mv: f64,
    /// Leading-edge re-arm hysteresis in mV (>= 0).
    pub hysteresis_mv: f64,
    /// Pile-up rejection (PUR) minimum gap in samples (>= 0).
    pub pur_min_gap_samples: usize,

    // --- TDC & M-of-N trigger parameters ---
    /// TDC bin width (LSB) in ps (5..=1000).
    pub tdc_bin_width_ps: f64,
    /// TDC ring code count (2..=4096).
    pub tdc_n_codes: u64,
    /// Number of detector channels in M-of-N trigger (1..=8).
    pub n_channels: usize,
    /// Minimum distinct channels required to trigger (1..=n_channels).
    pub m_of_n: usize,
    /// Coincidence window in ns (> 0).
    pub coinc_window_ns: f64,
    /// Per-channel non-paralyzable dead time in ns (>= 0).
    pub dead_time_ns: f64,
    /// Enable anti-coincidence veto channel.
    pub veto_enabled: bool,
    /// Two-sided veto half-window in ns (> 0 when veto is enabled).
    pub veto_window_ns: f64,
    /// Number of histogram bins for energy & timing histograms (4..=256).
    pub hist_bins: usize,
}

impl Default for DaqRequest {
    fn default() -> Self {
        Self {
            source_mode: "synthetic_tia".to_string(),
            analog_t_ns: Vec::new(),
            analog_v_mv: Vec::new(),
            auto_invert_negative: true,
            n_pulses: 8,
            pulse_amp_mv: 450.0,
            tau_rise_ns: 12.0,
            tau_fall_ns: 65.0,
            baseline_drift_mv: 20.0,
            amp_spread_pct: 6.0,
            seed: 42,
            f_s_mhz: 100.0,
            n_bits: 12,
            fsr_v: 2.0,
            input_offset_v: 0.2,
            thermal_noise_rms_mv: 0.8,
            aperture_jitter_ps: 5.0,
            anti_alias_cutoff_mhz: Some(40.0),
            filter_kind: "trapezoid".to_string(),
            trap_rise: 6,
            trap_flat_top: 4,
            trap_fall: 6,
            cr_rc_stages: 2,
            cr_rc_tau_ns: 50.0,
            ma_window: 5,
            blr_enabled: true,
            blr_tau_ns: 600.0,
            trigger_kind: "dcfd".to_string(),
            dcfd_fraction: 0.4,
            threshold_mv: 60.0,
            hysteresis_mv: 10.0,
            pur_min_gap_samples: 12,
            tdc_bin_width_ps: 50.0,
            tdc_n_codes: 256,
            n_channels: 4,
            m_of_n: 3,
            coinc_window_ns: 20.0,
            dead_time_ns: 50.0,
            veto_enabled: true,
            veto_window_ns: 25.0,
            hist_bins: 24,
        }
    }
}

fn finite_in(v: f64, lo: f64, hi: f64, name: &str) -> Result<(), String> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(format!(
            "{name} must be a finite number in [{lo}, {hi}], got {v}"
        ))
    }
}

/// Validate every request field before running the pipeline.
pub fn validate(req: &DaqRequest) -> Result<(), String> {
    if !req.analog_t_ns.is_empty() || !req.analog_v_mv.is_empty() {
        if req.analog_t_ns.len() != req.analog_v_mv.len() {
            return Err(format!(
                "analog_t_ns length ({}) must equal analog_v_mv length ({})",
                req.analog_t_ns.len(),
                req.analog_v_mv.len()
            ));
        }
        if req.analog_t_ns.len() < 4 {
            return Err("analog_t_ns/analog_v_mv must have at least 4 samples".to_string());
        }
        if req.analog_t_ns.len() > MAX_ANALOG_INPUT_SAMPLES {
            return Err(format!(
                "analog_t_ns length {} exceeds maximum {MAX_ANALOG_INPUT_SAMPLES}",
                req.analog_t_ns.len()
            ));
        }
        if req.analog_t_ns.iter().any(|t| !t.is_finite()) {
            return Err("analog_t_ns must contain only finite values".to_string());
        }
        if req.analog_v_mv.iter().any(|v| !v.is_finite()) {
            return Err("analog_v_mv must contain only finite values".to_string());
        }
        let mut prev = req.analog_t_ns[0];
        for &t in &req.analog_t_ns[1..] {
            if t < prev {
                return Err("analog_t_ns must be monotonically non-decreasing".to_string());
            }
            prev = t;
        }
        let span = req.analog_t_ns[req.analog_t_ns.len() - 1] - req.analog_t_ns[0];
        if !(span.is_finite() && span > 0.0) {
            return Err("analog_t_ns must span a positive duration".to_string());
        }
    }

    if req.n_pulses == 0 || req.n_pulses > MAX_PULSES {
        return Err(format!(
            "n_pulses must be in [1, {MAX_PULSES}], got {}",
            req.n_pulses
        ));
    }
    finite_in(req.pulse_amp_mv, 1.0, 10_000.0, "pulse_amp_mv")?;
    finite_in(req.tau_rise_ns, 0.5, 5_000.0, "tau_rise_ns")?;
    finite_in(req.tau_fall_ns, 1.0, 50_000.0, "tau_fall_ns")?;
    finite_in(
        req.baseline_drift_mv,
        -5_000.0,
        5_000.0,
        "baseline_drift_mv",
    )?;
    finite_in(req.amp_spread_pct, 0.0, 50.0, "amp_spread_pct")?;

    let f_s_min_mhz = F_S_MIN_HZ * 1e-6;
    let f_s_max_mhz = F_S_MAX_HZ * 1e-6;
    finite_in(req.f_s_mhz, f_s_min_mhz, f_s_max_mhz, "f_s_mhz")?;
    if !(N_BITS_MIN..=N_BITS_MAX).contains(&req.n_bits) {
        return Err(format!(
            "n_bits must be in [{N_BITS_MIN}, {N_BITS_MAX}], got {}",
            req.n_bits
        ));
    }
    finite_in(req.fsr_v, 0.05, 20.0, "fsr_v")?;
    finite_in(req.input_offset_v, -20.0, 20.0, "input_offset_v")?;
    finite_in(req.thermal_noise_rms_mv, 0.0, 500.0, "thermal_noise_rms_mv")?;
    finite_in(req.aperture_jitter_ps, 0.0, 5_000.0, "aperture_jitter_ps")?;
    if let Some(fc) = req.anti_alias_cutoff_mhz {
        finite_in(fc, 0.1, 50_000.0, "anti_alias_cutoff_mhz")?;
    }

    if !FILTER_KINDS.contains(&req.filter_kind.as_str()) {
        return Err(format!(
            "unknown filter_kind '{}' (expected one of: {})",
            req.filter_kind,
            FILTER_KINDS.join(", ")
        ));
    }
    if req.trap_rise == 0 || req.trap_rise > 512 {
        return Err(format!(
            "trap_rise must be in [1, 512], got {}",
            req.trap_rise
        ));
    }
    if req.trap_flat_top > 512 {
        return Err(format!(
            "trap_flat_top must be in [0, 512], got {}",
            req.trap_flat_top
        ));
    }
    if req.trap_fall == 0 || req.trap_fall > 512 {
        return Err(format!(
            "trap_fall must be in [1, 512], got {}",
            req.trap_fall
        ));
    }
    if req.cr_rc_stages == 0 || req.cr_rc_stages > 8 {
        return Err(format!(
            "cr_rc_stages must be in [1, 8], got {}",
            req.cr_rc_stages
        ));
    }
    finite_in(req.cr_rc_tau_ns, 1.0, 100_000.0, "cr_rc_tau_ns")?;
    if req.ma_window == 0 || req.ma_window > 512 {
        return Err(format!(
            "ma_window must be in [1, 512], got {}",
            req.ma_window
        ));
    }
    if req.blr_enabled {
        finite_in(req.blr_tau_ns, 5.0, 1_000_000.0, "blr_tau_ns")?;
    }
    if !TRIGGER_KINDS.contains(&req.trigger_kind.as_str()) {
        return Err(format!(
            "unknown trigger_kind '{}' (expected one of: {})",
            req.trigger_kind,
            TRIGGER_KINDS.join(", ")
        ));
    }
    finite_in(req.dcfd_fraction, 0.05, 0.95, "dcfd_fraction")?;
    finite_in(req.threshold_mv, 0.0, 10_000.0, "threshold_mv")?;
    finite_in(req.hysteresis_mv, 0.0, 5_000.0, "hysteresis_mv")?;
    if req.pur_min_gap_samples > 4_096 {
        return Err(format!(
            "pur_min_gap_samples must be in [0, 4096], got {}",
            req.pur_min_gap_samples
        ));
    }

    finite_in(
        req.tdc_bin_width_ps,
        TDC_BIN_WIDTH_MIN_PS,
        TDC_BIN_WIDTH_MAX_PS,
        "tdc_bin_width_ps",
    )?;
    if !(2..=MAX_TDC_CODES).contains(&req.tdc_n_codes) {
        return Err(format!(
            "tdc_n_codes must be in [2, {MAX_TDC_CODES}], got {}",
            req.tdc_n_codes
        ));
    }
    if req.n_channels == 0 || req.n_channels > MAX_N_CHANNELS {
        return Err(format!(
            "n_channels must be in [1, {MAX_N_CHANNELS}], got {}",
            req.n_channels
        ));
    }
    if req.m_of_n == 0 || req.m_of_n > req.n_channels {
        return Err(format!(
            "m_of_n must be in [1, {}], got {}",
            req.n_channels, req.m_of_n
        ));
    }
    finite_in(req.coinc_window_ns, 0.1, 100_000.0, "coinc_window_ns")?;
    finite_in(req.dead_time_ns, 0.0, 1_000_000.0, "dead_time_ns")?;
    if req.veto_enabled {
        finite_in(req.veto_window_ns, 0.1, 100_000.0, "veto_window_ns")?;
    }
    if !(4..=MAX_HIST_BINS).contains(&req.hist_bins) {
        return Err(format!(
            "hist_bins must be in [4, {MAX_HIST_BINS}], got {}",
            req.hist_bins
        ));
    }

    Ok(())
}

/// Evaluate a unit-peak bi-exponential TIA pulse `f(t)` for `t >= 0`.
fn biexp_unit(t_ns: f64, tau_rise_ns: f64, tau_fall_ns: f64) -> f64 {
    if t_ns <= 0.0 {
        return 0.0;
    }
    let tr = tau_rise_ns.max(1e-3);
    let tf = if (tau_fall_ns - tr).abs() < 1e-3 {
        tr * 1.25
    } else {
        tau_fall_ns.max(1e-3)
    };
    let t_peak = (tr * tf / (tf - tr)) * (tf / tr).ln();
    let peak = ((-t_peak / tf).exp() - (-t_peak / tr).exp())
        .abs()
        .max(1e-9);
    (((-t_ns / tf).exp() - (-t_ns / tr).exp()) / peak).max(0.0)
}

/// Linearly resample a potentially non-uniform analog trace `(t_ns, v_mv)` onto
/// a uniform ADC clock grid with step `dt_ns = 1e3 / f_s_mhz`.
fn resample_analog_trace(
    t_in: &[f64],
    v_in: &[f64],
    dt_ns: f64,
    auto_invert: bool,
) -> (Vec<f64>, Vec<f64>, bool) {
    let t0 = t_in[0];
    let t_end = t_in[t_in.len() - 1];
    let span = (t_end - t0).max(dt_ns);
    let raw_n = ((span / dt_ns).ceil() as usize + 1).clamp(32, MAX_SIM_SAMPLES);
    let eff_dt = if (span / dt_ns).ceil() as usize + 1 > MAX_SIM_SAMPLES {
        span / (MAX_SIM_SAMPLES - 1) as f64
    } else {
        dt_ns
    };

    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &v in v_in {
        min_v = min_v.min(v);
        max_v = max_v.max(v);
    }
    let inverted = auto_invert && min_v < 0.0 && min_v.abs() > max_v.abs();
    let sign = if inverted { -1.0 } else { 1.0 };

    let mut t_out = Vec::with_capacity(raw_n);
    let mut v_out = Vec::with_capacity(raw_n);
    let mut cursor = 0usize;
    for i in 0..raw_n {
        let t = t0 + i as f64 * eff_dt;
        while cursor + 1 < t_in.len() && t_in[cursor + 1] < t {
            cursor += 1;
        }
        let val = if cursor + 1 >= t_in.len() {
            v_in[t_in.len() - 1]
        } else {
            let ta = t_in[cursor];
            let tb = t_in[cursor + 1];
            let va = v_in[cursor];
            let vb = v_in[cursor + 1];
            if (tb - ta).abs() <= 1e-12 {
                va
            } else {
                let frac = ((t - ta) / (tb - ta)).clamp(0.0, 1.0);
                va + frac * (vb - va)
            }
        };
        t_out.push(t - t0);
        v_out.push(sign * val);
    }
    (t_out, v_out, inverted)
}

/// Synthesize a realistic multi-pulse analog TIA waveform sampled on the ADC clock.
fn synthesize_tia_train(
    req: &DaqRequest,
    dt_ns: f64,
    rng: &mut Rng,
) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let spacing_ns = (req.tau_fall_ns * 4.5).max(180.0);
    let total_ns = spacing_ns * (req.n_pulses as f64 + 0.8);
    let n_samples = ((total_ns / dt_ns).ceil() as usize).clamp(128, MAX_SIM_SAMPLES);
    let eff_dt = total_ns / (n_samples - 1).max(1) as f64;

    let mut pulse_starts_ns = Vec::with_capacity(req.n_pulses);
    let mut pulse_amps_mv = Vec::with_capacity(req.n_pulses);
    for p in 0..req.n_pulses {
        let jitter = rng.next_normal(0.0, spacing_ns * 0.08);
        let t_start = ((p as f64 + 0.35) * spacing_ns + jitter).clamp(
            spacing_ns * 0.1,
            (total_ns - req.tau_fall_ns * 2.0).max(spacing_ns * 0.2),
        );
        let spread = (req.amp_spread_pct / 100.0).max(0.0);
        let amp = (req.pulse_amp_mv * (1.0 + rng.next_normal(0.0, spread)))
            .clamp(req.pulse_amp_mv * 0.25, req.pulse_amp_mv * 2.2);
        pulse_starts_ns.push(t_start);
        pulse_amps_mv.push(amp);
    }

    let mut t_ns = Vec::with_capacity(n_samples);
    let mut v_mv = Vec::with_capacity(n_samples);
    for i in 0..n_samples {
        let t = i as f64 * eff_dt;
        // Slow sinusoidal/ramp baseline wander to demonstrate BLR action.
        let drift = if req.baseline_drift_mv.abs() > 0.0 {
            let phase = t / total_ns.max(1.0);
            req.baseline_drift_mv * (0.65 * phase + 0.35 * (std::f64::consts::TAU * phase).sin())
        } else {
            0.0
        };
        let mut sum = drift;
        for (&ts, &amp) in pulse_starts_ns.iter().zip(pulse_amps_mv.iter()) {
            if t > ts && (t - ts) < req.tau_fall_ns * 12.0 {
                sum += amp * biexp_unit(t - ts, req.tau_rise_ns, req.tau_fall_ns);
            }
        }
        t_ns.push(t);
        v_mv.push(sum);
    }
    (t_ns, v_mv, pulse_starts_ns)
}

/// Build an evenly spaced histogram over `values` with `n_bins` bins.
fn build_histogram(values: &[f64], n_bins: usize) -> (Vec<f64>, Vec<u64>, f64, f64) {
    let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return (vec![0.0; n_bins], vec![0; n_bins], 0.0, 0.0);
    }
    let n = finite.len() as f64;
    let mean = finite.iter().sum::<f64>() / n;
    let var = if finite.len() > 1 {
        finite.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)
    } else {
        0.0
    };
    let std = var.sqrt();

    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in &finite {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if (hi - lo).abs() < 1e-9 {
        let pad = (mean.abs() * 0.05).max(1.0);
        lo -= pad;
        hi += pad;
    } else {
        let pad = (hi - lo) * 0.06;
        lo -= pad;
        hi += pad;
    }
    let width = (hi - lo) / n_bins as f64;
    let mut counts = vec![0u64; n_bins];
    for &v in &finite {
        let idx = (((v - lo) / width).floor() as isize).clamp(0, (n_bins - 1) as isize) as usize;
        counts[idx] += 1;
    }
    let centers: Vec<f64> = (0..n_bins).map(|i| lo + (i as f64 + 0.5) * width).collect();
    (centers, counts, mean, std)
}

/// Downsample parallel waveform arrays to at most `max_pts` points for browser rendering.
fn downsample_indices(len: usize, max_pts: usize) -> Vec<usize> {
    if len <= max_pts || max_pts < 2 {
        return (0..len).collect();
    }
    let mut idx = Vec::with_capacity(max_pts);
    for k in 0..max_pts {
        let pos = (k * (len - 1)) / (max_pts - 1);
        idx.push(pos);
    }
    idx
}

/// Execute `POST /api/daq`: parse JSON, validate, run ADC -> FPGA DSP -> TDC/M-of-N.
pub fn handle_daq(body: &str) -> Result<Value, (u16, String)> {
    let req: DaqRequest = serde_json::from_str(body)
        .map_err(|e| (400u16, format!("invalid JSON for /api/daq: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;

    let dt_ns = 1.0e3 / req.f_s_mhz;
    let mut rng = Rng::new(req.seed);

    let (source_used, t_ns, raw_mv, polarity_inverted, true_starts_ns) =
        if !req.analog_t_ns.is_empty() && !req.analog_v_mv.is_empty() {
            let (t_u, v_u, inv) = resample_analog_trace(
                &req.analog_t_ns,
                &req.analog_v_mv,
                dt_ns,
                req.auto_invert_negative,
            );
            ("analog_trace", t_u, v_u, inv, Vec::new())
        } else {
            let (t_u, v_u, starts) = synthesize_tia_train(&req, dt_ns, &mut rng);
            ("synthetic_tia", t_u, v_u, false, starts)
        };

    let eff_dt_ns = if t_ns.len() >= 2 {
        ((t_ns[t_ns.len() - 1] - t_ns[0]) / (t_ns.len() - 1) as f64).max(1e-6)
    } else {
        dt_ns
    };
    let eff_fs_hz = (1.0e9 / eff_dt_ns).clamp(F_S_MIN_HZ, F_S_MAX_HZ);

    // Stage 1: ADC digitization.
    let adc_cfg = AdcConfig {
        f_s_hz: eff_fs_hz,
        n_bits: req.n_bits,
        fsr_v: req.fsr_v,
        input_offset_v: req.input_offset_v,
        thermal_noise_rms_v: req.thermal_noise_rms_mv * 1.0e-3,
        aperture_jitter_s: req.aperture_jitter_ps * 1.0e-12,
        anti_alias_cutoff_hz: req.anti_alias_cutoff_mhz.map(|m| m * 1.0e6),
        ..AdcConfig::default()
    };
    let adc = AdcSimulator::new(adc_cfg.clone()).map_err(|e| (422u16, e.to_string()))?;

    let raw_v: Vec<f64> = raw_mv.iter().map(|&mv| mv * 1.0e-3).collect();
    // Reference bandwidth for analytic jitter/SNR estimate (~ 1 / (2*pi*tau_rise)).
    let ref_tone_hz =
        (1.0 / (std::f64::consts::TAU * req.tau_rise_ns * 1.0e-9)).clamp(1.0e5, eff_fs_hz * 0.45);
    let adc_art = adc.run(&raw_v, ref_tone_hz, &mut rng);
    // Remove input_offset_v so raw vs digitized vs filtered share the same mV baseline.
    let digitized_mv: Vec<f64> = adc_art
        .samples_v
        .iter()
        .map(|&v| (v - req.input_offset_v) * 1.0e3)
        .collect();
    let adc_lsb_mv = adc_cfg.lsb_v() * 1.0e3;

    // Stage 2: FPGA DSP (optional BLR + shaper filter).
    let blr_trace_mv = if req.blr_enabled {
        baseline_restore(&digitized_mv, req.blr_tau_ns * 1.0e-9, eff_fs_hz)
            .map_err(|e| (422u16, e.to_string()))?
    } else {
        digitized_mv.clone()
    };

    let trap_cfg = TrapezoidConfig::new(req.trap_rise, req.trap_flat_top, req.trap_fall);
    let (filtered_mv, fixed_point_max_diff_mv) = match req.filter_kind.as_str() {
        "trapezoid" => {
            let y = trapezoid_filter_f64(&blr_trace_mv, &trap_cfg)
                .map_err(|e| (422u16, e.to_string()))?;
            (y, None)
        }
        "trapezoid_fixed" => {
            // Convert BLR trace to signed code offsets so fixed-point FIR mirrors FPGA integer datapath.
            let codes_i32: Vec<i32> = blr_trace_mv
                .iter()
                .map(|&mv| (mv / adc_lsb_mv).round().clamp(-1.0e8, 1.0e8) as i32)
                .collect();
            let y_q = trapezoid_filter_fixed(&codes_i32, &trap_cfg, FIXED_FRAC_BITS)
                .map_err(|e| (422u16, e.to_string()))?;
            let scale = (1i64 << FIXED_FRAC_BITS) as f64;
            let y_mv: Vec<f64> = y_q
                .iter()
                .map(|&q| (q as f64 / scale) * adc_lsb_mv)
                .collect();
            let y_f64 = trapezoid_filter_f64(&blr_trace_mv, &trap_cfg)
                .map_err(|e| (422u16, e.to_string()))?;
            let max_diff = y_mv
                .iter()
                .zip(y_f64.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f64, f64::max);
            (y_mv, Some(max_diff))
        }
        "cr_rc_n" => {
            let y = cr_rc_n(
                &blr_trace_mv,
                req.cr_rc_stages,
                req.cr_rc_tau_ns * 1.0e-9,
                eff_fs_hz,
            )
            .map_err(|e| (422u16, e.to_string()))?;
            (y, None)
        }
        "moving_average" => {
            let y = moving_average(&blr_trace_mv, req.ma_window)
                .map_err(|e| (422u16, e.to_string()))?;
            (y, None)
        }
        other => return Err((422u16, format!("unsupported filter_kind: {other}"))),
    };

    // Stage 3: Trigger extraction (dCFD or leading edge) + PUR.
    // Auto-cap threshold gently if an analog input or CR-RC^n shaper attenuates
    // the filtered peak below the configured threshold.
    let filt_peak_mv = filtered_mv
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0f64, f64::max);
    let eff_threshold_mv = if (source_used == "analog_trace" || req.filter_kind == "cr_rc_n")
        && filt_peak_mv > 0.0
        && req.threshold_mv > filt_peak_mv * 0.85
    {
        filt_peak_mv * 0.30
    } else {
        req.threshold_mv
    };

    let raw_trig_samples: Vec<f64> = match req.trigger_kind.as_str() {
        "dcfd" => {
            let dcfg = DcfdConfig {
                fraction: req.dcfd_fraction,
                threshold: eff_threshold_mv,
            };
            dcfd_triggers(&filtered_mv, &dcfg).map_err(|e| (422u16, e.to_string()))?
        }
        "leading_edge" => {
            let idxs = leading_edge_trigger(&filtered_mv, eff_threshold_mv, req.hysteresis_mv)
                .map_err(|e| (422u16, e.to_string()))?;
            idxs.into_iter().map(|i| i as f64).collect()
        }
        other => return Err((422u16, format!("unsupported trigger_kind: {other}"))),
    };

    let trig_idx_int: Vec<usize> = raw_trig_samples
        .iter()
        .map(|&s| s.max(0.0).round() as usize)
        .collect();
    let accepted_idx_int = pileup_reject(&trig_idx_int, req.pur_min_gap_samples);
    let pur_rejected = trig_idx_int.len().saturating_sub(accepted_idx_int.len());

    // Keep fractional dCFD times corresponding to PUR-accepted triggers.
    let mut trigger_times_ns = Vec::with_capacity(accepted_idx_int.len());
    let mut trace_energies_mv = Vec::with_capacity(accepted_idx_int.len());
    let mut search_pos = 0usize;
    let peak_win = (trap_cfg.length() + 16).max(24);
    for &acc_i in &accepted_idx_int {
        while search_pos < trig_idx_int.len() && trig_idx_int[search_pos] != acc_i {
            search_pos += 1;
        }
        let frac_sample = raw_trig_samples
            .get(search_pos)
            .copied()
            .unwrap_or(acc_i as f64);
        search_pos = search_pos.saturating_add(1);
        trigger_times_ns.push(frac_sample * eff_dt_ns);

        let end = (acc_i + peak_win).min(filtered_mv.len());
        let peak = filtered_mv[acc_i.min(filtered_mv.len())..end]
            .iter()
            .copied()
            .fold(0.0f64, f64::max);
        trace_energies_mv.push(peak);
    }

    // Stage 4: Energy & TDC timing ensemble histograms.
    // Estimate electronic noise on filtered baseline (quiet samples below half threshold)
    // and timing sigma from slope + TDC quantization, so single-pulse TIA/SPICE inputs
    // still produce realistic, physically grounded energy and TDC arrival histograms.
    let quiet: Vec<f64> = filtered_mv
        .iter()
        .copied()
        .filter(|&v| v.is_finite() && v.abs() < eff_threshold_mv.max(1.0) * 0.5)
        .collect();
    let filtered_noise_rms_mv = if quiet.len() >= 8 {
        let q_mean = quiet.iter().sum::<f64>() / quiet.len() as f64;
        let q_var =
            quiet.iter().map(|&v| (v - q_mean).powi(2)).sum::<f64>() / (quiet.len() - 1) as f64;
        q_var.sqrt()
    } else {
        (req.thermal_noise_rms_mv * req.thermal_noise_rms_mv + adc_lsb_mv * adc_lsb_mv / 12.0)
            .sqrt()
    };

    let nominal_energy_mv = if !trace_energies_mv.is_empty() {
        trace_energies_mv.iter().sum::<f64>() / trace_energies_mv.len() as f64
    } else {
        filt_peak_mv.max(req.pulse_amp_mv * 0.5)
    };
    let energy_sigma_mv = (filtered_noise_rms_mv * filtered_noise_rms_mv
        + (nominal_energy_mv * req.amp_spread_pct / 100.0).powi(2))
    .sqrt()
    .max(adc_lsb_mv * 0.5);

    let mut energy_samples_mv = trace_energies_mv.clone();
    while energy_samples_mv.len() < ENSEMBLE_EVENTS {
        let e = (nominal_energy_mv + rng.next_normal(0.0, energy_sigma_mv)).max(0.0);
        energy_samples_mv.push(e);
    }

    let (e_centers, e_counts, e_mean_mv, e_std_mv) =
        build_histogram(&energy_samples_mv, req.hist_bins);
    let e_fwhm_pct = if e_mean_mv > 1e-9 {
        (2.354820045 * e_std_mv / e_mean_mv) * 100.0
    } else {
        0.0
    };

    // TDC arrival-time residuals (ps -> ns) and code-density table.
    let slope_mv_per_ns = (nominal_energy_mv / req.tau_rise_ns.max(0.5)).max(0.1);
    let dcfd_sigma_ps = ((filtered_noise_rms_mv / slope_mv_per_ns) * 1.0e3)
        .hypot(req.aperture_jitter_ps)
        .max(2.0);
    let tdc_cfg = TdcConfig {
        bin_width_ps: req.tdc_bin_width_ps,
        n_codes: req.tdc_n_codes,
        start_time_ps: -(req.tdc_n_codes as f64 * req.tdc_bin_width_ps) * 0.5,
    };
    tdc_cfg.validate().map_err(|e| (422u16, e.to_string()))?;

    let mut residual_times_ps = Vec::with_capacity(ENSEMBLE_EVENTS);
    // Include actual measured trigger residuals against synthetic pulse starts when available.
    for (&t_meas, &t_true) in trigger_times_ns.iter().zip(true_starts_ns.iter()) {
        residual_times_ps.push((t_meas - t_true) * 1.0e3);
    }
    let anchor_offset_ps = if !residual_times_ps.is_empty() {
        residual_times_ps.iter().sum::<f64>() / residual_times_ps.len() as f64
    } else {
        0.0
    };
    for v in &mut residual_times_ps {
        *v -= anchor_offset_ps;
    }
    while residual_times_ps.len() < ENSEMBLE_EVENTS {
        residual_times_ps.push(rng.next_normal(0.0, dcfd_sigma_ps));
    }

    let tdc_codes_hist =
        histogram_codes(&tdc_cfg, &residual_times_ps).map_err(|e| (422u16, e.to_string()))?;
    let tdc_dnl = code_density_dnl(&tdc_codes_hist);
    let quantized_times_ns: Vec<f64> = residual_times_ps
        .iter()
        .map(|&t_ps| {
            let c = tdc_cfg.time_to_code(t_ps);
            tdc_cfg.code_to_time_center_ps(c) * 1.0e-3
        })
        .collect();
    let (t_centers_ns, t_counts, t_mean_ns, t_std_ns) =
        build_histogram(&quantized_times_ns, req.hist_bins);
    let tdc_quant_rms_ps = req.tdc_bin_width_ps / 12.0f64.sqrt();
    let dnl_rms = if !tdc_dnl.is_empty() {
        (tdc_dnl.iter().map(|d| d * d).sum::<f64>() / tdc_dnl.len() as f64).sqrt()
    } else {
        0.0
    };

    // Stage 5: Multi-channel M-of-N (+ optional veto) coincidence trigger via df_daq::tdc::run_trigger.
    let base_times_ns: Vec<f64> = if !trigger_times_ns.is_empty() {
        trigger_times_ns.clone()
    } else {
        (0..req.n_pulses)
            .map(|i| 100.0 + i as f64 * 250.0)
            .collect()
    };
    let n_total_ch = if req.veto_enabled {
        req.n_channels + 1
    } else {
        req.n_channels
    };
    let mut channels_ns: Vec<Vec<f64>> = vec![Vec::new(); n_total_ch];
    let det_eff = 0.92;
    for (ev_i, &t0) in base_times_ns.iter().enumerate() {
        for ch in channels_ns.iter_mut().take(req.n_channels) {
            if rng.next_f64() < det_eff {
                let jitter_ns = rng.next_normal(0.0, dcfd_sigma_ps * 1.0e-3);
                ch.push((t0 + jitter_ns).max(0.0));
            }
        }
        // Inject a realistic cosmic-background veto hit on roughly 1 in 4 events when veto is on.
        if req.veto_enabled && (ev_i % 4 == 3) {
            channels_ns[req.n_channels].push((t0 + rng.next_normal(0.0, 1.5)).max(0.0));
        }
    }
    let veto_channels = if req.veto_enabled {
        vec![req.n_channels]
    } else {
        Vec::new()
    };
    let coinc_cfg = CoincTriggerConfig {
        m_of_n: req.m_of_n,
        window_ns: req.coinc_window_ns,
        veto_channels,
        veto_window_ns: if req.veto_enabled {
            req.veto_window_ns
        } else {
            0.0
        },
        per_channel_dead_time_ns: vec![req.dead_time_ns; n_total_ch],
    };
    let trig_report = run_trigger(&channels_ns, &coinc_cfg).map_err(|e| (422u16, e.to_string()))?;

    let trace_span_s = t_ns.last().copied().unwrap_or(1_000.0).max(1.0) * 1.0e-9;
    let est_input_rate_hz = base_times_ns.len() as f64 / trace_span_s;
    let analytic_obs_rate_hz =
        nonparalyzable_observed_rate_hz(est_input_rate_hz, req.dead_time_ns * 1.0e-9);

    // Downsample waveform traces for responsive browser canvas plotting.
    let preview_idx = downsample_indices(t_ns.len(), MAX_PREVIEW_POINTS);
    let preview_t_ns: Vec<f64> = preview_idx.iter().map(|&i| t_ns[i]).collect();
    let preview_raw_mv: Vec<f64> = preview_idx.iter().map(|&i| raw_mv[i]).collect();
    let preview_dig_mv: Vec<f64> = preview_idx.iter().map(|&i| digitized_mv[i]).collect();
    let preview_filt_mv: Vec<f64> = preview_idx.iter().map(|&i| filtered_mv[i]).collect();

    Ok(json!({
        "ok": true,
        "source_used": source_used,
        "polarity_inverted": polarity_inverted,
        "n_samples_total": t_ns.len(),
        "effective_f_s_mhz": eff_fs_hz * 1.0e-6,
        "adc": {
            "f_s_mhz": req.f_s_mhz,
            "n_bits": req.n_bits,
            "fsr_v": req.fsr_v,
            "lsb_mv": adc_lsb_mv,
            "ideal_snr_db": adc_art.metrics.ideal_snr_db,
            "theory_snr_db": adc_art.metrics.theory_snr_db,
            "analytic_fs_snr_db": adc_cfg.analytic_snr_db(ref_tone_hz),
            "analytic_fs_enob": adc_cfg.analytic_enob(ref_tone_hz),
            "measured_sinad_db": adc_art.metrics.measured_sinad_db,
            "measured_enob": adc_art.metrics.measured_enob,
            "residual_rms_mv": adc_art.metrics.residual_rms_v * 1.0e3,
            "clipped_fraction": adc_art.clipped_fraction,
        },
        "dsp": {
            "filter_kind": req.filter_kind,
            "trigger_kind": req.trigger_kind,
            "blr_enabled": req.blr_enabled,
            "effective_threshold_mv": eff_threshold_mv,
            "filtered_noise_rms_mv": filtered_noise_rms_mv,
            "filtered_peak_mv": filt_peak_mv,
            "fixed_point_max_diff_mv": fixed_point_max_diff_mv,
            "n_triggers_raw": trig_idx_int.len(),
            "n_triggers_accepted": trigger_times_ns.len(),
            "n_pur_rejected": pur_rejected,
            "trigger_times_ns": trigger_times_ns,
        },
        "tdc": {
            "bin_width_ps": req.tdc_bin_width_ps,
            "n_codes": req.tdc_n_codes,
            "full_scale_ns": tdc_cfg.full_scale_range_ps() * 1.0e-3,
            "quant_rms_ps": tdc_quant_rms_ps,
            "dcfd_sigma_ps": dcfd_sigma_ps,
            "total_timing_rms_ps": t_std_ns * 1.0e3,
            "dnl_rms_lsb": dnl_rms,
        },
        "coinc": {
            "m_of_n": req.m_of_n,
            "n_channels": req.n_channels,
            "veto_enabled": req.veto_enabled,
            "n_input_hits": trig_report.n_input_hits,
            "n_after_deadtime": trig_report.n_after_deadtime,
            "n_accepted": trig_report.accepted.len(),
            "n_rejected_m_of_n": trig_report.n_rejected_m_of_n,
            "n_rejected_veto": trig_report.n_rejected_veto,
            "per_channel_counts": trig_report.per_channel_counts,
            "analytic_observed_rate_hz": analytic_obs_rate_hz,
        },
        "waveforms": {
            "t_ns": preview_t_ns,
            "raw_mv": preview_raw_mv,
            "digitized_mv": preview_dig_mv,
            "filtered_mv": preview_filt_mv,
            "trigger_times_ns": trigger_times_ns,
        },
        "energy_hist": {
            "bin_centers_mv": e_centers,
            "counts": e_counts,
            "mean_mv": e_mean_mv,
            "std_mv": e_std_mv,
            "fwhm_pct": e_fwhm_pct,
            "n_entries": energy_samples_mv.len(),
        },
        "time_hist": {
            "bin_centers_ns": t_centers_ns,
            "counts": t_counts,
            "mean_ns": t_mean_ns,
            "std_ns": t_std_ns,
            "n_entries": quantized_times_ns.len(),
        }
    }))
}
