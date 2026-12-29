use df_catalog::Catalog;
use df_core::C_LIGHT;
use df_pcb::{
    back_annotate_spice_deck, copper_resistivity_ohm_m, extract_parasitics, ipc2152_ampacity_a,
    microstrip_hammerstad_jensen, parse_netlist, route_board, simulate_tia_pulse_impact,
    sipm_tia_carrier_board, sipm_tia_carrier_placement_template, sipm_tia_parasitic_benchmark,
    skin_depth_m, stripline_cohn_wadell, via_parasitics, write_netlist, BackAnnotationOptions,
    LumpedModelKind, NetParasitic, ParasiticConfig, ParasiticExtraction, ParasiticImpactSeverity,
    ParasiticReportFile, RouterConfig, TiaPulseParams, ViaGeometryInput, COPPER_TEMP_COEFF_PER_K,
    PCB_PARASITIC_SCHEMA_VERSION,
};
use df_spice_bridge::{build_spice_deck, generate_pwl_pulse, SpiceSimParams};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::path::PathBuf;

/// Exact inverse Laplace transform of
/// `V(s) = Rf * Q / prod_i (1 + s * tau_i)` for distinct real positive time constants `tau_i` (`n >= 2`).
fn closed_form_real_poles(t_s: f64, rf_ohm: f64, q_c: f64, taus: &[f64]) -> f64 {
    if t_s <= 0.0 {
        return 0.0;
    }
    let n = taus.len();
    assert!(n >= 2);
    let mut sum = 0.0_f64;
    for (i, &ti) in taus.iter().enumerate() {
        let mut denom = 1.0_f64;
        for (j, &tj) in taus.iter().enumerate() {
            if i != j {
                denom *= ti - tj;
            }
        }
        sum += ti.powi((n as i32) - 2) * (-t_s / ti).exp() / denom;
    }
    rf_ohm * q_c * sum
}

fn synthetic_single_net_extraction(r_ohm: f64, l_nh: f64, c_pf: f64) -> ParasiticExtraction {
    let cfg = ParasiticConfig::default();
    ParasiticExtraction {
        board_name: "Synthetic Analytic Verification".to_string(),
        copper_layers: 2,
        total_thickness_mm: 1.6,
        config: cfg,
        copper_resistivity_ohm_m: 1.724e-8,
        skin_depth_um: 5.4,
        traces: Vec::new(),
        vias: Vec::new(),
        couplings: Vec::new(),
        nets: vec![NetParasitic {
            name: "det_in".to_string(),
            is_ground: false,
            net_class: "default".to_string(),
            pin_count: 2,
            segment_count: 1,
            via_count: 0,
            total_length_mm: 20.0,
            total_r_dc_ohm: r_ohm,
            total_r_ac_ohm: r_ohm,
            total_l_nh: l_nh,
            trace_c_pf: c_pf,
            via_c_pf: 0.0,
            pad_c_pf: 0.0,
            total_c_pf: c_pf,
            effective_z0_ohm: 50.0,
            total_delay_ps: 120.0,
            min_ampacity_a: Some(0.5),
            coupling_to_nets_pf: BTreeMap::new(),
        }],
    }
}

fn tia_spice_deck(for_ngspice: bool) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).expect("load catalog");
    let circuit = cat
        .get("circuit.tia_fast_ideal")
        .expect("circuit.tia_fast_ideal");
    let pwl = generate_pwl_pulse(10e-12, 1.5e-9, 40e-9);
    let params = SpiceSimParams {
        feedback_r_ohm: 1000.0,
        bandwidth_mhz: 150.0,
        temperature_k: 298.15,
        rail_v: 3.3,
        anchor_count: 1,
        seed: 7,
    };
    build_spice_deck(circuit, &pwl, &params, for_ngspice, "out.dat").expect("build deck")
}

