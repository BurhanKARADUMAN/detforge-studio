//! `df-daq` — DAQ / digital-signal-processing core.
//!
//! Models a generic ADC digitizer chain:
//! - sampling rate `f_s` (10 MSPS .. 5 GSPS), bit depth `N` (8..=16),
//!   full-scale range `FSR` (input span mapped to `2**N` codes);
//! - thermal (analog, pre-quantizer) and quantization noise;
//! - integral/differential nonlinearity (INL/DNL) transfer-code distortion;
//! - clock (aperture) jitter, modeled as Gaussian sampling-time error whose
//!   effect grows with signal slew rate and frequency;
//! - saturation / clipping at the rails;
//! - first-order analog anti-aliasing pre-filter before sampling.
//!
//! The [`tdc`] module adds the timing side: TDC bin width (LSB)
//! 5 ps..1 ns, code-density DNL/INL tables, multi-hit dead time,
//! inter-channel deskew, and a hardware-style M-of-N + veto trigger engine.
//!
//! Analytic reference quantities follow the textbook ADC formulas:
//! - `SNR_dB = 6.02 * N + 1.76` (ideal full-scale sine),
//! - `SNR_jitter_dB = -20 * log10(2 * pi * f_in * t_j)` (aperture jitter),
//! - `SNR_total = 10 * log10(P_sig / (delta^2/12 + sigma_thermal^2 + P_sig*(2*pi*f_in*t_j)^2))`,
//!   with `delta = FSR / 2**N` the LSB step,
//! - `ENOB = (SINAD_dB - 1.76) / 6.02`.
//!
//! All public entry points are panic-free: invalid configuration is reported
//! through `DqError` (`Result`), never through `unwrap`/`panic`.

use df_core::rng::Rng;
use serde::{Deserialize, Serialize};

/// Crate error type (string payload; kept simple, no new dependencies).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DqError(pub String);

impl std::fmt::Display for DqError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for DqError {}

/// Result alias used across the crate.
pub type Result<T> = std::result::Result<T, DqError>;

/// Sampling-rate bounds accepted by [`AdcConfig`]: 10 MSPS .. 5 GSPS.
pub const F_S_MIN_HZ: f64 = 10.0e6;
/// Upper sampling-rate bound (5 GSPS).
pub const F_S_MAX_HZ: f64 = 5.0e9;
/// Minimum bit depth.
pub const N_BITS_MIN: u32 = 8;
/// Maximum bit depth.
pub const N_BITS_MAX: u32 = 16;

/// ADC configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdcConfig {
    /// Sampling frequency in Hz (validated to [`F_S_MIN_HZ`, `F_S_MAX_HZ`]).
    pub f_s_hz: f64,
    /// Bit depth, validated to [`N_BITS_MIN`, `N_BITS_MAX`].
    pub n_bits: u32,
    /// Full-scale input range (span between negative and positive rail), in
    /// volts. Must be > 0.
    pub fsr_v: f64,
    /// Input offset in volts, added to the signal before quantization: the
    /// quantizer treats the input as `v_in + input_offset_v` relative to the
    /// negative rail. A bipolar signal centered on 0 V spanning the full FSR
    /// uses `input_offset_v = fsr_v / 2` (0 V then maps to mid-scale).
    /// Default 0 (unipolar input, 0 V at the negative rail).
    pub input_offset_v: f64,
    /// Input-referred RMS thermal noise of the analog front end, in volts.
    /// Must be >= 0.
    pub thermal_noise_rms_v: f64,
    /// RMS aperture (sampling-clock) jitter, in seconds. Must be >= 0.
    pub aperture_jitter_s: f64,
    /// Analog anti-aliasing pre-filter one-pole cutoff in Hz. `None` disables
    /// filtering (pure sampling). Must be > 0 when set.
    pub anti_alias_cutoff_hz: Option<f64>,
    /// INL code distortion coefficients, applied to the ideal transfer curve
    /// as a low-order polynomial in code fraction. Default: no distortion.
    pub inl_coeffs: Vec<f64>,
    /// DNL code-width perturbation, expressed as a relative RMS code-width
    /// error. Default 0 (perfectly uniform codes).
    pub dnl_relative_rms: f64,
}

impl Default for AdcConfig {
    fn default() -> Self {
        Self {
            f_s_hz: 100.0e6,
            n_bits: 12,
            fsr_v: 2.0,
            input_offset_v: 0.0,
            thermal_noise_rms_v: 0.0,
            aperture_jitter_s: 0.0,
            anti_alias_cutoff_hz: None,
            inl_coeffs: Vec::new(),
            dnl_relative_rms: 0.0,
        }
    }
}

