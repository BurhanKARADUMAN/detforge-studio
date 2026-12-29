//! AV.2 — every hunter finding of group A (impossible values accepted with 200) and group B
//! (resource exhaustion / panic) as a test. Each request is the hunter's reproduction with the
//! one bad field; the answer must be a 4xx naming the field, the given value, the interval and
//! the unit, in English and Turkish.

use serde_json::{json, Value};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// POST through the shared router path. `/api/imaging` and `/api/spectro` are served by
/// `main.rs`, which runs the same `bounds::check_body` first and then the module `handle`.
fn post(path: &str, body: &Value) -> (u16, String) {
    let raw = serde_json::to_vec(body).unwrap();
    if let Err(e) = df_server::bounds::check_body(path, &raw) {
        return (400, e);
    }
    let text = String::from_utf8(raw.clone()).unwrap();
    match path {
        "/api/imaging" => match df_server::imaging_api::handle(&text) {
            Ok(v) => (200, v.to_string()),
            Err((c, m)) => (c, m),
        },
        "/api/spectro" => match df_server::spectro_api::handle(&text) {
            Ok(v) => (200, v.to_string()),
            Err((c, m)) => (c, m),
        },
        _ => {
            let r =
                df_server::workbench_route("POST", path, &raw, &repo_root()).expect("route exists");
            (r.code, String::from_utf8_lossy(&r.body).into_owned())
        }
    }
}

fn assert_rejected(id: &str, path: &str, body: &Value, field: &str, unit: &str) {
    let (code, msg) = post(path, body);
    assert!(
        (400..500).contains(&code),
        "{id}: {path} {field} -> {code}: {msg}"
    );
    for needle in [field, "EN:", "TR:", unit, "["] {
        assert!(msg.contains(needle), "{id}: `{needle}` missing in: {msg}");
    }
}

fn coinc(field: &str, v: Value) -> Value {
    let mut b = json!({
        "mode": "muon-hodoscope", "separation_mm": 300, "source_offset_mm": 0,
        "coincidence_window_ns": 20, "discriminator": "leading-edge", "events": 1000,
        "det_x_mm": 100, "det_y_mm": 100, "det_thick_mm": 10, "n_planes": 2,
        "source_activity_bq": 370000, "background_rate_hz": 250,
        "sensor_id": "hamamatsu.r9880u_110", "target_material": "Pb", "target_thick_mm": 50,
        "muon_momentum_mev_c": 3000, "tracker_spacing_mm": 120, "pulse_stretch_ns": 25,
        "mcu_capture_latency_us": 2.5, "embedded_material": "none",
        "embedded_center_mm": [25, 0, 10], "embedded_size_mm": [60, 60, 60],
        "voxel_dims": [16, 16, 12]
    });
    b[field] = v;
    b
}

fn spectrum() -> Value {
    let x: Vec<f64> = (0..48).map(|i| 10.4 + 20.9 * i as f64).collect();
    let c: Vec<f64> = (0..48).map(|i| 50.0 + i as f64).collect();
    json!({"x_mv": x, "counts": c, "bg_counts": [], "bg_x_mv": [], "bg_alpha": 1,
        "default_kev_per_mv": 0.6, "calibration_order": "linear", "calibration_peaks": [],
        "roi": {"auto": true, "roi_low": 0, "roi_high": 0, "roi_in_kev": true,
            "sideband_bins": 3, "efficiency": 0.12, "live_time_s": 300, "branching_ratio": 1}})
}

fn resolution(total: f64, charge: f64) -> Value {
    json!({"total_resolution_pct": total, "photopeak_mv": 850.87,
        "baseline_noise_rms_mv": 0.0358, "mean_charge_pc": charge, "sensor_gain": 360000,
        "excess_noise_factor": 1.18})
}

fn uq(total: f64, charge: f64) -> Value {
    json!({"observable": "energy_fwhm", "sampling": "sobol", "n_samples": 256, "rho": 0,
        "parameters": [{"name": "sensor_gain", "unit": "", "nominal": 360000,
            "distribution": "normal", "sigma": 36000, "source": "datasheet"}],
        "statistical_counts": 3818, "model": "resolution_budget",
        "resolution_budget": {"total_resolution_pct": total, "photopeak_mv": 850.87,
            "baseline_noise_rms_mv": 0.0358, "mean_charge_pc": charge, "sensor_gain": 360000,
            "excess_noise_factor": 1.18}})
}

#[test]
fn av2_bcd03e5e41_imaging_voxel_mm() {
    let b = json!({"mode":"osem2d","n":64,"n_angles":90,"filter":"shepp_logan","method":"osem",
        "iterations":20,"n_subsets":8,"voxel_mm":-1,"muon_momentum_mev_c":3000,"tracks":2000,
        "events":800,"energy_res_pct":2,"seed":42});
    assert_rejected("bcd03e5e41", "/api/imaging", &b, "voxel_mm", "mm");
}

#[test]
fn av2_440b94ba29_imaging_energy_res_pct() {
    let b = json!({"mode":"osem2d","n":64,"n_angles":90,"filter":"shepp_logan","method":"osem",
        "iterations":20,"n_subsets":8,"voxel_mm":5,"muon_momentum_mev_c":3000,"tracks":2000,
        "events":800,"energy_res_pct":-1,"seed":42});
    assert_rejected("440b94ba29", "/api/imaging", &b, "energy_res_pct", "%");
}

