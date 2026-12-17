//! E7 cross-module acceptance: NIEL scaling → damage model → annealing →
//! time profile, plus scintillator darkening & ageing,
//! plus a no-panic sweep over adversarial inputs.

use df_radiation::annealing::{anneal_fraction, damage_profile, IrradiationStep};
use df_radiation::damage::SipmDamageModel;
use df_radiation::niel::{NielFactors, ParticleKind};
use df_radiation::scintillator::{ageing_state, library, DoseStep, Scintillator};

#[test]
fn end_to_end_fluence_to_dcr_with_annealing() {
    let mut m = SipmDamageModel::new(1e-3, 293.0);
    m.dcr_hz_per_cm3_ref = 0.0;
    m.alpha_ref = 2e-9;
    m.niel = NielFactors {
        neutron_1mev: 1.0,
        proton: 0.5,
        gamma: 0.0,
        electron: 1.0,
    };

    // A proton fluence of 2e11 /cm^2 maps to 1e11 n_eq/cm^2.
    let phi = m.phi_eq(2e11, ParticleKind::Proton).unwrap();
    assert!((phi - 1e11).abs() < 1.0);

    // No annealing at T_ref: ΔI = α_ref·Φ·V_eff.
    let di = m.dark_current_increase_hz(phi, 293.0, 1.0).unwrap();
    assert!((di - 2e-9 * 1e11 * 1e-3).abs() < 1e-6);

    // Annealing reduces it proportionally.
    let a = anneal_fraction(1e6, 0.4, 300.0, 5e5).unwrap();
    let di_annealed = m.dark_current_increase_hz(phi, 293.0, a).unwrap();
    assert!((di_annealed - a * di).abs() < 1e-6);
    assert!(di_annealed < di);

    // Gamma produces no displacement damage by default.
    assert_eq!(m.phi_eq(1e12, ParticleKind::Gamma).unwrap(), 0.0);
}

#[test]
fn time_profile_matches_manual_dcr_prediction() {
    // Constant equivalent flux r for many multiples of τ at fixed T, then a
    // zero-flux annealing tail: the profile must relax toward 0 afterwards.
    let tau0 = 1e5;
    let ea = 0.6;
    let t = 293.0;
    let r = 1e8;
    let mut steps = Vec::new();
    for _ in 0..50 {
        steps.push(IrradiationStep {
            dt_s: 1e4,
            flux_eq_cm2_s: r,
            t_k: t,
        });
    }
    // 50 annealing-only steps at the same temperature
    for _ in 0..50 {
        steps.push(IrradiationStep {
            dt_s: 1e4,
            flux_eq_cm2_s: 0.0,
            t_k: t,
        });
    }
    let prof = damage_profile(&steps, tau0, ea).unwrap();
    assert_eq!(prof.len(), 100);
    let tau = df_radiation::annealing::annealing_tau_s(tau0, ea, t).unwrap();
    let steady = r * tau;
    // During irradiation the damage grows toward the steady state r·τ.
    assert!(prof[0] > 0.0 && prof[49] > prof[0]);
    assert!(prof[49] <= steady * 1.000_001);
    // Annealing tail decays monotonically toward zero.
    for w in prof[50..].windows(2) {
        assert!(w[1] <= w[0] + 1e-9);
    }
    assert!(prof[99] < prof[50]);
}

