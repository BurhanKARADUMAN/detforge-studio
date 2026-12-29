//! Closed-form, conservation, duty-profile convergence, violation, and input-contract checks for
//! `df_pcb::sim::power_tree`. Pre-registered tolerances live in
//! `.agent/pcb_sim/power_advice_criteria.md`.

use df_core::ErrorKind;
use df_pcb::sim::dc::Range;
use df_pcb::sim::power_tree::{
    handle_power_tree_request, simulate_power_tree, BatterySpec, DutyState, PowerLoad,
    PowerRegulator, PowerSource, PowerTreeConfig, PowerTreeResult, RegulatorKind, MAX_POWER_NODES,
    POWER_TREE_SIM_SCHEMA,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::f64::consts::PI;

fn assert_conserved(r: &PowerTreeResult) {
    assert!(!r.cases.is_empty());
    for c in &r.cases {
        assert!(
            c.current_balance_rel <= 1.0e-12,
            "current balance {}",
            c.current_balance_rel
        );
        assert!(
            c.power_balance_rel <= 1.0e-12,
            "power balance {}",
            c.power_balance_rel
        );
    }
    for b in &r.batteries {
        assert!(
            b.max_power_balance_rel <= 1.0e-12,
            "battery power balance {}",
            b.max_power_balance_rel
        );
    }
}

fn rel_err(got: f64, exact: f64) -> f64 {
    if exact.abs() > 0.0 {
        (got - exact).abs() / exact.abs()
    } else {
        (got - exact).abs()
    }
}

#[test]
fn ldo_chain_matches_closed_form_and_conserves_energy() {
    let vs = 5.0_f64;
    let vout = 3.3_f64;
    let vdo = 0.25_f64;
    let iq = 0.002_f64;
    let il = 0.2_f64;
    let theta_ja = 60.0_f64;
    let amb = 25.0_f64;

    let cfg = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "USB_5V".into(),
            voltage_v: Some(Range::Value(vs)),
            max_current_a: Some(1.0),
            ..PowerSource::default()
        }],
        regulators: vec![PowerRegulator {
            id: "U_LDO".into(),
            upstream: "USB_5V".into(),
            kind: Some(RegulatorKind::Ldo),
            vout_v: Some(Range::Value(vout)),
            max_current_a: Some(0.5),
            quiescent_current_a: Some(Range::Value(iq)),
            dropout_v: Some(Range::Value(vdo)),
            theta_ja_k_w: Some(Range::Value(theta_ja)),
            ..PowerRegulator::default()
        }],
        loads: vec![PowerLoad {
            id: "L_TIA".into(),
            upstream: "U_LDO".into(),
            current_a: Some(Range::Value(il)),
            ..PowerLoad::default()
        }],
        ambient_c: Some(Range::Value(amb)),
    };

    let r = simulate_power_tree(&cfg).unwrap();
    assert_conserved(&r);
    assert!(r.violations.is_empty(), "{:?}", r.violations);
    assert_eq!(r.schema, POWER_TREE_SIM_SCHEMA);
    assert_eq!(r.validation.tr, "ölçümle doğrulanmadı");

    let i_in_exact = il + iq;
    let p_out_exact = vout * il;
    let p_in_exact = vs * i_in_exact;
    let p_loss_exact = (vs - vout) * il + vs * iq;
    let eta_exact = p_out_exact / p_in_exact;
    let do_margin_exact = vs - vout - vdo;
    let dt_exact = p_loss_exact * theta_ja;

    let reg = &r.regulators[0];
    assert!(rel_err(reg.input_current_a[0], i_in_exact) <= 1.0e-12);
    assert!(rel_err(reg.output_power_w[0], p_out_exact) <= 1.0e-12);
    assert!(rel_err(reg.input_power_w[0], p_in_exact) <= 1.0e-12);
    assert!(rel_err(reg.loss_w[0], p_loss_exact) <= 1.0e-12);
    assert!(rel_err(reg.efficiency.unwrap()[0], eta_exact) <= 1.0e-12);
    assert!((reg.dropout_margin_v.unwrap()[0] - do_margin_exact).abs() <= 1.0e-12);
    assert!((reg.current_margin_a[0] - (0.5 - il)).abs() <= 1.0e-12);
    assert!(rel_err(reg.temp_rise_c.unwrap()[0], dt_exact) <= 1.0e-12);
    assert!(rel_err(reg.junction_temp_c.unwrap()[0], amb + dt_exact) <= 1.0e-12);
    assert!(rel_err(r.sources[0].current_a[0], i_in_exact) <= 1.0e-12);
    assert!((r.sources[0].current_margin_a[0] - (1.0 - i_in_exact)).abs() <= 1.0e-12);
}

