//! KS.9 (fourth blind forecast, step 1): CTR prediction lock for 8 primary points (`M1`-`M4`,
//! `M6`-`M9`) and 1 secondary point (`M5`, missing FastIC+ inputs, excluded from K1-K4).
//!
//! Frozen TM.18/TM.19 core library sources (`crates/df-optics/src`, `crates/df-engine-lod0/src`)
//! are untouched. Uses:
//! - Precomputed optical tables (`target/ks9/*.json`) from `ks9_lce` (TM.12 `ContactWrap` +
//!   Merzi 2023 `200 um` glass window `n = 1.52` + Meltmount `n = 1.582`),
//! - `df_engine_lod0::timing::AvalancheNoise::from_prompt_crosstalk_prob` with Merzi 2023 `P_CT`,
//! - `df_optics::cherenkov::CherenkovRadiator::lyso` first-principles Frank-Tamm Cherenkov yield
//!   (zero free parameters; Cherenkov-off sensitivity recorded as informational field only),
//! - FastIC+ timing jitter budget without double counting (`FWHM_PJ` as `sptr_fwhm_ps`,
//!   `noise_rms_mv = 0.0`, and quadrature `sqrt(2) * FWHM_syst_gamma`).
//!
//! Centres run directly via the frozen `df_engine_lod0::timing::run_timing_sensor_scan`.
//! Correlated hierarchical uncertainty draws run via a Poisson-thinned causal early waveform
//! verified against `run_timing_sensor_scan` (with automatic full-horizon fallback).
//!
//! Measured CTR values do not exist here and are never read or compared; status stays
//! `MÜHÜR AÇILMADI`. Writes `validation/ks9/predictions_ks9.json`.
//!
//!   cargo run --release -p df-optics --example ks9_lce
//!   cargo run --release -p df-engine-lod0 --example ks9_ctr

use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use df_optics::cherenkov::{
    electron_beta, CherenkovRadiator, DEFAULT_LYSO_LAMBDA_MAX_NM, DEFAULT_LYSO_LAMBDA_MIN_NM,
};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::{hash_map::Entry, HashMap};
use std::f64::consts::{PI, SQRT_2};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche \[pC\] at gain 1e6; cancels out because thresholds are relative to SPE.
const Q_PC: f64 = 1.0e6 * 1.602e-19 * 1.0e12;
const BIN_NS: f64 = 0.001;
/// Causal early waveform horizon \[ns\] for fast leading-edge crossing during uncertainty draws.
const EARLY_NS: f64 = 8.0;
/// Safety margin \[ns\] beyond `EARLY_NS` for Poisson thinning (`> 18 sigma` below max SPTR tail).
const EARLY_MARGIN_NS: f64 = 1.0;

const SEALED_SHA256: &str = "712142cf53132f1f05bf13da02160454376c6ef30944f164bf54a0d24c912798";
const FROZEN_COMMIT_FALLBACK: &str = "1718ab04f5c2";
const SEALED_STATUS: &str = "MÜHÜR AÇILMADI";

const CRITERIA_REL: &str = "validation/ks9/criteria_ks9.json";
const OPTICS_SUMMARY_REL: &str = "validation/ks9/optics_summary_ks9.json";
const PREDICTIONS_REL: &str = "validation/ks9/predictions_ks9.json";
const TM4_REL: &str = "validation/tm4/criteria_tm4.json";
const XCOM_REL: &str = "validation/tm8/xcom_lyso.json";
const LYSO_EM_CSV: &str = "library/scintillators/lyso_ce/tables/emission_spectrum.csv";
const NUV_PDE_CSV: &str = "library/sensors/broadcom_afbr_s4n44p014m/tables/pde_vs_wavelength.csv";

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

fn f64_pair(v: &Value, key: &str) -> Result<[f64; 2], String> {
    let vals = f64_list(&v[key])?;
    if vals.len() != 2 || vals[0] > vals[1] {
        return Err(format!("invalid [lo, hi] pair '{key}': {vals:?}"));
    }
    Ok([vals[0], vals[1]])
}

/// SplitMix64 finalizer over two words (matches TM.10 / KS.6 / TM.18 / TM.19).
fn mix64(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Deterministic FNV-1a 64-bit hash for correlation layer names.
fn tag64(s: &str) -> u64 {
    s.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
    })
}

fn layer_rng(base_seed: u64, layer: &str, draw_idx: u64) -> Rng {
    Rng::new(mix64(mix64(base_seed, tag64(layer)), draw_idx))
}

/// Single-detector FastIC+ system timing floor after subtracting laser FWHM (`28 ps`).
fn fwhm_syst_gamma_1det_ps(fwhm_syst_ps: f64, fwhm_laser_ps: f64) -> f64 {
    let diff_sq = fwhm_syst_ps * fwhm_syst_ps - fwhm_laser_ps * fwhm_laser_ps;
    diff_sq.max(0.0).sqrt()
}

/// Two-detector quadrature system contribution to coincidence CTR.
fn fwhm_syst_gamma_coinc_ps(fwhm_syst_ps: f64, fwhm_laser_ps: f64) -> f64 {
    SQRT_2 * fwhm_syst_gamma_1det_ps(fwhm_syst_ps, fwhm_laser_ps)
}

/// Piecewise-linear two-column CSV spectral curve (`wavelength_nm,value`).
#[derive(Clone, Debug)]
struct SpectralCurve {
    pts: Vec<(f64, f64)>,
}

impl SpectralCurve {
    fn from_csv(root: &Path, rel: &str) -> Result<Self, String> {
        let path = root.join(rel);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("failed to read '{rel}': {e}"))?;
        let mut pts = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.split(',');
            let (Some(a), Some(b)) = (parts.next(), parts.next()) else {
                continue;
            };
            let (Ok(wl), Ok(val)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) else {
                continue;
            };
            if wl.is_finite() && val.is_finite() && wl > 0.0 && val >= 0.0 {
                pts.push((wl, val));
            }
        }
        if pts.len() < 2 {
            return Err(format!("spectral CSV '{rel}' has fewer than 2 valid rows"));
        }
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(Self { pts })
    }

    fn eval(&self, wl_nm: f64) -> f64 {
        if wl_nm <= self.pts[0].0 {
            return self.pts[0].1;
        }
        let last = self.pts.len() - 1;
        if wl_nm >= self.pts[last].0 {
            return self.pts[last].1;
        }
        let hi = self.pts.partition_point(|&(w, _)| w < wl_nm).max(1);
        let lo = hi - 1;
        let t = (wl_nm - self.pts[lo].0) / (self.pts[hi].0 - self.pts[lo].0);
        self.pts[lo].1 + t * (self.pts[hi].1 - self.pts[lo].1)
    }

    fn weighted_average(&self, other: impl Fn(f64) -> f64) -> f64 {
        let mut num = 0.0;
        let mut den = 0.0;
        for w in self.pts.windows(2) {
            let (wl0, y0) = w[0];
            let (wl1, y1) = w[1];
            let dw = wl1 - wl0;
            num += 0.5 * dw * (y0 * other(wl0) + y1 * other(wl1));
            den += 0.5 * dw * (y0 + y1);
        }
        if den <= 0.0 {
            0.0
        } else {
            num / den
        }
    }
}

/// Local empirical optical-transit sampler matching `df_engine_lod0::timing::OpticalTransit`.
#[derive(Clone)]
struct LocalTransit {
    centers_ns: Vec<f64>,
    cdf: Vec<f64>,
    width_ns: f64,
}

impl LocalTransit {
    fn from_hist(hist: &[(f64, f64)], width_ns: f64) -> Result<Self, String> {
        if hist.is_empty() {
            return Err("empty transit histogram".to_string());
        }
        let centers_ns: Vec<f64> = hist.iter().map(|h| h.0).collect();
        let mut cdf = Vec::with_capacity(hist.len());
        let mut acc = 0.0;
        for &(_, c) in hist {
            if !c.is_finite() || c < 0.0 {
                return Err(format!("invalid histogram count {c}"));
            }
            acc += c;
            cdf.push(acc);
        }
        if acc <= 0.0 {
            return Err("transit histogram total count is zero".to_string());
        }
        for v in &mut cdf {
            *v = (*v / acc).min(1.0);
        }
        if let Some(last) = cdf.last_mut() {
            *last = 1.0;
        }
        Ok(Self {
            centers_ns,
            cdf,
            width_ns,
        })
    }

    fn max_ns(&self) -> f64 {
        self.centers_ns
            .last()
            .map_or(0.0, |c| c + 0.5 * self.width_ns)
    }

    fn sample(&self, rng: &mut Rng) -> f64 {
        let u = rng.next_f64();
        let last = self.cdf.len() - 1;
        let idx = self.cdf.partition_point(|&c| c <= u).min(last);
        (self.centers_ns[idx] - 0.5 * self.width_ns + rng.next_f64() * self.width_ns).max(0.0)
    }
}

