use df_pcb::{
    deliberate_faulty_board_fixture, route_board, run_drc, sipm_tia_carrier_board,
    sipm_tia_carrier_placement_template, small_2layer_crossing_benchmark,
    standard_2layer_fr4_stackup, standard_4layer_fr4_stackup, standard_design_rules, Board,
    BoardCutout, BoardOutline, BoardSide, ComponentFootprint, ConductorEnvironment, DrcCategory,
    DrcConfig, DrcNetConnectivity, DrcReport, DrcSeverity, DrcViolationKind, PcbBoardConfig,
    PinOffset, PlacedComponent, Placement, PlacementNet, RoutedBoard, RouterConfig,
    RoutingAlgorithm, RoutingReport, TraceSegment, Via, PCB_DRC_SCHEMA_VERSION,
};
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn single_pin_fp() -> ComponentFootprint {
    ComponentFootprint {
        package: "TP-1".to_string(),
        width_mm: 1.0,
        height_mm: 1.0,
        pins: vec![PinOffset {
            name: "1".to_string(),
            offset_mm: [0.0, 0.0],
        }],
    }
}

fn rect_2layer_board(name: &str, width_mm: f64, height_mm: f64) -> Board {
    Board::new(PcbBoardConfig {
        name: name.to_string(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm,
            height_mm,
            corner_radius_mm: 0.0,
        },
        cutouts: Vec::new(),
        design_rules: standard_design_rules(),
    })
    .unwrap()
}

fn empty_routed(board_name: &str, traces: Vec<TraceSegment>, vias: Vec<Via>) -> RoutedBoard {
    let total_len: f64 = traces.iter().map(TraceSegment::length_mm).sum();
    let total_segments = traces.len();
    let total_vias = vias.len();
    RoutedBoard {
        board_name: board_name.to_string(),
        pad_radius_mm: 0.25,
        traces,
        vias,
        report: RoutingReport {
            algorithm: RoutingAlgorithm::AStar,
            grid_pitch_mm: 0.25,
            grid_cols: 80,
            grid_rows: 60,
            routable_layers: vec![0, 1],
            total_nets: 0,
            routed_nets: 0,
            unrouted_nets: 0,
            total_connections: 0,
            routed_connections: 0,
            unrouted_connections: 0,
            completion_ratio: 1.0,
            total_trace_length_mm: total_len,
            total_segments,
            total_vias,
            ripup_passes_used: 0,
            total_nodes_expanded: 0,
            nets: Vec::new(),
        },
    }
}

#[test]
fn clean_routed_boards_pass_drc_with_zero_errors_and_warnings() {
    let (board, placement) = small_2layer_crossing_benchmark().unwrap();
    for cfg in [RouterConfig::astar(), RouterConfig::lee()] {
        let routed = route_board(&board, &placement, &cfg).unwrap();
        assert!(routed.report.is_complete());

        let report = run_drc(&board, &placement, &routed, &DrcConfig::default()).unwrap();
        assert!(
            report.passed() && report.is_clean(),
            "{:?} unexpected DRC findings: {:?}",
            cfg.algorithm,
            report.violations
        );
        assert_eq!(report.summary.error_count, 0);
        assert_eq!(report.summary.warning_count, 0);
        assert_eq!(report.summary.total_nets, 6);
        assert_eq!(report.summary.connected_nets, 6);
        assert_eq!(report.summary.open_nets, 0);
        assert_eq!(report.summary.unconnected_nets, 0);
        assert!(report.summary.min_observed_clearance_mm.unwrap() >= 0.15 - 1e-6);
        assert!(report.summary.min_observed_trace_width_mm.unwrap() >= 0.25 - 1e-6);
        assert!(report.summary.min_observed_edge_clearance_mm.unwrap() >= 0.30 - 1e-6);
        assert!(report.summary.min_observed_cutout_clearance_mm.unwrap() >= 0.30 - 1e-6);
    }

    // LYSO SiPM + Fast TIA 2-layer carrier board routed with net-class rules.
    let tia_board = sipm_tia_carrier_board().unwrap();
    let tia_place = sipm_tia_carrier_placement_template().unwrap();
    let tia_routed = route_board(&tia_board, &tia_place, &RouterConfig::astar()).unwrap();
    assert!(tia_routed.report.is_complete());

    let coated_report =
        run_drc(&tia_board, &tia_place, &tia_routed, &DrcConfig::default()).unwrap();
    assert!(
        coated_report.is_clean(),
        "SiPM TIA carrier DRC findings: {:?}",
        coated_report.violations
    );
    assert_eq!(coated_report.summary.total_nets, 7);
    assert_eq!(coated_report.summary.connected_nets, 7);

    // Under IPC-2221B ExternalUncoated (B2), 60 V requires 0.60 mm > hv_bias 0.40 mm.
    let uncoated_cfg = DrcConfig {
        voltage_environment: ConductorEnvironment::ExternalUncoated,
        ..DrcConfig::default()
    };
    let uncoated_report = run_drc(&tia_board, &tia_place, &tia_routed, &uncoated_cfg).unwrap();
    assert!(!uncoated_report.passed());
    assert!(uncoated_report
        .violations_by_kind(DrcViolationKind::VoltageClearance)
        .iter()
        .any(|v| v.net == "hv_bias" && (v.required_value - 0.60).abs() < 1e-6));
}

