//! Imaging API for the workbench UI.
//!
//! - `POST /api/imaging`: one reconstruction study, answered synchronously.
//!   Three modes, all driven by the `df-imaging` engines:
//!   - `fbp2d`: analytic filtered back-projection of a Shepp-Logan phantom
//!     (forward projection is done server-side, so the browser never ships
//!     a sinogram),
//!   - `osem2d`: iterative MLEM/OSEM reconstruction of the same sinogram,
//!   - `muon3d`: synthetic multi-angle muon scattering tomography (PoCA
//!     vertices + Poisson EM density estimate),
//!   - `compton2d`: synthetic two-plane Compton camera (Klein-Nishina
//!     scattering, energy and position blur) imaging two point sources;
//!     single-pass cone back-projection vs list-mode LM-MLEM, plus the
//!     angular resolution measure (ARM) distribution.
//!
//! The engines live in `df-imaging`; this module only validates and maps the
//! request. Limits are enforced here (grid size, angle count, iterations,
//! track count) so the browser cannot ask for an unbounded run.

use df_imaging::{
    compton_cone_backprojection, compton_cone_lm_mlem, compton_scatter_angle_rad,
    cone_angle_sigma_rad, fbp2d, forward_project_2d, highland_theta0_rad, iterative_reconstruct,
    muon_scattering_tomography, psnr, shepp_logan_2d, ssim, ComptonConeRequest, ComptonEvent,
    FilterKind, IterativeMethod, IterativeRequest, MuonTomographyRequest, MuonTrack,
    ParallelBeamGeometry, Rng, ELECTRON_REST_ENERGY_KEV,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Accepted `mode` values.
pub const MODES: [&str; 4] = ["fbp2d", "osem2d", "muon3d", "compton2d"];
/// Accepted `filter` values (2D modes).
pub const FILTERS: [&str; 3] = ["ramlak", "shepp_logan", "hann"];
/// Accepted `method` values (osem2d mode).
pub const METHODS: [&str; 2] = ["mlem", "osem"];
/// Hard ceiling on the 2D side length, so a typo cannot freeze the server.
pub const MAX_N2D: usize = 256;
/// Hard ceiling on the muon3d grid side length (40^3 voxels).
pub const MAX_NMUON: usize = 40;
/// Hard ceiling on projection angles.
pub const MAX_ANGLES: usize = 360;
/// Hard ceiling on EM iterations.
pub const MAX_ITER: usize = 200;
/// Hard ceiling on synthetic muon tracks per request.
pub const MAX_TRACKS: usize = 20_000;
/// Hard ceiling on the compton2d image side length.
pub const MAX_NCOMPTON: usize = 64;
/// Hard ceiling on accepted Compton events per request.
pub const MAX_COMPTON_EVENTS: usize = 5_000;
/// Compton camera field of view in the source plane (mm, square).
pub const COMPTON_FOV_MM: f64 = 80.0;

/// Request body of `POST /api/imaging`.
///
/// Missing fields fall back to [`ImagingRequest::default`] (`#[serde(default)]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ImagingRequest {
    /// Reconstruction mode: fbp2d | osem2d | muon3d
    pub mode: String,
    /// 2D side length in pixels (8..=256); for muon3d this is the cubic
    /// grid side (8..=40). When omitted, defaults to 64 for 2D modes and 24
    /// for `muon3d`.
    pub n: Option<usize>,
    /// Number of projection angles (2..=360), 2D modes only
    pub n_angles: usize,
    /// Reconstruction filter (see [`FILTERS`]), 2D modes only
    pub filter: String,
    /// Iterative method for osem2d (see [`METHODS`])
    pub method: String,
    /// Iteration count (1..=200)
    pub iterations: usize,
    /// OSEM ray subsets (1..=64; must divide the ray count when > 1)
    pub n_subsets: usize,
    /// Muon3d only: isotropic voxel size in mm (0.5..=50)
    pub voxel_mm: f64,
    /// Muon3d only: muon momentum in MeV/c for the Highland angle (100..=1e6)
    pub muon_momentum_mev_c: f64,
    /// Muon3d only: synthetic track count (100..=20000)
    pub tracks: usize,
    /// Compton2d only: accepted list-mode events (50..=5000)
    pub events: usize,
    /// Compton2d only: absorber energy resolution, FWHM % at 662 keV (0.1..=20)
    pub energy_res_pct: f64,
    /// Optional uploaded 2D sinogram CSV (`n_angles` rows x `n_det` cols) for `fbp2d`/`osem2d`.
    pub sinogram_csv: Option<String>,
    /// Optional uploaded Compton list-mode CSV (`x1,y1,z1,e1,x2,y2,z2,e2`) for `compton2d`.
    pub compton_csv: Option<String>,
    /// Optional uploaded Muon track CSV (`px_in,py_in,pz_in,ux_in,uy_in,uz_in,px_out,py_out,pz_out,ux_out,uy_out,uz_out`) for `muon3d`.
    pub muon_csv: Option<String>,
    /// Deterministic seed
    pub seed: u64,
}

impl Default for ImagingRequest {
    fn default() -> Self {
        Self {
            mode: "osem2d".to_string(),
            n: None,
            n_angles: 90,
            filter: "shepp_logan".to_string(),
            method: "osem".to_string(),
            iterations: 20,
            n_subsets: 8,
            voxel_mm: 5.0,
            muon_momentum_mev_c: 3000.0,
            tracks: 2000,
            events: 800,
            energy_res_pct: 2.0,
            sinogram_csv: None,
            compton_csv: None,
            muon_csv: None,
            seed: 42,
        }
    }
}

impl ImagingRequest {
    /// Mode-aware grid side length (`64` for 2D modes, `24` for `muon3d`,
    /// `40` for `compton2d`).
    pub fn effective_n(&self) -> usize {
        self.n.unwrap_or(match self.mode.as_str() {
            "muon3d" => 24,
            "compton2d" => 40,
            _ => 64,
        })
    }
}

fn filter_kind(name: &str) -> Result<FilterKind, String> {
    match name {
        "ramlak" => Ok(FilterKind::RamLak),
        "shepp_logan" => Ok(FilterKind::SheppLogan),
        "hann" => Ok(FilterKind::Hann),
        other => Err(format!("filter '{other}' is not one of {FILTERS:?}")),
    }
}

fn iterative_method(name: &str) -> Result<IterativeMethod, String> {
    match name {
        "mlem" => Ok(IterativeMethod::Mlem),
        "osem" => Ok(IterativeMethod::Osem),
        other => Err(format!("method '{other}' is not one of {METHODS:?}")),
    }
}

/// Maximum uploaded CSV size in bytes (5 MB).
pub const MAX_IMAGING_CSV_BYTES: usize = 5_000_000;