#[test]
fn multistage_buck_ldo_boost_line_drop_const_power_matches_closed_form() {
    let cfg = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "VIN_12V".into(),
            voltage_v: Some(Range::Value(12.0)),
            max_current_a: Some(3.0),
            max_power_w: Some(36.0),
            ..PowerSource::default()
        }],
        regulators: vec![
            PowerRegulator {
                id: "U_BUCK".into(),
                upstream: "VIN_12V".into(),
                kind: Some(RegulatorKind::Buck),
                vout_v: Some(Range::Value(5.0)),
                max_current_a: Some(2.0),
                quiescent_current_a: Some(Range::Value(0.002)),
                dropout_v: Some(Range::Value(0.5)),
                efficiency: Some(Range::Value(0.90)),
                upstream_drop_mv: Some(Range::Value(50.0)),
                ..PowerRegulator::default()
            },
            PowerRegulator {
                id: "U_LDO".into(),
                upstream: "U_BUCK".into(),
                kind: Some(RegulatorKind::Ldo),
                vout_v: Some(Range::Value(3.3)),
                max_current_a: Some(0.5),
                quiescent_current_a: Some(Range::Value(0.001)),
                dropout_v: Some(Range::Value(0.3)),
                upstream_drop_mv: Some(Range::Value(10.0)),
                ..PowerRegulator::default()
            },
            PowerRegulator {
                id: "U_BOOST".into(),
                upstream: "U_BUCK".into(),
                kind: Some(RegulatorKind::Boost),
                vout_v: Some(Range::Value(30.0)),
                max_current_a: Some(0.05),
                quiescent_current_a: Some(Range::Value(0.001)),
                efficiency: Some(Range::Value(0.85)),
                ..PowerRegulator::default()
            },
        ],
        loads: vec![
            PowerLoad {
                id: "L_DIG".into(),
                upstream: "U_LDO".into(),
                current_a: Some(Range::Value(0.2)),
                upstream_drop_mv: Some(Range::Value(20.0)),
                ..PowerLoad::default()
            },
            PowerLoad {
                id: "L_SIPM".into(),
                upstream: "U_BOOST".into(),
                current_a: Some(Range::Value(0.005)),
                ..PowerLoad::default()
            },
            PowerLoad {
                id: "L_FPGA".into(),
                upstream: "U_BUCK".into(),
                power_w: Some(Range::Value(1.0)),
                upstream_drop_mv: Some(Range::Value(25.0)),
                ..PowerLoad::default()
            },
        ],
        ambient_c: None,
    };

    let r = simulate_power_tree(&cfg).unwrap();
    assert_conserved(&r);
    assert!(r.violations.is_empty(), "{:?}", r.violations);

    // Closed-form hand derivation
    let v_dig = 3.3 - 0.020;
    let p_dig = v_dig * 0.2;
    let i_ldo_in = 0.2 + 0.001;
    let v_ldo_in = 5.0 - 0.010;
    let p_ldo_loss = v_ldo_in * i_ldo_in - 3.3 * 0.2;

    let p_sipm = 30.0 * 0.005;
    let i_boost_in = (p_sipm / 0.85) / 5.0 + 0.001;
    let p_boost_loss = 5.0 * i_boost_in - p_sipm;

    let v_fpga = 5.0 - 0.025;
    let i_fpga = 1.0 / v_fpga;

    let i_buck_out = i_ldo_in + i_boost_in + i_fpga;
    let p_buck_out = 5.0 * i_buck_out;
    let v_buck_in = 12.0 - 0.050;
    let i_buck_in = (p_buck_out / 0.90) / v_buck_in + 0.002;
    let p_buck_loss = v_buck_in * i_buck_in - p_buck_out;

    let p_src = 12.0 * i_buck_in;
    let p_line = 0.020 * 0.2 + 0.010 * i_ldo_in + 0.025 * i_fpga + 0.050 * i_buck_in;
    let p_loads = p_dig + p_sipm + 1.0;
    let p_reg_losses = p_ldo_loss + p_boost_loss + p_buck_loss;

    assert!(rel_err(r.sources[0].current_a[0], i_buck_in) <= 1.0e-12);
    assert!(rel_err(r.sources[0].power_w[0], p_src) <= 1.0e-12);
    assert!(rel_err(r.regulators[0].output_current_a[0], i_buck_out) <= 1.0e-12);
    assert!(rel_err(r.regulators[0].loss_w[0], p_buck_loss) <= 1.0e-12);
    assert!(rel_err(r.regulators[1].loss_w[0], p_ldo_loss) <= 1.0e-12);
    assert!(rel_err(r.regulators[2].loss_w[0], p_boost_loss) <= 1.0e-12);
    assert!(rel_err(r.loads[2].current_a[0], i_fpga) <= 1.0e-12);
    assert!(rel_err(r.totals.load_power_w[0], p_loads) <= 1.0e-12);
    assert!(rel_err(r.totals.regulator_loss_w[0], p_reg_losses) <= 1.0e-12);
    assert!(rel_err(r.totals.line_loss_w[0], p_line) <= 1.0e-12);
    assert!(rel_err(r.totals.source_power_w[0], p_loads + p_reg_losses + p_line) <= 1.0e-12);
}

