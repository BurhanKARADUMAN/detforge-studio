//! UR.1 Manufacturing Package independent verification tests:
//! - Gerber X2 file & aperture attributes (`%TF.FileFunction`, `%TF.FilePolarity`, `%TA.AperFunction`)
//!   across copper, mask, paste, silkscreen, and edge cuts
//! - Separate plated (`PTH`) and non-plated (`NPTH`) Excellon NC drill files parsed back with the
//!   independent Excellon reader and matched against document hole counts, coordinates, and diameters
//! - Independent Gerber X2 reader recomputing 2D copper union area per layer and comparing against
//!   the source `PcbDoc` (relative area difference <= 0.5%)
//! - IPC-D-356A netlist independent round-trip parsing (nets, SMD/PTH/NPTH records, coordinates)
//! - BOM (refdes, value, MPN, footprint, quantity) and CPL (x, y, rotation, side) verification
//! - Byte-for-byte determinism across repeated exports
//! - Full DRC blocking and rationale-gated exception written to `SUMMARY.md`

use df_pcb::{
    compute_doc_copper_area_mm2, compute_gerber_copper_area_mm2, count_doc_drills,
    deliberate_faulty_board_fixture, export_doc_bom_csv, export_doc_cpl_csv,
    export_doc_excellon_drill_split, export_doc_gerber_rs274x, export_doc_ipc356,
    parse_excellon_drill, parse_gerber_x2, parse_ipc356, preflight_fab_export,
    relative_area_diff_pct, render_fab_summary_md, verify_fab_readback, BoardSide, DocCourtyard,
    DocCutout, DocDrcWaiver, DocFootprint, DocNet, DocNetClass, DocPad, DocPart, DocTrack, DocVia,
    DocZone, DrcConfig, PadKind, PadShape, PcbDoc, ZoneFillConfig,
};
use std::collections::BTreeMap;

