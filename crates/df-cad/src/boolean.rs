//! Watertight 3D triangle-mesh CSG boolean operations (`Union`, `Difference`, `Intersection`),
//! generalized winding-number point-in-solid classification, and composable [`CsgNode`] trees.
//!
//! Algorithm overview (surface corefinement):
//! 1. Validate both input meshes are closed, outward-oriented 2-manifold solids (or empty set `∅`).
//! 2. Collect candidate intersecting triangle pairs using a deterministic 3D spatial grid over the
//!    shared bounding-box overlap.
//! 3. Compute exact triangle-triangle intersections (both transverse edge-plane sections and
//!    coplanar Sutherland-Hodgman polygon overlaps) into a proximity-welded global vertex pool.
//! 4. Propagate global vertex splits identically across every original mesh edge and intersection
//!    segment (eliminating T-junctions across shared edges and seams), and split any 2D crossing
//!    constraint segments inside coplanar faces.
//! 5. Retriangulate every affected triangle in its local orthonormal 2D plane via constrained
//!    triangulation (boundary-chain splitting, interior point insertion, Anglada cavity
//!    re-triangulation with quality-ranked ear clipping, and non-constrained Lawson edge flips).
//! 6. Classify sub-triangles via exact coplanar matching and non-barrier patch flood-fill with the
//!    Van Oosterom-Strackee solid-angle generalized winding number.
//! 7. Select and orient sub-triangles according to the exact CSG truth table, compact vertices,
//!    and validate watertightness of non-empty results.

use crate::mesh::{cross3, dist2_3, dot3, lerp3, norm3, scale3, sub3, TriMesh};
use crate::primitives::Primitive;
use crate::transform::{compose_ops, TransformOp};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f64::consts::PI;

/// Schema version identifier for standalone `.dfcad.json` CSG model files.
pub const CAD_CSG_SCHEMA_VERSION: &str = "detforge.studio.cad-csg/v1";

/// Set-theoretic 3D CSG boolean operation on watertight solid meshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BooleanOp {
    /// Set union `A ∪ B`.
    Union,
    /// Set difference `A \ B` (subtracts `B` from `A`).
    Difference,
    /// Set intersection `A ∩ B`.
    Intersection,
}

/// Configuration options for [`mesh_boolean_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BooleanOptions {
    /// Optional explicit vertex welding & coplanarity tolerance `[mm]`.
    /// When `None`, derived automatically from the combined scene diagonal and shortest input edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weld_tol_mm: Option<f64>,
    /// When `true` (default), verifies that any non-empty boolean output satisfies
    /// [`TriMesh::ensure_watertight`] before returning `Ok`.
    #[serde(default = "default_validate_output")]
    pub validate_output: bool,
}

fn default_validate_output() -> bool {
    true
}

impl Default for BooleanOptions {
    fn default() -> Self {
        Self {
            weld_tol_mm: None,
            validate_output: true,
        }
    }
}

/// Composable 3D CSG expression tree built from primitives, transforms, and boolean operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "kebab-case")]
pub enum CsgNode {
    /// Leaf solid generated from a parametric [`Primitive`].
    Primitive { primitive: Primitive },
    /// Applies a sequence of [`TransformOp`]s in slice order to `child`.
    Transform {
        ops: Vec<TransformOp>,
        child: Box<CsgNode>,
    },
    /// Combines `left` and `right` with a CSG [`BooleanOp`].
    Boolean {
        op: BooleanOp,
        left: Box<CsgNode>,
        right: Box<CsgNode>,
    },
}

impl CsgNode {
    /// Creates a leaf node from a [`Primitive`].
    pub fn primitive(primitive: Primitive) -> Self {
        Self::Primitive { primitive }
    }

    /// Wraps `child` in a sequence of [`TransformOp`]s.
    pub fn transform(ops: Vec<TransformOp>, child: CsgNode) -> Self {
        Self::Transform {
            ops,
            child: Box::new(child),
        }
    }

