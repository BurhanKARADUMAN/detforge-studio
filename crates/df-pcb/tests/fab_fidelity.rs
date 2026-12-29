//! DZ.PE.10: the fabrication files and the KiCad round trip must not silently change or lose
//! holes, pad shapes, layers, graphics, pad overrides, or assembly attributes.

use df_pcb::{
    audit_fab_export, export_doc_bom_csv, export_doc_cpl_csv, export_doc_excellon_drill,
    export_doc_gerber_rs274x, export_doc_kicad_mod, export_doc_kicad_pcb, import_kicad_mod,
    import_kicad_pcb, preflight_fab_export, BoardSide, DocCutout, DocFootprint,
    DocFootprintGraphic, DocPad, DocPart, DocStackup, DocText, DocVia, DrcConfig, KicadVersion,
    LayerKind, PadKind, PadShape, PcbDoc,
};
use serde_json::json;
use std::collections::BTreeMap;

fn pad(num: &str, kind: PadKind, shape: PadShape, size: [f64; 2], drill: Option<f64>) -> DocPad {
    DocPad {
        num: num.into(),
        kind,
        shape,
        x: 0.0,
        y: 0.0,
        rot: 0.0,
        w: size[0],
        h: size[1],
        drill,
        roundrect_ratio: None,
        layers: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn graphic(kind: &str, layer: &str) -> DocFootprintGraphic {
    DocFootprintGraphic {
        kind: kind.into(),
        layer: layer.into(),
        a: Some([0.0, 0.0]),
        b: Some([1.0, 0.0]),
        center: None,
        radius: None,
        poly: Vec::new(),
        width: 0.12,
        extra: BTreeMap::new(),
    }
}

/// 40 x 30 mm board with one part `U1` at (10, 10).
fn board(pads: Vec<DocPad>, rot: f64, layers: usize) -> PcbDoc {
    let mut doc = PcbDoc::new_empty("Fidelity", 40.0, 30.0, layers).unwrap();
    doc.footprints.insert(
        "FP".into(),
        DocFootprint {
            name: "FP".into(),
            description: String::new(),
            tags: Vec::new(),
            pads,
            courtyard: None,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        },
    );
    doc.parts.push(DocPart {
        id: "part-1".into(),
        refdes: "U1".into(),
        value: "V".into(),
        mpn: String::new(),
        footprint_ref: "FP".into(),
        x: 10.0,
        y: 10.0,
        rot,
        side: BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets: BTreeMap::new(),
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });
    doc
}

fn gerber(doc: &PcbDoc, file: &str) -> String {
    export_doc_gerber_rs274x(doc).unwrap().gerber_layers[file].clone()
}

/// `(plated, diameter, hits)` per tool, reading plating only from the `;TYPE=` section labels.
fn drill_tools(text: &str) -> Vec<(bool, f64, Vec<String>)> {
    let (mut tools, mut plated, mut cur) = (Vec::new(), None, 0usize);
    let mut in_body = false;
    for l in text.lines() {
        match l {
            ";TYPE=PLATED" => plated = Some(true),
            ";TYPE=NON_PLATED" => plated = Some(false),
            "%" => in_body = true,
            _ if l.starts_with('T') && !in_body => {
                let dia = l.split_once('C').unwrap().1.parse().unwrap();
                tools.push((plated.expect("tool without plating label"), dia, Vec::new()));
            }
            _ if l.starts_with('T') => cur = l[1..].parse().unwrap(),
            _ if l.starts_with('X') => tools[cur - 1].2.push(l.to_string()),
            _ => {}
        }
    }
    tools
}

/// Parses `X..Y..D0n*` lines into `(op, [x, y])` in mm.
fn gerber_ops(text: &str) -> Vec<(u8, [f64; 2])> {
    text.lines()
        .filter_map(|l| {
            let (x, rest) = l.strip_prefix('X')?.split_once('Y')?;
            let (y, op) = rest.trim_end_matches('*').split_once("D0")?;
            let mm = |s: &str| s.parse::<f64>().unwrap() * 1e-6;
            Some((op.parse().ok()?, [mm(x), mm(y)]))
        })
        .collect()
}

/// Is `p` inside the union of the centre-line (21) and circle (1) primitives of the first macro?
fn macro_covers(text: &str, p: [f64; 2]) -> bool {
    let body = text.split("%AM").nth(1).expect("aperture macro");
    let body = body.split('%').next().unwrap();
    body.split('*').skip(1).any(|prim| {
        let v: Vec<f64> = prim
            .trim()
            .split(',')
            .filter_map(|t| t.parse().ok())
            .collect();
        match v.first() {
            Some(21.0) => {
                let (s, c) = v[6].to_radians().sin_cos();
                let (u, w) = (p[0] * c + p[1] * s, -p[0] * s + p[1] * c);
                u.abs() <= 0.5 * v[2] && w.abs() <= 0.5 * v[3]
            }
            Some(1.0) => (p[0] - v[3]).hypot(p[1] - v[4]) <= 0.5 * v[2],
            _ => false,
        }
    })
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 2e-4
}

// (1)
#[test]
fn plated_and_non_plated_holes_of_equal_diameter_never_share_a_tool() {
    let mut npth = pad(
        "",
        PadKind::NpThruHole,
        PadShape::Circle,
        [1.0, 1.0],
        Some(1.0),
    );
    npth.x = 5.0;
    let pth = pad(
        "1",
        PadKind::ThruHole,
        PadShape::Circle,
        [2.0, 2.0],
        Some(1.0),
    );
    let mut doc = board(vec![pth, npth], 0.0, 2);
    doc.board
        .cutouts
        .push(DocCutout::hole("h1", [30.0, 20.0], 1.0, false));
    doc.board
        .cutouts
        .push(DocCutout::hole("h2", [30.0, 10.0], 1.0, true));
    doc.vias.push(DocVia {
        id: "v1".into(),
        net: String::new(),
        x: 20.0,
        y: 20.0,
        drill: 1.0,
        dia: 1.6,
        from: "F.Cu".into(),
        to: "B.Cu".into(),
        extra: BTreeMap::new(),
    });
    let (text, hits) = export_doc_excellon_drill(&doc).unwrap();
    assert_eq!(hits, 5);
    let tools = drill_tools(&text);
    assert!(tools.iter().all(|t| t.1 == 1.0), "{text}");
    let at = |plated: bool| -> Vec<&str> {
        let mut v: Vec<&str> = tools
            .iter()
            .filter(|t| t.0 == plated)
            .flat_map(|t| t.2.iter().map(String::as_str))
            .collect();
        v.sort_unstable();
        v
    };
    assert_eq!(
        at(true),
        ["X10.0000Y10.0000", "X20.0000Y20.0000", "X30.0000Y10.0000"]
    );
    assert_eq!(at(false), ["X15.0000Y10.0000", "X30.0000Y20.0000"]);
}

// (2)
#[test]
fn rotated_oval_pad_is_an_exact_obround_not_a_rectangle() {
    let oval = pad("1", PadKind::Smd, PadShape::Oval, [2.0, 0.8], None);
    let doc = board(vec![oval], 30.0, 2);
    for (file, grow) in [("F_Cu.gtl", 0.0), ("F_Mask.gts", 0.1), ("F_Paste.gtp", 0.0)] {
        let text = gerber(&doc, file);
        assert!(!text.contains("G36*"), "{file}: rectangle region\n{text}");
        assert!(text.contains(&format!("C,{:.4}*%", 0.8 + grow)), "{text}");
        let ops = gerber_ops(&text);
        assert_eq!(ops.iter().map(|o| o.0).collect::<Vec<_>>(), [2, 1]);
        let (a, b) = (ops[0].1, ops[1].1);
        // Centre line of length w - h along the 30 degree pad axis.
        assert!(close(b[0] - a[0], 1.2 * 30f64.to_radians().cos()));
        assert!(close(b[1] - a[1], 1.2 * 30f64.to_radians().sin()));
        assert!(close(0.5 * (a[0] + b[0]), 10.0) && close(0.5 * (a[1] + b[1]), 10.0));
    }
}

// (2)
#[test]
fn roundrect_pad_keeps_its_corner_radius_at_every_angle() {
    for rot in [0.0, 90.0, 37.0] {
        let mut rr = pad("1", PadKind::Smd, PadShape::RoundRect, [2.0, 1.0], None);
        rr.roundrect_ratio = Some(0.25); // radius 0.25 mm
        let text = gerber(&board(vec![rr], rot, 2), "F_Cu.gtl");
        assert_eq!(gerber_ops(&text), [(3, [10.0, 10.0])], "{text}");
        let (s, c) = f64::to_radians(rot).sin_cos();
        let covers = |x: f64, y: f64| macro_covers(&text, [x * c - y * s, x * s + y * c]);
        // Straight edges reach the full size; the corner is cut by the arc.
        assert!(covers(0.99, 0.0) && covers(0.0, 0.49) && covers(-0.74, -0.49));
        assert!(!covers(1.01, 0.0) && !covers(0.0, 0.51));
        let k = 0.25 * std::f64::consts::FRAC_1_SQRT_2;
        assert!(covers(0.75 + 0.98 * k, 0.25 + 0.98 * k), "rot {rot}");
        assert!(!covers(0.75 + 1.02 * k, 0.25 + 1.02 * k), "rot {rot}");
    }
}

// (3)
#[test]
fn elements_missing_from_the_fab_files_are_listed() {
    let mut doc = board(
        vec![pad("1", PadKind::Smd, PadShape::Rect, [1.0, 1.0], None)],
        0.0,
        4,
    );
    let mut malformed = graphic("line", "F.SilkS");
    malformed.b = None;
    doc.footprints.get_mut("FP").unwrap().graphics = vec![
        graphic("line", "F.SilkS"),
        graphic("arc", "F.SilkS"),
        graphic("text", "F.SilkS"),
        malformed,
        graphic("line", "F.Cu"),
        graphic("line", "F.Fab"),
    ];
    doc.texts.push(DocText {
        id: "t1".into(),
        text: "REV A".into(),
        layer: "B.SilkS".into(),
        x: 5.0,
        y: 5.0,
        size: 1.0,
        thickness: 0.15,
        rot: 0.0,
        extra: BTreeMap::new(),
    });
    doc.vias.push(DocVia {
        id: "v1".into(),
        net: String::new(),
        x: 20.0,
        y: 20.0,
        drill: 0.3,
        dia: 0.6,
        from: "F.Cu".into(),
        to: "In1.Cu".into(),
        extra: BTreeMap::new(),
    });
    let got: Vec<(String, String, usize)> = audit_fab_export(&doc)
        .into_iter()
        .map(|u| (u.context, u.tag, u.count))
        .collect();
    let want = [
        ("B.SilkS", "text"),
        ("F.Cu", "graphic:line"),
        ("F.SilkS", "graphic:arc"),
        ("F.SilkS", "graphic:line"),
        ("F.SilkS", "graphic:text"),
        ("drill", "blind_buried_via"),
    ];
    let want: Vec<(String, String, usize)> = want
        .iter()
        .map(|(c, t)| (c.to_string(), t.to_string(), 1))
        .collect();
    assert_eq!(got, want);
    doc.vias.clear();
    let pre = preflight_fab_export(&doc, &DrcConfig::default()).unwrap();
    assert_eq!(pre.fab_unsupported, audit_fab_export(&doc));
}

fn stackup_with_copper(n: usize) -> DocStackup {
    let base = PcbDoc::new_empty("S", 20.0, 20.0, 2).unwrap().board.stackup;
    let copper = base
        .layers
        .iter()
        .find(|l| l.kind == LayerKind::Copper)
        .unwrap()
        .clone();
    let core = base
        .layers
        .iter()
        .find(|l| l.epsilon_r.is_some() && l.kind != LayerKind::SolderMask)
        .unwrap()
        .clone();
    let mut layers = Vec::new();
    for i in 0..n {
        if i > 0 {
            let mut d = core.clone();
            d.name = format!("Diel{i}");
            d.thickness_mm = (1.6 - n as f64 * copper.thickness_mm) / (n - 1) as f64;
            layers.push(d);
        }
        let mut c = copper.clone();
        c.name = match i {
            0 => "F.Cu".into(),
            _ if i + 1 == n => "B.Cu".into(),
            _ => format!("In{i}.Cu"),
        };
        layers.push(c);
    }
    DocStackup { layers, ..base }
}

// (4)
#[test]
fn six_layer_board_exports_every_copper_layer_to_its_own_file() {
    let th = pad(
        "1",
        PadKind::ThruHole,
        PadShape::Circle,
        [2.0, 2.0],
        Some(1.0),
    );
    let mut doc = board(vec![th], 0.0, 2);
    doc.board.stackup = stackup_with_copper(6);
    doc.board.thickness_mm = 1.6;
    let pkg = export_doc_gerber_rs274x(&doc).unwrap();
    for file in [
        "F_Cu.gtl",
        "In1_Cu.g2l",
        "In2_Cu.g3l",
        "In3_Cu.g4l",
        "In4_Cu.g5l",
        "B_Cu.gbl",
    ] {
        let text = pkg.gerber_layers.get(file).unwrap_or_else(|| {
            panic!("missing {file}: {:?}", pkg.gerber_layers.keys());
        });
        assert_eq!(gerber_ops(text), [(3, [10.0, 10.0])], "{file}");
    }
    let kicad = export_doc_kicad_pcb(&doc, KicadVersion::V8).unwrap();
    assert!(kicad.contains("(3 \"In3.Cu\" power)") && kicad.contains("(4 \"In4.Cu\" power)"));
    let back = import_kicad_pcb(&kicad).unwrap();
    assert!(back
        .unsupported
        .iter()
        .any(|u| u.tag == "copper_layer:In3.Cu"));

    // Two layers claiming one name must be an error, not a silent overwrite.
    let first = doc.board.stackup.layers[0].name.clone();
    doc.board.stackup.layers[2].name = "Sig".into(); // canonical fallback: In1.Cu
    doc.board.stackup.layers[4].name = "In1.Cu".into();
    assert_eq!(first, "F.Cu");
    let err = export_doc_gerber_rs274x(&doc).unwrap_err();
    assert!(
        err.iter().any(|e| e.to_string().contains("In1.Cu")),
        "{err:?}"
    );
}

// (5)
#[test]
fn drill_export_rejects_missing_drill_and_missing_footprint() {
    for bad in [None, Some(0.0), Some(-1.0), Some(f64::NAN)] {
        for kind in [PadKind::ThruHole, PadKind::NpThruHole] {
            let doc = board(
                vec![pad("1", kind, PadShape::Circle, [2.0, 2.0], bad)],
                0.0,
                2,
            );
            assert!(export_doc_excellon_drill(&doc).is_err(), "{kind:?} {bad:?}");
            assert!(export_doc_gerber_rs274x(&doc).is_err());
        }
    }
    let mut doc = board(Vec::new(), 0.0, 2);
    doc.footprints.clear();
    assert!(export_doc_excellon_drill(&doc).is_err());
    assert!(export_doc_gerber_rs274x(&doc).is_err());
}

fn mod_src(body: &str) -> String {
    format!("(footprint \"T\" (version 20240108) (layer \"F.Cu\")\n{body}\n)")
}

fn pcb_src(footprints: &str) -> String {
    format!(
        r#"(kicad_pcb (version 20240108) (generator "synthetic_test")
  (general (thickness 1.6))
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
  (net 0 "")
  (gr_rect (start 0 0) (end 40 30) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
{footprints}
)"#
    )
}

fn tags(items: &[df_pcb::UnsupportedItem]) -> Vec<&str> {
    items.iter().map(|u| u.tag.as_str()).collect()
}

// (6)
#[test]
fn pad_overrides_are_kept_listed_and_mask_margins_reach_the_gerber() {
    let src = mod_src(
        r#"(pad "1" smd rect (at 0 0) (size 1 2) (layers "F.Cu" "F.Mask" "F.Paste")
    (solder_mask_margin 0.2) (solder_paste_margin -0.05) (solder_paste_margin_ratio -0.1)
    (clearance 0.4) (zone_connect 2) (thermal_gap 0.5) (thermal_bridge_width 0.6)
    (thermal_bridge_angle 45) (remove_unused_layers yes) (keep_end_layers no))"#,
    );
    let imp = import_kicad_mod(&src).unwrap();
    let listed = [
        "pad.clearance",
        "pad.remove_unused_layers",
        "pad.thermal_bridge_angle",
        "pad.thermal_bridge_width",
        "pad.thermal_gap",
        "pad.zone_connect",
    ];
    assert_eq!(tags(&imp.unsupported), listed);

    for ver in [KicadVersion::V8, KicadVersion::V7] {
        let out = export_doc_kicad_mod(&imp.value, ver).unwrap();
        for need in [
            "(solder_mask_margin 0.2)",
            "(clearance 0.4)",
            "(zone_connect 2)",
        ] {
            assert!(out.contains(need), "{need}\n{out}");
        }
        let back = import_kicad_mod(&out).unwrap();
        let attrs = |fp: &DocFootprint| {
            let mut a = fp.pads[0].extra["kicad_pad_attrs"].clone();
            // `no` is the default; KiCad 7 syntax expresses it by omission.
            a.as_object_mut().unwrap().retain(|_, v| *v != json!(false));
            a
        };
        assert_eq!(attrs(&back.value), attrs(&imp.value), "{ver:?}");
        assert_eq!(tags(&back.unsupported), listed);
    }

    let mut doc = board(Vec::new(), 0.0, 2);
    doc.footprints.insert("FP".into(), imp.value);
    assert!(gerber(&doc, "F_Mask.gts").contains("R,1.4000X2.4000*%"));
    // 1 + 2(-0.05 - 0.1*1) = 0.7 ; 2 + 2(-0.05 - 0.1*2) = 1.5
    assert!(gerber(&doc, "F_Paste.gtp").contains("R,0.7000X1.5000*%"));
    assert!(gerber(&doc, "F_Cu.gtl").contains("R,1.0000X2.0000*%"));

    let src = pcb_src("(setup (pad_to_mask_clearance 0.1))");
    let warnings = import_kicad_pcb(&src).unwrap().warnings;
    assert!(warnings.iter().any(|w| w.contains("pad_to_mask_clearance")));
}

// (7)
#[test]
fn drill_offset_moves_the_copper_and_not_the_hole() {
    // KiCad: hole at (12, 8) on the sheet; copper offset (0.5, 0.2) in the 90 degree pad frame.
    for (layer, side) in [("F.Cu", "F"), ("B.Cu", "B")] {
        let src = pcb_src(&format!(
            r#"  (footprint "OFF" (layer "{layer}") (at 10 10 90)
    (property "Reference" "J1" (at 0 0) (layer "{side}.SilkS"))
    (pad "1" thru_hole rect (at 2 2 90) (size 2 1.6) (drill 0.8 (offset 0.5 0.2)) (layers "*.Cu" "*.Mask")))"#
        ));
        let imp = import_kicad_pcb(&src).unwrap();
        assert!(imp
            .warnings
            .iter()
            .any(|w| w.contains("offset from its hole")));
        // Y-up world: hole = (10,20) + R90(2,-2) = (12,22); copper = hole + R90(0.5,-0.2).
        let check = |doc: &PcbDoc| {
            let (drl, _) = export_doc_excellon_drill(doc).unwrap();
            assert!(drl.contains("X12.0000Y22.0000"), "{layer}: {drl}");
            for file in ["F_Cu.gtl", "B_Cu.gbl", "F_Mask.gts"] {
                let ops = gerber_ops(&gerber(doc, file));
                assert_eq!(ops.len(), 1);
                let p = ops[0].1;
                assert!(
                    close(p[0], 12.2) && close(p[1], 22.5),
                    "{layer} {file}: {p:?}"
                );
            }
        };
        check(&imp.value);
        let out = export_doc_kicad_pcb(&imp.value, KicadVersion::V8).unwrap();
        assert!(
            out.contains("(drill 0.8000 (offset 0.5000 0.2000))"),
            "{out}"
        );
        check(&import_kicad_pcb(&out).unwrap().value);
    }
}

