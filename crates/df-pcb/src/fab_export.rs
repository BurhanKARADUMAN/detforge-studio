//! Rich `detforge.pcb/v2` manufacturing & assembly export engine (PE.10 & UR.1):
//! - Full Gerber X2 layer set (`%TF.FileFunction*%`, `%TF.FilePolarity*%`, `%TA.AperFunction*%`,
//!   all copper layers, solder mask, solder paste, silkscreen, board outline & cutouts, real pad
//!   shapes including rotated pads via `G36*..G37*`, arc tracks, and filled copper zones)
//! - Metric Excellon NC drill export with separate plated (`PTH`) and non-plated (`NPTH`) files
//!   plus backward-compatible combined drill export
//! - Pick-and-place Component Placement List (`CPL.csv`)
//! - Grouped Bill of Materials (`BOM.csv`)
//! - Human-readable Markdown manufacturing summary (`SUMMARY.md`)
//! - Pre-export full DRC preflight audit with waiver reconciliation & explicit rationale enforcement,
//!   plus every document element the fabrication files cannot represent ([`audit_fab_export`])
//! - EasyEDA / LCSC redistribution guard (PLAN.md §3 & §6): EasyEDA-sourced part/footprint/3D
//!   assets are detected and excluded from shared/exported packages.

use crate::doc::{
    outline_segments_to_ccw_polygon, sample_arc_points, CutoutKind, DocFootprintGraphic, DocPad,
    DocPart, PcbDoc,
};
use crate::doc_drc::violation_fingerprint_drc;
use crate::drc::{DrcConfig, DrcReport, DrcSeverity};
use crate::fab_verify::{FabReadback, MAX_COPPER_AREA_DIFF_PCT};
use crate::footprint::{PadKind, PadShape};
use crate::gerber::{GerberPackage, PCB_GERBER_SCHEMA_VERSION};
use crate::ipc356::Ipc356Summary;
use crate::kicad_io::{
    effective_attrs, graphic_is_hidden, pad_attr_num, pad_drill_offset, pad_drill_oval,
    UnsupportedItem, UnsupportedTracker,
};
use crate::placement::BoardSide;
use df_core::{sha256_str, DfError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;
use std::fmt::Write as _;

/// One DRC violation waived inside the document with an explicit engineering rationale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaivedDrcEntry {
    pub code: String,
    pub severity: String,
    pub net: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    pub position_mm: [f64; 2],
    pub message: String,
    pub waiver_id: String,
    pub reason: String,
}

/// Pre-export readiness and safety report (full DRC + waiver audit + EasyEDA sharing guard).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FabPreflightReport {
    pub drc: DrcReport,
    /// True iff one or more unwaived DRC errors remain.
    pub has_drc_errors: bool,
    /// Unwaived (active) DRC error count.
    pub error_count: usize,
    /// Unwaived (active) DRC warning count.
    pub warning_count: usize,
    /// Raw DRC error count before applying document waivers.
    #[serde(default)]
    pub raw_error_count: usize,
    /// Number of DRC findings waived in `doc.drc_waivers` with an explicit rationale.
    #[serde(default)]
    pub waived_drc_count: usize,
    /// Detailed list of waived DRC findings and their engineering rationales.
    #[serde(default)]
    pub waived_drc_findings: Vec<WaivedDrcEntry>,
    pub drc_warning_tr: Option<String>,
    pub drc_warning_en: Option<String>,
    pub easyeda_excluded: Vec<String>,
    /// Document elements the Gerber/Excellon writers cannot represent (never silently dropped).
    #[serde(default)]
    pub fab_unsupported: Vec<UnsupportedItem>,
    /// Parts left out of `BOM.csv` by their KiCad attributes (`exclude_from_bom`, `dnp`).
    #[serde(default)]
    pub bom_excluded: Vec<String>,
    /// Parts left out of `CPL.csv` by their KiCad attributes (`exclude_from_pos_files`, `dnp`).
    #[serde(default)]
    pub cpl_excluded: Vec<String>,
}

// ---------------------------------------------------------------------------
// EasyEDA / LCSC sharing guard (PLAN.md §3 & §6)
// ---------------------------------------------------------------------------

fn value_mentions_easyeda(v: &Value) -> bool {
    match v {
        Value::String(s) => {
            let low = s.to_ascii_lowercase();
            low.contains("easyeda")
                || low.contains("user_parts/easyeda")
                || low.contains("user_parts\\easyeda")
        }
        Value::Array(arr) => arr.iter().any(value_mentions_easyeda),
        Value::Object(map) => map.values().any(value_mentions_easyeda),
        _ => false,
    }
}

fn str_mentions_easyeda(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    low.contains("easyeda")
        || low.contains("user_parts/easyeda")
        || low.contains("user_parts\\easyeda")
}

/// Returns the sorted list of component `refdes` values in `doc` that carry EasyEDA-sourced
/// metadata, footprints, or 3D models (prohibited from export/redistribution packages by
/// PLAN.md §3 & §6).
pub fn detect_easyeda_parts(doc: &PcbDoc) -> Vec<String> {
    let mut flagged = BTreeSet::new();
    for part in &doc.parts {
        let mut is_ee = str_mentions_easyeda(&part.footprint_ref)
            || part.model3d.as_deref().is_some_and(str_mentions_easyeda)
            || part.datasheet.as_deref().is_some_and(str_mentions_easyeda)
            || part.extra.values().any(value_mentions_easyeda);
        if !is_ee {
            if let Some(fp) = doc.footprints.get(&part.footprint_ref) {
                is_ee = str_mentions_easyeda(&fp.name)
                    || str_mentions_easyeda(&fp.description)
                    || fp.extra.values().any(value_mentions_easyeda);
            }
        }
        if is_ee {
            flagged.insert(part.refdes.clone());
        }
    }
    // Schematic symbols keep the origin of their part, also before the part is on the board
    for sym in &doc.schematic.symbols {
        let body = doc.footprints.get(&sym.footprint_ref);
        if str_mentions_easyeda(&sym.footprint_ref)
            || sym.extra.values().any(value_mentions_easyeda)
            || body.is_some_and(|fp| fp.extra.values().any(value_mentions_easyeda))
        {
            flagged.insert(sym.refdes.clone());
        }
    }
    flagged.into_iter().collect()
}

/// Returns a copy of `doc` with EasyEDA-sourced parts and footprints stripped so shared export
/// archives (KiCad / library bundles) never redistribute EasyEDA content, along with the list
/// of excluded `refdes` identifiers.
pub fn strip_easyeda_content_for_share(doc: &PcbDoc) -> (PcbDoc, Vec<String>) {
    let excluded = detect_easyeda_parts(doc);
    let excluded_set: BTreeSet<&str> = excluded.iter().map(String::as_str).collect();
    let mut clean = doc.clone();

    if !excluded_set.is_empty() {
        clean
            .parts
            .retain(|p| !excluded_set.contains(p.refdes.as_str()));
        clean
            .schematic
            .symbols
            .retain(|s| !excluded_set.contains(s.refdes.as_str()));
    }
    clean.footprints.retain(|k, fp| {
        let fp_is_ee = str_mentions_easyeda(k)
            || str_mentions_easyeda(&fp.name)
            || str_mentions_easyeda(&fp.description)
            || fp.extra.values().any(value_mentions_easyeda);
        !fp_is_ee
    });
    (clean, excluded)
}