    /// Creates a union (`left ∪ right`) node.
    pub fn union(left: CsgNode, right: CsgNode) -> Self {
        Self::Boolean {
            op: BooleanOp::Union,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    /// Creates a difference (`left \ right`) node.
    pub fn difference(left: CsgNode, right: CsgNode) -> Self {
        Self::Boolean {
            op: BooleanOp::Difference,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    /// Creates an intersection (`left ∩ right`) node.
    pub fn intersection(left: CsgNode, right: CsgNode) -> Self {
        Self::Boolean {
            op: BooleanOp::Intersection,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    /// Evaluates the CSG tree into a [`TriMesh`] using default [`BooleanOptions`].
    pub fn eval(&self) -> Result<TriMesh, String> {
        self.eval_with_options(&BooleanOptions::default())
    }

    /// Evaluates the CSG tree into a [`TriMesh`] using explicit [`BooleanOptions`].
    pub fn eval_with_options(&self, opts: &BooleanOptions) -> Result<TriMesh, String> {
        match self {
            CsgNode::Primitive { primitive } => primitive.to_mesh(),
            CsgNode::Transform { ops, child } => {
                let mut mesh = child.eval_with_options(opts)?;
                if !ops.is_empty() {
                    let tf = compose_ops(ops)?;
                    if !mesh.is_empty() {
                        mesh.transform(&tf)?;
                    }
                }
                Ok(mesh)
            }
            CsgNode::Boolean { op, left, right } => {
                let a = left.eval_with_options(opts)?;
                let b = right.eval_with_options(opts)?;
                mesh_boolean_with_options(&a, &b, *op, opts)
            }
        }
    }
}

/// Standalone versioned `.dfcad.json` CSG model document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CadCsgFile {
    pub schema_version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub root: CsgNode,
}

impl CadCsgFile {
    /// Validates the schema version and evaluates `root` into a [`TriMesh`].
    pub fn eval(&self) -> Result<TriMesh, String> {
        if self.schema_version != CAD_CSG_SCHEMA_VERSION {
            return Err(format!(
                "unsupported CAD CSG schema_version '{}' (expected '{CAD_CSG_SCHEMA_VERSION}')",
                self.schema_version
            ));
        }
        self.root.eval()
    }
}

/// Computes the exact Van Oosterom-Strackee generalized winding number of `mesh` at `point`.
///
/// For a closed outward-oriented 2-manifold mesh, returns `+1.0` for points strictly inside,
/// `0.0` for points strictly outside, and `0.0` inside hollow inward-oriented cavities.
pub fn point_winding_number(mesh: &TriMesh, point: [f64; 3]) -> f64 {
    if !point.iter().all(|x| x.is_finite()) || mesh.triangles.is_empty() {
        return 0.0;
    }
    winding_number_indexed(&mesh.vertices, &mesh.triangles, point)
}

/// Returns `true` when `point` lies inside the closed solid bounded by `mesh`
/// (`point_winding_number(mesh, point) > 0.5`).
pub fn mesh_contains_point(mesh: &TriMesh, point: [f64; 3]) -> bool {
    let (bmin, bmax) = mesh.bounds_mm();
    if mesh.triangles.is_empty()
        || !point.iter().all(|x| x.is_finite())
        || point[0] < bmin[0]
        || point[0] > bmax[0]
        || point[1] < bmin[1]
        || point[1] > bmax[1]
        || point[2] < bmin[2]
        || point[2] > bmax[2]
    {
        return false;
    }
    point_winding_number(mesh, point) > 0.5
}

/// Computes the CSG boolean `a op b` with default [`BooleanOptions`].
pub fn mesh_boolean(a: &TriMesh, b: &TriMesh, op: BooleanOp) -> Result<TriMesh, String> {
    mesh_boolean_with_options(a, b, op, &BooleanOptions::default())
}

/// Computes the CSG union `a ∪ b`.
pub fn mesh_union(a: &TriMesh, b: &TriMesh) -> Result<TriMesh, String> {
    mesh_boolean(a, b, BooleanOp::Union)
}

/// Computes the CSG difference `a \ b`.
pub fn mesh_difference(a: &TriMesh, b: &TriMesh) -> Result<TriMesh, String> {
    mesh_boolean(a, b, BooleanOp::Difference)
}

/// Computes the CSG intersection `a ∩ b`.
pub fn mesh_intersection(a: &TriMesh, b: &TriMesh) -> Result<TriMesh, String> {
    mesh_boolean(a, b, BooleanOp::Intersection)
}

/// Computes the CSG boolean `a op b` with explicit [`BooleanOptions`].
///
/// Both operands must be watertight outward-oriented 2-manifold meshes (or the canonical empty set
/// `TriMesh::default()` with zero vertices and zero triangles). Returns an empty [`TriMesh`] when
/// the resulting solid has zero volume (e.g., intersection of disjoint solids or `A \ A`).
pub fn mesh_boolean_with_options(
    a: &TriMesh,
    b: &TriMesh,
    op: BooleanOp,
    opts: &BooleanOptions,
) -> Result<TriMesh, String> {
    if let Some(tol) = opts.weld_tol_mm {
        if !tol.is_finite() || tol <= 0.0 {
            return Err(format!("weld_tol_mm must be finite and > 0 (got {tol})"));
        }
    }

    let a_empty = a.triangles.is_empty() && a.vertices.is_empty();
    let b_empty = b.triangles.is_empty() && b.vertices.is_empty();

    if !a_empty {
        a.ensure_watertight()
            .map_err(|e| format!("left operand is not watertight: {e}"))?;
    }
    if !b_empty {
        b.ensure_watertight()
            .map_err(|e| format!("right operand is not watertight: {e}"))?;
    }

    if a_empty || b_empty {
        return Ok(match (op, a_empty, b_empty) {
            (BooleanOp::Union, true, true) => TriMesh::default(),
            (BooleanOp::Union, true, false) => b.clone(),
            (BooleanOp::Union, false, true) => a.clone(),
            (BooleanOp::Difference, true, _) => TriMesh::default(),
            (BooleanOp::Difference, false, true) => a.clone(),
            (BooleanOp::Intersection, _, _) => TriMesh::default(),
            _ => TriMesh::default(),
        });
    }

    let weld_tol = resolve_weld_tol(a, b, opts.weld_tol_mm)?;
    let eps_plane = weld_tol;
    let eps_edge = weld_tol;

    // 1. Build global vertex pool: keep A's original vertices intact, weld B's vertices only
    //    against A so neither input mesh can self-collapse.
    let mut pool = VertexPool::new(weld_tol);
    let n_a_orig = a.vertices.len();
    for &v in &a.vertices {
        pool.push_raw(v);
    }
    let tris_a: Vec<[usize; 3]> = a.triangles.clone();

    let mut b_vert_map = Vec::with_capacity(b.vertices.len());
    for &v in &b.vertices {
        b_vert_map.push(pool.push_mesh_b_vertex(v, n_a_orig));
    }
    let tris_b: Vec<[usize; 3]> = b
        .triangles
        .iter()
        .map(|&[i0, i1, i2]| [b_vert_map[i0], b_vert_map[i1], b_vert_map[i2]])
        .collect();

    let normals_a = compute_unit_normals(&pool.verts, &tris_a)?;
    let normals_b = compute_unit_normals(&pool.verts, &tris_b)?;
    let aabbs_a = compute_tri_aabbs(&pool.verts, &tris_a);
    let aabbs_b = compute_tri_aabbs(&pool.verts, &tris_b);

    // 2. Find overlapping triangle pairs and compute intersections.
    let pairs = collect_overlapping_pairs(&aabbs_a, &aabbs_b, 2.0 * eps_plane);

    let mut state = CorefineState {
        pool,
        tris_a,
        tris_b,
        normals_a,
        normals_b,
        aabbs_a,
        aabbs_b,
        face_pts_a: vec![BTreeSet::new(); a.triangles.len()],
        face_segs_a: vec![BTreeSet::new(); a.triangles.len()],
        face_pts_b: vec![BTreeSet::new(); b.triangles.len()],
        face_segs_b: vec![BTreeSet::new(); b.triangles.len()],
        edge_face_cache: BTreeMap::new(),
        weld_tol,
        eps_plane,
        eps_edge,
    };

    for (ia, ib) in pairs {
        state.intersect_triangle_pair(ia, ib);
    }

    // 3. Global point-on-segment splitting & 2D interior crossing resolution.
    state.propagate_splits_and_crossings();

    // 4. Retriangulate affected faces of A and B in their local 2D planes.
    let sub_a = state.triangulate_mesh_faces(true)?;
    let sub_b = state.triangulate_mesh_faces(false)?;

    // Collect global seam/barrier edges from all final split constraint segments.
    let mut seam_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for segs in state.face_segs_a.iter().chain(state.face_segs_b.iter()) {
        for &e in segs {
            seam_edges.insert(e);
        }
    }

    // 5. Classify sub-triangles of A against B and of B against A.
    let class_a = classify_subtriangles(
        &state.pool.verts,
        &sub_a,
        &state.tris_b,
        &state.normals_b,
        &state.aabbs_b,
        &seam_edges,
        eps_plane,
        eps_edge,
    );
    let class_b = classify_subtriangles(
        &state.pool.verts,
        &sub_b,
        &state.tris_a,
        &state.normals_a,
        &state.aabbs_a,
        &seam_edges,
        eps_plane,
        eps_edge,
    );

    // 6. Select triangles by exact CSG truth table and compact vertices.
    let out = assemble_and_compact(&state.pool.verts, &sub_a, &class_a, &sub_b, &class_b, op);

    if opts.validate_output && !out.triangles.is_empty() {
        out.ensure_watertight()
            .map_err(|e| format!("boolean {op:?} produced non-watertight mesh: {e}"))?;
    }

    Ok(out)
}

fn resolve_weld_tol(a: &TriMesh, b: &TriMesh, explicit: Option<f64>) -> Result<f64, String> {
    if let Some(tol) = explicit {
        return Ok(tol);
    }
    let (amin, amax) = a.bounds_mm();
    let (bmin, bmax) = b.bounds_mm();
    let min_v = [
        amin[0].min(bmin[0]),
        amin[1].min(bmin[1]),
        amin[2].min(bmin[2]),
    ];
    let max_v = [
        amax[0].max(bmax[0]),
        amax[1].max(bmax[1]),
        amax[2].max(bmax[2]),
    ];
    let diag = norm3(sub3(max_v, min_v));
    if !diag.is_finite() || diag <= 0.0 {
        return Err("combined operand bounding box is degenerate".to_string());
    }
    let min_edge = min_edge_length(a).min(min_edge_length(b));
    if !min_edge.is_finite() || min_edge <= 0.0 {
        return Err("operand mesh has zero-length edge".to_string());
    }
    // Keep weld_tol large enough (>= 2e-6 mm when edges allow) that non-collinear sub-triangles
    // stay well above MeshValidation's 1e-12 mm^2 area floor, while staying <= 1% of shortest edge.
    let auto = (diag * 1e-7).clamp(2e-6, 1e-4).min(min_edge * 1e-2);
    Ok(auto.max(1e-10))
}

fn min_edge_length(mesh: &TriMesh) -> f64 {
    let mut best = f64::INFINITY;
    for &[i0, i1, i2] in &mesh.triangles {
        let p0 = mesh.vertices[i0];
        let p1 = mesh.vertices[i1];
        let p2 = mesh.vertices[i2];
        for (u, v) in [(p0, p1), (p1, p2), (p2, p0)] {
            let d = dist2_3(u, v).sqrt();
            if d < best {
                best = d;
            }
        }
    }
    best
}

fn canon_edge(u: usize, v: usize) -> (usize, usize) {
    if u < v {
        (u, v)
    } else {
        (v, u)
    }
}

#[derive(Debug, Clone, Copy)]
struct Aabb {
    min: [f64; 3],
    max: [f64; 3],
}

impl Aabb {
    fn from_tri(v0: [f64; 3], v1: [f64; 3], v2: [f64; 3]) -> Self {
        Self {
            min: [
                v0[0].min(v1[0]).min(v2[0]),
                v0[1].min(v1[1]).min(v2[1]),
                v0[2].min(v1[2]).min(v2[2]),
            ],
            max: [
                v0[0].max(v1[0]).max(v2[0]),
                v0[1].max(v1[1]).max(v2[1]),
                v0[2].max(v1[2]).max(v2[2]),
            ],
        }
    }

    fn from_aabbs(items: &[Self]) -> Self {
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for b in items {
            for k in 0..3 {
                min[k] = min[k].min(b.min[k]);
                max[k] = max[k].max(b.max[k]);
            }
        }
        Self { min, max }
    }

    fn expanded(&self, margin: f64) -> Self {
        Self {
            min: [
                self.min[0] - margin,
                self.min[1] - margin,
                self.min[2] - margin,
            ],
            max: [
                self.max[0] + margin,
                self.max[1] + margin,
                self.max[2] + margin,
            ],
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.min[0] <= other.max[0]
            && self.max[0] >= other.min[0]
            && self.min[1] <= other.max[1]
            && self.max[1] >= other.min[1]
            && self.min[2] <= other.max[2]
            && self.max[2] >= other.min[2]
    }

    fn contains(&self, p: [f64; 3]) -> bool {
        p[0] >= self.min[0]
            && p[0] <= self.max[0]
            && p[1] >= self.min[1]
            && p[1] <= self.max[1]
            && p[2] >= self.min[2]
            && p[2] <= self.max[2]
    }

    fn intersect(&self, other: &Self) -> Option<Self> {
        if !self.overlaps(other) {
            return None;
        }
        Some(Self {
            min: [
                self.min[0].max(other.min[0]),
                self.min[1].max(other.min[1]),
                self.min[2].max(other.min[2]),
            ],
            max: [
                self.max[0].min(other.max[0]),
                self.max[1].min(other.max[1]),
                self.max[2].min(other.max[2]),
            ],
        })
    }
}

fn compute_tri_aabbs(verts: &[[f64; 3]], tris: &[[usize; 3]]) -> Vec<Aabb> {
    tris.iter()
        .map(|&[i0, i1, i2]| Aabb::from_tri(verts[i0], verts[i1], verts[i2]))
        .collect()
}

fn compute_unit_normals(verts: &[[f64; 3]], tris: &[[usize; 3]]) -> Result<Vec<[f64; 3]>, String> {
    let mut out = Vec::with_capacity(tris.len());
    for (ti, &[i0, i1, i2]) in tris.iter().enumerate() {
        let c = cross3(sub3(verts[i1], verts[i0]), sub3(verts[i2], verts[i0]));
        let len = norm3(c);
        if !len.is_finite() || len <= 1e-18 {
            return Err(format!("input triangle {ti} has zero normal"));
        }
        out.push(scale3(c, 1.0 / len));
    }
    Ok(out)
}

fn collect_overlapping_pairs(
    aabbs_a: &[Aabb],
    aabbs_b: &[Aabb],
    margin: f64,
) -> Vec<(usize, usize)> {
    if aabbs_a.is_empty() || aabbs_b.is_empty() {
        return Vec::new();
    }
    let box_a = Aabb::from_aabbs(aabbs_a).expanded(margin);
    let box_b = Aabb::from_aabbs(aabbs_b).expanded(margin);
    let Some(overlap) = box_a.intersect(&box_b) else {
        return Vec::new();
    };

    let cand_a: Vec<usize> = aabbs_a
        .iter()
        .enumerate()
        .filter_map(|(i, b)| b.expanded(margin).overlaps(&overlap).then_some(i))
        .collect();
    let cand_b: Vec<usize> = aabbs_b
        .iter()
        .enumerate()
        .filter_map(|(i, b)| b.expanded(margin).overlaps(&overlap).then_some(i))
        .collect();

    if cand_a.is_empty() || cand_b.is_empty() {
        return Vec::new();
    }

    if cand_a.len().saturating_mul(cand_b.len()) <= 4096 {
        let mut pairs = Vec::new();
        for &ia in &cand_a {
            let ba = aabbs_a[ia].expanded(margin);
            for &ib in &cand_b {
                if ba.overlaps(&aabbs_b[ib]) {
                    pairs.push((ia, ib));
                }
            }
        }
        return pairs;
    }

    // 3D uniform spatial grid over the overlap region for O(N_hit) candidate filtering.
    let n_axis = ((cand_b.len() as f64).cbrt().ceil() as usize).clamp(4, 16);
    let span = [
        (overlap.max[0] - overlap.min[0]).max(1e-9),
        (overlap.max[1] - overlap.min[1]).max(1e-9),
        (overlap.max[2] - overlap.min[2]).max(1e-9),
    ];
    let cell_idx = |x: f64, k: usize| -> usize {
        let f = ((x - overlap.min[k]) / span[k]) * (n_axis as f64);
        let clamped = f.floor().clamp(0.0, (n_axis - 1) as f64);
        clamped as usize
    };
    let mut cells: Vec<Vec<usize>> = vec![Vec::new(); n_axis * n_axis * n_axis];
    for &ib in &cand_b {
        let bb = aabbs_b[ib].expanded(margin);
        let x0 = cell_idx(bb.min[0], 0);
        let x1 = cell_idx(bb.max[0], 0);
        let y0 = cell_idx(bb.min[1], 1);
        let y1 = cell_idx(bb.max[1], 1);
        let z0 = cell_idx(bb.min[2], 2);
        let z1 = cell_idx(bb.max[2], 2);
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    cells[(x * n_axis + y) * n_axis + z].push(ib);
                }
            }
        }
    }

    let mut pairs = Vec::new();
    let mut seen_stamp = vec![0u32; aabbs_b.len()];
    let mut stamp = 0u32;
    let mut row_hits: Vec<usize> = Vec::new();
    for &ia in &cand_a {
        stamp = stamp.wrapping_add(1);
        if stamp == 0 {
            seen_stamp.fill(0);
            stamp = 1;
        }
        row_hits.clear();
        let ba = aabbs_a[ia].expanded(margin);
        let x0 = cell_idx(ba.min[0], 0);
        let x1 = cell_idx(ba.max[0], 0);
        let y0 = cell_idx(ba.min[1], 1);
        let y1 = cell_idx(ba.max[1], 1);
        let z0 = cell_idx(ba.min[2], 2);
        let z1 = cell_idx(ba.max[2], 2);
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    for &ib in &cells[(x * n_axis + y) * n_axis + z] {
                        if seen_stamp[ib] != stamp {
                            seen_stamp[ib] = stamp;
                            if ba.overlaps(&aabbs_b[ib]) {
                                row_hits.push(ib);
                            }
                        }
                    }
                }
            }
        }
        row_hits.sort_unstable();
        for &ib in &row_hits {
            pairs.push((ia, ib));
        }
    }
    pairs
}

