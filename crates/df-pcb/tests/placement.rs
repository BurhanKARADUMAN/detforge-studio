use df_pcb::{
    sipm_tia_carrier_board, sipm_tia_carrier_placement_template, BoardSide, ForcePlacementConfig,
    ManualPlacement, Placement, PlacementViolationKind, RatsNestOptions,
    PCB_PLACEMENT_SCHEMA_VERSION,
};

#[test]
fn auto_place_is_bit_exact_deterministic_for_same_seed_and_input_permutation() {
    let board = sipm_tia_carrier_board().unwrap();
    let cfg = ForcePlacementConfig {
        seed: 2026_1211,
        max_iterations: 400,
        component_clearance_mm: 0.50,
        grid_mm: Some(0.25),
        randomize_unlocked: true,
        ..ForcePlacementConfig::default()
    };

    let mut p1 = sipm_tia_carrier_placement_template().unwrap();
    let mut p2 = sipm_tia_carrier_placement_template().unwrap();
    // Reverse component order to verify canonical refdes ordering invariance.
    p2.components.reverse();

    let r1 = p1.auto_place(&board, &cfg).expect("auto_place run 1");
    let r2 = p2.auto_place(&board, &cfg).expect("auto_place run 2");

    assert_eq!(r1, r2, "same seed must produce identical placement report");
    assert_eq!(r1.overlap_count, 0, "no overlaps allowed after auto_place");
    assert_eq!(
        r1.boundary_violation_count, 0,
        "no boundary violations allowed after auto_place"
    );

    for c1 in &p1.components {
        let c2 = p2.component(&c1.refdes).expect("matching component");
        assert_eq!(c1.position_mm, c2.position_mm, "refdes {}", c1.refdes);
        assert_eq!(c1.rotation_deg, c2.rotation_deg, "refdes {}", c1.refdes);
        assert_eq!(c1.side, c2.side);
    }

    // All components satisfy board outline, cutouts, and clearance constraints.
    let violations = p1.validate_against_board(&board, cfg.component_clearance_mm);
    assert!(violations.is_empty(), "violations: {violations:?}");
}

#[test]
fn manual_locked_components_remain_fixed_while_unlocked_converge_and_shorten_wirelength() {
    let board = sipm_tia_carrier_board().unwrap();
    let mut p = sipm_tia_carrier_placement_template().unwrap();

    // Unlock everything first, then deliberately lock the SiPM and SMA output connector at opposite ends.
    for c in &mut p.components {
        c.locked = false;
    }
    let sipm_spec = ManualPlacement {
        refdes: "D_SIPM".to_string(),
        position_mm: [11.0, 12.5],
        rotation_deg: 0.0,
        side: BoardSide::Top,
        locked: true,
    };
    let sma_spec = ManualPlacement {
        refdes: "J_OUT".to_string(),
        position_mm: [30.5, 12.5],
        rotation_deg: 180.0,
        side: BoardSide::Top,
        locked: true,
    };
    p.apply_manual_placements(&[sipm_spec.clone(), sma_spec.clone()])
        .expect("apply manual placements");

    // Scatter unlocked components far apart inside the 35x25 mm board to ensure force-directed placement reduces MST.
    let scattered = [
        ("R_IN", [28.0, 20.0]),
        ("X_TIA", [10.0, 5.5]),
        ("R_LOAD", [8.0, 20.0]),
        ("C_BIAS", [28.0, 5.5]),
        ("C_DEC", [20.0, 20.0]),
        ("J_BIAS", [20.0, 5.5]),
    ];
    for (refdes, pos) in scattered {
        if p.component(refdes).is_some() {
            p.move_component(refdes, pos).unwrap();
        }
    }

    let before_rn = p.ratsnest(&RatsNestOptions::default());
    let cfg = ForcePlacementConfig {
        seed: 42,
        max_iterations: 600,
        randomize_unlocked: false,
        component_clearance_mm: 0.50,
        ..ForcePlacementConfig::default()
    };
    let report = p.auto_place(&board, &cfg).expect("refine placement");
    let after_rn = p.ratsnest(&RatsNestOptions::default());

    // Locked components did not move by even 1e-12 mm.
    let sipm_after = p.component("D_SIPM").unwrap();
    assert_eq!(sipm_after.position_mm, sipm_spec.position_mm);
    assert_eq!(sipm_after.rotation_deg, 0.0);
    assert!(sipm_after.locked);

    let sma_after = p.component("J_OUT").unwrap();
    assert_eq!(sma_after.position_mm, sma_spec.position_mm);
    assert_eq!(sma_after.rotation_deg, 180.0);
    assert!(sma_after.locked);

    // Wirelength decreased from scattered initial layout.
    assert!(
        after_rn.total_mst_length_mm < before_rn.total_mst_length_mm,
        "expected MST length decrease: before={:.2} mm, after={:.2} mm",
        before_rn.total_mst_length_mm,
        after_rn.total_mst_length_mm
    );
    assert_eq!(report.overlap_count, 0);
    assert_eq!(report.boundary_violation_count, 0);
}

