//! TM.17a (POST-HOC): authentic Geant4 RealSurface 2.2 DAVIS LUT (`PolishedTeflon` and
//! `RoughTeflon`) independent 3/5/10/20 mm LTE check and depth-slice optical light tables for
//! KS.1, KS.4, and KS.6 geometries (without windows, with nominal 0.20 mm manufacturer-index
//! cover windows, and with 0.10 / 0.40 mm thickness sensitivity).
//!
//! Model library sources (`crates/df-optics/src`) are unchanged. Missing RealSurface 2.2 data
//! produces an explicit error with no silent analytic fallback.
//!
//!   cargo run --release -p df-optics --example tm17_lce
//!   cargo run --release -p df-optics --example tm17_lce -- --only PolishedTeflon
use df_optics::medium::common_media;
use df_optics::realsurface::{
    canonical_realsurface_name, resolve_realsurface_dir, RealSurfaceDavisLut,
};
use df_optics::sim::{
    simulate_extended, ExtendedResult, SensorWindow, SimExtras, SimOptions, SimRequest,
};
use df_optics::surface::SurfaceFinish;
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Common transit-histogram bin [ns] for merging emission-grid runs (matches TM.12 / KS.6 / TM.15).
const BIN_NS: f64 = 0.001;
/// Photons per depth slice across the 3x3 transverse emission grid (TM.17a contract).
const PHOTONS_PER_SLICE: u64 = 100_000;
/// Photons per uniform-emission run for the independent 3/5/10/20 mm LTE check.
const PHOTONS_UNIFORM_LTE: u64 = 200_000;
/// Crystal refractive index for LSO/LYSO (Geant4 RealSurface 2.2 DAVIS calibration).
const N_CRYSTAL: f64 = 1.82;
/// Maximum photon bounce steps per trajectory.
const MAX_STEPS: usize = 100_000;
/// Official Geant4 RealSurface 2.2 archive SHA-256 (`data/RealSurface2.2/PROVENANCE.json`).
const REALSURFACE_SHA256: &str = "9954dee0012f5331267f783690e912e72db5bf52ea9babecd12ea22282176820";
/// TM.12 independent LTE reference table (2x2xL mm^3 LSO + Teflon, n_grease = 1.41).
const LTE_REF_MM: [(f64, f64); 4] = [(3.0, 0.682), (5.0, 0.617), (10.0, 0.497), (20.0, 0.386)];
/// KS.1 measured transfer efficiency references (2x2x3 mm^3, n = 1.582 / 1.42 / 1.0).
const KS1_TRANSFER_REF: [(f64, f64); 3] = [(1.582, 0.73), (1.42, 0.66), (1.0, 0.46)];
/// Nominal (0.20 mm, assumption) and sensitivity (0.10, 0.40 mm) cover-window thicknesses.
const WINDOW_THICKNESSES_MM: [f64; 3] = [0.20, 0.10, 0.40];
/// Transverse emission-grid fractions matching TM.12, KS.6, and TM.15.
const TRANSVERSE_GRID: [f64; 3] = [1.0 / 6.0, 0.5, 5.0 / 6.0];

fn read_json(path: &str) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("failed to read '{path}': {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON in '{path}': {e}"))
}

fn write_text(p: &str, text: &str) -> Result<(), String> {
    if let Some(parent) = Path::new(p).parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create dir '{}': {e}", parent.display()))?;
    }
    std::fs::write(p, text).map_err(|e| format!("failed to write '{p}': {e}"))
}

fn f64_field(v: &Value, key: &str) -> Result<f64, String> {
    v.get(key)
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("missing or non-finite numeric field '{key}'"))
}

fn u64_field(v: &Value, key: &str) -> Result<u64, String> {
    v.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing unsigned integer field '{key}'"))
}

fn half_sizes(v: &Value) -> Result<[f64; 3], String> {
    let arr = v
        .get("half_sizes_mm")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing array 'half_sizes_mm'".to_string())?;
    if arr.len() != 3 {
        return Err(format!("expected 3 half_sizes_mm, got {}", arr.len()));
    }
    let mut out = [0.0; 3];
    for (dst, item) in out.iter_mut().zip(arr) {
        *dst = item
            .as_f64()
            .filter(|x| x.is_finite() && *x > 0.0)
            .ok_or_else(|| "invalid half_sizes_mm entry".to_string())?;
    }
    Ok(out)
}

