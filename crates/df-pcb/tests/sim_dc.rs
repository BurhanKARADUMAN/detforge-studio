//! Closed-form, conservation, and input checks of the DC voltage-drop solver. The annulus, corner,
//! grid-convergence, and memory checks are in `src/sim/dc_grid.rs`.

use df_core::ErrorKind;
use df_pcb::sim::dc::{
    handle_dc_request, simulate_dc, DcConfig, DcLoad, DcResult, DcSource, Range,
};
use df_pcb::{PcbDoc, ZoneFillConfig};
use serde_json::{json, Value};
use std::f64::consts::PI;

const SIGMA_20C: f64 = 5.8e7;
const T_CU_MM: f64 = 0.035;

fn pad(num: &str, x: f64, y: f64, w: f64, h: f64) -> Value {
    json!({"num": num, "kind": "smd", "shape": "rect", "x": x, "y": y, "w": w, "h": h,
           "layers": ["F.Cu"]})
}

fn part(refdes: &str, fp: &str, x: f64, y: f64, rot: f64, side: &str) -> Value {
    json!({"id": format!("p-{refdes}"), "refdes": refdes, "footprint_ref": fp, "x": x, "y": y,
           "rot": rot, "side": side, "pad_nets": {"1": "N"}})
}

fn board(footprints: Value, parts: Value, tracks: Value, vias: Value, zones: Value) -> PcbDoc {
    let empty = PcbDoc::new_empty("dc", 40.0, 30.0, 2).unwrap();
    let mut v = serde_json::to_value(&empty).unwrap();
    v["nets"] = json!([{"id": "n1", "name": "N"}]);
    v["footprints"] = footprints;
    v["parts"] = parts;
    v["tracks"] = tracks;
    v["vias"] = vias;
    v["zones"] = zones;
    PcbDoc::from_json(&v.to_string()).unwrap()
}

/// Track of width `w` and pad-to-pad gap `gap`, turned by `deg`; the pads are as wide as the track.
fn strip(w: f64, gap: f64, deg: f64) -> PcbDoc {
    let (s, c) = deg.to_radians().sin_cos();
    let half = 0.5 * (gap + 1.0);
    let at = |d: f64| [20.013 + d * c, 15.007 + d * s];
    let (a, b) = (at(-half), at(half));
    board(
        json!({"P": {"name": "P", "pads": [pad("1", 0.0, 0.0, 1.0, w)]}}),
        json!([
            part("A", "P", a[0], a[1], deg, "top"),
            part("B", "P", b[0], b[1], deg, "top")
        ]),
        json!([{"id": "t1", "net": "N", "layer": "F.Cu", "width": w, "a": a, "b": b}]),
        json!([]),
        json!([]),
    )
}

/// Pads A (top) and B (bottom) on top of each other, joined by vias at the given x offsets.
fn stacked(via_x: &[f64]) -> PcbDoc {
    let vias: Vec<Value> = via_x
        .iter()
        .enumerate()
        .map(|(i, x)| {
            json!({"id": format!("v{i}"), "net": "N", "x": 20.0 + x, "y": 15.0, "drill": 0.3,
                   "dia": 0.6, "from": "F.Cu", "to": "B.Cu"})
        })
        .collect();
    board(
        json!({"P": {"name": "P", "pads": [pad("1", 0.0, 0.0, 4.0, 2.0)]}}),
        json!([
            part("A", "P", 20.0, 15.0, 0.0, "top"),
            part("B", "P", 20.0, 15.0, 0.0, "bottom")
        ]),
        json!([]),
        json!(vias),
        json!([]),
    )
}

fn config(source: &str, loads: &[(&str, Range)], t: Range) -> DcConfig {
    DcConfig {
        net: "N".into(),
        sources: vec![DcSource {
            pad: source.into(),
            voltage_v: Some(0.0),
        }],
        loads: loads
            .iter()
            .map(|(p, i)| DcLoad {
                pad: (*p).into(),
                current_a: Some(*i),
            })
            .collect(),
        temperature_c: Some(t),
        via_plating_mm: Some(Range::Value(0.025)),
        ..DcConfig::default()
    }
}

