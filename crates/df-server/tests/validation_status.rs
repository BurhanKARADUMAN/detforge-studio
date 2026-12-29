//! Integration tests for `GET /api/validation-status` (YN.3).
//!
//! Verifies:
//! - read-only HTTP semantics (`GET` returns 200, mutating methods rejected, zero disk writes)
//! - honest reporting of `FAIL`, `NOT_EVALUATED`, `UNREADABLE`, and `PASS`
//! - default sort order places `FAIL` and `NOT_EVALUATED` above `PASS`
//! - separation of calibration data vs independent validation
//! - missing or corrupt JSON files report `UNREADABLE` ("okunamadı") and NEVER count as `PASS`
//! - no overall pass percentage is exposed anywhere in the JSON response

use df_server::validation_status::VALIDATION_STATUS_SCHEMA;
use df_server::workbench_route;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "df_valst_it_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.filter_map(Result::ok) {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                let rel = p.strip_prefix(root).unwrap().to_path_buf();
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    out
}

fn get_status_json(root: &Path) -> Value {
    let resp = workbench_route("GET", "/api/validation-status", b"", root)
        .expect("GET /api/validation-status must be routed");
    assert_eq!(resp.code, 200);
    assert_eq!(resp.content_type, "application/json; charset=utf-8");
    serde_json::from_slice(&resp.body).expect("valid JSON response")
}

