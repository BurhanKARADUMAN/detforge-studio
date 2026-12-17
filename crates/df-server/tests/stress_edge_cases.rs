//! Permanent adversarial fuzz & boundary-condition regression tests across
//! core DetForge engines (added after the extreme-limit stress audit).

use df_core::Rng;

#[test]
fn rng_nonfinite_parameters_never_leak_nan_or_inf() {
    let mut r = Rng::new(42);
    assert_eq!(r.next_normal(0.0, f64::NAN), 0.0);
    assert_eq!(r.next_normal(f64::NAN, 1.0), 0.0);
    assert_eq!(r.next_normal(3.5, f64::INFINITY), 3.5);
    assert_eq!(r.next_gamma(f64::NAN, 1.0), 0.0);
    assert_eq!(r.next_gamma(1.0, f64::INFINITY), 0.0);
    assert_eq!(r.next_gamma(1e-20, 1.0), 0.0);
    assert_eq!(r.next_poisson(f64::NAN), 0);
    assert_eq!(r.next_poisson(f64::INFINITY), 0);
    assert_eq!(r.next_poisson(-1.0), 0);
}

#[test]
fn optics_parallel_is_deterministic_and_handles_adversarial_inputs() {
    let req = df_optics::sim::SimRequest::new(
        df_optics::medium::common_media::lyso(),
        df_optics::surface::SurfaceFinish::ESR { reflectivity: 0.98 },
        20_000,
        2026,
    );
    let a = df_optics::sim::simulate(&req);
    let b = df_optics::sim::simulate(&req);
    assert_eq!(a.detected, b.detected);
    assert_eq!(a.absorbed, b.absorbed);
    assert_eq!(a.escaped, b.escaped);
    assert_eq!(a.lost, b.lost);
    assert_eq!(a.tracks.len(), b.tracks.len());
    assert_eq!(a.detected + a.absorbed + a.escaped + a.lost, a.emitted);

    for mutate in [
        (|r: &mut df_optics::sim::SimRequest| r.crystal.refractive_index = f64::NAN)
            as fn(&mut df_optics::sim::SimRequest),
        |r| r.t_max_ns = f64::INFINITY,
        |r| r.half_sizes = [f64::NAN, 3.0, 20.0],
        |r| r.half_sizes = [0.0, 0.0, 0.0],
        |r| r.pde = f64::NAN,
        |r| r.crystal.absorption_length_um = f64::INFINITY,
    ] {
        let mut r = df_optics::sim::SimRequest::new(
            df_optics::medium::common_media::lyso(),
            df_optics::surface::SurfaceFinish::Polished,
            100,
            7,
        );
        mutate(&mut r);
        let out = df_optics::sim::simulate(&r);
        assert!(out.lce.is_finite());
        assert!(out.mean_arrival_ns.is_none_or(f64::is_finite));
        assert!(out
            .arrival_hist
            .iter()
            .all(|(x, y)| x.is_finite() && y.is_finite()));
        assert_eq!(
            out.detected + out.absorbed + out.escaped + out.lost,
            out.emitted
        );
    }
}

#[test]
fn klein_nishina_compton_samplers_are_fast_and_valid_up_to_1_tev() {
    let mut rng = Rng::new(123);
    for &e_kev in &[0.1, 1.0, 511.0, 50_000.0, 1.0e9] {
        for _ in 0..500 {
            let c = df_spectro::sample_compton_cos_theta(e_kev, &mut rng);
            assert!(c.is_finite() && (-1.0..=1.0).contains(&c));
        }
    }
}

#[test]
fn hecht_cce_handles_infinite_drift_length_and_nan_cleanly() {
    let inf_cce =
        df_multiphysics::analytical_planar_hecht_cce(1.0, 2.0, f64::INFINITY, f64::INFINITY, true);
    assert!((inf_cce - 1.0).abs() < 1e-12, "expected 1.0, got {inf_cce}");
    let nan_cce = df_multiphysics::analytical_planar_hecht_cce(1.0, 2.0, f64::NAN, 1.0, true);
    assert!(nan_cce.is_finite());
    let zero_d = df_multiphysics::analytical_planar_hecht_cce(0.0, 0.0, 1.0, 1.0, true);
    assert_eq!(zero_d, 0.0);
}

#[test]
fn sparse_osem_runs_large_grid_without_dense_oom() {
    let n = 64;
    let geom = df_imaging::ParallelBeamGeometry::uniform(90, n).unwrap();
    let truth = df_imaging::shepp_logan_2d(n);
    let data = df_imaging::forward_project_2d(&truth, &geom, n).unwrap();
    let rep = df_imaging::iterative_reconstruct(&df_imaging::IterativeRequest {
        n,
        geom,
        data,
        method: df_imaging::IterativeMethod::Osem,
        iterations: 5,
        n_subsets: 8,
        initial: Vec::new(),
    })
    .unwrap();
    assert_eq!(rep.image.len(), n * n);
    assert!(rep.image.iter().all(|v| v.is_finite() && *v >= 0.0));
}
