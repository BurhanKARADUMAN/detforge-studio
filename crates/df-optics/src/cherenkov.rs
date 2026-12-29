//! First-principles Frank-Tamm directional Cherenkov photon generator (TM.19).
//!
//! Zero free parameters:
//! - Relativistic electron velocity `beta(T_e) = sqrt(1 - (1 + T_e / (m_e c^2))^-2)`
//! - Exact Cherenkov threshold `beta > 1 / n(lambda)` (strictly zero yield below threshold)
//! - Frank-Tamm differential photon yield:
//!   `d^2 N / (dx dlambda) = (2 pi alpha / lambda^2) * (1 - 1 / (beta^2 n(lambda)^2))`
//! - Dispersive refractive index `n(lambda)` and group index `n_g(lambda) = n - lambda dn/dlambda`
//!   for BGO (`Bi4Ge3O12`, `[310, 700]` nm) and LYSO:Ce (`Lu1.8Y0.2SiO5`, `[390, 750]` nm)
//! - First-principles ICRU 37 collision + Sternheimer density-effect + Bethe-Heitler radiative
//!   electron stopping power and Continuous Slowing Down Approximation (CSDA) path integral
//! - Directional Cherenkov cone sampling with exact `cos(theta_C) = 1 / (beta * n(lambda))`

use crate::photon::PS_PER_MM_VACUUM;
use df_core::{Rng, ELECTRON_MASS_KEV};
use std::f64::consts::{LN_2, PI, TAU};

/// Fine-structure constant (CODATA 2022, `alpha ~ 1 / 137.035999177`).
pub const FINE_STRUCTURE_ALPHA: f64 = 7.297_352_564_3e-3;

/// Electron rest energy `m_e c^2` \[keV\] (CODATA 2022).
pub const ELECTRON_REST_MASS_KEV: f64 = ELECTRON_MASS_KEV;

/// Default BGO optical transparency band lower bound \[nm\] (UV cutoff ~305-310 nm).
pub const DEFAULT_BGO_LAMBDA_MIN_NM: f64 = 310.0;

/// Default BGO Cherenkov integration upper bound \[nm\].
pub const DEFAULT_BGO_LAMBDA_MAX_NM: f64 = 700.0;

/// Default LYSO:Ce transparency band lower bound \[nm\] (Ce3+ absorption edge, Gundacker 2020).
pub const DEFAULT_LYSO_LAMBDA_MIN_NM: f64 = 390.0;

/// Default LYSO:Ce Cherenkov integration upper bound \[nm\] (Gundacker 2020).
pub const DEFAULT_LYSO_LAMBDA_MAX_NM: f64 = 750.0;

/// `K / 2 = 2 pi N_A r_e^2 m_e c^2` \[MeV cm^2 / mol\] for ICRU 37 electron collision stopping power.
const BETHE_K_HALF_MEV_CM2_PER_MOL: f64 = 0.153_537_46;

/// `N_A alpha r_e^2` \[cm^2 / mol\] for low-energy Bethe-Heitler / Kramers radiative stopping power.
const RAD_PREFACTOR_CM2_PER_MOL: f64 = 3.489_603_5e-4;

/// Plasma-energy prefactor `hbar omega_p / sqrt(rho <Z/A>)` \[eV (cm^3/g)^(1/2)\].
const PLASMA_ENERGY_COEFF_EV: f64 = 28.816;

/// 8-point Gauss-Legendre positive abscissas and weights on `[-1, 1]`.
const GL8: [(f64, f64); 4] = [
    (0.183_434_642_495_65, 0.362_683_783_378_362),
    (0.525_532_409_916_329, 0.313_706_645_877_887),
    (0.796_666_477_413_627, 0.222_381_034_453_374),
    (0.960_289_856_497_536, 0.101_228_536_290_376),
];

