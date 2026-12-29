//! LOD-1.5 optical simulation driver: a rectangular crystal whose five lateral faces carry a
//! selectable reflective wrap (Polished / Ground / Teflon-Lambertian / ESR / Analytic Angular LUT /
//! Geant4 RealSurface 2.2 DAVIS LUT) and whose +Z face carries a detector (SiPM/PMT) coupled
//! through optical grease (index matched) or an air gap (Fresnel). Photons are born isotropically
//! inside the crystal with a Gaussian wavelength spectrum and exponential decay timing; absorption
//! follows Beer-Lambert (exponential free path).
//!
//! Model limits (LOD-1.5, no Geant4): the wrap finish applies to every non-detector face, the
//! detector face always uses Fresnel optics (grease only changes the outer index), Rayleigh
//! scattering is not applied to individual photon steps, `SurfaceFinish::Ground` samples UNIFIED
//! microfacet normals with Fresnel reflection/refraction, `SurfaceFinish::AnalyticLut` uses
//! analytic Fresnel/PTFE CSV approximations (not measured DAVIS data), and
//! `SurfaceFinish::RealSurfaceDavis` loads authentic Geant4 RealSurface 2.2 DAVIS LUTs
//! (`*_LUTR.z` + `*_LUT.z`, calibrated for LSO/LYSO).

use crate::geometry::BoxGeometry;
use crate::medium::peak_wavelength_nm;
use crate::photon::{Photon, SurfaceInteractionCalculator};
use crate::surface::SurfaceFinish;
use df_core::Rng;
use rayon::prelude::*;

/// Inputs of one optical simulation run
#[derive(Debug, Clone)]
pub struct SimRequest {
    /// Scintillator crystal optical properties (index, absorption, yield, decay)
    pub crystal: crate::medium::Medium,
    /// Reflective wrap finish on the five non-detector faces
    pub finish: SurfaceFinish,
    /// Optical grease on the detector face (index matching instead of an air gap)
    pub grease: bool,
    /// Whether a photon detector sits on the +Z face
    pub detector_enabled: bool,
    /// Photon detection efficiency of the detector face (0..=1)
    pub pde: f64,
    /// Number of photons to launch
    pub photons: u64,
    /// Deterministic seed
    pub seed: u64,
    /// Crystal half sizes in mm (x, y, z)
    pub half_sizes: [f64; 3],
    /// Number of arrival-time histogram bins
    pub time_bins: usize,
    /// Arrival-time histogram range in ns; <= 0 selects an auto range from the data
    pub t_max_ns: f64,
    /// Maximum number of photon tracks kept for the ray-trace preview
    pub max_tracks: usize,
    /// Maximum vertices recorded per track
    pub max_track_points: usize,
    /// Maximum interaction steps per photon
    pub max_steps: usize,
    /// Optional multi-channel SiPM readout grid `[nx, ny]` on the +Z face (enables light-sharing
    /// heatmap, Anger center-of-gravity reconstruction, and DOI light-spread `sigma_xy_mm`).
    pub sipm_array: Option<[usize; 2]>,
    /// Inactive dead-space gap between adjacent SiPM channels in mm (default 0.2 mm when arrayed).
    pub sipm_dead_gap_mm: f64,
    /// Optional fixed point emission `[x, y, z]` in mm inside the crystal (for monolithic Anger/DOI studies).
    /// When `None`, photons are born uniformly throughout the crystal volume.
    pub emission_pos_mm: Option<[f64; 3]>,
}

impl SimRequest {
    /// Conservative defaults: LYSO crystal, polished wrap, no grease, SiPM detector.
    pub fn new(
        crystal: crate::medium::Medium,
        finish: SurfaceFinish,
        photons: u64,
        seed: u64,
    ) -> Self {
        Self {
            crystal,
            finish,
            grease: false,
            detector_enabled: true,
            pde: 0.3,
            photons,
            seed,
            half_sizes: [3.0, 3.0, 20.0],
            time_bins: 40,
            t_max_ns: 0.0,
            max_tracks: 200,
            max_track_points: 64,
            // Grazing rays (|dir_z| -> 0 in a 40 mm long crystal) need many wall
            // bounces before reaching the detector face; 200 cut them off as "lost".
            // Matches GeometryContext::default.
            max_steps: 10_000,
            sipm_array: None,
            sipm_dead_gap_mm: 0.0,
            emission_pos_mm: None,
        }
    }

    /// Configure an authentic Geant4 RealSurface 2.2 DAVIS LUT on the five non-detector faces
    /// (e.g. `"PolishedTeflon"`, `"RoughTeflon"`, `"PolishedESR"`). Rejects unknown surface names;
    /// `data_dir = None` resolves from `DF_REALSURFACE_DIR` / `G4REALSURFACEDATA` /
    /// `data/RealSurface2.2` without silently falling back to analytic tables.
    pub fn with_davis_surface(
        mut self,
        surface: &str,
        data_dir: Option<&str>,
    ) -> Result<Self, String> {
        let canon = crate::realsurface::canonical_realsurface_name(surface)?;
        self.finish = SurfaceFinish::RealSurfaceDavis {
            surface: canon.to_string(),
            data_dir: data_dir
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
        };
        Ok(self)
    }

    /// Configure the official Geant4 RealSurface 2.2 `PolishedTeflon` DAVIS LUT on the five
    /// non-detector faces using the default dataset search path (no silent analytic fallback).
    pub fn with_davis_polished_teflon(mut self) -> Self {
        self.finish = SurfaceFinish::RealSurfaceDavis {
            surface: "PolishedTeflon".to_string(),
            data_dir: None,
        };
        self
    }
}

/// Optional extras (TM.7) that `SimRequest` does not carry, so the existing struct literal in
/// `df-server` keeps compiling. `SimOptions::default()` reproduces [`simulate`] bit for bit.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimOptions {
    /// Refractive index of the optical coupling on the detector face (e.g. Meltmount 1.582).
    /// `None`: legacy rule (grease = min(1.5, n_crystal), else air).
    pub coupling_index: Option<f64>,
    /// Explicit Teflon wrap on the five non-detector faces; replaces `SimRequest::finish`.
    pub teflon: Option<crate::surface::TeflonWrap>,
    /// Rayleigh-type scattering length in the crystal [mm]; `None` = no bulk scattering.
    pub scatter_length_mm: Option<f64>,
}

/// Finite sensor behind the +Z face (TM.12). Light that leaves the crystal through the coupling
/// crosses a plane cover window and counts only if it lands inside the active area; the crystal
/// face, the window and the active area are concentric. The coupling layer has zero thickness.
/// The window is laterally unbounded and light landing outside the active area is lost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SensorWindow {
    /// Half sizes of the active area in mm (x, y).
    pub active_half_mm: [f64; 2],
    /// Window thickness in mm; 0 = the active area touches the coupling, no window interface.
    pub thickness_mm: f64,
    /// Refractive index of the window (unused for thickness 0).
    pub refractive_index: f64,
}

