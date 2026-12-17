//! Parametric primitive solid generators producing closed, outward-oriented watertight triangle meshes.

use crate::mesh::TriMesh;
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};

fn check_pos(name: &str, v: f64) -> Result<f64, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("{name} must be finite and > 0 (got {v})"));
    }
    Ok(v)
}

fn check_min_segments(name: &str, n: usize, min: usize) -> Result<usize, String> {
    if n < min {
        return Err(format!("{name} must be >= {min} (got {n})"));
    }
    Ok(n)
}

/// Parametric primitive solid specification (dimensions in millimeters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Primitive {
    /// Axis-aligned box centered at the origin with full side lengths `[x_mm, y_mm, z_mm]`.
    Box { x_mm: f64, y_mm: f64, z_mm: f64 },
    /// Right circular cylinder along `z`, centered at the origin.
    Cylinder {
        radius_mm: f64,
        length_mm: f64,
        #[serde(default = "default_cylinder_segments")]
        radial_segments: usize,
    },
    /// UV-tessellated sphere centered at the origin.
    Sphere {
        radius_mm: f64,
        #[serde(default = "default_sphere_lon_segments")]
        lon_segments: usize,
        #[serde(default = "default_sphere_lat_segments")]
        lat_segments: usize,
    },
    /// Regular `sides`-gon prism along `z`, centered at the origin, with circumradius `circumradius_mm`
    /// (first vertex on `+x` at angle `0`).
    Prism {
        sides: usize,
        circumradius_mm: f64,
        length_mm: f64,
    },
    /// Torus around the `z` axis in the `xy` plane, centered at the origin.
    /// Requires `major_radius_mm > minor_radius_mm > 0` so the tube does not self-intersect.
    Torus {
        major_radius_mm: f64,
        minor_radius_mm: f64,
        #[serde(default = "default_torus_major_segments")]
        major_segments: usize,
        #[serde(default = "default_torus_minor_segments")]
        minor_segments: usize,
    },
}

fn default_cylinder_segments() -> usize {
    64
}
fn default_sphere_lon_segments() -> usize {
    48
}
fn default_sphere_lat_segments() -> usize {
    24
}
fn default_torus_major_segments() -> usize {
    48
}
fn default_torus_minor_segments() -> usize {
    24
}

impl Primitive {
    /// Builds the closed, outward-oriented watertight [`TriMesh`] for this primitive.
    pub fn to_mesh(&self) -> Result<TriMesh, String> {
        match *self {
            Primitive::Box { x_mm, y_mm, z_mm } => box_mesh(x_mm, y_mm, z_mm),
            Primitive::Cylinder {
                radius_mm,
                length_mm,
                radial_segments,
            } => cylinder_mesh(radius_mm, length_mm, radial_segments),
            Primitive::Sphere {
                radius_mm,
                lon_segments,
                lat_segments,
            } => sphere_mesh(radius_mm, lon_segments, lat_segments),
            Primitive::Prism {
                sides,
                circumradius_mm,
                length_mm,
            } => prism_mesh(sides, circumradius_mm, length_mm),
            Primitive::Torus {
                major_radius_mm,
                minor_radius_mm,
                major_segments,
                minor_segments,
            } => torus_mesh(
                major_radius_mm,
                minor_radius_mm,
                major_segments,
                minor_segments,
            ),
        }
    }

    /// Exact analytical volume `[mm^3]` of the ideal continuous solid (before polygonal discretization).
    pub fn exact_volume_mm3(&self) -> Result<f64, String> {
        match *self {
            Primitive::Box { x_mm, y_mm, z_mm } => {
                Ok(check_pos("x_mm", x_mm)? * check_pos("y_mm", y_mm)? * check_pos("z_mm", z_mm)?)
            }
            Primitive::Cylinder {
                radius_mm,
                length_mm,
                radial_segments,
            } => {
                let r = check_pos("radius_mm", radius_mm)?;
                let l = check_pos("length_mm", length_mm)?;
                check_min_segments("radial_segments", radial_segments, 3)?;
                Ok(PI * r * r * l)
            }
            Primitive::Sphere {
                radius_mm,
                lon_segments,
                lat_segments,
            } => {
                let r = check_pos("radius_mm", radius_mm)?;
                check_min_segments("lon_segments", lon_segments, 3)?;
                check_min_segments("lat_segments", lat_segments, 2)?;
                Ok((4.0 / 3.0) * PI * r * r * r)
            }
            Primitive::Prism {
                sides,
                circumradius_mm,
                length_mm,
            } => {
                let n = check_min_segments("sides", sides, 3)? as f64;
                let r = check_pos("circumradius_mm", circumradius_mm)?;
                let l = check_pos("length_mm", length_mm)?;
                Ok(0.5 * n * r * r * (TAU / n).sin() * l)
            }
            Primitive::Torus {
                major_radius_mm,
                minor_radius_mm,
                major_segments,
                minor_segments,
            } => {
                let r_maj = check_pos("major_radius_mm", major_radius_mm)?;
                let r_min = check_pos("minor_radius_mm", minor_radius_mm)?;
                if r_min >= r_maj {
                    return Err(format!(
                        "minor_radius_mm ({r_min}) must be < major_radius_mm ({r_maj}) for a ring torus"
                    ));
                }
                check_min_segments("major_segments", major_segments, 3)?;
                check_min_segments("minor_segments", minor_segments, 3)?;
                Ok(2.0 * PI * PI * r_maj * r_min * r_min)
            }
        }
    }