/// Deterministic proximity-welded 3D vertex pool using a 27-neighbor spatial grid.
struct VertexPool {
    verts: Vec<[f64; 3]>,
    grid: BTreeMap<(i64, i64, i64), Vec<usize>>,
    weld_tol2: f64,
    inv_cell: f64,
}

impl VertexPool {
    fn new(weld_tol: f64) -> Self {
        Self {
            verts: Vec::new(),
            grid: BTreeMap::new(),
            weld_tol2: weld_tol * weld_tol,
            inv_cell: 1.0 / weld_tol.max(1e-12),
        }
    }

    fn cell_key(&self, p: [f64; 3]) -> (i64, i64, i64) {
        let q = |x: f64| -> i64 {
            let scaled = (x * self.inv_cell).floor();
            scaled.clamp(-1e15, 1e15) as i64
        };
        (q(p[0]), q(p[1]), q(p[2]))
    }

    fn push_raw(&mut self, p: [f64; 3]) -> usize {
        let id = self.verts.len();
        self.verts.push(p);
        let key = self.cell_key(p);
        self.grid.entry(key).or_default().push(id);
        id
    }

    fn find_nearest(&self, p: [f64; 3], max_exclusive: Option<usize>) -> Option<usize> {
        let (cx, cy, cz) = self.cell_key(p);
        let mut best: Option<(usize, f64)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(bucket) = self.grid.get(&(cx + dx, cy + dy, cz + dz)) else {
                        continue;
                    };
                    for &id in bucket {
                        if let Some(lim) = max_exclusive {
                            if id >= lim {
                                continue;
                            }
                        }
                        let d2 = dist2_3(p, self.verts[id]);
                        if d2 <= self.weld_tol2 {
                            match best {
                                None => best = Some((id, d2)),
                                Some((bid, bd2)) if d2 < bd2 || (d2 == bd2 && id < bid) => {
                                    best = Some((id, d2));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        best.map(|(id, _)| id)
    }

    fn push_mesh_b_vertex(&mut self, p: [f64; 3], n_a_verts: usize) -> usize {
        if let Some(existing) = self.find_nearest(p, Some(n_a_verts)) {
            return existing;
        }
        self.push_raw(p)
    }

    fn get_or_insert(&mut self, p: [f64; 3]) -> usize {
        if let Some(existing) = self.find_nearest(p, None) {
            return existing;
        }
        self.push_raw(p)
    }
}

struct PlaneBasis {
    origin: [f64; 3],
    ux: [f64; 3],
    uy: [f64; 3],
}

impl PlaneBasis {
    fn from_triangle(v0: [f64; 3], v1: [f64; 3], v2: [f64; 3]) -> Option<Self> {
        let e1 = sub3(v1, v0);
        let e2 = sub3(v2, v0);
        let n = cross3(e1, e2);
        let n_len = norm3(n);
        let e1_len = norm3(e1);
        if !n_len.is_finite() || n_len <= 1e-18 || !e1_len.is_finite() || e1_len <= 1e-15 {
            return None;
        }
        let normal = scale3(n, 1.0 / n_len);
        let ux = scale3(e1, 1.0 / e1_len);
        let uy = cross3(normal, ux);
        Some(Self { origin: v0, ux, uy })
    }

    fn project(&self, p: [f64; 3]) -> [f64; 2] {
        let d = sub3(p, self.origin);
        [dot3(d, self.ux), dot3(d, self.uy)]
    }

    fn unproject(&self, uv: [f64; 2]) -> [f64; 3] {
        [
            self.origin[0] + uv[0] * self.ux[0] + uv[1] * self.uy[0],
            self.origin[1] + uv[0] * self.ux[1] + uv[1] * self.uy[1],
            self.origin[2] + uv[0] * self.ux[2] + uv[1] * self.uy[2],
        ]
    }
}

fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn dist2_2(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    dx * dx + dy * dy
}

fn lerp2(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
}

fn in_circle_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let ax = a[0] - d[0];
    let ay = a[1] - d[1];
    let bx = b[0] - d[0];
    let by = b[1] - d[1];
    let cx = c[0] - d[0];
    let cy = c[1] - d[1];
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    ax * (by * c2 - b2 * cy) - ay * (bx * c2 - b2 * cx) + a2 * (bx * cy - by * cx)
}

/// Checks whether point `p` lies strictly in the interior of 3D segment `(a, b)` within `tol`.
/// Always returns `Some(t)` with `t ∈ (0, 1)` when `p` is within `tol` of the line and at least
/// `tol` away from both endpoints `a` and `b`.
fn point_on_open_segment_3d(p: [f64; 3], a: [f64; 3], b: [f64; 3], tol: f64) -> Option<f64> {
    let ab = sub3(b, a);
    let len2 = dot3(ab, ab);
    if len2 <= tol * tol {
        return None;
    }
    let t = dot3(sub3(p, a), ab) / len2;
    if t <= 0.0 || t >= 1.0 {
        return None;
    }
    let tol2 = tol * tol;
    if dist2_3(p, a) <= tol2 || dist2_3(p, b) <= tol2 {
        return None;
    }
    let proj = lerp3(a, b, t);
    if dist2_3(p, proj) <= tol2 {
        Some(t)
    } else {
        None
    }
}

fn dist_point_to_segment_3d(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let ab = sub3(b, a);
    let len2 = dot3(ab, ab);
    if len2 <= 1e-24 {
        return dist2_3(p, a).sqrt();
    }
    let t = (dot3(sub3(p, a), ab) / len2).clamp(0.0, 1.0);
    dist2_3(p, lerp3(a, b, t)).sqrt()
}

/// 3-state Sutherland-Hodgman 2D convex polygon clipping against CCW triangle `window`.
fn clip_polygon_to_ccw_triangle(
    mut subject: Vec<[f64; 2]>,
    window: [[f64; 2]; 3],
    tol: f64,
) -> Vec<[f64; 2]> {
    let tol2 = tol * tol;
    for k in 0..3 {
        if subject.is_empty() {
            return subject;
        }
        let e0 = window[k];
        let e1 = window[(k + 1) % 3];
        let elen = dist2_2(e0, e1).sqrt();
        if elen <= 1e-15 {
            return Vec::new();
        }
        let inv_len = 1.0 / elen;
        let signed = |p: [f64; 2]| -> f64 { orient2d(e0, e1, p) * inv_len };

        let n = subject.len();
        let mut next_poly: Vec<[f64; 2]> = Vec::with_capacity(n + 1);
        for i in 0..n {
            let curr = subject[i];
            let next = subject[(i + 1) % n];
            let s_curr = signed(curr);
            let s_next = signed(next);
            let curr_pos = s_curr > tol;
            let curr_neg = s_curr < -tol;
            let next_pos = s_next > tol;
            let next_neg = s_next < -tol;

            if !curr_neg {
                next_poly.push(curr);
            }
            if (curr_pos && next_neg) || (curr_neg && next_pos) {
                let t = s_curr / (s_curr - s_next);
                next_poly.push(lerp2(curr, next, t));
            }
        }

        // Deduplicate consecutive and wrap-around coincident points.
        let mut dedup: Vec<[f64; 2]> = Vec::with_capacity(next_poly.len());
        for pt in next_poly {
            if let Some(&prev) = dedup.last() {
                if dist2_2(prev, pt) <= tol2 {
                    continue;
                }
            }
            dedup.push(pt);
        }
        if dedup.len() > 1 && dist2_2(dedup[0], dedup[dedup.len() - 1]) <= tol2 {
            dedup.pop();
        }
        subject = dedup;
    }
    subject
}

#[derive(Clone, Copy)]
enum SectionEnd {
    Existing {
        vid: usize,
        pos: [f64; 3],
    },
    EdgeCross {
        mesh_tag: u8,
        lo: usize,
        hi: usize,
        other_face: usize,
        pos: [f64; 3],
    },
}

impl SectionEnd {
    fn pos(&self) -> [f64; 3] {
        match *self {
            SectionEnd::Existing { pos, .. } | SectionEnd::EdgeCross { pos, .. } => pos,
        }
    }

    fn is_existing(&self) -> bool {
        matches!(self, SectionEnd::Existing { .. })
    }
}

struct CorefineState {
    pool: VertexPool,
    tris_a: Vec<[usize; 3]>,
    tris_b: Vec<[usize; 3]>,
    normals_a: Vec<[f64; 3]>,
    normals_b: Vec<[f64; 3]>,
    aabbs_a: Vec<Aabb>,
    aabbs_b: Vec<Aabb>,
    face_pts_a: Vec<BTreeSet<usize>>,
    face_segs_a: Vec<BTreeSet<(usize, usize)>>,
    face_pts_b: Vec<BTreeSet<usize>>,
    face_segs_b: Vec<BTreeSet<(usize, usize)>>,
    /// Canonical cache `(mesh_tag, edge_lo, edge_hi, other_face_idx) -> vertex_id`.
    edge_face_cache: BTreeMap<(u8, usize, usize, usize), usize>,
    weld_tol: f64,
    eps_plane: f64,
    eps_edge: f64,
}

impl CorefineState {
    fn record_point(&mut self, ia: usize, ib: usize, v: usize) {
        self.face_pts_a[ia].insert(v);
        self.face_pts_b[ib].insert(v);
    }

    fn record_segment(&mut self, ia: usize, ib: usize, u: usize, v: usize) {
        self.face_pts_a[ia].insert(u);
        self.face_pts_a[ia].insert(v);
        self.face_pts_b[ib].insert(u);
        self.face_pts_b[ib].insert(v);
        if u != v {
            let e = canon_edge(u, v);
            self.face_segs_a[ia].insert(e);
            self.face_segs_b[ib].insert(e);
        }
    }

    fn materialize_end(&mut self, end: SectionEnd) -> usize {
        match end {
            SectionEnd::Existing { vid, .. } => vid,
            SectionEnd::EdgeCross {
                mesh_tag,
                lo,
                hi,
                other_face,
                pos,
            } => {
                let key = (mesh_tag, lo, hi, other_face);
                if let Some(&vid) = self.edge_face_cache.get(&key) {
                    return vid;
                }
                let vid = self.pool.get_or_insert(pos);
                self.edge_face_cache.insert(key, vid);
                vid
            }
        }
    }

    fn triangle_plane_section_ends(
        &self,
        mesh_tag: u8,
        tri: [usize; 3],
        dists: [f64; 3],
        other_face: usize,
    ) -> Vec<SectionEnd> {
        let mut out: Vec<SectionEnd> = Vec::with_capacity(2);
        let tol2 = self.weld_tol * self.weld_tol;
        let push_unique = |list: &mut Vec<SectionEnd>, item: SectionEnd| {
            let p = item.pos();
            if !list.iter().any(|e| dist2_3(e.pos(), p) <= tol2) {
                list.push(item);
            }
        };

        for k in 0..3 {
            if dists[k] == 0.0 {
                let vid = tri[k];
                push_unique(
                    &mut out,
                    SectionEnd::Existing {
                        vid,
                        pos: self.pool.verts[vid],
                    },
                );
            }
        }
        for k in 0..3 {
            let k2 = (k + 1) % 3;
            let d1 = dists[k];
            let d2 = dists[k2];
            if (d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0) {
                let (lo, hi, d_lo, d_hi) = if tri[k] < tri[k2] {
                    (tri[k], tri[k2], d1, d2)
                } else {
                    (tri[k2], tri[k], d2, d1)
                };
                let t = (d_lo / (d_lo - d_hi)).clamp(0.0, 1.0);
                let pos = lerp3(self.pool.verts[lo], self.pool.verts[hi], t);
                push_unique(
                    &mut out,
                    SectionEnd::EdgeCross {
                        mesh_tag,
                        lo,
                        hi,
                        other_face,
                        pos,
                    },
                );
            }
        }
        out
    }

    fn intersect_triangle_pair(&mut self, ia: usize, ib: usize) {
        let ta = self.tris_a[ia];
        let tb = self.tris_b[ib];
        let na = self.normals_a[ia];
        let nb = self.normals_b[ib];
        let da_plane = dot3(na, self.pool.verts[ta[0]]);
        let db_plane = dot3(nb, self.pool.verts[tb[0]]);

        let snap = |d: f64, eps: f64| if d.abs() <= eps { 0.0 } else { d };
        let dist_a = [
            snap(dot3(nb, self.pool.verts[ta[0]]) - db_plane, self.eps_plane),
            snap(dot3(nb, self.pool.verts[ta[1]]) - db_plane, self.eps_plane),
            snap(dot3(nb, self.pool.verts[ta[2]]) - db_plane, self.eps_plane),
        ];
        if dist_a.iter().all(|&d| d > 0.0) || dist_a.iter().all(|&d| d < 0.0) {
            return;
        }
        let dist_b = [
            snap(dot3(na, self.pool.verts[tb[0]]) - da_plane, self.eps_plane),
            snap(dot3(na, self.pool.verts[tb[1]]) - da_plane, self.eps_plane),
            snap(dot3(na, self.pool.verts[tb[2]]) - da_plane, self.eps_plane),
        ];
        if dist_b.iter().all(|&d| d > 0.0) || dist_b.iter().all(|&d| d < 0.0) {
            return;
        }

        let a_on_b = dist_a.iter().all(|&d| d == 0.0);
        let b_on_a = dist_b.iter().all(|&d| d == 0.0);
        if a_on_b || b_on_a {
            self.intersect_coplanar_pair(ia, ib, b_on_a);
            return;
        }

        let sec_a = self.triangle_plane_section_ends(0, ta, dist_a, ib);
        let sec_b = self.triangle_plane_section_ends(1, tb, dist_b, ia);
        if sec_a.is_empty() || sec_b.is_empty() {
            return;
        }

        let cross_n = cross3(na, nb);
        let cn = norm3(cross_n);
        let line_dir = if cn > 1e-10 {
            scale3(cross_n, 1.0 / cn)
        } else if sec_a.len() >= 2 {
            let d = sub3(sec_a[1].pos(), sec_a[0].pos());
            let l = norm3(d);
            if l > 1e-15 {
                scale3(d, 1.0 / l)
            } else {
                [1.0, 0.0, 0.0]
            }
        } else if sec_b.len() >= 2 {
            let d = sub3(sec_b[1].pos(), sec_b[0].pos());
            let l = norm3(d);
            if l > 1e-15 {
                scale3(d, 1.0 / l)
            } else {
                [1.0, 0.0, 0.0]
            }
        } else {
            [1.0, 0.0, 0.0]
        };

        let orig = sec_a[0].pos();
        let param = |end: SectionEnd| -> f64 { dot3(sub3(end.pos(), orig), line_dir) };

        let to_interval = |sec: &[SectionEnd]| -> ((f64, SectionEnd), (f64, SectionEnd)) {
            if sec.len() == 1 {
                let p0 = (param(sec[0]), sec[0]);
                (p0, p0)
            } else {
                let p0 = (param(sec[0]), sec[0]);
                let p1 = (param(sec[1]), sec[1]);
                if p0.0 <= p1.0 {
                    (p0, p1)
                } else {
                    (p1, p0)
                }
            }
        };

        let ((ta0, ea0), (ta1, ea1)) = to_interval(&sec_a);
        let ((tb0, eb0), (tb1, eb1)) = to_interval(&sec_b);

        let t_lo = ta0.max(tb0);
        let t_hi = ta1.min(tb1);
        if t_lo > t_hi + self.weld_tol {
            return;
        }

        // Guard against near-parallel grazing planes where projected intervals appear to overlap
        // while staying separated in 3D.
        if cn <= 1e-6 {
            let probe = if ta0 >= tb0 { ea0.pos() } else { eb0.pos() };
            if dist_point_to_segment_3d(probe, eb0.pos(), eb1.pos()) > 4.0 * self.weld_tol {
                return;
            }
        }

        let pick_coincident = |state: &mut Self, a: SectionEnd, b: SectionEnd| -> usize {
            if a.is_existing() && !b.is_existing() {
                let va = state.materialize_end(a);
                let _ = state.materialize_end(b);
                va
            } else if b.is_existing() && !a.is_existing() {
                let vb = state.materialize_end(b);
                let _ = state.materialize_end(a);
                vb
            } else {
                let va = state.materialize_end(a);
                let vb = state.materialize_end(b);
                va.min(vb)
            }
        };

        let v_lo = if ta0 > tb0 + self.weld_tol {
            self.materialize_end(ea0)
        } else if tb0 > ta0 + self.weld_tol {
            self.materialize_end(eb0)
        } else {
            if cn <= 1e-6 && dist2_3(ea0.pos(), eb0.pos()) > (4.0 * self.weld_tol).powi(2) {
                return;
            }
            pick_coincident(self, ea0, eb0)
        };

        let v_hi = if ta1 < tb1 - self.weld_tol {
            self.materialize_end(ea1)
        } else if tb1 < ta1 - self.weld_tol {
            self.materialize_end(eb1)
        } else {
            if cn <= 1e-6 && dist2_3(ea1.pos(), eb1.pos()) > (4.0 * self.weld_tol).powi(2) {
                return;
            }
            pick_coincident(self, ea1, eb1)
        };

        if v_lo == v_hi || (t_hi - t_lo) <= self.weld_tol {
            self.record_point(ia, ib, v_lo);
        } else {
            self.record_segment(ia, ib, v_lo, v_hi);
        }
    }

    fn intersect_coplanar_pair(&mut self, ia: usize, ib: usize, use_a_basis: bool) {
        let ta = self.tris_a[ia];
        let tb = self.tris_b[ib];
        let basis_tri = if use_a_basis { ta } else { tb };
        let Some(basis) = PlaneBasis::from_triangle(
            self.pool.verts[basis_tri[0]],
            self.pool.verts[basis_tri[1]],
            self.pool.verts[basis_tri[2]],
        ) else {
            return;
        };

        let mut win = [
            basis.project(self.pool.verts[ta[0]]),
            basis.project(self.pool.verts[ta[1]]),
            basis.project(self.pool.verts[ta[2]]),
        ];
        if orient2d(win[0], win[1], win[2]) < 0.0 {
            win.swap(1, 2);
        }

        let mut subj = vec![
            basis.project(self.pool.verts[tb[0]]),
            basis.project(self.pool.verts[tb[1]]),
            basis.project(self.pool.verts[tb[2]]),
        ];
        if orient2d(subj[0], subj[1], subj[2]) < 0.0 {
            subj.swap(1, 2);
        }

        let clipped = clip_polygon_to_ccw_triangle(subj, win, self.eps_edge);
        if clipped.is_empty() {
            return;
        }

        let mut ids: Vec<usize> = Vec::with_capacity(clipped.len());
        for uv in clipped {
            let p3 = basis.unproject(uv);
            let vid = self.pool.get_or_insert(p3);
            if ids.last() != Some(&vid) {
                ids.push(vid);
            }
        }
        if ids.len() > 1 && ids[0] == ids[ids.len() - 1] {
            ids.pop();
        }

        match ids.len() {
            0 => {}
            1 => self.record_point(ia, ib, ids[0]),
            2 => self.record_segment(ia, ib, ids[0], ids[1]),
            k => {
                for i in 0..k {
                    self.record_segment(ia, ib, ids[i], ids[(i + 1) % k]);
                }
            }
        }
    }

    fn propagate_splits_and_crossings(&mut self) {
        let mut active_set: BTreeSet<usize> = BTreeSet::new();
        for (ia, pts) in self.face_pts_a.iter().enumerate() {
            if !pts.is_empty() || !self.face_segs_a[ia].is_empty() {
                active_set.extend(pts.iter().copied());
                active_set.extend(self.tris_a[ia]);
            }
        }
        for (ib, pts) in self.face_pts_b.iter().enumerate() {
            if !pts.is_empty() || !self.face_segs_b[ib].is_empty() {
                active_set.extend(pts.iter().copied());
                active_set.extend(self.tris_b[ib]);
            }
        }
        if active_set.is_empty() {
            return;
        }

        for pass in 0..10 {
            let active_list: Vec<usize> = active_set.iter().copied().collect();
            let active_aabb = aabb_of_indices(&self.pool.verts, &active_list);
            let active_aabb_exp = active_aabb.expanded(self.eps_edge);
            let mut split_cache: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();

            // 1. Propagate active vertices onto ALL original triangle edges of A and B that touch
            //    the active bounding box (guarantees matching boundary chains on adjacent faces).
            for ia in 0..self.tris_a.len() {
                if !self.aabbs_a[ia].overlaps(&active_aabb_exp) {
                    continue;
                }
                let t = self.tris_a[ia];
                for (u, v) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let mids = split_segment_cached(
                        &self.pool.verts,
                        u,
                        v,
                        &active_list,
                        self.eps_edge,
                        &mut split_cache,
                    );
                    if !mids.is_empty() {
                        for &w in &mids {
                            self.face_pts_a[ia].insert(w);
                        }
                    }
                }
            }
            for ib in 0..self.tris_b.len() {
                if !self.aabbs_b[ib].overlaps(&active_aabb_exp) {
                    continue;
                }
                let t = self.tris_b[ib];
                for (u, v) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let mids = split_segment_cached(
                        &self.pool.verts,
                        u,
                        v,
                        &active_list,
                        self.eps_edge,
                        &mut split_cache,
                    );
                    if !mids.is_empty() {
                        for &w in &mids {
                            self.face_pts_b[ib].insert(w);
                        }
                    }
                }
            }

            // 2. Split every constraint segment identically across all faces using split_cache.
            for ia in 0..self.tris_a.len() {
                if self.face_segs_a[ia].is_empty() {
                    continue;
                }
                let old: Vec<(usize, usize)> = self.face_segs_a[ia].iter().copied().collect();
                self.face_segs_a[ia].clear();
                for (u, v) in old {
                    let mids = split_segment_cached(
                        &self.pool.verts,
                        u,
                        v,
                        &active_list,
                        self.eps_edge,
                        &mut split_cache,
                    );
                    let mut prev = u;
                    for &w in &mids {
                        self.face_pts_a[ia].insert(w);
                        self.face_segs_a[ia].insert(canon_edge(prev, w));
                        prev = w;
                    }
                    self.face_segs_a[ia].insert(canon_edge(prev, v));
                }
            }
            for ib in 0..self.tris_b.len() {
                if self.face_segs_b[ib].is_empty() {
                    continue;
                }
                let old: Vec<(usize, usize)> = self.face_segs_b[ib].iter().copied().collect();
                self.face_segs_b[ib].clear();
                for (u, v) in old {
                    let mids = split_segment_cached(
                        &self.pool.verts,
                        u,
                        v,
                        &active_list,
                        self.eps_edge,
                        &mut split_cache,
                    );
                    let mut prev = u;
                    for &w in &mids {
                        self.face_pts_b[ib].insert(w);
                        self.face_segs_b[ib].insert(canon_edge(prev, w));
                        prev = w;
                    }
                    self.face_segs_b[ib].insert(canon_edge(prev, v));
                }
            }

            // 3. Detect any 2D interior segment-segment crossings on affected faces and split.
            //    Skip on the final pass so Steps 1 & 2 are always the last step executed.
            if pass == 9 {
                break;
            }
            let mut changed = false;
            changed |= self.split_2d_crossings_for_mesh(true, &mut active_set);
            changed |= self.split_2d_crossings_for_mesh(false, &mut active_set);

            if !changed {
                break;
            }
        }
    }

    fn split_2d_crossings_for_mesh(
        &mut self,
        is_a: bool,
        active_set: &mut BTreeSet<usize>,
    ) -> bool {
        let n_tris = if is_a {
            self.tris_a.len()
        } else {
            self.tris_b.len()
        };
        let mut changed = false;

        for ti in 0..n_tris {
            let segs: Vec<(usize, usize)> = if is_a {
                if self.face_segs_a[ti].len() < 2 {
                    continue;
                }
                self.face_segs_a[ti].iter().copied().collect()
            } else {
                if self.face_segs_b[ti].len() < 2 {
                    continue;
                }
                self.face_segs_b[ti].iter().copied().collect()
            };

            let tri = if is_a {
                self.tris_a[ti]
            } else {
                self.tris_b[ti]
            };
            let Some(basis) = PlaneBasis::from_triangle(
                self.pool.verts[tri[0]],
                self.pool.verts[tri[1]],
                self.pool.verts[tri[2]],
            ) else {
                continue;
            };

            let mut to_remove: Vec<(usize, usize)> = Vec::new();
            let mut to_add: Vec<(usize, usize)> = Vec::new();
            let mut new_pts: Vec<usize> = Vec::new();

            for i in 0..segs.len() {
                let (a0, a1) = segs[i];
                let pa0 = basis.project(self.pool.verts[a0]);
                let pa1 = basis.project(self.pool.verts[a1]);
                for &(b0, b1) in &segs[i + 1..] {
                    if a0 == b0 || a0 == b1 || a1 == b0 || a1 == b1 {
                        continue;
                    }
                    let pb0 = basis.project(self.pool.verts[b0]);
                    let pb1 = basis.project(self.pool.verts[b1]);
                    if let Some((t_a, _t_b)) =
                        proper_segment_intersection_2d(pa0, pa1, pb0, pb1, self.eps_edge)
                    {
                        let p3 = lerp3(self.pool.verts[a0], self.pool.verts[a1], t_a);
                        let vid = self.pool.get_or_insert(p3);
                        new_pts.push(vid);
                        if active_set.insert(vid) {
                            changed = true;
                        }
                        if vid != a0 && vid != a1 {
                            to_remove.push((a0, a1));
                            to_add.push(canon_edge(a0, vid));
                            to_add.push(canon_edge(vid, a1));
                            changed = true;
                        }
                        if vid != b0 && vid != b1 {
                            to_remove.push((b0, b1));
                            to_add.push(canon_edge(b0, vid));
                            to_add.push(canon_edge(vid, b1));
                            changed = true;
                        }
                    }
                }
            }

            if !new_pts.is_empty() || !to_remove.is_empty() {
                let (pts_slot, segs_slot) = if is_a {
                    (&mut self.face_pts_a[ti], &mut self.face_segs_a[ti])
                } else {
                    (&mut self.face_pts_b[ti], &mut self.face_segs_b[ti])
                };
                for v in new_pts {
                    pts_slot.insert(v);
                }
                for e in to_remove {
                    segs_slot.remove(&e);
                }
                for e in to_add {
                    if e.0 != e.1 {
                        segs_slot.insert(e);
                    }
                }
            }
        }
        changed
    }

    fn triangulate_mesh_faces(&self, is_a: bool) -> Result<Vec<SubTri>, String> {
        let (tris, normals, face_pts, face_segs) = if is_a {
            (
                &self.tris_a,
                &self.normals_a,
                &self.face_pts_a,
                &self.face_segs_a,
            )
        } else {
            (
                &self.tris_b,
                &self.normals_b,
                &self.face_pts_b,
                &self.face_segs_b,
            )
        };

        let mut out = Vec::with_capacity(tris.len());
        for (ti, &tri) in tris.iter().enumerate() {
            let has_extra_pts = face_pts[ti]
                .iter()
                .any(|&v| v != tri[0] && v != tri[1] && v != tri[2]);
            let has_internal_segs = face_segs[ti].iter().any(|&(u, v)| {
                let e = canon_edge(u, v);
                e != canon_edge(tri[0], tri[1])
                    && e != canon_edge(tri[1], tri[2])
                    && e != canon_edge(tri[2], tri[0])
            });

            if !has_extra_pts && !has_internal_segs {
                out.push(SubTri {
                    verts: tri,
                    normal: normals[ti],
                });
                continue;
            }

            let sub_tris = triangulate_face_2d(
                tri,
                &self.pool.verts,
                &face_pts[ti],
                &face_segs[ti],
                self.eps_edge,
            )
            .map_err(|e| {
                let side = if is_a { "left" } else { "right" };
                format!("triangulating {side} face {ti}: {e}")
            })?;

            for st in sub_tris {
                out.push(SubTri {
                    verts: st,
                    normal: normals[ti],
                });
            }
        }
        Ok(out)
    }
}

fn aabb_of_indices(verts: &[[f64; 3]], indices: &[usize]) -> Aabb {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for &idx in indices {
        let p = verts[idx];
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    Aabb { min, max }
}

/// Returns ordered intermediate vertices from `active_verts` lying on open 3D segment `(u -> v)`.
/// Uses canonical key `(min, max)` in `cache` so both directions produce consistent vertex chains.
fn split_segment_cached(
    verts: &[[f64; 3]],
    u: usize,
    v: usize,
    active_verts: &[usize],
    tol: f64,
    cache: &mut BTreeMap<(usize, usize), Vec<usize>>,
) -> Vec<usize> {
    if u == v {
        return Vec::new();
    }
    let (lo, hi, reversed) = if u < v { (u, v, false) } else { (v, u, true) };
    let mids_lo_to_hi = cache.entry((lo, hi)).or_insert_with(|| {
        let a = verts[lo];
        let b = verts[hi];
        let seg_box = Aabb {
            min: [
                a[0].min(b[0]) - tol,
                a[1].min(b[1]) - tol,
                a[2].min(b[2]) - tol,
            ],
            max: [
                a[0].max(b[0]) + tol,
                a[1].max(b[1]) + tol,
                a[2].max(b[2]) + tol,
            ],
        };
        let mut hits: Vec<(f64, usize)> = Vec::new();
        for &w in active_verts {
            if w == lo || w == hi {
                continue;
            }
            let p = verts[w];
            if !seg_box.contains(p) {
                continue;
            }
            if let Some(t) = point_on_open_segment_3d(p, a, b, tol) {
                hits.push((t, w));
            }
        }
        hits.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.cmp(&y.1)));
        hits.into_iter().map(|(_, w)| w).collect()
    });