impl SensorWindow {
    /// Construct a validated finite sensor active area and cover window behind the +Z coupling.
    /// `thickness_mm == 0.0` disables the window interface and reproduces an unwindowed sensor
    /// bit for bit when `active_half_mm` covers the crystal readout face.
    pub fn new(
        active_half_mm: [f64; 2],
        thickness_mm: f64,
        refractive_index: f64,
    ) -> Result<Self, String> {
        if !active_half_mm.iter().all(|h| h.is_finite() && *h > 0.0) {
            return Err(format!("active area half sizes {active_half_mm:?}"));
        }
        if !thickness_mm.is_finite() || thickness_mm < 0.0 {
            return Err(format!("window thickness {thickness_mm}"));
        }
        if thickness_mm > 0.0 && (!refractive_index.is_finite() || refractive_index < 1.0) {
            return Err(format!("window index {refractive_index}"));
        }
        Ok(Self {
            active_half_mm,
            thickness_mm,
            refractive_index,
        })
    }
}

/// TM.12 extras that neither `SimRequest` nor `SimOptions` carries, so the struct literals of the
/// locked runs keep compiling. The default reproduces [`simulate_with_options`] bit for bit.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SimExtras {
    /// Wrap in optical contact on the five non-detector faces; excludes `SimOptions::teflon`.
    pub contact_wrap: Option<crate::surface::ContactWrap>,
    /// Finite sensor; `None`: the sensor covers the whole +Z face.
    pub sensor: Option<SensorWindow>,
}

/// [`SimResult`] plus the light lost beside the sensor.
#[derive(Debug, Clone)]
pub struct ExtendedResult {
    /// `lost == pde_missed + step_limit_lost + edge_lost` (no SiPM array here).
    pub sim: SimResult,
    /// Photons that left the crystal through the readout face but missed the active area.
    pub edge_lost: u64,
}

fn check_wrap(w: &crate::surface::ContactWrap) -> Result<(), String> {
    if !(0.0..=1.0).contains(&w.reflectivity) {
        return Err(format!("contact wrap reflectivity {}", w.reflectivity));
    }
    if !w.refractive_index.is_finite() || w.refractive_index < 1.0 {
        return Err(format!("contact wrap index {}", w.refractive_index));
    }
    if !w.sigma_alpha_rad.is_finite() || w.sigma_alpha_rad < 0.0 {
        return Err(format!("contact wrap sigma_alpha {}", w.sigma_alpha_rad));
    }
    Ok(())
}

impl SimExtras {
    /// Attach a finite sensor active area and cover window behind the +Z coupling interface.
    pub fn with_sensor_window(mut self, window: SensorWindow) -> Self {
        self.sensor = Some(window);
        self
    }

    fn check(&self, req: &SimRequest, opts: &SimOptions) -> Result<(), String> {
        let index = |n: f64| n.is_finite() && n >= 1.0;
        if matches!(req.finish, SurfaceFinish::RealSurfaceDavis { .. })
            && (self.contact_wrap.is_some() || opts.teflon.is_some())
        {
            return Err("RealSurfaceDavis excludes contact_wrap and SimOptions::teflon".into());
        }
        if let Some(w) = &self.contact_wrap {
            if opts.teflon.is_some() {
                return Err("contact_wrap and SimOptions::teflon are both set".into());
            }
            check_wrap(w)?;
        }
        if let Some(w) = &self.sensor {
            if !req.detector_enabled || req.sipm_array.is_some() {
                return Err("a sensor window needs a detector and no SiPM array".into());
            }
            if !w.active_half_mm.iter().all(|h| h.is_finite() && *h > 0.0) {
                return Err(format!("active area half sizes {:?}", w.active_half_mm));
            }
            if !w.thickness_mm.is_finite() || w.thickness_mm < 0.0 {
                return Err(format!("window thickness {}", w.thickness_mm));
            }
            if w.thickness_mm > 0.0 && !index(w.refractive_index) {
                return Err(format!("window index {}", w.refractive_index));
            }
        }
        Ok(())
    }
}

/// Outcome category of one tracked photon
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackStatus {
    /// Detected on the detector face
    Detected,
    /// Absorbed inside the crystal (Beer-Lambert)
    Absorbed,
    /// Transmitted out through a wrap face (lost)
    Escaped,
    /// Missed the detector (PDE roll) or terminated by a step limit
    Lost,
}

impl TrackStatus {
    /// Stable string used in JSON and the UI
    pub fn as_str(&self) -> &'static str {
        match self {
            TrackStatus::Detected => "detected",
            TrackStatus::Absorbed => "absorbed",
            TrackStatus::Escaped => "escaped",
            TrackStatus::Lost => "lost",
        }
    }
}

/// One photon trajectory for the ray-trace preview
#[derive(Debug, Clone, serde::Serialize)]
pub struct Track {
    /// How the photon ended
    pub status: TrackStatus,
    /// Polyline vertices in mm (birth point first, then each interaction)
    pub points: Vec<[f64; 3]>,
}

/// Multi-SiPM array light-sharing and Anger logic readout summary on the +Z detector face.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SipmArrayResult {
    pub nx: usize,
    pub ny: usize,
    pub pitch_x_mm: f64,
    pub pitch_y_mm: f64,
    pub dead_gap_mm: f64,
    /// Row-major (`iy * nx + ix`) detected photon counts per SiPM pixel.
    pub counts: Vec<u64>,
    /// Photons transmitted through the +Z face that fell into inter-pixel dead gaps.
    pub dead_gap_hits: u64,
    /// Anger center-of-gravity X coordinate [mm].
    pub x_anger_mm: Option<f64>,
    /// Anger center-of-gravity Y coordinate [mm].
    pub y_anger_mm: Option<f64>,
    /// RMS light spread along X [mm].
    pub sigma_x_mm: Option<f64>,
    /// RMS light spread along Y [mm].
    pub sigma_y_mm: Option<f64>,
    /// Combined 2D light-spread width `sqrt(sigma_x^2 + sigma_y^2)` [mm] (DOI estimator).
    pub sigma_xy_mm: Option<f64>,
    /// True gamma interaction `(x, y)` [mm] when `emission_pos_mm` was fixed.
    pub true_xy_mm: Option<[f64; 2]>,
    /// Radial Anger localization error `hypot(x_anger - x_true, y_anger - y_true)` [mm].
    pub position_error_mm: Option<f64>,
}

