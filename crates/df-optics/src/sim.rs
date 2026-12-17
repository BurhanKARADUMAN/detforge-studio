//! LOD-1.5 optical simulation driver: a rectangular crystal whose five lateral faces carry a
//! selectable reflective wrap (Polished / Ground / Teflon-Lambertian / ESR / LUT-Davis) and whose
//! +Z face carries a detector (SiPM/PMT) coupled through optical grease (index matched) or an air
//! gap (Fresnel). Photons are born isotropically inside the crystal with a Gaussian wavelength
//! spectrum and exponential decay timing; absorption follows Beer-Lambert (exponential free path).
//!
//! Model limits (LOD-1.5, no Geant4): the wrap finish applies to every non-detector face, the
//! detector face always uses Fresnel optics (grease only changes the outer index), Rayleigh
//! scattering is not applied to individual photon steps, and `SurfaceFinish::LutDavis` falls back
//! to the engine's diffuse approximation (sigma = 0.1 rad) until a Davis LUT ships with the repo.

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
        }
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
    /// Missed the detector (PDE roll) or hit a step limit
    pub lost: u64,
    /// Light collection efficiency: detected / emitted
    pub lce: f64,
    /// Arrival-time histogram of detected photons: (bin center ns, count)
    pub arrival_hist: Vec<(f64, f64)>,
    /// Mean arrival time of detected photons in ns; `None` when nothing was detected
    pub mean_arrival_ns: Option<f64>,
    /// First `max_tracks` photon tracks for the preview
    pub tracks: Vec<Track>,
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
    arrivals_ns: Vec<f64>,
    tracks: Vec<Track>,
}

/// Photons per deterministic parallel block (`Rng::stream(seed, block)`).
const PARALLEL_BLOCK_PHOTONS: u64 = 4_096;

/// Run one LOD-1.5 optical simulation. Deterministic for a given `SimRequest::seed`
/// regardless of thread count (fixed-size blocks with `Rng::stream`).
pub fn simulate(req: &SimRequest) -> SimResult {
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
        return SimResult {
            emitted: req.photons,
            detected: 0,
            absorbed: 0,
            escaped: 0,
            lost: req.photons,
            lce: 0.0,
            arrival_hist,
            mean_arrival_ns: None,
            tracks: Vec::new(),
        };
    }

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

    let run_block = |block_idx: u64| -> BlockOutcome {
        let start = block_idx * PARALLEL_BLOCK_PHOTONS;
        let count = (req.photons - start).min(PARALLEL_BLOCK_PHOTONS);
        let mut rng = Rng::stream(req.seed, block_idx);
        let mut detected = 0u64;
        let mut absorbed = 0u64;
        let mut escaped = 0u64;
        let mut lost = 0u64;
        let mut arrivals_ns: Vec<f64> = Vec::new();
        let mut tracks: Vec<Track> = Vec::new();

        for local_i in 0..count {
            let global_i = start + local_i;
            let pos = [
                (rng.next_f64() - 0.5) * 2.0 * req.half_sizes[0],
                (rng.next_f64() - 0.5) * 2.0 * req.half_sizes[1],
                (rng.next_f64() - 0.5) * 2.0 * req.half_sizes[2],
            ];
            let dir = isotropic_direction(&mut rng);
            // Gaussian emission spectrum around the crystal peak, clamped to the visible band
            let wl = (peak_nm + rng.next_normal(0.0, 0.15 * peak_nm)).clamp(300.0, 700.0);
            let t0_ps = exponential_sample(&mut rng, decay_ns) * 1000.0;
            let mut p = Photon::new(pos, dir, wl, t0_ps);

            let mut status = TrackStatus::Lost; // default: step limit reached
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
                if l_abs_mm > 0.0 {
                    let l_abs = exponential_sample(&mut rng, l_abs_mm);
                    if l_abs < hit.distance_mm {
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
                    let n2 = if req.grease { 1.50_f64.min(n_cr) } else { 1.0 };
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
                            status = if rng.next_f64() < pde {
                                TrackStatus::Detected
                            } else {
                                TrackStatus::Lost
                            };
                            break;
                        }
                        crate::surface::SurfaceInteraction::Absorb => {
                            status = TrackStatus::Absorbed;
                            break;
                        }
                    }
                } else {
                    // Wrap face: the user-selected finish, crystal -> air boundary
                    let (interaction, new_dir) = calc.calculate_interaction(
                        p.direction,
                        hit.normal,
                        n_cr,
                        1.0,
                        &req.finish,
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
                    }
                }
                TrackStatus::Absorbed => absorbed += 1,
                TrackStatus::Escaped => escaped += 1,
                TrackStatus::Lost => lost += 1,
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
            arrivals_ns,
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
    let total_arrivals: usize = blocks.iter().map(|b| b.arrivals_ns.len()).sum();
    let mut arrivals_ns: Vec<f64> = Vec::with_capacity(total_arrivals);
    let mut tracks: Vec<Track> = Vec::with_capacity(req.max_tracks.min(req.photons as usize));
    for b in blocks {
        detected += b.detected;
        absorbed += b.absorbed;
        escaped += b.escaped;
        lost += b.lost;
        arrivals_ns.extend_from_slice(&b.arrivals_ns);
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

    let mean_arrival_ns = if arrivals_ns.is_empty() {
        None
    } else {
        Some(arrivals_ns.iter().sum::<f64>() / arrivals_ns.len() as f64)
    };
    let lce = detected as f64 / req.photons as f64;

    SimResult {
        emitted: req.photons,
        detected,
        absorbed,
        escaped,
        lost,
        lce,
        arrival_hist,
        mean_arrival_ns,
        tracks,
    }
}
