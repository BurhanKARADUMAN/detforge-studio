//! Scintillator crystal darkening & ageing: wavelength-dependent
//! induced absorption `Δμ_ind(λ, D, t)` from colour-centre formation plus
//! dual-exponential thermal/optical recovery, light-yield loss `LY(D)/LY_0`,
//! and the binding of the two into an aged optical medium for `df-optics`
//! (E4) so that LOD-0 energy / timing resolution sees the ageing.
//!
//! Core relations (all in [`Scintillator`]):
//! - Absorbed dose `D` [Gy] accumulates from the dose-rate history
//!   ( [`ageing_state`] sums `rate·dt` exactly — no saturation term); the
//!   dose rate `dD/dt` enters only through the recovery competition in `R(t)`.
//! - Induced absorption per colour centre, one centre at a time:
//!   `Δμ_λ = σ_λ · n_cc(D, t)` [1/cm], with
//!   `n_cc = K·D_eff · exp(-(λ-λ_peak)²/(2s²))`, `D_eff` = dose reduced by the
//!   dual-exponential recovery `R(t) = w_th·exp(-t/τ_th) + w_opt·exp(-t/τ_opt)`
//!   (thermal and optical bleaching; weights normalise to 1).
//! - Light yield `LY(D)/LY_0 = exp(-k_ly·D_eff)` (saturating optical loss;
//!   coefficient ÖLÇÜLMEDİ by default => 0 = no loss).
//! - [`aged_medium`]: rebuilds a [`df_optics::Medium`] with the aged
//!   absorption length `1/(μ_0 + Δμ_peak)` and aged yield.
//!
//! Policy: no panics. Every public function validates its inputs and returns
//! `Err(String)`. Coefficients this project has not measured are `0.0` and
//! documented as ÖLÇÜLMEDİ.

use serde::{Deserialize, Serialize};

use crate::annealing::KB_EV_PER_K;

/// One scintillator material with a dose response model.
///
/// All rates/coefficients are per unit absorbed dose unless named otherwise.
/// Fields default to `0.0` (ÖLÇÜLMEDİ) via [`Scintillator::new`]; the library
/// presets below are *placeholders* until calibration replaces them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scintillator {
    /// Stable material label (`LYSO:Ce`, `BGO`, `PbWO4`, `CsI(Tl)`, `NaI(Tl)`, `EJ-200`).
    pub name: String,
    /// Nominal emission peak wavelength [nm].
    pub peak_wavelength_nm: f64,
    /// Intrinsic absorption coefficient at the peak wavelength [1/cm] (before ageing).
    /// ÖLÇÜLMEDİ => 0.0.
    pub absorption_coeff_0_per_cm: f64,
    /// Colour-centre absorption cross-section scale at the peak [1/cm per Gy]:
    /// `Δμ_peak = σ_peak · K · D_eff`. ÖLÇÜLMEDİ => 0.0 (no darkening).
    pub sigma_peak_per_gy: f64,
    /// Gaussian 1-sigma (`σ`) spectral width of the induced absorption band [nm]
    /// around the peak (`exp(-(λ-λ_peak)² / (2·band_width_nm²))`; note
    /// `FWHM = 2·√(2·ln 2)·σ ≈ 2.3548·band_width_nm`). ÖLÇÜLMEDİ => 0.0.
    ///
    /// A width of 0 with a non-zero cross-section would concentrate the band on a
    /// single wavelength; [`Scintillator::validate`] therefore requires
    /// `width_nm > 0` whenever `sigma_peak_per_gy > 0`.
    pub band_width_nm: f64,
    /// Light-yield loss coefficient [1/Gy]: `LY ratio = exp(-k_ly·D_eff)`.
    /// ÖLÇÜLMEDİ => 0.0 (no loss).
    pub ly_loss_coeff_per_gy: f64,
    /// Fraction of dose-driven recovery carried by the *thermal* channel [0, 1];
    /// the optical channel carries `1 - w_th`. Only meaningful when both τ > 0.
    /// ÖLÇÜLMEDİ => 1.0 (thermal only).
    pub thermal_recovery_weight: f64,
    /// Thermal recovery time constant [s]. 0 = channel disabled. ÖLÇÜLMEDİ.
    pub tau_thermal_s: f64,
    /// Optical (bleaching) recovery time constant [s]. 0 = channel disabled. ÖLÇÜLMEDİ.
    pub tau_optical_s: f64,
}

impl Scintillator {
    /// Conservative starting point: optical/yield coefficients are 0 (ÖLÇÜLMEDİ),
    /// recovery is thermal-only (`w_th = 1`) with disabled (τ = 0) channels so
    /// the recovery factor is exactly 1 until the user enables one.
    pub fn new(name: impl Into<String>, peak_wavelength_nm: f64) -> Self {
        Self {
            name: name.into(),
            peak_wavelength_nm,
            absorption_coeff_0_per_cm: 0.0,
            sigma_peak_per_gy: 0.0,
            band_width_nm: 0.0,
            ly_loss_coeff_per_gy: 0.0,
            thermal_recovery_weight: 1.0,
            tau_thermal_s: 0.0,
            tau_optical_s: 0.0,
        }
    }