#[test]
fn battery_multistate_profile_and_interval_voltage_bracketing() {
    let mut sleep_scales = BTreeMap::new();
    sleep_scales.insert("L_MCU".to_string(), 0.1);

    let cfg = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "BAT".into(),
            voltage_v: Some(Range::Value(3.7)),
            max_current_a: Some(2.0),
            battery: Some(BatterySpec {
                capacity_mah: Some(Range::Value(2000.0)),
                usable_fraction: Some(Range::Value(0.85)),
                energy_wh: None,
                self_discharge_a: Some(Range::Value(0.0)),
                profile: vec![
                    DutyState {
                        name: "active".into(),
                        duty_fraction: Some(0.2),
                        default_scale: Some(1.0),
                        ..DutyState::default()
                    },
                    DutyState {
                        name: "sleep".into(),
                        duty_fraction: Some(0.8),
                        default_scale: None,
                        load_scales: sleep_scales,
                        disabled_regulators: vec!["U_BUCK".into()],
                    },
                ],
            }),
            ..PowerSource::default()
        }],
        regulators: vec![
            PowerRegulator {
                id: "U_BUCK".into(),
                upstream: "BAT".into(),
                kind: Some(RegulatorKind::Buck),
                vout_v: Some(Range::Value(3.3)),
                max_current_a: Some(1.0),
                quiescent_current_a: Some(Range::Value(0.001)),
                dropout_v: Some(Range::Value(0.2)),
                efficiency: Some(Range::Value(0.90)),
                ..PowerRegulator::default()
            },
            PowerRegulator {
                id: "U_LDO".into(),
                upstream: "BAT".into(),
                kind: Some(RegulatorKind::Ldo),
                vout_v: Some(Range::Value(1.8)),
                max_current_a: Some(0.2),
                quiescent_current_a: Some(Range::Value(0.0001)),
                dropout_v: Some(Range::Value(0.2)),
                ..PowerRegulator::default()
            },
        ],
        loads: vec![
            PowerLoad {
                id: "L_AFE".into(),
                upstream: "U_BUCK".into(),
                current_a: Some(Range::Value(0.1)),
                ..PowerLoad::default()
            },
            PowerLoad {
                id: "L_MCU".into(),
                upstream: "U_LDO".into(),
                current_a: Some(Range::Value(0.01)),
                ..PowerLoad::default()
            },
        ],
        ambient_c: None,
    };

    let r = simulate_power_tree(&cfg).unwrap();
    assert_conserved(&r);
    assert_eq!(r.batteries.len(), 1);
    let bat = &r.batteries[0];

    let i_active = (3.3 * 0.1 / 0.90) / 3.7 + 0.001 + 0.01 + 0.0001;
    let i_sleep = 0.001 + 0.0001;
    let i_avg = 0.2 * i_active + 0.8 * i_sleep;
    let t_exact = (2000.0 * 0.85 * 1.0e-3) / i_avg;

    assert!(rel_err(bat.states[0].current_a[0], i_active) <= 1.0e-12);
    assert!(rel_err(bat.states[1].current_a[0], i_sleep) <= 1.0e-12);
    assert!(rel_err(bat.avg_current_a[0], i_avg) <= 1.0e-12);
    assert!(rel_err(bat.charge_runtime_h.unwrap()[0], t_exact) <= 1.0e-12);

    // Interval battery voltage [3.0, 4.2] V with switching buck and energy_wh rating
    let iv_cfg = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "LIION".into(),
            voltage_v: Some(Range::Interval([3.0, 4.2])),
            max_current_a: Some(2.0),
            battery: Some(BatterySpec {
                capacity_mah: Some(Range::Value(3000.0)),
                usable_fraction: Some(Range::Value(1.0)),
                energy_wh: Some(Range::Value(11.1)),
                self_discharge_a: Some(Range::Value(0.0)),
                profile: vec![DutyState {
                    name: "run".into(),
                    duty_fraction: Some(1.0),
                    default_scale: Some(1.0),
                    ..DutyState::default()
                }],
            }),
            ..PowerSource::default()
        }],
        regulators: vec![PowerRegulator {
            id: "U_BUCK".into(),
            upstream: "LIION".into(),
            kind: Some(RegulatorKind::Buck),
            vout_v: Some(Range::Value(2.5)),
            max_current_a: Some(1.0),
            quiescent_current_a: Some(Range::Value(0.0)),
            dropout_v: Some(Range::Value(0.2)),
            efficiency: Some(Range::Value(0.90)),
            ..PowerRegulator::default()
        }],
        loads: vec![PowerLoad {
            id: "L1".into(),
            upstream: "U_BUCK".into(),
            current_a: Some(Range::Value(0.36)),
            ..PowerLoad::default()
        }],
        ambient_c: None,
    };
    let iv = simulate_power_tree(&iv_cfg).unwrap();
    assert_conserved(&iv);
    let b = &iv.batteries[0];
    let t_q = b.charge_runtime_h.unwrap();
    let t_e = b.energy_runtime_h.unwrap();
    // P_out = 0.9 W -> P_in = 1.0 W -> I_bat in [1/4.2, 1/3.0] A -> t in [9.0, 12.6] h
    assert!(rel_err(t_q[0], 9.0) <= 1.0e-12);
    assert!(rel_err(t_q[1], 12.6) <= 1.0e-12);
    assert!(rel_err(t_e[0], 11.1) <= 1.0e-12);
    assert!(rel_err(t_e[1], 11.1) <= 1.0e-12);
    assert!(t_q[0] < t_e[0] && t_e[1] < t_q[1]);
}