/// Runs full DRC (reconciling document waivers with rationales) and EasyEDA sharing checks
/// before fabrication/KiCad export.
pub fn preflight_fab_export(
    doc: &PcbDoc,
    drc_cfg: &DrcConfig,
) -> Result<FabPreflightReport, Vec<DfError>> {
    let audit = doc.run_audit(drc_cfg)?;
    let raw_error_count = audit.drc.summary.error_count;
    let error_count = audit.summary.drc_errors;
    let warning_count = audit.summary.drc_warnings;
    let waived_drc_count = audit.summary.drc_waived;
    let has_drc_errors = error_count > 0;
    let easyeda_excluded = detect_easyeda_parts(doc);

    let mut waived_drc_findings = Vec::new();
    let mut sample_codes: Vec<&str> = Vec::new();
    for (v, meta) in audit.drc.violations.iter().zip(audit.drc_meta.iter()) {
        if meta.waived {
            waived_drc_findings.push(WaivedDrcEntry {
                code: v.code.clone(),
                severity: format!("{:?}", v.severity),
                net: v.net.clone(),
                layer: v.layer_name.clone(),
                position_mm: v.position_mm,
                message: v.message.clone(),
                waiver_id: meta.waiver_id.clone().unwrap_or_default(),
                reason: meta.waiver_reason.clone().unwrap_or_default(),
            });
        } else if v.severity == DrcSeverity::Error && sample_codes.len() < 3 {
            sample_codes.push(v.code.as_str());
        }
    }

    let (drc_warning_tr, drc_warning_en) = if has_drc_errors {
        let codes = if sample_codes.is_empty() {
            String::new()
        } else {
            format!(" ({})", sample_codes.join(", "))
        };
        (
            Some(format!(
                "Dışa aktarma öncesi tam DRC denetiminde {error_count} aktif hata ({warning_count} uyarı) bulundu{codes}. Paket üretilmedi: önce hataları düzeltin veya mühendislik gerekçesi yazarak istisna tanımlayın."
            )),
            Some(format!(
                "Pre-export full DRC found {error_count} active error(s) ({warning_count} warning(s)){codes}. Package blocked: fix violations first or provide an explicit engineering rationale to override."
            )),
        )
    } else {
        (None, None)
    };

    Ok(FabPreflightReport {
        drc: audit.drc,
        has_drc_errors,
        error_count,
        warning_count,
        raw_error_count,
        waived_drc_count,
        waived_drc_findings,
        drc_warning_tr,
        drc_warning_en,
        easyeda_excluded,
        fab_unsupported: audit_fab_export(doc),
        bom_excluded: parts_with_attr(doc, "exclude_from_bom"),
        cpl_excluded: parts_with_attr(doc, "exclude_from_pos_files"),
    })
}

/// `true` when `part` must be left out of an assembly file because of `attr` (or `dnp`).
fn part_excluded_by(doc: &PcbDoc, part: &DocPart, attr: &str) -> bool {
    effective_attrs(part, doc.footprints.get(&part.footprint_ref))
        .iter()
        .any(|a| a == attr || a == "dnp")
}

fn parts_with_attr(doc: &PcbDoc, attr: &str) -> Vec<String> {
    let mut out: Vec<String> = doc
        .parts
        .iter()
        .filter(|p| part_excluded_by(doc, p, attr))
        .map(|p| p.refdes.clone())
        .collect();
    out.sort();
    out
}

/// Layers written to a Gerber file; anything on them that no writer draws must be reported.
fn is_fab_layer(layer: &str) -> bool {
    layer.ends_with(".Cu")
        || layer.ends_with(".Mask")
        || layer.ends_with(".Paste")
        || layer.ends_with(".SilkS")
        || layer == "Edge.Cuts"
}

/// Lists every document element that the fabrication writers leave out or cannot represent.
pub fn audit_fab_export(doc: &PcbDoc) -> Vec<UnsupportedItem> {
    let mut out = UnsupportedTracker::new();
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            out.record_text("parts", "missing_footprint", part.refdes.as_str());
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        for g in &fp.graphics {
            let known = matches!(
                g.kind.as_str(),
                "line" | "rect" | "circle" | "polygon" | "polyline" | "text"
            );
            let layer = flip_layer(&g.layer, is_bottom);
            let drawn = layer.ends_with(".SilkS") && silk_graphic_ops(part, g).is_some();
            if drawn || graphic_is_hidden(g) || (known && !is_fab_layer(&layer)) {
                continue;
            }
            let text = g.extra.get("text").and_then(Value::as_str).unwrap_or("");
            out.record_text(
                &layer,
                &format!("graphic:{}", g.kind),
                format!("{} {text}", part.refdes).trim(),
            );
        }
    }
    for t in doc.texts.iter().filter(|t| is_fab_layer(&t.layer)) {
        out.record_text(&t.layer, "text", t.text.as_str());
    }
    for d in doc.dims.iter().filter(|d| is_fab_layer(&d.layer)) {
        out.record_text(&d.layer, "dimension", d.id.as_str());
    }
    for z in &doc.zones {
        let filled = z
            .fill
            .as_ref()
            .is_some_and(|f| f.iter().any(|p| p.len() >= 3));
        if !filled {
            out.record_text(&z.layer, "zone_unfilled", format!("{} ({})", z.id, z.net));
        }
    }
    // The drill file is one through-hole program; a partial-depth via would be drilled through.
    let cu = doc.board.stackup.copper_layer_names();
    for v in &doc.vias {
        let outer = |l: &String| Some(l) == cu.first() || Some(l) == cu.last();
        if !(outer(&v.from) && outer(&v.to)) {
            out.record_text(
                "drill",
                "blind_buried_via",
                format!("{} {}-{}", v.id, v.from, v.to),
            );
        }
    }
    out.into_vec()
}

// ---------------------------------------------------------------------------
// Gerber RS-274X + Excellon from PcbDoc
// ---------------------------------------------------------------------------

fn mm_to_gerber_46(mm: f64) -> i64 {
    (mm * 1_000_000.0).round() as i64
}

fn fmt_xy_46(p: [f64; 2]) -> String {
    format!("X{}Y{}", mm_to_gerber_46(p[0]), mm_to_gerber_46(p[1]))
}