/// Aggregated result of one simulation run
#[derive(Debug, Clone, serde::Serialize)]
pub struct SimResult {
    /// Photons launched
    pub emitted: u64,
    /// Detected on the detector face
    pub detected: u64,
    /// Absorbed inside the crystal
    pub absorbed: u64,
    /// Transmitted out through a wrap face
    pub escaped: u64,
    /// Missed the detector (PDE roll), hit dead gap, or reached step limit
    /// (`lost == pde_missed + step_limit_lost + dead_gap_hits`).
    pub lost: u64,
    /// Photons transmitted into the detector face that did not pass the PDE roll.
    pub pde_missed: u64,
    /// Photons terminated by `max_steps` before detection, absorption, or escape.
    pub step_limit_lost: u64,
    /// Light collection efficiency: detected / emitted
    pub lce: f64,
    /// Crystal half sizes in mm (x, y, z)
    pub half_sizes: [f64; 3],
    /// Arrival-time histogram of detected photons: (bin center ns, count)
    pub arrival_hist: Vec<(f64, f64)>,
    /// Optical-transit histogram of detected photons (detection time minus emission time, i.e.
    /// without the scintillation decay): (bin center ns, count). Feeds the timing model.
    pub transit_hist: Vec<(f64, f64)>,
    /// Mean arrival time of detected photons in ns; `None` when nothing was detected
    pub mean_arrival_ns: Option<f64>,
    /// First `max_tracks` photon tracks for the preview
    pub tracks: Vec<Track>,
    /// Multi-SiPM light-sharing & Anger logic result when `sipm_array` was configured
    #[serde(skip_serializing_if = "Option::is_none")]
    pub array_readout: Option<SipmArrayResult>,
    /// Non-fatal model warnings (e.g., deprecated `lut_davis` alias or RealSurface 2.2 DAVIS LUT
    /// applied to a non-LSO/LYSO crystal).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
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

struct BlockOutcome {
    detected: u64,
    absorbed: u64,
    escaped: u64,
    lost: u64,
    pde_missed: u64,
    step_limit_lost: u64,
    dead_gap_hits: u64,
    edge_lost: u64,
    channel_counts: Vec<u64>,
    arrivals_ns: Vec<f64>,
    /// Arrival time minus emission time (optical transit only) of detected photons [ns].
    transit_ns: Vec<f64>,
    tracks: Vec<Track>,
}

/// Photons per deterministic parallel block (`Rng::stream(seed, block)`).
const PARALLEL_BLOCK_PHOTONS: u64 = 4_096;

/// Collect model/deprecation warnings and pre-validate any external RealSurface 2.2 LUT data.
fn collect_warnings_and_validate(req: &SimRequest) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    match &req.finish {
        SurfaceFinish::RealSurfaceDavis { surface, data_dir } => {
            let dir_path = data_dir.as_deref().map(std::path::Path::new);
            crate::realsurface::RealSurfaceDavisLut::load(surface, dir_path)?;
            let cname = req.crystal.name.to_ascii_uppercase();
            if !cname.contains("LSO") && !cname.contains("LYSO") {
                warnings.push(format!(
                    "Geant4 RealSurface 2.2 DAVIS LUTs are calibrated for LSO/LYSO (n=1.82); \
                     applying '{}' to crystal '{}' (n={:.2}) is outside their validated scope.",
                    surface, req.crystal.name, req.crystal.refractive_index
                ));
            }
        }
        SurfaceFinish::LutDavis { lut_path } => {
            warnings.push(format!(
                "Deprecated finish alias 'lut_davis' (profile '{lut_path}'): routes to analytic \
                 Fresnel/PTFE CSV approximation (NOT measured UC Davis RealSurface data). \
                 Use 'analytic_lut' for analytic tables or 'realsurface_davis' for Geant4 RealSurface 2.2."
            ));
        }
        SurfaceFinish::AnalyticLut { profile } => {
            let p_low = profile.to_ascii_lowercase();
            if p_low.starts_with("davis_") {
                warnings.push(format!(
                    "Deprecated LUT profile name '{profile}': renamed to '{}' \
                     (analytic Fresnel/PTFE approximation, not measured DAVIS data).",
                    p_low.replacen("davis_", "analytic_", 1)
                ));
            }
        }
        _ => {}
    }
    Ok(warnings)
}

/// Checked entry point: validates and pre-loads external Geant4 RealSurface 2.2 DAVIS LUTs,
/// returning an explicit `Err` when requested data files are absent (never silently falling back
/// to analytic tables).
pub fn simulate_checked(req: &SimRequest) -> Result<SimResult, String> {
    let warnings = collect_warnings_and_validate(req)?;
    let mut res = simulate_inner(req, &SimOptions::default(), &SimExtras::default(), None).sim;
    res.warnings = warnings;
    Ok(res)
}

/// Run one LOD-1.5 optical simulation. Deterministic for a given `SimRequest::seed`
/// regardless of thread count (fixed-size blocks with `Rng::stream`).
pub fn simulate(req: &SimRequest) -> SimResult {
    simulate_with_options(req, &SimOptions::default())
}

/// [`simulate`] with the TM.7 extras (coupling index, explicit Teflon wrap, bulk scattering).
pub fn simulate_with_options(req: &SimRequest, opts: &SimOptions) -> SimResult {
    let warnings = collect_warnings_and_validate(req).unwrap_or_else(|e| vec![e]);
    let mut res = simulate_inner(req, opts, &SimExtras::default(), None).sim;
    res.warnings = warnings;
    res
}

/// [`simulate_with_options`] with the TM.12 extras (contact wrap, finite sensor with a window).
pub fn simulate_extended(
    req: &SimRequest,
    opts: &SimOptions,
    extras: &SimExtras,
) -> Result<ExtendedResult, String> {
    simulate_far_face(req, opts, extras, None)
}

/// [`simulate_extended`] with a different surface on the face opposite to the sensor (-Z), e.g.
/// an unpolished crystal end (TM.13). `None` is [`simulate_extended`] bit for bit.
pub fn simulate_far_face(
    req: &SimRequest,
    opts: &SimOptions,
    extras: &SimExtras,
    far_face: Option<&crate::surface::ContactWrap>,
) -> Result<ExtendedResult, String> {
    extras.check(req, opts)?;
    far_face.map_or(Ok(()), check_wrap)?;
    let warnings = collect_warnings_and_validate(req)?;
    let mut res = simulate_inner(req, opts, extras, far_face);
    res.sim.warnings = warnings;
    Ok(res)
}

/// Most round trips between the window and the crystal that are followed inside the coupling. At
/// grazing incidence both faces reflect with R -> 1 (exactly 1 at 90 degrees), so the number of
/// trips has no upper bound of its own.
const MAX_COUPLING_ROUND_TRIPS: usize = 10_000;

/// What the finite sensor does with a photon that has crossed crystal -> coupling.
enum SensorHit {
    /// Reaches the active area after this extra transit time [ps].
    Active(f64),
    /// Lands beside the active area.
    Missed,
    /// Reflected at the window surface and back in the crystal; the z direction is reversed.
    BackToCrystal,
    /// Still between the two faces after [`MAX_COUPLING_ROUND_TRIPS`]; counted as step-limit loss.
    Trapped,
}

