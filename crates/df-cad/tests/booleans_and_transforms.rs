use df_cad::{
    box_mesh, compose_ops, cylinder_mesh, mesh_boolean, mesh_boolean_with_options,
    mesh_contains_point, mesh_difference, mesh_intersection, mesh_union, point_winding_number,
    prism_mesh, sphere_mesh, torus_mesh, BooleanOp, BooleanOptions, CadCsgFile, CsgNode,
    MeshValidation, Primitive, Transform3D, TransformOp, TriMesh,
};
use df_cad_bridge::parse_stl_bytes;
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

fn assert_volume_conservation_laws(a: &TriMesh, b: &TriMesh, rel_tol: f64, label: &str) {
    let va = assert_watertight(a, &format!("{label}:A")).signed_volume_mm3;
    let vb = assert_watertight(b, &format!("{label}:B")).signed_volume_mm3;

    let u = mesh_union(a, b).unwrap_or_else(|e| panic!("{label}: union failed: {e}"));
    let inter =
        mesh_intersection(a, b).unwrap_or_else(|e| panic!("{label}: intersection failed: {e}"));
    let diff_ab = mesh_difference(a, b).unwrap_or_else(|e| panic!("{label}: A\\B failed: {e}"));
    let diff_ba = mesh_difference(b, a).unwrap_or_else(|e| panic!("{label}: B\\A failed: {e}"));

    let vu = if u.is_empty() {
        0.0
    } else {
        assert_watertight(&u, &format!("{label}:A∪B")).signed_volume_mm3
    };
    let vi = if inter.is_empty() {
        0.0
    } else {
        assert_watertight(&inter, &format!("{label}:A∩B")).signed_volume_mm3
    };
    let vab = if diff_ab.is_empty() {
        0.0
    } else {
        assert_watertight(&diff_ab, &format!("{label}:A\\B")).signed_volume_mm3
    };
    let vba = if diff_ba.is_empty() {
        0.0
    } else {
        assert_watertight(&diff_ba, &format!("{label}:B\\A")).signed_volume_mm3
    };

    // 1. Inclusion-exclusion: V(A ∪ B) + V(A ∩ B) = V(A) + V(B)
    assert_rel_close(
        vu + vi,
        va + vb,
        rel_tol,
        &format!("{label}: inclusion-exclusion"),
    );
    // 2. Partitions: V(A \ B) + V(A ∩ B) = V(A) and V(B \ A) + V(A ∩ B) = V(B)
    assert_rel_close(vab + vi, va, rel_tol, &format!("{label}: partition A"));
    assert_rel_close(vba + vi, vb, rel_tol, &format!("{label}: partition B"));
    // 3. Disjoint decomposition of union: V(A ∪ B) = V(A \ B) + V(B \ A) + V(A ∩ B)
    assert_rel_close(
        vu,
        vab + vba + vi,
        rel_tol,
        &format!("{label}: union partition"),
    );
}