    /// Validate the configuration. Returns `Err(String)` on the first offending
    /// field; never panics.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("scintillator name must not be empty".to_string());
        }
        for (name, v) in [
            ("peak_wavelength_nm", self.peak_wavelength_nm),
            ("absorption_coeff_0_per_cm", self.absorption_coeff_0_per_cm),
            ("sigma_peak_per_gy", self.sigma_peak_per_gy),
            ("band_width_nm", self.band_width_nm),
            ("ly_loss_coeff_per_gy", self.ly_loss_coeff_per_gy),
            ("tau_thermal_s", self.tau_thermal_s),
            ("tau_optical_s", self.tau_optical_s),
        ] {
            if !v.is_finite() {
                return Err(format!("'{name}' must be finite (got {v})"));
            }
            if v < 0.0 {
                return Err(format!("'{name}' must be >= 0 (got {v})"));
            }
        }
        if !(0.0..=1.0).contains(&self.thermal_recovery_weight) {
            return Err(format!(
                "'thermal_recovery_weight' must be in [0, 1] (got {})",
                self.thermal_recovery_weight
            ));
        }
        if self.sigma_peak_per_gy > 0.0 && self.band_width_nm <= 0.0 {
            return Err(format!(
                "'band_width_nm' must be > 0 when sigma_peak_per_gy > 0 (width = {})",
                self.band_width_nm
            ));
        }
        if self.tau_thermal_s == 0.0
            && self.tau_optical_s == 0.0
            && self.thermal_recovery_weight != 1.0
        {
            return Err(format!(
                "'thermal_recovery_weight' must be 1.0 when both recovery channels are disabled (got {})",
                self.thermal_recovery_weight
            ));
        }
        Ok(())
    }

    /// Dual-exponential recovery factor
    /// `R = w_th·exp(-t/τ_th) + w_opt·exp(-t/τ_opt)` ∈ (0, 1] for finite
    /// `t_age_s ≥ 0`. Both τ = 0 disables both channels => R = 1. Never panics.
    pub fn recovery_factor(&self, t_age_s: f64) -> Result<f64, String> {
        self.validate()?;
        if !t_age_s.is_finite() || t_age_s < 0.0 {
            return Err(format!(
                "ageing time must be finite and >= 0 (got {t_age_s})"
            ));
        }
        let w_th = self.thermal_recovery_weight;
        let w_opt = 1.0 - w_th;
        let mut r = 0.0_f64;
        // exp(-x) for huge x underflows smoothly to 0 (the physical limit:
        // full recovery), so no overflow guard is needed here.
        if self.tau_thermal_s > 0.0 {
            r += w_th * (-t_age_s / self.tau_thermal_s).exp();
        }
        if self.tau_optical_s > 0.0 {
            r += w_opt * (-t_age_s / self.tau_optical_s).exp();
        }
        if self.tau_thermal_s == 0.0 && self.tau_optical_s == 0.0 {
            // Both channels disabled: nothing has recovered yet.
            return Ok(1.0);
        }
        Ok(r)
    }

    /// Effective dose after recovery, `D_eff = D · R(t_age)` [Gy], with
    /// `R ∈ (0, 1]` from [`Scintillator::recovery_factor`]. Never panics.
    pub fn effective_dose_gy(&self, d_gy: f64, t_age_s: f64) -> Result<f64, String> {
        self.validate()?;
        if !d_gy.is_finite() || d_gy < 0.0 {
            return Err(format!("dose must be finite and >= 0 (got {d_gy})"));
        }
        let r = self.recovery_factor(t_age_s)?;
        Ok(d_gy * r)
    }

    /// Wavelength-dependent induced absorption coefficient
    /// `Δμ_λ = σ_peak · K_λ · D_eff` [1/cm], where
    /// `K_λ = exp(-(λ-λ_peak)²/(2·band_width²))` is the Gaussian band shape
    /// (K = 1 at the peak). Never panics.
    pub fn induced_absorption_per_cm(
        &self,
        wavelength_nm: f64,
        d_eff_gy: f64,
    ) -> Result<f64, String> {
        self.validate()?;
        if !wavelength_nm.is_finite() || wavelength_nm <= 0.0 {
            return Err(format!(
                "wavelength must be finite and > 0 nm (got {wavelength_nm})"
            ));
        }
        if !d_eff_gy.is_finite() || d_eff_gy < 0.0 {
            return Err(format!(
                "effective dose must be finite and >= 0 (got {d_eff_gy})"
            ));
        }
        let shape = self.band_shape(wavelength_nm)?;
        Ok(self.sigma_peak_per_gy * shape * d_eff_gy)
    }

    /// Age the optical properties of a `df-optics` (E4) medium in place and
    /// return the aged copy:
    /// - absorption length `L' = 1 / (μ_0 + 1e-4 · σ_peak · D_eff)` [µm], where
    ///   `μ_0 = 1/L_medium` [1/µm] is the medium's pre-ageing absorption
    ///   coefficient, `1e-4` converts `σ_peak · D_eff` from `[1/cm]` to `[1/µm]`,
    ///   and `D_eff` is the recovered effective dose [Gy];
    /// - scintillation yield scaled by `LY(D)/LY_0` from [`Scintillator::ly_ratio`].
    ///
    /// `medium` must have a finite positive absorption length and non-negative
    /// yield; otherwise `Err`. Never panics.
    pub fn aged_medium(
        &self,
        medium: &df_optics::Medium,
        d_gy: f64,
        t_age_s: f64,
    ) -> Result<df_optics::Medium, String> {
        self.validate()?;
        if !medium.absorption_length_um.is_finite() || medium.absorption_length_um <= 0.0 {
            return Err(format!(
                "medium absorption length must be finite and > 0 (got {})",
                medium.absorption_length_um
            ));
        }
        if !medium.scintillation_yield_photons_per_me_v.is_finite()
            || medium.scintillation_yield_photons_per_me_v < 0.0
        {
            return Err(format!(
                "medium scintillation yield must be finite and >= 0 (got {})",
                medium.scintillation_yield_photons_per_me_v
            ));
        }
        let d_eff = self.effective_dose_gy(d_gy, t_age_s)?;
        let mu_0_per_um = 1.0 / medium.absorption_length_um;
        let dm_per_cm = self.sigma_peak_per_gy * d_eff; // band shape at peak = 1
        let dm_per_um = dm_per_cm * 1e-4; // 1 cm = 1e4 um => 1/cm = 1e-4 /um
        let mu_total_per_um = mu_0_per_um + dm_per_um;
        if !mu_total_per_um.is_finite() || mu_total_per_um <= 0.0 {
            return Err(format!(
                "aged absorption coefficient must be finite and > 0 (got {mu_total_per_um})"
            ));
        }
        let ly = self.ly_ratio(d_gy, t_age_s)?;
        let mut aged = df_optics::Medium::new(
            &format!("{} (aged)", medium.name),
            medium.medium_type,
            medium.refractive_index,
        )
        .with_absorption_length(1.0 / mu_total_per_um)
        .with_scintillation_yield(medium.scintillation_yield_photons_per_me_v * ly)
        .with_decay_time(medium.scintillation_decay_time_ns);
        // Preserve the optional Rayleigh length as-is (None stays None).
        aged.rayleigh_length_um = medium.rayleigh_length_um;
        Ok(aged)
    }

    /// Normalised Gaussian band shape at `wavelength_nm` (1.0 at the peak).
    fn band_shape(&self, wavelength_nm: f64) -> Result<f64, String> {
        if self.band_width_nm <= 0.0 {
            // Zero-width band is only meaningful at the peak wavelength.
            if wavelength_nm == self.peak_wavelength_nm {
                return Ok(1.0);
            }
            return Ok(0.0);
        }
        let x = (wavelength_nm - self.peak_wavelength_nm) / self.band_width_nm;
        // exp(-x²/2); reject absurd exponents instead of silently returning 0.
        if x * x > 2.0 * 700.0 {
            return Err(format!(
                "band shape exponent too large at {wavelength_nm} nm"
            ));
        }
        Ok((-0.5 * x * x).exp())
    }

    /// Light-yield ratio `LY(D)/LY_0 = exp(-k_ly · D_eff)` ∈ (0, 1]. Never panics.
    pub fn ly_ratio(&self, d_gy: f64, t_age_s: f64) -> Result<f64, String> {
        self.validate()?;
        if !d_gy.is_finite() || d_gy < 0.0 {
            return Err(format!("dose must be finite and >= 0 (got {d_gy})"));
        }
        let d_eff = self.effective_dose_gy(d_gy, t_age_s)?;
        let expo = -self.ly_loss_coeff_per_gy * d_eff;
        if expo.abs() > 700.0 {
            return Err(format!("LY loss exponent too large: {expo}"));
        }
        Ok(expo.exp())
    }

    /// Peak-wavelength total absorption coefficient after ageing [1/cm]:
    /// `μ_0 + σ_peak · K_peak · D_eff` = `μ_0 + σ_peak · D_eff` (K_peak = 1).
    /// Never panics.
    pub fn aged_absorption_coeff_at_peak_per_cm(
        &self,
        d_gy: f64,
        t_age_s: f64,
    ) -> Result<f64, String> {
        self.validate()?;
        let d_eff = self.effective_dose_gy(d_gy, t_age_s)?;
        let dm_peak = self.sigma_peak_per_gy * d_eff;
        Ok(self.absorption_coeff_0_per_cm + dm_peak)
    }

    /// Arrhenius-style temperature acceleration of the *thermal* recovery
    /// channel: `τ_eff(T) = τ_thermal · exp(Ea/(kB·T) - Ea/(kB·T_ref))`.
    /// `t_ref_k > 0`, `ea_ev >= 0`; 0.0 disables the temperature dependence.
    /// Never panics.
    pub fn thermally_activated_tau_s(
        &self,
        t_k: f64,
        t_ref_k: f64,
        ea_ev: f64,
    ) -> Result<f64, String> {
        self.validate()?;
        if !t_k.is_finite() || t_k <= 0.0 {
            return Err(format!("temperature must be finite and > 0 K (got {t_k})"));
        }
        if !t_ref_k.is_finite() || t_ref_k <= 0.0 {
            return Err(format!(
                "reference temperature must be finite and > 0 K (got {t_ref_k})"
            ));
        }
        if !ea_ev.is_finite() || ea_ev < 0.0 {
            return Err(format!("Ea must be finite and >= 0 (got {ea_ev})"));
        }
        if self.tau_thermal_s == 0.0 {
            return Ok(0.0); // channel disabled
        }
        let expo = (ea_ev / KB_EV_PER_K) * (1.0 / t_k - 1.0 / t_ref_k);
        if expo.abs() > 700.0 {
            return Err(format!("Arrhenius exponent too large: {expo}"));
        }
        Ok(self.tau_thermal_s * expo.exp())
    }

    /// Integrate a piecewise-constant dose-rate history with competing thermal
    /// and optical recovery (`dD_eff/dt = dD/dt - D_eff/τ`).
    ///
    /// Thermal channel recovery uses Arrhenius acceleration
    /// [`Scintillator::thermally_activated_tau_s`] at each step temperature `t_k`
    /// relative to `t_ref_k` with activation energy `ea_ev`; optical bleaching
    /// uses `tau_optical_s` directly. Disabled channels (`tau == 0`) do not decay.
    pub fn integrate_ageing_history(
        &self,
        steps: &[DoseStep],
        t_ref_k: f64,
        ea_ev: f64,
    ) -> Result<AgeingState, String> {
        self.validate()?;
        if !t_ref_k.is_finite() || t_ref_k <= 0.0 {
            return Err(format!(
                "reference temperature must be finite and > 0 K (got {t_ref_k})"
            ));
        }
        if !ea_ev.is_finite() || ea_ev < 0.0 {
            return Err(format!("Ea must be finite and >= 0 (got {ea_ev})"));
        }
        let w_th = self.thermal_recovery_weight;
        let w_opt = 1.0 - w_th;
        let mut dose = 0.0_f64;
        let mut elapsed = 0.0_f64;
        let mut d_th = 0.0_f64;
        let mut d_opt = 0.0_f64;

        for (i, s) in steps.iter().enumerate() {
            if !s.dt_s.is_finite() || s.dt_s < 0.0 {
                return Err(format!(
                    "step {i}: dt must be finite and >= 0 (got {})",
                    s.dt_s
                ));
            }
            if !s.dose_rate_gy_s.is_finite() || s.dose_rate_gy_s < 0.0 {
                return Err(format!(
                    "step {i}: dose rate must be finite and >= 0 (got {})",
                    s.dose_rate_gy_s
                ));
            }
            if !s.t_k.is_finite() || s.t_k <= 0.0 {
                return Err(format!(
                    "step {i}: temperature must be finite and > 0 K (got {})",
                    s.t_k
                ));
            }
            dose += s.dose_rate_gy_s * s.dt_s;
            elapsed += s.dt_s;

            if self.tau_thermal_s > 0.0 {
                let tau_th = self.thermally_activated_tau_s(s.t_k, t_ref_k, ea_ev)?;
                let decay = (-s.dt_s / tau_th).exp();
                d_th = d_th * decay + w_th * s.dose_rate_gy_s * tau_th * (1.0 - decay);
            } else {
                d_th += w_th * s.dose_rate_gy_s * s.dt_s;
            }

            if self.tau_optical_s > 0.0 {
                let decay = (-s.dt_s / self.tau_optical_s).exp();
                d_opt =
                    d_opt * decay + w_opt * s.dose_rate_gy_s * self.tau_optical_s * (1.0 - decay);
            } else {
                d_opt += w_opt * s.dose_rate_gy_s * s.dt_s;
            }
        }

        let effective = d_th + d_opt;
        if !dose.is_finite() || !effective.is_finite() || !elapsed.is_finite() {
            return Err("ageing history integration produced non-finite state".to_string());
        }
        Ok(AgeingState {
            dose_gy: dose,
            effective_dose_gy: effective,
            elapsed_s: elapsed,
        })
    }

    /// Propagate scintillator darkening and light-yield loss to LOD-0 energy
    /// and timing resolution using photon-statistics scaling (`1 / sqrt(N_pe)`).
    pub fn lod0_resolution_impact(
        &self,
        medium: &df_optics::Medium,
        path_length_cm: f64,
        d_gy: f64,
        t_age_s: f64,
        pristine_energy_res_fwhm_pct: f64,
        pristine_time_res_ps: f64,
    ) -> Result<AgedLod0Impact, String> {
        if !path_length_cm.is_finite() || path_length_cm < 0.0 {
            return Err(format!(
                "path length must be finite and >= 0 cm (got {path_length_cm})"
            ));
        }
        if !pristine_energy_res_fwhm_pct.is_finite() || pristine_energy_res_fwhm_pct <= 0.0 {
            return Err(format!(
                "pristine energy resolution must be finite and > 0% (got {pristine_energy_res_fwhm_pct})"
            ));
        }
        if !pristine_time_res_ps.is_finite() || pristine_time_res_ps <= 0.0 {
            return Err(format!(
                "pristine timing resolution must be finite and > 0 ps (got {pristine_time_res_ps})"
            ));
        }
        let aged = self.aged_medium(medium, d_gy, t_age_s)?;
        let ly_ratio = self.ly_ratio(d_gy, t_age_s)?;
        let delta_mu_per_um =
            (1.0 / aged.absorption_length_um - 1.0 / medium.absorption_length_um).max(0.0);
        let path_um = path_length_cm * 1e4;
        let transmission_ratio = (-delta_mu_per_um * path_um).exp();
        let detected_photoelectron_ratio = ly_ratio * transmission_ratio;
        if !detected_photoelectron_ratio.is_finite() || detected_photoelectron_ratio <= 0.0 {
            return Err("detected photoelectron ratio collapsed to zero/non-finite".to_string());
        }
        let scale = 1.0 / detected_photoelectron_ratio.sqrt();
        Ok(AgedLod0Impact {
            ly_ratio,
            transmission_ratio,
            detected_photoelectron_ratio,
            aged_energy_res_fwhm_pct: pristine_energy_res_fwhm_pct * scale,
            aged_time_res_ps: pristine_time_res_ps * scale,
        })
    }
}

