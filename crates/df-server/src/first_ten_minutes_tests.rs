//! KY.1 — end-to-end server verification of the First Ten Minutes manual (TR & EN):
//! 1. Open and validate the example project (`examples/lyso_sipm_tia.dfproj.json`)
//! 2. Compute and archive the study (`POST /api/run?lod=0&spice=behavioral` -> `GET /api/job/{id}`)
//! 3. Upload the explicitly synthetic example measurement (`synthetic_cs137.csv`)
//! 4. Compare the measurement against the archived run (`POST /api/user-compare`)
//! 5. Compute and read the uncertainty budget (`POST /api/uncertainty-budget`)
//! 6. Export comparison reports (`POST /api/comparison-report` JSON/HTML) and run reports
//!    (`GET /api/run/{id}/report`, `/report.md`, `/report.png`, `/export.zip`)
//!
//! Plus all five common mistakes documented in the manual, and a drift guard asserting that
//! every tested command, endpoint, file path, synthetic marker, and JSON field name appears
//! verbatim in both `docs/manual/ilk-on-dakika.md` and `docs/manual/en/first-ten-minutes.md`.

use super::*;
use std::fs;

const MANUAL_TR_REL: &str = "docs/manual/ilk-on-dakika.md";
const MANUAL_EN_REL: &str = "docs/manual/en/first-ten-minutes.md";

const EXAMPLE_PROJECT_NAME: &str = "lyso_sipm_tia.dfproj.json";
const EXAMPLE_PROJECT_PATH: &str = "examples/lyso_sipm_tia.dfproj.json";
const SYNTHETIC_MEAS_NAME: &str = "synthetic_cs137.csv";
const SYNTHETIC_MEAS_PATH: &str = "examples/user_measurement/synthetic_cs137.csv";
const SYNTHETIC_FILE_MARKER: &str = "# SYNTHETIC EXAMPLE - NOT A MEASUREMENT (olcum degil)";
const SYNTHETIC_REPORT_LABEL: &str = "ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data";
const COMPARISON_SCHEMA: &str = "detforge.comparison.report/v1";

const GUIDE_COMMANDS: &[&str] = &[
    "df-server --port 7878",
    "df-studio serve --port 7878",
    "http://127.0.0.1:7878",
    "df-studio validate examples/lyso_sipm_tia.dfproj.json",
    "df-studio run examples/lyso_sipm_tia.dfproj.json --lod 0 --spice behavioral --archive",
    "df-studio report",
    "df-studio export",
];

const GUIDE_ENDPOINTS: &[&str] = &[
    "GET /api/health",
    "GET /api/examples",
    "POST /api/load-project",
    "POST /api/validate",
    "POST /api/run?lod=0&spice=behavioral",
    "GET /api/job/{id}",
    "GET /api/runs",
    "GET /api/file-types",
    "POST /api/user-compare",
    "POST /api/exp-compare",
    "POST /api/uncertainty-budget",
    "POST /api/comparison-report",
    "GET /api/run/{id}/report",
    "GET /api/run/{id}/report.md",
    "GET /api/run/{id}/report.png",
    "GET /api/run/{id}/export.zip",
    "POST /api/upload-file",
];

const GUIDE_FIELD_NAMES: &[&str] = &[
    "resolved_parameters",
    "job_id",
    "status",
    "run_id",
    "mean_mv",
    "resolution_pct",
    "peak_region_counts",
    "mean_charge_pc",
    "baseline_noise_rms_mv",
    "sensor_operating_point",
    "file_name",
    "content",
    "setup",
    "crystal",
    "sensor",
    "bias_v",
    "temperature_c",
    "electronics",
    "normalization",
    "align_photopeak",
    "dataset_role",
    "study_id",
    "gate",
    "synthetic",
    "independent_validation",
    "validation_label",
    "leakage_detected",
    "chi2_ndf",
    "ks_d",
    "ks_p",
    "d_position",
    "d_fwhm",
    "d_resolution_pp",
    "comparison_report",
    "observable",
    "model",
    "resolution_budget",
    "total_resolution_pct",
    "photopeak_mv",
    "sensor_gain",
    "excess_noise_factor",
    "statistical_counts",
    "sampling",
    "n_samples",
    "rho",
    "parameters",
    "source",
    "total_sigma",
    "ci68",
    "ci95",
    "sobol_first",
    "sobol_total",
    "share_of_total_pct",
    "dominant_contributor",
    "source_was_assumed",
    "assumption_count",
    "unspecified_source_count",
    "format",
    "provenance",
    "project_sha256",
    "project_hash_ok",
    "has_png",
    "warnings",
];

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_library_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create temp library dir");
    for entry in fs::read_dir(src).expect("read library dir").flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("user") {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_library_tree(&from, &to);
        } else if from.is_file() {
            fs::copy(&from, &to).expect("copy library file");
        }
    }
}