#[test]
fn transform_rigid_reflection_and_affine_volume_scaling_laws() {
    let orig = prism_mesh(6, 5.0, 14.0).unwrap();
    let v0 = assert_watertight(&orig, "orig_prism");

    // 1. Rigid chain (Euler + axis-angle + translation) preserves volume, area, and topology.
    let tf_rigid = compose_ops(&[
        TransformOp::RotateEulerDeg {
            angles_deg: [25.0, -40.0, 130.0],
        },
        TransformOp::RotateAxisAngleDeg {
            axis: [1.0, 2.0, 3.0],
            angle_deg: 57.5,
        },
        TransformOp::Translate {
            offset_mm: [120.0, -450.0, 80.0],
        },
    ])
    .unwrap();
    assert!(tf_rigid.is_rigid(1e-12));
    assert!(!tf_rigid.is_orientation_reversing());
    assert!((tf_rigid.determinant() - 1.0).abs() < 1e-12);

    let moved = orig.transformed(&tf_rigid).unwrap();
    let v_moved = assert_watertight(&moved, "rigid_moved");
    assert_eq!(v_moved.euler_characteristic, 2);
    assert_rel_close(
        v_moved.signed_volume_mm3,
        v0.signed_volume_mm3,
        1e-11,
        "rigid volume",
    );
    assert_rel_close(
        v_moved.surface_area_mm2,
        v0.surface_area_mm2,
        1e-11,
        "rigid area",
    );

    // Inverse restores every vertex to machine precision.
    let inv = tf_rigid.inverse().unwrap();
    let restored = moved.transformed(&inv).unwrap();
    for (p0, p1) in orig.vertices.iter().zip(&restored.vertices) {
        for k in 0..3 {
            assert!(
                (p0[k] - p1[k]).abs() < 1e-10,
                "inverse mismatch: {p0:?} vs {p1:?}"
            );
        }
    }

    // 2. Equivalence between Transform3D::rotation_euler_deg and TriMesh::rotate_euler_deg.
    let mut euler_direct = orig.clone();
    euler_direct.rotate_euler_deg([37.0, -22.5, 115.0]).unwrap();
    let euler_tf = Transform3D::rotation_euler_deg([37.0, -22.5, 115.0]).unwrap();
    let euler_mat = orig.transformed(&euler_tf).unwrap();
    for (a, b) in euler_direct.vertices.iter().zip(&euler_mat.vertices) {
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 1e-12);
        }
    }

    // 3. Planar mirror reflection (det = -1) flips winding so signed volume stays positive.
    let tf_mirror = Transform3D::mirror([2.0, -3.0, 5.0], [1.0, 2.0, -2.0]).unwrap();
    assert!((tf_mirror.determinant() + 1.0).abs() < 1e-12);
    assert!(tf_mirror.is_orientation_reversing());
    assert!(!tf_mirror.is_rigid(1e-6));

    let mirrored = orig.transformed(&tf_mirror).unwrap();
    let v_mir = assert_watertight(&mirrored, "mirrored");
    assert_rel_close(
        v_mir.signed_volume_mm3,
        v0.signed_volume_mm3,
        1e-11,
        "mirror volume",
    );
    assert_rel_close(
        v_mir.surface_area_mm2,
        v0.surface_area_mm2,
        1e-11,
        "mirror area",
    );

    let double_mirrored = mirrored.transformed(&tf_mirror).unwrap();
    for (p0, p1) in orig.vertices.iter().zip(&double_mirrored.vertices) {
        for k in 0..3 {
            assert!((p0[k] - p1[k]).abs() < 1e-11);
        }
    }

    // 4. Non-uniform scaling with negative determinant: V' = |det| * V > 0.
    let tf_scale = Transform3D::scale([-2.0, 1.5, 3.0]).unwrap();
    assert!((tf_scale.determinant() + 9.0).abs() < 1e-12);
    assert!(tf_scale.is_orientation_reversing());
    let scaled = orig.transformed(&tf_scale).unwrap();
    let v_sc = assert_watertight(&scaled, "neg_scaled");
    assert_rel_close(
        v_sc.signed_volume_mm3,
        9.0 * v0.signed_volume_mm3,
        1e-11,
        "affine |det| volume scaling",
    );

    // 5. Matrix4 roundtrip.
    let m4 = tf_rigid.then(&tf_scale).to_matrix4();
    let roundtrip = Transform3D::from_matrix4(m4).unwrap();
    assert!((roundtrip.determinant() + 9.0).abs() < 1e-11);

    // 6. Invalid transform inputs return Err without panicking.
    for bad in [
        Transform3D::translation([f64::NAN, 0.0, 0.0]),
        Transform3D::rotation_x_deg(f64::INFINITY),
        Transform3D::rotation_axis_angle_deg([0.0, 0.0, 0.0], 45.0),
        Transform3D::scale([1.0, 0.0, 2.0]),
        Transform3D::uniform_scale(0.0),
        Transform3D::mirror([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        Transform3D::from_matrix4([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]),
        Transform3D::from_matrix4([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0, 1.0],
        ]),
    ] {
        assert!(bad.is_err(), "expected Err, got {bad:?}");
    }
}

