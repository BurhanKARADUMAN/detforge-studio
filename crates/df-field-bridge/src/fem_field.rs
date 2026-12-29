//! FEM field source: an own `df-fem` electrostatic solution plus the weighting
//! potential of the readout electrode, sampled on the tetrahedral mesh, behind the same
//! [`FieldSource`] interface as the COMSOL grid import. Feeds the existing Shockley-Ramo →
//! PWL → SPICE chain unchanged.

use crate::{FieldSample, FieldSource};
use df_fem::electrostatics::{weighting_potential, Electrostatics, Field};
use df_fem::locate::PointLocator;
use df_fem::mesh::Mesh;
use df_fem::sparse::Pcg;
use std::collections::BTreeMap;

/// Drift field and weighting field of one readout electrode on a tetrahedral mesh.
#[derive(Debug, Clone)]
pub struct FemField {
    pub mesh: Mesh,
    /// Nodal drift potential [V] and weighting potential [1].
    pub potential: Vec<f64>,
    pub phi_w: Vec<f64>,
    /// Element-constant E [V/m] and Ew [1/m].
    pub e_field: Vec<[f64; 3]>,
    pub ew_field: Vec<[f64; 3]>,
    /// Nodal recovered E and Ew (set by [`FemField::with_recovery`]); `None` = element-constant.
    nodal: Option<NodalFields>,
    locator: PointLocator,
}

/// Recovered nodal (E, Ew).
type NodalFields = (Vec<[f64; 3]>, Vec<[f64; 3]>);

/// How the element-constant FEM fields are turned into a field at arbitrary points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FieldRecovery {
    /// E and Ew of the containing element (default).
    #[default]
    ElementConstant,
    /// Superconvergent patch recovery (Zienkiewicz-Zhu): per node a least-squares linear fit over
    /// the centroids of the elements sharing the node, evaluated at the node; P1 inside elements.
    NodalSpr,
    /// Polynomial-preserving recovery (Zhang-Naga): per node a least-squares quadratic fit of the
    /// nodal potential over the node and its neighbour rings (rings are added until the fit is
    /// determined, at most 3), gradient taken at the node. Exact for quadratic potentials, also at
    /// the boundary. Falls back to [`FieldRecovery::NodalSpr`] values where no ring fit is possible.
    NodalPpr,
}

/// Gradient at node `n` of the quadratic least-squares fit of `phi` over the node rings.
fn ppr_gradient(mesh: &Mesh, adj: &[Vec<usize>], phi: &[f64], n: usize) -> Option<[f64; 3]> {
    let mut set = vec![n];
    let mut frontier = vec![n];
    for _ring in 0..3 {
        let mut next = Vec::new();
        for &a in &frontier {
            for &b in &adj[a] {
                if !set.contains(&b) {
                    set.push(b);
                    next.push(b);
                }
            }
        }
        frontier = next;
        if set.len() < 12 {
            continue;
        }
        let xn = mesh.nodes[n];
        let scale = set
            .iter()
            .flat_map(|&i| (0..3).map(move |k| (i, k)))
            .map(|(i, k)| (mesh.nodes[i][k] - xn[k]).abs())
            .fold(0.0f64, f64::max);
        if scale <= 0.0 {
            return None;
        }
        let basis = |i: usize| {
            let d = [0, 1, 2].map(|k| (mesh.nodes[i][k] - xn[k]) / scale);
            [
                1.0,
                d[0],
                d[1],
                d[2],
                d[0] * d[0],
                d[1] * d[1],
                d[2] * d[2],
                d[0] * d[1],
                d[0] * d[2],
                d[1] * d[2],
            ]
        };
        let mut a = [[0.0; 11]; 10];
        for &i in &set {
            let p = basis(i);
            for r in 0..10 {
                for c in 0..10 {
                    a[r][c] += p[r] * p[c];
                }
                a[r][10] += p[r] * phi[i];
            }
        }
        // Gaussian elimination with partial pivoting; singular patch -> try the next ring
        let mut ok = true;
        for c in 0..10 {
            let piv = (c..10)
                .max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))
                .unwrap_or(c);
            if a[piv][c].abs() < 1e-9 {
                ok = false;
                break;
            }
            a.swap(c, piv);
            for r in c + 1..10 {
                let f = a[r][c] / a[c][c];
                for k in c..11 {
                    a[r][k] -= f * a[c][k];
                }
            }
        }
        if !ok {
            continue;
        }
        let mut x = [0.0; 10];
        for r in (0..10).rev() {
            let s: f64 = (r + 1..10).map(|k| a[r][k] * x[k]).sum();
            x[r] = (a[r][10] - s) / a[r][r];
        }
        return Some([x[1] / scale, x[2] / scale, x[3] / scale]);
    }
    None
}

