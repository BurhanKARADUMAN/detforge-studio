//! KS.9 (fourth blind forecast, step 1): depth-slice optical light tables for all 9 geometries
//! (`M1`..`M9`) using the frozen TM.18/TM.19 core `df-optics` engine with:
//! - TM.12 published `ContactWrap` (`R = 0.98`, `n = 1.37`, `sigma_alpha = 0.5 deg`,
//!   `n_crystal = 1.82`, `L_abs = 300 mm`, `L_sc = 700 mm`, JINST 8 P07014), which passed the
//!   CTR-independent TM.17 3/5/10/20 mm LTE test (`-1.9% .. -7.1% <= 8%`),
//! - Merzi et al. (2023 JINST 18 P05040) `200 um` protective glass window (`SensorWindow::new`,
//!   `n = 1.52`) over the active area (`3x3 mm^2` or `4x4 mm^2`),
//! - Cargille Meltmount coupling `n_D = 1.582`.
//!
//! No CTR measurement exists or is read. Core library sources (`crates/df-optics/src`) are
//! unchanged. Outputs `target/ks9/<geom>.json` and `validation/ks9/optics_summary_ks9.json`.
//!
//!   cargo run --release -p df-optics --example ks9_lce
//!   cargo run --release -p df-optics --example ks9_lce -- --only G2x2x3

use df_optics::medium::common_media;
use df_optics::sim::{
    simulate_extended, ExtendedResult, SensorWindow, SimExtras, SimOptions, SimRequest,
};
use df_optics::surface::{ContactWrap, SurfaceFinish};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Common transit-histogram bin \[ns\] for merging emission-grid runs (matches TM.12 / KS.6 / TM.17).
const BIN_NS: f64 = 0.001;
/// Maximum interaction steps per photon trajectory.
const MAX_STEPS: usize = 100_000;
/// Transverse 3x3 emission-grid fractions (matches TM.12 / KS.6 / TM.17 / TM.18).
const TRANSVERSE_GRID: [f64; 3] = [1.0 / 6.0, 0.5, 5.0 / 6.0];
/// TM.12 CTR-independent LTE reference table (`2x2xL mm^3` LSO + Teflon, `n_grease = 1.41`).
const LTE_REF_MM: [(f64, f64); 4] = [(3.0, 0.682), (5.0, 0.617), (10.0, 0.497), (20.0, 0.386)];

const CRITERIA_REL: &str = "validation/ks9/criteria_ks9.json";
const TM12_INPUTS_REL: &str = "validation/tm12/inputs_tm12.json";
const SUMMARY_REL: &str = "validation/ks9/optics_summary_ks9.json";

fn workspace_root() -> PathBuf {
    if Path::new(CRITERIA_REL).is_file() {
        PathBuf::from(".")
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }
}

fn read_json(root: &Path, rel: &str) -> Result<Value, String> {
    let path = root.join(rel);
    let bytes = std::fs::read(&path).map_err(|e| format!("failed to read '{rel}': {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON in '{rel}': {e}"))
}

fn write_text(root: &Path, rel: &str, text: &str) -> Result<(), String> {
    let path = root.join(rel);
    if let Some(parent) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create dir '{}': {e}", parent.display()))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("failed to write '{rel}': {e}"))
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

fn bool_field(v: &Value, key: &str) -> Result<bool, String> {
    v.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("missing boolean field '{key}'"))
}

fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field '{key}'"))
}

