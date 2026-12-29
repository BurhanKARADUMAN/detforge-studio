use df_academic::{generate_coinc_vcd, CoincVcdRequest};
use df_cad_bridge::load_stl;
use df_calib::curvefit::{
    catalog_datasets, evaluate_holdout, fit_calibration_model, load_points_from_file_or_inline,
    CalibFitRequest, HoldoutCheckRequest,
};
use df_catalog::{parse_spice_subcircuits, Catalog};
use df_coinc_engine::{run_coincidence_sim, CoincConfig, CoincMode, DiscriminatorKind};
use df_core::{error_body, sha256_bytes, DfError, ErrorKind};
use df_field_bridge::{
    ramo_to_pwl_pulse, simulate_ramo_pulse, ComsolFieldGrid, RamoSimConfig, SemiconductorMaterial,
};
use df_multiphysics::{
    discover_engine_suite, run_comsol_batch, run_root_inspect, run_semiconductor_3d_mca,
    ComsolBatchRequest, RootInspectRequest, SemiMcaRequest,
};
use df_orchestrator::{HardwareSummary, Orchestrator, RunOptions, StageStatus, SweepRequest};
use df_schema::{ComponentCategory, ComponentManifest, FidelityLevel, ProjectFile};
use df_server::perf_bench::{format_markdown_table, run_suite, AllocProbe, BenchConfig, ALL_OPS};
use df_spice_bridge::{
    detect_spice_engine, generate_pwl_pulse, list_available_spice_engines, run_single_spice_pulse,
    SpiceSimParams,
};
use df_spice_chain::{run_spice_chain, ChainConfig};
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

mod batch;

struct TrackingAlloc {
    enabled: AtomicBool,
    live_bytes: AtomicU64,
    window_peak_bytes: AtomicU64,
    window_alloc_bytes: AtomicU64,
    window_alloc_count: AtomicU64,
}

impl TrackingAlloc {
    const fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            live_bytes: AtomicU64::new(0),
            window_peak_bytes: AtomicU64::new(0),
            window_alloc_bytes: AtomicU64::new(0),
            window_alloc_count: AtomicU64::new(0),
        }
    }

    fn enable(&self) {
        self.live_bytes.store(0, Ordering::Relaxed);
        self.window_peak_bytes.store(0, Ordering::Relaxed);
        self.window_alloc_bytes.store(0, Ordering::Relaxed);
        self.window_alloc_count.store(0, Ordering::Relaxed);
        self.enabled.store(true, Ordering::Release);
    }

    fn disable(&self) {
        self.enabled.store(false, Ordering::Release);
    }

    fn reset_window(&self) {
        let cur = self.live_bytes.load(Ordering::Relaxed);
        self.window_peak_bytes.store(cur, Ordering::Relaxed);
        self.window_alloc_bytes.store(0, Ordering::Relaxed);
        self.window_alloc_count.store(0, Ordering::Relaxed);
    }

    fn sample_window(&self) -> (u64, u64, u64) {
        (
            self.window_peak_bytes.load(Ordering::Relaxed),
            self.window_alloc_bytes.load(Ordering::Relaxed),
            self.window_alloc_count.load(Ordering::Relaxed),
        )
    }

    fn record_alloc(&self, size: usize) {
        let sz = size as u64;
        let cur = self
            .live_bytes
            .fetch_add(sz, Ordering::Relaxed)
            .saturating_add(sz);
        self.window_peak_bytes.fetch_max(cur, Ordering::Relaxed);
        self.window_alloc_bytes.fetch_add(sz, Ordering::Relaxed);
        self.window_alloc_count.fetch_add(1, Ordering::Relaxed);
    }

    fn record_dealloc(&self, size: usize) {
        let sz = size as u64;
        // Explicit CAS loop: `fetch_update` is deprecated on newer toolchains
        // and its replacement `try_update` is missing on older ones.
        let mut cur = self.live_bytes.load(Ordering::Relaxed);
        loop {
            match self.live_bytes.compare_exchange_weak(
                cur,
                cur.saturating_sub(sz),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }
}

unsafe impl GlobalAlloc for TrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        if self.enabled.load(Ordering::Relaxed) && !ptr.is_null() {
            self.record_alloc(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
        if self.enabled.load(Ordering::Relaxed) {
            self.record_dealloc(layout.size());
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc_zeroed(layout);
        if self.enabled.load(Ordering::Relaxed) && !ptr.is_null() {
            self.record_alloc(layout.size());
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let out = System.realloc(ptr, layout, new_size);
        if self.enabled.load(Ordering::Relaxed) && !out.is_null() {
            if new_size >= layout.size() {
                let diff = (new_size - layout.size()) as u64;
                let cur = self
                    .live_bytes
                    .fetch_add(diff, Ordering::Relaxed)
                    .saturating_add(diff);
                self.window_peak_bytes.fetch_max(cur, Ordering::Relaxed);
            } else {
                self.record_dealloc(layout.size() - new_size);
            }
            self.window_alloc_bytes
                .fetch_add(new_size as u64, Ordering::Relaxed);
            self.window_alloc_count.fetch_add(1, Ordering::Relaxed);
        }
        out
    }
}

#[global_allocator]
static PERF_ALLOC: TrackingAlloc = TrackingAlloc::new();

struct PerfAllocGuard;

impl PerfAllocGuard {
    fn start() -> Self {
        PERF_ALLOC.enable();
        Self
    }
}

impl Drop for PerfAllocGuard {
    fn drop(&mut self) {
        PERF_ALLOC.disable();
    }
}

fn perf_reset_probe() {
    PERF_ALLOC.reset_window();
}

fn perf_sample_probe() -> (u64, u64, u64) {
    PERF_ALLOC.sample_window()
}

const USAGE: &str = "DetForge Studio CLI

Usage:
  df-studio catalog
  df-studio spice-check [--spice auto|ngspice|ltspice]
  df-studio import-spice <file.lib|.cir> --id <comp_id> [--vendor <name>]
  df-studio validate <project.dfproj.json> [--set KEY=EXPR]
  df-studio plan <project.dfproj.json> [--lod auto|0|1|2|3] [--spice auto|ngspice|ltspice|behavioral] [--set KEY=EXPR]
  df-studio run <project.dfproj.json> [--lod auto|0|1|2|3] [--spice auto|ngspice|ltspice|behavioral] [--set KEY=EXPR] [--archive]
  df-studio fem <project.dfproj.json> [--set KEY=EXPR] [--json] [-o <physics.json>]   (FEM stages of the physics block only)
  df-studio sweep <project.dfproj.json> --param <KEY> --values <v1,v2,...> [--lod auto|0|1|2] [--spice auto|ltspice|ngspice|behavioral] [--archive]
  df-studio batch <matrix.json|.toml> [--jobs N] [--resume] [--lod auto|0|1|2|3] [--spice auto|ngspice|ltspice|behavioral] [-o DIR] [--json]   (batch sweep + reproducible JSONL experiment log)
  df-studio serve [--port 7878] [--no-open]   (opens the browser unless --no-open)
  df-studio cad-inspect <mesh.stl> [--unit mm|cm|m]
  df-studio field-sim <comsol_field.txt> [--edep-kev 59.5] [--depth-um 150] [--material si|cdte|hpge] [--rf 100000] [--spice auto|ltspice|ngspice|none]
  df-studio cache stats [--json]
  df-studio cache prune [--invalid] [--older-than 7d] [--max-size 500MB] [--all] [--stage 2_transport] [--dry-run] [--json]
  df-studio runs list|stats [--json]
  df-studio runs prune [--tests [--yes]] [--invalid] [--older-than 7d] [--keep N] [--max-size 5GB] [--all] [--dry-run] [--json]
  df-studio runs pin|unpin <run_id>
  df-studio export <run_id> [-o <file.zip>]   (zip includes report.md + report.png)
  df-studio report <run_id> [-o <dir>]   (<run_id>-report.md/.png: seed, versions, project SHA-256, plot)
  df-studio analyze <run_id> <script.py|script.C> [--timeout S] [--mem MB]
  df-studio data list [--json]
  df-studio data fetch <dataset_id> [--file <name>]... [--max-gb 2]
  df-studio data verify <dataset_id> [--json]
  df-studio data link <dataset_id> <file_name> <local_path>   (use a local copy after checksum check; nothing is copied)
  df-studio data path <dataset_id> <file_name>
  df-studio data holdout <dataset_id> --measurement <file> --suggestion <x.dfcomp.json> ... [--project P] [-o <dir>]   (once)
  df-studio data fit <dataset_id> --method <m> --measurement <file> [...]   (parameter suggestion, never applied)
  df-studio data compare <dataset_id> --measurement <file> --run <run_id> [--spectrum <name>] [--no-align] [-o <dir>]
  df-studio data project <dataset_id> [-o <file.dfproj.json>]   (generate the mapped project)
  df-studio data import <file.json|.csv|.xlsx|.dat> [--json]   (NPES JSON, CSV, xlsx; preview)
  df-studio coinc --mode muon-hodoscope|pet-511|muon-tomography [--sep-mm 300] [--offset-mm 0] [--window-ns 20] [--disc cfd|leading-edge] [--threshold-mv X] [--events 10000]
  df-studio chain-sim | engines | semi-mca | comsol-run | root-inspect
  df-studio calib-datasets | calib-fit | calib-holdout
  df-studio assembly <project.dfproj.json> [--lod auto|0|1|2|3] [--json]
  df-studio perf [--root DIR] [--iters N] [--warmup N] [--only OPS] [--json] [--out FILE]   (6-op latency & memory benchmark)

  --archive writes the run to runs/<run_id>/ (see docs/manual/veri-bicimi.md).

Global:
  --error-format text|json   json prints {ok,kind,error,issues} to stderr
  Exit codes: 0 ok, 2 invalid input (bad-request/invalid), 1 other failure";

fn print_usage() {
    println!("{USAGE}");
}

struct CliOptions {
    lod: Option<FidelityLevel>,
    spice: Option<String>,
    overrides: Vec<(String, String)>,
}

fn load_project(path: &str, overrides: &[(String, String)]) -> Result<ProjectFile, DfError> {
    let (mut proj, backup) = df_schema::migrate::load_project_file(std::path::Path::new(path))?;
    if let Some(b) = backup {
        eprintln!(
            "note: '{path}' was upgraded to the current schema; original saved as '{}'",
            b.display()
        );
    }
    for (k, v) in overrides {
        if let Some(p) = proj.parameters.get_mut(k) {
            p.expr = v.clone();
        } else {
            return Err(DfError::invalid(
                format!("parameters.{k}"),
                format!("unknown parameter in --set {k}={v}"),
            ));
        }
    }
    Ok(proj)
}

/// `N[s|m|h|d]` → seconds (bare number = days).
fn parse_duration_s(text: &str) -> Result<u64, DfError> {
    let t = text.trim().to_ascii_lowercase();
    let (num, mult) = match t.chars().next_back() {
        Some('s') => (&t[..t.len() - 1], 1),
        Some('m') => (&t[..t.len() - 1], 60),
        Some('h') => (&t[..t.len() - 1], 3600),
        Some('d') => (&t[..t.len() - 1], 86_400),
        _ => (t.as_str(), 86_400),
    };
    let n: f64 = num
        .parse()
        .map_err(|_| bad(format!("Bad duration '{text}' (use e.g. 30m, 12h, 7d)")))?;
    if !(n.is_finite() && n >= 0.0) {
        return Err(bad(format!("Bad duration '{text}'")));
    }
    Ok((n * mult as f64) as u64)
}

/// `N[B|KB|MB|GB]` (binary multiples) → bytes (bare number = MB).
fn parse_size_bytes(text: &str) -> Result<u64, DfError> {
    let t = text.trim().to_ascii_uppercase();
    let (num, mult) = if let Some(n) = t.strip_suffix("GB") {
        (n, 1u64 << 30)
    } else if let Some(n) = t.strip_suffix("MB") {
        (n, 1 << 20)
    } else if let Some(n) = t.strip_suffix("KB") {
        (n, 1 << 10)
    } else if let Some(n) = t.strip_suffix('B') {
        (n, 1)
    } else {
        (t.as_str(), 1 << 20)
    };
    let n: f64 = num
        .trim()
        .parse()
        .map_err(|_| bad(format!("Bad size '{text}' (use e.g. 500MB, 2GB)")))?;
    if !(n.is_finite() && n >= 0.0) {
        return Err(bad(format!("Bad size '{text}'")));
    }
    Ok((n * mult as f64) as u64)
}

fn human_bytes(b: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn cache_command(cache_dir: &Path, args: &[String]) -> Result<(), CliFailure> {
    use df_orchestrator::cache;
    let sub = args
        .first()
        .ok_or_else(|| bad("cache requires stats|prune"))?;
    let mut json = false;
    let mut spec = cache::PruneSpec::default();
    let mut i = 1;
    while i < args.len() {
        let val = || {
            args.get(i + 1)
                .ok_or_else(|| bad(format!("{} requires a value", args[i])))
        };
        match (sub.as_str(), args[i].as_str()) {
            (_, "--json") => json = true,
            ("prune", "--all") => spec.all = true,
            ("prune", "--invalid") => spec.invalid = true,
            ("prune", "--dry-run") => spec.dry_run = true,
            ("prune", "--stage") => {
                spec.stage = Some(val()?.clone());
                i += 1;
            }
            ("prune", "--older-than") => {
                spec.older_than_s = Some(parse_duration_s(val()?)?);
                i += 1;
            }
            ("prune", "--max-size") => {
                spec.max_bytes = Some(parse_size_bytes(val()?)?);
                i += 1;
            }
            (_, other) => return Err(bad(format!("Unknown cache {sub} flag '{other}'")).into()),
        }
        i += 1;
    }
    match sub.as_str() {
        "stats" => {
            let st = cache::stats(cache_dir);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())?
                );
                return Ok(());
            }
            println!("=== Cache: {} ===", cache_dir.display());
            println!(
                "  {:<16} {:>7} {:>8} {:>10}",
                "stage", "entries", "invalid", "size"
            );
            for (name, s) in &st.stages {
                println!(
                    "  {:<16} {:>7} {:>8} {:>10}",
                    name,
                    s.entries,
                    s.invalid,
                    human_bytes(s.bytes)
                );
            }
            println!(
                "  {:<16} {:>7} {:>8} {:>10}",
                "TOTAL",
                st.entries,
                st.invalid,
                human_bytes(st.bytes)
            );
            if st.invalid > 0 {
                println!("  {} invalid entr(y/ies) will be recomputed on use; remove with `cache prune --invalid`.", st.invalid);
            }
            if st.temp_files > 0 {
                println!(
                    "  {} leftover temp file(s) from interrupted writes.",
                    st.temp_files
                );
            }
        }
        "prune" => {
            if !spec.has_criterion() {
                return Err(bad(
                    "cache prune needs a criterion: --invalid, --older-than <age>, --max-size <size> or --all",
                )
                .into());
            }
            if let Some(s) = &spec.stage {
                if !cache::stats(cache_dir).stages.contains_key(s) {
                    return Err(
                        DfError::new(ErrorKind::NotFound, format!("no cache stage '{s}'")).into(),
                    );
                }
            }
            let r = cache::prune(cache_dir, &spec, cache::now_unix())?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?
                );
                return Ok(());
            }
            let verb = if r.dry_run { "Would remove" } else { "Removed" };
            for e in &r.removed {
                let why = e.problem.as_deref().unwrap_or("selected");
                println!(
                    "  {verb} {}/{} ({}, {why})",
                    e.stage,
                    e.key16,
                    human_bytes(e.bytes)
                );
            }
            println!(
                "{verb} {} entr(y/ies), {}; kept {}.",
                r.removed.len(),
                human_bytes(r.removed_bytes),
                r.kept
            );
            if r.temp_files_removed > 0 {
                println!("Removed {} leftover temp file(s).", r.temp_files_removed);
            }
        }
        other => {
            return Err(bad(format!(
                "Unknown cache subcommand '{other}' (use stats|prune)"
            ))
            .into())
        }
    }
    Ok(())
}

