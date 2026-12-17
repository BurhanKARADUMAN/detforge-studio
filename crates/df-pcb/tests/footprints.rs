use df_pcb::{
    lib_sipm_3mm, lib_smd_0402, lib_smd_0603, lib_smd_0805, lib_soic8, lib_sot23_3,
    parse_kicad_mod, route_board, sipm_array_footprint, sipm_tia_carrier_board, write_kicad_mod,
    BoardSide, Footprint, FootprintLibrary, PadKind, PadShape, PlacedComponent, Placement,
    PlacementNet, RouterConfig, PCB_FOOTPRINT_SCHEMA_VERSION,
};
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn builtin_library_contains_required_packages_and_validates_cleanly() {
    let lib = FootprintLibrary::builtin();
    assert_eq!(lib.schema_version, PCB_FOOTPRINT_SCHEMA_VERSION);
    for key in [
        "R_0402_1005Metric",
        "R_0603_1608Metric",
        "R_0805_2012Metric",
        "SOT-23",
        "SOIC-8_3.9x4.9mm_P1.27mm",
        "SiPM_3x3mm_SMD",
        "SiPM_Array_2x2",
        "SiPM_Array_4x4",
    ] {
        let fp = lib
            .get(key)
            .unwrap_or_else(|| panic!("missing built-in footprint {key}"));
        assert!(fp.issues().is_empty(), "{key}: {:?}", fp.issues());
        let cf = fp.to_component_footprint();
        assert!(cf.width_mm > 0.0 && cf.height_mm > 0.0);
        assert!(!cf.pins.is_empty());
    }

    // Case-insensitive lookup and JSON round-trip.
    assert!(lib.get("sot-23").is_some());
    assert_eq!(lib.get("SiPM_Array_4x4").unwrap().pads.len(), 32);
    let json = serde_json::to_string(&lib).unwrap();
    let back: FootprintLibrary = serde_json::from_str(&json).unwrap();
    assert_eq!(back, lib);
}

#[test]
fn kicad_mod_roundtrip_for_all_builtin_footprints() {
    for fp in [
        lib_smd_0402(),
        lib_smd_0603(),
        lib_smd_0805(),
        lib_sot23_3(),
        lib_soic8(),
        lib_sipm_3mm(),
        sipm_array_footprint("SiPM_Array_2x2", 2, 2, 3.2, 0.9, 0.9).unwrap(),
    ] {
        let text = write_kicad_mod(&fp);
        let parsed = parse_kicad_mod(&text)
            .unwrap_or_else(|e| panic!("roundtrip parse failed for {}: {e:?}", fp.name));
        assert_eq!(parsed.name, fp.name);
        assert_eq!(parsed.pads.len(), fp.pads.len());
        for (a, b) in parsed.pads.iter().zip(fp.pads.iter()) {
            assert_eq!(a.number, b.number);
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.shape, b.shape);
            assert!((a.position_mm[0] - b.position_mm[0]).abs() < 1e-4);
            assert!((a.position_mm[1] - b.position_mm[1]).abs() < 1e-4);
            assert!((a.size_mm[0] - b.size_mm[0]).abs() < 1e-4);
            assert!((a.size_mm[1] - b.size_mm[1]).abs() < 1e-4);
        }
        // Idempotent serialization.
        assert_eq!(write_kicad_mod(&parsed), text);
    }
}

#[test]
fn parses_legacy_kicad5_module_and_thru_hole_and_npth_pads() {
    let legacy = r#"
(module SMA_Edge_Connector (layer F.Cu) (tedit 5D123456)
  (descr "50 Ohm edge-launch SMA connector with mounting holes")
  (tags "sma rf connector")
  (fp_line (start -4.5 -4.0) (end 4.5 -4.0) (layer F.CrtYd) (width 0.05))
  (fp_line (start 4.5 -4.0) (end 4.5 4.0) (layer F.CrtYd) (width 0.05))
  (fp_line (start 4.5 4.0) (end -4.5 4.0) (layer F.CrtYd) (width 0.05))
  (fp_line (start -4.5 4.0) (end -4.5 -4.0) (layer F.CrtYd) (width 0.05))
  (pad 1 smd rect (at 0 0 90) (size 1.2 2.8) (layers F.Cu F.Paste F.Mask))
  (pad 2 thru_hole circle (at -2.54 -2.54) (size 2.0 2.0) (drill 1.0) (layers *.Cu *.Mask))
  (pad 2 thru_hole oval (at 2.54 -2.54) (size 2.2 1.8) (drill oval 1.0 0.8) (layers *.Cu *.Mask))
  (pad "" np_thru_hole circle (at 0 3.0) (size 1.6 1.6) (drill 1.6) (layers *.Cu *.Mask))
)
"#;
    let fp = parse_kicad_mod(legacy).expect("parse KiCad 5 module");
    assert_eq!(fp.name, "SMA_Edge_Connector");
    assert_eq!(fp.pads.len(), 4);
    assert_eq!(fp.pads[0].kind, PadKind::Smd);
    assert_eq!(fp.pads[0].shape, PadShape::Rect);
    assert!((fp.pads[0].rotation_deg - 90.0).abs() < 1e-9);
    assert_eq!(fp.pads[1].kind, PadKind::ThruHole);
    assert_eq!(fp.pads[1].drill_mm, Some(1.0));
    assert_eq!(fp.pads[2].shape, PadShape::Oval);
    assert_eq!(fp.pads[3].kind, PadKind::NpThruHole);

    // Courtyard from fp_line F.CrtYd is 9.0 x 8.0 mm; NPTH excluded from electrical ComponentFootprint pins.
    let cf = fp.to_component_footprint();
    assert!((cf.width_mm - 9.0).abs() < 1e-6);
    assert!((cf.height_mm - 8.0).abs() < 1e-6);
    assert_eq!(cf.pins.len(), 3);
}