fn f64_array(v: &Value, key: &str, expected_len: usize) -> Result<Vec<f64>, String> {
    let arr = v
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing array '{key}'"))?;
    let got = arr.len();
    if got != expected_len {
        return Err(format!(
            "expected {expected_len} entries in '{key}', got {got}"
        ));
    }
    arr.iter()
        .map(|item| {
            item.as_f64()
                .filter(|x| x.is_finite() && *x > 0.0)
                .ok_or_else(|| format!("invalid positive numeric entry in '{key}'"))
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct PublishedOptics {
    n_crystal: f64,
    l_abs_mm: f64,
    scatter_mm: f64,
    wrap: ContactWrap,
    n_grease: f64,
    lte_limit: f64,
    time_bins: usize,
}

impl PublishedOptics {
    fn from_tm12(inp12: &Value) -> Result<Self, String> {
        let pb = &inp12["published_optics"];
        Ok(Self {
            n_crystal: f64_field(pb, "n_crystal")?,
            l_abs_mm: f64_field(pb, "l_abs_mm")?,
            scatter_mm: f64_field(pb, "scatter_length_mm")?,
            wrap: ContactWrap {
                reflectivity: f64_field(pb, "wrap_reflectivity")?,
                refractive_index: f64_field(pb, "wrap_index")?,
                sigma_alpha_rad: f64_field(pb, "sigma_alpha_deg")?.to_radians(),
            },
            n_grease: f64_field(pb, "n_grease")?,
            lte_limit: f64_field(pb, "accept_abs_rel_dev")?,
            time_bins: f64_field(inp12, "time_bins_new_optics")? as usize,
        })
    }

    fn as_json(&self) -> Value {
        json!({
            "model": "TM.12 ContactWrap (JINST 8 P07014)",
            "n_crystal": self.n_crystal,
            "l_abs_mm": self.l_abs_mm,
            "scatter_length_mm": self.scatter_mm,
            "wrap_reflectivity": self.wrap.reflectivity,
            "wrap_index": self.wrap.refractive_index,
            "sigma_alpha_rad": self.wrap.sigma_alpha_rad,
            "time_bins": self.time_bins,
        })
    }
}

struct SingleRun {
    half: [f64; 3],
    n_coupling: f64,
    sensor: Option<SensorWindow>,
    photons: u64,
    seed: u64,
    pos: Option<[f64; 3]>,
}

fn check_conservation(res: &ExtendedResult, label: &str) -> Result<(), String> {
    let s = &res.sim;
    let accounted = s.detected + s.absorbed + s.escaped + s.lost;
    if accounted != s.emitted {
        return Err(format!(
            "photon conservation failed for {label}: \
             detected({}) + absorbed({}) + escaped({}) + lost({}) = {accounted} != emitted({})",
            s.detected, s.absorbed, s.escaped, s.lost, s.emitted
        ));
    }
    let step_lost = s.step_limit_lost;
    if step_lost > 0 {
        return Err(format!("step_limit_lost={step_lost} (> 0) for {label}"));
    }
    let lost = s.lost;
    let expected_lost = s.pde_missed + step_lost + res.edge_lost;
    if lost != expected_lost {
        return Err(format!(
            "lost mismatch for {label}: {lost} != {expected_lost}"
        ));
    }
    Ok(())
}

fn run_contact_sim(
    pub_opt: &PublishedOptics,
    cfg: &SingleRun,
    label: &str,
) -> Result<ExtendedResult, String> {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = pub_opt.n_crystal;
    crystal.absorption_length_um = pub_opt.l_abs_mm * 1000.0;

    let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, cfg.photons, cfg.seed);
    req.half_sizes = cfg.half;
    req.pde = 1.0;
    req.max_tracks = 0;
    req.time_bins = pub_opt.time_bins;
    req.max_steps = MAX_STEPS;
    req.emission_pos_mm = cfg.pos;

    let opts = SimOptions {
        coupling_index: Some(cfg.n_coupling),
        teflon: None,
        scatter_length_mm: Some(pub_opt.scatter_mm),
    };
    let mut extras = SimExtras {
        contact_wrap: Some(pub_opt.wrap),
        sensor: None,
    };
    if let Some(win) = cfg.sensor {
        extras = extras.with_sensor_window(win);
    }

    let res = simulate_extended(&req, &opts, &extras)?;
    check_conservation(&res, label)?;
    Ok(res)
}

#[derive(Clone, Debug)]
struct GeomJob {
    key: String,
    half: [f64; 3],
    depth_bins: usize,
    n_coupling: f64,
    sensor: SensorWindow,
    seed: u64,
}

impl GeomJob {
    fn input_key(&self, pub_opt: &PublishedOptics, photons: u64) -> Value {
        json!({
            "geometry_key": self.key,
            "half_sizes_mm": self.half,
            "depth_bins": self.depth_bins,
            "n_coupling": self.n_coupling,
            "published_optics": pub_opt.as_json(),
            "seed": self.seed,
            "photons_per_slice": photons,
            "sensor": {
                "active_half_mm": self.sensor.active_half_mm,
                "thickness_mm": self.sensor.thickness_mm,
                "refractive_index": self.sensor.refractive_index,
            },
        })
    }

    fn run_table(&self, pub_opt: &PublishedOptics, photons: u64) -> Result<Value, String> {
        let grid_len = TRANSVERSE_GRID.len() * TRANSVERSE_GRID.len();
        let n_per_point = photons / grid_len as u64;
        if n_per_point == 0 {
            return Err(format!(
                "photons_per_slice={photons} too small for 3x3 grid"
            ));
        }

        let mut tasks = Vec::with_capacity(self.depth_bins * grid_len);
        for k in 0..self.depth_bins {
            let frac = (k as f64 + 0.5) / self.depth_bins as f64;
            let z = self.half[2] * (2.0 * frac - 1.0);
            let mut j = 0usize;
            for &gx in &TRANSVERSE_GRID {
                for &gy in &TRANSVERSE_GRID {
                    let pos = [gx * self.half[0], gy * self.half[1], z];
                    let slot = (k * 16 + j) as u64 + 1;
                    let sd = self.seed.wrapping_add(slot.wrapping_mul(0x9E37_79B9));
                    tasks.push((pos, sd));
                    j += 1;
                }
            }
        }

        let label = self.key.as_str();
        let raw: Result<Vec<ExtendedResult>, String> = tasks
            .par_iter()
            .map(|&(pos, sd)| {
                run_contact_sim(
                    pub_opt,
                    &SingleRun {
                        half: self.half,
                        n_coupling: self.n_coupling,
                        sensor: Some(self.sensor),
                        photons: n_per_point,
                        seed: sd,
                        pos: Some(pos),
                    },
                    label,
                )
            })
            .collect();
        let raw = raw?;

        let mut slices = Vec::with_capacity(self.depth_bins);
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
            if h.is_empty() || tot <= 0.0 {
                return Err(format!("zero detected photons in slice for {}", self.key));
            }
            let hist: Vec<(f64, f64)> = h
                .into_iter()
                .enumerate()
                .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, c))
                .collect();
            let np = grid_len as f64;
            slices.push(json!({
                "lce": lce / np,
                "edge_lost": edge / np,
                "mean_transit_ps": sum / tot * 1.0e3,
                "transit_hist": hist,
            }));
        }

        Ok(json!({
            "inputs": self.input_key(pub_opt, photons),
            "slices": slices,
        }))
    }
}