    if reversed {
        mids_lo_to_hi.iter().rev().copied().collect()
    } else {
        mids_lo_to_hi.clone()
    }
}

fn proper_segment_intersection_2d(
    a0: [f64; 2],
    a1: [f64; 2],
    b0: [f64; 2],
    b1: [f64; 2],
    tol: f64,
) -> Option<(f64, f64)> {
    let da = [a1[0] - a0[0], a1[1] - a0[1]];
    let db = [b1[0] - b0[0], b1[1] - b0[1]];
    let la = (da[0] * da[0] + da[1] * da[1]).sqrt();
    let lb = (db[0] * db[0] + db[1] * db[1]).sqrt();
    if la <= tol || lb <= tol {
        return None;
    }
    let denom = da[0] * db[1] - da[1] * db[0];
    if denom.abs() <= 1e-12 * la * lb {
        return None;
    }
    let diff = [b0[0] - a0[0], b0[1] - a0[1]];
    let t = (diff[0] * db[1] - diff[1] * db[0]) / denom;
    let u = (diff[0] * da[1] - diff[1] * da[0]) / denom;
    let ma = (0.5 * tol / la).min(0.25);
    let mb = (0.5 * tol / lb).min(0.25);
    if t > ma && t < 1.0 - ma && u > mb && u < 1.0 - mb {
        Some((t, u))
    } else {
        None
    }
}