#[test]
fn deliberate_faulty_board_fixture_detects_all_16_injected_faults_and_matches_example_files() {
    let fx = deliberate_faulty_board_fixture().unwrap();
    assert_eq!(fx.injected_faults.len(), 16);

    // Verify standalone example JSON files match the in-code fixture.
    let root = repo_root();
    let board_json =
        fs::read_to_string(root.join("examples/pcb/drc_faulty_board.dfpcb.json")).unwrap();
    let place_json =
        fs::read_to_string(root.join("examples/pcb/drc_faulty_placement.dfplace.json")).unwrap();
    let route_json =
        fs::read_to_string(root.join("examples/pcb/drc_faulty_routing.dfroute.json")).unwrap();

    let file_board = Board::from_file_json(&board_json).unwrap();
    let file_place = Placement::from_file_json(&place_json).unwrap();
    let file_route = RoutedBoard::from_file_json(&route_json).unwrap();

    assert_eq!(file_board, fx.board);
    assert_eq!(file_place, fx.placement);
    assert_eq!(file_route.traces, fx.routed.traces);
    assert_eq!(file_route.vias, fx.routed.vias);

    let report = run_drc(&fx.board, &fx.placement, &fx.routed, &DrcConfig::default()).unwrap();
    let file_report =
        run_drc(&file_board, &file_place, &file_route, &DrcConfig::default()).unwrap();
    assert_eq!(report, file_report);

    assert!(!report.passed());
    assert!(!report.is_clean());
    assert_eq!(report.summary.placement_violations, 0);
    assert_eq!(report.summary.warning_count, 1);
    assert_eq!(report.summary.copper_hygiene_warnings, 1);
    assert_eq!(report.summary.short_circuit_violations, 1);
    assert_eq!(report.summary.open_circuit_violations, 1);
    assert_eq!(report.summary.unconnected_net_violations, 1);
    assert_eq!(report.summary.trace_width_violations, 2);
    assert_eq!(report.summary.manufacturing_violations, 5);

    // Every single one of the 16 injected faults must be reported with matching severity, net,
    // and non-empty English + Turkish remediation recommendations.
    for fault in &fx.injected_faults {
        let matched: Vec<_> = report
            .violations
            .iter()
            .filter(|v| {
                v.kind == fault.expected_kind
                    && v.severity == fault.expected_severity
                    && (v.net.eq_ignore_ascii_case(&fault.net)
                        || v.other_net
                            .as_deref()
                            .is_some_and(|o| o.eq_ignore_ascii_case(&fault.net)))
            })
            .collect();
        assert!(
            !matched.is_empty(),
            "missing injected fault {} ({:?} on '{}'): {:?}",
            fault.id,
            fault.expected_kind,
            fault.net,
            report.violations
        );
        for v in matched {
            assert!(!v.code.is_empty());
            assert!(!v.message.is_empty());
            assert!(!v.recommendation.is_empty());
            assert!(!v.recommendation_tr.is_empty());
        }
    }

    // Verify exact analytical measurements on key findings.
    let w_min = &report.violations_by_kind(DrcViolationKind::TraceWidthMin)[0];
    assert!((w_min.actual_value - 0.08).abs() < 1e-6);
    assert!((w_min.required_value - 0.15).abs() < 1e-6);

    let w_max = &report.violations_by_kind(DrcViolationKind::TraceWidthMax)[0];
    assert!((w_max.actual_value - 1.25).abs() < 1e-6);
    assert!((w_max.required_value - 1.00).abs() < 1e-6);

    let clr_tt = &report.violations_by_kind(DrcViolationKind::TraceToTraceClearance)[0];
    assert!((clr_tt.actual_value - 0.06).abs() < 1e-6);
    assert!((clr_tt.required_value - 0.15).abs() < 1e-6);

    let short_v = &report.violations_by_kind(DrcViolationKind::ShortCircuit)[0];
    assert!((short_v.position_mm[0] - 7.0).abs() < 1e-6);
    assert!((short_v.position_mm[1] - 14.0).abs() < 1e-6);
    assert!((short_v.actual_value + 0.25).abs() < 1e-6);
    assert_eq!(short_v.layer, Some(0));
    assert_eq!(short_v.layer_name.as_deref(), Some("F.Cu"));

    let open_v = &report.violations_by_kind(DrcViolationKind::OpenCircuit)[0];
    assert_eq!(open_v.net, "NET_OPEN");
    assert!((open_v.actual_value - 2.0).abs() < 1e-9);
    let sec_open = open_v.secondary_position_mm.unwrap();
    let open_gap = (open_v.position_mm[0] - sec_open[0]).hypot(open_v.position_mm[1] - sec_open[1]);
    assert!((open_gap - 1.50).abs() < 1e-6, "open break gap {open_gap}");

    let unconn_v = &report.violations_by_kind(DrcViolationKind::UnconnectedNet)[0];
    assert_eq!(unconn_v.net, "NET_UNCONN");
    assert!(unconn_v.actual_value.abs() < 1e-9);
    assert!((unconn_v.required_value - 1.0).abs() < 1e-9);
    let sec_unconn = unconn_v.secondary_position_mm.unwrap();
    let unconn_gap =
        (unconn_v.position_mm[0] - sec_unconn[0]).hypot(unconn_v.position_mm[1] - sec_unconn[1]);
    assert!((unconn_gap - 8.0).abs() < 1e-6);

    let hole_v = &report.violations_by_kind(DrcViolationKind::CutoutClearance)[0];
    assert!((hole_v.actual_value - 0.075).abs() < 1e-6);
    assert!((hole_v.required_value - 0.30).abs() < 1e-6);
    assert!((hole_v.position_mm[0] - 16.0).abs() < 1e-6);
    assert!((hole_v.position_mm[1] - 16.6).abs() < 1e-6);

    let edge_v = &report.violations_by_kind(DrcViolationKind::EdgeClearance)[0];
    assert!((edge_v.actual_value - 0.125).abs() < 1e-6);
    assert!((edge_v.required_value - 0.30).abs() < 1e-6);

    let pad_v = &report.violations_by_kind(DrcViolationKind::PadToPadClearance)[0];
    assert!((pad_v.actual_value - 0.05).abs() < 1e-6);
    assert!((pad_v.required_value - 0.20).abs() < 1e-6);

    let volt_v = &report.violations_by_kind(DrcViolationKind::VoltageClearance)[0];
    assert_eq!(volt_v.net, "hv_bias");
    assert!((volt_v.actual_value - 0.20).abs() < 1e-6);
    assert!((volt_v.required_value - 0.40).abs() < 1e-6);

    let vip_v = &report.violations_by_kind(DrcViolationKind::ViaInPad)[0];
    assert_eq!(vip_v.refdes.as_deref(), Some("TP_V1"));

    let float_v = &report.violations_by_kind(DrcViolationKind::FloatingCopper)[0];
    assert_eq!(float_v.severity, DrcSeverity::Warning);
    assert_eq!(float_v.net, "ORPHAN_NET");
    assert_eq!(float_v.layer, Some(1));
    assert_eq!(float_v.layer_name.as_deref(), Some("B.Cu"));

    // Verify per-net connectivity table statuses.
    let net_status = |name: &str| {
        report
            .nets
            .iter()
            .find(|n| n.name == name)
            .unwrap_or_else(|| panic!("missing net status '{name}'"))
            .status
    };
    assert_eq!(net_status("NET_OPEN"), DrcNetConnectivity::OpenCircuit);
    assert_eq!(net_status("NET_UNCONN"), DrcNetConnectivity::Unconnected);
    assert_eq!(net_status("NET_WIDTH"), DrcNetConnectivity::Connected);
    assert_eq!(net_status("NET_BAD_VIA"), DrcNetConnectivity::Connected);
    assert_eq!(net_status("HV_LINE"), DrcNetConnectivity::SinglePin);
}