/// `data list|fetch|verify`: the calibration data-set library (docs/manual/kalibrasyon.md).
fn data_command(calib_dir: &Path, args: &[String]) -> Result<(), CliFailure> {
    let lib = df_calib::load_library(&calib_dir.join("datasets"))?;
    let cache = calib_dir.join("cache");
    let sub = args
        .first()
        .ok_or_else(|| bad("data requires list|fetch|verify"))?;
    let json = args.iter().any(|a| a == "--json");
    match sub.as_str() {
        "list" => {
            if json {
                let rows: Vec<serde_json::Value> = lib
                    .iter()
                    .map(|d| {
                        serde_json::json!({
                            "number": d.number, "id": d.id, "role": d.role, "status": d.status(),
                            "license": d.license.id, "doi": d.doi, "gate": d.gate(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows).unwrap());
                return Ok(());
            }
            println!(
                "{:>3}  {:<30} {:<12} {:<12} {:<14} reasons",
                "#", "id", "role", "status", "license"
            );
            for d in &lib {
                let g = d.gate();
                println!(
                    "{:>3}  {:<30} {:<12} {:<12} {:<14} {}",
                    d.number,
                    d.id,
                    format!("{:?}", d.role).to_lowercase(),
                    d.status(),
                    d.license.id,
                    g.reasons.join("; ")
                );
            }
            Ok(())
        }
        "link" => {
            let usage = "data link <dataset_id> <file_name> <local_path>";
            let (id, name, path) = match (args.get(1), args.get(2), args.get(3)) {
                (Some(a), Some(b), Some(c)) => (a, b, c),
                _ => return Err(bad(usage).into()),
            };
            let ds = df_calib::find(&lib, id).map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            let c = df_calib::link_local(&cache, ds, name, Path::new(path))
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            println!(
                "linked {id}/{name} -> {path} ({} bytes, md5 {}, sha256 {})",
                c.size_bytes.unwrap_or(0),
                match c.md5_ok {
                    Some(true) => "ok",
                    Some(false) => "MISMATCH",
                    None => "-",
                },
                match c.sha256_ok {
                    Some(true) => "ok",
                    Some(false) => "MISMATCH",
                    None => "-",
                }
            );
            Ok(())
        }
        "path" => {
            let (id, name) = match (args.get(1), args.get(2)) {
                (Some(a), Some(b)) => (a, b),
                _ => return Err(bad("data path <dataset_id> <file_name>").into()),
            };
            let ds = df_calib::find(&lib, id).map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            let p = df_calib::resolve_file(&cache, ds, name).ok_or_else(|| {
                DfError::new(
                    ErrorKind::NotFound,
                    format!(
                        "{id}/{name} is neither downloaded nor linked (data fetch / data link)"
                    ),
                )
            })?;
            println!("{}", p.display());
            Ok(())
        }
        "fetch" | "verify" => {
            let id = args
                .get(1)
                .ok_or_else(|| bad(format!("data {sub} requires <dataset_id>")))?;
            let ds = df_calib::find(&lib, id).map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            let checks = if sub == "fetch" {
                let mut files = Vec::new();
                let mut max_gb = 2.0;
                let mut i = 2;
                while i < args.len() {
                    match args[i].as_str() {
                        "--file" => files.push(
                            args.get(i + 1)
                                .ok_or_else(|| bad("--file requires a name"))?
                                .clone(),
                        ),
                        "--max-gb" => {
                            max_gb = args
                                .get(i + 1)
                                .and_then(|v| v.parse::<f64>().ok())
                                .ok_or_else(|| bad("--max-gb requires a number"))?
                        }
                        other => {
                            return Err(bad(format!("Unknown data fetch flag '{other}'")).into())
                        }
                    }
                    i += 2;
                }
                df_calib::fetch(&cache, ds, &files, (max_gb * 1e9) as u64)?
            } else {
                df_calib::verify(&cache, ds)?
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&checks).unwrap());
            } else {
                for c in &checks {
                    let state = match (c.present, c.ok()) {
                        (false, _) => "missing",
                        (true, true) => "ok",
                        (true, false) => "CHECKSUM MISMATCH",
                    };
                    println!(
                        "  {:<60} {:<18} sha256 {}",
                        c.name,
                        state,
                        c.sha256.as_deref().unwrap_or("-")
                    );
                }
                println!("  gate: {} ({})", ds.status(), ds.gate().reasons.join("; "));
            }
            if checks.iter().any(|c| c.present && !c.ok()) {
                return Err(DfError::new(ErrorKind::Invalid, "checksum mismatch").into());
            }
            Ok(())
        }
        "holdout" => {
            let id = args
                .get(1)
                .ok_or_else(|| bad("data holdout requires <dataset_id>"))?;
            let ds = df_calib::find(&lib, id).map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            let hin = df_calib::HoldoutInput::open(ds)
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let (mut meas_file, mut project_file, mut out, mut pick) = (None, None, None, None);
            let mut suggestions = Vec::new();
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--json" {
                    i += 1;
                    continue;
                }
                let v = args
                    .get(i + 1)
                    .cloned()
                    .ok_or_else(|| bad(format!("{} requires a value", args[i])))?;
                match args[i].as_str() {
                    "--measurement" => meas_file = Some(v),
                    "--suggestion" => suggestions.push(PathBuf::from(v)),
                    "--project" => project_file = Some(v),
                    "--spectrum" => pick = Some(v),
                    "-o" | "--output" => out = Some(PathBuf::from(v)),
                    other => return Err(bad(format!("Unknown data holdout flag '{other}'")).into()),
                }
                i += 2;
            }
            let meas_file = meas_file.ok_or_else(|| bad("--measurement is required"))?;
            let bytes = fs::read(&meas_file).map_err(|e| format!("{meas_file}: {e}"))?;
            let ms = df_calib::import::import_file(Path::new(&meas_file))
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let spectrum = ms
                .iter()
                .find_map(|m| match m {
                    df_calib::measurement::Measurement::Spectrum(s)
                        if pick.as_ref().is_none_or(|p| p == &s.name) =>
                    {
                        Some(s)
                    }
                    _ => None,
                })
                .ok_or_else(|| bad("the measurement holds no (matching) spectrum"))?;
            let root = calib_dir.parent().unwrap_or(Path::new("."));
            let catalog = Catalog::load_from_dir(&root.join("library"))?;
            let project: ProjectFile = match project_file {
                Some(p) => {
                    serde_json::from_str(&fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?)
                        .map_err(|e| bad(format!("{p}: {e}")))?
                }
                None => {
                    let m = df_calib::mapping::load_mapping(
                        &calib_dir.join("datasets").join(&ds.id).join("mapping.json"),
                    )?;
                    df_calib::mapping::generate_project(&m, root, &catalog)
                        .map_err(|e| DfError::new(ErrorKind::Invalid, e))?
                }
            };
            let dir = out.unwrap_or_else(|| calib_dir.join("reports").join("holdout").join(&ds.id));
            let c = df_calib::holdout::validate(
                &hin,
                &project,
                &catalog,
                &suggestions,
                spectrum,
                &bytes,
                &calib_dir.join("cache").join("_fit"),
                &dir,
            )
            .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&c).unwrap());
            } else {
                println!(
                    "  Δpos {} % | Δres {} pp | χ²/ndf {:.3} | report (final): {}",
                    c.d_position_pct
                        .map(|v| format!("{v:+.2}"))
                        .unwrap_or_else(|| "—".into()),
                    c.d_resolution_pp
                        .map(|v| format!("{v:+.2}"))
                        .unwrap_or_else(|| "—".into()),
                    c.chi2_ndf,
                    dir.join("report.md").display()
                );
            }
            Ok(())
        }
        "fit" => {
            use df_calib::calibrate as cal;
            let usage = "data fit <dataset_id> --method dcr-temperature|dcr-threshold|breakdown-temperature|finger|hamburg-finger|interarrival|time-spread|count-rate|afterpulse|pmt-spe-scan|spectrum --measurement <file> [--x COL --y COL --yerr COL] [--t-ref K] [--sigma V] [--jitter NS] [--rebin N] [--bin NS] [--spectrum NAME] [--project P --free NAME=START:STEP:LO:HI ...] [--component ID] [-o DIR]";
            let id = args.get(1).ok_or_else(|| bad(usage))?;
            let ds = df_calib::find(&lib, id).map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            // the gate: holdout / qualitative / excluded sets never reach a fit
            let input =
                df_calib::FitInput::admit(ds).map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let mut flags: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--json" {
                    i += 1;
                    continue;
                }
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| bad(format!("{} requires a value", args[i])))?;
                flags.entry(args[i].clone()).or_default().push(v.clone());
                i += 2;
            }
            let one = |k: &str| flags.get(k).and_then(|v| v.last()).cloned();
            let num = |k: &str, d: f64| -> Result<f64, DfError> {
                one(k).map_or(Ok(d), |v| {
                    v.parse().map_err(|_| bad(format!("{k}: not a number")))
                })
            };
            let method = one("--method").ok_or_else(|| bad(usage))?;
            let meas_file = one("--measurement").ok_or_else(|| bad("--measurement is required"))?;
            let ms = df_calib::import::import_file(Path::new(&meas_file))
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let spectrum = || {
                ms.iter()
                    .find_map(|m| match m {
                        df_calib::measurement::Measurement::Spectrum(s)
                            if one("--spectrum").is_none_or(|n| n == s.name) =>
                        {
                            Some(s)
                        }
                        _ => None,
                    })
                    .ok_or_else(|| bad("the measurement holds no (matching) spectrum"))
            };
            let columns = || -> Result<(Vec<f64>, Vec<f64>), DfError> {
                let t = ms
                    .iter()
                    .find_map(|m| match m {
                        df_calib::measurement::Measurement::Table(t) => Some(t),
                        _ => None,
                    })
                    .ok_or_else(|| bad("the measurement holds no table"))?;
                let col = |k: &str, d: &str| {
                    let name = one(k).unwrap_or_else(|| d.to_string());
                    t.column(&name)
                        .ok_or_else(|| bad(format!("no column '{name}' (have {:?})", t.columns)))
                };
                Ok((col("--x", "c1")?, col("--y", "c2")?))
            };
            let inv = |e: String| DfError::new(ErrorKind::Invalid, e);
            // first numeric table of a file, two named columns
            let table_cols =
                |file: &str, xc: &str, yc: &str| -> Result<(Vec<f64>, Vec<f64>), DfError> {
                    let ms = df_calib::import::import_file(Path::new(file))
                        .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
                    let t = ms
                        .iter()
                        .find_map(|m| match m {
                            df_calib::measurement::Measurement::Table(t) => Some(t),
                            _ => None,
                        })
                        .ok_or_else(|| bad(format!("{file}: no table")))?;
                    let col = |name: &str| {
                        let name = if name.starts_with("--") {
                            one(name).unwrap_or_else(|| "c1".into())
                        } else {
                            name.to_string()
                        };
                        t.column(&name).ok_or_else(|| {
                            bad(format!("{file}: no column '{name}' (have {:?})", t.columns))
                        })
                    };
                    Ok((col(xc)?, col(yc)?))
                };
            let mut extra_fits: Vec<cal::ParamFit> = Vec::new();
            let fit = match method.as_str() {
                "dcr-temperature" => {
                    let (t, d) = columns()?;
                    match one("--yerr") {
                        Some(ec) => {
                            let (_, e) = table_cols(&meas_file, "--x", &ec)?;
                            cal::fit_dcr_temperature_weighted(
                                &input,
                                &t,
                                &d,
                                &e,
                                num("--t-ref", 298.15)?,
                            )
                            .map_err(inv)?
                        }
                        None => cal::fit_dcr_temperature(
                            &input,
                            &t,
                            &d,
                            num("--t-ref", 298.15)?,
                            num("--sigma", 0.05)?,
                        )
                        .map_err(inv)?,
                    }
                }
                "dcr-threshold" => {
                    let (v, d) = columns()?;
                    match one("--yerr") {
                        Some(ec) => {
                            let (_, e) = table_cols(&meas_file, "--x", &ec)?;
                            cal::fit_dcr_threshold_weighted(&input, &v, &d, &e).map_err(inv)?
                        }
                        None => cal::fit_dcr_threshold(&input, &v, &d, num("--sigma", 0.05)?)
                            .map_err(inv)?,
                    }
                }
                "count-rate" => {
                    let (t, c) = columns()?;
                    cal::fit_count_rate(
                        &input,
                        &t,
                        &c,
                        num("--interval-s", 1.0)?,
                        num("--skip-min", 0.0)?,
                    )
                    .map_err(inv)?
                }
                "afterpulse" => {
                    let (delay, q) = table_cols(&meas_file, "delay_ns", "charge_pe")?;
                    let ev = one("--events").ok_or_else(|| bad("--events <file> is required"))?;
                    let (_, primary) = table_cols(&ev, "event", "primary_charge_pe")?;
                    let d = cal::AfterpulseData {
                        window: delay
                            .iter()
                            .zip(&q)
                            .filter(|(t, _)| t.is_finite())
                            .map(|(_, q)| *q)
                            .collect(),
                        pretrigger: delay
                            .iter()
                            .zip(&q)
                            .filter(|(t, _)| !t.is_finite())
                            .map(|(_, q)| *q)
                            .collect(),
                        window_ns: num("--window-ns", 4940.0)?,
                        pre_ns: num("--pre-ns", 0.0)?,
                        events: primary.len(),
                        primary_pe_sum: primary.iter().filter(|v| v.is_finite()).sum(),
                    };
                    cal::fit_afterpulse_ratio(&input, &d, num("--threshold", 0.5)?).map_err(inv)?
                }
                "pmt-spe-scan" => {
                    let files = flags.get("--measurement").cloned().unwrap_or_default();
                    let biases: Vec<f64> = flags
                        .get("--bias")
                        .into_iter()
                        .flatten()
                        .map(|b| b.parse().map_err(|_| bad("--bias: not a number")))
                        .collect::<Result<_, _>>()?;
                    if files.len() != biases.len() || files.len() < 3 {
                        return Err(bad(
                            "pmt-spe-scan needs ≥ 3 pairs of --measurement F --bias V",
                        )
                        .into());
                    }
                    let ohm = num("--termination-ohm", 50.0)?;
                    let v_ref = num("--v-ref", 950.0)?;
                    // stage 1: the reference voltage with every parameter free fixes the
                    // under-amplified mean, which the low-gain spectra cannot separate from σ₁
                    let iref = biases
                        .iter()
                        .position(|v| (*v - v_ref).abs() < 1e-9)
                        .ok_or_else(|| bad("--v-ref must be one of the --bias values"))?;
                    let (a, c) = table_cols(&files[iref], "area_vs", "counts")?;
                    let m_u = cal::fit_pmt_spe(&input, &a, &c, ohm, None)
                        .map_err(|e| inv(format!("{v_ref} V: {e}")))?
                        .params["underamplified_mean_frac"]
                        .value;
                    let mut fits = Vec::new();
                    let (mut gv, mut gg, mut ge) = (vec![], vec![], vec![]);
                    for (f, v) in files.iter().zip(&biases) {
                        let (a, c) = table_cols(f, "area_vs", "counts")?;
                        let mut r = cal::fit_pmt_spe(&input, &a, &c, ohm, Some(m_u))
                            .map_err(|e| inv(format!("{v} V: {e}")))?;
                        r.method = format!("{}@{v}V", r.method);
                        let g = r.params["gain"];
                        gv.push(*v);
                        gg.push(g.value);
                        ge.push(g.error);
                        fits.push(r);
                    }
                    let mut gvfit =
                        cal::fit_gain_voltage(&input, &gv, &gg, &ge, v_ref).map_err(inv)?;
                    // the voltage curve first: it is the suggestion's headline fit
                    gvfit.notes.push(format!("from {} SPE fits", fits.len()));
                    extra_fits = fits;
                    gvfit
                }
                "breakdown-temperature" => {
                    let (t, v) = columns()?;
                    cal::fit_breakdown_temperature(
                        &input,
                        &t,
                        &v,
                        num("--t-ref", 298.15)?,
                        num("--sigma", 0.01)?,
                    )
                    .map_err(inv)?
                }
                "finger" => cal::fit_finger_spectrum(
                    &input,
                    spectrum()?,
                    one("--gain").and_then(|g| g.parse().ok()),
                )
                .map_err(inv)?,
                "hamburg-finger" => {
                    let (area, counts) = columns()?;
                    let gain_guess = one("--gain")
                        .map(|g| g.parse().map_err(|_| bad("--gain: not a number")))
                        .transpose()?;
                    let ohm = num("--termination-ohm", 50.0)?;
                    df_calib::hamburg::fit_hamburg_finger(&input, &area, &counts, gain_guess, ohm)
                        .map_err(inv)?
                        .to_param_fit()
                }
                "interarrival" => {
                    let (t, c) = columns()?;
                    cal::fit_interarrival(
                        &input,
                        &t,
                        &c,
                        num("--bin", 0.0)?.max(if t.len() > 1 { t[1] - t[0] } else { 1.0 }),
                    )
                    .map_err(inv)?
                }
                "time-spread" => {
                    let (t, c) = columns()?;
                    let k = num("--rebin", 1.0)?.max(1.0) as usize;
                    let (t, c) = cal::rebin_histogram(&t, &c, k);
                    cal::fit_time_spread(&input, &t, &c, num("--jitter", 0.0)?).map_err(inv)?
                }
                "spectrum" => {
                    let root = calib_dir.parent().unwrap_or(Path::new("."));
                    let catalog = Catalog::load_from_dir(&root.join("library"))?;
                    let project: ProjectFile = match one("--project") {
                        Some(p) => serde_json::from_str(
                            &fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?,
                        )
                        .map_err(|e| bad(format!("{p}: {e}")))?,
                        None => {
                            let m = df_calib::mapping::load_mapping(
                                &calib_dir.join("datasets").join(&ds.id).join("mapping.json"),
                            )?;
                            df_calib::mapping::generate_project(&m, root, &catalog).map_err(inv)?
                        }
                    };
                    let mut free = Vec::new();
                    for f in flags.get("--free").into_iter().flatten() {
                        let (name, rest) = f
                            .split_once('=')
                            .ok_or_else(|| bad("--free NAME=START:STEP:LO:HI"))?;
                        let v: Vec<f64> = rest.split(':').filter_map(|x| x.parse().ok()).collect();
                        if v.len() != 4 {
                            return Err(bad("--free NAME=START:STEP:LO:HI").into());
                        }
                        free.push(cal::FreeParam {
                            name: name.into(),
                            start: v[0],
                            step: v[1],
                            lo: v[2],
                            hi: v[3],
                        });
                    }
                    let cache_dir = calib_dir.join("cache").join("_fit");
                    let opts = cal::SimFitOptions {
                        compare: df_calib::compare::CompareOptions {
                            align_photopeak: false,
                            ..Default::default()
                        },
                        max_eval: num("--max-eval", 60.0)? as usize,
                        ftol: num("--ftol", 0.5)?,
                        hessian_step_frac: 0.5,
                        cache_dir,
                    };
                    cal::fit_spectrum_simulation(
                        &input,
                        &project,
                        &catalog,
                        spectrum()?,
                        &free,
                        &opts,
                    )
                    .map_err(inv)?
                }
                other => return Err(bad(format!("unknown fit method '{other}'")).into()),
            };
            let component = one("--component").unwrap_or_else(|| "sensor".into());
            let mut all = vec![fit];
            all.extend(extra_fits);
            let sugg = cal::Suggestion::new(&input, &component, all);
            let dir = one("-o")
                .map(PathBuf::from)
                .unwrap_or_else(|| calib_dir.join("results").join(&ds.id).join(&method));
            let path = sugg.write(&dir)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&sugg).unwrap());
            } else {
                for f in &sugg.fits {
                    if sugg.fits.len() > 1 {
                        println!("  [{}]", f.method);
                    }
                    for (k, v) in &f.params {
                        println!("  {k:<32} {:.6e} ± {:.3e}", v.value, v.error);
                    }
                    println!("  χ²/ndf {:.2}/{}", f.chi2, f.ndf);
                }
                println!("  suggestion (not applied): {}", path.display());
            }
            Ok(())
        }
        "compare" => {
            let id = args.get(1).ok_or_else(|| {
                bad("data compare requires <dataset_id> --measurement <file> --run <run_id>")
            })?;
            let ds = df_calib::find(&lib, id).map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            let (mut meas_file, mut run_id, mut pick, mut out) = (None, None, None, None);
            let mut opts = df_calib::compare::CompareOptions::default();
            let mut i = 2;
            while i < args.len() {
                let val = || {
                    args.get(i + 1)
                        .cloned()
                        .ok_or_else(|| bad(format!("{} requires a value", args[i])))
                };
                match args[i].as_str() {
                    "--measurement" => meas_file = Some(val()?),
                    "--run" => run_id = Some(val()?),
                    "--spectrum" => pick = Some(val()?),
                    "-o" | "--output" => out = Some(PathBuf::from(val()?)),
                    "--no-align" => {
                        opts.align_photopeak = false;
                        i += 1;
                        continue;
                    }
                    "--json" => {
                        i += 1;
                        continue;
                    }
                    other => return Err(bad(format!("Unknown data compare flag '{other}'")).into()),
                }
                i += 2;
            }
            if ds.role == df_calib::Role::Holdout {
                return Err(bad(format!(
                    "#{} '{}' is a holdout set: it is only compared once, with the fitted parameters, via `data holdout`",
                    ds.number, ds.id
                ))
                .into());
            }
            let meas_file = meas_file.ok_or_else(|| bad("--measurement is required"))?;
            let run_id = run_id.ok_or_else(|| bad("--run is required"))?;
            let ms = df_calib::import::import_file(Path::new(&meas_file))
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let spectrum = ms
                .iter()
                .filter_map(|m| match m {
                    df_calib::measurement::Measurement::Spectrum(s) => Some(s),
                    _ => None,
                })
                .find(|s| pick.as_ref().is_none_or(|p| &s.name == p))
                .ok_or_else(|| bad("the measurement file holds no (matching) spectrum"))?;
            let root = calib_dir.parent().unwrap_or(Path::new("."));
            let events = root.join("runs").join(&run_id).join("events.csv");
            let text = fs::read_to_string(&events).map_err(|e| {
                DfError::new(ErrorKind::NotFound, format!("{}: {e}", events.display()))
            })?;
            let t = df_calib::import::csv_table(&text, "events")?;
            let sim = t
                .column("peak_mv")
                .ok_or_else(|| bad("events.csv has no peak_mv column"))?;
            let c = df_calib::compare::compare(spectrum, &sim, &opts)
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let dir = out.unwrap_or_else(|| calib_dir.join("reports").join(&ds.id).join(&run_id));
            df_calib::compare::write_report(
                &dir,
                &c,
                &df_calib::compare::ReportContext {
                    dataset: ds,
                    measurement: &meas_file,
                    run_id: &run_id,
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&c).unwrap());
            } else {
                println!(
                    "  scale {:.5} | Δres {} pp | χ²/ndf {:.3} | KS D {:.4} p {:.3e} | gate {}",
                    c.scale,
                    c.d_resolution_pp
                        .map(|v| format!("{v:+.2}"))
                        .unwrap_or_else(|| "—".into()),
                    c.chi2_ndf,
                    c.ks_d,
                    c.ks_p,
                    ds.status()
                );
                println!("  report: {}", dir.join("report.md").display());
            }
            Ok(())
        }
        "project" => {
            let id = args
                .get(1)
                .ok_or_else(|| bad("data project requires <dataset_id> [-o <file>]"))?;
            let ds = df_calib::find(&lib, id).map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            let mp = calib_dir.join("datasets").join(&ds.id).join("mapping.json");
            let m = df_calib::mapping::load_mapping(&mp)
                .map_err(|e| DfError::new(ErrorKind::NotFound, e))?;
            let root = calib_dir.parent().unwrap_or(Path::new("."));
            let catalog = Catalog::load_from_dir(&root.join("library"))?;
            let p = df_calib::mapping::generate_project(&m, root, &catalog)
                .map_err(|e| DfError::new(ErrorKind::Invalid, format!("{id}: {e}")))?;
            let text = serde_json::to_string_pretty(&p).unwrap() + "\n";
            match (args.get(2).map(String::as_str), args.get(3)) {
                (Some("-o"), Some(out)) => {
                    fs::write(out, text).map_err(|e| e.to_string())?;
                    println!("wrote {out} ({:?}, gate: {})", m.kind, ds.status());
                }
                (None, _) => print!("{text}"),
                _ => return Err(bad("usage: data project <dataset_id> [-o <file>]").into()),
            }
            Ok(())
        }
        "import" => {
            let file = args
                .get(1)
                .ok_or_else(|| bad("data import requires <file>"))?;
            let ms = df_calib::import::import_file(Path::new(file))
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&ms).unwrap());
                return Ok(());
            }
            for m in &ms {
                match m {
                    df_calib::measurement::Measurement::Spectrum(s) => println!(
                        "  spectrum  {:<30} {} channels, {} counts, x in {}{}",
                        s.name,
                        s.counts.len(),
                        s.total(),
                        s.x_unit,
                        s.live_time_s
                            .map(|t| format!(", live time {t} s"))
                            .unwrap_or_default()
                    ),
                    df_calib::measurement::Measurement::Table(t) => {
                        let cols: Vec<String> = t
                            .columns
                            .iter()
                            .zip(&t.units)
                            .map(|(c, u)| {
                                if u.is_empty() {
                                    c.clone()
                                } else {
                                    format!("{c} [{u}]")
                                }
                            })
                            .collect();
                        println!(
                            "  table     {:<30} {} rows: {}",
                            t.name,
                            t.rows.len(),
                            cols.join(", ")
                        )
                    }
                    df_calib::measurement::Measurement::Waveform(w) => println!(
                        "  waveform  {:<30} {} samples [{}]",
                        w.name,
                        w.values.len(),
                        w.unit
                    ),
                }
            }
            Ok(())
        }
        "muon-report" => {
            // Real log: data muon-report <measurements.csv>; pipeline test: --synthetic.
            let synthetic = args.iter().any(|a| a == "--synthetic");
            let file = args.get(1).filter(|a| !a.starts_with('-'));
            let out = args
                .iter()
                .position(|a| a == "-o")
                .and_then(|i| args.get(i + 1));
            let table = match (file, synthetic) {
                (Some(f), false) => {
                    let text = fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
                    df_calib::import::counter_runs_csv(&text, "muon")
                }
                (None, true) => {
                    df_calib::import::counter_runs_csv(&df_calib::muon::synthetic_log(1), "muon")
                }
                _ => return Err(bad(
                    "usage: data muon-report <measurements.csv> | --synthetic [--json] [-o <file>]",
                )
                .into()),
            }
            .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let report = df_calib::muon::analyze(&table, synthetic)
                .map_err(|e| DfError::new(ErrorKind::Invalid, e))?;
            let text = if json {
                serde_json::to_string_pretty(&report).unwrap()
            } else {
                df_calib::muon::render_markdown(&report)
            };
            match out {
                Some(p) => fs::write(p, text).map_err(|e| e.to_string())?,
                None => println!("{text}"),
            }
            Ok(())
        }
        other => Err(bad(format!("Unknown data subcommand '{other}'")).into()),
    }
}

