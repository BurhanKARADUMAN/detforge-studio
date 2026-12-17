//! Parametric CAD feature tree: 2D sketch extrusion and revolution, 3D convex-edge
//! chamfering, linear/grid/circular pattern arrays, and deterministic parametric regeneration
//! driven by `df-schema` parameter expressions.

use crate::boolean::{mesh_boolean_with_options, mesh_contains_point, BooleanOp, BooleanOptions};
use crate::mesh::{cross3, dot3, norm3, scale3, sub3, MeshValidation, TriMesh};
use crate::primitives::{
    box_mesh, cylinder_mesh, hex_prism_mesh, prism_mesh, sphere_mesh, torus_mesh,
};
use crate::transform::{compose_ops, Transform3D, TransformOp};
use df_schema::{eval_expression, resolve_parameters, ParameterDef};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;

/// Schema version identifier for standalone `.dfcad_tree.json` parametric feature-tree files.
pub const CAD_FEATURE_TREE_SCHEMA_VERSION: &str = "detforge.studio.cad-feature-tree/v1";

fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub2(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn dist2_2(a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = sub2(a, b);
    dot2(d, d)
}

fn normalize3(v: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm3(v);
    if !n.is_finite() || n <= 1e-15 {
        None
    } else {
        Some([v[0] / n, v[1] / n, v[2] / n])
    }
}

/// Numeric value in a parametric feature tree: either a direct `f64` literal or a `df-schema`
/// algebraic expression referencing resolved parameters (e.g. `"cols * pitch + 2 * wall"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamExpr {
    Number(f64),
    Expr(String),
}

impl From<f64> for ParamExpr {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}

impl From<i32> for ParamExpr {
    fn from(v: i32) -> Self {
        Self::Number(f64::from(v))
    }
}

impl From<usize> for ParamExpr {
    fn from(v: usize) -> Self {
        Self::Number(v as f64)
    }
}

impl From<&str> for ParamExpr {
    fn from(s: &str) -> Self {
        Self::Expr(s.to_string())
    }
}

impl From<String> for ParamExpr {
    fn from(s: String) -> Self {
        Self::Expr(s)
    }
}

impl ParamExpr {
    /// Evaluates the literal or expression against `params`, ensuring a finite result.
    pub fn eval(&self, params: &BTreeMap<String, f64>, field: &str) -> Result<f64, String> {
        let val = match self {
            Self::Number(v) => *v,
            Self::Expr(expr) => eval_expression(expr, params)
                .map_err(|e| format!("{field} expression '{expr}': {e}"))?,
        };
        if !val.is_finite() {
            return Err(format!("{field} must be finite (got {val})"));
        }
        Ok(val)
    }

    /// Evaluates and checks that the result is strictly positive (`> 0`).
    pub fn eval_positive(
        &self,
        params: &BTreeMap<String, f64>,
        field: &str,
    ) -> Result<f64, String> {
        let val = self.eval(params, field)?;
        if val <= 0.0 {
            return Err(format!("{field} must be > 0 (got {val})"));
        }
        Ok(val)
    }

    /// Evaluates and checks that the result is an exact integer `>= min`.
    pub fn eval_usize(
        &self,
        params: &BTreeMap<String, f64>,
        field: &str,
        min: usize,
    ) -> Result<usize, String> {
        let val = self.eval(params, field)?;
        let rounded = val.round();
        if (val - rounded).abs() > 1e-9 || rounded < 0.0 || rounded > (usize::MAX as f64) {
            return Err(format!(
                "{field} must evaluate to a non-negative integer (got {val})"
            ));
        }
        let n = rounded as usize;
        if n < min {
            return Err(format!("{field} must be >= {min} (got {n})"));
        }
        Ok(n)
    }
}

fn eval_vec2(
    v: &[ParamExpr; 2],
    params: &BTreeMap<String, f64>,
    field: &str,
) -> Result<[f64; 2], String> {
    Ok([
        v[0].eval(params, &format!("{field}[0]"))?,
        v[1].eval(params, &format!("{field}[1]"))?,
    ])
}

fn eval_vec3(
    v: &[ParamExpr; 3],
    params: &BTreeMap<String, f64>,
    field: &str,
) -> Result<[f64; 3], String> {
    Ok([
        v[0].eval(params, &format!("{field}[0]"))?,
        v[1].eval(params, &format!("{field}[1]"))?,
        v[2].eval(params, &format!("{field}[2]"))?,
    ])
}

/// Principal 2D sketch plane for [`extrude_polygon`] and [`ExtrudeOp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SketchPlane {
    /// `(u, v) = (x, y)`, extrusion along `+z`.
    #[default]
    Xy,
    /// `(u, v) = (x, z)`, extrusion along `+y`.
    Xz,
    /// `(u, v) = (y, z)`, extrusion along `+x`.
    Yz,
}

/// Principal Cartesian coordinate axis (used for revolution axes and chamfer edge selectors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Axis3 {
    X,
    Y,
    #[default]
    Z,
}

impl Axis3 {
    fn unit_vector(self) -> [f64; 3] {
        match self {
            Self::X => [1.0, 0.0, 0.0],
            Self::Y => [0.0, 1.0, 0.0],
            Self::Z => [0.0, 0.0, 1.0],
        }
    }
}

/// Parametric 2D closed polygon profile with optional interior cutout loops (`holes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sketch2D {
    #[serde(default)]
    pub plane: SketchPlane,
    pub outer: Vec<[ParamExpr; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<[ParamExpr; 2]>>,
}

/// Evaluated 2D outer boundary and interior hole loops in millimeters.
pub type EvaluatedSketchLoops = (Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>);

impl Sketch2D {
    /// Creates a 2D sketch on the `XY` plane from parametric outer boundary points.
    pub fn polygon(outer: Vec<[ParamExpr; 2]>) -> Self {
        Self {
            plane: SketchPlane::Xy,
            outer,
            holes: Vec::new(),
        }
    }

    /// Creates a 2D sketch on the `XY` plane from numeric `[u, v]` coordinates.
    pub fn from_points(outer: &[[f64; 2]]) -> Self {
        Self::polygon(
            outer
                .iter()
                .map(|&[u, v]| [ParamExpr::Number(u), ParamExpr::Number(v)])
                .collect(),
        )
    }

    /// Creates a centered `width_mm × height_mm` rectangle on the `XY` plane.
    pub fn rectangle_mm(width_mm: f64, height_mm: f64) -> Result<Self, String> {
        if !width_mm.is_finite() || width_mm <= 0.0 || !height_mm.is_finite() || height_mm <= 0.0 {
            return Err(format!(
                "rectangle dimensions must be finite and > 0 (got {width_mm} x {height_mm})"
            ));
        }
        let hx = 0.5 * width_mm;
        let hy = 0.5 * height_mm;
        Ok(Self::from_points(&[
            [-hx, -hy],
            [hx, -hy],
            [hx, hy],
            [-hx, hy],
        ]))
    }

    /// Creates a regular `sides`-gon centered at the origin with circumradius `circumradius_mm`.
    pub fn regular_polygon_mm(sides: usize, circumradius_mm: f64) -> Result<Self, String> {
        if sides < 3 {
            return Err(format!("regular polygon sides must be >= 3 (got {sides})"));
        }
        if !circumradius_mm.is_finite() || circumradius_mm <= 0.0 {
            return Err(format!(
                "regular polygon circumradius_mm must be finite and > 0 (got {circumradius_mm})"
            ));
        }
        let pts: Vec<[f64; 2]> = (0..sides)
            .map(|i| {
                let th = TAU * (i as f64) / (sides as f64);
                [circumradius_mm * th.cos(), circumradius_mm * th.sin()]
            })
            .collect();
        Ok(Self::from_points(&pts))
    }

    /// Sets the sketch plane.
    pub fn with_plane(mut self, plane: SketchPlane) -> Self {
        self.plane = plane;
        self
    }

    /// Appends an interior cutout loop.
    pub fn with_hole(mut self, hole: Vec<[ParamExpr; 2]>) -> Self {
        self.holes.push(hole);
        self
    }

    /// Evaluates all outer and hole coordinates against `params`.
    pub fn eval_loops(
        &self,
        params: &BTreeMap<String, f64>,
        field: &str,
    ) -> Result<EvaluatedSketchLoops, String> {
        let mut outer = Vec::with_capacity(self.outer.len());
        for (i, pt) in self.outer.iter().enumerate() {
            outer.push(eval_vec2(pt, params, &format!("{field}.outer[{i}]"))?);
        }
        let mut holes = Vec::with_capacity(self.holes.len());
        for (hi, hole) in self.holes.iter().enumerate() {
            let mut h_pts = Vec::with_capacity(hole.len());
            for (vi, pt) in hole.iter().enumerate() {
                h_pts.push(eval_vec2(
                    pt,
                    params,
                    &format!("{field}.holes[{hi}][{vi}]"),
                )?);
            }
            holes.push(h_pts);
        }
        Ok((outer, holes))
    }
}

/// Chamfers every corner of a simple 2D polygon by equal leg distance `chamfer_mm` along the two
/// adjacent edges. Rejects distances that would consume or invert any edge.
pub fn chamfer_polygon_2d(pts: &[[f64; 2]], chamfer_mm: f64) -> Result<Vec<[f64; 2]>, String> {
    if !chamfer_mm.is_finite() || chamfer_mm <= 0.0 {
        return Err(format!(
            "2D chamfer_mm must be finite and > 0 (got {chamfer_mm})"
        ));
    }
    let clean = validate_clean_loop(pts, "polygon")?;
    let n = clean.len();
    let mut out = Vec::with_capacity(2 * n);
    for i in 0..n {
        let prev = clean[(i + n - 1) % n];
        let curr = clean[i];
        let next = clean[(i + 1) % n];
        let v_in = sub2(prev, curr);
        let v_out = sub2(next, curr);
        let l_in = dot2(v_in, v_in).sqrt();
        let l_out = dot2(v_out, v_out).sqrt();
        if 2.0 * chamfer_mm >= l_in - 1e-9 || 2.0 * chamfer_mm >= l_out - 1e-9 {
            return Err(format!(
                "2D chamfer_mm ({chamfer_mm}) exceeds half of an incident edge length at vertex {i}"
            ));
        }
        let p_in = [
            curr[0] + chamfer_mm * v_in[0] / l_in,
            curr[1] + chamfer_mm * v_in[1] / l_in,
        ];
        let p_out = [
            curr[0] + chamfer_mm * v_out[0] / l_out,
            curr[1] + chamfer_mm * v_out[1] / l_out,
        ];
        out.push(p_in);
        out.push(p_out);
    }
    Ok(out)
}

// ============================================================================
// 2D polygon validation, hole bridging (Eberly), and ear-clipping triangulation
// ============================================================================

struct TriangulatedSketch2D {
    points: Vec<[f64; 2]>,
    /// Oriented loops as indices into `points`: loop 0 is outer (CCW), loops 1.. are holes (CW).
    loops: Vec<Vec<usize>>,
    /// CCW triangles referencing `points`.
    triangles: Vec<[usize; 3]>,
    net_area: f64,
}