/// Photon-statistics LOD-0 resolution impact of scintillator darkening & LY loss.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AgedLod0Impact {
    /// Light-yield fraction `LY(D)/LY_0`.
    pub ly_ratio: f64,
    /// Relative optical transmission `exp(-Δμ_ind · L_path)` over the crystal path.
    pub transmission_ratio: f64,
    /// Combined relative detected photoelectron yield `ly_ratio * transmission_ratio`.
    pub detected_photoelectron_ratio: f64,
    /// Aged LOD-0 energy resolution FWHM [%], scaled by `1 / sqrt(N_pe_ratio)`.
    pub aged_energy_res_fwhm_pct: f64,
    /// Aged LOD-0 timing resolution [ps], scaled by `1 / sqrt(N_pe_ratio)`.
    pub aged_time_res_ps: f64,
}

/// Ageing history input: a list of dose-rate steps.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DoseStep {
    /// Step duration [s], >= 0.
    pub dt_s: f64,
    /// Dose rate in the step [Gy/s], >= 0.
    pub dose_rate_gy_s: f64,
    /// Step temperature [K], > 0.
    pub t_k: f64,
}

/// Ageing state after integrating a [`DoseStep`] history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgeingState {
    /// Absorbed dose [Gy] at the end of the history (sum of `rate·dt`, no recovery).
    pub dose_gy: f64,
    /// Effective (recovered) dose [Gy]. [`ageing_state`] sets this equal to
    /// `dose_gy`; [`Scintillator::integrate_ageing_history`] integrates the
    /// competing thermal/optical recovery channels over the step history.
    pub effective_dose_gy: f64,
    /// Total elapsed time [s].
    pub elapsed_s: f64,
}