fn gl8_result(f: &dyn Fn(f64) -> Result<f64, String>, a: f64, b: f64) -> Result<f64, String> {
    let (m, h) = (0.5 * (a + b), 0.5 * (b - a));
    let mut sum = 0.0;
    for &(x, w) in &GL8 {
        let fp = f(m + h * x)?;
        let fm = f(m - h * x)?;
        sum += w * (fp + fm);
    }
    Ok(sum * h)
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize3(v: [f64; 3]) -> Option<[f64; 3]> {
    if !v.iter().all(|c| c.is_finite()) {
        return None;
    }
    let m = dot3(v, v).sqrt();
    if m.is_finite() && m > f64::EPSILON {
        Some([v[0] / m, v[1] / m, v[2] / m])
    } else {
        None
    }
}

/// Exact right-handed orthonormal frame `(t1, t2, u)` around a unit axis `u`.
fn orthonormal_frame(u: [f64; 3]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let helper = if u[2].abs() <= u[0].abs() && u[2].abs() <= u[1].abs() {
        [0.0, 0.0, 1.0]
    } else if u[0].abs() <= u[1].abs() {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let c = [
        u[1] * helper[2] - u[2] * helper[1],
        u[2] * helper[0] - u[0] * helper[2],
        u[0] * helper[1] - u[1] * helper[0],
    ];
    let cm = dot3(c, c).sqrt();
    let t1 = [c[0] / cm, c[1] / cm, c[2] / cm];
    let t2 = [
        u[1] * t1[2] - u[2] * t1[1],
        u[2] * t1[0] - u[0] * t1[2],
        u[0] * t1[1] - u[1] * t1[0],
    ];
    (t1, t2, u)
}

fn validate_beta(beta: f64) -> Result<(), String> {
    if !beta.is_finite() || !(0.0..=1.0).contains(&beta) {
        return Err(format!("beta must be in [0, 1], got {beta}"));
    }
    Ok(())
}

fn validate_index(n: f64) -> Result<(), String> {
    if !n.is_finite() || n <= 0.0 {
        return Err(format!("refractive index must be > 0, got {n}"));
    }
    Ok(())
}

fn validate_lambda(lambda_nm: f64) -> Result<(), String> {
    if !lambda_nm.is_finite() || lambda_nm <= 0.0 {
        return Err(format!("wavelength_nm must be > 0, got {lambda_nm}"));
    }
    Ok(())
}

fn validate_lambda_range(lambda_min_nm: f64, lambda_max_nm: f64) -> Result<(), String> {
    validate_lambda(lambda_min_nm)?;
    validate_lambda(lambda_max_nm)?;
    if lambda_max_nm <= lambda_min_nm {
        return Err(format!(
            "lambda_max_nm ({lambda_max_nm}) must exceed lambda_min_nm ({lambda_min_nm})"
        ));
    }
    Ok(())
}

/// Relativistic electron speed `beta = v / c = sqrt(1 - (1 + T_e / (m_e c^2))^-2)`
/// from kinetic energy `kinetic_energy_kev >= 0`.
pub fn electron_beta(kinetic_energy_kev: f64) -> Result<f64, String> {
    if !kinetic_energy_kev.is_finite() || kinetic_energy_kev < 0.0 {
        return Err(format!(
            "kinetic_energy_kev ({kinetic_energy_kev}) must be finite and >= 0"
        ));
    }
    if kinetic_energy_kev == 0.0 {
        return Ok(0.0);
    }
    // Algebraically equivalent to sqrt(1 - (1 + T/mc^2)^-2) without cancellation at small T.
    let num = (kinetic_energy_kev * (kinetic_energy_kev + 2.0 * ELECTRON_REST_MASS_KEV)).sqrt();
    let den = kinetic_energy_kev + ELECTRON_REST_MASS_KEV;
    Ok((num / den).min(1.0))
}

/// Kinetic energy of a photoelectron ejected by a gamma ray of `gamma_energy_kev` from a shell
/// with binding energy `binding_energy_kev`.
pub fn gamma_photoelectron_kev(
    gamma_energy_kev: f64,
    binding_energy_kev: f64,
) -> Result<f64, String> {
    if !gamma_energy_kev.is_finite() || gamma_energy_kev <= 0.0 {
        return Err(format!(
            "gamma_energy_kev ({gamma_energy_kev}) must be finite and > 0"
        ));
    }
    if !binding_energy_kev.is_finite() || binding_energy_kev < 0.0 {
        return Err(format!(
            "binding_energy_kev ({binding_energy_kev}) must be finite and >= 0"
        ));
    }
    if gamma_energy_kev <= binding_energy_kev {
        return Err(format!(
            "gamma_energy_kev ({gamma_energy_kev}) must exceed binding_energy_kev ({binding_energy_kev})"
        ));
    }
    Ok(gamma_energy_kev - binding_energy_kev)
}

/// Kinetic energy of a Compton recoil electron for an incident gamma of `gamma_energy_kev`
/// scattered through cosine `cos_scatter in [-1, 1]`.
pub fn compton_recoil_kev(gamma_energy_kev: f64, cos_scatter: f64) -> Result<f64, String> {
    if !gamma_energy_kev.is_finite() || gamma_energy_kev <= 0.0 {
        return Err(format!(
            "gamma_energy_kev ({gamma_energy_kev}) must be finite and > 0"
        ));
    }
    if !cos_scatter.is_finite() || !(-1.0..=1.0).contains(&cos_scatter) {
        return Err(format!(
            "cos_scatter ({cos_scatter}) must be finite and in [-1, 1]"
        ));
    }
    let alpha = gamma_energy_kev / ELECTRON_REST_MASS_KEV;
    let scattered = gamma_energy_kev / (1.0 + alpha * (1.0 - cos_scatter));
    Ok((gamma_energy_kev - scattered).max(0.0))
}

/// Cherenkov velocity threshold `beta_th = 1 / n`.
pub fn cherenkov_threshold_beta(n: f64) -> Result<f64, String> {
    validate_index(n)?;
    Ok(1.0 / n)
}

/// Cherenkov kinetic energy threshold `T_th(n) = m_e c^2 (n / sqrt(n^2 - 1) - 1)` \[keV\].
/// Returns `Ok(None)` when `n <= 1` (no Cherenkov emission possible).
pub fn cherenkov_threshold_kev(n: f64) -> Result<Option<f64>, String> {
    validate_index(n)?;
    if n <= 1.0 {
        return Ok(None);
    }
    let gamma_th = n / (n * n - 1.0).sqrt();
    Ok(Some(ELECTRON_REST_MASS_KEV * (gamma_th - 1.0)))
}

/// Whether a particle with velocity `beta` exceeds the Cherenkov threshold `beta > 1 / n`.
pub fn is_above_threshold(beta: f64, n: f64) -> Result<bool, String> {
    validate_beta(beta)?;
    validate_index(n)?;
    Ok(beta * n > 1.0)
}

/// Cherenkov emission cone cosine `cos(theta_C) = 1 / (beta * n)`.
/// Returns `Ok(None)` at or below threshold (`beta * n <= 1`).
pub fn cherenkov_cone_cos(beta: f64, n: f64) -> Result<Option<f64>, String> {
    validate_beta(beta)?;
    validate_index(n)?;
    let bn = beta * n;
    if bn <= 1.0 {
        return Ok(None);
    }
    Ok(Some((1.0 / bn).clamp(0.0, 1.0)))
}

/// Frank-Tamm differential Cherenkov photon yield `d^2 N / (dx dlambda)` \[photons / (mm * nm)\]
/// for a unit-charge particle (`|z| = 1`) at velocity `beta`, refractive index `n`, and
/// wavelength `lambda_nm`. Returns `0.0` at or below threshold (`beta * n <= 1`).
pub fn frank_tamm_d2n_dx_dlambda(beta: f64, n: f64, lambda_nm: f64) -> Result<f64, String> {
    validate_beta(beta)?;
    validate_index(n)?;
    validate_lambda(lambda_nm)?;
    let bn = beta * n;
    if bn <= 1.0 {
        return Ok(0.0);
    }
    let sin2_theta_c = 1.0 - 1.0 / (bn * bn);
    // 1 mm = 1e6 nm; (dx_mm * 1e-3 m) * (dlambda_nm * 1e-9 m) / (lambda_nm * 1e-9 m)^2 = 1e6 / lambda_nm^2
    Ok((2.0 * PI * FINE_STRUCTURE_ALPHA * 1.0e6 / (lambda_nm * lambda_nm)) * sin2_theta_c)
}

/// Exact analytical closed-form Frank-Tamm yield for constant refractive index `n` and constant
/// velocity `beta` over track length `path_mm` and wavelength band `[lambda_min_nm, lambda_max_nm]`:
/// `N = 2 pi alpha * 1e6 * path_mm * (1 - 1 / (beta^2 n^2)) * (1 / lambda_min - 1 / lambda_max)`.
pub fn frank_tamm_analytic_constant_n(
    beta: f64,
    n: f64,
    path_mm: f64,
    lambda_min_nm: f64,
    lambda_max_nm: f64,
) -> Result<f64, String> {
    validate_beta(beta)?;
    validate_index(n)?;
    if !path_mm.is_finite() || path_mm <= 0.0 {
        return Err(format!("path_mm must be > 0, got {path_mm}"));
    }
    validate_lambda_range(lambda_min_nm, lambda_max_nm)?;
    let bn = beta * n;
    if bn <= 1.0 {
        return Ok(0.0);
    }
    let sin2 = 1.0 - 1.0 / (bn * bn);
    let prefactor = 2.0 * PI * FINE_STRUCTURE_ALPHA * 1.0e6 * path_mm;
    Ok(prefactor * sin2 * (1.0 / lambda_min_nm - 1.0 / lambda_max_nm))
}

/// Sample a unit photon emission direction on the Cherenkov cone around `electron_dir` with exact
/// polar cosine `cos(theta_C) = 1 / (beta * n)` and uniform azimuth in `[0, 2 pi)`.
/// Returns an explicit error if sub-threshold (`beta * n <= 1`) or if inputs are invalid.
pub fn sample_cherenkov_direction(
    electron_dir: [f64; 3],
    beta: f64,
    n: f64,
    rng: &mut Rng,
) -> Result<[f64; 3], String> {
    let e_hat = normalize3(electron_dir)
        .ok_or_else(|| format!("electron_dir must be non-zero, got {electron_dir:?}"))?;
    let Some(cos_c) = cherenkov_cone_cos(beta, n)? else {
        return Err(format!(
            "cannot sample Cherenkov cone at or below threshold: beta={beta}, n={n}, beta*n={}",
            beta * n
        ));
    };
    let sin_c = (1.0 - cos_c * cos_c).max(0.0).sqrt();
    let phi = TAU * rng.next_f64();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let (t1, t2, u) = orthonormal_frame(e_hat);
    let raw = [
        cos_c * u[0] + sin_c * (cos_phi * t1[0] + sin_phi * t2[0]),
        cos_c * u[1] + sin_c * (cos_phi * t1[1] + sin_phi * t2[1]),
        cos_c * u[2] + sin_c * (cos_phi * t1[2] + sin_phi * t2[2]),
    ];
    normalize3(raw).ok_or_else(|| "failed to normalize sampled Cherenkov direction".to_string())
}

/// Wavelength-dependent refractive index dispersion `n(lambda)`.
#[derive(Debug, Clone, PartialEq)]
pub enum DispersionModel {
    /// Non-dispersive constant refractive index.
    Constant(f64),
    /// Multi-term Sellmeier dispersion `n^2(lambda_um) = 1 + sum_i (B_i * lambda^2) / (lambda^2 - C_i)`,
    /// with `terms = [(B_i, C_i_um2)]` and wavelength converted to micrometers.
    Sellmeier { terms: Vec<(f64, f64)> },
    /// Piecewise-linear tabulated `(lambda_nm, n)` curve (strictly increasing wavelengths).
    Tabulated(Vec<(f64, f64)>),
}

impl DispersionModel {
    /// BGO (`Bi4Ge3O12`) normal-dispersion single-oscillator Sellmeier model covering `[310, 850]` nm.
    ///
    /// Grounded in Luxium/Saint-Gobain BGO datasheet `n(480 nm) = 2.15`
    /// (`library/scintillators/bgo/component.json`) and Williams et al. (1996), *Appl. Opt.* 35,
    /// 3562-3569 (cited via Gundacker et al. 2020, DOI `10.1088/1361-6560/ab63b4`,
    /// `n(632.8 nm) = 2.0975`; full text of Williams 1996 was not fetched offline, so this
    /// single-pole parameterization is a secondary representative fit yielding
    /// `n(310)=2.358, n(405)=2.201, n(480)=2.148, n(633)=2.098`).
    pub fn bgo() -> Self {
        Self::Sellmeier {
            terms: vec![(3.1466, 0.02979)],
        }
    }

    /// LYSO:Ce (`Lu1.8Y0.2SiO5`) normal-dispersion single-oscillator Sellmeier model covering
    /// `[310, 850]` nm.
    ///
    /// Grounded in `n(420 nm) = 1.820` (Gundacker et al. 2020 Table 2,
    /// DOI `10.1088/1361-6560/ab63b4`; `validation/tm8/criteria_tm8.json`) and representative red
    /// dispersion `n(632.8 nm) = 1.795` (single-pole approximation; yields
    /// `n(390)=1.827, n(420)=1.820, n(500)=1.807, n(700)=1.792`).
    pub fn lyso() -> Self {
        Self::Sellmeier {
            terms: vec![(2.1557, 0.011_955)],
        }
    }

    /// Validate dispersion parameters.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Constant(n) => validate_index(*n),
            Self::Sellmeier { terms } => {
                if terms.is_empty() {
                    return Err("Sellmeier dispersion requires at least one term".to_string());
                }
                for &(b, c) in terms {
                    if !b.is_finite() || b <= 0.0 {
                        return Err(format!("Sellmeier B must be > 0, got {b}"));
                    }
                    if !c.is_finite() || c < 0.0 {
                        return Err(format!("Sellmeier C must be >= 0, got {c}"));
                    }
                }
                Ok(())
            }
            Self::Tabulated(pts) => {
                if pts.len() < 2 {
                    return Err("tabulated dispersion requires at least 2 points".to_string());
                }
                for &(wl, n) in pts {
                    validate_lambda(wl)?;
                    validate_index(n)?;
                }
                if pts.windows(2).any(|w| w[1].0 <= w[0].0) {
                    return Err("tabulated wavelengths must be strictly increasing".to_string());
                }
                Ok(())
            }
        }
    }

    /// Phase refractive index `n(lambda_nm)`.
    pub fn refractive_index(&self, lambda_nm: f64) -> Result<f64, String> {
        validate_lambda(lambda_nm)?;
        self.validate()?;
        match self {
            Self::Constant(n) => Ok(*n),
            Self::Sellmeier { terms } => {
                let u = (lambda_nm * 1.0e-3).powi(2);
                let mut n2 = 1.0;
                for &(b, c) in terms {
                    let denom = u - c;
                    if denom <= 1.0e-12 {
                        return Err(format!(
                            "wavelength {lambda_nm} nm is at or below Sellmeier pole C={c} um^2"
                        ));
                    }
                    n2 += b * u / denom;
                }
                if !n2.is_finite() || n2 <= 0.0 {
                    return Err(format!(
                        "invalid n^2={n2} at wavelength {lambda_nm} nm in Sellmeier model"
                    ));
                }
                Ok(n2.sqrt())
            }
            Self::Tabulated(pts) => {
                let lo_wl = pts[0].0;
                let hi_wl = pts[pts.len() - 1].0;
                if !(lo_wl..=hi_wl).contains(&lambda_nm) {
                    return Err(format!(
                        "wavelength {lambda_nm} nm outside tabulated range [{lo_wl}, {hi_wl}] nm"
                    ));
                }
                let hi = pts.partition_point(|&(w, _)| w < lambda_nm).max(1);
                let lo = hi - 1;
                let t = (lambda_nm - pts[lo].0) / (pts[hi].0 - pts[lo].0);
                Ok(pts[lo].1 + t * (pts[hi].1 - pts[lo].1))
            }
        }
    }

    /// Group refractive index `n_g(lambda) = n(lambda) - lambda * dn/dlambda` governing optical
    /// wave-packet transit velocity `v_g = c / n_g`.
    pub fn group_index(&self, lambda_nm: f64) -> Result<f64, String> {
        let n = self.refractive_index(lambda_nm)?;
        match self {
            Self::Constant(_) => Ok(n),
            Self::Sellmeier { terms } => {
                let u = (lambda_nm * 1.0e-3).powi(2);
                let mut sum = 0.0;
                for &(b, c) in terms {
                    let denom = u - c;
                    sum += b * c * u / (denom * denom);
                }
                Ok(n + sum / n)
            }
            Self::Tabulated(pts) => {
                let hi = pts.partition_point(|&(w, _)| w < lambda_nm).max(1);
                let lo = hi - 1;
                let slope = (pts[hi].1 - pts[lo].1) / (pts[hi].0 - pts[lo].0);
                Ok(n - lambda_nm * slope)
            }
        }
    }
}

