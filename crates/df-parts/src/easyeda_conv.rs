//! Converter from the EasyEDA component JSON (shape strings) to KiCad `.kicad_mod` /
//! `.kicad_sym` text. Pure functions, no network.
//!
//! Units: EasyEDA coordinates are in 10 mil (0.254 mm); y grows downward in both EasyEDA and
//! KiCad footprints (kept), while symbols are flipped to KiCad's y-up. Nothing is invented:
//! a shape the converter does not understand is counted and reported in `notes`, a missing
//! pin number is an error, no courtyard is fabricated.

use crate::error::{PartsError, Result};
use crate::schema_hint::clip;
use serde_json::{json, Value};
use std::fmt::Write as _;

/// mm per EasyEDA unit (10 mil).
pub const MM_PER_UNIT: f64 = 0.254;

fn mm(v: f64) -> f64 {
    v * MM_PER_UNIT
}

fn f(v: f64) -> String {
    let s = format!("{:.4}", if v.abs() < 5e-5 { 0.0 } else { v });
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn qstr(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if c.is_control() => o.push(' '),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn json_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => num(s),
        _ => None,
    }
}

fn pairs(s: &str) -> Vec<(f64, f64)> {
    let v: Vec<f64> = s
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .filter_map(num)
        .collect();
    v.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])).collect()
}

// ---------------------------------------------------------------- SVG path / arc

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Cmd(char),
    Num(f64),
}

fn tokenize(path: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let b: Vec<char> = path.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_alphabetic() && c != 'e' && c != 'E' {
            out.push(Tok::Cmd(c));
            i += 1;
        } else if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            let st = i;
            i += 1;
            while i < b.len()
                && (b[i].is_ascii_digit()
                    || b[i] == '.'
                    || ((b[i] == 'e' || b[i] == 'E') && i + 1 < b.len())
                    || ((b[i] == '-' || b[i] == '+') && matches!(b[i - 1], 'e' | 'E')))
            {
                i += 1;
            }
            if let Some(v) = num(&b[st..i].iter().collect::<String>()) {
                out.push(Tok::Num(v));
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Polyline vertices of a path made of M/L/H/V (absolute and relative) commands.
/// `None` when any other command is present.
fn path_points(path: &str) -> Option<Vec<(f64, f64)>> {
    let t = tokenize(path);
    let mut pts = Vec::new();
    let (mut cx, mut cy) = (0.0, 0.0);
    let mut i = 0;
    let mut cmd = ' ';
    while i < t.len() {
        if let Tok::Cmd(c) = t[i] {
            cmd = c;
            i += 1;
            if matches!(cmd, 'z' | 'Z') {
                continue;
            }
        }
        let n = |k: usize| match t.get(i + k) {
            Some(Tok::Num(v)) => Some(*v),
            _ => None,
        };
        match cmd {
            'M' | 'L' => {
                cx = n(0)?;
                cy = n(1)?;
                i += 2;
            }
            'm' | 'l' => {
                cx += n(0)?;
                cy += n(1)?;
                i += 2;
            }
            'H' => {
                cx = n(0)?;
                i += 1;
            }
            'h' => {
                cx += n(0)?;
                i += 1;
            }
            'V' => {
                cy = n(0)?;
                i += 1;
            }
            'v' => {
                cy += n(0)?;
                i += 1;
            }
            _ => return None,
        }
        pts.push((cx, cy));
    }
    (!pts.is_empty()).then_some(pts)
}

/// Midpoint of the SVG arc `M x1 y1 A rx ry phi large sweep x2 y2` (W3C F.6.5 center
/// parameterization). `None` for degenerate input.
#[allow(clippy::too_many_arguments)]
pub fn svg_arc_mid(
    x1: f64,
    y1: f64,
    rx: f64,
    ry: f64,
    phi_deg: f64,
    large: bool,
    sweep: bool,
    x2: f64,
    y2: f64,
) -> Option<(f64, f64)> {
    if (x1 - x2).abs() < 1e-12 && (y1 - y2).abs() < 1e-12 {
        return None;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-12 || ry < 1e-12 {
        return None;
    }
    let phi = phi_deg.to_radians();
    let (cp, sp) = (phi.cos(), phi.sin());
    let dx = (x1 - x2) / 2.0;
    let dy = (y1 - y2) / 2.0;
    let x1p = cp * dx + sp * dy;
    let y1p = -sp * dx + cp * dy;
    let lam = x1p * x1p / (rx * rx) + y1p * y1p / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }
    let num_ = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut co = if den.abs() < 1e-18 {
        0.0
    } else {
        (num_ / den).max(0.0).sqrt()
    };
    if large == sweep {
        co = -co;
    }
    let cxp = co * rx * y1p / ry;
    let cyp = -co * ry * x1p / rx;
    let cx = cp * cxp - sp * cyp + (x1 + x2) / 2.0;
    let cy = sp * cxp + cp * cyp + (y1 + y2) / 2.0;
    let ang = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let d = ux * vx + uy * vy;
        let l = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let a = (d / l).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            -a
        } else {
            a
        }
    };
    let th1 = ang(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dth = ang(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    );
    if !sweep && dth > 0.0 {
        dth -= std::f64::consts::TAU;
    } else if sweep && dth < 0.0 {
        dth += std::f64::consts::TAU;
    }
    let tm = th1 + dth / 2.0;
    let (ex, ey) = (rx * tm.cos(), ry * tm.sin());
    Some((cp * ex - sp * ey + cx, sp * ex + cp * ey + cy))
}

/// `M x y A rx ry rot large sweep x y` -> (start, mid, end) in EasyEDA units.
fn parse_arc(path: &str) -> Option<[(f64, f64); 3]> {
    let t = tokenize(path);
    let nums: Vec<f64> = t
        .iter()
        .filter_map(|k| if let Tok::Num(v) = k { Some(*v) } else { None })
        .collect();
    let cmds: String = t
        .iter()
        .filter_map(|k| if let Tok::Cmd(c) = k { Some(*c) } else { None })
        .collect();
    if cmds != "MA" || nums.len() != 9 {
        return None;
    }
    let (x1, y1, rx, ry, rot, la, sw, x2, y2) = (
        nums[0], nums[1], nums[2], nums[3], nums[4], nums[5], nums[6], nums[7], nums[8],
    );
    let m = svg_arc_mid(x1, y1, rx, ry, rot, la != 0.0, sw != 0.0, x2, y2)?;
    Some([(x1, y1), m, (x2, y2)])
}

// ---------------------------------------------------------------- footprint

#[derive(Debug, Clone, PartialEq)]
pub struct Model3dRef {
    pub uuid: String,
    /// Source placement attributes exactly as given (strings), plus nothing derived.
    pub placement: Value,
}

#[derive(Debug, Clone)]
pub struct ConvFootprint {
    pub name: String,
    pub text: String,
    pub pad_count: usize,
    pub model: Option<Model3dRef>,
    pub notes: Vec<String>,
}

fn safe_name(s: &str, fallback: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '|' | '"') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let n = n.trim().trim_start_matches('.').to_string();
    if n.is_empty() || n.len() > 128 {
        fallback.to_string()
    } else {
        n
    }
}

