//! `df-studio batch` — batch experiment / sweep runner.
//!
//! A *matrix* file (JSON or a TOML subset) describes a parameter matrix:
//! either explicit `jobs` or `axes` (key → value list) expanded as a
//! Cartesian product. Every cell runs the full pipeline (`Orchestrator::run_detailed`)
//! and appends one record to a reproducible JSONL experiment log
//! (`batch.jsonl`); summaries are regenerated from the log as CSV + Markdown.
//!
//! Resume: `--resume` skips jobs whose `job_id` is already logged as `ok`.
//! `job_id` is content-addressed (SHA-256 of project + overrides + lod + spice),
//! so it is stable across runs and independent of job order.
//!
//! The log carries no wall-clock timestamps: the same matrix always produces
//! the same `job_id`s and the same record order (job index), which is what the
//! integration tests assert on.

use crate::{bad, print_json, CliFailure};
use df_core::{sha256_bytes, DfError, ErrorKind};
use df_orchestrator::{HardwareSummary, Orchestrator, RunOptions, StageStatus};
use df_schema::FidelityLevel;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Bump when the record schema changes; old logs stay readable via `schema`.
const LOG_SCHEMA: u32 = 1;

// ------------------------------------------------------------------ matrix parsing

fn scalar_to_string(v: &serde_json::Value) -> Result<String, String> {
    match v {
        serde_json::Value::String(s) => Ok(s.clone()),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        serde_json::Value::Bool(b) => Ok(b.to_string()),
        other => Err(format!("expected a scalar, found {other}")),
    }
}

fn parse_kv_list(v: &serde_json::Value) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    match v {
        serde_json::Value::Object(map) => {
            for (k, val) in map {
                out.insert(k.clone(), scalar_to_string(val)?);
            }
        }
        serde_json::Value::Array(items) => {
            for it in items {
                let s = scalar_to_string(it)?;
                let (k, val) = s
                    .split_once('=')
                    .ok_or_else(|| format!("expected KEY=VALUE, got '{s}'"))?;
                out.insert(k.trim().to_string(), val.trim().to_string());
            }
        }
        other => {
            return Err(format!(
                "overrides must be an object or a KEY=VALUE array, found {other}"
            ))
        }
    }
    Ok(out)
}

fn parse_overrides_field(
    v: Option<&serde_json::Value>,
) -> Result<BTreeMap<String, String>, String> {
    match v {
        None => Ok(BTreeMap::new()),
        Some(v) => parse_kv_list(v),
    }
}

/// One cell of the matrix: a full pipeline run.
#[derive(Debug, Clone)]
pub struct BatchJob {
    pub index: usize,
    pub job_id: String,
    pub project: String,
    pub overrides: BTreeMap<String, String>,
    pub lod: Option<String>,
    pub spice: Option<String>,
}

fn job_id_of(
    project: &str,
    overrides: &BTreeMap<String, String>,
    lod: Option<&str>,
    spice: Option<&str>,
) -> String {
    let pairs: Vec<String> = overrides.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let canonical = format!(
        "{project}\u{1}{}\u{1}{}\u{1}{}",
        pairs.join(";"),
        lod.unwrap_or(""),
        spice.unwrap_or("")
    );
    sha256_bytes(canonical.as_bytes())[..16].to_string()
}

