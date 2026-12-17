//! Heat conduction: ρc_p ∂T/∂t − ∇·(k∇T) = q, steady and transient (backward Euler),
//! volumetric heat sources (e.g. SiPM / ASIC power density), fixed temperature, heat flux and
//! convection (Robin) boundaries. SI units: m, s, K (or °C), W.

use crate::assembly::{assemble_scalar, mass_matrix, Bc, ScalarProblem};
use crate::mesh::Mesh;
use crate::sparse::{Csr, LinearSolver, Pcg, SolveInfo, Triplets};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default)]
pub struct Heat {
    /// Thermal conductivity per region [W/(m·K)].
    pub k: BTreeMap<u32, f64>,
    /// Volumetric heat capacity ρ c_p per region [J/(m³·K)] (transient only).
    pub rho_cp: BTreeMap<u32, f64>,
    /// Volumetric heat source per region [W/m³].
    pub source: BTreeMap<u32, f64>,
    /// Boundary conditions per boundary tag: `Dirichlet(T)`, `Flux(q_out W/m²)`,
    /// `Robin { h W/(m²K), u_inf: T_ambient }`. Untagged boundaries are insulated.
    pub bcs: BTreeMap<u32, Bc>,
}

#[derive(Debug, Clone)]
pub struct Transient {
    pub times: Vec<f64>,
    /// Nodal temperature at each saved time.
    pub snapshots: Vec<Vec<f64>>,
    /// Total PCG iterations over all steps.
    pub iterations: usize,
}

fn add_csr(a: &Csr, sa: f64, b: &Csr, sb: f64) -> Csr {
    let mut t = Triplets::new(a.n);
    t.entries.reserve(a.val.len() + b.val.len());
    for (m, s) in [(a, sa), (b, sb)] {
        for i in 0..m.n {
            for k in m.row_ptr[i]..m.row_ptr[i + 1] {
                t.add(i, m.col[k], s * m.val[k]);
            }
        }
    }
    t.to_csr()
}

impl Heat {
    fn problem(&self) -> ScalarProblem {
        ScalarProblem {
            k: self.k.clone(),
            source: self.source.clone(),
            bcs: self.bcs.clone(),
        }
    }