/// Integrate Frank-Tamm linear photon yield `dN / dx` \[photons / mm\] over
/// `[lambda_min_nm, lambda_max_nm]` for fixed velocity `beta` and dispersive medium `dispersion`,
/// using `n_panels` composite 8-point Gauss-Legendre panels.
pub fn frank_tamm_dn_dx(
    beta: f64,
    dispersion: &DispersionModel,
    lambda_min_nm: f64,
    lambda_max_nm: f64,
    n_panels: usize,
) -> Result<f64, String> {
    validate_beta(beta)?;
    dispersion.validate()?;
    validate_lambda_range(lambda_min_nm, lambda_max_nm)?;
    if n_panels == 0 {
        return Err("n_panels must be >= 1".to_string());
    }
    let width = (lambda_max_nm - lambda_min_nm) / n_panels as f64;
    let integrand = |wl: f64| -> Result<f64, String> {
        let n = dispersion.refractive_index(wl)?;
        frank_tamm_d2n_dx_dlambda(beta, n, wl)
    };
    let mut total = 0.0;
    for i in 0..n_panels {
        let a = lambda_min_nm + i as f64 * width;
        let b = a + width;
        total += gl8_result(&integrand, a, b)?;
    }
    Ok(total)
}

/// Elemental composition entry used to derive first-principles Bragg-rule stopping power.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementFraction {
    /// Atomic number `Z`.
    pub z: u32,
    /// Standard atomic mass `A` \[g / mol\].
    pub a_g_mol: f64,
    /// Mass fraction `w_i` in the compound (`sum w_i = 1`).
    pub mass_fraction: f64,
    /// ICRU Report 37 elemental mean excitation energy `I_i` \[eV\].
    pub mean_excitation_ev: f64,
}

/// First-principles Cherenkov radiator material (optical dispersion + electron CSDA stopping power).
#[derive(Debug, Clone, PartialEq)]
pub struct CherenkovRadiator {
    pub name: String,
    pub density_g_cm3: f64,
    /// Effective electron-to-mass ratio `<Z/A> = sum_i (w_i Z_i / A_i)` \[mol / g\].
    pub z_over_a: f64,
    /// Bragg-rule mean excitation energy `I` \[eV\].
    pub mean_excitation_ev: f64,
    /// Effective radiative atomic number `sum_i (w_i Z_i (Z_i + 1) / A_i) / <Z/A>`.
    pub z_rad_eff: f64,
    /// Primary heavy-element K-shell binding energy \[keV\] for 511 keV photoelectric emission.
    pub k_shell_binding_kev: f64,
    pub dispersion: DispersionModel,
    pub default_lambda_min_nm: f64,
    pub default_lambda_max_nm: f64,
    pub provenance: String,
}

impl CherenkovRadiator {
    /// Build a radiator from elemental mass fractions via ICRU Report 37 Bragg additivity.
    pub fn from_elements(
        name: &str,
        density_g_cm3: f64,
        elements: &[ElementFraction],
        k_shell_binding_kev: f64,
        dispersion: DispersionModel,
        lambda_range_nm: (f64, f64),
    ) -> Result<Self, String> {
        if name.trim().is_empty() {
            return Err("radiator name must not be empty".to_string());
        }
        if !density_g_cm3.is_finite() || density_g_cm3 <= 0.0 {
            return Err(format!(
                "density_g_cm3 ({density_g_cm3}) must be finite and > 0"
            ));
        }
        if !k_shell_binding_kev.is_finite() || k_shell_binding_kev < 0.0 {
            return Err(format!(
                "k_shell_binding_kev ({k_shell_binding_kev}) must be finite and >= 0"
            ));
        }
        if elements.is_empty() {
            return Err("elements slice must not be empty".to_string());
        }
        dispersion.validate()?;
        validate_lambda_range(lambda_range_nm.0, lambda_range_nm.1)?;

        let mut w_sum = 0.0;
        let mut z_over_a = 0.0;
        let mut z2_over_a = 0.0;
        let mut ln_i_weighted = 0.0;
        for el in elements {
            if el.z == 0 {
                return Err("element atomic number z must be >= 1".to_string());
            }
            if !el.a_g_mol.is_finite() || el.a_g_mol <= 0.0 {
                return Err(format!(
                    "element a_g_mol ({}) must be finite and > 0",
                    el.a_g_mol
                ));
            }
            if !el.mass_fraction.is_finite() || el.mass_fraction <= 0.0 {
                return Err(format!(
                    "element mass_fraction ({}) must be finite and > 0",
                    el.mass_fraction
                ));
            }
            if !el.mean_excitation_ev.is_finite() || el.mean_excitation_ev <= 0.0 {
                return Err(format!(
                    "element mean_excitation_ev ({}) must be finite and > 0",
                    el.mean_excitation_ev
                ));
            }
            let zf = el.z as f64;
            let term = el.mass_fraction * zf / el.a_g_mol;
            w_sum += el.mass_fraction;
            z_over_a += term;
            z2_over_a += term * (zf + 1.0);
            ln_i_weighted += term * el.mean_excitation_ev.ln();
        }
        if (w_sum - 1.0).abs() > 1.0e-3 {
            return Err(format!(
                "element mass fractions must sum to 1.0, got {w_sum}"
            ));
        }
        let mean_excitation_ev = (ln_i_weighted / z_over_a).exp();
        let z_rad_eff = z2_over_a / z_over_a;
        Ok(Self {
            name: name.to_string(),
            density_g_cm3,
            z_over_a,
            mean_excitation_ev,
            z_rad_eff,
            k_shell_binding_kev,
            dispersion,
            default_lambda_min_nm: lambda_range_nm.0,
            default_lambda_max_nm: lambda_range_nm.1,
            provenance: "custom elemental Bragg-rule radiator".to_string(),
        })
    }

