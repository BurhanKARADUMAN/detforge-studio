use super::*;
use crate::workbench_route;
use df_cad::mesh_difference;
use df_pcb::{
    rect_outline_segments, DocBoard, DocCourtyard, DocCutout, DocFootprint, DocFootprintGraphic,
    DocPad, DocPart, DocRules, DocSchematic, PcbDoc, PCB_DOC_SCHEMA,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn post(body: &Value) -> (u16, Value) {
    let r = workbench_route(
        "POST",
        "/api/assembly/check",
        &serde_json::to_vec(body).unwrap(),
        &root(),
    )
    .expect("route /api/assembly/check");
    (r.code, serde_json::from_slice(&r.body).unwrap())
}

fn encode_base64(bytes: &[u8]) -> String {
    const LUT: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(LUT[(b0 >> 2) as usize] as char);
        out.push(LUT[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(LUT[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(LUT[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn make_fab_footprint(name: &str, w: f64, h: f64) -> DocFootprint {
    let hw = 0.5 * w;
    let hh = 0.5 * h;
    DocFootprint {
        name: name.to_string(),
        description: String::new(),
        tags: Vec::new(),
        pads: vec![DocPad {
            num: "1".to_string(),
            kind: df_pcb::PadKind::Smd,
            shape: df_pcb::PadShape::Rect,
            x: 0.0,
            y: 0.0,
            rot: 0.0,
            w: 0.5,
            h: 0.5,
            drill: None,
            roundrect_ratio: None,
            layers: vec!["F.Cu".to_string(), "F.Mask".to_string()],
            extra: BTreeMap::new(),
        }],
        courtyard: Some(DocCourtyard {
            min_x: -hw - 0.1,
            min_y: -hh - 0.1,
            max_x: hw + 0.1,
            max_y: hh + 0.1,
            extra: BTreeMap::new(),
        }),
        graphics: vec![DocFootprintGraphic {
            kind: "rect".to_string(),
            layer: "F.Fab".to_string(),
            a: Some([-hw, -hh]),
            b: Some([hw, hh]),
            center: None,
            radius: None,
            poly: Vec::new(),
            width: 0.1,
            extra: BTreeMap::new(),
        }],
        extra: BTreeMap::new(),
    }
}

fn make_test_pcb(
    w: f64,
    h: f64,
    thickness: f64,
    parts: Vec<DocPart>,
    footprints: BTreeMap<String, DocFootprint>,
    cutouts: Vec<DocCutout>,
) -> PcbDoc {
    PcbDoc {
        schema: PCB_DOC_SCHEMA.to_string(),
        name: "TestAssemblyBoard".to_string(),
        board: DocBoard {
            outline: rect_outline_segments([0.0, 0.0], w, h, 0.0),
            cutouts,
            thickness_mm: thickness,
            stackup: df_pcb::DocStackup::from_stackup_config(&df_pcb::standard_2layer_fr4_stackup()),
            extra: BTreeMap::new(),
        },
        rules: DocRules::default(),
        nets: Vec::new(),
        footprints,
        parts,
        tracks: Vec::new(),
        vias: Vec::new(),
        zones: Vec::new(),
        texts: Vec::new(),
        dims: Vec::new(),
        drc_waivers: Vec::new(),
        schematic: DocSchematic::default(),
        extra: BTreeMap::new(),
    }
}

fn make_part(id: &str, refdes: &str, fp: &str, x: f64, y: f64, rot: f64) -> DocPart {
    DocPart {
        id: id.to_string(),
        refdes: refdes.to_string(),
        value: String::new(),
        mpn: String::new(),
        footprint_ref: fp.to_string(),
        x,
        y,
        rot,
        side: BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets: BTreeMap::new(),
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn optical_overlap_matches_hand_calculated_geometry() {
    // Case 1: 3x3 mm crystal face, 3x3 mm SiPM shifted by +1.0 mm in X, gap = 0.25 mm.
    // Overlap rectangle = 2.0 x 3.0 = 6.0 mm^2 (66.6667%), overhang = 1.0 mm.
    let (code, v) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 3.0, "y_mm": 3.0, "z_mm": 10.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.0] },
            "readout_face": "+z"
        },
        "coupling": { "nominal_thickness_mm": 0.2, "kind": "optical_grease" },
        "sipm": {
            "package_size_mm": [3.0, 3.0, 1.0],
            "active_area_mm": [3.0, 3.0],
            "active_face": "-z",
            "pose": { "position_mm": [1.0, 0.0, 5.75] }
        }
    }));
    assert_eq!(code, 200, "{v}");
    let opt = &v["optical_coupling"];
    assert_eq!(opt["facing_opposite"], true);
    assert!((opt["lateral_offset_mm"].as_f64().unwrap() - 1.0).abs() < 1e-5);
    assert!((opt["offset_u_mm"].as_f64().unwrap() - 1.0).abs() < 1e-5);
    assert!((opt["offset_v_mm"].as_f64().unwrap()).abs() < 1e-5);
    assert!((opt["tilt_deg"].as_f64().unwrap()).abs() < 1e-5);
    assert!((opt["gap_center_mm"].as_f64().unwrap() - 0.25).abs() < 1e-5);
    assert!((opt["gap_error_mm"].as_f64().unwrap() - 0.05).abs() < 1e-5);
    assert!((opt["overlap_area_mm2"].as_f64().unwrap() - 6.0).abs() < 1e-5);
    assert!((opt["overlap_pct_of_crystal"].as_f64().unwrap() - (200.0 / 3.0)).abs() < 1e-4);
    assert!((opt["crystal_overhang_area_mm2"].as_f64().unwrap() - 3.0).abs() < 1e-5);
    assert!((opt["crystal_max_overhang_mm"].as_f64().unwrap() - 1.0).abs() < 1e-5);
    assert!((opt["sipm_max_overhang_mm"].as_f64().unwrap() - 1.0).abs() < 1e-5);

    // Case 2: 4x4 mm crystal, 3x3 mm SiPM shifted (1.0, 0.5).
    // Crystal [-2,2]x[-2,2], SiPM [-0.5,2.5]x[-1.0,2.0] -> overlap 2.5 * 3.0 = 7.5 mm^2.
    let (code2, v2) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 10.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.0] }
        },
        "sipm": {
            "package_size_mm": [3.0, 3.0, 1.0],
            "active_area_mm": [3.0, 3.0],
            "pose": { "position_mm": [1.0, 0.5, 5.5] }
        }
    }));
    assert_eq!(code2, 200, "{v2}");
    let opt2 = &v2["optical_coupling"];
    assert!((opt2["overlap_area_mm2"].as_f64().unwrap() - 7.5).abs() < 1e-5);
    assert!((opt2["overlap_pct_of_crystal"].as_f64().unwrap() - 46.875).abs() < 1e-4);
    assert!((opt2["overlap_pct_of_sipm"].as_f64().unwrap() - (750.0 / 9.0)).abs() < 1e-4);
    assert!((opt2["sipm_max_overhang_mm"].as_f64().unwrap() - 0.5).abs() < 1e-5);
    let expected_c_over = 1.5_f64.hypot(1.0);
    assert!((opt2["crystal_max_overhang_mm"].as_f64().unwrap() - expected_c_over).abs() < 1e-4);

    // Case 3: 2x2 mm square + 2x2 mm square rotated 45 deg around Z -> exact octagon area 8*(sqrt(2)-1).
    let (code3, v3) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 2.0, "y_mm": 2.0, "z_mm": 4.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.0] }
        },
        "sipm": {
            "package_size_mm": [2.0, 2.0, 1.0],
            "active_area_mm": [2.0, 2.0],
            "pose": { "position_mm": [0.0, 0.0, 2.5], "rotation_deg": [0.0, 0.0, 45.0] }
        }
    }));
    assert_eq!(code3, 200, "{v3}");
    let exact_oct = 8.0 * (2.0_f64.sqrt() - 1.0);
    assert!(
        (v3["optical_coupling"]["overlap_area_mm2"].as_f64().unwrap() - exact_oct).abs() < 1e-5
    );

    // Case 4: Tilted SiPM (5 deg around X, 4x4 mm active face, center gap = 0.5 mm).
    let (code4, v4) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 6.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.0] }
        },
        "sipm": {
            "package_size_mm": [4.0, 4.0, 1.0],
            "active_area_mm": [4.0, 4.0],
            "pose": {
                "position_mm": [0.0, -0.5 * 5.0_f64.to_radians().sin(), 3.5 + 0.5 * 5.0_f64.to_radians().cos()],
                "rotation_deg": [5.0, 0.0, 0.0]
            }
        }
    }));
    assert_eq!(code4, 200, "{v4}");
    let opt4 = &v4["optical_coupling"];
    assert!((opt4["tilt_deg"].as_f64().unwrap() - 5.0).abs() < 1e-4);
    let dy = 2.0 * 5.0_f64.to_radians().sin();
    assert!((opt4["gap_center_mm"].as_f64().unwrap() - 0.5).abs() < 1e-4);
    assert!((opt4["gap_min_mm"].as_f64().unwrap() - (0.5 - dy)).abs() < 1e-4);
    assert!((opt4["gap_max_mm"].as_f64().unwrap() - (0.5 + dy)).abs() < 1e-4);
}