#[test]
fn battery_profile_discretization_converges_to_continuous_integral() {
    let i_mean_exact = 0.10 + 0.08 * (2.0 / PI);
    let t_exact = 1.0 / i_mean_exact; // 1000 mAh = 1.0 Ah

    let mut errs = Vec::new();
    for n in [8usize, 16, 32, 64] {
        let states: Vec<DutyState> = (0..n)
            .map(|k| {
                let tau = (k as f64 + 0.5) / (n as f64);
                let i_tau = 0.10 + 0.08 * (PI * tau).sin();
                DutyState {
                    name: format!("s{k}"),
                    duty_fraction: Some(1.0 / (n as f64)),
                    default_scale: Some(i_tau / 0.10),
                    ..DutyState::default()
                }
            })
            .collect();
        let cfg = PowerTreeConfig {
            sources: vec![PowerSource {
                id: "BAT".into(),
                voltage_v: Some(Range::Value(3.7)),
                max_current_a: Some(1.0),
                battery: Some(BatterySpec {
                    capacity_mah: Some(Range::Value(1000.0)),
                    usable_fraction: Some(Range::Value(1.0)),
                    energy_wh: None,
                    self_discharge_a: Some(Range::Value(0.0)),
                    profile: states,
                }),
                ..PowerSource::default()
            }],
            regulators: vec![PowerRegulator {
                id: "LDO".into(),
                upstream: "BAT".into(),
                kind: Some(RegulatorKind::Ldo),
                vout_v: Some(Range::Value(3.0)),
                max_current_a: Some(1.0),
                quiescent_current_a: Some(Range::Value(0.0)),
                dropout_v: Some(Range::Value(0.2)),
                ..PowerRegulator::default()
            }],
            loads: vec![PowerLoad {
                id: "L".into(),
                upstream: "LDO".into(),
                current_a: Some(Range::Value(0.10)),
                ..PowerLoad::default()
            }],
            ambient_c: None,
        };
        let r = simulate_power_tree(&cfg).unwrap();
        assert_conserved(&r);
        let t_num = r.batteries[0].charge_runtime_h.unwrap()[0];
        errs.push(rel_err(t_num, t_exact));
    }
    for w in errs.windows(2) {
        assert!(
            w[0] / w[1] >= 3.5,
            "expected O(1/N^2) convergence, got {errs:?}"
        );
    }
    assert!(errs[3] <= 1.0e-4, "final error too large: {errs:?}");
}