fn a_to_b(doc: &PcbDoc, t: f64) -> DcResult {
    let cfg = config("A.1", &[("B.1", Range::Value(2.0))], Range::Value(t));
    simulate_dc(doc, &cfg).unwrap()
}

/// Ohms from a 2 A run.
fn ohm(r: &DcResult) -> f64 {
    r.loads[0].drop_mv[1] * 1e-3 / 2.0
}

fn assert_conserved(r: &DcResult) {
    for c in &r.cases {
        assert!(c.current_balance_rel <= 1e-8, "{}", c.current_balance_rel);
        assert!(c.power_balance_rel <= 1e-6, "{}", c.power_balance_rel);
    }
}

fn strip_ohm(w: f64, gap: f64) -> f64 {
    gap / (SIGMA_20C * w * T_CU_MM * 1e-3)
}

#[test]
fn straight_track_matches_rho_l_over_wt() {
    let r = a_to_b(&strip(0.5, 12.0, 0.0), 20.0);
    let err = ohm(&r) / strip_ohm(0.5, 12.0) - 1.0;
    println!("straight track error {err:.2e}");
    assert!(err.abs() <= 0.005, "{err}");
    let j = r.cases[0].layers[0].p99_density_a_mm2;
    assert!((j / (2.0 / (0.5 * T_CU_MM)) - 1.0).abs() <= 0.01, "{j}");
    assert_conserved(&r);
}

#[test]
fn oblique_track_matches_rho_l_over_wt() {
    let r = a_to_b(&strip(0.5, 12.0, 30.0), 20.0);
    let err = ohm(&r) / strip_ohm(0.5, 12.0) - 1.0;
    println!("30 degree track error {err:.2e}");
    assert!(err.abs() <= 0.02, "{err}");
    assert_conserved(&r);
}

#[test]
fn resistance_follows_the_copper_temperature_coefficient() {
    let doc = strip(0.5, 12.0, 0.0);
    let ratio = ohm(&a_to_b(&doc, 85.0)) / ohm(&a_to_b(&doc, 20.0));
    let exact = 1.0 + 0.003_93 * 65.0;
    assert!((ratio / exact - 1.0).abs() <= 1e-9, "{ratio} {exact}");
}

#[test]
fn single_and_parallel_vias_match_the_barrel_formula() {
    let doc = stacked(&[-1.0]);
    let cu: Vec<_> = df_pcb::copper_layer_spans(&doc.board.stackup.to_stackup_config(None));
    let mid = |k: usize| 0.5 * (cu[k].z_top_mm + cu[k].z_bottom_mm);
    let barrel = (mid(0) - mid(1)) * 1e-3 / (SIGMA_20C * PI * 0.025e-3 * (0.3 - 0.025) * 1e-3);
    let one = a_to_b(&doc, 20.0);
    assert!((ohm(&one) / barrel - 1.0).abs() <= 1e-3, "{}", ohm(&one));

    let two = a_to_b(&stacked(&[-1.0, 1.0]), 20.0);
    assert!((ohm(&two) / (0.5 * barrel) - 1.0).abs() <= 1e-3);
    for v in &two.cases[0].vias {
        assert!((v.current_a - 1.0).abs() <= 1e-3, "{}", v.current_a);
    }
    assert_conserved(&two);
}

#[test]
fn zone_fill_carries_current_and_lowers_the_drop() {
    let track = strip(0.5, 12.0, 0.0);
    let mut poured = track.clone();
    poured.zones = serde_json::from_value(json!([{"id": "z1", "net": "N", "layer": "F.Cu",
        "poly": [[8.0, 8.0], [32.0, 8.0], [32.0, 22.0], [8.0, 22.0]]}]))
    .unwrap();
    let here = a_to_b(&poured, 20.0);
    assert!(here.assumptions.iter().any(|a| a.key == "zone_fill"));
    assert!(ohm(&here) < 0.5 * ohm(&a_to_b(&track, 20.0)));
    assert_conserved(&here);
    poured.fill_zones(&ZoneFillConfig::default()).unwrap();
    let stored = a_to_b(&poured, 20.0);
    assert!(!stored.assumptions.iter().any(|a| a.key == "zone_fill"));
    assert_eq!(ohm(&here), ohm(&stored));
}