/// Expands a matrix (JSON value) into the ordered job list.
/// Axes are enumerated in sorted-key order; the first axis varies slowest.
fn expand_matrix(v: &serde_json::Value) -> Result<(String, Vec<BatchJob>), String> {
    let obj = v
        .as_object()
        .ok_or("the matrix must be a JSON object (or a TOML table)")?;
    let name = match obj.get("name") {
        Some(v) => scalar_to_string(v)?,
        None => "batch".to_string(),
    };
    let project: Option<String> = obj.get("project").map(scalar_to_string).transpose()?;
    let lod = match obj.get("lod") {
        Some(v) => Some(scalar_to_string(v)?),
        None => None,
    };
    let spice = match obj.get("spice") {
        Some(v) => Some(scalar_to_string(v)?),
        None => None,
    };
    let base = parse_overrides_field(obj.get("overrides"))?;

    let mut jobs: Vec<BatchJob> = Vec::new();
    if let Some(jobs_v) = obj.get("jobs") {
        let items = jobs_v
            .as_array()
            .ok_or("'jobs' must be an array (TOML: [[jobs]])")?;
        for (i, j) in items.iter().enumerate() {
            let jo = j.as_object().ok_or("each 'jobs' entry must be an object")?;
            let proj = match jo.get("project") {
                Some(v) => scalar_to_string(v)?,
                None => project.clone().ok_or("the matrix needs a 'project' path")?,
            };
            let mut overrides = base.clone();
            for (k, val) in parse_overrides_field(jo.get("overrides"))? {
                overrides.insert(k, val);
            }
            let j_lod = match jo.get("lod") {
                Some(v) => Some(scalar_to_string(v)?),
                None => lod.clone(),
            };
            let j_spice = match jo.get("spice") {
                Some(v) => Some(scalar_to_string(v)?),
                None => spice.clone(),
            };
            jobs.push(BatchJob {
                index: i,
                job_id: job_id_of(&proj, &overrides, j_lod.as_deref(), j_spice.as_deref()),
                project: proj,
                overrides,
                lod: j_lod,
                spice: j_spice,
            });
        }
    } else if let Some(axes_v) = obj.get("axes") {
        let project = project.ok_or("an 'axes' matrix needs a 'project' path")?;
        // axes: {KEY: [values]} (sorted keys) or [{key, values}]
        let mut axes: Vec<(String, Vec<String>)> = Vec::new();
        match axes_v {
            serde_json::Value::Object(map) => {
                for (k, vals) in map {
                    let arr = vals
                        .as_array()
                        .ok_or_else(|| format!("axis '{k}' must be an array of values"))?;
                    let vals = arr
                        .iter()
                        .map(scalar_to_string)
                        .collect::<Result<Vec<_>, _>>()?;
                    axes.push((k.clone(), vals));
                }
            }
            serde_json::Value::Array(items) => {
                for it in items {
                    let io = it
                        .as_object()
                        .ok_or("each 'axes' entry must be {key, values}")?;
                    let k = io
                        .get("key")
                        .and_then(serde_json::Value::as_str)
                        .ok_or("axes entry needs a 'key'")?;
                    let arr = io
                        .get("values")
                        .and_then(serde_json::Value::as_array)
                        .ok_or_else(|| format!("axis '{k}' needs a 'values' array"))?;
                    let vals = arr
                        .iter()
                        .map(scalar_to_string)
                        .collect::<Result<Vec<_>, _>>()?;
                    axes.push((k.to_string(), vals));
                }
            }
            other => {
                return Err(format!(
                    "'axes' must be an object or an array, found {other}"
                ))
            }
        }
        axes.sort_by(|a, b| a.0.cmp(&b.0));
        for (k, vals) in &axes {
            if vals.is_empty() {
                return Err(format!("axis '{k}' has no values"));
            }
        }
        // Cartesian product, first (sorted) axis slowest — an odometer over the axes.
        let sizes: Vec<usize> = axes.iter().map(|(_, v)| v.len()).collect();
        let mut idx = vec![0usize; axes.len()];
        loop {
            let mut overrides = base.clone();
            for (i, (k, vals)) in axes.iter().enumerate() {
                overrides.insert(k.clone(), vals[idx[i]].clone());
            }
            jobs.push(BatchJob {
                index: jobs.len(),
                job_id: job_id_of(&project, &overrides, lod.as_deref(), spice.as_deref()),
                project: project.clone(),
                overrides,
                lod: lod.clone(),
                spice: spice.clone(),
            });
            // increment
            let mut carry = axes.len();
            while carry > 0 {
                idx[carry - 1] += 1;
                if idx[carry - 1] < sizes[carry - 1] {
                    break;
                }
                idx[carry - 1] = 0;
                carry -= 1;
            }
            if carry == 0 {
                break;
            }
        }
    } else {
        return Err(
            "the matrix needs either 'axes' ({KEY: [values]}) or a 'jobs' array".to_string(),
        );
    }
    if jobs.is_empty() {
        return Err("the matrix expands to zero jobs".to_string());
    }
    Ok((name, jobs))
}

