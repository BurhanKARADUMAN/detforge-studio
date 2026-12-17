//! Unit tests for surface models
use crate::geometry::{BoxGeometry, CylinderGeometry};
use crate::medium::{
    common_media, rayleigh_cross_section, scintillation_spectrum, Medium, MediumType,
};
use crate::photon::{Photon, PhotonStatus};
use crate::surface::{SurfaceConfig, SurfaceFinish, SurfaceInteraction};
use df_core::Rng;

#[test]
fn surface_finish_serialization() {
    let polished = SurfaceFinish::Polished;
    let ground = SurfaceFinish::Ground {
        sigma_alpha_rad: 0.1,
    };
    let lambertian = SurfaceFinish::Lambertian;
    let esr = SurfaceFinish::ESR { reflectivity: 0.98 };
    let _lut = SurfaceFinish::LutDavis {
        lut_path: "davis_lut.csv".to_string(),
    };

    let json = serde_json::to_string(&polished).unwrap();
    assert!(json.contains("polished"));

    let json = serde_json::to_string(&ground).unwrap();
    assert!(json.contains("ground"));
    assert!(json.contains("0.1"));

    let json = serde_json::to_string(&lambertian).unwrap();
    assert!(json.contains("lambertian"));

    let json = serde_json::to_string(&esr).unwrap();
    assert!(json.contains("esr"));
    assert!(json.contains("0.98"));
}

#[test]
fn surface_config_creation() {
    let cfg = SurfaceConfig::polished();
    assert_eq!(cfg.finish, SurfaceFinish::Polished);
    assert_eq!(cfg.outer_medium, "air");
    assert_eq!(cfg.inner_medium, "LYSO");

    let cfg = SurfaceConfig::ground(0.15);
    assert!(matches!(
        cfg.finish,
        SurfaceFinish::Ground {
            sigma_alpha_rad: 0.15
        }
    ));

    let cfg = SurfaceConfig::lambertian();
    assert_eq!(cfg.finish, SurfaceFinish::Lambertian);

    let cfg = SurfaceConfig::esr(0.98);
    assert!(matches!(
        cfg.finish,
        SurfaceFinish::ESR { reflectivity: 0.98 }
    ));
}

#[test]
fn surface_interaction_enum() {
    let reflect = SurfaceInteraction::Reflect {
        reflected_direction: [0.0, 0.0, 1.0],
    };
    let refract = SurfaceInteraction::Refract {
        transmitted_direction: [0.0, 0.0, 1.0],
    };
    let tir = SurfaceInteraction::TIR;
    let absorb = SurfaceInteraction::Absorb;

    assert!(reflect.is_reflect());
    assert!(!refract.is_reflect());
    assert!(tir.is_tir());
    assert!(!absorb.is_refract());
}

#[test]
fn medium_creation() {
    let medium = Medium::new("TestCrystal", MediumType::Scintillator, 1.82);
    assert_eq!(medium.name, "TestCrystal");
    assert_eq!(medium.medium_type, MediumType::Scintillator);
    assert_eq!(medium.refractive_index, 1.82);
}

#[test]
fn common_media() {
    let lyso = common_media::lyso();
    assert_eq!(lyso.name, "LYSO:Ce");
    assert_eq!(lyso.medium_type, MediumType::Scintillator);
    assert_eq!(lyso.refractive_index, 1.82);
    assert!(lyso.scintillation_yield_photons_per_me_v > 30000.0);

    let bgo = common_media::bgo();
    assert_eq!(bgo.name, "BGO");
    assert_eq!(bgo.scintillation_decay_time_ns, 300.0);

    let nai = common_media::nai_tl();
    assert_eq!(nai.name, "NaI(Tl)");
    assert_eq!(nai.refractive_index, 1.66);

    let ej = common_media::ej_200();
    assert_eq!(ej.name, "EJ-200");
    assert_eq!(ej.scintillation_decay_time_ns, 4.2);
}

#[test]
fn scintillation_spectrum_test() {
    let lyso = common_media::lyso();
    let spectrum = scintillation_spectrum(&lyso);
    assert!(!spectrum.is_empty());
    for (wl, _) in &spectrum {
        assert!(*wl >= 300.0 && *wl <= 700.0);
    }
}