impl AdcConfig {
    /// Validate configuration. Returns `Err` with a descriptive message.
    pub fn validate(&self) -> Result<()> {
        if !(self.f_s_hz.is_finite() && self.f_s_hz >= F_S_MIN_HZ && self.f_s_hz <= F_S_MAX_HZ) {
            return Err(DqError(format!(
                "f_s_hz {} outside [{} Hz, {} Hz]",
                self.f_s_hz, F_S_MIN_HZ, F_S_MAX_HZ
            )));
        }
        if !(N_BITS_MIN..=N_BITS_MAX).contains(&self.n_bits) {
            return Err(DqError(format!(
                "n_bits {} outside [{}, {}]",
                self.n_bits, N_BITS_MIN, N_BITS_MAX
            )));
        }
        if !(self.fsr_v.is_finite() && self.fsr_v > 0.0) {
            return Err(DqError(format!(
                "fsr_v {} must be finite and > 0",
                self.fsr_v
            )));
        }
        if !self.input_offset_v.is_finite() {
            return Err(DqError(format!(
                "input_offset_v {} must be finite",
                self.input_offset_v
            )));
        }
        if !(self.thermal_noise_rms_v.is_finite() && self.thermal_noise_rms_v >= 0.0) {
            return Err(DqError(format!(
                "thermal_noise_rms_v {} must be finite and >= 0",
                self.thermal_noise_rms_v
            )));
        }
        if !(self.aperture_jitter_s.is_finite() && self.aperture_jitter_s >= 0.0) {
            return Err(DqError(format!(
                "aperture_jitter_s {} must be finite and >= 0",
                self.aperture_jitter_s
            )));
        }
        if let Some(fc) = self.anti_alias_cutoff_hz {
            if !(fc.is_finite() && fc > 0.0) {
                return Err(DqError(format!(
                    "anti_alias_cutoff_hz {} must be finite and > 0",
                    fc
                )));
            }
        }
        if self.inl_coeffs.iter().any(|c| !c.is_finite()) {
            return Err(DqError("inl_coeffs must contain finite values".into()));
        }
        if !(self.dnl_relative_rms.is_finite() && self.dnl_relative_rms >= 0.0) {
            return Err(DqError(format!(
                "dnl_relative_rms {} must be finite and >= 0",
                self.dnl_relative_rms
            )));
        }
        Ok(())
    }

    /// LSB step size in volts: `delta = FSR / 2**N`.
    /// Clamps `n_bits` defensively to `[1, 62]` so unvalidated configs never panic.
    pub fn lsb_v(&self) -> f64 {
        let n = self.n_bits.clamp(1, 62);
        self.fsr_v / (1u64 << n) as f64
    }

    /// Ideal (quantization-limited) SNR in dB for a full-scale sine:
    /// `6.02 * N + 1.76`.
    pub fn ideal_snr_db(&self) -> f64 {
        6.02 * self.n_bits as f64 + 1.76
    }

    /// Analytic full-scale sine SNR in dB combining quantization (`delta^2/12`),
    /// input-referred thermal noise (`thermal_noise_rms_v^2`), and aperture
    /// jitter (`P_sig * (2*pi*f_in_hz*aperture_jitter_s)^2`).
    pub fn analytic_snr_db(&self, f_in_hz: f64) -> f64 {
        if !(self.fsr_v.is_finite() && self.fsr_v > 0.0) {
            return f64::NEG_INFINITY;
        }
        let p_sig = self.fsr_v * self.fsr_v / 8.0;
        let delta = self.lsb_v();
        let p_q = delta * delta / 12.0;
        let p_th = if self.thermal_noise_rms_v.is_finite() && self.thermal_noise_rms_v >= 0.0 {
            self.thermal_noise_rms_v * self.thermal_noise_rms_v
        } else {
            return f64::NEG_INFINITY;
        };
        let p_jit = if f_in_hz.is_finite()
            && f_in_hz > 0.0
            && self.aperture_jitter_s.is_finite()
            && self.aperture_jitter_s > 0.0
        {
            let w_tj = 2.0 * std::f64::consts::PI * f_in_hz * self.aperture_jitter_s;
            p_sig * w_tj * w_tj
        } else {
            0.0
        };
        let p_noise = p_q + p_th + p_jit;
        if !(p_noise.is_finite() && p_noise > 0.0) {
            return f64::INFINITY;
        }
        10.0 * (p_sig / p_noise).log10()
    }

    /// Analytic ENOB for a full-scale sine at `f_in_hz` derived from
    /// [`AdcConfig::analytic_snr_db`].
    pub fn analytic_enob(&self, f_in_hz: f64) -> f64 {
        enob_from_sinad(self.analytic_snr_db(f_in_hz))
    }
}

/// Quantization of a real-valued input voltage to an ideal N-bit ADC code
/// with round-half-to-even (mid-tread) transfer and rail clipping. Returns an
/// integer code in `[0, 2**n_bits)`.
///
/// `voltage_v` is measured relative to the negative rail (i.e. 0 V is the
/// bottom of the FSR). Code `k` covers the bin `[(k - 0.5)*delta,
/// (k + 0.5)*delta)`; the bottom bin absorbs everything below the negative
/// rail and the top bin everything at or above the positive rail. Non-finite
/// inputs map to code 0 (defensive; callers should filter NaN upstream).
pub fn quantize(cfg: &AdcConfig, voltage_v: f64) -> u32 {
    let lsb = cfg.lsb_v();
    if !(lsb.is_finite() && lsb > 0.0) {
        return 0;
    }
    let n = cfg.n_bits.clamp(1, 31);
    // Mid-tread transfer: code k is centered at (k + 0.5) * delta, so the
    // decision boundary between codes k-1 and k sits at k * delta.
    let x = voltage_v / lsb;
    let mut code = if x.is_finite() {
        x.round_ties_even() as i64
    } else {
        0
    };
    let max_code = (1i64 << n) - 1;
    code = code.clamp(0, max_code);
    code as u32
}