    /// Steady state. Needs at least one Dirichlet or Robin boundary (otherwise singular).
    pub fn steady(&self, m: &Mesh, solver: &Pcg) -> Result<(Vec<f64>, SolveInfo), String> {
        if !self
            .bcs
            .values()
            .any(|b| matches!(b, Bc::Dirichlet(_) | Bc::Robin { .. }))
        {
            return Err("steady heat needs a fixed-temperature or convection boundary".into());
        }
        let mut sys = assemble_scalar(m, &self.problem())?;
        let d = sys.dirichlet.clone();
        sys.a.apply_dirichlet(&mut sys.rhs, &d);
        let t_guess = d.first().map_or_else(
            || {
                self.bcs
                    .values()
                    .find_map(|b| {
                        if let Bc::Robin { u_inf, .. } = b {
                            Some(*u_inf)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0.0)
            },
            |x| x.1,
        );
        let mut t = vec![t_guess; m.nodes.len()];
        for &(i, g) in &d {
            t[i] = g;
        }
        let info = solver.solve(&sys.a, &sys.rhs, &mut t);
        if !info.converged {
            return Err(format!("linear solver did not converge: {info:?}"));
        }
        Ok((t, info))
    }

    /// Backward Euler from `t0` (nodal) with step `dt` for `steps` steps; saves every
    /// `save_every` steps (and the initial state).
    pub fn transient(
        &self,
        m: &Mesh,
        t0: &[f64],
        dt: f64,
        steps: usize,
        save_every: usize,
        solver: &Pcg,
    ) -> Result<Transient, String> {
        if dt <= 0.0 || t0.len() != m.nodes.len() {
            return Err("transient heat needs dt > 0 and one initial value per node".into());
        }
        let sys = assemble_scalar(m, &self.problem())?;
        let mass = mass_matrix(m, &self.rho_cp)?;
        let mut a = add_csr(&mass, 1.0 / dt, &sys.a, 1.0);
        // constant Dirichlet data: eliminate once, keep the right-hand side correction
        let mut corr = vec![0.0; m.nodes.len()];
        a.apply_dirichlet(&mut corr, &sys.dirichlet);
        let fixed: Vec<bool> = {
            let mut f = vec![false; m.nodes.len()];
            for &(i, _) in &sys.dirichlet {
                f[i] = true;
            }
            f
        };
        let mut t = t0.to_vec();
        for &(i, g) in &sys.dirichlet {
            t[i] = g;
        }
        let mut out = Transient {
            times: vec![0.0],
            snapshots: vec![t.clone()],
            iterations: 0,
        };
        let mut rhs = vec![0.0; t.len()];
        let save_every = save_every.max(1);
        for step in 1..=steps {
            mass.matvec(&t, &mut rhs);
            for i in 0..rhs.len() {
                rhs[i] = if fixed[i] {
                    corr[i]
                } else {
                    rhs[i] / dt + sys.rhs[i] + corr[i]
                };
            }
            let info = solver.solve(&a, &rhs, &mut t);
            if !info.converged {
                return Err(format!(
                    "step {step}: linear solver did not converge: {info:?}"
                ));
            }
            out.iterations += info.iterations;
            if step % save_every == 0 || step == steps {
                out.times.push(step as f64 * dt);
                out.snapshots.push(t.clone());
            }
        }
        Ok(out)
    }
}

/// Complementary error function (Numerical Recipes Chebyshev fit, |rel. error| < 1.2e-7).
pub fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let r = t
        * (-z * z - 1.265_512_23
            + t * (1.000_023_68
                + t * (0.374_091_96
                    + t * (0.096_784_18
                        + t * (-0.186_288_06
                            + t * (0.278_868_07
                                + t * (-1.135_203_98
                                    + t * (1.488_515_87
                                        + t * (-0.822_152_23 + t * 0.170_872_77)))))))))
            .exp();
    if x >= 0.0 {
        r
    } else {
        2.0 - r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::l2_error;
    use crate::mesh::box_mesh;

    #[test]
    fn erfc_reference_values() {
        for (x, v) in [
            (0.0, 1.0),
            (0.5, 0.479_500_122),
            (1.0, 0.157_299_207),
            (2.0, 0.004_677_735),
            (-1.0, 1.842_700_793),
        ] {
            assert!((erfc(x) - v).abs() < 2e-7, "erfc({x})");
        }
    }

    /// Rod 0 ≤ x ≤ L with uniform source q, T(0) = 0, convection at x = L:
    /// T = −q x²/(2k) + C x, C = (qL + hqL²/(2k) + h T∞) / (k + hL). L2 rate ≈ 2.
    #[test]
    fn steady_rod_with_source_and_convection_converges_at_second_order() {
        let (l, k, q, h, tinf) = (0.02, 150.0, 2e6, 500.0, 20.0);
        let c = (q * l + h * q * l * l / (2.0 * k) + h * tinf) / (k + h * l);
        let exact = |x: [f64; 3]| -q * x[0] * x[0] / (2.0 * k) + c * x[0];
        let err = |n: usize| {
            let m = box_mesh([l, 2e-3, 2e-3], [n, 1, 1]);
            let pb = Heat {
                k: [(1, k)].into(),
                source: [(1, q)].into(),
                bcs: [(1, Bc::Dirichlet(0.0)), (2, Bc::Robin { h, u_inf: tinf })].into(),
                ..Default::default()
            };
            let (t, _) = pb.steady(&m, &Pcg::default()).unwrap();
            l2_error(&m, &t, exact) / (l * 4e-6f64).sqrt()
        };
        let (e1, e2, e3) = (err(8), err(16), err(32));
        let r = (e2 / e3).log2();
        assert!((r - 2.0).abs() < 0.2, "rate {r} ({e1} {e2} {e3})");
        assert!(e3 < 0.01 * exact([l, 0.0, 0.0]).abs(), "{e3}");
        let insulated = Heat {
            k: [(1, k)].into(),
            ..Default::default()
        };
        assert!(insulated
            .steady(&box_mesh([1.0; 3], [1; 3]), &Pcg::default())
            .is_err());
    }

    /// Semi-infinite slab, surface step to T_s at t = 0: T = T_s erfc(x / (2√(αt))).
    /// Backward Euler with dt ∝ h²: the error falls ~4× when h is halved.
    #[test]
    fn transient_semi_infinite_slab_matches_erfc() {
        let (k, rho_cp, ts, t_end) = (1.0, 1e6, 100.0, 50.0); // α = 1e-6 m²/s, √(αt) ≈ 7 mm
        let l = 0.06;
        let alpha = k / rho_cp;
        let err = |n: usize, steps: usize| {
            let m = box_mesh([l, 1e-3, 1e-3], [n, 1, 1]);
            let pb = Heat {
                k: [(1, k)].into(),
                rho_cp: [(1, rho_cp)].into(),
                bcs: [(1, Bc::Dirichlet(ts))].into(),
                ..Default::default()
            };
            let r = pb
                .transient(
                    &m,
                    &vec![0.0; m.nodes.len()],
                    t_end / steps as f64,
                    steps,
                    steps,
                    &Pcg::default(),
                )
                .unwrap();
            let t = r.snapshots.last().unwrap();
            m.nodes
                .iter()
                .zip(t)
                .map(|(x, v)| (v - ts * erfc(x[0] / (2.0 * (alpha * t_end).sqrt()))).abs())
                .fold(0.0, f64::max)
        };
        let (e1, e2) = (err(60, 25), err(120, 100));
        assert!(e2 < 0.01 * ts, "max error {e2} K");
        assert!(e1 / e2 > 2.5, "{e1} {e2}");
    }

    #[test]
    fn transient_reaches_the_steady_state() {
        let m = box_mesh([0.01, 0.01, 0.002], [4, 4, 2]);
        let pb = Heat {
            k: [(1, 1.0)].into(),
            rho_cp: [(1, 1e5)].into(),
            source: [(1, 1e5)].into(),
            bcs: [(
                5,
                Bc::Robin {
                    h: 1000.0,
                    u_inf: 25.0,
                },
            )]
            .into(),
        };
        let (ts, _) = pb.steady(&m, &Pcg::default()).unwrap();
        let tr = pb
            .transient(
                &m,
                &vec![25.0; m.nodes.len()],
                5.0,
                200,
                50,
                &Pcg::default(),
            )
            .unwrap();
        let last = tr.snapshots.last().unwrap();
        let d = last
            .iter()
            .zip(&ts)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        assert!(d < 1e-3, "{d}");
        assert_eq!(tr.times.len(), 5);
        // energy balance: q V = h A (T̄_bottom − T∞) → 1e5·2e-7 = 1000·1e-4·ΔT → ΔT = 0.2 K
        let bottom: Vec<f64> = m
            .nodes
            .iter()
            .zip(&ts)
            .filter(|(x, _)| x[2] == 0.0)
            .map(|(_, t)| *t)
            .collect();
        let mean = bottom.iter().sum::<f64>() / bottom.len() as f64;
        assert!((mean - 25.2).abs() < 0.01, "{mean}");
    }
}
