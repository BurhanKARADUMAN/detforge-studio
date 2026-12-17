//! `df-server` radiation & ageing API tests: hostile inputs never panic,
//! defaults run the 5-year LYSO+SiPM profile cleanly, annealing reduces effective
//! damage, and EOL threshold alerts trigger accurately.

use df_server::radiation_api::handle;

#[test]
fn hostile_bodies_are_rejected_without_panic() {
    for bad in [
        "",
        "{",
        "null",
        "[]",
        "123",
        "true",
        "\"hello\"",
        r#"{"steps":[[]]}"#,
        r#"{"eol":[]}"#,
        r#"{"scintillator":"diamond"}"#,
        r#"{"particle":"muon"}"#,
        r#"{"steps":[]}"#,
        r#"{"steps":[{"duration_days":0.0,"flux_cm2_s":0.0,"dose_rate_gy_s":0.0,"t_k":293.0}]}"#,
        r#"{"steps":[{"duration_days":-10.0,"flux_cm2_s":10.0,"dose_rate_gy_s":0.0,"t_k":293.0}]}"#,
        r#"{"steps":[{"duration_days":10.0,"flux_cm2_s":-1.0,"dose_rate_gy_s":0.0,"t_k":293.0}]}"#,
        r#"{"steps":[{"duration_days":10.0,"flux_cm2_s":1.0,"dose_rate_gy_s":-1.0,"t_k":293.0}]}"#,
        r#"{"steps":[{"duration_days":10.0,"flux_cm2_s":1.0,"dose_rate_gy_s":0.0,"t_k":5.0}]}"#,
        r#"{"substeps_per_step":0}"#,
        r#"{"substeps_per_step":999}"#,
        r#"{"v_eff_cm3":0.0}"#,
        r#"{"sigma_peak_per_gy":1e-4,"band_width_nm":0.0}"#,
        r#"{"pristine_lce":1.5}"#,
        r#"{"eol":{"min_lce_ratio":1.2}}"#,
    ] {
        let r = handle(bad);
        assert!(r.is_err(), "body {bad:?} must be rejected");
        let (code, msg) = r.unwrap_err();
        assert!((400..=499).contains(&code), "body {bad:?} -> code {code}");
        assert!(!msg.is_empty());
    }
}

#[test]
fn default_5yr_lyso_sipm_runs_and_returns_aligned_series() {
    let v = handle("{}").expect("default request succeeds");
    assert_eq!(v["scintillator_id"], "lyso");
    assert_eq!(v["particle"], "neutron1mev");

    let s = &v["series"];
    let n = s["t_days"].as_array().expect("t_days").len();
    // 10 default steps * 6 substeps + t=0 pristine point = 61
    assert_eq!(n, 61);
    for key in [
        "t_years",
        "dcr_hz",
        "lce",
        "lce_ratio",
        "ly_ratio",
        "transmission_ratio",
        "pde_ratio",
        "energy_res_fwhm_pct",
        "ctr_ps",
        "delta_mu_per_cm",
        "vbd_shift_mv",
    ] {
        let arr = s[key].as_array().expect(key);
        assert_eq!(arr.len(), n, "series {key} length mismatch");
        assert!(
            arr.iter().all(|x| x.as_f64().is_some_and(f64::is_finite)),
            "series {key} has non-finite entry"
        );
    }

    let sum = &v["summary"];
    assert!((sum["total_years"].as_f64().unwrap() - 5.0).abs() < 1e-3);
    assert!(sum["final_dcr_hz"].as_f64().unwrap() > sum["pristine_dcr_hz"].as_f64().unwrap());
    assert!(sum["final_lce"].as_f64().unwrap() < sum["pristine_lce"].as_f64().unwrap());
    assert!(
        sum["final_energy_res_fwhm_pct"].as_f64().unwrap()
            > sum["pristine_energy_res_fwhm_pct"].as_f64().unwrap()
    );
    assert!(sum["final_ctr_ps"].as_f64().unwrap() > sum["pristine_ctr_ps"].as_f64().unwrap());
}