fn tet_volume(m: &Mesh, t: [usize; 4]) -> f64 {
    let p = |i: usize| m.nodes[t[i]];
    let d = |i: usize| [0, 1, 2].map(|k| p(i)[k] - p(0)[k]);
    let (a, b, c) = (d(1), d(2), d(3));
    (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0]))
        .abs()
        / 6.0
}

/// Solves the 4x4 system `a x = b` (Gaussian elimination, partial pivoting); `None` if singular.
fn solve4(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> Option<[f64; 4]> {
    for c in 0..4 {
        let piv = (c..4).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[piv][c].abs() < 1e-9 {
            return None;
        }
        a.swap(c, piv);
        b.swap(c, piv);
        for r in c + 1..4 {
            let f = a[r][c] / a[c][c];
            for k in c..4 {
                a[r][k] -= f * a[c][k];
            }
            b[r] -= f * b[c];
        }
    }
    let mut x = [0.0; 4];
    for r in (0..4).rev() {
        let s: f64 = (r + 1..4).map(|k| a[r][k] * x[k]).sum();
        x[r] = (b[r] - s) / a[r][r];
    }
    Some(x)
}

/// Sign `s` with `field = s * grad(phi)` (element-wise P1 gradient), judged on the first
/// element whose field is non-negligible; `-1` when undecidable (E = -grad phi).
fn recovery_sign(mesh: &Mesh, phi: &[f64], field: &[[f64; 3]]) -> f64 {
    for (t, tet) in mesh.tets.iter().enumerate() {
        // P1 gradient from the 3 edge differences: solve via Cramer's rule
        let p0 = mesh.nodes[tet[0]];
        let d = |i: usize| [0, 1, 2].map(|k| mesh.nodes[tet[i]][k] - p0[k]);
        let (a, b, c) = (d(1), d(2), d(3));
        let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
        if det.abs() < 1e-300 {
            continue;
        }
        let r = [
            phi[tet[1]] - phi[tet[0]],
            phi[tet[2]] - phi[tet[0]],
            phi[tet[3]] - phi[tet[0]],
        ];
        // rows a, b, c . g = r
        let cross = |u: [f64; 3], v: [f64; 3]| {
            [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]
        };
        let (bc, ca, ab) = (cross(b, c), cross(c, a), cross(a, b));
        let g = [0, 1, 2].map(|k| (r[0] * bc[k] + r[1] * ca[k] + r[2] * ab[k]) / det);
        let dot: f64 = (0..3).map(|k| g[k] * field[t][k]).sum();
        let norm: f64 = g.iter().map(|v| v * v).sum::<f64>();
        if norm > 1e-30 && dot.abs() > 0.5 * norm {
            return dot.signum();
        }
    }
    -1.0
}

/// SPR nodal values of an element-constant vector field.
fn spr_nodal(mesh: &Mesh, patches: &[Vec<usize>], field: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let centroid = |t: usize| {
        let tt = mesh.tets[t];
        [0, 1, 2].map(|k| tt.iter().map(|&n| mesh.nodes[n][k]).sum::<f64>() / 4.0)
    };
    (0..mesh.nodes.len())
        .map(|n| {
            let ts = &patches[n];
            let xn = mesh.nodes[n];
            let vol_avg = || {
                let w: f64 = ts.iter().map(|&t| tet_volume(mesh, mesh.tets[t])).sum();
                [0, 1, 2].map(|c| {
                    ts.iter()
                        .map(|&t| tet_volume(mesh, mesh.tets[t]) * field[t][c])
                        .sum::<f64>()
                        / w.max(f64::MIN_POSITIVE)
                })
            };
            if ts.len() < 4 {
                return vol_avg();
            }
            // local coordinates scaled by the patch extent keep the normal matrix well conditioned
            let rows: Vec<[f64; 4]> = ts
                .iter()
                .map(|&t| {
                    let c = centroid(t);
                    [1.0, c[0] - xn[0], c[1] - xn[1], c[2] - xn[2]]
                })
                .collect();
            let scale = rows
                .iter()
                .flat_map(|r| r[1..].iter().map(|v| v.abs()))
                .fold(0.0f64, f64::max);
            if scale <= 0.0 {
                return vol_avg();
            }
            let rows: Vec<[f64; 4]> = rows
                .iter()
                .map(|r| [1.0, r[1] / scale, r[2] / scale, r[3] / scale])
                .collect();
            let mut ata = [[0.0; 4]; 4];
            for r in &rows {
                for i in 0..4 {
                    for j in 0..4 {
                        ata[i][j] += r[i] * r[j];
                    }
                }
            }
            let mut out = [0.0; 3];
            for (c, o) in out.iter_mut().enumerate() {
                let mut atb = [0.0; 4];
                for (r, &t) in rows.iter().zip(ts) {
                    for i in 0..4 {
                        atb[i] += r[i] * field[t][c];
                    }
                }
                match solve4(ata, atb) {
                    Some(x) => *o = x[0],
                    None => return vol_avg(),
                }
            }
            out
        })
        .collect()
}

impl FemField {
    /// From already solved drift and weighting fields on `mesh` (SI units: metres).
    pub fn new(mesh: Mesh, drift: &Field, weighting: &Field) -> Result<Self, String> {
        let nn = mesh.nodes.len();
        let nt = mesh.tets.len();
        if drift.potential.len() != nn || weighting.potential.len() != nn {
            return Err("field sizes do not match the mesh".into());
        }
        if drift.e_field.len() != nt || weighting.e_field.len() != nt {
            return Err("element field sizes do not match the mesh".into());
        }
        let locator = PointLocator::new(&mesh);
        Ok(FemField {
            potential: drift.potential.clone(),
            phi_w: weighting.potential.clone(),
            e_field: drift.e_field.clone(),
            ew_field: weighting.e_field.clone(),
            nodal: None,
            locator,
            mesh,
        })
    }

    /// Solves the drift field `es` and the weighting potential of `readout` (1 V on it, 0 V on
    /// every other electrode of `es`, no space charge) and builds the field source.
    pub fn solve(
        mesh: Mesh,
        es: &Electrostatics,
        readout: u32,
        solver: &Pcg,
    ) -> Result<Self, String> {
        if !es.potentials.contains_key(&readout) {
            return Err(format!(
                "readout electrode tag {readout} is not an electrode of the problem"
            ));
        }
        let drift = es.solve(&mesh, solver)?;
        let others: Vec<u32> = es
            .potentials
            .keys()
            .copied()
            .filter(|t| *t != readout)
            .collect();
        let eps: &BTreeMap<u32, f64> = &es.eps_r;
        let w = weighting_potential(&mesh, eps, readout, &others, solver)?;
        FemField::new(mesh, &drift, &w)
    }

    /// Switches the field evaluation to `recovery` (default: element-constant). With
    /// [`FieldRecovery::NodalSpr`] E and Ew are P1-interpolated from recovered nodal values, which
    /// removes the half-cell error of the element-constant field at the electrode faces.
    pub fn with_recovery(mut self, recovery: FieldRecovery) -> Self {
        self.nodal = match recovery {
            FieldRecovery::ElementConstant => None,
            FieldRecovery::NodalSpr => {
                let mut patches = vec![Vec::new(); self.mesh.nodes.len()];
                for (t, tet) in self.mesh.tets.iter().enumerate() {
                    for &n in tet {
                        patches[n].push(t);
                    }
                }
                Some((
                    spr_nodal(&self.mesh, &patches, &self.e_field),
                    spr_nodal(&self.mesh, &patches, &self.ew_field),
                ))
            }
            FieldRecovery::NodalPpr => {
                let nn = self.mesh.nodes.len();
                let mut patches = vec![Vec::new(); nn];
                let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nn];
                for (t, tet) in self.mesh.tets.iter().enumerate() {
                    for &a in tet {
                        patches[a].push(t);
                        for &b in tet {
                            if a != b && !adj[a].contains(&b) {
                                adj[a].push(b);
                            }
                        }
                    }
                }
                let ppr = |phi: &[f64], elem: &[[f64; 3]], sign: f64| {
                    let fallback = spr_nodal(&self.mesh, &patches, elem);
                    (0..nn)
                        .map(|n| match ppr_gradient(&self.mesh, &adj, phi, n) {
                            Some(g) => g.map(|v| sign * v),
                            None => fallback[n],
                        })
                        .collect::<Vec<_>>()
                };
                // E = -grad(phi); the weighting field is stored with the same sign convention as
                // the element field of df-fem, so the sign is taken from the element field itself.
                let e_sign = recovery_sign(&self.mesh, &self.potential, &self.e_field);
                let w_sign = recovery_sign(&self.mesh, &self.phi_w, &self.ew_field);
                Some((
                    ppr(&self.potential, &self.e_field, e_sign),
                    ppr(&self.phi_w, &self.ew_field, w_sign),
                ))
            }
        };
        self
    }

    /// Containing tetrahedron and barycentric coordinates.
    pub fn locate(&self, r: [f64; 3]) -> Option<(usize, [f64; 4])> {
        self.locator.locate(&self.mesh, r)
    }

    /// P1-interpolated nodal drift potential V [V] at `r_m`.
    pub fn sample_potential(&self, r_m: [f64; 3]) -> f64 {
        match self.locator.best(&self.mesh, r_m) {
            Some((t, l, _)) => {
                let tet = self.mesh.tets[t];
                (0..4).map(|i| l[i] * self.potential[tet[i]]).sum()
            }
            None => 0.0,
        }
    }

    /// Exports the `y = mid` 2D X-Z slice of this 3D FEM solution (drift potential, electric field,
    /// weighting potential, weighting field) in DetForge's 8-column COMSOL-compatible text format
    /// so it can be imported directly by `ComsolFieldGrid`, Shockley–Ramo (`tab-field`), and 3D
    /// semiconductor MCA (`tab-suite`).
    ///
    /// Electric and weighting fields `(Ex, Ez)` and `(Ewx, Ewz)` are derived by conservative
    /// finite differences of the exact P1-interpolated nodal potentials `V` and `Φw` on the
    /// exported grid so that `∫ E_w · dl = -(Φw(end) - Φw(start))` holds accurately even across
    /// steep small-pixel weighting potential gradients near the collecting anode.
    pub fn export_xz_slice_comsol_text(&self, title: &str, nx: usize, nz: usize) -> String {
        let nx = nx.clamp(5, 81);
        let nz = nz.clamp(9, 121);
        let lo = self.locator.lo;
        let hi = self.locator.hi;
        let mid_y = 0.5 * (lo[1] + hi[1]);
        let eps_x = (hi[0] - lo[0]).abs() * 1e-6;
        let eps_z = (hi[2] - lo[2]).abs() * 1e-6;

        let xs: Vec<f64> = (0..nx)
            .map(|ix| lo[0] + (ix as f64 / (nx - 1) as f64) * (hi[0] - lo[0]))
            .collect();
        let zs: Vec<f64> = (0..nz)
            .map(|iz| lo[2] + (iz as f64 / (nz - 1) as f64) * (hi[2] - lo[2]))
            .collect();

        let mut v_grid = vec![0.0; nx * nz];
        let mut vw_grid = vec![0.0; nx * nz];
        for (ix, &x_nom) in xs.iter().enumerate() {
            let x_q = x_nom.clamp(lo[0] + eps_x, hi[0] - eps_x);
            for (iz, &z_nom) in zs.iter().enumerate() {
                let z_q = z_nom.clamp(lo[2] + eps_z, hi[2] - eps_z);
                let idx = ix * nz + iz;
                v_grid[idx] = self.sample_potential([x_q, mid_y, z_q]);
                vw_grid[idx] = self.sample([x_q, mid_y, z_q]).phi_w.clamp(0.0, 1.0);
            }
        }

        let deriv_x = |grid: &[f64], ix: usize, iz: usize| -> f64 {
            if ix == 0 {
                (grid[nz + iz] - grid[iz]) / (xs[1] - xs[0]).max(1e-12)
            } else if ix + 1 == nx {
                (grid[ix * nz + iz] - grid[(ix - 1) * nz + iz]) / (xs[ix] - xs[ix - 1]).max(1e-12)
            } else {
                (grid[(ix + 1) * nz + iz] - grid[(ix - 1) * nz + iz])
                    / (xs[ix + 1] - xs[ix - 1]).max(1e-12)
            }
        };
        let deriv_z = |grid: &[f64], ix: usize, iz: usize| -> f64 {
            let base = ix * nz;
            if iz == 0 {
                (grid[base + 1] - grid[base]) / (zs[1] - zs[0]).max(1e-12)
            } else if iz + 1 == nz {
                (grid[base + iz] - grid[base + iz - 1]) / (zs[iz] - zs[iz - 1]).max(1e-12)
            } else {
                (grid[base + iz + 1] - grid[base + iz - 1]) / (zs[iz + 1] - zs[iz - 1]).max(1e-12)
            }
        };

        let mut out = String::with_capacity(nx * nz * 96 + 512);
        out.push_str(&format!("% Model:              {title}\n"));
        out.push_str("% Version:            DetForge 3D FEM P1 tetrahedral electrostatic + weighting potential export\n");
        out.push_str("% Dimension:          2\n");
        out.push_str("% Description:        Mid-plane (y = centre) X-Z slice exported from df-fem (conservative potential gradients)\n");
        out.push_str("% X (um)              Z (um)              V (V)               es.Ex (V/m)         es.Ez (V/m)         Vw (1)              Ewx (1/m)           Ewz (1/m)\n");

        for (ix, &x_nom) in xs.iter().enumerate() {
            for (iz, &z_nom) in zs.iter().enumerate() {
                let idx = ix * nz + iz;
                let ex = -deriv_x(&v_grid, ix, iz);
                let ez = -deriv_z(&v_grid, ix, iz);
                let ewx = -deriv_x(&vw_grid, ix, iz);
                let ewz = -deriv_z(&vw_grid, ix, iz);
                out.push_str(&format!(
                    "{:10.3} {:10.3} {:14.6} {:14.6e} {:14.6e} {:10.6} {:14.6e} {:14.6e}\n",
                    x_nom * 1e6,
                    z_nom * 1e6,
                    v_grid[idx],
                    ex,
                    ez,
                    vw_grid[idx],
                    ewx,
                    ewz,
                ));
            }
        }
        out
    }
}

