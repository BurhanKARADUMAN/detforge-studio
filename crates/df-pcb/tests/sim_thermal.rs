//! Closed-form, conservation, DC-thermal fixed-point, interval, and input-contract checks for
//! `df_pcb::sim::thermal`. Pre-registered tolerances live in `.agent/pcb_sim/thermal_criteria.md`.

use df_core::ErrorKind;
use df_pcb::doc::DocCutout;
use df_pcb::sim::dc::{DcLoad, DcSource, Range};
use df_pcb::sim::thermal::{
    convection_reference_intervals, handle_thermal_request, simulate_thermal, BoardEdge,
    ThermalBoundary, ThermalConfig, ThermalDcNet, ThermalHeatSource, ThermalPart, ThermalRegion,
    ThermalResult, STEFAN_BOLTZMANN_W_M2K4,
};
use df_pcb::PcbDoc;
use serde_json::{json, Value};
use std::f64::consts::PI;

const SIGMA_20C: f64 = 5.8e7;
const T_CU_MM: f64 = 0.035;
const D_FR4_MM: f64 = 1.50;
const ALPHA_CU: f64 = 0.003_93;

/// Exact modified Bessel function `K_0(x) = integral_0^inf exp(-x cosh t) dt`.
fn bessel_k0(x: f64) -> f64 {
    let dt = 0.025;
    let mut sum = 0.5 * (-x).exp();
    let mut k = 1usize;
    loop {
        let arg = x * (k as f64 * dt).cosh();
        if arg > 45.0 {
            break;
        }
        sum += (-arg).exp();
        k += 1;
    }
    sum * dt
}

fn empty_board(w: f64, h: f64) -> PcbDoc {
    PcbDoc::new_empty("thermal-test", w, h, 2).unwrap()
}

fn base_cfg() -> ThermalConfig {
    ThermalConfig {
        ambient_c: Some(Range::Value(25.0)),
        convection_top_w_m2k: Some(Range::Value(10.0)),
        convection_bottom_w_m2k: Some(Range::Value(10.0)),
        emissivity_top: Some(Range::Value(0.0)),
        emissivity_bottom: Some(Range::Value(0.0)),
        copper_k_w_mk: Some(Range::Value(385.0)),
        dielectric_k_in_plane_w_mk: Some(Range::Value(0.8)),
        dielectric_k_through_w_mk: Some(Range::Value(0.3)),
        ..ThermalConfig::default()
    }
}

fn assert_energy_conserved(r: &ThermalResult, tol: f64) {
    for c in &r.cases {
        assert!(
            c.energy.balance_rel <= tol,
            "energy balance {}",
            c.energy.balance_rel
        );
        for dn in &c.dc_nets {
            assert!(
                dn.current_balance_rel <= 1e-8,
                "dc current {}",
                dn.current_balance_rel
            );
            assert!(
                dn.power_balance_rel <= 1e-6,
                "dc power {}",
                dn.power_balance_rel
            );
        }
    }
}

#[test]
fn uniform_plate_matches_p_over_ha_linear_and_two_layer() {
    let doc = empty_board(40.0, 30.0);
    let area_m2 = 40.0 * 30.0 * 1e-6;
    let power_w = 0.6;
    let patch = ThermalRegion::Rect {
        x0_mm: 0.0,
        y0_mm: 0.0,
        x1_mm: 40.0,
        y1_mm: 30.0,
    };

    // Symmetric two-sided heating: exact dT = P / ((h_t + h_b) A)
    let cfg_sym = ThermalConfig {
        heat_sources: vec![ThermalHeatSource {
            label: "uniform".into(),
            region: patch.clone(),
            layer: None,
            power_w: Some(Range::Value(power_w)),
        }],
        grid_pitch_mm: Some(2.0),
        ..base_cfg()
    };
    let r_sym = simulate_thermal(&doc, &cfg_sym).unwrap();
    assert_energy_conserved(&r_sym, 1e-8);
    let exact_dt = power_w / (20.0 * area_m2);
    assert!(((r_sym.mean_temp_c[0] - 25.0) / exact_dt - 1.0).abs() <= 1e-8);
    assert!(((r_sym.max_temp_c[0] - 25.0) / exact_dt - 1.0).abs() <= 1e-8);

    // Top-only heating with finite FR-4 through-plane resistance and unequal h_top / h_bot
    let (h_t, h_b, k_z) = (12.0, 8.0, 0.3);
    let cfg_top = ThermalConfig {
        convection_top_w_m2k: Some(Range::Value(h_t)),
        convection_bottom_w_m2k: Some(Range::Value(h_b)),
        dielectric_k_through_w_mk: Some(Range::Value(k_z)),
        heat_sources: vec![ThermalHeatSource {
            label: "top-only".into(),
            region: patch,
            layer: Some("F.Cu".into()),
            power_w: Some(Range::Value(power_w)),
        }],
        grid_pitch_mm: Some(2.0),
        ..base_cfg()
    };
    let r_top = simulate_thermal(&doc, &cfg_top).unwrap();
    assert_energy_conserved(&r_top, 1e-8);
    let q_flux = power_w / area_m2;
    let r_z = (D_FR4_MM * 1e-3) / k_z + (T_CU_MM * 1e-3) / 385.0;
    let g_z = 1.0 / r_z;
    let theta_top = q_flux / (h_t + (h_b * g_z) / (h_b + g_z));
    let theta_bot = theta_top * g_z / (h_b + g_z);
    let c = &r_top.cases[0];
    assert!(
        ((c.layers[0].mean_temp_c - 25.0) / theta_top - 1.0).abs() <= 1e-8,
        "top {} vs {}",
        c.layers[0].mean_temp_c - 25.0,
        theta_top
    );
    assert!(
        ((c.layers[1].mean_temp_c - 25.0) / theta_bot - 1.0).abs() <= 1e-8,
        "bot {} vs {}",
        c.layers[1].mean_temp_c - 25.0,
        theta_bot
    );
}