struct OpticsSlice {
    lce: f64,
    edge_lost: f64,
    transit: OpticalTransit,
    local_transit: LocalTransit,
}

struct OpticsTable {
    slices: Vec<OpticsSlice>,
    length_mm: f64,
    mean_lce: f64,
    mean_edge_lost: f64,
}

fn load_optics_table(root: &Path, geom_key: &str, length_mm: f64) -> Result<OpticsTable, String> {
    let rel = format!("target/ks9/{geom_key}.json");
    let doc = read_json(root, &rel)
        .map_err(|e| format!("{e} (run `cargo run --release -p df-optics --example ks9_lce`)"))?;
    let arr = doc
        .get("slices")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing slices array in '{rel}'"))?;
    if arr.is_empty() {
        return Err(format!("empty slices array in '{rel}'"));
    }
    let mut slices = Vec::with_capacity(arr.len());
    for s in arr {
        let lce = f64_field(s, "lce")?;
        let edge_lost = f64_field(s, "edge_lost")?;
        let hist_arr = s
            .get("transit_hist")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("missing transit_hist in '{rel}'"))?;
        let mut hist = Vec::with_capacity(hist_arr.len());
        for b in hist_arr {
            let pair = b
                .as_array()
                .ok_or_else(|| format!("invalid transit_hist entry in '{rel}'"))?;
            let t = pair
                .first()
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite())
                .ok_or_else(|| format!("invalid transit_hist time in '{rel}'"))?;
            let c = pair
                .get(1)
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite() && *x >= 0.0)
                .ok_or_else(|| format!("invalid transit_hist count in '{rel}'"))?;
            hist.push((t, c));
        }
        let transit = OpticalTransit::from_hist_with_width(&hist, BIN_NS)?;
        let local_transit = LocalTransit::from_hist(&hist, BIN_NS)?;
        slices.push(OpticsSlice {
            lce,
            edge_lost,
            transit,
            local_transit,
        });
    }
    let n = slices.len() as f64;
    let mean_lce = slices.iter().map(|s| s.lce).sum::<f64>() / n;
    let mean_edge_lost = slices.iter().map(|s| s.edge_lost).sum::<f64>() / n;
    Ok(OpticsTable {
        slices,
        length_mm,
        mean_lce,
        mean_edge_lost,
    })
}

/// Exact replica of `df_engine_lod0::timing::Chain` for causal early leading-edge waveforms.
struct LocalChain {
    dt: f64,
    n: usize,
    a_f: f64,
    a_r: f64,
    norm: f64,
    alpha: f64,
    r_ohm: f64,
}

impl LocalChain {
    fn new(p: &TimingParams, horizon_ns: f64) -> Self {
        let dt = p.dt_ns.max(1.0e-4);
        let mut tf = p.sensor_fall_ns.max(1.0e-3);
        let tr = p.sensor_rise_ns.max(1.0e-3);
        if (tf - tr).abs() < 1.0e-6 * tf {
            tf *= 1.0 + 1.0e-4;
        }
        let tau_e = 1.0e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
        let alpha = dt / (tau_e + dt);
        Self {
            dt,
            n: (horizon_ns / dt).ceil() as usize + 1,
            a_f: (-dt / tf).exp(),
            a_r: (-dt / tr).exp(),
            norm: 1.0 / (tf - tr),
            alpha,
            r_ohm: p.feedback_r_ohm,
        }
    }

    fn waveform_noiseless(&self, times: &[f64], q_c: f64, buf: &mut Vec<f64>) {
        buf.clear();
        buf.resize(self.n, 0.0);
        for &t in times {
            let x = t / self.dt;
            if x < 0.0 || x >= (self.n - 1) as f64 {
                continue;
            }
            let i = x as usize;
            let w = x - i as f64;
            buf[i] += 1.0 - w;
            buf[i + 1] += w;
        }
        let k = q_c * self.norm * 1.0e9 * self.r_ohm * 1.0e3;
        let (mut yf, mut yr, mut v) = (0.0, 0.0, 0.0);
        for s in buf.iter_mut() {
            yf = self.a_f * yf + *s;
            yr = self.a_r * yr + *s;
            v += self.alpha * (k * (yf - yr) - v);
            *s = v;
        }
    }
}

fn crossing(v: &[f64], level: f64, dt: f64) -> Option<f64> {
    let i = v.iter().position(|&x| x >= level)?;
    if i == 0 {
        return Some(0.0);
    }
    let (a, b) = (v[i - 1], v[i]);
    Some(((i - 1) as f64 + (level - a) / (b - a)) * dt)
}

fn extend_crosstalk(rng: &mut Rng, lambda: f64, times: &mut Vec<f64>) {
    if lambda <= 0.0 {
        return;
    }
    let mut i = 0;
    while i < times.len() {
        let t = times[i];
        for _ in 0..rng.next_poisson(lambda) {
            times.push(t);
        }
        i += 1;
    }
}

#[derive(Clone, Debug)]
struct CherenkovPhysics {
    electron_energy_kev: f64,
    initial_beta: f64,
    mean_photons: f64,
    active_track_mm: f64,
    mean_wavelength_nm: f64,
    mean_cos_theta_c: f64,
    scint_pde_ratio: f64,
    cher_pde_ratio: f64,
    provenance: String,
}

fn compute_cherenkov_physics(root: &Path) -> Result<CherenkovPhysics, String> {
    let lyso_rad = CherenkovRadiator::lyso();
    let t_pe = lyso_rad.photoelectron_511kev()?;
    let beta = electron_beta(t_pe)?;
    let spec = lyso_rad.csda_yield(
        t_pe,
        DEFAULT_LYSO_LAMBDA_MIN_NM,
        DEFAULT_LYSO_LAMBDA_MAX_NM,
        64,
    )?;
    let lyso_em = SpectralCurve::from_csv(root, LYSO_EM_CSV)?;
    let pde_curve = SpectralCurve::from_csv(root, NUV_PDE_CSV)?;
    let pde_420 = pde_curve.eval(420.0);
    if !pde_420.is_finite() || pde_420 <= 0.0 {
        return Err("invalid reference PDE(420 nm) in spectral CSV".to_string());
    }
    let rel_pde = |wl: f64| (pde_curve.eval(wl) / pde_420).clamp(0.0, 2.0);
    let scint_pde_ratio = lyso_em.weighted_average(rel_pde);
    let cher_pde_ratio = spec.weighted_pde(rel_pde);

    Ok(CherenkovPhysics {
        electron_energy_kev: t_pe,
        initial_beta: beta,
        mean_photons: spec.mean_photons,
        active_track_mm: spec.active_track_mm,
        mean_wavelength_nm: spec.mean_wavelength_nm.unwrap_or(0.0),
        mean_cos_theta_c: spec.mean_cos_theta_c.unwrap_or(0.0),
        scint_pde_ratio,
        cher_pde_ratio,
        provenance: lyso_rad.provenance,
    })
}

#[derive(Clone, Debug)]
struct SharedFixed {
    energy_mev: f64,
    sensor_rise_nom_ns: f64,
    sensor_rise_range_ns: [f64; 2],
    sensor_fall_ns: f64,
    feedback_r_ohm: f64,
    bandwidth_mhz: f64,
    cfd_fraction: f64,
    dt_ns: f64,
    fwhm_laser_ps: f64,
    thresholds_spe: Vec<f64>,
    cher_rel_sigma: f64,
    lce_rel_sigma: f64,
    disc_len_ln_sigma: f64,
    disc_pt_ln_sigma: f64,
    seed: u64,
    n_draws: usize,
    events_centre: usize,
    events_cher_off: usize,
    events_per_draw: usize,
    cher: CherenkovPhysics,
}

#[derive(Clone, Debug)]
struct CrystalSpec {
    name: String,
    ly_ph_per_mev: f64,
    ly_rel_sigma: f64,
    tau_d_ns: f64,
    tau_d_rel_sigma: f64,
    tau_r_ps: f64,
    tau_r_range_ps: [f64; 2],
    mu_mm: f64,
}

#[derive(Clone, Debug)]
struct SipmSpec {
    name: String,
    pde_420nm: f64,
    pde_rel_sigma: f64,
    p_ct: f64,
    p_ct_range: [f64; 2],
    fwhm_pj_ps: f64,
    fwhm_pj_sigma_ps: f64,
    fwhm_syst_ps: f64,
    fwhm_syst_sigma_ps: f64,
}

#[derive(Clone, Debug)]
struct PointSpec {
    id: String,
    role: String,
    in_criteria: bool,
    status_note: Option<String>,
    crystal_key: String,
    sipm_key: String,
    geom_key: String,
    dimensions_mm: Vec<f64>,
    length_group: String,
    crystal: CrystalSpec,
    sipm: SipmSpec,
}

fn find_point<'a>(points: &'a [PointSpec], id: &str) -> Result<&'a PointSpec, String> {
    points
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("missing point '{id}'"))
}