fn runs_command(runs_dir: &Path, args: &[String]) -> Result<(), CliFailure> {
    use df_analysis::runs;
    let sub = args
        .first()
        .ok_or_else(|| bad("runs requires list|stats|prune|pin|unpin"))?;
    if sub == "pin" || sub == "unpin" {
        let id = args
            .get(1)
            .ok_or_else(|| bad(format!("runs {sub} requires <run_id>")))?;
        if args.len() > 2 {
            return Err(bad(format!("Unknown runs {sub} argument '{}'", args[2])).into());
        }
        runs::set_pinned(runs_dir, id, sub == "pin").map_err(|e| {
            let kind = if df_analysis::valid_run_id(id) {
                ErrorKind::NotFound
            } else {
                ErrorKind::BadRequest
            };
            DfError::new(kind, e)
        })?;
        println!("{} {id}", if sub == "pin" { "Pinned" } else { "Unpinned" });
        return Ok(());
    }
    let mut json = false;
    let mut yes = false;
    let mut spec = runs::RunsPruneSpec::default();
    let mut i = 1;
    while i < args.len() {
        let val = || {
            args.get(i + 1)
                .ok_or_else(|| bad(format!("{} requires a value", args[i])))
        };
        match (sub.as_str(), args[i].as_str()) {
            (_, "--json") => json = true,
            ("prune", "--all") => spec.all = true,
            ("prune", "--invalid") => spec.invalid = true,
            ("prune", "--tests") => spec.tests = true,
            ("prune", "--yes") => yes = true,
            ("prune", "--dry-run") => spec.dry_run = true,
            ("prune", "--older-than") => {
                spec.older_than_s = Some(parse_duration_s(val()?)?);
                i += 1;
            }
            ("prune", "--max-size") => {
                spec.max_bytes = Some(parse_size_bytes(val()?)?);
                i += 1;
            }
            ("prune", "--keep") => {
                let v = val()?;
                spec.keep = Some(
                    v.parse()
                        .map_err(|_| bad(format!("--keep needs a count, got '{v}'")))?,
                );
                i += 1;
            }
            (_, other) => return Err(bad(format!("Unknown runs {sub} flag '{other}'")).into()),
        }
        i += 1;
    }
    match sub.as_str() {
        "list" => {
            let all = runs::scan(runs_dir);
            if json {
                return print_json(&all);
            }
            println!(
                "  {:<22} {:<6} {:<24} {:>10} {:>4}",
                "run_id", "kind", "project", "size", "pin"
            );
            for r in &all {
                let kind = match r.kind {
                    Some(df_analysis::RunKind::Study) => "study",
                    Some(df_analysis::RunKind::Sweep) => "sweep",
                    None => "?",
                };
                println!(
                    "  {:<22} {:<6} {:<24} {:>10} {:>4}{}",
                    r.run_id,
                    kind,
                    r.project_name,
                    human_bytes(r.bytes),
                    if r.pinned { "yes" } else { "" },
                    r.problem
                        .as_deref()
                        .map(|p| format!("  INVALID: {p}"))
                        .unwrap_or_default()
                );
            }
        }
        "stats" => {
            let st = runs::stats(runs_dir);
            if json {
                return print_json(&st);
            }
            println!("=== Runs: {} ===", runs_dir.display());
            println!(
                "  runs {} (invalid {}, pinned {}), total {}",
                st.runs,
                st.invalid,
                st.pinned,
                human_bytes(st.bytes)
            );
            if st.temp_dirs > 0 {
                println!(
                    "  {} leftover temp dir(s) from interrupted writes.",
                    st.temp_dirs
                );
            }
        }
        "prune" => {
            if !spec.has_criterion() {
                return Err(bad(
                    "runs prune needs a criterion: --tests, --invalid, --older-than <age>, --keep <n>, --max-size <size> or --all",
                )
                .into());
            }
            // `--tests` always lists first and asks before deleting (unless --yes / --dry-run).
            if spec.tests && !spec.dry_run && !yes && !json {
                let mut preview = spec.clone();
                preview.dry_run = true;
                let p = runs::prune(runs_dir, &preview, df_orchestrator::cache::now_unix())?;
                for e in &p.removed {
                    println!(
                        "  Would remove {} ({}, {})",
                        e.run_id,
                        human_bytes(e.bytes),
                        e.label
                    );
                }
                if p.removed.is_empty() {
                    println!("No runs selected.");
                    return Ok(());
                }
                print!(
                    "Remove {} run(s), {}? [y/N] ",
                    p.removed.len(),
                    human_bytes(p.removed_bytes)
                );
                let _ = std::io::Write::flush(&mut std::io::stdout());
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                if !matches!(line.trim(), "y" | "Y" | "yes") {
                    println!("Aborted; nothing removed (use --yes to skip the prompt).");
                    return Ok(());
                }
            }
            let r = runs::prune(runs_dir, &spec, df_orchestrator::cache::now_unix())?;
            if json {
                return print_json(&r);
            }
            let verb = if r.dry_run { "Would remove" } else { "Removed" };
            for e in &r.removed {
                let why = e.problem.as_deref().unwrap_or("selected");
                println!("  {verb} {} ({}, {why})", e.run_id, human_bytes(e.bytes));
            }
            println!(
                "{verb} {} run(s), {}; kept {} (pinned runs are never removed).",
                r.removed.len(),
                human_bytes(r.removed_bytes),
                r.kept
            );
            if r.temp_dirs_removed > 0 {
                println!("Removed {} leftover temp dir(s).", r.temp_dirs_removed);
            }
        }
        other => {
            return Err(bad(format!(
                "Unknown runs subcommand '{other}' (use list|stats|prune|pin|unpin)"
            ))
            .into())
        }
    }
    Ok(())
}