#[test]
fn boolean_box_box_exact_volumes_and_inclusion_exclusion() {
    let mut a = box_mesh(10.0, 10.0, 10.0).unwrap();
    a.translate([5.0, 5.0, 5.0]).unwrap(); // [0, 10]^3
    let mut b = box_mesh(10.0, 10.0, 10.0).unwrap();
    b.translate([9.0, 8.0, 7.0]).unwrap(); // [4, 14] x [3, 13] x [2, 12]

    let u = mesh_union(&a, &b).unwrap();
    let u_rev = mesh_union(&b, &a).unwrap();
    let inter = mesh_intersection(&a, &b).unwrap();
    let inter_rev = mesh_intersection(&b, &a).unwrap();
    let diff_ab = mesh_difference(&a, &b).unwrap();
    let diff_ba = mesh_difference(&b, &a).unwrap();

    let vu = assert_watertight(&u, "box union");
    let vu_rev = assert_watertight(&u_rev, "box union rev");
    let vi = assert_watertight(&inter, "box inter");
    let vi_rev = assert_watertight(&inter_rev, "box inter rev");
    let vab = assert_watertight(&diff_ab, "box A\\B");
    let vba = assert_watertight(&diff_ba, "box B\\A");

    for (val, name) in [
        (&vu, "union"),
        (&vi, "inter"),
        (&vab, "A\\B"),
        (&vba, "B\\A"),
    ] {
        assert_eq!(val.connected_components, 1, "{name}: 1 component");
        assert_eq!(val.euler_characteristic, 2, "{name}: genus 0");
    }

    // Exact overlap box is [4, 10] x [3, 10] x [2, 10] -> 6 * 7 * 8 = 336 mm^3.
    assert_rel_close(vi.signed_volume_mm3, 336.0, 1e-9, "inter exact vol");
    assert_rel_close(vu.signed_volume_mm3, 1664.0, 1e-9, "union exact vol");
    assert_rel_close(vab.signed_volume_mm3, 664.0, 1e-9, "A\\B exact vol");
    assert_rel_close(vba.signed_volume_mm3, 664.0, 1e-9, "B\\A exact vol");

    // Commutativity
    assert_rel_close(
        vu.signed_volume_mm3,
        vu_rev.signed_volume_mm3,
        1e-9,
        "union commutative",
    );
    assert_rel_close(
        vi.signed_volume_mm3,
        vi_rev.signed_volume_mm3,
        1e-9,
        "inter commutative",
    );

    // Exact bounds of A ∩ B
    for k in 0..3 {
        let exp_min = [4.0, 3.0, 2.0][k];
        let exp_max = [10.0, 10.0, 10.0][k];
        assert!((vi.bounds_min_mm[k] - exp_min).abs() < 1e-9);
        assert!((vi.bounds_max_mm[k] - exp_max).abs() < 1e-9);
    }

    assert_volume_conservation_laws(&a, &b, 1e-9, "box_box");
}