/// Isolated temporary workspace under `std::env::temp_dir()` cleaned up on drop so server
/// tests never mutate `runs/`, `cache/`, `library/user_projects/`, or `calibration/results/`.
struct TempWorkspace {
    path: PathBuf,
}

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!("df_ky1_{tag}_{}_{}", std::process::id(), seq);
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("examples/user_measurement")).expect("create temp examples");
        copy_library_tree(&repo_root().join("library"), &path.join("library"));
        fs::copy(
            repo_root().join(EXAMPLE_PROJECT_PATH),
            path.join(EXAMPLE_PROJECT_PATH),
        )
        .expect("copy example project");
        fs::copy(
            repo_root().join(SYNTHETIC_MEAS_PATH),
            path.join(SYNTHETIC_MEAS_PATH),
        )
        .expect("copy synthetic measurement");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        df_server::invalidate_catalog_cache_for(&self.path);
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn get_req(path: &str, root: &Path, jobs: &Queues) -> Reply {
    route(&Method::Get, path, "", root, jobs)
}

fn post_req(path: &str, body: &str, root: &Path, jobs: &Queues) -> Reply {
    route(&Method::Post, path, body, root, jobs)
}

fn assert_status(reply: &Reply, code: u16) {
    assert_eq!(reply.code, code, "{}", String::from_utf8_lossy(&reply.body));
}

fn parse_json(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body).unwrap_or_else(|e| {
        panic!(
            "expected JSON body (HTTP {}): {e}; raw={}",
            reply.code,
            String::from_utf8_lossy(&reply.body)
        )
    })
}

fn real_study_queues(ws: &Path) -> Queues {
    let cache = ws.join("cache");
    let runs = ws.join("runs");
    Queues::studies_only(JobManager::new(
        orchestrator_runner(ws.to_path_buf(), cache, ArchiveConfig::new(runs)),
        20,
    ))
}

