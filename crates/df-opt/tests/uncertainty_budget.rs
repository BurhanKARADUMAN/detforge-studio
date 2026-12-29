//! Analitik ve fiziksel doğrulama testleri: belirsizlik bütçesi çekirdeği (UQ.1).
//!
//! - `y = a * x + b` tek değişkenli doğrusal model için kapalı-form varyans
//!   (`a^2 * Var(x) + sigma_stat^2`) — Normal ve Düzgün (Uniform) dağılımlar.
//! - İki değişkenli toplam `y = x1 + x2` ve ağırlıklı toplam `y = c1*x1 + c2*x2`
//!   için kapalı-form varyans (`c1^2*Var(x1) + c2^2*Var(x2) + sigma_stat^2`) ve
//!   Sobol sıralaması (en çok katkı yapandan aza).
//! - Girdi belirsizliği kaynak etiketleri (`veri sayfası`, `kullanıcı`,
//!   `varsayım`) ve kaynaksız girdilerin otomatik `"varsayım"` etiketlenmesi.
//! - Dedektör sonuçları: enerji FWHM, LCE, CTR, verim (istatistik + girdi
//!   parametresi ayrışımı).
//! - Uç durumlar ve geçersiz girdi reddi (panik yok).

use df_opt::acquisition::norm_cdf;
use df_opt::{
    closed_form_linear_budget, compute_uncertainty_budget, norm_inv_cdf, InputDistribution,
    InputParameter, ObservableKind, Sampling, StatisticalUncertainty, UncertaintyBudgetConfig,
    UncertaintySource,
};

fn assert_rel_close(got: f64, expected: f64, rel_tol: f64, label: &str) {
    let denom = expected.abs().max(1e-12);
    let rel = (got - expected).abs() / denom;
    assert!(
        rel <= rel_tol,
        "{label}: expected {expected:.6}, got {got:.6} (rel_err {rel:.5} > {rel_tol})"
    );
}

fn assert_abs_close(got: f64, expected: f64, abs_tol: f64, label: &str) {
    let diff = (got - expected).abs();
    assert!(
        diff <= abs_tol,
        "{label}: expected {expected:.6}, got {got:.6} (abs_err {diff:.6} > {abs_tol})"
    );
}

#[test]
fn norm_inv_cdf_inverts_standard_normal_cdf() {
    for p in [
        1e-5,
        1e-3,
        0.025,
        0.16,
        0.25,
        0.5,
        0.75,
        0.84,
        0.975,
        0.999,
        1.0 - 1e-5,
    ] {
        let z = norm_inv_cdf(p);
        let back = norm_cdf(z);
        assert_abs_close(back, p, 2e-6, &format!("norm_cdf(norm_inv_cdf({p}))"));
    }
    assert_abs_close(norm_inv_cdf(0.5), 0.0, 1e-12, "median");
    assert_abs_close(norm_inv_cdf(0.975), 1.959_963_985, 1e-6, "z975");
    assert_abs_close(norm_inv_cdf(0.025), -1.959_963_985, 1e-6, "z025");
}