/// Parse a 2D sinogram CSV (`n_angles` rows x `n_det` columns, non-negative finite floats).
fn parse_sinogram_csv(csv: &str) -> Result<(usize, usize, Vec<f64>), String> {
    if csv.len() > MAX_IMAGING_CSV_BYTES {
        return Err(format!(
            "sinogram_csv exceeds {MAX_IMAGING_CSV_BYTES} bytes"
        ));
    }
    let mut rows: Vec<Vec<f64>> = Vec::new();
    let mut cols: Option<usize> = None;
    for (idx, raw) in csv.lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('%') {
            continue;
        }
        let toks: Vec<&str> = l
            .split([',', ';', '\t', ' '])
            .filter(|s| !s.is_empty())
            .collect();
        let vals: Result<Vec<f64>, _> = toks.iter().map(|t| t.parse::<f64>()).collect();
        let vals = match vals {
            Ok(v) => v,
            Err(_) if rows.is_empty() => continue, // skip optional header row
            Err(_) => {
                return Err(format!("sinogram_csv line {}: non-numeric entry", idx + 1));
            }
        };
        if vals.len() < 8 || vals.len() > MAX_N2D {
            return Err(format!(
                "sinogram_csv line {}: detector column count must be in 8..={MAX_N2D}, got {}",
                idx + 1,
                vals.len()
            ));
        }
        if vals.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(format!(
                "sinogram_csv line {}: values must be finite and >= 0",
                idx + 1
            ));
        }
        match cols {
            None => cols = Some(vals.len()),
            Some(c) if c != vals.len() => {
                return Err(format!(
                    "sinogram_csv line {}: jagged row ({} vs {c} columns)",
                    idx + 1,
                    vals.len()
                ));
            }
            _ => {}
        }
        rows.push(vals);
        if rows.len() > MAX_ANGLES {
            return Err(format!("sinogram_csv exceeds {MAX_ANGLES} angle rows"));
        }
    }
    let n_angles = rows.len();
    let n_det = cols.unwrap_or(0);
    if n_angles < 2 || n_det < 8 {
        return Err(format!(
            "sinogram_csv requires at least 2 rows x 8 cols (got {n_angles} x {n_det})"
        ));
    }
    let flat: Vec<f64> = rows.into_iter().flatten().collect();
    Ok((n_angles, n_det, flat))
}

/// Parse user Compton list-mode CSV (`x1,y1,z1,e1,x2,y2,z2,e2` in mm and keV).
fn parse_compton_csv(csv: &str) -> Result<(Vec<ComptonEvent>, usize), String> {
    if csv.len() > MAX_IMAGING_CSV_BYTES {
        return Err(format!("compton_csv exceeds {MAX_IMAGING_CSV_BYTES} bytes"));
    }
    let mut events = Vec::new();
    let mut total_rows = 0usize;
    for (idx, raw) in csv.lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('%') {
            continue;
        }
        let toks: Vec<&str> = l
            .split([',', ';', '\t', ' '])
            .filter(|s| !s.is_empty())
            .collect();
        let vals: Result<Vec<f64>, _> = toks.iter().map(|t| t.parse::<f64>()).collect();
        let vals = match vals {
            Ok(v) => v,
            Err(_) if total_rows == 0 => continue, // header row
            Err(_) => {
                return Err(format!("compton_csv line {}: non-numeric entry", idx + 1));
            }
        };
        if vals.len() < 8 {
            return Err(format!(
                "compton_csv line {}: expected 8 columns (x1,y1,z1,e1,x2,y2,z2,e2), got {}",
                idx + 1,
                vals.len()
            ));
        }
        if vals[..8].iter().any(|v| !v.is_finite()) {
            return Err(format!("compton_csv line {}: non-finite value", idx + 1));
        }
        total_rows += 1;
        if total_rows > MAX_COMPTON_EVENTS * 4 {
            return Err(format!(
                "compton_csv exceeds row limit ({})",
                MAX_COMPTON_EVENTS * 4
            ));
        }
        let e1 = vals[3];
        let e2 = vals[7];
        let e_in = e1 + e2;
        if e1 <= 0.0 || e2 <= 0.0 || compton_scatter_angle_rad(e_in, e2).is_err() {
            continue;
        }
        events.push(ComptonEvent {
            scatter: [vals[0], vals[1], vals[2]],
            absorber: [vals[4], vals[5], vals[6]],
            e_in_kev: e_in,
            e_out_kev: e2,
            weight: 1.0,
        });
        if events.len() >= MAX_COMPTON_EVENTS {
            break;
        }
    }
    if events.len() < 10 {
        return Err(format!(
            "compton_csv requires at least 10 kinematically valid events (got {})",
            events.len()
        ));
    }
    Ok((events, total_rows))
}

/// Parse user Muon scattering track CSV (`px_in,py_in,pz_in,ux_in,uy_in,uz_in,px_out,py_out,pz_out,ux_out,uy_out,uz_out`).
fn parse_muon_csv(csv: &str) -> Result<Vec<MuonTrack>, String> {
    if csv.len() > MAX_IMAGING_CSV_BYTES {
        return Err(format!("muon_csv exceeds {MAX_IMAGING_CSV_BYTES} bytes"));
    }
    let mut tracks = Vec::new();
    for (idx, raw) in csv.lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('%') {
            continue;
        }
        let toks: Vec<&str> = l
            .split([',', ';', '\t', ' '])
            .filter(|s| !s.is_empty())
            .collect();
        let vals: Result<Vec<f64>, _> = toks.iter().map(|t| t.parse::<f64>()).collect();
        let vals = match vals {
            Ok(v) => v,
            Err(_) if tracks.is_empty() => continue, // header row
            Err(_) => {
                return Err(format!("muon_csv line {}: non-numeric entry", idx + 1));
            }
        };
        if vals.len() < 12 {
            return Err(format!(
                "muon_csv line {}: expected 12 columns (p_in[3], u_in[3], p_out[3], u_out[3]), got {}",
                idx + 1,
                vals.len()
            ));
        }
        if vals[..12].iter().any(|v| !v.is_finite()) {
            return Err(format!("muon_csv line {}: non-finite value", idx + 1));
        }
        tracks.push(MuonTrack {
            p_in: [vals[0], vals[1], vals[2]],
            u_in: normalize([vals[3], vals[4], vals[5]]),
            p_out: [vals[6], vals[7], vals[8]],
            u_out: normalize([vals[9], vals[10], vals[11]]),
        });
        if tracks.len() >= MAX_TRACKS {
            break;
        }
    }
    if tracks.len() < 10 {
        return Err(format!(
            "muon_csv requires at least 10 valid tracks (got {})",
            tracks.len()
        ));
    }
    Ok(tracks)
}

/// Validate every field; the error message names the offending field.
pub fn validate(req: &ImagingRequest) -> Result<(), String> {
    // Physical ranges apply in every mode, so a stale value cannot ride along unchecked.
    crate::bounds::check_range("voxel_mm", req.voxel_mm, 0.5, 50.0, "mm")?;
    crate::bounds::check_range("energy_res_pct", req.energy_res_pct, 0.1, 20.0, "%")?;
    crate::bounds::check_range(
        "muon_momentum_mev_c",
        req.muon_momentum_mev_c,
        100.0,
        1.0e6,
        "MeV/c",
    )?;
    if !MODES.contains(&req.mode.as_str()) {
        return Err(format!("mode '{}' is not one of {MODES:?}", req.mode));
    }
    let n = req.effective_n();
    let max_n = match req.mode.as_str() {
        "muon3d" => MAX_NMUON,
        "compton2d" => MAX_NCOMPTON,
        _ => MAX_N2D,
    };
    if !(8..=max_n).contains(&n) {
        return Err(format!("n must be in 8..={max_n}, got {n}"));
    }
    if req.mode == "compton2d" {
        if let Some(ref csv) = req.compton_csv {
            parse_compton_csv(csv)?;
        } else if !(50..=MAX_COMPTON_EVENTS).contains(&req.events) {
            return Err(format!(
                "events must be in 50..={MAX_COMPTON_EVENTS}, got {}",
                req.events
            ));
        }
        if !(req.energy_res_pct.is_finite() && (0.1..=20.0).contains(&req.energy_res_pct)) {
            return Err(format!(
                "energy_res_pct must be in [0.1, 20], got {}",
                req.energy_res_pct
            ));
        }
    } else if req.mode != "muon3d" {
        let (eff_angles, eff_n) = if let Some(ref csv) = req.sinogram_csv {
            let (na, nd, _) = parse_sinogram_csv(csv)?;
            (na, nd)
        } else {
            if !(2..=MAX_ANGLES).contains(&req.n_angles) {
                return Err(format!(
                    "n_angles must be in 2..={MAX_ANGLES}, got {}",
                    req.n_angles
                ));
            }
            (req.n_angles, n)
        };
        filter_kind(&req.filter)?;
        if req.mode == "osem2d" {
            iterative_method(&req.method)?;
            if req.n_subsets == 0 || req.n_subsets > 64 {
                return Err(format!(
                    "n_subsets must be in 1..=64, got {}",
                    req.n_subsets
                ));
            }
            let n_rays = eff_angles * eff_n;
            if req.sinogram_csv.is_none()
                && req.method == "osem"
                && req.n_subsets > 1
                && !n_rays.is_multiple_of(req.n_subsets)
            {
                return Err(format!(
                    "n_subsets ({}) must divide ray count n_angles * n ({n_rays})",
                    req.n_subsets
                ));
            }
        }
    } else if !(req.voxel_mm.is_finite() && (0.5..=50.0).contains(&req.voxel_mm)) {
        return Err(format!(
            "voxel_mm must be in [0.5, 50], got {}",
            req.voxel_mm
        ));
    }
    if req.iterations == 0 || req.iterations > MAX_ITER {
        return Err(format!(
            "iterations must be in 1..={MAX_ITER}, got {}",
            req.iterations
        ));
    }
    if req.mode == "muon3d" {
        if let Some(ref csv) = req.muon_csv {
            parse_muon_csv(csv)?;
        } else {
            if !(req.muon_momentum_mev_c.is_finite()
                && (100.0..=1.0e6).contains(&req.muon_momentum_mev_c))
            {
                return Err(format!(
                    "muon_momentum_mev_c must be in [100, 1e6], got {}",
                    req.muon_momentum_mev_c
                ));
            }
            if req.tracks == 0 || req.tracks > MAX_TRACKS {
                return Err(format!(
                    "tracks must be in 1..={MAX_TRACKS}, got {}",
                    req.tracks
                ));
            }
        }
    }
    Ok(())
}

