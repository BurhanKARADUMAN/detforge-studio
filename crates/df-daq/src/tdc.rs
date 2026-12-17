//! `df-daq::tdc` — TDC (time-to-digital converter) core plus the
//! multi-channel trigger / coincidence engine for muon-detector readouts.
//!
//! Contents:
//! - [`TdcConfig`]: TDC bin width (LSB) validated to 5 ps .. 1 ns, ring-code
//!   mapping time -> code -> time, full-scale range;
//! - code-density DNL/INL tables for the TDC transfer curve
//!   ([`code_density_dnl`], [`code_density_inl`], [`histogram_codes`]);
//! - multi-hit dead time: analytic observed rates for the non-paralyzable and
//!   paralyzable models ([`nonparalyzable_observed_rate_hz`],
//!   [`paralyzable_observed_rate_hz`]) and a hit-list filter
//!   ([`apply_deadtime_nonparalyzable`]);
//! - inter-channel skew correction ([`deskew_channels`]);
//! - hardware-style `M-of-N` coincidence trigger with veto logic
//!   ([`CoincTriggerConfig`], [`run_trigger`]).
//!
//! All public entry points are panic-free: invalid configuration is reported
//! through [`DqError`] (`Result`), never through `unwrap`/`panic`. NaN/Inf
//! inputs are rejected by validation rather than silently propagated.

use crate::{DqError, Result};
use serde::{Deserialize, Serialize};

/// Minimum TDC bin width (LSB) in picoseconds: 5 ps.
pub const TDC_BIN_WIDTH_MIN_PS: f64 = 5.0;
/// Maximum TDC bin width (LSB) in picoseconds: 1 ns.
pub const TDC_BIN_WIDTH_MAX_PS: f64 = 1000.0;
/// Minimum number of ring codes.
pub const TDC_CODES_MIN: u64 = 2;
/// Maximum number of ring codes (keeps histograms / tables bounded).
pub const TDC_CODES_MAX: u64 = 1 << 20;

/// TDC configuration: converts continuous time (ps) to a ring code and back.
///
/// Mapping (Euclidean, so negative times wrap correctly):
/// `code = floor((t_ps - start_time_ps) / bin_width_ps) mod n_codes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TdcConfig {
    /// Bin width (LSB) in picoseconds, validated to
    /// `[TDC_BIN_WIDTH_MIN_PS, TDC_BIN_WIDTH_MAX_PS]` (5 ps .. 1 ns).
    pub bin_width_ps: f64,
    /// Number of codes in the ring, validated to
    /// `[TDC_CODES_MIN, TDC_CODES_MAX]`. Full scale = `bin_width_ps * n_codes`.
    pub n_codes: u64,
    /// Time origin (in ps) that maps to code 0. May be negative.
    pub start_time_ps: f64,
}

impl Default for TdcConfig {
    fn default() -> Self {
        Self {
            bin_width_ps: 50.0,
            n_codes: 1024,
            start_time_ps: 0.0,
        }
    }
}

impl TdcConfig {
    /// Validate the configuration. Returns `Err` listing every violation.
    pub fn validate(&self) -> Result<()> {
        let mut errs: Vec<String> = Vec::new();
        if !self.bin_width_ps.is_finite()
            || self.bin_width_ps < TDC_BIN_WIDTH_MIN_PS
            || self.bin_width_ps > TDC_BIN_WIDTH_MAX_PS
        {
            errs.push(format!(
                "bin_width_ps must be finite and within [{TDC_BIN_WIDTH_MIN_PS}, {TDC_BIN_WIDTH_MAX_PS}] ps, got {}",
                self.bin_width_ps
            ));
        }
        if self.n_codes < TDC_CODES_MIN || self.n_codes > TDC_CODES_MAX {
            errs.push(format!(
                "n_codes must be within [{TDC_CODES_MIN}, {TDC_CODES_MAX}], got {}",
                self.n_codes
            ));
        }
        if !self.start_time_ps.is_finite() {
            errs.push(format!(
                "start_time_ps must be finite, got {}",
                self.start_time_ps
            ));
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(DqError(errs.join("; ")))
        }
    }

    /// Full-scale time range of one ring revolution, in picoseconds.
    pub fn full_scale_range_ps(&self) -> f64 {
        self.bin_width_ps * self.n_codes as f64
    }

