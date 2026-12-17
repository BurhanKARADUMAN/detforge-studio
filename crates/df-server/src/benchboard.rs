//! Validation dashboard data: GET /api/benchmarks.
//! Everything is derived from `docs/VALIDATION.md` (§1 and §7 tables) and
//! `validation/benchmarks/*/benchmark.json`. No number or verdict is written by hand here.

use serde_json::{json, Value};
use std::path::Path;

/// One table row of VALIDATION.md: (id, verdict/status text, reason text).
struct Row {
    status: String,
    reason: String,
}

fn strip_md(s: &str) -> String {
    s.replace("**", "").replace('`', "").trim().to_string()
}

fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix("| ").unwrap_or(t);
    let t = t.strip_suffix(" |").unwrap_or(t);
    // " | " (not a bare '|') separates cells; "|Δ|" inside a cell stays intact.
    t.split(" | ").map(|c| c.trim().to_string()).collect()
}

/// Returns (id, Row) for table rows of §1 (`id — title | **V** | reason`) and §7 (`x | topic | status | note`).
fn parse_tables(md: &str) -> Vec<(String, Row)> {
    let mut out = Vec::new();
    let mut section = 0u8;
    for line in md.lines() {
        if line.starts_with("## ") {
            section = if line.starts_with("## 1.") {
                1
            } else if line.starts_with("## 7.") {
                7
            } else {
                0
            };
            continue;
        }
        if !line.starts_with('|') {
            continue;
        }
        let c = cells(line);
        match section {
            1 if c.len() >= 3 && c[0].starts_with('`') => {
                let id = c[0].trim_start_matches('`');
                let id = id.split('`').next().unwrap_or("").to_string();
                out.push((
                    id,
                    Row {
                        status: strip_md(&c[1]),
                        reason: c[2..].join(" | "),
                    },
                ));
            }
            7 if c.len() >= 4 && c[0].len() == 1 && c[0] != "-" && c[0] != "id" => {
                // §7 rows carry the single-letter prefix; the full id is resolved later.
                out.push((
                    c[0].clone(),
                    Row {
                        status: strip_md(&c[2]),
                        reason: c[3..].join(" | "),
                    },
                ));
            }
            _ => {}
        }
    }
    out
}

fn clause_has_unresolved_fail(clause_up: &str) -> bool {
    if !clause_up.contains("FAIL") {
        return false;
    }
    // Clauses like "ilk koşu FAIL (6 hata), düzeltme sonrası PASS" or
    // "p3 ilk koşu FAIL, r2 (SPR) hâlâ FAIL, r3 (PPR) PASS" record the
    // historical first-run failure alongside a later verified PASS.
    let last_fail = clause_up.rfind("FAIL").unwrap_or(0);
    let last_pass = clause_up.rfind("PASS");
    !matches!(last_pass, Some(p) if p > last_fail)
}

fn classify(status: &str, bench_status: &str) -> &'static str {
    let up = status.to_uppercase();
    if bench_status == "blocked" || up.contains("BLOCKED") {
        "BLOCKED"
    } else if up.split([';', '/']).any(clause_has_unresolved_fail) {
        "FAIL"
    } else if up.contains("DEĞERLENDİRİLMEDİ") || up.contains("NOT EVALUATED") {
        "NOT_EVALUATED"
    } else if up.contains("PASS") {
        "PASS"
    } else {
        "UNKNOWN"
    }
}

fn collect_strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| collect_strings(x, out)),
        _ => {}
    }
}