#[derive(Clone, Debug)]
struct PointMeta {
    id: String,
    role: String,
    in_criteria: bool,
    crystal: String,
    sipm: String,
    geom_key: String,
    dimensions_mm: Vec<f64>,
}

fn load_jobs_and_points(criteria: &Value) -> Result<(Vec<GeomJob>, Vec<PointMeta>), String> {
    let opt = &criteria["optics"];
    let n_coupling = f64_field(opt, "n_coupling")?;
    let seed = u64_field(criteria, "seed")?;
    let geoms_obj = opt["geometries"]
        .as_object()
        .ok_or_else(|| "missing optics.geometries object in criteria_ks9.json".to_string())?;

    let mut jobs = Vec::with_capacity(geoms_obj.len());
    for (key, g) in geoms_obj {
        let half_v = f64_array(g, "half_sizes_mm", 3)?;
        let active_v = f64_array(g, "active_mm", 2)?;
        let depth_bins = f64_field(g, "depth_bins")? as usize;
        let win_t = f64_field(g, "window_thickness_mm")?;
        let win_n = f64_field(g, "window_n")?;
        let sensor = SensorWindow::new([0.5 * active_v[0], 0.5 * active_v[1]], win_t, win_n)?;
        jobs.push(GeomJob {
            key: key.clone(),
            half: [half_v[0], half_v[1], half_v[2]],
            depth_bins,
            n_coupling,
            sensor,
            seed,
        });
    }
    jobs.sort_by(|a, b| a.key.cmp(&b.key));

    let mut points = Vec::new();
    for section in ["points", "secondary_not_a_criterion"] {
        let arr = criteria[section]
            .as_array()
            .ok_or_else(|| format!("missing array '{section}' in criteria_ks9.json"))?;
        for p in arr {
            let geom_key = str_field(p, "geom")?.to_string();
            if !geoms_obj.contains_key(&geom_key) {
                return Err(format!("point references unknown geometry '{geom_key}'"));
            }
            points.push(PointMeta {
                id: str_field(p, "id")?.to_string(),
                role: str_field(p, "role")?.to_string(),
                in_criteria: bool_field(p, "in_criteria")?,
                crystal: str_field(p, "crystal")?.to_string(),
                sipm: str_field(p, "sipm")?.to_string(),
                geom_key,
                dimensions_mm: f64_array(p, "dimensions_mm", 3)?,
            });
        }
    }
    Ok((jobs, points))
}

