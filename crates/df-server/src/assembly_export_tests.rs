use super::*;
use serde_json::json;
use std::path::PathBuf;

fn post(path: &str, body: &Value) -> (u16, Value) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let r = crate::workbench_route("POST", path, &serde_json::to_vec(body).unwrap(), &root)
        .expect("route");
    (r.code, serde_json::from_slice(&r.body).unwrap())
}

fn stl(enclosure: &Value, piece: &str) -> (u16, Value) {
    post(
        "/api/assembly/enclosure-stl",
        &json!({ "enclosure": enclosure, "piece": piece }),
    )
}

/// Box with openings in all six walls, floor and lid standoffs, and a pose that must not matter.
fn full_box() -> Value {
    let rect = |w: f64, h: f64| json!({ "kind": "rect", "width_mm": w, "height_mm": h });
    let hole = |d: f64| json!({ "kind": "circle", "diameter_mm": d });
    let op = |id: &str, wall: &str, uv: [f64; 2], shape: Value| json!({ "id": id, "wall": wall, "center_uv_mm": uv, "shape": shape });
    let post = |id: &str, x: f64, y: f64, h: f64, base: &str| json!({ "id": id, "position_xy_mm": [x, y], "height_mm": h, "outer_diameter_mm": 5.0, "hole_diameter_mm": 2.5, "base_face": base });
    json!({
        "kind": "parametric", "inner_size_mm": [40.0, 30.0, 20.0], "wall_thickness_mm": 2.0,
        "pose": { "position_mm": [7.0, -3.0, 11.0], "rotation_deg": [10.0, 20.0, 30.0] },
        "standoffs": [post("a", -14.0, -9.0, 6.0, "-z"), post("b", 14.0, 9.0, 6.0, "-z"), post("c", 14.0, -9.0, 4.0, "+z")],
        "openings": [
            op("px", "+x", [3.0, -2.0], rect(8.0, 6.0)), op("nx", "-x", [-4.0, 1.0], hole(5.0)),
            op("py", "+y", [5.0, 0.0], hole(6.0)), op("ny", "-y", [-6.0, 2.0], rect(4.0, 9.0)),
            op("pz", "+z", [-3.0, 4.0], rect(10.0, 5.0)), op("pz2", "+z", [6.0, 4.0], hole(3.0)),
            op("nz", "-z", [0.0, 0.0], hole(7.0))
        ]
    })
}

#[test]
fn enclosure_stl_is_one_closed_solid_with_the_volume_of_its_parts() {
    // Area of the 24-gon that stands for a circle of diameter d
    let gon = |d: f64| 24.0 * 0.5 * (0.5 * d) * (0.5 * d) * (PI / 12.0).sin();
    let sides = 2.0 * 2.0 * (34.0 + 40.0) * 20.0;
    let slab = 44.0 * 34.0 * 2.0;
    let tube = |h: f64| (gon(5.0) - gon(2.5)) * h;
    let body =
        slab + sides - 2.0 * (48.0 + gon(5.0) + gon(6.0) + 36.0 + gon(7.0)) + 2.0 * tube(6.0);
    let lid = slab - 2.0 * (50.0 + gon(3.0)) + tube(4.0);
    // One shell with a tunnel per opening: whole = two spheres joined by 7 tubes, body = a cup
    // with 5 tubes, lid = a plate with 2 tubes. Blind standoff holes do not change the count.
    for (piece, volume, euler) in [
        ("whole", body + lid, 2 + 2 - 2 * 7),
        ("body", body, 2 - 2 * 5),
        ("lid", lid, 2 - 2 * 2),
    ] {
        let (code, v) = stl(&full_box(), piece);
        assert_eq!(code, 200, "{piece}: {v}");
        let bytes = crate::decode_base64(v["stl_base64"].as_str().unwrap()).unwrap();
        assert_eq!(bytes.len(), v["byte_count"].as_u64().unwrap() as usize);
        validate_stl_integrity(&bytes).unwrap();
        let mesh =
            TriMesh::from_loaded_mesh(&parse_stl_bytes(&bytes, "t.stl", "mm").unwrap(), 1e-5)
                .unwrap();
        let check = mesh.ensure_watertight().unwrap();
        assert!(
            (check.volume_mm3 - volume).abs() < 1e-2,
            "{piece}: {} != {volume}",
            check.volume_mm3
        );
        assert_eq!(check.euler_characteristic, euler, "{piece}");
        assert_eq!(v["validation"]["is_watertight"], true);
        // Not placed: the cavity stays centred on the origin
        let (lo, hi) = mesh.bounds_mm();
        assert!((lo[0] + 22.0).abs() < 1e-5 && (hi[1] - 17.0).abs() < 1e-5);
        assert!((hi[2] - if piece == "body" { 10.0 } else { 12.0 }).abs() < 1e-5);
    }
}

#[test]
fn exported_box_can_be_checked_again_as_a_user_stl() {
    let (_, v) = stl(&full_box(), "whole");
    let (code, again) = post(
        "/api/assembly/check",
        &json!({ "enclosure": { "kind": "stl", "stl_base64": v["stl_base64"] } }),
    );
    assert_eq!(code, 200, "{again}");
    let volume = again["bodies"][0]["volume_mm3"].as_f64().unwrap();
    assert!((volume - v["validation"]["volume_mm3"].as_f64().unwrap()).abs() < 1e-3);
}