fn polygon_signed_area_2d(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0_f64;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn point_on_segment_2d(p: [f64; 2], a: [f64; 2], b: [f64; 2], tol: f64) -> bool {
    let ab = sub2(b, a);
    let len = dot2(ab, ab).sqrt();
    if len <= 1e-15 {
        return dist2_2(p, a) <= tol * tol;
    }
    let ap = sub2(p, a);
    if cross2(ab, ap).abs() > tol * len {
        return false;
    }
    let proj = dot2(ap, ab) / len;
    proj >= -tol && proj <= len + tol
}

fn segments_intersect_inclusive_2d(
    a0: [f64; 2],
    a1: [f64; 2],
    b0: [f64; 2],
    b1: [f64; 2],
    tol: f64,
) -> bool {
    let min_ax = a0[0].min(a1[0]) - tol;
    let max_ax = a0[0].max(a1[0]) + tol;
    let min_ay = a0[1].min(a1[1]) - tol;
    let max_ay = a0[1].max(a1[1]) + tol;
    let min_bx = b0[0].min(b1[0]) - tol;
    let max_bx = b0[0].max(b1[0]) + tol;
    let min_by = b0[1].min(b1[1]) - tol;
    let max_by = b0[1].max(b1[1]) + tol;
    if max_ax < min_bx || max_bx < min_ax || max_ay < min_by || max_by < min_ay {
        return false;
    }

    let ab = sub2(a1, a0);
    let cd = sub2(b1, b0);
    let len_a = dot2(ab, ab).sqrt().max(1e-15);
    let len_b = dot2(cd, cd).sqrt().max(1e-15);

    let o1 = cross2(ab, sub2(b0, a0)) / len_a;
    let o2 = cross2(ab, sub2(b1, a0)) / len_a;
    let o3 = cross2(cd, sub2(a0, b0)) / len_b;
    let o4 = cross2(cd, sub2(a1, b0)) / len_b;

    if (o1 > tol && o2 < -tol || o1 < -tol && o2 > tol)
        && (o3 > tol && o4 < -tol || o3 < -tol && o4 > tol)
    {
        return true;
    }
    point_on_segment_2d(b0, a0, a1, tol)
        || point_on_segment_2d(b1, a0, a1, tol)
        || point_on_segment_2d(a0, b0, b1, tol)
        || point_on_segment_2d(a1, b0, b1, tol)
}

fn segments_properly_intersect_or_overlap_open_2d(
    a0: [f64; 2],
    a1: [f64; 2],
    b0: [f64; 2],
    b1: [f64; 2],
    tol: f64,
) -> bool {
    let eps2 = tol * tol;
    let shares_a0 = dist2_2(a0, b0) <= eps2 || dist2_2(a0, b1) <= eps2;
    let shares_a1 = dist2_2(a1, b0) <= eps2 || dist2_2(a1, b1) <= eps2;
    if shares_a0 && shares_a1 {
        return false;
    }
    if shares_a0 || shares_a1 {
        // Sharing one endpoint: only invalid if the non-shared endpoint lies on the other segment.
        let (other_b, seg_a0, seg_a1) = if dist2_2(a0, b0) <= eps2 || dist2_2(a1, b0) <= eps2 {
            (b1, a0, a1)
        } else {
            (b0, a0, a1)
        };
        if point_on_segment_2d(other_b, seg_a0, seg_a1, tol) {
            return true;
        }
        let other_a = if dist2_2(a0, b0) <= eps2 || dist2_2(a0, b1) <= eps2 {
            a1
        } else {
            a0
        };
        return point_on_segment_2d(other_a, b0, b1, tol);
    }
    segments_intersect_inclusive_2d(a0, a1, b0, b1, tol)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PointInPoly2D {
    Outside,
    OnBoundary,
    Inside,
}

fn classify_point_in_loop_2d(p: [f64; 2], poly: &[[f64; 2]], tol: f64) -> PointInPoly2D {
    let n = poly.len();
    let mut inside = false;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if point_on_segment_2d(p, a, b, tol) {
            return PointInPoly2D::OnBoundary;
        }
        let cond = (a[1] > p[1]) != (b[1] > p[1]);
        if cond {
            let x_int = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x_int {
                inside = !inside;
            }
        }
    }
    if inside {
        PointInPoly2D::Inside
    } else {
        PointInPoly2D::Outside
    }
}

fn point_in_triangle_inclusive_2d(
    p: [f64; 2],
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    tol: f64,
) -> bool {
    let c0 = cross2(sub2(b, a), sub2(p, a));
    let c1 = cross2(sub2(c, b), sub2(p, b));
    let c2 = cross2(sub2(a, c), sub2(p, c));
    let l0 = dot2(sub2(b, a), sub2(b, a)).sqrt().max(1e-15);
    let l1 = dot2(sub2(c, b), sub2(c, b)).sqrt().max(1e-15);
    let l2 = dot2(sub2(a, c), sub2(a, c)).sqrt().max(1e-15);
    c0 >= -tol * l0 && c1 >= -tol * l1 && c2 >= -tol * l2
}

fn validate_clean_loop(pts: &[[f64; 2]], label: &str) -> Result<Vec<[f64; 2]>, String> {
    if pts.len() < 3 {
        return Err(format!("{label} must have at least 3 vertices"));
    }
    for (i, p) in pts.iter().enumerate() {
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err(format!("{label}[{i}] has non-finite coordinates: {p:?}"));
        }
    }
    let n = pts.len();
    for i in 0..n {
        let j = (i + 1) % n;
        if dist2_2(pts[i], pts[j]) <= 1e-18 {
            return Err(format!(
                "{label} has degenerate zero-length edge between vertices {i} and {j}"
            ));
        }
    }
    for i in 0..n {
        for j in (i + 1)..n {
            if dist2_2(pts[i], pts[j]) <= 1e-18 {
                return Err(format!(
                    "{label} repeats identical vertex coordinates at indices {i} and {j}"
                ));
            }
        }
    }

    // Remove strictly collinear intermediate vertices (rejecting 180-degree fold-backs).
    let mut simplified = pts.to_vec();
    loop {
        let m = simplified.len();
        if m < 3 {
            return Err(format!("{label} collapsed to fewer than 3 vertices"));
        }
        let mut removed = None;
        for i in 0..m {
            let prev = simplified[(i + m - 1) % m];
            let curr = simplified[i];
            let next = simplified[(i + 1) % m];
            let e1 = sub2(curr, prev);
            let e2 = sub2(next, curr);
            let l1 = dot2(e1, e1).sqrt();
            let l2 = dot2(e2, e2).sqrt();
            if cross2(e1, e2).abs() <= 1e-12 * l1 * l2 {
                if dot2(e1, e2) < 0.0 {
                    return Err(format!(
                        "{label} contains a 180-degree self-overlapping fold-back at vertex {i}"
                    ));
                }
                removed = Some(i);
                break;
            }
        }
        if let Some(idx) = removed {
            simplified.remove(idx);
        } else {
            break;
        }
    }

    let area = polygon_signed_area_2d(&simplified);
    if !area.is_finite() || area.abs() <= 1e-12 {
        return Err(format!(
            "{label} has degenerate zero area (area = {area:.3e})"
        ));
    }

    // Reject self-intersections between any non-adjacent edge pair.
    let m = simplified.len();
    for i in 0..m {
        let a0 = simplified[i];
        let a1 = simplified[(i + 1) % m];
        for j in (i + 2)..m {
            if i == 0 && j == m - 1 {
                continue;
            }
            let b0 = simplified[j];
            let b1 = simplified[(j + 1) % m];
            if segments_intersect_inclusive_2d(a0, a1, b0, b1, 1e-11) {
                return Err(format!("{label} self-intersects between edges {i} and {j}"));
            }
        }
    }

    Ok(simplified)
}

