//! PSD (pulse shape discrimination) for synthetic EJ-309 / CLYC pulses.
//!
//! Synthetic pulse model: a linear rise over `rise` samples, a flat top of
//! `flat_top` samples, a linear fall over `fall` samples (total main length
//! `main_len = rise + flat_top + fall`), followed by a tail
//! `tail_amp * exp(-(t - main_len) / tail_tau)` for `t >= main_len`.
//!
//! Load quantities are trapezoidal integrals (`dt = 1`) of the absolute
//! trace: `Q_total = trapz(|v|)` over the whole trace and
//! `Q_tail = trapz(|v|)` over the tail region (`t >= main_len`). The load
//! comparison is `Q_tail / Q_total`; the Figure of Merit is the same ratio.
//!
//! The zero crossing time is the first downward crossing of the CFD
//! signal `s(t) = CFD_FRACTION * v(t) - v(t - delay)`, with `delay =
//! rise`. `s(t) > 0` before the crossing and `s(t) <= 0` after it.

pub const CFD_FRACTION: f64 = 0.5;

/// Synthetic pulse shape parameters (sample units).
pub struct PulseShapeParams {
    pub name: &'static str,
    pub rise: f64,
    pub flat_top: f64,
    pub fall: f64,
    pub tail_tau: f64,
    pub tail_amp: f64,
    pub amplitude: f64,
}

impl PulseShapeParams {
    /// Total main (rise + flat_top + fall) length in samples.
    pub fn main_len(&self) -> f64 {
        self.rise + self.flat_top + self.fall
    }
}

/// EJ-309 prototype shape.
pub static EJ309_PARAMS: PulseShapeParams = PulseShapeParams {
    name: "ej309",
    rise: 4.0,
    flat_top: 2.0,
    fall: 4.0,
    tail_tau: 10.0,
    tail_amp: 0.5,
    amplitude: 1.0,
};

/// CLYC prototype shape.
pub static CLYC_PARAMS: PulseShapeParams = PulseShapeParams {
    name: "clyc",
    rise: 2.0,
    flat_top: 2.0,
    fall: 2.0,
    tail_tau: 1.0,
    tail_amp: 0.05,
    amplitude: 1.0,
};

/// Look up a prototype by name.
pub fn source_params(name: &str) -> Option<&'static PulseShapeParams> {
    match name {
        "ej309" => Some(&EJ309_PARAMS),
        "clyc" => Some(&CLYC_PARAMS),
        _ => None,
    }
}

/// Trace length in samples: main length plus ~3 tail decay lengths + 2.
pub fn trace_len(p: &PulseShapeParams) -> usize {
    let m = p.main_len() as usize;
    let tail = ((3.0 * p.tail_tau).ceil() as usize) + 2;
    m + tail
}

/// Pulse value at sample time `t` (integer times in synthetic traces).
pub fn pulse_value_at(p: &PulseShapeParams, t: f64) -> f64 {
    if t < 0.0 {
        return 0.0;
    }
    let a = p.amplitude;
    let m = p.main_len();
    if t < m {
        if t < p.rise {
            a * (t / p.rise)
        } else if t < p.rise + p.flat_top {
            a
        } else {
            a * ((m - t) / p.fall)
        }
    } else {
        p.tail_amp * (-((t - m) / p.tail_tau)).exp()
    }
}

/// Synthetic trace of `n` samples (sample index = time).
pub fn synthetic_trace(p: &PulseShapeParams, n: usize) -> Vec<f64> {
    (0..n).map(|t| pulse_value_at(p, t as f64)).collect()
}

/// Trapezoidal integral (dt = 1) of `|v|`.
fn trapz_abs(v: &[f64]) -> f64 {
    if v.len() < 2 {
        return 0.0;
    }
    v.windows(2).map(|w| (w[0].abs() + w[1].abs()) * 0.5).sum()
}

/// Pulse load: total charge and tail charge.
#[derive(Debug, Clone, PartialEq)]
pub struct PulseLoad {
    pub q_total: f64,
    pub q_tail: f64,
}

impl PulseLoad {
    /// Load comparison: `Q_tail / Q_total`.
    pub fn ratio(&self) -> f64 {
        if self.q_total > 0.0 {
            self.q_tail / self.q_total
        } else {
            0.0
        }
    }
    /// Legacy alias for single-pulse `Q_tail / Q_total`.
    /// Note: For ensemble neutron/gamma separation Figure of Merit, use [`separation_fom`].
    pub fn fom(&self) -> f64 {
        self.ratio()
    }
}

/// Subtract baseline estimated as the mean of the first `baseline_samples` samples.
pub fn baseline_subtract(trace: &[f64], baseline_samples: usize) -> Vec<f64> {
    if trace.is_empty() || baseline_samples == 0 {
        return trace.to_vec();
    }
    let k = baseline_samples.min(trace.len());
    let base = trace[..k].iter().sum::<f64>() / k as f64;
    trace.iter().map(|&v| v - base).collect()
}

