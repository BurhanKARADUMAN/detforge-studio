//! LOD-0 timing model: per-photoelectron arrival times → sampled front-end waveform →
//! leading-edge and constant-fraction time stamps → time resolution and CTR.
//!
//! Photoelectron times: scintillation emission t = Exp(τ_rise) + Exp(τ_decay) (the bi-exponential
//! pulse) plus a Gaussian transit-time spread (PMT TTS or SiPM SPTR, σ). Each photoelectron adds
//! a bi-exponential sensor current pulse (sensor τ_rise, τ_fall) carrying the event's mean charge
//! per photoelectron; the TIA is the same one-pole low-pass as the behavioral electronics, with
//! band-limited Gaussian noise of the electronics' rms. Optionally (`run_timing_optical`) each
//! photoelectron also gets an optical transit time (emission → sensor face) drawn from the
//! photon-transit histogram of `df-optics` (`SimResult::transit_hist`); the photon detection
//! efficiency enters through the photoelectron count of the sensor events (and, upstream, the
//! `pde` of the optical run). Standard end-readout geometry only. Optical crosstalk and
//! afterpulses are off unless given explicitly (`run_timing_sensor_scan`, TM.11). Not modelled:
//! dark counts in the timing window.

use crate::SensorArtifact;
use df_core::Rng;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Exponential variate with mean `tau`.
fn exp_sample(rng: &mut Rng, tau: f64) -> f64 {
    -tau * (1.0 - rng.next_f64()).ln()
}

/// Empirical optical transit-time distribution (emission → detection, scintillation decay
/// excluded), built from a `df-optics` transit histogram. The default is the instantaneous
/// transport: every sample is 0 and no random number is drawn. Deserialization validates the
/// data and returns an error instead of building a table that would panic when sampled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "OpticalTransitRaw")]
pub struct OpticalTransit {
    centers_ns: Vec<f64>,
    /// Cumulative probability at the upper edge of each bin (last value is exactly 1).
    cdf: Vec<f64>,
    /// Bin width [ns] (uniform bins); 0 for the instantaneous transport.
    width_ns: f64,
}

#[derive(Deserialize)]
struct OpticalTransitRaw {
    centers_ns: Vec<f64>,
    cdf: Vec<f64>,
    #[serde(default)]
    width_ns: Option<f64>,
}

impl TryFrom<OpticalTransitRaw> for OpticalTransit {
    type Error = String;
    fn try_from(r: OpticalTransitRaw) -> Result<Self, String> {
        if r.centers_ns.len() != r.cdf.len() {
            return Err("OpticalTransit: centers_ns and cdf differ in length".into());
        }
        if r.centers_ns.is_empty() {
            if r.width_ns.is_some_and(|w| w != 0.0) {
                return Err("OpticalTransit: width_ns given for an empty distribution".into());
            }
            return Ok(Self::default());
        }
        let width = match r.width_ns {
            Some(w) => w,
            None if r.centers_ns.len() > 1 => r.centers_ns[1] - r.centers_ns[0],
            None => return Err("OpticalTransit: single bin needs an explicit width_ns".into()),
        };
        Self::check_centers(&r.centers_ns, width)?;
        if r.centers_ns[0] - 0.5 * width < -1e-9 * width {
            return Err(
                "OpticalTransit: first bin starts before 0 ns (negative transit time)".into(),
            );
        }
        let mut prev = 0.0;
        for &c in &r.cdf {
            if !c.is_finite() || !(0.0..=1.0).contains(&c) || c < prev {
                return Err(
                    "OpticalTransit: cdf must be finite, in [0,1] and non-decreasing".into(),
                );
            }
            prev = c;
        }
        if (prev - 1.0).abs() > 1e-9 {
            return Err("OpticalTransit: cdf must end at 1".into());
        }
        let mut cdf = r.cdf;
        if let Some(last) = cdf.last_mut() {
            *last = 1.0; // within 1e-9 of 1 accepted above: make it exact
        }
        Ok(OpticalTransit {
            centers_ns: r.centers_ns,
            cdf,
            width_ns: width,
        })
    }
}

impl OpticalTransit {
    /// Instantaneous optical transport (reference, equals plain `run_timing`).
    pub fn instant() -> Self {
        Self::default()
    }

    fn check_centers(centers: &[f64], width: f64) -> Result<(), String> {
        if !width.is_finite() || width <= 0.0 {
            return Err(format!(
                "OpticalTransit: bin width must be finite and > 0, got {width}"
            ));
        }
        if centers.iter().any(|c| !c.is_finite()) {
            return Err("OpticalTransit: bin centers must be finite".into());
        }
        if centers.windows(2).any(|w| w[1] <= w[0]) {
            return Err("OpticalTransit: bin centers must be strictly increasing".into());
        }
        let tol = 1e-6 * width;
        if centers
            .windows(2)
            .any(|w| ((w[1] - w[0]) - width).abs() > tol)
        {
            return Err("OpticalTransit: bin centers must be uniformly spaced".into());
        }
        Ok(())
    }

    /// From `(bin center ns, count)` pairs with uniform spacing (width = center spacing).
    /// A single bin has no spacing: use [`Self::from_hist_with_width`]. Errors on empty input,
    /// non-finite or negative counts, zero total, non-finite / non-increasing / non-uniform centers.
    pub fn from_hist(hist: &[(f64, f64)]) -> Result<Self, String> {
        if hist.len() < 2 {
            return Err(
                "OpticalTransit::from_hist: need >= 2 bins (give the width via from_hist_with_width for one bin)"
                    .into(),
            );
        }
        Self::build(hist, hist[1].0 - hist[0].0)
    }

    /// As [`Self::from_hist`] with an explicit bin width [ns] (required for a single bin).
    pub fn from_hist_with_width(hist: &[(f64, f64)], width_ns: f64) -> Result<Self, String> {
        Self::build(hist, width_ns)
    }

    fn build(hist: &[(f64, f64)], width: f64) -> Result<Self, String> {
        if hist.is_empty() {
            return Err("OpticalTransit: empty histogram".into());
        }
        if hist.iter().any(|h| !h.1.is_finite() || h.1 < 0.0) {
            return Err("OpticalTransit: counts must be finite and >= 0".into());
        }
        let centers_ns: Vec<f64> = hist.iter().map(|h| h.0).collect();
        Self::check_centers(&centers_ns, width)?;
        let mut cum = Vec::with_capacity(hist.len());
        let mut acc = 0.0;
        for h in hist {
            acc += h.1;
            cum.push(acc);
        }
        let total = acc;
        if !total.is_finite() || total <= 0.0 {
            return Err("OpticalTransit: total count must be finite and > 0".into());
        }
        let cdf = cum.iter().map(|c| (c / total).min(1.0)).collect();
        Ok(OpticalTransit {
            centers_ns,
            cdf,
            width_ns: width,
        })
    }

    pub fn is_instant(&self) -> bool {
        self.cdf.is_empty()
    }

    fn width(&self) -> f64 {
        self.width_ns
    }

    /// Bin centers, upper-edge cdf and bin width (empty slices for the instantaneous transport).
    pub(crate) fn bins(&self) -> (&[f64], &[f64], f64) {
        (&self.centers_ns, &self.cdf, self.width_ns)
    }

    /// Largest transit time the distribution can return [ns].
    pub fn max_ns(&self) -> f64 {
        match self.centers_ns.last() {
            Some(c) => c + 0.5 * self.width(),
            None => 0.0,
        }
    }

    fn sample(&self, rng: &mut Rng) -> f64 {
        if self.is_instant() {
            return 0.0;
        }
        let u = rng.next_f64();
        let i = self
            .cdf
            .partition_point(|&c| c <= u)
            .min(self.cdf.len() - 1);
        let w = self.width();
        (self.centers_ns[i] - 0.5 * w + rng.next_f64() * w).max(0.0)
    }
}

/// Scintillation emission-time mixture shared by the full simulation and the Cramér-Rao bound
/// (`timing_crlb`), so there is one definition. A photoelectron is prompt (zero scintillation
/// delay) with probability `prompt_frac`; otherwise its emission time is Exp(decay) plus a
/// rise drawn from the mixture `rise = [(τ_k, w_k)]` (Σ w_k = 1). A component with τ = 0 means
/// "no rise" (the legacy single-exponential case); a negative or non-finite τ is an error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrivalMix {
    pub rise: Vec<(f64, f64)>,
    pub prompt_frac: f64,
    /// Optional multi-component decay `[(τ_j, v_j)]` (Σ v = 1, TM.9). Empty (the default) means
    /// the single decay time given to [`Self::sample`] / [`Self::cdf`], so every earlier
    /// caller and stream is unchanged.
    #[serde(default)]
    pub decay: Vec<(f64, f64)>,
}

