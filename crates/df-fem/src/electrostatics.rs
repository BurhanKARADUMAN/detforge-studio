//! Electrostatics: −∇·(ε₀ ε_r ∇V) = ρ on a multi-material P1 mesh (SI units: m, V, C/m³).

use crate::assembly::{assemble_scalar, element_gradients, Bc, ScalarProblem};
use crate::mesh::Mesh;
use crate::sparse::{LinearSolver, Pcg, SolveInfo};
use std::collections::BTreeMap;

pub const EPS0: f64 = 8.854_187_812_8e-12;

#[derive(Debug, Clone, Default)]
pub struct Electrostatics {
    /// Relative permittivity per region tag.
    pub eps_r: BTreeMap<u32, f64>,
    /// Free charge density per region [C/m³] (default 0).
    pub rho: BTreeMap<u32, f64>,
    /// Electrode potentials per boundary tag [V]; other boundaries: zero normal D (natural).
    pub potentials: BTreeMap<u32, f64>,
    /// Surface charge density per boundary tag [C/m²] (flux BC).
    pub surface_charge: BTreeMap<u32, f64>,
}

#[derive(Debug, Clone)]
pub struct Field {
    /// Nodal potential [V].
    pub potential: Vec<f64>,
    /// Element electric field E = −∇V [V/m].
    pub e_field: Vec<[f64; 3]>,
    pub solve: SolveInfo,
}

impl Electrostatics {
    pub fn solve(&self, m: &Mesh, solver: &Pcg) -> Result<Field, String> {
        if self.potentials.is_empty() {
            return Err("electrostatics needs at least one electrode potential (Dirichlet)".into());
        }
        // scale by 1/ε₀ (better conditioned numbers): −∇·(ε_r∇V) = ρ/ε₀
        let pb = ScalarProblem {
            k: self.eps_r.clone(),
            source: self.rho.iter().map(|(t, r)| (*t, r / EPS0)).collect(),
            bcs: self
                .potentials
                .iter()
                .map(|(t, v)| (*t, Bc::Dirichlet(*v)))
                .chain(
                    self.surface_charge
                        .iter()
                        .map(|(t, s)| (*t, Bc::Flux(-s / EPS0))),
                )
                .collect(),
        };
        let mut sys = assemble_scalar(m, &pb)?;
        if sys.dirichlet.is_empty() {
            return Err("no mesh face carries an electrode tag".into());
        }
        let d = sys.dirichlet.clone();
        sys.a.apply_dirichlet(&mut sys.rhs, &d);
        let mut v = vec![0.0; m.nodes.len()];
        for &(i, g) in &d {
            v[i] = g;
        }
        let info = solver.solve(&sys.a, &sys.rhs, &mut v);
        if !info.converged {
            return Err(format!("linear solver did not converge: {info:?}"));
        }
        let e_field = element_gradients(m, &v)
            .into_iter()
            .map(|g| g.map(|c| -c))
            .collect();
        Ok(Field {
            potential: v,
            e_field,
            solve: info,
        })
    }
}