    /// Exact analytical surface area `[mm^2]` of the ideal continuous solid.
    pub fn exact_surface_area_mm2(&self) -> Result<f64, String> {
        match *self {
            Primitive::Box { x_mm, y_mm, z_mm } => {
                let (x, y, z) = (
                    check_pos("x_mm", x_mm)?,
                    check_pos("y_mm", y_mm)?,
                    check_pos("z_mm", z_mm)?,
                );
                Ok(2.0 * (x * y + y * z + z * x))
            }
            Primitive::Cylinder {
                radius_mm,
                length_mm,
                radial_segments,
            } => {
                let r = check_pos("radius_mm", radius_mm)?;
                let l = check_pos("length_mm", length_mm)?;
                check_min_segments("radial_segments", radial_segments, 3)?;
                Ok(2.0 * PI * r * (r + l))
            }
            Primitive::Sphere {
                radius_mm,
                lon_segments,
                lat_segments,
            } => {
                let r = check_pos("radius_mm", radius_mm)?;
                check_min_segments("lon_segments", lon_segments, 3)?;
                check_min_segments("lat_segments", lat_segments, 2)?;
                Ok(4.0 * PI * r * r)
            }
            Primitive::Prism {
                sides,
                circumradius_mm,
                length_mm,
            } => {
                let n = check_min_segments("sides", sides, 3)? as f64;
                let r = check_pos("circumradius_mm", circumradius_mm)?;
                let l = check_pos("length_mm", length_mm)?;
                let base_area = 0.5 * n * r * r * (TAU / n).sin();
                let side_edge = 2.0 * r * (PI / n).sin();
                Ok(2.0 * base_area + n * side_edge * l)
            }
            Primitive::Torus {
                major_radius_mm,
                minor_radius_mm,
                major_segments,
                minor_segments,
            } => {
                let r_maj = check_pos("major_radius_mm", major_radius_mm)?;
                let r_min = check_pos("minor_radius_mm", minor_radius_mm)?;
                if r_min >= r_maj {
                    return Err(format!(
                        "minor_radius_mm ({r_min}) must be < major_radius_mm ({r_maj}) for a ring torus"
                    ));
                }
                check_min_segments("major_segments", major_segments, 3)?;
                check_min_segments("minor_segments", minor_segments, 3)?;
                Ok(4.0 * PI * PI * r_maj * r_min)
            }
        }
    }
}

/// Closed axis-aligned box centered at the origin (`[-x/2, x/2] × [-y/2, y/2] × [-z/2, z/2]`),
/// 8 vertices, 18 edges, 12 triangles (`V - E + F = 2`).
pub fn box_mesh(x_mm: f64, y_mm: f64, z_mm: f64) -> Result<TriMesh, String> {
    let hx = 0.5 * check_pos("x_mm", x_mm)?;
    let hy = 0.5 * check_pos("y_mm", y_mm)?;
    let hz = 0.5 * check_pos("z_mm", z_mm)?;

    let vertices = vec![
        [-hx, -hy, -hz], // 0
        [hx, -hy, -hz],  // 1
        [hx, hy, -hz],   // 2
        [-hx, hy, -hz],  // 3
        [-hx, -hy, hz],  // 4
        [hx, -hy, hz],   // 5
        [hx, hy, hz],    // 6
        [-hx, hy, hz],   // 7
    ];

    let triangles = vec![
        // -Z face (outward normal [0, 0, -1])
        [0, 2, 1],
        [0, 3, 2],
        // +Z face (outward normal [0, 0, +1])
        [4, 5, 6],
        [4, 6, 7],
        // -Y face (outward normal [0, -1, 0])
        [0, 1, 5],
        [0, 5, 4],
        // +Y face (outward normal [0, +1, 0])
        [3, 7, 6],
        [3, 6, 2],
        // -X face (outward normal [-1, 0, 0])
        [0, 4, 7],
        [0, 7, 3],
        // +X face (outward normal [+1, 0, 0])
        [1, 2, 6],
        [1, 6, 5],
    ];

    TriMesh::new(vertices, triangles)
}

