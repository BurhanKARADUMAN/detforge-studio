//! `df-server` Neutron & PSD API: request validation never panics, hostile
//! bodies receive structured 4xx errors, and all three modes (`psd_density`, `fom`,
//! `moderator_scan`) return deterministic, well-formed JSON responses.

use df_server::neutron_api::handle;

#[test]
fn hostile_bodies_are_rejected_without_panic() {
    for bad in [
        "",
        "{",
        "null",
        "[]",
        "123",
        "true",
        "\"str\"",
        r#"{"mode":"fom","neutron_values":"bad"}"#,
        r#"{"mode":"unknown"}"#,
        r#"{"mode":"psd_density","events":0}"#,
        r#"{"mode":"psd_density","events":999999}"#,
        r#"{"mode":"psd_density","noise_sigma":-0.1}"#,
        r#"{"mode":"psd_density","noise_sigma":1.5}"#,
        r#"{"mode":"psd_density","e_min_mev":0.0}"#,
        r#"{"mode":"psd_density","e_min_mev":3.0,"e_max_mev":2.0}"#,
        r#"{"mode":"psd_density","e_max_mev":5000.0}"#,
        r#"{"mode":"psd_density","e_bins":3}"#,
        r#"{"mode":"psd_density","e_bins":512}"#,
        r#"{"mode":"psd_density","ratio_bins":2}"#,
        r#"{"mode":"psd_density","ratio_bins":300}"#,
        r#"{"mode":"moderator_scan","material":"lead"}"#,
        r#"{"mode":"moderator_scan","material":"custom","sigma_s":0.0}"#,
        r#"{"mode":"moderator_scan","material":"custom","sigma_s":50.0}"#,
        r#"{"mode":"moderator_scan","material":"custom","sigma_a":-0.1}"#,
        r#"{"mode":"moderator_scan","d_min_cm":-1.0}"#,
        r#"{"mode":"moderator_scan","d_min_cm":10.0,"d_max_cm":10.0}"#,
        r#"{"mode":"moderator_scan","d_max_cm":1000000.0}"#,
        r#"{"mode":"moderator_scan","d_points":1}"#,
        r#"{"mode":"moderator_scan","d_points":500}"#,
        r#"{"mode":"moderator_scan","e0_mev":0.0}"#,
        r#"{"mode":"moderator_scan","e0_mev":500.0}"#,
    ] {
        let r = handle(bad);
        assert!(r.is_err(), "body {bad:?} must be rejected");
        let (code, msg) = r.unwrap_err();
        assert!((400..=499).contains(&code), "body {bad:?} -> code {code}");
        assert!(
            !msg.is_empty(),
            "body {bad:?} must include an error message"
        );
    }
}

#[test]
fn default_psd_density_returns_2d_histogram_and_is_deterministic() {
    let a = handle("{}").expect("default psd_density must succeed");
    let b = handle("{}").expect("second default psd_density must succeed");
    assert_eq!(a, b, "same seed must yield identical JSON");

    assert_eq!(a["mode"].as_str(), Some("psd_density"));
    let w = a["histogram"]["width"].as_u64().expect("width") as usize;
    let h = a["histogram"]["height"].as_u64().expect("height") as usize;
    assert_eq!(w, 48);
    assert_eq!(h, 48);
    assert_eq!(a["histogram"]["e_edges"].as_array().unwrap().len(), w + 1);
    assert_eq!(
        a["histogram"]["ratio_edges"].as_array().unwrap().len(),
        h + 1
    );

    let n_bins = a["histogram"]["neutron"].as_array().unwrap();
    let g_bins = a["histogram"]["gamma"].as_array().unwrap();
    assert_eq!(n_bins.len(), w * h);
    assert_eq!(g_bins.len(), w * h);

    let n_sum: u64 = n_bins.iter().map(|v| v.as_u64().unwrap()).sum();
    let g_sum: u64 = g_bins.iter().map(|v| v.as_u64().unwrap()).sum();
    assert_eq!(n_sum, 2_000, "all neutron events must land in the 2-D grid");
    assert_eq!(g_sum, 2_000, "all gamma events must land in the 2-D grid");

    let n_mean = a["classes"]["neutron"]["mean_ratio"].as_f64().unwrap();
    let g_mean = a["classes"]["gamma"]["mean_ratio"].as_f64().unwrap();
    assert!(
        n_mean > g_mean,
        "EJ-309 neutron mean tail ratio ({n_mean}) must exceed CLYC gamma ({g_mean})"
    );
    let fom = a["fom"].as_f64().expect("fom must be finite");
    assert!(
        fom > 1.0,
        "default EJ-309 vs CLYC FoM should exceed 1.0, got {fom}"
    );
}

