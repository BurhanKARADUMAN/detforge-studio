//! Benchmark l (validation/benchmarks/l_cosmic_muon_flux_pdg): sea-level cosmic muon intensity,
//! zenith distribution of tracks crossing a horizontal paddle, and the two-paddle telescope
//! geometric factor vs PDG 2022 sec. 30.3.1 and an exact quadrature.

use super::*;
use std::path::PathBuf;

/// PDG 2022 sec. 30.3.1: vertical intensity above 1 GeV/c, 70 m^-2 s^-1 sr^-1.
const PDG_I0_CM2_MIN_SR: f64 = 70.0 * 60.0 / 1.0e4;

/// Gauss-Legendre nodes and weights on [-1, 1] (Newton on P_n).
fn gauss_legendre(n: usize) -> Vec<(f64, f64)> {
    (1..=n)
        .map(|i| {
            let mut x = (PI * (i as f64 - 0.25) / (n as f64 + 0.5)).cos();
            let mut dp = 0.0;
            for _ in 0..100 {
                let (mut p0, mut p1) = (1.0, x);
                for k in 2..=n {
                    let k = k as f64;
                    let p2 = ((2.0 * k - 1.0) * x * p1 - (k - 1.0) * p0) / k;
                    p0 = p1;
                    p1 = p2;
                }
                dp = n as f64 * (x * p1 - p0) / (x * x - 1.0);
                let dx = p1 / dp;
                x -= dx;
                if dx.abs() < 1e-15 {
                    break;
                }
            }
            (x, 2.0 / ((1.0 - x * x) * dp * dp))
        })
        .collect()
}

/// G = ∫∫ cos^4(θ)/r^2 dA1 dA2 [cm² sr] for two coaxial a×b rectangles at distance d (cm):
/// rate = I0 · G for I(θ) = I0 cos²θ (one cos from each projected area, cos² from I(θ)).
fn telescope_g_exact(a: f64, b: f64, d: f64) -> f64 {
    let gl = gauss_legendre(24);
    let mut g = 0.0;
    for &(x1, w1) in &gl {
        for &(y1, w2) in &gl {
            for &(x2, w3) in &gl {
                for &(y2, w4) in &gl {
                    let dx = 0.5 * a * (x1 - x2);
                    let dy = 0.5 * b * (y1 - y2);
                    let r2 = dx * dx + dy * dy + d * d;
                    let c2 = d * d / r2;
                    g += w1 * w2 * w3 * w4 * c2 * c2 / r2;
                }
            }
        }
    }
    g * (0.5 * a) * (0.5 * b) * (0.5 * a) * (0.5 * b)
}

/// Kolmogorov distribution tail Q(λ) = 2 Σ (-1)^(k-1) exp(-2 k² λ²).
fn ks_p_value(d: f64, n: usize) -> f64 {
    let sn = (n as f64).sqrt();
    let lam = (sn + 0.12 + 0.11 / sn) * d;
    let mut q = 0.0;
    for k in 1..=100 {
        let k = k as f64;
        q += 2.0 * (-1.0f64).powf(k - 1.0) * (-2.0 * k * k * lam * lam).exp();
    }
    q.clamp(0.0, 1.0)
}

#[test]
fn cosmic_muon_flux_matches_pdg() {
    let mut fails: Vec<&str> = Vec::new();
    let mut check = |name: &'static str, ok: bool, msg: String| {
        eprintln!(
            "benchmark l: {name} {} {msg}",
            if ok { "PASS" } else { "FAIL" }
        );
        if !ok {
            fails.push(name);
        }
    };
    let cfg = CoincConfig::default_muon_hodoscope();

    // l1: default vertical intensity
    let i0 = cfg.muon_flux_cm2_min_sr;
    check(
        "l1",
        (i0 - PDG_I0_CM2_MIN_SR).abs() <= 0.15 * PDG_I0_CM2_MIN_SR,
        format!(
            "I0 = {i0} cm^-2 min^-1 sr^-1 vs PDG {PDG_I0_CM2_MIN_SR:.3} (ratio {:.2})",
            i0 / PDG_I0_CM2_MIN_SR
        ),
    );

    // l2: single-paddle muon rate per area, recovered from r1 = R_mu * eps1 with no background
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).unwrap();
    let mut c2 = cfg.clone();
    c2.background_rate_hz = 0.0;
    c2.events = 20_000;
    let rep = run_coincidence_sim(&cat, &c2).unwrap();
    let eps1 = rep.ch1_triggers as f64 / rep.total_primaries as f64;
    let area_cm2 = cfg.det_x_mm * cfg.det_y_mm / 100.0;
    let per_area_min = rep.geometry.r1_singles_hz / eps1 / area_cm2 * 60.0;
    let expected = i0 * PI / 2.0;
    check(
        "l2",
        (per_area_min / expected - 1.0).abs() <= 1e-6 && (0.5..=1.5).contains(&per_area_min),
        format!(
            "R/A = {per_area_min:.4} cm^-2 min^-1 vs I0·π/2 = {expected:.4} (ratio {:.4}); PDG '~1'",
            per_area_min / expected
        ),
    );

    // l3: zenith distribution of tracks crossing a horizontal plane, dN ~ cos^3 dΩ -> F(c) = c^4
    let n = 200_000;
    let mut rng = Rng::new(0x6c33);
    let mut cs: Vec<f64> = (0..n).map(|_| sample_cosmic_cos_theta(&mut rng)).collect();
    let mean = cs.iter().sum::<f64>() / n as f64;
    let var = cs.iter().map(|c| (c - 0.8) * (c - 0.8)).sum::<f64>() / n as f64;
    let sig = (var / n as f64).sqrt();
    cs.sort_by(f64::total_cmp);
    let d = cs
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let f = c.powi(4);
            (f - i as f64 / n as f64)
                .abs()
                .max(((i + 1) as f64 / n as f64 - f).abs())
        })
        .fold(0.0, f64::max);
    let p = ks_p_value(d, n);
    check(
        "l3",
        (mean - 0.8).abs() <= 3.0 * sig && p >= 0.01,
        format!("mean cos {mean:.5} vs 0.8 (σ {sig:.5}), KS D {d:.5} p {p:.3e}"),
    );

    // l4: telescope geometric factor (cos²-weighted) vs exact quadrature
    let g_exact = telescope_g_exact(
        cfg.det_x_mm / 10.0,
        cfg.det_y_mm / 10.0,
        cfg.separation_mm / 10.0,
    );
    let g_eng = rep.geometry.geometric_factor_cm2_sr;
    check(
        "l4",
        (g_eng / g_exact - 1.0).abs() <= 0.02,
        format!(
            "G engine {g_eng:.5} vs exact {g_exact:.5} cm² sr (ratio {:.4})",
            g_eng / g_exact
        ),
    );

    eprintln!("benchmark l: {} failure(s)", fails.len());
    assert!(fails.is_empty(), "benchmark l failures: {fails:?}");
}
