//! TM.18 (POST-HOC): one-shot comparison across KS.1 (11 points), KS.4 (3 LGSO points), and
//! KS.6 (10 points) using ONLY core `df-optics` and `df-engine-lod0` library APIs:
//! - `df_optics::SimRequest::with_davis_surface` (Geant4 RealSurface 2.2 `PolishedTeflon`)
//! - `df_optics::SimExtras::with_sensor_window` / `SensorWindow::new`
//! - `df_optics::simulate_extended`
//! - `df_engine_lod0::timing::AvalancheNoise::from_prompt_crosstalk_prob`
//! - `df_engine_lod0::timing::run_timing_sensor_scan` / `ArrivalMix` / `OpticalTransit` / `spread`
//! - `df_engine_lod0::doi::{sample_depth_mm, depth_slice, flight_ns}`
//!
//! No CTR-fitted constants enter the library; KS.1, KS.4, and KS.6 remain FAIL and their locked
//! files are never modified. Writes `validation/tm18/posthoc_tm18.json`.
//!
//!   cargo run --release -p df-engine-lod0 --example tm18_posthoc
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_optical_scan, run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise,
    OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use df_optics::medium::{common_media, Medium, MediumType};
use df_optics::sim::{
    simulate_extended, ExtendedResult, SensorWindow, SimExtras, SimOptions, SimRequest,
};
use df_optics::surface::{ContactWrap, SurfaceFinish};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels out because thresholds/noise are relative.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
const BIN_NS: f64 = 0.001;
const N_CRYSTAL: f64 = 1.82;
const MAX_STEPS: usize = 100_000;
/// 6,000 photons per point across the 3x3 transverse emission grid.
const PHOTONS_PER_SLICE: u64 = 54_000;
const EVENTS_PER_SET: usize = 6_000;
const TRANSVERSE_GRID: [f64; 3] = [1.0 / 6.0, 0.5, 5.0 / 6.0];
const OUTPUT_JSON: &str = "validation/tm18/posthoc_tm18.json";

const CONDITIONS: [&str; 3] = [
    "baseline_published",
    "core_davis_polished_sourced",
    "core_davis_polished_window_diag",
];

type ScanStamps = Vec<Vec<Option<f64>>>;
type ScanOutput = (ScanStamps, f64);
type DevByCond<'a> = HashMap<&'a str, Vec<(String, &'static str, f64)>>;

fn workspace_root() -> PathBuf {
    if Path::new("validation/ks1/criteria_ks1.json").is_file() {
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

fn write_json(root: &Path, rel: &str, v: &Value) -> Result<(), String> {
    let path = root.join(rel);
    if let Some(parent) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory for '{rel}': {e}"))?;
    }
    let text =
        serde_json::to_string_pretty(v).map_err(|e| format!("failed to serialize '{rel}': {e}"))?;
    std::fs::write(&path, text + "\n").map_err(|e| format!("failed to write '{rel}': {e}"))
}

fn write_compact_json(root: &Path, rel: &str, v: &Value) -> Result<(), String> {
    let path = root.join(rel);
    if let Some(parent) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory for '{rel}': {e}"))?;
    }
    let text = serde_json::to_string(v).map_err(|e| format!("failed to serialize '{rel}': {e}"))?;
    std::fs::write(&path, text).map_err(|e| format!("failed to write '{rel}': {e}"))
}

fn f64_field(v: &Value, k: &str) -> Result<f64, String> {
    v.get(k)
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("missing or non-finite numeric field '{k}'"))
}

fn u64_field(v: &Value, k: &str) -> Result<u64, String> {
    v.get(k)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing unsigned integer field '{k}'"))
}

fn str_field<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field '{k}'"))
}

fn f64_list(v: &Value) -> Result<Vec<f64>, String> {
    let arr = v
        .as_array()
        .ok_or_else(|| "expected JSON array of numbers".to_string())?;
    arr.iter()
        .map(|x| {
            x.as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| "non-numeric or non-finite array element".to_string())
        })
        .collect()
}

fn half_sizes_of(v: &Value) -> Result<[f64; 3], String> {
    let vals = f64_list(&v["half_sizes_mm"])?;
    if vals.len() != 3 || vals.iter().any(|&x| x <= 0.0) {
        return Err(format!("invalid half_sizes_mm: {vals:?}"));
    }
    Ok([vals[0], vals[1], vals[2]])
}

fn active_half_of(v: &Value) -> Result<[f64; 2], String> {
    let vals = f64_list(&v["active_mm"])?;
    if vals.len() != 2 || vals.iter().any(|&x| x <= 0.0) {
        return Err(format!("invalid active_mm: {vals:?}"));
    }
    Ok([0.5 * vals[0], 0.5 * vals[1]])
}

