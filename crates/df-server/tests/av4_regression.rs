//! AV.4 — regression tests for hunter finding `bb6f1d2bff` in `.agent/avci/AV.4.md`:
//! setting `V_bias = '1e400'` (plus `L_scint = '0'`, `R_f = ''`, `BW_tia = '1e-300'`) on the
//! sweep tab must never produce `Infinity`/`NaN`, panic, or HTTP 500 on `/api/validate`,
//! `/api/sweep`, or `/api/sweep-2d`.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_example_project() -> Value {
    let raw =
        std::fs::read_to_string(repo_root().join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn workbench_post(path: &str, body: &Value) -> (u16, String) {
    let raw = serde_json::to_vec(body).unwrap();
    let r = df_server::workbench_route("POST", path, &raw, &repo_root()).expect("route exists");
    (r.code, String::from_utf8_lossy(&r.body).into_owned())
}

#[test]
fn av4_bb6f1d2bff_sweep_2d_rejects_nonfinite_bias_and_invalid_params_with_400() {
    // 1. Exact AV.4 monkey sequence state: V_bias = "1e400", R_f = "", L_scint = "0", BW_tia = "1e-300".
    let mut proj = load_example_project();
    proj["parameters"]["V_bias"]["expr"] = json!("1e400");
    proj["parameters"]["R_f"]["expr"] = json!("");
    proj["parameters"]["L_scint"]["expr"] = json!("0");
    proj["parameters"]["BW_tia"]["expr"] = json!("1e-300");

    let req = json!({
        "project": proj,
        "param_x": "V_ov",
        "values_x": [1.5, 2.5],
        "param_y": "T_op",
        "values_y": [273.15, 293.15],
        "lod": "0",
        "spice": "behavioral"
    });
    let (code, msg) = workbench_post("/api/sweep-2d", &req);
    assert_eq!(code, 400, "exact AV.4 state on /api/sweep-2d: {code} {msg}");
    assert!(
        !msg.contains("Infinity") && !msg.contains("NaN"),
        "error body must not leak Infinity/NaN: {msg}"
    );

    // 2. Non-finite V_bias = "1e400" alone when not overridden by swept axes -> 400 naming parameters.V_bias.expr.
    let mut proj_bias = load_example_project();
    proj_bias["parameters"]["V_bias"]["expr"] = json!("1e400");
    let req_bias = json!({
        "project": proj_bias,
        "param_x": "L_scint",
        "values_x": [10.0, 20.0],
        "param_y": "T_op",
        "values_y": [273.15, 293.15],
        "lod": "0",
        "spice": "behavioral"
    });
    let (code, msg) = workbench_post("/api/sweep-2d", &req_bias);
    assert_eq!(code, 400, "V_bias=1e400 on /api/sweep-2d: {code} {msg}");
    assert!(
        msg.contains("parameters.V_bias.expr") && msg.contains("non-finite"),
        "expected parameters.V_bias.expr non-finite error, got: {msg}"
    );
    assert!(
        !msg.contains("Infinity") && !msg.contains("NaN"),
        "error body must not leak Infinity/NaN: {msg}"
    );

    // 3. Overflowing numeric value in values_x -> 400 bilingual bounds rejection.
    let req_huge_x = json!({
        "project": load_example_project(),
        "param_x": "V_ov",
        "values_x": [1e308, 2.5],
        "param_y": "T_op",
        "values_y": [273.15, 293.15],
        "lod": "0",
        "spice": "behavioral"
    });
    let (code, msg) = workbench_post("/api/sweep-2d", &req_huge_x);
    assert_eq!(code, 400, "huge values_x on /api/sweep-2d: {code} {msg}");
    for needle in ["values_x.0", "EN:", "TR:"] {
        assert!(msg.contains(needle), "`{needle}` missing in: {msg}");
    }

    // 4. Tiny positive BW_tia = "1e-300" with otherwise valid project does not panic, 500, or leak Infinity/NaN.
    let mut proj_bw = load_example_project();
    proj_bw["source"]["events"] = json!(500);
    proj_bw["parameters"]["BW_tia"]["expr"] = json!("1e-300");
    let req_bw = json!({
        "project": proj_bw,
        "param_x": "V_ov",
        "values_x": [2.0, 3.0],
        "param_y": "T_op",
        "values_y": [273.15, 293.15],
        "lod": "0",
        "spice": "behavioral"
    });
    let (code, msg) = workbench_post("/api/sweep-2d", &req_bw);
    assert!(
        code == 200 || code == 400,
        "BW_tia=1e-300 must return 200 or 400 (never 500): {code} {msg}"
    );
    assert!(
        !msg.contains("Infinity") && !msg.contains("NaN"),
        "response must not contain Infinity/NaN: {msg}"
    );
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
fn av4_live_server_rejects_nonfinite_v_bias_on_validate_and_sweep_2d() {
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

    let mut proj = load_example_project();
    proj["parameters"]["V_bias"]["expr"] = json!("1e400");

    let (vcode, vmsg) =
        http_send(port, "POST", "/api/validate", Some(&proj.to_string())).expect("validate reply");
    assert_eq!(vcode, 422, "/api/validate V_bias=1e400: {vcode} {vmsg}");
    assert!(
        vmsg.contains("parameters.V_bias.expr") && vmsg.contains("non-finite"),
        "validate must report parameters.V_bias.expr non-finite: {vmsg}"
    );
    assert!(
        !vmsg.contains("Infinity") && !vmsg.contains("NaN"),
        "validate response must not leak Infinity/NaN: {vmsg}"
    );

    let req_2d = json!({
        "project": proj,
        "param_x": "L_scint",
        "values_x": [10.0, 20.0],
        "param_y": "T_op",
        "values_y": [273.15, 293.15],
        "lod": "0",
        "spice": "behavioral"
    });
    let (scode, smsg) = http_send(port, "POST", "/api/sweep-2d", Some(&req_2d.to_string()))
        .expect("sweep-2d reply");
    assert_eq!(scode, 400, "/api/sweep-2d V_bias=1e400: {scode} {smsg}");
    assert!(
        smsg.contains("parameters.V_bias.expr") && smsg.contains("non-finite"),
        "sweep-2d must report parameters.V_bias.expr non-finite: {smsg}"
    );
    assert!(
        !smsg.contains("Infinity") && !smsg.contains("NaN"),
        "sweep-2d response must not leak Infinity/NaN: {smsg}"
    );

    let (hcode, _) = http_send(port, "GET", "/api/health", None).expect("health reply");
    assert_eq!(hcode, 200);
}
