//! End-to-end HTTP API & physics regression suite for DetForge Studio (workspace version).

use df_server::workbench_route;
use serde_json::{json, Value};
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn call_json(method: &str, path: &str, body: Value) -> (u16, Value) {
    let raw = if method == "GET" {
        Vec::new()
    } else {
        serde_json::to_vec(&body).unwrap()
    };
    let resp = workbench_route(method, path, &raw, &workspace_root())
        .unwrap_or_else(|| panic!("Route {method} {path} returned None"));
    let parsed: Value = serde_json::from_slice(&resp.body).unwrap_or_else(|e| {
        panic!(
            "Invalid JSON from {method} {path} (code {}): {e}\n{}",
            resp.code,
            String::from_utf8_lossy(&resp.body)
        )
    });
    (resp.code, parsed)
}

#[test]
fn api_metadata_static_ui_and_v1_0_0_versioning() {
    assert_eq!(env!("CARGO_PKG_VERSION"), "1.0.0");

    let (code_state, state) = call_json("GET", "/api/state", json!({}));
    assert_eq!(code_state, 200);
    assert!(
        state.to_string().contains(env!("CARGO_PKG_VERSION")),
        "/api/state must expose workspace version"
    );

    let (code_eng, eng) = call_json("GET", "/api/engines", json!({}));
    assert_eq!(code_eng, 200);
    assert!(eng.is_object());

    let (code_ds, ds) = call_json("GET", "/api/calib-datasets", json!({}));
    assert_eq!(code_ds, 200);
    assert!(!ds.to_string().is_empty());

    let (code_ev, ev) = call_json("GET", "/api/ev-benchmarks", json!({}));
    assert_eq!(code_ev, 200);
    assert!(ev.is_object() || ev.is_array());

    // Static UI serves the workspace version HTML and blocks directory traversal
    let root = workspace_root();
    let idx = workbench_route("GET", "/", &[], &root).unwrap();
    assert_eq!(idx.code, 200);
    assert!(String::from_utf8_lossy(&idx.body).contains(concat!("v", env!("CARGO_PKG_VERSION"))));

    let app_js = workbench_route("GET", "/app.js", &[], &root).unwrap();
    assert_eq!(app_js.code, 200);
    assert!(app_js.content_type.contains("javascript"));

    let traversal = workbench_route("GET", "/../Cargo.toml", &[], &root).unwrap();
    assert_ne!(traversal.code, 200);
}

#[test]
fn api_coincidence_pet_tof_and_muon_hodoscope_regression() {
    let (code_pet, pet) = call_json(
        "POST",
        "/api/coinc",
        json!({
            "mode": "pet-511",
            "events": 3000,
            "source_offset_mm": 30.0,
            "discriminator": "cfd"
        }),
    );
    assert_eq!(code_pet, 200);
    assert!(pet["true_coincidences"].as_u64().unwrap() > 50);
    let mean_dt = pet["tof_fit"]["mean_dt_ns"].as_f64().unwrap();
    let expected_dt = -2.0 * 30.0 / 299.792_458;
    assert!(
        (mean_dt - expected_dt).abs() < 0.08,
        "PET TOF centroid mismatch: got {mean_dt:.4} ns, expected {expected_dt:.4} ns"
    );

    let (code_mu, mu) = call_json(
        "POST",
        "/api/coinc",
        json!({
            "mode": "muon-hodoscope",
            "events": 2000,
            "discriminator": "cfd"
        }),
    );
    assert_eq!(code_mu, 200);
    assert!(mu["true_coincidences"].as_u64().unwrap() > 10);
}

