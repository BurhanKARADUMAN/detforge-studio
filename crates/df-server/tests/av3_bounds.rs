//! AV.3 — regression tests for every hunter finding in `.agent/avci/AV.3.md`:
//! (1) spectro panic / tiny detector_area_cm2 & UI sequence (`28e97cdaa8`),
//! (2) `/api/spectro` `kev_per_channel = 1e-300` (`6bcd65fe66`),
//! (3) `/api/resolution-budget` `mean_charge_pc = -1e+308` (`2ca26d9387`),
//! (4) `/api/semi-mca` `energy_kev = -1` (`b3eb962733`),
//! (5) `/api/spice-chain` `delta_t_ns` signed window (`104ce08ff8`),
//! (6) `/api/imaging` `voxel_mm = -1` (`bcd03e5e41`).
//!
//! Includes both in-process checks and a real TCP round-trip against `df-server` so the full
//! HTTP route (`read_request` -> `bounds::check_body` -> endpoint handler) is exercised.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn workbench_post(path: &str, body: &Value) -> (u16, String) {
    let raw = serde_json::to_vec(body).unwrap();
    let r = df_server::workbench_route("POST", path, &raw, &repo_root()).expect("route exists");
    (r.code, String::from_utf8_lossy(&r.body).into_owned())
}

fn assert_bilingual_range_error(id: &str, code: u16, msg: &str, field: &str, unit: &str) {
    assert!(
        (400..500).contains(&code),
        "{id}: expected 4xx for {field}, got {code}: {msg}"
    );
    for needle in [field, "EN:", "TR:", unit, "["] {
        assert!(msg.contains(needle), "{id}: `{needle}` missing in: {msg}");
    }
}

fn semi_mca_body(field: &str, value: Value) -> Value {
    let mut b = json!({
        "field_path": "examples/fields/si_pin_300um_comsol.txt",
        "material": "si",
        "energy_kev": 59.5,
        "events": 1000,
        "tau_e_us": null,
        "tau_h_us": null,
        "enc_electrons": 120,
        "bins": 64,
        "allow_mismatch": false
    });
    b[field] = value;
    b
}

fn spice_chain_body(delta_t_ns: Value) -> Value {
    json!({
        "sensor_model": "corsi-sipm",
        "engine": "behavioral",
        "charge_ch1_pc": 250,
        "charge_ch2_pc": 220,
        "delta_t_ns": delta_t_ns,
        "rf_ohm": 150,
        "threshold_mv": 150,
        "run_timewalk": true
    })
}

fn resolution_budget_av3_body(mean_charge_pc: Value) -> Value {
    json!({
        "total_resolution_pct": 8.819367319621888,
        "photopeak_mv": 850.8732906835927,
        "baseline_noise_rms_mv": 0.03578092649710477,
        "mean_charge_pc": mean_charge_pc,
        "sensor_gain": 360000,
        "excess_noise_factor": 1.18,
        "n_samples": 256,
        "sampling": "sobol",
        "parameter_uncertainties": [
            {"name": "sensor_gain", "unit": "", "nominal": 360000, "sigma": 36000, "source": "datasheet"},
            {"name": "excess_noise_factor", "unit": "", "nominal": 1.18, "sigma": 0.04}
        ]
    })
}

fn spectro_av3_body(field: &str, value: Value) -> Value {
    let mut b = json!({
        "mode": "analyze",
        "isotopes": ["Cs-137", "Co-60"],
        "source_label": "DetForge Cs-137 + Co-60",
        "n_channels": 2048,
        "kev_per_channel": 0.73,
        "total_peak_counts": 80000,
        "background_counts": 8000,
        "compton_counts": 15000,
        "seed": 42,
        "energy_tol_kev": 12,
        "efficiency": 0.05,
        "live_time_s": 300,
        "detector_area_cm2": 45,
        "fit_hypermet": true,
        "auto_calibrate": false
    });
    b[field] = value;
    b
}

#[test]
fn av3_b3eb962733_semi_mca_rejects_unphysical_fields_and_accepts_valid() {
    let bad_cases: [(&str, Value, &str); 8] = [
        ("energy_kev", json!(-1), "keV"),
        ("energy_kev", json!(0), "keV"),
        ("energy_kev", json!(1e308), "keV"),
        ("tau_e_us", json!(-1), "us"),
        ("tau_h_us", json!(0), "us"),
        ("enc_electrons", json!(-5), "electrons"),
        ("bins", json!(4), "bins"),
        ("expected_thickness_um", json!(-10), "um"),
    ];
    for (field, val, unit) in bad_cases {
        let (code, msg) = workbench_post("/api/semi-mca", &semi_mca_body(field, val));
        assert_eq!(code, 400, "semi-mca {field}: {code} {msg}");
        assert_bilingual_range_error("b3eb962733", code, &msg, field, unit);
    }

    let (code, msg) = workbench_post("/api/semi-mca", &semi_mca_body("energy_kev", json!(59.5)));
    assert_eq!(code, 200, "valid /api/semi-mca failed: {msg}");
}

