//! Read-only validation status view: `GET /api/validation-status`.
//!
//! Reads the recorded validation JSON files under `validation/` (strictly read-only;
//! never modifies anything under `validation/`) and returns structured entries with:
//! - benchmark id and name
//! - source DOI(s) and reference text
//! - pre-registered acceptance criterion
//! - recorded result summary
//! - blindness / pre-registration status (blind vs post-hoc / rerun / not stated)
//! - data split role (independent validation vs calibration/fit vs code/analytic)
//! - verdict (`FAIL`, `NOT_EVALUATED`, `UNREADABLE`, `PASS`) sorted with `FAIL`,
//!   `NOT_EVALUATED`, and `UNREADABLE` at the top by default
//!
//! Integrity rules:
//! - Missing or corrupt JSON files are reported as `UNREADABLE` ("okunamadı" / "unreadable")
//!   and are NEVER counted as `PASS`.
//! - No overall pass percentage is computed or returned.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const VALIDATION_STATUS_SCHEMA: &str = "detforge.validation_status/v1";

/// A recorded per-benchmark result file: repo-relative path and its parse outcome.
/// A parse error is kept (never dropped) so the entry can be reported as UNREADABLE.
type BenchResultFile = (String, Result<Value, String>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ValidationVerdict {
    Fail,
    NotEvaluated,
    Unreadable,
    Pass,
}

impl ValidationVerdict {
    fn sort_rank(self) -> u8 {
        match self {
            Self::Fail => 0,
            Self::NotEvaluated => 1,
            Self::Unreadable => 2,
            Self::Pass => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlindStatus {
    Blind,
    MixedBlindPostHoc,
    NotBlindPostHoc,
    Unknown,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSplitRole {
    IndependentValidation,
    CalibrationData,
    MixedCalibAndHoldout,
    CodeOrAnalytic,
    /// No split evidence recorded in the source JSON.
    Unknown,
    Unreadable,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceFileStatus {
    pub path: String,
    pub readable: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationCounts {
    pub fail: usize,
    pub not_evaluated: usize,
    pub unreadable: usize,
    pub pass: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SplitCounts {
    pub independent_validation: usize,
    pub calibration_data: usize,
    pub mixed_calib_and_holdout: usize,
    pub code_or_analytic: usize,
    pub unknown: usize,
    pub unreadable: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationEntry {
    pub id: String,
    pub name: String,
    pub verdict: ValidationVerdict,
    pub readable: bool,
    pub dois: Vec<String>,
    pub source_ref: String,
    pub criterion: String,
    pub result: String,
    pub blind_status: BlindStatus,
    pub blind_note: String,
    pub data_split: DataSplitRole,
    pub source_file: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationStatusReport {
    pub schema: &'static str,
    pub read_only: bool,
    pub generated_utc: Option<String>,
    pub git_head: Option<String>,
    pub counts: ValidationCounts,
    pub split_counts: SplitCounts,
    pub source_files: Vec<SourceFileStatus>,
    pub entries: Vec<ValidationEntry>,
}

/// Read-only entry point for `GET /api/validation-status`.
pub fn read_validation_status(root: &Path) -> ValidationStatusReport {
    let mut source_files: Vec<SourceFileStatus> = Vec::new();
    let mut entries: Vec<ValidationEntry> = Vec::new();

    let results_dir = root.join("validation").join("results");
    let bench_dir = root.join("validation").join("benchmarks");

    // 1. Read validation/results/run_all_summary.json
    let summary_rel = "validation/results/run_all_summary.json";
    let summary_path = results_dir.join("run_all_summary.json");
    let mut generated_utc: Option<String> = None;
    let mut git_head: Option<String> = None;
    let mut summary_map: BTreeMap<String, Value> = BTreeMap::new();
    let mut summary_unreadable_err: Option<String> = None;

    match read_json_file(&summary_path) {
        Ok(val) => {
            if let Some(arr) = val.get("results").and_then(Value::as_array) {
                generated_utc = val
                    .pointer("/machine/utc")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                git_head = val
                    .pointer("/machine/git_head")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                for item in arr {
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        summary_map.insert(id.to_string(), item.clone());
                    }
                }
                source_files.push(SourceFileStatus {
                    path: summary_rel.to_string(),
                    readable: true,
                    error: None,
                });
            } else {
                let err = "missing or invalid 'results' array".to_string();
                summary_unreadable_err = Some(err.clone());
                source_files.push(SourceFileStatus {
                    path: summary_rel.to_string(),
                    readable: false,
                    error: Some(err),
                });
            }
        }
        Err(err) => {
            summary_unreadable_err = Some(err.clone());
            source_files.push(SourceFileStatus {
                path: summary_rel.to_string(),
                readable: false,
                error: Some(err),
            });
        }
    }

    // 2. Read validation/results/stage5_results.json (if present) and any other JSON in results/
    let stage5_rel = "validation/results/stage5_results.json";
    let stage5_path = results_dir.join("stage5_results.json");
    let mut stage5_val: Option<Value> = None;
    let mut stage5_err: Option<String> = None;
    if stage5_path.exists() {
        match read_json_file(&stage5_path) {
            Ok(v) if v.is_object() => {
                source_files.push(SourceFileStatus {
                    path: stage5_rel.to_string(),
                    readable: true,
                    error: None,
                });
                stage5_val = Some(v);
            }
            Ok(_) => {
                let err = "expected JSON object".to_string();
                stage5_err = Some(err.clone());
                source_files.push(SourceFileStatus {
                    path: stage5_rel.to_string(),
                    readable: false,
                    error: Some(err),
                });
            }
            Err(err) => {
                stage5_err = Some(err.clone());
                source_files.push(SourceFileStatus {
                    path: stage5_rel.to_string(),
                    readable: false,
                    error: Some(err),
                });
            }
        }
    }

    // Check for any other *.json files in validation/results/ (never hide corrupt files)
    if let Ok(rd) = fs::read_dir(&results_dir) {
        let mut extra_names: Vec<String> = rd
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                n.ends_with(".json") && n != "run_all_summary.json" && n != "stage5_results.json"
            })
            .collect();
        extra_names.sort();
        for fname in extra_names {
            let p = results_dir.join(&fname);
            let rel = format!("validation/results/{fname}");
            match read_json_file(&p) {
                Ok(_) => source_files.push(SourceFileStatus {
                    path: rel,
                    readable: true,
                    error: None,
                }),
                Err(err) => {
                    source_files.push(SourceFileStatus {
                        path: rel.clone(),
                        readable: false,
                        error: Some(err.clone()),
                    });
                    entries.push(unreadable_entry(&fname, &fname, &rel, &err));
                }
            }
        }
    }

    // 3. Scan validation/benchmarks/* for benchmark.json and recorded per-benchmark result JSONs
    let mut bench_meta: BTreeMap<String, Result<Value, String>> = BTreeMap::new();
    let mut bench_results: BTreeMap<String, Vec<BenchResultFile>> = BTreeMap::new();
    let mut all_ids: BTreeSet<String> = summary_map.keys().cloned().collect();

    if let Ok(rd) = fs::read_dir(&bench_dir) {
        let mut dirs: Vec<String> = rd
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        dirs.sort();
        for id in dirs {
            let dir = bench_dir.join(&id);
            let bj_path = dir.join("benchmark.json");
            let bj_rel = format!("validation/benchmarks/{id}/benchmark.json");
            if bj_path.exists() {
                all_ids.insert(id.clone());
                match read_json_file(&bj_path) {
                    Ok(v) if v.is_object() => {
                        bench_meta.insert(id.clone(), Ok(v));
                    }
                    Ok(_) => {
                        let err = "expected JSON object".to_string();
                        source_files.push(SourceFileStatus {
                            path: bj_rel,
                            readable: false,
                            error: Some(err.clone()),
                        });
                        bench_meta.insert(id.clone(), Err(err));
                    }
                    Err(err) => {
                        source_files.push(SourceFileStatus {
                            path: bj_rel,
                            readable: false,
                            error: Some(err.clone()),
                        });
                        bench_meta.insert(id.clone(), Err(err));
                    }
                }
            }

            let candidate_results = [
                "result.json",
                "results.json",
                "results_r2.json",
                "results_r3.json",
                "livermore_15_summary.json",
                "ablation_2x2_summary.json",
            ];
            for fname in candidate_results {
                let rp = dir.join(fname);
                if rp.exists() {
                    let rel = format!("validation/benchmarks/{id}/{fname}");
                    let parsed = read_json_file(&rp);
                    if let Err(ref err) = parsed {
                        source_files.push(SourceFileStatus {
                            path: rel.clone(),
                            readable: false,
                            error: Some(err.clone()),
                        });
                    }
                    bench_results
                        .entry(id.clone())
                        .or_default()
                        .push((rel, parsed));
                }
            }

            // Standalone Round-2 matched-definition result file if present under h_shielding_build_up
            let h_nyo_path = dir.join("h_nyo_definition_summary.json");
            if h_nyo_path.exists() {
                let rel = format!("validation/benchmarks/{id}/h_nyo_definition_summary.json");
                match read_json_file(&h_nyo_path) {
                    Ok(v) => {
                        source_files.push(SourceFileStatus {
                            path: rel.clone(),
                            readable: true,
                            error: None,
                        });
                        if !summary_map.contains_key("h_nyo_definition") {
                            entries.push(build_h_nyo_entry(&v, &rel));
                        }
                    }
                    Err(err) => {
                        source_files.push(SourceFileStatus {
                            path: rel.clone(),
                            readable: false,
                            error: Some(err.clone()),
                        });
                        entries.push(unreadable_entry(
                            "h_nyo_definition",
                            "Broad-beam build-up (NYO-3075 matched definition)",
                            &rel,
                            &err,
                        ));
                    }
                }
            }
        }
    }

    // 4. Build entries for each benchmark ID
    for id in all_ids {
        // Stage 5 aggregate expands into its 4 detailed JSON records when stage5_results.json exists
        if id == "stage5_neutron_chn_kicad" {
            if let Some(ref err) = stage5_err {
                entries.push(unreadable_entry(
                    &id,
                    "Stage 5: Neutron PSD, real ORTEC .Chn, KiCad CLI DRC",
                    stage5_rel,
                    err,
                ));
                continue;
            }
            if let Some(ref s5) = stage5_val {
                entries.extend(build_stage5_entries(s5, stage5_rel));
                continue;
            }
        }

        // Corrupt benchmark.json or per-benchmark result JSON -> UNREADABLE (never PASS)
        if let Some(Err(err)) = bench_meta.get(&id) {
            let rel = format!("validation/benchmarks/{id}/benchmark.json");
            entries.push(unreadable_entry(&id, &id, &rel, err));
            continue;
        }
        if let Some((bad_rel, Err(err))) = bench_results
            .get(&id)
            .and_then(|list| list.iter().find(|(_, r)| r.is_err()))
        {
            let title = bench_meta
                .get(&id)
                .and_then(|r| r.as_ref().ok())
                .and_then(|v| v.get("title").and_then(Value::as_str))
                .unwrap_or(&id);
            entries.push(unreadable_entry(&id, title, bad_rel, err));
            continue;
        }

        let bj = bench_meta.get(&id).and_then(|r| r.as_ref().ok());
        let sum = summary_map.get(&id);
        let first_ok_res = bench_results.get(&id).and_then(|list| {
            list.iter()
                .find_map(|(rel, r)| r.as_ref().ok().map(|v| (rel.as_str(), v)))
        });

        // Surface any recorded NOT_EVALUATED / blocked sub-checks inside result.json (e.g. w2)
        if let Some((res_rel, res_val)) = first_ok_res {
            entries.extend(extract_blocked_subchecks(&id, bj, res_val, res_rel));
        }

        entries.push(build_benchmark_entry(
            &id,
            bj,
            sum,
            first_ok_res,
            summary_rel,
            summary_unreadable_err.as_deref(),
        ));
    }

    // 5. If stage5_results.json exists without a run_all_summary.json entry, still include it
    if !summary_map.contains_key("stage5_neutron_chn_kicad") {
        if let Some(ref err) = stage5_err {
            entries.push(unreadable_entry(
                "stage5_neutron_chn_kicad",
                "Stage 5: Neutron PSD, real ORTEC .Chn, KiCad CLI DRC",
                stage5_rel,
                err,
            ));
        } else if let Some(ref s5) = stage5_val {
            entries.extend(build_stage5_entries(s5, stage5_rel));
        }
    }

    // 6. If run_all_summary.json was missing/corrupt and no entry represents it as UNREADABLE,
    //    surface an explicit UNREADABLE entry so missing/corrupt summary is always visible.
    if let Some(ref err) = summary_unreadable_err {
        let already_unreadable = entries
            .iter()
            .any(|e| e.verdict == ValidationVerdict::Unreadable);
        if !already_unreadable {
            entries.push(unreadable_entry(
                "run_all_summary.json",
                "Master validation summary (validation/results/run_all_summary.json)",
                summary_rel,
                err,
            ));
        }
    }

    // 6b. Read standalone blind and post-hoc studies under validation/{ks9,tm17,tm19} strictly
    //     read-only whenever their folder exists. Missing or corrupt JSON is reported as
    //     UNREADABLE and NEVER counted as PASS.
    for spec in STANDALONE_STUDIES {
        if let Some((file_status, entry)) = read_standalone_study(root, spec) {
            source_files.push(file_status);
            entries.push(entry);
        }
    }

    // 7. Sort deterministically: FAIL -> NOT_EVALUATED -> UNREADABLE -> PASS, then by id
    entries.sort_by(|a, b| {
        a.verdict
            .sort_rank()
            .cmp(&b.verdict.sort_rank())
            .then_with(|| a.id.cmp(&b.id))
    });

    // 8. Compute integer counts only (NEVER compute or return a pass percentage)
    let mut counts = ValidationCounts {
        fail: 0,
        not_evaluated: 0,
        unreadable: 0,
        pass: 0,
        total: entries.len(),
    };
    let mut split_counts = SplitCounts {
        independent_validation: 0,
        calibration_data: 0,
        mixed_calib_and_holdout: 0,
        code_or_analytic: 0,
        unknown: 0,
        unreadable: 0,
    };
    for e in &entries {
        match e.verdict {
            ValidationVerdict::Fail => counts.fail += 1,
            ValidationVerdict::NotEvaluated => counts.not_evaluated += 1,
            ValidationVerdict::Unreadable => counts.unreadable += 1,
            ValidationVerdict::Pass => counts.pass += 1,
        }
        match e.data_split {
            DataSplitRole::IndependentValidation => split_counts.independent_validation += 1,
            DataSplitRole::CalibrationData => split_counts.calibration_data += 1,
            DataSplitRole::MixedCalibAndHoldout => split_counts.mixed_calib_and_holdout += 1,
            DataSplitRole::CodeOrAnalytic => split_counts.code_or_analytic += 1,
            DataSplitRole::Unknown => split_counts.unknown += 1,
            DataSplitRole::Unreadable => split_counts.unreadable += 1,
        }
    }

    ValidationStatusReport {
        schema: VALIDATION_STATUS_SCHEMA,
        read_only: true,
        generated_utc,
        git_head,
        counts,
        split_counts,
        source_files,
        entries,
    }
}

fn read_json_file(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str::<Value>(&text).map_err(|e| format!("invalid JSON: {e}"))
}

fn unreadable_entry(id: &str, name: &str, source_file: &str, err: &str) -> ValidationEntry {
    ValidationEntry {
        id: id.to_string(),
        name: name.to_string(),
        verdict: ValidationVerdict::Unreadable,
        readable: false,
        dois: Vec::new(),
        source_ref: source_file.to_string(),
        criterion: String::new(),
        result: format!("okunamadı: {err}"),
        blind_status: BlindStatus::Unreadable,
        blind_note: String::new(),
        data_split: DataSplitRole::Unreadable,
        source_file: source_file.to_string(),
        error: Some(err.to_string()),
    }
}

fn classify_verdict_str(raw: &str) -> ValidationVerdict {
    let up = raw.trim().to_uppercase();
    if up.is_empty() || up.contains("ERROR") {
        ValidationVerdict::Unreadable
    } else if up.contains("FAIL") {
        // Mixed blind-FAIL / post-hoc-PASS stays FAIL (never elevated to PASS)
        ValidationVerdict::Fail
    } else if up.contains("NOT_EVALUATED")
        || up.contains("NOT EVALUATED")
        || up.contains("BLOCKED")
        || up.contains("SKIP")
        || up.contains("ÖLÇÜLMEDİ")
        || up.contains("OLCULMEDI")
        || up == "BULUNAMADI"
    {
        ValidationVerdict::NotEvaluated
    } else if up.starts_with("PASS") {
        ValidationVerdict::Pass
    } else {
        ValidationVerdict::Unreadable
    }
}

/// Verdict recorded in a per-benchmark `result.json`; `None` when it carries no verdict field.
fn local_verdict(rv: &Value) -> Option<(ValidationVerdict, String)> {
    if let Some(vs) = rv.get("verdict").and_then(Value::as_str) {
        return Some((classify_verdict_str(vs), vs.to_string()));
    }
    if let Some(ap) = rv.get("all_pass").and_then(Value::as_bool) {
        let (v, vs) = if ap {
            (ValidationVerdict::Pass, "PASS")
        } else {
            (ValidationVerdict::Fail, "FAIL")
        };
        return Some((v, vs.to_string()));
    }
    rv.get("criteria_status")
        .and_then(Value::as_str)
        .map(|cs| (classify_criteria_status(cs), cs.to_string()))
}

/// Free-text `criteria_status`: only an exact "all passed" is PASS. Any failure word wins first;
/// negations/qualifiers ("not all passed", "all passed except ...") are never PASS.
fn classify_criteria_status(cs: &str) -> ValidationVerdict {
    let low = cs.trim().to_ascii_lowercase();
    let low = low.trim_end_matches(['.', '!']);
    if low.contains("fail") {
        ValidationVerdict::Fail
    } else if low == "all passed" {
        ValidationVerdict::Pass
    } else {
        ValidationVerdict::Unreadable
    }
}

fn build_benchmark_entry(
    id: &str,
    bj: Option<&Value>,
    sum: Option<&Value>,
    local_res: Option<(&str, &Value)>,
    summary_rel: &str,
    summary_err: Option<&str>,
) -> ValidationEntry {
    let name = bj
        .and_then(|v| v.get("title").and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| fallback_title(id));

    // Determine verdict strictly from recorded result JSONs; missing result -> UNREADABLE
    let (mut verdict, source_file, raw_verdict_str, read_err) = if let Some(s) = sum {
        match s.get("verdict").and_then(Value::as_str) {
            Some(vs) => {
                let v = classify_verdict_str(vs);
                let err = if v == ValidationVerdict::Unreadable {
                    Some(format!("unrecognized verdict '{vs}'"))
                } else {
                    None
                };
                (v, summary_rel.to_string(), vs.to_string(), err)
            }
            None => (
                ValidationVerdict::Unreadable,
                summary_rel.to_string(),
                String::new(),
                Some("missing verdict field in run_all_summary.json".to_string()),
            ),
        }
    } else if let Some((rel, rv)) = local_res {
        match local_verdict(rv) {
            Some((v, vs)) => (v, rel.to_string(), vs, None),
            None => (
                ValidationVerdict::Unreadable,
                rel.to_string(),
                String::new(),
                Some("result JSON lacks verdict/all_pass field".to_string()),
            ),
        }
    } else {
        let msg = match summary_err {
            Some(e) => format!("run_all_summary.json: {e}"),
            None => "recorded result file missing".to_string(),
        };
        let rel = format!("validation/benchmarks/{id}/benchmark.json");
        return unreadable_entry(id, &name, &rel, &msg);
    };

    if verdict == ValidationVerdict::Unreadable {
        let msg = read_err.unwrap_or_else(|| "invalid verdict".to_string());
        return unreadable_entry(id, &name, &source_file, &msg);
    }

    // Summary and local result.json must agree: on a definite conflict the worst verdict
    // wins (a summary PASS never hides a local FAIL) and the inconsistency is flagged.
    let mut conflict_note: Option<String> = None;
    if let (Some(_), Some((lrel, lrv))) = (sum, local_res) {
        if let Some((lv, lraw)) = local_verdict(lrv) {
            if lv != ValidationVerdict::Unreadable && lv != verdict {
                conflict_note = Some(format!(
                    "TUTARSIZLIK: özet {raw_verdict_str} / {lrel} {lraw}; en kötü karar gösteriliyor"
                ));
                if lv.sort_rank() < verdict.sort_rank() {
                    verdict = lv;
                }
            }
        }
    }

    // Extract DOIs and source reference text
    let mut dois: Vec<String> = Vec::new();
    let mut ref_strings: Vec<String> = Vec::new();
    if let Some(v) = bj {
        if let Some(r) = v.get("reference") {
            collect_strings(r, &mut ref_strings);
        }
        if let Some(q) = v.get("qualitative_c3") {
            collect_strings(q, &mut ref_strings);
        }
    }
    if let Some((_, rv)) = local_res {
        collect_strings(rv, &mut ref_strings);
    }
    for s in &ref_strings {
        extract_dois(s, &mut dois);
    }

    let source_ref = extract_source_ref(id, bj);
    let criterion = extract_criterion(bj, sum);
    let mut result = extract_result_summary(id, &raw_verdict_str, sum, local_res.map(|(_, v)| v));
    if let Some(n) = &conflict_note {
        result = format!("{n}. {result}");
    }
    let (blind_status, blind_note) = classify_blindness(bj, &raw_verdict_str, sum);
    let data_split = classify_data_split(id, bj, &raw_verdict_str, local_res.map(|(_, v)| v));

    ValidationEntry {
        id: id.to_string(),
        name,
        verdict,
        readable: true,
        dois,
        source_ref,
        criterion,
        result,
        blind_status,
        blind_note,
        data_split,
        source_file,
        error: None,
    }
}

fn build_h_nyo_entry(v: &Value, rel: &str) -> ValidationEntry {
    let nyo_ok = v.get("nyo_verdict").and_then(Value::as_str) == Some("PASS");
    let ans_ok = v.get("ans643_verdict").and_then(Value::as_str) == Some("PASS");
    let verdict = if nyo_ok && ans_ok {
        ValidationVerdict::Pass
    } else if v.get("nyo_verdict").is_none() && v.get("ans643_verdict").is_none() {
        ValidationVerdict::Unreadable
    } else {
        ValidationVerdict::Fail
    };
    if verdict == ValidationVerdict::Unreadable {
        return unreadable_entry(
            "h_nyo_definition",
            "Broad-beam build-up (NYO-3075 / ANS-6.4.3 matched definition)",
            rel,
            "missing nyo_verdict/ans643_verdict",
        );
    }
    let h1 = v
        .get("h1_max_log_rel_dev")
        .and_then(Value::as_f64)
        .map(|x| format!("h1 max {x:.5}"))
        .unwrap_or_default();
    let h2_nyo = v
        .get("h2_nyo_max_abs_pct")
        .and_then(Value::as_f64)
        .map(|x| format!("NYO max {x:.2}%"))
        .unwrap_or_default();
    let h2_ans = v
        .get("h2_ans643_max_abs_pct")
        .and_then(Value::as_f64)
        .map(|x| format!("ANS-6.4.3 max {x:.2}%"))
        .unwrap_or_default();
    let parts: Vec<&str> = [h1.as_str(), h2_nyo.as_str(), h2_ans.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    let note = v
        .get("note")
        .and_then(Value::as_str)
        .unwrap_or("Matched NYO-3075 definition (rayleigh=0, fluo=0); outcome known");
    let src_ref = "NYO-3075 (OSTI 4394676) + ORNL/RSIC-49 ANS-6.4.3 (OSTI 7032799) \
                   vs Geant4 11.2.2 Livermore (rayleigh=0, fluo=0)";
    ValidationEntry {
        id: "h_nyo_definition".to_string(),
        name: "Broad-beam build-up: matched NYO-3075 / ANS-6.4.3 definition (15 cases, 60 pts)"
            .to_string(),
        verdict,
        readable: true,
        dois: vec!["10.2172/4394676".to_string()],
        source_ref: src_ref.to_string(),
        criterion: "h1 <= 0.02; h2 NYO-3075 <= 15%; h2 ANS-6.4.3 <= 15%; h3 monotonic".to_string(),
        result: parts.join(", "),
        blind_status: BlindStatus::NotBlindPostHoc,
        blind_note: note.to_string(),
        data_split: DataSplitRole::CodeOrAnalytic,
        source_file: rel.to_string(),
        error: None,
    }
}

/// Blindness / data-split derived only from what a stage-5 record states. Without explicit
/// evidence (`blind`/`gates_tuned`/`tuned` flags, `data_split`) nothing is claimed.
/// Conflicting negative signals (`blind: false`, `tuned: true`, `gates_tuned: true`) always take
/// precedence so a tuned/non-blind record is never presented as blind or independent validation.
fn stage5_provenance(node: &Value) -> (BlindStatus, String, DataSplitRole) {
    let flag = |k: &str| node.get(k).and_then(Value::as_bool);
    let is_not_blind = flag("blind") == Some(false)
        || flag("gates_tuned") == Some(true)
        || flag("tuned") == Some(true);
    let is_untuned = flag("blind") == Some(true)
        || flag("gates_tuned") == Some(false)
        || flag("tuned") == Some(false);
    let blind = if is_not_blind {
        Some(false)
    } else if is_untuned {
        Some(true)
    } else {
        None
    };
    let has_dataset = node
        .get("dataset")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_data_split = node.get("data_split").is_some_and(|v| !v.is_null());
    let explicit_split = node.get("data_split").and_then(Value::as_str);
    let explicit_blind = !is_not_blind && flag("blind") == Some(true);
    let split_claims_indep = explicit_split == Some("independent_validation");
    let split = match explicit_split {
        Some("independent_validation") if !is_not_blind => DataSplitRole::IndependentValidation,
        Some("independent_validation") => DataSplitRole::Unknown,
        Some("calibration_data") => DataSplitRole::CalibrationData,
        Some("mixed_calib_and_holdout") => DataSplitRole::MixedCalibAndHoldout,
        Some("code_or_analytic") => DataSplitRole::CodeOrAnalytic,
        None if !has_data_split && explicit_blind && has_dataset => {
            DataSplitRole::IndependentValidation
        }
        _ => DataSplitRole::Unknown,
    };
    let conflict = is_not_blind && (is_untuned || split_claims_indep);
    match blind {
        Some(true) => (
            BlindStatus::Blind,
            "Recorded as untuned (blind/gates_tuned/tuned flag in stage5_results.json)".to_string(),
            split,
        ),
        Some(false) if conflict => (
            BlindStatus::NotBlindPostHoc,
            "Conflicting blindness flags in stage5_results.json; treated as not blind".to_string(),
            split,
        ),
        Some(false) => (
            BlindStatus::NotBlindPostHoc,
            "Recorded as tuned in stage5_results.json".to_string(),
            split,
        ),
        None => (
            BlindStatus::Unknown,
            "Blindness not recorded in stage5_results.json".to_string(),
            split,
        ),
    }
}

fn build_stage5_entries(s5: &Value, rel: &str) -> Vec<ValidationEntry> {
    let mut out = Vec::new();

    if let Some(ej) = s5.get("ej299_33_psd") {
        let verdict = ej
            .get("status")
            .and_then(Value::as_str)
            .map(classify_verdict_str)
            .unwrap_or(ValidationVerdict::Unreadable);
        let mut dois = Vec::new();
        let mut strs = Vec::new();
        collect_strings(ej, &mut strs);
        for s in &strs {
            extract_dois(s, &mut dois);
        }
        let pub_fom = ej.get("published_cc_fom").and_then(Value::as_f64);
        let rust_fom = ej
            .pointer("/runs/detforge_raw_match_paper/rust_separation_fom")
            .and_then(Value::as_f64);
        let rust_err = ej
            .pointer("/runs/detforge_raw_match_paper/rust_separation_rel_err_pct")
            .and_then(Value::as_f64);
        let dg_fom = ej
            .pointer("/runs/detforge_raw_match_paper/double_gauss_fom")
            .and_then(Value::as_f64);
        let dg_err = ej
            .pointer("/runs/detforge_raw_match_paper/double_gauss_rel_err_pct")
            .and_then(Value::as_f64);
        let result = if let (Some(rf), Some(re), Some(df), Some(de), Some(pf)) =
            (rust_fom, rust_err, dg_fom, dg_err, pub_fom)
        {
            format!("Rust FoM={rf:.4} ({re:+.2}%), 2G FoM={df:.4} ({de:+.2}%) vs published {pf:.4}")
        } else if let Some(reason) = ej.get("reason").and_then(Value::as_str) {
            reason.to_string()
        } else {
            ej.get("status")
                .and_then(Value::as_str)
                .unwrap_or("okunamadı")
                .to_string()
        };
        let criterion = pub_fom
            .map(|p| format!("|FoM - {p:.4}| / {p:.4} <= 10% (published gates)"))
            .unwrap_or_else(|| "FoM within <= 10% of published value".to_string());
        let (blind_status, blind_note, data_split) = stage5_provenance(ej);
        let n_pulses = ej
            .pointer("/runs/detforge_raw_match_paper/n_pulses")
            .and_then(Value::as_u64);
        let ej_name = match n_pulses {
            Some(n) => format!("Neutron/gamma PSD raw pulses (EJ299-33 plastic, {n} waveforms)"),
            None => "Neutron/gamma PSD raw pulses (EJ299-33 plastic)".to_string(),
        };
        out.push(ValidationEntry {
            id: "stage5_ej299_33_psd".to_string(),
            name: ej_name,
            verdict,
            readable: verdict != ValidationVerdict::Unreadable,
            dois,
            source_ref: ej
                .get("dataset")
                .and_then(Value::as_str)
                .unwrap_or("Zenodo 7754573")
                .to_string(),
            criterion,
            result,
            blind_status,
            blind_note,
            data_split,
            source_file: rel.to_string(),
            error: None,
        });
    }

    if let Some(ne) = s5.get("ne213a_ej305_psd") {
        let verdict = ne
            .get("status")
            .and_then(Value::as_str)
            .map(classify_verdict_str)
            .unwrap_or(ValidationVerdict::Unreadable);
        let mut dois = Vec::new();
        let mut strs = Vec::new();
        collect_strings(ne, &mut strs);
        for s in &strs {
            extract_dois(s, &mut dois);
        }
        let n_slices = ne
            .get("slices")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let result = if n_slices > 0 {
            format!("{n_slices} TOF-tagged .npy slices recorded")
        } else {
            ne.get("reason")
                .and_then(Value::as_str)
                .unwrap_or("okunamadı")
                .to_string()
        };
        let (blind_status, blind_note, data_split) = stage5_provenance(ne);
        out.push(ValidationEntry {
            id: "stage5_ne213a_ej305_psd".to_string(),
            name: "NE 213A & EJ-305 pre-processed TOF-tagged PSD histograms".to_string(),
            verdict,
            readable: verdict != ValidationVerdict::Unreadable,
            dois,
            source_ref: ne
                .get("dataset")
                .and_then(Value::as_str)
                .unwrap_or("Zenodo 6611420")
                .to_string(),
            criterion: format!("Processed .npy schema checked across {n_slices} recorded slices"),
            result,
            blind_status,
            blind_note,
            data_split,
            source_file: rel.to_string(),
            error: None,
        });
    }

    if let Some(chn) = s5.get("ortec_chn_real") {
        let verdict = chn
            .get("status")
            .and_then(Value::as_str)
            .map(classify_verdict_str)
            .unwrap_or(ValidationVerdict::Unreadable);
        let mut dois = Vec::new();
        let mut strs = Vec::new();
        collect_strings(chn, &mut strs);
        for s in &strs {
            extract_dois(s, &mut dois);
        }
        let ok = chn.get("parsed_ok").and_then(Value::as_u64);
        let tot = chn.get("total_files").and_then(Value::as_u64);
        let result = match (ok, tot) {
            (Some(a), Some(b)) => {
                format!("{a}/{b} real 16k-ch ORTEC .Chn files parsed via /api/spectro")
            }
            _ => chn
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("okunamadı")
                .to_string(),
        };
        let (blind_status, blind_note, data_split) = stage5_provenance(chn);
        out.push(ValidationEntry {
            id: "stage5_ortec_chn_real".to_string(),
            name: "Real ORTEC DSPEC-PRO binary .Chn gamma spectra parser".to_string(),
            verdict,
            readable: verdict != ValidationVerdict::Unreadable,
            dois,
            source_ref: chn
                .get("dataset")
                .and_then(Value::as_str)
                .unwrap_or("Zenodo 25331567")
                .to_string(),
            criterion: "Zero parser errors; live time, channel count, and photopeaks verified"
                .to_string(),
            result,
            blind_status,
            blind_note,
            data_split,
            source_file: rel.to_string(),
            error: None,
        });
    }

    if let Some(kc) = s5.get("kicad_cli_drc") {
        let verdict = kc
            .get("status")
            .and_then(Value::as_str)
            .map(classify_verdict_str)
            .unwrap_or(ValidationVerdict::Unreadable);
        let b2_err = kc.pointer("/boards/2layer/errors").and_then(Value::as_u64);
        let b4_err = kc.pointer("/boards/4layer/errors").and_then(Value::as_u64);
        let b2_warn = kc
            .pointer("/boards/2layer/warnings")
            .and_then(Value::as_u64);
        let ver = kc
            .pointer("/boards/2layer/kicad_version")
            .and_then(Value::as_str)
            .unwrap_or("KiCad CLI");
        let result = match (b2_err, b4_err) {
            (Some(e2), Some(e4)) => format!(
                "KiCad {ver}: 2-layer {e2} errors / {} warnings; 4-layer {e4} errors",
                b2_warn.unwrap_or(0)
            ),
            _ => kc
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("okunamadı")
                .to_string(),
        };
        out.push(ValidationEntry {
            id: "stage5_kicad_cli_drc".to_string(),
            name: "Real KiCad CLI PCB DRC (2-layer and 4-layer .kicad_pcb export)".to_string(),
            verdict,
            readable: verdict != ValidationVerdict::Unreadable,
            dois: Vec::new(),
            source_ref: format!("KiCad CLI {ver} (kicad-cli pcb drc)"),
            criterion: "exit code 0, 0 DRC errors, 0 unconnected nets".to_string(),
            result,
            blind_status: BlindStatus::Unknown,
            blind_note: "External EDA tool verification (not a detector measurement)".to_string(),
            data_split: DataSplitRole::CodeOrAnalytic,
            source_file: rel.to_string(),
            error: None,
        });
    }

    if out.is_empty() {
        out.push(unreadable_entry(
            "stage5_neutron_chn_kicad",
            "Stage 5: Neutron PSD, real ORTEC .Chn, KiCad CLI DRC",
            rel,
            "stage5_results.json contained no recognized test entries",
        ));
    }
    out
}

/// Surfaces explicitly recorded `NOT_EVALUATED` / `ÖLÇÜLMEDİ (blocked)` sub-checks from a
/// benchmark's `result.json` `acceptance_checks` map so they are never hidden behind a
/// parent `PASS`.
fn extract_blocked_subchecks(
    parent_id: &str,
    bj: Option<&Value>,
    res_val: &Value,
    res_rel: &str,
) -> Vec<ValidationEntry> {
    let mut out = Vec::new();
    let Some(checks) = res_val.get("acceptance_checks").and_then(Value::as_object) else {
        return out;
    };
    let mut blocked_keys: Vec<(&str, &str)> = Vec::new();
    for (k, v) in checks {
        let status = v.get("status").and_then(Value::as_str).unwrap_or("");
        if classify_verdict_str(status) == ValidationVerdict::NotEvaluated {
            let note = v.get("note").and_then(Value::as_str).unwrap_or(status);
            blocked_keys.push((k.as_str(), note));
        }
    }
    if blocked_keys.is_empty() {
        return out;
    }
    let names: Vec<&str> = blocked_keys.iter().map(|(k, _)| *k).collect();
    let first_note = blocked_keys[0].1;
    let mut dois = Vec::new();
    if let Some(b) = bj {
        let mut strs = Vec::new();
        collect_strings(b, &mut strs);
        for s in &strs {
            extract_dois(s, &mut dois);
        }
    }
    let (blind_status, blind_note) = classify_blindness(bj, "NOT_EVALUATED", None);
    out.push(ValidationEntry {
        id: format!("{parent_id}_not_evaluated"),
        name: format!("{parent_id} — unmeasured sub-checks ({})", names.join(", ")),
        verdict: ValidationVerdict::NotEvaluated,
        readable: true,
        dois,
        source_ref: extract_source_ref(parent_id, bj),
        criterion: extract_criterion(bj, None),
        result: truncate_str(first_note, 180),
        blind_status,
        blind_note,
        data_split: classify_data_split(parent_id, bj, "NOT_EVALUATED", Some(res_val)),
        source_file: res_rel.to_string(),
        error: None,
    });
    out
}

struct StandaloneStudy {
    subdir: &'static str,
    filename: &'static str,
    id: &'static str,
    fallback_name: &'static str,
    build: fn(&Value, &str) -> ValidationEntry,
}

const STANDALONE_STUDIES: &[StandaloneStudy] = &[
    StandaloneStudy {
        subdir: "ks9",
        filename: "comparison_ks9.json",
        id: "ks9_fastic_ctr",
        fallback_name: "KS.9 / KS.10: 4th blind CTR timing test (FastIC+, 8 primary points)",
        build: build_ks9_entry,
    },
    StandaloneStudy {
        subdir: "tm17",
        filename: "results_tm17.json",
        id: "tm17_davis_realsurface",
        fallback_name: "TM.17: Geant4 RealSurface 2.2 DAVIS LUT screening (POST-HOC)",
        build: build_tm17_entry,
    },
    StandaloneStudy {
        subdir: "tm19",
        filename: "results_tm19.json",
        id: "tm19_cherenkov_bgo",
        fallback_name: "TM.19: Frank-Tamm Cherenkov BGO B1-B3 timing check (POST-HOC)",
        build: build_tm19_entry,
    },
];

fn read_standalone_study(
    root: &Path,
    spec: &StandaloneStudy,
) -> Option<(SourceFileStatus, ValidationEntry)> {
    let dir = root.join("validation").join(spec.subdir);
    if !dir.exists() {
        return None;
    }
    let rel = format!("validation/{}/{}", spec.subdir, spec.filename);
    let path = dir.join(spec.filename);
    match read_json_file(&path) {
        Ok(v) if v.is_object() => {
            let entry = (spec.build)(&v, &rel);
            let status = SourceFileStatus {
                path: rel,
                readable: entry.readable,
                error: entry.error.clone(),
            };
            Some((status, entry))
        }
        Ok(_) => {
            let err = "expected JSON object".to_string();
            let status = SourceFileStatus {
                path: rel.clone(),
                readable: false,
                error: Some(err.clone()),
            };
            Some((
                status,
                unreadable_entry(spec.id, spec.fallback_name, &rel, &err),
            ))
        }
        Err(err) => {
            let status = SourceFileStatus {
                path: rel.clone(),
                readable: false,
                error: Some(err.clone()),
            };
            Some((
                status,
                unreadable_entry(spec.id, spec.fallback_name, &rel, &err),
            ))
        }
    }
}

fn build_ks9_entry(v: &Value, rel: &str) -> ValidationEntry {
    const ID: &str = "ks9_fastic_ctr";
    const NAME: &str = "KS.9 / KS.10: 4th blind CTR timing test (FastIC+, 8 primary points)";

    let Some(raw_overall) = v.get("overall").and_then(Value::as_str) else {
        return unreadable_entry(
            ID,
            NAME,
            rel,
            "missing overall verdict in comparison_ks9.json",
        );
    };
    let mut verdict = classify_verdict_str(raw_overall);
    if verdict == ValidationVerdict::Unreadable {
        return unreadable_entry(
            ID,
            NAME,
            rel,
            &format!("unrecognized overall verdict '{raw_overall}'"),
        );
    }

    // Never allow overall PASS to hide an individual failing criterion (K1..K4).
    let sub_fail = ["K1", "K2", "K3", "K4"].iter().any(|k| {
        v.get(*k)
            .and_then(|node| node.get("status"))
            .and_then(Value::as_str)
            .is_some_and(|st| classify_verdict_str(st) == ValidationVerdict::Fail)
    });
    if sub_fail && verdict == ValidationVerdict::Pass {
        verdict = ValidationVerdict::Fail;
    }

    let mut dois = Vec::new();
    let source_ref = v
        .get("source")
        .and_then(Value::as_str)
        .map(|s| {
            extract_dois(s, &mut dois);
            truncate_str(s, 220)
        })
        .unwrap_or_else(|| "Mazzanti et al. (2025), arXiv:2506.11655v1, Table III".to_string());

    let criterion = if let Some(lim) = v.get("limits").and_then(Value::as_object) {
        let med = lim
            .get("k1_median_abs_rel_dev_max")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.0}%", x * 100.0))
            .unwrap_or_else(|| "15%".to_string());
        let max = lim
            .get("k1_max_abs_rel_dev_max")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.0}%", x * 100.0))
            .unwrap_or_else(|| "25%".to_string());
        let n_pts = lim
            .get("n_primary_points")
            .and_then(Value::as_u64)
            .unwrap_or(8);
        let rho = lim
            .get("k2_spearman_min")
            .and_then(Value::as_f64)
            .map(|x| format!("{x:.2}"))
            .unwrap_or_else(|| "0.80".to_string());
        let k3 = lim
            .get("k3_ratio_abs_rel_dev_max")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.0}%", x * 100.0))
            .unwrap_or_else(|| "15%".to_string());
        let p95 = lim
            .get("k4_min_covered_p95")
            .and_then(Value::as_u64)
            .unwrap_or(6);
        let hw = lim
            .get("k4_p68_half_width_over_centre_max")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.0}%", x * 100.0))
            .unwrap_or_else(|| "20%".to_string());
        format!(
            "K1 median <= {med} & max <= {max} ({n_pts} pts); K2 Spearman >= {rho}; \
             K3 ratios <= {k3}; K4 p95 >= {p95}/{n_pts} & p68 hw <= {hw}"
        )
    } else {
        "kriter kaydı yok (limits bulunamadı)".to_string()
    };

    let mut parts: Vec<String> = Vec::new();
    if let Some(k1) = v.get("K1") {
        let st = k1.get("status").and_then(Value::as_str).unwrap_or("—");
        let med = k1
            .get("median_abs_rel_dev")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.2}%", x * 100.0))
            .unwrap_or_else(|| "—".to_string());
        let max = k1
            .get("max_abs_rel_dev")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.2}%", x * 100.0))
            .unwrap_or_else(|| "—".to_string());
        let worst = k1
            .get("worst_point_id")
            .and_then(Value::as_str)
            .unwrap_or("—");
        parts.push(format!("K1 {st} (median {med}, max {max} at {worst})"));
    }
    if let Some(k2) = v.get("K2") {
        let st = k2.get("status").and_then(Value::as_str).unwrap_or("—");
        let rho = k2
            .get("spearman")
            .and_then(Value::as_f64)
            .map(|x| format!("{x:.3}"))
            .unwrap_or_else(|| "—".to_string());
        parts.push(format!("K2 {st} (Spearman {rho})"));
    }
    if let Some(k3) = v.get("K3") {
        let st = k3.get("status").and_then(Value::as_str).unwrap_or("—");
        let failing_detail = k3
            .get("failing")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|ratio_id| {
                        let rd = k3
                            .get("scaling_ratios")
                            .and_then(|sr| sr.get(ratio_id))
                            .and_then(|r| r.get("rel_dev"))
                            .and_then(Value::as_f64);
                        match rd {
                            Some(x) => format!("{ratio_id} {:+.2}%", x * 100.0),
                            None => ratio_id.to_string(),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        if failing_detail.is_empty() {
            parts.push(format!("K3 {st}"));
        } else {
            parts.push(format!("K3 {st} ({failing_detail})"));
        }
    }
    if let Some(k4) = v.get("K4") {
        let st = k4.get("status").and_then(Value::as_str).unwrap_or("—");
        let cov = k4
            .get("n_covered_p95")
            .and_then(Value::as_u64)
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".to_string());
        let tot = k4
            .get("n_primary_points")
            .and_then(Value::as_u64)
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".to_string());
        parts.push(format!("K4 {st} (p95 {cov}/{tot})"));
    }
    let result = if parts.is_empty() {
        raw_overall.to_string()
    } else {
        parts.join("; ")
    };

    let is_post_hoc = v.get("post_hoc").and_then(Value::as_bool) == Some(true);
    let (blind_status, data_split) = if is_post_hoc {
        (BlindStatus::NotBlindPostHoc, DataSplitRole::CalibrationData)
    } else {
        (BlindStatus::Blind, DataSplitRole::IndependentValidation)
    };
    let step_s = v
        .get("step")
        .and_then(Value::as_str)
        .unwrap_or("seal opened");
    let note_s = v
        .get("note")
        .and_then(Value::as_str)
        .or_else(|| v.get("blind_note").and_then(Value::as_str))
        .unwrap_or("Sealed blind predictions; model and criteria unchanged.");
    let blind_note = truncate_str(&format!("Step {step_s}: {note_s}"), 180);

    ValidationEntry {
        id: ID.to_string(),
        name: NAME.to_string(),
        verdict,
        readable: true,
        dois,
        source_ref,
        criterion,
        result,
        blind_status,
        blind_note,
        data_split,
        source_file: rel.to_string(),
        error: None,
    }
}

fn build_tm17_entry(v: &Value, rel: &str) -> ValidationEntry {
    const ID: &str = "tm17_davis_realsurface";
    const NAME: &str = "TM.17: Geant4 RealSurface 2.2 DAVIS LUT screening (POST-HOC)";

    let Some(raw_verdict) = v.get("verdict").and_then(Value::as_str).map(str::trim) else {
        return unreadable_entry(ID, NAME, rel, "missing verdict field in results_tm17.json");
    };
    if raw_verdict.is_empty() {
        return unreadable_entry(ID, NAME, rel, "empty verdict field in results_tm17.json");
    }

    let verdict = match classify_verdict_str(raw_verdict) {
        ValidationVerdict::Fail => ValidationVerdict::Fail,
        ValidationVerdict::NotEvaluated => ValidationVerdict::NotEvaluated,
        ValidationVerdict::Pass => {
            // Post-hoc candidate screening on open KS.1/KS.4/KS.6 data must never count as PASS.
            let is_post_hoc = v.get("post_hoc").and_then(Value::as_bool).unwrap_or(true);
            let has_passed = v
                .pointer("/selection/passed")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
            if is_post_hoc || !has_passed {
                return unreadable_entry(
                    ID,
                    NAME,
                    rel,
                    &format!("invalid PASS verdict for TM.17 post-hoc screening ('{raw_verdict}')"),
                );
            }
            ValidationVerdict::Pass
        }
        ValidationVerdict::Unreadable => {
            return unreadable_entry(
                ID,
                NAME,
                rel,
                &format!("unrecognized verdict '{raw_verdict}' in results_tm17.json"),
            );
        }
    };

    let n_cand = v
        .pointer("/selection/candidates")
        .and_then(Value::as_object)
        .map(serde_json::Map::len)
        .unwrap_or(0);
    let n_passed = v
        .pointer("/selection/passed")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let n_prop = v
        .get("proposal")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let cum_total = v
        .pointer("/cumulative_candidate_count/total_tm12_to_tm17")
        .and_then(Value::as_u64);

    let result = match cum_total {
        Some(tot) => format!(
            "{raw_verdict} ({n_passed}/{n_cand} candidates passed, {n_prop} proposals; \
             {tot} cumulative TM.12-TM.17 candidates; KS.1/KS.4/KS.6 remain FAIL)"
        ),
        None => format!(
            "{raw_verdict} ({n_passed}/{n_cand} candidates passed, {n_prop} proposals; \
             post-hoc diagnostic only)"
        ),
    };

    let blind_note = v
        .get("status")
        .and_then(Value::as_str)
        .map(|s| truncate_str(s, 180))
        .unwrap_or_else(|| {
            "POST-HOC diagnostic over open KS.1, KS.4, KS.6 data (not a validation)".to_string()
        });

    ValidationEntry {
        id: ID.to_string(),
        name: NAME.to_string(),
        verdict,
        readable: true,
        dois: Vec::new(),
        source_ref:
            "Geant4 RealSurface 2.2 DAVIS LUTs vs open KS.1, KS.4, KS.6 datasets (post-hoc)"
                .to_string(),
        criterion: "Post-hoc screening on KS.1/KS.4 (S1-S4) & KS.6 (A1-A3); not blind validation"
            .to_string(),
        result,
        blind_status: BlindStatus::NotBlindPostHoc,
        blind_note,
        data_split: DataSplitRole::CalibrationData,
        source_file: rel.to_string(),
        error: None,
    }
}

fn build_tm19_entry(v: &Value, rel: &str) -> ValidationEntry {
    const ID: &str = "tm19_cherenkov_bgo";
    const NAME: &str = "TM.19: Frank-Tamm Cherenkov BGO B1-B3 timing check (POST-HOC)";

    let Some(raw_overall) = v.pointer("/verdict/overall").and_then(Value::as_str) else {
        return unreadable_entry(
            ID,
            NAME,
            rel,
            "missing verdict.overall in results_tm19.json",
        );
    };
    let mut verdict = classify_verdict_str(raw_overall);
    if verdict == ValidationVerdict::Unreadable {
        return unreadable_entry(
            ID,
            NAME,
            rel,
            &format!("unrecognized verdict.overall '{raw_overall}'"),
        );
    }
    let sub_fail = ["K1", "K2"].iter().any(|k| {
        v.get("verdict")
            .and_then(|node| node.get(*k))
            .and_then(|node| node.get("status"))
            .and_then(Value::as_str)
            .is_some_and(|st| classify_verdict_str(st) == ValidationVerdict::Fail)
    });
    if sub_fail && verdict == ValidationVerdict::Pass {
        verdict = ValidationVerdict::Fail;
    }

    let mut dois = Vec::new();
    if let Some(sm) = v.get("source_measurements") {
        let mut strs = Vec::new();
        collect_strings(sm, &mut strs);
        for s in &strs {
            extract_dois(s, &mut dois);
        }
    }
    let source_ref = v
        .pointer("/source_measurements/reference")
        .and_then(Value::as_str)
        .map(|s| truncate_str(s, 180))
        .unwrap_or_else(|| {
            "IEEE TRPMS 2024 (DOI 10.1109/trpms.2024.3518479), BGO B1-B3".to_string()
        });

    let lim_med = v
        .pointer("/verdict/K1/limit_median")
        .and_then(Value::as_f64)
        .map(|x| format!("{:.0}%", x * 100.0))
        .unwrap_or_else(|| "15%".to_string());
    let lim_max = v
        .pointer("/verdict/K1/limit_max")
        .and_then(Value::as_f64)
        .map(|x| format!("{:.0}%", x * 100.0))
        .unwrap_or_else(|| "25%".to_string());
    let criterion = format!(
        "K1 median <= {lim_med} & max <= {lim_max} (BGO B1-B3); \
         K2 fast-to-slow order match (post-hoc, not blind validation)"
    );

    let mut parts: Vec<String> = Vec::new();
    if let Some(k1) = v.pointer("/verdict/K1") {
        let st = k1.get("status").and_then(Value::as_str).unwrap_or("—");
        let med = k1
            .get("median_abs_rel_dev")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.1}%", x * 100.0))
            .unwrap_or_else(|| "—".to_string());
        let max = k1
            .get("max_abs_rel_dev")
            .and_then(Value::as_f64)
            .map(|x| format!("{:.1}%", x * 100.0))
            .unwrap_or_else(|| "—".to_string());
        parts.push(format!("K1 {st} (median {med}, max {max})"));
    }
    if let Some(k2) = v.pointer("/verdict/K2") {
        let st = k2.get("status").and_then(Value::as_str).unwrap_or("—");
        let order = k2
            .get("predicted_order_fast_to_slow")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" < ")
            })
            .unwrap_or_default();
        if order.is_empty() {
            parts.push(format!("K2 {st}"));
        } else {
            parts.push(format!("K2 {st} ({order})"));
        }
    }
    let result = if parts.is_empty() {
        raw_overall.to_string()
    } else {
        format!("{}; post-hoc on open KS.4 measurements", parts.join("; "))
    };

    let blind_note = v
        .get("status")
        .and_then(Value::as_str)
        .map(|s| truncate_str(s, 180))
        .unwrap_or_else(|| {
            "POST-HOC check on open KS.4 BGO measurements (not blind validation)".to_string()
        });

    ValidationEntry {
        id: ID.to_string(),
        name: NAME.to_string(),
        verdict,
        readable: true,
        dois,
        source_ref,
        criterion,
        result,
        blind_status: BlindStatus::NotBlindPostHoc,
        blind_note,
        data_split: DataSplitRole::CalibrationData,
        source_file: rel.to_string(),
        error: None,
    }
}