#[test]
fn analytic_y_eq_ax_plus_b_closed_form_variance_normal_and_uniform() {
    // 1. Normal girdi: y = a * x + b, a = 3.5, b = -12.0, x ~ N(10.0, 2.0^2)
    // Kapalı-form: E[y] = 23.0, Var_param = a^2 * sigma_x^2 = 49.0.
    // İstatistiksel bileşen: sigma_stat = 4.0 -> Var_stat = 16.0.
    // Toplam varyans = 49.0 + 16.0 = 65.0, sigma_total = sqrt(65.0).
    let a = 3.5_f64;
    let b = -12.0_f64;
    let params_norm = [InputParameter::normal("x", 10.0, 2.0)
        .with_unit("mm")
        .with_source(UncertaintySource::Datasheet)];
    let stat = StatisticalUncertainty::with_note(4.0, "Counting statistics");
    let exact = closed_form_linear_budget(b, &[a], &params_norm, &stat).unwrap();
    assert_abs_close(exact.mean, 23.0, 1e-12, "exact mean");
    assert_abs_close(exact.parameter_variance, 49.0, 1e-12, "exact param var");
    assert_abs_close(exact.statistical_variance, 16.0, 1e-12, "exact stat var");
    assert_abs_close(exact.total_variance, 65.0, 1e-12, "exact total var");

    let cfg = UncertaintyBudgetConfig {
        n_samples: 8192,
        seed: 42,
        sampling: Sampling::Sobol,
        rho: 0.0,
    };
    let budget = compute_uncertainty_budget(
        ObservableKind::Custom("y=ax+b".into()),
        Some("mm"),
        &params_norm,
        stat,
        cfg,
        |x| a * x[0] + b,
    )
    .unwrap();

    assert_abs_close(budget.nominal, exact.mean, 1e-12, "nominal");
    assert_rel_close(budget.mean, exact.mean, 0.005, "mean (normal)");
    assert_rel_close(
        budget.parameter_variance,
        exact.parameter_variance,
        0.015,
        "param variance (normal)",
    );
    assert_abs_close(
        budget.statistical.variance,
        exact.statistical_variance,
        1e-12,
        "stat variance",
    );
    assert_rel_close(
        budget.total_variance,
        exact.total_variance,
        0.015,
        "total variance (normal)",
    );
    assert_rel_close(
        budget.total_sigma,
        exact.total_sigma,
        0.01,
        "total sigma (normal)",
    );
    assert_abs_close(
        budget.statistical.share_of_total_pct + budget.parameter_share_of_total_pct,
        100.0,
        1e-9,
        "total share sum",
    );
    assert_eq!(budget.parameters.len(), 1);
    assert_eq!(budget.parameters[0].rank, 1);
    assert_abs_close(budget.parameters[0].sobol_total, 1.0, 1e-9, "S_T0");
    assert_abs_close(budget.parameters[0].sobol_first, 1.0, 1e-9, "S_10");
    assert_eq!(budget.dominant_contributor, "x");

    // 2. Düzgün (Uniform) girdi: x ~ U[10 - 3, 10 + 3], Var(x) = 3^2 / 3 = 3.0.
    // y = a * x + b, sigma_stat = 0 -> Var_total = a^2 * 3.0 = 36.75.
    let params_unif = [InputParameter::uniform("x", 10.0, 3.0)];
    let exact_u =
        closed_form_linear_budget(b, &[a], &params_unif, &StatisticalUncertainty::none()).unwrap();
    assert_abs_close(
        exact_u.parameter_variance,
        36.75,
        1e-12,
        "exact uniform var",
    );

    let budget_u = compute_uncertainty_budget(
        ObservableKind::Custom("y=ax+b_uniform".into()),
        None,
        &params_unif,
        StatisticalUncertainty::none(),
        cfg,
        |x| a * x[0] + b,
    )
    .unwrap();
    assert_rel_close(
        budget_u.total_variance,
        exact_u.total_variance,
        0.005,
        "total variance (uniform)",
    );
    assert_abs_close(budget_u.statistical.variance, 0.0, 1e-15, "zero stat var");
    assert_abs_close(
        budget_u.parameters[0].share_of_total_pct,
        100.0,
        1e-9,
        "share 100%",
    );
}