/// Finds DOI strings ("10.NNNN/suffix") in free text.
fn find_dois(text: &str, out: &mut Vec<String>) {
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
            while k < b.len() && !b[k].is_ascii_whitespace() && !b",;)\"'".contains(&b[k]) {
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
}

fn find_dates(text: &str, out: &mut Vec<String>) {
    let b = text.as_bytes();
    for s in 0..b.len().saturating_sub(9) {
        let w = &b[s..s + 10];
        let ok = w.iter().enumerate().all(|(k, c)| match k {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
        if ok && (s == 0 || !b[s - 1].is_ascii_digit()) {
            let d = text[s..s + 10].to_string();
            if !out.contains(&d) {
                out.push(d);
            }
        }
    }
}

pub fn benchmarks_json(root: &Path) -> Result<Value, String> {
    let md_path = root.join("docs").join("VALIDATION.md");
    let md =
        std::fs::read_to_string(&md_path).map_err(|e| format!("{}: {e}", md_path.display()))?;
    let rows = parse_tables(&md);
    let dir = root.join("validation").join("benchmarks");
    let mut ids: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join("benchmark.json").is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    ids.sort();
    let mut items = Vec::new();
    for id in ids {
        let bj_path = dir.join(&id).join("benchmark.json");
        let bj: Value = std::fs::read_to_string(&bj_path)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
            .map_err(|e| format!("{}: {e}", bj_path.display()))?;
        let letter = id.split('_').next().unwrap_or("");
        let row = rows
            .iter()
            .find(|(k, _)| *k == id)
            .or_else(|| rows.iter().find(|(k, _)| k == letter));
        let bstatus = bj["status"].as_str().unwrap_or("");
        let (status_text, reason) = match row {
            Some((_, r)) => (r.status.clone(), r.reason.clone()),
            None => (String::new(), String::new()),
        };
        let verdict = if row.is_some() {
            classify(&status_text, bstatus)
        } else {
            "NOT_EVALUATED"
        };
        let reason = if row.is_some() {
            reason
        } else {
            "ÖLÇÜLMEDİ: VALIDATION.md'de bu benchmark için satır yok".to_string()
        };
        let mut strings = Vec::new();
        collect_strings(&bj["reference"], &mut strings);
        let mut dois = Vec::new();
        for s in &strings {
            find_dois(s, &mut dois);
        }
        let mut date_src = vec![bstatus.to_string()];
        if let Some(s) = bj["rerun_r2"]["registered"].as_str() {
            date_src.push(s.to_string());
        }
        let mut dates = Vec::new();
        for s in &date_src {
            find_dates(s, &mut dates);
        }
        dates.sort();
        items.push(json!({
            "id": id,
            "title": bj["title"],
            "verdict": verdict,
            "status_text": status_text,
            "reason": reason,
            "date": dates.last(),
            "dates": dates,
            "reference_kind": bj["reference"]["kind"],
            "sources": strings,
            "dois": dois,
            "blocked_reason": bj["blocked_reason"],
        }));
    }
    let count = |v: &str| items.iter().filter(|i| i["verdict"] == v).count();
    Ok(json!({
        "source": ["docs/VALIDATION.md", "validation/benchmarks/*/benchmark.json"],
        "counts": {
            "PASS": count("PASS"), "FAIL": count("FAIL"),
            "BLOCKED": count("BLOCKED"), "NOT_EVALUATED": count("NOT_EVALUATED"),
            "UNKNOWN": count("UNKNOWN"), "total": items.len(),
        },
        "benchmarks": items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn cells_keep_inner_pipes() {
        let c = cells("| `a_x` — T | **PASS** | max |Δ| 0.9 pp |");
        assert_eq!(c.len(), 3);
        assert_eq!(c[2], "max |Δ| 0.9 pp");
    }

    #[test]
    fn doi_and_date_extraction() {
        let mut d = Vec::new();
        find_dois(
            "see https://doi.org/10.1016/j.nima.2020.1, and 10.5281/zenodo.1.",
            &mut d,
        );
        assert_eq!(d, vec!["10.1016/j.nima.2020.1", "10.5281/zenodo.1"]);
        let mut t = Vec::new();
        find_dates("run 2026-12-08: first run", &mut t);
        assert_eq!(t, vec!["2026-12-08"]);
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn board_matches_validation_md_and_shows_failures() {
        let v = benchmarks_json(&root()).unwrap();
        let items = v["benchmarks"].as_array().unwrap();
        assert!(items.len() >= 18);
        let verdict = |id: &str| {
            items.iter().find(|i| i["id"] == id).unwrap()["verdict"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(verdict("a_lod0_vs_g4"), "PASS");
        assert_eq!(verdict("b_speed_accuracy"), "PASS");
        assert_eq!(verdict("c_sipm_noise_open_data"), "FAIL");
        assert_eq!(verdict("d_cs137_resolution"), "PASS");
        assert_eq!(verdict("e_ctr_lyso"), "PASS");
        assert_eq!(verdict("g_shielding_narrow_beam"), "PASS");
        assert_eq!(verdict("h_shielding_build_up"), "PASS");
        assert_eq!(verdict("i_dead_time_pileup"), "PASS");
        assert_eq!(verdict("j_line_library_ensdf"), "PASS");
        assert_eq!(verdict("k_currie_mda_mc"), "PASS");
        assert_eq!(verdict("l_cosmic_muon_flux_pdg"), "PASS");
        assert_eq!(verdict("m_accidental_coincidence_mc"), "PASS");
        assert_eq!(verdict("n_highland_mcs_g4"), "PASS");
        assert_eq!(verdict("o_poca_phantom"), "PASS");
        assert_eq!(verdict("p_hecht_ramo_fem"), "PASS");
        assert_eq!(verdict("s_pcb_parasitics_tia"), "PASS");
        assert_eq!(verdict("t_optics_lod15"), "PASS");
        assert_eq!(verdict("u_daq_dsp_tdc"), "PASS");
        assert_eq!(verdict("w_radiation_aging"), "PASS");
        assert_eq!(verdict("x_imaging_recon"), "PASS");
        assert_eq!(verdict("y_neutron_psd"), "PASS");
        assert_eq!(v["counts"]["PASS"], 25);
        assert_eq!(v["counts"]["FAIL"], 1);
        assert_eq!(v["counts"]["BLOCKED"], 0);
        assert_eq!(v["counts"]["NOT_EVALUATED"], 0);
        assert_eq!(v["counts"]["UNKNOWN"], 0);
        // every benchmark has a non-empty reason
        assert!(items
            .iter()
            .all(|i| !i["reason"].as_str().unwrap().is_empty()));
    }
}
