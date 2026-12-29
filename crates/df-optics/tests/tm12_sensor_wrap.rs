//! TM.12: wrap in optical contact with its own index, finite sensor area and cover window.
use df_core::Rng;
use df_optics::medium::common_media;
use df_optics::photon::SurfaceInteractionCalculator;
use df_optics::sim::{
    simulate_extended, simulate_with_options, ExtendedResult, SensorWindow, SimExtras, SimOptions,
    SimRequest,
};
use df_optics::surface::{ContactWrap, SurfaceFinish, SurfaceInteraction, TeflonWrap};
use std::f64::consts::PI;

const HALF: [f64; 3] = [1.0, 1.0, 1.5];

fn req(half: [f64; 3], photons: u64, seed: u64, l_abs_mm: f64) -> SimRequest {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = 1.82;
    crystal.absorption_length_um = l_abs_mm * 1000.0;
    let mut r = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
    r.half_sizes = half;
    r.pde = 1.0;
    r.max_tracks = 0;
    r.time_bins = 500;
    r.max_steps = 100_000;
    r
}

/// Optical settings attributed to JINST 8 P07014 (second-hand, see validation/tm12/TM12.md).
fn published(n_coupling: f64) -> (SimOptions, ContactWrap) {
    (
        SimOptions {
            coupling_index: Some(n_coupling),
            teflon: None,
            scatter_length_mm: Some(700.0),
        },
        ContactWrap {
            reflectivity: 0.98,
            refractive_index: 1.37,
            sigma_alpha_rad: 0.5_f64.to_radians(),
        },
    )
}

fn sensor(half: [f64; 2], thickness_mm: f64, refractive_index: f64) -> Option<SensorWindow> {
    Some(SensorWindow {
        active_half_mm: half,
        thickness_mm,
        refractive_index,
    })
}

fn run(r: &SimRequest, o: &SimOptions, x: SimExtras) -> ExtendedResult {
    let e = simulate_extended(r, o, &x).expect("valid inputs");
    let s = &e.sim;
    assert_eq!(s.detected + s.absorbed + s.escaped + s.lost, s.emitted);
    assert_eq!(s.lost, s.pde_missed + s.step_limit_lost + e.edge_lost);
    e
}

/// Acceptance check of the optical prior, independent of any timing: light transfer of
/// 2x2xL mm crystals with grease (n = 1.41) within 8 % of the published values.
#[test]
fn published_optics_reproduce_the_published_light_transfer() {
    let (o, w) = published(1.41);
    for (len, lte) in [(3.0, 0.682), (5.0, 0.617), (10.0, 0.497), (20.0, 0.386)] {
        let r = req([1.0, 1.0, 0.5 * len], 100_000, 12, 300.0);
        let x = SimExtras {
            contact_wrap: Some(w),
            sensor: None,
        };
        let got = run(&r, &o, x).sim.lce;
        assert!((got / lte - 1.0).abs() <= 0.08, "{len} mm: {got} vs {lte}");
    }
}

/// Window 0 and an active area larger than the crystal: the earlier result, bit for bit.
#[test]
fn no_window_and_large_area_reproduce_the_old_result_exactly() {
    let r = req(HALF, 50_000, 3, 400.0);
    let o = SimOptions {
        coupling_index: Some(1.465),
        teflon: Some(TeflonWrap {
            reflectivity: 0.935,
            air_gap: true,
            sigma_alpha_rad: 0.2,
        }),
        scatter_length_mm: None,
    };
    let old = simulate_with_options(&r, &o);
    for sensor in [None, sensor([1.5, 1.2], 0.0, 1.5)] {
        let new = run(
            &r,
            &o,
            SimExtras {
                contact_wrap: None,
                sensor,
            },
        );
        assert_eq!(new.edge_lost, 0);
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            serde_json::to_string(&new.sim).unwrap()
        );
    }
}

/// Active area equal to the crystal end: the edge loss grows with the window thickness.
#[test]
fn edge_loss_grows_with_window_thickness() {
    let (o, w) = published(1.465);
    let r = req(HALF, 60_000, 5, 300.0);
    let at = |t: f64| {
        run(
            &r,
            &o,
            SimExtras {
                contact_wrap: Some(w),
                sensor: sensor([1.0, 1.0], t, 1.5),
            },
        )
    };
    let runs: Vec<ExtendedResult> = [0.0, 0.05, 0.1, 0.2, 0.4].map(at).into();
    assert_eq!(runs[0].edge_lost, 0);
    for p in runs.windows(2) {
        assert!(p[1].edge_lost > p[0].edge_lost);
        assert!(p[1].sim.detected < p[0].sim.detected);
    }
}