#[test]
fn s1_trace_dc_resistance_and_temperature_scaling() {
    let sigma = 5.8e7_f64;
    let l_m = 50.0e-3_f64;
    let w_m = 0.2e-3_f64;
    let t_m = 35.0e-6_f64;

    let rho_20 = copper_resistivity_ohm_m(sigma, 20.0).unwrap();
    let rho_70 = copper_resistivity_ohm_m(sigma, 70.0).unwrap();

    let r_20 = rho_20 * l_m / (w_m * t_m);
    let r_70 = rho_70 * l_m / (w_m * t_m);

    let r_20_closed = (1.0 / sigma) * l_m / (w_m * t_m);
    let ratio_closed = 1.0 + COPPER_TEMP_COEFF_PER_K * 50.0;

    assert!((r_20 / r_20_closed - 1.0).abs() <= 1e-12);
    assert!(((r_70 / r_20) / ratio_closed - 1.0).abs() <= 1e-12);

    // Skin depth at 150 MHz for copper at 20 C: ~5.4 um.
    let delta_um = skin_depth_m(150e6, sigma).unwrap() * 1e6;
    assert!((delta_um - 5.40).abs() < 0.1, "delta_um={delta_um}");
}

#[test]
fn s2_microstrip_hammerstad_jensen_identities_and_continuity() {
    let p = microstrip_hammerstad_jensen(2.9, 1.5, 0.035, 4.4).unwrap();
    assert!(
        (48.0..=52.0).contains(&p.z0_ohm),
        "FR-4 50 Ohm microstrip Z0 = {:.4} Ohm",
        p.z0_ohm
    );

    let l_h_m = p.l_nh_per_mm * 1e-6;
    let c_f_m = p.c_pf_per_mm * 1e-9;
    let lc_rel = (l_h_m * c_f_m * C_LIGHT * C_LIGHT / p.effective_epsilon_r - 1.0).abs();
    let z0_rel = ((l_h_m / c_f_m).sqrt() / p.z0_ohm - 1.0).abs();
    assert!(lc_rel <= 1e-12, "L'C' consistency err = {lc_rel:e}");
    assert!(z0_rel <= 1e-12, "Z0 consistency err = {z0_rel:e}");

    // Smooth continuity across w/h = 1 (t = 0).
    let lo = microstrip_hammerstad_jensen(0.9999, 1.0, 0.0, 4.4).unwrap();
    let hi = microstrip_hammerstad_jensen(1.0001, 1.0, 0.0, 4.4).unwrap();
    let jump_pct = 100.0 * (hi.z0_ohm - lo.z0_ohm).abs() / lo.z0_ohm;
    assert!(jump_pct <= 1.0, "jump across w/h=1: {jump_pct:.4}%");
}

#[test]
fn s3_stripline_cohn_wadell_identities_and_continuity() {
    // Centered stripline: h1 = h2 = 0.5 mm, w = 0.4 mm, t = 0.035 mm, er = 4.4.
    let p = stripline_cohn_wadell(0.4, 0.5, 0.5, 0.035, 4.4).unwrap();
    assert!(p.z0_ohm.is_finite() && p.z0_ohm > 20.0 && p.z0_ohm < 100.0);

    let l_h_m = p.l_nh_per_mm * 1e-6;
    let c_f_m = p.c_pf_per_mm * 1e-9;
    assert!((l_h_m * c_f_m * C_LIGHT * C_LIGHT / 4.4 - 1.0).abs() <= 1e-12);
    assert!(((l_h_m / c_f_m).sqrt() / p.z0_ohm - 1.0).abs() <= 1e-12);

    // Narrow regime (w/b_clear < 0.35) also obeys exact quasi-TEM identities.
    let narrow = stripline_cohn_wadell(0.15, 0.5, 0.5, 0.035, 4.4).unwrap();
    assert!(narrow.z0_ohm > p.z0_ohm);
    let ln = narrow.l_nh_per_mm * 1e-6;
    let cn = narrow.c_pf_per_mm * 1e-9;
    assert!((ln * cn * C_LIGHT * C_LIGHT / 4.4 - 1.0).abs() <= 1e-12);
    assert!(((ln / cn).sqrt() / narrow.z0_ohm - 1.0).abs() <= 1e-12);
}

