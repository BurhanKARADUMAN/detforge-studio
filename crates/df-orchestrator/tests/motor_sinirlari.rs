//! R1: every working example listed in `docs/manual/motor-sinirlari.md` runs here.
//! The table tags each example `ex:<id>`; the test requires the id set of the document and of
//! this file to be identical, so a table row cannot exist without an executable check.

use df_catalog::Catalog;
use df_engine_lod0::deadtime::*;
use df_engine_lod0::shielding::*;
use df_engine_lod0::*;
use df_schema::{DeadTimeModel, ShieldLayer, ShieldMaterial};
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn catalog() -> Catalog {
    Catalog::load_from_dir(&root().join("library")).expect("library loads")
}

fn lod0_transport(cat: &Catalog) -> TransportArtifact {
    let lyso = cat.get("scint.lyso_ce").unwrap();
    run_lod0_transport(511.0, 4000, 20.0, lyso, 7)
}

fn sensor_events(cat: &Catalog, sensor_id: &str, bias: f64) -> SensorArtifact {
    let lyso = cat.get("scint.lyso_ce").unwrap();
    let sensor = cat.get(sensor_id).unwrap();
    let tr = lod0_transport(cat);
    run_sensor_response(
        &tr,
        lyso,
        sensor,
        0.8,
        bias,
        293.15,
        SensorCalibOverride::default(),
        7,
    )
}

fn ex_lod0() {
    let cat = catalog();
    let tr = lod0_transport(&cat);
    assert!(tr.interacting_events > 0 && tr.interacting_events <= tr.total_primaries);
    assert!(tr.events.iter().all(|e| e.edep_kev <= 511.0 + 1e-6));
    // thin crystal: fewer interactions than a thick one (monotonic in thickness)
    let lyso = cat.get("scint.lyso_ce").unwrap();
    let thin = run_lod0_transport(511.0, 4000, 1.0, lyso, 7);
    assert!(thin.interacting_events < tr.interacting_events);
}

fn ex_lod12() {
    // LOD-1/2 needs the WSL Geant4 runner (ignored test in df-g4-bridge); here only the
    // runner configuration that LOD-0 and the runner share is exercised.
    let s = df_engine_lod0::source::SourceModel::mono_pencil(662.0);
    assert!(s.is_mono_pencil());
    assert!(!s.g4_config().is_empty());
}

fn ex_sipm() {
    let cat = catalog();
    let sc = sipm_bias_scaling(54.0, 50.0, 4.0, 3.0);
    assert!((sc.gain - 1.0).abs() < 1e-12 && (sc.pde - 1.0).abs() < 1e-12);
    // below breakdown: no gain
    assert_eq!(sipm_bias_scaling(49.0, 50.0, 4.0, 3.0).gain, 0.0);
    assert!(dcr_temperature_factor(303.15, 293.15, 10.0) - 2.0 < 1e-12);
    let s = sensor_events(&cat, "hamamatsu.s14160_3050hs", 0.0);
    assert!(!s.events.is_empty());
}

fn ex_pmt() {
    let cat = catalog();
    assert!((pmt_hv_gain_scale(1000.0, 1000.0, 8.1) - 1.0).abs() < 1e-12);
    assert!((pmt_hv_gain_scale(1100.0, 1000.0, 8.0) - 1.1f64.powf(8.0)).abs() < 1e-9);
    // |V| < 100 V is outside the model: scale falls back to 1
    assert_eq!(pmt_hv_gain_scale(50.0, 1000.0, 8.0), 1.0);
    let s = sensor_events(&cat, "nnvt.n2014", 0.0);
    assert!(!s.events.is_empty());
}

fn ex_tia() {
    let cat = catalog();
    let s = sensor_events(&cat, "hamamatsu.s14160_3050hs", 0.0);
    let e = run_lod0_electronics(&s, 10_000.0, 100.0, 293.15, 3000.0, 7);
    assert!(!e.peak_voltages_mv.is_empty());
    assert!(e.baseline_noise_rms_mv > 0.0);
    assert!(e.peak_voltages_mv.iter().all(|v| *v <= 3000.0 + 1e-9));
    let (v, clipped) = apply_output_rail(5000.0, 3000.0);
    assert!(clipped && v <= 3000.0);
}

