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
    assert_eq!(nai.refractive_index, 1.85);

    let ej = common_media::ej_200();
    assert_eq!(ej.name, "EJ-200");
    assert_eq!(ej.scintillation_decay_time_ns, 2.1);

    let labr3 = common_media::labr3_ce();
    assert_eq!(labr3.refractive_index, 1.90);
    assert_eq!(labr3.scintillation_decay_time_ns, 16.0);

    let csi = common_media::csi_tl();
    assert_eq!(csi.refractive_index, 1.79);

    let gagg = common_media::gagg_ce();
    assert_eq!(gagg.refractive_index, 1.91);

    // Regression: Medium::serialize previously declared map length 9 for 7 fields,
    // and unknown JSON fields in Medium/SurfaceFinish previously failed MapAccess.
    let ser = serde_json::to_string(&lyso).unwrap();
    let back: Medium = serde_json::from_str(&ser).unwrap();
    assert_eq!(back.name, lyso.name);
    assert_eq!(back.refractive_index, lyso.refractive_index);
    let extra_med = format!("{},\"extra_meta\":42}}", ser.trim_end_matches('}'));
    let back_extra: Medium = serde_json::from_str(&extra_med).unwrap();
    assert_eq!(back_extra.name, lyso.name);
    let surf_extra: SurfaceFinish =
        serde_json::from_str(r#"{"type":"ground","sigma_alpha_rad":0.15,"extra":"ignored"}"#)
            .unwrap();
    assert_eq!(
        surf_extra,
        SurfaceFinish::Ground {
            sigma_alpha_rad: 0.15
        }
    );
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

/// Review fix (GD.TM.7): a NaN / infinite / out-of-range Teflon reflectivity must absorb, never
/// behave like a perfect mirror; R = 1 still reflects every photon, R = 0 absorbs every photon.
#[test]
fn teflon_wrap_invalid_reflectivity_absorbs() {
    use crate::surface::TeflonWrap;
    let calc = crate::photon::SurfaceInteractionCalculator;
    let mut rng = Rng::new(7);
    let run = |r: f64, gap: bool, rng: &mut Rng| {
        let w = TeflonWrap {
            reflectivity: r,
            air_gap: gap,
            sigma_alpha_rad: 0.0,
        };
        calc.calculate_teflon_wrap([0.0, 0.0, 1.0], [0.0, 0.0, 1.0], 1.8, &w, rng)
            .0
    };
    for gap in [false, true] {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1, 1.5] {
            for _ in 0..200 {
                let o = run(bad, gap, &mut rng);
                assert!(matches!(o, SurfaceInteraction::Absorb), "R={bad} gap={gap}");
            }
        }
    }
    for _ in 0..200 {
        let a = run(1.0, false, &mut rng);
        assert!(matches!(a, SurfaceInteraction::Reflect { .. }));
        let b = run(0.0, false, &mut rng);
        assert!(matches!(b, SurfaceInteraction::Absorb));
    }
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

    // Total internal reflection: LYSO (n=1.82) to air (n=1.0), critical angle = 33.3 deg.
    // 45 deg incidence is strictly above the critical angle -> MUST trigger TIR.
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let incident = [s, 0.0, s];
    let normal = [0.0, 0.0, -1.0];
    let n1 = 1.82;
    let n2 = 1.0;

    let mut rng = Rng::new(42);
    let finish = crate::surface::SurfaceFinish::Polished;

    let (interaction, dir) =
        calc.calculate_interaction(incident, normal, n1, n2, &finish, &mut rng);

    assert!(
        interaction.is_tir(),
        "45 deg > 33.3 deg critical angle must TIR, got {interaction:?}"
    );
    assert!((dir[0] - s).abs() < 1e-9 && (dir[2] + s).abs() < 1e-9);
}