fn fallback_title(id: &str) -> String {
    match id {
        "stage2_xcom_semiconductors" => {
            "NIST XCOM SRD 8 semiconductor photon attenuation (Si, HPGe, GaAs, CdTe, CZT)"
                .to_string()
        }
        "stage3_czt_3d_fem_mc" => {
            "3D pixelated CZT FEM weighting potential & Monte Carlo transport".to_string()
        }
        "stage4_optics_realsurface" => {
            "Optical surface model & Geant4 RealSurface 2.2 LUTDAVIS comparison".to_string()
        }
        _ => id.replace('_', " "),
    }
}

fn extract_source_ref(id: &str, bj: Option<&Value>) -> String {
    if let Some(r) = bj.and_then(|v| v.get("reference")) {
        if let Some(c) = r.get("citation").and_then(Value::as_str) {
            return truncate_str(c, 160);
        }
        if let Some(s) = r.get("source").and_then(Value::as_str) {
            return truncate_str(s, 160);
        }
        if let Some(d) = r.get("description").and_then(Value::as_str) {
            return truncate_str(d, 160);
        }
        if let Some(arr) = r.get("sources").and_then(Value::as_array) {
            let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).take(2).collect();
            if !joined.is_empty() {
                return truncate_str(&joined.join("; "), 160);
            }
        }
        if let Some(arr) = r.get("datasets").and_then(Value::as_array) {
            let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).take(2).collect();
            if !joined.is_empty() {
                return truncate_str(&joined.join("; "), 160);
            }
        }
        if let Some(k) = r.get("kind").and_then(Value::as_str) {
            return k.to_string();
        }
    }
    match id {
        "stage2_xcom_semiconductors" => "NIST XCOM SRD 8 + PDG 2024".to_string(),
        "stage3_czt_3d_fem_mc" => {
            "3D Fourier reference + Lucchetta 2022 (arXiv:2204.00475)".to_string()
        }
        "stage4_optics_realsurface" => "Geant4 11.2.2 RealSurface 2.2 LUTDAVIS".to_string(),
        _ => "Recorded benchmark summary".to_string(),
    }
}