#[test]
fn imports_example_kicad_mod_and_routes_on_board() {
    let path = repo_root().join("examples/pcb/sipm_array_2x2.kicad_mod");
    let raw = fs::read_to_string(&path).expect("read example .kicad_mod");
    let mut lib = FootprintLibrary::builtin();
    let imported_name = lib
        .import_kicad_mod(&raw)
        .expect("import example .kicad_mod");
    assert_eq!(imported_name, "SiPM_Array_2x2_P3.20mm");

    let array_fp = lib.get(&imported_name).unwrap().to_component_footprint();
    let r_fp = lib
        .get("R_0603_1608Metric")
        .unwrap()
        .to_component_footprint();

    let board = sipm_tia_carrier_board().unwrap();
    let placement = Placement::new(
        vec![
            PlacedComponent {
                refdes: "D_ARR".to_string(),
                position_mm: [14.0, 15.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: array_fp,
            },
            PlacedComponent {
                refdes: "R1".to_string(),
                position_mm: [28.0, 15.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: r_fp,
            },
        ],
        vec![
            PlacementNet {
                name: "PIX1_A".to_string(),
                is_ground: false,
                weight: 1.0,
                pins: vec![
                    ("D_ARR".to_string(), "A_1_2".to_string()),
                    ("R1".to_string(), "1".to_string()),
                ],
            },
            PlacementNet {
                name: "PIX1_K".to_string(),
                is_ground: false,
                weight: 1.0,
                pins: vec![
                    ("D_ARR".to_string(), "K_1_2".to_string()),
                    ("R1".to_string(), "2".to_string()),
                ],
            },
        ],
    )
    .unwrap();

    let routed = route_board(&board, &placement, &RouterConfig::astar()).unwrap();
    assert_eq!(routed.report.unrouted_nets, 0);
}

#[test]
fn invalid_kicad_mod_and_array_inputs_return_structured_errors_without_panicking() {
    assert!(parse_kicad_mod("").is_err());
    assert!(parse_kicad_mod("(not_a_footprint \"X\")").is_err());
    assert!(parse_kicad_mod("(footprint \"Unclosed\" (pad \"1\" smd rect").is_err());
    assert!(parse_kicad_mod("(footprint \"NoPads\" (layer \"F.Cu\"))").is_err());
    assert!(parse_kicad_mod(
        "(footprint \"BadSize\" (pad \"1\" smd rect (at 0 0) (size -1.0 0.5)))"
    )
    .is_err());
    assert!(parse_kicad_mod(
        "(footprint \"BadDrill\" (pad \"1\" thru_hole circle (at 0 0) (size 1.0 1.0)))"
    )
    .is_err());
    assert!(parse_kicad_mod(
        "(footprint \"DrillTooBig\" (pad \"1\" thru_hole circle (at 0 0) (size 1.0 1.0) (drill 1.2)))"
    )
    .is_err());
    assert!(parse_kicad_mod("(footprint \"BadQuote\" (descr \"unterminated))").is_err());

    assert!(sipm_array_footprint("", 2, 2, 3.2, 0.9, 0.9).is_err());
    assert!(sipm_array_footprint("ZeroRows", 0, 2, 3.2, 0.9, 0.9).is_err());
    assert!(sipm_array_footprint("HugePad", 2, 2, 3.2, 2.0, 0.9).is_err());
    assert!(sipm_array_footprint("NanPitch", 2, 2, f64::NAN, 0.9, 0.9).is_err());

    let empty = Footprint {
        name: String::new(),
        description: String::new(),
        tags: Vec::new(),
        layer: "F.Cu".to_string(),
        pads: Vec::new(),
        courtyard: None,
    };
    assert!(empty.issues().len() >= 2);
}