fn validate_and_triangulate_2d(
    outer_raw: &[[f64; 2]],
    holes_raw: &[Vec<[f64; 2]>],
) -> Result<TriangulatedSketch2D, String> {
    let mut outer = validate_clean_loop(outer_raw, "outer contour")?;
    let mut outer_area = polygon_signed_area_2d(&outer);
    if outer_area < 0.0 {
        outer.reverse();
        outer_area = -outer_area;
    }

    let mut holes: Vec<Vec<[f64; 2]>> = Vec::with_capacity(holes_raw.len());
    let mut holes_area_sum = 0.0_f64;
    for (hi, h_raw) in holes_raw.iter().enumerate() {
        let mut h = validate_clean_loop(h_raw, &format!("hole[{hi}]"))?;
        let h_area = polygon_signed_area_2d(&h);
        if h_area > 0.0 {
            h.reverse();
        }
        holes_area_sum += h_area.abs();
        holes.push(h);
    }

    // Validate hole containment and non-intersection against outer and against other holes.
    for (hi, h) in holes.iter().enumerate() {
        for (vi, &v) in h.iter().enumerate() {
            if classify_point_in_loop_2d(v, &outer, 1e-10) != PointInPoly2D::Inside {
                return Err(format!(
                    "hole[{hi}] vertex {vi} lies outside or on the outer contour boundary"
                ));
            }
        }
        let hn = h.len();
        let on = outer.len();
        for i in 0..hn {
            let ha = h[i];
            let hb = h[(i + 1) % hn];
            for j in 0..on {
                let oa = outer[j];
                let ob = outer[(j + 1) % on];
                if segments_intersect_inclusive_2d(ha, hb, oa, ob, 1e-10) {
                    return Err(format!(
                        "hole[{hi}] edge {i} intersects or touches outer contour edge {j}"
                    ));
                }
            }
        }
    }

    for i in 0..holes.len() {
        for j in (i + 1)..holes.len() {
            let hi = &holes[i];
            let hj = &holes[j];
            for a in 0..hi.len() {
                for b in 0..hj.len() {
                    if segments_intersect_inclusive_2d(
                        hi[a],
                        hi[(a + 1) % hi.len()],
                        hj[b],
                        hj[(b + 1) % hj.len()],
                        1e-10,
                    ) {
                        return Err(format!("hole[{i}] and hole[{j}] intersect or touch"));
                    }
                }
            }
            if classify_point_in_loop_2d(hi[0], hj, 1e-10) != PointInPoly2D::Outside
                || classify_point_in_loop_2d(hj[0], hi, 1e-10) != PointInPoly2D::Outside
            {
                return Err(format!(
                    "hole[{i}] and hole[{j}] overlap (nested holes are not allowed)"
                ));
            }
        }
    }

    let net_area = outer_area - holes_area_sum;
    if !net_area.is_finite() || net_area <= 1e-12 {
        return Err(format!(
            "2D sketch net area must be > 0 after subtracting holes (got {net_area:.3e})"
        ));
    }

    // Build flat point list and loop index lists.
    let mut points: Vec<[f64; 2]> = Vec::new();
    let mut loops: Vec<Vec<usize>> = Vec::with_capacity(1 + holes.len());
    let outer_indices: Vec<usize> = (0..outer.len()).collect();
    points.extend_from_slice(&outer);
    loops.push(outer_indices);

    for h in &holes {
        let base = points.len();
        let idxs: Vec<usize> = (base..(base + h.len())).collect();
        points.extend_from_slice(h);
        loops.push(idxs);
    }

    // Compute characteristic length scale for tolerances.
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &[x, y] in &points {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let scale = ((max_x - min_x).hypot(max_y - min_y)).max(1.0);
    let tol = 1e-10 * scale;

    // Bridge all holes into the outer ring in descending rightmost-vertex order.
    let mut ring = loops[0].clone();
    let mut hole_order: Vec<(usize, usize)> = (1..loops.len())
        .map(|li| {
            let h_loop = &loops[li];
            let mut best_pos = 0usize;
            for (pos, &vid) in h_loop.iter().enumerate().skip(1) {
                let p = points[vid];
                let bp = points[h_loop[best_pos]];
                if p[0] > bp[0] || ((p[0] - bp[0]).abs() <= 1e-12 && p[1] > bp[1]) {
                    best_pos = pos;
                }
            }
            (li, best_pos)
        })
        .collect();
    hole_order.sort_by(|&(li_a, pa), &(li_b, pb)| {
        let a = points[loops[li_a][pa]];
        let b = points[loops[li_b][pb]];
        b[0].total_cmp(&a[0]).then_with(|| b[1].total_cmp(&a[1]))
    });

    let mut unbridged_holes: BTreeSet<usize> = (1..loops.len()).collect();
    for (li, h_best) in hole_order {
        unbridged_holes.remove(&li);
        let h_loop = &loops[li];
        let m_vid = h_loop[h_best];
        let m_pt = points[m_vid];

        let bridge_ring_pos = find_mutually_visible_ring_vertex(
            m_pt,
            &ring,
            h_loop,
            &loops,
            &unbridged_holes,
            &points,
            &outer,
            &holes,
            tol,
        )
        .ok_or_else(|| format!("failed to bridge hole[{li}] into outer contour"))?;

        // Splice hole into ring at bridge_ring_pos:
        // ... ring[bridge_ring_pos] -> m_vid -> (rest of CW hole) -> m_vid -> ring[bridge_ring_pos] ...
        let mut new_ring = Vec::with_capacity(ring.len() + h_loop.len() + 2);
        new_ring.extend_from_slice(&ring[..=bridge_ring_pos]);
        for k in 0..h_loop.len() {
            new_ring.push(h_loop[(h_best + k) % h_loop.len()]);
        }
        new_ring.push(m_vid);
        new_ring.extend_from_slice(&ring[bridge_ring_pos..]);
        ring = new_ring;
    }

    // Quality-ranked ear clipping on the bridged simple ring.
    let triangles = ear_clip_ring(&ring, &points, &outer, &holes, scale, tol)?;

    // Verify exact area conservation.
    let mut tri_area = 0.0_f64;
    for &[a, b, c] in &triangles {
        tri_area += 0.5 * cross2(sub2(points[b], points[a]), sub2(points[c], points[a]));
    }
    let rel_err = (tri_area - net_area).abs() / net_area.max(1e-12);
    if rel_err > 1e-8 {
        return Err(format!(
            "2D sketch triangulation area mismatch (tri={tri_area:.9}, expected={net_area:.9}, rel={rel_err:.3e})"
        ));
    }

    Ok(TriangulatedSketch2D {
        points,
        loops,
        triangles,
        net_area,
    })
}

fn dir_strictly_inside_corner_2d(v_out: [f64; 2], v_in: [f64; 2], d: [f64; 2], tol: f64) -> bool {
    let l_out = dot2(v_out, v_out).sqrt().max(1e-15);
    let l_in = dot2(v_in, v_in).sqrt().max(1e-15);
    let l_d = dot2(d, d).sqrt().max(1e-15);
    let c_corner = cross2(v_out, v_in) / (l_out * l_in);
    let c_out = cross2(v_out, d) / (l_out * l_d);
    let c_in = cross2(d, v_in) / (l_d * l_in);
    if c_corner.abs() <= tol && dot2(v_out, v_in) > 0.0 {
        // 360-degree slit tip (duplicate bridge endpoint): every direction except along v_out.
        !(c_out.abs() <= tol && dot2(v_out, d) > 0.0)
    } else if c_corner >= 0.0 {
        c_out > tol && c_in > tol
    } else {
        c_out > tol || c_in > tol
    }
}

#[allow(clippy::too_many_arguments)]
fn find_mutually_visible_ring_vertex(
    m_pt: [f64; 2],
    ring: &[usize],
    current_hole: &[usize],
    all_loops: &[Vec<usize>],
    unbridged_holes: &BTreeSet<usize>,
    points: &[[f64; 2]],
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
    tol: f64,
) -> Option<usize> {
    let rn = ring.len();
    let is_valid_bridge = |r_pos: usize| -> bool {
        let p_pt = points[ring[r_pos]];
        if dist2_2(m_pt, p_pt) <= tol * tol {
            return false;
        }
        let prev_pt = points[ring[(r_pos + rn - 1) % rn]];
        let next_pt = points[ring[(r_pos + 1) % rn]];
        if !dir_strictly_inside_corner_2d(
            sub2(next_pt, p_pt),
            sub2(prev_pt, p_pt),
            sub2(m_pt, p_pt),
            1e-9,
        ) {
            return false;
        }
        let mid = [0.5 * (m_pt[0] + p_pt[0]), 0.5 * (m_pt[1] + p_pt[1])];
        if classify_point_in_loop_2d(mid, outer, tol) != PointInPoly2D::Inside {
            return false;
        }
        for h in holes {
            if classify_point_in_loop_2d(mid, h, tol) != PointInPoly2D::Outside {
                return false;
            }
        }
        // Check against all edges of `ring`, `current_hole`, and remaining unbridged holes.
        for i in 0..ring.len() {
            let a = points[ring[i]];
            let b = points[ring[(i + 1) % ring.len()]];
            if segments_properly_intersect_or_overlap_open_2d(m_pt, p_pt, a, b, tol) {
                return false;
            }
        }
        for i in 0..current_hole.len() {
            let a = points[current_hole[i]];
            let b = points[current_hole[(i + 1) % current_hole.len()]];
            if segments_properly_intersect_or_overlap_open_2d(m_pt, p_pt, a, b, tol) {
                return false;
            }
        }
        for &uli in unbridged_holes {
            let ul = &all_loops[uli];
            for i in 0..ul.len() {
                let a = points[ul[i]];
                let b = points[ul[(i + 1) % ul.len()]];
                if segments_intersect_inclusive_2d(m_pt, p_pt, a, b, tol) {
                    return false;
                }
            }
        }
        true
    };

    // 1. Classic Eberly horizontal +x ray candidate.
    let mut best_ray: Option<(f64, usize, usize)> = None;
    for i in 0..rn {
        let j = (i + 1) % rn;
        let a = points[ring[i]];
        let b = points[ring[j]];
        if (a[1] <= m_pt[1] && b[1] > m_pt[1]) || (b[1] <= m_pt[1] && a[1] > m_pt[1]) {
            let t = (m_pt[1] - a[1]) / (b[1] - a[1]);
            let x_hit = a[0] + t * (b[0] - a[0]);
            let closer = match best_ray {
                None => true,
                Some((bx, _, _)) => x_hit < bx,
            };
            if x_hit > m_pt[0] && closer {
                best_ray = Some((x_hit, i, j));
            }
        }
    }
    if let Some((x_hit, i, j)) = best_ray {
        let i_pt = [x_hit, m_pt[1]];
        let cand_pos = if points[ring[i]][0] >= points[ring[j]][0] {
            i
        } else {
            j
        };
        let p_pt = points[ring[cand_pos]];
        let mut chosen = cand_pos;
        if (p_pt[1] - m_pt[1]).abs() > tol {
            let mut best_angle = f64::INFINITY;
            let mut best_dist2 = f64::INFINITY;
            for k in 0..rn {
                if k == cand_pos {
                    continue;
                }
                let prev = points[ring[(k + rn - 1) % rn]];
                let curr = points[ring[k]];
                let next = points[ring[(k + 1) % rn]];
                // Reflex vertex check
                if cross2(sub2(curr, prev), sub2(next, curr)) >= -tol {
                    continue;
                }
                // Check whether curr lies in triangle (m_pt, i_pt, p_pt) (in CCW order)
                let (t0, t1, t2) = if cross2(sub2(i_pt, m_pt), sub2(p_pt, m_pt)) >= 0.0 {
                    (m_pt, i_pt, p_pt)
                } else {
                    (m_pt, p_pt, i_pt)
                };
                if point_in_triangle_inclusive_2d(curr, t0, t1, t2, tol) {
                    let d = sub2(curr, m_pt);
                    let ang = d[1].abs().atan2(d[0].max(0.0));
                    let d2 = dot2(d, d);
                    if ang < best_angle - 1e-12
                        || ((ang - best_angle).abs() <= 1e-12 && d2 < best_dist2)
                    {
                        best_angle = ang;
                        best_dist2 = d2;
                        chosen = k;
                    }
                }
            }
        }
        if is_valid_bridge(chosen) {
            return Some(chosen);
        }
    }

    // 2. Guaranteed fallback: scan all ring vertices sorted by distance from M.
    let mut candidates: Vec<(usize, f64)> = (0..rn)
        .map(|pos| (pos, dist2_2(m_pt, points[ring[pos]])))
        .collect();
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    candidates
        .into_iter()
        .map(|(pos, _)| pos)
        .find(|&pos| is_valid_bridge(pos))
}

fn ear_clip_ring(
    ring: &[usize],
    points: &[[f64; 2]],
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
    scale: f64,
    tol: f64,
) -> Result<Vec<[usize; 3]>, String> {
    let mut active = ring.to_vec();
    let mut tris = Vec::with_capacity(active.len().saturating_sub(2));
    let min_area2 = 1e-12 * scale * scale;
    let eps2 = tol * tol;

    while active.len() > 3 {
        let m = active.len();
        let mut best: Option<(usize, f64, [usize; 3])> = None;

        for i in 0..m {
            let a = active[(i + m - 1) % m];
            let b = active[i];
            let c = active[(i + 1) % m];
            if a == b || b == c || a == c {
                continue;
            }
            let pa = points[a];
            let pb = points[b];
            let pc = points[c];
            let area2 = cross2(sub2(pb, pa), sub2(pc, pa));
            if area2 <= min_area2 {
                continue;
            }

            // Reject if any other active vertex (not coincident with a/b/c) lies in or on (pa, pb, pc).
            let mut blocked = false;
            for &vid in &active {
                if vid == a || vid == b || vid == c {
                    continue;
                }
                let p = points[vid];
                if dist2_2(p, pa) <= eps2 || dist2_2(p, pb) <= eps2 || dist2_2(p, pc) <= eps2 {
                    continue;
                }
                if point_in_triangle_inclusive_2d(p, pa, pb, pc, tol) {
                    blocked = true;
                    break;
                }
            }
            if blocked {
                continue;
            }

            // Reject if the closing diagonal (pa, pc) crosses or overlaps any active edge.
            for j in 0..m {
                let u = active[j];
                let v = active[(j + 1) % m];
                if (u == a && v == c) || (u == c && v == a) {
                    continue;
                }
                let pu = points[u];
                let pv = points[v];
                if segments_properly_intersect_or_overlap_open_2d(pa, pc, pu, pv, tol) {
                    blocked = true;
                    break;
                }
            }
            if blocked {
                continue;
            }

            // Ensure triangle interior lies strictly inside outer and strictly outside all holes.
            let cent = [(pa[0] + pb[0] + pc[0]) / 3.0, (pa[1] + pb[1] + pc[1]) / 3.0];
            if classify_point_in_loop_2d(cent, outer, tol) != PointInPoly2D::Inside {
                continue;
            }
            if holes
                .iter()
                .any(|h| classify_point_in_loop_2d(cent, h, tol) != PointInPoly2D::Outside)
            {
                continue;
            }

            // Diagonal midpoint must not exit the domain (may lie on boundary for final segments).
            let mid = [0.5 * (pa[0] + pc[0]), 0.5 * (pa[1] + pc[1])];
            if classify_point_in_loop_2d(mid, outer, tol) == PointInPoly2D::Outside {
                continue;
            }
            if holes
                .iter()
                .any(|h| classify_point_in_loop_2d(mid, h, tol) == PointInPoly2D::Inside)
            {
                continue;
            }

            let perim2 = dist2_2(pa, pb) + dist2_2(pb, pc) + dist2_2(pc, pa);
            let quality = area2 / perim2.max(1e-30);
            let better = match best {
                None => true,
                Some((_, bq, _)) => quality > bq,
            };
            if better {
                best = Some((i, quality, [a, b, c]));
            }
        }

        if let Some((ear_idx, _, tri)) = best {
            tris.push(tri);
            active.remove(ear_idx);
        } else {
            return Err("ear-clipping triangulation could not find a valid ear".to_string());
        }
    }

    if active.len() == 3 {
        let [a, b, c] = [active[0], active[1], active[2]];
        if a != b && b != c && a != c {
            let area2 = cross2(sub2(points[b], points[a]), sub2(points[c], points[a]));
            if area2 > min_area2 {
                tris.push([a, b, c]);
            }
        }
    }

    if tris.is_empty() {
        return Err("2D triangulation produced zero triangles".to_string());
    }
    Ok(tris)
}

// ============================================================================
// Direct feature operations: Extrude, Revolve, Chamfer, Patterns
// ============================================================================

fn map_sketch_point(u: f64, v: f64, w: f64, plane: SketchPlane) -> [f64; 3] {
    match plane {
        SketchPlane::Xy => [u, v, w],
        SketchPlane::Xz => [u, w, v],
        SketchPlane::Yz => [w, u, v],
    }
}

/// Extrudes a closed 2D polygon profile (with optional interior cutout holes) along the normal of
/// `plane` by `depth_mm > 0`, producing a closed outward-oriented watertight [`TriMesh`].
///
/// Exact enclosed volume is `(Area(outer) - sum(Area(holes))) * depth_mm` and Euler characteristic
/// is `2 - 2 * holes.len()`.
pub fn extrude_polygon(
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
    depth_mm: f64,
    plane: SketchPlane,
    centered: bool,
) -> Result<TriMesh, String> {
    if !depth_mm.is_finite() || depth_mm <= 0.0 {
        return Err(format!(
            "extrude depth_mm must be finite and > 0 (got {depth_mm})"
        ));
    }
    let sk = validate_and_triangulate_2d(outer, holes)?;
    let n2d = sk.points.len();
    let (w0, w1) = if centered {
        (-0.5 * depth_mm, 0.5 * depth_mm)
    } else {
        (0.0, depth_mm)
    };

    let mut vertices = Vec::with_capacity(2 * n2d);
    for &[u, v] in &sk.points {
        vertices.push(map_sketch_point(u, v, w0, plane));
    }
    for &[u, v] in &sk.points {
        vertices.push(map_sketch_point(u, v, w1, plane));
    }

    let side_edges: usize = sk.loops.iter().map(Vec::len).sum();
    let mut triangles = Vec::with_capacity(2 * sk.triangles.len() + 2 * side_edges);

    // Bottom cap (outward normal -w)
    for &[a, b, c] in &sk.triangles {
        triangles.push([a, c, b]);
    }
    // Top cap (outward normal +w)
    for &[a, b, c] in &sk.triangles {
        triangles.push([a + n2d, b + n2d, c + n2d]);
    }
    // Side walls (outer CCW -> outward; holes CW -> outward into cavity)
    for lp in &sk.loops {
        let m = lp.len();
        for i in 0..m {
            let u = lp[i];
            let v = lp[(i + 1) % m];
            let b0 = u;
            let b1 = v;
            let t0 = u + n2d;
            let t1 = v + n2d;
            triangles.push([b0, b1, t1]);
            triangles.push([b0, t1, t0]);
        }
    }

    let mut mesh = TriMesh::new(vertices, triangles)?;
    // SketchPlane::Xz maps (u, v, w) -> (x, y, z) = (u, w, v), which has det = -1.
    if matches!(plane, SketchPlane::Xz) {
        mesh.flip_winding();
    }
    mesh.ensure_watertight()
        .map_err(|e| format!("extrude result failed watertight validation: {e}"))?;
    Ok(mesh)
}

/// Computes the exact continuous revolved volume `[mm^3]` of a 2D `(r, z)` profile (`r >= 0`)
/// swept by `angle_deg` via Pappus's Centroid Theorem (`V = theta_rad * sum(A_tri * r_centroid)`).
pub fn revolve_analytical_volume_mm3(
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
    angle_deg: f64,
) -> Result<f64, String> {
    if !angle_deg.is_finite() || angle_deg <= 0.0 || angle_deg > 360.0 {
        return Err(format!(
            "revolve angle_deg must be in (0, 360] (got {angle_deg})"
        ));
    }
    let sk = validate_and_triangulate_2d(outer, holes)?;
    for &[r, _] in &sk.points {
        if r < -1e-12 {
            return Err(format!(
                "revolve profile radial coordinate r must be >= 0 (got {r})"
            ));
        }
    }
    let theta = angle_deg.to_radians();
    let mut vol = 0.0_f64;
    for &[a, b, c] in &sk.triangles {
        let pa = sk.points[a];
        let pb = sk.points[b];
        let pc = sk.points[c];
        let area = 0.5 * cross2(sub2(pb, pa), sub2(pc, pa));
        let rc = (pa[0].max(0.0) + pb[0].max(0.0) + pc[0].max(0.0)) / 3.0;
        vol += theta * area * rc;
    }
    Ok(vol)
}

fn map_revolve_point(r: f64, z: f64, theta: f64, axis: Axis3) -> [f64; 3] {
    let (s, c) = theta.sin_cos();
    let rc = r * c;
    let rs = r * s;
    match axis {
        Axis3::Z => [rc, rs, z],
        Axis3::X => [z, rc, rs],
        Axis3::Y => [rs, z, rc],
    }
}

/// Revolves a closed 2D `(r, z)` polygon profile (`r >= 0`, optional interior holes with `r > 0`)
/// around `axis` by `angle_deg` (`0 < angle_deg <= 360`), producing a closed outward-oriented
/// watertight [`TriMesh`].
///
/// Full 360° revolutions require `segments >= 3`; partial revolutions (`< 360°`) require
/// `segments >= 1` and automatically generate triangulated start/end caps.
pub fn revolve_polygon(
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
    angle_deg: f64,
    segments: usize,
    axis: Axis3,
) -> Result<TriMesh, String> {
    if !angle_deg.is_finite() || angle_deg <= 0.0 || angle_deg > 360.0 {
        return Err(format!(
            "revolve angle_deg must be finite and in (0, 360] (got {angle_deg})"
        ));
    }
    let full_circle = (angle_deg - 360.0).abs() <= 1e-9;
    let min_segs = if full_circle { 3 } else { 1 };
    if segments < min_segs {
        return Err(format!(
            "revolve segments must be >= {min_segs} for angle_deg = {angle_deg} (got {segments})"
        ));
    }

    let mut sk = validate_and_triangulate_2d(outer, holes)?;
    let n2d = sk.points.len();
    let outer_len = sk.loops[0].len();

    let mut on_axis = vec![false; n2d];
    for (idx, pt) in sk.points.iter_mut().enumerate() {
        if pt[0] < -1e-12 {
            return Err(format!(
                "revolve profile radial coordinate r must be >= 0 (vertex {idx} has r = {})",
                pt[0]
            ));
        }
        if pt[0].abs() <= 1e-12 {
            if idx >= outer_len {
                return Err(format!(
                    "revolve hole vertex {idx} must have strictly positive radius r > 0"
                ));
            }
            pt[0] = 0.0;
            on_axis[idx] = true;
        }
    }

    let total_rad = if full_circle {
        TAU
    } else {
        angle_deg.to_radians()
    };
    let slice_count = if full_circle { segments } else { segments + 1 };

    // Map each (2D vertex, slice index) to a 3D vertex ID; on-axis vertices share a single ID.
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut vid_map: Vec<Vec<usize>> = Vec::with_capacity(n2d);
    for (i, &[r, z]) in sk.points.iter().enumerate() {
        if on_axis[i] {
            let id = vertices.len();
            vertices.push(map_revolve_point(0.0, z, 0.0, axis));
            vid_map.push(vec![id]);
        } else {
            let mut ring_ids = Vec::with_capacity(slice_count);
            for k in 0..slice_count {
                let th = total_rad * (k as f64) / (segments as f64);
                let id = vertices.len();
                vertices.push(map_revolve_point(r, z, th, axis));
                ring_ids.push(id);
            }
            vid_map.push(ring_ids);
        }
    }

    let vid_at = |v2d: usize, slice: usize| -> usize {
        if on_axis[v2d] {
            vid_map[v2d][0]
        } else {
            vid_map[v2d][slice % slice_count]
        }
    };

    let mut triangles: Vec<[usize; 3]> = Vec::new();

    // Swept lateral/conical/cap surfaces for every directed edge (u -> v) in every loop.
    for lp in &sk.loops {
        let m = lp.len();
        for i in 0..m {
            let u = lp[i];
            let v = lp[(i + 1) % m];
            if on_axis[u] && on_axis[v] {
                continue;
            }
            for k in 0..segments {
                let k_next = if full_circle {
                    (k + 1) % segments
                } else {
                    k + 1
                };
                let u0 = vid_at(u, k);
                let u1 = vid_at(u, k_next);
                let v0 = vid_at(v, k);
                let v1 = vid_at(v, k_next);
                if on_axis[u] {
                    // u0 == u1 is shared pole on axis
                    triangles.push([u0, v1, v0]);
                } else if on_axis[v] {
                    // v0 == v1 is shared pole on axis
                    triangles.push([u0, u1, v0]);
                } else {
                    triangles.push([u0, u1, v1]);
                    triangles.push([u0, v1, v0]);
                }
            }
        }
    }

    // Start and end caps for partial revolutions.
    if !full_circle {
        for &[a, b, c] in &sk.triangles {
            // Start cap at theta = 0 (outward normal -e_theta): CCW in (r, z)
            triangles.push([vid_at(a, 0), vid_at(b, 0), vid_at(c, 0)]);
            // End cap at theta = total_rad (outward normal +e_theta): reversed
            triangles.push([
                vid_at(a, segments),
                vid_at(c, segments),
                vid_at(b, segments),
            ]);
        }
    }

    let mesh = TriMesh::new(vertices, triangles)?;
    mesh.ensure_watertight()
        .map_err(|e| format!("revolve result failed watertight validation: {e}"))?;
    Ok(mesh)
}

/// Edge selection predicate for 3D convex-edge chamfering ([`chamfer_mesh`]).
#[derive(Debug, Clone, PartialEq)]
pub enum ChamferSelection {
    /// All sharp convex edges whose dihedral angle meets `min_angle_deg`.
    AllConvex,
    /// Sharp convex edges lying on the maximum-`z` plane of the solid (within `tol_mm`).
    Top { tol_mm: f64 },
    /// Sharp convex edges lying on the minimum-`z` plane of the solid (within `tol_mm`).
    Bottom { tol_mm: f64 },
    /// Sharp convex edges parallel to a principal coordinate axis (within `angle_tol_deg`).
    AxisAligned { axis: Axis3, angle_tol_deg: f64 },
    /// Sharp convex edges lying on an arbitrary plane `(point_mm, normal)` within `tol_mm`.
    Plane {
        point_mm: [f64; 3],
        normal: [f64; 3],
        tol_mm: f64,
    },
    /// Sharp convex edges whose midpoint lies inside `[min_mm, max_mm]`.
    BoundsBox { min_mm: [f64; 3], max_mm: [f64; 3] },
}

impl ChamferSelection {
    fn validate(&self) -> Result<(), String> {
        match *self {
            Self::AllConvex => Ok(()),
            Self::Top { tol_mm } | Self::Bottom { tol_mm } => {
                if !tol_mm.is_finite() || tol_mm <= 0.0 {
                    return Err(format!(
                        "chamfer tol_mm must be finite and > 0 (got {tol_mm})"
                    ));
                }
                Ok(())
            }
            Self::AxisAligned { angle_tol_deg, .. } => {
                if !angle_tol_deg.is_finite() || angle_tol_deg <= 0.0 || angle_tol_deg >= 90.0 {
                    return Err(format!(
                        "chamfer angle_tol_deg must be in (0, 90) (got {angle_tol_deg})"
                    ));
                }
                Ok(())
            }
            Self::Plane {
                point_mm,
                normal,
                tol_mm,
            } => {
                if !point_mm.iter().all(|c| c.is_finite()) || !normal.iter().all(|c| c.is_finite())
                {
                    return Err("chamfer plane point_mm and normal must be finite".to_string());
                }
                if normalize3(normal).is_none() {
                    return Err("chamfer plane normal must be non-zero".to_string());
                }
                if !tol_mm.is_finite() || tol_mm <= 0.0 {
                    return Err(format!(
                        "chamfer tol_mm must be finite and > 0 (got {tol_mm})"
                    ));
                }
                Ok(())
            }
            Self::BoundsBox { min_mm, max_mm } => {
                if !min_mm.iter().all(|c| c.is_finite()) || !max_mm.iter().all(|c| c.is_finite()) {
                    return Err("chamfer bounds box coordinates must be finite".to_string());
                }
                for k in 0..3 {
                    if min_mm[k] > max_mm[k] {
                        return Err(format!(
                            "chamfer bounds box min_mm[{k}] ({}) > max_mm[{k}] ({})",
                            min_mm[k], max_mm[k]
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    fn matches(&self, p0: [f64; 3], p1: [f64; 3], bmin: [f64; 3], bmax: [f64; 3]) -> bool {
        match *self {
            Self::AllConvex => true,
            Self::Top { tol_mm } => {
                (p0[2] - bmax[2]).abs() <= tol_mm && (p1[2] - bmax[2]).abs() <= tol_mm
            }
            Self::Bottom { tol_mm } => {
                (p0[2] - bmin[2]).abs() <= tol_mm && (p1[2] - bmin[2]).abs() <= tol_mm
            }
            Self::AxisAligned {
                axis,
                angle_tol_deg,
            } => {
                let Some(dir) = normalize3(sub3(p1, p0)) else {
                    return false;
                };
                let cos_min = angle_tol_deg.to_radians().cos();
                dot3(dir, axis.unit_vector()).abs() >= cos_min
            }
            Self::Plane {
                point_mm,
                normal,
                tol_mm,
            } => {
                let Some(n) = normalize3(normal) else {
                    return false;
                };
                dot3(sub3(p0, point_mm), n).abs() <= tol_mm
                    && dot3(sub3(p1, point_mm), n).abs() <= tol_mm
            }
            Self::BoundsBox { min_mm, max_mm } => {
                let mid = [
                    0.5 * (p0[0] + p1[0]),
                    0.5 * (p0[1] + p1[1]),
                    0.5 * (p0[2] + p1[2]),
                ];
                (0..3).all(|k| mid[k] >= min_mm[k] && mid[k] <= max_mm[k])
            }
        }
    }
}

struct SharpCreaseEdge {
    p0: [f64; 3],
    p1: [f64; 3],
    e_dir: [f64; 3],
    n0: [f64; 3],
    n1: [f64; 3],
    n_c: [f64; 3],
    theta: f64,
}

fn canonical_dir3(v: [f64; 3]) -> [f64; 3] {
    for c in v {
        if c.abs() > 1e-9 {
            return if c < 0.0 { [-v[0], -v[1], -v[2]] } else { v };
        }
    }
    v
}

fn merge_collinear_creases(raw: Vec<SharpCreaseEdge>) -> Vec<SharpCreaseEdge> {
    struct LineGroup {
        origin: [f64; 3],
        e_dir: [f64; 3],
        n0: [f64; 3],
        n1: [f64; 3],
        n_c: [f64; 3],
        theta: f64,
        intervals: Vec<(f64, f64)>,
    }

    let mut groups: Vec<LineGroup> = Vec::new();
    for seg in raw {
        let mut placed = false;
        for g in &mut groups {
            if dot3(g.e_dir, seg.e_dir) < 1.0 - 1e-7
                || dot3(g.n_c, seg.n_c) < 1.0 - 1e-7
                || (g.theta - seg.theta).abs() > 1e-5
            {
                continue;
            }
            let diff = sub3(seg.p0, g.origin);
            let proj = dot3(diff, g.e_dir);
            let perp = sub3(diff, scale3(g.e_dir, proj));
            if norm3(perp) <= 1e-5 {
                let s0: f64 = dot3(sub3(seg.p0, g.origin), g.e_dir);
                let s1: f64 = dot3(sub3(seg.p1, g.origin), g.e_dir);
                g.intervals.push((s0.min(s1), s0.max(s1)));
                placed = true;
                break;
            }
        }
        if !placed {
            let s0: f64 = 0.0;
            let s1: f64 = dot3(sub3(seg.p1, seg.p0), seg.e_dir);
            groups.push(LineGroup {
                origin: seg.p0,
                e_dir: seg.e_dir,
                n0: seg.n0,
                n1: seg.n1,
                n_c: seg.n_c,
                theta: seg.theta,
                intervals: vec![(s0.min(s1), s0.max(s1))],
            });
        }
    }

    let mut merged = Vec::new();
    for mut g in groups {
        g.intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cur: Option<(f64, f64)> = None;
        for (lo, hi) in g.intervals {
            if let Some((c_lo, c_hi)) = cur {
                if lo <= c_hi + 1e-5 {
                    cur = Some((c_lo, c_hi.max(hi)));
                } else {
                    merged.push(SharpCreaseEdge {
                        p0: add3(g.origin, scale3(g.e_dir, c_lo)),
                        p1: add3(g.origin, scale3(g.e_dir, c_hi)),
                        e_dir: g.e_dir,
                        n0: g.n0,
                        n1: g.n1,
                        n_c: g.n_c,
                        theta: g.theta,
                    });
                    cur = Some((lo, hi));
                }
            } else {
                cur = Some((lo, hi));
            }
        }
        if let Some((c_lo, c_hi)) = cur {
            merged.push(SharpCreaseEdge {
                p0: add3(g.origin, scale3(g.e_dir, c_lo)),
                p1: add3(g.origin, scale3(g.e_dir, c_hi)),
                e_dir: g.e_dir,
                n0: g.n0,
                n1: g.n1,
                n_c: g.n_c,
                theta: g.theta,
            });
        }
    }

    // Deterministic ordering independent of hash/traversal order.
    merged.sort_by(|a, b| {
        a.p0[0]
            .total_cmp(&b.p0[0])
            .then_with(|| a.p0[1].total_cmp(&b.p0[1]))
            .then_with(|| a.p0[2].total_cmp(&b.p0[2]))
            .then_with(|| a.p1[0].total_cmp(&b.p1[0]))
            .then_with(|| a.p1[1].total_cmp(&b.p1[1]))
            .then_with(|| a.p1[2].total_cmp(&b.p1[2]))
    });
    merged
}

#[allow(clippy::too_many_arguments)]
fn build_chamfer_cutter_prism(
    p0: [f64; 3],
    p1: [f64; 3],
    e_dir: [f64; 3],
    n_c: [f64; 3],
    theta: f64,
    distance_mm: f64,
    ext_start: f64,
    ext_end: f64,
) -> Result<TriMesh, String> {
    let len = norm3(sub3(p1, p0));
    if len <= 1e-9 {
        return Err("chamfer crease edge length is degenerate".to_string());
    }
    let half_theta = 0.5 * theta;
    let sin_h = half_theta.sin();
    let cos_h = half_theta.cos();
    if sin_h <= 1e-6 || cos_h <= 0.05 {
        return Err(format!(
            "chamfer edge dihedral angle {:.2} deg is too extreme",
            theta.to_degrees()
        ));
    }

    // Right-handed orthonormal basis (t_c, n_c, e_dir): t_c × n_c = e_dir.
    let t_c = normalize3(cross3(n_c, e_dir))
        .ok_or_else(|| "chamfer edge frame is degenerate".to_string())?;
    let eps = (0.2 * distance_mm).max(1e-4 * distance_mm);

    let half_w = distance_mm * cos_h + eps / sin_h;
    let n_bot = -distance_mm * sin_h;
    let n_top = eps / cos_h;

    let pt_at = |gamma: f64, t_coord: f64, n_coord: f64| -> [f64; 3] {
        add3(
            add3(p0, scale3(e_dir, gamma)),
            add3(scale3(t_c, t_coord), scale3(n_c, n_coord)),
        )
    };

    let g0 = -ext_start;
    let g1 = len + ext_end;
    let vertices = vec![
        pt_at(g0, -half_w, n_bot), // 0: start-left
        pt_at(g0, half_w, n_bot),  // 1: start-right
        pt_at(g0, 0.0, n_top),     // 2: start-apex
        pt_at(g1, -half_w, n_bot), // 3: end-left
        pt_at(g1, half_w, n_bot),  // 4: end-right
        pt_at(g1, 0.0, n_top),     // 5: end-apex
    ];
    let triangles = vec![
        // Start cap (-e_dir)
        [0, 2, 1],
        // End cap (+e_dir)
        [3, 4, 5],
        // Chamfer face (-n_c)
        [0, 1, 4],
        [0, 4, 3],
        // Face-1 offset side
        [1, 2, 5],
        [1, 5, 4],
        // Face-2 offset side
        [2, 0, 3],
        [2, 3, 5],
    ];
    TriMesh::new(vertices, triangles)
}

/// Applies an equal-distance planar chamfer (`distance_mm`) to selected sharp convex edges of a
/// watertight [`TriMesh`] using exact localized bevel-prism CSG subtraction.
///
/// Edges with dihedral angle below `min_angle_deg` (default `30°` in feature trees) or concave
/// (reflex) edges are ignored, and collinear subdivided crease edges are automatically merged.
pub fn chamfer_mesh(
    mesh: &TriMesh,
    distance_mm: f64,
    selection: &ChamferSelection,
    min_angle_deg: f64,
    opts: &BooleanOptions,
) -> Result<TriMesh, String> {
    mesh.ensure_watertight()
        .map_err(|e| format!("chamfer input mesh is not watertight: {e}"))?;
    if !distance_mm.is_finite() || distance_mm <= 0.0 {
        return Err(format!(
            "chamfer distance_mm must be finite and > 0 (got {distance_mm})"
        ));
    }
    if !min_angle_deg.is_finite() || min_angle_deg <= 0.0 || min_angle_deg >= 174.0 {
        return Err(format!(
            "chamfer min_angle_deg must be in (0, 174) (got {min_angle_deg})"
        ));
    }
    selection.validate()?;

    let min_angle_rad = min_angle_deg.to_radians();
    let max_angle_rad = 174.0_f64.to_radians();
    let (bmin, bmax) = mesh.bounds_mm();

    // Compute unit outward normals for every triangle and undirected edge incidence.
    let mut normals = Vec::with_capacity(mesh.triangles.len());
    let mut edge_tris: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (ti, &[a, b, c]) in mesh.triangles.iter().enumerate() {
        let n = normalize3(cross3(
            sub3(mesh.vertices[b], mesh.vertices[a]),
            sub3(mesh.vertices[c], mesh.vertices[a]),
        ))
        .ok_or_else(|| format!("chamfer input contains degenerate triangle {ti}"))?;
        normals.push(n);
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let key = if u < v { (u, v) } else { (v, u) };
            edge_tris.entry(key).or_default().push(ti);
        }
    }

    let mut raw_creases = Vec::new();
    for ((u, v), inc) in edge_tris {
        if inc.len() != 2 {
            continue;
        }
        let (t0, t1) = (inc[0], inc[1]);
        let (n0, n1) = (normals[t0], normals[t1]);
        let cos_th = dot3(n0, n1).clamp(-1.0, 1.0);
        let theta = cos_th.acos();
        if theta < min_angle_rad || theta >= max_angle_rad {
            continue;
        }

        let opp0 = mesh.triangles[t0]
            .iter()
            .copied()
            .find(|&w| w != u && w != v);
        let opp1 = mesh.triangles[t1]
            .iter()
            .copied()
            .find(|&w| w != u && w != v);
        let (Some(c0), Some(c1)) = (opp0, opp1) else {
            continue;
        };

        let pu = mesh.vertices[u];
        let pv = mesh.vertices[v];
        // Strictly convex edge: each opposite vertex lies behind the adjacent triangle's plane.
        if dot3(n0, sub3(mesh.vertices[c1], pu)) >= -1e-9
            || dot3(n1, sub3(mesh.vertices[c0], pu)) >= -1e-9
        {
            continue;
        }
        if !selection.matches(pu, pv, bmin, bmax) {
            continue;
        }

        let Some(raw_dir) = normalize3(sub3(pv, pu)) else {
            continue;
        };
        let e_dir = canonical_dir3(raw_dir);
        let (p0, p1) = if dot3(sub3(pv, pu), e_dir) >= 0.0 {
            (pu, pv)
        } else {
            (pv, pu)
        };
        let Some(n_c) = normalize3(add3(n0, n1)) else {
            continue;
        };

        raw_creases.push(SharpCreaseEdge {
            p0,
            p1,
            e_dir,
            n0,
            n1,
            n_c,
            theta,
        });
    }

    if raw_creases.is_empty() {
        return Err(format!(
            "chamfer selection matched zero sharp convex edges (min_angle_deg = {min_angle_deg})"
        ));
    }

    let creases = merge_collinear_creases(raw_creases);
    let mut current = mesh.clone();

    for crease in &creases {
        let len = norm3(sub3(crease.p1, crease.p0));
        let ext_max = (0.2 * distance_mm).min(0.4 * len).max(1e-4 * distance_mm);
        let probe = (1e-3 * distance_mm).min(0.05 * len).max(1e-5);

        let blocked_at_end = |endpoint: [f64; 3], step_dir: [f64; 3]| -> bool {
            let base = add3(endpoint, scale3(step_dir, probe));
            let q1 = add3(
                base,
                sub3(scale3(crease.n0, probe), scale3(crease.n1, probe)),
            );
            let q2 = add3(
                base,
                sub3(scale3(crease.n1, probe), scale3(crease.n0, probe)),
            );
            let q3 = add3(base, scale3(crease.n_c, probe));
            mesh_contains_point(mesh, q1)
                || mesh_contains_point(mesh, q2)
                || mesh_contains_point(mesh, q3)
        };

        let ext_start = if blocked_at_end(crease.p0, scale3(crease.e_dir, -1.0)) {
            0.0
        } else {
            ext_max
        };
        let ext_end = if blocked_at_end(crease.p1, crease.e_dir) {
            0.0
        } else {
            ext_max
        };

        let cutter = build_chamfer_cutter_prism(
            crease.p0,
            crease.p1,
            crease.e_dir,
            crease.n_c,
            crease.theta,
            distance_mm,
            ext_start,
            ext_end,
        )?;
        current = mesh_boolean_with_options(&current, &cutter, BooleanOp::Difference, opts)
            .map_err(|e| format!("chamfer CSG cut failed: {e}"))?;
        if current.is_empty() {
            return Err(format!(
                "chamfer distance_mm ({distance_mm}) eliminated the entire solid"
            ));
        }
    }

    current
        .ensure_watertight()
        .map_err(|e| format!("chamfer result failed watertight validation: {e}"))?;
    Ok(current)
}

/// Strategy for combining multiple patterned solid instances into a single [`TriMesh`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatternMerge {
    /// Fast-path concatenation for strictly disjoint instances and exact CSG `Union` whenever
    /// bounding boxes touch or overlap (default).
    #[default]
    Union,
    /// Multi-component concatenation without boolean merging (requires pairwise disjoint
    /// bounding boxes so the compound remains non-self-intersecting).
    Compound,
}

fn aabbs_overlap(a: ([f64; 3], [f64; 3]), b: ([f64; 3], [f64; 3]), pad: f64) -> bool {
    (0..3).all(|k| a.0[k] <= b.1[k] + pad && b.0[k] <= a.1[k] + pad)
}

fn append_mesh_disjoint(dst: &mut TriMesh, src: &TriMesh) {
    let base = dst.vertices.len();
    dst.vertices.extend_from_slice(&src.vertices);
    dst.triangles.extend(
        src.triangles
            .iter()
            .map(|&[a, b, c]| [a + base, b + base, c + base]),
    );
}

fn combine_pattern_instances(
    instances: &[TriMesh],
    merge: PatternMerge,
    opts: &BooleanOptions,
) -> Result<TriMesh, String> {
    if instances.is_empty() {
        return Err("pattern generated zero instances".to_string());
    }
    if instances.len() == 1 {
        let single = instances[0].clone();
        single.ensure_watertight()?;
        return Ok(single);
    }

    let mut acc = instances[0].clone();
    let mut placed_aabbs = vec![acc.bounds_mm()];
    for (idx, inst) in instances.iter().enumerate().skip(1) {
        let bb = inst.bounds_mm();
        let touches_any = placed_aabbs.iter().any(|&p| aabbs_overlap(p, bb, 1e-5));
        match merge {
            PatternMerge::Compound => {
                if touches_any {
                    return Err(format!(
                        "pattern instance {idx} overlaps a previous instance in 'compound' mode; use 'union' merge"
                    ));
                }
                append_mesh_disjoint(&mut acc, inst);
            }
            PatternMerge::Union => {
                if !touches_any {
                    append_mesh_disjoint(&mut acc, inst);
                } else {
                    acc = mesh_boolean_with_options(&acc, inst, BooleanOp::Union, opts)
                        .map_err(|e| format!("pattern union failed at instance {idx}: {e}"))?;
                }
            }
        }
        placed_aabbs.push(bb);
    }

    acc.ensure_watertight()
        .map_err(|e| format!("pattern result failed watertight validation: {e}"))?;
    Ok(acc)
}

/// Repeats `mesh` `count` times along `step_mm` (1D linear array).
pub fn linear_pattern(
    mesh: &TriMesh,
    count: usize,
    step_mm: [f64; 3],
    centered: bool,
    merge: PatternMerge,
    opts: &BooleanOptions,
) -> Result<TriMesh, String> {
    mesh.ensure_watertight()
        .map_err(|e| format!("linear_pattern input is not watertight: {e}"))?;
    if count == 0 {
        return Err("linear_pattern count must be >= 1".to_string());
    }
    if !step_mm.iter().all(|c| c.is_finite()) {
        return Err(format!(
            "linear_pattern step_mm must be finite (got {step_mm:?})"
        ));
    }
    if count > 1 && norm3(step_mm) <= 1e-12 {
        return Err("linear_pattern step_mm must be non-zero when count > 1".to_string());
    }

    let shift_center = if centered {
        0.5 * ((count - 1) as f64)
    } else {
        0.0
    };
    let mut instances = Vec::with_capacity(count);
    for i in 0..count {
        let s = (i as f64) - shift_center;
        let offset = scale3(step_mm, s);
        let mut copy = mesh.clone();
        copy.translate(offset)?;
        instances.push(copy);
    }
    combine_pattern_instances(&instances, merge, opts)
}

/// Repeats `mesh` on a 2D `count_u × count_v` grid along `step_u_mm` and `step_v_mm`.
#[allow(clippy::too_many_arguments)]
pub fn grid_pattern(
    mesh: &TriMesh,
    count_u: usize,
    count_v: usize,
    step_u_mm: [f64; 3],
    step_v_mm: [f64; 3],
    centered: bool,
    merge: PatternMerge,
    opts: &BooleanOptions,
) -> Result<TriMesh, String> {
    mesh.ensure_watertight()
        .map_err(|e| format!("grid_pattern input is not watertight: {e}"))?;
    if count_u == 0 || count_v == 0 {
        return Err(format!(
            "grid_pattern counts must be >= 1 (got {count_u} x {count_v})"
        ));
    }
    if !step_u_mm.iter().all(|c| c.is_finite()) || !step_v_mm.iter().all(|c| c.is_finite()) {
        return Err("grid_pattern step vectors must be finite".to_string());
    }
    if count_u > 1 && norm3(step_u_mm) <= 1e-12 {
        return Err("grid_pattern step_u_mm must be non-zero when count_u > 1".to_string());
    }
    if count_v > 1 && norm3(step_v_mm) <= 1e-12 {
        return Err("grid_pattern step_v_mm must be non-zero when count_v > 1".to_string());
    }

    let su0 = if centered {
        0.5 * ((count_u - 1) as f64)
    } else {
        0.0
    };
    let sv0 = if centered {
        0.5 * ((count_v - 1) as f64)
    } else {
        0.0
    };

    let mut instances = Vec::with_capacity(count_u * count_v);
    for iu in 0..count_u {
        let fu = (iu as f64) - su0;
        for iv in 0..count_v {
            let fv = (iv as f64) - sv0;
            let offset = add3(scale3(step_u_mm, fu), scale3(step_v_mm, fv));
            let mut copy = mesh.clone();
            copy.translate(offset)?;
            instances.push(copy);
        }
    }
    combine_pattern_instances(&instances, merge, opts)
}

/// Repeats `mesh` `count` times around the axis passing through `axis_origin_mm` in direction
/// `axis_dir` over `total_angle_deg` (`0 < total_angle_deg <= 360`).
///
/// For a full circle (`total_angle_deg == 360°`), instances are evenly spaced at
/// `i * 360° / count` (`i = 0..count`, avoiding duplicate `0°`/`360°`). For a partial arc
/// (`< 360°`, `count > 1`), instances span `[0°, total_angle_deg]` inclusively at
/// `i * total_angle_deg / (count - 1)`.
pub fn circular_pattern(
    mesh: &TriMesh,
    count: usize,
    axis_origin_mm: [f64; 3],
    axis_dir: [f64; 3],
    total_angle_deg: f64,
    merge: PatternMerge,
    opts: &BooleanOptions,
) -> Result<TriMesh, String> {
    mesh.ensure_watertight()
        .map_err(|e| format!("circular_pattern input is not watertight: {e}"))?;
    if count == 0 {
        return Err("circular_pattern count must be >= 1".to_string());
    }
    if !axis_origin_mm.iter().all(|c| c.is_finite()) || !axis_dir.iter().all(|c| c.is_finite()) {
        return Err("circular_pattern axis_origin_mm and axis_dir must be finite".to_string());
    }
    if normalize3(axis_dir).is_none() {
        return Err("circular_pattern axis_dir must be non-zero".to_string());
    }
    if !total_angle_deg.is_finite() || total_angle_deg <= 0.0 || total_angle_deg > 360.0 {
        return Err(format!(
            "circular_pattern total_angle_deg must be in (0, 360] (got {total_angle_deg})"
        ));
    }

    let full_circle = (total_angle_deg - 360.0).abs() <= 1e-9;
    let step_deg = if count == 1 {
        0.0
    } else if full_circle {
        360.0 / (count as f64)
    } else {
        total_angle_deg / ((count - 1) as f64)
    };

    let to_origin =
        Transform3D::translation([-axis_origin_mm[0], -axis_origin_mm[1], -axis_origin_mm[2]])?;
    let back = Transform3D::translation(axis_origin_mm)?;

    let mut instances = Vec::with_capacity(count);
    for i in 0..count {
        let ang = (i as f64) * step_deg;
        let rot = Transform3D::rotation_axis_angle_deg(axis_dir, ang)?;
        let tf = to_origin.then(&rot).then(&back);
        instances.push(mesh.transformed(&tf)?);
    }
    combine_pattern_instances(&instances, merge, opts)
}

// ============================================================================
// Declarative Parametric Feature Tree
// ============================================================================

fn default_revolve_angle() -> ParamExpr {
    ParamExpr::Number(360.0)
}

fn default_revolve_segments() -> ParamExpr {
    ParamExpr::Number(48.0)
}

fn default_cylinder_segments_expr() -> ParamExpr {
    ParamExpr::Number(64.0)
}

fn default_sphere_lon_expr() -> ParamExpr {
    ParamExpr::Number(48.0)
}

fn default_sphere_lat_expr() -> ParamExpr {
    ParamExpr::Number(24.0)
}

fn default_torus_major_expr() -> ParamExpr {
    ParamExpr::Number(48.0)
}

fn default_torus_minor_expr() -> ParamExpr {
    ParamExpr::Number(24.0)
}

fn default_chamfer_min_angle() -> ParamExpr {
    ParamExpr::Number(30.0)
}

fn default_chamfer_tol() -> ParamExpr {
    ParamExpr::Number(1e-4)
}

fn default_axis_angle_tol() -> ParamExpr {
    ParamExpr::Number(1.0)
}

fn default_origin_expr() -> [ParamExpr; 3] {
    [
        ParamExpr::Number(0.0),
        ParamExpr::Number(0.0),
        ParamExpr::Number(0.0),
    ]
}

fn default_z_axis_expr() -> [ParamExpr; 3] {
    [
        ParamExpr::Number(0.0),
        ParamExpr::Number(0.0),
        ParamExpr::Number(1.0),
    ]
}

/// Parametric primitive solid specification for [`FeatureOp::Primitive`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "kebab-case")]
pub enum ParamPrimitive {
    Box {
        x_mm: ParamExpr,
        y_mm: ParamExpr,
        z_mm: ParamExpr,
    },
    Cylinder {
        radius_mm: ParamExpr,
        length_mm: ParamExpr,
        #[serde(default = "default_cylinder_segments_expr")]
        radial_segments: ParamExpr,
    },
    Sphere {
        radius_mm: ParamExpr,
        #[serde(default = "default_sphere_lon_expr")]
        lon_segments: ParamExpr,
        #[serde(default = "default_sphere_lat_expr")]
        lat_segments: ParamExpr,
    },
    Prism {
        sides: ParamExpr,
        circumradius_mm: ParamExpr,
        length_mm: ParamExpr,
    },
    HexPrism {
        across_flats_mm: ParamExpr,
        length_mm: ParamExpr,
    },
    Torus {
        major_radius_mm: ParamExpr,
        minor_radius_mm: ParamExpr,
        #[serde(default = "default_torus_major_expr")]
        major_segments: ParamExpr,
        #[serde(default = "default_torus_minor_expr")]
        minor_segments: ParamExpr,
    },
}

impl ParamPrimitive {
    fn eval_mesh(&self, params: &BTreeMap<String, f64>) -> Result<TriMesh, String> {
        match self {
            Self::Box { x_mm, y_mm, z_mm } => box_mesh(
                x_mm.eval_positive(params, "box.x_mm")?,
                y_mm.eval_positive(params, "box.y_mm")?,
                z_mm.eval_positive(params, "box.z_mm")?,
            ),
            Self::Cylinder {
                radius_mm,
                length_mm,
                radial_segments,
            } => cylinder_mesh(
                radius_mm.eval_positive(params, "cylinder.radius_mm")?,
                length_mm.eval_positive(params, "cylinder.length_mm")?,
                radial_segments.eval_usize(params, "cylinder.radial_segments", 3)?,
            ),
            Self::Sphere {
                radius_mm,
                lon_segments,
                lat_segments,
            } => sphere_mesh(
                radius_mm.eval_positive(params, "sphere.radius_mm")?,
                lon_segments.eval_usize(params, "sphere.lon_segments", 3)?,
                lat_segments.eval_usize(params, "sphere.lat_segments", 2)?,
            ),
            Self::Prism {
                sides,
                circumradius_mm,
                length_mm,
            } => prism_mesh(
                sides.eval_usize(params, "prism.sides", 3)?,
                circumradius_mm.eval_positive(params, "prism.circumradius_mm")?,
                length_mm.eval_positive(params, "prism.length_mm")?,
            ),
            Self::HexPrism {
                across_flats_mm,
                length_mm,
            } => hex_prism_mesh(
                across_flats_mm.eval_positive(params, "hex_prism.across_flats_mm")?,
                length_mm.eval_positive(params, "hex_prism.length_mm")?,
            ),
            Self::Torus {
                major_radius_mm,
                minor_radius_mm,
                major_segments,
                minor_segments,
            } => torus_mesh(
                major_radius_mm.eval_positive(params, "torus.major_radius_mm")?,
                minor_radius_mm.eval_positive(params, "torus.minor_radius_mm")?,
                major_segments.eval_usize(params, "torus.major_segments", 3)?,
                minor_segments.eval_usize(params, "torus.minor_segments", 3)?,
            ),
        }
    }
}

/// Parametric 3D affine transformation step for [`TransformFeatureOp`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ParamTransformOp {
    Translate {
        offset_mm: [ParamExpr; 3],
    },
    RotateEulerDeg {
        angles_deg: [ParamExpr; 3],
    },
    RotateAxisAngleDeg {
        axis: [ParamExpr; 3],
        angle_deg: ParamExpr,
    },
    Scale {
        factors: [ParamExpr; 3],
    },
    UniformScale {
        factor: ParamExpr,
    },
    Mirror {
        plane_point_mm: Box<[ParamExpr; 3]>,
        plane_normal: Box<[ParamExpr; 3]>,
    },
}

impl ParamTransformOp {
    fn to_transform_op(&self, params: &BTreeMap<String, f64>) -> Result<TransformOp, String> {
        match self {
            Self::Translate { offset_mm } => Ok(TransformOp::Translate {
                offset_mm: eval_vec3(offset_mm, params, "translate.offset_mm")?,
            }),
            Self::RotateEulerDeg { angles_deg } => Ok(TransformOp::RotateEulerDeg {
                angles_deg: eval_vec3(angles_deg, params, "rotate_euler_deg.angles_deg")?,
            }),
            Self::RotateAxisAngleDeg { axis, angle_deg } => Ok(TransformOp::RotateAxisAngleDeg {
                axis: eval_vec3(axis, params, "rotate_axis_angle_deg.axis")?,
                angle_deg: angle_deg.eval(params, "rotate_axis_angle_deg.angle_deg")?,
            }),
            Self::Scale { factors } => Ok(TransformOp::Scale {
                factors: eval_vec3(factors, params, "scale.factors")?,
            }),
            Self::UniformScale { factor } => Ok(TransformOp::UniformScale {
                factor: factor.eval(params, "uniform_scale.factor")?,
            }),
            Self::Mirror {
                plane_point_mm,
                plane_normal,
            } => Ok(TransformOp::Mirror {
                plane_point_mm: eval_vec3(plane_point_mm, params, "mirror.plane_point_mm")?,
                plane_normal: eval_vec3(plane_normal, params, "mirror.plane_normal")?,
            }),
        }
    }
}

/// Parametric planar chamfer selector payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaneSelector {
    pub point_mm: [ParamExpr; 3],
    pub normal: [ParamExpr; 3],
    #[serde(default = "default_chamfer_tol")]
    pub tol_mm: ParamExpr,
}

/// Parametric bounding-box chamfer selector payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundsBoxSelector {
    pub min_mm: [ParamExpr; 3],
    pub max_mm: [ParamExpr; 3],
}

/// Parametric edge selection predicate for [`ChamferOp`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum ParamChamferSelection {
    #[default]
    AllConvex,
    Top {
        #[serde(default = "default_chamfer_tol")]
        tol_mm: ParamExpr,
    },
    Bottom {
        #[serde(default = "default_chamfer_tol")]
        tol_mm: ParamExpr,
    },
    AxisAligned {
        axis: Axis3,
        #[serde(default = "default_axis_angle_tol")]
        angle_tol_deg: ParamExpr,
    },
    Plane(Box<PlaneSelector>),
    BoundsBox(Box<BoundsBoxSelector>),
}

impl ParamChamferSelection {
    fn eval(&self, params: &BTreeMap<String, f64>) -> Result<ChamferSelection, String> {
        match self {
            Self::AllConvex => Ok(ChamferSelection::AllConvex),
            Self::Top { tol_mm } => Ok(ChamferSelection::Top {
                tol_mm: tol_mm.eval_positive(params, "chamfer.selection.tol_mm")?,
            }),
            Self::Bottom { tol_mm } => Ok(ChamferSelection::Bottom {
                tol_mm: tol_mm.eval_positive(params, "chamfer.selection.tol_mm")?,
            }),
            Self::AxisAligned {
                axis,
                angle_tol_deg,
            } => Ok(ChamferSelection::AxisAligned {
                axis: *axis,
                angle_tol_deg: angle_tol_deg
                    .eval_positive(params, "chamfer.selection.angle_tol_deg")?,
            }),
            Self::Plane(sel) => Ok(ChamferSelection::Plane {
                point_mm: eval_vec3(&sel.point_mm, params, "chamfer.selection.point_mm")?,
                normal: eval_vec3(&sel.normal, params, "chamfer.selection.normal")?,
                tol_mm: sel
                    .tol_mm
                    .eval_positive(params, "chamfer.selection.tol_mm")?,
            }),
            Self::BoundsBox(sel) => Ok(ChamferSelection::BoundsBox {
                min_mm: eval_vec3(&sel.min_mm, params, "chamfer.selection.min_mm")?,
                max_mm: eval_vec3(&sel.max_mm, params, "chamfer.selection.max_mm")?,
            }),
        }
    }
}

/// Feature payload for creating a parametric primitive solid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrimitiveFeatureOp {
    pub primitive: ParamPrimitive,
}

/// Feature payload for extruding a 2D sketch profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtrudeOp {
    pub sketch: Sketch2D,
    pub depth_mm: ParamExpr,
    #[serde(default)]
    pub centered: bool,
}