#[test]
fn clearance_and_collision_0p1mm_pairs() {
    let mut fps = BTreeMap::new();
    fps.insert("BOX4".to_string(), make_fab_footprint("BOX4", 4.0, 4.0));
    let pcb = make_test_pcb(
        20.0,
        10.0,
        1.6,
        vec![make_part("p-1", "R1", "BOX4", 6.0, 5.0, 0.0)],
        fps,
        Vec::new(),
    );
    let pcb_val = serde_json::to_value(&pcb).unwrap();

    // 1) Board-Enclosure: 0.1 mm open vs 0.1 mm colliding along +X inner wall (x = 20.0).
    for (board_x, expect_collide, expect_clr) in [(-0.1_f64, false, 0.1_f64), (0.1, true, -0.1)] {
        let (code, v) = post(&json!({
            "pcb": {
                "doc": pcb_val,
                "pose": { "position_mm": [board_x, -5.0, -0.8] },
                "part_heights_mm": { "R1": 2.0 }
            },
            "enclosure": {
                "kind": "parametric",
                "inner_size_mm": [40.0, 30.0, 20.0],
                "wall_thickness_mm": 2.0
            }
        }));
        assert_eq!(code, 200, "{v}");
        let be = &v["clearances"]["board_enclosure"][0];
        assert_eq!(be["colliding"], expect_collide, "{be}");
        assert!(
            (be["clearance_mm"].as_f64().unwrap() - expect_clr).abs() < 1e-4,
            "board_enclosure expected {expect_clr}, got {be}"
        );
        if expect_collide {
            assert!((be["penetration_mm"].as_f64().unwrap() - 0.1).abs() < 1e-4);
        } else {
            assert_eq!(be["penetration_mm"].as_f64().unwrap(), 0.0);
        }
    }

    // 2) Part-Enclosure: R1 top at board_z + 1.6 + 4.0 = board_z + 5.6 vs +Z inner wall at z = 10.0.
    for (board_z, expect_collide, expect_clr) in [(4.3_f64, false, 0.1_f64), (4.5, true, -0.1)] {
        let (code, v) = post(&json!({
            "pcb": {
                "doc": pcb_val,
                "pose": { "position_mm": [-10.0, -5.0, board_z] },
                "part_heights_mm": { "R1": 4.0 }
            },
            "enclosure": {
                "kind": "parametric",
                "inner_size_mm": [40.0, 30.0, 20.0],
                "wall_thickness_mm": 2.0
            }
        }));
        assert_eq!(code, 200, "{v}");
        let pe = &v["clearances"]["part_enclosure"][0];
        assert_eq!(pe["colliding"], expect_collide, "{pe}");
        assert!(
            (pe["clearance_mm"].as_f64().unwrap() - expect_clr).abs() < 1e-4,
            "part_enclosure expected {expect_clr}, got {pe}"
        );
        assert_eq!(pe["is_representative"], false);
    }

    // 3) Part-Crystal: R1 occupies x in [4.0, 8.0], z in [1.6, 5.6]; crystal is 4x4x4 mm.
    for (cryst_x, expect_collide, expect_clr) in [(10.1_f64, false, 0.1_f64), (9.9, true, -0.1)] {
        let (code, v) = post(&json!({
            "crystal": {
                "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 4.0 },
                "pose": { "position_mm": [cryst_x, 5.0, 3.6] }
            },
            "pcb": {
                "doc": pcb_val,
                "pose": { "position_mm": [0.0, 0.0, 0.0] },
                "part_heights_mm": { "R1": 4.0 }
            }
        }));
        assert_eq!(code, 200, "{v}");
        let pc = &v["clearances"]["part_crystal"][0];
        assert_eq!(pc["colliding"], expect_collide, "{pc}");
        assert!(
            (pc["clearance_mm"].as_f64().unwrap() - expect_clr).abs() < 1e-4,
            "part_crystal expected {expect_clr}, got {pc}"
        );
    }
}