fn stats_of(v: &[f64]) -> Value {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for &x in v {
        if x.is_finite() {
            min = min.min(x);
            max = max.max(x);
            sum += x;
            count += 1;
        }
    }
    if count == 0 {
        json!({
            "min": 0.0,
            "max": 0.0,
            "mean": 0.0,
            "count": 0,
        })
    } else {
        json!({
            "min": min,
            "max": max,
            "mean": sum / count as f64,
            "count": count,
        })
    }
}

/// Synthetic muon tracks for the `muon3d` mode: half of the tracks scatter
/// inside the central `n/2` cube of the grid with the Highland projected
/// angle sigma (momentum from the request), the rest are straight background
/// lines with a 10 mrad deflection. Same generative model as the
/// `pet_osem_phantom` benchmark example, so the demo stays reproducible.
fn synthetic_muon_tracks(req: &ImagingRequest) -> Vec<MuonTrack> {
    let n_u = req.effective_n();
    let n = n_u as f64;
    let half = req.voxel_mm * n / 2.0; // grid half-size in mm
    let origin = [-half, -half, -half];
    let lo = (n_u / 4).max(1);
    let hi = ((n_u * 3) / 4).max(lo + 1);
    let thickness_mm = (hi - lo) as f64 * req.voxel_mm;
    let theta0 = highland_theta0_rad(thickness_mm, 18.21, req.muon_momentum_mev_c, 1.0);

    let mut rng = Rng::new(req.seed);
    let mut tracks: Vec<MuonTrack> = Vec::with_capacity(req.tracks);
    let n_block = req.tracks / 2;
    for k in 0..req.tracks {
        let block = k < n_block;
        let (u_in, ang) = if block {
            (
                [
                    rng.next_f64() - 0.5,
                    rng.next_f64() - 0.5,
                    rng.next_f64() - 0.5,
                ],
                rng.next_normal(0.0, theta0),
            )
        } else {
            (
                [
                    rng.next_f64() - 0.5,
                    rng.next_f64() - 0.5,
                    rng.next_f64() - 0.5,
                ],
                rng.next_normal(0.0, 0.01),
            )
        };
        let u_in = normalize(u_in);
        let axis = normalize([
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
        ]);
        let u_out = rotate_around(&u_in, &axis, ang);
        // vertex: uniform inside the central cube for block tracks, random
        // point inside the grid otherwise
        let b = if block {
            let pick = |rng: &mut Rng| (rng.next_f64() * (hi - lo) as f64) as usize;
            let i = (lo + pick(&mut rng)).min(n_u - 1);
            let j = (lo + pick(&mut rng)).min(n_u - 1);
            let kk = (lo + pick(&mut rng)).min(n_u - 1);
            [
                origin[0] + (i as f64 + 0.5) * req.voxel_mm,
                origin[1] + (j as f64 + 0.5) * req.voxel_mm,
                origin[2] + (kk as f64 + 0.5) * req.voxel_mm,
            ]
        } else {
            [
                origin[0] + 2.0 * half * rng.next_f64(),
                origin[1] + 2.0 * half * rng.next_f64(),
                origin[2] + 2.0 * half * rng.next_f64(),
            ]
        };
        let span = 40.0 * req.voxel_mm;
        tracks.push(MuonTrack {
            p_in: [
                b[0] - span * u_in[0],
                b[1] - span * u_in[1],
                b[2] - span * u_in[2],
            ],
            u_in,
            p_out: [
                b[0] - span * u_out[0],
                b[1] - span * u_out[1],
                b[2] - span * u_out[2],
            ],
            u_out,
        });
    }
    tracks
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n <= 0.0 {
        [1.0, 0.0, 0.0]
    } else {
        [v[0] / n, v[1] / n, v[2] / n]
    }
}

/// Rodrigues rotation of `u` about `axis` by `angle_rad`.
fn rotate_around(u: &[f64; 3], axis: &[f64; 3], angle_rad: f64) -> [f64; 3] {
    let (s, c) = (angle_rad.sin(), angle_rad.cos());
    let dot = axis[0] * u[0] + axis[1] * u[1] + axis[2] * u[2];
    let cx = axis[1] * u[2] - axis[2] * u[1];
    let cy = axis[2] * u[0] - axis[0] * u[2];
    let cz = axis[0] * u[1] - axis[1] * u[0];
    [
        u[0] * c + cx * s + axis[0] * dot * (1.0 - c),
        u[1] * c + cy * s + axis[1] * dot * (1.0 - c),
        u[2] * c + cz * s + axis[2] * dot * (1.0 - c),
    ]
}

