//! PE.10 round-trip, unsupported-element reporting, fabrication export (Gerber RS-274X,
//! Excellon, CPL, BOM), pre-export DRC warning, EasyEDA share-guard, and optional `kicad-cli`
//! verification tests.

use df_pcb::{
    deliberate_faulty_board_fixture, detect_easyeda_parts, export_doc_bom_csv, export_doc_cpl_csv,
    export_doc_gerber_rs274x, export_doc_kicad_mod, export_doc_kicad_pcb, export_doc_kicad_sch,
    export_doc_kicad_sym, export_kicad_sym, import_kicad_mod, import_kicad_pcb, import_kicad_sch,
    import_kicad_sym, preflight_fab_export, rect_outline_segments, strip_easyeda_content_for_share,
    BoardSide, DocCourtyard, DocCutout, DocDim, DocFootprint, DocFootprintGraphic, DocNet, DocPad,
    DocPart, DocText, DocThermal, DocTrack, DocVia, DocZone, DrcConfig, KicadVersion, PadKind,
    PadShape, PcbDoc,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn assert_balanced_sexpr(text: &str) {
    let mut depth = 0i32;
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
                assert!(depth >= 0, "unbalanced ')' in S-expr");
            }
            _ => {}
        }
    }
    assert!(!in_str, "unterminated string in S-expr");
    assert_eq!(depth, 0, "unclosed '(' in S-expr");
}

