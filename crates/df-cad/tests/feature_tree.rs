use df_cad::{
    box_mesh, chamfer_mesh, chamfer_polygon_2d, circular_pattern, extrude_polygon, grid_pattern,
    hex_prism_mesh, linear_pattern, regular_ring_revolve_volume_mm3, revolve_analytical_volume_mm3,
    revolve_polygon, sketch_area_mm2, Axis3, BooleanOp, BooleanOptions, ChamferSelection,
    FeatureStep, FeatureTree, MeshValidation, ParamChamferSelection, ParamExpr, ParamPrimitive,
    PatternMerge, Sketch2D, SketchPlane, TriMesh, CAD_FEATURE_TREE_SCHEMA_VERSION,
};
use df_cad_bridge::parse_stl_bytes;
use df_schema::ParameterDef;
use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn assert_watertight(mesh: &TriMesh, label: &str) -> MeshValidation {
    let v = mesh.validate();
    assert!(
        v.is_manifold,
        "{label}: expected manifold mesh, got {v:?}, issues: {:?}",
        v.issues()
    );
    assert!(
        v.is_watertight,
        "{label}: expected watertight mesh, got {v:?}, issues: {:?}",
        v.issues()
    );
    assert_eq!(v.boundary_edges, 0, "{label}: boundary edges");
    assert_eq!(v.non_manifold_edges, 0, "{label}: non-manifold edges");
    assert_eq!(
        v.inconsistent_winding_edges, 0,
        "{label}: inconsistent winding edges"
    );
    assert_eq!(v.non_manifold_vertices, 0, "{label}: non-manifold vertices");
    assert_eq!(v.degenerate_triangles, 0, "{label}: degenerate triangles");
    assert_eq!(v.isolated_vertices, 0, "{label}: isolated vertices");
    assert!(v.signed_volume_mm3 > 0.0, "{label}: positive signed volume");
    v
}

fn assert_rel_close(actual: f64, expected: f64, rel_tol: f64, label: &str) {
    let denom = expected.abs().max(1.0);
    let rel = (actual - expected).abs() / denom;
    assert!(
        rel <= rel_tol,
        "{label}: actual={actual:.9}, expected={expected:.9}, rel_err={rel:.3e} > {rel_tol:.3e}"
    );
}

fn assert_bounds_close(
    mesh: &TriMesh,
    expected_min: [f64; 3],
    expected_max: [f64; 3],
    tol: f64,
    label: &str,
) {
    let (bmin, bmax) = mesh.bounds_mm();
    for k in 0..3 {
        assert!(
            (bmin[k] - expected_min[k]).abs() <= tol,
            "{label}: min[{k}] actual={} expected={}",
            bmin[k],
            expected_min[k]
        );
        assert!(
            (bmax[k] - expected_max[k]).abs() <= tol,
            "{label}: max[{k}] actual={} expected={}",
            bmax[k],
            expected_max[k]
        );
    }
}

#[test]
fn extrude_convex_concave_and_holed_sketches_exact_volume_and_topology() {
    // 1. Rectangle with two interior cutout holes (genus 2 -> Euler characteristic -2).
    let outer = [[-10.0, -6.0], [10.0, -6.0], [10.0, 6.0], [-10.0, 6.0]];
    // Intentionally supply hole 0 CCW and hole 1 CW to verify orientation canonicalization.
    let hole0 = vec![[-6.0, -2.0], [-2.0, -2.0], [-2.0, 2.0], [-6.0, 2.0]];
    let hole1 = vec![[2.0, -3.0], [2.0, 3.0], [7.0, 3.0], [7.0, -3.0]];
    let holes = vec![hole0, hole1];

    let net_area = sketch_area_mm2(&outer, &holes).unwrap();
    assert_rel_close(net_area, 194.0, 1e-12, "two-hole sketch net area");

    let mesh = extrude_polygon(&outer, &holes, 8.0, SketchPlane::Xy, true).unwrap();
    let v = assert_watertight(&mesh, "extrude_two_holes");
    assert_eq!(v.connected_components, 1);
    assert_eq!(v.euler_characteristic, -2);
    assert_rel_close(v.signed_volume_mm3, 1552.0, 1e-11, "two-hole extrude vol");
    assert_rel_close(v.surface_area_mm2, 1204.0, 1e-11, "two-hole extrude area");
    assert_bounds_close(
        &mesh,
        [-10.0, -6.0, -4.0],
        [10.0, 6.0, 4.0],
        1e-12,
        "bounds",
    );

    // 2. Concave L-shape (passed CW) extruded across all three principal sketch planes.
    let l_shape_cw = [
        [0.0, 0.0],
        [0.0, 10.0],
        [4.0, 10.0],
        [4.0, 4.0],
        [10.0, 4.0],
        [10.0, 0.0],
    ];
    for (plane, exp_max) in [
        (SketchPlane::Xy, [10.0, 10.0, 5.0]),
        (SketchPlane::Xz, [10.0, 5.0, 10.0]),
        (SketchPlane::Yz, [5.0, 10.0, 10.0]),
    ] {
        let m = extrude_polygon(&l_shape_cw, &[], 5.0, plane, false).unwrap();
        let vm = assert_watertight(&m, &format!("extrude_l_{plane:?}"));
        assert_eq!(vm.connected_components, 1);
        assert_eq!(vm.euler_characteristic, 2);
        assert_rel_close(vm.signed_volume_mm3, 320.0, 1e-11, "L extrude vol");
        assert_rel_close(vm.surface_area_mm2, 328.0, 1e-11, "L extrude area");
        assert_bounds_close(&m, [0.0, 0.0, 0.0], exp_max, 1e-12, "L bounds");
    }

    // 3. 2D corner-chamfered rectangle extruded.
    let cham_2d =
        chamfer_polygon_2d(&[[-5.0, -4.0], [5.0, -4.0], [5.0, 4.0], [-5.0, 4.0]], 1.0).unwrap();
    assert_eq!(cham_2d.len(), 8);
    let m_cham = extrude_polygon(&cham_2d, &[], 6.0, SketchPlane::Xy, false).unwrap();
    let vc = assert_watertight(&m_cham, "extrude_chamfered_2d");
    assert_eq!(vc.euler_characteristic, 2);
    assert_rel_close(vc.signed_volume_mm3, 468.0, 1e-11, "2D chamfer extrude vol");
}