    /// Attach a human-readable provenance/reference string.
    pub fn with_provenance(mut self, provenance: &str) -> Self {
        self.provenance = provenance.to_string();
        self
    }

    /// Bismuth germanate (`Bi4Ge3O12`, BGO) radiator.
    ///
    /// - Density `7.13 g/cm^3` and mass fractions (`Bi 0.6710, Ge 0.1749, O 0.1541`):
    ///   `library/scintillators/bgo/component.json` (Luxium/Saint-Gobain datasheet & NIST SRD 126).
    /// - Elemental mean excitation energies (`Bi 823 eV, Ge 350 eV, solid-oxide O 106 eV`):
    ///   ICRU Report 37 (1984) Tables 5.2-5.3.
    /// - Bi K-shell binding energy `90.526 keV` (`511 keV -> 420.474 keV` photoelectron; Gundacker
    ///   et al. 2020 Sect. 5.2, DOI `10.1088/1361-6560/ab63b4`).
    /// - Optical dispersion: [`DispersionModel::bgo`], default band `[310, 700]` nm.
    pub fn bgo() -> Self {
        let elements = [
            ElementFraction {
                z: 83,
                a_g_mol: 208.9804,
                mass_fraction: 0.6710,
                mean_excitation_ev: 823.0,
            },
            ElementFraction {
                z: 32,
                a_g_mol: 72.630,
                mass_fraction: 0.1749,
                mean_excitation_ev: 350.0,
            },
            ElementFraction {
                z: 8,
                a_g_mol: 15.999,
                mass_fraction: 0.1541,
                mean_excitation_ev: 106.0,
            },
        ];
        match Self::from_elements(
            "BGO",
            7.13,
            &elements,
            90.526,
            DispersionModel::bgo(),
            (DEFAULT_BGO_LAMBDA_MIN_NM, DEFAULT_BGO_LAMBDA_MAX_NM),
        ) {
            Ok(r) => r.with_provenance(
                "Bi4Ge3O12 rho=7.13 g/cm^3 (Luxium/NIST SRD 126); ICRU 37 Bragg I; \
                 Bi K-edge 90.526 keV; single-pole Sellmeier grounded in n(480)=2.15 \
                 and Williams et al. 1996 Appl. Opt. 35 3562-9 (cited via DOI 10.1088/1361-6560/ab63b4)",
            ),
            Err(_) => Self {
                name: "BGO".to_string(),
                density_g_cm3: 7.13,
                z_over_a: 0.4206,
                mean_excitation_ev: 483.4,
                z_rad_eff: 60.93,
                k_shell_binding_kev: 90.526,
                dispersion: DispersionModel::bgo(),
                default_lambda_min_nm: DEFAULT_BGO_LAMBDA_MIN_NM,
                default_lambda_max_nm: DEFAULT_BGO_LAMBDA_MAX_NM,
                provenance: "BGO fallback".to_string(),
            },
        }
    }

    /// Cerium-doped lutetium-yttrium oxyorthosilicate (`Lu1.8Y0.2SiO5`, LYSO:Ce) radiator.
    ///
    /// - Density `7.10 g/cm^3` and mass fractions (`Lu 0.7145, Y 0.0403, Si 0.0637, O 0.1815`):
    ///   `validation/tm8/xcom_lyso.json` & `library/scintillators/lyso_ce/component.json`.
    /// - Elemental mean excitation energies (`Lu 694 eV, Y 379 eV, Si 173 eV, solid-oxide O 106 eV`):
    ///   ICRU Report 37 (1984) Tables 5.2-5.3.
    /// - Lu K-shell binding energy `63.314 keV` (`511 keV -> 447.686 keV` photoelectron).
    /// - Optical dispersion: [`DispersionModel::lyso`], default band `[390, 750]` nm.
    pub fn lyso() -> Self {
        let elements = [
            ElementFraction {
                z: 71,
                a_g_mol: 174.967,
                mass_fraction: 0.7145,
                mean_excitation_ev: 694.0,
            },
            ElementFraction {
                z: 39,
                a_g_mol: 88.906,
                mass_fraction: 0.0403,
                mean_excitation_ev: 379.0,
            },
            ElementFraction {
                z: 14,
                a_g_mol: 28.085,
                mass_fraction: 0.0637,
                mean_excitation_ev: 173.0,
            },
            ElementFraction {
                z: 8,
                a_g_mol: 15.999,
                mass_fraction: 0.1815,
                mean_excitation_ev: 106.0,
            },
        ];
        match Self::from_elements(
            "LYSO:Ce",
            7.10,
            &elements,
            63.314,
            DispersionModel::lyso(),
            (DEFAULT_LYSO_LAMBDA_MIN_NM, DEFAULT_LYSO_LAMBDA_MAX_NM),
        ) {
            Ok(r) => r.with_provenance(
                "Lu1.8Y0.2SiO5 rho=7.10 g/cm^3 (xcom_lyso.json); ICRU 37 Bragg I; \
                 Lu K-edge 63.314 keV; single-pole Sellmeier grounded in n(420)=1.82 \
                 (Gundacker et al. 2020 DOI 10.1088/1361-6560/ab63b4)",
            ),
            Err(_) => Self {
                name: "LYSO:Ce".to_string(),
                density_g_cm3: 7.10,
                z_over_a: 0.4301,
                mean_excitation_ev: 410.9,
                z_rad_eff: 52.8,
                k_shell_binding_kev: 63.314,
                dispersion: DispersionModel::lyso(),
                default_lambda_min_nm: DEFAULT_LYSO_LAMBDA_MIN_NM,
                default_lambda_max_nm: DEFAULT_LYSO_LAMBDA_MAX_NM,
                provenance: "LYSO:Ce fallback".to_string(),
            },
        }
    }

    /// Validate all material properties.
    pub fn validate(&self) -> Result<(), String> {
        if !self.density_g_cm3.is_finite() || self.density_g_cm3 <= 0.0 {
            return Err(format!("bad density_g_cm3: {}", self.density_g_cm3));
        }
        if !self.z_over_a.is_finite() || self.z_over_a <= 0.0 {
            return Err(format!("invalid z_over_a: {}", self.z_over_a));
        }
        if !self.mean_excitation_ev.is_finite() || self.mean_excitation_ev <= 0.0 {
            return Err(format!(
                "invalid mean_excitation_ev: {}",
                self.mean_excitation_ev
            ));
        }
        if !self.z_rad_eff.is_finite() || self.z_rad_eff <= 0.0 {
            return Err(format!("invalid z_rad_eff: {}", self.z_rad_eff));
        }
        if !self.k_shell_binding_kev.is_finite() || self.k_shell_binding_kev < 0.0 {
            return Err(format!(
                "invalid k_shell_binding_kev: {}",
                self.k_shell_binding_kev
            ));
        }
        self.dispersion.validate()?;
        validate_lambda_range(self.default_lambda_min_nm, self.default_lambda_max_nm)?;
        Ok(())
    }

    /// Photoelectron kinetic energy \[keV\] for a `511 keV` gamma K-shell absorption in this radiator.
    pub fn photoelectron_511kev(&self) -> Result<f64, String> {
        gamma_photoelectron_kev(511.0, self.k_shell_binding_kev)
    }

