//! TM.13: a different surface on the crystal face opposite to the sensor.
use df_optics::medium::common_media;
use df_optics::sim::{simulate_extended, simulate_far_face, SimExtras, SimOptions, SimRequest};
use df_optics::surface::{ContactWrap, SurfaceFinish};
use std::f64::consts::PI;

const SIDE: ContactWrap = ContactWrap {
    reflectivity: 0.98,
    refractive_index: 1.37,
    sigma_alpha_rad: 0.0087,
};
const BLACK: ContactWrap = ContactWrap {
    reflectivity: 0.0,
    refractive_index: 1.82,
    sigma_alpha_rad: 0.0,
};

fn req(photons: u64) -> SimRequest {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = 1.82;
    crystal.absorption_length_um = 3e5;
    let mut r = SimRequest::new(crystal, SurfaceFinish::Polished, photons, 7);
    r.half_sizes = [1.0, 1.0, 1.5];
    r.pde = 1.0;
    r.max_tracks = 0;
    r.max_steps = 100_000;
    r
}

fn setup(wrap: ContactWrap) -> (SimOptions, SimExtras) {
    (
        SimOptions {
            coupling_index: Some(1.82),
            ..Default::default()
        },
        SimExtras {
            contact_wrap: Some(wrap),
            sensor: None,
        },
    )
}

/// The same surface on the far face, given explicitly or not, is the same simulation.
#[test]
fn equal_far_face_is_bit_identical() {
    let r = req(50_000);
    let (o, x) = setup(SIDE);
    let a = simulate_extended(&r, &o, &x).unwrap().sim;
    let b = simulate_far_face(&r, &o, &x, Some(&SIDE)).unwrap().sim;
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
}

/// Black side walls, index-matched sensor, perfect diffuse far face, source on the axis: direct
/// solid angle plus the far-face solid angle times the Lambertian form factor between the ends
/// (numerical double-area integral over the points the source illuminates).
#[test]
fn diffuse_far_face_matches_an_independent_quadrature() {
    let mut r = req(400_000);
    r.crystal.absorption_length_um = 1e15;
    r.emission_pos_mm = Some([0.0, 0.0, 0.5]); // 1 mm to the sensor, 2 mm to the far face
    let (o, x) = setup(BLACK);
    let diffuse = ContactWrap {
        reflectivity: 1.0,
        ..BLACK
    };
    let frac = |d: f64| (1.0 / (d * (2.0 + d * d).sqrt())).atan() / PI;
    let n = 40;
    let at = |i: usize| -1.0 + 2.0 * (i as f64 + 0.5) / n as f64;
    let da = (2.0 / n as f64).powi(2);
    let mut back = 0.0;
    for i in 0..n * n {
        let (u, v) = (at(i / n), at(i % n));
        let lit = 2.0 / (4.0 * PI * (u * u + v * v + 4.0).powf(1.5)) * da;
        let form: f64 = (0..n * n)
            .map(|j| {
                let (p, q) = (at(j / n) - u, at(j % n) - v);
                9.0 / (PI * (p * p + q * q + 9.0).powi(2)) * da
            })
            .sum();
        back += lit * form;
    }
    for (far, want) in [(BLACK, frac(1.0)), (diffuse, frac(1.0) + back)] {
        let got = simulate_far_face(&r, &o, &x, Some(&far)).unwrap().sim.lce;
        let sd = (want * (1.0 - want) / r.photons as f64).sqrt();
        assert!((got - want).abs() < 4.0 * sd + 1e-3 * want, "{got} {want}");
    }
}

#[test]
fn invalid_far_face_is_refused() {
    let (o, x) = setup(SIDE);
    for bad in [
        ContactWrap {
            reflectivity: 1.1,
            ..SIDE
        },
        ContactWrap {
            refractive_index: f64::NAN,
            ..SIDE
        },
        ContactWrap {
            sigma_alpha_rad: -0.1,
            ..SIDE
        },
    ] {
        assert!(simulate_far_face(&req(10), &o, &x, Some(&bad)).is_err());
    }
}