#[derive(Clone, Debug)]
struct EvalCfg {
    ly: f64,
    tau_d_ns: f64,
    tau_r_ns: f64,
    mu_mm: f64,
    pde_scint: f64,
    pde_cher: f64,
    p_ct: f64,
    fwhm_pj_ps: f64,
    fwhm_syst_ps: f64,
    sensor_rise_ns: f64,
    lce_scale: f64,
    cher_mean_photons: f64,
}

impl EvalCfg {
    fn nominal(pt: &PointSpec, shared: &SharedFixed, cherenkov_on: bool) -> Self {
        let pde_scint = (pt.sipm.pde_420nm * shared.cher.scint_pde_ratio).clamp(0.0, 1.0);
        let pde_cher = (pt.sipm.pde_420nm * shared.cher.cher_pde_ratio).clamp(0.0, 1.0);
        let cher_mean_photons = if cherenkov_on {
            shared.cher.mean_photons
        } else {
            0.0
        };
        Self {
            ly: pt.crystal.ly_ph_per_mev,
            tau_d_ns: pt.crystal.tau_d_ns,
            tau_r_ns: pt.crystal.tau_r_ps * 1.0e-3,
            mu_mm: pt.crystal.mu_mm,
            pde_scint,
            pde_cher,
            p_ct: pt.sipm.p_ct,
            fwhm_pj_ps: pt.sipm.fwhm_pj_ps,
            fwhm_syst_ps: pt.sipm.fwhm_syst_ps,
            sensor_rise_ns: shared.sensor_rise_nom_ns,
            lce_scale: 1.0,
            cher_mean_photons,
        }
    }

    fn timing_params(&self, shared: &SharedFixed) -> TimingParams {
        TimingParams {
            scint_rise_ns: self.tau_r_ns,
            scint_decay_ns: self.tau_d_ns,
            transit_sigma_ns: self.fwhm_pj_ps * 1.0e-3 / FWHM_PER_SIGMA,
            sensor_rise_ns: self.sensor_rise_ns,
            sensor_fall_ns: shared.sensor_fall_ns,
            feedback_r_ohm: shared.feedback_r_ohm,
            bandwidth_mhz: shared.bandwidth_mhz,
            noise_rms_mv: 0.0,
            le_threshold_mv: None,
            cfd_fraction: shared.cfd_fraction,
            dt_ns: shared.dt_ns,
        }
    }

    fn prompt_fraction(&self, shared: &SharedFixed) -> (f64, f64, f64) {
        let scint_unit = shared.energy_mev * self.ly * self.pde_scint;
        let cher_unit = self.cher_mean_photons * self.pde_cher;
        let tot = scint_unit + cher_unit;
        let frac = if tot > 0.0 { cher_unit / tot } else { 0.0 };
        (scint_unit, cher_unit, frac)
    }
}

/// Correlated hierarchical uncertainty draw for point `pt` at index `draw_idx`.
fn draw_cfg(pt: &PointSpec, shared: &SharedFixed, draw_idx: u64) -> (EvalCfg, f64) {
    let mut r_all = layer_rng(shared.seed, "all_points", draw_idx);
    let sr_lo = shared.sensor_rise_range_ns[0];
    let sr_hi = shared.sensor_rise_range_ns[1];
    let sensor_rise_ns = sr_lo + (sr_hi - sr_lo) * r_all.next_f64();
    let cher_factor = (1.0 + shared.cher_rel_sigma * r_all.next_normal(0.0, 1.0)).clamp(0.4, 1.6);

    let mut r_cr = layer_rng(
        shared.seed,
        &format!("crystal:{}", pt.crystal_key),
        draw_idx,
    );
    let ly_scale = 1.0 + pt.crystal.ly_rel_sigma * r_cr.next_normal(0.0, 1.0);
    let ly = (pt.crystal.ly_ph_per_mev * ly_scale).max(0.5 * pt.crystal.ly_ph_per_mev);
    let tr_lo = pt.crystal.tau_r_range_ps[0];
    let tr_hi = pt.crystal.tau_r_range_ps[1];
    let tau_r_ns = (tr_lo + (tr_hi - tr_lo) * r_cr.next_f64()) * 1.0e-3;
    let td_scale = 1.0 + pt.crystal.tau_d_rel_sigma * r_cr.next_normal(0.0, 1.0);
    let tau_d_ns = (pt.crystal.tau_d_ns * td_scale).max(5.0);

    let mut r_len = layer_rng(
        shared.seed,
        &format!("length:{}", pt.length_group),
        draw_idx,
    );
    let lce_scale = (1.0 + shared.lce_rel_sigma * r_len.next_normal(0.0, 1.0)).clamp(0.6, 1.4);
    let ln_disc_len = shared.disc_len_ln_sigma * r_len.next_normal(0.0, 1.0);

    let mut r_sipm = layer_rng(shared.seed, &format!("sipm:{}", pt.sipm_key), draw_idx);
    let pde_scale = 1.0 + pt.sipm.pde_rel_sigma * r_sipm.next_normal(0.0, 1.0);
    let pde_420 = (pt.sipm.pde_420nm * pde_scale).clamp(0.10, 0.95);
    let ct_lo = pt.sipm.p_ct_range[0];
    let ct_hi = pt.sipm.p_ct_range[1];
    let p_ct = (ct_lo + (ct_hi - ct_lo) * r_sipm.next_f64()).clamp(0.0, 0.50);
    let pj_shift = pt.sipm.fwhm_pj_sigma_ps * r_sipm.next_normal(0.0, 1.0);
    let fwhm_pj_ps = (pt.sipm.fwhm_pj_ps + pj_shift).max(20.0);
    let syst_shift = pt.sipm.fwhm_syst_sigma_ps * r_sipm.next_normal(0.0, 1.0);
    let fwhm_syst_ps = (pt.sipm.fwhm_syst_ps + syst_shift).max(shared.fwhm_laser_ps + 1.0);

    let mut r_pt = layer_rng(shared.seed, &format!("point:{}", pt.id), draw_idx);
    let ln_disc_pt = shared.disc_pt_ln_sigma * r_pt.next_normal(0.0, 1.0);

    let cfg = EvalCfg {
        ly,
        tau_d_ns,
        tau_r_ns,
        mu_mm: pt.crystal.mu_mm,
        pde_scint: (pde_420 * shared.cher.scint_pde_ratio).clamp(0.0, 1.0),
        pde_cher: (pde_420 * shared.cher.cher_pde_ratio).clamp(0.0, 1.0),
        p_ct,
        fwhm_pj_ps,
        fwhm_syst_ps,
        sensor_rise_ns,
        lce_scale,
        cher_mean_photons: shared.cher.mean_photons * cher_factor,
    };
    (cfg, (ln_disc_len + ln_disc_pt).exp())
}

struct StampsSummary {
    by_thr: Vec<Vec<f64>>,
    mean_pe_total: f64,
    mean_pe_scint: f64,
    mean_pe_cher: f64,
    fallback_events: usize,
}

/// Pure frozen core `run_timing_sensor_scan` across depth slices (used for ALL centre evaluations).
fn run_stamps_library(
    cfg: &EvalCfg,
    table: &OpticsTable,
    shared: &SharedFixed,
    events: usize,
    seed: u64,
) -> Result<StampsSummary, String> {
    let av = AvalancheNoise::from_prompt_crosstalk_prob(cfg.p_ct, 0.0, 0.0)?;
    let (scint_unit, cher_unit, prompt_frac) = cfg.prompt_fraction(shared);
    let total_unit = scint_unit + cher_unit;
    let mix = ArrivalMix::new(vec![(cfg.tau_r_ns, 1.0)], prompt_frac)?;
    let params = cfg.timing_params(shared);
    let n_slices = table.slices.len();

    let mut rng = Rng::new(mix64(seed, 0));
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); n_slices];
    let mut sum_tot = 0.0;
    let mut sum_scint_exp = 0.0;
    let mut sum_cher_exp = 0.0;
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), cfg.mu_mm, table.length_mm);
        let k = depth_slice(d, table.length_mm, n_slices);
        let lce_eff = table.slices[k].lce * cfg.lce_scale;
        let n_tot = rng.next_poisson(lce_eff * total_unit);
        sum_tot += n_tot as f64;
        sum_scint_exp += lce_eff * scint_unit;
        sum_cher_exp += lce_eff * cher_unit;
        by_slice[k].push((n_tot, flight_ns(d)));
    }

    let mut by_thr = vec![Vec::with_capacity(events); shared.thresholds_spe.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let sensor_events = evs
            .iter()
            .enumerate()
            .map(|(i, &(cnt, _))| SensorPulseEvent {
                event_id: i,
                n_optical_photons: cnt,
                n_fired_or_pe: cnt,
                total_charge_pc: cnt as f64 * Q_PC,
                tau_rise_ns: params.sensor_rise_ns,
                tau_fall_ns: params.sensor_fall_ns,
            })
            .collect();
        let sensor = SensorArtifact {
            sensor_id: "ks9".to_string(),
            effective_qe_or_pde: cfg.pde_scint,
            operating_point: None,
            effective_gain: 1.0e6,
            tts_sigma_ns: 0.0,
            events: sensor_events,
        };
        let idx: Vec<usize> = (0..evs.len()).collect();
        let slice_seed = mix64(seed, k as u64 + 1);
        let res = run_timing_sensor_scan(
            &sensor,
            &idx,
            "ks9",
            &params,
            &table.slices[k].transit,
            &mix,
            &av,
            &shared.thresholds_spe,
            slice_seed,
        )?;
        for (&(_, off), row) in evs.iter().zip(&res.t_le_scan_ns) {
            for (bucket, t_opt) in by_thr.iter_mut().zip(row) {
                if let Some(t) = t_opt {
                    bucket.push(t + off);
                }
            }
        }
    }

    let ev_f = events as f64;
    Ok(StampsSummary {
        by_thr,
        mean_pe_total: sum_tot / ev_f,
        mean_pe_scint: sum_scint_exp / ev_f,
        mean_pe_cher: sum_cher_exp / ev_f,
        fallback_events: 0,
    })
}