fn read_matrix(path: &Path) -> Result<serde_json::Value, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
    match path.extension().and_then(|e| e.to_str()) {
        Some("toml") => parse_toml_subset(&text),
        _ => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
    }
}

// ------------------------------------------------------------------ minimal TOML subset
// Supports what a matrix needs: `[table.dotted]` headers, `[[array.of.tables]]`,
// `key = value` with string / integer / float / bool / flat-array values, `#` comments.

fn split_dotted(name: &str) -> Vec<String> {
    name.split('.')
        .map(|s| s.trim().trim_matches('"').to_string())
        .collect()
}

/// Walks/creates the table path `segs`. A key whose value is an array (an
/// array-of-tables, `[[a.b]]`) descends into its *last* element, which is the
/// TOML semantics for bare `key = value` lines after such a header.
fn nav<'a>(
    root: &'a mut serde_json::Map<String, serde_json::Value>,
    segs: &[String],
) -> Result<&'a mut serde_json::Map<String, serde_json::Value>, String> {
    let mut cur = root;
    for k in segs {
        let e = cur
            .entry(k.clone())
            .or_insert_with(|| serde_json::json!({}));
        cur = if e.is_array() {
            let arr = e.as_array_mut().unwrap();
            let last = arr.last_mut().ok_or("array of tables is empty")?;
            last.as_object_mut().ok_or("array entry is not a table")?
        } else if e.is_object() {
            e.as_object_mut().unwrap()
        } else {
            return Err(format!("'{k}' is used as both a value and a table"));
        };
    }
    Ok(cur)
}

fn strip_comment(line: &str) -> String {
    let mut out = String::new();
    let mut in_str = false;
    for c in line.chars() {
        if c == '"' {
            in_str = !in_str;
        }
        if c == '#' && !in_str {
            break;
        }
        out.push(c);
    }
    out
}

