//! R3: end-to-end smoke tests: every example project, job queue / cancel, run archive,
//! calibration and user-compare endpoints, plus expected error cases (bad JSON, unknown id,
//! double cancel, partial files). In-process (no sockets), so they are CI-safe.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn body_json(r: &Reply) -> Value {
    serde_json::from_slice(&r.body).unwrap_or_else(|e| panic!("non-JSON body ({}): {e}", r.code))
}

/// A runner that spins until the progress hook asks it to stop (i.e. until cancelled).
fn blocking_jobs(release: Arc<AtomicBool>) -> Queues {
    Queues::studies_only(JobManager::new(
        Arc::new(
            move |_: &ProjectFile, _: &RunOptions, h: &mut dyn RunHooks| -> Result<Value, String> {
                let t0 = Instant::now();
                while !release.load(Ordering::SeqCst) {
                    if !h.progress("transport", 0, 1) {
                        return Err("cancelled".into());
                    }
                    if t0.elapsed() > Duration::from_secs(30) {
                        return Err("test runner timeout".into());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(json!({}))
            },
        ),
        20,
    ))
}

fn example_names() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root().join("examples"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".dfproj.json"))
        .collect();
    v.sort();
    v
}

fn wait_status(j: &Queues, id: u64, want: &str) -> Value {
    let t0 = Instant::now();
    loop {
        let v = body_json(&route(
            &Method::Get,
            &format!("/api/job/{id}"),
            "",
            &root(),
            j,
        ));
        if v["status"] == want {
            return v;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "waiting {want}: {v}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn every_example_project_is_served_validated_and_planned() {
    let names = example_names();
    assert!(names.len() >= 4, "examples missing: {names:?}");
    let j = blocking_jobs(Arc::new(AtomicBool::new(true)));
    let list = route(&Method::Get, "/api/examples", "", &root(), &j);
    assert_eq!(list.code, 200);
    for n in &names {
        let ex = route(&Method::Get, &format!("/api/example/{n}"), "", &root(), &j);
        assert_eq!(ex.code, 200, "{n}");
        let text = String::from_utf8(ex.body).unwrap();
        for p in ["/api/validate", "/api/plan"] {
            let r = route(&Method::Post, p, &text, &root(), &j);
            assert_eq!(r.code, 200, "{n} {p}: {}", String::from_utf8_lossy(&r.body));
        }
    }
}

#[test]
fn every_get_endpoint_answers_without_panic() {
    let j = blocking_jobs(Arc::new(AtomicBool::new(true)));
    for p in [
        "/api/health",
        "/api/catalog",
        "/api/benchmarks",
        "/api/examples",
        "/api/jobs",
        "/api/runs",
        "/api/state",
        "/api/engines",
        "/api/gallery",
        "/api/calib-datasets",
        "/api/validation-status",
        "/api/ev-benchmarks",
        "/api/recent-projects",
        "/api/analysis/templates",
        "/api/analysis/env",
    ] {
        let r = catch_unwind(AssertUnwindSafe(|| route(&Method::Get, p, "", &root(), &j)))
            .unwrap_or_else(|_| panic!("panic on GET {p}"));
        assert_eq!(r.code, 200, "GET {p}");
        body_json(&r);
    }
}

#[test]
fn job_queue_cancel_double_cancel_and_unknown_ids() {
    let release = Arc::new(AtomicBool::new(false));
    let j = blocking_jobs(release.clone());
    let text = std::fs::read_to_string(root().join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
    let submit = |q: &str| {
        let r = route(&Method::Post, &format!("/api/run?{q}"), &text, &root(), &j);
        assert_eq!(r.code, 202, "{}", String::from_utf8_lossy(&r.body));
        body_json(&r)["job_id"].as_u64().unwrap()
    };
    let cancel = |id: u64| {
        route(
            &Method::Post,
            &format!("/api/job/{id}/cancel"),
            "",
            &root(),
            &j,
        )
    };

    let running = submit("lod=0&spice=behavioral");
    wait_status(&j, running, "running");
    // different query => different de-dup key => stays queued behind the running job
    let queued = submit("lod=0&spice=behavioral&x=1");
    // identical resubmission is de-duplicated, not double-queued
    let dup = route(
        &Method::Post,
        "/api/run?lod=0&spice=behavioral",
        &text,
        &root(),
        &j,
    );
    assert_eq!(body_json(&dup)["deduplicated"], true);

    let c = cancel(queued);
    assert_eq!(c.code, 200);
    assert_eq!(body_json(&c)["state"], "cancelled");
    assert_eq!(cancel(queued).code, 409, "double cancel of a finished job");

    let c = cancel(running);
    assert_eq!(c.code, 200);
    wait_status(&j, running, "cancelled");
    assert_eq!(cancel(running).code, 409);

    // unknown / malformed ids and wrong verbs
    assert_eq!(cancel(987_654).code, 404);
    for (m, p, code) in [
        (Method::Post, "/api/job/abc/cancel", 400),
        (Method::Post, "/api/job/-1/cancel", 400),
        (Method::Post, "/api/job/99999999999999999999/cancel", 400),
        (Method::Get, "/api/job/987654", 404),
        (Method::Get, "/api/job/1/cancel", 404),
        (Method::Post, "/api/job/1/nope", 404),
    ] {
        let r = route(&m, p, "", &root(), &j);
        assert_eq!(r.code, code, "{p}");
        assert_eq!(body_json(&r)["ok"], false, "{p}");
    }
    release.store(true, Ordering::SeqCst);
}

#[test]
fn archive_survives_partial_and_corrupt_run_dirs() {
    let tmp = std::env::temp_dir().join(format!("df_r3_runs_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let runs = tmp.join("runs");
    // truncated manifest, empty dir, manifest pointing at a missing file
    std::fs::create_dir_all(runs.join("part1")).unwrap();
    std::fs::write(
        runs.join("part1/manifest.json"),
        b"{\"run_id\":\"part1\",\"fi",
    )
    .unwrap();
    std::fs::create_dir_all(runs.join("empty1")).unwrap();
    std::fs::create_dir_all(runs.join("stage.tmp")).unwrap();
    let get = |p: &str| catch_unwind(AssertUnwindSafe(|| run_reply(&Method::Get, p, &runs)));

    let list = get("/api/runs").unwrap().expect("handled");
    assert_eq!(list.code, 200, "listing must tolerate broken dirs");
    for p in [
        "/api/run/part1",
        "/api/run/empty1",
        "/api/run/part1/files",
        "/api/run/part1/file/events.csv",
        "/api/run/part1/builtin/photopeak",
        "/api/run/missing",
    ] {
        let r = get(p).unwrap_or_else(|_| panic!("panic on {p}")).unwrap();
        assert!(
            (400..500).contains(&r.code) || r.code == 200,
            "{p} -> {}",
            r.code
        );
        assert_ne!(r.code, 500, "{p}");
        if r.code != 200 {
            assert_eq!(body_json(&r)["ok"], false, "{p}");
        }
    }
    assert_eq!(get("/api/run/missing").unwrap().unwrap().code, 404);
    assert_eq!(
        run_reply(&Method::Post, "/api/run/missing/pin", &runs)
            .unwrap()
            .code,
        404
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn calibration_and_user_compare_reject_bad_input_without_panic() {
    let j = blocking_jobs(Arc::new(AtomicBool::new(true)));
    let huge = "[".repeat(50_000);
    for p in [
        "/api/calib-fit",
        "/api/calib-holdout",
        "/api/calib-lab-scan",
        "/api/spectroscopy-analyze",
        "/api/user-compare",
        "/api/exp-compare",
        "/api/read-user-file",
        "/api/upload-file",
    ] {
        for body in ["", "{", "{not json", "null", "[]", "\u{0}", huge.as_str()] {
            let r = catch_unwind(AssertUnwindSafe(|| {
                route(&Method::Post, p, body, &root(), &j)
            }))
            .unwrap_or_else(|_| panic!("panic on {p} body {:?}", &body[..body.len().min(8)]));
            assert!((400..500).contains(&r.code), "{p} -> {}", r.code);
            assert_eq!(body_json(&r)["ok"], false, "{p}");
        }
    }
    // user-compare: unknown run id and traversal are refused, not 500
    let csv = std::fs::read_to_string(root().join("examples/user_measurement/synthetic_cs137.csv"))
        .unwrap();
    let setup = json!({"crystal":"LYSO","sensor":"SiPM","bias_v":29.5,"temperature_c":21});
    for run in ["../x", "no_such_run_id", "a/b"] {
        let b = json!({"file_name":"synthetic_cs137.csv","content":csv,"setup":setup,"run_id":run})
            .to_string();
        let r = route(&Method::Post, "/api/user-compare", &b, &root(), &j);
        assert!((400..500).contains(&r.code), "run_id {run:?} -> {}", r.code);
    }
    // a truncated user file (half a CSV row) must not panic either
    let half = &csv[..csv.len() / 2 + 3];
    let b = json!({"file_name":"half.csv","content":half,"setup":setup,"run_id":""}).to_string();
    let r = catch_unwind(AssertUnwindSafe(|| {
        route(&Method::Post, "/api/user-compare", &b, &root(), &j)
    }))
    .expect("no panic on truncated file");
    assert_ne!(r.code, 500);
}

/// R5: every `/api/<name>` the UI references must be a route the server knows
/// (browserless dead-link scan; the JS side is checked by `tools/ui_smoke.py`).
#[test]
fn every_ui_api_reference_has_a_server_route() {
    let server_src = [include_str!("main.rs"), include_str!("lib.rs")].concat();
    let mut missing = Vec::new();
    for f in ["app.js", "analysis.js", "fem.js"] {
        let js = std::fs::read_to_string(root().join("ui").join(f)).unwrap();
        let mut rest = js.as_str();
        while let Some(p) = rest.find("/api/") {
            let tail = &rest[p + 5..];
            let seg: String = tail
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            rest = tail;
            if seg.is_empty() {
                continue;
            }
            let known = server_src.contains(&format!("\"/api/{seg}\""))
                || server_src.contains(&format!("\"/api/{seg}/\""));
            if !known {
                missing.push(format!("{f}: /api/{seg}"));
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "UI references unknown routes: {missing:?}"
    );
}

#[test]
fn dataset_split_api_end_to_end_and_malformed_requests_via_route() {
    let tmp = std::env::temp_dir().join(format!("df_r3_mw2_split_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let j = blocking_jobs(Arc::new(AtomicBool::new(true)));

    let sim_x = [10.0, 20.0, 30.0, 40.0, 50.0];
    let sim_counts = [0.0, 50.0, 100.0, 50.0, 0.0];
    let csv_a = "energy [keV],counts\n10,0\n20,50\n30,100\n40,50\n50,0\n";
    let csv_b = "energy [keV],counts\n10,0\n20,45\n30,110\n40,45\n50,0\n";

    // 1. Calibration ("ayar") with file A
    let r1 = route(
        &Method::Post,
        "/api/exp-compare",
        &json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_a,
            "file_name": "set_a.csv",
            "normalization": "none",
            "dataset_role": "ayar"
        })
        .to_string(),
        &tmp,
        &j,
    );
    assert_eq!(r1.code, 200);
    let b1 = body_json(&r1);
    assert_eq!(b1["dataset_role_label"], "ayar");
    assert_eq!(b1["independent_validation"], false);
    assert!(b1["validation_label"].is_null());

    // 2. Validation ("sınama") with distinct file B -> "bağımsız sınama"
    let r2 = route(
        &Method::Post,
        "/api/exp-compare",
        &json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_b,
            "file_name": "set_b.csv",
            "normalization": "none",
            "dataset_role": "sınama"
        })
        .to_string(),
        &tmp,
        &j,
    );
    assert_eq!(r2.code, 200);
    let b2 = body_json(&r2);
    assert_eq!(b2["independent_validation"], true);
    assert_eq!(b2["validation_label"], "bağımsız sınama");
    assert_eq!(b2["leakage_detected"], false);

    // 3. Validation ("sınama") with same content as A -> warning + NOT "bağımsız sınama"
    let r3 = route(
        &Method::Post,
        "/api/exp-compare",
        &json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_a,
            "file_name": "copy_of_a.csv",
            "normalization": "none",
            "dataset_role": "sınama"
        })
        .to_string(),
        &tmp,
        &j,
    );
    assert_eq!(r3.code, 200);
    let b3 = body_json(&r3);
    assert_eq!(b3["independent_validation"], false);
    assert!(b3["validation_label"].is_null());
    assert_eq!(b3["leakage_detected"], true);
    assert!(!b3["warnings"].as_array().unwrap().is_empty());
    assert!(!b3["summary"].as_str().unwrap().contains("bağımsız sınama"));

    // 4. Malformed split requests return 400 with shared error_body shape and never panic
    for bad in [
        json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":csv_a,"dataset_role":"gecersiz"}),
        json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":csv_a,"dataset_role":""}),
        json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":csv_a,"dataset_role":"sınama","study_id":"../x"}),
        json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":csv_a,"dataset_role":"sınama","calibration_sha256s":["1234"]}),
    ] {
        let r = catch_unwind(AssertUnwindSafe(|| {
            route(
                &Method::Post,
                "/api/exp-compare",
                &bad.to_string(),
                &tmp,
                &j,
            )
        }))
        .expect("no panic on bad split request");
        assert_eq!(r.code, 400, "{bad}");
        let v = body_json(&r);
        assert_eq!(v["ok"], false, "{bad}");
        assert_eq!(v["kind"], "bad-request", "{bad}");
    }

    let _ = std::fs::remove_dir_all(&tmp);
}
