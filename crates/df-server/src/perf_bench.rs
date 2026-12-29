//! Dependency-free micro-benchmark harness for DetForge Studio's 6 core user workflows:
//!
//! 1. `project_open`  — load, parse, validate and plan shipped example projects
//! 2. `study_run`     — cold-cache LOD-0 study simulation + workbench payload serialization
//! 3. `mca`           — archived-run photopeak refit (`df-analysis`) + gamma MCA analysis (`POST /api/spectro`)
//! 4. `optics`        — LOD-1.5 optical transport (`POST /api/optics` + 5-finish `POST /api/optics/compare`)
//! 5. `fem`           — 3D P1 tetrahedral FEM electrostatics + Ramo (`examples/fem_czt_pixelated.dfproj.json`)
//!    and planar-vs-pixelated CZT FEM+MC comparison (`POST /api/fem-compare-czt`)
//! 6. `report_export` — run archive write + split Markdown/PNG report + run ZIP export
//!
//! All temporary caches and archives live under `std::env::temp_dir()` and are removed on drop,
//! so running benchmarks never mutates the repository working tree.

use df_analysis::{ArchiveLimits, StudyRunInput};
use df_core::sha256_bytes;
use df_orchestrator::{HardwareSummary, Orchestrator, RunOptions};
use df_schema::{FidelityLevel, ProjectFile};
use serde::Serialize;
use serde_json::json;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Canonical identifiers of the 6 measured workflows.
pub const ALL_OPS: [&str; 6] = [
    "project_open",
    "study_run",
    "mca",
    "optics",
    "fem",
    "report_export",
];

const OPEN_EXAMPLES: [&str; 4] = [
    "examples/lyso_sipm_tia.dfproj.json",
    "examples/nai_tl_cs137.dfproj.json",
    "examples/labr3_sipm_cs137.dfproj.json",
    "examples/bgo_n2014_cs137.dfproj.json",
];

const STUDY_EXAMPLE: &str = "examples/lyso_sipm_tia.dfproj.json";
const FEM_EXAMPLE: &str = "examples/fem_czt_pixelated.dfproj.json";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Optional per-iteration allocator probe supplied by the `df-studio perf` CLI subcommand.
#[derive(Clone, Copy)]
pub struct AllocProbe {
    pub reset: fn(),
    /// Returns `(peak_live_bytes, total_alloc_bytes, alloc_count)` since the last `reset`.
    pub sample: fn() -> (u64, u64, u64),
}

/// Configuration for [`run_suite`].
#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub root: PathBuf,
    pub iterations: usize,
    pub warmup: usize,
    /// Optional subset of [`ALL_OPS`] to run; `None` runs all 6.
    pub only: Option<Vec<String>>,
    /// Overrides `source.events` of the study example when set (`None` keeps the example file value).
    pub study_events_override: Option<usize>,
    /// Photon count for optics runs.
    pub optics_photons: u64,
    /// Overrides `physics.mesh.cells` of the FEM example when set (`None` keeps the example file value).
    pub fem_cells_override: Option<[usize; 3]>,
    /// Mesh cells per axis for the planar-vs-pixelated CZT comparison.
    pub fem_compare_cells: usize,
    /// Event count for the planar-vs-pixelated CZT comparison.
    pub fem_compare_events: usize,
}

impl BenchConfig {
    pub fn default_for(root: PathBuf) -> Self {
        Self {
            root,
            iterations: 5,
            warmup: 1,
            only: None,
            study_events_override: None,
            optics_photons: 2_000,
            fem_cells_override: None,
            fem_compare_cells: 10,
            fem_compare_events: 4_000,
        }
    }
}

