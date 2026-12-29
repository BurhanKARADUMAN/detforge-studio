//! Tetrahedral mesh: nodes, linear (P1) tetrahedra with region tags, tagged boundary
//! triangles, structured box / cylinder generators, Gmsh `.msh` v4 (ASCII) import, quality.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mesh {
    pub nodes: Vec<[f64; 3]>,
    /// Positively oriented tetrahedra (node indices).
    pub tets: Vec<[usize; 4]>,
    /// Region (material) tag per tetrahedron.
    pub tet_tags: Vec<u32>,
    /// Boundary triangles with a boundary tag.
    pub faces: Vec<[usize; 3]>,
    pub face_tags: Vec<u32>,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// Signed volume of a tetrahedron.
pub fn tet_volume(p: [[f64; 3]; 4]) -> f64 {
    dot(sub(p[1], p[0]), cross(sub(p[2], p[0]), sub(p[3], p[0]))) / 6.0
}

/// Mesh quality summary (radius ratio q = 3 r_in / r_circ, 1 for the regular tetrahedron).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Quality {
    pub tets: usize,
    pub nodes: usize,
    pub volume: f64,
    pub min_volume: f64,
    pub min_radius_ratio: f64,
    pub mean_radius_ratio: f64,
    pub max_edge_ratio: f64,
}

impl Mesh {
    pub fn tet_points(&self, t: usize) -> [[f64; 3]; 4] {
        let e = self.tets[t];
        [
            self.nodes[e[0]],
            self.nodes[e[1]],
            self.nodes[e[2]],
            self.nodes[e[3]],
        ]
    }

    /// Flips negatively oriented tetrahedra; errors on degenerate ones.
    pub fn orient(&mut self) -> Result<(), String> {
        for t in 0..self.tets.len() {
            let v = tet_volume(self.tet_points(t));
            if v.abs() < 1e-300 {
                return Err(format!("degenerate tetrahedron {t}"));
            }
            if v < 0.0 {
                self.tets[t].swap(2, 3);
            }
        }
        Ok(())
    }

    /// Triangles that belong to exactly one tetrahedron.
    pub fn boundary_triangles(&self) -> Vec<[usize; 3]> {
        let mut count: HashMap<[usize; 3], ([usize; 3], u32)> = HashMap::new();
        for t in &self.tets {
            for f in [
                [t[1], t[2], t[3]],
                [t[0], t[3], t[2]],
                [t[0], t[1], t[3]],
                [t[0], t[2], t[1]],
            ] {
                let mut k = f;
                k.sort_unstable();
                count.entry(k).or_insert((f, 0)).1 += 1;
            }
        }
        let mut out: Vec<[usize; 3]> = count
            .into_values()
            .filter(|(_, c)| *c == 1)
            .map(|(f, _)| f)
            .collect();
        out.sort_unstable();
        out
    }

    /// Tags every boundary triangle with `tag(centroid)` (0 = untagged, dropped).
    pub fn tag_boundary(&mut self, tag: impl Fn([f64; 3]) -> u32) {
        self.faces.clear();
        self.face_tags.clear();
        for f in self.boundary_triangles() {
            let c = [0, 1, 2]
                .map(|k| (self.nodes[f[0]][k] + self.nodes[f[1]][k] + self.nodes[f[2]][k]) / 3.0);
            let g = tag(c);
            if g != 0 {
                self.faces.push(f);
                self.face_tags.push(g);
            }
        }
    }