#[test]
fn intervals_give_an_interval_that_contains_inner_values() {
    let doc = strip(0.5, 12.0, 0.0);
    let run = |i: Range, t: Range| simulate_dc(&doc, &config("A.1", &[("B.1", i)], t)).unwrap();
    let wide = run(Range::Interval([1.0, 3.0]), Range::Interval([20.0, 60.0]));
    assert_eq!(wide.cases.len(), 4);
    let [lo, hi] = wide.loads[0].drop_mv;
    let low = run(Range::Value(1.0), Range::Value(20.0)).loads[0].drop_mv[0];
    let mid = run(Range::Value(2.0), Range::Value(40.0)).loads[0].drop_mv[0];
    let high = run(Range::Value(3.0), Range::Value(60.0)).loads[0].drop_mv[0];
    assert!((lo / low - 1.0).abs() < 1e-9 && (hi / high - 1.0).abs() < 1e-9);
    assert!(lo < mid && mid < hi);
    assert!(wide.copper_power_w[0] < wide.copper_power_w[1]);
}

/// Net, source, load, and load current sign on the built-in carrier. VCC has no supply connector
/// on that board, so its decoupling capacitor pad stands in as the entry point.
const CARRIER: [(&str, &str, &str, f64); 3] = [
    ("V_BIAS", "J_BIAS.+", "R_BIAS.1", 1.0),
    ("VCC", "C_DEC.1", "X_TIA.VCC", 1.0),
    ("GND", "J_BIAS.-", "X_TIA.VEE", -1.0),
];

fn carrier_config((net, source, load, sign): (&str, &str, &str, f64)) -> DcConfig {
    DcConfig {
        net: net.into(),
        ..config(source, &[(load, Range::Value(sign))], Range::Value(20.0))
    }
}

#[test]
fn builtin_tia_carrier_nets_solve_and_conserve() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    for net in CARRIER {
        let cfg = DcConfig {
            map_cells: Some(2000),
            ..carrier_config(net)
        };
        let r = simulate_dc(&doc, &cfg).unwrap();
        assert_conserved(&r);
        let drop = r.loads[0].drop_mv[0] * net.3;
        assert!(drop > 0.0, "{} {drop}", net.0);
        assert!(r.mesh.memory_estimate_mb <= 500.0);
        assert!(r.mesh.coarse_grid_change_rel.is_some());
        for (m, l) in r.maps.iter().zip(&r.cases[0].layers) {
            assert!(m.nx * m.ny <= 2000);
            let w: f64 = m.power_w.iter().flatten().map(|&p| f64::from(p)).sum();
            assert!((w - l.power_w).abs() <= 1e-3 * l.power_w.max(1e-12));
        }
        // Only the routed ground net has vias
        assert_eq!(r.cases[0].vias.len(), if net.0 == "GND" { 2 } else { 0 });
    }
}

#[test]
fn several_loads_conserve_current_and_add_up() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let run = |a: f64, b: f64| {
        let loads = [
            ("X_TIA.VEE", Range::Value(a)),
            ("J_OUT.GND", Range::Value(b)),
        ];
        let cfg = DcConfig {
            net: "GND".into(),
            ..config("J_BIAS.-", &loads, Range::Value(20.0))
        };
        let r = simulate_dc(&doc, &cfg).unwrap();
        assert_conserved(&r);
        r.loads[0].drop_mv[0]
    };
    let both = run(-0.5, -2.0);
    let sum = run(-0.5, 0.0) + run(0.0, -2.0);
    assert!((both / sum - 1.0).abs() < 1e-7, "{both} {sum}");
}

