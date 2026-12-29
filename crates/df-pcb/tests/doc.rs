use df_pcb::{
    lib_soic8, parse_kicad_mod, write_kicad_mod, CutoutKind, DocCourtyard, DocCutout, DocDim,
    DocFootprint, DocFootprintGraphic, DocNet, DocOutlineSegment, DocPad, DocPart, DocText,
    DocThermal, DocTrack, DocVia, DocZone, DrcConfig, PadKind, PadShape, PcbDoc, RouterConfig,
    SvgPreviewOptions, MAX_DOC_PADS, MAX_DOC_TRACK_SEGMENTS, MAX_NETLIST_BYTES,
    MAX_NETLIST_COMPONENTS, PCB_DOC_SCHEMA,
};
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn empty_and_tia_carrier_docs_roundtrip_json_and_preserve_unknown_fields() {
    // 1. Empty 2-layer and 4-layer documents round-trip losslessly
    for layers in [2usize, 4] {
        let mut doc = PcbDoc::new_empty(format!("Empty {layers}L"), 50.0, 30.0, layers)
            .expect("valid empty doc");
        assert_eq!(doc.schema, PCB_DOC_SCHEMA);
        assert_eq!(doc.summary().copper_layers, layers);

        // Inject unknown forward-compatible fields at root and nested levels
        doc.extra.insert(
            "future_editor_meta".to_string(),
            json!({ "rev": 7, "tag": "v3-beta" }),
        );
        doc.board
            .extra
            .insert("panel_tabs".to_string(), json!(["north", "south"]));
        doc.rules
            .extra
            .insert("impedance_profile".to_string(), json!("50ohm-se"));
        doc.nets[0]
            .extra
            .insert("color_hint".to_string(), json!("#00ff88"));

        let text = doc.to_json_pretty().expect("serialize");
        assert!(text.contains("\"future_editor_meta\""));
        assert!(text.contains("\"panel_tabs\""));
        assert!(text.contains("\"impedance_profile\""));
        assert!(text.contains("\"color_hint\""));

        let back = PcbDoc::from_json(&text).expect("deserialize + validate");
        assert_eq!(back, doc);
        assert_eq!(
            back.extra.get("future_editor_meta"),
            Some(&json!({ "rev": 7, "tag": "v3-beta" }))
        );
        assert_eq!(
            back.board.extra.get("panel_tabs"),
            Some(&json!(["north", "south"]))
        );
    }

    // 2. Full-featured document with arcs, zones, texts, dims, and schematic round-trips cleanly
    let mut rich = PcbDoc::from_tia_carrier(2, true).expect("TIA carrier 2L doc");
    rich.zones.push(DocZone {
        id: "zone-gnd-1".to_string(),
        net: "0".to_string(),
        layer: "B.Cu".to_string(),
        poly: vec![[1.0, 1.0], [34.0, 1.0], [34.0, 24.0], [1.0, 24.0]],
        clearance: 0.25,
        min_width: 0.20,
        thermal: DocThermal {
            gap: 0.25,
            spoke: 0.30,
            extra: BTreeMap::new(),
        },
        priority: 0,
        fill: Some(vec![vec![
            [1.5, 1.5],
            [33.5, 1.5],
            [33.5, 23.5],
            [1.5, 23.5],
        ]]),
        extra: BTreeMap::from([("hatch".to_string(), json!("solid"))]),
    });
    rich.texts.push(DocText {
        id: "txt-1".to_string(),
        text: "LYSO TIA Rev.A".to_string(),
        layer: "F.SilkS".to_string(),
        x: 17.5,
        y: 23.0,
        size: 1.2,
        thickness: 0.15,
        rot: 0.0,
        extra: BTreeMap::new(),
    });
    rich.dims.push(DocDim {
        id: "dim-1".to_string(),
        layer: "F.Fab".to_string(),
        a: [0.0, 0.0],
        b: [35.0, 0.0],
        offset: -3.0,
        text: Some("35.0 mm".to_string()),
        extra: BTreeMap::new(),
    });

    let rich_json = rich.to_json_pretty().expect("serialize rich");
    let rich_back = PcbDoc::from_json(&rich_json).expect("round-trip rich");
    assert_eq!(rich_back, rich);
    assert_eq!(rich_back.zones[0].extra.get("hatch"), Some(&json!("solid")));
}

