//! `df-server` Advanced Spectroscopy & N42.42 API: hostile bodies
//! never panic and return structured 4xx errors; `analyze`, `n42_import`,
//! `n42_export`, and `currie_mda` modes are deterministic and consistent with
//! `df-spectro`.

use df_server::spectro_api::handle;
use df_server::workbench_route;
use serde_json::{json, Value};
use std::path::PathBuf;

#[test]
fn hostile_bodies_are_rejected_without_panic() {
    let huge_counts = format!(
        r#"{{"mode":"analyze","counts":[{}]}}"#,
        vec!["1"; 5_000].join(",")
    );
    let neg_counts = r#"{"mode":"analyze","counts":[-1,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63]}"#;
    let hostile_xml = r#"{"mode":"n42_import","xml":"<N42_42_Spectra source=\"x\"><IsotopeIdentification name=\"</IsotopeIdentification>\" posterior=\"1\" matched_lines=\"0\" missed_strong=\"0\">"}"#;
    let nan_xml = r#"{"mode":"n42_import","xml":"<N42_42_Spectra source=\"x\"><IsotopeIdentification name=\"Cs-137\" posterior=\"NaN\" matched_lines=\"1\" missed_strong=\"0\"></IsotopeIdentification></N42_42_Spectra>"}"#;

    for bad in [
        "",
        "{",
        "null",
        "[]",
        "123",
        "true",
        "\"str\"",
        r#"{"mode":"unknown"}"#,
        r#"{"mode":"analyze","n_channels":16}"#,
        r#"{"mode":"analyze","n_channels":10000}"#,
        r#"{"mode":"analyze","isotopes":["Fake-999"]}"#,
        r#"{"mode":"analyze","kev_per_channel":0.0}"#,
        r#"{"mode":"analyze","kev_per_channel":-1.0}"#,
        r#"{"mode":"analyze","fwhm_a":0.0,"fwhm_b":0.0}"#,
        r#"{"mode":"analyze","total_peak_counts":-5.0}"#,
        r#"{"mode":"analyze","compton_counts":999999999.0}"#,
        r#"{"mode":"analyze","sg_half":1}"#,
        r#"{"mode":"analyze","sg_half":200}"#,
        r#"{"mode":"analyze","min_separation":0}"#,
        r#"{"mode":"analyze","energy_tol_kev":0.0}"#,
        r#"{"mode":"analyze","missed_penalty":-1.0}"#,
        r#"{"mode":"analyze","false_alarm_threshold":0.0}"#,
        r#"{"mode":"analyze","efficiency":0.0}"#,
        r#"{"mode":"analyze","efficiency":1.5}"#,
        r#"{"mode":"analyze","live_time_s":0.0}"#,
        r#"{"mode":"analyze","detector_area_cm2":-10.0}"#,
        huge_counts.as_str(),
        neg_counts,
        r#"{"mode":"n42_import","xml":""}"#,
        r#"{"mode":"n42_import","xml":"not xml at all"}"#,
        hostile_xml,
        nan_xml,
        r#"{"mode":"n42_export"}"#,
        r#"{"mode":"n42_export","document":{"source":"x","identifications":[{"name":"","posterior":0.5,"matched_lines":1,"missed_strong":0}]}}"#,
        r#"{"mode":"n42_export","document":{"source":"x","identifications":[{"name":"Cs-137","posterior":2.0,"matched_lines":1,"missed_strong":0}]}}"#,
        r#"{"mode":"currie_mda","efficiency":0.0}"#,
        r#"{"mode":"currie_mda","roi_background_counts":-5.0}"#,
        r#"{"mode":"currie_mda","paired_blank_counts":-1.0}"#,
        r#"{"mode":"currie_mda","isotopes":["NoSuch-1"]}"#,
    ] {
        let r = handle(bad);
        assert!(r.is_err(), "body {bad:?} must be rejected");
        let (code, msg) = r.unwrap_err();
        assert!((400..=499).contains(&code), "body {bad:?} -> code {code}");
        assert!(!msg.is_empty(), "body {bad:?} must carry an error message");
    }
}

#[test]
fn default_analyze_identifies_cs137_co60_and_is_deterministic() {
    let a = handle("{}").expect("default analyze must succeed");
    let b = handle("{}").expect("second default analyze must succeed");
    assert_eq!(a, b, "same seed must yield identical JSON");

    assert_eq!(a["mode"].as_str(), Some("analyze"));
    assert_eq!(a["n_channels"].as_u64(), Some(2048));
    assert_eq!(a["energies_kev"].as_array().unwrap().len(), 2048);
    assert_eq!(a["counts"].as_array().unwrap().len(), 2048);
    assert_eq!(a["smoothed"].as_array().unwrap().len(), 2048);

    let peaks = a["peaks"].as_array().unwrap();
    for target in [661.657_f64, 1173.228, 1332.492] {
        assert!(
            peaks
                .iter()
                .any(|p| (p["energy_kev"].as_f64().unwrap() - target).abs() <= 4.0),
            "missing expected peak near {target} keV in {peaks:?}"
        );
    }

    let idents = a["identifications"].as_array().unwrap();
    assert_eq!(idents.len(), 11);
    let top2: Vec<&str> = idents
        .iter()
        .take(2)
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert!(
        top2.contains(&"Cs-137") && top2.contains(&"Co-60"),
        "expected Cs-137 and Co-60 in top 2, got {top2:?}"
    );
    let post_sum: f64 = idents
        .iter()
        .map(|i| i["posterior"].as_f64().unwrap())
        .sum();
    assert!((post_sum - 1.0).abs() < 1e-9, "posteriors must sum to 1");

    let mda_rows = a["currie_mda"].as_array().unwrap();
    assert_eq!(mda_rows.len(), 11);
    for row in mda_rows {
        let lc = row["lc_counts"].as_f64().unwrap();
        let ld = row["ld_counts"].as_f64().unwrap();
        let mda = row["mda_bq"].as_f64().unwrap();
        assert!(lc >= 0.0 && ld > lc && mda > 0.0);
    }

    assert!(a["ambient_dose"]["total_h10_svh"].as_f64().unwrap() > 0.0);
    let xml = a["n4242_xml"].as_str().unwrap();
    assert!(xml.contains("<N42_42_Spectra"));
    assert!(xml.contains("Cs-137"));
}