    /// Total electron stopping power `S(T) = -dT/dx` \[keV / mm\] (ICRU 37 Moller collision
    /// stopping power with Sternheimer general density-effect correction plus low-energy
    /// Bethe-Heitler radiative loss).
    pub fn stopping_power_kev_per_mm(&self, kinetic_energy_kev: f64) -> Result<f64, String> {
        self.validate()?;
        if !kinetic_energy_kev.is_finite() || kinetic_energy_kev <= 0.0 {
            return Err(format!("invalid T_e: {kinetic_energy_kev} keV"));
        }
        let tau = kinetic_energy_kev / ELECTRON_REST_MASS_KEV;
        let gamma = 1.0 + tau;
        let bg2 = tau * (tau + 2.0);
        let beta2 = bg2 / (gamma * gamma);

        let i_kev = self.mean_excitation_ev * 1.0e-3;
        let i_ratio = i_kev / ELECTRON_REST_MASS_KEV;
        let log_arg = tau * tau * (tau + 2.0) / (2.0 * i_ratio * i_ratio);
        if !log_arg.is_finite() || log_arg <= 0.0 {
            return Err(format!(
                "invalid Bethe-Bloch log argument at T={kinetic_energy_kev} keV"
            ));
        }
        let moller_term = (tau * tau / 8.0 - (2.0 * tau + 1.0) * LN_2) / (gamma * gamma);
        let f_minus = 1.0 - beta2 + moller_term;
        let delta = self.sternheimer_density_effect(bg2);
        let bracket = log_arg.ln() + f_minus - delta;
        if !bracket.is_finite() || bracket <= 0.0 {
            return Err(format!(
                "kinetic_energy_kev={kinetic_energy_kev} keV is below Bethe-Bloch validity (I={i_kev} keV)"
            ));
        }

        let s_coll = BETHE_K_HALF_MEV_CM2_PER_MOL * self.z_over_a * bracket / beta2;

        // Low-energy Born/Kramers radiative stopping power transitioning smoothly to screened Bethe-Heitler.
        let e_mev = (kinetic_energy_kev + ELECTRON_REST_MASS_KEV) * 1.0e-3;
        let phi_screen = 4.0 * (183.0 / self.z_rad_eff.cbrt()).ln() + 2.0 / 9.0;
        let phi_rad = (16.0 / 3.0_f64)
            .max(4.0 * (2.0 * gamma).ln() - 4.0 / 3.0)
            .min(phi_screen);
        let z_rad_weight = self.z_over_a * self.z_rad_eff;
        let s_rad = RAD_PREFACTOR_CM2_PER_MOL * e_mev * z_rad_weight * phi_rad;

        // 1 MeV cm^2/g * 1 g/cm^3 = 1 MeV/cm = 100 keV/mm
        Ok(100.0 * self.density_g_cm3 * (s_coll + s_rad))
    }

    /// Sternheimer, Berger & Seltzer (1984) general insulator density-effect correction `delta`.
    fn sternheimer_density_effect(&self, beta_gamma_sq: f64) -> f64 {
        let hbar_wp_ev = PLASMA_ENERGY_COEFF_EV * (self.density_g_cm3 * self.z_over_a).sqrt();
        let c_bar = 2.0 * (self.mean_excitation_ev / hbar_wp_ev).ln() + 1.0;
        let (x0, x1) = if self.mean_excitation_ev >= 100.0 {
            let x0 = if c_bar < 5.215 {
                0.2
            } else {
                0.326 * c_bar - 1.5
            };
            (x0, 3.0)
        } else {
            let x0 = if c_bar < 3.681 {
                0.2
            } else {
                0.326 * c_bar - 1.0
            };
            (x0, 2.0)
        };
        let ln10 = std::f64::consts::LN_10;
        let x = 0.5 * beta_gamma_sq.log10();
        if x < x0 {
            0.0
        } else if x >= x1 {
            (2.0 * ln10 * x - c_bar).max(0.0)
        } else {
            let span = x1 - x0;
            let a = (c_bar - 2.0 * ln10 * x0) / (span * span * span);
            (2.0 * ln10 * x - c_bar + a * (x1 - x).powi(3)).max(0.0)
        }
    }

    /// Electron CSDA path length `int_{T_lo}^{T_hi} dT / S(T)` \[mm\] between two kinetic energies.
    pub fn csda_segment_mm(&self, t_low_kev: f64, t_high_kev: f64) -> Result<f64, String> {
        self.validate()?;
        if !t_low_kev.is_finite()
            || !t_high_kev.is_finite()
            || t_low_kev <= 0.0
            || t_high_kev < t_low_kev
        {
            return Err(format!(
                "invalid CSDA energy bounds [{t_low_kev}, {t_high_kev}] keV"
            ));
        }
        if (t_high_kev - t_low_kev).abs() <= f64::EPSILON * t_high_kev {
            return Ok(0.0);
        }
        let panels = 8usize;
        let width = (t_high_kev - t_low_kev) / panels as f64;
        let f = |t: f64| -> Result<f64, String> { Ok(1.0 / self.stopping_power_kev_per_mm(t)?) };
        let mut total = 0.0;
        for i in 0..panels {
            let a = t_low_kev + i as f64 * width;
            total += gl8_result(&f, a, a + width)?;
        }
        Ok(total)
    }

    /// Compute the CSDA-integrated Cherenkov photon yield `N_bar_C` and wavelength spectrum for an
    /// electron starting at `initial_energy_kev` over `[lambda_min_nm, lambda_max_nm]`.
    pub fn csda_yield(
        &self,
        initial_energy_kev: f64,
        lambda_min_nm: f64,
        lambda_max_nm: f64,
        n_lambda_bins: usize,
    ) -> Result<CherenkovYieldSpectrum, String> {
        self.csda_yield_with_stopping(
            initial_energy_kev,
            lambda_min_nm,
            lambda_max_nm,
            n_lambda_bins,
            &|t| self.stopping_power_kev_per_mm(t),
        )
    }

    /// Internal CSDA integrator parameterized by stopping power (enables exact analytical testing).
    fn csda_yield_with_stopping(
        &self,
        initial_energy_kev: f64,
        lambda_min_nm: f64,
        lambda_max_nm: f64,
        n_lambda_bins: usize,
        stopping_fn: &dyn Fn(f64) -> Result<f64, String>,
    ) -> Result<CherenkovYieldSpectrum, String> {
        self.validate()?;
        if !initial_energy_kev.is_finite() || initial_energy_kev <= 0.0 {
            return Err(format!(
                "initial_energy_kev ({initial_energy_kev}) must be finite and > 0"
            ));
        }
        validate_lambda_range(lambda_min_nm, lambda_max_nm)?;
        if n_lambda_bins == 0 {
            return Err("n_lambda_bins must be >= 1".to_string());
        }

        let dlambda = (lambda_max_nm - lambda_min_nm) / n_lambda_bins as f64;
        let mut lambda_centers_nm = Vec::with_capacity(n_lambda_bins);
        let mut dn_dlambda_per_nm = Vec::with_capacity(n_lambda_bins);
        let mut bin_yields = Vec::with_capacity(n_lambda_bins);

        let mut total_photons = 0.0;
        let mut cos_weighted_sum = 0.0;
        let mut wl_weighted_sum = 0.0;
        let mut min_t_th = f64::INFINITY;
        let t_panels = 4usize;

        for b_idx in 0..n_lambda_bins {
            let wl_a = lambda_min_nm + b_idx as f64 * dlambda;
            let wl_b = wl_a + dlambda;
            let wl_c = 0.5 * (wl_a + wl_b);
            lambda_centers_nm.push(wl_c);

            let eval_at_wl = |wl: f64| -> Result<(f64, f64), String> {
                let n = self.dispersion.refractive_index(wl)?;
                let Some(t_th) = cherenkov_threshold_kev(n)? else {
                    return Ok((0.0, 0.0));
                };
                if initial_energy_kev <= t_th {
                    return Ok((0.0, 0.0));
                }
                let dt = (initial_energy_kev - t_th) / t_panels as f64;
                let mut y_acc = 0.0;
                let mut c_acc = 0.0;
                for p in 0..t_panels {
                    let ta = t_th + p as f64 * dt;
                    let tb = ta + dt;
                    let (m, h) = (0.5 * (ta + tb), 0.5 * (tb - ta));
                    for &(node, weight) in &GL8 {
                        for t in [m + h * node, m - h * node] {
                            let beta = electron_beta(t)?;
                            let bn = beta * n;
                            if bn > 1.0 {
                                let s = stopping_fn(t)?;
                                if !s.is_finite() || s <= 0.0 {
                                    return Err(format!("invalid stopping power {s} at T={t}"));
                                }
                                let d2n = frank_tamm_d2n_dx_dlambda(beta, n, wl)?;
                                let contrib = weight * h * d2n / s;
                                y_acc += contrib;
                                c_acc += contrib / bn;
                            }
                        }
                    }
                }
                Ok((y_acc, c_acc))
            };

            for wl_edge in [wl_a, wl_c, wl_b] {
                let n_e = self.dispersion.refractive_index(wl_edge)?;
                if let Some(t_th) = cherenkov_threshold_kev(n_e)? {
                    min_t_th = min_t_th.min(t_th);
                }
            }

            let (m_wl, h_wl) = (wl_c, 0.5 * dlambda);
            let mut bin_y = 0.0;
            let mut bin_cos = 0.0;
            let mut bin_wl_y = 0.0;
            for &(node, weight) in &GL8 {
                for wl in [m_wl + h_wl * node, m_wl - h_wl * node] {
                    let (y, c) = eval_at_wl(wl)?;
                    let w = weight * h_wl;
                    bin_y += w * y;
                    bin_cos += w * c;
                    bin_wl_y += w * wl * y;
                }
            }
            dn_dlambda_per_nm.push(bin_y / dlambda);
            bin_yields.push(bin_y);
            total_photons += bin_y;
            cos_weighted_sum += bin_cos;
            wl_weighted_sum += bin_wl_y;
        }

        let active_track_mm = if min_t_th.is_finite() && initial_energy_kev > min_t_th {
            let panels = 8usize;
            let width = (initial_energy_kev - min_t_th) / panels as f64;
            let inv_s = |t: f64| -> Result<f64, String> {
                let s = stopping_fn(t)?;
                if !s.is_finite() || s <= 0.0 {
                    return Err(format!("invalid stopping power {s} at T={t}"));
                }
                Ok(1.0 / s)
            };
            let mut acc = 0.0;
            for i in 0..panels {
                let a = min_t_th + i as f64 * width;
                acc += gl8_result(&inv_s, a, a + width)?;
            }
            acc
        } else {
            0.0
        };

        let wavelength_cdf = if total_photons > 0.0 {
            let mut cdf = Vec::with_capacity(n_lambda_bins);
            let mut acc = 0.0;
            for y in &bin_yields {
                acc += *y;
                cdf.push((acc / total_photons).min(1.0));
            }
            if let Some(last) = cdf.last_mut() {
                *last = 1.0;
            }
            cdf
        } else {
            Vec::new()
        };

        let mean_cos_theta_c = (total_photons > 0.0).then_some(cos_weighted_sum / total_photons);
        let mean_wavelength_nm = (total_photons > 0.0).then_some(wl_weighted_sum / total_photons);

        Ok(CherenkovYieldSpectrum {
            initial_energy_kev,
            mean_photons: total_photons,
            active_track_mm,
            lambda_min_nm,
            lambda_max_nm,
            lambda_centers_nm,
            lambda_width_nm: dlambda,
            dn_dlambda_per_nm,
            wavelength_cdf,
            mean_cos_theta_c,
            mean_wavelength_nm,
        })
    }