    /// Map a time (ps) to its ring code. Panics only on an invalid config;
    /// call [`TdcConfig::validate`] first (as [`histogram_codes`] does).
    pub fn time_to_code(&self, t_ps: f64) -> u64 {
        let x = (t_ps - self.start_time_ps) / self.bin_width_ps;
        // Euclidean floor-mod keeps negative times inside the ring.
        let code = x.floor();
        let m = code.rem_euclid(self.n_codes as f64);
        m as u64
    }

    /// Center time (ps) represented by a ring code.
    pub fn code_to_time_center_ps(&self, code: u64) -> f64 {
        let c = code % self.n_codes.max(1);
        self.start_time_ps + (c as f64 + 0.5) * self.bin_width_ps
    }
}

/// Histogram of TDC ring codes for a set of hit times (ps).
///
/// Returns `n_codes` counts; non-finite hit times are an error (we do not
/// silently fold NaN into a bin).
pub fn histogram_codes(cfg: &TdcConfig, times_ps: &[f64]) -> Result<Vec<u64>> {
    cfg.validate()?;
    let mut counts = vec![0u64; cfg.n_codes as usize];
    for &t in times_ps {
        if !t.is_finite() {
            return Err(DqError(format!("hit time must be finite, got {t}")));
        }
        counts[cfg.time_to_code(t) as usize] += 1;
    }
    Ok(counts)
}

/// Differential non-linearity table from a code-density histogram:
/// `DNL[i] = counts[i] / mean_count - 1` with `mean_count = total / n_codes`.
///
/// For a perfectly uniform code distribution every entry is 0. A code that
/// never fires gives `DNL = -1`; a code receiving twice the mean gives `+1`.
pub fn code_density_dnl(counts: &[u64]) -> Vec<f64> {
    let total: u64 = counts.iter().sum();
    if counts.is_empty() || total == 0 {
        return vec![0.0; counts.len()];
    }
    let mean = total as f64 / counts.len() as f64;
    counts.iter().map(|&c| c as f64 / mean - 1.0).collect()
}

/// Integral non-linearity table from a code-density histogram:
/// `INL[0] = DNL[0]`, `INL[i] = INL[i-1] + DNL[i]` (cumulative DNL).
pub fn code_density_inl(counts: &[u64]) -> Vec<f64> {
    let dnl = code_density_dnl(counts);
    dnl.iter()
        .scan(0.0, |acc, &d| {
            *acc += d;
            Some(*acc)
        })
        .collect()
}

/// Analytic observed (recorded) rate for a non-paralyzable dead time:
/// `R_obs = R_true / (1 + R_true * tau)`. Loss fraction = `R_true*tau / (1 + R_true*tau)`.
pub fn nonparalyzable_observed_rate_hz(true_rate_hz: f64, dead_time_s: f64) -> f64 {
    let r = true_rate_hz.max(0.0);
    let tau = dead_time_s.max(0.0);
    r / (1.0 + r * tau)
}

/// Analytic observed (recorded) rate for a paralyzable dead time:
/// `R_obs = R_true * exp(-R_true * tau)`.
pub fn paralyzable_observed_rate_hz(true_rate_hz: f64, dead_time_s: f64) -> f64 {
    let r = true_rate_hz.max(0.0);
    let tau = dead_time_s.max(0.0);
    r * (-r * tau).exp()
}

