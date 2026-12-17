use df_core::Rng;

use crate::field;
use crate::kinematics;
use crate::moderation;
use crate::nuclear;
use crate::psd;
use crate::simulation;

fn approx_eq(a: f64, b: f64) {
    assert!(
        (a - b).abs() <= 1e-9 * (a.abs() + b.abs()).max(1e-12),
        "expected {b}, got {a}"
    );
}

#[test]
fn rng_sequence_is_deterministic_for_same_seed() {
    let mut a = Rng::new(7);
    let mut b = Rng::new(7);
    for _ in 0..4 {
        approx_eq(a.next_u64() as f64, b.next_u64() as f64);
    }
    let mut c = Rng::new(8);
    let mut d = Rng::new(8);
    approx_eq(c.next_u64() as f64, d.next_u64() as f64);
}

#[test]
fn rng_first_values_differ_for_different_seeds() {
    let mut x = Rng::new(7);
    let mut y = Rng::new(8);
    assert_ne!(x.next_u64(), y.next_u64());
}

#[test]
fn sample_cos_theta_is_uniform_in_minus_one_to_one() {
    let mut rng = Rng::new(11);
    let v = simulation::sample_cos_theta(200, &mut rng);
    assert_eq!(v.len(), 200);
    for c in &v {
        assert!((*c >= -1.0) && (*c <= 1.0));
    }
}

#[test]
fn elastic_scattering_energies_follow_equal_mass_relation() {
    let (e_n, e_p) = kinematics::elastic_scattering_energies(5.0, 1.0);
    approx_eq(e_n, 5.0);
    approx_eq(e_p, 0.0);
    let (e_n, e_p) = kinematics::elastic_scattering_energies(5.0, -1.0);
    approx_eq(e_n, 0.0);
    approx_eq(e_p, 5.0);
    let (e_n, e_p) = kinematics::elastic_scattering_energies(5.0, 0.0);
    approx_eq(e_n, 2.5);
    approx_eq(e_p, 2.5);
    for c in [-1.0, -0.5, 0.0, 0.3, 0.9] {
        let (e_n, e_p) = kinematics::elastic_scattering_energies(5.0, c);
        approx_eq(e_n + e_p, 5.0);
        approx_eq(e_n, 5.0 * (1.0 + c) / 2.0);
        approx_eq(e_p, 5.0 * (1.0 - c) / 2.0);
        let c2 = kinematics::elastic_scattering_cosine(5.0, e_n);
        approx_eq(c2, c);
    }
}

#[test]
fn backscattered_proton_energy_spectrum() {
    // Proton energy E_p = E * (1 - cos_theta) / 2; backscatter means cos_theta < 0.
    approx_eq(kinematics::backscattered_proton_energy(5.0, -1.0), 5.0);
    approx_eq(kinematics::backscattered_proton_energy(5.0, 0.0), 2.5);
    approx_eq(kinematics::target_energy(5.0, -0.5), 3.75);
    assert!(kinematics::is_backscatter(-0.5));
    assert!(!kinematics::is_backscatter(0.5));
    for c in [-1.0, -0.5, -0.1, 0.0] {
        approx_eq(
            kinematics::backscattered_proton_energy(5.0, c),
            5.0 * (1.0 - c) / 2.0,
        );
    }
}

#[test]
fn moderator_sigma_tr_and_totals() {
    for m in moderation::MODERATORS {
        approx_eq(m.sigma_tr(), m.sigma_s + m.sigma_a);
    }
    let total_tr = moderation::total_sigma_tr(moderation::MODERATORS);
    let sum_tr: f64 = moderation::MODERATORS.iter().map(|m| m.sigma_tr()).sum();
    approx_eq(total_tr, sum_tr);
    let sum_th: f64 = moderation::MODERATORS.iter().map(|m| m.thickness_cm).sum();
    approx_eq(moderation::total_thickness(moderation::MODERATORS), sum_th);
    let (fast, thermal) = moderation::two_group_sigma_tr(moderation::MODERATORS);
    approx_eq(fast + thermal, total_tr);
}

#[test]
fn diffusion_length_is_one_over_sqrt3_sigma_tr() {
    let sigma_tr = moderation::total_sigma_tr(moderation::MODERATORS);
    approx_eq(
        moderation::diffusion_length(sigma_tr),
        1.0 / (3.0_f64.sqrt() * sigma_tr),
    );
}

#[test]
fn thermal_flux_at_decays_with_depth() {
    let sigma_tr = moderation::total_sigma_tr(moderation::MODERATORS);
    approx_eq(moderation::thermal_flux_at(0.0, sigma_tr), 1.0);
    for d in [1.0, 5.0, 20.0] {
        let f = moderation::thermal_flux_at(d, sigma_tr);
        assert!(f < 1.0 && f > 0.0, "flux at {d} cm should decay: {f}");
        approx_eq(f, (-(d / moderation::diffusion_length(sigma_tr))).exp());
    }
}