/// Run the 2D modes (fbp2d / osem2d): either synthetic Shepp-Logan phantom -> sinogram,
/// or user-uploaded 2D sinogram CSV -> reconstruction.
fn run_2d(req: &ImagingRequest) -> Result<Value, (u16, String)> {
    let (n, geom, data, truth, uploaded) = if let Some(ref csv) = req.sinogram_csv {
        let (na, nd, flat) = parse_sinogram_csv(csv).map_err(|e| (422u16, e))?;
        let geom = ParallelBeamGeometry::uniform(na, nd)
            .ok_or_else(|| (422u16, "bad sinogram geometry".to_string()))?;
        (nd, geom, flat, None, true)
    } else {
        let n = req.effective_n();
        let geom = ParallelBeamGeometry::uniform(req.n_angles, n)
            .ok_or_else(|| (422u16, "bad geometry".to_string()))?;
        let truth = shepp_logan_2d(n);
        let data = forward_project_2d(&truth, &geom, n).map_err(|e| (422u16, e))?;
        (n, geom, data, Some(truth), false)
    };
    let (image, extra) = if req.mode == "fbp2d" {
        let img = fbp2d(
            &data,
            &geom,
            filter_kind(&req.filter).map_err(|e| (422u16, e))?,
        )
        .map_err(|e| (422u16, e))?;
        (img, json!({ "filter": req.filter, "uploaded": uploaded }))
    } else {
        let n_rays = geom.n_angles * geom.n_det;
        let subsets = if req.method == "osem" && n_rays.is_multiple_of(req.n_subsets) {
            req.n_subsets
        } else {
            1
        };
        let rep = iterative_reconstruct(&IterativeRequest {
            n,
            geom: geom.clone(),
            data: data.clone(),
            method: iterative_method(&req.method).map_err(|e| (422u16, e))?,
            iterations: req.iterations,
            n_subsets: subsets,
            initial: Vec::new(),
        })
        .map_err(|e| (422u16, e))?;
        (
            rep.image,
            json!({
                "method": req.method,
                "iterations_done": rep.iterations,
                "total_activity": rep.total_activity,
                "initial_total": rep.initial_total,
                "uploaded": uploaded,
            }),
        )
    };
    let (p_val, s_val) = if let Some(ref tr) = truth {
        let p = psnr(&image, tr).map_err(|e| (422u16, e))?;
        let s = ssim(&image, tr).map_err(|e| (422u16, e))?;
        (json!(p), json!(s))
    } else {
        (Value::Null, Value::Null)
    };
    Ok(json!({
        "mode": req.mode,
        "uploaded": uploaded,
        "dims": [n, n],
        "image": image,
        "truth": truth,
        "metrics": { "psnr_db": p_val, "ssim": s_val },
        "stats": stats_of(&image),
        "sinogram": data,
        "geom": { "n_angles": geom.n_angles, "n_det": geom.n_det },
        "extra": extra,
    }))
}

/// Run the muon3d mode: synthetic tracks or uploaded muon track CSV -> PoCA + Poisson EM density.
fn run_muon3d(req: &ImagingRequest) -> Result<Value, (u16, String)> {
    let n = req.effective_n();
    let half = req.voxel_mm * n as f64 / 2.0;
    let (tracks, uploaded) = if let Some(ref csv) = req.muon_csv {
        (parse_muon_csv(csv).map_err(|e| (422u16, e))?, true)
    } else {
        (synthetic_muon_tracks(req), false)
    };
    let tracks_total = tracks.len();
    let rep = muon_scattering_tomography(&MuonTomographyRequest {
        dims: [n, n, n],
        voxel_mm: req.voxel_mm,
        origin_mm: [-half, -half, -half],
        tracks,
        iterations: req.iterations,
        blur_sigma_vox: 0.0,
        initial: Vec::new(),
    })
    .map_err(|e| (422u16, e))?;
    let vertices_in = rep
        .vertices
        .iter()
        .filter(|v| {
            (0..3).all(|ax| {
                let (c, o) = (v[ax], -half);
                (o..=o + req.voxel_mm * n as f64).contains(&c)
            })
        })
        .count();
    Ok(json!({
        "mode": "muon3d",
        "uploaded": uploaded,
        "dims": [n, n, n],
        "voxel_mm": req.voxel_mm,
        "density": rep.density,
        "counts": rep.counts,
        "exposure": rep.exposure,
        "vertices": vertices_in,
        "tracks_total": tracks_total,
        "iterations_done": rep.iterations,
        "stats": stats_of(&rep.density),
        "metrics": { "psnr_db": Value::Null, "ssim": Value::Null },
    }))
}

/// Point sources of the `compton2d` demo: `(x_mm, y_mm, relative intensity)`
/// in the source plane.
const COMPTON_SOURCES: [(f64, f64, f64); 2] = [(-14.0, 10.0, 1.0), (18.0, -12.0, 0.6)];
/// Cs-137 line used by the `compton2d` demo (keV).
const COMPTON_LINE_KEV: f64 = 661.657;
/// Source plane, scatter plane and absorber plane positions along z (mm).
const COMPTON_Z_SOURCE: f64 = 100.0;
const COMPTON_Z_SCATTER: f64 = 0.0;
const COMPTON_Z_ABSORBER: f64 = -40.0;
/// Half sizes of the scatter and absorber planes (mm).
const COMPTON_SCATTER_HALF: f64 = 30.0;
const COMPTON_ABSORBER_HALF: f64 = 45.0;
/// Gaussian interaction-position blur on both planes (mm, sigma).
const COMPTON_POS_SIGMA_MM: f64 = 0.5;

