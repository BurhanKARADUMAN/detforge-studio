//! Closed-form, conservation, DRC-gate, grid-convergence, and input-contract checks for
//! `df_pcb::sim::advice`. Pre-registered tolerances live in
//! `.agent/pcb_sim/power_advice_criteria.md`.

use df_core::ErrorKind;
use df_pcb::doc::{DocTrack, DocVia};
use df_pcb::sim::advice::{
    handle_advice_request, simulate_advice, AdviceAction, AdviceConfig, AdviceRequest,
    AdviceResult, DcAdviceConfig, PowerTreeAdviceConfig, ReplacementBuckSpec, ThermalAdviceConfig,
    ADVICE_SIM_SCHEMA, MAX_ADVICE_CANDIDATES,
};
use df_pcb::sim::dc::{simulate_dc, DcConfig, DcLoad, DcSource, Range};
use df_pcb::sim::power_tree::{
    BatterySpec, DutyState, PowerLoad, PowerRegulator, PowerSource, PowerTreeConfig, RegulatorKind,
};
use df_pcb::sim::thermal::{ThermalConfig, ThermalPart};
use df_pcb::{DrcConfig, PcbDoc, ZoneFillConfig};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn pad_json(num: &str, x: f64, y: f64, w: f64, h: f64) -> Value {
    json!({
        "num": num, "kind": "smd", "shape": "rect",
        "x": x, "y": y, "w": w, "h": h, "layers": ["F.Cu"]
    })
}

fn part_json(refdes: &str, fp: &str, x: f64, y: f64, side: &str, pad_nets: Value) -> Value {
    json!({
        "id": format!("p-{refdes}"), "refdes": refdes, "footprint_ref": fp,
        "x": x, "y": y, "rot": 0.0, "side": side, "pad_nets": pad_nets
    })
}

fn build_doc(nets: Value, footprints: Value, parts: Value, tracks: Value, vias: Value) -> PcbDoc {
    let empty = PcbDoc::new_empty("advice-test", 40.0, 30.0, 2).unwrap();
    let mut v = serde_json::to_value(&empty).unwrap();
    v["nets"] = nets;
    v["footprints"] = footprints;
    v["parts"] = parts;
    v["tracks"] = tracks;
    v["vias"] = vias;
    PcbDoc::from_json(&v.to_string()).unwrap()
}

fn dc_strip_board(track_w: f64, pad_h: f64) -> PcbDoc {
    build_doc(
        json!([{"id": "n1", "name": "PWR"}]),
        json!({"P": {"name": "P", "pads": [pad_json("1", 0.0, 0.0, 1.0, pad_h)]}}),
        json!([
            part_json("A", "P", 10.0, 15.0, "top", json!({"1": "PWR"})),
            part_json("B", "P", 30.0, 15.0, "top", json!({"1": "PWR"}))
        ]),
        json!([{
            "id": "t1", "net": "PWR", "layer": "F.Cu", "width": track_w,
            "a": [10.0, 15.0], "b": [30.0, 15.0]
        }]),
        json!([]),
    )
}

fn dc_strip_cfg(pitch: f64) -> DcConfig {
    DcConfig {
        net: "PWR".into(),
        sources: vec![DcSource {
            pad: "A.1".into(),
            voltage_v: Some(5.0),
        }],
        loads: vec![DcLoad {
            pad: "B.1".into(),
            current_a: Some(Range::Value(1.0)),
        }],
        temperature_c: Some(Range::Value(20.0)),
        grid_pitch_mm: Some(pitch),
        ..DcConfig::default()
    }
}

#[test]
fn dc_strip_widening_and_copper_thickness_match_closed_form() {
    let doc = dc_strip_board(0.4, 0.8);
    let req = AdviceRequest {
        doc: Some(doc),
        config: AdviceConfig {
            dc: Some(DcAdviceConfig {
                dc: dc_strip_cfg(0.1),
                candidate_trace_widths_mm: vec![0.8],
                try_parallel_vias: Some(false),
                try_copper_thickness: Some(true),
            }),
            check_drc: Some(true),
            ..AdviceConfig::default()
        },
    };
    let r = simulate_advice(&req).unwrap();
    assert_eq!(r.schema, ADVICE_SIM_SCHEMA);
    assert_eq!(r.validation.tr, "ölçümle doğrulanmadı");
    assert_eq!(r.baseline.drc_errors, Some(0));
    assert!(r.recommendations.iter().all(|rec| rec.verified));
    assert!(r
        .recommendations
        .iter()
        .all(|rec| rec.conservation_rel <= 1.0e-5));

    let widen = r
        .recommendations
        .iter()
        .find(|rec| matches!(rec.action, AdviceAction::WidenTracks { .. }))
        .expect("expected verified WidenTracks recommendation");
    let ratio_w = widen.primary_metric.after[1] / widen.primary_metric.before[1];
    assert!(
        ((ratio_w - 0.5) / 0.5).abs() <= 0.03,
        "widen drop ratio {ratio_w} vs 0.5"
    );
    assert!(widen.summary.tr.contains("0.80 mm") && widen.summary.tr.contains("->"));
    assert!(widen.summary.en.contains("0.80 mm") && widen.summary.en.contains("->"));
    assert_eq!(widen.drc_errors_after, Some(0));

    let thick = r
        .recommendations
        .iter()
        .find(|rec| matches!(rec.action, AdviceAction::IncreaseCopperThickness { .. }))
        .expect("expected verified IncreaseCopperThickness recommendation");
    let ratio_t = thick.primary_metric.after[1] / thick.primary_metric.before[1];
    assert!(
        ((ratio_t - 0.5) / 0.5).abs() <= 1.0e-6,
        "2oz copper drop ratio {ratio_t} vs 0.5"
    );
}

