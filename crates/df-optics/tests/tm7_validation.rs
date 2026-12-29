//! TM.7 validation of the LCE machinery (explicit Teflon wrap, bulk scattering, coupling index):
//! photon conservation in the lossless fully reflective limit, an independent solid-angle limit,
//! convergence with the photon count, and seed reproducibility.
use df_optics::medium::common_media;
use df_optics::sim::{simulate, simulate_with_options, SimOptions, SimRequest};
use df_optics::surface::{SurfaceFinish, TeflonWrap};

const A: [f64; 3] = [1.0, 1.0, 1.5];
const B: [f64; 3] = [1.5, 1.5, 9.5];

fn req(half: [f64; 3], photons: u64, seed: u64, n_cr: f64, l_abs_mm: f64) -> SimRequest {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = n_cr;
    crystal.absorption_length_um = l_abs_mm * 1000.0;
    let mut r = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
    r.half_sizes = half;
    r.pde = 1.0;
    r.max_tracks = 0;
    r.time_bins = 200;
    r.max_steps = 100_000;
    r
}

fn opts(r: f64, air_gap: bool, sigma: f64, scat: Option<f64>) -> SimOptions {
    SimOptions {
        coupling_index: Some(1.582),
        teflon: Some(TeflonWrap {
            reflectivity: r,
            air_gap,
            sigma_alpha_rad: sigma,
        }),
        scatter_length_mm: scat,
    }
}

/// No absorption anywhere, perfect reflector, PDE 1: no photon may be absorbed or escape, and
/// every photon either reaches the sensor or is trapped. In a polished (sigma = 0) air-gap box
/// total internal reflection preserves the direction cosines, so a part of the isotropic
/// emission is trapped for ever (physical, not a bug); that trapped count must stay the same, statistically, when
/// the step budget is doubled. Every rough or optically coupled variant must trap nothing.
#[test]
fn lossless_fully_reflective_limit_conserves_all_photons() {
    for half in [A, B] {
        for (air_gap, sigma, scat) in [
            (false, 0.0, None),
            (true, 0.0, None),
            (true, 0.2, None),
            (true, 0.2, Some(150.0)),
            (false, 0.0, Some(150.0)),
        ] {
            let mut r = req(half, 400, 7, 1.81, 1e15);
            r.max_steps = 10_000;
            let o = opts(1.0, air_gap, sigma, scat);
            let t0 = std::time::Instant::now();
            let res = simulate_with_options(&r, &o);
            let tag = format!("{half:?} gap={air_gap} sigma={sigma} scat={scat:?}");
            eprintln!("{tag}: {:?} lost {}", t0.elapsed(), res.step_limit_lost);
            assert_eq!(res.absorbed, 0, "{tag}");
            assert_eq!(res.escaped, 0, "{tag}");
            assert_eq!(res.pde_missed, 0, "{tag}");
            assert_eq!(res.detected + res.step_limit_lost, res.emitted, "{tag}");
            if air_gap && sigma == 0.0 && scat.is_none() {
                assert!(res.step_limit_lost > 0, "{tag}: TIR trapping expected");
                let mut r2 = r.clone();
                r2.max_steps *= 2;
                let res2 = simulate_with_options(&r2, &o);
                // A larger budget changes the random stream of the following photons, so only a
                // statistical comparison is meaningful: the trapped count must stay the same
                // within 5 sigma (Poisson) + 10 % (slow near-critical leakage).
                let (a, b) = (res.step_limit_lost as f64, res2.step_limit_lost as f64);
                assert!(
                    (a - b).abs() < 5.0 * a.sqrt() + 0.1 * a,
                    "{tag}: {a} -> {b}"
                );
            } else {
                assert_eq!(res.step_limit_lost, 0, "{tag}");
                assert_eq!(res.detected, res.emitted, "{tag}: LCE {}", res.lce);
            }
        }
    }
}

/// Photon bookkeeping closes for a lossy configuration, and every loss channel is non-trivial.
#[test]
fn status_counts_sum_to_emitted_in_lossy_configuration() {
    let r = req(B, 50_000, 3, 1.81, 420.0);
    let res = simulate_with_options(&r, &opts(0.95, true, 0.2, Some(200.0)));
    assert_eq!(
        res.detected + res.absorbed + res.escaped + res.lost,
        res.emitted
    );
    assert_eq!(res.lost, res.pde_missed + res.step_limit_lost);
    assert_eq!(res.pde_missed, 0, "PDE = 1 must not drop photons");
    assert_eq!(res.escaped, 0, "an opaque wrap never transmits");
    assert!(res.absorbed > 0 && res.detected > 0);
}