/// Constrained 2D triangulation of a single 3D triangle `tri_global` with subdivided boundary
/// edges, internal vertices, and non-crossing internal constraint segments.
fn triangulate_face_2d(
    tri_global: [usize; 3],
    verts: &[[f64; 3]],
    face_pts: &BTreeSet<usize>,
    face_segs: &BTreeSet<(usize, usize)>,
    eps_edge: f64,
) -> Result<Vec<[usize; 3]>, String> {
    let [g0, g1, g2] = tri_global;
    let basis = PlaneBasis::from_triangle(verts[g0], verts[g1], verts[g2])
        .ok_or_else(|| "degenerate face basis".to_string())?;

    let mut local_to_global: Vec<usize> = vec![g0, g1, g2];
    let mut global_to_local: BTreeMap<usize, usize> = BTreeMap::new();
    global_to_local.insert(g0, 0);
    global_to_local.insert(g1, 1);
    global_to_local.insert(g2, 2);

    let mut pts_2d: Vec<[f64; 2]> = vec![
        basis.project(verts[g0]),
        basis.project(verts[g1]),
        basis.project(verts[g2]),
    ];
    let tri_area2 = orient2d(pts_2d[0], pts_2d[1], pts_2d[2]);
    if tri_area2 <= 1e-18 {
        return Err("triangle 2D projection is degenerate".to_string());
    }

    // Collect every vertex referenced either in face_pts or by face_segs.
    let mut all_extra: BTreeSet<usize> = face_pts.clone();
    for &(u, v) in face_segs {
        all_extra.insert(u);
        all_extra.insert(v);
    }

    let boundary_global = [(g0, g1), (g1, g2), (g2, g0)];
    let mut edge_verts: [Vec<(f64, usize)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut interior_verts: Vec<usize> = Vec::new();

    for gv in all_extra {
        if gv == g0 || gv == g1 || gv == g2 {
            continue;
        }
        let p3 = verts[gv];
        let mut placed_on_edge = false;
        for (side, &(eu, ev)) in boundary_global.iter().enumerate() {
            let (lo, hi, rev) = if eu < ev {
                (eu, ev, false)
            } else {
                (ev, eu, true)
            };
            if let Some(t_canon) = point_on_open_segment_3d(p3, verts[lo], verts[hi], eps_edge) {
                let t_dir = if rev { 1.0 - t_canon } else { t_canon };
                let (c0, c1) = match side {
                    0 => (0usize, 1usize),
                    1 => (1, 2),
                    _ => (2, 0),
                };
                let lid = local_to_global.len();
                local_to_global.push(gv);
                global_to_local.insert(gv, lid);
                pts_2d.push(lerp2(pts_2d[c0], pts_2d[c1], t_dir));
                edge_verts[side].push((t_dir, lid));
                placed_on_edge = true;
                break;
            }
        }
        if !placed_on_edge {
            let p2 = basis.project(p3);
            let o0 = orient2d(pts_2d[0], pts_2d[1], p2);
            let o1 = orient2d(pts_2d[1], pts_2d[2], p2);
            let o2 = orient2d(pts_2d[2], pts_2d[0], p2);
            if o0 > 0.0 && o1 > 0.0 && o2 > 0.0 {
                let lid = local_to_global.len();
                local_to_global.push(gv);
                global_to_local.insert(gv, lid);
                pts_2d.push(p2);
                interior_verts.push(lid);
            }
        }
    }

    // Step A1: Start with [0, 1, 2] and split the three boundary chains in exact order.
    let mut tris: Vec<[usize; 3]> = vec![[0, 1, 2]];
    let mut locked_edges: BTreeSet<(usize, usize)> = BTreeSet::new();

    for (side, chain) in edge_verts.iter_mut().enumerate() {
        chain.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let (start_c, end_c) = match side {
            0 => (0usize, 1usize),
            1 => (1, 2),
            _ => (2, 0),
        };
        let mut prev = start_c;
        for &(_, lid) in chain.iter() {
            locked_edges.insert(canon_edge(prev, lid));
            split_boundary_edge_in_tris(&mut tris, prev, end_c, lid)?;
            prev = lid;
        }
        locked_edges.insert(canon_edge(prev, end_c));
    }

    // Step A2: Insert all strictly interior vertices one by one, maintaining CCW Delaunay mesh.
    for &lid in &interior_verts {
        insert_interior_point(&mut tris, &pts_2d, lid, &locked_edges, tri_area2)?;
        legalize_delaunay(&mut tris, &pts_2d, &locked_edges, tri_area2);
    }

    // Step B: Enforce every internal constraint segment via Anglada cavity re-triangulation.
    let mut constraints: Vec<(usize, usize)> = Vec::new();
    for &(gu, gv) in face_segs {
        let (Some(&lu), Some(&lv)) = (global_to_local.get(&gu), global_to_local.get(&gv)) else {
            continue;
        };
        if lu != lv {
            let e = canon_edge(lu, lv);
            if !locked_edges.contains(&e) {
                constraints.push(e);
            }
        }
    }

    for (cu, cv) in constraints {
        enforce_constraint_segment(
            &mut tris,
            &pts_2d,
            cu,
            cv,
            &mut locked_edges,
            tri_area2,
            eps_edge,
        )?;
    }

    // Step C: Final Delaunay legalization on non-locked interior edges only.
    legalize_delaunay(&mut tris, &pts_2d, &locked_edges, tri_area2);

    Ok(tris
        .into_iter()
        .map(|[a, b, c]| [local_to_global[a], local_to_global[b], local_to_global[c]])
        .collect())
}

fn split_boundary_edge_in_tris(
    tris: &mut Vec<[usize; 3]>,
    u: usize,
    v: usize,
    mid: usize,
) -> Result<(), String> {
    for idx in 0..tris.len() {
        let [a, b, c] = tris[idx];
        let opp = if a == u && b == v {
            Some(c)
        } else if b == u && c == v {
            Some(a)
        } else if c == u && a == v {
            Some(b)
        } else {
            None
        };
        if let Some(o) = opp {
            tris[idx] = [u, mid, o];
            tris.push([mid, v, o]);
            return Ok(());
        }
    }
    Err(format!(
        "boundary edge ({u}, {v}) not found during chain split"
    ))
}

fn find_tri_with_directed_edge(tris: &[[usize; 3]], u: usize, v: usize) -> Option<(usize, usize)> {
    for (idx, &[a, b, c]) in tris.iter().enumerate() {
        if a == u && b == v {
            return Some((idx, c));
        }
        if b == u && c == v {
            return Some((idx, a));
        }
        if c == u && a == v {
            return Some((idx, b));
        }
    }
    None
}

fn has_undirected_edge(tris: &[[usize; 3]], u: usize, v: usize) -> bool {
    find_tri_with_directed_edge(tris, u, v).is_some()
        || find_tri_with_directed_edge(tris, v, u).is_some()
}

fn insert_interior_point(
    tris: &mut Vec<[usize; 3]>,
    pts: &[[f64; 2]],
    vid: usize,
    locked_edges: &BTreeSet<(usize, usize)>,
    tri_area2: f64,
) -> Result<(), String> {
    let p = pts[vid];
    let mut best_ti: Option<usize> = None;
    let mut best_min_bary = f64::NEG_INFINITY;
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        let area2 = orient2d(pts[a], pts[b], pts[c]);
        if area2 <= 0.0 {
            continue;
        }
        let o0 = orient2d(pts[a], pts[b], p);
        let o1 = orient2d(pts[b], pts[c], p);
        let o2 = orient2d(pts[c], pts[a], p);
        let min_bary = o0.min(o1).min(o2) / area2;
        if min_bary > best_min_bary {
            best_min_bary = min_bary;
            best_ti = Some(ti);
        }
    }

    let ti = best_ti.ok_or_else(|| "no containing triangle for interior vertex".to_string())?;
    let [a, b, c] = tris[ti];
    let edges = [(a, b, c), (b, c, a), (c, a, b)];
    let orients = [
        orient2d(pts[a], pts[b], p),
        orient2d(pts[b], pts[c], p),
        orient2d(pts[c], pts[a], p),
    ];

    // Check if point lies on (or within numerical noise of) an internal edge of tris[ti].
    let edge_eps = 1e-10 * tri_area2;
    let mut min_edge_k = 0usize;
    if orients[1] < orients[min_edge_k] {
        min_edge_k = 1;
    }
    if orients[2] < orients[min_edge_k] {
        min_edge_k = 2;
    }

    if orients[min_edge_k] <= edge_eps {
        let (u, v, opp) = edges[min_edge_k];
        if !locked_edges.contains(&canon_edge(u, v)) {
            if let Some((tj, opp2)) = find_tri_with_directed_edge(tris, v, u) {
                let q1 = orient2d(pts[u], p, pts[opp]);
                let q2 = orient2d(p, pts[v], pts[opp]);
                let q3 = orient2d(pts[v], p, pts[opp2]);
                let q4 = orient2d(p, pts[u], pts[opp2]);
                if q1 > 0.0 && q2 > 0.0 && q3 > 0.0 && q4 > 0.0 {
                    tris[ti] = [u, vid, opp];
                    tris[tj] = [v, vid, opp2];
                    tris.push([vid, v, opp]);
                    tris.push([vid, u, opp2]);
                    return Ok(());
                }
            }
        }
    }

    if orients[0] <= 0.0 || orients[1] <= 0.0 || orients[2] <= 0.0 {
        return Err(format!(
            "interior point {vid} fell outside containing triangle (orients = {orients:?})"
        ));
    }

    tris[ti] = [a, b, vid];
    tris.push([b, c, vid]);
    tris.push([c, a, vid]);
    Ok(())
}

