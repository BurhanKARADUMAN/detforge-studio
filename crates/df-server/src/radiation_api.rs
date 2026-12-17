//! Radiation damage & ageing API for the workbench UI.
//!
//! - `POST /api/radiation`: synchronous ageing study driven by `df-radiation`
//!   (`niel`, `damage`, `annealing`, `scintillator`) and `df-optics` (`Medium`).
//!   Accepts a piecewise-constant flux/dose/temperature time profile, computes
//!   time-resolved DCR, LCE, light-yield ratio, induced absorption, energy
//!   resolution (FWHM %) and timing resolution (CTR ps), and evaluates
//!   end-of-life (EOL) threshold crossings.
//!
//! Hard limits are enforced here (`MAX_STEPS`, `MAX_SUBSTEPS_PER_STEP`,
//! `MAX_TOTAL_POINTS`, physical parameter bounds) so browser requests stay
//! bounded and never panic.
//!
//! Honest-modelling note (also in `docs/manual/radyasyon-yaslanma.md`):
//! - Library presets in `df_radiation::scintillator::library` and
//!   `SipmDamageModel::new` default to `0.0` (ÖLÇÜLMEDİ).
//! - Request defaults below provide a synthetic 5-year LYSO:Ce + SiPM scenario
//!   so the UI works out of the box; every response carries `synthetic_warning`
//!   reminding callers to replace coefficients with calibrated campaign values.

use df_optics::medium::{common_media, Medium, MediumType};
use df_radiation::annealing::{annealing_tau_s, damage_profile, IrradiationStep, KB_EV_PER_K};
use df_radiation::damage::SipmDamageModel;
use df_radiation::niel::{NielFactors, ParticleKind};
use df_radiation::scintillator::{library as scint_lib, Scintillator};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Accepted scintillator preset names.
pub const SCINTILLATORS: [&str; 6] = ["lyso", "bgo", "pwo4", "csi_tl", "nai_tl", "ej_200"];
/// Accepted incident particle species (mapped via `ParticleKind::parse`).
pub const PARTICLES: [&str; 4] = ["neutron1mev", "proton", "gamma", "electron"];

/// Hard cap on profile editor steps.
pub const MAX_STEPS: usize = 360;
/// Hard cap on subdivisions per profile step.
pub const MAX_SUBSTEPS_PER_STEP: usize = 64;
/// Hard cap on total evaluated time points (excluding t = 0).
pub const MAX_TOTAL_POINTS: usize = 2_000;

const SECONDS_PER_DAY: f64 = 86_400.0;
const DAYS_PER_YEAR: f64 = 365.25;

/// One piecewise-constant irradiation / annealing step in the time profile.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ProfileStepInput {
    /// Step duration in days (`0..=36500`).
    pub duration_days: f64,
    /// Incident particle flux `[1/(cm^2·s)]` before NIEL scaling (`0..=1e15`).
    pub flux_cm2_s: f64,
    /// Absorbed scintillator dose rate `[Gy/s]` (`0..=1e6`).
    pub dose_rate_gy_s: f64,
    /// Step temperature `[K]` (`50..=600`).
    pub t_k: f64,
}

impl Default for ProfileStepInput {
    fn default() -> Self {
        Self {
            duration_days: 335.0,
            flux_cm2_s: 80.0,
            dose_rate_gy_s: 1.5e-4,
            t_k: 293.0,
        }
    }
}

/// End-of-life (EOL) acceptance thresholds (`0.0` disables an individual check).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct EolThresholds {
    /// Maximum tolerable SiPM DCR at `t_ref_k` `[Hz]`.
    pub max_dcr_hz: f64,
    /// Minimum tolerable relative LCE / detected photoelectron fraction `(0..=1]`.
    pub min_lce_ratio: f64,
    /// Maximum tolerable LOD-0 energy resolution FWHM `[%]`.
    pub max_energy_res_fwhm_pct: f64,
    /// Maximum tolerable coincidence timing resolution CTR `[ps]`.
    pub max_ctr_ps: f64,
}

impl Default for EolThresholds {
    fn default() -> Self {
        Self {
            max_dcr_hz: 1.0e6,
            min_lce_ratio: 0.50,
            max_energy_res_fwhm_pct: 15.0,
            max_ctr_ps: 270.0,
        }
    }
}

/// Default 5-year profile: 5 operational cycles of 335 days beam-on at 293 K
/// followed by 30.25 days warm annealing at 353 K (80 °C).
pub fn default_5yr_steps() -> Vec<ProfileStepInput> {
    let mut steps = Vec::with_capacity(10);
    for _ in 0..5 {
        steps.push(ProfileStepInput {
            duration_days: 335.0,
            flux_cm2_s: 80.0,
            dose_rate_gy_s: 1.5e-4,
            t_k: 293.0,
        });
        steps.push(ProfileStepInput {
            duration_days: 30.25,
            flux_cm2_s: 0.0,
            dose_rate_gy_s: 0.0,
            t_k: 353.0,
        });
    }
    steps
}