/// Dequantize a code back to the ideal bin-center voltage (mid-rail to
/// mid-rail), in volts relative to the negative rail.
pub fn dequantize(cfg: &AdcConfig, code: u32) -> f64 {
    let lsb = cfg.lsb_v();
    (code as f64 + 0.5) * lsb
}

/// Static transfer-curve distortion (INL/DNL model).
///
/// The ideal transfer is a uniform comb; INL bends it with a low-order
/// polynomial in normalized code, DNL adds a per-code random code-width
/// error. This function returns the *effective input voltage* (relative to
/// the negative rail) that a given ideal code corresponds to after applying
/// the configured distortion, so the caller can invert as needed. For
/// simulation purposes the forward distortion is applied in
/// [`AdcSimulator::run`].
pub fn inl_in_code(cfg: &AdcConfig, code: u32) -> f64 {
    // Normalized position of the code center in (0, 1).
    let n = cfg.n_bits.clamp(1, 62);
    let x = (code as f64 + 0.5) / (1u64 << n) as f64;
    let mut bend = 0.0;
    for (i, c) in cfg.inl_coeffs.iter().enumerate() {
        // Polynomial term in (2x - 1).
        bend += c * (2.0 * x - 1.0).powf((i + 2) as f64);
    }
    cfg.fsr_v * bend
}

/// One acquired ADC trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdcArtifact {
    /// Quantized codes (as sampled).
    pub codes: Vec<u32>,
    /// Dequantized bin-center voltages after post-processing.
    pub samples_v: Vec<f64>,
    /// Fraction of samples clipped at either rail (0..1).
    pub clipped_fraction: f64,
    /// Measured metrics (see [`Metrics`]).
    pub metrics: Metrics,
}

/// Measured / analytic metric bundle for a digitized trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    /// Analytic ideal SNR for the configured bit depth, dB (`6.02N + 1.76`).
    pub ideal_snr_db: f64,
    /// Quantization-limited theoretical SNR given input RMS noise, dB.
    pub theory_snr_db: f64,
    /// Measured SINAD in dB from the acquired trace (signal vs. noise+distortion).
    pub measured_sinad_db: f64,
    /// Measured ENOB derived from measured SINAD: `(SINAD - 1.76) / 6.02`.
    pub measured_enob: f64,
    /// Measured RMS noise of the residual (trace - ideal reconstruction), volts.
    pub residual_rms_v: f64,
    /// Measured code histogram nonuniformity indicator: RMS of normalized
    /// DNL computed from the trace code histogram, in LSB. 0 => perfectly
    /// uniform histogram for a full code range sweep.
    pub measured_dnl_lsb_rms: f64,
    /// Clipped fraction of samples at the rails.
    pub clipped_fraction: f64,
}

/// ADC behavioral simulator: applies anti-alias pre-filter, aperture jitter,
/// thermal noise, static INL/DNL transfer distortion, quantization with
/// clipping, and computes metrics.
#[derive(Debug, Clone)]
pub struct AdcSimulator {
    cfg: AdcConfig,
    /// Static code transition boundaries `[0.0, ..., fsr_v]` of length `2^N + 1`
    /// when `dnl_relative_rms > 0.0`; empty when DNL is disabled.
    dnl_edges: Vec<f64>,
}

impl AdcSimulator {
    /// Create a simulator; validates configuration eagerly and builds any
    /// static DNL transition-threshold table deterministically.
    pub fn new(cfg: AdcConfig) -> Result<Self> {
        cfg.validate()?;
        let dnl_edges = build_dnl_edges(&cfg);
        Ok(Self { cfg, dnl_edges })
    }

    /// The configuration in use.
    pub fn config(&self) -> &AdcConfig {
        &self.cfg
    }

    /// Forward INL voltage offset (in volts) applied at a rail-referenced
    /// voltage `rel_v` prior to quantization. Zero when `inl_coeffs` is empty.
    pub fn inl_offset_v(&self, rel_v: f64) -> f64 {
        if self.cfg.inl_coeffs.is_empty() || !rel_v.is_finite() {
            return 0.0;
        }
        let u = (rel_v / self.cfg.fsr_v).clamp(0.0, 1.0);
        let t = 2.0 * u - 1.0;
        let mut bend = 0.0;
        for (i, &c) in self.cfg.inl_coeffs.iter().enumerate() {
            bend += c * t.powi((i + 2) as i32);
        }
        self.cfg.fsr_v * bend
    }

    /// RMS of the static per-code DNL table, in LSB (`0.0` when DNL is disabled).
    pub fn dnl_table_rms_lsb(&self) -> f64 {
        if self.dnl_edges.len() < 2 {
            return 0.0;
        }
        let lsb = self.cfg.lsb_v();
        if !(lsb.is_finite() && lsb > 0.0) {
            return 0.0;
        }
        let n = self.dnl_edges.len() - 1;
        let mut acc = 0.0;
        for win in self.dnl_edges.windows(2) {
            let dnl = (win[1] - win[0]) / lsb - 1.0;
            acc += dnl * dnl;
        }
        (acc / n as f64).sqrt()
    }

