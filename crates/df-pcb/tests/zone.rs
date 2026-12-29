use df_pcb::{
    filled_poly_to_filled_poly_dist, point_to_filled_poly_dist, polygon_area_mm2,
    segment_to_filled_poly_dist, BoardSide, DocCutout, DocFootprint, DocNet, DocPad, DocPart,
    DocThermal, DocTrack, DocVia, DocZone, DrcConfig, DrcNetConnectivity, DrcSeverity,
    DrcViolationKind, PadKind, PadShape, PcbDoc, SvgPreviewOptions, ZoneFillConfig,
};
use df_schema::pcb::point_in_polygon;
use std::collections::BTreeMap;
use std::f64::consts::PI;

fn rect_zone(
    id: &str,
    net: &str,
    layer: &str,
    rect: [f64; 4],
    clearance_minw: [f64; 2],
    priority: i32,
) -> DocZone {
    let [x0, y0, x1, y1] = rect;
    let [clearance, min_width] = clearance_minw;
    DocZone {
        id: id.to_string(),
        net: net.to_string(),
        layer: layer.to_string(),
        poly: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        clearance,
        min_width,
        thermal: DocThermal {
            gap: 0.25,
            spoke: 0.30,
            extra: BTreeMap::new(),
        },
        priority,
        fill: None,
        extra: BTreeMap::new(),
    }
}

fn single_pad_fp(name: &str, shape: PadShape, w: f64, h: f64) -> DocFootprint {
    DocFootprint {
        name: name.to_string(),
        description: String::new(),
        tags: Vec::new(),
        pads: vec![DocPad {
            num: "1".to_string(),
            kind: PadKind::Smd,
            shape,
            x: 0.0,
            y: 0.0,
            rot: 0.0,
            w,
            h,
            drill: None,
            roundrect_ratio: Some(0.25),
            layers: vec![
                "F.Cu".to_string(),
                "F.Mask".to_string(),
                "F.Paste".to_string(),
            ],
            extra: BTreeMap::new(),
        }],
        courtyard: None,
        graphics: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn place_single_pad(doc: &mut PcbDoc, id: &str, refdes: &str, fp: &str, pos: [f64; 2], net: &str) {
    let mut pad_nets = BTreeMap::new();
    if !net.is_empty() {
        pad_nets.insert("1".to_string(), net.to_string());
    }
    doc.parts.push(DocPart {
        id: id.to_string(),
        refdes: refdes.to_string(),
        value: String::new(),
        mpn: String::new(),
        footprint_ref: fp.to_string(),
        x: pos[0],
        y: pos[1],
        rot: 0.0,
        side: BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets,
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });
}

fn assert_balanced_sexpr(text: &str) {
    let mut depth: i32 = 0;
    let mut in_str = false;
    let mut esc = false;
    for ch in text.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                assert!(depth >= 0, "unbalanced closing parenthesis");
            }
            _ => {}
        }
    }
    assert!(!in_str, "unterminated string literal");
    assert_eq!(depth, 0, "unclosed parentheses");
}