/// Decay-time check shared by every consumer of [`cdf_decay_rise`] (it divides by `td`): finite
/// and > 0, otherwise an error (never NaN/Inf propagated into the CDFs).
pub(crate) fn validate_decay(td: f64) -> Result<(), String> {
    if !(td.is_finite() && td > 0.0) {
        return Err(format!("scint_decay_ns must be finite and > 0, got {td}"));
    }
    Ok(())
}

/// Mixture check used by both consumers: rise times finite and >= 0 (τ = 0 is the legacy "no
/// rise" case), weights finite and > 0 (a zero-weight component is rejected: the spec requires
/// positive components, and it would only hide a dropped term), |Σ w - 1| <= 1e-6 (never silently renormalised), prompt fraction in [0, 1].
pub(crate) fn validate_mix(rise: &[(f64, f64)], prompt_frac: f64) -> Result<(), String> {
    if rise.is_empty() {
        return Err("rise mixture is empty".into());
    }
    let mut sum = 0.0;
    for &(tau, w) in rise {
        if !(tau.is_finite() && tau >= 0.0) {
            return Err(format!("rise time must be finite and >= 0, got {tau}"));
        }
        if !(w.is_finite() && w > 0.0) {
            return Err(format!("rise weight must be finite and > 0, got {w}"));
        }
        sum += w;
    }
    if (sum - 1.0).abs() > 1e-6 {
        return Err(format!("rise weights must sum to 1, got {sum}"));
    }
    if !(prompt_frac.is_finite() && (0.0..=1.0).contains(&prompt_frac)) {
        return Err(format!("prompt_frac must be in [0, 1], got {prompt_frac}"));
    }
    Ok(())
}

/// Decay-mixture check (TM.9): non-empty, τ finite > 0, weights finite > 0, Σ v = 1.
pub(crate) fn validate_decay_mix(decay: &[(f64, f64)]) -> Result<(), String> {
    if decay.is_empty() {
        return Err("decay mixture is empty".into());
    }
    let mut sum = 0.0;
    for &(tau, w) in decay {
        validate_decay(tau)?;
        if !(w.is_finite() && w > 0.0) {
            return Err(format!("decay weight must be finite and > 0, got {w}"));
        }
        sum += w;
    }
    if (sum - 1.0).abs() > 1e-6 {
        return Err(format!("decay weights must sum to 1, got {sum}"));
    }
    Ok(())
}

/// CDF of Exp(decay) ⊛ Exp(tr) at `t` (tr == 0: Exp(decay) alone).
pub(crate) fn cdf_decay_rise(t: f64, td: f64, tr: f64) -> f64 {
    if t <= 0.0 {
        0.0
    } else if tr == 0.0 {
        1.0 - (-t / td).exp()
    } else if ((td - tr) / td).abs() < 1e-6 {
        1.0 - (1.0 + t / td) * (-t / td).exp()
    } else {
        1.0 - (td * (-t / td).exp() - tr * (-t / tr).exp()) / (td - tr)
    }
}

impl ArrivalMix {
    pub fn new(rise: Vec<(f64, f64)>, prompt_frac: f64) -> Result<Self, String> {
        validate_mix(&rise, prompt_frac)?;
        Ok(Self {
            rise,
            prompt_frac,
            decay: Vec::new(),
        })
    }

    /// Replaces the single decay time by a mixture `[(τ_j, v_j)]` (TM.9): τ finite > 0, weights
    /// finite > 0 summing to 1 (|Σ v - 1| <= 1e-6, never renormalised).
    pub fn with_decay(mut self, decay: Vec<(f64, f64)>) -> Result<Self, String> {
        validate_decay_mix(&decay)?;
        self.decay = decay;
        Ok(self)
    }

    /// Single rise time, no prompt photons: the original model. Same checks as [`Self::new`].
    pub fn single(rise_ns: f64) -> Result<Self, String> {
        Self::new(vec![(rise_ns, 1.0)], 0.0)
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_mix(&self.rise, self.prompt_frac)?;
        if !self.decay.is_empty() {
            validate_decay_mix(&self.decay)?;
        }
        Ok(())
    }

    /// Largest rise time [ns].
    pub fn max_rise_ns(&self) -> f64 {
        self.rise.iter().fold(0.0_f64, |a, r| a.max(r.0))
    }

    /// CDF of the delayed (non-prompt) emission time: Σ w_k cdf(Exp(decay) ⊛ Exp(τ_k)).
    pub fn delayed_cdf(&self, t: f64, decay_ns: f64) -> f64 {
        let one = [(decay_ns, 1.0)];
        let decays: &[(f64, f64)] = if self.decay.is_empty() {
            &one
        } else {
            &self.decay
        };
        decays
            .iter()
            .map(|&(td, v)| {
                v * self
                    .rise
                    .iter()
                    .map(|&(tr, w)| w * cdf_decay_rise(t, td, tr))
                    .sum::<f64>()
            })
            .sum()
    }

    /// CDF of the full emission time including the prompt fraction (step at 0).
    pub fn cdf(&self, t: f64, decay_ns: f64) -> f64 {
        if t < 0.0 {
            return 0.0;
        }
        self.prompt_frac + (1.0 - self.prompt_frac) * self.delayed_cdf(t, decay_ns)
    }

    /// One emission time. Random numbers are drawn only when needed, so one component without
    /// prompt photons consumes exactly the stream of the original single-rise model
    /// (Exp(decay), then Exp(rise) if rise > 0).
    pub fn sample(&self, rng: &mut Rng, decay_ns: f64) -> f64 {
        if self.prompt_frac > 0.0 && rng.next_f64() < self.prompt_frac {
            return 0.0;
        }
        let tr = if self.rise.len() == 1 {
            self.rise[0].0
        } else {
            let u = rng.next_f64();
            let mut acc = 0.0;
            let mut pick = self.rise[self.rise.len() - 1].0;
            for &(tr, w) in &self.rise {
                acc += w;
                if u < acc {
                    pick = tr;
                    break;
                }
            }
            pick
        };
        let td = if self.decay.len() <= 1 {
            self.decay.first().map_or(decay_ns, |d| d.0)
        } else {
            let u = rng.next_f64();
            let mut acc = 0.0;
            let mut pick = self.decay[self.decay.len() - 1].0;
            for &(td, v) in &self.decay {
                acc += v;
                if u < acc {
                    pick = td;
                    break;
                }
            }
            pick
        };
        let mut t = exp_sample(rng, td);
        if tr > 0.0 {
            t += exp_sample(rng, tr);
        }
        t
    }
}

/// Correlated SiPM avalanches in the timing window (TM.11). Every avalanche (primary or
/// secondary) triggers Poisson(`crosstalk_lambda`) further ones at its own time (prompt optical
/// crosstalk; Borel-distributed cluster size, mean 1/(1-λ)) and, with probability
/// `afterpulse_prob`, one more after an Exp(`afterpulse_tau_ns`) delay. Every avalanche has the
/// full single-cell charge: for afterpulses, which fire in a cell that is still recharging, this
/// is an upper bound. The default is no correlated noise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct AvalancheNoise {
    pub crosstalk_lambda: f64,
    pub afterpulse_prob: f64,
    pub afterpulse_tau_ns: f64,
}

impl AvalancheNoise {
    /// Build correlated-avalanche noise from the prompt optical crosstalk probability
    /// `p_ct = P(cluster >= 2) = 1 - exp(-lambda)` in `[0, 1)`, using the exact Borel-branching
    /// inversion `lambda = -ln(1 - p_ct)` (`p_ct == 0.0` yields exact `lambda = 0.0`).
    /// Enforces `p_ct in [0, 1)`, `afterpulse_prob in [0, 1]`, `lambda + afterpulse_prob <= 0.9`,
    /// and finite `afterpulse_tau_ns >= 0`.
    pub fn from_prompt_crosstalk_prob(
        p_ct: f64,
        afterpulse_prob: f64,
        afterpulse_tau_ns: f64,
    ) -> Result<Self, String> {
        if !p_ct.is_finite() || !(0.0..1.0).contains(&p_ct) {
            return Err(format!("p_ct must be finite and in [0, 1), got {p_ct}"));
        }
        let crosstalk_lambda = if p_ct == 0.0 { 0.0 } else { -(-p_ct).ln_1p() };
        let av = Self {
            crosstalk_lambda,
            afterpulse_prob,
            afterpulse_tau_ns,
        };
        av.validate()?;
        Ok(av)
    }

    /// Prompt optical crosstalk probability `P(cluster >= 2) = 1 - exp(-crosstalk_lambda)`.
    pub fn prompt_crosstalk_prob(&self) -> f64 {
        if self.crosstalk_lambda <= 0.0 {
            0.0
        } else {
            -(-self.crosstalk_lambda).exp_m1()
        }
    }

    pub fn is_active(&self) -> bool {
        self.crosstalk_lambda > 0.0 || self.afterpulse_prob > 0.0
    }