#[test]
fn s4_via_parasitics_johnson_graham_and_hollow_barrel_resistance() {
    // Johnson & Graham (1993, ch. 7.4): h = 0.062 in, d = 0.016 in, D1 = 0.028 in, D2 = 0.050 in, er = 4.4.
    let inch_mm = 25.4_f64;
    let h_mm = 0.062 * inch_mm;
    let d_mm = 0.016 * inch_mm;
    let d1_mm = 0.028 * inch_mm;
    let d2_mm = 0.050 * inch_mm;
    let clearance_mm = 0.5 * (d2_mm - d1_mm);
    let plating_mm = 0.025_f64;
    let rho = 1.0 / 5.8e7_f64;

    let v = via_parasitics(&ViaGeometryInput {
        drill_mm: d_mm,
        pad_diameter_mm: d1_mm,
        clearance_mm,
        barrel_length_mm: h_mm,
        plating_thickness_mm: plating_mm,
        epsilon_r: 4.4,
        copper_resistivity_ohm_m: rho,
    })
    .unwrap();

    // Inductance matches Johnson & Graham 1.178 nH within 1%.
    let l_rel = (v.l_nh - 1.178).abs() / 1.178;
    assert!(
        l_rel <= 0.01,
        "via L = {:.4} nH (rel err {:.4}%)",
        v.l_nh,
        100.0 * l_rel
    );

    // Barrel resistance matches hollow-cylinder formula within 1e-12.
    let d_m = d_mm * 1e-3;
    let tp_m = plating_mm * 1e-3;
    let h_m = h_mm * 1e-3;
    let r_closed = rho * h_m / (PI * tp_m * (d_m - tp_m));
    assert!((v.r_dc_ohm / r_closed - 1.0).abs() <= 1e-12);

    // Coaxial capacitance formula check (finite, positive, physically ~0.66 pF for coaxial cylinder).
    let eps_0 = 1.0 / (4.0 * PI * 1e-7 * C_LIGHT * C_LIGHT);
    let c_coax_pf = 2.0 * PI * eps_0 * 4.4 * h_m / (d2_mm / d1_mm).ln() * 1e12;
    assert!((v.c_pf / c_coax_pf - 1.0).abs() <= 1e-12);
    assert!(v.c_pf > 0.2 && v.c_pf < 1.5);
}

#[test]
fn s5_two_layer_carrier_extraction_per_net_sums_match_components() {
    let board = sipm_tia_carrier_board().unwrap();
    let placement = sipm_tia_carrier_placement_template().unwrap();
    let routed = route_board(&board, &placement, &RouterConfig::astar()).unwrap();
    let cfg = ParasiticConfig::default();

    let ext = extract_parasitics(&board, &placement, &routed, &cfg).unwrap();
    assert!(!ext.nets.is_empty());
    assert!(!ext.traces.is_empty());

    for net in &ext.nets {
        let trace_r_dc: f64 = ext
            .traces
            .iter()
            .filter(|t| t.net == net.name)
            .map(|t| t.r_dc_ohm)
            .sum();
        let via_r_dc: f64 = ext
            .vias
            .iter()
            .filter(|v| v.net == net.name)
            .map(|v| v.r_dc_ohm)
            .sum();
        let trace_l: f64 = ext
            .traces
            .iter()
            .filter(|t| t.net == net.name)
            .map(|t| t.l_nh)
            .sum();
        let via_l: f64 = ext
            .vias
            .iter()
            .filter(|v| v.net == net.name)
            .map(|v| v.l_nh)
            .sum();
        let trace_c: f64 = ext
            .traces
            .iter()
            .filter(|t| t.net == net.name)
            .map(|t| t.c_pf)
            .sum();
        let via_c: f64 = ext
            .vias
            .iter()
            .filter(|v| v.net == net.name)
            .map(|v| v.c_pf)
            .sum();

        let sum_r = trace_r_dc + via_r_dc;
        let sum_l = trace_l + via_l;
        let sum_c = trace_c + via_c + net.pad_c_pf;

        if sum_r > 0.0 {
            assert!((net.total_r_dc_ohm / sum_r - 1.0).abs() <= 1e-9);
        }
        if sum_l > 0.0 {
            assert!((net.total_l_nh / sum_l - 1.0).abs() <= 1e-9);
        }
        if sum_c > 0.0 {
            assert!((net.total_c_pf / sum_c - 1.0).abs() <= 1e-9);
        }
        assert!(net.total_r_ac_ohm >= net.total_r_dc_ohm - 1e-12);
    }

    assert!(ext.net("det_in").is_some());
    assert!(ext.net("v_out").is_some());
}

