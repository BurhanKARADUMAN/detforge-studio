use df_pcb::{
    builtin_doc_footprints, is_known_layer, DocPad, DocPart, DrcConfig, DrcViolationKind,
    FootprintLibrary, PcbDoc,
};

fn seg_seg_distance(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let cross = |o: [f64; 2], p: [f64; 2], q: [f64; 2]| {
        (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0])
    };
    if cross(a, b, c) * cross(a, b, d) < 0.0 && cross(c, d, a) * cross(c, d, b) < 0.0 {
        return 0.0;
    }
    let pt = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        let v = [b[0] - a[0], b[1] - a[1]];
        let l2 = v[0] * v[0] + v[1] * v[1];
        let t = if l2 > 0.0 {
            (((p[0] - a[0]) * v[0] + (p[1] - a[1]) * v[1]) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - a[0] - t * v[0]).hypot(p[1] - a[1] - t * v[1])
    };
    pt(a, c, d)
        .min(pt(b, c, d))
        .min(pt(c, a, b))
        .min(pt(d, a, b))
}

fn pad_corners(part: &DocPart, pad: &DocPad) -> [[f64; 2]; 4] {
    let (s, c) = part.rot.to_radians().sin_cos();
    let (hw, hh) = (0.5 * pad.w, 0.5 * pad.h);
    [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]].map(|[dx, dy]| {
        let (x, y) = (pad.x + dx, pad.y + dy);
        [part.x + x * c - y * s, part.y + x * s + y * c]
    })
}

#[test]
fn library_footprints_keep_every_pad_and_stay_inside_their_courtyard() {
    let doc_lib = builtin_doc_footprints();
    let lib = FootprintLibrary::builtin();
    assert_eq!(doc_lib.len(), lib.footprints.len());
    for (name, fp) in &doc_lib {
        assert_eq!(fp.pads.len(), lib.footprints[name].pads.len(), "{name}");
        let c = fp.courtyard.as_ref().expect("built-in courtyard");
        for g in &fp.graphics {
            assert!(is_known_layer(&g.layer), "{name}: {}", g.layer);
            for p in [g.a, g.b, g.center].into_iter().flatten() {
                assert!(p[0] > c.min_x && p[0] < c.max_x, "{name}: {p:?}");
                assert!(p[1] > c.min_y && p[1] < c.max_y, "{name}: {p:?}");
            }
        }
        // Silkscreen never runs over a pad
        for g in fp.graphics.iter().filter(|g| g.layer == "F.SilkS") {
            let (a, b, r) = match (g.a, g.b, g.center) {
                (Some(a), Some(b), _) => (a, b, 0.5 * g.width),
                (_, _, Some(c)) => (c, c, g.radius.unwrap() + 0.5 * g.width),
                _ => panic!("{name}: silk graphic without geometry"),
            };
            for p in &fp.pads {
                let (hw, hh) = (0.5 * p.w, 0.5 * p.h);
                let k = [
                    [p.x - hw, p.y - hh],
                    [p.x + hw, p.y - hh],
                    [p.x + hw, p.y + hh],
                    [p.x - hw, p.y + hh],
                ];
                for i in 0..4 {
                    let d = seg_seg_distance(a, b, k[i], k[(i + 1) % 4]);
                    assert!(d >= r + 0.05, "{name}: silk {d} mm from pad {}", p.num);
                }
            }
        }
    }
    // Pin 1 is marked on the IC, next to pad 1 (upper left in the Y-up frame)
    let soic = &doc_lib["SOIC-8_3.9x4.9mm_P1.27mm"];
    let dot = soic.graphics.iter().find(|g| g.kind == "circle").unwrap();
    let c = dot.center.unwrap();
    assert!(c[0] < -2.0 && c[1] > 1.905, "{c:?}");
}

#[test]
fn tia_example_uses_real_pads_and_its_copper_clears_foreign_pads() {
    for layers in [2, 4] {
        let doc = PcbDoc::from_tia_carrier(layers, true).unwrap();
        let tia = doc.parts.iter().find(|p| p.refdes == "X_TIA").unwrap();
        let fp = &doc.footprints[&tia.footprint_ref];
        assert_eq!(fp.pads.len(), 8, "every SOIC-8 pad is present");
        assert_eq!(tia.pad_nets.len(), 5, "unused pins carry no net");
        for num in tia.pad_nets.keys() {
            assert!(fp.pads.iter().any(|p| &p.num == num), "{num}");
        }
        assert!(fp.pads.iter().all(|p| p.w > p.h));
        assert!(doc.run_drc(&DrcConfig::default()).unwrap().passed());

        let min = doc.rules.min_clearance_mm;
        for part in &doc.parts {
            for pad in &doc.footprints[&part.footprint_ref].pads {
                let net = part.pad_nets.get(&pad.num);
                let k = pad_corners(part, pad);
                for t in doc.tracks.iter().filter(|t| t.layer == "F.Cu") {
                    if net == Some(&t.net) {
                        continue;
                    }
                    let d = (0..4)
                        .map(|i| seg_seg_distance(t.a, t.b, k[i], k[(i + 1) % 4]))
                        .fold(f64::INFINITY, f64::min)
                        - 0.5 * t.width;
                    assert!(
                        d >= min - 1e-6,
                        "{layers}L: {} ({}) is {d:.3} mm from {}.{}",
                        t.id,
                        t.net,
                        part.refdes,
                        pad.num
                    );
                }
            }
        }
    }
}