fn split_top_commas(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    for c in s.chars() {
        match c {
            '"' => {
                in_str = !in_str;
                cur.push(c);
            }
            ',' if !in_str => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() || !out.is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn parse_toml_value(s: &str) -> Result<serde_json::Value, String> {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        return Ok(serde_json::Value::String(
            s[1..s.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\"),
        ));
    }
    if s == "true" {
        return Ok(serde_json::Value::Bool(true));
    }
    if s == "false" {
        return Ok(serde_json::Value::Bool(false));
    }
    if let Ok(n) = s.parse::<i64>() {
        return Ok(serde_json::Value::Number(n.into()));
    }
    if let Ok(f) = s.parse::<f64>() {
        if let Some(n) = serde_json::Number::from_f64(f) {
            return Ok(serde_json::Value::Number(n));
        }
    }
    if s.starts_with('[') && s.ends_with(']') {
        let inner = &s[1..s.len() - 1];
        let mut arr = Vec::new();
        for item in split_top_commas(inner) {
            if item.is_empty() {
                continue;
            }
            arr.push(parse_toml_value(&item)?);
        }
        return Ok(serde_json::Value::Array(arr));
    }
    Err(format!("cannot parse TOML value '{s}'"))
}

/// Parses the TOML subset used by batch matrices into a JSON value.
pub fn parse_toml_subset(text: &str) -> Result<serde_json::Value, String> {
    let mut root = serde_json::Map::new();
    let mut segs: Vec<String> = Vec::new();
    for (ln, raw) in text.lines().enumerate() {
        let owned = strip_comment(raw);
        let line = owned.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("[[") {
            let name = rest
                .strip_suffix("]]")
                .ok_or_else(|| format!("line {}: malformed '[[...]]' header", ln + 1))?
                .trim();
            let keys = split_dotted(name);
            let last = keys.last().cloned().ok_or("empty [[...]] header")?;
            {
                let obj = nav(&mut root, &keys[..keys.len() - 1])?;
                let e = obj.entry(last).or_insert_with(|| serde_json::json!([]));
                if !e.is_array() {
                    return Err(format!(
                        "line {}: '{name}' is not an array of tables",
                        ln + 1
                    ));
                }
                e.as_array_mut().unwrap().push(serde_json::json!({}));
            }
            segs = keys;
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest
                .strip_suffix(']')
                .ok_or_else(|| format!("line {}: malformed '[...]' header", ln + 1))?
                .trim();
            segs = split_dotted(name);
            nav(&mut root, &segs)?;
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("line {}: expected 'key = value', got '{line}'", ln + 1))?;
        let val = parse_toml_value(v)?;
        let obj = nav(&mut root, &segs)?;
        obj.insert(k.trim().to_string(), val);
    }
    Ok(serde_json::Value::Object(root))
}

// ------------------------------------------------------------------ job log record

/// One line of `batch.jsonl`. Deliberately free of wall-clock time: the log is a
/// reproducible artefact, not a runtime trace.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobRecord {
    pub schema: u32,
    pub job_id: String,
    pub index: usize,
    pub project: String,
    pub overrides: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lod: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spice: Option<String>,
    /// "ok" | "error"
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<JobMetrics>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobMetrics {
    pub elapsed_ms: f64,
    pub stages: usize,
    pub cache_hits: usize,
    pub eff_pct: f64,
    pub mean_charge_pc: f64,
    pub mean_peak_mv: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_pct: Option<f64>,
    pub clipped_pct: f64,
}

fn read_log(path: &Path) -> Vec<JobRecord> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<JobRecord>(l).ok())
        .collect()
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|")
}

fn write_summaries(
    out_dir: &Path,
    name: &str,
    records: &[JobRecord],
) -> Result<(PathBuf, PathBuf), String> {
    let mut csv = String::from(
        "index,job_id,status,project,lod,spice,elapsed_ms,stages,cache_hits,eff_pct,mean_charge_pc,mean_peak_mv,resolution_pct,clipped_pct,error\n",
    );
    let mut md = String::new();
    md.push_str(&format!("# Batch `{name}` — experiment log\n\n"));
    md.push_str("| job | status | elapsed ms | stages (hits) | eff % | charge pC | peak mV | res % | clipped % |\n");
    md.push_str("|---|---|---|---|---|---|---|---|---|\n");
    for r in records {
        let m = r.metrics.as_ref();
        let res = m
            .and_then(|m| m.resolution_pct)
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "-".into());
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
            r.index,
            csv_cell(&r.job_id),
            r.status,
            csv_cell(&r.project),
            r.lod.as_deref().map(csv_cell).unwrap_or_default(),
            r.spice.as_deref().map(csv_cell).unwrap_or_default(),
            m.map(|m| format!("{:.1}", m.elapsed_ms))
                .unwrap_or_default(),
            m.map(|m| m.stages.to_string()).unwrap_or_default(),
            m.map(|m| m.cache_hits.to_string()).unwrap_or_default(),
            m.map(|m| format!("{:.3}", m.eff_pct)).unwrap_or_default(),
            m.map(|m| format!("{:.3}", m.mean_charge_pc))
                .unwrap_or_default(),
            m.map(|m| format!("{:.3}", m.mean_peak_mv))
                .unwrap_or_default(),
            res,
            m.map(|m| format!("{:.3}", m.clipped_pct))
                .unwrap_or_default(),
            csv_cell(r.error.as_deref().unwrap_or("")),
        ));
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            r.index,
            md_cell(&r.status),
            m.map(|m| format!("{:.1}", m.elapsed_ms))
                .unwrap_or_default(),
            m.map(|m| format!("{} ({})", m.stages, m.cache_hits))
                .unwrap_or_default(),
            m.map(|m| format!("{:.2}", m.eff_pct)).unwrap_or_default(),
            m.map(|m| format!("{:.2}", m.mean_charge_pc))
                .unwrap_or_default(),
            m.map(|m| format!("{:.2}", m.mean_peak_mv))
                .unwrap_or_default(),
            res,
            m.map(|m| format!("{:.2}", m.clipped_pct))
                .unwrap_or_default(),
        ));
        if let Some(e) = &r.error {
            md.push_str(&format!("\n> job {}: {e}\n\n", r.index));
        }
    }
    let csv_path = out_dir.join("summary.csv");
    let md_path = out_dir.join("summary.md");
    fs::write(&csv_path, csv).map_err(|e| format!("cannot write summary.csv: {e}"))?;
    fs::write(&md_path, md).map_err(|e| format!("cannot write summary.md: {e}"))?;
    Ok((csv_path, md_path))
}

// ------------------------------------------------------------------ command