/// Integrate a piecewise-constant dose-rate history into an [`AgeingState`].
///
/// The dose accumulation is exact for constant rate within each step
/// (`ΔD = rate·dt`); thermal recovery during the history is handled by the
/// caller through [`Scintillator::recovery_factor`] once a single effective
/// temperature is relevant. Returns `Err(String)` on any invalid step. Never panics.
pub fn ageing_state(steps: &[DoseStep]) -> Result<AgeingState, String> {
    let mut dose = 0.0_f64;
    let mut elapsed = 0.0_f64;
    for (i, s) in steps.iter().enumerate() {
        if !s.dt_s.is_finite() || s.dt_s < 0.0 {
            return Err(format!(
                "step {i}: dt must be finite and >= 0 (got {})",
                s.dt_s
            ));
        }
        if !s.dose_rate_gy_s.is_finite() || s.dose_rate_gy_s < 0.0 {
            return Err(format!(
                "step {i}: dose rate must be finite and >= 0 (got {})",
                s.dose_rate_gy_s
            ));
        }
        if !s.t_k.is_finite() || s.t_k <= 0.0 {
            return Err(format!(
                "step {i}: temperature must be finite and > 0 K (got {})",
                s.t_k
            ));
        }
        dose += s.dose_rate_gy_s * s.dt_s;
        elapsed += s.dt_s;
    }
    Ok(AgeingState {
        dose_gy: dose,
        // No recovery is folded in here: the caller applies it with the final
        // temperature via Scintillator::recovery_factor.
        effective_dose_gy: dose,
        elapsed_s: elapsed,
    })
}