/// Request body of `POST /api/radiation`.
///
/// Missing fields fall back to [`RadiationRequest::default`].
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RadiationRequest {
    /// Scintillator preset: `lyso | bgo | pwo4 | csi_tl | nai_tl | ej_200`.
    pub scintillator: String,
    /// Incident particle species: `neutron1mev | proton | gamma | electron`.
    pub particle: String,
    /// Piecewise-constant irradiation/annealing time profile (`1..=MAX_STEPS`).
    pub steps: Vec<ProfileStepInput>,
    /// Subdivisions per step for smooth curve output (`1..=MAX_SUBSTEPS_PER_STEP`).
    pub substeps_per_step: usize,

    // --- SiPM damage & annealing parameters (synthetic scenario defaults) ---
    /// Effective SiPM sensitive volume `[cm^3]`.
    pub v_eff_cm3: f64,
    /// Reference operating temperature `[K]`.
    pub t_ref_k: f64,
    /// Baseline DCR density at `t_ref_k` `[Hz/cm^3]`.
    pub dcr_hz_per_cm3_ref: f64,
    /// DCR doubling temperature `[K]`.
    pub dcr_doubling_temperature_k: f64,
    /// SiPM dark-current damage constant `alpha_ref` `[Hz / (n_eq/cm^2 · cm^3)]`.
    pub alpha_ref: f64,
    /// Breakdown-voltage shift coefficient `[mV / (n_eq/cm^2)]`.
    pub vbd_shift_mv_per_fluence: f64,
    /// PDE degradation coefficient `[cm^2 / n_eq]`.
    pub pde_degradation_coeff: f64,
    /// SiPM thermal annealing time constant at `t_ref_k` `[s]`; `0.0` disables annealing.
    pub annealing_tau_ref_s: f64,
    /// SiPM Arrhenius activation energy `[eV]`.
    pub annealing_ea_ev: f64,
    /// Custom NIEL factor for protons (1 MeV neutron = 1.0 by definition).
    pub niel_proton: f64,
    /// Custom NIEL factor for gamma photons.
    pub niel_gamma: f64,
    /// Custom NIEL factor for electrons.
    pub niel_electron: f64,

    // --- Scintillator darkening & recovery parameters ---
    /// Induced absorption cross-section at peak wavelength `[1/(cm·Gy)]`.
    pub sigma_peak_per_gy: f64,
    /// Light-yield loss coefficient `[1/Gy]`.
    pub ly_loss_coeff_per_gy: f64,
    /// Gaussian 1-sigma width of induced absorption band `[nm]`.
    pub band_width_nm: f64,
    /// Thermal channel recovery weight `[0, 1]`; optical carries `1 - w_th`.
    pub thermal_recovery_weight: f64,
    /// Thermal recovery time constant at `t_ref_k` `[s]`; `0.0` disables channel.
    pub tau_thermal_s: f64,
    /// Optical bleaching recovery time constant `[s]`; `0.0` disables channel.
    pub tau_optical_s: f64,
    /// Scintillator thermal recovery activation energy `[eV]`.
    pub scint_ea_ev: f64,

    // --- Pristine detector baseline & EOL thresholds ---
    /// Optical path length in the crystal `[cm]`.
    pub crystal_path_cm: f64,
    /// Pristine light collection efficiency `(0, 1]`.
    pub pristine_lce: f64,
    /// Pristine LOD-0 energy resolution FWHM `[%]`.
    pub pristine_energy_res_fwhm_pct: f64,
    /// Pristine coincidence timing resolution CTR `[ps]`.
    pub pristine_ctr_ps: f64,
    /// End-of-life (EOL) threshold limits.
    pub eol: EolThresholds,
}

impl Default for RadiationRequest {
    fn default() -> Self {
        Self {
            scintillator: "lyso".to_string(),
            particle: "neutron1mev".to_string(),
            steps: default_5yr_steps(),
            substeps_per_step: 6,
            v_eff_cm3: 1.0e-3,
            t_ref_k: 293.0,
            dcr_hz_per_cm3_ref: 1.0e8,
            dcr_doubling_temperature_k: 8.0,
            alpha_ref: 0.08,
            vbd_shift_mv_per_fluence: 1.0e-8,
            pde_degradation_coeff: 1.2e-11,
            annealing_tau_ref_s: 5.0e7,
            annealing_ea_ev: 0.50,
            niel_proton: 1.0,
            niel_gamma: 0.0,
            niel_electron: 1.0,
            sigma_peak_per_gy: 2.0e-5,
            ly_loss_coeff_per_gy: 3.0e-5,
            band_width_nm: 80.0,
            thermal_recovery_weight: 0.80,
            tau_thermal_s: 8.0e7,
            tau_optical_s: 1.5e7,
            scint_ea_ev: 0.40,
            crystal_path_cm: 2.0,
            pristine_lce: 0.65,
            pristine_energy_res_fwhm_pct: 10.0,
            pristine_ctr_ps: 180.0,
            eol: EolThresholds::default(),
        }
    }
}