pub fn run_batch(cwd: &Path, args: &[String]) -> Result<(), CliFailure> {
    let mut matrix: Option<String> = None;
    let mut jobs_n: Option<usize> = None;
    let mut resume = false;
    let mut json = false;
    let mut out: Option<PathBuf> = None;
    let mut lod: Option<String> = None;
    let mut spice: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let val = || {
            args.get(i + 1)
                .cloned()
                .ok_or_else(|| bad(format!("{} requires a value", args[i])))
        };
        match args[i].as_str() {
            "--jobs" => {
                let v = val()?;
                jobs_n = Some(
                    v.parse()
                        .map_err(|_| bad(format!("--jobs needs a count, got '{v}'")))?,
                );
                i += 2;
            }
            "--resume" => {
                resume = true;
                i += 1;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            "--lod" => {
                lod = Some(val()?);
                i += 2;
            }
            "--spice" => {
                spice = Some(val()?);
                i += 2;
            }
            "-o" | "--out" | "--output" => {
                out = Some(PathBuf::from(val()?));
                i += 2;
            }
            other => {
                if matrix.is_none() && !other.starts_with('-') {
                    matrix = Some(other.to_string());
                    i += 1;
                } else {
                    return Err(bad(format!("Unknown batch flag '{other}'")).into());
                }
            }
        }
    }
    let matrix_path = matrix.ok_or_else(|| {
        bad("batch requires <matrix.json|.toml> [--jobs N] [--resume] [--lod L] [--spice S] [-o DIR]")
    })?;
    if jobs_n == Some(0) {
        return Err(bad("--jobs must be >= 1").into());
    }
    let v =
        read_matrix(Path::new(&matrix_path)).map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
    let (name, mut jobs) = expand_matrix(&v).map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
    // CLI --lod/--spice act as matrix-wide defaults (the matrix keeps its own per job).
    if lod.is_some() || spice.is_some() {
        for j in &mut jobs {
            if lod.is_some() {
                j.lod = lod.clone();
            }
            if spice.is_some() {
                j.spice = spice.clone();
            }
        }
    }
    let out_dir = out.unwrap_or_else(|| cwd.join("cache").join("_batches").join(&name));
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("cannot create '{}': {e}", out_dir.display()))?;
    let log_path = out_dir.join("batch.jsonl");

    // --resume: skip jobs already logged ok.
    let mut done: HashSet<String> = HashSet::new();
    if resume {
        for r in read_log(&log_path) {
            if r.status == "ok" {
                done.insert(r.job_id);
            }
        }
    }
    let skipped = jobs.iter().filter(|j| done.contains(&j.job_id)).count();
    let todo: Vec<BatchJob> = jobs
        .iter()
        .filter(|j| !done.contains(&j.job_id))
        .cloned()
        .collect();

    let hw = Arc::new(HardwareSummary::load_or_default(
        &cwd.join("env_profile.json"),
    ));
    let cache_dir = Arc::new(cwd.join("cache"));
    let catalog = Arc::new(df_catalog::Catalog::load_from_dir(&cwd.join("library"))?);
    let total = jobs.len();
    let writer = Arc::new(Mutex::new(
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("cannot open '{}': {e}", log_path.display()))?,
    ));

    let n_threads = jobs_n.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(todo.len().max(1))
    });
    let n_threads = n_threads.clamp(1, todo.len().max(1));

    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for chunk in todo.chunks(n_threads.max(1)) {
            let writer = Arc::clone(&writer);
            let cache_dir = Arc::clone(&cache_dir);
            let hw = Arc::clone(&hw);
            let catalog = Arc::clone(&catalog);
            handles.push(s.spawn(move || {
                for job in chunk {
                    let rec = run_one_job(&cache_dir, &hw, &catalog, job);
                    let line = serde_json::to_string(&rec).unwrap_or_else(|_| "{}".into());
                    {
                        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = writeln!(w, "{line}");
                        let _ = w.flush();
                    }
                    match rec.status.as_str() {
                        "ok" => eprintln!(
                            "  [{}/{}] {} ok ({:.0} ms)",
                            job.index + 1,
                            total,
                            job.job_id,
                            rec.metrics.as_ref().map(|m| m.elapsed_ms).unwrap_or(0.0)
                        ),
                        _ => eprintln!(
                            "  [{}/{}] {} ERROR: {}",
                            job.index + 1,
                            total,
                            job.job_id,
                            rec.error.as_deref().unwrap_or("?")
                        ),
                    }
                }
            }));
        }
        for h in handles {
            h.join().map_err(|_| "a batch worker panicked")?;
        }
        Ok::<(), CliFailure>(())
    })?;

    // Full, deterministic view: every record ever logged, deduplicated by job_id (last wins).
    let mut by_id: BTreeMap<String, JobRecord> = BTreeMap::new();
    for r in read_log(&log_path) {
        by_id.insert(r.job_id.clone(), r);
    }
    let mut records: Vec<JobRecord> = by_id.into_values().collect();
    records.sort_by_key(|r| r.index);
    let failed = records.iter().filter(|r| r.status != "ok").count();
    let (csv_path, md_path) = write_summaries(&out_dir, &name, &records)?;

    if json {
        print_json(&serde_json::json!({
            "name": name,
            "jobs": jobs.len(),
            "ok": jobs.len() - failed,
            "failed": failed,
            "skipped_by_resume": skipped,
            "log": log_path.display().to_string(),
            "summary_csv": csv_path.display().to_string(),
            "summary_md": md_path.display().to_string(),
            "records": records,
        }))?;
    } else {
        println!(
            "=== DetForge Studio · Batch `{name}`: {} job(s), {} ok, {} failed, {} skipped by resume ===",
            jobs.len(),
            jobs.len() - failed,
            failed,
            skipped
        );
        println!("  Log     : {}", log_path.display());
        println!("  CSV     : {}", csv_path.display());
        println!("  Markdown: {}", md_path.display());
    }
    if failed > 0 {
        return Err(DfError::new(
            ErrorKind::Engine,
            format!("{failed} of {} batch job(s) failed", jobs.len()),
        )
        .into());
    }
    Ok(())
}

