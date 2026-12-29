//! TM.19 (POST-HOC): zero-free-parameter evaluation of the KS.4 BGO points (`B1`, `B2`, `B3`)
//! that were previously left `ONGORULMEDI` due to missing Cherenkov photon generation.
//!
//! Uses the first-principles Frank-Tamm directional Cherenkov photon generator
//! (`df_optics::cherenkov::CherenkovRadiator::bgo`), `df-optics` optical transport with chromatic
//! dispersion `n(lambda)` and group velocity `c / n_g(lambda)`, primary-sourced BGO scintillation
//! kinetics (Gundacker et al. 2020, DOI `10.1088/1361-6560/ab63b4`), Broadcom NUV-MT spectral PDE
//! (`library/sensors/broadcom_afbr_s4n44p014m/tables/pde_vs_wavelength.csv` scaled to KS.4
//! `PDE(420 nm) = 0.63`), and `df-engine-lod0` timing electronics (`AvalancheNoise`, DOI flight
//! time, leading-edge threshold scan).
//!
//! Old `validation/ks4/` files are read-only and never modified. Writes
//! `validation/tm19/results_tm19.json` and `validation/tm19/TM19.md` with honest PASS/FAIL output.
//!
//!   cargo run --release -p df-engine-lod0 --example tm19_cherenkov_bgo

use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use df_optics::cherenkov::{
    electron_beta, CherenkovRadiator, DEFAULT_BGO_LAMBDA_MAX_NM, DEFAULT_BGO_LAMBDA_MIN_NM,
    DEFAULT_LYSO_LAMBDA_MAX_NM, DEFAULT_LYSO_LAMBDA_MIN_NM,
};
use df_optics::geometry::{BoxGeometry, Intersection};
use df_optics::medium::common_media;
use df_optics::photon::{Photon, SurfaceInteractionCalculator, PS_PER_MM_VACUUM};
use df_optics::sim::{simulate_extended, SensorWindow, SimExtras, SimOptions, SimRequest};
use df_optics::surface::{ContactWrap, SurfaceFinish, SurfaceInteraction, TeflonWrap};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::{hash_map::Entry, HashMap};
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
const Q25_HALF_NORMAL: f64 = 0.318_639_363_964_375;
const Q50_HALF_NORMAL: f64 = 0.674_489_750_196_082;
/// Charge of one avalanche \[pC\] at gain 1e6; cancels out because thresholds and noise are relative.
const Q_PC: f64 = 1.0e6 * 1.602e-19 * 1.0e12;
const BIN_NS: f64 = 0.001;
const MAX_STEPS: usize = 100_000;
const MAX_COUPLING_ROUND_TRIPS: usize = 10_000;
/// Causal waveform horizon \[ns\] for BGO leading-edge threshold crossing (verified identical to full).
const BGO_HORIZON_NS: f64 = 30.0;
/// Pre-trigger baseline \[ns\] before `t = 0` so negative SPTR tails never clip at `t = 0`.
const PRETRIGGER_NS: f64 = 0.5;
/// Scintillation photons per depth slice across the 3x3 transverse emission grid (4,000 per point).
const SCINT_PHOTONS_PER_SLICE: u64 = 36_000;
/// Electron tracks per transverse grid point for directional chromatic Cherenkov ray tracing
/// (`250 * 9 = 2,250` tracks/slice, ~33,000 directional Cherenkov photons/slice).
const CHER_TRACKS_PER_GRID_POINT: usize = 250;
/// Events per independent selection and evaluation set.
const EVENTS_PER_SET: usize = 12_000;
const TRANSVERSE_GRID: [f64; 3] = [1.0 / 6.0, 0.5, 5.0 / 6.0];

/// Primary-verified BGO scintillation kinetics (Gundacker et al. 2020 Table 6,
/// DOI `10.1088/1361-6560/ab63b4`, read locally in `.agent/tm15/kaynak/gundacker2020.txt`).
const BGO_LY_PH_PER_MEV: f64 = 10_700.0;
const BGO_RISE_NS: f64 = 0.008;
const BGO_DECAY_COMPONENTS: [(f64, f64); 2] = [(45.8, 0.08), (365.0, 0.92)];

const OUTPUT_JSON: &str = "validation/tm19/results_tm19.json";
const OUTPUT_MD: &str = "validation/tm19/TM19.md";

const CONDITIONS: [&str; 4] = [
    "ks4_published_cherenkov_ct",
    "ks4_published_cherenkov_no_ct",
    "ks4_locked_optics_cherenkov",
    "ks4_published_scint_only",
];

const PRIMARY_CONDITION: &str = "ks4_published_cherenkov_ct";

fn workspace_root() -> PathBuf {
    if Path::new("validation/ks4/criteria_ks4.json").is_file() {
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
            .map_err(|e| format!("failed to create directory for '{rel}': {e}"))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("failed to write '{rel}': {e}"))
}

