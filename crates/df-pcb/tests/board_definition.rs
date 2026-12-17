use df_catalog::Catalog;
use df_pcb::{
    copper_mm_to_oz, copper_oz_to_mm, dielectric_between_copper, fine_pitch_design_rules,
    high_voltage_detector_rules, ipc2221_min_clearance_mm, is_stackup_symmetric,
    outline_to_ccw_polygon_mm, sipm_tia_carrier_board, stackup_layer_spans,
    standard_2layer_fr4_stackup, standard_4layer_fr4_stackup, standard_design_rules, Board,
    BoardCutout, BoardOutline, ConductorEnvironment, LayerKind, PcbBoardConfig, RuleKind,
    COPPER_MM_PER_OZ, PCB_BOARD_SCHEMA_VERSION,
};
use df_schema::pcb::polygon_signed_area_mm2;
use df_schema::ProjectFile;
use std::f64::consts::PI;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn standard_2layer_and_4layer_stackups_have_exact_z_spans_symmetry_and_effective_er() {
    let st2 = standard_2layer_fr4_stackup();
    assert!((st2.total_thickness_mm() - 1.60).abs() < 1e-12);
    assert_eq!(st2.copper_layer_count(), 2);
    assert!(is_stackup_symmetric(&st2, 1e-9));

    let spans2 = stackup_layer_spans(&st2);
    assert_eq!(spans2.len(), 5);
    assert!((spans2[4].z_bottom_mm - 0.0).abs() < 1e-12);
    assert!((spans2[0].z_top_mm - 1.60).abs() < 1e-12);
    // Contiguous z spans from bottom to top
    for i in 0..spans2.len() - 1 {
        assert!((spans2[i].z_bottom_mm - spans2[i + 1].z_top_mm).abs() < 1e-12);
    }
    assert_eq!(spans2[1].copper_index, Some(0)); // F.Cu
    assert_eq!(spans2[3].copper_index, Some(1)); // B.Cu
    assert!((spans2[1].z_bottom_mm - 1.55).abs() < 1e-12);
    assert!((spans2[3].z_top_mm - 0.05).abs() < 1e-12);

    let d01 = dielectric_between_copper(&st2, 0, 1).unwrap();
    assert!((d01.thickness_mm - 1.50).abs() < 1e-12);
    assert!((d01.effective_epsilon_r - 4.4).abs() < 1e-12);
    assert!((d01.weighted_loss_tangent.unwrap() - 0.020).abs() < 1e-12);

    let st4 = standard_4layer_fr4_stackup();
    assert!((st4.total_thickness_mm() - 1.60).abs() < 1e-12);
    assert_eq!(st4.copper_layer_count(), 4);
    assert!(is_stackup_symmetric(&st4, 1e-9));

    let d_l1_l2 = dielectric_between_copper(&st4, 0, 1).unwrap();
    assert!((d_l1_l2.thickness_mm - 0.200).abs() < 1e-12);
    assert!((d_l1_l2.effective_epsilon_r - 4.2).abs() < 1e-12);

    // Multi-ply dielectric L1 -> L3 (Prepreg 0.20 @ 4.2 + Core 1.03 @ 4.4):
    // series-capacitor harmonic mean: h_tot / (h1/er1 + h2/er2)
    let d_l1_l3 = dielectric_between_copper(&st4, 0, 2).unwrap();
    let expected_h = 0.200 + 1.030;
    let expected_er = expected_h / (0.200 / 4.2 + 1.030 / 4.4);
    assert!((d_l1_l3.thickness_mm - expected_h).abs() < 1e-12);
    assert!((d_l1_l3.effective_epsilon_r - expected_er).abs() < 1e-12);
    // Reversed index order gives identical dielectric span
    assert_eq!(dielectric_between_copper(&st4, 2, 0).unwrap(), d_l1_l3);

    // Copper weight conversions and invalid-input guards
    assert!((copper_oz_to_mm(1.0).unwrap() - COPPER_MM_PER_OZ).abs() < 1e-12);
    assert!((copper_mm_to_oz(0.070).unwrap() - 2.0).abs() < 1e-12);
    assert!(copper_oz_to_mm(0.0).is_err());
    assert!(copper_oz_to_mm(f64::NAN).is_err());
    assert!(copper_mm_to_oz(-0.035).is_err());
    assert!(dielectric_between_copper(&st4, 1, 1).is_err());
    assert!(dielectric_between_copper(&st4, 0, 9).is_err());
}