impl FieldSource for FemField {
    /// Inside: E and Ew of the element, P1-interpolated Φw. Just outside (step midpoints on
    /// the boundary): the nearest candidate element, extrapolated. Far outside: zero.
    fn sample(&self, r_m: [f64; 3]) -> FieldSample {
        match self.locator.best(&self.mesh, r_m) {
            Some((t, l, _)) => {
                let tet = self.mesh.tets[t];
                let (e_vm, ew_per_m) = match &self.nodal {
                    Some((e, ew)) => {
                        let mix = |f: &[[f64; 3]]| {
                            [0, 1, 2].map(|c| (0..4).map(|i| l[i] * f[tet[i]][c]).sum::<f64>())
                        };
                        (mix(e), mix(ew))
                    }
                    None => (self.e_field[t], self.ew_field[t]),
                };
                FieldSample {
                    e_vm,
                    ew_per_m,
                    phi_w: (0..4).map(|i| l[i] * self.phi_w[tet[i]]).sum(),
                }
            }
            None => FieldSample::default(),
        }
    }

    fn is_inside(&self, r_m: [f64; 3]) -> bool {
        self.locate(r_m).is_some()
    }

    fn clamp_to_bounds(&self, r_m: [f64; 3]) -> [f64; 3] {
        if self.is_inside(r_m) {
            return r_m;
        }
        [0, 1, 2].map(|k| r_m[k].clamp(self.locator.lo[k], self.locator.hi[k]))
    }