/// splitmix64 finalizer over two words (matches TM.10 / TM.14 / TM.17).
fn mix64(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[derive(Clone, Debug)]
enum WrapKind {
    PublishedContact {
        reflectivity: f64,
        refractive_index: f64,
        sigma_alpha_rad: f64,
    },
    DavisPolishedTeflon,
}

#[derive(Clone, Debug)]
struct OpticsJob {
    key: String,
    crystal_name: String,
    wrap: WrapKind,
    half: [f64; 3],
    depth_bins: usize,
    n_coupling: f64,
    l_abs_mm: f64,
    scatter_mm: f64,
    time_bins: usize,
    seed: u64,
    sensor: Option<SensorWindow>,
}

struct OpticsSlice {
    lce: f64,
    edge_lost: f64,
    transit: OpticalTransit,
}

struct OpticsTable {
    slices: Vec<OpticsSlice>,
    length_mm: f64,
    mean_lce: f64,
    mean_edge_lost: f64,
    warnings: Vec<String>,
}

impl OpticsJob {
    fn input_key(&self, photons: u64) -> Value {
        let wrap_json = match self.wrap {
            WrapKind::PublishedContact {
                reflectivity,
                refractive_index,
                sigma_alpha_rad,
            } => json!({
                "kind": "published_contact",
                "reflectivity": reflectivity,
                "refractive_index": refractive_index,
                "sigma_alpha_rad": sigma_alpha_rad,
            }),
            WrapKind::DavisPolishedTeflon => json!({
                "kind": "realsurface_davis",
                "surface": "PolishedTeflon",
            }),
        };
        json!({
            "crystal_name": self.crystal_name,
            "wrap": wrap_json,
            "half_sizes_mm": self.half,
            "depth_bins": self.depth_bins,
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

    fn run_point(&self, pos: [f64; 3], photons: u64, seed: u64) -> Result<ExtendedResult, String> {
        let crystal = if self.crystal_name == "LGSO:Ce" {
            Medium::new("LGSO:Ce", MediumType::Scintillator, N_CRYSTAL)
                .with_absorption_length(self.l_abs_mm * 1000.0)
                .with_scintillation_yield(28_000.0)
                .with_decay_time(37.2)
        } else {
            let mut m = common_media::lyso();
            m.name = self.crystal_name.clone();
            m.refractive_index = N_CRYSTAL;
            m.absorption_length_um = self.l_abs_mm * 1000.0;
            m
        };

        let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
        req.half_sizes = self.half;
        req.pde = 1.0;
        req.max_tracks = 0;
        req.time_bins = self.time_bins;
        req.max_steps = MAX_STEPS;
        req.emission_pos_mm = Some(pos);

        let opts = SimOptions {
            coupling_index: Some(self.n_coupling),
            teflon: None,
            scatter_length_mm: Some(self.scatter_mm),
        };
        let mut extras = SimExtras::default();
        if let Some(win) = self.sensor {
            extras = extras.with_sensor_window(win);
        }
        match self.wrap {
            WrapKind::PublishedContact {
                reflectivity,
                refractive_index,
                sigma_alpha_rad,
            } => {
                extras.contact_wrap = Some(ContactWrap {
                    reflectivity,
                    refractive_index,
                    sigma_alpha_rad,
                });
            }
            WrapKind::DavisPolishedTeflon => {
                req = req.with_davis_surface("PolishedTeflon", None)?;
            }
        }
        let res = simulate_extended(&req, &opts, &extras)?;
        let s = &res.sim;
        let total = s.detected + s.absorbed + s.escaped + s.lost;
        if total != s.emitted {
            return Err(format!(
                "photon conservation failed for {}: {total} != {}",
                self.key, s.emitted
            ));
        }
        if s.step_limit_lost > 0 {
            let lost = s.step_limit_lost;
            return Err(format!("step_limit_lost={lost} (> 0) for {}", self.key));
        }
        Ok(res)
    }

    fn run_table(&self, photons: u64) -> Result<(OpticsTable, Value), String> {
        let grid_len = TRANSVERSE_GRID.len() * TRANSVERSE_GRID.len();
        let n_per_point = photons / grid_len as u64;
        if n_per_point == 0 {
            return Err(format!("photons_per_slice={photons} too small for grid"));
        }

        let mut tasks = Vec::with_capacity(self.depth_bins * grid_len);
        for k in 0..self.depth_bins {
            let z = 2.0 * self.half[2] * (k as f64 + 0.5) / self.depth_bins as f64 - self.half[2];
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
            .map(|&(pos, sd)| self.run_point(pos, n_per_point, sd))
            .collect();
        let raw = raw?;

        let mut warn_set = BTreeSet::new();
        let mut slices_out = Vec::with_capacity(self.depth_bins);
        let mut slices_json = Vec::with_capacity(self.depth_bins);
        for chunk in raw.chunks_exact(grid_len) {
            let mut h: Vec<f64> = Vec::new();
            let (mut lce, mut edge) = (0.0, 0.0);
            for r in chunk {
                lce += r.sim.lce;
                edge += r.edge_lost as f64 / n_per_point as f64;
                for w in &r.sim.warnings {
                    warn_set.insert(w.clone());
                }
                for &(t, c) in &r.sim.transit_hist {
                    let idx = (t / BIN_NS) as usize;
                    if idx >= h.len() {
                        h.resize(idx + 1, 0.0);
                    }
                    h[idx] += c;
                }
            }
            if h.is_empty() {
                return Err(format!("no detected photons in slice for {}", self.key));
            }
            let hist: Vec<(f64, f64)> = h
                .into_iter()
                .enumerate()
                .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, c))
                .collect();
            let transit = OpticalTransit::from_hist_with_width(&hist, BIN_NS)?;
            let np = grid_len as f64;
            let slice_lce = lce / np;
            let slice_edge = edge / np;
            slices_out.push(OpticsSlice {
                lce: slice_lce,
                edge_lost: slice_edge,
                transit,
            });
            slices_json.push(json!({
                "lce": slice_lce,
                "edge_lost": slice_edge,
                "transit_hist": hist,
            }));
        }

        let warnings: Vec<String> = warn_set.into_iter().collect();
        let table = finalize_table(slices_out, 2.0 * self.half[2], warnings.clone())?;
        let cache_val = json!({
            "inputs": self.input_key(photons),
            "warnings": warnings,
            "slices": slices_json,
        });
        Ok((table, cache_val))
    }
}

fn finalize_table(
    slices: Vec<OpticsSlice>,
    length_mm: f64,
    warnings: Vec<String>,
) -> Result<OpticsTable, String> {
    if slices.is_empty() {
        return Err("optics table has zero slices".to_string());
    }
    let n = slices.len() as f64;
    let mean_lce = slices.iter().map(|s| s.lce).sum::<f64>() / n;
    let mean_edge_lost = slices.iter().map(|s| s.edge_lost).sum::<f64>() / n;
    Ok(OpticsTable {
        slices,
        length_mm,
        mean_lce,
        mean_edge_lost,
        warnings,
    })
}

fn parse_cached_table(v: &Value, length_mm: f64) -> Result<OpticsTable, String> {
    let arr = v
        .get("slices")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing slices array in cached optics".to_string())?;
    let mut slices = Vec::with_capacity(arr.len());
    for s in arr {
        let lce = f64_field(s, "lce")?;
        let edge_lost = f64_field(s, "edge_lost")?;
        let hist_arr = s
            .get("transit_hist")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing transit_hist in cached optics".to_string())?;
        let mut hist = Vec::with_capacity(hist_arr.len());
        for b in hist_arr {
            let pair = b
                .as_array()
                .ok_or_else(|| "invalid transit_hist pair".to_string())?;
            let t = pair
                .first()
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite())
                .ok_or_else(|| "invalid transit_hist time".to_string())?;
            let c = pair
                .get(1)
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite() && *x >= 0.0)
                .ok_or_else(|| "invalid transit_hist count".to_string())?;
            hist.push((t, c));
        }
        let transit = OpticalTransit::from_hist_with_width(&hist, BIN_NS)?;
        slices.push(OpticsSlice {
            lce,
            edge_lost,
            transit,
        });
    }
    let warnings = v
        .get("warnings")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default();
    finalize_table(slices, length_mm, warnings)
}

fn load_or_run_optics(
    root: &Path,
    job: &OpticsJob,
    photons: u64,
    cache: &mut HashMap<String, OpticsTable>,
) -> Result<(), String> {
    if cache.contains_key(&job.key) {
        return Ok(());
    }
    let rel = format!("target/tm18/{}.json", job.key);
    let key_val = job.input_key(photons);
    let kept = std::fs::read(root.join(&rel))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| v.get("inputs") == Some(&key_val));
    if let Some(kept) = kept {
        let tbl = parse_cached_table(&kept, 2.0 * job.half[2])?;
        cache.insert(job.key.clone(), tbl);
        return Ok(());
    }
    let (tbl, doc) = job.run_table(photons)?;
    write_compact_json(root, &rel, &doc)?;
    println!(
        "optics {}: LCE {:.4} edge_lost {:.4} warnings {}",
        job.key,
        tbl.mean_lce,
        tbl.mean_edge_lost,
        tbl.warnings.len()
    );
    cache.insert(job.key.clone(), tbl);
    Ok(())
}