#[test]
fn dc_parallel_via_reduces_drop_and_matches_direct_resolve() {
    let doc = build_doc(
        json!([{"id": "n1", "name": "PWR"}]),
        json!({"P": {"name": "P", "pads": [pad_json("1", 0.0, 0.0, 1.0, 1.0)]}}),
        json!([
            part_json("A", "P", 10.0, 15.0, "top", json!({"1": "PWR"})),
            part_json("B", "P", 30.0, 15.0, "bottom", json!({"1": "PWR"}))
        ]),
        json!([
            {"id": "t1", "net": "PWR", "layer": "F.Cu", "width": 1.0,
             "a": [10.0, 15.0], "b": [20.0, 15.0]},
            {"id": "t2", "net": "PWR", "layer": "B.Cu", "width": 1.0,
             "a": [20.0, 15.0], "b": [30.0, 15.0]}
        ]),
        json!([{
            "id": "v1", "net": "PWR", "x": 20.0, "y": 15.0,
            "drill": 0.3, "dia": 0.6, "from": "F.Cu", "to": "B.Cu"
        }]),
    );
    let dc_cfg = DcConfig {
        via_plating_mm: Some(Range::Value(0.02)),
        ..dc_strip_cfg(0.1)
    };
    let req = AdviceRequest {
        doc: Some(doc.clone()),
        config: AdviceConfig {
            dc: Some(DcAdviceConfig {
                dc: dc_cfg.clone(),
                candidate_trace_widths_mm: vec![],
                try_parallel_vias: Some(true),
                try_copper_thickness: Some(false),
            }),
            check_drc: Some(true),
            ..AdviceConfig::default()
        },
    };
    let r = simulate_advice(&req).unwrap();
    let pvia = r
        .recommendations
        .iter()
        .find(|rec| matches!(rec.action, AdviceAction::AddParallelVias { .. }))
        .expect("expected verified AddParallelVias recommendation");
    assert!(pvia.primary_metric.delta[1] < 0.0);
    assert!(pvia.conservation_rel <= 1.0e-5);

    let AdviceAction::AddParallelVias { positions_mm, .. } = &pvia.action else {
        unreachable!();
    };
    let pos = positions_mm[0];
    let mut manual = doc;
    manual.vias.push(DocVia {
        id: "manual-v2".into(),
        net: "PWR".into(),
        x: pos[0],
        y: pos[1],
        drill: 0.3,
        dia: 0.6,
        from: "F.Cu".into(),
        to: "B.Cu".into(),
        extra: BTreeMap::new(),
    });
    for (k, layer) in ["F.Cu", "B.Cu"].into_iter().enumerate() {
        manual.tracks.push(DocTrack {
            id: format!("manual-j{k}"),
            net: "PWR".into(),
            layer: layer.into(),
            width: 0.6,
            a: [20.0, 15.0],
            b: pos,
            arc_mid: None,
            extra: BTreeMap::new(),
        });
    }
    let direct = simulate_dc(&manual, &dc_cfg).unwrap();
    assert!((pvia.primary_metric.after[1] - direct.loads[0].drop_mv[1]).abs() <= 1.0e-9);
}

#[test]
fn dc_drc_violating_widening_is_rejected_and_never_shown() {
    // PWR track at y = 15.0 (width 0.3), neighbor SIG track at y = 15.7 (width 0.3).
    // Gap at 0.3 -> 0.40 mm (clean); at 0.6 -> 0.25 mm (clean); at 1.0 -> 0.05 mm (< 0.15, fail);
    // at 2.0 -> short circuit (fail).
    let doc = build_doc(
        json!([{"id": "n1", "name": "PWR"}, {"id": "n2", "name": "SIG"}]),
        json!({"P": {"name": "P", "pads": [pad_json("1", 0.0, 0.0, 0.4, 0.4)]}}),
        json!([
            part_json("A", "P", 10.0, 15.0, "top", json!({"1": "PWR"})),
            part_json("B", "P", 30.0, 15.0, "top", json!({"1": "PWR"})),
            part_json("C", "P", 10.0, 19.0, "top", json!({"1": "SIG"})),
            part_json("D", "P", 30.0, 19.0, "top", json!({"1": "SIG"}))
        ]),
        json!([
            {"id": "t1", "net": "PWR", "layer": "F.Cu", "width": 0.3,
             "a": [10.0, 15.0], "b": [30.0, 15.0]},
            {"id": "t2", "net": "SIG", "layer": "F.Cu", "width": 0.3,
             "a": [10.0, 19.0], "b": [10.0, 15.7]},
            {"id": "t3", "net": "SIG", "layer": "F.Cu", "width": 0.3,
             "a": [10.0, 15.7], "b": [30.0, 15.7]},
            {"id": "t4", "net": "SIG", "layer": "F.Cu", "width": 0.3,
             "a": [30.0, 15.7], "b": [30.0, 19.0]}
        ]),
        json!([]),
    );
    let req = AdviceRequest {
        doc: Some(doc),
        config: AdviceConfig {
            dc: Some(DcAdviceConfig {
                dc: dc_strip_cfg(0.1),
                candidate_trace_widths_mm: vec![0.6, 1.0, 2.0],
                try_parallel_vias: Some(false),
                try_copper_thickness: Some(false),
            }),
            check_drc: Some(true),
            ..AdviceConfig::default()
        },
    };
    let r = simulate_advice(&req).unwrap();
    assert_eq!(r.baseline.drc_errors, Some(0));
    assert_eq!(r.candidates_tested, 3);
    assert_eq!(r.candidates_rejected, 2);
    assert_eq!(r.recommendations.len(), 1);
    match &r.recommendations[0].action {
        AdviceAction::WidenTracks { to_width_mm, .. } => {
            assert!((*to_width_mm - 0.6).abs() <= 1.0e-9);
        }
        other => panic!("unexpected action {other:?}"),
    }
    assert_eq!(r.recommendations[0].drc_errors_after, Some(0));
}

