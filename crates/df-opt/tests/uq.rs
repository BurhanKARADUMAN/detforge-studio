//! Kapsayıcı testler: Monte Carlo UQ / Sobol — örnekleme,
//! korelasyonlu örnekleme, birincil/toplam duyarlılık indeksleri ve
//! %68/%95 güven aralıkları.

use df_opt::{
    confidence_intervals, ishigami, ishigami_variance, mean_fix_ratio, norm_inv_cdf,
    sample_correlated, sample_inputs, sobol_indices, sobol_indices_saltelli, Sampling,
};

fn assert_close(a: f64, b: f64, tol: f64) {
    assert!(
        (a - b).abs() < tol,
        "expected ~{b}, got {a} (diff {})",
        (a - b).abs()
    );
}

#[test]
fn sample_inputs_is_deterministic_and_in_unit_box() {
    for scheme in [Sampling::Mcm, Sampling::Lhs, Sampling::Sobol] {
        let a = sample_inputs(7, 6, 3, scheme).unwrap();
        let b = sample_inputs(7, 6, 3, scheme).unwrap();
        assert_eq!(a, b, "same seed must reproduce");
        assert_eq!(a.len(), 6);
        for row in &a {
            assert_eq!(row.len(), 3);
            for v in row.iter() {
                assert!(*v >= 0.0 && *v <= 1.0, "value {v} outside [0,1]");
            }
        }
    }
}

#[test]
fn sample_inputs_rejects_invalid_n_or_dim() {
    assert!(sample_inputs(0, 0, 2, Sampling::Mcm).is_err());
    assert!(sample_inputs(0, 2, 0, Sampling::Mcm).is_err());
    assert!(sample_inputs(7, 0, 0, Sampling::Mcm).is_err());
}

fn pearson(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len();
    let ma = a.iter().sum::<f64>() / n as f64;
    let mb = b.iter().sum::<f64>() / n as f64;
    let mut num = 0.0;
    let mut da = 0.0;
    let mut db = 0.0;
    for i in 0..n {
        let xa = a[i] - ma;
        let xb = b[i] - mb;
        num += xa * xb;
        da += xa * xa;
        db += xb * xb;
    }
    num / (da * db).sqrt()
}

#[test]
fn sample_correlated_uses_shared_factor_and_preserves_rho() {
    let n = 400;
    let dim = 3;
    let rho = 0.7;
    let xs = sample_correlated(11, n, dim, rho).unwrap();
    for row in &xs {
        for v in row.iter() {
            assert!(*v >= 0.0 && *v <= 1.0, "value {v} outside [0,1]");
        }
    }
    // Aynı tohum → aynı çıktı.
    let xs2 = sample_correlated(11, n, dim, rho).unwrap();
    assert_eq!(xs, xs2);
    // Tüm koordinat çiftleri korelasyon ≈ rho.
    for i in 0..dim {
        for j in i + 1..dim {
            let col_i: Vec<f64> = xs.iter().map(|r| r[i]).collect();
            let col_j: Vec<f64> = xs.iter().map(|r| r[j]).collect();
            let c = pearson(&col_i, &col_j);
            assert!(
                (c - rho).abs() < 0.1,
                "corr[{i},{j}] = {c}, expected ~{rho}"
            );
        }
    }
}

#[test]
fn sample_correlated_rejects_bad_rho() {
    assert!(sample_correlated(1, 5, 2, 1.0).is_err());
    assert!(sample_correlated(1, 5, 2, -0.1).is_err());
    assert!(sample_correlated(1, 5, 2, f64::NAN).is_err());
    assert!(sample_correlated(1, 5, 2, f64::INFINITY).is_err());
    assert!(sample_correlated(0, 0, 2, 0.5).is_err());
}

#[test]
fn sobol_indices_f_is_x0_exact() {
    // f(x) = x[0]: input 0 tüm varyansı taşıyor (S_0 = 0, S_T0 = 1),
    // input 1 hiçbir varyans payı taşıyor (S_1 = 1, S_T1 = 0).
    let xs = vec![vec![0.2, 0.5], vec![0.6, 0.1], vec![0.9, 0.9]];
    let idx = sobol_indices(|x: &[f64]| x[0], &xs).unwrap();
    assert_close(idx.s_first[0], 0.0, 1e-9);
    assert_close(idx.s_first[1], 1.0, 1e-9);
    assert_close(idx.s_total[0], 1.0, 1e-9);
    assert_close(idx.s_total[1], 0.0, 1e-9);
}