#[test]
fn violations_detected_for_dropout_overcurrent_boost_and_load_window() {
    let cfg = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "SRC".into(),
            voltage_v: Some(Range::Value(3.4)),
            max_current_a: Some(0.1),
            max_power_w: Some(0.2),
            ..PowerSource::default()
        }],
        regulators: vec![
            PowerRegulator {
                id: "LDO_DO".into(),
                upstream: "SRC".into(),
                kind: Some(RegulatorKind::Ldo),
                vout_v: Some(Range::Value(3.3)),
                max_current_a: Some(0.15),
                quiescent_current_a: Some(Range::Value(0.001)),
                dropout_v: Some(Range::Value(0.25)), // 3.4 - 3.3 - 0.25 = -0.15 V
                min_vin_v: Some(3.6),
                ..PowerRegulator::default()
            },
            PowerRegulator {
                id: "BST_INV".into(),
                upstream: "SRC".into(),
                kind: Some(RegulatorKind::Boost),
                vout_v: Some(Range::Value(3.0)), // Vin 3.4 > Vout 3.0
                max_current_a: Some(0.5),
                quiescent_current_a: Some(Range::Value(0.001)),
                efficiency: Some(Range::Value(0.85)),
                max_vin_v: Some(3.35),
                ..PowerRegulator::default()
            },
        ],
        loads: vec![
            PowerLoad {
                id: "L1".into(),
                upstream: "LDO_DO".into(),
                current_a: Some(Range::Value(0.2)), // exceeds LDO 0.15 A and SRC 0.1 A
                min_voltage_v: Some(3.35),
                ..PowerLoad::default()
            },
            PowerLoad {
                id: "L2".into(),
                upstream: "BST_INV".into(),
                current_a: Some(Range::Value(0.01)),
                max_voltage_v: Some(2.9),
                ..PowerLoad::default()
            },
        ],
        ambient_c: None,
    };

    let r = simulate_power_tree(&cfg).unwrap();
    assert_conserved(&r);
    let codes: Vec<&str> = r.violations.iter().map(|v| v.code).collect();
    for expected in [
        "OVERCURRENT",
        "OVERPOWER",
        "DROPOUT",
        "VIN_BELOW_MIN",
        "VIN_ABOVE_MAX",
        "BOOST_VIN_EXCEEDS_VOUT",
        "LOAD_UNDERVOLTAGE",
        "LOAD_OVERVOLTAGE",
    ] {
        assert!(codes.contains(&expected), "missing {expected} in {codes:?}");
    }
    assert!(r.violations.iter().all(|v| v.margin < 0.0));
}