    pub fn quality(&self) -> Quality {
        let mut vol = 0.0;
        let mut vmin = f64::MAX;
        let mut qmin = f64::MAX;
        let mut qsum = 0.0;
        let mut emax: f64 = 0.0;
        for t in 0..self.tets.len() {
            let p = self.tet_points(t);
            let v = tet_volume(p);
            vol += v;
            vmin = vmin.min(v);
            // inradius = 3V / surface area; circumradius from the standard formula
            let area: f64 = [[1, 2, 3], [0, 3, 2], [0, 1, 3], [0, 2, 1]]
                .iter()
                .map(|f| 0.5 * norm(cross(sub(p[f[1]], p[f[0]]), sub(p[f[2]], p[f[0]]))))
                .sum();
            let r_in = 3.0 * v / area;
            let (a, b, c) = (sub(p[1], p[0]), sub(p[2], p[0]), sub(p[3], p[0]));
            let num = cross(b, c);
            let num = [0, 1, 2].map(|k| dot(a, a) * num[k]);
            let n2 = cross(c, a);
            let n3 = cross(a, b);
            let w = [0, 1, 2].map(|k| num[k] + dot(b, b) * n2[k] + dot(c, c) * n3[k]);
            let r_circ = norm(w) / (12.0 * v);
            let q = 3.0 * r_in / r_circ;
            qmin = qmin.min(q);
            qsum += q;
            let edges = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)]
                .map(|(i, j)| norm(sub(p[i], p[j])));
            let (lo, hi) = edges
                .iter()
                .fold((f64::MAX, 0.0f64), |(l, h), &e| (l.min(e), h.max(e)));
            emax = emax.max(hi / lo);
        }
        Quality {
            tets: self.tets.len(),
            nodes: self.nodes.len(),
            volume: vol,
            min_volume: vmin,
            min_radius_ratio: qmin,
            mean_radius_ratio: qsum / self.tets.len().max(1) as f64,
            max_edge_ratio: emax,
        }
    }
}

/// Kuhn (Freudenthal) split of a structured hexahedral grid into conforming tetrahedra.
/// `node(i, j, k)` gives the node index; cells are (i, j, k) with i < nx etc.
fn kuhn_tets(
    nx: usize,
    ny: usize,
    nz: usize,
    node: impl Fn(usize, usize, usize) -> usize,
) -> Vec<[usize; 4]> {
    let mut out = Vec::with_capacity(6 * nx * ny * nz);
    let perms = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                for p in perms {
                    let mut c = [i, j, k];
                    let mut tet = [node(c[0], c[1], c[2]); 4];
                    for (s, ax) in p.iter().enumerate() {
                        c[*ax] += 1;
                        tet[s + 1] = node(c[0], c[1], c[2]);
                    }
                    out.push(tet);
                }
            }
        }
    }
    out
}

/// Box [0,lx]×[0,ly]×[0,lz] with nx×ny×nz cells (6 tetrahedra each). Boundary tags:
/// 1 x=0, 2 x=lx, 3 y=0, 4 y=ly, 5 z=0, 6 z=lz. Region tag 1.
pub fn box_mesh(l: [f64; 3], n: [usize; 3]) -> Mesh {
    box_mesh_with_pixel(l, n, None)
}

/// Smooth boundary-layer coordinate map `t in [0, 1] -> [0, 1]` clustering points near `t = 0`.
#[inline]
fn sinh_grade(t: f64, beta: f64) -> f64 {
    if beta <= 1e-6 {
        t
    } else {
        (beta * t).sinh() / beta.sinh()
    }
}

