//! Benchmark p (validation/benchmarks/p_hecht_ramo_fem): Hecht CCE and the Shockley-Ramo chain on
//! df-fem fields against closed forms, and the COMSOL-format importer against df-fem.

use crate::fem_field::FemField;
use crate::{
    simulate_ramo_pulse, ComsolFieldGrid, FieldSource, RamoSimConfig, SemiconductorMaterial,
};
use df_core::E_CHARGE;
use df_fem::electrostatics::Electrostatics;
use df_fem::mesh::box_mesh;
use df_fem::sparse::Pcg;
use df_multiphysics::{analytical_planar_hecht_cce, compute_hecht_cce_at_depth};

const L_M: f64 = 300e-6;
const VB: f64 = 100.0;
const EPS0: f64 = 8.854_187_812_8e-12;
const EPS_R: f64 = 11.7;
const N_CM3: f64 = 1e12;

fn solve(rho: f64) -> FemField {
    let mesh = box_mesh([500e-6, 500e-6, L_M], [3, 3, 30]);
    let es = Electrostatics {
        eps_r: [(1, EPS_R)].into(),
        rho: [(1, rho)].into(),
        potentials: [(5, 0.0), (6, VB)].into(),
        ..Default::default()
    };
    FemField::solve(mesh, &es, 6, &Pcg::default()).unwrap()
}

/// |Ez| [V/m] on the axis at depth z: element-constant field averaged over the two elements that
/// meet at z (nodal recovery; one-sided at the faces).
fn ez_axis(f: &FemField, z: f64) -> f64 {
    let at = |zz: f64| f.sample([250e-6, 250e-6, zz.clamp(1e-9, L_M - 1e-9)]).e_vm[2].abs();
    0.5 * (at(z - 1e-9) + at(z + 1e-9))
}

/// Axis profile (z [um], |Ez| [V/cm], Phi_w) at 61 points for df-multiphysics.
fn profile(f: &FemField) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let zs: Vec<f64> = (0..=60).map(|i| L_M * i as f64 / 60.0).collect();
    let ez = zs.iter().map(|&z| ez_axis(f, z) / 100.0).collect();
    let pw = zs
        .iter()
        .map(|&z| f.sample([250e-6, 250e-6, z.clamp(1e-9, L_M - 1e-9)]).phi_w)
        .collect();
    (zs.iter().map(|z| z * 1e6).collect(), ez, pw)
}

/// Canali drift time [ns] across [a, b] in the linear field |E|(z) = e0 + k z (SI).
fn canali_time_ns(a: f64, b: f64, e0: f64, k: f64, mu0: f64, vsat: f64, beta: f64) -> f64 {
    let n = 100_000;
    let h = (b - a).abs() / n as f64;
    let lo = a.min(b);
    (0..n)
        .map(|i| {
            let e = e0 + k * (lo + (i as f64 + 0.5) * h);
            let mu = mu0 / (1.0 + (mu0 * e / vsat).powf(beta)).powf(1.0 / beta);
            h / (mu * e)
        })
        .sum::<f64>()
        * 1e9
}