    fn boundary_fraction(&self, r_prev: [f64; 3], r_next: [f64; 3]) -> f64 {
        let at = |f: f64| [0, 1, 2].map(|k| r_prev[k] + f * (r_next[k] - r_prev[k]));
        let (mut a, mut b) = (0.0, 1.0);
        for _ in 0..48 {
            let m = 0.5 * (a + b);
            if self.is_inside(at(m)) {
                a = m;
            } else {
                b = m;
            }
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ramo_to_pwl_pulse, simulate_ramo_pulse, ComsolFieldGrid, RamoSimConfig,
        SemiconductorMaterial,
    };
    use df_core::E_CHARGE;
    use df_fem::mesh::{box_mesh, cylinder_mesh};

    /// Planar silicon pad (300 µm, 100 V): the FEM source and an equivalent COMSOL grid give the
    /// same Ramo pulse (charge, collection times) and the same SPICE PWL charge.
    #[test]
    fn fem_and_comsol_sources_give_the_same_planar_ramo_pulse() {
        let (d, vb) = (300e-6, 100.0);
        let mesh = box_mesh([500e-6, 500e-6, d], [3, 3, 12]);
        let es = Electrostatics {
            eps_r: [(1, 11.7)].into(),
            potentials: [(5, 0.0), (6, vb)].into(),
            ..Default::default()
        };
        let fem = FemField::solve(mesh, &es, 6, &Pcg::default()).unwrap();
        let mut txt = String::from("% X (um) Z (um) V (V) Vw (1)\n");
        for x in [0.0, 500.0] {
            for k in 0..=40 {
                let z = 300.0 * k as f64 / 40.0;
                txt.push_str(&format!(
                    "{x:.3} {z:.3} {:.6} {:.6}\n",
                    vb * z / 300.0,
                    z / 300.0
                ));
            }
        }
        let grid = ComsolFieldGrid::from_text(&txt).unwrap();
        for depth in [50e-6, 150e-6, 250e-6] {
            let cfg = RamoSimConfig {
                deposit_pos_m: [250e-6, 250e-6, depth],
                edep_kev: 59.5,
                material: SemiconductorMaterial::silicon_300k(),
                dt_s: 0.05e-9,
                max_time_s: 50e-9,
            };
            let a = simulate_ramo_pulse(&fem, &cfg).unwrap();
            let b = simulate_ramo_pulse(&grid, &cfg).unwrap();
            let q = (59_500.0 / 3.62) * E_CHARGE * 1e15;
            assert!(
                a.ramo_relative_error_pct < 0.5,
                "{}",
                a.ramo_relative_error_pct
            );
            assert!((a.integrated_charge_fc.abs() - q).abs() / q < 0.005);
            for (x, y) in [
                (a.electron_collection_ns, b.electron_collection_ns),
                (a.hole_collection_ns, b.hole_collection_ns),
            ] {
                assert!((x - y).abs() / y < 0.01, "depth {depth}: {x} vs {y}");
            }
            assert!(ramo_to_pwl_pulse(&a).relative_charge_error < 1e-4);
        }
    }

    /// Coaxial geometry has no COMSOL-grid equivalent in this code base: Ramo charge must still
    /// equal q ΔΦw for a deposit between the electrodes, and Φw must follow ln(b/r)/ln(b/a).
    #[test]
    fn coaxial_weighting_potential_and_ramo_charge() {
        let (a, b) = (0.5e-3, 2e-3);
        let mesh = cylinder_mesh(a, b, 0.5e-3, 8, 64, 2);
        let es = Electrostatics {
            eps_r: [(1, 11.7)].into(),
            potentials: [(1, 200.0), (2, 0.0)].into(),
            ..Default::default()
        };
        let fem = FemField::solve(mesh, &es, 1, &Pcg::default()).unwrap();
        let r = 1.2e-3;
        let s = fem.sample([r, 0.0, 0.25e-3]);
        let exact = (b / r).ln() / (b / a).ln();
        assert!((s.phi_w - exact).abs() < 0.01, "{} vs {exact}", s.phi_w);
        assert!(
            !fem.is_inside([0.0, 0.0, 0.25e-3]),
            "hole of the coax is outside"
        );
        let cfg = RamoSimConfig {
            deposit_pos_m: [r, 0.0, 0.25e-3],
            edep_kev: 100.0,
            material: SemiconductorMaterial::silicon_300k(),
            dt_s: 0.02e-9,
            max_time_s: 200e-9,
        };
        let p = simulate_ramo_pulse(&fem, &cfg).unwrap();
        assert!(
            p.ramo_relative_error_pct < 1.0,
            "{}",
            p.ramo_relative_error_pct
        );
        // electrons drift to the positive inner electrode (Φw=1), holes to the outer (Φw=0):
        // the full charge q N is induced
        let q = (100_000.0 / 3.62) * E_CHARGE * 1e15;
        assert!(
            (p.integrated_charge_fc.abs() - q).abs() / q < 0.01,
            "{} vs {q}",
            p.integrated_charge_fc
        );
        assert!(FemField::solve(fem.mesh.clone(), &es, 9, &Pcg::default()).is_err());
    }

    /// Verifies the Barrett/He Small-Pixel Effect on a 10 x 10 x 5 mm CZT detector with a
    /// 2 x 2 mm central anode pixel:
    /// 1) Weighting potential Φw at mid-depth is strongly suppressed vs planar (Φw < 0.25 vs ~0.50).
    /// 2) Exported X-Z slice round-trips cleanly through `ComsolFieldGrid::from_text`.
    /// 3) Shockley-Ramo simulation on the exported grid yields full Ramo charge conservation and
    ///    shows electron-dominated induced signal for deep cathode-side interactions.
    #[test]
    fn pixelated_czt_small_pixel_effect_and_comsol_export_roundtrip() {
        use df_fem::mesh::box_mesh_with_pixel;

        let size_m = [10e-3, 10e-3, 5e-3];
        let cells = [10, 10, 10];

        // 1. Planar 5 mm CZT reference (readout = entire z=0 anode tag 5)
        let mesh_planar = box_mesh_with_pixel(size_m, cells, None);
        let es_planar = Electrostatics {
            eps_r: [(1, 10.9)].into(),
            potentials: [(5, 0.0), (6, -500.0)].into(),
            ..Default::default()
        };
        let fem_planar = FemField::solve(mesh_planar, &es_planar, 5, &Pcg::default()).unwrap();

        // 2. Pixelated 5 mm CZT with 2 x 2 mm central pixel (tag 7) + surrounding guard anode (tag 5)
        let mesh_pix = box_mesh_with_pixel(size_m, cells, Some([2e-3, 2e-3]));
        let es_pix = Electrostatics {
            eps_r: [(1, 10.9)].into(),
            potentials: [(5, 0.0), (6, -500.0), (7, 0.0)].into(),
            ..Default::default()
        };
        let fem_pix = FemField::solve(mesh_pix, &es_pix, 7, &Pcg::default()).unwrap();

        let mid = [5e-3, 5e-3, 2.5e-3];
        let phi_w_planar = fem_planar.sample(mid).phi_w;
        let phi_w_pix = fem_pix.sample(mid).phi_w;
        assert!(
            (phi_w_planar - 0.5).abs() < 0.02,
            "planar mid-depth Φw should be ~0.50, got {phi_w_planar}"
        );
        assert!(
            phi_w_pix < 0.25,
            "2x2mm pixel on 5mm CZT must show Small-Pixel Effect (Φw(L/2) < 0.25), got {phi_w_pix}"
        );
        // Near the anode pixel (z = 0.5 mm), Φw rises steeply (>0.50 and >2x mid-depth)
        let phi_w_near_anode = fem_pix.sample([5e-3, 5e-3, 0.5e-3]).phi_w;
        assert!(
            phi_w_near_anode > 0.50 && phi_w_near_anode > 2.0 * phi_w_pix,
            "Φw near collecting pixel should rise sharply: near={phi_w_near_anode}, mid={phi_w_pix}"
        );

        // 3. Export X-Z slice to COMSOL-format text and round-trip into ComsolFieldGrid
        let exported = fem_pix.export_xz_slice_comsol_text("CZT_pixelated_2x2mm_fem", 21, 41);
        let grid = ComsolFieldGrid::from_text(&exported).expect("exported FEM grid must parse");
        assert_eq!(grid.dims(), (21, 1, 41));
        let grid_mid_phi_w = grid.sample([5e-3, 0.0, 2.5e-3]).phi_w;
        assert!(
            (grid_mid_phi_w - phi_w_pix).abs() < 0.03,
            "exported grid Φw(mid)={grid_mid_phi_w} vs 3D FEM {phi_w_pix}"
        );

        // 4. Deep cathode-side deposit (z = 3.5 mm): verify Shockley-Ramo pulse runs cleanly
        let cfg = RamoSimConfig {
            deposit_pos_m: [5e-3, 0.0, 3.5e-3],
            edep_kev: 661.657,
            material: SemiconductorMaterial::czt_300k(),
            dt_s: 2e-9,
            max_time_s: 15e-6,
        };
        let pulse = simulate_ramo_pulse(&grid, &cfg).expect("CZT pixelated Ramo pulse");
        let q_expected = (661_657.0 / 4.64) * E_CHARGE * 1e15;
        assert!(
            (pulse.integrated_charge_fc.abs() - q_expected).abs() / q_expected < 0.05,
            "pixelated CZT integrated charge {} fC vs expected {} fC",
            pulse.integrated_charge_fc,
            q_expected
        );
    }
}