#[test]
fn asymmetric_stackup_and_internal_solder_mask_are_handled_correctly() {
    let mut asym = standard_4layer_fr4_stackup();
    // Make Prepreg1 thicker than Prepreg2 -> still valid, but asymmetric
    asym.layers[2].thickness_mm = 0.250;
    asym.layers[4].thickness_mm = 0.980;
    assert!(!is_stackup_symmetric(&asym, 1e-6));
    let b = Board::new(PcbBoardConfig {
        name: "Asym 4L".into(),
        stackup: asym,
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 30.0,
            height_mm: 30.0,
            corner_radius_mm: 0.0,
        },
        cutouts: vec![],
        design_rules: fine_pitch_design_rules(),
    });
    assert!(b.is_ok(), "{b:?}");
    assert!(!b.unwrap().is_stackup_symmetric());

    // Placing solder mask between copper layers is physically invalid
    let mut bad = standard_2layer_fr4_stackup();
    bad.layers[2].kind = LayerKind::SolderMask;
    let err = Board::new(PcbBoardConfig {
        name: "Bad Mask".into(),
        stackup: bad,
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 20.0,
            height_mm: 20.0,
            corner_radius_mm: 0.0,
        },
        cutouts: vec![],
        design_rules: standard_design_rules(),
    })
    .unwrap_err();
    assert!(err.iter().any(|e| e.message.contains("dielectric")));
    assert!(err.iter().any(|e| e.message.contains("outside")));
}

#[test]
fn rounded_rectangle_circular_and_concave_polygon_outlines_have_exact_geometry() {
    // 1. Rounded rectangle 35 x 25 mm, r = 2 mm, 4x M2.5 (d = 2.7 mm) holes
    let carrier = sipm_tia_carrier_board().unwrap();
    let expected_outer = 35.0 * 25.0 - (4.0 - PI) * 4.0;
    let expected_holes = 4.0 * PI * 1.35_f64.powi(2);
    let expected_perim = 2.0 * (35.0 + 25.0) - (8.0 - 2.0 * PI) * 2.0;
    assert!((carrier.outer_area_mm2() - expected_outer).abs() < 1e-10);
    assert!((carrier.net_area_mm2() - (expected_outer - expected_holes)).abs() < 1e-10);
    assert!((carrier.perimeter_mm() - expected_perim).abs() < 1e-10);
    assert_eq!(carrier.bounds_mm(), ([0.0, 0.0], [35.0, 25.0]));

    // Corner outside the fillet arc is outside the board; interior center is inside
    assert!(!carrier.contains_point([0.1, 0.1]));
    assert!(carrier.contains_point([17.5, 12.5]));
    // Inside mounting hole MH1 at (3.5, 3.5), d = 2.7 -> NOT solid board material
    assert!(!carrier.contains_point([3.5, 3.5]));
    // Point 1.0 mm away from MH1 rim at (3.5 + 1.35 + 1.0, 3.5) = (5.85, 3.5):
    // distance to MH1 rim = 1.0 mm, distance to bottom edge y=0 is 3.5 mm -> min edge dist = 1.0 mm
    assert!((carrier.distance_to_edge_mm([5.85, 3.5]) - 1.0).abs() < 1e-9);
    assert!(carrier.is_inside_copper_keepout([5.85, 3.5]));
    // Point 0.15 mm from bottom edge fails 0.30 mm edge_clearance_mm
    assert!(!carrier.is_inside_copper_keepout([17.5, 0.15]));
    let edge_v = carrier.check_copper_point([17.5, 0.35], 0.10, "det_in");
    assert_eq!(edge_v.len(), 1);
    assert_eq!(edge_v[0].kind, RuleKind::EdgeClearance);

    // Polygonized rounded rectangle is CCW and converges closely to exact area
    let poly = carrier.outline_polygon_mm(32);
    let poly_area = polygon_signed_area_mm2(&poly);
    assert!(poly_area > 0.0, "outline polygon must be CCW");
    assert!((poly_area - expected_outer).abs() / expected_outer < 1e-4);

    // 2. Full circular board: 20 x 20 mm with corner_radius = 10 mm
    let disk = Board::new(PcbBoardConfig {
        name: "PMT Circular Base".into(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [-10.0, -10.0],
            width_mm: 20.0,
            height_mm: 20.0,
            corner_radius_mm: 10.0,
        },
        cutouts: vec![],
        design_rules: standard_design_rules(),
    })
    .unwrap();
    assert!((disk.outer_area_mm2() - PI * 100.0).abs() < 1e-10);
    assert!((disk.perimeter_mm() - 2.0 * PI * 10.0).abs() < 1e-10);
    assert!((disk.distance_to_edge_mm([0.0, 0.0]) - 10.0).abs() < 1e-10);
    assert!((disk.distance_to_edge_mm([6.0, 0.0]) - 4.0).abs() < 1e-10);
    assert!(!disk.contains_point([8.0, 8.0])); // r = 11.31 > 10

    // 3. Concave L-shaped polygon given in CW order + internal rectangular slot
    let l_outline = BoardOutline::Polygon {
        points_mm: vec![
            [0.0, 0.0],
            [0.0, 30.0],
            [15.0, 30.0],
            [15.0, 15.0],
            [30.0, 15.0],
            [30.0, 0.0],
        ],
    };
    let l_board = Board::new(PcbBoardConfig {
        name: "L-Shaped Readout".into(),
        stackup: standard_2layer_fr4_stackup(),
        outline: l_outline.clone(),
        cutouts: vec![BoardCutout::Slot {
            id: "OPT_WIN".into(),
            origin_mm: [4.0, 4.0],
            width_mm: 4.0,
            height_mm: 4.0,
        }],
        design_rules: standard_design_rules(),
    })
    .unwrap();
    // L-shape area = 30*30 - 15*15 = 675 mm^2; minus 4x4 slot = 659 mm^2
    assert!((l_board.outer_area_mm2() - 675.0).abs() < 1e-10);
    assert!((l_board.net_area_mm2() - 659.0).abs() < 1e-10);
    assert!((l_board.perimeter_mm() - 120.0).abs() < 1e-10);
    assert!(l_board.contains_point([25.0, 5.0]));
    assert!(!l_board.contains_point([25.0, 25.0])); // concave notch
    assert!(!l_board.contains_point([6.0, 6.0])); // inside optical slot
    assert!(polygon_signed_area_mm2(&outline_to_ccw_polygon_mm(&l_outline, 8)) > 0.0);
}

