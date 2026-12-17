//! Benchmark (f): observed L2 convergence order of the P1 FEM solvers against analytic solutions.
//!
//!   cargo run --release -p df-fem --example fem_convergence -- out.json
//!
//! Cases (all with exact solutions that P1 elements cannot represent, so the error is pure
//! discretization error): coaxial cylinder potential (curved boundary), parallel plate with
//! uniform space charge, 1D rod with heat source and convection. Expected L2 order: 2 (p + 1).
//! Refinement is uniform in every direction (element aspect ratio kept): a rod with a single element
//! across a 2 mm section, refined only along x, develops an O(h) transverse error at the convective
//! end (lumped source on an asymmetric tetra pattern) and loses the asymptotic order.
use df_fem::assembly::{l2_error, Bc};
use df_fem::electrostatics::Electrostatics;
use df_fem::heat::Heat;
use df_fem::mesh::{box_mesh, cylinder_mesh, Mesh};
use df_fem::sparse::Pcg;
use serde_json::json;

const EPS0: f64 = 8.854_187_812_8e-12;

fn case(
    name: &str,
    exact: &str,
    ns: &[usize],
    solve: impl Fn(usize) -> (Mesh, f64),
) -> serde_json::Value {
    let mut rows = Vec::new();
    let mut prev: Option<(f64, f64)> = None;
    for &n in ns {
        let (m, err) = solve(n);
        let h = 1.0 / n as f64;
        let order = prev.map(|(hp, ep)| (ep / err).ln() / (hp / h).ln());
        eprintln!(
            "{name}: n={n} tets={} L2={err:.4e} order={order:?}",
            m.tets.len()
        );
        rows.push(
            json!({"n": n, "h_rel": h, "tets": m.tets.len(), "l2_error": err, "order": order}),
        );
        prev = Some((h, err));
    }
    let finest = rows.last().and_then(|r| r["order"].as_f64());
    json!({"case": name, "exact": exact, "rows": rows, "finest_order": finest})
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "fem_convergence.json".into());
    // tight solver tolerance: the algebraic error must stay far below the discretization error
    let pcg = Pcg {
        rel_tol: 1e-14,
        max_iter: 200_000,
        ..Pcg::default()
    };

    let (a, b, v0) = (0.5e-3, 2e-3, 10.0);
    let coax = case(
        "electrostatics_coaxial",
        "V = V0 ln(b/r)/ln(b/a)",
        &[4, 8, 16, 32],
        |n| {
            let m = cylinder_mesh(a, b, 0.5e-3, n, 8 * n, n.div_ceil(3));
            let f = Electrostatics {
                eps_r: [(1, 1.0)].into(),
                potentials: [(1, v0), (2, 0.0)].into(),
                ..Default::default()
            }
            .solve(&m, &pcg)
            .unwrap();
            let e = l2_error(&m, &f.potential, |x| {
                let r = (x[0] * x[0] + x[1] * x[1]).sqrt();
                v0 * (b / r).ln() / (b / a).ln()
            });
            (m, e)
        },
    );

    let (d, vp, rho) = (1e-3, 100.0, 1e-4);
    let plate = case(
        "electrostatics_space_charge",
        "V = V0 z/d + rho/(2 eps0) z (d - z)",
        &[4, 8, 16, 32, 64],
        |n| {
            let m = box_mesh([1e-3, 1e-3, d], [1, 1, n]);
            let f = Electrostatics {
                eps_r: [(1, 1.0)].into(),
                rho: [(1, rho)].into(),
                potentials: [(5, 0.0), (6, vp)].into(),
                ..Default::default()
            }
            .solve(&m, &pcg)
            .unwrap();
            let e = l2_error(&m, &f.potential, |x| {
                vp * x[2] / d + rho / (2.0 * EPS0) * x[2] * (d - x[2])
            });
            (m, e)
        },
    );

    let (l, k, q, h, tinf) = (0.02, 150.0, 2e6, 500.0, 20.0);
    let c = (q * l + h * q * l * l / (2.0 * k) + h * tinf) / (k + h * l);
    let rod = case(
        "heat_rod_source_convection",
        "T = -q x^2/(2k) + C x",
        &[8, 16, 32, 64, 128],
        |n| {
            let m = box_mesh([l, 2e-3, 2e-3], [n, n.div_ceil(8), n.div_ceil(8)]);
            let (t, _) = Heat {
                k: [(1, k)].into(),
                source: [(1, q)].into(),
                bcs: [(1, Bc::Dirichlet(0.0)), (2, Bc::Robin { h, u_inf: tinf })].into(),
                ..Default::default()
            }
            .steady(&m, &pcg)
            .unwrap();
            let e = l2_error(&m, &t, |x| -q * x[0] * x[0] / (2.0 * k) + c * x[0]);
            (m, e)
        },
    );

    let doc = json!({
        "schema": "detforge.fem_convergence/v1",
        "element": "P1 tetrahedron",
        "expected_order": 2.0,
        "cases": [coax, plate, rod],
    });
    std::fs::write(&out, serde_json::to_string_pretty(&doc).unwrap() + "\n").unwrap();
    eprintln!("wrote {out}");
}