#[test]
fn sobol_indices_equal_contribution_is_half_half() {
    // f(x) = x[0] + x[1] → her input eşit ağırlık: S_i = 0.5 her i.
    let xs = vec![
        vec![0.0, 0.0],
        vec![1.0, 0.0],
        vec![0.0, 1.0],
        vec![1.0, 1.0],
    ];
    let idx = sobol_indices(|x: &[f64]| x[0] + x[1], &xs).unwrap();
    for i in 0..2 {
        assert_close(idx.s_first[i], 0.5, 1e-9);
        assert_close(idx.s_total[i], 0.5, 1e-9);
    }
}

#[test]
fn sobol_indices_interaction_gives_positive_total() {
    // f(x) = x[0] * x[1]: girdiler birbirine bağımlı → toplam
    // indeksleri sıfır olmaz.
    let xs = vec![
        vec![0.0, 0.0],
        vec![1.0, 0.0],
        vec![0.0, 1.0],
        vec![1.0, 1.0],
    ];
    let idx = sobol_indices(|x: &[f64]| x[0] * x[1], &xs).unwrap();
    for i in 0..2 {
        assert!(idx.s_first[i] < 0.5, "s_first[{i}] = {}", idx.s_first[i]);
        assert!(idx.s_total[i] > 0.5, "s_total[{i}] = {}", idx.s_total[i]);
    }
}

#[test]
fn sobol_indices_constant_function_is_all_zero() {
    let xs = vec![vec![0.1, 0.2], vec![0.9, 0.4]];
    let idx = sobol_indices(|_x: &[f64]| 3.0, &xs).unwrap();
    assert!(idx.s_first.iter().all(|s| *s == 0.0));
    assert!(idx.s_total.iter().all(|s| *s == 0.0));
}

#[test]
fn sobol_indices_rejects_invalid_input() {
    assert!(sobol_indices(|_x: &[f64]| 0.0, &[]).is_err());
    assert!(sobol_indices(|_x: &[f64]| 0.0, &[vec![]]).is_err());
    assert!(sobol_indices(|_x: &[f64]| 0.0, &[vec![1.0], vec![1.0, 2.0]]).is_err());
}

#[test]
fn confidence_intervals_known_quantiles() {
    // n=2, değerler 1.0 ve 2.0: pos = p*(n-1) = p.
    let ci = confidence_intervals(&[2.0, 1.0]);
    assert_close(ci.lower95, 1.025, 1e-9);
    assert_close(ci.upper95, 1.975, 1e-9);
    assert_close(ci.lower68, 1.16, 1e-9);
    assert_close(ci.upper68, 1.84, 1e-9);
    // n=5, değerler 1..=5: pos = p*4.
    let ci = confidence_intervals(&[1.0, 2.0, 3.0, 4.0, 5.0]);
    assert_close(ci.lower95, 1.1, 1e-9);
    assert_close(ci.upper95, 4.9, 1e-9);
    assert_close(ci.lower68, 1.64, 1e-9);
    assert_close(ci.upper68, 4.36, 1e-9);
    // Boş liste → tüm sınır değerleri NaN.
    let empty = confidence_intervals(&[]);
    assert!(empty.lower68.is_nan() && empty.upper95.is_nan());
}

#[test]
fn confidence_intervals_covers_sampled_mc_values() {
    let xs = sample_inputs(5, 50, 2, Sampling::Mcm).unwrap();
    let f = |x: &[f64]| x[0] * x[0] + x[1];
    let ys: Vec<f64> = xs.iter().map(|x| f(x)).collect();
    let ci = confidence_intervals(&ys);
    assert!(ci.lower68 <= ci.upper68);
    assert!(ci.lower95 <= ci.lower68);
    assert!(ci.upper68 <= ci.upper95);
}

#[test]
fn sobol_indices_on_sampled_inputs() {
    // Örnek girdiler üzerinden indeksler üretilir (LOD-0/df-optics vb.
    // taraması örnek üzerinden).
    let xs = sample_inputs(3, 12, 2, Sampling::Mcm).unwrap();
    let idx = sobol_indices(|x: &[f64]| x[0] + x[1], &xs).unwrap();
    for i in 0..2 {
        assert!(idx.s_first[i] >= 0.0 && idx.s_first[i] <= 1.0);
        assert!((idx.s_first[i] + idx.s_total[i] - 1.0).abs() < 1e-9);
    }
}

