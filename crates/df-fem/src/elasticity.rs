//! Linear elasticity: small-strain isotropic solid on P1 tetrahedra, 3 dofs per node,
//! body forces, surface tractions, per-component displacement constraints, thermal strain
//! α ΔT, element stress and von Mises stress. SI units: m, Pa, N, K.

// Dense element algebra reads best with explicit tensor indices.
#![allow(clippy::needless_range_loop)]

use crate::assembly::p1_gradients;
use crate::mesh::Mesh;
use crate::sparse::{Csr, LinearSolver, Pcg, SolveInfo};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    /// Young's modulus [Pa].
    pub young: f64,
    pub poisson: f64,
    /// Linear thermal expansion coefficient [1/K].
    pub alpha: f64,
}

impl Material {
    /// Isotropic stiffness (Voigt order xx, yy, zz, xy, yz, zx; engineering shear strain).
    pub fn d_matrix(&self) -> [[f64; 6]; 6] {
        let (e, nu) = (self.young, self.poisson);
        let lam = e * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
        let mu = e / (2.0 * (1.0 + nu));
        let mut d = [[0.0; 6]; 6];
        for i in 0..3 {
            for j in 0..3 {
                d[i][j] = lam + if i == j { 2.0 * mu } else { 0.0 };
            }
            d[i + 3][i + 3] = mu;
        }
        d
    }
}

#[derive(Debug, Clone, Default)]
pub struct Elasticity {
    pub materials: BTreeMap<u32, Material>,
    /// Body force per region [N/m³].
    pub body_force: BTreeMap<u32, [f64; 3]>,
    /// Surface traction per boundary tag [Pa = N/m²].
    pub tractions: BTreeMap<u32, [f64; 3]>,
    /// Prescribed displacement components per boundary tag [m] (None = free).
    pub fixed: BTreeMap<u32, [Option<f64>; 3]>,
}

#[derive(Debug, Clone)]
pub struct Displacement {
    /// Nodal displacement [m].
    pub u: Vec<[f64; 3]>,
    /// Element stress (Voigt) [Pa].
    pub stress: Vec<[f64; 6]>,
    /// Element von Mises stress [Pa].
    pub von_mises: Vec<f64>,
    pub solve: SolveInfo,
}

/// Strain-displacement rows of node i: ε = Σ B_i u_i.
fn b_matrix(g: [f64; 3]) -> [[f64; 3]; 6] {
    let [x, y, z] = g;
    [
        [x, 0.0, 0.0],
        [0.0, y, 0.0],
        [0.0, 0.0, z],
        [y, x, 0.0],
        [0.0, z, y],
        [z, 0.0, x],
    ]
}

pub fn von_mises(s: &[f64; 6]) -> f64 {
    (0.5 * ((s[0] - s[1]).powi(2) + (s[1] - s[2]).powi(2) + (s[2] - s[0]).powi(2))
        + 3.0 * (s[3] * s[3] + s[4] * s[4] + s[5] * s[5]))
        .sqrt()
}