/// Apply a non-paralyzable dead time to one channel's hit list (ps).
///
/// A hit is kept only if it arrives at least `dead_time_ps` after the last
/// kept hit (`t - t_last_kept < dead_time_ps` is rejected). Input order is
/// preserved; the returned indices refer to the original slice. An unsorted
/// input is sorted stably before filtering, so the filter is order-independent
/// in content.
pub fn apply_deadtime_nonparalyzable(times_ps: &[f64], dead_time_ps: f64) -> Vec<usize> {
    if dead_time_ps <= 0.0 || times_ps.is_empty() {
        return (0..times_ps.len()).collect();
    }
    let mut order: Vec<usize> = (0..times_ps.len()).collect();
    order.sort_by(|&a, &b| {
        times_ps[a]
            .partial_cmp(&times_ps[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut kept: Vec<usize> = Vec::with_capacity(order.len());
    let mut last_kept = f64::NEG_INFINITY;
    for &i in &order {
        let t = times_ps[i];
        if !t.is_finite() {
            continue;
        }
        if t - last_kept >= dead_time_ps {
            kept.push(i);
            last_kept = t;
        }
    }
    kept.sort_unstable();
    kept
}

/// Remove inter-channel skew (deskew): channel `c`'s hit times are shifted by
/// `-offsets_ps[c]`. `offsets_ps` holds the *measured* per-channel arrival-time
/// offsets (e.g. cable-length differences), so subtracting aligns the channels.
///
/// Validation: `offsets_ps.len() == channels_ps.len()`, all offsets finite.
pub fn deskew_channels(channels_ps: &[Vec<f64>], offsets_ps: &[f64]) -> Result<Vec<Vec<f64>>> {
    if offsets_ps.len() != channels_ps.len() {
        return Err(DqError(format!(
            "offsets_ps length {} != channels_ps length {}",
            offsets_ps.len(),
            channels_ps.len()
        )));
    }
    for (c, off) in offsets_ps.iter().enumerate() {
        if !off.is_finite() {
            return Err(DqError(format!(
                "offsets_ps[{c}] must be finite, got {off}"
            )));
        }
    }
    Ok(channels_ps
        .iter()
        .zip(offsets_ps.iter())
        .map(|(ch, &off)| ch.iter().map(|&t| t - off).collect())
        .collect())
}

/// Hardware-style `M-of-N` coincidence trigger with veto logic.
///
/// Semantics (documented so results are reproducible):
/// - each channel's hits pass through its own non-paralyzable dead time
///   ([`apply_deadtime_nonparalyzable`]) before triggering;
/// - events are formed greedily on the merged, time-sorted hit list: the first
///   surviving hit anchors an event; every hit with
///   `t_anchor <= t <= t_anchor + window_ns` joins that event (one-sided
///   window, like overlapping pulse stretcher outputs). Each hit participates
///   in at most one event (events never overlap);
/// - an event is accepted when the number of **distinct** channels among its
///   hits is `>= m_of_n`;
/// - veto: an accepted event is rejected when any veto channel has a hit within
///   `[t_anchor - veto_window_ns, t_anchor + veto_window_ns]` (two-sided,
///   inclusive bounds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoincTriggerConfig {
    /// Minimum number of distinct channels required for an event (1..=N).
    pub m_of_n: usize,
    /// Coincidence window in ns, one-sided from the event anchor, > 0.
    pub window_ns: f64,
    /// Channel indices whose hits veto an event. Empty = no veto.
    pub veto_channels: Vec<usize>,
    /// Veto half-window in ns (> 0 when `veto_channels` is non-empty).
    pub veto_window_ns: f64,
    /// Per-channel non-paralyzable dead time in ns; must be empty (no dead
    /// time) or exactly one entry per channel.
    pub per_channel_dead_time_ns: Vec<f64>,
}

impl CoincTriggerConfig {
    /// Convenience constructor: plain `M-of-N` with no veto and no dead time.
    pub fn new(m_of_n: usize, window_ns: f64) -> Self {
        Self {
            m_of_n,
            window_ns,
            veto_channels: Vec::new(),
            veto_window_ns: 0.0,
            per_channel_dead_time_ns: Vec::new(),
        }
    }

    /// Validate against a concrete channel count. Returns `Err` listing every
    /// violation.
    pub fn validate(&self, n_channels: usize) -> Result<()> {
        let mut errs: Vec<String> = Vec::new();
        if n_channels == 0 {
            errs.push("at least one channel is required".to_string());
        }
        if self.m_of_n < 1 || (n_channels > 0 && self.m_of_n > n_channels) {
            errs.push(format!(
                "m_of_n must be within [1, {n_channels}], got {}",
                self.m_of_n
            ));
        }
        if !self.window_ns.is_finite() || self.window_ns <= 0.0 {
            errs.push(format!(
                "window_ns must be finite and > 0, got {}",
                self.window_ns
            ));
        }
        if !self.veto_channels.is_empty() {
            if !self.veto_window_ns.is_finite() || self.veto_window_ns <= 0.0 {
                errs.push(format!(
                    "veto_window_ns must be finite and > 0 when veto_channels is non-empty, got {}",
                    self.veto_window_ns
                ));
            }
            for &c in &self.veto_channels {
                if c >= n_channels {
                    errs.push(format!("veto channel index {c} >= n_channels {n_channels}"));
                }
            }
        }
        if !self.per_channel_dead_time_ns.is_empty()
            && self.per_channel_dead_time_ns.len() != n_channels
        {
            errs.push(format!(
                "per_channel_dead_time_ns length {} != n_channels {n_channels}",
                self.per_channel_dead_time_ns.len()
            ));
        }
        for (c, &tau) in self.per_channel_dead_time_ns.iter().enumerate() {
            if !tau.is_finite() || tau < 0.0 {
                errs.push(format!(
                    "per_channel_dead_time_ns[{c}] must be finite and >= 0, got {tau}"
                ));
            }
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(DqError(errs.join("; ")))
        }
    }
}

/// One accepted coincidence event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerEvent {
    /// Event anchor time in ns (time of the first hit of the event).
    pub t_ns: f64,
    /// Sorted, deduplicated channel indices that fired within the window.
    pub channels: Vec<usize>,
}

/// Summary of [`run_trigger`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerReport {
    /// Accepted events in time order.
    pub accepted: Vec<TriggerEvent>,
    /// Total hits fed into the engine (before dead time).
    pub n_input_hits: usize,
    /// Hits surviving per-channel dead time.
    pub n_after_deadtime: usize,
    /// Time clusters rejected because fewer than `m_of_n` distinct channels fired.
    pub n_rejected_m_of_n: usize,
    /// Accepted clusters later rejected by veto logic.
    pub n_rejected_veto: usize,
    /// Per-channel hit counts after dead time (input order).
    pub per_channel_counts: Vec<usize>,
}

/// Run the `M-of-N` + veto trigger engine (semantics on [`CoincTriggerConfig`]).
pub fn run_trigger(channels_ns: &[Vec<f64>], cfg: &CoincTriggerConfig) -> Result<TriggerReport> {
    let n_channels = channels_ns.len();
    cfg.validate(n_channels)?;

    // 1. Per-channel dead time; gather surviving hits as (t, channel).
    let mut hits: Vec<(f64, usize)> = Vec::new();
    let mut per_channel_counts = vec![0usize; n_channels];
    for (c, ch) in channels_ns.iter().enumerate() {
        let tau = cfg.per_channel_dead_time_ns.get(c).copied().unwrap_or(0.0);
        for &i in &apply_deadtime_nonparalyzable(ch, tau) {
            hits.push((ch[i], c));
            per_channel_counts[c] += 1;
        }
    }
    let n_after_deadtime = hits.len();

    // Stable sort by time; ties keep channel order (deterministic).
    hits.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    // 2. Greedy one-sided event clustering.
    let mut accepted = Vec::new();
    let mut n_rejected_m_of_n = 0usize;
    let mut i = 0usize;
    while i < hits.len() {
        let t_anchor = hits[i].0;
        let t_end = t_anchor + cfg.window_ns;
        let mut channels: Vec<usize> = Vec::new();
        let mut j = i;
        while j < hits.len() && hits[j].0 <= t_end {
            let c = hits[j].1;
            if !channels.contains(&c) {
                channels.push(c);
            }
            j += 1;
        }
        if channels.len() >= cfg.m_of_n {
            channels.sort_unstable();
            accepted.push(TriggerEvent {
                t_ns: t_anchor,
                channels,
            });
        } else {
            n_rejected_m_of_n += 1;
        }
        i = j;
    }

    // 3. Veto: reject accepted events having a veto-channel hit within the
    //    two-sided veto window. Binary search on the sorted hit list.
    let n_rejected_veto = if cfg.veto_channels.is_empty() || n_channels == 0 {
        0
    } else {
        let mut rejected = 0usize;
        accepted.retain(|ev| {
            let lo = ev.t_ns - cfg.veto_window_ns;
            let hi = ev.t_ns + cfg.veto_window_ns;
            for &c in &cfg.veto_channels {
                if c >= n_channels {
                    continue; // validate() already rejected this case
                }
                let first = hits.partition_point(|h| h.0 < lo);
                let vetoed = hits[first..]
                    .iter()
                    .take_while(|h| h.0 <= hi)
                    .any(|h| h.1 == c);
                if vetoed {
                    rejected += 1;
                    return false;
                }
            }
            true
        });
        rejected
    };

    Ok(TriggerReport {
        accepted,
        n_input_hits: channels_ns.iter().map(|c| c.len()).sum(),
        n_after_deadtime,
        n_rejected_m_of_n,
        n_rejected_veto,
        per_channel_counts,
    })
}

#[cfg(test)]
mod tests;