fn finite_range(v: f64, lo: f64, hi: f64, name: &str) -> Result<(), String> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(format!("{name} must be finite in [{lo}, {hi}], got {v}"))
    }
}

fn finite_pos(v: f64, hi: f64, name: &str) -> Result<(), String> {
    if v.is_finite() && v > 0.0 && v <= hi {
        Ok(())
    } else {
        Err(format!("{name} must be finite in (0, {hi}], got {v}"))
    }
}

/// Validate every field of [`RadiationRequest`]; error names the offending field.
pub fn validate(req: &RadiationRequest) -> Result<(), String> {
    if !SCINTILLATORS.contains(&req.scintillator.as_str()) {
        return Err(format!(
            "scintillator '{}' is not one of {SCINTILLATORS:?}",
            req.scintillator
        ));
    }
    ParticleKind::parse(&req.particle)?;
    if req.steps.is_empty() || req.steps.len() > MAX_STEPS {
        return Err(format!(
            "steps must contain 1..={MAX_STEPS} entries, got {}",
            req.steps.len()
        ));
    }
    if !(1..=MAX_SUBSTEPS_PER_STEP).contains(&req.substeps_per_step) {
        return Err(format!(
            "substeps_per_step must be in 1..={MAX_SUBSTEPS_PER_STEP}, got {}",
            req.substeps_per_step
        ));
    }
    let total_points = req.steps.len().saturating_mul(req.substeps_per_step);
    if total_points > MAX_TOTAL_POINTS {
        return Err(format!(
            "steps * substeps_per_step ({total_points}) exceeds limit {MAX_TOTAL_POINTS}"
        ));
    }

    let mut total_days = 0.0_f64;
    for (i, s) in req.steps.iter().enumerate() {
        finite_range(
            s.duration_days,
            0.0,
            36_500.0,
            &format!("steps[{i}].duration_days"),
        )?;
        finite_range(s.flux_cm2_s, 0.0, 1.0e15, &format!("steps[{i}].flux_cm2_s"))?;
        finite_range(
            s.dose_rate_gy_s,
            0.0,
            1.0e6,
            &format!("steps[{i}].dose_rate_gy_s"),
        )?;
        finite_range(s.t_k, 50.0, 600.0, &format!("steps[{i}].t_k"))?;
        total_days += s.duration_days;
    }
    if total_days <= 0.0 {
        return Err("total profile duration_days must be > 0".to_string());
    }

    finite_pos(req.v_eff_cm3, 1.0e3, "v_eff_cm3")?;
    finite_range(req.t_ref_k, 50.0, 600.0, "t_ref_k")?;
    finite_range(req.dcr_hz_per_cm3_ref, 0.0, 1.0e18, "dcr_hz_per_cm3_ref")?;
    finite_range(
        req.dcr_doubling_temperature_k,
        0.5,
        100.0,
        "dcr_doubling_temperature_k",
    )?;
    finite_range(req.alpha_ref, 0.0, 1.0e6, "alpha_ref")?;
    finite_range(
        req.vbd_shift_mv_per_fluence,
        0.0,
        1.0e6,
        "vbd_shift_mv_per_fluence",
    )?;
    finite_range(req.pde_degradation_coeff, 0.0, 1.0, "pde_degradation_coeff")?;
    finite_range(req.annealing_tau_ref_s, 0.0, 1.0e15, "annealing_tau_ref_s")?;
    finite_range(req.annealing_ea_ev, 0.0, 3.0, "annealing_ea_ev")?;
    finite_range(req.niel_proton, 0.0, 1.0e4, "niel_proton")?;
    finite_range(req.niel_gamma, 0.0, 1.0e4, "niel_gamma")?;
    finite_range(req.niel_electron, 0.0, 1.0e4, "niel_electron")?;

    if req.annealing_tau_ref_s > 0.0 {
        let expo_ref = req.annealing_ea_ev / (KB_EV_PER_K * req.t_ref_k);
        if expo_ref > 650.0 {
            return Err(format!(
                "annealing_ea_ev / (kB * t_ref_k) exponent too large ({expo_ref:.1})"
            ));
        }
        for (i, s) in req.steps.iter().enumerate() {
            let expo = req.annealing_ea_ev / (KB_EV_PER_K * s.t_k);
            if expo > 650.0 {
                return Err(format!(
                    "steps[{i}]: annealing Arrhenius exponent too large at {} K",
                    s.t_k
                ));
            }
        }
    }

    finite_range(req.sigma_peak_per_gy, 0.0, 1.0e3, "sigma_peak_per_gy")?;
    finite_range(req.ly_loss_coeff_per_gy, 0.0, 1.0e3, "ly_loss_coeff_per_gy")?;
    finite_range(req.band_width_nm, 0.0, 1000.0, "band_width_nm")?;
    if req.sigma_peak_per_gy > 0.0 && req.band_width_nm <= 0.0 {
        return Err("band_width_nm must be > 0 when sigma_peak_per_gy > 0".to_string());
    }
    finite_range(
        req.thermal_recovery_weight,
        0.0,
        1.0,
        "thermal_recovery_weight",
    )?;
    finite_range(req.tau_thermal_s, 0.0, 1.0e15, "tau_thermal_s")?;
    finite_range(req.tau_optical_s, 0.0, 1.0e15, "tau_optical_s")?;
    finite_range(req.scint_ea_ev, 0.0, 3.0, "scint_ea_ev")?;

    finite_range(req.crystal_path_cm, 0.01, 100.0, "crystal_path_cm")?;
    finite_range(req.pristine_lce, 0.01, 1.0, "pristine_lce")?;
    finite_range(
        req.pristine_energy_res_fwhm_pct,
        0.1,
        100.0,
        "pristine_energy_res_fwhm_pct",
    )?;
    finite_range(req.pristine_ctr_ps, 1.0, 10_000.0, "pristine_ctr_ps")?;

    finite_range(req.eol.max_dcr_hz, 0.0, 1.0e15, "eol.max_dcr_hz")?;
    finite_range(req.eol.min_lce_ratio, 0.0, 1.0, "eol.min_lce_ratio")?;
    finite_range(
        req.eol.max_energy_res_fwhm_pct,
        0.0,
        1_000.0,
        "eol.max_energy_res_fwhm_pct",
    )?;
    finite_range(req.eol.max_ctr_ps, 0.0, 1.0e6, "eol.max_ctr_ps")?;
    Ok(())
}