#[test]
fn light_path_detects_deliberate_hole_and_never_claims_light_tight() {
    // 1) Sealed parametric box: no direct path found, and wording never says "ışık geçirmez" / "light-tight".
    let (code_closed, v_closed) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 10.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.0] }
        },
        "sipm": {
            "package_size_mm": [4.0, 4.0, 1.0],
            "active_area_mm": [3.0, 3.0],
            "pose": { "position_mm": [0.0, 0.0, 5.6] }
        },
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [40.0, 30.0, 24.0],
            "wall_thickness_mm": 2.0
        }
    }));
    assert_eq!(code_closed, 200, "{v_closed}");
    let lp_closed = &v_closed["light_path"];
    assert_eq!(lp_closed["verdict"], "no_direct_path_found");
    assert_eq!(lp_closed["direct_paths_found"], 0);
    assert_eq!(lp_closed["reflections_modeled"], false);
    assert_eq!(lp_closed["material_transmittance_modeled"], false);
    let tr_verdict = lp_closed["verdict_text"]["tr"]
        .as_str()
        .unwrap()
        .to_lowercase();
    let en_verdict = lp_closed["verdict_text"]["en"]
        .as_str()
        .unwrap()
        .to_lowercase();
    let full_lp = lp_closed.to_string().to_lowercase();
    assert!(
        tr_verdict.contains("doğrudan yol bulunmadı"),
        "{tr_verdict}"
    );
    assert!(en_verdict.contains("no direct path found"), "{en_verdict}");
    assert!(!full_lp.contains("ışık geçirmez"), "{full_lp}");
    assert!(!full_lp.contains("light-tight"), "{full_lp}");

    // 2) Deliberate 2 mm circular hole in +X wall -> direct light path caught!
    let (code_open, v_open) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 10.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.0] }
        },
        "sipm": {
            "package_size_mm": [4.0, 4.0, 1.0],
            "active_area_mm": [3.0, 3.0],
            "pose": { "position_mm": [0.0, 0.0, 5.6] }
        },
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [40.0, 30.0, 24.0],
            "wall_thickness_mm": 2.0,
            "openings": [{
                "id": "deliberate_pinhole",
                "wall": "+x",
                "center_uv_mm": [0.0, 0.0],
                "shape": { "kind": "circle", "diameter_mm": 2.0 },
                "purpose": "vent"
            }]
        }
    }));
    assert_eq!(code_open, 200, "{v_open}");
    let lp_open = &v_open["light_path"];
    assert_eq!(lp_open["verdict"], "direct_path_found");
    assert!(lp_open["direct_paths_found"].as_u64().unwrap() > 0);
    assert!(lp_open["crystal_direct_paths"].as_u64().unwrap() > 0);
    let hits = lp_open["direct_paths"].as_array().unwrap();
    assert!(hits.iter().any(|h| h["opening_id"] == "deliberate_pinhole"));
    assert_eq!(v_open["summary"]["has_direct_light_path"], true);
    assert_eq!(v_open["summary"]["passed"], false);

    // 3) Place an opaque baffle PCB inside the cavity between the +X pinhole (x = 20) and the
    //    crystal (x = 2) -> direct path is blocked again!
    let baffle = make_test_pcb(20.0, 26.0, 1.6, Vec::new(), BTreeMap::new(), Vec::new());
    let (code_baffled, v_baffled) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 10.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.0] }
        },
        "sipm": {
            "package_size_mm": [4.0, 4.0, 1.0],
            "active_area_mm": [3.0, 3.0],
            "pose": { "position_mm": [0.0, 0.0, 5.6] }
        },
        "pcb": {
            "doc": serde_json::to_value(&baffle).unwrap(),
            "pose": { "position_mm": [10.0, -13.0, -10.0], "rotation_deg": [0.0, -90.0, 0.0] }
        },
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [40.0, 30.0, 24.0],
            "wall_thickness_mm": 2.0,
            "openings": [{
                "id": "deliberate_pinhole",
                "wall": "+x",
                "center_uv_mm": [0.0, 0.0],
                "shape": { "kind": "circle", "diameter_mm": 2.0 },
                "purpose": "vent"
            }]
        }
    }));
    assert_eq!(code_baffled, 200, "{v_baffled}");
    assert_eq!(v_baffled["light_path"]["verdict"], "no_direct_path_found");
    assert_eq!(v_baffled["light_path"]["direct_paths_found"], 0);
}