fn legalize_delaunay(
    tris: &mut [[usize; 3]],
    pts: &[[f64; 2]],
    locked_edges: &BTreeSet<(usize, usize)>,
    tri_area2: f64,
) {
    let max_flips = tris.len().saturating_mul(16).max(32);
    let eps_orient = 1e-13 * tri_area2;
    let eps_incircle = 1e-11 * tri_area2 * tri_area2;
    let mut flips = 0usize;

    loop {
        let mut flipped_any = false;
        // Map directed half-edge (u, v) -> (tri_idx, opposite_vertex).
        let mut half_edges: BTreeMap<(usize, usize), (usize, usize)> = BTreeMap::new();
        for (ti, &[a, b, c]) in tris.iter().enumerate() {
            half_edges.insert((a, b), (ti, c));
            half_edges.insert((b, c), (ti, a));
            half_edges.insert((c, a), (ti, b));
        }

        let keys: Vec<(usize, usize)> = half_edges.keys().copied().collect();
        for (u, v) in keys {
            if u > v || locked_edges.contains(&(u, v)) {
                continue;
            }
            let (Some(&(t1, w)), Some(&(t2, z))) =
                (half_edges.get(&(u, v)), half_edges.get(&(v, u)))
            else {
                continue;
            };
            // Verify both triangles still contain (u, v) and (v, u) (not modified in this sweep).
            if !tri_has_directed_edge(tris[t1], u, v, w)
                || !tri_has_directed_edge(tris[t2], v, u, z)
            {
                continue;
            }
            // Check strict convexity of quad (u, z, v, w) and Delaunay incircle criterion.
            let o1 = orient2d(pts[u], pts[z], pts[w]);
            let o2 = orient2d(pts[z], pts[v], pts[w]);
            if o1 <= eps_orient || o2 <= eps_orient {
                continue;
            }
            if in_circle_2d(pts[u], pts[v], pts[w], pts[z]) > eps_incircle {
                tris[t1] = [u, z, w];
                tris[t2] = [z, v, w];
                flips += 1;
                flipped_any = true;
                if flips >= max_flips {
                    return;
                }
            }
        }
        if !flipped_any {
            break;
        }
    }
}