    /// Sample directional Cherenkov photons emitted along the CSDA slowing-down track of an
    /// electron with initial kinetic energy `initial_energy_kev` traveling along `electron_dir`.
    ///
    /// Each sampled photon carries its exact wavelength `lambda`, exact Cherenkov cone direction
    /// satisfying `dot(direction, electron_dir_hat) == 1 / (beta(E) * n(lambda))`, CSDA path
    /// coordinate `track_offset_mm`, and physical emission delay `emission_delay_ps = int dx/(beta c)`.
    pub fn sample_track_photons(
        &self,
        initial_energy_kev: f64,
        electron_dir: [f64; 3],
        lambda_min_nm: f64,
        lambda_max_nm: f64,
        rng: &mut Rng,
    ) -> Result<Vec<CherenkovPhoton>, String> {
        self.validate()?;
        if !initial_energy_kev.is_finite() || initial_energy_kev <= 0.0 {
            return Err(format!(
                "initial_energy_kev ({initial_energy_kev}) must be finite and > 0"
            ));
        }
        let e_hat = normalize3(electron_dir)
            .ok_or_else(|| format!("electron_dir must be non-zero, got {electron_dir:?}"))?;
        validate_lambda_range(lambda_min_nm, lambda_max_nm)?;

        const N_WL_BINS: usize = 32;
        const N_ENERGY_STEPS: usize = 32;

        let dlambda = (lambda_max_nm - lambda_min_nm) / N_WL_BINS as f64;
        let mut wl_centers = [0.0_f64; N_WL_BINS];
        let mut n_centers = [0.0_f64; N_WL_BINS];
        let mut min_t_th = f64::INFINITY;
        for (i, (wl_slot, n_slot)) in wl_centers.iter_mut().zip(&mut n_centers).enumerate() {
            let wl = lambda_min_nm + (i as f64 + 0.5) * dlambda;
            let n = self.dispersion.refractive_index(wl)?;
            *wl_slot = wl;
            *n_slot = n;
            if let Some(t_th) = cherenkov_threshold_kev(n)? {
                min_t_th = min_t_th.min(t_th);
            }
        }
        for wl_edge in [lambda_min_nm, lambda_max_nm] {
            let n = self.dispersion.refractive_index(wl_edge)?;
            if let Some(t_th) = cherenkov_threshold_kev(n)? {
                min_t_th = min_t_th.min(t_th);
            }
        }
        if !min_t_th.is_finite() || initial_energy_kev <= min_t_th {
            return Ok(Vec::new());
        }

        let dt = (initial_energy_kev - min_t_th) / N_ENERGY_STEPS as f64;
        let mut photons = Vec::new();
        let mut track_mm = 0.0;
        let mut time_ps = 0.0;
        let mut step_cdf = [0.0_f64; N_WL_BINS];

        for step in 0..N_ENERGY_STEPS {
            let t_hi = initial_energy_kev - step as f64 * dt;
            let t_mid = t_hi - 0.5 * dt;
            let s = self.stopping_power_kev_per_mm(t_mid)?;
            let dx = dt / s;
            let beta = electron_beta(t_mid)?;
            let dt_step_ps = dx * PS_PER_MM_VACUUM / beta;

            let mut step_mean = 0.0;
            for ((&wl, &n), cdf_slot) in wl_centers.iter().zip(&n_centers).zip(&mut step_cdf) {
                let d2n = frank_tamm_d2n_dx_dlambda(beta, n, wl)?;
                step_mean += dx * dlambda * d2n;
                *cdf_slot = step_mean;
            }

            if step_mean > 0.0 {
                let last_wl = N_WL_BINS - 1;
                let k = rng.next_poisson(step_mean);
                for _ in 0..k {
                    let target = rng.next_f64() * step_mean;
                    let idx = step_cdf.partition_point(|&c| c <= target).min(last_wl);
                    let wl_lo = lambda_min_nm + idx as f64 * dlambda;
                    let wl_cand = wl_lo + rng.next_f64() * dlambda;
                    let (wl, n) = match self.dispersion.refractive_index(wl_cand) {
                        Ok(n_val) if beta * n_val > 1.0 => (wl_cand, n_val),
                        _ => (wl_centers[idx], n_centers[idx]),
                    };
                    if beta * n <= 1.0 {
                        continue;
                    }
                    let cos_theta_c = 1.0 / (beta * n);
                    let direction = sample_cherenkov_direction(e_hat, beta, n, rng)?;
                    let frac = rng.next_f64();
                    photons.push(CherenkovPhoton {
                        wavelength_nm: wl,
                        direction,
                        electron_energy_kev: t_mid,
                        track_offset_mm: track_mm + frac * dx,
                        emission_delay_ps: time_ps + frac * dt_step_ps,
                        cos_theta_c,
                    });
                }
            }

            track_mm += dx;
            time_ps += dt_step_ps;
        }

        Ok(photons)
    }
}

/// CSDA-integrated Cherenkov photon yield and wavelength distribution.
#[derive(Debug, Clone)]
pub struct CherenkovYieldSpectrum {
    pub initial_energy_kev: f64,
    /// Total mean Cherenkov photons emitted over the CSDA track in `[lambda_min_nm, lambda_max_nm]`.
    pub mean_photons: f64,
    /// CSDA track length \[mm\] while the electron exceeds the lowest threshold in the band.
    pub active_track_mm: f64,
    pub lambda_min_nm: f64,
    pub lambda_max_nm: f64,
    pub lambda_centers_nm: Vec<f64>,
    pub lambda_width_nm: f64,
    /// Track-integrated spectral density `dN / dlambda` \[photons / nm\] per bin.
    pub dn_dlambda_per_nm: Vec<f64>,
    /// Cumulative wavelength distribution ending at `1.0` (empty when `mean_photons == 0`).
    pub wavelength_cdf: Vec<f64>,
    /// Yield-weighted average `cos(theta_C)` over the track (`None` if zero yield).
    pub mean_cos_theta_c: Option<f64>,
    /// Yield-weighted average photon wavelength \[nm\] (`None` if zero yield).
    pub mean_wavelength_nm: Option<f64>,
}

impl CherenkovYieldSpectrum {
    /// Sample a Cherenkov photon wavelength \[nm\] from the track-integrated spectrum.
    pub fn sample_wavelength_nm(&self, rng: &mut Rng) -> Option<f64> {
        if self.wavelength_cdf.is_empty() || self.mean_photons <= 0.0 {
            return None;
        }
        let u = rng.next_f64();
        let last = self.lambda_centers_nm.len() - 1;
        let idx = self.wavelength_cdf.partition_point(|&c| c <= u).min(last);
        let lo = self.lambda_centers_nm[idx] - 0.5 * self.lambda_width_nm;
        Some(lo + rng.next_f64() * self.lambda_width_nm)
    }

