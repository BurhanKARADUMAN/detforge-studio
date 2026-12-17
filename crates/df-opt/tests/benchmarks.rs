//! Kapsayıcı testler: standart analitik referans işlevleri —
//! Branin global minimum noktaları, Hartmann-6D yayınlanmış minimumu,
//! Ishigami kesin varyans ayrışımına yakınsama ve ZDT1 Pareto cephesi
//! (`f2 = 1 - sqrt(f1)`). Kabul kriterleri çalıştırmadan ÖNCE yazıldı
//! ve gevşetilmez.

use df_opt::{
    branin, hartmann6, ishigami, ishigami_variance, sample_inputs, sample_lhs, sobol_indices, zdt1,
    ExpectedImprovement, GaussianProcess, Rbf, Sampling, BRANIN_GLOBAL_MIN, HARTMANN6_GLOBAL_MIN,
};

fn assert_close(a: f64, b: f64, tol: f64) {
    assert!(
        (a - b).abs() < tol,
        "expected ~{b}, got {a} (diff {})",
        (a - b).abs()
    );
}

/// [0,1]^2 -> Branin tanım alanı [-5,10] x [0,15].
fn map_branin_domain(u: &[f64]) -> Vec<f64> {
    vec![-5.0 + 15.0 * u[0], 15.0 * u[1]]
}

#[test]
fn branin_hits_published_global_minima() {
    // Yayınlanmış üç global minimum noktası; minimum değeri 10/(8*pi) = 0.397887.
    let pi = std::f64::consts::PI;
    let points = [vec![-pi, 12.275], vec![pi, 2.275], vec![3.0 * pi, 2.475]];
    for x in points {
        assert_close(branin(&x), BRANIN_GLOBAL_MIN, 1e-4);
    }
    // Tanım alanındaki hiçbir örnek global minimumun altına inmemeli.
    let xs = sample_inputs(11, 4096, 2, Sampling::Lhs).unwrap();
    let f_min = xs
        .iter()
        .map(|u| branin(&map_branin_domain(u)))
        .fold(f64::INFINITY, f64::min);
    assert!(
        f_min >= BRANIN_GLOBAL_MIN - 1e-9,
        "sampled min {f_min} below global min"
    );
    // Makul bir arama alanının erişilebilir olması: örnek min 0.5'e yakın olmalı.
    assert!(
        f_min <= BRANIN_GLOBAL_MIN + 0.5,
        "sampled min {f_min} too high"
    );
}

#[test]
fn hartmann6_hits_published_global_min() {
    // Yayınlanmış global minimum: -3.32237 @ x* (Hartmann & Rego 1994).
    let x_star = vec![0.20169, 0.150011, 0.476874, 0.275706, 0.311652, 0.6573];
    assert_close(hartmann6(&x_star), HARTMANN6_GLOBAL_MIN, 1e-3);
    // [0,1]^6 örnekleminde minimumun altına inilmemeli.
    let xs = sample_inputs(13, 4096, 6, Sampling::Lhs).unwrap();
    let f_min = xs
        .iter()
        .map(|x| hartmann6(x))
        .fold(f64::INFINITY, f64::min);
    assert!(
        f_min >= HARTMANN6_GLOBAL_MIN - 1e-3,
        "sampled min {f_min} below published min"
    );
}

#[test]
fn ishigami_exact_variance_decomposition() {
    // A=7, B=0.1 için kapalı-form varyans ayrışımı (moment integrallerinden).
    let exact = ishigami_variance(7.0, 0.1).unwrap();
    assert_close(exact.v1, 0.5, 1e-12);
    assert_close(exact.v2, 49.0 / 8.0, 1e-12);
    assert_close(exact.v13, 0.01 * std::f64::consts::PI.powi(6) / 14.0, 1e-9);
    assert_close(
        exact.total,
        0.5 + 49.0 / 8.0 + 0.01 * std::f64::consts::PI.powi(6) / 14.0,
        1e-9,
    );
    assert_close(exact.s_first[0], 0.5 / exact.total, 1e-12);
    assert_close(exact.s_first[1], (49.0 / 8.0) / exact.total, 1e-12);
    assert_close(exact.s_first[2], 0.0, 1e-15);
    assert_close(
        exact.s_total[0],
        (0.5 + 0.01 * std::f64::consts::PI.powi(6) / 14.0) / exact.total,
        1e-12,
    );
    assert_close(
        exact.s_total[2],
        (0.01 * std::f64::consts::PI.powi(6) / 14.0) / exact.total,
        1e-12,
    );
}