impl Elasticity {
    /// Solves K u = f. `delta_t` (nodal temperature change from the stress-free state) adds the
    /// thermal strain α ΔT. At least one constraint must remove the rigid-body modes.
    pub fn solve(
        &self,
        m: &Mesh,
        delta_t: Option<&[f64]>,
        solver: &Pcg,
    ) -> Result<Displacement, String> {
        if self.fixed.is_empty() {
            return Err("elasticity needs displacement constraints (rigid-body modes)".into());
        }
        if delta_t.is_some_and(|t| t.len() != m.nodes.len()) {
            return Err("temperature field size does not match the mesh".into());
        }
        let nn = m.nodes.len();
        let mut k = Csr::pattern(nn, &m.tets, 3);
        let mut f = vec![0.0; 3 * nn];
        let mut cache = Vec::with_capacity(m.tets.len());
        for (e, tet) in m.tets.iter().enumerate() {
            let tag = m.tet_tags[e];
            let mat = *self
                .materials
                .get(&tag)
                .ok_or_else(|| format!("no material for region {tag}"))?;
            let d = mat.d_matrix();
            let (g, v) = p1_gradients(m.tet_points(e));
            let b = g.map(b_matrix);
            // DB_j (6×3)
            let db: [[[f64; 3]; 6]; 4] = std::array::from_fn(|j| {
                std::array::from_fn(|r| {
                    std::array::from_fn(|c| (0..6).map(|s| d[r][s] * b[j][s][c]).sum())
                })
            });
            for i in 0..4 {
                for j in 0..4 {
                    for a in 0..3 {
                        for c in 0..3 {
                            let kv: f64 = (0..6).map(|r| b[i][r][a] * db[j][r][c]).sum();
                            k.add(3 * tet[i] + a, 3 * tet[j] + c, v * kv);
                        }
                    }
                }
            }
            if let Some(bf) = self.body_force.get(&tag) {
                for &i in tet {
                    for a in 0..3 {
                        f[3 * i + a] += bf[a] * v / 4.0;
                    }
                }
            }
            let eps_th = delta_t.map_or(0.0, |t| {
                mat.alpha * tet.iter().map(|&i| t[i]).sum::<f64>() / 4.0
            });
            if eps_th != 0.0 {
                // f_i += V B_iᵀ D ε_th, ε_th = α ΔT (1,1,1,0,0,0)
                let s: [f64; 6] =
                    std::array::from_fn(|r| (0..3).map(|c| d[r][c]).sum::<f64>() * eps_th);
                for i in 0..4 {
                    for a in 0..3 {
                        f[3 * tet[i] + a] += v * (0..6).map(|r| b[i][r][a] * s[r]).sum::<f64>();
                    }
                }
            }
            cache.push((b, d, eps_th));
        }
        for (face, tag) in m.faces.iter().zip(&m.face_tags) {
            if let Some(t) = self.tractions.get(tag) {
                let (p0, p1, p2) = (m.nodes[face[0]], m.nodes[face[1]], m.nodes[face[2]]);
                let u = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                let w = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                let x = [
                    u[1] * w[2] - u[2] * w[1],
                    u[2] * w[0] - u[0] * w[2],
                    u[0] * w[1] - u[1] * w[0],
                ];
                let area = 0.5 * (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
                for &i in face {
                    for a in 0..3 {
                        f[3 * i + a] += t[a] * area / 3.0;
                    }
                }
            }
        }
        let mut dir: BTreeMap<usize, f64> = BTreeMap::new();
        for (face, tag) in m.faces.iter().zip(&m.face_tags) {
            if let Some(fx) = self.fixed.get(tag) {
                for &i in face {
                    for (a, v) in fx.iter().enumerate() {
                        if let Some(v) = v {
                            dir.insert(3 * i + a, *v);
                        }
                    }
                }
            }
        }
        if dir.is_empty() {
            return Err("no mesh face carries a constrained boundary tag".into());
        }
        let dir: Vec<(usize, f64)> = dir.into_iter().collect();
        k.apply_dirichlet(&mut f, &dir);
        let mut x = vec![0.0; 3 * nn];
        for &(i, g) in &dir {
            x[i] = g;
        }
        let info = solver.solve(&k, &f, &mut x);
        if !info.converged {
            return Err(format!("linear solver did not converge: {info:?}"));
        }
        let u: Vec<[f64; 3]> = (0..nn)
            .map(|i| [x[3 * i], x[3 * i + 1], x[3 * i + 2]])
            .collect();
        let stress: Vec<[f64; 6]> = m
            .tets
            .iter()
            .zip(&cache)
            .map(|(tet, (b, d, eps_th))| {
                let mut eps = [0.0; 6];
                for i in 0..4 {
                    for r in 0..6 {
                        eps[r] += (0..3).map(|a| b[i][r][a] * u[tet[i]][a]).sum::<f64>();
                    }
                }
                for e in eps.iter_mut().take(3) {
                    *e -= eps_th;
                }
                std::array::from_fn(|r| (0..6).map(|c| d[r][c] * eps[c]).sum())
            })
            .collect();
        let von_mises = stress.iter().map(von_mises).collect();
        Ok(Displacement {
            u,
            stress,
            von_mises,
            solve: info,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::box_mesh;

    const STEEL: Material = Material {
        young: 200e9,
        poisson: 0.3,
        alpha: 12e-6,
    };

    /// Symmetry-plane (roller) constraints on x=0, y=0, z=0: an exact uniaxial state that P1
    /// reproduces exactly — axial bar u = σL/E, lateral contraction ν σ/E, von Mises = σ.
    #[test]
    fn axial_bar_is_exact() {
        let (l, a, p) = (0.1, 0.01, 1e4);
        let m = box_mesh([l, a, a], [6, 2, 2]);
        let el = Elasticity {
            materials: [(1, STEEL)].into(),
            tractions: [(2, [p / (a * a), 0.0, 0.0])].into(),
            fixed: [
                (1, [Some(0.0), None, None]),
                (3, [None, Some(0.0), None]),
                (5, [None, None, Some(0.0)]),
            ]
            .into(),
            ..Default::default()
        };
        let r = el.solve(&m, None, &Pcg::default()).unwrap();
        let sigma = p / (a * a);
        for (x, u) in m.nodes.iter().zip(&r.u) {
            assert!((u[0] - sigma * x[0] / STEEL.young).abs() < 1e-12, "{u:?}");
            assert!((u[1] + STEEL.poisson * sigma * x[1] / STEEL.young).abs() < 1e-12);
        }
        assert!(r.von_mises.iter().all(|v| (v - sigma).abs() < 1e-6 * sigma));
    }

    /// Free thermal expansion with roller constraints: ΔL = α ΔT L, zero stress.
    #[test]
    fn free_thermal_expansion_is_stress_free() {
        let m = box_mesh([0.02, 0.01, 0.005], [4, 2, 2]);
        let el = Elasticity {
            materials: [(1, STEEL)].into(),
            fixed: [
                (1, [Some(0.0), None, None]),
                (3, [None, Some(0.0), None]),
                (5, [None, None, Some(0.0)]),
            ]
            .into(),
            ..Default::default()
        };
        let dt = vec![50.0; m.nodes.len()];
        let r = el.solve(&m, Some(&dt), &Pcg::default()).unwrap();
        for (x, u) in m.nodes.iter().zip(&r.u) {
            for c in 0..3 {
                assert!((u[c] - STEEL.alpha * 50.0 * x[c]).abs() < 1e-12);
            }
        }
        let scale = STEEL.young * STEEL.alpha * 50.0;
        assert!(r.von_mises.iter().all(|v| *v < 1e-9 * scale));
        // fully clamped in x at both ends: σ_x = −E α ΔT (lateral free)
        let el = Elasticity {
            fixed: [
                (1, [Some(0.0), None, None]),
                (2, [Some(0.0), None, None]),
                (3, [None, Some(0.0), None]),
                (5, [None, None, Some(0.0)]),
            ]
            .into(),
            ..el
        };
        let r = el.solve(&m, Some(&dt), &Pcg::default()).unwrap();
        let s = -STEEL.young * STEEL.alpha * 50.0;
        assert!(
            r.stress.iter().all(|t| (t[0] - s).abs() < 1e-6 * s.abs()),
            "{:?}",
            r.stress[0]
        );
    }

    /// Cantilever (L/h = 10), clamped at x=0, tip shear load P: Euler-Bernoulli δ = PL³/(3EI).
    /// P1 tetrahedra lock in bending: the deflection converges from below, pre-asymptotically
    /// on coarse meshes (n = 2 → 4: error ratio 2.4) and towards second order on finer ones
    /// (n = 4 → 8: 3.3). Measured errors: 49 %, 21 %, 6.3 %. Shear deformation adds ≈ 0.4 %
    /// to the 3D deflection for ν = 0.3 at this slenderness.
    #[test]
    fn cantilever_tip_deflection_converges_to_euler_bernoulli() {
        let (l, h, p): (f64, f64, f64) = (0.1, 0.01, 100.0);
        let mat = Material {
            young: 70e9,
            poisson: 0.3,
            alpha: 0.0,
        };
        let ei = mat.young * h.powi(4) / 12.0;
        let eb = p * l.powi(3) / (3.0 * ei);
        let tip = |n: usize| {
            let m = box_mesh([l, h, h], [10 * n, n, n]);
            let el = Elasticity {
                materials: [(1, mat)].into(),
                tractions: [(2, [0.0, 0.0, -p / (h * h)])].into(),
                fixed: [(1, [Some(0.0); 3])].into(),
                ..Default::default()
            };
            let r = el.solve(&m, None, &Pcg::default()).unwrap();
            let tip: Vec<f64> = m
                .nodes
                .iter()
                .zip(&r.u)
                .filter(|(x, _)| x[0] > l * (1.0 - 1e-9))
                .map(|(_, u)| -u[2])
                .collect();
            tip.iter().sum::<f64>() / tip.len() as f64
        };
        let (d1, d2, d3) = (tip(2), tip(4), tip(8));
        let (e1, e2, e3) = (1.0 - d1 / eb, 1.0 - d2 / eb, 1.0 - d3 / eb);
        assert!(e1 > e2 && e2 > e3 && e3 > 0.0, "{e1} {e2} {e3}");
        assert!(e3 < 0.07, "n=8 error {e3}");
        assert!(e2 / e3 > 3.0, "error ratio {} ({e1} {e2} {e3})", e2 / e3);
    }

    #[test]
    fn needs_constraints() {
        let m = box_mesh([1.0; 3], [1; 3]);
        let el = Elasticity {
            materials: [(1, STEEL)].into(),
            ..Default::default()
        };
        assert!(el.solve(&m, None, &Pcg::default()).is_err());
    }
}