#[test]
fn uniform_plate_with_nonlinear_radiation_matches_exact_root() {
    let doc = empty_board(40.0, 30.0);
    let area_m2 = 40.0 * 30.0 * 1e-6;
    let power_w = 2.4;
    let (t_amb, h_sum, eps_sum) = (25.0, 16.0, 1.7);
    let q_flux = power_w / area_m2;
    let t_amb_k4 = (t_amb + 273.15_f64).powi(4);
    let mut exact_t = t_amb + q_flux / h_sum;
    for _ in 0..30 {
        let tk = exact_t + 273.15;
        let f = h_sum * (exact_t - t_amb)
            + eps_sum * STEFAN_BOLTZMANN_W_M2K4 * (tk.powi(4) - t_amb_k4)
            - q_flux;
        let df = h_sum + 4.0 * eps_sum * STEFAN_BOLTZMANN_W_M2K4 * tk.powi(3);
        exact_t -= f / df;
    }

    let cfg = ThermalConfig {
        convection_top_w_m2k: Some(Range::Value(8.0)),
        convection_bottom_w_m2k: Some(Range::Value(8.0)),
        emissivity_top: Some(Range::Value(0.85)),
        emissivity_bottom: Some(Range::Value(0.85)),
        heat_sources: vec![ThermalHeatSource {
            label: "uniform".into(),
            region: ThermalRegion::Rect {
                x0_mm: 0.0,
                y0_mm: 0.0,
                x1_mm: 40.0,
                y1_mm: 30.0,
            },
            layer: None,
            power_w: Some(Range::Value(power_w)),
        }],
        grid_pitch_mm: Some(2.0),
        ..base_cfg()
    };
    let r = simulate_thermal(&doc, &cfg).unwrap();
    assert_energy_conserved(&r, 1e-7);
    let rel = ((r.mean_temp_c[0] - t_amb) / (exact_t - t_amb) - 1.0).abs();
    assert!(rel <= 1e-7, "radiation rel error {rel:.3e}");
    assert!(r.cases[0].energy.rad_top_w > 0.0 && r.cases[0].energy.rad_bottom_w > 0.0);
    // Radiation must cool the board strictly below the convection-only temperature
    assert!(r.mean_temp_c[0] < t_amb + q_flux / h_sum - 10.0);
}

#[test]
fn fin_1d_cosh_matches_closed_form_with_and_without_copper() {
    let (l_mm, w_mm) = (60.0, 10.0);
    let (t_amb, t_base, h_conv, k_xy, k_cu) = (25.0, 85.0, 15.0, 1.0, 385.0);
    let bare = empty_board(l_mm, w_mm);

    let mut poured = bare.clone();
    let full_rect = vec![[0.0, 0.0], [l_mm, 0.0], [l_mm, w_mm], [0.0, w_mm]];
    poured.zones = serde_json::from_value(json!([
        {"id": "zf", "net": "GND", "layer": "F.Cu", "poly": full_rect, "fill": [full_rect]},
        {"id": "zb", "net": "GND", "layer": "B.Cu", "poly": full_rect, "fill": [full_rect]}
    ]))
    .unwrap();

    let check_fin = |doc: &PcbDoc, k_sheet_total: f64| -> f64 {
        let cfg = ThermalConfig {
            ambient_c: Some(Range::Value(t_amb)),
            convection_top_w_m2k: Some(Range::Value(h_conv)),
            convection_bottom_w_m2k: Some(Range::Value(h_conv)),
            copper_k_w_mk: Some(Range::Value(k_cu)),
            dielectric_k_in_plane_w_mk: Some(Range::Value(k_xy)),
            fixed_temperatures: vec![ThermalBoundary {
                label: "base".into(),
                region: ThermalRegion::Edge {
                    side: BoardEdge::Left,
                },
                layer: None,
                temperature_c: Some(t_base),
            }],
            grid_pitch_mm: Some(0.5),
            map_cells: Some(20_000),
            ..base_cfg()
        };
        let r = simulate_thermal(doc, &cfg).unwrap();
        assert_energy_conserved(&r, 1e-8);
        let m = ((2.0 * h_conv) / k_sheet_total).sqrt();
        let l_m = l_mm * 1e-3;
        let map = &r.maps[0];
        assert_eq!(map.nx, 120);
        let mid_j = map.ny / 2;
        let mut max_rel = 0.0f64;
        for i in 0..map.nx {
            let x_m = (map.x0_mm + (i as f64 + 0.5) * map.cell_x_mm) * 1e-3;
            let exact = t_amb + (t_base - t_amb) * (m * (l_m - x_m)).cosh() / (m * l_m).cosh();
            let got = map.temp_c[mid_j * map.nx + i].unwrap();
            max_rel = max_rel.max((got - exact).abs() / (t_base - t_amb));
        }
        assert!(max_rel <= 0.005, "1D fin max_rel {max_rel:.4e}");
        r.min_temp_c[0]
    };

    let k_bare = k_xy * (D_FR4_MM * 1e-3);
    let k_full = k_bare + 2.0 * k_cu * (T_CU_MM * 1e-3);
    let tip_bare = check_fin(&bare, k_bare);
    let tip_full = check_fin(&poured, k_full);
    assert!(
        tip_full > tip_bare + 10.0,
        "copper plane must raise fin tip temperature: bare {tip_bare} vs poured {tip_full}"
    );
}