fn active_half_mm(v: &Value) -> Result<[f64; 2], String> {
    let arr = v
        .get("active_mm")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing array 'active_mm'".to_string())?;
    if arr.len() != 2 {
        return Err(format!("expected 2 active_mm entries, got {}", arr.len()));
    }
    let mut out = [0.0; 2];
    for (dst, item) in out.iter_mut().zip(arr) {
        *dst = 0.5
            * item
                .as_f64()
                .filter(|x| x.is_finite() && *x > 0.0)
                .ok_or_else(|| "invalid active_mm entry".to_string())?;
    }
    Ok(out)
}

fn lut_files_present(dir: &Path, canon_surface: &str) -> bool {
    dir.join(format!("{canon_surface}_LUTR.z")).is_file()
        && dir.join(format!("{canon_surface}_LUT.z")).is_file()
}

/// Resolve and strictly verify that the official Geant4 RealSurface 2.2 LUT files for
/// `canon_surface` exist. When `explicit_dir` is `Some`, only that directory is accepted.
/// Never falls back to analytic tables.
fn require_realsurface_dir(
    explicit_dir: Option<&Path>,
    canon_surface: &str,
) -> Result<PathBuf, String> {
    let dir = match explicit_dir {
        Some(p) => {
            if p.as_os_str().is_empty() || !lut_files_present(p, canon_surface) {
                return Err(format!(
                    "Geant4 RealSurface 2.2 LUT files for '{canon_surface}' not found in \
                     explicit directory '{}'; silent analytic fallback is forbidden",
                    p.display()
                ));
            }
            p.to_path_buf()
        }
        None => {
            let found = resolve_realsurface_dir(None).ok_or_else(|| {
                format!(
                    "Geant4 RealSurface 2.2 dataset not found for '{canon_surface}'. \
                     Expected data/RealSurface2.2/ or DF_REALSURFACE_DIR; \
                     silent analytic fallback is forbidden"
                )
            })?;
            if !lut_files_present(&found, canon_surface) {
                return Err(format!(
                    "missing {canon_surface}_LUT.z or {canon_surface}_LUTR.z in \
                     RealSurface 2.2 directory; silent analytic fallback is forbidden"
                ));
            }
            found
        }
    };
    Ok(dir)
}

/// Pre-load and validate both `PolishedTeflon` and `RoughTeflon` DAVIS LUTs into the process cache.
fn preload_required_luts(explicit_dir: Option<&Path>) -> Result<PathBuf, String> {
    let mut resolved = None;
    for surface in ["PolishedTeflon", "RoughTeflon"] {
        let canon = canonical_realsurface_name(surface)?;
        let dir = require_realsurface_dir(explicit_dir, canon)?;
        RealSurfaceDavisLut::load(canon, Some(&dir))?;
        resolved = Some(dir);
    }
    resolved.ok_or_else(|| "no RealSurface 2.2 surfaces loaded".to_string())
}

#[derive(Clone, Debug)]
struct DavisRun {
    surface: String,
    explicit_dir: Option<PathBuf>,
    half: [f64; 3],
    n_coupling: f64,
    l_abs_mm: f64,
    scatter_mm: f64,
    time_bins: usize,
    sensor: Option<SensorWindow>,
    photons: u64,
    seed: u64,
    pos: Option<[f64; 3]>,
}

fn check_photon_conservation(res: &ExtendedResult, label: &str) -> Result<(), String> {
    let s = &res.sim;
    let accounted = s.detected + s.absorbed + s.escaped + s.lost;
    if accounted != s.emitted {
        return Err(format!(
            "photon conservation failed for {label}: \
             detected({}) + absorbed({}) + escaped({}) + lost({}) = {accounted} != emitted({})",
            s.detected, s.absorbed, s.escaped, s.lost, s.emitted
        ));
    }
    if s.step_limit_lost > 0 {
        let lost = s.step_limit_lost;
        return Err(format!("step_limit_lost={lost} (> 0) for {label}"));
    }
    Ok(())
}