#[test]
fn api_lab_calibration_hv_plateau_threshold_and_pmt_fit_regression() {
    let hv_csv = "\
# HV_V, rate_hz, err_hz
650, 3.0, 1.0
700, 12.0, 2.0
750, 145.0, 8.0
800, 690.0, 15.0
850, 992.0, 18.0
900, 1008.0, 18.0
950, 1022.0, 18.0
1000, 1038.0, 18.0
1050, 1054.0, 18.0
1100, 1071.0, 18.0
1150, 1090.0, 19.0
1200, 1490.0, 25.0
1250, 2750.0, 40.0
1300, 5400.0, 70.0
";
    let (code_hv, hv) = call_json(
        "POST",
        "/api/calib-lab-scan",
        json!({ "mode": "hv-plateau", "csv_text": hv_csv, "points": [] }),
    );
    assert_eq!(code_hv, 200);
    assert_eq!(hv["evidence_class"], "EC");
    let v_op = hv["recommended_hv_v"].as_f64().unwrap();
    let slope = hv["plateau_slope_pct_per_100v"].as_f64().unwrap();
    assert!((920.0..=1080.0).contains(&v_op), "v_op={v_op}");
    assert!((1.0..=6.0).contains(&slope), "slope={slope}");

    let mut th_pts = Vec::new();
    for k in 0..30 {
        let v = 10.0 + (k as f64) * 10.0;
        let r = 4000.0 * (-v / 14.0).exp() + 1200.0 / (1.0 + ((v - 180.0) / 14.0).exp());
        th_pts.push(json!({ "x": v, "rate_hz": r }));
    }
    let (code_th, th) = call_json(
        "POST",
        "/api/calib-lab-scan",
        json!({ "mode": "threshold-scan", "points": th_pts }),
    );
    assert_eq!(code_th, 200);
    assert_eq!(th["evidence_class"], "EC");
    let pk = th["signal_peak_mv"].as_f64().unwrap();
    assert!((165.0..=195.0).contains(&pk), "signal_peak_mv={pk}");

    // Parametric PMT HV gain power-law fit via /api/calib-fit
    let (code_fit, fit) = call_json(
        "POST",
        "/api/calib-fit",
        json!({
            "mode": "pmt-hv",
            "extra_param": 1000.0,
            "points": [
                [800.0, 0.400],
                [900.0, 0.937],
                [1000.0, 2.000],
                [1100.0, 3.972],
                [1200.0, 7.434]
            ]
        }),
    );
    assert_eq!(code_fit, 200);
    assert!(fit["r_squared"].as_f64().unwrap() > 0.999);
}

#[test]
fn api_v1_1_spectroscopy_analyze_calibration_bg_and_currie_mda() {
    // Synthetic linear spectrum (E = 2.0 * V_mV) with a photopeak centered at 330.83 mV (661.66 keV)
    let n_bins = 200;
    let x_mv: Vec<f64> = (0..n_bins).map(|i| 5.0 + (i as f64) * 4.0).collect();
    let mut bg_counts = vec![20.0_f64; n_bins];
    let mut counts = vec![0.0_f64; n_bins];
    for i in 0..n_bins {
        let e = 2.0 * x_mv[i];
        let peak = 1800.0 * (-0.5 * ((e - 661.66) / 14.0).powi(2)).exp();
        let continuum = 35.0;
        counts[i] = bg_counts[i] + continuum + peak;
        bg_counts[i] = 20.0;
    }

    let (code, rep) = call_json(
        "POST",
        "/api/spectroscopy-analyze",
        json!({
            "x_mv": x_mv,
            "counts": counts,
            "bg_counts": bg_counts,
            "bg_alpha": 1.0,
            "calibration_peaks": [
                { "x_mv": 29.77, "energy_kev": 59.54, "label": "Am-241" },
                { "x_mv": 330.83, "energy_kev": 661.66, "label": "Cs-137" },
                { "x_mv": 666.25, "energy_kev": 1332.50, "label": "Co-60" }
            ],
            "roi": {
                "roi_low": 620.0,
                "roi_high": 705.0,
                "roi_in_kev": true,
                "sideband_bins": 4,
                "efficiency": 0.10,
                "live_time_s": 600.0,
                "gamma_yield": 0.851
            }
        }),
    );
    assert_eq!(code, 200);
    assert!(rep["background"]["total_net_counts"].as_f64().unwrap() > 1000.0);
    let cal = &rep["calibration"];
    assert!(cal["r_squared"].as_f64().unwrap() > 0.9999);
    assert!((cal["a1_kev_per_mv"].as_f64().unwrap() - 2.0).abs() < 1e-3);
    let roi = &rep["roi_mda"];
    assert!(roi["net_area"].as_f64().unwrap() > 4000.0);
    let lc = roi["critical_limit_lc"].as_f64().unwrap();
    let ld = roi["detection_limit_ld"].as_f64().unwrap();
    assert!(
        lc > 0.0 && ld > lc,
        "Currie limits must satisfy L_D > L_C > 0 (lc={lc}, ld={ld})"
    );
    assert!(roi["mda_bq"].as_f64().unwrap() > 0.0);
}