#[test]
fn boolean_coplanar_flush_nested_and_identical_cases() {
    // 1. Identical meshes: A ∪ A = A, A ∩ A = A, A \ A = ∅.
    let a = box_mesh(6.0, 8.0, 10.0).unwrap();
    let u_self = mesh_union(&a, &a).unwrap();
    let i_self = mesh_intersection(&a, &a).unwrap();
    let d_self = mesh_difference(&a, &a).unwrap();
    assert_rel_close(
        assert_watertight(&u_self, "A∪A").signed_volume_mm3,
        480.0,
        1e-9,
        "A∪A",
    );
    assert_rel_close(
        assert_watertight(&i_self, "A∩A").signed_volume_mm3,
        480.0,
        1e-9,
        "A∩A",
    );
    assert!(d_self.is_empty(), "A\\A should be empty");
    assert_eq!(d_self.signed_volume_mm3(), 0.0);

    // 2. Identical cube rotated 90° around Z (perpendicular face diagonals on all coplanar faces).
    let cube = box_mesh(10.0, 10.0, 10.0).unwrap();
    let cube_rot = cube
        .transformed(&Transform3D::rotation_z_deg(90.0).unwrap())
        .unwrap();
    assert_rel_close(
        assert_watertight(&mesh_union(&cube, &cube_rot).unwrap(), "rot_cube U").signed_volume_mm3,
        1000.0,
        1e-9,
        "rot_cube union",
    );
    assert_rel_close(
        assert_watertight(&mesh_intersection(&cube, &cube_rot).unwrap(), "rot_cube I")
            .signed_volume_mm3,
        1000.0,
        1e-9,
        "rot_cube inter",
    );
    assert!(mesh_difference(&cube, &cube_rot).unwrap().is_empty());

    // 3. Flush face-sharing boxes (coplanar opposite normals on x = 0).
    let mut left = box_mesh(5.0, 6.0, 8.0).unwrap();
    left.translate([-2.5, 0.0, 0.0]).unwrap(); // x in [-5, 0], V = 240
    let mut right = box_mesh(7.0, 6.0, 8.0).unwrap();
    right.translate([3.5, 0.0, 0.0]).unwrap(); // x in [0, 7], V = 336

    let merged = mesh_union(&left, &right).unwrap();
    let vm = assert_watertight(&merged, "flush union");
    assert_eq!(vm.connected_components, 1);
    assert_eq!(vm.euler_characteristic, 2);
    assert_rel_close(vm.signed_volume_mm3, 576.0, 1e-9, "flush union vol");

    let flush_inter = mesh_intersection(&left, &right).unwrap();
    assert!(flush_inter.is_empty(), "face-touching inter must be empty");

    let flush_diff = mesh_difference(&left, &right).unwrap();
    assert_rel_close(
        assert_watertight(&flush_diff, "flush diff").signed_volume_mm3,
        240.0,
        1e-9,
        "flush diff vol",
    );

    // 4. Coplanar top/bottom shifted boxes.
    let p1 = box_mesh(10.0, 10.0, 5.0).unwrap();
    let mut p2 = box_mesh(10.0, 10.0, 5.0).unwrap();
    p2.translate([4.0, 4.0, 0.0]).unwrap();
    assert_volume_conservation_laws(&p1, &p2, 1e-9, "coplanar_shifted");
    let pi = mesh_intersection(&p1, &p2).unwrap();
    assert_rel_close(
        assert_watertight(&pi, "coplanar shifted inter").signed_volume_mm3,
        180.0,
        1e-9,
        "coplanar shifted inter vol",
    );

    // 5. Recessed blind pocket flush with top face z = +10.
    let outer = box_mesh(20.0, 20.0, 20.0).unwrap(); // V = 8000
    let mut pocket = box_mesh(10.0, 10.0, 12.0).unwrap(); // V = 1200
    pocket.translate([0.0, 0.0, 4.0]).unwrap(); // z in [-2, 10]
    let housed = mesh_difference(&outer, &pocket).unwrap();
    let vh = assert_watertight(&housed, "blind pocket");
    assert_eq!(vh.connected_components, 1);
    assert_eq!(vh.euler_characteristic, 2);
    assert_rel_close(vh.signed_volume_mm3, 6800.0, 1e-9, "blind pocket vol");
}