fn run_davis_sim(cfg: &DavisRun) -> Result<ExtendedResult, String> {
    let canon = canonical_realsurface_name(&cfg.surface)?;
    let dir = require_realsurface_dir(cfg.explicit_dir.as_deref(), canon)?;
    let mut crystal = common_media::lyso();
    crystal.refractive_index = N_CRYSTAL;
    crystal.absorption_length_um = cfg.l_abs_mm * 1000.0;

    let finish = SurfaceFinish::RealSurfaceDavis {
        surface: canon.to_string(),
        data_dir: Some(dir.to_string_lossy().into_owned()),
    };
    let mut req = SimRequest::new(crystal, finish, cfg.photons, cfg.seed);
    req.half_sizes = cfg.half;
    req.pde = 1.0;
    req.max_tracks = 0;
    req.time_bins = cfg.time_bins;
    req.max_steps = MAX_STEPS;
    req.emission_pos_mm = cfg.pos;

    let opts = SimOptions {
        coupling_index: Some(cfg.n_coupling),
        teflon: None,
        scatter_length_mm: Some(cfg.scatter_mm),
    };
    let extras = SimExtras {
        contact_wrap: None,
        sensor: cfg.sensor,
    };
    let res = simulate_extended(&req, &opts, &extras)?;
    check_photon_conservation(&res, canon)?;
    Ok(res)
}

#[derive(Clone, Debug)]
struct Job {
    name: String,
    surface: String,
    half: [f64; 3],
    bins: usize,
    n_coupling: f64,
    l_abs_mm: f64,
    scatter_mm: f64,
    time_bins: usize,
    seed: u64,
    sensor: Option<SensorWindow>,
}

impl Job {
    fn input_key(&self, photons: u64) -> Value {
        json!({
            "surface": self.surface,
            "half_sizes_mm": self.half,
            "depth_bins": self.bins,
            "n_crystal": N_CRYSTAL,
            "n_coupling": self.n_coupling,
            "l_abs_mm": self.l_abs_mm,
            "scatter_length_mm": self.scatter_mm,
            "time_bins": self.time_bins,
            "seed": self.seed,
            "photons_per_slice": photons,
            "sensor": self.sensor.map(|s| json!({
                "active_half_mm": s.active_half_mm,
                "thickness_mm": s.thickness_mm,
                "refractive_index": s.refractive_index,
            })),
        })
    }

    fn run_table(&self, photons: u64, data_dir: &Path) -> Result<Value, String> {
        let grid_len = TRANSVERSE_GRID.len() * TRANSVERSE_GRID.len();
        let n_per_point = photons / grid_len as u64;
        if n_per_point == 0 {
            return Err(format!(
                "photons_per_slice={photons} too small for 3x3 grid"
            ));
        }

        let mut tasks = Vec::with_capacity(self.bins * grid_len);
        for k in 0..self.bins {
            let z = 2.0 * self.half[2] * (k as f64 + 0.5) / self.bins as f64 - self.half[2];
            let mut j = 0usize;
            for &gx in &TRANSVERSE_GRID {
                for &gy in &TRANSVERSE_GRID {
                    let pos = [gx * self.half[0], gy * self.half[1], z];
                    let sd = self
                        .seed
                        .wrapping_add(((k * 16 + j) as u64 + 1).wrapping_mul(0x9E37_79B9));
                    tasks.push((pos, sd));
                    j += 1;
                }
            }
        }

        let raw: Result<Vec<ExtendedResult>, String> = tasks
            .par_iter()
            .map(|&(pos, sd)| {
                run_davis_sim(&DavisRun {
                    surface: self.surface.clone(),
                    explicit_dir: Some(data_dir.to_path_buf()),
                    half: self.half,
                    n_coupling: self.n_coupling,
                    l_abs_mm: self.l_abs_mm,
                    scatter_mm: self.scatter_mm,
                    time_bins: self.time_bins,
                    sensor: self.sensor,
                    photons: n_per_point,
                    seed: sd,
                    pos: Some(pos),
                })
            })
            .collect();
        let raw = raw?;

        let mut slices = Vec::with_capacity(self.bins);
        for chunk in raw.chunks_exact(grid_len) {
            let mut h: Vec<f64> = Vec::new();
            let (mut lce, mut edge, mut sum, mut tot) = (0.0, 0.0, 0.0, 0.0);
            for r in chunk {
                lce += r.sim.lce;
                edge += r.edge_lost as f64 / n_per_point as f64;
                for &(t, c) in &r.sim.transit_hist {
                    let idx = (t / BIN_NS) as usize;
                    if idx >= h.len() {
                        h.resize(idx + 1, 0.0);
                    }
                    h[idx] += c;
                    sum += t * c;
                    tot += c;
                }
            }
            let hist: Vec<(f64, f64)> = h
                .into_iter()
                .enumerate()
                .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, c))
                .collect();
            let np = grid_len as f64;
            let mean_ps = if tot > 0.0 { sum / tot * 1e3 } else { 0.0 };
            slices.push(json!({
                "lce": lce / np,
                "edge_lost": edge / np,
                "mean_transit_ps": mean_ps,
                "transit_hist": hist,
            }));
        }
        Ok(json!({"slices": slices}))
    }
}