/// Black walls, equal indices, point source on the axis at distance `h` from the end face: the
/// detected fraction is the solid angle of the active rectangle at `h + t`, in closed form. The
/// thin-window loss is then `-t dOmega/dd / 4 pi`.
#[test]
fn thin_window_loss_matches_the_closed_form_solid_angle() {
    let n = 1.82;
    let frac = |d: f64| (1.0 / (d * (2.0 + d * d).sqrt())).atan() / PI; // half sizes 1 x 1
    let mut r = req(HALF, 400_000, 8, 1e12);
    let h = 1.0;
    r.emission_pos_mm = Some([0.0, 0.0, HALF[2] - h]);
    let o = SimOptions {
        coupling_index: Some(n),
        ..Default::default()
    };
    let black = Some(ContactWrap {
        reflectivity: 0.0,
        refractive_index: n,
        sigma_alpha_rad: 0.0,
    });
    for t in [0.0, 0.05, 0.1, 0.5] {
        let e = run(
            &r,
            &o,
            SimExtras {
                contact_wrap: black,
                sensor: sensor([1.0, 1.0], t, n),
            },
        );
        let want = frac(h + t);
        let sd = (want * (1.0 - want) / r.photons as f64).sqrt();
        assert!((e.sim.lce - want).abs() < 4.0 * sd, "t={t}: {}", e.sim.lce);
        // the loss itself, against the first-order (thin-window) estimate
        let loss = e.edge_lost as f64 / r.photons as f64;
        let slope = (frac(h - 1e-4) - frac(h + 1e-4)) / 2e-4;
        let second = (frac(h + 1e-2) - 2.0 * frac(h) + frac(h - 1e-2)) / 1e-4;
        if t <= 0.1 {
            let tol = 4.0 * (loss.max(1e-6) / r.photons as f64).sqrt() + second.abs() * t * t;
            assert!((loss - slope * t).abs() < tol, "t={t}: {loss}");
        }
    }
}

/// Different window index: refraction, the Fresnel loss at the window and the landing position
/// against a separate quadrature over the emission direction (light reflected at the window goes
/// back into the crystal and is absorbed by the black walls).
#[test]
fn refracting_window_matches_an_independent_quadrature() {
    let (n1, n2, h, t) = (1.82_f64, 1.5_f64, 1.0, 0.3);
    let mut want = 0.0;
    let (nc, np) = (4000, 720);
    for i in 0..nc {
        let c = (i as f64 + 0.5) / nc as f64;
        let s = (1.0 - c * c).sqrt();
        let st = n1 / n2 * s;
        if st >= 1.0 {
            continue;
        }
        let ct = (1.0 - st * st).sqrt();
        let rs = ((n1 * c - n2 * ct) / (n1 * c + n2 * ct)).powi(2);
        let rp = ((n2 * c - n1 * ct) / (n2 * c + n1 * ct)).powi(2);
        for j in 0..np {
            let (sp, cp) = (2.0 * PI * (j as f64 + 0.5) / np as f64).sin_cos();
            let side = sp.abs().max(cp.abs());
            let exit = h * s / c * side;
            if exit <= 1.0 && exit + t * st / ct * side <= 1.0 {
                want += 1.0 - 0.5 * (rs + rp);
            }
        }
    }
    want *= 0.5 / (nc * np) as f64;
    let mut r = req(HALF, 400_000, 21, 1e12);
    r.emission_pos_mm = Some([0.0, 0.0, HALF[2] - h]);
    let o = SimOptions {
        coupling_index: Some(n1),
        ..Default::default()
    };
    let x = SimExtras {
        contact_wrap: Some(ContactWrap {
            reflectivity: 0.0,
            refractive_index: n1,
            sigma_alpha_rad: 0.0,
        }),
        sensor: sensor([1.0, 1.0], t, n2),
    };
    let got = run(&r, &o, x).sim.lce;
    let sd = (want * (1.0 - want) / r.photons as f64).sqrt();
    assert!((got - want).abs() < 4.0 * sd + 1e-3 * want, "{got} {want}");
}

/// The window delays every detected photon by at least its thickness times `n / c`.
#[test]
fn window_adds_transit_time() {
    let mut r = req(HALF, 20_000, 2, 300.0);
    r.time_bins = 20_000;
    let (o, w) = published(1.5);
    let mean = |t: f64| {
        let e = run(
            &r,
            &o,
            SimExtras {
                contact_wrap: Some(w),
                sensor: sensor([1e6, 1e6], t, 1.5),
            },
        );
        let h = &e.sim.transit_hist;
        let (a, b) = h
            .iter()
            .fold((0.0, 0.0), |(a, b), v| (a + v.0 * v.1, b + v.1));
        (a / b, e.sim.detected)
    };
    let ((t0, n0), (t1, n1)) = (mean(0.0), mean(0.2));
    // Matched index and unbounded area lose nothing. The window draws one more random number per
    // photon, so the runs are independent: compare within 5 sigma.
    let sd = (2.0 * n0 as f64 * (1.0 - n0 as f64 / r.photons as f64)).sqrt();
    assert!((n0 as f64 - n1 as f64).abs() < 5.0 * sd, "{n0} {n1}");
    let min_ns = 0.2 * 1.5 / 299.792_458;
    assert!(t1 - t0 > min_ns && t1 - t0 < 4.0 * min_ns, "{}", t1 - t0);
}