fn run_independent_lte(
    pub_opt: &PublishedOptics,
    n_coupling_meltmount: f64,
    photons: u64,
    seed: u64,
) -> Result<Value, String> {
    let mut grease_rows = Vec::with_capacity(LTE_REF_MM.len());
    let mut meltmount_rows = Vec::with_capacity(LTE_REF_MM.len());
    let mut max_abs_dev = 0.0_f64;
    let mut all_pass = true;

    for &(len_mm, want_lte) in &LTE_REF_MM {
        let half = [1.0, 1.0, 0.5 * len_mm];
        let r_g = run_contact_sim(
            pub_opt,
            &SingleRun {
                half,
                n_coupling: pub_opt.n_grease,
                sensor: None,
                photons,
                seed,
                pos: None,
            },
            &format!("LTE_n1.41_{len_mm}mm"),
        )?;
        let lce = r_g.sim.lce;
        let dev = lce / want_lte - 1.0;
        let ok = dev.abs() <= pub_opt.lte_limit;
        max_abs_dev = max_abs_dev.max(dev.abs());
        all_pass &= ok;
        println!(
            "LTE ContactWrap {len_mm:>2.0}mm (n={:.2}): {lce:.4} vs {want_lte:.3} ({:+.1}%)",
            pub_opt.n_grease,
            100.0 * dev
        );
        grease_rows.push(json!({
            "length_mm": len_mm,
            "published_lte": want_lte,
            "simulated_lte": lce,
            "rel_dev": dev,
            "abs_rel_dev": dev.abs(),
            "within_limit": ok,
            "emitted": r_g.sim.emitted,
            "detected": r_g.sim.detected,
            "absorbed": r_g.sim.absorbed,
            "escaped": r_g.sim.escaped,
            "lost": r_g.sim.lost,
        }));

        let r_m = run_contact_sim(
            pub_opt,
            &SingleRun {
                half,
                n_coupling: n_coupling_meltmount,
                sensor: None,
                photons,
                seed,
                pos: None,
            },
            &format!("LTE_meltmount_{len_mm}mm"),
        )?;
        meltmount_rows.push(json!({
            "length_mm": len_mm,
            "n_coupling": n_coupling_meltmount,
            "simulated_lte": r_m.sim.lce,
        }));
    }

    Ok(json!({
        "description": "CTR-independent TM.12 3/5/10/20 mm LTE check (Gundacker 2013 JINST 8 P07014)",
        "n_grease": pub_opt.n_grease,
        "limit_abs_rel_dev": pub_opt.lte_limit,
        "max_abs_rel_dev": max_abs_dev,
        "status": if all_pass { "PASS" } else { "FAIL" },
        "rows_n_grease": grease_rows,
        "rows_meltmount_info": meltmount_rows,
    }))
}