// (7)
#[test]
fn oval_hole_is_listed_round_tripped_and_drilled_as_a_slot() {
    let src = mod_src(
        r#"(pad "1" thru_hole oval (at 0 0) (size 1.2 2.4) (drill oval 0.6 1.8) (layers "*.Cu" "*.Mask"))"#,
    );
    let imp = import_kicad_mod(&src).unwrap();
    assert_eq!(imp.value.pads[0].drill, Some(0.6));
    assert_eq!(tags(&imp.unsupported), ["pad_drill_oval"]);
    let out = export_doc_kicad_mod(&imp.value, KicadVersion::V8).unwrap();
    assert!(out.contains("(drill oval 0.6000 1.8000)"), "{out}");

    let mut doc = board(Vec::new(), 0.0, 2);
    doc.footprints.insert("FP".into(), imp.value);
    let (drl, hits) = export_doc_excellon_drill(&doc).unwrap();
    assert_eq!(hits, 1);
    let tools = drill_tools(&drl);
    assert_eq!((tools[0].0, tools[0].1), (true, 0.6));
    assert_eq!(tools[0].2, ["X10.0000Y9.4000G85X10.0000Y10.6000"]);
}

// (8)
#[test]
fn custom_properties_user_text_and_attributes_survive_and_filter_bom_and_cpl() {
    let part = |r: &str, attr: &str| {
        format!(
            r#"  (footprint "P" (layer "F.Cu") (at 10 10)
    (property "Reference" "{r}" (at 0 0) (layer "F.SilkS"))
    (property "Value" "10k" (at 0 0) (layer "F.Fab"))
    (property "Tolerance" "1%" (at 0 0) (layer "F.Fab") (hide yes))
    (property "Note" "seen" (at 0 0) (layer "F.SilkS"))
    (attr {attr})
    (fp_text user "PIN1" (at -2 1 0) (layer "F.SilkS") (effects (font (size 0.8 0.7) (thickness 0.12))))
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Mask" "F.Paste")))"#
        )
    };
    let src = pcb_src(
        &[
            part("R1", "smd"),
            part("R2", "smd exclude_from_bom"),
            part("R3", "smd exclude_from_pos_files"),
            part("R4", "smd dnp"),
            part("R5", "virtual"),
        ]
        .join("\n"),
    );
    let first = import_kicad_pcb(&src).unwrap();
    // The text cannot be drawn in the Gerber: the audit says so instead of dropping it.
    assert!(tags(&audit_fab_export(&first.value)).contains(&"graphic:text"));
    assert_eq!(tags(&first.unsupported), ["property_text:Note"]);

    let designators = |csv: String| -> Vec<String> {
        csv.lines()
            .skip(1)
            .map(|l| l.split(',').next().unwrap().to_string())
            .collect()
    };
    let check = |doc: &PcbDoc| {
        assert_eq!(designators(export_doc_bom_csv(doc).unwrap()), ["R1 R3"]);
        assert_eq!(designators(export_doc_cpl_csv(doc).unwrap()), ["R1", "R2"]);
        let r1 = &doc.parts[0];
        assert_eq!(
            r1.extra["kicad_properties"],
            json!({ "Tolerance": "1%", "Note": "seen" })
        );
        let g = &doc.footprints[&r1.footprint_ref].graphics[0];
        assert_eq!((g.kind.as_str(), g.a), ("text", Some([-2.0, -1.0])));
        assert_eq!(g.extra["text"], "PIN1");
        assert_eq!(g.extra["size"], json!([0.8, 0.7]));
    };
    check(&first.value);
    let pre = preflight_fab_export(&first.value, &DrcConfig::default()).unwrap();
    assert_eq!(pre.bom_excluded, ["R2", "R4", "R5"]);
    assert_eq!(pre.cpl_excluded, ["R3", "R4", "R5"]);
    for ver in [KicadVersion::V8, KicadVersion::V7] {
        let out = export_doc_kicad_pcb(&first.value, ver).unwrap();
        let back = import_kicad_pcb(&out).unwrap();
        assert!(back.unsupported.is_empty(), "{:?}", back.unsupported);
        check(&back.value);
    }

    let bad = import_kicad_mod(&mod_src(
        r#"(attr smd new_flag) (property "OnlyKey") (fp_text user)"#,
    ))
    .unwrap();
    assert_eq!(
        tags(&bad.unsupported),
        ["attr:new_flag", "fp_text_malformed", "property_malformed"]
    );
}