#[test]
fn pure_cs137_and_flat_background_false_alarm_work() {
    let cs = handle(
        r#"{"mode":"analyze","isotopes":["Cs-137"],"total_peak_counts":150000,"background_counts":5000,"compton_counts":0,"seed":7}"#,
    )
    .expect("pure Cs-137");
    assert_eq!(cs["identifications"][0]["name"].as_str(), Some("Cs-137"));
    assert!(cs["identifications"][0]["posterior"].as_f64().unwrap() > 0.5);
    assert_eq!(cs["false_alarm"].as_bool(), Some(false));

    let flat = vec![5.0_f64; 256];
    let bg = handle(
        &json!({
            "mode": "analyze",
            "counts": flat,
            "sg_half": 5,
            "min_separation": 10,
            "min_prominence": 20.0
        })
        .to_string(),
    )
    .expect("flat background");
    assert!(bg["peaks"].as_array().unwrap().is_empty());
    assert_eq!(bg["false_alarm"].as_bool(), Some(true));

    let bg_synth = handle(
        r#"{"mode":"analyze","isotopes":[],"total_peak_counts":100000,"background_counts":4000,"compton_counts":5000,"seed":9}"#,
    )
    .expect("empty isotopes synthetic background");
    assert!(bg_synth["peaks"].as_array().unwrap().is_empty());
    assert_eq!(bg_synth["false_alarm"].as_bool(), Some(true));
}

#[test]
fn n42_export_and_import_roundtrip_with_escaping() {
    let doc = json!({
        "source": "Lab & HPGe <Det-1> \"run\" 'a'",
        "identifications": [
            {
                "name": "Cs-137",
                "posterior": 0.94,
                "matched_lines": 1,
                "missed_strong": 0,
                "lines": [
                    { "energy_kev": 661.657, "area": 12345.0, "intensity": 0.851 }
                ]
            }
        ],
        "h10_svh": 2.5e-6,
        "mda_bq": 3.25
    });
    let exp = handle(&json!({ "mode": "n42_export", "document": doc }).to_string())
        .expect("n42_export ok");
    assert_eq!(exp["roundtrip_ok"].as_bool(), Some(true));
    let xml = exp["xml"].as_str().unwrap();
    assert!(xml.contains("&amp;") && xml.contains("&lt;Det-1&gt;"));

    let imp =
        handle(&json!({ "mode": "n42_import", "xml": xml }).to_string()).expect("n42_import ok");
    assert_eq!(imp["roundtrip_ok"].as_bool(), Some(true));
    assert_eq!(
        imp["document"]["source"].as_str(),
        Some("Lab & HPGe <Det-1> \"run\" 'a'")
    );
    assert_eq!(imp["document"]["identifications"][0]["name"], "Cs-137");
    assert!((imp["document"]["h10_svh"].as_f64().unwrap() - 2.5e-6).abs() < 1e-18);
    assert!((imp["document"]["mda_bq"].as_f64().unwrap() - 3.25).abs() < 1e-12);
}

#[test]
fn currie_mda_single_and_paired_blank_match_formula() {
    let single = handle(
        r#"{"mode":"currie_mda","isotopes":["Cs-137"],"efficiency":0.02,"live_time_s":1000,"roi_background_counts":100}"#,
    )
    .expect("single mda");
    let row = &single["rows"][0];
    let lc = row["lc_counts"].as_f64().unwrap();
    let ld = row["ld_counts"].as_f64().unwrap();
    let mda = row["mda_bq"].as_f64().unwrap();
    assert!((lc - 23.3).abs() < 1e-12);
    assert!((ld - (2.71 + 46.5)).abs() < 1e-12);
    assert!((mda - ld / (0.02 * 0.851 * 1000.0)).abs() < 1e-9);

    let paired = handle(
        r#"{"mode":"currie_mda","isotopes":["Cs-137"],"efficiency":0.02,"live_time_s":1000,"roi_background_counts":50,"paired_blank_counts":50}"#,
    )
    .expect("paired mda");
    assert_eq!(paired["paired"].as_bool(), Some(true));
    let ld_p = paired["rows"][0]["ld_counts"].as_f64().unwrap();
    assert!(
        (ld_p - ld).abs() < 1e-12,
        "B1+B2=100 must equal single B=100"
    );
}

#[test]
fn workbench_route_serves_post_api_spectro() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let resp = workbench_route("POST", "/api/spectro", b"{}", &root)
        .expect("POST /api/spectro must match");
    assert_eq!(resp.code, 200);
    let v: Value = serde_json::from_slice(&resp.body).expect("valid JSON");
    assert_eq!(v["mode"].as_str(), Some("analyze"));

    let bad = workbench_route("POST", "/api/spectro", b"{not json", &root)
        .expect("POST /api/spectro bad json");
    assert_eq!(bad.code, 400);
}