#[test]
fn rotated_pcb_transforms_board_parts_holes_connectors_and_attached_sipm() {
    let mut fps = BTreeMap::new();
    fps.insert("CONN".to_string(), make_fab_footprint("CONN", 4.0, 4.0));
    fps.insert("SIPM".to_string(), make_fab_footprint("SIPM", 3.0, 3.0));
    let pcb = make_test_pcb(
        30.0,
        10.0,
        1.6,
        vec![
            make_part("p-j1", "J1", "CONN", 28.0, 5.0, 0.0),
            make_part("p-s1", "D_SIPM", "SIPM", 15.0, 5.0, 0.0),
        ],
        fps,
        vec![DocCutout::hole("MH1", [26.0, 5.0], 3.2, false)],
    );
    let pcb_val = serde_json::to_value(&pcb).unwrap();

    // 0 deg: board occupies x in [-15, 15], y in [-5, 5], z in [-5, -3.4] inside [36, 16, 20].
    // Standoff at (11, 0) height 5 -> top at (11, 0, -5) matches MH1 at (26-15, 5-5) = (11, 0).
    // Connector J1 center at (28-15, 5-5, -5+1.6+1.0) = (13, 0, -2.4) matches +X opening at (0, -2.4).
    let base_enc = json!({
        "kind": "parametric",
        "inner_size_mm": [36.0, 16.0, 20.0],
        "wall_thickness_mm": 2.0,
        "standoffs": [{
            "id": "ST1",
            "position_xy_mm": [11.0, 0.0],
            "height_mm": 5.0,
            "outer_diameter_mm": 6.0,
            "hole_diameter_mm": 3.0,
            "base_face": "-z"
        }],
        "openings": [{
            "id": "OP_J1",
            "wall": "+x",
            "center_uv_mm": [0.0, -2.4],
            "shape": { "kind": "rect", "width_mm": 6.0, "height_mm": 4.0 },
            "purpose": "connector",
            "connector_refdes": "J1"
        }]
    });

    let (code0, v0) = post(&json!({
        "crystal": {
            "shape": { "kind": "box", "x_mm": 3.0, "y_mm": 3.0, "z_mm": 6.0 },
            "pose": { "position_mm": [0.0, 0.0, 0.7] },
            "readout_face": "-z"
        },
        "sipm": {
            "package_size_mm": [3.0, 3.0, 1.0],
            "active_area_mm": [3.0, 3.0],
            "active_face": "+z",
            "attach_to_pcb_part": "D_SIPM"
        },
        "pcb": {
            "doc": pcb_val,
            "pose": { "position_mm": [-15.0, -5.0, -5.0], "rotation_deg": [0.0, 0.0, 0.0] },
            "part_heights_mm": { "J1": 2.0, "D_SIPM": 1.0 }
        },
        "enclosure": base_enc,
        "connectors": [{
            "part_refdes": "J1",
            "opening_id": "OP_J1",
            "axis_local": [1.0, 0.0, 0.0],
            "mating_size_mm": [4.0, 2.0]
        }]
    }));
    assert_eq!(code0, 200, "{v0}");
    assert_eq!(
        v0["clearances"]["board_enclosure"][0]["colliding"], false,
        "{}",
        v0["clearances"]
    );
    assert_eq!(v0["mounting_hole_alignment"]["items"][0]["status"], "ok");
    assert!(
        v0["mounting_hole_alignment"]["items"][0]["axis_offset_mm"]
            .as_f64()
            .unwrap()
            < 1e-5
    );
    assert!(
        v0["mounting_hole_alignment"]["items"][0]["axial_gap_mm"]
            .as_f64()
            .unwrap()
            .abs()
            < 1e-5
    );
    assert_eq!(v0["connector_alignment"][0]["status"], "ok");
    assert!(
        v0["connector_alignment"][0]["radial_offset_mm"]
            .as_f64()
            .unwrap()
            < 1e-5
    );
    assert_eq!(v0["optical_coupling"]["status"], "ok");
    assert!((v0["optical_coupling"]["gap_center_mm"].as_f64().unwrap() - 0.1).abs() < 1e-4);

    // 90 deg rotation around Z: the 30 mm board now spans Y in [-15, 15], colliding with +/-8 Y walls,
    // hole MH1 moves to (0, 11) (offset = hypot(11, 11) from (11, 0)), and J1 axis rotates by 90 deg.
    let (code90, v90) = post(&json!({
        "pcb": {
            "doc": pcb_val,
            "pose": { "position_mm": [5.0, -15.0, -5.0], "rotation_deg": [0.0, 0.0, 90.0] },
            "part_heights_mm": { "J1": 2.0, "D_SIPM": 1.0 }
        },
        "enclosure": base_enc,
        "connectors": [{
            "part_refdes": "J1",
            "opening_id": "OP_J1",
            "axis_local": [1.0, 0.0, 0.0],
            "mating_size_mm": [4.0, 2.0]
        }]
    }));
    assert_eq!(code90, 200, "{v90}");
    assert_eq!(v90["clearances"]["board_enclosure"][0]["colliding"], true);
    assert_eq!(
        v90["mounting_hole_alignment"]["items"][0]["status"],
        "misaligned"
    );
    let hole_off = v90["mounting_hole_alignment"]["items"][0]["axis_offset_mm"]
        .as_f64()
        .unwrap();
    assert!(
        (hole_off - 11.0_f64.hypot(11.0)).abs() < 1e-4,
        "got {hole_off}"
    );
    let ang_err = v90["connector_alignment"][0]["angle_error_deg"]
        .as_f64()
        .unwrap();
    assert!((ang_err - 90.0).abs() < 1e-4, "got {ang_err}");

    // 30 deg rotation around Z inside a larger box: standoff placed at exact rotated MH1 position aligns cleanly.
    let th = 30.0_f64.to_radians();
    let hx = 26.0 * th.cos() - 5.0 * th.sin();
    let hy = 26.0 * th.sin() + 5.0 * th.cos();
    let (code30, v30) = post(&json!({
        "pcb": {
            "doc": pcb_val,
            "pose": { "position_mm": [0.0, 0.0, -5.0], "rotation_deg": [0.0, 0.0, 30.0] },
            "part_heights_mm": { "J1": 2.0, "D_SIPM": 1.0 }
        },
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [80.0, 80.0, 20.0],
            "wall_thickness_mm": 2.0,
            "standoffs": [{
                "id": "ST30",
                "position_xy_mm": [hx, hy],
                "height_mm": 5.0,
                "outer_diameter_mm": 6.0,
                "hole_diameter_mm": 3.0,
                "base_face": "-z"
            }]
        }
    }));
    assert_eq!(code30, 200, "{v30}");
    assert_eq!(v30["mounting_hole_alignment"]["items"][0]["status"], "ok");
    assert!(
        v30["mounting_hole_alignment"]["items"][0]["axis_offset_mm"]
            .as_f64()
            .unwrap()
            < 1e-4
    );
}

