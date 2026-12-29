//! P1 element matrices and global assembly: scalar diffusion-type operators
//! −∇·(k∇u) = f with Dirichlet, Neumann (flux) and Robin (h(u − u∞)) boundary conditions,
//! consistent mass matrices, and gradient recovery.

use crate::mesh::{tet_volume, Mesh};
use crate::sparse::{Csr, Triplets};
use std::collections::BTreeMap;

/// Gradients of the four P1 shape functions and the volume of a tetrahedron.
pub fn p1_gradients(p: [[f64; 3]; 4]) -> ([[f64; 3]; 4], f64) {
    let v = tet_volume(p);
    let d = |a: usize, b: usize| [p[b][0] - p[a][0], p[b][1] - p[a][1], p[b][2] - p[a][2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    // ∇φ_i = (face opposite i normal, pointing towards i) / (6V)
    let n0 = cross(d(1, 3), d(1, 2));
    let n1 = cross(d(0, 2), d(0, 3));
    let n2 = cross(d(0, 3), d(0, 1));
    let n3 = cross(d(0, 1), d(0, 2));
    let s = 1.0 / (6.0 * v);
    ([n0, n1, n2, n3].map(|n| n.map(|c| c * s)), v)
}

fn tri_area(m: &Mesh, f: [usize; 3]) -> f64 {
    let (a, b, c) = (m.nodes[f[0]], m.nodes[f[1]], m.nodes[f[2]]);
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let x = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    0.5 * (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt()
}

/// Boundary condition on all faces with one boundary tag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bc {
    /// u = value
    Dirichlet(f64),
    /// outward flux −k ∂u/∂n = q (positive = leaving the domain); 0 = insulated
    Flux(f64),
    /// −k ∂u/∂n = h (u − u_inf)
    Robin { h: f64, u_inf: f64 },
}

/// Scalar problem description: per-region coefficient k and source f, boundary conditions.
#[derive(Debug, Clone, Default)]
pub struct ScalarProblem {
    pub k: BTreeMap<u32, f64>,
    pub source: BTreeMap<u32, f64>,
    pub bcs: BTreeMap<u32, Bc>,
}

/// Assembled system before Dirichlet elimination.
pub struct System {
    pub a: Csr,
    pub rhs: Vec<f64>,
    pub dirichlet: Vec<(usize, f64)>,
}

/// Assembles K u = f (stiffness + Robin terms; sources and fluxes in f) and collects Dirichlet dofs.
pub fn assemble_scalar(m: &Mesh, pb: &ScalarProblem) -> Result<System, String> {
    let n = m.nodes.len();
    let mut t = Triplets::new(n);
    t.entries.reserve(16 * m.tets.len());
    let mut rhs = vec![0.0; n];
    for (e, tet) in m.tets.iter().enumerate() {
        let tag = m.tet_tags[e];
        let k = *pb
            .k
            .get(&tag)
            .ok_or_else(|| format!("no coefficient for region {tag}"))?;
        let (g, v) = p1_gradients(m.tet_points(e));
        for i in 0..4 {
            for j in 0..4 {
                let kij = k * v * (g[i][0] * g[j][0] + g[i][1] * g[j][1] + g[i][2] * g[j][2]);
                t.add(tet[i], tet[j], kij);
            }
        }
        if let Some(f) = pb.source.get(&tag) {
            for &i in tet {
                rhs[i] += f * v / 4.0;
            }
        }
    }
    // Accumulate Dirichlet values per node weighted by incident triangle vertex angle so that
    // nodes shared between adjacent electrodes with distinct potentials (e.g. a readout pixel
    // edge where Phi_w jumps from 1 to 0) receive their exact harmonic boundary limit (0.5 on a
    // straight edge, 0.25 at a 90° corner) instead of depending on face iteration order.
    let mut dir_acc: BTreeMap<usize, (f64, f64, f64, f64)> = BTreeMap::new();
    for (f, tag) in m.faces.iter().zip(&m.face_tags) {
        match pb.bcs.get(tag) {
            None => {} // natural: insulated / zero flux
            Some(Bc::Dirichlet(g)) => {
                let pts = [m.nodes[f[0]], m.nodes[f[1]], m.nodes[f[2]]];
                for local in 0..3 {
                    let i = f[local];
                    let p0 = pts[local];
                    let p1 = pts[(local + 1) % 3];
                    let p2 = pts[(local + 2) % 3];
                    let u = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                    let v = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                    let nu = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
                    let nv = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    let angle = if nu > 0.0 && nv > 0.0 {
                        let cos_a = ((u[0] * v[0] + u[1] * v[1] + u[2] * v[2]) / (nu * nv))
                            .clamp(-1.0, 1.0);
                        cos_a.acos().max(1e-12)
                    } else {
                        1e-12
                    };
                    dir_acc
                        .entry(i)
                        .and_modify(|e| {
                            e.0 += angle * (*g);
                            e.1 += angle;
                            e.2 = e.2.min(*g);
                            e.3 = e.3.max(*g);
                        })
                        .or_insert((angle * (*g), angle, *g, *g));
                }
            }
            Some(Bc::Flux(q)) => {
                let a = tri_area(m, *f);
                for &i in f {
                    rhs[i] -= q * a / 3.0;
                }
            }
            Some(Bc::Robin { h, u_inf }) => {
                let a = tri_area(m, *f);
                for i in 0..3 {
                    rhs[f[i]] += h * u_inf * a / 3.0;
                    for j in 0..3 {
                        t.add(f[i], f[j], h * a / 12.0 * if i == j { 2.0 } else { 1.0 });
                    }
                }
            }
        }
    }
    let dirichlet: Vec<(usize, f64)> = dir_acc
        .into_iter()
        .map(|(i, (sum_wg, sum_w, min_g, max_g))| {
            let val = if (max_g - min_g).abs() <= 1e-12 {
                min_g
            } else {
                sum_wg / sum_w.max(1e-30)
            };
            (i, val)
        })
        .collect();
    Ok(System {
        a: t.to_csr(),
        rhs,
        dirichlet,
    })
}

/// Consistent P1 mass matrix ∫ c φ_i φ_j with per-region c.
pub fn mass_matrix(m: &Mesh, c: &BTreeMap<u32, f64>) -> Result<Csr, String> {
    let mut t = Triplets::new(m.nodes.len());
    for (e, tet) in m.tets.iter().enumerate() {
        let tag = m.tet_tags[e];
        let ce = *c
            .get(&tag)
            .ok_or_else(|| format!("no capacity for region {tag}"))?;
        let v = tet_volume(m.tet_points(e));
        for i in 0..4 {
            for j in 0..4 {
                t.add(
                    tet[i],
                    tet[j],
                    ce * v / 20.0 * if i == j { 2.0 } else { 1.0 },
                );
            }
        }
    }
    Ok(t.to_csr())
}

/// Element-constant gradient of a nodal P1 field (one vector per tetrahedron).
pub fn element_gradients(m: &Mesh, u: &[f64]) -> Vec<[f64; 3]> {
    (0..m.tets.len())
        .map(|e| {
            let (g, _) = p1_gradients(m.tet_points(e));
            let mut out = [0.0; 3];
            for (i, &node) in m.tets[e].iter().enumerate() {
                for c in 0..3 {
                    out[c] += g[i][c] * u[node];
                }
            }
            out
        })
        .collect()
}

/// L2 error ‖u_h − u_exact‖ with a 4-point Gauss rule (degree 2) per tetrahedron.
pub fn l2_error(m: &Mesh, u: &[f64], exact: impl Fn([f64; 3]) -> f64) -> f64 {
    let (a, b) = (0.585_410_196_624_968_5, 0.138_196_601_125_010_5);
    let mut s = 0.0;
    for e in 0..m.tets.len() {
        let p = m.tet_points(e);
        let v = tet_volume(p);
        let ue: Vec<f64> = m.tets[e].iter().map(|&i| u[i]).collect();
        for q in 0..4 {
            let w: [f64; 4] = std::array::from_fn(|i| if i == q { a } else { b });
            let x = [0, 1, 2].map(|c| (0..4).map(|i| w[i] * p[i][c]).sum::<f64>());
            let uh: f64 = (0..4).map(|i| w[i] * ue[i]).sum();
            s += v / 4.0 * (uh - exact(x)).powi(2);
        }
    }
    s.sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::box_mesh;
    use crate::sparse::{LinearSolver, Pcg};

    #[test]
    fn gradients_reproduce_linear_functions_and_mass_sums_to_volume() {
        let p = [
            [0.1, 0.0, 0.0],
            [1.0, 0.2, 0.0],
            [0.0, 1.0, 0.3],
            [0.2, 0.1, 1.0],
        ];
        let (g, v) = p1_gradients(p);
        assert!(v > 0.0);
        let f = |x: [f64; 3]| 2.0 * x[0] - 3.0 * x[1] + 0.5 * x[2] + 1.0;
        for c in 0..3 {
            let grad: f64 = (0..4).map(|i| g[i][c] * f(p[i])).sum();
            assert!((grad - [2.0, -3.0, 0.5][c]).abs() < 1e-12);
        }
        let m = box_mesh([1.0, 2.0, 3.0], [3, 3, 3]);
        let mm = mass_matrix(&m, &[(1, 1.0)].into()).unwrap();
        assert!((mm.val.iter().sum::<f64>() - 6.0).abs() < 1e-12);
    }

    /// Patch test: a linear field with Dirichlet data on the whole boundary is reproduced
    /// exactly; Robin and flux terms balance the analytic flux of a 1D profile.
    #[test]
    fn patch_test_and_flux_robin_balance() {
        let m = box_mesh([1.0, 1.0, 1.0], [4, 4, 4]);
        let lin = |x: [f64; 3]| 1.0 + x[0] - 2.0 * x[1] + 3.0 * x[2];
        let mut sys = assemble_scalar(
            &m,
            &ScalarProblem {
                k: [(1, 2.5)].into(),
                ..Default::default()
            },
        )
        .unwrap();
        let fixed: Vec<(usize, f64)> = m
            .faces
            .iter()
            .flatten()
            .map(|&i| (i, lin(m.nodes[i])))
            .collect();
        sys.a.apply_dirichlet(&mut sys.rhs, &fixed);
        let mut u = vec![0.0; m.nodes.len()];
        assert!(Pcg::default().solve(&sys.a, &sys.rhs, &mut u).converged);
        for (i, x) in m.nodes.iter().enumerate() {
            assert!((u[i] - lin(*x)).abs() < 1e-9);
        }
        // 1D: k=2, u(0)=0 (tag 1), Robin h=4, u_inf=10 at x=1 (tag 2), insulated elsewhere.
        // u = a x, flux k a = h (u_inf − a) → a = h u_inf / (k + h) = 40/6.
        let pb = ScalarProblem {
            k: [(1, 2.0)].into(),
            bcs: [
                (1, Bc::Dirichlet(0.0)),
                (
                    2,
                    Bc::Robin {
                        h: 4.0,
                        u_inf: 10.0,
                    },
                ),
            ]
            .into(),
            ..Default::default()
        };
        let mut sys = assemble_scalar(&m, &pb).unwrap();
        let d = sys.dirichlet.clone();
        sys.a.apply_dirichlet(&mut sys.rhs, &d);
        let mut u = vec![0.0; m.nodes.len()];
        Pcg::default().solve(&sys.a, &sys.rhs, &mut u);
        for (i, x) in m.nodes.iter().enumerate() {
            assert!(
                (u[i] - 40.0 / 6.0 * x[0]).abs() < 1e-8,
                "{} vs {}",
                u[i],
                40.0 / 6.0 * x[0]
            );
        }
        // flux: −k u' = q at x=1 (q = −3: heat entering) → u = 1.5 x
        let pb = ScalarProblem {
            k: [(1, 2.0)].into(),
            bcs: [(1, Bc::Dirichlet(0.0)), (2, Bc::Flux(-3.0))].into(),
            ..Default::default()
        };
        let mut sys = assemble_scalar(&m, &pb).unwrap();
        let d = sys.dirichlet.clone();
        sys.a.apply_dirichlet(&mut sys.rhs, &d);
        let mut u = vec![0.0; m.nodes.len()];
        Pcg::default().solve(&sys.a, &sys.rhs, &mut u);
        for (i, x) in m.nodes.iter().enumerate() {
            assert!((u[i] - 1.5 * x[0]).abs() < 1e-8);
        }
        let g = element_gradients(&m, &u);
        assert!(g
            .iter()
            .all(|v| (v[0] - 1.5).abs() < 1e-8 && v[1].abs() < 1e-8));
    }
}