#[derive(Clone)]
struct PointSpec {
    id: String,
    dataset: &'static str,
    crystal_name: String,
    half: [f64; 3],
    depth_bins: usize,
    n_coupling: f64,
    ly: f64,
    pde: f64,
    sptr_fwhm_ps: f64,
    decay: Vec<(f64, f64)>,
    rise: Vec<(f64, f64)>,
    sensor_rise_ns: f64,
    noise_over_spe: f64,
    mu_mm: f64,
    optics_seed: u64,
    timing_seed: u64,
    measured_ps: f64,
    locked_centre_ps: f64,
    locked_rel_dev: f64,
    base_window: Option<SensorWindow>,
    diag_window: Option<SensorWindow>,
    p7_resin_n: Option<f64>,
    sourced_p_ct: f64,
}

struct SharedInputs {
    thresholds_spe: Vec<f64>,
    energy_mev: f64,
    sensor_fall_ns: f64,
    feedback_r_ohm: f64,
    bandwidth_mhz: f64,
    cfd_fraction: f64,
    dt_ns: f64,
    l_abs_mm: f64,
    scatter_mm: f64,
    time_bins: usize,
    pub_wrap: WrapKind,
    diag_window_thickness_mm: f64,
}

fn decay_of(cr: &Value) -> Result<Vec<(f64, f64)>, String> {
    let taus = f64_list(&cr["tau_d_ns"])?;
    let fracs = f64_list(&cr["frac"])?;
    if taus.len() != fracs.len() || taus.is_empty() {
        return Err("mismatched or empty decay components".to_string());
    }
    Ok(taus.into_iter().zip(fracs).collect())
}

fn measured_entry<'a>(doc: &'a Value, id: &str) -> Result<&'a Value, String> {
    doc.get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing points array in comparison JSON".to_string())?
        .iter()
        .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
        .ok_or_else(|| format!("missing comparison point '{id}'"))
}

fn diag_window_for(
    devices: &Value,
    key: &str,
    thickness_mm: f64,
) -> Result<Option<SensorWindow>, String> {
    let entry = devices
        .get(key)
        .ok_or_else(|| format!("missing window_spec_diag.devices['{key}']"))?;
    if entry.get("window").and_then(Value::as_bool) == Some(false) {
        return Ok(None);
    }
    let active_half = active_half_of(entry)?;
    let n = f64_field(entry, "n")?;
    Ok(Some(SensorWindow::new(active_half, thickness_mm, n)?))
}