#[test]
fn boolean_disjoint_nested_hollow_shell_and_chained_hemisphere_cut() {
    // 1. Disjoint solids
    let b1 = box_mesh(4.0, 4.0, 4.0).unwrap(); // V = 64
    let mut b2 = box_mesh(3.0, 3.0, 3.0).unwrap(); // V = 27
    b2.translate([20.0, 0.0, 0.0]).unwrap();

    let u_disj = mesh_union(&b1, &b2).unwrap();
    let vu = assert_watertight(&u_disj, "disjoint union");
    assert_eq!(vu.connected_components, 2);
    assert_eq!(vu.euler_characteristic, 4);
    assert_rel_close(vu.signed_volume_mm3, 91.0, 1e-9, "disjoint union vol");
    assert!(mesh_intersection(&b1, &b2).unwrap().is_empty());
    assert_rel_close(
        assert_watertight(&mesh_difference(&b1, &b2).unwrap(), "disjoint diff").signed_volume_mm3,
        64.0,
        1e-9,
        "disjoint diff vol",
    );

    // 2. Strictly nested hollow spherical shell: outer \ inner.
    let outer = sphere_mesh(10.0, 24, 12).unwrap();
    let inner = sphere_mesh(6.0, 24, 12).unwrap();
    let v_outer = outer.signed_volume_mm3();
    let v_inner = inner.signed_volume_mm3();

    let shell = mesh_difference(&outer, &inner).unwrap();
    let vs = assert_watertight(&shell, "hollow spherical shell");
    assert_eq!(vs.connected_components, 2);
    assert_eq!(vs.euler_characteristic, 4);
    assert_rel_close(
        vs.signed_volume_mm3,
        v_outer - v_inner,
        1e-10,
        "hollow shell vol",
    );

    // Winding-number classification respects the internal hollow cavity.
    assert!(point_winding_number(&shell, [0.0, 0.0, 0.0]).abs() < 1e-10);
    assert!(!mesh_contains_point(&shell, [0.0, 0.0, 0.0]));
    assert!((point_winding_number(&shell, [8.0, 0.0, 0.0]) - 1.0).abs() < 1e-10);
    assert!(mesh_contains_point(&shell, [8.0, 0.0, 0.0]));
    assert!(!mesh_contains_point(&shell, [15.0, 0.0, 0.0]));

    // Nested union / intersection / reversed difference
    let u_nest = mesh_union(&outer, &inner).unwrap();
    assert_eq!(
        assert_watertight(&u_nest, "nested union").connected_components,
        1
    );
    assert_rel_close(
        u_nest.signed_volume_mm3(),
        v_outer,
        1e-9,
        "nested union vol",
    );
    let i_nest = mesh_intersection(&outer, &inner).unwrap();
    assert_rel_close(
        assert_watertight(&i_nest, "nested inter").signed_volume_mm3,
        v_inner,
        1e-9,
        "nested inter vol",
    );
    assert!(mesh_difference(&inner, &outer).unwrap().is_empty());

    // 3. Chained boolean on multi-component hollow shell: cut in half across meridian x = 0.
    let mut half_cutter = box_mesh(30.0, 30.0, 30.0).unwrap();
    half_cutter.translate([15.0, 0.0, 0.0]).unwrap();
    let hemi_shell = mesh_difference(&shell, &half_cutter).unwrap();
    let vh = assert_watertight(&hemi_shell, "hemispherical shell");
    assert_eq!(vh.connected_components, 1);
    assert_eq!(vh.euler_characteristic, 2);
    assert_rel_close(
        vh.signed_volume_mm3,
        0.5 * (v_outer - v_inner),
        1e-8,
        "hemispherical shell vol",
    );
}

#[test]
fn boolean_collimator_through_hole_and_tilted_bore() {
    let slab = box_mesh(40.0, 40.0, 20.0).unwrap(); // V = 32000
    let bore = cylinder_mesh(6.0, 30.0, 32).unwrap(); // z in [-15, 15]
    let v_cyl_inside = bore.signed_volume_mm3() * (20.0 / 30.0);

    let collimator = mesh_difference(&slab, &bore).unwrap();
    let vc = assert_watertight(&collimator, "collimator through-hole");
    assert_eq!(vc.connected_components, 1);
    assert_eq!(
        vc.euler_characteristic, 0,
        "through-hole slab must be genus 1 (Euler = 0)"
    );
    assert_rel_close(
        vc.signed_volume_mm3,
        32000.0 - v_cyl_inside,
        1e-9,
        "collimator volume",
    );

    let core = mesh_intersection(&slab, &bore).unwrap();
    let vcore = assert_watertight(&core, "collimator core");
    assert_eq!(vcore.euler_characteristic, 2);
    assert_rel_close(
        vcore.signed_volume_mm3,
        v_cyl_inside,
        1e-9,
        "collimator core volume",
    );

    assert_volume_conservation_laws(&slab, &bore, 1e-9, "collimator_axis");

    // Off-axis tilted bore (20° around Y, shifted [3, -2, 0]).
    let mut tilted = cylinder_mesh(4.0, 36.0, 24).unwrap();
    tilted.rotate_euler_deg([0.0, 20.0, 0.0]).unwrap();
    tilted.translate([3.0, -2.0, 0.0]).unwrap();
    assert_volume_conservation_laws(&slab, &tilted, 1e-8, "collimator_tilted");
}