    /// Quantize a rail-referenced voltage `rel_v`, applying configured static
    /// INL and DNL distortion before rail-clamped digitization.
    fn quantize_rel(&self, rel_v: f64) -> u32 {
        let distorted = rel_v + self.inl_offset_v(rel_v);
        if self.dnl_edges.is_empty() {
            return quantize(&self.cfg, distorted);
        }
        if !distorted.is_finite() || distorted <= 0.0 {
            return 0;
        }
        let n_codes = 1usize << self.cfg.n_bits.clamp(1, 20);
        if distorted >= self.cfg.fsr_v {
            return (n_codes - 1) as u32;
        }
        let idx = self.dnl_edges.partition_point(|&e| e <= distorted);
        idx.saturating_sub(1).min(n_codes - 1) as u32
    }

    /// Apply the one-pole analog anti-alias pre-filter to a time series
    /// sampled at `f_s`. Returns the filtered series (input is cloned when
    /// no filter is configured).
    pub fn apply_anti_alias_filter(&self, x: &[f64]) -> Vec<f64> {
        match self.cfg.anti_alias_cutoff_hz {
            None => x.to_vec(),
            Some(fc) => {
                let dt = 1.0 / self.cfg.f_s_hz;
                // One-pole discrete low-pass: y[n] = y[n-1] + a*(x[n] - y[n-1])
                let a = dt / (dt + 1.0 / (2.0 * std::f64::consts::PI * fc));
                let mut y = Vec::with_capacity(x.len());
                let mut prev = x.first().copied().filter(|v| v.is_finite()).unwrap_or(0.0);
                for &v in x {
                    if v.is_finite() {
                        prev = prev + a * (v - prev);
                    }
                    y.push(if prev.is_finite() { prev } else { 0.0 });
                }
                y
            }
        }
    }

    /// Digitize one analog input value (in volts, absolute; the configured
    /// `input_offset_v` is added before quantization, see [`AdcConfig`]).
    /// Applies static INL/DNL distortion when configured and returns the
    /// clipped quantized code.
    pub fn digitize(&self, voltage_v: f64) -> u32 {
        self.quantize_rel(voltage_v + self.cfg.input_offset_v)
    }

    /// Full acquisition: given an input voltage series `x` sampled at the
    /// configured `f_s` (e.g. an ideal sine from [`sampled_sine`]), apply
    /// pre-filter + aperture jitter + thermal noise + INL/DNL + quantization
    /// and return the artifact.
    ///
    /// `tone_hz` is the fundamental frequency of the intended input signal,
    /// used for the measured-SINAD metric (must be a valid frequency or the
    /// metric falls back gracefully). Aperture jitter adds Gaussian
    /// sampling-time error `N(0, aperture_jitter_s)`, implemented via 4-point
    /// cubic Lagrange interpolation (falling back to linear at record edges).
    pub fn run(&self, x: &[f64], tone_hz: f64, rng: &mut Rng) -> AdcArtifact {
        let filtered = self.apply_anti_alias_filter(x);

        // Aperture jitter: convert time jitter to fractional-sample offsets and
        // interpolate the (filtered) input.
        let sigma_samples = self.cfg.aperture_jitter_s * self.cfg.f_s_hz;
        let mut pre_q = Vec::with_capacity(filtered.len());
        let jitter_active = sigma_samples > 0.0 && filtered.len() >= 2;
        for (n, &v) in filtered.iter().enumerate() {
            let sampled = if !jitter_active || !v.is_finite() {
                if v.is_finite() {
                    v
                } else {
                    0.0
                }
            } else {
                let t_off = rng.next_normal(0.0, sigma_samples);
                let pos = (n as f64 + t_off).clamp(0.0, (filtered.len() - 1) as f64);
                cubic_or_linear_interp(&filtered, pos)
            };
            pre_q.push(sampled);
        }

        self.digitize_trace(x, &pre_q, tone_hz, rng)
    }

    /// Full acquisition from a continuous-time analog waveform `signal_fn(t_s)`:
    /// evaluates `signal_fn` directly at jittered sampling instants
    /// `t_n = n / f_s + N(0, aperture_jitter_s)` (avoiding discrete
    /// interpolation bias near Nyquist), then applies anti-alias filtering
    /// (if configured), thermal noise, INL/DNL, rail clipping, and quantization.
    pub fn run_sampled_fn<F>(
        &self,
        n_samples: usize,
        tone_hz: f64,
        signal_fn: F,
        rng: &mut Rng,
    ) -> AdcArtifact
    where
        F: Fn(f64) -> f64,
    {
        let dt_nom = 1.0 / self.cfg.f_s_hz;
        let jitter_s = self.cfg.aperture_jitter_s;
        let mut x_nom = Vec::with_capacity(n_samples);
        let mut x_jit = Vec::with_capacity(n_samples);
        for n in 0..n_samples {
            let t_nom = n as f64 * dt_nom;
            let v_nom = signal_fn(t_nom);
            x_nom.push(if v_nom.is_finite() { v_nom } else { 0.0 });
            let v_jit = if jitter_s > 0.0 {
                let dt = rng.next_normal(0.0, jitter_s);
                let v = signal_fn(t_nom + dt);
                if v.is_finite() {
                    v
                } else {
                    0.0
                }
            } else if v_nom.is_finite() {
                v_nom
            } else {
                0.0
            };
            x_jit.push(v_jit);
        }
        let pre_q = self.apply_anti_alias_filter(&x_jit);
        self.digitize_trace(&x_nom, &pre_q, tone_hz, rng)
    }