#[test]
fn api_v1_1_muon_tomography_and_hardware_readout_chain() {
    let (code_pb, pb) = call_json(
        "POST",
        "/api/coinc",
        json!({
            "mode": "muon-tomography",
            "events": 5000,
            "target_material": "Pb",
            "target_thick_mm": 50.0,
            "muon_momentum_mev_c": 3000.0,
            "pulse_stretch_ns": 30.0,
            "mcu_capture_latency_us": 5.0
        }),
    );
    assert_eq!(code_pb, 200);
    let (code_al, al) = call_json(
        "POST",
        "/api/coinc",
        json!({
            "mode": "muon-tomography",
            "events": 5000,
            "target_material": "Al",
            "target_thick_mm": 50.0,
            "muon_momentum_mev_c": 3000.0,
            "pulse_stretch_ns": 30.0,
            "mcu_capture_latency_us": 5.0
        }),
    );
    assert_eq!(code_al, 200);

    let rms_pb = pb["tomography"]["measured_rms_theta_x_mrad"]
        .as_f64()
        .unwrap();
    let rms_al = al["tomography"]["measured_rms_theta_x_mrad"]
        .as_f64()
        .unwrap();
    assert!(
        rms_pb > rms_al * 2.0,
        "Pb Highland RMS ({rms_pb}) must strongly exceed Al ({rms_al})"
    );
    let z_poca = pb["tomography"]["reconstructed_target_z_mm"]
        .as_f64()
        .unwrap();
    assert!(
        z_poca.abs() < 30.0,
        "PoCA target Z should be near 0 mm, got {z_poca}"
    );

    let hw = &pb["hardware_readout"];
    assert!((hw["pulse_stretch_ns"].as_f64().unwrap() - 30.0).abs() < 1e-6);
    assert!(hw["effective_resolving_window_ns"].as_f64().unwrap() > 20.0);
    assert!(
        hw["mcu_captured_rate_hz"].as_f64().unwrap()
            <= hw["and_gate_rate_hz"].as_f64().unwrap() + 1e-9
    );
}

#[test]
fn api_v1_2_voxel_poca_embedded_high_z_reconstruction() {
    let (code, rep) = call_json(
        "POST",
        "/api/coinc",
        json!({
            "mode": "muon-tomography",
            "events": 9000,
            "target_material": "Concrete",
            "target_thick_mm": 100.0,
            "embedded_material": "Pb",
            "embedded_center_mm": [20.0, 0.0, 10.0],
            "embedded_size_mm": [60.0, 60.0, 60.0],
            "voxel_dims": [16, 16, 12]
        }),
    );
    assert_eq!(code, 200);
    let vox = &rep["tomography"]["voxel_poca"];
    assert_eq!(vox["nx"].as_u64().unwrap(), 16);
    assert_eq!(vox["nz"].as_u64().unwrap(), 12);
    assert!(vox["contrast_ratio"].as_f64().unwrap() > 2.0);
    assert!(vox["cnr"].as_f64().unwrap() > 1.0);
    assert_eq!(
        vox["lambda_mrad2_cm"].as_array().unwrap().len(),
        16 * 16 * 12
    );
}

