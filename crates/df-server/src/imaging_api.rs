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

/// Validate every field; the error message names the offending field.
pub fn validate(req: &ImagingRequest) -> Result<(), String> {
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
        if !(50..=MAX_COMPTON_EVENTS).contains(&req.events) {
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
}