/// Feature payload for revolving a 2D `(r, z)` sketch profile around an axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevolveOp {
    pub sketch: Sketch2D,
    #[serde(default = "default_revolve_angle")]
    pub angle_deg: ParamExpr,
    #[serde(default = "default_revolve_segments")]
    pub segments: ParamExpr,
    #[serde(default)]
    pub axis: Axis3,
}

/// Feature payload for transforming a previous feature's solid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformFeatureOp {
    pub target: String,
    pub ops: Vec<ParamTransformOp>,
}

/// Feature payload for combining two previous features via CSG boolean.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BooleanFeatureOp {
    pub op: BooleanOp,
    pub left: String,
    pub right: String,
}

/// Feature payload for chamfering selected convex sharp edges of a previous feature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChamferOp {
    pub target: String,
    pub distance_mm: ParamExpr,
    #[serde(default)]
    pub selection: ParamChamferSelection,
    #[serde(default = "default_chamfer_min_angle")]
    pub min_angle_deg: ParamExpr,
}

/// Feature payload for a 1D linear array pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinearPatternOp {
    pub target: String,
    pub count: ParamExpr,
    pub step_mm: [ParamExpr; 3],
    #[serde(default)]
    pub centered: bool,
    #[serde(default)]
    pub merge: PatternMerge,
}