fn quantize_um(mm: f64) -> i64 {
    (mm * 1000.0).round().max(1.0) as i64
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ApertureKey {
    Circle(i64, &'static str),
    Rect(i64, i64, &'static str),
    Obround(i64, i64, &'static str),
    /// Width, height, corner radius `[um]`, rotation `[0.001 deg]`, and Gerber X2 `AperFunction`.
    RoundRect(i64, i64, i64, i64, &'static str),
}

struct DocApertureTable {
    codes: BTreeMap<ApertureKey, usize>,
    next_code: usize,
}

impl DocApertureTable {
    fn new() -> Self {
        Self {
            codes: BTreeMap::new(),
            next_code: 10,
        }
    }

    fn get_or_insert(&mut self, key: ApertureKey) -> usize {
        if let Some(&code) = self.codes.get(&key) {
            return code;
        }
        let code = self.next_code;
        self.next_code += 1;
        self.codes.insert(key, code);
        code
    }

    fn circle(&mut self, dia_mm: f64, aper_fn: &'static str) -> usize {
        self.get_or_insert(ApertureKey::Circle(quantize_um(dia_mm), aper_fn))
    }

    fn rect(&mut self, w_mm: f64, h_mm: f64, aper_fn: &'static str) -> usize {
        self.get_or_insert(ApertureKey::Rect(
            quantize_um(w_mm),
            quantize_um(h_mm),
            aper_fn,
        ))
    }

    fn obround(&mut self, w_mm: f64, h_mm: f64, aper_fn: &'static str) -> usize {
        self.get_or_insert(ApertureKey::Obround(
            quantize_um(w_mm),
            quantize_um(h_mm),
            aper_fn,
        ))
    }

    fn round_rect(
        &mut self,
        w_mm: f64,
        h_mm: f64,
        r_mm: f64,
        rot_deg: f64,
        aper_fn: &'static str,
    ) -> usize {
        self.get_or_insert(ApertureKey::RoundRect(
            quantize_um(w_mm),
            quantize_um(h_mm),
            quantize_um(r_mm),
            (rot_deg * 1000.0).round() as i64,
            aper_fn,
        ))
    }

    fn write_definitions(&self, out: &mut String) {
        let mut ordered: Vec<(usize, &ApertureKey)> =
            self.codes.iter().map(|(k, &c)| (c, k)).collect();
        ordered.sort_by_key(|&(c, _)| c);
        for (code, key) in ordered {
            match *key {
                ApertureKey::Circle(d, aper_fn) => {
                    let _ = writeln!(out, "%TA.AperFunction,{aper_fn}*%");
                    let _ = writeln!(out, "%ADD{code}C,{:.4}*%", (d as f64) * 1e-3);
                    let _ = writeln!(out, "%TD*%");
                }
                ApertureKey::Rect(w, h, aper_fn) => {
                    let _ = writeln!(out, "%TA.AperFunction,{aper_fn}*%");
                    let _ = writeln!(
                        out,
                        "%ADD{code}R,{:.4}X{:.4}*%",
                        (w as f64) * 1e-3,
                        (h as f64) * 1e-3
                    );
                    let _ = writeln!(out, "%TD*%");
                }
                ApertureKey::Obround(w, h, aper_fn) => {
                    let _ = writeln!(out, "%TA.AperFunction,{aper_fn}*%");
                    let _ = writeln!(
                        out,
                        "%ADD{code}O,{:.4}X{:.4}*%",
                        (w as f64) * 1e-3,
                        (h as f64) * 1e-3
                    );
                    let _ = writeln!(out, "%TD*%");
                }
                ApertureKey::RoundRect(w, h, r, rot, aper_fn) => {
                    // Exact rounded rectangle: two crossed bars plus one disc per corner.
                    let (w, h, r) = (w as f64 * 1e-3, h as f64 * 1e-3, r as f64 * 1e-3);
                    let rot = rot as f64 * 1e-3;
                    let _ = write!(out, "%AMRR{code}*");
                    for (bw, bh) in [(w, h - 2.0 * r), (w - 2.0 * r, h)] {
                        if bw > 1e-6 && bh > 1e-6 {
                            let _ = write!(out, "\n21,1,{bw:.4},{bh:.4},0,0,{rot:.3}*");
                        }
                    }
                    let (cx, cy) = ((0.5 * w - r).max(0.0), (0.5 * h - r).max(0.0));
                    let (s, c) = rot.to_radians().sin_cos();
                    for (x, y) in [(cx, cy), (-cx, cy), (-cx, -cy), (cx, -cy)] {
                        let _ = write!(
                            out,
                            "\n1,1,{:.4},{:.6},{:.6}*",
                            2.0 * r,
                            x * c - y * s,
                            x * s + y * c
                        );
                    }
                    let _ = writeln!(out, "%");
                    let _ = writeln!(out, "%TA.AperFunction,{aper_fn}*%");
                    let _ = writeln!(out, "%ADD{code}RR{code}*%");
                    let _ = writeln!(out, "%TD*%");
                }
            }
        }
    }
}

/// Returns the standard Gerber X2 `(TF.FileFunction, TF.FilePolarity)` pair for a board layer.
pub fn gerber_x2_file_function(layer_name: &str, cu_layers: &[String]) -> (String, &'static str) {
    match layer_name {
        "F.Cu" => ("Copper,L1,Top".to_string(), "Positive"),
        "B.Cu" => (
            format!("Copper,L{},Bot", cu_layers.len().max(2)),
            "Positive",
        ),
        "F.Mask" => ("Soldermask,Top".to_string(), "Negative"),
        "B.Mask" => ("Soldermask,Bot".to_string(), "Negative"),
        "F.Paste" => ("Paste,Top".to_string(), "Positive"),
        "B.Paste" => ("Paste,Bot".to_string(), "Positive"),
        "F.SilkS" => ("Legend,Top".to_string(), "Positive"),
        "B.SilkS" => ("Legend,Bot".to_string(), "Positive"),
        "Edge.Cuts" => ("Profile,NP".to_string(), "Positive"),
        other => {
            if let Some(pos) = cu_layers.iter().position(|l| l == other) {
                (format!("Copper,L{},Inr", pos + 1), "Positive")
            } else {
                (format!("Other,{other}"), "Positive")
            }
        }
    }
}

/// Board name for a Gerber/Excellon comment: `*`, `%` or a line break in it would end the comment
/// and turn the rest of the name into commands.
fn comment_text(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '*' | '%') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// Largest chord error of an arc track in the copper Gerbers `[mm]`.
const ARC_CHORD_ERROR_MM: f64 = 0.002;

/// Segment count that keeps the chord error of `a -> mid -> b` below [`ARC_CHORD_ERROR_MM`].
fn arc_track_steps(a: [f64; 2], mid: [f64; 2], b: [f64; 2]) -> usize {
    let Ok(p) = sample_arc_points(a, mid, b, 16) else {
        return 12;
    };
    // Sagitta for 8 segments; it falls with the square of the segment count.
    let (cx, cy) = (0.5 * (p[0][0] + p[2][0]), 0.5 * (p[0][1] + p[2][1]));
    let sagitta_8 = (p[1][0] - cx).hypot(p[1][1] - cy);
    (8.0 * (sagitta_8 / ARC_CHORD_ERROR_MM).sqrt())
        .ceil()
        .clamp(12.0, 1024.0) as usize
}

fn gerber_header(
    board_name: &str,
    layer_title: &str,
    file_function: &str,
    file_polarity: &str,
) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "G04 DetForge Studio Gerber X2 ({} - {layer_title})*",
        comment_text(board_name)
    );
    let _ = writeln!(s, "%FSLAX46Y46*%");
    let _ = writeln!(s, "%MOMM*%");
    let _ = writeln!(
        s,
        "%TF.GenerationSoftware,DetForge,DetForge Studio,{}*%",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(s, "%TF.SameCoordinates,Original*%");
    let _ = writeln!(s, "%TF.Part,Single*%");
    let _ = writeln!(s, "%TF.FileFunction,{file_function}*%");
    let _ = writeln!(s, "%TF.FilePolarity,{file_polarity}*%");
    let _ = writeln!(s, "%LPD*%");
    s
}

fn flip_layer(layer: &str, is_bottom: bool) -> String {
    if !is_bottom {
        return layer.to_string();
    }
    if let Some(rest) = layer.strip_prefix("F.") {
        format!("B.{rest}")
    } else if let Some(rest) = layer.strip_prefix("B.") {
        format!("F.{rest}")
    } else {
        layer.to_string()
    }
}

fn pad_present_on_layer(
    pad: &DocPad,
    is_bottom: bool,
    target_layer: &str,
    cu_layers: &[String],
) -> bool {
    let default_layers: &[&str] = match pad.kind {
        PadKind::Smd => &["F.Cu", "F.Paste", "F.Mask"],
        PadKind::ThruHole => &["*.Cu", "*.Mask"],
        PadKind::NpThruHole => &["*.Mask"],
    };
    let check_raw = |raw: &str| -> bool {
        match raw {
            "*.Cu" => cu_layers.iter().any(|l| l == target_layer),
            "*.Mask" => target_layer == "F.Mask" || target_layer == "B.Mask",
            "*.Paste" => target_layer == "F.Paste" || target_layer == "B.Paste",
            "*.SilkS" => target_layer == "F.SilkS" || target_layer == "B.SilkS",
            other => flip_layer(other, is_bottom) == target_layer,
        }
    };
    if pad.layers.is_empty() {
        default_layers.iter().any(|l| check_raw(l))
    } else {
        pad.layers.iter().any(|l| check_raw(l))
    }
}

fn part_local_to_world(part: &DocPart, lx: f64, ly: f64) -> [f64; 2] {
    let is_bottom = part.side == BoardSide::Bottom;
    let mx = if is_bottom { -lx } else { lx };
    let rad = part.rot.to_radians();
    let (s, c) = rad.sin_cos();
    [part.x + mx * c - ly * s, part.y + mx * s + ly * c]
}

fn pad_world_rot_deg(part: &DocPart, pad: &DocPad) -> f64 {
    let is_bottom = part.side == BoardSide::Bottom;
    let r = if is_bottom {
        part.rot - pad.rot
    } else {
        part.rot + pad.rot
    };
    ((r % 360.0) + 360.0) % 360.0
}

/// World centre of the pad's copper: `(drill (offset x y))` shifts the copper, not the hole.
fn pad_copper_center(part: &DocPart, pad: &DocPad) -> [f64; 2] {
    let [ox, oy] = pad_drill_offset(pad).unwrap_or([0.0, 0.0]);
    let (s, c) = pad.rot.to_radians().sin_cos();
    part_local_to_world(part, pad.x + ox * c - oy * s, pad.y + ox * s + oy * c)
}

/// End points of the centre line of a `w` x `h` obround rotated by `rot_deg` around `center`.
fn obround_axis(center: [f64; 2], w: f64, h: f64, rot_deg: f64) -> ([f64; 2], [f64; 2]) {
    let half = 0.5 * (w - h).abs();
    let ang = if w >= h { rot_deg } else { rot_deg + 90.0 };
    let (s, c) = ang.to_radians().sin_cos();
    (
        [center[0] - half * c, center[1] - half * s],
        [center[0] + half * c, center[1] + half * s],
    )
}

/// Corner radius of a rounded-rectangle pad (KiCad's default ratio is 0.25); 0 for other shapes.
fn pad_corner_radius(pad: &DocPad) -> f64 {
    if pad.shape == PadShape::RoundRect {
        pad.roundrect_ratio.unwrap_or(0.25) * pad.w.min(pad.h)
    } else {
        0.0
    }
}

fn rotated_rect_polygon(center: [f64; 2], w: f64, h: f64, rot_deg: f64) -> Vec<[f64; 2]> {
    let hw = 0.5 * w;
    let hh = 0.5 * h;
    let rad = rot_deg.to_radians();
    let (s, c) = rad.sin_cos();
    [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]]
        .iter()
        .map(|&[lx, ly]| [center[0] + lx * c - ly * s, center[1] + lx * s + ly * c])
        .collect()
}

fn write_region_gerber(out: &mut String, pts: &[[f64; 2]]) {
    if pts.len() < 3 {
        return;
    }
    let _ = writeln!(out, "G36*");
    let _ = writeln!(out, "{}D02*", fmt_xy_46(pts[0]));
    for &p in pts.iter().skip(1) {
        let _ = writeln!(out, "{}D01*", fmt_xy_46(p));
    }
    let _ = writeln!(out, "{}D01*", fmt_xy_46(pts[0]));
    let _ = writeln!(out, "G37*");
}

fn write_polyline_gerber(out: &mut String, pts: &[[f64; 2]], closed: bool) {
    if pts.len() < 2 {
        return;
    }
    let _ = writeln!(out, "{}D02*", fmt_xy_46(pts[0]));
    for &p in pts.iter().skip(1) {
        let _ = writeln!(out, "{}D01*", fmt_xy_46(p));
    }
    if closed {
        let _ = writeln!(out, "{}D01*", fmt_xy_46(pts[0]));
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_pad_gerber(
    ap: &mut DocApertureTable,
    ops: &mut Vec<(Option<usize>, String)>,
    center: [f64; 2],
    [w, h]: [f64; 2],
    shape: PadShape,
    corner_r: f64,
    rot_deg: f64,
    aper_fn: &'static str,
) {
    let r_mod = ((rot_deg % 180.0) + 180.0) % 180.0;
    let is_0 = r_mod < 0.5 || (180.0 - r_mod) < 0.5;
    let is_90 = (r_mod - 90.0).abs() < 0.5;

    match shape {
        PadShape::Circle => {
            let code = ap.circle(w.max(h), aper_fn);
            ops.push((Some(code), format!("{}D03*", fmt_xy_46(center))));
        }
        PadShape::RoundRect if corner_r >= 0.001 => {
            let code = ap.round_rect(w, h, corner_r.min(0.5 * w.min(h)), r_mod, aper_fn);
            ops.push((Some(code), format!("{}D03*", fmt_xy_46(center))));
        }
        PadShape::Rect | PadShape::RoundRect => {
            if is_0 {
                let code = ap.rect(w, h, aper_fn);
                ops.push((Some(code), format!("{}D03*", fmt_xy_46(center))));
            } else if is_90 {
                let code = ap.rect(h, w, aper_fn);
                ops.push((Some(code), format!("{}D03*", fmt_xy_46(center))));
            } else {
                let poly = rotated_rect_polygon(center, w, h, rot_deg);
                let mut buf = String::new();
                let _ = writeln!(buf, "%TA.AperFunction,{aper_fn}*%");
                write_region_gerber(&mut buf, &poly);
                let _ = writeln!(buf, "%TD*%");
                ops.push((None, buf.trim_end().to_string()));
            }
        }
        PadShape::Oval => {
            if is_0 {
                let code = ap.obround(w, h, aper_fn);
                ops.push((Some(code), format!("{}D03*", fmt_xy_46(center))));
            } else if is_90 {
                let code = ap.obround(h, w, aper_fn);
                ops.push((Some(code), format!("{}D03*", fmt_xy_46(center))));
            } else {
                // A round aperture stroked along the centre line is the exact rotated obround.
                let (a, b) = obround_axis(center, w, h, rot_deg);
                let code = ap.circle(w.min(h), aper_fn);
                ops.push((
                    Some(code),
                    format!("{}D02*\n{}D01*", fmt_xy_46(a), fmt_xy_46(b)),
                ));
            }
        }
    }
}

fn finalize_gerber(
    board_name: &str,
    layer_title: &str,
    cu_layers: &[String],
    ap: &DocApertureTable,
    ops: &[(Option<usize>, String)],
) -> String {
    let (file_fn, polarity) = gerber_x2_file_function(layer_title, cu_layers);
    let mut out = gerber_header(board_name, layer_title, &file_fn, polarity);
    ap.write_definitions(&mut out);
    let _ = writeln!(out, "G01*");
    let mut active: Option<usize> = None;
    for (code_opt, cmd) in ops {
        if let Some(code) = *code_opt {
            if active != Some(code) {
                let _ = writeln!(out, "D{code}*");
                active = Some(code);
            }
        }
        let _ = writeln!(out, "{cmd}");
    }
    let _ = writeln!(out, "M02*");
    out
}

fn build_doc_copper_gerber(doc: &PcbDoc, layer_name: &str, cu_layers: &[String]) -> String {
    let mut ap = DocApertureTable::new();
    let mut ops: Vec<(Option<usize>, String)> = Vec::new();
    let layer_idx = cu_layers.iter().position(|l| l == layer_name).unwrap_or(0);

    // Pads present on this copper layer
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        for pad in &fp.pads {
            if pad.kind == PadKind::NpThruHole {
                continue;
            }
            if !pad_present_on_layer(pad, is_bottom, layer_name, cu_layers) {
                continue;
            }
            let pad_fn = match pad.kind {
                PadKind::Smd => "SMDPad,CuDef",
                PadKind::ThruHole => "ComponentPad",
                PadKind::NpThruHole => "NonConductor",
            };
            emit_pad_gerber(
                &mut ap,
                &mut ops,
                pad_copper_center(part, pad),
                [pad.w, pad.h],
                pad.shape,
                pad_corner_radius(pad),
                pad_world_rot_deg(part, pad),
                pad_fn,
            );
        }
    }

    // Vias spanning this copper layer
    for via in &doc.vias {
        let fi = cu_layers.iter().position(|l| l == &via.from).unwrap_or(0);
        let ti = cu_layers
            .iter()
            .position(|l| l == &via.to)
            .unwrap_or(cu_layers.len().saturating_sub(1));
        let (lo, hi) = (fi.min(ti), fi.max(ti));
        if layer_idx >= lo && layer_idx <= hi {
            let code = ap.circle(via.dia, "ViaPad");
            ops.push((Some(code), format!("{}D03*", fmt_xy_46([via.x, via.y]))));
        }
    }

    // Straight and arc tracks on this copper layer
    for tr in &doc.tracks {
        if tr.layer != layer_name {
            continue;
        }
        let code = ap.circle(tr.width, "Conductor");
        if let Some(mid) = tr.arc_mid {
            if let Ok(pts) = sample_arc_points(tr.a, mid, tr.b, arc_track_steps(tr.a, mid, tr.b)) {
                let mut buf = String::new();
                write_polyline_gerber(&mut buf, &pts, false);
                ops.push((Some(code), buf.trim_end().to_string()));
                continue;
            }
        }
        ops.push((
            Some(code),
            format!("{}D02*\n{}D01*", fmt_xy_46(tr.a), fmt_xy_46(tr.b)),
        ));
    }

    // Filled copper pour zones on this layer
    for z in &doc.zones {
        if z.layer != layer_name {
            continue;
        }
        if let Some(fills) = &z.fill {
            for poly in fills {
                if poly.len() >= 3 {
                    let mut buf = String::new();
                    let _ = writeln!(buf, "%TA.AperFunction,Conductor*%");
                    write_region_gerber(&mut buf, poly);
                    let _ = writeln!(buf, "%TD*%");
                    ops.push((None, buf.trim_end().to_string()));
                }
            }
        }
    }

    // Ensure at least one aperture exists for strict Gerber viewers
    if ap.codes.is_empty() {
        ap.circle(0.10, "Conductor");
    }
    finalize_gerber(&doc.name, layer_name, cu_layers, &ap, &ops)
}

/// Solder-mask expansion per side used when a pad has no `solder_mask_margin` of its own `[mm]`.
pub(crate) const DEFAULT_MASK_MARGIN_MM: f64 = 0.05;

fn build_doc_pad_tech_gerber(doc: &PcbDoc, layer_name: &str, cu_layers: &[String]) -> String {
    let is_mask = layer_name.ends_with(".Mask");
    let aper_fn = if is_mask {
        "Other,Soldermask"
    } else {
        "Other,Paste"
    };
    let mut ap = DocApertureTable::new();
    let mut ops: Vec<(Option<usize>, String)> = Vec::new();
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        for pad in &fp.pads {
            if !pad_present_on_layer(pad, is_bottom, layer_name, cu_layers) {
                continue;
            }
            // Pad-level KiCad overrides win over the board defaults (mask 0.05 mm, paste 0 mm).
            let (dx, dy) = if is_mask {
                let m = pad_attr_num(pad, "solder_mask_margin").unwrap_or(DEFAULT_MASK_MARGIN_MM);
                (m, m)
            } else {
                let m = pad_attr_num(pad, "solder_paste_margin").unwrap_or(0.0);
                let ratio = pad_attr_num(pad, "solder_paste_margin_ratio").unwrap_or(0.0);
                (m + ratio * pad.w, m + ratio * pad.h)
            };
            let size = [pad.w + 2.0 * dx, pad.h + 2.0 * dy];
            if size[0] <= 0.0 || size[1] <= 0.0 {
                continue; // a negative margin that closes the opening is an explicit request
            }
            let corner_r = match pad_corner_radius(pad) {
                r if r > 0.0 => (r + dx.min(dy)).max(0.0),
                _ => 0.0,
            };
            emit_pad_gerber(
                &mut ap,
                &mut ops,
                pad_copper_center(part, pad),
                size,
                pad.shape,
                corner_r,
                pad_world_rot_deg(part, pad),
                aper_fn,
            );
        }
    }
    if ap.codes.is_empty() {
        ap.circle(0.10, aper_fn);
    }
    finalize_gerber(&doc.name, layer_name, cu_layers, &ap, &ops)
}

/// Gerber draw commands for one footprint graphic, or `None` when it cannot be drawn
/// ([`audit_fab_export`] lists those).
fn silk_graphic_ops(part: &DocPart, g: &DocFootprintGraphic) -> Option<String> {
    let world = |p: [f64; 2]| part_local_to_world(part, p[0], p[1]);
    let (pts, closed): (Vec<[f64; 2]>, bool) = match g.kind.as_str() {
        "line" => (vec![world(g.a?), world(g.b?)], false),
        "rect" => {
            let (a, b) = (g.a?, g.b?);
            let corners = [a, [b[0], a[1]], b, [a[0], b[1]]];
            (corners.into_iter().map(world).collect(), true)
        }
        "circle" => {
            let (wc, r) = (world(g.center?), g.radius?);
            let pts = (0..20)
                .map(|k| {
                    let a = TAU * (k as f64) / 20.0;
                    [wc[0] + r * a.cos(), wc[1] + r * a.sin()]
                })
                .collect();
            (pts, true)
        }
        "polygon" | "polyline" if g.poly.len() >= 2 => (
            g.poly.iter().copied().map(world).collect(),
            g.kind == "polygon",
        ),
        _ => return None,
    };
    let mut buf = String::new();
    write_polyline_gerber(&mut buf, &pts, closed);
    Some(buf.trim_end().to_string())
}

fn build_doc_silk_gerber(doc: &PcbDoc, layer_name: &str, cu_layers: &[String]) -> String {
    let mut ap = DocApertureTable::new();
    let mut ops: Vec<(Option<usize>, String)> = Vec::new();

    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        let mut drew_part_silk = false;
        for g in &fp.graphics {
            if flip_layer(&g.layer, is_bottom) != layer_name {
                continue;
            }
            // Graphics that cannot be drawn are reported by `audit_fab_export`.
            if let Some(cmd) = silk_graphic_ops(part, g) {
                ops.push((Some(ap.circle(g.width.max(0.10), "Other,Legend")), cmd));
                drew_part_silk = true;
            }
        }

        // Fall back to component courtyard outline on matching silkscreen side if no explicit silk
        let side_silk = if is_bottom { "B.SilkS" } else { "F.SilkS" };
        if !drew_part_silk && side_silk == layer_name {
            if let Some(c) = &fp.courtyard {
                let code = ap.circle(0.12, "Other,Legend");
                let pts = [
                    part_local_to_world(part, c.min_x, c.min_y),
                    part_local_to_world(part, c.max_x, c.min_y),
                    part_local_to_world(part, c.max_x, c.max_y),
                    part_local_to_world(part, c.min_x, c.max_y),
                ];
                let mut buf = String::new();
                write_polyline_gerber(&mut buf, &pts, true);
                ops.push((Some(code), buf.trim_end().to_string()));
            }
        }
    }

    if ap.codes.is_empty() {
        ap.circle(0.12, "Other,Legend");
    }
    finalize_gerber(&doc.name, layer_name, cu_layers, &ap, &ops)
}

fn build_doc_edge_cuts_gerber(doc: &PcbDoc, cu_layers: &[String]) -> Result<String, Vec<DfError>> {
    let mut ap = DocApertureTable::new();
    let code = ap.circle(0.10, "Profile");
    let mut ops: Vec<(Option<usize>, String)> = Vec::new();

    let poly = outline_segments_to_ccw_polygon(&doc.board.outline, 12)
        .map_err(|e| vec![DfError::invalid("board.outline", e)])?;
    let mut buf = String::new();
    write_polyline_gerber(&mut buf, &poly, true);
    ops.push((Some(code), buf.trim_end().to_string()));

    for cut in &doc.board.cutouts {
        match cut.kind {
            CutoutKind::Hole => {
                if let (Some(c), Some(dia)) = (cut.center, cut.dia) {
                    let r = 0.5 * dia;
                    let pts: Vec<[f64; 2]> = (0..24)
                        .map(|k| {
                            let a = TAU * (k as f64) / 24.0;
                            [c[0] + r * a.cos(), c[1] + r * a.sin()]
                        })
                        .collect();
                    let mut b = String::new();
                    write_polyline_gerber(&mut b, &pts, true);
                    ops.push((Some(code), b.trim_end().to_string()));
                }
            }
            CutoutKind::Slot => {
                if let (Some(o), Some(w), Some(h)) = (cut.origin, cut.width, cut.height) {
                    let pts = [o, [o[0] + w, o[1]], [o[0] + w, o[1] + h], [o[0], o[1] + h]];
                    let mut b = String::new();
                    write_polyline_gerber(&mut b, &pts, true);
                    ops.push((Some(code), b.trim_end().to_string()));
                }
            }
            CutoutKind::Polygon => {
                if cut.poly.len() >= 3 {
                    let mut b = String::new();
                    write_polyline_gerber(&mut b, &cut.poly, true);
                    ops.push((Some(code), b.trim_end().to_string()));
                }
            }
        }
    }
    Ok(finalize_gerber(
        &doc.name,
        "Edge.Cuts",
        cu_layers,
        &ap,
        &ops,
    ))
}

/// Hole classes never share a tool, so a fab can never plate an NPTH hole of equal diameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum HoleClass {
    Via,
    PlatedPad,
    PlatedBoardHole,
    NonPlated,
}

impl HoleClass {
    fn aper_function(self) -> &'static str {
        match self {
            Self::Via => "Plated,PTH,ViaDrill",
            Self::PlatedPad => "Plated,PTH,ComponentDrill",
            Self::PlatedBoardHole => "Plated,PTH,MechanicalDrill",
            Self::NonPlated => "NonPlated,NPTH,MechanicalDrill",
        }
    }
}