/// Pads named by the short circuits of a board with two 0.9 x 1.2 mm pads on each part.
fn shorted_pads(tracks: serde_json::Value) -> Vec<String> {
    let mut raw = serde_json::to_value(PcbDoc::from_tia_carrier(2, false).unwrap()).unwrap();
    let pad = |num: &str, x: f64| {
        serde_json::json!({ "num": num, "kind": "smd", "shape": "rect", "x": x, "y": 0.0, "rot": 0.0,
            "w": 0.9, "h": 1.2, "layers": ["F.Cu", "F.Mask", "F.Paste"] })
    };
    let part = |id: &str, y: f64, nets: serde_json::Value| {
        serde_json::json!({ "id": id, "refdes": id, "value": "", "footprint_ref": "R_TWO", "x": 10.0,
            "y": y, "rot": 0.0, "side": "top", "locked": false, "pad_nets": nets })
    };
    raw["footprints"] = serde_json::json!({ "R_TWO": { "name": "R_TWO", "description": "",
        "pads": [pad("1", -1.2), pad("2", 1.2)] } });
    raw["parts"] = serde_json::json!([
        part("FREE", 18.0, serde_json::json!({})),
        part("DIFF", 12.0, serde_json::json!({ "1": "A", "2": "B" })),
        part("SAME", 6.0, serde_json::json!({ "1": "A", "2": "A" })),
    ]);
    raw["nets"] = serde_json::json!([
        { "id": "n1", "name": "A", "class": "default" },
        { "id": "n2", "name": "B", "class": "default" },
    ]);
    raw["tracks"] = tracks;
    let doc = PcbDoc::from_json(&raw.to_string()).unwrap();
    let report = doc.run_drc(&DrcConfig::default()).unwrap();
    let mut pads: Vec<String> = report
        .violations
        .iter()
        .filter(|v| v.kind == DrcViolationKind::ShortCircuit)
        .map(|v| {
            let tail = v.message.split("pad ").nth(1).unwrap();
            tail.split(' ').next().unwrap().to_string()
        })
        .collect();
    pads.sort();
    pads
}

fn trk(id: &str, net: &str, a: [f64; 2], b: [f64; 2]) -> serde_json::Value {
    serde_json::json!({ "id": id, "net": net, "layer": "F.Cu", "width": 0.25, "a": a, "b": b })
}

#[test]
fn drc_counts_tracks_that_join_two_pads_of_one_part_on_true_pad_shapes() {
    // y offsets: through the pad centres, and only over the pad edges (missed by round pads)
    for dy in [0.0, -0.65, 0.65] {
        let t = trk("t", "", [7.0, 18.0 + dy], [13.0, 18.0 + dy]);
        assert_eq!(
            shorted_pads(serde_json::json!([t])),
            ["FREE.1", "FREE.2"],
            "{dy}"
        );
        let t = trk("t", "", [7.0, 12.0 + dy], [13.0, 12.0 + dy]);
        assert_eq!(
            shorted_pads(serde_json::json!([t])),
            ["DIFF.1", "DIFF.2"],
            "{dy}"
        );
        let t = trk("t", "A", [7.0, 12.0 + dy], [13.0, 12.0 + dy]);
        assert_eq!(shorted_pads(serde_json::json!([t])), ["DIFF.2"], "{dy}");
        let t = trk("t", "A", [7.0, 6.0 + dy], [13.0, 6.0 + dy]);
        assert!(shorted_pads(serde_json::json!([t])).is_empty(), "{dy}");
    }
    // Two tracks that meet between the pads
    let halves = serde_json::json!([
        trk("t1", "", [7.0, 18.65], [10.0, 18.65]),
        trk("t2", "", [10.0, 18.65], [13.0, 18.65]),
    ]);
    assert_eq!(shorted_pads(halves), ["FREE.1", "FREE.2"]);
    // 5 um beside the pads: no contact
    let near = trk("t", "", [7.0, 18.73], [13.0, 18.73]);
    assert!(shorted_pads(serde_json::json!([near])).is_empty());
}
