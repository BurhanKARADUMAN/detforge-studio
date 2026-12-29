//! Photon state and surface interaction tracking
use crate::surface::SurfaceInteraction;
use df_core::Rng;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Analytic angular reflectivity / transmission lookup table loaded from a CSV file
/// (`theta_deg,reflectivity[,transmit_prob[,lambertian_fraction[,microfacet_sigma_rad]]]`).
#[derive(Debug, Clone)]
pub struct AngularLut {
    /// Sorted incidence angles in degrees `[0, 90]`.
    pub theta_deg: Vec<f64>,
    /// Total reflection probability in `[0, 1]`.
    pub reflectivity: Vec<f64>,
    /// Transmission probability in `[0, 1]` (remaining probability is absorbed).
    pub transmit_prob: Vec<f64>,
    /// Fraction of reflections routed to Lambertian diffuse scattering `[0, 1]`
    /// (remainder uses microfacet reflection with `microfacet_sigma_rad`).
    pub lambertian_fraction: Vec<f64>,
    /// Microfacet Gaussian slope width [rad] for the non-Lambertian reflection lobe.
    pub microfacet_sigma_rad: Vec<f64>,
}

impl AngularLut {
    /// Parse a CSV angular LUT
    /// (`theta_deg,reflectivity[,transmit_prob[,lambertian_fraction[,microfacet_sigma_rad]]]`).
    /// Lines starting with `#`, `%`, or non-numeric headers are ignored.
    pub fn from_csv(text: &str) -> Result<Self, String> {
        let mut rows: Vec<(f64, f64, f64, f64, f64)> = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('%') {
                continue;
            }
            let parts: Vec<&str> = trimmed
                .split([',', ';', '\t', ' '])
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() < 2 {
                continue;
            }
            let Ok(deg) = parts[0].parse::<f64>() else {
                continue;
            };
            let Ok(refl) = parts[1].parse::<f64>() else {
                continue;
            };
            if !deg.is_finite() || !refl.is_finite() {
                continue;
            }
            let r = refl.clamp(0.0, 1.0);
            let t = parts
                .get(2)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, 1.0 - r))
                .unwrap_or(1.0 - r);
            let lamb = parts
                .get(3)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let sigma = parts
                .get(4)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v.min(std::f64::consts::FRAC_PI_2))
                .unwrap_or(0.08);
            rows.push((deg.clamp(0.0, 90.0), r, t, lamb, sigma));
        }
        if rows.len() < 2 {
            return Err("angular LUT CSV must contain at least 2 valid rows".to_string());
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(Self {
            theta_deg: rows.iter().map(|r| r.0).collect(),
            reflectivity: rows.iter().map(|r| r.1).collect(),
            transmit_prob: rows.iter().map(|r| r.2).collect(),
            lambertian_fraction: rows.iter().map(|r| r.3).collect(),
            microfacet_sigma_rad: rows.iter().map(|r| r.4).collect(),
        })
    }

    /// Linearly interpolate `(reflectivity, transmit_prob)` at `theta_deg`.
    pub fn sample(&self, deg: f64) -> (f64, f64) {
        let (r, t, _, _) = self.sample_full(deg);
        (r, t)
    }

    /// Linearly interpolate `(reflectivity, transmit_prob, lambertian_fraction, microfacet_sigma_rad)`.
    pub fn sample_full(&self, deg: f64) -> (f64, f64, f64, f64) {
        let x = deg.clamp(0.0, 90.0);
        if x <= self.theta_deg[0] {
            return (
                self.reflectivity[0],
                self.transmit_prob[0],
                self.lambertian_fraction[0],
                self.microfacet_sigma_rad[0],
            );
        }
        let last = self.theta_deg.len() - 1;
        if x >= self.theta_deg[last] {
            return (
                self.reflectivity[last],
                self.transmit_prob[last],
                self.lambertian_fraction[last],
                self.microfacet_sigma_rad[last],
            );
        }
        let hi = self.theta_deg.partition_point(|&v| v < x).max(1);
        let lo = hi - 1;
        let span = (self.theta_deg[hi] - self.theta_deg[lo]).max(1e-12);
        let f = ((x - self.theta_deg[lo]) / span).clamp(0.0, 1.0);
        let r = (self.reflectivity[lo] + f * (self.reflectivity[hi] - self.reflectivity[lo]))
            .clamp(0.0, 1.0);
        let t = (self.transmit_prob[lo] + f * (self.transmit_prob[hi] - self.transmit_prob[lo]))
            .clamp(0.0, 1.0 - r);
        let lamb = (self.lambertian_fraction[lo]
            + f * (self.lambertian_fraction[hi] - self.lambertian_fraction[lo]))
            .clamp(0.0, 1.0);
        let sig = (self.microfacet_sigma_rad[lo]
            + f * (self.microfacet_sigma_rad[hi] - self.microfacet_sigma_rad[lo]))
            .clamp(0.0, std::f64::consts::FRAC_PI_2);
        (r, t, lamb, sig)
    }
}