fn dot3(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Klein-Nishina `cos(theta)` sample (rejection against the forward maximum).
fn sample_kn_cos(rng: &mut Rng, e_kev: f64) -> f64 {
    let eps = e_kev / ELECTRON_REST_ENERGY_KEV;
    loop {
        let c = 2.0 * rng.next_f64() - 1.0;
        let p = 1.0 / (1.0 + eps * (1.0 - c));
        let f = p * p * (p + 1.0 / p - (1.0 - c * c));
        if rng.next_f64() * 2.0 <= f {
            return c;
        }
    }
}

/// One synthetic list-mode event: the scatter/absorber positions (blurred),
/// the measured scattered energy, and the index of the emitting source.
struct SyntheticCompton {
    event: ComptonEvent,
    source: usize,
    sigma_e_out_kev: f64,
}

fn synthetic_compton_events(req: &ImagingRequest) -> (Vec<SyntheticCompton>, usize) {
    let mut rng = Rng::new(req.seed);
    let total_w: f64 = COMPTON_SOURCES.iter().map(|s| s.2).sum();
    let mut out = Vec::with_capacity(req.events);
    let mut generated = 0usize;
    // generous cap so a pathological geometry cannot loop forever
    let max_tries = req.events.saturating_mul(400).max(10_000);
    while out.len() < req.events && generated < max_tries {
        generated += 1;
        // pick a source by relative intensity
        let mut r = rng.next_f64() * total_w;
        let mut si = 0;
        for (k, s) in COMPTON_SOURCES.iter().enumerate() {
            if r < s.2 {
                si = k;
                break;
            }
            r -= s.2;
        }
        let (sx, sy, _) = COMPTON_SOURCES[si];
        let src = [sx, sy, COMPTON_Z_SOURCE];
        // incident photon hits a random point of the scatter plane
        let hit = [
            (2.0 * rng.next_f64() - 1.0) * COMPTON_SCATTER_HALF,
            (2.0 * rng.next_f64() - 1.0) * COMPTON_SCATTER_HALF,
            COMPTON_Z_SCATTER,
        ];
        let d_in = normalize([hit[0] - src[0], hit[1] - src[1], hit[2] - src[2]]);
        let cos_t = sample_kn_cos(&mut rng, COMPTON_LINE_KEV);
        let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
        let phi = 2.0 * std::f64::consts::PI * rng.next_f64();
        let a = if d_in[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let u = normalize(cross3(&d_in, &a));
        let w = cross3(&d_in, &u);
        let d_out = [
            cos_t * d_in[0] + sin_t * (phi.cos() * u[0] + phi.sin() * w[0]),
            cos_t * d_in[1] + sin_t * (phi.cos() * u[1] + phi.sin() * w[1]),
            cos_t * d_in[2] + sin_t * (phi.cos() * u[2] + phi.sin() * w[2]),
        ];
        if d_out[2] >= -1e-6 {
            continue; // scattered photon does not travel towards the absorber
        }
        let t = (COMPTON_Z_ABSORBER - hit[2]) / d_out[2];
        let abs_pt = [
            hit[0] + t * d_out[0],
            hit[1] + t * d_out[1],
            COMPTON_Z_ABSORBER,
        ];
        if abs_pt[0].abs() > COMPTON_ABSORBER_HALF || abs_pt[1].abs() > COMPTON_ABSORBER_HALF {
            continue;
        }
        let e_out_true =
            COMPTON_LINE_KEV / (1.0 + COMPTON_LINE_KEV / ELECTRON_REST_ENERGY_KEV * (1.0 - cos_t));
        let sigma_e = req.energy_res_pct / 100.0 / 2.354_82 * (e_out_true * 661.657).sqrt();
        let e_out = e_out_true + rng.next_normal(0.0, sigma_e);
        if compton_scatter_angle_rad(COMPTON_LINE_KEV, e_out).is_err() {
            continue; // energy blur pushed the event outside Compton kinematics
        }
        let blur = |rng: &mut Rng, p: [f64; 3]| {
            [
                p[0] + rng.next_normal(0.0, COMPTON_POS_SIGMA_MM),
                p[1] + rng.next_normal(0.0, COMPTON_POS_SIGMA_MM),
                p[2],
            ]
        };
        out.push(SyntheticCompton {
            event: ComptonEvent {
                scatter: blur(&mut rng, hit),
                absorber: blur(&mut rng, abs_pt),
                e_in_kev: COMPTON_LINE_KEV,
                e_out_kev: e_out,
                weight: 1.0,
            },
            source: si,
            sigma_e_out_kev: sigma_e,
        });
    }
    (out, generated)
}

/// FWHM of a histogram peak by linear interpolation of the half-maximum crossings.
fn histogram_fwhm(centers: &[f64], counts: &[f64]) -> Option<f64> {
    let (imax, &cmax) = counts
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    if cmax <= 0.0 {
        return None;
    }
    let half = cmax / 2.0;
    let mut lo = None;
    for i in (0..imax).rev() {
        if counts[i] < half {
            let f = (half - counts[i]) / (counts[i + 1] - counts[i]);
            lo = Some(centers[i] + f * (centers[i + 1] - centers[i]));
            break;
        }
    }
    let mut hi = None;
    for i in imax + 1..counts.len() {
        if counts[i] < half {
            let f = (counts[i - 1] - half) / (counts[i - 1] - counts[i]);
            hi = Some(centers[i - 1] + f * (centers[i] - centers[i - 1]));
            break;
        }
    }
    Some(hi? - lo?)
}

/// Run the compton2d mode: synthetic two-plane camera -> cone back-projection
/// and LM-MLEM on a single image plane through the sources.
fn run_compton2d(req: &ImagingRequest) -> Result<Value, (u16, String)> {
    let n = req.effective_n();
    let pixel = COMPTON_FOV_MM / n as f64;
    if let Some(ref csv) = req.compton_csv {
        let (events, total_rows) = parse_compton_csv(csv).map_err(|e| (422u16, e))?;
        let mean_e_in = events.iter().map(|e| e.e_in_kev).sum::<f64>() / events.len() as f64;
        let sigma = (req.energy_res_pct / 100.0 * 0.5).clamp(0.015, 0.25);
        let dims = [n, n, 1];
        let origin = [
            -COMPTON_FOV_MM / 2.0,
            -COMPTON_FOV_MM / 2.0,
            COMPTON_Z_SOURCE - pixel / 2.0,
        ];
        let bp = compton_cone_backprojection(&events, &dims, pixel, &origin, sigma)
            .map_err(|e| (422u16, e))?;
        let rep = compton_cone_lm_mlem(&ComptonConeRequest {
            dims,
            voxel_mm: pixel,
            origin_mm: origin,
            events: events.clone(),
            iterations: req.iterations,
            angular_sigma_rad: sigma,
            initial: Vec::new(),
        })
        .map_err(|e| (422u16, e))?;
        let (imax, _) =
            rep.image
                .iter()
                .enumerate()
                .fold((0usize, f64::NEG_INFINITY), |acc, (i, &v)| {
                    if v > acc.1 {
                        (i, v)
                    } else {
                        acc
                    }
                });
        let px = origin[0] + ((imax % n) as f64 + 0.5) * pixel;
        let py = origin[1] + ((imax / n) as f64 + 0.5) * pixel;
        return Ok(json!({
            "mode": "compton2d",
            "uploaded": true,
            "dims": [n, n],
            "image": rep.image,
            "backprojection": bp,
            "pixel_mm": pixel,
            "fov_mm": COMPTON_FOV_MM,
            "sources": [],
            "events_accepted": events.len(),
            "events_generated": total_rows,
            "angular_sigma_deg": sigma.to_degrees(),
            "arm": { "centers_deg": [], "counts": [], "fwhm_deg": Value::Null },
            "peak": { "x_mm": px, "y_mm": py, "nearest_source_mm": Value::Null },
            "iterations_done": rep.iterations,
            "line_kev": mean_e_in,
            "geometry": {
                "z_source_mm": COMPTON_Z_SOURCE,
                "z_scatter_mm": COMPTON_Z_SCATTER,
                "z_absorber_mm": COMPTON_Z_ABSORBER,
                "scatter_half_mm": COMPTON_SCATTER_HALF,
                "absorber_half_mm": COMPTON_ABSORBER_HALF,
                "position_sigma_mm": COMPTON_POS_SIGMA_MM,
            },
            "stats": stats_of(&rep.image),
            "metrics": { "psnr_db": Value::Null, "ssim": Value::Null },
        }));
    }
    let (synth, generated) = synthetic_compton_events(req);
    if synth.len() < 10 {
        return Err((422, "too few Compton events were accepted".to_string()));
    }
    // cone blur: energy part (median over events) combined with the
    // position blur seen over the scatter-absorber lever arm
    let mut sig_e: Vec<f64> = synth
        .iter()
        .map(|s| cone_angle_sigma_rad(s.event.e_in_kev, s.event.e_out_kev, 0.0, s.sigma_e_out_kev))
        .filter(|v| v.is_finite())
        .collect();
    sig_e.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med_e = sig_e.get(sig_e.len() / 2).copied().unwrap_or(0.02);
    let lever = (COMPTON_Z_SCATTER - COMPTON_Z_ABSORBER).abs();
    let sig_pos = std::f64::consts::SQRT_2 * COMPTON_POS_SIGMA_MM / lever;
    let sigma = (med_e * med_e + sig_pos * sig_pos)
        .sqrt()
        .clamp(0.005, 0.25);

    // angular resolution measure: theta from energies minus the geometric
    // angle between the incident direction (from the true source) and the
    // scattered direction
    let arm_bins = 80usize;
    let (arm_lo, arm_hi) = (-20.0f64, 20.0f64);
    let bw = (arm_hi - arm_lo) / arm_bins as f64;
    let mut arm = vec![0.0f64; arm_bins];
    for s in &synth {
        let (sx, sy, _) = COMPTON_SOURCES[s.source];
        let e = &s.event;
        let d_in = normalize([
            e.scatter[0] - sx,
            e.scatter[1] - sy,
            e.scatter[2] - COMPTON_Z_SOURCE,
        ]);
        let d_out = normalize([
            e.absorber[0] - e.scatter[0],
            e.absorber[1] - e.scatter[1],
            e.absorber[2] - e.scatter[2],
        ]);
        let geo = dot3(&d_in, &d_out).clamp(-1.0, 1.0).acos();
        if let Ok(th) = compton_scatter_angle_rad(e.e_in_kev, e.e_out_kev) {
            let d = (th - geo).to_degrees();
            if (arm_lo..arm_hi).contains(&d) {
                arm[((d - arm_lo) / bw) as usize] += 1.0;
            }
        }
    }
    let arm_centers: Vec<f64> = (0..arm_bins)
        .map(|i| arm_lo + (i as f64 + 0.5) * bw)
        .collect();
    let arm_fwhm = histogram_fwhm(&arm_centers, &arm);

    let events: Vec<ComptonEvent> = synth.iter().map(|s| s.event).collect();
    let dims = [n, n, 1];
    let origin = [
        -COMPTON_FOV_MM / 2.0,
        -COMPTON_FOV_MM / 2.0,
        COMPTON_Z_SOURCE - pixel / 2.0,
    ];
    let bp = compton_cone_backprojection(&events, &dims, pixel, &origin, sigma)
        .map_err(|e| (422u16, e))?;
    let rep = compton_cone_lm_mlem(&ComptonConeRequest {
        dims,
        voxel_mm: pixel,
        origin_mm: origin,
        events,
        iterations: req.iterations,
        angular_sigma_rad: sigma,
        initial: Vec::new(),
    })
    .map_err(|e| (422u16, e))?;

    // brightest reconstructed pixel and its distance to the nearest true source
    let (imax, _) =
        rep.image
            .iter()
            .enumerate()
            .fold((0usize, f64::NEG_INFINITY), |acc, (i, &v)| {
                if v > acc.1 {
                    (i, v)
                } else {
                    acc
                }
            });
    let px = origin[0] + ((imax % n) as f64 + 0.5) * pixel;
    let py = origin[1] + ((imax / n) as f64 + 0.5) * pixel;
    let err = COMPTON_SOURCES
        .iter()
        .map(|s| ((px - s.0).powi(2) + (py - s.1).powi(2)).sqrt())
        .fold(f64::INFINITY, f64::min);

    Ok(json!({
        "mode": "compton2d",
        "dims": [n, n],
        "image": rep.image,
        "backprojection": bp,
        "pixel_mm": pixel,
        "fov_mm": COMPTON_FOV_MM,
        "sources": COMPTON_SOURCES.iter().map(|s| json!({ "x_mm": s.0, "y_mm": s.1, "rel": s.2 })).collect::<Vec<_>>(),
        "events_accepted": synth.len(),
        "events_generated": generated,
        "angular_sigma_deg": sigma.to_degrees(),
        "arm": { "centers_deg": arm_centers, "counts": arm, "fwhm_deg": arm_fwhm },
        "peak": { "x_mm": px, "y_mm": py, "nearest_source_mm": err },
        "iterations_done": rep.iterations,
        "line_kev": COMPTON_LINE_KEV,
        "geometry": {
            "z_source_mm": COMPTON_Z_SOURCE,
            "z_scatter_mm": COMPTON_Z_SCATTER,
            "z_absorber_mm": COMPTON_Z_ABSORBER,
            "scatter_half_mm": COMPTON_SCATTER_HALF,
            "absorber_half_mm": COMPTON_ABSORBER_HALF,
            "position_sigma_mm": COMPTON_POS_SIGMA_MM,
        },
        "stats": stats_of(&rep.image),
        "metrics": { "psnr_db": Value::Null, "ssim": Value::Null },
    }))
}

/// `POST /api/imaging`: validate, reconstruct, serialize. `Err((status, message))`
/// maps to the server error contract (`df_core::error_body`).
pub fn handle(body: &str) -> Result<Value, (u16, String)> {
    let req: ImagingRequest =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;
    match req.mode.as_str() {
        "muon3d" => run_muon3d(&req),
        "compton2d" => run_compton2d(&req),
        _ => run_2d(&req),
    }
}

/// Request payload for `POST /api/imaging/import-root`.
#[derive(Debug, Clone, Deserialize)]
pub struct RootImagingRequest {
    /// Workspace-relative path to a `.root` file (no `..` traversal allowed).
    pub root_path: String,
    /// Optional `TTree` or `TH2` object name inside the `.root` file (auto-detected if omitted).
    #[serde(default)]
    pub object_name: Option<String>,
    /// Standard imaging parameters (`mode`, `n`, `iterations`, `filter`, `method`, `voxel_mm`, etc.).
    #[serde(flatten)]
    pub imaging: ImagingRequest,
}

fn validate_workspace_root_file(
    workspace_root: &Path,
    rel: &str,
) -> Result<PathBuf, (u16, String)> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err((422, "root_path must not be empty".to_string()));
    }
    let p = Path::new(trimmed);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err((
            422,
            "root_path must be a safe workspace-relative path (no '..' or absolute prefix)"
                .to_string(),
        ));
    }
    let ext_ok = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("root"));
    if !ext_ok {
        return Err((422, "root_path must point to a .root file".to_string()));
    }
    let joined = workspace_root.join(p);
    if !joined.is_file() {
        return Err((
            422,
            format!("ROOT file not found inside workspace: {}", p.display()),
        ));
    }
    let canon_root = workspace_root
        .canonicalize()
        .map_err(|e| (500, format!("workspace canonicalize failed: {e}")))?;
    let canon_file = joined
        .canonicalize()
        .map_err(|e| (422, format!("cannot access ROOT file: {e}")))?;
    if !canon_file.starts_with(&canon_root) {
        return Err((422, "root_path escapes workspace directory".to_string()));
    }
    Ok(canon_file)
}