#[test]
fn design_rules_net_classes_vias_and_ipc2221_clearances_are_enforced() {
    let board = sipm_tia_carrier_board().unwrap();

    // Net class resolution (case-insensitive)
    let hv = board.effective_rules_for_net("v_bias");
    assert_eq!(hv.class_name, "hv_bias");
    assert_eq!(hv.clearance_mm, 0.40);
    assert_eq!(hv.via_diameter_mm, 0.65);

    let def = board.effective_rules_for_net("CLK_AUX");
    assert_eq!(def.class_name, "default");
    assert_eq!(def.trace_width_mm, 0.25);
    assert_eq!(def.clearance_mm, 0.15);

    // Trace checks: 0.20 mm is allowed on default net (>= 0.15 min), rejected on power (>= 0.50)
    assert!(board.check_trace(0.20, 0.15, "CLK_AUX").is_empty());
    let pwr_v = board.check_trace(0.20, 0.15, "VCC");
    assert_eq!(pwr_v.len(), 2);
    assert!(pwr_v.iter().any(|v| v.kind == RuleKind::TraceWidth));
    assert!(pwr_v.iter().any(|v| v.kind == RuleKind::TraceClearance));

    // Via checks on 2-layer board
    assert!(board.check_via(0.30, 0.60, 0, 1, "CLK_AUX").is_empty());
    let bad_via = board.check_via(0.20, 0.35, 0, 1, "CLK_AUX");
    assert!(bad_via.iter().any(|v| v.kind == RuleKind::ViaDrill));
    assert!(bad_via.iter().any(|v| v.kind == RuleKind::ViaDiameter));
    assert!(bad_via.iter().any(|v| v.kind == RuleKind::ViaAnnularRing));

    // Blind/buried vias on 4-layer board: rejected when disabled, accepted when enabled
    let mut cfg4 = PcbBoardConfig {
        name: "4L Test".into(),
        stackup: standard_4layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 40.0,
            height_mm: 40.0,
            corner_radius_mm: 0.0,
        },
        cutouts: vec![],
        design_rules: fine_pitch_design_rules(),
    };
    let b4_no_blind = Board::new(cfg4.clone()).unwrap();
    let blind_v = b4_no_blind.check_via(0.20, 0.45, 0, 1, "SIG");
    assert_eq!(blind_v.len(), 1);
    assert_eq!(blind_v[0].kind, RuleKind::ViaLayerSpan);

    cfg4.design_rules.via.allow_blind_buried = true;
    let b4_blind = Board::new(cfg4).unwrap();
    assert!(b4_blind.check_via(0.20, 0.45, 0, 1, "SIG").is_empty());

    // IPC-2221B Table 6-1 checks
    let b4 = ConductorEnvironment::ExternalCoated;
    assert!((ipc2221_min_clearance_mm(40.7, b4).unwrap() - 0.13).abs() < 1e-12);
    assert!((ipc2221_min_clearance_mm(500.0, b4).unwrap() - 0.80).abs() < 1e-12);
    assert!((ipc2221_min_clearance_mm(1000.0, b4).unwrap() - 2.325).abs() < 1e-12);
    assert!(
        (ipc2221_min_clearance_mm(1000.0, ConductorEnvironment::Internal).unwrap() - 1.50).abs()
            < 1e-12
    );
    assert!(ipc2221_min_clearance_mm(-10.0, ConductorEnvironment::Internal).is_err());

    // SiPM carrier passes IPC-2221B B4 coated (60 V -> 0.13 mm <= 0.40 mm) but fails uncoated B2 (0.60 mm)
    assert!(board
        .check_voltage_clearances(ConductorEnvironment::ExternalCoated)
        .is_empty());
    let uncoated = board.check_voltage_clearances(ConductorEnvironment::ExternalUncoated);
    assert_eq!(uncoated.len(), 1);
    assert_eq!(uncoated[0].net, "hv_bias");
    assert_eq!(uncoated[0].kind, RuleKind::VoltageClearance);

    // High-voltage detector preset passes B4 coated at 1000 V
    let hv_board = Board::new(PcbBoardConfig {
        name: "CdTe HV Board".into(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 50.0,
            height_mm: 50.0,
            corner_radius_mm: 1.0,
        },
        cutouts: vec![],
        design_rules: high_voltage_detector_rules(),
    })
    .unwrap();
    assert!(hv_board
        .check_voltage_clearances(ConductorEnvironment::ExternalCoated)
        .is_empty());
}

