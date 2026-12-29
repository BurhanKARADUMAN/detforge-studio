//! integration tests for `df-studio batch`.
//!
//! All runs use LOD 0 + the behavioral SPICE backend so the suite stays fast
//! and deterministic; assertions are on job ids, record counts and exit codes —
//! never on wall-clock values.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn studio(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_df-studio"))
        .args(args)
        .current_dir(repo())
        .output()
        .expect("df-studio runs")
}

/// Temporary directory unique to this process and call, removed on drop (also when a test fails).
struct TestDir(PathBuf);

impl TestDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d =
            std::env::temp_dir().join(format!("df_batch_e111_{tag}_{}_{n}", std::process::id()));
        // a killed process may have left a directory under a recycled process id
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

fn read_jsonl(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid JSONL record"))
        .collect()
}

fn stdout_json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).expect("JSON stdout")
}

const MATRIX_JSON: &str = r#"{"name":"t","project":"examples/lyso_sipm_tia.dfproj.json","lod":"0","spice":"behavioral","axes":{"L_scint":[10,20]}}"#;

const MATRIX_TOML: &str = "\
name = \"t\"
project = \"examples/lyso_sipm_tia.dfproj.json\"
lod = \"0\"
spice = \"behavioral\"
# axes expanded as the Cartesian product (sorted keys, first axis slowest)
[axes]
L_scint = [10, 20]
";