struct LteConfig<'a> {
    data_dir: &'a Path,
    l_abs_mm: f64,
    scatter_mm: f64,
    time_bins: usize,
    n_grease: f64,
    limit: f64,
    seed: u64,
}

fn run_independent_lte(cfg: &LteConfig<'_>) -> Result<Value, String> {
    let mut by_surface = Map::new();
    for surface in ["PolishedTeflon", "RoughTeflon"] {
        let mut grease_rows = Vec::with_capacity(LTE_REF_MM.len());
        let mut meltmount_rows = Vec::with_capacity(LTE_REF_MM.len());
        let mut max_abs_dev = 0.0_f64;
        let mut all_pass = true;

        for &(len_mm, want_lte) in &LTE_REF_MM {
            let half = [1.0, 1.0, 0.5 * len_mm];
            let r_grease = run_davis_sim(&DavisRun {
                surface: surface.to_string(),
                explicit_dir: Some(cfg.data_dir.to_path_buf()),
                half,
                n_coupling: cfg.n_grease,
                l_abs_mm: cfg.l_abs_mm,
                scatter_mm: cfg.scatter_mm,
                time_bins: cfg.time_bins,
                sensor: None,
                photons: PHOTONS_UNIFORM_LTE,
                seed: cfg.seed,
                pos: None,
            })?;
            let lce = r_grease.sim.lce;
            let dev = lce / want_lte - 1.0;
            let pct = 100.0 * dev;
            let ok = dev.abs() <= cfg.limit;
            max_abs_dev = max_abs_dev.max(dev.abs());
            all_pass &= ok;
            println!("LTE {surface} {len_mm:>2.0}mm: {lce:.4} vs {want_lte:.3} ({pct:+.1}%)");
            grease_rows.push(json!({
                "length_mm": len_mm,
                "published_lte": want_lte,
                "simulated_lte": lce,
                "rel_dev": dev,
                "abs_rel_dev": dev.abs(),
                "within_limit": ok,
                "emitted": r_grease.sim.emitted,
                "detected": r_grease.sim.detected,
                "absorbed": r_grease.sim.absorbed,
                "escaped": r_grease.sim.escaped,
                "lost": r_grease.sim.lost,
            }));

            let r_mm = run_davis_sim(&DavisRun {
                surface: surface.to_string(),
                explicit_dir: Some(cfg.data_dir.to_path_buf()),
                half,
                n_coupling: 1.582,
                l_abs_mm: cfg.l_abs_mm,
                scatter_mm: cfg.scatter_mm,
                time_bins: cfg.time_bins,
                sensor: None,
                photons: PHOTONS_UNIFORM_LTE,
                seed: cfg.seed,
                pos: None,
            })?;
            meltmount_rows.push(json!({
                "length_mm": len_mm,
                "n_coupling": 1.582,
                "simulated_lte": r_mm.sim.lce,
                "published_n1.41_ref": want_lte,
                "rel_dev_vs_n1.41_ref": r_mm.sim.lce / want_lte - 1.0,
            }));
        }

        let mut ks1_rows = Vec::with_capacity(KS1_TRANSFER_REF.len());
        for (idx, &(n_c, meas)) in KS1_TRANSFER_REF.iter().enumerate() {
            let r = run_davis_sim(&DavisRun {
                surface: surface.to_string(),
                explicit_dir: Some(cfg.data_dir.to_path_buf()),
                half: [1.0, 1.0, 1.5],
                n_coupling: n_c,
                l_abs_mm: cfg.l_abs_mm,
                scatter_mm: cfg.scatter_mm,
                time_bins: cfg.time_bins,
                sensor: None,
                photons: PHOTONS_UNIFORM_LTE,
                seed: cfg.seed,
                pos: None,
            })?;
            let dev = r.sim.lce / meas - 1.0;
            ks1_rows.push(json!({
                "id": format!("L{}", idx + 1),
                "n_coupling": n_c,
                "measured": meas,
                "simulated_lte": r.sim.lce,
                "rel_dev": dev,
            }));
        }

        by_surface.insert(
            surface.to_string(),
            json!({
                "n_grease": cfg.n_grease,
                "limit_abs_rel_dev": cfg.limit,
                "max_abs_rel_dev": max_abs_dev,
                "status": if all_pass { "PASS" } else { "FAIL" },
                "rows_n_grease": grease_rows,
                "rows_n_meltmount_info": meltmount_rows,
                "ks1_transfer_l1_l2_l3_info": ks1_rows,
            }),
        );
    }
    Ok(Value::Object(by_surface))
}