/// Separate plated (PTH) and non-plated (NPTH) metric Excellon NC drill files (UR.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExcellonDrillSplit {
    /// Plated through-hole Excellon file (`drill-PTH.drl`: vias, PTH pads, plated board holes).
    pub pth_drill: String,
    pub pth_hit_count: usize,
    /// Non-plated through-hole Excellon file (`drill-NPTH.drl`: NPTH pads, unplated board holes).
    pub npth_drill: String,
    pub npth_hit_count: usize,
    /// Diameter `[mm]` -> hit count breakdown for plated holes.
    pub pth_by_diameter: BTreeMap<String, usize>,
    /// Diameter `[mm]` -> hit count breakdown for non-plated holes.
    pub npth_by_diameter: BTreeMap<String, usize>,
}

type DrillToolMap = BTreeMap<(HoleClass, i64), Vec<String>>;

fn collect_doc_drill_tools(doc: &PcbDoc) -> Result<DrillToolMap, Vec<DfError>> {
    doc.validate()?;
    let mut tools: DrillToolMap = BTreeMap::new();
    let mut add = |class: HoleClass, dia: f64, a: [f64; 2], b: Option<[f64; 2]>| {
        let mut hit = format!("X{:.4}Y{:.4}", a[0], a[1]);
        if let Some(b) = b {
            let _ = write!(hit, "G85X{:.4}Y{:.4}", b[0], b[1]);
        }
        tools
            .entry((class, quantize_um(dia)))
            .or_default()
            .push(hit);
    };

    for v in &doc.vias {
        add(HoleClass::Via, v.drill, [v.x, v.y], None);
    }
    for part in &doc.parts {
        let fp = doc.footprints.get(&part.footprint_ref).ok_or_else(|| {
            vec![DfError::invalid(
                format!("parts.{}.footprint_ref", part.refdes),
                format!("missing footprint '{}'", part.footprint_ref),
            )]
        })?;
        for pad in &fp.pads {
            let class = match pad.kind {
                PadKind::Smd => continue,
                PadKind::ThruHole => HoleClass::PlatedPad,
                PadKind::NpThruHole => HoleClass::NonPlated,
            };
            let d = pad
                .drill
                .filter(|d| d.is_finite() && *d > 0.0)
                .ok_or_else(|| {
                    vec![DfError::invalid(
                        format!("footprints.{}.pads.{}.drill", part.footprint_ref, pad.num),
                        "through-hole pad requires finite drill > 0",
                    )]
                })?;
            let p = part_local_to_world(part, pad.x, pad.y);
            match pad_drill_oval(pad) {
                Some([w, h]) => {
                    let (a, b) = obround_axis(p, w, h, pad_world_rot_deg(part, pad));
                    add(class, w.min(h), a, Some(b));
                }
                None => add(class, d, p, None),
            }
        }
    }
    for cut in &doc.board.cutouts {
        if cut.kind == CutoutKind::Hole {
            if let (Some(c), Some(dia)) = (cut.center, cut.dia) {
                let class = if cut.plated {
                    HoleClass::PlatedBoardHole
                } else {
                    HoleClass::NonPlated
                };
                add(class, dia, c, None);
            }
        }
    }
    Ok(tools)
}