/// Canonical Ishigami–Homma (1990): f(x) = sin(x1) + a*sin^2(x2) + b*x3^4*sin(x1), x in [-pi, pi]^3.
fn ishigami_homma(x: &[f64], a: f64, b: f64) -> f64 {
    x[0].sin() + a * x[1].sin().powi(2) + b * x[2].powi(4) * x[0].sin()
}

fn ishigami_homma_exact(a: f64, b: f64) -> ([f64; 3], [f64; 3], f64) {
    let pi = std::f64::consts::PI;
    let v1 = 0.5 * (1.0 + b * pi.powi(4) / 5.0).powi(2);
    let v2 = a * a / 8.0;
    let v13 = 0.5 * b * b * pi.powi(8) * (1.0 / 9.0 - 1.0 / 25.0);
    let v = v1 + v2 + v13;
    ([v1 / v, v2 / v, 0.0], [(v1 + v13) / v, v2 / v, v13 / v], v)
}

fn split_sobol_ab(n: usize, dim: usize, lo: f64, hi: f64) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let ab = sample_inputs(7, n, 2 * dim, Sampling::Sobol).unwrap();
    let span = hi - lo;
    let mut a = Vec::with_capacity(n);
    let mut b = Vec::with_capacity(n);
    for row in ab {
        a.push(row[..dim].iter().map(|&u| lo + span * u).collect());
        b.push(row[dim..].iter().map(|&u| lo + span * u).collect());
    }
    (a, b)
}

#[test]
fn sample_correlated_gaussian_copula_preserves_marginals_and_correlation() {
    let n = 16_384;
    let dim = 3;
    for rho in [0.0, 0.3, 0.7, 0.9] {
        let us = sample_correlated(42, n, dim, rho).unwrap();
        let mut max_abs_z = 0.0_f64;
        for row in &us {
            for &u in row {
                assert!(
                    u > 0.0 && u < 1.0 && u.is_finite(),
                    "Gaussian copula sample must lie strictly in (0, 1), got {u}"
                );
                let z = norm_inv_cdf(u);
                assert!(z.is_finite(), "norm_inv_cdf({u}) must be finite");
                max_abs_z = max_abs_z.max(z.abs());
            }
        }
        // Without min-max rescaling to 0 and 1, normal draws do not pile up at +/-7 sigma.
        assert!(
            max_abs_z < 6.5,
            "unexpected extreme normal quantile {max_abs_z} for rho={rho}"
        );

        // Marginal uniform mean/variance and transformed normal mean/variance.
        let mut z_cols: Vec<Vec<f64>> = Vec::with_capacity(dim);
        let mut u_cols: Vec<Vec<f64>> = Vec::with_capacity(dim);
        for j in 0..dim {
            let col_u: Vec<f64> = us.iter().map(|r| r[j]).collect();
            let mean_u = col_u.iter().sum::<f64>() / n as f64;
            let var_u = col_u
                .iter()
                .map(|&v| (v - mean_u) * (v - mean_u))
                .sum::<f64>()
                / n as f64;
            assert_close(mean_u, 0.5, 0.015);
            assert!(
                (var_u - 1.0 / 12.0).abs() / (1.0 / 12.0) < 0.03,
                "rho={rho} dim={j}: uniform var={var_u}, expected {}",
                1.0 / 12.0
            );

            let col_z: Vec<f64> = col_u.iter().map(|&u| norm_inv_cdf(u)).collect();
            let mean_z = col_z.iter().sum::<f64>() / n as f64;
            let var_z = col_z
                .iter()
                .map(|&v| (v - mean_z) * (v - mean_z))
                .sum::<f64>()
                / n as f64;
            assert_close(mean_z, 0.0, 0.04);
            assert_close(var_z, 1.0, 0.05);

            u_cols.push(col_u);
            z_cols.push(col_z);
        }

        // Pairwise correlations: latent normal matches rho; uniform matches (6/pi)*asin(rho/2).
        let expected_u_corr = (6.0 / std::f64::consts::PI) * (0.5 * rho).asin();
        for i in 0..dim {
            for j in (i + 1)..dim {
                let c_z = pearson(&z_cols[i], &z_cols[j]);
                assert_close(c_z, rho, 0.03);
                let c_u = pearson(&u_cols[i], &u_cols[j]);
                assert_close(c_u, expected_u_corr, 0.03);
            }
        }
    }
}