/// Runs an analysis script on an archived run, synchronously (same sandbox as df-server).
fn analyze_command(cwd: &Path, args: &[String]) -> Result<(), CliFailure> {
    use df_analysis::script::{self, ScriptEnv, ScriptLang, ScriptRequest};
    let usage = "analyze requires <run_id> <script.py|script.C> [--timeout S] [--mem MB]";
    let run_id = args.first().ok_or_else(|| bad(usage))?;
    let file = args.get(1).ok_or_else(|| bad(usage))?;
    let mut timeout_s = None;
    let mut mem_mb = None;
    let mut i = 2;
    while i < args.len() {
        let v = args
            .get(i + 1)
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| bad(format!("{} needs a number", args[i])))?;
        match args[i].as_str() {
            "--timeout" => timeout_s = Some(v),
            "--mem" => mem_mb = Some(v),
            other => return Err(bad(format!("Unknown analyze flag '{other}'")).into()),
        }
        i += 2;
    }
    let lang = match Path::new(file).extension().and_then(|e| e.to_str()) {
        Some("py") => ScriptLang::Python,
        Some("C") | Some("cpp") | Some("cc") | Some("cxx") => ScriptLang::Cpp,
        _ => return Err(bad("script must end in .py (Python) or .C/.cpp (ROOT macro)").into()),
    };
    let source = fs::read_to_string(file)
        .map_err(|e| DfError::new(ErrorKind::NotFound, format!("Cannot read '{file}': {e}")))?;
    let runs_dir = cwd.join("runs");
    let env = ScriptEnv::load_or_default(&cwd.join("env_profile.json"));
    let req = ScriptRequest {
        run_id: run_id.clone(),
        lang,
        source,
        name: Path::new(file)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        timeout_s,
        mem_mb,
    };
    script::check_request(&runs_dir, &req, &env).map_err(bad)?;
    let aid = script::new_analysis_id(&runs_dir, run_id)?;
    let rec = script::run_script(
        &runs_dir,
        &cwd.join("analysis").join("lib"),
        &aid,
        &req,
        &env,
        &mut (),
    )?;
    print!("{}", rec.stdout_tail);
    if !rec.stderr_tail.trim().is_empty() {
        eprint!("{}", rec.stderr_tail);
    }
    println!(
        "Analysis {} [{}] {:.0} ms -> runs/{}/analysis/{}/out",
        rec.analysis_id, rec.status, rec.elapsed_ms, run_id, rec.analysis_id
    );
    for o in &rec.outputs {
        println!("  {:<6} {} ({})", o.kind, o.name, human_bytes(o.bytes));
    }
    if rec.status != "done" {
        return Err(DfError::new(
            ErrorKind::Engine,
            rec.message.unwrap_or_else(|| rec.status.clone()),
        )
        .into());
    }
    Ok(())
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<(), CliFailure> {
    println!(
        "{}",
        serde_json::to_string_pretty(v).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// Removes a boolean flag from `args`; true if it was present.
fn take_switch(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

fn bad(message: impl Into<String>) -> DfError {
    DfError::new(ErrorKind::BadRequest, message)
}

/// Catalog-aware validation; all issues become the CLI failure.
fn validated(catalog: &Catalog, proj: &ProjectFile) -> Result<BTreeMap<String, f64>, CliFailure> {
    let (params, issues) = catalog.validate_project(proj);
    if issues.is_empty() {
        Ok(params)
    } else {
        Err(CliFailure(issues))
    }
}

/// Every CLI error, typed. Plain `String` errors from library code become kind `failed`.
#[derive(Debug)]
struct CliFailure(Vec<DfError>);

impl From<DfError> for CliFailure {
    fn from(e: DfError) -> Self {
        Self(vec![e])
    }
}

impl From<String> for CliFailure {
    fn from(e: String) -> Self {
        Self(vec![e.into()])
    }
}

impl From<&str> for CliFailure {
    fn from(e: &str) -> Self {
        Self(vec![e.into()])
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ErrorFormat {
    Text,
    Json,
}

/// Removes `--error-format text|json` from anywhere in `args`.
fn take_error_format(args: &mut Vec<String>) -> Result<ErrorFormat, DfError> {
    let Some(i) = args.iter().position(|a| a == "--error-format") else {
        return Ok(ErrorFormat::Text);
    };
    let fmt = match args.get(i + 1).map(String::as_str) {
        Some("text") => ErrorFormat::Text,
        Some("json") => ErrorFormat::Json,
        _ => return Err(bad("--error-format requires text|json")),
    };
    args.drain(i..i + 2);
    Ok(fmt)
}

fn report_failure(f: &CliFailure, fmt: ErrorFormat) {
    match fmt {
        ErrorFormat::Json => eprintln!("{}", error_body(&f.0)),
        ErrorFormat::Text if f.0.len() == 1 => {
            eprintln!("Error [{}]: {}", f.0[0].kind.as_str(), f.0[0])
        }
        ErrorFormat::Text => {
            let kind = f.0.first().map_or("failed", |e| e.kind.as_str());
            eprintln!("Error [{kind}]: {} issue(s)", f.0.len());
            for e in &f.0 {
                eprintln!("  {e}");
            }
        }
    }
}

fn parse_flags(args: &[String]) -> Result<CliOptions, String> {
    let mut lod = None;
    let mut spice = None;
    let mut overrides = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--lod" => {
                let val = args.get(i + 1).ok_or("--lod requires a value")?;
                lod = Some(FidelityLevel::parse(val)?);
                i += 2;
            }
            "--spice" => {
                let val = args
                    .get(i + 1)
                    .ok_or("--spice requires auto|ngspice|ltspice|behavioral")?;
                spice = Some(val.clone());
                i += 2;
            }
            "--set" => {
                let kv = args.get(i + 1).ok_or("--set requires KEY=VALUE")?;
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("Invalid --set '{kv}', expected KEY=VALUE"))?;
                overrides.push((k.trim().to_string(), v.trim().to_string()));
                i += 2;
            }
            other => return Err(format!("Unknown flag '{other}'")),
        }
    }
    Ok(CliOptions {
        lod,
        spice,
        overrides,
    })
}

fn import_spice_component(cwd: &Path, args: &[String]) -> Result<(), String> {
    let src_str = args
        .first()
        .ok_or("import-spice requires <file.lib|.cir> --id <component_id>")?;
    let mut comp_id: Option<String> = None;
    let mut vendor = "User Imported SPICE".to_string();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--id" => {
                comp_id = args.get(i + 1).cloned();
                i += 2;
            }
            "--vendor" => {
                vendor = args.get(i + 1).cloned().ok_or("--vendor requires a name")?;
                i += 2;
            }
            other => return Err(format!("Unknown import-spice flag '{other}'")),
        }
    }
    let id = comp_id.ok_or("--id <component_id> is required")?;
    let src_path = Path::new(src_str);
    let raw =
        fs::read(src_path).map_err(|e| format!("Cannot read '{}': {e}", src_path.display()))?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let hash = sha256_bytes(&raw);
    let fname = src_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("circuit.lib");
    let subckts = parse_spice_subcircuits(&text, fname, &hash);
    if subckts.is_empty() {
        return Err(format!("No .subckt definitions found in '{src_str}'"));
    }

    let safe_folder = id.replace('.', "_");
    let dest_dir = cwd.join("library").join("user").join(&safe_folder);
    let spice_dir = dest_dir.join("spice");
    fs::create_dir_all(&spice_dir).map_err(|e| format!("Cannot create dir: {e}"))?;
    fs::write(spice_dir.join(fname), &raw).map_err(|e| format!("Cannot copy SPICE file: {e}"))?;

    let manifest = ComponentManifest {
        schema_version: "detforge.studio.component/v1".to_string(),
        id: id.clone(),
        vendor,
        part_number: subckts[0].name.clone(),
        category: ComponentCategory::Circuit,
        description: format!("Imported SPICE subcircuit ({} pins)", subckts[0].pins.len()),
        datasheet_ref: format!("Imported from {fname}"),
        parameters: BTreeMap::new(),
        tables: BTreeMap::new(),
        spice_file: Some(format!("spice/{fname}")),
        geometry_file: None,
    };
    let manifest_json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("component.json"),
        format!(
            "{manifest_json}
"
        ),
    )
    .map_err(|e| format!("Cannot write manifest: {e}"))?;

    println!("Imported SPICE component '{id}' -> {}", dest_dir.display());
    for sc in subckts {
        println!("  .subckt {} ({})", sc.name, sc.pins.join(", "));
    }
    Ok(())
}