fn load_inputs(root: &Path) -> Result<(SharedInputs, Vec<PointSpec>), String> {
    let c4 = read_json(root, "validation/tm4/criteria_tm4.json")?;
    let xcom = read_json(root, "validation/tm8/xcom_lyso.json")?;
    let inp12 = read_json(root, "validation/tm12/inputs_tm12.json")?;
    let cr17 = read_json(root, "validation/tm17/criteria_tm17.json")?;

    let k1 = read_json(root, "validation/ks1/criteria_ks1.json")?;
    let m1 = read_json(root, "validation/ks1/comparison_ks1.json")?;
    let k4 = read_json(root, "validation/ks4/criteria_ks4.json")?;
    let m4 = read_json(root, "validation/ks4/comparison_ks4.json")?;
    let k6 = read_json(root, "validation/ks6/criteria_ks6.json")?;
    let m6 = read_json(root, "validation/ks6/comparison_ks6.json")?;

    let fx = &c4["fixed"];
    let pb = &inp12["published_optics"];
    let diag_t = f64_field(&cr17["window_spec_diag"], "nominal_thickness_mm")?;
    let shared = SharedInputs {
        thresholds_spe: f64_list(&cr17["base"]["thresholds_spe"])?,
        energy_mev: f64_field(fx, "energy_mev")?,
        sensor_fall_ns: f64_field(fx, "sensor_fall_ns")?,
        feedback_r_ohm: f64_field(fx, "feedback_r_ohm")?,
        bandwidth_mhz: f64_field(fx, "bandwidth_mhz")?,
        cfd_fraction: f64_field(fx, "cfd_fraction")?,
        dt_ns: f64_field(fx, "dt_ns")?,
        l_abs_mm: f64_field(pb, "l_abs_mm")?,
        scatter_mm: f64_field(pb, "scatter_length_mm")?,
        time_bins: f64_field(&inp12, "time_bins_new_optics")? as usize,
        pub_wrap: WrapKind::PublishedContact {
            reflectivity: f64_field(pb, "wrap_reflectivity")?,
            refractive_index: f64_field(pb, "wrap_index")?,
            sigma_alpha_rad: f64_field(pb, "sigma_alpha_deg")?.to_radians(),
        },
        diag_window_thickness_mm: diag_t,
    };

    let mu_lyso = f64_field(&xcom["mu_per_cm"], "total_with_coherent")? / 10.0;
    let noise_nom = f64_field(&k4["nominal"], "noise_over_spe")?;
    let ct_ks4 = f64_field(&cr17["crosstalk_spec"]["sourced_only"], "KS.4_S1_S2_S3")?;
    let win_devs = &cr17["window_spec_diag"]["devices"];
    let ks4_win_t = f64_field(&inp12["window_ks4"], "thickness_mm")?;
    let ks4_win_n = f64_field(&inp12["window_ks4"], "refractive_index")?;

    let mut pts = Vec::with_capacity(24);

    // KS.1 (11 points)
    let k1_seed = u64_field(&k1, "seed")?;
    let k1_sr = f64_field(&k1["nominal"], "sensor_rise_ns")?;
    let k1_pts = k1
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing KS.1 points".to_string())?;
    for (i, p) in k1_pts.iter().enumerate() {
        let id = str_field(p, "id")?;
        let geom = str_field(p, "geom")?;
        let cr_key = str_field(p, "crystal")?;
        let cr = &k1["crystals"][cr_key];
        let g = &k1["geometry"][geom];
        let meas = measured_entry(&m1, id)?;
        let crystal_name = if cr_key == "LYSO" {
            "LYSO:Ce"
        } else {
            "LSO:Ce"
        };
        let p7_resin = if id == "P7" {
            Some(f64_field(&win_devs["P7"], "n")?)
        } else {
            None
        };
        pts.push(PointSpec {
            id: id.to_string(),
            dataset: "KS.1",
            crystal_name: crystal_name.to_string(),
            half: half_sizes_of(g)?,
            depth_bins: f64_field(g, "depth_bins")? as usize,
            n_coupling: 1.582,
            ly: f64_field(cr, "ly_ph_per_mev")?,
            pde: f64_field(p, "pde")?,
            sptr_fwhm_ps: f64_field(p, "sptr_fwhm_ps")?,
            decay: decay_of(cr)?,
            rise: vec![(f64_field(cr, "tau_r_ps")? * 1e-3, 1.0)],
            sensor_rise_ns: k1_sr,
            noise_over_spe: noise_nom,
            mu_mm: mu_lyso,
            optics_seed: k1_seed,
            timing_seed: mix64(k1_seed, i as u64 + 1),
            measured_ps: f64_field(meas, "measured_ps")?,
            locked_centre_ps: f64_field(meas, "pred_centre_ps")?,
            locked_rel_dev: f64_field(meas, "rel_dev")?,
            base_window: None,
            diag_window: diag_window_for(win_devs, id, diag_t)?,
            p7_resin_n: p7_resin,
            sourced_p_ct: 0.0,
        });
    }

    // KS.4 (3 LGSO points)
    let k4_seed = u64_field(&k4, "seed")?;
    let k4_sr = f64_field(&k4["nominal"], "sensor_rise_ns")?;
    let k4_nc = f64_field(&k4["optics"], "n_coupling")?;
    let k4_pde = f64_field(&k4["setup"], "pde_420nm_at_12V_overvoltage")?;
    let cr4 = &k4["crystal_lgso"];
    let mu4 = f64_field(cr4, "mu_per_cm")? / 10.0;
    let k4_pts = k4
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing KS.4 points".to_string())?;
    for p in k4_pts {
        let id = str_field(p, "id")?;
        let dev = str_field(p, "device")?;
        let geom = str_field(p, "geom")?;
        let g = &k4["geometry"][geom];
        let dev_obj = &k4["setup"]["devices"][dev];
        let meas = measured_entry(&m4, id)?;
        let base_win = SensorWindow::new(active_half_of(dev_obj)?, ks4_win_t, ks4_win_n)?;
        pts.push(PointSpec {
            id: id.to_string(),
            dataset: "KS.4",
            crystal_name: "LGSO:Ce".to_string(),
            half: half_sizes_of(g)?,
            depth_bins: f64_field(g, "depth_bins")? as usize,
            n_coupling: k4_nc,
            ly: f64_field(cr4, "ly_ph_per_mev")?,
            pde: k4_pde,
            sptr_fwhm_ps: f64_field(dev_obj, "sptr_fwhm_ps")?,
            decay: decay_of(cr4)?,
            rise: vec![(f64_field(cr4, "tau_r_ps")? * 1e-3, 1.0)],
            sensor_rise_ns: k4_sr,
            noise_over_spe: noise_nom,
            mu_mm: mu4,
            optics_seed: k4_seed,
            timing_seed: k4_seed,
            measured_ps: f64_field(meas, "measured_ps")?,
            locked_centre_ps: f64_field(meas, "pred_centre_ps")?,
            locked_rel_dev: f64_field(meas, "rel_dev")?,
            base_window: Some(base_win),
            diag_window: diag_window_for(win_devs, id, diag_t)?,
            p7_resin_n: None,
            sourced_p_ct: ct_ks4,
        });
    }

    // KS.6 (10 points)
    let k6_seed = u64_field(&k6, "seed")?;
    let k6_sr = f64_field(&k6["nominal"], "sensor_rise_ns")?;
    let k6_nc = f64_field(&k6["optics"], "n_coupling")?;
    let k6_pts = k6
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing KS.6 points".to_string())?;
    for p in k6_pts {
        let id = str_field(p, "id")?;
        let dev = str_field(p, "device")?;
        let geom = str_field(p, "geom")?;
        let cr = &k6["crystals"][geom];
        let d = &k6["devices"][dev];
        let meas = measured_entry(&m6, id)?;
        let win_key = if dev == "E" {
            "E3_E20"
        } else {
            "A3_D3_A20_D20"
        };
        pts.push(PointSpec {
            id: id.to_string(),
            dataset: "KS.6",
            crystal_name: "LYSO:Ce,Mg".to_string(),
            half: half_sizes_of(cr)?,
            depth_bins: f64_field(cr, "depth_bins")? as usize,
            n_coupling: k6_nc,
            ly: f64_field(cr, "ly_ph_per_mev")?,
            pde: f64_field(d, "pde")?,
            sptr_fwhm_ps: f64_field(d, "sptr_fwhm_ps")?,
            decay: decay_of(cr)?,
            rise: vec![(f64_field(cr, "tau_r_ps")? * 1e-3, 1.0)],
            sensor_rise_ns: k6_sr,
            noise_over_spe: noise_nom,
            mu_mm: mu_lyso,
            optics_seed: k6_seed,
            timing_seed: k6_seed,
            measured_ps: f64_field(meas, "measured_ps")?,
            locked_centre_ps: f64_field(meas, "pred_centre_ps")?,
            locked_rel_dev: f64_field(meas, "rel_dev")?,
            base_window: None,
            diag_window: diag_window_for(win_devs, win_key, diag_t)?,
            p7_resin_n: None,
            sourced_p_ct: 0.0,
        });
    }

    Ok((shared, pts))
}

fn job_for_condition(
    shared: &SharedInputs,
    pt: &PointSpec,
    cond: &str,
) -> Result<OpticsJob, String> {
    let geom_tag = format!(
        "{}_{}x{}x{}",
        pt.dataset.replace('.', ""),
        (2.0 * pt.half[0]).round() as u32,
        (2.0 * pt.half[1]).round() as u32,
        (2.0 * pt.half[2]).round() as u32
    );
    let win_tag = |w: Option<SensorWindow>| -> String {
        match w {
            None => "full".to_string(),
            Some(s) => format!(
                "win_{:.2}x{:.2}_t{:.2}_n{:.2}",
                2.0 * s.active_half_mm[0],
                2.0 * s.active_half_mm[1],
                s.thickness_mm,
                s.refractive_index
            ),
        }
    };
    let (wrap, sensor, n_coupling, prefix) = match cond {
        "baseline_published" => (
            shared.pub_wrap.clone(),
            pt.base_window,
            pt.n_coupling,
            "pub",
        ),
        "core_davis_polished_sourced" => (
            WrapKind::DavisPolishedTeflon,
            None,
            pt.p7_resin_n.unwrap_or(pt.n_coupling),
            "davis",
        ),
        "core_davis_polished_window_diag" => (
            WrapKind::DavisPolishedTeflon,
            pt.diag_window,
            pt.n_coupling,
            "davis",
        ),
        other => return Err(format!("unknown condition '{other}'")),
    };
    let key = format!("{geom_tag}_{prefix}_nc{n_coupling:.3}_{}", win_tag(sensor));
    Ok(OpticsJob {
        key,
        crystal_name: pt.crystal_name.clone(),
        wrap,
        half: pt.half,
        depth_bins: pt.depth_bins,
        n_coupling,
        l_abs_mm: shared.l_abs_mm,
        scatter_mm: shared.scatter_mm,
        time_bins: shared.time_bins,
        seed: pt.optics_seed,
        sensor,
    })
}