#[test]
fn boolean_curved_primitives_steinmetz_half_torus_and_spheres() {
    // 1. Steinmetz bicylinder (two perpendicular cylinders of equal radius R = 10).
    let r = 10.0;
    let cyl_z = cylinder_mesh(r, 30.0, 32).unwrap();
    let cyl_y = cyl_z
        .transformed(&Transform3D::rotation_x_deg(90.0).unwrap())
        .unwrap();

    let steinmetz = mesh_intersection(&cyl_z, &cyl_y).unwrap();
    let vst = assert_watertight(&steinmetz, "steinmetz bicylinder");
    assert_eq!(vst.connected_components, 1);
    assert_eq!(vst.euler_characteristic, 2);

    let exact_steinmetz = (16.0 / 3.0) * r * r * r;
    assert_rel_close(
        vst.signed_volume_mm3,
        exact_steinmetz,
        2e-2,
        "steinmetz vs analytic (16/3)R^3",
    );

    let cross_union = mesh_union(&cyl_z, &cyl_y).unwrap();
    let vcu = assert_watertight(&cross_union, "crossed cylinders union");
    assert_rel_close(
        vcu.signed_volume_mm3 + vst.signed_volume_mm3,
        cyl_z.signed_volume_mm3() + cyl_y.signed_volume_mm3(),
        1e-8,
        "crossed cylinders inclusion-exclusion",
    );

    // Perpendicular cylinders with distinct radii (all 4 boolean outputs are 2-manifold).
    let cyl_small_y = cylinder_mesh(6.0, 30.0, 24)
        .unwrap()
        .transformed(&Transform3D::rotation_x_deg(90.0).unwrap())
        .unwrap();
    assert_volume_conservation_laws(&cyl_z, &cyl_small_y, 1e-8, "unequal_crossed_cyls");

    // 2. Half-torus cut along symmetry plane x = 0 (genus 1 -> genus 0).
    let torus = torus_mesh(15.0, 4.0, 32, 16).unwrap();
    let v_torus = torus.signed_volume_mm3();
    let mut half_box = box_mesh(50.0, 50.0, 50.0).unwrap();
    half_box.translate([25.0, 0.0, 0.0]).unwrap();

    let half_pos = mesh_intersection(&torus, &half_box).unwrap();
    let half_neg = mesh_difference(&torus, &half_box).unwrap();
    let vp = assert_watertight(&half_pos, "half torus +x");
    let vn = assert_watertight(&half_neg, "half torus -x");
    assert_eq!(vp.connected_components, 1);
    assert_eq!(vp.euler_characteristic, 2);
    assert_eq!(vn.euler_characteristic, 2);
    assert_rel_close(vp.signed_volume_mm3, 0.5 * v_torus, 1e-8, "half torus +x");
    assert_rel_close(vn.signed_volume_mm3, 0.5 * v_torus, 1e-8, "half torus -x");
    assert_rel_close(
        vp.signed_volume_mm3 + vn.signed_volume_mm3,
        v_torus,
        1e-8,
        "torus split conservation",
    );

    // 3. Intersecting spheres: analytic lens volume + exact polyhedral inclusion-exclusion.
    let s1 = sphere_mesh(10.0, 24, 12).unwrap();
    let mut s2 = sphere_mesh(10.0, 24, 12).unwrap();
    s2.translate([10.0, 0.0, 0.0]).unwrap();
    let lens = mesh_intersection(&s1, &s2).unwrap();
    let vlens = assert_watertight(&lens, "sphere lens");
    // Analytic lens for two equal spheres R=10 separated by d=10: (pi/12)(4R+d)(2R-d)^2 = (5/12)pi R^3
    let exact_lens = (5.0 / 12.0) * PI * 1000.0;
    assert_rel_close(
        vlens.signed_volume_mm3,
        exact_lens,
        5e-2,
        "sphere lens vs analytic",
    );
    assert_volume_conservation_laws(&s1, &s2, 1e-8, "overlapping_spheres");
}