    /// λ >= 0, 0 <= p <= 1, λ + p <= 0.9 (the cascade must die out), delay finite and >= 0.
    pub fn validate(&self) -> Result<(), String> {
        let (l, p, t) = (
            self.crosstalk_lambda,
            self.afterpulse_prob,
            self.afterpulse_tau_ns,
        );
        if !(l.is_finite() && l >= 0.0 && (0.0..=1.0).contains(&p) && l + p <= 0.9) {
            return Err(format!(
                "crosstalk_lambda >= 0, afterpulse_prob in [0, 1], sum <= 0.9 required, got {l}, {p}"
            ));
        }
        if !(t.is_finite() && t >= 0.0) {
            return Err(format!(
                "afterpulse_tau_ns must be finite and >= 0, got {t}"
            ));
        }
        Ok(())
    }

    /// Appends the secondaries of all avalanches in `times`, including secondaries of secondaries.
    fn extend(&self, rng: &mut Rng, times: &mut Vec<f64>) {
        let mut i = 0;
        while i < times.len() {
            let t = times[i];
            for _ in 0..rng.next_poisson(self.crosstalk_lambda) {
                times.push(t);
            }
            if self.afterpulse_prob > 0.0 && rng.next_f64() < self.afterpulse_prob {
                times.push(t + exp_sample(rng, self.afterpulse_tau_ns));
            }
            i += 1;
        }
    }
}

/// Inputs of the timing model (times in ns).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingParams {
    pub scint_rise_ns: f64,
    pub scint_decay_ns: f64,
    /// Gaussian σ of the single-photoelectron transit time (PMT TTS / SiPM SPTR).
    pub transit_sigma_ns: f64,
    pub sensor_rise_ns: f64,
    pub sensor_fall_ns: f64,
    pub feedback_r_ohm: f64,
    pub bandwidth_mhz: f64,
    pub noise_rms_mv: f64,
    /// Leading-edge threshold [mV]; None = max(5 σ_noise, 2 single-photoelectron amplitudes).
    pub le_threshold_mv: Option<f64>,
    /// Constant fraction of the pulse maximum.
    pub cfd_fraction: f64,
    /// Sampling step [ns].
    pub dt_ns: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingEvent {
    pub event_id: usize,
    pub n_pe: u64,
    pub t_le_ns: Option<f64>,
    pub t_cfd_ns: Option<f64>,
}

