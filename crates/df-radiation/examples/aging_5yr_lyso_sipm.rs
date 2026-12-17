//! working example: 5-year LYSO:Ce + SiPM detector radiation ageing scenario.
//!
//! Models 60 monthly steps (5 operational years = 5 cycles of 11 beam-on months
//! at 293 K followed by a 1-month 80 °C warm-annealing maintenance window) using:
//! - NIEL 1 MeV neutron-equivalent scaling (`df_radiation::niel`)
//! - Arrhenius thermal annealing ODE (`df_radiation::annealing::damage_profile`)
//! - SiPM DCR growth, `ΔV_bd` shift and PDE degradation (`df_radiation::damage`)
//! - Scintillator colour-centre darkening, dual-exponential recovery and
//!   `df-optics` aged medium binding (`df_radiation::scintillator`)
//! - Photon-statistics `1/√N_pe` energy resolution and CTR degradation
//! - End-of-life (EOL) threshold monitoring (DCR, LCE, FWHM, CTR)
//!
//! IMPORTANT: Damage coefficients below are **synthetic scenario parameters**
//! chosen for demonstration. Library presets default to `0.0` (ÖLÇÜLMEDİ) until
//! calibrated against irradiation campaigns (see `docs/manual/radyasyon-yaslanma.md`
//! and `validation/benchmarks/w_radiation_aging/result.json`).
//!
//! Run with:
//! `cargo run -p df-radiation --example aging_5yr_lyso_sipm`

use df_optics::common_media;
use df_radiation::annealing::{annealing_tau_s, damage_profile, IrradiationStep, KB_EV_PER_K};
use df_radiation::damage::SipmDamageModel;
use df_radiation::niel::{NielFactors, ParticleKind};
use df_radiation::scintillator::{DoseStep, Scintillator};

const SECONDS_PER_DAY: f64 = 86_400.0;
const DAYS_PER_MONTH: f64 = 365.25 / 12.0;