#[test]
fn ratsnest_metrics_ground_filtering_and_json_roundtrip() {
    let p = sipm_tia_carrier_placement_template().unwrap();

    let all_rn = p.ratsnest(&RatsNestOptions::default());
    let no_gnd_rn = p.ratsnest(&RatsNestOptions {
        exclude_ground: true,
        exclude_nets: Vec::new(),
    });

    assert!(all_rn.total_edges > no_gnd_rn.total_edges);
    assert!(all_rn.total_mst_length_mm >= no_gnd_rn.total_mst_length_mm);
    assert!(no_gnd_rn.nets.iter().all(|n| !n.is_ground));

    for net in &all_rn.nets {
        if net.pin_count >= 2 {
            assert_eq!(net.edges.len(), net.pin_count - 1, "MST has N-1 edges");
            assert!(net.manhattan_mst_length_mm >= net.mst_length_mm - 1e-9);
            assert!(net.hpwl_mm >= 0.0);
        }
    }

    // Versioned `.dfplace.json` round-trip.
    let file = p.to_placement_file("LYSO SiPM Carrier");
    assert_eq!(file.schema_version, PCB_PLACEMENT_SCHEMA_VERSION);
    let json = p.to_file_json_pretty("LYSO SiPM Carrier").unwrap();
    let reparsed = Placement::from_file_json(&json).unwrap();
    assert_eq!(reparsed, p);
}

#[test]
fn validation_detects_overlaps_and_out_of_board_and_rejects_bad_inputs_without_panicking() {
    let board = sipm_tia_carrier_board().unwrap();
    let mut p = sipm_tia_carrier_placement_template().unwrap();

    // Place two components on top of each other -> ComponentOverlap.
    let pos0 = p.components[0].position_mm;
    let r1_name = p.components[1].refdes.clone();
    p.move_component(&r1_name, pos0).unwrap();
    let v_overlap = p.validate_against_board(&board, 0.50);
    assert!(
        v_overlap
            .iter()
            .any(|v| v.kind == PlacementViolationKind::ComponentOverlap),
        "expected ComponentOverlap, got {v_overlap:?}"
    );

    // Move component outside board -> OutOfBoard.
    p.move_component(&r1_name, [500.0, 500.0]).unwrap();
    let v_oob = p.validate_against_board(&board, 0.50);
    assert!(
        v_oob
            .iter()
            .any(|v| v.kind == PlacementViolationKind::OutOfBoard),
        "expected OutOfBoard, got {v_oob:?}"
    );

    // Non-finite / invalid config and unknown refdes return clean errors without panicking.
    assert!(p.move_component("NON_EXISTENT", [10.0, 10.0]).is_err());
    assert!(p.move_component(&r1_name, [f64::NAN, 10.0]).is_err());
    assert!(p.rotate_component(&r1_name, f64::INFINITY).is_err());
    assert!(p.snap_to_grid(-0.5, true).is_err());

    let bad_cfg = ForcePlacementConfig {
        max_iterations: 0,
        component_clearance_mm: -1.0,
        ..ForcePlacementConfig::default()
    };
    assert!(bad_cfg.issues().len() >= 2);
    assert!(p.auto_place(&board, &bad_cfg).is_err());
}