#[test]
fn revolve_full_partial_axis_touching_and_pappus_convergence() {
    // 1. Axis-touching full cylinder (360 deg).
    let cyl_prof = [[0.0, 0.0], [5.0, 0.0], [5.0, 12.0], [0.0, 12.0]];
    let cyl = revolve_polygon(&cyl_prof, &[], 360.0, 32, Axis3::Z).unwrap();
    let v_cyl = assert_watertight(&cyl, "revolve_cylinder");
    assert_eq!(v_cyl.connected_components, 1);
    assert_eq!(v_cyl.euler_characteristic, 2);
    let exp_cyl_poly = regular_ring_revolve_volume_mm3(0.0, 5.0, 12.0, 32).unwrap();
    assert_rel_close(
        v_cyl.signed_volume_mm3,
        exp_cyl_poly,
        1e-11,
        "revolve cylinder polygonal vol",
    );
    assert_bounds_close(
        &cyl,
        [-5.0, -5.0, 0.0],
        [5.0, 5.0, 12.0],
        1e-12,
        "cyl bounds",
    );

    // 2. Axis-touching full cone (360 deg).
    let cone_prof = [[0.0, 0.0], [6.0, 0.0], [0.0, 10.0]];
    let cone = revolve_polygon(&cone_prof, &[], 360.0, 48, Axis3::Z).unwrap();
    let v_cone = assert_watertight(&cone, "revolve_cone");
    assert_eq!(v_cone.connected_components, 1);
    assert_eq!(v_cone.euler_characteristic, 2);
    let exp_cone_poly = (1.0 / 3.0) * 0.5 * 48.0 * 36.0 * (TAU / 48.0).sin() * 10.0;
    assert_rel_close(
        v_cone.signed_volume_mm3,
        exp_cone_poly,
        1e-11,
        "revolve cone polygonal vol",
    );

    // 3. Off-axis stepped sleeve (genus 1 -> Euler 0) across X, Y, Z axes.
    let sleeve_prof = [
        [4.0, 0.0],
        [10.0, 0.0],
        [10.0, 3.0],
        [7.0, 3.0],
        [7.0, 10.0],
        [4.0, 10.0],
    ];
    let exp_sleeve = regular_ring_revolve_volume_mm3(4.0, 10.0, 3.0, 36).unwrap()
        + regular_ring_revolve_volume_mm3(4.0, 7.0, 7.0, 36).unwrap();
    for axis in [Axis3::X, Axis3::Y, Axis3::Z] {
        let s = revolve_polygon(&sleeve_prof, &[], 360.0, 36, axis).unwrap();
        let vs = assert_watertight(&s, &format!("revolve_sleeve_{axis:?}"));
        assert_eq!(vs.connected_components, 1);
        assert_eq!(vs.euler_characteristic, 0);
        assert_rel_close(vs.signed_volume_mm3, exp_sleeve, 1e-11, "sleeve vol");
    }

    // 4. Revolved profile with interior hole (hollow toroidal cavity: 2 genus-1 shells).
    let hollow_outer = [[5.0, 0.0], [11.0, 0.0], [11.0, 6.0], [5.0, 6.0]];
    let hollow_hole = vec![vec![[7.0, 2.0], [9.0, 2.0], [9.0, 4.0], [7.0, 4.0]]];
    let hollow = revolve_polygon(&hollow_outer, &hollow_hole, 360.0, 24, Axis3::Z).unwrap();
    let vh = assert_watertight(&hollow, "revolve_hollow_torus");
    assert_eq!(vh.connected_components, 2);
    assert_eq!(vh.euler_characteristic, 0);
    let exp_hollow = regular_ring_revolve_volume_mm3(5.0, 11.0, 6.0, 24).unwrap()
        - regular_ring_revolve_volume_mm3(7.0, 9.0, 2.0, 24).unwrap();
    assert_rel_close(vh.signed_volume_mm3, exp_hollow, 1e-11, "hollow torus vol");

    // 5. Partial revolutions: 90 deg off-axis arc and 180 deg axis-touching half-cylinder.
    let arc_prof = [[4.0, 0.0], [8.0, 0.0], [8.0, 5.0], [4.0, 5.0]];
    let arc90 = revolve_polygon(&arc_prof, &[], 90.0, 16, Axis3::Z).unwrap();
    let va = assert_watertight(&arc90, "revolve_90_arc");
    assert_eq!(va.connected_components, 1);
    assert_eq!(va.euler_characteristic, 2);
    let exp_arc90 = 0.25 * regular_ring_revolve_volume_mm3(4.0, 8.0, 5.0, 64).unwrap();
    assert_rel_close(va.signed_volume_mm3, exp_arc90, 1e-11, "90 deg arc vol");

    let half_cyl_prof = [[0.0, 0.0], [6.0, 0.0], [6.0, 10.0], [0.0, 10.0]];
    let half_cyl = revolve_polygon(&half_cyl_prof, &[], 180.0, 16, Axis3::Z).unwrap();
    let vhc = assert_watertight(&half_cyl, "revolve_180_half_cyl");
    assert_eq!(vhc.connected_components, 1);
    assert_eq!(vhc.euler_characteristic, 2);
    let exp_half_cyl = 0.5 * regular_ring_revolve_volume_mm3(0.0, 6.0, 10.0, 32).unwrap();
    assert_rel_close(
        vhc.signed_volume_mm3,
        exp_half_cyl,
        1e-11,
        "180 deg half cyl vol",
    );

    // 6. Quadratic O(1/N^2) convergence to Pappus's Centroid Theorem on a general quad profile.
    let trap = [[3.0, 0.0], [9.0, 0.0], [7.0, 6.0], [4.0, 8.0]];
    let v_pappus = revolve_analytical_volume_mm3(&trap, &[], 270.0).unwrap();
    let mut errs = Vec::new();
    for segs in [16usize, 32, 64] {
        let m = revolve_polygon(&trap, &[], 270.0, segs, Axis3::Z).unwrap();
        let vm = assert_watertight(&m, &format!("revolve_pappus_{segs}"));
        assert_eq!(vm.euler_characteristic, 2);
        errs.push((vm.signed_volume_mm3 - v_pappus).abs());
    }
    let ratio1 = errs[0] / errs[1];
    let ratio2 = errs[1] / errs[2];
    assert!(
        (3.85..=4.15).contains(&ratio1),
        "expected quadratic O(1/N^2) ratio ~4 (16->32), got {ratio1:.4}"
    );
    assert!(
        (3.90..=4.10).contains(&ratio2),
        "expected quadratic O(1/N^2) ratio ~4 (32->64), got {ratio2:.4}"
    );
    // Sanity check analytical Pappus formula against exact cylinder volume.
    let v_pappus_cyl = revolve_analytical_volume_mm3(&cyl_prof, &[], 360.0).unwrap();
    assert_rel_close(v_pappus_cyl, PI * 25.0 * 12.0, 1e-12, "pappus cylinder");
}