#[test]
fn boolean_transform_equivariance_and_affine_scaling_conservation() {
    let a = prism_mesh(6, 7.0, 16.0).unwrap();
    let mut b = cylinder_mesh(5.0, 14.0, 20).unwrap();
    b.translate([4.0, 2.0, 3.0]).unwrap();

    let ops = [
        BooleanOp::Union,
        BooleanOp::Difference,
        BooleanOp::Intersection,
    ];
    let base_vols: Vec<f64> = ops
        .iter()
        .map(|&op| {
            let m = mesh_boolean(&a, &b, op).unwrap();
            assert_watertight(&m, "base").signed_volume_mm3
        })
        .collect();

    // Rigid transform invariance: V(T(A) op T(B)) == V(A op B).
    let tf_rigid = Transform3D::rotation_euler_deg([31.0, -47.0, 83.0])
        .unwrap()
        .then(&Transform3D::translation([250.0, -180.0, 95.0]).unwrap());
    let ar = a.transformed(&tf_rigid).unwrap();
    let br = b.transformed(&tf_rigid).unwrap();
    for (&op, &v_ref) in ops.iter().zip(&base_vols) {
        let mr = mesh_boolean(&ar, &br, op).unwrap();
        let vr = assert_watertight(&mr, "rigid equivariance").signed_volume_mm3;
        assert_rel_close(vr, v_ref, 1e-8, &format!("rigid equivariance {op:?}"));
    }

    // Orientation-reversing affine scaling: V(S(A) op S(B)) == |det(S)| * V(A op B).
    let tf_affine = Transform3D::scale([-2.0, 1.5, 0.5])
        .unwrap()
        .then(&Transform3D::rotation_axis_angle_deg([1.0, 1.0, 1.0], 40.0).unwrap());
    let det_abs = tf_affine.determinant().abs();
    assert!((det_abs - 1.5).abs() < 1e-12);
    let aa = a.transformed(&tf_affine).unwrap();
    let ba = b.transformed(&tf_affine).unwrap();
    for (&op, &v_ref) in ops.iter().zip(&base_vols) {
        let ma = mesh_boolean(&aa, &ba, op).unwrap();
        let va = assert_watertight(&ma, "affine scaling").signed_volume_mm3;
        assert_rel_close(va, det_abs * v_ref, 1e-8, &format!("affine scaling {op:?}"));
    }
}

#[test]
fn csg_example_collimator_housing_volume_conservation_and_stl_roundtrip() {
    let path = repo_root().join("examples/cad/collimator_housing.dfcad.json");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed reading {}: {e}", path.display()));
    let doc: CadCsgFile = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("failed parsing {}: {e}", path.display()));

    // JSON roundtrip fidelity
    let reserialized = serde_json::to_string(&doc).unwrap();
    let reparsed: CadCsgFile = serde_json::from_str(&reserialized).unwrap();
    assert_eq!(doc, reparsed);

    let mesh = doc.eval().unwrap();
    let v = assert_watertight(&mesh, "collimator_housing");
    assert_eq!(v.connected_components, 1);
    // 1 central collimator bore + 2 mounting through-holes -> genus 3 -> Euler = 2 - 2*3 = -4.
    assert_eq!(v.euler_characteristic, -4);

    // Exact polyhedral volume of each constituent primitive:
    let poly_area = |n: usize, r: f64| 0.5 * (n as f64) * r * r * (TAU / (n as f64)).sin();
    let v_block = 30.0 * 30.0 * 25.0;
    let v_pocket = 10.0 * 10.0 * 15.0;
    let v_bore = poly_area(24, 3.0) * 10.0; // front wall thickness is 10 mm (-12.5 to -2.5)
    let v_mount = poly_area(16, 1.5) * 25.0; // full block thickness 25 mm
    let expected_vol = v_block - v_pocket - v_bore - 2.0 * v_mount;
    assert_rel_close(
        v.signed_volume_mm3,
        expected_vol,
        1e-8,
        "collimator housing exact volume",
    );

    // Binary STL roundtrip preserves watertight topology and genus.
    let stl_bytes = mesh.to_binary_stl();
    let loaded = parse_stl_bytes(&stl_bytes, "collimator_housing.stl", "mm").unwrap();
    let welded = TriMesh::from_loaded_mesh(&loaded, 1e-4).unwrap();
    let vw = assert_watertight(&welded, "collimator_housing stl roundtrip");
    assert_eq!(vw.euler_characteristic, -4);
    assert_rel_close(
        vw.signed_volume_mm3,
        expected_vol,
        1e-4,
        "collimator housing stl roundtrip vol",
    );
}