#[test]
fn corrupt_stl_returns_clear_error_and_valid_stl_enclosure_works() {
    let crystal = json!({
        "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 4.0 },
        "pose": { "position_mm": [0.0, 0.0, 0.0] }
    });

    // 1) Truncated binary STL (declares 5 triangles, only 10 bytes after header).
    let mut trunc = vec![0u8; 94];
    trunc[80..84].copy_from_slice(&5u32.to_le_bytes());
    let (c1, v1) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_base64": encode_base64(&trunc) }
    }));
    assert_eq!(c1, 422, "{v1}");
    assert!(v1["error"].as_str().unwrap().to_lowercase().contains("stl"));

    // 2) Malformed ASCII STL (facet with only 2 vertices).
    let bad_ascii = "solid bad\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nendloop\nendfacet\nendsolid bad\n";
    let (c2, v2) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_ascii": bad_ascii }
    }));
    assert_eq!(c2, 422, "{v2}");
    assert!(v2["error"].as_str().unwrap().to_lowercase().contains("stl"));

    // 3) ASCII STL with NaN coordinate.
    let nan_ascii = "solid bad\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex NaN 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid bad\n";
    let (c3, v3) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_ascii": nan_ascii }
    }));
    assert_eq!(c3, 422, "{v3}");

    // 4) Zero-triangle binary STL.
    let zero_bin = vec![0u8; 84];
    let (c4, v4) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_base64": encode_base64(&zero_bin) }
    }));
    assert_eq!(c4, 422, "{v4}");

    // 5) Invalid base64.
    let (c5, v5) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_base64": "!!!not-base64!!!" }
    }));
    assert_eq!(c5, 422, "{v5}");

    // 6) Non-watertight (open) binary STL: a box missing its +Z cap (10 triangles instead of 12).
    let mut open_box = box_mesh(20.0, 20.0, 20.0).unwrap();
    open_box.triangles.truncate(10);
    let (c6, v6) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_base64": encode_base64(&open_box.to_binary_stl()) }
    }));
    assert_eq!(c6, 422, "{v6}");
    assert!(
        v6["error"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("watertight"),
        "{v6}"
    );

    // 7) Valid watertight hollow STL enclosure (outer 24x24x24 minus inner cavity 20x20x20).
    let outer = box_mesh(24.0, 24.0, 24.0).unwrap();
    let cavity = box_mesh(20.0, 20.0, 20.0).unwrap();
    let hollow = mesh_difference(&outer, &cavity).unwrap();
    let (c7, v7) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_base64": encode_base64(&hollow.to_binary_stl()) }
    }));
    assert_eq!(c7, 200, "{v7}");
    assert_eq!(v7["clearances"]["crystal_enclosure"][0]["colliding"], false);
    assert!(
        (v7["clearances"]["crystal_enclosure"][0]["clearance_mm"]
            .as_f64()
            .unwrap()
            - 8.0)
            .abs()
            < 1e-3
    );
    assert_eq!(v7["light_path"]["verdict"], "no_direct_path_found");

    // 8) Valid watertight STL enclosure with a deliberate hole drilled through the +X wall
    //    -> omnidirectional ray scan catches the direct light path!
    let mut hole = box_mesh(6.0, 4.0, 4.0).unwrap();
    hole.translate([11.0, 0.0, 0.0]).unwrap();
    let holed = mesh_difference(&hollow, &hole).unwrap();
    let (c8, v8) = post(&json!({
        "crystal": crystal,
        "enclosure": { "kind": "stl", "stl_base64": encode_base64(&holed.to_binary_stl()) }
    }));
    assert_eq!(c8, 200, "{v8}");
    assert_eq!(v8["light_path"]["verdict"], "direct_path_found");
    assert!(v8["light_path"]["crystal_direct_paths"].as_u64().unwrap() > 0);
}