#[test]
fn chamfer_single_top_axis_and_all_edges_exact_analytical_volumes() {
    let opts = BooleanOptions::default();
    let b = box_mesh(12.0, 10.0, 8.0).unwrap(); // V0 = 960 mm^3

    // 1. Single vertical edge at (+6, +5, z): ΔV = 0.5 * d^2 * Z = 4.0 mm^3.
    let c_single = chamfer_mesh(
        &b,
        1.0,
        &ChamferSelection::BoundsBox {
            min_mm: [5.5, 4.5, -5.0],
            max_mm: [6.5, 5.5, 5.0],
        },
        30.0,
        &opts,
    )
    .unwrap();
    let v_single = assert_watertight(&c_single, "chamfer_single_edge");
    assert_eq!(v_single.euler_characteristic, 2);
    assert_rel_close(
        v_single.signed_volume_mm3,
        956.0,
        1e-9,
        "single edge chamfer",
    );

    // 2. All 4 vertical Z edges: ΔV = 2 * d^2 * Z = 16.0 mm^3.
    let c_z = chamfer_mesh(
        &b,
        1.0,
        &ChamferSelection::AxisAligned {
            axis: Axis3::Z,
            angle_tol_deg: 1.0,
        },
        30.0,
        &opts,
    )
    .unwrap();
    let v_z = assert_watertight(&c_z, "chamfer_z_edges");
    assert_eq!(v_z.euler_characteristic, 2);
    assert_rel_close(
        v_z.signed_volume_mm3,
        944.0,
        1e-9,
        "4 vertical edges chamfer",
    );

    // 3. Top 4 edges (and equivalent Plane/Bottom selectors): ΔV = (X + Y) d^2 - (4/3) d^3.
    let exp_top = 960.0 - ((12.0 + 10.0) * 1.0 - 4.0 / 3.0);
    let c_top = chamfer_mesh(
        &b,
        1.0,
        &ChamferSelection::Top { tol_mm: 1e-4 },
        30.0,
        &opts,
    )
    .unwrap();
    let v_top = assert_watertight(&c_top, "chamfer_top");
    assert_eq!(v_top.euler_characteristic, 2);
    assert_rel_close(
        v_top.signed_volume_mm3,
        exp_top,
        1e-9,
        "top 4 edges chamfer",
    );

    let c_bot = chamfer_mesh(
        &b,
        1.0,
        &ChamferSelection::Bottom { tol_mm: 1e-4 },
        30.0,
        &opts,
    )
    .unwrap();
    assert_rel_close(
        assert_watertight(&c_bot, "chamfer_bottom").signed_volume_mm3,
        exp_top,
        1e-9,
        "bottom 4 edges chamfer",
    );

    let c_plane = chamfer_mesh(
        &b,
        1.0,
        &ChamferSelection::Plane {
            point_mm: [0.0, 0.0, 4.0],
            normal: [0.0, 0.0, 1.0],
            tol_mm: 1e-4,
        },
        30.0,
        &opts,
    )
    .unwrap();
    assert_rel_close(
        assert_watertight(&c_plane, "chamfer_plane").signed_volume_mm3,
        exp_top,
        1e-9,
        "plane top chamfer",
    );

    // 4. All 12 box edges with d = 1.2 mm: V = X*Y*Z - 2*d^2*(X+Y+Z) + 6*d^3.
    let d = 1.2_f64;
    let exp_all = 960.0 - 2.0 * d * d * (12.0 + 10.0 + 8.0) + 6.0 * d * d * d;
    let c_all = chamfer_mesh(&b, d, &ChamferSelection::AllConvex, 30.0, &opts).unwrap();
    let v_all = assert_watertight(&c_all, "chamfer_all_12_edges");
    assert_eq!(v_all.euler_characteristic, 2);
    assert_rel_close(v_all.signed_volume_mm3, exp_all, 1e-8, "all 12 box edges");

    // 5. Hexagonal prism vertical 6 edges (120 deg interior corners -> ΔV = 6 * 0.5 * d^2 * sin(120°) * L).
    let hex = hex_prism_mesh(10.0, 12.0).unwrap();
    let v_hex0 = hex.signed_volume_mm3();
    let dh = 0.8_f64;
    let c_hex = chamfer_mesh(
        &hex,
        dh,
        &ChamferSelection::AxisAligned {
            axis: Axis3::Z,
            angle_tol_deg: 1.0,
        },
        30.0,
        &opts,
    )
    .unwrap();
    let v_hex = assert_watertight(&c_hex, "chamfer_hex_z");
    assert_eq!(v_hex.euler_characteristic, 2);
    let exp_hex = v_hex0 - 6.0 * 0.5 * dh * dh * (120.0_f64.to_radians().sin()) * 12.0;
    assert_rel_close(v_hex.signed_volume_mm3, exp_hex, 1e-8, "hex Z chamfer");

    // 6. Concave L-bracket step edge chamfer: zero gouging into the adjacent vertical wall.
    let l_outer = [
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 4.0],
        [4.0, 4.0],
        [4.0, 10.0],
        [0.0, 10.0],
    ];
    let l_mesh = extrude_polygon(&l_outer, &[], 6.0, SketchPlane::Xy, false).unwrap();
    let c_l = chamfer_mesh(
        &l_mesh,
        1.0,
        &ChamferSelection::BoundsBox {
            min_mm: [4.5, 3.5, 5.5],
            max_mm: [9.5, 4.5, 6.5],
        },
        30.0,
        &opts,
    )
    .unwrap();
    let vl = assert_watertight(&c_l, "chamfer_l_step_edge");
    assert_eq!(vl.euler_characteristic, 2);
    assert_rel_close(vl.signed_volume_mm3, 381.0, 1e-8, "L-bracket step chamfer");
}

