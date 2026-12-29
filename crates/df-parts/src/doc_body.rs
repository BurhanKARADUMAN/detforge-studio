//! Footprint of a part as a `detforge.pcb/v2` footprint body, ready to be placed on a board (PC.5).
//!
//! Everything comes from the footprint text. KiCad's y-down coordinates become y-up; arcs are
//! sampled as polylines. What the document cannot hold is left out and counted in the body's
//! `not_converted` field, and a courtyard is written only when the source draws one.

use crate::check::ParsedFootprint;
use crate::graphics::footprint_graphics;
use df_pcb::{is_known_layer, is_valid_pad_layer, sample_arc_points};
use df_pcb::{DocCourtyard, DocFootprint, DocFootprintGraphic};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const ARC_STEPS: usize = 24;
/// Stroke `[mm]` of outlines whose source states none (the document needs a width above zero).
const FALLBACK_STROKE_MM: f64 = 0.12;

/// Point of a graphic item, turned to y-up (adding zero turns `-0.0` into `0.0`).
fn point(v: &Value) -> Option<[f64; 2]> {
    Some([v.get(0)?.as_f64()?, -v.get(1)?.as_f64()? + 0.0])
}

/// One graphic item of [`footprint_graphics`] as a document graphic.
fn graphic(item: &Value) -> Option<DocFootprintGraphic> {
    let layer = item["layer"].as_str().filter(|l| is_known_layer(l))?;
    let mut g = DocFootprintGraphic {
        kind: String::new(),
        layer: layer.to_string(),
        a: None,
        b: None,
        center: None,
        radius: None,
        poly: Vec::new(),
        width: item["width"]
            .as_f64()
            .filter(|w| *w > 0.0)
            .unwrap_or(FALLBACK_STROKE_MM),
        extra: BTreeMap::new(),
    };
    match item["t"].as_str()? {
        "rect" => {
            g.kind = "rect".into();
            (g.a, g.b) = (Some(point(&item["a"])?), Some(point(&item["b"])?));
        }
        "circle" => {
            g.kind = "circle".into();
            g.center = Some(point(&item["c"])?);
            g.radius = Some(item["r"].as_f64().filter(|r| *r > 0.0)?);
        }
        "arc" => {
            let (a, m, b) = (point(&item["a"])?, point(&item["m"])?, point(&item["b"])?);
            g.kind = "polyline".into();
            // control points on one line describe a straight stroke
            g.poly = sample_arc_points(a, m, b, ARC_STEPS).unwrap_or_else(|_| vec![a, b]);
        }
        _ => {
            g.poly = item["pts"]
                .as_array()?
                .iter()
                .map(point)
                .collect::<Option<_>>()?;
            if item["closed"] == true {
                g.kind = "polygon".into();
            } else if let [a, b] = g.poly[..] {
                g.kind = "line".into();
                (g.a, g.b) = (Some(a), Some(b));
                g.poly.clear();
            } else {
                g.kind = "polyline".into();
            }
        }
    }
    Some(g)
}

/// Bounding box of everything drawn on the courtyard layers.
fn courtyard(graphics: &[DocFootprintGraphic]) -> Option<DocCourtyard> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut grow = |p: [f64; 2], r: f64| {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - r);
            hi[k] = hi[k].max(p[k] + r);
        }
    };
    for g in graphics.iter().filter(|g| g.layer.ends_with(".CrtYd")) {
        for p in g.a.iter().chain(&g.b).chain(&g.poly) {
            grow(*p, 0.0);
        }
        if let (Some(c), Some(r)) = (g.center, g.radius) {
            grow(c, r);
        }
    }
    (lo[0] < hi[0] && lo[1] < hi[1]).then(|| DocCourtyard {
        min_x: lo[0],
        min_y: lo[1],
        max_x: hi[0],
        max_y: hi[1],
        extra: BTreeMap::new(),
    })
}