#[test]
fn ishigami_mc_estimator_converges_to_exact_indices() {
    // df-opt `sobol_indices` tahmincisi: s_first[i] = Var(f_{-i})/Var(f),
    // x_i örnek ortalamasına sabitlenir. Ishigami için kesin hedefler:
    //   s_first[0] -> V2/V  (x1 sabitlenince kalan varyans)
    //   s_first[1] -> (V1+V13)/V
    //   s_first[2] -> (V1+V2)/V
    let exact = ishigami_variance(7.0, 0.1).unwrap();
    let n = 1 << 16;
    let xs = sample_inputs(17, n, 3, Sampling::Sobol).unwrap();
    // [0,1]^3 -> [-pi,pi]^3
    let mapped: Vec<Vec<f64>> = xs
        .iter()
        .map(|u| {
            u.iter()
                .map(|v| -std::f64::consts::PI + 2.0 * std::f64::consts::PI * v)
                .collect()
        })
        .collect();
    let idx = sobol_indices(ishigami, &mapped).unwrap();
    let tol = 0.02;
    assert_close(idx.s_first[0], exact.v2 / exact.total, tol);
    assert_close(idx.s_first[1], (exact.v1 + exact.v13) / exact.total, tol);
    assert_close(idx.s_first[2], (exact.v1 + exact.v2) / exact.total, tol);
    // s_total[i] = 1 - s_first[i] tanımdan gelir.
    for i in 0..3 {
        assert_close(idx.s_total[i], 1.0 - idx.s_first[i], 1e-12);
    }
}

#[test]
fn zdt1_pareto_front_matches_analytic_front() {
    // (a) Kesin cephe üzerindeki adaylar: x = (t, 0..0) -> (t, 1-sqrt(t)).
    // Hepsi birbirini baskın kılmaz => cephe tam olarak 101 nokta.
    let n_vars = 5;
    let mut objectives = Vec::new();
    for k in 0..=100 {
        let t = k as f64 / 100.0;
        let mut x = vec![t];
        x.extend(std::iter::repeat_n(0.0, n_vars - 1));
        objectives.push(zdt1(&x).unwrap());
    }
    let front = df_opt::pareto_front(&objectives).unwrap();
    assert_eq!(
        front.points.len(),
        101,
        "analytic front must be fully non-dominated"
    );
    for pt in &front.points {
        assert_close(pt[1], 1.0 - pt[0].sqrt(), 1e-9);
    }
    // (b) LHS örneklerinden elde edilen cephe: tüm noktalar f2 >= 1 - sqrt(f1)
    // (geçerli Pareto cephesi) üzerinde kalmalı, f1 ∈ [0,1].
    let xs = sample_inputs(19, 4096, 6, Sampling::Lhs).unwrap();
    let objs: Vec<Vec<f64>> = xs.iter().map(|x| zdt1(x).unwrap()).collect();
    let front = df_opt::pareto_front(&objs).unwrap();
    assert!(!front.points.is_empty());
    for pt in &front.points {
        assert!(
            pt[0] >= 0.0 && pt[0] <= 1.0,
            "front f1 outside [0,1]: {}",
            pt[0]
        );
        assert!(
            pt[1] >= 1.0 - pt[0].sqrt() - 1e-9,
            "front point below analytic front: {:?} vs f2=1-sqrt(f1)",
            pt
        );
    }
    // (c) Geçersiz girdi reddi.
    assert!(zdt1(&[0.5]).is_err());
    assert!(zdt1(&[-0.1, 0.0, 0.0]).is_err());
    assert!(zdt1(&[0.0, 1.5, 0.0]).is_err());
}

#[test]
fn branin_bo_loop_finds_global_basin() {
    // Entegrasyon duman testi: LHS -> GP(RBF) -> EI döngüsü Branin'i
    // global minimum havzasına indirmeli (kriter: <= min + 1.0).
    let mut xs: Vec<Vec<f64>> = sample_lhs(23, 64, 2).unwrap();
    let mut ys: Vec<f64> = xs.iter().map(|u| branin(&map_branin_domain(u))).collect();
    let mut f_best = ys.iter().cloned().fold(f64::INFINITY, f64::min);
    for _ in 0..24 {
        let gp = GaussianProcess::new(&xs, &ys, Rbf::new(vec![1.0, 1.0]).unwrap(), 1e-6).unwrap();
        let ei = ExpectedImprovement::new(f_best, 0.01);
        // 256 aday: LHS ile doldur, EI'en büyüğünü ekle.
        let mut best_x: Option<Vec<f64>> = None;
        let mut best_v = f64::NEG_INFINITY;
        for u in sample_lhs(23 + xs.len() as u64, 256, 2).unwrap() {
            let x = map_branin_domain(&u);
            let pred = gp.predict(&x).unwrap();
            let v = ei.evaluate(pred.mean, pred.sigma);
            if v > best_v {
                best_v = v;
                best_x = Some(x);
            }
        }
        let x_new = best_x.expect("candidates must not be empty");
        let y_new = branin(&x_new);
        xs.push(x_new);
        ys.push(y_new);
        if y_new < f_best {
            f_best = y_new;
        }
    }
    assert!(
        f_best <= BRANIN_GLOBAL_MIN + 1.0,
        "BO loop best {f_best} not within 1.0 of global min {BRANIN_GLOBAL_MIN}"
    );
}