/// Feature payload for a 2D rectangular grid pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridPatternOp {
    pub target: String,
    pub count_u: ParamExpr,
    pub count_v: ParamExpr,
    pub step_u_mm: [ParamExpr; 3],
    pub step_v_mm: [ParamExpr; 3],
    #[serde(default)]
    pub centered: bool,
    #[serde(default)]
    pub merge: PatternMerge,
}

/// Feature payload for a circular (polar) rotational pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircularPatternOp {
    pub target: String,
    pub count: ParamExpr,
    #[serde(default = "default_origin_expr")]
    pub axis_origin_mm: [ParamExpr; 3],
    #[serde(default = "default_z_axis_expr")]
    pub axis_dir: [ParamExpr; 3],
    #[serde(default = "default_revolve_angle")]
    pub total_angle_deg: ParamExpr,
    #[serde(default)]
    pub merge: PatternMerge,
}

/// One operation in a parametric CAD [`FeatureTree`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FeatureOp {
    Primitive(Box<PrimitiveFeatureOp>),
    Extrude(Box<ExtrudeOp>),
    Revolve(Box<RevolveOp>),
    Transform(Box<TransformFeatureOp>),
    Boolean(Box<BooleanFeatureOp>),
    Chamfer(Box<ChamferOp>),
    LinearPattern(Box<LinearPatternOp>),
    GridPattern(Box<GridPatternOp>),
    CircularPattern(Box<CircularPatternOp>),
}