    /// Shared quantization, thermal noise, INL/DNL, clipping, and metric
    /// computation stage for an already sampled/jittered trace `pre_q`.
    fn digitize_trace(
        &self,
        reference_x: &[f64],
        pre_q: &[f64],
        tone_hz: f64,
        rng: &mut Rng,
    ) -> AdcArtifact {
        let offset = self.cfg.input_offset_v;
        let thermal_rms = self.cfg.thermal_noise_rms_v;
        let mut codes = Vec::with_capacity(pre_q.len());
        let mut n_clipped = 0usize;
        for &v in pre_q {
            let noisy = if thermal_rms > 0.0 && v.is_finite() {
                v + rng.next_normal(0.0, thermal_rms)
            } else {
                v
            };
            let rel = noisy + offset;
            let rel_distorted = rel + self.inl_offset_v(rel);
            if noisy.is_finite() && (rel_distorted < 0.0 || rel_distorted >= self.cfg.fsr_v) {
                n_clipped += 1;
            }
            codes.push(self.quantize_rel(rel));
        }
        let clipped_fraction = if codes.is_empty() {
            0.0
        } else {
            n_clipped as f64 / codes.len() as f64
        };

        // Dequantized samples.
        let samples_v: Vec<f64> = codes.iter().map(|&c| dequantize(&self.cfg, c)).collect();

        // Metrics.
        let ideal_snr_db = self.cfg.ideal_snr_db();
        let theory_snr_db = self.theory_snr_db_at(reference_x, tone_hz);
        let measured_sinad_db = self.measured_sinad_db_at(&samples_v, tone_hz);
        let measured_enob = enob_from_sinad(measured_sinad_db);
        let residual_rms_v = self.residual_rms(reference_x, &samples_v);
        let measured_dnl_lsb_rms = self.code_histogram_dnl_rms(&codes);

        AdcArtifact {
            codes,
            samples_v,
            clipped_fraction,
            metrics: Metrics {
                ideal_snr_db,
                theory_snr_db,
                measured_sinad_db,
                measured_enob,
                residual_rms_v,
                measured_dnl_lsb_rms,
                clipped_fraction,
            },
        }
    }

    /// Quantization-limited theoretical SNR (dB) for the *given* input series:
    /// signal power vs. `sigma_thermal^2 + delta^2/12`.
    /// Returns `-inf`-free value: if input is empty or all-zero, returns the
    /// ideal SNR (degenerate but non-panicking).
    pub fn theory_snr_db(&self, x: &[f64]) -> f64 {
        self.theory_snr_db_at(x, 0.0)
    }

    /// Theoretical SNR (dB) for the *given* input series at tone frequency
    /// `f_in_hz`: signal power vs. `sigma_thermal^2 + delta^2/12 + P_sig*(2*pi*f_in*t_j)^2`.
    pub fn theory_snr_db_at(&self, x: &[f64], f_in_hz: f64) -> f64 {
        let sig_var = mean_square(x);
        let delta = self.cfg.lsb_v();
        if sig_var.is_nan() || sig_var <= 0.0 {
            return self.cfg.ideal_snr_db();
        }
        let jitter_var = if f_in_hz.is_finite() && f_in_hz > 0.0 && self.cfg.aperture_jitter_s > 0.0
        {
            let w_tj = 2.0 * std::f64::consts::PI * f_in_hz * self.cfg.aperture_jitter_s;
            sig_var * w_tj * w_tj
        } else {
            0.0
        };
        let noise_var = self.cfg.thermal_noise_rms_v.powi(2) + delta * delta / 12.0 + jitter_var;
        if noise_var <= 0.0 {
            return f64::INFINITY;
        }
        10.0 * (sig_var / noise_var).log10()
    }

