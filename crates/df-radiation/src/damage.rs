//! SiPM radiation damage model (E7): dark-current increase, DCR growth,
//! breakdown-voltage shift and gain/PDE change as functions of the 1 MeV
//! neutron equivalent fluence `phi_eq` [n_eq/cm^2] and temperature.
//!
//! Core relations:
//! - `ΔI_dark = α(T, t_anneal) · Φ_eq · V_eff`, with
//!   `α(T) = α_ref · 2^((T - T_ref)/T2)` (same dark-current doubling-temperature
//!   convention as LOD-0 / `df-calib::hamburg`) and `Φ_eq` reduced by the
//!   thermal-annealing fraction `A(t_anneal, T) ∈ [0, 1]` from [`crate::annealing`].
//! - `ΔV_bd = k_vbd · Φ_eq` (linear in fluence, coefficient ÖLÇÜLMEDİ by default).
//! - `PDE(Φ_eq)/PDE0 = exp(-c·Φ_eq)` (saturating optical degradation).
//!
//! All coefficients that this project has not measured are `0.0` and documented
//! as ÖLÇÜLMEDİ. No function panics: invalid input yields `Err`.

use serde::{Deserialize, Serialize};

use crate::niel::{NielFactors, ParticleKind};

/// Default dark-current doubling temperature [K] for SiPMs (order-of-magnitude
/// literature value; project-specific value must come from calibration).
pub const DEFAULT_DCR_DOUBLING_TEMPERATURE_K: f64 = 8.0;

/// Temperature-independent SiPM damage coefficients + operating point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SipmDamageModel {
    /// Effective sensitive volume [cm^3].
    pub v_eff_cm3: f64,
    /// NIEL scaling factors per particle kind.
    pub niel: NielFactors,
    /// Reference (calibration) temperature [K], `T_ref > 0`.
    pub t_ref_k: f64,
    /// Baseline dark-current-rate density at `T_ref` [Hz/cm^3]. ÖLÇÜLMEDİ => 0.0.
    pub dcr_hz_per_cm3_ref: f64,
    /// Dark-current doubling temperature [K] (temperature acceleration of DCR).
    pub dcr_doubling_temperature_k: f64,
    /// Reference dark-current damage coefficient `α_ref`
    /// [1/(n_eq/cm^2)] at `T_ref`. Device-dependent; ÖLÇÜLMEDİ => 0.0.
    pub alpha_ref: f64,
    /// Breakdown-voltage shift coefficient [mV per n_eq/cm^2]. ÖLÇÜLMEDİ => 0.0.
    pub vbd_shift_mv_per_fluence: f64,
    /// PDE degradation coefficient [cm^2/n_eq]; `PDE ratio = exp(-c·Φ_eq)`.
    /// ÖLÇÜLMEDİ => 0.0 (no degradation).
    pub pde_degradation_coeff: f64,
}

impl SipmDamageModel {
    /// Conservative starting point: volumes/temperatures must still be supplied
    /// by the caller; all damage coefficients are 0 (ÖLÇÜLMEDİ) and NIEL factors
    /// are [`NielFactors::default`].
    pub fn new(v_eff_cm3: f64, t_ref_k: f64) -> Self {
        Self {
            v_eff_cm3,
            niel: NielFactors::default(),
            t_ref_k,
            dcr_hz_per_cm3_ref: 0.0,
            dcr_doubling_temperature_k: DEFAULT_DCR_DOUBLING_TEMPERATURE_K,
            alpha_ref: 0.0,
            vbd_shift_mv_per_fluence: 0.0,
            pde_degradation_coeff: 0.0,
        }
    }

    /// Validate the model configuration. Returns `Err(String)` describing the
    /// first offending field; never panics.
    pub fn validate(&self) -> Result<(), String> {
        self.niel.validate()?;
        for (name, v, min_inclusive) in [
            ("v_eff_cm3", self.v_eff_cm3, 0.0),
            ("t_ref_k", self.t_ref_k, f64::MIN),
            ("dcr_hz_per_cm3_ref", self.dcr_hz_per_cm3_ref, 0.0),
            (
                "dcr_doubling_temperature_k",
                self.dcr_doubling_temperature_k,
                0.0,
            ),
            ("alpha_ref", self.alpha_ref, 0.0),
            (
                "vbd_shift_mv_per_fluence",
                self.vbd_shift_mv_per_fluence,
                0.0,
            ),
            ("pde_degradation_coeff", self.pde_degradation_coeff, 0.0),
        ] {
            if !v.is_finite() {
                return Err(format!("'{name}' must be finite (got {v})"));
            }
            let strict_positive = name == "t_ref_k" || name == "dcr_doubling_temperature_k";
            if strict_positive {
                if v <= 0.0 {
                    return Err(format!("'{name}' must be > 0 (got {v})"));
                }
            } else if v < min_inclusive {
                return Err(format!("'{name}' must be >= {min_inclusive} (got {v})"));
            }
        }
        Ok(())
    }