/// Follow a photon from the exit point `xy` with direction `dir` in the coupling (index `n_c`).
fn sensor_hit(
    w: &SensorWindow,
    xy: [f64; 2],
    dir: [f64; 3],
    n_cr: f64,
    n_c: f64,
    rng: &mut Rng,
) -> SensorHit {
    let mut at = xy;
    let mut delay_ps = 0.0;
    if w.thickness_mm > 0.0 {
        let calc = SurfaceInteractionCalculator;
        let face = [0.0, 0.0, 1.0];
        let mut into_window = None;
        for _ in 0..MAX_COUPLING_ROUND_TRIPS {
            let (i, d) = calc.calculate_interaction(
                dir,
                face,
                n_c,
                w.refractive_index,
                &SurfaceFinish::Polished,
                rng,
            );
            if i.is_refract() {
                into_window = Some(d);
                break;
            }
            // back through the coupling: by symmetry the polar angle never changes
            let down = [dir[0], dir[1], -dir[2]];
            let (i, _) =
                calc.calculate_interaction(down, face, n_c, n_cr, &SurfaceFinish::Polished, rng);
            if i.is_refract() {
                return SensorHit::BackToCrystal;
            }
        }
        let Some(into_window) = into_window else {
            return SensorHit::Trapped;
        };
        let path = w.thickness_mm / into_window[2];
        at = [xy[0] + into_window[0] * path, xy[1] + into_window[1] * path];
        delay_ps = path * crate::photon::PS_PER_MM_VACUUM * w.refractive_index;
    }
    if at[0].abs() <= w.active_half_mm[0] && at[1].abs() <= w.active_half_mm[1] {
        SensorHit::Active(delay_ps)
    } else {
        SensorHit::Missed
    }
}