/// Index 1 is the old air-gap wrap bit for bit; an index equal to the crystal is the old
/// optically coupled diffuser within statistics.
#[test]
fn contact_wrap_limits() {
    let r = req(HALF, 100_000, 17, 300.0);
    let old = |air_gap: bool, sigma: f64| {
        let o = SimOptions {
            coupling_index: Some(1.41),
            teflon: Some(TeflonWrap {
                reflectivity: 0.95,
                air_gap,
                sigma_alpha_rad: sigma,
            }),
            scatter_length_mm: None,
        };
        simulate_with_options(&r, &o)
    };
    let new = |n: f64, sigma: f64| {
        let o = SimOptions {
            coupling_index: Some(1.41),
            ..Default::default()
        };
        let x = SimExtras {
            contact_wrap: Some(ContactWrap {
                reflectivity: 0.95,
                refractive_index: n,
                sigma_alpha_rad: sigma,
            }),
            sensor: None,
        };
        run(&r, &o, x).sim
    };
    let (a, b) = (old(true, 0.1), new(1.0, 0.1));
    assert_eq!((a.detected, a.absorbed), (b.detected, b.absorbed));
    assert_eq!(a.transit_hist, b.transit_hist);
    let (a, b) = (old(false, 0.0).lce, new(1.82, 0.0).lce);
    assert!((a - b).abs() < 5.0 * (0.5 / r.photons as f64).sqrt());
    // no absorption anywhere: every photon is detected
    let mut l = req(HALF, 2_000, 4, 1e15);
    l.max_steps = 1_000_000;
    let (o, mut w) = published(1.41);
    w.reflectivity = 1.0;
    let x = SimExtras {
        contact_wrap: Some(w),
        sensor: None,
    };
    assert_eq!(run(&l, &o, x).sim.detected, l.photons);
}

/// Black layer behind a smooth interface: only Fresnel and total reflection return light.
#[test]
fn contact_wrap_returns_fresnel_and_total_reflection() {
    let w = ContactWrap {
        reflectivity: 0.0,
        refractive_index: 1.37,
        sigma_alpha_rad: 0.0,
    };
    let calc = SurfaceInteractionCalculator;
    let mut rng = Rng::new(1);
    let mut back = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        let n = 200_000;
        let hits = (0..n)
            .filter(|_| {
                let (i, d) =
                    calc.calculate_contact_wrap([s, 0.0, c], [0.0, 0.0, 1.0], 1.82, &w, &mut rng);
                let r = i.is_reflect() || i.is_tir();
                assert!(r || i == SurfaceInteraction::Absorb);
                assert!(!r || (d[0] - s).abs() < 1e-12 && (d[2] + c).abs() < 1e-12);
                r
            })
            .count();
        hits as f64 / n as f64
    };
    let r0 = ((1.82_f64 - 1.37) / (1.82 + 1.37)).powi(2);
    assert!((back(0.0) - r0).abs() < 5.0 * (r0 / 200_000.0).sqrt());
    let critical = (1.37_f64 / 1.82).asin().to_degrees();
    assert_eq!(back(critical + 0.1), 1.0);
    assert!(back(critical - 2.0) < 0.5);
}

#[test]
fn invalid_extras_are_refused() {
    let r = req(HALF, 10, 1, 300.0);
    let (o, w) = published(1.41);
    let bad = |x: SimExtras| simulate_extended(&r, &o, &x).is_err();
    let wrap = |c: ContactWrap| SimExtras {
        contact_wrap: Some(c),
        sensor: None,
    };
    let sens = |s: Option<SensorWindow>| SimExtras {
        contact_wrap: Some(w),
        sensor: s,
    };
    assert!(!bad(wrap(w)));
    for (refl, n, sigma) in [
        (1.1, 1.37, 0.0),
        (f64::NAN, 1.37, 0.0),
        (0.98, 0.9, 0.0),
        (0.98, f64::NAN, 0.0),
        (0.98, 1.37, -0.1),
    ] {
        assert!(bad(wrap(ContactWrap {
            reflectivity: refl,
            refractive_index: n,
            sigma_alpha_rad: sigma,
        })));
    }
    assert!(!bad(sens(sensor([1.0, 1.0], 0.2, 1.5))));
    for s in [
        sensor([0.0, 1.0], 0.2, 1.5),
        sensor([1.0, f64::INFINITY], 0.2, 1.5),
        sensor([1.0, 1.0], -0.2, 1.5),
        sensor([1.0, 1.0], f64::NAN, 1.5),
        sensor([1.0, 1.0], 0.2, 0.5),
    ] {
        assert!(bad(sens(s)), "{s:?}");
    }
    let mut arr = r.clone();
    arr.sipm_array = Some([2, 2]);
    assert!(simulate_extended(&arr, &o, &sens(sensor([1.0, 1.0], 0.2, 1.5))).is_err());
    let both = SimOptions {
        teflon: Some(TeflonWrap {
            reflectivity: 0.9,
            air_gap: true,
            sigma_alpha_rad: 0.0,
        }),
        ..o
    };
    assert!(simulate_extended(&r, &both, &wrap(w)).is_err());
}