fn scaled_battery(scales: &[(&str, f64)], default_scale: Option<f64>) -> PowerTreeConfig {
    PowerTreeConfig {
        sources: vec![PowerSource {
            id: "BAT".into(),
            voltage_v: Some(Range::Value(3.7)),
            max_current_a: Some(1.0),
            battery: Some(BatterySpec {
                capacity_mah: Some(Range::Value(1000.0)),
                usable_fraction: Some(Range::Value(1.0)),
                profile: vec![DutyState {
                    name: "run".into(),
                    duty_fraction: Some(1.0),
                    default_scale,
                    load_scales: scales.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
                    ..DutyState::default()
                }],
                ..BatterySpec::default()
            }),
            ..PowerSource::default()
        }],
        loads: vec![PowerLoad {
            id: "mcu".into(),
            upstream: "BAT".into(),
            current_a: Some(Range::Value(0.1)),
            ..PowerLoad::default()
        }],
        ..PowerTreeConfig::default()
    }
}

#[test]
fn padded_load_scale_keys_apply_and_duplicates_are_rejected() {
    // 0.1 A * 0.5 from 1 Ah lasts 20 h, with or without a default scale to fall back on.
    for default_scale in [None, Some(1.0)] {
        let r = simulate_power_tree(&scaled_battery(&[(" mcu ", 0.5)], default_scale)).unwrap();
        let bat = &r.batteries[0];
        assert!(rel_err(bat.avg_current_a[1], 0.05) <= 1.0e-12);
        assert!(rel_err(bat.charge_runtime_h.unwrap()[0], 20.0) <= 1.0e-12);
    }

    let errs =
        simulate_power_tree(&scaled_battery(&[(" mcu ", 0.5), ("mcu", 0.2)], None)).unwrap_err();
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!(errs[0].kind, ErrorKind::Invalid);
    assert_eq!(
        errs[0].path.as_deref(),
        Some("config.sources[0].battery.profile[0].load_scales.mcu")
    );
    assert!(errs[0].message.contains("more than once"));
}