fn simulate_inner(
    req: &SimRequest,
    opts: &SimOptions,
    extras: &SimExtras,
    far_face: Option<&crate::surface::ContactWrap>,
) -> ExtendedResult {
    let n_bins = req.time_bins.max(1);
    let geom_valid = req.half_sizes.iter().all(|h| h.is_finite() && *h > 0.0);
    if req.photons == 0 || !geom_valid {
        let t_max_ns = if req.t_max_ns.is_finite() && req.t_max_ns > 0.0 {
            req.t_max_ns
        } else {
            1.0
        };
        let bin_w = t_max_ns / n_bins as f64;
        let arrival_hist = (0..n_bins)
            .map(|i| ((i as f64 + 0.5) * bin_w, 0.0))
            .collect();
        let sim = SimResult {
            emitted: req.photons,
            detected: 0,
            absorbed: 0,
            escaped: 0,
            lost: req.photons,
            pde_missed: 0,
            step_limit_lost: req.photons,
            lce: 0.0,
            half_sizes: req.half_sizes,
            arrival_hist,
            transit_hist: Vec::new(),
            mean_arrival_ns: None,
            tracks: Vec::new(),
            array_readout: None,
            warnings: Vec::new(),
        };
        return ExtendedResult { sim, edge_lost: 0 };
    }

    let array_cfg = req
        .sipm_array
        .filter(|&[nx, ny]| nx >= 1 && ny >= 1 && nx <= 32 && ny <= 32);
    let array_len = array_cfg.map_or(0, |[nx, ny]| nx * ny);
    let dead_gap_mm = if req.sipm_dead_gap_mm.is_finite() {
        req.sipm_dead_gap_mm.max(0.0)
    } else {
        0.0
    };
    let fixed_birth = req.emission_pos_mm.filter(|p| {
        (0..3).all(|k| p[k].is_finite() && p[k].abs() < req.half_sizes[k] * (1.0 - 1e-6))
    });

    let box_geom = BoxGeometry::new(req.half_sizes);
    let calc = SurfaceInteractionCalculator;
    let n_cr = if req.crystal.refractive_index.is_finite() && req.crystal.refractive_index >= 1.0 {
        req.crystal.refractive_index
    } else {
        1.0
    };
    let l_abs_mm =
        if req.crystal.absorption_length_um.is_finite() && req.crystal.absorption_length_um > 0.0 {
            req.crystal.absorption_length_um / 1000.0
        } else {
            0.0
        };
    let l_sc_mm = opts.scatter_length_mm.filter(|l| l.is_finite() && *l > 0.0);
    let peak_nm_raw = peak_wavelength_nm(&req.crystal);
    let peak_nm = if peak_nm_raw.is_finite() && peak_nm_raw > 0.0 {
        peak_nm_raw
    } else {
        420.0
    };
    let decay_ns = if req.crystal.scintillation_decay_time_ns.is_finite()
        && req.crystal.scintillation_decay_time_ns > 0.0
    {
        req.crystal.scintillation_decay_time_ns
    } else {
        0.0
    };
    let pde = if req.pde.is_finite() {
        req.pde.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let preloaded_davis = match &req.finish {
        SurfaceFinish::RealSurfaceDavis { surface, data_dir } => {
            let dir_path = data_dir.as_deref().map(std::path::Path::new);
            crate::realsurface::RealSurfaceDavisLut::load(surface, dir_path).ok()
        }
        _ => None,
    };
    let davis_ref = preloaded_davis.as_deref();

    let run_block = |block_idx: u64| -> BlockOutcome {
        let start = block_idx * PARALLEL_BLOCK_PHOTONS;
        let count = (req.photons - start).min(PARALLEL_BLOCK_PHOTONS);
        let mut rng = Rng::stream(req.seed, block_idx);
        let mut detected = 0u64;
        let mut absorbed = 0u64;
        let mut escaped = 0u64;
        let mut lost = 0u64;
        let mut pde_missed = 0u64;
        let mut step_limit_lost = 0u64;
        let mut dead_gap_hits = 0u64;
        let mut edge_lost = 0u64;
        let mut channel_counts = vec![0u64; array_len];
        let mut arrivals_ns: Vec<f64> = Vec::new();
        let mut transit_ns: Vec<f64> = Vec::new();
        let mut tracks: Vec<Track> = Vec::new();

        for local_i in 0..count {
            let global_i = start + local_i;
            let pos = if let Some(fp) = fixed_birth {
                fp
            } else {
                [
                    (rng.next_f64() - 0.5) * 2.0 * req.half_sizes[0],
                    (rng.next_f64() - 0.5) * 2.0 * req.half_sizes[1],
                    (rng.next_f64() - 0.5) * 2.0 * req.half_sizes[2],
                ]
            };
            let dir = isotropic_direction(&mut rng);
            // Gaussian emission spectrum around the crystal peak, clamped to the visible band
            let wl = (peak_nm + rng.next_normal(0.0, 0.15 * peak_nm)).clamp(300.0, 700.0);
            let t0_ps = exponential_sample(&mut rng, decay_ns) * 1000.0;
            let mut p = Photon::new(pos, dir, wl, t0_ps);

            let mut status = TrackStatus::Lost; // default: step limit reached
            let mut loss_reason_pde = false;
            let mut loss_reason_dead_gap = false;
            let mut loss_reason_edge = false;
            let mut track_points: Vec<[f64; 3]> = Vec::new();
            if global_i < req.max_tracks as u64 {
                track_points.push(p.position);
            }

            let mut steps = 0usize;
            while steps < req.max_steps {
                steps += 1;
                let hits = box_geom.intersect_ray(p.position, p.direction);
                let Some(hit) = crate::geometry::Intersection::closest(&hits) else {
                    // A ray starting exactly on a boundary plane has t = 0 there, which
                    // `closest` filters out; if no other face catches it the photon would
                    // be falsely lost. Count it as escaped through the wrap instead.
                    status = TrackStatus::Escaped;
                    break;
                };
                // Beer-Lambert: sample the absorption free path before crossing to the boundary
                let l_abs = if l_abs_mm > 0.0 {
                    exponential_sample(&mut rng, l_abs_mm)
                } else {
                    f64::INFINITY
                };
                let l_sc = match l_sc_mm {
                    Some(ls) => exponential_sample(&mut rng, ls),
                    None => f64::INFINITY,
                };
                if l_abs < hit.distance_mm && l_abs <= l_sc {
                    status = TrackStatus::Absorbed;
                    if !track_points.is_empty() {
                        let end = [
                            p.position[0] + p.direction[0] * l_abs,
                            p.position[1] + p.direction[1] * l_abs,
                            p.position[2] + p.direction[2] * l_abs,
                        ];
                        if track_points.len() < req.max_track_points {
                            track_points.push(end);
                        }
                    }
                    break;
                }
                if l_sc < hit.distance_mm {
                    // bulk scattering event before the wall: move, change direction, continue
                    p.propagate(l_sc);
                    p.time_ps += l_sc * crate::photon::PS_PER_MM_VACUUM * (n_cr - 1.0);
                    p.direction = calc.scatter_rayleigh(p.direction, &mut rng);
                    if !track_points.is_empty() && track_points.len() < req.max_track_points {
                        track_points.push(p.position);
                    }
                    continue;
                }
                p.propagate(hit.distance_mm);
                // `propagate` adds the vacuum transit; slow the clock by the crystal
                // index: medium transit is n x vacuum, so add (n - 1) x vacuum here.
                p.time_ps += hit.distance_mm * crate::photon::PS_PER_MM_VACUUM * (n_cr - 1.0);
                if !track_points.is_empty() && track_points.len() < req.max_track_points {
                    track_points.push(p.position);
                }

                // Detector face = the +Z cap: identify it by the normal axis, not the position
                // (x/y face hits also have position[2] > 0).
                let detector_face =
                    req.detector_enabled && hit.normal[2].abs() > 0.5 && hit.position[2] > 0.0;
                if detector_face {
                    // Optical grease / silicone resin window (n = 1.50, matching Geant4 optical_setup.hh)
                    // versus an air gap (n = 1.0).
                    let n2 = match opts.coupling_index {
                        Some(nc) if nc.is_finite() && nc >= 1.0 => nc,
                        _ if req.grease => 1.50_f64.min(n_cr),
                        _ => 1.0,
                    };
                    let (interaction, new_dir) = calc.calculate_interaction(
                        p.direction,
                        hit.normal,
                        n_cr,
                        n2,
                        &SurfaceFinish::Polished,
                        &mut rng,
                    );
                    match interaction {
                        crate::surface::SurfaceInteraction::Reflect { .. }
                        | crate::surface::SurfaceInteraction::TIR => {
                            p.direction = new_dir;
                            p.n_reflections += 1;
                            const EPS_MM: f64 = 1e-9;
                            p.position = [
                                p.position[0] + p.direction[0] * EPS_MM,
                                p.position[1] + p.direction[1] * EPS_MM,
                                p.position[2] + p.direction[2] * EPS_MM,
                            ];
                        }
                        crate::surface::SurfaceInteraction::Refract { .. } => {
                            if let Some(w) = &extras.sensor {
                                let xy = [p.position[0], p.position[1]];
                                match sensor_hit(w, xy, new_dir, n_cr, n2, &mut rng) {
                                    SensorHit::Active(delay_ps) => p.time_ps += delay_ps,
                                    SensorHit::Missed => {
                                        loss_reason_edge = true;
                                        break;
                                    }
                                    // status stays Lost: booked under step_limit_lost
                                    SensorHit::Trapped => break,
                                    SensorHit::BackToCrystal => {
                                        p.direction[2] = -p.direction[2].abs();
                                        p.n_reflections += 1;
                                        p.position[2] -= 1e-9;
                                        continue;
                                    }
                                }
                            }
                            if let Some([nx, ny]) = array_cfg {
                                let w_x = 2.0 * req.half_sizes[0];
                                let w_y = 2.0 * req.half_sizes[1];
                                let pitch_x = w_x / nx as f64;
                                let pitch_y = w_y / ny as f64;
                                let u_x = (p.position[0] + req.half_sizes[0]).clamp(0.0, w_x);
                                let u_y = (p.position[1] + req.half_sizes[1]).clamp(0.0, w_y);
                                let ix = ((u_x / pitch_x).floor() as usize).min(nx - 1);
                                let iy = ((u_y / pitch_y).floor() as usize).min(ny - 1);
                                let lx = u_x - (ix as f64 + 0.5) * pitch_x;
                                let ly = u_y - (iy as f64 + 0.5) * pitch_y;
                                let half_active_x = 0.5 * (pitch_x - dead_gap_mm).max(0.0);
                                let half_active_y = 0.5 * (pitch_y - dead_gap_mm).max(0.0);
                                let in_dead_gap = dead_gap_mm > 0.0
                                    && (lx.abs() > half_active_x || ly.abs() > half_active_y);
                                if in_dead_gap {
                                    dead_gap_hits += 1;
                                    loss_reason_dead_gap = true;
                                    status = TrackStatus::Lost;
                                } else if rng.next_f64() < pde {
                                    channel_counts[iy * nx + ix] += 1;
                                    status = TrackStatus::Detected;
                                } else {
                                    loss_reason_pde = true;
                                    status = TrackStatus::Lost;
                                }
                            } else {
                                status = if rng.next_f64() < pde {
                                    TrackStatus::Detected
                                } else {
                                    loss_reason_pde = true;
                                    TrackStatus::Lost
                                };
                            }
                            break;
                        }
                        crate::surface::SurfaceInteraction::Absorb => {
                            status = TrackStatus::Absorbed;
                            break;
                        }
                    }
                } else {
                    // Wrap face: the user-selected finish, crystal -> air boundary
                    let far =
                        far_face.filter(|_| hit.normal[2].abs() > 0.5 && hit.position[2] < 0.0);
                    let (interaction, new_dir) =
                        if let Some(cw) = far.or(extras.contact_wrap.as_ref()) {
                            calc.calculate_contact_wrap(p.direction, hit.normal, n_cr, cw, &mut rng)
                        } else if let Some(tw) = &opts.teflon {
                            calc.calculate_teflon_wrap(p.direction, hit.normal, n_cr, tw, &mut rng)
                        } else {
                            calc.calculate_interaction_with_davis(
                                p.direction,
                                hit.normal,
                                n_cr,
                                1.0,
                                &req.finish,
                                davis_ref,
                                &mut rng,
                            )
                        };
                    match interaction {
                        crate::surface::SurfaceInteraction::Reflect { .. }
                        | crate::surface::SurfaceInteraction::TIR => {
                            p.direction = new_dir;
                            p.n_reflections += 1;
                            const EPS_MM: f64 = 1e-9;
                            p.position = [
                                p.position[0] + p.direction[0] * EPS_MM,
                                p.position[1] + p.direction[1] * EPS_MM,
                                p.position[2] + p.direction[2] * EPS_MM,
                            ];
                        }
                        crate::surface::SurfaceInteraction::Refract { .. } => {
                            status = TrackStatus::Escaped;
                            break;
                        }
                        crate::surface::SurfaceInteraction::Absorb => {
                            status = TrackStatus::Absorbed;
                            break;
                        }
                    }
                }
            }

            match status {
                TrackStatus::Detected => {
                    detected += 1;
                    let t_ns = p.time_ps / 1000.0;
                    if t_ns.is_finite() && t_ns >= 0.0 {
                        arrivals_ns.push(t_ns);
                        transit_ns.push(((p.time_ps - t0_ps) / 1000.0).max(0.0));
                    }
                }
                TrackStatus::Absorbed => absorbed += 1,
                TrackStatus::Escaped => escaped += 1,
                TrackStatus::Lost => {
                    lost += 1;
                    if loss_reason_pde {
                        pde_missed += 1;
                    } else if loss_reason_edge {
                        edge_lost += 1;
                    } else if !loss_reason_dead_gap {
                        step_limit_lost += 1;
                    }
                }
            }
            if !track_points.is_empty() {
                tracks.push(Track {
                    status,
                    points: track_points,
                });
            }
        }

        BlockOutcome {
            detected,
            absorbed,
            escaped,
            lost,
            pde_missed,
            step_limit_lost,
            dead_gap_hits,
            edge_lost,
            channel_counts,
            arrivals_ns,
            transit_ns,
            tracks,
        }
    };

    let n_blocks = req.photons.div_ceil(PARALLEL_BLOCK_PHOTONS);
    let blocks: Vec<BlockOutcome> = if n_blocks <= 1 {
        vec![run_block(0)]
    } else {
        (0..n_blocks).into_par_iter().map(run_block).collect()
    };

    let mut detected = 0u64;
    let mut absorbed = 0u64;
    let mut escaped = 0u64;
    let mut lost = 0u64;
    let mut pde_missed = 0u64;
    let mut step_limit_lost = 0u64;
    let mut dead_gap_hits = 0u64;
    let mut edge_lost = 0u64;
    let mut channel_counts = vec![0u64; array_len];
    let total_arrivals: usize = blocks.iter().map(|b| b.arrivals_ns.len()).sum();
    let mut arrivals_ns: Vec<f64> = Vec::with_capacity(total_arrivals);
    let mut transit_all: Vec<f64> = Vec::with_capacity(total_arrivals);
    let mut tracks: Vec<Track> = Vec::with_capacity(req.max_tracks.min(req.photons as usize));
    for b in blocks {
        detected += b.detected;
        absorbed += b.absorbed;
        escaped += b.escaped;
        lost += b.lost;
        pde_missed += b.pde_missed;
        step_limit_lost += b.step_limit_lost;
        dead_gap_hits += b.dead_gap_hits;
        edge_lost += b.edge_lost;
        for (dst, src) in channel_counts.iter_mut().zip(b.channel_counts.iter()) {
            *dst += *src;
        }
        arrivals_ns.extend_from_slice(&b.arrivals_ns);
        transit_all.extend_from_slice(&b.transit_ns);
        tracks.extend(b.tracks);
    }

    // Arrival-time histogram over [0, t_max]
    let t_max_ns = if req.t_max_ns.is_finite() && req.t_max_ns > 0.0 {
        req.t_max_ns
    } else {
        let peak = arrivals_ns.iter().fold(0.0f64, |a, &b| a.max(b));
        (peak * 1.05).max(1.0)
    };
    let bin_w = t_max_ns / n_bins as f64;
    let mut counts = vec![0u64; n_bins];
    for a in &arrivals_ns {
        let idx = ((a / bin_w) as usize).min(n_bins - 1);
        counts[idx] += 1;
    }
    let arrival_hist = counts
        .iter()
        .enumerate()
        .map(|(i, c)| ((i as f64 + 0.5) * bin_w, *c as f64))
        .collect();

    // Optical-transit histogram (emission → detection, decay excluded) over [0, 1.05 max]
    let t_peak = transit_all.iter().fold(0.0f64, |a, &b| a.max(b));
    let tw = (t_peak * 1.05).max(1e-3) / n_bins as f64;
    let mut tcounts = vec![0u64; n_bins];
    for t in &transit_all {
        tcounts[((t / tw) as usize).min(n_bins - 1)] += 1;
    }
    let transit_hist: Vec<(f64, f64)> = tcounts
        .iter()
        .enumerate()
        .map(|(i, c)| ((i as f64 + 0.5) * tw, *c as f64))
        .collect();
    let mean_arrival_ns = if arrivals_ns.is_empty() {
        None
    } else {
        Some(arrivals_ns.iter().sum::<f64>() / arrivals_ns.len() as f64)
    };
    let lce = detected as f64 / req.photons as f64;
    let array_readout = array_cfg.map(|[nx, ny]| {
        let pitch_x_mm = 2.0 * req.half_sizes[0] / nx as f64;
        let pitch_y_mm = 2.0 * req.half_sizes[1] / ny as f64;
        let total_ch: u64 = channel_counts.iter().sum();
        let (x_anger_mm, y_anger_mm, sigma_x_mm, sigma_y_mm, sigma_xy_mm) = if total_ch > 0 {
            let n_tot = total_ch as f64;
            let mut sx = 0.0;
            let mut sy = 0.0;
            for iy in 0..ny {
                let cy = -req.half_sizes[1] + (iy as f64 + 0.5) * pitch_y_mm;
                for ix in 0..nx {
                    let cx = -req.half_sizes[0] + (ix as f64 + 0.5) * pitch_x_mm;
                    let w = channel_counts[iy * nx + ix] as f64;
                    sx += w * cx;
                    sy += w * cy;
                }
            }
            let xa = sx / n_tot;
            let ya = sy / n_tot;
            let mut vx = 0.0;
            let mut vy = 0.0;
            for iy in 0..ny {
                let cy = -req.half_sizes[1] + (iy as f64 + 0.5) * pitch_y_mm;
                for ix in 0..nx {
                    let cx = -req.half_sizes[0] + (ix as f64 + 0.5) * pitch_x_mm;
                    let w = channel_counts[iy * nx + ix] as f64;
                    vx += w * (cx - xa) * (cx - xa);
                    vy += w * (cy - ya) * (cy - ya);
                }
            }
            let sig_x = (vx / n_tot).sqrt();
            let sig_y = (vy / n_tot).sqrt();
            (
                Some(xa),
                Some(ya),
                Some(sig_x),
                Some(sig_y),
                Some((sig_x * sig_x + sig_y * sig_y).sqrt()),
            )
        } else {
            (None, None, None, None, None)
        };
        let true_xy_mm = fixed_birth.map(|p| [p[0], p[1]]);
        let position_error_mm = match (x_anger_mm, y_anger_mm, true_xy_mm) {
            (Some(xa), Some(ya), Some([tx, ty])) => {
                Some(((xa - tx).powi(2) + (ya - ty).powi(2)).sqrt())
            }
            _ => None,
        };
        SipmArrayResult {
            nx,
            ny,
            pitch_x_mm,
            pitch_y_mm,
            dead_gap_mm,
            counts: channel_counts,
            dead_gap_hits,
            x_anger_mm,
            y_anger_mm,
            sigma_x_mm,
            sigma_y_mm,
            sigma_xy_mm,
            true_xy_mm,
            position_error_mm,
        }
    });

    let sim = SimResult {
        emitted: req.photons,
        detected,
        absorbed,
        escaped,
        lost,
        pde_missed,
        step_limit_lost,
        lce,
        half_sizes: req.half_sizes,
        arrival_hist,
        transit_hist,
        mean_arrival_ns,
        tracks,
        array_readout,
        warnings: Vec::new(),
    };
    ExtendedResult { sim, edge_lost }
}

#[cfg(test)]
mod sensor_hit_tests {
    use super::*;

    const N_CR: f64 = 1.82;
    const N_C: f64 = 1.41;

    fn window(refractive_index: f64) -> SensorWindow {
        SensorWindow {
            active_half_mm: [1e9, 1e9],
            thickness_mm: 0.2,
            refractive_index,
        }
    }

    fn at_cos(cos: f64) -> [f64; 3] {
        [(1.0 - cos * cos).sqrt(), 0.0, cos]
    }

    /// Exactly 90 degrees in the coupling: R = 1 at both faces, for a denser and for a thinner
    /// window. Without the bound this test never returns.
    #[test]
    fn grazing_photon_between_two_perfect_reflectors_terminates() {
        for (n_w, cos) in [(1.5, 0.0), (1.3, 0.0), (1.5, 1e-12)] {
            for seed in 0..20 {
                let mut rng = Rng::new(seed);
                let hit = sensor_hit(&window(n_w), [0.0; 2], at_cos(cos), N_CR, N_C, &mut rng);
                assert!(matches!(hit, SensorHit::Trapped), "window {n_w}, {cos}");
            }
        }
        // equal indices: no reflecting face, the photon runs sideways past any sensor
        let mut rng = Rng::new(1);
        let hit = sensor_hit(&window(N_C), [0.0; 2], at_cos(0.0), N_CR, N_C, &mut rng);
        assert!(matches!(hit, SensorHit::Missed));
    }

    /// The bound does not bias ordinary photons: the share entering the window is the full
    /// geometric series (1 - R1) / (1 - R1 R2), even one degree from grazing.
    #[test]
    fn bounded_reflections_sum_to_the_geometric_series() {
        let fresnel = |n2: f64, c: f64| {
            let ct = (1.0 - (N_C / n2).powi(2) * (1.0 - c * c)).sqrt();
            let rs = ((N_C * c - n2 * ct) / (N_C * c + n2 * ct)).powi(2);
            let rp = ((n2 * c - N_C * ct) / (n2 * c + N_C * ct)).powi(2);
            0.5 * (rs + rp)
        };
        let n = 100_000;
        let mut rng = Rng::new(7);
        for deg in [30.0_f64, 80.0, 89.0] {
            let c = deg.to_radians().cos();
            let (r1, r2) = (fresnel(1.5, c), fresnel(N_CR, c));
            let want = (1.0 - r1) / (1.0 - r1 * r2);
            let mut active = 0;
            for _ in 0..n {
                match sensor_hit(&window(1.5), [0.0; 2], at_cos(c), N_CR, N_C, &mut rng) {
                    SensorHit::Active(_) => active += 1,
                    SensorHit::BackToCrystal => {}
                    _ => panic!("{deg} degrees: neither transmitted nor returned"),
                }
            }
            let got = active as f64 / n as f64;
            let sd = (want * (1.0 - want) / n as f64).sqrt();
            assert!((got - want).abs() < 4.0 * sd, "{deg}: {got} vs {want}");
        }
    }
}

#[cfg(test)]
mod davis_window_tests {
    use super::*;
    use crate::medium::{common_media, Medium, MediumType};
    use crate::surface::{ContactWrap, TeflonWrap};

    fn lyso_bar_req(photons: u64, seed: u64) -> SimRequest {
        let lyso = common_media::lyso();
        let mut req = SimRequest::new(lyso, SurfaceFinish::Polished, photons, seed);
        req.half_sizes = [1.0, 1.0, 1.5];
        req.pde = 1.0;
        req.max_tracks = 0;
        req.time_bins = 200;
        req
    }

    /// The RealSurface 2.2 tables are not in the repository (Geant4 data licence, 126 MB). Tests that
    /// need the real tables run only where they are installed, like the ones in `tests.rs`.
    fn davis_data_installed(test: &str) -> bool {
        let found = crate::realsurface::resolve_realsurface_dir(None).is_some();
        if !found {
            eprintln!("{test}: RealSurface 2.2 not installed, DAVIS part not measured");
        }
        found
    }

    #[test]
    fn davis_builder_conserves_photons_and_is_deterministic() -> Result<(), String> {
        assert!(lyso_bar_req(100, 1)
            .with_davis_surface("NoSuchDavisSurface", None)
            .is_err());
        let req_a = lyso_bar_req(2_000, 2026).with_davis_surface("PolishedTeflon", None)?;
        let req_b = lyso_bar_req(2_000, 2026).with_davis_polished_teflon();
        assert_eq!(req_a.finish, req_b.finish);
        if !davis_data_installed("davis_builder") {
            return Ok(());
        }

        let opts = SimOptions {
            coupling_index: Some(1.582),
            teflon: None,
            scatter_length_mm: Some(700.0),
        };
        let a = simulate_extended(&req_a, &opts, &SimExtras::default())?;
        let b = simulate_extended(&req_b, &opts, &SimExtras::default())?;

        let total = a.sim.detected + a.sim.absorbed + a.sim.escaped + a.sim.lost;
        assert_eq!(total, a.sim.emitted);
        assert_eq!(
            a.sim.lost,
            a.sim.pde_missed + a.sim.step_limit_lost + a.edge_lost
        );
        assert!(a.sim.warnings.is_empty(), "{:?}", a.sim.warnings);
        assert_eq!(a.sim.detected, b.sim.detected);
        assert_eq!(a.sim.absorbed, b.sim.absorbed);
        assert_eq!(a.sim.escaped, b.sim.escaped);
        assert_eq!(a.sim.lost, b.sim.lost);
        assert_eq!(a.sim.lce.to_bits(), b.sim.lce.to_bits());
        assert_eq!(a.sim.transit_hist, b.sim.transit_hist);
        Ok(())
    }

    #[test]
    fn davis_missing_data_dir_returns_explicit_error() -> Result<(), String> {
        let missing = Some("__missing_realsurface_dir_tm18__");
        let req = lyso_bar_req(256, 7).with_davis_surface("PolishedTeflon", missing)?;
        let Err(err_checked) = simulate_checked(&req) else {
            return Err("expected Err for missing DAVIS data".to_string());
        };
        assert!(err_checked.contains("RealSurface"), "{err_checked}");

        let res_ext = simulate_extended(&req, &SimOptions::default(), &SimExtras::default());
        let Err(err_ext) = res_ext else {
            return Err("expected Err for missing DAVIS data".to_string());
        };
        assert!(err_ext.contains("RealSurface"), "{err_ext}");
        Ok(())
    }

    #[test]
    fn davis_non_lso_lyso_crystal_emits_scope_warning() -> Result<(), String> {
        if !davis_data_installed("davis_scope_warning") {
            return Ok(());
        }
        let lgso = Medium::new("LGSO:Ce", MediumType::Scintillator, 1.82)
            .with_absorption_length(300_000.0)
            .with_scintillation_yield(28_000.0)
            .with_decay_time(37.2);
        for crystal in [common_media::bgo(), common_media::nai_tl(), lgso] {
            let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, 500, 13)
                .with_davis_polished_teflon();
            req.half_sizes = [1.0, 1.0, 1.5];
            req.pde = 1.0;
            req.max_tracks = 0;
            let res = simulate_extended(&req, &SimOptions::default(), &SimExtras::default())?;
            let s = &res.sim;
            assert_eq!(s.detected + s.absorbed + s.escaped + s.lost, s.emitted);
            assert!(
                s.warnings.iter().any(|w| w.contains("LSO/LYSO")),
                "expected LSO/LYSO scope warning, got {:?}",
                s.warnings
            );
        }
        Ok(())
    }

    #[test]
    fn sensor_window_zero_thickness_identity_and_conservation() -> Result<(), String> {
        // The window does not depend on the wrap, so it is always checked on the analytic surface.
        check_sensor_window(&lyso_bar_req(2_000, 77))?;
        let davis = lyso_bar_req(2_000, 77).with_davis_polished_teflon();
        if davis_data_installed("sensor_window") {
            check_sensor_window(&davis)?;
        }

        // The clash is refused before any table is read, so it needs no data set.
        let opts = SimOptions {
            coupling_index: Some(1.582),
            teflon: Some(TeflonWrap {
                reflectivity: 0.95,
                air_gap: true,
                sigma_alpha_rad: 0.0,
            }),
            scatter_length_mm: Some(700.0),
        };
        let clash =
            |r: Result<ExtendedResult, String>| r.err().is_some_and(|e| e.contains("excludes"));
        assert!(clash(simulate_extended(
            &davis,
            &opts,
            &SimExtras::default()
        )));
        let extras = SimExtras {
            contact_wrap: Some(ContactWrap {
                reflectivity: 0.98,
                refractive_index: 1.37,
                sigma_alpha_rad: 0.01,
            }),
            sensor: None,
        };
        let opts = SimOptions {
            teflon: None,
            ..opts
        };
        assert!(clash(simulate_extended(&davis, &opts, &extras)));

        for (half, thick, n) in [
            ([0.0, 1.0], 0.2, 1.5),
            ([-1.0, 1.0], 0.2, 1.5),
            ([f64::NAN, 1.0], 0.2, 1.5),
            ([1.0, 1.0], -0.1, 1.5),
            ([1.0, 1.0], f64::NAN, 1.5),
            ([1.0, 1.0], 0.2, 0.9),
            ([1.0, 1.0], 0.2, f64::NAN),
        ] {
            assert!(SensorWindow::new(half, thick, n).is_err());
        }
        Ok(())
    }

    fn check_sensor_window(req: &SimRequest) -> Result<(), String> {
        let opts = SimOptions {
            coupling_index: Some(1.582),
            teflon: None,
            scatter_length_mm: Some(700.0),
        };
        let base = simulate_extended(req, &opts, &SimExtras::default())?;
        let zero_win = SensorWindow::new([1.5, 1.5], 0.0, 1.52)?;
        let extras_zero = SimExtras::default().with_sensor_window(zero_win);
        let with_zero = simulate_extended(req, &opts, &extras_zero)?;

        assert_eq!(with_zero.edge_lost, 0);
        assert_eq!(base.sim.detected, with_zero.sim.detected);
        assert_eq!(base.sim.absorbed, with_zero.sim.absorbed);
        assert_eq!(base.sim.escaped, with_zero.sim.escaped);
        assert_eq!(base.sim.lost, with_zero.sim.lost);
        assert_eq!(base.sim.lce.to_bits(), with_zero.sim.lce.to_bits());
        assert_eq!(base.sim.transit_hist, with_zero.sim.transit_hist);
        assert_eq!(base.sim.arrival_hist, with_zero.sim.arrival_hist);

        let thick_win = SensorWindow::new([1.0, 1.0], 0.20, 1.41)?;
        let extras_thick = SimExtras::default().with_sensor_window(thick_win);
        let with_thick = simulate_extended(req, &opts, &extras_thick)?;
        let s = &with_thick.sim;
        assert_eq!(s.detected + s.absorbed + s.escaped + s.lost, s.emitted);
        assert_eq!(
            s.lost,
            s.pde_missed + s.step_limit_lost + with_thick.edge_lost
        );
        assert!(with_thick.edge_lost > 0);
        assert!(s.lce < base.sim.lce);
        Ok(())
    }
}