fn p_ct_for_condition(pt: &PointSpec, cond: &str) -> Result<f64, String> {
    match cond {
        "baseline_published" => Ok(0.0),
        "core_davis_polished_sourced" | "core_davis_polished_window_diag" => Ok(pt.sourced_p_ct),
        other => Err(format!("unknown condition '{other}'")),
    }
}

struct ScanSpec<'a> {
    params: &'a TimingParams,
    mix: &'a ArrivalMix,
    av: &'a AvalancheNoise,
    pde: f64,
    thresholds_spe: &'a [f64],
}

fn library_scan(
    spec: &ScanSpec<'_>,
    n_pe: &[u64],
    tr: &OpticalTransit,
    seed: u64,
) -> Result<ScanOutput, String> {
    let events = n_pe
        .iter()
        .enumerate()
        .map(|(i, &cnt)| SensorPulseEvent {
            event_id: i,
            n_optical_photons: cnt,
            n_fired_or_pe: cnt,
            total_charge_pc: cnt as f64 * Q_PC,
            tau_rise_ns: spec.params.sensor_rise_ns,
            tau_fall_ns: spec.params.sensor_fall_ns,
        })
        .collect();
    let sensor = SensorArtifact {
        sensor_id: "tm18".to_string(),
        effective_qe_or_pde: spec.pde,
        operating_point: None,
        effective_gain: 1e6,
        tts_sigma_ns: 0.0,
        events,
    };
    let idx: Vec<usize> = (0..n_pe.len()).collect();
    let res = run_timing_sensor_scan(
        &sensor,
        &idx,
        "tm18",
        spec.params,
        tr,
        spec.mix,
        spec.av,
        spec.thresholds_spe,
        seed,
    )?;
    Ok((
        res.t_le_scan_ns,
        res.artifact.summary.single_pe_amplitude_mv,
    ))
}

struct EvalRun {
    ctr_ps: f64,
    thr_spe: f64,
    mean_pe: f64,
    p_ct: f64,
    crosstalk_lambda: f64,
}

fn run_stamps(
    shared: &SharedInputs,
    pt: &PointSpec,
    table: &OpticsTable,
    av: &AvalancheNoise,
    events: usize,
    seed: u64,
) -> Result<(Vec<Vec<f64>>, f64), String> {
    let mix = ArrivalMix::new(pt.rise.clone(), 0.0)?.with_decay(pt.decay.clone())?;
    let quiet_params = TimingParams {
        scint_rise_ns: pt.rise[0].0,
        scint_decay_ns: pt.decay[0].0,
        transit_sigma_ns: pt.sptr_fwhm_ps * 1e-3 / FWHM_PER_SIGMA,
        sensor_rise_ns: pt.sensor_rise_ns,
        sensor_fall_ns: shared.sensor_fall_ns,
        feedback_r_ohm: shared.feedback_r_ohm,
        bandwidth_mhz: shared.bandwidth_mhz,
        noise_rms_mv: 0.0,
        le_threshold_mv: None,
        cfd_fraction: shared.cfd_fraction,
        dt_ns: shared.dt_ns,
    };
    let av_zero = AvalancheNoise::from_prompt_crosstalk_prob(0.0, 0.0, 0.0)?;
    let probe_spec = ScanSpec {
        params: &quiet_params,
        mix: &mix,
        av: &av_zero,
        pde: pt.pde,
        thresholds_spe: &shared.thresholds_spe,
    };
    let (_, spe_amp) = library_scan(&probe_spec, &[1], &OpticalTransit::instant(), 1)?;
    let params = TimingParams {
        noise_rms_mv: pt.noise_over_spe * spe_amp,
        ..quiet_params
    };
    let spec = ScanSpec {
        params: &params,
        mix: &mix,
        av,
        pde: pt.pde,
        thresholds_spe: &shared.thresholds_spe,
    };

    let nslice = table.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    let mut total_pe = 0.0;
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), pt.mu_mm, table.length_mm);
        let k = depth_slice(d, table.length_mm, nslice);
        let n = rng.next_poisson(shared.energy_mev * pt.ly * table.slices[k].lce * pt.pde);
        total_pe += n as f64;
        by_slice[k].push((n, flight_ns(d)));
    }

    let mut out = vec![Vec::new(); shared.thresholds_spe.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let n_pe: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let slice_seed = mix64(seed, k as u64 + 1);
        let (stamps, _) = library_scan(&spec, &n_pe, &table.slices[k].transit, slice_seed)?;
        for (&(_, off), ts) in evs.iter().zip(&stamps) {
            for (bucket, t_opt) in out.iter_mut().zip(ts) {
                if let Some(t) = t_opt {
                    bucket.push(t + off);
                }
            }
        }
    }
    Ok((out, total_pe / events as f64))
}