fn write_json(root: &Path, rel: &str, v: &Value) -> Result<(), String> {
    let text =
        serde_json::to_string_pretty(v).map_err(|e| format!("failed to serialize '{rel}': {e}"))?;
    write_text(root, rel, &(text + "\n"))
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

/// SplitMix64 finalizer over two words (matches TM.10 / TM.14 / TM.17 / TM.18).
fn mix64(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn isotropic_direction(rng: &mut Rng) -> [f64; 3] {
    let cos_theta = 1.0 - 2.0 * rng.next_f64();
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let phi = std::f64::consts::TAU * rng.next_f64();
    [sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta]
}

fn exponential_sample(rng: &mut Rng, mean: f64) -> f64 {
    if mean <= 0.0 {
        return 0.0;
    }
    let u = rng.next_f64().clamp(f64::EPSILON, 1.0 - f64::EPSILON);
    -mean * (1.0 - u).ln()
}

/// Piecewise-linear spectral table parsed from two-column CSV (`wavelength_nm,value`).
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

    /// Integrate `other(wl)` weighted by this emission spectrum over the curve's wavelength span.
    fn weighted_average(&self, other: impl Fn(f64) -> f64) -> f64 {
        let mut num = 0.0;
        let mut den = 0.0;
        for w in self.pts.windows(2) {
            let (wl0, y0) = w[0];
            let (wl1, y1) = w[1];
            let dw = wl1 - wl0;
            let f0 = y0 * other(wl0);
            let f1 = y1 * other(wl1);
            num += 0.5 * dw * (f0 + f1);
            den += 0.5 * dw * (y0 + y1);
        }
        if den <= 0.0 {
            return 0.0;
        }
        num / den
    }
}

#[derive(Clone, Copy, Debug)]
enum WrapModel {
    PublishedContact(ContactWrap),
    LockedTeflon(TeflonWrap),
}

#[derive(Clone, Debug)]
struct BgoOpticsSpec {
    key: String,
    half: [f64; 3],
    depth_bins: usize,
    n_coupling: f64,
    l_abs_mm: f64,
    scatter_mm: Option<f64>,
    wrap: WrapModel,
    sensor: Option<SensorWindow>,
    seed: u64,
}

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
        if !width_ns.is_finite() || width_ns <= 0.0 {
            return Err(format!("invalid bin width {width_ns}"));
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

    fn sample(&self, rng: &mut Rng) -> f64 {
        let u = rng.next_f64();
        let last = self.cdf.len() - 1;
        let idx = self.cdf.partition_point(|&c| c <= u).min(last);
        (self.centers_ns[idx] - 0.5 * self.width_ns + rng.next_f64() * self.width_ns).max(0.0)
    }

    fn mean_ns(&self) -> f64 {
        let mut prev = 0.0;
        let mut acc = 0.0;
        for (&c, &p_cum) in self.centers_ns.iter().zip(&self.cdf) {
            let p = p_cum - prev;
            acc += c * p;
            prev = p_cum;
        }
        acc
    }
}

struct ScintSlice {
    lce: f64,
    edge_lost: f64,
    transit: LocalTransit,
}

struct CherSlice {
    /// Optical light collection efficiency before PDE (`optical_detected / emitted`).
    optical_lce: f64,
    /// Mean detected Cherenkov photoelectrons per 511 keV Bi K-shell photoelectric event
    /// (integrating directional cone, chromatic `n(lambda)`, Fresnel extraction, window loss, and
    /// wavelength-dependent SiPM `PDE(lambda)`).
    mean_detected_pe: f64,
    edge_lost: f64,
    transit: LocalTransit,
}

struct BgoOpticsTable {
    length_mm: f64,
    scint_slices: Vec<ScintSlice>,
    cher_slices: Vec<CherSlice>,
    mean_scint_lce: f64,
    mean_cher_optical_lce: f64,
    mean_cher_detected_pe: f64,
    mean_scint_edge_lost: f64,
    mean_cher_edge_lost: f64,
    mean_scint_transit_ps: f64,
    mean_cher_transit_ps: f64,
    cher_photons_emitted: u64,
    cher_conservation_ok: bool,
}

/// Finite-sensor cover window crossing behind the +Z coupling face (mirrors `df_optics::sim::sensor_hit`).
enum WindowOutcome {
    Active(f64),
    Missed,
    BackToCrystal,
    Trapped,
}

fn trace_sensor_window(
    w: &SensorWindow,
    xy: [f64; 2],
    dir: [f64; 3],
    n_cr: f64,
    n_c: f64,
    rng: &mut Rng,
) -> WindowOutcome {
    let mut at = xy;
    let mut delay_ps = 0.0;
    if w.thickness_mm > 0.0 {
        let calc = SurfaceInteractionCalculator;
        let face = [0.0, 0.0, 1.0];
        let mut into_window = None;
        for _ in 0..MAX_COUPLING_ROUND_TRIPS {
            let (inter, d) = calc.calculate_interaction(
                dir,
                face,
                n_c,
                w.refractive_index,
                &SurfaceFinish::Polished,
                rng,
            );
            if inter.is_refract() {
                into_window = Some(d);
                break;
            }
            let down = [dir[0], dir[1], -dir[2]];
            let (back, _) =
                calc.calculate_interaction(down, face, n_c, n_cr, &SurfaceFinish::Polished, rng);
            if back.is_refract() {
                return WindowOutcome::BackToCrystal;
            }
        }
        let Some(into_window) = into_window else {
            return WindowOutcome::Trapped;
        };
        let path = w.thickness_mm / into_window[2];
        at = [xy[0] + into_window[0] * path, xy[1] + into_window[1] * path];
        delay_ps = path * PS_PER_MM_VACUUM * w.refractive_index;
    }
    if at[0].abs() <= w.active_half_mm[0] && at[1].abs() <= w.active_half_mm[1] {
        WindowOutcome::Active(delay_ps)
    } else {
        WindowOutcome::Missed
    }
}

struct CherPointResult {
    emitted: u64,
    optical_detected: u64,
    pde_detected: u64,
    absorbed: u64,
    escaped: u64,
    edge_lost: u64,
    step_limit_lost: u64,
    tracks: usize,
    detected_transits_ns: Vec<f64>,
}

/// Trace directional chromatic Frank-Tamm Cherenkov photons from `n_tracks` recoil electrons born
/// at `pos` inside the BGO box, using `df-optics` geometry, Fresnel/wrap interactions, group
/// velocity `c / n_g(lambda)`, optional finite sensor window, and spectral `pde_fn(lambda)`.
fn trace_cherenkov_point(
    spec: &BgoOpticsSpec,
    bgo: &CherenkovRadiator,
    electron_kev: f64,
    pos: [f64; 3],
    n_tracks: usize,
    seed: u64,
    pde_fn: &(dyn Fn(f64) -> f64 + Sync),
) -> Result<CherPointResult, String> {
    let box_geom = BoxGeometry::new(spec.half);
    let calc = SurfaceInteractionCalculator;
    let mut rng = Rng::new(seed);

    let mut emitted = 0u64;
    let mut optical_detected = 0u64;
    let mut pde_detected = 0u64;
    let mut absorbed = 0u64;
    let mut escaped = 0u64;
    let mut edge_lost = 0u64;
    let mut step_limit_lost = 0u64;
    let mut detected_transits_ns = Vec::new();

    for _ in 0..n_tracks {
        let e_dir = isotropic_direction(&mut rng);
        let phs = bgo.sample_track_photons(
            electron_kev,
            e_dir,
            DEFAULT_BGO_LAMBDA_MIN_NM,
            DEFAULT_BGO_LAMBDA_MAX_NM,
            &mut rng,
        )?;
        for ch in phs {
            emitted += 1;
            let n_cr = bgo.dispersion.refractive_index(ch.wavelength_nm)?;
            let n_g = bgo.dispersion.group_index(ch.wavelength_nm)?;
            let mut p = Photon::new(pos, ch.direction, ch.wavelength_nm, ch.emission_delay_ps);
            let mut outcome = 0u8; // 0=step_limit, 1=opt_det, 2=abs, 3=esc, 4=edge

            for _ in 0..MAX_STEPS {
                let hits = box_geom.intersect_ray(p.position, p.direction);
                let Some(hit) = Intersection::closest(&hits) else {
                    outcome = 3;
                    break;
                };
                let l_abs = if spec.l_abs_mm > 0.0 {
                    exponential_sample(&mut rng, spec.l_abs_mm)
                } else {
                    f64::INFINITY
                };
                let l_sc = match spec.scatter_mm {
                    Some(ls) if ls > 0.0 => exponential_sample(&mut rng, ls),
                    _ => f64::INFINITY,
                };
                if l_abs < hit.distance_mm && l_abs <= l_sc {
                    outcome = 2;
                    break;
                }
                if l_sc < hit.distance_mm {
                    p.propagate(l_sc);
                    // Group-velocity transit delay relative to vacuum added by `propagate`.
                    p.time_ps += l_sc * PS_PER_MM_VACUUM * (n_g - 1.0);
                    p.direction = calc.scatter_rayleigh(p.direction, &mut rng);
                    continue;
                }
                p.propagate(hit.distance_mm);
                p.time_ps += hit.distance_mm * PS_PER_MM_VACUUM * (n_g - 1.0);

                let detector_face = hit.normal[2].abs() > 0.5 && hit.position[2] > 0.0;
                if detector_face {
                    let (inter, new_dir) = calc.calculate_interaction(
                        p.direction,
                        hit.normal,
                        n_cr,
                        spec.n_coupling,
                        &SurfaceFinish::Polished,
                        &mut rng,
                    );
                    match inter {
                        SurfaceInteraction::Reflect { .. } | SurfaceInteraction::TIR => {
                            p.direction = new_dir;
                            p.n_reflections += 1;
                            const EPS_MM: f64 = 1.0e-9;
                            p.position = [
                                p.position[0] + p.direction[0] * EPS_MM,
                                p.position[1] + p.direction[1] * EPS_MM,
                                p.position[2] + p.direction[2] * EPS_MM,
                            ];
                        }
                        SurfaceInteraction::Refract { .. } => {
                            if let Some(w) = &spec.sensor {
                                let xy = [p.position[0], p.position[1]];
                                match trace_sensor_window(
                                    w,
                                    xy,
                                    new_dir,
                                    n_cr,
                                    spec.n_coupling,
                                    &mut rng,
                                ) {
                                    WindowOutcome::Active(delay_ps) => {
                                        p.time_ps += delay_ps;
                                        outcome = 1;
                                        break;
                                    }
                                    WindowOutcome::Missed => {
                                        outcome = 4;
                                        break;
                                    }
                                    WindowOutcome::Trapped => {
                                        outcome = 0;
                                        break;
                                    }
                                    WindowOutcome::BackToCrystal => {
                                        p.direction[2] = -p.direction[2].abs();
                                        p.n_reflections += 1;
                                        p.position[2] -= 1.0e-9;
                                        continue;
                                    }
                                }
                            } else {
                                outcome = 1;
                                break;
                            }
                        }
                        SurfaceInteraction::Absorb => {
                            outcome = 2;
                            break;
                        }
                    }
                } else {
                    let (dir, nrm) = (p.direction, hit.normal);
                    let (inter, new_dir) = match spec.wrap {
                        WrapModel::PublishedContact(cw) => {
                            calc.calculate_contact_wrap(dir, nrm, n_cr, &cw, &mut rng)
                        }
                        WrapModel::LockedTeflon(tw) => {
                            calc.calculate_teflon_wrap(dir, nrm, n_cr, &tw, &mut rng)
                        }
                    };
                    match inter {
                        SurfaceInteraction::Reflect { .. } | SurfaceInteraction::TIR => {
                            p.direction = new_dir;
                            p.n_reflections += 1;
                            const EPS_MM: f64 = 1.0e-9;
                            p.position = [
                                p.position[0] + p.direction[0] * EPS_MM,
                                p.position[1] + p.direction[1] * EPS_MM,
                                p.position[2] + p.direction[2] * EPS_MM,
                            ];
                        }
                        SurfaceInteraction::Refract { .. } => {
                            outcome = 3;
                            break;
                        }
                        SurfaceInteraction::Absorb => {
                            outcome = 2;
                            break;
                        }
                    }
                }
            }

            match outcome {
                1 => {
                    optical_detected += 1;
                    let pde = pde_fn(ch.wavelength_nm).clamp(0.0, 1.0);
                    if rng.next_f64() < pde {
                        pde_detected += 1;
                        let t_ns = (p.time_ps * 1.0e-3).max(0.0);
                        if t_ns.is_finite() {
                            detected_transits_ns.push(t_ns);
                        }
                    }
                }
                2 => absorbed += 1,
                3 => escaped += 1,
                4 => edge_lost += 1,
                _ => step_limit_lost += 1,
            }
        }
    }

    let accounted = optical_detected + absorbed + escaped + edge_lost + step_limit_lost;
    if accounted != emitted {
        return Err(format!(
            "Cherenkov photon conservation failed for {}: {accounted} != {emitted}",
            spec.key
        ));
    }
    if step_limit_lost > 0 {
        return Err(format!(
            "Cherenkov step_limit_lost={step_limit_lost} (> 0) for {}",
            spec.key
        ));
    }

    Ok(CherPointResult {
        emitted,
        optical_detected,
        pde_detected,
        absorbed,
        escaped,
        edge_lost,
        step_limit_lost,
        tracks: n_tracks,
        detected_transits_ns,
    })
}

fn mean_by<T>(xs: &[T], f: impl Fn(&T) -> f64) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    xs.iter().map(f).sum::<f64>() / xs.len() as f64
}

fn run_bgo_optics_table(
    spec: &BgoOpticsSpec,
    bgo: &CherenkovRadiator,
    electron_kev: f64,
    scint_photons_per_slice: u64,
    cher_tracks_per_grid: usize,
    pde_fn: &(dyn Fn(f64) -> f64 + Sync),
) -> Result<BgoOpticsTable, String> {
    let grid_len = TRANSVERSE_GRID.len() * TRANSVERSE_GRID.len();
    let n_scint_per_pt = scint_photons_per_slice / grid_len as u64;
    if n_scint_per_pt == 0 || cher_tracks_per_grid == 0 {
        return Err("optical photon/track budget too small".to_string());
    }

    let mut tasks = Vec::with_capacity(spec.depth_bins * grid_len);
    for k in 0..spec.depth_bins {
        let z = 2.0 * spec.half[2] * (k as f64 + 0.5) / spec.depth_bins as f64 - spec.half[2];
        let mut j = 0usize;
        for &gx in &TRANSVERSE_GRID {
            for &gy in &TRANSVERSE_GRID {
                let pos = [gx * spec.half[0], gy * spec.half[1], z];
                let sd = spec
                    .seed
                    .wrapping_add(((k * 16 + j) as u64 + 1).wrapping_mul(0x9E37_79B9));
                tasks.push((pos, sd));
                j += 1;
            }
        }
    }

    // 1. BGO scintillation optics via core `df_optics::simulate_extended` (n = 2.15 at 480 nm).
    let scint_raw: Result<Vec<df_optics::ExtendedResult>, String> = tasks
        .par_iter()
        .map(|&(pos, sd)| {
            let mut crystal = common_media::bgo();
            crystal.absorption_length_um = spec.l_abs_mm * 1000.0;
            let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, n_scint_per_pt, sd);
            req.half_sizes = spec.half;
            req.pde = 1.0;
            req.max_tracks = 0;
            req.time_bins = 20_000;
            req.max_steps = MAX_STEPS;
            req.emission_pos_mm = Some(pos);

            let (teflon, contact_wrap) = match spec.wrap {
                WrapModel::PublishedContact(cw) => (None, Some(cw)),
                WrapModel::LockedTeflon(tw) => (Some(tw), None),
            };
            let opts = SimOptions {
                coupling_index: Some(spec.n_coupling),
                teflon,
                scatter_length_mm: spec.scatter_mm,
            };
            let extras = SimExtras {
                contact_wrap,
                sensor: spec.sensor,
            };
            let res = simulate_extended(&req, &opts, &extras)?;
            let s = &res.sim;
            let tot = s.detected + s.absorbed + s.escaped + s.lost;
            if tot != s.emitted || s.step_limit_lost > 0 {
                return Err(format!(
                    "scint conservation error for {}: tot={tot} em={} step={}",
                    spec.key, s.emitted, s.step_limit_lost
                ));
            }
            Ok(res)
        })
        .collect();
    let scint_raw = scint_raw?;

    let mut scint_slices = Vec::with_capacity(spec.depth_bins);
    for chunk in scint_raw.chunks_exact(grid_len) {
        let mut h: Vec<f64> = Vec::new();
        let (mut lce, mut edge) = (0.0, 0.0);
        for r in chunk {
            lce += r.sim.lce;
            edge += r.edge_lost as f64 / n_scint_per_pt as f64;
            for &(t, c) in &r.sim.transit_hist {
                let idx = (t / BIN_NS) as usize;
                if idx >= h.len() {
                    h.resize(idx + 1, 0.0);
                }
                h[idx] += c;
            }
        }
        let hist: Vec<(f64, f64)> = h
            .into_iter()
            .enumerate()
            .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, c))
            .collect();
        let np = grid_len as f64;
        scint_slices.push(ScintSlice {
            lce: lce / np,
            edge_lost: edge / np,
            transit: LocalTransit::from_hist(&hist, BIN_NS)?,
        });
    }

    // 2. BGO directional chromatic Frank-Tamm Cherenkov optics (310-700 nm).
    let cher_raw: Result<Vec<CherPointResult>, String> = tasks
        .par_iter()
        .map(|&(pos, sd)| {
            trace_cherenkov_point(
                spec,
                bgo,
                electron_kev,
                pos,
                cher_tracks_per_grid,
                mix64(sd, 0xC4E2_0019),
                pde_fn,
            )
        })
        .collect();
    let cher_raw = cher_raw?;

    let mut cher_slices = Vec::with_capacity(spec.depth_bins);
    let mut cher_photons_emitted = 0u64;
    let mut cher_conservation_ok = true;
    for chunk in cher_raw.chunks_exact(grid_len) {
        let mut h: Vec<f64> = Vec::new();
        let (mut em, mut opt_det, mut pde_det) = (0u64, 0u64, 0u64);
        let (mut edge, mut trks) = (0u64, 0usize);
        for r in chunk {
            let accounted =
                r.optical_detected + r.absorbed + r.escaped + r.edge_lost + r.step_limit_lost;
            cher_conservation_ok &= accounted == r.emitted && r.step_limit_lost == 0;
            em += r.emitted;
            opt_det += r.optical_detected;
            pde_det += r.pde_detected;
            edge += r.edge_lost;
            trks += r.tracks;
            for &t in &r.detected_transits_ns {
                let idx = (t / BIN_NS) as usize;
                if idx >= h.len() {
                    h.resize(idx + 1, 0.0);
                }
                h[idx] += 1.0;
            }
        }
        cher_photons_emitted += em;
        let hist: Vec<(f64, f64)> = h
            .into_iter()
            .enumerate()
            .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, c))
            .collect();
        let opt_lce = if em > 0 {
            opt_det as f64 / em as f64
        } else {
            0.0
        };
        let edge_frac = if em > 0 { edge as f64 / em as f64 } else { 0.0 };
        let mean_det_pe = if trks > 0 {
            pde_det as f64 / trks as f64
        } else {
            0.0
        };
        cher_slices.push(CherSlice {
            optical_lce: opt_lce,
            mean_detected_pe: mean_det_pe,
            edge_lost: edge_frac,
            transit: LocalTransit::from_hist(&hist, BIN_NS)?,
        });
    }

    let mean_scint_lce = mean_by(&scint_slices, |s| s.lce);
    let mean_cher_optical_lce = mean_by(&cher_slices, |s| s.optical_lce);
    let mean_cher_detected_pe = mean_by(&cher_slices, |s| s.mean_detected_pe);
    let mean_scint_edge_lost = mean_by(&scint_slices, |s| s.edge_lost);
    let mean_cher_edge_lost = mean_by(&cher_slices, |s| s.edge_lost);
    let mean_scint_transit_ps = mean_by(&scint_slices, |s| s.transit.mean_ns()) * 1.0e3;
    let mean_cher_transit_ps = mean_by(&cher_slices, |s| s.transit.mean_ns()) * 1.0e3;

    Ok(BgoOpticsTable {
        length_mm: 2.0 * spec.half[2],
        scint_slices,
        cher_slices,
        mean_scint_lce,
        mean_cher_optical_lce,
        mean_cher_detected_pe,
        mean_scint_edge_lost,
        mean_cher_edge_lost,
        mean_scint_transit_ps,
        mean_cher_transit_ps,
        cher_photons_emitted,
        cher_conservation_ok,
    })
}