struct BulkOptics {
    l_abs_mm: f64,
    scatter_mm: f64,
    time_bins: usize,
}

fn make_job(
    name: String,
    surface: &str,
    g: &Value,
    n_coupling: f64,
    seed: u64,
    sensor: Option<SensorWindow>,
    bulk: &BulkOptics,
) -> Result<Job, String> {
    Ok(Job {
        name,
        surface: surface.to_string(),
        half: half_sizes(g)?,
        bins: f64_field(g, "depth_bins")? as usize,
        n_coupling,
        l_abs_mm: bulk.l_abs_mm,
        scatter_mm: bulk.scatter_mm,
        time_bins: bulk.time_bins,
        seed,
        sensor,
    })
}

fn build_jobs(bulk: &BulkOptics) -> Result<(Vec<Job>, u64), String> {
    let k1 = read_json("validation/ks1/criteria_ks1.json")?;
    let k4 = read_json("validation/ks4/criteria_ks4.json")?;
    let k6 = read_json("validation/ks6/criteria_ks6.json")?;

    let seed1 = u64_field(&k1, "seed")?;
    let seed4 = u64_field(&k4, "seed")?;
    let seed6 = u64_field(&k6, "seed")?;
    let n4 = f64_field(&k4["optics"], "n_coupling")?;
    let n6 = f64_field(&k6["optics"], "n_coupling")?;

    let g1_3 = &k1["geometry"]["G3"];
    let g1_20 = &k1["geometry"]["G20"];
    let g4_3 = &k4["geometry"]["G2x2x3"];
    let g4_20 = &k4["geometry"]["G3x3x20"];
    let g6_3 = &k6["crystals"]["G2x2x3"];
    let g6_20 = &k6["crystals"]["G3x3x20"];

    let ks4_active_2mm = active_half_mm(&k4["setup"]["devices"]["2mm"])?;
    let ks4_active_4mm = active_half_mm(&k4["setup"]["devices"]["4mm"])?;

    let mut jobs = Vec::new();

    // 1. Bare (windowless) geometries for PolishedTeflon and RoughTeflon (Candidates 1 & 2).
    for surface in ["PolishedTeflon", "RoughTeflon"] {
        for (tag, g, nc, sd) in [
            ("KS1G3", g1_3, 1.582, seed1),
            ("KS1G20", g1_20, 1.582, seed1),
            ("KS4G3", g4_3, n4, seed4),
            ("KS4G20", g4_20, n4, seed4),
            ("KS6G3", g6_3, n6, seed6),
            ("KS6G20", g6_20, n6, seed6),
        ] {
            let name = format!("{tag}_{surface}_full");
            jobs.push(make_job(name, surface, g, nc, sd, None, bulk)?);
        }
    }

    // 2. Primary-verified resin coupling for P7 (Candidate 3: resin_index_p7, thickness 0).
    let p7_name = "KS1G3_PolishedTeflon_resin_n1.42_full".to_string();
    jobs.push(make_job(
        p7_name,
        "PolishedTeflon",
        g1_3,
        1.42,
        seed1,
        None,
        bulk,
    )?);

    // 3. Manufacturer-index cover windows (nominal 0.20 mm + 0.10 / 0.40 mm sensitivity) for
    //    Candidate 4 (`davis_polished_plus_window_ct_diag`).
    let ks1_win_specs = [
        ("a3", 3.0_f64, 1.41_f64), // P1: Hamamatsu S13360-CS
        ("a3", 3.0, 1.57),         // P2: Hamamatsu S14160
        ("a3", 3.0, 1.54),         // P3, P4: KETEK PM3325 / PM3350 (centre 1.52-1.56)
        ("a3", 3.0, 1.53),         // P5: onsemi / SensL MicroFJ-30035
        ("a4", 4.0, 1.52),         // P6: Broadcom AFBR-S4N44C013
        ("a4", 4.0, 1.42),         // P7: FBK NUV-HD resin (Gundacker 2020 Table 3)
    ];
    for &t_mm in &WINDOW_THICKNESSES_MM {
        for &(area_tag, active_mm, n_win) in &ks1_win_specs {
            let win = SensorWindow {
                active_half_mm: [0.5 * active_mm; 2],
                thickness_mm: t_mm,
                refractive_index: n_win,
            };
            let name = format!("KS1G3_PolishedTeflon_win_{area_tag}_t{t_mm:.2}_n{n_win:.2}");
            jobs.push(make_job(
                name,
                "PolishedTeflon",
                g1_3,
                1.582,
                seed1,
                Some(win),
                bulk,
            )?);
        }
        for &(geom_tag, g, dev_tag, act_half) in &[
            ("KS4G3", g4_3, "2mm", ks4_active_2mm),
            ("KS4G3", g4_3, "4mm", ks4_active_4mm),
            ("KS4G20", g4_20, "4mm", ks4_active_4mm),
        ] {
            let win = SensorWindow {
                active_half_mm: act_half,
                thickness_mm: t_mm,
                refractive_index: 1.52,
            };
            let name = format!("{geom_tag}_PolishedTeflon_win_{dev_tag}_t{t_mm:.2}_n1.52");
            jobs.push(make_job(
                name,
                "PolishedTeflon",
                g,
                n4,
                seed4,
                Some(win),
                bulk,
            )?);
        }
        for &(geom_tag, g) in &[("KS6G3", g6_3), ("KS6G20", g6_20)] {
            for active_mm in [3.0_f64, 4.0_f64] {
                let win = SensorWindow {
                    active_half_mm: [0.5 * active_mm; 2],
                    thickness_mm: t_mm,
                    refractive_index: 1.52,
                };
                let a = active_mm as u32;
                let name = format!("{geom_tag}_PolishedTeflon_win_a{a}_t{t_mm:.2}_n1.52");
                jobs.push(make_job(
                    name,
                    "PolishedTeflon",
                    g,
                    n6,
                    seed6,
                    Some(win),
                    bulk,
                )?);
            }
        }
    }

    Ok((jobs, seed1))
}