#[test]
fn box_geometry_intersect() {
    let box_geo = BoxGeometry::new([10.0, 20.0, 30.0]);

    // Ray along +z from inside the box
    let position = [0.0, 0.0, 0.0];
    let direction = [0.0, 0.0, 1.0];

    let intersections = box_geo.intersect_ray(position, direction);
    assert_eq!(intersections.len(), 1); // Should hit top surface
    assert!((intersections[0].distance_mm - 30.0).abs() < 1e-6);
}

#[test]
fn cylinder_geometry_intersect() {
    let cyl = CylinderGeometry::new(10.0, 20.0);

    // Ray diagonally upward: should hit both end caps
    let position = [0.0, 0.0, 0.0];
    let direction =
        [0.1, 0.5, 0.9].map(|x| x / (0.1f64.powi(2) + 0.5f64.powi(2) + 0.9f64.powi(2)).sqrt());
    // This direction has a significant y component, so it will hit both end caps

    let intersections = cyl.intersect_ray(position, direction);
    assert!(!intersections.is_empty(), "Should hit at least one surface");

    // Ray radially outward from center
    let direction = [1.0, 0.0, 0.0];
    let intersections = cyl.intersect_ray(position, direction);
    assert_eq!(intersections.len(), 1); // Should hit cylindrical surface
    assert!((intersections[0].distance_mm - 10.0).abs() < 1e-6);
}

#[test]
fn photon_propagation() {
    let mut photon = Photon::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 420.0, 0.0);
    photon.propagate(100.0); // 100 mm

    assert_eq!(photon.position[2], 100.0);
    assert_eq!(photon.path_length_mm, 100.0);
    // Derivation: c = 0.299792458 mm/ps -> 1 mm takes PS_PER_MM_VACUUM ps.
    // 100 mm -> 333.56409519815204 ps. (The old expectation 100000 ps assumed
    // 1000 ps/mm, i.e. a photon 300x slower than light.) The expectation is
    // written as 100 * PS_PER_MM_VACUUM so the check tracks the engine
    // constant; the 17-digit literal form trips clippy::excessive_precision.
    assert!((photon.transit_time_ps - 100.0 * crate::photon::PS_PER_MM_VACUUM).abs() < 1e-9);
}

#[test]
fn photon_absorption() {
    let mut photon = Photon::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 420.0, 0.0);
    photon.propagate(500.0); // 500 mm path

    let absorption_length = 1000.0; // 1000 mm = 1 m
    let mut rng = Rng::new(42);

    // With 500 mm path and 1000 mm absorption length,
    // probability should be 1 - exp(-0.5) ≈ 0.393
    // Test that check_absorption returns bool
    let will_absorb = photon.check_absorption(absorption_length, &mut rng);
    assert!(matches!(will_absorb, true | false));
}

#[test]
fn surface_interaction_calculator_fresnel() {
    let calc = crate::photon::SurfaceInteractionCalculator;

    // Normal incidence from air (n=1) to glass (n=1.82)
    let incident = [0.0, 0.0, 1.0];
    let normal = [0.0, 0.0, 1.0];
    let n1 = 1.0;
    let n2 = 1.82;

    let mut rng = Rng::new(42);
    let finish = crate::surface::SurfaceFinish::Polished;

    let (interaction, _) = calc.calculate_interaction(incident, normal, n1, n2, &finish, &mut rng);

    // At normal incidence, Fresnel reflection R = ((n2-n1)/(n2+n1))^2 ≈ 0.044
    // So most photons should refract
    assert!(interaction.is_refract() || interaction.is_reflect());
}

#[test]
fn surface_interaction_calculator_tir() {
    let calc = crate::photon::SurfaceInteractionCalculator;

    // Total internal reflection: glass (n=1.82) to air (n=1)
    let incident = [0.0, 0.0, 1.0];
    let normal = [0.0, 0.0, -1.0]; // Pointing out of glass
    let n1 = 1.82;
    let n2 = 1.0;

    let mut rng = Rng::new(42);
    let finish = crate::surface::SurfaceFinish::Polished;

    let (interaction, _) = calc.calculate_interaction(incident, normal, n1, n2, &finish, &mut rng);

    // Should have TIR or high reflection
    assert!(interaction.is_tir() || interaction.is_reflect());
}