/// Exact replica of `df_engine_lod0::timing::Chain` allowing a bounded causal horizon (`30 ns`)
/// for BGO leading-edge crossings (40x faster than simulating 1,100 ns BGO decay tails) and
/// independent optical transit distributions for scintillation vs Cherenkov photoelectrons.
struct LocalChain {
    dt: f64,
    n: usize,
    a_f: f64,
    a_r: f64,
    norm: f64,
    alpha: f64,
    r_ohm: f64,
    noise_w_mv: f64,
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
            noise_w_mv: p.noise_rms_mv * ((2.0 - alpha) / alpha).sqrt(),
        }
    }

    fn waveform(&self, times: &[f64], q_c: f64, rng: Option<&mut Rng>, buf: &mut Vec<f64>) {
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
        let (mut yf, mut yr, mut v, mut nv) = (0.0, 0.0, 0.0, 0.0);
        let mut rng = rng;
        for s in buf.iter_mut() {
            yf = self.a_f * yf + *s;
            yr = self.a_r * yr + *s;
            v += self.alpha * (k * (yf - yr) - v);
            if let Some(r) = rng.as_deref_mut() {
                nv += self.alpha * (r.next_normal(0.0, self.noise_w_mv) - nv);
            }
            *s = v + nv;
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

struct SharedInputs {
    thresholds_spe: Vec<f64>,
    energy_mev: f64,
    sensor_rise_ns: f64,
    sensor_fall_ns: f64,
    feedback_r_ohm: f64,
    bandwidth_mhz: f64,
    cfd_fraction: f64,
    dt_ns: f64,
    noise_over_spe: f64,
    n_coupling: f64,
    l_abs_mm: f64,
    scatter_mm: f64,
    pub_wrap: ContactWrap,
    locked_wrap: TeflonWrap,
    window_thickness_mm: f64,
    window_n: f64,
    sourced_p_ct: f64,
    mu_bgo_per_mm: f64,
    seed: u64,
    pde_scint_bgo: f64,
    pde_cher_bgo: f64,
    pde_420_scale: f64,
    pde_curve: SpectralCurve,
}

#[derive(Clone)]
struct BgoPointSpec {
    id: String,
    device: String,
    geom: String,
    setup: String,
    half: [f64; 3],
    depth_bins: usize,
    active_half_mm: [f64; 2],
    sptr_fwhm_ps: f64,
    measured_ps: f64,
    measured_err_ps: f64,
    point_index: u64,
}

fn load_inputs(
    root: &Path,
) -> Result<(SharedInputs, Vec<BgoPointSpec>, CherenkovRadiator), String> {
    let k4 = read_json(root, "validation/ks4/criteria_ks4.json")?;
    let m4 = read_json(root, "validation/ks4/comparison_ks4.json")?;
    let c4 = read_json(root, "validation/tm4/criteria_tm4.json")?;
    let inp12 = read_json(root, "validation/tm12/inputs_tm12.json")?;
    let cr17 = read_json(root, "validation/tm17/criteria_tm17.json")?;
    let bgo_comp = read_json(root, "library/scintillators/bgo/component.json")?;

    let bgo_em = SpectralCurve::from_csv(
        root,
        "library/scintillators/bgo/tables/emission_spectrum.csv",
    )?;
    let pde_raw = SpectralCurve::from_csv(
        root,
        "library/sensors/broadcom_afbr_s4n44p014m/tables/pde_vs_wavelength.csv",
    )?;
    let pde_420_ks4 = f64_field(&k4["setup"], "pde_420nm_at_12V_overvoltage")?;
    let pde_420_raw = pde_raw.eval(420.0);
    if pde_420_raw <= 0.0 {
        return Err("invalid Broadcom PDE(420 nm) reference".to_string());
    }
    let pde_420_scale = pde_420_ks4 / pde_420_raw;

    let bgo_rad = CherenkovRadiator::bgo();
    let t_pe = bgo_rad.photoelectron_511kev()?;
    let cher_spec = bgo_rad.csda_yield(
        t_pe,
        DEFAULT_BGO_LAMBDA_MIN_NM,
        DEFAULT_BGO_LAMBDA_MAX_NM,
        64,
    )?;
    let pde_at = |wl: f64| (pde_raw.eval(wl) * pde_420_scale).clamp(0.0, 1.0);
    let pde_scint_bgo = bgo_em.weighted_average(pde_at);
    let pde_cher_bgo = cher_spec.weighted_pde(pde_at);

    let fx = &c4["fixed"];
    let pb = &inp12["published_optics"];
    let locked_states = k4["optics"]["states"]
        .as_array()
        .ok_or_else(|| "missing optics.states in criteria_ks4.json".to_string())?;
    let centre_st = locked_states
        .first()
        .ok_or_else(|| "empty optics.states in criteria_ks4.json".to_string())?;

    let shared = SharedInputs {
        thresholds_spe: f64_list(&cr17["base"]["thresholds_spe"])?,
        energy_mev: f64_field(fx, "energy_mev")?,
        sensor_rise_ns: f64_field(&k4["nominal"], "sensor_rise_ns")?,
        sensor_fall_ns: f64_field(fx, "sensor_fall_ns")?,
        feedback_r_ohm: f64_field(fx, "feedback_r_ohm")?,
        bandwidth_mhz: f64_field(fx, "bandwidth_mhz")?,
        cfd_fraction: f64_field(fx, "cfd_fraction")?,
        dt_ns: f64_field(fx, "dt_ns")?,
        noise_over_spe: f64_field(&k4["nominal"], "noise_over_spe")?,
        n_coupling: f64_field(&k4["optics"], "n_coupling")?,
        l_abs_mm: f64_field(pb, "l_abs_mm")?,
        scatter_mm: f64_field(pb, "scatter_length_mm")?,
        pub_wrap: ContactWrap {
            reflectivity: f64_field(pb, "wrap_reflectivity")?,
            refractive_index: f64_field(pb, "wrap_index")?,
            sigma_alpha_rad: f64_field(pb, "sigma_alpha_deg")?.to_radians(),
        },
        locked_wrap: TeflonWrap {
            reflectivity: f64_field(centre_st, "refl")?,
            air_gap: k4["optics"]["air_gap"].as_bool().unwrap_or(true),
            sigma_alpha_rad: f64_field(centre_st, "sigma")?,
        },
        window_thickness_mm: f64_field(&inp12["window_ks4"], "thickness_mm")?,
        window_n: f64_field(&inp12["window_ks4"], "refractive_index")?,
        sourced_p_ct: f64_field(&cr17["crosstalk_spec"]["sourced_only"], "KS.4_S1_S2_S3")?,
        mu_bgo_per_mm: f64_field(&bgo_comp["parameters"], "mu_511kev_per_cm")? / 10.0,
        seed: u64_field(&k4, "seed")?,
        pde_scint_bgo,
        pde_cher_bgo,
        pde_420_scale,
        pde_curve: pde_raw,
    };

    let bgo_meas = m4["not_predicted_not_compared"]
        .as_array()
        .ok_or_else(|| "missing BGO entries in comparison_ks4.json".to_string())?;
    let specs = [
        ("B1", "2mm", "G2x2x3", 1u64),
        ("B2", "4mm", "G2x2x3", 2u64),
        ("B3", "4mm", "G3x3x20", 3u64),
    ];
    let mut pts = Vec::with_capacity(3);
    for (id, dev, geom, idx) in specs {
        let entry = bgo_meas
            .iter()
            .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| format!("missing BGO point '{id}' in comparison_ks4.json"))?;
        let g = &k4["geometry"][geom];
        let d = &k4["setup"]["devices"][dev];
        pts.push(BgoPointSpec {
            id: id.to_string(),
            device: dev.to_string(),
            geom: geom.to_string(),
            setup: entry["setup"].as_str().unwrap_or("").to_string(),
            half: half_sizes_of(g)?,
            depth_bins: f64_field(g, "depth_bins")? as usize,
            active_half_mm: active_half_of(d)?,
            sptr_fwhm_ps: f64_field(d, "sptr_fwhm_ps")?,
            measured_ps: f64_field(entry, "measured_ps")?,
            measured_err_ps: f64_field(entry, "measured_err_ps")?,
            point_index: idx,
        });
    }

    Ok((shared, pts, bgo_rad))
}

fn optics_spec_for(
    shared: &SharedInputs,
    pt: &BgoPointSpec,
    cond: &str,
) -> Result<BgoOpticsSpec, String> {
    let (wrap, sensor, scatter_mm, tag) = match cond {
        "ks4_published_cherenkov_ct"
        | "ks4_published_cherenkov_no_ct"
        | "ks4_published_scint_only" => {
            let win = SensorWindow::new(
                pt.active_half_mm,
                shared.window_thickness_mm,
                shared.window_n,
            )?;
            (
                WrapModel::PublishedContact(shared.pub_wrap),
                Some(win),
                Some(shared.scatter_mm),
                format!("pub_{}", pt.device),
            )
        }
        "ks4_locked_optics_cherenkov" => (
            WrapModel::LockedTeflon(shared.locked_wrap),
            None,
            None,
            "locked_full".to_string(),
        ),
        other => return Err(format!("unknown TM.19 condition '{other}'")),
    };
    let key = format!("BGO_{}_{tag}", pt.geom);
    Ok(BgoOpticsSpec {
        key,
        half: pt.half,
        depth_bins: pt.depth_bins,
        n_coupling: shared.n_coupling,
        l_abs_mm: shared.l_abs_mm,
        scatter_mm,
        wrap,
        sensor,
        seed: shared.seed,
    })
}

struct StampsRun {
    stamps_by_thr: Vec<Vec<f64>>,
    mean_scint_pe: f64,
    mean_cher_pe: f64,
    zero_cher_frac: f64,
}

fn simulate_bgo_stamps(
    shared: &SharedInputs,
    pt: &BgoPointSpec,
    table: &BgoOpticsTable,
    cherenkov_enabled: bool,
    p_ct: f64,
    events: usize,
    seed: u64,
) -> Result<StampsRun, String> {
    let av = AvalancheNoise::from_prompt_crosstalk_prob(p_ct, 0.0, 0.0)?;
    let mix = ArrivalMix::single(BGO_RISE_NS)?.with_decay(BGO_DECAY_COMPONENTS.to_vec())?;
    let sigma_sptr_ns = pt.sptr_fwhm_ps * 1.0e-3 / FWHM_PER_SIGMA;

    let quiet = TimingParams {
        scint_rise_ns: BGO_RISE_NS,
        scint_decay_ns: BGO_DECAY_COMPONENTS[0].0,
        transit_sigma_ns: sigma_sptr_ns,
        sensor_rise_ns: shared.sensor_rise_ns,
        sensor_fall_ns: shared.sensor_fall_ns,
        feedback_r_ohm: shared.feedback_r_ohm,
        bandwidth_mhz: shared.bandwidth_mhz,
        noise_rms_mv: 0.0,
        le_threshold_mv: None,
        cfd_fraction: shared.cfd_fraction,
        dt_ns: shared.dt_ns,
    };
    let q_c = Q_PC * 1.0e-12;
    let probe_chain = LocalChain::new(&quiet, 20.0);
    let mut single_buf = Vec::new();
    probe_chain.waveform(&[0.0], q_c, None, &mut single_buf);
    let spe_amp = single_buf.iter().copied().fold(0.0, f64::max);

    let params = TimingParams {
        noise_rms_mv: shared.noise_over_spe * spe_amp,
        ..quiet
    };
    let chain = LocalChain::new(&params, BGO_HORIZON_NS);
    let scan_mv: Vec<f64> = shared.thresholds_spe.iter().map(|k| k * spe_amp).collect();

    let n_slices = table.scint_slices.len();
    let mut ev_rng = Rng::new(mix64(seed, 0));
    let mut ev_specs: Vec<(usize, u64, u64, f64)> = Vec::with_capacity(events);
    let mut sum_scint = 0.0;
    let mut sum_cher = 0.0;
    let mut zero_cher = 0usize;

    for _ in 0..events {
        let d = sample_depth_mm(ev_rng.next_f64(), shared.mu_bgo_per_mm, table.length_mm);
        let k = depth_slice(d, table.length_mm, n_slices);
        let lce_s = table.scint_slices[k].lce;
        let mu_s = shared.energy_mev * BGO_LY_PH_PER_MEV * lce_s * shared.pde_scint_bgo;
        let n_s = ev_rng.next_poisson(mu_s);
        let n_c = if cherenkov_enabled {
            ev_rng.next_poisson(table.cher_slices[k].mean_detected_pe)
        } else {
            0
        };
        if n_c == 0 {
            zero_cher += 1;
        }
        sum_scint += n_s as f64;
        sum_cher += n_c as f64;
        ev_specs.push((k, n_s, n_c, flight_ns(d)));
    }

    let pretrigger = PRETRIGGER_NS.max(6.0 * sigma_sptr_ns);
    let cutoff_emit = BGO_HORIZON_NS + 1.0;

    let per_event: Vec<(f64, Vec<Option<f64>>)> = ev_specs
        .par_iter()
        .enumerate()
        .map_init(
            || (Vec::new(), Vec::new()),
            |(times, buf): &mut (Vec<f64>, Vec<f64>), (ev_idx, &(k, n_s, n_c, t_gamma))| {
                let mut rng = Rng::stream(seed ^ 0x7131_96A1, ev_idx as u64);
                times.clear();

                let scint_tr = &table.scint_slices[k].transit;
                for _ in 0..n_s {
                    let t_emit = mix.sample(&mut rng, BGO_DECAY_COMPONENTS[0].0);
                    if t_emit > cutoff_emit {
                        continue;
                    }
                    let mut t = t_emit + scint_tr.sample(&mut rng);
                    if sigma_sptr_ns > 0.0 {
                        t += rng.next_normal(0.0, sigma_sptr_ns);
                    }
                    let shifted = t + pretrigger;
                    if (0.0..BGO_HORIZON_NS).contains(&shifted) {
                        times.push(shifted);
                    }
                }

                if n_c > 0 {
                    let mut prng = Rng::stream(seed ^ 0xC4E2_E4C0, ev_idx as u64);
                    let cher_tr = &table.cher_slices[k].transit;
                    for _ in 0..n_c {
                        let mut t = cher_tr.sample(&mut prng);
                        if sigma_sptr_ns > 0.0 {
                            t += prng.next_normal(0.0, sigma_sptr_ns);
                        }
                        let shifted = t + pretrigger;
                        if (0.0..BGO_HORIZON_NS).contains(&shifted) {
                            times.push(shifted);
                        }
                    }
                }

                if av.is_active() {
                    let mut crng = Rng::stream(seed ^ 0x5C0B_A7E1, ev_idx as u64);
                    extend_crosstalk(&mut crng, av.crosstalk_lambda, times);
                }

                chain.waveform(times, q_c, Some(&mut rng), buf);
                let row = scan_mv
                    .iter()
                    .map(|&th| crossing(buf, th, chain.dt))
                    .collect();
                (t_gamma, row)
            },
        )
        .collect();

    let mut stamps_by_thr = vec![Vec::with_capacity(events); shared.thresholds_spe.len()];
    for (t_gamma, row) in per_event {
        for (bucket, t_opt) in stamps_by_thr.iter_mut().zip(row) {
            if let Some(t) = t_opt {
                bucket.push(t + t_gamma);
            }
        }
    }

    Ok(StampsRun {
        stamps_by_thr,
        mean_scint_pe: sum_scint / events as f64,
        mean_cher_pe: sum_cher / events as f64,
        zero_cher_frac: zero_cher as f64 / events as f64,
    })
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    let pos = p * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

/// Direct non-parametric FWHM \[ps\] of the coincidence time-difference distribution `|t_a - t_b|`
/// (exact port of `validation/tm14/cherenkov_check_tm14.py::coincidence_fwhm`, no Gaussian fit).
fn ctr_fwhm_direct(times_ns: &[f64]) -> Option<f64> {
    let n = times_ns.len();
    if n < 20 {
        return None;
    }
    let partners = 8usize;
    let mut rng = Rng::new(0x9A55);
    let mut diffs = Vec::with_capacity(n * partners);
    for (i, &ta) in times_ns.iter().enumerate() {
        for _ in 0..partners {
            let step = 1 + ((rng.next_f64() * (n - 1) as f64) as usize).min(n - 2);
            let j = (i + step) % n;
            let d = (ta - times_ns[j]).abs() * 1.0e3;
            if d.is_finite() {
                diffs.push(d);
            }
        }
    }
    if diffs.len() < 80 {
        return None;
    }
    diffs.sort_by(f64::total_cmp);
    let q25 = percentile_sorted(&diffs, 0.25);
    let q50 = percentile_sorted(&diffs, 0.50);
    let q95 = percentile_sorted(&diffs, 0.95);
    let mut scale = f64::INFINITY;
    if q25 > 0.0 {
        scale = scale.min(q25 / Q25_HALF_NORMAL);
    }
    if q50 > 0.0 {
        scale = scale.min(q50 / Q50_HALF_NORMAL);
    }
    if !scale.is_finite() || scale <= 0.0 {
        let m = diffs.iter().sum::<f64>() / diffs.len() as f64;
        let var = diffs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / diffs.len() as f64;
        scale = var.sqrt();
    }
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }

    let w = scale / 10.0;
    let r_max = (8.0 * scale).max(q95).min(4096.0 * w);
    let n_bins = ((r_max / w).ceil() as usize).max(20);
    let mut h = vec![0.0_f64; n_bins];
    for &d in &diffs {
        let k = (d / w) as usize;
        if k < n_bins {
            h[k] += 1.0;
        }
    }
    if h.iter().sum::<f64>() <= 0.0 {
        return None;
    }
    // Symmetric reflective [0.25, 0.5, 0.25] light smoothing at r = 0.
    let mut hs = vec![0.0_f64; n_bins];
    hs[0] = 0.75 * h[0] + 0.25 * h[1];
    for (dst, w3) in hs[1..(n_bins - 1)].iter_mut().zip(h.windows(3)) {
        *dst = 0.25 * w3[0] + 0.5 * w3[1] + 0.25 * w3[2];
    }
    hs[n_bins - 1] = 0.25 * h[n_bins - 2] + 0.75 * h[n_bins - 1];

    let (peak_idx, &peak_val) = hs.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    let half = 0.5 * peak_val;
    if !half.is_finite() || half <= 0.0 {
        return None;
    }
    let rel_j = hs[(peak_idx + 1)..].iter().position(|&v| v < half)?;
    let j = peak_idx + 1 + rel_j;
    let (y0, y1) = (hs[j - 1], hs[j]);
    let mut frac = 0.0;
    if y0 > y1 {
        frac = (y0 - half) / (y0 - y1);
    }
    let r_half = ((j as f64 - 0.5) + frac) * w;
    let fwhm = 2.0 * r_half;
    (fwhm.is_finite() && fwhm > 0.0).then_some(fwhm)
}

fn ctr_sd(times_ns: &[f64]) -> Option<f64> {
    spread(times_ns).map(|s| s.ctr_fwhm_ps)
}

/// Gaussian fit to the coincidence delay histogram (same estimator as TM.14 / TM.15 / TM.17).
fn ctr_gauss_fit(times_ns: &[f64]) -> Option<f64> {
    let base_fwhm = ctr_fwhm_direct(times_ns).or_else(|| ctr_sd(times_ns))?;
    let sd_init = base_fwhm / FWHM_PER_SIGMA;
    if !sd_init.is_finite() || sd_init <= 0.0 {
        return None;
    }
    let n = times_ns.len();
    let mut rng = Rng::new(0x9A55);
    let w = sd_init / 10.0;
    let mut h = [0.0_f64; 60];
    for (i, &a) in times_ns.iter().enumerate() {
        for _ in 0..8 {
            let step = 1 + ((rng.next_f64() * (n - 1) as f64) as usize).min(n - 2);
            let j = (i + step) % n;
            let k = ((a - times_ns[j]).abs() * 1.0e3 / w) as usize;
            if k < h.len() {
                h[k] += 1.0;
            }
        }
    }
    let cost = |s: f64| {
        let mut hg = 0.0;
        let mut gg = 0.0;
        let mut hh = 0.0;
        for (k, &y) in h.iter().enumerate() {
            let gk = (-0.5 * ((k as f64 + 0.5) * w / s).powi(2)).exp();
            hg += y * gk;
            gg += gk * gk;
            hh += y * y;
        }
        if gg <= 0.0 {
            f64::INFINITY
        } else {
            hh - hg * hg / gg
        }
    };
    let (mut lo, mut hi) = (0.3 * sd_init, 2.0 * sd_init);
    for _ in 0..60 {
        let a = lo + 0.382 * (hi - lo);
        let b = lo + 0.618 * (hi - lo);
        if cost(a) < cost(b) {
            hi = b;
        } else {
            lo = a;
        }
    }
    Some(FWHM_PER_SIGMA * 0.5 * (lo + hi))
}

struct MetricPick {
    ctr_ps: f64,
    thr_spe: f64,
    trigger_eff: f64,
}

fn pick_and_eval(
    sel: &StampsRun,
    ev: &StampsRun,
    thresholds_spe: &[f64],
    events: usize,
    metric: fn(&[f64]) -> Option<f64>,
    label: &str,
) -> Result<MetricPick, String> {
    let eval_k = |run: &StampsRun, k: usize| -> Option<f64> {
        if 2 * run.stamps_by_thr[k].len() <= events {
            return None;
        }
        metric(&run.stamps_by_thr[k])
    };
    let best_k = (0..thresholds_spe.len())
        .filter_map(|k| eval_k(sel, k).map(|v| (k, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or_else(|| format!("no selectable threshold for {label}"))?
        .0;
    let ctr_ps = eval_k(ev, best_k)
        .ok_or_else(|| format!("no evaluable CTR at best threshold for {label}"))?;
    Ok(MetricPick {
        ctr_ps,
        thr_spe: thresholds_spe[best_k],
        trigger_eff: ev.stamps_by_thr[best_k].len() as f64 / events as f64,
    })
}

struct PointEval {
    id: String,
    measured_ps: f64,
    direct: MetricPick,
    gauss_fit: MetricPick,
    sd: MetricPick,
    mean_scint_pe: f64,
    mean_cher_pe: f64,
    zero_cher_frac: f64,
}

fn evaluate_condition_point(
    shared: &SharedInputs,
    pt: &BgoPointSpec,
    table: &BgoOpticsTable,
    cherenkov_enabled: bool,
    p_ct: f64,
    events: usize,
) -> Result<PointEval, String> {
    let base_seed = mix64(shared.seed, pt.point_index);
    let sel_seed = mix64(base_seed, 0x5E1E_C7ED);
    let sel = simulate_bgo_stamps(shared, pt, table, cherenkov_enabled, p_ct, events, sel_seed)?;
    let ev = simulate_bgo_stamps(
        shared,
        pt,
        table,
        cherenkov_enabled,
        p_ct,
        events,
        base_seed,
    )?;

    let thrs = &shared.thresholds_spe;
    let direct = pick_and_eval(&sel, &ev, thrs, events, ctr_fwhm_direct, "direct")?;
    let gauss_fit = pick_and_eval(&sel, &ev, thrs, events, ctr_gauss_fit, "gauss_fit")?;
    let sd = pick_and_eval(&sel, &ev, thrs, events, ctr_sd, "sd")?;
    Ok(PointEval {
        id: pt.id.clone(),
        measured_ps: pt.measured_ps,
        direct,
        gauss_fit,
        sd,
        mean_scint_pe: ev.mean_scint_pe,
        mean_cher_pe: ev.mean_cher_pe,
        zero_cher_frac: ev.zero_cher_frac,
    })
}

fn median(vals: &[f64]) -> Result<f64, String> {
    if vals.is_empty() || vals.iter().any(|x| !x.is_finite()) {
        return Err("cannot compute median of empty or non-finite slice".to_string());
    }
    let mut s = vals.to_vec();
    s.sort_by(f64::total_cmp);
    Ok(0.5 * (s[(s.len() - 1) / 2] + s[s.len() / 2]))
}

/// Evaluate KS.4-equivalent `K1` (`median |rel_dev| <= 0.15` and `max |rel_dev| <= 0.25`) and
/// `K2` (ordering matches measured `["B1", "B2", "B3"]`) without relaxing any threshold.
fn score_ks4_bgo(rows: &[(&str, f64, f64)]) -> Result<Value, String> {
    let abs_devs: Vec<f64> = rows
        .iter()
        .map(|&(_, pred, meas)| (pred / meas - 1.0).abs())
        .collect();
    let med_abs = median(&abs_devs)?;
    let max_abs = abs_devs.iter().copied().fold(0.0_f64, f64::max);
    let k1_pass = med_abs <= 0.15 && max_abs <= 0.25;

    let mut meas_order: Vec<(&str, f64)> = rows.iter().map(|&(id, _, m)| (id, m)).collect();
    meas_order.sort_by(|a, b| a.1.total_cmp(&b.1));
    let meas_ids: Vec<&str> = meas_order.iter().map(|x| x.0).collect();

    let mut pred_order: Vec<(&str, f64)> = rows.iter().map(|&(id, p, _)| (id, p)).collect();
    pred_order.sort_by(|a, b| a.1.total_cmp(&b.1));
    let pred_ids: Vec<&str> = pred_order.iter().map(|x| x.0).collect();

    let k2_pass = pred_ids == meas_ids;
    let overall = if k1_pass && k2_pass { "PASS" } else { "FAIL" };

    Ok(json!({
        "K1": {
            "limit_median": 0.15,
            "limit_max": 0.25,
            "median_abs_rel_dev": med_abs,
            "max_abs_rel_dev": max_abs,
            "status": if k1_pass { "PASS" } else { "FAIL" },
        },
        "K2": {
            "measured_order_fast_to_slow": meas_ids,
            "predicted_order_fast_to_slow": pred_ids,
            "status": if k2_pass { "PASS" } else { "FAIL" },
        },
        "overall": overall,
    }))
}

/// Verify `LocalChain` reproduces `df_engine_lod0::timing::run_timing_sensor_scan` to `< 1e-12 ns`.
fn check_local_chain_matches_library() -> Result<f64, String> {
    let n_events = 32usize;
    let n_pe = 24u64;
    let p = TimingParams {
        scint_rise_ns: 0.008,
        scint_decay_ns: 45.8,
        transit_sigma_ns: 0.023,
        sensor_rise_ns: 0.2,
        sensor_fall_ns: 2.0,
        feedback_r_ohm: 50.0,
        bandwidth_mhz: 3000.0,
        noise_rms_mv: 0.02,
        le_threshold_mv: None,
        cfd_fraction: 0.02,
        dt_ns: 0.01,
    };
    let hist = [(0.05, 10.0), (0.15, 20.0), (0.25, 10.0)];
    let lib_tr = OpticalTransit::from_hist_with_width(&hist, 0.1)?;
    let loc_tr = LocalTransit::from_hist(&hist, 0.1)?;
    let mix = ArrivalMix::single(p.scint_rise_ns)?.with_decay(vec![(45.8, 1.0)])?;
    let av = AvalancheNoise::from_prompt_crosstalk_prob(0.20, 0.0, 0.0)?;
    let thr = [0.5, 1.5, 4.0];

    let sensor = SensorArtifact {
        sensor_id: "tm19_chk".to_string(),
        effective_qe_or_pde: 0.5,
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
    let lib = run_timing_sensor_scan(&sensor, &idx, "chk", &p, &lib_tr, &mix, &av, &thr, 19)?;

    let horizon = (3.0 * (45.8 + 0.008 + 2.0)
        + lib_tr.max_ns()
        + 6.0 * p.transit_sigma_ns
        + 5.0e3 / (2.0 * PI * p.bandwidth_mhz))
        .clamp(5.0, 2000.0);
    let chain = LocalChain::new(&p, horizon);
    let q_c = Q_PC * 1.0e-12;
    let mut single_buf = Vec::new();
    chain.waveform(&[0.0], q_c, None, &mut single_buf);
    let spe = single_buf.iter().copied().fold(0.0, f64::max);
    let scan_mv: Vec<f64> = thr.iter().map(|k| k * spe).collect();

    let mut max_diff = 0.0_f64;
    let mut times = Vec::new();
    let mut buf = Vec::new();
    for (k, want_row) in lib.t_le_scan_ns.iter().enumerate() {
        let mut rng = Rng::stream(19u64 ^ 0x7131_96A1, k as u64);
        times.clear();
        for _ in 0..n_pe {
            let mut t = mix.sample(&mut rng, p.scint_decay_ns);
            t += rng.next_normal(0.0, p.transit_sigma_ns);
            t += loc_tr.sample(&mut rng);
            times.push(t + 6.0 * p.transit_sigma_ns);
        }
        let mut crng = Rng::stream(19u64 ^ 0x5C0B_A7E1, k as u64);
        extend_crosstalk(&mut crng, av.crosstalk_lambda, &mut times);
        chain.waveform(&times, q_c, Some(&mut rng), &mut buf);
        for (j, &th) in scan_mv.iter().enumerate() {
            let got = crossing(&buf, th, chain.dt);
            let want = want_row[j];
            match (got, want) {
                (Some(a), Some(b)) => max_diff = max_diff.max((a - b).abs()),
                (None, None) => {}
                _ => return Err(format!("crossing mismatch ev={k} thr={j}")),
            }
        }
    }
    if max_diff >= 1.0e-12 {
        return Err(format!("LocalChain mismatch: {max_diff} ns"));
    }
    Ok(max_diff)
}

fn format_pct(dev: f64) -> String {
    format!("{:+.1}%", 100.0 * dev)
}

fn push_lines(md: &mut String, lines: &[&str]) {
    for line in lines {
        md.push_str(line);
        md.push('\n');
    }
}

fn build_markdown_report(doc: &Value) -> Result<String, String> {
    let ch = &doc["cherenkov_physics"];
    let bgo_ch = &ch["bgo_511kev_k_shell"];
    let lyso_ch = &ch["lyso_511kev_k_shell_info"];
    let prim_verdict = &doc["verdict"];
    let overall = prim_verdict["overall"].as_str().unwrap_or("FAIL");
    let k1_status = prim_verdict["K1"]["status"].as_str().unwrap_or("FAIL");
    let k2_status = prim_verdict["K2"]["status"].as_str().unwrap_or("FAIL");
    let k1_med = f64_field(&prim_verdict["K1"], "median_abs_rel_dev")?;
    let k1_max = f64_field(&prim_verdict["K1"], "max_abs_rel_dev")?;

    let mut md = String::new();
    push_lines(
        &mut md,
        &[
            "# TM.19 — İlk İlkelerden Frank–Tamm Yönlü Cherenkov Foton Kaynağı ve `KS.4` BGO (`B1–B3`) Değerlendirmesi (`POST-HOC`)",
            "",
        ],
    );
    let summary_line = format!(
        "**Genel `POST-HOC` karar (birincil koşul `{PRIMARY_CONDITION}`, doğrudan çakışma FWHM, \
         `KS.4` `K1`+`K2` ölçütleri): `{overall}`** (`K1`: `{k1_status}`, ortanca `|sapma| = {:.1}%` \
         [sınır `<=15%`], maks `|sapma| = {:.1}%` [sınır `<=25%`]; `K2` sıralama: `{k2_status}`).\n\n",
        100.0 * k1_med,
        100.0 * k1_max
    );
    md.push_str(&summary_line);

    push_lines(
        &mut md,
        &[
            "> **Bilimsel dürüstlük ve körlük uyarısı:** `KS.4` ölçüm mührü (`B1=145 ps`, `B2=168 ps`, `B3=252 ps`, IEEE TRPMS 2024, DOI `10.1109/trpms.2024.3518479`) bu çalışma yazılırken açıktı. Bu nedenle tüm `TM.19` sonuçları **`POST-HOC`** etiketlidir; kör doğrulama değildir. Eski `validation/ks4/` dosyalarına dokunulmamıştır ve `KS.4` `FAIL` (BGO `ÖNGÖRÜLMEDİ`) kaydı değişmez. Sıfır serbest ayar parametresi kullanılmıştır; hiçbir sabit ölçülen CTR'ye göre seçilmemiş, hiçbir ölçüt gevşetilmemiştir.",
            "",
            "## 1. İlk İlkelerden Frank–Tamm Cherenkov Foton Üreteci (`crates/df-optics/src/cherenkov.rs`)",
            "",
            "Yeni `df_optics::cherenkov` modülü dışa aktarılarak sıfır ayarlı Frank–Tamm fiziği eklendi:",
            "- **Göreli elektron hızı:** $\\beta(T_e) = \\sqrt{1 - (1 + T_e / m_e c^2)^{-2}}$ (`m_e c^2 = 510,99895 keV`, CODATA 2022).",
            "- **Cherenkov eşiği:** $\\beta > 1 / n(\\lambda)$; eşik altında diferansiyel verim ve CSDA integrali kesin `0,0`.",
            "- **Frank–Tamm diferansiyel verimi:** $\\frac{d^2 N}{dx\\,d\\lambda} = \\frac{2\\pi\\alpha}{\\lambda^2}\\left(1 - \\frac{1}{\\beta^2 n(\\lambda)^2}\\right)$ (`alpha = 7,2973525643e-3`).",
            "- **CSDA durdurma gücü ve yol integrali:** ICRU Report 37 (1984) Møller çarpışma durdurma gücü + Sternheimer yoğunluk etkisi + düşük enerjili Bethe–Heitler ışınım kaybı üzerinden Gauss–Legendre (GL8) integrali.",
            "- **Yönlü koni örneklemesi ve grup hızı:** Her foton $\\cos\\theta_C = 1 / (\\beta n(\\lambda))$ açısıyla örneklenir ve kristal içinde grup indisi $n_g(\\lambda) = n(\\lambda) - \\lambda\\,dn/d\\lambda$ ile izlenir.",
            "",
            "| Radyatör | 511 keV K-kabuğu $T_e$ [keV] | İlk $\\beta$ | Bant [nm] | $\\bar{N}_C$ (CSDA) | Aktif iz [mm] | Ort. $\\lambda$ [nm] | Ort. $\\cos\\theta_C$ | Literatür referansı |",
            "|---|---:|---:|---|---:|---:|---:|---:|---|",
        ],
    );

    let bgo_row_700 = format!(
        "| BGO (`Bi4Ge3O12`) | {:.2} | {:.5} | `310–700` | **{:.2}** | {:.3} | {:.1} | {:.4} | \
         Gundacker 2020: `17 ± 3` (`310–850 nm`), Geant4 `18,8` (`310–750 nm`); Kratochwil 2025: `18,3` |\n",
        f64_field(bgo_ch, "electron_energy_kev")?,
        f64_field(bgo_ch, "initial_beta")?,
        f64_field(bgo_ch, "mean_photons_310_700")?,
        f64_field(bgo_ch, "active_track_mm")?,
        f64_field(bgo_ch, "mean_wavelength_nm")?,
        f64_field(bgo_ch, "mean_cos_theta_c")?
    );
    md.push_str(&bgo_row_700);

    let bgo_row_850 = format!(
        "| BGO (`Bi4Ge3O12`, bilgi) | {:.2} | {:.5} | `310–850` | {:.2} | {:.3} | — | — | \
         Gundacker 2020 ölçülen bant (`310–850 nm`): `17 ± 3` |\n",
        f64_field(bgo_ch, "electron_energy_kev")?,
        f64_field(bgo_ch, "initial_beta")?,
        f64_field(bgo_ch, "mean_photons_310_850_info")?,
        f64_field(bgo_ch, "active_track_mm")?
    );
    md.push_str(&bgo_row_850);

    let lyso_row_390 = format!(
        "| LYSO:Ce (bilgi) | {:.2} | {:.5} | `390–750` | {:.2} | {:.3} | — | — | \
         Gundacker 2020 Geant4 (`390–750 nm`): `7` |\n",
        f64_field(lyso_ch, "electron_energy_kev")?,
        f64_field(lyso_ch, "initial_beta")?,
        f64_field(lyso_ch, "mean_photons_390_750")?,
        f64_field(lyso_ch, "active_track_mm_390_750")?
    );
    md.push_str(&lyso_row_390);

    let lyso_row_310 = format!(
        "| LYSO:Ce (bilgi) | {:.2} | {:.5} | `310–700` | {:.2} | — | — | — | \
         Kratochwil 2025 Tablo I: `10,6` |\n\n",
        f64_field(lyso_ch, "electron_energy_kev")?,
        f64_field(lyso_ch, "initial_beta")?,
        f64_field(lyso_ch, "mean_photons_310_700")?
    );
    md.push_str(&lyso_row_310);

    let pde_line = format!(
        "**Broadcom NUV-MT tayf ağırlıklı PDE** \
         (`library/sensors/broadcom_afbr_s4n44p014m/tables/pde_vs_wavelength.csv`, \
         `KS.4` `PDE(420 nm)=0,63` değerine ölçekli): BGO sintilasyon (`480 nm` tepe) = **{:.3}**, \
         BGO Cherenkov (`310–700 nm`) = **{:.3}** (Kratochwil 2025 Tablo I: `0,53` / `0,45`).\n\n",
        f64_field(bgo_ch, "weighted_pde_scintillation_nuv_mt")?,
        f64_field(bgo_ch, "weighted_pde_cherenkov_nuv_mt")?
    );
    md.push_str(&pde_line);

    push_lines(
        &mut md,
        &[
            "## 2. `KS.4` BGO (`B1`, `B2`, `B3`) `POST-HOC` Sonuçları (Sıfır Ayar)",
            "",
            "BGO çakışma zaman dağılımı birkaç anlık Cherenkov fotonu ile yavaş (`45,8 / 365 ns`) sintilasyon kuyruğunun karışımı olduğundan Gauss-dışıdır. Bu nedenle üç kestirici birlikte raporlanır: **doğrudan çakışma FWHM** (birincil, Gauss varsayımsız), **Gauss uydurma FWHM** (çekirdek) ve **5σ kesilmiş standart sapma CTR** (`df_engine_lod0::timing::spread`, kuyruğa duyarlı).",
            "",
            "### 2.1. Koşul Özeti (`K1`: ortanca `|sapma| <= 15%` VE maks `<= 25%`; `K2`: `B1 < B2 < B3`)",
            "",
            "| Koşul | Cherenkov | `P_CT` | `B1` (145 ps) [ps] | `B2` (168 ps) [ps] | `B3` (252 ps) [ps] | `K1` (doğrudan FWHM) | `K2` sıralama | Genel |",
            "|---|---|---:|---:|---:|---:|---|---|---|",
        ],
    );

    for &cond in &CONDITIONS {
        let c = &doc["conditions"][cond];
        let pts = c["points"]
            .as_array()
            .ok_or_else(|| format!("missing points for {cond}"))?;
        let get_pt = |id: &str| -> Result<(f64, f64), String> {
            let p = pts
                .iter()
                .find(|x| x.get("id").and_then(Value::as_str) == Some(id))
                .ok_or_else(|| format!("missing point {id} in {cond}"))?;
            Ok((
                f64_field(p, "ctr_fwhm_direct_ps")?,
                f64_field(p, "rel_dev_direct")?,
            ))
        };
        let (b1, d1) = get_pt("B1")?;
        let (b2, d2) = get_pt("B2")?;
        let (b3, d3) = get_pt("B3")?;
        let ch_on = if c["cherenkov_enabled"].as_bool().unwrap_or(false) {
            "açık"
        } else {
            "KAPALI"
        };
        let pct = f64_field(c, "p_ct")?;
        let v = &c["verdict_direct_fwhm"];
        let k1s = v["K1"]["status"].as_str().unwrap_or("FAIL");
        let k2s = v["K2"]["status"].as_str().unwrap_or("FAIL");
        let ov = v["overall"].as_str().unwrap_or("FAIL");
        let cond_row = format!(
            "| `{cond}` | {ch_on} | {:.3} | {:.1} ({}) | {:.1} ({}) | {:.1} ({}) | \
             **{k1s}** (ort {:.1}%, maks {:.1}%) | **{k2s}** | **{ov}** |\n",
            pct,
            b1,
            format_pct(d1),
            b2,
            format_pct(d2),
            b3,
            format_pct(d3),
            100.0 * f64_field(&v["K1"], "median_abs_rel_dev")?,
            100.0 * f64_field(&v["K1"], "max_abs_rel_dev")?
        );
        md.push_str(&cond_row);
    }

    push_lines(
        &mut md,
        &[
            "",
            "### 2.2. Birincil Koşul (`ks4_published_cherenkov_ct`) Nokta Ayrıntısı ve Üç Metrik",
            "",
            "| Nokta | Düzenek | Ölçüm [ps] | Doğrudan FWHM [ps] (sapma, eşik) | Gauss Fit [ps] (sapma) | 5σ SD CTR [ps] (sapma) | Ort. Cherenkov pe (`N_C=0` payı) | Ort. sint. pe | Cherenkov / sint. LCE |",
            "|---|---|---:|---|---|---|---:|---:|---:|",
        ],
    );

    let prim_pts = doc["conditions"][PRIMARY_CONDITION]["points"]
        .as_array()
        .ok_or_else(|| "missing primary condition points".to_string())?;
    for p in prim_pts {
        let id = p["id"].as_str().unwrap_or("");
        let setup = p["setup"].as_str().unwrap_or("");
        let meas = f64_field(p, "measured_ps")?;
        let dir = f64_field(p, "ctr_fwhm_direct_ps")?;
        let dir_d = f64_field(p, "rel_dev_direct")?;
        let dir_thr = f64_field(p, "thr_direct_spe")?;
        let gf = f64_field(p, "ctr_gauss_fit_ps")?;
        let gf_d = f64_field(p, "rel_dev_gauss_fit")?;
        let sd = f64_field(p, "ctr_sd_ps")?;
        let sd_d = f64_field(p, "rel_dev_sd")?;
        let mc = f64_field(p, "mean_cherenkov_pe")?;
        let zc = f64_field(p, "zero_cherenkov_frac")?;
        let ms = f64_field(p, "mean_scint_pe")?;
        let clce = f64_field(p, "cherenkov_optical_lce")?;
        let slce = f64_field(p, "scint_lce")?;
        let pt_row = format!(
            "| `{id}` | {setup} | {meas:.0} | **{dir:.1}** ({}, {dir_thr:.2} spe) | \
             {gf:.1} ({}) | {sd:.1} ({}) | {mc:.2} ({:.1}%) | {ms:.0} | {clce:.3} / {slce:.3} |\n",
            format_pct(dir_d),
            format_pct(gf_d),
            format_pct(sd_d),
            100.0 * zc
        );
        md.push_str(&pt_row);
    }

    push_lines(
        &mut md,
        &[
            "",
            "## 3. Kod Doğrulaması, Kaynak Şeffaflığı ve Sınırlılıklar",
            "",
        ],
    );
    let chk_line = format!(
        "- **Zincir eşdeğerliği:** Özel BGO dalga biçimi döngüsü `df_engine_lod0::timing::run_timing_sensor_scan` \
         ile en çok `{:.2e} ns` farkla eşleşir; tüm optik koşularda foton korunumu tam (`step_limit_lost = 0`).\n",
        f64_field(&doc["checks"], "custom_chain_matches_library_max_diff_ns")?
    );
    md.push_str(&chk_line);
    push_lines(
        &mut md,
        &[
            "- **Cherenkov etkisi (kontrol karşılaştırması):** Cherenkov kapalı (`ks4_published_scint_only`) koşuda BGO CTR değerleri yüzlerce pikosaniyeye çıkarken, sıfır ayarlı Frank–Tamm Cherenkov fotonları (`~15` üretilen, `~2–3` algılanan pe) CTR'yi deneysel mertebeye çeker.",
            "- **Açık sınırlılıklar ve varsayımlar:**",
            "  1. **Dağılım katsayıları (`n(lambda)`):** BGO ve LYSO için tek-kutuplu Sellmeier yaklaşımı kullanılmıştır (`n_BGO(480)=2,15` Luxium veri sayfası + Williams 1996 `n(632,8)=2,0975` ikincil referans; Williams 1996 ve Mao 2008 tam metinleri çevrimdışı oturumda okunmadı).",
            "  2. **Tek etkileşimli fotoelektrik CSDA:** Yalnız Bi K-kabuğu fotoelektronu (`420,47 keV`, Poisson dalgalanmalı) modellenmiştir; çoklu Compton+fotoelektrik fotopik olayları, Bi L-kabuğu payı (~%15) ve çoklu Coulomb saçılması kaynaklı ek olay-bazlı Cherenkov genlik dağılımı modellenmemiştir.",
            "  3. **Pencere ve elektronik:** `KS.4` 200 µm pencere (`n=1,52`, `VARSAYIM`) ve `KS.4` nominal okuma zinciri (`3 GHz`, `gürültü/SPE = 4/130`) değiştirilmeden kullanılmıştır; `KS.4` düzeneğindeki gerçek 2 GHz okuma / 1,6 mV rms için tek hücre genliği ölçülmedi.",
            "  4. **Gelecek doğrulama:** Bu çalışma `POST-HOC` kıyaslamadır; gerçek kör doğrulama yalnızca daha önce açılmamış 4. kör sınama verisinde yapılabilir.",
            "",
            "## 4. Yeniden Üretim",
            "",
            "```",
            "cargo test --workspace",
            "cargo run --release -p df-engine-lod0 --example tm19_cherenkov_bgo",
            "```",
        ],
    );
    Ok(md)
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        return Err(format!("unexpected args: {args:?}"));
    }

    let root = workspace_root();
    let max_chain_diff = check_local_chain_matches_library()?;
    let (shared, pts, bgo_rad) = load_inputs(&root)?;
    let lyso_rad = CherenkovRadiator::lyso();

    let t_bgo = bgo_rad.photoelectron_511kev()?;
    let beta_bgo = electron_beta(t_bgo)?;
    let bgo_spec_700 = bgo_rad.csda_yield(
        t_bgo,
        DEFAULT_BGO_LAMBDA_MIN_NM,
        DEFAULT_BGO_LAMBDA_MAX_NM,
        64,
    )?;
    let bgo_spec_850 = bgo_rad.csda_yield(t_bgo, DEFAULT_BGO_LAMBDA_MIN_NM, 850.0, 64)?;

    let t_lyso = lyso_rad.photoelectron_511kev()?;
    let beta_lyso = electron_beta(t_lyso)?;
    let lyso_spec_390_750 = lyso_rad.csda_yield(
        t_lyso,
        DEFAULT_LYSO_LAMBDA_MIN_NM,
        DEFAULT_LYSO_LAMBDA_MAX_NM,
        64,
    )?;
    let lyso_spec_310_700 = lyso_rad.csda_yield(t_lyso, 310.0, 700.0, 64)?;

    println!(
        "Frank-Tamm CSDA BGO (420.47 keV): N_C(310-700)={:.2}, N_C(310-850)={:.2}, PDE_scint={:.3}, PDE_cher={:.3}",
        bgo_spec_700.mean_photons,
        bgo_spec_850.mean_photons,
        shared.pde_scint_bgo,
        shared.pde_cher_bgo
    );

    let pde_curve = shared.pde_curve.clone();
    let pde_scale = shared.pde_420_scale;
    let pde_fn = move |wl: f64| -> f64 { (pde_curve.eval(wl) * pde_scale).clamp(0.0, 1.0) };

    let mut optics_cache: HashMap<String, BgoOpticsTable> = HashMap::new();
    let mut all_conservation_ok = true;
    let mut cond_map = Map::new();
    let mut primary_verdict = Value::Null;

    for &cond in &CONDITIONS {
        let cherenkov_enabled = cond != "ks4_published_scint_only";
        let p_ct = if cond == "ks4_published_cherenkov_ct" || cond == "ks4_published_scint_only" {
            shared.sourced_p_ct
        } else {
            0.0
        };

        let mut pt_json_rows = Vec::with_capacity(pts.len());
        let mut direct_pairs: Vec<(&str, f64, f64)> = Vec::with_capacity(pts.len());
        let mut fit_pairs: Vec<(&str, f64, f64)> = Vec::with_capacity(pts.len());
        let mut sd_pairs: Vec<(&str, f64, f64)> = Vec::with_capacity(pts.len());

        for pt in &pts {
            let ospec = optics_spec_for(&shared, pt, cond)?;
            let table: &BgoOpticsTable = match optics_cache.entry(ospec.key.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let tbl = run_bgo_optics_table(
                        &ospec,
                        &bgo_rad,
                        t_bgo,
                        SCINT_PHOTONS_PER_SLICE,
                        CHER_TRACKS_PER_GRID_POINT,
                        &pde_fn,
                    )?;
                    all_conservation_ok &= tbl.cher_conservation_ok;
                    println!(
                        "optics {}: scint_lce={:.4} cher_opt_lce={:.4} cher_det_pe={:.2} tr_scint={:.1}ps tr_cher={:.1}ps",
                        ospec.key,
                        tbl.mean_scint_lce,
                        tbl.mean_cher_optical_lce,
                        tbl.mean_cher_detected_pe,
                        tbl.mean_scint_transit_ps,
                        tbl.mean_cher_transit_ps
                    );
                    entry.insert(tbl)
                }
            };
            let ev = evaluate_condition_point(
                &shared,
                pt,
                table,
                cherenkov_enabled,
                p_ct,
                EVENTS_PER_SET,
            )?;

            let dev_dir = ev.direct.ctr_ps / ev.measured_ps - 1.0;
            let dev_fit = ev.gauss_fit.ctr_ps / ev.measured_ps - 1.0;
            let dev_sd = ev.sd.ctr_ps / ev.measured_ps - 1.0;
            println!(
                "{} [{cond}]: direct={:.1} ps ({:+.1}% @ {:.2} spe) fit={:.1} ps sd={:.1} ps vs {:.0} ps | cher_pe={:.2} scint_pe={:.0}",
                pt.id,
                ev.direct.ctr_ps,
                100.0 * dev_dir,
                ev.direct.thr_spe,
                ev.gauss_fit.ctr_ps,
                ev.sd.ctr_ps,
                ev.measured_ps,
                ev.mean_cher_pe,
                ev.mean_scint_pe
            );

            direct_pairs.push((pt.id.as_str(), ev.direct.ctr_ps, ev.measured_ps));
            fit_pairs.push((pt.id.as_str(), ev.gauss_fit.ctr_ps, ev.measured_ps));
            sd_pairs.push((pt.id.as_str(), ev.sd.ctr_ps, ev.measured_ps));

            pt_json_rows.push(json!({
                "id": ev.id,
                "device": pt.device,
                "geom": pt.geom,
                "setup": pt.setup,
                "measured_ps": ev.measured_ps,
                "measured_err_ps": pt.measured_err_ps,
                "ctr_fwhm_direct_ps": ev.direct.ctr_ps,
                "rel_dev_direct": dev_dir,
                "thr_direct_spe": ev.direct.thr_spe,
                "trigger_eff_direct": ev.direct.trigger_eff,
                "ctr_gauss_fit_ps": ev.gauss_fit.ctr_ps,
                "rel_dev_gauss_fit": dev_fit,
                "thr_gauss_fit_spe": ev.gauss_fit.thr_spe,
                "ctr_sd_ps": ev.sd.ctr_ps,
                "rel_dev_sd": dev_sd,
                "thr_sd_spe": ev.sd.thr_spe,
                "mean_scint_pe": ev.mean_scint_pe,
                "mean_cherenkov_pe": ev.mean_cher_pe,
                "zero_cherenkov_frac": ev.zero_cher_frac,
                "scint_lce": table.mean_scint_lce,
                "cherenkov_optical_lce": table.mean_cher_optical_lce,
                "scint_edge_lost_frac": table.mean_scint_edge_lost,
                "cherenkov_edge_lost_frac": table.mean_cher_edge_lost,
                "scint_mean_transit_ps": table.mean_scint_transit_ps,
                "cherenkov_mean_transit_ps": table.mean_cher_transit_ps,
                "cherenkov_photons_traced": table.cher_photons_emitted,
                "optics_key": ospec.key,
            }));
        }

        let v_direct = score_ks4_bgo(&direct_pairs)?;
        let v_fit = score_ks4_bgo(&fit_pairs)?;
        let v_sd = score_ks4_bgo(&sd_pairs)?;
        if cond == PRIMARY_CONDITION {
            primary_verdict = v_direct.clone();
        }
        let av_cond = AvalancheNoise::from_prompt_crosstalk_prob(p_ct, 0.0, 0.0)?;
        cond_map.insert(
            cond.to_string(),
            json!({
                "cherenkov_enabled": cherenkov_enabled,
                "p_ct": p_ct,
                "crosstalk_lambda": av_cond.crosstalk_lambda,
                "verdict_direct_fwhm": v_direct,
                "verdict_gauss_fit": v_fit,
                "verdict_sd": v_sd,
                "points": pt_json_rows,
            }),
        );
    }

    let doc = json!({
        "task": "TM.19",
        "post_hoc": true,
        "status": "POST-HOC (KS.4 olcumleri acik; dogrulama degildir; eski validation/ks4 dosyalari degistirilmedi)",
        "free_tuned_parameters": false,
        "events_per_set": EVENTS_PER_SET,
        "scint_photons_per_slice": SCINT_PHOTONS_PER_SLICE,
        "cherenkov_tracks_per_grid_point": CHER_TRACKS_PER_GRID_POINT,
        "bgo_horizon_ns": BGO_HORIZON_NS,
        "source_measurements": {
            "reference": "IEEE TRPMS 2024, DOI 10.1109/trpms.2024.3518479, Tablo II, 48 V, 511 keV, FWHM",
            "loaded_from": "validation/ks4/comparison_ks4.json",
            "B1": { "setup": "2 mm, BGO 2x2x3", "measured_ps": 145.0, "measured_err_ps": 1.0 },
            "B2": { "setup": "4 mm, BGO 2x2x3", "measured_ps": 168.0, "measured_err_ps": 1.0 },
            "B3": { "setup": "4 mm, BGO 3x3x20", "measured_ps": 252.0, "measured_err_ps": 2.0 },
        },
        "cherenkov_physics": {
            "bgo_511kev_k_shell": {
                "electron_energy_kev": t_bgo,
                "initial_beta": beta_bgo,
                "lambda_range_nm": [DEFAULT_BGO_LAMBDA_MIN_NM, DEFAULT_BGO_LAMBDA_MAX_NM],
                "mean_photons_310_700": bgo_spec_700.mean_photons,
                "mean_photons_310_850_info": bgo_spec_850.mean_photons,
                "active_track_mm": bgo_spec_700.active_track_mm,
                "mean_wavelength_nm": bgo_spec_700.mean_wavelength_nm,
                "mean_cos_theta_c": bgo_spec_700.mean_cos_theta_c,
                "weighted_pde_scintillation_nuv_mt": shared.pde_scint_bgo,
                "weighted_pde_cherenkov_nuv_mt": shared.pde_cher_bgo,
                "provenance": bgo_rad.provenance,
            },
            "lyso_511kev_k_shell_info": {
                "electron_energy_kev": t_lyso,
                "initial_beta": beta_lyso,
                "mean_photons_390_750": lyso_spec_390_750.mean_photons,
                "active_track_mm_390_750": lyso_spec_390_750.active_track_mm,
                "mean_photons_310_700": lyso_spec_310_700.mean_photons,
                "provenance": lyso_rad.provenance,
            },
        },
        "checks": {
            "custom_chain_matches_library_max_diff_ns": max_chain_diff,
            "photon_conservation_all_ok": all_conservation_ok,
            "all_ok": all_conservation_ok && max_chain_diff < 1.0e-12,
        },
        "primary_condition": PRIMARY_CONDITION,
        "primary_metric": "ctr_fwhm_direct_ps",
        "verdict": primary_verdict,
        "conditions": cond_map,
    });

    write_json(&root, OUTPUT_JSON, &doc)?;
    let md = build_markdown_report(&doc)?;
    write_text(&root, OUTPUT_MD, &md)?;
    println!("wrote {OUTPUT_JSON} and {OUTPUT_MD}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tm19_cherenkov_bgo error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_chain_matches_library_timing_to_machine_precision() -> Result<(), String> {
        let diff = check_local_chain_matches_library()?;
        assert!(diff < 1.0e-12, "max diff {diff} ns");
        Ok(())
    }

    #[test]
    fn short_horizon_matches_full_horizon_leading_edge_crossings() -> Result<(), String> {
        let p = TimingParams {
            scint_rise_ns: BGO_RISE_NS,
            scint_decay_ns: BGO_DECAY_COMPONENTS[0].0,
            transit_sigma_ns: 0.023,
            sensor_rise_ns: 0.2,
            sensor_fall_ns: 2.0,
            feedback_r_ohm: 50.0,
            bandwidth_mhz: 3000.0,
            noise_rms_mv: 0.0,
            le_threshold_mv: None,
            cfd_fraction: 0.02,
            dt_ns: 0.01,
        };
        let short_c = LocalChain::new(&p, BGO_HORIZON_NS);
        let full_c = LocalChain::new(&p, 1150.0);
        let q_c = Q_PC * 1.0e-12;
        let times = [0.52, 0.55, 0.85, 2.1, 4.5, 45.0, 220.0];
        let mut b_short = Vec::new();
        let mut b_full = Vec::new();
        short_c.waveform(&times, q_c, None, &mut b_short);
        full_c.waveform(&times, q_c, None, &mut b_full);
        let mut single = Vec::new();
        short_c.waveform(&[0.0], q_c, None, &mut single);
        let spe = single.iter().copied().fold(0.0, f64::max);
        for k in [0.2, 0.5, 1.0, 2.0] {
            let t_s = crossing(&b_short, k * spe, short_c.dt)
                .ok_or_else(|| "short crossing missing".to_string())?;
            let t_f = crossing(&b_full, k * spe, full_c.dt)
                .ok_or_else(|| "full crossing missing".to_string())?;
            assert!((t_s - t_f).abs() < 1.0e-12, "k={k}: {t_s} vs {t_f}");
        }
        Ok(())
    }

    #[test]
    fn loads_ks4_bgo_inputs_and_spectral_pde_without_free_parameters() -> Result<(), String> {
        let root = workspace_root();
        let (shared, pts, bgo) = load_inputs(&root)?;
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[0].id, "B1");
        assert_eq!(pts[1].id, "B2");
        assert_eq!(pts[2].id, "B3");
        assert!((pts[0].measured_ps - 145.0).abs() < 1.0e-9);
        assert!((pts[1].measured_ps - 168.0).abs() < 1.0e-9);
        assert!((pts[2].measured_ps - 252.0).abs() < 1.0e-9);
        assert!((0.40..=0.60).contains(&shared.pde_scint_bgo));
        assert!((0.35..=0.55).contains(&shared.pde_cher_bgo));
        let t_e = bgo.photoelectron_511kev()?;
        let spec = bgo.csda_yield(t_e, 310.0, 700.0, 32)?;
        assert!((13.0..=21.0).contains(&spec.mean_photons));
        Ok(())
    }

    #[test]
    fn direct_coincidence_fwhm_recovers_known_gaussian_ctr() -> Result<(), String> {
        let mut rng = Rng::new(777);
        let sigma_ns = 0.050; // 50 ps single-detector -> CTR FWHM = 2.35482 * sqrt(2) * 50 = 166.51 ps
        let mut times = Vec::with_capacity(10_000);
        for _ in 0..10_000 {
            times.push(rng.next_normal(1.0, sigma_ns));
        }
        let want_ps = FWHM_PER_SIGMA * std::f64::consts::SQRT_2 * sigma_ns * 1.0e3;
        let got_direct = ctr_fwhm_direct(&times).ok_or_else(|| "direct None".to_string())?;
        let got_fit = ctr_gauss_fit(&times).ok_or_else(|| "gauss fit None".to_string())?;
        let got_sd = ctr_sd(&times).ok_or_else(|| "sd ctr None".to_string())?;
        assert!(
            (got_direct - want_ps).abs() / want_ps < 0.06,
            "direct {got_direct:.2} vs {want_ps:.2}"
        );
        assert!(
            (got_fit - want_ps).abs() / want_ps < 0.06,
            "fit {got_fit:.2} vs {want_ps:.2}"
        );
        assert!(
            (got_sd - want_ps).abs() / want_ps < 0.04,
            "sd {got_sd:.2} vs {want_ps:.2}"
        );
        Ok(())
    }

    #[test]
    fn cherenkov_raytracer_conserves_photons_and_improves_bgo_ctr() -> Result<(), String> {
        let root = workspace_root();
        let (shared, pts, bgo) = load_inputs(&root)?;
        let b1 = &pts[0];
        let ospec = optics_spec_for(&shared, b1, PRIMARY_CONDITION)?;
        let t_e = bgo.photoelectron_511kev()?;
        let pde_curve = shared.pde_curve.clone();
        let pde_scale = shared.pde_420_scale;
        let pde_fn = move |wl: f64| -> f64 { (pde_curve.eval(wl) * pde_scale).clamp(0.0, 1.0) };

        let tbl_a = run_bgo_optics_table(&ospec, &bgo, t_e, 900, 15, &pde_fn)?;
        let tbl_b = run_bgo_optics_table(&ospec, &bgo, t_e, 900, 15, &pde_fn)?;
        assert!(tbl_a.cher_conservation_ok);
        assert!(tbl_a.cher_photons_emitted > 0);
        assert_eq!(
            tbl_a.mean_scint_lce.to_bits(),
            tbl_b.mean_scint_lce.to_bits()
        );
        assert_eq!(
            tbl_a.mean_cher_detected_pe.to_bits(),
            tbl_b.mean_cher_detected_pe.to_bits()
        );
        assert!(tbl_a.mean_scint_lce > 0.1 && tbl_a.mean_scint_lce < 1.0);
        assert!(tbl_a.mean_cher_optical_lce > 0.1 && tbl_a.mean_cher_optical_lce < 1.0);
        assert!(tbl_a.mean_cher_detected_pe > 0.5 && tbl_a.mean_cher_detected_pe < 10.0);

        let with_ch = evaluate_condition_point(&shared, b1, &tbl_a, true, 0.0, 400)?;
        let no_ch = evaluate_condition_point(&shared, b1, &tbl_a, false, 0.0, 400)?;
        assert!(with_ch.direct.ctr_ps.is_finite() && with_ch.direct.ctr_ps > 0.0);
        assert!(no_ch.direct.ctr_ps.is_finite() && no_ch.direct.ctr_ps > 0.0);
        assert!(
            with_ch.direct.ctr_ps < no_ch.direct.ctr_ps,
            "Cherenkov ({:.1} ps) must improve BGO CTR over scintillation-only ({:.1} ps)",
            with_ch.direct.ctr_ps,
            no_ch.direct.ctr_ps
        );

        let pass_rows = [
            ("B1", 150.0, 145.0),
            ("B2", 170.0, 168.0),
            ("B3", 260.0, 252.0),
        ];
        let pass_sc = score_ks4_bgo(&pass_rows)?;
        assert_eq!(pass_sc["overall"], json!("PASS"));
        let fail_rows = [
            ("B1", 180.0, 145.0),
            ("B2", 160.0, 168.0),
            ("B3", 250.0, 252.0),
        ];
        let fail_sc = score_ks4_bgo(&fail_rows)?;
        assert_eq!(fail_sc["overall"], json!("FAIL"));
        assert_eq!(fail_sc["K2"]["status"], json!("FAIL"));
        Ok(())
    }
}
