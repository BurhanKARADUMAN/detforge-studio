//! Parts entered by hand from a datasheet (`elle` provider): pin table -> KiCad symbol, package
//! dimensions -> approximate IPC-7351 land pattern -> KiCad footprint.
//!
//! Only what the user typed is used; a dimension that was not entered is an error, never a
//! guess. The land pattern is APPROXIMATE and always carries the [`VERIFY`] label.
//!
//! Method (IPC-7351 dimensioning, root-sum-square tolerances):
//! `Z = Lmin + 2 JT + sqrt(CL^2 + F^2 + P^2)`, `G = Smax - 2 JH - sqrt(CS^2 + F^2 + P^2)`,
//! `X = Wmin + 2 JS + sqrt(CW^2 + F^2 + P^2)` with `CS = sqrt(CL^2 + 2 CT^2)` and `Smax`
//! reduced by half the difference between the worst-case and the RSS tolerance of S.
//! The fillet goals JT/JH/JS and the default F, P are the commonly published IPC-7351B values;
//! they were not compared with the text of the standard, hence the label.

use crate::error::{PartsError, Result};
use crate::local::sanitize_id;
use crate::provider::{FetchedPart, SourceFile};
use crate::sexpr::{self, Node};
use df_pcb::footprint::{
    write_kicad_mod, Footprint, FootprintBounds, FootprintPad, PadKind, PadShape,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub const PROVIDER: &str = "elle";
pub const VERIFY: &str = "elle doğrulanmalı";
pub const LICENSE: &str =
    "Kullanıcının datasheet'ten elle girdiği veri; DetForge datasheet ile karşılaştırmadı";
const MAX_PINS: usize = 512;
const MAX_PADS: usize = 256;
const MAX_MM: f64 = 200.0;
/// Pads closer than this are reported in the notes.
const NARROW_GAP_MM: f64 = 0.2;

/// Electrical pin types of the KiCad symbol format.
pub const PIN_TYPES: &[&str] = &[
    "unspecified",
    "input",
    "output",
    "bidirectional",
    "tri_state",
    "passive",
    "free",
    "power_in",
    "power_out",
    "open_collector",
    "open_emitter",
    "no_connect",
];

/// Datasheet dimension. One value alone is used for both limits (zero tolerance, noted).
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dim {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinSpec {
    pub number: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    /// SOIC, SSOP, SOT-23, QFP: leads outside the body.
    GullWing,
    /// DFN, QFN: terminals under the body edge.
    NoLead,
    /// Two-terminal rectangular chip.
    Chip,
    /// Leads in holes; drill and pad diameter come from the user.
    ThroughHole,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Density {
    /// Most copper.
    A,
    #[default]
    B,
    /// Least copper.
    C,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Thermal {
    #[serde(default)]
    pub number: String,
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackageSpec {
    pub kind: PackageKind,
    #[serde(default)]
    pub density: Density,
    /// Lead positions in the left (and, with two rows, the right) column.
    #[serde(default)]
    pub per_side: usize,
    /// Lead positions in the bottom and top rows of a four-sided package (0 = two-sided).
    #[serde(default)]
    pub per_end: usize,
    /// Positions (counter-clockwise from the top left, 1-based) that carry no lead.
    #[serde(default)]
    pub skip: Vec<usize>,
    pub pitch_mm: Option<f64>,
    /// L: outer distance over the leads / terminals, left to right.
    #[serde(default)]
    pub span: Dim,
    /// L of the top/bottom rows; empty = same as `span`.
    #[serde(default)]
    pub span_end: Dim,
    /// T: length of the soldered foot / terminal.
    #[serde(default)]
    pub lead_length: Dim,
    /// W: width of the lead / terminal.
    #[serde(default)]
    pub lead_width: Dim,
    /// Largest body size (x = between the two columns).
    pub body_x_mm: Option<f64>,
    pub body_y_mm: Option<f64>,
    pub thermal: Option<Thermal>,
    /// Through hole only: 1 or 2 columns, column distance, hole and pad diameter.
    pub columns: Option<usize>,
    pub column_spacing_mm: Option<f64>,
    pub drill_mm: Option<f64>,
    pub pad_diameter_mm: Option<f64>,
    /// F and P of the method.
    pub fabrication_tol_mm: Option<f64>,
    pub placement_tol_mm: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManualSpec {
    pub name: String,
    pub mpn: Option<String>,
    pub manufacturer: Option<String>,
    pub category: Option<String>,
    pub description: Option<String>,
    /// Reference letter(s); empty = `U`.
    pub refdes: Option<String>,
    pub datasheet_url: Option<String>,
    /// Where the numbers were read (page, table, revision).
    pub datasheet_ref: Option<String>,
    pub package_name: Option<String>,
    pub pins: Vec<PinSpec>,
    pub package: PackageSpec,
}

fn bad(m: impl Into<String>) -> PartsError {
    PartsError::BadRequest(m.into())
}

fn clean(field: &str, v: &Option<String>, max: usize) -> Result<Option<String>> {
    let Some(t) = v.as_deref().map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if t.chars().count() > max || t.chars().any(char::is_control) {
        return Err(bad(format!(
            "'{field}' en çok {max} karakter olmalı ve denetim karakteri içermemeli"
        )));
    }
    Ok(Some(t.to_string()))
}

fn size(field: &str, v: Option<f64>) -> Result<f64> {
    let v = v.ok_or_else(|| bad(format!("'{field}' girilmedi; datasheet'teki değeri yazın")))?;
    if v.is_finite() && v > 0.0 && v <= MAX_MM {
        Ok(v)
    } else {
        Err(bad(format!(
            "'{field}' 0 ile {MAX_MM} mm arasında olmalı (verilen {v})"
        )))
    }
}

fn dim(field: &str, d: Dim, notes: &mut Vec<String>) -> Result<[f64; 2]> {
    let (a, b) = match (d.min, d.max) {
        (Some(a), Some(b)) => (Some(a), Some(b)),
        (None, None) => (None, None),
        (one, other) => {
            notes.push(format!(
                "'{field}' için tek değer girildi: tolerans 0 sayıldı"
            ));
            (one.or(other), one.or(other))
        }
    };
    let (a, b) = (size(field, a)?, size(field, b)?);
    if a > b {
        return Err(bad(format!("'{field}' min ({a}) max'tan ({b}) büyük")));
    }
    Ok([a, b])
}

/// Solder fillet goals and courtyard excess [mm].
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Goals {
    pub toe: f64,
    pub heel: f64,
    pub side: f64,
    pub courtyard: f64,
}

/// Goals for a lead form; `size` is the pitch (gull wing) or the body length (chip) in mm.
pub fn goals(kind: PackageKind, density: Density, size: f64) -> Goals {
    let i = density as usize;
    let g = |toe: [f64; 3], heel: [f64; 3], side: [f64; 3], courtyard: [f64; 3]| Goals {
        toe: toe[i],
        heel: heel[i],
        side: side[i],
        courtyard: courtyard[i],
    };
    let normal = [0.5, 0.25, 0.1];
    match kind {
        PackageKind::GullWing if size > 0.625 => g(
            [0.55, 0.35, 0.15],
            [0.45, 0.35, 0.25],
            [0.05, 0.03, 0.01],
            normal,
        ),
        PackageKind::GullWing => g(
            [0.55, 0.35, 0.15],
            [0.45, 0.35, 0.25],
            [0.01, -0.02, -0.04],
            normal,
        ),
        PackageKind::NoLead => g([0.4, 0.3, 0.2], [0.0; 3], [-0.04; 3], normal),
        PackageKind::Chip if size < 1.6 => g(
            [0.3, 0.2, 0.1],
            [0.0; 3],
            [0.05, 0.0, -0.05],
            [0.2, 0.15, 0.1],
        ),
        PackageKind::Chip => g([0.55, 0.35, 0.15], [0.0; 3], [0.05, 0.0, -0.05], normal),
        PackageKind::ThroughHole => g([0.0; 3], [0.0; 3], [0.0; 3], normal),
    }
}

/// Outer distance Z, inner distance G and width X of a pad pair [mm].
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Land {
    pub z_mm: f64,
    pub g_mm: f64,
    pub x_mm: f64,
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Land pattern of one row pair from `[min, max]` L, T, W (see the module text).
pub fn land(l: [f64; 2], t: [f64; 2], w: [f64; 2], j: Goals, f: f64, p: f64) -> Result<Land> {
    let rss = |c: f64| (c * c + f * f + p * p).sqrt();
    let (cl, ct, cw) = (l[1] - l[0], t[1] - t[0], w[1] - w[0]);
    let cs_rss = (cl * cl + 2.0 * ct * ct).sqrt();
    let s_max = l[1] - 2.0 * t[0] - (cl + 2.0 * ct - cs_rss) / 2.0;
    let out = Land {
        z_mm: r2(l[0] + 2.0 * j.toe + rss(cl)),
        g_mm: r2(s_max - 2.0 * j.heel - rss(cs_rss)),
        x_mm: r2(w[0] + 2.0 * j.side + rss(cw)),
    };
    if out.g_mm <= 0.0 || out.z_mm <= out.g_mm || out.x_mm <= 0.0 {
        return Err(bad(format!(
            "bu ölçülerle geçerli ped çıkmıyor (Z={}, G={}, X={} mm); L, T ve W değerlerini datasheet ile karşılaştırın",
            out.z_mm, out.g_mm, out.x_mm
        )));
    }
    Ok(out)
}

struct Built {
    fp: Footprint,
    body: [f64; 2],
    info: Value,
    notes: Vec<String>,
}

fn smd(number: String, at: [f64; 2], size_mm: [f64; 2]) -> FootprintPad {
    FootprintPad {
        number,
        kind: PadKind::Smd,
        shape: PadShape::Rect,
        position_mm: at,
        rotation_deg: 0.0,
        size_mm,
        drill_mm: None,
        roundrect_ratio: None,
        layers: ["F.Cu", "F.Paste", "F.Mask"].map(String::from).to_vec(),
    }
}

/// Smallest edge distance between two pads (negative = overlap) with their numbers.
fn min_gap(pads: &[FootprintPad]) -> Option<(f64, &str, &str)> {
    let mut best: Option<(f64, &str, &str)> = None;
    for (i, a) in pads.iter().enumerate() {
        for b in &pads[i + 1..] {
            let d = [0, 1].map(|k| {
                (a.position_mm[k] - b.position_mm[k]).abs() - (a.size_mm[k] + b.size_mm[k]) / 2.0
            });
            let gap = if d[0] > 0.0 && d[1] > 0.0 {
                d[0].hypot(d[1])
            } else {
                d[0].max(d[1])
            };
            if best.is_none_or(|(g, _, _)| gap < g) {
                best = Some((gap, &a.number, &b.number));
            }
        }
    }
    best
}

fn build_package(p: &PackageSpec, name: &str) -> Result<Built> {
    let mut notes = Vec::new();
    let chip = p.kind == PackageKind::Chip;
    let hole = p.kind == PackageKind::ThroughHole;
    let two_columns = match (hole, p.columns) {
        (true, Some(1)) => false,
        (true, Some(2)) | (false, None) => true,
        (true, _) => return Err(bad("'columns' 1 ya da 2 olmalı")),
        (false, Some(_)) => return Err(bad("'columns' yalnız delikli kılıfta kullanılır")),
    };
    let n = if chip { 1 } else { p.per_side };
    let m = if chip || hole { 0 } else { p.per_end };
    if n == 0 || n > MAX_PADS || m > MAX_PADS {
        return Err(bad(format!(
            "yan başına bacak sayısı 1 ile {MAX_PADS} arasında olmalı"
        )));
    }
    let total = if two_columns { 2 * n + 2 * m } else { n };
    if total > MAX_PADS {
        return Err(bad(format!("en çok {MAX_PADS} ped desteklenir")));
    }
    let skip: BTreeSet<usize> = p.skip.iter().copied().collect();
    if skip.iter().any(|s| *s == 0 || *s > total) || skip.len() >= total {
        return Err(bad(format!(
            "boş konumlar 1 ile {total} arasında olmalı ve en az bir bacak kalmalı"
        )));
    }
    let pitch = if n > 1 || m > 1 {
        size("pitch_mm", p.pitch_mm)?
    } else {
        0.0
    };
    // counter-clockwise from the top left; footprint y points down
    let along = |i: usize, count: usize| (i as f64 - (count as f64 - 1.0) / 2.0) * pitch;
    let mut pads: Vec<FootprintPad> = Vec::new();
    let mut place = |pos: usize, make: &dyn Fn(String) -> FootprintPad| {
        if !skip.contains(&(pos + 1)) {
            let number = (pads.len() + 1).to_string();
            pads.push(make(number));
        }
    };
    let body;
    let excess;
    let mut info;
    if hole {
        let drill = size("drill_mm", p.drill_mm)?;
        let dia = size("pad_diameter_mm", p.pad_diameter_mm)?;
        if dia <= drill {
            return Err(bad("'pad_diameter_mm' delikten ('drill_mm') büyük olmalı"));
        }
        let half = if two_columns {
            size("column_spacing_mm", p.column_spacing_mm)? / 2.0
        } else {
            0.0
        };
        let pad = |number: String, at: [f64; 2]| FootprintPad {
            kind: PadKind::ThruHole,
            shape: if number == "1" {
                PadShape::Rect
            } else {
                PadShape::Circle
            },
            drill_mm: Some(drill),
            layers: ["*.Cu", "*.Mask"].map(String::from).to_vec(),
            ..smd(number, at, [dia, dia])
        };
        for i in 0..n {
            place(i, &|k| pad(k, [-half, along(i, n)]));
        }
        for i in 0..total - n {
            place(n + i, &|k| pad(k, [half, -along(i, n)]));
        }
        excess = goals(p.kind, p.density, pitch).courtyard;
        body = [
            size("body_x_mm", p.body_x_mm)?,
            size("body_y_mm", p.body_y_mm)?,
        ];
        info =
            json!({"method": "delik ve ped çapı kullanıcı girdisi", "courtyard_excess_mm": excess});
    } else {
        let l = dim("span", p.span, &mut notes)?;
        let t = dim("lead_length", p.lead_length, &mut notes)?;
        let w = dim("lead_width", p.lead_width, &mut notes)?;
        let f = p.fabrication_tol_mm.unwrap_or(0.1);
        let pl = p.placement_tol_mm.unwrap_or(0.05);
        if ![f, pl].iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(bad(
                "üretim ve yerleştirme toleransı 0 ile 1 mm arasında olmalı",
            ));
        }
        let scale = if chip { (l[0] + l[1]) / 2.0 } else { pitch };
        let j = goals(p.kind, p.density, scale);
        let side = land(l, t, w, j, f, pl)?;
        let pad = |number: String, sign: f64, at: f64, d: Land, end: bool| {
            let c = sign * (d.z_mm + d.g_mm) / 4.0;
            let len = (d.z_mm - d.g_mm) / 2.0;
            if end {
                smd(number, [at, c], [d.x_mm, len])
            } else {
                smd(number, [c, at], [len, d.x_mm])
            }
        };
        let end = if m == 0 {
            None
        } else if p.span_end.min.is_none() && p.span_end.max.is_none() {
            Some(side)
        } else {
            let le = dim("span_end", p.span_end, &mut notes)?;
            Some(land(le, t, w, j, f, pl)?)
        };
        for i in 0..n {
            place(i, &|k| pad(k, -1.0, along(i, n), side, false));
        }
        for i in 0..m {
            let d = end.unwrap_or(side);
            place(n + i, &|k| pad(k, 1.0, along(i, m), d, true));
        }
        for i in 0..n {
            place(n + m + i, &|k| pad(k, 1.0, -along(i, n), side, false));
        }
        for i in 0..m {
            let d = end.unwrap_or(side);
            place(2 * n + m + i, &|k| pad(k, -1.0, -along(i, m), d, true));
        }
        excess = j.courtyard;
        body = if chip {
            [l[1], w[1]]
        } else {
            [
                size("body_x_mm", p.body_x_mm)?,
                size("body_y_mm", p.body_y_mm)?,
            ]
        };
        info = json!({
            "method": "IPC-7351 yaklaşık (RSS tolerans)", "goals_mm": j,
            "fabrication_tol_mm": f, "placement_tol_mm": pl,
            "sides": side, "ends": end,
        });
    }
    if let Some(th) = &p.thermal {
        if p.kind == PackageKind::Chip || hole {
            return Err(bad(
                "ısıl ped yalnız bacaklı/bacaksız SMD kılıfta kullanılır",
            ));
        }
        let number = clean("thermal.number", &Some(th.number.clone()), 16)?
            .unwrap_or_else(|| "EP".to_string());
        if pads.iter().any(|q| q.number == number) {
            return Err(bad(format!(
                "ısıl ped numarası zaten kullanılıyor: {number}"
            )));
        }
        let wh = [
            size("thermal.x_mm", Some(th.x_mm))?,
            size("thermal.y_mm", Some(th.y_mm))?,
        ];
        pads.push(smd(number, [0.0, 0.0], wh));
    }
    if let Some((gap, a, b)) = min_gap(&pads) {
        info["min_gap_mm"] = json!(r2(gap));
        if gap <= 1e-9 {
            return Err(bad(format!(
                "{a} ve {b} numaralı pedler çakışıyor; adım, genişlik ve ısıl ped ölçülerini denetleyin"
            )));
        }
        if gap < NARROW_GAP_MM {
            notes.push(format!(
                "{a} ve {b} pedleri arasında yalnız {:.2} mm var: lehim maskesini ve üretici sınırını denetleyin",
                gap
            ));
        }
    }
    let half = [0, 1].map(|k| {
        let reach = pads
            .iter()
            .map(|q| q.position_mm[k].abs() + q.size_mm[k] / 2.0)
            .fold(body[k] / 2.0, f64::max);
        // outward to the next 0.01 mm
        ((reach + excess) * 100.0 - 1e-6).ceil() / 100.0
    });
    let fp = Footprint {
        name: name.to_string(),
        description: format!(
            "Hand-entered from a datasheet, approximate land pattern, VERIFY BY HAND ({VERIFY})"
        ),
        tags: vec!["detforge".into(), "manual".into()],
        layer: "F.Cu".into(),
        pads,
        courtyard: Some(FootprintBounds {
            min_x_mm: -half[0],
            min_y_mm: -half[1],
            max_x_mm: half[0],
            max_y_mm: half[1],
        }),
    };
    if let Some(e) = fp.issues().first() {
        return Err(bad(format!("kılıf geçersiz: {}", e.message)));
    }
    Ok(Built {
        fp,
        body,
        info,
        notes,
    })
}

/// kicad_mod text with body outline (F.Fab) and a pin 1 dot (F.SilkS) next to pad 1.
fn footprint_text(b: &Built) -> String {
    let mut t = write_kicad_mod(&b.fp);
    let end = t.rfind(')').unwrap_or(t.len());
    t.truncate(end);
    let [x, y] = b.body.map(|v| v / 2.0);
    t.push_str(&format!(
        "  (fp_rect (start {:.4} {:.4}) (end {x:.4} {y:.4}) (layer \"F.Fab\") (width 0.1))\n",
        -x, -y
    ));
    if let Some(p) = b.fp.pads.iter().find(|p| p.number == "1") {
        let cx = p.position_mm[0] - p.size_mm[0] / 2.0 - 0.25;
        let cy = p.position_mm[1];
        t.push_str(&format!(
            "  (fp_circle (center {cx:.4} {cy:.4}) (end {:.4} {cy:.4}) (layer \"F.SilkS\") (width 0.12))\n",
            cx + 0.1
        ));
    }
    t.push_str(")\n");
    t
}

fn check_pins(pins: &[PinSpec]) -> Result<Vec<PinSpec>> {
    if pins.is_empty() || pins.len() > MAX_PINS {
        return Err(bad(format!(
            "pin tablosu 1 ile {MAX_PINS} satır arasında olmalı"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (i, p) in pins.iter().enumerate() {
        let row = i + 1;
        let number = clean("pin numarası", &Some(p.number.clone()), 16)?
            .filter(|n| !n.contains(char::is_whitespace))
            .ok_or_else(|| bad(format!("{row}. satırda pin numarası boş ya da boşluklu")))?;
        if !seen.insert(number.clone()) {
            return Err(bad(format!("pin numarası yineleniyor: {number}")));
        }
        let kind = match p.kind.trim() {
            "" => "unspecified",
            k => PIN_TYPES
                .iter()
                .find(|t| **t == k)
                .ok_or_else(|| bad(format!("{row}. satırda bilinmeyen pin türü: {k}")))?,
        };
        out.push(PinSpec {
            number,
            name: clean("pin adı", &Some(p.name.clone()), 64)?.unwrap_or_default(),
            kind: kind.to_string(),
        });
    }
    Ok(out)
}

fn list(items: Vec<Node>) -> Node {
    Node::List(items)
}

fn nums(tag: &str, v: &[f64]) -> Node {
    let mut l = vec![Node::a(tag)];
    l.extend(v.iter().map(|x| Node::a(&format!("{x}"))));
    list(l)
}

/// One-unit box symbol: first half of the table down the left side, the rest up the right side.
fn symbol_text(name: &str, props: &[(&str, &str)], pins: &[PinSpec]) -> String {
    const GRID: f64 = 2.54;
    let left = pins.len().div_ceil(2);
    let widest = |s: &[PinSpec]| s.iter().map(|p| p.name.chars().count()).max().unwrap_or(0);
    let text_mm = (widest(&pins[..left]) + widest(&pins[left..])) as f64 * 1.27 + GRID;
    let half_w = (text_mm / 2.0 / GRID).ceil().max(2.0) * GRID;
    let top = (left / 2) as f64 * GRID;
    let bottom = top - (left as f64 - 1.0) * GRID;
    let mut unit = vec![Node::a("symbol"), Node::q(&format!("{name}_1_1"))];
    unit.push(list(vec![
        Node::a("rectangle"),
        nums("start", &[-half_w, top + GRID]),
        nums("end", &[half_w, bottom - GRID]),
        list(vec![
            Node::a("stroke"),
            nums("width", &[0.254]),
            list(vec![Node::a("type"), Node::a("default")]),
        ]),
        list(vec![
            Node::a("fill"),
            list(vec![Node::a("type"), Node::a("background")]),
        ]),
    ]));
    for (i, p) in pins.iter().enumerate() {
        let at = if i < left {
            [-half_w - GRID, top - i as f64 * GRID, 0.0]
        } else {
            [half_w + GRID, bottom + (i - left) as f64 * GRID, 180.0]
        };
        let shown = if p.name.is_empty() { "~" } else { &p.name };
        unit.push(list(vec![
            Node::a("pin"),
            Node::a(&p.kind),
            Node::a("line"),
            nums("at", &at),
            nums("length", &[GRID]),
            list(vec![Node::a("name"), Node::q(shown)]),
            list(vec![Node::a("number"), Node::q(&p.number)]),
        ]));
    }
    let mut sym = vec![Node::a("symbol"), Node::q(name)];
    for (i, (k, v)) in props.iter().enumerate() {
        let y = top + GRID * 1.5 + 1.27 * (1 - i.min(1)) as f64 * 2.0;
        let mut prop = vec![
            Node::a("property"),
            Node::q(k),
            Node::q(v),
            nums("at", &[0.0, y, 0.0]),
        ];
        if i > 1 {
            prop.push(list(vec![
                Node::a("effects"),
                list(vec![Node::a("font"), nums("size", &[1.27, 1.27])]),
                Node::a("hide"),
            ]));
        }
        sym.push(list(prop));
    }
    sym.push(list(unit));
    sexpr::write(&list(vec![
        Node::a("kicad_symbol_lib"),
        list(vec![Node::a("version"), Node::a("20231120")]),
        list(vec![Node::a("generator"), Node::q("detforge_parts")]),
        list(sym),
    ]))
}

/// Builds the part from a JSON spec. Nothing is written and no network is used.
pub fn build(spec: &Value) -> Result<FetchedPart> {
    let s: ManualSpec =
        serde_json::from_value(spec.clone()).map_err(|e| bad(format!("elle parça tanımı: {e}")))?;
    let name = clean("name", &Some(s.name.clone()), 80)?.ok_or_else(|| bad("parça adı gerekli"))?;
    let refdes = clean("refdes", &s.refdes, 4)?.unwrap_or_else(|| "U".into());
    if !refdes.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(bad("'refdes' yalnız harf olmalı"));
    }
    let datasheet = clean("datasheet_url", &s.datasheet_url, 1000)?;
    if let Some(u) = &datasheet {
        let web = u.starts_with("https://") || u.starts_with("http://");
        if !web || u.contains(char::is_whitespace) {
            return Err(bad("datasheet bağlantısı http(s):// ile başlamalı"));
        }
    }
    let pins = check_pins(&s.pins)?;
    let safe = |t: &str| -> String {
        t.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_.+".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let package_name =
        clean("package_name", &s.package_name, 80)?.unwrap_or_else(|| format!("{name}-kilif"));
    let built = build_package(&s.package, &safe(&package_name))?;
    let symbol_name = safe(&name);
    let description = clean("description", &s.description, 500)?;
    let props = [
        ("Reference", refdes.as_str()),
        ("Value", name.as_str()),
        ("Footprint", built.fp.name.as_str()),
        ("Datasheet", datasheet.as_deref().unwrap_or("~")),
        ("Description", description.as_deref().unwrap_or("")),
    ];
    let mut notes = vec![
        format!("ped ölçüleri yaklaşıktır: {VERIFY} (datasheet'teki önerilen ped çizimiyle karşılaştırın)"),
        "pin tablosu kullanıcı girdisidir; datasheet ile yeniden karşılaştırın".to_string(),
    ];
    notes.extend(built.notes.iter().cloned());
    let sources = datasheet
        .iter()
        .map(|u| SourceFile {
            role: "datasheet".into(),
            url: u.clone(),
            source_sha256: "indirilmedi".into(),
        })
        .collect();
    let meta = json!({
        "manual": true,
        "verification": VERIFY,
        "mpn": clean("mpn", &s.mpn, 80)?,
        "manufacturer": clean("manufacturer", &s.manufacturer, 80)?,
        "category": clean("category", &s.category, 80)?,
        "package": package_name,
        "datasheet_ref": clean("datasheet_ref", &s.datasheet_ref, 200)?,
        "package_input": s.package,
        "land_pattern": built.info,
        "warnings": built.notes,
    });
    Ok(FetchedPart {
        provider: PROVIDER.into(),
        id: name.clone(),
        name: name.clone(),
        description: description.clone(),
        symbol_text: Some(symbol_text(&symbol_name, &props, &pins)),
        symbol_name: Some(symbol_name),
        footprint_text: Some(footprint_text(&built)),
        footprint_name: Some(built.fp.name.clone()),
        sources,
        license: LICENSE.into(),
        notes,
        datasheet_url: datasheet,
        model3d: None,
        meta: Some(meta),
    })
}

/// Id of the part in the local library.
pub fn local_id(p: &FetchedPart) -> String {
    format!("{PROVIDER}/{}", sanitize_id(&p.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{analyze, preview_json};

    fn pins(n: usize) -> Value {
        (1..=n)
            .map(|i| json!({"number": i.to_string(), "name": format!("P{i}"), "type": "passive"}))
            .collect()
    }

    /// Synthetic eight-lead gull-wing part.
    fn spec() -> Value {
        json!({"name": "SYN 8/A", "mpn": "SYN-8", "datasheet_url": "https://example.org/s.pdf",
            "pins": pins(8),
            "package": {"kind": "gull_wing", "per_side": 4, "pitch_mm": 1.27,
                "span": {"min": 5.8, "max": 6.2}, "lead_length": {"min": 0.4, "max": 1.27},
                "lead_width": {"min": 0.31, "max": 0.51}, "body_x_mm": 4.0, "body_y_mm": 5.0}})
    }

    fn with(edit: impl Fn(&mut Value)) -> Result<FetchedPart> {
        let mut s = spec();
        edit(&mut s);
        build(&s)
    }

    fn pads(p: &FetchedPart) -> Vec<(String, f64, f64, f64, f64)> {
        analyze(p)
            .unwrap()
            .footprint
            .unwrap()
            .fp
            .pads
            .iter()
            .map(|p| {
                (
                    p.number.clone(),
                    p.position_mm[0],
                    p.position_mm[1],
                    p.size_mm[0],
                    p.size_mm[1],
                )
            })
            .collect()
    }

    #[test]
    fn land_equations_match_a_hand_calculation() {
        // CL=0.4 CT=0.87 CW=0.2, F=0.1 P=0.05, JT=JH=0.35 JS=0.03:
        // Z = 5.8+0.7+sqrt(0.1725) = 6.9153
        // CS = sqrt(0.16+1.5138) = 1.29375; Smax = 5.4-(2.14-1.29375)/2 = 4.97688
        // G = 4.97688-0.7-sqrt(1.6738+0.0125) = 2.97830; X = 0.31+0.06+sqrt(0.0525) = 0.59913
        let j = goals(PackageKind::GullWing, Density::B, 1.27);
        let l = land([5.8, 6.2], [0.4, 1.27], [0.31, 0.51], j, 0.1, 0.05).unwrap();
        assert_eq!((l.z_mm, l.g_mm, l.x_mm), (6.92, 2.98, 0.6));
        // zero tolerances and zero goals: the pad is exactly the lead
        let zero = goals(PackageKind::ThroughHole, Density::B, 1.0);
        let l = land([6.0; 2], [1.0; 2], [0.5; 2], zero, 0.0, 0.0).unwrap();
        assert_eq!((l.z_mm, l.g_mm, l.x_mm), (6.0, 4.0, 0.5));
    }

    #[test]
    fn density_a_is_larger_than_c() {
        let z = |d: &str| {
            let p = with(|s| s["package"]["density"] = json!(d)).unwrap();
            let c = analyze(&p)
                .unwrap()
                .footprint
                .unwrap()
                .fp
                .courtyard
                .unwrap();
            (pads(&p)[0].3, c.max_x_mm)
        };
        assert!(z("A").0 > z("B").0 && z("B").0 > z("C").0);
        assert!(z("A").1 > z("B").1 && z("B").1 > z("C").1);
    }

    #[test]
    fn dual_row_part_is_consistent_labelled_and_counter_clockwise() {
        let p = build(&spec()).unwrap();
        let a = analyze(&p).unwrap();
        assert!(a.consistency.ok, "{:?}", a.consistency.issues);
        assert_eq!((a.consistency.pin_count, a.consistency.pad_count), (8, 8));
        let q = pads(&p);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
        assert!(near(q[0].1, -2.475) && near(q[0].2, -1.905), "{q:?}");
        assert!(near(q[3].1, -2.475) && near(q[3].2, 1.905));
        assert!(near(q[4].1, 2.475) && near(q[4].2, 1.905));
        assert!(near(q[7].1, 2.475) && near(q[7].2, -1.905));
        let v = preview_json(&p, &a);
        assert_eq!(v["meta"]["verification"], VERIFY);
        assert!(v["notes"][0].as_str().unwrap().contains(VERIFY));
        assert!(p.footprint_text.as_ref().unwrap().contains(VERIFY));
        assert_eq!(v["symbol"]["graphics"]["pins"].as_array().unwrap().len(), 8);
        assert_eq!(v["footprint"]["courtyard_in_source"], true);
        assert_eq!(v["footprint"]["graphics"]["skipped"], 0);
        assert_eq!(v["model3d"], Value::Null);
        assert_eq!(local_id(&p), "elle/SYN~208~2fA");
    }

    #[test]
    fn four_sided_no_lead_with_thermal_pad() {
        let p = with(|s| {
            s["pins"] = pins(16);
            s["package"] = json!({"kind": "no_lead", "per_side": 4, "per_end": 4, "pitch_mm": 0.5,
                "span": {"min": 2.9, "max": 3.1}, "lead_length": {"min": 0.3, "max": 0.5},
                "lead_width": {"min": 0.18, "max": 0.3}, "body_x_mm": 3.1, "body_y_mm": 3.1,
                "thermal": {"x_mm": 1.5, "y_mm": 1.5}})
        })
        .unwrap();
        let a = analyze(&p).unwrap();
        assert!(a.consistency.ok, "{:?}", a.consistency.issues);
        assert_eq!(a.consistency.thermal_pads, ["EP"]);
        let q = pads(&p);
        assert_eq!(q.len(), 17);
        assert!(q[0].1 < 0.0 && q[0].2 < 0.0, "1: sol üst");
        assert!(q[4].2 > 0.0 && q[4].1 < 0.0, "5: alt sol");
        assert!(q[8].1 > 0.0 && q[8].2 > 0.0, "9: sağ alt");
        assert!(q[12].2 < 0.0 && q[12].1 > 0.0, "13: üst sağ");
        assert!(q[4].4 > q[4].3, "alt sıra pedi dikey");
    }

    #[test]
    fn skipped_positions_are_renumbered() {
        // three positions per side, right middle empty: five leads
        let p = with(|s| {
            s["pins"] = pins(5);
            s["package"]["per_side"] = json!(3);
            s["package"]["skip"] = json!([5]);
        })
        .unwrap();
        assert!(analyze(&p).unwrap().consistency.ok);
        let q = pads(&p);
        assert_eq!(q.len(), 5);
        assert!(q[3].1 > 0.0 && q[3].2 > 0.0 && q[4].1 > 0.0 && q[4].2 < 0.0);
    }

    #[test]
    fn chip_and_through_hole() {
        let p = with(|s| {
            s["pins"] = pins(2);
            s["package"] = json!({"kind": "chip", "span": {"min": 1.9, "max": 2.1},
                "lead_length": {"min": 0.25, "max": 0.75}, "lead_width": {"min": 1.15, "max": 1.35}})
        })
        .unwrap();
        assert!(analyze(&p).unwrap().consistency.ok);
        assert_eq!(pads(&p).len(), 2);
        let dip = |columns: usize, n: usize| {
            with(|s| {
                s["pins"] = pins(n);
                s["package"] = json!({"kind": "through_hole", "columns": columns, "per_side": 4,
                    "pitch_mm": 2.54, "column_spacing_mm": 7.62, "drill_mm": 0.8,
                    "pad_diameter_mm": 1.6, "body_x_mm": 6.6, "body_y_mm": 10.0})
            })
            .unwrap()
        };
        for (columns, n) in [(1, 4), (2, 8)] {
            let p = dip(columns, n);
            let a = analyze(&p).unwrap();
            assert!(a.consistency.ok, "{:?}", a.consistency.issues);
            assert_eq!(a.consistency.pad_count, n);
            let pad = &a.footprint.unwrap().fp.pads[0];
            assert_eq!(pad.drill_mm, Some(0.8));
        }
    }

    #[test]
    fn missing_dimensions_are_errors_and_single_values_are_noted() {
        for k in ["span", "lead_length", "lead_width", "pitch_mm", "body_x_mm"] {
            let e = with(|s| {
                s["package"].as_object_mut().unwrap().remove(k);
            })
            .unwrap_err();
            assert!(e.status() == 400 && e.message().contains(k), "{k}: {e}");
        }
        let p = with(|s| s["package"]["span"] = json!({"max": 6.0})).unwrap();
        assert!(p.notes.iter().any(|n| n.contains("tolerans 0")));
        assert!(p.meta.unwrap()["warnings"].to_string().contains("span"));
    }

    #[test]
    fn mismatched_pin_count_is_reported_not_repaired() {
        let p = with(|s| s["pins"] = pins(7)).unwrap();
        let c = analyze(&p).unwrap().consistency;
        assert!(!c.ok);
        assert_eq!(c.extra_pads, ["8"]);
    }

    #[test]
    fn hostile_or_impossible_specs_are_rejected() {
        type Edit = fn(&mut Value);
        let cases: &[Edit] = &[
            |s| *s = json!(null),
            |s| *s = json!([]),
            |s| s["unknown"] = json!(1),
            |s| s["name"] = json!("  "),
            |s| s["name"] = json!("a\nb"),
            |s| s["refdes"] = json!("U1"),
            |s| s["datasheet_url"] = json!("javascript:alert(1)"),
            |s| s["pins"] = json!([]),
            |s| s["pins"][1]["number"] = json!("1"),
            |s| s["pins"][1]["number"] = json!(""),
            |s| s["pins"][1]["type"] = json!("magic"),
            |s| s["package"]["per_side"] = json!(0),
            |s| s["package"]["per_side"] = json!(1_000_000_000_u64),
            |s| s["package"]["per_side"] = json!(-1),
            |s| s["package"]["pitch_mm"] = json!(-1.0),
            |s| s["package"]["pitch_mm"] = json!(1e9),
            |s| s["package"]["pitch_mm"] = json!(0.3),
            |s| s["package"]["span"] = json!({"min": 7.0, "max": 6.0}),
            |s| s["package"]["lead_length"] = json!({"min": 3.0, "max": 3.0}),
            |s| s["package"]["skip"] = json!([9]),
            |s| s["package"]["skip"] = json!([1, 2, 3, 4, 5, 6, 7, 8]),
            |s| s["package"]["thermal"] = json!({"x_mm": 5.0, "y_mm": 3.0}),
            |s| s["package"]["fabrication_tol_mm"] = json!(-0.1),
            |s| s["package"]["columns"] = json!(1),
            |s| s["package"]["kind"] = json!("through_hole"),
        ];
        for (i, edit) in cases.iter().enumerate() {
            let e = with(edit)
                .err()
                .unwrap_or_else(|| panic!("örnek {i} kabul edildi"));
            assert_eq!(e.status(), 400, "örnek {i}: {e}");
        }
    }

    #[test]
    fn text_with_quotes_and_parentheses_stays_data() {
        let p = with(|s| {
            s["pins"][0]["name"] = json!("A\") (pin");
            s["description"] = json!("say \"hi\" (x)");
        })
        .unwrap();
        let a = analyze(&p).unwrap();
        assert!(a.consistency.ok);
        assert_eq!(a.symbol.unwrap().pins[0].name, "A\") (pin");
    }
}