#[test]
fn point_source_bessel_k0_matches_via_public_api() {
    let size_mm = 120.0;
    let doc = empty_board(size_mm, size_mm);
    let (t_amb, k_xy, h_conv, power_w) = (25.0, 3.0, 10.0, 0.5);
    let k_total = k_xy * (D_FR4_MM * 1e-3);
    let ld_m = (k_total / (2.0 * h_conv)).sqrt(); // 15.0 mm

    let cfg = ThermalConfig {
        ambient_c: Some(Range::Value(t_amb)),
        convection_top_w_m2k: Some(Range::Value(h_conv)),
        convection_bottom_w_m2k: Some(Range::Value(h_conv)),
        dielectric_k_in_plane_w_mk: Some(Range::Value(k_xy)),
        heat_sources: vec![ThermalHeatSource {
            label: "point".into(),
            region: ThermalRegion::Disc {
                center_mm: [60.0, 60.0],
                radius_mm: 0.5,
            },
            layer: Some("F.Cu".into()),
            power_w: Some(Range::Value(power_w)),
        }],
        grid_pitch_mm: Some(0.5),
        map_cells: Some(100_000),
        ..base_cfg()
    };
    let r = simulate_thermal(&doc, &cfg).unwrap();
    assert_energy_conserved(&r, 1e-8);
    assert_eq!(r.maps.len(), 2);
    let (mt, mb) = (&r.maps[0], &r.maps[1]);
    assert_eq!(mt.nx, 240);
    let mid_j = mt.ny / 2;
    let mut max_rel = 0.0f64;
    for r_mm in [4.0, 6.0, 9.0, 12.0, 15.0, 20.0] {
        // Exact cell center distance along +x from [60, 60]
        let i = ((60.0 + r_mm) / mt.cell_x_mm).floor() as usize;
        let cx = mt.x0_mm + (i as f64 + 0.5) * mt.cell_x_mm;
        let cy = mt.y0_mm + (mid_j as f64 + 0.5) * mt.cell_y_mm;
        let r_actual_m = (cx - 60.0).hypot(cy - 60.0) * 1e-3;
        let t_mean =
            0.5 * (mt.temp_c[mid_j * mt.nx + i].unwrap() + mb.temp_c[mid_j * mb.nx + i].unwrap());
        let exact_dt = power_w / (2.0 * PI * k_total) * bessel_k0(r_actual_m / ld_m);
        max_rel = max_rel.max(((t_mean - t_amb) / exact_dt - 1.0).abs());
    }
    assert!(max_rel <= 0.03, "Bessel K0 max_rel {max_rel:.4e}");
}

fn pad(num: &str, x: f64, y: f64, w: f64, h: f64) -> Value {
    json!({"num": num, "kind": "smd", "shape": "rect", "x": x, "y": y, "w": w, "h": h,
           "layers": ["F.Cu"]})
}

fn part_json(refdes: &str, fp: &str, x: f64, y: f64, side: &str, pad_nets: Value) -> Value {
    json!({"id": format!("p-{refdes}"), "refdes": refdes, "footprint_ref": fp, "x": x, "y": y,
           "rot": 0.0, "side": side, "pad_nets": pad_nets})
}

fn custom_board(
    w: f64,
    h: f64,
    footprints: Value,
    parts: Value,
    tracks: Value,
    vias: Value,
    zones: Value,
) -> PcbDoc {
    let empty = empty_board(w, h);
    let mut v = serde_json::to_value(&empty).unwrap();
    v["nets"] = json!([{"id": "n1", "name": "N"}]);
    v["footprints"] = footprints;
    v["parts"] = parts;
    v["tracks"] = tracks;
    v["vias"] = vias;
    v["zones"] = zones;
    PcbDoc::from_json(&v.to_string()).unwrap()
}