fn job_ids(log: &[serde_json::Value]) -> Vec<String> {
    let mut v: Vec<String> = log
        .iter()
        .map(|r| r["job_id"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

#[test]
fn batch_axes_matrix_runs_and_writes_summaries() {
    let dir = TestDir::new("axes");
    let m = write(&dir, "matrix.json", MATRIX_JSON);
    let out = dir.join("out");
    let o = studio(&[
        "batch",
        m.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--jobs",
        "1",
        "--json",
    ]);
    assert!(
        o.status.success(),
        "exit {:?}: {}",
        o.status.code(),
        String::from_utf8_lossy(&o.stderr)
    );
    let v = stdout_json(&o);
    assert_eq!(v["jobs"], 2);
    assert_eq!(v["failed"], 0);
    let log = read_jsonl(&out.join("batch.jsonl"));
    assert_eq!(log.len(), 2);
    assert_ne!(log[0]["job_id"], log[1]["job_id"]);
    assert!(log.iter().all(|r| r["status"] == "ok"));
    assert!(log.iter().all(|r| r["metrics"]["eff_pct"].is_number()));
    assert!(log.iter().all(|r| r["index"].is_number()));
    let csv = std::fs::read_to_string(out.join("summary.csv")).unwrap();
    assert_eq!(csv.lines().count(), 3, "header + one row per job");
    assert!(out.join("summary.md").exists());
}

#[test]
fn batch_job_ids_are_deterministic_across_parallelism() {
    let dir = TestDir::new("determinism");
    let m = write(&dir, "matrix.json", MATRIX_JSON);
    let a = studio(&[
        "batch",
        m.to_str().unwrap(),
        "-o",
        dir.join("out1").to_str().unwrap(),
        "--jobs",
        "1",
        "--json",
    ]);
    let b = studio(&[
        "batch",
        m.to_str().unwrap(),
        "-o",
        dir.join("out2").to_str().unwrap(),
        "--jobs",
        "2",
        "--json",
    ]);
    assert!(a.status.success() && b.status.success());
    assert_eq!(
        job_ids(&read_jsonl(&dir.join("out1/batch.jsonl"))),
        job_ids(&read_jsonl(&dir.join("out2/batch.jsonl")))
    );
}

#[test]
fn batch_toml_matrix_matches_json_matrix() {
    let dir = TestDir::new("toml");
    let mj = write(&dir, "matrix.json", MATRIX_JSON);
    let mt = write(&dir, "matrix.toml", MATRIX_TOML);
    let a = studio(&[
        "batch",
        mj.to_str().unwrap(),
        "-o",
        dir.join("oj").to_str().unwrap(),
        "--json",
    ]);
    let b = studio(&[
        "batch",
        mt.to_str().unwrap(),
        "-o",
        dir.join("ot").to_str().unwrap(),
        "--json",
    ]);
    assert!(a.status.success(), "{}", String::from_utf8_lossy(&a.stderr));
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    assert_eq!(
        job_ids(&read_jsonl(&dir.join("oj/batch.jsonl"))),
        job_ids(&read_jsonl(&dir.join("ot/batch.jsonl")))
    );
}

#[test]
fn batch_invalid_matrix_exits_2() {
    let dir = TestDir::new("invalid");
    // missing 'project'
    let m = write(
        &dir,
        "matrix.json",
        r#"{"name":"t","axes":{"L_scint":[10]}}"#,
    );
    let o = studio(&["batch", m.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    // malformed JSON
    let m2 = write(&dir, "bad.json", "{not json");
    let o2 = studio(&["batch", m2.to_str().unwrap()]);
    assert_eq!(o2.status.code(), Some(2));
}

#[test]
fn batch_resume_skips_completed_and_fills_gaps() {
    let dir = TestDir::new("resume");
    let m = write(&dir, "matrix.json", MATRIX_JSON);
    let out = dir.join("out");
    let o1 = studio(&[
        "batch",
        m.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--jobs",
        "1",
        "--json",
    ]);
    assert!(o1.status.success());
    let before = read_jsonl(&out.join("batch.jsonl"));
    assert_eq!(before.len(), 2);

    // second run: everything is already logged ok -> nothing re-runs
    let o2 = studio(&[
        "batch",
        m.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--resume",
        "--json",
    ]);
    assert!(o2.status.success());
    let v2 = stdout_json(&o2);
    assert_eq!(v2["skipped_by_resume"], 2);
    assert_eq!(
        read_jsonl(&out.join("batch.jsonl")).len(),
        2,
        "log must not grow"
    );

    // simulate an interruption: drop the last record, resume fills the gap
    let log_path = out.join("batch.jsonl");
    let text = std::fs::read_to_string(&log_path).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.pop();
    std::fs::write(&log_path, format!("{}\n", lines.join("\n"))).unwrap();
    let o3 = studio(&[
        "batch",
        m.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--resume",
        "--json",
    ]);
    assert!(o3.status.success());
    let v3 = stdout_json(&o3);
    assert_eq!(v3["skipped_by_resume"], 1);
    let after = read_jsonl(&log_path);
    let mut ids = job_ids(&after);
    ids.dedup();
    assert_eq!(ids.len(), 2, "both jobs logged ok after resume");
}

#[test]
fn batch_explicit_jobs_list_and_failed_job_exit_code() {
    let dir = TestDir::new("jobs");
    let m = write(
        &dir,
        "matrix.json",
        r#"{"name":"t","lod":"0","spice":"behavioral","jobs":[
            {"project":"examples/lyso_sipm_tia.dfproj.json","overrides":{"L_scint":"10"}},
            {"project":"examples/lyso_sipm_tia.dfproj.json","overrides":{"L_scint":"20"}},
            {"project":"examples/lyso_sipm_tia.dfproj.json","overrides":{"NO_SUCH_PARAM":"1"}}
        ]}"#,
    );
    let out = dir.join("out");
    let o = studio(&[
        "batch",
        m.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--jobs",
        "2",
        "--json",
    ]);
    // one job fails (unknown parameter) -> exit 1, batch still completes the rest
    assert_eq!(o.status.code(), Some(1));
    let v = stdout_json(&o);
    assert_eq!(v["jobs"], 3);
    assert_eq!(v["failed"], 1);
    let log = read_jsonl(&out.join("batch.jsonl"));
    assert_eq!(log.len(), 3);
    let ok: Vec<_> = log.iter().filter(|r| r["status"] == "ok").collect();
    assert_eq!(ok.len(), 2);
    let err: Vec<_> = log.iter().filter(|r| r["status"] == "error").collect();
    assert_eq!(err.len(), 1);
    assert!(err[0]["error"].as_str().unwrap().contains("NO_SUCH_PARAM"));
}