fn synthetic_rich_doc() -> PcbDoc {
    let mut doc = PcbDoc::new_empty("Synthetic Roundtrip Board", 50.0, 35.0, 4).unwrap();
    // Rounded-corner outline (lines + arcs) and cutouts (hole + slot)
    doc.board.outline = rect_outline_segments([0.0, 0.0], 50.0, 35.0, 2.0);
    doc.board
        .cutouts
        .push(DocCutout::hole("cut-m3", [4.0, 4.0], 3.2, false));
    doc.board
        .cutouts
        .push(DocCutout::slot("cut-slot", [42.0, 28.0], 4.0, 1.5));

    doc.nets.push(DocNet {
        id: "net-2".into(),
        name: "SIG".into(),
        class: "default".into(),
        extra: BTreeMap::new(),
    });
    doc.nets.push(DocNet {
        id: "net-3".into(),
        name: "VCC".into(),
        class: "default".into(),
        extra: BTreeMap::new(),
    });

    // Footprint with mixed SMD shapes, rotated pad, THT pad, graphics, courtyard
    let fp_mix = DocFootprint {
        name: "SYN_MIX_4P".into(),
        description: "Synthetic mixed-pad test package".into(),
        tags: vec!["synthetic".into(), "test".into()],
        pads: vec![
            DocPad {
                num: "1".into(),
                kind: PadKind::Smd,
                shape: PadShape::RoundRect,
                x: -1.5,
                y: 0.75,
                rot: 0.0,
                w: 0.8,
                h: 1.1,
                drill: None,
                roundrect_ratio: Some(0.25),
                layers: vec!["F.Cu".into(), "F.Paste".into(), "F.Mask".into()],
                extra: BTreeMap::new(),
            },
            DocPad {
                num: "2".into(),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x: 1.5,
                y: 0.75,
                rot: 45.0,
                w: 0.9,
                h: 0.6,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".into(), "F.Paste".into(), "F.Mask".into()],
                extra: BTreeMap::new(),
            },
            DocPad {
                num: "3".into(),
                kind: PadKind::ThruHole,
                shape: PadShape::Oval,
                x: -1.5,
                y: -1.0,
                rot: 0.0,
                w: 1.6,
                h: 1.2,
                drill: Some(0.8),
                roundrect_ratio: None,
                layers: vec!["*.Cu".into(), "*.Mask".into()],
                extra: BTreeMap::new(),
            },
            DocPad {
                num: "".into(),
                kind: PadKind::NpThruHole,
                shape: PadShape::Circle,
                x: 1.5,
                y: -1.0,
                rot: 0.0,
                w: 1.0,
                h: 1.0,
                drill: Some(1.0),
                roundrect_ratio: None,
                layers: vec!["*.Cu".into(), "*.Mask".into()],
                extra: BTreeMap::new(),
            },
            // Axis-aligned rectangle: the only pad that must use a plain `R` aperture.
            DocPad {
                num: "4".into(),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x: 0.0,
                y: 0.75,
                rot: 0.0,
                w: 0.5,
                h: 0.9,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".into(), "F.Paste".into(), "F.Mask".into()],
                extra: BTreeMap::new(),
            },
        ],
        courtyard: Some(DocCourtyard {
            min_x: -2.6,
            min_y: -2.0,
            max_x: 2.6,
            max_y: 2.0,
            extra: BTreeMap::new(),
        }),
        graphics: vec![
            DocFootprintGraphic {
                kind: "line".into(),
                layer: "F.SilkS".into(),
                a: Some([-2.2, 1.6]),
                b: Some([2.2, 1.6]),
                center: None,
                radius: None,
                poly: Vec::new(),
                width: 0.15,
                extra: BTreeMap::new(),
            },
            DocFootprintGraphic {
                kind: "circle".into(),
                layer: "F.SilkS".into(),
                a: None,
                b: None,
                center: Some([-2.1, 1.3]),
                radius: Some(0.2),
                poly: Vec::new(),
                width: 0.12,
                extra: BTreeMap::new(),
            },
        ],
        extra: BTreeMap::new(),
    };
    doc.footprints.insert(fp_mix.name.clone(), fp_mix);

    let mut p1_nets = BTreeMap::new();
    p1_nets.insert("1".into(), "SIG".into());
    p1_nets.insert("2".into(), "VCC".into());
    p1_nets.insert("3".into(), "GND".into());

    doc.parts.push(DocPart {
        id: "part-1".into(),
        refdes: "U1".into(),
        value: "SYN-IC".into(),
        mpn: "SYN-MPN-100".into(),
        footprint_ref: "SYN_MIX_4P".into(),
        x: 15.0,
        y: 18.0,
        rot: 90.0,
        side: BoardSide::Top,
        locked: true,
        model3d: Some("models/syn_mix.step".into()),
        datasheet: Some("https://example.org/syn-ic.pdf".into()),
        pad_nets: p1_nets.clone(),
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });
    doc.parts.push(DocPart {
        id: "part-2".into(),
        refdes: "U2".into(),
        value: "SYN-IC".into(),
        mpn: "SYN-MPN-100".into(),
        footprint_ref: "SYN_MIX_4P".into(),
        x: 32.0,
        y: 18.0,
        rot: 0.0,
        side: BoardSide::Bottom,
        locked: false,
        model3d: None,
        datasheet: Some("https://example.org/syn-ic.pdf".into()),
        pad_nets: p1_nets,
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });

    // Straight track + arc track + inner layer track
    doc.tracks.push(DocTrack {
        id: "trk-1".into(),
        net: "SIG".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [15.0, 18.0],
        b: [24.0, 18.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "trk-2".into(),
        net: "SIG".into(),
        layer: "B.Cu".into(),
        width: 0.30,
        a: [24.0, 18.0],
        b: [32.0, 18.0],
        arc_mid: Some([28.0, 20.5]),
        extra: BTreeMap::new(),
    });
    doc.tracks.push(DocTrack {
        id: "trk-3".into(),
        net: "VCC".into(),
        layer: "In2.Cu".into(),
        width: 0.40,
        a: [10.0, 10.0],
        b: [30.0, 10.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });

    doc.vias.push(DocVia {
        id: "via-1".into(),
        net: "SIG".into(),
        x: 24.0,
        y: 18.0,
        drill: 0.30,
        dia: 0.60,
        from: "F.Cu".into(),
        to: "B.Cu".into(),
        extra: BTreeMap::new(),
    });

    doc.zones.push(DocZone {
        id: "zone-1".into(),
        net: "GND".into(),
        layer: "In1.Cu".into(),
        poly: vec![[3.0, 3.0], [47.0, 3.0], [47.0, 32.0], [3.0, 32.0]],
        clearance: 0.25,
        min_width: 0.20,
        thermal: DocThermal {
            gap: 0.25,
            spoke: 0.30,
            extra: BTreeMap::new(),
        },
        priority: 1,
        fill: Some(vec![vec![
            [4.0, 4.0],
            [46.0, 4.0],
            [46.0, 31.0],
            [4.0, 31.0],
        ]]),
        extra: BTreeMap::new(),
    });

    doc.texts.push(DocText {
        id: "txt-1".into(),
        text: "REV A".into(),
        layer: "F.SilkS".into(),
        x: 25.0,
        y: 32.0,
        size: 1.2,
        thickness: 0.18,
        rot: 0.0,
        extra: BTreeMap::new(),
    });
    doc.dims.push(DocDim {
        id: "dim-1".into(),
        layer: "F.Fab".into(),
        a: [0.0, 0.0],
        b: [50.0, 0.0],
        offset: 3.0,
        text: Some("50.00 mm".into()),
        extra: BTreeMap::new(),
    });

    doc.validate().unwrap();
    doc
}

#[test]
fn kicad_pcb_v8_and_v7_roundtrip_preserves_geometry_and_metadata() {
    let orig = synthetic_rich_doc();
    for ver in [KicadVersion::V8, KicadVersion::V7] {
        let exported = export_doc_kicad_pcb(&orig, ver).expect("export kicad_pcb");
        assert_balanced_sexpr(&exported);
        assert!(exported.contains(&format!("(version {})", ver.pcb_version_tag())));
        match ver {
            KicadVersion::V8 => assert!(exported.contains("(property \"Reference\" \"U1\"")),
            KicadVersion::V7 => assert!(exported.contains("(fp_text reference \"U1\"")),
        }

        let imported = import_kicad_pcb(&exported).expect("import kicad_pcb");
        assert!(
            imported.unsupported.is_empty(),
            "own export ({ver:?}) should have 0 unsupported items: {:?}",
            imported.unsupported
        );
        let back = imported.value;
        assert_eq!(back.name, orig.name);
        assert_eq!(back.board.stackup.copper_layer_names().len(), 4);
        assert_eq!(back.parts.len(), 2);
        assert_eq!(back.tracks.len(), 3);
        assert_eq!(back.vias.len(), 1);
        assert_eq!(back.zones.len(), 1);
        assert_eq!(back.texts.len(), 1);
        assert_eq!(back.dims.len(), 1);
        assert!(back.board.cutouts.len() >= 2);

        let u1 = back.parts.iter().find(|p| p.refdes == "U1").unwrap();
        let u2 = back.parts.iter().find(|p| p.refdes == "U2").unwrap();
        assert_eq!(u1.side, BoardSide::Top);
        assert!(u1.locked);
        assert!((u1.rot - 90.0).abs() < 1e-4);
        assert_eq!(u1.mpn, "SYN-MPN-100");
        assert_eq!(
            u1.datasheet.as_deref(),
            Some("https://example.org/syn-ic.pdf")
        );
        assert_eq!(u1.model3d.as_deref(), Some("models/syn_mix.step"));
        assert_eq!(u1.pad_nets.get("1").map(String::as_str), Some("SIG"));
        assert_eq!(u2.side, BoardSide::Bottom);
        assert!((u2.x - 32.0).abs() < 1e-3 && (u2.y - 18.0).abs() < 1e-3);

        // Arc track preserved
        let arc_trk = back
            .tracks
            .iter()
            .find(|t| t.arc_mid.is_some())
            .expect("arc track");
        assert_eq!(arc_trk.layer, "B.Cu");
        let mid = arc_trk.arc_mid.unwrap();
        assert!((mid[0] - 28.0).abs() < 1e-3 && (mid[1] - 20.5).abs() < 1e-3);

        // Zone + fill preserved
        let z = &back.zones[0];
        assert_eq!(z.net, "GND");
        assert_eq!(z.layer, "In1.Cu");
        assert_eq!(z.priority, 1);
        assert_eq!(z.fill.as_ref().map(Vec::len), Some(1));

        // Second export round-trip stays clean
        let re_exported = export_doc_kicad_pcb(&back, ver).expect("second export");
        assert_balanced_sexpr(&re_exported);
    }
}

#[test]
fn kicad_pcb_legacy_v5_module_and_unsupported_items_are_listed_never_dropped() {
    let legacy_src = r#"(kicad_pcb (version 20171130) (host pcbnew 5.1.12)
  (general (thickness 1.6))
  (layers (0 F.Cu signal) (31 B.Cu signal) (44 Edge.Cuts user))
  (net 0 "")
  (net 1 "IN")
  (gr_line (start 0 0) (end 30 0) (layer Edge.Cuts) (width 0.1))
  (gr_line (start 30 0) (end 30 20) (layer Edge.Cuts) (width 0.1))
  (gr_line (start 30 20) (end 0 20) (layer Edge.Cuts) (width 0.1))
  (gr_line (start 0 20) (end 0 0) (layer Edge.Cuts) (width 0.1))
  (gr_line (start 2 2) (end 5 2) (layer User.Drawings) (width 0.15))
  (module R_0603 (layer F.Cu) (at 15 10)
    (fp_text reference R1 (at 0 -1.5) (layer F.SilkS))
    (fp_text value 10k (at 0 1.5) (layer F.Fab))
    (pad 1 smd rect (at -0.8 0) (size 0.8 0.9) (layers F.Cu F.Paste F.Mask) (net 1 IN))
    (pad 2 smd rect (at 0.8 0) (size 0.8 0.9) (layers F.Cu F.Paste F.Mask) (net 0 ""))
    (custom_vendor_blob (foo 1))
  )
  (teardrops (allow_two_segments yes))
  (group "g1" (id "abc"))
)"#;

    let res = import_kicad_pcb(legacy_src).expect("import KiCad 5 pcb");
    assert_eq!(res.format_version.as_deref(), Some("20171130"));
    assert_eq!(res.value.parts.len(), 1);
    assert_eq!(res.value.parts[0].refdes, "R1");
    assert_eq!(res.value.parts[0].value, "10k");

    let tags: Vec<&str> = res.unsupported.iter().map(|u| u.tag.as_str()).collect();
    assert!(tags.contains(&"teardrops"), "missing teardrops: {tags:?}");
    assert!(tags.contains(&"group"), "missing group: {tags:?}");
    assert!(
        tags.contains(&"custom_vendor_blob"),
        "missing custom_vendor_blob: {tags:?}"
    );
    assert!(
        tags.contains(&"gr_line:User.Drawings"),
        "missing non-standard layer gr_line: {tags:?}"
    );
}

#[test]
fn kicad_mod_v8_v7_and_v5_roundtrip_and_unsupported_listing() {
    let doc = synthetic_rich_doc();
    let fp = doc.footprints.get("SYN_MIX_4P").unwrap();

    for ver in [KicadVersion::V8, KicadVersion::V7] {
        let text = export_doc_kicad_mod(fp, ver).expect("export kicad_mod");
        assert_balanced_sexpr(&text);
        let imp = import_kicad_mod(&text).expect("import kicad_mod");
        assert!(imp.unsupported.is_empty(), "{:?}", imp.unsupported);
        assert_eq!(imp.value.name, fp.name);
        assert_eq!(imp.value.pads.len(), fp.pads.len());
        assert_eq!(imp.value.graphics.len(), fp.graphics.len());
        assert!(imp.value.courtyard.is_some());
        let p2 = imp.value.pads.iter().find(|p| p.num == "2").unwrap();
        assert!((p2.rot - 45.0).abs() < 1e-4);
    }

    let legacy_mod = r#"(module Legacy_Pkg (layer F.Cu)
  (pad 1 smd rect (at -1 0) (size 0.8 0.8) (layers F.Cu F.Mask F.Paste))
  (pad 2 smd rect (at 1 0) (size 0.8 0.8) (layers F.Cu F.Mask F.Paste))
  (fp_rect (start -2 -1) (end 2 1) (layer F.CrtYd) (width 0.05))
  (embedded_fonts yes)
  (zone (net 0))
)"#;
    let imp = import_kicad_mod(legacy_mod).expect("import legacy module");
    assert_eq!(imp.value.name, "Legacy_Pkg");
    assert_eq!(imp.value.pads.len(), 2);
    let tags: Vec<&str> = imp.unsupported.iter().map(|u| u.tag.as_str()).collect();
    assert!(
        tags.contains(&"embedded_fonts") && tags.contains(&"zone"),
        "{tags:?}"
    );
}

