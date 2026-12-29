//! `ComponentProvider` trait, shared part types, analysis and preview building.

use crate::check::{check, parse_footprint, Consistency, ParsedFootprint};
use crate::doc_body::doc_body;
use crate::error::{PartsError, Result};
use crate::graphics::{footprint_graphics, symbol_graphics};
use crate::symbol::{ResolvedSymbol, SymbolLib};
use df_pcb::footprint::PadShape;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;

/// Text shown for data the source does not carry. Nothing is invented.
pub const NOT_IN_SOURCE: &str = "kaynakta yok";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Any,
    Footprint,
    Symbol,
}

impl Kind {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "" | "any" | "hepsi" => Ok(Self::Any),
            "footprint" | "kilif" => Ok(Self::Footprint),
            "symbol" | "sembol" => Ok(Self::Symbol),
            o => Err(PartsError::BadRequest(format!("bilinmeyen kind: {o}"))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SearchQuery {
    pub text: String,
    pub kind: Kind,
    pub limit: usize,
    /// Wall-clock budget for network index building; progress is persisted between calls.
    pub budget: Duration,
    pub refresh: bool,
    pub symbol_lib: Option<String>,
}

impl SearchQuery {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            kind: Kind::Any,
            limit: 25,
            budget: Duration::from_secs(25),
            refresh: false,
            symbol_lib: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchHit {
    pub provider: String,
    /// Usable as `id` for preview / install of the same provider.
    pub id: String,
    /// `footprint` | `symbol` | `part`
    pub kind: &'static str,
    pub name: String,
    pub library: Option<String>,
    /// Category as the source names it (KiCad: library name); `None` = not in source.
    pub category: Option<String>,
    pub description: Option<String>,
    /// Default footprint of a symbol hit, as written in the source.
    pub footprint: Option<String>,
    /// Provider-specific fields (JLCSearch: lcsc, mpn, manufacturer, package, stock, price).
    /// Absent fields are `null`; nothing is invented.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct IndexProgress {
    pub libraries_total: usize,
    pub libraries_indexed: usize,
    pub complete: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SearchOutcome {
    pub hits: Vec<SearchHit>,
    pub notes: Vec<String>,
    pub index: Option<IndexProgress>,
}

#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct SourceFile {
    /// `symbol` | `footprint`
    pub role: String,
    pub url: String,
    pub source_sha256: String,
}

/// 3D body reference of a part; `bytes` is filled only when the provider was asked to download it.
#[derive(Debug, Clone, PartialEq)]
pub struct Model3d {
    pub url: String,
    /// File extension used in the local library (`obj`).
    pub format: String,
    pub bytes: Option<Vec<u8>>,
    /// Placement data exactly as the source gives it (origin/z/rotation); empty when absent.
    pub placement: Value,
}

#[derive(Debug, Clone, Default)]
pub struct FetchedPart {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub symbol_text: Option<String>,
    pub symbol_name: Option<String>,
    pub footprint_text: Option<String>,
    pub footprint_name: Option<String>,
    pub sources: Vec<SourceFile>,
    pub license: String,
    pub notes: Vec<String>,
    /// Datasheet link as written in the source (never fetched).
    pub datasheet_url: Option<String>,
    pub model3d: Option<Model3d>,
    /// Provider metadata (mpn, manufacturer, package, product page ...), `null` fields = not in source.
    pub meta: Option<Value>,
}

pub trait ComponentProvider {
    fn id(&self) -> &'static str;
    fn search(&self, q: &SearchQuery) -> Result<SearchOutcome>;
    fn fetch(&self, part_id: &str) -> Result<FetchedPart>;
}

pub struct Analysis {
    pub symbol: Option<ResolvedSymbol>,
    pub footprint: Option<ParsedFootprint>,
    pub consistency: Consistency,
    pub missing_fields: Vec<&'static str>,
}

pub fn analyze(p: &FetchedPart) -> Result<Analysis> {
    let symbol = match (&p.symbol_text, &p.symbol_name) {
        (Some(t), Some(n)) => Some(SymbolLib::parse(t)?.resolve(n)?),
        _ => None,
    };
    let footprint = match &p.footprint_text {
        Some(t) => Some(parse_footprint(t)?),
        None => None,
    };
    let consistency = check(symbol.as_ref(), footprint.as_ref());
    let mut missing = Vec::new();
    if symbol.is_none() {
        missing.push("symbol");
    }
    if footprint.is_none() {
        missing.push("footprint");
    }
    if p.description.is_none() {
        missing.push("description");
    }
    let sym_has_ds = symbol.as_ref().is_some_and(|s| {
        s.properties
            .get("Datasheet")
            .is_some_and(|d| !d.trim().is_empty() && d != "~")
    });
    if !sym_has_ds && p.datasheet_url.is_none() {
        missing.push("datasheet");
    }
    if p.model3d.is_none() && p.provider == "easyeda" {
        missing.push("model3d");
    }
    Ok(Analysis {
        symbol,
        footprint,
        consistency,
        missing_fields: missing,
    })
}

fn esc_xml(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&apos;".to_string(),
            c if c.is_control() => String::new(),
            c => c.to_string(),
        })
        .collect()
}

/// Footprint outline as an SVG string generated here from numeric data (all text escaped).
pub fn footprint_svg(pf: &ParsedFootprint) -> String {
    let c = pf.fp.effective_courtyard();
    let mut min = [c.min_x_mm, c.min_y_mm];
    let mut max = [c.max_x_mm, c.max_y_mm];
    for p in &pf.fp.pads {
        min[0] = min[0].min(p.position_mm[0] - p.size_mm[0] / 2.0);
        min[1] = min[1].min(p.position_mm[1] - p.size_mm[1] / 2.0);
        max[0] = max[0].max(p.position_mm[0] + p.size_mm[0] / 2.0);
        max[1] = max[1].max(p.position_mm[1] + p.size_mm[1] / 2.0);
    }
    let m = 0.3;
    let (x0, y0) = (min[0] - m, min[1] - m);
    let (w, h) = (max[0] - min[0] + 2.0 * m, max[1] - min[1] + 2.0 * m);
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x0:.3} {y0:.3} {w:.3} {h:.3}\" width=\"320\" height=\"{:.0}\">",
        (320.0 * h / w.max(1e-6)).clamp(40.0, 640.0)
    );
    s.push_str(&format!(
        "<rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" fill=\"none\" stroke=\"#ff26e2\" stroke-width=\"0.05\"/>",
        c.min_x_mm, c.min_y_mm, c.width_mm(), c.height_mm()
    ));
    for p in &pf.fp.pads {
        let (cx, cy) = (p.position_mm[0], p.position_mm[1]);
        let (pw, ph) = (p.size_mm[0], p.size_mm[1]);
        let rot = format!(
            "transform=\"rotate({:.3} {cx:.4} {cy:.4})\"",
            -p.rotation_deg
        );
        match p.shape {
            PadShape::Circle | PadShape::Oval => s.push_str(&format!(
                "<ellipse cx=\"{cx:.4}\" cy=\"{cy:.4}\" rx=\"{:.4}\" ry=\"{:.4}\" fill=\"#c83434\" {rot}/>",
                pw / 2.0,
                ph / 2.0
            )),
            _ => s.push_str(&format!(
                "<rect x=\"{:.4}\" y=\"{:.4}\" width=\"{pw:.4}\" height=\"{ph:.4}\" rx=\"{:.4}\" fill=\"#c83434\" {rot}/>",
                cx - pw / 2.0,
                cy - ph / 2.0,
                p.roundrect_ratio.unwrap_or(0.0) * pw.min(ph)
            )),
        }
        let fs = (pw.min(ph) * 0.6).clamp(0.2, 0.8);
        if !p.number.is_empty() {
            s.push_str(&format!(
                "<text x=\"{cx:.4}\" y=\"{:.4}\" font-size=\"{fs:.3}\" text-anchor=\"middle\" fill=\"#fff\">{}</text>",
                cy + fs / 3.0,
                esc_xml(&p.number)
            ));
        }
    }
    s.push_str("</svg>");
    s
}