impl FeatureOp {
    fn kind_name(&self) -> &'static str {
        match self {
            Self::Primitive(_) => "primitive",
            Self::Extrude(_) => "extrude",
            Self::Revolve(_) => "revolve",
            Self::Transform(_) => "transform",
            Self::Boolean(_) => "boolean",
            Self::Chamfer(_) => "chamfer",
            Self::LinearPattern(_) => "linear-pattern",
            Self::GridPattern(_) => "grid-pattern",
            Self::CircularPattern(_) => "circular-pattern",
        }
    }

    fn referenced_targets(&self) -> Vec<&str> {
        match self {
            Self::Primitive(_) | Self::Extrude(_) | Self::Revolve(_) => Vec::new(),
            Self::Transform(op) => vec![op.target.as_str()],
            Self::Boolean(op) => vec![op.left.as_str(), op.right.as_str()],
            Self::Chamfer(op) => vec![op.target.as_str()],
            Self::LinearPattern(op) => vec![op.target.as_str()],
            Self::GridPattern(op) => vec![op.target.as_str()],
            Self::CircularPattern(op) => vec![op.target.as_str()],
        }
    }
}

/// Named, optionally suppressible step in a [`FeatureTree`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureStep {
    pub id: String,
    #[serde(default)]
    pub suppressed: bool,
    pub op: FeatureOp,
}