#[test]
fn patterns_linear_grid_circular_disjoint_and_overlapping() {
    let opts = BooleanOptions::default();

    // 1. Disjoint centered 1D linear array (5 boxes).
    let unit = box_mesh(2.0, 2.0, 5.0).unwrap(); // V = 20
    let lin = linear_pattern(&unit, 5, [4.0, 0.0, 0.0], true, PatternMerge::Union, &opts).unwrap();
    let v_lin = assert_watertight(&lin, "linear_disjoint");
    assert_eq!(v_lin.connected_components, 5);
    assert_rel_close(v_lin.signed_volume_mm3, 100.0, 1e-11, "linear disjoint vol");
    assert_bounds_close(
        &lin,
        [-9.0, -1.0, -2.5],
        [9.0, 1.0, 2.5],
        1e-12,
        "lin bounds",
    );

    // 2. Overlapping 1D linear array merged via CSG Union.
    let bar = box_mesh(4.0, 3.0, 2.0).unwrap();
    let lin_ov =
        linear_pattern(&bar, 4, [2.5, 0.0, 0.0], false, PatternMerge::Union, &opts).unwrap();
    let v_ov = assert_watertight(&lin_ov, "linear_overlap_union");
    assert_eq!(v_ov.connected_components, 1);
    assert_eq!(v_ov.euler_characteristic, 2);
    assert_rel_close(v_ov.signed_volume_mm3, 69.0, 1e-9, "linear overlap vol");
    assert_bounds_close(
        &lin_ov,
        [-2.0, -1.5, -1.0],
        [9.5, 1.5, 1.0],
        1e-9,
        "lin_ov bounds",
    );

    // 3. Disjoint centered 2D 4x3 crystal grid array.
    let crystal = box_mesh(3.0, 3.0, 10.0).unwrap(); // V = 90
    let grid = grid_pattern(
        &crystal,
        4,
        3,
        [4.0, 0.0, 0.0],
        [0.0, 4.0, 0.0],
        true,
        PatternMerge::Compound,
        &opts,
    )
    .unwrap();
    let v_grid = assert_watertight(&grid, "grid_4x3");
    assert_eq!(v_grid.connected_components, 12);
    assert_rel_close(v_grid.signed_volume_mm3, 1080.0, 1e-11, "grid 4x3 vol");
    assert_bounds_close(
        &grid,
        [-7.5, -5.5, -5.0],
        [7.5, 5.5, 5.0],
        1e-12,
        "grid bounds",
    );

    // 4. Disjoint circular patterns: full 360 deg (count 6) and partial 180 deg arc (count 4).
    let mut lug = box_mesh(2.0, 2.0, 4.0).unwrap(); // V = 16
    lug.translate([10.0, 0.0, 0.0]).unwrap();
    let circ_full = circular_pattern(
        &lug,
        6,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        360.0,
        PatternMerge::Union,
        &opts,
    )
    .unwrap();
    let v_cf = assert_watertight(&circ_full, "circular_full_6");
    assert_eq!(v_cf.connected_components, 6);
    assert_rel_close(v_cf.signed_volume_mm3, 96.0, 1e-11, "circular 6 vol");

    let circ_arc = circular_pattern(
        &lug,
        4,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        180.0,
        PatternMerge::Union,
        &opts,
    )
    .unwrap();
    let v_ca = assert_watertight(&circ_arc, "circular_arc_180_4");
    assert_eq!(v_ca.connected_components, 4);
    assert_rel_close(v_ca.signed_volume_mm3, 64.0, 1e-11, "circular arc 4 vol");

    // 5. Overlapping circular pattern forming an exact symmetric cross (2 bars at 0° and 90°).
    let cross_bar = box_mesh(10.0, 2.0, 3.0).unwrap();
    let cross = circular_pattern(
        &cross_bar,
        2,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        90.0,
        PatternMerge::Union,
        &opts,
    )
    .unwrap();
    let v_cr = assert_watertight(&cross, "circular_overlap_cross");
    assert_eq!(v_cr.connected_components, 1);
    assert_eq!(v_cr.euler_characteristic, 2);
    assert_rel_close(v_cr.signed_volume_mm3, 108.0, 1e-9, "cross union vol");
}