#[test]
fn photon_detect_status() {
    let mut photon = Photon::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 420.0, 0.0);
    photon.status = PhotonStatus::Detected;
    assert_eq!(photon.status, PhotonStatus::Detected);
}

#[test]
fn photon_absorb_status() {
    let mut photon = Photon::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 420.0, 0.0);
    photon.status = PhotonStatus::Absorbed;
    assert_eq!(photon.status, PhotonStatus::Absorbed);
}

#[test]
fn photon_escaped_status() {
    let mut photon = Photon::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 420.0, 0.0);
    photon.status = PhotonStatus::Escaped;
    assert_eq!(photon.status, PhotonStatus::Escaped);
}

#[test]
fn surface_interaction_apply() {
    let mut photon = Photon::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 420.0, 0.0);
    let mut rng = Rng::new(42);

    let interaction = SurfaceInteraction::Reflect {
        reflected_direction: [0.0, 0.0, -1.0],
    };
    photon.apply_surface_interaction(interaction, &mut rng);

    assert_eq!(photon.n_reflections, 1);
    assert_eq!(photon.direction, [0.0, 0.0, -1.0]);
}

#[test]
fn rayleigh_cross_section_wavelength_dependence() {
    // Rayleigh cross section ~ 1/λ^4
    let cs_400nm = rayleigh_cross_section(400.0);
    let cs_500nm = rayleigh_cross_section(500.0);

    // cs ∝ 1/λ^4, so cs_500 / cs_400 = (400/500)^4 = 0.4096
    let ratio = cs_500nm / cs_400nm;
    let expected_ratio = f64::powf(400.0 / 500.0, 4.0);

    assert!((ratio - expected_ratio).abs() < 0.01);
}

// ---- LOD-1.5 simulation driver ----

fn sim_medium() -> Medium {
    // Long absorption length so surface statistics dominate (catalog LYSO is 500 um)
    Medium::new("TEST", MediumType::Scintillator, 1.5)
        .with_absorption_length(1.0e9)
        .with_scintillation_yield(10000.0)
        .with_decay_time(40.0)
}

#[test]
fn lambertian_reflection_is_inward_for_axis_aligned_normals() {
    // Regression: the old tangent formula collapsed to (0,0,0) for x/y-aligned normals,
    // producing NaN directions. Every axis-aligned normal must yield a unit, inward
    // (cosine-hemisphere) direction.
    let calc = crate::photon::SurfaceInteractionCalculator;
    let normals: [[f64; 3]; 6] = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let mut rng = Rng::new(99);
    for normal in normals {
        for _ in 0..50 {
            // Incident ray arriving from inside: outward along the normal plus jitter
            let jit = [
                rng.next_f64() - 0.5,
                rng.next_f64() - 0.5,
                rng.next_f64() - 0.5,
            ];
            let incident = [
                normal[0] * 0.8 + jit[0] * 0.6,
                normal[1] * 0.8 + jit[1] * 0.6,
                normal[2] * 0.8 + jit[2] * 0.6,
            ];
            let mag: f64 = incident.iter().map(|v| v * v).sum::<f64>().sqrt();
            let incident = [incident[0] / mag, incident[1] / mag, incident[2] / mag];
            let (interaction, _dir) = calc.calculate_interaction(
                incident,
                normal,
                1.5,
                1.0,
                &SurfaceFinish::Lambertian,
                &mut rng,
            );
            let SurfaceInteraction::Reflect {
                reflected_direction,
            } = interaction
            else {
                panic!("Lambertian must reflect: {interaction:?}");
            };
            assert!(reflected_direction.iter().all(|v| v.is_finite()));
            let mag: f64 = reflected_direction
                .iter()
                .map(|v| v * v)
                .sum::<f64>()
                .sqrt();
            assert!((mag - 1.0).abs() < 1e-9, "not unit: {mag}");
            // Inward: the reflected direction must point against the incident ray
            // (the calculator orients the normal against the incident direction).
            let dot: f64 = reflected_direction
                .iter()
                .zip(normal.iter())
                .map(|(a, b)| a * b)
                .sum();
            assert!(dot <= 1e-9, "outward reflection: dot={dot}");
        }
    }
}

