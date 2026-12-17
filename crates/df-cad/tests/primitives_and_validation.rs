use df_cad::{
    box_mesh, cylinder_mesh, geometry_node_to_watertight_mesh, hex_prism_mesh, prism_mesh,
    project_geometry_to_watertight_meshes, sphere_mesh, torus_mesh, MeshValidation, Primitive,
    TessellationOptions, TriMesh,
};
use df_cad_bridge::{generate_prism_binary_stl, parse_stl_bytes};
use df_schema::{GeometryNode, GeometryShape, ProjectFile};
use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn assert_watertight_genus(m: &TriMesh, expected_euler: i64) -> MeshValidation {
    let v = m.validate();
    assert!(
        v.is_manifold,
        "expected manifold mesh, got validation: {v:?}, issues: {:?}",
        v.issues()
    );
    assert!(
        v.is_watertight,
        "expected watertight mesh, got validation: {v:?}, issues: {:?}",
        v.issues()
    );
    assert_eq!(v.boundary_edges, 0);
    assert_eq!(v.non_manifold_edges, 0);
    assert_eq!(v.inconsistent_winding_edges, 0);
    assert_eq!(v.non_manifold_vertices, 0);
    assert_eq!(v.degenerate_triangles, 0);
    assert_eq!(v.invalid_index_triangles, 0);
    assert_eq!(v.isolated_vertices, 0);
    assert_eq!(v.connected_components, 1);
    assert_eq!(v.euler_characteristic, expected_euler);
    assert!(v.signed_volume_mm3 > 0.0);
    assert!(v.issues().is_empty());
    assert_eq!(m.ensure_watertight().unwrap(), v);
    v
}

#[test]
fn box_primitive_exact_manifold_volume_area_and_bounds() {
    let prim = Primitive::Box {
        x_mm: 3.0,
        y_mm: 4.0,
        z_mm: 20.0,
    };
    let mesh = prim.to_mesh().unwrap();
    let v = assert_watertight_genus(&mesh, 2);

    assert_eq!(v.vertex_count, 8);
    assert_eq!(v.edge_count, 18);
    assert_eq!(v.triangle_count, 12);

    let exact_vol = prim.exact_volume_mm3().unwrap();
    let exact_area = prim.exact_surface_area_mm2().unwrap();
    assert!((exact_vol - 240.0).abs() < 1e-12);
    assert!((exact_area - 304.0).abs() < 1e-12);
    assert!(
        (v.signed_volume_mm3 - exact_vol).abs() < 1e-12,
        "box volume {} vs {}",
        v.signed_volume_mm3,
        exact_vol
    );
    assert!(
        (v.surface_area_mm2 - exact_area).abs() < 1e-12,
        "box area {} vs {}",
        v.surface_area_mm2,
        exact_area
    );
    assert_eq!(v.bounds_min_mm, [-1.5, -2.0, -10.0]);
    assert_eq!(v.bounds_max_mm, [1.5, 2.0, 10.0]);
}

#[test]
fn regular_prisms_and_hex_prism_match_exact_volume_and_area() {
    for sides in [3usize, 4, 5, 6, 8, 12] {
        let r = 5.0;
        let l = 18.0;
        let prim = Primitive::Prism {
            sides,
            circumradius_mm: r,
            length_mm: l,
        };
        let mesh = prim.to_mesh().unwrap();
        let v = assert_watertight_genus(&mesh, 2);

        assert_eq!(v.vertex_count, 2 * sides + 2);
        assert_eq!(v.edge_count, 6 * sides);
        assert_eq!(v.triangle_count, 4 * sides);

        let exact_vol = prim.exact_volume_mm3().unwrap();
        let exact_area = prim.exact_surface_area_mm2().unwrap();
        assert!(
            (v.signed_volume_mm3 - exact_vol).abs() / exact_vol < 1e-12,
            "sides={sides}: vol {} vs {}",
            v.signed_volume_mm3,
            exact_vol
        );
        assert!(
            (v.surface_area_mm2 - exact_area).abs() / exact_area < 1e-12,
            "sides={sides}: area {} vs {}",
            v.surface_area_mm2,
            exact_area
        );
    }

    // HexPrism parameterized by across-flats distance af: area of hexagon = (sqrt(3)/2) * af^2
    let af = 6.0;
    let len = 25.0;
    let hex = hex_prism_mesh(af, len).unwrap();
    let vh = assert_watertight_genus(&hex, 2);
    let expected_hex_vol = 0.5 * 3.0_f64.sqrt() * af * af * len;
    assert!((vh.signed_volume_mm3 - expected_hex_vol).abs() / expected_hex_vol < 1e-12);
}