    /// 1 MeV neutron equivalent fluence [n_eq/cm^2] for an incident fluence.
    pub fn phi_eq(&self, fluence_cm2: f64, kind: ParticleKind) -> Result<f64, String> {
        self.validate()?;
        self.niel.phi_eq(fluence_cm2, kind)
    }

    /// Temperature multiplier on the dark-current rate:
    /// `2^((T - T_ref)/T2)`, matching the LOD-0 / Hamburg convention.
    pub fn dcr_temperature_multiplier(&self, t_k: f64) -> Result<f64, String> {
        self.validate()?;
        if !t_k.is_finite() || t_k <= 0.0 {
            return Err(format!("temperature must be finite and > 0 K (got {t_k})"));
        }
        let expo = (t_k - self.t_ref_k) / self.dcr_doubling_temperature_k;
        // exp(expo * ln2) == 2^expo; clamp the exponent so huge (T-T_ref) cannot
        // overflow to inf silently for absurd inputs — callers see Err instead.
        if expo.abs() > 1024.0 {
            return Err(format!("temperature multiplier exponent too large: {expo}"));
        }
        Ok((expo * std::f64::consts::LN_2).exp())
    }

    /// Baseline (pre-irradiation) dark-current rate [Hz] at temperature `T`.
    pub fn baseline_dcr_hz(&self, t_k: f64) -> Result<f64, String> {
        self.validate()?;
        let mult = self.dcr_temperature_multiplier(t_k)?;
        Ok(self.dcr_hz_per_cm3_ref * self.v_eff_cm3 * mult)
    }

    /// Radiation-induced dark-current increase
    /// `ΔI_dark = α(T) · Φ_eff · V_eff` [Hz], where `Φ_eff = Φ_eq · A` and
    /// `A ∈ [0, 1]` is the surviving-annealing fraction
    /// ([`crate::annealing::anneal_fraction`]).
    pub fn dark_current_increase_hz(
        &self,
        phi_eq_cm2: f64,
        t_k: f64,
        anneal_fraction: f64,
    ) -> Result<f64, String> {
        self.validate()?;
        let mult = self.dcr_temperature_multiplier(t_k)?;
        check_phi_and_anneal(phi_eq_cm2, anneal_fraction)?;
        let alpha_t = self.alpha_ref * mult;
        Ok(alpha_t * phi_eq_cm2 * anneal_fraction * self.v_eff_cm3)
    }

    /// Total dark-current rate [Hz]: baseline(T) + radiation-induced increase.
    pub fn total_dcr_hz(
        &self,
        phi_eq_cm2: f64,
        t_k: f64,
        anneal_fraction: f64,
    ) -> Result<f64, String> {
        let baseline = self.baseline_dcr_hz(t_k)?;
        let increase = self.dark_current_increase_hz(phi_eq_cm2, t_k, anneal_fraction)?;
        Ok(baseline + increase)
    }

    /// Breakdown-voltage shift `ΔV_bd` [mV]; linear in fluence.
    pub fn vbd_shift_mv(&self, phi_eq_cm2: f64) -> Result<f64, String> {
        self.validate()?;
        if !phi_eq_cm2.is_finite() || phi_eq_cm2 < 0.0 {
            return Err(format!("phi_eq must be finite and >= 0 (got {phi_eq_cm2})"));
        }
        Ok(self.vbd_shift_mv_per_fluence * phi_eq_cm2)
    }

    /// PDE ratio `PDE(Φ_eq)/PDE0 = exp(-c·Φ_eq)` ∈ (0, 1].
    pub fn pde_ratio(&self, phi_eq_cm2: f64) -> Result<f64, String> {
        self.validate()?;
        if !phi_eq_cm2.is_finite() || phi_eq_cm2 < 0.0 {
            return Err(format!("phi_eq must be finite and >= 0 (got {phi_eq_cm2})"));
        }
        let expo = -self.pde_degradation_coeff * phi_eq_cm2;
        if expo.abs() > 700.0 {
            return Err(format!("PDE degradation exponent too large: {expo}"));
        }
        Ok(expo.exp())
    }

    /// Gain ratio `G(Φ_eq)/G0`. Assumes fixed bias/overvoltage and unchanged
    /// excess noise factor, so gain scales with PDE; the overvoltage change
    /// induced by `ΔV_bd` is a separate (E7.x) refinement.
    pub fn gain_ratio(&self, phi_eq_cm2: f64) -> Result<f64, String> {
        self.pde_ratio(phi_eq_cm2)
    }
}