/// Spread of one time-stamp method over the selected events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeSpread {
    pub n: usize,
    pub mean_ns: f64,
    /// Standard deviation after iterative 5σ clipping [ps].
    pub sigma_ps: f64,
    /// 2.3548 σ (Gaussian approximation) [ps].
    pub fwhm_ps: f64,
    /// Coincidence time resolution of two identical, independent detectors: √2 · FWHM [ps].
    pub ctr_fwhm_ps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingSummary {
    pub events: usize,
    pub selection: String,
    pub mean_pe: f64,
    pub le_threshold_mv: f64,
    pub single_pe_amplitude_mv: f64,
    pub cfd_fraction: f64,
    pub leading_edge: Option<TimeSpread>,
    pub cfd: Option<TimeSpread>,
    pub params: TimingParams,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimingArtifact {
    pub summary: TimingSummary,
    pub events: Vec<TimingEvent>,
}

/// Waveform synthesizer on a fixed grid.
struct Chain {
    dt: f64,
    n: usize,
    a_f: f64,
    a_r: f64,
    norm: f64,
    alpha: f64,
    r_ohm: f64,
    noise_w_mv: f64,
}

impl Chain {
    fn new(p: &TimingParams, horizon_ns: f64) -> Self {
        let dt = p.dt_ns.max(1e-4);
        let mut tf = p.sensor_fall_ns.max(1e-3);
        let tr = p.sensor_rise_ns.max(1e-3);
        if (tf - tr).abs() < 1e-6 * tf {
            tf *= 1.0 + 1e-4;
        }
        let tau_e = 1e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
        let alpha = dt / (tau_e + dt);
        Chain {
            dt,
            n: (horizon_ns / dt).ceil() as usize + 1,
            a_f: (-dt / tf).exp(),
            a_r: (-dt / tr).exp(),
            // impulse response (e^{-t/τf} - e^{-t/τr}) / (τf - τr) integrates to 1 [1/ns]
            norm: 1.0 / (tf - tr),
            alpha,
            r_ohm: p.feedback_r_ohm,
            // white input noise that leaves the one-pole filter with the requested rms
            noise_w_mv: p.noise_rms_mv * ((2.0 - alpha) / alpha).sqrt(),
        }
    }

    /// Output voltage [mV] for photoelectrons at `times` (ns), each carrying `q_c` coulomb.
    fn waveform(&self, times: &[f64], q_c: f64, rng: Option<&mut Rng>, buf: &mut Vec<f64>) {
        buf.clear();
        buf.resize(self.n, 0.0);
        for &t in times {
            let x = t / self.dt;
            if x < 0.0 || x >= (self.n - 1) as f64 {
                continue;
            }
            let i = x as usize;
            let w = x - i as f64;
            buf[i] += 1.0 - w;
            buf[i + 1] += w;
        }
        // charge per ns → current [A]: q [C] · h [1/ns] · 1e9; v = R i [V] → mV
        let k = q_c * self.norm * 1e9 * self.r_ohm * 1e3;
        let (mut yf, mut yr, mut v, mut nv) = (0.0, 0.0, 0.0, 0.0);
        let mut rng = rng;
        for s in buf.iter_mut() {
            yf = self.a_f * yf + *s;
            yr = self.a_r * yr + *s;
            v += self.alpha * (k * (yf - yr) - v);
            if let Some(r) = rng.as_deref_mut() {
                nv += self.alpha * (r.next_normal(0.0, self.noise_w_mv) - nv);
            }
            *s = v + nv;
        }
    }
}

/// First upward crossing of `level` (linear interpolation) [ns].
fn crossing(v: &[f64], level: f64, dt: f64) -> Option<f64> {
    let i = v.iter().position(|&x| x >= level)?;
    if i == 0 {
        return Some(0.0);
    }
    let (a, b) = (v[i - 1], v[i]);
    Some(((i - 1) as f64 + (level - a) / (b - a)) * dt)
}

/// Spread of a set of time stamps (iterative 5σ clipping), `None` below 10 stamps.
pub fn spread(ts: &[f64]) -> Option<TimeSpread> {
    if ts.len() < 10 {
        return None;
    }
    let mut sel: Vec<f64> = ts.to_vec();
    let (mut mean, mut sd) = (0.0, 0.0);
    for _ in 0..10 {
        let n = sel.len() as f64;
        mean = sel.iter().sum::<f64>() / n;
        sd = (sel.iter().map(|t| (t - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
        let next: Vec<f64> = ts
            .iter()
            .copied()
            .filter(|t| (t - mean).abs() <= 5.0 * sd)
            .collect();
        if next.len() == sel.len() || next.len() < 10 {
            break;
        }
        sel = next;
    }
    let fwhm = 2.3548 * sd * 1e3;
    Some(TimeSpread {
        n: sel.len(),
        mean_ns: mean,
        sigma_ps: sd * 1e3,
        fwhm_ps: fwhm,
        ctr_fwhm_ps: std::f64::consts::SQRT_2 * fwhm,
    })
}

/// Simulates time stamps for the sensor events at `indices` (into `sensor.events`).
pub fn run_timing(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    seed: u64,
) -> TimingArtifact {
    run_timing_optical(
        sensor,
        indices,
        selection,
        p,
        &OpticalTransit::instant(),
        seed,
    )
}

/// As [`run_timing`], with an optical transit time added to every photoelectron.
/// `OpticalTransit::instant()` reproduces `run_timing` bit for bit.
pub fn run_timing_optical(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    optical: &OpticalTransit,
    seed: u64,
) -> TimingArtifact {
    // same stream and horizon as before: one component, no prompt photons. A non-positive or
    // NaN `scint_rise_ns` keeps its historical meaning (no rise component).
    let rise = if p.scint_rise_ns > 0.0 {
        p.scint_rise_ns
    } else {
        0.0
    };
    let mix = ArrivalMix {
        rise: vec![(rise, 1.0)],
        prompt_frac: 0.0,
        decay: Vec::new(),
    };
    let av = AvalancheNoise::default();
    simulate(sensor, indices, selection, p, optical, &mix, &av, seed, &[]).0
}

/// Leading-edge threshold scan on the same waveforms as [`run_timing_optical`] (TM.8). The
/// returned artifact is identical to `run_timing_optical`; in addition every event is stamped at
/// each threshold `k * (single-photoelectron amplitude)` for `k` in `thresholds_spe`.
pub struct ScanResult {
    pub artifact: TimingArtifact,
    /// Absolute thresholds [mV], one per entry of `thresholds_spe`.
    pub thresholds_mv: Vec<f64>,
    /// `[event][threshold]` leading-edge stamps [ns] (None: never crossed).
    pub t_le_scan_ns: Vec<Vec<Option<f64>>>,
}

pub fn run_timing_optical_scan(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    optical: &OpticalTransit,
    thresholds_spe: &[f64],
    seed: u64,
) -> ScanResult {
    let rise = if p.scint_rise_ns > 0.0 {
        p.scint_rise_ns
    } else {
        0.0
    };
    let mix = ArrivalMix {
        rise: vec![(rise, 1.0)],
        prompt_frac: 0.0,
        decay: Vec::new(),
    };
    scan_with_mix(
        sensor,
        indices,
        selection,
        p,
        optical,
        &mix,
        &AvalancheNoise::default(),
        thresholds_spe,
        seed,
    )
}

/// As [`run_timing_optical_scan`], with the emission drawn from `mix` (rise mixture and, TM.9,
/// a multi-component decay); `p.scint_rise_ns` is ignored. Errors on an invalid mixture.
#[allow(clippy::too_many_arguments)] // plain inputs, same list as the single-exponential scan
pub fn run_timing_mix_scan(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    optical: &OpticalTransit,
    mix: &ArrivalMix,
    thresholds_spe: &[f64],
    seed: u64,
) -> Result<ScanResult, String> {
    run_timing_sensor_scan(
        sensor,
        indices,
        selection,
        p,
        optical,
        mix,
        &AvalancheNoise::default(),
        thresholds_spe,
        seed,
    )
}

/// As [`run_timing_mix_scan`], with correlated SiPM avalanches (TM.11). The sensor events must
/// carry primary photoelectrons and their charge only (`total_charge_pc / n_fired_or_pe` is the
/// charge of one avalanche). `AvalancheNoise::default()` is `run_timing_mix_scan`; otherwise the
/// primaries are still the same, so results can be compared in pairs.
#[allow(clippy::too_many_arguments)] // plain inputs, same list as `run_timing_mix_scan`
pub fn run_timing_sensor_scan(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    optical: &OpticalTransit,
    mix: &ArrivalMix,
    av: &AvalancheNoise,
    thresholds_spe: &[f64],
    seed: u64,
) -> Result<ScanResult, String> {
    validate_decay(p.scint_decay_ns)?;
    mix.validate()?;
    av.validate()?;
    Ok(scan_with_mix(
        sensor,
        indices,
        selection,
        p,
        optical,
        mix,
        av,
        thresholds_spe,
        seed,
    ))
}

#[allow(clippy::too_many_arguments)] // shared body of the scan entry points
fn scan_with_mix(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    optical: &OpticalTransit,
    mix: &ArrivalMix,
    av: &AvalancheNoise,
    thresholds_spe: &[f64],
    seed: u64,
) -> ScanResult {
    let (artifact, scan) = simulate(
        sensor,
        indices,
        selection,
        p,
        optical,
        mix,
        av,
        seed,
        thresholds_spe,
    );
    let spe = artifact.summary.single_pe_amplitude_mv;
    ScanResult {
        thresholds_mv: thresholds_spe.iter().map(|k| k * spe).collect(),
        artifact,
        t_le_scan_ns: scan,
    }
}

/// As [`run_timing_optical`], with the scintillation emission drawn from `mix` (multi-exponential
/// rise, optional prompt fraction); `p.scint_rise_ns` is ignored. Errors on an invalid mixture.
pub fn run_timing_mix(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    optical: &OpticalTransit,
    mix: &ArrivalMix,
    seed: u64,
) -> Result<TimingArtifact, String> {
    validate_decay(p.scint_decay_ns)?;
    mix.validate()?;
    let av = AvalancheNoise::default();
    Ok(simulate(sensor, indices, selection, p, optical, mix, &av, seed, &[]).0)
}

#[allow(clippy::too_many_arguments)] // scan list added by TM.8; all arguments are plain inputs
fn simulate(
    sensor: &SensorArtifact,
    indices: &[usize],
    selection: &str,
    p: &TimingParams,
    optical: &OpticalTransit,
    mix: &ArrivalMix,
    av: &AvalancheNoise,
    seed: u64,
    scan_spe: &[f64],
) -> (TimingArtifact, Vec<Vec<Option<f64>>>) {
    let decay_max = mix.decay.iter().fold(p.scint_decay_ns, |a, d| a.max(d.0));
    let horizon = 3.0 * (decay_max + mix.max_rise_ns() + p.sensor_fall_ns)
        + optical.max_ns()
        + 6.0 * p.transit_sigma_ns
        + 5.0e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
    let chain = Chain::new(p, horizon.clamp(5.0, 2000.0));
    let mut buf = Vec::new();

    // single-photoelectron amplitude at the mean charge per photoelectron of the selection
    let q_pe: Vec<f64> = indices
        .iter()
        .map(|&i| &sensor.events[i])
        .filter(|e| e.n_fired_or_pe > 0)
        .map(|e| e.total_charge_pc * 1e-12 / e.n_fired_or_pe as f64)
        .collect();
    let q_mean = if q_pe.is_empty() {
        0.0
    } else {
        q_pe.iter().sum::<f64>() / q_pe.len() as f64
    };
    chain.waveform(&[0.0], q_mean, None, &mut buf);
    let spe_amp = buf.iter().copied().fold(0.0, f64::max);
    let threshold = p
        .le_threshold_mv
        .unwrap_or_else(|| (5.0 * p.noise_rms_mv).max(2.0 * spe_amp));

    // one RNG stream per timed event: the result does not depend on the number of threads
    use rayon::prelude::*;
    let scan_mv: Vec<f64> = scan_spe.iter().map(|k| k * spe_amp).collect();
    let rows: Vec<(TimingEvent, Vec<Option<f64>>)> = indices
        .par_iter()
        .enumerate()
        .map_init(
            || (Vec::new(), Vec::new()),
            |(times, buf): &mut (Vec<f64>, Vec<f64>), (k, &i)| {
                let mut rng = Rng::stream(seed ^ 0x7131_96A1, k as u64);
                let ev = &sensor.events[i];
                let n = ev.n_fired_or_pe;
                times.clear();
                for _ in 0..n {
                    let mut t = mix.sample(&mut rng, p.scint_decay_ns);
                    if p.transit_sigma_ns > 0.0 {
                        t += rng.next_normal(0.0, p.transit_sigma_ns);
                    }
                    t += optical.sample(&mut rng);
                    // keep the grid causal: transit offsets are relative to a 6σ pre-trigger
                    times.push(t + 6.0 * p.transit_sigma_ns);
                }
                if av.is_active() {
                    // own stream: the primaries and the electronic noise stay identical
                    av.extend(&mut Rng::stream(seed ^ 0x5C0B_A7E1, k as u64), times);
                }
                let q = if n > 0 {
                    ev.total_charge_pc * 1e-12 / n as f64
                } else {
                    0.0
                };
                chain.waveform(times, q, Some(&mut rng), buf);
                let peak = buf.iter().copied().fold(f64::MIN, f64::max);
                let t_le = crossing(buf, threshold, chain.dt);
                let t_cfd = if n > 0 && peak > (5.0 * p.noise_rms_mv).max(0.5 * spe_amp) {
                    crossing(buf, p.cfd_fraction * peak, chain.dt)
                } else {
                    None
                };
                let scan = scan_mv
                    .iter()
                    .map(|&th| crossing(buf, th, chain.dt))
                    .collect();
                (
                    TimingEvent {
                        event_id: ev.event_id,
                        n_pe: n,
                        t_le_ns: t_le,
                        t_cfd_ns: t_cfd,
                    },
                    scan,
                )
            },
        )
        .collect();
    let (events, scan): (Vec<TimingEvent>, Vec<Vec<Option<f64>>>) = rows.into_iter().unzip();
    let le: Vec<f64> = events.iter().filter_map(|e| e.t_le_ns).collect();
    let cfd: Vec<f64> = events.iter().filter_map(|e| e.t_cfd_ns).collect();
    let mean_pe = if events.is_empty() {
        0.0
    } else {
        events.iter().map(|e| e.n_pe as f64).sum::<f64>() / events.len() as f64
    };
    let art = TimingArtifact {
        summary: TimingSummary {
            events: events.len(),
            selection: selection.to_string(),
            mean_pe,
            le_threshold_mv: threshold,
            single_pe_amplitude_mv: spe_amp,
            cfd_fraction: p.cfd_fraction,
            leading_edge: spread(&le),
            cfd: spread(&cfd),
            params: p.clone(),
        },
        events,
    };
    (art, scan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SensorPulseEvent;

    fn sensor(n_events: usize, n_pe: u64) -> SensorArtifact {
        SensorArtifact {
            sensor_id: "t".into(),
            effective_qe_or_pde: 0.4,
            operating_point: None,
            effective_gain: 0.0,
            tts_sigma_ns: 0.0,
            events: (0..n_events)
                .map(|i| SensorPulseEvent {
                    event_id: i,
                    n_optical_photons: n_pe,
                    n_fired_or_pe: n_pe,
                    total_charge_pc: n_pe as f64 * 1e6 * 1.602e-19 * 1e12,
                    tau_rise_ns: 0.1,
                    tau_fall_ns: 1.0,
                })
                .collect(),
        }
    }

    fn params() -> TimingParams {
        TimingParams {
            scint_rise_ns: 0.0,
            scint_decay_ns: 1e-4,
            transit_sigma_ns: 0.0,
            sensor_rise_ns: 0.05,
            sensor_fall_ns: 1.0,
            feedback_r_ohm: 1000.0,
            bandwidth_mhz: 5000.0,
            noise_rms_mv: 0.0,
            le_threshold_mv: None,
            cfd_fraction: 0.5,
            dt_ns: 0.005,
        }
    }

    #[test]
    fn single_photoelectron_time_spread_equals_transit_spread() {
        let s = sensor(4000, 1);
        let p = TimingParams {
            transit_sigma_ns: 0.2,
            ..params()
        };
        let idx: Vec<usize> = (0..s.events.len()).collect();
        let spe = run_timing(&s, &idx[..1], "all", &p, 2)
            .summary
            .single_pe_amplitude_mv;
        let p = TimingParams {
            le_threshold_mv: Some(0.3 * spe),
            ..p
        };
        let t = run_timing(&s, &idx, "all", &p, 1);
        for sp in [t.summary.leading_edge.unwrap(), t.summary.cfd.unwrap()] {
            assert!((sp.sigma_ps - 200.0).abs() < 200.0 * 0.04, "{sp:?}");
            assert!((sp.ctr_fwhm_ps - 2.3548 * 200.0 * 2f64.sqrt()).abs() < 30.0);
        }
    }

    #[test]
    fn first_photon_statistics_of_exponential_emission() {
        // N photoelectrons from an exponential emission (τ): the first arrives Exp(τ/N) after
        // t=0, so a threshold just above one photoelectron fires with σ ≈ τ/N when the pulses
        // are much faster than the photon spacing.
        let (n, tau) = (5u64, 20.0);
        let s = sensor(5000, n);
        let p = TimingParams {
            scint_decay_ns: tau,
            le_threshold_mv: None, // 2 single-pe amplitudes → second photon; use explicit below
            ..params()
        };
        let idx: Vec<usize> = (0..s.events.len()).collect();
        let spe = run_timing(&s, &idx[..1], "all", &p, 2)
            .summary
            .single_pe_amplitude_mv;
        let p1 = TimingParams {
            le_threshold_mv: Some(0.5 * spe),
            ..p
        };
        let t = run_timing(&s, &idx, "all", &p1, 3);
        let le = t.summary.leading_edge.unwrap();
        // raw (unclipped) std of the first-arrival time
        let ts: Vec<f64> = t.events.iter().filter_map(|e| e.t_le_ns).collect();
        let m = ts.iter().sum::<f64>() / ts.len() as f64;
        let sd = (ts.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (ts.len() - 1) as f64).sqrt();
        assert!(
            (sd - tau / n as f64).abs() < 0.05 * tau / n as f64,
            "σ {sd} vs {}",
            tau / n as f64
        );
        assert!(le.n > 4900);
    }

    fn lat(n: usize, a: &OpticalTransit, p: &TimingParams, seed: u64) -> TimingArtifact {
        let s = sensor(n, 20);
        let idx: Vec<usize> = (0..n).collect();
        run_timing_optical(&s, &idx, "all", p, a, seed)
    }

    fn hist_uniform(lo: f64, hi: f64, bins: usize) -> Vec<(f64, f64)> {
        let w = (hi - lo) / bins as f64;
        (0..bins)
            .map(|i| (lo + (i as f64 + 0.5) * w, 1.0))
            .collect()
    }

    #[test]
    fn zero_optical_transit_reproduces_plain_timing_exactly() {
        let p = TimingParams {
            scint_decay_ns: 5.0,
            transit_sigma_ns: 0.05,
            noise_rms_mv: 0.1,
            ..params()
        };
        let s = sensor(300, 20);
        let idx: Vec<usize> = (0..300).collect();
        let base = run_timing(&s, &idx, "all", &p, 11);
        let opt = run_timing_optical(&s, &idx, "all", &p, &OpticalTransit::instant(), 11);
        assert_eq!(
            serde_json::to_string(&base).unwrap(),
            serde_json::to_string(&opt).unwrap()
        );
    }

    #[test]
    fn from_hist_rejects_bad_counts_centers_and_single_bin() {
        let ok = hist_uniform(0.0, 1.0, 4);
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            let mut h = ok.clone();
            h[2].1 = bad;
            assert!(OpticalTransit::from_hist(&h).is_err(), "count {bad}");
        }
        assert!(OpticalTransit::from_hist(&[]).is_err());
        let zero: Vec<(f64, f64)> = ok.iter().map(|h| (h.0, 0.0)).collect();
        assert!(OpticalTransit::from_hist(&zero).is_err());
        let mut h = ok.clone();
        h[1].0 = f64::NAN;
        assert!(OpticalTransit::from_hist(&h).is_err());
        let mut h = ok.clone();
        h[2].0 = h[1].0; // not strictly increasing
        assert!(OpticalTransit::from_hist(&h).is_err());
        let mut h = ok.clone();
        h.reverse();
        assert!(OpticalTransit::from_hist(&h).is_err());
        let mut h = ok.clone();
        h[3].0 += 0.1; // non-uniform
        assert!(OpticalTransit::from_hist(&h).is_err());
        // single bin: width must be explicit
        assert!(OpticalTransit::from_hist(&[(2.0, 5.0)]).is_err());
        assert!(OpticalTransit::from_hist_with_width(&[(2.0, 5.0)], 0.0).is_err());
        assert!(OpticalTransit::from_hist_with_width(&[(2.0, 5.0)], f64::NAN).is_err());
        let o = OpticalTransit::from_hist_with_width(&[(2.0, 5.0)], 0.4).unwrap();
        assert!((o.max_ns() - 2.2).abs() < 1e-12);
        let mut rng = Rng::new(1);
        for _ in 0..100 {
            let x = o.sample(&mut rng);
            assert!((1.8..=2.2).contains(&x));
        }
    }

    #[test]
    fn cdf_is_accumulated_then_divided_and_ends_at_exactly_one() {
        // many tiny non-representable counts: running sum of c/total would drift from 1
        let h: Vec<(f64, f64)> = (0..1000).map(|i| (0.1 * i as f64, 0.1)).collect();
        let o = OpticalTransit::from_hist(&h).unwrap();
        assert_eq!(*o.cdf.last().unwrap(), 1.0);
        assert!(o.cdf.windows(2).all(|w| w[1] >= w[0]));
        // zero-count bins are allowed and never sampled
        let h = vec![(0.5, 0.0), (1.5, 1.0), (2.5, 0.0)];
        let o = OpticalTransit::from_hist(&h).unwrap();
        let mut rng = Rng::new(2);
        for _ in 0..200 {
            let x = o.sample(&mut rng);
            assert!((1.0..=2.0).contains(&x), "{x}");
        }
    }

    #[test]
    fn deserialize_validates_and_roundtrips() {
        let o = OpticalTransit::from_hist(&hist_uniform(0.0, 1.0, 8)).unwrap();
        let j = serde_json::to_string(&o).unwrap();
        let back: OpticalTransit = serde_json::from_str(&j).unwrap();
        assert_eq!(o, back);
        let inst: OpticalTransit =
            serde_json::from_str(&serde_json::to_string(&OpticalTransit::instant()).unwrap())
                .unwrap();
        assert!(inst.is_instant());
        for bad in [
            r#"{"centers_ns":[0.5],"cdf":[]}"#,            // length mismatch
            r#"{"centers_ns":[0.5],"cdf":[1.0]}"#,         // single bin, no width
            r#"{"centers_ns":[0.5,1.5],"cdf":[0.7,0.5]}"#, // decreasing cdf
            r#"{"centers_ns":[0.5,1.5],"cdf":[0.5,0.9]}"#, // not ending at 1
            r#"{"centers_ns":[0.5,1.5],"cdf":[0.5,2.0]}"#, // > 1
            r#"{"centers_ns":[1.5,0.5],"cdf":[0.5,1.0]}"#, // decreasing centers
            r#"{"centers_ns":[0.5,1.5],"cdf":[0.5,1.0],"width_ns":0.0}"#, // bad width
            r#"{"centers_ns":[0.5,1.5],"cdf":[0.5,1.0],"width_ns":-1.0}"#,
        ] {
            assert!(
                serde_json::from_str::<OpticalTransit>(bad).is_err(),
                "{bad}"
            );
        }
        // negative-time box rejected (first edge 0.2-0.5 < 0)
        assert!(serde_json::from_str::<OpticalTransit>(
            r#"{"centers_ns":[0.2,1.2],"cdf":[0.5,1.0],"width_ns":1.0}"#
        )
        .is_err());
        // cdf end within tolerance is snapped to exactly 1
        let snap: OpticalTransit =
            serde_json::from_str(r#"{"centers_ns":[0.5,1.5],"cdf":[0.5,0.9999999999]}"#).unwrap();
        assert_eq!(snap.bins().1.last().copied(), Some(1.0));
        let one: OpticalTransit =
            serde_json::from_str(r#"{"centers_ns":[2.0],"cdf":[1.0],"width_ns":0.5}"#).unwrap();
        assert!((one.max_ns() - 2.25).abs() < 1e-12);
    }

    #[test]
    fn constant_optical_delay_shifts_time_stamp_not_spread() {
        // all transit times in one narrow bin around 2 ns
        let o = OpticalTransit::from_hist(&hist_uniform(1.999, 2.001, 2)).unwrap();
        let p = TimingParams {
            scint_decay_ns: 3.0,
            ..params()
        };
        let a = lat(2000, &OpticalTransit::instant(), &p, 5);
        let b = lat(2000, &o, &p, 5);
        let (ma, mb) = (
            a.summary.cfd.as_ref().unwrap(),
            b.summary.cfd.as_ref().unwrap(),
        );
        assert!(
            (mb.mean_ns - ma.mean_ns - 2.0).abs() < 0.05,
            "{ma:?} {mb:?}"
        );
        assert!((mb.sigma_ps - ma.sigma_ps).abs() < 0.1 * ma.sigma_ps);
    }

    #[test]
    fn optical_spread_adds_in_quadrature_and_shrinks_with_photon_count() {
        // Uniform transit over [0, T]: σ_1 = T/√12 per photon. With a fast, noiseless chain and a
        // threshold just above one photoelectron, the first-photon jitter of N photons scales
        // like the order statistic of N draws: the spread must fall as N grows.
        let o = OpticalTransit::from_hist(&hist_uniform(0.0, 1.0, 200)).unwrap();
        let p = TimingParams {
            scint_decay_ns: 1e-4,
            ..params()
        };
        let mut sig = vec![];
        for n in [4u64, 16, 64] {
            let s = sensor(4000, n);
            let idx: Vec<usize> = (0..4000).collect();
            let spe = run_timing(&s, &idx[..1], "all", &p, 2)
                .summary
                .single_pe_amplitude_mv;
            let p1 = TimingParams {
                le_threshold_mv: Some(0.5 * spe),
                ..p.clone()
            };
            let t = run_timing_optical(&s, &idx, "all", &p1, &o, 3);
            let ts: Vec<f64> = t.events.iter().filter_map(|e| e.t_le_ns).collect();
            let m = ts.iter().sum::<f64>() / ts.len() as f64;
            let sd =
                (ts.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (ts.len() - 1) as f64).sqrt();
            // first order statistic of N uniforms on [0,1]: σ ≈ 1/(N+1) · √(N/(N+2))
            let nf = n as f64;
            let expect = (nf / (nf + 2.0)).sqrt() / (nf + 1.0);
            // N=64: photon spacing (~0.016 ns) is below the 0.05 ns sensor rise, so pile-up moves
            // the crossing earlier than the first photon; the order-statistic formula holds
            // only while pulses are resolved (N <= 16).
            if n <= 16 {
                assert!(
                    (sd - expect).abs() < 0.08 * expect,
                    "N={n}: σ {sd} vs {expect}"
                );
            }
            sig.push(sd);
        }
        assert!(sig[0] > sig[1] && sig[1] > sig[2], "{sig:?}");
    }

    #[test]
    fn optical_timing_is_seed_reproducible_and_seed_sensitive() {
        let o = OpticalTransit::from_hist(&hist_uniform(0.0, 0.5, 50)).unwrap();
        let p = TimingParams {
            scint_decay_ns: 2.0,
            noise_rms_mv: 0.05,
            ..params()
        };
        let a = serde_json::to_string(&lat(200, &o, &p, 42)).unwrap();
        let b = serde_json::to_string(&lat(200, &o, &p, 42)).unwrap();
        let c = serde_json::to_string(&lat(200, &o, &p, 43)).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn noise_jitter_matches_slope_formula() {
        // Many simultaneous photoelectrons: the only jitter is noise / slope at the threshold.
        let s = sensor(3000, 200);
        let quiet = TimingParams {
            dt_ns: 0.001,
            ..params()
        };
        // noiseless waveform: threshold at 20 % of the peak, noise 1 % of the peak
        let chain = Chain::new(&quiet, 30.0);
        let mut buf = Vec::new();
        let q = s.events[0].total_charge_pc * 1e-12 / 200.0;
        chain.waveform(&[1.0; 200], q, None, &mut buf);
        let peak = buf.iter().copied().fold(0.0, f64::max);
        let thr = 0.2 * peak;
        let p = TimingParams {
            noise_rms_mv: 0.01 * peak,
            le_threshold_mv: Some(thr),
            ..quiet
        };
        let idx: Vec<usize> = (0..s.events.len()).collect();
        let t0 = crossing(&buf, thr, chain.dt).unwrap();
        let i = (t0 / chain.dt) as usize;
        let slope = (buf[i + 1] - buf[i]) / chain.dt; // segment that contains the crossing
        let t = run_timing(&s, &idx, "all", &p, 4);
        let sp = t.summary.leading_edge.unwrap();
        let expect_ps = p.noise_rms_mv / slope * 1e3;
        assert!(
            (sp.sigma_ps - expect_ps).abs() < 0.1 * expect_ps,
            "σ {} vs σ_n/slope {expect_ps}",
            sp.sigma_ps
        );
    }

    // ---- TM.6: multi-exponential rise (ArrivalMix) ----

    /// The pre-TM.6 sampler, copied verbatim, as the reference for bit identity.
    fn old_emission(rng: &mut Rng, decay: f64, rise: f64) -> f64 {
        let mut t = exp_sample(rng, decay);
        if rise > 0.0 {
            t += exp_sample(rng, rise);
        }
        t
    }

    #[test]
    fn single_component_is_bit_identical_to_the_old_sampler() {
        for rise in [0.0, 0.07, 1.5] {
            let mix = ArrivalMix::single(rise).unwrap();
            let (mut a, mut b) = (Rng::new(77), Rng::new(77));
            for _ in 0..5000 {
                let x = mix.sample(&mut a, 40.0);
                let y = old_emission(&mut b, 40.0, rise);
                assert_eq!(x.to_bits(), y.to_bits());
            }
            // identical stream consumption: the next draw agrees too
            assert_eq!(a.next_f64().to_bits(), b.next_f64().to_bits());
        }
    }

    #[test]
    fn mix_with_one_component_reproduces_run_timing_optical_exactly() {
        let s = sensor(300, 6);
        let idx: Vec<usize> = (0..s.events.len()).collect();
        for rise in [0.0, 0.1] {
            let p = TimingParams {
                scint_rise_ns: rise,
                scint_decay_ns: 5.0,
                transit_sigma_ns: 0.05,
                noise_rms_mv: 0.05,
                ..params()
            };
            let o = OpticalTransit::instant();
            let old = run_timing_optical(&s, &idx, "all", &p, &o, 9);
            let mix = ArrivalMix::single(rise).unwrap();
            let new = run_timing_mix(&s, &idx, "all", &p, &o, &mix, 9).unwrap();
            assert_eq!(old.events, new.events);
            assert_eq!(old.summary, new.summary);
        }
    }

    fn pdf_decay_rise(u: f64, td: f64, tr: f64) -> f64 {
        if u <= 0.0 {
            0.0
        } else if tr == 0.0 {
            (-u / td).exp() / td
        } else {
            ((-u / td).exp() - (-u / tr).exp()) / (td - tr)
        }
    }

    #[test]
    fn analytic_cdf_matches_numerical_integral_of_the_density() {
        let td = 3.0;
        let mix = ArrivalMix::new(vec![(0.0, 0.2), (0.1, 0.5), (0.8, 0.3)], 0.0).unwrap();
        let h = 1e-4;
        let (mut acc, mut u) = (0.0, 0.0);
        for k in 1..=200_000 {
            let un = k as f64 * h;
            let f = |x: f64| -> f64 {
                mix.rise
                    .iter()
                    .map(|&(tr, w)| w * pdf_decay_rise(x, td, tr))
                    .sum()
            };
            acc += 0.5 * h * (f(u) + f(un));
            u = un;
            if k % 20_000 == 0 {
                assert!(
                    (acc - mix.cdf(u, td)).abs() < 2e-4,
                    "t {u}: {acc} vs {}",
                    mix.cdf(u, td)
                );
            }
        }
    }

    /// Kolmogorov-Smirnov distance of `x` (sorted in place) from the analytic cdf.
    fn ks_distance(x: &mut [f64], cdf: impl Fn(f64) -> f64) -> f64 {
        x.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let n = x.len() as f64;
        let mut d: f64 = 0.0;
        for (i, &v) in x.iter().enumerate() {
            let f = cdf(v);
            d = d
                .max((f - i as f64 / n).abs())
                .max(((i + 1) as f64 / n - f).abs());
        }
        d
    }

    #[test]
    fn decay_mixture_matches_cdf_and_single_component_keeps_stream() {
        let n = 40_000usize;
        let crit = 1.628 / (n as f64).sqrt();
        let mix = ArrivalMix::new(vec![(0.02, 0.4), (0.3, 0.6)], 0.0)
            .unwrap()
            .with_decay(vec![(3.0, 0.3), (30.0, 0.7)])
            .unwrap();
        let mut rng = Rng::new(77);
        let mut x: Vec<f64> = (0..n).map(|_| mix.sample(&mut rng, 99.0)).collect();
        let d = ks_distance(&mut x, |t| mix.cdf(t, 99.0));
        assert!(d < crit, "D {d} >= {crit}");
        // one component == the plain single decay, bit for bit
        let plain = ArrivalMix::new(vec![(0.05, 1.0)], 0.0).unwrap();
        let one = plain.clone().with_decay(vec![(7.0, 1.0)]).unwrap();
        let (mut a, mut b) = (Rng::new(3), Rng::new(3));
        for _ in 0..100 {
            assert_eq!(plain.sample(&mut a, 7.0), one.sample(&mut b, 123.0));
        }
        assert!(plain.clone().with_decay(vec![(7.0, 0.9)]).is_err());
        assert!(plain.clone().with_decay(vec![(0.0, 1.0)]).is_err());
        assert!(plain.with_decay(vec![]).is_err());
    }

    #[test]
    fn sampled_density_passes_ks_against_analytic_density() {
        let n = 40_000usize;
        // KS critical value at alpha = 0.01: 1.628 / sqrt(n)
        let crit = 1.628 / (n as f64).sqrt();
        for (rise, td) in [
            (vec![(0.07, 1.0)], 40.0),
            (vec![(0.0, 0.3), (0.05, 0.3), (0.6, 0.4)], 2.0),
            (vec![(0.02, 0.5), (0.9, 0.5)], 0.5),
        ] {
            let mix = ArrivalMix::new(rise.clone(), 0.0).unwrap();
            let mut rng = Rng::new(2026);
            let mut x: Vec<f64> = (0..n).map(|_| mix.sample(&mut rng, td)).collect();
            let d = ks_distance(&mut x, |t| mix.cdf(t, td));
            assert!(d < crit, "{rise:?}: D {d} >= {crit}");
        }
        // with a prompt fraction: the atom at 0 must carry exactly that probability
        let mix = ArrivalMix::new(vec![(0.1, 0.5), (0.5, 0.5)], 0.25).unwrap();
        let mut rng = Rng::new(5);
        let mut x: Vec<f64> = (0..n).map(|_| mix.sample(&mut rng, 3.0)).collect();
        let atom = x.iter().filter(|&&t| t == 0.0).count() as f64 / n as f64;
        assert!(
            (atom - 0.25).abs() < 4.0 * (0.25f64 * 0.75 / n as f64).sqrt(),
            "{atom}"
        );
        let delayed: Vec<f64> = x.iter().copied().filter(|&t| t > 0.0).collect();
        let m = delayed.len() as f64;
        let mut delayed = delayed;
        let d = ks_distance(&mut delayed, |t| mix.delayed_cdf(t, 3.0));
        assert!(d < 1.628 / m.sqrt(), "delayed part: D {d}");
        let _ = &mut x;
    }

    #[test]
    fn mix_run_is_reproducible_and_seed_sensitive() {
        let s = sensor(200, 8);
        let idx: Vec<usize> = (0..s.events.len()).collect();
        let p = TimingParams {
            scint_decay_ns: 2.0,
            transit_sigma_ns: 0.05,
            noise_rms_mv: 0.05,
            ..params()
        };
        let mix = ArrivalMix::new(vec![(0.05, 0.5), (0.4, 0.5)], 0.1).unwrap();
        let o = OpticalTransit::instant();
        let a = run_timing_mix(&s, &idx, "all", &p, &o, &mix, 31).unwrap();
        let b = run_timing_mix(&s, &idx, "all", &p, &o, &mix, 31).unwrap();
        let c = run_timing_mix(&s, &idx, "all", &p, &o, &mix, 32).unwrap();
        assert_eq!(a.events, b.events);
        assert_ne!(a.events, c.events);
    }

    #[test]
    fn invalid_mixtures_are_errors() {
        for (r, q) in [
            (vec![], 0.0),
            (vec![(0.1, 0.5)], 0.0),
            (vec![(0.1, 0.6), (0.2, 0.6)], 0.0),
            (vec![(0.1, 1.2), (0.2, -0.2)], 0.0),
            (vec![(0.1, 1.0), (0.2, 0.0)], 0.0),
            (vec![(0.1, 0.0)], 0.0),
            (vec![(-0.1, 1.0)], 0.0),
            (vec![(f64::NAN, 1.0)], 0.0),
            (vec![(f64::INFINITY, 1.0)], 0.0),
            (vec![(0.1, f64::NAN)], 0.0),
            (vec![(0.1, 1.0)], -0.1),
            (vec![(0.1, 1.0)], 1.5),
            (vec![(0.1, 1.0)], f64::NAN),
        ] {
            assert!(ArrivalMix::new(r.clone(), q).is_err(), "{r:?} {q}");
            let bad = ArrivalMix {
                rise: r.clone(),
                prompt_frac: q,
                decay: Vec::new(),
            };
            let s = sensor(3, 2);
            assert!(
                run_timing_mix(
                    &s,
                    &[0, 1],
                    "x",
                    &params(),
                    &OpticalTransit::instant(),
                    &bad,
                    1
                )
                .is_err(),
                "{r:?} {q}"
            );
        }
    }

    #[test]
    fn invalid_decay_is_an_error_not_nan() {
        let s = sensor(3, 2);
        let mix = ArrivalMix::new(vec![(0.1, 1.0)], 0.0).unwrap();
        for td in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(validate_decay(td).is_err(), "{td}");
            let p = TimingParams {
                scint_decay_ns: td,
                ..params()
            };
            assert!(
                run_timing_mix(&s, &[0, 1], "x", &p, &OpticalTransit::instant(), &mix, 1).is_err(),
                "{td}"
            );
        }
        assert!(validate_decay(1e-4).is_ok());
        assert!(run_timing_mix(
            &s,
            &[0, 1],
            "x",
            &params(),
            &OpticalTransit::instant(),
            &mix,
            1
        )
        .is_ok());
    }

    /// TM.8: the scan stamps the same waveforms as the standard run (artifact identical), and a
    /// scan threshold equal to the default threshold reproduces the default leading edge.
    #[test]
    fn threshold_scan_is_consistent_with_the_standard_run() {
        let s = sensor(300, 40);
        let idx: Vec<usize> = (0..300).collect();
        let p = TimingParams {
            noise_rms_mv: 0.05,
            ..params_for_scan()
        };
        let o = OpticalTransit::instant();
        let base = run_timing_optical(&s, &idx, "all", &p, &o, 9);
        let spe = base.summary.single_pe_amplitude_mv;
        let k = base.summary.le_threshold_mv / spe;
        let r = run_timing_optical_scan(&s, &idx, "all", &p, &o, &[0.5, k, 8.0], 9);
        assert_eq!(r.artifact.events, base.events);
        assert_eq!(r.artifact.summary, base.summary);
        for (i, e) in base.events.iter().enumerate() {
            assert_eq!(r.t_le_scan_ns[i][1], e.t_le_ns);
            // a higher threshold is crossed later (or never)
            if let (Some(a), Some(b)) = (r.t_le_scan_ns[i][0], r.t_le_scan_ns[i][2]) {
                assert!(a <= b + 1e-12, "{a} {b}");
            }
        }
        assert_eq!(r.thresholds_mv.len(), 3);
        assert!((r.thresholds_mv[0] - 0.5 * spe).abs() < 1e-12);
    }

    // ---- TM.11: correlated avalanches ----

    #[test]
    fn crosstalk_cluster_size_has_borel_moments() {
        let lam = 0.2;
        let av = AvalancheNoise {
            crosstalk_lambda: lam,
            ..Default::default()
        };
        let mut rng = Rng::new(4);
        let n = 100_000;
        let sizes: Vec<f64> = (0..n)
            .map(|_| {
                let mut t = vec![1.5];
                av.extend(&mut rng, &mut t);
                assert!(t.iter().all(|&x| x == 1.5)); // prompt
                t.len() as f64
            })
            .collect();
        let m = sizes.iter().sum::<f64>() / n as f64;
        let v = sizes.iter().map(|s| (s - m).powi(2)).sum::<f64>() / n as f64;
        assert!((m - 1.0 / (1.0 - lam)).abs() < 0.01, "{m}");
        let expect = lam / (1.0 - lam).powi(3);
        assert!((v / expect - 1.0).abs() < 0.05, "{v} vs {expect}");
    }

    #[test]
    fn avalanche_noise_only_adds_pulses_to_the_same_primaries() {
        let s = sensor(200, 40);
        let idx: Vec<usize> = (0..200).collect();
        let p = params_for_scan();
        let o = OpticalTransit::instant();
        let mix = ArrivalMix::single(0.07).unwrap();
        let thr = [0.5, 3.0, 8.0];
        let base = run_timing_mix_scan(&s, &idx, "all", &p, &o, &mix, &thr, 9).unwrap();
        // the default is the plain model
        let plain = run_timing_optical_scan(&s, &idx, "all", &p, &o, &thr, 9);
        assert_eq!(plain.t_le_scan_ns, base.t_le_scan_ns);
        let run = |crosstalk_lambda: f64, afterpulse_prob: f64, afterpulse_tau_ns: f64| {
            let av = AvalancheNoise {
                crosstalk_lambda,
                afterpulse_prob,
                afterpulse_tau_ns,
            };
            run_timing_sensor_scan(&s, &idx, "all", &p, &o, &mix, &av, &thr, 9)
        };
        let on = run(0.3, 0.05, 10.0).unwrap();
        // noiseless chain, same primaries: the waveform can only grow, stamps only get earlier
        let mut moved = 0;
        for (a, b) in on.t_le_scan_ns.iter().zip(&base.t_le_scan_ns) {
            for (x, y) in a.iter().zip(b) {
                if let Some(y) = y {
                    let x = x.expect("crossed without extra pulses, must cross with them");
                    assert!(x <= y + 1e-12, "{x} {y}");
                    moved += usize::from(x < y - 1e-9);
                }
            }
        }
        assert!(moved > 100, "{moved}");
        for (l, q, t) in [
            (-0.1, 0.0, 1.0),
            (0.95, 0.0, 1.0),
            (0.5, 0.5, 1.0),
            (f64::NAN, 0.0, 1.0),
            (0.1, 1.5, 1.0),
            (0.1, 0.1, f64::NAN),
        ] {
            assert!(run(l, q, t).is_err(), "{l} {q} {t}");
        }
    }

    #[test]
    fn from_prompt_crosstalk_prob_matches_borel_mean_enf_and_prob() -> Result<(), String> {
        let n = 200_000usize;
        for p_ct in [0.06, 0.23, 0.337_625] {
            let av = AvalancheNoise::from_prompt_crosstalk_prob(p_ct, 0.0, 0.0)?;
            let lam = av.crosstalk_lambda;
            let lam_want = -(1.0 - p_ct).ln();
            assert!((lam - lam_want).abs() < 1e-14, "{lam} vs {lam_want}");
            assert!((av.prompt_crosstalk_prob() - p_ct).abs() < 1e-14);

            let mut rng = Rng::new((p_ct * 1e6) as u64 ^ 0xB04E_1A11);
            let mut sum = 0.0;
            let mut sum_sq = 0.0;
            let mut n_multi = 0usize;
            for _ in 0..n {
                let mut t = vec![1.5];
                av.extend(&mut rng, &mut t);
                assert!(t.iter().all(|&x| x == 1.5));
                let k = t.len() as f64;
                sum += k;
                sum_sq += k * k;
                if t.len() >= 2 {
                    n_multi += 1;
                }
            }
            let nf = n as f64;
            let p_mc = n_multi as f64 / nf;
            let mean_mc = sum / nf;
            let m2_mc = sum_sq / nf;
            let var_mc = m2_mc - mean_mc * mean_mc;
            let enf_mc = m2_mc / (mean_mc * mean_mc);
            assert!((enf_mc - (1.0 + var_mc / (mean_mc * mean_mc))).abs() < 1e-12);

            let mean_want = 1.0 / (1.0 - lam);
            let var_want = lam / (1.0 - lam).powi(3);
            let enf_want = 1.0 / (1.0 - lam);
            let p_se = (p_ct * (1.0 - p_ct) / nf).sqrt();
            let mean_se = (var_want / nf).sqrt();

            assert!((p_mc - p_ct).abs() < 6.0 * p_se, "p_ct={p_ct}: {p_mc}");
            assert!(
                (mean_mc - mean_want).abs() < 6.0 * mean_se,
                "p_ct={p_ct}: mean {mean_mc} vs {mean_want}"
            );
            assert!(
                (var_mc / var_want - 1.0).abs() < 0.06,
                "p_ct={p_ct}: var {var_mc} vs {var_want}"
            );
            assert!(
                (enf_mc / enf_want - 1.0).abs() < 0.025,
                "p_ct={p_ct}: ENF {enf_mc} vs {enf_want}"
            );
        }
        Ok(())
    }

    #[test]
    fn zero_prompt_crosstalk_is_bit_identical_to_optical_scan() -> Result<(), String> {
        let av = AvalancheNoise::from_prompt_crosstalk_prob(0.0, 0.0, 0.0)?;
        assert_eq!(av, AvalancheNoise::default());
        assert_eq!(av.crosstalk_lambda.to_bits(), 0.0_f64.to_bits());
        assert!(!av.is_active());
        assert_eq!(av.prompt_crosstalk_prob(), 0.0);

        let s = sensor(200, 32);
        let idx: Vec<usize> = (0..200).collect();
        let p = TimingParams {
            noise_rms_mv: 0.05,
            ..params_for_scan()
        };
        let o = OpticalTransit::from_hist(&hist_uniform(0.0, 0.4, 20))?;
        let mix = ArrivalMix::single(p.scint_rise_ns)?;
        let thr = [0.5, 1.5, 4.0];

        let old = run_timing_optical_scan(&s, &idx, "all", &p, &o, &thr, 19);
        let new = run_timing_sensor_scan(&s, &idx, "all", &p, &o, &mix, &av, &thr, 19)?;

        assert_eq!(old.thresholds_mv.len(), new.thresholds_mv.len());
        for (&a, &b) in old.thresholds_mv.iter().zip(&new.thresholds_mv) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        assert_eq!(old.t_le_scan_ns.len(), new.t_le_scan_ns.len());
        for (ea, eb) in old.t_le_scan_ns.iter().zip(&new.t_le_scan_ns) {
            assert_eq!(ea.len(), eb.len());
            for (&a, &b) in ea.iter().zip(eb) {
                assert_eq!(a.map(f64::to_bits), b.map(f64::to_bits));
            }
        }
        assert_eq!(old.artifact.events, new.artifact.events);
        assert_eq!(old.artifact.summary, new.artifact.summary);
        Ok(())
    }

    #[test]
    fn from_prompt_crosstalk_prob_rejects_invalid_inputs() {
        let bad_finite = [-1.0, -1e-12, 0.65, 1.0, 1.5];
        for bad_p in bad_finite {
            let res = AvalancheNoise::from_prompt_crosstalk_prob(bad_p, 0.0, 0.0);
            assert!(res.is_err(), "p_ct={bad_p}");
        }
        let bad_nonfinite = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
        for bad_p in bad_nonfinite {
            let res = AvalancheNoise::from_prompt_crosstalk_prob(bad_p, 0.0, 0.0);
            assert!(res.is_err(), "p_ct={bad_p}");
        }
        // lambda(-ln(0.5)) ≈ 0.6931: + 0.25 > 0.9 rejected, + 0.20 <= 0.9 accepted
        assert!(AvalancheNoise::from_prompt_crosstalk_prob(0.50, 0.25, 10.0).is_err());
        assert!(AvalancheNoise::from_prompt_crosstalk_prob(0.50, 0.20, 10.0).is_ok());
        let bad_afterpulse = [
            (-0.01, 5.0),
            (1.1, 5.0),
            (f64::NAN, 5.0),
            (0.05, -1.0),
            (0.05, f64::NAN),
            (0.05, f64::INFINITY),
        ];
        for (ap, tau) in bad_afterpulse {
            let res = AvalancheNoise::from_prompt_crosstalk_prob(0.1, ap, tau);
            assert!(res.is_err(), "ap={ap} tau={tau}");
        }
    }

    fn params_for_scan() -> TimingParams {
        TimingParams {
            scint_rise_ns: 0.07,
            scint_decay_ns: 40.0,
            transit_sigma_ns: 0.03,
            sensor_rise_ns: 0.2,
            sensor_fall_ns: 2.0,
            feedback_r_ohm: 50.0,
            bandwidth_mhz: 3000.0,
            noise_rms_mv: 0.0,
            le_threshold_mv: None,
            cfd_fraction: 0.02,
            dt_ns: 0.01,
        }
    }
}