#[test]
fn tia_carrier_doc_runs_drc_svg_gerber_and_kicad_cleanly_on_2l_and_4l() {
    for layers in [2usize, 4] {
        let doc = PcbDoc::from_tia_carrier(layers, true)
            .unwrap_or_else(|e| panic!("TIA carrier {layers}L failed: {e:?}"));
        let summary = doc.summary();
        assert_eq!(summary.copper_layers, layers);
        assert!((summary.width_mm - 35.0).abs() < 0.05);
        assert!((summary.height_mm - 25.0).abs() < 0.05);
        assert_eq!(doc.board.cutouts.len(), 4);
        assert!(doc.board.cutouts.iter().all(|c| c.kind == CutoutKind::Hole));
        assert!(summary.parts >= 12);
        assert!(summary.tracks > 0);

        // JSON round-trip before running downstream engines
        let roundtripped = PcbDoc::from_json(&doc.to_json().unwrap()).unwrap();

        // 1. DRC must pass with 0 blocking errors
        let drc = roundtripped
            .run_drc(&DrcConfig::default())
            .unwrap_or_else(|e| panic!("DRC {layers}L failed: {e:?}"));
        assert!(
            drc.passed(),
            "TIA carrier {layers}L DRC via PcbDoc must pass, violations: {:?}",
            drc.violations
        );

        // 2. SVG preview contains all components and net metadata
        let svg = roundtripped
            .render_svg(&SvgPreviewOptions::default())
            .expect("SVG render");
        assert!(svg.starts_with("<svg "));
        assert!(svg.trim_end().ends_with("</svg>"));
        assert!(svg.contains("data-net=\"det_in\""));
        for part in &roundtripped.parts {
            assert!(svg.contains(&part.refdes), "SVG missing {}", part.refdes);
        }

        // 3. RS-274X Gerber + Excellon drill export
        let gerber = roundtripped.export_gerber().expect("Gerber export");
        assert_eq!(gerber.bundle_sha256.len(), 64);
        for name in ["F_Cu.gtl", "B_Cu.gbl", "Edge_Cuts.gm1", "F_SilkS.gto"] {
            let text = gerber
                .gerber_layers
                .get(name)
                .unwrap_or_else(|| panic!("missing layer {name}"));
            assert!(text.contains("%MOMM*%"), "{name} missing %MOMM*%");
            assert!(text.contains("%FSLAX46Y46*%"), "{name} missing format spec");
            assert!(text.trim_end().ends_with("M02*"), "{name} missing M02*");
        }
        assert!(gerber.excellon_drill.starts_with("M48\n"));
        assert!(gerber.excellon_drill.trim_end().ends_with("M30"));
        assert!(gerber.drill_hit_count >= 4);

        // 4. KiCad PCB export
        let kicad = roundtripped.export_kicad_pcb().expect("KiCad export");
        assert!(kicad.starts_with("(kicad_pcb (version 20221018)"));
        assert!(kicad.contains("X_TIA"));
        if layers == 4 {
            assert!(kicad.contains("\"In1.Cu\""));
            assert!(kicad.contains("\"In2.Cu\""));
        }
    }
}

#[test]
fn netlist_conversion_populates_pcb_and_schematic_and_routes_through_pipeline() {
    let netlist = "\
* Simple RC low-pass filter
V1 vin 0 DC 5
R1 vin vout 1k
R2 vout 0 10k
C1 vout 0 100p
.end
";
    let mut doc = PcbDoc::from_netlist(netlist, None, None).expect("convert netlist");
    assert_eq!(doc.schema, PCB_DOC_SCHEMA);
    assert_eq!(doc.name, "Simple RC low-pass filter");
    assert_eq!(doc.parts.len(), 4);
    assert_eq!(doc.schematic.symbols.len(), 4);
    assert!(!doc.schematic.wires.is_empty());
    assert!(!doc.schematic.labels.is_empty());

    // Route, DRC, SVG, and Gerber all work directly on the converted document
    let report = doc
        .route(&RouterConfig::astar())
        .expect("route netlist doc");
    assert!(
        report.is_complete(),
        "netlist doc should route 100%: {report:?}"
    );

    let drc = doc.run_drc(&DrcConfig::default()).expect("DRC netlist doc");
    assert!(
        drc.passed(),
        "routed netlist doc DRC failed: {:?}",
        drc.violations
    );

    let svg = doc
        .render_svg(&SvgPreviewOptions::default())
        .expect("SVG netlist doc");
    assert!(svg.contains("V1") && svg.contains("R1") && svg.contains("R2") && svg.contains("C1"));

    let gerber = doc.export_gerber().expect("Gerber netlist doc");
    assert!(gerber.gerber_layers.contains_key("F_Cu.gtl"));

    // Arc track tessellates cleanly through DRC + SVG + Gerber
    doc.tracks.push(DocTrack {
        id: "trk-arc-test".to_string(),
        net: "vin".to_string(),
        layer: "F.Cu".to_string(),
        width: 0.25,
        a: [5.0, 5.0],
        b: [9.0, 5.0],
        arc_mid: Some([7.0, 7.0]),
        extra: BTreeMap::new(),
    });
    assert!(doc.validate().is_ok());
    assert!(doc.render_svg(&SvgPreviewOptions::default()).is_ok());
    assert!(doc.export_gerber().is_ok());
}