#[test]
fn analytic_two_variable_sum_closed_form_variance_and_sobol_ranking() {
    // (a) Saf iki değişkenli toplam: y = x1 + x2
    // x1 ~ N(5.0, 1.0^2) -> Var = 1.0
    // x2 ~ N(8.0, 3.0^2) -> Var = 9.0
    // Kapalı-form: Var(y) = 1.0 + 9.0 = 10.0; S_T(x2) = 0.9, S_T(x1) = 0.1.
    // x2 en büyük katkı yapan olduğu için sıralamada rank 1 olmalı.
    let params = [
        InputParameter::normal("x1", 5.0, 1.0).with_source(UncertaintySource::Datasheet),
        InputParameter::normal("x2", 8.0, 3.0).with_source(UncertaintySource::User),
    ];
    let stat = StatisticalUncertainty::none();
    let exact = closed_form_linear_budget(0.0, &[1.0, 1.0], &params, &stat).unwrap();
    assert_abs_close(exact.mean, 13.0, 1e-12, "sum mean");
    assert_abs_close(exact.total_variance, 10.0, 1e-12, "sum var");
    assert_abs_close(exact.sobol_indices[0], 0.1, 1e-12, "exact S(x1)");
    assert_abs_close(exact.sobol_indices[1], 0.9, 1e-12, "exact S(x2)");

    let cfg = UncertaintyBudgetConfig {
        n_samples: 8192,
        seed: 7,
        sampling: Sampling::Sobol,
        rho: 0.0,
    };
    let budget = compute_uncertainty_budget(
        ObservableKind::Custom("x1+x2".into()),
        None,
        &params,
        stat,
        cfg,
        |x| x[0] + x[1],
    )
    .unwrap();

    assert_rel_close(budget.mean, 13.0, 0.005, "sum mean");
    assert_rel_close(budget.total_variance, 10.0, 0.015, "sum variance");
    assert_rel_close(budget.total_sigma, 10.0_f64.sqrt(), 0.01, "sum sigma");
    assert_eq!(budget.parameters[0].name, "x2");
    assert_eq!(budget.parameters[0].rank, 1);
    assert_eq!(budget.parameters[1].name, "x1");
    assert_eq!(budget.parameters[1].rank, 2);
    assert_abs_close(budget.parameters[0].sobol_total, 0.9, 0.015, "S_T(x2)");
    assert_abs_close(budget.parameters[1].sobol_total, 0.1, 0.015, "S_T(x1)");
    assert_abs_close(budget.parameters[0].sobol_first, 0.9, 0.015, "S_1(x2)");
    assert_abs_close(budget.parameters[1].sobol_first, 0.1, 0.015, "S_1(x1)");
    assert_abs_close(
        budget.parameters[0].share_of_total_pct + budget.parameters[1].share_of_total_pct,
        100.0,
        1e-9,
        "parameter share sum",
    );

    // (b) Karma dağılımlı ağırlıklı toplam + istatistik:
    // y = 2.0 * u1 + 0.5 * t2 + 10.0
    // u1 ~ Uniform(4.0, hw=3.0) -> Var = 3.0 -> 2^2 * 3 = 12.0
    // t2 ~ Triangular(6.0, hw=6.0) -> Var = 6.0 -> 0.5^2 * 6 = 1.5
    // sigma_stat = 2.5 -> Var_stat = 6.25
    // Var_param = 13.5, Var_total = 19.75
    let mixed = [
        InputParameter::uniform("u1", 4.0, 3.0),
        InputParameter::triangular("t2", 6.0, 6.0),
    ];
    let stat_m = StatisticalUncertainty::new(2.5);
    let exact_m = closed_form_linear_budget(10.0, &[2.0, 0.5], &mixed, &stat_m).unwrap();
    assert_abs_close(exact_m.parameter_variance, 13.5, 1e-12, "mixed param var");
    assert_abs_close(exact_m.total_variance, 19.75, 1e-12, "mixed total var");

    let budget_m = compute_uncertainty_budget(
        ObservableKind::Custom("2*u1+0.5*t2+10".into()),
        None,
        &mixed,
        stat_m,
        cfg,
        |x| 2.0 * x[0] + 0.5 * x[1] + 10.0,
    )
    .unwrap();
    assert_rel_close(
        budget_m.parameter_variance,
        exact_m.parameter_variance,
        0.015,
        "mixed param var",
    );
    assert_rel_close(
        budget_m.total_variance,
        exact_m.total_variance,
        0.015,
        "mixed total var",
    );
    assert_eq!(budget_m.parameters[0].name, "u1");
    assert_eq!(budget_m.parameters[1].name, "t2");
    assert_abs_close(
        budget_m.parameters[0].sobol_total,
        12.0 / 13.5,
        0.015,
        "S_T(u1)",
    );
    assert_abs_close(
        budget_m.parameters[1].sobol_total,
        1.5 / 13.5,
        0.015,
        "S_T(t2)",
    );
    assert_abs_close(
        budget_m.statistical.share_of_total_pct
            + budget_m
                .parameters
                .iter()
                .map(|p| p.share_of_total_pct)
                .sum::<f64>(),
        100.0,
        1e-9,
        "stat + params share sum",
    );
}

#[test]
fn nonlinear_interaction_tracks_sobol_first_and_total_and_ranks_correctly() {
    // f(x) = x0 * x1 + 0.1 * x2, x_i ~ U[0, 1] (nominal=0.5, hw=0.5).
    // x0 ve x1 hem ana etki hem güçlü etkileşim taşır; x2 en düşük katkılıdır.
    let params = [
        InputParameter::uniform("x0", 0.5, 0.5),
        InputParameter::uniform("x1", 0.5, 0.5),
        InputParameter::uniform("x2", 0.5, 0.5),
    ];
    let cfg = UncertaintyBudgetConfig {
        n_samples: 4096,
        seed: 99,
        sampling: Sampling::Sobol,
        rho: 0.0,
    };
    let budget = compute_uncertainty_budget(
        ObservableKind::Custom("interaction".into()),
        None,
        &params,
        StatisticalUncertainty::none(),
        cfg,
        |x| x[0] * x[1] + 0.1 * x[2],
    )
    .unwrap();

    // Etkileşim nedeniyle sum(S_Ti) > 1.0 olmalı ve x2 son sırada yer almalı.
    assert!(
        budget.sobol_total_sum > 1.1,
        "expected sobol_total_sum > 1.1 for multiplicative interaction, got {}",
        budget.sobol_total_sum
    );
    assert_eq!(
        budget
            .warnings
            .iter()
            .filter(|w| w.contains("heuristic allocation") && w.contains("not an exact variance"))
            .count(),
        1,
        "{:?}",
        budget.warnings
    );
    assert_eq!(budget.parameters[2].name, "x2");
    assert_eq!(budget.parameters[2].rank, 3);
    assert!(budget.parameters[0].sobol_total > budget.parameters[0].sobol_first);
    assert!(budget.parameters[1].sobol_total > budget.parameters[1].sobol_first);
    assert_abs_close(
        budget
            .parameters
            .iter()
            .map(|p| p.share_of_parameter_pct)
            .sum::<f64>(),
        100.0,
        1e-9,
        "normalized parameter shares sum to 100%",
    );
}