/// Aggregated timing, memory and determinism summary for one operation.
#[derive(Debug, Clone, Serialize)]
pub struct OpReport {
    pub id: String,
    pub label: String,
    pub example: String,
    pub iterations: usize,
    pub min_ms: f64,
    pub median_ms: f64,
    pub worst_ms: f64,
    pub samples_ms: Vec<f64>,
    pub median_peak_live_bytes: Option<u64>,
    pub worst_peak_live_bytes: Option<u64>,
    pub median_total_alloc_bytes: Option<u64>,
    pub worst_total_alloc_bytes: Option<u64>,
    pub median_alloc_count: Option<u64>,
    pub process_rss_bytes: Option<u64>,
    pub process_hwm_bytes: Option<u64>,
    /// Deterministic SHA-256 prefix (16 hex chars) of numerical outputs for bit-identity checks.
    pub checksum: String,
}

/// Complete report emitted by [`run_suite`].
#[derive(Debug, Clone, Serialize)]
pub struct PerfReport {
    pub detforge_version: String,
    pub os: String,
    pub arch: String,
    pub iterations: usize,
    pub warmup: usize,
    pub allocator_tracking: bool,
    pub operations: Vec<OpReport>,
    /// Operation ids sorted from slowest to fastest by `median_ms`.
    pub slowest_first: Vec<String>,
}