/// Fast Poisson-thinned causal early waveform simulator (exact early arrival distribution with
/// automatic full-horizon fallback if any threshold is not crossed within `EARLY_NS`).
fn run_stamps_early(
    cfg: &EvalCfg,
    table: &OpticsTable,
    shared: &SharedFixed,
    events: usize,
    seed: u64,
) -> Result<StampsSummary, String> {
    let av = AvalancheNoise::from_prompt_crosstalk_prob(cfg.p_ct, 0.0, 0.0)?;
    let (scint_unit, cher_unit, _) = cfg.prompt_fraction(shared);
    let params = cfg.timing_params(shared);
    let sigma_ns = params.transit_sigma_ns;
    let pretrigger = 6.0 * sigma_ns;
    let q_c = Q_PC * 1.0e-12;

    let probe_chain = LocalChain::new(&params, 20.0);
    let mut single_buf = Vec::new();
    probe_chain.waveform_noiseless(&[0.0], q_c, &mut single_buf);
    let spe_amp = single_buf.iter().copied().fold(0.0, f64::max);
    let scan_mv: Vec<f64> = shared.thresholds_spe.iter().map(|&k| k * spe_amp).collect();

    let early_chain = LocalChain::new(&params, EARLY_NS);
    let t_cut = EARLY_NS + EARLY_MARGIN_NS;
    let p_early = -(-t_cut / cfg.tau_d_ns).exp_m1();
    let p_late = 1.0 - p_early;

    let n_slices = table.slices.len();
    let mut ev_rng = Rng::new(mix64(seed, 0));
    let mut by_thr = vec![Vec::with_capacity(events); shared.thresholds_spe.len()];
    let mut times = Vec::new();
    let mut buf = Vec::new();
    let mut full_chain_opt: Option<LocalChain> = None;
    let mut sum_scint_exp = 0.0;
    let mut sum_cher_exp = 0.0;
    let mut fallback_events = 0usize;

    for ev_idx in 0..events {
        let d = sample_depth_mm(ev_rng.next_f64(), cfg.mu_mm, table.length_mm);
        let k = depth_slice(d, table.length_mm, n_slices);
        let lce_eff = table.slices[k].lce * cfg.lce_scale;
        let mu_scint = lce_eff * scint_unit;
        let mu_cher = lce_eff * cher_unit;
        sum_scint_exp += mu_scint;
        sum_cher_exp += mu_cher;

        let n_early = ev_rng.next_poisson(mu_scint * p_early);
        let n_cher = ev_rng.next_poisson(mu_cher);
        let t_gamma = flight_ns(d);

        let mut rng = Rng::stream(seed ^ 0x7131_96A1, ev_idx as u64);
        let tr = &table.slices[k].local_transit;
        times.clear();

        for _ in 0..n_early {
            let u = rng.next_f64();
            let mut t = -cfg.tau_d_ns * (-(u * p_early)).ln_1p();
            if cfg.tau_r_ns > 0.0 {
                t += -cfg.tau_r_ns * (1.0 - rng.next_f64()).ln();
            }
            if sigma_ns > 0.0 {
                t += rng.next_normal(0.0, sigma_ns);
            }
            t += tr.sample(&mut rng);
            let shifted = t + pretrigger;
            if shifted >= 0.0 {
                times.push(shifted);
            }
        }
        for _ in 0..n_cher {
            let mut t = 0.0;
            if sigma_ns > 0.0 {
                t += rng.next_normal(0.0, sigma_ns);
            }
            t += tr.sample(&mut rng);
            let shifted = t + pretrigger;
            if shifted >= 0.0 {
                times.push(shifted);
            }
        }
        if av.is_active() {
            let mut crng = Rng::stream(seed ^ 0x5C0B_A7E1, ev_idx as u64);
            extend_crosstalk(&mut crng, av.crosstalk_lambda, &mut times);
        }

        early_chain.waveform_noiseless(&times, q_c, &mut buf);
        let all_crossed = scan_mv
            .last()
            .is_some_and(|&top| buf.iter().any(|&v| v >= top));

        if all_crossed {
            for (bucket, &th) in by_thr.iter_mut().zip(&scan_mv) {
                if let Some(t) = crossing(&buf, th, early_chain.dt) {
                    bucket.push(t + t_gamma);
                }
            }
        } else {
            fallback_events += 1;
            let n_late = ev_rng.next_poisson(mu_scint * p_late);
            let mut late_times = Vec::with_capacity(n_late as usize);
            for _ in 0..n_late {
                let mut t = t_cut - cfg.tau_d_ns * (1.0 - rng.next_f64()).ln();
                if cfg.tau_r_ns > 0.0 {
                    t += -cfg.tau_r_ns * (1.0 - rng.next_f64()).ln();
                }
                if sigma_ns > 0.0 {
                    t += rng.next_normal(0.0, sigma_ns);
                }
                t += tr.sample(&mut rng);
                let shifted = t + pretrigger;
                if shifted >= 0.0 {
                    late_times.push(shifted);
                }
            }
            if av.is_active() {
                let mut lcrng = Rng::stream(seed ^ 0x5C0B_A7E2, ev_idx as u64);
                extend_crosstalk(&mut lcrng, av.crosstalk_lambda, &mut late_times);
            }
            times.extend_from_slice(&late_times);
            let max_tr = table
                .slices
                .iter()
                .map(|s| s.local_transit.max_ns())
                .fold(0.0_f64, f64::max);
            let full_horizon = (3.0 * (cfg.tau_d_ns + cfg.tau_r_ns + shared.sensor_fall_ns)
                + max_tr
                + pretrigger
                + 5.0e3 / (2.0 * PI * shared.bandwidth_mhz.max(0.5)))
            .clamp(5.0, 2000.0);
            let fc = full_chain_opt.get_or_insert_with(|| LocalChain::new(&params, full_horizon));
            fc.waveform_noiseless(&times, q_c, &mut buf);
            for (bucket, &th) in by_thr.iter_mut().zip(&scan_mv) {
                if let Some(t) = crossing(&buf, th, fc.dt) {
                    bucket.push(t + t_gamma);
                }
            }
        }
    }

    let ev_f = events as f64;
    Ok(StampsSummary {
        by_thr,
        mean_pe_total: (sum_scint_exp + sum_cher_exp) / ev_f,
        mean_pe_scint: sum_scint_exp / ev_f,
        mean_pe_cher: sum_cher_exp / ev_f,
        fallback_events,
    })
}

struct RunMode<'a> {
    events: usize,
    seed: u64,
    use_library: bool,
    label: &'a str,
}

struct EvalOutput {
    ctr_total_ps: f64,
    ctr_sim_only_ps: f64,
    fwhm_syst_gamma_1det_ps: f64,
    fwhm_syst_gamma_coinc_ps: f64,
    best_thr_spe: f64,
    mean_pe_total: f64,
    mean_pe_scint: f64,
    mean_pe_cher: f64,
    prompt_frac: f64,
    crosstalk_lambda: f64,
    fallback_events: usize,
}