fn scintillator_preset(name: &str) -> Scintillator {
    match name {
        "bgo" => scint_lib::bgo(),
        "pwo4" => scint_lib::pwo4(),
        "csi_tl" => scint_lib::csi_tl(),
        "nai_tl" => scint_lib::nai_tl(),
        "ej_200" => scint_lib::ej_200(),
        _ => scint_lib::lyso(),
    }
}

fn medium_for_scint(name: &str) -> Medium {
    match name {
        "bgo" => common_media::bgo(),
        "nai_tl" => common_media::nai_tl(),
        "ej_200" => common_media::ej_200(),
        "pwo4" => Medium::new("PbWO4", MediumType::Scintillator, 2.16)
            .with_absorption_length(1000.0)
            .with_scintillation_yield(150.0)
            .with_decay_time(15.0),
        "csi_tl" => Medium::new("CsI(Tl)", MediumType::Scintillator, 1.79)
            .with_absorption_length(400.0)
            .with_scintillation_yield(54000.0)
            .with_decay_time(1000.0),
        _ => common_media::lyso(),
    }
}

/// Run the validated radiation & ageing simulation and produce JSON output.
pub fn run(req: &RadiationRequest) -> Result<Value, (u16, String)> {
    let particle = ParticleKind::parse(&req.particle).map_err(|e| (422u16, e))?;
    let niel = NielFactors {
        neutron_1mev: 1.0,
        proton: req.niel_proton,
        gamma: req.niel_gamma,
        electron: req.niel_electron,
    };
    let sipm = SipmDamageModel {
        v_eff_cm3: req.v_eff_cm3,
        niel,
        t_ref_k: req.t_ref_k,
        dcr_hz_per_cm3_ref: req.dcr_hz_per_cm3_ref,
        dcr_doubling_temperature_k: req.dcr_doubling_temperature_k,
        alpha_ref: req.alpha_ref,
        vbd_shift_mv_per_fluence: req.vbd_shift_mv_per_fluence,
        pde_degradation_coeff: req.pde_degradation_coeff,
    };
    sipm.validate().map_err(|e| (422u16, e))?;

    let mut scin = scintillator_preset(&req.scintillator);
    scin.sigma_peak_per_gy = req.sigma_peak_per_gy;
    scin.ly_loss_coeff_per_gy = req.ly_loss_coeff_per_gy;
    scin.band_width_nm = req.band_width_nm;
    scin.tau_thermal_s = req.tau_thermal_s;
    scin.tau_optical_s = req.tau_optical_s;
    scin.thermal_recovery_weight = if req.tau_thermal_s == 0.0 && req.tau_optical_s == 0.0 {
        1.0
    } else {
        req.thermal_recovery_weight
    };
    scin.validate().map_err(|e| (422u16, e))?;

    // Evaluation copy with disabled recovery so already-integrated D_eff is applied verbatim.
    let scin_eval = Scintillator {
        thermal_recovery_weight: 1.0,
        tau_thermal_s: 0.0,
        tau_optical_s: 0.0,
        ..scin.clone()
    };
    let medium = medium_for_scint(&req.scintillator);

    // Expand profile steps into uniform substeps for smooth plotting.
    let sub = req.substeps_per_step;
    let n_sub = req.steps.len() * sub;
    let mut irr_steps = Vec::with_capacity(n_sub);
    let mut dose_rates = Vec::with_capacity(n_sub);
    for s in &req.steps {
        let dt_sub_s = (s.duration_days * SECONDS_PER_DAY) / sub as f64;
        let flux_eq = niel
            .phi_eq(s.flux_cm2_s, particle)
            .map_err(|e| (422u16, e))?;
        for _ in 0..sub {
            irr_steps.push(IrradiationStep {
                dt_s: dt_sub_s,
                flux_eq_cm2_s: flux_eq,
                t_k: s.t_k,
            });
            dose_rates.push(s.dose_rate_gy_s);
        }
    }

    // SiPM effective equivalent fluence trajectory (with or without thermal annealing).
    let eff_phi_steps: Vec<f64> = if req.annealing_tau_ref_s > 0.0 {
        let tau0_s =
            req.annealing_tau_ref_s * (-req.annealing_ea_ev / (KB_EV_PER_K * req.t_ref_k)).exp();
        if !tau0_s.is_finite() || tau0_s <= 0.0 {
            return Err((
                422u16,
                "annealing tau0 underflowed for given annealing_ea_ev and t_ref_k".to_string(),
            ));
        }
        // Verify tau at T_ref is finite.
        annealing_tau_s(tau0_s, req.annealing_ea_ev, req.t_ref_k).map_err(|e| (422u16, e))?;
        damage_profile(&irr_steps, tau0_s, req.annealing_ea_ev).map_err(|e| (422u16, e))?
    } else {
        let mut acc = 0.0_f64;
        irr_steps
            .iter()
            .map(|s| {
                acc += s.flux_eq_cm2_s * s.dt_s;
                acc
            })
            .collect()
    };

    // Output time series (index 0 = pristine t = 0, followed by n_sub substep ends).
    let cap = n_sub + 1;
    let mut t_days = Vec::with_capacity(cap);
    let mut t_years = Vec::with_capacity(cap);
    let mut t_k_series = Vec::with_capacity(cap);
    let mut flux_eq_series = Vec::with_capacity(cap);
    let mut dose_rate_series = Vec::with_capacity(cap);
    let mut cum_phi_series = Vec::with_capacity(cap);
    let mut eff_phi_series = Vec::with_capacity(cap);
    let mut cum_dose_series = Vec::with_capacity(cap);
    let mut eff_dose_series = Vec::with_capacity(cap);
    let mut dcr_hz_series = Vec::with_capacity(cap);
    let mut dcr_step_t_series = Vec::with_capacity(cap);
    let mut lce_series = Vec::with_capacity(cap);
    let mut lce_ratio_series = Vec::with_capacity(cap);
    let mut ly_ratio_series = Vec::with_capacity(cap);
    let mut tx_ratio_series = Vec::with_capacity(cap);
    let mut pde_ratio_series = Vec::with_capacity(cap);
    let mut res_pct_series = Vec::with_capacity(cap);
    let mut ctr_ps_series = Vec::with_capacity(cap);
    let mut dmu_series = Vec::with_capacity(cap);
    let mut vbd_mv_series = Vec::with_capacity(cap);

    struct SampleIn {
        day: f64,
        step_t_k: f64,
        flux_eq: f64,
        dose_rate: f64,
        cum_phi: f64,
        eff_phi: f64,
        cum_dose: f64,
        eff_dose: f64,
    }

    let mut push_point = |s: SampleIn| -> Result<f64, (u16, String)> {
        let dcr_ref = sipm
            .total_dcr_hz(s.eff_phi, req.t_ref_k, 1.0)
            .map_err(|e| (422u16, e))?;
        let dcr_step = sipm
            .total_dcr_hz(s.eff_phi, s.step_t_k, 1.0)
            .map_err(|e| (422u16, e))?;
        let vbd_mv = sipm.vbd_shift_mv(s.eff_phi).map_err(|e| (422u16, e))?;
        let pde_rat = sipm.pde_ratio(s.eff_phi).map_err(|e| (422u16, e))?;
        let impact = scin_eval
            .lod0_resolution_impact(
                &medium,
                req.crystal_path_cm,
                s.eff_dose,
                0.0,
                req.pristine_energy_res_fwhm_pct,
                req.pristine_ctr_ps,
            )
            .map_err(|e| (422u16, e))?;
        let aged_med = scin_eval
            .aged_medium(&medium, s.eff_dose, 0.0)
            .map_err(|e| (422u16, e))?;
        let dmu = scin_eval
            .induced_absorption_per_cm(scin.peak_wavelength_nm, s.eff_dose)
            .map_err(|e| (422u16, e))?;

        let combined_lce_ratio = impact.detected_photoelectron_ratio * pde_rat;
        if !combined_lce_ratio.is_finite() || combined_lce_ratio <= 0.0 {
            return Err((
                422u16,
                "combined photoelectron ratio collapsed to zero/non-finite (dose/fluence too high)"
                    .to_string(),
            ));
        }
        let scale = 1.0 / combined_lce_ratio.sqrt();
        let res_pct = req.pristine_energy_res_fwhm_pct * scale;
        let ctr_ps = req.pristine_ctr_ps * scale;

        t_days.push(s.day);
        t_years.push(s.day / DAYS_PER_YEAR);
        t_k_series.push(s.step_t_k);
        flux_eq_series.push(s.flux_eq);
        dose_rate_series.push(s.dose_rate);
        cum_phi_series.push(s.cum_phi);
        eff_phi_series.push(s.eff_phi);
        cum_dose_series.push(s.cum_dose);
        eff_dose_series.push(s.eff_dose);
        dcr_hz_series.push(dcr_ref);
        dcr_step_t_series.push(dcr_step);
        lce_series.push(req.pristine_lce * combined_lce_ratio);
        lce_ratio_series.push(combined_lce_ratio);
        ly_ratio_series.push(impact.ly_ratio);
        tx_ratio_series.push(impact.transmission_ratio);
        pde_ratio_series.push(pde_rat);
        res_pct_series.push(res_pct);
        ctr_ps_series.push(ctr_ps);
        dmu_series.push(dmu);
        vbd_mv_series.push(vbd_mv);
        Ok(aged_med.absorption_length_um)
    };

    // Initial pristine point (t = 0).
    let init_t_k = req.steps[0].t_k;
    let init_flux_eq = irr_steps[0].flux_eq_cm2_s;
    let init_dose_rate = dose_rates[0];
    let mut last_abs_len_um = push_point(SampleIn {
        day: 0.0,
        step_t_k: init_t_k,
        flux_eq: init_flux_eq,
        dose_rate: init_dose_rate,
        cum_phi: 0.0,
        eff_phi: 0.0,
        cum_dose: 0.0,
        eff_dose: 0.0,
    })?;

    // Exact incremental dual-channel scintillator recovery ODE (matches
    // Scintillator::integrate_ageing_history).
    let w_th = scin.thermal_recovery_weight;
    let w_opt = 1.0 - w_th;
    let mut elapsed_s = 0.0_f64;
    let mut cum_phi = 0.0_f64;
    let mut cum_dose = 0.0_f64;
    let mut d_th = 0.0_f64;
    let mut d_opt = 0.0_f64;

    for (i, step) in irr_steps.iter().enumerate() {
        let rate = dose_rates[i];
        elapsed_s += step.dt_s;
        cum_phi += step.flux_eq_cm2_s * step.dt_s;
        cum_dose += rate * step.dt_s;

        if scin.tau_thermal_s > 0.0 {
            let tau_th = scin
                .thermally_activated_tau_s(step.t_k, req.t_ref_k, req.scint_ea_ev)
                .map_err(|e| (422u16, e))?;
            let decay = (-step.dt_s / tau_th).exp();
            d_th = d_th * decay + w_th * rate * tau_th * (1.0 - decay);
        } else {
            d_th += w_th * rate * step.dt_s;
        }
        if scin.tau_optical_s > 0.0 {
            let decay = (-step.dt_s / scin.tau_optical_s).exp();
            d_opt = d_opt * decay + w_opt * rate * scin.tau_optical_s * (1.0 - decay);
        } else {
            d_opt += w_opt * rate * step.dt_s;
        }
        let eff_dose = d_th + d_opt;
        last_abs_len_um = push_point(SampleIn {
            day: elapsed_s / SECONDS_PER_DAY,
            step_t_k: step.t_k,
            flux_eq: step.flux_eq_cm2_s,
            dose_rate: rate,
            cum_phi,
            eff_phi: eff_phi_steps[i],
            cum_dose,
            eff_dose,
        })?;
    }

    // Evaluate EOL threshold breaches chronologically.
    let mut first_dcr_days: Option<f64> = None;
    let mut first_lce_days: Option<f64> = None;
    let mut first_res_days: Option<f64> = None;
    let mut first_ctr_days: Option<f64> = None;

    let mut worst_dcr = 0.0_f64;
    let mut worst_lce_ratio = f64::INFINITY;
    let mut worst_res = 0.0_f64;
    let mut worst_ctr = 0.0_f64;

    for (idx, &day) in t_days.iter().enumerate() {
        let dcr = dcr_hz_series[idx];
        let lcer = lce_ratio_series[idx];
        let res = res_pct_series[idx];
        let ctr = ctr_ps_series[idx];

        worst_dcr = worst_dcr.max(dcr);
        worst_lce_ratio = worst_lce_ratio.min(lcer);
        worst_res = worst_res.max(res);
        worst_ctr = worst_ctr.max(ctr);

        if req.eol.max_dcr_hz > 0.0 && first_dcr_days.is_none() && dcr > req.eol.max_dcr_hz {
            first_dcr_days = Some(day);
        }
        if req.eol.min_lce_ratio > 0.0 && first_lce_days.is_none() && lcer < req.eol.min_lce_ratio {
            first_lce_days = Some(day);
        }
        if req.eol.max_energy_res_fwhm_pct > 0.0
            && first_res_days.is_none()
            && res > req.eol.max_energy_res_fwhm_pct
        {
            first_res_days = Some(day);
        }
        if req.eol.max_ctr_ps > 0.0 && first_ctr_days.is_none() && ctr > req.eol.max_ctr_ps {
            first_ctr_days = Some(day);
        }
    }

    let (first_breach_days, first_breach_metric) = [
        ("dcr", first_dcr_days),
        ("lce", first_lce_days),
        ("energy_res", first_res_days),
        ("ctr", first_ctr_days),
    ]
    .into_iter()
    .filter_map(|(metric, day)| day.map(|d| (d, metric)))
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .map(|(d, m)| (Some(d), Some(m)))
    .unwrap_or((None, None));

    let last = t_days.len() - 1;
    Ok(json!({
        "scintillator": scin.name,
        "scintillator_id": req.scintillator,
        "particle": particle.as_str(),
        "niel_factor": niel.factor(particle),
        "t_ref_k": req.t_ref_k,
        "synthetic_warning": "Default damage coefficients are synthetic scenario parameters; library presets default to 0.0 (NOT MEASURED) pending calibrated irradiation campaigns.",
        "summary": {
            "total_days": t_days[last],
            "total_years": t_years[last],
            "cum_phi_eq_cm2": cum_phi_series[last],
            "eff_phi_eq_cm2": eff_phi_series[last],
            "cum_dose_gy": cum_dose_series[last],
            "eff_dose_gy": eff_dose_series[last],
            "pristine_dcr_hz": dcr_hz_series[0],
            "final_dcr_hz": dcr_hz_series[last],
            "pristine_lce": lce_series[0],
            "final_lce": lce_series[last],
            "final_lce_ratio": lce_ratio_series[last],
            "final_ly_ratio": ly_ratio_series[last],
            "final_transmission_ratio": tx_ratio_series[last],
            "final_pde_ratio": pde_ratio_series[last],
            "pristine_energy_res_fwhm_pct": res_pct_series[0],
            "final_energy_res_fwhm_pct": res_pct_series[last],
            "pristine_ctr_ps": ctr_ps_series[0],
            "final_ctr_ps": ctr_ps_series[last],
            "final_vbd_shift_mv": vbd_mv_series[last],
            "final_delta_mu_per_cm": dmu_series[last],
            "pristine_absorption_length_um": medium.absorption_length_um,
            "aged_absorption_length_um": last_abs_len_um,
        },
        "eol": {
            "exceeded": first_breach_days.is_some(),
            "first_breach_days": first_breach_days,
            "first_breach_years": first_breach_days.map(|d| d / DAYS_PER_YEAR),
            "first_breach_metric": first_breach_metric,
            "thresholds": req.eol,
            "checks": [
                {
                    "metric": "dcr",
                    "threshold": req.eol.max_dcr_hz,
                    "worst": worst_dcr,
                    "exceeded": first_dcr_days.is_some(),
                    "first_breach_days": first_dcr_days,
                    "first_breach_years": first_dcr_days.map(|d| d / DAYS_PER_YEAR),
                },
                {
                    "metric": "lce",
                    "threshold": req.eol.min_lce_ratio,
                    "worst": worst_lce_ratio,
                    "exceeded": first_lce_days.is_some(),
                    "first_breach_days": first_lce_days,
                    "first_breach_years": first_lce_days.map(|d| d / DAYS_PER_YEAR),
                },
                {
                    "metric": "energy_res",
                    "threshold": req.eol.max_energy_res_fwhm_pct,
                    "worst": worst_res,
                    "exceeded": first_res_days.is_some(),
                    "first_breach_days": first_res_days,
                    "first_breach_years": first_res_days.map(|d| d / DAYS_PER_YEAR),
                },
                {
                    "metric": "ctr",
                    "threshold": req.eol.max_ctr_ps,
                    "worst": worst_ctr,
                    "exceeded": first_ctr_days.is_some(),
                    "first_breach_days": first_ctr_days,
                    "first_breach_years": first_ctr_days.map(|d| d / DAYS_PER_YEAR),
                },
            ],
        },
        "series": {
            "t_days": t_days,
            "t_years": t_years,
            "t_k": t_k_series,
            "flux_eq_cm2_s": flux_eq_series,
            "dose_rate_gy_s": dose_rate_series,
            "cum_phi_eq_cm2": cum_phi_series,
            "eff_phi_eq_cm2": eff_phi_series,
            "cum_dose_gy": cum_dose_series,
            "eff_dose_gy": eff_dose_series,
            "dcr_hz": dcr_hz_series,
            "dcr_at_step_t_hz": dcr_step_t_series,
            "lce": lce_series,
            "lce_ratio": lce_ratio_series,
            "ly_ratio": ly_ratio_series,
            "transmission_ratio": tx_ratio_series,
            "pde_ratio": pde_ratio_series,
            "energy_res_fwhm_pct": res_pct_series,
            "ctr_ps": ctr_ps_series,
            "delta_mu_per_cm": dmu_series,
            "vbd_shift_mv": vbd_mv_series,
        },
    }))
}