impl FeatureStep {
    pub fn new(id: impl Into<String>, op: FeatureOp) -> Self {
        Self {
            id: id.into(),
            suppressed: false,
            op,
        }
    }

    pub fn primitive(id: impl Into<String>, primitive: ParamPrimitive) -> Self {
        Self::new(
            id,
            FeatureOp::Primitive(Box::new(PrimitiveFeatureOp { primitive })),
        )
    }

    pub fn extrude(
        id: impl Into<String>,
        sketch: Sketch2D,
        depth_mm: impl Into<ParamExpr>,
        centered: bool,
    ) -> Self {
        Self::new(
            id,
            FeatureOp::Extrude(Box::new(ExtrudeOp {
                sketch,
                depth_mm: depth_mm.into(),
                centered,
            })),
        )
    }

    pub fn revolve(
        id: impl Into<String>,
        sketch: Sketch2D,
        angle_deg: impl Into<ParamExpr>,
        segments: impl Into<ParamExpr>,
        axis: Axis3,
    ) -> Self {
        Self::new(
            id,
            FeatureOp::Revolve(Box::new(RevolveOp {
                sketch,
                angle_deg: angle_deg.into(),
                segments: segments.into(),
                axis,
            })),
        )
    }

    pub fn transform(
        id: impl Into<String>,
        target: impl Into<String>,
        ops: Vec<ParamTransformOp>,
    ) -> Self {
        Self::new(
            id,
            FeatureOp::Transform(Box::new(TransformFeatureOp {
                target: target.into(),
                ops,
            })),
        )
    }

    pub fn boolean(
        id: impl Into<String>,
        op: BooleanOp,
        left: impl Into<String>,
        right: impl Into<String>,
    ) -> Self {
        Self::new(
            id,
            FeatureOp::Boolean(Box::new(BooleanFeatureOp {
                op,
                left: left.into(),
                right: right.into(),
            })),
        )
    }

    pub fn chamfer(
        id: impl Into<String>,
        target: impl Into<String>,
        distance_mm: impl Into<ParamExpr>,
        selection: ParamChamferSelection,
    ) -> Self {
        Self::new(
            id,
            FeatureOp::Chamfer(Box::new(ChamferOp {
                target: target.into(),
                distance_mm: distance_mm.into(),
                selection,
                min_angle_deg: default_chamfer_min_angle(),
            })),
        )
    }

    pub fn linear_pattern(
        id: impl Into<String>,
        target: impl Into<String>,
        count: impl Into<ParamExpr>,
        step_mm: [ParamExpr; 3],
        centered: bool,
        merge: PatternMerge,
    ) -> Self {
        Self::new(
            id,
            FeatureOp::LinearPattern(Box::new(LinearPatternOp {
                target: target.into(),
                count: count.into(),
                step_mm,
                centered,
                merge,
            })),
        )
    }

    pub fn grid_pattern(id: impl Into<String>, op: GridPatternOp) -> Self {
        Self::new(id, FeatureOp::GridPattern(Box::new(op)))
    }

    pub fn circular_pattern(id: impl Into<String>, op: CircularPatternOp) -> Self {
        Self::new(id, FeatureOp::CircularPattern(Box::new(op)))
    }
}

/// Summary report recorded for each evaluated feature step during [`FeatureTree::rebuild`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureStepReport {
    pub id: String,
    pub kind: String,
    pub suppressed: bool,
    pub is_empty: bool,
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub volume_mm3: f64,
    pub surface_area_mm2: f64,
    pub euler_characteristic: i64,
    pub connected_components: usize,
}

/// Output of evaluating a parametric [`FeatureTree`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureTreeBuild {
    pub resolved_parameters: BTreeMap<String, f64>,
    pub output_id: String,
    pub mesh: TriMesh,
    pub validation: MeshValidation,
    pub step_reports: Vec<FeatureStepReport>,
    pub intermediates: BTreeMap<String, TriMesh>,
}

/// Versioned parametric CAD feature-tree document (`.dfcad_tree.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureTree {
    pub schema_version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, ParameterDef>,
    pub features: Vec<FeatureStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_feature: Option<String>,
}