#[test]
fn malformed_and_hostile_documents_are_rejected_without_panicking() {
    // 1. Syntax error
    assert!(PcbDoc::from_json("{not valid json").is_err());

    // 2. Wrong schema version
    let mut bad_schema = PcbDoc::new_empty("BadSchema", 30.0, 20.0, 2).unwrap();
    bad_schema.schema = "detforge.pcb/v1".to_string();
    let errs = bad_schema.validate().unwrap_err();
    assert!(errs.iter().any(|e| e.path.as_deref() == Some("schema")));

    // 3. Empty name
    let mut bad_name = PcbDoc::new_empty("Ok", 30.0, 20.0, 2).unwrap();
    bad_name.name = "   ".to_string();
    assert!(bad_name
        .validate()
        .unwrap_err()
        .iter()
        .any(|e| e.path.as_deref() == Some("name")));

    // 4. Open (disconnected) board outline
    let mut open_outline = PcbDoc::new_empty("Open", 30.0, 20.0, 2).unwrap();
    open_outline.board.outline.pop();
    assert!(open_outline
        .validate()
        .unwrap_err()
        .iter()
        .any(|e| e.path.as_deref() == Some("board.outline")));

    // 5. Degenerate collinear arc on outline
    let mut bad_arc = PcbDoc::new_empty("BadArc", 30.0, 20.0, 2).unwrap();
    bad_arc.board.outline[0] = DocOutlineSegment::arc([0.0, 0.0], [15.0, 0.0], [30.0, 0.0]);
    assert!(bad_arc
        .validate()
        .unwrap_err()
        .iter()
        .any(|e| e.path.as_deref() == Some("board.outline")));

    // 6. Missing footprint_ref and duplicate ID
    let mut missing_fp = PcbDoc::new_empty("MissingFp", 30.0, 20.0, 2).unwrap();
    missing_fp.parts.push(DocPart {
        id: "net-1".to_string(), // collides with existing net-1 id!
        refdes: "R1".to_string(),
        value: "1k".to_string(),
        mpn: String::new(),
        footprint_ref: "NO_SUCH_FP".to_string(),
        x: 10.0,
        y: 10.0,
        rot: 0.0,
        side: df_pcb::BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets: BTreeMap::from([("1".to_string(), "UNDEFINED_NET".to_string())]),
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });
    let errs = missing_fp.validate().unwrap_err();
    assert!(errs.iter().any(|e| e.message.contains("duplicate id")));
    assert!(errs
        .iter()
        .any(|e| e.path.as_deref() == Some("parts[0].footprint_ref")));
    assert!(errs
        .iter()
        .any(|e| e.path.as_deref() == Some("parts[0].pad_nets.1")));

    // 7. Track on inner layer of a 2-layer board + bad via (dia <= drill & same layer)
    let mut bad_copper = PcbDoc::new_empty("BadCopper", 30.0, 20.0, 2).unwrap();
    bad_copper.tracks.push(DocTrack {
        id: "trk-bad".to_string(),
        net: "GND".to_string(),
        layer: "In1.Cu".to_string(),
        width: 0.25,
        a: [5.0, 5.0],
        b: [10.0, 5.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    bad_copper.vias.push(DocVia {
        id: "via-bad".to_string(),
        net: "GND".to_string(),
        x: 10.0,
        y: 10.0,
        drill: 0.50,
        dia: 0.40,
        from: "F.Cu".to_string(),
        to: "F.Cu".to_string(),
        extra: BTreeMap::new(),
    });
    let errs = bad_copper.validate().unwrap_err();
    assert!(errs
        .iter()
        .any(|e| e.path.as_deref() == Some("tracks[0].layer")));
    assert!(errs
        .iter()
        .any(|e| e.path.as_deref() == Some("vias[0].dia")));
    assert!(errs.iter().any(|e| e.path.as_deref() == Some("vias[0].to")));

    // 8. Non-finite coordinates and invalid thru-hole pad drill >= pad size
    let mut bad_num = PcbDoc::new_empty("BadNum", 30.0, 20.0, 2).unwrap();
    bad_num.board.thickness_mm = f64::NAN;
    bad_num.board.cutouts.push(DocCutout::hole(
        "cut-bad",
        [f64::INFINITY, 5.0],
        -1.0,
        false,
    ));
    bad_num.footprints.insert(
        "TH_BAD".to_string(),
        DocFootprint {
            name: "TH_BAD".to_string(),
            description: String::new(),
            tags: Vec::new(),
            pads: vec![DocPad {
                num: "1".to_string(),
                kind: PadKind::ThruHole,
                shape: PadShape::Circle,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                w: 1.0,
                h: 1.0,
                drill: Some(1.2),
                roundrect_ratio: None,
                layers: vec!["*.Cu".to_string()],
                extra: BTreeMap::new(),
            }],
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    let errs = bad_num.validate().unwrap_err();
    assert!(errs
        .iter()
        .any(|e| e.path.as_deref() == Some("board.thickness_mm")));
    assert!(errs
        .iter()
        .any(|e| e.path.as_deref() == Some("footprints.TH_BAD.pads[0].drill")));

    // 9. Unknown net class
    let mut bad_cls = PcbDoc::new_empty("BadCls", 30.0, 20.0, 2).unwrap();
    bad_cls.nets.push(DocNet {
        id: "net-2".to_string(),
        name: "SIG".to_string(),
        class: "nonexistent_class".to_string(),
        extra: BTreeMap::new(),
    });
    assert!(bad_cls
        .validate()
        .unwrap_err()
        .iter()
        .any(|e| e.path.as_deref() == Some("nets[1].class")));

    // 10. Empty and malformed netlists
    assert!(PcbDoc::from_netlist("", None, None).is_err());
    assert!(PcbDoc::from_netlist("* title only\n.end\n", None, None).is_err());
    assert!(PcbDoc::from_netlist("* bad\nR1 only_one_node\n.end\n", None, None).is_err());
}

#[test]
fn pad_limit_20000_and_track_limit_100000_are_enforced_exactly() {
    // Reusable 100-pad footprint
    let mut pads_100 = Vec::with_capacity(100);
    for i in 0..100 {
        pads_100.push(DocPad {
            num: format!("{}", i + 1),
            kind: PadKind::Smd,
            shape: PadShape::Rect,
            x: (i % 10) as f64 * 0.5,
            y: (i / 10) as f64 * 0.5,
            rot: 0.0,
            w: 0.3,
            h: 0.3,
            drill: None,
            roundrect_ratio: None,
            layers: vec!["F.Cu".to_string()],
            extra: BTreeMap::new(),
        });
    }
    let fp_100 = DocFootprint {
        name: "BGA100".to_string(),
        description: String::new(),
        tags: Vec::new(),
        pads: pads_100,
        courtyard: None,
        graphics: Vec::new(),
        extra: BTreeMap::new(),
    };
    let fp_1 = DocFootprint {
        name: "TP1".to_string(),
        description: String::new(),
        tags: Vec::new(),
        pads: vec![DocPad {
            num: "1".to_string(),
            kind: PadKind::Smd,
            shape: PadShape::Circle,
            x: 0.0,
            y: 0.0,
            rot: 0.0,
            w: 0.5,
            h: 0.5,
            drill: None,
            roundrect_ratio: None,
            layers: vec!["F.Cu".to_string()],
            extra: BTreeMap::new(),
        }],
        courtyard: None,
        graphics: Vec::new(),
        extra: BTreeMap::new(),
    };

    // Exactly 20,000 placed pads (200 parts x 100 pads) must PASS
    let mut doc = PcbDoc::new_empty("LimitTest", 500.0, 500.0, 2).unwrap();
    doc.footprints.insert("BGA100".to_string(), fp_100);
    doc.footprints.insert("TP1".to_string(), fp_1);
    for i in 0..200 {
        doc.parts.push(DocPart {
            id: format!("part-{i}"),
            refdes: format!("U{i}"),
            value: String::new(),
            mpn: String::new(),
            footprint_ref: "BGA100".to_string(),
            x: 10.0 + (i % 20) as f64 * 10.0,
            y: 10.0 + (i / 20) as f64 * 10.0,
            rot: 0.0,
            side: df_pcb::BoardSide::Top,
            locked: false,
            model3d: None,
            datasheet: None,
            pad_nets: BTreeMap::new(),
            pin_types: BTreeMap::new(),
            extra: BTreeMap::new(),
        });
    }
    assert_eq!(doc.placed_pad_count(), MAX_DOC_PADS);
    assert!(doc.validate().is_ok(), "exactly 20,000 pads must be valid");

    // 20,001st pad must FAIL validation
    doc.parts.push(DocPart {
        id: "part-over".to_string(),
        refdes: "TP_OVER".to_string(),
        value: String::new(),
        mpn: String::new(),
        footprint_ref: "TP1".to_string(),
        x: 250.0,
        y: 250.0,
        rot: 0.0,
        side: df_pcb::BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets: BTreeMap::new(),
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });
    assert_eq!(doc.placed_pad_count(), MAX_DOC_PADS + 1);
    let errs = doc.validate().unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.path.as_deref() == Some("parts") && e.message.contains("20000")),
        "expected pad-limit error, got: {errs:?}"
    );

    // Track segment limit: 100,001 tracks must FAIL validation
    let mut track_doc = PcbDoc::new_empty("TrackLimit", 200.0, 200.0, 2).unwrap();
    track_doc.tracks = (0..=MAX_DOC_TRACK_SEGMENTS)
        .map(|i| DocTrack {
            id: format!("t-{i}"),
            net: "GND".to_string(),
            layer: "F.Cu".to_string(),
            width: 0.25,
            a: [1.0, 1.0],
            b: [2.0, 1.0],
            arc_mid: None,
            extra: BTreeMap::new(),
        })
        .collect();
    let terrs = track_doc.validate().unwrap_err();
    assert!(
        terrs
            .iter()
            .any(|e| e.path.as_deref() == Some("tracks") && e.message.contains("100000")),
        "expected track-limit error, got: {terrs:?}"
    );
}

#[test]
fn doc_footprint_kicad_mod_conversion_flips_y_and_preserves_ccw_rotation() {
    // Asymmetric Y-up DocFootprint:
    // - Pad 1 is top-left in Y-up (-2.0, +1.5), rotated +30 deg CCW
    // - Pad 2 is lower-left in Y-up (-2.0, -0.5), rotated -45 deg CCW
    // - Pad 3 is on X axis (+1.5, 0.0), rotated 0 deg (must not become -0.0)
    // - Asymmetric courtyard extends +2.5 mm up and -1.0 mm down in Y-up
    let doc_fp = DocFootprint {
        name: "Asym_Test_FP".to_string(),
        description: "Asymmetric Y-frame verification footprint".to_string(),
        tags: vec!["asym".to_string()],
        pads: vec![
            DocPad {
                num: "1".to_string(),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x: -2.0,
                y: 1.5,
                rot: 30.0,
                w: 1.4,
                h: 0.6,
                drill: None,
                roundrect_ratio: None,
                layers: vec![
                    "F.Cu".to_string(),
                    "F.Paste".to_string(),
                    "F.Mask".to_string(),
                ],
                extra: BTreeMap::new(),
            },
            DocPad {
                num: "2".to_string(),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x: -2.0,
                y: -0.5,
                rot: -45.0,
                w: 1.4,
                h: 0.6,
                drill: None,
                roundrect_ratio: None,
                layers: vec![
                    "F.Cu".to_string(),
                    "F.Paste".to_string(),
                    "F.Mask".to_string(),
                ],
                extra: BTreeMap::new(),
            },
            DocPad {
                num: "3".to_string(),
                kind: PadKind::Smd,
                shape: PadShape::Circle,
                x: 1.5,
                y: 0.0,
                rot: 0.0,
                w: 0.8,
                h: 0.8,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".to_string()],
                extra: BTreeMap::new(),
            },
        ],
        courtyard: Some(DocCourtyard {
            min_x: -3.0,
            min_y: -1.0,
            max_x: 2.5,
            max_y: 2.5,
            extra: BTreeMap::new(),
        }),
        graphics: Vec::new(),
        extra: BTreeMap::new(),
    };

    // 1. DocFootprint (Y-up) -> Footprint (KiCad Y-down): Y flips, courtyard mirrors, CCW rot kept
    let kicad_fp = doc_fp.to_footprint();
    assert!((kicad_fp.pads[0].position_mm[0] - (-2.0)).abs() < 1e-12);
    assert!((kicad_fp.pads[0].position_mm[1] - (-1.5)).abs() < 1e-12);
    assert!((kicad_fp.pads[0].rotation_deg - 30.0).abs() < 1e-12);
    assert!((kicad_fp.pads[1].position_mm[1] - 0.5).abs() < 1e-12);
    assert!((kicad_fp.pads[1].rotation_deg - (-45.0)).abs() < 1e-12);
    assert_eq!(kicad_fp.pads[2].position_mm[1], 0.0);
    assert!(!kicad_fp.pads[2].position_mm[1].is_sign_negative());
    let cy = kicad_fp.courtyard.expect("courtyard");
    assert!((cy.min_x_mm - (-3.0)).abs() < 1e-12);
    assert!((cy.max_x_mm - 2.5).abs() < 1e-12);
    assert!((cy.min_y_mm - (-2.5)).abs() < 1e-12);
    assert!((cy.max_y_mm - 1.0).abs() < 1e-12);

    // 2. Round-trip through .kicad_mod S-expression and back to DocFootprint (Y-up)
    let mod_text = write_kicad_mod(&kicad_fp);
    assert!(mod_text.contains("(at -2.0000 -1.5000 30.0000)"));
    assert!(mod_text.contains("(at -2.0000 0.5000 -45.0000)"));
    let parsed = parse_kicad_mod(&mod_text).expect("parse written .kicad_mod");
    let back = DocFootprint::from_footprint(&parsed);
    assert_eq!(back, doc_fp);

    // 3. Built-in KiCad library SOIC-8 (Y-down: Pin 1 at y = -1.905) maps to Y-up Pin 1 at y = +1.905
    let soic_kicad = lib_soic8();
    assert!((soic_kicad.pads[0].position_mm[1] - (-1.905)).abs() < 1e-9);
    let soic_doc = DocFootprint::from_footprint(&soic_kicad);
    assert!((soic_doc.pads[0].y - 1.905).abs() < 1e-9);
    assert!((soic_doc.pads[3].y - (-1.905)).abs() < 1e-9);
    assert_eq!(soic_doc.to_footprint(), soic_kicad);

    // 4. PcbDoc::export_kicad_pcb flips Y exactly once via gerber::export_kicad_pcb (no double flip)
    let mut doc = PcbDoc::new_empty("AsymBoard", 40.0, 30.0, 2).unwrap();
    doc.footprints.insert("ASYM".to_string(), doc_fp);
    doc.parts.push(DocPart {
        id: "part-asym".to_string(),
        refdes: "U1".to_string(),
        value: "ASYM".to_string(),
        mpn: String::new(),
        footprint_ref: "ASYM".to_string(),
        x: 10.0,
        y: 10.0,
        rot: 0.0,
        side: df_pcb::BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets: BTreeMap::new(),
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });
    let kicad_pcb = doc.export_kicad_pcb().expect("export .kicad_pcb");
    // Board max_y = 30.0 -> center (10, 10) becomes (10, 20); Pad 1 offset (-2, +1.5) becomes (-2, -1.5)
    assert!(
        kicad_pcb.contains("(at 10.0000 20.0000)"),
        "expected footprint center (10, 20) in Y-down KiCad PCB:\n{kicad_pcb}"
    );
    assert!(
        kicad_pcb.contains("(pad \"1\" smd circle (at -2.0000 -1.5000)"),
        "expected pad 1 at (-2, -1.5) in Y-down KiCad PCB:\n{kicad_pcb}"
    );
}

#[test]
fn from_netlist_enforces_dims_length_element_limits_and_non_finite_graphics_and_fills() {
    let valid_nl = "* Divider\nV1 in 0 DC 5\nR1 in out 1k\nR2 out 0 1k\n.end\n";

    // 1. Invalid width_mm / height_mm values are rejected before conversion
    for (w, h) in [
        (Some(-5.0), None),
        (Some(0.0), None),
        (Some(4.9), None),
        (Some(f64::NAN), None),
        (Some(f64::INFINITY), None),
        (Some(2001.0), None),
        (None, Some(-1.0)),
        (None, Some(0.0)),
        (None, Some(4.9)),
        (None, Some(f64::NAN)),
        (None, Some(f64::NEG_INFINITY)),
        (None, Some(2001.0)),
    ] {
        assert!(
            PcbDoc::from_netlist(valid_nl, w, h).is_err(),
            "expected error for width={w:?}, height={h:?}"
        );
    }

    // 2. Oversized netlist text length (> MAX_NETLIST_BYTES) is rejected
    let oversized = format!("* big\nR1 a 0 1k\n{}", " ".repeat(MAX_NETLIST_BYTES + 1));
    assert!(PcbDoc::from_netlist(&oversized, None, None).is_err());

    // 3. Element count > MAX_NETLIST_COMPONENTS is rejected
    let mut too_many = String::from("* too many\n");
    for i in 0..=MAX_NETLIST_COMPONENTS {
        too_many.push_str(&format!("R{i} n{i} 0 1k\n"));
    }
    too_many.push_str(".end\n");
    assert!(too_many.len() <= MAX_NETLIST_BYTES);
    let errs = PcbDoc::from_netlist(&too_many, None, None).unwrap_err();
    let limit_str = MAX_NETLIST_COMPONENTS.to_string();
    assert!(errs.iter().any(|e| e.message.contains(&limit_str)));

    // 4. Valid explicit dimensions work
    let ok = PcbDoc::from_netlist(valid_nl, Some(75.0), Some(45.0)).expect("valid netlist dims");
    assert!((ok.summary().width_mm - 75.0).abs() < 1e-6);
    assert!((ok.summary().height_mm - 45.0).abs() < 1e-6);

    // 5. Non-finite footprint graphics and zone fill coordinates are rejected by validate and all pipelines
    let mut bad_doc = PcbDoc::new_empty("NonFiniteExtras", 40.0, 30.0, 2).unwrap();
    bad_doc.footprints.insert(
        "FP_G".to_string(),
        DocFootprint {
            name: "FP_G".to_string(),
            description: String::new(),
            tags: Vec::new(),
            pads: Vec::new(),
            courtyard: None,
            graphics: vec![DocFootprintGraphic {
                kind: "circle".to_string(),
                layer: "F.SilkS".to_string(),
                a: Some([f64::NAN, 0.0]),
                b: None,
                center: Some([0.0, f64::INFINITY]),
                radius: Some(-0.5),
                poly: vec![[0.0, f64::NAN]],
                width: 0.12,
                extra: BTreeMap::new(),
            }],
            extra: BTreeMap::new(),
        },
    );
    bad_doc.zones.push(DocZone {
        id: "z-nan-fill".to_string(),
        net: "GND".to_string(),
        layer: "B.Cu".to_string(),
        poly: vec![[1.0, 1.0], [10.0, 1.0], [10.0, 10.0], [1.0, 10.0]],
        clearance: 0.25,
        min_width: 0.20,
        thermal: DocThermal::default(),
        priority: 0,
        fill: Some(vec![vec![[1.0, 1.0], [f64::NAN, 2.0], [3.0, 3.0]]]),
        extra: BTreeMap::new(),
    });
    let g_errs = bad_doc.validate().unwrap_err();
    for expected_path in [
        "footprints.FP_G.graphics[0].a",
        "footprints.FP_G.graphics[0].center",
        "footprints.FP_G.graphics[0].radius",
        "footprints.FP_G.graphics[0].poly[0]",
        "zones[0].fill[0]",
    ] {
        assert!(
            g_errs
                .iter()
                .any(|e| e.path.as_deref() == Some(expected_path)),
            "expected validation error at '{expected_path}', got: {g_errs:?}"
        );
    }
    assert!(bad_doc.run_drc(&DrcConfig::default()).is_err());
    assert!(bad_doc.render_svg(&SvgPreviewOptions::default()).is_err());
    assert!(bad_doc.export_gerber().is_err());
    assert!(bad_doc.export_kicad_pcb().is_err());
}

#[test]
fn doc_trace_impedance_matches_parasitics_kernels_on_2l_and_4l() {
    use df_pcb::{microstrip_hammerstad_jensen, ParasiticConfig, TraceGeometryKind};

    let doc_2l = PcbDoc::from_tia_carrier(2, true).expect("TIA 2L");
    let cfg = ParasiticConfig::default();
    let imp_2l = doc_2l
        .trace_impedance_by_layer(0.25, &cfg)
        .expect("2L impedance");
    assert_eq!(imp_2l.len(), 2);
    assert_eq!(imp_2l[0].layer_name, "F.Cu");
    assert_eq!(imp_2l[1].layer_name, "B.Cu");
    assert_eq!(imp_2l[0].geometry, TraceGeometryKind::Microstrip);
    let direct = microstrip_hammerstad_jensen(
        0.25,
        imp_2l[0].ref_height_mm,
        imp_2l[0].copper_thickness_mm,
        4.4,
    )
    .unwrap();
    assert!((imp_2l[0].z0_ohm - direct.z0_ohm).abs() < 0.5);
    assert!(imp_2l[0].delay_ps_per_mm > 3.0);
    assert!(imp_2l[0].ampacity_a > 0.1);

    let doc_4l = PcbDoc::from_tia_carrier(4, true).expect("TIA 4L");
    let imp_4l = doc_4l
        .trace_impedance_by_layer(0.20, &cfg)
        .expect("4L impedance");
    assert_eq!(imp_4l.len(), 4);
    assert_eq!(imp_4l[0].geometry, TraceGeometryKind::Microstrip);
    assert_eq!(imp_4l[1].geometry, TraceGeometryKind::Stripline);
    assert_eq!(imp_4l[2].geometry, TraceGeometryKind::Stripline);
    assert_eq!(imp_4l[3].geometry, TraceGeometryKind::Microstrip);

    // Invalid trace widths rejected cleanly
    assert!(doc_2l.trace_impedance_by_layer(0.0, &cfg).is_err());
    assert!(doc_2l.trace_impedance_by_layer(-0.2, &cfg).is_err());
    assert!(doc_2l.trace_impedance_by_layer(f64::NAN, &cfg).is_err());
    assert!(doc_2l.trace_impedance_by_layer(200.0, &cfg).is_err());
}

#[test]
fn drc_detects_pad_shape_shorts_for_unconnected_and_different_net_pads() {
    use df_pcb::DrcViolationKind;

    let make_doc = |tracks: Vec<DocTrack>| -> PcbDoc {
        let mut doc = PcbDoc::new_empty("PadShortTest", 30.0, 20.0, 2).expect("empty doc");
        doc.nets.push(DocNet {
            id: "net-a".to_string(),
            name: "A".to_string(),
            class: "default".to_string(),
            extra: BTreeMap::new(),
        });
        doc.nets.push(DocNet {
            id: "net-b".to_string(),
            name: "B".to_string(),
            class: "default".to_string(),
            extra: BTreeMap::new(),
        });
        doc.footprints.insert(
            "R_TWO".to_string(),
            DocFootprint {
                name: "R_TWO".to_string(),
                description: "two rectangular SMD pads".to_string(),
                tags: Vec::new(),
                pads: vec![
                    DocPad {
                        num: "1".to_string(),
                        kind: PadKind::Smd,
                        shape: PadShape::Rect,
                        x: -1.2,
                        y: 0.0,
                        rot: 0.0,
                        w: 0.9,
                        h: 1.2,
                        drill: None,
                        roundrect_ratio: None,
                        layers: vec!["F.Cu".to_string()],
                        extra: BTreeMap::new(),
                    },
                    DocPad {
                        num: "2".to_string(),
                        kind: PadKind::Smd,
                        shape: PadShape::Rect,
                        x: 1.2,
                        y: 0.0,
                        rot: 0.0,
                        w: 0.9,
                        h: 1.2,
                        drill: None,
                        roundrect_ratio: None,
                        layers: vec!["F.Cu".to_string()],
                        extra: BTreeMap::new(),
                    },
                ],
                courtyard: None,
                graphics: Vec::new(),
                extra: BTreeMap::new(),
            },
        );
        let mk_part = |id: &str, refdes: &str, x: f64, y: f64, pad_nets| DocPart {
            id: id.to_string(),
            refdes: refdes.to_string(),
            value: String::new(),
            mpn: String::new(),
            footprint_ref: "R_TWO".to_string(),
            x,
            y,
            rot: 0.0,
            side: df_pcb::BoardSide::Top,
            locked: false,
            model3d: None,
            datasheet: None,
            pad_nets,
            pin_types: BTreeMap::new(),
            extra: BTreeMap::new(),
        };
        doc.parts
            .push(mk_part("p-in", "R_IN", 10.0, 15.0, BTreeMap::new()));
        doc.parts.push(mk_part(
            "p-ab",
            "R_AB",
            20.0,
            15.0,
            BTreeMap::from([
                ("1".to_string(), "A".to_string()),
                ("2".to_string(), "B".to_string()),
            ]),
        ));
        doc.parts.push(mk_part(
            "p-aa",
            "R_AA",
            10.0,
            8.0,
            BTreeMap::from([
                ("1".to_string(), "A".to_string()),
                ("2".to_string(), "A".to_string()),
            ]),
        ));
        doc.tracks = tracks;
        doc
    };

    let trk = |id: &str, net: &str, layer: &str, a: [f64; 2], b: [f64; 2]| DocTrack {
        id: id.to_string(),
        net: net.to_string(),
        layer: layer.to_string(),
        width: 0.25,
        a,
        b,
        arc_mid: None,
        extra: BTreeMap::new(),
    };

    let short_cases = [
        (
            "unconnected same-part pads across centers",
            vec![trk("k1", "", "F.Cu", [6.0, 15.0], [14.0, 15.0])],
        ),
        (
            "unconnected same-part pads touching pad edges only",
            vec![trk("k1", "", "F.Cu", [7.0, 14.35], [13.0, 14.35])],
        ),
        (
            "two touching net-less tracks bridging unconnected pads",
            vec![
                trk("k1", "", "F.Cu", [8.8, 15.0], [10.0, 15.0]),
                trk("k2", "", "F.Cu", [10.0, 15.0], [11.2, 15.0]),
            ],
        ),
        (
            "different-net same-part pads bridged by netted track",
            vec![trk("k1", "A", "F.Cu", [18.8, 15.0], [21.2, 15.0])],
        ),
        (
            "different-net same-part pads bridged by net-less track",
            vec![trk("k1", "", "F.Cu", [18.8, 15.0], [21.2, 15.0])],
        ),
    ];

    for (label, tracks) in short_cases {
        let doc = make_doc(tracks);
        let drc = doc
            .run_drc(&DrcConfig::default())
            .unwrap_or_else(|e| panic!("DRC failed for {label}: {e:?}"));
        let shorts = drc
            .violations
            .iter()
            .filter(|v| v.kind == DrcViolationKind::ShortCircuit)
            .count();
        assert!(
            shorts > 0 && drc.summary.short_circuit_violations > 0,
            "expected ShortCircuit violation for '{label}', got: {:?}",
            drc.violations
        );
    }

    let clean_cases = [
        (
            "same-net pads joined by matching net track",
            vec![trk("k1", "A", "F.Cu", [8.8, 8.0], [11.2, 8.0])],
        ),
        (
            "opposite copper layer under SMD pads",
            vec![trk("k1", "", "B.Cu", [7.0, 15.0], [13.0, 15.0])],
        ),
    ];

    for (label, tracks) in clean_cases {
        let doc = make_doc(tracks);
        let drc = doc
            .run_drc(&DrcConfig::default())
            .unwrap_or_else(|e| panic!("DRC failed for {label}: {e:?}"));
        assert_eq!(
            drc.summary.short_circuit_violations, 0,
            "unexpected ShortCircuit for '{label}': {:?}",
            drc.violations
        );
    }
}
