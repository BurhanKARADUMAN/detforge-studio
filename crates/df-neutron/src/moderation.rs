//! Çok gruplu difüzyon, moderatör tanımları (HDPE/su/grafit) ve analitik
//! Fermi yaş / difüzyon uzunluğu.

use std::f64::consts::PI;

use crate::nuclear::{ATOMIC_MASS_CARBON, ATOMIC_MASS_PROTON};

/// A moderator material: scattering cross section, absorption cross section
/// (all in cm^-1) and its thickness (cm).
pub struct Moderator {
    pub name: &'static str,
    pub sigma_s: f64,
    pub sigma_a: f64,
    pub thickness_cm: f64,
}

impl Moderator {
    /// Total removal cross section of this moderator: sigma_tr = sigma_s + sigma_a.
    pub fn sigma_tr(&self) -> f64 {
        self.sigma_s + self.sigma_a
    }
}

/// Total removal cross section of a stack: sum of each moderator's sigma_tr.
pub fn total_sigma_tr(moderators: &[Moderator]) -> f64 {
    moderators.iter().map(|m| m.sigma_tr()).sum()
}

/// Total path length of a moderator stack: sum of thicknesses.
pub fn total_thickness(moderators: &[Moderator]) -> f64 {
    moderators.iter().map(|m| m.thickness_cm).sum()
}

/// Diffusion length Lambda = 1 / (sqrt(3) * sigma_tr) for the diffusion
/// equation with D = 1 / (3 * sigma_tr).
pub fn diffusion_length(sigma_tr_total: f64) -> f64 {
    1.0 / (3.0_f64.sqrt() * sigma_tr_total)
}

/// Flux attenuation behind a distance `depth_cm`: exp(-depth / Lambda).
pub fn thermal_flux_at(depth_cm: f64, sigma_tr_total: f64) -> f64 {
    if sigma_tr_total <= 0.0 || depth_cm <= 0.0 {
        return 1.0;
    }
    let lambda = diffusion_length(sigma_tr_total);
    if lambda <= 0.0 {
        return 1.0;
    }
    (-(depth_cm / lambda)).exp()
}

/// Fast group removal cross section (sum of sigma_s, fast neutrons scatter out)
/// and thermal group removal cross section (sum of sigma_a).
pub fn two_group_sigma_tr(moderators: &[Moderator]) -> (f64, f64) {
    let fast = moderators.iter().map(|m| m.sigma_s).sum();
    let thermal = moderators.iter().map(|m| m.sigma_a).sum();
    (fast, thermal)
}

/// Fermi age (standard slab form):
/// W = (3*pi/4) * (A1/A2)^(2/3) * path_length.
pub fn fermi_age(a1: f64, a2: f64, path_length: f64) -> f64 {
    (3.0 * PI / 4.0) * (a1 / a2).powf(2.0 / 3.0) * path_length
}

/// Fermi age of a moderator stack: proton/carbon atomic masses and the total
/// moderator path length.
pub fn fermi_age_for_moderators(moderators: &[Moderator]) -> f64 {
    let a1 = ATOMIC_MASS_PROTON;
    let a2 = ATOMIC_MASS_CARBON;
    fermi_age(a1, a2, total_thickness(moderators))
}

/// Moderators used by the crate (approximate literature values).
pub const MODERATORS: &[Moderator] = &[
    Moderator {
        name: "hdpe",
        sigma_s: 0.0006,
        sigma_a: 0.00002,
        thickness_cm: 5.0,
    },
    Moderator {
        name: "su",
        sigma_s: 0.0008,
        sigma_a: 0.0002,
        thickness_cm: 10.0,
    },
    Moderator {
        name: "grafit",
        sigma_s: 0.0005,
        sigma_a: 0.00001,
        thickness_cm: 10.0,
    },
];

/// Standard Bonner sphere HDPE diameters (inches): 2", 3", 5", 8", 10", 12".
pub const BONNER_DIAMETERS_IN: &[f64] = &[2.0, 3.0, 5.0, 8.0, 10.0, 12.0];

