//! Thermally activated annealing (Moll/Hamburg-style) and time-dependent
//! damage profiles for SiPM radiation damage.
//!
//! The surviving fraction of irradiation-induced damage after an annealing
//! time `t` at temperature `T` follows an Arrhenius law:
//!
//! `τ(T) = τ0 · exp(Ea / (kB·T))`,  `A(t, T) = exp(-t / τ(T))`.
//!
//! [`damage_profile`] integrates the accumulation ODE
//! `dD/dt = r(t) - D/τ(T)` exactly over piecewise-constant steps, giving the
//! time-dependent effective-fluence profile with thermal annealing included.

use serde::{Deserialize, Serialize};

/// Boltzmann constant [eV/K] (CODATA 2018).
pub const KB_EV_PER_K: f64 = 8.617_333_262e-5;

/// Arrhenius annealing time constant `τ(T) = τ0 · exp(Ea / (kB·T))` [s].
///
/// `tau0_s` > 0, `ea_ev` >= 0, `t_k` > 0 and all finite. Never panics.
pub fn annealing_tau_s(tau0_s: f64, ea_ev: f64, t_k: f64) -> Result<f64, String> {
    if !tau0_s.is_finite() || tau0_s <= 0.0 {
        return Err(format!("tau0 must be finite and > 0 (got {tau0_s})"));
    }
    if !ea_ev.is_finite() || ea_ev < 0.0 {
        return Err(format!("Ea must be finite and >= 0 (got {ea_ev})"));
    }
    if !t_k.is_finite() || t_k <= 0.0 {
        return Err(format!("temperature must be finite and > 0 K (got {t_k})"));
    }
    let expo = ea_ev / (KB_EV_PER_K * t_k);
    if expo > 700.0 {
        return Err(format!("Arrhenius exponent too large: {expo}"));
    }
    Ok(tau0_s * expo.exp())
}

/// Surviving damage fraction `A = exp(-t / τ(T))` ∈ (0, 1] after annealing
/// time `t_s` at temperature `t_k`. Never panics.
pub fn anneal_fraction(tau0_s: f64, ea_ev: f64, t_k: f64, t_s: f64) -> Result<f64, String> {
    let tau = annealing_tau_s(tau0_s, ea_ev, t_k)?;
    if !t_s.is_finite() || t_s < 0.0 {
        return Err(format!(
            "annealing time must be finite and >= 0 (got {t_s})"
        ));
    }
    let ratio = t_s / tau;
    if ratio > 700.0 {
        return Err(format!("annealing exponent too large: {ratio}"));
    }
    Ok((-ratio).exp())
}

/// One constant-flux irradiation step of the time profile.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct IrradiationStep {
    /// Step duration [s], >= 0.
    pub dt_s: f64,
    /// Incident 1 MeV neutron-equivalent flux rate [n_eq/cm^2/s], >= 0.
    /// (Apply [`crate::niel::NielFactors::phi_eq`] to a raw particle flux first.)
    pub flux_eq_cm2_s: f64,
    /// Step temperature [K], > 0.
    pub t_k: f64,
}