/// Document body of a parsed footprint; `text` is the `.kicad_mod` source it was parsed from.
pub fn doc_body(pf: &ParsedFootprint, text: &str) -> DocFootprint {
    let mut body = DocFootprint::from_footprint(&pf.fp);
    // Pad layers the board model does not know (adhesive, user drawings) are left out. A pad with
    // no other layer goes with them: an empty list would mean "default copper".
    let (mut layers, mut pads) = (0usize, 0usize);
    body.pads.retain_mut(|p| {
        let had = p.layers.len();
        p.layers = std::mem::take(&mut p.layers)
            .into_iter()
            .flat_map(|l| match l.as_str() {
                "F&B.Cu" => vec!["F.Cu".to_string(), "B.Cu".to_string()],
                _ => vec![l],
            })
            .filter(|l| {
                is_valid_pad_layer(l) || {
                    layers += 1;
                    false
                }
            })
            .collect();
        let keep = had == 0 || !p.layers.is_empty();
        pads += usize::from(!keep);
        keep
    });

    let drawn = footprint_graphics(text).unwrap_or(Value::Null);
    let mut graphics = drawn["skipped"].as_u64().unwrap_or(0) as usize;
    for item in drawn["items"].as_array().into_iter().flatten() {
        match graphic(item) {
            Some(g) => body.graphics.push(g),
            None => graphics += 1,
        }
    }
    body.courtyard = courtyard(&body.graphics);
    if pf.custom_pads_as_bbox > 0 {
        body.extra
            .insert("custom_pads_as_bbox".into(), json!(pf.custom_pads_as_bbox));
    }
    if graphics + layers + pads > 0 {
        body.extra.insert(
            "not_converted".into(),
            json!({"graphics": graphics, "pad_layers": layers, "pads": pads}),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::parse_footprint;
    use df_pcb::{DocPart, PcbDoc};

    fn body(text: &str) -> DocFootprint {
        doc_body(&parse_footprint(text).unwrap(), text)
    }

    // Hand-written synthetic footprint (not library data); deliberately not symmetric in y.
    const FP: &str = r#"(footprint "SYN" (layer "F.Cu") (descr "synthetic")
      (fp_line (start -1 -2) (end 1 -2) (stroke (width 0.1) (type solid)) (layer "F.Fab"))
      (fp_line (start -1 3) (end 1 3) (width 0.15) (layer "F.SilkS"))
      (fp_arc (start -1 0) (mid 0 -1) (end 1 0) (layer "F.SilkS"))
      (fp_circle (center 0 1) (end 0 1.5) (layer "F.Fab"))
      (fp_poly (pts (xy -2 -2.5) (xy 2 -2.5) (xy 2 3.5) (xy -2 3.5)) (layer "F.CrtYd"))
      (pad "1" smd roundrect (at -1 -2 30) (size 0.6 1) (layers "F.Cu" "F.Paste" "F.Mask") (roundrect_rratio 0.2))
      (pad "2" thru_hole circle (at 1 3) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask" "F.Adhes")))"#;

    #[test]
    fn geometry_is_mirrored_to_y_up_and_nothing_is_lost() {
        let b = body(FP);
        assert_eq!((b.pads[0].x, b.pads[0].y, b.pads[0].rot), (-1.0, 2.0, 30.0));
        assert_eq!(b.pads[0].roundrect_ratio, Some(0.2));
        assert_eq!((b.pads[1].y, b.pads[1].drill), (-3.0, Some(0.8)));
        assert_eq!(b.pads[1].layers, ["*.Cu", "*.Mask"]);
        let c = b.courtyard.as_ref().unwrap();
        assert_eq!((c.min_x, c.min_y, c.max_x, c.max_y), (-2.0, -3.5, 2.0, 2.5));
        let kinds: Vec<&str> = b.graphics.iter().map(|g| g.kind.as_str()).collect();
        assert_eq!(kinds, ["line", "line", "polyline", "circle", "polygon"]);
        // both spellings of the stroke width are read; the arc has none
        let widths: Vec<f64> = b.graphics.iter().take(3).map(|g| g.width).collect();
        assert_eq!(widths, [0.1, 0.15, FALLBACK_STROKE_MM]);
        // the arc bulges upwards on the board, through its middle point
        let top = b.graphics[2].poly.iter().map(|p| p[1]).fold(0.0, f64::max);
        assert!((top - 1.0).abs() < 1e-9, "{top}");
        assert_eq!(
            b.extra["not_converted"],
            json!({"graphics": 0, "pad_layers": 1, "pads": 0})
        );
    }

    #[test]
    fn placed_body_makes_a_valid_document_that_survives_a_round_trip() {
        let mut doc = PcbDoc::new_empty("Parts", 60.0, 40.0, 2).unwrap();
        doc.footprints.insert("SYN".into(), body(FP));
        let part: DocPart = serde_json::from_value(json!({
            "id": "part-1", "refdes": "U1", "value": "SYN", "mpn": "SYN-1", "footprint_ref": "SYN",
            "x": 10.0, "y": 10.0, "datasheet": "https://example.org/s.pdf",
            "library": {"id": "ornek/syn", "provider": "ornek"},
        }))
        .unwrap();
        doc.parts.push(part);
        assert!(
            doc.validate_issues().is_empty(),
            "{:?}",
            doc.validate_issues()
        );
        let text = serde_json::to_string(&doc).unwrap();
        let back = PcbDoc::parse_json_unvalidated(&text).unwrap();
        assert_eq!(back, doc);
        assert_eq!(back.parts[0].extra["library"]["id"], "ornek/syn");
    }

    #[test]
    fn missing_courtyard_stays_missing() {
        let b = body(r#"(footprint "X" (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))"#);
        assert!(b.courtyard.is_none() && b.graphics.is_empty() && b.extra.is_empty());
    }

    #[test]
    fn a_pad_only_on_unknown_layers_does_not_become_copper() {
        let b = body(
            r#"(footprint "X" (pad "1" smd rect (at 0 0) (size 1 1) (layers "F&B.Cu"))
              (pad "2" smd rect (at 3 0) (size 1 1) (layers "F.Adhes")))"#,
        );
        assert_eq!(b.pads.len(), 1);
        assert_eq!(b.pads[0].layers, ["F.Cu", "B.Cu"]);
        assert_eq!(b.extra["not_converted"]["pads"], 1);
    }
}