/// Buck with a constant-current load beside an LDO with a constant-power load, plus `extra` small
/// loads with interval currents.
fn opposing_vout_tree(buck_vout: Range, ldo_vout: Range, extra: usize) -> PowerTreeConfig {
    let reg = |id: &str, kind, vout, efficiency| PowerRegulator {
        id: id.into(),
        upstream: "S".into(),
        kind: Some(kind),
        vout_v: Some(vout),
        max_current_a: Some(5.0),
        quiescent_current_a: Some(Range::Value(0.0)),
        dropout_v: Some(Range::Value(0.1)),
        efficiency,
        ..PowerRegulator::default()
    };
    let mut loads = vec![
        PowerLoad {
            id: "L_CC".into(),
            upstream: "BUCK".into(),
            current_a: Some(Range::Value(1.0)),
            ..PowerLoad::default()
        },
        PowerLoad {
            id: "L_CP".into(),
            upstream: "LDO".into(),
            power_w: Some(Range::Value(2.0)),
            ..PowerLoad::default()
        },
    ];
    loads.extend((0..extra).map(|k| PowerLoad {
        id: format!("X{k}"),
        upstream: "S".into(),
        current_a: Some(Range::Interval([0.001, 0.002])),
        ..PowerLoad::default()
    }));
    let eta = Some(Range::Value(1.0));
    PowerTreeConfig {
        sources: vec![PowerSource {
            id: "S".into(),
            voltage_v: Some(Range::Value(10.0)),
            max_current_a: Some(5.0),
            ..PowerSource::default()
        }],
        regulators: vec![
            reg("BUCK", RegulatorKind::Buck, buck_vout, eta),
            reg("LDO", RegulatorKind::Ldo, ldo_vout, None),
        ],
        loads,
        ambient_c: None,
    }
}

#[test]
fn grouped_corners_state_that_ranges_are_not_guaranteed_bounds() {
    let wide = Range::Interval([2.0, 4.0]);
    let note = |r: &PowerTreeResult| {
        let a = r
            .assumptions
            .iter()
            .find(|a| a.key == "interval_evaluation");
        a.unwrap().note.clone()
    };
    let worst = |extra: f64| 4.0 * 1.0 / 10.0 + 2.0 / 2.0 + extra * 0.002;

    // 2 + 6 = 8 intervals: every corner is tried, the mixed worst case is found.
    let exact = simulate_power_tree(&opposing_vout_tree(wide, wide, 6)).unwrap();
    assert_conserved(&exact);
    assert!(rel_err(exact.sources[0].current_a[1], worst(6.0)) <= 1.0e-12);
    assert!(exact.warnings.is_empty());
    assert!(!note(&exact).en.contains("not guaranteed"));

    // 2 + 7 = 9 intervals: grouped. The mixed corner is a legal input and draws more current than
    // the reported maximum, so the result must say that its ranges are not guaranteed.
    let grouped = simulate_power_tree(&opposing_vout_tree(wide, wide, 7)).unwrap();
    assert_conserved(&grouped);
    let mixed_cfg = opposing_vout_tree(Range::Value(4.0), Range::Value(2.0), 7);
    let mixed = simulate_power_tree(&mixed_cfg).unwrap();
    assert!(rel_err(mixed.sources[0].current_a[1], worst(7.0)) <= 1.0e-12);
    assert!(
        grouped.sources[0].current_a[1] < mixed.sources[0].current_a[1],
        "grouped corners now cover the mixed case; update the note"
    );
    let n = note(&grouped);
    assert!(n.tr.contains("garantili sınır değildir"), "{}", n.tr);
    assert!(n.en.contains("not guaranteed bounds"), "{}", n.en);
    assert_eq!(grouped.warnings.len(), 1);
    let w = &grouped.warnings[0];
    assert!(w.tr.contains("garantili sınır değildir"), "{}", w.tr);
    assert!(w.en.contains("not guaranteed bounds"), "{}", w.en);
}