fn check_phi_and_anneal(phi_eq_cm2: f64, anneal_fraction: f64) -> Result<(), String> {
    if !phi_eq_cm2.is_finite() || phi_eq_cm2 < 0.0 {
        return Err(format!("phi_eq must be finite and >= 0 (got {phi_eq_cm2})"));
    }
    if !anneal_fraction.is_finite() || !(0.0..=1.0).contains(&anneal_fraction) {
        return Err(format!(
            "anneal fraction must be in [0, 1] (got {anneal_fraction})"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> SipmDamageModel {
        SipmDamageModel {
            v_eff_cm3: 1e-3,
            niel: NielFactors::default(),
            t_ref_k: 293.0,
            dcr_hz_per_cm3_ref: 1e4,
            dcr_doubling_temperature_k: 8.0,
            alpha_ref: 1e-8,
            vbd_shift_mv_per_fluence: 0.5,
            pde_degradation_coeff: 1e-10,
        }
    }

    #[test]
    fn dark_current_increase_is_linear_in_fluence() {
        let m = model();
        let a = m.dark_current_increase_hz(1e10, 293.0, 1.0).unwrap();
        let b = m.dark_current_increase_hz(2e10, 293.0, 1.0).unwrap();
        assert!((b - 2.0 * a).abs() <= 1e-6 * a);
        // α(T_ref)=α_ref, A=1: ΔI = α_ref·Φ·V_eff
        assert!((a - 1e-8 * 1e10 * 1e-3).abs() < 1e-21);
    }

    #[test]
    fn dcr_doubles_every_doubling_temperature() {
        let m = model();
        let base = m.baseline_dcr_hz(293.0).unwrap();
        let hot = m.baseline_dcr_hz(293.0 + 8.0).unwrap();
        assert!((hot - 2.0 * base).abs() <= 1e-9 * base.max(1.0));
        let colder = m.baseline_dcr_hz(293.0 - 8.0).unwrap();
        assert!((colder - 0.5 * base).abs() <= 1e-9 * base.max(1.0));
    }

    #[test]
    fn annealing_reduces_dark_current_increase() {
        let m = model();
        let full = m.dark_current_increase_hz(1e11, 293.0, 1.0).unwrap();
        let annealed = m.dark_current_increase_hz(1e11, 293.0, 0.25).unwrap();
        assert!((annealed - 0.25 * full).abs() < 1e-12 * full.max(1.0));
        assert!(m.dark_current_increase_hz(1e11, 293.0, 0.0).unwrap() == 0.0);
    }

    #[test]
    fn total_dcr_adds_baseline_and_increase() {
        let m = model();
        let phi = 5e10;
        let total = m.total_dcr_hz(phi, 293.0, 1.0).unwrap();
        let baseline = m.baseline_dcr_hz(293.0).unwrap();
        let increase = m.dark_current_increase_hz(phi, 293.0, 1.0).unwrap();
        assert!((total - (baseline + increase)).abs() < 1e-12 * total.max(1.0));
    }

    #[test]
    fn vbd_shift_is_linear_and_pde_decreases() {
        let m = model();
        assert!((m.vbd_shift_mv(1e10).unwrap() - 5e9).abs() < 1.0);
        assert!((m.vbd_shift_mv(2e10).unwrap() - 1e10).abs() < 2.0);

        let r0 = m.pde_ratio(0.0).unwrap();
        let r1 = m.pde_ratio(1e10).unwrap();
        let r2 = m.pde_ratio(2e10).unwrap();
        assert!((r0 - 1.0).abs() < 1e-15);
        assert!(r1 < r0 && r2 < r1);
        assert!(r1 > 0.0 && r2 > 0.0);
        // gain ratio tracks PDE ratio at fixed bias
        assert_eq!(m.gain_ratio(1e10).unwrap(), r1);
    }

    #[test]
    fn invalid_inputs_return_err() {
        let m = model();
        assert!(m.dark_current_increase_hz(-1.0, 293.0, 1.0).is_err());
        assert!(m.dark_current_increase_hz(f64::NAN, 293.0, 1.0).is_err());
        assert!(m.dark_current_increase_hz(1.0, 293.0, 1.5).is_err());
        assert!(m.dark_current_increase_hz(1.0, 293.0, -0.1).is_err());
        assert!(m.dcr_temperature_multiplier(0.0).is_err());
        assert!(m.dcr_temperature_multiplier(-5.0).is_err());
        assert!(m.vbd_shift_mv(f64::INFINITY).is_err());
        assert!(m.pde_ratio(-1.0).is_err());

        let mut bad = model();
        bad.t_ref_k = 0.0;
        assert!(bad.validate().is_err());
        bad = model();
        bad.v_eff_cm3 = -1.0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn absurd_tematures_are_rejected_not_panicking() {
        let m = model();
        assert!(m.dcr_temperature_multiplier(1e300).is_err());
        assert!(m.pde_ratio(1e300).is_err());
    }

    #[test]
    fn model_roundtrips_through_json() {
        let m = model();
        let json = serde_json::to_string(&m).unwrap();
        let back: SipmDamageModel = serde_json::from_str(&json).unwrap();
        assert_eq!(back, m);
    }
}