fn layer_name(id: &str) -> Option<&'static str> {
    match id {
        "3" => Some("F.SilkS"),
        "4" => Some("B.SilkS"),
        "12" => Some("Dwgs.User"),
        "100" | "101" => Some("F.Fab"),
        _ => None,
    }
}

fn valid_uuid(u: &str) -> bool {
    (4..=64).contains(&u.len())
        && u.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn model_from_svgnode(s: &str) -> Option<Model3dRef> {
    let v: Value = serde_json::from_str(s).ok()?;
    let a = v.get("attrs")?;
    let uuid = a["uuid"].as_str()?.trim();
    if !valid_uuid(uuid) {
        return None;
    }
    let mut p = serde_json::Map::new();
    for k in [
        "c_origin",
        "z",
        "c_rotation",
        "c_width",
        "c_height",
        "title",
    ] {
        if let Some(x) = a.get(k).filter(|x| !x.is_null()) {
            p.insert(k.into(), x.clone());
        }
    }
    p.insert(
        "unit_note".into(),
        json!("EasyEDA birimi (10 mil = 0.254 mm), kaynaktaki ham değerler"),
    );
    Some(Model3dRef {
        uuid: uuid.to_string(),
        placement: Value::Object(p),
    })
}

struct Pad {
    text: String,
}

/// KiCad angle (positive = counter-clockwise on screen) of a pad. The sign of the source angle
/// is taken from the pad's own corner list when it has one; without it the angle is read as
/// clockwise, and a note is added when the two readings would give different copper.
fn pad_angle(
    fl: &[&str],
    (cx, cy): (f64, f64),
    (w, h): (f64, f64),
    rot: f64,
    notes: &mut Vec<String>,
) -> f64 {
    let cw = (-rot).rem_euclid(360.0);
    let circle = !fl[1].eq_ignore_ascii_case("RECT") && (w - h).abs() < 1e-9;
    if (rot / 90.0 - (rot / 90.0).round()).abs() < 1e-9 || circle {
        return cw; // both readings are the same shape
    }
    let corners = pairs(fl.get(10).copied().unwrap_or(""));
    if corners.len() >= 4 {
        let misfit = |deg: f64| {
            let (s, c) = deg.to_radians().sin_cos();
            [(0.5, 0.5), (0.5, -0.5), (-0.5, 0.5), (-0.5, -0.5)]
                .iter()
                .map(|(a, b)| {
                    let (u, v) = (a * w, b * h);
                    let (x, y) = (cx + u * c + v * s, cy - u * s + v * c);
                    corners
                        .iter()
                        .map(|p| (p.0 - x).hypot(p.1 - y))
                        .fold(f64::MAX, f64::min)
                })
                .fold(0.0, f64::max)
        };
        let ccw = rot.rem_euclid(360.0);
        let (a, b) = (misfit(cw), misfit(ccw));
        if a.min(b) <= 0.1 {
            return if b < a { ccw } else { cw };
        }
    }
    notes.push(format!(
        "pad '{}' dönüş yönü kaynaktaki köşelerden doğrulanamadı ({rot}°, saat yönü kabul edildi)",
        clip(fl.get(8).copied().unwrap_or(""), 20)
    ));
    cw
}

/// Whether a slot runs along the pad's x axis: the longer pad side, else (square pad, not
/// rotated) the slot end points given by the source.
fn slot_along_x(
    fl: &[&str],
    (w, h): (f64, f64),
    rot: f64,
    number: &str,
    notes: &mut Vec<String>,
) -> bool {
    if (w - h).abs() > 1e-9 {
        return w > h;
    }
    if let [a, b] = pairs(fl.get(14).copied().unwrap_or(""))[..] {
        let (dx, dy) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
        if rot.abs() < 1e-9 && (dx - dy).abs() > 1e-9 {
            return dx > dy;
        }
    }
    notes.push(format!(
        "pad '{number}' yuva yönü kaynaktan belirlenemedi, pad y ekseni boyunca yazıldı"
    ));
    false
}

#[allow(clippy::too_many_lines)]
fn convert_pad(fl: &[&str], ox: f64, oy: f64, notes: &mut Vec<String>) -> Option<Pad> {
    let g = |i: usize| fl.get(i).copied().unwrap_or("");
    let (cx, cy, w, h) = (num(g(2))?, num(g(3))?, num(g(4))?, num(g(5))?);
    let layer = g(6);
    let number = g(8).trim();
    let hole_r = num(g(9)).unwrap_or(0.0);
    let rot = num(g(11)).unwrap_or(0.0);
    let hole_len = num(g(13)).unwrap_or(0.0);
    let is_slot = hole_r > 0.0 && hole_len > 2.0 * hole_r;
    let plated = !g(15).eq_ignore_ascii_case("N");
    let has_hole = hole_r > 0.0;
    let (x, y) = (mm(cx - ox), mm(cy - oy));
    let (pw, ph) = (mm(w), mm(h));
    if !(pw > 0.0 && ph > 0.0) {
        notes.push(format!(
            "pad '{number}' ölçüsü > 0 değil (kaynaktaki değer korundu)"
        ));
    }
    let kind = if !has_hole {
        "smd"
    } else if plated {
        "thru_hole"
    } else {
        "np_thru_hole"
    };
    let layers = match (kind, layer) {
        ("smd", "2") => "\"B.Cu\" \"B.Paste\" \"B.Mask\"",
        ("smd", "1") => "\"F.Cu\" \"F.Paste\" \"F.Mask\"",
        ("smd", l) => {
            notes.push(format!(
                "pad '{number}' katman {l}: F.Cu varsayılmadı, atlandı"
            ));
            return None;
        }
        ("thru_hole", _) => "\"*.Cu\" \"*.Mask\"",
        _ => "\"*.Cu\" \"*.Mask\"",
    };
    let shape = g(1).to_ascii_uppercase();
    let mut s = String::new();
    let mut polygon: Option<Vec<(f64, f64)>> = None;
    let kshape = match shape.as_str() {
        "ELLIPSE" => {
            if (w - h).abs() < 1e-9 {
                "circle"
            } else {
                "oval"
            }
        }
        "RECT" => "rect",
        "OVAL" => "oval",
        "POLYGON" => {
            let pts = pairs(g(10));
            if pts.len() < 3 {
                notes.push(format!(
                    "çokgen pad '{number}' en az 3 köşe içermiyor, atlandı"
                ));
                return None;
            }
            polygon = Some(pts);
            "custom"
        }
        o => {
            notes.push(format!(
                "bilinmeyen pad şekli '{o}' (pad '{number}') atlandı"
            ));
            return None;
        }
    };
    if is_slot && polygon.is_some() {
        notes.push(format!(
            "çokgen pad '{number}' yuva deliği taşıyor: yalnız yuvarlak delik yazıldı"
        ));
    }
    let mut angle = if polygon.is_none() && rot.abs() > 1e-9 {
        pad_angle(fl, (cx, cy), (w, h), rot, notes)
    } else {
        0.0
    };
    // A slot along the pad's x axis is written as the same pad turned by 90 degrees, so the
    // drill is always `oval <width> <length>` (readers take the first number as the diameter).
    let (mut pw, mut ph) = (pw, ph);
    if is_slot && polygon.is_none() && slot_along_x(fl, (w, h), rot, number, notes) {
        std::mem::swap(&mut pw, &mut ph);
        angle = (angle + 90.0).rem_euclid(360.0);
    }
    let _ = write!(
        s,
        "  (pad {} {} {} (at {} {}",
        qstr(number),
        kind,
        kshape,
        f(x),
        f(y)
    );
    if angle.abs() > 1e-9 {
        let _ = write!(s, " {}", f(angle));
    }
    s.push(')');
    if let Some(pts) = &polygon {
        // anchor is a negligible circle so the copper is exactly the polygon
        let _ = write!(
            s,
            " (size 0.01 0.01) (layers {layers}) (options (clearance outline) (anchor circle)) (primitives (gr_poly (pts"
        );
        for (px, py) in pts {
            let _ = write!(s, " (xy {} {})", f(mm(px - ox) - x), f(mm(py - oy) - y));
        }
        s.push_str(") (width 0) (fill yes)))");
    } else {
        let _ = write!(s, " (size {} {})", f(pw), f(ph));
        if has_hole {
            let d = mm(hole_r * 2.0);
            if is_slot {
                let _ = write!(s, " (drill oval {} {})", f(d), f(mm(hole_len)));
            } else {
                let _ = write!(s, " (drill {})", f(d));
            }
        }
        let _ = write!(s, " (layers {layers})");
    }
    if has_hole && polygon.is_some() {
        let d = mm(hole_r * 2.0);
        // KiCad puts the drill before layers; keep valid by appending a second clause form
        s = s.replacen(
            " (size 0.01 0.01)",
            &format!(" (size 0.01 0.01) (drill {})", f(d)),
            1,
        );
    }
    s.push(')');
    Some(Pad { text: s })
}

/// Converts `packageDetail` (or any object with `dataStr.shape`) to a `.kicad_mod`.
pub fn convert_footprint(pkg: &Value, name_hint: &str) -> Result<ConvFootprint> {
    let ds = &pkg["dataStr"];
    let shapes = ds["shape"]
        .as_array()
        .ok_or_else(|| PartsError::Upstream("kılıf verisinde dataStr.shape dizisi yok".into()))?;
    let ox = json_num(&ds["head"]["x"]).unwrap_or(0.0);
    let oy = json_num(&ds["head"]["y"]).unwrap_or(0.0);
    let name = safe_name(
        ds["head"]["c_para"]["package"]
            .as_str()
            .or_else(|| pkg["title"].as_str())
            .unwrap_or(name_hint),
        name_hint,
    );
    let mut notes = Vec::new();
    let mut body = String::new();
    let mut pads = 0usize;
    let mut skipped: std::collections::BTreeMap<String, usize> = Default::default();
    let mut model: Option<Model3dRef> = None;
    for sh in shapes {
        let Some(line) = sh.as_str() else { continue };
        let fl: Vec<&str> = line.split('~').collect();
        let kind = fl[0];
        match kind {
            "PAD" => match convert_pad(&fl, ox, oy, &mut notes) {
                Some(p) => {
                    pads += 1;
                    body.push_str(&p.text);
                    body.push('\n');
                }
                None => {
                    if !skipped.contains_key("PAD") {
                        notes.push(format!(
                            "çözülemeyen ilk PAD kaydı ({} alan): {}",
                            fl.len(),
                            clip(line, 200)
                        ));
                    }
                    *skipped.entry("PAD".into()).or_default() += 1;
                }
            },
            "HOLE" => {
                let (Some(cx), Some(cy), Some(r)) = (
                    fl.get(1).and_then(|s| num(s)),
                    fl.get(2).and_then(|s| num(s)),
                    fl.get(3).and_then(|s| num(s)),
                ) else {
                    *skipped.entry("HOLE".into()).or_default() += 1;
                    continue;
                };
                let d = mm(r * 2.0);
                let _ = writeln!(
                    body,
                    "  (pad \"\" np_thru_hole circle (at {} {}) (size {} {}) (drill {}) (layers \"*.Cu\" \"*.Mask\"))",
                    f(mm(cx - ox)),
                    f(mm(cy - oy)),
                    f(d),
                    f(d),
                    f(d)
                );
                pads += 1;
            }
            "TRACK" => {
                let (Some(wd), Some(l)) = (fl.get(1).and_then(|s| num(s)), fl.get(2)) else {
                    *skipped.entry("TRACK".into()).or_default() += 1;
                    continue;
                };
                let Some(layer) = layer_name(l) else {
                    *skipped.entry(format!("TRACK(katman {l})")).or_default() += 1;
                    continue;
                };
                let pts = pairs(fl.get(4).copied().unwrap_or(""));
                if pts.len() < 2 {
                    *skipped.entry("TRACK".into()).or_default() += 1;
                    continue;
                }
                for w2 in pts.windows(2) {
                    let _ = writeln!(
                        body,
                        "  (fp_line (start {} {}) (end {} {}) (stroke (width {}) (type solid)) (layer {}))",
                        f(mm(w2[0].0 - ox)),
                        f(mm(w2[0].1 - oy)),
                        f(mm(w2[1].0 - ox)),
                        f(mm(w2[1].1 - oy)),
                        f(mm(wd)),
                        qstr(layer)
                    );
                }
            }
            "CIRCLE" => {
                let n: Vec<Option<f64>> = (1..=4).map(|i| fl.get(i).and_then(|s| num(s))).collect();
                let layer = fl.get(5).and_then(|l| layer_name(l));
                match (n[0], n[1], n[2], n[3], layer) {
                    (Some(cx), Some(cy), Some(r), Some(wd), Some(layer)) => {
                        let _ = writeln!(
                            body,
                            "  (fp_circle (center {} {}) (end {} {}) (stroke (width {}) (type solid)) (fill none) (layer {}))",
                            f(mm(cx - ox)),
                            f(mm(cy - oy)),
                            f(mm(cx - ox + r)),
                            f(mm(cy - oy)),
                            f(mm(wd)),
                            qstr(layer)
                        );
                    }
                    _ => *skipped.entry("CIRCLE".into()).or_default() += 1,
                }
            }
            "ARC" => {
                let wd = fl.get(1).and_then(|s| num(s));
                let layer = fl.get(2).and_then(|l| layer_name(l));
                let arc = fl.get(4).and_then(|p| parse_arc(p));
                match (wd, layer, arc) {
                    (Some(wd), Some(layer), Some([a, m, b])) => {
                        let p = |q: (f64, f64)| format!("{} {}", f(mm(q.0 - ox)), f(mm(q.1 - oy)));
                        let _ = writeln!(
                            body,
                            "  (fp_arc (start {}) (mid {}) (end {}) (stroke (width {}) (type solid)) (layer {}))",
                            p(a),
                            p(m),
                            p(b),
                            f(mm(wd)),
                            qstr(layer)
                        );
                    }
                    _ => *skipped.entry("ARC".into()).or_default() += 1,
                }
            }
            "SVGNODE" => {
                let json_part = line.split_once('~').map(|x| x.1).unwrap_or("");
                match model_from_svgnode(json_part) {
                    Some(mut m) if model.is_none() => {
                        // `c_origin` is in canvas coordinates: usable only with the footprint origin
                        m.placement["fp_origin"] = json!(format!("{ox},{oy}"));
                        model = Some(m);
                    }
                    Some(_) => {
                        *skipped
                            .entry("SVGNODE(ikinci 3B model)".into())
                            .or_default() += 1
                    }
                    None => {
                        if !skipped.contains_key("SVGNODE") {
                            notes.push(format!(
                                "3B başvurusu çözülemedi, gelen SVGNODE: {}",
                                clip(json_part, 200)
                            ));
                        }
                        *skipped.entry("SVGNODE".into()).or_default() += 1;
                    }
                }
            }
            // name the layer: a copper region that is not converted must be visible to the user
            "SOLIDREGION" => {
                let l = fl.get(1).copied().unwrap_or("?");
                *skipped
                    .entry(format!("SOLIDREGION(katman {})", clip(l, 20)))
                    .or_default() += 1
            }
            other => *skipped.entry(other.to_string()).or_default() += 1,
        }
    }
    if pads == 0 {
        return Err(PartsError::Upstream(format!(
            "kılıfta dönüştürülebilen pad yok (şekiller: {skipped:?}; {})",
            notes.join("; ")
        )));
    }
    for (k, n) in &skipped {
        notes.push(format!("dönüştürülmeyen şekil: {k} ×{n}"));
    }
    notes.push("EasyEDA kılıfı courtyard katmanı taşımaz; courtyard uydurulmadı".into());
    let has_th = body.contains(" thru_hole ") || body.contains(" np_thru_hole ");
    let text = format!(
        "(footprint {} (version 20240108) (generator \"detforge_parts\")\n  (layer \"F.Cu\")\n  (attr {})\n{body})\n",
        qstr(&name),
        if has_th { "through_hole" } else { "smd" }
    );
    Ok(ConvFootprint {
        name,
        text,
        pad_count: pads,
        model,
        notes,
    })
}

// ---------------------------------------------------------------- symbol

#[derive(Debug, Clone, Default)]
pub struct SymbolProps {
    pub reference: String,
    pub value: String,
    pub datasheet: Option<String>,
    pub description: Option<String>,
    pub extra: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct ConvSymbol {
    pub name: String,
    pub text: String,
    pub pin_count: usize,
    pub notes: Vec<String>,
}

fn pin_angle_kicad(conn: (f64, f64), body: (f64, f64)) -> f64 {
    let (dx, dy) = (body.0 - conn.0, -(body.1 - conn.1)); // flip to y-up
    let a = dy.atan2(dx).to_degrees();
    ((a / 90.0).round() * 90.0).rem_euclid(360.0)
}

fn electric(code: &str) -> &'static str {
    match code.trim() {
        "1" => "input",
        "2" => "output",
        "3" => "bidirectional",
        "4" => "power_in",
        _ => "unspecified",
    }
}

fn convert_pin(
    line: &str,
    ox: f64,
    oy: f64,
    notes: &mut Vec<String>,
) -> Result<(String, String, String)> {
    let seg: Vec<&str> = line.split("^^").collect();
    if seg.len() < 4 {
        return Err(PartsError::Upstream(format!(
            "sembol pini beklenen bölümlere ayrılamadı ({} bölüm): {}",
            seg.len(),
            clip(line, 200)
        )));
    }
    let st: Vec<&str> = seg[0].split('~').collect();
    let spice = st.get(3).copied().unwrap_or("").trim();
    let shown = seg
        .get(4)
        .map(|s| s.split('~').collect::<Vec<_>>())
        .and_then(|v| v.get(4).map(|t| t.trim().to_string()))
        .unwrap_or_default();
    let number = if !shown.is_empty() {
        shown.clone()
    } else {
        spice.to_string()
    };
    if number.is_empty() {
        return Err(PartsError::Upstream(format!(
            "sembol pininin numarası kaynakta yok; uydurulmadı (gelen: {})",
            clip(line, 200)
        )));
    }
    if !spice.is_empty() && !shown.is_empty() && spice != shown {
        notes.push(format!(
            "pin numarası: görünen '{shown}' ≠ spice '{spice}', görünen kullanıldı"
        ));
    }
    let (sx, sy) = (
        st.get(4).and_then(|s| num(s)),
        st.get(5).and_then(|s| num(s)),
    );
    let dot: Vec<&str> = seg[1].split('~').collect();
    let dot_pt = (
        dot.first().and_then(|s| num(s)),
        dot.get(1).and_then(|s| num(s)),
    );
    let path = seg[2].split('~').next().unwrap_or("");
    let pts = path_points(path)
        .ok_or_else(|| PartsError::Upstream(format!("pin '{number}' yolu çözülemedi: {path}")))?;
    let (p0, p1) = (pts[0], *pts.last().unwrap());
    let dist = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let anchor = match dot_pt {
        (Some(x), Some(y)) => (x, y),
        _ => match (sx, sy) {
            (Some(x), Some(y)) => (x, y),
            _ => p0,
        },
    };
    let (conn, body) = if dist(anchor, p0) <= dist(anchor, p1) {
        (p0, p1)
    } else {
        (p1, p0)
    };
    let len = dist(conn, body);
    if len < 1e-9 {
        return Err(PartsError::Upstream(format!("pin '{number}' uzunluğu 0")));
    }
    let ang = pin_angle_kicad(conn, body);
    let name = seg[3]
        .split('~')
        .nth(4)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("~")
        .to_string();
    let (px, py) = (mm(conn.0 - ox), -mm(conn.1 - oy));
    let text = format!(
        "      (pin {} line (at {} {} {}) (length {}) (name {} (effects (font (size 1.27 1.27)))) (number {} (effects (font (size 1.27 1.27)))))\n",
        electric(st.get(2).copied().unwrap_or("")),
        f(px),
        f(py),
        f(ang),
        f(mm(len)),
        qstr(&name),
        qstr(&number)
    );
    Ok((number, name, text))
}

/// Converts `dataStr` of the symbol (head + shape strings) to a `.kicad_sym` library with one symbol.
pub fn convert_symbol(ds: &Value, name: &str, props: &SymbolProps) -> Result<ConvSymbol> {
    let shapes = ds["shape"]
        .as_array()
        .ok_or_else(|| PartsError::Upstream("sembol verisinde shape dizisi yok".into()))?;
    let ox = json_num(&ds["head"]["x"]).unwrap_or(0.0);
    let oy = json_num(&ds["head"]["y"]).unwrap_or(0.0);
    let sname = safe_name(name, "SYMBOL");
    let mut notes = Vec::new();
    let mut gfx = String::new();
    let mut pins = String::new();
    let mut pin_nums = std::collections::BTreeSet::new();
    let mut skipped: std::collections::BTreeMap<String, usize> = Default::default();
    let pt = |x: f64, y: f64| format!("{} {}", f(mm(x - ox)), f(-mm(y - oy)));
    for sh in shapes {
        let Some(line) = sh.as_str() else { continue };
        let fl: Vec<&str> = line.split('~').collect();
        match fl[0] {
            "P" => {
                let (n, _, t) = convert_pin(line, ox, oy, &mut notes)?;
                if !pin_nums.insert(n.clone()) {
                    notes.push(format!("yinelenen pin numarası '{n}'"));
                }
                pins.push_str(&t);
            }
            "R" => {
                let v: Vec<Option<f64>> = (1..=6).map(|i| fl.get(i).and_then(|s| num(s))).collect();
                if let (Some(x), Some(y), Some(w), Some(h)) = (v[0], v[1], v[4], v[5]) {
                    let _ = writeln!(
                        gfx,
                        "      (rectangle (start {}) (end {}) (stroke (width 0.254) (type default)) (fill (type background)))",
                        pt(x, y),
                        pt(x + w, y + h)
                    );
                } else {
                    *skipped.entry("R".into()).or_default() += 1;
                }
            }
            "PL" | "PG" => {
                let mut p = pairs(fl.get(1).copied().unwrap_or(""));
                if p.len() < 2 {
                    *skipped.entry(fl[0].to_string()).or_default() += 1;
                    continue;
                }
                if fl[0] == "PG" {
                    p.push(p[0]);
                }
                let _ = writeln!(
                    gfx,
                    "      (polyline (pts {}) (stroke (width 0.254) (type default)) (fill (type none)))",
                    p.iter()
                        .map(|(x, y)| format!("(xy {})", pt(*x, *y)))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            "E" => {
                let v: Vec<Option<f64>> = (1..=4).map(|i| fl.get(i).and_then(|s| num(s))).collect();
                match (v[0], v[1], v[2], v[3]) {
                    (Some(x), Some(y), Some(rx), Some(ry)) if (rx - ry).abs() < 1e-9 => {
                        let _ = writeln!(
                            gfx,
                            "      (circle (center {}) (radius {}) (stroke (width 0.254) (type default)) (fill (type none)))",
                            pt(x, y),
                            f(mm(rx))
                        );
                    }
                    _ => *skipped.entry("E".into()).or_default() += 1,
                }
            }
            other => *skipped.entry(other.to_string()).or_default() += 1,
        }
    }
    if pin_nums.is_empty() {
        return Err(PartsError::Upstream(format!(
            "sembolde pin yok (kaynakta yok; şekiller: {skipped:?})"
        )));
    }
    for (k, n) in &skipped {
        notes.push(format!("dönüştürülmeyen sembol şekli: {k} ×{n}"));
    }
    let mut t = String::new();
    let _ = writeln!(
        t,
        "(kicad_symbol_lib (version 20231120) (generator \"detforge_parts\")\n  (symbol {} (in_bom yes) (on_board yes)",
        qstr(&sname)
    );
    let prop = |k: &str, v: &str| {
        format!(
            "    (property {} {} (at 0 0 0) (effects (font (size 1.27 1.27)) hide))\n",
            qstr(k),
            qstr(v)
        )
    };
    t.push_str(&prop("Reference", &props.reference));
    t.push_str(&prop("Value", &props.value));
    t.push_str(&prop("Footprint", ""));
    t.push_str(&prop("Datasheet", props.datasheet.as_deref().unwrap_or("")));
    t.push_str(&prop(
        "Description",
        props.description.as_deref().unwrap_or(""),
    ));
    for (k, v) in &props.extra {
        t.push_str(&prop(k, v));
    }
    if !gfx.is_empty() {
        let _ = writeln!(
            t,
            "    (symbol {} \n{gfx}    )",
            qstr(&format!("{sname}_0_1"))
        );
    }
    let _ = writeln!(
        t,
        "    (symbol {} \n{pins}    )\n  )\n)",
        qstr(&format!("{sname}_1_1"))
    );
    Ok(ConvSymbol {
        name: sname,
        text: t,
        pin_count: pin_nums.len(),
        notes,
    })
}

/// Replaces `custom` (polygon) pads by a bounding-box `rect` ONLY for analysis/preview: the
/// stored `.kicad_mod` keeps the real polygon. Returns the text and how many pads changed.
pub fn bbox_custom_pads(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut n = 0;
    while let Some(i) = rest.find("(pad ") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        // balanced end of this pad form (string aware)
        let (mut depth, mut instr, mut esc, mut end) = (0i32, false, false, tail.len());
        for (k, c) in tail.char_indices() {
            if instr {
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    instr = false;
                }
                continue;
            }
            match c {
                '"' => instr = true,
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = k + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        let pad = &tail[..end];
        if pad.contains(" custom ") && pad.contains("(xy ") {
            let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for seg in pad.split("(xy ").skip(1) {
                let body = seg.split(')').next().unwrap_or("");
                let v: Vec<f64> = body.split_whitespace().filter_map(num).collect();
                if v.len() == 2 {
                    x0 = x0.min(v[0]);
                    x1 = x1.max(v[0]);
                    y0 = y0.min(v[1]);
                    y1 = y1.max(v[1]);
                }
            }
            if x1 > x0 && y1 > y0 {
                let np = pad.replacen(" custom ", " rect ", 1).replacen(
                    " (size 0.01 0.01)",
                    &format!(" (size {} {})", f(x1 - x0), f(y1 - y0)),
                    1,
                );
                out.push_str(&np);
                n += 1;
                rest = &tail[end..];
                continue;
            }
        }
        out.push_str(pad);
        rest = &tail[end..];
    }
    out.push_str(rest);
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{check, parse_footprint};
    use crate::symbol::SymbolLib;

    // Hand-written synthetic data in the EasyEDA shape-string format (not downloaded).
    fn syn_pkg() -> Value {
        json!({
          "title": "SYN-PKG",
          "dataStr": {
            "head": {"x": "4000", "y": "3000", "c_para": {"package": "SYN-PKG"}},
            "shape": [
              "PAD~RECT~3990~2990~10~6~1~~1~0~~0~id1~0~~Y~0",
              "PAD~ELLIPSE~4010~2990~8~8~1~~2~0~~0~id2~0~~Y~0",
              "PAD~OVAL~3990~3010~12~6~2~~3~0~~90~id3~0~~Y~0",
              "PAD~RECT~4010~3010~12~12~11~~4~4~~0~id4~0~~Y~0",
              "PAD~RECT~4000~3020~12~12~11~~5~4~~0~id5~10~~N~0",
              "PAD~POLYGON~4000~3000~10~10~1~~6~0~3995 2995 4005 2995 4005 3005 3995 3005~0~id6~0~~Y~0",
              "HOLE~3980~3000~5~id7~0",
              "TRACK~1~3~~3980 2980 4020 2980 4020 3020~id8~0",
              "TRACK~1~99~~3980 2980 4020 2980~id9~0",
              "CIRCLE~4000~3000~3~1~3~id10~0",
              "ARC~1~3~~M 4010 3000 A 10 10 0 0 1 4000 3010~~id11~0",
              "SOLIDREGION~99~~M 0 0 L 1 1~solid~id12~~~~0",
              "SVGNODE~{\"gId\":\"g1\",\"attrs\":{\"c_etype\":\"3dModel\",\"uuid\":\"abc123def\",\"z\":\"0\",\"c_origin\":\"4000,3000\",\"c_rotation\":\"0,0,90\",\"title\":\"SYN\"}}"
            ]
          }
        })
    }

    #[test]
    fn units_and_pad_shapes() {
        let c = convert_footprint(&syn_pkg(), "x").unwrap();
        assert_eq!(c.pad_count, 7);
        let t = &c.text;
        // 10 EasyEDA units = 2.54 mm, pad origin relative to the head origin
        assert!(
            t.contains("(pad \"1\" smd rect (at -2.54 -2.54) (size 2.54 1.524)"),
            "{t}"
        );
        assert!(
            t.contains("(pad \"2\" smd circle (at 2.54 -2.54) (size 2.032 2.032)"),
            "{t}"
        );
        // oval on the bottom layer, rotated 90 (clockwise in EasyEDA -> 270 in KiCad)
        assert!(t.contains("(pad \"3\" smd oval (at -2.54 2.54 270) (size 3.048 1.524) (layers \"B.Cu\" \"B.Paste\" \"B.Mask\")"), "{t}");
        // plated hole: diameter = 2 * radius * 0.254
        assert!(
            t.contains("(pad \"4\" thru_hole rect (at 2.54 2.54) (size 3.048 3.048) (drill 2.032)"),
            "{t}"
        );
        // non-plated slot hole -> np_thru_hole with oval drill (length 10 units)
        assert!(
            t.contains("(pad \"5\" np_thru_hole rect") && t.contains("(drill oval 2.032 2.54)"),
            "{t}"
        );
        // polygon pad keeps its vertices relative to the pad center
        assert!(
            t.contains("(pad \"6\" smd custom (at 0 0)")
                && t.contains("(xy -1.27 -1.27)")
                && t.contains("(xy 1.27 1.27)"),
            "{t}"
        );
        // free hole
        assert!(
            t.contains("(pad \"\" np_thru_hole circle (at -5.08 0) (size 2.54 2.54) (drill 2.54)"),
            "{t}"
        );
        assert!(
            t.contains("(fp_line (start -5.08 -5.08) (end 5.08 -5.08)"),
            "{t}"
        );
        assert!(t.contains("(fp_circle (center 0 0) (end 0.762 0)"), "{t}");
        assert!(t.contains("(fp_arc (start 2.54 0) (mid"), "{t}");
        assert!(c
            .notes
            .iter()
            .any(|n| n.contains("SOLIDREGION(katman 99) ×1")));
        assert!(c.notes.iter().any(|n| n.contains("TRACK(katman 99)")));
        assert!(c.notes.iter().any(|n| n.contains("courtyard uydurulmadı")));
        let m = c.model.unwrap();
        assert_eq!(m.uuid, "abc123def");
        assert_eq!(m.placement["c_rotation"], "0,0,90");
        assert_eq!(m.placement["c_origin"], "4000,3000");
        assert_eq!(m.placement["fp_origin"], "4000,3000");
        assert!(!t.contains("CrtYd"), "courtyard üretilmemeli");
    }

    #[test]
    fn converted_footprint_parses_and_polygon_is_bbox_for_analysis() {
        let c = convert_footprint(&syn_pkg(), "x").unwrap();
        let (a, n) = bbox_custom_pads(&c.text);
        assert_eq!(n, 1);
        assert!(
            a.contains("(pad \"6\" smd rect (at 0 0) (size 2.54 2.54)"),
            "{a}"
        );
        assert!(c.text.contains(" custom "), "saklanan metin çokgeni korur");
        let pf = parse_footprint(&c.text).unwrap();
        assert_eq!(pf.custom_pads_as_bbox, 1);
        assert_eq!(pf.fp.pads.len(), 7);
        let by = |n: &str| pf.fp.pads.iter().find(|p| p.number == n).unwrap();
        assert_eq!(by("4").drill_mm, Some(2.032));
        assert_eq!(by("3").rotation_deg, 270.0);
        // no courtyard in the source -> the consistency check says so, nothing is invented
        let cons = check(None, Some(&pf));
        assert!(cons.issues.iter().any(|i| i.code == "courtyard_yok"));
        assert_eq!(cons.mechanical_pads, 2);
    }

    fn one_pad(line: &str) -> ConvFootprint {
        convert_footprint(
            &json!({"dataStr":{"head":{"x":0,"y":0},"shape":[line]}}),
            "x",
        )
        .unwrap()
    }

    #[test]
    fn slot_follows_the_long_side_of_the_pad() {
        // slot 4 x 14 units: in a 20x10 pad it can only run along x
        let c = one_pad("PAD~OVAL~0~0~20~10~11~~1~2~~0~i~14~~Y~0");
        let slot = "(size 2.54 5.08) (drill oval 1.016 3.556)";
        assert!(
            c.text.contains(&format!("oval (at 0 0 90) {slot}")),
            "{}",
            c.text
        );
        let c = one_pad("PAD~OVAL~0~0~10~20~11~~1~2~~0~i~14~~Y~0");
        assert!(
            c.text.contains(&format!("oval (at 0 0) {slot}")),
            "{}",
            c.text
        );
        // square pad: the slot end points decide; without them the note says it is unknown
        let c = one_pad("PAD~RECT~0~0~20~20~11~~1~2~~0~i~14~-5 0 5 0~Y~0");
        assert!(c.text.contains("rect (at 0 0 90)"), "{}", c.text);
        let c = one_pad("PAD~RECT~0~0~20~20~11~~1~2~~0~i~14~~Y~0");
        assert!(c.notes.iter().any(|n| n.contains("yuva yönü")));
        // parses back with the slot WIDTH as the drill diameter
        let pf = parse_footprint(&c.text).unwrap();
        assert_eq!(pf.fp.pads[0].drill_mm, Some(1.016));
    }

    #[test]
    fn rotation_sign_comes_from_the_source_corners() {
        // 20x10 pad turned by 30 degrees; corner lists for both senses (y grows downward)
        let corners = |deg: f64| {
            let (s, c) = deg.to_radians().sin_cos();
            [(10.0, 5.0), (-10.0, 5.0), (-10.0, -5.0), (10.0, -5.0)]
                .iter()
                .map(|(u, v)| format!("{:.4} {:.4}", u * c - v * s, u * s + v * c))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // clockwise on screen = positive SVG angle -> KiCad 330; the other sense -> 30
        for (svg, kicad) in [(30.0, "330"), (-30.0, "30")] {
            let c = one_pad(&format!(
                "PAD~RECT~0~0~20~10~1~~1~0~{}~30~i~0~~Y~0",
                corners(svg)
            ));
            assert!(
                c.text.contains(&format!("(at 0 0 {kicad})")),
                "{svg}: {}",
                c.text
            );
            assert!(!c.notes.iter().any(|n| n.contains("dönüş yönü")));
        }
        let c = one_pad("PAD~RECT~0~0~20~10~1~~1~0~~30~i~0~~Y~0");
        assert!(c.notes.iter().any(|n| n.contains("dönüş yönü")));
    }

    #[test]
    fn unreadable_records_are_shown_in_the_report() {
        let e = convert_footprint(
            &json!({"dataStr":{"head":{"x":0,"y":0},"shape":["PAD~STAR~0~0~1~1~1~~7~0"]}}),
            "x",
        )
        .unwrap_err();
        assert!(e.message().contains("PAD~STAR~0~0"), "{e}");
    }

    #[test]
    fn rejects_garbage_and_empty() {
        assert!(convert_footprint(&json!({}), "x").is_err());
        assert!(convert_footprint(
            &json!({"dataStr": {"shape": ["TRACK~1~3~~1 2 3 4~i~0"]}}),
            "x"
        )
        .is_err());
        let bad = json!({"dataStr":{"head":{"x":0,"y":0},"shape":["PAD~RECT~x~y~1~1~1~~1~0~~0~i","PAD~STAR~0~0~1~1~1~~1~0~~0~i~0~~Y"]}});
        assert!(convert_footprint(&bad, "x").is_err());
        let nan = json!({"dataStr":{"head":{"x":0,"y":0},"shape":["PAD~RECT~NaN~0~1~1~1~~1~0~~0~i","PAD~RECT~0~0~1~1~1~~1~0~~0~i~0~~Y"]}});
        let c = convert_footprint(&nan, "x").unwrap();
        assert_eq!(c.pad_count, 1);
        // hostile uuid never becomes a model reference
        assert!(model_from_svgnode(r#"{"attrs":{"uuid":"../../x"}}"#).is_none());
        assert!(model_from_svgnode(r#"{"attrs":{"uuid":"a b"}}"#).is_none());
        // name sanitising
        assert_eq!(safe_name("a/b:c", "x"), "a_b_c");
    }

    #[test]
    fn arc_midpoint_is_on_the_circle_and_on_the_chosen_side() {
        // quarter circle of radius 10 around (0,0) from (10,0) to (0,10), sweep=1 (clockwise in y-down)
        let m = svg_arc_mid(10.0, 0.0, 10.0, 10.0, 0.0, false, true, 0.0, 10.0).unwrap();
        let r = (m.0 * m.0 + m.1 * m.1).sqrt();
        assert!((r - 10.0).abs() < 1e-9, "{m:?}");
        assert!(m.0 > 0.0 && m.1 > 0.0, "{m:?}");
        // other side with the large-arc flag: midpoint lies in the opposite half
        let m2 = svg_arc_mid(10.0, 0.0, 10.0, 10.0, 0.0, true, false, 0.0, 10.0).unwrap();
        assert!(m2.0 < 0.0 && m2.1 < 0.0, "{m2:?}");
        assert!(svg_arc_mid(1.0, 1.0, 5.0, 5.0, 0.0, false, true, 1.0, 1.0).is_none());
        assert!(svg_arc_mid(0.0, 0.0, 0.0, 5.0, 0.0, false, true, 1.0, 1.0).is_none());
        assert!(parse_arc("M 0 0 L 1 1").is_none());
    }

    fn syn_sym() -> Value {
        json!({
          "head": {"x": "400", "y": "300"},
          "shape": [
            "R~390~290~~~20~30~#880000~1~0~none~r1~0",
            "P~show~1~1~370~295~180~p1~0^^370~295^^M 370 295 h 20~#880000^^1~375~299~0~IN+~end~~~#0000FF^^1~395~294~0~1~start~~~#0000FF^^0~367~295^^0~M 370 295 L 367 295",
            "P~show~2~2~430~295~0~p2~0^^430~295^^M 430 295 h -20~#880000^^1~425~299~0~OUT~start~~~#0000FF^^1~405~294~0~2~end~~~#0000FF",
            "P~show~4~3~400~270~90~p3~0^^400~270^^M 400 270 v 20~#880000^^1~400~280~0~VCC~start~~~#0000FF^^1~400~265~0~3~end~~~#0000FF",
            "P~show~0~4~400~330~270~p4~0^^400~330^^M 400 330 v -20~#880000^^1~400~320~0~GND~start~~~#0000FF^^1~400~335~0~4~end~~~#0000FF"
          ]
        })
    }

    #[test]
    fn symbol_pins_numbers_directions_and_roundtrip() {
        let props = SymbolProps {
            reference: "U".into(),
            value: "SYN".into(),
            datasheet: Some("https://example.org/syn.pdf".into()),
            description: Some("synthetic".into()),
            extra: vec![("LCSC Part".into(), "C0".into())],
        };
        let c = convert_symbol(&syn_sym(), "SYN", &props).unwrap();
        assert_eq!(c.pin_count, 4);
        // left pin: connection at x=-30*0.254... (370-400)*0.254 = -7.62, body is to the right -> angle 0
        assert!(
            c.text
                .contains("(pin input line (at -7.62 1.27 0) (length 5.08) (name \"IN+\""),
            "{}",
            c.text
        );
        // right pin: body to the left -> 180
        assert!(
            c.text
                .contains("(pin output line (at 7.62 1.27 180) (length 5.08) (name \"OUT\""),
            "{}",
            c.text
        );
        // top pin (y-down 270 < 300): body below -> in KiCad y-up the body is at -y -> 270
        assert!(
            c.text
                .contains("(pin power_in line (at 0 7.62 270) (length 5.08) (name \"VCC\""),
            "{}",
            c.text
        );
        assert!(
            c.text
                .contains("(pin unspecified line (at 0 -7.62 90) (length 5.08) (name \"GND\""),
            "{}",
            c.text
        );
        assert!(
            c.text
                .contains("(rectangle (start -2.54 2.54) (end 2.54 -5.08)"),
            "{}",
            c.text
        );
        // our own symbol reader resolves it and finds the numbers
        let lib = SymbolLib::parse(&c.text).unwrap();
        let r = lib.resolve("SYN").unwrap();
        let mut nums: Vec<_> = r.pins.iter().map(|p| p.number.as_str()).collect();
        nums.sort();
        assert_eq!(nums, ["1", "2", "3", "4"]);
        assert_eq!(r.properties["Datasheet"], "https://example.org/syn.pdf");
        assert_eq!(r.properties["LCSC Part"], "C0");
        // pins match the pads of a footprint with the same numbers
        let fp = parse_footprint(
            &convert_footprint(
                &json!({"dataStr":{"head":{"x":0,"y":0},"shape":[
            "PAD~RECT~0~0~10~6~1~~1~0~~0~a~0~~Y","PAD~RECT~20~0~10~6~1~~2~0~~0~b~0~~Y",
            "PAD~RECT~0~20~10~6~1~~3~0~~0~c~0~~Y","PAD~RECT~20~20~10~6~1~~4~0~~0~d~0~~Y"]}}),
                "x",
            )
            .unwrap()
            .text,
        )
        .unwrap();
        let cons = check(Some(&r), Some(&fp));
        assert!(
            cons.missing_pads.is_empty() && cons.extra_pads.is_empty(),
            "{cons:?}"
        );
    }

    #[test]
    fn symbol_without_pin_number_is_an_error_not_a_guess() {
        let ds = json!({"head":{"x":0,"y":0},"shape":["P~show~0~~0~0~0~p~0^^0~0^^M 0 0 h 10~#000^^1~0~0~0~A~end^^1~0~0~0~~start"]});
        let e = convert_symbol(&ds, "X", &SymbolProps::default()).unwrap_err();
        assert!(e.message().contains("numarası kaynakta yok"), "{e}");
        assert!(convert_symbol(&json!({"shape": []}), "X", &SymbolProps::default()).is_err());
        assert!(convert_symbol(&json!({}), "X", &SymbolProps::default()).is_err());
    }

    #[test]
    fn number_formatting_is_clean() {
        assert_eq!(f(2.0), "2");
        assert_eq!(f(-0.0), "0");
        assert_eq!(f(1.27), "1.27");
        assert_eq!(f(-0.00001), "0");
        assert_eq!(f(0.30479999), "0.3048");
    }
}