#[test]
fn representative_height_bodies_are_explicitly_marked_and_never_reported_as_exact() {
    let mut fps = BTreeMap::new();
    fps.insert("FP_OK".to_string(), make_fab_footprint("FP_OK", 4.0, 4.0));
    fps.insert(
        "FP_EMPTY".to_string(),
        DocFootprint {
            name: "FP_EMPTY".to_string(),
            description: String::new(),
            tags: Vec::new(),
            pads: vec![DocPad {
                num: "1".to_string(),
                kind: df_pcb::PadKind::Smd,
                shape: df_pcb::PadShape::Circle,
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
        },
    );

    let pcb = make_test_pcb(
        24.0,
        12.0,
        1.6,
        vec![
            make_part("p-ex", "R_EXACT", "FP_OK", 6.0, 6.0, 0.0),
            make_part("p-est", "R_EST", "FP_OK", 14.0, 6.0, 0.0),
            make_part("p-no", "R_NOBODY", "FP_EMPTY", 20.0, 6.0, 0.0),
        ],
        fps,
        Vec::new(),
    );

    let (code, v) = post(&json!({
        "pcb": {
            "doc": serde_json::to_value(&pcb).unwrap(),
            "pose": { "position_mm": [-12.0, -6.0, -4.0] },
            "part_heights_mm": { "R_EXACT": 1.0 }
        },
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [30.0, 20.0, 12.0],
            "wall_thickness_mm": 2.0
        }
    }));
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["summary"]["uses_representative_dimensions"], true);
    assert_eq!(v["summary"]["representative_part_refdes"], json!(["R_EST"]));
    assert_eq!(
        v["summary"]["skipped_parts_without_body"],
        json!(["R_NOBODY"])
    );

    let pairs = v["clearances"]["part_enclosure"].as_array().unwrap();
    let est = pairs.iter().find(|p| p["item_a"] == "part:R_EST").unwrap();
    let exact = pairs
        .iter()
        .find(|p| p["item_a"] == "part:R_EXACT")
        .unwrap();
    assert_eq!(est["is_representative"], true);
    assert_eq!(est["measurement_basis"], "representative");
    assert!(est["measurement_label"]["tr"]
        .as_str()
        .unwrap()
        .contains("temsilî ölçü"));
    assert_eq!(exact["is_representative"], false);
    assert_eq!(exact["measurement_basis"], "exact");
    assert_eq!(
        v["clearances"]["min_clearance_exact_only"]["is_representative"],
        false
    );
}

#[test]
fn flush_sided_overlap_is_a_collision_and_flush_contact_is_not() {
    // Part and crystal share the same 4x4 mm plan, so no vertex is strictly inside the other body
    // and no edge crosses a face. Part top is at z = 1.6 + 4.0 = 5.6 mm.
    let mut fps = BTreeMap::new();
    fps.insert("BOX4".to_string(), make_fab_footprint("BOX4", 4.0, 4.0));
    let parts = vec![make_part("p-1", "R1", "BOX4", 6.0, 5.0, 0.0)];
    let pcb = make_test_pcb(20.0, 10.0, 1.6, parts, fps, Vec::new());
    let pcb = serde_json::to_value(&pcb).unwrap();
    for (z_bottom, colliding, clearance) in
        [(5.5, true, -0.1), (5.6, false, 0.0), (5.7, false, 0.1)]
    {
        let (code, v) = post(&json!({
            "crystal": {
                "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 4.0 },
                "pose": { "position_mm": [6.0, 5.0, z_bottom + 2.0] }
            },
            "pcb": { "doc": pcb, "part_heights_mm": { "R1": 4.0 } }
        }));
        assert_eq!(code, 200, "{v}");
        let pc = &v["clearances"]["part_crystal"][0];
        assert_eq!(pc["colliding"], colliding, "{pc}");
        assert!(
            (pc["clearance_mm"].as_f64().unwrap() - clearance).abs() < 1e-4,
            "expected {clearance}, got {pc}"
        );
    }
}

#[test]
fn seated_board_can_pass_and_sunk_board_collides_with_standoff() {
    let holes = vec![DocCutout::hole("MH1", [4.0, 5.0], 3.2, false)];
    let pcb = make_test_pcb(30.0, 10.0, 1.6, Vec::new(), BTreeMap::new(), holes);
    let pcb = serde_json::to_value(&pcb).unwrap();
    let check = |board_z: f64| {
        let (code, v) = post(&json!({
            "pcb": { "doc": pcb, "pose": { "position_mm": [-15.0, -5.0, board_z] } },
            "enclosure": {
                "kind": "parametric",
                "inner_size_mm": [36.0, 16.0, 20.0],
                "wall_thickness_mm": 2.0,
                "standoffs": [{
                    "id": "ST1", "position_xy_mm": [-11.0, 0.0], "height_mm": 5.0,
                    "outer_diameter_mm": 6.0, "hole_diameter_mm": 3.0
                }]
            }
        }));
        assert_eq!(code, 200, "{v}");
        v
    };
    // Standoff top is at z = -10 + 5 = -5 mm; the nearest wall is 18 - 15 = 3 mm away.
    let seated = check(-5.0);
    let contact = &seated["clearances"]["board_standoff"][0];
    assert_eq!(contact["colliding"], false, "{contact}");
    assert_eq!(contact["clearance_mm"], 0.0, "{contact}");
    let min = &seated["clearances"]["min_clearance"]["clearance_mm"];
    assert!((min.as_f64().unwrap() - 3.0).abs() < 1e-6, "{min}");
    assert_eq!(seated["summary"]["passed"], true, "{}", seated["summary"]);

    let sunk = check(-5.1);
    let hit = &sunk["clearances"]["board_standoff"][0];
    assert_eq!(hit["colliding"], true, "{hit}");
    assert!(
        (hit["penetration_mm"].as_f64().unwrap() - 0.1).abs() < 1e-4,
        "{hit}"
    );
    assert_eq!(sunk["summary"]["passed"], false);
}