const BUILTIN_ANALYTIC_POLISHED_ESR: &str =
    include_str!("../../../library/optics/analytic_polished_esr.csv");
const BUILTIN_ANALYTIC_ROUGH_TEFLON: &str =
    include_str!("../../../library/optics/analytic_rough_teflon.csv");

fn load_cached_lut(path: &str) -> Option<AngularLut> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("builtin") {
        return None;
    }
    static CACHE: OnceLock<Mutex<HashMap<String, Option<AngularLut>>>> = OnceLock::new();
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = map.lock() {
        if let Some(hit) = guard.get(trimmed) {
            return hit.clone();
        }
    }
    let parsed = match trimmed.to_ascii_lowercase().as_str() {
        "analytic_polished_esr" | "polished_esr" | "davis_polished_esr" => {
            AngularLut::from_csv(BUILTIN_ANALYTIC_POLISHED_ESR).ok()
        }
        "analytic_rough_teflon" | "rough_teflon" | "davis_rough_teflon" => {
            AngularLut::from_csv(BUILTIN_ANALYTIC_ROUGH_TEFLON).ok()
        }
        _ => std::fs::read_to_string(trimmed)
            .ok()
            .and_then(|txt| AngularLut::from_csv(&txt).ok()),
    };
    if let Ok(mut guard) = map.lock() {
        guard.insert(trimmed.to_string(), parsed.clone());
    }
    parsed
}