#[test]
fn example_dfpcb_and_dfproj_files_load_validate_and_match_preset() {
    let root = repo_root();

    // 1. Standalone .dfpcb.json example
    let dfpcb_text =
        fs::read_to_string(root.join("examples/pcb/tia_2layer_board.dfpcb.json")).unwrap();
    let from_file = Board::from_file_json(&dfpcb_text).unwrap();
    let preset = sipm_tia_carrier_board().unwrap();
    assert_eq!(from_file, preset);
    assert_eq!(
        from_file.to_board_file().schema_version,
        PCB_BOARD_SCHEMA_VERSION
    );

    let summary = from_file.summary();
    assert_eq!(summary.copper_layers, 2);
    assert_eq!(summary.cutout_count, 4);
    assert_eq!(summary.net_class_count, 3);
    assert!(summary.is_symmetric);
    assert!((summary.total_thickness_mm - 1.60).abs() < 1e-12);
    assert!((summary.max_via_aspect_ratio_used - (1.60 / 0.30)).abs() < 1e-9);

    // Round-trip through pretty JSON
    let serialized = from_file.to_file_json_pretty().unwrap();
    assert_eq!(Board::from_file_json(&serialized).unwrap(), from_file);

    // 2. Full .dfproj.json project example with embedded "pcb" block
    let dfproj_text = fs::read_to_string(root.join("examples/pcb_tia_board.dfproj.json")).unwrap();
    let proj: ProjectFile = serde_json::from_str(&dfproj_text).unwrap();
    let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
    let (_, issues) = catalog.validate_project(&proj);
    assert!(issues.is_empty(), "{issues:?}");

    let from_proj = Board::from_project(&proj).unwrap();
    assert_eq!(from_proj, from_file);

    // A project without a pcb block returns a clean DfError (no panic)
    let plain_text = fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
    let plain_proj: ProjectFile = serde_json::from_str(&plain_text).unwrap();
    let err = Board::from_project(&plain_proj).unwrap_err();
    assert_eq!(err[0].path.as_deref(), Some("pcb"));
}

#[test]
fn hostile_and_malformed_board_inputs_never_panic() {
    for bad in [
        "",
        "{",
        "[]",
        "null",
        r#"{"schema_version":"wrong/v9","board":{}}"#,
        r#"{"name":"x","stackup":{"layers":[]},"outline":{"kind":"rectangle","width_mm":10,"height_mm":10}}"#,
    ] {
        assert!(Board::from_json(bad).is_err(), "{bad}");
        assert!(Board::from_file_json(bad).is_err(), "{bad}");
    }

    let board = sipm_tia_carrier_board().unwrap();
    assert!(!board.contains_point([f64::NAN, 5.0]));
    assert!(!board.contains_point([f64::INFINITY, 5.0]));
    assert_eq!(board.distance_to_edge_mm([f64::NAN, 0.0]), 0.0);
    assert!(!board
        .check_trace(f64::NAN, f64::NEG_INFINITY, "det_in")
        .is_empty());
    assert!(!board.check_via(f64::NAN, -1.0, 0, 99, "det_in").is_empty());
    assert!(!board
        .check_copper_point([f64::NAN, 0.0], -0.1, "det_in")
        .is_empty());
}