    /// Measured SINAD (dB) of an acquired trace.
    ///
    /// Method: least-squares fit of the trace to a DC offset plus a sinusoid
    /// at `f_hz` (normal equations; coherent when `f_hz` divides `f_s`, i.e.
    /// an integer number of cycles in the record). Returns
    /// `10*log10(P_signal / P_residual)` where the residual power is the
    /// leftover after removing the fitted fundamental (quantization noise +
    /// harmonics + jitter-induced distortion). For an undistorted full-scale
    /// sine this converges to the quantization-limited SNR `6.02N + 1.76` as
    /// the record length grows.
    pub fn measured_sinad_db_at(&self, samples_v: &[f64], f_hz: f64) -> f64 {
        if samples_v.is_empty() {
            return f64::NEG_INFINITY;
        }
        let n = samples_v.len() as f64;
        // Finite-sample masks.
        let mut sum_v = 0.0;
        let mut cnt = 0usize;
        for &v in samples_v {
            if v.is_finite() {
                sum_v += v;
                cnt += 1;
            }
        }
        let mean = if cnt > 0 { sum_v / cnt as f64 } else { 0.0 };

        // Fit basis cos/sin at the fundamental. The phase per sample is
        // w = 2*pi*f_hz/f_s; computing w*k in floating point loses phase
        // accuracy at large k (100 MHz / 8 is not a power of two), so use
        // the exact integer ratio p/q = f_hz/f_s (reduced) and an exact
        // integer-step rotation recurrence when q is small.
        // The input tone's phase at sample k is w*k with w = 2*pi*f_hz/f_s.
        // Compute w*k accurately: when f_hz/f_s reduces to a small rational
        // p/q, use the exact integer-step rotation recurrence (floating-point
        // w*k loses phase at large k because e.g. 100 MHz/8 is not a power of
        // two). Otherwise evaluate directly.
        let w = 2.0 * std::f64::consts::PI * f_hz / self.cfg.f_s_hz;
        let rot = exact_rotation(f_hz, self.cfg.f_s_hz);

        // Accumulators for the design matrix [1, cos(wk), sin(wk)].
        let (mut s_c, mut s_s) = (0.0f64, 0.0f64);
        let (mut ss_cc, mut ss_cs, mut ss_ss) = (0.0f64, 0.0f64, 0.0f64);
        let (mut sy_c, mut sy_s, mut sy_1) = (0.0f64, 0.0f64, 0.0f64);
        let mut c = 1.0f64;
        let mut s = 0.0f64;
        for (k, &v) in samples_v.iter().enumerate() {
            if k > 0 {
                if let Some((cr, ci)) = rot {
                    let nc = c * cr - s * ci;
                    let ns = c * ci + s * cr;
                    c = nc;
                    s = ns;
                } else {
                    c = (w * k as f64).cos();
                    s = (w * k as f64).sin();
                }
            }
            let v = if v.is_finite() { v } else { mean };
            s_c += c;
            s_s += s;
            ss_cc += c * c;
            ss_cs += c * s;
            ss_ss += s * s;
            sy_c += v * c;
            sy_s += v * s;
            sy_1 += v;
        }
        // Solve the 3x3 symmetric system (offset, cos, sin coefficients).
        let m = [[n, s_c, s_s], [s_c, ss_cc, ss_cs], [s_s, ss_cs, ss_ss]];
        let b = [sy_1, sy_c, sy_s];
        let coef = match solve3(&m, &b) {
            Some(c) => c,
            None => return f64::NEG_INFINITY,
        };
        // Signal and residual power via a direct second pass over the same
        // basis: sig_var = mean((yhat - ybar)^2), res_var = mean((y - yhat)^2).
        // Computing the powers directly (instead of the closed form A^2/2,
        // which assumes an integer number of cycles in the record) keeps the
        // decomposition exact for any record length / tone frequency.
        let mut sig_acc = 0.0;
        let mut res_acc = 0.0;
        {
            let mut c = 1.0f64;
            let mut s = 0.0f64;
            for (k, &v) in samples_v.iter().enumerate() {
                if k > 0 {
                    if let Some((cr, ci)) = rot {
                        let nc = c * cr - s * ci;
                        let ns = c * ci + s * cr;
                        c = nc;
                        s = ns;
                    } else {
                        c = (w * k as f64).cos();
                        s = (w * k as f64).sin();
                    }
                }
                let v = if v.is_finite() { v } else { mean };
                let yhat = coef[0] + coef[1] * c + coef[2] * s;
                let d_fit = yhat - mean;
                let d_res = v - yhat;
                sig_acc += d_fit * d_fit;
                res_acc += d_res * d_res;
            }
        }
        let n_f = samples_v.len() as f64;
        let sig_var = sig_acc / n_f;
        let res_var = res_acc / n_f;
        if sig_var.is_nan() || sig_var <= 0.0 {
            return f64::NEG_INFINITY;
        }
        if res_var.is_nan() || res_var <= 0.0 {
            return f64::INFINITY;
        }
        10.0 * (sig_var / res_var).log10()
    }

    /// RMS residual between rail-referenced input (`x + input_offset_v`) and
    /// dequantized trace `y` (volts).
    fn residual_rms(&self, x: &[f64], y: &[f64]) -> f64 {
        if x.len() != y.len() || x.is_empty() {
            return 0.0;
        }
        let offset = self.cfg.input_offset_v;
        let mut acc = 0.0;
        for (&xi, &yi) in x.iter().zip(y.iter()) {
            let a = if xi.is_finite() { xi + offset } else { offset };
            let b = if yi.is_finite() { yi } else { offset };
            let d = a - b;
            acc += d * d;
        }
        (acc / x.len() as f64).sqrt()
    }

    /// RMS DNL (in LSB) from the empirical code histogram of a trace:
    /// `DNL_k = (count_k / mean_count - 1)`, RMS over codes with nonzero
    /// mean expectation heuristic (codes present in histogram). A perfectly
    /// uniform full-range sweep yields ~0.
    fn code_histogram_dnl_rms(&self, codes: &[u32]) -> f64 {
        if codes.is_empty() {
            return 0.0;
        }
        let n_codes = 1usize << self.cfg.n_bits.clamp(1, 20);
        let mut hist = vec![0u64; n_codes];
        for &c in codes {
            if let Some(slot) = hist.get_mut(c as usize) {
                *slot += 1;
            }
        }
        let present: Vec<usize> = hist
            .iter()
            .enumerate()
            .filter(|(_, &h)| h > 0)
            .map(|(i, _)| i)
            .collect();
        if present.len() < 2 {
            return 0.0;
        }
        let mean = codes.len() as f64 / present.len() as f64;
        if mean <= 0.0 {
            return 0.0;
        }
        let mut acc = 0.0;
        for &i in &present {
            let dnl = hist[i] as f64 / mean - 1.0;
            acc += dnl * dnl;
        }
        (acc / present.len() as f64).sqrt()
    }
}