/// Builds a synthetic 4-layer board containing every geometry class:
/// SMD (rect, roundrect rotated 35 deg, oval rotated 45 deg, circle), PTH pad, NPTH pad,
/// plated & unplated board mounting holes, straight + arc tracks, vias, and filled copper zones.
fn synthetic_ur1_board() -> PcbDoc {
    let mut doc = PcbDoc::new_empty("UR1 Verification Board", 50.0, 40.0, 4).unwrap();
    doc.rules.net_classes.insert(
        "power".into(),
        DocNetClass {
            description: "Supply and ground nets".into(),
            trace_width_mm: Some(0.50),
            clearance_mm: None,
            via_drill_mm: None,
            via_dia_mm: None,
            diff_pair_gap_mm: None,
            max_voltage_v: None,
            extra: BTreeMap::new(),
        },
    );
    doc.nets = vec![
        DocNet {
            id: "n-gnd".into(),
            name: "GND".into(),
            class: "power".into(),
            extra: BTreeMap::new(),
        },
        DocNet {
            id: "n-sig".into(),
            name: "DETECTOR_SIG_OUT_LONG_NET".into(),
            class: "default".into(),
            extra: BTreeMap::new(),
        },
        DocNet {
            id: "n-vcc".into(),
            name: "VCC_3V3".into(),
            class: "power".into(),
            extra: BTreeMap::new(),
        },
    ];

    doc.footprints.insert(
        "SYN_UR1_PKG".into(),
        DocFootprint {
            name: "SYN_UR1_PKG".into(),
            description: "Synthetic multi-shape test package".into(),
            tags: vec!["synthetic".into()],
            pads: vec![
                DocPad {
                    num: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x: -3.0,
                    y: -1.5,
                    rot: 0.0,
                    w: 1.4,
                    h: 0.9,
                    drill: None,
                    roundrect_ratio: None,
                    layers: vec!["F.Cu".into(), "F.Mask".into(), "F.Paste".into()],
                    extra: BTreeMap::new(),
                },
                DocPad {
                    num: "2".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::RoundRect,
                    x: 3.0,
                    y: -1.5,
                    rot: 35.0,
                    w: 1.6,
                    h: 1.0,
                    drill: None,
                    roundrect_ratio: Some(0.25),
                    layers: vec!["F.Cu".into(), "F.Mask".into(), "F.Paste".into()],
                    extra: BTreeMap::new(),
                },
                DocPad {
                    num: "3".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Oval,
                    x: 3.0,
                    y: 1.5,
                    rot: 45.0,
                    w: 1.8,
                    h: 0.9,
                    drill: None,
                    roundrect_ratio: None,
                    layers: vec!["F.Cu".into(), "F.Mask".into(), "F.Paste".into()],
                    extra: BTreeMap::new(),
                },
                DocPad {
                    num: "4".into(),
                    kind: PadKind::ThruHole,
                    shape: PadShape::Circle,
                    x: -3.0,
                    y: 1.5,
                    rot: 0.0,
                    w: 1.8,
                    h: 1.8,
                    drill: Some(0.9),
                    roundrect_ratio: None,
                    layers: vec!["*.Cu".into(), "*.Mask".into()],
                    extra: BTreeMap::new(),
                },
                DocPad {
                    num: "5".into(),
                    kind: PadKind::NpThruHole,
                    shape: PadShape::Circle,
                    x: 0.0,
                    y: 0.0,
                    rot: 0.0,
                    w: 1.2,
                    h: 1.2,
                    drill: Some(1.2),
                    roundrect_ratio: None,
                    layers: vec!["*.Mask".into()],
                    extra: BTreeMap::new(),
                },
            ],
            courtyard: Some(DocCourtyard {
                min_x: -4.2,
                min_y: -2.4,
                max_x: 4.2,
                max_y: 2.4,
                extra: BTreeMap::new(),
            }),
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );

    let mut pad_nets_1 = BTreeMap::new();
    pad_nets_1.insert("1".into(), "DETECTOR_SIG_OUT_LONG_NET".into());
    pad_nets_1.insert("2".into(), "VCC_3V3".into());
    pad_nets_1.insert("3".into(), "GND".into());
    pad_nets_1.insert("4".into(), "GND".into());

    let mut pad_nets_2 = BTreeMap::new();
    pad_nets_2.insert("1".into(), "DETECTOR_SIG_OUT_LONG_NET".into());
    pad_nets_2.insert("2".into(), "VCC_3V3".into());
    pad_nets_2.insert("3".into(), "GND".into());
    pad_nets_2.insert("4".into(), "GND".into());

    doc.parts = vec![
        DocPart {
            id: "p-u1".into(),
            refdes: "U1".into(),
            value: "SYN-AMP".into(),
            mpn: "SYN-MPN-01".into(),
            footprint_ref: "SYN_UR1_PKG".into(),
            x: 15.0,
            y: 20.0,
            rot: 0.0,
            side: BoardSide::Top,
            locked: false,
            model3d: None,
            datasheet: Some("https://example.org/syn-amp.pdf".into()),
            pad_nets: pad_nets_1,
            pin_types: BTreeMap::new(),
            extra: BTreeMap::new(),
        },
        DocPart {
            id: "p-u2".into(),
            refdes: "U2".into(),
            value: "SYN-AMP".into(),
            mpn: "SYN-MPN-01".into(),
            footprint_ref: "SYN_UR1_PKG".into(),
            x: 35.0,
            y: 20.0,
            rot: 180.0,
            side: BoardSide::Bottom,
            locked: false,
            model3d: None,
            datasheet: Some("https://example.org/syn-amp.pdf".into()),
            pad_nets: pad_nets_2,
            pin_types: BTreeMap::new(),
            extra: BTreeMap::new(),
        },
    ];

    // Straight and arc tracks across copper layers
    doc.tracks = vec![
        DocTrack {
            id: "t-1".into(),
            net: "DETECTOR_SIG_OUT_LONG_NET".into(),
            layer: "F.Cu".into(),
            width: 0.35,
            a: [12.0, 18.5],
            b: [25.0, 18.5],
            arc_mid: None,
            extra: BTreeMap::new(),
        },
        DocTrack {
            id: "t-2".into(),
            net: "VCC_3V3".into(),
            layer: "F.Cu".into(),
            width: 0.50,
            a: [18.0, 18.5],
            b: [25.0, 12.0],
            arc_mid: Some([22.5, 16.5]),
            extra: BTreeMap::new(),
        },
        DocTrack {
            id: "t-3".into(),
            net: "DETECTOR_SIG_OUT_LONG_NET".into(),
            layer: "B.Cu".into(),
            width: 0.35,
            a: [25.0, 18.5],
            b: [32.0, 21.5],
            arc_mid: None,
            extra: BTreeMap::new(),
        },
    ];

    doc.vias = vec![
        DocVia {
            id: "v-1".into(),
            net: "DETECTOR_SIG_OUT_LONG_NET".into(),
            x: 25.0,
            y: 18.5,
            drill: 0.30,
            dia: 0.70,
            from: "F.Cu".into(),
            to: "B.Cu".into(),
            extra: BTreeMap::new(),
        },
        DocVia {
            id: "v-2".into(),
            net: "GND".into(),
            x: 25.0,
            y: 26.0,
            drill: 0.40,
            dia: 0.80,
            from: "F.Cu".into(),
            to: "B.Cu".into(),
            extra: BTreeMap::new(),
        },
    ];

    // One plated mounting hole + two non-plated mounting holes
    doc.board.cutouts = vec![
        DocCutout::hole("h-npth-1", [4.0, 4.0], 3.2, false),
        DocCutout::hole("h-npth-2", [46.0, 36.0], 3.2, false),
        DocCutout::hole("h-pth-1", [4.0, 36.0], 2.5, true),
    ];

    // Filled GND plane on In1.Cu
    doc.zones.push(DocZone {
        id: "z-gnd".into(),
        net: "GND".into(),
        layer: "In1.Cu".into(),
        poly: vec![[3.0, 3.0], [47.0, 3.0], [47.0, 37.0], [3.0, 37.0]],
        clearance: 0.30,
        min_width: 0.25,
        thermal: Default::default(),
        priority: 0,
        fill: None,
        extra: BTreeMap::new(),
    });
    doc.fill_zones(&ZoneFillConfig::default())
        .expect("fill zones on synthetic UR1 board");

    doc
}

#[test]
fn gerber_x2_independent_reader_matches_doc_copper_area_within_0_5_pct() {
    for (label, doc) in [
        (
            "TIA 2-layer carrier",
            PcbDoc::from_tia_carrier(2, true).unwrap(),
        ),
        (
            "TIA 4-layer carrier",
            PcbDoc::from_tia_carrier(4, true).unwrap(),
        ),
        (
            "Synthetic 4-layer multi-shape + zone",
            synthetic_ur1_board(),
        ),
    ] {
        let gbr = export_doc_gerber_rs274x(&doc).expect("export Gerber X2");
        let cu_layers = doc.board.stackup.copper_layer_names();

        // Verify all required Gerber X2 layer files exist and carry valid X2 attributes
        for (file, expected_fn_prefix, expected_polarity) in [
            ("F_Cu.gtl", "Copper,L1,Top", "Positive"),
            ("B_Cu.gbl", "Copper,L", "Positive"),
            ("F_Mask.gts", "Soldermask,Top", "Negative"),
            ("B_Mask.gbs", "Soldermask,Bot", "Negative"),
            ("F_Paste.gtp", "Paste,Top", "Positive"),
            ("B_Paste.gbp", "Paste,Bot", "Positive"),
            ("F_SilkS.gto", "Legend,Top", "Positive"),
            ("B_SilkS.gbo", "Legend,Bot", "Positive"),
            ("Edge_Cuts.gm1", "Profile,NP", "Positive"),
        ] {
            let txt = gbr
                .gerber_layers
                .get(file)
                .unwrap_or_else(|| panic!("{label}: missing Gerber X2 layer {file}"));
            let parsed = parse_gerber_x2(txt)
                .unwrap_or_else(|e| panic!("{label}/{file}: parse_gerber_x2 failed: {e}"));
            assert!(parsed.has_eof, "{label}/{file}: missing M02*");
            assert!(parsed.unit_mm, "{label}/{file}: expected metric mm");
            let ff = parsed
                .file_attributes
                .get("FileFunction")
                .map(|v| v.join(","))
                .unwrap_or_default();
            assert!(
                ff.starts_with(expected_fn_prefix),
                "{label}/{file}: FileFunction='{ff}', expected prefix '{expected_fn_prefix}'"
            );
            let pol = parsed
                .file_attributes
                .get("FilePolarity")
                .and_then(|v| v.first())
                .map(String::as_str)
                .unwrap_or("");
            assert_eq!(
                pol, expected_polarity,
                "{label}/{file}: FilePolarity mismatch"
            );
            assert!(
                parsed.file_attributes.contains_key("GenerationSoftware"),
                "{label}/{file}: missing TF.GenerationSoftware"
            );
            assert!(
                parsed
                    .apertures
                    .values()
                    .all(|a| a.attributes.contains_key("AperFunction")),
                "{label}/{file}: every Gerber X2 aperture must carry TA.AperFunction"
            );
        }

        // Compare independently read copper area vs source PcbDoc for every copper layer (<= 0.5%)
        let mut total_gerber_mm2 = 0.0;
        let mut total_doc_mm2 = 0.0;
        for layer in &cu_layers {
            let file = match layer.as_str() {
                "F.Cu" => "F_Cu.gtl".to_string(),
                "B.Cu" => "B_Cu.gbl".to_string(),
                other => {
                    let n: usize = other
                        .strip_prefix("In")
                        .and_then(|s| s.strip_suffix(".Cu"))
                        .and_then(|s| s.parse().ok())
                        .unwrap();
                    format!("{}.g{}l", other.replace('.', "_"), n + 1)
                }
            };
            let parsed = parse_gerber_x2(&gbr.gerber_layers[&file]).unwrap();
            let area_gerber = compute_gerber_copper_area_mm2(&parsed);
            let area_doc = compute_doc_copper_area_mm2(&doc, layer);
            let diff_pct = relative_area_diff_pct(area_gerber, area_doc);
            assert!(
                diff_pct <= 0.5,
                "{label} layer {layer}: copper area mismatch {diff_pct:.4}% > 0.5% (gerber={area_gerber:.4} mm², doc={area_doc:.4} mm²)"
            );
            total_gerber_mm2 += area_gerber;
            total_doc_mm2 += area_doc;
        }
        assert!(
            total_doc_mm2 > 1.0,
            "{label}: expected positive total copper area"
        );
        let total_diff = relative_area_diff_pct(total_gerber_mm2, total_doc_mm2);
        assert!(
            total_diff <= 0.5,
            "{label}: total copper area mismatch {total_diff:.4}% > 0.5% (gerber={total_gerber_mm2:.4}, doc={total_doc_mm2:.4})"
        );
    }
}

#[test]
fn excellon_split_pth_npth_independent_reader_matches_doc_drills() {
    let doc = synthetic_ur1_board();
    let expected = count_doc_drills(&doc);
    // Expected: 2 vias + 2 PTH pads + 1 plated hole = 5 PTH; 2 NPTH pads + 2 unplated holes = 4 NPTH
    assert_eq!(expected.pth, 5);
    assert_eq!(expected.npth, 4);

    let split = export_doc_excellon_drill_split(&doc).expect("export split drills");
    assert_eq!(split.pth_hit_count, expected.pth);
    assert_eq!(split.npth_hit_count, expected.npth);

    let pth = parse_excellon_drill(&split.pth_drill).expect("parse PTH drill");
    let npth = parse_excellon_drill(&split.npth_drill).expect("parse NPTH drill");

    assert!(pth.has_m48 && pth.has_m30 && pth.unit_mm);
    assert!(npth.has_m48 && npth.has_m30 && npth.unit_mm);
    assert!(
        pth.file_function
            .as_deref()
            .unwrap_or("")
            .contains("Plated"),
        "PTH file_function={:?}",
        pth.file_function
    );
    assert!(
        npth.file_function
            .as_deref()
            .unwrap_or("")
            .contains("NonPlated"),
        "NPTH file_function={:?}",
        npth.file_function
    );

    assert_eq!(pth.hits.len(), expected.pth);
    assert_eq!(npth.hits.len(), expected.npth);
    assert!(
        pth.hits.iter().all(|h| h.plated == Some(true)),
        "PTH drill file must contain ONLY plated hits"
    );
    assert!(
        npth.hits.iter().all(|h| h.plated == Some(false)),
        "NPTH drill file must contain ONLY non-plated hits"
    );
}

#[test]
fn ipc356_bom_cpl_and_summary_roundtrip_and_determinism() {
    let doc = synthetic_ur1_board();

    // IPC-D-356A roundtrip
    let (ipc_txt_1, ipc_sum_1) = export_doc_ipc356(&doc).expect("export IPC-D-356");
    let (ipc_txt_2, ipc_sum_2) = export_doc_ipc356(&doc).expect("export IPC-D-356 again");
    assert_eq!(ipc_txt_1, ipc_txt_2, "IPC-D-356 must be deterministic");
    assert_eq!(ipc_sum_1, ipc_sum_2);

    let parsed = parse_ipc356(&ipc_txt_1).expect("parse IPC-D-356");
    assert!(parsed.units_metric && parsed.has_eof_999);
    assert_eq!(parsed.records.len(), ipc_sum_1.total_records);
    // Long net name (>14 chars) is preserved via NNAME alias table
    assert!(
        parsed
            .records
            .iter()
            .any(|r| r.net == "DETECTOR_SIG_OUT_LONG_NET"),
        "long net name must round-trip via NNAME alias"
    );
    // The access code is a copper layer number: bottom pads of a 4-layer board are A04.
    // Both SMD (327), PTH/via (317), and NPTH (367) records present
    assert!(parsed
        .records
        .iter()
        .any(|r| r.record_type == "327" && r.access == "A01"));
    assert!(parsed
        .records
        .iter()
        .any(|r| r.record_type == "327" && r.access == "A04"));
    assert!(parsed
        .records
        .iter()
        .any(|r| r.record_type == "317" && r.plated == Some(true)));
    assert!(parsed
        .records
        .iter()
        .any(|r| r.record_type == "367" && r.plated == Some(false)));

    // BOM (refdes, quantity, value, footprint, MPN) & CPL (x, y, rotation, side)
    let bom = export_doc_bom_csv(&doc).unwrap();
    assert!(bom.contains("U1 U2,2,SYN-AMP,SYN_UR1_PKG,SYN-MPN-01"));
    let cpl = export_doc_cpl_csv(&doc).unwrap();
    assert!(cpl.contains("U1,SYN-AMP,SYN_UR1_PKG,15.0000mm,20.0000mm,0.00,top"));
    assert!(cpl.contains("U2,SYN-AMP,SYN_UR1_PKG,35.0000mm,20.0000mm,180.00,bottom"));

    // Byte-for-byte determinism of Gerber X2 + split drills + summary
    let gbr1 = export_doc_gerber_rs274x(&doc).unwrap();
    let gbr2 = export_doc_gerber_rs274x(&doc).unwrap();
    assert_eq!(gbr1, gbr2);
    let drl1 = export_doc_excellon_drill_split(&doc).unwrap();
    let drl2 = export_doc_excellon_drill_split(&doc).unwrap();
    assert_eq!(drl1, drl2);

    // Readable summary contains waiver rationale when a DRC error is waived in-document
    let fx = deliberate_faulty_board_fixture().unwrap();
    let mut faulty = PcbDoc::from_legacy(&fx.board, &fx.placement, Some(&fx.routed)).unwrap();
    let pre_bad = preflight_fab_export(&faulty, &DrcConfig::default()).unwrap();
    assert!(pre_bad.has_drc_errors);

    let audit = faulty.run_audit(&DrcConfig::default()).unwrap();
    let first_err = audit
        .drc
        .violations
        .iter()
        .zip(audit.drc_meta.iter())
        .find(|(v, _)| v.severity == df_pcb::DrcSeverity::Error)
        .unwrap();
    let waiver_reason = "Controlled prototype clearance accepted for bench evaluation";
    faulty.drc_waivers.push(DocDrcWaiver {
        id: "w-1".into(),
        fingerprint: first_err.1.fingerprint.clone(),
        code: first_err.0.code.clone(),
        reason: waiver_reason.into(),
        note: String::new(),
        extra: BTreeMap::new(),
    });
    let pre_waived = preflight_fab_export(&faulty, &DrcConfig::default()).unwrap();
    assert_eq!(pre_waived.waived_drc_count, 1);
    assert_eq!(pre_waived.error_count, pre_bad.error_count - 1);

    let gbr_f = export_doc_gerber_rs274x(&faulty).unwrap();
    let drl_f = export_doc_excellon_drill_split(&faulty).unwrap();
    let (_, ipc_f) = export_doc_ipc356(&faulty).unwrap();
    let readback = verify_fab_readback(
        &faulty,
        &gbr_f.gerber_layers,
        &drl_f.pth_drill,
        &drl_f.npth_drill,
    )
    .expect("a DRC error does not stop the files from representing the board");
    let override_reason = "Remaining errors accepted solely for mechanical fit check";
    let md = render_fab_summary_md(
        &faulty,
        &pre_waived,
        &gbr_f,
        &drl_f,
        &ipc_f,
        &readback,
        Some(override_reason),
        None,
        &[],
    );
    assert!(md.contains(waiver_reason));
    assert!(md.contains(override_reason));
}

/// The area integrator against closed-form values, on hand-written Gerber text.
#[test]
fn gerber_area_reader_matches_closed_form_areas() {
    let pi = std::f64::consts::PI;
    let read = |body: &str| {
        let text = format!("%FSLAX46Y46*%\n%MOMM*%\n%LPD*%\n{body}M02*\n");
        compute_gerber_copper_area_mm2(&parse_gerber_x2(&text).unwrap())
    };
    for (label, body, expected) in [
        ("disc", "%ADD10C,2.0*%\nD10*\nX0Y0D03*\n", pi),
        (
            "two overlapping squares",
            "%ADD10R,2.0X2.0*%\nD10*\nX0Y0D03*\nX1000000Y0D03*\n",
            6.0,
        ),
        (
            "straight track",
            "%ADD10C,0.5*%\nD10*\nX0Y0D02*\nX3000000Y4000000D01*\n",
            5.0 * 0.5 + pi * 0.0625,
        ),
        (
            "region minus clear disc",
            "%ADD10C,2.0*%\nG36*\nX0Y0D02*\nX4000000Y0D01*\nX4000000Y4000000D01*\nX0Y4000000D01*\nX0Y0D01*\nG37*\n%LPC*%\nD10*\nX2000000Y2000000D03*\n",
            16.0 - pi,
        ),
        (
            "macro primitive rotated around the macro origin",
            "%AMM1*\n21,1,2.0,1.0,3.0,0,90*%\n%ADD10M1*%\n%ADD11R,1.0X2.0*%\nD10*\nX0Y0D03*\nD11*\nX0Y3000000D03*\n",
            2.0,
        ),
    ] {
        let got = read(body);
        assert!(
            relative_area_diff_pct(got, expected) < 0.05,
            "{label}: {got} vs {expected}"
        );
    }
}

/// Commands the readers do not model must fail loudly instead of being dropped.
#[test]
fn readers_reject_what_they_cannot_interpret() {
    let head = "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\n";
    for bad in [
        "X0Y0D02*\nG02X1000000Y0I500000J0D01*\n",
        "D11*\nX0Y0D03*\n",
        "%SRX2Y1I5.0J0*%\n",
        "%ADD12C,1.0X0.4*%\n",
        "X0Y0*\n",
    ] {
        assert!(
            parse_gerber_x2(&format!("{head}{bad}M02*\n")).is_err(),
            "accepted {bad:?}"
        );
    }
    assert!(parse_gerber_x2("M02*\n").is_err(), "missing header");
    let drill = |body: &str| format!("M48\nMETRIC,TZ\nT1C0.3000\n%\nT1\n{body}\nM30\n");
    assert!(parse_excellon_drill(&drill("X1.0Y2.0")).is_ok());
    for bad in ["X1000Y2000", "G00X1.0Y2.0", "R5X1.0"] {
        assert!(parse_excellon_drill(&drill(bad)).is_err(), "accepted {bad}");
    }
}

/// The read-back check passes on the written files and catches each kind of corruption.
#[test]
fn readback_check_detects_corrupted_files() {
    let doc = synthetic_ur1_board();
    let gbr = export_doc_gerber_rs274x(&doc).unwrap().gerber_layers;
    let drl = export_doc_excellon_drill_split(&doc).unwrap();
    let ok = verify_fab_readback(&doc, &gbr, &drl.pth_drill, &drl.npth_drill).unwrap();
    assert_eq!(ok.copper.len(), 4);
    assert_eq!((ok.pth_read, ok.npth_read), (5, 4));

    let fails = |g: &BTreeMap<String, String>, p: &str, n: &str, needle: &str| {
        let errors = verify_fab_readback(&doc, g, p, n).unwrap_err().join("; ");
        assert!(errors.contains(needle), "expected '{needle}' in: {errors}");
    };
    // A conductor aperture 0.1 mm too wide
    let mut wide = gbr.clone();
    let f_cu = wide.get_mut("F_Cu.gtl").unwrap();
    assert!(f_cu.contains("C,0.5000*%"));
    *f_cu = f_cu.replace("C,0.5000*%", "C,0.6000*%");
    fails(
        &wide,
        &drl.pth_drill,
        &drl.npth_drill,
        "F.Cu (F_Cu.gtl): copper area",
    );
    // Mirrored layer: identical area, wrong place
    let mut mirrored = gbr.clone();
    let b_cu = mirrored.get_mut("B_Cu.gbl").unwrap();
    *b_cu = b_cu
        .lines()
        .map(|l| match l.strip_prefix('X') {
            Some(rest) => format!("X-{rest}\n"),
            None => format!("{l}\n"),
        })
        .collect();
    fails(
        &mirrored,
        &drl.pth_drill,
        &drl.npth_drill,
        "centroid is shifted",
    );
    // A lost layer, a lost hole, a moved hole, and swapped plating
    let mut lost = gbr.clone();
    lost.remove("In1_Cu.g2l").unwrap();
    fails(
        &lost,
        &drl.pth_drill,
        &drl.npth_drill,
        "In1.Cu: expected exactly one",
    );
    let hole = "X25.0000Y18.5000\n";
    assert!(drl.pth_drill.contains(hole));
    fails(
        &gbr,
        &drl.pth_drill.replace(hole, ""),
        &drl.npth_drill,
        "4 hole(s) read back, 5",
    );
    let moved = drl.pth_drill.replace(hole, "X25.0100Y18.5000\n");
    fails(&gbr, &moved, &drl.npth_drill, "1 document hole(s) without");
    fails(
        &gbr,
        &drl.npth_drill,
        &drl.pth_drill,
        "without a matching hit",
    );
}

/// A long, tight arc must be written as an arc-like track, not as 12 coarse chords.
#[test]
fn arc_track_copper_area_matches_the_true_arc() {
    let mut doc = PcbDoc::new_empty("Arc", 50.0, 50.0, 2).unwrap();
    doc.nets.push(DocNet {
        id: "n1".into(),
        name: "N1".into(),
        class: String::new(),
        extra: BTreeMap::new(),
    });
    // 270 degrees, radius 15 mm, centre (25, 25), 0.4 mm wide
    let on = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        [25.0 + 15.0 * c, 25.0 + 15.0 * s]
    };
    doc.tracks.push(DocTrack {
        id: "t1".into(),
        net: "N1".into(),
        layer: "F.Cu".into(),
        width: 0.4,
        a: on(0.0),
        b: on(270.0),
        arc_mid: Some(on(135.0)),
        extra: BTreeMap::new(),
    });
    let pi = std::f64::consts::PI;
    let exact = 1.5 * pi * 15.0 * 0.4 + pi * 0.04;
    let gbr = export_doc_gerber_rs274x(&doc).unwrap();
    let got =
        compute_gerber_copper_area_mm2(&parse_gerber_x2(&gbr.gerber_layers["F_Cu.gtl"]).unwrap());
    assert!(relative_area_diff_pct(got, exact) < 0.1, "{got} vs {exact}");
    let reference = compute_doc_copper_area_mm2(&doc, "F.Cu");
    assert!(
        relative_area_diff_pct(reference, exact) < 0.1,
        "{reference} vs {exact}"
    );
}

