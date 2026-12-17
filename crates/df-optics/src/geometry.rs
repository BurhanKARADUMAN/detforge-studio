//! Geometry intersection and context management

/// Intersection record between a ray and a surface
#[derive(Debug, Clone, Copy)]
pub struct Intersection {
    /// Distance to intersection along ray
    pub distance_mm: f64,
    /// Position of intersection
    pub position: [f64; 3],
    /// Surface normal at intersection (pointing outward)
    pub normal: [f64; 3],
    /// Surface ID
    pub surface_id: usize,
}

impl Intersection {
    pub fn new(distance_mm: f64, position: [f64; 3], normal: [f64; 3], surface_id: usize) -> Self {
        Self {
            distance_mm,
            position,
            normal,
            surface_id,
        }
    }

    pub fn closest(intersections: &[Self]) -> Option<&Self> {
        intersections
            .iter()
            .filter(|i| i.distance_mm > 0.0)
            .min_by(|a, b| match a.distance_mm.partial_cmp(&b.distance_mm) {
                Some(ordering) => ordering,
                None => std::cmp::Ordering::Equal,
            })
    }
}

/// Context for geometry operations
#[derive(Debug, Clone)]
pub struct GeometryContext {
    /// Maximum propagation steps
    pub max_steps: usize,
    /// Maximum path length in mm before termination
    pub max_path_mm: f64,
    /// Minimum energy threshold for continuation
    pub min_energy_ke_v: f64,
}

impl Default for GeometryContext {
    fn default() -> Self {
        Self {
            max_steps: 10000,
            max_path_mm: 1000.0,
            min_energy_ke_v: 0.0,
        }
    }
}

/// A simple box geometry for testing
#[derive(Debug, Clone)]
pub struct BoxGeometry {
    pub half_sizes: [f64; 3], // half-width, half-height, half-depth
}

impl BoxGeometry {
    pub fn new(half_sizes: [f64; 3]) -> Self {
        Self { half_sizes }
    }

    /// Find intersections of ray with box surfaces
    /// Returns intersections with all surfaces
    pub fn intersect_ray(&self, position: [f64; 3], direction: [f64; 3]) -> Vec<Intersection> {
        let mut intersections = Vec::new();

        // Box surfaces: x = ±sx, y = ±sy, z = ±sz
        let sx = self.half_sizes[0];
        let sy = self.half_sizes[1];
        let sz = self.half_sizes[2];

        // X surfaces
        if direction[0].abs() > 1e-10 {
            let t1 = (sx - position[0]) / direction[0];
            let t2 = (-sx - position[0]) / direction[0];
            for t in [t1, t2] {
                if t > 0.0 {
                    let y = position[1] + t * direction[1];
                    let z = position[2] + t * direction[2];
                    if y.abs() <= sy && z.abs() <= sz {
                        intersections.push(Intersection::new(
                            t,
                            [sx * direction[0].signum(), y, z],
                            [direction[0].signum(), 0.0, 0.0],
                            0,
                        ));
                    }
                }
            }
        }

        // Y surfaces
        if direction[1].abs() > 1e-10 {
            let t1 = (sy - position[1]) / direction[1];
            let t2 = (-sy - position[1]) / direction[1];
            for t in [t1, t2] {
                if t > 0.0 {
                    let x = position[0] + t * direction[0];
                    let z = position[2] + t * direction[2];
                    if x.abs() <= sx && z.abs() <= sz {
                        intersections.push(Intersection::new(
                            t,
                            [x, sy * direction[1].signum(), z],
                            [0.0, direction[1].signum(), 0.0],
                            1,
                        ));
                    }
                }
            }
        }

        // Z surfaces
        if direction[2].abs() > 1e-10 {
            let t1 = (sz - position[2]) / direction[2];
            let t2 = (-sz - position[2]) / direction[2];
            for t in [t1, t2] {
                if t > 0.0 {
                    let x = position[0] + t * direction[0];
                    let y = position[1] + t * direction[1];
                    if x.abs() <= sx && y.abs() <= sy {
                        intersections.push(Intersection::new(
                            t,
                            [x, y, sz * direction[2].signum()],
                            [0.0, 0.0, direction[2].signum()],
                            2,
                        ));
                    }
                }
            }
        }

        intersections
    }
}

/// Cylinder geometry for crystal testing
#[derive(Debug, Clone)]
pub struct CylinderGeometry {
    pub radius_mm: f64,
    pub half_height_mm: f64,
}

impl CylinderGeometry {
    pub fn new(radius_mm: f64, half_height_mm: f64) -> Self {
        Self {
            radius_mm,
            half_height_mm,
        }
    }

    /// Intersect ray with cylinder
    /// Returns intersections with cylindrical surface and end caps
    pub fn intersect_ray(&self, position: [f64; 3], direction: [f64; 3]) -> Vec<Intersection> {
        let mut intersections = Vec::new();

        let r = self.radius_mm;
        let h = self.half_height_mm;

        // Cylindrical surface: x^2 + z^2 = r^2
        // (p + t*d)^2 = r^2
        // (d.x^2 + d.z^2)*t^2 + 2*(p.x*d.x + p.z*d.z)*t + (p.x^2 + p.z^2 - r^2) = 0
        let a = direction[0].powi(2) + direction[2].powi(2);
        let b = 2.0 * (position[0] * direction[0] + position[2] * direction[2]);
        let c = position[0].powi(2) + position[2].powi(2) - r.powi(2);

        // Handle ray parallel to cylinder axis (a ≈ 0) - no cylindrical intersection
        if a > 1e-10 {
            let disc = b.powi(2) - 4.0 * a * c;
            if disc >= 0.0 {
                let sqrt_disc = disc.sqrt();
                let t1 = (-b - sqrt_disc) / (2.0 * a);
                let t2 = (-b + sqrt_disc) / (2.0 * a);

                for t in [t1, t2] {
                    if t > 0.0 {
                        let y = position[1] + t * direction[1];
                        if y.abs() <= h {
                            let x = position[0] + t * direction[0];
                            let z = position[2] + t * direction[2];
                            let normal = [x / r, 0.0, z / r];
                            intersections.push(Intersection::new(t, [x, y, z], normal, 0));
                        }
                    }
                }
            }
        }

        // End caps: y = ±h
        if direction[1].abs() > 1e-10 {
            let t1 = (h - position[1]) / direction[1];
            let t2 = (-h - position[1]) / direction[1];

            for t in [t1, t2] {
                if t > 0.0 {
                    let x = position[0] + t * direction[0];
                    let z = position[2] + t * direction[2];
                    if x.powi(2) + z.powi(2) <= r.powi(2) {
                        intersections.push(Intersection::new(
                            t,
                            [x, if t == t1 { h } else { -h }, z],
                            [0.0, if t == t1 { 1.0 } else { -1.0 }, 0.0],
                            if t == t1 { 1 } else { 2 },
                        ));
                    }
                }
            }
        }

        intersections
    }
}