#[test]
fn av3_104ce08ff8_spice_chain_delta_t_signed_window() {
    // delta_t_ns = t2 - t1 is a signed arrival difference: -1 ns means Ch2 arrives 1 ns before
    // Ch1 (t1 = 15 ns, t2 = 14 ns), which is physically legitimate and un-clamped.
    let (code, msg) = workbench_post("/api/spice-chain", &spice_chain_body(json!(-1)));
    assert_eq!(code, 200, "valid signed delta_t_ns = -1 failed: {msg}");
    let v: Value = serde_json::from_str(&msg).unwrap();
    let dt = v["measured_dt_ns"]
        .as_f64()
        .expect("measured_dt_ns expected");
    assert!(
        dt < 0.0,
        "expected negative measured_dt_ns for delta_t_ns=-1, got {dt}"
    );

    // Values outside [-13, 100] ns would be silently clamped at t2 = 2 ns or fall past the
    // 140 ns transient window and must be rejected with 400.
    for bad in [json!(-15), json!(-1e308), json!(200), json!(1e308)] {
        let (code, msg) = workbench_post("/api/spice-chain", &spice_chain_body(bad.clone()));
        assert_eq!(code, 400, "delta_t_ns={bad}: {code} {msg}");
        assert_bilingual_range_error("104ce08ff8", code, &msg, "delta_t_ns", "ns");
    }
}

#[test]
fn av3_direct_handlers_enforce_bounds_without_middleware() {
    // Finding (3): direct call to handle_resolution_budget_api rejects mean_charge_pc = -1e308.
    let rb = serde_json::to_vec(&resolution_budget_av3_body(json!(-1e308))).unwrap();
    let err = df_server::uq_budget_api::handle_resolution_budget_api(&rb).unwrap_err();
    assert_bilingual_range_error("2ca26d9387", 400, &err, "mean_charge_pc", "pC");

    // Finding (6): direct call to imaging_api::handle rejects voxel_mm = -1 even in osem2d mode.
    let img = json!({
        "mode": "osem2d", "n": 64, "n_angles": 90, "filter": "shepp_logan", "method": "osem",
        "iterations": 20, "n_subsets": 8, "voxel_mm": -1, "muon_momentum_mev_c": 3000,
        "tracks": 2000, "events": 800, "energy_res_pct": 2, "seed": 42
    });
    let (code, msg) = df_server::imaging_api::handle(&img.to_string()).unwrap_err();
    assert_bilingual_range_error("bcd03e5e41", code, &msg, "voxel_mm", "mm");

    // Finding (1) & (2): spectro rejects tiny detector_area_cm2 and stale kev_per_channel with 400.
    let (code, msg) = df_server::spectro_api::handle(
        &spectro_av3_body("detector_area_cm2", json!(1e-300)).to_string(),
    )
    .unwrap_err();
    assert_eq!(code, 400, "direct spectro detector_area_cm2: {code} {msg}");
    assert_bilingual_range_error("28e97cdaa8", code, &msg, "detector_area_cm2", "cm^2");

    let stale = json!({"mode": "currie_mda", "kev_per_channel": 1e-300});
    let (code, msg) = df_server::spectro_api::handle(&stale.to_string()).unwrap_err();
    assert_eq!(
        code, 400,
        "direct spectro currie_mda kev_per_channel: {code} {msg}"
    );
    assert_bilingual_range_error("6bcd65fe66", code, &msg, "kev_per_channel", "keV/ch");
}