#[test]
fn isolated_copper_pairs_vias_and_layer_spans_are_classified_accurately() {
    let board = rect_2layer_board("Pairwise 24x16", 24.0, 16.0);
    let fp = single_pin_fp();
    let placement = Placement::new(
        vec![
            PlacedComponent {
                refdes: "A1".into(),
                position_mm: [4.0, 4.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "A2".into(),
                position_mm: [18.0, 4.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "B1".into(),
                position_mm: [4.0, 12.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "B2".into(),
                position_mm: [18.0, 12.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
        ],
        vec![
            PlacementNet {
                name: "NET_A".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("A1".into(), "1".into()), ("A2".into(), "1".into())],
            },
            PlacementNet {
                name: "NET_B".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("B1".into(), "1".into()), ("B2".into(), "1".into())],
            },
        ],
    )
    .unwrap();

    // 1. Trace-to-via clearance (gap = 0.50 - (0.125 + 0.30) = 0.075 mm < 0.15 mm).
    let r_tv = empty_routed(
        "TV",
        vec![
            TraceSegment {
                net: "NET_A".into(),
                layer: 0,
                start_mm: [4.0, 4.0],
                end_mm: [18.0, 4.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 0,
                start_mm: [4.0, 12.0],
                end_mm: [10.0, 4.5],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 1,
                start_mm: [10.0, 4.5],
                end_mm: [18.0, 12.0],
                width_mm: 0.25,
            },
        ],
        vec![
            Via {
                net: "NET_B".into(),
                position_mm: [10.0, 4.5],
                drill_mm: 0.30,
                diameter_mm: 0.60,
                from_layer: 0,
                to_layer: 1,
            },
            Via {
                net: "NET_B".into(),
                position_mm: [16.0, 12.0],
                drill_mm: 0.30,
                diameter_mm: 0.60,
                from_layer: 0,
                to_layer: 1,
            },
        ],
    );
    let rep_tv = run_drc(&board, &placement, &r_tv, &DrcConfig::default()).unwrap();
    let tv_viols = rep_tv.violations_by_kind(DrcViolationKind::TraceToViaClearance);
    assert_eq!(tv_viols.len(), 1);
    assert!((tv_viols[0].actual_value - 0.075).abs() < 1e-6);

    // 2. Via-to-via clearance (dist = 0.68 mm, diameters 0.60+0.60 -> gap = 0.08 mm < 0.15 mm).
    let r_vv = empty_routed(
        "VV",
        vec![
            TraceSegment {
                net: "NET_A".into(),
                layer: 0,
                start_mm: [4.0, 4.0],
                end_mm: [10.0, 8.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_A".into(),
                layer: 0,
                start_mm: [10.0, 8.0],
                end_mm: [18.0, 4.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 0,
                start_mm: [4.0, 12.0],
                end_mm: [10.0, 8.68],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 0,
                start_mm: [10.0, 8.68],
                end_mm: [18.0, 12.0],
                width_mm: 0.25,
            },
        ],
        vec![
            Via {
                net: "NET_A".into(),
                position_mm: [10.0, 8.0],
                drill_mm: 0.30,
                diameter_mm: 0.60,
                from_layer: 0,
                to_layer: 1,
            },
            Via {
                net: "NET_B".into(),
                position_mm: [10.0, 8.68],
                drill_mm: 0.30,
                diameter_mm: 0.60,
                from_layer: 0,
                to_layer: 1,
            },
        ],
    );
    let rep_vv = run_drc(&board, &placement, &r_vv, &DrcConfig::default()).unwrap();
    let vv_viols = rep_vv.violations_by_kind(DrcViolationKind::ViaToViaClearance);
    assert_eq!(vv_viols.len(), 1);
    assert!((vv_viols[0].actual_value - 0.08).abs() < 1e-6);

    // 3. Trace-to-pad clearance and Via-to-pad clearance against foreign pad A1 [4.0, 4.0].
    let r_tp_vp = empty_routed(
        "TP_VP",
        vec![
            TraceSegment {
                net: "NET_A".into(),
                layer: 0,
                start_mm: [4.0, 4.0],
                end_mm: [18.0, 4.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 0,
                start_mm: [4.0, 12.0],
                end_mm: [4.0, 4.45], // gap to A1 pad = 0.45 - (0.125 + 0.25) = 0.075 mm
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 0,
                start_mm: [4.0, 12.0],
                end_mm: [18.0, 12.0],
                width_mm: 0.25,
            },
        ],
        vec![Via {
            net: "NET_B".into(),
            position_mm: [18.0, 4.62], // gap to A2 pad = 0.62 - (0.30 + 0.25) = 0.07 mm
            drill_mm: 0.30,
            diameter_mm: 0.60,
            from_layer: 0,
            to_layer: 1,
        }],
    );
    let rep_tp_vp = run_drc(&board, &placement, &r_tp_vp, &DrcConfig::default()).unwrap();
    assert!(!rep_tp_vp
        .violations_by_kind(DrcViolationKind::TraceToPadClearance)
        .is_empty());
    assert!(!rep_tp_vp
        .violations_by_kind(DrcViolationKind::ViaToPadClearance)
        .is_empty());

    // 4. 4-layer blind vias: forbidden when allow_blind_buried=false; non-overlapping spans legal
    //    when allow_blind_buried=true.
    let mut rules_4l_no_blind = standard_design_rules();
    rules_4l_no_blind.via.allow_blind_buried = false;
    let board_4l_no_blind = Board::new(PcbBoardConfig {
        name: "4L No Blind".into(),
        stackup: standard_4layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 24.0,
            height_mm: 16.0,
            corner_radius_mm: 0.0,
        },
        cutouts: Vec::new(),
        design_rules: rules_4l_no_blind.clone(),
    })
    .unwrap();
    let mut rules_4l_blind = rules_4l_no_blind;
    rules_4l_blind.via.allow_blind_buried = true;
    let board_4l_blind = Board::new(PcbBoardConfig {
        name: "4L Blind".into(),
        stackup: standard_4layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 24.0,
            height_mm: 16.0,
            corner_radius_mm: 0.0,
        },
        cutouts: Vec::new(),
        design_rules: rules_4l_blind,
    })
    .unwrap();

    let blind_routed = empty_routed(
        "4L Blind",
        vec![
            TraceSegment {
                net: "NET_A".into(),
                layer: 0,
                start_mm: [4.0, 4.0],
                end_mm: [18.0, 4.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_A".into(),
                layer: 0,
                start_mm: [11.0, 4.0],
                end_mm: [11.0, 8.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 0,
                start_mm: [4.0, 12.0],
                end_mm: [18.0, 12.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "NET_B".into(),
                layer: 3,
                start_mm: [11.0, 8.0],
                end_mm: [14.0, 8.0],
                width_mm: 0.25,
            },
        ],
        vec![
            Via {
                net: "NET_A".into(),
                position_mm: [11.0, 8.0],
                drill_mm: 0.30,
                diameter_mm: 0.60,
                from_layer: 0,
                to_layer: 1,
            },
            Via {
                net: "NET_B".into(),
                position_mm: [11.0, 8.0],
                drill_mm: 0.30,
                diameter_mm: 0.60,
                from_layer: 2,
                to_layer: 3,
            },
        ],
    );
    let rep_no_blind = run_drc(
        &board_4l_no_blind,
        &placement,
        &blind_routed,
        &DrcConfig::default(),
    )
    .unwrap();
    assert_eq!(
        rep_no_blind
            .violations_by_kind(DrcViolationKind::ViaLayerSpan)
            .len(),
        2
    );

    let rep_blind = run_drc(
        &board_4l_blind,
        &placement,
        &blind_routed,
        &DrcConfig {
            check_floating_copper: false,
            ..DrcConfig::default()
        },
    )
    .unwrap();
    assert!(
        rep_blind.passed(),
        "non-overlapping blind vias 0..=1 and 2..=3 must not short: {:?}",
        rep_blind.violations
    );

    // 5. Opposite-side pads at the same XY do not short, whereas same-side overlapping pads short.
    let opp_place = Placement::new(
        vec![
            PlacedComponent {
                refdes: "TOP_P".into(),
                position_mm: [10.0, 8.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "BOT_P".into(),
                position_mm: [10.0, 8.0],
                rotation_deg: 0.0,
                side: BoardSide::Bottom,
                locked: true,
                footprint: fp,
            },
        ],
        vec![
            PlacementNet {
                name: "N1".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("TOP_P".into(), "1".into())],
            },
            PlacementNet {
                name: "N2".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("BOT_P".into(), "1".into())],
            },
        ],
    )
    .unwrap();
    let rep_opp = run_drc(
        &board,
        &opp_place,
        &empty_routed("Opp", vec![], vec![]),
        &DrcConfig::default(),
    )
    .unwrap();
    assert!(rep_opp.is_clean(), "{:?}", rep_opp.violations);
}

#[test]
fn connectivity_distinguishes_open_unconnected_excluded_and_floating_island() {
    let board = rect_2layer_board("Connectivity 24x16", 24.0, 16.0);
    let fp = single_pin_fp();
    let placement = Placement::new(
        vec![
            PlacedComponent {
                refdes: "G1".into(),
                position_mm: [4.0, 4.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "G2".into(),
                position_mm: [12.0, 4.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "S1".into(),
                position_mm: [4.0, 10.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "S2".into(),
                position_mm: [12.0, 10.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp,
            },
        ],
        vec![
            PlacementNet {
                name: "GND".into(),
                is_ground: true,
                weight: 1.0,
                pins: vec![("G1".into(), "1".into()), ("G2".into(), "1".into())],
            },
            PlacementNet {
                name: "SIG".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("S1".into(), "1".into()), ("S2".into(), "1".into())],
            },
        ],
    )
    .unwrap();

    // SIG connected + a floating same-net copper island on B.Cu; GND unrouted.
    let routed = empty_routed(
        "Conn",
        vec![
            TraceSegment {
                net: "SIG".into(),
                layer: 0,
                start_mm: [4.0, 10.0],
                end_mm: [12.0, 10.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "SIG".into(),
                layer: 1,
                start_mm: [16.0, 10.0],
                end_mm: [20.0, 10.0],
                width_mm: 0.25,
            },
        ],
        Vec::new(),
    );

    // Default config: GND is UnconnectedNet, SIG has FloatingCopper warning.
    let rep_default = run_drc(&board, &placement, &routed, &DrcConfig::default()).unwrap();
    assert!(!rep_default.passed());
    assert_eq!(
        rep_default
            .violations_by_kind(DrcViolationKind::UnconnectedNet)
            .len(),
        1
    );
    assert_eq!(
        rep_default
            .violations_by_kind(DrcViolationKind::FloatingCopper)
            .len(),
        1
    );

    // Exclude ground: passes with 0 errors and 1 warning (floating island).
    let rep_no_gnd = run_drc(
        &board,
        &placement,
        &routed,
        &DrcConfig {
            exclude_ground: true,
            ..DrcConfig::default()
        },
    )
    .unwrap();
    assert!(rep_no_gnd.passed());
    assert!(!rep_no_gnd.is_clean());
    assert_eq!(rep_no_gnd.summary.excluded_nets, 1);
    assert_eq!(rep_no_gnd.summary.warning_count, 1);

    // Even with exclude_ground = true, a SIG trace shorting into a GND pad MUST still fail!
    let mut shorted = routed.clone();
    shorted.traces.push(TraceSegment {
        net: "SIG".into(),
        layer: 0,
        start_mm: [4.0, 10.0],
        end_mm: [4.0, 4.0], // hits G1 (GND) pad!
        width_mm: 0.25,
    });
    let rep_short = run_drc(
        &board,
        &placement,
        &shorted,
        &DrcConfig {
            exclude_ground: true,
            ..DrcConfig::default()
        },
    )
    .unwrap();
    assert!(!rep_short.passed());
    assert!(!rep_short
        .violations_by_kind(DrcViolationKind::ShortCircuit)
        .is_empty());
}

#[test]
fn concave_polygon_outline_cutouts_and_placement_violations_are_detected() {
    let board = Board::new(PcbBoardConfig {
        name: "Concave L + Cutouts".into(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Polygon {
            points_mm: vec![
                [0.0, 0.0],
                [26.0, 0.0],
                [26.0, 13.0],
                [13.0, 13.0],
                [13.0, 26.0],
                [0.0, 26.0],
            ],
        },
        cutouts: vec![
            BoardCutout::Slot {
                id: "SLOT_A".into(),
                origin_mm: [4.0, 4.0],
                width_mm: 4.0,
                height_mm: 3.0,
            },
            BoardCutout::Polygon {
                id: "TRI_B".into(),
                points_mm: vec![[18.0, 3.0], [22.0, 3.0], [20.0, 7.0]],
            },
        ],
        design_rules: standard_design_rules(),
    })
    .unwrap();

    let fp = single_pin_fp();
    let placement = Placement::new(
        vec![
            PlacedComponent {
                refdes: "P1".into(),
                position_mm: [10.0, 20.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "P2".into(),
                position_mm: [20.0, 10.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            // Intentionally overlapping component near P1 (dist = 0.8 mm < 1.0 + 0.5 mm).
            PlacedComponent {
                refdes: "P_OVERLAP".into(),
                position_mm: [10.8, 20.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp,
            },
        ],
        vec![PlacementNet {
            name: "L_NET".into(),
            is_ground: false,
            weight: 1.0,
            pins: vec![("P1".into(), "1".into()), ("P2".into(), "1".into())],
        }],
    )
    .unwrap();

    // Direct diagonal [10,20]->[20,10] cuts outside the concave L-shape corner (13,13),
    // and two extra traces cut through SLOT_A and TRI_B.
    let routed = empty_routed(
        "Concave",
        vec![
            TraceSegment {
                net: "L_NET".into(),
                layer: 0,
                start_mm: [10.0, 20.0],
                end_mm: [20.0, 10.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "L_NET".into(),
                layer: 0,
                start_mm: [2.0, 5.5],
                end_mm: [10.0, 5.5],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "L_NET".into(),
                layer: 0,
                start_mm: [16.0, 4.5],
                end_mm: [24.0, 4.5],
                width_mm: 0.25,
            },
        ],
        Vec::new(),
    );

    let rep = run_drc(&board, &placement, &routed, &DrcConfig::default()).unwrap();
    assert!(!rep.passed());
    assert!(!rep
        .violations_by_kind(DrcViolationKind::EdgeClearance)
        .is_empty());
    assert!(
        rep.violations_by_kind(DrcViolationKind::CutoutClearance)
            .len()
            >= 2
    );
    assert!(!rep
        .violations_by_category(DrcCategory::Placement)
        .is_empty());

    // Placement overlap findings must also be invariant to component input ordering.
    let mut rev_place = placement.clone();
    rev_place.components.reverse();
    let rep_rev = run_drc(&board, &rev_place, &routed, &DrcConfig::default()).unwrap();
    assert_eq!(rep, rep_rev);

    // Disabling placement checks omits courtyard overlap findings.
    let rep_no_place = run_drc(
        &board,
        &placement,
        &routed,
        &DrcConfig {
            check_placement: false,
            ..DrcConfig::default()
        },
    )
    .unwrap();
    assert!(rep_no_place
        .violations_by_category(DrcCategory::Placement)
        .is_empty());
}

#[test]
fn report_is_deterministic_roundtrips_json_and_renders_turkish_and_english_markdown() {
    let fx = deliberate_faulty_board_fixture().unwrap();
    let rep1 = run_drc(&fx.board, &fx.placement, &fx.routed, &DrcConfig::default()).unwrap();

    // Permute all input slices and verify exact report equality.
    let mut perm_place = fx.placement.clone();
    perm_place.components.reverse();
    perm_place.nets.reverse();
    for n in &mut perm_place.nets {
        n.pins.reverse();
    }
    let mut perm_route = fx.routed.clone();
    perm_route.traces.reverse();
    perm_route.vias.reverse();

    let rep2 = run_drc(&fx.board, &perm_place, &perm_route, &DrcConfig::default()).unwrap();
    assert_eq!(rep1, rep2, "DRC report must be invariant to input ordering");

    // Standalone .dfdrc.json round-trip.
    assert_eq!(rep1.to_report_file().schema_version, PCB_DRC_SCHEMA_VERSION);
    let json = rep1.to_file_json_pretty().unwrap();
    let back = DrcReport::from_file_json(&json).unwrap();
    assert_eq!(back, rep1);

    // Turkish and English Markdown report verification (faulty board).
    let md_tr = rep1.to_markdown_tr();
    for needle in [
        "PCB DRC Raporu",
        "KALDI (HATA VAR)",
        "Kısa devre",
        "Açık devre",
        "Bağlanmamış net",
        "Önerilen çözüm:",
        "DRC-SHORT",
        "DRC-OPEN",
        "DRC-UNCONN",
        "DRC-CLR-TT",
        "DRC-WIDTH-MIN",
        "DRC-IPC2221",
        "DRC-FLOAT",
    ] {
        assert!(md_tr.contains(needle), "Turkish report missing '{needle}'");
    }

    let md_en = rep1.to_markdown_en();
    for needle in ["PCB DRC Report", "FAIL", "Recommendation:", "DRC-SHORT"] {
        assert!(md_en.contains(needle), "English report missing '{needle}'");
    }

    // Clean board Markdown status badge.
    let (clean_b, clean_p) = small_2layer_crossing_benchmark().unwrap();
    let clean_r = route_board(&clean_b, &clean_p, &RouterConfig::astar()).unwrap();
    let clean_rep = run_drc(&clean_b, &clean_p, &clean_r, &DrcConfig::default()).unwrap();
    assert!(clean_rep.to_markdown_tr().contains("GEÇTİ (TEMİZ)"));
    assert!(clean_rep.to_markdown_en().contains("PASS (CLEAN)"));
}

#[test]
fn hostile_and_malformed_drc_inputs_never_panic() {
    let board = rect_2layer_board("Hostile 20x15", 20.0, 15.0);
    let empty_place = Placement::new(vec![], vec![]).unwrap();
    let empty_route = empty_routed("Empty", vec![], vec![]);

    // Empty board passes cleanly.
    let rep_empty = run_drc(&board, &empty_place, &empty_route, &DrcConfig::default()).unwrap();
    assert!(rep_empty.is_clean());

    // Invalid DrcConfig values return structured errors.
    for bad_cfg in [
        DrcConfig {
            component_clearance_mm: -0.1,
            ..DrcConfig::default()
        },
        DrcConfig {
            component_clearance_mm: f64::NAN,
            ..DrcConfig::default()
        },
        DrcConfig {
            connection_tol_mm: -1e-4,
            ..DrcConfig::default()
        },
        DrcConfig {
            connection_tol_mm: 5.0,
            ..DrcConfig::default()
        },
        DrcConfig {
            connection_tol_mm: f64::INFINITY,
            ..DrcConfig::default()
        },
    ] {
        assert!(
            run_drc(&board, &empty_place, &empty_route, &bad_cfg).is_err(),
            "{bad_cfg:?}"
        );
    }

    // Hostile non-finite / out-of-range routed geometry returns InvalidGeometry violations and
    // still serializes cleanly to JSON (no NaN/Inf leak).
    let mut hostile_route = empty_routed(
        "Hostile",
        vec![
            TraceSegment {
                net: "BAD".into(),
                layer: 0,
                start_mm: [f64::NAN, 2.0],
                end_mm: [5.0, 2.0],
                width_mm: 0.25,
            },
            TraceSegment {
                net: "BAD".into(),
                layer: 99,
                start_mm: [2.0, 2.0],
                end_mm: [5.0, 2.0],
                width_mm: -0.5,
            },
        ],
        vec![Via {
            net: "BAD".into(),
            position_mm: [f64::INFINITY, 2.0],
            drill_mm: -0.1,
            diameter_mm: f64::NAN,
            from_layer: 0,
            to_layer: 10,
        }],
    );
    hostile_route.pad_radius_mm = -0.5;

    let rep_hostile = run_drc(&board, &empty_place, &hostile_route, &DrcConfig::default()).unwrap();
    assert!(!rep_hostile.passed());
    assert!(
        rep_hostile
            .violations_by_kind(DrcViolationKind::InvalidGeometry)
            .len()
            >= 4
    );
    let hostile_json = rep_hostile.to_file_json_pretty().unwrap();
    let hostile_back = DrcReport::from_file_json(&hostile_json).unwrap();
    assert_eq!(hostile_back, rep_hostile);

    // Malformed .dfdrc.json strings never panic.
    for bad in [
        "",
        "{",
        "null",
        "[]",
        r#"{"schema_version":"wrong/v9","report":{}}"#,
        r#"{"schema_version":"detforge.studio.pcb-drc/v1","report":{"copper_layers":2,"pad_radius_mm":0.25,"bogus":1}}"#,
    ] {
        assert!(DrcReport::from_file_json(bad).is_err(), "{bad}");
    }
}