#[test]
fn s6_spice_back_annotation_roundtrip_and_structural_validity() {
    let board = sipm_tia_carrier_board().unwrap();
    let placement = sipm_tia_carrier_placement_template().unwrap();
    let routed = route_board(&board, &placement, &RouterConfig::astar()).unwrap();
    let ext = extract_parasitics(&board, &placement, &routed, &ParasiticConfig::default()).unwrap();

    for for_ngspice in [true, false] {
        let base_deck = tia_spice_deck(for_ngspice);
        for lumped_model in [
            LumpedModelKind::Pi,
            LumpedModelKind::Tee,
            LumpedModelKind::MultiSectionPi { sections: 3 },
        ] {
            let opts = BackAnnotationOptions {
                lumped_model,
                include_coupling: true,
                source_shunt_c_pf: 25.0,
                ..BackAnnotationOptions::default()
            };
            let annotated = back_annotate_spice_deck(&base_deck, &ext, &opts).unwrap();
            assert!(
                annotated.matched_nets.iter().any(|n| n == "det_in"),
                "det_in must be matched"
            );
            assert!(
                annotated.matched_nets.iter().any(|n| n == "v_out"),
                "v_out must be matched"
            );
            assert!(!annotated.injected_elements.is_empty());
            assert_eq!(annotated.deck_sha256.len(), 64);

            // Re-parse annotated deck and verify lossless write/parse round trip + clean validation.
            let reparsed = parse_netlist(&annotated.annotated_deck_text).unwrap();
            assert_eq!(reparsed, annotated.annotated_schematic);
            assert!(
                reparsed.validate().is_empty(),
                "annotated schematic validation issues: {:?}",
                reparsed.validate()
            );
            let rewritten = write_netlist(&reparsed);
            assert_eq!(parse_netlist(&rewritten).unwrap(), reparsed);

            // Xamp det_in pin was moved to the split amplifier-side node; v_out stays on load side.
            let xamp = reparsed.component("Xamp").unwrap();
            assert_ne!(xamp.pins[0].net, "det_in");
            assert_eq!(
                xamp.pins[0].net,
                annotated.amp_side_nodes["det_in"].as_str()
            );
        }
    }
}