/// Analytic age-diffusion Bonner sphere response `R(D, E)` in cm² for a central
/// thermal `^6LiI(Eu)` detector inside an HDPE (`ρ = 0.95 g/cm³`) sphere of
/// diameter `diameter_in` inches (`0.0` = bare detector) at incident neutron
/// energy `energy_mev` (MeV).
///
/// Uses an ENDF-calibrated effective-range n–p + n–C scattering cross-section
/// model in HDPE (`L_s(E)` Fermi slowing-down length, `L_th = 2.65 cm` thermal
/// diffusion length). Note: this is a self-consistent analytic age-diffusion
/// kernel (not an MCNP/Geant4 experimental response matrix calibration).
pub fn bonner_sphere_response(diameter_in: f64, energy_mev: f64) -> f64 {
    if !diameter_in.is_finite() || !energy_mev.is_finite() || energy_mev <= 0.0 || diameter_in < 0.0
    {
        return 0.0;
    }
    const E_TH_MEV: f64 = 2.53e-8;
    const CORE_AREA_CM2: f64 = 0.25;
    const L_TH_CM: f64 = 2.65;
    const N_H_CM3: f64 = 8.15e22;
    const N_C_CM3: f64 = 4.075e22;

    let inv_v = (E_TH_MEV / energy_mev.max(E_TH_MEV)).sqrt();
    if diameter_in <= 1e-6 {
        return CORE_AREA_CM2 * inv_v;
    }
    let radius_cm = 0.5 * 2.54 * diameter_in;
    // Macroscopic elastic scattering in HDPE (effective-range n-p + n-C)
    let sigma_h_b = 20.4 / (1.0 + 3.8 * energy_mev.powf(0.75));
    let sigma_c_b = 4.7 / (1.0 + 0.25 * energy_mev);
    let sigma_s_cm1 = 1.0e-24 * (N_H_CM3 * sigma_h_b + N_C_CM3 * sigma_c_b);
    let mfp_cm = 1.0 / sigma_s_cm1.max(1.0e-9);
    let lethargy = (energy_mev / E_TH_MEV).max(1.0).ln();
    // Fermi slowing-down length L_s(E) in HDPE (cm)
    let l_s_cm = (0.55 * mfp_cm * mfp_cm * (1.0 + lethargy / 3.0)).sqrt();

    let direct_thermal = CORE_AREA_CM2 * inv_v * (-radius_cm / L_TH_CM).exp();
    let x = radius_cm / l_s_cm.max(1.0e-6);
    let moderation_kernel = 0.14
        * PI
        * radius_cm
        * radius_cm
        * (x * x)
        * (-x).exp()
        * (-radius_cm / (1.8 * L_TH_CM)).exp();
    // Smoothly suppress moderation pathway right at thermal where direct_thermal dominates
    let fast_weight = 1.0 - (-lethargy / 2.5).exp();
    (direct_thermal + fast_weight * moderation_kernel).max(0.0)
}

/// Finds the peak response energy (MeV) and peak response (cm²) of a Bonner
/// sphere across a log-spaced grid in `[e_min_mev, e_max_mev]`.
pub fn bonner_sphere_peak_energy_mev(
    diameter_in: f64,
    e_min_mev: f64,
    e_max_mev: f64,
    n_grid: usize,
) -> (f64, f64) {
    let n = n_grid.max(16);
    let lo = e_min_mev.max(1.0e-9).ln();
    let hi = e_max_mev.max(e_min_mev * 1.1).ln();
    let mut best_e = e_min_mev;
    let mut best_r = -1.0_f64;
    for i in 0..n {
        let frac = i as f64 / (n - 1) as f64;
        let e = (lo + frac * (hi - lo)).exp();
        let r = bonner_sphere_response(diameter_in, e);
        if r > best_r {
            best_r = r;
            best_e = e;
        }
    }
    (best_e, best_r.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bonner_response_guards_and_bare_1_over_v() {
        assert_eq!(bonner_sphere_response(-1.0, 1.0), 0.0);
        assert_eq!(bonner_sphere_response(5.0, 0.0), 0.0);
        assert_eq!(bonner_sphere_response(f64::NAN, 1.0), 0.0);
        assert_eq!(bonner_sphere_response(5.0, f64::INFINITY), 0.0);

        let bare_th = bonner_sphere_response(0.0, 2.53e-8);
        let bare_1mev = bonner_sphere_response(0.0, 1.0);
        assert!(bare_th > bare_1mev * 1000.0);
    }

    #[test]
    fn bonner_peak_energy_increases_monotonically_with_diameter() {
        let mut prev = 0.0;
        let mut peaks = Vec::new();
        for &d in BONNER_DIAMETERS_IN {
            let (e_peak, r_peak) = bonner_sphere_peak_energy_mev(d, 2.53e-8, 20.0, 240);
            assert!(r_peak > 0.0 && e_peak > prev);
            prev = e_peak;
            peaks.push(e_peak);
        }
        assert!(peaks[0] <= 0.05);
        assert!(*peaks.last().unwrap() >= 1.0);
    }
}