fn tri_has_directed_edge(tri: [usize; 3], u: usize, v: usize, opp: usize) -> bool {
    tri == [u, v, opp] || tri == [v, opp, u] || tri == [opp, u, v]
}

fn segments_strictly_cross_2d(p1: [f64; 2], q1: [f64; 2], p2: [f64; 2], q2: [f64; 2]) -> bool {
    let o1 = orient2d(p1, q1, p2);
    let o2 = orient2d(p1, q1, q2);
    let o3 = orient2d(p2, q2, p1);
    let o4 = orient2d(p2, q2, q1);
    ((o1 > 0.0 && o2 < 0.0) || (o1 < 0.0 && o2 > 0.0))
        && ((o3 > 0.0 && o4 < 0.0) || (o3 < 0.0 && o4 > 0.0))
}

fn enforce_constraint_segment(
    tris: &mut Vec<[usize; 3]>,
    pts: &[[f64; 2]],
    u: usize,
    v: usize,
    locked_edges: &mut BTreeSet<(usize, usize)>,
    tri_area2: f64,
    eps_edge: f64,
) -> Result<(), String> {
    // Split defensively if any local vertex happens to sit directly on open 2D segment (u, v).
    let pu = pts[u];
    let pv = pts[v];
    let dv = [pv[0] - pu[0], pv[1] - pu[1]];
    let len2 = dv[0] * dv[0] + dv[1] * dv[1];
    if len2 <= 1e-24 {
        return Ok(());
    }
    let len = len2.sqrt();
    let line_tol = (1e-9 * len).max(0.25 * eps_edge);
    let mut mids: Vec<(f64, usize)> = Vec::new();
    for (w, &pw) in pts.iter().enumerate() {
        if w == u || w == v {
            continue;
        }
        let t = ((pw[0] - pu[0]) * dv[0] + (pw[1] - pu[1]) * dv[1]) / len2;
        if t <= 0.0 || t >= 1.0 {
            continue;
        }
        let perp = orient2d(pu, pv, pw).abs() / len;
        if perp <= line_tol {
            mids.push((t, w));
        }
    }
    if !mids.is_empty() {
        mids.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut prev = u;
        for (_, w) in mids {
            enforce_single_segment(tris, pts, prev, w, locked_edges, tri_area2)?;
            prev = w;
        }
        return enforce_single_segment(tris, pts, prev, v, locked_edges, tri_area2);
    }

    enforce_single_segment(tris, pts, u, v, locked_edges, tri_area2)
}

fn enforce_single_segment(
    tris: &mut Vec<[usize; 3]>,
    pts: &[[f64; 2]],
    u: usize,
    v: usize,
    locked_edges: &mut BTreeSet<(usize, usize)>,
    tri_area2: f64,
) -> Result<(), String> {
    if u == v {
        return Ok(());
    }
    locked_edges.insert(canon_edge(u, v));
    if has_undirected_edge(tris, u, v) {
        return Ok(());
    }

    let pu = pts[u];
    let pv = pts[v];
    let mut cavity_mask = vec![false; tris.len()];
    let mut cavity_count = 0usize;
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        for (e0, e1) in [(a, b), (b, c), (c, a)] {
            if e0 == u || e0 == v || e1 == u || e1 == v {
                continue;
            }
            if segments_strictly_cross_2d(pu, pv, pts[e0], pts[e1]) {
                cavity_mask[ti] = true;
                cavity_count += 1;
                break;
            }
        }
    }

    if cavity_count == 0 {
        return Err(format!(
            "constraint edge ({u}, {v}) missing and crosses zero triangles"
        ));
    }

    // Extract boundary directed half-edges of the cavity (those whose reverse is not in cavity).
    let mut cavity_he: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        if cavity_mask[ti] {
            cavity_he.insert((a, b));
            cavity_he.insert((b, c));
            cavity_he.insert((c, a));
        }
    }

    let mut next_map: BTreeMap<usize, usize> = BTreeMap::new();
    for &(a, b) in &cavity_he {
        if !cavity_he.contains(&(b, a)) && next_map.insert(a, b).is_some() {
            return Err(format!("non-simple cavity boundary at vertex {a}"));
        }
    }

    let right_poly = trace_chain(&next_map, u, v)?;
    let left_poly = trace_chain(&next_map, v, u)?;
    if right_poly.len() < 3 || left_poly.len() < 3 {
        return Err(format!(
            "degenerate cavity polygons for constraint ({u}, {v}): {}, {}",
            right_poly.len(),
            left_poly.len()
        ));
    }

    let mut replacement = ear_clip_ccw_polygon(&right_poly, pts, tri_area2)?;
    replacement.extend(ear_clip_ccw_polygon(&left_poly, pts, tri_area2)?);

    // Replace cavity triangles with newly triangulated cavity polygons.
    let mut kept = Vec::with_capacity(tris.len() - cavity_count + replacement.len());
    for (ti, &t) in tris.iter().enumerate() {
        if !cavity_mask[ti] {
            kept.push(t);
        }
    }
    kept.extend(replacement);
    *tris = kept;
    Ok(())
}

fn trace_chain(
    next_map: &BTreeMap<usize, usize>,
    start: usize,
    end: usize,
) -> Result<Vec<usize>, String> {
    let mut out = vec![start];
    let mut cur = start;
    let limit = next_map.len() + 1;
    for _ in 0..limit {
        if cur == end {
            return Ok(out);
        }
        let Some(&nxt) = next_map.get(&cur) else {
            return Err(format!("open cavity chain at vertex {cur}"));
        };
        out.push(nxt);
        cur = nxt;
    }
    Err(format!("cavity chain from {start} to {end} did not close"))
}

fn point_in_or_on_tri_2d(q: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2], eps: f64) -> bool {
    orient2d(a, b, q) >= -eps && orient2d(b, c, q) >= -eps && orient2d(c, a, q) >= -eps
}

fn ear_clip_ccw_polygon(
    poly_in: &[usize],
    pts: &[[f64; 2]],
    tri_area2: f64,
) -> Result<Vec<[usize; 3]>, String> {
    if poly_in.len() < 3 {
        return Err("ear clipping requires at least 3 polygon vertices".to_string());
    }
    let mut poly: Vec<usize> = poly_in.to_vec();
    let mut out: Vec<[usize; 3]> = Vec::with_capacity(poly.len() - 2);
    let eps_orient = 1e-13 * tri_area2;
    let eps_contain = 1e-11 * tri_area2;

    while poly.len() > 3 {
        let n = poly.len();
        let mut best: Option<(usize, f64)> = None;

        for strict in [true, false] {
            let min_o = if strict { eps_orient } else { 0.0 };
            let c_eps = if strict { eps_contain } else { 0.0 };
            for i in 0..n {
                let prev = poly[(i + n - 1) % n];
                let curr = poly[i];
                let next = poly[(i + 1) % n];
                let pa = pts[prev];
                let pb = pts[curr];
                let pc = pts[next];
                let o = orient2d(pa, pb, pc);
                if o <= min_o {
                    continue;
                }
                let mut contains_other = false;
                for &other in &poly {
                    if other == prev || other == curr || other == next {
                        continue;
                    }
                    if point_in_or_on_tri_2d(pts[other], pa, pb, pc, c_eps) {
                        contains_other = true;
                        break;
                    }
                }
                if contains_other {
                    continue;
                }
                let perim2 = dist2_2(pa, pb) + dist2_2(pb, pc) + dist2_2(pc, pa);
                let quality = if perim2 > 0.0 { o / perim2 } else { 0.0 };
                let is_better = match best {
                    None => true,
                    Some((_, bq)) => quality > bq,
                };
                if is_better {
                    best = Some((i, quality));
                }
            }
            if best.is_some() {
                break;
            }
        }

        let Some((ear_idx, _)) = best else {
            return Err("ear clipping failed to find a valid convex ear".to_string());
        };
        let prev = poly[(ear_idx + n - 1) % n];
        let curr = poly[ear_idx];
        let next = poly[(ear_idx + 1) % n];
        out.push([prev, curr, next]);
        poly.remove(ear_idx);
    }

    out.push([poly[0], poly[1], poly[2]]);
    Ok(out)
}