pub fn preview_json(p: &FetchedPart, a: &Analysis) -> Value {
    let symbol = a.symbol.as_ref().map(|s| {
        json!({
            "name": s.name,
            "extends_chain": s.extends_chain,
            "pins_from": s.pins_from,
            "pins": s.pins,
            "footprint_property": s.properties.get("Footprint"),
            "datasheet": s.properties.get("Datasheet"),
            "reference": s.properties.get("Reference"),
            "graphics": p.symbol_text.as_deref().and_then(|t| symbol_graphics(t, &s.name)),
        })
    });
    let footprint = a.footprint.as_ref().map(|pf| {
        let c = pf.fp.effective_courtyard();
        json!({
            "name": pf.fp.name,
            "description": if pf.fp.description.is_empty() { Value::Null } else { json!(pf.fp.description) },
            "pads": pf.fp.pads.iter().map(|p| json!({
                "number": p.number,
                "kind": p.kind.as_kicad_str(),
                "shape": p.shape.as_kicad_str(),
                "x_mm": p.position_mm[0],
                "y_mm": p.position_mm[1],
                "rot_deg": p.rotation_deg,
                "w_mm": p.size_mm[0],
                "h_mm": p.size_mm[1],
                "drill_mm": p.drill_mm,
            })).collect::<Vec<_>>(),
            "courtyard_mm": {"min_x": c.min_x_mm, "min_y": c.min_y_mm, "max_x": c.max_x_mm, "max_y": c.max_y_mm},
            "courtyard_in_source": pf.courtyard_graphics,
            "custom_pads_as_bbox": pf.custom_pads_as_bbox,
            "unit": "mm",
            "svg": footprint_svg(pf),
            "graphics": p.footprint_text.as_deref().and_then(footprint_graphics),
            "doc_body": p.footprint_text.as_deref().map(|t| doc_body(pf, t)),
        })
    });
    json!({
        "provider": p.provider,
        "id": p.id,
        "name": p.name,
        "description": p.description,
        "missing_fields": a.missing_fields,
        "missing_text": NOT_IN_SOURCE,
        "symbol": symbol,
        "footprint": footprint,
        "consistency": a.consistency,
        "sources": p.sources,
        "license": p.license,
        "notes": p.notes,
        "datasheet_url": p.datasheet_url,
        "model3d": p.model3d.as_ref().map(|m| json!({
            "url": m.url,
            "format": m.format,
            "downloaded_bytes": m.bytes.as_ref().map(|b| b.len()),
            "placement": m.placement,
        })),
        "meta": p.meta,
    })
}