#[derive(Debug)]
struct PerfCliArgs {
    show_help: bool,
    cfg: BenchConfig,
    as_json: bool,
    out_path: Option<PathBuf>,
}

fn perf_usage() -> String {
    format!(
        "DetForge Studio performance benchmark (df-studio perf)\n\n\
         Usage:\n  \
         df-studio perf [--root DIR] [--iters N] [--warmup N] [--only OPS] [--json] [--out FILE]\n\n\
         Operations ({}):\n  {}\n",
        ALL_OPS.len(),
        ALL_OPS.join(", ")
    )
}

fn parse_perf_args(default_root: PathBuf, args: &[String]) -> Result<PerfCliArgs, DfError> {
    let mut cfg = BenchConfig::default_for(default_root);
    let mut as_json = false;
    let mut out_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                return Ok(PerfCliArgs {
                    show_help: true,
                    cfg,
                    as_json,
                    out_path,
                });
            }
            "--root" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| bad("--root requires a path"))?;
                cfg.root = PathBuf::from(v);
                i += 1;
            }
            "--iters" => {
                let n = args
                    .get(i + 1)
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(|| bad("--iters requires a positive integer"))?;
                if n == 0 {
                    return Err(bad("--iters must be >= 1"));
                }
                cfg.iterations = n;
                i += 1;
            }
            "--warmup" => {
                let n = args
                    .get(i + 1)
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(|| bad("--warmup requires a non-negative integer"))?;
                cfg.warmup = n;
                i += 1;
            }
            "--only" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| bad("--only requires a comma-separated list of operations"))?;
                cfg.only = Some(v.split(',').map(str::to_string).collect());
                i += 1;
            }
            "--json" => as_json = true,
            "--out" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| bad("--out requires a file path"))?;
                out_path = Some(PathBuf::from(v));
                i += 1;
            }
            other => {
                return Err(bad(format!(
                    "unknown perf flag '{other}'\n\n{}",
                    perf_usage()
                )));
            }
        }
        i += 1;
    }
    Ok(PerfCliArgs {
        show_help: false,
        cfg,
        as_json,
        out_path,
    })
}

fn run_perf_cli(args: &[String]) -> Result<(), CliFailure> {
    let root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let parsed = parse_perf_args(root, args)?;
    if parsed.show_help {
        print!("{}", perf_usage());
        return Ok(());
    }
    let _alloc_guard = PerfAllocGuard::start();
    let probe = AllocProbe {
        reset: perf_reset_probe,
        sample: perf_sample_probe,
    };
    let report = run_suite(&parsed.cfg, Some(probe))?;
    let rendered = if parsed.as_json {
        let s = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("JSON serialization error: {e}"))?;
        format!("{s}\n")
    } else {
        format_markdown_table(&report)
    };
    if let Some(path) = parsed.out_path {
        fs::write(&path, rendered)
            .map_err(|e| format!("cannot write '{}': {e}", path.display()))?;
    } else {
        print!("{rendered}");
    }
    Ok(())
}