#[test]
fn dc_advice_grid_convergence_is_stable() {
    let doc = dc_strip_board(0.4, 0.8);
    let mut deltas = Vec::new();
    for pitch in [0.2_f64, 0.1_f64, 0.05_f64] {
        let req = AdviceRequest {
            doc: Some(doc.clone()),
            config: AdviceConfig {
                dc: Some(DcAdviceConfig {
                    dc: dc_strip_cfg(pitch),
                    candidate_trace_widths_mm: vec![0.8],
                    try_parallel_vias: Some(false),
                    try_copper_thickness: Some(false),
                }),
                check_drc: Some(true),
                ..AdviceConfig::default()
            },
        };
        let r = simulate_advice(&req).unwrap();
        assert_eq!(r.recommendations.len(), 1);
        deltas.push(-r.recommendations[0].primary_metric.delta[1]);
    }
    let rel = (deltas[2] - deltas[1]).abs() / deltas[2].abs();
    assert!(rel <= 0.01, "grid convergence rel {rel} ({deltas:?})");
}

#[test]
fn thermal_vias_pour_and_2oz_reduce_temperature_and_skip_vias_without_plating() {
    let doc = build_doc(
        json!([{"id": "n1", "name": "N1"}, {"id": "n2", "name": "N2"}]),
        json!({
            "PKG": {
                "name": "PKG",
                "courtyard": {"min_x": -3.0, "min_y": -3.0, "max_x": 3.0, "max_y": 3.0},
                "pads": [
                    pad_json("1", -2.5, 0.0, 0.8, 0.8),
                    pad_json("2", 2.5, 0.0, 0.8, 0.8)
                ]
            }
        }),
        json!([part_json(
            "U1",
            "PKG",
            20.0,
            15.0,
            "top",
            json!({"1": "N1", "2": "N2"})
        )]),
        json!([
            {"id": "t1", "net": "N1", "layer": "F.Cu", "width": 2.0,
             "a": [17.5, 15.0], "b": [5.0, 15.0]},
            {"id": "t2", "net": "N2", "layer": "F.Cu", "width": 2.0,
             "a": [22.5, 15.0], "b": [35.0, 15.0]}
        ]),
        json!([]),
    );

    let th_base = ThermalConfig {
        ambient_c: Some(Range::Value(25.0)),
        convection_top_w_m2k: Some(Range::Value(10.0)),
        convection_bottom_w_m2k: Some(Range::Value(10.0)),
        emissivity_top: Some(Range::Value(0.0)),
        emissivity_bottom: Some(Range::Value(0.0)),
        copper_k_w_mk: Some(Range::Value(385.0)),
        dielectric_k_in_plane_w_mk: Some(Range::Value(0.8)),
        dielectric_k_through_w_mk: Some(Range::Value(0.3)),
        via_plating_mm: Some(Range::Value(0.025)),
        parts: vec![ThermalPart {
            refdes: "U1".into(),
            power_w: Some(Range::Value(1.0)),
            theta_jb_k_w: None,
        }],
        grid_pitch_mm: Some(1.0),
        ..ThermalConfig::default()
    };

    let req = AdviceRequest {
        doc: Some(doc.clone()),
        config: AdviceConfig {
            thermal: Some(ThermalAdviceConfig {
                thermal: th_base.clone(),
                try_thermal_vias: Some(true),
                try_copper_pour: Some(true),
                try_copper_thickness: Some(true),
            }),
            check_drc: Some(true),
            ..AdviceConfig::default()
        },
    };
    let r = simulate_advice(&req).unwrap();
    assert!(r.recommendations.iter().all(|rec| rec.verified));
    assert!(r
        .recommendations
        .iter()
        .all(|rec| rec.conservation_rel <= 1.0e-5));
    let has_vias = r
        .recommendations
        .iter()
        .any(|rec| matches!(rec.action, AdviceAction::AddThermalVias { .. }));
    let has_pour = r
        .recommendations
        .iter()
        .any(|rec| matches!(rec.action, AdviceAction::AddCopperPour { .. }));
    let has_2oz = r
        .recommendations
        .iter()
        .any(|rec| matches!(rec.action, AdviceAction::IncreaseCopperThickness { .. }));
    assert!(has_vias && has_pour && has_2oz, "{:?}", r.recommendations);
    for rec in &r.recommendations {
        assert!(rec.primary_metric.delta[1] < 0.0, "{rec:?}");
    }

    // Without via_plating_mm, thermal via candidate is skipped (no invented plating)
    let mut no_plating = th_base;
    no_plating.via_plating_mm = None;
    let r2 = simulate_advice(&AdviceRequest {
        doc: Some(doc),
        config: AdviceConfig {
            thermal: Some(ThermalAdviceConfig {
                thermal: no_plating,
                try_thermal_vias: Some(true),
                try_copper_pour: Some(false),
                try_copper_thickness: Some(false),
            }),
            check_drc: Some(true),
            ..AdviceConfig::default()
        },
    })
    .unwrap();
    assert!(r2.recommendations.is_empty());
    assert!(r2
        .assumptions
        .iter()
        .any(|a| a.key == "thermal_via_candidates_skipped"));
}