/// Build deterministic static DNL transition boundaries `[0.0, ..., fsr_v]`
/// (length `2^N + 1`). Returns an empty vec when `dnl_relative_rms == 0.0`.
fn build_dnl_edges(cfg: &AdcConfig) -> Vec<f64> {
    if !(cfg.dnl_relative_rms.is_finite() && cfg.dnl_relative_rms > 0.0) {
        return Vec::new();
    }
    let n_codes = 1usize << cfg.n_bits.clamp(1, 20);
    let seed =
        0xD1A0_0000_0000_0001u64 ^ ((cfg.n_bits as u64) << 32) ^ cfg.dnl_relative_rms.to_bits();
    let mut rng = Rng::new(seed);
    let mut widths = Vec::with_capacity(n_codes);
    let mut sum_w = 0.0;
    for _ in 0..n_codes {
        // Clamp individual code widths to [0.05, 5.0] LSB to preserve strict
        // monotonicity and prevent negative or missing-code boundary inversions.
        let w = (1.0 + rng.next_normal(0.0, cfg.dnl_relative_rms)).clamp(0.05, 5.0);
        widths.push(w);
        sum_w += w;
    }
    let scale = cfg.fsr_v / sum_w;
    let mut edges = Vec::with_capacity(n_codes + 1);
    let mut acc = 0.0;
    edges.push(0.0);
    for w in widths {
        acc += w * scale;
        edges.push(acc);
    }
    if let Some(last) = edges.last_mut() {
        *last = cfg.fsr_v;
    }
    edges
}

/// 4-point cubic Lagrange interpolation at fractional sample index `pos`,
/// falling back gracefully to linear interpolation near record boundaries.
fn cubic_or_linear_interp(y: &[f64], pos: f64) -> f64 {
    let len = y.len();
    if len == 0 {
        return 0.0;
    }
    if len == 1 {
        return if y[0].is_finite() { y[0] } else { 0.0 };
    }
    let pos = pos.clamp(0.0, (len - 1) as f64);
    let i0 = (pos.floor() as usize).min(len - 2);
    let u = pos - i0 as f64;
    if i0 >= 1 && i0 + 2 < len {
        let y0 = y[i0 - 1];
        let y1 = y[i0];
        let y2 = y[i0 + 1];
        let y3 = y[i0 + 2];
        if y0.is_finite() && y1.is_finite() && y2.is_finite() && y3.is_finite() {
            let l0 = -u * (u - 1.0) * (u - 2.0) / 6.0;
            let l1 = (u + 1.0) * (u - 1.0) * (u - 2.0) / 2.0;
            let l2 = -(u + 1.0) * u * (u - 2.0) / 2.0;
            let l3 = (u + 1.0) * u * (u - 1.0) / 6.0;
            return l0 * y0 + l1 * y1 + l2 * y2 + l3 * y3;
        }
    }
    let a = if y[i0].is_finite() { y[i0] } else { 0.0 };
    let b = if y[i0 + 1].is_finite() {
        y[i0 + 1]
    } else {
        0.0
    };
    a * (1.0 - u) + b * u
}

/// Exact per-sample rotation `(cos w, sin w)` for `w = 2*pi*f_hz/f_s` when
/// the frequency ratio reduces to a small integer denominator `q = f_s/gcd`,
/// i.e. `f_hz/f_s = p/q`. Then a rotation by `w` per sample stays on the
/// unit grid to machine precision for record lengths up to ~q. Returns `None`
/// when the ratio is not representable as a small-integer fraction (caller
/// falls back to direct evaluation).
fn exact_rotation(f_hz: f64, f_s_hz: f64) -> Option<(f64, f64)> {
    if !(f_hz.is_finite() && f_s_hz.is_finite() && f_s_hz > 0.0) {
        return None;
    }
    // Normalize ratio into [0, 1) using the integer part first.
    let r = f_hz / f_s_hz;
    if !(r.is_finite()) {
        return None;
    }
    let r = r - r.floor();
    if r == 0.0 {
        return Some((1.0, 0.0)); // DC tone: constant basis handled by caller fit
    }
    // Continued-fraction rational approximation with bounded denominator.
    let mut h1 = 1u64;
    let mut h0 = 0u64;
    let mut k1 = 0u64;
    let mut k0 = 1u64;
    let mut x = r;
    for _ in 0..64 {
        let a = x.floor();
        let h2 = a * h1 as f64 + h0 as f64;
        let k2 = a * k1 as f64 + k0 as f64;
        let (h2, k2) = (h2 as u64, k2 as u64);
        if k2 > 4096 {
            break;
        }
        h0 = h1;
        h1 = h2;
        k0 = k1;
        k1 = k2;
        let frac = x - a;
        if frac < 1e-12 {
            break;
        }
        x = 1.0 / frac;
    }
    if k1 == 0 || k1 > 4096 {
        return None;
    }
    // Verify p/q reproduces the ratio to within 1e-12.
    let p = h1;
    let q = k1;
    if (p as f64 / q as f64 - r).abs() > 1e-12 {
        return None;
    }
    let w = 2.0 * std::f64::consts::PI * (p as f64 / q as f64);
    Some((w.cos(), w.sin()))
}

