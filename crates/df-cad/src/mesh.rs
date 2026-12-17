//! Indexed triangle mesh data structure, STL conversion, and topological/geometric validation.

use crate::transform::Transform3D;
use df_cad_bridge::{LoadedMesh, Triangle};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub(crate) fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn scale3(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub(crate) fn lerp3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [
        a[0] + t * (b[0] - a[0]),
        a[1] + t * (b[1] - a[1]),
        a[2] + t * (b[2] - a[2]),
    ]
}

pub(crate) fn dist2_3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = sub3(a, b);
    dot3(d, d)
}

pub(crate) fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn norm3(a: [f64; 3]) -> f64 {
    dot3(a, a).sqrt()
}

fn is_finite3(p: [f64; 3]) -> bool {
    p.iter().all(|x| x.is_finite())
}

struct EdgeInfo {
    fwd: usize,
    bwd: usize,
    tris: Vec<usize>,
}

/// Topological and geometric validation summary for a [`TriMesh`] (all lengths in millimeters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshValidation {
    pub vertex_count: usize,
    pub edge_count: usize,
    pub triangle_count: usize,
    /// Vertices not referenced by any triangle.
    pub isolated_vertices: usize,
    /// Triangles referencing out-of-range vertex indices or duplicate vertices.
    pub invalid_index_triangles: usize,
    /// Triangles with area below `1e-12 mm^2` (or non-finite coordinates).
    pub degenerate_triangles: usize,
    /// Undirected edges incident to only one triangle (open boundary / hole).
    pub boundary_edges: usize,
    /// Undirected edges incident to three or more triangles, or two triangles with conflicting winding.
    pub non_manifold_edges: usize,
    /// Directed half-edges `(u, v)` appearing more than once (duplicate triangles or flipped neighbours).
    pub inconsistent_winding_edges: usize,
    /// Referenced vertices whose incident triangle fan does not form a single connected component.
    pub non_manifold_vertices: usize,
    /// Number of connected triangle components (via shared edges).
    pub connected_components: usize,
    /// Euler-Poincaré characteristic `V_used - E + F`. Equals `2` for a closed genus-0 sphere/box/cylinder/prism
    /// and `0` for a closed genus-1 torus.
    pub euler_characteristic: i64,
    /// True when the mesh has no invalid/degenerate triangles, every edge is shared by two oppositely
    /// oriented triangles (`boundary_edges == 0`, `non_manifold_edges == 0`, `inconsistent_winding_edges == 0`),
    /// and every referenced vertex has a single connected triangle umbrella (`non_manifold_vertices == 0`).
    pub is_manifold: bool,
    /// True when `is_manifold` holds, `triangle_count >= 4`, and `signed_volume_mm3 > 0` (outward normals).
    pub is_watertight: bool,
    /// Signed enclosed volume `[mm^3]` via the divergence theorem (`> 0` for outward-oriented closed meshes).
    pub signed_volume_mm3: f64,
    /// Absolute enclosed volume `[mm^3]`.
    pub volume_mm3: f64,
    /// Total surface area `[mm^2]`.
    pub surface_area_mm2: f64,
    /// Axis-aligned bounding box minimum corner `[mm]`.
    pub bounds_min_mm: [f64; 3],
    /// Axis-aligned bounding box maximum corner `[mm]`.
    pub bounds_max_mm: [f64; 3],
}

impl MeshValidation {
    /// Human-readable list of violations preventing the mesh from being watertight and outward-oriented.
    pub fn issues(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.triangle_count < 4 {
            out.push(format!(
                "mesh must have at least 4 triangles to enclose a 3D volume (got {})",
                self.triangle_count
            ));
        }
        if self.invalid_index_triangles > 0 {
            out.push(format!(
                "{} triangle(s) have out-of-bounds or repeated vertex indices",
                self.invalid_index_triangles
            ));
        }
        if self.degenerate_triangles > 0 {
            out.push(format!(
                "{} degenerate or non-finite triangle(s)",
                self.degenerate_triangles
            ));
        }
        if self.boundary_edges > 0 {
            out.push(format!(
                "{} open boundary edge(s) (mesh is not closed)",
                self.boundary_edges
            ));
        }
        if self.non_manifold_edges > 0 {
            out.push(format!("{} non-manifold edge(s)", self.non_manifold_edges));
        }
        if self.inconsistent_winding_edges > 0 {
            out.push(format!(
                "{} edge(s) with inconsistent triangle winding",
                self.inconsistent_winding_edges
            ));
        }
        if self.non_manifold_vertices > 0 {
            out.push(format!(
                "{} non-manifold vertex/vertices (pinched fans)",
                self.non_manifold_vertices
            ));
        }
        if self.is_manifold && self.triangle_count >= 4 && self.signed_volume_mm3 <= 0.0 {
            out.push(format!(
                "signed volume must be > 0 for outward normals (got {:.6} mm^3)",
                self.signed_volume_mm3
            ));
        }
        out
    }
}