#[test]
fn thermal_vias_and_copper_pour_lower_hot_spot_temperature() {
    let fp = json!({
        "PKG": {
            "name": "PKG",
            "courtyard": {"min_x": -2.5, "min_y": -2.5, "max_x": 2.5, "max_y": 2.5},
            "pads": [pad("1", 0.0, 0.0, 1.0, 1.0)]
        }
    });
    let parts = json!([part_json("U1", "PKG", 20.0, 15.0, "top", json!({"1": "N"}))]);
    let bare = custom_board(
        40.0,
        30.0,
        fp.clone(),
        parts.clone(),
        json!([]),
        json!([]),
        json!([]),
    );

    let mut via_list = Vec::new();
    for dy in [-1.5, 0.0, 1.5] {
        for dx in [-1.5, 0.0, 1.5] {
            via_list.push(json!({
                "id": format!("v_{}_{}", (dx * 10.0) as i32, (dy * 10.0) as i32),
                "net": "N", "x": 20.0 + dx, "y": 15.0 + dy,
                "drill": 0.3, "dia": 0.6, "from": "F.Cu", "to": "B.Cu"
            }));
        }
    }
    let with_vias = custom_board(
        40.0,
        30.0,
        fp.clone(),
        parts.clone(),
        json!([]),
        json!(via_list),
        json!([]),
    );
    let pour = vec![[2.0, 2.0], [38.0, 2.0], [38.0, 28.0], [2.0, 28.0]];
    let with_vias_and_pour = custom_board(
        40.0,
        30.0,
        fp,
        parts,
        json!([]),
        json!(via_list),
        json!([
            {"id": "z1", "net": "N", "layer": "F.Cu", "poly": pour, "fill": [pour]},
            {"id": "z2", "net": "N", "layer": "B.Cu", "poly": pour, "fill": [pour]}
        ]),
    );

    let cfg = ThermalConfig {
        convection_top_w_m2k: Some(Range::Value(5.0)),
        convection_bottom_w_m2k: Some(Range::Value(15.0)),
        emissivity_top: Some(Range::Value(0.8)),
        emissivity_bottom: Some(Range::Value(0.8)),
        via_plating_mm: Some(Range::Value(0.025)),
        parts: vec![ThermalPart {
            refdes: "U1".into(),
            power_w: Some(Range::Value(0.5)),
            theta_jb_k_w: Some(Range::Value(20.0)),
        }],
        grid_pitch_mm: Some(0.5),
        ..base_cfg()
    };

    let r_bare = simulate_thermal(&bare, &cfg).unwrap();
    let r_vias = simulate_thermal(&with_vias, &cfg).unwrap();
    let r_pour = simulate_thermal(&with_vias_and_pour, &cfg).unwrap();
    for r in [&r_bare, &r_vias, &r_pour] {
        assert_energy_conserved(r, 1e-7);
    }

    let dt_z_bare = r_bare.cases[0].layers[0].max_temp_c - r_bare.cases[0].layers[1].max_temp_c;
    let dt_z_vias = r_vias.cases[0].layers[0].max_temp_c - r_vias.cases[0].layers[1].max_temp_c;
    assert!(
        dt_z_vias < dt_z_bare,
        "vias must lower top-to-bottom dT: {dt_z_vias} vs {dt_z_bare}"
    );
    assert!(r_vias.parts[0].board_temp_c[0] < r_bare.parts[0].board_temp_c[0]);
    assert!(r_pour.parts[0].board_temp_c[0] < r_vias.parts[0].board_temp_c[0]);
    assert!(r_pour.cases[0].layers[0].copper_coverage_frac > 0.7);
    // Junction temperature = board_temp + P * theta_JB
    let j = r_pour.parts[0].junction_temp_c.unwrap()[0];
    let b = r_pour.parts[0].board_temp_c[0];
    assert!((j - (b + 0.5 * 20.0)).abs() <= 1e-9);
}

/// Self-heating strip board: `10.4 mm x 5.0 mm`, pads `0.2 mm` wide at both ends, `10.0 mm` copper
/// gap carrying current `I`. Exact 2-layer self-heating fixed point:
/// `T_top* - T_amb = I^2 R_20 [1 + alpha (T_amb - 20)] / (G_eff - alpha I^2 R_20)`.
fn self_heating_strip() -> PcbDoc {
    let rect = vec![[0.0, 0.0], [10.4, 0.0], [10.4, 5.0], [0.0, 5.0]];
    custom_board(
        10.4,
        5.0,
        json!({"P": {"name": "P", "pads": [pad("1", 0.0, 0.0, 0.2, 5.0)]}}),
        json!([
            part_json("A", "P", 0.1, 2.5, "top", json!({"1": "N"})),
            part_json("B", "P", 10.3, 2.5, "top", json!({"1": "N"}))
        ]),
        json!([]),
        json!([]),
        json!([{"id": "z1", "net": "N", "layer": "F.Cu", "poly": rect, "fill": [rect]}]),
    )
}

