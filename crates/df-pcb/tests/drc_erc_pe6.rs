//! Comprehensive PE.6 DRC & ERC integration tests:
//! 1. Deliberate faulty board covering EVERY required DRC violation kind:
//!    - trace-to-trace clearance & short circuit
//!    - trace-to-pad clearance & true-shape short circuit
//!    - pad-to-pad clearance & short circuit
//!    - copper-to-edge clearance (track + true-shape pad)
//!    - cutout / mounting-hole clearance
//!    - drill diameter (via & THT pad)
//!    - annular ring (via & THT pad)
//!    - component courtyard overlap & out-of-board placement
//!    - silkscreen-to-pad clearance (both footprint graphics and board text)
//!    - unconnected net & open circuit
//!    - trace width min/max & IPC-2221B voltage clearance
//! 2. Deliberate faulty ERC board covering:
//!    - schematic unconnected pin + single-pin dangling net + `no_connect` exemption
//!    - schematic output-to-output & power_out-to-output driver conflicts
//!    - schematic-to-PCB net mismatch & PCB-side output-to-output conflict detection
//!    - PCB part `pin_types` unconnected pin & output-to-output conflict with pad world coordinates
//! 3. PLAN.md §8.1 regression fixture reproducing the old PE.3 saved-board faults
//!    (`R_OUT` overlapping `X_TIA` pads + `IN-` trace crossing `IN+`/`VEE` pads)
//! 4. Built-in example board zero-error DRC lock (`tia_carrier` 2L, `tia_carrier` 4L, `empty` 2L)
//!    and real connector footprints (`J_BIAS`, `J_OUT`) with pin 1 markers
//! 5. Waiver lifecycle (mandatory reason validation, JSON round-trip, active error reduction)
//! 6. Configurable rules & net classes live effect on DRC outcomes.

use df_pcb::{
    run_doc_audit, run_erc, violation_fingerprint_drc, violation_fingerprint_erc, BoardSide,
    DocCourtyard, DocCutout, DocDrcWaiver, DocFootprint, DocFootprintGraphic, DocNet, DocNetClass,
    DocOutlineSegment, DocPad, DocPart, DocSchPin, DocSchSymbol, DocText, DocTrack, DocVia,
    DrcConfig, DrcSeverity, DrcViolationKind, ErcPinType, ErcViolationKind, PadKind, PadShape,
    PcbDoc,
};
use std::collections::BTreeMap;

fn smd_pad(num: &str, x: f64, y: f64, w: f64, h: f64) -> DocPad {
    DocPad {
        num: num.to_string(),
        kind: PadKind::Smd,
        shape: PadShape::Rect,
        x,
        y,
        rot: 0.0,
        w,
        h,
        drill: None,
        roundrect_ratio: None,
        layers: vec![
            "F.Cu".to_string(),
            "F.Mask".to_string(),
            "F.Paste".to_string(),
        ],
        extra: BTreeMap::new(),
    }
}

fn tht_pad(num: &str, x: f64, y: f64, dia: f64, drill: f64) -> DocPad {
    DocPad {
        num: num.to_string(),
        kind: PadKind::ThruHole,
        shape: PadShape::Circle,
        x,
        y,
        rot: 0.0,
        w: dia,
        h: dia,
        drill: Some(drill),
        roundrect_ratio: None,
        layers: vec!["*.Cu".to_string(), "*.Mask".to_string()],
        extra: BTreeMap::new(),
    }
}

fn add_net(doc: &mut PcbDoc, id: &str, name: &str, class: &str) {
    doc.nets.push(DocNet {
        id: id.to_string(),
        name: name.to_string(),
        class: class.to_string(),
        extra: BTreeMap::new(),
    });
}

fn make_part(
    id: &str,
    refdes: &str,
    fp_ref: &str,
    pos: [f64; 2],
    pad_nets: BTreeMap<String, String>,
) -> DocPart {
    DocPart {
        id: id.to_string(),
        refdes: refdes.to_string(),
        value: String::new(),
        mpn: String::new(),
        footprint_ref: fp_ref.to_string(),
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
    }
}