#[test]
fn cylinder_converges_quadratically_to_analytic_volume_and_area() {
    let r = 12.7; // 1 inch diameter crystal radius
    let l = 25.4;
    let exact_vol = PI * r * r * l;
    let exact_area = 2.0 * PI * r * (r + l);

    let m32 = cylinder_mesh(r, l, 32).unwrap();
    let m64 = cylinder_mesh(r, l, 64).unwrap();
    let m128 = cylinder_mesh(r, l, 128).unwrap();

    let v32 = assert_watertight_genus(&m32, 2);
    let v64 = assert_watertight_genus(&m64, 2);
    let v128 = assert_watertight_genus(&m128, 2);

    let e32 = (v32.signed_volume_mm3 - exact_vol).abs() / exact_vol;
    let e64 = (v64.signed_volume_mm3 - exact_vol).abs() / exact_vol;
    let e128 = (v128.signed_volume_mm3 - exact_vol).abs() / exact_vol;

    // Inscribed polygon underestimates circle area by O(1/N^2): doubling N cuts error by ~4x.
    assert!(v128.signed_volume_mm3 < exact_vol);
    assert!(e32 / e64 > 3.9, "expected ~4x reduction: {e32} -> {e64}");
    assert!(e64 / e128 > 3.9, "expected ~4x reduction: {e64} -> {e128}");
    assert!(e64 < 2e-3, "64-seg cylinder volume rel err {e64}");
    assert!(e128 < 5e-4, "128-seg cylinder volume rel err {e128}");

    let ae128 = (v128.surface_area_mm2 - exact_area).abs() / exact_area;
    assert!(ae128 < 5e-4, "128-seg cylinder area rel err {ae128}");
}