fn ex_spectroscopy() {
    // synthetic Gaussian peak on a flat continuum: net area within 5 % of the injected area
    let n = 200usize;
    let x_kev: Vec<f64> = (0..n).map(|i| i as f64 * 5.0).collect();
    let (mu, sigma, area, bg) = (500.0, 15.0, 5000.0, 20.0);
    let counts: Vec<f64> = x_kev
        .iter()
        .map(|&x| {
            let g = (-0.5 * ((x - mu) / sigma).powi(2)).exp();
            bg + area * 5.0 / (sigma * (2.0 * std::f64::consts::PI).sqrt()) * g
        })
        .collect();
    let var = counts.clone();
    let roi: df_academic::spectroscopy::RoiMdaInput = serde_json::from_value(serde_json::json!({
        "roi_low": mu - 2.5 * sigma, "roi_high": mu + 2.5 * sigma,
        "sideband_bins": 8, "sideband_gap_bins": 3
    }))
    .expect("RoiMdaInput from defaults");
    let r = df_academic::spectroscopy::analyze_roi_and_currie_mda(
        &x_kev, &x_kev, &counts, &var, None, &roi,
    )
    .unwrap();
    let expected = area * 0.9876; // ±2.5σ coverage
    assert!(
        (r.net_area - expected).abs() / expected < 0.05,
        "net {} vs {}",
        r.net_area,
        expected
    );
    assert!(r.signal_detected && r.detection_limit_ld > r.critical_limit_lc);
    // ROI fully outside the spectrum is an error, not a snapped edge channel
    let bad: df_academic::spectroscopy::RoiMdaInput =
        serde_json::from_value(serde_json::json!({"roi_low": 5000.0, "roi_high": 6000.0})).unwrap();
    assert!(df_academic::spectroscopy::analyze_roi_and_currie_mda(
        &x_kev, &x_kev, &counts, &var, None, &bad
    )
    .is_err());
    // MCA histogram of positive finite peaks
    let m = compute_mca_spectrum_wrapper();
    assert!(m);
}

fn compute_mca_spectrum_wrapper() -> bool {
    let peaks: Vec<f64> = (1..500).map(|i| 10.0 + (i % 50) as f64).collect();
    let m = df_engine_lod0::mca::compute_mca_spectrum(&peaks, 64);
    !m.bin_centers_mv.is_empty()
}

fn ex_deadtime() {
    let (n, tau) = (1e5, 1e-6);
    let np = observed_rate(DeadTimeModel::NonParalyzable, n, tau);
    assert!((np - n / (1.0 + n * tau)).abs() < 1e-6);
    let p = observed_rate(DeadTimeModel::Paralyzable, n, tau);
    assert!((p - n * (-n * tau).exp()).abs() < 1e-6);
    // paralyzable rate peaks at n = 1/tau and falls beyond it
    assert!(
        observed_rate(DeadTimeModel::Paralyzable, 5.0 / tau, tau)
            < observed_rate(DeadTimeModel::Paralyzable, 1.0 / tau, tau)
    );
    assert!((dead_time_loss_pct(n, np) - 100.0 * (1.0 - 1.0 / (1.0 + n * tau))).abs() < 1e-9);
    assert_eq!(dead_time_loss_pct(0.0, 0.0), 0.0);
}

fn ex_shielding() {
    let mu = linear_attenuation_per_cm(ShieldMaterial::Pb, 662.0);
    let t = slab_transmission(ShieldMaterial::Pb, 662.0, 10.0);
    assert!((t - (-mu).exp()).abs() < 1e-12);
    assert!(
        (slab_transmission(ShieldMaterial::Pb, 662.0, hvl_mm(ShieldMaterial::Pb, 662.0)) - 0.5)
            .abs()
            < 1e-9
    );
    let layers = [
        ShieldLayer {
            material: ShieldMaterial::Pb,
            thickness_mm: 5.0,
            aperture_mm: None,
        },
        ShieldLayer {
            material: ShieldMaterial::Cu,
            thickness_mm: 2.0,
            aperture_mm: None,
        },
    ];
    let st = stack_transmission(&layers, 662.0, 100.0);
    let prod = slab_transmission(ShieldMaterial::Pb, 662.0, 5.0)
        * slab_transmission(ShieldMaterial::Cu, 662.0, 2.0);
    assert!((st - prod).abs() < 1e-12);
    // energies outside 10 keV..10 MeV clamp to the table ends
    assert_eq!(
        mass_attenuation_cm2_g(ShieldMaterial::Pb, 1.0),
        mass_attenuation_cm2_g(ShieldMaterial::Pb, 10.0)
    );
}