#[test]
fn coupled_dc_thermal_matches_closed_form_self_heating_fixed_point() {
    let doc = self_heating_strip();
    let (t_amb, h_conv, k_z, current_a) = (25.0, 15.0, 2.0, 10.0);
    let area_m2 = 10.4 * 5.0 * 1e-6;
    let r20 = 10.0 / (SIGMA_20C * 5.0 * T_CU_MM * 1e-3);
    let p20 = current_a * current_a * r20;
    let g_z = 1.0 / ((D_FR4_MM * 1e-3) / k_z + (T_CU_MM * 1e-3) / 385.0);
    let g_eff = area_m2 * (h_conv + (h_conv * g_z) / (h_conv + g_z));
    let exact_dt_coupled = p20 * (1.0 + ALPHA_CU * (t_amb - 20.0)) / (g_eff - ALPHA_CU * p20);
    let exact_dt_uncoupled = p20 * (1.0 + ALPHA_CU * (t_amb - 20.0)) / g_eff;

    let cfg = ThermalConfig {
        ambient_c: Some(Range::Value(t_amb)),
        convection_top_w_m2k: Some(Range::Value(h_conv)),
        convection_bottom_w_m2k: Some(Range::Value(h_conv)),
        dielectric_k_through_w_mk: Some(Range::Value(k_z)),
        dc_nets: vec![ThermalDcNet {
            net: "N".into(),
            sources: vec![DcSource {
                pad: "A.1".into(),
                voltage_v: Some(0.0),
            }],
            loads: vec![DcLoad {
                pad: "B.1".into(),
                current_a: Some(Range::Value(current_a)),
            }],
            grid_pitch_mm: Some(0.1),
        }],
        grid_pitch_mm: Some(0.5),
        ..base_cfg()
    };
    let r = simulate_thermal(&doc, &cfg).unwrap();
    assert_energy_conserved(&r, 1e-7);
    let c = &r.cases[0];
    assert!(c.coupling_iterations >= 2, "must iterate to fixed point");
    assert!(
        c.coupling_delta_t_c <= 1e-4,
        "residual {}",
        c.coupling_delta_t_c
    );

    let got_dt = c.layers[0].mean_temp_c - t_amb;
    let rel = (got_dt / exact_dt_coupled - 1.0).abs();
    assert!(
        rel <= 0.01,
        "coupled self-heating dT {got_dt:.3} K vs exact {exact_dt_coupled:.3} K (rel {rel:.3e})"
    );
    // Thermal feedback must significantly raise T above the uncoupled T(T_amb) estimate
    assert!(got_dt > exact_dt_uncoupled + 15.0);

    // Thermal runaway: alpha * I^2 * R_20 > G_eff has no steady fixed point -> Engine error
    let mut runaway_cfg = cfg;
    runaway_cfg.dc_nets[0].loads[0].current_a = Some(Range::Value(25.0));
    let err = simulate_thermal(&doc, &runaway_cfg).unwrap_err();
    assert_eq!(err[0].kind, ErrorKind::Engine, "{err:?}");
}

#[test]
fn component_heating_feeds_back_into_coupled_dc_drop() {
    let doc = custom_board(
        40.0,
        30.0,
        json!({
            "P": {"name": "P", "pads": [pad("1", 0.0, 0.0, 1.0, 0.5)]},
            "H": {
                "name": "H",
                "courtyard": {"min_x": -3.0, "min_y": -3.0, "max_x": 3.0, "max_y": 3.0},
                "pads": []
            }
        }),
        json!([
            part_json("A", "P", 10.0, 15.0, "top", json!({"1": "N"})),
            part_json("B", "P", 30.0, 15.0, "top", json!({"1": "N"})),
            part_json("H1", "H", 20.0, 15.0, "top", json!({}))
        ]),
        json!([{"id": "t1", "net": "N", "layer": "F.Cu", "width": 0.5, "a": [10.0, 15.0], "b": [30.0, 15.0]}]),
        json!([]),
        json!([]),
    );
    let make_cfg = |p_w: f64| ThermalConfig {
        parts: vec![ThermalPart {
            refdes: "H1".into(),
            power_w: Some(Range::Value(p_w)),
            theta_jb_k_w: None,
        }],
        dc_nets: vec![ThermalDcNet {
            net: "N".into(),
            sources: vec![DcSource {
                pad: "A.1".into(),
                voltage_v: Some(0.0),
            }],
            loads: vec![DcLoad {
                pad: "B.1".into(),
                current_a: Some(Range::Value(1.0)),
            }],
            grid_pitch_mm: Some(0.1),
        }],
        grid_pitch_mm: Some(1.0),
        ..base_cfg()
    };
    let cold = simulate_thermal(&doc, &make_cfg(0.0)).unwrap();
    let warm = simulate_thermal(&doc, &make_cfg(1.0)).unwrap();
    assert_energy_conserved(&cold, 1e-7);
    assert_energy_conserved(&warm, 1e-7);
    assert!(warm.cases[0].coupling_delta_t_c <= 1e-4);
    assert!(warm.dc_nets[0].load_drop_mv[0][0] > cold.dc_nets[0].load_drop_mv[0][0] * 1.15);
    assert!(warm.dc_nets[0].copper_power_w[0] > cold.dc_nets[0].copper_power_w[0] * 1.15);
}

#[test]
fn intervals_bound_interior_values_and_scalar_h_warns() {
    let refs = convection_reference_intervals();
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].h_w_m2k, [2.0, 25.0]);
    assert_eq!(refs[1].h_w_m2k, [25.0, 250.0]);

    let doc = empty_board(40.0, 30.0);
    let patch = ThermalRegion::Disc {
        center_mm: [20.0, 15.0],
        radius_mm: 3.0,
    };
    let wide = ThermalConfig {
        ambient_c: Some(Range::Interval([20.0, 30.0])),
        convection_top_w_m2k: Some(Range::Interval([5.0, 15.0])),
        convection_bottom_w_m2k: Some(Range::Interval([5.0, 15.0])),
        emissivity_top: Some(Range::Interval([0.7, 0.9])),
        emissivity_bottom: Some(Range::Interval([0.7, 0.9])),
        copper_k_w_mk: Some(Range::Interval([360.0, 400.0])),
        heat_sources: vec![ThermalHeatSource {
            label: "src".into(),
            region: patch.clone(),
            layer: Some("F.Cu".into()),
            power_w: Some(Range::Interval([0.3, 0.7])),
        }],
        grid_pitch_mm: Some(1.0),
        ..base_cfg()
    };
    let mid = ThermalConfig {
        ambient_c: Some(Range::Value(25.0)),
        convection_top_w_m2k: Some(Range::Value(10.0)),
        convection_bottom_w_m2k: Some(Range::Value(10.0)),
        emissivity_top: Some(Range::Value(0.8)),
        emissivity_bottom: Some(Range::Value(0.8)),
        copper_k_w_mk: Some(Range::Value(380.0)),
        heat_sources: vec![ThermalHeatSource {
            label: "src".into(),
            region: patch,
            layer: Some("F.Cu".into()),
            power_w: Some(Range::Value(0.5)),
        }],
        grid_pitch_mm: Some(1.0),
        ..base_cfg()
    };
    let r_wide = simulate_thermal(&doc, &wide).unwrap();
    let r_mid = simulate_thermal(&doc, &mid).unwrap();
    assert_eq!(r_wide.cases.len(), 4);
    assert!(
        r_wide.max_temp_c[0] < r_mid.max_temp_c[0] && r_mid.max_temp_c[0] < r_wide.max_temp_c[1]
    );
    // Interval h -> no scalar-h warning; scalar h -> warning present
    assert!(!r_wide
        .warnings
        .iter()
        .any(|w| w.en.contains("single number")));
    assert!(r_mid
        .warnings
        .iter()
        .any(|w| w.en.contains("single number")));
}