fn expected_scintillator_housing_volume(p: &BTreeMap<String, f64>) -> f64 {
    let hx = p["housing_x"];
    let hy = p["housing_y"];
    let hh = p["housing_h"];
    let cd = p["chamfer_d"];
    let cols = p["cols"];
    let rows = p["rows"];
    let cw = p["crystal_w"];
    let ch = p["crystal_h"];
    let r_in = p["flange_r_in"];
    let r_out = p["flange_r_out"];
    let ft = p["flange_t"];
    let bc = p["bolt_count"];
    let br = p["bolt_r"];

    let v_outer = hx * hy * hh;
    let v_chamfer = (hx + hy) * cd * cd - (4.0 / 3.0) * cd * cd * cd;
    let v_wells = cols * rows * cw * cw * ch;
    let v_collar = regular_ring_revolve_volume_mm3(r_in, r_out, ft, 24).unwrap();
    let v_bolts = bc * 0.5 * 16.0 * br * br * (TAU / 16.0).sin() * ft;
    v_outer - v_chamfer - v_wells + v_collar - v_bolts
}

#[test]
fn parametric_feature_tree_regeneration_and_determinism() {
    let path = repo_root().join("examples/cad/scintillator_array_housing.dfcad_tree.json");
    let raw = fs::read_to_string(&path).expect("read scintillator_array_housing.dfcad_tree.json");
    let tree: FeatureTree =
        serde_json::from_str(&raw).expect("parse scintillator_array_housing.dfcad_tree.json");

    // 1. Baseline rebuild + analytical volume & topology verification.
    let base = tree.rebuild().expect("baseline rebuild");
    assert_eq!(base.output_id, "final_housing");
    assert_eq!(base.step_reports.len(), 12);
    assert_rel_close(base.resolved_parameters["pitch"], 5.0, 1e-12, "pitch");
    assert_rel_close(
        base.resolved_parameters["housing_x"],
        15.0,
        1e-12,
        "housing_x",
    );
    assert_rel_close(
        base.resolved_parameters["housing_y"],
        15.0,
        1e-12,
        "housing_y",
    );
    assert_rel_close(
        base.resolved_parameters["housing_h"],
        16.0,
        1e-12,
        "housing_h",
    );

    let v_base = assert_watertight(&base.mesh, "baseline_housing");
    assert_eq!(v_base.connected_components, 1);
    assert_eq!(v_base.euler_characteristic, -6); // genus 4 (4 bolt through-holes)
    let exp_base = expected_scintillator_housing_volume(&base.resolved_parameters);
    assert_rel_close(
        v_base.signed_volume_mm3,
        exp_base,
        1e-7,
        "baseline housing exact volume",
    );
    assert_bounds_close(
        &base.mesh,
        [-13.0, -13.0, -3.0],
        [13.0, 13.0, 16.0],
        1e-6,
        "baseline housing bounds",
    );

    // 2. Bit-for-bit deterministic regeneration.
    let base_repeat = tree.rebuild().expect("repeat baseline rebuild");
    assert_eq!(base.mesh, base_repeat.mesh);

    // 3. Parametric regeneration #1: larger crystals, deeper wells, heavier chamfer, 6 bolts.
    let mut ov1 = BTreeMap::new();
    ov1.insert("crystal_w".to_string(), 5.0);
    ov1.insert("crystal_h".to_string(), 14.0);
    ov1.insert("chamfer_d".to_string(), 1.6);
    ov1.insert("bolt_count".to_string(), 6.0);
    ov1.insert("flange_r_out".to_string(), 16.5);
    ov1.insert("bolt_pcd_r".to_string(), 14.0);

    let regen1 = tree.rebuild_with_overrides(&ov1).expect("regen1 rebuild");
    assert_rel_close(
        regen1.resolved_parameters["pitch"],
        6.0,
        1e-12,
        "regen1 pitch",
    );
    assert_rel_close(
        regen1.resolved_parameters["housing_x"],
        17.0,
        1e-12,
        "regen1 housing_x",
    );
    assert_rel_close(
        regen1.resolved_parameters["housing_h"],
        18.0,
        1e-12,
        "regen1 housing_h",
    );
    let v_r1 = assert_watertight(&regen1.mesh, "regen1_housing");
    assert_eq!(v_r1.connected_components, 1);
    assert_eq!(v_r1.euler_characteristic, -10); // genus 6 (6 bolt through-holes)
    let exp_r1 = expected_scintillator_housing_volume(&regen1.resolved_parameters);
    assert_rel_close(v_r1.signed_volume_mm3, exp_r1, 1e-7, "regen1 exact volume");
    assert_bounds_close(
        &regen1.mesh,
        [-16.5, -16.5, -3.0],
        [16.5, 16.5, 18.0],
        1e-6,
        "regen1 bounds",
    );

    // 4. Parametric regeneration #2: asymmetric 3x2 crystal array.
    let mut ov2 = BTreeMap::new();
    ov2.insert("cols".to_string(), 3.0);
    ov2.insert("rows".to_string(), 2.0);
    ov2.insert("flange_r_out".to_string(), 17.0);
    ov2.insert("bolt_pcd_r".to_string(), 14.5);

    let regen2 = tree.rebuild_with_overrides(&ov2).expect("regen2 rebuild");
    assert_rel_close(
        regen2.resolved_parameters["housing_x"],
        20.0,
        1e-12,
        "regen2 housing_x",
    );
    assert_rel_close(
        regen2.resolved_parameters["housing_y"],
        15.0,
        1e-12,
        "regen2 housing_y",
    );
    let v_r2 = assert_watertight(&regen2.mesh, "regen2_3x2_housing");
    assert_eq!(v_r2.connected_components, 1);
    assert_eq!(v_r2.euler_characteristic, -6);
    let exp_r2 = expected_scintillator_housing_volume(&regen2.resolved_parameters);
    assert_rel_close(
        v_r2.signed_volume_mm3,
        exp_r2,
        1e-7,
        "regen2 3x2 exact volume",
    );

    // 5. Restoring original parameter values reproduces baseline bit-for-bit.
    let mut restore = BTreeMap::new();
    restore.insert("cols".to_string(), 2.0);
    restore.insert("rows".to_string(), 2.0);
    let restored = tree
        .rebuild_with_overrides(&restore)
        .expect("restored baseline");
    assert_eq!(restored.mesh, base.mesh);

    // 6. Feature suppression: suppressing bolt hole generator cleanly removes all bolt holes.
    let mut no_bolts = tree.clone();
    no_bolts.set_suppressed("bolt_hole_local", true).unwrap();
    let nb_build = no_bolts.rebuild().expect("rebuild without bolts");
    let v_nb = assert_watertight(&nb_build.mesh, "suppressed_bolts");
    assert_eq!(v_nb.euler_characteristic, 2); // genus 0 with no through-holes
    let bolt_vol = 4.0 * 0.5 * 16.0 * 1.0 * (TAU / 16.0).sin() * 3.0;
    assert_rel_close(
        v_nb.signed_volume_mm3,
        exp_base + bolt_vol,
        1e-7,
        "suppressed bolts volume",
    );

    // Suppressing the chamfer modifier restores exact unchamfered volume.
    let mut no_chamfer = tree.clone();
    no_chamfer
        .set_suppressed("housing_chamfered", true)
        .unwrap();
    let nc_build = no_chamfer.rebuild().expect("rebuild without chamfer");
    let v_nc = assert_watertight(&nc_build.mesh, "suppressed_chamfer");
    let chamfer_vol = (15.0 + 15.0) * 1.2 * 1.2 - (4.0 / 3.0) * 1.2_f64.powi(3);
    assert_rel_close(
        v_nc.signed_volume_mm3,
        exp_base + chamfer_vol,
        1e-7,
        "suppressed chamfer volume",
    );

    // 7. Binary STL roundtrip preserves watertight topology, genus, and f32-level volume.
    let stl_bytes = base.mesh.to_binary_stl();
    let loaded = parse_stl_bytes(&stl_bytes, "scintillator_array_housing.stl", "mm").unwrap();
    let welded = TriMesh::from_loaded_mesh(&loaded, 1e-4).unwrap();
    let vw = assert_watertight(&welded, "housing_stl_roundtrip");
    assert_eq!(vw.euler_characteristic, -6);
    assert_rel_close(
        vw.signed_volume_mm3,
        exp_base,
        1e-4,
        "housing stl roundtrip vol",
    );
}