fn win_to_wsl_path(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let stripped = s.strip_prefix("//?/").unwrap_or(&s);
    if stripped.len() >= 2 && stripped.as_bytes()[1] == b':' {
        let drive = (stripped.as_bytes()[0] as char).to_ascii_lowercase();
        format!("/mnt/{drive}{}", &stripped[2..])
    } else {
        stripped.to_string()
    }
}

fn extract_csv_via_cern_root(
    root_file: &Path,
    mode: &str,
    object_name: Option<&str>,
) -> Result<(String, String), (u16, String)> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!(
        "detforge_root_img_{}_{}",
        std::process::id(),
        nonce
    ));
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| (500, format!("cannot create temp dir for ROOT bridge: {e}")))?;

    let macro_cpp = r#"#include <TFile.h>
#include <TKey.h>
#include <TTree.h>
#include <TLeaf.h>
#include <TH2.h>
#include <TClass.h>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

void extract_imaging(const char* inFile, const char* mode, const char* reqObj, const char* outCsv, const char* outMeta) {
  TFile* f = TFile::Open(inFile, "READ");
  if (!f || f->IsZombie()) { std::cerr << "Cannot open ROOT file\n"; exit(2); }
  std::string m(mode);
  std::string want(reqObj ? reqObj : "");
  std::ofstream csv(outCsv);
  std::ofstream meta(outMeta);
  if (m == "fbp2d" || m == "osem2d") {
    TH2* h = nullptr;
    if (!want.empty()) {
      h = dynamic_cast<TH2*>(f->Get(want.c_str()));
    } else {
      TIter next(f->GetListOfKeys());
      TKey* key = nullptr;
      while ((key = (TKey*)next())) {
        TObject* obj = key->ReadObj();
        if (obj && obj->InheritsFrom(TH2::Class())) { h = dynamic_cast<TH2*>(obj); break; }
      }
    }
    if (!h) { std::cerr << "No TH2 sinogram histogram found in ROOT file\n"; exit(3); }
    meta << h->GetName();
    int nx = h->GetNbinsX();
    int ny = h->GetNbinsY();
    for (int ix = 1; ix <= nx; ++ix) {
      for (int iy = 1; iy <= ny; ++iy) {
        if (iy > 1) csv << ",";
        double v = h->GetBinContent(ix, iy);
        csv << (v > 0.0 ? v : 0.0);
      }
      csv << "\n";
    }
  } else {
    TTree* t = nullptr;
    if (!want.empty()) {
      t = dynamic_cast<TTree*>(f->Get(want.c_str()));
    } else {
      TIter next(f->GetListOfKeys());
      TKey* key = nullptr;
      while ((key = (TKey*)next())) {
        TObject* obj = key->ReadObj();
        if (obj && obj->InheritsFrom(TTree::Class())) { t = dynamic_cast<TTree*>(obj); break; }
      }
    }
    if (!t) { std::cerr << "No TTree found in ROOT file\n"; exit(4); }
    meta << t->GetName();
    std::vector<std::string> cols;
    Long64_t cap = 5000;
    if (m == "compton2d") {
      cols = {"x1","y1","z1","e1","x2","y2","z2","e2"};
      cap = 5000;
    } else {
      cols = {"px_in","py_in","pz_in","ux_in","uy_in","uz_in","px_out","py_out","pz_out","ux_out","uy_out","uz_out"};
      cap = 20000;
    }
    std::vector<TLeaf*> leaves;
    for (const auto& c : cols) {
      TLeaf* lf = t->GetLeaf(c.c_str());
      if (!lf) { std::cerr << "Missing TTree branch/leaf: " << c << "\n"; exit(5); }
      leaves.push_back(lf);
    }
    Long64_t nent = t->GetEntries();
    if (nent > cap) nent = cap;
    for (Long64_t i = 0; i < nent; ++i) {
      t->GetEntry(i);
      for (size_t j = 0; j < leaves.size(); ++j) {
        if (j > 0) csv << ",";
        csv << leaves[j]->GetValue();
      }
      csv << "\n";
    }
  }
  f->Close();
}
"#;

    let macro_path = tmp_dir.join("extract_imaging.C");
    let csv_path = tmp_dir.join("extracted.csv");
    let meta_path = tmp_dir.join("object.txt");
    std::fs::write(&macro_path, macro_cpp)
        .map_err(|e| (500, format!("failed writing ROOT macro: {e}")))?;

    let obj_clean: String = object_name
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.'))
        .collect();

    let exec_result = if cfg!(windows) {
        let w_src = win_to_wsl_path(root_file);
        let w_macro = win_to_wsl_path(&macro_path);
        let w_csv = win_to_wsl_path(&csv_path);
        let w_meta = win_to_wsl_path(&meta_path);
        let bash_cmd = format!(
            "set -e; ROOTBIN=$(which root 2>/dev/null || echo /snap/bin/root); \
             if [ ! -x \"$ROOTBIN\" ]; then echo 'CERN ROOT not found in WSL' >&2; exit 127; fi; \
             \"$ROOTBIN\" -l -b -q '{w_macro}(\"{w_src}\",\"{mode}\",\"{obj_clean}\",\"{w_csv}\",\"{w_meta}\")'"
        );
        Command::new("wsl")
            .args(["-e", "bash", "-lc", &bash_cmd])
            .output()
    } else {
        let call = format!(
            "{}(\"{}\",\"{}\",\"{}\",\"{}\",\"{}\")",
            macro_path.display(),
            root_file.display(),
            mode,
            obj_clean,
            csv_path.display(),
            meta_path.display()
        );
        Command::new("root")
            .args(["-l", "-b", "-q", &call])
            .output()
    };

    let res = match exec_result {
        Ok(out) if out.status.success() => {
            let csv = std::fs::read_to_string(&csv_path)
                .map_err(|e| (422, format!("ROOT extraction produced no CSV: {e}")))?;
            let meta = std::fs::read_to_string(&meta_path).unwrap_or_default();
            Ok((csv, meta.trim().to_string()))
        }
        Ok(out) => {
            let err_txt = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if err_txt.is_empty() {
                "CERN ROOT extraction failed (ensure CERN ROOT is installed and the .root file contains a TH2 sinogram or matching TTree branches)".to_string()
            } else {
                format!("CERN ROOT bridge error: {err_txt}")
            };
            Err((422, msg))
        }
        Err(e) => Err((
            422,
            format!(
                "CERN ROOT is not available on this host ({e}). Install CERN ROOT or export CSV."
            ),
        )),
    };

    let _ = std::fs::remove_dir_all(&tmp_dir);
    res
}