#[test]
fn builtin_tia_carrier_coupled_thermal_and_probes() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let cfg = ThermalConfig {
        ambient_c: Some(Range::Interval([22.0, 26.0])),
        convection_top_w_m2k: Some(Range::Interval([5.0, 12.0])),
        convection_bottom_w_m2k: Some(Range::Interval([5.0, 12.0])),
        emissivity_top: Some(Range::Interval([0.8, 0.9])),
        emissivity_bottom: Some(Range::Interval([0.8, 0.9])),
        copper_k_w_mk: Some(Range::Value(385.0)),
        dielectric_k_in_plane_w_mk: Some(Range::Value(0.8)),
        dielectric_k_through_w_mk: Some(Range::Value(0.3)),
        via_plating_mm: Some(Range::Interval([0.020, 0.025])),
        parts: vec![ThermalPart {
            refdes: "X_TIA".into(),
            power_w: Some(Range::Interval([0.15, 0.25])),
            theta_jb_k_w: Some(Range::Value(35.0)),
        }],
        dc_nets: vec![
            ThermalDcNet {
                net: "VCC".into(),
                sources: vec![DcSource {
                    pad: "C_DEC.1".into(),
                    voltage_v: Some(5.0),
                }],
                loads: vec![DcLoad {
                    pad: "X_TIA.VCC".into(),
                    current_a: Some(Range::Interval([0.03, 0.05])),
                }],
                grid_pitch_mm: None,
            },
            ThermalDcNet {
                net: "GND".into(),
                sources: vec![DcSource {
                    pad: "J_BIAS.-".into(),
                    voltage_v: Some(0.0),
                }],
                loads: vec![DcLoad {
                    pad: "X_TIA.VEE".into(),
                    current_a: Some(Range::Interval([-0.05, -0.03])),
                }],
                grid_pitch_mm: None,
            },
        ],
        probe_pads: vec!["D_SIPM.K".into(), "D_SIPM.A".into()],
        map_cells: Some(2000),
        ..ThermalConfig::default()
    };
    let r = simulate_thermal(&doc, &cfg).unwrap();
    assert_energy_conserved(&r, 1e-7);
    assert_eq!(r.validation.tr, "ölçümle doğrulanmadı");
    assert!(r.mesh.memory_estimate_mb <= 500.0);
    assert!(r.mesh.coarse_grid_change_rel.is_some());
    assert_eq!(r.dc_nets.len(), 2);
    assert_eq!(r.probes.len(), 2);
    assert_eq!(r.maps.len(), 2);

    let tia = r.parts.iter().find(|p| p.refdes == "X_TIA").unwrap();
    let sipm = r.parts.iter().find(|p| p.refdes == "D_SIPM").unwrap();
    assert!(tia.board_temp_c[1] > sipm.board_temp_c[1]);
    assert!(sipm.board_temp_c[0] > 22.0);
    assert!(tia.junction_temp_c.unwrap()[1] > tia.board_temp_c[1]);
    for c in &r.cases {
        assert!(c.coupling_iterations >= 2);
        assert!(c.coupling_delta_t_c <= 1e-4);
    }
    let last = r.cases.last().unwrap();
    for (m, l) in r.maps.iter().zip(&last.layers) {
        assert!(m.nx * m.ny <= 2000);
        let w: f64 = m.heat_w.iter().flatten().map(|&p| f64::from(p)).sum();
        assert!((w - l.heat_w).abs() <= 1e-3 * l.heat_w.max(1e-12));
    }
}