#[test]
fn feature_tree_invalid_inputs_and_edge_cases_never_panic() {
    let opts = BooleanOptions::default();

    // Invalid 2D sketches (self-intersecting hourglass, zero area, hole outside, overlapping holes, NaN).
    let hourglass = [[0.0, 0.0], [4.0, 4.0], [4.0, 0.0], [0.0, 4.0]];
    assert!(extrude_polygon(&hourglass, &[], 5.0, SketchPlane::Xy, false).is_err());
    assert!(extrude_polygon(
        &[[0.0, 0.0], [2.0, 0.0], [4.0, 0.0]],
        &[],
        5.0,
        SketchPlane::Xy,
        false
    )
    .is_err());
    assert!(extrude_polygon(
        &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
        &[vec![[5.0, 5.0], [6.0, 5.0], [6.0, 6.0], [5.0, 6.0]]],
        5.0,
        SketchPlane::Xy,
        false
    )
    .is_err());
    assert!(extrude_polygon(
        &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
        &[
            vec![[2.0, 2.0], [6.0, 2.0], [6.0, 6.0], [2.0, 6.0]],
            vec![[4.0, 4.0], [8.0, 4.0], [8.0, 8.0], [4.0, 8.0]],
        ],
        5.0,
        SketchPlane::Xy,
        false
    )
    .is_err());
    assert!(extrude_polygon(
        &[[0.0, 0.0], [f64::NAN, 0.0], [1.0, 1.0]],
        &[],
        5.0,
        SketchPlane::Xy,
        false
    )
    .is_err());
    assert!(extrude_polygon(
        &[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0]],
        &[],
        0.0,
        SketchPlane::Xy,
        false
    )
    .is_err());

    // Invalid revolve inputs (negative r, hole on axis, bad angle/segments).
    assert!(revolve_polygon(
        &[[-1.0, 0.0], [2.0, 0.0], [2.0, 2.0], [-1.0, 2.0]],
        &[],
        360.0,
        16,
        Axis3::Z
    )
    .is_err());
    assert!(revolve_polygon(
        &[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0], [0.0, 5.0]],
        &[],
        360.0,
        2,
        Axis3::Z
    )
    .is_err());
    assert!(revolve_polygon(
        &[[1.0, 0.0], [5.0, 0.0], [5.0, 5.0], [1.0, 5.0]],
        &[],
        400.0,
        16,
        Axis3::Z
    )
    .is_err());
    assert!(revolve_polygon(
        &[[1.0, 0.0], [5.0, 0.0], [5.0, 5.0], [1.0, 5.0]],
        &[],
        0.0,
        16,
        Axis3::Z
    )
    .is_err());

    // Invalid chamfer inputs (bad distance, excessive distance eliminating solid, empty match, open mesh).
    let cube = box_mesh(4.0, 4.0, 4.0).unwrap();
    assert!(chamfer_mesh(&cube, 0.0, &ChamferSelection::AllConvex, 30.0, &opts).is_err());
    assert!(chamfer_mesh(&cube, f64::NAN, &ChamferSelection::AllConvex, 30.0, &opts).is_err());
    assert!(chamfer_mesh(&cube, 10.0, &ChamferSelection::AllConvex, 30.0, &opts).is_err());
    assert!(chamfer_mesh(
        &cube,
        0.5,
        &ChamferSelection::BoundsBox {
            min_mm: [100.0, 100.0, 100.0],
            max_mm: [110.0, 110.0, 110.0],
        },
        30.0,
        &opts
    )
    .is_err());
    let mut open = cube.clone();
    open.triangles.pop();
    assert!(chamfer_mesh(&open, 0.5, &ChamferSelection::AllConvex, 30.0, &opts).is_err());

    // Invalid patterns (zero count, zero step, overlapping compound, zero axis).
    assert!(linear_pattern(&cube, 0, [5.0, 0.0, 0.0], false, PatternMerge::Union, &opts).is_err());
    assert!(linear_pattern(&cube, 3, [0.0, 0.0, 0.0], false, PatternMerge::Union, &opts).is_err());
    assert!(linear_pattern(
        &cube,
        2,
        [1.0, 0.0, 0.0],
        false,
        PatternMerge::Compound,
        &opts
    )
    .is_err());
    assert!(circular_pattern(
        &cube,
        4,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        360.0,
        PatternMerge::Union,
        &opts
    )
    .is_err());

    // Invalid FeatureTree structure & parameter errors.
    let mut bad_tree = FeatureTree::new("bad");
    bad_tree.schema_version = "detforge.studio.cad-feature-tree/v99".to_string();
    assert!(bad_tree.rebuild().is_err());

    let mut dup_tree = FeatureTree::new("dup");
    dup_tree.features.push(FeatureStep::primitive(
        "a",
        ParamPrimitive::Box {
            x_mm: ParamExpr::Number(2.0),
            y_mm: ParamExpr::Number(2.0),
            z_mm: ParamExpr::Number(2.0),
        },
    ));
    dup_tree.features.push(FeatureStep::primitive(
        "a",
        ParamPrimitive::Box {
            x_mm: ParamExpr::Number(2.0),
            y_mm: ParamExpr::Number(2.0),
            z_mm: ParamExpr::Number(2.0),
        },
    ));
    assert!(dup_tree.rebuild().is_err());

    // Forward reference rejected.
    let mut fwd_tree = FeatureTree::new("fwd");
    fwd_tree
        .features
        .push(FeatureStep::boolean("cut", BooleanOp::Difference, "a", "b"));
    fwd_tree.features.push(FeatureStep::extrude(
        "a",
        Sketch2D::rectangle_mm(4.0, 4.0).unwrap(),
        4.0,
        true,
    ));
    assert!(fwd_tree.rebuild().is_err());

    // Non-integer pattern count expression and cyclic parameters rejected.
    let mut cyc_tree = FeatureTree::new("cyclic");
    cyc_tree.schema_version = CAD_FEATURE_TREE_SCHEMA_VERSION.to_string();
    cyc_tree.parameters.insert(
        "p1".to_string(),
        ParameterDef {
            expr: "p2 + 1".to_string(),
            unit: "mm".to_string(),
            description: String::new(),
        },
    );
    cyc_tree.parameters.insert(
        "p2".to_string(),
        ParameterDef {
            expr: "p1 + 1".to_string(),
            unit: "mm".to_string(),
            description: String::new(),
        },
    );
    cyc_tree.features.push(FeatureStep::extrude(
        "body",
        Sketch2D::rectangle_mm(4.0, 4.0).unwrap(),
        "p1",
        false,
    ));
    assert!(cyc_tree.rebuild().is_err());

    let mut frac_pat = FeatureTree::new("frac_count");
    frac_pat.features.push(FeatureStep::extrude(
        "base",
        Sketch2D::rectangle_mm(2.0, 2.0).unwrap(),
        2.0,
        true,
    ));
    frac_pat.features.push(FeatureStep::linear_pattern(
        "arr",
        "base",
        "2.5",
        [
            ParamExpr::Number(4.0),
            ParamExpr::Number(0.0),
            ParamExpr::Number(0.0),
        ],
        false,
        PatternMerge::Union,
    ));
    assert!(frac_pat.rebuild().is_err());
}

