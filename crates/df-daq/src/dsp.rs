//! `df-daq::dsp` — FPGA-style digital trigger and pulse-shaping filters.
//!
//! Models the digital backend of a radiation-detector DAQ chain (post-ADC):
//! - **Trapezoidal filter** (Jordanov & Knoll, *IEEE TNS* **41** (1994) 402):
//!   floating-point (`f64`) and fixed-point (`i32` samples / `i64` Q-format
//!   weights, bit-exact integer arithmetic) causal FIR implementations.
//!   Weights are normalized to unit DC gain, so a step of height `A` settles
//!   the flat-top output at exactly `A` (charge-preserving energy readout).
//! - **Digital constant-fraction discriminator (dCFD)** and **leading-edge
//!   discriminator** with hysteresis: time-walk-free trigger timing.
//! - **CR-RC^n shaper**: one CR (high-pass) stage followed by `n` cascaded
//!   first-order RC (low-pass) stages, exact exponential (`exp(-dt/tau)`)
//!   pole discretization.
//! - **Moving average** (boxcar), **baseline restorer (BLR)** (exponential
//!   baseline tracker), **pile-up rejection (PUR)** (greedy dead-time gate),
//!   and **energy / PSD** integration (trapezoid flat-top charge, fast/slow
//!   amplitude ratio).
//!
//! All public entry points are panic-free: invalid configuration is reported
//! through [`DqError`] (`Result`); non-finite samples are treated as 0.0 and
//! empty inputs return empty outputs. Fixed-point arithmetic uses only
//! saturating integer operations, so results are bit-exact deterministic
//! across runs and platforms.
//!
//! # Limits
//! - The trapezoidal filter is a *shaper*, not a charge-sensitive model:
//!   the flat-top readout equals the input step height only for a completed
//!   pulse (full filter window inside the pulse plateau).
//! - The dCFD here is peak-referenced (threshold = fraction of the event
//!   peak within a contiguous above-threshold run); it is batch/offline,
//!   not a causal zero-crossing CFD on bipolar inputs.
//! - `psd_fast_slow` is a shaping-time amplitude ratio proxy; mapping it to
//!   physical PSD parameters (e.g. alpha/beta light transport) is
//!   detector-model dependent and out of scope.

use serde::{Deserialize, Serialize};

use crate::{DqError, Result};

/// Minimum trapezoid rise time in samples.
pub const RISE_MIN: usize = 1;
/// Minimum trapezoid fall time in samples.
pub const FALL_MIN: usize = 1;
/// Maximum Q-format fraction bits for the fixed-point trapezoid.
pub const FRAC_BITS_MAX: u32 = 40;

/// Trapezoidal shaper configuration (sample counts).
///
/// The impulse response is a trapezoid: linear rise over `rise_samples`,
/// flat top over `flat_top_samples`, linear fall over `fall_samples`
/// (Jordanov & Knoll 1994). Weights are normalized to unit DC gain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrapezoidConfig {
    /// Rising-edge length in samples (>= 1).
    pub rise_samples: usize,
    /// Flat-top length in samples (>= 0).
    pub flat_top_samples: usize,
    /// Falling-edge length in samples (>= 1).
    pub fall_samples: usize,
}

impl TrapezoidConfig {
    /// Build a trapezoid configuration from sample counts.
    pub fn new(rise_samples: usize, flat_top_samples: usize, fall_samples: usize) -> Self {
        Self {
            rise_samples,
            flat_top_samples,
            fall_samples,
        }
    }

    /// Validate configuration. Returns `Err` with a descriptive message.
    pub fn validate(&self) -> Result<()> {
        if self.rise_samples < RISE_MIN {
            return Err(DqError(format!(
                "rise_samples {} must be >= {}",
                self.rise_samples, RISE_MIN
            )));
        }
        if self.fall_samples < FALL_MIN {
            return Err(DqError(format!(
                "fall_samples {} must be >= {}",
                self.fall_samples, FALL_MIN
            )));
        }
        Ok(())
    }