impl FeatureTree {
    /// Creates an empty feature tree with the current schema version.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema_version: CAD_FEATURE_TREE_SCHEMA_VERSION.to_string(),
            name: name.into(),
            description: String::new(),
            parameters: BTreeMap::new(),
            features: Vec::new(),
            output_feature: None,
        }
    }

    /// Toggles suppression of a feature step by `id`.
    pub fn set_suppressed(&mut self, feature_id: &str, suppressed: bool) -> Result<(), String> {
        let step = self
            .features
            .iter_mut()
            .find(|s| s.id == feature_id)
            .ok_or_else(|| format!("unknown feature id '{feature_id}'"))?;
        step.suppressed = suppressed;
        Ok(())
    }

    /// Validates schema version, unique non-empty IDs, strict topological reference order (no
    /// forward/self/unknown references), and `output_feature` presence.
    pub fn validate_structure(&self) -> Result<(), String> {
        if self.schema_version != CAD_FEATURE_TREE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported CAD feature tree schema_version '{}' (expected '{CAD_FEATURE_TREE_SCHEMA_VERSION}')",
                self.schema_version
            ));
        }
        if self.features.is_empty() {
            return Err("feature tree defines zero feature steps".to_string());
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for (idx, step) in self.features.iter().enumerate() {
            let trimmed = step.id.trim();
            if trimmed.is_empty() {
                return Err(format!("feature[{idx}] has empty id"));
            }
            if !seen.insert(trimmed) {
                return Err(format!("duplicate feature id '{trimmed}' at index {idx}"));
            }
            for target in step.op.referenced_targets() {
                if target == trimmed {
                    return Err(format!("feature '{trimmed}' cannot reference itself"));
                }
                if !seen.contains(target) {
                    return Err(format!(
                        "feature '{trimmed}' references unknown or forward feature '{target}'"
                    ));
                }
            }
        }
        if let Some(out_id) = &self.output_feature {
            if !seen.contains(out_id.as_str()) {
                return Err(format!(
                    "output_feature '{out_id}' does not match any feature id"
                ));
            }
        }
        Ok(())
    }

    /// Evaluates all parameters and regenerates every feature in order with default options.
    pub fn rebuild(&self) -> Result<FeatureTreeBuild, String> {
        self.rebuild_with_options(&BTreeMap::new(), &BooleanOptions::default())
    }

    /// Rebuilds the feature tree after overriding one or more parameters (re-evaluating all
    /// dependent parameter expressions cleanly).
    pub fn rebuild_with_overrides(
        &self,
        overrides: &BTreeMap<String, f64>,
    ) -> Result<FeatureTreeBuild, String> {
        self.rebuild_with_options(overrides, &BooleanOptions::default())
    }

    /// Rebuilds the feature tree with parameter overrides and explicit [`BooleanOptions`].
    pub fn rebuild_with_options(
        &self,
        overrides: &BTreeMap<String, f64>,
        opts: &BooleanOptions,
    ) -> Result<FeatureTreeBuild, String> {
        self.validate_structure()?;

        let mut effective_defs = self.parameters.clone();
        for (key, &val) in overrides {
            if !val.is_finite() {
                return Err(format!(
                    "parameter override '{key}' must be finite (got {val})"
                ));
            }
            let entry = effective_defs
                .entry(key.clone())
                .or_insert_with(|| ParameterDef {
                    expr: val.to_string(),
                    unit: String::new(),
                    description: String::new(),
                });
            entry.expr = val.to_string();
        }
        let resolved_parameters = resolve_parameters(&effective_defs)?;

        let mut intermediates: BTreeMap<String, TriMesh> = BTreeMap::new();
        let mut step_reports: Vec<FeatureStepReport> = Vec::with_capacity(self.features.len());

        for step in &self.features {
            let mesh = if step.suppressed {
                evaluate_suppressed_step(step, &intermediates)?
            } else {
                evaluate_active_step(step, &resolved_parameters, &intermediates, opts)
                    .map_err(|e| format!("feature '{}' ({}): {e}", step.id, step.op.kind_name()))?
            };

            let report = if mesh.is_empty() {
                FeatureStepReport {
                    id: step.id.clone(),
                    kind: step.op.kind_name().to_string(),
                    suppressed: step.suppressed,
                    is_empty: true,
                    vertex_count: 0,
                    triangle_count: 0,
                    volume_mm3: 0.0,
                    surface_area_mm2: 0.0,
                    euler_characteristic: 0,
                    connected_components: 0,
                }
            } else {
                let v = mesh
                    .ensure_watertight()
                    .map_err(|e| format!("feature '{}' output is not watertight: {e}", step.id))?;
                FeatureStepReport {
                    id: step.id.clone(),
                    kind: step.op.kind_name().to_string(),
                    suppressed: step.suppressed,
                    is_empty: false,
                    vertex_count: v.vertex_count,
                    triangle_count: v.triangle_count,
                    volume_mm3: v.signed_volume_mm3,
                    surface_area_mm2: v.surface_area_mm2,
                    euler_characteristic: v.euler_characteristic,
                    connected_components: v.connected_components,
                }
            };

            intermediates.insert(step.id.clone(), mesh);
            step_reports.push(report);
        }

        let output_id = self
            .output_feature
            .clone()
            .unwrap_or_else(|| self.features[self.features.len() - 1].id.clone());
        let mesh = intermediates
            .get(&output_id)
            .cloned()
            .ok_or_else(|| format!("missing output feature '{output_id}'"))?;
        if mesh.is_empty() {
            return Err(format!(
                "output feature '{output_id}' evaluated to an empty solid"
            ));
        }
        let validation = mesh
            .ensure_watertight()
            .map_err(|e| format!("output feature '{output_id}' is not watertight: {e}"))?;

        Ok(FeatureTreeBuild {
            resolved_parameters,
            output_id,
            mesh,
            validation,
            step_reports,
            intermediates,
        })
    }
}

fn fetch_target<'a>(
    intermediates: &'a BTreeMap<String, TriMesh>,
    id: &str,
) -> Result<&'a TriMesh, String> {
    intermediates
        .get(id)
        .ok_or_else(|| format!("missing evaluated target feature '{id}'"))
}

fn evaluate_suppressed_step(
    step: &FeatureStep,
    intermediates: &BTreeMap<String, TriMesh>,
) -> Result<TriMesh, String> {
    match &step.op {
        // Suppressed generators evaluate to the canonical empty set so downstream booleans degrade cleanly.
        FeatureOp::Primitive(_) | FeatureOp::Extrude(_) | FeatureOp::Revolve(_) => {
            Ok(TriMesh::default())
        }
        // Suppressed modifiers pass their primary target solid through unchanged.
        FeatureOp::Transform(op) => Ok(fetch_target(intermediates, &op.target)?.clone()),
        FeatureOp::Chamfer(op) => Ok(fetch_target(intermediates, &op.target)?.clone()),
        FeatureOp::LinearPattern(op) => Ok(fetch_target(intermediates, &op.target)?.clone()),
        FeatureOp::GridPattern(op) => Ok(fetch_target(intermediates, &op.target)?.clone()),
        FeatureOp::CircularPattern(op) => Ok(fetch_target(intermediates, &op.target)?.clone()),
        // Suppressed boolean passes its left operand through unchanged.
        FeatureOp::Boolean(op) => Ok(fetch_target(intermediates, &op.left)?.clone()),
    }
}

fn evaluate_active_step(
    step: &FeatureStep,
    params: &BTreeMap<String, f64>,
    intermediates: &BTreeMap<String, TriMesh>,
    opts: &BooleanOptions,
) -> Result<TriMesh, String> {
    match &step.op {
        FeatureOp::Primitive(op) => op.primitive.eval_mesh(params),
        FeatureOp::Extrude(op) => {
            let (outer, holes) = op.sketch.eval_loops(params, "extrude.sketch")?;
            let depth = op.depth_mm.eval_positive(params, "extrude.depth_mm")?;
            extrude_polygon(&outer, &holes, depth, op.sketch.plane, op.centered)
        }
        FeatureOp::Revolve(op) => {
            let (outer, holes) = op.sketch.eval_loops(params, "revolve.sketch")?;
            let angle = op.angle_deg.eval_positive(params, "revolve.angle_deg")?;
            let segs = op.segments.eval_usize(params, "revolve.segments", 1)?;
            revolve_polygon(&outer, &holes, angle, segs, op.axis)
        }
        FeatureOp::Transform(op) => {
            let mut mesh = fetch_target(intermediates, &op.target)?.clone();
            if !op.ops.is_empty() && !mesh.is_empty() {
                let resolved_ops: Vec<TransformOp> = op
                    .ops
                    .iter()
                    .map(|t| t.to_transform_op(params))
                    .collect::<Result<_, _>>()?;
                let tf = compose_ops(&resolved_ops)?;
                mesh.transform(&tf)?;
            }
            Ok(mesh)
        }
        FeatureOp::Boolean(op) => {
            let left = fetch_target(intermediates, &op.left)?;
            let right = fetch_target(intermediates, &op.right)?;
            mesh_boolean_with_options(left, right, op.op, opts)
        }
        FeatureOp::Chamfer(op) => {
            let target = fetch_target(intermediates, &op.target)?;
            if target.is_empty() {
                return Ok(TriMesh::default());
            }
            let dist = op
                .distance_mm
                .eval_positive(params, "chamfer.distance_mm")?;
            let sel = op.selection.eval(params)?;
            let min_ang = op
                .min_angle_deg
                .eval_positive(params, "chamfer.min_angle_deg")?;
            chamfer_mesh(target, dist, &sel, min_ang, opts)
        }
        FeatureOp::LinearPattern(op) => {
            let target = fetch_target(intermediates, &op.target)?;
            if target.is_empty() {
                return Ok(TriMesh::default());
            }
            let count = op.count.eval_usize(params, "linear_pattern.count", 1)?;
            let step_mm = eval_vec3(&op.step_mm, params, "linear_pattern.step_mm")?;
            linear_pattern(target, count, step_mm, op.centered, op.merge, opts)
        }
        FeatureOp::GridPattern(op) => {
            let target = fetch_target(intermediates, &op.target)?;
            if target.is_empty() {
                return Ok(TriMesh::default());
            }
            let count_u = op.count_u.eval_usize(params, "grid_pattern.count_u", 1)?;
            let count_v = op.count_v.eval_usize(params, "grid_pattern.count_v", 1)?;
            let step_u = eval_vec3(&op.step_u_mm, params, "grid_pattern.step_u_mm")?;
            let step_v = eval_vec3(&op.step_v_mm, params, "grid_pattern.step_v_mm")?;
            grid_pattern(
                target,
                count_u,
                count_v,
                step_u,
                step_v,
                op.centered,
                op.merge,
                opts,
            )
        }
        FeatureOp::CircularPattern(op) => {
            let target = fetch_target(intermediates, &op.target)?;
            if target.is_empty() {
                return Ok(TriMesh::default());
            }
            let count = op.count.eval_usize(params, "circular_pattern.count", 1)?;
            let origin = eval_vec3(
                &op.axis_origin_mm,
                params,
                "circular_pattern.axis_origin_mm",
            )?;
            let axis_dir = eval_vec3(&op.axis_dir, params, "circular_pattern.axis_dir")?;
            let total_angle = op
                .total_angle_deg
                .eval_positive(params, "circular_pattern.total_angle_deg")?;
            circular_pattern(target, count, origin, axis_dir, total_angle, op.merge, opts)
        }
    }
}

/// Exact analytical area `[mm^2]` of a validated 2D polygon loop (with optional holes).
pub fn sketch_area_mm2(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) -> Result<f64, String> {
    let sk = validate_and_triangulate_2d(outer, holes)?;
    Ok(sk.net_area)
}

/// Exact polygonal volume `[mm^3]` of a full 360° revolved `segments`-sided ring annulus
/// `r ∈ [r_in, r_out]`, height `height_mm` (`0.5 * N * (r_out^2 - r_in^2) * sin(2π/N) * height`).
pub fn regular_ring_revolve_volume_mm3(
    r_in_mm: f64,
    r_out_mm: f64,
    height_mm: f64,
    segments: usize,
) -> Result<f64, String> {
    if !r_in_mm.is_finite()
        || !r_out_mm.is_finite()
        || !height_mm.is_finite()
        || r_in_mm < 0.0
        || r_out_mm <= r_in_mm
        || height_mm <= 0.0
    {
        return Err("invalid ring dimensions".to_string());
    }
    if segments < 3 {
        return Err(format!("segments must be >= 3 (got {segments})"));
    }
    let n = segments as f64;
    Ok(0.5 * n * (r_out_mm * r_out_mm - r_in_mm * r_in_mm) * (TAU / n).sin() * height_mm)
}