#[test]
fn feature_tree_json_roundtrip_and_linear_pattern_regeneration() {
    // 1. JSON serialization roundtrip of the example feature tree reproduces the exact same mesh.
    let path = repo_root().join("examples/cad/scintillator_array_housing.dfcad_tree.json");
    let raw = fs::read_to_string(&path).expect("read scintillator_array_housing.dfcad_tree.json");
    let tree: FeatureTree =
        serde_json::from_str(&raw).expect("parse scintillator_array_housing.dfcad_tree.json");
    let encoded = serde_json::to_string_pretty(&tree).expect("serialize FeatureTree");
    let decoded: FeatureTree =
        serde_json::from_str(&encoded).expect("deserialize roundtripped FeatureTree");
    let base = tree.rebuild().expect("rebuild original tree");
    let roundtripped = decoded.rebuild().expect("rebuild roundtripped tree");
    assert_eq!(base.mesh, roundtripped.mesh);
    assert_eq!(base.resolved_parameters, roundtripped.resolved_parameters);

    // 2. Programmatic FeatureTree combining extrude -> top chamfer -> linear pattern with overrides.
    let mut fin_tree = FeatureTree::new("Parametric Cooling Fin Array");
    for (name, expr, unit) in [
        ("w", "4.0", "mm"),
        ("h", "6.0", "mm"),
        ("d", "0.5", "mm"),
        ("n", "3", "1"),
        ("pitch", "w + 2.0", "mm"),
    ] {
        fin_tree.parameters.insert(
            name.to_string(),
            ParameterDef {
                expr: expr.to_string(),
                unit: unit.to_string(),
                description: String::new(),
            },
        );
    }
    fin_tree.features.push(FeatureStep::extrude(
        "fin_base",
        Sketch2D::polygon(vec![
            [ParamExpr::from("-w / 2"), ParamExpr::from("-w / 2")],
            [ParamExpr::from("w / 2"), ParamExpr::from("-w / 2")],
            [ParamExpr::from("w / 2"), ParamExpr::from("w / 2")],
            [ParamExpr::from("-w / 2"), ParamExpr::from("w / 2")],
        ]),
        "h",
        false,
    ));
    fin_tree.features.push(FeatureStep::chamfer(
        "fin_cham",
        "fin_base",
        "d",
        ParamChamferSelection::Top {
            tol_mm: ParamExpr::Number(1e-4),
        },
    ));
    fin_tree.features.push(FeatureStep::linear_pattern(
        "fin_array",
        "fin_cham",
        "n",
        [
            ParamExpr::from("pitch"),
            ParamExpr::Number(0.0),
            ParamExpr::Number(0.0),
        ],
        true,
        PatternMerge::Union,
    ));

    let expected_fin_vol = |w: f64, h: f64, d: f64, n: f64| -> f64 {
        let single = w * w * h - (2.0 * w * d * d - (4.0 / 3.0) * d * d * d);
        n * single
    };

    let build0 = fin_tree.rebuild().expect("rebuild baseline fin array");
    assert_eq!(build0.output_id, "fin_array");
    let v0 = assert_watertight(&build0.mesh, "fin_array_base");
    assert_eq!(v0.connected_components, 3);
    assert_rel_close(
        v0.signed_volume_mm3,
        expected_fin_vol(4.0, 6.0, 0.5, 3.0),
        1e-8,
        "fin array baseline volume",
    );

    let mut overrides = BTreeMap::new();
    overrides.insert("w".to_string(), 5.0);
    overrides.insert("d".to_string(), 0.8);
    overrides.insert("n".to_string(), 5.0);
    let build1 = fin_tree
        .rebuild_with_overrides(&overrides)
        .expect("rebuild overridden fin array");
    assert_rel_close(
        build1.resolved_parameters["pitch"],
        7.0,
        1e-12,
        "derived pitch override",
    );
    let v1 = assert_watertight(&build1.mesh, "fin_array_override");
    assert_eq!(v1.connected_components, 5);
    assert_rel_close(
        v1.signed_volume_mm3,
        expected_fin_vol(5.0, 6.0, 0.8, 5.0),
        1e-8,
        "fin array override volume",
    );
}