#[test]
fn dz_av3_resolution_budget_rejects_zero_and_below_floor_and_accepts_positive_floor() {
    let mut base = resolution_budget_av3_body(json!(82.9));
    // Strip optional UQ keys for clean base requests on /api/uncertainty-budget too.
    let base_only = json!({
        "total_resolution_pct": 8.819367319621888,
        "photopeak_mv": 850.8732906835927,
        "baseline_noise_rms_mv": 0.03578092649710477,
        "mean_charge_pc": 82.9,
        "sensor_gain": 360000,
        "excess_noise_factor": 1.18
    });

    let bad_cases: [(&str, Value, &str); 8] = [
        ("total_resolution_pct", json!(0), "%"),
        ("total_resolution_pct", json!(0.005), "%"),
        ("photopeak_mv", json!(0), "mV"),
        ("photopeak_mv", json!(1e-3), "mV"),
        ("mean_charge_pc", json!(0), "pC"),
        ("mean_charge_pc", json!(1e-300), "pC"),
        ("sensor_gain", json!(0), "(dimensionless)"),
        ("sensor_gain", json!(0.5), "(dimensionless)"),
    ];

    for (field, val, unit) in bad_cases {
        // 1. /api/resolution-budget via workbench_route -> 400
        let mut rb = base.clone();
        rb[field] = val.clone();
        let (code, msg) = workbench_post("/api/resolution-budget", &rb);
        assert_eq!(code, 400, "resolution-budget {field}={val}: {code} {msg}");
        assert_bilingual_range_error("dz.av.3", code, &msg, field, unit);

        // 2. Direct handle_resolution_budget_api (bypassing middleware) -> bilingual range error
        let raw_rb = serde_json::to_vec(&rb).unwrap();
        let err = df_server::uq_budget_api::handle_resolution_budget_api(&raw_rb).unwrap_err();
        assert_bilingual_range_error("dz.av.3", 400, &err, field, unit);

        // 3. /api/uncertainty-budget nested resolution_budget via workbench_route -> 400
        let mut nested = base_only.clone();
        nested[field] = val.clone();
        let uq = json!({
            "observable": "energy_fwhm",
            "model": "resolution_budget",
            "n_samples": 64,
            "sampling": "sobol",
            "parameters": [
                {"name": "sensor_gain", "unit": "", "nominal": 360000, "sigma": 36000, "source": "datasheet"}
            ],
            "resolution_budget": nested
        });
        let (code, msg) = workbench_post("/api/uncertainty-budget", &uq);
        assert_eq!(code, 400, "uncertainty-budget {field}={val}: {code} {msg}");
        let expected_path = format!("resolution_budget.{field}");
        assert_bilingual_range_error("dz.av.3", code, &msg, &expected_path, unit);

        // 4. Direct handle_uncertainty_budget (bypassing middleware) -> bilingual range error
        let raw_uq = serde_json::to_vec(&uq).unwrap();
        let err_uq = df_server::uq_budget_api::handle_uncertainty_budget(&raw_uq).unwrap_err();
        assert_bilingual_range_error("dz.av.3", 400, &err_uq, field, unit);
    }

    // Positive lower floor succeeds with strictly finite results (no Inf/NaN, no silent zeroing).
    let floor = json!({
        "total_resolution_pct": 0.01,
        "photopeak_mv": 0.01,
        "baseline_noise_rms_mv": 0.001,
        "mean_charge_pc": 0.001,
        "sensor_gain": 1.0,
        "excess_noise_factor": 1.0
    });
    let (code, msg) = workbench_post("/api/resolution-budget", &floor);
    assert_eq!(code, 200, "valid floor failed: {msg}");
    let v: Value = serde_json::from_str(&msg).unwrap();
    for key in [
        "estimated_n_pe",
        "r_total_pct",
        "r_stat_pct",
        "r_enf_pct",
        "r_elec_pct",
        "r_intrinsic_pct",
        "share_stat_pct",
        "share_enf_pct",
        "share_elec_pct",
        "share_intrinsic_pct",
    ] {
        let num = v[key].as_f64().unwrap_or_else(|| panic!("missing {key}"));
        assert!(num.is_finite(), "{key} not finite: {num}");
    }
    assert!(
        v["r_elec_pct"].as_f64().unwrap() > 0.0,
        "photopeak_mv=0.01 must compute non-zero r_elec_pct"
    );

    // Zero baseline noise stays accepted (200) when denominator fields are valid.
    base["baseline_noise_rms_mv"] = json!(0.0);
    let (code, msg) = workbench_post("/api/resolution-budget", &base);
    assert_eq!(code, 200, "zero baseline_noise_rms_mv failed: {msg}");
}

struct ServerGuard(Child);

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn http_send(port: u16, method: &str, path: &str, body: Option<&str>) -> Option<(u16, String)> {
    let addr = format!("127.0.0.1:{port}");
    let mut s = TcpStream::connect(&addr).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(15))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(5))).ok()?;
    let payload = body.unwrap_or("");
    let req = if method == "POST" {
        format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
    };
    s.write_all(req.as_bytes()).ok()?;
    let mut raw = String::new();
    s.read_to_string(&mut raw).ok()?;
    let (head, resp_body) = raw.split_once("\r\n\r\n")?;
    let code = head
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    Some((code, resp_body.to_string()))
}