#[test]
fn sphere_is_watertight_and_converges_quadratically_to_analytic_volume_and_area() {
    let r = 10.0;
    let prim_default = Primitive::Sphere {
        radius_mm: r,
        lon_segments: 48,
        lat_segments: 24,
    };
    let exact_vol = prim_default.exact_volume_mm3().unwrap();
    let exact_area = prim_default.exact_surface_area_mm2().unwrap();
    assert!((exact_vol - (4.0 / 3.0) * PI * r * r * r).abs() < 1e-10);
    assert!((exact_area - 4.0 * PI * r * r).abs() < 1e-10);

    // Exact closed-form volume of an inscribed UV sphere (N lon slices, M lat bands):
    // V(R, N, M) = (4/3) pi R^3 * sinc(2 pi / N) * cos^2(pi / (2 M)).
    let expected_uv_vol = |n_lon: usize, n_lat: usize| {
        let dphi = TAU / n_lon as f64;
        let half_dtheta = PI / (2.0 * n_lat as f64);
        exact_vol * (dphi.sin() / dphi) * half_dtheta.cos().powi(2)
    };

    // Minimal UV sphere (octahedron: lon=4, lat=2 -> V=6, E=12, F=8, V_oct = 4/3 R^3)
    let oct = sphere_mesh(r, 4, 2).unwrap();
    let voct = assert_watertight_genus(&oct, 2);
    assert_eq!(
        (voct.vertex_count, voct.edge_count, voct.triangle_count),
        (6, 12, 8)
    );
    assert!((voct.signed_volume_mm3 - (4.0 / 3.0) * r.powi(3)).abs() < 1e-10);
    assert!((voct.signed_volume_mm3 - expected_uv_vol(4, 2)).abs() < 1e-10);

    let m24 = sphere_mesh(r, 24, 12).unwrap();
    let m48 = prim_default.to_mesh().unwrap();
    let m96 = sphere_mesh(r, 96, 48).unwrap();

    let v24 = assert_watertight_genus(&m24, 2);
    let v48 = assert_watertight_genus(&m48, 2);
    let v96 = assert_watertight_genus(&m96, 2);

    // Inscribed UV sphere matches its exact closed-form polyhedral volume to machine precision.
    for (v, n_lon, n_lat) in [(&v24, 24, 12), (&v48, 48, 24), (&v96, 96, 48)] {
        let poly_vol = expected_uv_vol(n_lon, n_lat);
        assert!(
            (v.signed_volume_mm3 - poly_vol).abs() / poly_vol < 1e-11,
            "{n_lon}x{n_lat} UV sphere volume {} vs closed form {}",
            v.signed_volume_mm3,
            poly_vol
        );
    }

    // Against the continuous sphere (4/3 pi R^3), relative error is O(1/N^2):
    // 1 - sinc(2 pi / N) * cos^2(pi / (2 M)) ~= (5/12) * (pi / M)^2 for N = 2 M
    // (~2.82e-2 at 24x12, ~7.12e-3 at 48x24, ~1.78e-3 at 96x48).
    let e24 = (v24.signed_volume_mm3 - exact_vol).abs() / exact_vol;
    let e48 = (v48.signed_volume_mm3 - exact_vol).abs() / exact_vol;
    let e96 = (v96.signed_volume_mm3 - exact_vol).abs() / exact_vol;

    assert!(v96.signed_volume_mm3 < exact_vol);
    assert!(e24 / e48 > 3.9, "sphere convergence 24->48: {e24} -> {e48}");
    assert!(e48 / e96 > 3.9, "sphere convergence 48->96: {e48} -> {e96}");
    assert!(e48 < 7.5e-3, "48x24 sphere volume rel err {e48}");
    assert!(e96 < 1.9e-3, "96x48 sphere volume rel err {e96}");

    let ae24 = (v24.surface_area_mm2 - exact_area).abs() / exact_area;
    let ae48 = (v48.surface_area_mm2 - exact_area).abs() / exact_area;
    let ae96 = (v96.surface_area_mm2 - exact_area).abs() / exact_area;
    assert!(
        ae24 / ae48 > 3.9,
        "sphere area convergence 24->48: {ae24} -> {ae48}"
    );
    assert!(
        ae48 / ae96 > 3.9,
        "sphere area convergence 48->96: {ae48} -> {ae96}"
    );
    assert!(ae96 < 1.5e-3, "96x48 sphere area rel err {ae96}");
}

#[test]
fn torus_has_euler_zero_genus_one_and_converges_to_analytic_volume_and_area() {
    let r_maj = 15.0;
    let r_min = 4.0;
    let prim = Primitive::Torus {
        major_radius_mm: r_maj,
        minor_radius_mm: r_min,
        major_segments: 48,
        minor_segments: 24,
    };
    let exact_vol = prim.exact_volume_mm3().unwrap();
    let exact_area = prim.exact_surface_area_mm2().unwrap();
    assert!((exact_vol - 2.0 * PI * PI * r_maj * r_min * r_min).abs() < 1e-10);
    assert!((exact_area - 4.0 * PI * PI * r_maj * r_min).abs() < 1e-10);

    let m24 = torus_mesh(r_maj, r_min, 24, 12).unwrap();
    let m48 = prim.to_mesh().unwrap();
    let m96 = torus_mesh(r_maj, r_min, 96, 48).unwrap();

    // Closed genus-1 surface has Euler characteristic V - E + F = 2 - 2g = 0
    let v24 = assert_watertight_genus(&m24, 0);
    let v48 = assert_watertight_genus(&m48, 0);
    let v96 = assert_watertight_genus(&m96, 0);

    assert_eq!(v48.vertex_count, 48 * 24);
    assert_eq!(v48.edge_count, 3 * 48 * 24);
    assert_eq!(v48.triangle_count, 2 * 48 * 24);

    let e24 = (v24.signed_volume_mm3 - exact_vol).abs() / exact_vol;
    let e48 = (v48.signed_volume_mm3 - exact_vol).abs() / exact_vol;
    let e96 = (v96.signed_volume_mm3 - exact_vol).abs() / exact_vol;

    assert!(e24 / e48 > 3.8, "torus convergence 24->48: {e24} -> {e48}");
    assert!(e48 / e96 > 3.8, "torus convergence 48->96: {e48} -> {e96}");
    assert!(e48 < 1.5e-2, "48x24 torus volume rel err {e48}");
    assert!(e96 < 4e-3, "96x48 torus volume rel err {e96}");

    let ae96 = (v96.surface_area_mm2 - exact_area).abs() / exact_area;
    assert!(ae96 < 3e-3, "96x48 torus area rel err {ae96}");
}