fn extract_criterion(bj: Option<&Value>, sum: Option<&Value>) -> String {
    if let Some(acc) = bj
        .and_then(|v| v.get("acceptance"))
        .and_then(Value::as_object)
    {
        let mut parts: Vec<String> = Vec::new();
        for (k, v) in acc {
            if matches!(
                k.as_str(),
                "origin"
                    | "written"
                    | "applies_to"
                    | "statistics"
                    | "additional"
                    | "unchanged_rules"
            ) || k.ends_with("_note")
                || k.ends_with("_definition")
            {
                continue;
            }
            let val_s = match v {
                Value::String(s) => truncate_str(s, 72),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            parts.push(format!("{k}: {val_s}"));
            if parts.len() >= 4 {
                break;
            }
        }
        if !parts.is_empty() {
            return truncate_str(&parts.join("; "), 200);
        }
    }
    if let Some(m) = sum
        .and_then(|v| v.get("metrics"))
        .and_then(Value::as_object)
    {
        let mut parts: Vec<String> = Vec::new();
        for (k, v) in m {
            if k.contains("criterion") {
                parts.push(format!("{k}={v}"));
            }
        }
        if !parts.is_empty() {
            return parts.join("; ");
        }
    }
    "kriter kaydı yok (benchmark.json/özet içinde kriter bulunamadı)".to_string()
}

fn extract_result_summary(
    id: &str,
    raw_verdict: &str,
    sum: Option<&Value>,
    local_res: Option<&Value>,
) -> String {
    let m = sum
        .and_then(|v| v.get("metrics"))
        .and_then(Value::as_object);
    if let Some(obj) = m {
        if let Some(reason) = obj.get("reason").and_then(Value::as_str) {
            return truncate_str(reason, 200);
        }
        if id == "c_sipm_noise_open_data" {
            let c1 = obj.get("s13360_1375cs_keysight");
            let c2 = obj.get("s13360_3075cs_keysight");
            if let (Some(a), Some(b)) = (c1, c2) {
                return format!(
                    "1375CS chi2/ndf={} (max {}%); 3075CS chi2/ndf={} (max {}%)",
                    val_num(a.get("chi2_ndf")),
                    val_num(a.get("max_abs_rel_dev_pct")),
                    val_num(b.get("chi2_ndf")),
                    val_num(b.get("max_abs_rel_dev_pct")),
                );
            }
        }
        if id == "d_cs137_resolution" {
            let b = obj.get("pre_registered_blind_lce_065");
            let p = obj.get("post_hoc_fresnel_tir_lce_030");
            if let (Some(bl), Some(ph)) = (b, p) {
                return format!(
                    "blind LCE=0.65: {}% (diff {} pp, FAIL); post-hoc LCE=0.30: {}% (diff {} pp) vs {}%",
                    val_num(bl.get("fwhm_pct")),
                    val_num(bl.get("diff_vs_meas_pp")),
                    val_num(ph.get("fwhm_pct")),
                    val_num(ph.get("diff_vs_meas_pp")),
                    val_num(obj.get("measured_fwhm_pct")),
                );
            }
        }
        if id == "h_shielding_build_up" {
            let h1_opt4 = val_num(obj.get("option4_g4_runs_h1"));
            let h2_cnt = val_num(obj.get("h2_archived_nyo3075_exceeding_15pct_count"));
            let h2_max = val_num(obj.get("h2_archived_nyo3075_max_abs_rel_diff_pct"));
            if let Some(liv) = obj.get("livermore_15_combinations") {
                return format!(
                    "option4 h1={h1_opt4}, h2 {h2_cnt}/48 >15% (max {h2_max}%); Livermore 15-case h1={}, h2 {}/60 >15% (max {}%)",
                    val_num(liv.get("h1_max_log_rel_dev")),
                    val_num(liv.get("h2_exceeding_count")),
                    val_num(liv.get("h2_max_abs_rel_diff_pct")),
                );
            }
            return format!("option4 h1={h1_opt4}, h2 {h2_cnt}/48 >15% (max {h2_max}%)");
        }
        if id == "e_ctr_lyso" {
            return format!(
                "LE {} ps ({}%), CFD {} ps ({}%) vs measured {} ps",
                val_num(obj.get("le_ctr_fwhm_ps")),
                val_num(obj.get("le_rel_diff_pct")),
                val_num(obj.get("cfd_ctr_fwhm_ps")),
                val_num(obj.get("cfd_rel_diff_pct")),
                val_num(obj.get("measured_ctr_fwhm_ps")),
            );
        }
        if id == "b_speed_accuracy" {
            return format!(
                "1T: {}x wall ({}x transport); 12T: {}x wall ({}x transport); d_int={} pp, d_full={} pp",
                val_num(obj.get("speedup_1thread_wall_x")),
                val_num(obj.get("speedup_1thread_transport_x")),
                val_num(obj.get("speedup_12thread_wall_x")),
                val_num(obj.get("speedup_12thread_transport_x")),
                val_num(obj.get("d_interaction_pp")),
                val_num(obj.get("d_full_energy_pp")),
            );
        }
        if id == "a_lod0_vs_g4" {
            return format!(
                "ref ({} pts) max |d|={}/{} pp; holdout ({} pts) max |d|={}/{} pp",
                val_num(obj.get("ref_points")),
                val_num(obj.get("ref_max_abs_d_interaction_pp")),
                val_num(obj.get("ref_max_abs_d_full_pp")),
                val_num(obj.get("holdout_points")),
                val_num(obj.get("holdout_max_abs_d_interaction_pp")),
                val_num(obj.get("holdout_max_abs_d_full_pp")),
            );
        }

        let mut kvs: Vec<String> = Vec::new();
        for (k, v) in obj {
            if k == "result_file" {
                continue;
            }
            match v {
                Value::Number(_) | Value::Bool(_) => kvs.push(format!("{k}={v}")),
                Value::String(s) if s.len() <= 40 => kvs.push(format!("{k}={s}")),
                _ => {}
            }
            if kvs.len() >= 5 {
                break;
            }
        }
        if !kvs.is_empty() {
            return truncate_str(&kvs.join(", "), 200);
        }
    }

    if let Some(vs) = local_res.and_then(|rv| rv.get("verdict").and_then(Value::as_str)) {
        return vs.to_string();
    }
    if !raw_verdict.is_empty() {
        raw_verdict.to_string()
    } else {
        "—".to_string()
    }
}

fn classify_blindness(
    bj: Option<&Value>,
    raw_verdict: &str,
    sum: Option<&Value>,
) -> (BlindStatus, String) {
    let low_v = raw_verdict.to_ascii_lowercase();
    let has_blind_tag = low_v.contains("blind");
    let has_posthoc_tag = low_v.contains("post-hoc") || low_v.contains("post_hoc");
    if has_blind_tag && has_posthoc_tag {
        return (BlindStatus::MixedBlindPostHoc, raw_verdict.to_string());
    }
    if has_posthoc_tag {
        return (BlindStatus::NotBlindPostHoc, raw_verdict.to_string());
    }

    if let Some(note) = sum
        .and_then(|s| s.pointer("/metrics/note"))
        .and_then(Value::as_str)
    {
        let ln = note.to_ascii_lowercase();
        if ln.contains("post-hoc") || ln.contains("post_hoc") || note.contains("biliniyordu") {
            return (BlindStatus::NotBlindPostHoc, truncate_str(note, 140));
        }
    }

    if let Some(v) = bj {
        let status_s = v.get("status").and_then(Value::as_str).unwrap_or("");
        let has_rerun = v.get("rerun_r2").is_some()
            || v.get("rerun_r3").is_some()
            || status_s.to_ascii_lowercase().contains("first run fail")
            || status_s.to_ascii_lowercase().contains("post-hoc");
        if has_rerun {
            if classify_verdict_str(raw_verdict) == ValidationVerdict::Fail {
                let note = "Pre-registered criterion evaluated \
                            (FAIL preserved; diagnostic/rerun also FAIL)";
                return (BlindStatus::Blind, note.to_string());
            }
            return (
                BlindStatus::NotBlindPostHoc,
                "Includes rerun / post-first-run fix recorded in benchmark.json".to_string(),
            );
        }

        let origin = v
            .pointer("/acceptance/origin")
            .and_then(Value::as_str)
            .unwrap_or("");
        let written = v
            .pointer("/acceptance/written")
            .and_then(Value::as_str)
            .unwrap_or("");
        let combined = format!("{origin} {written}").to_ascii_lowercase();
        let is_pre = combined.contains("before")
            || combined.contains("a priori")
            || combined.contains("fixed");
        if is_pre {
            let note = if !written.is_empty() { written } else { origin };
            return (BlindStatus::Blind, truncate_str(note, 140));
        }
    }

    (
        BlindStatus::Unknown,
        "Blindness metadata not recorded in JSON".to_string(),
    )
}

fn classify_data_split(
    id: &str,
    bj: Option<&Value>,
    raw_verdict: &str,
    local_res: Option<&Value>,
) -> DataSplitRole {
    let low_v = raw_verdict.to_ascii_lowercase();
    if low_v.contains("blind") && (low_v.contains("post-hoc") || low_v.contains("post_hoc")) {
        return DataSplitRole::MixedCalibAndHoldout;
    }
    if let Some(v) = bj {
        if v.get("holdout_rule")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            return DataSplitRole::MixedCalibAndHoldout;
        }
        let kind = v
            .pointer("/reference/kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_real_meas = kind.contains("measurement")
            || kind.contains("experimental")
            || kind.contains("open_data");
        if is_real_meas {
            let fit_in_acc = v
                .get("acceptance")
                .and_then(Value::as_object)
                .is_some_and(|acc| {
                    acc.keys()
                        .any(|k| k.starts_with("fit_") || k.contains("annealing"))
                });
            let fit_in_res = local_res.is_some_and(|rv| rv.get("w1b_annealing_fit").is_some());
            let explicit_no_fit = v
                .pointer("/qualitative_c3/fit_performed")
                .and_then(Value::as_bool)
                == Some(false)
                || v.pointer("/audit_c5/fit_performed")
                    .and_then(Value::as_bool)
                    == Some(false);
            if (fit_in_acc || fit_in_res) && !explicit_no_fit {
                return DataSplitRole::CalibrationData;
            }
            return DataSplitRole::IndependentValidation;
        }
    }
    if id.starts_with("stage5_") && id != "stage5_kicad_cli_drc" {
        return DataSplitRole::IndependentValidation;
    }
    DataSplitRole::CodeOrAnalytic
}

fn val_num(v: Option<&Value>) -> String {
    match v {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => "—".to_string(),
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn collect_strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| collect_strings(x, out)),
        _ => {}
    }
}