/// Library presets. These are *placeholder* coefficients (ÖLÇÜLMEDİ) chosen only
/// so the model runs end-to-end; replace them from irradiation campaigns /
/// calibration before quantitative use.
///
/// The dose-response coefficients (`sigma_peak_per_gy`, `ly_loss_coeff_per_gy`)
/// are `0.0` for every preset — they are the values a calibration must supply.
/// Emission peak wavelengths match `df_optics::medium::peak_wavelength_nm`.
pub mod library {
    use super::Scintillator;

    /// LYSO:Ce — peak ~420 nm, fast (~40 ns), high Z_eff.
    pub fn lyso() -> Scintillator {
        Scintillator {
            name: "LYSO:Ce".to_string(),
            peak_wavelength_nm: 420.0,
            absorption_coeff_0_per_cm: 0.0, // ÖLÇÜLMEDİ (intrinsic, before ageing)
            sigma_peak_per_gy: 0.0,         // ÖLÇÜLMEDİ — needs irradiation campaign
            band_width_nm: 80.0,            // placeholder band width (ÖLÇÜLMEDİ)
            ly_loss_coeff_per_gy: 0.0,      // ÖLÇÜLMEDİ
            thermal_recovery_weight: 1.0,
            tau_thermal_s: 0.0, // disabled until calibrated
            tau_optical_s: 0.0, // disabled until calibrated
        }
    }