#[test]
fn source_provenance_labels_and_missing_source_defaults_to_varsayim() {
    let params = [
        InputParameter::normal("gain", 1.7e6, 1.7e5)
            .with_source(UncertaintySource::Datasheet)
            .with_source_note("Hamamatsu datasheet rev 2024"),
        InputParameter::normal("noise_mv", 0.5, 0.05)
            .with_source(UncertaintySource::User)
            .with_source_note("Oscilloscope baseline RMS"),
        InputParameter::normal("enf", 1.18, 0.04).with_source(UncertaintySource::Assumption),
        // Kaynağı belirtilmemiş (source: None) -> otomatik "varsayım" olarak etiketlenmeli.
        InputParameter::normal("lce_factor", 0.65, 0.08),
    ];
    let budget = compute_uncertainty_budget(
        ObservableKind::Lce,
        Some("%"),
        &params,
        StatisticalUncertainty::new(0.2),
        UncertaintyBudgetConfig {
            n_samples: 1024,
            seed: 5,
            sampling: Sampling::Lhs,
            rho: 0.0,
        },
        |x| 100.0 * x[3] * (x[0] / 1.7e6).powf(0.05) / (x[2] / 1.18).powf(0.1) - 0.1 * x[1],
    )
    .unwrap();

    assert_eq!(budget.assumption_count, 2);
    assert_eq!(budget.unspecified_source_count, 1);

    let find = |name: &str| {
        budget
            .parameters
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("missing param {name}"))
    };
    let gain = find("gain");
    assert_eq!(gain.source, UncertaintySource::Datasheet);
    assert_eq!(gain.source_label_tr, "veri sayfası");
    assert_eq!(gain.source_label_en, "datasheet");
    assert!(!gain.source_was_assumed);
    assert_eq!(
        gain.source_note.as_deref(),
        Some("Hamamatsu datasheet rev 2024")
    );

    let noise = find("noise_mv");
    assert_eq!(noise.source, UncertaintySource::User);
    assert_eq!(noise.source_label_tr, "kullanıcı");
    assert_eq!(noise.source_label_en, "user");
    assert!(!noise.source_was_assumed);

    let enf = find("enf");
    assert_eq!(enf.source, UncertaintySource::Assumption);
    assert_eq!(enf.source_label_tr, "varsayım");
    assert_eq!(enf.source_label_en, "assumption");
    assert!(!enf.source_was_assumed);

    let lce = find("lce_factor");
    assert_eq!(lce.source, UncertaintySource::Assumption);
    assert_eq!(lce.source_label_tr, "varsayım");
    assert_eq!(lce.source_label_en, "assumption");
    assert!(lce.source_was_assumed);

    // UncertaintySource::parse: None ve boş metin -> Assumption ("varsayım").
    assert_eq!(
        UncertaintySource::parse(None).unwrap(),
        UncertaintySource::Assumption
    );
    assert_eq!(
        UncertaintySource::parse(Some("")).unwrap(),
        UncertaintySource::Assumption
    );
    assert_eq!(
        UncertaintySource::parse(Some("   ")).unwrap(),
        UncertaintySource::Assumption
    );
    assert_eq!(
        UncertaintySource::parse(Some("veri sayfası")).unwrap(),
        UncertaintySource::Datasheet
    );
    assert_eq!(
        UncertaintySource::parse(Some("kullanıcı")).unwrap(),
        UncertaintySource::User
    );
    assert_eq!(
        UncertaintySource::parse(Some("varsayım")).unwrap(),
        UncertaintySource::Assumption
    );
    assert!(UncertaintySource::parse(Some("bilinmeyen_kaynak")).is_err());
}

