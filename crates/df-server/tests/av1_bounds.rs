//! AV.1 — hunter findings: out-of-range numbers on /api/coinc and /api/field-sim must be a 400
//! naming the field and the valid range (no clamp-to-garbage, no 200, no runaway allocation),
//! and one stalled request body must not block the rest of the server.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn coinc_body(field: &str, value: serde_json::Value) -> Vec<u8> {
    let mut v = serde_json::json!({
        "mode": "muon-hodoscope", "separation_mm": 300, "source_offset_mm": 0,
        "coincidence_window_ns": 20, "discriminator": "leading-edge", "events": 1000,
        "det_x_mm": 100, "det_y_mm": 100, "det_thick_mm": 10, "n_planes": 2,
        "source_activity_bq": 370000, "background_rate_hz": 250,
        "sensor_id": "hamamatsu.r9880u_110", "target_material": "Pb", "target_thick_mm": 50,
        "muon_momentum_mev_c": 3000, "tracker_spacing_mm": 100
    });
    v[field] = value;
    serde_json::to_vec(&v).unwrap()
}

fn post(path: &str, body: &[u8]) -> (u16, String) {
    let r = df_server::workbench_route("POST", path, body, &repo_root()).expect("route exists");
    (r.code, String::from_utf8_lossy(&r.body).into_owned())
}

#[test]
fn coinc_rejects_unphysical_values_with_field_name() {
    let cases: &[(&str, serde_json::Value)] = &[
        ("separation_mm", serde_json::json!(999999999)),
        ("separation_mm", serde_json::json!(-5)),
        ("source_offset_mm", serde_json::json!(1e300)),
        ("coincidence_window_ns", serde_json::json!(1e-300)),
        ("coincidence_window_ns", serde_json::json!(999999999)),
        ("source_activity_bq", serde_json::json!(1e308)),
        ("source_activity_bq", serde_json::json!(-1)),
        ("background_rate_hz", serde_json::json!(1e308)),
        ("tracker_spacing_mm", serde_json::json!(-1)),
        ("tracker_spacing_mm", serde_json::json!(1e6)),
        ("threshold_mv", serde_json::json!(-1e308)),
        ("embedded_size_mm", serde_json::json!([1.0, -1e308, 1.0])),
        ("embedded_size_mm", serde_json::json!([1e308, 1.0, 1.0])),
        ("embedded_center_mm", serde_json::json!([0.0, 0.0, 1e308])),
    ];
    for (field, val) in cases {
        let (code, body) = post("/api/coinc", &coinc_body(field, val.clone()));
        assert_eq!(code, 400, "{field}={val} -> {code}: {body}");
        assert!(
            body.contains(field),
            "{field}={val}: message lacks field name: {body}"
        );
        assert!(
            body.contains('['),
            "{field}={val}: message lacks range: {body}"
        );
    }
}

#[test]
fn coinc_extreme_but_valid_values_finish_quickly() {
    // Upper edge of every accepted range at once: must neither OOM nor run away.
    // (window ns, background Hz, activity Bq, separation mm): edges of every accepted range.
    for (win, bg, act, sep) in [(1_000.0, 1e4, 1e10, 10_000.0), (100.0, 1e5, 1e10, 1.0)] {
        for mode in ["muon-hodoscope", "pet-511", "muon-tomography"] {
            let mut v: serde_json::Value =
                serde_json::from_slice(&coinc_body("events", 50_000.into())).unwrap();
            v["mode"] = mode.into();
            v["coincidence_window_ns"] = win.into();
            v["background_rate_hz"] = bg.into();
            v["source_activity_bq"] = act.into();
            v["separation_mm"] = sep.into();
            let t = Instant::now();
            let (code, body) = post("/api/coinc", &serde_json::to_vec(&v).unwrap());
            assert!(
                code == 200 || code == 400,
                "{mode} {win} {bg}: {code}: {body}"
            );
            assert!(
                t.elapsed() < Duration::from_secs(120),
                "{mode}: took {:?}",
                t.elapsed()
            );
        }
    }
}

#[test]
fn coinc_rejects_accidental_rate_overflow_product() {
    let mut v: serde_json::Value =
        serde_json::from_slice(&coinc_body("events", 1000.into())).unwrap();
    v["coincidence_window_ns"] = 1_000.into();
    v["background_rate_hz"] = 1e5.into();
    let (code, body) = post("/api/coinc", &serde_json::to_vec(&v).unwrap());
    assert_eq!(code, 400, "{body}");
    assert!(
        body.contains("background_rate_hz") && body.contains("coincidence_window_ns"),
        "{body}"
    );
}

#[test]
fn coinc_in_range_default_still_ok() {
    let (code, body) = post("/api/coinc", &coinc_body("events", 1000.into()));
    assert_eq!(code, 200, "{body}");
}

#[test]
fn field_sim_rejects_unphysical_rf_ohm() {
    for rf in [
        serde_json::json!(1e308),
        serde_json::json!(-1),
        serde_json::json!(0),
    ] {
        let body = serde_json::json!({
            "path": "examples/fields/si_pin_300um_comsol.txt", "edep_kev": 59.5,
            "depth_um": 150, "material": "si", "rf_ohm": rf, "spice": "none"
        });
        let (code, msg) = post("/api/field-sim", &serde_json::to_vec(&body).unwrap());
        assert_eq!(code, 400, "rf_ohm={rf} -> {code}: {msg}");
        assert!(msg.contains("rf_ohm") && msg.contains('['), "{msg}");
    }
}

#[test]
fn stalled_body_does_not_block_other_requests() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_df-server"))
        .args(["--port", &port.to_string(), "--root"])
        .arg(repo_root())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn df-server");
    let addr = format!("127.0.0.1:{port}");
    let get_health = || -> Option<String> {
        let mut s = TcpStream::connect(&addr).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        s.write_all(
            format!("GET /api/health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .ok()?;
        let mut out = String::new();
        s.read_to_string(&mut out).ok()?;
        Some(out)
    };
    let up = (0..100).any(|_| {
        if get_health().is_some() {
            true
        } else {
            std::thread::sleep(Duration::from_millis(100));
            false
        }
    });
    let result = (|| {
        if !up {
            return Err("server did not start".to_string());
        }
        let mut stall = TcpStream::connect(&addr).map_err(|e| e.to_string())?;
        stall
            .write_all(
                format!(
                    "POST /api/validate HTTP/1.1\r\nHost: {addr}\r\nX-DetForge-Client: t\r\nContent-Length: 90000\r\n\r\nx"
                )
                .as_bytes(),
            )
            .map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(300));
        let t = Instant::now();
        let r = get_health().ok_or("health unanswered while a body was stalled")?;
        if !r.starts_with("HTTP/1.1 200") {
            return Err(format!("unexpected health reply: {r}"));
        }
        if t.elapsed() > Duration::from_secs(3) {
            return Err(format!("health took {:?}", t.elapsed()));
        }
        drop(stall);
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result.unwrap();
}