#[test]
fn missing_inputs_and_invalid_requests_are_rejected() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let full = ThermalConfig {
        via_plating_mm: Some(Range::Value(0.025)),
        parts: vec![ThermalPart {
            refdes: "X_TIA".into(),
            power_w: Some(Range::Value(0.2)),
            theta_jb_k_w: None,
        }],
        fixed_temperatures: vec![ThermalBoundary {
            label: "clamp".into(),
            region: ThermalRegion::Edge {
                side: BoardEdge::Left,
            },
            layer: None,
            temperature_c: Some(25.0),
        }],
        ..base_cfg()
    };
    let cut = |f: &dyn Fn(&mut ThermalConfig)| {
        let mut c = full.clone();
        f(&mut c);
        simulate_thermal(&doc, &c).unwrap_err()
    };
    let missing_cases = [
        (cut(&|c| c.ambient_c = None), "config.ambient_c"),
        (
            cut(&|c| c.convection_top_w_m2k = None),
            "config.convection_top_w_m2k",
        ),
        (
            cut(&|c| c.convection_bottom_w_m2k = None),
            "config.convection_bottom_w_m2k",
        ),
        (cut(&|c| c.emissivity_top = None), "config.emissivity_top"),
        (
            cut(&|c| c.emissivity_bottom = None),
            "config.emissivity_bottom",
        ),
        (cut(&|c| c.copper_k_w_mk = None), "config.copper_k_w_mk"),
        (
            cut(&|c| c.dielectric_k_in_plane_w_mk = None),
            "config.dielectric_k_in_plane_w_mk",
        ),
        (
            cut(&|c| c.dielectric_k_through_w_mk = None),
            "config.dielectric_k_through_w_mk",
        ),
        (cut(&|c| c.via_plating_mm = None), "config.via_plating_mm"),
        (
            cut(&|c| c.parts[0].power_w = None),
            "config.parts[0].power_w",
        ),
        (
            cut(&|c| c.fixed_temperatures[0].temperature_c = None),
            "config.fixed_temperatures[0].temperature_c",
        ),
    ];
    for (issues, path) in missing_cases {
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].path.as_deref(), Some(path));
        assert!(issues[0]
            .message
            .starts_with(&format!("eksik girdi: {path}")));
    }

    // No heat sinks at all
    let mut no_sink = base_cfg();
    no_sink.convection_top_w_m2k = Some(Range::Value(0.0));
    no_sink.convection_bottom_w_m2k = Some(Range::Value(0.0));
    let no_sink_err = simulate_thermal(&empty_board(20.0, 20.0), &no_sink).unwrap_err();
    assert!(no_sink_err[0].message.contains("heat sink"));

    // Unknown part, unknown probe pad, and oversized grid
    assert!(cut(&|c| c.parts[0].refdes = "NO_SUCH".into())[0]
        .message
        .contains("not found"));
    assert!(cut(&|c| c.probe_pads = vec!["NO_SUCH.1".into()])[0]
        .message
        .contains("not found"));
    let huge_err = simulate_thermal(
        &empty_board(200.0, 200.0),
        &ThermalConfig {
            grid_pitch_mm: Some(0.2),
            ..base_cfg()
        },
    )
    .unwrap_err();
    assert!(huge_err[0].message.contains("limit"));

    // Request body JSON round-trip
    let body = json!({"doc": doc, "config": full}).to_string();
    let v = serde_json::to_value(handle_thermal_request(&body).unwrap()).unwrap();
    assert_eq!(v["schema"], "detforge.pcb-sim-thermal/v1");
    assert_eq!(v["validation"]["tr"], "ölçümle doğrulanmadı");
    assert_eq!(
        handle_thermal_request("{").unwrap_err()[0].kind,
        ErrorKind::BadRequest
    );
    let no_cfg = json!({"doc": doc}).to_string();
    let errs = handle_thermal_request(&no_cfg).unwrap_err();
    assert!(errs.iter().all(|e| e.kind == ErrorKind::Invalid));
    assert!(errs[0].message.starts_with("eksik girdi"));
}

#[test]
fn powered_part_without_any_geometry_is_a_missing_input() {
    let doc = custom_board(
        40.0,
        30.0,
        json!({"H": {"name": "H", "pads": []}}),
        json!([part_json("H1", "H", 20.0, 15.0, "top", json!({}))]),
        json!([]),
        json!([]),
        json!([]),
    );
    let cfg = ThermalConfig {
        parts: vec![ThermalPart {
            refdes: "H1".into(),
            power_w: Some(Range::Value(0.2)),
            theta_jb_k_w: None,
        }],
        ..base_cfg()
    };
    let err = simulate_thermal(&doc, &cfg).unwrap_err();
    assert_eq!(err[0].path.as_deref(), Some("footprints.H.courtyard"));
    assert!(err[0].message.starts_with("eksik girdi"));
    // Unpowered, the same part is harmless and reports no invented area
    let r = simulate_thermal(&doc, &base_cfg()).unwrap();
    assert_eq!(r.parts[0].package_area_mm2, 0.0);
}

#[test]
fn intervals_contain_inner_values_with_a_clamp_colder_than_ambient() {
    // The board sits below ambient, so a larger h warms it: both ends of h must be solved.
    let doc = empty_board(60.0, 10.0);
    let cfg = |h: Range| ThermalConfig {
        convection_top_w_m2k: Some(h),
        convection_bottom_w_m2k: Some(h),
        fixed_temperatures: vec![ThermalBoundary {
            label: "cold".into(),
            region: ThermalRegion::Edge {
                side: BoardEdge::Left,
            },
            layer: None,
            temperature_c: Some(-10.0),
        }],
        heat_sources: vec![ThermalHeatSource {
            label: "src".into(),
            region: ThermalRegion::Disc {
                center_mm: [50.0, 5.0],
                radius_mm: 2.0,
            },
            layer: None,
            power_w: Some(Range::Interval([0.0, 0.01])),
        }],
        grid_pitch_mm: Some(1.0),
        ..base_cfg()
    };
    let wide = simulate_thermal(&doc, &cfg(Range::Interval([2.0, 25.0]))).unwrap();
    for h in [2.0, 7.0, 25.0] {
        let r = simulate_thermal(&doc, &cfg(Range::Value(h))).unwrap();
        for (w, n) in [
            (wide.min_temp_c, r.min_temp_c),
            (wide.mean_temp_c, r.mean_temp_c),
            (wide.max_temp_c, r.max_temp_c),
        ] {
            assert!(
                w[0] <= n[0] + 1e-9 && n[1] <= w[1] + 1e-9,
                "h {h}: {n:?} outside {w:?}"
            );
        }
    }
}