/// Independent limit: R = 0 (every wall hit is absorbed), no absorption, coupling index = crystal
/// index (no Fresnel loss at the sensor face). LCE is then the mean solid angle of the readout
/// face over 4 pi, integrated here by quadrature, not by the photon tracker.
#[test]
fn black_walls_matched_coupling_equals_mean_solid_angle() {
    fn mean_solid_angle_fraction(h: [f64; 3]) -> f64 {
        let (nf, nv) = (40usize, [4usize, 4, 60]);
        let mut acc = 0.0;
        let mut cnt = 0.0;
        for ix in 0..nv[0] {
            for iy in 0..nv[1] {
                for iz in 0..nv[2] {
                    let p = [
                        -h[0] + (ix as f64 + 0.5) / nv[0] as f64 * 2.0 * h[0],
                        -h[1] + (iy as f64 + 0.5) / nv[1] as f64 * 2.0 * h[1],
                        -h[2] + (iz as f64 + 0.5) / nv[2] as f64 * 2.0 * h[2],
                    ];
                    let dz = h[2] - p[2];
                    let mut om = 0.0;
                    for jx in 0..nf {
                        for jy in 0..nf {
                            let x = -h[0] + (jx as f64 + 0.5) / nf as f64 * 2.0 * h[0];
                            let y = -h[1] + (jy as f64 + 0.5) / nf as f64 * 2.0 * h[1];
                            let r2 = (x - p[0]).powi(2) + (y - p[1]).powi(2) + dz * dz;
                            om += dz / r2.powf(1.5);
                        }
                    }
                    om *= 4.0 * h[0] * h[1] / (nf * nf) as f64;
                    acc += om / (4.0 * std::f64::consts::PI);
                    cnt += 1.0;
                }
            }
        }
        acc / cnt
    }
    for half in [A, B] {
        let expected = mean_solid_angle_fraction(half);
        let n_ph = 150_000u64;
        let mut r = req(half, n_ph, 11, 1.81, 1e15);
        r.photons = n_ph;
        let o = SimOptions {
            coupling_index: Some(1.81),
            teflon: Some(TeflonWrap {
                reflectivity: 0.0,
                air_gap: false,
                sigma_alpha_rad: 0.0,
            }),
            scatter_length_mm: None,
        };
        let res = simulate_with_options(&r, &o);
        let sigma = (expected * (1.0 - expected) / n_ph as f64).sqrt();
        // 4 sigma statistics + 1 % relative quadrature allowance
        let tol = 4.0 * sigma + 0.01 * expected;
        assert!(
            (res.lce - expected).abs() < tol,
            "{half:?}: LCE {} vs solid angle {expected} (tol {tol})",
            res.lce
        );
    }
}

fn lossy(n: u64, seed: u64) -> f64 {
    let r = req(A, n, seed, 1.81, 420.0);
    simulate_with_options(&r, &opts(0.95, true, 0.2, Some(200.0))).lce
}

/// LCE converges as 1/sqrt(N): the seed-to-seed scatter matches the binomial error, and large-N
/// runs agree with each other within statistics.
#[test]
fn lce_converges_with_photon_count() {
    let big = lossy(100_000, 101);
    let mid = lossy(10_000, 102);
    let p = big;
    let s_mid = (p * (1.0 - p) / 10_000.0).sqrt();
    let s_big = (p * (1.0 - p) / 100_000.0).sqrt();
    assert!(
        (mid - big).abs() < 4.0 * (s_mid * s_mid + s_big * s_big).sqrt(),
        "mid {mid} big {big}"
    );
    // spread over 12 seeds at N = 3 000 against sqrt(p(1-p)/N)
    let vals: Vec<f64> = (0..12).map(|s| lossy(3_000, 200 + s)).collect();
    let m = vals.iter().sum::<f64>() / 12.0;
    let sd = (vals.iter().map(|v| (v - m).powi(2)).sum::<f64>() / 11.0).sqrt();
    let expect = (p * (1.0 - p) / 3_000.0).sqrt();
    assert!(
        sd > 0.4 * expect && sd < 2.2 * expect,
        "sd {sd} vs binomial {expect}"
    );
    assert!((m - p).abs() < 4.0 * expect / (12.0_f64).sqrt() + s_big * 4.0);
}

#[test]
fn same_seed_is_bit_reproducible_and_other_seed_differs() {
    let run = |seed| {
        let r = req(B, 30_000, seed, 1.81, 420.0);
        simulate_with_options(&r, &opts(0.95, true, 0.2, Some(200.0)))
    };
    let (a, b, c) = (run(5), run(5), run(6));
    assert_eq!(a.detected, b.detected);
    assert_eq!(a.absorbed, b.absorbed);
    assert_eq!(a.transit_hist, b.transit_hist);
    assert_eq!(a.arrival_hist, b.arrival_hist);
    assert!(a.detected != c.detected || a.transit_hist != c.transit_hist);
}

/// Physical monotonicity: lower reflectivity, shorter absorption length and shorter scattering
/// length (more path) cannot raise the LCE beyond statistics.
#[test]
fn lce_is_monotonic_in_reflectivity_and_absorption() {
    let l = |rr: f64, labs: f64| {
        let r = req(B, 20_000, 9, 1.81, labs);
        simulate_with_options(&r, &opts(rr, true, 0.2, None)).lce
    };
    assert!(l(0.99, 420.0) > l(0.90, 420.0) + 0.02);
    assert!(l(0.95, 1000.0) > l(0.95, 100.0));
}

/// Default options reproduce the legacy `simulate` bit for bit (existing callers are unchanged).
#[test]
fn default_options_reproduce_legacy_simulate() {
    let mut r = SimRequest::new(common_media::lyso(), SurfaceFinish::Lambertian, 30_000, 42);
    r.half_sizes = A;
    let a = simulate(&r);
    let b = simulate_with_options(&r, &SimOptions::default());
    assert_eq!(a.detected, b.detected);
    assert_eq!(a.absorbed, b.absorbed);
    assert_eq!(a.transit_hist, b.transit_hist);
}