/// a hand-computable colour-centre + dual-exponential recovery check.
#[test]
fn scintillator_darkening_and_recovery_match_manual_prediction() {
    // Colour-centre model with one thermal (τ_th) and one optical (τ_opt)
    // recovery channel, equal weights, band centred on the emission peak.
    let mut s = Scintillator::new("TEST-CENTER", 420.0);
    s.absorption_coeff_0_per_cm = 0.002;
    s.sigma_peak_per_gy = 2e-5; // 1/cm per Gy at the peak
    s.band_width_nm = 60.0;
    s.ly_loss_coeff_per_gy = 1e-4;
    s.thermal_recovery_weight = 0.5;
    s.tau_thermal_s = 1000.0;
    s.tau_optical_s = 10_000.0;
    s.validate().unwrap();

    let d = 5000.0; // Gy

    // Induced absorption at the peak scales linearly with the effective dose.
    let dm_peak_0 = s.induced_absorption_per_cm(420.0, 0.0).unwrap();
    assert_eq!(dm_peak_0, 0.0);
    let dm_1gy = s.induced_absorption_per_cm(420.0, 1.0).unwrap();
    assert!((dm_1gy - 2e-5).abs() < 1e-18);
    let dm_d = s.induced_absorption_per_cm(420.0, d).unwrap();
    assert!((dm_d - 2e-5 * d).abs() < 1e-6);

    // Band shape: symmetric about the peak, max at the peak.
    let off = s.induced_absorption_per_cm(480.0, d).unwrap();
    let mirrored = s.induced_absorption_per_cm(360.0, d).unwrap();
    assert!((off - mirrored).abs() < 1e-12);
    assert!(dm_d > off && off > 0.0);

    // Dual-exponential recovery: R(t) = 0.5·exp(-t/τ_th) + 0.5·exp(-t/τ_opt).
    let t = 2000.0;
    let r_manual = 0.5 * (-t / 1000.0f64).exp() + 0.5 * (-t / 10_000.0f64).exp();
    let r_model = s.recovery_factor(t).unwrap();
    assert!((r_model - r_manual).abs() < 1e-12);
    assert!(r_model > 0.0 && r_model < 1.0);

    // Effective dose and LY follow from R.
    let d_eff = s.effective_dose_gy(d, t).unwrap();
    assert!((d_eff - d * r_manual).abs() < 1e-9);
    let ly_manual = (-1e-4 * d * r_manual).exp();
    assert!((s.ly_ratio(d, t).unwrap() - ly_manual).abs() < 1e-12);
    assert!(s.ly_ratio(d, t).unwrap() < 1.0);

    // Aged absorption length: 1/(μ0 + 1e-4·Δμ_peak).
    let medium = df_optics::common_media::lyso();
    let aged = s.aged_medium(&medium, d, t).unwrap();
    let mu_expected = 1.0 / medium.absorption_length_um + 1e-4 * 2e-5 * d_eff;
    assert!((1.0 / aged.absorption_length_um - mu_expected).abs() < 1e-12);
    assert!(aged.absorption_length_um < medium.absorption_length_um);
    assert!(
        aged.scintillation_yield_photons_per_me_v < medium.scintillation_yield_photons_per_me_v
    );

    // LOD-0 energy/timing resolution degrades monotonically when optical yield drops.
    let lod0 = s
        .lod0_resolution_impact(&medium, 2.0, d, t, 8.5, 220.0)
        .unwrap();
    assert!(lod0.aged_energy_res_fwhm_pct > 8.5);
    assert!(lod0.aged_time_res_ps > 220.0);

    // Dose-rate history: total dose is the exact sum of rate·dt.
    let steps = vec![
        DoseStep {
            dt_s: 100.0,
            dose_rate_gy_s: 10.0,
            t_k: 293.0,
        },
        DoseStep {
            dt_s: 50.0,
            dose_rate_gy_s: 0.0,
            t_k: 293.0,
        },
        DoseStep {
            dt_s: 200.0,
            dose_rate_gy_s: 5.0,
            t_k: 293.0,
        },
    ];
    let st = ageing_state(&steps).unwrap();
    assert!((st.dose_gy - 2000.0).abs() < 1e-9);
    assert!((st.elapsed_s - 350.0).abs() < 1e-9);
}

/// every library preset validates and behaves conservatively (no dose
/// response until calibrated, zero dose => pristine optics).
#[test]
fn library_presets_are_conservative_and_valid() {
    let presets = [
        library::lyso(),
        library::bgo(),
        library::pwo4(),
        library::csi_tl(),
        library::nai_tl(),
        library::ej_200(),
    ];
    for s in presets {
        s.validate().unwrap_or_else(|e| panic!("{}: {e}", s.name));
        assert_eq!(s.sigma_peak_per_gy, 0.0, "{}", s.name);
        assert_eq!(s.ly_loss_coeff_per_gy, 0.0, "{}", s.name);
        // zero dose => no induced absorption, LY ratio 1, aged medium == medium optics
        assert_eq!(
            s.induced_absorption_per_cm(s.peak_wavelength_nm, 0.0)
                .unwrap(),
            0.0
        );
        assert_eq!(s.ly_ratio(0.0, 0.0).unwrap(), 1.0);
        // Preset-specific base medium where df-optics common media provides one
        // (audit finding: a fixed LYSO base left NaI/CsI/EJ-200 unchecked).
        let medium = match s.name.as_str() {
            "LYSO:Ce" => df_optics::common_media::lyso(),
            "BGO" => df_optics::common_media::bgo(),
            "NaI(Tl)" => df_optics::common_media::nai_tl(),
            "EJ-200" => df_optics::common_media::ej_200(),
            // PbWO4 and CsI(Tl) have no common-media preset yet; any valid
            // medium exercises the aged-medium binding identically.
            _ => df_optics::common_media::lyso(),
        };
        // The placeholders carry no dose response, so zero dose must leave the
        // medium optics untouched in both absorption length and yield.
        let aged = s.aged_medium(&medium, 0.0, 0.0).unwrap();
        assert!((aged.absorption_length_um - medium.absorption_length_um).abs() < 1e-9);
        assert!(
            (aged.scintillation_yield_photons_per_me_v
                - medium.scintillation_yield_photons_per_me_v)
                .abs()
                < 1e-9
        );
    }
}