#[test]
fn detector_observables_fwhm_lce_ctr_and_efficiency_budgets() {
    let cfg = UncertaintyBudgetConfig {
        n_samples: 2048,
        seed: 2026,
        sampling: Sampling::Sobol,
        rho: 0.0,
    };

    // 1. Enerji FWHM (%): R = sqrt(R_stat(N_pe)^2 + R_enf^2 + R_elec^2 + R_intr^2)
    let fwhm_params = [
        InputParameter::normal("light_yield", 32_000.0, 2_500.0)
            .with_unit("ph/MeV")
            .with_source(UncertaintySource::Datasheet),
        InputParameter::normal("pde", 0.45, 0.03)
            .with_unit("1")
            .with_source(UncertaintySource::Datasheet),
        InputParameter::normal("lce", 0.60, 0.09).with_unit("1"), // kaynaksız -> varsayım
        InputParameter::normal("r_intrinsic_pct", 3.5, 0.2)
            .with_unit("%")
            .with_source(UncertaintySource::User),
    ];
    let fwhm_stat = StatisticalUncertainty::from_fwhm_counts(8.0, 5_000).unwrap();
    let fwhm_budget = compute_uncertainty_budget(
        ObservableKind::EnergyFwhm,
        None,
        &fwhm_params,
        fwhm_stat,
        cfg,
        |x| {
            let n_pe = (x[0] * 0.511 * x[1] * x[2]).max(10.0);
            let r_stat = 235.482_004_5 / n_pe.sqrt();
            let r_enf = 235.482_004_5 * (0.18 / n_pe).sqrt();
            (r_stat * r_stat + r_enf * r_enf + x[3] * x[3]).sqrt()
        },
    )
    .unwrap();
    assert_eq!(fwhm_budget.observable, ObservableKind::EnergyFwhm);
    assert_eq!(fwhm_budget.unit, "%");
    assert_eq!(fwhm_budget.parameters[0].name, "lce");
    assert_eq!(fwhm_budget.parameters[0].source_label_tr, "varsayım");
    assert!(fwhm_budget.parameters[0].source_was_assumed);
    assert!(fwhm_budget.total_sigma > fwhm_budget.statistical.sigma);
    assert!(fwhm_budget.ci.lower95 < fwhm_budget.ci.lower68);
    assert!(fwhm_budget.ci.upper68 < fwhm_budget.ci.upper95);

    // 2. LCE (%): coupling * reflectivity * exp(-L / lambda) * 100
    let lce_params = [
        InputParameter::uniform("reflectivity", 0.94, 0.03)
            .with_source(UncertaintySource::Datasheet),
        InputParameter::normal("coupling", 0.88, 0.05).with_source(UncertaintySource::Assumption),
        InputParameter::normal("atten_length_mm", 400.0, 20.0),
    ];
    let lce_stat = StatisticalUncertainty::from_binomial_trials(0.75, 50_000, 100.0).unwrap();
    let lce_budget =
        compute_uncertainty_budget(ObservableKind::Lce, None, &lce_params, lce_stat, cfg, |x| {
            100.0 * x[0] * x[1] * (-20.0 / x[2].max(1.0)).exp()
        })
        .unwrap();
    assert_eq!(lce_budget.observable, ObservableKind::Lce);
    assert_eq!(lce_budget.parameters[0].name, "coupling");
    assert!(lce_budget.parameters[0].sobol_total > lce_budget.parameters[2].sobol_total);

    // 3. CTR (ps): 2.35482 * sqrt(2 * (tau_r * tau_d / N_pe + sptr^2 / N_pe + elec^2))
    let ctr_params = [
        InputParameter::normal("n_pe", 1500.0, 150.0).with_source(UncertaintySource::User),
        InputParameter::normal("tau_decay_ns", 40.0, 2.0).with_source(UncertaintySource::Datasheet),
        InputParameter::normal("sptr_ps", 90.0, 15.0).with_source(UncertaintySource::Datasheet),
        InputParameter::normal("elec_jitter_ps", 35.0, 10.0),
    ];
    let ctr_stat = StatisticalUncertainty::from_fwhm_counts(180.0, 2_000).unwrap();
    let ctr_budget =
        compute_uncertainty_budget(ObservableKind::Ctr, None, &ctr_params, ctr_stat, cfg, |x| {
            let n_pe = x[0].max(10.0);
            let sigma_phot_ps = 1000.0 * (0.07 * x[1].max(0.1) / n_pe).sqrt();
            let sigma_sptr_ps = x[2].max(0.0) / n_pe.sqrt();
            let sigma_elec_ps = x[3].max(0.0);
            2.354_820_045
                * (2.0
                    * (sigma_phot_ps * sigma_phot_ps
                        + sigma_sptr_ps * sigma_sptr_ps
                        + sigma_elec_ps * sigma_elec_ps))
                    .sqrt()
        })
        .unwrap();
    assert_eq!(ctr_budget.observable, ObservableKind::Ctr);
    assert_eq!(ctr_budget.unit, "ps");
    assert_eq!(ctr_budget.parameters[0].name, "elec_jitter_ps");
    assert_eq!(ctr_budget.parameters[0].source_label_tr, "varsayım");

    // 4. Verim / Efficiency (%): geom * (1 - exp(-mu * L)) * 100
    let eff_params = [
        InputParameter::normal("geom_eff", 0.25, 0.02).with_source(UncertaintySource::User),
        InputParameter::normal("mu_per_cm", 0.87, 0.015).with_source(UncertaintySource::Datasheet),
        InputParameter::uniform("thickness_cm", 2.0, 0.02)
            .with_source(UncertaintySource::Datasheet),
    ];
    let eff_stat = StatisticalUncertainty::from_binomial_trials(0.20, 10_000, 100.0).unwrap();
    let eff_budget = compute_uncertainty_budget(
        ObservableKind::Efficiency,
        None,
        &eff_params,
        eff_stat,
        cfg,
        |x| 100.0 * x[0] * (1.0 - (-x[1] * x[2]).exp()),
    )
    .unwrap();
    assert_eq!(eff_budget.observable, ObservableKind::Efficiency);
    assert_eq!(eff_budget.observable.label_tr(), "verim");
    assert_eq!(eff_budget.parameters[0].name, "geom_eff");
    assert_abs_close(
        eff_budget.statistical.share_of_total_pct
            + eff_budget
                .parameters
                .iter()
                .map(|p| p.share_of_total_pct)
                .sum::<f64>(),
        100.0,
        1e-9,
        "efficiency share sum",
    );
}