fn format_single_plating_excellon(
    board_name: &str,
    n_cu: usize,
    plated: bool,
    tools: &DrillToolMap,
) -> (String, usize, BTreeMap<String, usize>) {
    let entries: Vec<_> = tools
        .iter()
        .filter(|(&(class, _), _)| (class != HoleClass::NonPlated) == plated)
        .collect();
    let total_hits: usize = entries.iter().map(|(_, hits)| hits.len()).sum();
    let mut by_dia: BTreeMap<String, usize> = BTreeMap::new();
    for (&(_, um), hits) in &entries {
        let key = format!("{:.3}", (um as f64) * 1e-3);
        *by_dia.entry(key).or_default() += hits.len();
    }

    let (tag, type_lbl, file_fn) = if plated {
        ("PTH", "PLATED", format!("Plated,1,{n_cu},PTH"))
    } else {
        ("NPTH", "NON_PLATED", format!("NonPlated,1,{n_cu},NPTH"))
    };

    let mut out = String::new();
    let _ = writeln!(out, "M48");
    let _ = writeln!(
        out,
        "; DetForge Studio Excellon Drill - {tag} ({})",
        comment_text(board_name)
    );
    let _ = writeln!(out, "; #@! TF.FileFunction,{file_fn}");
    let _ = writeln!(out, "METRIC,TZ");
    let _ = writeln!(out, ";TYPE={type_lbl}");
    for (idx, (&(class, um), _)) in entries.iter().enumerate() {
        let _ = writeln!(out, "; #@! TA.AperFunction,{}", class.aper_function());
        let _ = writeln!(out, "T{}C{:.4}", idx + 1, (um as f64) * 1e-3);
    }
    let _ = writeln!(out, "%");
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "G05");
    for (idx, (_, hits)) in entries.iter().enumerate() {
        let _ = writeln!(out, "T{}", idx + 1);
        for hit in *hits {
            let _ = writeln!(out, "{hit}");
        }
    }
    let _ = writeln!(out, "M30");
    (out, total_hits, by_dia)
}