fn zone_json(net: &str, x: [f64; 2], y: [f64; 2]) -> Value {
    json!({
        "id": "z1", "net": net, "layer": "F.Cu", "clearance": 0.25,
        "poly": [[x[0], y[0]], [x[1], y[0]], [x[1], y[1]], [x[0], y[1]]]
    })
}

/// `doc` with a pour that was never filled, one stored as empty, and one filled correctly.
fn fill_states(doc: &PcbDoc, zone: Value) -> [PcbDoc; 3] {
    let mut unfilled = doc.clone();
    unfilled.zones = vec![serde_json::from_value(zone).unwrap()];
    let mut stale = unfilled.clone();
    stale.zones[0].fill = Some(Vec::new());
    let mut filled = unfilled.clone();
    filled.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert!(!filled.zones[0].fill.as_ref().unwrap().is_empty());
    [unfilled, stale, filled]
}

#[test]
fn dc_advice_does_not_credit_a_stale_zone_fill_to_the_action() {
    let zone = zone_json("PWR", [8.0, 32.0], [10.0, 20.0]);
    let [unfilled, stale, filled] = fill_states(&dc_strip_board(0.4, 0.8), zone);
    let cfg = dc_strip_cfg(0.2);
    let filled_drop = simulate_dc(&filled, &cfg).unwrap().loads[0].drop_mv[1];
    let stale_drop = simulate_dc(&stale, &cfg).unwrap().loads[0].drop_mv[1];
    assert!(
        stale_drop > 1.5 * filled_drop,
        "the pour has to matter: {stale_drop} vs {filled_drop}"
    );

    let run = |doc: PcbDoc| {
        simulate_advice(&AdviceRequest {
            doc: Some(doc),
            config: AdviceConfig {
                dc: Some(DcAdviceConfig {
                    dc: cfg.clone(),
                    candidate_trace_widths_mm: vec![0.8],
                    try_parallel_vias: Some(false),
                    try_copper_thickness: Some(true),
                }),
                ..AdviceConfig::default()
            },
        })
        .unwrap()
    };
    let expected = run(filled);
    let base = expected.baseline.dc_max_drop_mv.unwrap()[1];
    assert!((base - filled_drop).abs() <= 1.0e-9 * filled_drop);
    assert!(expected
        .assumptions
        .iter()
        .any(|a| a.key == "zone_fill_baseline"));
    for doc in [unfilled, stale] {
        let r = run(doc);
        assert_eq!(r.baseline, expected.baseline);
        assert_eq!(r.recommendations, expected.recommendations);
    }
}

#[test]
fn thermal_advice_does_not_credit_a_stale_zone_fill_to_the_action() {
    let board = build_doc(
        json!([{"id": "n1", "name": "GND"}]),
        json!({"PKG": {
            "name": "PKG",
            "courtyard": {"min_x": -3.0, "min_y": -3.0, "max_x": 3.0, "max_y": 3.0},
            "pads": [pad_json("1", -2.5, 0.0, 0.8, 0.8)]
        }}),
        json!([part_json(
            "U1",
            "PKG",
            20.0,
            15.0,
            "top",
            json!({"1": "GND"})
        )]),
        json!([]),
        json!([]),
    );
    let zone = zone_json("GND", [1.0, 39.0], [1.0, 29.0]);
    let [unfilled, stale, filled] = fill_states(&board, zone);
    let thermal = ThermalConfig {
        ambient_c: Some(Range::Value(25.0)),
        convection_top_w_m2k: Some(Range::Value(10.0)),
        convection_bottom_w_m2k: Some(Range::Value(10.0)),
        emissivity_top: Some(Range::Value(0.0)),
        emissivity_bottom: Some(Range::Value(0.0)),
        copper_k_w_mk: Some(Range::Value(385.0)),
        dielectric_k_in_plane_w_mk: Some(Range::Value(0.8)),
        dielectric_k_through_w_mk: Some(Range::Value(0.3)),
        via_plating_mm: Some(Range::Value(0.025)),
        parts: vec![ThermalPart {
            refdes: "U1".into(),
            power_w: Some(Range::Value(1.0)),
            theta_jb_k_w: None,
        }],
        grid_pitch_mm: Some(1.0),
        ..ThermalConfig::default()
    };
    let run = |doc: PcbDoc| {
        simulate_advice(&AdviceRequest {
            doc: Some(doc),
            config: AdviceConfig {
                thermal: Some(ThermalAdviceConfig {
                    thermal: thermal.clone(),
                    ..ThermalAdviceConfig::default()
                }),
                ..AdviceConfig::default()
            },
        })
        .unwrap()
    };
    let expected = run(filled);
    assert!(!expected.recommendations.is_empty());
    for doc in [unfilled, stale] {
        let r = run(doc);
        assert_eq!(r.baseline, expected.baseline);
        assert_eq!(r.recommendations, expected.recommendations);
    }
}