fn main() -> Result<(), String> {
    println!("=== df-radiation: 5-year LYSO:Ce + SiPM ageing scenario ===");
    println!(
        "Note: damage coefficients are synthetic scenario parameters (library presets = 0.0 / OLCULMEDI).\n"
    );

    // 1. Pristine LYSO:Ce optical medium (df-optics) + baseline detector metrics.
    let medium = common_media::lyso();
    let crystal_path_cm = 2.0;
    let pristine_lce = 0.65;
    let pristine_res_pct = 10.0;
    let pristine_ctr_ps = 180.0;

    // 2. Synthetic SiPM damage & Arrhenius annealing model.
    let t_ref_k = 293.0;
    let sipm = SipmDamageModel {
        v_eff_cm3: 1.0e-3,
        niel: NielFactors::default(),
        t_ref_k,
        dcr_hz_per_cm3_ref: 1.0e8, // 100 kHz baseline at 293 K for 1 mm^3 effective volume
        dcr_doubling_temperature_k: 8.0,
        alpha_ref: 0.08,                  // synthetic [Hz / (n_eq/cm^2 * cm^3)]
        vbd_shift_mv_per_fluence: 1.0e-8, // synthetic [mV / (n_eq/cm^2)]
        pde_degradation_coeff: 1.2e-11,   // synthetic [cm^2 / n_eq]
    };
    sipm.validate()?;

    let sipm_ea_ev = 0.50;
    let sipm_tau_ref_s = 5.0e7; // ~1.58 yr at 293 K; accelerates ~29x at 353 K
    let sipm_tau0_s = sipm_tau_ref_s * (-sipm_ea_ev / (KB_EV_PER_K * t_ref_k)).exp();
    let tau_check = annealing_tau_s(sipm_tau0_s, sipm_ea_ev, t_ref_k)?;
    let tau_warm = annealing_tau_s(sipm_tau0_s, sipm_ea_ev, 353.0)?;
    println!(
        "SiPM annealing: tau(293 K) = {:.2e} s ({:.1} d), tau(353 K) = {:.2e} s ({:.1} d)",
        tau_check,
        tau_check / SECONDS_PER_DAY,
        tau_warm,
        tau_warm / SECONDS_PER_DAY
    );

    // 3. Synthetic LYSO:Ce darkening & dual-exponential thermal/optical recovery model.
    let scin = Scintillator {
        name: "LYSO:Ce (synthetic scenario)".to_string(),
        peak_wavelength_nm: 420.0,
        absorption_coeff_0_per_cm: 0.02,
        sigma_peak_per_gy: 2.0e-5,    // synthetic [1/(cm*Gy)]
        band_width_nm: 80.0,          // synthetic [nm]
        ly_loss_coeff_per_gy: 3.0e-5, // synthetic [1/Gy]
        thermal_recovery_weight: 0.80,
        tau_thermal_s: 8.0e7,
        tau_optical_s: 1.5e7,
    };
    scin.validate()?;
    let scint_ea_ev = 0.40;
    // Evaluation copy with disabled recovery so effective dose D_eff is applied directly.
    let scin_eval = Scintillator {
        thermal_recovery_weight: 1.0,
        tau_thermal_s: 0.0,
        tau_optical_s: 0.0,
        ..scin.clone()
    };

    // 4. Build a 5-year (60-month) irradiation + annual warm-annealing profile.
    let dt_month_s = DAYS_PER_MONTH * SECONDS_PER_DAY;
    let beam_flux_cm2_s = 80.0; // incident 1 MeV n_eq/cm^2/s during beam-on months
    let beam_dose_rate_gy_s = 1.5e-4; // Gy/s during beam-on months (~4.3 kGy/yr)
    let beam_flux_eq_cm2_s = sipm
        .niel
        .phi_eq(beam_flux_cm2_s, ParticleKind::Neutron1mev)?;

    let mut irr_steps = Vec::with_capacity(60);
    let mut dose_steps = Vec::with_capacity(60);
    for month in 1..=60usize {
        let is_anneal_window = month % 12 == 0;
        let (flux_eq, dose_rate, t_k) = if is_anneal_window {
            (0.0, 0.0, 353.0) // 1-month beam-off maintenance at 80 °C
        } else {
            (beam_flux_eq_cm2_s, beam_dose_rate_gy_s, t_ref_k)
        };
        irr_steps.push(IrradiationStep {
            dt_s: dt_month_s,
            flux_eq_cm2_s: flux_eq,
            t_k,
        });
        dose_steps.push(DoseStep {
            dt_s: dt_month_s,
            dose_rate_gy_s: dose_rate,
            t_k,
        });
    }

    let eff_phi_series = damage_profile(&irr_steps, sipm_tau0_s, sipm_ea_ev)?;

    // 5. End-of-life (EOL) acceptance thresholds for this scenario.
    let eol_max_dcr_hz = 1.0e6; // 1.0 MHz
    let eol_min_lce_ratio = 0.50; // 50% of pristine LCE
    let eol_max_res_pct = 15.0; // 15% FWHM
    let eol_max_ctr_ps = 270.0; // 270 ps FWHM

    let mut first_dcr_eol: Option<usize> = None;
    let mut first_lce_eol: Option<usize> = None;
    let mut first_res_eol: Option<usize> = None;
    let mut first_ctr_eol: Option<usize> = None;

    println!(
        "\n{:>5} {:>6} {:>9} {:>10} {:>9} {:>8} {:>8} {:>8} {:>8} {:>8}",
        "Month",
        "Year",
        "Phi_eff",
        "D_eff[Gy]",
        "DCR[kHz]",
        "LCE[%]",
        "LY_rat",
        "FWHM[%]",
        "CTR[ps]",
        "L_abs[um]"
    );
    println!("{}", "-".repeat(92));

    for (idx, &phi_eff) in eff_phi_series.iter().enumerate() {
        let month = idx + 1;
        let state = scin.integrate_ageing_history(&dose_steps[..=idx], t_ref_k, scint_ea_ev)?;
        let d_eff = state.effective_dose_gy;

        // Evaluate operational DCR at nominal 293 K (reporting room-temp performance).
        let dcr_hz = sipm.total_dcr_hz(phi_eff, t_ref_k, 1.0)?;
        let pde_ratio = sipm.pde_ratio(phi_eff)?;
        let impact = scin_eval.lod0_resolution_impact(
            &medium,
            crystal_path_cm,
            d_eff,
            0.0,
            pristine_res_pct,
            pristine_ctr_ps,
        )?;
        let aged_med = scin_eval.aged_medium(&medium, d_eff, 0.0)?;
        let lce_ratio = impact.detected_photoelectron_ratio * pde_ratio;
        let lce_pct = pristine_lce * lce_ratio * 100.0;
        let scale = 1.0 / lce_ratio.sqrt();
        let res_pct = pristine_res_pct * scale;
        let ctr_ps = pristine_ctr_ps * scale;

        if first_dcr_eol.is_none() && dcr_hz > eol_max_dcr_hz {
            first_dcr_eol = Some(month);
        }
        if first_lce_eol.is_none() && lce_ratio < eol_min_lce_ratio {
            first_lce_eol = Some(month);
        }
        if first_res_eol.is_none() && res_pct > eol_max_res_pct {
            first_res_eol = Some(month);
        }
        if first_ctr_eol.is_none() && ctr_ps > eol_max_ctr_ps {
            first_ctr_eol = Some(month);
        }

        // Print every 6 months plus the final month and annealing transitions at year 1/5.
        if month == 1 || month % 6 == 0 || month == 11 || month == 59 {
            println!(
                "{:>5} {:>6.2} {:>9.2e} {:>10.1} {:>9.1} {:>8.2} {:>8.3} {:>8.2} {:>8.1} {:>8.1}",
                month,
                month as f64 / 12.0,
                phi_eff,
                d_eff,
                dcr_hz * 1.0e-3,
                lce_pct,
                impact.ly_ratio,
                res_pct,
                ctr_ps,
                aged_med.absorption_length_um
            );
        }
    }

    let final_phi = *eff_phi_series.last().unwrap_or(&0.0);
    let final_state = scin.integrate_ageing_history(&dose_steps, t_ref_k, scint_ea_ev)?;
    let final_vbd_mv = sipm.vbd_shift_mv(final_phi)?;
    let final_dmu = scin_eval
        .induced_absorption_per_cm(scin.peak_wavelength_nm, final_state.effective_dose_gy)?;

    println!("\n=== 5-Year Summary & EOL Threshold Check ===");
    println!(
        "Cumulative dose: {:.1} Gy | Effective dose (after recovery): {:.1} Gy",
        final_state.dose_gy, final_state.effective_dose_gy
    );
    println!(
        "Final ΔV_bd: {:.2} mV | Induced absorption Δμ(420 nm): {:.4} cm^-1",
        final_vbd_mv, final_dmu
    );
    let fmt_eol = |m: Option<usize>| match m {
        Some(mo) => format!("BREACHED at month {mo} ({:.2} yr)", mo as f64 / 12.0),
        None => "OK (not breached within 5 yr)".to_string(),
    };
    println!(
        "  EOL DCR > {:.0} kHz      : {}",
        eol_max_dcr_hz * 1.0e-3,
        fmt_eol(first_dcr_eol)
    );
    println!(
        "  EOL LCE_ratio < {:.2}   : {}",
        eol_min_lce_ratio,
        fmt_eol(first_lce_eol)
    );
    println!(
        "  EOL FWHM > {:.1}%        : {}",
        eol_max_res_pct,
        fmt_eol(first_res_eol)
    );
    println!(
        "  EOL CTR > {:.0} ps       : {}",
        eol_max_ctr_ps,
        fmt_eol(first_ctr_eol)
    );
    Ok(())
}