#[test]
fn kicad_sym_v8_and_v7_roundtrip_and_unsupported_listing() {
    let sym_src = r#"(kicad_symbol_lib (version 20231120) (generator "synthetic_test")
  (symbol "SYN_OPAMP" (in_bom yes) (on_board yes)
    (property "Reference" "U" (at 0 0 0))
    (property "Value" "SYN_OPAMP" (at 0 -2 0))
    (property "Footprint" "Package_SO:SOIC-8" (at 0 -4 0))
    (symbol "SYN_OPAMP_0_1"
      (rectangle (start -2.54 -2.54) (end 2.54 2.54) (stroke (width 0.254) (type default)) (fill (type background)))
      (bezier (pts (xy 0 0) (xy 1 1) (xy 2 0) (xy 3 1)))
    )
    (symbol "SYN_OPAMP_1_1"
      (pin input line (at -5.08 1.27 0) (length 2.54) (name "IN+" (effects)) (number "1" (effects)))
      (pin input line (at -5.08 -1.27 0) (length 2.54) (name "IN-" (effects)) (number "2" (effects)))
      (pin output line (at 5.08 0 180) (length 2.54) (hide yes) (name "OUT" (effects)) (number "3" (effects)))
    )
  )
  (symbol "SYN_OPAMP_FAST" (extends "SYN_OPAMP")
    (property "Value" "SYN_OPAMP_FAST" (at 0 -2 0))
  )
  (unknown_lib_section (flag 1))
)"#;

    let imp = import_kicad_sym(sym_src).expect("import kicad_sym");
    assert_eq!(imp.format_version.as_deref(), Some("20231120"));
    assert_eq!(imp.value.symbols.len(), 2);
    assert_eq!(imp.value.symbols[0].pins.len(), 3);
    assert!(imp.value.symbols[0].pins[2].hidden);
    assert_eq!(imp.value.symbols[1].extends.as_deref(), Some("SYN_OPAMP"));
    let tags: Vec<&str> = imp.unsupported.iter().map(|u| u.tag.as_str()).collect();
    assert!(
        tags.contains(&"bezier") && tags.contains(&"unknown_lib_section"),
        "{tags:?}"
    );

    for ver in [KicadVersion::V8, KicadVersion::V7] {
        let out = export_kicad_sym(&imp.value, ver);
        assert_balanced_sexpr(&out);
        let back = import_kicad_sym(&out).expect("re-import kicad_sym");
        assert!(back.unsupported.is_empty());
        assert_eq!(back.value.symbols.len(), 2);
        assert_eq!(back.value.symbols[0].pins.len(), 3);
        assert!(back.value.symbols[0].pins[2].hidden);
        assert_eq!(back.value.symbols[1].extends.as_deref(), Some("SYN_OPAMP"));
    }

    // Export directly from PcbDoc
    let doc = synthetic_rich_doc();
    let doc_sym = export_doc_kicad_sym(&doc, KicadVersion::V8).unwrap();
    assert_balanced_sexpr(&doc_sym);
    let doc_sym_imp = import_kicad_sym(&doc_sym).unwrap();
    assert!(!doc_sym_imp.value.symbols.is_empty());
}