/// Closed regular `sides`-gon prism along `z` (`[-length/2, +length/2]`), centered at the origin,
/// with circumradius `circumradius_mm` and vertex 0 on `+x`.
/// Produces `2 * sides + 2` vertices and `4 * sides` triangles (`V - E + F = 2`).
pub fn prism_mesh(sides: usize, circumradius_mm: f64, length_mm: f64) -> Result<TriMesh, String> {
    let n = check_min_segments("sides", sides, 3)?;
    let r = check_pos("circumradius_mm", circumradius_mm)?;
    let hz = 0.5 * check_pos("length_mm", length_mm)?;

    let mut vertices = Vec::with_capacity(2 * n + 2);
    // 0..n: bottom ring (z = -hz)
    for i in 0..n {
        let th = TAU * (i as f64) / (n as f64);
        vertices.push([r * th.cos(), r * th.sin(), -hz]);
    }
    // n..2n: top ring (z = +hz)
    for i in 0..n {
        let th = TAU * (i as f64) / (n as f64);
        vertices.push([r * th.cos(), r * th.sin(), hz]);
    }
    let c_bot = 2 * n;
    let c_top = 2 * n + 1;
    vertices.push([0.0, 0.0, -hz]);
    vertices.push([0.0, 0.0, hz]);

    let mut triangles = Vec::with_capacity(4 * n);
    for i in 0..n {
        let j = (i + 1) % n;
        let bi = i;
        let bj = j;
        let ti = n + i;
        let tj = n + j;

        // Bottom cap (outward normal -Z)
        triangles.push([c_bot, bj, bi]);
        // Top cap (outward normal +Z)
        triangles.push([c_top, ti, tj]);
        // Side quad (outward normal radial)
        triangles.push([bi, bj, tj]);
        triangles.push([bi, tj, ti]);
    }

    TriMesh::new(vertices, triangles)
}

/// Closed regular hexagonal prism along `z` defined by across-flats distance `across_flats_mm`
/// (`circumradius = across_flats_mm / sqrt(3)`), matching `df_schema::GeometryShape::HexPrism`.
pub fn hex_prism_mesh(across_flats_mm: f64, length_mm: f64) -> Result<TriMesh, String> {
    let af = check_pos("across_flats_mm", across_flats_mm)?;
    let l = check_pos("length_mm", length_mm)?;
    prism_mesh(6, af / 3.0_f64.sqrt(), l)
}

/// Closed right circular cylinder along `z`, centered at the origin, discretized with
/// `radial_segments >= 3` angular divisions.
pub fn cylinder_mesh(
    radius_mm: f64,
    length_mm: f64,
    radial_segments: usize,
) -> Result<TriMesh, String> {
    let r = check_pos("radius_mm", radius_mm)?;
    let l = check_pos("length_mm", length_mm)?;
    let segs = check_min_segments("radial_segments", radial_segments, 3)?;
    prism_mesh(segs, r, l)
}