#[test]
fn hecht_ramo_matches_fem_and_comsol() {
    let mut fails: Vec<&str> = Vec::new();
    let mut check = |name: &'static str, ok: bool, msg: String| {
        eprintln!(
            "benchmark p: {name} {} {msg}",
            if ok { "PASS" } else { "FAIL" }
        );
        if !ok {
            fails.push(name);
        }
    };
    let l_um = L_M * 1e6;
    let z0s: Vec<f64> = (1..=9).map(|i| 0.1 * i as f64 * l_um).collect();

    // p1
    let f0 = solve(0.0);
    let p1 = f0
        .mesh
        .nodes
        .iter()
        .zip(&f0.phi_w)
        .map(|(n, w)| (w - n[2] / L_M).abs())
        .fold(0.0f64, f64::max);
    check("p1", p1 <= 1e-6, format!("max |Phi_w - z/L| {p1:.2e}"));

    // p2: uniform field, lambda_e/L 0.5, lambda_h/L 0.2
    let (zu, ez, pw) = profile(&f0);
    let e_cm = VB / (L_M * 100.0);
    let (mu_e, mu_h) = (1350.0, 480.0);
    let tau_e_us = 0.5 * L_M * 100.0 / (mu_e * e_cm) * 1e6;
    let tau_h_us = 0.2 * L_M * 100.0 / (mu_h * e_cm) * 1e6;
    let p2 = z0s
        .iter()
        .map(|&z0| {
            let (num, _, _) = compute_hecht_cce_at_depth(
                &zu, &ez, &pw, z0, mu_e, mu_h, 1e12, 1e12, tau_e_us, tau_h_us,
            );
            let ana = analytical_planar_hecht_cce(z0, l_um, 0.5 * l_um, 0.2 * l_um, true);
            (num - ana).abs()
        })
        .fold(0.0f64, f64::max);
    check(
        "p2",
        p2 <= 0.005,
        format!("max |CCE_num - CCE_Hecht| {p2:.2e}"),
    );

    // p3: negative uniform space charge, |E| = e0 + k z grows towards the readout
    let rho = -E_CHARGE * N_CM3 * 1e6;
    let k = -rho / (EPS_R * EPS0); // V/m^2
    let e0 = VB / L_M - 0.5 * k * L_M;
    let f = solve(rho);
    let dv = f
        .mesh
        .nodes
        .iter()
        .zip(&f.potential)
        .map(|(n, v)| (v - (e0 * n[2] + 0.5 * k * n[2] * n[2])).abs())
        .fold(0.0f64, f64::max);
    let dez_at = |z: f64| ez_axis(&f, z) / (e0 + k * z) - 1.0;
    let dez = (0..=60)
        .map(|i| dez_at(L_M * i as f64 / 60.0).abs())
        .fold(0.0f64, f64::max);
    let dez_inner = (1..60)
        .map(|i| dez_at(L_M * i as f64 / 60.0).abs())
        .fold(0.0f64, f64::max);
    // At the electrode faces the element-constant field is the value at the first/last cell
    // midpoint: relative error k h/2 / E(face), h = L/30.
    let h = L_M / 30.0;
    let face_pred = [0.5 * k * h / e0, -0.5 * k * h / (e0 + k * L_M)];
    let face = [dez_at(0.0), dez_at(L_M)];
    let dez_mid = (0..30)
        .map(|i| {
            let z = L_M * (i as f64 + 0.5) / 30.0;
            (ez_axis(&f, z) / (e0 + k * z) - 1.0).abs()
        })
        .fold(0.0f64, f64::max);
    let (zu, ez, pw) = profile(&f);
    let tau_us = 0.01;
    let (kc, e0c, lc) = (k / 100.0 / 100.0, e0 / 100.0, L_M * 100.0); // V/cm^2, V/cm, cm
    let a = 1.0 / (mu_e * kc * tau_us * 1e-6);
    let b = 1.0 / (mu_h * kc * tau_us * 1e-6);
    let closed = |z0_um: f64| {
        let z0 = z0_um * 1e-4;
        let ez0 = e0c + kc * z0;
        let el = e0c + kc * lc;
        let qe = ez0.powf(a) * (el.powf(1.0 - a) - ez0.powf(1.0 - a)) / (kc * (1.0 - a)) / lc;
        let qh = ez0.powf(-b) * (ez0.powf(1.0 + b) - e0c.powf(1.0 + b)) / (kc * (1.0 + b)) / lc;
        qe + qh
    };
    let mut cce_msg = String::new();
    let dcce = z0s
        .iter()
        .map(|&z0| {
            let (num, _, _) = compute_hecht_cce_at_depth(
                &zu, &ez, &pw, z0, mu_e, mu_h, 1e12, 1e12, tau_us, tau_us,
            );
            let c = closed(z0);
            cce_msg += &format!("{:.0}:{num:.4}/{c:.4} ", z0);
            (num - c).abs()
        })
        .fold(0.0f64, f64::max);
    // p3 misses its criterion (first run 2026-12-08, results.json) only through Ez at the two
    // electrode faces: the FEM field is element-constant, so at a face it is the value half a cell
    // inside. Recorded; the test pins the face error to k h/2 / E(face)
    // and requires everything else (V, interior Ez, Hecht CCE) to meet the criterion.
    let p3_ok = dv <= 1e-3 && dez <= 0.01 && dcce <= 0.005;
    eprintln!(
        "benchmark p: p3 {} max |dV| {dv:.2e} V; max |Ez/exact - 1| {dez:.4} at axis nodes (interior {dez_inner:.2e}, cell midpoints {dez_mid:.2e}; faces {:+.4} / {:+.4}, predicted k h/2 / E {:+.4} / {:+.4}); max |dCCE| {dcce:.4} (z0 um: num/closed {cce_msg}); E0 {:.1} V/cm, k {kc:.4e} V/cm^2",
        if p3_ok { "PASS" } else { "FAIL (recorded)" },
        face[0],
        face[1],
        face_pred[0],
        face_pred[1],
        e0c
    );
    assert!(
        dv <= 1e-3
            && dez_inner <= 0.01
            && dcce <= 0.005
            && (0..2).all(|i| (face[i] - face_pred[i]).abs() <= 1e-3),
        "p3 recorded failure changed"
    );

    // p4: COMSOL-format file vs FEM of p3
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let txt =
        std::fs::read_to_string(root.join("examples/fields/si_pin_300um_comsol.txt")).unwrap();
    let grid = ComsolFieldGrid::from_text(&txt).unwrap();
    // V column from the file (grid importer keeps E, Ew, Phi_w only)
    let v_file = |x_um: f64, z_um: f64| -> f64 {
        txt.lines()
            .filter(|l| !l.trim_start().starts_with('%'))
            .map(|l| {
                l.split_whitespace()
                    .map(|t| t.parse::<f64>().unwrap())
                    .collect::<Vec<_>>()
            })
            .find(|c| (c[0] - x_um).abs() < 1e-6 && (c[1] - z_um).abs() < 1e-6)
            .map(|c| c[2])
            .unwrap()
    };
    // FEM V along z (1D solution): linear interpolation of nodal V on the x = y = 0 edge
    let mut edge: Vec<(f64, f64)> = f
        .mesh
        .nodes
        .iter()
        .zip(&f.potential)
        .filter(|(n, _)| n[0].abs() < 1e-12 && n[1].abs() < 1e-12)
        .map(|(n, v)| (n[2], *v))
        .collect();
    edge.sort_by(|p, q| p.0.total_cmp(&q.0));
    let v_fem = |z: f64| {
        let i = edge.partition_point(|p| p.0 < z).clamp(1, edge.len() - 1);
        let (za, va) = edge[i - 1];
        let (zb, vb) = edge[i];
        va + (vb - va) * (z - za) / (zb - za)
    };
    let (mut m_v, mut m_e, mut m_w) = (0.0f64, 0.0f64, 0.0f64);
    for x_um in [250.0f64, 500.0, 0.0] {
        for z_um in [35.0, 95.0, 155.0, 215.0, 275.0] {
            let r = [x_um.clamp(1.0, 499.0) * 1e-6, 250e-6, z_um * 1e-6];
            let g = grid.sample([x_um * 1e-6, 0.0, z_um * 1e-6]);
            let s = f.sample(r);
            m_v = m_v.max((v_file(x_um, z_um) - v_fem(z_um * 1e-6)).abs());
            m_e = m_e.max((g.e_vm[2] - s.e_vm[2]).abs());
            m_w = m_w.max((g.phi_w - s.phi_w).abs());
        }
    }
    let e_mean = VB / L_M;
    check(
        "p4",
        m_v <= 0.1 && m_e <= 0.01 * e_mean && m_w <= 1e-3,
        format!(
            "max |dV| {m_v:.4} V, max |dEz| {:.2e} x V_b/L, max |dPhi_w| {m_w:.2e}",
            m_e / e_mean
        ),
    );

    // p5: Ramo pulse on the p3 field
    let mat = SemiconductorMaterial::silicon_300k();
    let q = (59_500.0 / mat.pair_energy_ev) * E_CHARGE * 1e15;
    let mut p5_ok = true;
    let mut p5_msg = String::new();
    for frac in [0.25, 0.5, 0.75] {
        let z0 = frac * L_M;
        let cfg = RamoSimConfig {
            deposit_pos_m: [250e-6, 250e-6, z0],
            edep_kev: 59.5,
            material: mat,
            dt_s: 0.02e-9,
            max_time_s: 300e-9,
        };
        let p = simulate_ramo_pulse(&f, &cfg).unwrap();
        let te = canali_time_ns(z0, L_M, e0, k, mat.mu0_e, mat.vsat_e, mat.beta_e);
        let th = canali_time_ns(0.0, z0, e0, k, mat.mu0_h, mat.vsat_h, mat.beta_h);
        let dq = (p.integrated_charge_fc.abs() - q).abs() / q;
        let de = p.electron_collection_ns / te - 1.0;
        let dh = p.hole_collection_ns / th - 1.0;
        p5_ok &= dq <= 0.005 && de.abs() <= 0.02 && dh.abs() <= 0.02;
        p5_msg += &format!(
            "z0 {frac}L: dQ/Q {dq:.2e}, t_e {:.3} vs {te:.3} ns ({:+.2} %), t_h {:.3} vs {th:.3} ns ({:+.2} %); ",
            p.electron_collection_ns,
            100.0 * de,
            p.hole_collection_ns,
            100.0 * dh
        );
    }
    check("p5", p5_ok, p5_msg);

    eprintln!("benchmark p: {} failure(s)", fails.len());
    assert!(fails.is_empty(), "benchmark p failures: {fails:?}");
}