#[test]
fn kicad_sch_v8_and_v7_roundtrip_and_unsupported_listing() {
    let sch_src = r#"(kicad_sch (version 20231120) (generator "synthetic_test")
  (uuid "00000000-0000-0000-0000-000000000001")
  (paper "A4")
  (lib_symbols
    (symbol "Device:R" (in_bom yes) (on_board yes)
      (property "Reference" "R" (at 0 0 0))
      (property "Value" "R" (at 0 0 0))
      (symbol "R_1_1"
        (pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects)) (number "1" (effects)))
        (pin passive line (at 0 -3.81 90) (length 1.27) (name "~" (effects)) (number "2" (effects)))
      )
    )
  )
  (symbol (lib_id "Device:R") (at 50 50 0) (unit 1) (in_bom yes) (on_board yes)
    (property "Reference" "R1" (at 52 50 0))
    (property "Value" "1k" (at 52 52 0))
    (property "Footprint" "R_0603" (at 50 50 0))
    (pin "1" (uuid "p1"))
    (pin "2" (uuid "p2"))
  )
  (wire (pts (xy 50 46.19) (xy 60 46.19)))
  (label "VIN" (at 60 46.19 0))
  (wire (pts (xy 50 53.81) (xy 60 53.81)))
  (global_label "GND" (at 60 53.81 0))
  (junction (at 50 46.19) (diameter 0))
  (bus (pts (xy 10 10) (xy 20 10)))
  (sheet (at 80 80) (size 20 20))
)"#;

    let imp = import_kicad_sch(sch_src).expect("import kicad_sch");
    assert_eq!(imp.value.symbols.len(), 1);
    assert_eq!(imp.value.wires.len(), 2);
    assert_eq!(imp.value.labels.len(), 2);
    let r1 = &imp.value.symbols[0];
    assert_eq!(r1.refdes, "R1");
    assert_eq!(r1.pins.len(), 2);
    assert_eq!(r1.pins[0].net, "VIN");
    assert_eq!(r1.pins[1].net, "GND");
    let tags: Vec<&str> = imp.unsupported.iter().map(|u| u.tag.as_str()).collect();
    assert!(tags.contains(&"bus") && tags.contains(&"sheet"), "{tags:?}");

    // Round-trip from PcbDoc with embedded schematic (V8 and V7)
    let mut doc = PcbDoc::new_empty("Sch Roundtrip", 40.0, 30.0, 2).unwrap();
    doc.schematic = imp.value;
    for ver in [KicadVersion::V8, KicadVersion::V7] {
        let out = export_doc_kicad_sch(&doc, ver).expect("export kicad_sch");
        assert_balanced_sexpr(&out);
        let back = import_kicad_sch(&out).expect("re-import kicad_sch");
        assert!(back.unsupported.is_empty(), "{:?}", back.unsupported);
        assert_eq!(back.value.symbols.len(), 1);
        assert_eq!(back.value.wires.len(), 2);
        assert_eq!(back.value.labels.len(), 2);
        assert_eq!(back.value.symbols[0].refdes, "R1");
        assert_eq!(back.value.symbols[0].pins[0].net, "VIN");
        assert_eq!(back.value.symbols[0].pins[1].net, "GND");
    }

    // Also round-trip schematic synthesized directly from placed board parts
    let rich = synthetic_rich_doc();
    let rich_sch = export_doc_kicad_sch(&rich, KicadVersion::V8).expect("export parts kicad_sch");
    assert_balanced_sexpr(&rich_sch);
    let rich_back = import_kicad_sch(&rich_sch).expect("re-import parts kicad_sch");
    assert!(
        rich_back.unsupported.is_empty(),
        "{:?}",
        rich_back.unsupported
    );
    assert_eq!(rich_back.value.symbols.len(), 2);
    let u1_sym = rich_back
        .value
        .symbols
        .iter()
        .find(|s| s.refdes == "U1")
        .expect("U1 symbol");
    assert_eq!(
        u1_sym
            .pins
            .iter()
            .find(|p| p.num == "1")
            .map(|p| p.net.as_str()),
        Some("SIG")
    );
    assert_eq!(
        u1_sym
            .pins
            .iter()
            .find(|p| p.num == "2")
            .map(|p| p.net.as_str()),
        Some("VCC")
    );
    assert_eq!(
        u1_sym
            .pins
            .iter()
            .find(|p| p.num == "3")
            .map(|p| p.net.as_str()),
        Some("GND")
    );
}