fn run_one_job(
    cache_dir: &Path,
    hw: &HardwareSummary,
    catalog: &df_catalog::Catalog,
    job: &BatchJob,
) -> JobRecord {
    let base = JobRecord {
        schema: LOG_SCHEMA,
        job_id: job.job_id.clone(),
        index: job.index,
        project: job.project.clone(),
        overrides: job.overrides.clone(),
        lod: job.lod.clone(),
        spice: job.spice.clone(),
        status: "error".into(),
        error: None,
        metrics: None,
    };
    let mut rec = base;
    let outcome = (|| -> Result<df_orchestrator::StudyReport, String> {
        let overrides: Vec<(String, String)> = job
            .overrides
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let proj = crate::load_project(&job.project, &overrides)
            .map_err(|e| format!("{}: {e}", job.project))?;
        let (params, issues) = catalog.validate_project(&proj);
        if !issues.is_empty() {
            return Err(issues
                .iter()
                .map(|i| format!("{i}"))
                .collect::<Vec<_>>()
                .join("; "));
        }
        let _ = params;
        let lod = match &job.lod {
            Some(s) => Some(FidelityLevel::parse(s)?),
            None => None,
        };
        let opts = RunOptions {
            lod_override: lod,
            spice_preference: job.spice.clone(),
        };
        let orch = Orchestrator::new(cache_dir.to_path_buf(), hw.clone());
        let (report, _data) = orch.run_detailed(&proj, catalog, &opts, &mut ())?;
        Ok(report)
    })();
    match outcome {
        Ok(report) => {
            let elapsed_ms = report.stages.iter().map(|s| s.elapsed_ms).sum();
            let cache_hits = report
                .stages
                .iter()
                .filter(|s| matches!(s.status, StageStatus::CacheHit))
                .count();
            let a = &report.analysis;
            rec.status = "ok".into();
            rec.metrics = Some(JobMetrics {
                elapsed_ms,
                stages: report.stages.len(),
                cache_hits,
                eff_pct: a.detected_fraction_pct,
                mean_charge_pc: a.mean_charge_pc,
                mean_peak_mv: a.mean_peak_mv,
                resolution_pct: a.mca.fit.as_ref().map(|f| f.resolution_pct),
                clipped_pct: a.clipped_fraction_pct,
            });
        }
        Err(e) => rec.error = Some(e),
    }
    rec
}