#[test]
fn av3_live_server_handles_all_six_findings_without_panic_or_500() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let child = Command::new(env!("CARGO_BIN_EXE_df-server"))
        .args(["--port", &port.to_string(), "--root"])
        .arg(repo_root())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn df-server");
    let _guard = ServerGuard(child);

    let up = (0..100).any(|_| {
        if matches!(http_send(port, "GET", "/api/health", None), Some((200, _))) {
            true
        } else {
            std::thread::sleep(Duration::from_millis(100));
            false
        }
    });
    assert!(up, "df-server did not start on port {port}");

    let post_live = |path: &str, body: &Value| -> (u16, String) {
        let txt = body.to_string();
        http_send(port, "POST", path, Some(&txt))
            .unwrap_or_else(|| panic!("no HTTP response from {path}"))
    };

    // (2) 6bcd65fe66: /api/spectro kev_per_channel = 1e-300 -> 400 (no panic, no 500)
    let (code, msg) = post_live(
        "/api/spectro",
        &spectro_av3_body("kev_per_channel", json!(1e-300)),
    );
    assert_eq!(code, 400, "spectro kev_per_channel=1e-300: {code} {msg}");
    assert_bilingual_range_error("6bcd65fe66", code, &msg, "kev_per_channel", "keV/ch");

    // (1) 28e97cdaa8: exact hunter sequence on /api/spectro -> consistent 400 across every bad bound
    for (field, val, unit) in [
        ("efficiency", json!(-1), "(fraction)"),
        ("live_time_s", json!(-1), "s"),
        ("live_time_s", json!(1e308), "s"),
        ("detector_area_cm2", json!(1e-300), "cm^2"),
        ("detector_area_cm2", json!(-1e308), "cm^2"),
        ("detector_area_cm2", json!(0), "cm^2"),
    ] {
        let (code, msg) = post_live("/api/spectro", &spectro_av3_body(field, val.clone()));
        assert_eq!(code, 400, "spectro {field}={val}: {code} {msg}");
        assert_bilingual_range_error("28e97cdaa8", code, &msg, field, unit);
    }
    let (code, msg) = post_live(
        "/api/spectro",
        &spectro_av3_body("live_time_s", json!(0.000001)),
    );
    assert_eq!(code, 200, "valid live_time_s=1e-6 failed: {msg}");

    // (3) 2ca26d9387 + DZ.AV.3: /api/resolution-budget rejects negative/extreme and zero denominators with 400
    let (code, msg) = post_live(
        "/api/resolution-budget",
        &resolution_budget_av3_body(json!(-1e308)),
    );
    assert_eq!(code, 400, "resolution-budget mean_charge_pc: {code} {msg}");
    assert_bilingual_range_error("2ca26d9387", code, &msg, "mean_charge_pc", "pC");
    for (field, unit) in [
        ("total_resolution_pct", "%"),
        ("photopeak_mv", "mV"),
        ("mean_charge_pc", "pC"),
        ("sensor_gain", "(dimensionless)"),
    ] {
        let mut rb = resolution_budget_av3_body(json!(82.9));
        rb[field] = json!(0);
        let (code, msg) = post_live("/api/resolution-budget", &rb);
        assert_eq!(code, 400, "resolution-budget {field}=0: {code} {msg}");
        assert_bilingual_range_error("dz.av.3", code, &msg, field, unit);
    }

    // (4) b3eb962733: /api/semi-mca energy_kev = -1 -> 400
    let (code, msg) = post_live("/api/semi-mca", &semi_mca_body("energy_kev", json!(-1)));
    assert_eq!(code, 400, "semi-mca energy_kev=-1: {code} {msg}");
    assert_bilingual_range_error("b3eb962733", code, &msg, "energy_kev", "keV");

    // (5) 104ce08ff8: /api/spice-chain delta_t_ns = -1 is valid (signed t2 - t1); -15 is 400
    let (code, msg) = post_live("/api/spice-chain", &spice_chain_body(json!(-1)));
    assert_eq!(code, 200, "spice-chain delta_t_ns=-1: {code} {msg}");
    let (code, msg) = post_live("/api/spice-chain", &spice_chain_body(json!(-15)));
    assert_eq!(code, 400, "spice-chain delta_t_ns=-15: {code} {msg}");
    assert_bilingual_range_error("104ce08ff8", code, &msg, "delta_t_ns", "ns");

    // (6) bcd03e5e41: /api/imaging voxel_mm = -1 -> 400
    let img = json!({
        "mode": "osem2d", "n": 64, "n_angles": 90, "filter": "shepp_logan", "method": "osem",
        "iterations": 20, "n_subsets": 8, "voxel_mm": -1, "muon_momentum_mev_c": 3000,
        "tracks": 2000, "events": 800, "energy_res_pct": 2, "seed": 42
    });
    let (code, msg) = post_live("/api/imaging", &img);
    assert_eq!(code, 400, "imaging voxel_mm=-1: {code} {msg}");
    assert_bilingual_range_error("bcd03e5e41", code, &msg, "voxel_mm", "mm");

    // Server stayed alive after every hostile request.
    let (hcode, _) = http_send(port, "GET", "/api/health", None).expect("health reply");
    assert_eq!(hcode, 200);
}