#[test]
fn doc_gerber_excellon_cpl_bom_and_drc_preflight_warning_work() {
    let rich = synthetic_rich_doc();
    let gbr = export_doc_gerber_rs274x(&rich).expect("4L doc gerber");
    for layer in [
        "F_Cu.gtl",
        "In1_Cu.g2l",
        "In2_Cu.g3l",
        "B_Cu.gbl",
        "F_Mask.gts",
        "B_Mask.gbs",
        "F_Paste.gtp",
        "B_Paste.gbp",
        "F_SilkS.gto",
        "B_SilkS.gbo",
        "Edge_Cuts.gm1",
    ] {
        let txt = gbr
            .gerber_layers
            .get(layer)
            .unwrap_or_else(|| panic!("missing {layer}"));
        assert!(
            txt.contains("%FSLAX46Y46*%")
                && txt.contains("%MOMM*%")
                && txt.trim_end().ends_with("M02*"),
            "{layer}"
        );
    }
    // Rotated pad uses region fill G36*..G37*, oval uses %ADD..O, rect uses %ADD..R
    let fcu = &gbr.gerber_layers["F_Cu.gtl"];
    assert!(
        fcu.contains("G36*") && fcu.contains("G37*"),
        "rotated pad region fill expected"
    );
    assert!(fcu.contains("R,"), "rect aperture expected");
    assert!(fcu.contains("O,"), "oval aperture expected");
    // Filled zone on In1.Cu uses G36*..G37*
    assert!(gbr.gerber_layers["In1_Cu.g2l"].contains("G36*"));
    // Excellon includes via (1) + 2 parts * 2 drilled pads (4) + 1 hole cutout = 6 hits
    assert_eq!(gbr.drill_hit_count, 6);
    assert!(
        gbr.excellon_drill.starts_with("M48\n") && gbr.excellon_drill.trim_end().ends_with("M30")
    );

    // CPL CSV
    let cpl = export_doc_cpl_csv(&rich).expect("cpl");
    let cpl_lines: Vec<&str> = cpl.lines().collect();
    assert_eq!(
        cpl_lines[0],
        "Designator,Val,Package,Mid X,Mid Y,Rotation,Layer"
    );
    assert_eq!(cpl_lines.len(), 3);
    assert!(cpl_lines[1].starts_with("U1,SYN-IC,SYN_MIX_4P,15.0000mm,18.0000mm,90.00,top"));
    assert!(cpl_lines[2].starts_with("U2,SYN-IC,SYN_MIX_4P,32.0000mm,18.0000mm,0.00,bottom"));

    // BOM CSV groups U1 and U2 (identical value, footprint, MPN, datasheet)
    let bom = export_doc_bom_csv(&rich).expect("bom");
    let bom_lines: Vec<&str> = bom.lines().collect();
    assert_eq!(
        bom_lines[0],
        "Designators,Quantity,Value,Footprint,MPN,Datasheet"
    );
    assert_eq!(bom_lines.len(), 2);
    assert_eq!(
        bom_lines[1],
        "U1 U2,2,SYN-IC,SYN_MIX_4P,SYN-MPN-100,https://example.org/syn-ic.pdf"
    );

    // Pre-export DRC warning: clean carrier passes, faulty board raises explicit error warning
    let carrier = PcbDoc::from_tia_carrier(2, true).unwrap();
    let pre_ok = preflight_fab_export(&carrier, &DrcConfig::default()).unwrap();
    assert!(!pre_ok.has_drc_errors);
    assert!(pre_ok.drc_warning_tr.is_none());

    let fx = deliberate_faulty_board_fixture().unwrap();
    let faulty_doc = PcbDoc::from_legacy(&fx.board, &fx.placement, Some(&fx.routed)).unwrap();
    let pre_bad = preflight_fab_export(&faulty_doc, &DrcConfig::default()).unwrap();
    assert!(pre_bad.has_drc_errors);
    assert!(pre_bad.error_count > 0);
    assert!(pre_bad.drc_warning_tr.as_deref().unwrap().contains("DRC"));
    assert!(pre_bad.drc_warning_en.as_deref().unwrap().contains("DRC"));
}

#[test]
fn easyeda_parts_are_detected_and_stripped_from_shared_exports() {
    let mut doc = synthetic_rich_doc();
    doc.parts[1].extra.insert(
        "provider".into(),
        serde_json::Value::String("easyeda".into()),
    );
    doc.parts[1].model3d = Some("library/user_parts/easyeda/sentetik_parca/model.obj".into());

    let flagged = detect_easyeda_parts(&doc);
    assert_eq!(flagged, vec!["U2".to_string()]);

    let (clean, excluded) = strip_easyeda_content_for_share(&doc);
    assert_eq!(excluded, vec!["U2".to_string()]);
    assert_eq!(clean.parts.len(), 1);
    assert_eq!(clean.parts[0].refdes, "U1");

    let kicad = export_doc_kicad_pcb(&clean, KicadVersion::V8).unwrap();
    assert!(!kicad.contains("\"U2\""));
    assert!(!kicad.to_ascii_lowercase().contains("easyeda"));
}

#[test]
fn kicad_non_rectangular_courtyard_is_preserved_with_warning_and_malformed_circles_are_listed() {
    let mod_src = r#"(footprint "NON_RECT_CRTYD" (version 20240108) (layer "F.Cu")
  (pad "1" smd rect (at -1 0) (size 0.8 0.8) (layers "F.Cu" "F.Mask" "F.Paste"))
  (pad "2" smd rect (at 1 0) (size 0.8 0.8) (layers "F.Cu" "F.Mask" "F.Paste"))
  (fp_poly (pts (xy -2.5 -1.5) (xy 2.5 -1.5) (xy 2.5 0.5) (xy 0.5 0.5) (xy 0.5 1.8) (xy -2.5 1.8)) (stroke (width 0.05) (type solid)) (layer "F.CrtYd"))
  (fp_circle (center 0 0) (end 1.2 0) (stroke (width 0.05) (type solid)) (layer "F.CrtYd"))
  (fp_arc (start -2 0) (mid 0 -2) (end 2 0) (stroke (width 0.05) (type solid)) (layer "F.CrtYd"))
  (fp_circle (center 0 0) (end 0 0) (stroke (width 0.12) (type solid)) (layer "F.SilkS"))
)"#;

    let imp = import_kicad_mod(mod_src).expect("import non-rect courtyard footprint");
    // Bounding box courtyard is populated AND exact non-rectangular courtyard shapes are kept in graphics
    let cy = imp.value.courtyard.as_ref().expect("courtyard bbox");
    assert!(cy.min_x <= -2.49 && cy.max_x >= 2.49);
    assert!(cy.min_y <= -1.79 && cy.max_y >= 1.99);
    let crtyd_graphics: Vec<&str> = imp
        .value
        .graphics
        .iter()
        .filter(|g| g.layer == "F.CrtYd")
        .map(|g| g.kind.as_str())
        .collect();
    assert!(
        crtyd_graphics.contains(&"polygon")
            && crtyd_graphics.contains(&"circle")
            && crtyd_graphics.contains(&"polyline"),
        "expected polygon, circle, and arc polyline in F.CrtYd graphics, got {crtyd_graphics:?}"
    );
    assert!(
        imp.warnings
            .iter()
            .any(|w| w.contains("non-rectangular courtyard")),
        "expected explicit warning for non-rectangular courtyard, got {:?}",
        imp.warnings
    );
    // Zero-radius fp_circle must NOT be silently dropped
    assert!(
        imp.unsupported
            .iter()
            .any(|u| u.tag == "fp_circle_malformed"),
        "expected malformed zero-radius fp_circle in unsupported list: {:?}",
        imp.unsupported
    );

    // Round-trip export -> re-import preserves non-rectangular courtyard shapes (fp_poly, fp_circle, fp_arc)
    let exported = export_doc_kicad_mod(&imp.value, KicadVersion::V8).expect("export kicad_mod");
    assert_balanced_sexpr(&exported);
    assert!(exported.contains("(fp_poly"));
    assert!(exported.contains("(fp_circle"));
    assert!(exported.contains("(fp_arc"));
    let back = import_kicad_mod(&exported).expect("re-import kicad_mod");
    assert!(back.unsupported.is_empty(), "{:?}", back.unsupported);
    let back_crtyd: Vec<&str> = back
        .value
        .graphics
        .iter()
        .filter(|g| g.layer == "F.CrtYd")
        .map(|g| g.kind.as_str())
        .collect();
    assert_eq!(back_crtyd.len(), 3);

    // Circular Edge.Cuts board outline + degenerate gr_circle listed (never silently dropped)
    let circular_pcb = r#"(kicad_pcb (version 20240108) (generator "synthetic_test")
  (general (thickness 1.6))
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
  (net 0 "")
  (gr_circle (center 20 20) (end 35 20) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
  (gr_circle (center 20 20) (end 20.01 20) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
  (gr_circle (center 10 10) (end 12 10) (stroke (width 0.15) (type solid)) (layer "F.SilkS"))
)"#;
    let circ_imp = import_kicad_pcb(circular_pcb).expect("import circular board");
    let summary = circ_imp.value.summary();
    assert!(
        (summary.width_mm - 30.0).abs() < 0.2 && (summary.height_mm - 30.0).abs() < 0.2,
        "expected ~30x30 mm circular outline, got {:.2}x{:.2}",
        summary.width_mm,
        summary.height_mm
    );
    let circ_tags: Vec<&str> = circ_imp
        .unsupported
        .iter()
        .map(|u| u.tag.as_str())
        .collect();
    assert!(
        circ_tags.contains(&"gr_circle_degenerate") && circ_tags.contains(&"gr_circle:F.SilkS"),
        "expected degenerate and non-Edge.Cuts gr_circle in unsupported list: {circ_tags:?}"
    );
}