/// Exports separate plated (`drill-PTH.drl`) and non-plated (`drill-NPTH.drl`) metric Excellon
/// NC drill files from a [`PcbDoc`].
pub fn export_doc_excellon_drill_split(doc: &PcbDoc) -> Result<ExcellonDrillSplit, Vec<DfError>> {
    let tools = collect_doc_drill_tools(doc)?;
    let n_cu = doc.board.stackup.copper_layer_names().len().max(2);
    let (pth_drill, pth_hit_count, pth_by_diameter) =
        format_single_plating_excellon(&doc.name, n_cu, true, &tools);
    let (npth_drill, npth_hit_count, npth_by_diameter) =
        format_single_plating_excellon(&doc.name, n_cu, false, &tools);
    Ok(ExcellonDrillSplit {
        pth_drill,
        pth_hit_count,
        npth_drill,
        npth_hit_count,
        pth_by_diameter,
        npth_by_diameter,
    })
}

/// Exports metric Excellon NC drill text (`M48` / `METRIC,TZ` / `M30`) from a [`PcbDoc`],
/// including vias, through-hole & NPTH pads, and circular board holes.
///
/// Plated and non-plated holes use separate tools, labelled with `;TYPE=PLATED` /
/// `;TYPE=NON_PLATED` and a `TA.AperFunction` attribute comment. Oval holes are `G85` slots.
/// Invalid documents (missing footprint, through-hole pad without a drill) are rejected.
pub fn export_doc_excellon_drill(doc: &PcbDoc) -> Result<(String, usize), Vec<DfError>> {
    let tools = collect_doc_drill_tools(doc)?;
    let total_hits = tools.values().map(Vec::len).sum();
    let mut out = String::new();
    let _ = writeln!(out, "M48");
    let _ = writeln!(
        out,
        "; DetForge Studio Excellon Drill ({})",
        comment_text(&doc.name)
    );
    let _ = writeln!(
        out,
        "; #@! TF.FileFunction,MixedPlating,1,{}",
        doc.board.stackup.copper_layer_names().len()
    );
    let _ = writeln!(out, "METRIC,TZ");
    let mut plated_section: Option<bool> = None;
    for (idx, &(class, um)) in tools.keys().enumerate() {
        let plated = class != HoleClass::NonPlated;
        if plated_section != Some(plated) {
            let label = if plated { "PLATED" } else { "NON_PLATED" };
            let _ = writeln!(out, ";TYPE={label}");
            plated_section = Some(plated);
        }
        let _ = writeln!(out, "; #@! TA.AperFunction,{}", class.aper_function());
        let _ = writeln!(out, "T{}C{:.4}", idx + 1, (um as f64) * 1e-3);
    }
    let _ = writeln!(out, "%");
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "G05");
    for (idx, hits) in tools.values().enumerate() {
        let _ = writeln!(out, "T{}", idx + 1);
        for hit in hits {
            let _ = writeln!(out, "{hit}");
        }
    }
    let _ = writeln!(out, "M30");
    Ok((out, total_hits))
}

/// Unique file name per copper layer (`In3.Cu` -> `In3_Cu.g4l`).
fn copper_gerber_filename(layer: &str) -> String {
    match layer {
        "F.Cu" => "F_Cu.gtl".to_string(),
        "B.Cu" => "B_Cu.gbl".to_string(),
        _ => {
            let stem = layer.replace('.', "_");
            match layer
                .strip_prefix("In")
                .and_then(|r| r.strip_suffix(".Cu"))
                .and_then(|n| n.parse::<usize>().ok())
            {
                Some(n) => format!("{stem}.g{}l", n + 1),
                None => format!("{stem}.gbr"),
            }
        }
    }
}

/// Exports the full RS-274X Gerber layer set + Excellon drill package directly from a [`PcbDoc`].
pub fn export_doc_gerber_rs274x(doc: &PcbDoc) -> Result<GerberPackage, Vec<DfError>> {
    doc.validate()?;
    let cu_layers = doc.board.stackup.copper_layer_names();
    let mut gerber_layers = BTreeMap::new();

    for layer in &cu_layers {
        let file = copper_gerber_filename(layer);
        let text = build_doc_copper_gerber(doc, layer, &cu_layers);
        if gerber_layers.insert(file, text).is_some() {
            return Err(vec![DfError::invalid(
                "board.stackup.layers",
                format!("two copper layers resolve to the same name '{layer}'"),
            )]);
        }
    }
    gerber_layers.insert(
        "F_Mask.gts".to_string(),
        build_doc_pad_tech_gerber(doc, "F.Mask", &cu_layers),
    );
    gerber_layers.insert(
        "B_Mask.gbs".to_string(),
        build_doc_pad_tech_gerber(doc, "B.Mask", &cu_layers),
    );
    gerber_layers.insert(
        "F_Paste.gtp".to_string(),
        build_doc_pad_tech_gerber(doc, "F.Paste", &cu_layers),
    );
    gerber_layers.insert(
        "B_Paste.gbp".to_string(),
        build_doc_pad_tech_gerber(doc, "B.Paste", &cu_layers),
    );
    gerber_layers.insert(
        "F_SilkS.gto".to_string(),
        build_doc_silk_gerber(doc, "F.SilkS", &cu_layers),
    );
    gerber_layers.insert(
        "B_SilkS.gbo".to_string(),
        build_doc_silk_gerber(doc, "B.SilkS", &cu_layers),
    );
    gerber_layers.insert(
        "Edge_Cuts.gm1".to_string(),
        build_doc_edge_cuts_gerber(doc, &cu_layers)?,
    );

    let (excellon_drill, drill_hit_count) = export_doc_excellon_drill(doc)?;

    let mut hash_buf = String::new();
    for (k, v) in &gerber_layers {
        hash_buf.push_str(k);
        hash_buf.push('\n');
        hash_buf.push_str(v);
    }
    hash_buf.push_str(&excellon_drill);
    let bundle_sha256 = sha256_str(&hash_buf);

    Ok(GerberPackage {
        schema_version: PCB_GERBER_SCHEMA_VERSION.to_string(),
        board_name: doc.name.clone(),
        gerber_layers,
        excellon_drill,
        drill_hit_count,
        bundle_sha256,
    })
}