/// Extract imaging data from an already-validated `.root` file via CERN ROOT and run
/// the selected DetForge reconstruction engine (`fbp2d`, `osem2d`, `compton2d`, or `muon3d`).
pub fn import_root_file(
    root_file: &Path,
    base_req: &ImagingRequest,
    object_name: Option<&str>,
) -> Result<Value, (u16, String)> {
    if !MODES.contains(&base_req.mode.as_str()) {
        return Err((
            422,
            format!("mode '{}' is not one of {MODES:?}", base_req.mode),
        ));
    }
    let (csv, obj_name) = extract_csv_via_cern_root(root_file, &base_req.mode, object_name)?;
    let mut req = base_req.clone();
    match req.mode.as_str() {
        "compton2d" => req.compton_csv = Some(csv),
        "muon3d" => req.muon_csv = Some(csv),
        _ => req.sinogram_csv = Some(csv),
    }
    validate(&req).map_err(|e| (422u16, e))?;
    let mut out = match req.mode.as_str() {
        "muon3d" => run_muon3d(&req)?,
        "compton2d" => run_compton2d(&req)?,
        _ => run_2d(&req)?,
    };
    out["source_format"] = json!("cern_root");
    out["root_object"] = json!(obj_name);
    Ok(out)
}

/// `POST /api/imaging/import-root`: safely resolves a workspace-relative `.root` path,
/// extracts `TH2` sinogram or `TTree` Compton/Muon events using CERN ROOT, and runs reconstruction.
pub fn handle_root_import(body: &str, workspace_root: &Path) -> Result<Value, (u16, String)> {
    let req: RootImagingRequest =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    let file = validate_workspace_root_file(workspace_root, &req.root_path)?;
    import_root_file(&file, &req.imaging, req.object_name.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_of_empty_and_nonfinite_is_safe() {
        let empty = stats_of(&[]);
        assert_eq!(empty["count"], 0);
        assert_eq!(empty["min"], 0.0);
        assert_eq!(empty["max"], 0.0);
        assert_eq!(empty["mean"], 0.0);

        let mixed = stats_of(&[1.0, f64::NAN, 3.0, f64::INFINITY]);
        assert_eq!(mixed["count"], 2);
        assert_eq!(mixed["min"], 1.0);
        assert_eq!(mixed["max"], 3.0);
        assert_eq!(mixed["mean"], 2.0);
    }

    #[test]
    fn validate_rejects_nonfinite_muon_fields() {
        let mut req = ImagingRequest {
            mode: "muon3d".to_string(),
            voxel_mm: f64::NAN,
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req.voxel_mm = 5.0;
        req.muon_momentum_mev_c = 1.0e7;
        assert!(validate(&req).is_err());
    }

    #[test]
    fn compton2d_localises_a_source() {
        let out = handle(r#"{"mode":"compton2d","events":400,"iterations":10,"n":32}"#)
            .expect("compton2d demo should reconstruct");
        assert_eq!(out["dims"], json!([32, 32]));
        assert_eq!(out["image"].as_array().unwrap().len(), 32 * 32);
        assert_eq!(out["backprojection"].as_array().unwrap().len(), 32 * 32);
        assert!(out["events_accepted"].as_u64().unwrap() >= 300);
        // brightest pixel lies within a few pixels of one of the true sources
        let err = out["peak"]["nearest_source_mm"].as_f64().unwrap();
        assert!(err < 8.0, "peak is {err} mm from the nearest source");
        let fwhm = out["arm"]["fwhm_deg"].as_f64().unwrap();
        assert!(fwhm > 0.1 && fwhm < 20.0, "ARM FWHM {fwhm}");
    }

    #[test]
    fn compton2d_validates_limits() {
        assert!(handle(r#"{"mode":"compton2d","events":10}"#).is_err());
        assert!(handle(r#"{"mode":"compton2d","n":128}"#).is_err());
        assert!(handle(r#"{"mode":"compton2d","energy_res_pct":0.0}"#).is_err());
    }

    #[test]
    fn muon3d_defaults_grid_within_muon_limit() {
        let out = handle(r#"{"mode":"muon3d","tracks":200,"iterations":2}"#)
            .expect("muon3d with omitted n should default to 24 and succeed");
        assert_eq!(out["dims"], json!([24, 24, 24]));
    }

    #[test]
    fn uploaded_sinogram_and_compton_csv_reconstruct_cleanly() {
        // 1. Uploaded 2D sinogram CSV
        let n = 16;
        let geom = ParallelBeamGeometry::uniform(12, n).unwrap();
        let truth = shepp_logan_2d(n);
        let sino = forward_project_2d(&truth, &geom, n).unwrap();
        let mut sino_csv = String::new();
        for a in 0..12 {
            let row: Vec<String> = sino[a * n..(a + 1) * n]
                .iter()
                .map(|v| format!("{v:.5}"))
                .collect();
            sino_csv.push_str(&row.join(","));
            sino_csv.push('\n');
        }
        let body = serde_json::to_string(&json!({
            "mode": "fbp2d",
            "sinogram_csv": sino_csv
        }))
        .unwrap();
        let out = handle(&body).expect("uploaded sinogram fbp2d");
        assert_eq!(out["uploaded"], true);
        assert_eq!(out["dims"], json!([16, 16]));
        assert!(out["metrics"]["psnr_db"].is_null());

        // 2. Uploaded Compton list-mode CSV (re-using kinematic events from synthetic generator)
        let req = ImagingRequest {
            mode: "compton2d".into(),
            events: 80,
            seed: 9,
            ..Default::default()
        };
        let (synth, _) = synthetic_compton_events(&req);
        let mut comp_csv = String::from("x1,y1,z1,e1,x2,y2,z2,e2\n");
        for s in &synth {
            let e = &s.event;
            let e1 = e.e_in_kev - e.e_out_kev;
            comp_csv.push_str(&format!(
                "{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}\n",
                e.scatter[0],
                e.scatter[1],
                e.scatter[2],
                e1,
                e.absorber[0],
                e.absorber[1],
                e.absorber[2],
                e.e_out_kev
            ));
        }
        let cbody = serde_json::to_string(&json!({
            "mode": "compton2d",
            "n": 24,
            "iterations": 4,
            "compton_csv": comp_csv
        }))
        .unwrap();
        let cout = handle(&cbody).expect("uploaded compton_csv");
        assert_eq!(cout["uploaded"], true);
        assert_eq!(
            cout["events_accepted"].as_u64().unwrap(),
            synth.len() as u64
        );
        assert!(handle(r#"{"mode":"compton2d","compton_csv":"bad,row\n"}"#).is_err());
        assert!(handle(r#"{"mode":"fbp2d","sinogram_csv":"1,2,3\n"}"#).is_err());
    }

    #[test]
    fn uploaded_muon_csv_and_root_path_guard_work() {
        let req = ImagingRequest {
            mode: "muon3d".into(),
            n: Some(12),
            tracks: 80,
            seed: 7,
            ..Default::default()
        };
        let tracks = synthetic_muon_tracks(&req);
        let mut csv = String::from(
            "px_in,py_in,pz_in,ux_in,uy_in,uz_in,px_out,py_out,pz_out,ux_out,uy_out,uz_out\n",
        );
        for t in &tracks {
            csv.push_str(&format!(
                "{:.4},{:.4},{:.4},{:.5},{:.5},{:.5},{:.4},{:.4},{:.4},{:.5},{:.5},{:.5}\n",
                t.p_in[0],
                t.p_in[1],
                t.p_in[2],
                t.u_in[0],
                t.u_in[1],
                t.u_in[2],
                t.p_out[0],
                t.p_out[1],
                t.p_out[2],
                t.u_out[0],
                t.u_out[1],
                t.u_out[2]
            ));
        }
        let out = handle(
            &json!({
                "mode": "muon3d",
                "n": 12,
                "iterations": 3,
                "muon_csv": csv
            })
            .to_string(),
        )
        .expect("uploaded muon_csv should reconstruct");
        assert_eq!(out["uploaded"], true);
        assert_eq!(out["tracks_total"], 80);

        // Path traversal and non-.root files are always rejected
        let tmp = std::env::temp_dir();
        assert_eq!(
            handle_root_import(r#"{"root_path":"../secret.root","mode":"osem2d"}"#, &tmp)
                .unwrap_err()
                .0,
            422
        );
        assert_eq!(
            handle_root_import(r#"{"root_path":"not_a_root.txt","mode":"osem2d"}"#, &tmp)
                .unwrap_err()
                .0,
            422
        );
    }

    #[test]
    fn root_bridge_roundtrip_when_cern_root_is_installed() {
        let has_root = if cfg!(windows) {
            Command::new("wsl")
                .args([
                    "-e",
                    "bash",
                    "-lc",
                    "which root >/dev/null 2>&1 || [ -x /snap/bin/root ]",
                ])
                .status()
                .is_ok_and(|s| s.success())
        } else {
            Command::new("root")
                .arg("--version")
                .status()
                .is_ok_and(|s| s.success())
        };
        if !has_root {
            return; // Graceful skip on CI runners without CERN ROOT
        }

        let dir = std::env::temp_dir().join(format!("df_root_bridge_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root_file = dir.join("test_imaging.root");
        let make_macro = dir.join("make_test.C");
        std::fs::write(
            &make_macro,
            r#"#include <TFile.h>
#include <TH2D.h>
#include <TTree.h>
void make_test(const char* outPath) {
  TFile f(outPath, "RECREATE");
  TH2D h("sinogram", "PET Sinogram", 12, 0, 12, 16, 0, 16);
  for (int a = 1; a <= 12; ++a)
    for (int d = 1; d <= 16; ++d)
      h.SetBinContent(a, d, (d >= 5 && d <= 12) ? 10.0 : 0.2);
  h.Write();
  TTree t("compton", "Compton Hits");
  double x1=0,y1=0,z1=0,e1=200,x2=5,y2=-3,z2=-40,e2=461.657;
  t.Branch("x1",&x1,"x1/D"); t.Branch("y1",&y1,"y1/D"); t.Branch("z1",&z1,"z1/D"); t.Branch("e1",&e1,"e1/D");
  t.Branch("x2",&x2,"x2/D"); t.Branch("y2",&y2,"y2/D"); t.Branch("z2",&z2,"z2/D"); t.Branch("e2",&e2,"e2/D");
  for (int i = 0; i < 40; ++i) {
    x1 = -10.0 + 0.5 * i; y1 = -5.0 + 0.25 * i;
    x2 = x1 + 6.0; y2 = y1 - 4.0;
    t.Fill();
  }
  t.Write();
  f.Close();
}
"#,
        )
        .unwrap();

        let status = if cfg!(windows) {
            let wm = win_to_wsl_path(&make_macro);
            let wf = win_to_wsl_path(&root_file);
            Command::new("wsl")
                .args([
                    "-e",
                    "bash",
                    "-lc",
                    &format!("ROOTBIN=$(which root 2>/dev/null || echo /snap/bin/root); \"$ROOTBIN\" -l -b -q '{wm}(\"{wf}\")'"),
                ])
                .status()
                .unwrap()
        } else {
            Command::new("root")
                .args([
                    "-l",
                    "-b",
                    "-q",
                    &format!("{}(\"{}\")", make_macro.display(), root_file.display()),
                ])
                .status()
                .unwrap()
        };
        assert!(status.success(), "failed generating test .root file");

        let pet = handle_root_import(
            r#"{"root_path":"test_imaging.root","mode":"fbp2d","n":16}"#,
            &dir,
        )
        .expect("ROOT TH2 sinogram -> FBP2D");
        assert_eq!(pet["source_format"], "cern_root");
        assert_eq!(pet["root_object"], "sinogram");
        assert_eq!(pet["dims"], json!([16, 16]));

        let comp = handle_root_import(
            r#"{"root_path":"test_imaging.root","mode":"compton2d","n":20,"iterations":3}"#,
            &dir,
        )
        .expect("ROOT TTree -> Compton LM-MLEM");
        assert_eq!(comp["source_format"], "cern_root");
        assert_eq!(comp["root_object"], "compton");
        assert_eq!(comp["events_accepted"], 40);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