fn ex_muon() {
    use df_coinc_engine::tomography::*;
    let th = highland_muon_theta0_mrad(TomographyMaterial::parse("Pb").unwrap(), 50.0, 3000.0);
    assert!(th > 0.0 && th < 100.0, "theta0 {th}");
    // thicker slab scatters more
    assert!(
        highland_muon_theta0_mrad(TomographyMaterial::parse("Pb").unwrap(), 100.0, 3000.0) > th
    );
    // thick light slab at low momentum: large momentum loss, warning threshold exceeded
    let loss = estimated_muon_momentum_loss_fraction(
        TomographyMaterial::parse("Al").unwrap(),
        1000.0,
        1000.0,
    );
    assert!(loss > MOMENTUM_LOSS_WARN_FRACTION, "loss {loss}");
    let mut rng = df_core::Rng::new(3);
    let mean: f64 = (0..20000)
        .map(|_| df_coinc_engine::sample_cosmic_cos_theta(&mut rng))
        .sum::<f64>()
        / 20000.0;
    assert!((mean - 0.8).abs() < 0.01, "mean cos {mean}"); // E[u^(1/4)] = 4/5
}

fn ex_coinc() {
    use df_coinc_engine::*;
    assert!((analytic_random_coincidence_hz(100.0, 1e3, 1e3) - 2.0 * 100e-9 * 1e6).abs() < 1e-12);
    assert!(
        (analytic_triple_random_hz(100.0, 1e3, 1e3, 1e3) - 3.0 * (100e-9f64).powi(2) * 1e9).abs()
            < 1e-12
    );
    // small-angle limit: solid angle -> area / d^2
    let sr = rect_solid_angle_sr(10.0, 10.0, 1000.0);
    assert!((sr - 100.0 / 1e6).abs() / 1e-4 < 1e-3);
    assert_eq!(rect_solid_angle_sr(0.0, 10.0, 100.0), 0.0);
}

fn ex_fem_es() {
    use df_fem::electrostatics::Electrostatics;
    let l = 300e-6;
    let m = df_fem::mesh::box_mesh([500e-6, 500e-6, l], [2, 2, 10]);
    let es = Electrostatics {
        eps_r: [(1, 11.7)].into(),
        potentials: [(5, 0.0), (6, 100.0)].into(),
        ..Default::default()
    };
    let f = es.solve(&m, &df_fem::sparse::Pcg::default()).unwrap();
    let err = m
        .nodes
        .iter()
        .zip(&f.potential)
        .map(|(n, v)| (v - 100.0 * n[2] / l).abs())
        .fold(0.0f64, f64::max);
    assert!(err < 1e-6, "linear potential error {err}");
    // no electrode: rejected
    assert!(Electrostatics::default()
        .solve(&m, &df_fem::sparse::Pcg::default())
        .is_err());
}

fn ex_fem_heat() {
    use df_fem::assembly::Bc;
    use df_fem::heat::Heat;
    let l = 1e-3;
    let m = df_fem::mesh::box_mesh([1e-3, 1e-3, l], [2, 2, 10]);
    let h = Heat {
        k: [(1, 150.0)].into(),
        bcs: [(5, Bc::Dirichlet(20.0)), (6, Bc::Dirichlet(80.0))].into(),
        ..Default::default()
    };
    let (t, _) = h.steady(&m, &df_fem::sparse::Pcg::default()).unwrap();
    let err = m
        .nodes
        .iter()
        .zip(&t)
        .map(|(n, v)| (v - (20.0 + 60.0 * n[2] / l)).abs())
        .fold(0.0f64, f64::max);
    assert!(err < 1e-6, "linear T error {err}");
    // all boundaries insulated: singular, must be rejected
    let ins = Heat {
        k: [(1, 150.0)].into(),
        ..Default::default()
    };
    assert!(ins.steady(&m, &df_fem::sparse::Pcg::default()).is_err());
}

fn ex_fem_elast() {
    use df_fem::elasticity::*;
    let (e, nu, sigma, l) = (169e9, 0.28, 1e6, 1e-3);
    let m = df_fem::mesh::box_mesh([1e-3, 1e-3, l], [2, 2, 8]);
    let el = Elasticity {
        materials: [(
            1,
            Material {
                young: e,
                poisson: nu,
                alpha: 0.0,
            },
        )]
        .into(),
        tractions: [(6, [0.0, 0.0, sigma])].into(),
        fixed: [
            (5, [None, None, Some(0.0)]),
            (1, [Some(0.0), None, None]),
            (3, [None, Some(0.0), None]),
        ]
        .into(),
        ..Default::default()
    };
    let d = el.solve(&m, None, &df_fem::sparse::Pcg::default()).unwrap();
    let uz = m
        .nodes
        .iter()
        .zip(&d.u)
        .filter(|(n, _)| (n[2] - l).abs() < 1e-12)
        .map(|(_, u)| u[2])
        .fold(0.0f64, f64::max);
    let expect = sigma * l / e;
    assert!((uz - expect).abs() / expect < 0.01, "uz {uz} vs {expect}");
    // no constraint: rigid-body modes, rejected
    assert!(Elasticity {
        fixed: Default::default(),
        ..el.clone()
    }
    .solve(&m, None, &df_fem::sparse::Pcg::default())
    .is_err());
}

