//! LOD-0 timing model: per-photoelectron arrival times → sampled front-end waveform →
//! leading-edge and constant-fraction time stamps → time resolution and CTR.
//!
//! Photoelectron times: scintillation emission t = Exp(τ_rise) + Exp(τ_decay) (the bi-exponential
//! pulse) plus a Gaussian transit-time spread (PMT TTS or SiPM SPTR, σ). Each photoelectron adds
//! a bi-exponential sensor current pulse (sensor τ_rise, τ_fall) carrying the event's mean charge
//! per photoelectron; the TIA is the same one-pole low-pass as the behavioral electronics, with
//! band-limited Gaussian noise of the electronics' rms. Not modelled: optical transit spread in
//! the crystal (depth of interaction), dark counts and crosstalk in the timing window.

use crate::SensorArtifact;
use df_core::Rng;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Exponential variate with mean `tau`.
fn exp_sample(rng: &mut Rng, tau: f64) -> f64 {
    -tau * (1.0 - rng.next_f64()).ln()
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

fn spread(ts: &[f64]) -> Option<TimeSpread> {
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
    let horizon = 3.0 * (p.scint_decay_ns + p.scint_rise_ns + p.sensor_fall_ns)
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
    let events: Vec<TimingEvent> = indices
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
                    let mut t = exp_sample(&mut rng, p.scint_decay_ns);
                    if p.scint_rise_ns > 0.0 {
                        t += exp_sample(&mut rng, p.scint_rise_ns);
                    }
                    if p.transit_sigma_ns > 0.0 {
                        t += rng.next_normal(0.0, p.transit_sigma_ns);
                    }
                    // keep the grid causal: transit offsets are relative to a 6σ pre-trigger
                    times.push(t + 6.0 * p.transit_sigma_ns);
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
                TimingEvent {
                    event_id: ev.event_id,
                    n_pe: n,
                    t_le_ns: t_le,
                    t_cfd_ns: t_cfd,
                }
            },
        )
        .collect();
    let le: Vec<f64> = events.iter().filter_map(|e| e.t_le_ns).collect();
    let cfd: Vec<f64> = events.iter().filter_map(|e| e.t_cfd_ns).collect();
    let mean_pe = if events.is_empty() {
        0.0
    } else {
        events.iter().map(|e| e.n_pe as f64).sum::<f64>() / events.len() as f64
    };
    TimingArtifact {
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
    }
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
}