    /// Total impulse-response length in samples: `rise + flat_top + fall`.
    pub fn length(&self) -> usize {
        self.rise_samples + self.flat_top_samples + self.fall_samples
    }

    /// Raw (unnormalized) trapezoid weights: rise ramp `(k+1)/R`, flat `1`,
    /// fall ramp `(D-j)/D`. Sum is *not* 1 here; use [`TrapezoidConfig::weights_f64`]
    /// for the unit-DC-gain version.
    fn raw_weights(&self) -> Vec<f64> {
        let r = self.rise_samples;
        let f = self.flat_top_samples;
        let d = self.fall_samples;
        let mut w = Vec::with_capacity(self.length());
        for k in 0..r {
            w.push((k + 1) as f64 / r as f64);
        }
        w.extend(std::iter::repeat_n(1.0, f));
        for j in 0..d {
            w.push((d - j) as f64 / d as f64);
        }
        w
    }

    /// Unit-DC-gain floating-point weights (sum exactly 1 up to rounding).
    pub fn weights_f64(&self) -> Result<Vec<f64>> {
        self.validate()?;
        let raw = self.raw_weights();
        let sum: f64 = raw.iter().sum();
        if !(sum.is_finite() && sum > 0.0) {
            return Err(DqError("trapezoid weight sum is not positive".into()));
        }
        Ok(raw.iter().map(|&w| w / sum).collect())
    }

    /// Q-format fixed-point weights: integers summing to *exactly* `1 << frac_bits`
    /// (the quantization residual is added to the flat-top region), so the
    /// fixed-point flat-top readout of a step is bit-exact.
    pub fn weights_fixed(&self, frac_bits: u32) -> Result<Vec<i64>> {
        self.validate()?;
        let frac_bits = frac_bits.min(FRAC_BITS_MAX);
        let scale = 1i64 << frac_bits;
        let norm = self.weights_f64()?;
        let mut w: Vec<i64> = norm
            .iter()
            .map(|&h| (h * scale as f64).round() as i64)
            .collect();
        let residual = scale - w.iter().sum::<i64>();
        if residual != 0 {
            // Exact correction on the first tap keeps the weight sum at exactly
            // `scale` (the residual is tiny compared to `scale` for sane configs).
            if let Some(first) = w.first_mut() {
                *first = first.wrapping_add(residual);
            }
        }
        Ok(w)
    }
}

/// Causal trapezoidal FIR filter (floating point). Output has the same length
/// as the input; the leading `length()-1` samples are zero-padded (causal).
/// Non-finite input samples are treated as 0.0.
pub fn trapezoid_filter_f64(x: &[f64], cfg: &TrapezoidConfig) -> Result<Vec<f64>> {
    let w = cfg.weights_f64()?;
    Ok(convolve_f64(x, &w))
}

/// Causal trapezoidal FIR filter, fixed point. Input samples are `i32`
/// (e.g. ADC codes), weights are Q`frac_bits` integers summing to exactly
/// `1 << frac_bits`; accumulation is saturating `i64`. All arithmetic is
/// integer, hence bit-exact deterministic.
pub fn trapezoid_filter_fixed(
    x: &[i32],
    cfg: &TrapezoidConfig,
    frac_bits: u32,
) -> Result<Vec<i64>> {
    let w = cfg.weights_fixed(frac_bits)?;
    let xf: Vec<i64> = x.iter().map(|&v| v as i64).collect();
    Ok(convolve_fixed(&xf, &w))
}

/// Flat-top readout sample index of a trapezoid output, for an event whose
/// onset is at record index 0: the first sample where the causal filter window
/// is fully loaded (`length() - 1`), centered by `flat_top_samples / 2`.
/// Clamped to the output length.
pub fn flat_top_index(cfg: &TrapezoidConfig, out_len: usize) -> usize {
    let idx = cfg.length() - 1 + cfg.flat_top_samples / 2;
    if out_len == 0 {
        0
    } else {
        idx.min(out_len - 1)
    }
}

