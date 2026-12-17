//! Point location on a tetrahedral mesh: uniform bucket grid over the bounding box plus a
//! barycentric test with precomputed P1 gradients.

use crate::assembly::p1_gradients;
use crate::mesh::Mesh;

/// Inside tolerance on barycentric coordinates.
pub const BARY_TOL: f64 = 1e-10;

#[derive(Debug, Clone)]
pub struct PointLocator {
    pub lo: [f64; 3],
    pub hi: [f64; 3],
    cell: [f64; 3],
    n: [usize; 3],
    buckets: Vec<Vec<u32>>,
    grads: Vec<[[f64; 3]; 4]>,
}

impl PointLocator {
    pub fn new(mesh: &Mesh) -> Self {
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for p in &mesh.nodes {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let per_axis = ((mesh.tets.len() as f64 / 2.0).cbrt().ceil() as usize).clamp(1, 128);
        let ext = [0, 1, 2].map(|k| (hi[k] - lo[k]).max(1e-300));
        let longest = ext.iter().copied().fold(0.0, f64::max);
        let n = ext.map(|e| ((per_axis as f64 * e / longest).ceil() as usize).max(1));
        let cell = [0, 1, 2].map(|k| ext[k] / n[k] as f64);
        let mut buckets = vec![Vec::new(); n[0] * n[1] * n[2]];
        let to_cell =
            |x: f64, k: usize| (((x - lo[k]) / cell[k]).floor().max(0.0) as usize).min(n[k] - 1);
        for (t, tet) in mesh.tets.iter().enumerate() {
            let mut a = [f64::MAX; 3];
            let mut b = [f64::MIN; 3];
            for &i in tet {
                for k in 0..3 {
                    a[k] = a[k].min(mesh.nodes[i][k]);
                    b[k] = b[k].max(mesh.nodes[i][k]);
                }
            }
            let c0 = [0, 1, 2].map(|k| to_cell(a[k], k));
            let c1 = [0, 1, 2].map(|k| to_cell(b[k], k));
            for z in c0[2]..=c1[2] {
                for y in c0[1]..=c1[1] {
                    for x in c0[0]..=c1[0] {
                        buckets[x + n[0] * (y + n[1] * z)].push(t as u32);
                    }
                }
            }
        }
        let grads = (0..mesh.tets.len())
            .map(|e| p1_gradients(mesh.tet_points(e)).0)
            .collect();
        PointLocator {
            lo,
            hi,
            cell,
            n,
            buckets,
            grads,
        }
    }

    fn bucket(&self, r: [f64; 3]) -> Option<&[u32]> {
        let mut c = [0usize; 3];
        for k in 0..3 {
            let f = (r[k] - self.lo[k]) / self.cell[k];
            if !(-1e-9..=self.n[k] as f64 + 1e-9).contains(&f) {
                return None;
            }
            c[k] = (f.floor().max(0.0) as usize).min(self.n[k] - 1);
        }
        Some(&self.buckets[c[0] + self.n[0] * (c[1] + self.n[1] * c[2])])
    }

    /// Barycentric coordinates of `r` in tetrahedron `t`.
    pub fn bary(&self, mesh: &Mesh, t: usize, r: [f64; 3]) -> [f64; 4] {
        let tet = mesh.tets[t];
        let g = &self.grads[t];
        std::array::from_fn(|i| {
            let p = mesh.nodes[tet[i]];
            1.0 + g[i][0] * (r[0] - p[0]) + g[i][1] * (r[1] - p[1]) + g[i][2] * (r[2] - p[2])
        })
    }

    /// The containing tetrahedron if any; otherwise the candidate of `r`'s bucket with the
    /// largest minimum barycentric coordinate (for extrapolation just outside). Returns the
    /// tetrahedron, its barycentric coordinates and their minimum.
    pub fn best(&self, mesh: &Mesh, r: [f64; 3]) -> Option<(usize, [f64; 4], f64)> {
        let mut best: Option<(usize, [f64; 4], f64)> = None;
        for &t in self.bucket(r)? {
            let l = self.bary(mesh, t as usize, r);
            let m = l.iter().copied().fold(f64::MAX, f64::min);
            if m >= -BARY_TOL {
                return Some((t as usize, l, m));
            }
            if best.as_ref().is_none_or(|b| m > b.2) {
                best = Some((t as usize, l, m));
            }
        }
        best
    }

    /// Containing tetrahedron and barycentric coordinates.
    pub fn locate(&self, mesh: &Mesh, r: [f64; 3]) -> Option<(usize, [f64; 4])> {
        self.best(mesh, r)
            .filter(|b| b.2 >= -BARY_TOL)
            .map(|b| (b.0, b.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{box_mesh, cylinder_mesh};

    #[test]
    fn locates_points_and_rejects_outside() {
        let m = box_mesh([2.0, 1.0, 1.0], [4, 3, 3]);
        let loc = PointLocator::new(&m);
        for r in [
            [0.1, 0.2, 0.3],
            [1.99, 0.99, 0.01],
            [1.0, 0.5, 0.5],
            [0.0, 0.0, 0.0],
        ] {
            let (t, l) = loc.locate(&m, r).unwrap();
            let p = m.tet_points(t);
            for k in 0..3 {
                let x: f64 = (0..4).map(|i| l[i] * p[i][k]).sum();
                assert!((x - r[k]).abs() < 1e-12);
            }
        }
        assert!(loc.locate(&m, [2.5, 0.5, 0.5]).is_none());
        let c = cylinder_mesh(1.0, 2.0, 1.0, 3, 24, 2);
        let lc = PointLocator::new(&c);
        assert!(lc.locate(&c, [0.0, 0.0, 0.5]).is_none(), "hole");
        assert!(lc.locate(&c, [1.5, 0.0, 0.5]).is_some());
    }
}