/// Indexed 3D triangle surface mesh in millimeters, with outward counter-clockwise winding.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TriMesh {
    pub vertices: Vec<[f64; 3]>,
    pub triangles: Vec<[usize; 3]>,
}

impl TriMesh {
    /// Constructs a mesh after checking that all vertex coordinates are finite and all triangle indices
    /// are in range and pairwise distinct.
    pub fn new(vertices: Vec<[f64; 3]>, triangles: Vec<[usize; 3]>) -> Result<Self, String> {
        for (i, v) in vertices.iter().enumerate() {
            if !v.iter().all(|c| c.is_finite()) {
                return Err(format!("vertex {i} has non-finite coordinates: {v:?}"));
            }
        }
        let nv = vertices.len();
        for (ti, &[a, b, c]) in triangles.iter().enumerate() {
            if a >= nv || b >= nv || c >= nv {
                return Err(format!(
                    "triangle {ti} index out of bounds ([{a}, {b}, {c}], vertex_count = {nv})"
                ));
            }
            if a == b || b == c || a == c {
                return Err(format!(
                    "triangle {ti} repeats a vertex index ([{a}, {b}, {c}])"
                ));
            }
        }
        Ok(Self {
            vertices,
            triangles,
        })
    }

    /// Welds an unindexed triangle soup (`df-cad-bridge::Triangle`) into an indexed [`TriMesh`].
    /// Vertices within quantized grid step `weld_tol_mm` (clamped to `>= 1e-9 mm` when positive;
    /// `0.0` welds only bit-identical coordinates after snapping `-0.0` to `+0.0`) share a single index.
    pub fn from_stl_triangles(tris: &[Triangle], weld_tol_mm: f64) -> Result<Self, String> {
        if !weld_tol_mm.is_finite() || weld_tol_mm < 0.0 {
            return Err(format!(
                "weld_tol_mm must be finite and >= 0 (got {weld_tol_mm})"
            ));
        }
        let mut vertices: Vec<[f64; 3]> = Vec::new();
        let mut triangles: Vec<[usize; 3]> = Vec::with_capacity(tris.len());

        if weld_tol_mm == 0.0 {
            let mut map: BTreeMap<[u64; 3], usize> = BTreeMap::new();
            let key = |p: [f64; 3]| -> Result<[u64; 3], String> {
                if !is_finite3(p) {
                    return Err("STL triangle contains NaN or Inf vertex".to_string());
                }
                let canon = |x: f64| {
                    if x == 0.0 {
                        0.0_f64.to_bits()
                    } else {
                        x.to_bits()
                    }
                };
                Ok([canon(p[0]), canon(p[1]), canon(p[2])])
            };
            for t in tris {
                let pts = [t.v0, t.v1, t.v2];
                let keys = [key(pts[0])?, key(pts[1])?, key(pts[2])?];
                if keys[0] == keys[1] || keys[1] == keys[2] || keys[0] == keys[2] {
                    continue;
                }
                let mut idx = [0usize; 3];
                for ((slot, p), k) in idx.iter_mut().zip(pts).zip(keys) {
                    *slot = *map.entry(k).or_insert_with(|| {
                        let id = vertices.len();
                        vertices.push(p);
                        id
                    });
                }
                triangles.push(idx);
            }
        } else {
            let inv = 1.0 / weld_tol_mm.max(1e-9);
            let mut map: BTreeMap<[i64; 3], usize> = BTreeMap::new();
            let key = |p: [f64; 3]| -> Result<[i64; 3], String> {
                if !is_finite3(p) {
                    return Err("STL triangle contains NaN or Inf vertex".to_string());
                }
                let q = |x: f64| -> Result<i64, String> {
                    let s = (x * inv).round();
                    if !s.is_finite() || s.abs() >= i64::MAX as f64 {
                        return Err(format!("coordinate {x} overflows welding grid"));
                    }
                    Ok(s as i64)
                };
                Ok([q(p[0])?, q(p[1])?, q(p[2])?])
            };
            for t in tris {
                let pts = [t.v0, t.v1, t.v2];
                let keys = [key(pts[0])?, key(pts[1])?, key(pts[2])?];
                if keys[0] == keys[1] || keys[1] == keys[2] || keys[0] == keys[2] {
                    continue;
                }
                let mut idx = [0usize; 3];
                for ((slot, p), k) in idx.iter_mut().zip(pts).zip(keys) {
                    *slot = *map.entry(k).or_insert_with(|| {
                        let id = vertices.len();
                        vertices.push(p);
                        id
                    });
                }
                triangles.push(idx);
            }
        }

        if triangles.is_empty() {
            return Err("STL triangle list contains zero non-degenerate triangles".to_string());
        }
        Ok(Self {
            vertices,
            triangles,
        })
    }