#[test]
fn boolean_empty_set_algebra_and_invalid_inputs_never_panic() {
    let empty = TriMesh::default();
    let cube = box_mesh(5.0, 5.0, 5.0).unwrap();

    // Empty-set identities
    assert_eq!(mesh_union(&empty, &cube).unwrap(), cube);
    assert_eq!(mesh_union(&cube, &empty).unwrap(), cube);
    assert!(mesh_union(&empty, &empty).unwrap().is_empty());
    assert_eq!(mesh_difference(&cube, &empty).unwrap(), cube);
    assert!(mesh_difference(&empty, &cube).unwrap().is_empty());
    assert!(mesh_intersection(&cube, &empty).unwrap().is_empty());
    assert!(mesh_intersection(&empty, &cube).unwrap().is_empty());

    // Programmatic CsgNode builder handles empty intermediate results cleanly
    let tree = CsgNode::union(
        CsgNode::difference(
            CsgNode::primitive(Primitive::Box {
                x_mm: 4.0,
                y_mm: 4.0,
                z_mm: 4.0,
            }),
            CsgNode::primitive(Primitive::Box {
                x_mm: 4.0,
                y_mm: 4.0,
                z_mm: 4.0,
            }),
        ),
        CsgNode::primitive(Primitive::Box {
            x_mm: 2.0,
            y_mm: 3.0,
            z_mm: 5.0,
        }),
    );
    let evaluated = tree.eval().unwrap();
    assert_rel_close(
        assert_watertight(&evaluated, "empty-then-union").signed_volume_mm3,
        30.0,
        1e-9,
        "empty-then-union vol",
    );

    // Open mesh rejected
    let mut open_box = cube.clone();
    open_box.triangles.pop();
    assert!(mesh_union(&open_box, &cube).is_err());
    assert!(mesh_union(&cube, &open_box).is_err());

    // Inverted normals rejected
    let mut inverted = cube.clone();
    inverted.flip_winding();
    assert!(mesh_difference(&inverted, &cube).is_err());

    // Isolated-vertex non-canonical empty mesh rejected
    let dirty_empty = TriMesh {
        vertices: vec![[0.0, 0.0, 0.0]],
        triangles: vec![],
    };
    assert!(mesh_union(&dirty_empty, &cube).is_err());

    // Invalid weld_tol_mm rejected
    for bad_tol in [0.0, -1e-4, f64::NAN, f64::INFINITY] {
        let opts = BooleanOptions {
            weld_tol_mm: Some(bad_tol),
            validate_output: true,
        };
        assert!(mesh_boolean_with_options(&cube, &cube, BooleanOp::Union, &opts).is_err());
    }

    // Invalid CadCsgFile schema version rejected
    let bad_doc = CadCsgFile {
        schema_version: "detforge.studio.cad-csg/v99".to_string(),
        name: "bad".to_string(),
        description: String::new(),
        root: CsgNode::primitive(Primitive::Box {
            x_mm: 1.0,
            y_mm: 1.0,
            z_mm: 1.0,
        }),
    };
    assert!(bad_doc.eval().is_err());
}