#[test]
fn rigid_transforms_preserve_manifoldness_and_volume() {
    let mut m = prism_mesh(5, 4.0, 12.0).unwrap();
    let v0 = assert_watertight_genus(&m, 2);

    m.rotate_euler_deg([37.0, -22.5, 115.0]).unwrap();
    m.translate([1500.0, -2300.0, 420.0]).unwrap();
    let v1 = assert_watertight_genus(&m, 2);

    assert!(
        (v1.signed_volume_mm3 - v0.signed_volume_mm3).abs() / v0.signed_volume_mm3 < 1e-11,
        "volume drifted under rigid transform: {} vs {}",
        v1.signed_volume_mm3,
        v0.signed_volume_mm3
    );
    assert!((v1.surface_area_mm2 - v0.surface_area_mm2).abs() / v0.surface_area_mm2 < 1e-11);
}

#[test]
fn binary_stl_roundtrip_preserves_watertight_topology_and_volume() {
    let shapes = [
        box_mesh(6.0, 8.0, 15.0).unwrap(),
        cylinder_mesh(5.0, 20.0, 48).unwrap(),
        sphere_mesh(7.5, 36, 18).unwrap(),
        prism_mesh(6, 3.5, 20.0).unwrap(),
        torus_mesh(12.0, 3.0, 36, 18).unwrap(),
    ];
    let expected_eulers = [2, 2, 2, 2, 0];

    for (orig, &eu) in shapes.iter().zip(&expected_eulers) {
        let orig_val = orig.validate();
        let bytes = orig.to_binary_stl();
        let loaded = parse_stl_bytes(&bytes, "mem.stl", "mm").unwrap();
        let welded = TriMesh::from_loaded_mesh(&loaded, 1e-4).unwrap();
        let w_val = assert_watertight_genus(&welded, eu);
        assert_eq!(w_val.triangle_count, orig_val.triangle_count);
        assert_eq!(w_val.vertex_count, orig_val.vertex_count);
        assert!(
            (w_val.signed_volume_mm3 - orig_val.signed_volume_mm3).abs()
                / orig_val.signed_volume_mm3
                < 1e-5,
            "STL f32 roundtrip volume mismatch: {} vs {}",
            w_val.signed_volume_mm3,
            orig_val.signed_volume_mm3
        );
    }

    // Compatibility with df-cad-bridge's own parametric prism STL generator
    let bridge_stl = generate_prism_binary_stl(6, 2.0, 20.0);
    let bridge_loaded = parse_stl_bytes(&bridge_stl, "hex_bridge.stl", "mm").unwrap();
    let bridge_mesh = TriMesh::from_loaded_mesh(&bridge_loaded, 1e-4).unwrap();
    let bv = assert_watertight_genus(&bridge_mesh, 2);
    let exact_hex = 1.5 * 3.0_f64.sqrt() * 4.0 * 20.0;
    assert!((bv.signed_volume_mm3 - exact_hex).abs() / exact_hex < 1e-5);
}