/// Time-dependent damage profile: effective equivalent fluence [n_eq/cm^2]
/// accumulated (after thermal annealing) at the end of each step.
///
/// Per step the accumulation ODE `dD/dt = r - D/τ(T)` is solved exactly:
/// `D_{i+1} = D_i·exp(-dt/τ) + r·τ·(1 - exp(-dt/τ))`.
///
/// Returns one value per input step (empty slice => empty vec). Never panics.
pub fn damage_profile(
    steps: &[IrradiationStep],
    tau0_s: f64,
    ea_ev: f64,
) -> Result<Vec<f64>, String> {
    if !tau0_s.is_finite() || tau0_s <= 0.0 {
        return Err(format!("tau0 must be finite and > 0 (got {tau0_s})"));
    }
    if !ea_ev.is_finite() || ea_ev < 0.0 {
        return Err(format!("Ea must be finite and >= 0 (got {ea_ev})"));
    }
    let mut out = Vec::with_capacity(steps.len());
    let mut d = 0.0_f64;
    for (i, s) in steps.iter().enumerate() {
        if !s.dt_s.is_finite() || s.dt_s < 0.0 {
            return Err(format!(
                "step {i}: dt must be finite and >= 0 (got {})",
                s.dt_s
            ));
        }
        if !s.flux_eq_cm2_s.is_finite() || s.flux_eq_cm2_s < 0.0 {
            return Err(format!(
                "step {i}: flux must be finite and >= 0 (got {})",
                s.flux_eq_cm2_s
            ));
        }
        if !s.t_k.is_finite() || s.t_k <= 0.0 {
            return Err(format!(
                "step {i}: temperature must be finite and > 0 K (got {})",
                s.t_k
            ));
        }
        let tau = annealing_tau_s(tau0_s, ea_ev, s.t_k)?;
        let decay = (-s.dt_s / tau).exp();
        // Exact solution for constant rate within the step:
        // D' = D·decay + r·τ·(1 - decay)
        d = d * decay + s.flux_eq_cm2_s * tau * (1.0 - decay);
        out.push(d);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrhenius_tau_decreases_with_temperature() {
        let cold = annealing_tau_s(1.0, 0.5, 200.0).unwrap();
        let hot = annealing_tau_s(1.0, 0.5, 300.0).unwrap();
        assert!(hot < cold);
        assert!(hot > 0.0 && cold > 0.0);
    }

    #[test]
    fn zero_activation_energy_gives_constant_tau() {
        for t in [100.0, 293.0, 500.0] {
            let tau = annealing_tau_s(3.5, 0.0, t).unwrap();
            assert!((tau - 3.5).abs() < 1e-12);
        }
    }

    #[test]
    fn anneal_fraction_bounds_and_monotony() {
        // t = 0 => no annealing
        assert!((anneal_fraction(1.0, 0.3, 293.0, 0.0).unwrap() - 1.0).abs() < 1e-15);
        // longer annealing => more recovery
        let a1 = anneal_fraction(1.0, 0.3, 293.0, 10.0).unwrap();
        let a2 = anneal_fraction(1.0, 0.3, 293.0, 20.0).unwrap();
        assert!(a2 < a1 && a1 > 0.0 && a2 > 0.0);
        // hotter anneals faster
        let hot = anneal_fraction(1.0, 0.3, 400.0, 10.0).unwrap();
        assert!(hot < a1);
    }

    #[test]
    fn invalid_annealing_inputs_return_err() {
        assert!(annealing_tau_s(0.0, 0.3, 293.0).is_err());
        assert!(annealing_tau_s(-1.0, 0.3, 293.0).is_err());
        assert!(annealing_tau_s(1.0, -0.1, 293.0).is_err());
        assert!(annealing_tau_s(1.0, 0.3, 0.0).is_err());
        assert!(annealing_tau_s(1.0, 0.3, f64::NAN).is_err());
        assert!(anneal_fraction(1.0, 0.3, 293.0, -1.0).is_err());
        assert!(anneal_fraction(1.0, 0.3, 293.0, f64::INFINITY).is_err());
    }

    #[test]
    fn profile_zero_flux_stays_zero() {
        let steps = vec![
            IrradiationStep {
                dt_s: 10.0,
                flux_eq_cm2_s: 0.0,
                t_k: 293.0,
            },
            IrradiationStep {
                dt_s: 10.0,
                flux_eq_cm2_s: 0.0,
                t_k: 200.0,
            },
        ];
        let prof = damage_profile(&steps, 100.0, 0.5).unwrap();
        assert!(prof.iter().all(|&d| d == 0.0));
    }

    #[test]
    fn profile_constant_flux_approaches_steady_state() {
        // r·τ is the steady-state solution of dD/dt = r - D/τ.
        let tau0 = 1e6;
        let ea = 0.0; // τ = tau0 at any T
        let r = 1e9;
        let steps = vec![IrradiationStep {
            dt_s: 1e7,
            flux_eq_cm2_s: r,
            t_k: 293.0,
        }];
        let prof = damage_profile(&steps, tau0, ea).unwrap();
        let steady = r * tau0;
        // after 10τ the transient is < 0.005%
        assert!((prof[0] - steady).abs() < 1e-3 * steady);
    }

    #[test]
    fn profile_accumulates_and_anneals() {
        let steps = vec![
            IrradiationStep {
                dt_s: 100.0,
                flux_eq_cm2_s: 1e8,
                t_k: 293.0,
            },
            IrradiationStep {
                dt_s: 0.0,
                flux_eq_cm2_s: 0.0,
                t_k: 293.0,
            },
        ];
        let prof = damage_profile(&steps, 1e9, 0.0).unwrap();
        assert_eq!(prof.len(), 2);
        assert!(prof[0] > 0.0);
        // zero-duration step changes nothing
        assert_eq!(prof[1], prof[0]);
    }

    #[test]
    fn profile_hotter_step_anneals_more() {
        let cold = damage_profile(
            &[IrradiationStep {
                dt_s: 1000.0,
                flux_eq_cm2_s: 1e8,
                t_k: 250.0,
            }],
            1.0,
            0.5,
        )
        .unwrap();
        let hot = damage_profile(
            &[IrradiationStep {
                dt_s: 1000.0,
                flux_eq_cm2_s: 1e8,
                t_k: 350.0,
            }],
            1.0,
            0.5,
        )
        .unwrap();
        assert!(hot[0] < cold[0]);
    }

    #[test]
    fn profile_invalid_steps_return_err() {
        let good = IrradiationStep {
            dt_s: 1.0,
            flux_eq_cm2_s: 1.0,
            t_k: 293.0,
        };
        assert!(damage_profile(&[IrradiationStep { dt_s: -1.0, ..good }], 1.0, 0.0).is_err());
        assert!(damage_profile(
            &[IrradiationStep {
                flux_eq_cm2_s: -1.0,
                ..good
            }],
            1.0,
            0.0
        )
        .is_err());
        assert!(damage_profile(&[IrradiationStep { t_k: 0.0, ..good }], 1.0, 0.0).is_err());
        assert!(damage_profile(&[], 0.0, 0.0).is_err());
        assert!(damage_profile(&[], 1.0, -1.0).is_err());
        assert!(damage_profile(&[good], f64::NAN, 0.0).is_err());
    }

    #[test]
    fn empty_profile_is_empty() {
        assert!(damage_profile(&[], 1.0, 0.5).unwrap().is_empty());
    }
}