#[test]
fn av2_imaging_defaults_still_accepted() {
    // The shipped default request (voxel 5 mm, 2 %, 3000 MeV/c) stays valid.
    let r = df_server::imaging_api::validate(&Default::default());
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn av2_85cbdb7f80_resolution_budget_total_resolution_pct() {
    assert_rejected(
        "85cbdb7f80",
        "/api/resolution-budget",
        &resolution(-1e308, 82.9),
        "total_resolution_pct",
        "%",
    );
}

#[test]
fn av2_resolution_budget_valid_still_200() {
    let (code, msg) = post("/api/resolution-budget", &resolution(8.8, 82.9));
    assert_eq!(code, 200, "{msg}");
}

#[test]
fn av2_ea1905f2eb_uq_mean_charge_pc() {
    assert_rejected(
        "ea1905f2eb",
        "/api/uncertainty-budget",
        &uq(8.8, 1e308),
        "resolution_budget.mean_charge_pc",
        "pC",
    );
}

#[test]
fn av2_02d38cca3b_uq_total_resolution_pct() {
    assert_rejected(
        "02d38cca3b",
        "/api/uncertainty-budget",
        &uq(-1.0, 82.9),
        "resolution_budget.total_resolution_pct",
        "%",
    );
}

#[test]
fn av2_coinc_fields() {
    let cases: [(&str, &str, &str, Value); 5] = [
        ("27dec8efea", "pulse_stretch_ns", "ns", json!(-1e308)),
        ("c9f1bc7177", "target_thick_mm", "mm", json!(-1)),
        ("84e0c999e7", "det_y_mm", "mm", json!(-1e308)),
        ("2b99038774", "det_x_mm", "mm", json!(-1)),
        ("a2e885c2d8", "det_thick_mm", "mm", json!(-1e308)),
    ];
    for (id, f, u, v) in cases {
        assert_rejected(id, "/api/coinc", &coinc(f, v), f, u);
    }
}

#[test]
fn av2_coinc_valid_body_still_200() {
    let (code, msg) = post("/api/coinc", &coinc("events", json!(1000)));
    assert_eq!(code, 200, "{msg}");
}

#[test]
fn av2_6a845c6b28_spice_chain_charge() {
    let b = json!({"sensor_model":"corsi-sipm","engine":"auto","charge_ch1_pc":1e308,
        "charge_ch2_pc":220,"delta_t_ns":2,"rf_ohm":150,"threshold_mv":150,"run_timewalk":true});
    assert_rejected("6a845c6b28", "/api/spice-chain", &b, "charge_ch1_pc", "pC");
}

#[test]
fn av2_947032e8dc_coinc_vcd_pulse_width() {
    let b = json!({"mode":"muon-hodoscope","threshold_mv":25,"pulse_width_ns":-1e308,
        "scatter_sample":[[3300.0,3300.0,1.0,0.0]]});
    assert_rejected("947032e8dc", "/api/coinc-vcd", &b, "pulse_width_ns", "ns");
}

#[test]
fn av2_0dd42d2b45_field_sim_edep_kev() {
    let b = json!({"path":"examples/fields/si_pin_300um_comsol.txt","edep_kev":1e308,
        "depth_um":150,"material":"si","rf_ohm":100000,"spice":"none"});
    assert_rejected("0dd42d2b45", "/api/field-sim", &b, "edep_kev", "keV");
}

#[test]
fn av2_36cc74a0f0_spectroscopy_negative_counts_are_legitimate_but_absurd_ones_are_not() {
    let mut b = spectrum();
    b["counts"][1] = json!(-1e308);
    assert_rejected(
        "36cc74a0f0",
        "/api/spectroscopy-analyze",
        &b,
        "counts.1",
        "counts",
    );
    // Background-subtracted spectra may hold small negative bins: not rejected.
    let mut ok = spectrum();
    ok["counts"][1] = json!(-12.0);
    let (code, msg) = post("/api/spectroscopy-analyze", &ok);
    assert_eq!(code, 200, "{msg}");
}

#[test]
fn av2_c083e597cc_spectroscopy_default_kev_per_mv() {
    let mut b = spectrum();
    b["default_kev_per_mv"] = json!(-1e308);
    assert_rejected(
        "c083e597cc",
        "/api/spectroscopy-analyze",
        &b,
        "default_kev_per_mv",
        "keV/mV",
    );
}

// ---------------------------------------------------------------- group B

#[test]
fn av2_b_coinc_window_and_background_1e308_rejected_before_allocation() {
    for f in ["coincidence_window_ns", "background_rate_hz"] {
        let t = std::time::Instant::now();
        let (code, msg) = post("/api/coinc", &coinc(f, json!(1e308)));
        assert!((400..500).contains(&code), "{f}: {code} {msg}");
        assert!(msg.contains(f), "{msg}");
        assert!(
            t.elapsed().as_secs() < 5,
            "{f}: rejection must be immediate"
        );
    }
}

/// Name retained from AV.2 for test-suite continuity; DZ.AV.3 unified `/api/spectro`
/// physical-range rejections on HTTP 400 (with bilingual range message) matching `bounds::RULES`.
#[test]
fn av2_b_spectro_kev_per_channel_1e_300_is_422_not_panic() {
    let b = json!({"mode": "analyze", "kev_per_channel": 1e-300});
    let (code, msg) = post("/api/spectro", &b);
    assert_eq!(code, 400, "{msg}");
    for needle in ["kev_per_channel", "EN:", "TR:", "keV/ch", "["] {
        assert!(msg.contains(needle), "`{needle}` missing in: {msg}");
    }
    // Lower edge of the accepted range does not panic either.
    let b = json!({"mode": "analyze", "kev_per_channel": 1e-3});
    let r = std::panic::catch_unwind(|| post("/api/spectro", &b));
    assert!(r.is_ok(), "panic at kev_per_channel = 1e-3");
}