/// RAII temporary workspace removed on drop so benchmarks leave no files behind.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Result<Self, String> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("df_perf_{tag}_{}_{}", std::process::id(), seq));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)
            .map_err(|e| format!("cannot create temp dir '{}': {e}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Reads process `(VmRSS, VmHWM)` in bytes from `/proc/self/status` on Linux; `(None, None)` elsewhere.
pub fn read_process_memory_bytes() -> (Option<u64>, Option<u64>) {
    #[cfg(target_os = "linux")]
    {
        let Ok(text) = fs::read_to_string("/proc/self/status") else {
            return (None, None);
        };
        let parse_kb = |prefix: &str| -> Option<u64> {
            text.lines()
                .find(|l| l.starts_with(prefix))
                .and_then(|l| l[prefix.len()..].split_whitespace().next())
                .and_then(|n| n.parse::<u64>().ok())
                .map(|kb| kb.saturating_mul(1024))
        };
        (parse_kb("VmRSS:"), parse_kb("VmHWM:"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        (None, None)
    }
}

/// Exact median of a non-empty `f64` slice.
pub fn median_f64(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        0.5 * (sorted[mid - 1] + sorted[mid])
    } else {
        sorted[mid]
    }
}

/// Exact median (integer midpoint for even lengths) of a non-empty `u64` slice.
pub fn median_u64(values: &[u64]) -> u64 {
    if values.is_empty() {
        return 0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        sorted[mid - 1].midpoint(sorted[mid])
    } else {
        sorted[mid]
    }
}

fn measure_op<F>(
    id: &str,
    label: &str,
    example: &str,
    warmup: usize,
    iterations: usize,
    probe: Option<AllocProbe>,
    mut f: F,
) -> Result<OpReport, String>
where
    F: FnMut(usize) -> Result<String, String>,
{
    let iters = iterations.max(1);
    for w in 0..warmup {
        let _ = f(w)?;
    }

    let mut samples_ms = Vec::with_capacity(iters);
    let mut peaks = Vec::with_capacity(iters);
    let mut allocs = Vec::with_capacity(iters);
    let mut counts = Vec::with_capacity(iters);
    let mut checksum = String::new();

    for i in 0..iters {
        if let Some(p) = probe {
            (p.reset)();
        }
        let t0 = Instant::now();
        let ck = f(warmup + i)?;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1e3;
        if let Some(p) = probe {
            let (peak, total, cnt) = (p.sample)();
            peaks.push(peak);
            allocs.push(total);
            counts.push(cnt);
        }
        samples_ms.push(elapsed_ms);
        if checksum.is_empty() {
            checksum = ck;
        }
    }

    let min_ms = samples_ms.iter().copied().fold(f64::INFINITY, f64::min);
    let worst_ms = samples_ms.iter().copied().fold(0.0_f64, f64::max);
    let median_ms = median_f64(&samples_ms);
    let (rss, hwm) = read_process_memory_bytes();

    Ok(OpReport {
        id: id.to_string(),
        label: label.to_string(),
        example: example.to_string(),
        iterations: iters,
        min_ms,
        median_ms,
        worst_ms,
        samples_ms,
        median_peak_live_bytes: (!peaks.is_empty()).then(|| median_u64(&peaks)),
        worst_peak_live_bytes: peaks.iter().copied().max(),
        median_total_alloc_bytes: (!allocs.is_empty()).then(|| median_u64(&allocs)),
        worst_total_alloc_bytes: allocs.iter().copied().max(),
        median_alloc_count: (!counts.is_empty()).then(|| median_u64(&counts)),
        process_rss_bytes: rss,
        process_hwm_bytes: hwm,
        checksum,
    })
}

fn short_hash(bytes: &[u8]) -> String {
    sha256_bytes(bytes)[..16].to_string()
}

fn hash_f64_bits(values: &[f64]) -> String {
    let mut buf = Vec::with_capacity(values.len() * 8);
    for &v in values {
        buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    short_hash(&buf)
}

fn load_example_project(root: &Path, rel: &str) -> Result<ProjectFile, String> {
    let raw = fs::read_to_string(root.join(rel))
        .map_err(|e| format!("cannot read example '{rel}': {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid example '{rel}': {e}"))
}

fn bench_project_open(cfg: &BenchConfig, probe: Option<AllocProbe>) -> Result<OpReport, String> {
    let root = &cfg.root;
    let tmp = TempDir::new("open")?;
    let opts = RunOptions {
        lod_override: Some(FidelityLevel::Lod0),
        spice_preference: Some("behavioral".to_string()),
    };
    // Warm catalog cache once before measuring warm project opens.
    let _ = crate::load_catalog_cached(root)?;

    measure_op(
        "project_open",
        "Proje açma (load + validate + plan, 4 örnek)",
        "examples/{lyso_sipm_tia,nai_tl_cs137,labr3_sipm_cs137,bgo_n2014_cs137}.dfproj.json",
        cfg.warmup,
        cfg.iterations,
        probe,
        |_| {
            let cat = crate::load_catalog_cached(root)?;
            let orch = Orchestrator::new(tmp.path().join("cache"), HardwareSummary::default());
            let mut digest_input = Vec::new();
            for rel in OPEN_EXAMPLES {
                let raw = fs::read_to_string(root.join(rel))
                    .map_err(|e| format!("cannot read '{rel}': {e}"))?;
                let proj: ProjectFile =
                    serde_json::from_str(&raw).map_err(|e| format!("invalid '{rel}': {e}"))?;
                let (resolved, issues) = cat.validate_project(&proj);
                if !issues.is_empty() {
                    return Err(format!("validation failed for '{rel}': {issues:?}"));
                }
                let plan = orch.plan(&proj, &cat, &opts)?;
                digest_input.extend_from_slice(plan.project_name.as_bytes());
                for (k, v) in &resolved {
                    digest_input.extend_from_slice(k.as_bytes());
                    digest_input.extend_from_slice(&v.to_bits().to_le_bytes());
                }
                for (k, v) in &plan.stage_keys {
                    digest_input.extend_from_slice(k.as_bytes());
                    digest_input.extend_from_slice(v.as_bytes());
                }
            }
            Ok(short_hash(&digest_input))
        },
    )
}

fn bench_study_run(cfg: &BenchConfig, probe: Option<AllocProbe>) -> Result<OpReport, String> {
    let root = &cfg.root;
    let mut project = load_example_project(root, STUDY_EXAMPLE)?;
    if let Some(ev) = cfg.study_events_override {
        project.source.events = ev;
    }
    let cat = crate::load_catalog_cached(root)?;
    let opts = RunOptions {
        lod_override: Some(FidelityLevel::Lod0),
        spice_preference: Some("behavioral".to_string()),
    };
    let tmp = TempDir::new("study")?;

    measure_op(
        "study_run",
        "Çalışma hesaplama (LOD-0 + behavioral, soğuk önbellek)",
        STUDY_EXAMPLE,
        cfg.warmup,
        cfg.iterations,
        probe,
        |iter| {
            let cache_dir = tmp.path().join(format!("cache_{iter}"));
            let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
            let (report, _data) = orch.run_detailed(&project, &cat, &opts, &mut ())?;
            let fit = report.analysis.mca.fit.as_ref();
            let nums = [
                report.analysis.detected_fraction_pct,
                report.analysis.mean_charge_pc,
                report.analysis.mean_peak_mv,
                fit.map_or(0.0, |f| f.mean_mv),
                fit.map_or(0.0, |f| f.fwhm_mv),
                fit.map_or(0.0, |f| f.resolution_pct),
            ];
            let _payload = crate::run_payload(report)?;
            let _ = fs::remove_dir_all(&cache_dir);
            Ok(hash_f64_bits(&nums))
        },
    )
}

/// Prepares a realistic archived study run in a temp directory for MCA and report-export benchmarks.
fn prepare_archived_study(cfg: &BenchConfig) -> Result<(TempDir, PathBuf, String), String> {
    let tmp = TempDir::new("fixture")?;
    let mut project = load_example_project(&cfg.root, STUDY_EXAMPLE)?;
    if let Some(ev) = cfg.study_events_override {
        project.source.events = ev;
    }
    let cat = crate::load_catalog_cached(&cfg.root)?;
    let opts = RunOptions {
        lod_override: Some(FidelityLevel::Lod0),
        spice_preference: Some("behavioral".to_string()),
    };
    let orch = Orchestrator::new(tmp.path().join("cache"), HardwareSummary::default());
    let (mut report, data) = orch.run_detailed(&project, &cat, &opts, &mut ())?;
    // `stages[].elapsed_ms` is wall-clock time; archived in `report.json`, it changes that file's
    // SHA-256 (listed in the report Markdown) on every fixture build. Zero it in this benchmark
    // fixture only so the `report_export` checksum tracks report content, not timing noise.
    for s in &mut report.stages {
        s.elapsed_ms = 0.0;
    }
    let runs_dir = tmp.path().join("runs");
    fs::create_dir_all(&runs_dir).map_err(|e| format!("cannot create runs dir: {e}"))?;
    let run_id = "bench_study_1".to_string();
    let input = StudyRunInput {
        project: &project,
        opts: &opts,
        report: &report,
        data: &data,
        label: "perf-fixture",
    };
    df_analysis::write_study_run(
        &runs_dir,
        &run_id,
        &input,
        &ArchiveLimits::default(),
        1_765_000_000,
    )?;
    Ok((tmp, runs_dir, run_id))
}

fn bench_mca(
    cfg: &BenchConfig,
    runs_dir: &Path,
    run_id: &str,
    probe: Option<AllocProbe>,
) -> Result<OpReport, String> {
    let run_dir = runs_dir.join(run_id);
    let spectro_body = json!({
        "mode": "analyze",
        "seed": 42,
        "fit_hypermet": true
    })
    .to_string();

    measure_op(
        "mca",
        "MCA (fotopik refit + 2048-kanal Hypermet/Bayes/MDA)",
        STUDY_EXAMPLE,
        cfg.warmup,
        cfg.iterations,
        probe,
        |_| {
            let fit = df_analysis::builtin::photopeak_for_run(&run_dir)?;
            let sp = crate::spectro_api::handle(&spectro_body).map_err(|(_, m)| m)?;
            let mut vals = vec![
                fit.mean_mv,
                fit.mean_err_mv,
                fit.sigma_mv,
                fit.sigma_err_mv,
                fit.fwhm_mv,
                fit.resolution_pct,
                fit.chi2_ndf,
            ];
            if let Some(peaks) = sp["peaks"].as_array() {
                for p in peaks {
                    vals.push(p["energy_kev"].as_f64().unwrap_or(0.0));
                    vals.push(p["area"].as_f64().unwrap_or(0.0));
                    vals.push(p["fwhm_kev"].as_f64().unwrap_or(0.0));
                }
            }
            if let Some(idents) = sp["identifications"].as_array() {
                for id in idents {
                    vals.push(id["posterior"].as_f64().unwrap_or(0.0));
                }
            }
            Ok(hash_f64_bits(&vals))
        },
    )
}

fn bench_optics(cfg: &BenchConfig, probe: Option<AllocProbe>) -> Result<OpReport, String> {
    let single_body = json!({
        "crystal": "lyso",
        "finish": "teflon",
        "photons": cfg.optics_photons,
        "seed": 2026,
        "half_sizes": [1.5, 1.5, 10.0]
    })
    .to_string();
    let compare_body = json!({
        "crystal": "lyso",
        "photons": cfg.optics_photons,
        "seed": 2026,
        "half_sizes": [1.5, 1.5, 10.0]
    })
    .to_string();

    measure_op(
        "optics",
        "Optik (LOD-1.5 tekil + 5 yüzey karşılaştırma)",
        STUDY_EXAMPLE,
        cfg.warmup,
        cfg.iterations,
        probe,
        |_| {
            let s = crate::optics_api::handle_single(&single_body).map_err(|(_, m)| m)?;
            let c = crate::optics_api::handle_compare(&compare_body).map_err(|(_, m)| m)?;
            let mut vals = vec![
                s["lce"].as_f64().unwrap_or(0.0),
                s["mean_arrival_ns"].as_f64().unwrap_or(0.0),
            ];
            if let Some(rows) = c["rows"].as_array() {
                for r in rows {
                    vals.push(r["detected"].as_u64().unwrap_or(0) as f64);
                    vals.push(r["lce"].as_f64().unwrap_or(0.0));
                    vals.push(r["mean_arrival_ns"].as_f64().unwrap_or(0.0));
                }
            }
            Ok(hash_f64_bits(&vals))
        },
    )
}

fn bench_fem(cfg: &BenchConfig, probe: Option<AllocProbe>) -> Result<OpReport, String> {
    let mut project = load_example_project(&cfg.root, FEM_EXAMPLE)?;
    if let (Some(cells), Some(df_schema::physics::MeshConfig::Box { cells: c, .. })) = (
        cfg.fem_cells_override,
        project.physics.as_mut().map(|ph| &mut ph.mesh),
    ) {
        *c = cells;
    }
    let compare_body = serde_json::to_vec(&json!({
        "energy_kev": 661.657,
        "width_mm": 10.0,
        "thickness_mm": 5.0,
        "pixel_mm": 2.0,
        "bias_v": -500.0,
        "events": cfg.fem_compare_events,
        "cells": cfg.fem_compare_cells
    }))
    .map_err(|e| e.to_string())?;
    let tmp = TempDir::new("fem")?;

    measure_op(
        "fem",
        "FEM (3D P1 elektrostatik+Ramo + planar/pikselli CZT karşılaştırma)",
        FEM_EXAMPLE,
        cfg.warmup,
        cfg.iterations,
        probe,
        |iter| {
            let cache_dir = tmp.path().join(format!("cache_{iter}"));
            let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
            let (_, phys) = orch.run_fem(&project, &mut ())?;
            let cmp = crate::handle_fem_compare_czt(&cfg.root, &compare_body)?;
            let es = phys
                .electrostatics
                .as_ref()
                .ok_or("missing electrostatics stage")?;
            let vals = [
                es.field.max_field_v_per_m,
                es.field.potential_range_v[0],
                es.field.potential_range_v[1],
                es.ramo.as_ref().map_or(0.0, |r| r.integrated_charge_fc),
                cmp["planar"]["phi_w_mid"].as_f64().unwrap_or(0.0),
                cmp["planar"]["mean_cce_pct"].as_f64().unwrap_or(0.0),
                cmp["planar"]["fwhm_kev"].as_f64().unwrap_or(0.0),
                cmp["pixelated"]["phi_w_mid"].as_f64().unwrap_or(0.0),
                cmp["pixelated"]["mean_cce_pct"].as_f64().unwrap_or(0.0),
                cmp["pixelated"]["fwhm_kev"].as_f64().unwrap_or(0.0),
            ];
            let _ = fs::remove_dir_all(&cache_dir);
            // `df-fem` builds its boundary faces from a `HashMap` (random iteration order per
            // instance), so FEM sums jitter by a few ulp between identical calls (observed:
            // 2 ulp on `pixelated.mean_cce_pct`). Hash at 10 significant digits so the checksum
            // tracks real numerical changes rather than that pre-existing engine jitter.
            let rounded: Vec<f64> = vals
                .iter()
                .map(|v| format!("{v:.9e}").parse::<f64>().unwrap_or(*v))
                .collect();
            Ok(hash_f64_bits(&rounded))
        },
    )
}

fn bench_report_export(
    cfg: &BenchConfig,
    runs_dir: &Path,
    run_id: &str,
    probe: Option<AllocProbe>,
) -> Result<OpReport, String> {
    let tmp = TempDir::new("export")?;

    measure_op(
        "report_export",
        "Rapor dışa aktarma (MD özeti + PNG + run ZIP)",
        STUDY_EXAMPLE,
        cfg.warmup,
        cfg.iterations,
        probe,
        |iter| {
            let summary = df_analysis::report::run_report_summary(runs_dir, run_id)
                .map_err(|e| e.to_string())?;
            let png = df_analysis::report::run_report_png(runs_dir, run_id)
                .map_err(|e| e.to_string())?
                .ok_or("expected PNG plot for archived study run")?;
            let zip_path = tmp.path().join(format!("run_{iter}.zip"));
            let _ = df_analysis::export::export_run_zip(runs_dir, run_id, &zip_path)?;
            let mut digest_in = Vec::with_capacity(summary.markdown.len() + png.len());
            digest_in.extend_from_slice(summary.markdown.as_bytes());
            digest_in.extend_from_slice(&png);
            let _ = fs::remove_file(&zip_path);
            Ok(short_hash(&digest_in))
        },
    )
}

/// Runs the requested subset (or all 6) of workflows and returns a structured [`PerfReport`].
pub fn run_suite(cfg: &BenchConfig, probe: Option<AllocProbe>) -> Result<PerfReport, String> {
    let selected: Vec<&str> = match &cfg.only {
        Some(list) if !list.is_empty() => {
            let mut out = Vec::new();
            for item in list {
                let s = item.trim();
                let Some(&known) = ALL_OPS.iter().find(|&&op| op == s) else {
                    return Err(format!(
                        "unknown benchmark op '{s}' (valid: {})",
                        ALL_OPS.join(", ")
                    ));
                };
                if !out.contains(&known) {
                    out.push(known);
                }
            }
            out
        }
        _ => ALL_OPS.to_vec(),
    };

    let needs_fixture = selected.contains(&"mca") || selected.contains(&"report_export");
    let fixture = if needs_fixture {
        Some(prepare_archived_study(cfg)?)
    } else {
        None
    };

    let mut operations = Vec::with_capacity(selected.len());
    for op in selected {
        let rep = match op {
            "project_open" => bench_project_open(cfg, probe)?,
            "study_run" => bench_study_run(cfg, probe)?,
            "mca" => {
                let (_, runs_dir, run_id) = fixture.as_ref().expect("fixture prepared");
                bench_mca(cfg, runs_dir, run_id, probe)?
            }
            "optics" => bench_optics(cfg, probe)?,
            "fem" => bench_fem(cfg, probe)?,
            "report_export" => {
                let (_, runs_dir, run_id) = fixture.as_ref().expect("fixture prepared");
                bench_report_export(cfg, runs_dir, run_id, probe)?
            }
            _ => unreachable!("validated above"),
        };
        operations.push(rep);
    }

    let mut ranked: Vec<(&str, f64)> = operations
        .iter()
        .map(|o| (o.id.as_str(), o.median_ms))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let slowest_first = ranked.into_iter().map(|(id, _)| id.to_string()).collect();

    Ok(PerfReport {
        detforge_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        iterations: cfg.iterations.max(1),
        warmup: cfg.warmup,
        allocator_tracking: probe.is_some(),
        operations,
        slowest_first,
    })
}

fn fmt_bytes_opt(v: Option<u64>) -> String {
    let Some(b) = v else {
        return "—".to_string();
    };
    if b >= 1024 * 1024 {
        format!("{:.2} MiB", b as f64 / (1024.0 * 1024.0))
    } else if b >= 1024 {
        format!("{:.1} KiB", b as f64 / 1024.0)
    } else {
        format!("{b} B")
    }
}

/// Formats a [`PerfReport`] as a Markdown table with median/worst latency, memory, and checksum.
pub fn format_markdown_table(report: &PerfReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "| İşlem | Ortanca (ms) | En kötü (ms) | Tepe heap (ortanca) | Toplam tahsis (ortanca) | Süreç HWM | Sağlama |"
    );
    let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---|");
    for op in &report.operations {
        let _ = writeln!(
            out,
            "| `{}` — {} | {:.2} | {:.2} | {} | {} | {} | `{}` |",
            op.id,
            op.label,
            op.median_ms,
            op.worst_ms,
            fmt_bytes_opt(op.median_peak_live_bytes),
            fmt_bytes_opt(op.median_total_alloc_bytes),
            fmt_bytes_opt(op.process_hwm_bytes),
            op.checksum
        );
    }
    if report.slowest_first.len() >= 2 {
        let _ = writeln!(
            out,
            "\nEn yavaş iki işlem (ortanca süreye göre): `{}`, `{}`.",
            report.slowest_first[0], report.slowest_first[1]
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_helpers_handle_odd_and_even_samples() {
        assert_eq!(median_f64(&[9.0, 1.0, 5.0]), 5.0);
        assert_eq!(median_f64(&[10.0, 2.0, 6.0, 4.0]), 5.0);
        assert_eq!(median_u64(&[30, 10, 20]), 20);
        assert_eq!(median_u64(&[10, 20, 30, 40]), 25);
        assert_eq!(median_u64(&[u64::MAX, u64::MAX]), u64::MAX);
    }

    #[test]
    fn all_six_operations_run_on_examples_and_produce_deterministic_checksums() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = BenchConfig {
            root,
            iterations: 2,
            warmup: 0,
            only: None,
            study_events_override: Some(250),
            optics_photons: 200,
            fem_cells_override: Some([6, 6, 6]),
            fem_compare_cells: 8,
            fem_compare_events: 500,
        };
        let r1 = run_suite(&cfg, None).expect("first suite run");
        let r2 = run_suite(&cfg, None).expect("second suite run");
        assert_eq!(r1.operations.len(), 6);
        assert_eq!(r1.slowest_first.len(), 6);
        for (a, b) in r1.operations.iter().zip(&r2.operations) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.iterations, 2);
            assert!(a.min_ms >= 0.0 && a.median_ms >= a.min_ms && a.worst_ms >= a.median_ms);
            assert_eq!(a.checksum.len(), 16);
            assert_eq!(
                a.checksum, b.checksum,
                "operation '{}' must be bit-deterministic across runs",
                a.id
            );
        }
        let md = format_markdown_table(&r1);
        for id in ALL_OPS {
            assert!(md.contains(id), "markdown table missing '{id}':\n{md}");
        }
    }

    #[test]
    fn unknown_operation_filter_is_rejected() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut cfg = BenchConfig::default_for(root);
        cfg.only = Some(vec!["no_such_op".to_string()]);
        assert!(run_suite(&cfg, None).is_err());
    }
}