#[test]
fn s7_s8_s9_s10_tia_pulse_analytic_charge_conservation_and_gbw() {
    // s7: Ideal TIA pulse without parasitics vs closed form (tr=1ns, tf=40ns, BW=150MHz, Rf=1k, Q=1pC).
    let ideal_params = TiaPulseParams {
        charge_pc: 1.0,
        tau_rise_ns: 1.0,
        tau_fall_ns: 40.0,
        feedback_r_ohm: 1000.0,
        bandwidth_mhz: 150.0,
        amp_open_loop_gain: 1.0e6,
        amp_output_r_ohm: 1e-3,
        amp_gbw_mhz: None,
        load_r_ohm: 1.0e9,
        load_c_pf: 0.0,
        sensor_c_pf: 0.0,
        ..TiaPulseParams::default()
    };
    let zero_ext = synthetic_single_net_extraction(0.0, 0.0, 0.0);
    let rep_ideal = simulate_tia_pulse_impact(&zero_ext, &ideal_params).unwrap();

    let rf = 1000.0;
    let q_c = 1.0e-12;
    let tau_r = 1.0e-9;
    let tau_f = 40.0e-9;
    let tau_fb = 1.0 / (2.0 * PI * 150.0e6);

    let mut closed_peak_mv = 0.0_f64;
    let mut max_err_mv = 0.0_f64;
    for (&t_ns, &v_mv) in rep_ideal
        .sample_t_ns
        .iter()
        .zip(rep_ideal.sample_baseline_mv.iter())
    {
        let v_exact_mv =
            closed_form_real_poles(t_ns * 1e-9, rf, q_c, &[tau_r, tau_f, tau_fb]) * 1e3;
        closed_peak_mv = closed_peak_mv.max(v_exact_mv);
        max_err_mv = max_err_mv.max((v_mv - v_exact_mv).abs());
    }
    let s7_err_pct = 100.0 * max_err_mv / closed_peak_mv;
    assert!(
        s7_err_pct <= 0.2,
        "s7 ideal TIA max error {s7_err_pct:.4}% > 0.2%"
    );

    // s8a: RC parasitics (L = 0, R = 100 Ohm, C_det + C_trace/2 = 20 pF -> tau_rc = 2.0 ns).
    let rc_params = TiaPulseParams {
        sensor_c_pf: 15.0,
        ..ideal_params.clone()
    };
    let rc_ext = synthetic_single_net_extraction(100.0, 0.0, 10.0);
    let rep_rc = simulate_tia_pulse_impact(&rc_ext, &rc_params).unwrap();
    let tau_rc = 100.0 * (15.0 + 5.0) * 1e-12; // C_s = C_det + C_trace/2 = 20 pF -> 2.0 ns
    let mut rc_peak = 0.0_f64;
    let mut rc_err = 0.0_f64;
    for (&t_ns, &v_mv) in rep_rc
        .sample_t_ns
        .iter()
        .zip(rep_rc.sample_parasitic_mv.iter())
    {
        let v_exact =
            closed_form_real_poles(t_ns * 1e-9, rf, q_c, &[tau_r, tau_f, tau_fb, tau_rc]) * 1e3;
        rc_peak = rc_peak.max(v_exact);
        rc_err = rc_err.max((v_mv - v_exact).abs());
    }
    let s8_rc_err_pct = 100.0 * rc_err / rc_peak;
    assert!(
        s8_rc_err_pct <= 0.2,
        "s8 RC max error {s8_rc_err_pct:.4}% > 0.2%"
    );

    // s8b: Overdamped RLC parasitics: R = 120 Ohm, L = 100 nH, C_s = 25 pF.
    // Roots of 1 + s R C_s + s^2 L C_s = 0:
    // L C_s = 2.5e-18 s^2, R C_s = 3.0e-9 s -> discriminant (R C_s)^2 - 4 L C_s = -1e-18?
    // Choose R = 150 Ohm, L = 80 nH, C_s = 20 pF -> R C_s = 3.0 ns, L C_s = 1.6 ns^2
    // -> disc = 9 - 6.4 = 2.6 > 0 -> tau_1 = (3 + sqrt(2.6))/2 = 2.3062 ns, tau_2 = 0.6938 ns.
    let r_od = 150.0_f64;
    let l_od_nh = 80.0_f64;
    let c_s_pf = 20.0_f64;
    let od_params = TiaPulseParams {
        sensor_c_pf: 16.0,
        ..ideal_params.clone()
    };
    let od_ext = synthetic_single_net_extraction(r_od, l_od_nh, 8.0); // C_s = 16 + 8/2 = 20 pF
    let rep_od = simulate_tia_pulse_impact(&od_ext, &od_params).unwrap();
    let b_coef = r_od * c_s_pf * 1e-12;
    let a_coef = l_od_nh * 1e-9 * c_s_pf * 1e-12;
    let disc = (b_coef * b_coef - 4.0 * a_coef).sqrt();
    let tau_p1 = 0.5 * (b_coef + disc);
    let tau_p2 = 0.5 * (b_coef - disc);
    let mut od_peak = 0.0_f64;
    let mut od_err = 0.0_f64;
    for (&t_ns, &v_mv) in rep_od
        .sample_t_ns
        .iter()
        .zip(rep_od.sample_parasitic_mv.iter())
    {
        let v_exact = closed_form_real_poles(
            t_ns * 1e-9,
            rf,
            q_c,
            &[tau_r, tau_f, tau_fb, tau_p1, tau_p2],
        ) * 1e3;
        od_peak = od_peak.max(v_exact);
        od_err = od_err.max((v_mv - v_exact).abs());
    }
    let s8_od_err_pct = 100.0 * od_err / od_peak;
    assert!(
        s8_od_err_pct <= 0.2,
        "s8 overdamped RLC max error {s8_od_err_pct:.4}% > 0.2%"
    );

    // s9: Charge conservation integral(v dt) / (Rf Q) for underdamped (ringing) RLC case.
    let ring_params = TiaPulseParams {
        sensor_c_pf: 40.0,
        ..ideal_params.clone()
    };
    let ring_ext = synthetic_single_net_extraction(2.0, 60.0, 8.0); // high-Q ringing
    let rep_ring = simulate_tia_pulse_impact(&ring_ext, &ring_params).unwrap();
    // Exact full-time integral is Rf * Q = 1000 Ohm * 1 pC = 1e-9 V*s = 1000 mV*ns.
    // At t_stop = 8*tau_f + 5*tau_r = 325 ns, exp(-325/40) = 0.000296 (~0.03% tail remaining).
    let expected_area_mv_ns = rf * q_c * 1e12;
    let s9_err_pct = 100.0 * (rep_ring.parasitic.area_mv_ns / expected_area_mv_ns - 1.0).abs();
    assert!(
        s9_err_pct <= 0.5,
        "s9 charge conservation error {s9_err_pct:.4}% > 0.5% (area={:.3} vs {:.3})",
        rep_ring.parasitic.area_mv_ns,
        expected_area_mv_ns
    );

    // s10: Finite-GBW op-amp (GBW = 1e12 Hz = 1e6 MHz, A0 = 1e6) matches ideal TIA <= 0.5%.
    let gbw_params = TiaPulseParams {
        amp_gbw_mhz: Some(1.0e6),
        ..ideal_params
    };
    let rep_gbw = simulate_tia_pulse_impact(&zero_ext, &gbw_params).unwrap();
    let mut gbw_err = 0.0_f64;
    for (&v_fin, &v_id) in rep_gbw
        .sample_baseline_mv
        .iter()
        .zip(rep_ideal.sample_baseline_mv.iter())
    {
        gbw_err = gbw_err.max((v_fin - v_id).abs());
    }
    let s10_err_pct = 100.0 * gbw_err / rep_ideal.baseline.peak_mv;
    assert!(
        s10_err_pct <= 0.5,
        "s10 finite-GBW vs ideal error {s10_err_pct:.4}% > 0.5%"
    );
}

