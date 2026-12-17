//! Photon state and surface interaction tracking
use crate::surface::SurfaceInteraction;
use df_core::Rng;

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
        let inc_sq = incident_dir.iter().map(|c| c * c).sum::<f64>();
        let nrm_sq = normal.iter().map(|c| c * c).sum::<f64>();
        if !inc_sq.is_finite()
            || !nrm_sq.is_finite()
            || inc_sq <= f64::EPSILON
            || nrm_sq <= f64::EPSILON
        {
            return (SurfaceInteraction::Absorb, incident_dir);
        }

        let n_incident = if n1 > n2 { n1 } else { n2 };
        let n_transmit = if n1 > n2 { n2 } else { n1 };

        // Orient the normal against the incident ray so that dot(incident, n) <= 0;
        // the physical incidence cosine is then cos_theta_i = -dot >= 0. (The Fresnel
        // amplitudes and the Snell vector formula below require this sign convention;
        // using the raw dot product would feed a negative cosine into R and T.)
        let mut n = normal;
        let dot = incident_dir
            .iter()
            .zip(n.iter())
            .map(|(a, b)| a * b)
            .sum::<f64>();
        if dot > 0.0 {
            n = [-n[0], -n[1], -n[2]];
        }

        let cos_theta_i = dot.abs();
        let sin_theta_i_sq = (1.0 - cos_theta_i * cos_theta_i).max(0.0);

        // Snell's law with the ACTUAL incidence/transmission indices (n1 sin = n2 sin):
        // using max/min here would reverse the bend for air -> denser media.
        let sin_theta_t_sq = (n1 / n2).powi(2) * sin_theta_i_sq;

        match surface_finish {
            crate::surface::SurfaceFinish::Polished => {
                // Specular surface: use Fresnel for reflection coefficient
                if sin_theta_t_sq > 1.0 {
                    // Total internal reflection
                    // Reflect: R = 1
                    let r = self.reflect_specular(incident_dir, n);
                    return (SurfaceInteraction::TIR, r);
                }

                let cos_theta_t = (1.0 - sin_theta_t_sq).sqrt();

                // Fresnel reflection coefficient for unpolarized light
                let r_s = ((n_incident * cos_theta_i - n_transmit * cos_theta_t)
                    / (n_incident * cos_theta_i + n_transmit * cos_theta_t))
                    .powi(2);
                let r_p = ((n_transmit * cos_theta_i - n_incident * cos_theta_t)
                    / (n_transmit * cos_theta_i + n_incident * cos_theta_t))
                    .powi(2);
                let r_fresnel = (r_s + r_p) / 2.0;

                if rng.next_f64() < r_fresnel {
                    let r = self.reflect_specular(incident_dir, n);
                    (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    )
                } else {
                    let t = self.refract(incident_dir, n, n1, n2, cos_theta_t);
                    (
                        SurfaceInteraction::Refract {
                            transmitted_direction: t,
                        },
                        t,
                    )
                }
            }
            crate::surface::SurfaceFinish::Ground { sigma_alpha_rad } => {
                // UNIFIED model: Gaussian distribution of micro-facets
                // Simple approximation: diffuse reflection with angular spread
                let r = self.reflect_diffuse(incident_dir, n, *sigma_alpha_rad, rng);
                (
                    SurfaceInteraction::Reflect {
                        reflected_direction: r,
                    },
                    r,
                )
            }
            crate::surface::SurfaceFinish::Lambertian => {
                // Ideal Lambertian: cosine distribution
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
                    let r = self.reflect_specular(incident_dir, n);
                    (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    )
                } else {
                    // Transmits with some absorption
                    (SurfaceInteraction::Absorb, incident_dir)
                }
            }
            crate::surface::SurfaceFinish::LutDavis { .. } => {
                // LUT-based: read from Davis LUT file
                // For now, fallback to polished with some diffusion
                let r = self.reflect_diffuse(incident_dir, n, 0.1, rng);
                (
                    SurfaceInteraction::Reflect {
                        reflected_direction: r,
                    },
                    r,
                )
            }
        }
    }

    fn reflect_specular(&self, incident: [f64; 3], normal: [f64; 3]) -> [f64; 3] {
        // R = I - 2(I·N)N
        let dot = incident
            .iter()
            .zip(normal.iter())
            .map(|(a, b)| a * b)
            .sum::<f64>();
        [
            incident[0] - 2.0 * dot * normal[0],
            incident[1] - 2.0 * dot * normal[1],
            incident[2] - 2.0 * dot * normal[2],
        ]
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
        // Convention (see calculate_interaction): the normal is oriented against the
        // incident ray, so the physical cosine is -dot(incident, normal).
        let eta = n1 / n2;
        let cos_theta_i = -incident
            .iter()
            .zip(normal.iter())
            .map(|(a, b)| a * b)
            .sum::<f64>();
        let t = [
            eta * incident[0] + (eta * cos_theta_i - cos_theta_t) * normal[0],
            eta * incident[1] + (eta * cos_theta_i - cos_theta_t) * normal[1],
            eta * incident[2] + (eta * cos_theta_i - cos_theta_t) * normal[2],
        ];
        // Normalize
        let mag = (t[0].powi(2) + t[1].powi(2) + t[2].powi(2)).sqrt();
        [t[0] / mag, t[1] / mag, t[2] / mag]
    }

    fn reflect_diffuse(
        &self,
        incident: [f64; 3],
        normal: [f64; 3],
        sigma_rad: f64,
        rng: &mut Rng,
    ) -> [f64; 3] {
        // Apply Gaussian angular spread to specular reflection
        let r_spec = self.reflect_specular(incident, normal);
        let theta = rng.next_normal(0.0, sigma_rad);
        let phi = rng.next_f64() * std::f64::consts::TAU;

        // Rotate around an axis perpendicular to r_spec
        let (axis_x, axis_y, axis_z) = if r_spec[0].abs() > 1e-6 {
            let mag = (r_spec[1].powi(2) + r_spec[2].powi(2)).sqrt();
            (-r_spec[2] / mag, r_spec[1] / mag, 0.0)
        } else {
            (0.0, 1.0, 0.0)
        };

        let cos_t = theta.cos();
        let sin_t = theta.sin();
        let cos_p = phi.cos();
        let sin_p = phi.sin();

        // Approximate rotation (small angles)
        [
            r_spec[0] * cos_t + (axis_x * cos_p + r_spec[0] * sin_p) * sin_t,
            r_spec[1] * cos_t + (axis_y * cos_p + r_spec[1] * sin_p) * sin_t,
            r_spec[2] * cos_t + (axis_z * cos_p + r_spec[2] * sin_p) * sin_t,
        ]
    }

    fn reflect_lambertian(&self, normal: [f64; 3], rng: &mut Rng) -> [f64; 3] {
        // Generate cosine-distributed direction
        let u = rng.next_f64();
        let v = rng.next_f64();

        let theta = (1.0 - u).sqrt().acos(); // cos(theta) = sqrt(u)
        let phi = std::f64::consts::TAU * v;

        let cos_theta = theta.cos();
        let sin_theta = theta.sin();
        let cos_phi = phi.cos();
        let sin_phi = phi.sin();

        // Transform to an orthonormal frame around the normal. The helper axis is the
        // world axis least aligned with the normal, so cross(n, helper) is never the
        // zero vector (any axis-aligned normal, including x/y, yields a valid frame;
        // the previous (0, -nz, ny) tangent collapsed to (0,0,0) for x/y normals and
        // produced NaN directions).
        let (nx, ny, nz) = (normal[0], normal[1], normal[2]);
        let n_mag = (nx.powi(2) + ny.powi(2) + nz.powi(2)).sqrt();
        let (nx, ny, nz) = if n_mag > f64::EPSILON {
            (nx / n_mag, ny / n_mag, nz / n_mag)
        } else {
            (0.0, 0.0, 1.0)
        };
        let (ax, ay, az) = if nz.abs() <= nx.abs() && nz.abs() <= ny.abs() {
            (0.0f64, 0.0, 1.0)
        } else if nx.abs() <= ny.abs() {
            (1.0f64, 0.0, 0.0)
        } else {
            (0.0f64, 1.0, 0.0)
        };
        // tangent t = normalize(cross(n, a)); a is least aligned, so |cross| >= sqrt(2/3)
        let (tx_x0, tx_y0, tx_z0) = (ny * az - nz * ay, nz * ax - nx * az, nx * ay - ny * ax);
        let t_mag = (tx_x0.powi(2) + tx_y0.powi(2) + tx_z0.powi(2)).sqrt();
        let (tx_x, tx_y, tx_z) = (tx_x0 / t_mag, tx_y0 / t_mag, tx_z0 / t_mag);

        let (bx_x, bx_y, bx_z) = (
            ny * tx_z - nz * tx_y,
            nz * tx_x - nx * tx_z,
            nx * tx_y - ny * tx_x,
        ); // binormal

        [
            sin_theta * cos_phi * tx_x + sin_theta * sin_phi * bx_x + cos_theta * nx,
            sin_theta * cos_phi * tx_y + sin_theta * sin_phi * bx_y + cos_theta * ny,
            sin_theta * cos_phi * tx_z + sin_theta * sin_phi * bx_z + cos_theta * nz,
        ]
    }
}