#[derive(Debug, Clone)]
struct GerberAperture {
    kind: char,
    dims_mm: Vec<f64>,
}

#[derive(Debug, Default)]
struct GerberMetrics {
    apertures: BTreeMap<usize, GerberAperture>,
    flashes: Vec<[f64; 2]>,
    draws: Vec<[f64; 2]>,
    draw_count: usize,
    region_count: usize,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

impl GerberMetrics {
    fn width_mm(&self) -> f64 {
        if self.min_x.is_finite() {
            (self.max_x - self.min_x).max(0.0)
        } else {
            0.0
        }
    }

    fn height_mm(&self) -> f64 {
        if self.min_y.is_finite() {
            (self.max_y - self.min_y).max(0.0)
        } else {
            0.0
        }
    }

    fn all_points(&self) -> Vec<[f64; 2]> {
        let mut pts = Vec::with_capacity(self.flashes.len() + self.draws.len());
        pts.extend_from_slice(&self.flashes);
        pts.extend_from_slice(&self.draws);
        pts
    }

    fn aperture_kinds(&self) -> BTreeSet<char> {
        self.apertures.values().map(|a| a.kind).collect()
    }

    fn min_aperture_mm(&self) -> f64 {
        self.apertures
            .values()
            .flat_map(|a| a.dims_mm.iter().copied())
            .filter(|v| v.is_finite() && *v > 0.0)
            .fold(f64::INFINITY, f64::min)
    }