#[test]
fn end_to_end_sipm_tia_benchmark_reports_and_json_roundtrip() {
    let cfg = ParasiticConfig::default();
    let tia = TiaPulseParams {
        sensor_c_pf: 45.0,
        amp_gbw_mhz: Some(1000.0),
        ..TiaPulseParams::default()
    };
    let bench = sipm_tia_parasitic_benchmark(&cfg, &tia).unwrap();

    assert_eq!(bench.extraction_2layer.copper_layers, 2);
    assert_eq!(bench.extraction_4layer.copper_layers, 4);
    assert!(bench.impact_2layer.baseline.peak_mv > 10.0);
    assert!(bench.impact_4layer.baseline.peak_mv > 10.0);
    assert!((bench.impact_2layer.area_ratio - 1.0).abs() < 0.02);
    assert!((bench.impact_4layer.area_ratio - 1.0).abs() < 0.02);

    let md_tr = bench.impact_2layer.to_markdown_tr(&bench.extraction_2layer);
    let md_en = bench.impact_2layer.to_markdown_en(&bench.extraction_2layer);
    assert!(md_tr.contains("PCB Parazitik Çıkarma"));
    assert!(md_tr.contains("ÖLÇÜLMEDİ"));
    assert!(md_en.contains("PCB Parasitic Extraction"));

    let file = ParasiticReportFile {
        schema_version: PCB_PARASITIC_SCHEMA_VERSION.to_string(),
        extraction: bench.extraction_2layer.clone(),
        tia_impact: bench.impact_2layer.clone(),
    };
    let json = serde_json::to_string(&file).unwrap();
    let back: ParasiticReportFile = serde_json::from_str(&json).unwrap();
    assert_eq!(back, file);
}