#[test]
fn missing_inputs_are_named_and_never_defaulted() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let full = carrier_config(CARRIER[2]);
    let cut = |f: &dyn Fn(&mut DcConfig)| {
        let mut c = full.clone();
        f(&mut c);
        simulate_dc(&doc, &c).unwrap_err()
    };
    let cases = [
        (cut(&|c| c.temperature_c = None), "config.temperature_c"),
        (cut(&|c| c.via_plating_mm = None), "config.via_plating_mm"),
        (
            cut(&|c| c.loads[0].current_a = None),
            "config.loads[0].current_a",
        ),
        (
            cut(&|c| c.sources[0].voltage_v = None),
            "config.sources[0].voltage_v",
        ),
        (cut(&|c| c.sources.clear()), "config.sources"),
        (cut(&|c| c.loads.clear()), "config.loads"),
    ];
    for (issues, path) in cases {
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].path.as_deref(), Some(path));
        assert!(issues[0]
            .message
            .starts_with(&format!("eksik girdi: {path}")));
    }

    let mut bare = doc.clone();
    for l in &mut bare.board.stackup.layers {
        l.conductivity_s_m = None;
    }
    let issues = simulate_dc(&bare, &full).unwrap_err();
    assert!(issues.iter().all(|i| i.message.starts_with("eksik girdi")));
    assert_eq!(issues.len(), 2);
}

#[test]
fn wrong_terminals_and_oversized_grids_are_rejected() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let full = carrier_config(CARRIER[2]);
    let msg = |f: &dyn Fn(&mut DcConfig)| {
        let mut c = full.clone();
        f(&mut c);
        simulate_dc(&doc, &c).unwrap_err()[0].message.clone()
    };
    assert!(msg(&|c| c.net = "nope".into()).contains("not found"));
    assert!(msg(&|c| c.loads[0].pad = "R_BIAS.1".into()).contains("not on net"));
    assert!(msg(&|c| c.loads[0].pad = "J_BIAS.-".into()).contains("used twice"));
    assert!(msg(&|c| c.grid_pitch_mm = Some(0.005)).contains("limit"));
    assert!(msg(&|c| c.temperature_c = Some(Range::Interval([50.0, 20.0]))).contains("ascending"));

    let unrouted = PcbDoc::from_tia_carrier(2, false).unwrap();
    let issues = simulate_dc(&unrouted, &full).unwrap_err();
    assert!(issues[0].message.contains("not joined"), "{issues:?}");
}

/// Net N with a stored zone fill on top of the straight track.
fn poured_strip() -> PcbDoc {
    let mut doc = strip(0.5, 12.0, 0.0);
    doc.zones = serde_json::from_value(json!([{"id": "z1", "net": "N", "layer": "F.Cu",
        "poly": [[8.0, 8.0], [32.0, 8.0], [32.0, 22.0], [8.0, 22.0]]}]))
    .unwrap();
    doc.fill_zones(&ZoneFillConfig::default()).unwrap();
    doc
}

#[test]
fn zone_on_an_unknown_layer_is_an_error_filled_or_not() {
    let mut doc = poured_strip();
    doc.zones[0].layer = "In7.Cu".into();
    let cfg = config("A.1", &[("B.1", Range::Value(2.0))], Range::Value(20.0));
    for fill in [doc.zones[0].fill.clone(), None] {
        doc.zones[0].fill = fill;
        let issues = simulate_dc(&doc, &cfg).unwrap_err();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].path.as_deref(), Some("zones[0].layer"));
        assert!(issues[0].message.contains("In7.Cu"), "{issues:?}");
    }
}

#[test]
fn copper_sizes_that_are_not_positive_and_finite_are_errors() {
    let cfg = config("A.1", &[("B.1", Range::Value(2.0))], Range::Value(20.0));
    let path = |doc: &PcbDoc| {
        let issues = simulate_dc(doc, &cfg).unwrap_err();
        assert!(issues[0].message.contains("> 0"), "{issues:?}");
        issues[0].path.clone().unwrap()
    };
    for bad in [0.0, -0.1, f64::NAN, f64::INFINITY] {
        let mut doc = strip(0.5, 12.0, 0.0);
        doc.tracks[0].width = bad;
        assert_eq!(path(&doc), "tracks[0].width");

        let mut doc = strip(0.5, 12.0, 0.0);
        doc.footprints.get_mut("P").unwrap().pads[0].h = bad;
        assert_eq!(path(&doc), "A.1.h");

        let mut doc = poured_strip();
        doc.zones[0].min_width = bad;
        assert_eq!(path(&doc), "zones[0].min_width");

        let mut doc = stacked(&[-1.0]);
        doc.vias[0].drill = bad;
        assert_eq!(path(&doc), "vias[0].drill");
        doc.vias[0].drill = 0.3;
        doc.vias[0].dia = bad;
        assert_eq!(path(&doc), "vias[0].dia");
    }
}

