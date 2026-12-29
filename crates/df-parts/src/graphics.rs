//! Drawing data for previews: symbol body + pins and footprint outline graphics, read from the
//! KiCad text exactly as the source gives them (numbers only, millimetres).
//!
//! Symbol coordinates are y-up, footprint coordinates y-down (as in the files). Items that this
//! reader does not draw (curves, old radius/angle arcs) are counted in `skipped`, never hidden.

use crate::sexpr::{self, Node};
use crate::symbol::SymbolLib;
use serde_json::{json, Value};

const MAX_ITEMS: usize = 5000;
/// Pin name offset KiCad applies when the file does not state one (20 mil).
const DEFAULT_NAME_OFFSET: f64 = 0.508;

fn num(n: &Node) -> Option<f64> {
    n.atom()?.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn point(n: &Node, tag: &str) -> Option<[f64; 2]> {
    let l = n.child(tag)?;
    Some([num(l.get(1)?)?, num(l.get(2)?)?])
}

fn points(n: &Node) -> Option<Vec<[f64; 2]>> {
    let mut out = Vec::new();
    for p in n.child("pts")?.iter().skip(1) {
        if p.head() != Some("xy") {
            return None;
        }
        let l = p.list()?;
        out.push([num(l.get(1)?)?, num(l.get(2)?)?]);
    }
    (out.len() >= 2).then_some(out)
}

/// One drawable primitive; `kind` is the KiCad tag without the `fp_` prefix.
fn primitive(n: &Node, kind: &str) -> Option<Value> {
    Some(match kind {
        "line" => json!({"t": "poly", "pts": [point(n, "start")?, point(n, "end")?]}),
        "rect" | "rectangle" => {
            json!({"t": "rect", "a": point(n, "start")?, "b": point(n, "end")?})
        }
        "polyline" => json!({"t": "poly", "pts": points(n)?}),
        "poly" => json!({"t": "poly", "pts": points(n)?, "closed": true}),
        "circle" => {
            let c = point(n, "center")?;
            let r = match n.child("radius").and_then(|r| r.get(1)) {
                Some(r) => num(r)?,
                None => {
                    let e = point(n, "end")?;
                    (e[0] - c[0]).hypot(e[1] - c[1])
                }
            };
            json!({"t": "circle", "c": c, "r": r})
        }
        "arc" => json!({
            "t": "arc", "a": point(n, "start")?, "m": point(n, "mid")?, "b": point(n, "end")?,
        }),
        _ => return None,
    })
}

/// `hide` flag in either spelling: bare atom or `(hide yes)`.
fn is_hidden(n: &Node) -> bool {
    n.list()
        .unwrap_or(&[])
        .iter()
        .any(|a| matches!(a, Node::Atom { text, quoted: false } if text == "hide"))
        || n.child("hide")
            .is_some_and(|h| h.get(1).and_then(Node::atom) != Some("no"))
}

/// `NAME_<unit>_<style>` -> (unit, style); unit 0 belongs to every unit.
fn unit_style(name: &str) -> (u32, u32) {
    let mut it = name.rsplitn(3, '_');
    let style = it.next().and_then(|s| s.parse().ok());
    let unit = it.next().and_then(|s| s.parse().ok());
    match (unit, style, it.next()) {
        (Some(u), Some(s), Some(_)) => (u, s),
        _ => (0, 0),
    }
}

/// Body graphics and pins (position = electrical end, `rot` points towards the body) of `name`.
/// The alternative (De Morgan) body style is not drawn. `None` when the symbol is not in `text`.
pub fn symbol_graphics(text: &str, name: &str) -> Option<Value> {
    let lib = SymbolLib::parse(text).ok()?;
    let node = lib.find(&lib.resolve(name).ok()?.pins_from)?;
    let (mut items, mut pins) = (Vec::new(), Vec::new());
    let mut skipped = 0usize;
    let mut units = 1u32;
    let mut groups: Vec<(u32, &Node)> = vec![(0, node)];
    for sub in node.children("symbol") {
        let sub_name = sub.list().and_then(|l| l.get(1)).and_then(Node::atom);
        let (unit, style) = unit_style(sub_name.unwrap_or(""));
        units = units.max(unit);
        if style <= 1 {
            groups.push((unit, sub));
        }
    }
    for (unit, g) in groups {
        for c in g.list().unwrap_or(&[]).iter().skip(2) {
            if items.len() + pins.len() >= MAX_ITEMS {
                skipped += 1;
                continue;
            }
            match c.head() {
                Some("pin") => {
                    let at = c.child("at").unwrap_or(&[]);
                    let get = |i: usize| at.get(i).and_then(num);
                    let sub = |tag: &str| c.child(tag).and_then(|l| l.get(1));
                    let len = sub("length").and_then(num);
                    let (Some(x), Some(y), Some(len)) = (get(1), get(2), len) else {
                        skipped += 1;
                        continue;
                    };
                    let label = |tag: &str| sub(tag).and_then(Node::atom).unwrap_or("").to_string();
                    let hidden = is_hidden(c);
                    pins.push(json!({
                        "number": label("number"), "name": label("name"), "x": x, "y": y,
                        "rot": get(3).unwrap_or(0.0), "len": len, "unit": unit, "hidden": hidden,
                    }));
                }
                Some(k @ ("rectangle" | "polyline" | "circle" | "arc" | "bezier")) => {
                    match primitive(c, k) {
                        Some(mut v) => {
                            v["unit"] = json!(unit);
                            items.push(v);
                        }
                        None => skipped += 1,
                    }
                }
                _ => {}
            }
        }
    }
    let labels = |tag: &str| node.children(tag).any(is_hidden);
    let offset = node
        .child("pin_names")
        .and_then(|l| l.iter().find(|n| n.head() == Some("offset")))
        .and_then(|o| num(o.list()?.get(1)?));
    Some(json!({
        "units": units, "items": items, "pins": pins, "skipped": skipped,
        "names_hidden": labels("pin_names"), "numbers_hidden": labels("pin_numbers"),
        "name_offset": offset.unwrap_or(DEFAULT_NAME_OFFSET),
    }))
}

/// Line width in either spelling: `(width W)` or `(stroke (width W) ..)`.
fn stroke_width(n: &Node) -> Option<f64> {
    let stroke = n
        .child("stroke")
        .and_then(|s| s.iter().find(|x| x.head() == Some("width")))
        .and_then(Node::list);
    num(stroke.or_else(|| n.child("width"))?.get(1)?)
}

/// Silkscreen / fabrication / courtyard graphics and the 3D model paths named by the footprint.
pub fn footprint_graphics(text: &str) -> Option<Value> {
    let root = sexpr::parse(text).ok()?;
    let mut items = Vec::new();
    let mut skipped = 0usize;
    for c in root.list()?.iter().skip(1) {
        let Some(kind) = c.head().and_then(|h| h.strip_prefix("fp_")) else {
            continue;
        };
        let layer = c.child("layer").and_then(|l| l.get(1)).and_then(Node::atom);
        let Some(layer) = layer.filter(|l| {
            [".SilkS", ".Fab", ".CrtYd"].iter().any(|s| l.ends_with(s)) && !kind.starts_with("text")
        }) else {
            continue;
        };
        match primitive(c, kind).filter(|_| items.len() < MAX_ITEMS) {
            Some(mut v) => {
                v["layer"] = json!(layer);
                v["width"] = json!(stroke_width(c));
                items.push(v);
            }
            None => skipped += 1,
        }
    }
    let models: Vec<&str> = root
        .children("model")
        .filter_map(|m| m.list()?.get(1)?.atom())
        .collect();
    Some(json!({"items": items, "skipped": skipped, "model_refs": models}))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written synthetic symbol and footprint (not library data).
    const SYM: &str = r#"(kicad_symbol_lib (version 20231120)
      (symbol "B" (symbol "B_0_1" (rectangle (start -5 5) (end 5 -5)) (bezier (pts (xy 0 0) (xy 1 1))))
        (symbol "B_1_1" (circle (center 0 0) (radius 2))
          (pin input line (at -7.5 2.5 0) (length 2.5) (name "IN") (number "1")))
        (symbol "B_2_1" (arc (start 0 0) (mid 1 1) (end 2 0))
          (pin output line (at 7.5 0 180) (length 2.5) (name "OUT") (number "2")) (pin input line (name "X") (number "3")))
        (symbol "B_1_2" (polyline (pts (xy 0 0) (xy 1 0)))))
      (symbol "D" (extends "B")))"#;

    #[test]
    fn symbol_units_pins_and_skipped_items() {
        let g = symbol_graphics(SYM, "D").unwrap();
        assert_eq!(g["units"], 2);
        assert_eq!(g["items"].as_array().unwrap().len(), 3);
        assert_eq!(g["items"][0]["unit"], 0);
        let pins = g["pins"].as_array().unwrap();
        assert_eq!(pins.len(), 2);
        assert_eq!(
            (pins[1]["x"].as_f64(), pins[1]["rot"].as_f64()),
            (Some(7.5), Some(180.0))
        );
        // the curve and the pin without a position are counted, not invented
        assert_eq!(g["skipped"], 2);
        assert!(symbol_graphics(SYM, "NOPE").is_none());
    }

    #[test]
    fn pin_label_flags_are_read() {
        let lib = |f: &str| format!("(kicad_symbol_lib (symbol \"S\" {f} (symbol \"S_1_1\")))");
        let g = |f: &str| symbol_graphics(&lib(f), "S").unwrap();
        let v = g("(pin_names (offset 0) hide) (pin_numbers (hide yes))");
        assert!(v["names_hidden"] == true && v["numbers_hidden"] == true);
        assert_eq!(v["name_offset"], 0.0);
        let v = g("(pin_names (hide no))");
        assert!(v["names_hidden"] == false && v["numbers_hidden"] == false);
        assert_eq!(v["name_offset"], 0.508);
    }

    #[test]
    fn footprint_layers_and_model_refs() {
        let fp = r#"(footprint "F" (fp_line (start 0 0) (end 1 0) (layer "F.SilkS"))
          (fp_circle (center 0 0) (end 3 4) (layer "F.Fab")) (fp_rect (start -1 -1) (end 1 1) (layer "F.CrtYd"))
          (fp_line (start 0 0) (end 1 0) (layer "F.Cu")) (fp_arc (start 0 0) (end 1 0) (angle 90) (layer "F.SilkS"))
          (fp_text user "x" (at 0 0) (layer "F.Fab")) (model "${DIR}/syn.step" (offset (xyz 0 0 0))))"#;
        let g = footprint_graphics(fp).unwrap();
        assert_eq!(g["items"].as_array().unwrap().len(), 3);
        assert_eq!(g["items"][1]["r"], 5.0);
        assert_eq!(g["skipped"], 1);
        assert_eq!(g["model_refs"][0], "${DIR}/syn.step");
    }

    #[test]
    fn hostile_text_gives_none_or_skips() {
        assert!(footprint_graphics("(((").is_none());
        let g = footprint_graphics(
            r#"(footprint "F" (fp_line (start nan 0) (end inf 1) (layer "F.Fab")))"#,
        );
        assert_eq!(g.unwrap()["skipped"], 1);
    }
}
