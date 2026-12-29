//! `df-server` optimization/UQ job API: request validation never panics and the
//! three job modes (bayes / uq / pareto) produce sensible, deterministic results.

use df_opt::ishigami_variance;
use df_orchestrator::{RunHooks, StageRecord};
use df_server::opt_api::{parse_opt_request, run_opt_job, OptRequest, OPT_CANCELLED};

fn parse(body: &str) -> Result<OptRequest, String> {
    parse_opt_request(body.as_bytes())
}

/// Hooks that cancel on the first progress callback.
struct CancelHooks;
impl RunHooks for CancelHooks {
    fn stage_done(&mut self, _rec: &StageRecord) -> bool {
        true
    }
    fn progress(&mut self, _stage: &str, _done: u64, _total: u64) -> bool {
        false
    }
}

#[test]
fn empty_body_gets_sane_defaults() {
    let r = parse("{}").expect("empty body must parse");
    assert_eq!(r.mode, "bayes");
    assert_eq!(r.benchmark, "branin");
    assert_eq!(r.bounds, vec![[-5.0, 10.0], [0.0, 15.0]]);
    assert_eq!((r.n_init, r.n_iter), (8, 24));
    assert_eq!(r.acquisition, "ei");
    assert_eq!(r.sampling, "lhs");

    let h = parse(r#"{"benchmark":"hartmann6"}"#).unwrap();
    assert_eq!(h.bounds.len(), 6);
    let i = parse(r#"{"benchmark":"ishigami"}"#).unwrap();
    assert_eq!(i.bounds.len(), 3);
    assert!(i
        .bounds
        .iter()
        .all(|b| (b[0] + std::f64::consts::PI).abs() < 1e-9));
}

#[test]
fn hostile_bodies_are_rejected_not_panicking() {
    for bad in [
        "",
        "{",
        "null",
        "[]",
        r#"{"mode":"zz"}"#,
        r#"{"benchmark":"zz"}"#,
        r#"{"bounds":[[1.0,1.0]]}"#,
        r#"{"bounds":[[2.0,1.0],[0.0,1.0]]}"#,
        r#"{"bounds":[[0.0,1.0],[0.0,1.0],[0.0,1.0]]}"#,
        r#"{"bounds":[[0.0,1.0,2.0]]}"#,
        r#"{"bounds":"x"}"#,
        r#"{"n_init":1}"#,
        r#"{"n_init":100000}"#,
        r#"{"n_iter":-3}"#,
        r#"{"acquisition":"zz","mode":"bayes"}"#,
        r#"{"sampling":"zz","mode":"uq"}"#,
        r#"{"rho":1.5,"mode":"uq"}"#,
        r#"{"rho":-0.5,"mode":"uq"}"#,
        r#"{"seed":"abc"}"#,
        r#"{"bounds":[[0.0,null]]}"#,
    ] {
        assert!(parse(bad).is_err(), "body must be rejected: {bad}");
    }
    // bounds must match the benchmark dimension
    assert!(parse(r#"{"benchmark":"branin","bounds":[[0.0,1.0]]}"#).is_err());
    assert!(parse(r#"{"benchmark":"hartmann6","bounds":[[0.0,1.0]]}"#).is_err());
    // pareto mode derives its dimension from the bounds count only
    let p = parse(r#"{"mode":"pareto","bounds":[[0.0,1.0],[0.0,1.0],[0.0,1.0]]}"#).unwrap();
    assert_eq!(p.bounds.len(), 3);
    let nine = format!(
        "{{\"mode\":\"pareto\",\"bounds\":[{}]}}",
        ["[0.0,1.0]"; 9].join(",")
    );
    assert!(
        parse(&nine).is_err(),
        "pareto mode is limited to 8 dimensions"
    );
}

#[test]
fn bayes_job_is_deterministic_and_converges() {
    let body = r#"{"mode":"bayes","benchmark":"branin","seed":7,"n_init":8,"n_iter":24}"#;
    let r1 = parse(body).unwrap();
    let r2 = parse(body).unwrap();
    let v1 = run_opt_job(&r1, &mut ()).expect("bayes job must run");
    let v2 = run_opt_job(&r2, &mut ()).expect("bayes job must run");
    // everything except the wall-clock timing must be bit-identical
    let strip = |mut v: serde_json::Value| {
        v["elapsed_ms"] = serde_json::Value::Null;
        v
    };
    assert_eq!(
        strip(v1.clone()),
        strip(v2),
        "same seed must give identical results"
    );

    let conv = v1["convergence"].as_array().unwrap();
    assert_eq!(conv.len(), 25);
    // convergence holds the best-so-far of -f, i.e. it is non-decreasing
    assert!(conv.last().unwrap().as_f64().unwrap() >= conv[0].as_f64().unwrap());
    assert_eq!(v1["n_evaluations"].as_u64().unwrap(), 32);
    let best_f = v1["best_f"].as_f64().unwrap();
    assert!(
        best_f.is_finite() && best_f >= 0.0,
        "branin is non-negative"
    );
    let best_x = v1["best_x"].as_array().unwrap();
    assert_eq!(best_x.len(), 2);
    for (x, b) in best_x.iter().zip([[-5.0f64, 10.0], [0.0, 15.0]]) {
        let x = x.as_f64().unwrap();
        assert!((b[0]..=b[1]).contains(&x));
    }
    assert!(v1["samples"].as_array().unwrap().len() <= 256);
}

#[test]
fn uq_job_reports_sobol_indices_and_intervals() {
    let r =
        parse(r#"{"mode":"uq","benchmark":"ishigami","seed":3,"n_samples":512,"sampling":"mcm"}"#)
            .unwrap();
    let v = run_opt_job(&r, &mut ()).expect("uq job must run");
    assert_eq!(v["mode"].as_str().unwrap(), "uq");
    assert_eq!(v["n"].as_u64().unwrap(), 512);
    assert_eq!(v["sobol_estimator"].as_str().unwrap(), "saltelli_jansen");
    let s1 = v["sobol_first"].as_array().unwrap();
    let st = v["sobol_total"].as_array().unwrap();
    assert_eq!(s1.len(), 3);
    assert_eq!(st.len(), 3);
    // True Saltelli/Jansen Sobol indices stay in [0, 1]; on Ishigami ([-pi, pi]^3)
    // x2 (7*sin^2(x2), S_1 ≈ 0.838) dominates x1 (sin(x1), S_1 ≈ 0.068) and x3 (S_1 = 0).
    for (sf, st_val) in s1.iter().zip(st) {
        let sf = sf.as_f64().unwrap();
        let st_val = st_val.as_f64().unwrap();
        assert!((0.0..=1.0).contains(&sf) && (0.0..=1.0).contains(&st_val));
    }
    assert!(s1[1].as_f64().unwrap() > s1[0].as_f64().unwrap(), "{s1:?}");
    assert!(s1[1].as_f64().unwrap() > 0.6, "{s1:?}");
    assert!(v["warnings"].as_array().unwrap().is_empty());

    // Deprecated legacy single-matrix frozen-mean ratio is separated under `mean_fix_ratio`.
    let mfr = v["mean_fix_ratio"].as_object().unwrap();
    assert_eq!(mfr["deprecated"].as_bool(), Some(true));
    assert!(mfr["deprecation_note"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase()
        .contains("deprecated"));
    let res_r = mfr["residual_var_ratio"].as_array().unwrap();
    let comp_r = mfr["complement_ratio"].as_array().unwrap();
    assert_eq!(res_r.len(), 3);
    assert_eq!(comp_r.len(), 3);
    for (rr, cr) in res_r.iter().zip(comp_r) {
        let rr = rr.as_f64().unwrap();
        let cr = cr.as_f64().unwrap();
        assert!((0.0..=1.0).contains(&rr) && (0.0..=1.0).contains(&cr));
        assert!((rr + cr - 1.0).abs() < 1e-9);
    }

    let ci95 = v["ci95"].as_array().unwrap();
    let ci68 = v["ci68"].as_array().unwrap();
    assert!(ci95[0].as_f64().unwrap() <= ci68[0].as_f64().unwrap());
    assert!(ci68[1].as_f64().unwrap() <= ci95[1].as_f64().unwrap());
    assert!(v["samples"].as_array().unwrap().len() <= 256);

    // Correlated inputs (rho > 0) work and emit an explicit Sobol independence warning.
    let rc =
        parse(r#"{"mode":"uq","benchmark":"ishigami","seed":3,"n_samples":64,"rho":0.5}"#).unwrap();
    let vc = run_opt_job(&rc, &mut ()).expect("correlated uq job must run");
    assert_eq!(vc["n"].as_u64().unwrap(), 64);
    assert_eq!(vc["rho"].as_f64().unwrap(), 0.5);
    assert_eq!(vc["sobol_estimator"].as_str().unwrap(), "saltelli_jansen");
    let warns = vc["warnings"].as_array().unwrap();
    assert!(
        warns
            .iter()
            .filter_map(|w| w.as_str())
            .any(|w| w.contains("rho") && w.contains("independent")),
        "expected correlated-input Sobol warning, got {warns:?}"
    );
}

#[test]
fn uq_job_ishigami_matches_analytic_sobol_and_separates_mean_fix_ratio() {
    let exact = ishigami_variance(7.0, 0.1).unwrap();
    let r = parse(
        r#"{"mode":"uq","benchmark":"ishigami","seed":42,"n_samples":8192,"sampling":"sobol"}"#,
    )
    .unwrap();
    let v = run_opt_job(&r, &mut ()).expect("ishigami uq job must run");
    assert_eq!(v["sobol_estimator"].as_str().unwrap(), "saltelli_jansen");
    assert!(
        v["warnings"].as_array().unwrap().is_empty(),
        "power-of-two independent Sobol should have no warnings: {:?}",
        v["warnings"]
    );

    let mean = v["mean"].as_f64().unwrap();
    let std = v["std"].as_f64().unwrap();
    assert!(
        (mean - 3.5).abs() < 0.05,
        "expected Ishigami mean ~3.5, got {mean}"
    );
    assert!(
        (std - exact.total.sqrt()).abs() < 0.05,
        "expected Ishigami std ~{}, got {std}",
        exact.total.sqrt()
    );

    let s1: Vec<f64> = v["sobol_first"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect();
    let st: Vec<f64> = v["sobol_total"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect();
    for i in 0..3 {
        assert!(
            (s1[i] - exact.s_first[i]).abs() < 0.02,
            "S_1[{i}]: got {}, expected {}",
            s1[i],
            exact.s_first[i]
        );
        assert!(
            (st[i] - exact.s_total[i]).abs() < 0.02,
            "S_T[{i}]: got {}, expected {}",
            st[i],
            exact.s_total[i]
        );
    }
    // Pure interaction on x3: S_1[2] ≈ 0 while S_T[2] ≈ 0.0939; ordering S_1[1] > S_1[0] > S_1[2].
    assert!(
        s1[1] > s1[0] && s1[0] > s1[2],
        "unexpected ordering: {s1:?}"
    );
    assert!(
        s1[2] < 0.02 && st[2] > 0.05,
        "x3 interaction: S1={s1:?}, ST={st:?}"
    );

    // Deprecated mean_fix_ratio matches frozen-mean residual ratios and differs from Sobol S_1.
    let mfr = &v["mean_fix_ratio"];
    assert_eq!(mfr["deprecated"].as_bool(), Some(true));
    let expected_residual = [
        exact.v2 / exact.total,
        (exact.v1 + exact.v13) / exact.total,
        (exact.v1 + exact.v2) / exact.total,
    ];
    let res_r: Vec<f64> = mfr["residual_var_ratio"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect();
    for i in 0..3 {
        assert!(
            (res_r[i] - expected_residual[i]).abs() < 0.02,
            "mean_fix_ratio.residual_var_ratio[{i}]: got {}, expected {}",
            res_r[i],
            expected_residual[i]
        );
        assert!(
            (s1[i] - res_r[i]).abs() > 0.5,
            "dim {i}: sobol_first ({}) must differ from mean_fix_ratio ({})",
            s1[i],
            res_r[i]
        );
    }

    // Non-power-of-two Sobol sample count emits a warning.
    let r_np2 = parse(
        r#"{"mode":"uq","benchmark":"ishigami","seed":42,"n_samples":500,"sampling":"sobol"}"#,
    )
    .unwrap();
    let v_np2 = run_opt_job(&r_np2, &mut ()).expect("non-pow2 sobol uq job must run");
    assert!(
        v_np2["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|w| w.as_str())
            .any(|w| w.contains("power of two")),
        "expected power-of-two warning, got {:?}",
        v_np2["warnings"]
    );
}

#[test]
fn pareto_job_finds_a_front() {
    let r = parse(r#"{"mode":"pareto","seed":11,"n_samples":64,"bounds":[[0.0,1.0],[0.0,1.0]]}"#)
        .unwrap();
    let v = run_opt_job(&r, &mut ()).expect("pareto job must run");
    let front = v["front"].as_array().unwrap();
    assert!(front.len() >= 2, "ZDT1 front must have points");
    let dominated = v["dominated"].as_u64().unwrap() as usize;
    assert_eq!(dominated + front.len(), 64);
    for pt in front {
        let o = pt.as_array().unwrap();
        assert_eq!(o.len(), 2);
        assert!(o[0].as_f64().unwrap().is_finite());
        assert!(o[1].as_f64().unwrap().is_finite());
    }
}

#[test]
fn cancelling_hooks_stops_every_mode() {
    for body in [
        r#"{"mode":"bayes","benchmark":"branin","n_iter":4}"#,
        r#"{"mode":"uq","benchmark":"ishigami","n_samples":32}"#,
        r#"{"mode":"pareto","n_samples":32}"#,
    ] {
        let r = parse(body).unwrap();
        let e = run_opt_job(&r, &mut CancelHooks).expect_err("must be cancelled");
        assert_eq!(e, OPT_CANCELLED);
    }
}