/// Weighting potential (Shockley–Ramo) of electrode `tag`: 1 V on it, 0 V on `others`,
/// no space charge.
pub fn weighting_potential(
    m: &Mesh,
    eps_r: &BTreeMap<u32, f64>,
    tag: u32,
    others: &[u32],
    solver: &Pcg,
) -> Result<Field, String> {
    let mut potentials: BTreeMap<u32, f64> = others.iter().map(|t| (*t, 0.0)).collect();
    potentials.insert(tag, 1.0);
    Electrostatics {
        eps_r: eps_r.clone(),
        potentials,
        ..Default::default()
    }
    .solve(m, solver)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::l2_error;
    use crate::mesh::{box_mesh, cylinder_mesh};

    #[test]
    fn parallel_plate_with_two_dielectrics_and_space_charge() {
        // plates at z=0 (tag 5, 0 V) and z=d (tag 6, V0); lower half ε1, upper half ε2.
        let (d, v0) = (1e-3, 100.0);
        let mut m = box_mesh([1e-3, 1e-3, d], [2, 2, 8]);
        for e in 0..m.tets.len() {
            let zc: f64 = m.tet_points(e).iter().map(|p| p[2]).sum::<f64>() / 4.0;
            m.tet_tags[e] = if zc < d / 2.0 { 1 } else { 2 };
        }
        let (e1, e2) = (4.0, 12.0);
        let f = Electrostatics {
            eps_r: [(1, e1), (2, e2)].into(),
            potentials: [(5, 0.0), (6, v0)].into(),
            ..Default::default()
        }
        .solve(&m, &Pcg::default())
        .unwrap();
        // series capacitor: D continuous, E_i = D/ε_i, V0 = (d/2)(E1+E2)
        let d_field = v0 / (d / 2.0 * (1.0 / e1 + 1.0 / e2));
        for (e, ef) in f.e_field.iter().enumerate() {
            let eps = if m.tet_tags[e] == 1 { e1 } else { e2 };
            assert!(
                (-ef[2] - d_field / eps).abs() < 1e-6 * d_field / eps,
                "{ef:?}"
            );
        }
        // uniform space charge, one material: V = V0 z/d + ρ/(2ε) z (d − z) — quadratic,
        // so check convergence of the L2 error instead of exactness
        let rho = 1e-4;
        let err = |n: usize| {
            let m = box_mesh([1e-3, 1e-3, d], [1, 1, n]);
            let f = Electrostatics {
                eps_r: [(1, 1.0)].into(),
                rho: [(1, rho)].into(),
                potentials: [(5, 0.0), (6, v0)].into(),
                ..Default::default()
            }
            .solve(&m, &Pcg::default())
            .unwrap();
            l2_error(&m, &f.potential, |x| {
                v0 * x[2] / d + rho / (2.0 * EPS0) * x[2] * (d - x[2])
            })
        };
        let rate = (err(8) / err(16)).log2();
        assert!((rate - 2.0).abs() < 0.15, "rate {rate}");
    }

    #[test]
    fn coaxial_cylinder_converges_at_second_order() {
        // V(r) = V0 ln(b/r) / ln(b/a), inner (tag 1) at V0, outer (tag 2) grounded
        let (a, b, v0) = (0.5e-3, 2e-3, 10.0);
        let exact = |x: [f64; 3]| {
            let r = (x[0] * x[0] + x[1] * x[1]).sqrt();
            v0 * (b / r).ln() / (b / a).ln()
        };
        let solve = |n: usize| {
            let m = cylinder_mesh(a, b, 0.5e-3, n, 8 * n, 1);
            let f = Electrostatics {
                eps_r: [(1, 1.0)].into(),
                potentials: [(1, v0), (2, 0.0)].into(),
                ..Default::default()
            }
            .solve(&m, &Pcg::default())
            .unwrap();
            // the polygonal boundary is part of the discretization error (also O(h²))
            l2_error(&m, &f.potential, exact)
        };
        let (e1, e2, e3) = (solve(4), solve(8), solve(16));
        let (r1, r2) = ((e1 / e2).log2(), (e2 / e3).log2());
        assert!(
            r2 > 1.8 && r2 < 2.3,
            "rates {r1} {r2} (errors {e1} {e2} {e3})"
        );
    }

    /// Performance target of E1: 100k tetrahedra in < 10 s (run with --release --ignored).
    #[test]
    #[ignore]
    fn electrostatics_100k_tets_under_10s() {
        let t0 = std::time::Instant::now();
        let m = box_mesh([1e-3, 1e-3, 1e-3], [26, 26, 25]); // 101 400 tets
        let f = Electrostatics {
            eps_r: [(1, 11.7)].into(),
            rho: [(1, 1e-3)].into(),
            potentials: [(5, 0.0), (6, 100.0)].into(),
            ..Default::default()
        }
        .solve(&m, &Pcg::default())
        .unwrap();
        let dt = t0.elapsed().as_secs_f64();
        eprintln!(
            "{} tets, {} iterations, {dt:.2} s",
            m.tets.len(),
            f.solve.iterations
        );
        assert!(m.tets.len() >= 100_000 && dt < 10.0);
    }

    #[test]
    fn weighting_potential_is_bounded_and_needs_electrodes() {
        let m = box_mesh([1.0, 1.0, 1.0], [4, 4, 4]);
        let w = weighting_potential(&m, &[(1, 11.0)].into(), 6, &[5], &Pcg::default()).unwrap();
        assert!(w.potential.iter().all(|v| (-1e-9..=1.0 + 1e-9).contains(v)));
        assert!(Electrostatics {
            eps_r: [(1, 1.0)].into(),
            ..Default::default()
        }
        .solve(&m, &Pcg::default())
        .is_err());
    }
}