    /// Converts a [`LoadedMesh`] (from `df-cad-bridge`) into a welded [`TriMesh`].
    pub fn from_loaded_mesh(loaded: &LoadedMesh, weld_tol_mm: f64) -> Result<Self, String> {
        Self::from_stl_triangles(&loaded.triangles, weld_tol_mm)
    }

    /// Expands indexed triangles into `df-cad-bridge` [`Triangle`] records.
    pub fn to_stl_triangles(&self) -> Vec<Triangle> {
        let nv = self.vertices.len();
        self.triangles
            .iter()
            .filter(|&&[a, b, c]| a < nv && b < nv && c < nv)
            .map(|&[a, b, c]| Triangle {
                v0: self.vertices[a],
                v1: self.vertices[b],
                v2: self.vertices[c],
            })
            .collect()
    }

    /// Encodes the mesh as a standard 80-byte-header little-endian Binary STL buffer.
    /// Note: Binary STL stores `f32` coordinates; use `weld_tol_mm` around `1e-5` when re-importing.
    pub fn to_binary_stl(&self) -> Vec<u8> {
        let tris = self.to_stl_triangles();
        let mut out = Vec::with_capacity(84 + tris.len() * 50);
        let mut header = [0u8; 80];
        let tag = b"DetForge Studio df-cad Binary STL";
        header[..tag.len()].copy_from_slice(tag);
        out.extend_from_slice(&header);
        out.extend_from_slice(&(tris.len() as u32).to_le_bytes());

        for t in &tris {
            let c = cross3(sub3(t.v1, t.v0), sub3(t.v2, t.v0));
            let n = norm3(c).max(1e-30);
            for val in [c[0] / n, c[1] / n, c[2] / n] {
                out.extend_from_slice(&(val as f32).to_le_bytes());
            }
            for v in [t.v0, t.v1, t.v2] {
                for coord in v {
                    out.extend_from_slice(&(coord as f32).to_le_bytes());
                }
            }
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out
    }

    /// Translates every vertex by `offset_mm`.
    pub fn translate(&mut self, offset_mm: [f64; 3]) -> Result<(), String> {
        if !offset_mm.iter().all(|c| c.is_finite()) {
            return Err("translation offset must be finite".to_string());
        }
        for v in &mut self.vertices {
            v[0] += offset_mm[0];
            v[1] += offset_mm[1];
            v[2] += offset_mm[2];
        }
        Ok(())
    }

    /// Rotates every vertex by intrinsic XYZ Euler angles `[rx_deg, ry_deg, rz_deg]` around the origin
    /// (matching `GeometryNode::rotation_deg`).
    pub fn rotate_euler_deg(&mut self, angles_deg: [f64; 3]) -> Result<(), String> {
        if !angles_deg.iter().all(|a| a.is_finite()) {
            return Err("rotation angles must be finite".to_string());
        }
        let (sx, cx) = angles_deg[0].to_radians().sin_cos();
        let (sy, cy) = angles_deg[1].to_radians().sin_cos();
        let (sz, cz) = angles_deg[2].to_radians().sin_cos();
        for v in &mut self.vertices {
            let [x0, y0, z0] = *v;
            // Rx
            let (x1, y1, z1) = (x0, cx * y0 - sx * z0, sx * y0 + cx * z0);
            // Ry
            let (x2, y2, z2) = (cy * x1 + sy * z1, y1, -sy * x1 + cy * z1);
            // Rz
            *v = [cz * x2 - sz * y2, sz * x2 + cz * y2, z2];
        }
        Ok(())
    }

    /// Returns true if the mesh has no triangles.
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// Reverses triangle winding (`[a, b, c] -> [a, c, b]`), flipping all face normals and the sign
    /// of the enclosed volume.
    pub fn flip_winding(&mut self) {
        for t in &mut self.triangles {
            t.swap(1, 2);
        }
    }

    /// Applies an affine [`Transform3D`] in place. If `tf.is_orientation_reversing()` holds
    /// (`det < 0`, e.g. mirror or negative scaling), triangle winding is automatically reversed so
    /// outward normals and positive signed volume are preserved.
    pub fn transform(&mut self, tf: &Transform3D) -> Result<(), String> {
        tf.validate()?;
        for v in &mut self.vertices {
            let p = tf.apply_point(*v);
            if !is_finite3(p) {
                return Err("transformed vertex overflowed to non-finite coordinates".to_string());
            }
            *v = p;
        }
        if tf.is_orientation_reversing() {
            self.flip_winding();
        }
        Ok(())
    }

    /// Returns a transformed copy of this mesh under `tf`.
    pub fn transformed(&self, tf: &Transform3D) -> Result<Self, String> {
        let mut out = self.clone();
        out.transform(tf)?;
        Ok(out)
    }

    /// Rotates every vertex around an arbitrary non-zero `axis` by `angle_deg` degrees.
    pub fn rotate_axis_angle_deg(&mut self, axis: [f64; 3], angle_deg: f64) -> Result<(), String> {
        let tf = Transform3D::rotation_axis_angle_deg(axis, angle_deg)?;
        self.transform(&tf)
    }

    /// Scales every vertex by non-zero `[sx, sy, sz]` (flipping winding automatically when
    /// `sx * sy * sz < 0`).
    pub fn scale(&mut self, factors: [f64; 3]) -> Result<(), String> {
        let tf = Transform3D::scale(factors)?;
        self.transform(&tf)
    }

    /// Uniformly scales every vertex by non-zero `factor`.
    pub fn scale_uniform(&mut self, factor: f64) -> Result<(), String> {
        let tf = Transform3D::uniform_scale(factor)?;
        self.transform(&tf)
    }

    /// Mirrors the mesh across the plane passing through `plane_point_mm` with normal
    /// `plane_normal`, preserving outward orientation and positive volume.
    pub fn mirror(
        &mut self,
        plane_point_mm: [f64; 3],
        plane_normal: [f64; 3],
    ) -> Result<(), String> {
        let tf = Transform3D::mirror(plane_point_mm, plane_normal)?;
        self.transform(&tf)
    }

    /// Signed enclosed volume `[mm^3]` (`> 0` for closed outward-oriented meshes).
    /// Computed relative to the first finite referenced vertex to minimize floating-point cancellation.
    pub fn signed_volume_mm3(&self) -> f64 {
        let nv = self.vertices.len();
        let mut origin: Option<[f64; 3]> = None;
        let mut vol6 = 0.0_f64;
        for &[a, b, c] in &self.triangles {
            if a < nv && b < nv && c < nv {
                let (pa, pb, pc) = (self.vertices[a], self.vertices[b], self.vertices[c]);
                if is_finite3(pa) && is_finite3(pb) && is_finite3(pc) {
                    let o = *origin.get_or_insert(pa);
                    let p0 = sub3(pa, o);
                    let p1 = sub3(pb, o);
                    let p2 = sub3(pc, o);
                    vol6 += dot3(p0, cross3(p1, p2));
                }
            }
        }
        vol6 / 6.0
    }

    /// Total surface area `[mm^2]`.
    pub fn surface_area_mm2(&self) -> f64 {
        let nv = self.vertices.len();
        let mut area = 0.0_f64;
        for &[a, b, c] in &self.triangles {
            if a < nv && b < nv && c < nv {
                let e1 = sub3(self.vertices[b], self.vertices[a]);
                let e2 = sub3(self.vertices[c], self.vertices[a]);
                area += 0.5 * norm3(cross3(e1, e2));
            }
        }
        area
    }

    /// Axis-aligned bounding box `(min_mm, max_mm)` over referenced vertices, or `([0; 3], [0; 3])` if empty.
    pub fn bounds_mm(&self) -> ([f64; 3], [f64; 3]) {
        let nv = self.vertices.len();
        let mut min_v = [f64::INFINITY; 3];
        let mut max_v = [f64::NEG_INFINITY; 3];
        let mut any = false;
        for &[a, b, c] in &self.triangles {
            if a < nv && b < nv && c < nv {
                for idx in [a, b, c] {
                    let p = self.vertices[idx];
                    if p.iter().all(|x| x.is_finite()) {
                        any = true;
                        for k in 0..3 {
                            min_v[k] = min_v[k].min(p[k]);
                            max_v[k] = max_v[k].max(p[k]);
                        }
                    }
                }
            }
        }
        if any {
            (min_v, max_v)
        } else {
            ([0.0; 3], [0.0; 3])
        }
    }

    /// Computes full topological (edge/vertex manifoldness, orientation, components, Euler characteristic)
    /// and geometric (signed volume, surface area, bounding box) validation metrics. Never panics.
    pub fn validate(&self) -> MeshValidation {
        let nv = self.vertices.len();
        let nt = self.triangles.len();

        let mut used_vertex = vec![false; nv];
        let mut invalid_index_triangles = 0usize;
        let mut degenerate_triangles = 0usize;
        let mut valid_tri_indices: Vec<usize> = Vec::with_capacity(nt);

        // Undirected edge (min, max) -> directional counts and incident valid triangle positions
        let mut undirected_edges: BTreeMap<(usize, usize), EdgeInfo> = BTreeMap::new();
        let mut directed_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        let mut vert_tris: Vec<Vec<usize>> = vec![Vec::new(); nv];

        let mut total_area = 0.0_f64;
        let mut ref_origin: Option<[f64; 3]> = None;
        let mut vol6 = 0.0_f64;

        for (raw_idx, &[a, b, c]) in self.triangles.iter().enumerate() {
            if a >= nv || b >= nv || c >= nv || a == b || b == c || a == c {
                invalid_index_triangles += 1;
                continue;
            }
            let (pa, pb, pc) = (self.vertices[a], self.vertices[b], self.vertices[c]);
            if !is_finite3(pa) || !is_finite3(pb) || !is_finite3(pc) {
                degenerate_triangles += 1;
                continue;
            }
            let area = 0.5 * norm3(cross3(sub3(pb, pa), sub3(pc, pa)));
            if !area.is_finite() || area < 1e-12 {
                degenerate_triangles += 1;
                continue;
            }

            let vpos = valid_tri_indices.len();
            valid_tri_indices.push(raw_idx);
            for idx in [a, b, c] {
                used_vertex[idx] = true;
                vert_tris[idx].push(vpos);
            }

            total_area += area;
            let o = *ref_origin.get_or_insert(pa);
            vol6 += dot3(sub3(pa, o), cross3(sub3(pb, o), sub3(pc, o)));

            for (u, v) in [(a, b), (b, c), (c, a)] {
                *directed_counts.entry((u, v)).or_insert(0) += 1;
                let (lo, hi, fwd) = if u < v { (u, v, true) } else { (v, u, false) };
                let entry = undirected_edges
                    .entry((lo, hi))
                    .or_insert_with(|| EdgeInfo {
                        fwd: 0,
                        bwd: 0,
                        tris: Vec::with_capacity(2),
                    });
                if fwd {
                    entry.fwd += 1;
                } else {
                    entry.bwd += 1;
                }
                entry.tris.push(vpos);
            }
        }

        let used_vertices = used_vertex.iter().filter(|&&u| u).count();
        let isolated_vertices = nv.saturating_sub(used_vertices);
        let edge_count = undirected_edges.len();

        let mut boundary_edges = 0usize;
        let mut non_manifold_edges = 0usize;
        for info in undirected_edges.values() {
            let tot = info.fwd + info.bwd;
            if tot == 1 {
                boundary_edges += 1;
            } else if tot != 2 || info.fwd != 1 || info.bwd != 1 {
                non_manifold_edges += 1;
            }
        }
        let inconsistent_winding_edges = directed_counts.values().filter(|&&c| c > 1).count();

        // Connected components over valid triangles sharing an undirected edge.
        let n_valid = valid_tri_indices.len();
        let mut tri_adj: Vec<Vec<usize>> = vec![Vec::new(); n_valid];
        for info in undirected_edges.values() {
            for (i, &ti) in info.tris.iter().enumerate() {
                for &tj in &info.tris[i + 1..] {
                    tri_adj[ti].push(tj);
                    tri_adj[tj].push(ti);
                }
            }
        }
        let mut visited = vec![false; n_valid];
        let mut connected_components = 0usize;
        let mut queue = VecDeque::new();
        for start in 0..n_valid {
            if visited[start] {
                continue;
            }
            connected_components += 1;
            visited[start] = true;
            queue.push_back(start);
            while let Some(cur) = queue.pop_front() {
                for &nb in &tri_adj[cur] {
                    if !visited[nb] {
                        visited[nb] = true;
                        queue.push_back(nb);
                    }
                }
            }
        }

        // Vertex manifoldness: for each used vertex v, its incident triangles must form a single
        // connected component when walking across edges incident to v (detects two cones/tetrahedra
        // pinched at a single shared apex vertex).
        let mut non_manifold_vertices = 0usize;
        for (v, inc) in vert_tris.iter().enumerate() {
            if inc.is_empty() {
                continue;
            }
            let mut local_seen = vec![false; inc.len()];
            local_seen[0] = true;
            queue.clear();
            queue.push_back(0usize);
            let mut reached = 1usize;
            while let Some(li) = queue.pop_front() {
                let t_a = self.triangles[valid_tri_indices[inc[li]]];
                for (lj, &tj_vpos) in inc.iter().enumerate() {
                    if local_seen[lj] {
                        continue;
                    }
                    let t_b = self.triangles[valid_tri_indices[tj_vpos]];
                    if shares_edge_at_vertex(v, t_a, t_b) {
                        local_seen[lj] = true;
                        reached += 1;
                        queue.push_back(lj);
                    }
                }
            }
            if reached != inc.len() {
                non_manifold_vertices += 1;
            }
        }

        let euler_characteristic = used_vertices as i64 - edge_count as i64 + n_valid as i64;
        let signed_volume_mm3 = vol6 / 6.0;
        let positive_volume = signed_volume_mm3.is_finite() && signed_volume_mm3 > 0.0;
        let volume_mm3 = signed_volume_mm3.abs();
        let (bounds_min_mm, bounds_max_mm) = self.bounds_mm();

        let is_manifold = nt > 0
            && invalid_index_triangles == 0
            && degenerate_triangles == 0
            && isolated_vertices == 0
            && boundary_edges == 0
            && non_manifold_edges == 0
            && inconsistent_winding_edges == 0
            && non_manifold_vertices == 0;

        let is_watertight = is_manifold && nt >= 4 && positive_volume;

        MeshValidation {
            vertex_count: nv,
            edge_count,
            triangle_count: nt,
            isolated_vertices,
            invalid_index_triangles,
            degenerate_triangles,
            boundary_edges,
            non_manifold_edges,
            inconsistent_winding_edges,
            non_manifold_vertices,
            connected_components,
            euler_characteristic,
            is_manifold,
            is_watertight,
            signed_volume_mm3,
            volume_mm3,
            surface_area_mm2: total_area,
            bounds_min_mm,
            bounds_max_mm,
        }
    }

    /// Returns [`MeshValidation`] if `is_watertight` holds, or an error listing all violations.
    pub fn ensure_watertight(&self) -> Result<MeshValidation, String> {
        let v = self.validate();
        if v.is_watertight {
            Ok(v)
        } else {
            Err(v.issues().join("; "))
        }
    }
}

fn shares_edge_at_vertex(v: usize, t1: [usize; 3], t2: [usize; 3]) -> bool {
    t1.iter().any(|&u| u != v && t2.contains(&u))
}