#[test]
fn first_ten_minutes_end_to_end_workflow_and_five_mistakes() {
    let ws = TempWorkspace::new("walkthrough");
    let root = ws.path();
    let jobs = real_study_queues(root);

    // Health check
    let health = get_req("/api/health", root, &jobs);
    assert_status(&health, 200);
    assert_eq!(parse_json(&health)["ok"], true);

    // Step 1: list, open, and validate the example project
    let examples = get_req("/api/examples", root, &jobs);
    assert_status(&examples, 200);
    let example_list = parse_json(&examples);
    let has_example = example_list["examples"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e.as_str() == Some(EXAMPLE_PROJECT_NAME));
    assert!(has_example);

    let load_body = json!({ "path": EXAMPLE_PROJECT_PATH }).to_string();
    let loaded = post_req("/api/load-project", &load_body, root, &jobs);
    assert_status(&loaded, 200);
    let project_val = parse_json(&loaded)["project"].clone();
    assert!(project_val.is_object());
    let project_text = project_val.to_string();

    let validated = post_req("/api/validate", &project_text, root, &jobs);
    assert_status(&validated, 200);
    let val_json = parse_json(&validated);
    assert_eq!(val_json["ok"], true);
    let resolved = val_json["resolved_parameters"].as_object().unwrap();
    for key in ["E_gamma", "L_scint", "V_bias", "R_f", "BW_tia", "T_op"] {
        assert!(resolved.contains_key(key), "missing parameter {key}");
    }

    // Step 2: compute and archive the study via POST /api/run?lod=0&spice=behavioral
    let run_url = "/api/run?lod=0&spice=behavioral";
    let submitted = post_req(run_url, &project_text, root, &jobs);
    assert_status(&submitted, 202);
    let job_id = parse_json(&submitted)["job_id"].as_u64().unwrap();

    let t0 = Instant::now();
    let done = loop {
        let poll = get_req(&format!("/api/job/{job_id}"), root, &jobs);
        assert_status(&poll, 200);
        let snap = parse_json(&poll);
        match snap["status"].as_str().unwrap() {
            "done" => break snap,
            "error" | "cancelled" => panic!("study job failed: {snap}"),
            _ => {
                assert!(t0.elapsed() < Duration::from_secs(60), "timeout: {snap}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    let result = &done["result"];
    let run_id = result["run_id"].as_str().expect("archived run_id");
    assert!(!run_id.is_empty());

    let runs_reply = get_req("/api/runs", root, &jobs);
    assert_status(&runs_reply, 200);
    let runs_json = parse_json(&runs_reply);
    let has_run = runs_json["runs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["run_id"].as_str() == Some(run_id));
    assert!(has_run);

    let analysis = &result["report"]["analysis"];
    let fit = &analysis["mca"]["fit"];
    let mean_mv = fit["mean_mv"].as_f64().expect("mean_mv");
    let resolution_pct = fit["resolution_pct"].as_f64().expect("resolution_pct");
    let peak_counts = fit["peak_region_counts"].as_u64().expect("peak_counts");
    let mean_charge_pc = analysis["mean_charge_pc"].as_f64().expect("charge");
    let noise_mv = analysis["baseline_noise_rms_mv"].as_f64().expect("noise");
    let gain = result["report"]["sensor_operating_point"]["gain"]
        .as_f64()
        .expect("gain");
    assert!(mean_mv > 0.0 && resolution_pct > 0.0 && peak_counts > 0);
    assert!(mean_charge_pc > 0.0 && gain >= 1.0);

    // Step 3: verify supported file types and synthetic marker on the example measurement
    let ft_reply = get_req("/api/file-types", root, &jobs);
    assert_status(&ft_reply, 200);
    let ft_json = parse_json(&ft_reply);
    let has_synth = ft_json["types"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["example"].as_str() == Some(SYNTHETIC_MEAS_PATH));
    assert!(has_synth);

    let meas_csv = fs::read_to_string(root.join(SYNTHETIC_MEAS_PATH)).unwrap();
    let first_line = meas_csv.lines().next().unwrap_or("");
    assert_eq!(first_line, SYNTHETIC_FILE_MARKER);

    let setup = json!({
        "crystal": "LYSO 3x3x20 mm",
        "sensor": "Hamamatsu S14160-3015PS",
        "bias_v": 42.0,
        "temperature_c": 25.0,
        "electronics": "Fast TIA"
    });

    // Read-only gate check (run_id == "") writes nothing and detects synthetic tag
    let gate_req = json!({
        "file_name": SYNTHETIC_MEAS_NAME,
        "content": meas_csv,
        "setup": setup,
        "run_id": "",
        "dataset_role": "sınama"
    })
    .to_string();
    let gate_reply = post_req("/api/user-compare", &gate_req, root, &jobs);
    assert_status(&gate_reply, 200);
    let gate_json = parse_json(&gate_reply);
    assert_eq!(gate_json["gate"]["open"], true);
    assert_eq!(gate_json["synthetic"], true);
    assert_eq!(gate_json["label"], SYNTHETIC_REPORT_LABEL);
    assert!(gate_json["comparison"].is_null());

    // Step 4: compare synthetic measurement against archived run
    let cmp_req = json!({
        "file_name": SYNTHETIC_MEAS_NAME,
        "content": meas_csv,
        "setup": setup,
        "run_id": run_id,
        "normalization": "area",
        "align_photopeak": true,
        "dataset_role": "sınama",
        "study_id": "first_10_min"
    })
    .to_string();
    let cmp_reply = post_req("/api/user-compare", &cmp_req, root, &jobs);
    assert_status(&cmp_reply, 200);
    let cmp_json = parse_json(&cmp_reply);
    assert_eq!(cmp_json["gate"]["open"], true);
    assert_eq!(cmp_json["synthetic"], true);
    assert_eq!(cmp_json["label"], SYNTHETIC_REPORT_LABEL);
    assert_eq!(cmp_json["independent_validation"], false);
    assert!(cmp_json["validation_label"].is_null());
    assert_eq!(cmp_json["leakage_detected"], false);
    let cmp = &cmp_json["comparison"];
    assert!(cmp["chi2_ndf"].as_f64().is_some_and(f64::is_finite));
    assert!(cmp["ks_d"].as_f64().is_some_and(f64::is_finite));
    assert!(cmp["ks_p"].as_f64().is_some_and(f64::is_finite));
    assert!(cmp["d_position"].as_f64().is_some_and(f64::is_finite));
    assert!(cmp["d_fwhm"].as_f64().is_some_and(f64::is_finite));
    assert!(cmp["d_resolution_pp"].as_f64().is_some_and(f64::is_finite));
    let comparison_report = cmp_json["comparison_report"].clone();
    assert_eq!(comparison_report["schema"], COMPARISON_SCHEMA);

    // Step 5: compute and inspect the uncertainty budget from Step 2 outputs
    let uq_req = json!({
        "observable": "energy_fwhm",
        "model": "resolution_budget",
        "sampling": "sobol",
        "n_samples": 1024,
        "seed": 2026,
        "rho": 0.0,
        "statistical_counts": peak_counts,
        "resolution_budget": {
            "total_resolution_pct": resolution_pct,
            "photopeak_mv": mean_mv,
            "baseline_noise_rms_mv": noise_mv,
            "mean_charge_pc": mean_charge_pc,
            "sensor_gain": gain,
            "excess_noise_factor": 1.05
        },
        "parameters": [
            {
                "name": "sensor_gain",
                "nominal": gain,
                "sigma": gain * 0.05,
                "distribution": "normal",
                "source": "datasheet"
            },
            {
                "name": "mean_charge_pc",
                "unit": "pC",
                "nominal": mean_charge_pc,
                "half_width": mean_charge_pc * 0.03,
                "distribution": "uniform",
                "source": "user"
            },
            {
                "name": "excess_noise_factor",
                "nominal": 1.05,
                "half_width": 0.05,
                "distribution": "triangular"
            }
        ]
    })
    .to_string();
    let uq_reply = post_req("/api/uncertainty-budget", &uq_req, root, &jobs);
    assert_status(&uq_reply, 200);
    let uq_json = parse_json(&uq_reply);
    assert_eq!(uq_json["observable"], "energy_fwhm");
    assert!(uq_json["total_sigma"].as_f64().is_some_and(|v| v > 0.0));
    let ci68 = uq_json["ci68"].as_array().unwrap();
    let ci95 = uq_json["ci95"].as_array().unwrap();
    assert_eq!(ci68.len(), 2);
    assert_eq!(ci95.len(), 2);
    assert!(ci95[0].as_f64().unwrap() <= ci68[0].as_f64().unwrap());
    assert!(ci68[1].as_f64().unwrap() <= ci95[1].as_f64().unwrap());
    let uq_params = uq_json["parameters"].as_array().unwrap();
    assert_eq!(uq_params.len(), 3);
    let st0 = uq_params[0]["sobol_total"].as_f64().unwrap();
    let st1 = uq_params[1]["sobol_total"].as_f64().unwrap();
    assert!(st0 >= st1);
    let s1 = uq_params[0]["sobol_first"].as_f64();
    let share = uq_params[0]["share_of_total_pct"].as_f64();
    assert!(s1.is_some_and(f64::is_finite));
    assert!(share.is_some_and(f64::is_finite));
    let dom = uq_json["dominant_contributor"].as_str().unwrap_or("");
    assert!(!dom.is_empty());
    assert_eq!(uq_json["assumption_count"], 1);
    assert_eq!(uq_json["unspecified_source_count"], 1);
    let has_assumed = uq_params.iter().any(|p| {
        p["name"] == "excess_noise_factor"
            && p["distribution"] == "triangular"
            && p["source_was_assumed"] == true
    });
    assert!(has_assumed);
    let has_pow2_or_clamp_warn = uq_json
        .get("warnings")
        .and_then(Value::as_array)
        .is_some_and(|ws| {
            ws.iter()
                .filter_map(Value::as_str)
                .any(|w| w.contains("power-of-two") || w.contains("clamping"))
        });
    assert!(!has_pow2_or_clamp_warn);

    // Step 6A: export comparison reports (JSON & script-free HTML)
    let exp_json_req = json!({
        "format": "json",
        "report": comparison_report
    })
    .to_string();
    let exp_json = post_req("/api/comparison-report", &exp_json_req, root, &jobs);
    assert_status(&exp_json, 200);
    let exported_json = parse_json(&exp_json);
    assert_eq!(exported_json["schema"], COMPARISON_SCHEMA);
    assert_eq!(exported_json["synthetic"], true);
    assert_eq!(exported_json["synthetic_label"], SYNTHETIC_REPORT_LABEL);

    let exp_html_req = json!({
        "format": "html",
        "report": comparison_report
    })
    .to_string();
    let exp_html = post_req("/api/comparison-report", &exp_html_req, root, &jobs);
    assert_status(&exp_html, 200);
    let html_text = String::from_utf8(exp_html.body).unwrap();
    assert!(html_text.contains("<!DOCTYPE html>"));
    assert!(html_text.contains("NOT A MEASUREMENT"));
    assert!(!html_text.to_ascii_lowercase().contains("<script"));

    // Step 6B: export archived simulation run reports (JSON, Markdown, PNG, ZIP)
    let run_rep = get_req(&format!("/api/run/{run_id}/report"), root, &jobs);
    assert_status(&run_rep, 200);
    let run_rep_json = parse_json(&run_rep);
    assert_eq!(run_rep_json["provenance"]["project_hash_ok"], true);
    let sha = run_rep_json["provenance"]["project_sha256"].as_str();
    assert!(sha.is_some_and(|h| h.len() == 64));
    assert_eq!(run_rep_json["has_png"], true);

    let run_md = get_req(&format!("/api/run/{run_id}/report.md"), root, &jobs);
    assert_status(&run_md, 200);
    assert_eq!(run_md.ctype, "text/markdown; charset=utf-8");
    assert!(!run_md.body.is_empty());

    let run_png = get_req(&format!("/api/run/{run_id}/report.png"), root, &jobs);
    assert_status(&run_png, 200);
    assert_eq!(run_png.ctype, "image/png");
    assert!(run_png.body.starts_with(b"\x89PNG\r\n\x1a\n"));

    let run_zip = get_req(&format!("/api/run/{run_id}/export.zip"), root, &jobs);
    assert_status(&run_zip, 200);
    assert_eq!(run_zip.ctype, "application/zip");
    let zip_file = run_zip.file.expect("zip file body");
    let zip_bytes = fs::read(&zip_file.path).unwrap();
    assert!(zip_bytes.starts_with(b"PK\x03\x04"));
    let _ = fs::remove_file(&zip_file.path);

    // --- Five common mistakes verified against the live server router ---

    // Mistake 1: missing sensor + Kelvin temperature (298.15) keeps comparison gate closed
    let bad_gate_req = json!({
        "file_name": SYNTHETIC_MEAS_NAME,
        "content": meas_csv,
        "setup": {
            "crystal": "LYSO 3x3x20 mm",
            "bias_v": 42.0,
            "temperature_c": 298.15
        },
        "run_id": run_id
    })
    .to_string();
    let bad_gate = post_req("/api/user-compare", &bad_gate_req, root, &jobs);
    assert_status(&bad_gate, 200);
    let bad_gate_json = parse_json(&bad_gate);
    assert_eq!(bad_gate_json["gate"]["open"], false);
    assert!(bad_gate_json["comparison"].is_null());
    let reasons: Vec<&str> = bad_gate_json["gate"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(reasons.iter().any(|r| r.contains("setup.sensor")));
    assert!(reasons.iter().any(|r| r.contains("setup.temperature_c")));

    // Mistake 2: unsupported extensions (.gdml on /api/upload-file, .xls on /api/user-compare)
    let bad_upload_req = json!({
        "filename": "model.gdml",
        "content_base64": "YWJj"
    })
    .to_string();
    let bad_upload = post_req("/api/upload-file", &bad_upload_req, root, &jobs);
    assert_status(&bad_upload, 400);
    let upload_err = String::from_utf8_lossy(&bad_upload.body);
    assert!(upload_err.contains("Desteklenmeyen dosya türü"));

    let bad_ext_req = json!({
        "file_name": "spectrum.xls",
        "content": "energy,counts\n1,10\n",
        "setup": setup,
        "run_id": ""
    })
    .to_string();
    let bad_ext = post_req("/api/user-compare", &bad_ext_req, root, &jobs);
    assert_status(&bad_ext, 400);
    let ext_err = String::from_utf8_lossy(&bad_ext.body);
    assert!(ext_err.contains("unsupported file type"));

    // Mistake 3: reusing identical bytes across calibration ("ayar") and validation ("sınama")
    let sim_x = [10.0, 20.0, 30.0, 40.0, 50.0];
    let sim_counts = [5.0, 40.0, 100.0, 40.0, 5.0];
    let lab_csv = "energy [keV],counts\n10,6\n20,38\n30,104\n40,39\n50,4\n";
    let cal_req = json!({
        "sim_x": sim_x,
        "sim_counts": sim_counts,
        "exp_text": lab_csv,
        "file_name": "lab_calib.csv",
        "normalization": "none",
        "dataset_role": "ayar",
        "study_id": "first_10_min"
    })
    .to_string();
    let cal_res = post_req("/api/exp-compare", &cal_req, root, &jobs);
    assert_status(&cal_res, 200);

    let leak_req = json!({
        "sim_x": sim_x,
        "sim_counts": sim_counts,
        "exp_text": lab_csv,
        "file_name": "lab_renamed.csv",
        "normalization": "none",
        "dataset_role": "sınama",
        "study_id": "first_10_min"
    })
    .to_string();
    let leak_res = post_req("/api/exp-compare", &leak_req, root, &jobs);
    assert_status(&leak_res, 200);
    let leak_json = parse_json(&leak_res);
    assert_eq!(leak_json["leakage_detected"], true);
    assert_eq!(leak_json["independent_validation"], false);
    assert!(leak_json["validation_label"].is_null());
    assert!(!leak_json["warnings"].as_array().unwrap().is_empty());

    // Mistake 4: non-power-of-two Sobol n_samples warns; negative resolution is HTTP 400
    let np2_req = json!({
        "observable": "energy_fwhm",
        "model": "resolution_budget",
        "sampling": "sobol",
        "n_samples": 500,
        "seed": 2026,
        "rho": 0.0,
        "resolution_budget": {
            "total_resolution_pct": resolution_pct,
            "photopeak_mv": mean_mv,
            "baseline_noise_rms_mv": noise_mv,
            "mean_charge_pc": mean_charge_pc,
            "sensor_gain": gain,
            "excess_noise_factor": 1.05
        },
        "parameters": [
            {
                "name": "sensor_gain",
                "nominal": gain,
                "sigma": gain * 0.05,
                "distribution": "normal",
                "source": "datasheet"
            }
        ]
    })
    .to_string();
    let np2_res = post_req("/api/uncertainty-budget", &np2_req, root, &jobs);
    assert_status(&np2_res, 200);
    let np2_json = parse_json(&np2_res);
    let np2_warned = np2_json["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .any(|w| w.contains("power-of-two"));
    assert!(np2_warned);

    let neg_uq_req = json!({
        "observable": "energy_fwhm",
        "model": "resolution_budget",
        "sampling": "sobol",
        "n_samples": 256,
        "resolution_budget": {
            "total_resolution_pct": -5.0,
            "photopeak_mv": mean_mv,
            "baseline_noise_rms_mv": noise_mv,
            "mean_charge_pc": mean_charge_pc,
            "sensor_gain": gain,
            "excess_noise_factor": 1.05
        },
        "parameters": []
    })
    .to_string();
    let neg_uq = post_req("/api/uncertainty-budget", &neg_uq_req, root, &jobs);
    assert_status(&neg_uq, 400);
    let neg_err = String::from_utf8_lossy(&neg_uq.body);
    assert!(neg_err.contains("total_resolution_pct"));

    // Mistake 5: bad/missing run_id and tampered comparison_report rejected
    let bad_run_req = json!({
        "file_name": SYNTHETIC_MEAS_NAME,
        "content": meas_csv,
        "setup": setup,
        "run_id": "../bad"
    })
    .to_string();
    assert_status(
        &post_req("/api/user-compare", &bad_run_req, root, &jobs),
        400,
    );
    assert_status(&get_req("/api/run/no_such_run/report", root, &jobs), 404);

    let mut tampered = comparison_report;
    let orig_chi2 = tampered["metrics"]["chi2"].as_f64().unwrap_or(0.0);
    tampered["metrics"]["chi2"] = json!(orig_chi2 + 123.45);
    let tampered_req = json!({
        "format": "json",
        "report": tampered
    })
    .to_string();
    let tampered_res = post_req("/api/comparison-report", &tampered_req, root, &jobs);
    assert_status(&tampered_res, 400);
    let tampered_err = String::from_utf8_lossy(&tampered_res.body);
    assert!(tampered_err.contains("integrity check"));
}

#[test]
fn first_ten_minutes_manuals_match_tested_commands_and_fields() {
    let root = repo_root();
    let tr_manual = fs::read_to_string(root.join(MANUAL_TR_REL)).expect("read TR manual");
    let en_manual = fs::read_to_string(root.join(MANUAL_EN_REL)).expect("read EN manual");

    for (lang, text) in [("TR", &tr_manual), ("EN", &en_manual)] {
        for token in [
            EXAMPLE_PROJECT_PATH,
            SYNTHETIC_MEAS_PATH,
            SYNTHETIC_FILE_MARKER,
            SYNTHETIC_REPORT_LABEL,
            COMPARISON_SCHEMA,
        ] {
            assert!(text.contains(token), "{lang} manual missing '{token}'");
        }
        for cmd in GUIDE_COMMANDS {
            assert!(text.contains(cmd), "{lang} manual missing command '{cmd}'");
        }
        for ep in GUIDE_ENDPOINTS {
            assert!(text.contains(ep), "{lang} manual missing endpoint '{ep}'");
        }
        for field in GUIDE_FIELD_NAMES {
            assert!(
                text.contains(field),
                "{lang} manual missing field '{field}'"
            );
        }
    }

    // Indexes link to both guides
    let tr_index = fs::read_to_string(root.join("docs/manual/README.md")).unwrap();
    let en_index = fs::read_to_string(root.join("docs/manual/en/README.md")).unwrap();
    assert!(tr_index.contains("ilk-on-dakika.md"));
    assert!(en_index.contains("first-ten-minutes.md"));
}

/// Extracts the JSON code fence documenting `POST /api/uncertainty-budget` in Step 5.
fn extract_step5_uq_json(manual_text: &str) -> Value {
    let marker = "POST /api/uncertainty-budget";
    let start = manual_text
        .find(marker)
        .expect("manual must document POST /api/uncertainty-budget");
    let after_marker = &manual_text[start..];
    let fence = "```json";
    let fence_pos = after_marker
        .find(fence)
        .expect("Step 5 must contain a ```json block");
    let after_fence = &after_marker[fence_pos + fence.len()..];
    let end_pos = after_fence
        .find("```")
        .expect("Step 5 JSON fence must be closed");
    let raw_json = after_fence[..end_pos].trim();
    serde_json::from_str(raw_json).expect("Step 5 JSON block must parse cleanly")
}

#[test]
fn first_ten_minutes_manuals_step5_json_respects_enf_lower_bound_without_clamping() {
    let root = repo_root();
    let ws = TempWorkspace::new("step5_manual");
    let jobs = real_study_queues(ws.path());

    for (lang, rel) in [("TR", MANUAL_TR_REL), ("EN", MANUAL_EN_REL)] {
        let manual = fs::read_to_string(root.join(rel)).expect("read manual");
        let payload = extract_step5_uq_json(&manual);

        let params = payload["parameters"]
            .as_array()
            .expect("Step 5 parameters array");
        let enf = params
            .iter()
            .find(|p| p["name"] == "excess_noise_factor")
            .expect("Step 5 must include excess_noise_factor");
        let dist = enf["distribution"].as_str().expect("ENF distribution");
        assert!(
            matches!(dist, "triangular" | "uniform"),
            "{lang} Step 5 ENF should use a bounded distribution, got {dist}"
        );
        let nominal = enf["nominal"].as_f64().expect("ENF nominal");
        let half_width = enf["half_width"].as_f64().expect("ENF half_width");
        assert!(
            nominal - half_width >= 1.0,
            "{lang} Step 5 ENF support lower bound ({nominal} - {half_width}) must stay >= 1.0"
        );
        assert!(
            enf.get("source").is_none(),
            "{lang} Step 5 ENF should omit source to demonstrate auto-assumption tagging"
        );

        let reply = post_req(
            "/api/uncertainty-budget",
            &payload.to_string(),
            ws.path(),
            &jobs,
        );
        assert_status(&reply, 200);
        let resp = parse_json(&reply);
        assert_eq!(resp["observable"], "energy_fwhm");
        assert!(resp["total_sigma"].as_f64().is_some_and(|v| v > 0.0));
        let has_clamp_or_pow2_warn =
            resp.get("warnings")
                .and_then(Value::as_array)
                .is_some_and(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .any(|w| w.contains("clamping") || w.contains("power-of-two"))
                });
        assert!(
            !has_clamp_or_pow2_warn,
            "{lang} Step 5 manual payload emitted unexpected warning: {:?}",
            resp.get("warnings")
        );
    }
}
