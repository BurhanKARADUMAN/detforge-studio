//! High-rate counting dead-time (non-paralyzable / paralyzable) and stochastic pulse pile-up.
//!
//! Models homogeneous Poisson arrival streams at true detector interaction rate `n` \[Hz\]:
//! - Non-paralyzable throughput: `m = n / (1 + n * tau)` (asymptote `1 / tau`)
//! - Paralyzable throughput: `m = n * exp(-n * tau)` (maximum `1 / (e * tau)` at `n = 1 / tau`)
//! - Stochastic pulse pile-up: events arriving within the charge-integration resolving window
//!   `tau_p <= tau` of an active trigger sum their deposited energies (`E_1 + E_2 + ...`),
//!   producing sum-peak tails (`2 * E_gamma`) and realistic high-rate spectral distortion.
//!   Each piled pulse adds its full energy (gated integrator); partial tail pile-up from
//!   pulses just outside `tau_p` is not modelled.
//!
//! The MC samples exactly the process the closed forms describe: throughput, pile-up fraction
//! `1 - exp(-n tau_p)` and the two-pulse sum-peak fraction agree within counting noise
//! (benchmark i, `dead_time_mc_matches_closed_forms`).

use crate::{CrystalShape, TransportArtifact, TransportEvent};
use df_core::Rng;
use df_schema::DeadTimeModel;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Non-paralyzable (Type I) observed count rate `m = n / (1 + n * tau)` \[Hz\].
pub fn observed_rate_non_paralyzable(true_rate_hz: f64, tau_s: f64) -> f64 {
    let n = true_rate_hz.max(0.0);
    let tau = tau_s.max(0.0);
    n / (1.0 + n * tau)
}

/// Paralyzable (Type II) observed count rate `m = n * exp(-n * tau)` \[Hz\].
pub fn observed_rate_paralyzable(true_rate_hz: f64, tau_s: f64) -> f64 {
    let n = true_rate_hz.max(0.0);
    let tau = tau_s.max(0.0);
    n * (-n * tau).exp()
}

/// Analytical observed count rate `m` \[Hz\] for the selected `DeadTimeModel`.
pub fn observed_rate(model: DeadTimeModel, true_rate_hz: f64, tau_s: f64) -> f64 {
    match model {
        DeadTimeModel::None => true_rate_hz.max(0.0),
        DeadTimeModel::NonParalyzable => observed_rate_non_paralyzable(true_rate_hz, tau_s),
        DeadTimeModel::Paralyzable => observed_rate_paralyzable(true_rate_hz, tau_s),
    }
}

/// Percentage of true interactions lost to dead time: `100 * (1 - m / n)`.
pub fn dead_time_loss_pct(true_rate_hz: f64, observed_rate_hz: f64) -> f64 {
    if true_rate_hz <= 0.0 {
        return 0.0;
    }
    ((1.0 - observed_rate_hz.max(0.0) / true_rate_hz) * 100.0).clamp(0.0, 100.0)
}