#[test]
fn fermi_age_is_linear_in_path_length() {
    let w1 = moderation::fermi_age(1.0, 12.0, 3.0);
    let w2 = moderation::fermi_age(1.0, 12.0, 6.0);
    approx_eq(w2, 2.0 * w1);
    let ratio: f64 = 1.0 / 12.0;
    let expected = (3.0 * std::f64::consts::PI / 4.0) * ratio.powf(2.0 / 3.0) * 3.0;
    approx_eq(w1, expected);
}

#[test]
fn fermi_age_for_moderators_uses_total_thickness() {
    approx_eq(
        moderation::fermi_age_for_moderators(moderation::MODERATORS),
        moderation::fermi_age(
            1.0,
            12.0,
            moderation::total_thickness(moderation::MODERATORS),
        ),
    );
}

#[test]
fn capture_reactions_are_registered() {
    for iso in ["3he", "6li", "10b", "clyc", "ej309"] {
        assert!(nuclear::capture_reaction(iso).is_some(), "missing {iso}");
    }
    assert!(nuclear::capture_reaction("nope").is_none());
    let r = nuclear::capture_reaction("6li").unwrap();
    approx_eq(r.sigma_barns, 940.0);
    assert!(r.q_mev > 0.0);
    let sigma_cm2 = nuclear::capture_sigma_cm2("6li").unwrap();
    approx_eq(sigma_cm2, 940.0e-24);
    assert!(nuclear::capture_sigma_cm2("nope").is_none());
}

#[test]
fn capture_probability_follows_poisson_identity() {
    let iso = "6li";
    let n = 1e20;
    let path = 10.0;
    let p = nuclear::capture_probability(iso, n, path).unwrap();
    let sigma_cm2 = nuclear::capture_sigma_cm2(iso).unwrap();
    let lam = n * sigma_cm2 * path;
    approx_eq(p, 1.0 - (-lam).exp());
    assert!(p.is_finite() && (0.0..=1.0).contains(&p));
    assert_eq!(nuclear::capture_probability("nope", n, path), None);
    approx_eq(nuclear::capture_probability(iso, n, 0.0).unwrap(), 0.0);
}

#[test]
fn simulation_is_deterministic_for_same_seed() {
    let mut r1 = Rng::new(5);
    let v1 = simulation::simulate_scattering_energies(10.0, 8, &mut r1);
    let mut r2 = Rng::new(5);
    let v2 = simulation::simulate_scattering_energies(10.0, 8, &mut r2);
    assert_eq!(v1, v2);

    let mut r3 = Rng::new(5);
    let w1 = simulation::simulate_backscattered_proton_energies(10.0, 8, &mut r3);
    let mut r4 = Rng::new(5);
    let w2 = simulation::simulate_backscattered_proton_energies(10.0, 8, &mut r4);
    assert_eq!(w1, w2);
}

#[test]
fn scattering_energies_decay_monotonically() {
    let mut rng = Rng::new(3);
    let v = simulation::simulate_scattering_energies(10.0, 50, &mut rng);
    assert_eq!(v.len(), 50);
    for i in 1..v.len() {
        assert!(
            v[i] <= v[i - 1] && v[i] > 0.0,
            "energy should decay: {} -> {}",
            v[i - 1],
            v[i]
        );
    }
}

#[test]
fn backscattered_proton_energies_match_kinematics() {
    for seed in [1u64, 2, 3] {
        // Recompute the expected backscattered proton energies from the same
        // deterministic sampling (isotropic cosines, equal-mass kinematics).
        let mut rng = Rng::new(seed);
        let mut e = 10.0;
        let mut expected = Vec::new();
        for _ in 0..100 {
            let c = 2.0 * rng.next_f64() - 1.0;
            if c < 0.0 {
                expected.push(e * (1.0 - c) / 2.0);
            }
            e = e * (1.0 + c) / 2.0;
        }
        let mut rng2 = Rng::new(seed);
        let v = simulation::simulate_backscattered_proton_energies(10.0, 100, &mut rng2);
        assert_eq!(v, expected);
        assert!(!v.is_empty());
    }
}

#[test]
fn ej309_tail_ratio_exceeds_clyc() {
    let e = field::source_metrics(field::FieldSource::Neutron);
    let c = field::source_metrics(field::FieldSource::Gamma);
    assert!(
        e.tail_ratio() > c.tail_ratio(),
        "EJ-309 tail ratio {} should exceed CLYC {}",
        e.tail_ratio(),
        c.tail_ratio()
    );
    for r in [e.tail_ratio(), c.tail_ratio()] {
        assert!((0.0..=1.0).contains(&r));
    }
}

#[test]
fn fom_equals_tail_ratio() {
    for src in [field::FieldSource::Neutron, field::FieldSource::Gamma] {
        let m = field::source_metrics(src);
        approx_eq(m.fom(), m.tail_ratio());
        approx_eq(m.load.ratio(), m.load.fom());
    }
}