#[test]
fn edge_cases_empty_params_zero_sigma_and_invalid_inputs() {
    // 1. Girdi parametresi yok, yalnız istatistik var -> %100 istatistik.
    let stat_only = compute_uncertainty_budget(
        ObservableKind::Efficiency,
        None,
        &[],
        StatisticalUncertainty::new(1.25),
        UncertaintyBudgetConfig::default(),
        |_| 42.0,
    )
    .unwrap();
    assert_abs_close(stat_only.total_sigma, 1.25, 1e-12, "stat-only sigma");
    assert_abs_close(
        stat_only.statistical.share_of_total_pct,
        100.0,
        1e-12,
        "stat-only share",
    );
    assert_eq!(stat_only.dominant_contributor, "istatistik");
    assert!(stat_only.parameters.is_empty());

    // 2. Tüm belirsizlikler sıfır -> NaN olmadan sıfır bütçe.
    let zero = compute_uncertainty_budget(
        ObservableKind::Lce,
        None,
        &[InputParameter::normal("x", 1.0, 0.0)],
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig {
            n_samples: 16,
            ..Default::default()
        },
        |x| 10.0 * x[0],
    )
    .unwrap();
    assert_eq!(zero.total_sigma, 0.0);
    assert_eq!(zero.total_variance, 0.0);
    assert_eq!(zero.parameters[0].sobol_total, 0.0);
    assert!(zero.parameters[0].share_of_total_pct.is_finite());

    // 3. Geçersiz girdiler panik yerine Err(OptError) döner.
    let ok_p = [InputParameter::normal("x", 1.0, 0.1)];
    assert!(compute_uncertainty_budget(
        ObservableKind::Lce,
        None,
        &ok_p,
        StatisticalUncertainty::new(-1.0),
        UncertaintyBudgetConfig::default(),
        |x| x[0],
    )
    .is_err());
    assert!(compute_uncertainty_budget(
        ObservableKind::Lce,
        None,
        &ok_p,
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig {
            n_samples: 1,
            ..Default::default()
        },
        |x| x[0],
    )
    .is_err());
    assert!(compute_uncertainty_budget(
        ObservableKind::Lce,
        None,
        &[
            InputParameter::normal("dup", 1.0, 0.1),
            InputParameter::normal("dup", 2.0, 0.1),
        ],
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig::default(),
        |x| x[0] + x[1],
    )
    .is_err());
    assert!(compute_uncertainty_budget(
        ObservableKind::Lce,
        None,
        &[InputParameter {
            name: "bad".into(),
            unit: String::new(),
            nominal: 1.0,
            distribution: InputDistribution::Normal { sigma: -0.5 },
            source: None,
            source_note: None,
        }],
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig::default(),
        |x| x[0],
    )
    .is_err());
    assert!(compute_uncertainty_budget(
        ObservableKind::Lce,
        None,
        &ok_p,
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig::default(),
        |_| f64::NAN,
    )
    .is_err());
}