/// Exact on-axis geometric solid-angle fraction `Omega / (4 * pi)` subtended by a detector face
/// at source distance `distance_mm`.
pub fn solid_angle_fraction(shape: &CrystalShape, distance_mm: f64) -> f64 {
    let d = distance_mm.max(1e-3);
    match shape {
        CrystalShape::Cylinder { radius_mm } => {
            let r = radius_mm.max(1e-3);
            (0.5 * (1.0 - d / (d * d + r * r).sqrt())).clamp(0.0, 0.5)
        }
        CrystalShape::Box {
            half_x_mm,
            half_y_mm,
        } => {
            let x = 2.0 * half_x_mm.max(1e-3);
            let y = 2.0 * half_y_mm.max(1e-3);
            let omega = 4.0 * ((x * y) / (2.0 * d * (4.0 * d * d + x * x + y * y).sqrt())).atan();
            (omega / (4.0 * PI)).clamp(0.0, 0.5)
        }
        // Mesh crystal: on-axis disk with the readout-face area (approximation).
        CrystalShape::Polyhedron {
            readout_area_mm2, ..
        } => solid_angle_fraction(
            &CrystalShape::Cylinder {
                radius_mm: (readout_area_mm2.max(0.0) / PI).sqrt(),
            },
            d,
        ),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeadTimeCurvePoint {
    pub true_rate_hz: f64,
    pub non_paralyzable_hz: f64,
    pub paralyzable_hz: f64,
    pub loss_non_paralyzable_pct: f64,
    pub loss_paralyzable_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeadTimeReport {
    pub model: DeadTimeModel,
    pub activity_bq: f64,
    pub distance_mm: f64,
    pub solid_angle_fraction: f64,
    pub dead_time_ns: f64,
    pub pileup_resolving_ns: f64,
    pub true_rate_hz: f64,
    pub analytic_observed_rate_hz: f64,
    pub mc_observed_rate_hz: f64,
    pub dead_time_loss_pct: f64,
    pub pileup_probability_pct: f64,
    pub input_events: usize,
    pub recorded_events: usize,
    pub pileup_events: usize,
    pub rejected_dead_events: usize,
    pub paralyzable_peak_true_rate_hz: f64,
    pub paralyzable_max_observed_rate_hz: f64,
    pub non_paralyzable_asymptote_hz: f64,
    pub curve: Vec<DeadTimeCurvePoint>,
}

#[derive(Debug, Clone)]
pub struct DeadTimeSimParams {
    pub model: DeadTimeModel,
    pub activity_bq: f64,
    pub distance_mm: f64,
    pub shape: CrystalShape,
    pub dead_time_ns: f64,
    pub pileup_resolving_ns: f64,
    pub gamma_multiplicity: f64,
    pub seed: u64,
}

/// Builds a sampled throughput & dead-time curve spanning `[0, n_max]` covering both the
/// operating point `true_rate_hz` and the paralyzable turnover `1 / tau`.
pub fn build_dead_time_curve(
    tau_s: f64,
    true_rate_hz: f64,
    n_points: usize,
) -> Vec<DeadTimeCurvePoint> {
    let n_pts = n_points.clamp(16, 128);
    let tau = tau_s.max(1e-9);
    let inv_tau = 1.0 / tau;
    let n_max = (3.2 * inv_tau).max(true_rate_hz * 1.25).max(1e3);
    (0..n_pts)
        .map(|i| {
            let n = if i == 0 {
                0.0
            } else {
                n_max * (i as f64) / ((n_pts - 1) as f64)
            };
            let m_np = observed_rate_non_paralyzable(n, tau);
            let m_p = observed_rate_paralyzable(n, tau);
            DeadTimeCurvePoint {
                true_rate_hz: n,
                non_paralyzable_hz: m_np,
                paralyzable_hz: m_p,
                loss_non_paralyzable_pct: dead_time_loss_pct(n, m_np),
                loss_paralyzable_pct: dead_time_loss_pct(n, m_p),
            }
        })
        .collect()
}

/// Applies stochastic Poisson arrival timing, random pulse pile-up (`E_1 + E_2`), and
/// dead-time rejection (`NonParalyzable` or `Paralyzable`) to a `TransportArtifact`.
/// When dead time and pile-up are inactive, borrows `transport` without cloning all events.
pub fn apply_dead_time_and_pileup_cow<'a>(
    transport: &'a TransportArtifact,
    params: &DeadTimeSimParams,
) -> (std::borrow::Cow<'a, TransportArtifact>, DeadTimeReport) {
    let tau_ns = params.dead_time_ns.max(1.0);
    let tau_s = tau_ns * 1e-9;
    let tau_p_ns = if params.model == DeadTimeModel::None {
        params.pileup_resolving_ns.max(0.0)
    } else {
        params.pileup_resolving_ns.clamp(0.0, tau_ns)
    };
    let tau_p_s = tau_p_ns * 1e-9;

    let f_omega = solid_angle_fraction(&params.shape, params.distance_mm);
    let eff_int = if transport.total_primaries > 0 {
        (transport.interacting_events as f64) / (transport.total_primaries as f64)
    } else {
        0.0
    };
    let mult = params.gamma_multiplicity.max(0.01);
    let true_rate_hz = (params.activity_bq.max(0.0) * mult * f_omega * eff_int).max(0.0);

    let inv_tau = 1.0 / tau_s;
    let paralyzable_max_hz = inv_tau / std::f64::consts::E;
    let analytic_obs_hz = observed_rate(params.model, true_rate_hz, tau_s);
    let curve = build_dead_time_curve(tau_s, true_rate_hz, 49);

    let active_sim = true_rate_hz > 0.0
        && !transport.events.is_empty()
        && (params.model != DeadTimeModel::None || tau_p_s > 0.0);

    if !active_sim {
        let rep = DeadTimeReport {
            model: params.model,
            activity_bq: params.activity_bq.max(0.0),
            distance_mm: params.distance_mm,
            solid_angle_fraction: f_omega,
            dead_time_ns: tau_ns,
            pileup_resolving_ns: tau_p_ns,
            true_rate_hz,
            analytic_observed_rate_hz: analytic_obs_hz,
            mc_observed_rate_hz: true_rate_hz,
            dead_time_loss_pct: 0.0,
            pileup_probability_pct: (100.0 * (1.0 - (-true_rate_hz * tau_p_s).exp()))
                .clamp(0.0, 100.0),
            input_events: transport.events.len(),
            recorded_events: transport.events.len(),
            pileup_events: 0,
            rejected_dead_events: 0,
            paralyzable_peak_true_rate_hz: inv_tau,
            paralyzable_max_observed_rate_hz: paralyzable_max_hz,
            non_paralyzable_asymptote_hz: inv_tau,
            curve,
        };
        return (std::borrow::Cow::Borrowed(transport), rep);
    }

    let (owned, rep) = apply_dead_time_and_pileup(transport, params);
    (std::borrow::Cow::Owned(owned), rep)
}

/// Applies stochastic Poisson arrival timing, random pulse pile-up (`E_1 + E_2`), and
/// dead-time rejection (`NonParalyzable` or `Paralyzable`) to a `TransportArtifact`.
pub fn apply_dead_time_and_pileup(
    transport: &TransportArtifact,
    params: &DeadTimeSimParams,
) -> (TransportArtifact, DeadTimeReport) {
    let tau_ns = params.dead_time_ns.max(1.0);
    let tau_s = tau_ns * 1e-9;
    let tau_p_ns = if params.model == DeadTimeModel::None {
        params.pileup_resolving_ns.max(0.0)
    } else {
        params.pileup_resolving_ns.clamp(0.0, tau_ns)
    };
    let tau_p_s = tau_p_ns * 1e-9;

    let f_omega = solid_angle_fraction(&params.shape, params.distance_mm);
    let eff_int = if transport.total_primaries > 0 {
        (transport.interacting_events as f64) / (transport.total_primaries as f64)
    } else {
        0.0
    };
    let mult = params.gamma_multiplicity.max(0.01);
    let true_rate_hz = (params.activity_bq.max(0.0) * mult * f_omega * eff_int).max(0.0);

    let inv_tau = 1.0 / tau_s;
    let paralyzable_max_hz = inv_tau / std::f64::consts::E;
    let analytic_obs_hz = observed_rate(params.model, true_rate_hz, tau_s);
    let curve = build_dead_time_curve(tau_s, true_rate_hz, 49);

    let active_sim = true_rate_hz > 0.0
        && !transport.events.is_empty()
        && (params.model != DeadTimeModel::None || tau_p_s > 0.0);

    if !active_sim {
        let rep = DeadTimeReport {
            model: params.model,
            activity_bq: params.activity_bq.max(0.0),
            distance_mm: params.distance_mm,
            solid_angle_fraction: f_omega,
            dead_time_ns: tau_ns,
            pileup_resolving_ns: tau_p_ns,
            true_rate_hz,
            analytic_observed_rate_hz: analytic_obs_hz,
            mc_observed_rate_hz: true_rate_hz,
            dead_time_loss_pct: 0.0,
            pileup_probability_pct: (100.0 * (1.0 - (-true_rate_hz * tau_p_s).exp()))
                .clamp(0.0, 100.0),
            input_events: transport.events.len(),
            recorded_events: transport.events.len(),
            pileup_events: 0,
            rejected_dead_events: 0,
            paralyzable_peak_true_rate_hz: inv_tau,
            paralyzable_max_observed_rate_hz: paralyzable_max_hz,
            non_paralyzable_asymptote_hz: inv_tau,
            curve,
        };
        return (transport.clone(), rep);
    }

    let mut rng = Rng::new(params.seed ^ 0xDEAD_714E_5012_A9C3);
    let mut out_events: Vec<TransportEvent> = Vec::with_capacity(transport.events.len());
    let mut t_cur = 0.0_f64;
    let mut last_trig_t = -1.0e9_f64;
    // Stationary renewal equilibrium initialization at t = 0 for NonParalyzable
    let mut busy_until = if params.model == DeadTimeModel::NonParalyzable {
        let p_busy = (true_rate_hz * tau_s) / (1.0 + true_rate_hz * tau_s);
        if rng.next_f64() < p_busy {
            rng.next_f64() * tau_s
        } else {
            0.0
        }
    } else {
        0.0
    };

    let mut pileup_events = 0usize;
    let mut rejected_dead = 0usize;
    let mut current_piled = false;

    for ev in &transport.events {
        let u = rng.next_f64().clamp(1e-15, 1.0 - f64::EPSILON);
        let dt = -u.ln() / true_rate_hz;
        t_cur += dt;

        let triggers_new = match params.model {
            DeadTimeModel::None => (t_cur - last_trig_t) > tau_p_s,
            DeadTimeModel::NonParalyzable => t_cur > busy_until,
            DeadTimeModel::Paralyzable => dt > tau_s,
        };

        if triggers_new {
            last_trig_t = t_cur;
            busy_until = t_cur + tau_s;
            current_piled = false;
            out_events.push(TransportEvent {
                event_id: out_events.len(),
                edep_kev: ev.edep_kev,
                interaction: ev.interaction.clone(),
            });
        } else if !out_events.is_empty() && tau_p_s > 0.0 && (t_cur - last_trig_t) <= tau_p_s {
            let last = out_events.last_mut().unwrap();
            last.edep_kev += ev.edep_kev;
            last.interaction = "pileup".to_string();
            if !current_piled {
                current_piled = true;
                pileup_events += 1;
            }
            rejected_dead += 1;
        } else {
            rejected_dead += 1;
        }
    }

    let mc_obs_hz = if t_cur > 0.0 {
        (out_events.len() as f64) / t_cur
    } else {
        0.0
    };
    let eff_obs_hz = if params.model == DeadTimeModel::None {
        mc_obs_hz
    } else {
        analytic_obs_hz
    };
    let loss_pct = dead_time_loss_pct(true_rate_hz, eff_obs_hz);
    let pileup_pct = if !out_events.is_empty() {
        100.0 * (pileup_events as f64) / (out_events.len() as f64)
    } else {
        (100.0 * (1.0 - (-true_rate_hz * tau_p_s).exp())).clamp(0.0, 100.0)
    };

    let mut new_tr = transport.clone();
    new_tr.interacting_events = out_events.len();
    new_tr.events = out_events;

    let rep = DeadTimeReport {
        model: params.model,
        activity_bq: params.activity_bq.max(0.0),
        distance_mm: params.distance_mm,
        solid_angle_fraction: f_omega,
        dead_time_ns: tau_ns,
        pileup_resolving_ns: tau_p_ns,
        true_rate_hz,
        analytic_observed_rate_hz: analytic_obs_hz,
        mc_observed_rate_hz: mc_obs_hz,
        dead_time_loss_pct: loss_pct,
        pileup_probability_pct: pileup_pct,
        input_events: transport.events.len(),
        recorded_events: new_tr.events.len(),
        pileup_events,
        rejected_dead_events: rejected_dead,
        paralyzable_peak_true_rate_hz: inv_tau,
        paralyzable_max_observed_rate_hz: paralyzable_max_hz,
        non_paralyzable_asymptote_hz: inv_tau,
        curve,
    };

    (new_tr, rep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        run_analysis, run_lod0_electronics, run_lod0_transport_shaped, run_sensor_response,
        SensorCalibOverride,
    };
    use df_catalog::Catalog;
    use std::path::Path;

    #[test]
    fn paralyzable_peaks_exactly_at_one_over_tau_and_non_paralyzable_approaches_asymptote() {
        let tau_s = 500.0e-9; // 500 ns -> 1/tau = 2.0 MHz
        let inv_tau = 1.0 / tau_s;
        let expected_par_max = inv_tau / std::f64::consts::E;

        // Exact peak at n = 1/tau for paralyzable model
        let m_peak = observed_rate_paralyzable(inv_tau, tau_s);
        assert!(
            (m_peak - expected_par_max).abs() / expected_par_max < 1e-12,
            "paralyzable peak {m_peak} != {expected_par_max}"
        );
        for factor in [0.5, 0.9, 0.99, 1.01, 1.1, 2.5, 5.0] {
            let m_off = observed_rate_paralyzable(factor * inv_tau, tau_s);
            assert!(
                m_off < m_peak,
                "paralyzable rate at {factor}/tau ({m_off}) must be strictly below peak {m_peak}"
            );
        }

        // Exact asymptote 1/tau for non-paralyzable model
        let m_half = observed_rate_non_paralyzable(inv_tau, tau_s);
        assert!((m_half - 0.5 * inv_tau).abs() / inv_tau < 1e-12);
        let m_high = observed_rate_non_paralyzable(2_000.0 * inv_tau, tau_s);
        assert!(m_high < inv_tau);
        assert!(
            (inv_tau - m_high) / inv_tau < 1e-3,
            "non-paralyzable must approach 1/tau asymptote: got {m_high} vs {inv_tau}"
        );

        // Verify Monte Carlo convergence to analytical formulas for both models
        let synth = TransportArtifact {
            engine: "synthetic".to_string(),
            source_energy_kev: 511.0,
            crystal_thickness_mm: 20.0,
            interacting_events: 40_000,
            geometric_efficiency: 1.0,
            total_primaries: 40_000,
            isotope: None,
            events: (0..40_000)
                .map(|i| TransportEvent {
                    event_id: i,
                    edep_kev: 511.0,
                    interaction: "photoelectric".to_string(),
                })
                .collect(),
        };
        let shape = CrystalShape::Cylinder { radius_mm: 10.0 };
        let f_om = solid_angle_fraction(&shape, 20.0);
        let act_for_inv_tau = inv_tau / f_om;

        let (_, rep_par) = apply_dead_time_and_pileup(
            &synth,
            &DeadTimeSimParams {
                model: DeadTimeModel::Paralyzable,
                activity_bq: act_for_inv_tau,
                distance_mm: 20.0,
                shape: shape.clone(),
                dead_time_ns: 500.0,
                pileup_resolving_ns: 150.0,
                gamma_multiplicity: 1.0,
                seed: 2026,
            },
        );
        assert!(
            (rep_par.mc_observed_rate_hz - expected_par_max).abs() / expected_par_max < 0.03,
            "MC paralyzable peak {:.1} vs analytic {:.1}",
            rep_par.mc_observed_rate_hz,
            expected_par_max
        );

        let (_, rep_np) = apply_dead_time_and_pileup(
            &synth,
            &DeadTimeSimParams {
                model: DeadTimeModel::NonParalyzable,
                activity_bq: act_for_inv_tau,
                distance_mm: 20.0,
                shape: shape.clone(),
                dead_time_ns: 500.0,
                pileup_resolving_ns: 150.0,
                gamma_multiplicity: 1.0,
                seed: 2026,
            },
        );
        assert!(
            (rep_np.mc_observed_rate_hz - 0.5 * inv_tau).abs() / (0.5 * inv_tau) < 0.03,
            "MC non-paralyzable rate {:.1} vs analytic {:.1}",
            rep_np.mc_observed_rate_hz,
            0.5 * inv_tau
        );
    }

    #[test]
    fn high_activity_produces_2x511_kev_stochastic_pileup_sum_peak_in_mca() {
        let cat = Catalog::load_from_dir(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        // Linear dynode PMT avoids SiPM microcell compression so 2 x 511 = 1022 keV scales linearly
        let pmt = cat.get("hamamatsu.r9880u_110").unwrap();
        let shape = CrystalShape::Box {
            half_x_mm: 10.0,
            half_y_mm: 10.0,
        };
        let base_tr = run_lod0_transport_shaped(511.0, 25_000, 20.0, shape.clone(), lyso, 77);

        // Low activity (1 kBq @ 50 mm): negligible pile-up
        let (tr_low, rep_low) = apply_dead_time_and_pileup(
            &base_tr,
            &DeadTimeSimParams {
                model: DeadTimeModel::NonParalyzable,
                activity_bq: 1.0e3,
                distance_mm: 50.0,
                shape: shape.clone(),
                dead_time_ns: 400.0,
                pileup_resolving_ns: 200.0,
                gamma_multiplicity: 1.0,
                seed: 77,
            },
        );
        let low_sum_1022 = tr_low
            .events
            .iter()
            .filter(|e| (1010.0..=1034.0).contains(&e.edep_kev))
            .count();
        assert_eq!(low_sum_1022, 0);
        assert!(rep_low.pileup_events <= 2);

        // High activity (40 MBq @ 20 mm): strong stochastic pile-up -> clear 2 x 511 = 1022 keV sum peak
        let (tr_hi, rep_hi) = apply_dead_time_and_pileup(
            &base_tr,
            &DeadTimeSimParams {
                model: DeadTimeModel::NonParalyzable,
                activity_bq: 40.0e6,
                distance_mm: 20.0,
                shape: shape.clone(),
                dead_time_ns: 400.0,
                pileup_resolving_ns: 220.0,
                gamma_multiplicity: 1.0,
                seed: 77,
            },
        );
        let hi_sum_1022 = tr_hi
            .events
            .iter()
            .filter(|e| (1010.0..=1034.0).contains(&e.edep_kev))
            .count();
        assert!(
            hi_sum_1022 >= 80,
            "expected prominent 2x511 keV (1022 keV) sum peak events at high activity, got {hi_sum_1022}"
        );
        assert!(rep_hi.pileup_events > 200);
        assert!(rep_hi.dead_time_loss_pct > 15.0);

        // Propagate through sensor -> TIA electronics -> MCA spectrum and verify 2*V_511 peak bins
        let sen_hi = run_sensor_response(
            &tr_hi,
            lyso,
            pmt,
            0.55,
            900.0,
            293.15,
            SensorCalibOverride::default(),
            77,
        );
        let el_hi = run_lod0_electronics(&sen_hi, 30.0, 120.0, 293.15, 3300.0, 77);
        let an_hi = run_analysis(&tr_hi, &sen_hi, &el_hi, 96);
        assert!(
            an_hi.energy_scale_kev_per_mv > 0.0,
            "valid keV/mV calibration"
        );
        let sum_peak_counts: u32 = an_hi
            .mca
            .bin_centers_mv
            .iter()
            .zip(an_hi.mca.counts.iter())
            .filter(|(&mv, _)| {
                let e_kev = mv * an_hi.energy_scale_kev_per_mv;
                (940.0..=1100.0).contains(&e_kev)
            })
            .map(|(_, &c)| c)
            .sum();
        assert!(
            sum_peak_counts >= 60,
            "expected >= 60 MCA counts in 2x511 keV (1022 keV) sum-peak ROI, got {sum_peak_counts}"
        );
    }

    /// Synthetic spectrum: 511 keV with probability `f_a`, otherwise 200 keV. No sum of these
    /// lines other than 511 + 511 lands on 1022 keV.
    fn synthetic_transport(n: usize, f_a: f64, seed: u64) -> TransportArtifact {
        let mut rng = Rng::new(seed);
        let events = (0..n)
            .map(|i| TransportEvent {
                event_id: i,
                edep_kev: if rng.next_f64() < f_a { 511.0 } else { 200.0 },
                interaction: "photo".to_string(),
            })
            .collect();
        TransportArtifact {
            engine: "synthetic".to_string(),
            source_energy_kev: 511.0,
            crystal_thickness_mm: 10.0,
            interacting_events: n,
            total_primaries: n,
            isotope: None,
            events,
            geometric_efficiency: 1.0,
        }
    }

    fn run_at(
        tr: &TransportArtifact,
        model: DeadTimeModel,
        true_rate_hz: f64,
        tau_ns: f64,
        tau_p_ns: f64,
        seed: u64,
    ) -> (TransportArtifact, DeadTimeReport) {
        let shape = CrystalShape::Cylinder { radius_mm: 10.0 };
        let f = solid_angle_fraction(&shape, 50.0);
        let (out, rep) = apply_dead_time_and_pileup(
            tr,
            &DeadTimeSimParams {
                model,
                activity_bq: true_rate_hz / f,
                distance_mm: 50.0,
                shape,
                dead_time_ns: tau_ns,
                pileup_resolving_ns: tau_p_ns,
                gamma_multiplicity: 1.0,
                seed,
            },
        );
        assert!((rep.true_rate_hz / true_rate_hz - 1.0).abs() < 1e-9);
        (out, rep)
    }

    /// Benchmark i (validation/benchmarks/i_dead_time_pileup): event-by-event MC vs closed forms.
    #[test]
    fn dead_time_mc_matches_closed_forms() {
        const N: usize = 200_000;
        const F_A: f64 = 0.4;
        let tr = synthetic_transport(N, F_A, 11);
        let tau_ns = 1000.0;
        let tau_s = tau_ns * 1e-9;
        let mut worst_i1 = 0.0f64;
        let mut worst_i2 = 0.0f64; // in sigma
        let mut worst_i3 = 0.0f64; // in sigma
        let mut seed = 100u64;

        // i1: throughput, no pile-up window.
        for model in [DeadTimeModel::NonParalyzable, DeadTimeModel::Paralyzable] {
            for x in [0.01, 0.1, 0.5, 1.0, 2.0] {
                seed += 1;
                let n = x / tau_s;
                let (_, rep) = run_at(&tr, model, n, tau_ns, 0.0, seed);
                let dev = rep.mc_observed_rate_hz / rep.analytic_observed_rate_hz - 1.0;
                let sigma = 1.0 / (rep.recorded_events as f64).sqrt();
                eprintln!(
                    "benchmark i1 {model:?} n*tau={x}: m_mc={:.1} m_an={:.1} dev={dev:+.5} sigma={sigma:.5}",
                    rep.mc_observed_rate_hz, rep.analytic_observed_rate_hz
                );
                assert!(
                    dev.abs() <= (3.0 * sigma).max(0.01),
                    "i1 {model:?} n*tau={x}: dev {dev:+.5}, sigma {sigma:.5}"
                );
                worst_i1 = worst_i1.max(dev.abs());
            }
        }

        // i2 + i3: pile-up fraction and 511+511 sum-peak fraction at n*tau = 0.5.
        let n = 0.5 / tau_s;
        for model in [
            DeadTimeModel::None,
            DeadTimeModel::NonParalyzable,
            DeadTimeModel::Paralyzable,
        ] {
            for y in [0.01, 0.05, 0.2] {
                seed += 1;
                let tau_p_ns = y / n * 1e9;
                let (out, rep) = run_at(&tr, model, n, tau_ns, tau_p_ns, seed);
                let rec = rep.recorded_events as f64;
                let p_an = 1.0 - (-y).exp();
                let p_mc = rep.pileup_events as f64 / rec;
                let s2 = (p_an * (1.0 - p_an) / rec).sqrt();
                let f_an = y * (-y).exp() * F_A * F_A;
                let sum_peak = out
                    .events
                    .iter()
                    .filter(|e| (e.edep_kev - 1022.0).abs() < 1e-6)
                    .count();
                let f_mc = sum_peak as f64 / rec;
                let s3 = (f_an * (1.0 - f_an) / rec).sqrt();
                let z2 = (p_mc - p_an) / s2;
                let z3 = (f_mc - f_an) / s3;
                eprintln!(
                    "benchmark i2/i3 {model:?} n*tau_p={y}: P_mc={p_mc:.5} P_an={p_an:.5} z={z2:+.2} | F_mc={f_mc:.6} F_an={f_an:.6} z={z3:+.2}"
                );
                assert!(z2.abs() <= 3.0, "i2 {model:?} n*tau_p={y}: z = {z2:+.2}");
                assert!(z3.abs() <= 3.0, "i3 {model:?} n*tau_p={y}: z = {z3:+.2}");
                worst_i2 = worst_i2.max(z2.abs());
                worst_i3 = worst_i3.max(z3.abs());
            }
        }
        eprintln!(
            "benchmark i: i1_max_rel={worst_i1:.5} i2_max_z={worst_i2:.2} i3_max_z={worst_i3:.2}"
        );
    }

    /// Benchmark i4 (validation/benchmarks/i_dead_time_pileup): open experimental dead-time
    /// validation against PTB/INRIM ID220 free-running SPAD measurements
    /// (Georgieva et al., Appl. Phys. Lett. 118, 174002, 2021; Zenodo doi:10.5281/zenodo.4483256,
    /// CC-BY-4.0; hardware dead time tau = 20.31 us).
    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn i4_ptb_zenodo_4483256_real_dead_time_validation() {
        let csv_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../validation/benchmarks/i_dead_time_pileup/ptb_spad_deadtime_4483256.csv");
        let text = std::fs::read_to_string(&csv_path)
            .unwrap_or_else(|e| panic!("failed reading {}: {e}", csv_path.display()));
        let mut pts: Vec<(u32, f64, f64)> = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("freq_khz") {
                continue;
            }
            let c: Vec<&str> = line.split(',').collect();
            let f_khz: u32 = c[0].parse().unwrap();
            let n_click: f64 = c[2].parse().unwrap();
            let n_dark: f64 = c[3].parse().unwrap();
            pts.push((f_khz, n_click, n_dark));
        }
        assert_eq!(pts.len(), 57, "expected 57 PTB/INRIM points (3 x 19)");

        // 1) Zero-fit test at paper's stated tau = 20.31 us: live-time fraction f_live = 1 - m*tau.
        let tau_paper_s = 20.31e-6;
        let mut sum_sq = 0.0;
        let mut max_err = 0.0_f64;
        for f_khz in [30u32, 80, 130] {
            let grp: Vec<(f64, f64)> = pts
                .iter()
                .filter(|(f, _, _)| *f == f_khz)
                .map(|&(_, nc, nd)| (nc, nd))
                .collect();
            let (nc0, nd0_obs) = grp[0];
            let nd0 = nd0_obs / (1.0 - nc0 * tau_paper_s);
            for (nc, nd) in grp {
                let pred = nd0 * (1.0 - nc * tau_paper_s);
                let err = (nd - pred).abs() / nd0;
                max_err = max_err.max(err);
                sum_sq += err * err;
            }
        }
        let rms_zerofit = (sum_sq / pts.len() as f64).sqrt();
        assert!(
            rms_zerofit < 0.05 && max_err < 0.08,
            "zero-fit tau=20.31 us live-time RMS={rms_zerofit:.4}, max={max_err:.4}"
        );

        // 2) OLS linear regression N_dark = N_d0 - (N_d0 * tau_eff) * N_click across all 57 points.
        let n = pts.len() as f64;
        let mx = pts.iter().map(|p| p.1).sum::<f64>() / n;
        let my = pts.iter().map(|p| p.2).sum::<f64>() / n;
        let sxx = pts.iter().map(|p| (p.1 - mx).powi(2)).sum::<f64>();
        let sxy = pts.iter().map(|p| (p.1 - mx) * (p.2 - my)).sum::<f64>();
        let slope = sxy / sxx;
        let nd0_fit = my - slope * mx;
        let tau_fit_s = -slope / nd0_fit;
        let tau_rel_err = (tau_fit_s - tau_paper_s).abs() / tau_paper_s;
        let ss_res: f64 = pts
            .iter()
            .map(|p| (p.2 - (nd0_fit + slope * p.1)).powi(2))
            .sum();
        let ss_tot: f64 = pts.iter().map(|p| (p.2 - my).powi(2)).sum();
        let r2 = 1.0 - ss_res / ss_tot;
        assert!(
            tau_rel_err <= 0.05 && r2 >= 0.99,
            "fitted tau={:.3} us (rel_err={:.3}), R^2={:.5}",
            tau_fit_s * 1e6,
            tau_rel_err,
            r2
        );

        // 3) Model discrimination + event-by-event MC check at highest PTB rate (41.45 kHz):
        //    m*tau = 0.842 > 1/e = 0.368 rules out Paralyzable (ceiling 1/(e*tau) = 18.1 kHz).
        let max_click = pts.iter().map(|p| p.1).fold(0.0_f64, f64::max);
        let par_ceiling = 1.0 / (std::f64::consts::E * tau_paper_s);
        assert!(
            max_click > 2.0 * par_ceiling,
            "PTB max click {max_click:.1} Hz must exceed paralyzable ceiling {par_ceiling:.1} Hz"
        );
        let n_true_eq = max_click / (1.0 - max_click * tau_paper_s);
        let tr = synthetic_transport(100_000, 0.5, 4483256);
        let (_, rep) = run_at(
            &tr,
            DeadTimeModel::NonParalyzable,
            n_true_eq,
            tau_paper_s * 1e9,
            0.0,
            4483256,
        );
        let mc_rel_err = (rep.mc_observed_rate_hz - max_click).abs() / max_click;
        assert!(
            mc_rel_err < 0.015,
            "MC non-paralyzable rate {:.1} Hz vs PTB {:.1} Hz (rel_err={mc_rel_err:.4})",
            rep.mc_observed_rate_hz,
            max_click
        );
        eprintln!(
            "benchmark i4 PTB Zenodo 4483256: zero-fit tau=20.31us RMS={:.2}% max={:.2}% | fit tau={:.3}us (rel={:.2}%, R2={:.5}) | MC@41.45kHz={:.1}Hz (rel={:.2}%)",
            rms_zerofit * 100.0,
            max_err * 100.0,
            tau_fit_s * 1e6,
            tau_rel_err * 100.0,
            r2,
            rep.mc_observed_rate_hz,
            mc_rel_err * 100.0
        );
    }
}
