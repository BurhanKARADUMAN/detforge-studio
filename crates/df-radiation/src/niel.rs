//! NIEL (Non-Ionizing Energy Loss) scaling: conversion of any particle fluence
//! into the 1 MeV neutron equivalent fluence `phi_eq` [n_eq/cm^2].
//!
//! The relative damage per unit fluence of each particle kind, normalised to
//! 1 MeV neutrons (= 1.0 by definition), is carried by [`NielFactors`].

use serde::{Deserialize, Serialize};

/// Incident particle species relevant for SiPM displacement damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParticleKind {
    /// 1 MeV neutrons (damage reference).
    Neutron1mev,
    /// Protons (hadron therapy, space environment).
    Proton,
    /// Gamma / X-ray photons.
    Gamma,
    /// Electrons / betas.
    Electron,
}

impl ParticleKind {
    /// Stable lowercase label used in files and API payloads.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Neutron1mev => "neutron1mev",
            Self::Proton => "proton",
            Self::Gamma => "gamma",
            Self::Electron => "electron",
        }
    }

    /// Parse a label produced by [`ParticleKind::as_str`].
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "neutron1mev" | "neutron" => Ok(Self::Neutron1mev),
            "proton" => Ok(Self::Proton),
            "gamma" | "photon" => Ok(Self::Gamma),
            "electron" | "beta" => Ok(Self::Electron),
            other => Err(format!("unknown particle kind: {other:?}")),
        }
    }
}

/// Relative NIEL damage coefficients per particle kind, normalised so that
/// 1 MeV neutrons carry a factor of 1.0.
///
/// Defaults:
/// - `neutron_1mev = 1.0` (reference, by definition).
/// - `gamma = 0.0`: photons produce negligible *direct* displacement damage;
///   total-ionising-dose / oxide-charge effects are out of scope here.
/// - `proton`, `electron` = 1.0 are **placeholders (ÖLÇÜLMEDİ)**: the true
///   NIEL ratio is energy- and device-dependent and must be replaced by
///   calibrated values from irradiation campaigns before quantitative use.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NielFactors {
    pub neutron_1mev: f64,
    pub proton: f64,
    pub gamma: f64,
    pub electron: f64,
}

impl Default for NielFactors {
    fn default() -> Self {
        Self {
            neutron_1mev: 1.0,
            proton: 1.0,
            gamma: 0.0,
            electron: 1.0,
        }
    }
}

impl NielFactors {
    /// Damage coefficient of one particle kind.
    pub fn factor(&self, kind: ParticleKind) -> f64 {
        match kind {
            ParticleKind::Neutron1mev => self.neutron_1mev,
            ParticleKind::Proton => self.proton,
            ParticleKind::Gamma => self.gamma,
            ParticleKind::Electron => self.electron,
        }
    }

    /// Check that every coefficient is finite and non-negative.
    pub fn validate(&self) -> Result<(), String> {
        for (name, v) in [
            ("neutron_1mev", self.neutron_1mev),
            ("proton", self.proton),
            ("gamma", self.gamma),
            ("electron", self.electron),
        ] {
            if !v.is_finite() || v < 0.0 {
                return Err(format!(
                    "NIEL factor '{name}' must be finite and >= 0 (got {v})"
                ));
            }
        }
        Ok(())
    }

    /// 1 MeV neutron equivalent fluence [n_eq/cm^2] for an incident fluence
    /// [1/cm^2] of the given particle kind: `phi_eq = fluence * factor(kind)`.
    pub fn phi_eq(&self, fluence_cm2: f64, kind: ParticleKind) -> Result<f64, String> {
        self.validate()?;
        if !fluence_cm2.is_finite() || fluence_cm2 < 0.0 {
            return Err(format!(
                "fluence must be finite and >= 0 (got {fluence_cm2})"
            ));
        }
        Ok(fluence_cm2 * self.factor(kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutron_reference_is_identity() {
        let f = NielFactors::default();
        for fluence in [0.0, 1.0, 1e12, 7.5e9] {
            let eq = f.phi_eq(fluence, ParticleKind::Neutron1mev).unwrap();
            assert!((eq - fluence).abs() <= 1e-9 * fluence.max(1.0));
        }
    }

    #[test]
    fn custom_factors_scale_linearly() {
        let f = NielFactors {
            neutron_1mev: 2.0,
            proton: 0.5,
            gamma: 0.0,
            electron: 4.0,
        };
        assert!((f.phi_eq(100.0, ParticleKind::Proton).unwrap() - 50.0).abs() < 1e-12);
        assert!((f.phi_eq(100.0, ParticleKind::Electron).unwrap() - 400.0).abs() < 1e-9);
        assert_eq!(f.phi_eq(100.0, ParticleKind::Gamma).unwrap(), 0.0);
    }

    #[test]
    fn gamma_default_causes_no_displacement_damage() {
        let f = NielFactors::default();
        assert_eq!(f.phi_eq(1e10, ParticleKind::Gamma).unwrap(), 0.0);
    }

    #[test]
    fn invalid_inputs_return_err_not_panic() {
        let mut f = NielFactors::default();
        assert!(f.phi_eq(-1.0, ParticleKind::Proton).is_err());
        assert!(f.phi_eq(f64::NAN, ParticleKind::Proton).is_err());
        assert!(f.phi_eq(f64::INFINITY, ParticleKind::Proton).is_err());
        f.proton = -0.1;
        assert!(f.phi_eq(1.0, ParticleKind::Proton).is_err());
        f.proton = f64::NAN;
        assert!(f.validate().is_err());
    }

    #[test]
    fn parse_roundtrip() {
        for k in [
            ParticleKind::Neutron1mev,
            ParticleKind::Proton,
            ParticleKind::Gamma,
            ParticleKind::Electron,
        ] {
            assert_eq!(ParticleKind::parse(k.as_str()).unwrap(), k);
        }
        assert!(ParticleKind::parse("muon").is_err());
    }
}