#[test]
fn get_validation_status_returns_honest_sorted_report_without_pass_pct() {
    let v = get_status_json(&repo_root());
    assert_eq!(v["schema"].as_str(), Some(VALIDATION_STATUS_SCHEMA));
    assert_eq!(v["read_only"].as_bool(), Some(true));

    let fail = v["counts"]["fail"].as_u64().unwrap();
    let not_eval = v["counts"]["not_evaluated"].as_u64().unwrap();
    let unreadable = v["counts"]["unreadable"].as_u64().unwrap();
    let pass = v["counts"]["pass"].as_u64().unwrap();
    let total = v["counts"]["total"].as_u64().unwrap();
    assert!(
        fail >= 5,
        "known fails (c, d, h, ks9, tm19) must be visible"
    );
    assert!(
        not_eval >= 2,
        "known NOT_EVALUATED (w2, tm17) must be visible"
    );
    assert_eq!(unreadable, 0, "repo JSON files must be readable");
    assert!(pass >= 1);
    assert_eq!(total, fail + not_eval + unreadable + pass);

    // Must separate calibration data from independent validation
    assert!(
        v["split_counts"]["independent_validation"]
            .as_u64()
            .unwrap()
            >= 1
    );
    assert!(v["split_counts"]["calibration_data"].as_u64().unwrap() >= 1);

    // Default order: FAIL (0) <= NOT_EVALUATED (1) <= UNREADABLE (2) <= PASS (3)
    let entries = v["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, total);
    let rank = |s: &str| match s {
        "FAIL" => 0u8,
        "NOT_EVALUATED" => 1,
        "UNREADABLE" => 2,
        "PASS" => 3,
        other => panic!("unexpected verdict: {other}"),
    };
    let mut prev_rank = 0u8;
    for e in entries {
        let r = rank(e["verdict"].as_str().unwrap());
        assert!(r >= prev_rank, "entries must stay sorted by verdict rank");
        prev_rank = r;
    }

    // Verify required fields on representative benchmarks
    let by_id = |id: &str| {
        entries
            .iter()
            .find(|e| e["id"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("missing entry {id}"))
    };
    let c = by_id("c_sipm_noise_open_data");
    assert_eq!(c["verdict"], "FAIL");
    assert_eq!(c["data_split"], "calibration_data");
    assert!(!c["dois"].as_array().unwrap().is_empty());
    assert!(!c["criterion"].as_str().unwrap().is_empty());
    assert!(!c["result"].as_str().unwrap().is_empty());

    let d = by_id("d_cs137_resolution");
    assert_eq!(d["verdict"], "FAIL");
    assert_eq!(d["blind_status"], "mixed_blind_post_hoc");
    assert_eq!(d["data_split"], "mixed_calib_and_holdout");

    let w_ne = by_id("w_radiation_aging_not_evaluated");
    assert_eq!(w_ne["verdict"], "NOT_EVALUATED");

    // KS.9 / KS.10 (4th blind timing test): FAIL, Blind, IndependentValidation
    let ks9 = by_id("ks9_fastic_ctr");
    assert_eq!(ks9["verdict"], "FAIL");
    assert_eq!(ks9["readable"], true);
    assert_eq!(ks9["blind_status"], "blind");
    assert_eq!(ks9["data_split"], "independent_validation");
    assert_eq!(ks9["source_file"], "validation/ks9/comparison_ks9.json");
    assert!(ks9["result"].as_str().unwrap().contains("13.96%"));
    assert!(ks9["result"].as_str().unwrap().contains("28.31%"));

    // TM.17 (RealSurface 2.2 DAVIS screening): BULUNAMADI -> NOT_EVALUATED, NotBlindPostHoc
    let tm17 = by_id("tm17_davis_realsurface");
    assert_eq!(tm17["verdict"], "NOT_EVALUATED");
    assert_eq!(tm17["readable"], true);
    assert_eq!(tm17["blind_status"], "not_blind_post_hoc");
    assert!(tm17["result"].as_str().unwrap().contains("BULUNAMADI"));

    // TM.19 (Frank-Tamm Cherenkov BGO): FAIL, NotBlindPostHoc
    let tm19 = by_id("tm19_cherenkov_bgo");
    assert_eq!(tm19["verdict"], "FAIL");
    assert_eq!(tm19["readable"], true);
    assert_eq!(tm19["blind_status"], "not_blind_post_hoc");
    assert!(tm19["dois"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x.as_str() == Some("10.1109/trpms.2024.3518479")));

    // No pass percentage anywhere in JSON
    let raw = serde_json::to_string(&v).unwrap().to_ascii_lowercase();
    for forbidden in [
        "pass_pct",
        "pass_rate",
        "success_pct",
        "success_rate",
        "overall_pct",
    ] {
        assert!(!raw.contains(forbidden), "forbidden metric {forbidden}");
    }
}

#[test]
fn validation_status_endpoint_is_strictly_read_only() {
    let tmp = temp_dir("readonly");
    fs::create_dir_all(tmp.join("validation/results")).unwrap();
    fs::write(
        tmp.join("validation/results/run_all_summary.json"),
        serde_json::json!({
            "results": [
                { "id": "demo_pass", "verdict": "PASS", "metrics": { "ok": true } }
            ]
        })
        .to_string(),
    )
    .unwrap();

    // Non-GET methods must not be handled by this read-only endpoint
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        assert!(
            workbench_route(method, "/api/validation-status", b"{}", &tmp).is_none(),
            "{method} /api/validation-status must be rejected"
        );
    }

    let before = snapshot_tree(&tmp);
    let v = get_status_json(&tmp);
    let after = snapshot_tree(&tmp);
    assert_eq!(
        before, after,
        "GET /api/validation-status must not mutate disk"
    );
    assert_eq!(v["counts"]["pass"], 1);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn corrupt_and_missing_json_files_report_unreadable_and_never_pass() {
    // 1. Missing validation/ folder entirely
    let tmp_empty = temp_dir("missing_all");
    let v_empty = get_status_json(&tmp_empty);
    assert_eq!(v_empty["counts"]["pass"], 0);
    assert_eq!(v_empty["counts"]["unreadable"], 1);
    let e0 = &v_empty["entries"][0];
    assert_eq!(e0["verdict"], "UNREADABLE");
    assert_eq!(e0["readable"], false);
    assert!(e0["result"].as_str().unwrap().contains("okunamadı"));
    let _ = fs::remove_dir_all(&tmp_empty);

    // 2. Corrupt run_all_summary.json (bad schema: results is not an array)
    let tmp_schema = temp_dir("bad_schema");
    fs::create_dir_all(tmp_schema.join("validation/results")).unwrap();
    fs::write(
        tmp_schema.join("validation/results/run_all_summary.json"),
        r#"{"results": "not_an_array"}"#,
    )
    .unwrap();
    let v_schema = get_status_json(&tmp_schema);
    assert_eq!(v_schema["counts"]["pass"], 0);
    assert_eq!(v_schema["counts"]["unreadable"], 1);
    assert_eq!(v_schema["entries"][0]["verdict"], "UNREADABLE");
    let _ = fs::remove_dir_all(&tmp_schema);

    // 3. Corrupt extra JSON in validation/results/, corrupt per-benchmark result.json,
    //    corrupt benchmark.json, corrupt stage5_results.json, corrupt h_nyo summary
    let tmp_mix = temp_dir("corrupt_mix");
    fs::create_dir_all(tmp_mix.join("validation/results")).unwrap();
    fs::create_dir_all(tmp_mix.join("validation/benchmarks/a_ok")).unwrap();
    fs::create_dir_all(tmp_mix.join("validation/benchmarks/b_bad_res")).unwrap();
    fs::create_dir_all(tmp_mix.join("validation/benchmarks/c_bad_meta")).unwrap();
    fs::create_dir_all(tmp_mix.join("validation/benchmarks/h_shielding_build_up")).unwrap();

    fs::write(
        tmp_mix.join("validation/results/run_all_summary.json"),
        serde_json::json!({
            "results": [
                { "id": "a_ok", "verdict": "PASS", "metrics": { "ok": true } },
                { "id": "b_bad_res", "verdict": "PASS", "metrics": { "ok": true } },
                { "id": "c_bad_meta", "verdict": "PASS", "metrics": { "ok": true } },
                { "id": "d_fail", "verdict": "FAIL", "metrics": { "reason": "bias" } },
                { "id": "e_ne", "verdict": "NOT_EVALUATED", "metrics": { "reason": "no data" } },
                { "id": "stage5_neutron_chn_kicad", "verdict": "PASS", "metrics": {} }
            ]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        tmp_mix.join("validation/results/stage5_results.json"),
        "{ broken stage5",
    )
    .unwrap();
    fs::write(
        tmp_mix.join("validation/results/extra_broken.json"),
        "[[[not json",
    )
    .unwrap();
    fs::write(
        tmp_mix.join("validation/benchmarks/b_bad_res/result.json"),
        "{ truncated",
    )
    .unwrap();
    fs::write(
        tmp_mix.join("validation/benchmarks/c_bad_meta/benchmark.json"),
        "not json",
    )
    .unwrap();
    fs::write(
        tmp_mix.join("validation/benchmarks/h_shielding_build_up/h_nyo_definition_summary.json"),
        "{ invalid",
    )
    .unwrap();

    let v_mix = get_status_json(&tmp_mix);
    assert_eq!(v_mix["counts"]["fail"], 1);
    assert_eq!(v_mix["counts"]["not_evaluated"], 1);
    assert_eq!(v_mix["counts"]["unreadable"], 5);
    assert_eq!(v_mix["counts"]["pass"], 1);

    let entries = v_mix["entries"].as_array().unwrap();
    assert_eq!(entries[0]["verdict"], "FAIL");
    assert_eq!(entries[1]["verdict"], "NOT_EVALUATED");
    for entry in &entries[2..7] {
        assert_eq!(entry["verdict"], "UNREADABLE");
        assert_eq!(entry["readable"], false);
        assert!(entry["result"].as_str().unwrap().contains("okunamadı"));
    }
    assert_eq!(entries[7]["id"], "a_ok");
    assert_eq!(entries[7]["verdict"], "PASS");

    let _ = fs::remove_dir_all(&tmp_mix);
}

#[test]
fn ks9_missing_and_corrupt_comparison_json_report_unreadable_never_pass() {
    // 1. validation/ks9 directory exists without comparison_ks9.json -> UNREADABLE, never PASS
    let tmp_missing = temp_dir("ks9_missing_http");
    fs::create_dir_all(tmp_missing.join("validation/results")).unwrap();
    fs::create_dir_all(tmp_missing.join("validation/ks9")).unwrap();
    fs::write(
        tmp_missing.join("validation/results/run_all_summary.json"),
        serde_json::json!({
            "results": [
                { "id": "ok_pass", "verdict": "PASS", "metrics": { "ok": true } }
            ]
        })
        .to_string(),
    )
    .unwrap();

    let v_missing = get_status_json(&tmp_missing);
    assert_eq!(v_missing["counts"]["pass"], 1);
    assert_eq!(v_missing["counts"]["unreadable"], 1);
    let ks9_m = v_missing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "ks9_fastic_ctr")
        .expect("ks9 entry");
    assert_eq!(ks9_m["verdict"], "UNREADABLE");
    assert_eq!(ks9_m["readable"], false);
    assert!(ks9_m["result"].as_str().unwrap().contains("okunamadı"));
    let _ = fs::remove_dir_all(&tmp_missing);

    // 2. Corrupt comparison_ks9.json -> UNREADABLE, never PASS
    let tmp_corrupt = temp_dir("ks9_corrupt_http");
    fs::create_dir_all(tmp_corrupt.join("validation/results")).unwrap();
    fs::create_dir_all(tmp_corrupt.join("validation/ks9")).unwrap();
    fs::write(
        tmp_corrupt.join("validation/results/run_all_summary.json"),
        serde_json::json!({ "results": [] }).to_string(),
    )
    .unwrap();
    fs::write(
        tmp_corrupt.join("validation/ks9/comparison_ks9.json"),
        "{ \"overall\": ",
    )
    .unwrap();

    let v_corrupt = get_status_json(&tmp_corrupt);
    assert_eq!(v_corrupt["counts"]["pass"], 0);
    assert_eq!(v_corrupt["counts"]["unreadable"], 1);
    let ks9_c = &v_corrupt["entries"][0];
    assert_eq!(ks9_c["id"], "ks9_fastic_ctr");
    assert_eq!(ks9_c["verdict"], "UNREADABLE");
    assert_eq!(ks9_c["readable"], false);
    assert!(ks9_c["result"].as_str().unwrap().contains("okunamadı"));
    assert!(v_corrupt["source_files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["path"] == "validation/ks9/comparison_ks9.json" && f["readable"] == false));
    let _ = fs::remove_dir_all(&tmp_corrupt);
}