/// Solve a small symmetric positive system via Gaussian elimination with
/// partial pivoting. Returns `None` if the matrix is singular (all-zero
/// pivots) so callers can degrade gracefully instead of panicking.
fn solve3(m: &[[f64; 3]; 3], b: &[f64; 3]) -> Option<[f64; 3]> {
    let mut a = *m;
    let mut rhs = *b;
    for col in 0..3 {
        // Partial pivot.
        let mut pivot = col;
        for r in col + 1..3 {
            if a[r][col].abs() > a[pivot][col].abs() {
                pivot = r;
            }
        }
        if a[pivot][col].abs() <= f64::EPSILON {
            return None;
        }
        a.swap(col, pivot);
        rhs.swap(col, pivot);
        for r in col + 1..3 {
            let f = a[r][col] / a[col][col];
            for c in col..3 {
                a[r][c] -= f * a[col][c];
            }
            rhs[r] -= f * rhs[col];
        }
    }
    let mut x = [0.0; 3];
    for row in (0..3).rev() {
        let mut acc = rhs[row];
        for c in row + 1..3 {
            acc -= a[row][c] * x[c];
        }
        x[row] = acc / a[row][row];
    }
    if x.iter().all(|v| v.is_finite()) {
        Some(x)
    } else {
        None
    }
}

/// Mean-square of a slice, treating non-finite samples as 0.
fn mean_square(x: &[f64]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    let mut acc = 0.0;
    for &v in x {
        let v = if v.is_finite() { v } else { 0.0 };
        acc += v * v;
    }
    acc / x.len() as f64
}

/// Analytic ENOB from an SINAD figure: `(SINAD_dB - 1.76) / 6.02`.
pub fn enob_from_sinad(sinad_db: f64) -> f64 {
    (sinad_db - 1.76) / 6.02
}

/// Analytic ideal SNR (dB) for an N-bit ADC full-scale sine:
/// `6.02 * N + 1.76`. Returns NaN-free value for any input.
pub fn ideal_snr_db(n_bits: u32) -> f64 {
    6.02 * n_bits as f64 + 1.76
}

/// Analytic aperture-jitter-limited SNR (dB) for a sinusoid at frequency
/// `f_in_hz` sampled with RMS clock jitter `aperture_jitter_s`:
/// `-20 * log10(2 * pi * f_in_hz * aperture_jitter_s)`.
pub fn analytic_jitter_snr_db(f_in_hz: f64, aperture_jitter_s: f64) -> f64 {
    if !(f_in_hz.is_finite() && aperture_jitter_s.is_finite()) {
        return f64::NEG_INFINITY;
    }
    let prod = 2.0 * std::f64::consts::PI * f_in_hz.abs() * aperture_jitter_s.abs();
    if prod <= 0.0 {
        return f64::INFINITY;
    }
    -20.0 * prod.log10()
}

/// Analytic magnitude response (dB) of the single-pole analog anti-alias
/// low-pass filter at frequency `f_in_hz` with `-3 dB` cutoff `cutoff_hz`:
/// `-10 * log10(1 + (f_in_hz / cutoff_hz)^2)`.
pub fn anti_alias_gain_db(f_in_hz: f64, cutoff_hz: f64) -> f64 {
    if !(f_in_hz.is_finite() && cutoff_hz.is_finite() && cutoff_hz > 0.0) {
        return f64::NEG_INFINITY;
    }
    let ratio = f_in_hz / cutoff_hz;
    -10.0 * (1.0 + ratio * ratio).log10()
}

/// Generate a sampled sine wave of `n_samples` points at rate `f_s_hz` and
/// frequency `f_hz`, amplitude `amp_v` (peak), zero phase, referenced to 0 V
/// (bipolar: spans [-amp_v, +amp_v]).
///
/// The phase of sample `n` is computed as `2*pi*frac(n * f_hz/f_s)` with the
/// product reduced modulo 1 *before* the sine, so no phase error accumulates
/// with `n`. Panicking is impossible for any input; invalid rates return an
/// empty vec.
pub fn sampled_sine(n_samples: usize, f_s_hz: f64, f_hz: f64, amp_v: f64) -> Vec<f64> {
    if !(f_s_hz.is_finite() && f_s_hz > 0.0) || !(amp_v.is_finite()) || !(f_hz.is_finite()) {
        return Vec::new();
    }
    let r = f_hz / f_s_hz;
    if !r.is_finite() {
        return Vec::new();
    }
    let mut y = Vec::with_capacity(n_samples);
    for n in 0..n_samples {
        let cycles = r * n as f64;
        let frac = cycles - cycles.floor(); // [0, 1)
        y.push(amp_v * (2.0 * std::f64::consts::PI * frac).sin());
    }
    y
}

/// FPGA-style digital trigger and pulse-shaping filters:
/// trapezoidal (fixed- and floating-point), dCFD, CR-RC^n, moving average,
/// BLR, PUR, energy/PSD integration. See [`dsp`].
pub mod dsp;

/// TDC core (bin width 5 ps .. 1 ns, code-density DNL/INL, dead time,
/// deskew) and the multi-channel M-of-N + veto trigger engine.
pub mod tdc;

/// Laboratory list-mode (`event_id, t_ns, q_short, q_long, ch`) & digitizer
/// hardware bridge (HW.1): CAEN / DRS4 / Red Pitaya / DATA.2 importers,
/// waveform-to-list-mode extraction, and bounded streaming ring buffer.
pub mod bridge;

#[cfg(test)]
mod tests;