    fn max_aperture_mm(&self) -> f64 {
        self.apertures
            .values()
            .flat_map(|a| a.dims_mm.iter().copied())
            .filter(|v| v.is_finite() && *v > 0.0)
            .fold(0.0_f64, f64::max)
    }
}

fn parse_gerber_metrics(text: &str) -> GerberMetrics {
    let mut m = GerberMetrics {
        min_x: f64::INFINITY,
        max_x: f64::NEG_INFINITY,
        min_y: f64::INFINITY,
        max_y: f64::NEG_INFINITY,
        ..Default::default()
    };
    let mut x_dec = 6u32;
    let mut y_dec = 6u32;
    let mut unit_scale = 1.0_f64; // mm
    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;

    let mut bump = |x: f64, y: f64| {
        m.min_x = m.min_x.min(x);
        m.max_x = m.max_x.max(x);
        m.min_y = m.min_y.min(y);
        m.max_y = m.max_y.max(y);
    };

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("G04") {
            continue;
        }
        if line.starts_with("%FS") {
            if let Some(xp) = line.find('X') {
                if let Some(d) = line
                    .as_bytes()
                    .get(xp + 2)
                    .and_then(|b| (*b as char).to_digit(10))
                {
                    x_dec = d;
                }
            }
            if let Some(yp) = line.find('Y') {
                if let Some(d) = line
                    .as_bytes()
                    .get(yp + 2)
                    .and_then(|b| (*b as char).to_digit(10))
                {
                    y_dec = d;
                }
            }
            continue;
        }
        if line.starts_with("%MOIN") {
            unit_scale = 25.4;
            continue;
        }
        if line.starts_with("%MOMM") {
            unit_scale = 1.0;
            continue;
        }
        if let Some(rest) = line.strip_prefix("%ADD") {
            let trimmed = rest.trim_end_matches('%').trim_end_matches('*');
            let code_end = trimmed
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(trimmed.len());
            if let Ok(code) = trimmed[..code_end].parse::<usize>() {
                let tail = &trimmed[code_end..];
                if let Some(kind) = tail.chars().next() {
                    let dims_mm = tail
                        .split_once(',')
                        .map(|(_, params)| {
                            params
                                .split('X')
                                .filter_map(|p| p.parse::<f64>().ok().map(|v| v * unit_scale))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    m.apertures.insert(code, GerberAperture { kind, dims_mm });
                }
            }
            continue;
        }
        if line.starts_with('%') {
            continue;
        }
        if line.contains("G36*") {
            m.region_count += 1;
            continue;
        }
        if line.starts_with("M02") || line.starts_with("G37") || line.starts_with("G01") {
            continue;
        }

        // Parse modal X/Y coordinates and D01/D02/D03 operation code
        let body = line.trim_end_matches('*');
        let bytes = body.as_bytes();
        let mut idx = 0usize;
        let mut has_xy = false;
        let mut op: Option<&str> = None;
        while idx < bytes.len() {
            let ch = bytes[idx] as char;
            if matches!(ch, 'X' | 'Y' | 'I' | 'J' | 'D') {
                let start = idx + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_digit() || matches!(bytes[end], b'+' | b'-'))
                {
                    end += 1;
                }
                let num_str = &body[start..end];
                match ch {
                    'X' => {
                        if let Ok(v) = num_str.parse::<i64>() {
                            cur_x = (v as f64) / 10_f64.powi(x_dec as i32) * unit_scale;
                            has_xy = true;
                        }
                    }
                    'Y' => {
                        if let Ok(v) = num_str.parse::<i64>() {
                            cur_y = (v as f64) / 10_f64.powi(y_dec as i32) * unit_scale;
                            has_xy = true;
                        }
                    }
                    'D' => {
                        op = Some(num_str);
                    }
                    _ => {}
                }
                idx = end;
            } else {
                idx += 1;
            }
        }
        if has_xy {
            match op {
                Some("01") | Some("1") => {
                    m.draw_count += 1;
                    m.draws.push([cur_x, cur_y]);
                    bump(cur_x, cur_y);
                }
                Some("02") | Some("2") => {
                    m.draws.push([cur_x, cur_y]);
                    bump(cur_x, cur_y);
                }
                Some("03") | Some("3") => {
                    m.flashes.push([cur_x, cur_y]);
                    bump(cur_x, cur_y);
                }
                _ => {}
            }
        }
    }
    m
}

#[test]
fn gerber_metrics_parser_validates_df_gerber_geometry_and_apertures() {
    let doc = PcbDoc::from_tia_carrier(2, true).expect("TIA carrier");
    let gbr = export_doc_gerber_rs274x(&doc).expect("df gerber");
    let summary = doc.summary();

    let edge = parse_gerber_metrics(&gbr.gerber_layers["Edge_Cuts.gm1"]);
    assert!(
        (edge.width_mm() - summary.width_mm).abs() < 0.05
            && (edge.height_mm() - summary.height_mm).abs() < 0.05,
        "Edge_Cuts Gerber bbox ({:.3}x{:.3}) != board ({:.3}x{:.3})",
        edge.width_mm(),
        edge.height_mm(),
        summary.width_mm,
        summary.height_mm
    );
    let fcu = parse_gerber_metrics(&gbr.gerber_layers["F_Cu.gtl"]);
    assert!(!fcu.apertures.is_empty(), "F_Cu must declare apertures");
    assert!(fcu.aperture_kinds().contains(&'C'));
    assert!(
        fcu.min_aperture_mm() > 0.05 && fcu.max_aperture_mm() >= fcu.min_aperture_mm(),
        "invalid F_Cu aperture bounds: min={}, max={}",
        fcu.min_aperture_mm(),
        fcu.max_aperture_mm()
    );
    assert!(!fcu.flashes.is_empty(), "F_Cu must flash pads/vias");
    assert!(fcu.draw_count > 0, "F_Cu must draw routed tracks");

    let rich = synthetic_rich_doc();
    let rich_gbr = export_doc_gerber_rs274x(&rich).expect("rich gerber");
    let rich_in1 = parse_gerber_metrics(&rich_gbr.gerber_layers["In1_Cu.g2l"]);
    assert!(
        rich_in1.region_count > 0,
        "filled zone must emit G36* region"
    );
}

fn probe_kicad_cli_major_version(cli: &std::path::Path) -> Option<(u32, String)> {
    let out = std::process::Command::new(cli)
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let ver_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let major = ver_str
        .split(|c: char| !c.is_ascii_digit())
        .find(|tok| !tok.is_empty())
        .and_then(|tok| tok.parse::<u32>().ok())?;
    Some((major, ver_str))
}

enum KicadCliProbe {
    Ready(PathBuf, String),
    TooOld(String),
    NotInstalled,
}

fn find_kicad_cli_v8_plus() -> KicadCliProbe {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        let names: &[&str] = if cfg!(windows) {
            &["kicad-cli.exe", "kicad-cli"]
        } else {
            &["kicad-cli"]
        };
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let cand = dir.join(name);
                if cand.is_file() {
                    candidates.push(cand);
                }
            }
        }
    }
    if cfg!(windows) {
        for ver in ["9.0", "8.0", "7.0"] {
            let cand = PathBuf::from(format!(r"C:\Program Files\KiCad\{ver}\bin\kicad-cli.exe"));
            if cand.is_file() && !candidates.contains(&cand) {
                candidates.push(cand);
            }
        }
    }

    let mut oldest_seen: Option<String> = None;
    for cand in candidates {
        if let Some((major, ver_str)) = probe_kicad_cli_major_version(&cand) {
            if major >= 8 {
                return KicadCliProbe::Ready(cand, ver_str);
            }
            if oldest_seen.is_none() {
                oldest_seen = Some(ver_str);
            }
        }
    }
    match oldest_seen {
        Some(v) => KicadCliProbe::TooOld(v),
        None => KicadCliProbe::NotInstalled,
    }
}