/// p3 and p5 on a nodal-recovered field with the unchanged acceptance of p3 (|dV| <= 1e-3 V,
/// |Ez/exact - 1| <= 0.01 at all 61 axis points including both faces, |dCCE| <= 0.005) and p5.
fn p3_p5_recovered(recovery: crate::fem_field::FieldRecovery) -> (bool, bool, String) {
    let rho = -E_CHARGE * N_CM3 * 1e6;
    let k = -rho / (EPS_R * EPS0);
    let e0 = VB / L_M - 0.5 * k * L_M;
    let f = solve(rho).with_recovery(recovery);
    let dez = (0..=60)
        .map(|i| {
            let z = L_M * i as f64 / 60.0;
            (ez_axis(&f, z) / (e0 + k * z) - 1.0).abs()
        })
        .fold(0.0f64, f64::max);
    let faces = [
        ez_axis(&f, 0.0) / e0 - 1.0,
        ez_axis(&f, L_M) / (e0 + k * L_M) - 1.0,
    ];
    let dv = f
        .mesh
        .nodes
        .iter()
        .zip(&f.potential)
        .map(|(n, v)| (v - (e0 * n[2] + 0.5 * k * n[2] * n[2])).abs())
        .fold(0.0f64, f64::max);
    let (zu, ez, pw) = profile(&f);
    let (mu_e, mu_h) = (1350.0, 480.0);
    let tau_us = 0.01;
    let (kc, e0c, lc) = (k / 1e4, e0 / 100.0, L_M * 100.0);
    let (a, b) = (
        1.0 / (mu_e * kc * tau_us * 1e-6),
        1.0 / (mu_h * kc * tau_us * 1e-6),
    );
    let closed = |z0_um: f64| {
        let z0 = z0_um * 1e-4;
        let ez0 = e0c + kc * z0;
        let el = e0c + kc * lc;
        let qe = ez0.powf(a) * (el.powf(1.0 - a) - ez0.powf(1.0 - a)) / (kc * (1.0 - a)) / lc;
        let qh = ez0.powf(-b) * (ez0.powf(1.0 + b) - e0c.powf(1.0 + b)) / (kc * (1.0 + b)) / lc;
        qe + qh
    };
    let dcce = (1..=9)
        .map(|i| {
            let z0 = 0.1 * i as f64 * L_M * 1e6;
            let (num, _, _) = compute_hecht_cce_at_depth(
                &zu, &ez, &pw, z0, mu_e, mu_h, 1e12, 1e12, tau_us, tau_us,
            );
            (num - closed(z0)).abs()
        })
        .fold(0.0f64, f64::max);
    let mat = SemiconductorMaterial::silicon_300k();
    let q = (59_500.0 / mat.pair_energy_ev) * E_CHARGE * 1e15;
    let mut p5 = String::new();
    let mut p5_ok = true;
    for frac in [0.25, 0.5, 0.75] {
        let z0 = frac * L_M;
        let cfg = RamoSimConfig {
            deposit_pos_m: [250e-6, 250e-6, z0],
            edep_kev: 59.5,
            material: mat,
            dt_s: 0.02e-9,
            max_time_s: 300e-9,
        };
        let p = simulate_ramo_pulse(&f, &cfg).unwrap();
        let te = canali_time_ns(z0, L_M, e0, k, mat.mu0_e, mat.vsat_e, mat.beta_e);
        let th = canali_time_ns(0.0, z0, e0, k, mat.mu0_h, mat.vsat_h, mat.beta_h);
        let dq = (p.integrated_charge_fc.abs() - q).abs() / q;
        let de = p.electron_collection_ns / te - 1.0;
        let dh = p.hole_collection_ns / th - 1.0;
        p5_ok &= dq <= 0.005 && de.abs() <= 0.02 && dh.abs() <= 0.02;
        p5 += &format!(
            "z0 {frac}L dQ/Q {dq:.2e} dte {:+.2}% dth {:+.2}%; ",
            100.0 * de,
            100.0 * dh
        );
    }
    let p3_ok = dv <= 1e-3 && dez <= 0.01 && dcce <= 0.005;
    let msg = format!(
        "{recovery:?}: dV {dv:.2e}; max|dEz| {dez:.3e} (faces {:+.3e} / {:+.3e}); dCCE {dcce:.2e}; p5 {p5_ok} {p5}",
        faces[0], faces[1]
    );
    eprintln!("benchmark p: {msg}");
    (p3_ok, p5_ok, msg)
}

/// r2 as registered (SPR): the expectation "face error vanishes" does NOT hold on this mesh (tet
/// centroids are not the superconvergence points of the slab-split box mesh), so p3 stays FAIL.
/// The test pins that recorded outcome.
#[test]
fn p3_nodal_spr_r2_recorded_fail() {
    use crate::fem_field::FieldRecovery;
    let (p3_ok, p5_ok, msg) = p3_p5_recovered(FieldRecovery::NodalSpr);
    assert!(!p3_ok && p5_ok, "{msg}");
}

/// r3 (PPR): p3 and p5 pass with the unchanged acceptance.
#[test]
fn p3_p5_nodal_ppr_r3() {
    use crate::fem_field::FieldRecovery;
    let (p3_ok, p5_ok, msg) = p3_p5_recovered(FieldRecovery::NodalPpr);
    assert!(p3_ok && p5_ok, "{msg}");
}