/// Build an exact orthonormal right-handed frame `(t1, t2, u)` around `axis`.
/// Uses the world axis least aligned with `u` so `cross(u, helper)` never collapses.
fn orthonormal_frame(axis: [f64; 3]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let mag = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let u = if mag > f64::EPSILON {
        [axis[0] / mag, axis[1] / mag, axis[2] / mag]
    } else {
        [0.0, 0.0, 1.0]
    };
    let helper = if u[2].abs() <= u[0].abs() && u[2].abs() <= u[1].abs() {
        [0.0, 0.0, 1.0]
    } else if u[0].abs() <= u[1].abs() {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let c = [
        u[1] * helper[2] - u[2] * helper[1],
        u[2] * helper[0] - u[0] * helper[2],
        u[0] * helper[1] - u[1] * helper[0],
    ];
    let cm = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
    let t1 = [c[0] / cm, c[1] / cm, c[2] / cm];
    let t2 = [
        u[1] * t1[2] - u[2] * t1[1],
        u[2] * t1[0] - u[0] * t1[2],
        u[0] * t1[1] - u[1] * t1[0],
    ];
    (t1, t2, u)
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize3(v: [f64; 3]) -> Option<[f64; 3]> {
    let m = dot3(v, v).sqrt();
    if m.is_finite() && m > f64::EPSILON {
        Some([v[0] / m, v[1] / m, v[2] / m])
    } else {
        None
    }
}

/// Unpolarized Fresnel reflectance `R` at interface `n1 -> n2` for incidence cosine `cos_i >= 0`.
/// Returns `None` on total internal reflection (`sin^2(theta_t) > 1`).
fn fresnel_unpolarized(n1: f64, n2: f64, cos_i: f64) -> Option<(f64, f64)> {
    let sin_i_sq = (1.0 - cos_i * cos_i).max(0.0);
    let sin_t_sq = (n1 / n2).powi(2) * sin_i_sq;
    if sin_t_sq > 1.0 {
        return None;
    }
    let cos_t = (1.0 - sin_t_sq).sqrt();
    let r_s = ((n1 * cos_i - n2 * cos_t) / (n1 * cos_i + n2 * cos_t)).powi(2);
    let r_p = ((n2 * cos_i - n1 * cos_t) / (n2 * cos_i + n1 * cos_t)).powi(2);
    Some(((0.5 * (r_s + r_p)).clamp(0.0, 1.0), cos_t))
}

/// Photon status after propagation
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PhotonStatus {
    /// Photon still propagating
    Active,
    /// Photon absorbed in medium
    Absorbed,
    /// Photon escaped the geometry
    Escaped,
    /// Photon detected (hit SiPM)
    Detected,
    /// Photon terminated (max steps reached)
    Terminated,
}

/// Vacuum transit time per mm of path, in ps: c = 0.299792458 mm/ps, so
/// 1 mm takes 1/0.299792458 ps = 3.3356409519815204 ps.
pub const PS_PER_MM_VACUUM: f64 = 3.3356409519815204;

/// Single optical photon state
#[derive(Debug, Clone)]
pub struct Photon {
    /// Position in mm
    pub position: [f64; 3],
    /// Direction (unit vector)
    pub direction: [f64; 3],
    /// Wavelength in nm
    pub wavelength_nm: f64,
    /// Time in ps
    pub time_ps: f64,
    /// Initial production time in ps
    pub production_time_ps: f64,
    /// Transit time in ps
    pub transit_time_ps: f64,
    /// Number of reflections
    pub n_reflections: u32,
    /// Path length in mm
    pub path_length_mm: f64,
    /// Current status
    pub status: PhotonStatus,
}

impl Photon {
    pub fn new(position: [f64; 3], direction: [f64; 3], wavelength_nm: f64, time_ps: f64) -> Self {
        let production_time_ps = time_ps;
        Self {
            position,
            direction,
            wavelength_nm,
            time_ps,
            production_time_ps,
            transit_time_ps: 0.0,
            n_reflections: 0,
            path_length_mm: 0.0,
            status: PhotonStatus::Active,
        }
    }

    /// Propagate photon by distance in mm
    pub fn propagate(&mut self, distance_mm: f64) {
        for i in 0..3 {
            self.position[i] += self.direction[i] * distance_mm;
        }
        self.path_length_mm += distance_mm;
        // Vacuum transit: c = 0.299792458 mm/ps, so 1 mm of travel takes
        // PS_PER_MM_VACUUM ps. (The previous 1000 ps/mm placeholder was ~300x
        // slower than light and inflated every arrival time.)
        self.time_ps += distance_mm * PS_PER_MM_VACUUM;
        self.transit_time_ps = self.time_ps - self.production_time_ps;
    }

    /// Check if photon should be terminated due to absorption
    pub fn check_absorption(&mut self, absorption_length_mm: f64, rng: &mut Rng) -> bool {
        if absorption_length_mm <= 0.0 {
            return false;
        }
        // Exponential absorption probability
        let p_absorb = 1.0 - (-self.path_length_mm / absorption_length_mm).exp();
        rng.next_f64() < p_absorb
    }

    /// Apply surface interaction
    pub fn apply_surface_interaction(&mut self, interaction: SurfaceInteraction, _rng: &mut Rng) {
        match interaction {
            SurfaceInteraction::Reflect {
                reflected_direction,
            } => {
                self.direction = reflected_direction;
                self.n_reflections += 1;
            }
            SurfaceInteraction::Refract {
                transmitted_direction,
            } => {
                self.direction = transmitted_direction;
            }
            SurfaceInteraction::TIR => {
                // Direction unchanged, just a reflection
                self.n_reflections += 1;
            }
            SurfaceInteraction::Absorb => {
                self.status = PhotonStatus::Absorbed;
            }
        }
    }
}

/// Surface interaction calculator
pub struct SurfaceInteractionCalculator;

impl SurfaceInteractionCalculator {
    /// Calculate surface interaction with an optional pre-loaded Geant4 RealSurface 2.2 DAVIS LUT
    /// so parallel photon tracking loops avoid per-bounce mutex locking and filesystem lookups.
    #[allow(clippy::too_many_arguments)]
    pub fn calculate_interaction_with_davis(
        &self,
        incident_dir: [f64; 3],
        normal: [f64; 3],
        n1: f64,
        n2: f64,
        surface_finish: &crate::surface::SurfaceFinish,
        preloaded_davis: Option<&crate::realsurface::RealSurfaceDavisLut>,
        rng: &mut Rng,
    ) -> (SurfaceInteraction, [f64; 3]) {
        if let crate::surface::SurfaceFinish::RealSurfaceDavis { .. } = surface_finish {
            let (Some(inc), Some(n_raw)) = (normalize3(incident_dir), normalize3(normal)) else {
                return (SurfaceInteraction::Absorb, incident_dir);
            };
            let n = if dot3(inc, n_raw) > 0.0 {
                [-n_raw[0], -n_raw[1], -n_raw[2]]
            } else {
                n_raw
            };
            return if let Some(lut) = preloaded_davis {
                lut.sample_interaction(inc, n, rng)
            } else {
                (SurfaceInteraction::Absorb, inc)
            };
        }
        self.calculate_interaction(incident_dir, normal, n1, n2, surface_finish, rng)
    }

    /// Calculate surface interaction using Fresnel equations.
    ///
    /// Parameter order: `incident_dir` and `normal` are Cartesian direction vectors
    /// `[x, y, z]` in the same coordinate frame; `n1` is the refractive index of the
    /// medium the ray arrives from, `n2` the index of the medium it crosses into.
    /// Returns the interaction result and the new (unit) direction.
    ///
    /// Degenerate (zero-length or non-finite) `incident_dir`/`normal` are rejected by
    /// the guard below instead of producing NaN/inf.
    pub fn calculate_interaction(
        &self,
        incident_dir: [f64; 3],
        normal: [f64; 3],
        n1: f64,
        n2: f64,
        surface_finish: &crate::surface::SurfaceFinish,
        rng: &mut Rng,
    ) -> (SurfaceInteraction, [f64; 3]) {
        // Degenerate-input guard: the Fresnel denominators and the refraction/reflection
        // normalizations divide by the magnitudes of `incident_dir` and `normal`, so a
        // zero-length (or non-finite) incident direction or surface normal would yield
        // NaN/inf. Such input is physically undefined; treat it as fully absorbed rather
        // than propagating NaN. Valid unit vectors are unaffected.
        let (Some(inc), Some(n_raw)) = (normalize3(incident_dir), normalize3(normal)) else {
            return (SurfaceInteraction::Absorb, incident_dir);
        };

        // Orient the macro-normal against the incident ray so that dot(inc, n) <= 0;
        // the physical incidence cosine is then cos_theta_i = -dot >= 0.
        let raw_dot = dot3(inc, n_raw);
        let n = if raw_dot > 0.0 {
            [-n_raw[0], -n_raw[1], -n_raw[2]]
        } else {
            n_raw
        };
        let cos_theta_i = (-dot3(inc, n)).clamp(0.0, 1.0);

        match surface_finish {
            crate::surface::SurfaceFinish::Polished => {
                // Specular surface: exact Fresnel equations for actual n1 -> n2
                let Some((r_fresnel, cos_theta_t)) = fresnel_unpolarized(n1, n2, cos_theta_i)
                else {
                    let r = self.reflect_specular(inc, n);
                    return (SurfaceInteraction::TIR, r);
                };

                if rng.next_f64() < r_fresnel {
                    let r = self.reflect_specular(inc, n);
                    (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    )
                } else {
                    let t = self.refract(inc, n, n1, n2, cos_theta_t);
                    (
                        SurfaceInteraction::Refract {
                            transmitted_direction: t,
                        },
                        t,
                    )
                }
            }
            crate::surface::SurfaceFinish::Ground { sigma_alpha_rad } => {
                // UNIFIED microfacet model: sample a Gaussian-tilted microfacet normal
                // and apply exact Fresnel reflection / TIR / refraction against that facet.
                let n_facet = self.sample_microfacet_normal(inc, n, *sigma_alpha_rad, rng);
                let cos_f = (-dot3(inc, n_facet)).clamp(0.0, 1.0);
                let Some((r_fresnel, cos_theta_t)) = fresnel_unpolarized(n1, n2, cos_f) else {
                    let r = self.reflect_inward(inc, n_facet, n);
                    return (SurfaceInteraction::TIR, r);
                };
                if rng.next_f64() < r_fresnel {
                    let r = self.reflect_inward(inc, n_facet, n);
                    (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    )
                } else {
                    let t = self.refract(inc, n_facet, n1, n2, cos_theta_t);
                    (
                        SurfaceInteraction::Refract {
                            transmitted_direction: t,
                        },
                        t,
                    )
                }
            }
            crate::surface::SurfaceFinish::Lambertian => {
                // Ideal Lambertian (PTFE/Teflon diffuse reflection)
                let r = self.reflect_lambertian(n, rng);
                (
                    SurfaceInteraction::Reflect {
                        reflected_direction: r,
                    },
                    r,
                )
            }
            crate::surface::SurfaceFinish::ESR { reflectivity } => {
                if rng.next_f64() < *reflectivity {
                    let r = self.reflect_specular(inc, n);
                    (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    )
                } else {
                    (SurfaceInteraction::Absorb, inc)
                }
            }
            crate::surface::SurfaceFinish::RealSurfaceDavis { surface, data_dir } => {
                // Authentic Geant4 RealSurface 2.2 DAVIS LUT (both R(theta) and angular direction).
                // Callers should use `simulate_checked` so missing datasets return an explicit error
                // instead of reaching here; if invoked directly without data, absorb with no silent
                // fallback to analytic tables.
                let dir_path = data_dir.as_deref().map(std::path::Path::new);
                if let Ok(lut) = crate::realsurface::RealSurfaceDavisLut::load(surface, dir_path) {
                    lut.sample_interaction(inc, n, rng)
                } else {
                    (SurfaceInteraction::Absorb, inc)
                }
            }
            crate::surface::SurfaceFinish::AnalyticLut { profile: lut_path }
            | crate::surface::SurfaceFinish::LutDavis { lut_path } => {
                // Analytic angular CSV LUT (Fresnel/PTFE approximation — NOT a measured DAVIS LUT).
                if let Some(lut) = load_cached_lut(lut_path) {
                    let theta_deg = cos_theta_i.acos().to_degrees();
                    let (r_prob, t_prob, lamb_frac, sigma_rad) = lut.sample_full(theta_deg);
                    let u = rng.next_f64();
                    if u < r_prob {
                        let r = if lamb_frac > 0.0 && rng.next_f64() < lamb_frac {
                            self.reflect_lambertian(n, rng)
                        } else {
                            let n_facet = self.sample_microfacet_normal(inc, n, sigma_rad, rng);
                            self.reflect_inward(inc, n_facet, n)
                        };
                        return (
                            SurfaceInteraction::Reflect {
                                reflected_direction: r,
                            },
                            r,
                        );
                    } else if u < r_prob + t_prob {
                        if let Some((_, cos_t)) = fresnel_unpolarized(n1, n2, cos_theta_i) {
                            let t = self.refract(inc, n, n1, n2, cos_t);
                            return (
                                SurfaceInteraction::Refract {
                                    transmitted_direction: t,
                                },
                                t,
                            );
                        }
                        let r = self.reflect_specular(inc, n);
                        return (SurfaceInteraction::TIR, r);
                    } else {
                        return (SurfaceInteraction::Absorb, inc);
                    }
                }
                // Built-in default: micro-rough crystal (sigma = 0.15 rad) coupled via air gap
                // to a 95% diffuse Lambertian PTFE back-reflector.
                let n_facet = self.sample_microfacet_normal(inc, n, 0.15, rng);
                let cos_f = (-dot3(inc, n_facet)).clamp(0.0, 1.0);
                let Some((r_fresnel, _)) = fresnel_unpolarized(n1, n2, cos_f) else {
                    let r = self.reflect_inward(inc, n_facet, n);
                    return (SurfaceInteraction::TIR, r);
                };
                if rng.next_f64() < r_fresnel {
                    let r = self.reflect_inward(inc, n_facet, n);
                    (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    )
                } else if rng.next_f64() < 0.95 {
                    let r = self.reflect_lambertian(n, rng);
                    (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    )
                } else {
                    (SurfaceInteraction::Absorb, inc)
                }
            }
        }
    }

    /// Rayleigh-type scattering direction (unpolarised dipole phase function `1 + cos^2 theta`)
    /// about the incoming direction `dir`.
    pub fn scatter_rayleigh(&self, dir: [f64; 3], rng: &mut Rng) -> [f64; 3] {
        let mut c = 0.0;
        for _ in 0..64 {
            c = 2.0 * rng.next_f64() - 1.0;
            if rng.next_f64() < 0.5 * (1.0 + c * c) {
                break;
            }
        }
        let s = (1.0 - c * c).max(0.0).sqrt();
        let phi = std::f64::consts::TAU * rng.next_f64();
        let (sp, cp) = phi.sin_cos();
        let (t1, t2, u) = orthonormal_frame(dir);
        let r = [
            s * (cp * t1[0] + sp * t2[0]) + c * u[0],
            s * (cp * t1[1] + sp * t2[1]) + c * u[1],
            s * (cp * t1[2] + sp * t2[2]) + c * u[2],
        ];
        normalize3(r).unwrap_or(dir)
    }

    /// TM.7 explicit Teflon wrap wall (see [`crate::surface::TeflonWrap`]). `normal` is the face
    /// normal (either orientation); the photon is inside the crystal of index `n_cr`.
    pub fn calculate_teflon_wrap(
        &self,
        incident_dir: [f64; 3],
        normal: [f64; 3],
        n_cr: f64,
        wrap: &crate::surface::TeflonWrap,
        rng: &mut Rng,
    ) -> (SurfaceInteraction, [f64; 3]) {
        let (Some(inc), Some(n_raw)) = (normalize3(incident_dir), normalize3(normal)) else {
            return (SurfaceInteraction::Absorb, incident_dir);
        };
        // invalid reflectivity (NaN, inf, outside [0,1]) is never treated as a perfect mirror
        if !wrap.reflectivity.is_finite() || !(0.0..=1.0).contains(&wrap.reflectivity) {
            return (SurfaceInteraction::Absorb, inc);
        }
        // inward normal: dot(inc, n) <= 0
        let n = if dot3(inc, n_raw) > 0.0 {
            [-n_raw[0], -n_raw[1], -n_raw[2]]
        } else {
            n_raw
        };
        let refl = |r: [f64; 3]| {
            (
                SurfaceInteraction::Reflect {
                    reflected_direction: r,
                },
                r,
            )
        };
        if !wrap.air_gap {
            if rng.next_f64() >= wrap.reflectivity {
                return (SurfaceInteraction::Absorb, inc);
            }
            return refl(self.reflect_lambertian(n, rng));
        }
        self.wrap_behind_interface(
            inc,
            n,
            n_cr,
            1.0,
            wrap.reflectivity,
            wrap.sigma_alpha_rad,
            rng,
        )
    }

    /// TM.12 wrap in optical contact with its own refractive index (see
    /// [`crate::surface::ContactWrap`]): no air gap, the diffuser sits in a medium of index
    /// `wrap.refractive_index` directly behind the crystal surface.
    pub fn calculate_contact_wrap(
        &self,
        incident_dir: [f64; 3],
        normal: [f64; 3],
        n_cr: f64,
        wrap: &crate::surface::ContactWrap,
        rng: &mut Rng,
    ) -> (SurfaceInteraction, [f64; 3]) {
        let (Some(inc), Some(n_raw)) = (normalize3(incident_dir), normalize3(normal)) else {
            return (SurfaceInteraction::Absorb, incident_dir);
        };
        let n = if dot3(inc, n_raw) > 0.0 {
            [-n_raw[0], -n_raw[1], -n_raw[2]]
        } else {
            n_raw
        };
        self.wrap_behind_interface(
            inc,
            n,
            n_cr,
            wrap.refractive_index,
            wrap.reflectivity,
            wrap.sigma_alpha_rad,
            rng,
        )
    }

    /// Diffuse reflector of reflectivity `refl_w` behind a (rough) interface from the crystal to
    /// a zero-thickness layer of index `n_w` (1.0 = air gap). `inc` is a unit vector, `n` the
    /// inward unit normal.
    #[allow(clippy::too_many_arguments)]
    fn wrap_behind_interface(
        &self,
        inc: [f64; 3],
        n: [f64; 3],
        n_cr: f64,
        n_w: f64,
        refl_w: f64,
        sigma_rad: f64,
        rng: &mut Rng,
    ) -> (SurfaceInteraction, [f64; 3]) {
        let refl = |r: [f64; 3]| {
            (
                SurfaceInteraction::Reflect {
                    reflected_direction: r,
                },
                r,
            )
        };
        // crystal -> wrap layer at the (rough) interface
        let n_facet = self.sample_microfacet_normal(inc, n, sigma_rad, rng);
        let cos_f = (-dot3(inc, n_facet)).clamp(0.0, 1.0);
        let Some((r_f, _)) = fresnel_unpolarized(n_cr, n_w, cos_f) else {
            return (
                SurfaceInteraction::TIR,
                self.reflect_inward(inc, n_facet, n),
            );
        };
        if rng.next_f64() < r_f {
            return refl(self.reflect_inward(inc, n_facet, n));
        }
        // transmitted into the layer: diffuse Teflon reflection until the photon re-enters or is absorbed
        let out_n = [-n[0], -n[1], -n[2]];
        for _ in 0..10_000 {
            if rng.next_f64() >= refl_w {
                return (SurfaceInteraction::Absorb, inc);
            }
            let d = self.reflect_lambertian(n, rng);
            let nf = self.sample_microfacet_normal(d, out_n, sigma_rad, rng);
            let cos_a = (-dot3(d, nf)).clamp(0.0, 1.0);
            let Some((r_in, cos_t)) = fresnel_unpolarized(n_w, n_cr, cos_a) else {
                continue;
            };
            if rng.next_f64() < r_in {
                continue; // reflected at the crystal surface back onto the Teflon
            }
            let t = self.refract(d, nf, n_w, n_cr, cos_t);
            if dot3(t, n) > 1e-6 {
                return refl(t);
            }
        }
        (SurfaceInteraction::Absorb, inc)
    }

    fn reflect_specular(&self, incident: [f64; 3], normal: [f64; 3]) -> [f64; 3] {
        // R = I - 2(I·N)N (guaranteed unit when I and N are unit)
        let dot = dot3(incident, normal);
        let r = [
            incident[0] - 2.0 * dot * normal[0],
            incident[1] - 2.0 * dot * normal[1],
            incident[2] - 2.0 * dot * normal[2],
        ];
        normalize3(r).unwrap_or(normal)
    }

    /// Reflect across a microfacet normal while guaranteeing the ray stays inside the
    /// macro-hemisphere (`dot(r, macro_normal) > 0`).
    fn reflect_inward(&self, incident: [f64; 3], facet_n: [f64; 3], macro_n: [f64; 3]) -> [f64; 3] {
        let r = self.reflect_specular(incident, facet_n);
        if dot3(r, macro_n) > 1e-6 {
            r
        } else {
            self.reflect_specular(incident, macro_n)
        }
    }

    /// Sample a unit microfacet normal perturbed from `macro_n` by Gaussian polar angle
    /// `|N(0, sigma_rad)|`, oriented into the inward hemisphere with `dot(incident, n_f) < 0`.
    fn sample_microfacet_normal(
        &self,
        incident: [f64; 3],
        macro_n: [f64; 3],
        sigma_rad: f64,
        rng: &mut Rng,
    ) -> [f64; 3] {
        if !sigma_rad.is_finite() || sigma_rad <= 1e-9 {
            return macro_n;
        }
        let (t1, t2, u) = orthonormal_frame(macro_n);
        let max_alpha = std::f64::consts::FRAC_PI_2 - 1e-4;
        for _ in 0..16 {
            let alpha = rng.next_normal(0.0, sigma_rad).abs().min(max_alpha);
            let phi = rng.next_f64() * std::f64::consts::TAU;
            let (sa, ca) = alpha.sin_cos();
            let (sp, cp) = phi.sin_cos();
            let cand = [
                sa * (cp * t1[0] + sp * t2[0]) + ca * u[0],
                sa * (cp * t1[1] + sp * t2[1]) + ca * u[1],
                sa * (cp * t1[2] + sp * t2[2]) + ca * u[2],
            ];
            if let Some(nf) = normalize3(cand) {
                if dot3(nf, macro_n) > 0.0 && dot3(incident, nf) < -1e-9 {
                    return nf;
                }
            }
        }
        macro_n
    }

    fn refract(
        &self,
        incident: [f64; 3],
        normal: [f64; 3],
        n1: f64,
        n2: f64,
        cos_theta_t: f64,
    ) -> [f64; 3] {
        // T = (n1/n2) * I + ((n1/n2) * cos_theta_i - cos_theta_t) * N
        let eta = n1 / n2;
        let cos_theta_i = -dot3(incident, normal);
        let t = [
            eta * incident[0] + (eta * cos_theta_i - cos_theta_t) * normal[0],
            eta * incident[1] + (eta * cos_theta_i - cos_theta_t) * normal[1],
            eta * incident[2] + (eta * cos_theta_i - cos_theta_t) * normal[2],
        ];
        normalize3(t).unwrap_or(incident)
    }

    fn reflect_lambertian(&self, normal: [f64; 3], rng: &mut Rng) -> [f64; 3] {
        let u = rng.next_f64();
        let v = rng.next_f64();
        let theta = (1.0 - u).sqrt().acos(); // cos(theta) = sqrt(u)
        let phi = std::f64::consts::TAU * v;
        let (sin_theta, cos_theta) = theta.sin_cos();
        let (sin_phi, cos_phi) = phi.sin_cos();
        let (t1, t2, n) = orthonormal_frame(normal);
        [
            sin_theta * (cos_phi * t1[0] + sin_phi * t2[0]) + cos_theta * n[0],
            sin_theta * (cos_phi * t1[1] + sin_phi * t2[1]) + cos_theta * n[1],
            sin_theta * (cos_phi * t1[2] + sin_phi * t2[2]) + cos_theta * n[2],
        ]
    }
}