    /// Spectrum-weighted average of any wavelength-dependent efficiency `pde_fn(lambda_nm)`.
    pub fn weighted_pde(&self, pde_fn: impl Fn(f64) -> f64) -> f64 {
        if self.mean_photons <= 0.0 || self.lambda_centers_nm.is_empty() {
            return 0.0;
        }
        let mut num = 0.0;
        let mut den = 0.0;
        for (&wl, &density) in self.lambda_centers_nm.iter().zip(&self.dn_dlambda_per_nm) {
            let w = density * self.lambda_width_nm;
            num += w * pde_fn(wl);
            den += w;
        }
        if den <= 0.0 {
            return 0.0;
        }
        num / den
    }
}

/// One sampled Cherenkov photon emitted along an electron track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CherenkovPhoton {
    pub wavelength_nm: f64,
    pub direction: [f64; 3],
    pub electron_energy_kev: f64,
    pub track_offset_mm: f64,
    pub emission_delay_ps: f64,
    pub cos_theta_c: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relativistic_electron_beta_matches_exact_kinematics() -> Result<(), String> {
        assert_eq!(electron_beta(0.0)?, 0.0);
        let b_mc2 = electron_beta(ELECTRON_REST_MASS_KEV)?;
        assert!((b_mc2 - 0.5 * 3.0_f64.sqrt()).abs() < 1.0e-14);

        let t_bgo = CherenkovRadiator::bgo().photoelectron_511kev()?;
        assert!((t_bgo - 420.474).abs() < 1.0e-9);
        let b_bgo = electron_beta(t_bgo)?;
        let gamma_bgo = 1.0 + t_bgo / ELECTRON_REST_MASS_KEV;
        let expected = (1.0 - 1.0 / (gamma_bgo * gamma_bgo)).sqrt();
        assert!((b_bgo - expected).abs() < 1.0e-14);
        assert!(b_bgo > 0.83 && b_bgo < 0.84);

        let t_ce = compton_recoil_kev(511.0, -1.0)?;
        assert!((t_ce - 340.666).abs() < 0.01);
        assert!((electron_beta(t_ce)? - 0.8).abs() < 1.0e-4);
        assert_eq!(compton_recoil_kev(511.0, 1.0)?, 0.0);
        Ok(())
    }

    #[test]
    fn sub_threshold_yield_is_strictly_zero() -> Result<(), String> {
        for n in [1.0, 1.33, 1.50, 1.82, 2.15] {
            let b_th = cherenkov_threshold_beta(n)?;
            let disp = DispersionModel::Constant(n);
            for beta in [0.0, 0.5 * b_th, b_th] {
                if beta <= 1.0 {
                    assert!(!is_above_threshold(beta, n)?);
                    assert_eq!(cherenkov_cone_cos(beta, n)?, None);
                    assert_eq!(frank_tamm_d2n_dx_dlambda(beta, n, 420.0)?, 0.0);
                    let an = frank_tamm_analytic_constant_n(beta, n, 1.0, 310.0, 700.0)?;
                    let num = frank_tamm_dn_dx(beta, &disp, 310.0, 700.0, 16)?;
                    assert_eq!(an, 0.0);
                    assert_eq!(num, 0.0);
                }
            }
        }

        let bgo = CherenkovRadiator::bgo();
        let below_bgo = bgo.csda_yield(50.0, 310.0, 700.0, 32)?;
        assert_eq!(below_bgo.mean_photons, 0.0);
        assert_eq!(below_bgo.active_track_mm, 0.0);
        assert!(below_bgo.wavelength_cdf.is_empty());
        assert_eq!(below_bgo.mean_cos_theta_c, None);
        assert_eq!(below_bgo.mean_wavelength_nm, None);

        let mut rng = Rng::new(19);
        let empty = bgo.sample_track_photons(50.0, [0.0, 0.0, 1.0], 310.0, 700.0, &mut rng)?;
        assert!(empty.is_empty());

        let lyso = CherenkovRadiator::lyso();
        let below_lyso = lyso.csda_yield(90.0, 390.0, 750.0, 32)?;
        assert_eq!(below_lyso.mean_photons, 0.0);
        assert_eq!(below_lyso.active_track_mm, 0.0);
        Ok(())
    }

    #[test]
    fn numeric_frank_tamm_matches_analytic_closed_form_within_one_percent() -> Result<(), String> {
        for &(n, beta, wl_lo, wl_hi) in &[
            (1.50, 0.90, 400.0, 700.0),
            (1.82, 0.85, 390.0, 750.0),
            (2.15, 0.836, 310.0, 700.0),
            (2.35, 0.60, 310.0, 850.0),
        ] {
            let disp = DispersionModel::Constant(n);
            let exact = frank_tamm_analytic_constant_n(beta, n, 1.0, wl_lo, wl_hi)?;
            let numeric = frank_tamm_dn_dx(beta, &disp, wl_lo, wl_hi, 16)?;
            assert!(exact > 0.0);
            let rel_err = (numeric - exact).abs() / exact;
            assert!(
                rel_err < 1.0e-6,
                "n={n} beta={beta}: numeric={numeric} exact={exact} rel_err={rel_err}"
            );
        }

        // Exact closed-form CSDA integral for constant stopping power S_0 and constant index n.
        let n_const: f64 = 2.15;
        let s0_kev_per_mm: f64 = 1000.0;
        let t0_kev: f64 = 420.474;
        let (wl_lo, wl_hi): (f64, f64) = (310.0, 700.0);
        let g0 = 1.0 + t0_kev / ELECTRON_REST_MASS_KEV;
        let g_th = n_const / (n_const * n_const - 1.0).sqrt();
        let inv_n2 = 1.0 / (n_const * n_const);
        let log_term = (((g0 - 1.0) / (g0 + 1.0)) * ((g_th + 1.0) / (g_th - 1.0))).ln();
        let gamma_integral = (1.0 - inv_n2) * (g0 - g_th) - 0.5 * inv_n2 * log_term;
        let band_inv = 1.0 / wl_lo - 1.0 / wl_hi;
        let prefactor = 2.0 * PI * FINE_STRUCTURE_ALPHA * 1.0e6 * band_inv;
        let exact_csda = prefactor * (ELECTRON_REST_MASS_KEV / s0_kev_per_mm) * gamma_integral;

        let mut const_rad = CherenkovRadiator::bgo();
        const_rad.dispersion = DispersionModel::Constant(n_const);
        let const_s = |_: f64| Ok(s0_kev_per_mm);
        let spec = const_rad.csda_yield_with_stopping(t0_kev, wl_lo, wl_hi, 32, &const_s)?;
        let rel_err = (spec.mean_photons - exact_csda).abs() / exact_csda;
        assert!(
            rel_err < 1.0e-4,
            "CSDA numeric={} vs exact={} (rel_err={rel_err})",
            spec.mean_photons,
            exact_csda
        );
        Ok(())
    }

    #[test]
    fn cone_angle_sampling_satisfies_exact_cos_theta_c_and_azimuth_isotropy() -> Result<(), String>
    {
        let mut rng = Rng::new(202619);
        let axes = [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [1.0, 2.0, -3.0],
        ];
        let beta: f64 = 0.836;
        let n: f64 = 2.15;
        let want_cos = 1.0 / (beta * n);

        for axis in axes {
            let e_hat = normalize3(axis).ok_or_else(|| "axis normalize failed".to_string())?;
            let mut mean_perp = [0.0_f64; 3];
            let draws = 2_000usize;
            for _ in 0..draws {
                let k = sample_cherenkov_direction(axis, beta, n, &mut rng)?;
                let norm = dot3(k, k).sqrt();
                assert!((norm - 1.0).abs() < 1.0e-12, "non-unit norm {norm}");
                let cos_got = dot3(k, e_hat);
                assert!(
                    (cos_got - want_cos).abs() < 1.0e-12,
                    "cos mismatch: {cos_got} vs {want_cos}"
                );
                for ((mp, &kc), &ec) in mean_perp.iter_mut().zip(&k).zip(&e_hat) {
                    *mp += kc - cos_got * ec;
                }
            }
            let perp_norm = dot3(mean_perp, mean_perp).sqrt() / draws as f64;
            let sin_c = (1.0 - want_cos * want_cos).sqrt();
            assert!(
                perp_norm < 5.0 * sin_c / (draws as f64).sqrt(),
                "azimuthal bias for axis {axis:?}: {perp_norm}"
            );
        }

        let bgo = CherenkovRadiator::bgo();
        let e_dir = [0.3, -0.4, 0.866_025_4];
        let e_hat = normalize3(e_dir).ok_or_else(|| "e_dir normalize failed".to_string())?;
        let t_e = bgo.photoelectron_511kev()?;
        let mut total_sampled = 0usize;
        let tracks = 1_500usize;
        for _ in 0..tracks {
            let phs = bgo.sample_track_photons(t_e, e_dir, 310.0, 700.0, &mut rng)?;
            for ph in &phs {
                let b = electron_beta(ph.electron_energy_kev)?;
                let n_wl = bgo.dispersion.refractive_index(ph.wavelength_nm)?;
                let expected_cos = 1.0 / (b * n_wl);
                assert!((ph.cos_theta_c - expected_cos).abs() < 1.0e-12);
                assert!((dot3(ph.direction, e_hat) - expected_cos).abs() < 1.0e-12);
                assert!(ph.emission_delay_ps >= 0.0 && ph.track_offset_mm >= 0.0);
                assert!((310.0..=700.0).contains(&ph.wavelength_nm));
            }
            total_sampled += phs.len();
        }
        let mc_mean = total_sampled as f64 / tracks as f64;
        let analytic_mean = bgo.csda_yield(t_e, 310.0, 700.0, 64)?.mean_photons;
        let rel_diff = (mc_mean - analytic_mean).abs() / analytic_mean;
        assert!(
            rel_diff < 0.03,
            "track sampler mean {mc_mean:.3} vs CSDA integral {analytic_mean:.3}"
        );
        Ok(())
    }

    #[test]
    fn bgo_and_lyso_dispersion_and_511kev_yields_are_physically_consistent() -> Result<(), String> {
        let bgo = CherenkovRadiator::bgo();
        let lyso = CherenkovRadiator::lyso();

        let mut prev_bgo = f64::INFINITY;
        for wl in [310.0, 350.0, 405.0, 480.0, 550.0, 632.8, 700.0] {
            let n = bgo.dispersion.refractive_index(wl)?;
            assert!(n < prev_bgo, "BGO n({wl})={n} not decreasing");
            prev_bgo = n;
            let ng = bgo.dispersion.group_index(wl)?;
            let h = 1.0e-3;
            let n_plus = bgo.dispersion.refractive_index(wl + h)?;
            let n_minus = bgo.dispersion.refractive_index(wl - h)?;
            let ng_fd = n - wl * (n_plus - n_minus) / (2.0 * h);
            assert!(
                ng > n && (ng - ng_fd).abs() < 1.0e-7,
                "wl={wl}: ng={ng} vs fd={ng_fd}"
            );
        }
        let n_bgo_480 = bgo.dispersion.refractive_index(480.0)?;
        let n_lyso_420 = lyso.dispersion.refractive_index(420.0)?;
        assert!((n_bgo_480 - 2.15).abs() < 0.01);
        assert!((n_lyso_420 - 1.82).abs() < 0.01);

        let t_bgo = bgo.photoelectron_511kev()?;
        let y_bgo_700 = bgo.csda_yield(t_bgo, 310.0, 700.0, 64)?;
        let y_bgo_850 = bgo.csda_yield(t_bgo, 310.0, 850.0, 64)?;
        assert!(
            (13.0..=21.0).contains(&y_bgo_700.mean_photons),
            "BGO [310,700] mean_photons={}",
            y_bgo_700.mean_photons
        );
        assert!(
            (15.0..=22.0).contains(&y_bgo_850.mean_photons),
            "BGO [310,850] mean_photons={}",
            y_bgo_850.mean_photons
        );
        assert!(y_bgo_850.mean_photons > y_bgo_700.mean_photons);
        assert!(y_bgo_700.active_track_mm > 0.25 && y_bgo_700.active_track_mm < 0.40);

        let t_lyso = lyso.photoelectron_511kev()?;
        let y_lyso_390_750 = lyso.csda_yield(t_lyso, 390.0, 750.0, 64)?;
        let y_lyso_310_700 = lyso.csda_yield(t_lyso, 310.0, 700.0, 64)?;
        assert!(
            (5.5..=9.5).contains(&y_lyso_390_750.mean_photons),
            "LYSO [390,750] mean_photons={}",
            y_lyso_390_750.mean_photons
        );
        assert!(
            (9.0..=13.5).contains(&y_lyso_310_700.mean_photons),
            "LYSO [310,700] mean_photons={}",
            y_lyso_310_700.mean_photons
        );
        assert!(y_bgo_700.mean_photons > y_lyso_310_700.mean_photons);

        let mut rng = Rng::new(7);
        for _ in 0..100 {
            let wl = y_bgo_700
                .sample_wavelength_nm(&mut rng)
                .ok_or_else(|| "expected sampled wavelength".to_string())?;
            assert!((310.0..=700.0).contains(&wl));
        }
        assert!((y_bgo_700.weighted_pde(|_| 0.42) - 0.42).abs() < 1.0e-12);
        Ok(())
    }

    #[test]
    fn rejects_invalid_nan_and_non_positive_inputs() {
        let mut rng = Rng::new(1);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            assert!(electron_beta(bad).is_err());
            assert!(cherenkov_threshold_beta(bad).is_err());
            assert!(cherenkov_threshold_kev(bad).is_err());
            assert!(frank_tamm_d2n_dx_dlambda(bad, 2.0, 420.0).is_err());
            assert!(frank_tamm_d2n_dx_dlambda(0.8, bad, 420.0).is_err());
            assert!(frank_tamm_d2n_dx_dlambda(0.8, 2.0, bad).is_err());
            assert!(frank_tamm_analytic_constant_n(0.8, 2.0, bad, 310.0, 700.0).is_err());
        }
        assert!(cherenkov_threshold_beta(0.0).is_err());
        assert!(cherenkov_threshold_kev(0.0).is_err());
        assert!(frank_tamm_d2n_dx_dlambda(0.8, 0.0, 420.0).is_err());
        assert!(frank_tamm_d2n_dx_dlambda(0.8, 2.0, 0.0).is_err());
        assert!(frank_tamm_d2n_dx_dlambda(1.01, 2.0, 420.0).is_err());
        assert!(frank_tamm_analytic_constant_n(0.8, 2.0, 0.0, 310.0, 700.0).is_err());
        assert!(frank_tamm_analytic_constant_n(0.8, 2.0, 1.0, 700.0, 310.0).is_err());
        assert!(frank_tamm_analytic_constant_n(0.8, 2.0, 1.0, 400.0, 400.0).is_err());
        let const_disp = DispersionModel::Constant(2.0);
        assert!(frank_tamm_dn_dx(0.8, &const_disp, 310.0, 700.0, 0).is_err());

        assert!(sample_cherenkov_direction([0.0, 0.0, 0.0], 0.8, 2.0, &mut rng).is_err());
        assert!(sample_cherenkov_direction([f64::NAN, 0.0, 1.0], 0.8, 2.0, &mut rng).is_err());
        assert!(sample_cherenkov_direction([0.0, 0.0, 1.0], 0.4, 2.0, &mut rng).is_err());

        assert!(DispersionModel::Constant(0.0).validate().is_err());
        assert!(DispersionModel::Constant(f64::NAN).validate().is_err());
        let empty_sell = DispersionModel::Sellmeier { terms: vec![] };
        assert!(empty_sell.validate().is_err());
        assert!(DispersionModel::bgo().refractive_index(100.0).is_err());
        let short_tab = DispersionModel::Tabulated(vec![(400.0, 1.8)]);
        assert!(short_tab.validate().is_err());
        let unsorted_tab = DispersionModel::Tabulated(vec![(500.0, 1.8), (400.0, 1.9)]);
        assert!(unsorted_tab.validate().is_err());
        let valid_tab = DispersionModel::Tabulated(vec![(400.0, 1.8), (500.0, 1.7)]);
        assert!(valid_tab.refractive_index(350.0).is_err());

        let bgo = CherenkovRadiator::bgo();
        assert!(bgo.stopping_power_kev_per_mm(0.0).is_err());
        assert!(bgo.stopping_power_kev_per_mm(-10.0).is_err());
        assert!(bgo.stopping_power_kev_per_mm(f64::NAN).is_err());
        assert!(bgo.csda_yield(0.0, 310.0, 700.0, 32).is_err());
        assert!(bgo.csda_yield(-50.0, 310.0, 700.0, 32).is_err());
        assert!(bgo.csda_yield(f64::NAN, 310.0, 700.0, 32).is_err());
        assert!(bgo.csda_yield(420.0, 700.0, 310.0, 32).is_err());
        assert!(bgo.csda_yield(420.0, 310.0, 700.0, 0).is_err());
        let bad_track = bgo.sample_track_photons(0.0, [0.0, 0.0, 1.0], 310.0, 700.0, &mut rng);
        assert!(bad_track.is_err());
        assert!(gamma_photoelectron_kev(50.0, 90.5).is_err());
        assert!(compton_recoil_kev(511.0, 1.5).is_err());
        let bad_rad = CherenkovRadiator::from_elements(
            "bad",
            7.0,
            &[],
            0.0,
            DispersionModel::Constant(2.0),
            (310.0, 700.0),
        );
        assert!(bad_rad.is_err());
    }
}