/// `POST /api/radiation`: parse, validate, simulate, serialize.
/// `Err((status, message))` maps to the shared server error contract.
pub fn handle(body: &str) -> Result<Value, (u16, String)> {
    let raw: Value =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    let obj = raw
        .as_object()
        .ok_or_else(|| (400u16, "bad request body: expected JSON object".to_string()))?;
    if let Some(steps_val) = obj.get("steps") {
        let arr = steps_val.as_array().ok_or_else(|| {
            (
                400u16,
                "bad request body: 'steps' must be a JSON array".to_string(),
            )
        })?;
        for (i, item) in arr.iter().enumerate() {
            if !item.is_object() {
                return Err((
                    400u16,
                    format!("bad request body: steps[{i}] must be a JSON object"),
                ));
            }
        }
    }
    if obj.get("eol").is_some_and(|v| !v.is_object()) {
        return Err((
            400u16,
            "bad request body: 'eol' must be a JSON object".to_string(),
        ));
    }
    let req: RadiationRequest =
        serde_json::from_value(raw).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;
    run(&req)
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_radiation::scintillator::DoseStep;

    #[test]
    fn incremental_scintillator_ode_matches_df_radiation_exact() {
        let req = RadiationRequest::default();
        let out = run(&req).expect("default run succeeds");
        let api_eff_dose = out["summary"]["eff_dose_gy"].as_f64().unwrap();

        let mut scin = scintillator_preset(&req.scintillator);
        scin.sigma_peak_per_gy = req.sigma_peak_per_gy;
        scin.ly_loss_coeff_per_gy = req.ly_loss_coeff_per_gy;
        scin.band_width_nm = req.band_width_nm;
        scin.thermal_recovery_weight = req.thermal_recovery_weight;
        scin.tau_thermal_s = req.tau_thermal_s;
        scin.tau_optical_s = req.tau_optical_s;
        let dose_steps: Vec<DoseStep> = req
            .steps
            .iter()
            .map(|s| DoseStep {
                dt_s: s.duration_days * SECONDS_PER_DAY,
                dose_rate_gy_s: s.dose_rate_gy_s,
                t_k: s.t_k,
            })
            .collect();
        let ref_state = scin
            .integrate_ageing_history(&dose_steps, req.t_ref_k, req.scint_ea_ev)
            .unwrap();
        assert!(
            (api_eff_dose - ref_state.effective_dose_gy).abs()
                <= 1e-10 * ref_state.effective_dose_gy.max(1.0),
            "api {api_eff_dose} vs df_radiation {}",
            ref_state.effective_dose_gy
        );
    }

    #[test]
    fn zero_coefficients_leave_detector_pristine() {
        let body = r#"{
            "alpha_ref": 0.0,
            "vbd_shift_mv_per_fluence": 0.0,
            "pde_degradation_coeff": 0.0,
            "sigma_peak_per_gy": 0.0,
            "ly_loss_coeff_per_gy": 0.0
        }"#;
        let out = handle(body).expect("zero coeffs valid");
        let s = &out["summary"];
        assert!((s["final_lce_ratio"].as_f64().unwrap() - 1.0).abs() < 1e-12);
        assert!(
            (s["final_energy_res_fwhm_pct"].as_f64().unwrap()
                - s["pristine_energy_res_fwhm_pct"].as_f64().unwrap())
            .abs()
                < 1e-12
        );
        assert!(
            (s["final_ctr_ps"].as_f64().unwrap() - s["pristine_ctr_ps"].as_f64().unwrap()).abs()
                < 1e-12
        );
        assert_eq!(out["eol"]["exceeded"], false);
    }
}