#[test]
fn missing_inputs_cycles_limits_and_request_roundtrip() {
    // Empty config -> missing sources & loads
    let errs = simulate_power_tree(&PowerTreeConfig::default()).unwrap_err();
    assert!(errs.iter().all(|e| e.kind == ErrorKind::Invalid));
    assert!(errs.iter().any(|e| e.message.starts_with("eksik girdi")));

    // Missing regulator required fields
    let incomplete = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "S".into(),
            voltage_v: Some(Range::Value(5.0)),
            max_current_a: Some(1.0),
            ..PowerSource::default()
        }],
        regulators: vec![PowerRegulator {
            id: "R".into(),
            upstream: "S".into(),
            kind: Some(RegulatorKind::Buck),
            ..PowerRegulator::default()
        }],
        loads: vec![PowerLoad {
            id: "L".into(),
            upstream: "R".into(),
            ..PowerLoad::default()
        }],
        ambient_c: None,
    };
    let errs = simulate_power_tree(&incomplete).unwrap_err();
    let paths: Vec<&str> = errs.iter().filter_map(|e| e.path.as_deref()).collect();
    for p in [
        "config.regulators[0].vout_v",
        "config.regulators[0].max_current_a",
        "config.regulators[0].quiescent_current_a",
        "config.regulators[0].dropout_v",
        "config.regulators[0].efficiency",
        "config.loads[0].current_a_or_power_w",
    ] {
        assert!(paths.contains(&p), "missing {p} in {paths:?}");
    }
    assert!(errs.iter().all(|e| e.message.starts_with("eksik girdi")));

    // Cycle among regulators
    let cyclic = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "S".into(),
            voltage_v: Some(Range::Value(5.0)),
            max_current_a: Some(1.0),
            ..PowerSource::default()
        }],
        regulators: vec![
            PowerRegulator {
                id: "R1".into(),
                upstream: "R2".into(),
                kind: Some(RegulatorKind::Ldo),
                vout_v: Some(Range::Value(3.3)),
                max_current_a: Some(0.5),
                quiescent_current_a: Some(Range::Value(0.001)),
                dropout_v: Some(Range::Value(0.2)),
                ..PowerRegulator::default()
            },
            PowerRegulator {
                id: "R2".into(),
                upstream: "R1".into(),
                kind: Some(RegulatorKind::Ldo),
                vout_v: Some(Range::Value(2.5)),
                max_current_a: Some(0.5),
                quiescent_current_a: Some(Range::Value(0.001)),
                dropout_v: Some(Range::Value(0.2)),
                ..PowerRegulator::default()
            },
        ],
        loads: vec![PowerLoad {
            id: "L".into(),
            upstream: "S".into(),
            current_a: Some(Range::Value(0.1)),
            ..PowerLoad::default()
        }],
        ambient_c: None,
    };
    let cyc_errs = simulate_power_tree(&cyclic).unwrap_err();
    assert!(cyc_errs.iter().any(|e| e.message.contains("cycle")));

    // Node limit check
    let mut big = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "S".into(),
            voltage_v: Some(Range::Value(5.0)),
            max_current_a: Some(100.0),
            ..PowerSource::default()
        }],
        regulators: Vec::new(),
        loads: Vec::new(),
        ambient_c: None,
    };
    for k in 0..MAX_POWER_NODES {
        big.loads.push(PowerLoad {
            id: format!("L{k}"),
            upstream: "S".into(),
            current_a: Some(Range::Value(0.001)),
            ..PowerLoad::default()
        });
    }
    let lim_errs = simulate_power_tree(&big).unwrap_err();
    assert!(lim_errs
        .iter()
        .any(|e| e.message.contains("exceeding limit")));

    // JSON API handler round-trip + bad JSON
    assert_eq!(
        handle_power_tree_request("{").unwrap_err()[0].kind,
        ErrorKind::BadRequest
    );
    let body = json!({
        "config": {
            "sources": [{ "id": "S", "voltage_v": 5.0, "max_current_a": 1.0 }],
            "loads": [{ "id": "L", "upstream": "S", "current_a": 0.1 }]
        }
    })
    .to_string();
    let res = serde_json::to_value(handle_power_tree_request(&body).unwrap()).unwrap();
    assert_eq!(res["schema"], POWER_TREE_SIM_SCHEMA);
    assert_eq!(res["validation"]["tr"], "ölçümle doğrulanmadı");
    assert!((res["totals"]["load_power_w"][0].as_f64().unwrap() - 0.5).abs() <= 1.0e-12);
}