// ---------------------------------------------------------------------------
// CPL (Pick-and-Place) & BOM CSV
// ---------------------------------------------------------------------------

fn csv_cell(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Exports a JLCPCB / KiCad-compatible Component Placement List (CPL) CSV in millimetres.
/// Missing values are left empty (never fabricated). Parts flagged `exclude_from_pos_files` or
/// `dnp` are omitted and listed in [`FabPreflightReport::cpl_excluded`].
pub fn export_doc_cpl_csv(doc: &PcbDoc) -> Result<String, Vec<DfError>> {
    doc.validate()?;
    let mut parts: Vec<&DocPart> = doc
        .parts
        .iter()
        .filter(|p| !part_excluded_by(doc, p, "exclude_from_pos_files"))
        .collect();
    parts.sort_by(|a, b| a.refdes.cmp(&b.refdes));

    let mut out = String::from("Designator,Val,Package,Mid X,Mid Y,Rotation,Layer\n");
    for p in parts {
        let layer = match p.side {
            BoardSide::Top => "top",
            BoardSide::Bottom => "bottom",
        };
        let rot = ((p.rot % 360.0) + 360.0) % 360.0;
        let _ = writeln!(
            out,
            "{},{},{},{:.4}mm,{:.4}mm,{:.2},{layer}",
            csv_cell(&p.refdes),
            csv_cell(&p.value),
            csv_cell(&p.footprint_ref),
            p.x,
            p.y,
            rot
        );
    }
    Ok(out)
}

/// Exports a grouped Bill of Materials (BOM) CSV (`Designators,Quantity,Value,Footprint,MPN,Datasheet`).
/// Missing fields stay empty (never fabricated). Parts flagged `exclude_from_bom` or `dnp` are
/// omitted and listed in [`FabPreflightReport::bom_excluded`].
pub fn export_doc_bom_csv(doc: &PcbDoc) -> Result<String, Vec<DfError>> {
    doc.validate()?;
    // Group by (value, footprint_ref, mpn, datasheet)
    let mut groups: BTreeMap<(String, String, String, String), Vec<String>> = BTreeMap::new();
    for p in &doc.parts {
        if part_excluded_by(doc, p, "exclude_from_bom") {
            continue;
        }
        let key = (
            p.value.trim().to_string(),
            p.footprint_ref.trim().to_string(),
            p.mpn.trim().to_string(),
            p.datasheet.as_deref().unwrap_or("").trim().to_string(),
        );
        groups.entry(key).or_default().push(p.refdes.clone());
    }

    let mut rows: Vec<(Vec<String>, String, String, String, String)> = groups
        .into_iter()
        .map(|((val, fp, mpn, ds), mut refs)| {
            refs.sort();
            (refs, val, fp, mpn, ds)
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::from("Designators,Quantity,Value,Footprint,MPN,Datasheet\n");
    for (refs, val, fp, mpn, ds) in rows {
        let _ = writeln!(
            out,
            "{},{},{},{},{},{}",
            csv_cell(&refs.join(" ")),
            refs.len(),
            csv_cell(&val),
            csv_cell(&fp),
            csv_cell(&mpn),
            csv_cell(&ds)
        );
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Human-readable manufacturing package summary (`SUMMARY.md`, deterministic)
// ---------------------------------------------------------------------------

fn clean_inline_md(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() {
                ' '
            } else if c == '|' {
                '/'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Renders a deterministic, human-readable Markdown manufacturing package summary (`SUMMARY.md`).
///
/// Includes board mechanical parameters, stackup, Gerber X2 layer inventory with the copper areas
/// read back from the written files ([`crate::fab_verify::verify_fab_readback`]), separated PTH/NPTH Excellon drill breakdown, IPC-D-356 netlist counts, BOM/CPL assembly
/// counts, full DRC audit status, every document-level waiver rationale, and any explicit package
/// DRC override rationale.
#[allow(clippy::too_many_arguments)]
pub fn render_fab_summary_md(
    doc: &PcbDoc,
    pre: &FabPreflightReport,
    gbr: &GerberPackage,
    drills: &ExcellonDrillSplit,
    ipc: &Ipc356Summary,
    readback: &FabReadback,
    drc_override_reason: Option<&str>,
    custom_drc_note: Option<&str>,
    easyeda_excluded: &[String],
) -> String {
    let summary = doc.summary();
    let cu_layers = doc.board.stackup.copper_layer_names();
    let top_parts = doc
        .parts
        .iter()
        .filter(|p| p.side == BoardSide::Top && !part_excluded_by(doc, p, "exclude_from_pos_files"))
        .count();
    let bot_parts = doc
        .parts
        .iter()
        .filter(|p| {
            p.side == BoardSide::Bottom && !part_excluded_by(doc, p, "exclude_from_pos_files")
        })
        .count();
    let bom_parts = doc
        .parts
        .iter()
        .filter(|p| !part_excluded_by(doc, p, "exclude_from_bom"))
        .count();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Manufacturing Package Summary / Üretim Paketi Özeti\n"
    );
    let _ = writeln!(
        out,
        "- **Board / Kart:** {}",
        clean_inline_md(&summary.name)
    );
    let _ = writeln!(out, "- **Schema / Şema:** `{}`", summary.schema);
    let _ = writeln!(
        out,
        "- **Dimensions / Boyut:** {:.2} x {:.2} mm",
        summary.width_mm, summary.height_mm
    );
    let _ = writeln!(
        out,
        "- **Thickness / Kalınlık:** {:.2} mm ({} copper layers / bakır katman, surface finish / yüzey: {})",
        summary.thickness_mm,
        summary.copper_layers,
        clean_inline_md(&doc.board.stackup.surface_finish)
    );
    let _ = writeln!(
        out,
        "- **Gerber X2 Bundle SHA-256:** `{}`\n",
        gbr.bundle_sha256
    );

    // 1. DRC & Waiver / Override section
    let _ = writeln!(
        out,
        "## 1. Full DRC Audit & Exceptions / Tam DRC ve İstisnalar\n"
    );
    if pre.has_drc_errors {
        let reason = drc_override_reason
            .map(clean_inline_md)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(none)".to_string());
        let _ = writeln!(
            out,
            "> **WARNING / UYARI:** Exported with **{}** active DRC error(s) under an explicit exception. / Paket, gerekçeli istisna ile **{0}** aktif DRC hatasına rağmen üretildi.",
            pre.error_count
        );
        let _ = writeln!(
            out,
            "> **Exception Rationale / İstisna Gerekçesi:** {reason}\n"
        );
    } else if pre.waived_drc_count > 0 {
        let _ = writeln!(
            out,
            "- **Status / Durum:** PASS with document waivers / belge istisnalarıyla GEÇTİ (active errors / aktif hata: 0, warnings / uyarı: {}, waived / istisna: {}).\n",
            pre.warning_count, pre.waived_drc_count
        );
    } else {
        let _ = writeln!(
            out,
            "- **Status / Durum:** PASS / GEÇTİ (active errors / aktif hata: 0, warnings / uyarı: {}).\n",
            pre.warning_count
        );
    }

    if let Some(note) = custom_drc_note {
        let _ = writeln!(
            out,
            "- **DRC Rules Note / DRC Kural Notu:** {}\n",
            clean_inline_md(note)
        );
    }

    if !pre.waived_drc_findings.is_empty() {
        let _ = writeln!(
            out,
            "### Document DRC Waivers / Belge İçi DRC İstisnaları ({})\n",
            pre.waived_drc_findings.len()
        );
        let _ = writeln!(
            out,
            "| Code / Kod | Layer / Katman | Position / Konum (mm) | Rationale / Gerekçe |"
        );
        let _ = writeln!(out, "| --- | --- | --- | --- |");
        for w in &pre.waived_drc_findings {
            let _ = writeln!(
                out,
                "| `{}` | {} | ({:.2}, {:.2}) | {} |",
                clean_inline_md(&w.code),
                w.layer.as_deref().unwrap_or("—"),
                w.position_mm[0],
                w.position_mm[1],
                clean_inline_md(&w.reason)
            );
        }
        let _ = writeln!(out);
    }

    if pre.has_drc_errors {
        let waived_fps: BTreeSet<&str> = doc
            .drc_waivers
            .iter()
            .filter(|w| !w.fingerprint.trim().is_empty() && !w.reason.trim().is_empty())
            .map(|w| w.fingerprint.trim())
            .collect();
        let _ = writeln!(out, "### Active DRC Errors / Aktif DRC Hataları\n");
        let _ = writeln!(
            out,
            "| Code / Kod | Net | Layer / Katman | Position / Konum (mm) | Message / İleti |"
        );
        let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
        for v in pre.drc.violations.iter().filter(|v| {
            v.severity == DrcSeverity::Error
                && !waived_fps.contains(violation_fingerprint_drc(v).as_str())
        }) {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | ({:.2}, {:.2}) | {} |",
                clean_inline_md(&v.code),
                if v.net.is_empty() {
                    "—".to_string()
                } else {
                    clean_inline_md(&v.net)
                },
                v.layer_name.as_deref().unwrap_or("—"),
                v.position_mm[0],
                v.position_mm[1],
                clean_inline_md(&v.message)
            );
        }
        let _ = writeln!(out);
    }

    // 2. Stackup table
    let _ = writeln!(out, "## 2. Layer Stackup / Katman Yığını\n");
    let _ = writeln!(
        out,
        "| # | Layer / Katman | Kind / Tür | Thickness / Kalınlık (mm) | Material / Malzeme |"
    );
    let _ = writeln!(out, "| --- | --- | --- | ---: | --- |");
    for (i, l) in doc.board.stackup.layers.iter().enumerate() {
        let _ = writeln!(
            out,
            "| {} | `{}` | {:?} | {:.4} | {} |",
            i + 1,
            clean_inline_md(&l.name),
            l.kind,
            l.thickness_mm,
            if l.material.is_empty() {
                "—".to_string()
            } else {
                clean_inline_md(&l.material)
            }
        );
    }
    let _ = writeln!(out);

    // 3. Gerber X2 layers & copper areas
    let _ = writeln!(out, "## 3. Gerber X2 Layers / Gerber X2 Katmanları\n");
    let _ = writeln!(
        out,
        "| File / Dosya | X2 FileFunction | Polarity / Kutup | Copper read back / Geri okunan bakır (mm²) | Copper in document / Belgedeki bakır (mm²) | Difference / Fark (%) |"
    );
    let _ = writeln!(out, "| --- | --- | --- | ---: | ---: | ---: |");
    for filename in gbr.gerber_layers.keys() {
        let layer_name = match filename.as_str() {
            "F_Cu.gtl" => "F.Cu".to_string(),
            "B_Cu.gbl" => "B.Cu".to_string(),
            "F_Mask.gts" => "F.Mask".to_string(),
            "B_Mask.gbs" => "B.Mask".to_string(),
            "F_Paste.gtp" => "F.Paste".to_string(),
            "B_Paste.gbp" => "B.Paste".to_string(),
            "F_SilkS.gto" => "F.SilkS".to_string(),
            "B_SilkS.gbo" => "B.SilkS".to_string(),
            "Edge_Cuts.gm1" => "Edge.Cuts".to_string(),
            other => other.split('.').next().unwrap_or(other).replace('_', "."),
        };
        let (ff, pol) = gerber_x2_file_function(&layer_name, &cu_layers);
        let cells = readback
            .copper
            .iter()
            .find(|c| &c.file == filename)
            .map(|c| format!("{:.3} | {:.3} | {:.3}", c.gerber_mm2, c.doc_mm2, c.diff_pct))
            .unwrap_or_else(|| "— | — | —".to_string());
        let _ = writeln!(out, "| `gerber/{filename}` | `{ff}` | {pol} | {cells} |");
    }
    let _ = writeln!(
        out,
        "\n**Read-back check / Geri okuma denetimi:** PASS / GEÇTİ — {} Gerber file(s) / dosya; copper area limit / bakır alanı sınırı: {MAX_COPPER_AREA_DIFF_PCT} %; holes read / in document (okunan / belgedeki delik): PTH {} / {}, NPTH {} / {}.\n",
        readback.gerber_files_read,
        readback.pth_read,
        readback.doc_drills.pth,
        readback.npth_read,
        readback.doc_drills.npth
    );

    // 4. Excellon drills (PTH and NPTH separate)
    let _ = writeln!(out, "## 4. Excellon NC Drill Files / Delik Dosyaları\n");
    let _ = writeln!(
        out,
        "- **Plated / Kaplı (PTH):** `gerber/drill-PTH.drl` — **{}** hole(s) / delik",
        drills.pth_hit_count
    );
    for (dia, count) in &drills.pth_by_diameter {
        let _ = writeln!(out, "  - Ø {dia} mm: {count}");
    }
    let _ = writeln!(
        out,
        "- **Non-Plated / Kaplamasız (NPTH):** `gerber/drill-NPTH.drl` — **{}** hole(s) / delik",
        drills.npth_hit_count
    );
    for (dia, count) in &drills.npth_by_diameter {
        let _ = writeln!(out, "  - Ø {dia} mm: {count}");
    }
    let _ = writeln!(
        out,
        "- **Combined copy / Birleşik kopya:** `gerber/drill.drl` — the same **{}** hole(s) again, for tools that need one file; do not drill it in addition to the two files above. / Aynı deliklerin tek dosyalık kopyası; yukarıdaki iki dosyaya ek olarak delinmez.\n",
        drills.pth_hit_count + drills.npth_hit_count
    );

    // 5. Netlist & Assembly
    let _ = writeln!(
        out,
        "## 5. Electrical Test Netlist & Assembly / Netlist ve Dizgi\n"
    );
    let _ = writeln!(
        out,
        "- **IPC-D-356A Netlist:** `netlist/ipc356.ipc` — {} test point(s) / test noktası ({} PTH, {} SMD, {} NPTH), {} net",
        ipc.total_records, ipc.pth_records, ipc.smd_records, ipc.npth_records, ipc.distinct_nets
    );
    let _ = writeln!(
        out,
        "- **Bill of Materials / Parça Listesi (BOM):** `assembly/BOM.csv` — {} part(s) / parça (columns / sütunlar: Designators, Quantity, Value, Footprint, MPN, Datasheet)",
        bom_parts
    );
    let _ = writeln!(
        out,
        "- **Pick-and-Place / Dizgi (CPL):** `assembly/CPL.csv` — top / üst: {}, bottom / alt: {} (columns / sütunlar: Designator, Val, Package, Mid X, Mid Y, Rotation, Layer)",
        top_parts, bot_parts
    );
    if !pre.bom_excluded.is_empty() {
        let _ = writeln!(
            out,
            "- **Excluded from BOM / BOM dışı (`exclude_from_bom`/`dnp`):** {}",
            clean_inline_md(&pre.bom_excluded.join(", "))
        );
    }
    if !pre.cpl_excluded.is_empty() {
        let _ = writeln!(
            out,
            "- **Excluded from CPL / CPL dışı (`exclude_from_pos_files`/`dnp`):** {}",
            clean_inline_md(&pre.cpl_excluded.join(", "))
        );
    }
    let _ = writeln!(out);

    // 6. Exclusions / unsupported notes
    if !pre.fab_unsupported.is_empty() || !easyeda_excluded.is_empty() || !ipc.notes.is_empty() {
        let _ = writeln!(out, "## 6. Notices / Uyarılar ve Hariç Tutulanlar\n");
        if !easyeda_excluded.is_empty() {
            let _ = writeln!(
                out,
                "- **EasyEDA:** excluded from the shared KiCad files / paylaşılan KiCad dosyalarına konmadı: {}",
                clean_inline_md(&easyeda_excluded.join(", "))
            );
        }
        for item in &pre.fab_unsupported {
            let _ = writeln!(
                out,
                "- **Not in the fabrication files / Üretim dosyalarında yok:** `{}` on `{}` (x{}), e.g. `{}`",
                clean_inline_md(&item.tag),
                clean_inline_md(&item.context),
                item.count,
                clean_inline_md(&item.sample)
            );
        }
        for note in &ipc.notes {
            let _ = writeln!(
                out,
                "- **IPC-D-356 field limit / alan sınırı:** {}",
                clean_inline_md(note)
            );
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(
        out,
        "See `MANIFEST_SHA256.txt` for per-file SHA-256 digests and `drc_report.json` for the full DRC report. / Dosya özetleri `MANIFEST_SHA256.txt`, tam DRC raporu `drc_report.json` içindedir."
    );
    out
}