#[test]
fn no_panic_on_adversarial_inputs() {
    let mut m = SipmDamageModel::new(1e-3, 293.0);
    m.alpha_ref = 1e-8;
    m.pde_degradation_coeff = 1e-10;
    m.vbd_shift_mv_per_fluence = 0.5;
    m.dcr_hz_per_cm3_ref = 1e4;

    let weird_fluences = [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MAX, 1e300];
    let weird_temps = [0.0, -273.0, f64::NAN, f64::INFINITY, 1e300, 293.0];
    let weird_anneal = [-0.5, 0.0, 0.5, 1.0, 1.5, f64::NAN, f64::INFINITY];

    for &f in &weird_fluences {
        for &t in &weird_temps {
            for &a in &weird_anneal {
                // Must either Err or return a finite/non-NaN value — never panic.
                let _ = m.dark_current_increase_hz(f, t, a);
                let _ = m.total_dcr_hz(f, t, a);
                let _ = m.vbd_shift_mv(f);
                let _ = m.pde_ratio(f);
                let _ = m.dcr_temperature_multiplier(t);
            }
        }
    }

    for &tau0 in &[0.0, -1.0, f64::NAN, f64::INFINITY, 1e-300, 1e300] {
        for &ea in &[-1.0, 0.0, 0.5, f64::NAN, f64::MAX] {
            for &t in &weird_temps {
                let _ = df_radiation::annealing::annealing_tau_s(tau0, ea, t);
                let _ = anneal_fraction(tau0, ea, t, 1.0);
                let _ = damage_profile(
                    &[IrradiationStep {
                        dt_s: 1.0,
                        flux_eq_cm2_s: 1.0,
                        t_k: t,
                    }],
                    tau0,
                    ea,
                );
            }
        }
    }

    // scintillator model: sweep adversarial dose/time/wavelength inputs.
    // Contract (audit finding): every return is either `Err(String)` or a
    // finite f64 — NaN/inf must never propagate out of the model.
    let weird_doses = [-1.0, 0.0, f64::NAN, f64::INFINITY, f64::MAX, 1e300];
    let weird_times = [-1.0, 0.0, f64::NAN, f64::INFINITY, 1e300, 293.0];
    let weird_wavelengths = [-1.0, 0.0, f64::NAN, f64::INFINITY, 1e300, 420.0];
    let mut s = Scintillator::new("ADVERSARIAL", 420.0);
    s.sigma_peak_per_gy = 1e-4;
    s.band_width_nm = 80.0;
    s.ly_loss_coeff_per_gy = 1e-4;
    s.tau_thermal_s = 100.0;
    s.tau_optical_s = 1000.0;
    let medium = df_optics::common_media::lyso();
    for &d in &weird_doses {
        for &t in &weird_times {
            for &w in &weird_wavelengths {
                fn fin(r: Result<f64, String>) {
                    if let Ok(v) = r {
                        assert!(v.is_finite(), "non-finite value returned");
                    }
                }
                fin(s.induced_absorption_per_cm(w, d));
                fin(s.ly_ratio(d, t));
                fin(s.recovery_factor(t));
                fin(s.effective_dose_gy(d, t));
                fin(s.aged_absorption_coeff_at_peak_per_cm(d, t));
                if !t.is_finite() || t <= 0.0 {
                    assert!(s.thermally_activated_tau_s(t, 293.0, 0.5).is_err());
                } else {
                    fin(s.thermally_activated_tau_s(t, 293.0, 0.5));
                }
                // aged_medium: Ok must carry finite optics, Err must be a string.
                if let Ok(m) = s.aged_medium(&medium, d, t) {
                    assert!(
                        m.absorption_length_um.is_finite() && m.absorption_length_um > 0.0,
                        "aged absorption length non-finite for d={d}, t={t}"
                    );
                    assert!(
                        m.scintillation_yield_photons_per_me_v.is_finite()
                            && m.scintillation_yield_photons_per_me_v >= 0.0,
                        "aged yield non-finite for d={d}, t={t}"
                    );
                }
            }
        }
    }
    // A non-finite wavelength must Err (not silently yield 0/NaN) once the
    // band has positive width; likewise a NaN dose.
    assert!(s.induced_absorption_per_cm(f64::NAN, 1.0).is_err());
    assert!(s.induced_absorption_per_cm(f64::INFINITY, 1.0).is_err());
    assert!(s.induced_absorption_per_cm(420.0, f64::NAN).is_err());
    // Bad step history must Err, never panic.
    let good = DoseStep {
        dt_s: 1.0,
        dose_rate_gy_s: 1.0,
        t_k: 293.0,
    };
    assert!(ageing_state(&[DoseStep {
        dt_s: f64::NAN,
        ..good
    }])
    .is_err());
    assert!(ageing_state(&[DoseStep {
        dose_rate_gy_s: f64::INFINITY,
        ..good
    }])
    .is_err());
    assert!(ageing_state(&[DoseStep {
        t_k: f64::NAN,
        ..good
    }])
    .is_err());
}