fn evaluate_point(
    shared: &SharedInputs,
    pt: &PointSpec,
    table: &OpticsTable,
    p_ct: f64,
    events: usize,
) -> Result<EvalRun, String> {
    let av = AvalancheNoise::from_prompt_crosstalk_prob(p_ct, 0.0, 0.0)?;
    let sel_seed = mix64(pt.timing_seed, 0x5E1E_C7ED);
    let (sel, _) = run_stamps(shared, pt, table, &av, events, sel_seed)?;
    let (ev, mean_pe) = run_stamps(shared, pt, table, &av, events, pt.timing_seed)?;

    let ctr_at = |s: &[Vec<f64>], k: usize| {
        if 2 * s[k].len() <= events {
            return None;
        }
        spread(&s[k]).map(|v| v.ctr_fwhm_ps)
    };
    let best_k = (0..shared.thresholds_spe.len())
        .filter_map(|k| ctr_at(&sel, k).map(|v| (k, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or_else(|| format!("no selectable threshold for {}", pt.id))?
        .0;
    let ctr_ps = ctr_at(&ev, best_k)
        .ok_or_else(|| format!("no evaluable CTR at best threshold for {}", pt.id))?;
    Ok(EvalRun {
        ctr_ps,
        thr_spe: shared.thresholds_spe[best_k],
        mean_pe,
        p_ct,
        crosstalk_lambda: av.crosstalk_lambda,
    })
}

fn is_long(id: &str) -> bool {
    id == "P11" || id == "S3" || id.ends_with("20")
}

fn median(v: &[f64]) -> Result<f64, String> {
    if v.is_empty() || v.iter().any(|x| !x.is_finite()) {
        return Err("cannot compute median of empty or non-finite slice".to_string());
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    Ok(0.5 * (s[(s.len() - 1) / 2] + s[s.len() / 2]))
}

fn med_abs(v: &[f64]) -> Result<f64, String> {
    let a: Vec<f64> = v.iter().copied().map(f64::abs).collect();
    median(&a)
}

fn max_abs(v: &[f64]) -> Result<f64, String> {
    if v.is_empty() || v.iter().any(|x| !x.is_finite()) {
        return Err("cannot compute max_abs of empty or non-finite slice".to_string());
    }
    Ok(v.iter().fold(0.0_f64, |acc, x| acc.max(x.abs())))
}

fn score_subset(devs: &[(String, f64)], pairs: &[(&str, &str)]) -> Result<Value, String> {
    let short_dev: Vec<f64> = devs
        .iter()
        .filter(|d| !is_long(&d.0))
        .map(|d| d.1)
        .collect();
    let long_dev: Vec<f64> = devs.iter().filter(|d| is_long(&d.0)).map(|d| d.1).collect();
    let all_dev: Vec<f64> = devs.iter().map(|d| d.1).collect();

    let factor_of = |id: &str| -> Result<f64, String> {
        devs.iter()
            .find(|x| x.0 == id)
            .map(|x| 1.0 + x.1)
            .ok_or_else(|| format!("missing point '{id}' for length ratio"))
    };

    let mut ratio_map = Map::new();
    let mut ratio_vals = Vec::with_capacity(pairs.len());
    for &(long_id, short_id) in pairs {
        let r_dev = factor_of(long_id)? / factor_of(short_id)? - 1.0;
        ratio_map.insert(format!("{long_id}/{short_id}"), json!(r_dev));
        ratio_vals.push(r_dev);
    }

    Ok(json!({
        "n_points": devs.len(),
        "median_abs": med_abs(&all_dev)?,
        "max_abs": max_abs(&all_dev)?,
        "short_median": median(&short_dev)?,
        "short_median_abs": med_abs(&short_dev)?,
        "short_max_abs": max_abs(&short_dev)?,
        "long_median": median(&long_dev)?,
        "long_max_abs": max_abs(&long_dev)?,
        "length_ratio_dev": ratio_map,
        "length_ratio_median_abs": med_abs(&ratio_vals)?,
        "length_ratio_max_abs": max_abs(&ratio_vals)?,
        "length_ratio_within_15pct": ratio_vals.iter().filter(|x| x.abs() <= 0.15).count(),
    }))
}

fn selection_rules(s: &Value, base: &Value) -> Result<Value, String> {
    let s1 = f64_field(s, "short_median_abs")? <= 0.10 && f64_field(s, "short_max_abs")? <= 0.20;
    let s2 = f64_field(s, "long_max_abs")? <= 0.10;
    let s3 = f64_field(s, "length_ratio_max_abs")? <= 0.15;
    let s4 = f64_field(s, "median_abs")? < f64_field(base, "median_abs")?;
    Ok(json!({"S1": s1, "S2": s2, "S3": s3, "S4": s4}))
}

fn audit_rules(s: &Value, base: &Value) -> Result<Value, String> {
    let a1 = f64_field(s, "median_abs")? < f64_field(base, "median_abs")?;
    let a2 = f64_field(s, "max_abs")? <= f64_field(base, "max_abs")?;
    let w_cur = f64_field(s, "length_ratio_within_15pct")?;
    let w_base = f64_field(base, "length_ratio_within_15pct")?;
    let m_cur = f64_field(s, "length_ratio_median_abs")?;
    let m_base = f64_field(base, "length_ratio_median_abs")?;
    let a3 = w_cur >= w_base && m_cur < m_base;
    Ok(json!({"A1": a1, "A2": a2, "A3": a3}))
}

fn run_core_api_checks() -> Result<Value, String> {
    // 1. p_ct = 0 bit-identical to run_timing_optical_scan
    let av0 = AvalancheNoise::from_prompt_crosstalk_prob(0.0, 0.0, 0.0)?;
    let events = (0..64)
        .map(|i| SensorPulseEvent {
            event_id: i,
            n_optical_photons: 32,
            n_fired_or_pe: 32,
            total_charge_pc: 32.0 * Q_PC,
            tau_rise_ns: 0.2,
            tau_fall_ns: 2.0,
        })
        .collect();
    let sensor = SensorArtifact {
        sensor_id: "tm18_chk".to_string(),
        effective_qe_or_pde: 0.5,
        operating_point: None,
        effective_gain: 1e6,
        tts_sigma_ns: 0.0,
        events,
    };
    let idx: Vec<usize> = (0..64).collect();
    let p = TimingParams {
        scint_rise_ns: 0.07,
        scint_decay_ns: 40.0,
        transit_sigma_ns: 0.03,
        sensor_rise_ns: 0.2,
        sensor_fall_ns: 2.0,
        feedback_r_ohm: 50.0,
        bandwidth_mhz: 3000.0,
        noise_rms_mv: 0.02,
        le_threshold_mv: None,
        cfd_fraction: 0.02,
        dt_ns: 0.01,
    };
    let hist = vec![(0.05, 10.0), (0.15, 20.0), (0.25, 10.0)];
    let tr = OpticalTransit::from_hist_with_width(&hist, 0.1)?;
    let mix = ArrivalMix::single(p.scint_rise_ns)?;
    let thr = [0.5, 1.5, 4.0];
    let old = run_timing_optical_scan(&sensor, &idx, "chk", &p, &tr, &thr, 101);
    let new = run_timing_sensor_scan(&sensor, &idx, "chk", &p, &tr, &mix, &av0, &thr, 101)?;
    let zero_ct_ok = av0.crosstalk_lambda.to_bits() == 0.0_f64.to_bits()
        && old.t_le_scan_ns == new.t_le_scan_ns
        && old.artifact.events == new.artifact.events;

    // 2. SensorWindow thickness 0 bit-identical to unwindowed DAVIS run
    let lyso = common_media::lyso();
    let base_req = SimRequest::new(lyso, SurfaceFinish::Polished, 1_000, 101);
    let mut req = base_req.with_davis_surface("PolishedTeflon", None)?;
    req.half_sizes = [1.0, 1.0, 1.5];
    req.pde = 1.0;
    req.max_tracks = 0;
    let opts = SimOptions {
        coupling_index: Some(1.582),
        teflon: None,
        scatter_length_mm: Some(700.0),
    };
    let r_plain = simulate_extended(&req, &opts, &SimExtras::default())?;
    let zero_win = SensorWindow::new([1.5, 1.5], 0.0, 1.52)?;
    let extras_zero = SimExtras::default().with_sensor_window(zero_win);
    let r_zero = simulate_extended(&req, &opts, &extras_zero)?;
    let zero_win_ok = r_zero.edge_lost == 0
        && r_plain.sim.detected == r_zero.sim.detected
        && r_plain.sim.lce.to_bits() == r_zero.sim.lce.to_bits()
        && r_plain.sim.transit_hist == r_zero.sim.transit_hist;

    // 3. LGSO non-LSO/LYSO scope warning + missing dataset explicit Err
    let lgso = Medium::new("LGSO:Ce", MediumType::Scintillator, N_CRYSTAL)
        .with_absorption_length(300_000.0);
    let mut req_lgso = SimRequest::new(lgso, SurfaceFinish::Polished, 400, 7)
        .with_davis_surface("PolishedTeflon", None)?;
    req_lgso.half_sizes = [1.0, 1.0, 1.5];
    req_lgso.pde = 1.0;
    req_lgso.max_tracks = 0;
    let r_lgso = simulate_extended(&req_lgso, &opts, &SimExtras::default())?;
    let scope_warn_ok = r_lgso.sim.warnings.iter().any(|w| w.contains("LSO/LYSO"));

    let missing_req = req.with_davis_surface("PolishedTeflon", Some("__missing_davis_tm18__"))?;
    let missing_err_ok = simulate_extended(&missing_req, &opts, &SimExtras::default()).is_err();

    let all_ok = zero_ct_ok && zero_win_ok && scope_warn_ok && missing_err_ok;
    if !all_ok {
        return Err(format!(
            "core API check failed: zero_ct={zero_ct_ok} zero_win={zero_win_ok} \
             scope_warn={scope_warn_ok} missing_err={missing_err_ok}"
        ));
    }
    Ok(json!({
        "zero_crosstalk_bit_identical": zero_ct_ok,
        "zero_window_bit_identical": zero_win_ok,
        "non_lyso_scope_warning_emitted": scope_warn_ok,
        "missing_realsurface_explicit_err": missing_err_ok,
        "all_ok": all_ok,
    }))
}

fn filter_devs(
    devs_by_cond: &DevByCond<'_>,
    cond: &str,
    keep: impl Fn(&str) -> bool,
) -> Result<Vec<(String, f64)>, String> {
    let rows = devs_by_cond
        .get(cond)
        .ok_or_else(|| format!("missing scores for '{cond}'"))?;
    Ok(rows
        .iter()
        .filter(|(_, ds, _)| keep(ds))
        .map(|(id, _, d)| (id.clone(), *d))
        .collect())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        return Err(format!("tm18_posthoc takes no arguments, got {args:?}"));
    }
    let root = workspace_root();
    let checks = run_core_api_checks()?;
    let (shared, pts) = load_inputs(&root)?;

    let mut optics_cache: HashMap<String, OpticsTable> = HashMap::new();
    let mut point_rows = Vec::with_capacity(pts.len());
    let mut scope_warnings = BTreeSet::new();
    let mut devs_by_cond: DevByCond<'_> = HashMap::new();
    for &cond in &CONDITIONS {
        devs_by_cond.insert(cond, Vec::with_capacity(pts.len()));
    }

    for pt in &pts {
        let mut cond_map = Map::new();
        for &cond in &CONDITIONS {
            let job = job_for_condition(&shared, pt, cond)?;
            load_or_run_optics(&root, &job, PHOTONS_PER_SLICE, &mut optics_cache)?;
            let table = optics_cache
                .get(&job.key)
                .ok_or_else(|| format!("missing cached optics '{}'", job.key))?;
            for w in &table.warnings {
                scope_warnings.insert(w.clone());
            }
            let p_ct = p_ct_for_condition(pt, cond)?;
            let ev = evaluate_point(&shared, pt, table, p_ct, EVENTS_PER_SET)?;
            let rel_dev = ev.ctr_ps / pt.measured_ps - 1.0;
            println!(
                "{} [{cond}]: {:.2} ps vs {:.0} ps ({:+.1}%) pe={:.0} lce={:.4}",
                pt.id,
                ev.ctr_ps,
                pt.measured_ps,
                100.0 * rel_dev,
                ev.mean_pe,
                table.mean_lce
            );
            if let Some(vec_ref) = devs_by_cond.get_mut(cond) {
                vec_ref.push((pt.id.clone(), pt.dataset, rel_dev));
            }
            cond_map.insert(
                cond.to_string(),
                json!({
                    "ctr_ps": ev.ctr_ps,
                    "rel_dev": rel_dev,
                    "thr_spe": ev.thr_spe,
                    "mean_pe": ev.mean_pe,
                    "mean_lce": table.mean_lce,
                    "mean_edge_lost": table.mean_edge_lost,
                    "p_ct": ev.p_ct,
                    "crosstalk_lambda": ev.crosstalk_lambda,
                    "window_thickness_mm": job.sensor.map(|s| s.thickness_mm),
                    "window_n": job.sensor.map(|s| s.refractive_index),
                    "optics_key": job.key,
                    "optics_warnings": table.warnings,
                }),
            );
        }
        point_rows.push(json!({
            "id": pt.id,
            "dataset": pt.dataset,
            "crystal": pt.crystal_name,
            "length_mm": 2.0 * pt.half[2],
            "measured_ps": pt.measured_ps,
            "locked_blind_centre_ps": pt.locked_centre_ps,
            "locked_blind_rel_dev": pt.locked_rel_dev,
            "conditions": cond_map,
        }));
    }

    let sel_pairs = [("P11", "P10"), ("S3", "S2")];
    let aud_pairs = [
        ("A20", "A3"),
        ("B20", "B3"),
        ("C20", "C3"),
        ("D20", "D3"),
        ("E20", "E3"),
    ];
    let all_pairs = [
        ("P11", "P10"),
        ("S3", "S2"),
        ("A20", "A3"),
        ("B20", "B3"),
        ("C20", "C3"),
        ("D20", "D3"),
        ("E20", "E3"),
    ];

    let is_sel = |ds: &str| ds == "KS.1" || ds == "KS.4";
    let base_sel_devs = filter_devs(&devs_by_cond, "baseline_published", is_sel)?;
    let base_aud_devs = filter_devs(&devs_by_cond, "baseline_published", |ds| ds == "KS.6")?;
    let base_sel = score_subset(&base_sel_devs, &sel_pairs)?;
    let base_aud = score_subset(&base_aud_devs, &aud_pairs)?;

    let mut summary_by_cond = Map::new();
    for &cond in &CONDITIONS {
        let d_ks1 = filter_devs(&devs_by_cond, cond, |ds| ds == "KS.1")?;
        let d_ks4 = filter_devs(&devs_by_cond, cond, |ds| ds == "KS.4")?;
        let d_ks6 = filter_devs(&devs_by_cond, cond, |ds| ds == "KS.6")?;
        let d_sel = filter_devs(&devs_by_cond, cond, is_sel)?;
        let d_all = filter_devs(&devs_by_cond, cond, |_| true)?;
        let ks1 = score_subset(&d_ks1, &[("P11", "P10")])?;
        let ks4 = score_subset(&d_ks4, &[("S3", "S2")])?;
        let ks6 = score_subset(&d_ks6, &aud_pairs)?;
        let sel = score_subset(&d_sel, &sel_pairs)?;
        let all24 = score_subset(&d_all, &all_pairs)?;
        let s_rules = selection_rules(&sel, &base_sel)?;
        let a_rules = audit_rules(&ks6, &base_aud)?;
        let sourced = cond != "core_davis_polished_window_diag";
        summary_by_cond.insert(
            cond.to_string(),
            json!({
                "sourced": sourced,
                "KS.1": ks1,
                "KS.4": ks4,
                "KS.6": ks6,
                "selection_ks1_ks4": sel,
                "selection_rules_vs_baseline": s_rules,
                "audit_rules_vs_baseline": a_rules,
                "all_24_points": all24,
            }),
        );
    }

    let doc = json!({
        "task": "TM.18",
        "post_hoc": true,
        "status": "POST-HOC kiyaslama (dogrulama degildir; KS.1, KS.4 ve KS.6 FAIL kalir)",
        "core_apis_only": true,
        "free_tuned_parameters": false,
        "apis_used": [
            "df_optics::SimRequest::with_davis_surface",
            "df_optics::SimExtras::with_sensor_window",
            "df_optics::SensorWindow::new",
            "df_optics::simulate_extended",
            "df_engine_lod0::timing::AvalancheNoise::from_prompt_crosstalk_prob",
            "df_engine_lod0::timing::run_timing_sensor_scan",
            "df_engine_lod0::timing::ArrivalMix",
            "df_engine_lod0::timing::OpticalTransit::from_hist_with_width",
            "df_engine_lod0::timing::spread",
            "df_engine_lod0::doi::{sample_depth_mm, depth_slice, flight_ns}"
        ],
        "conditions_meta": {
            "baseline_published": {
                "sourced": true,
                "description": "TM.12 published ContactWrap (R=0.98, n=1.37, sigma=0.5 deg) + P_CT=0 via core APIs",
            },
            "core_davis_polished_sourced": {
                "sourced": true,
                "description": "Geant4 RealSurface 2.2 PolishedTeflon (with_davis_surface) + primary-sourced P_CT (KS.4=0.337625, KS.1/KS.6=0) + P7 resin n=1.42; no window thickness assumption",
            },
            "core_davis_polished_window_diag": {
                "sourced": false,
                "diagnostic_only": true,
                "window_thickness_mm": shared.diag_window_thickness_mm,
                "description": "TANI/VARSAYIM: Geant4 RealSurface 2.2 PolishedTeflon + manufacturer-index SensorWindow (t=0.20 mm VARSAYIM) + primary-sourced P_CT",
            },
        },
        "events_per_set": EVENTS_PER_SET,
        "photons_per_slice": PHOTONS_PER_SLICE,
        "thresholds_spe": shared.thresholds_spe,
        "checks": checks,
        "scope_warnings": scope_warnings.into_iter().collect::<Vec<String>>(),
        "summary": summary_by_cond,
        "points": point_rows,
    });

    write_json(&root, OUTPUT_JSON, &doc)?;
    println!("wrote {OUTPUT_JSON}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tm18_posthoc error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_all_24_points_and_valid_crosstalk_specs() -> Result<(), String> {
        let root = workspace_root();
        let (shared, pts) = load_inputs(&root)?;
        assert_eq!(pts.len(), 24);
        assert_eq!(pts.iter().filter(|p| p.dataset == "KS.1").count(), 11);
        assert_eq!(pts.iter().filter(|p| p.dataset == "KS.4").count(), 3);
        assert_eq!(pts.iter().filter(|p| p.dataset == "KS.6").count(), 10);
        assert!(!shared.thresholds_spe.is_empty());
        for pt in &pts {
            assert!(pt.measured_ps > 0.0);
            let av = AvalancheNoise::from_prompt_crosstalk_prob(pt.sourced_p_ct, 0.0, 0.0)?;
            assert!((av.prompt_crosstalk_prob() - pt.sourced_p_ct).abs() < 1e-12);
            for &cond in &CONDITIONS {
                let job = job_for_condition(&shared, pt, cond)?;
                assert!(!job.key.is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn core_apis_checks_and_mini_end_to_end_pipeline() -> Result<(), String> {
        if df_optics::resolve_realsurface_dir(None).is_none() {
            eprintln!("RealSurface 2.2 not installed: not measured");
            return Ok(());
        }
        let chk = run_core_api_checks()?;
        assert_eq!(chk["all_ok"], json!(true));

        let root = workspace_root();
        let (shared, pts) = load_inputs(&root)?;
        let s1 = pts
            .iter()
            .find(|p| p.id == "S1")
            .ok_or_else(|| "missing S1".to_string())?;
        let job = job_for_condition(&shared, s1, "core_davis_polished_window_diag")?;
        let (table, _) = job.run_table(900)?;
        assert!(table.mean_lce > 0.0 && table.mean_lce < 1.0);
        assert!(
            table.warnings.iter().any(|w| w.contains("LSO/LYSO")),
            "expected LGSO scope warning, got {:?}",
            table.warnings
        );
        let ev = evaluate_point(&shared, s1, &table, s1.sourced_p_ct, 40)?;
        assert!(ev.ctr_ps.is_finite() && ev.ctr_ps > 0.0);
        assert!(ev.crosstalk_lambda > 0.4 && ev.crosstalk_lambda < 0.42);
        Ok(())
    }

    #[test]
    fn scoring_and_gates_enforce_exact_boundaries() -> Result<(), String> {
        let devs = vec![
            ("P10".to_string(), -0.05),
            ("P11".to_string(), 0.05),
            ("S2".to_string(), 0.0),
            ("S3".to_string(), 0.05),
        ];
        let sc = score_subset(&devs, &[("P11", "P10"), ("S3", "S2")])?;
        assert!((f64_field(&sc, "median_abs")? - 0.05).abs() < 1e-12);
        assert!((f64_field(&sc, "long_max_abs")? - 0.05).abs() < 1e-12);
        let ratio_p = f64_field(&sc["length_ratio_dev"], "P11/P10")?;
        assert!((ratio_p - (1.05 / 0.95 - 1.0)).abs() < 1e-12);
        assert_eq!(sc["length_ratio_within_15pct"], json!(2));

        let base_sel = json!({"median_abs": 0.10});
        let r_sel = selection_rules(&sc, &base_sel)?;
        assert_eq!(
            r_sel,
            json!({"S1": true, "S2": true, "S3": true, "S4": true})
        );

        let base_aud = json!({
            "median_abs": 0.06,
            "max_abs": 0.05,
            "length_ratio_within_15pct": 1,
            "length_ratio_median_abs": 0.10,
        });
        let r_aud = audit_rules(&sc, &base_aud)?;
        assert_eq!(r_aud, json!({"A1": true, "A2": true, "A3": true}));
        Ok(())
    }
}