#[test]
fn zero_crossing_time_is_first_cfd_crossing() {
    for src in [field::FieldSource::Neutron, field::FieldSource::Gamma] {
        let p = field::source_params_for(src);
        let n = psd::trace_len(p);
        let trace = psd::synthetic_trace(p, n);
        let m = psd::analyze_pulse(&trace, p);
        assert!(!m.zero_crossing_time.is_nan());
        assert!(m.zero_crossing_time > 0.0);
        assert!(m.zero_crossing_time < trace.len() as f64);
    }
}

#[test]
fn mixed_field_separation_recovers_sources() {
    let order = [
        field::FieldSource::Gamma,
        field::FieldSource::Neutron,
        field::FieldSource::Gamma,
        field::FieldSource::Neutron,
    ];
    let mut events = Vec::new();
    for src in order {
        events.push(field::FieldEvent {
            source: src,
            metrics: field::source_metrics(src),
        });
    }
    let labels = field::separate(&events);
    for (l, s) in labels.iter().zip(order) {
        assert_eq!(*l, s, "expected {:?}", s);
    }
}

#[test]
fn separation_fom_and_window_helpers_handle_valid_and_edge_inputs() {
    let n_vals = [0.22, 0.24, 0.23, 0.25];
    let g_vals = [0.12, 0.14, 0.13, 0.15];
    let fom = psd::separation_fom(&n_vals, &g_vals).unwrap();
    assert!(fom > 1.5 && fom.is_finite());
    assert!(psd::separation_fom(&[0.2], &g_vals).is_none());
    assert!(psd::separation_fom(&[0.2, 0.2], &[0.1, 0.1]).is_none());

    let raw = [1.0, 1.0, 1.0, 11.0, 4.0, 2.0, 1.5];
    let sub = psd::baseline_subtract(&raw, 3);
    approx_eq(sub[0], 0.0);
    approx_eq(sub[3], 10.0);
    let load = psd::charge_comparison_window(&sub, 1, 1, 3).unwrap();
    assert!(load.q_total > load.q_tail && load.ratio() > 0.0 && load.ratio() < 1.0);
    assert!(psd::charge_comparison_window(&[f64::NAN, 1.0, 2.0], 0, 1, 2).is_none());
    assert!(psd::charge_comparison_window(&[1.0], 0, 1, 2).is_none());
}

#[test]
fn synthetic_ej309_clyc_pipeline_separates_mixed_field() {
    // End-to-end synthetic EJ-309/CLYC pulses through the df-daq chain
    // (read-only dependency): ADC quantization, trapezoid shaper, CFD
    // trigger, TDC conversion, then PSD metrics and field separation.
    let order = [
        field::FieldSource::Gamma,
        field::FieldSource::Neutron,
        field::FieldSource::Gamma,
        field::FieldSource::Neutron,
    ];
    let mut events = Vec::new();
    for src in order {
        let p = match src {
            field::FieldSource::Neutron => &psd::EJ309_PARAMS,
            field::FieldSource::Gamma => &psd::CLYC_PARAMS,
        };
        let n = psd::trace_len(p);
        let trace = psd::synthetic_trace(p, n);

        // ADC quantization.
        let adc = df_daq::AdcConfig::default();
        let codes: Vec<u32> = trace.iter().map(|&v| df_daq::quantize(&adc, v)).collect();
        assert!(!codes.is_empty());
        let min_code = codes.iter().copied().min().unwrap();
        let max_code = codes.iter().copied().max().unwrap();
        assert!(
            min_code < max_code,
            "ADC codes should vary: min {min_code}, max {max_code}"
        );
        assert!(max_code < (1u32 << adc.n_bits));

        // Trapezoid shaper (rise/flat_top/fall sample counts).
        let tcfg = df_daq::dsp::TrapezoidConfig::new(
            p.rise as usize,
            p.flat_top as usize,
            p.fall as usize,
        );
        let shaped = df_daq::dsp::trapezoid_filter_f64(&trace, &tcfg).unwrap();
        assert_eq!(shaped.len(), n);

        // CFD trigger: threshold 0 -> exactly one trigger per pulse trace.
        let trig = df_daq::dsp::dcfd_triggers(&trace, &df_daq::dsp::DcfdConfig::default()).unwrap();
        assert_eq!(trig.len(), 1);

        // TDC: sample period at the default 100 MSPS is 1e4 ps.
        let tdc = df_daq::tdc::TdcConfig::default();
        for &t in &trig {
            let t_ps = t * 1.0e4;
            let code = tdc.time_to_code(t_ps);
            assert!(code < tdc.n_codes);
        }

        // PSD metrics and the field event.
        let metrics = psd::analyze_pulse(&trace, p);
        events.push(field::FieldEvent {
            source: src,
            metrics,
        });
    }
    let labels = field::separate(&events);
    for (l, s) in labels.iter().zip(order) {
        assert_eq!(*l, s, "expected {:?}", s);
    }
}
