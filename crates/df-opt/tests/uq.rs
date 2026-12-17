//! Kapsayıcı testler: Monte Carlo UQ / Sobol — örnekleme,
//! korelasyonlu örnekleme, birincil/toplam duyarlılık indeksleri ve
//! %68/%95 güven aralıkları.

use df_opt::{confidence_intervals, sample_correlated, sample_inputs, sobol_indices, Sampling};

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