#[test]
fn boxes_without_a_single_closed_mesh_are_refused_with_the_reason() {
    let with = |path: &str, value: Value| {
        let mut b = full_box();
        *b.pointer_mut(path).unwrap() = value;
        b
    };
    for (what, enclosure, piece, field) in [
        (
            "standoff in the wall",
            with("/standoffs/0/position_xy_mm", json!([-18.0, 0.0])),
            "whole",
            "standoffs[a]",
        ),
        (
            "standoff up to the lid",
            with("/standoffs/0/height_mm", json!(20.0)),
            "whole",
            "standoffs[a]",
        ),
        (
            "standoffs in each other",
            with("/standoffs/1/position_xy_mm", json!([-12.0, -9.0])),
            "body",
            "standoffs[a]",
        ),
        (
            "standoff in an opening",
            with("/openings/6/center_uv_mm", json!([-12.0, -9.0])),
            "body",
            "enclosure",
        ),
        (
            "openings in each other",
            with("/openings/5/center_uv_mm", json!([0.0, 4.0])),
            "lid",
            "enclosure",
        ),
        (
            "opening into the corner",
            with("/openings/6/center_uv_mm", json!([17.0, 0.0])),
            "body",
            "openings[nz]",
        ),
        (
            "zero wall",
            with("/wall_thickness_mm", json!(0.0)),
            "whole",
            "wall_thickness_mm",
        ),
        (
            "user STL",
            json!({ "kind": "stl", "stl_ascii": "solid x\nendsolid x" }),
            "whole",
            "enclosure",
        ),
    ] {
        let (code, v) = stl(&enclosure, piece);
        assert!(code == 400 || code == 422, "{what}: {code} {v}");
        assert!(v.get("stl_base64").is_none(), "{what}");
        assert!(v.to_string().contains(field), "{what}: {v}");
    }
    // The same tall standoff is fine once the lid is a separate piece
    let (code, v) = stl(&with("/standoffs/0/height_mm", json!(20.0)), "body");
    assert_eq!(code, 200, "{v}");
}

#[test]
fn geometry_is_the_checked_meshes_plus_a_representative_coupling_layer() {
    let mut body = json!({
        "crystal": { "shape": { "kind": "box", "x_mm": 4.0, "y_mm": 4.0, "z_mm": 10.0 }, "readout_face": "-z",
                     "pose": { "position_mm": [0.0, 0.0, 5.0] } },
        "coupling": { "nominal_thickness_mm": 0.5 },
        "sipm": { "package_size_mm": [3.0, 3.0, 1.0], "active_area_mm": [3.0, 3.0], "active_face": "+z",
                  "pose": { "position_mm": [1.0, 0.0, -1.0] } },
        "enclosure": full_box()
    });
    let (code, plain) = post("/api/assembly/check", &body);
    assert_eq!(code, 200, "{plain}");
    assert!(plain.get("geometry").is_none(), "not asked for");
    body["options"] = json!({ "include_geometry": true });
    let (_, v) = post("/api/assembly/check", &body);
    let drawn = v["geometry"]["bodies"].as_array().unwrap();
    let mesh_of = |b: &Value| {
        let p: Vec<f64> = serde_json::from_value(b["positions_mm"].clone()).unwrap();
        let i: Vec<usize> = serde_json::from_value(b["indices"].clone()).unwrap();
        TriMesh::new(
            p.chunks(3).map(|c| [c[0], c[1], c[2]]).collect(),
            i.chunks(3).map(|c| [c[0], c[1], c[2]]).collect(),
        )
        .unwrap()
    };
    let reports = v["bodies"].as_array().unwrap();
    assert_eq!(drawn.len(), reports.len() + 1);
    for b in drawn {
        let mesh = mesh_of(b);
        mesh.ensure_watertight().unwrap();
        let volume = mesh.signed_volume_mm3();
        if b["id"] == "coupling" {
            // 2.5 mm x 3 mm shared area, 0.5 mm thick, below the crystal face at z = 0
            assert!((volume - 3.75).abs() < 1e-6, "{volume}");
            let (lo, hi) = mesh.bounds_mm();
            assert_eq!((lo[2], hi[2]), (-0.5, 0.0));
            assert_eq!(b["is_representative"], true);
            assert!(!reports.iter().any(|r| r["id"] == "coupling"));
        } else {
            let r = reports.iter().find(|r| r["id"] == b["id"]).unwrap();
            assert!((volume - r["volume_mm3"].as_f64().unwrap()).abs() < 1e-3);
        }
    }
    // Pieces move apart along the stack: crystal furthest, SiPM fixed, walls outwards
    let explode = |id: &str| -> Vec<f64> {
        let b = drawn.iter().find(|b| b["id"] == id).unwrap();
        serde_json::from_value(b["explode"].clone()).unwrap()
    };
    assert_eq!(explode("sipm"), [0.0, 0.0, 0.0]);
    assert_eq!(explode(plain["bodies"][0]["id"].as_str().unwrap())[2], 2.0);
    assert_eq!(explode("coupling")[2], 1.0);
    let (up, down) = (
        explode("enclosure:wall_+z"),
        explode("enclosure:standoff_a"),
    );
    assert!((0..3).all(|k| (up[k] + down[k]).abs() < 1e-9));
    assert!(v["geometry"]["board_matrix"].is_null());
}