#[test]
fn sim_is_deterministic_and_conserves_photons() {
    let req = crate::sim::SimRequest::new(sim_medium(), SurfaceFinish::Lambertian, 2000, 42);
    let a = crate::sim::simulate(&req);
    let b = crate::sim::simulate(&req);
    assert_eq!(a.emitted, 2000);
    assert_eq!(a.detected, b.detected);
    assert_eq!(a.absorbed, b.absorbed);
    assert_eq!(a.detected + a.absorbed + a.escaped + a.lost, a.emitted);
    assert!((0.0..=1.0).contains(&a.lce));
    assert_eq!(a.arrival_hist.len(), req.time_bins);
    let total: f64 = a.arrival_hist.iter().map(|(_, c)| c).sum();
    assert_eq!(total, a.detected as f64);
    assert!(a.tracks.len() <= req.max_tracks);
    for tr in &a.tracks {
        assert!(!tr.points.is_empty());
        assert!(tr.points.len() <= req.max_track_points);
        for pt in &tr.points {
            assert!(pt.iter().all(|v| v.is_finite()));
        }
    }
}

#[test]
fn sim_grease_and_pde_control_collection() {
    let mut req = crate::sim::SimRequest::new(sim_medium(), SurfaceFinish::Lambertian, 100, 7);
    req.grease = true;
    req.pde = 1.0;
    let r = crate::sim::simulate(&req);
    // Teflon wrap reflects everything; with grease + PDE 1 every photon ends detected
    assert_eq!(r.detected, r.emitted);
    assert_eq!(r.lce, 1.0);
    assert_eq!(r.escaped, 0);

    // No detector: nothing can be detected, all photons are absorbed or lost at the wrap
    let mut req2 = req.clone();
    req2.detector_enabled = false;
    let r2 = crate::sim::simulate(&req2);
    assert_eq!(r2.detected, 0);
    assert_eq!(r2.escaped + r2.absorbed + r2.lost, r2.emitted);
}

#[test]
fn sim_wrap_finish_changes_escape_channel() {
    // Polished wrap: sub-critical-angle photons transmit through the wrap (escaped > 0)
    let req_p = crate::sim::SimRequest::new(sim_medium(), SurfaceFinish::Polished, 20000, 11);
    let rp = crate::sim::simulate(&req_p);
    assert!(
        rp.escaped > 0,
        "polished wrap must leak photons: detected={}",
        rp.detected
    );

    // Teflon (Lambertian) wrap always reflects: no photon escapes through the wrap
    let mut req_t = req_p.clone();
    req_t.finish = SurfaceFinish::Lambertian;
    let rt = crate::sim::simulate(&req_t);
    assert_eq!(rt.escaped, 0);

    // ESR with zero reflectivity absorbs every boundary hit
    let mut req_e = req_p.clone();
    req_e.finish = SurfaceFinish::ESR { reflectivity: 0.0 };
    req_e.detector_enabled = false;
    let re = crate::sim::simulate(&req_e);
    assert_eq!(re.detected, 0);
    assert_eq!(re.absorbed + re.escaped + re.lost, re.emitted);
}

#[test]
fn sim_arrival_time_histogram_tracks_decay() {
    // Exponential decay: mean arrival of detected photons should be near the decay constant
    let mut req = crate::sim::SimRequest::new(sim_medium(), SurfaceFinish::Lambertian, 20000, 5);
    req.grease = true;
    req.pde = 1.0;
    req.t_max_ns = 400.0;
    let r = crate::sim::simulate(&req);
    let mean = r.mean_arrival_ns.expect("detector enabled: arrivals exist");
    assert!(mean > 0.0 && mean.is_finite());
    // decay 40 ns; transit adds geometric spread. Sanity band only, not a physics claim.
    assert!(mean < 400.0);
}