fn run_cli(mut args: Vec<String>) -> Result<(), CliFailure> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print_usage();
        return Ok(());
    }
    if args[0] == "perf" {
        return run_perf_cli(&args[1..]);
    }

    let cwd = env::current_dir().map_err(|e| format!("cwd error: {e}"))?;
    let catalog = Catalog::load_from_dir(&cwd.join("library"))?;
    let hw = HardwareSummary::load_or_default(&cwd.join("env_profile.json"));
    let orch = Orchestrator::new(cwd.join("cache"), hw);
    let archive =
        matches!(args[0].as_str(), "run" | "sweep") && take_switch(&mut args, "--archive");
    let archive_cfg = df_analysis::ArchiveConfig::new(cwd.join("runs"));

    match args[0].as_str() {
        "batch" => {
            batch::run_batch(&cwd, &args[1..])?;
        }
        "serve" => {
            let mut port: u16 = 7878;
            let open = !take_switch(&mut args, "--no-open");
            if args.get(1).map(String::as_str) == Some("--port") {
                if let Some(p) = args.get(2) {
                    port = p.parse::<u16>().map_err(|_| "Invalid --port value")?;
                }
            }
            df_server::serve_opts(&cwd, port, open)?;
        }
        "cad-inspect" => {
            let path_str = args.get(1).ok_or("cad-inspect requires <mesh.stl>")?;
            let mut unit = "mm";
            if args.get(2).map(String::as_str) == Some("--unit") {
                unit = args
                    .get(3)
                    .map(String::as_str)
                    .ok_or("--unit requires a value")?;
            }
            let mesh = load_stl(Path::new(path_str), unit)?;
            let s = &mesh.summary;
            println!("=== DetForge CAD Mesh Inspector ===");
            println!("  File         : {} ({})", s.source_path, s.format);
            println!("  SHA-256      : {}", &s.sha256[..16]);
            println!(
                "  Triangles    : {} (degenerate skipped: {})",
                s.triangle_count, s.degenerate_count
            );
            println!(
                "  Size (mm)    : {:.3} x {:.3} x {:.3}",
                s.size_mm[0], s.size_mm[1], s.size_mm[2]
            );
            println!(
                "  Volume       : {:.4} mm^3 | Surface Area: {:.4} mm^2",
                s.volume_mm3, s.area_mm2
            );
        }
        "field-sim" => {
            let path_str = args.get(1).ok_or("field-sim requires <comsol_field.txt>")?;
            let mut edep_kev = 59.5_f64;
            let mut depth_um = 150.0_f64;
            let mut mat_name = "si".to_string();
            let mut rf_ohm = 100_000.0_f64;
            let mut spice_pref: Option<String> = None;
            let mut idx = 2;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--edep-kev" => {
                        edep_kev = args
                            .get(idx + 1)
                            .ok_or("--edep-kev needs value")?
                            .parse()
                            .map_err(|_| "bad --edep-kev")?;
                        idx += 2;
                    }
                    "--depth-um" => {
                        depth_um = args
                            .get(idx + 1)
                            .ok_or("--depth-um needs value")?
                            .parse()
                            .map_err(|_| "bad --depth-um")?;
                        idx += 2;
                    }
                    "--material" => {
                        mat_name = args.get(idx + 1).ok_or("--material needs value")?.clone();
                        idx += 2;
                    }
                    "--rf" => {
                        rf_ohm = args
                            .get(idx + 1)
                            .ok_or("--rf needs value")?
                            .parse()
                            .map_err(|_| "bad --rf")?;
                        idx += 2;
                    }
                    "--spice" => {
                        spice_pref = Some(args.get(idx + 1).ok_or("--spice needs value")?.clone());
                        idx += 2;
                    }
                    other => return Err(bad(format!("Unknown field-sim flag '{other}'")).into()),
                }
            }
            let grid = ComsolFieldGrid::from_file(Path::new(path_str))?;
            let (lo, hi) = grid.bounds_m();
            let mid_x = 0.5 * (lo[0] + hi[0]);
            let mid_y = 0.5 * (lo[1] + hi[1]);
            let material = SemiconductorMaterial::parse(&mat_name)?;
            let cfg = RamoSimConfig {
                deposit_pos_m: [mid_x, mid_y, depth_um * 1e-6],
                edep_kev,
                material,
                dt_s: 0.05e-9,
                max_time_s: 120e-9,
            };
            let res = simulate_ramo_pulse(&grid, &cfg)?;
            let out_dir = cwd.join("cache").join("_field_sim");
            fs::create_dir_all(&out_dir).map_err(|e| format!("dir error: {e}"))?;
            let mut ramo_csv = String::from("time_ns,i_e_ua,i_h_ua,i_total_ua\n");
            for k in 0..res.times_ns.len() {
                ramo_csv.push_str(&format!(
                    "{:.4},{:.6},{:.6},{:.6}\n",
                    res.times_ns[k], res.i_electron_ua[k], res.i_hole_ua[k], res.i_total_ua[k]
                ));
            }
            let ramo_csv_path = out_dir.join("ramo_current.csv");
            fs::write(&ramo_csv_path, ramo_csv).map_err(|e| format!("write error: {e}"))?;
            let (nx, ny, nz) = grid.dims();
            println!("=== DetForge COMSOL Field + Shockley-Ramo Simulation ===");
            println!(
                "  Field Grid      : {} ({nx}x{ny}x{nz}, sha={})",
                path_str,
                &grid.sha256[..12]
            );
            println!(
                "  Material        : {} | E_dep = {:.2} keV ({:.0} e-h pairs)",
                material.name, edep_kev, res.n_eh_pairs
            );
            println!("  Deposit Depth   : z = {:.1} um", depth_um);
            println!(
                "  Drift Times     : t_e = {:.2} ns | t_h = {:.2} ns",
                res.electron_collection_ns, res.hole_collection_ns
            );
            println!(
                "  Ramo Integral   : {:.4} fC vs Exact q*dPhi_w = {:.4} fC (err = {:.4}%)",
                res.integrated_charge_fc, res.ramo_expected_charge_fc, res.ramo_relative_error_pct
            );
            println!("  Ramo Pulse CSV  : {}", ramo_csv_path.display());
            let skip_spice = spice_pref
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("none"));
            if !skip_spice {
                if let Some(eng) = detect_spice_engine(spice_pref.as_deref()) {
                    let circuit = catalog.get("circuit.tia_fast_ideal")?;
                    let pwl = ramo_to_pwl_pulse(&res);
                    let sim_params = SpiceSimParams {
                        feedback_r_ohm: rf_ohm,
                        bandwidth_mhz: 80.0,
                        temperature_k: 300.0,
                        rail_v: 3.3,
                        anchor_count: 5,
                        seed: 2026,
                    };
                    let (wf, deck_path) = run_single_spice_pulse(
                        &eng,
                        &out_dir,
                        "ramo_tia",
                        circuit,
                        &pwl,
                        &sim_params,
                    )?;
                    println!("  SPICE Readout   : {} | R_f = {:.0} Ohm | V_peak = {:.3} mV | PWL err = {:.4}%", eng.label(), rf_ohm, wf.peak_voltage_mv, pwl.relative_charge_error * 100.0);
                    println!("  SPICE Deck      : {}", deck_path.display());
                }
            }
        }
        "sweep" => {
            let path = args
                .get(1)
                .ok_or("sweep requires <project.dfproj.json> --param <KEY> --values <v1,v2,...>")?;
            let mut param: Option<String> = None;
            let mut values: Vec<f64> = Vec::new();
            let mut lod: Option<FidelityLevel> = None;
            let mut spice: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--param" => {
                        param = Some(args.get(i + 1).ok_or("--param needs a key")?.clone());
                        i += 2;
                    }
                    "--values" => {
                        let raw = args
                            .get(i + 1)
                            .ok_or("--values needs comma-separated numbers")?;
                        for tok in raw.split(',') {
                            let v = tok
                                .trim()
                                .parse::<f64>()
                                .map_err(|_| format!("Bad sweep value '{tok}'"))?;
                            values.push(v);
                        }
                        i += 2;
                    }
                    "--lod" => {
                        lod = Some(FidelityLevel::parse(
                            args.get(i + 1).ok_or("--lod needs value")?,
                        )?);
                        i += 2;
                    }
                    "--spice" => {
                        spice = Some(args.get(i + 1).ok_or("--spice needs value")?.clone());
                        i += 2;
                    }
                    other => return Err(bad(format!("Unknown sweep flag '{other}'")).into()),
                }
            }
            let parameter = param.ok_or("--param <KEY> is required")?;
            let proj = load_project(path, &[])?;
            validated(&catalog, &proj)?;
            let run_opts = RunOptions {
                lod_override: lod,
                spice_preference: spice,
            };
            let sw_req = SweepRequest {
                parameter: parameter.clone(),
                values,
            };
            let sw = orch.run_sweep(&proj, &catalog, &sw_req, &run_opts)?;
            if archive {
                let m = df_analysis::archive_sweep(&archive_cfg, &proj, &run_opts, &sw)?;
                println!("Run archive: runs/{}", m.run_id);
            }
            println!(
                "=== DetForge Studio · Parametric Sweep: {} ({} [{}]) ===",
                sw.project_name, sw.parameter, sw.unit
            );
            println!(
                "  Backends: {} -> {} | Total: {:.1} ms\n",
                sw.transport_backend, sw.electronics_backend, sw.total_elapsed_ms
            );
            println!(
                "  {:>10} | {:>9} | {:>12} | {:>8} | {:>7} | {:>9} | {:>8}",
                sw.parameter, "Eff (%)", "Peak (mV)", "R (%)", "Clip", "CacheHit", "Time ms"
            );
            println!("  {}", "-".repeat(78));
            let out_dir = cwd.join("cache").join("_sweeps");
            fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
            let mut csv = format!(
                "{},eff_pct,mean_q_pc,photopeak_mv,resolution_pct,clipped,cache_hits\n",
                sw.parameter
            );
            for pt in &sw.points {
                let pk = pt
                    .photopeak_mv
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into());
                let res = pt
                    .resolution_pct
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into());
                println!(
                    "  {:>10.3} | {:>9.2} | {:>12} | {:>8} | {:>7} | {:>5}/{:<3} | {:>8.1}",
                    pt.value,
                    pt.interaction_eff_pct,
                    pk,
                    res,
                    pt.clipped_events,
                    pt.cache_hits,
                    pt.total_stages,
                    pt.elapsed_ms
                );
                csv.push_str(&format!(
                    "{},{:.3},{:.3},{},{},{},{}\n",
                    pt.value,
                    pt.interaction_eff_pct,
                    pt.mean_charge_pc,
                    pt.photopeak_mv.unwrap_or(0.0),
                    pt.resolution_pct.unwrap_or(0.0),
                    pt.clipped_events,
                    pt.cache_hits
                ));
            }
            let csv_path = out_dir.join(format!("sweep_{}.csv", sw.parameter));
            fs::write(&csv_path, csv).map_err(|e| e.to_string())?;
            println!("\n  Sweep CSV: {}", csv_path.display());
        }
        "cache" => {
            cache_command(&cwd.join("cache"), &args[1..])?;
        }
        "runs" => {
            runs_command(&cwd.join("runs"), &args[1..])?;
        }
        "data" => {
            data_command(&cwd.join("calibration"), &args[1..])?;
        }
        "analyze" => {
            analyze_command(&cwd, &args[1..])?;
        }
        "export" => {
            let id = args
                .get(1)
                .ok_or_else(|| bad("export requires <run_id> [-o <file.zip>]"))?;
            let out = match args.get(2).map(String::as_str) {
                None => PathBuf::from(format!("{id}.zip")),
                Some("-o") | Some("--output") => {
                    PathBuf::from(args.get(3).ok_or_else(|| bad("-o requires a file name"))?)
                }
                Some(other) => return Err(bad(format!("Unknown export flag '{other}'")).into()),
            };
            let runs_dir = cwd.join("runs");
            if let Err(e) = df_analysis::export::run_manifest(&runs_dir, id) {
                let kind = match e {
                    df_analysis::export::LookupError::BadRunId => ErrorKind::BadRequest,
                    _ => ErrorKind::NotFound,
                };
                return Err(DfError::new(kind, e.to_string()).into());
            }
            let m = df_analysis::export::export_run_zip(&runs_dir, id, &out)?;
            println!(
                "Exported run {} ({} files) -> {}",
                m.run_id,
                m.files.len() + 1,
                out.display()
            );
        }
        "report" => {
            let id = args
                .get(1)
                .ok_or_else(|| bad("report requires <run_id> [-o <dir>]"))?;
            let dir = match args.get(2).map(String::as_str) {
                None => PathBuf::from("."),
                Some("-o") | Some("--output") => {
                    PathBuf::from(args.get(3).ok_or_else(|| bad("-o requires a directory"))?)
                }
                Some(other) => return Err(bad(format!("Unknown report flag '{other}'")).into()),
            };
            let r = df_analysis::report::run_report(&cwd.join("runs"), id).map_err(|e| {
                let kind = match e {
                    df_analysis::export::LookupError::BadRunId => ErrorKind::BadRequest,
                    _ => ErrorKind::NotFound,
                };
                DfError::new(kind, e.to_string())
            })?;
            fs::create_dir_all(&dir)
                .map_err(|e| format!("Failed creating '{}': {e}", dir.display()))?;
            // The Markdown links `report.png`; name both after the run so they stay paired.
            let md_path = dir.join(format!("{id}-report.md"));
            let md = r
                .markdown
                .replace("](report.png)", &format!("]({id}-report.png)"));
            fs::write(&md_path, md)
                .map_err(|e| format!("Failed writing '{}': {e}", md_path.display()))?;
            println!("Report  : {}", md_path.display());
            if let Some(png) = &r.png {
                let png_path = dir.join(format!("{id}-report.png"));
                fs::write(&png_path, png)
                    .map_err(|e| format!("Failed writing '{}': {e}", png_path.display()))?;
                println!("Plot    : {}", png_path.display());
            }
            println!(
                "Seed {} · DetForge {} · project SHA-256 {}",
                r.provenance
                    .seed
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "?".into()),
                r.provenance.run_version,
                r.provenance.project_sha256.as_deref().unwrap_or("?")
            );
        }
        "coinc" => {
            let mut mode = CoincMode::MuonHodoscope;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--mode" {
                    mode = CoincMode::parse(
                        args.get(i + 1)
                            .ok_or("--mode needs muon-hodoscope|pet-511|muon-tomography")?,
                    )?;
                    break;
                }
                i += 1;
            }
            let mut cfg = match mode {
                CoincMode::MuonHodoscope => CoincConfig::default_muon_hodoscope(),
                CoincMode::Pet511 => CoincConfig::default_pet_511(),
                CoincMode::MuonTomography => CoincConfig::default_muon_tomography(),
            };
            let mut idx = 1;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--mode" => {
                        idx += 2;
                    }
                    "--sep-mm" => {
                        cfg.separation_mm = args
                            .get(idx + 1)
                            .ok_or("--sep-mm needs value")?
                            .parse()
                            .map_err(|_| "bad --sep-mm")?;
                        idx += 2;
                    }
                    "--offset-mm" => {
                        cfg.source_offset_mm = args
                            .get(idx + 1)
                            .ok_or("--offset-mm needs value")?
                            .parse()
                            .map_err(|_| "bad --offset-mm")?;
                        idx += 2;
                    }
                    "--window-ns" => {
                        cfg.coincidence_window_ns = args
                            .get(idx + 1)
                            .ok_or("--window-ns needs value")?
                            .parse()
                            .map_err(|_| "bad --window-ns")?;
                        idx += 2;
                    }
                    "--disc" => {
                        cfg.discriminator = DiscriminatorKind::parse(
                            args.get(idx + 1).ok_or("--disc needs cfd|leading-edge")?,
                        )?;
                        idx += 2;
                    }
                    "--threshold-mv" => {
                        cfg.threshold_mv = args
                            .get(idx + 1)
                            .ok_or("--threshold-mv needs value")?
                            .parse()
                            .map_err(|_| "bad --threshold-mv")?;
                        idx += 2;
                    }
                    "--events" => {
                        cfg.events = args
                            .get(idx + 1)
                            .ok_or("--events needs value")?
                            .parse()
                            .map_err(|_| "bad --events")?;
                        idx += 2;
                    }
                    other => return Err(format!("Unknown coinc flag '{other}'").into()),
                }
            }
            let rep = run_coincidence_sim(&catalog, &cfg)?;
            let out_dir = cwd.join("cache").join("_coinc");
            fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
            let mut csv = String::from("dt_ns,counts,fit\n");
            for k in 0..rep.tof_bin_centers_ns.len() {
                csv.push_str(&format!(
                    "{:.4},{},{:.4}\n",
                    rep.tof_bin_centers_ns[k], rep.tof_counts[k], rep.tof_fit_curve[k]
                ));
            }
            let csv_path = out_dir.join(format!("tof_{}.csv", rep.mode.label()));
            fs::write(&csv_path, csv).map_err(|e| e.to_string())?;
            println!(
                "=== DetForge Studio · Coincidence & TOF ({} · {:?}) ===",
                rep.mode.label(),
                rep.discriminator
            );
            println!(
                "  Detectors       : {} + {} (sep = {:.1} mm, gate = +/-{:.1} ns)",
                rep.scintillator_id, rep.sensor_id, cfg.separation_mm, cfg.coincidence_window_ns
            );
            println!(
                "  Primaries/Accept: {} primaries | Geometric Pairs = {} ({:.2}%)",
                rep.total_primaries, rep.geometric_pairs, rep.geometric_acceptance_pct
            );
            println!("  Channel Triggers: Ch1 = {} | Ch2 = {} | True Coinc = {} ({:.2}%) | Accidental = {}", rep.ch1_triggers, rep.ch2_triggers, rep.true_coincidences, rep.coincidence_efficiency_pct, rep.accidental_coincidences);
            println!("  Random Rate     : {:.4} Hz (2*tau*R1*R2) | Mean Pulse: Ch1={:.1} mV, Ch2={:.1} mV", rep.analytic_random_rate_hz, rep.mean_ch1_mv, rep.mean_ch2_mv);
            if let Some(fit) = &rep.tof_fit {
                println!("  TOF Fit         : dt_mean = {:.3} ns (expected {:.3} ns) | FWHM = {:.1} ps ({:.3} ns) | LOR dZ = {:.1} mm | R^2 = {:.4}", fit.mean_dt_ns, rep.expected_dt_ns, fit.fwhm_ps, fit.fwhm_ns, fit.lor_spatial_fwhm_mm, fit.r_squared);
            }
            let vcd = generate_coinc_vcd(&CoincVcdRequest {
                mode: rep.mode.label().to_string(),
                threshold_mv: cfg.threshold_mv,
                pulse_width_ns: 15.0,
                scatter_sample: rep.scatter_sample.clone(),
            });
            let vcd_path = out_dir.join(&vcd.filename);
            fs::write(&vcd_path, &vcd.vcd_content).map_err(|e| e.to_string())?;
            println!("  TOF CSV         : {}", csv_path.display());
            println!(
                "  Logic VCD       : {} ({} events for GTKWave/STM32)",
                vcd_path.display(),
                vcd.event_count
            );
            for adv in &rep.advisories {
                println!("  [Advisory] {adv}");
            }
        }
        "version" | "--version" | "-V" | "about" => {
            println!(
                "{} — Multiphysics Radiation & Particle Detector Workbench",
                df_core::version::version_line()
            );
            println!("Author: {STUDIO_AUTHOR} | License: AGPL-3.0-or-later");
        }
        "assembly" => {
            let path = args
                .get(1)
                .ok_or("assembly requires <project.dfproj.json>")?;
            let mut json = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--lod" => {
                        // Accepted for CLI parity; assembly export ignores LOD.
                        let _lod =
                            FidelityLevel::parse(args.get(i + 1).ok_or("--lod requires a value")?)?;
                        i += 2;
                    }
                    "--json" => {
                        json = true;
                        i += 1;
                    }
                    other => return Err(bad(format!("Unknown assembly flag '{other}'")).into()),
                }
            }
            let proj = load_project(path, &[])?;
            validated(&catalog, &proj)?;

            // Create a simple assembly from the project
            let assembly = df_cad::assembly_from_project(&proj)?;

            // Generate G4 geometry
            let g4_content = df_cad::generate_g4_geometry(&assembly)?;

            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "assembly": assembly,
                        "g4_geometry": g4_content
                    }))
                    .unwrap()
                );
            } else {
                println!("=== Assembly Generated ===");
                println!("Assembly ID: {}", assembly.id);
                println!("Assembly Name: {}", assembly.name);
                println!("Materials: {}", assembly.materials.len());
                println!("Components: {}", assembly.components.len());
                println!();
                println!("=== G4 Geometry ===");
                println!("{}", g4_content);
            }
        }
        "chain-sim" => {
            let mut cfg = ChainConfig::default();
            let mut idx = 1;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--sensor" => {
                        cfg.sensor_model = args.get(idx + 1).ok_or("--sensor needs value")?.clone();
                        idx += 2;
                    }
                    "--engine" => {
                        cfg.engine = args.get(idx + 1).ok_or("--engine needs value")?.clone();
                        idx += 2;
                    }
                    "--q1-pc" => {
                        cfg.charge_ch1_pc = args
                            .get(idx + 1)
                            .ok_or("--q1-pc needs value")?
                            .parse()
                            .map_err(|_| "bad --q1-pc")?;
                        idx += 2;
                    }
                    "--q2-pc" => {
                        cfg.charge_ch2_pc = args
                            .get(idx + 1)
                            .ok_or("--q2-pc needs value")?
                            .parse()
                            .map_err(|_| "bad --q2-pc")?;
                        idx += 2;
                    }
                    "--dt-ns" => {
                        cfg.delta_t_ns = args
                            .get(idx + 1)
                            .ok_or("--dt-ns needs value")?
                            .parse()
                            .map_err(|_| "bad --dt-ns")?;
                        idx += 2;
                    }
                    "--rf" => {
                        cfg.rf_ohm = args
                            .get(idx + 1)
                            .ok_or("--rf needs value")?
                            .parse()
                            .map_err(|_| "bad --rf")?;
                        idx += 2;
                    }
                    "--vth-mv" => {
                        cfg.threshold_mv = args
                            .get(idx + 1)
                            .ok_or("--vth-mv needs value")?
                            .parse()
                            .map_err(|_| "bad --vth-mv")?;
                        idx += 2;
                    }
                    "--no-timewalk" => {
                        cfg.run_timewalk = false;
                        idx += 1;
                    }
                    other => return Err(format!("Unknown chain-sim flag '{other}'").into()),
                }
            }
            let rep = run_spice_chain(&cwd, &cfg)?;
            println!(
                "=== DetForge Studio · Multi-Stage SPICE Chain ({}) ===",
                rep.engine_used
            );
            println!("  Sensor Stage    : {}", rep.sensor_model_used);
            println!("  Comparator      : {}", rep.comparator_model_used);
            println!("  Coincidence AND : {}", rep.and_gate_model_used);
            println!("  Ch1 Preamp/Comp : Peak = {:.1} mV | t_pd = {:.2} ns | ToT = {:.2} ns | dV/dt = {:.1} mV/ns | Jitter = {:.1} ps", rep.ch1.peak_mv, rep.ch1.prop_delay_ns.unwrap_or(0.0), rep.ch1.tot_ns, rep.ch1.slew_mv_per_ns, rep.ch1.elec_jitter_ps);
            println!("  Ch2 Preamp/Comp : Peak = {:.1} mV | t_pd = {:.2} ns | ToT = {:.2} ns | dV/dt = {:.1} mV/ns | Jitter = {:.1} ps", rep.ch2.peak_mv, rep.ch2.prop_delay_ns.unwrap_or(0.0), rep.ch2.tot_ns, rep.ch2.slew_mv_per_ns, rep.ch2.elec_jitter_ps);
            println!("  Hardware AND    : Fired = {} | Meas dt = {:.3} ns | AND Width = {:.2} ns | AND t_pd = {:.2} ns", rep.coinc_fired, rep.measured_dt_ns.unwrap_or(0.0), rep.coinc_width_ns, rep.and_prop_delay_ns.unwrap_or(0.0));
            if let Some(tw) = rep.timewalk_span_ps {
                println!(
                    "  Hardware Walk   : {:.1} ps span across 0.4x..2.5x charge ({} points)",
                    tw,
                    rep.timewalk_points.len()
                );
                for pt in &rep.timewalk_points {
                    println!("    {:.2}x ({:6.1} pC) -> Peak {:6.1} mV | Walk {:+7.1} ps | ToT {:5.2} ns | dV/dt {:6.1} mV/ns | sigma_t {:5.1} ps", pt.scale, pt.charge_pc, pt.peak_mv, pt.walk_ps.unwrap_or(0.0), pt.tot_ns, pt.slew_mv_per_ns, pt.elec_jitter_ps);
                }
            }
        }
        "engines" => {
            let suite = discover_engine_suite(&cwd);
            println!(
                "=== DetForge Studio v{} (Made by {}) · External Engine Capability Matrix ===",
                suite.studio_version, suite.made_by
            );
            for e in &suite.engines {
                let st = if e.available {
                    "READY"
                } else if e.optional {
                    "OPT  "
                } else {
                    "OFF  "
                };
                println!(
                    "  [{}] {:32} | {:18} | {}",
                    st,
                    e.name,
                    e.version,
                    e.capabilities.join(", ")
                );
            }
        }
        "semi-mca" => {
            let field_path = args
                .get(1)
                .cloned()
                .unwrap_or_else(|| "examples/fields/si_pin_300um_comsol.txt".to_string());
            let mut req = SemiMcaRequest {
                field_path,
                material: "si".to_string(),
                energy_kev: 59.5,
                events: 6000,
                tau_e_us: None,
                tau_h_us: None,
                enc_electrons: 120.0,
                bins: 64,
                expected_thickness_um: None,
                allow_mismatch: false,
            };
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--material" => {
                        req.material = args.get(i + 1).ok_or("--material needs value")?.clone();
                        i += 2;
                    }
                    "--energy-kev" => {
                        req.energy_kev = args
                            .get(i + 1)
                            .ok_or("--energy-kev needs value")?
                            .parse()
                            .map_err(|_| "bad --energy-kev")?;
                        i += 2;
                    }
                    "--events" => {
                        req.events = args
                            .get(i + 1)
                            .ok_or("--events needs value")?
                            .parse()
                            .map_err(|_| "bad --events")?;
                        i += 2;
                    }
                    "--allow-mismatch" => {
                        req.allow_mismatch = true;
                        i += 1;
                    }
                    other => return Err(format!("Unknown semi-mca flag '{other}'").into()),
                }
            }
            let rep = run_semiconductor_3d_mca(&cwd, &req)?;
            println!("=== DetForge Studio · COMSOL 3D Semiconductor MCA ===");
            println!("  {}", rep.summary);
        }
        "comsol-run" => {
            let mph = args
                .get(1)
                .ok_or("Usage: df-studio comsol-run <model.mph> [--np 8]")?
                .clone();
            let rep = run_comsol_batch(
                &cwd,
                &ComsolBatchRequest {
                    mph_path: mph,
                    study_tag: None,
                    threads: Some(8),
                },
            )?;
            println!(
                "=== COMSOL 6.1 Batch ({:.1} ms, success={}) ===",
                rep.elapsed_ms, rep.success
            );
            println!("  Output .mph : {}", rep.output_mph);
            println!("{}", rep.log_tail);
        }
        "root-inspect" => {
            let rp = args.get(1).cloned();
            let rep = run_root_inspect(&cwd, &RootInspectRequest { root_path: rp })?;
            println!("=== DetForge Studio · CERN ROOT Native Inspector ===");
            println!("  File     : {}", rep.root_file);
            println!("  Summary  : {}", rep.summary);
            println!("  Plot PNG : {}", rep.png_rel_path);
        }
        "calib-datasets" => {
            println!("=== DetForge Studio · Calibration & Holdout Datasets ===");
            for d in catalog_datasets(&cwd.join("calibration").join("datasets"))? {
                println!(
                    "  #{:02} [{:11}] {:50} | {}",
                    d.id, d.role, d.name, d.doi_or_url
                );
            }
        }
        "calib-fit" => {
            let mode = args
                .get(1)
                .cloned()
                .unwrap_or_else(|| "sipm-saturation".to_string());
            let file_opt = args.get(2).map(String::as_str);
            let points = load_points_from_file_or_inline(&cwd, file_opt)?;
            let rep = fit_calibration_model(&CalibFitRequest {
                mode,
                dataset_ref: file_opt.map(String::from),
                points,
                extra_param: None,
            })?;
            println!("=== DetForge Studio · Calibration Fit ===");
            println!("  {}", rep.summary);
            println!("  Citation : {}", rep.citation);
        }
        "calib-holdout" => {
            let set_name = args
                .get(1)
                .cloned()
                .unwrap_or_else(|| "hamburg-sipm".to_string());
            let p1: f64 = args
                .get(2)
                .ok_or("Usage: df-studio calib-holdout <set> <p1> <p2> <file>")?
                .parse()
                .map_err(|_| "bad p1")?;
            let p2: f64 = args.get(3).ok_or("bad p2")?.parse().map_err(|_| "bad p2")?;
            let file_s = args.get(4).ok_or("missing holdout file")?;
            let holdout_points = load_points_from_file_or_inline(&cwd, Some(file_s))?;
            let rep = evaluate_holdout(&HoldoutCheckRequest {
                holdout_set: set_name,
                calibrated_p1: p1,
                calibrated_p2: p2,
                extra_param: None,
                holdout_points,
                fit_mode: None,
            })?;
            println!("=== DetForge Studio · Holdout Validation ===");
            println!("  {}", rep.summary);
            println!("  Source   : {}", rep.holdout_citation);
        }
        "catalog" => {
            println!("=== DetForge Studio Vendor Component Catalog ===");
            for comp in catalog.list() {
                let m = &comp.manifest;
                let subckts: Vec<String> = comp
                    .spice_subcircuits
                    .iter()
                    .map(|s| format!("{}({})", s.name, s.pins.join(",")))
                    .collect();
                println!(
                    "  [{:?}] {} | {} {} | curves={} | spice={}",
                    m.category,
                    m.id,
                    m.vendor,
                    m.part_number,
                    comp.curves.len(),
                    if subckts.is_empty() {
                        "-".to_string()
                    } else {
                        subckts.join("; ")
                    }
                );
            }
        }
        "spice-check" => {
            let opts = parse_flags(&args[1..])?;
            let available = list_available_spice_engines();
            println!("=== DetForge Studio SPICE Backend Check ===");
            if available.is_empty() {
                println!(
                    "  No SPICE engine found (install ngspice in WSL2 or LTspice on Windows)."
                );
                return Ok(());
            }
            for eng in &available {
                println!("  [FOUND] {:?} ({})", eng, eng.label());
            }
            let engine = detect_spice_engine(opts.spice.as_deref())
                .ok_or("Preferred SPICE engine not found")?;
            let circuit = catalog.get("circuit.tia_fast_ideal")?;
            let pwl = generate_pwl_pulse(100.0e-12, 1.5e-9, 50.0e-9);
            let check_dir = cwd.join("cache").join("_spice_check");
            let sim_params = SpiceSimParams {
                feedback_r_ohm: 1000.0,
                bandwidth_mhz: 150.0,
                temperature_k: 300.0,
                rail_v: 3.3,
                anchor_count: 5,
                seed: 2026,
            };
            let (wf, deck_path) = run_single_spice_pulse(
                &engine,
                &check_dir,
                "verify_tia",
                circuit,
                &pwl,
                &sim_params,
            )?;
            println!(
                "  [OK] Engine '{}' solved 100 pC pulse -> {} points | V_peak = {:.2} mV | PWL charge err = {:.4}%",
                engine.label(),
                wf.t_ns.len(),
                wf.peak_voltage_mv,
                pwl.relative_charge_error * 100.0
            );
            println!("       Deck: {}", deck_path.display());
        }
        "import-spice" => {
            import_spice_component(&cwd, &args[1..])?;
        }
        "validate" => {
            let path = args
                .get(1)
                .ok_or_else(|| bad("validate requires <project.dfproj.json> [--set KEY=EXPR]"))?;
            let opts = parse_flags(&args[2..]).map_err(bad)?;
            let proj = load_project(path, &opts.overrides)?;
            let params = validated(&catalog, &proj)?;
            println!(
                "VALID: '{}' ({} resolved parameters)",
                proj.name,
                params.len()
            );
            for (k, v) in params {
                println!("  {k} = {v}");
            }
        }
        "fem" => {
            let path = args
                .get(1)
                .ok_or_else(|| bad("fem requires <project.dfproj.json>"))?;
            let mut rest: Vec<String> = args[2..].to_vec();
            let json_out = take_switch(&mut rest, "--json");
            let mut out_file: Option<String> = None;
            if let Some(i) = rest.iter().position(|a| a == "-o" || a == "--output") {
                out_file = Some(
                    rest.get(i + 1)
                        .ok_or_else(|| bad("-o needs a file"))?
                        .clone(),
                );
                rest.drain(i..=i + 1);
            }
            let opts = parse_flags(&rest).map_err(bad)?;
            let proj = load_project(path, &opts.overrides)?;
            if proj.physics.is_none() {
                return Err(DfError::invalid("physics", "the project has no physics block").into());
            }
            let (records, report) = orch.run_fem(&proj, &mut ())?;
            if let Some(f) = &out_file {
                let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
                fs::write(f, text).map_err(|e| format!("cannot write {f}: {e}"))?;
            }
            if json_out {
                print_json(&report)?;
            } else {
                for r in &records {
                    println!("{:<22} {:?} {:.0} ms", r.stage, r.status, r.elapsed_ms);
                }
                if let Some(h) = &report.heat {
                    println!(
                        "heat: {} nodes, {} tets, power {:.4} W",
                        h.mesh.nodes, h.mesh.tets, h.total_power_w
                    );
                    for (tag, st) in &h.region_temperature_k {
                        println!(
                            "  region {tag}: T min {:.3} K, mean {:.3} K, max {:.3} K",
                            st.min, st.mean, st.max
                        );
                    }
                    if let Some(t) = h.sensor_temperature_k {
                        println!("  sensor temperature {t:.3} K");
                    }
                }
                if let Some(s) = &report.structural {
                    println!(
                        "structural: max |u| {:.4} um, max von Mises {:.3} MPa{}",
                        s.max_displacement_um,
                        s.max_von_mises_mpa,
                        if s.thermal_coupling {
                            " (thermal strain from heat)"
                        } else {
                            ""
                        }
                    );
                }
                if let Some(e) = &report.electrostatics {
                    println!(
                        "electrostatics: V {:.2} .. {:.2} V, max |E| {:.4e} V/m, readout electrode {}",
                        e.field.potential_range_v[0],
                        e.field.potential_range_v[1],
                        e.field.max_field_v_per_m,
                        e.field.readout
                    );
                    if let Some(p) = &e.ramo {
                        println!(
                            "  Ramo pulse: {:.3} fC, electrons {:.2} ns, holes {:.2} ns",
                            p.integrated_charge_fc, p.electron_collection_ns, p.hole_collection_ns
                        );
                    }
                }
            }
        }
        "plan" => {
            let path = args
                .get(1)
                .ok_or_else(|| bad("plan requires <project.dfproj.json>"))?;
            let mut rest: Vec<String> = args[2..].to_vec();
            let json_out = take_switch(&mut rest, "--json");
            let mut out_file: Option<String> = None;
            if let Some(i) = rest.iter().position(|a| a == "-o" || a == "--output") {
                out_file = Some(
                    rest.get(i + 1)
                        .ok_or_else(|| bad("-o needs a file"))?
                        .clone(),
                );
                rest.drain(i..=i + 1);
            }
            let opts = parse_flags(&rest).map_err(bad)?;
            let proj = load_project(path, &opts.overrides)?;
            validated(&catalog, &proj)?;
            let run_opts = RunOptions {
                lod_override: opts.lod,
                spice_preference: opts.spice,
            };
            let report = orch.plan(&proj, &catalog, &run_opts)?;
            if let Some(f) = &out_file {
                let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
                fs::write(f, text).map_err(|e| format!("cannot write {f}: {e}"))?;
            }
            if json_out {
                print_json(&report)?;
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            }
        }
        "run" => {
            let path = args
                .get(1)
                .ok_or_else(|| bad("run requires <project.dfproj.json>"))?;
            let mut rest: Vec<String> = args[2..].to_vec();
            let json_out = take_switch(&mut rest, "--json");
            let mut out_file: Option<String> = None;
            if let Some(i) = rest.iter().position(|a| a == "-o" || a == "--output") {
                out_file = Some(
                    rest.get(i + 1)
                        .ok_or_else(|| bad("-o needs a file"))?
                        .clone(),
                );
                rest.drain(i..=i + 1);
            }
            let opts = parse_flags(&rest).map_err(bad)?;
            let proj = load_project(path, &opts.overrides)?;
            validated(&catalog, &proj)?;
            let run_opts = RunOptions {
                lod_override: opts.lod,
                spice_preference: opts.spice,
            };
            let (report, data) = orch
                .run_detailed(&proj, &catalog, &run_opts, &mut ())
                .map_err(|e| DfError::new(ErrorKind::Engine, e))?;
            if archive {
                let input = df_analysis::StudyRunInput {
                    project: &proj,
                    opts: &run_opts,
                    report: &report,
                    data: &data,
                    label: "cli",
                };
                let m = df_analysis::archive_study(&archive_cfg, &input)?;
                println!("Run archive: runs/{}", m.run_id);
            }
            if json_out {
                if let Some(f) = &out_file {
                    let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
                    fs::write(f, text).map_err(|e| format!("cannot write {f}: {e}"))?;
                } else {
                    print_json(&report)?;
                }
            } else {
                println!(
                    "=== DetForge Studio · Run: {} ({:?} · {} -> {}) ===",
                    report.project_name,
                    report.resolved_lod,
                    report.transport_backend,
                    report.electronics_backend
                );
                for st in &report.stages {
                    let tag = match st.status {
                        StageStatus::CacheHit => "CACHE HIT",
                        StageStatus::Computed => "COMPUTED ",
                    };
                    println!(
                        "  [{tag}] {:<14} key={}  ({:.2} ms)",
                        st.stage, st.cache_key, st.elapsed_ms
                    );
                }
                if let Some(ph) = &report.physics {
                    println!("\nFEM:");
                    if let Some(h) = &ph.heat {
                        let hottest = h
                            .region_temperature_k
                            .values()
                            .map(|s| s.max)
                            .fold(f64::MIN, f64::max);
                        print!(
                            "  Heat            : {:.3} W, hottest {hottest:.2} K",
                            h.total_power_w
                        );
                        match h.sensor_temperature_k {
                            Some(t) => println!(", sensor {t:.2} K (sets the sensor temperature)"),
                            None => println!(),
                        }
                    }
                    if let Some(s) = &ph.structural {
                        println!(
                            "  Structural      : max |u| {:.3} um, max von Mises {:.2} MPa",
                            s.max_displacement_um, s.max_von_mises_mpa
                        );
                    }
                    if let Some(e) = &ph.electrostatics {
                        println!(
                            "  Electrostatics  : max |E| {:.3e} V/m",
                            e.field.max_field_v_per_m
                        );
                    }
                }
                let a = &report.analysis;
                println!(
                    "\nPhysics Summary:\n  Interaction Eff : {:.1}%\n  Effective PDE/QE: {:.1}% (spectral overlap)\n  Mean Charge     : {:.2} pC\n  Baseline Noise  : {:.3} mV RMS",
                    a.detected_fraction_pct,
                    a.effective_qe_or_pde * 100.0,
                    a.mean_charge_pc,
                    a.baseline_noise_rms_mv
                );
                let clip_note = if a.clipped_fraction_pct > 1.0 {
                    "  <-- WARNING: output rail saturated, resolution/linearity unreliable"
                } else {
                    ""
                };
                println!(
                    "  Clipped Peaks   : {:.1}%{}",
                    a.clipped_fraction_pct, clip_note
                );
                if let Some(fit) = &a.mca.fit {
                    println!(
                        "  MCA Photopeak   : {:.2} +/- {:.2} mV | FWHM = {:.2} mV | R = {:.2}% | R^2 = {:.4}",
                        fit.mean_mv, fit.mean_std_err_mv, fit.fwhm_mv, fit.resolution_pct, fit.r_squared
                    );
                }
                if let Some(t) = &report.timing {
                    println!(
                        "  Timing          : {} events ({}), {:.0} pe mean, LE threshold {:.2} mV, CFD {:.0}%",
                        t.events,
                        t.selection,
                        t.mean_pe,
                        t.le_threshold_mv,
                        t.cfd_fraction * 100.0
                    );
                    for (name, sp) in [("LE", &t.leading_edge), ("CFD", &t.cfd)] {
                        if let Some(sp) = sp {
                            println!(
                                "    {name:<4}: sigma {:.1} ps | FWHM {:.1} ps | CTR (2 det.) {:.1} ps FWHM",
                                sp.sigma_ps, sp.fwhm_ps, sp.ctr_fwhm_ps
                            );
                        }
                    }
                }
                if let Some(g4) = &report.g4_summary {
                    println!(
                        "\nGeant4 + ROOT Output:\n  ROOT File       : {}\n  3D Tracks JSON  : {}",
                        g4.root_file_path, g4.tracks_json_path
                    );
                    if let Some(opt) = &g4.optical_summary {
                        println!("  Optical Photons : {} detected / {} created -> Measured LCE = {:.1}% (t_mean = {:.2} ns)", opt.total_detected, opt.total_created, opt.measured_lce * 100.0, opt.mean_arrival_ns);
                    }
                }
                if let Some(sp) = &report.spice_summary {
                    println!(
                        "\nSPICE Co-Simulation:\n  Engine          : {} ({} calibration pulses)\n  PWL Charge Err  : {:.4}%\n  Rail-Clipped Ev : {}\n  Sample Deck     : {}\n  Sample Waveform : {}",
                        sp.engine_used,
                        sp.anchors_simulated,
                        sp.max_pwl_charge_err_pct,
                        sp.rail_clipped_events,
                        sp.deck_path,
                        sp.waveform_csv_path
                    );
                }
                for adv in &report.advisories {
                    println!("  [Advisory] {adv}");
                }
            }
        }
        other => {
            return Err(bad(format!("Unknown subcommand '{other}'")).into());
        }
    }
    Ok(())
}