/// Net names that the fixed columns cannot hold must stay distinct in the test netlist.
#[test]
fn ipc356_keeps_similar_net_names_apart_and_reports_field_overflow() {
    let mut doc = synthetic_ur1_board();
    let rename = |doc: &mut PcbDoc, from: &str, to: &str| {
        for n in doc.nets.iter_mut().filter(|n| n.name == from) {
            n.name = to.into();
        }
        for p in &mut doc.parts {
            for v in p.pad_nets.values_mut().filter(|v| *v == from) {
                *v = to.into();
            }
        }
        for t in doc.tracks.iter_mut().filter(|t| t.net == from) {
            t.net = to.into();
        }
        for v in doc.vias.iter_mut().filter(|v| v.net == from) {
            v.net = to.into();
        }
    };
    rename(&mut doc, "VCC_3V3", "V\u{f6}");
    rename(&mut doc, "DETECTOR_SIG_OUT_LONG_NET", "V\u{fc}");
    doc.board.cutouts[0].center = Some([25.0, 33.0]);
    doc.board.cutouts[0].dia = Some(12.0);
    let (txt, summary) = export_doc_ipc356(&doc).unwrap();
    assert!(txt.is_ascii());
    let parsed = parse_ipc356(&txt).unwrap();
    let net_of = |pin: &str| {
        let r = parsed
            .records
            .iter()
            .find(|r| r.refdes == "U1" && r.pin == pin);
        r.unwrap().net.clone()
    };
    assert_eq!(net_of("1"), "V_u00FC");
    assert_eq!(net_of("2"), "V_u00F6");
    assert!(
        summary
            .notes
            .iter()
            .any(|n| n.contains("12.000 mm written as 9.999 mm")),
        "{:?}",
        summary.notes
    );
    // Openings on the component side only: the far side is covered
    let mask_of = |pin: &str| {
        let r = parsed
            .records
            .iter()
            .find(|r| r.refdes == "U1" && r.pin == pin);
        r.unwrap().mask.clone()
    };
    assert_eq!((mask_of("1").as_str(), mask_of("4").as_str()), ("S2", "S0"));
}

/// A board name must not be able to inject Gerber or Excellon commands.
#[test]
fn board_name_cannot_inject_commands() {
    let mut doc = synthetic_ur1_board();
    doc.name = "Rev*D10*%LPC*%\nM30\nX".into();
    let gbr = export_doc_gerber_rs274x(&doc).unwrap();
    let drl = export_doc_excellon_drill_split(&doc).unwrap();
    verify_fab_readback(&doc, &gbr.gerber_layers, &drl.pth_drill, &drl.npth_drill).unwrap();
}