// (9)
#[test]
fn oversized_plated_hole_is_an_error_and_never_shrunk() {
    let th = |size: f64, drill: &str| {
        mod_src(&format!(
            r#"(pad "1" thru_hole circle (at 0 0) (size {size} {size}) (drill {drill}) (layers "*.Cu"))"#
        ))
    };
    for (size, drill) in [(1.0, "1.2"), (0.04, "0.05"), (1.0, "oval 0.5 1.4")] {
        let err = import_kicad_mod(&th(size, drill)).unwrap_err();
        assert!(
            err[0].to_string().contains("larger than its pad"),
            "{size} {drill}: {err:?}"
        );
    }
    let equal = import_kicad_mod(&th(1.0, "1.0")).unwrap();
    assert_eq!(equal.value.pads[0].drill, Some(1.0));
    assert!(equal.warnings[0].contains("zero annular ring"));
    let ok = import_kicad_mod(&th(1.0, "0.9")).unwrap();
    assert_eq!(ok.value.pads[0].drill, Some(0.9));
    assert!(ok.warnings.is_empty());

    let via = pcb_src(r#"(via (at 5 5) (size 0.6) (drill 0.6) (layers "F.Cu" "B.Cu") (net 0))"#);
    assert!(import_kicad_pcb(&via).is_err());
    let via = pcb_src(r#"(via (at 5 5) (size 0.6) (layers "F.Cu" "B.Cu") (net 0))"#);
    let warnings = import_kicad_pcb(&via).unwrap().warnings;
    assert!(warnings
        .iter()
        .any(|w| w.contains("1 via(s) have no drill")));
}