/// PWR runs along y = 15 in five pieces; SIG comes down to `sig_y` only near the middle piece.
fn drc_swap_board(pwr_w: f64, sig_y: f64, min_w: f64) -> PcbDoc {
    let track = |id: String, net: &str, width: f64, a: [f64; 2], b: [f64; 2]| json!({"id": id, "net": net, "layer": "F.Cu", "width": width, "a": a, "b": b});
    let mut tracks = Vec::new();
    let xs = [10.0, 13.0, 16.0, 24.0, 27.0, 30.0];
    for (k, x) in xs.windows(2).enumerate() {
        tracks.push(track(
            format!("p{k}"),
            "PWR",
            pwr_w,
            [x[0], 15.0],
            [x[1], 15.0],
        ));
    }
    let sig = [[18.0, 19.0], [18.0, sig_y], [22.0, sig_y], [22.0, 19.0]];
    for (k, p) in sig.windows(2).enumerate() {
        tracks.push(track(format!("s{k}"), "SIG", 0.3, p[0], p[1]));
    }
    let mut doc = build_doc(
        json!([{"id": "n1", "name": "PWR"}, {"id": "n2", "name": "SIG"}]),
        json!({"P": {"name": "P", "pads": [pad_json("1", 0.0, 0.0, 0.4, 0.4)]}}),
        json!([
            part_json("A", "P", 10.0, 15.0, "top", json!({"1": "PWR"})),
            part_json("B", "P", 30.0, 15.0, "top", json!({"1": "PWR"})),
            part_json("C", "P", 18.0, 19.0, "top", json!({"1": "SIG"})),
            part_json("D", "P", 22.0, 19.0, "top", json!({"1": "SIG"}))
        ]),
        json!(tracks),
        json!([]),
    );
    doc.rules.min_trace_width_mm = min_w;
    doc
}

fn widen_only(doc: PcbDoc, widths: Vec<f64>) -> AdviceResult {
    simulate_advice(&AdviceRequest {
        doc: Some(doc),
        config: AdviceConfig {
            dc: Some(DcAdviceConfig {
                dc: dc_strip_cfg(0.1),
                candidate_trace_widths_mm: widths,
                try_parallel_vias: Some(false),
                try_copper_thickness: Some(false),
            }),
            check_drc: Some(true),
            ..AdviceConfig::default()
        },
    })
    .unwrap()
}

fn drc_errors(doc: &PcbDoc) -> usize {
    let rep = doc.run_drc(&DrcConfig::default()).unwrap();
    rep.summary.error_count
}

#[test]
fn drc_gate_rejects_a_candidate_that_trades_old_errors_for_new_ones() {
    // Five "too narrow" errors at 0.2 mm. At 0.6 mm they are gone; at 1.0 mm they are gone too, but
    // the gap to SIG drops to 0.05 mm. The total does not rise, so a count comparison passes it.
    let doc = drc_swap_board(0.2, 15.7, 0.25);
    let before = drc_errors(&doc);
    let after = drc_errors(&drc_swap_board(1.0, 15.7, 0.25));
    assert_eq!(before, 5);
    assert!((1..=before).contains(&after), "{after}");

    let r = widen_only(doc, vec![0.6, 1.0]);
    assert_eq!(r.baseline.drc_errors, Some(5));
    assert_eq!((r.candidates_tested, r.candidates_rejected), (2, 1));
    assert_eq!(r.recommendations.len(), 1);
    assert_eq!(r.recommendations[0].drc_errors_after, Some(0));
    assert!(matches!(
        r.recommendations[0].action,
        AdviceAction::WidenTracks { to_width_mm, .. } if to_width_mm == 0.6
    ));
}

#[test]
fn drc_gate_rejects_worsening_an_existing_error() {
    // Gap 0.10 mm at 0.3 mm (already below 0.15 mm); 0.4 mm leaves 0.05 mm: same errors, worse.
    let doc = drc_swap_board(0.3, 15.4, 0.15);
    assert!(drc_errors(&doc) > 0);
    assert_eq!(
        drc_errors(&doc),
        drc_errors(&drc_swap_board(0.4, 15.4, 0.15))
    );
    let r = widen_only(doc, vec![0.4]);
    assert_eq!((r.candidates_tested, r.candidates_rejected), (1, 1));
    assert!(r.recommendations.is_empty());
}

#[test]
fn drc_gate_keeps_a_candidate_that_leaves_existing_errors_alone() {
    // GND has two pads and no copper: an unrelated error that is there before and after.
    let mut v = serde_json::to_value(dc_strip_board(0.4, 0.8)).unwrap();
    v["nets"] = json!([{"id": "n1", "name": "PWR"}, {"id": "n2", "name": "GND"}]);
    let parts = v["parts"].as_array_mut().unwrap();
    for (refdes, x) in [("G1", 10.0), ("G2", 30.0)] {
        parts.push(part_json(refdes, "P", x, 25.0, "top", json!({"1": "GND"})));
    }
    let r = widen_only(PcbDoc::from_json(&v.to_string()).unwrap(), vec![0.8]);
    assert_eq!(r.baseline.drc_errors, Some(1));
    assert_eq!(r.recommendations.len(), 1);
    assert_eq!(r.recommendations[0].drc_errors_after, Some(1));
}