#[test]
fn api_v1_2_live_stm32_daq_ingest() {
    let (code, rep) = call_json(
        "POST",
        "/api/hardware-live",
        json!({
            "stream_text": "0.0,150,145,3.2,800\n0.5,420,410,4.8,850\n1.0,460,455,5.0,900\n1.5,470,465,5.1,950\n",
            "coincidence_window_ns": 20.0,
            "label": "STM32 Live E2E"
        }),
    );
    assert_eq!(code, 200);
    assert_eq!(rep["packets_parsed"].as_u64().unwrap(), 4);
    assert!(rep["mean_coinc_hz"].as_f64().unwrap() > 4.0);
    assert!(rep["hv_plateau_csv"]
        .as_str()
        .unwrap()
        .contains("900.0,460.00"));
}

#[test]
fn api_ml5_local_assistant_ask_and_guided_start_smoke() {
    // 1. Known manual question returns grounded documentation sources (works even if Ollama is off)
    let (code_known, known) = call_json(
        "POST",
        "/api/assistant-ask",
        json!({
            "query": "SiPM saturation diagnostics bias_mismatch",
            "lang": "tr",
            "ollama_url": "http://127.0.0.1:9",
            "timeout_ms": 300
        }),
    );
    assert_eq!(code_known, 200, "{known}");
    assert_eq!(known["not_in_docs"].as_bool(), Some(false));
    assert!(!known["sources"].as_array().unwrap().is_empty());

    // 2. Unknown/out-of-scope question strictly triggers "Belgede yok"
    let (code_missing, missing) = call_json(
        "POST",
        "/api/assistant-ask",
        json!({
            "query": "mars rover espresso kahve tarifi",
            "lang": "tr",
            "ollama_url": "http://127.0.0.1:9",
            "timeout_ms": 300
        }),
    );
    assert_eq!(code_missing, 200, "{missing}");
    assert_eq!(missing["not_in_docs"].as_bool(), Some(true));
    assert!(missing["answer"].as_str().unwrap().contains("Belgede yok"));

    // 3. External Ollama host must be rejected (loopback-only privacy enforcement)
    let (code_ssrf, _) = call_json(
        "POST",
        "/api/assistant-ask",
        json!({
            "query": "SiPM",
            "ollama_url": "http://example.com:11434"
        }),
    );
    assert_eq!(code_ssrf, 400);

    // 4. Guided start routes LYSO+SiPM+TIA -> lyso_sipm_tia + spice tab, muon -> muon_telescope + coinc tab
    let (code_lyso, lyso) = call_json(
        "POST",
        "/api/assistant-guide",
        json!({
            "measurement": "gamma_spec",
            "crystal": "lyso",
            "sensor": "sipm",
            "electronics": "tia",
            "lang": "tr"
        }),
    );
    assert_eq!(code_lyso, 200, "{lyso}");
    assert_eq!(lyso["gallery_id"].as_str(), Some("lyso_sipm_tia"));
    assert_eq!(lyso["target_tab"].as_str(), Some("spice"));
    assert_eq!(lyso["can_apply"].as_bool(), Some(true));

    let (code_mu, mu) = call_json(
        "POST",
        "/api/assistant-guide",
        json!({
            "measurement": "muon_coinc",
            "crystal": "ej200",
            "sensor": "pmt",
            "electronics": "coinc",
            "lang": "en"
        }),
    );
    assert_eq!(code_mu, 200, "{mu}");
    assert_eq!(mu["gallery_id"].as_str(), Some("muon_telescope"));
    assert_eq!(mu["target_tab"].as_str(), Some("coinc"));
}
