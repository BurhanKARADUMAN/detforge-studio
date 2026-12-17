use df_pcb::{
    fine_pitch_design_rules, route_board, sipm_tia_carrier_board,
    sipm_tia_carrier_placement_template, small_2layer_crossing_benchmark,
    standard_2layer_fr4_stackup, standard_4layer_fr4_stackup, standard_design_rules, Board,
    BoardCutout, BoardOutline, BoardSide, ComponentFootprint, ForcePlacementConfig, LayerDirection,
    PcbBoardConfig, PinOffset, PlacedComponent, Placement, PlacementNet, RoutedBoard, RouterConfig,
    RoutingAlgorithm, RoutingViolationKind, TraceSegment, Via, PCB_ROUTING_SCHEMA_VERSION,
};
use std::f64::consts::SQRT_2;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn single_pin_footprint(pkg: &str) -> ComponentFootprint {
    ComponentFootprint {
        package: pkg.to_string(),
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

#[test]
fn mandatory_crossing_fails_on_single_layer_and_reaches_100_percent_on_two_layers_with_vias() {
    // Pins sit 0.75 mm inside each edge of a 16 x 12 mm board:
    // pad (0.25) + clearance (0.15) + trace (0.25) + edge_clearance (0.30) = 0.95 mm > 0.75 mm,
    // so no trace can wrap behind any pin. By the Jordan Curve Theorem, 1-layer routing can
    // connect at most 1 of the 2 crossing nets; 2 layers + vias must connect 100%.
    let board = rect_2layer_board("Jordan Crossing 16x12", 16.0, 12.0);
    let fp = single_pin_footprint("TP-1");
    let placement = Placement::new(
        vec![
            PlacedComponent {
                refdes: "P_N".into(),
                position_mm: [8.0, 11.25],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "P_S".into(),
                position_mm: [8.0, 0.75],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "P_W".into(),
                position_mm: [0.75, 6.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "P_E".into(),
                position_mm: [15.25, 6.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp,
            },
        ],
        vec![
            PlacementNet {
                name: "NET_NS".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("P_N".into(), "1".into()), ("P_S".into(), "1".into())],
            },
            PlacementNet {
                name: "NET_WE".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("P_W".into(), "1".into()), ("P_E".into(), "1".into())],
            },
        ],
    )
    .unwrap();

    // 1-layer attempt: topologically impossible to connect both nets.
    let cfg_1l = RouterConfig {
        routable_layers: vec![0],
        allow_vias: false,
        ..RouterConfig::astar()
    };
    let r1 = route_board(&board, &placement, &cfg_1l).unwrap();
    assert!(!r1.report.is_complete());
    assert_eq!(r1.report.routed_nets, 1);
    assert_eq!(r1.report.unrouted_nets, 1);
    assert!((r1.report.completion_ratio - 0.5).abs() < 1e-12);
    assert!(r1.vias.is_empty());
    let v1 = r1.verify(&board, &placement);
    assert_eq!(v1.len(), 1, "{v1:?}");
    assert_eq!(v1[0].kind, RoutingViolationKind::UnconnectedNet);

    // 2-layer with vias: both A* and Lee must reach 100% completion with zero violations.
    for cfg in [RouterConfig::astar(), RouterConfig::lee()] {
        let r2 = route_board(&board, &placement, &cfg).unwrap();
        assert!(
            r2.report.is_complete(),
            "{:?} failed: {:?}",
            cfg.algorithm,
            r2.report
        );
        assert!((r2.report.completion_ratio - 1.0).abs() < 1e-12);
        assert_eq!(r2.report.routed_nets, 2);
        assert_eq!(r2.report.unrouted_connections, 0);
        assert!(r2.vias.len() >= 2, "2-layer crossing must insert vias");
        assert!(r2.traces.iter().any(|t| t.layer == 0));
        assert!(r2.traces.iter().any(|t| t.layer == 1));
        let viols = r2.verify(&board, &placement);
        assert!(
            viols.is_empty(),
            "{:?} violations: {viols:?}",
            cfg.algorithm
        );
    }
}

#[test]
fn small_2layer_crossing_benchmark_achieves_100_percent_completion_with_astar_and_lee() {
    // Hand derivation for `small_2layer_crossing_benchmark`:
    // - Board & grid: 24 x 18 mm rounded-rectangle (r = 1.0 mm), 2 copper layers (F.Cu=0 H,
    //   B.Cu=1 V), pitch = 0.25 mm -> nx = 97, ny = 73, 14_162 cells (42_486 4-dir states).
    // - Obstacles & rules (`standard_design_rules`): trace_w = 0.25 mm (r = 0.125),
    //   clr = 0.15 mm, edge_clr = 0.30 mm, pad_r = 0.25 mm, via 0.30/0.60 mm (r = 0.30,
    //   allow_via_in_pad = false), unplated hole MH1 at (12.0, 15.0) D = 2.4 mm -> trace
    //   clearance from MH1 edge = hypot(0.30 + 0.125, 0.125) ~= 0.443 mm, foreign pad trace
    //   keepout = hypot(0.25 + 0.125 + 0.15, 0.125) ~= 0.540 mm, same-net VIP radius = 0.55 mm.
    // - Cost model: step_orth = 0.25 mm, wrong_way = 1.25x (0.3125 mm), bend = 0.15 mm,
    //   via = 2.50 mm; A* heuristic (Manhattan + via lower bound, weight 1.0) is admissible
    //   and consistent, matching Lee (h = 0) optimal single-connection cost.
    // - Exact spanning-tree connections (k_i - 1 per net, 6 nets / 17 distinct pins):
    //   1. IN_P     (2 pins: J_IN.1, R1.1; L0, crosses IN_N)                         -> 1 conn
    //   2. IN_N     (2 pins: J_IN.2, R2.1; L0, crosses IN_P)                         -> 1 conn
    //   3. AMP_IN_P (2 pins: R1.2, U1.3; L0, crosses AMP_IN_N)                       -> 1 conn
    //   4. AMP_IN_N (3 pins: R2.2, U1.2, C1.1; L0, crosses AMP_IN_P)                 -> 2 conns
    //   5. SIG_OUT  (3 pins: U1.7[L0], R3.1[L1], J_OUT.1[L0]; mandatory L0<->L1 via) -> 2 conns
    //   6. GND      (5 pins: U1.4, U1.5, C1.2, J_OUT.2[L0], R3.2[L1]; mandatory via) -> 4 conns
    //   Total = 1 + 1 + 1 + 2 + 2 + 4 = 11 connections (= 17 - 6); >= 2 vias are mandatory
    //   (one each for SIG_OUT and GND). The prior literal `10` was an arithmetic error in the
    //   test expectation; 100% completion (11/11, 6/6 nets, zero violations) is unchanged.
    let (board, placement) = small_2layer_crossing_benchmark().unwrap();
    let place_viols = placement.validate_against_board(&board, 0.50);
    assert!(place_viols.is_empty(), "{place_viols:?}");

    let expected_per_net: [(&str, usize, usize); 6] = [
        ("AMP_IN_N", 3, 2),
        ("AMP_IN_P", 2, 1),
        ("GND", 5, 4),
        ("IN_N", 2, 1),
        ("IN_P", 2, 1),
        ("SIG_OUT", 3, 2),
    ];

    for cfg in [RouterConfig::astar(), RouterConfig::lee()] {
        let routed = route_board(&board, &placement, &cfg).unwrap();
        assert!(
            routed.report.is_complete(),
            "{:?} incomplete: {:?}",
            cfg.algorithm,
            routed.report
        );
        assert!((routed.report.completion_ratio - 1.0).abs() < 1e-12);
        assert_eq!(routed.report.total_nets, 6);
        assert_eq!(routed.report.routed_nets, 6);
        assert_eq!(routed.report.total_connections, 11);
        assert_eq!(routed.report.routed_connections, 11);
        assert_eq!(routed.report.unrouted_connections, 0);
        assert_eq!(routed.report.nets.len(), expected_per_net.len());
        for (net, (name, pins, conns)) in routed.report.nets.iter().zip(expected_per_net) {
            assert_eq!(net.name, name);
            assert_eq!(net.pin_count, pins);
            assert_eq!(net.total_connections, conns);
            assert_eq!(net.routed_connections, conns);
            assert!(net.fully_routed);
        }
        assert!(routed.vias.len() >= 2);
        assert!(routed.traces.iter().any(|t| t.layer == 0));
        assert!(routed.traces.iter().any(|t| t.layer == 1));
        let viols = routed.verify(&board, &placement);
        assert!(
            viols.is_empty(),
            "{:?} violations: {viols:?}",
            cfg.algorithm
        );
    }
}

#[test]
fn sipm_tia_carrier_board_routes_100_percent_with_net_class_rules_and_example_files() {
    let root = repo_root();
    let board_text =
        fs::read_to_string(root.join("examples/pcb/tia_2layer_board.dfpcb.json")).unwrap();
    let place_text =
        fs::read_to_string(root.join("examples/pcb/tia_2layer_placement.dfplace.json")).unwrap();

    let board = Board::from_file_json(&board_text).unwrap();
    let placement = Placement::from_file_json(&place_text).unwrap();
    assert_eq!(board, sipm_tia_carrier_board().unwrap());
    assert_eq!(placement, sipm_tia_carrier_placement_template().unwrap());

    for cfg in [RouterConfig::astar(), RouterConfig::lee()] {
        let routed = route_board(&board, &placement, &cfg).unwrap();
        assert!(
            routed.report.is_complete(),
            "{:?} incomplete on SiPM TIA carrier: {:?}",
            cfg.algorithm,
            routed.report
        );
        assert!((routed.report.completion_ratio - 1.0).abs() < 1e-12);
        assert_eq!(routed.report.total_nets, 7);
        assert_eq!(routed.report.routed_nets, 7);
        assert_eq!(routed.report.total_connections, 20);
        assert_eq!(routed.report.routed_connections, 20);

        let viols = routed.verify(&board, &placement);
        assert!(
            viols.is_empty(),
            "{:?} violations: {viols:?}",
            cfg.algorithm
        );

        // Verify per-net-class trace widths and via dimensions were enforced.
        for seg in &routed.traces {
            let eff = board.effective_rules_for_net(&seg.net);
            assert!(
                (seg.width_mm - eff.trace_width_mm).abs() < 1e-12,
                "net '{}' expected width {}, got {}",
                seg.net,
                eff.trace_width_mm,
                seg.width_mm
            );
        }
        for via in &routed.vias {
            let eff = board.effective_rules_for_net(&via.net);
            assert!((via.drill_mm - eff.via_drill_mm).abs() < 1e-12);
            assert!((via.diameter_mm - eff.via_diameter_mm).abs() < 1e-12);
            assert_eq!(via.layer_span(), (0, 1));
        }
    }
}

#[test]
fn auto_placed_sipm_carrier_routes_100_percent() {
    let board = sipm_tia_carrier_board().unwrap();
    let mut placement = sipm_tia_carrier_placement_template().unwrap();
    let report = placement
        .auto_place(&board, &ForcePlacementConfig::default())
        .unwrap();
    assert_eq!(report.overlap_count, 0);
    assert_eq!(report.boundary_violation_count, 0);

    let routed = route_board(&board, &placement, &RouterConfig::astar()).unwrap();
    assert!(
        routed.report.is_complete(),
        "auto-placed SiPM carrier incomplete: {:?}",
        routed.report
    );
    assert!((routed.report.completion_ratio - 1.0).abs() < 1e-12);
    let viols = routed.verify(&board, &placement);
    assert!(viols.is_empty(), "violations: {viols:?}");
}

#[test]
fn lee_and_astar_find_identical_optimal_path_around_slot_and_astar_expands_fewer_nodes() {
    // 1. Single-net detour around a central slot cutout (orthogonal 90-degree routing).
    let board = Board::new(PcbBoardConfig {
        name: "Slot Detour Benchmark".into(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 24.0,
            height_mm: 16.0,
            corner_radius_mm: 0.0,
        },
        cutouts: vec![BoardCutout::Slot {
            id: "SLOT1".into(),
            origin_mm: [10.0, 4.0],
            width_mm: 4.0,
            height_mm: 8.0,
        }],
        design_rules: standard_design_rules(),
    })
    .unwrap();

    let fp = single_pin_footprint("TP-1");
    let placement = Placement::new(
        vec![
            PlacedComponent {
                refdes: "A".into(),
                position_mm: [3.0, 8.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "B".into(),
                position_mm: [21.0, 8.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
        ],
        vec![PlacementNet {
            name: "SIG".into(),
            is_ground: false,
            weight: 1.0,
            pins: vec![("A".into(), "1".into()), ("B".into(), "1".into())],
        }],
    )
    .unwrap();

    let base_cfg = RouterConfig {
        wrong_way_multiplier: 1.0,
        layer_directions: vec![LayerDirection::Any, LayerDirection::Any],
        ..RouterConfig::astar()
    };
    let lee_cfg = RouterConfig {
        algorithm: RoutingAlgorithm::Lee,
        heuristic_weight: 0.0,
        ..base_cfg.clone()
    };

    let r_astar = route_board(&board, &placement, &base_cfg).unwrap();
    let r_lee = route_board(&board, &placement, &lee_cfg).unwrap();
    assert!(r_astar.report.is_complete());
    assert!(r_lee.report.is_complete());
    assert!(r_astar.verify(&board, &placement).is_empty());
    assert!(r_lee.verify(&board, &placement).is_empty());
    assert_eq!(r_astar.vias.len(), 0);
    assert_eq!(r_lee.vias.len(), 0);
    // Must detour around the [4, 12] slot (straight line would be 18 mm).
    assert!(r_astar.report.total_trace_length_mm > 26.0);
    assert!(
        (r_astar.report.total_trace_length_mm - r_lee.report.total_trace_length_mm).abs() < 1e-9,
        "A* length {} != Lee length {}",
        r_astar.report.total_trace_length_mm,
        r_lee.report.total_trace_length_mm
    );
    assert!(
        r_astar.report.total_nodes_expanded < r_lee.report.total_nodes_expanded,
        "expected A* ({}) < Lee ({}) expanded nodes",
        r_astar.report.total_nodes_expanded,
        r_lee.report.total_nodes_expanded
    );

    // 2. Open diagonal pair: 45-degree octilinear vs 90-degree orthogonal exact analytical lengths.
    let open_board = rect_2layer_board("Open 20x16", 20.0, 16.0);
    let diag_place = Placement::new(
        vec![
            PlacedComponent {
                refdes: "A".into(),
                position_mm: [3.0, 3.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "B".into(),
                position_mm: [17.0, 13.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp,
            },
        ],
        vec![PlacementNet {
            name: "DIAG".into(),
            is_ground: false,
            weight: 1.0,
            pins: vec![("A".into(), "1".into()), ("B".into(), "1".into())],
        }],
    )
    .unwrap();

    let orth_cfg = RouterConfig {
        wrong_way_multiplier: 1.0,
        layer_directions: vec![LayerDirection::Any, LayerDirection::Any],
        allow_diagonal: false,
        ..RouterConfig::astar()
    };
    let diag_astar_cfg = RouterConfig {
        allow_diagonal: true,
        ..orth_cfg.clone()
    };
    let diag_lee_cfg = RouterConfig {
        algorithm: RoutingAlgorithm::Lee,
        heuristic_weight: 0.0,
        ..diag_astar_cfg.clone()
    };

    let r_orth = route_board(&open_board, &diag_place, &orth_cfg).unwrap();
    let r_da = route_board(&open_board, &diag_place, &diag_astar_cfg).unwrap();
    let r_dl = route_board(&open_board, &diag_place, &diag_lee_cfg).unwrap();

    assert!(r_orth.verify(&open_board, &diag_place).is_empty());
    assert!(r_da.verify(&open_board, &diag_place).is_empty());
    assert!(r_dl.verify(&open_board, &diag_place).is_empty());

    let expected_orth = 14.0 + 10.0;
    let expected_diag = 10.0 * SQRT_2 + 4.0;
    assert!((r_orth.report.total_trace_length_mm - expected_orth).abs() < 1e-6);
    assert!((r_da.report.total_trace_length_mm - expected_diag).abs() < 1e-6);
    assert!((r_da.report.total_trace_length_mm - r_dl.report.total_trace_length_mm).abs() < 1e-9);
    assert!(r_da.report.total_nodes_expanded < r_dl.report.total_nodes_expanded);
}

#[test]
fn reversed_4bit_bus_routes_100_percent_on_compact_2layer_board() {
    let board = rect_2layer_board("Reversed 4-Bit Bus 22x14", 22.0, 14.0);
    let hdr4 = ComponentFootprint {
        package: "HDR-4P".into(),
        width_mm: 2.0,
        height_mm: 6.5,
        pins: vec![
            PinOffset {
                name: "1".into(),
                offset_mm: [0.0, 2.25],
            },
            PinOffset {
                name: "2".into(),
                offset_mm: [0.0, 0.75],
            },
            PinOffset {
                name: "3".into(),
                offset_mm: [0.0, -0.75],
            },
            PinOffset {
                name: "4".into(),
                offset_mm: [0.0, -2.25],
            },
        ],
    };
    let placement = Placement::new(
        vec![
            PlacedComponent {
                refdes: "J_L".into(),
                position_mm: [3.0, 7.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: hdr4.clone(),
            },
            PlacedComponent {
                refdes: "J_R".into(),
                position_mm: [19.0, 7.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: hdr4,
            },
        ],
        vec![
            PlacementNet {
                name: "BUS0".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("J_L".into(), "1".into()), ("J_R".into(), "4".into())],
            },
            PlacementNet {
                name: "BUS1".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("J_L".into(), "2".into()), ("J_R".into(), "3".into())],
            },
            PlacementNet {
                name: "BUS2".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("J_L".into(), "3".into()), ("J_R".into(), "2".into())],
            },
            PlacementNet {
                name: "BUS3".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("J_L".into(), "4".into()), ("J_R".into(), "1".into())],
            },
        ],
    )
    .unwrap();

    for cfg in [RouterConfig::astar(), RouterConfig::lee()] {
        let routed = route_board(&board, &placement, &cfg).unwrap();
        assert!(
            routed.report.is_complete(),
            "{:?} reversed bus incomplete: {:?}",
            cfg.algorithm,
            routed.report
        );
        assert_eq!(routed.report.routed_nets, 4);
        assert!(routed.vias.len() >= 2);
        let viols = routed.verify(&board, &placement);
        assert!(
            viols.is_empty(),
            "{:?} violations: {viols:?}",
            cfg.algorithm
        );
    }
}

#[test]
fn concave_l_shaped_board_4layer_stackup_exclude_ground_and_via_in_pad() {
    // 1. Concave L-shaped polygon board with internal slot cutout.
    let l_board = Board::new(PcbBoardConfig {
        name: "Concave L Readout".into(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Polygon {
            points_mm: vec![
                [0.0, 0.0],
                [30.0, 0.0],
                [30.0, 15.0],
                [15.0, 15.0],
                [15.0, 30.0],
                [0.0, 30.0],
            ],
        },
        cutouts: vec![BoardCutout::Slot {
            id: "WIN".into(),
            origin_mm: [5.0, 5.0],
            width_mm: 4.0,
            height_mm: 4.0,
        }],
        design_rules: standard_design_rules(),
    })
    .unwrap();

    let fp = single_pin_footprint("TP-1");
    let l_place = Placement::new(
        vec![
            PlacedComponent {
                refdes: "P1".into(),
                position_mm: [3.0, 26.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "P2".into(),
                position_mm: [26.0, 3.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "P3".into(),
                position_mm: [12.0, 26.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "P4".into(),
                position_mm: [26.0, 12.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
        ],
        vec![
            PlacementNet {
                name: "N1".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("P1".into(), "1".into()), ("P2".into(), "1".into())],
            },
            PlacementNet {
                name: "N2".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("P3".into(), "1".into()), ("P4".into(), "1".into())],
            },
        ],
    )
    .unwrap();

    let r_l = route_board(&l_board, &l_place, &RouterConfig::astar()).unwrap();
    assert!(r_l.report.is_complete(), "{:?}", r_l.report);
    let v_l = r_l.verify(&l_board, &l_place);
    assert!(v_l.is_empty(), "{v_l:?}");

    // 2. 4-layer stackup with Top and Bottom pins -> through-hole via spans 0..=3.
    let board4 = Board::new(PcbBoardConfig {
        name: "4L Stackup Test".into(),
        stackup: standard_4layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 20.0,
            height_mm: 15.0,
            corner_radius_mm: 0.0,
        },
        cutouts: Vec::new(),
        design_rules: fine_pitch_design_rules(),
    })
    .unwrap();
    let place4 = Placement::new(
        vec![
            PlacedComponent {
                refdes: "T1".into(),
                position_mm: [4.0, 7.5],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "B1".into(),
                position_mm: [16.0, 7.5],
                rotation_deg: 0.0,
                side: BoardSide::Bottom,
                locked: true,
                footprint: fp.clone(),
            },
        ],
        vec![PlacementNet {
            name: "SIG4L".into(),
            is_ground: false,
            weight: 1.0,
            pins: vec![("T1".into(), "1".into()), ("B1".into(), "1".into())],
        }],
    )
    .unwrap();

    let r4 = route_board(&board4, &place4, &RouterConfig::astar()).unwrap();
    assert!(r4.report.is_complete());
    assert_eq!(r4.vias.len(), 1);
    assert_eq!(r4.vias[0].layer_span(), (0, 3));
    assert!(r4.verify(&board4, &place4).is_empty());

    // 3. exclude_ground omits ground traces while still protecting ground pads from shorts.
    let (bench_b, bench_p) = small_2layer_crossing_benchmark().unwrap();
    let cfg_nognd = RouterConfig {
        exclude_ground: true,
        ..RouterConfig::astar()
    };
    let r_ng = route_board(&bench_b, &bench_p, &cfg_nognd).unwrap();
    assert!(r_ng.report.is_complete());
    assert_eq!(r_ng.report.total_nets, 5);
    assert!(r_ng.traces_for_net("GND").is_empty());
    assert!(r_ng.vias_for_net("GND").is_empty());
    assert!(r_ng.verify(&bench_b, &bench_p).is_empty());

    // 4. allow_via_in_pad = false vs true on directly opposing Top/Bottom pins.
    let stacked_place = Placement::new(
        vec![
            PlacedComponent {
                refdes: "TOP_P".into(),
                position_mm: [10.0, 7.5],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: fp.clone(),
            },
            PlacedComponent {
                refdes: "BOT_P".into(),
                position_mm: [10.0, 7.5],
                rotation_deg: 0.0,
                side: BoardSide::Bottom,
                locked: true,
                footprint: fp,
            },
        ],
        vec![PlacementNet {
            name: "VERT".into(),
            is_ground: false,
            weight: 1.0,
            pins: vec![("TOP_P".into(), "1".into()), ("BOT_P".into(), "1".into())],
        }],
    )
    .unwrap();

    let b_no_vip = rect_2layer_board("No VIP", 20.0, 15.0);
    let r_no_vip = route_board(&b_no_vip, &stacked_place, &RouterConfig::astar()).unwrap();
    assert!(r_no_vip.report.is_complete());
    assert_eq!(r_no_vip.vias.len(), 1);
    let dv = (r_no_vip.vias[0].position_mm[0] - 10.0).hypot(r_no_vip.vias[0].position_mm[1] - 7.5);
    assert!(
        dv >= 0.25 + 0.30 - 1e-6,
        "via must fan out outside pad when allow_via_in_pad = false (got dist {dv})"
    );
    assert!(r_no_vip.verify(&b_no_vip, &stacked_place).is_empty());

    let mut rules_vip = standard_design_rules();
    rules_vip.via.allow_via_in_pad = true;
    let b_vip = Board::new(PcbBoardConfig {
        name: "Allow VIP".into(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 20.0,
            height_mm: 15.0,
            corner_radius_mm: 0.0,
        },
        cutouts: Vec::new(),
        design_rules: rules_vip,
    })
    .unwrap();
    let r_vip = route_board(&b_vip, &stacked_place, &RouterConfig::astar()).unwrap();
    assert!(r_vip.report.is_complete());
    assert_eq!(r_vip.vias.len(), 1);
    assert!(r_vip.traces.is_empty());
    let dv_vip = (r_vip.vias[0].position_mm[0] - 10.0).hypot(r_vip.vias[0].position_mm[1] - 7.5);
    assert!(dv_vip < 1e-9);
    assert!(r_vip.verify(&b_vip, &stacked_place).is_empty());
}

#[test]
fn routing_is_deterministic_under_input_permutation_and_roundtrips_json() {
    let (board, placement) = small_2layer_crossing_benchmark().unwrap();
    let r1 = route_board(&board, &placement, &RouterConfig::astar()).unwrap();
    assert!(r1.report.is_complete());

    let mut permuted = placement.clone();
    permuted.components.reverse();
    permuted.nets.reverse();
    for net in &mut permuted.nets {
        net.pins.reverse();
    }
    let r2 = route_board(&board, &permuted, &RouterConfig::astar()).unwrap();
    assert_eq!(r1, r2, "routing must be invariant to input slice ordering");

    // Pretty JSON round-trip and schema version check.
    assert_eq!(
        r1.to_routing_file().schema_version,
        PCB_ROUTING_SCHEMA_VERSION
    );
    let json = r1.to_file_json_pretty().unwrap();
    let back = RoutedBoard::from_file_json(&json).unwrap();
    assert_eq!(back, r1);
}

#[test]
fn verifier_catches_injected_shorts_clearances_edges_via_in_pad_and_opens() {
    let (board, placement) = small_2layer_crossing_benchmark().unwrap();
    let clean = route_board(&board, &placement, &RouterConfig::astar()).unwrap();
    assert!(clean.verify(&board, &placement).is_empty());

    // 1. Trace width below minimum.
    let mut bad_w = clean.clone();
    bad_w.traces[0].width_mm = 0.05;
    assert!(bad_w
        .verify(&board, &placement)
        .iter()
        .any(|v| v.kind == RoutingViolationKind::TraceWidth));

    // 2. Trace violating board outer edge clearance.
    let mut bad_edge = clean.clone();
    bad_edge.traces.push(TraceSegment {
        net: "IN_P".into(),
        layer: 0,
        start_mm: [5.0, 0.05],
        end_mm: [8.0, 0.05],
        width_mm: 0.25,
    });
    assert!(bad_edge
        .verify(&board, &placement)
        .iter()
        .any(|v| v.kind == RoutingViolationKind::EdgeClearance));

    // 3. Trace cutting through mounting hole MH1 at (12.0, 15.0).
    let mut bad_cut = clean.clone();
    bad_cut.traces.push(TraceSegment {
        net: "IN_P".into(),
        layer: 1,
        start_mm: [10.0, 15.0],
        end_mm: [14.0, 15.0],
        width_mm: 0.25,
    });
    assert!(bad_cut
        .verify(&board, &placement)
        .iter()
        .any(|v| v.kind == RoutingViolationKind::CutoutClearance));

    // 4. Short circuit between distinct nets on same layer.
    let mut bad_short = clean.clone();
    let sample = clean.traces_for_net("IN_N")[0].clone();
    bad_short.traces.push(TraceSegment {
        net: "IN_P".into(),
        ..sample
    });
    assert!(bad_short
        .verify(&board, &placement)
        .iter()
        .any(|v| v.kind == RoutingViolationKind::ShortCircuit));

    // 5. Via-in-pad violation when allow_via_in_pad = false.
    let mut bad_vip = clean.clone();
    let pin_pos = placement
        .component("R1")
        .unwrap()
        .pin_world_position_mm("1");
    bad_vip.vias.push(Via {
        net: "IN_P".into(),
        position_mm: pin_pos,
        drill_mm: 0.30,
        diameter_mm: 0.60,
        from_layer: 0,
        to_layer: 1,
    });
    assert!(bad_vip
        .verify(&board, &placement)
        .iter()
        .any(|v| v.kind == RoutingViolationKind::ViaInPad));

    // 6. Via rule violation (undersized drill / annular ring).
    let mut bad_via = clean.clone();
    bad_via.vias[0].drill_mm = 0.10;
    assert!(bad_via
        .verify(&board, &placement)
        .iter()
        .any(|v| v.kind == RoutingViolationKind::ViaRule));

    // 7. Open / disconnected net.
    let mut bad_open = clean.clone();
    bad_open.traces.retain(|t| t.net != "IN_P");
    assert!(bad_open
        .verify(&board, &placement)
        .iter()
        .any(|v| v.kind == RoutingViolationKind::UnconnectedNet && v.net == "IN_P"));
}

#[test]
fn hostile_and_malformed_router_inputs_never_panic() {
    let (board, placement) = small_2layer_crossing_benchmark().unwrap();

    // Invalid RouterConfig fields must return structured errors, never panic.
    let bad_configs = [
        RouterConfig {
            grid_pitch_mm: 0.0,
            ..RouterConfig::default()
        },
        RouterConfig {
            grid_pitch_mm: -0.25,
            ..RouterConfig::default()
        },
        RouterConfig {
            grid_pitch_mm: f64::NAN,
            ..RouterConfig::default()
        },
        RouterConfig {
            grid_pitch_mm: 0.001, // exceeds max_grid_cells OOM guard
            ..RouterConfig::default()
        },
        RouterConfig {
            via_cost_mm: -1.0,
            ..RouterConfig::default()
        },
        RouterConfig {
            bend_cost_mm: f64::INFINITY,
            ..RouterConfig::default()
        },
        RouterConfig {
            wrong_way_multiplier: 0.5,
            ..RouterConfig::default()
        },
        RouterConfig {
            heuristic_weight: -0.1,
            ..RouterConfig::default()
        },
        RouterConfig {
            pad_radius_mm: -0.05,
            ..RouterConfig::default()
        },
        RouterConfig {
            max_ripup_passes: 500,
            ..RouterConfig::default()
        },
        RouterConfig {
            routable_layers: vec![9],
            ..RouterConfig::default()
        },
        RouterConfig {
            routable_layers: vec![0, 0],
            ..RouterConfig::default()
        },
    ];
    for cfg in bad_configs {
        assert!(route_board(&board, &placement, &cfg).is_err(), "{cfg:?}");
    }

    // Duplicate net names return a clean error.
    let dup_nets = Placement::new(
        vec![PlacedComponent {
            refdes: "R1".into(),
            position_mm: [5.0, 5.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: true,
            footprint: single_pin_footprint("TP-1"),
        }],
        vec![
            PlacementNet {
                name: "SIG".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![("R1".into(), "1".into())],
            },
            PlacementNet {
                name: "sig".into(),
                is_ground: false,
                weight: 1.0,
                pins: vec![],
            },
        ],
    )
    .unwrap();
    assert!(route_board(&board, &dup_nets, &RouterConfig::default()).is_err());

    // Empty placement and single-pin net complete cleanly with 0 traces.
    let empty_place = Placement::new(vec![], vec![]).unwrap();
    let r_empty = route_board(&board, &empty_place, &RouterConfig::default()).unwrap();
    assert!(r_empty.report.is_complete());
    assert!(r_empty.traces.is_empty());
    assert!(r_empty.verify(&board, &empty_place).is_empty());

    let single_pin_place = Placement::new(
        vec![PlacedComponent {
            refdes: "TP1".into(),
            position_mm: [6.0, 6.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: true,
            footprint: single_pin_footprint("TP-1"),
        }],
        vec![PlacementNet {
            name: "SOLO".into(),
            is_ground: false,
            weight: 1.0,
            pins: vec![("TP1".into(), "1".into())],
        }],
    )
    .unwrap();
    let r_solo = route_board(&board, &single_pin_place, &RouterConfig::default()).unwrap();
    assert!(r_solo.report.is_complete());
    assert!(r_solo.traces.is_empty());
    assert!(r_solo.verify(&board, &single_pin_place).is_empty());

    // Out-of-board pin reports clean failure reason without panicking.
    let oob_place = Placement::new(
        vec![
            PlacedComponent {
                refdes: "IN".into(),
                position_mm: [6.0, 6.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: single_pin_footprint("TP-1"),
            },
            PlacedComponent {
                refdes: "OUT".into(),
                position_mm: [100.0, 100.0],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: single_pin_footprint("TP-1"),
            },
        ],
        vec![PlacementNet {
            name: "OOB".into(),
            is_ground: false,
            weight: 1.0,
            pins: vec![("IN".into(), "1".into()), ("OUT".into(), "1".into())],
        }],
    )
    .unwrap();
    let r_oob = route_board(&board, &oob_place, &RouterConfig::default()).unwrap();
    assert!(!r_oob.report.is_complete());
    assert_eq!(r_oob.report.unrouted_nets, 1);
    assert!(!r_oob.report.nets[0].failure_reasons.is_empty());

    // Malformed .dfroute.json strings return errors, never panic.
    for bad in [
        "",
        "{",
        "null",
        "[]",
        r#"{"schema_version":"wrong/v9","routing":{}}"#,
        r#"{"schema_version":"detforge.studio.pcb-routing/v1","routing":{"pad_radius_mm":0.25,"bogus":1}}"#,
    ] {
        assert!(RoutedBoard::from_file_json(bad).is_err(), "{bad}");
    }
}