fn slice_column(slices: &[Value], key: &str) -> Result<Vec<f64>, String> {
    slices.iter().map(|s| f64_field(s, key)).collect()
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

fn run() -> Result<(), String> {
    let cli = parse_cli()?;
    let root = workspace_root();
    let criteria = read_json(&root, CRITERIA_REL)?;
    let inp12 = read_json(&root, TM12_INPUTS_REL)?;
    let pub_opt = PublishedOptics::from_tm12(&inp12)?;

    let seed = u64_field(&criteria, "seed")?;
    let opt = &criteria["optics"];
    let n_coupling = f64_field(opt, "n_coupling")?;
    let photons_slice = u64_field(opt, "photons_per_slice")?;
    let photons_lte = u64_field(opt, "photons_uniform_lte")?;
    let (jobs, points) = load_jobs_and_points(&criteria)?;

    let lte_check = run_independent_lte(&pub_opt, n_coupling, photons_lte, seed)?;

    let mut geom_summaries: BTreeMap<String, Value> = BTreeMap::new();
    for job in &jobs {
        if cli.only.as_deref().is_some_and(|f| !job.key.contains(f)) {
            continue;
        }
        let rel = format!("target/ks9/{}.json", job.key);
        let key_val = job.input_key(&pub_opt, photons_slice);
        let kept = std::fs::read(root.join(&rel))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v.get("inputs") == Some(&key_val));
        let tbl = match kept {
            Some(v) => v,
            None => {
                let created = job.run_table(&pub_opt, photons_slice)?;
                write_text(&root, &rel, &created.to_string())?;
                created
            }
        };
        let slices = tbl
            .get("slices")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("missing slices in {rel}"))?;
        if slices.is_empty() {
            return Err(format!("empty slices in {rel}"));
        }
        let lce_col = slice_column(slices, "lce")?;
        let edge_col = slice_column(slices, "edge_lost")?;
        let tr_col = slice_column(slices, "mean_transit_ps")?;
        let n_sl = slices.len() as f64;
        let mean_lce = lce_col.iter().sum::<f64>() / n_sl;
        let mean_edge = edge_col.iter().sum::<f64>() / n_sl;
        let mean_tr = tr_col.iter().sum::<f64>() / n_sl;
        let act_mm = [
            2.0 * job.sensor.active_half_mm[0],
            2.0 * job.sensor.active_half_mm[1],
        ];
        println!(
            "{}: LCE {:.4} edge_lost {:.4} transit {:.1} ps",
            job.key, mean_lce, mean_edge, mean_tr
        );
        geom_summaries.insert(
            job.key.clone(),
            json!({
                "half_sizes_mm": job.half,
                "depth_bins": job.depth_bins,
                "active_mm": act_mm,
                "window_thickness_mm": job.sensor.thickness_mm,
                "window_n": job.sensor.refractive_index,
                "mean_lce": mean_lce,
                "mean_edge_lost": mean_edge,
                "mean_transit_ps": mean_tr,
                "slice_lce": lce_col,
                "slice_mean_transit_ps": tr_col,
            }),
        );
    }

    if cli.only.is_none() {
        let mut geom_map = Map::new();
        for (k, v) in &geom_summaries {
            geom_map.insert(k.clone(), v.clone());
        }
        let mut pt_rows = Vec::with_capacity(points.len());
        for pm in &points {
            let g = geom_summaries
                .get(&pm.geom_key)
                .ok_or_else(|| format!("missing summary for geometry '{}'", pm.geom_key))?;
            pt_rows.push(json!({
                "id": pm.id,
                "role": pm.role,
                "in_criteria": pm.in_criteria,
                "crystal": pm.crystal,
                "sipm": pm.sipm,
                "geom_key": pm.geom_key,
                "dimensions_mm": pm.dimensions_mm,
                "mean_lce": g["mean_lce"],
                "mean_edge_lost": g["mean_edge_lost"],
                "mean_transit_ps": g["mean_transit_ps"],
            }));
        }
        let out = json!({
            "task": "KS.9",
            "step": "1 (öngörü kilidi — optik tablolar)",
            "blind": true,
            "sealed_answer_sha256": criteria["sealed_answer_sha256"],
            "optics_model": "TM.12 ContactWrap + Merzi 2023 200 um cam pencere (n = 1.52)",
            "published_optics": pub_opt.as_json(),
            "n_coupling": n_coupling,
            "window_thickness_mm": f64_field(opt, "window_thickness_mm")?,
            "window_refractive_index": f64_field(opt, "window_refractive_index")?,
            "photons_per_slice": photons_slice,
            "photons_uniform_lte": photons_lte,
            "seed": seed,
            "independent_lte_check": lte_check,
            "geometries": geom_map,
            "points": pt_rows,
        });
        let pretty = serde_json::to_string_pretty(&out)
            .map_err(|e| format!("failed to serialize summary: {e}"))?;
        write_text(&root, SUMMARY_REL, &(pretty + "\n"))?;
        println!("wrote {SUMMARY_REL}");
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ks9_lce error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_ks9_criteria_and_builds_all_9_point_geometries() -> Result<(), String> {
        let root = workspace_root();
        let criteria = read_json(&root, CRITERIA_REL)?;
        let inp12 = read_json(&root, TM12_INPUTS_REL)?;
        let pub_opt = PublishedOptics::from_tm12(&inp12)?;
        assert_eq!(
            criteria["sealed_answer_sha256"],
            json!("712142cf53132f1f05bf13da02160454376c6ef30944f164bf54a0d24c912798")
        );
        assert!((pub_opt.wrap.reflectivity - 0.98).abs() < 1.0e-12);
        assert!((pub_opt.wrap.refractive_index - 1.37).abs() < 1.0e-12);
        assert!((pub_opt.l_abs_mm - 300.0).abs() < 1.0e-12);
        assert!((pub_opt.scatter_mm - 700.0).abs() < 1.0e-12);

        let (jobs, points) = load_jobs_and_points(&criteria)?;
        assert_eq!(jobs.len(), 5);
        assert_eq!(points.len(), 9);
        assert_eq!(points.iter().filter(|p| p.in_criteria).count(), 8);
        assert_eq!(points.iter().filter(|p| !p.in_criteria).count(), 1);
        assert!(points.iter().any(|p| p.id == "M5" && !p.in_criteria));
        for job in &jobs {
            assert!((job.n_coupling - 1.582).abs() < 1.0e-12);
            assert!((job.sensor.thickness_mm - 0.20).abs() < 1.0e-12);
            assert!((job.sensor.refractive_index - 1.52).abs() < 1.0e-12);
        }
        Ok(())
    }

    #[test]
    fn contact_wrap_and_window_conserve_photons_deterministically() -> Result<(), String> {
        let root = workspace_root();
        let inp12 = read_json(&root, TM12_INPUTS_REL)?;
        let pub_opt = PublishedOptics::from_tm12(&inp12)?;
        let win = SensorWindow::new([1.5, 1.5], 0.20, 1.52)?;
        let cfg = SingleRun {
            half: [1.0, 1.0, 1.5],
            n_coupling: 1.582,
            sensor: Some(win),
            photons: 1_200,
            seed: 20261229,
            pos: Some([0.2, 0.3, 0.0]),
        };
        let a = run_contact_sim(&pub_opt, &cfg, "det_a")?;
        let b = run_contact_sim(&pub_opt, &cfg, "det_b")?;
        assert_eq!(a.sim.detected, b.sim.detected);
        assert_eq!(a.edge_lost, b.edge_lost);
        assert_eq!(a.sim.lce.to_bits(), b.sim.lce.to_bits());
        assert_eq!(a.sim.transit_hist, b.sim.transit_hist);
        assert!(a.sim.lce > 0.3 && a.sim.lce < 1.0);
        Ok(())
    }

    #[test]
    fn zero_thickness_window_matches_unwindowed_and_3mm_exceeds_20mm_lce() -> Result<(), String> {
        let root = workspace_root();
        let inp12 = read_json(&root, TM12_INPUTS_REL)?;
        let pub_opt = PublishedOptics::from_tm12(&inp12)?;

        let plain = run_contact_sim(
            &pub_opt,
            &SingleRun {
                half: [1.0, 1.0, 1.5],
                n_coupling: 1.582,
                sensor: None,
                photons: 1_000,
                seed: 77,
                pos: None,
            },
            "plain",
        )?;
        let zero_win = SensorWindow::new([1.5, 1.5], 0.0, 1.52)?;
        let with_zero = run_contact_sim(
            &pub_opt,
            &SingleRun {
                half: [1.0, 1.0, 1.5],
                n_coupling: 1.582,
                sensor: Some(zero_win),
                photons: 1_000,
                seed: 77,
                pos: None,
            },
            "zero_win",
        )?;
        assert_eq!(with_zero.edge_lost, 0);
        assert_eq!(plain.sim.lce.to_bits(), with_zero.sim.lce.to_bits());
        assert_eq!(plain.sim.transit_hist, with_zero.sim.transit_hist);

        let win4 = SensorWindow::new([2.0, 2.0], 0.20, 1.52)?;
        let short_r = run_contact_sim(
            &pub_opt,
            &SingleRun {
                half: [1.0, 1.0, 1.5],
                n_coupling: 1.582,
                sensor: Some(win4),
                photons: 2_000,
                seed: 99,
                pos: None,
            },
            "short_3mm",
        )?;
        let long_r = run_contact_sim(
            &pub_opt,
            &SingleRun {
                half: [1.5, 1.5, 10.0],
                n_coupling: 1.582,
                sensor: Some(win4),
                photons: 2_000,
                seed: 99,
                pos: None,
            },
            "long_20mm",
        )?;
        assert!(
            short_r.sim.lce > long_r.sim.lce,
            "expected 3 mm LCE ({:.4}) > 20 mm LCE ({:.4})",
            short_r.sim.lce,
            long_r.sim.lce
        );
        Ok(())
    }
}