/// Solves `len * sinh_grade(1 / n, beta) = target_h` for `beta >= 0` when `target_h < len / n`.
fn solve_sinh_beta(len: f64, n: usize, target_h: f64) -> f64 {
    let h_unif = len / (n.max(1) as f64);
    if target_h >= h_unif || n <= 1 {
        return 0.0;
    }
    let frac = (target_h / len).clamp(1e-6, 1.0 / (n as f64));
    let mut lo = 0.0_f64;
    let mut hi = 16.0_f64;
    for _ in 0..56 {
        let mid = 0.5 * (lo + hi);
        if sinh_grade(1.0 / (n as f64), mid) > frac {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// Smoothly graded, pixel-edge-aligned 1D coordinates along `[0, len]`.
///
/// Places exact mesh planes on both pixel edges `x0 = (len - pix)/2`, `x1 = (len + pix)/2`, and
/// the pixel center `len/2` (even pixel cell count). Matches the local cell width symmetrically
/// across each pixel edge (`h_in == h_out`) via `sinh` grading so the harmonic Dirichlet midpoint
/// `Phi_w = 0.5` on shared edge nodes has zero first-order `O(h)` area bias and converges
/// smoothly at `O(h^2)` without even/odd mesh oscillation.
fn pixel_aligned_axis(len: f64, pix: f64, n_target: usize) -> Vec<f64> {
    let n_tot = n_target.max(8);
    // Reserve ~1/3 of cells across the pixel (always even: 2 * n_half_pix >= 4) and ~2/3 on
    // the two exterior sides so both pixel edges and pixel center lie on exact node planes while
    // keeping exterior sinh grading mild (aspect ratio <= 3).
    let frac = (pix / len).clamp(1.0 / 3.0, 0.60);
    let raw_half = ((n_tot as f64) * 0.5 * frac).round() as usize;
    let n_half_pix = raw_half.clamp(2, (n_tot / 2).saturating_sub(2).max(2));
    let n_side = ((n_tot.saturating_sub(2 * n_half_pix)) / 2).max(2);

    let a = 0.5 * pix;
    let b = 0.5 * (len - pix);
    let x0 = b;
    let cx = 0.5 * len;
    let x1 = b + pix;

    let h_in_unif = a / (n_half_pix as f64);
    let h_out_unif = b / (n_side as f64);
    let (beta_in, beta_out) = if h_in_unif <= h_out_unif {
        (0.0, solve_sinh_beta(b, n_side, h_in_unif))
    } else {
        (solve_sinh_beta(a, n_half_pix, h_out_unif), 0.0)
    };

    let mut coords = Vec::with_capacity(2 * n_side + 2 * n_half_pix + 1);
    // [0, x0] clustered toward x0
    for i in (1..=n_side).rev() {
        let t = (i as f64) / (n_side as f64);
        coords.push(x0 - b * sinh_grade(t, beta_out));
    }
    coords.push(x0);
    // (x0, cx] clustered toward x0
    for i in 1..=n_half_pix {
        let t = (i as f64) / (n_half_pix as f64);
        coords.push(x0 + a * sinh_grade(t, beta_in));
    }
    // (cx, x1] mirror clustered toward x1
    for i in (0..n_half_pix).rev() {
        let t = (i as f64) / (n_half_pix as f64);
        coords.push(x1 - a * sinh_grade(t, beta_in));
    }
    // (x1, len] mirror clustered toward x1
    for i in 1..=n_side {
        let t = (i as f64) / (n_side as f64);
        coords.push(x1 + b * sinh_grade(t, beta_out));
    }
    // Enforce exact endpoints & midpoint against floating-point rounding
    coords[0] = 0.0;
    coords[n_side] = x0;
    coords[n_side + n_half_pix] = cx;
    coords[n_side + 2 * n_half_pix] = x1;
    let last = coords.len() - 1;
    coords[last] = len;
    coords
}

/// Like [`box_mesh`], optionally tagging a central `[px, py]` rectangular readout pixel on the
/// `z = 0` face with boundary tag `7` (surrounding `z = 0` faces remain tag `5`).
///
/// When `pixel_xy` is specified and strictly smaller than the box footprint, X and Y grid planes
/// are aligned exactly onto the pixel edges `(Lx ± px)/2` and `(Ly ± py)/2` so the discretized
/// pixel area matches `px * py` independently of mesh density.
pub fn box_mesh_with_pixel(l: [f64; 3], n: [usize; 3], pixel_xy: Option<[f64; 2]>) -> Mesh {
    let [nx_req, ny_req, nz] = n.map(|v| v.max(1));
    let xs: Vec<f64> = match pixel_xy {
        Some([px, _]) if px > 0.0 && px < l[0] => pixel_aligned_axis(l[0], px, nx_req),
        _ => (0..=nx_req)
            .map(|i| l[0] * i as f64 / nx_req as f64)
            .collect(),
    };
    let ys: Vec<f64> = match pixel_xy {
        Some([_, py]) if py > 0.0 && py < l[1] => pixel_aligned_axis(l[1], py, ny_req),
        _ => (0..=ny_req)
            .map(|j| l[1] * j as f64 / ny_req as f64)
            .collect(),
    };
    let nx = xs.len() - 1;
    let ny = ys.len() - 1;
    let zs: Vec<f64> = match pixel_xy {
        Some([px, py]) if px > 0.0 && px < l[0] && py > 0.0 && py < l[1] => (0..=nz)
            .map(|k| l[2] * sinh_grade(k as f64 / nz as f64, 0.5))
            .collect(),
        _ => (0..=nz).map(|k| l[2] * k as f64 / nz as f64).collect(),
    };
    let id = |i: usize, j: usize, k: usize| i + (nx + 1) * (j + (ny + 1) * k);
    let mut nodes = Vec::with_capacity((nx + 1) * (ny + 1) * (nz + 1));
    for &z in &zs {
        for &y in &ys {
            for &x in &xs {
                nodes.push([x, y, z]);
            }
        }
    }
    let tets = kuhn_tets(nx, ny, nz, id);
    let mut m = Mesh {
        nodes,
        tet_tags: vec![1; tets.len()],
        tets,
        ..Default::default()
    };
    m.orient().expect("box mesh is non-degenerate");
    let eps = 1e-9 * l.iter().copied().fold(0.0, f64::max);
    let cx = 0.5 * l[0];
    let cy = 0.5 * l[1];
    m.tag_boundary(|c| {
        if c[0] < eps {
            1
        } else if c[0] > l[0] - eps {
            2
        } else if c[1] < eps {
            3
        } else if c[1] > l[1] - eps {
            4
        } else if c[2] < eps {
            if let Some([px, py]) = pixel_xy {
                if (c[0] - cx).abs() <= 0.5 * px + eps && (c[1] - cy).abs() <= 0.5 * py + eps {
                    return 7;
                }
            }
            5
        } else if c[2] > l[2] - eps {
            6
        } else {
            0
        }
    });
    m
}

/// Hollow cylinder r_in ≤ r ≤ r_out, 0 ≤ z ≤ h (axis z) with nr × nθ × nz cells. r_in = 0 gives
/// a solid cylinder (disk by an elliptical square-to-disk map of nθ/4 × nθ/4 cells per side,
/// nr ignored). Boundary tags: 1 inner (r = r_in), 2 outer, 3 z = 0, 4 z = h. Region tag 1.
pub fn cylinder_mesh(r_in: f64, r_out: f64, h: f64, nr: usize, ntheta: usize, nz: usize) -> Mesh {
    let nz = nz.max(1);
    let mut m = Mesh::default();
    if r_in > 0.0 {
        let (nr, nt) = (nr.max(1), ntheta.max(3));
        let id = |i: usize, j: usize, k: usize| i + (nr + 1) * ((j % nt) + nt * k);
        for k in 0..=nz {
            for j in 0..nt {
                let th = std::f64::consts::TAU * j as f64 / nt as f64;
                for i in 0..=nr {
                    let r = r_in + (r_out - r_in) * i as f64 / nr as f64;
                    m.nodes
                        .push([r * th.cos(), r * th.sin(), h * k as f64 / nz as f64]);
                }
            }
        }
        m.tets = kuhn_tets(nr, nt, nz, id);
    } else {
        let s = (ntheta / 4).max(2);
        let id = |i: usize, j: usize, k: usize| i + (s + 1) * (j + (s + 1) * k);
        for k in 0..=nz {
            for j in 0..=s {
                for i in 0..=s {
                    let (u, v) = (
                        2.0 * i as f64 / s as f64 - 1.0,
                        2.0 * j as f64 / s as f64 - 1.0,
                    );
                    let x = u * (1.0 - 0.5 * v * v).sqrt();
                    let y = v * (1.0 - 0.5 * u * u).sqrt();
                    m.nodes
                        .push([r_out * x, r_out * y, h * k as f64 / nz as f64]);
                }
            }
        }
        m.tets = kuhn_tets(s, s, nz, id);
    }
    m.tet_tags = vec![1; m.tets.len()];
    m.orient().expect("cylinder mesh is non-degenerate");
    let eps = 1e-6 * r_out.max(h);
    let ro_edge = r_out * (1.0 - 1e-3);
    m.tag_boundary(|c| {
        let r = (c[0] * c[0] + c[1] * c[1]).sqrt();
        if c[2] < eps {
            3
        } else if c[2] > h - eps {
            4
        } else if r_in > 0.0 && r < 0.5 * (r_in + r_out) {
            1
        } else if r > 0.5 * (r_in + ro_edge) {
            2
        } else {
            0
        }
    });
    m
}

/// Gmsh `.msh` version 4 ASCII: 4-node tetrahedra (type 4) and 3-node triangles (type 2).
/// Tags are the physical group of the element's entity, or the entity tag if it has none.
pub fn read_msh4(text: &str) -> Result<Mesh, String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut phys: HashMap<(u32, i64), u32> = HashMap::new();
    let mut node_index: HashMap<u64, usize> = HashMap::new();
    let mut m = Mesh::default();
    let nums = |l: &str| -> Result<Vec<f64>, String> {
        l.split_whitespace()
            .map(|t| t.parse::<f64>().map_err(|_| format!("bad number '{t}'")))
            .collect()
    };
    let mut seen_format = false;
    while let Some(l) = lines.next() {
        match l {
            "$MeshFormat" => {
                let v = nums(lines.next().ok_or("truncated $MeshFormat")?)?;
                if v.len() < 2 || v[0] < 4.0 || v[0] >= 5.0 {
                    return Err("only .msh version 4 is supported".into());
                }
                if v[1] != 0.0 {
                    return Err("only ASCII .msh is supported".into());
                }
                seen_format = true;
            }
            "$Entities" => {
                let c = nums(lines.next().ok_or("truncated $Entities")?)?;
                let counts = [c[0] as usize, c[1] as usize, c[2] as usize, c[3] as usize];
                for (dim, &n) in counts.iter().enumerate() {
                    for _ in 0..n {
                        let v = nums(lines.next().ok_or("truncated $Entities")?)?;
                        // point: tag x y z nPhys tags… ; others: tag minxyz maxxyz nPhys tags… nBound …
                        let at = if dim == 0 { 4 } else { 7 };
                        let np = *v.get(at).unwrap_or(&0.0) as usize;
                        if np > 0 {
                            phys.insert((dim as u32, v[0] as i64), v[at + 1].abs() as u32);
                        }
                    }
                }
            }
            "$Nodes" => {
                let h = nums(lines.next().ok_or("truncated $Nodes")?)?;
                let blocks = h[0] as usize;
                for _ in 0..blocks {
                    let b = nums(lines.next().ok_or("truncated $Nodes")?)?;
                    let param = b[2] != 0.0;
                    let n = b[3] as usize;
                    let mut tags = Vec::with_capacity(n);
                    for _ in 0..n {
                        tags.push(
                            lines
                                .next()
                                .ok_or("truncated $Nodes")?
                                .parse::<u64>()
                                .map_err(|e| e.to_string())?,
                        );
                    }
                    for t in tags {
                        let v = nums(lines.next().ok_or("truncated $Nodes")?)?;
                        if v.len() < 3 || (param && v.len() < 3) {
                            return Err("node coordinates missing".into());
                        }
                        node_index.insert(t, m.nodes.len());
                        m.nodes.push([v[0], v[1], v[2]]);
                    }
                }
            }
            "$Elements" => {
                let h = nums(lines.next().ok_or("truncated $Elements")?)?;
                for _ in 0..h[0] as usize {
                    let b = nums(lines.next().ok_or("truncated $Elements")?)?;
                    let (dim, ent, ty, n) = (b[0] as u32, b[1] as i64, b[2] as u32, b[3] as usize);
                    let tag = phys
                        .get(&(dim, ent))
                        .copied()
                        .unwrap_or(ent.unsigned_abs() as u32);
                    for _ in 0..n {
                        let v = nums(lines.next().ok_or("truncated $Elements")?)?;
                        let idx = |k: usize| -> Result<usize, String> {
                            let t = *v.get(k).ok_or("element line too short")?;
                            node_index
                                .get(&(t as u64))
                                .copied()
                                .ok_or_else(|| format!("unknown node {t}"))
                        };
                        match ty {
                            4 => {
                                m.tets.push([idx(1)?, idx(2)?, idx(3)?, idx(4)?]);
                                m.tet_tags.push(tag);
                            }
                            2 => {
                                m.faces.push([idx(1)?, idx(2)?, idx(3)?]);
                                m.face_tags.push(tag);
                            }
                            _ => {} // points, lines, higher order: ignored
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if !seen_format {
        return Err("missing $MeshFormat".into());
    }
    if m.tets.is_empty() {
        return Err("no 4-node tetrahedra in the file".into());
    }
    m.orient()?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_mesh_volume_boundary_and_quality() {
        let m = box_mesh([2.0, 1.0, 3.0], [4, 2, 6]);
        let q = m.quality();
        assert_eq!(q.tets, 6 * 4 * 2 * 6);
        assert_eq!(q.nodes, 5 * 3 * 7);
        assert!((q.volume - 6.0).abs() < 1e-12 && q.min_volume > 0.0);
        assert!(q.min_radius_ratio > 0.4, "{q:?}");
        // boundary area per tag
        let area = |tag: u32| -> f64 {
            m.faces
                .iter()
                .zip(&m.face_tags)
                .filter(|(_, t)| **t == tag)
                .map(|(f, _)| {
                    0.5 * norm(cross(
                        sub(m.nodes[f[1]], m.nodes[f[0]]),
                        sub(m.nodes[f[2]], m.nodes[f[0]]),
                    ))
                })
                .sum()
        };
        for (tag, a) in [(1, 3.0), (2, 3.0), (3, 6.0), (4, 6.0), (5, 2.0), (6, 2.0)] {
            assert!((area(tag) - a).abs() < 1e-12, "tag {tag}: {}", area(tag));
        }
        assert_eq!(m.faces.len(), m.boundary_triangles().len());
    }

    #[test]
    fn cylinder_meshes_converge_to_the_exact_volume() {
        let exact = std::f64::consts::PI * (1.0 - 0.25) * 2.0;
        let v = |n: usize| cylinder_mesh(0.5, 1.0, 2.0, n, 8 * n, n).quality().volume;
        let (e1, e2) = ((v(2) - exact).abs(), (v(4) - exact).abs());
        assert!(e2 < e1 / 3.0, "{e1} {e2}"); // polygonal error ~ (Δθ)²
        let m = cylinder_mesh(0.5, 1.0, 2.0, 3, 24, 3);
        assert!(m.quality().min_volume > 0.0);
        for tag in 1..=4 {
            assert!(m.face_tags.contains(&tag), "tag {tag}");
        }
        assert_eq!(
            m.faces.len(),
            m.boundary_triangles().len(),
            "no internal faces"
        );
        let solid = cylinder_mesh(0.0, 1.0, 1.0, 0, 16, 4);
        let q = solid.quality();
        assert!(
            q.min_volume > 0.0 && (q.volume - std::f64::consts::PI).abs() < 0.1,
            "{q:?}"
        );
        assert!(!solid.face_tags.contains(&1));
    }

    #[test]
    fn reads_a_gmsh_v4_file_with_physical_groups() {
        // one tetrahedron (volume entity 1 → physical 7), one triangle (surface 1 → physical 3)
        let msh = "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Entities\n0 0 1 1\n1 0 0 0 1 1 0 1 3 0\n1 0 0 0 1 1 1 1 7 0\n$EndEntities\n$Nodes\n1 4 1 4\n3 1 0 4\n1\n2\n3\n4\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n$EndNodes\n$Elements\n2 2 1 2\n2 1 2 1\n1 1 2 3\n3 1 4 1\n2 1 3 2 4\n$EndElements\n";
        let m = read_msh4(msh).unwrap();
        assert_eq!(m.tets.len(), 1);
        assert_eq!(m.tet_tags, [7]);
        assert_eq!(m.face_tags, [3]);
        assert!(
            (m.quality().volume - 1.0 / 6.0).abs() < 1e-15,
            "re-oriented"
        );
        assert!(read_msh4("$MeshFormat\n2.2 0 8\n$EndMeshFormat\n")
            .unwrap_err()
            .contains("version 4"));
        assert!(read_msh4("$MeshFormat\n4.1 1 8\n$EndMeshFormat\n")
            .unwrap_err()
            .contains("ASCII"));
    }
}