#[test]
fn attached_sipm_replaces_part_body_and_does_not_shadow_its_active_face() {
    // The estimated body of a 3x3 mm footprint is 1.2 mm high, above the 1.0 mm package.
    let mut fps = BTreeMap::new();
    fps.insert("SIPM".to_string(), make_fab_footprint("SIPM", 3.0, 3.0));
    let parts = vec![make_part("p-s1", "D_SIPM", "SIPM", 5.0, 5.0, 0.0)];
    let pcb = make_test_pcb(10.0, 10.0, 1.6, parts, fps, Vec::new());
    let (code, v) = post(&json!({
        "sipm": {
            "package_size_mm": [3.0, 3.0, 1.0],
            "active_area_mm": [2.0, 2.0],
            "active_face": "+z",
            "attach_to_pcb_part": "D_SIPM"
        },
        "pcb": {
            "doc": serde_json::to_value(&pcb).unwrap(),
            "pose": { "position_mm": [-5.0, -5.0, -5.0] }
        },
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [20.0, 20.0, 20.0],
            "wall_thickness_mm": 2.0,
            "openings": [{
                "id": "lid_hole", "wall": "+z", "center_uv_mm": [0.0, 0.0],
                "shape": { "kind": "circle", "diameter_mm": 2.0 }
            }]
        }
    }));
    assert_eq!(code, 200, "{v}");
    assert!(v["light_path"]["sipm_direct_paths"].as_u64().unwrap() > 0);
    assert_eq!(v["summary"]["uses_representative_dimensions"], false);
}

#[test]
fn board_cutout_that_cannot_be_cut_is_reported_and_never_passes() {
    // MH_EDGE crosses the board outline; MH_OK does not. The document check refuses such a cutout,
    // so it can only arrive through the request's own `mounting_holes`.
    let holes = vec![DocCutout::hole("MH_OK", [10.0, 5.0], 3.0, false)];
    let pcb = make_test_pcb(20.0, 10.0, 1.6, Vec::new(), BTreeMap::new(), holes);
    let (code, v) = post(&json!({ "pcb": {
        "doc": serde_json::to_value(&pcb).unwrap(),
        "mounting_holes": [{ "id": "MH_EDGE", "center_mm": [0.0, 5.0], "diameter_mm": 3.0 }]
    } }));
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["summary"]["omitted_board_cutouts"], json!(["MH_EDGE"]));
    assert_eq!(v["summary"]["passed"], false);
    // The good hole is still cut: 24-sided polygon area = 12 r^2 sin(15 deg).
    let hole = 12.0 * 1.5 * 1.5 * 15.0_f64.to_radians().sin();
    let volume = v["bodies"][0]["volume_mm3"].as_f64().unwrap();
    assert!((volume - (200.0 - hole) * 1.6).abs() < 1e-3, "{volume}");
}

#[test]
fn shipped_project_and_tia_carrier_run_end_to_end_over_http() {
    let raw_proj =
        std::fs::read_to_string(root().join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
    let project: Value = serde_json::from_str(&raw_proj).unwrap();
    let carrier = PcbDoc::from_tia_carrier(2, true).unwrap();

    let (code, v) = post(&json!({
        "project": project,
        "coupling": { "nominal_thickness_mm": 0.0, "kind": "direct" },
        "pcb": {
            "doc": serde_json::to_value(&carrier).unwrap(),
            "pose": { "position_mm": [-20.0, -12.5, 11.35] }
        },
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [56.0, 38.0, 40.0],
            "wall_thickness_mm": 2.0
        }
    }));
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["schema"], ASSEMBLY_CHECK_SCHEMA);
    assert!(
        (v["optical_coupling"]["overlap_pct_of_crystal"]
            .as_f64()
            .unwrap()
            - 100.0)
            .abs()
            < 1e-4
    );
    assert!((v["optical_coupling"]["gap_center_mm"].as_f64().unwrap()).abs() < 1e-4);
    assert_eq!(v["light_path"]["verdict"], "no_direct_path_found");
    assert!(!v["clearances"]["part_enclosure"]
        .as_array()
        .unwrap()
        .is_empty());

    // Bounds & error handling checks
    let (c_bad_wall, _) = post(&json!({
        "enclosure": {
            "kind": "parametric",
            "inner_size_mm": [20.0, 20.0, 20.0],
            "wall_thickness_mm": -1.0
        }
    }));
    assert_eq!(c_bad_wall, 400);

    let (c_empty, _) = post(&json!({}));
    assert_eq!(c_empty, 422);
}