#[test]
fn invalid_inputs_return_structured_errors_without_panicking() {
    assert!(copper_resistivity_ohm_m(0.0, 20.0).is_err());
    assert!(copper_resistivity_ohm_m(5.8e7, f64::NAN).is_err());
    assert!(skin_depth_m(-1.0, 5.8e7).is_err());
    assert!(microstrip_hammerstad_jensen(0.0, 1.5, 0.035, 4.4).is_err());
    assert!(microstrip_hammerstad_jensen(2.0, 1.5, -0.01, 4.4).is_err());
    assert!(microstrip_hammerstad_jensen(2.0, 1.5, 0.035, 0.5).is_err());
    assert!(stripline_cohn_wadell(0.4, 0.0, 0.5, 0.035, 4.4).is_err());
    assert!(ipc2152_ampacity_a(0.0, 0.035, 10.0, false).is_err());
    assert!(via_parasitics(&ViaGeometryInput {
        drill_mm: 0.4,
        pad_diameter_mm: 0.2,
        clearance_mm: 0.2,
        barrel_length_mm: 1.6,
        plating_thickness_mm: 0.025,
        epsilon_r: 4.4,
        copper_resistivity_ohm_m: 1.72e-8,
    })
    .is_err());

    let bad_cfg = ParasiticConfig {
        temperature_c: 500.0,
        eval_frequency_hz: -10.0,
        ..ParasiticConfig::default()
    };
    assert!(bad_cfg.issues().len() >= 2);

    let bad_tia = TiaPulseParams {
        charge_pc: f64::NAN,
        bandwidth_mhz: 0.1,
        threshold_fraction: 0.99,
        ..TiaPulseParams::default()
    };
    assert!(bad_tia.issues().len() >= 3);
}

#[test]
fn recommendations_never_call_a_non_negligible_impact_negligible() {
    // default TIA on the built-in carrier: the 4-layer variant fires no single layout rule
    // but its summed effect is still above the negligible band
    let bench =
        sipm_tia_parasitic_benchmark(&ParasiticConfig::default(), &TiaPulseParams::default())
            .unwrap();
    for rep in [&bench.impact_2layer, &bench.impact_4layer] {
        assert_eq!(rep.recommendations_en.len(), rep.recommendations_tr.len());
        assert!(!rep.recommendations_en.is_empty());
        let says_negligible = rep
            .recommendations_en
            .iter()
            .any(|r| r.contains("negligible impact"));
        assert_eq!(
            says_negligible,
            rep.severity == ParasiticImpactSeverity::Negligible,
            "severity {:?} vs advice {:?}",
            rep.severity,
            rep.recommendations_en
        );
    }
}