    /// BGO — peak ~480 nm, slow (~300 ns), high density.
    pub fn bgo() -> Scintillator {
        Scintillator {
            name: "BGO".to_string(),
            peak_wavelength_nm: 480.0,
            absorption_coeff_0_per_cm: 0.0, // ÖLÇÜLMEDİ
            sigma_peak_per_gy: 0.0,         // ÖLÇÜLMEDİ
            band_width_nm: 80.0,            // placeholder (ÖLÇÜLMEDİ)
            ly_loss_coeff_per_gy: 0.0,      // ÖLÇÜLMEDİ
            thermal_recovery_weight: 1.0,
            tau_thermal_s: 0.0,
            tau_optical_s: 0.0,
        }
    }

    /// PbWO4 — peak ~420–430 nm, very fast, Cherenkov-assisted.
    pub fn pwo4() -> Scintillator {
        Scintillator {
            name: "PbWO4".to_string(),
            peak_wavelength_nm: 425.0,
            absorption_coeff_0_per_cm: 0.0, // ÖLÇÜLMEDİ
            sigma_peak_per_gy: 0.0,         // ÖLÇÜLMEDİ
            band_width_nm: 60.0,            // placeholder (ÖLÇÜLMEDİ)
            ly_loss_coeff_per_gy: 0.0,      // ÖLÇÜLMEDİ
            thermal_recovery_weight: 1.0,
            tau_thermal_s: 0.0,
            tau_optical_s: 0.0,
        }
    }

    /// CsI(Tl) — peak ~550 nm, hygroscopic, slow (~1 µs).
    pub fn csi_tl() -> Scintillator {
        Scintillator {
            name: "CsI(Tl)".to_string(),
            peak_wavelength_nm: 550.0,
            absorption_coeff_0_per_cm: 0.0, // ÖLÇÜLMEDİ
            sigma_peak_per_gy: 0.0,         // ÖLÇÜLMEDİ
            band_width_nm: 80.0,            // placeholder (ÖLÇÜLMEDİ)
            ly_loss_coeff_per_gy: 0.0,      // ÖLÇÜLMEDİ
            thermal_recovery_weight: 1.0,
            tau_thermal_s: 0.0,
            tau_optical_s: 0.0,
        }
    }

    /// NaI(Tl) — peak ~415 nm, the classic reference scintillator.
    pub fn nai_tl() -> Scintillator {
        Scintillator {
            name: "NaI(Tl)".to_string(),
            peak_wavelength_nm: 415.0,
            absorption_coeff_0_per_cm: 0.0, // ÖLÇÜLMEDİ
            sigma_peak_per_gy: 0.0,         // ÖLÇÜLMEDİ
            band_width_nm: 80.0,            // placeholder (ÖLÇÜLMEDİ)
            ly_loss_coeff_per_gy: 0.0,      // ÖLÇÜLMEDİ
            thermal_recovery_weight: 1.0,
            tau_thermal_s: 0.0,
            tau_optical_s: 0.0,
        }
    }