struct Cli {
    only: Option<String>,
}

fn parse_cli() -> Result<Cli, String> {
    let mut only = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--only" => match args.next() {
                Some(val) => only = Some(val),
                None => return Err("missing value after --only".to_string()),
            },
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli { only })
}

fn slice_column(slices: &[Value], key: &str) -> Result<Vec<f64>, String> {
    slices.iter().map(|s| f64_field(s, key)).collect()
}

fn run() -> Result<(), String> {
    let cli = parse_cli()?;
    let data_dir = preload_required_luts(None)?;

    let c12 = read_json("validation/tm12/inputs_tm12.json")?;
    let pb = &c12["published_optics"];
    let l_abs_mm = f64_field(pb, "l_abs_mm")?;
    let scatter_mm = f64_field(pb, "scatter_length_mm")?;
    let n_grease = f64_field(pb, "n_grease")?;
    let lte_limit = f64_field(pb, "accept_abs_rel_dev")?;
    let time_bins = f64_field(&c12, "time_bins_new_optics")? as usize;

    let bulk = BulkOptics {
        l_abs_mm,
        scatter_mm,
        time_bins,
    };
    let (jobs, seed1) = build_jobs(&bulk)?;
    let lte_summary = run_independent_lte(&LteConfig {
        data_dir: &data_dir,
        l_abs_mm,
        scatter_mm,
        time_bins,
        n_grease,
        limit: lte_limit,
        seed: seed1,
    })?;

    std::fs::create_dir_all("target/tm17")
        .map_err(|e| format!("failed to create target/tm17: {e}"))?;

    let mut tables = Map::new();
    for job in &jobs {
        if cli.only.as_deref().is_some_and(|f| !job.name.contains(f)) {
            continue;
        }
        let path = format!("target/tm17/{}.json", job.name);
        let key = job.input_key(PHOTONS_PER_SLICE);
        let kept = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v.get("inputs") == Some(&key));
        let tbl = match kept {
            Some(v) => v,
            None => {
                let mut created = job.run_table(PHOTONS_PER_SLICE, &data_dir)?;
                created["inputs"] = key;
                write_text(&path, &created.to_string())?;
                created
            }
        };
        let slices = tbl
            .get("slices")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("missing slices in {path}"))?;
        if slices.is_empty() {
            return Err(format!("empty slices in {path}"));
        }
        let lce_col = slice_column(slices, "lce")?;
        let edge_col = slice_column(slices, "edge_lost")?;
        let tr_col = slice_column(slices, "mean_transit_ps")?;
        let n_sl = slices.len() as f64;
        let mean_lce = lce_col.iter().sum::<f64>() / n_sl;
        let mean_edge = edge_col.iter().sum::<f64>() / n_sl;
        let mean_tr = tr_col.iter().sum::<f64>() / n_sl;
        let name = &job.name;
        println!("{name}: LCE {mean_lce:.4} edge_lost {mean_edge:.4} transit {mean_tr:.0} ps");
        tables.insert(
            job.name.clone(),
            json!({
                "mean_lce": mean_lce,
                "mean_edge_lost": mean_edge,
                "mean_transit_ps": mean_tr,
                "slice_lce": lce_col,
                "slice_mean_transit_ps": tr_col,
            }),
        );
    }

    if cli.only.is_none() {
        let out = json!({
            "task": "TM.17",
            "stage": "TM.17a",
            "post_hoc": true,
            "dataset": "Geant4 RealSurface 2.2 (DAVIS LUT)",
            "dataset_archive_sha256": REALSURFACE_SHA256,
            "no_analytic_fallback": true,
            "photons_per_slice": PHOTONS_PER_SLICE,
            "photons_uniform_lte": PHOTONS_UNIFORM_LTE,
            "n_crystal": N_CRYSTAL,
            "l_abs_mm": l_abs_mm,
            "scatter_length_mm": scatter_mm,
            "independent_lte_check": lte_summary,
            "tables": tables,
        });
        let pretty = serde_json::to_string_pretty(&out)
            .map_err(|e| format!("failed to serialize summary: {e}"))?;
        write_text("validation/tm17/optics_summary_tm17.json", &(pretty + "\n"))?;
        println!("wrote validation/tm17/optics_summary_tm17.json");
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tm17_lce error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realsurface_lut_name_validation() -> Result<(), String> {
        assert_eq!(
            canonical_realsurface_name("PolishedTeflon")?,
            "PolishedTeflon"
        );
        assert_eq!(
            canonical_realsurface_name("polished_teflon")?,
            "PolishedTeflon"
        );
        assert_eq!(canonical_realsurface_name("RoughTeflon")?, "RoughTeflon");
        assert_eq!(
            canonical_realsurface_name("rough_teflon_lut")?,
            "RoughTeflon"
        );
        assert!(canonical_realsurface_name("").is_err());
        assert!(canonical_realsurface_name("UnknownWrapSurface").is_err());
        Ok(())
    }

    #[test]
    fn missing_realsurface_dir_returns_explicit_error() {
        let missing = Path::new("nonexistent_realsurface_dataset_dir_tm17");
        let dir_err = require_realsurface_dir(Some(missing), "PolishedTeflon");
        assert!(dir_err.is_err());

        let sim_err = run_davis_sim(&DavisRun {
            surface: "PolishedTeflon".to_string(),
            explicit_dir: Some(missing.to_path_buf()),
            half: [1.0, 1.0, 1.5],
            n_coupling: 1.582,
            l_abs_mm: 300.0,
            scatter_mm: 700.0,
            time_bins: 200,
            sensor: None,
            photons: 256,
            seed: 42,
            pos: None,
        });
        assert!(sim_err.is_err());
    }

    #[test]
    fn davis_photon_conservation_and_determinism() -> Result<(), String> {
        if resolve_realsurface_dir(None).is_none() {
            eprintln!("RealSurface 2.2 not installed: not measured");
            return Ok(());
        }
        let dir = preload_required_luts(None)?;
        for surface in ["PolishedTeflon", "RoughTeflon"] {
            let cfg = DavisRun {
                surface: surface.to_string(),
                explicit_dir: Some(dir.clone()),
                half: [1.0, 1.0, 1.5],
                n_coupling: 1.582,
                l_abs_mm: 300.0,
                scatter_mm: 700.0,
                time_bins: 500,
                sensor: None,
                photons: 2_000,
                seed: 2026_1229,
                pos: None,
            };
            let a = run_davis_sim(&cfg)?;
            let b = run_davis_sim(&cfg)?;
            let total = a.sim.detected + a.sim.absorbed + a.sim.escaped + a.sim.lost;
            assert_eq!(total, a.sim.emitted);
            assert_eq!(a.sim.step_limit_lost, 0);
            assert_eq!(a.sim.detected, b.sim.detected);
            assert_eq!(a.sim.absorbed, b.sim.absorbed);
            assert_eq!(a.sim.escaped, b.sim.escaped);
            assert_eq!(a.sim.lost, b.sim.lost);
            assert_eq!(a.sim.lce.to_bits(), b.sim.lce.to_bits());
            assert_eq!(a.sim.transit_hist, b.sim.transit_hist);
            assert!(a.sim.lce > 0.1 && a.sim.lce < 1.0);
        }
        Ok(())
    }

    #[test]
    fn sensor_window_conservation_and_zero_thickness_identity() -> Result<(), String> {
        if resolve_realsurface_dir(None).is_none() {
            eprintln!("RealSurface 2.2 not installed: not measured");
            return Ok(());
        }
        let dir = preload_required_luts(None)?;
        let base = DavisRun {
            surface: "PolishedTeflon".to_string(),
            explicit_dir: Some(dir),
            half: [1.0, 1.0, 1.5],
            n_coupling: 1.582,
            l_abs_mm: 300.0,
            scatter_mm: 700.0,
            time_bins: 500,
            sensor: None,
            photons: 1_500,
            seed: 77,
            pos: None,
        };
        let zero_win = DavisRun {
            sensor: Some(SensorWindow {
                active_half_mm: [1.5, 1.5],
                thickness_mm: 0.0,
                refractive_index: 1.52,
            }),
            ..base.clone()
        };
        let r_base = run_davis_sim(&base)?;
        let r_zero = run_davis_sim(&zero_win)?;
        assert_eq!(r_base.sim.detected, r_zero.sim.detected);
        assert_eq!(r_base.sim.lce.to_bits(), r_zero.sim.lce.to_bits());

        let thick_win = DavisRun {
            sensor: Some(SensorWindow {
                active_half_mm: [1.5, 1.5],
                thickness_mm: 0.20,
                refractive_index: 1.41,
            }),
            ..base
        };
        let r_thick = run_davis_sim(&thick_win)?;
        let s = &r_thick.sim;
        assert_eq!(s.detected + s.absorbed + s.escaped + s.lost, s.emitted);
        assert_eq!(s.step_limit_lost, 0);
        Ok(())
    }
}