#[test]
fn deliberate_faulty_pcb_doc_catches_every_required_drc_violation_kind() {
    let mut doc = PcbDoc::new_empty("PE6_Faulty_DRC", 80.0, 40.0, 2).unwrap();
    doc.rules.min_trace_width_mm = 0.15;
    doc.rules.max_trace_width_mm = Some(1.00);
    doc.rules.min_clearance_mm = 0.15;
    doc.rules.edge_clearance_mm = 0.30;
    doc.rules.min_hole_to_copper_mm = 0.30;
    doc.rules.silkscreen_clearance_mm = 0.15;
    doc.rules.min_via_drill_mm = 0.30;
    doc.rules.min_via_dia_mm = 0.60;
    doc.rules.min_annular_ring_mm = 0.125;
    doc.rules.net_classes.insert(
        "hv_250v".to_string(),
        DocNetClass {
            description: "250 V class (IPC-2221B ExternalCoated requires 0.40 mm)".to_string(),
            trace_width_mm: Some(0.25),
            clearance_mm: Some(0.20),
            via_drill_mm: None,
            via_dia_mm: None,
            diff_pair_gap_mm: None,
            max_voltage_v: Some(250.0),
            extra: BTreeMap::new(),
        },
    );

    doc.board
        .cutouts
        .push(DocCutout::hole("mh-fault", [50.0, 32.0], 2.4, false));

    for (id, name, cls) in [
        ("n-tt-a", "TT_A", "default"),
        ("n-tt-b", "TT_B", "default"),
        ("n-tp-a", "TP_A", "default"),
        ("n-tp-b", "TP_B", "default"),
        ("n-edge", "EDGE_NET", "default"),
        ("n-cut", "CUT_NET", "default"),
        ("n-via", "VIA_NET", "default"),
        ("n-unconn", "UNCONN_NET", "default"),
        ("n-silk", "SILK_NET", "default"),
        ("n-w", "W_NET", "default"),
        ("n-open", "OPEN_NET", "default"),
        ("n-ppa", "PP_A", "default"),
        ("n-ppb", "PP_B", "default"),
        ("n-sha", "SHORT_A", "default"),
        ("n-shb", "SHORT_B", "default"),
        ("n-hv", "HV_NET", "hv_250v"),
        ("n-hvp", "HV_PEER", "default"),
        ("n-pedge", "PAD_EDGE_NET", "default"),
    ] {
        add_net(&mut doc, id, name, cls);
    }

    // 1. Standard 1-pad rectangular SMD footprint (2.0 x 1.0 mm)
    doc.footprints.insert(
        "FP_RECT".to_string(),
        DocFootprint {
            name: "FP_RECT".to_string(),
            description: "1-pad rect SMD".to_string(),
            tags: Vec::new(),
            pads: vec![smd_pad("1", 0.0, 0.0, 2.0, 1.0)],
            courtyard: Some(DocCourtyard {
                min_x: -1.4,
                min_y: -0.9,
                max_x: 1.4,
                max_y: 0.9,
                extra: BTreeMap::new(),
            }),
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );

    // 2. Bad THT pad footprint: drill 0.20 < 0.30 (PadDrill) & ring (0.36-0.20)/2 = 0.08 < 0.125 (PadAnnularRing)
    doc.footprints.insert(
        "FP_BAD_THT".to_string(),
        DocFootprint {
            name: "FP_BAD_THT".to_string(),
            description: "undersized THT drill and annular ring".to_string(),
            tags: Vec::new(),
            pads: vec![tht_pad("1", 0.0, 0.0, 0.36, 0.20)],
            courtyard: Some(DocCourtyard {
                min_x: -0.8,
                min_y: -0.8,
                max_x: 0.8,
                max_y: 0.8,
                extra: BTreeMap::new(),
            }),
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );

    // 3. Footprint with silkscreen line deliberately running across its own exposed pad
    doc.footprints.insert(
        "FP_BAD_SILK".to_string(),
        DocFootprint {
            name: "FP_BAD_SILK".to_string(),
            description: "silkscreen crossing exposed SMD pad".to_string(),
            tags: Vec::new(),
            pads: vec![smd_pad("1", 0.0, 0.0, 1.2, 1.0)],
            courtyard: Some(DocCourtyard {
                min_x: -1.0,
                min_y: -1.0,
                max_x: 1.0,
                max_y: 1.0,
                extra: BTreeMap::new(),
            }),
            graphics: vec![DocFootprintGraphic {
                kind: "line".to_string(),
                layer: "F.SilkS".to_string(),
                a: Some([-0.9, 0.0]),
                b: Some([0.9, 0.0]),
                center: None,
                radius: None,
                poly: Vec::new(),
                width: 0.12,
                extra: BTreeMap::new(),
            }],
            extra: BTreeMap::new(),
        },
    );

    // 4. Tight 2-pad SMD footprint with true-shape pad-to-pad clearance = 0.10 mm < 0.15 mm (no short)
    doc.footprints.insert(
        "FP_PP_TIGHT".to_string(),
        DocFootprint {
            name: "FP_PP_TIGHT".to_string(),
            description: "2-pad rect SMD with 0.10 mm true-shape gap".to_string(),
            tags: Vec::new(),
            pads: vec![
                smd_pad("1", -1.05, 0.0, 2.0, 1.0),
                smd_pad("2", 1.05, 0.0, 2.0, 1.0),
            ],
            courtyard: Some(DocCourtyard {
                min_x: -2.4,
                min_y: -0.9,
                max_x: 2.4,
                max_y: 0.9,
                extra: BTreeMap::new(),
            }),
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );

    // Zone A (x: 4..16, y: 6..10): Trace-to-trace clearance violation (gap = 0.06 mm < 0.15 mm)
    doc.parts.push(make_part(
        "p-tta1",
        "U_TTA1",
        "FP_RECT",
        [5.0, 6.0],
        BTreeMap::from([("1".into(), "TT_A".into())]),
    ));
    doc.parts.push(make_part(
        "p-tta2",
        "U_TTA2",
        "FP_RECT",
        [15.0, 6.0],
        BTreeMap::from([("1".into(), "TT_A".into())]),
    ));
    doc.parts.push(make_part(
        "p-ttb1",
        "U_TTB1",
        "FP_RECT",
        [5.0, 10.0],
        BTreeMap::from([("1".into(), "TT_B".into())]),
    ));
    doc.parts.push(make_part(
        "p-ttb2",
        "U_TTB2",
        "FP_RECT",
        [15.0, 10.0],
        BTreeMap::from([("1".into(), "TT_B".into())]),
    ));
    doc.tracks.push(DocTrack {
        id: "t-tta".into(),
        net: "TT_A".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [5.0, 6.0],
        b: [15.0, 6.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-ttb-1".into(),
        net: "TT_B".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [5.0, 10.0],
        b: [8.0, 6.31], // centerline sep 0.31 - 0.25 = 0.06 mm < 0.15 mm
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-ttb-2".into(),
        net: "TT_B".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [8.0, 6.31],
        b: [12.0, 6.31],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-ttb-3".into(),
        net: "TT_B".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [12.0, 6.31],
        b: [15.0, 10.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone B (x: 5..15, y: 18..22): True-shape trace-to-pad clearance violation
    // Pad U_TPA at (10, 18) has width 2.0, height 1.0 -> top edge at y = 18.50.
    // Foreign trace TP_B passes at y = 18.68, width 0.25 -> edge at 18.555 -> gap = 0.055 mm < 0.15 mm!
    // (Round pad radius 0.25 would see y = 18.25 -> gap = 0.305 mm and miss it!)
    doc.parts.push(make_part(
        "p-tpa",
        "U_TPA",
        "FP_RECT",
        [10.0, 18.0],
        BTreeMap::from([("1".into(), "TP_A".into())]),
    ));
    doc.parts.push(make_part(
        "p-tpb1",
        "U_TPB1",
        "FP_RECT",
        [5.0, 22.0],
        BTreeMap::from([("1".into(), "TP_B".into())]),
    ));
    doc.parts.push(make_part(
        "p-tpb2",
        "U_TPB2",
        "FP_RECT",
        [15.0, 22.0],
        BTreeMap::from([("1".into(), "TP_B".into())]),
    ));
    doc.tracks.push(DocTrack {
        id: "t-tpb-1".into(),
        net: "TP_B".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [5.0, 22.0],
        b: [8.0, 18.68],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-tpb-2".into(),
        net: "TP_B".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [8.0, 18.68],
        b: [12.0, 18.68],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-tpb-3".into(),
        net: "TP_B".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [12.0, 18.68],
        b: [15.0, 22.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone C (x: 25..35, y: 38..39.8): Copper-to-edge clearance violation near y = 40.0 mm
    doc.parts.push(make_part(
        "p-edge1",
        "U_E1",
        "FP_RECT",
        [25.0, 36.0],
        BTreeMap::from([("1".into(), "EDGE_NET".into())]),
    ));
    doc.parts.push(make_part(
        "p-edge2",
        "U_E2",
        "FP_RECT",
        [35.0, 36.0],
        BTreeMap::from([("1".into(), "EDGE_NET".into())]),
    ));
    doc.tracks.push(DocTrack {
        id: "t-edge-1".into(),
        net: "EDGE_NET".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [25.0, 36.0],
        b: [25.0, 39.80], // gap to top edge 40.0 = 0.20 - 0.125 = 0.075 mm < 0.30 mm
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-edge-2".into(),
        net: "EDGE_NET".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [25.0, 39.80],
        b: [35.0, 39.80],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-edge-3".into(),
        net: "EDGE_NET".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [35.0, 39.80],
        b: [35.0, 36.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone D (x: 46..54, y: 30..34): Mounting hole cutout clearance violation near mh-fault [50, 32] D=2.4
    doc.tracks.push(DocTrack {
        id: "t-cut".into(),
        net: "CUT_NET".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [46.0, 30.6],
        b: [54.0, 30.6], // dist to center = 1.4, R=1.2, hw=0.125 -> gap = 0.075 < 0.30 mm
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone E (x: 26, y: 20): Bad via drill (0.15 < 0.30) + annular ring (0.075 < 0.125) + bad THT pad
    doc.vias.push(DocVia {
        id: "via-bad".into(),
        net: "VIA_NET".into(),
        x: 26.0,
        y: 20.0,
        drill: 0.15,
        dia: 0.30, // ring = 0.075 < 0.125, dia = 0.30 < 0.60, drill = 0.15 < 0.30
        from: "F.Cu".into(),
        to: "B.Cu".into(),
        extra: BTreeMap::new(),
    });
    doc.parts.push(make_part(
        "p-tht-bad",
        "J_BAD_THT",
        "FP_BAD_THT",
        [31.0, 20.0],
        BTreeMap::from([("1".into(), "VIA_NET".into())]),
    ));

    // Zone F (x: 26..27.5, y: 8): Courtyard overlap (2 parts 1.6 mm apart, courtyard width 2.8 mm!)
    doc.parts.push(make_part(
        "p-cy1",
        "U_CY1",
        "FP_RECT",
        [26.0, 8.0],
        BTreeMap::new(),
    ));
    doc.parts.push(make_part(
        "p-cy2",
        "U_CY2",
        "FP_RECT",
        [27.6, 8.0],
        BTreeMap::new(),
    ));

    // Zone G (x: 42, y: 12): Silkscreen-to-pad violation (footprint graphic + board silkscreen text)
    doc.parts.push(make_part(
        "p-silk",
        "U_SILK",
        "FP_BAD_SILK",
        [42.0, 12.0],
        BTreeMap::from([("1".into(), "SILK_NET".into())]),
    ));
    doc.texts.push(DocText {
        id: "txt-over-pad".into(),
        text: "REV1".into(),
        layer: "F.SilkS".into(),
        x: 5.0,
        y: 6.0, // sits directly on top of U_TTA1 pad!
        size: 1.0,
        thickness: 0.15,
        rot: 0.0,
        extra: BTreeMap::new(),
    });

    // Zone H (x: 42..52, y: 22): Completely unconnected 2-pin net
    doc.parts.push(make_part(
        "p-un1",
        "U_UN1",
        "FP_RECT",
        [42.0, 22.0],
        BTreeMap::from([("1".into(), "UNCONN_NET".into())]),
    ));
    doc.parts.push(make_part(
        "p-un2",
        "U_UN2",
        "FP_RECT",
        [52.0, 22.0],
        BTreeMap::from([("1".into(), "UNCONN_NET".into())]),
    ));

    // Zone I (x: 60..72, y: 5): TraceWidthMin (0.08 < 0.15) & TraceWidthMax (1.30 > 1.00)
    doc.parts.push(make_part(
        "p-w1",
        "U_W1",
        "FP_RECT",
        [60.0, 5.0],
        BTreeMap::from([("1".into(), "W_NET".into())]),
    ));
    doc.parts.push(make_part(
        "p-w2",
        "U_W2",
        "FP_RECT",
        [72.0, 5.0],
        BTreeMap::from([("1".into(), "W_NET".into())]),
    ));
    doc.tracks.push(DocTrack {
        id: "t-w-min".into(),
        net: "W_NET".into(),
        layer: "F.Cu".into(),
        width: 0.08,
        a: [60.0, 5.0],
        b: [66.0, 5.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-w-max".into(),
        net: "W_NET".into(),
        layer: "F.Cu".into(),
        width: 1.30,
        a: [66.0, 5.0],
        b: [72.0, 5.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone J (x: 60..72, y: 12): Open circuit (partially routed 3-pin net; U_O3 left disconnected)
    doc.parts.push(make_part(
        "p-o1",
        "U_O1",
        "FP_RECT",
        [60.0, 12.0],
        BTreeMap::from([("1".into(), "OPEN_NET".into())]),
    ));
    doc.parts.push(make_part(
        "p-o2",
        "U_O2",
        "FP_RECT",
        [66.0, 12.0],
        BTreeMap::from([("1".into(), "OPEN_NET".into())]),
    ));
    doc.parts.push(make_part(
        "p-o3",
        "U_O3",
        "FP_RECT",
        [72.0, 12.0],
        BTreeMap::from([("1".into(), "OPEN_NET".into())]),
    ));
    doc.tracks.push(DocTrack {
        id: "t-open-partial".into(),
        net: "OPEN_NET".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [60.0, 12.0],
        b: [66.0, 12.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone K (x: 65, y: 20): True-shape pad-to-pad clearance violation (0.10 mm < 0.15 mm, non-short)
    doc.parts.push(make_part(
        "p-pp",
        "U_PP",
        "FP_PP_TIGHT",
        [65.0, 20.0],
        BTreeMap::from([("1".into(), "PP_A".into()), ("2".into(), "PP_B".into())]),
    ));

    // Zone L (x: 60..72, y: 26..32): Direct crossing trace-to-trace ShortCircuit at (66, 29)
    doc.parts.push(make_part(
        "p-sa1",
        "U_SA1",
        "FP_RECT",
        [60.0, 29.0],
        BTreeMap::from([("1".into(), "SHORT_A".into())]),
    ));
    doc.parts.push(make_part(
        "p-sa2",
        "U_SA2",
        "FP_RECT",
        [72.0, 29.0],
        BTreeMap::from([("1".into(), "SHORT_A".into())]),
    ));
    doc.parts.push(make_part(
        "p-sb1",
        "U_SB1",
        "FP_RECT",
        [66.0, 26.0],
        BTreeMap::from([("1".into(), "SHORT_B".into())]),
    ));
    doc.parts.push(make_part(
        "p-sb2",
        "U_SB2",
        "FP_RECT",
        [66.0, 32.0],
        BTreeMap::from([("1".into(), "SHORT_B".into())]),
    ));
    doc.tracks.push(DocTrack {
        id: "t-sha".into(),
        net: "SHORT_A".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [60.0, 29.0],
        b: [72.0, 29.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-shb".into(),
        net: "SHORT_B".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [66.0, 26.0],
        b: [66.0, 32.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone M (x: 59..69, y: 36..38): IPC-2221B voltage clearance (250 V -> 0.40 mm required;
    // trace passes 0.275 mm from HV_NET pad: satisfies 0.20 mm rule but violates 0.40 mm IPC-2221B)
    doc.parts.push(make_part(
        "p-hv",
        "U_HV",
        "FP_RECT",
        [64.0, 36.0],
        BTreeMap::from([("1".into(), "HV_NET".into())]),
    ));
    doc.parts.push(make_part(
        "p-hvp1",
        "U_HVP1",
        "FP_RECT",
        [59.0, 38.0],
        BTreeMap::from([("1".into(), "HV_PEER".into())]),
    ));
    doc.parts.push(make_part(
        "p-hvp2",
        "U_HVP2",
        "FP_RECT",
        [69.0, 38.0],
        BTreeMap::from([("1".into(), "HV_PEER".into())]),
    ));
    doc.tracks.push(DocTrack {
        id: "t-hvp-1".into(),
        net: "HV_PEER".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [59.0, 38.0],
        b: [62.0, 36.90],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-hvp-2".into(),
        net: "HV_PEER".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [62.0, 36.90],
        b: [66.0, 36.90],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "t-hvp-3".into(),
        net: "HV_PEER".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [66.0, 36.90],
        b: [69.0, 38.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    // Zone N (x: 78.85, y: 20): True-shape pad edge clearance (pad right edge 79.85 -> 0.15 mm < 0.30 mm)
    // and out-of-board courtyard placement (courtyard right edge 80.25 > 80.0 mm)
    doc.parts.push(make_part(
        "p-pedge",
        "U_PAD_EDGE",
        "FP_RECT",
        [78.85, 20.0],
        BTreeMap::from([("1".into(), "PAD_EDGE_NET".into())]),
    ));

    let report = doc.run_drc(&DrcConfig::default()).expect("run_drc");
    assert!(!report.passed());

    for expected_kind in [
        DrcViolationKind::TraceWidthMin,
        DrcViolationKind::TraceWidthMax,
        DrcViolationKind::TraceToTraceClearance,
        DrcViolationKind::TraceToPadClearance,
        DrcViolationKind::PadToPadClearance,
        DrcViolationKind::ShortCircuit,
        DrcViolationKind::OpenCircuit,
        DrcViolationKind::UnconnectedNet,
        DrcViolationKind::EdgeClearance,
        DrcViolationKind::CutoutClearance,
        DrcViolationKind::ViaDrill,
        DrcViolationKind::ViaAnnularRing,
        DrcViolationKind::PadDrill,
        DrcViolationKind::PadAnnularRing,
        DrcViolationKind::PlacementViolation,
        DrcViolationKind::SilkscreenToPadClearance,
        DrcViolationKind::VoltageClearance,
    ] {
        let found = report.violations_by_kind(expected_kind);
        assert!(
            !found.is_empty(),
            "expected DRC violation kind {expected_kind:?}, but found none. All violations: {:?}",
            report.violations
        );
    }

    // Verify true-shape pad edge clearance is specifically caught alongside track edge clearance
    let edge_viols = report.violations_by_kind(DrcViolationKind::EdgeClearance);
    assert!(
        edge_viols
            .iter()
            .any(|v| v.message.contains("pad U_PAD_EDGE.1")),
        "expected true-shape pad edge clearance on U_PAD_EDGE.1, got {edge_viols:?}"
    );
    assert!(
        edge_viols.iter().any(|v| v.net == "EDGE_NET"),
        "expected track edge clearance on EDGE_NET, got {edge_viols:?}"
    );

    // Verify pure non-short PadToPadClearance on U_PP.1 <-> U_PP.2
    let pp_viols = report.violations_by_kind(DrcViolationKind::PadToPadClearance);
    assert!(
        pp_viols.iter().any(|v| v.message.contains("U_PP.1")
            && v.message.contains("U_PP.2")
            && v.actual_value > 0.0),
        "expected non-short PadToPadClearance on U_PP.1 <-> U_PP.2, got {pp_viols:?}"
    );

    // Both footprint silkscreen graphic and board text over pad must be caught
    let silk_viols = report.violations_by_kind(DrcViolationKind::SilkscreenToPadClearance);
    assert!(
        silk_viols.len() >= 2,
        "expected >= 2 silkscreen-to-pad violations (footprint graphic + board text), got {silk_viols:?}"
    );
}

#[test]
fn deliberate_faulty_erc_catches_unconnected_pins_and_output_output_conflicts() {
    let mut doc = PcbDoc::new_empty("PE6_Faulty_ERC", 40.0, 30.0, 2).unwrap();
    for (id, name) in [
        ("n-bus", "BUS_SIG"),
        ("n-dng", "DANGLING_NET"),
        ("n-pwr", "PWR_BUS"),
        ("n-ok", "GOOD_SIG"),
    ] {
        add_net(&mut doc, id, name, "default");
    }

    doc.footprints.insert(
        "IC2".to_string(),
        DocFootprint {
            name: "IC2".to_string(),
            description: "2-pin IC".to_string(),
            tags: Vec::new(),
            pads: vec![
                smd_pad("1", -1.0, 0.0, 0.8, 0.8),
                smd_pad("2", 1.0, 0.0, 0.8, 0.8),
                smd_pad("3", 0.0, 1.5, 0.8, 0.8),
            ],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );

    // PCB parts matching schematic symbols (for world coordinate mapping) + PCB-only typed conflict
    let mut u1 = make_part(
        "p-u1",
        "U1",
        "IC2",
        [10.0, 15.0],
        BTreeMap::from([
            ("1".into(), "BUS_SIG".into()),
            ("2".into(), "GOOD_SIG".into()),
        ]),
    );
    u1.pin_types.insert("1".to_string(), ErcPinType::Output);
    doc.parts.push(u1);

    let mut u2 = make_part(
        "p-u2",
        "U2",
        "IC2",
        [20.0, 15.0],
        BTreeMap::from([
            ("1".into(), "BUS_SIG".into()),
            ("2".into(), "GOOD_SIG".into()),
        ]),
    );
    u2.pin_types.insert("1".to_string(), ErcPinType::Output);
    doc.parts.push(u2);

    // PCB-only component with explicit pin_types: Output+PowerOut conflict on PWR_BUS and unconnected Input pin 3
    let mut u3 = make_part(
        "p-u3",
        "U3",
        "IC2",
        [30.0, 15.0],
        BTreeMap::from([
            ("1".into(), "PWR_BUS".into()),
            ("2".into(), "PWR_BUS".into()),
        ]),
    );
    u3.pin_types.insert("1".to_string(), ErcPinType::PowerOut);
    u3.pin_types.insert("2".to_string(), ErcPinType::Output);
    u3.pin_types.insert("3".to_string(), ErcPinType::Input); // unconnected!
    doc.parts.push(u3);

    // Embedded schematic with:
    // - U1.1 (Output) & U2.1 (Output) both driving BUS_SIG -> OutputOutputConflict
    // - U1.3 (Input, net="") -> UnconnectedPin
    // - U2.3 (NoConnect, net="") -> MUST NOT be flagged!
    // - U4.1 (Input, net="DANGLING_NET", single-pin net) -> UnconnectedPin
    doc.schematic.symbols.push(DocSchSymbol {
        id: "sym-u1".into(),
        refdes: "U1".into(),
        value: "DRV".into(),
        kind: "Subcircuit".into(),
        footprint_ref: "IC2".into(),
        x: 10.0,
        y: 10.0,
        rot: 0.0,
        pins: vec![
            DocSchPin {
                num: "1".into(),
                name: "OUT".into(),
                x: 2.0,
                y: 0.0,
                net: "BUS_SIG".into(),
                pin_type: Some(ErcPinType::Output),
                extra: BTreeMap::new(),
            },
            DocSchPin {
                num: "2".into(),
                name: "IN".into(),
                x: -2.0,
                y: 0.0,
                net: "GOOD_SIG".into(),
                pin_type: Some(ErcPinType::Input),
                extra: BTreeMap::new(),
            },
            DocSchPin {
                num: "3".into(),
                name: "EN".into(),
                x: 0.0,
                y: -2.0,
                net: String::new(),
                pin_type: Some(ErcPinType::Input),
                extra: BTreeMap::new(),
            },
        ],
        extra: BTreeMap::new(),
    });
    doc.schematic.symbols.push(DocSchSymbol {
        id: "sym-u2".into(),
        refdes: "U2".into(),
        value: "DRV".into(),
        kind: "Subcircuit".into(),
        footprint_ref: "IC2".into(),
        x: 30.0,
        y: 10.0,
        rot: 0.0,
        pins: vec![
            DocSchPin {
                num: "1".into(),
                name: "OUT".into(),
                x: 2.0,
                y: 0.0,
                net: "BUS_SIG".into(),
                pin_type: Some(ErcPinType::Output),
                extra: BTreeMap::new(),
            },
            DocSchPin {
                num: "2".into(),
                name: "OUT_OK".into(),
                x: -2.0,
                y: 0.0,
                net: "GOOD_SIG".into(),
                pin_type: Some(ErcPinType::Output),
                extra: BTreeMap::new(),
            },
            DocSchPin {
                num: "3".into(),
                name: "UNUSED".into(),
                x: 0.0,
                y: -2.0,
                net: String::new(),
                pin_type: Some(ErcPinType::NoConnect),
                extra: BTreeMap::new(),
            },
        ],
        extra: BTreeMap::new(),
    });
    doc.schematic.symbols.push(DocSchSymbol {
        id: "sym-u4".into(),
        refdes: "U4".into(),
        value: "SENS".into(),
        kind: "Subcircuit".into(),
        footprint_ref: "IC2".into(),
        x: 50.0,
        y: 10.0,
        rot: 0.0,
        pins: vec![DocSchPin {
            num: "1".into(),
            name: "SIG".into(),
            x: 0.0,
            y: 0.0,
            net: "DANGLING_NET".into(),
            pin_type: Some(ErcPinType::Input),
            extra: BTreeMap::new(),
        }],
        extra: BTreeMap::new(),
    });

    let erc = run_erc(&doc);
    assert!(!erc.passed());

    let conflicts = erc.violations_by_kind(ErcViolationKind::OutputOutputConflict);
    assert_eq!(
        conflicts.len(),
        2,
        "expected BUS_SIG (U1.1 <-> U2.1) and PWR_BUS (U3.1 <-> U3.2) conflicts, got {conflicts:?}"
    );
    let bus_conflict = conflicts
        .iter()
        .find(|v| v.net == "BUS_SIG")
        .expect("missing BUS_SIG output-output conflict");
    assert_eq!(bus_conflict.severity, DrcSeverity::Error);
    // Position maps to PCB pad U1.1 at (10 - 1, 15) = (9, 15) and U2.1 at (19, 15)
    assert!((bus_conflict.position_mm[0] - 9.0).abs() < 1e-6);
    assert!((bus_conflict.position_mm[1] - 15.0).abs() < 1e-6);
    let sec = bus_conflict.secondary_position_mm.unwrap();
    assert!((sec[0] - 19.0).abs() < 1e-6);

    let unconn = erc.violations_by_kind(ErcViolationKind::UnconnectedPin);
    assert!(
        unconn.iter().any(|v| v.refdes == "U1" && v.pin == "3"),
        "missing U1.3 unconnected pin: {unconn:?}"
    );
    assert!(
        unconn.iter().any(|v| v.refdes == "U3" && v.pin == "3"),
        "missing U3.3 PCB unconnected pin: {unconn:?}"
    );
    assert!(
        unconn.iter().any(|v| v.refdes == "U4" && v.pin == "1"),
        "missing U4.1 single-pin dangling net: {unconn:?}"
    );
    assert!(
        !unconn.iter().any(|v| v.refdes == "U2" && v.pin == "3"),
        "U2.3 marked no_connect must NOT be flagged: {unconn:?}"
    );
}

/// PLAN.md §8.1 regression test: reproduces the old PE.3 saved-board defects where
/// `R_OUT` overlapped `X_TIA` pads and an `IN-` (`det_in`) trace crossed `X_TIA`'s `IN+`/`VEE` pads.
#[test]
fn pe3_legacy_faulty_tia_board_catches_r_out_overlap_and_in_minus_crossing_in_plus_vee() {
    let mut doc = PcbDoc::from_tia_carrier(2, true).expect("TIA 2L");

    // 1. Move R_OUT directly onto X_TIA's right-hand pads (X_TIA center 18.5, pads at x=20.975)
    let r_out = doc
        .parts
        .iter_mut()
        .find(|p| p.refdes == "R_OUT")
        .expect("R_OUT");
    r_out.x = 21.3;
    r_out.y = 12.5;

    // 2. Inject a det_in (IN-) trace running straight vertically across X_TIA's IN+ and VEE pads
    //    X_TIA center is (18.5, 12.5), left pads at x = 18.5 - 2.475 = 16.025,
    //    IN- at y = 13.135, IN+ at y = 11.865, VEE at y = 10.595.
    doc.tracks.push(DocTrack {
        id: "trk-pe3-fault-in-minus".to_string(),
        net: "det_in".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.25,
        a: [16.025, 13.135],
        b: [16.025, 10.20],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    let report = doc.run_drc(&DrcConfig::default()).expect("DRC");
    assert!(!report.passed());

    // Must catch R_OUT <-> X_TIA overlap (both placement courtyard and pad short/clearance)
    assert!(
        report.violations.iter().any(|v| {
            v.kind == DrcViolationKind::PlacementViolation
                && (v.message.contains("R_OUT") && v.message.contains("X_TIA"))
        }),
        "DRC must catch R_OUT / X_TIA courtyard overlap: {:?}",
        report.violations
    );
    assert!(
        report.violations.iter().any(|v| {
            matches!(
                v.kind,
                DrcViolationKind::ShortCircuit | DrcViolationKind::PadToPadClearance
            ) && v.message.contains("R_OUT")
                && v.message.contains("X_TIA")
        }),
        "DRC must catch R_OUT overlapping X_TIA pads: {:?}",
        report.violations
    );

    // Must catch det_in (IN-) trace shorting across X_TIA.IN+ and X_TIA.VEE pads
    let in_plus_short = report.violations.iter().any(|v| {
        v.kind == DrcViolationKind::ShortCircuit
            && v.net.eq_ignore_ascii_case("det_in")
            && v.message.contains("X_TIA.IN+")
    });
    let vee_short = report.violations.iter().any(|v| {
        v.kind == DrcViolationKind::ShortCircuit
            && v.net.eq_ignore_ascii_case("det_in")
            && v.message.contains("X_TIA.VEE")
    });
    assert!(
        in_plus_short && vee_short,
        "DRC must catch det_in crossing both X_TIA.IN+ and X_TIA.VEE pads: {:?}",
        report.violations
    );
}

/// PLAN.md §8.1 & §8.2 lock: every built-in example board passes full DRC with 0 errors,
/// and `J_BIAS` / `J_OUT` carry real library connector footprints with pin 1 silkscreen markers.
#[test]
fn all_builtin_example_boards_pass_full_drc_with_zero_errors_and_real_connector_footprints() {
    let examples = [
        ("tia_carrier_2l", PcbDoc::from_tia_carrier(2, true).unwrap()),
        ("tia_carrier_4l", PcbDoc::from_tia_carrier(4, true).unwrap()),
        (
            "tlv3501_comparator",
            PcbDoc::from_fast_comparator(true).unwrap(),
        ),
        (
            "empty_2l",
            PcbDoc::new_empty("Empty 2-Layer PCB", 60.0, 40.0, 2).unwrap(),
        ),
    ];

    for (label, doc) in &examples {
        let audit = run_doc_audit(doc, &DrcConfig::default())
            .unwrap_or_else(|e| panic!("{label} audit failed: {e:?}"));
        assert_eq!(
            audit.drc.summary.error_count, 0,
            "{label} must pass full DRC with zero errors, got: {:?}",
            audit.drc.violations
        );
        assert!(audit.drc.passed(), "{label} DRC failed");
        assert_eq!(
            audit.erc.summary.error_count, 0,
            "{label} must have zero blocking ERC errors, got: {:?}",
            audit.erc.violations
        );
        assert_eq!(
            audit.summary.active_warnings, 0,
            "{label} must have zero active DRC/ERC warnings, got drc={:?}, erc={:?}",
            audit.drc.violations, audit.erc.violations
        );
        assert!(audit.summary.passed, "{label} audit failed");
    }

    // Verify J_BIAS and J_OUT use real connector footprints with non-trivial pads and pin 1 markers
    let tia = &examples[0].1;
    let j_bias = tia.parts.iter().find(|p| p.refdes == "J_BIAS").unwrap();
    let j_bias_fp = &tia.footprints[&j_bias.footprint_ref];
    assert_eq!(j_bias_fp.name, "PinHeader_1x02_P2.54mm");
    assert!(j_bias_fp
        .pads
        .iter()
        .all(|p| p.kind == PadKind::ThruHole && p.w >= 1.5));
    assert!(
        j_bias_fp
            .graphics
            .iter()
            .any(|g| g.layer == "F.SilkS" && g.kind == "circle"),
        "J_BIAS missing pin 1 silkscreen marker"
    );

    let j_out = tia.parts.iter().find(|p| p.refdes == "J_OUT").unwrap();
    let j_out_fp = &tia.footprints[&j_out.footprint_ref];
    assert_eq!(j_out_fp.name, "SMA_EdgeLaunch_50Ohm");
    assert!(j_out_fp.pads.iter().all(|p| p.w >= 1.2 && p.h >= 0.9));
    assert!(
        j_out_fp
            .graphics
            .iter()
            .any(|g| g.layer == "F.SilkS" && g.kind == "circle"),
        "J_OUT missing pin 1 silkscreen marker"
    );
}

#[test]
fn waivers_require_reason_roundtrip_json_and_suppress_matching_drc_and_erc_errors() {
    let mut doc = PcbDoc::new_empty("WaiverTest", 30.0, 20.0, 2).unwrap();
    add_net(&mut doc, "n-a", "SIG_A", "default");
    doc.tracks.push(DocTrack {
        id: "t-narrow".into(),
        net: "SIG_A".into(),
        layer: "F.Cu".into(),
        width: 0.10, // < 0.15 mm min_trace_width_mm
        a: [5.0, 10.0],
        b: [15.0, 10.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.schematic.symbols.push(DocSchSymbol {
        id: "sym-1".into(),
        refdes: "U1".into(),
        value: "AMP".into(),
        kind: "Subcircuit".into(),
        footprint_ref: String::new(),
        x: 10.0,
        y: 10.0,
        rot: 0.0,
        pins: vec![DocSchPin {
            num: "1".into(),
            name: "NC_TEST".into(),
            x: 0.0,
            y: 0.0,
            net: String::new(),
            pin_type: Some(ErcPinType::Input),
            extra: BTreeMap::new(),
        }],
        extra: BTreeMap::new(),
    });

    // Empty waiver reason is rejected by validate()
    let mut bad = doc.clone();
    bad.drc_waivers.push(DocDrcWaiver {
        id: "w-bad".into(),
        fingerprint: "DRC-WIDTH-MIN|sig_a|||F.Cu|10.00|10.00".into(),
        code: "DRC-WIDTH-MIN".into(),
        reason: "   ".into(),
        note: String::new(),
        extra: BTreeMap::new(),
    });
    assert!(bad.validate().is_err());

    // Initial audit: 1 DRC error + 1 ERC error
    let before = run_doc_audit(&doc, &DrcConfig::default()).expect("before audit");
    assert!(!before.summary.passed);
    assert_eq!(before.summary.drc_errors, 1);
    assert_eq!(before.summary.erc_errors, 1);

    let drc_fp = violation_fingerprint_drc(&before.drc.violations[0]);
    let erc_fp = violation_fingerprint_erc(&before.erc.violations[0]);

    doc.drc_waivers.push(DocDrcWaiver {
        id: "w-1".into(),
        fingerprint: drc_fp,
        code: before.drc.violations[0].code.clone(),
        reason: "Neck-down into fine-pitch sensor fanout reviewed with fab".into(),
        note: "SIG_A neckdown".into(),
        extra: BTreeMap::new(),
    });
    doc.drc_waivers.push(DocDrcWaiver {
        id: "w-2".into(),
        fingerprint: erc_fp,
        code: before.erc.violations[0].code.clone(),
        reason: "Factory test pin intentionally left floating per datasheet".into(),
        note: "U1.1".into(),
        extra: BTreeMap::new(),
    });

    // Round-trip through JSON preserves waivers losslessly
    let roundtripped = PcbDoc::from_json(&doc.to_json_pretty().unwrap()).unwrap();
    assert_eq!(roundtripped.drc_waivers.len(), 2);

    let after = run_doc_audit(&roundtripped, &DrcConfig::default()).expect("after audit");
    assert!(after.summary.passed);
    assert_eq!(after.summary.active_errors, 0);
    assert_eq!(after.summary.drc_waived, 1);
    assert_eq!(after.summary.erc_waived, 1);
    assert!(after.drc_meta[0].waived);
    assert_eq!(
        after.drc_meta[0].waiver_reason.as_deref(),
        Some("Neck-down into fine-pitch sensor fanout reviewed with fab")
    );
    assert!(after.erc_meta[0].waived);
}

#[test]
fn configurable_rules_and_net_classes_dynamically_control_drc_results() {
    let mut doc = PcbDoc::new_empty("RulesConfig", 30.0, 20.0, 2).unwrap();
    doc.rules.net_classes.insert(
        "high_current".to_string(),
        DocNetClass {
            description: "High current power rail".to_string(),
            trace_width_mm: Some(0.60),
            clearance_mm: Some(0.35),
            via_drill_mm: None,
            via_dia_mm: None,
            diff_pair_gap_mm: None,
            max_voltage_v: None,
            extra: BTreeMap::new(),
        },
    );
    add_net(&mut doc, "n-pwr", "VCC_5V", "high_current");
    doc.tracks.push(DocTrack {
        id: "t-pwr".into(),
        net: "VCC_5V".into(),
        layer: "F.Cu".into(),
        width: 0.30, // valid for default 0.15, too narrow for high_current 0.60!
        a: [5.0, 10.0],
        b: [15.0, 10.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    let cfg = DrcConfig {
        check_floating_copper: false,
        ..DrcConfig::default()
    };
    let r_fail = doc.run_drc(&cfg).unwrap();
    assert!(!r_fail.passed());
    assert!(!r_fail
        .violations_by_kind(DrcViolationKind::TraceWidthMin)
        .is_empty());

    // Lowering the net-class rule width to 0.25 mm makes the same track pass
    doc.rules
        .net_classes
        .get_mut("high_current")
        .unwrap()
        .trace_width_mm = Some(0.25);
    let r_pass = doc.run_drc(&cfg).unwrap();
    assert!(r_pass.passed(), "{:?}", r_pass.violations);
}

// ---------------------------------------------------------------------------
// DZ.PE.6 cross-review regression tests (findings 1, 2, 3, 4, 5, and 7)
// ---------------------------------------------------------------------------

/// Finding (1): `from_tia_carrier` marks only an explicit NC pad list as `NoConnect`;
/// accidentally missing net assignments on other pads are NOT masked from ERC.
#[test]
fn tia_carrier_explicit_nc_list_does_not_mask_forgotten_pad_nets() {
    let mut doc = PcbDoc::from_tia_carrier(2, true).expect("TIA 2L");

    let x_tia = doc.parts.iter().find(|p| p.refdes == "X_TIA").unwrap();
    let x_tia_nc: Vec<&String> = x_tia
        .pin_types
        .iter()
        .filter_map(|(k, &v)| (v == ErcPinType::NoConnect).then_some(k))
        .collect();
    assert_eq!(x_tia_nc, vec!["1", "5", "7"]);

    let d_sipm = doc.parts.iter().find(|p| p.refdes == "D_SIPM").unwrap();
    let d_sipm_nc: Vec<&String> = d_sipm
        .pin_types
        .iter()
        .filter_map(|(k, &v)| (v == ErcPinType::NoConnect).then_some(k))
        .collect();
    assert_eq!(d_sipm_nc, vec!["NC1", "NC2"]);

    for part in &doc.parts {
        if part.refdes != "X_TIA" && part.refdes != "D_SIPM" {
            assert!(
                !part.pin_types.values().any(|&t| t == ErcPinType::NoConnect),
                "unexpected automatic NoConnect on part {}: {:?}",
                part.refdes,
                part.pin_types
            );
        }
    }

    // Dropping a real pad's net must be caught as ERC-UNCONN-PIN (not hidden by automatic NC).
    let r_f = doc.parts.iter_mut().find(|p| p.refdes == "R_F").unwrap();
    assert!(r_f.pad_nets.remove("1").is_some());
    let erc = run_erc(&doc);
    let unconn = erc.violations_by_kind(ErcViolationKind::UnconnectedPin);
    assert!(
        unconn.iter().any(|v| v.refdes == "R_F" && v.pin == "1"),
        "expected ERC-UNCONN-PIN on R_F.1 after removing pad_nets entry, got: {unconn:?}"
    );
}

/// Finding (2): Exact pad-label matching prevents `pad U1.10` violations from suppressing
/// `pad U1.1` edge or pad-to-pad violations, even when `U1.10` is waived.
#[test]
fn pad_label_dedup_does_not_suppress_prefix_pad_like_u1_1_when_u1_10_violates() {
    let mut doc = PcbDoc::new_empty("PrefixDedup", 30.0, 20.0, 2).unwrap();
    doc.rules.edge_clearance_mm = 0.30;
    doc.rules.min_clearance_mm = 0.15;
    for (id, name) in [
        ("n-e1", "E1"),
        ("n-e10", "E10"),
        ("n-p1", "P1"),
        ("n-p10", "P10"),
        ("n-p3", "P3"),
    ] {
        add_net(&mut doc, id, name, "default");
    }

    // U1: pad "10" violates edge clearance in legacy round-pad engine (x=0.30, r=0.20 -> 0.10 < 0.30);
    // pad "1" is wide (2.0 x 0.4) at x=28.90 -> legacy sees 0.90 >= 0.30, true-shape sees 0.10 < 0.30!
    doc.footprints.insert(
        "FP_EDGE_PREFIX".to_string(),
        DocFootprint {
            name: "FP_EDGE_PREFIX".to_string(),
            description: "prefix pad edge dedup fixture".to_string(),
            tags: Vec::new(),
            pads: vec![
                smd_pad("10", -9.70, 0.0, 0.4, 0.4),
                smd_pad("1", 18.90, 0.0, 2.0, 0.4),
            ],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    doc.parts.push(make_part(
        "p-u1",
        "U1",
        "FP_EDGE_PREFIX",
        [10.0, 3.0],
        BTreeMap::from([("1".into(), "E1".into()), ("10".into(), "E10".into())]),
    ));

    // U2 + U3: U2.10 <-> U3.1 violates PadToPadClearance in legacy engine (dist 0.50 - 0.40 = 0.10);
    // U2.1 (tall 0.4 x 2.0) <-> U3.1 is missed by legacy (1.25 - 0.40 = 0.85) but violates true-shape
    // PadToPadClearance (gap = 0.05 < 0.15).
    doc.footprints.insert(
        "FP_PP_PREFIX".to_string(),
        DocFootprint {
            name: "FP_PP_PREFIX".to_string(),
            description: "prefix pad-to-pad dedup fixture".to_string(),
            tags: Vec::new(),
            pads: vec![
                smd_pad("10", 0.0, -1.50, 0.4, 0.4),
                smd_pad("1", 0.0, -3.25, 0.4, 2.0),
            ],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    doc.footprints.insert(
        "FP_SMALL".to_string(),
        DocFootprint {
            name: "FP_SMALL".to_string(),
            description: "small square pad".to_string(),
            tags: Vec::new(),
            pads: vec![smd_pad("1", 0.0, 0.0, 0.4, 0.4)],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    doc.parts.push(make_part(
        "p-u2",
        "U2",
        "FP_PP_PREFIX",
        [15.0, 14.0],
        BTreeMap::from([("1".into(), "P1".into()), ("10".into(), "P10".into())]),
    ));
    doc.parts.push(make_part(
        "p-u3",
        "U3",
        "FP_SMALL",
        [15.0, 12.0],
        BTreeMap::from([("1".into(), "P3".into())]),
    ));

    let cfg = DrcConfig {
        check_placement: false,
        ..DrcConfig::default()
    };
    let audit = run_doc_audit(&doc, &cfg).expect("audit");

    let edge_viols = audit
        .drc
        .violations_by_kind(DrcViolationKind::EdgeClearance);
    assert!(
        edge_viols.iter().any(|v| v.message.contains("pad U1.10 ")),
        "expected U1.10 edge violation, got: {edge_viols:?}"
    );
    assert!(
        edge_viols.iter().any(|v| v.message.contains("pad U1.1 ")),
        "U1.1 edge violation must NOT be suppressed by U1.10: {edge_viols:?}"
    );

    let pp_viols = audit
        .drc
        .violations_by_kind(DrcViolationKind::PadToPadClearance);
    assert!(
        pp_viols
            .iter()
            .any(|v| v.message.contains("pad U2.10 ") && v.message.contains("pad U3.1 ")),
        "expected U2.10 <-> U3.1 pad clearance violation, got: {pp_viols:?}"
    );
    assert!(
        pp_viols
            .iter()
            .any(|v| v.message.contains("pad U2.1 ") && v.message.contains("pad U3.1 ")),
        "U2.1 <-> U3.1 pad clearance violation must NOT be suppressed by U2.10: {pp_viols:?}"
    );

    // Waiving U1.10 and U2.10 violations must still leave U1.1 and U2.1 failing audit!
    for (idx, v) in audit.drc.violations.iter().enumerate() {
        if v.message.contains("pad U1.10 ") || v.message.contains("pad U2.10 ") {
            doc.drc_waivers.push(DocDrcWaiver {
                id: format!("w-prefix-{idx}"),
                fingerprint: violation_fingerprint_drc(v),
                code: v.code.clone(),
                reason: "Waiving .10 pad only".into(),
                note: String::new(),
                extra: BTreeMap::new(),
            });
        }
    }
    let after = run_doc_audit(&doc, &cfg).expect("after waiver");
    assert!(
        !after.summary.passed,
        "waiving U1.10/U2.10 must NOT hide unwaived U1.1/U2.1 violations"
    );
    assert!(after.summary.drc_errors >= 2);
}

/// Finding (3): A true-shape `ShortCircuit` between two pads supersedes a weaker legacy
/// round-pad `PadToPadClearance` so waiving a clearance finding cannot hide a real short.
#[test]
fn true_shape_short_circuit_supersedes_legacy_pad_clearance_and_cannot_be_waived_away() {
    let mut doc = PcbDoc::new_empty("ShortSupersedesClearance", 30.0, 20.0, 2).unwrap();
    doc.rules.min_clearance_mm = 0.15;
    add_net(&mut doc, "n-a", "N_A", "default");
    add_net(&mut doc, "n-b", "N_B", "default");

    doc.footprints.insert(
        "FP_WIDE".to_string(),
        DocFootprint {
            name: "FP_WIDE".to_string(),
            description: "1.2 x 0.5 mm rect SMD".to_string(),
            tags: Vec::new(),
            pads: vec![smd_pad("1", 0.0, 0.0, 1.2, 0.5)],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    // Centers 0.60 mm apart: legacy round-pad (r=0.25) sees gap = 0.10 mm (PadToPadClearance),
    // while true rectangular shapes (w=1.2) overlap by 0.60 mm (ShortCircuit)!
    doc.parts.push(make_part(
        "p-a",
        "U_A",
        "FP_WIDE",
        [10.0, 10.0],
        BTreeMap::from([("1".into(), "N_A".into())]),
    ));
    doc.parts.push(make_part(
        "p-b",
        "U_B",
        "FP_WIDE",
        [10.60, 10.0],
        BTreeMap::from([("1".into(), "N_B".into())]),
    ));

    let cfg = DrcConfig {
        check_placement: false,
        ..DrcConfig::default()
    };
    let report = doc.run_drc(&cfg).expect("run_drc");
    let shorts = report.violations_by_kind(DrcViolationKind::ShortCircuit);
    assert_eq!(
        shorts.len(),
        1,
        "expected true-shape ShortCircuit to be reported, got: {:?}",
        report.violations
    );
    assert!(shorts[0].actual_value <= 0.0);
    assert!(
        report
            .violations_by_kind(DrcViolationKind::PadToPadClearance)
            .is_empty(),
        "weaker legacy PadToPadClearance must be superseded by ShortCircuit, got: {:?}",
        report.violations
    );

    // Even if a waiver exists for the legacy DRC-CLR-PP fingerprint, the audit MUST still fail
    // because the active finding is DRC-SHORT.
    doc.drc_waivers.push(DocDrcWaiver {
        id: "w-stale-clr".into(),
        fingerprint: "DRC-CLR-PP|n_a|n_b||F.Cu|10.30|10.00".into(),
        code: "DRC-CLR-PP".into(),
        reason: "Stale clearance waiver must not suppress short circuit".into(),
        note: String::new(),
        extra: BTreeMap::new(),
    });
    let audit = run_doc_audit(&doc, &cfg).expect("audit");
    assert!(!audit.summary.passed);
    assert_eq!(audit.summary.drc_errors, 1);
    assert_eq!(audit.summary.drc_waived, 0);
}

/// Finding (4): Exact Minkowski skeleton distance (`core + radius`) catches boundary-adjacent
/// oval (`r = 0.8 mm`) and roundrect (`rc = 0.5 mm`) clearance violations at 22.5 deg that
/// chord-based polygon sampling misses by > 0.06 mm.
#[test]
fn exact_skeleton_pad_to_pad_distance_catches_boundary_oval_and_roundrect_violations() {
    let cfg = DrcConfig {
        check_placement: false,
        ..DrcConfig::default()
    };
    let ang = std::f64::consts::FRAC_PI_8; // 22.5 deg (midpoint of legacy 45-deg chord!)

    // Case 1: Oval (w=2.6, h=1.6 -> r=0.8, e=0.5) vs Circle (r=0.8) at exact gap = 0.12 mm < 0.15 mm
    let build_oval_doc = |target_gap: f64| -> PcbDoc {
        let mut doc = PcbDoc::new_empty("ExactOval", 40.0, 30.0, 2).unwrap();
        doc.rules.min_clearance_mm = 0.15;
        add_net(&mut doc, "n-1", "N1", "default");
        add_net(&mut doc, "n-2", "N2", "default");
        doc.footprints.insert(
            "FP_OVAL".to_string(),
            DocFootprint {
                name: "FP_OVAL".to_string(),
                description: "r=0.8 mm oval".to_string(),
                tags: Vec::new(),
                pads: vec![DocPad {
                    num: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Oval,
                    x: 0.0,
                    y: 0.0,
                    rot: 0.0,
                    w: 2.6,
                    h: 1.6,
                    drill: None,
                    roundrect_ratio: None,
                    layers: vec!["F.Cu".into()],
                    extra: BTreeMap::new(),
                }],
                courtyard: None,
                graphics: Vec::new(),
                extra: BTreeMap::new(),
            },
        );
        doc.footprints.insert(
            "FP_CIRC".to_string(),
            DocFootprint {
                name: "FP_CIRC".to_string(),
                description: "r=0.8 mm circle".to_string(),
                tags: Vec::new(),
                pads: vec![DocPad {
                    num: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Circle,
                    x: 0.0,
                    y: 0.0,
                    rot: 0.0,
                    w: 1.6,
                    h: 1.6,
                    drill: None,
                    roundrect_ratio: None,
                    layers: vec!["F.Cu".into()],
                    extra: BTreeMap::new(),
                }],
                courtyard: None,
                graphics: Vec::new(),
                extra: BTreeMap::new(),
            },
        );
        let d_core = 0.8 + 0.8 + target_gap;
        doc.parts.push(make_part(
            "p-ov",
            "U_OV",
            "FP_OVAL",
            [10.0, 15.0],
            BTreeMap::from([("1".into(), "N1".into())]),
        ));
        doc.parts.push(make_part(
            "p-ci",
            "U_CI",
            "FP_CIRC",
            [10.5 + d_core * ang.cos(), 15.0 + d_core * ang.sin()],
            BTreeMap::from([("1".into(), "N2".into())]),
        ));
        doc
    };

    let rep_viol = build_oval_doc(0.12).run_drc(&cfg).unwrap();
    let pp_ov = rep_viol.violations_by_kind(DrcViolationKind::PadToPadClearance);
    assert_eq!(
        pp_ov.len(),
        1,
        "expected exact oval clearance violation: {:?}",
        rep_viol.violations
    );
    assert!(
        (pp_ov[0].actual_value - 0.12).abs() < 1e-6,
        "expected exact 0.120000 mm gap, got {}",
        pp_ov[0].actual_value
    );

    let rep_clean = build_oval_doc(0.16).run_drc(&cfg).unwrap();
    assert!(
        rep_clean
            .violations_by_kind(DrcViolationKind::PadToPadClearance)
            .is_empty(),
        "0.16 mm >= 0.15 mm must pass cleanly: {:?}",
        rep_clean.violations
    );

    // Case 2: RoundRect (KiCad convention: rc = ratio * min(w, h); w=2.0, h=2.0, ratio=0.25 ->
    // rc=0.5, core corner at (+0.5,+0.5)) vs Circle (r=0.5) at 22.5 deg with exact gap = 0.13 mm
    let mut rr_doc = PcbDoc::new_empty("ExactRoundRect", 40.0, 30.0, 2).unwrap();
    rr_doc.rules.min_clearance_mm = 0.15;
    add_net(&mut rr_doc, "n-1", "N1", "default");
    add_net(&mut rr_doc, "n-2", "N2", "default");
    rr_doc.footprints.insert(
        "FP_RR".to_string(),
        DocFootprint {
            name: "FP_RR".to_string(),
            description: "roundrect rc=0.5 (KiCad ratio=0.25)".to_string(),
            tags: Vec::new(),
            pads: vec![DocPad {
                num: "1".into(),
                kind: PadKind::Smd,
                shape: PadShape::RoundRect,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                w: 2.0,
                h: 2.0,
                drill: None,
                roundrect_ratio: Some(0.25),
                layers: vec!["F.Cu".into()],
                extra: BTreeMap::new(),
            }],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    rr_doc.footprints.insert(
        "FP_C1".to_string(),
        DocFootprint {
            name: "FP_C1".to_string(),
            description: "circle r=0.5".to_string(),
            tags: Vec::new(),
            pads: vec![DocPad {
                num: "1".into(),
                kind: PadKind::Smd,
                shape: PadShape::Circle,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                w: 1.0,
                h: 1.0,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".into()],
                extra: BTreeMap::new(),
            }],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    let d_rr = 0.5 + 0.5 + 0.13;
    rr_doc.parts.push(make_part(
        "p-rr",
        "U_RR",
        "FP_RR",
        [20.0, 15.0],
        BTreeMap::from([("1".into(), "N1".into())]),
    ));
    rr_doc.parts.push(make_part(
        "p-c1",
        "U_C1",
        "FP_C1",
        [20.5 + d_rr * ang.cos(), 15.5 + d_rr * ang.sin()],
        BTreeMap::from([("1".into(), "N2".into())]),
    ));
    let rep_rr = rr_doc.run_drc(&cfg).unwrap();
    let pp_rr = rep_rr.violations_by_kind(DrcViolationKind::PadToPadClearance);
    assert_eq!(
        pp_rr.len(),
        1,
        "expected exact roundrect clearance violation: {:?}",
        rep_rr.violations
    );
    assert!(
        (pp_rr[0].actual_value - 0.13).abs() < 1e-6,
        "expected exact 0.130000 mm gap, got {}",
        pp_rr[0].actual_value
    );

    // Case 3: KiCad ratio=0.5 on a 2.0x2.0 square pad degenerates to a full circle (rc=1.0 mm),
    // so placing the r=0.5 circle along 45 deg at distance 1.0 + 0.5 + 0.13 = 1.63 from center
    // must yield exact gap = 0.13 mm (previously miscalculated as rc=0.5 mm -> short circuit).
    rr_doc.footprints.get_mut("FP_RR").unwrap().pads[0].roundrect_ratio = Some(0.5);
    let d_full = 1.0 + 0.5 + 0.13;
    let ang45 = std::f64::consts::FRAC_PI_4;
    rr_doc.parts[1].x = 20.0 + d_full * ang45.cos();
    rr_doc.parts[1].y = 15.0 + d_full * ang45.sin();
    let rep_full = rr_doc.run_drc(&cfg).unwrap();
    let pp_full = rep_full.violations_by_kind(DrcViolationKind::PadToPadClearance);
    assert_eq!(
        pp_full.len(),
        1,
        "ratio=0.5 roundrect must behave as exact circle of radius 1.0 mm: {:?}",
        rep_full.violations
    );
    assert!(
        (pp_full[0].actual_value - 0.13).abs() < 1e-6,
        "expected exact 0.130000 mm gap for ratio=0.5 full-circle roundrect, got {}",
        pp_full[0].actual_value
    );
}

#[test]
fn trace_to_pad_dedup_reports_tightest_gap_at_equal_rank() {
    let mut doc = PcbDoc::new_empty("TightestTracePad", 40.0, 30.0, 2).unwrap();
    doc.rules.min_clearance_mm = 0.20;
    add_net(&mut doc, "n-1", "N1", "default");
    add_net(&mut doc, "n-2", "N2", "default");
    doc.footprints.insert(
        "FP_PAD".to_string(),
        DocFootprint {
            name: "FP_PAD".to_string(),
            description: "1x1 rect pad".to_string(),
            tags: Vec::new(),
            pads: vec![DocPad {
                num: "1".into(),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                w: 1.0,
                h: 1.0,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".into()],
                extra: BTreeMap::new(),
            }],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    doc.parts.push(make_part(
        "p-1",
        "U1",
        "FP_PAD",
        [20.0, 15.0],
        BTreeMap::from([("1".into(), "N1".into())]),
    ));
    // First trace on N2 passes at gap = 0.15 mm (above pad top edge y=15.5, trace width=0.20 ->
    // centerline at y = 15.5 + 0.10 + 0.15 = 15.75).
    // Second trace on N2 passes tighter at gap = 0.05 mm (below pad bottom edge y=14.5 ->
    // centerline at y = 14.5 - 0.10 - 0.05 = 14.35).
    doc.tracks.push(df_pcb::doc::DocTrack {
        id: "t-far".into(),
        net: "N2".into(),
        layer: "F.Cu".into(),
        width: 0.20,
        a: [15.0, 15.75],
        b: [25.0, 15.75],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(df_pcb::doc::DocTrack {
        id: "t-near".into(),
        net: "N2".into(),
        layer: "F.Cu".into(),
        width: 0.20,
        a: [15.0, 14.35],
        b: [25.0, 14.35],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    let cfg = DrcConfig {
        check_placement: false,
        ..DrcConfig::default()
    };
    let rep = doc.run_drc(&cfg).unwrap();
    let tp = rep.violations_by_kind(DrcViolationKind::TraceToPadClearance);
    assert_eq!(
        tp.len(),
        1,
        "expected 1 deduplicated trace-to-pad violation: {:?}",
        rep.violations
    );
    assert!(
        (tp[0].actual_value - 0.05).abs() < 1e-4,
        "must report tightest gap 0.05 mm rather than first segment 0.15 mm, got {}",
        tp[0].actual_value
    );
}

/// Finding (5): True-shape edge clearance checks every contour edge & reflex vertex against the
/// pad skeleton, catching concave notches intruding into the middle of a long rectangular pad
/// as well as angled board edges tangent to an oval pad between legacy sample points.
#[test]
fn true_shape_edge_clearance_catches_concave_notch_vertex_and_oval_tangent() {
    let cfg = DrcConfig {
        check_placement: false,
        ..DrcConfig::default()
    };

    // Case 1: Concave V-notch whose tip (17.0, notch_y) approaches / enters the interior of the
    // top edge of an 8.0 x 1.0 mm rectangular pad centered at (15.0, 10.0) (pad center and all
    // 4 pad corners stay >= 1.9 mm away, so both legacy round-pad and 4-corner sampling miss it).
    let make_notched = |notch_y: f64| -> PcbDoc {
        let mut doc = PcbDoc::new_empty("ConcaveNotch", 30.0, 20.0, 2).unwrap();
        doc.rules.edge_clearance_mm = 0.30;
        let pts = [
            [0.0, 0.0],
            [30.0, 0.0],
            [30.0, 20.0],
            [18.5, 20.0],
            [17.0, notch_y],
            [15.5, 20.0],
            [0.0, 20.0],
        ];
        doc.board.outline = (0..pts.len())
            .map(|i| DocOutlineSegment::line(pts[i], pts[(i + 1) % pts.len()]))
            .collect();
        add_net(&mut doc, "n-l", "LONG_NET", "default");
        doc.footprints.insert(
            "FP_LONG".to_string(),
            DocFootprint {
                name: "FP_LONG".to_string(),
                description: "8x1 mm long rect pad".to_string(),
                tags: Vec::new(),
                pads: vec![smd_pad("1", 0.0, 0.0, 8.0, 1.0)],
                courtyard: None,
                graphics: Vec::new(),
                extra: BTreeMap::new(),
            },
        );
        doc.parts.push(make_part(
            "p-long",
            "U_LONG",
            "FP_LONG",
            [15.0, 10.0],
            BTreeMap::from([("1".into(), "LONG_NET".into())]),
        ));
        doc
    };

    // Notch tip at y = 10.60 -> 0.10 mm above pad top edge (y = 10.50), < 0.30 mm required
    let rep_near = make_notched(10.60).run_drc(&cfg).unwrap();
    let e_near = rep_near.violations_by_kind(DrcViolationKind::EdgeClearance);
    assert_eq!(
        e_near.len(),
        1,
        "expected concave-notch edge violation: {:?}",
        rep_near.violations
    );
    assert!(
        (e_near[0].actual_value - 0.10).abs() < 1e-6,
        "expected exact 0.10 mm notch clearance, got {}",
        e_near[0].actual_value
    );

    // Notch tip at y = 10.20 -> penetrates 0.30 mm into the pad midpoint (signed dist = -0.30 mm)
    let rep_in = make_notched(10.20).run_drc(&cfg).unwrap();
    let e_in = rep_in.violations_by_kind(DrcViolationKind::EdgeClearance);
    assert_eq!(
        e_in.len(),
        1,
        "expected penetrating notch edge violation: {:?}",
        rep_in.violations
    );
    assert!(
        (e_in[0].actual_value - (-0.30)).abs() < 1e-6,
        "expected exact -0.30 mm penetration, got {}",
        e_in[0].actual_value
    );

    // Case 2: Angled board edge with outward normal at 22.5 deg sitting 0.26 mm (< 0.30 mm)
    // from an r=0.8 mm oval pad (legacy 45-deg sampling overestimated this as ~0.321 mm).
    let ang = std::f64::consts::FRAC_PI_8;
    let (ny, nx) = ang.sin_cos();
    let d_core = 0.8 + 0.26;
    let qx = 15.0 + d_core * nx;
    let qy = 10.0 + d_core * ny;
    let x_bot = qx + (ny / nx) * qy;
    let x_top = qx - (ny / nx) * (20.0 - qy);
    let mut oval_edge = PcbDoc::new_empty("OvalAngledEdge", 30.0, 20.0, 2).unwrap();
    oval_edge.rules.edge_clearance_mm = 0.30;
    let trap = [[0.0, 0.0], [x_bot, 0.0], [x_top, 20.0], [0.0, 20.0]];
    oval_edge.board.outline = (0..4)
        .map(|i| DocOutlineSegment::line(trap[i], trap[(i + 1) % 4]))
        .collect();
    add_net(&mut oval_edge, "n-ov", "OV_NET", "default");
    oval_edge.footprints.insert(
        "FP_OV".to_string(),
        DocFootprint {
            name: "FP_OV".to_string(),
            description: "r=0.8 mm oval".to_string(),
            tags: Vec::new(),
            pads: vec![DocPad {
                num: "1".into(),
                kind: PadKind::Smd,
                shape: PadShape::Oval,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                w: 2.6,
                h: 1.6,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".into()],
                extra: BTreeMap::new(),
            }],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    oval_edge.parts.push(make_part(
        "p-ov-edge",
        "U_OV_EDGE",
        "FP_OV",
        [14.5, 10.0], // right skeleton endpoint sits at (15.0, 10.0)
        BTreeMap::from([("1".into(), "OV_NET".into())]),
    ));
    let rep_ov = oval_edge.run_drc(&cfg).unwrap();
    let e_ov = rep_ov.violations_by_kind(DrcViolationKind::EdgeClearance);
    assert_eq!(
        e_ov.len(),
        1,
        "expected angled-edge oval violation: {:?}",
        rep_ov.violations
    );
    assert!(
        (e_ov[0].actual_value - 0.26).abs() < 1e-6,
        "expected exact 0.26 mm oval edge clearance, got {}",
        e_ov[0].actual_value
    );
}

/// Finding (7): `run_erc` cross-checks PCB `pad_nets` against schematic pin nets for shared
/// `(refdes, pin)` pairs and detects PCB-side output-to-output driver conflicts even when the
/// schematic alone looks clean.
#[test]
fn erc_detects_schematic_to_pcb_net_mismatch_and_pcb_only_output_conflict() {
    let mut doc = PcbDoc::new_empty("ErcSchPcbSync", 40.0, 30.0, 2).unwrap();
    for (id, name) in [("n-a", "NET_A"), ("n-b", "NET_B"), ("n-c", "NET_C")] {
        add_net(&mut doc, id, name, "default");
    }
    doc.footprints.insert(
        "IC2".to_string(),
        DocFootprint {
            name: "IC2".to_string(),
            description: "2-pin IC".to_string(),
            tags: Vec::new(),
            pads: vec![
                smd_pad("1", -1.0, 0.0, 0.8, 0.8),
                smd_pad("2", 1.0, 0.0, 0.8, 0.8),
            ],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );

    // Clean schematic: U1.1 (Output)->NET_A, U2.1 (Output)->NET_B, U3 receives both, U1.2/U2.2 on NET_C
    let mk_sym =
        |id: &str, refdes: &str, x: f64, p1: (&str, ErcPinType), p2: (&str, ErcPinType)| {
            DocSchSymbol {
                id: id.into(),
                refdes: refdes.into(),
                value: "IC".into(),
                kind: "Subcircuit".into(),
                footprint_ref: "IC2".into(),
                x,
                y: 10.0,
                rot: 0.0,
                pins: vec![
                    DocSchPin {
                        num: "1".into(),
                        name: "P1".into(),
                        x: -2.0,
                        y: 0.0,
                        net: p1.0.into(),
                        pin_type: Some(p1.1),
                        extra: BTreeMap::new(),
                    },
                    DocSchPin {
                        num: "2".into(),
                        name: "P2".into(),
                        x: 2.0,
                        y: 0.0,
                        net: p2.0.into(),
                        pin_type: Some(p2.1),
                        extra: BTreeMap::new(),
                    },
                ],
                extra: BTreeMap::new(),
            }
        };
    doc.schematic.symbols.push(mk_sym(
        "sym-u1",
        "U1",
        10.0,
        ("NET_A", ErcPinType::Output),
        ("NET_C", ErcPinType::Input),
    ));
    doc.schematic.symbols.push(mk_sym(
        "sym-u2",
        "U2",
        20.0,
        ("NET_B", ErcPinType::Output),
        ("NET_C", ErcPinType::Input),
    ));
    doc.schematic.symbols.push(mk_sym(
        "sym-u3",
        "U3",
        30.0,
        ("NET_A", ErcPinType::Input),
        ("NET_B", ErcPinType::Input),
    ));

    // PCB diverges from schematic on U1:
    // - U1.1 is misassigned to NET_B -> mismatch AND creates a PCB output conflict with U2.1!
    // - U1.2 is missing from pad_nets -> mismatch (unassigned on PCB)!
    doc.parts.push(make_part(
        "p-u1",
        "U1",
        "IC2",
        [10.0, 15.0],
        BTreeMap::from([("1".into(), "NET_B".into())]),
    ));
    doc.parts.push(make_part(
        "p-u2",
        "U2",
        "IC2",
        [20.0, 15.0],
        BTreeMap::from([("1".into(), "NET_B".into()), ("2".into(), "NET_C".into())]),
    ));
    doc.parts.push(make_part(
        "p-u3",
        "U3",
        "IC2",
        [30.0, 15.0],
        BTreeMap::from([("1".into(), "NET_A".into()), ("2".into(), "NET_B".into())]),
    ));

    let erc = run_erc(&doc);
    assert!(!erc.passed());

    let mismatches = erc.violations_by_kind(ErcViolationKind::NetMismatch);
    assert_eq!(
        mismatches.len(),
        2,
        "expected 2 schematic-to-PCB net mismatches (U1.1 wrong net, U1.2 missing net), got: {mismatches:?}"
    );
    assert_eq!(erc.summary.net_mismatch_violations, 2);
    assert!(mismatches.iter().any(|v| v.refdes == "U1" && v.pin == "1"));
    assert!(mismatches.iter().any(|v| v.refdes == "U1" && v.pin == "2"));

    let conflicts = erc.violations_by_kind(ErcViolationKind::OutputOutputConflict);
    assert_eq!(
        conflicts.len(),
        1,
        "expected PCB-side output-to-output conflict between U1.1 and U2.1 on NET_B, got: {conflicts:?}"
    );
    assert_eq!(conflicts[0].net, "NET_B");

    // Once PCB pad_nets are reconciled with the schematic, ERC passes with zero findings.
    let u1 = doc.parts.iter_mut().find(|p| p.refdes == "U1").unwrap();
    u1.pad_nets.insert("1".into(), "NET_A".into());
    u1.pad_nets.insert("2".into(), "NET_C".into());
    let clean = run_erc(&doc);
    assert!(
        clean.passed() && clean.violations.is_empty(),
        "reconciled schematic + PCB must pass ERC cleanly, got: {:?}",
        clean.violations
    );
}