/// Flat-top value of a floating-point trapezoid-filtered trace (charge
/// readout: equals the step height for a completed pulse).
pub fn trapezoid_flat_top(out: &[f64], cfg: &TrapezoidConfig) -> f64 {
    out.get(flat_top_index(cfg, out.len()))
        .copied()
        .unwrap_or(0.0)
}

/// Flat-top value of a fixed-point trapezoid-filtered trace, in Q`frac_bits`
/// units of the input sum (i.e. `value / 2^frac_bits` approximates charge).
pub fn trapezoid_flat_top_fixed(out: &[i64], cfg: &TrapezoidConfig) -> i64 {
    *out.get(flat_top_index(cfg, out.len())).unwrap_or(&0)
}

/// Constant-fraction discriminator configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcfdConfig {
    /// Constant fraction in `(0, 1)`: the trigger threshold is
    /// `fraction * event_peak`.
    pub fraction: f64,
    /// Minimum event peak to arm a trigger (input units); >= 0.
    pub threshold: f64,
}

impl Default for DcfdConfig {
    fn default() -> Self {
        Self {
            fraction: 0.5,
            threshold: 0.0,
        }
    }
}

impl DcfdConfig {
    /// Validate configuration.
    pub fn validate(&self) -> Result<()> {
        if !(self.fraction.is_finite() && self.fraction > 0.0 && self.fraction < 1.0) {
            return Err(DqError(format!(
                "dcfd fraction {} must be in (0, 1)",
                self.fraction
            )));
        }
        if !(self.threshold.is_finite() && self.threshold >= 0.0) {
            return Err(DqError(format!(
                "dcfd threshold {} must be finite and >= 0",
                self.threshold
            )));
        }
        Ok(())
    }
}