#[test]
fn fom_mode_computes_exact_value_and_handles_sparse_inputs() {
    let body = r#"{
        "mode": "fom",
        "neutron_values": [0.40, 0.42, 0.44, 0.46, 0.48],
        "gamma_values": [0.10, 0.11, 0.12, 0.13, 0.14]
    }"#;
    let v = handle(body).expect("fom must succeed");
    assert_eq!(v["mode"].as_str(), Some("fom"));
    assert_eq!(v["note"].as_bool(), Some(false));
    assert_eq!(v["neutron"]["count"].as_u64(), Some(5));
    assert_eq!(v["gamma"]["count"].as_u64(), Some(5));

    let mu_n = v["neutron"]["mean"].as_f64().unwrap();
    let mu_g = v["gamma"]["mean"].as_f64().unwrap();
    let fwhm_n = v["neutron"]["fwhm"].as_f64().unwrap();
    let fwhm_g = v["gamma"]["fwhm"].as_f64().unwrap();
    let expected = (mu_n - mu_g).abs() / (fwhm_n + fwhm_g);
    let got = v["fom"].as_f64().unwrap();
    assert!((got - expected).abs() < 1e-12, "got {got} vs {expected}");

    let sparse = handle(r#"{"mode":"fom","neutron_values":[0.4],"gamma_values":[]}"#)
        .expect("sparse fom must not panic");
    assert!(sparse["fom"].is_null());
    assert_eq!(sparse["note"].as_bool(), Some(true));
}

#[test]
fn moderator_scan_runs_all_presets_and_custom_material() {
    for mat in ["hdpe", "su", "grafit"] {
        let body = format!(
            r#"{{"mode":"moderator_scan","material":"{mat}","d_min_cm":0.0,"d_max_cm":50.0,"d_points":11,"e0_mev":2.0,"seed":17}}"#
        );
        let v = handle(&body).unwrap_or_else(|(c, m)| panic!("{mat}: {c} {m}"));
        assert_eq!(v["mode"].as_str(), Some("moderator_scan"));
        assert_eq!(v["material"].as_str(), Some(mat));
        let rows = v["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 11);
        for w in rows.windows(2) {
            let f0 = w[0]["thermal_flux"].as_f64().unwrap();
            let f1 = w[1]["thermal_flux"].as_f64().unwrap();
            assert!(
                f1 <= f0 + 1e-15,
                "{mat}: thermal flux must be non-increasing"
            );
            let a0 = w[0]["fermi_age_cm2"].as_f64().unwrap();
            let a1 = w[1]["fermi_age_cm2"].as_f64().unwrap();
            assert!(a1 >= a0 - 1e-15, "{mat}: fermi age must be non-decreasing");
        }
    }

    let custom = handle(
        r#"{"mode":"moderator_scan","material":"custom","sigma_s":0.1,"sigma_a":0.01,"d_min_cm":0.0,"d_max_cm":20.0,"d_points":6,"e0_mev":2.0,"seed":99}"#,
    )
    .expect("custom moderator scan must succeed");
    let rows = custom["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    let last = rows.last().unwrap();
    let mc = last["mc_mean_energy_mev"].as_f64().unwrap();
    let ana = last["analytic_mean_energy_mev"].as_f64().unwrap();
    assert!(
        mc > 0.0 && mc < 2.0,
        "mc mean {mc} must slow down from 2.0 MeV"
    );
    assert!(
        (mc - ana).abs() / ana < 0.35,
        "mc ({mc}) should track analytic ({ana}) at sigma_s*d = 2"
    );
}