#[test]
fn zone_board_edge_clipping_and_area_conservation_for_circle_and_track_cutouts() {
    // 1. Oversized zone clipped by board outline + edge_clearance_mm = 0.50 mm
    let mut doc = PcbDoc::new_empty("AreaBoardClip", 40.0, 30.0, 2).unwrap();
    doc.rules.edge_clearance_mm = 0.50;
    doc.zones.push(rect_zone(
        "z-full",
        "",
        "F.Cu",
        [-5.0, -5.0, 45.0, 35.0],
        [0.25, 0.20],
        0,
    ));
    let rep = doc.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert_eq!(rep.total_islands, 1);
    let expected_rect = (40.0 - 1.0) * (30.0 - 1.0); // 39 * 29 = 1131.0 mm^2
    let actual_rect = rep.zones[0].copper_area_mm2;
    assert!(
        (actual_rect - expected_rect).abs() < 1.0,
        "board-clipped area {actual_rect:.3} mm^2 deviates from {expected_rect:.3} mm^2"
    );
    let fill_poly = &doc.zones[0].fill.as_ref().unwrap()[0];
    assert!((polygon_area_mm2(fill_poly) - actual_rect).abs() < 1e-6);
    for &[x, y] in fill_poly {
        assert!(
            ((0.50 - 1e-3)..=(39.50 + 1e-3)).contains(&x)
                && ((0.50 - 1e-3)..=(29.50 + 1e-3)).contains(&y),
            "fill vertex ({x:.4}, {y:.4}) violated 0.50 mm board edge clearance"
        );
    }

    // 2. Circular via clearance cutout inside a 26 x 16 mm zone (area = 416 - pi * R^2)
    let mut doc_via = PcbDoc::new_empty("AreaViaCutout", 30.0, 20.0, 2).unwrap();
    doc_via.nets.push(DocNet {
        id: "net-sig".to_string(),
        name: "SIG".to_string(),
        class: "default".to_string(),
        extra: BTreeMap::new(),
    });
    doc_via.vias.push(DocVia {
        id: "via-gnd-anchor".to_string(),
        net: "GND".to_string(),
        x: 5.0,
        y: 10.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });
    doc_via.vias.push(DocVia {
        id: "via-sig-obs".to_string(),
        net: "SIG".to_string(),
        x: 15.0,
        y: 10.0,
        drill: 0.40,
        dia: 1.00, // r = 0.50 mm
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });
    doc_via.zones.push(rect_zone(
        "z-gnd",
        "GND",
        "F.Cu",
        [2.0, 2.0, 28.0, 18.0],
        [0.50, 0.20],
        0,
    ));
    let rep_via = doc_via.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert_eq!(rep_via.total_islands, 1);
    let r_cut = 0.50 + 0.50; // 1.00 mm
    let expected_via_area = 26.0 * 16.0 - PI * r_cut * r_cut;
    let actual_via_area = rep_via.zones[0].copper_area_mm2;
    assert!(
        (actual_via_area - expected_via_area).abs() < 0.35,
        "via cutout area {actual_via_area:.3} mm^2 deviates from {expected_via_area:.3} mm^2"
    );
    let poly_via = &doc_via.zones[0].fill.as_ref().unwrap()[0];
    assert!(
        !point_in_polygon([15.0, 10.0], poly_via),
        "other-net via center must be outside filled copper"
    );
    let (d_via, _) = point_to_filled_poly_dist([15.0, 10.0], poly_via);
    let via_gap = d_via - 0.50;
    assert!(
        via_gap >= 0.50 - 1e-4,
        "via clearance gap {via_gap:.4} mm < required 0.50 mm"
    );

    // 3. Straight track capsule cutout inside a 20 x 10 mm zone (area = 200 - (2*R*L + pi*R^2))
    let mut doc_trk = PcbDoc::new_empty("AreaTrackCutout", 30.0, 20.0, 2).unwrap();
    doc_trk.nets.push(DocNet {
        id: "net-sig".to_string(),
        name: "SIG".to_string(),
        class: "default".to_string(),
        extra: BTreeMap::new(),
    });
    doc_trk.vias.push(DocVia {
        id: "via-gnd-a".to_string(),
        net: "GND".to_string(),
        x: 6.0,
        y: 12.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });
    doc_trk.tracks.push(DocTrack {
        id: "trk-sig".to_string(),
        net: "SIG".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.40, // half_w = 0.20 mm
        a: [10.0, 10.0],
        b: [20.0, 10.0], // L = 10.0 mm
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc_trk.zones.push(rect_zone(
        "z-gnd",
        "GND",
        "F.Cu",
        [5.0, 5.0, 25.0, 15.0],
        [0.30, 0.20],
        0,
    ));
    let rep_trk = doc_trk.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert_eq!(rep_trk.total_islands, 1);
    let r_cap = 0.20 + 0.30; // 0.50 mm
    let expected_trk_area = 20.0 * 10.0 - (2.0 * r_cap * 10.0 + PI * r_cap * r_cap);
    let actual_trk_area = rep_trk.zones[0].copper_area_mm2;
    assert!(
        (actual_trk_area - expected_trk_area).abs() < 0.45,
        "track cutout area {actual_trk_area:.3} mm^2 deviates from {expected_trk_area:.3} mm^2"
    );
    let poly_trk = &doc_trk.zones[0].fill.as_ref().unwrap()[0];
    let (d_trk, _, _) = segment_to_filled_poly_dist([10.0, 10.0], [20.0, 10.0], poly_trk);
    let trk_gap = d_trk - 0.20;
    assert!(
        trk_gap >= 0.30 - 1e-4,
        "track clearance gap {trk_gap:.4} mm < required 0.30 mm"
    );
}

#[test]
fn zone_priority_higher_carves_lower_with_clearance_and_passes_drc() {
    let mut doc = PcbDoc::new_empty("PriorityTest", 30.0, 20.0, 2).unwrap();
    doc.nets.push(DocNet {
        id: "net-vcc".to_string(),
        name: "VCC".to_string(),
        class: "default".to_string(),
        extra: BTreeMap::new(),
    });
    doc.vias.push(DocVia {
        id: "via-gnd".to_string(),
        net: "GND".to_string(),
        x: 5.0,
        y: 10.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });
    doc.vias.push(DocVia {
        id: "via-vcc".to_string(),
        net: "VCC".to_string(),
        x: 15.0,
        y: 10.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });

    // Lower-priority GND zone listed FIRST in doc.zones, higher-priority VCC listed SECOND
    doc.zones.push(rect_zone(
        "z-gnd-low",
        "GND",
        "F.Cu",
        [2.0, 2.0, 28.0, 18.0],
        [0.30, 0.20],
        0,
    ));
    doc.zones.push(rect_zone(
        "z-vcc-high",
        "VCC",
        "F.Cu",
        [10.0, 7.0, 20.0, 13.0],
        [0.30, 0.20],
        2,
    ));

    let rep = doc.fill_zones(&ZoneFillConfig::default()).unwrap();
    let vcc_area = rep.zones[1].copper_area_mm2;
    let gnd_area = rep.zones[0].copper_area_mm2;
    // VCC keeps its full 10 x 6 = 60 mm^2 area
    assert!(
        (vcc_area - 60.0).abs() < 0.3,
        "high-priority VCC area {vcc_area:.3} mm^2 should be ~60.0 mm^2"
    );
    // GND loses the inflated VCC rectangle (10.6 x 6.6 = 69.96 mm^2 minus corner fillets)
    let expected_gnd = 26.0 * 16.0 - (10.6 * 6.6 - (4.0 - PI) * 0.30 * 0.30);
    assert!(
        (gnd_area - expected_gnd).abs() < 0.6,
        "low-priority GND area {gnd_area:.3} mm^2 should be ~{expected_gnd:.3} mm^2"
    );

    let gnd_poly = &doc.zones[0].fill.as_ref().unwrap()[0];
    let vcc_poly = &doc.zones[1].fill.as_ref().unwrap()[0];
    let (gap, _) = filled_poly_to_filled_poly_dist(gnd_poly, vcc_poly);
    assert!(
        gap >= 0.30 - 1e-4,
        "priority zone-to-zone clearance {gap:.4} mm < required 0.30 mm"
    );

    let drc = doc
        .run_drc(&DrcConfig {
            check_floating_copper: false,
            ..DrcConfig::default()
        })
        .unwrap();
    assert!(
        drc.passed(),
        "priority zones must pass DRC cleanly: {:?}",
        drc.violations
    );
}

#[test]
fn zone_island_removal_and_min_width_filtering() {
    // 1. Island removal: barrier splits GND zone into left (anchored) and right (disconnected)
    let mut doc = PcbDoc::new_empty("IslandRemoval", 30.0, 20.0, 2).unwrap();
    doc.nets.push(DocNet {
        id: "net-bar".to_string(),
        name: "BARRIER".to_string(),
        class: "default".to_string(),
        extra: BTreeMap::new(),
    });
    doc.vias.push(DocVia {
        id: "via-left".to_string(),
        net: "GND".to_string(),
        x: 7.0,
        y: 10.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });
    // Vertical barrier track cutting completely across the zone at x = 15.0
    doc.tracks.push(DocTrack {
        id: "trk-barrier".to_string(),
        net: "BARRIER".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.50,
        a: [15.0, 1.0],
        b: [15.0, 19.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.zones.push(rect_zone(
        "z-split",
        "GND",
        "F.Cu",
        [2.0, 2.0, 28.0, 18.0],
        [0.30, 0.20],
        0,
    ));

    let rep = doc.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert_eq!(
        rep.zones[0].island_count, 1,
        "only left connected island should remain"
    );
    assert_eq!(
        rep.zones[0].removed_islands, 1,
        "disconnected right island should be removed"
    );
    let left_poly = &doc.zones[0].fill.as_ref().unwrap()[0];
    assert!(
        left_poly.iter().all(|&[x, _]| x < 15.0),
        "no copper should survive on the disconnected right side (x > 15)"
    );

    // With remove_islands = false, both islands remain
    let rep_keep = doc
        .fill_zones(&ZoneFillConfig {
            remove_islands: false,
            ..ZoneFillConfig::default()
        })
        .unwrap();
    assert_eq!(rep_keep.zones[0].island_count, 2);

    // 2. Minimum width filtering: 0.26 mm narrow channel removed when min_width = 0.60 mm
    let mut doc_mw = PcbDoc::new_empty("MinWidthTest", 30.0, 20.0, 2).unwrap();
    doc_mw.nets.push(DocNet {
        id: "net-obs".to_string(),
        name: "OBS".to_string(),
        class: "default".to_string(),
        extra: BTreeMap::new(),
    });
    // Two parallel tracks on y = 9.0 and y = 11.0 (width 0.50, clearance 0.62 -> gap = 2.0 - 0.50 - 1.24 = 0.26 mm < 0.60 mm!)
    doc_mw.tracks.push(DocTrack {
        id: "trk-bot".to_string(),
        net: "OBS".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.50,
        a: [2.0, 9.0],
        b: [28.0, 9.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc_mw.tracks.push(DocTrack {
        id: "trk-top".to_string(),
        net: "OBS".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.50,
        a: [2.0, 11.0],
        b: [28.0, 11.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc_mw.zones.push(rect_zone(
        "z-mw",
        "",
        "F.Cu",
        [3.0, 3.0, 27.0, 17.0],
        [0.62, 0.60],
        0,
    ));
    let rep_mw = doc_mw.fill_zones(&ZoneFillConfig::default()).unwrap();
    // Bulk top and bottom bands survive, but the 0.26 mm middle strip is completely gone!
    assert_eq!(rep_mw.zones[0].island_count, 2);
    for poly in doc_mw.zones[0].fill.as_ref().unwrap() {
        assert!(
            !point_in_polygon([15.0, 10.0], poly),
            "narrow 0.26 mm sliver at (15, 10) must be filtered out by min_width = 0.60 mm"
        );
    }
}

#[test]
fn zone_thermal_relief_spokes_connect_same_net_pads_without_traces_and_pass_drc() {
    let mut doc = PcbDoc::new_empty("ThermalConnectivity", 30.0, 20.0, 2).unwrap();
    doc.footprints.insert(
        "PAD12".to_string(),
        single_pad_fp("PAD12", PadShape::Rect, 1.2, 1.2),
    );
    // Two GND pads connected ONLY by a copper pour (zero tracks, zero vias!)
    place_single_pad(&mut doc, "p-1", "TP1", "PAD12", [8.0, 10.0], "GND");
    place_single_pad(&mut doc, "p-2", "TP2", "PAD12", [22.0, 10.0], "GND");

    // Before adding copper pour, DRC must report GND as Unconnected
    let drc_before = doc.run_drc(&DrcConfig::default()).unwrap();
    assert!(!drc_before.passed());
    assert_eq!(drc_before.nets[0].status, DrcNetConnectivity::Unconnected);

    // Add GND copper pour with 0.25 mm thermal gap and 0.30 mm spokes
    doc.zones.push(rect_zone(
        "z-gnd",
        "GND",
        "F.Cu",
        [2.0, 2.0, 28.0, 18.0],
        [0.25, 0.20],
        0,
    ));
    let rep = doc.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert_eq!(rep.zones[0].island_count, 1);
    assert_eq!(rep.zones[0].thermal_pads, 2);
    assert_eq!(
        rep.zones[0].thermal_spokes, 8,
        "each pad must have 4 thermal spokes"
    );

    let poly = &doc.zones[0].fill.as_ref().unwrap()[0];
    // Verify 4-spoke geometry around TP1 (8.0, 10.0):
    // - Center & 4 orthogonal spoke midpoints at offset 0.60 + 0.125 = 0.725 mm are INSIDE copper
    assert!(point_in_polygon([8.0, 10.0], poly));
    for spoke_pt in [
        [8.0 + 0.725, 10.0],
        [8.0 - 0.725, 10.0],
        [8.0, 10.0 + 0.725],
        [8.0, 10.0 - 0.725],
    ] {
        assert!(
            point_in_polygon(spoke_pt, poly),
            "thermal spoke midpoint {spoke_pt:?} must be copper"
        );
    }
    // - 4 diagonal moat corners at (±0.60, ±0.60) + (±0.12, ±0.12) = (±0.72, ±0.72) are OUTSIDE copper
    for gap_pt in [
        [8.0 + 0.72, 10.0 + 0.72],
        [8.0 - 0.72, 10.0 + 0.72],
        [8.0 + 0.72, 10.0 - 0.72],
        [8.0 - 0.72, 10.0 - 0.72],
    ] {
        assert!(
            !point_in_polygon(gap_pt, poly),
            "thermal relief diagonal gap {gap_pt:?} must be void of copper"
        );
    }

    // After filling, DRC must report GND = Connected with 0 errors and 0 warnings!
    let drc_after = doc.run_drc(&DrcConfig::default()).unwrap();
    assert!(
        drc_after.is_clean(),
        "copper-pour-connected GND pads must pass DRC cleanly: {:?}",
        drc_after.violations
    );
    assert_eq!(drc_after.nets[0].status, DrcNetConnectivity::Connected);
}

/// Bottom copper reaches a top-side part only through a plated barrel: the same pour or track joins
/// through-hole pads and leaves surface pads open.
#[test]
fn bottom_copper_connects_plated_through_pads_but_never_surface_pads() {
    let status = |through: bool, pour: bool| {
        let mut doc = PcbDoc::new_empty("BarrelConnectivity", 30.0, 20.0, 2).unwrap();
        let mut fp = single_pad_fp("PAD16", PadShape::Circle, 1.6, 1.6);
        if through {
            fp.pads[0].kind = PadKind::ThruHole;
            fp.pads[0].drill = Some(0.9);
            fp.pads[0].layers = vec!["*.Cu".to_string(), "*.Mask".to_string()];
        }
        doc.footprints.insert("PAD16".to_string(), fp);
        place_single_pad(&mut doc, "p-1", "TP1", "PAD16", [8.0, 10.0], "GND");
        place_single_pad(&mut doc, "p-2", "TP2", "PAD16", [22.0, 10.0], "GND");
        if pour {
            let area = [2.0, 2.0, 28.0, 18.0];
            doc.zones
                .push(rect_zone("z-gnd", "GND", "B.Cu", area, [0.25, 0.20], 0));
            doc.fill_zones(&ZoneFillConfig::default()).unwrap();
        } else {
            doc.tracks.push(DocTrack {
                id: "trk-gnd".to_string(),
                net: "GND".to_string(),
                layer: "B.Cu".to_string(),
                width: 0.25,
                a: [8.0, 10.0],
                b: [22.0, 10.0],
                arc_mid: None,
                extra: BTreeMap::new(),
            });
        }
        let drc = doc.run_drc(&DrcConfig::default()).unwrap();
        (drc.nets[0].status, drc.passed())
    };
    assert_eq!(status(true, true), (DrcNetConnectivity::Connected, true));
    assert_eq!(status(true, false), (DrcNetConnectivity::Connected, true));
    // The pour touches no surface pad, so its island is removed and no copper is left on the net
    assert_eq!(
        status(false, true),
        (DrcNetConnectivity::Unconnected, false)
    );
    assert_eq!(
        status(false, false),
        (DrcNetConnectivity::OpenCircuit, false)
    );
}

#[test]
fn drc_detects_deliberate_zone_short_clearance_edge_and_cutout_violations() {
    let mut doc = PcbDoc::new_empty("BadZoneDrc", 30.0, 20.0, 2).unwrap();
    doc.board
        .cutouts
        .push(DocCutout::hole("mh-1", [24.0, 15.0], 2.0, false));
    doc.nets.push(DocNet {
        id: "net-sig".to_string(),
        name: "SIG".to_string(),
        class: "default".to_string(),
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "trk-sig".to_string(),
        net: "SIG".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.25,
        a: [5.0, 10.0],
        b: [15.0, 10.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Inject manually crafted violating fills:
    // 1. Short-circuiting track at y = 10.0
    let mut z_short = rect_zone(
        "z-short",
        "GND",
        "F.Cu",
        [6.0, 8.0, 12.0, 12.0],
        [0.25, 0.20],
        0,
    );
    z_short.fill = Some(vec![z_short.poly.clone()]);
    // 2. Clearance violation: edge at y = 10.22 -> gap to track edge (10.125) = 0.095 < 0.25 mm
    let mut z_clr = rect_zone(
        "z-clr",
        "GND",
        "F.Cu",
        [13.0, 10.22, 16.0, 14.0],
        [0.25, 0.20],
        0,
    );
    z_clr.fill = Some(vec![z_clr.poly.clone()]);
    // 3. Edge clearance violation (x = 0.05 < 0.30 mm) and cutout violation (overlaps mh-1 at [24, 15])
    let mut z_edge = rect_zone(
        "z-edge",
        "GND",
        "F.Cu",
        [0.05, 14.0, 26.0, 18.0],
        [0.25, 0.20],
        0,
    );
    z_edge.fill = Some(vec![z_edge.poly.clone()]);

    doc.zones = vec![z_short, z_clr, z_edge];
    let drc = doc
        .run_drc(&DrcConfig {
            check_floating_copper: false,
            ..DrcConfig::default()
        })
        .unwrap();
    assert!(!drc.passed());
    assert!(
        drc.violations
            .iter()
            .any(|v| v.kind == DrcViolationKind::ShortCircuit),
        "expected ShortCircuit for overlapping zone: {:?}",
        drc.violations
    );
    assert!(
        drc.violations
            .iter()
            .any(|v| v.kind == DrcViolationKind::ZoneClearance),
        "expected ZoneClearance for 0.095 mm zone gap: {:?}",
        drc.violations
    );
    assert!(
        drc.violations
            .iter()
            .any(|v| v.kind == DrcViolationKind::EdgeClearance),
        "expected EdgeClearance for 0.05 mm edge gap: {:?}",
        drc.violations
    );
    assert!(
        drc.violations
            .iter()
            .any(|v| v.kind == DrcViolationKind::CutoutClearance),
        "expected CutoutClearance for zone overlapping mounting hole: {:?}",
        drc.violations
    );
}

fn ensure_gnd_through_via(doc: &mut PcbDoc) {
    if doc.vias.iter().any(|v| v.net == "0") {
        return;
    }
    // Find a clean spot along an existing GND ("0") trace where a through-via passes DRC.
    let candidates: Vec<[f64; 2]> = doc
        .tracks
        .iter()
        .filter(|t| t.net == "0")
        .flat_map(|t| [[0.5 * (t.a[0] + t.b[0]), 0.5 * (t.a[1] + t.b[1])], t.a, t.b])
        .collect();
    for pt in candidates {
        let mut trial = doc.clone();
        trial.vias.push(DocVia {
            id: "via-gnd-stitch-test".to_string(),
            net: "0".to_string(),
            x: pt[0],
            y: pt[1],
            drill: 0.30,
            dia: 0.60,
            from: "F.Cu".to_string(),
            to: "B.Cu".to_string(),
            extra: BTreeMap::new(),
        });
        if trial
            .run_drc(&DrcConfig::default())
            .is_ok_and(|r| r.passed())
        {
            *doc = trial;
            return;
        }
    }
}

#[test]
fn tia_carrier_2l_and_4l_zones_export_to_drc_gerber_kicad_svg_under_2s() {
    // 1. 2-layer TIA carrier with both F.Cu and B.Cu GND ("0") pours
    let mut doc2 = PcbDoc::from_tia_carrier(2, true).unwrap();
    ensure_gnd_through_via(&mut doc2);
    doc2.zones.push(rect_zone(
        "z-top-gnd",
        "0",
        "F.Cu",
        [0.0, 0.0, 35.0, 25.0],
        [0.25, 0.20],
        0,
    ));
    doc2.zones.push(rect_zone(
        "z-bot-gnd",
        "0",
        "B.Cu",
        [0.0, 0.0, 35.0, 25.0],
        [0.25, 0.20],
        0,
    ));
    let rep2 = doc2.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert!(
        rep2.elapsed_ms < 2000.0,
        "2L TIA carrier zone fill took {:.1} ms (>= 2000 ms budget)",
        rep2.elapsed_ms
    );
    assert!(
        rep2.total_islands >= 2,
        "expected filled islands on F.Cu & B.Cu: {rep2:?}"
    );
    assert!(rep2.total_copper_area_mm2 > 200.0);
    assert!(
        rep2.zones[0].thermal_spokes > 0,
        "expected thermal relief spokes on F.Cu GND pads"
    );

    // DRC passes cleanly with both copper pours filled
    let drc2 = doc2.run_drc(&DrcConfig::default()).unwrap();
    assert!(
        drc2.passed(),
        "2L TIA carrier with F.Cu & B.Cu pours must pass DRC: {:?}",
        drc2.violations
    );

    // Gerber RS-274X contains G36*..G37* region statements on both copper layers
    let gbr2 = doc2.export_gerber().unwrap();
    for lname in ["F_Cu.gtl", "B_Cu.gbl"] {
        let txt = gbr2.gerber_layers.get(lname).unwrap();
        assert!(
            txt.contains("G36*\n") && txt.contains("G37*\n"),
            "{lname} missing RS-274X G36*/G37* zone region"
        );
    }

    // KiCad .kicad_pcb is balanced S-expr containing zone outlines and filled polygons
    let kicad2 = doc2.export_kicad_pcb().unwrap();
    assert_balanced_sexpr(&kicad2);
    assert!(kicad2.contains("(zone (net "));
    assert!(kicad2.contains("(filled_polygon"));
    assert!(kicad2.contains("(thermal_gap 0.2500)"));
    assert!(kicad2.contains("(thermal_bridge_width 0.3000)"));
    // Both KiCad writers must mark fills as exact outlines, or KiCad widens the copper
    let kicad2_v8 = df_pcb::export_doc_kicad_pcb(&doc2, df_pcb::KicadVersion::V8).unwrap();
    for text in [&kicad2, &kicad2_v8] {
        assert_eq!(
            text.matches("(filled_areas_thickness no)").count(),
            doc2.zones.len()
        );
    }

    // SVG preview includes filled zone polygons
    let svg2 = doc2.render_svg(&SvgPreviewOptions::default()).unwrap();
    assert!(svg2.contains("data-zone=\"z-top-gnd\""));
    assert!(svg2.contains("data-zone=\"z-bot-gnd\""));

    // 2. 4-layer TIA carrier with solid GND plane on In1.Cu
    let mut doc4 = PcbDoc::from_tia_carrier(4, true).unwrap();
    ensure_gnd_through_via(&mut doc4);
    doc4.zones.push(rect_zone(
        "z-in1-gnd",
        "0",
        "In1.Cu",
        [0.0, 0.0, 35.0, 25.0],
        [0.25, 0.20],
        0,
    ));
    let rep4 = doc4.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert!(rep4.elapsed_ms < 2000.0);
    assert_eq!(rep4.zones[0].island_count, 1);
    assert!(
        rep4.zones[0].copper_area_mm2 > 600.0,
        "In1.Cu GND plane area unexpectedly small: {:.2} mm^2",
        rep4.zones[0].copper_area_mm2
    );
    let drc4 = doc4.run_drc(&DrcConfig::default()).unwrap();
    assert!(
        drc4.passed(),
        "4L TIA carrier with In1.Cu GND plane must pass DRC: {:?}",
        drc4.violations
    );
    let gbr4 = doc4.export_gerber().unwrap();
    let in1_gbr = gbr4
        .gerber_layers
        .get("In1_Cu.g1")
        .expect("4L Gerber must include In1_Cu.g1");
    assert!(in1_gbr.contains("G36*\n") && in1_gbr.contains("G37*\n"));
    let kicad4 = doc4.export_kicad_pcb().unwrap();
    assert_balanced_sexpr(&kicad4);
    assert!(kicad4.contains("(layer \"In1.Cu\")"));
    assert!(kicad4.contains("(filled_polygon"));
}

#[test]
fn drc_floating_zone_island_reports_area_in_mm2_separate_from_trace_length() {
    let mut doc = PcbDoc::new_empty("FloatingZoneUnit", 40.0, 30.0, 2).unwrap();
    doc.footprints.insert(
        "PAD10".to_string(),
        single_pad_fp("PAD10", PadShape::Rect, 1.0, 1.0),
    );
    // Two GND pads connected together at the left; floating islands sit isolated on the right.
    place_single_pad(&mut doc, "p-1", "TP1", "PAD10", [5.0, 15.0], "GND");
    place_single_pad(&mut doc, "p-2", "TP2", "PAD10", [10.0, 15.0], "GND");
    doc.tracks.push(DocTrack {
        id: "trk-gnd-conn".to_string(),
        net: "GND".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.25,
        a: [5.0, 15.0],
        b: [10.0, 15.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // 1. Standalone floating copper pour island (4 x 3 = 12.0 mm^2) on F.Cu
    let mut z_float = rect_zone(
        "z-float-only",
        "GND",
        "F.Cu",
        [20.0, 5.0, 24.0, 8.0],
        [0.25, 0.20],
        0,
    );
    z_float.fill = Some(vec![z_float.poly.clone()]);
    doc.zones.push(z_float);

    // 2. Two floating pour islands stitched together by a via (no trace, no pin):
    //    F.Cu 2 x 2 = 4.0 mm^2 + B.Cu 3 x 2 = 6.0 mm^2 -> total 10.0 mm^2
    let mut z_via_top = rect_zone(
        "z-via-top",
        "GND",
        "F.Cu",
        [30.0, 5.0, 32.0, 7.0],
        [0.25, 0.20],
        0,
    );
    z_via_top.fill = Some(vec![z_via_top.poly.clone()]);
    let mut z_via_bot = rect_zone(
        "z-via-bot",
        "GND",
        "B.Cu",
        [30.0, 5.0, 33.0, 7.0],
        [0.25, 0.20],
        0,
    );
    z_via_bot.fill = Some(vec![z_via_bot.poly.clone()]);
    doc.zones.push(z_via_top);
    doc.zones.push(z_via_bot);
    doc.vias.push(DocVia {
        id: "via-float-stitch".to_string(),
        net: "GND".to_string(),
        x: 31.0,
        y: 6.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });

    // 3. Standalone floating trace (length 5.0 mm) on F.Cu
    doc.tracks.push(DocTrack {
        id: "trk-float-only".to_string(),
        net: "GND".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.25,
        a: [20.0, 22.0],
        b: [25.0, 22.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // 4. Floating trace (length 4.0 mm) touching a floating pour island (2 x 2 = 4.0 mm^2) on B.Cu
    doc.tracks.push(DocTrack {
        id: "trk-float-mixed".to_string(),
        net: "GND".to_string(),
        layer: "B.Cu".to_string(),
        width: 0.25,
        a: [28.0, 22.0],
        b: [32.0, 22.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    let mut z_mixed = rect_zone(
        "z-float-mixed",
        "GND",
        "B.Cu",
        [31.0, 21.0, 33.0, 23.0],
        [0.25, 0.20],
        0,
    );
    z_mixed.fill = Some(vec![z_mixed.poly.clone()]);
    doc.zones.push(z_mixed);

    let drc = doc.run_drc(&DrcConfig::default()).unwrap();
    assert!(
        drc.passed(),
        "floating islands should be warnings only: {:?}",
        drc.violations
    );
    let floats = drc.violations_by_kind(DrcViolationKind::FloatingCopper);
    assert_eq!(floats.len(), 4, "expected 4 floating roots: {floats:?}");
    for v in &floats {
        assert_eq!(v.severity, DrcSeverity::Warning);
    }

    // Standalone pour island: reported in mm^2 with area 12.0, NOT length in mm
    let zone_only = floats
        .iter()
        .find(|v| (v.position_mm[0] - 20.0).abs() < 1e-3 && (v.position_mm[1] - 5.0).abs() < 1e-3)
        .expect("missing standalone floating zone warning");
    assert_eq!(zone_only.unit, "mm^2");
    assert!((zone_only.actual_value - 12.0).abs() < 1e-6);
    assert!(
        zone_only.message.contains("area 12.000 mm^2") && !zone_only.message.contains("length"),
        "unexpected floating pour message: {}",
        zone_only.message
    );

    // Via-stitched dual pour islands: reported in mm^2 with combined area 10.0
    let zone_via = floats
        .iter()
        .find(|v| (v.position_mm[0] - 30.0).abs() < 1e-3 && (v.position_mm[1] - 5.0).abs() < 1e-3)
        .expect("missing via-stitched floating zone warning");
    assert_eq!(zone_via.unit, "mm^2");
    assert!(
        (zone_via.actual_value - 10.0).abs() < 1e-6,
        "expected combined area 10.0 mm^2, got {}",
        zone_via.actual_value
    );
    assert!(zone_via.message.contains("area 10.000 mm^2"));

    // Standalone trace: still reported in mm with length 5.0
    let trace_only = floats
        .iter()
        .find(|v| (v.position_mm[0] - 22.5).abs() < 1e-3 && (v.position_mm[1] - 22.0).abs() < 1e-3)
        .expect("missing standalone floating trace warning");
    assert_eq!(trace_only.unit, "mm");
    assert!((trace_only.actual_value - 5.0).abs() < 1e-6);
    assert!(trace_only.message.contains("length 5.000 mm"));

    // Mixed trace + pour island: keeps trace length (4.0 mm) separate from pour area (4.0 mm^2)
    let mixed = floats
        .iter()
        .find(|v| (v.position_mm[0] - 30.0).abs() < 1e-3 && (v.position_mm[1] - 22.0).abs() < 1e-3)
        .expect("missing mixed floating island warning");
    assert_eq!(mixed.unit, "mm");
    assert!((mixed.actual_value - 4.0).abs() < 1e-6);
    assert!(
        mixed.message.contains("trace length 4.000 mm")
            && mixed.message.contains("pour area 4.000 mm^2"),
        "unexpected mixed floating message: {}",
        mixed.message
    );
}

#[test]
fn zone_fill_rejects_degenerate_arc_missing_footprint_and_unknown_via_layer_and_carves_valid_arc() {
    // 1. Degenerate (collinear) arc track must be rejected, never silently skipped
    let mut doc_arc = PcbDoc::new_empty("BadArcFill", 30.0, 20.0, 2).unwrap();
    doc_arc.nets.push(DocNet {
        id: "net-sig".to_string(),
        name: "SIG".to_string(),
        class: "default".to_string(),
        extra: BTreeMap::new(),
    });
    doc_arc.tracks.push(DocTrack {
        id: "trk-bad-arc".to_string(),
        net: "SIG".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.30,
        a: [8.0, 10.0],
        b: [22.0, 10.0],
        arc_mid: Some([15.0, 10.0]), // collinear
        extra: BTreeMap::new(),
    });
    doc_arc.zones.push(rect_zone(
        "z-gnd",
        "GND",
        "F.Cu",
        [2.0, 2.0, 28.0, 18.0],
        [0.25, 0.20],
        0,
    ));
    let arc_err = doc_arc
        .fill_zones(&ZoneFillConfig::default())
        .expect_err("degenerate arc_mid must fail fill_zones");
    assert!(
        arc_err
            .iter()
            .any(|e| e.path.as_deref() == Some("tracks[0].arc_mid")),
        "expected tracks[0].arc_mid error, got {arc_err:?}"
    );

    // 2. Valid curved arc track is carved with clearance and passes DRC cleanly
    doc_arc.tracks[0].arc_mid = Some([15.0, 14.0]);
    doc_arc.vias.push(DocVia {
        id: "via-gnd-anchor".to_string(),
        net: "GND".to_string(),
        x: 5.0,
        y: 5.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    });
    let rep_arc = doc_arc.fill_zones(&ZoneFillConfig::default()).unwrap();
    assert!(rep_arc.total_islands >= 1);
    let fill_polys = doc_arc.zones[0].fill.as_ref().unwrap();
    assert!(
        fill_polys
            .iter()
            .all(|p| !point_in_polygon([15.0, 14.0], p)),
        "other-net arc midpoint must be carved out of copper pour"
    );
    let drc_arc = doc_arc
        .run_drc(&DrcConfig {
            check_floating_copper: false,
            ..DrcConfig::default()
        })
        .unwrap();
    assert!(
        drc_arc.passed(),
        "valid arc cutout must pass DRC cleanly: {:?}",
        drc_arc.violations
    );

    // 3. Part with missing footprint_ref must be rejected, never silently skipped
    let mut doc_fp = PcbDoc::new_empty("MissingFpFill", 30.0, 20.0, 2).unwrap();
    place_single_pad(&mut doc_fp, "p-bad", "U1", "MISSING_FP", [15.0, 10.0], "");
    doc_fp.zones.push(rect_zone(
        "z-gnd",
        "",
        "F.Cu",
        [2.0, 2.0, 28.0, 18.0],
        [0.25, 0.20],
        0,
    ));
    let fp_err = doc_fp
        .fill_zones(&ZoneFillConfig::default())
        .expect_err("missing footprint_ref must fail fill_zones");
    assert!(
        fp_err
            .iter()
            .any(|e| e.path.as_deref() == Some("parts[0].footprint_ref")),
        "expected parts[0].footprint_ref error, got {fp_err:?}"
    );

    // 4. Via referencing copper layer absent from stackup must be rejected, never silently skipped
    let mut doc_via = PcbDoc::new_empty("BadViaFill", 30.0, 20.0, 2).unwrap();
    doc_via.vias.push(DocVia {
        id: "via-bad-layer".to_string(),
        net: "GND".to_string(),
        x: 15.0,
        y: 10.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".to_string(),
        to: "In1.Cu".to_string(), // absent in 2-layer stackup
        extra: BTreeMap::new(),
    });
    doc_via.zones.push(rect_zone(
        "z-gnd",
        "",
        "F.Cu",
        [2.0, 2.0, 28.0, 18.0],
        [0.25, 0.20],
        0,
    ));
    let via_err = doc_via
        .fill_zones(&ZoneFillConfig::default())
        .expect_err("via with layer missing from stackup must fail fill_zones");
    assert!(
        via_err
            .iter()
            .any(|e| e.path.as_deref() == Some("vias[0].to")),
        "expected vias[0].to error, got {via_err:?}"
    );
}