#[test]
fn dc_copper_over_a_wide_cutout_is_an_error_not_a_better_conductor() {
    // No board temperature exists in the middle of the hole, so the track there has none either.
    let mut doc = custom_board(
        40.0,
        30.0,
        json!({"P": {"name": "P", "pads": [pad("1", 0.0, 0.0, 1.0, 0.5)]}}),
        json!([
            part_json("A", "P", 10.0, 15.0, "top", json!({"1": "N"})),
            part_json("B", "P", 30.0, 15.0, "top", json!({"1": "N"}))
        ]),
        json!([{"id": "t1", "net": "N", "layer": "F.Cu", "width": 0.5, "a": [10.0, 15.0], "b": [30.0, 15.0]}]),
        json!([]),
        json!([]),
    );
    let cfg = ThermalConfig {
        dc_nets: vec![ThermalDcNet {
            net: "N".into(),
            sources: vec![DcSource {
                pad: "A.1".into(),
                voltage_v: Some(0.0),
            }],
            loads: vec![DcLoad {
                pad: "B.1".into(),
                current_a: Some(Range::Value(0.5)),
            }],
            grid_pitch_mm: Some(0.1),
        }],
        grid_pitch_mm: Some(0.5),
        ..base_cfg()
    };
    let whole = simulate_thermal(&doc, &cfg).unwrap();
    doc.board.cutouts = vec![DocCutout::hole("h1", [20.0, 15.0], 16.0, false)];
    let err = match simulate_thermal(&doc, &cfg) {
        Err(e) => e,
        Ok(r) => panic!(
            "track across a 16 mm hole accepted: drop {:?} mV, {:?} mV on the whole board",
            r.dc_nets[0].load_drop_mv, whole.dc_nets[0].load_drop_mv
        ),
    };
    assert_eq!(err[0].path.as_deref(), Some("config.dc_nets[0].net"));
    assert!(err[0].message.contains("temperature"), "{err:?}");
}

#[test]
fn interval_thermal_returns_distinct_coldest_and_hottest_maps() {
    let doc = empty_board(30.0, 20.0);
    let patch = ThermalRegion::Disc {
        center_mm: [15.0, 10.0],
        radius_mm: 2.5,
    };
    let interval_cfg = ThermalConfig {
        ambient_c: Some(Range::Interval([22.0, 26.0])),
        convection_top_w_m2k: Some(Range::Interval([2.0, 25.0])),
        convection_bottom_w_m2k: Some(Range::Interval([2.0, 25.0])),
        heat_sources: vec![ThermalHeatSource {
            label: "src".into(),
            region: patch.clone(),
            layer: Some("F.Cu".into()),
            power_w: Some(Range::Interval([0.2, 0.4])),
        }],
        grid_pitch_mm: Some(1.0),
        map_cells: Some(2000),
        ..base_cfg()
    };
    let r = simulate_thermal(&doc, &interval_cfg).unwrap();
    assert_ne!(r.hottest_case_index, r.coldest_case_index);
    assert_eq!(r.cases[r.hottest_case_index].convection_top_w_m2k, 2.0);
    assert_eq!(r.cases[r.coldest_case_index].convection_top_w_m2k, 25.0);
    assert_eq!(r.maps.len(), 2);
    assert_eq!(r.coldest_maps.len(), 2);
    let hot_max = r.maps[0]
        .temp_c
        .iter()
        .flatten()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let cold_max = r.coldest_maps[0]
        .temp_c
        .iter()
        .flatten()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(cold_max < hot_max - 15.0, "{cold_max} vs {hot_max}");
    assert!(
        (hot_max - r.cases[r.hottest_case_index].layers[0].max_temp_c).abs() <= 1e-6,
        "{hot_max} vs {}",
        r.cases[r.hottest_case_index].layers[0].max_temp_c
    );
    assert!(
        (cold_max - r.cases[r.coldest_case_index].layers[0].max_temp_c).abs() <= 1e-6,
        "{cold_max} vs {}",
        r.cases[r.coldest_case_index].layers[0].max_temp_c
    );

    // Single-point solve has one case and no separate coldest_maps.
    let single_cfg = ThermalConfig {
        heat_sources: vec![ThermalHeatSource {
            label: "src".into(),
            region: patch,
            layer: Some("F.Cu".into()),
            power_w: Some(Range::Value(0.3)),
        }],
        grid_pitch_mm: Some(1.0),
        map_cells: Some(2000),
        ..base_cfg()
    };
    let rs = simulate_thermal(&doc, &single_cfg).unwrap();
    assert_eq!(rs.hottest_case_index, rs.coldest_case_index);
    assert_eq!(rs.maps.len(), 2);
    assert!(rs.coldest_maps.is_empty());
}