const STUDIO_AUTHOR: &str = "Burhan Karaduman";

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let fmt = match take_error_format(&mut args) {
        Ok(f) => f,
        Err(e) => {
            report_failure(&e.into(), ErrorFormat::Text);
            process::exit(2);
        }
    };
    if let Err(f) = run_cli(args) {
        report_failure(&f, fmt);
        let usage_error =
            f.0.iter()
                .any(|e| matches!(e.kind, ErrorKind::BadRequest | ErrorKind::Invalid));
        process::exit(if usage_error { 2 } else { 1 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_format_flag_is_removed_from_anywhere() {
        let mut a: Vec<String> = ["run", "--error-format", "json", "x.json"]
            .map(String::from)
            .to_vec();
        assert_eq!(take_error_format(&mut a).unwrap(), ErrorFormat::Json);
        assert_eq!(a, vec!["run", "x.json"]);
        let mut b = vec!["run".to_string(), "--error-format".to_string()];
        assert_eq!(
            take_error_format(&mut b).unwrap_err().kind,
            ErrorKind::BadRequest
        );
    }

    #[test]
    fn duration_and_size_parsing() {
        assert_eq!(parse_duration_s("90s").unwrap(), 90);
        assert_eq!(parse_duration_s("1.5h").unwrap(), 5400);
        assert_eq!(parse_duration_s("7").unwrap(), 7 * 86_400);
        assert!(parse_duration_s("-1d").is_err() && parse_duration_s("soon").is_err());
        assert_eq!(parse_size_bytes("2GB").unwrap(), 2 << 30);
        assert_eq!(parse_size_bytes("512kb").unwrap(), 512 << 10);
        assert_eq!(parse_size_bytes("100").unwrap(), 100 << 20);
        assert!(parse_size_bytes("lots").is_err());
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(3 << 20), "3.0 MB");
    }

    #[test]
    fn unknown_override_is_an_invalid_field_error() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let p = root.join("examples/lyso_sipm_tia.dfproj.json");
        let e = load_project(p.to_str().unwrap(), &[("Nope".into(), "1".into())]).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        assert_eq!(e.path.as_deref(), Some("parameters.Nope"));
        let e = load_project("does/not/exist.json", &[]).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
    }

    #[test]
    fn perf_cli_args_parser_handles_flags_and_rejects_bad_input() {
        let root = PathBuf::from(".");
        let args: Vec<String> = [
            "--root",
            "custom_root",
            "--iters",
            "3",
            "--warmup",
            "0",
            "--only",
            "project_open,mca",
            "--json",
            "--out",
            "perf.json",
        ]
        .map(String::from)
        .to_vec();
        let parsed = parse_perf_args(root.clone(), &args).unwrap();
        assert!(!parsed.show_help);
        assert_eq!(parsed.cfg.root, PathBuf::from("custom_root"));
        assert_eq!(parsed.cfg.iterations, 3);
        assert_eq!(parsed.cfg.warmup, 0);
        assert_eq!(
            parsed.cfg.only,
            Some(vec!["project_open".to_string(), "mca".to_string()])
        );
        assert!(parsed.as_json);
        assert_eq!(parsed.out_path, Some(PathBuf::from("perf.json")));

        let help = parse_perf_args(root.clone(), &["--help".to_string()]).unwrap();
        assert!(help.show_help);

        let bad_iters =
            parse_perf_args(root.clone(), &["--iters".to_string(), "0".to_string()]).unwrap_err();
        assert_eq!(bad_iters.kind, ErrorKind::BadRequest);

        let bad_flag = parse_perf_args(root, &["--nope".to_string()]).unwrap_err();
        assert_eq!(bad_flag.kind, ErrorKind::BadRequest);
    }
}