#[test]
fn automatic_pitch_ends_for_a_vanishing_feature() {
    let mut doc = strip(0.5, 12.0, 0.0);
    let mut thin = doc.tracks[0].clone();
    thin.id = "t2".into();
    thin.width = f64::from_bits(1);
    doc.tracks.push(thin);
    let r = a_to_b(&doc, 20.0);
    assert!(r.mesh.pitch_mm.is_finite() && r.mesh.pitch_mm > 0.0);
    assert!(r.warnings.iter().any(|w| w.en.starts_with("Coarse grid")));
}

/// Sources A and B at the strip ends, load C in the middle:
/// `V_C = (V_A + V_B) / 2 - I (R_A || R_B)` with `R_A = R_B`.
#[test]
fn unequal_sources_are_flagged_and_do_not_depend_on_their_order() {
    let mut doc = strip(0.5, 12.0, 0.0);
    let mut c = doc.parts[0].clone();
    c.id = "p-C".into();
    c.refdes = "C".into();
    c.x = 20.013;
    doc.parts.push(c);
    let half = strip_ohm(0.5, 5.5);
    // The load current brings C back to the potential of A
    let (va, vb) = (0.0, 0.01);
    let amps = 0.5 * (va + vb) / (0.5 * half);
    let run = |sources: [(&str, f64); 2]| {
        let cfg = DcConfig {
            sources: sources
                .map(|(pad, v)| DcSource {
                    pad: pad.into(),
                    voltage_v: Some(v),
                })
                .to_vec(),
            ..config("", &[("C.1", Range::Value(amps))], Range::Value(20.0))
        };
        let r = simulate_dc(&doc, &cfg).unwrap();
        assert_conserved(&r);
        r
    };
    let flagged = |r: &DcResult, pad: &str| {
        r.warnings
            .iter()
            .any(|w| w.en.contains("different voltages") && w.en.contains(pad))
    };
    let ab = run([("A.1", va), ("B.1", vb)]);
    let ba = run([("B.1", vb), ("A.1", va)]);
    let v = ab.loads[0].voltage_v[0];
    assert!((v - va).abs() <= 0.005 * vb, "{v}");
    assert!((v - ba.loads[0].voltage_v[0]).abs() <= 1e-9);
    assert!((ab.loads[0].drop_mv[0] - 1e3 * (va - v)).abs() <= 1e-6);
    assert!((ba.loads[0].drop_mv[0] - 1e3 * (vb - v)).abs() <= 1e-6);
    let change = |r: &DcResult| r.mesh.coarse_grid_change_rel.unwrap();
    println!("grid change {:.3e} {:.3e}", change(&ab), change(&ba));
    assert!((change(&ab) - change(&ba)).abs() <= 1e-6);
    assert!(flagged(&ab, "A.1") && flagged(&ba, "B.1"));

    let equal = run([("A.1", vb), ("B.1", vb)]);
    assert!(!flagged(&equal, ""));
}

#[test]
fn request_body_round_trip() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let body = json!({"doc": doc, "config": carrier_config(CARRIER[0])}).to_string();
    let r = serde_json::to_value(handle_dc_request(&body).unwrap()).unwrap();
    assert_eq!(r["schema"], "detforge.pcb-sim-dc/v1");
    assert_eq!(r["validation"]["tr"], "ölçümle doğrulanmadı");
    assert!(r["loads"][0]["drop_mv"][0].as_f64().unwrap() > 0.0);
    assert_eq!(
        handle_dc_request("{").unwrap_err()[0].kind,
        ErrorKind::BadRequest
    );
    let no_config = json!({"doc": doc}).to_string();
    let issues = handle_dc_request(&no_config).unwrap_err();
    assert!(issues.iter().all(|i| i.kind == ErrorKind::Invalid));
    assert!(issues[0].message.starts_with("eksik girdi"));
}