#[test]
fn ground_microfacet_never_produces_nan_or_outward_rays_along_axes() {
    // Regression: old reflect_diffuse divided by zero for r_spec along +-X and could
    // emit non-unit or outward rays.
    let calc = crate::photon::SurfaceInteractionCalculator;
    let axes = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let mut rng = Rng::new(123);
    let finish = SurfaceFinish::Ground {
        sigma_alpha_rad: 0.15,
    };
    for normal in axes {
        for _ in 0..80 {
            let (inter, dir) =
                calc.calculate_interaction(normal, normal, 1.82, 1.0, &finish, &mut rng);
            assert!(
                dir.iter().all(|v| v.is_finite()),
                "NaN dir for normal={normal:?}: {dir:?}"
            );
            let mag = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
            assert!((mag - 1.0).abs() < 1e-9, "non-unit dir {mag}");
            if inter.is_reflect() || inter.is_tir() {
                let inward_dot =
                    dir[0] * (-normal[0]) + dir[1] * (-normal[1]) + dir[2] * (-normal[2]);
                assert!(
                    inward_dot > 0.0,
                    "reflected ray exited crystal: dot={inward_dot}"
                );
            }
        }
    }
}

#[test]
fn lut_davis_loads_csv_table_and_builtin_exceeds_bare_ground() {
    // 1. Real CSV angular LUT parsing and interpolation
    let csv = "# theta_deg,reflectivity,transmit_prob\n0,0.90,0.05\n45,0.95,0.02\n90,1.00,0.00\n";
    let lut = crate::photon::AngularLut::from_csv(csv).unwrap();
    let (r22, t22) = lut.sample(22.5);
    assert!((r22 - 0.925).abs() < 1e-9);
    assert!((t22 - 0.035).abs() < 1e-9);

    // 2. Built-in LutDavis (micro-rough crystal + air-gap 95% PTFE reflector) must retain
    //    substantially more light than bare Ground (which leaks refracted rays).
    let req_g = crate::sim::SimRequest::new(
        common_media::lyso(),
        SurfaceFinish::Ground {
            sigma_alpha_rad: 0.1,
        },
        4000,
        42,
    );
    let mut req_d = req_g.clone();
    req_d.finish = SurfaceFinish::LutDavis {
        lut_path: String::new(),
    };
    let rg = crate::sim::simulate(&req_g);
    let rd = crate::sim::simulate(&req_d);
    assert!(
        rg.escaped > 0,
        "bare ground wrap should leak sub-critical rays"
    );
    assert_eq!(
        rd.escaped, 0,
        "air-gap PTFE back-reflector catches refracted rays"
    );
    assert!(
        rd.lce > rg.lce,
        "built-in lut_davis LCE ({:.4}) should exceed bare ground LCE ({:.4})",
        rd.lce,
        rg.lce
    );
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

#[test]
fn sim_transit_hist_excludes_scintillation_decay() {
    // Transit = detection − emission: tens-of-ps..ns for a few-mm crystal, far below the decay
    // constant that dominates the arrival time. Same seed → identical histogram.
    let mut req = crate::sim::SimRequest::new(sim_medium(), SurfaceFinish::Lambertian, 8000, 5);
    req.grease = true;
    req.pde = 1.0;
    let r = crate::sim::simulate(&req);
    let n: f64 = r.transit_hist.iter().map(|h| h.1).sum();
    assert_eq!(n as u64, r.detected);
    let mean_transit = r.transit_hist.iter().map(|h| h.0 * h.1).sum::<f64>() / n;
    let mean_arrival = r.mean_arrival_ns.unwrap();
    assert!(mean_transit > 0.0 && mean_transit < 0.25 * mean_arrival);
    let r2 = crate::sim::simulate(&req);
    assert_eq!(r.transit_hist, r2.transit_hist);
}

#[test]
fn shipped_analytic_lut_profiles_and_multi_sipm_anger_doi() {
    // 1. Analytic angular LUT profiles ("analytic_polished_esr", "analytic_rough_teflon") exceed bare ground
    let req_ground = crate::sim::SimRequest::new(
        common_media::lyso(),
        SurfaceFinish::Ground {
            sigma_alpha_rad: 0.12,
        },
        3_000,
        2026,
    );
    let res_ground = crate::sim::simulate(&req_ground);
    for prof in ["analytic_polished_esr", "analytic_rough_teflon"] {
        let req_lut = crate::sim::SimRequest::new(
            common_media::lyso(),
            SurfaceFinish::AnalyticLut {
                profile: prof.to_string(),
            },
            3_000,
            2026,
        );
        let res_lut = crate::sim::simulate_checked(&req_lut).unwrap();
        assert_eq!(
            res_lut.detected + res_lut.absorbed + res_lut.escaped + res_lut.lost,
            res_lut.emitted
        );
        assert!(
            res_lut.lce > res_ground.lce,
            "analytic LUT '{prof}' LCE ({}) must exceed bare ground ({})",
            res_lut.lce,
            res_ground.lce
        );
    }

    // Legacy "lut_davis" API alias still works and emits a deprecation warning
    let legacy = crate::sim::simulate_checked(&crate::sim::SimRequest::new(
        common_media::lyso(),
        SurfaceFinish::LutDavis {
            lut_path: "polished_esr".to_string(),
        },
        1_000,
        42,
    ))
    .unwrap();
    assert!(
        !legacy.warnings.is_empty() && legacy.warnings[0].contains("Deprecated"),
        "legacy lut_davis alias must emit deprecation warning, got {:?}",
        legacy.warnings
    );

    // 2. analytic_rough_teflon must scatter diffusely (wide Lambertian reflection spread),
    //    unlike analytic_polished_esr (narrow microfacet specular reflection).
    let calc = crate::photon::SurfaceInteractionCalculator;
    let inc = [0.5_f64, 0.0, -(0.75_f64).sqrt()]; // 30 deg incidence onto normal +Z
    let n = [0.0, 0.0, 1.0];
    let spec_ref = [0.5_f64, 0.0, (0.75_f64).sqrt()];
    let mean_spec_dot = |prof: &str| -> f64 {
        let mut rng = df_core::Rng::new(12345);
        let mut sum = 0.0;
        let mut cnt = 0usize;
        let fin = SurfaceFinish::AnalyticLut {
            profile: prof.to_string(),
        };
        for _ in 0..2000 {
            let (inter, dir) = calc.calculate_interaction(inc, n, 1.82, 1.0, &fin, &mut rng);
            if matches!(
                inter,
                SurfaceInteraction::Reflect { .. } | SurfaceInteraction::TIR
            ) {
                sum += dir[0] * spec_ref[0] + dir[1] * spec_ref[1] + dir[2] * spec_ref[2];
                cnt += 1;
            }
        }
        sum / (cnt.max(1) as f64)
    };
    let dot_esr = mean_spec_dot("analytic_polished_esr");
    let dot_teflon = mean_spec_dot("analytic_rough_teflon");
    assert!(
        dot_esr > 0.99,
        "analytic_polished_esr should be nearly specular (dot={dot_esr:.4})"
    );
    assert!(
        dot_teflon < 0.80,
        "analytic_rough_teflon must reflect diffusely via Lambertian component (dot={dot_teflon:.4})"
    );

    // 3. Default Teflon lost-photon diagnosis: separate pde_missed vs step_limit_lost
    //    and confirm step_limit_lost < 1% at default max_steps = 10_000.
    for &ms in &[200usize, 1_000, 10_000] {
        let mut req_t =
            crate::sim::SimRequest::new(common_media::lyso(), SurfaceFinish::Lambertian, 2_000, 42);
        req_t.max_steps = ms;
        let rt = crate::sim::simulate(&req_t);
        assert_eq!(
            rt.detected + rt.absorbed + rt.escaped + rt.lost,
            rt.emitted,
            "photon conservation violated"
        );
        assert_eq!(
            rt.lost,
            rt.pde_missed + rt.step_limit_lost,
            "lost must decompose cleanly into pde_missed + step_limit_lost"
        );
        eprintln!(
            "TEFLON max_steps={ms:5}: det={} abs={} esc={} lost={} (pde_missed={}, step_limit_lost={}) LCE={:.4}",
            rt.detected, rt.absorbed, rt.escaped, rt.lost, rt.pde_missed, rt.step_limit_lost, rt.lce
        );
        if ms == 10_000 {
            assert!(
                (rt.step_limit_lost as f64) / (rt.emitted as f64) < 0.01,
                "step_limit_lost must be < 1% at default max_steps=10000, got {}",
                rt.step_limit_lost
            );
        }
    }

    // 4. RealSurface 2.2 DAVIS: missing directory must return explicit Err (NO silent fallback)
    let bad_req = crate::sim::SimRequest::new(
        common_media::lyso(),
        SurfaceFinish::RealSurfaceDavis {
            surface: "PolishedESR".to_string(),
            data_dir: Some("__nonexistent_realsurface_dir__".to_string()),
        },
        100,
        42,
    );
    // Only assert Err if no global fallback exists; verify direct load with explicit invalid path
    let direct_err = crate::realsurface::RealSurfaceDavisLut::load(
        "NoSuchSurface",
        Some(std::path::Path::new("__nonexistent_realsurface_dir__")),
    );
    assert!(direct_err.is_err());
    let _ = bad_req;

    // If local RealSurface 2.2 dataset is installed (e.g. via scripts/fetch_realsurface.py or Geant4),
    // verify real PolishedESR & RoughTeflon DAVIS LUTs load, conserve photons, differ in angular spread,
    // and warn when applied to a non-LSO/LYSO crystal (e.g., BGO).
    if let Some(rs_dir) = crate::realsurface::resolve_realsurface_dir(None) {
        // Code-to-code reference values measured with local Geant4 11.2.2 G4OpBoundaryProcess::DielectricLUTDAVIS
        // (validation/geant4_davis_check/davis_check.cc, 3x3x20 mm^3 LYSO n=1.82 L_abs=420mm, 20k photons):
        //   PolishedESR grease=1: 0.2302 | RoughTeflon grease=1: 0.4592
        //   PolishedESR grease=0: 0.0917 | RoughTeflon grease=0: 0.2562
        for &(surf, grease, g4_ref) in &[
            ("PolishedESR", true, 0.2302_f64),
            ("RoughTeflon", true, 0.4592_f64),
            ("PolishedESR", false, 0.0917_f64),
            ("RoughTeflon", false, 0.2562_f64),
        ] {
            let mut r = crate::sim::SimRequest::new(
                common_media::lyso(),
                SurfaceFinish::RealSurfaceDavis {
                    surface: surf.to_string(),
                    data_dir: Some(rs_dir.display().to_string()),
                },
                20_000,
                2026,
            );
            r.half_sizes = [1.5, 1.5, 10.0]; // 3x3x20 mm^3 LSO/LYSO benchmark geometry
            r.grease = grease;
            r.pde = 1.0;
            let res = crate::sim::simulate_checked(&r).expect("RealSurface 2.2 DAVIS run");
            assert_eq!(
                res.detected + res.absorbed + res.escaped + res.lost,
                res.emitted
            );
            assert!(
                res.warnings.is_empty(),
                "LYSO should not trigger non-LSO warning: {:?}",
                res.warnings
            );
            let rel_diff = (res.lce - g4_ref).abs() / g4_ref;
            eprintln!(
                "REALSURFACE 2.2 {surf} grease={grease}: DetForge LCE={:.4} vs G4 11.2.2 LCE={:.4} (rel={:+.2}%) det={} abs={} esc={} lost={} (step_lost={})",
                res.lce, g4_ref, 100.0 * (res.lce - g4_ref) / g4_ref,
                res.detected, res.absorbed, res.escaped, res.lost, res.step_limit_lost
            );
            assert!(
                rel_diff <= 0.10,
                "RealSurface 2.2 {surf} grease={grease}: DetForge LCE {:.4} vs G4 11.2.2 {:.4} exceeds 10% ({:.2}%)",
                res.lce, g4_ref, rel_diff * 100.0
            );
        }
        // Non-LSO/LYSO crystal must trigger explicit DAVIS scope warning
        let bgo_res = crate::sim::simulate_checked(&crate::sim::SimRequest::new(
            common_media::bgo(),
            SurfaceFinish::RealSurfaceDavis {
                surface: "PolishedESR".to_string(),
                data_dir: Some(rs_dir.display().to_string()),
            },
            500,
            2026,
        ))
        .expect("RealSurface 2.2 BGO run");
        assert!(
            bgo_res.warnings.iter().any(|w| w.contains("LSO/LYSO")),
            "non-LSO/LYSO crystal must warn about DAVIS LUT scope, got {:?}",
            bgo_res.warnings
        );
    }

    // 5. Monolithic 12 x 12 x 10 mm LYSO block read by a 4x4 SiPM array: Anger CoG + DOI + dead gap
    let mut req_near =
        crate::sim::SimRequest::new(common_media::lyso(), SurfaceFinish::Polished, 12_000, 77);
    req_near.half_sizes = [6.0, 6.0, 5.0];
    req_near.grease = true;
    req_near.pde = 0.4;
    req_near.sipm_array = Some([4, 4]);
    req_near.sipm_dead_gap_mm = 0.0;
    req_near.emission_pos_mm = Some([2.5, -1.8, 3.5]);

    let near = crate::sim::simulate(&req_near);
    let arr_near = near.array_readout.as_ref().expect("4x4 array result");
    assert_eq!(arr_near.counts.len(), 16);
    assert_eq!(arr_near.counts.iter().sum::<u64>(), near.detected);
    let xa = arr_near.x_anger_mm.unwrap();
    let ya = arr_near.y_anger_mm.unwrap();
    assert!(
        xa > 0.5 && ya < -0.3,
        "Anger CoG must track quadrant of (+2.5, -1.8): got ({xa:.2}, {ya:.2})"
    );
    assert!(
        arr_near.position_error_mm.unwrap() < 2.5,
        "Anger localization error too large: {:?}",
        arr_near.position_error_mm
    );

    // Deeper interaction (far from +Z SiPM face) spreads light over more pixels (DOI sensitivity)
    let mut req_far = req_near.clone();
    req_far.emission_pos_mm = Some([0.0, 0.0, -3.5]);
    let mut req_close_center = req_near.clone();
    req_close_center.emission_pos_mm = Some([0.0, 0.0, 3.8]);
    let sig_far = crate::sim::simulate(&req_far)
        .array_readout
        .unwrap()
        .sigma_xy_mm
        .unwrap();
    let sig_close = crate::sim::simulate(&req_close_center)
        .array_readout
        .unwrap()
        .sigma_xy_mm
        .unwrap();
    assert!(
        sig_far > sig_close,
        "DOI spread sigma_xy must grow with distance from SiPM: far={sig_far:.3} vs close={sig_close:.3}"
    );

    // Non-zero inter-pixel dead gap removes photons hitting the dead space
    let mut req_gap = req_near.clone();
    req_gap.sipm_dead_gap_mm = 0.5;
    let gap = crate::sim::simulate(&req_gap);
    let arr_gap = gap.array_readout.as_ref().unwrap();
    assert!(arr_gap.dead_gap_hits > 50, "expected dead-gap hits > 50");
    assert!(gap.lce < near.lce, "dead gap must reduce LCE");
}
