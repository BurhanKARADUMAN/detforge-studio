//! Imaging API for the workbench UI.
//!
//! - `POST /api/imaging`: one reconstruction study, answered synchronously.
//!   Three modes, all driven by the `df-imaging` engines:
//!   - `fbp2d`: analytic filtered back-projection of a Shepp-Logan phantom
//!     (forward projection is done server-side, so the browser never ships
//!     a sinogram),
//!   - `osem2d`: iterative MLEM/OSEM reconstruction of the same sinogram,
//!   - `muon3d`: synthetic multi-angle muon scattering tomography (PoCA
//!     vertices + Poisson EM density estimate).
//!
//! The engines live in `df-imaging`; this module only validates and maps the
//! request. Limits are enforced here (grid size, angle count, iterations,
//! track count) so the browser cannot ask for an unbounded run.

use df_imaging::{
    fbp2d, forward_project_2d, highland_theta0_rad, iterative_reconstruct,
    muon_scattering_tomography, psnr, shepp_logan_2d, ssim, FilterKind, IterativeMethod,
    IterativeRequest, MuonTomographyRequest, MuonTrack, ParallelBeamGeometry, Rng,
};
use serde::Deserialize;
use serde_json::{json, Value};

/// Accepted `mode` values.
pub const MODES: [&str; 3] = ["fbp2d", "osem2d", "muon3d"];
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
            seed: 42,
        }
    }
}

impl ImagingRequest {
    /// Mode-aware grid side length (`64` for 2D modes, `24` for `muon3d`).
    pub fn effective_n(&self) -> usize {
        self.n
            .unwrap_or(if self.mode == "muon3d" { 24 } else { 64 })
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

/// Validate every field; the error message names the offending field.
pub fn validate(req: &ImagingRequest) -> Result<(), String> {
    if !MODES.contains(&req.mode.as_str()) {
        return Err(format!("mode '{}' is not one of {MODES:?}", req.mode));
    }
    let n = req.effective_n();
    let max_n = if req.mode == "muon3d" {
        MAX_NMUON
    } else {
        MAX_N2D
    };
    if !(8..=max_n).contains(&n) {
        return Err(format!("n must be in 8..={max_n}, got {n}"));
    }
    if req.mode != "muon3d" {
        if !(2..=MAX_ANGLES).contains(&req.n_angles) {
            return Err(format!(
                "n_angles must be in 2..={MAX_ANGLES}, got {}",
                req.n_angles
            ));
        }
        filter_kind(&req.filter)?;
        if req.mode == "osem2d" {
            iterative_method(&req.method)?;
            if req.n_subsets == 0 || req.n_subsets > 64 {
                return Err(format!(
                    "n_subsets must be in 1..=64, got {}",
                    req.n_subsets
                ));
            }
            let n_rays = req.n_angles * n;
            if req.method == "osem" && req.n_subsets > 1 && !n_rays.is_multiple_of(req.n_subsets) {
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

/// Run the 2D modes (fbp2d / osem2d): phantom -> sinogram -> reconstruction
/// -> PSNR/SSIM against the phantom truth.
fn run_2d(req: &ImagingRequest) -> Result<Value, (u16, String)> {
    let n = req.effective_n();
    let geom = ParallelBeamGeometry::uniform(req.n_angles, n)
        .ok_or_else(|| (422u16, "bad geometry".to_string()))?;
    let truth = shepp_logan_2d(n);
    let data = forward_project_2d(&truth, &geom, n).map_err(|e| (422u16, e))?;
    let (image, extra) = if req.mode == "fbp2d" {
        let img = fbp2d(
            &data,
            &geom,
            filter_kind(&req.filter).map_err(|e| (422u16, e))?,
        )
        .map_err(|e| (422u16, e))?;
        (img, json!({ "filter": req.filter }))
    } else {
        let rep = iterative_reconstruct(&IterativeRequest {
            n,
            geom: geom.clone(),
            data: data.clone(),
            method: iterative_method(&req.method).map_err(|e| (422u16, e))?,
            iterations: req.iterations,
            n_subsets: if req.method == "osem" {
                req.n_subsets
            } else {
                1
            },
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
            }),
        )
    };
    let p = psnr(&image, &truth).map_err(|e| (422u16, e))?;
    let s = ssim(&image, &truth).map_err(|e| (422u16, e))?;
    Ok(json!({
        "mode": req.mode,
        "dims": [n, n],
        "image": image,
        "truth": truth,
        "metrics": { "psnr_db": p, "ssim": s },
        "stats": stats_of(&image),
        "sinogram": data,
        "geom": { "n_angles": geom.n_angles, "n_det": geom.n_det },
        "extra": extra,
    }))
}

/// Run the muon3d mode: synthetic tracks -> PoCA + Poisson EM density.
fn run_muon3d(req: &ImagingRequest) -> Result<Value, (u16, String)> {
    let n = req.effective_n();
    let half = req.voxel_mm * n as f64 / 2.0;
    let tracks = synthetic_muon_tracks(req);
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
        "dims": [n, n, n],
        "voxel_mm": req.voxel_mm,
        "density": rep.density,
        "counts": rep.counts,
        "exposure": rep.exposure,
        "vertices": vertices_in,
        "tracks_total": req.tracks,
        "iterations_done": rep.iterations,
        "stats": stats_of(&rep.density),
        "metrics": { "psnr_db": Value::Null, "ssim": Value::Null },
    }))
}

/// `POST /api/imaging`: validate, reconstruct, serialize. `Err((status, message))`
/// maps to the server error contract (`df_core::error_body`).
pub fn handle(body: &str) -> Result<Value, (u16, String)> {
    let req: ImagingRequest =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;
    if req.mode == "muon3d" {
        run_muon3d(&req)
    } else {
        run_2d(&req)
    }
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
    fn muon3d_defaults_grid_within_muon_limit() {
        let out = handle(r#"{"mode":"muon3d","tracks":200,"iterations":2}"#)
            .expect("muon3d with omitted n should default to 24 and succeed");
        assert_eq!(out["dims"], json!([24, 24, 24]));
    }
}