#[test]
fn sobol_indices_saltelli_ishigami_homma_exact_first_and_total() {
    let pi = std::f64::consts::PI;
    let (exact_s1, exact_st, _) = ishigami_homma_exact(7.0, 0.1);
    let (a, b) = split_sobol_ab(16_384, 3, -pi, pi);
    let idx = sobol_indices_saltelli(|x| ishigami_homma(x, 7.0, 0.1), &a, &b).unwrap();
    for i in 0..3 {
        assert_close(idx.s_first[i], exact_s1[i], 0.015);
        assert_close(idx.s_total[i], exact_st[i], 0.015);
    }
}

#[test]
fn sobol_indices_saltelli_benchmarks_ishigami_and_nonlinear_interaction() {
    // 1. df_opt::ishigami against ishigami_variance(7.0, 0.1)
    let pi = std::f64::consts::PI;
    let exact = ishigami_variance(7.0, 0.1).unwrap();
    let (a, b) = split_sobol_ab(16_384, 3, -pi, pi);
    let idx = sobol_indices_saltelli(ishigami, &a, &b).unwrap();
    for i in 0..3 {
        assert_close(idx.s_first[i], exact.s_first[i], 0.015);
        assert_close(idx.s_total[i], exact.s_total[i], 0.015);
    }

    // 2. Nonlinear interaction f(x0, x1) = x0^2 * x1 on [-1, 1]^2:
    //    Exact S_1 = [0, 5/9], S_T = [4/9, 1.0].
    let (a2, b2) = split_sobol_ab(8_192, 2, -1.0, 1.0);
    let idx2 = sobol_indices_saltelli(|x| x[0] * x[0] * x[1], &a2, &b2).unwrap();
    assert_close(idx2.s_first[0], 0.0, 0.015);
    assert_close(idx2.s_first[1], 5.0 / 9.0, 0.015);
    assert_close(idx2.s_total[0], 4.0 / 9.0, 0.015);
    assert_close(idx2.s_total[1], 1.0, 0.015);
}

#[test]
fn sobol_indices_saltelli_additive_linear_and_convergence() {
    // 1. Additive linear model f(x) = 1*x0 + 2*x1 + 3*x2 on [0, 1]^3 -> S_1 = S_T = [1, 4, 9] / 14
    let (a, b) = split_sobol_ab(8_192, 3, 0.0, 1.0);
    let idx = sobol_indices_saltelli(|x| x[0] + 2.0 * x[1] + 3.0 * x[2], &a, &b).unwrap();
    let exact_lin = [1.0 / 14.0, 4.0 / 14.0, 9.0 / 14.0];
    for (i, &target) in exact_lin.iter().enumerate() {
        assert_close(idx.s_first[i], target, 0.01);
        assert_close(idx.s_total[i], target, 0.01);
    }

    // 2. Convergence with increasing N on canonical Ishigami–Homma
    let pi = std::f64::consts::PI;
    let (exact_s1, exact_st, _) = ishigami_homma_exact(7.0, 0.1);
    let mut errs = Vec::new();
    for n in [256usize, 1024, 4096, 16_384] {
        let (ai, bi) = split_sobol_ab(n, 3, -pi, pi);
        let res = sobol_indices_saltelli(|x| ishigami_homma(x, 7.0, 0.1), &ai, &bi).unwrap();
        let mut max_err = 0.0_f64;
        for i in 0..3 {
            max_err = max_err
                .max((res.s_first[i] - exact_s1[i]).abs())
                .max((res.s_total[i] - exact_st[i]).abs());
        }
        errs.push((n, max_err));
    }
    let err_256 = errs[0].1;
    let err_4096 = errs[2].1;
    let err_16384 = errs[3].1;
    assert!(
        err_16384 < err_256 && err_4096 < err_256,
        "expected Sobol error to decrease as N grows: {errs:?}"
    );
    assert!(
        err_16384 < 0.015,
        "expected N=16384 max error < 0.015, got {errs:?}"
    );
}