#[derive(Debug, Clone, Copy)]
struct SubTri {
    verts: [usize; 3],
    normal: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TriClass {
    Outside,
    Inside,
    CoplanarSame,
    CoplanarOpposite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Drop,
    Keep,
    Flip,
}

fn action_for_a(op: BooleanOp, class: TriClass) -> Action {
    match (op, class) {
        (BooleanOp::Union, TriClass::Outside | TriClass::CoplanarSame) => Action::Keep,
        (BooleanOp::Intersection, TriClass::Inside | TriClass::CoplanarSame) => Action::Keep,
        (BooleanOp::Difference, TriClass::Outside | TriClass::CoplanarOpposite) => Action::Keep,
        _ => Action::Drop,
    }
}

fn action_for_b(op: BooleanOp, class: TriClass) -> Action {
    match (op, class) {
        (BooleanOp::Union, TriClass::Outside) => Action::Keep,
        (BooleanOp::Intersection, TriClass::Inside) => Action::Keep,
        (BooleanOp::Difference, TriClass::Inside) => Action::Flip,
        _ => Action::Drop,
    }
}

#[allow(clippy::too_many_arguments)]
fn classify_subtriangles(
    verts: &[[f64; 3]],
    subs: &[SubTri],
    other_tris: &[[usize; 3]],
    other_normals: &[[f64; 3]],
    other_aabbs: &[Aabb],
    seam_edges: &BTreeSet<(usize, usize)>,
    eps_plane: f64,
    eps_edge: f64,
) -> Vec<TriClass> {
    let n_sub = subs.len();
    let mut classes: Vec<Option<TriClass>> = vec![None; n_sub];
    if n_sub == 0 {
        return Vec::new();
    }

    let other_box = Aabb::from_aabbs(other_aabbs);
    let other_box_exp = other_box.expanded(2.0 * eps_plane);

    // 1. Exact coplanar classification against triangles of the opposite solid.
    let mut barrier_edges = seam_edges.clone();
    for (si, st) in subs.iter().enumerate() {
        let p0 = verts[st.verts[0]];
        let p1 = verts[st.verts[1]];
        let p2 = verts[st.verts[2]];
        let c = [
            (p0[0] + p1[0] + p2[0]) / 3.0,
            (p0[1] + p1[1] + p2[1]) / 3.0,
            (p0[2] + p1[2] + p2[2]) / 3.0,
        ];
        if !other_box_exp.contains(c) {
            continue;
        }
        for (oi, &ot) in other_tris.iter().enumerate() {
            if !other_aabbs[oi].expanded(2.0 * eps_plane).contains(c) {
                continue;
            }
            let nb = other_normals[oi];
            let ndot = dot3(st.normal, nb);
            if ndot.abs() <= 1.0 - 1e-5 {
                continue;
            }
            let b0 = verts[ot[0]];
            let d0 = dot3(nb, sub3(p0, b0)).abs();
            let d1 = dot3(nb, sub3(p1, b0)).abs();
            let d2 = dot3(nb, sub3(p2, b0)).abs();
            if d0 > 2.0 * eps_plane || d1 > 2.0 * eps_plane || d2 > 2.0 * eps_plane {
                continue;
            }
            if point_in_triangle_3d_coplanar(c, b0, verts[ot[1]], verts[ot[2]], nb, 2.0 * eps_edge)
            {
                classes[si] = Some(if ndot > 0.0 {
                    TriClass::CoplanarSame
                } else {
                    TriClass::CoplanarOpposite
                });
                barrier_edges.insert(canon_edge(st.verts[0], st.verts[1]));
                barrier_edges.insert(canon_edge(st.verts[1], st.verts[2]));
                barrier_edges.insert(canon_edge(st.verts[2], st.verts[0]));
                break;
            }
        }
    }

    // 2. Partition remaining non-coplanar sub-triangles into patches across non-barrier edges.
    let mut edge_to_subs: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (si, st) in subs.iter().enumerate() {
        if classes[si].is_some() {
            continue;
        }
        let [a, b, c] = st.verts;
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let e = canon_edge(u, v);
            if !barrier_edges.contains(&e) {
                edge_to_subs.entry(e).or_default().push(si);
            }
        }
    }

    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n_sub];
    for inc in edge_to_subs.values() {
        for (i, &si) in inc.iter().enumerate() {
            for &sj in &inc[i + 1..] {
                adj[si].push(sj);
                adj[sj].push(si);
            }
        }
    }

    let mut visited = vec![false; n_sub];
    let mut queue = VecDeque::new();
    let mut patch: Vec<usize> = Vec::new();

    for start in 0..n_sub {
        if visited[start] || classes[start].is_some() {
            continue;
        }
        patch.clear();
        visited[start] = true;
        queue.push_back(start);
        while let Some(cur) = queue.pop_front() {
            patch.push(cur);
            for &nb in &adj[cur] {
                if !visited[nb] && classes[nb].is_none() {
                    visited[nb] = true;
                    queue.push_back(nb);
                }
            }
        }

        // Pick the best representative in the patch: if any centroid lies strictly outside
        // other_box, the entire patch is Outside in O(1); otherwise evaluate exact winding number
        // at the largest-area triangle's centroid (farthest from intersection seams).
        let mut strictly_outside = false;
        let mut best_area = -1.0_f64;
        let mut best_centroid = [0.0_f64; 3];
        for &si in &patch {
            let [a, b, c] = subs[si].verts;
            let (pa, pb, pc) = (verts[a], verts[b], verts[c]);
            let cent = [
                (pa[0] + pb[0] + pc[0]) / 3.0,
                (pa[1] + pb[1] + pc[1]) / 3.0,
                (pa[2] + pb[2] + pc[2]) / 3.0,
            ];
            if !other_box_exp.contains(cent) {
                strictly_outside = true;
                break;
            }
            let area = 0.5 * norm3(cross3(sub3(pb, pa), sub3(pc, pa)));
            if area > best_area {
                best_area = area;
                best_centroid = cent;
            }
        }

        let label = if strictly_outside {
            TriClass::Outside
        } else {
            let w = winding_number_indexed(verts, other_tris, best_centroid);
            if w > 0.5 {
                TriClass::Inside
            } else {
                TriClass::Outside
            }
        };

        for &si in &patch {
            classes[si] = Some(label);
        }
    }

    classes
        .into_iter()
        .map(|c| c.unwrap_or(TriClass::Outside))
        .collect()
}

fn point_in_triangle_3d_coplanar(
    p: [f64; 3],
    b0: [f64; 3],
    b1: [f64; 3],
    b2: [f64; 3],
    normal: [f64; 3],
    tol: f64,
) -> bool {
    for (e0, e1) in [(b0, b1), (b1, b2), (b2, b0)] {
        let edge = sub3(e1, e0);
        let len = norm3(edge);
        if len <= 1e-15 {
            return false;
        }
        let inward = cross3(normal, edge);
        let signed_dist = dot3(sub3(p, e0), inward) / len;
        if signed_dist < -tol {
            return false;
        }
    }
    true
}

fn triangle_solid_angle(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let va = sub3(a, p);
    let vb = sub3(b, p);
    let vc = sub3(c, p);
    let la = norm3(va);
    let lb = norm3(vb);
    let lc = norm3(vc);
    if la == 0.0 || lb == 0.0 || lc == 0.0 {
        return 0.0;
    }
    let num = dot3(va, cross3(vb, vc));
    let den = la * lb * lc + dot3(va, vb) * lc + dot3(vb, vc) * la + dot3(vc, va) * lb;
    2.0 * num.atan2(den)
}

fn winding_number_indexed(verts: &[[f64; 3]], tris: &[[usize; 3]], p: [f64; 3]) -> f64 {
    let mut sum = 0.0_f64;
    for &[a, b, c] in tris {
        sum += triangle_solid_angle(p, verts[a], verts[b], verts[c]);
    }
    sum / (4.0 * PI)
}

fn assemble_and_compact(
    verts: &[[f64; 3]],
    sub_a: &[SubTri],
    class_a: &[TriClass],
    sub_b: &[SubTri],
    class_b: &[TriClass],
    op: BooleanOp,
) -> TriMesh {
    let mut kept_raw: Vec<[usize; 3]> = Vec::new();
    for (st, &cl) in sub_a.iter().zip(class_a) {
        match action_for_a(op, cl) {
            Action::Keep => kept_raw.push(st.verts),
            Action::Flip => kept_raw.push([st.verts[0], st.verts[2], st.verts[1]]),
            Action::Drop => {}
        }
    }
    for (st, &cl) in sub_b.iter().zip(class_b) {
        match action_for_b(op, cl) {
            Action::Keep => kept_raw.push(st.verts),
            Action::Flip => kept_raw.push([st.verts[0], st.verts[2], st.verts[1]]),
            Action::Drop => {}
        }
    }

    if kept_raw.is_empty() {
        return TriMesh::default();
    }

    let mut remap: Vec<Option<usize>> = vec![None; verts.len()];
    let mut out_verts: Vec<[f64; 3]> = Vec::new();
    let mut out_tris: Vec<[usize; 3]> = Vec::with_capacity(kept_raw.len());

    for [a, b, c] in kept_raw {
        let mut mapped = [0usize; 3];
        for (slot, old_idx) in mapped.iter_mut().zip([a, b, c]) {
            *slot = match remap[old_idx] {
                Some(new_idx) => new_idx,
                None => {
                    let new_idx = out_verts.len();
                    out_verts.push(verts[old_idx]);
                    remap[old_idx] = Some(new_idx);
                    new_idx
                }
            };
        }
        out_tris.push(mapped);
    }

    TriMesh {
        vertices: out_verts,
        triangles: out_tris,
    }
}