#[test]
fn validator_detects_open_inverted_non_manifold_edge_vertex_and_degenerate_defects() {
    // 1. Open mesh (remove one face from a box -> boundary edges > 0, not watertight)
    let mut open_box = box_mesh(2.0, 2.0, 2.0).unwrap();
    open_box.triangles.pop();
    let v_open = open_box.validate();
    assert!(!v_open.is_manifold);
    assert!(!v_open.is_watertight);
    assert_eq!(v_open.boundary_edges, 3);
    let open_err = open_box.ensure_watertight().unwrap_err();
    assert!(open_err.contains("open boundary edge"));

    // 2. Inverted normals (swap winding of every triangle -> manifold=true, signed_volume < 0, watertight=false)
    let mut inverted = box_mesh(2.0, 2.0, 2.0).unwrap();
    for t in &mut inverted.triangles {
        t.swap(1, 2);
    }
    let v_inv = inverted.validate();
    assert!(v_inv.is_manifold);
    assert!(!v_inv.is_watertight);
    assert!((v_inv.signed_volume_mm3 + 8.0).abs() < 1e-12);
    let inv_err = inverted.ensure_watertight().unwrap_err();
    assert!(inv_err.contains("signed volume must be > 0"));

    // 3. Flipped single face (inconsistent winding along shared edges)
    let mut flipped_one = box_mesh(2.0, 2.0, 2.0).unwrap();
    flipped_one.triangles[0].swap(1, 2);
    let v_flip = flipped_one.validate();
    assert!(!v_flip.is_manifold);
    assert!(!v_flip.is_watertight);
    assert_eq!(v_flip.inconsistent_winding_edges, 3);
    assert_eq!(v_flip.non_manifold_edges, 3);

    // 4. Non-manifold edge (internal baffle triangle sharing edge with 2 exterior faces -> 3 incident tris)
    let mut baffled = box_mesh(2.0, 2.0, 2.0).unwrap();
    baffled.triangles.push([0, 1, 6]);
    let v_baf = baffled.validate();
    assert!(!v_baf.is_manifold);
    assert!(!v_baf.is_watertight);
    assert!(v_baf.non_manifold_edges > 0);

    // 5. Non-manifold pinched vertex (two tetrahedra sharing only apex vertex 0 -> edges all manifold, vertex 0 non-manifold)
    let pinched = TriMesh::new(
        vec![
            [0.0, 0.0, 0.0],     // 0 shared apex
            [1.0, 0.0, 1.0],     // 1 upper tet
            [-0.5, 0.87, 1.0],   // 2
            [-0.5, -0.87, 1.0],  // 3
            [1.0, 0.0, -1.0],    // 4 lower tet
            [-0.5, 0.87, -1.0],  // 5
            [-0.5, -0.87, -1.0], // 6
        ],
        vec![
            // Upper tet (apex 0, base 1-2-3 at z=+1): outward normals
            [0, 1, 2],
            [0, 2, 3],
            [0, 3, 1],
            [1, 3, 2],
            // Lower tet (apex 0, base 4-5-6 at z=-1): outward normals
            [0, 5, 4],
            [0, 6, 5],
            [0, 4, 6],
            [4, 5, 6],
        ],
    )
    .unwrap();
    let v_pinch = pinched.validate();
    assert_eq!(v_pinch.boundary_edges, 0);
    assert_eq!(v_pinch.non_manifold_edges, 0);
    assert_eq!(v_pinch.inconsistent_winding_edges, 0);
    assert_eq!(v_pinch.connected_components, 2);
    assert_eq!(v_pinch.non_manifold_vertices, 1);
    assert!(!v_pinch.is_manifold);
    assert!(!v_pinch.is_watertight);
    let pinch_err = pinched.ensure_watertight().unwrap_err();
    assert!(pinch_err.contains("non-manifold vertex"));

    // 6. Collinear degenerate triangle and out-of-bounds raw struct (no panic!)
    let dirty = TriMesh {
        vertices: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [99.0, 0.0, 0.0],
        ],
        triangles: vec![[0, 1, 2], [0, 1, 99]],
    };
    let v_dirty = dirty.validate();
    assert!(!v_dirty.is_manifold);
    assert!(!v_dirty.is_watertight);
    assert_eq!(v_dirty.degenerate_triangles, 1);
    assert_eq!(v_dirty.invalid_index_triangles, 1);
    assert_eq!(v_dirty.isolated_vertices, 4);

    // 7. Leading degenerate triangle followed by valid triangles (tests valid_tri_indices mapping)
    let mut lead_deg = box_mesh(2.0, 2.0, 2.0).unwrap();
    lead_deg.triangles.insert(0, [0, 0, 1]);
    let v_lead = lead_deg.validate();
    assert!(!v_lead.is_manifold);
    assert!(!v_lead.is_watertight);
    assert_eq!(v_lead.invalid_index_triangles, 1);
    assert_eq!(v_lead.boundary_edges, 0);
    assert_eq!(v_lead.non_manifold_vertices, 0);
}