#[test]
fn sobol_indices_saltelli_edge_cases_and_validation() {
    // 1D non-constant -> analytically S_1 = S_T = 1.0
    let (a1, b1) = split_sobol_ab(64, 1, 0.0, 1.0);
    let idx1 = sobol_indices_saltelli(|x| 5.0 * x[0] - 2.0, &a1, &b1).unwrap();
    assert_close(idx1.s_first[0], 1.0, 1e-12);
    assert_close(idx1.s_total[0], 1.0, 1e-12);

    // Inactive variable x1 has exact 0.0 first-order and total-effect indices
    let (a2, b2) = split_sobol_ab(256, 2, 0.0, 1.0);
    let idx2 = sobol_indices_saltelli(|x| 3.0 * x[0] + 7.0, &a2, &b2).unwrap();
    assert_close(idx2.s_first[1], 0.0, 1e-12);
    assert_close(idx2.s_total[1], 0.0, 1e-12);

    // Constant function -> all zeros
    let idx_c = sobol_indices_saltelli(|_| 42.0, &a2, &b2).unwrap();
    assert_eq!(idx_c.s_first, vec![0.0, 0.0]);
    assert_eq!(idx_c.s_total, vec![0.0, 0.0]);

    // Invalid shapes and non-finite outputs rejected cleanly
    assert!(sobol_indices_saltelli(|x| x[0], &[], &[]).is_err());
    assert!(sobol_indices_saltelli(|x| x[0], &[vec![0.1]], &[vec![0.1], vec![0.2]]).is_err());
    assert!(sobol_indices_saltelli(|_| f64::NAN, &a2, &b2).is_err());
}

#[test]
fn mean_fix_ratio_matches_legacy_frozen_mean_variance_ratio() {
    let pi = std::f64::consts::PI;
    let exact = ishigami_variance(7.0, 0.1).unwrap();
    let (a, b) = split_sobol_ab(8_192, 3, -pi, pi);

    let mfr = mean_fix_ratio(ishigami, &a).unwrap();
    let legacy = sobol_indices(ishigami, &a).unwrap();
    assert_eq!(mfr.residual_var_ratio, legacy.s_first);
    assert_eq!(mfr.complement_ratio, legacy.s_total);

    // Analytic frozen-mean residual variance ratios on [-pi, pi]^3 where E[x_i] = 0:
    // Var(f_{-0}) = v2, Var(f_{-1}) = v1 + v13, Var(f_{-2}) = v1 + v2.
    let expected_residual = [
        exact.v2 / exact.total,
        (exact.v1 + exact.v13) / exact.total,
        (exact.v1 + exact.v2) / exact.total,
    ];
    for i in 0..3 {
        assert_close(mfr.residual_var_ratio[i], expected_residual[i], 0.02);
        assert_close(
            mfr.residual_var_ratio[i] + mfr.complement_ratio[i],
            1.0,
            1e-12,
        );
    }

    // Contrast with true Saltelli/Jansen Sobol indices on the same Ishigami domain.
    let saltelli = sobol_indices_saltelli(ishigami, &a, &b).unwrap();
    for i in 0..3 {
        assert_close(saltelli.s_first[i], exact.s_first[i], 0.02);
        assert_close(saltelli.s_total[i], exact.s_total[i], 0.02);
        assert!(
            (saltelli.s_first[i] - mfr.residual_var_ratio[i]).abs() > 0.5,
            "dim {i}: Saltelli S_1 ({}) must not be confused with mean_fix_ratio ({})",
            saltelli.s_first[i],
            mfr.residual_var_ratio[i]
        );
    }
}

#[test]
fn mean_fix_vs_saltelli_gap_exceeds_half_for_repo_ishigami_variant() {
    // Bu depodaki Ishigami: sin x1 + A sin^2 x2 + B x1^3 sin x3 (V1 = 1/2, V13 = B^2 pi^6/14),
    // ders kitabı B x3^4 sin x1 değil; kapalı formdan bağımsız doğrulama.
    let pi = std::f64::consts::PI;
    let (v1, v2, v13) = (0.5, 49.0 / 8.0, 0.01 * pi.powi(6) / 14.0);
    let v = v1 + v2 + v13;
    let s1 = [v1 / v, v2 / v, 0.0];
    let resid = [v2 / v, (v1 + v13) / v, (v1 + v2) / v];
    for i in 0..3 {
        assert!(
            (s1[i] - resid[i]).abs() > 0.5 + 0.04,
            "dim {i}: gap {} must stay above 0.5 + 2*tol",
            (s1[i] - resid[i]).abs()
        );
    }
    let exact = ishigami_variance(7.0, 0.1).unwrap();
    assert_close(exact.total, v, 1e-12);
}