#[test]
fn warm_annealing_recovers_dcr_and_lce() {
    let body = r#"{
        "steps": [
            {"duration_days": 365.0, "flux_cm2_s": 100.0, "dose_rate_gy_s": 2e-4, "t_k": 293.0},
            {"duration_days": 60.0,  "flux_cm2_s": 0.0,   "dose_rate_gy_s": 0.0,  "t_k": 373.0}
        ],
        "substeps_per_step": 4
    }"#;
    let v = handle(body).expect("annealing scenario succeeds");
    let dcr = v["series"]["dcr_hz"].as_array().unwrap();
    let lce = v["series"]["lce_ratio"].as_array().unwrap();
    // Index 4 = end of 365d irradiation; index 8 = end of 60d 100 °C annealing
    let dcr_peak = dcr[4].as_f64().unwrap();
    let dcr_after = dcr[8].as_f64().unwrap();
    let lce_low = lce[4].as_f64().unwrap();
    let lce_after = lce[8].as_f64().unwrap();
    assert!(
        dcr_after < dcr_peak,
        "warm annealing must reduce DCR ({dcr_after} vs {dcr_peak})"
    );
    assert!(
        lce_after > lce_low,
        "warm annealing must partially recover LCE ({lce_after} vs {lce_low})"
    );
}

#[test]
fn eol_threshold_warning_reports_earliest_breach() {
    // Tight DCR threshold -> must trigger EOL early on "dcr"
    let tight = handle(
        r#"{
            "steps": [{"duration_days": 1825.0, "flux_cm2_s": 100.0, "dose_rate_gy_s": 1e-4, "t_k": 293.0}],
            "substeps_per_step": 20,
            "annealing_tau_ref_s": 0.0,
            "tau_thermal_s": 0.0,
            "tau_optical_s": 0.0,
            "eol": {"max_dcr_hz": 200000.0, "min_lce_ratio": 0.10, "max_energy_res_fwhm_pct": 50.0, "max_ctr_ps": 900.0}
        }"#,
    )
    .expect("tight eol runs");
    assert_eq!(tight["eol"]["exceeded"], true);
    assert_eq!(tight["eol"]["first_breach_metric"], "dcr");
    assert!(tight["eol"]["first_breach_days"].as_f64().unwrap() > 0.0);

    // Relaxed thresholds -> no EOL breach
    let loose = handle(
        r#"{
            "steps": [{"duration_days": 30.0, "flux_cm2_s": 10.0, "dose_rate_gy_s": 1e-6, "t_k": 293.0}],
            "substeps_per_step": 4,
            "eol": {"max_dcr_hz": 1e9, "min_lce_ratio": 0.1, "max_energy_res_fwhm_pct": 50.0, "max_ctr_ps": 1000.0}
        }"#,
    )
    .expect("loose eol runs");
    assert_eq!(loose["eol"]["exceeded"], false);
    assert!(loose["eol"]["first_breach_days"].is_null());
}

#[test]
fn all_scintillator_and_particle_presets_succeed() {
    for sc in ["lyso", "bgo", "pwo4", "csi_tl", "nai_tl", "ej_200"] {
        for p in ["neutron1mev", "proton", "gamma", "electron"] {
            let body = format!(
                r#"{{"scintillator":"{sc}","particle":"{p}","steps":[{{"duration_days":30.0,"flux_cm2_s":50.0,"dose_rate_gy_s":1e-5,"t_k":293.0}}],"substeps_per_step":2}}"#
            );
            let v = handle(&body).unwrap_or_else(|e| panic!("{sc}/{p} failed: {e:?}"));
            assert_eq!(v["scintillator_id"], sc);
            assert_eq!(v["particle"], p);
        }
    }
}