#[test]
fn power_tree_ldo_to_buck_matches_closed_form_and_rejects_ineffective_buck() {
    let pt = PowerTreeConfig {
        sources: vec![PowerSource {
            id: "BAT".into(),
            voltage_v: Some(Range::Value(3.7)),
            max_current_a: Some(2.0),
            battery: Some(BatterySpec {
                capacity_mah: Some(Range::Value(2000.0)),
                usable_fraction: Some(Range::Value(1.0)),
                energy_wh: None,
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
            id: "U_LDO".into(),
            upstream: "BAT".into(),
            kind: Some(RegulatorKind::Ldo),
            vout_v: Some(Range::Value(1.8)),
            max_current_a: Some(1.0),
            quiescent_current_a: Some(Range::Value(0.001)),
            dropout_v: Some(Range::Value(0.2)),
            ..PowerRegulator::default()
        }],
        loads: vec![PowerLoad {
            id: "L_CORE".into(),
            upstream: "U_LDO".into(),
            current_a: Some(Range::Value(0.5)),
            ..PowerLoad::default()
        }],
        ambient_c: None,
    };

    // High-efficiency Buck reduces loss by exact 0.85 W and extends battery runtime
    let good = simulate_advice(&AdviceRequest {
        doc: None,
        config: AdviceConfig {
            power_tree: Some(PowerTreeAdviceConfig {
                power_tree: pt.clone(),
                replacement_buck: Some(ReplacementBuckSpec {
                    efficiency: Some(Range::Value(0.90)),
                    dropout_v: Some(Range::Value(0.2)),
                    quiescent_current_a: Some(Range::Value(0.001)),
                    source: "test buck datasheet".into(),
                }),
            }),
            ..AdviceConfig::default()
        },
    })
    .unwrap();
    assert_eq!(good.recommendations.len(), 1);
    let rec = &good.recommendations[0];
    assert!(rec.verified);
    assert!(rec.conservation_rel <= 1.0e-9);
    let ldo_loss = (3.7 - 1.8) * 0.5 + 3.7 * 0.001;
    let buck_loss = (1.8 * 0.5) * (1.0 / 0.90 - 1.0) + 3.7 * 0.001;
    assert!((rec.primary_metric.before[0] - ldo_loss).abs() <= 1.0e-12);
    assert!((rec.primary_metric.after[0] - buck_loss).abs() <= 1.0e-12);
    assert!((rec.primary_metric.delta[0] - (buck_loss - ldo_loss)).abs() <= 1.0e-12);
    let bat_m = rec
        .secondary_metrics
        .iter()
        .find(|m| m.key == "battery_runtime_h")
        .expect("expected battery runtime secondary metric");
    assert!(bat_m.delta[0] > 0.0);

    // Poor Buck (eta = 0.40 < LDO eta 48.6%) increases loss -> must be rejected and hidden
    let bad = simulate_advice(&AdviceRequest {
        doc: None,
        config: AdviceConfig {
            power_tree: Some(PowerTreeAdviceConfig {
                power_tree: pt,
                replacement_buck: Some(ReplacementBuckSpec {
                    efficiency: Some(Range::Value(0.40)),
                    dropout_v: Some(Range::Value(0.2)),
                    quiescent_current_a: Some(Range::Value(0.001)),
                    source: "low-eff buck test".into(),
                }),
            }),
            ..AdviceConfig::default()
        },
    })
    .unwrap();
    assert_eq!(bad.candidates_tested, 1);
    assert_eq!(bad.candidates_rejected, 1);
    assert!(bad.recommendations.is_empty());
}

#[test]
fn builtin_tia_carrier_and_request_contract() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let body = json!({
        "doc": doc,
        "config": {
            "dc": {
                "dc": {
                    "net": "VCC",
                    "sources": [{ "pad": "C_DEC.1", "voltage_v": 5.0 }],
                    "loads": [{ "pad": "X_TIA.VCC", "current_a": [0.03, 0.05] }],
                    "temperature_c": 40.0,
                    "via_plating_mm": 0.02
                }
            },
            "check_drc": true
        }
    })
    .to_string();
    let val = serde_json::to_value(handle_advice_request(&body).unwrap()).unwrap();
    assert_eq!(val["schema"], ADVICE_SIM_SCHEMA);
    assert_eq!(val["validation"]["tr"], "ölçümle doğrulanmadı");
    let recs = val["recommendations"].as_array().unwrap();
    assert!(!recs.is_empty(), "expected verified advice on TIA carrier");
    assert!(recs.iter().all(|item| item["verified"] == json!(true)));

    // Error contracts
    assert_eq!(
        handle_advice_request("{").unwrap_err()[0].kind,
        ErrorKind::BadRequest
    );
    let empty_errs = handle_advice_request("{}").unwrap_err();
    assert_eq!(empty_errs[0].kind, ErrorKind::Invalid);
    assert!(empty_errs[0].message.starts_with("eksik girdi"));

    let no_doc = json!({
        "config": {
            "dc": { "dc": { "net": "VCC" } }
        }
    })
    .to_string();
    let errs = handle_advice_request(&no_doc).unwrap_err();
    assert!(errs.iter().any(|e| e.path.as_deref() == Some("doc")));

    let over_cap = json!({
        "config": {
            "max_candidates": MAX_ADVICE_CANDIDATES + 1,
            "power_tree": {
                "power_tree": {
                    "sources": [{ "id": "S", "voltage_v": 5.0, "max_current_a": 1.0 }],
                    "loads": [{ "id": "L", "upstream": "S", "current_a": 0.1 }]
                }
            }
        }
    })
    .to_string();
    let cap_errs = handle_advice_request(&over_cap).unwrap_err();
    assert!(cap_errs
        .iter()
        .any(|e| e.path.as_deref() == Some("config.max_candidates")));

    let no_src = json!({
        "config": {
            "power_tree": {
                "power_tree": {
                    "sources": [{ "id": "S", "voltage_v": 5.0, "max_current_a": 1.0 }],
                    "loads": [{ "id": "L", "upstream": "S", "current_a": 0.1 }]
                },
                "replacement_buck": {
                    "efficiency": 0.9,
                    "dropout_v": 0.2,
                    "quiescent_current_a": 0.001,
                    "source": "  "
                }
            }
        }
    })
    .to_string();
    let src_errs = handle_advice_request(&no_src).unwrap_err();
    assert!(src_errs
        .iter()
        .any(|e| e.message.starts_with("eksik girdi")));
}

#[test]
fn buck_advice_warns_on_switching_noise_and_marks_sipm_or_preamp_rails_loss_only() {
    let buck_spec = ReplacementBuckSpec {
        efficiency: Some(Range::Value(0.90)),
        dropout_v: Some(Range::Value(0.3)),
        quiescent_current_a: Some(Range::Value(0.001)),
        source: "illustrative".into(),
    };
    let make_tree = |regs: Vec<PowerRegulator>, loads: Vec<PowerLoad>| PowerTreeConfig {
        sources: vec![PowerSource {
            id: "VIN".into(),
            voltage_v: Some(Range::Value(12.0)),
            max_current_a: Some(2.0),
            ..PowerSource::default()
        }],
        regulators: regs,
        loads,
        ambient_c: None,
    };
    let ldo = |id: &str, upstream: &str, vout: f64| PowerRegulator {
        id: id.into(),
        upstream: upstream.into(),
        kind: Some(RegulatorKind::Ldo),
        vout_v: Some(Range::Value(vout)),
        max_current_a: Some(1.0),
        quiescent_current_a: Some(Range::Value(0.005)),
        dropout_v: Some(Range::Value(1.0)),
        ..PowerRegulator::default()
    };

    // 1. Generic digital core load: switching ripple/noise warning + ÖLÇÜLMEDİ / NOT MEASURED,
    //    but NOT falsely tagged as a SiPM/preamplifier rail.
    let generic = simulate_advice(&AdviceRequest {
        doc: None,
        config: AdviceConfig {
            power_tree: Some(PowerTreeAdviceConfig {
                power_tree: make_tree(
                    vec![ldo("U_DIG", "VIN", 3.3)],
                    vec![PowerLoad {
                        id: "L_MCU".into(),
                        upstream: "U_DIG".into(),
                        current_a: Some(Range::Value(0.2)),
                        ..PowerLoad::default()
                    }],
                ),
                replacement_buck: Some(buck_spec.clone()),
            }),
            ..AdviceConfig::default()
        },
    })
    .unwrap();
    let rec_g = &generic.recommendations[0];
    assert!(rec_g.scope_note.is_none(), "{:?}", rec_g.scope_note);
    assert!(!rec_g.summary.tr.contains("yalnız kayıp açısından"));
    assert_eq!(rec_g.warnings.len(), 1);
    assert!(
        rec_g.warnings[0].tr.contains("dalgalanma") && rec_g.warnings[0].tr.contains("ÖLÇÜLMEDİ")
    );
    assert!(
        rec_g.warnings[0].en.contains("ripple") && rec_g.warnings[0].en.contains("NOT MEASURED")
    );
    let src_assump = generic
        .assumptions
        .iter()
        .find(|a| a.key == "replacement_buck_source")
        .unwrap();
    assert!(
        src_assump.note.tr.contains("temsilî"),
        "{}",
        src_assump.note.tr
    );
    assert!(
        src_assump.note.en.contains("illustrative"),
        "{}",
        src_assump.note.en
    );

    // 2. Direct TIA / preamplifier rail and 2-hop cascaded SiPM rail must both be marked
    //    'yalnız kayıp açısından' / 'loss only' in addition to the ripple/noise warning.
    for (regs, loads, expect_target) in [
        (
            vec![ldo("U5V", "VIN", 5.0)],
            vec![PowerLoad {
                id: "TIA".into(),
                upstream: "U5V".into(),
                current_a: Some(Range::Value(0.1)),
                ..PowerLoad::default()
            }],
            "TIA",
        ),
        (
            vec![
                ldo("U_PRE", "VIN", 5.0),
                PowerRegulator {
                    id: "U_HV".into(),
                    upstream: "U_PRE".into(),
                    kind: Some(RegulatorKind::Boost),
                    vout_v: Some(Range::Value(42.0)),
                    max_current_a: Some(0.05),
                    quiescent_current_a: Some(Range::Value(0.001)),
                    efficiency: Some(Range::Value(0.85)),
                    ..PowerRegulator::default()
                },
            ],
            vec![PowerLoad {
                id: "D_SIPM".into(),
                upstream: "U_HV".into(),
                current_a: Some(Range::Value(0.005)),
                ..PowerLoad::default()
            }],
            "D_SIPM",
        ),
        (
            vec![ldo("U_ANA", "VIN", 3.3)],
            vec![PowerLoad {
                id: "Ön yükselteç".into(),
                upstream: "U_ANA".into(),
                current_a: Some(Range::Value(0.15)),
                ..PowerLoad::default()
            }],
            "Ön yükselteç",
        ),
    ] {
        let res = simulate_advice(&AdviceRequest {
            doc: None,
            config: AdviceConfig {
                power_tree: Some(PowerTreeAdviceConfig {
                    power_tree: make_tree(regs, loads),
                    replacement_buck: Some(buck_spec.clone()),
                }),
                ..AdviceConfig::default()
            },
        })
        .unwrap();
        let rec = &res.recommendations[0];
        assert!(
            rec.summary.tr.contains("yalnız kayıp açısından"),
            "{}",
            rec.summary.tr
        );
        assert!(rec.summary.en.contains("loss only"), "{}", rec.summary.en);
        let scope = rec
            .scope_note
            .as_ref()
            .expect("expected loss-only scope_note");
        assert!(
            scope.tr.contains("Yalnız kayıp açısından")
                && scope.tr.contains(expect_target)
                && scope.tr.contains("ÖLÇÜLMEDİ"),
            "{}",
            scope.tr
        );
        assert!(
            scope.en.contains("Loss only")
                && scope.en.contains(expect_target)
                && scope.en.contains("NOT MEASURED"),
            "{}",
            scope.en
        );
        assert!(rec.warnings[0].tr.contains("ÖLÇÜLMEDİ"));
        assert!(rec.warnings[0].en.contains("NOT MEASURED"));
    }
}

#[test]
fn buck_advice_matches_numbered_sensitive_detector_names() {
    let buck_spec = ReplacementBuckSpec {
        efficiency: Some(Range::Value(0.90)),
        dropout_v: Some(Range::Value(0.3)),
        quiescent_current_a: Some(Range::Value(0.001)),
        source: "illustrative".into(),
    };
    let run_tree = |regs: Vec<PowerRegulator>, loads: Vec<PowerLoad>| {
        simulate_advice(&AdviceRequest {
            doc: None,
            config: AdviceConfig {
                power_tree: Some(PowerTreeAdviceConfig {
                    power_tree: PowerTreeConfig {
                        sources: vec![PowerSource {
                            id: "VIN".into(),
                            voltage_v: Some(Range::Value(12.0)),
                            max_current_a: Some(2.0),
                            ..PowerSource::default()
                        }],
                        regulators: regs,
                        loads,
                        ambient_c: None,
                    },
                    replacement_buck: Some(buck_spec.clone()),
                }),
                ..AdviceConfig::default()
            },
        })
        .unwrap()
    };
    let ldo = |id: &str| PowerRegulator {
        id: id.into(),
        upstream: "VIN".into(),
        kind: Some(RegulatorKind::Ldo),
        vout_v: Some(Range::Value(5.0)),
        max_current_a: Some(1.0),
        quiescent_current_a: Some(Range::Value(0.005)),
        dropout_v: Some(Range::Value(1.0)),
        ..PowerRegulator::default()
    };

    for load_id in [
        "TIA1", "U_LNA2", "PMT1", "MPPC1", "CSA1", "AFE2", "APD3", "VBIAS1",
    ] {
        let res = run_tree(
            vec![ldo("U5V")],
            vec![PowerLoad {
                id: load_id.into(),
                upstream: "U5V".into(),
                current_a: Some(Range::Value(0.1)),
                ..PowerLoad::default()
            }],
        );
        let rec = &res.recommendations[0];
        assert!(
            rec.summary.tr.contains("yalnız kayıp açısından"),
            "{load_id}: {}",
            rec.summary.tr
        );
        assert!(
            rec.summary.en.contains("loss only"),
            "{load_id}: {}",
            rec.summary.en
        );
        let scope = rec
            .scope_note
            .as_ref()
            .unwrap_or_else(|| panic!("{load_id}: expected loss-only scope_note"));
        assert!(
            scope.tr.contains("Yalnız kayıp açısından")
                && scope.tr.contains(load_id)
                && scope.tr.contains("ÖLÇÜLMEDİ"),
            "{load_id}: {}",
            scope.tr
        );
        assert!(
            scope.en.contains("Loss only")
                && scope.en.contains(load_id)
                && scope.en.contains("NOT MEASURED"),
            "{load_id}: {}",
            scope.en
        );
        assert!(rec.warnings[0].tr.contains("ÖLÇÜLMEDİ"));
        assert!(rec.warnings[0].en.contains("NOT MEASURED"));
    }

    // Numbered sensitive regulator name with a generic downstream load also triggers loss-only.
    let reg_res = run_tree(
        vec![ldo("U_VBIAS1")],
        vec![PowerLoad {
            id: "L_STAGE1".into(),
            upstream: "U_VBIAS1".into(),
            current_a: Some(Range::Value(0.1)),
            ..PowerLoad::default()
        }],
    );
    let reg_rec = &reg_res.recommendations[0];
    assert!(reg_rec.summary.tr.contains("yalnız kayıp açısından"));
    assert!(reg_rec.summary.en.contains("loss only"));
    let reg_scope = reg_rec
        .scope_note
        .as_ref()
        .expect("expected loss-only scope_note for U_VBIAS1");
    assert!(reg_scope.tr.contains("U_VBIAS1"));
    assert!(reg_scope.en.contains("U_VBIAS1"));

    // Numbered generic digital names must NOT falsely match as detector/preamplifier rails.
    let gen_res = run_tree(
        vec![ldo("U_DIG2")],
        vec![PowerLoad {
            id: "L_MCU1".into(),
            upstream: "U_DIG2".into(),
            current_a: Some(Range::Value(0.1)),
            ..PowerLoad::default()
        }],
    );
    let gen_rec = &gen_res.recommendations[0];
    assert!(gen_rec.scope_note.is_none(), "{:?}", gen_rec.scope_note);
    assert!(!gen_rec.summary.tr.contains("yalnız kayıp açısından"));
    assert!(!gen_rec.summary.en.contains("loss only"));
    assert!(gen_rec.warnings[0].tr.contains("ÖLÇÜLMEDİ"));
    assert!(gen_rec.warnings[0].en.contains("NOT MEASURED"));
}