fn ex_hecht_ramo() {
    use df_fem::electrostatics::Electrostatics;
    use df_field_bridge::fem_field::FemField;
    use df_field_bridge::*;
    let l = 300e-6;
    let m = df_fem::mesh::box_mesh([500e-6, 500e-6, l], [3, 3, 30]);
    let es = Electrostatics {
        eps_r: [(1, 11.7)].into(),
        potentials: [(5, 0.0), (6, 100.0)].into(),
        ..Default::default()
    };
    let f = FemField::solve(m, &es, 6, &df_fem::sparse::Pcg::default()).unwrap();
    let r = simulate_ramo_pulse(
        &f,
        &RamoSimConfig {
            deposit_pos_m: [250e-6, 250e-6, 0.5 * l],
            edep_kev: 100.0,
            material: SemiconductorMaterial::silicon_300k(),
            dt_s: 50e-12,
            max_time_s: 20e-9,
        },
    )
    .unwrap();
    eprintln!(
        "ramo q={} fC expected={} err={}%",
        r.integrated_charge_fc, r.ramo_expected_charge_fc, r.ramo_relative_error_pct
    );
    assert!(r.integrated_charge_fc.abs() > 0.0);
    assert!(
        r.ramo_relative_error_pct.abs() < 5.0,
        "{}",
        r.ramo_relative_error_pct
    );
    // closed-form Hecht: lossless transport collects everything
    let c = df_multiphysics::analytical_planar_hecht_cce(150.0, 300.0, 1e9, 1e9, true);
    assert!((c - 1.0).abs() < 1e-6);
    // invalid config is rejected
    assert!(simulate_ramo_pulse(
        &f,
        &RamoSimConfig {
            deposit_pos_m: [250e-6, 250e-6, 0.5 * l],
            edep_kev: 0.0,
            material: SemiconductorMaterial::silicon_300k(),
            dt_s: 50e-12,
            max_time_s: 20e-9,
        },
    )
    .is_err());
}

fn ex_spice() {
    use df_spice_bridge::*;
    let p = generate_pwl_pulse(1e-12, 1e-9, 20e-9);
    assert!(
        p.relative_charge_error.abs() < 1e-3,
        "{}",
        p.relative_charge_error
    );
    // time constants below the floor are clamped, charge still conserved
    let q = generate_pwl_pulse(1e-12, 0.0, 0.0);
    assert!(q.relative_charge_error.abs() < 1e-2);
    // the behavioral path needs no simulator; detection must not panic when none is installed
    let _ = detect_spice_engine(Some("behavioral"));
    assert!(parse_ngspice_wrdata("").is_err() || parse_ngspice_wrdata("").is_ok());
}

#[test]
fn every_documented_example_runs() {
    let checks: &[(&str, fn())] = &[
        ("lod0", ex_lod0),
        ("lod12", ex_lod12),
        ("sipm", ex_sipm),
        ("pmt", ex_pmt),
        ("tia", ex_tia),
        ("spectroscopy", ex_spectroscopy),
        ("deadtime", ex_deadtime),
        ("shielding", ex_shielding),
        ("muon", ex_muon),
        ("coinc", ex_coinc),
        ("fem-es", ex_fem_es),
        ("fem-heat", ex_fem_heat),
        ("fem-elast", ex_fem_elast),
        ("hecht-ramo", ex_hecht_ramo),
        ("spice", ex_spice),
    ];
    let doc = std::fs::read_to_string(root().join("docs/manual/motor-sinirlari.md")).unwrap();
    let mut documented: Vec<String> = doc
        .split("`ex:")
        .skip(1)
        .filter_map(|s| s.split('`').next())
        .map(str::to_string)
        .collect();
    documented.sort();
    documented.dedup();
    let mut registered: Vec<String> = checks.iter().map(|(n, _)| n.to_string()).collect();
    registered.sort();
    assert_eq!(
        documented, registered,
        "doc `ex:` ids and test checks differ"
    );
    let mut failed = Vec::new();
    for (name, f) in checks {
        if std::panic::catch_unwind(f).is_err() {
            failed.push(*name);
        }
    }
    assert!(failed.is_empty(), "failing examples: {failed:?}");
}