#[test]
fn closest_point_on_triangle_handles_degenerate_and_vanishing_denominators() {
    let assert_near = |got: [f64; 3], expected: [f64; 3], label: &str| {
        assert!(got.iter().all(|c| c.is_finite()), "{label}: {got:?}");
        let err = norm3(sub3(got, expected));
        assert!(
            err < 1e-12,
            "{label}: expected {expected:?}, got {got:?} (err = {err})"
        );
    };

    // 1) Zero-length edge a == b with dot(ac, p - a) > 0: previously entered vc == 0, d1 == 0,
    //    d3 == 0 and divided 0.0 / 0.0 -> NaN.
    let a = [0.0, 0.0, 0.0];
    let c = [2.0, 0.0, 0.0];
    assert_near(
        closest_point_on_triangle([0.5, 1.0, 0.0], a, a, c),
        [0.5, 0.0, 0.0],
        "a == b interior of ac",
    );
    assert_near(
        closest_point_on_triangle([3.0, 0.0, 0.0], a, a, c),
        c,
        "a == b past c",
    );
    assert_near(
        closest_point_on_triangle([-1.0, 2.0, 0.0], a, a, c),
        a,
        "a == b before a",
    );

    // 2) Other zero-length edge permutations: a == c, b == c, near-coincident b ~= c, a == b == c.
    assert_near(
        closest_point_on_triangle([1.2, 0.5, -0.5], a, c, a),
        [1.2, 0.0, 0.0],
        "a == c",
    );
    assert_near(
        closest_point_on_triangle([0.7, -1.0, 2.0], a, c, c),
        [0.7, 0.0, 0.0],
        "b == c",
    );
    assert_near(
        closest_point_on_triangle([1.0, 1.0, 0.0], a, c, [2.0, 1e-16, 0.0]),
        [1.0, 0.0, 0.0],
        "near-coincident b ~= c",
    );
    let pt = [1.0, -2.0, 3.0];
    assert_near(
        closest_point_on_triangle([4.0, 5.0, 6.0], pt, pt, pt),
        pt,
        "a == b == c",
    );

    // 3) Collinear distinct vertices and subnormal-area triangle (va + vb + vc == 0).
    let b_col = [1.0, 0.0, 0.0];
    let c_col = [3.0, 0.0, 0.0];
    assert_near(
        closest_point_on_triangle([2.0, 1.0, 0.0], a, b_col, c_col),
        [2.0, 0.0, 0.0],
        "collinear on bc",
    );
    let b_tilt = [1.0, 0.3, 0.7];
    let c_tilt = [2.0, 0.6, 1.4];
    assert_near(
        closest_point_on_triangle([1.5, 0.45, 1.05], a, b_tilt, c_tilt),
        [1.5, 0.45, 1.05],
        "tilted collinear",
    );
    let tiny = closest_point_on_triangle(
        [0.3e-100, 0.3e-100, 1.0],
        a,
        [1e-100, 0.0, 0.0],
        [0.0, 1e-100, 0.0],
    );
    assert_near(tiny, [0.0, 0.0, 0.0], "subnormal area underflow");

    // 4) Non-degenerate triangle: interior, edges, vertices, and far-point cancellation guard.
    let v0 = [0.0, 0.0, 0.0];
    let v1 = [2.0, 0.0, 0.0];
    let v2 = [0.0, 2.0, 0.0];
    assert_near(
        closest_point_on_triangle([0.5, 0.5, 3.0], v0, v1, v2),
        [0.5, 0.5, 0.0],
        "interior projection",
    );
    assert_near(
        closest_point_on_triangle([1.0, -1.0, 2.0], v0, v1, v2),
        [1.0, 0.0, 0.0],
        "edge ab",
    );
    assert_near(
        closest_point_on_triangle([-1.0, 1.0, 2.0], v0, v1, v2),
        [0.0, 1.0, 0.0],
        "edge ac",
    );
    assert_near(
        closest_point_on_triangle([2.0, 2.0, -1.0], v0, v1, v2),
        [1.0, 1.0, 0.0],
        "edge bc",
    );
    assert_near(
        closest_point_on_triangle([-1.0, -1.0, 0.0], v0, v1, v2),
        v0,
        "vertex a",
    );
    assert_near(
        closest_point_on_triangle([3.0, -1.0, 0.0], v0, v1, v2),
        v1,
        "vertex b",
    );
    assert_near(
        closest_point_on_triangle([-1.0, 3.0, 0.0], v0, v1, v2),
        v2,
        "vertex c",
    );
    let far_q = closest_point_on_triangle(
        [-1e16, -1e16, 1e16],
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 1.0],
        [0.0, 1.0, 1.0],
    );
    assert!(far_q.iter().all(|x| x.is_finite()), "far_q = {far_q:?}");

    // 5) MeshBvh distance with a degenerate triangle does not propagate NaN/Inf.
    let deg_mesh = TriMesh {
        vertices: vec![a, a, c],
        triangles: vec![[0, 1, 2]],
    };
    let deg_bvh = MeshBvh::build(&deg_mesh);
    let (d, q) = deg_bvh.closest_point([0.5, 1.0, 0.0]).unwrap();
    assert!(d.is_finite() && (d - 1.0).abs() < 1e-12, "d = {d}");
    assert_near(q, [0.5, 0.0, 0.0], "bvh degenerate tri");

    let other_mesh = TriMesh {
        vertices: vec![[0.5, 1.0, 0.0], [1.5, 1.0, 0.0], [1.0, 2.0, 0.0]],
        triangles: vec![[0, 1, 2]],
    };
    let other_bvh = MeshBvh::build(&other_mesh);
    let (min_d, pa, pb) = bvh_min_distance(&deg_bvh, &other_bvh).unwrap();
    assert!(
        min_d.is_finite() && (min_d - 1.0).abs() < 1e-12,
        "min_d = {min_d}"
    );
    assert!(pa.iter().all(|x| x.is_finite()));
    assert!(pb.iter().all(|x| x.is_finite()));
}