#[test]
fn rejects_invalid_primitive_parameters_without_panicking() {
    for bad in [
        box_mesh(0.0, 1.0, 1.0),
        box_mesh(-1.0, 1.0, 1.0),
        box_mesh(f64::NAN, 1.0, 1.0),
        box_mesh(f64::INFINITY, 1.0, 1.0),
        cylinder_mesh(0.0, 10.0, 16),
        cylinder_mesh(5.0, -2.0, 16),
        cylinder_mesh(5.0, 10.0, 2),
        sphere_mesh(0.0, 16, 8),
        sphere_mesh(5.0, 2, 8),
        sphere_mesh(5.0, 16, 1),
        prism_mesh(2, 5.0, 10.0),
        prism_mesh(6, 0.0, 10.0),
        hex_prism_mesh(-3.0, 10.0),
        torus_mesh(5.0, 5.0, 16, 8), // self-touching horn torus rejected
        torus_mesh(5.0, 6.0, 16, 8), // self-intersecting spindle torus rejected
        torus_mesh(5.0, 1.0, 2, 8),
        torus_mesh(5.0, 1.0, 16, 2),
    ] {
        assert!(bad.is_err(), "expected Err, got {bad:?}");
    }
}

#[test]
fn converts_all_workspace_dfproj_examples_and_schema_shapes_to_watertight_meshes() {
    let root = repo_root();
    let examples_dir = root.join("examples");
    let opts = TessellationOptions::default();

    let mut checked_projects = 0usize;
    for entry in fs::read_dir(&examples_dir).expect("read examples/") {
        let entry = entry.unwrap();
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with(".dfproj.json"))
        {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let proj: ProjectFile = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("failed parsing {}: {e}", path.display()));
        let nodes = project_geometry_to_watertight_meshes(&proj, &opts, Some(&root))
            .unwrap_or_else(|e| panic!("failed tessellating {}: {e}", path.display()));
        assert_eq!(nodes.len(), proj.geometry.len());
        for nm in &nodes {
            assert!(
                nm.validation.is_watertight,
                "{}: {:?}",
                nm.id, nm.validation
            );
            assert!(nm.validation.signed_volume_mm3 > 0.0);
        }
        checked_projects += 1;
    }
    assert!(
        checked_projects >= 1,
        "expected at least one .dfproj.json in examples/"
    );

    // Also exercise Cylinder and HexPrism GeometryNode variants with parametric expressions & transforms
    let mut params = BTreeMap::new();
    params.insert("R".to_string(), 12.7);
    params.insert("AF".to_string(), 8.0);
    params.insert("L".to_string(), 25.0);

    let cyl_node = GeometryNode {
        id: "nai_cyl".to_string(),
        role: "scintillator".to_string(),
        component_ref: None,
        shape: GeometryShape::Cylinder {
            radius_mm: "R".to_string(),
            length_mm: "L".to_string(),
        },
        position_mm: [0.0, 0.0, 12.5],
        rotation_deg: [0.0, 0.0, 0.0],
    };
    let cyl_nm = geometry_node_to_watertight_mesh(&cyl_node, &params, &opts, None).unwrap();
    assert!(cyl_nm.validation.is_watertight);
    let exact_cyl = PI * 12.7 * 12.7 * 25.0;
    assert!((cyl_nm.validation.signed_volume_mm3 - exact_cyl).abs() / exact_cyl < 2e-3);

    let hex_node = GeometryNode {
        id: "lyso_hex".to_string(),
        role: "scintillator".to_string(),
        component_ref: None,
        shape: GeometryShape::HexPrism {
            across_flats_mm: "AF".to_string(),
            length_mm: "L * 0.8".to_string(),
        },
        position_mm: [5.0, -3.0, 10.0],
        rotation_deg: [0.0, 0.0, 30.0],
    };
    let hex_nm = geometry_node_to_watertight_mesh(&hex_node, &params, &opts, None).unwrap();
    assert!(hex_nm.validation.is_watertight);
    let exact_hex = 0.5 * 3.0_f64.sqrt() * 8.0 * 8.0 * 20.0;
    assert!((hex_nm.validation.signed_volume_mm3 - exact_hex).abs() / exact_hex < 1e-11);
}