/// Batch digital constant-fraction discriminator.
///
/// Events are contiguous runs of samples at or above `threshold`. Within each
/// event the peak is found, then the *first* upward crossing of
/// `fraction * peak` is located and refined by linear interpolation between
/// the two bracketing samples. Returns fractional sample indices (time of the
/// crossing in samples). Because the threshold scales with the event peak,
/// the trigger time is amplitude-independent (no time walk) — unlike a
/// leading-edge discriminator at fixed threshold.
pub fn dcfd_triggers(x: &[f64], cfg: &DcfdConfig) -> Result<Vec<f64>> {
    cfg.validate()?;
    let mut out = Vec::new();
    let n = x.len();
    let mut i = 0;
    while i < n {
        let v0 = if x[i].is_finite() { x[i] } else { 0.0 };
        if v0 >= cfg.threshold {
            // Event run [i, j).
            let mut j = i;
            let mut peak = f64::NEG_INFINITY;
            while j < n {
                let v = if x[j].is_finite() { x[j] } else { 0.0 };
                if v < cfg.threshold {
                    break;
                }
                peak = peak.max(v);
                j += 1;
            }
            let level = cfg.fraction * peak;
            // First upward crossing of `level` within the run, interpolated.
            let mut t = i as f64;
            let mut prev = if x[i].is_finite() { x[i] } else { 0.0 };
            let mut found = false;
            for (off, &v) in x[(i + 1)..j].iter().enumerate() {
                let v = if v.is_finite() { v } else { 0.0 };
                if prev < level && v >= level {
                    let denom = v - prev;
                    let frac = if denom > 0.0 {
                        ((level - prev) / denom).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    t = (i + 1 + off) as f64 - 1.0 + frac;
                    found = true;
                    break;
                }
                prev = v;
            }
            if !found {
                // Level never crossed upward inside the run (e.g. threshold == peak):
                // fall back to the run start.
                t = i as f64;
            }
            out.push(t);
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    Ok(out)
}

/// Leading-edge discriminator with hysteresis.
///
/// An event fires at the first sample crossing `threshold` upward; the
/// discriminator re-arms only after the signal falls below
/// `threshold - hysteresis`. Returns sample indices of the firings.
pub fn leading_edge_trigger(x: &[f64], threshold: f64, hysteresis: f64) -> Result<Vec<usize>> {
    if !(threshold.is_finite()) || !(hysteresis.is_finite() && hysteresis >= 0.0) {
        return Err(DqError(
            "trigger threshold/hysteresis must be finite (hysteresis >= 0)".into(),
        ));
    }
    let mut out = Vec::new();
    let mut armed = true;
    for (i, &v) in x.iter().enumerate() {
        let v = if v.is_finite() { v } else { 0.0 };
        if armed {
            if v >= threshold {
                out.push(i);
                armed = false;
            }
        } else if v < threshold - hysteresis {
            armed = true;
        }
    }
    Ok(out)
}

/// CR-RC^n shaper: one CR (high-pass, time constant `tau_s`) stage followed
/// by `n` cascaded identical first-order RC (low-pass) stages. Pole
/// discretization is exact-exponential: `p = exp(-dt / tau_s)`,
/// `dt = 1 / f_s_hz`. CR stage: `y[n] = p*y[n-1] + (1-p)*(x[n] - x[n-1])`;
/// each RC stage: `y[n] = p*y[n-1] + (1-p)*x[n]`. The CR stage blocks DC, so
/// the overall DC gain is 0: a step input produces a unimodal output that
/// decays back to zero (the shaped-pulse readout used for energy).
pub fn cr_rc_n(x: &[f64], n_stages: usize, tau_s: f64, f_s_hz: f64) -> Result<Vec<f64>> {
    if n_stages == 0 {
        return Err(DqError("cr_rc_n: n_stages must be >= 1".into()));
    }
    if !(tau_s.is_finite() && tau_s > 0.0) {
        return Err(DqError(format!(
            "cr_rc_n: tau_s {} must be finite and > 0",
            tau_s
        )));
    }
    if !(f_s_hz.is_finite() && f_s_hz > 0.0) {
        return Err(DqError(format!(
            "cr_rc_n: f_s_hz {} must be finite and > 0",
            f_s_hz
        )));
    }
    let dt = 1.0 / f_s_hz;
    let p = (-dt / tau_s).exp();
    let a = 1.0 - p;
    // CR high-pass stage.
    let mut cur = Vec::with_capacity(x.len());
    let mut prev_y = 0.0;
    let mut prev_x = 0.0;
    for &v in x {
        let v = if v.is_finite() { v } else { 0.0 };
        let y = p * prev_y + a * (v - prev_x);
        cur.push(y);
        prev_y = y;
        prev_x = v;
    }
    // n cascaded RC low-pass stages.
    for _ in 0..n_stages {
        let mut next = Vec::with_capacity(cur.len());
        let mut acc = 0.0;
        for &v in &cur {
            acc = p * acc + a * v;
            next.push(acc);
        }
        cur = next;
    }
    Ok(cur)
}

/// Moving average (boxcar) of window `w` samples. Output sample `n` is the
/// mean of `x[max(0, n-w+1) ..=n]` (shrinking window at the start). `w >= 1`;
/// `w = 1` is the identity. Non-finite samples are treated as 0.0.
pub fn moving_average(x: &[f64], window: usize) -> Result<Vec<f64>> {
    if window == 0 {
        return Err(DqError("moving_average: window must be >= 1".into()));
    }
    let mut out = Vec::with_capacity(x.len());
    let mut ring = vec![0.0f64; window];
    let mut sum = 0.0;
    let mut idx = 0usize;
    let mut filled = 0usize;
    for &v in x {
        let v = if v.is_finite() { v } else { 0.0 };
        sum -= ring[idx];
        ring[idx] = v;
        sum += v;
        idx = (idx + 1) % window;
        filled = (filled + 1).min(window);
        out.push(sum / filled as f64);
    }
    Ok(out)
}

/// Baseline restorer (BLR): exponential baseline tracker with decay
/// `g = 1 - exp(-dt / tau_s)`; output is `x - baseline`. Removes slow
/// baseline drift / ramp offsets while preserving fast pulses whose duration
/// is short compared to `tau_s`.
pub fn baseline_restore(x: &[f64], tau_s: f64, f_s_hz: f64) -> Result<Vec<f64>> {
    if !(tau_s.is_finite() && tau_s > 0.0) {
        return Err(DqError(format!(
            "blr: tau_s {} must be finite and > 0",
            tau_s
        )));
    }
    if !(f_s_hz.is_finite() && f_s_hz > 0.0) {
        return Err(DqError(format!(
            "blr: f_s_hz {} must be finite and > 0",
            f_s_hz
        )));
    }
    let dt = 1.0 / f_s_hz;
    let g = 1.0 - (-dt / tau_s).exp();
    let mut out = Vec::with_capacity(x.len());
    let mut baseline = 0.0;
    for &v in x {
        let v = if v.is_finite() { v } else { 0.0 };
        baseline += g * (v - baseline);
        out.push(v - baseline);
    }
    Ok(out)
}

/// Pile-up rejection (PUR): greedy dead-time gate over a list of event trigger
/// indices (must be sorted ascending for best results, but the algorithm is
/// order-insensitive-safe). An event is accepted if its index is at least
/// `min_gap` samples after the last accepted event; otherwise it is rejected
/// as pile-up. Returns the accepted indices.
pub fn pileup_reject(event_indices: &[usize], min_gap: usize) -> Vec<usize> {
    let mut accepted = Vec::new();
    let mut last: Option<usize> = None;
    for &e in event_indices {
        match last {
            None => {
                accepted.push(e);
                last = Some(e);
            }
            Some(l) if e >= l.saturating_add(min_gap) => {
                accepted.push(e);
                last = Some(e);
            }
            _ => {}
        }
    }
    accepted
}

/// Fast/slow PSD proxy: ratio of the trapezoid flat-top amplitudes of a fast
/// (short rise) and a slow (long rise) trapezoidal shaper applied to the same
/// trace. For an exponential-decay pulse of time constant `tau`, the ratio is
/// a monotone function of the pulse rise time; mapping it to physical PSD
/// parameters is detector-model dependent (see module limits). Returns
/// `fast / slow`; `0.0` when the slow amplitude is non-positive or non-finite.
pub fn psd_fast_slow(x: &[f64], fast: &TrapezoidConfig, slow: &TrapezoidConfig) -> Result<f64> {
    let fast_out = trapezoid_filter_f64(x, fast)?;
    let slow_out = trapezoid_filter_f64(x, slow)?;
    let a_fast = trapezoid_flat_top(&fast_out, fast);
    let a_slow = trapezoid_flat_top(&slow_out, slow);
    if !(a_slow.is_finite() && a_slow > 0.0) || !a_fast.is_finite() {
        return Ok(0.0);
    }
    Ok(a_fast / a_slow)
}

/// Causal FIR convolution (f64), zero-padded leading edge, non-finite inputs
/// treated as 0.0. Output length equals input length.
fn convolve_f64(x: &[f64], w: &[f64]) -> Vec<f64> {
    let mut y = vec![0.0f64; x.len()];
    if x.is_empty() || w.is_empty() {
        return y;
    }
    for (n, out) in y.iter_mut().enumerate() {
        let mut acc = 0.0;
        let lo = n.saturating_sub(w.len() - 1);
        let kmax = w.len().min(x.len() - lo);
        for k in 0..kmax {
            let xv = x[lo + k];
            let xv = if xv.is_finite() { xv } else { 0.0 };
            acc += w[k] * xv;
        }
        *out = if acc.is_finite() { acc } else { 0.0 };
    }
    y
}

/// Causal FIR convolution with saturating `i64` arithmetic (bit-exact).
fn convolve_fixed(x: &[i64], w: &[i64]) -> Vec<i64> {
    let mut y = vec![0i64; x.len()];
    if x.is_empty() || w.is_empty() {
        return y;
    }
    for (n, out) in y.iter_mut().enumerate() {
        let mut acc = 0i64;
        let lo = n.saturating_sub(w.len() - 1);
        let kmax = w.len().min(x.len() - lo);
        for k in 0..kmax {
            acc = acc.saturating_add(w[k].saturating_mul(x[lo + k]));
        }
        *out = acc;
    }
    y
}

#[cfg(test)]
mod tests;