fn pick_best_ctr(
    sel: &StampsSummary,
    ev: &StampsSummary,
    thresholds_spe: &[f64],
    events: usize,
    label: &str,
) -> Result<(f64, f64), String> {
    let eval_k = |st: &StampsSummary, k: usize| -> Option<f64> {
        if 2 * st.by_thr[k].len() <= events {
            return None;
        }
        spread(&st.by_thr[k]).map(|s| s.ctr_fwhm_ps)
    };
    let best_k = (0..thresholds_spe.len())
        .filter_map(|k| eval_k(sel, k).map(|v| (k, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or_else(|| format!("no selectable threshold for {label}"))?
        .0;
    let ctr_sim_ps = eval_k(ev, best_k)
        .ok_or_else(|| format!("no evaluable CTR at selected threshold for {label}"))?;
    Ok((ctr_sim_ps, thresholds_spe[best_k]))
}

fn evaluate_cfg(
    cfg: &EvalCfg,
    table: &OpticsTable,
    shared: &SharedFixed,
    mode: &RunMode<'_>,
) -> Result<EvalOutput, String> {
    let av = AvalancheNoise::from_prompt_crosstalk_prob(cfg.p_ct, 0.0, 0.0)?;
    let (_, _, prompt_frac) = cfg.prompt_fraction(shared);
    let sel_seed = mix64(mode.seed, 0x5E1E_C7ED);
    let (sel, ev) = if mode.use_library {
        (
            run_stamps_library(cfg, table, shared, mode.events, sel_seed)?,
            run_stamps_library(cfg, table, shared, mode.events, mode.seed)?,
        )
    } else {
        (
            run_stamps_early(cfg, table, shared, mode.events, sel_seed)?,
            run_stamps_early(cfg, table, shared, mode.events, mode.seed)?,
        )
    };
    let (ctr_sim_only_ps, best_thr_spe) =
        pick_best_ctr(&sel, &ev, &shared.thresholds_spe, mode.events, mode.label)?;
    let syst_1det = fwhm_syst_gamma_1det_ps(cfg.fwhm_syst_ps, shared.fwhm_laser_ps);
    let syst_coinc = fwhm_syst_gamma_coinc_ps(cfg.fwhm_syst_ps, shared.fwhm_laser_ps);
    let ctr_total_ps = ctr_sim_only_ps.hypot(syst_coinc);
    Ok(EvalOutput {
        ctr_total_ps,
        ctr_sim_only_ps,
        fwhm_syst_gamma_1det_ps: syst_1det,
        fwhm_syst_gamma_coinc_ps: syst_coinc,
        best_thr_spe,
        mean_pe_total: ev.mean_pe_total,
        mean_pe_scint: ev.mean_pe_scint,
        mean_pe_cher: ev.mean_pe_cher,
        prompt_frac,
        crosstalk_lambda: av.crosstalk_lambda,
        fallback_events: sel.fallback_events + ev.fallback_events,
    })
}

/// Verify `LocalChain` reproduces frozen `run_timing_sensor_scan` to `< 1e-12 ns`.
fn check_local_chain_matches_library() -> Result<f64, String> {
    let n_events = 32usize;
    let n_pe = 36u64;
    let p = TimingParams {
        scint_rise_ns: 0.025,
        scint_decay_ns: 35.0,
        transit_sigma_ns: 85.0 * 1.0e-3 / FWHM_PER_SIGMA,
        sensor_rise_ns: 0.20,
        sensor_fall_ns: 2.0,
        feedback_r_ohm: 50.0,
        bandwidth_mhz: 3000.0,
        noise_rms_mv: 0.0,
        le_threshold_mv: None,
        cfd_fraction: 0.02,
        dt_ns: 0.01,
    };
    let hist = [(0.05, 10.0), (0.15, 20.0), (0.25, 10.0)];
    let lib_tr = OpticalTransit::from_hist_with_width(&hist, 0.1)?;
    let loc_tr = LocalTransit::from_hist(&hist, 0.1)?;
    let mix = ArrivalMix::new(vec![(p.scint_rise_ns, 1.0)], 0.05)?;
    let av = AvalancheNoise::from_prompt_crosstalk_prob(0.235, 0.0, 0.0)?;
    let thr = [0.5, 1.5, 4.0];

    let sensor = SensorArtifact {
        sensor_id: "ks9_chk".to_string(),
        effective_qe_or_pde: 0.61,
        operating_point: None,
        effective_gain: 1.0e6,
        tts_sigma_ns: 0.0,
        events: (0..n_events)
            .map(|i| SensorPulseEvent {
                event_id: i,
                n_optical_photons: n_pe,
                n_fired_or_pe: n_pe,
                total_charge_pc: n_pe as f64 * Q_PC,
                tau_rise_ns: p.sensor_rise_ns,
                tau_fall_ns: p.sensor_fall_ns,
            })
            .collect(),
    };
    let idx: Vec<usize> = (0..n_events).collect();
    let lib = run_timing_sensor_scan(&sensor, &idx, "chk", &p, &lib_tr, &mix, &av, &thr, 29)?;

    let horizon = (3.0 * (p.scint_decay_ns + p.scint_rise_ns + p.sensor_fall_ns)
        + lib_tr.max_ns()
        + 6.0 * p.transit_sigma_ns
        + 5.0e3 / (2.0 * PI * p.bandwidth_mhz))
        .clamp(5.0, 2000.0);
    let chain = LocalChain::new(&p, horizon);
    let q_c = Q_PC * 1.0e-12;
    let mut single_buf = Vec::new();
    chain.waveform_noiseless(&[0.0], q_c, &mut single_buf);
    let spe = single_buf.iter().copied().fold(0.0, f64::max);
    let scan_mv: Vec<f64> = thr.iter().map(|&k| k * spe).collect();

    let mut max_diff = 0.0_f64;
    let mut times = Vec::new();
    let mut buf = Vec::new();
    for (k, want_row) in lib.t_le_scan_ns.iter().enumerate() {
        let mut rng = Rng::stream(29u64 ^ 0x7131_96A1, k as u64);
        times.clear();
        for _ in 0..n_pe {
            let mut t = mix.sample(&mut rng, p.scint_decay_ns);
            t += rng.next_normal(0.0, p.transit_sigma_ns);
            t += loc_tr.sample(&mut rng);
            times.push(t + 6.0 * p.transit_sigma_ns);
        }
        let mut crng = Rng::stream(29u64 ^ 0x5C0B_A7E1, k as u64);
        extend_crosstalk(&mut crng, av.crosstalk_lambda, &mut times);
        chain.waveform_noiseless(&times, q_c, &mut buf);
        for (&th, &want) in scan_mv.iter().zip(want_row) {
            let got = crossing(&buf, th, chain.dt);
            match (got, want) {
                (Some(a), Some(b)) => max_diff = max_diff.max((a - b).abs()),
                (None, None) => {}
                _ => return Err(format!("crossing mismatch ev={k}")),
            }
        }
    }
    if max_diff >= 1.0e-12 {
        return Err(format!("LocalChain mismatch: {max_diff} ns"));
    }
    Ok(max_diff)
}

/// Linear-interpolation quantile of a non-empty sample.
fn quantile(vals: &[f64], q: f64) -> Result<f64, String> {
    if vals.is_empty() || vals.iter().any(|x| !x.is_finite()) {
        return Err("cannot compute quantile of empty or non-finite slice".to_string());
    }
    let mut s = vals.to_vec();
    s.sort_by(f64::total_cmp);
    let pos = q.clamp(0.0, 1.0) * (s.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    Ok(s[lo] + (s[hi] - s[lo]) * (pos - lo as f64))
}

fn interval(vals: &[f64], alpha: f64) -> Result<[f64; 2], String> {
    Ok([quantile(vals, alpha)?, quantile(vals, 1.0 - alpha)?])
}

fn git_output(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn load_inputs(root: &Path) -> Result<(Value, SharedFixed, Vec<PointSpec>), String> {
    let criteria = read_json(root, CRITERIA_REL)?;
    let tm4 = read_json(root, TM4_REL)?;
    let xcom = read_json(root, XCOM_REL)?;
    let cher = compute_cherenkov_physics(root)?;

    let sealed = str_field(&criteria, "sealed_answer_sha256")?;
    if sealed != SEALED_SHA256 {
        return Err(format!(
            "seal SHA-256 mismatch in criteria_ks9.json: got {sealed}"
        ));
    }

    let fx = &tm4["fixed"];
    let setup = &criteria["setup"];
    let unc = &criteria["uncertainty"];
    let nom = &criteria["nominal"];

    let noise_mv = f64_field(nom, "noise_rms_mv")?;
    if noise_mv != 0.0 {
        return Err(format!(
            "expected noise_rms_mv == 0.0 to avoid double-counting FWHM_PJ, got {noise_mv}"
        ));
    }

    let shared = SharedFixed {
        energy_mev: f64_field(fx, "energy_mev")?,
        sensor_rise_nom_ns: f64_field(nom, "sensor_rise_ns")?,
        sensor_rise_range_ns: f64_pair(unc, "sensor_rise_ns_range")?,
        sensor_fall_ns: f64_field(fx, "sensor_fall_ns")?,
        feedback_r_ohm: f64_field(fx, "feedback_r_ohm")?,
        bandwidth_mhz: f64_field(fx, "bandwidth_mhz")?,
        cfd_fraction: f64_field(fx, "cfd_fraction")?,
        dt_ns: f64_field(fx, "dt_ns")?,
        fwhm_laser_ps: f64_field(setup, "fwhm_laser_ps")?,
        thresholds_spe: f64_list(&setup["thresholds_spe"])?,
        cher_rel_sigma: f64_field(unc, "cherenkov_yield_rel_sigma")?,
        lce_rel_sigma: f64_field(unc, "light_transfer_rel_sigma")?,
        disc_len_ln_sigma: f64_field(unc, "model_discrepancy_length_ln_sigma")?,
        disc_pt_ln_sigma: f64_field(unc, "model_discrepancy_point_ln_sigma")?,
        seed: u64_field(&criteria, "seed")?,
        n_draws: u64_field(unc, "n_draws")? as usize,
        events_centre: u64_field(unc, "events_centre")? as usize,
        events_cher_off: u64_field(unc, "events_cherenkov_off_info")? as usize,
        events_per_draw: u64_field(unc, "events_per_draw")? as usize,
        cher,
    };

    let xcom_mu_per_cm = f64_field(&xcom["mu_per_cm"], "total_with_coherent")?;
    let mut points = Vec::new();
    for section in ["points", "secondary_not_a_criterion"] {
        let arr = criteria[section]
            .as_array()
            .ok_or_else(|| format!("missing array '{section}' in criteria_ks9.json"))?;
        for p in arr {
            let id = str_field(p, "id")?.to_string();
            let role = str_field(p, "role")?.to_string();
            let in_criteria = bool_field(p, "in_criteria")?;
            let status_note = p.get("status").and_then(Value::as_str).map(String::from);
            let crystal_key = str_field(p, "crystal")?.to_string();
            let sipm_key = str_field(p, "sipm")?.to_string();
            let geom_key = str_field(p, "geom")?.to_string();
            let dimensions_mm = f64_list(&p["dimensions_mm"])?;
            let length_group = str_field(p, "length_group")?.to_string();

            let cr = &criteria["crystals"][&crystal_key];
            let sp = &criteria["sipms"][&sipm_key];
            let mu_cm = f64_field(cr, "mu_per_cm")?;
            if crystal_key.starts_with("lyso") && (mu_cm - xcom_mu_per_cm).abs() > 1.0e-5 {
                return Err(format!(
                    "LYSO mu_per_cm mismatch for {crystal_key}: {mu_cm} vs XCOM {xcom_mu_per_cm}"
                ));
            }
            let crystal = CrystalSpec {
                name: str_field(cr, "name")?.to_string(),
                ly_ph_per_mev: f64_field(cr, "ly_ph_per_mev")?,
                ly_rel_sigma: f64_field(cr, "ly_rel_sigma")?,
                tau_d_ns: f64_field(cr, "tau_d_ns")?,
                tau_d_rel_sigma: f64_field(cr, "tau_d_rel_sigma")?,
                tau_r_ps: f64_field(cr, "tau_r_ps")?,
                tau_r_range_ps: f64_pair(cr, "tau_r_range_ps")?,
                mu_mm: mu_cm / 10.0,
            };
            let sipm = SipmSpec {
                name: str_field(sp, "name")?.to_string(),
                pde_420nm: f64_field(sp, "pde_420nm")?,
                pde_rel_sigma: f64_field(sp, "pde_rel_sigma")?,
                p_ct: f64_field(sp, "p_ct")?,
                p_ct_range: f64_pair(sp, "p_ct_range")?,
                fwhm_pj_ps: f64_field(sp, "fwhm_pj_ps")?,
                fwhm_pj_sigma_ps: f64_field(sp, "fwhm_pj_sigma_ps")?,
                fwhm_syst_ps: f64_field(sp, "fwhm_syst_ps")?,
                fwhm_syst_sigma_ps: f64_field(sp, "fwhm_syst_sigma_ps")?,
            };
            points.push(PointSpec {
                id,
                role,
                in_criteria,
                status_note,
                crystal_key,
                sipm_key,
                geom_key,
                dimensions_mm,
                length_group,
                crystal,
                sipm,
            });
        }
    }
    Ok((criteria, shared, points))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("all") | Some("run") if args.len() <= 1 => {}
        _ => return Err(format!("usage: ks9_ctr [all|run], got {args:?}")),
    }

    let root = workspace_root();
    let max_chain_diff = check_local_chain_matches_library()?;
    let (criteria, shared, points) = load_inputs(&root)?;

    let mut tables: HashMap<String, OpticsTable> = HashMap::new();
    for pt in &points {
        if let Entry::Vacant(slot) = tables.entry(pt.geom_key.clone()) {
            let len_mm = *pt
                .dimensions_mm
                .get(2)
                .ok_or_else(|| format!("missing crystal length for {}", pt.id))?;
            let tbl = load_optics_table(&root, &pt.geom_key, len_mm)?;
            slot.insert(tbl);
        }
    }

    // Paired statistical equivalence check of `early_scan` vs frozen `run_timing_sensor_scan`.
    let m3 = find_point(&points, "M3")?;
    let m3_tbl = tables
        .get(&m3.geom_key)
        .ok_or_else(|| format!("missing table for {}", m3.geom_key))?;
    let m3_nom = EvalCfg::nominal(m3, &shared, true);
    let chk_seed = mix64(shared.seed, 0xC4EC_0001);
    let chk_lib = evaluate_cfg(
        &m3_nom,
        m3_tbl,
        &shared,
        &RunMode {
            events: 2_000,
            seed: chk_seed,
            use_library: true,
            label: "chk_lib",
        },
    )?;
    let chk_early = evaluate_cfg(
        &m3_nom,
        m3_tbl,
        &shared,
        &RunMode {
            events: 2_000,
            seed: chk_seed,
            use_library: false,
            label: "chk_early",
        },
    )?;
    let early_rel_diff = (chk_early.ctr_total_ps / chk_lib.ctr_total_ps - 1.0).abs();
    if early_rel_diff > 0.05 {
        return Err(format!(
            "early_scan statistical check exceeded 5%: early={:.2} ps vs lib={:.2} ps ({:.2}%)",
            chk_early.ctr_total_ps,
            chk_lib.ctr_total_ps,
            100.0 * early_rel_diff
        ));
    }

    println!(
        "Frank-Tamm LYSO (390-750 nm): N_C={:.2}, PDE_ratio(scint/cher)={:.3}/{:.3}, \
         chain_diff={:.2e} ns, early_diff={:.2}%",
        shared.cher.mean_photons,
        shared.cher.scint_pde_ratio,
        shared.cher.cher_pde_ratio,
        max_chain_diff,
        100.0 * early_rel_diff
    );

    let mut primary_out = Vec::new();
    let mut secondary_out = Vec::new();
    let mut by_id: HashMap<String, (f64, Vec<f64>)> = HashMap::new();
    let mut total_early_fallbacks = chk_early.fallback_events;

    for pt in &points {
        let table = tables
            .get(&pt.geom_key)
            .ok_or_else(|| format!("missing table '{}'", pt.geom_key))?;
        let nom_on = EvalCfg::nominal(pt, &shared, true);
        let nom_off = EvalCfg::nominal(pt, &shared, false);

        let pt_seed = mix64(shared.seed, tag64(&pt.id));
        let centre = evaluate_cfg(
            &nom_on,
            table,
            &shared,
            &RunMode {
                events: shared.events_centre,
                seed: pt_seed,
                use_library: true,
                label: &pt.id,
            },
        )?;
        let off_label = format!("{}_cher_off", pt.id);
        let cher_off = evaluate_cfg(
            &nom_off,
            table,
            &shared,
            &RunMode {
                events: shared.events_cher_off,
                seed: pt_seed,
                use_library: true,
                label: &off_label,
            },
        )?;

        let draw_base = mix64(shared.seed, tag64(&format!("draw {}", pt.id)));
        let draws_raw: Result<Vec<(f64, usize)>, String> = (0..shared.n_draws)
            .into_par_iter()
            .map(|d| {
                let (cfg_d, disc) = draw_cfg(pt, &shared, d as u64);
                let sd = mix64(draw_base, d as u64);
                let ev = evaluate_cfg(
                    &cfg_d,
                    table,
                    &shared,
                    &RunMode {
                        events: shared.events_per_draw,
                        seed: sd,
                        use_library: false,
                        label: &pt.id,
                    },
                )?;
                Ok((ev.ctr_total_ps * disc, ev.fallback_events))
            })
            .collect();
        let draws_raw = draws_raw?;
        let mut draws = Vec::with_capacity(draws_raw.len());
        for (val, fb) in draws_raw {
            draws.push(val);
            total_early_fallbacks += fb;
        }

        let p68 = interval(&draws, 0.16)?;
        let p95 = interval(&draws, 0.025)?;
        let med = quantile(&draws, 0.50)?;
        let hw = 0.5 * (p68[1] - p68[0]) / centre.ctr_total_ps;

        println!(
            "{} ({}): centre={:.2} ps (sim={:.2}, syst={:.2}), p68=[{:.1}, {:.1}] (hw={:.1}%), \
             p95=[{:.1}, {:.1}], cher_off={:.2} ps, pe={:.0}+{:.2}",
            pt.id,
            pt.role,
            centre.ctr_total_ps,
            centre.ctr_sim_only_ps,
            centre.fwhm_syst_gamma_coinc_ps,
            p68[0],
            p68[1],
            100.0 * hw,
            p95[0],
            p95[1],
            cher_off.ctr_total_ps,
            centre.mean_pe_scint,
            centre.mean_pe_cher
        );

        let mut row = json!({
            "id": pt.id,
            "role": pt.role,
            "in_criteria": pt.in_criteria,
            "crystal": pt.crystal.name,
            "crystal_key": pt.crystal_key,
            "dimensions_mm": pt.dimensions_mm,
            "length_group": pt.length_group,
            "geom_key": pt.geom_key,
            "sipm": pt.sipm.name,
            "sipm_key": pt.sipm_key,
            "ctr_fwhm_ps_centre": centre.ctr_total_ps,
            "ctr_sim_only_ps_centre": centre.ctr_sim_only_ps,
            "fwhm_syst_gamma_1det_ps": centre.fwhm_syst_gamma_1det_ps,
            "fwhm_syst_gamma_coinc_ps": centre.fwhm_syst_gamma_coinc_ps,
            "best_threshold_spe_centre": centre.best_thr_spe,
            "mean_pe_total_centre": centre.mean_pe_total,
            "mean_pe_scint_centre": centre.mean_pe_scint,
            "mean_pe_cherenkov_centre": centre.mean_pe_cher,
            "prompt_frac_centre": centre.prompt_frac,
            "p_ct_centre": pt.sipm.p_ct,
            "crosstalk_lambda_centre": centre.crosstalk_lambda,
            "mean_lce": table.mean_lce,
            "mean_edge_lost": table.mean_edge_lost,
            "ctr_fwhm_ps_cherenkov_off_info": cher_off.ctr_total_ps,
            "median_of_draws": med,
            "p68": p68,
            "p95": p95,
            "p68_half_width_over_centre": hw,
        });
        if let Some(st) = &pt.status_note {
            row["status"] = json!(st);
        }

        by_id.insert(pt.id.clone(), (centre.ctr_total_ps, draws));
        if pt.in_criteria {
            primary_out.push(row);
        } else {
            secondary_out.push(row);
        }
    }

    let mut ratio_map = Map::new();
    let ratio_specs = criteria["scaling_ratios"]
        .as_array()
        .ok_or_else(|| "missing scaling_ratios in criteria_ks9.json".to_string())?;
    for rs in ratio_specs {
        let rid = str_field(rs, "id")?;
        let num_id = str_field(rs, "numerator")?;
        let den_id = str_field(rs, "denominator")?;
        let desc = str_field(rs, "description")?;
        let (num_c, num_d) = by_id
            .get(num_id)
            .ok_or_else(|| format!("missing ratio numerator '{num_id}'"))?;
        let (den_c, den_d) = by_id
            .get(den_id)
            .ok_or_else(|| format!("missing ratio denominator '{den_id}'"))?;
        let r_draws: Vec<f64> = num_d.iter().zip(den_d).map(|(a, b)| a / b).collect();
        ratio_map.insert(
            rid.to_string(),
            json!({
                "numerator": num_id,
                "denominator": den_id,
                "description": desc,
                "ratio_centre": num_c / den_c,
                "p68": interval(&r_draws, 0.16)?,
                "p95": interval(&r_draws, 0.025)?,
            }),
        );
    }

    let sort_ids = |filter: fn(&Value) -> bool| -> Result<Vec<String>, String> {
        let mut subset: Vec<(String, f64)> = Vec::new();
        for p in &primary_out {
            if filter(p) {
                subset.push((
                    str_field(p, "id")?.to_string(),
                    f64_field(p, "ctr_fwhm_ps_centre")?,
                ));
            }
        }
        subset.sort_by(|a, b| a.1.total_cmp(&b.1));
        Ok(subset.into_iter().map(|x| x.0).collect())
    };
    let order_all = sort_ids(|_| true)?;
    let order_3mm = sort_ids(|p| p.get("length_group").and_then(Value::as_str) == Some("3mm"))?;
    let order_20mm = sort_ids(|p| p.get("length_group").and_then(Value::as_str) == Some("20mm"))?;

    let run_head = git_output(&root, &["rev-parse", "HEAD"])
        .unwrap_or_else(|| FROZEN_COMMIT_FALLBACK.to_string());
    let tree_optics = git_output(&root, &["rev-parse", "HEAD:crates/df-optics/src"])
        .unwrap_or_else(|| "UNKNOWN".to_string());
    let tree_lod0 = git_output(&root, &["rev-parse", "HEAD:crates/df-engine-lod0/src"])
        .unwrap_or_else(|| "UNKNOWN".to_string());
    let tree_core = git_output(&root, &["rev-parse", "HEAD:crates/df-core/src"])
        .unwrap_or_else(|| "UNKNOWN".to_string());
    let core_dirty = git_output(
        &root,
        &[
            "status",
            "--porcelain",
            "--",
            "crates/df-optics/src",
            "crates/df-engine-lod0/src",
        ],
    );
    let core_src_clean = core_dirty.as_deref() == Some("");
    if let Some(dirty) = core_dirty.as_deref().filter(|d| !d.is_empty()) {
        return Err(format!(
            "frozen core library sources are modified:\n{dirty}"
        ));
    }

    let doc = json!({
        "task": "KS.9",
        "step": "1 (öngörü kilidi)",
        "status": SEALED_STATUS,
        "comparison": "YAPILMADI",
        "K1": SEALED_STATUS,
        "K2": SEALED_STATUS,
        "K3": SEALED_STATUS,
        "K4": SEALED_STATUS,
        "blind": true,
        "blind_note": criteria["blind_note"],
        "sealed_answer_sha256": SEALED_SHA256,
        "criteria_file": CRITERIA_REL,
        "optics_summary_file": OPTICS_SUMMARY_REL,
        "model_commit": run_head,
        "run_head": run_head,
        "model": {
            "name": criteria["model"]["name"],
            "frozen_base_commit": FROZEN_COMMIT_FALLBACK,
            "run_head": run_head,
            "core_src_clean": core_src_clean,
            "free_tuned_parameters": false,
            "src_trees": {
                "crates/df-optics/src": tree_optics,
                "crates/df-engine-lod0/src": tree_lod0,
                "crates/df-core/src": tree_core,
            },
            "apis_used": [
                "df_optics::sim::simulate_extended",
                "df_optics::sim::SensorWindow::new",
                "df_optics::surface::ContactWrap",
                "df_optics::cherenkov::CherenkovRadiator::lyso",
                "df_engine_lod0::timing::AvalancheNoise::from_prompt_crosstalk_prob",
                "df_engine_lod0::timing::run_timing_sensor_scan",
                "df_engine_lod0::timing::ArrivalMix",
                "df_engine_lod0::timing::OpticalTransit::from_hist_with_width",
                "df_engine_lod0::timing::spread",
                "df_engine_lod0::doi::{sample_depth_mm, depth_slice, flight_ns}",
            ],
        },
        "seed": shared.seed,
        "n_draws": shared.n_draws,
        "events_centre": shared.events_centre,
        "events_cherenkov_off_info": shared.events_cher_off,
        "events_per_draw": shared.events_per_draw,
        "thresholds_spe": shared.thresholds_spe,
        "cherenkov_physics": {
            "radiator": "LYSO:Ce (CherenkovRadiator::lyso)",
            "electron_energy_kev": shared.cher.electron_energy_kev,
            "initial_beta": shared.cher.initial_beta,
            "lambda_range_nm": [DEFAULT_LYSO_LAMBDA_MIN_NM, DEFAULT_LYSO_LAMBDA_MAX_NM],
            "mean_photons": shared.cher.mean_photons,
            "active_track_mm": shared.cher.active_track_mm,
            "mean_wavelength_nm": shared.cher.mean_wavelength_nm,
            "mean_cos_theta_c": shared.cher.mean_cos_theta_c,
            "spectral_pde_ratio_scint_over_420": shared.cher.scint_pde_ratio,
            "spectral_pde_ratio_cher_over_420": shared.cher.cher_pde_ratio,
            "provenance": shared.cher.provenance,
        },
        "checks": {
            "local_chain_matches_library_max_diff_ns": max_chain_diff,
            "early_scan_matches_library_rel_diff": early_rel_diff,
            "early_scan_fallback_events": total_early_fallbacks,
            "no_electronic_noise_double_counting": true,
            "core_src_clean": core_src_clean,
            "all_ok": max_chain_diff < 1.0e-12 && early_rel_diff <= 0.05 && core_src_clean,
        },
        "ctr_predictions": primary_out,
        "secondary_not_a_criterion": secondary_out,
        "ratio_predictions": ratio_map,
        "predicted_order_fast_to_slow": order_all,
        "predicted_order_3mm_info": order_3mm,
        "predicted_order_20mm_info": order_20mm,
    });

    write_json(&root, PREDICTIONS_REL, &doc)?;
    println!("wrote {PREDICTIONS_REL} (status: {SEALED_STATUS})");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ks9_ctr error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn criteria_ks9_schema_seal_and_limits_match_contract() -> Result<(), String> {
        let root = workspace_root();
        let (criteria, shared, points) = load_inputs(&root)?;
        assert_eq!(criteria["sealed_answer_sha256"], json!(SEALED_SHA256));
        assert_eq!(points.len(), 9);
        assert_eq!(points.iter().filter(|p| p.in_criteria).count(), 8);
        assert_eq!(points.iter().filter(|p| !p.in_criteria).count(), 1);
        assert!(points.iter().any(|p| p.id == "M5" && !p.in_criteria));

        let lim = &criteria["limits"];
        assert!((f64_field(lim, "k1_median_abs_rel_dev_max")? - 0.15).abs() < 1.0e-12);
        assert!((f64_field(lim, "k1_max_abs_rel_dev_max")? - 0.25).abs() < 1.0e-12);
        assert!((f64_field(lim, "k2_spearman_min")? - 0.80).abs() < 1.0e-12);
        assert!((f64_field(lim, "k3_ratio_abs_rel_dev_max")? - 0.15).abs() < 1.0e-12);
        assert_eq!(u64_field(lim, "k4_min_covered_p95")?, 6);
        assert!((f64_field(lim, "k4_p68_half_width_over_centre_max")? - 0.20).abs() < 1.0e-12);
        assert_eq!(u64_field(lim, "n_primary_points")?, 8);

        let ratios = criteria["scaling_ratios"]
            .as_array()
            .ok_or_else(|| "missing scaling_ratios".to_string())?;
        let rids: Vec<&str> = ratios.iter().filter_map(|r| r["id"].as_str()).collect();
        assert_eq!(rids, ["M6/M4", "M7/M4", "M4/M3"]);
        assert!(!shared.thresholds_spe.is_empty());
        Ok(())
    }

    #[test]
    fn fastic_system_floor_subtraction_and_quadrature_exact() {
        let s3 = fwhm_syst_gamma_1det_ps(43.0, 28.0);
        let c3 = fwhm_syst_gamma_coinc_ps(43.0, 28.0);
        assert!((s3 - 1065.0_f64.sqrt()).abs() < 1.0e-12);
        assert!((s3 - 32.634_337_744_161_44).abs() < 1.0e-9);
        assert!((c3 - SQRT_2 * s3).abs() < 1.0e-12);

        let s4 = fwhm_syst_gamma_1det_ps(57.0, 28.0);
        let c4 = fwhm_syst_gamma_coinc_ps(57.0, 28.0);
        assert!((s4 - 2465.0_f64.sqrt()).abs() < 1.0e-12);
        assert!((s4 - 49.648_766_349_225_64).abs() < 1.0e-9);
        assert!((c4 - SQRT_2 * s4).abs() < 1.0e-12);
        assert_eq!(fwhm_syst_gamma_1det_ps(20.0, 28.0), 0.0);
    }

    #[test]
    fn frank_tamm_lyso_cherenkov_and_crosstalk_physics_sanity() -> Result<(), String> {
        let root = workspace_root();
        let ch = compute_cherenkov_physics(&root)?;
        assert!((5.5..=9.5).contains(&ch.mean_photons));
        assert!((0.90..=1.00).contains(&ch.scint_pde_ratio));
        assert!((0.60..=0.80).contains(&ch.cher_pde_ratio));

        for p_ct in [0.235_f64, 0.185_f64] {
            let av = AvalancheNoise::from_prompt_crosstalk_prob(p_ct, 0.0, 0.0)?;
            assert!((av.prompt_crosstalk_prob() - p_ct).abs() < 1.0e-12);
            assert!((av.crosstalk_lambda + (-p_ct).ln_1p()).abs() < 1.0e-12);
        }
        Ok(())
    }

    #[test]
    fn local_chain_matches_library_to_machine_precision() -> Result<(), String> {
        let diff = check_local_chain_matches_library()?;
        assert!(diff < 1.0e-12, "max diff {diff} ns");
        Ok(())
    }

    #[test]
    fn early_scan_statistically_matches_core_run_timing_sensor_scan() -> Result<(), String> {
        let root = workspace_root();
        let (_, shared, points) = load_inputs(&root)?;
        let m3 = find_point(&points, "M3")?;
        let hist: Vec<(f64, f64)> = (0..120)
            .map(|i| ((i as f64 + 0.5) * BIN_NS, (120 - i) as f64))
            .collect();
        let tr = OpticalTransit::from_hist_with_width(&hist, BIN_NS)?;
        let loc = LocalTransit::from_hist(&hist, BIN_NS)?;
        let table = OpticsTable {
            slices: vec![OpticsSlice {
                lce: 0.72,
                edge_lost: 0.02,
                transit: tr,
                local_transit: loc,
            }],
            length_mm: 3.0,
            mean_lce: 0.72,
            mean_edge_lost: 0.02,
        };
        let cfg = EvalCfg::nominal(m3, &shared, true);
        assert_eq!(cfg.timing_params(&shared).noise_rms_mv, 0.0);

        let st_early = run_stamps_early(&cfg, &table, &shared, 600, 12345)?;
        assert_eq!(st_early.fallback_events, 0);

        let lib_ev = evaluate_cfg(
            &cfg,
            &table,
            &shared,
            &RunMode {
                events: 600,
                seed: 12345,
                use_library: true,
                label: "t_lib",
            },
        )?;
        let early_ev = evaluate_cfg(
            &cfg,
            &table,
            &shared,
            &RunMode {
                events: 600,
                seed: 12345,
                use_library: false,
                label: "t_early",
            },
        )?;
        let rel = (early_ev.ctr_total_ps / lib_ev.ctr_total_ps - 1.0).abs();
        assert!(
            rel < 0.08,
            "early {:.2} ps vs lib {:.2} ps ({:.1}%)",
            early_ev.ctr_total_ps,
            lib_ev.ctr_total_ps,
            100.0 * rel
        );
        Ok(())
    }

    #[test]
    fn hierarchical_uncertainty_layers_share_properly_and_stay_in_bounds() -> Result<(), String> {
        let root = workspace_root();
        let (_, shared, points) = load_inputs(&root)?;
        let m1 = find_point(&points, "M1")?;
        let m3 = find_point(&points, "M3")?;
        let m4 = find_point(&points, "M4")?;
        let m6 = find_point(&points, "M6")?;
        let m7 = find_point(&points, "M7")?;
        let m9 = find_point(&points, "M9")?;

        for d in 0..64u64 {
            let (c1, _) = draw_cfg(m1, &shared, d);
            let (c3, _) = draw_cfg(m3, &shared, d);
            let (c4, _) = draw_cfg(m4, &shared, d);
            let (c6, _) = draw_cfg(m6, &shared, d);
            let (c7, _) = draw_cfg(m7, &shared, d);
            let (c9, _) = draw_cfg(m9, &shared, d);

            // Shared TAC crystal across M3, M4, M6, M7
            assert_eq!(c3.ly.to_bits(), c4.ly.to_bits());
            assert_eq!(c4.ly.to_bits(), c6.ly.to_bits());
            assert_eq!(c6.tau_r_ns.to_bits(), c7.tau_r_ns.to_bits());
            assert_ne!(c1.ly.to_bits(), c3.ly.to_bits());

            // Shared 4x4 SiPM across M4, M6, M7, M9; distinct from 3x3 SiPM (M1, M3)
            assert_eq!(c4.fwhm_pj_ps.to_bits(), c6.fwhm_pj_ps.to_bits());
            assert_eq!(c4.p_ct.to_bits(), c9.p_ct.to_bits());
            assert_eq!(c1.fwhm_pj_ps.to_bits(), c3.fwhm_pj_ps.to_bits());
            assert_ne!(c3.fwhm_pj_ps.to_bits(), c4.fwhm_pj_ps.to_bits());

            // Shared length layer within 3 mm (M1, M3, M4) and within 20 mm (M6, M7, M9)
            assert_eq!(c1.lce_scale.to_bits(), c4.lce_scale.to_bits());
            assert_eq!(c6.lce_scale.to_bits(), c9.lce_scale.to_bits());
            assert_ne!(c4.lce_scale.to_bits(), c6.lce_scale.to_bits());

            for c in [&c1, &c3, &c4, &c6, &c7, &c9] {
                assert!(c.ly > 0.0 && c.tau_d_ns > 0.0 && c.tau_r_ns > 0.0);
                assert!((0.0..=1.0).contains(&c.pde_scint));
                assert!((0.0..=1.0).contains(&c.pde_cher));
                assert!((0.0..=0.5).contains(&c.p_ct));
                assert!(c.fwhm_syst_ps > shared.fwhm_laser_ps);
                AvalancheNoise::from_prompt_crosstalk_prob(c.p_ct, 0.0, 0.0)?;
            }
        }
        Ok(())
    }
}