/// Extracts canonical DOI strings (`10.NNNN/suffix`) and Zenodo record URLs/IDs
/// (`zenodo.org/records/<id>` or `Zenodo <6+ digits>` -> `10.5281/zenodo.<id>`).
pub fn extract_dois(text: &str, out: &mut Vec<String>) {
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(p) = text[i..].find("10.") {
        let s = i + p;
        let mut j = s + 3;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j - (s + 3) >= 4 && j < b.len() && b[j] == b'/' {
            let mut k = j + 1;
            while k < b.len() && b[k].is_ascii_graphic() && !b",;)\"'[]".contains(&b[k]) {
                k += 1;
            }
            let doi = text[s..k].trim_end_matches('.').to_string();
            if k > j + 1 && !out.contains(&doi) {
                out.push(doi);
            }
            i = k;
        } else {
            i = s + 3;
        }
        if i >= text.len() {
            break;
        }
    }

    // Map Zenodo record URLs (e.g. https://zenodo.org/records/23512976) to canonical Zenodo DOI
    let mut zi = 0;
    let needle = "zenodo.org/records/";
    while let Some(p) = text[zi..].find(needle) {
        let start = zi + p + needle.len();
        let digits: String = text[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if digits.len() >= 6 {
            let doi = format!("10.5281/zenodo.{digits}");
            if !out.contains(&doi) {
                out.push(doi);
            }
        }
        zi = start;
        if zi >= text.len() {
            break;
        }
    }

    // Map explicit "Zenodo <digits>" citations when no 10.5281/zenodo.<digits> was present
    let mut wi = 0;
    let zword = "Zenodo ";
    while let Some(p) = text[wi..].find(zword) {
        let start = wi + p + zword.len();
        let rest = text[start..].trim_start_matches("record ");
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.len() >= 6 {
            let doi = format!("10.5281/zenodo.{digits}");
            if !out.contains(&doi) {
                out.push(doi);
            }
        }
        wi = start;
        if wi >= text.len() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn temp_workspace(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "df_yn3_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("validation/results")).unwrap();
        fs::create_dir_all(dir.join("validation/benchmarks")).unwrap();
        dir
    }

    #[test]
    fn real_repo_validation_status_is_honest_sorted_and_has_no_pass_pct() {
        let rep = read_validation_status(&repo_root());
        assert_eq!(rep.schema, VALIDATION_STATUS_SCHEMA);
        assert!(rep.read_only);
        assert!(rep.counts.fail >= 3, "expected known fails (c, d, h)");
        assert!(
            rep.counts.not_evaluated >= 1,
            "expected recorded NOT_EVALUATED sub-check (w2)"
        );
        assert_eq!(rep.counts.unreadable, 0, "{:?}", rep.source_files);
        assert_eq!(
            rep.counts.total,
            rep.counts.fail + rep.counts.not_evaluated + rep.counts.unreadable + rep.counts.pass
        );

        // Default ordering: all FAIL and NOT_EVALUATED must appear before the first PASS
        let first_pass = rep
            .entries
            .iter()
            .position(|e| e.verdict == ValidationVerdict::Pass)
            .expect("expected PASS entries");
        let last_non_pass = rep
            .entries
            .iter()
            .rposition(|e| e.verdict != ValidationVerdict::Pass)
            .expect("expected non-PASS entries");
        assert!(
            last_non_pass < first_pass,
            "FAIL/NOT_EVALUATED must be ordered before PASS"
        );

        // Known FAILs must stay FAIL (never elevated to PASS)
        assert!(
            rep.counts.fail >= 5,
            "expected known fails (c, d, h, ks9, tm19), got {}",
            rep.counts.fail
        );
        for known in [
            "c_sipm_noise_open_data",
            "d_cs137_resolution",
            "h_shielding_build_up",
            "ks9_fastic_ctr",
            "tm19_cherenkov_bgo",
        ] {
            let e = rep
                .entries
                .iter()
                .find(|x| x.id == known)
                .unwrap_or_else(|| panic!("missing {known}"));
            assert_eq!(e.verdict, ValidationVerdict::Fail, "{known}");
            assert!(!e.criterion.is_empty(), "{known} criterion");
            assert!(!e.result.is_empty(), "{known} result");
        }

        // KS.9 / KS.10 (4th blind CTR timing test): FAIL, Blind, IndependentValidation
        let ks9 = rep
            .entries
            .iter()
            .find(|x| x.id == "ks9_fastic_ctr")
            .unwrap();
        assert_eq!(ks9.verdict, ValidationVerdict::Fail);
        assert_eq!(ks9.blind_status, BlindStatus::Blind);
        assert_eq!(ks9.data_split, DataSplitRole::IndependentValidation);
        assert_eq!(ks9.source_file, "validation/ks9/comparison_ks9.json");
        assert!(ks9.source_ref.contains("2506.11655"), "{}", ks9.source_ref);
        assert!(
            ks9.result.contains("13.96%")
                && ks9.result.contains("28.31%")
                && ks9.result.contains("M4/M3")
                && ks9.result.contains("6/8"),
            "{}",
            ks9.result
        );

        // TM.17 (RealSurface 2.2 DAVIS screening): BULUNAMADI -> NOT_EVALUATED, NotBlindPostHoc, never PASS
        let tm17 = rep
            .entries
            .iter()
            .find(|x| x.id == "tm17_davis_realsurface")
            .unwrap();
        assert_eq!(tm17.verdict, ValidationVerdict::NotEvaluated);
        assert_ne!(tm17.verdict, ValidationVerdict::Pass);
        assert_eq!(tm17.blind_status, BlindStatus::NotBlindPostHoc);
        assert_eq!(tm17.data_split, DataSplitRole::CalibrationData);
        assert!(tm17.result.contains("BULUNAMADI"), "{}", tm17.result);

        // TM.19 (Frank-Tamm Cherenkov BGO): FAIL, NotBlindPostHoc, DOI extracted
        let tm19 = rep
            .entries
            .iter()
            .find(|x| x.id == "tm19_cherenkov_bgo")
            .unwrap();
        assert_eq!(tm19.verdict, ValidationVerdict::Fail);
        assert_eq!(tm19.blind_status, BlindStatus::NotBlindPostHoc);
        assert_eq!(tm19.data_split, DataSplitRole::CalibrationData);
        assert!(tm19.dois.iter().any(|d| d == "10.1109/trpms.2024.3518479"));
        assert!(
            tm19.result.contains("29.1%") && tm19.result.contains("K2 PASS"),
            "{}",
            tm19.result
        );

        // Calibration data and independent validation must both be represented and distinct
        assert!(rep.split_counts.independent_validation >= 1);
        assert!(rep.split_counts.calibration_data >= 1);
        let c_entry = rep
            .entries
            .iter()
            .find(|x| x.id == "c_sipm_noise_open_data")
            .unwrap();
        assert_eq!(c_entry.data_split, DataSplitRole::CalibrationData);
        assert!(c_entry.dois.iter().any(|d| d == "10.5281/zenodo.10639136"));

        let d_entry = rep
            .entries
            .iter()
            .find(|x| x.id == "d_cs137_resolution")
            .unwrap();
        assert_eq!(d_entry.blind_status, BlindStatus::MixedBlindPostHoc);
        assert_eq!(d_entry.data_split, DataSplitRole::MixedCalibAndHoldout);
        assert!(d_entry.dois.iter().any(|d| d == "10.5281/zenodo.23512976"));

        let e_entry = rep.entries.iter().find(|x| x.id == "e_ctr_lyso").unwrap();
        assert_eq!(e_entry.data_split, DataSplitRole::IndependentValidation);
        assert_eq!(e_entry.blind_status, BlindStatus::Blind);

        // Serialized JSON must NEVER contain a pass percentage / pass rate key
        let json_str = serde_json::to_string(&rep).unwrap().to_ascii_lowercase();
        for forbidden in ["pass_pct", "pass_rate", "success_pct", "success_rate"] {
            assert!(
                !json_str.contains(forbidden),
                "response must not include {forbidden}"
            );
        }
    }

    #[test]
    fn corrupt_and_missing_files_are_marked_unreadable_never_pass() {
        // 1. Missing run_all_summary.json -> UNREADABLE, pass == 0
        let tmp_missing = temp_workspace("missing");
        let rep_missing = read_validation_status(&tmp_missing);
        assert_eq!(rep_missing.counts.pass, 0);
        assert_eq!(rep_missing.counts.unreadable, 1);
        assert_eq!(
            rep_missing.entries[0].verdict,
            ValidationVerdict::Unreadable
        );
        assert!(!rep_missing.entries[0].readable);
        assert!(rep_missing.entries[0].result.contains("okunamadı"));
        let _ = fs::remove_dir_all(&tmp_missing);

        // 2. Corrupt run_all_summary.json (truncated JSON) -> UNREADABLE, pass == 0
        let tmp_corrupt = temp_workspace("corrupt_summary");
        fs::write(
            tmp_corrupt.join("validation/results/run_all_summary.json"),
            "{ \"results\": [ { \"id\": \"a\", ",
        )
        .unwrap();
        let rep_corrupt = read_validation_status(&tmp_corrupt);
        assert_eq!(rep_corrupt.counts.pass, 0);
        assert_eq!(rep_corrupt.counts.unreadable, 1);
        assert!(!rep_corrupt.source_files[0].readable);
        assert!(rep_corrupt.entries[0].result.contains("okunamadı"));
        let _ = fs::remove_dir_all(&tmp_corrupt);

        // 3. Valid run_all_summary claiming PASS, but corrupt per-benchmark result.json and
        //    invalid UTF-8 benchmark.json must override to UNREADABLE and NEVER count as PASS.
        let tmp_mixed = temp_workspace("corrupt_bench");
        fs::write(
            tmp_mixed.join("validation/results/run_all_summary.json"),
            serde_json::json!({
                "schema": "detforge.validation.run_all/v2",
                "results": [
                    { "id": "b_corrupt_res", "verdict": "PASS", "metrics": { "exit_code": 0 } },
                    { "id": "b_bad_utf8", "verdict": "PASS", "metrics": { "exit_code": 0 } },
                    { "id": "b_good_fail", "verdict": "FAIL", "metrics": { "reason": "exceeded" } },
                    { "id": "b_not_eval", "verdict": "NOT_EVALUATED", "metrics": { "reason": "missing data" } },
                    { "id": "b_good_pass", "verdict": "PASS", "metrics": { "exit_code": 0 } },
                    { "id": "stage5_neutron_chn_kicad", "verdict": "PASS", "metrics": {} }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            tmp_mixed.join("validation/results/stage5_results.json"),
            "not valid json!!!",
        )
        .unwrap();
        fs::create_dir_all(tmp_mixed.join("validation/benchmarks/b_corrupt_res")).unwrap();
        fs::write(
            tmp_mixed.join("validation/benchmarks/b_corrupt_res/result.json"),
            "{ broken",
        )
        .unwrap();
        fs::create_dir_all(tmp_mixed.join("validation/benchmarks/b_bad_utf8")).unwrap();
        fs::write(
            tmp_mixed.join("validation/benchmarks/b_bad_utf8/benchmark.json"),
            [0xff_u8, 0xfe_u8, 0x00_u8],
        )
        .unwrap();

        let rep = read_validation_status(&tmp_mixed);
        assert_eq!(rep.counts.fail, 1);
        assert_eq!(rep.counts.not_evaluated, 1);
        assert_eq!(rep.counts.unreadable, 3);
        assert_eq!(rep.counts.pass, 1);
        assert_eq!(rep.counts.total, 6);

        let verdicts: Vec<ValidationVerdict> = rep.entries.iter().map(|e| e.verdict).collect();
        assert_eq!(
            verdicts,
            vec![
                ValidationVerdict::Fail,
                ValidationVerdict::NotEvaluated,
                ValidationVerdict::Unreadable,
                ValidationVerdict::Unreadable,
                ValidationVerdict::Unreadable,
                ValidationVerdict::Pass,
            ]
        );
        for bad_id in ["b_corrupt_res", "b_bad_utf8", "stage5_neutron_chn_kicad"] {
            let e = rep.entries.iter().find(|x| x.id == bad_id).unwrap();
            assert_eq!(e.verdict, ValidationVerdict::Unreadable, "{bad_id}");
            assert!(!e.readable, "{bad_id}");
            assert!(e.result.contains("okunamadı"), "{bad_id}: {}", e.result);
        }
        let _ = fs::remove_dir_all(&tmp_mixed);
    }

    #[test]
    fn criteria_status_text_never_turns_negation_into_pass() {
        assert_eq!(
            classify_criteria_status("all passed"),
            ValidationVerdict::Pass
        );
        assert_eq!(
            classify_criteria_status(" All Passed. "),
            ValidationVerdict::Pass
        );
        for bad in ["all passed except X failed", "2 failed"] {
            assert_eq!(
                classify_criteria_status(bad),
                ValidationVerdict::Fail,
                "{bad}"
            );
        }
        for odd in [
            "not all passed yet",
            "all passed except X",
            "mostly all passed",
        ] {
            assert_ne!(
                classify_criteria_status(odd),
                ValidationVerdict::Pass,
                "{odd}"
            );
        }
    }

    #[test]
    fn local_fail_overrides_summary_pass_and_is_flagged() {
        let dir = temp_workspace("conflict");
        fs::write(
            dir.join("validation/results/run_all_summary.json"),
            serde_json::json!({"results": [
                {"id": "x_conflict", "verdict": "PASS", "metrics": {}},
                {"id": "x_agree", "verdict": "PASS", "metrics": {}}
            ]})
            .to_string(),
        )
        .unwrap();
        for (id, body) in [
            ("x_conflict", serde_json::json!({"all_pass": false})),
            ("x_agree", serde_json::json!({"verdict": "PASS"})),
        ] {
            fs::create_dir_all(dir.join(format!("validation/benchmarks/{id}"))).unwrap();
            fs::write(
                dir.join(format!("validation/benchmarks/{id}/result.json")),
                body.to_string(),
            )
            .unwrap();
        }
        let rep = read_validation_status(&dir);
        let c = rep.entries.iter().find(|e| e.id == "x_conflict").unwrap();
        assert_eq!(c.verdict, ValidationVerdict::Fail);
        assert!(c.result.contains("TUTARSIZLIK"), "{}", c.result);
        let a = rep.entries.iter().find(|e| e.id == "x_agree").unwrap();
        assert_eq!(a.verdict, ValidationVerdict::Pass);
        assert!(!a.result.contains("TUTARSIZLIK"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage5_claims_come_from_json_and_missing_criterion_is_neutral() {
        let dir = temp_workspace("stage5_prov");
        fs::write(
            dir.join("validation/results/run_all_summary.json"),
            serde_json::json!({"results": [
                {"id": "stage5_neutron_chn_kicad", "verdict": "PASS", "metrics": {}},
                {"id": "no_crit", "verdict": "PASS", "metrics": {}}
            ]})
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.join("validation/results/stage5_results.json"),
            serde_json::json!({
                "ej299_33_psd": {"status": "PASS", "dataset": "Zenodo 1",
                    "runs": {"detforge_raw_match_paper": {"n_pulses": 7}}},
                "ne213a_ej305_psd": {"status": "PASS", "dataset": "Zenodo 2",
                    "slices": [{"a": 1}, {"a": 2}], "blind": true},
                "ortec_chn_real": {"status": "PASS", "parsed_ok": 1, "total_files": 1,
                    "gates_tuned": true}
            })
            .to_string(),
        )
        .unwrap();
        let rep = read_validation_status(&dir);
        let g = |id: &str| rep.entries.iter().find(|e| e.id == id).unwrap().clone();
        let ej = g("stage5_ej299_33_psd");
        assert_eq!(ej.blind_status, BlindStatus::Unknown);
        assert_eq!(ej.data_split, DataSplitRole::Unknown);
        assert!(ej.name.contains("7 waveforms") && !ej.name.contains("14,404"));
        let ne = g("stage5_ne213a_ej305_psd");
        assert_eq!(ne.blind_status, BlindStatus::Blind);
        assert_eq!(ne.data_split, DataSplitRole::IndependentValidation);
        assert!(ne.criterion.contains("2 recorded slices") && !ne.criterion.contains("14"));
        assert!(!ne.result.contains("1000"));
        let chn = g("stage5_ortec_chn_real");
        assert_eq!(chn.blind_status, BlindStatus::NotBlindPostHoc);
        assert_ne!(chn.data_split, DataSplitRole::IndependentValidation);
        assert_eq!(rep.split_counts.unknown, 2); // ej299 + tuned chn

        let nc = g("no_crit");
        assert!(!nc.criterion.contains("Pre-registered"), "{}", nc.criterion);
        assert!(nc.criterion.contains("kriter kaydı yok"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage5_provenance_negative_flags_override_conflicting_positive_flags() {
        let cases = [
            serde_json::json!({"blind": false, "gates_tuned": false, "dataset": "Zenodo 1"}),
            serde_json::json!({"tuned": true, "gates_tuned": false, "dataset": "Zenodo 1"}),
            serde_json::json!({"blind": true, "tuned": true, "dataset": "Zenodo 1"}),
            serde_json::json!({"blind": true, "gates_tuned": true, "dataset": "Zenodo 1"}),
            serde_json::json!({
                "blind": false,
                "data_split": "independent_validation",
                "dataset": "Zenodo 1"
            }),
            serde_json::json!({
                "tuned": true,
                "data_split": "independent_validation",
                "dataset": "Zenodo 1"
            }),
        ];
        for node in &cases {
            let (blind, note, split) = stage5_provenance(node);
            assert_eq!(blind, BlindStatus::NotBlindPostHoc, "{node}");
            assert_eq!(split, DataSplitRole::Unknown, "{node}");
            assert!(note.contains("Conflicting"), "{node}: {note}");
        }

        // End-to-end check: conflicting stage5 entry must never count as independent validation.
        let dir = temp_workspace("stage5_conflict");
        fs::write(
            dir.join("validation/results/run_all_summary.json"),
            serde_json::json!({"results": [
                {"id": "stage5_neutron_chn_kicad", "verdict": "PASS", "metrics": {}}
            ]})
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.join("validation/results/stage5_results.json"),
            serde_json::json!({
                "ej299_33_psd": {
                    "status": "PASS",
                    "dataset": "Zenodo 7754573",
                    "blind": false,
                    "gates_tuned": false
                }
            })
            .to_string(),
        )
        .unwrap();
        let rep = read_validation_status(&dir);
        let ej = rep
            .entries
            .iter()
            .find(|e| e.id == "stage5_ej299_33_psd")
            .unwrap();
        assert_eq!(ej.blind_status, BlindStatus::NotBlindPostHoc);
        assert_eq!(ej.data_split, DataSplitRole::Unknown);
        assert_eq!(rep.split_counts.independent_validation, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage5_provenance_requires_non_empty_dataset_and_explicit_blind_or_split() {
        for node in [
            serde_json::json!({"blind": true, "dataset": null}),
            serde_json::json!({"blind": true, "dataset": ""}),
            serde_json::json!({"blind": true, "dataset": "   "}),
            serde_json::json!({"blind": true, "dataset": 123}),
            serde_json::json!({"blind": true}),
            serde_json::json!({"gates_tuned": false, "dataset": "Zenodo 7754573"}),
            serde_json::json!({"tuned": false, "dataset": "Zenodo 7754573"}),
        ] {
            let (blind, _, split) = stage5_provenance(&node);
            assert_eq!(blind, BlindStatus::Blind, "{node}");
            assert_eq!(split, DataSplitRole::Unknown, "{node}");
        }

        let blind_with_dataset = serde_json::json!({"blind": true, "dataset": "Zenodo 7754573"});
        let (blind, _, split) = stage5_provenance(&blind_with_dataset);
        assert_eq!(blind, BlindStatus::Blind);
        assert_eq!(split, DataSplitRole::IndependentValidation);

        let explicit_indep = serde_json::json!({
            "gates_tuned": false,
            "data_split": "independent_validation",
            "dataset": "Zenodo 7754573"
        });
        let (blind, _, split) = stage5_provenance(&explicit_indep);
        assert_eq!(blind, BlindStatus::Blind);
        assert_eq!(split, DataSplitRole::IndependentValidation);

        let tuned_calib = serde_json::json!({
            "gates_tuned": true,
            "data_split": "calibration_data",
            "dataset": "Zenodo 7754573"
        });
        let (blind, _, split) = stage5_provenance(&tuned_calib);
        assert_eq!(blind, BlindStatus::NotBlindPostHoc);
        assert_eq!(split, DataSplitRole::CalibrationData);

        // Unrecognized or non-string data_split must NOT silently promote to IndependentValidation.
        for bad_split in [
            serde_json::json!({"blind": true, "data_split": "calibration", "dataset": "Zenodo 7754573"}),
            serde_json::json!({"blind": true, "data_split": "train", "dataset": "Zenodo 7754573"}),
            serde_json::json!({"blind": true, "data_split": 42, "dataset": "Zenodo 7754573"}),
        ] {
            let (blind, _, split) = stage5_provenance(&bad_split);
            assert_eq!(blind, BlindStatus::Blind, "{bad_split}");
            assert_eq!(split, DataSplitRole::Unknown, "{bad_split}");
        }
    }

    #[test]
    fn blocked_subcheck_does_not_assume_blind_or_independent() {
        let bj = serde_json::json!({"title": "t"});
        let res = serde_json::json!({"acceptance_checks": {"k": {"status": "NOT_EVALUATED", "note": "n"}}});
        let out = extract_blocked_subchecks("p", Some(&bj), &res, "r.json");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].blind_status, BlindStatus::Unknown);
        assert_ne!(out[0].data_split, DataSplitRole::IndependentValidation);
        assert!(!out[0].criterion.contains("Pre-registered"));
    }

    #[test]
    fn doi_extractor_handles_standard_and_zenodo_forms() {
        let mut out = Vec::new();
        extract_dois(
            "See https://doi.org/10.26565/2312-4334-2025-4-71, \
             https://zenodo.org/records/23512976, and Zenodo 7754573.",
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                "10.26565/2312-4334-2025-4-71",
                "10.5281/zenodo.23512976",
                "10.5281/zenodo.7754573",
            ]
        );
    }

    #[test]
    fn ks9_tm17_tm19_missing_or_corrupt_files_are_unreadable_never_pass() {
        // 1. Existing validation/ks9 directory with missing comparison_ks9.json -> UNREADABLE, never PASS
        let tmp_missing = temp_workspace("ks9_missing");
        fs::write(
            tmp_missing.join("validation/results/run_all_summary.json"),
            serde_json::json!({ "results": [] }).to_string(),
        )
        .unwrap();
        fs::create_dir_all(tmp_missing.join("validation/ks9")).unwrap();
        let rep_missing = read_validation_status(&tmp_missing);
        assert_eq!(rep_missing.counts.pass, 0);
        assert_eq!(rep_missing.counts.unreadable, 1);
        let ks9_m = rep_missing
            .entries
            .iter()
            .find(|e| e.id == "ks9_fastic_ctr")
            .expect("ks9 entry");
        assert_eq!(ks9_m.verdict, ValidationVerdict::Unreadable);
        assert!(!ks9_m.readable);
        assert!(ks9_m.result.contains("okunamadı"), "{}", ks9_m.result);
        assert!(rep_missing
            .source_files
            .iter()
            .any(|f| f.path == "validation/ks9/comparison_ks9.json" && !f.readable));
        let _ = fs::remove_dir_all(&tmp_missing);

        // 2. Corrupt JSON in ks9/tm17/tm19 -> all UNREADABLE, pass == 0
        let tmp_corrupt = temp_workspace("ks9_tm17_tm19_corrupt");
        fs::write(
            tmp_corrupt.join("validation/results/run_all_summary.json"),
            serde_json::json!({ "results": [] }).to_string(),
        )
        .unwrap();
        fs::create_dir_all(tmp_corrupt.join("validation/ks9")).unwrap();
        fs::create_dir_all(tmp_corrupt.join("validation/tm17")).unwrap();
        fs::create_dir_all(tmp_corrupt.join("validation/tm19")).unwrap();
        fs::write(
            tmp_corrupt.join("validation/ks9/comparison_ks9.json"),
            "{ broken ks9 json",
        )
        .unwrap();
        fs::write(
            tmp_corrupt.join("validation/tm17/results_tm17.json"),
            "not json",
        )
        .unwrap();
        fs::write(
            tmp_corrupt.join("validation/tm19/results_tm19.json"),
            "{ \"verdict\": {} }",
        )
        .unwrap();

        let rep_corrupt = read_validation_status(&tmp_corrupt);
        assert_eq!(rep_corrupt.counts.pass, 0);
        assert_eq!(rep_corrupt.counts.unreadable, 3);
        for id in [
            "ks9_fastic_ctr",
            "tm17_davis_realsurface",
            "tm19_cherenkov_bgo",
        ] {
            let e = rep_corrupt
                .entries
                .iter()
                .find(|x| x.id == id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert_eq!(e.verdict, ValidationVerdict::Unreadable, "{id}");
            assert!(!e.readable, "{id}");
            assert!(e.result.contains("okunamadı"), "{id}: {}", e.result);
        }
        let _ = fs::remove_dir_all(&tmp_corrupt);

        // 3. Schema/honesty guards: missing overall in ks9, bogus PASS in post-hoc tm17,
        //    and overall PASS contradicted by K1 FAIL in ks9.
        let ks9_no_overall = build_ks9_entry(
            &serde_json::json!({ "task": "KS.10" }),
            "validation/ks9/comparison_ks9.json",
        );
        assert_eq!(ks9_no_overall.verdict, ValidationVerdict::Unreadable);
        assert!(!ks9_no_overall.readable);

        let ks9_subfail = build_ks9_entry(
            &serde_json::json!({
                "overall": "PASS",
                "K1": { "status": "FAIL", "median_abs_rel_dev": 0.2, "max_abs_rel_dev": 0.3 }
            }),
            "validation/ks9/comparison_ks9.json",
        );
        assert_eq!(ks9_subfail.verdict, ValidationVerdict::Fail);

        let tm17_bogus_pass = build_tm17_entry(
            &serde_json::json!({
                "verdict": "PASS",
                "post_hoc": true,
                "selection": { "passed": [] }
            }),
            "validation/tm17/results_tm17.json",
        );
        assert_eq!(tm17_bogus_pass.verdict, ValidationVerdict::Unreadable);
        assert_ne!(tm17_bogus_pass.verdict, ValidationVerdict::Pass);
    }
}