#[test]
fn plot_waveform_has_sub_50ps_rising_edge_resolution_and_aligned_grids() {
    let bench =
        sipm_tia_parasitic_benchmark(&ParasiticConfig::default(), &TiaPulseParams::default())
            .unwrap();
    assert_eq!(
        bench.impact_2layer.sample_t_ns, bench.impact_4layer.sample_t_ns,
        "2-layer and 4-layer plot series must share identical timestamps"
    );
    for rep in [&bench.impact_2layer, &bench.impact_4layer] {
        let t_peak = rep.baseline.t_peak_ns.max(rep.parasitic.t_peak_ns);
        let mut max_edge_dt_ns = 0.0_f64;
        for w in rep.sample_t_ns.windows(2) {
            assert!(w[1] > w[0], "sample_t_ns must be strictly increasing");
            if w[1] <= t_peak {
                max_edge_dt_ns = max_edge_dt_ns.max(w[1] - w[0]);
            }
        }
        assert!(
            max_edge_dt_ns > 0.0 && max_edge_dt_ns <= 0.050001,
            "rising-edge sample resolution {max_edge_dt_ns:.4} ns exceeds 50 ps limit"
        );
    }
}

#[test]
fn long_tau_fall_matches_closed_form_tail_and_metrics() {
    let rf = 1000.0;
    let q_c = 1.0e-12;
    let tau_r = 1.0e-9;
    let tau_f = 3000.0e-9;
    let tau_fb = 1.0 / (2.0 * PI * 150.0e6);

    let params = TiaPulseParams {
        charge_pc: 1.0,
        tau_rise_ns: 1.0,
        tau_fall_ns: 3000.0,
        feedback_r_ohm: rf,
        bandwidth_mhz: 150.0,
        amp_open_loop_gain: 1.0e6,
        amp_output_r_ohm: 1e-3,
        amp_gbw_mhz: None,
        load_r_ohm: 1.0e9,
        load_c_pf: 0.0,
        sensor_c_pf: 0.0,
        ..TiaPulseParams::default()
    };
    let zero_ext = synthetic_single_net_extraction(0.0, 0.0, 0.0);
    let rep = simulate_tia_pulse_impact(&zero_ext, &params).unwrap();

    let t_last = *rep.sample_t_ns.last().unwrap();
    assert!(
        (t_last - 20_000.0).abs() < 1e-3,
        "long tau_fall must reach 20000 ns t_stop, got {t_last}"
    );

    let mut closed_peak_mv = 0.0_f64;
    let mut max_err_mv = 0.0_f64;
    for (&t_ns, &v_mv) in rep.sample_t_ns.iter().zip(rep.sample_baseline_mv.iter()) {
        let v_exact_mv =
            closed_form_real_poles(t_ns * 1e-9, rf, q_c, &[tau_r, tau_f, tau_fb]) * 1e3;
        closed_peak_mv = closed_peak_mv.max(v_exact_mv);
        max_err_mv = max_err_mv.max((v_mv - v_exact_mv).abs());
    }
    let err_pct = 100.0 * max_err_mv / closed_peak_mv;
    assert!(
        err_pct <= 0.2,
        "long tau_fall waveform max error {err_pct:.4}% > 0.2%"
    );

    let expected_fall_ns = 3000.0 * 9.0_f64.ln();
    assert!(
        (rep.baseline.fall_time_90_10_ns - expected_fall_ns).abs() / expected_fall_ns < 0.02,
        "fall_time_90_10_ns={:.2} vs expected ~{expected_fall_ns:.2}",
        rep.baseline.fall_time_90_10_ns
    );
    let expected_area_mv_ns = rf * q_c * 1e12 * (1.0 - (-20.0_f64 / 3.0).exp());
    let area_err_pct = 100.0 * (rep.baseline.area_mv_ns / expected_area_mv_ns - 1.0).abs();
    assert!(
        area_err_pct <= 0.5,
        "long tau_fall area error {area_err_pct:.4}% > 0.5%"
    );
}