#[test]
fn ishigami_homma_budget_matches_analytic_sobol_and_converges() {
    // Canonical Ishigami–Homma (1990): f(x) = sin(x1) + 7*sin^2(x2) + 0.1*x3^4*sin(x1)
    // x_i ~ Uniform[-pi, pi] (nominal = 0, half_width = pi).
    let pi = std::f64::consts::PI;
    let a = 7.0_f64;
    let b = 0.1_f64;
    let v1 = 0.5 * (1.0 + b * pi.powi(4) / 5.0).powi(2);
    let v2 = a * a / 8.0;
    let v13 = 0.5 * b * b * pi.powi(8) * (1.0 / 9.0 - 1.0 / 25.0);
    let exact_var = v1 + v2 + v13;
    let exact_s1 = [v1 / exact_var, v2 / exact_var, 0.0];
    let exact_st = [(v1 + v13) / exact_var, v2 / exact_var, v13 / exact_var];

    let params = [
        InputParameter::uniform("x1", 0.0, pi),
        InputParameter::uniform("x2", 0.0, pi),
        InputParameter::uniform("x3", 0.0, pi),
    ];
    let model = |x: &[f64]| x[0].sin() + a * x[1].sin().powi(2) + b * x[2].powi(4) * x[0].sin();

    let mut errs = Vec::new();
    for n in [256usize, 1024, 4096, 16_384] {
        let budget = compute_uncertainty_budget(
            ObservableKind::Custom("ishigami_homma".into()),
            None,
            &params,
            StatisticalUncertainty::none(),
            UncertaintyBudgetConfig {
                n_samples: n,
                seed: 17,
                sampling: Sampling::Sobol,
                rho: 0.0,
            },
            model,
        )
        .unwrap();
        // Ishigami etkileşimlidir: tek uyarı, paylaştırmanın sezgisel olduğunu belirtmelidir.
        assert_eq!(budget.warnings.len(), 1, "{:?}", budget.warnings);
        assert!(budget.warnings[0].contains("heuristic allocation"));

        let mut max_err = 0.0_f64;
        for p in &budget.parameters {
            let i = p.input_index;
            max_err = max_err
                .max((p.sobol_first - exact_s1[i]).abs())
                .max((p.sobol_total - exact_st[i]).abs());
        }
        errs.push((n, max_err));

        if n == 16_384 {
            assert_abs_close(budget.mean, 3.5, 0.05, "ishigami mean");
            assert_rel_close(budget.total_variance, exact_var, 0.015, "ishigami variance");
            assert_eq!(budget.parameters[0].name, "x1");
            assert_eq!(budget.parameters[1].name, "x2");
            assert_eq!(budget.parameters[2].name, "x3");
            for p in &budget.parameters {
                let i = p.input_index;
                assert_abs_close(
                    p.sobol_first,
                    exact_s1[i],
                    0.015,
                    &format!("S_1({})", p.name),
                );
                assert_abs_close(
                    p.sobol_total,
                    exact_st[i],
                    0.015,
                    &format!("S_T({})", p.name),
                );
            }
        }
    }

    assert!(
        errs[3].1 < errs[0].1 && errs[2].1 < errs[0].1,
        "expected Sobol budget error to shrink as N increases: {errs:?}"
    );
    assert!(
        errs[3].1 < 0.015,
        "expected N=16384 max Sobol error < 0.015, got {errs:?}"
    );
}

#[test]
fn nonlinear_x1sq_x2_budget_matches_exact_sobol() {
    // f(x1, x2) = x1^2 * x2 on [-1, 1]^2:
    // Exact V = 1/15, S_1 = [0, 5/9], S_T = [4/9, 1.0].
    let params = [
        InputParameter::uniform("x1", 0.0, 1.0),
        InputParameter::uniform("x2", 0.0, 1.0),
    ];
    let budget = compute_uncertainty_budget(
        ObservableKind::Custom("x1sq_x2".into()),
        None,
        &params,
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig {
            n_samples: 8_192,
            seed: 13,
            sampling: Sampling::Sobol,
            rho: 0.0,
        },
        |x| x[0] * x[0] * x[1],
    )
    .unwrap();

    assert_rel_close(budget.total_variance, 1.0 / 15.0, 0.015, "x1^2*x2 var");
    assert_eq!(budget.parameters[0].name, "x2");
    assert_eq!(budget.parameters[1].name, "x1");
    assert_abs_close(
        budget.parameters[0].sobol_first,
        5.0 / 9.0,
        0.015,
        "S_1(x2)",
    );
    assert_abs_close(budget.parameters[0].sobol_total, 1.0, 0.015, "S_T(x2)");
    assert_abs_close(budget.parameters[1].sobol_first, 0.0, 0.015, "S_1(x1)");
    assert_abs_close(
        budget.parameters[1].sobol_total,
        4.0 / 9.0,
        0.015,
        "S_T(x1)",
    );
}