#[test]
fn kicad_cli_drc_and_gerber_comparison_if_installed() {
    let (cli, cli_ver) = match find_kicad_cli_v8_plus() {
        KicadCliProbe::Ready(p, v) => (p, v),
        KicadCliProbe::TooOld(v) => {
            eprintln!("ÖLÇÜLMEDİ: kurulu kicad-cli sürümü ({v}) < 8; pcb drc ve KiCad 8 Gerber karşılaştırması atlandı.");
            return;
        }
        KicadCliProbe::NotInstalled => {
            eprintln!("ÖLÇÜLMEDİ: kicad-cli bu bilgisayarda bulunamadı; KiCad CLI DRC ve Gerber karşılaştırması atlandı.");
            return;
        }
    };
    eprintln!("kicad-cli {cli_ver} bulundu; DRC ve RS-274X Gerber karşılaştırması çalıştırılıyor.");

    let doc = PcbDoc::from_tia_carrier(2, true).expect("TIA carrier");
    let df_drc = doc.run_drc(&DrcConfig::default()).expect("df-pcb DRC");
    assert_eq!(
        df_drc.summary.error_count, 0,
        "TIA carrier df-pcb DRC must have 0 errors"
    );
    let kicad_pcb = export_doc_kicad_pcb(&doc, KicadVersion::V8).expect("export kicad_pcb");
    let df_gbr = export_doc_gerber_rs274x(&doc).expect("df gerber");

    let tmp = std::env::temp_dir().join(format!("df_pe10_kcli_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("gerbers")).unwrap();
    let pcb_path = tmp.join("carrier.kicad_pcb");
    let drc_out = tmp.join("drc.json");
    std::fs::write(&pcb_path, &kicad_pcb).unwrap();

    // 1. Clean board DRC comparison (count + violation types + unconnected items)
    let drc_status = std::process::Command::new(&cli)
        .args([
            "pcb",
            "drc",
            "--format",
            "json",
            "--output",
            drc_out.to_str().unwrap(),
            pcb_path.to_str().unwrap(),
        ])
        .status()
        .expect("run kicad-cli pcb drc");
    assert!(drc_status.success(), "kicad-cli pcb drc failed");
    let drc_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&drc_out).unwrap()).unwrap();
    let kicad_viols = drc_json["violations"]
        .as_array()
        .expect("expected violations array in kicad-cli DRC JSON");
    let kicad_unconn = drc_json["unconnected_items"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    let mut kicad_err_types: BTreeMap<String, usize> = BTreeMap::new();
    for v in kicad_viols {
        let sev = v["severity"].as_str().unwrap_or("");
        let kind = v["type"].as_str().unwrap_or("unknown").to_string();
        if sev.eq_ignore_ascii_case("error") {
            *kicad_err_types.entry(kind).or_default() += 1;
        }
    }
    eprintln!(
        "Clean TIA carrier DRC — df-pcb errors={}, kicad-cli error types={kicad_err_types:?}, unconnected={kicad_unconn}",
        df_drc.summary.error_count
    );
    assert_eq!(
        kicad_unconn, 0,
        "kicad-cli reported unconnected items on routed TIA carrier"
    );
    for critical in ["shorting_items", "copper_edge_clearance", "track_width"] {
        assert_eq!(
            kicad_err_types.get(critical).copied().unwrap_or(0),
            0,
            "kicad-cli reported critical DRC error '{critical}' on clean TIA carrier: {kicad_err_types:?}"
        );
    }

    // 2. Deliberately faulty board DRC comparison: both engines must flag violations
    let fx = deliberate_faulty_board_fixture().unwrap();
    let faulty_doc = PcbDoc::from_legacy(&fx.board, &fx.placement, Some(&fx.routed)).unwrap();
    let df_faulty_drc = faulty_doc
        .run_drc(&DrcConfig::default())
        .expect("df-pcb faulty DRC");
    assert!(df_faulty_drc.summary.error_count > 0);
    let faulty_pcb_path = tmp.join("faulty.kicad_pcb");
    let faulty_drc_out = tmp.join("faulty_drc.json");
    std::fs::write(
        &faulty_pcb_path,
        export_doc_kicad_pcb(&faulty_doc, KicadVersion::V8).expect("export faulty kicad_pcb"),
    )
    .unwrap();
    let faulty_status = std::process::Command::new(&cli)
        .args([
            "pcb",
            "drc",
            "--format",
            "json",
            "--output",
            faulty_drc_out.to_str().unwrap(),
            faulty_pcb_path.to_str().unwrap(),
        ])
        .status()
        .expect("run kicad-cli pcb drc on faulty board");
    assert!(faulty_status.success(), "kicad-cli faulty pcb drc failed");
    let faulty_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&faulty_drc_out).unwrap()).unwrap();
    let faulty_k_viols = faulty_json["violations"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    let faulty_k_unconn = faulty_json["unconnected_items"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    assert!(
        faulty_k_viols + faulty_k_unconn > 0,
        "kicad-cli must detect violations on deliberately faulty board (df-pcb found {} errors)",
        df_faulty_drc.summary.error_count
    );

    // 3. RS-274X Gerber export & geometric / coordinate / aperture comparison
    let gbr_status = std::process::Command::new(&cli)
        .args([
            "pcb",
            "export",
            "gerbers",
            "--output",
            tmp.join("gerbers").to_str().unwrap(),
            "--layers",
            "F.Cu,B.Cu,Edge.Cuts",
            pcb_path.to_str().unwrap(),
        ])
        .status()
        .expect("run kicad-cli pcb export gerbers");
    assert!(gbr_status.success(), "kicad-cli pcb export gerbers failed");
    let generated: Vec<PathBuf> = std::fs::read_dir(tmp.join("gerbers"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    assert!(
        generated.len() >= 3,
        "expected >= 3 Gerber files from kicad-cli, got {generated:?}"
    );

    let find_kicad_layer = |needle: &str| -> PathBuf {
        let alt = needle.replace('_', ".");
        generated
            .iter()
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains(needle) || n.contains(&alt))
            })
            .cloned()
            .unwrap_or_else(|| panic!("kicad-cli Gerber for '{needle}' not found in {generated:?}"))
    };

    for (df_key, kicad_needle, bbox_tol_mm) in [
        ("Edge_Cuts.gm1", "Edge_Cuts", 0.15_f64),
        ("F_Cu.gtl", "F_Cu", 0.50_f64),
        ("B_Cu.gbl", "B_Cu", 0.50_f64),
    ] {
        let df_txt = df_gbr
            .gerber_layers
            .get(df_key)
            .unwrap_or_else(|| panic!("missing df_gbr layer {df_key}"));
        let k_txt = std::fs::read_to_string(find_kicad_layer(kicad_needle)).unwrap();
        let dm = parse_gerber_metrics(df_txt);
        let km = parse_gerber_metrics(&k_txt);

        assert!(
            !dm.apertures.is_empty() && !km.apertures.is_empty(),
            "{df_key}: both Gerbers must define RS-274X apertures (df={}, kicad={})",
            dm.apertures.len(),
            km.apertures.len()
        );
        assert!(
            dm.max_aperture_mm() > 0.0 && km.max_aperture_mm() > 0.0,
            "{df_key}: aperture dimensions must be positive (df_max={}, kicad_max={})",
            dm.max_aperture_mm(),
            km.max_aperture_mm()
        );
        assert!(
            dm.aperture_kinds().contains(&'C') && km.aperture_kinds().contains(&'C'),
            "{df_key}: both Gerbers must include circular apertures (df={:?}, kicad={:?})",
            dm.aperture_kinds(),
            km.aperture_kinds()
        );
        let dw = (dm.width_mm() - km.width_mm()).abs();
        let dh = (dm.height_mm() - km.height_mm()).abs();
        assert!(
            dw <= bbox_tol_mm && dh <= bbox_tol_mm,
            "{df_key}: Gerber bbox mismatch — df=({:.3}x{:.3}) mm vs kicad=({:.3}x{:.3}) mm (tol={bbox_tol_mm} mm)",
            dm.width_mm(),
            dm.height_mm(),
            km.width_mm(),
            km.height_mm()
        );

        // Compare translation-invariant relative coordinates of every flashed pad/via
        let k_pts = km.all_points();
        if !dm.flashes.is_empty() && !k_pts.is_empty() {
            let mut max_nearest_mm = 0.0_f64;
            for fp in &dm.flashes {
                let rx = fp[0] - dm.min_x;
                let ry = fp[1] - dm.min_y;
                let nearest = k_pts
                    .iter()
                    .map(|kp| (rx - (kp[0] - km.min_x)).hypot(ry - (kp[1] - km.min_y)))
                    .fold(f64::INFINITY, f64::min);
                max_nearest_mm = max_nearest_mm.max(nearest);
            }
            assert!(
                max_nearest_mm <= 0.35,
                "{df_key}: flashed pad/via coordinates diverged from kicad-cli Gerber (max nearest dist = {max_nearest_mm:.3} mm)"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&tmp);
}