    /// EJ-200 plastic scintillator — peak ~425 nm, fast (~2.4 ns).
    pub fn ej_200() -> Scintillator {
        Scintillator {
            name: "EJ-200".to_string(),
            peak_wavelength_nm: 425.0,
            absorption_coeff_0_per_cm: 0.0, // ÖLÇÜLMEDİ
            sigma_peak_per_gy: 0.0,         // ÖLÇÜLMEDİ
            band_width_nm: 80.0,            // placeholder (ÖLÇÜLMEDİ)
            ly_loss_coeff_per_gy: 0.0,      // ÖLÇÜLMEDİ
            thermal_recovery_weight: 1.0,
            tau_thermal_s: 0.0,
            tau_optical_s: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Scintillator {
        Scintillator {
            name: "TEST".to_string(),
            peak_wavelength_nm: 420.0,
            absorption_coeff_0_per_cm: 0.005,
            sigma_peak_per_gy: 1e-4,
            band_width_nm: 80.0,
            ly_loss_coeff_per_gy: 1e-4,
            thermal_recovery_weight: 0.5,
            tau_thermal_s: 100.0,
            tau_optical_s: 1000.0,
        }
    }

    #[test]
    fn induced_absorption_is_linear_in_effective_dose() {
        let s = sample();
        let a1 = s.induced_absorption_per_cm(420.0, 100.0).unwrap();
        let a2 = s.induced_absorption_per_cm(420.0, 200.0).unwrap();
        assert!((a2 - 2.0 * a1).abs() <= 1e-12 * a1.max(1.0));
    }

    #[test]
    fn band_shape_peaks_at_emission_and_falls_off() {
        let s = sample();
        let peak = s.induced_absorption_per_cm(420.0, 1.0).unwrap();
        let off = s.induced_absorption_per_cm(500.0, 1.0).unwrap();
        assert!(peak > off && off > 0.0);
        // symmetric Gaussian: 420±80 nm give equal Δμ
        let lo = s.induced_absorption_per_cm(340.0, 1.0).unwrap();
        let hi = s.induced_absorption_per_cm(500.0, 1.0).unwrap();
        assert!((lo - hi).abs() < 1e-15);
    }

    #[test]
    fn ly_ratio_decreases_with_dose_and_recovers_with_age() {
        let s = sample();
        let r0 = s.ly_ratio(0.0, 0.0).unwrap();
        let r1 = s.ly_ratio(1e4, 0.0).unwrap();
        assert!((r0 - 1.0).abs() < 1e-15);
        assert!(r1 < r0 && r1 > 0.0);
        // recovery: longer age => more LY recovered
        let young = s.ly_ratio(1e4, 0.0).unwrap();
        let old = s.ly_ratio(1e4, 1e5).unwrap();
        assert!(old > young);
    }

    #[test]
    fn recovery_factor_is_between_zero_and_one() {
        let s = sample();
        for t in [0.0, 1.0, 100.0, 1e4] {
            let r = s.recovery_factor(t).unwrap();
            assert!(r > 0.0 && r <= 1.0, "R={r} at t={t}");
        }
        // t >> τ: complete recovery (R underflows to 0), still in [0, 1].
        let r_full = s.recovery_factor(1e6).unwrap();
        assert!((0.0..=1.0).contains(&r_full));
        // disabled channels => exactly 1
        let mut s2 = sample();
        s2.tau_thermal_s = 0.0;
        s2.tau_optical_s = 0.0;
        s2.thermal_recovery_weight = 1.0;
        assert_eq!(s2.recovery_factor(1e9).unwrap(), 1.0);
    }

    #[test]
    fn effective_dose_equals_dose_times_recovery() {
        let s = sample();
        let d = 500.0;
        let t = 250.0;
        let r = s.recovery_factor(t).unwrap();
        assert!((s.effective_dose_gy(d, t).unwrap() - d * r).abs() < 1e-12);
    }

    #[test]
    fn arrhenius_tau_hotter_is_faster() {
        let s = sample();
        let cold = s.thermally_activated_tau_s(253.0, 293.0, 0.5).unwrap();
        let hot = s.thermally_activated_tau_s(353.0, 293.0, 0.5).unwrap();
        assert!(hot < cold && hot > 0.0);
        // at T_ref the channel is unchanged
        let ref_tau = s.thermally_activated_tau_s(293.0, 293.0, 0.5).unwrap();
        assert!((ref_tau - s.tau_thermal_s).abs() < 1e-12);
    }

    #[test]
    fn library_presets_validate_and_have_zero_dose_response() {
        for s in [
            library::lyso(),
            library::bgo(),
            library::pwo4(),
            library::csi_tl(),
            library::nai_tl(),
            library::ej_200(),
        ] {
            assert!(s.validate().is_ok(), "{:?}", s.name);
            // placeholders: no dose response until calibrated
            assert_eq!(s.sigma_peak_per_gy, 0.0);
            assert_eq!(s.ly_loss_coeff_per_gy, 0.0);
            // zero dose => no induced absorption, LY ratio 1
            assert_eq!(
                s.induced_absorption_per_cm(s.peak_wavelength_nm, 0.0)
                    .unwrap(),
                0.0
            );
            assert_eq!(s.ly_ratio(0.0, 0.0).unwrap(), 1.0);
        }
    }

    #[test]
    fn invalid_inputs_return_err_not_panic() {
        let s = sample();
        assert!(s.induced_absorption_per_cm(-1.0, 1.0).is_err());
        assert!(s.induced_absorption_per_cm(f64::NAN, 1.0).is_err());
        assert!(s.induced_absorption_per_cm(420.0, -1.0).is_err());
        assert!(s.ly_ratio(f64::INFINITY, 0.0).is_err());
        assert!(s.recovery_factor(-1.0).is_err());
        assert!(s.effective_dose_gy(f64::NAN, 0.0).is_err());
        assert!(s.thermally_activated_tau_s(0.0, 293.0, 0.5).is_err());
        assert!(s.thermally_activated_tau_s(293.0, 293.0, -1.0).is_err());

        let mut bad = sample();
        bad.band_width_nm = -1.0;
        assert!(bad.validate().is_err());
        bad = sample();
        bad.thermal_recovery_weight = 1.5;
        assert!(bad.validate().is_err());
        bad = sample();
        bad.tau_thermal_s = 0.0;
        bad.tau_optical_s = 0.0;
        bad.thermal_recovery_weight = 0.5;
        assert!(bad.validate().is_err());
        // zero-width band with positive cross-section is rejected
        bad = sample();
        bad.band_width_nm = 0.0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn model_roundtrips_through_json() {
        let s = sample();
        let json = serde_json::to_string(&s).unwrap();
        let back: Scintillator = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn aged_medium_shortens_absorption_length_and_reduces_yield() {
        let s = sample();
        let medium = df_optics::common_media::lyso();
        let l0 = medium.absorption_length_um;
        let y0 = medium.scintillation_yield_photons_per_me_v;

        // Zero dose => absorption length unchanged (mu_0 + 0), yield ratio 1.
        let m_age0 = s.aged_medium(&medium, 0.0, 0.0).unwrap();
        assert!((m_age0.absorption_length_um - l0).abs() < 1e-9);
        assert!((m_age0.scintillation_yield_photons_per_me_v - y0).abs() < 1e-9);

        // Positive dose => shorter absorption length, lower yield.
        let d = 1e4;
        let aged = s.aged_medium(&medium, d, 0.0).unwrap();
        assert!(aged.absorption_length_um < l0);
        assert!(aged.scintillation_yield_photons_per_me_v < y0);
        // consistency with the scalar APIs (1/cm -> 1/um via 1e-4)
        let mu_expected = 1.0 / l0 + 1e-4 * s.sigma_peak_per_gy * d;
        assert!((1.0 / aged.absorption_length_um - mu_expected).abs() < 1e-9);
        let ly_expected = s.ly_ratio(d, 0.0).unwrap();
        assert!((aged.scintillation_yield_photons_per_me_v - y0 * ly_expected).abs() < 1e-6);

        // Recovery restores yield toward the pristine value.
        let recovered = s.aged_medium(&medium, d, 1e6).unwrap();
        assert!(
            recovered.scintillation_yield_photons_per_me_v
                > aged.scintillation_yield_photons_per_me_v
        );
    }

    #[test]
    fn aged_medium_rejects_bad_medium() {
        let s = sample();
        let mut bad = df_optics::common_media::lyso();
        bad.absorption_length_um = 0.0;
        assert!(s.aged_medium(&bad, 1.0, 0.0).is_err());
        bad = df_optics::common_media::lyso();
        bad.scintillation_yield_photons_per_me_v = -1.0;
        assert!(s.aged_medium(&bad, 1.0, 0.0).is_err());
        // bad dose arguments propagate
        let m = df_optics::common_media::lyso();
        assert!(s.aged_medium(&m, -1.0, 0.0).is_err());
        assert!(s.aged_medium(&m, f64::NAN, 0.0).is_err());
    }

    #[test]
    fn aged_absorption_coeff_matches_induced_absorption() {
        let s = sample();
        let d = 1e3;
        let total = s.aged_absorption_coeff_at_peak_per_cm(d, 0.0).unwrap();
        let expected = s.absorption_coeff_0_per_cm + s.sigma_peak_per_gy * d;
        assert!((total - expected).abs() < 1e-12);
    }

    #[test]
    fn ageing_state_accumulates_dose() {
        let steps = vec![
            DoseStep {
                dt_s: 10.0,
                dose_rate_gy_s: 1.0,
                t_k: 293.0,
            },
            DoseStep {
                dt_s: 5.0,
                dose_rate_gy_s: 2.0,
                t_k: 293.0,
            },
            DoseStep {
                dt_s: 0.0,
                dose_rate_gy_s: 99.0,
                t_k: 293.0,
            },
        ];
        let st = ageing_state(&steps).unwrap();
        assert!((st.dose_gy - 20.0).abs() < 1e-12);
        assert!((st.elapsed_s - 15.0).abs() < 1e-12);
        assert!(ageing_state(&[]).unwrap().dose_gy == 0.0);
    }

    #[test]
    fn ageing_state_rejects_bad_steps() {
        let good = DoseStep {
            dt_s: 1.0,
            dose_rate_gy_s: 1.0,
            t_k: 293.0,
        };
        assert!(ageing_state(&[DoseStep { dt_s: -1.0, ..good }]).is_err());
        assert!(ageing_state(&[DoseStep {
            dose_rate_gy_s: -1.0,
            ..good
        }])
        .is_err());
        assert!(ageing_state(&[DoseStep { t_k: 0.0, ..good }]).is_err());
        assert!(ageing_state(&[DoseStep {
            dose_rate_gy_s: f64::NAN,
            ..good
        }])
        .is_err());
    }

    #[test]
    fn dose_rate_history_models_recovery_competition_and_lod0_impact() {
        let s = sample();
        // Fast delivery (1000 Gy in 1 s) vs slow delivery (1000 Gy over 10000 s).
        let fast = s
            .integrate_ageing_history(
                &[DoseStep {
                    dt_s: 1.0,
                    dose_rate_gy_s: 1000.0,
                    t_k: 293.0,
                }],
                293.0,
                0.5,
            )
            .unwrap();
        let slow = s
            .integrate_ageing_history(
                &[DoseStep {
                    dt_s: 10_000.0,
                    dose_rate_gy_s: 0.1,
                    t_k: 293.0,
                }],
                293.0,
                0.5,
            )
            .unwrap();
        assert!((fast.dose_gy - 1000.0).abs() < 1e-9);
        assert!((slow.dose_gy - 1000.0).abs() < 1e-9);
        assert!(fast.effective_dose_gy > slow.effective_dose_gy);

        // Instantaneous pulse + post-irradiation wait matches effective_dose_gy(D, t).
        let pulsed = s
            .integrate_ageing_history(
                &[
                    DoseStep {
                        dt_s: 1e-6,
                        dose_rate_gy_s: 1e9,
                        t_k: 293.0,
                    },
                    DoseStep {
                        dt_s: 250.0,
                        dose_rate_gy_s: 0.0,
                        t_k: 293.0,
                    },
                ],
                293.0,
                0.5,
            )
            .unwrap();
        let expected_eff = s.effective_dose_gy(1000.0, 250.0).unwrap();
        assert!((pulsed.effective_dose_gy - expected_eff).abs() < 1e-4);

        let medium = df_optics::common_media::lyso();
        let impact = s
            .lod0_resolution_impact(&medium, 2.0, 1e4, 0.0, 8.0, 200.0)
            .unwrap();
        assert!(impact.ly_ratio < 1.0);
        assert!(impact.transmission_ratio < 1.0);
        assert!(impact.aged_energy_res_fwhm_pct > 8.0);
        assert!(impact.aged_time_res_ps > 200.0);
        assert!(s
            .lod0_resolution_impact(&medium, -1.0, 1e4, 0.0, 8.0, 200.0)
            .is_err());
    }
}