#[test]
fn correlated_gaussian_copula_preserves_marginal_variances_and_warns() {
    let rho = 0.65_f64;
    let cfg = UncertaintyBudgetConfig {
        n_samples: 16_384,
        seed: 2026,
        sampling: Sampling::Sobol,
        rho,
    };

    // 1. Each marginal distribution (Normal, Uniform, Triangular) preserves its exact variance
    //    even under strong correlation rho = 0.65.
    let mixed = [
        InputParameter::normal("n0", 10.0, 2.5),
        InputParameter::uniform("u1", 5.0, 3.0),
        InputParameter::triangular("t2", -4.0, 6.0),
    ];
    for (idx, expected_var) in [(0usize, 6.25_f64), (1, 3.0), (2, 6.0)] {
        let b = compute_uncertainty_budget(
            ObservableKind::Custom(format!("marginal_{idx}")),
            None,
            &mixed,
            StatisticalUncertainty::none(),
            cfg,
            |x| x[idx],
        )
        .unwrap();
        assert_rel_close(
            b.parameter_variance,
            expected_var,
            0.04,
            &format!("correlated marginal variance [{idx}]"),
        );
        assert!(
            b.warnings
                .iter()
                .any(|w| w.contains("Correlated inputs") && w.contains("Sobol")),
            "expected correlated Sobol caveat warning, got {:?}",
            b.warnings
        );
    }

    // 2. Correlated normal linear sum: y = 2*x1 + 3*x2, x1 ~ N(5, 1.5), x2 ~ N(-2, 2.0)
    //    Exact Var(y) = 4*1.5^2 + 9*2^2 + 2*2*3*rho*1.5*2 = 9 + 36 + 36*0.65 = 68.4.
    let normals = [
        InputParameter::normal("x1", 5.0, 1.5),
        InputParameter::normal("x2", -2.0, 2.0),
    ];
    let exact_corr_var = 4.0 * 2.25 + 9.0 * 4.0 + 2.0 * 2.0 * 3.0 * rho * 1.5 * 2.0;
    let b_sum = compute_uncertainty_budget(
        ObservableKind::Custom("corr_sum".into()),
        None,
        &normals,
        StatisticalUncertainty::none(),
        cfg,
        |x| 2.0 * x[0] + 3.0 * x[1],
    )
    .unwrap();
    assert_rel_close(
        b_sum.parameter_variance,
        exact_corr_var,
        0.04,
        "correlated linear sum variance",
    );
    assert!(b_sum
        .warnings
        .iter()
        .any(|w| w.contains("Correlated inputs") && w.contains("Sobol")));
}

#[test]
fn sobol_non_power_of_two_warns_while_power_of_two_and_other_samplers_stay_clean() {
    let params = [
        InputParameter::normal("x1", 1.0, 0.2),
        InputParameter::normal("x2", 2.0, 0.5),
    ];
    let non_pow2 = compute_uncertainty_budget(
        ObservableKind::Custom("sum".into()),
        None,
        &params,
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig {
            n_samples: 1000,
            seed: 9,
            sampling: Sampling::Sobol,
            rho: 0.0,
        },
        |x| x[0] + x[1],
    )
    .unwrap();
    assert_eq!(non_pow2.warnings.len(), 1);
    assert!(
        non_pow2.warnings[0].contains("power-of-two")
            && non_pow2.warnings[0].contains("512")
            && non_pow2.warnings[0].contains("1024"),
        "unexpected warning: {:?}",
        non_pow2.warnings
    );

    let pow2 = compute_uncertainty_budget(
        ObservableKind::Custom("sum".into()),
        None,
        &params,
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig {
            n_samples: 1024,
            seed: 9,
            sampling: Sampling::Sobol,
            rho: 0.0,
        },
        |x| x[0] + x[1],
    )
    .unwrap();
    assert!(
        pow2.warnings.is_empty(),
        "unexpected warnings: {:?}",
        pow2.warnings
    );

    for sampling in [Sampling::Lhs, Sampling::Mcm] {
        let other = compute_uncertainty_budget(
            ObservableKind::Custom("sum".into()),
            None,
            &params,
            StatisticalUncertainty::none(),
            UncertaintyBudgetConfig {
                n_samples: 1000,
                seed: 9,
                sampling,
                rho: 0.0,
            },
            |x| x[0] + x[1],
        )
        .unwrap();
        assert!(
            other.warnings.is_empty(),
            "unexpected warnings for {sampling:?}: {:?}",
            other.warnings
        );
    }
}

#[test]
fn additive_model_has_no_heuristic_allocation_warning() {
    let params = vec![
        InputParameter::normal("a", 1.0, 0.1),
        InputParameter::normal("b", 2.0, 0.2),
    ];
    let b = compute_uncertainty_budget(
        ObservableKind::Custom("additive".into()),
        None,
        &params,
        StatisticalUncertainty::none(),
        UncertaintyBudgetConfig {
            n_samples: 1024,
            seed: 5,
            sampling: Sampling::Sobol,
            rho: 0.0,
        },
        |x| x[0] + x[1],
    )
    .unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
}