/// Charge-comparison PSD on a real or synthetic waveform relative to its peak sample `p`:
/// integrates `|v|` over `[p - pre_peak, p + tail_end_offset]` for `q_total` and
/// `[p + tail_start_offset, p + tail_end_offset]` for `q_tail`.
pub fn charge_comparison_window(
    trace: &[f64],
    pre_peak: usize,
    tail_start_offset: usize,
    tail_end_offset: usize,
) -> Option<PulseLoad> {
    if trace.len() < 2 || tail_start_offset >= tail_end_offset {
        return None;
    }
    let mut peak_idx = 0usize;
    let mut peak_val = f64::NEG_INFINITY;
    for (i, &v) in trace.iter().enumerate() {
        if !v.is_finite() {
            return None;
        }
        if v > peak_val {
            peak_val = v;
            peak_idx = i;
        }
    }
    let m0 = peak_idx.saturating_sub(pre_peak);
    let m1 = (peak_idx + tail_start_offset).min(trace.len() - 1);
    let m2 = (peak_idx + tail_end_offset + 1).min(trace.len());
    if m2 <= m0 + 1 || m2 <= m1 + 1 {
        return None;
    }
    let q_total = trapz_abs(&trace[m0..m2]);
    let q_tail = trapz_abs(&trace[m1..m2]);
    Some(PulseLoad { q_total, q_tail })
}

/// Standard neutron-gamma PSD Figure of Merit:
/// `FoM = |mu_n - mu_g| / (FWHM_n + FWHM_g)`, with `FWHM = 2.3548200450309493 * sigma`.
/// Returns `None` if either class has fewer than 2 finite values or total FWHM is zero.
pub fn separation_fom(neutron_values: &[f64], gamma_values: &[f64]) -> Option<f64> {
    const FWHM_FACTOR: f64 = 2.354_820_045_030_949_3;
    fn mean_std(xs: &[f64]) -> Option<(f64, f64)> {
        if xs.len() < 2 || xs.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let n = xs.len() as f64;
        let mu = xs.iter().sum::<f64>() / n;
        let var = xs.iter().map(|&v| (v - mu) * (v - mu)).sum::<f64>() / (n - 1.0);
        Some((mu, var.sqrt()))
    }
    let (mu_n, sd_n) = mean_std(neutron_values)?;
    let (mu_g, sd_g) = mean_std(gamma_values)?;
    let denom = FWHM_FACTOR * (sd_n + sd_g);
    if denom <= 0.0 {
        return None;
    }
    Some((mu_n - mu_g).abs() / denom)
}

/// Split a trace into total and tail regions at `main_len`.
pub fn pulse_loads(trace: &[f64], main_len: f64) -> PulseLoad {
    let q_total = trapz_abs(trace);
    let start = (main_len as usize).min(trace.len());
    let q_tail = if start < trace.len() {
        trapz_abs(&trace[start..])
    } else {
        0.0
    };
    PulseLoad { q_total, q_tail }
}

/// Metrics of one synthetic pulse.
#[derive(Debug, Clone, PartialEq)]
pub struct PulseShapeMetrics {
    pub load: PulseLoad,
    pub zero_crossing_time: f64,
}

impl PulseShapeMetrics {
    /// Load comparison `Q_tail / Q_total`.
    pub fn tail_ratio(&self) -> f64 {
        self.load.ratio()
    }
    /// Figure of Merit (identical to the tail ratio).
    pub fn fom(&self) -> f64 {
        self.load.fom()
    }
}

/// Linearly interpolated trace value at time `t`; 0 before the trace.
fn value_at(trace: &[f64], t: f64) -> f64 {
    if trace.is_empty() || t < 0.0 {
        return 0.0;
    }
    if t >= trace.len() as f64 - 1.0 {
        return trace[trace.len() - 1];
    }
    let i = t as usize;
    let f = t - i as f64;
    trace[i] + (trace[i + 1] - trace[i]) * f
}

/// First downward zero crossing of the CFD signal
/// `s(t) = fraction * v(t) - v(t - delay)`.
///
/// Returns the crossing time in sample units (interpolated between the two
/// bracketing samples), or `NaN` if the signal never crosses.
pub fn cfd_zero_crossing_time(trace: &[f64], delay: f64, fraction: f64) -> f64 {
    if trace.len() < 2 {
        return f64::NAN;
    }
    let n = trace.len();
    let s: Vec<f64> = (0..n)
        .map(|i| fraction * value_at(trace, i as f64) - value_at(trace, i as f64 - delay))
        .collect();
    for i in 1..n {
        if s[i - 1] > 0.0 && s[i] <= 0.0 {
            if s[i] == s[i - 1] {
                return (i - 1) as f64;
            }
            let u = s[i - 1] / (s[i - 1] - s[i]);
            return (i - 1) as f64 + u;
        }
    }
    f64::NAN
}

/// Analyze a synthetic trace (built from `params`) and derive its metrics.
pub fn analyze_pulse(trace: &[f64], params: &PulseShapeParams) -> PulseShapeMetrics {
    let load = pulse_loads(trace, params.main_len());
    let zero_crossing_time = cfd_zero_crossing_time(trace, params.rise, CFD_FRACTION);
    PulseShapeMetrics {
        load,
        zero_crossing_time,
    }
}