/// Closed UV sphere centered at the origin with `lon_segments >= 3` longitudinal slices
/// and `lat_segments >= 2` latitudinal bands (north pole `+R z`, south pole `-R z`).
/// Produces `2 + (lat_segments - 1) * lon_segments` vertices and `2 * lon_segments * (lat_segments - 1)`
/// non-degenerate triangles (`V - E + F = 2`).
pub fn sphere_mesh(
    radius_mm: f64,
    lon_segments: usize,
    lat_segments: usize,
) -> Result<TriMesh, String> {
    let r = check_pos("radius_mm", radius_mm)?;
    let n_lon = check_min_segments("lon_segments", lon_segments, 3)?;
    let n_lat = check_min_segments("lat_segments", lat_segments, 2)?;

    let rings = n_lat - 1;
    let mut vertices = Vec::with_capacity(2 + rings * n_lon);
    let north = 0usize;
    let south = 1usize;
    vertices.push([0.0, 0.0, r]);
    vertices.push([0.0, 0.0, -r]);

    // Rings k = 1..=rings from north (theta -> 0) to south (theta -> PI)
    for k in 1..=rings {
        let theta = PI * (k as f64) / (n_lat as f64);
        let (sin_t, cos_t) = theta.sin_cos();
        let z = r * cos_t;
        let rho = r * sin_t;
        for j in 0..n_lon {
            let phi = TAU * (j as f64) / (n_lon as f64);
            let (sin_p, cos_p) = phi.sin_cos();
            vertices.push([rho * cos_p, rho * sin_p, z]);
        }
    }

    let ring_vid = |ring_idx_0: usize, j: usize| 2 + ring_idx_0 * n_lon + (j % n_lon);

    let mut triangles = Vec::with_capacity(2 * n_lon * (n_lat - 1));

    // North polar cap (north pole -> first ring, outward normal +Z/radial)
    for j in 0..n_lon {
        let v_curr = ring_vid(0, j);
        let v_next = ring_vid(0, j + 1);
        triangles.push([north, v_curr, v_next]);
    }

    // Intermediate latitudinal quads
    for r_idx in 0..rings.saturating_sub(1) {
        for j in 0..n_lon {
            let u0 = ring_vid(r_idx, j);
            let u1 = ring_vid(r_idx, j + 1);
            let l0 = ring_vid(r_idx + 1, j);
            let l1 = ring_vid(r_idx + 1, j + 1);
            // Outward normal points radially outward:
            // u0 (upper, smaller phi), l0 (lower, smaller phi), l1 (lower, larger phi), u1 (upper, larger phi)
            triangles.push([u0, l0, l1]);
            triangles.push([u0, l1, u1]);
        }
    }

    // South polar cap (last ring -> south pole, outward normal -Z/radial)
    let last_ring = rings - 1;
    for j in 0..n_lon {
        let v_curr = ring_vid(last_ring, j);
        let v_next = ring_vid(last_ring, j + 1);
        triangles.push([south, v_next, v_curr]);
    }

    TriMesh::new(vertices, triangles)
}

/// Closed ring torus around the `z` axis centered at the origin, with tube centerline radius
/// `major_radius_mm` and tube cross-section radius `minor_radius_mm` (`0 < minor < major`).
/// Produces `major_segments * minor_segments` vertices and `2 * major_segments * minor_segments`
/// triangles (`V - E + F = 0`, genus 1).
pub fn torus_mesh(
    major_radius_mm: f64,
    minor_radius_mm: f64,
    major_segments: usize,
    minor_segments: usize,
) -> Result<TriMesh, String> {
    let r_maj = check_pos("major_radius_mm", major_radius_mm)?;
    let r_min = check_pos("minor_radius_mm", minor_radius_mm)?;
    if r_min >= r_maj {
        return Err(format!(
            "minor_radius_mm ({r_min}) must be < major_radius_mm ({r_maj}) for a non-self-intersecting ring torus"
        ));
    }
    let n_maj = check_min_segments("major_segments", major_segments, 3)?;
    let n_min = check_min_segments("minor_segments", minor_segments, 3)?;

    let mut vertices = Vec::with_capacity(n_maj * n_min);
    for i in 0..n_maj {
        let u = TAU * (i as f64) / (n_maj as f64);
        let (sin_u, cos_u) = u.sin_cos();
        for j in 0..n_min {
            let v = TAU * (j as f64) / (n_min as f64);
            let (sin_v, cos_v) = v.sin_cos();
            let radial = r_maj + r_min * cos_v;
            vertices.push([radial * cos_u, radial * sin_u, r_min * sin_v]);
        }
    }

    let vid = |i: usize, j: usize| (i % n_maj) * n_min + (j % n_min);
    let mut triangles = Vec::with_capacity(2 * n_maj * n_min);
    for i in 0..n_maj {
        for j in 0..n_min {
            // Parameterization p(u, v) = ((R + r cos v) cos u, (R + r cos v) sin u, r sin v):
            // dp/du = (-(R + r cos v) sin u, (R + r cos v) cos u, 0)
            // dp/dv = (-r sin v cos u, -r sin v sin u, r cos v)
            // dp/du × dp/dv = r (R + r cos v) (cos v cos u, cos v sin u, sin v), which points OUTWARD!
            // Therefore CCW (i, j) -> (i+1, j) -> (i+1, j+1) -> (i, j+1) has outward normal.
            let p00 = vid(i, j);
            let p10 = vid(i + 1, j);
            let p11 = vid(i + 1, j + 1);
            let p01 = vid(i, j + 1);
            triangles.push([p00, p10, p11]);
            triangles.push([p00, p11, p01]);
        }
    }

    TriMesh::new(vertices, triangles)
}
