//! Bidirectional KiCad S-expression I/O for DetForge PCB EDA (PE.10):
//! - `.kicad_pcb` (KiCad 5 `(module ...)`, KiCad 6/7 `(version 20221018)`, KiCad 8/9 `(version 20240108)`)
//! - `.kicad_mod` (KiCad 5 `(module ...)`, KiCad 6/7, KiCad 8/9)
//! - `.kicad_sym` (KiCad 6/7/8/9, including `extends`, properties, pins, and graphics)
//! - `.kicad_sch` (KiCad 6/7/8/9, including `lib_symbols`, symbols, wires, labels, junctions)
//!
//! Contract:
//! - No unsupported S-expression element is silently dropped; every unrecognized tag or
//!   non-standard layer is recorded in [`ImportResult::unsupported`] with context, count, and sample.
//! - KiCad data without a `PcbDoc` field (pad margins and thermal overrides, drill offset and oval
//!   size, footprint attributes, custom properties) is kept in the `extra` maps and written back on
//!   export. Whatever the DetForge engines do not honour is additionally listed as unsupported.
//! - Source geometry is never altered: a hole the model cannot hold is an error, not a smaller hole.
//! - Coordinate convention: DetForge uses mathematical Y-up `[mm]`; KiCad `.kicad_pcb`,
//!   `.kicad_mod`, and `.kicad_sch` use Y-down `[mm]`, while `.kicad_sym` uses Y-up `[mm]`.
//!   Conversions preserve geometry across round-trips.

use crate::board::{standard_2layer_fr4_stackup, standard_4layer_fr4_stackup, LayerKind};
use crate::doc::{
    is_copper_layer, is_known_layer, is_valid_pad_layer, outline_segments_to_ccw_polygon,
    rect_outline_segments, CutoutKind, DocBoard, DocCourtyard, DocCutout, DocDim, DocFootprint,
    DocFootprintGraphic, DocNet, DocOutlineSegment, DocPad, DocPart, DocRules, DocSchLabel,
    DocSchPin, DocSchSymbol, DocSchWire, DocSchematic, DocStackup, DocText, DocThermal, DocTrack,
    DocVia, DocZone, OutlineSegKind, PcbDoc, PCB_DOC_SCHEMA,
};
use crate::erc::ErcPinType;
use crate::fab_export::DEFAULT_MASK_MARGIN_MM;
use crate::footprint::{PadKind, PadShape};
use crate::placement::BoardSide;
use crate::sch_sync::{
    sch_pin_position, write_schematic_nets, SCH_POWER_KEY, SCH_TOUCH_TOL_MM as TOUCH_TOL,
};
use df_core::DfError;
use df_schema::pcb::polygon_signed_area_mm2;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Maximum nesting depth accepted by the KiCad S-expression parser.
pub const MAX_SEXPR_DEPTH: usize = 128;

/// Maximum raw KiCad file size accepted by importers (`16 MiB`).
pub const MAX_KICAD_INPUT_BYTES: usize = 16 * 1024 * 1024;

/// Target KiCad format generation when exporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KicadVersion {
    /// Current KiCad 8/9 S-expression syntax (`property` in footprints, 2024 versions).
    #[default]
    V8,
    /// Previous KiCad 7 S-expression syntax (`fp_text` in footprints, 2022/2023 versions).
    V7,
}

impl KicadVersion {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "kicad8" | "kicad9" | "v8" | "8" | "9" | "current" | "latest" => Ok(Self::V8),
            "kicad7" | "v7" | "7" | "previous" | "prev" => Ok(Self::V7),
            other => Err(format!(
                "unsupported KiCad version '{other}' (expected 'kicad8' or 'kicad7')"
            )),
        }
    }

    pub fn pcb_version_tag(self) -> &'static str {
        match self {
            Self::V8 => "20240108",
            Self::V7 => "20221018",
        }
    }

    pub fn mod_version_tag(self) -> &'static str {
        match self {
            Self::V8 => "20240108",
            Self::V7 => "20221018",
        }
    }

    pub fn sym_version_tag(self) -> &'static str {
        match self {
            Self::V8 => "20231120",
            Self::V7 => "20220914",
        }
    }

    pub fn sch_version_tag(self) -> &'static str {
        match self {
            Self::V8 => "20231120",
            Self::V7 => "20230121",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::V8 => "kicad8",
            Self::V7 => "kicad7",
        }
    }
}

/// One unsupported S-expression construct encountered while importing a KiCad file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsupportedItem {
    pub tag: String,
    pub context: String,
    pub count: usize,
    pub sample: String,
}

/// Result of importing a KiCad file: parsed value plus format metadata, explicit list of
/// unsupported items (never silently dropped), and non-fatal warnings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportResult<T> {
    pub value: T,
    pub format_version: Option<String>,
    pub generator: Option<String>,
    pub unsupported: Vec<UnsupportedItem>,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// KiCad data preserved in the `extra` maps of `PcbDoc`
// ---------------------------------------------------------------------------

/// `DocPad::extra`: pad-level overrides, `{tag: number | bool}`.
const EXTRA_PAD_ATTRS: &str = "kicad_pad_attrs";
/// `DocPad::extra`: copper centre relative to the hole, pad-local Y-up `[mm]`.
const EXTRA_DRILL_OFFSET: &str = "drill_offset";
/// `DocPad::extra`: oval hole `[w, h]` `[mm]`; `DocPad::drill` holds the smaller side.
const EXTRA_DRILL_OVAL: &str = "drill_oval";
/// `DocPart::extra` / `DocFootprint::extra`: footprint attribute tokens.
const EXTRA_ATTR: &str = "kicad_attr";
/// `DocPart::extra` / `DocFootprint::extra`: properties without a dedicated field.
const EXTRA_PROPERTIES: &str = "kicad_properties";

const PAD_NUM_ATTRS: [&str; 8] = [
    "solder_mask_margin",
    "solder_paste_margin",
    "solder_paste_margin_ratio",
    "clearance",
    "zone_connect",
    "thermal_bridge_width",
    "thermal_bridge_angle",
    "thermal_gap",
];
const PAD_FLAG_ATTRS: [&str; 2] = ["remove_unused_layers", "keep_end_layers"];

const FOOTPRINT_ATTRS: [&str; 8] = [
    "smd",
    "through_hole",
    "board_only",
    "exclude_from_pos_files",
    "exclude_from_bom",
    "allow_missing_courtyard",
    "allow_soldermask_bridges",
    "dnp",
];

type Extra = BTreeMap<String, Value>;

fn extra_pair(extra: &Extra, key: &str) -> Option<[f64; 2]> {
    let arr = extra.get(key)?.as_array()?;
    let (x, y) = (arr.first()?.as_f64()?, arr.get(1)?.as_f64()?);
    (x.is_finite() && y.is_finite()).then_some([x, y])
}

/// Numeric KiCad pad override (`solder_mask_margin`, `clearance`, ...), if the pad carries one.
pub(crate) fn pad_attr_num(pad: &DocPad, tag: &str) -> Option<f64> {
    pad.extra.get(EXTRA_PAD_ATTRS)?.get(tag)?.as_f64()
}

/// Offset of the pad copper from its hole in the pad-local Y-up frame.
pub(crate) fn pad_drill_offset(pad: &DocPad) -> Option<[f64; 2]> {
    extra_pair(&pad.extra, EXTRA_DRILL_OFFSET)
}

/// Oval hole size; ignored once `drill` has been edited so that it no longer matches.
pub(crate) fn pad_drill_oval(pad: &DocPad) -> Option<[f64; 2]> {
    let [w, h] = extra_pair(&pad.extra, EXTRA_DRILL_OVAL)?;
    let d = pad.drill?;
    ((w.min(h) - d).abs() < 1e-6 && (w - h).abs() > 1e-6).then_some([w, h])
}

pub(crate) fn graphic_is_hidden(g: &DocFootprintGraphic) -> bool {
    g.extra.get("hidden").and_then(Value::as_bool) == Some(true)
}

/// Known KiCad attribute tokens of a placed part (its own list wins over the footprint's).
pub(crate) fn effective_attrs(part: &DocPart, fp: Option<&DocFootprint>) -> Vec<String> {
    part.extra
        .get(EXTRA_ATTR)
        .or_else(|| fp?.extra.get(EXTRA_ATTR))
        .map(attr_tokens)
        .unwrap_or_default()
}

fn attr_tokens(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|t| FOOTPRINT_ATTRS.contains(t))
        .map(str::to_string)
        .collect()
}

fn kicad_meta_extra(attrs: Vec<String>, properties: BTreeMap<String, String>) -> Extra {
    let mut extra = Extra::new();
    if !attrs.is_empty() {
        extra.insert(EXTRA_ATTR.to_string(), json!(attrs));
    }
    if !properties.is_empty() {
        extra.insert(EXTRA_PROPERTIES.to_string(), json!(properties));
    }
    extra
}

// ---------------------------------------------------------------------------
// S-expression AST & parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum SNode {
    Atom { text: String, quoted: bool },
    List(Vec<SNode>),
}

impl SNode {
    fn atom(&self) -> Option<&str> {
        match self {
            Self::Atom { text, .. } => Some(text.as_str()),
            Self::List(_) => None,
        }
    }

    fn list(&self) -> Option<&[SNode]> {
        match self {
            Self::List(items) => Some(items.as_slice()),
            Self::Atom { .. } => None,
        }
    }

    fn head(&self) -> Option<&str> {
        self.list()?.first()?.atom()
    }

    fn children<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a [SNode]> + 'a {
        self.list()
            .unwrap_or(&[])
            .iter()
            .skip(1)
            .filter(move |n| n.head() == Some(tag))
            .filter_map(SNode::list)
    }

    fn preview(&self, max_chars: usize) -> String {
        let mut out = String::new();
        self.fmt_compact(&mut out, max_chars);
        if out.chars().count() > max_chars {
            let mut s: String = out.chars().take(max_chars.saturating_sub(3)).collect();
            s.push_str("...");
            s
        } else {
            out
        }
    }

    fn fmt_compact(&self, out: &mut String, budget: usize) {
        if out.len() >= budget + 8 {
            return;
        }
        match self {
            Self::Atom { text, quoted } => {
                if *quoted {
                    out.push('"');
                    out.push_str(text);
                    out.push('"');
                } else {
                    out.push_str(text);
                }
            }
            Self::List(items) => {
                out.push('(');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    item.fmt_compact(out, budget);
                    if out.len() >= budget + 8 {
                        break;
                    }
                }
                out.push(')');
            }
        }
    }
}

fn parse_sexpr(input: &str, path_label: &str) -> Result<SNode, DfError> {
    if input.len() > MAX_KICAD_INPUT_BYTES {
        return Err(DfError::invalid(
            path_label,
            format!(
                "KiCad input length ({} bytes) exceeds maximum limit ({MAX_KICAD_INPUT_BYTES} bytes)",
                input.len()
            ),
        ));
    }
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<Vec<SNode>> = Vec::new();
    let mut root: Option<SNode> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b';' || b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            if stack.len() >= MAX_SEXPR_DEPTH {
                return Err(DfError::invalid(
                    path_label,
                    format!("S-expression nesting exceeds maximum depth ({MAX_SEXPR_DEPTH})"),
                ));
            }
            if stack.is_empty() && root.is_some() {
                return Err(DfError::invalid(
                    path_label,
                    "multiple top-level S-expressions found",
                ));
            }
            stack.push(Vec::new());
            i += 1;
            continue;
        }
        if b == b')' {
            let list = stack.pop().ok_or_else(|| {
                DfError::invalid(path_label, format!("unexpected ')' at byte offset {i}"))
            })?;
            let node = SNode::List(list);
            if let Some(parent) = stack.last_mut() {
                parent.push(node);
            } else {
                root = Some(node);
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let ch = input[i..].chars().next().unwrap();
                i += ch.len_utf8();
                if ch == '\\' {
                    if i >= bytes.len() {
                        return Err(DfError::invalid(
                            path_label,
                            "unterminated escape sequence in quoted string",
                        ));
                    }
                    let esc = input[i..].chars().next().unwrap();
                    i += esc.len_utf8();
                    match esc {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        other => s.push(other),
                    }
                } else if ch == '"' {
                    closed = true;
                    break;
                } else {
                    s.push(ch);
                }
            }
            if !closed {
                return Err(DfError::invalid(
                    path_label,
                    "unterminated quoted string in S-expression",
                ));
            }
            let Some(parent) = stack.last_mut() else {
                return Err(DfError::invalid(
                    path_label,
                    "top-level quoted string outside root S-expression",
                ));
            };
            parent.push(SNode::Atom {
                text: s,
                quoted: true,
            });
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'(' | b')' | b'"')
        {
            i += 1;
        }
        let atom = input[start..i].to_string();
        let Some(parent) = stack.last_mut() else {
            return Err(DfError::invalid(
                path_label,
                format!("unexpected top-level token '{atom}'"),
            ));
        };
        parent.push(SNode::Atom {
            text: atom,
            quoted: false,
        });
    }

    if !stack.is_empty() {
        return Err(DfError::invalid(
            path_label,
            format!("unclosed '(' ({} open list(s) remaining)", stack.len()),
        ));
    }
    root.ok_or_else(|| DfError::invalid(path_label, "empty KiCad S-expression input"))
}

pub(crate) struct UnsupportedTracker {
    entries: BTreeMap<(String, String), (usize, String)>,
}

impl UnsupportedTracker {
    pub(crate) fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    fn record(&mut self, context: &str, tag: &str, node: &SNode) {
        let key = (context.to_string(), tag.to_string());
        let entry = self
            .entries
            .entry(key)
            .or_insert_with(|| (0, node.preview(80)));
        entry.0 += 1;
    }

    pub(crate) fn record_text(&mut self, context: &str, tag: &str, sample: impl Into<String>) {
        let key = (context.to_string(), tag.to_string());
        let entry = self
            .entries
            .entry(key)
            .or_insert_with(|| (0, sample.into()));
        entry.0 += 1;
    }

    pub(crate) fn into_vec(self) -> Vec<UnsupportedItem> {
        self.entries
            .into_iter()
            .map(|((context, tag), (count, sample))| UnsupportedItem {
                tag,
                context,
                count,
                sample,
            })
            .collect()
    }
}

fn find_child<'a>(items: &'a [SNode], tag: &str) -> Option<&'a [SNode]> {
    items
        .iter()
        .skip(1)
        .find(|n| n.head() == Some(tag))
        .and_then(SNode::list)
}

fn f64_at(items: &[SNode], idx: usize) -> Option<f64> {
    let v: f64 = items.get(idx)?.atom()?.parse().ok()?;
    v.is_finite().then_some(v)
}

fn i32_at(items: &[SNode], idx: usize) -> Option<i32> {
    items.get(idx)?.atom()?.parse().ok()
}

fn usize_at(items: &[SNode], idx: usize) -> Option<usize> {
    items.get(idx)?.atom()?.parse().ok()
}

fn str_at(items: &[SNode], idx: usize) -> Option<&str> {
    items.get(idx)?.atom()
}

fn parse_xy_pair(items: &[SNode]) -> Option<[f64; 2]> {
    Some([f64_at(items, 1)?, f64_at(items, 2)?])
}

fn parse_at_xyr(items: &[SNode]) -> Option<([f64; 2], f64)> {
    let x = f64_at(items, 1)?;
    let y = f64_at(items, 2)?;
    let r = f64_at(items, 3).unwrap_or(0.0);
    Some(([x, y], r))
}

fn parse_stroke_width(items: &[SNode], default_w: f64) -> f64 {
    if let Some(st) = find_child(items, "stroke") {
        if let Some(w) = find_child(st, "width").and_then(|n| f64_at(n, 1)) {
            if w > 0.0 {
                return w;
            }
        }
    }
    if let Some(w) = find_child(items, "width").and_then(|n| f64_at(n, 1)) {
        if w > 0.0 {
            return w;
        }
    }
    default_w
}

fn parse_pts(items: &[SNode]) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    for child in items.iter().skip(1) {
        if child.head() == Some("xy") {
            if let Some(list) = child.list() {
                if let Some(p) = parse_xy_pair(list) {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn kicad_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn neg_y(y: f64) -> f64 {
    let v = -y;
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

fn normalize_layer_name(raw: &str) -> Option<String> {
    let mapped = match raw.trim() {
        "F.Silkscreen" => "F.SilkS",
        "B.Silkscreen" => "B.SilkS",
        "F.Courtyard" => "F.CrtYd",
        "B.Courtyard" => "B.CrtYd",
        "*.Silkscreen" => "*.SilkS",
        other => other,
    };
    if is_valid_pad_layer(mapped) {
        Some(mapped.to_string())
    } else {
        None
    }
}

fn normalize_graphic_layer(raw: &str) -> Option<String> {
    let mapped = match raw.trim() {
        "F.Silkscreen" => "F.SilkS",
        "B.Silkscreen" => "B.SilkS",
        "F.Courtyard" => "F.CrtYd",
        "B.Courtyard" => "B.CrtYd",
        other => other,
    };
    if is_known_layer(mapped) {
        Some(mapped.to_string())
    } else {
        None
    }
}

fn deterministic_uuid(seed: &str) -> String {
    let h = df_core::sha256_str(seed);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

// ---------------------------------------------------------------------------
// 1. `.kicad_mod` importer & exporter (KiCad 5/6/7/8/9)
// ---------------------------------------------------------------------------

struct ParsedFootprintMeta {
    footprint: DocFootprint,
    version: Option<String>,
    generator: Option<String>,
    reference: Option<String>,
    value: Option<String>,
    datasheet: Option<String>,
    mpn: Option<String>,
    model3d: Option<String>,
    at_xy: [f64; 2],
    at_rot: f64,
    side: BoardSide,
    locked: bool,
    pad_nets: BTreeMap<String, String>,
    attrs: Vec<String>,
    properties: BTreeMap<String, String>,
}

fn parse_footprint_node(
    items: &[SNode],
    ctx_name: &str,
    net_names: &BTreeMap<usize, String>,
    unsupported: &mut UnsupportedTracker,
    warnings: &mut Vec<String>,
    errors: &mut Vec<DfError>,
) -> Option<ParsedFootprintMeta> {
    let head = items.first()?.atom()?;
    if head != "footprint" && head != "module" {
        errors.push(DfError::invalid(
            ctx_name,
            format!("expected '(footprint ...)' or '(module ...)', found '({head} ...)'"),
        ));
        return None;
    }
    let name = items
        .get(1)
        .and_then(SNode::atom)
        .unwrap_or("")
        .trim()
        .to_string();
    let fp_name = if name.is_empty() {
        "Unnamed_Footprint".to_string()
    } else {
        name
    };
    let fp_ctx = format!("{ctx_name}:{fp_name}");

    let mut version = None;
    let mut generator = None;
    let mut description = String::new();
    let mut tags: Vec<String> = Vec::new();
    let mut side = BoardSide::Top;
    let mut locked = false;
    let mut at_xy = [0.0, 0.0];
    let mut at_rot = 0.0;
    let mut reference = None;
    let mut value = None;
    let mut datasheet = None;
    let mut mpn = None;
    let mut model3d = None;
    let mut attrs: Vec<String> = Vec::new();
    let mut properties: BTreeMap<String, String> = BTreeMap::new();
    let mut pads: Vec<DocPad> = Vec::new();
    let mut pad_nets: BTreeMap<String, String> = BTreeMap::new();
    let mut graphics: Vec<DocFootprintGraphic> = Vec::new();

    let mut crtyd_min_x = f64::INFINITY;
    let mut crtyd_min_y = f64::INFINITY;
    let mut crtyd_max_x = f64::NEG_INFINITY;
    let mut crtyd_max_y = f64::NEG_INFINITY;
    let mut crtyd_lines: Vec<(String, [f64; 2], [f64; 2], f64)> = Vec::new();
    let mut crtyd_rects: Vec<(String, [f64; 2], [f64; 2], f64)> = Vec::new();
    let mut non_rect_crtyd_kinds: BTreeSet<&'static str> = BTreeSet::new();
    let mut rec_crtyd = |x: f64, y_up: f64| {
        crtyd_min_x = crtyd_min_x.min(x);
        crtyd_max_x = crtyd_max_x.max(x);
        crtyd_min_y = crtyd_min_y.min(y_up);
        crtyd_max_y = crtyd_max_y.max(y_up);
    };

    // First pass: grab `layer` and `at` so pad angles & bottom-side mirroring are exact.
    for child in items.iter().skip(2) {
        if let Some(sub) = child.list() {
            match sub.first().and_then(SNode::atom) {
                Some("layer") => {
                    if let Some(l) = str_at(sub, 1) {
                        if l.eq_ignore_ascii_case("B.Cu") {
                            side = BoardSide::Bottom;
                        }
                    }
                }
                Some("at") => {
                    if let Some((xy, rot)) = parse_at_xyr(sub) {
                        at_xy = xy;
                        at_rot = rot;
                    }
                }
                _ => {}
            }
        } else if child.atom() == Some("locked") {
            locked = true;
        }
    }

    let is_bottom = side == BoardSide::Bottom;
    let map_local_x = |x: f64| -> f64 {
        if is_bottom {
            neg_y(x)
        } else {
            x
        }
    };
    // In KiCad board files, pad and text rotation is absolute; subtract footprint rotation.
    let to_local_rot = |abs_deg: f64| -> f64 {
        let r = if is_bottom {
            at_rot - abs_deg
        } else {
            abs_deg - at_rot
        };
        let norm = ((r % 360.0) + 360.0) % 360.0;
        if (norm - 360.0).abs() < 1e-9 || norm.abs() < 1e-9 {
            0.0
        } else {
            norm
        }
    };

    for child in items.iter().skip(2) {
        if let Some(atom) = child.atom() {
            if atom == "locked" {
                locked = true;
            }
            continue;
        }
        let Some(sub) = child.list() else {
            continue;
        };
        let Some(tag) = sub.first().and_then(SNode::atom) else {
            continue;
        };
        match tag {
            "version" => version = str_at(sub, 1).map(str::to_string),
            "generator" | "generator_version" => {
                if tag == "generator" {
                    generator = str_at(sub, 1).map(str::to_string);
                }
            }
            "layer" | "at" | "tedit" | "tstamp" | "uuid" | "path" | "autoplace_cost90"
            | "autoplace_cost180" | "embedded_fonts" => {
                if tag == "embedded_fonts" {
                    unsupported.record(&fp_ctx, tag, child);
                }
            }
            "locked" => {
                locked = str_at(sub, 1).is_none_or(|v| !v.eq_ignore_ascii_case("no"));
            }
            "descr" => {
                if let Some(d) = str_at(sub, 1) {
                    description = d.to_string();
                }
            }
            "tags" => {
                if let Some(t) = str_at(sub, 1) {
                    tags = t.split_whitespace().map(str::to_string).collect();
                }
            }
            "attr" => {
                for node in sub.iter().skip(1) {
                    let tokens: &[&str] = match node.atom() {
                        // KiCad 5 `virtual` = neither placed nor purchased.
                        Some("virtual") => &["exclude_from_pos_files", "exclude_from_bom"],
                        Some(t) if FOOTPRINT_ATTRS.contains(&t) => &[t],
                        other => {
                            let t = other.or(node.head()).unwrap_or("");
                            unsupported.record(&fp_ctx, &format!("attr:{t}"), child);
                            continue;
                        }
                    };
                    for t in tokens {
                        if !attrs.iter().any(|a| a == t) {
                            attrs.push(t.to_string());
                        }
                    }
                }
            }
            "property" => {
                let (Some(k), Some(v)) = (str_at(sub, 1), str_at(sub, 2)) else {
                    unsupported.record(&fp_ctx, "property_malformed", child);
                    continue;
                };
                let blank = v.trim().is_empty();
                let has_field = match k {
                    "Reference" => {
                        reference = Some(v.to_string());
                        true
                    }
                    "Value" => {
                        value = Some(v.to_string());
                        true
                    }
                    "Datasheet" => {
                        if !blank && v.trim() != "~" {
                            datasheet = Some(v.to_string());
                        }
                        true
                    }
                    "MPN" | "Mpn" | "Manufacturer Part" | "Part Number" => {
                        if blank || mpn.as_deref() == Some(v) {
                            true
                        } else if mpn.is_none() {
                            mpn = Some(v.to_string());
                            true
                        } else if k == "MPN" {
                            // The canonical key wins; the alias value stays as a property.
                            if let Some(alias) = mpn.replace(v.to_string()) {
                                properties.insert("Part Number".to_string(), alias);
                            }
                            true
                        } else {
                            false
                        }
                    }
                    "Description" if description.is_empty() => {
                        description = v.to_string();
                        true
                    }
                    "Description" => blank || v == description,
                    _ => false,
                };
                if !has_field {
                    properties.insert(k.to_string(), v.to_string());
                    // The value is kept, but text shown on silkscreen would not be.
                    let on_silk = find_child(sub, "layer")
                        .and_then(|l| str_at(l, 1))
                        .and_then(normalize_graphic_layer)
                        .is_some_and(|l| l.ends_with(".SilkS"));
                    if on_silk && !blank && !node_is_hidden(sub) {
                        unsupported.record(&fp_ctx, &format!("property_text:{k}"), child);
                    }
                }
            }
            "fp_text" => {
                let (Some(kind), Some(text)) = (str_at(sub, 1), str_at(sub, 2)) else {
                    unsupported.record(&fp_ctx, "fp_text_malformed", child);
                    continue;
                };
                let slot = match kind {
                    "reference" => Some(&mut reference),
                    "value" => Some(&mut value),
                    _ => None,
                };
                if let Some(slot) = slot {
                    let kept = slot.get_or_insert_with(|| text.to_string());
                    if kept != text {
                        unsupported.record(&fp_ctx, &format!("fp_text:{kind}_duplicate"), child);
                    }
                    continue;
                }
                let layer_node = find_child(sub, "layer");
                let raw_layer = layer_node.and_then(|l| str_at(l, 1)).unwrap_or("F.SilkS");
                let Some(layer) = normalize_graphic_layer(raw_layer) else {
                    unsupported.record_text(
                        &fp_ctx,
                        &format!("layer:{raw_layer}"),
                        child.preview(80),
                    );
                    continue;
                };
                let Some((xy, rot)) = find_child(sub, "at").and_then(parse_at_xyr) else {
                    unsupported.record(&fp_ctx, "fp_text_malformed", child);
                    continue;
                };
                let effects = find_child(sub, "effects").unwrap_or(&[]);
                let font = find_child(effects, "font").unwrap_or(&[]);
                let size = find_child(font, "size")
                    .and_then(parse_xy_pair)
                    .filter(|p| p[0] > 0.0 && p[1] > 0.0)
                    .unwrap_or([1.0, 1.0]);
                let thickness = find_child(font, "thickness")
                    .and_then(|n| f64_at(n, 1))
                    .filter(|&v| v > 0.0)
                    .unwrap_or(0.15);
                // Styling that is not written back: alignment, bold/italic/face, knockout.
                let styled = find_child(effects, "justify").is_some_and(|j| {
                    j.iter()
                        .skip(1)
                        .any(|t| t.atom() != Some("mirror") || !is_back_layer(&layer))
                }) || font
                    .iter()
                    .skip(1)
                    .any(|n| !matches!(n.head(), Some("size" | "thickness")))
                    || layer_node.is_some_and(|l| l.len() > 2);
                if styled {
                    unsupported.record(&fp_ctx, "fp_text_style", child);
                }
                let mut extra = Extra::new();
                extra.insert("text".to_string(), json!(text));
                extra.insert("size".to_string(), json!(size));
                extra.insert("rot".to_string(), json!(to_local_rot(rot)));
                if node_is_hidden(sub) {
                    extra.insert("hidden".to_string(), json!(true));
                }
                graphics.push(DocFootprintGraphic {
                    kind: "text".to_string(),
                    layer: if is_bottom {
                        flip_layer_str(&layer)
                    } else {
                        layer
                    },
                    a: Some([map_local_x(xy[0]), neg_y(xy[1])]),
                    b: None,
                    center: None,
                    radius: None,
                    poly: Vec::new(),
                    width: thickness,
                    extra,
                });
            }
            "model" => {
                if let Some(p) = str_at(sub, 1) {
                    if !p.trim().is_empty() {
                        model3d = Some(p.to_string());
                    }
                }
            }
            "fp_line" | "fp_rect" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("F.SilkS");
                let Some(layer) = normalize_graphic_layer(raw_layer) else {
                    unsupported.record_text(
                        &fp_ctx,
                        &format!("layer:{raw_layer}"),
                        child.preview(80),
                    );
                    continue;
                };
                let width = parse_stroke_width(sub, 0.12);
                let (Some(a), Some(b)) = (
                    find_child(sub, "start").and_then(parse_xy_pair),
                    find_child(sub, "end").and_then(parse_xy_pair),
                ) else {
                    unsupported.record(&fp_ctx, &format!("{tag}_malformed"), child);
                    continue;
                };
                let a_up = [map_local_x(a[0]), neg_y(a[1])];
                let b_up = [map_local_x(b[0]), neg_y(b[1])];
                let g_layer = if is_bottom {
                    flip_layer_str(&layer)
                } else {
                    layer.clone()
                };
                if layer == "F.CrtYd" || layer == "B.CrtYd" {
                    rec_crtyd(a_up[0], a_up[1]);
                    rec_crtyd(b_up[0], b_up[1]);
                    if tag == "fp_rect" {
                        crtyd_rects.push((g_layer, a_up, b_up, width));
                    } else {
                        crtyd_lines.push((g_layer, a_up, b_up, width));
                    }
                    continue;
                }
                graphics.push(DocFootprintGraphic {
                    kind: if tag == "fp_rect" {
                        "rect".to_string()
                    } else {
                        "line".to_string()
                    },
                    layer: g_layer,
                    a: Some(a_up),
                    b: Some(b_up),
                    center: None,
                    radius: None,
                    poly: Vec::new(),
                    width,
                    extra: BTreeMap::new(),
                });
            }
            "fp_circle" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("F.SilkS");
                let Some(layer) = normalize_graphic_layer(raw_layer) else {
                    unsupported.record_text(
                        &fp_ctx,
                        &format!("layer:{raw_layer}"),
                        child.preview(80),
                    );
                    continue;
                };
                let width = parse_stroke_width(sub, 0.12);
                let parsed_circle =
                    find_child(sub, "center")
                        .and_then(parse_xy_pair)
                        .and_then(|cp| {
                            let r = find_child(sub, "end")
                                .and_then(parse_xy_pair)
                                .map(|ep| dist2(cp, ep))
                                .or_else(|| find_child(sub, "radius").and_then(|n| f64_at(n, 1)))?;
                            (r.is_finite() && r > 1e-6).then_some((cp, r))
                        });
                let Some((cp, r)) = parsed_circle else {
                    unsupported.record(&fp_ctx, "fp_circle_malformed", child);
                    continue;
                };
                let c_up = [map_local_x(cp[0]), neg_y(cp[1])];
                let g_layer = if is_bottom {
                    flip_layer_str(&layer)
                } else {
                    layer.clone()
                };
                if layer == "F.CrtYd" || layer == "B.CrtYd" {
                    rec_crtyd(c_up[0] - r, c_up[1] - r);
                    rec_crtyd(c_up[0] + r, c_up[1] + r);
                    non_rect_crtyd_kinds.insert("fp_circle");
                }
                graphics.push(DocFootprintGraphic {
                    kind: "circle".to_string(),
                    layer: g_layer,
                    a: None,
                    b: None,
                    center: Some(c_up),
                    radius: Some(r),
                    poly: Vec::new(),
                    width,
                    extra: BTreeMap::new(),
                });
            }
            "fp_poly" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("F.SilkS");
                let Some(layer) = normalize_graphic_layer(raw_layer) else {
                    unsupported.record_text(
                        &fp_ctx,
                        &format!("layer:{raw_layer}"),
                        child.preview(80),
                    );
                    continue;
                };
                let width = parse_stroke_width(sub, 0.12);
                let Some(pts_node) = find_child(sub, "pts") else {
                    unsupported.record(&fp_ctx, "fp_poly_malformed", child);
                    continue;
                };
                let pts: Vec<[f64; 2]> = parse_pts(pts_node)
                    .into_iter()
                    .map(|p| {
                        let u = [map_local_x(p[0]), neg_y(p[1])];
                        if layer == "F.CrtYd" || layer == "B.CrtYd" {
                            rec_crtyd(u[0], u[1]);
                        }
                        u
                    })
                    .collect();
                if pts.len() < 2 {
                    unsupported.record(&fp_ctx, "fp_poly_malformed", child);
                    continue;
                }
                if layer == "F.CrtYd" || layer == "B.CrtYd" {
                    non_rect_crtyd_kinds.insert("fp_poly");
                }
                let g_layer = if is_bottom {
                    flip_layer_str(&layer)
                } else {
                    layer
                };
                graphics.push(DocFootprintGraphic {
                    kind: "polygon".to_string(),
                    layer: g_layer,
                    a: None,
                    b: None,
                    center: None,
                    radius: None,
                    poly: pts,
                    width,
                    extra: BTreeMap::new(),
                });
            }
            "fp_arc" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("F.SilkS");
                let Some(layer) = normalize_graphic_layer(raw_layer) else {
                    unsupported.record_text(
                        &fp_ctx,
                        &format!("layer:{raw_layer}"),
                        child.preview(80),
                    );
                    continue;
                };
                let width = parse_stroke_width(sub, 0.12);
                if let (Some(st), Some(mid), Some(en)) = (
                    find_child(sub, "start"),
                    find_child(sub, "mid"),
                    find_child(sub, "end"),
                ) {
                    if let (Some(a), Some(m), Some(b)) =
                        (parse_xy_pair(st), parse_xy_pair(mid), parse_xy_pair(en))
                    {
                        let a_up = [map_local_x(a[0]), neg_y(a[1])];
                        let m_up = [map_local_x(m[0]), neg_y(m[1])];
                        let b_up = [map_local_x(b[0]), neg_y(b[1])];
                        match crate::doc::sample_arc_points(a_up, m_up, b_up, 8) {
                            Ok(sampled) => {
                                if layer == "F.CrtYd" || layer == "B.CrtYd" {
                                    for pt in &sampled {
                                        rec_crtyd(pt[0], pt[1]);
                                    }
                                    non_rect_crtyd_kinds.insert("fp_arc");
                                }
                                let g_layer = if is_bottom {
                                    flip_layer_str(&layer)
                                } else {
                                    layer
                                };
                                let mut extra = BTreeMap::new();
                                extra.insert("arc_a".to_string(), serde_json::json!(a_up));
                                extra.insert("arc_mid".to_string(), serde_json::json!(m_up));
                                extra.insert("arc_b".to_string(), serde_json::json!(b_up));
                                graphics.push(DocFootprintGraphic {
                                    kind: "polyline".to_string(),
                                    layer: g_layer,
                                    a: Some(a_up),
                                    b: Some(b_up),
                                    center: None,
                                    radius: None,
                                    poly: sampled,
                                    width,
                                    extra,
                                });
                            }
                            Err(_) => {
                                unsupported.record(&fp_ctx, "fp_arc_degenerate", child);
                            }
                        }
                    } else {
                        unsupported.record(&fp_ctx, "fp_arc_malformed", child);
                    }
                } else {
                    // KiCad 5 `(fp_arc (start cx cy) (end ex ey) (angle deg))`
                    unsupported.record(&fp_ctx, "fp_arc_legacy_angle", child);
                }
            }
            "pad" => {
                if sub.len() < 4 {
                    errors.push(DfError::invalid(
                        format!("{fp_ctx}.pad"),
                        "pad requires (pad <num> <type> <shape> ...)",
                    ));
                    continue;
                }
                let num = str_at(sub, 1).unwrap_or("").to_string();
                let kind_str = str_at(sub, 2).unwrap_or("");
                let kind = match PadKind::from_kicad_str(kind_str) {
                    Some(k) => k,
                    None if kind_str.eq_ignore_ascii_case("connect") => {
                        warnings.push(format!(
                            "{fp_ctx}: pad '{num}' type 'connect' mapped to smd"
                        ));
                        PadKind::Smd
                    }
                    None => {
                        unsupported.record(&fp_ctx, &format!("pad_type:{kind_str}"), child);
                        continue;
                    }
                };
                let shape_str = str_at(sub, 3).unwrap_or("");
                let shape = match PadShape::from_kicad_str(shape_str) {
                    Some(s) => s,
                    None => {
                        unsupported.record(&fp_ctx, &format!("pad_shape:{shape_str}"), child);
                        PadShape::Rect
                    }
                };
                let Some((pxy, prot_abs)) = find_child(sub, "at").and_then(parse_at_xyr) else {
                    errors.push(DfError::invalid(
                        format!("{fp_ctx}.pad[{num}].at"),
                        "pad missing valid (at x y [rot])",
                    ));
                    continue;
                };
                let Some(psz) = find_child(sub, "size").and_then(parse_xy_pair) else {
                    errors.push(DfError::invalid(
                        format!("{fp_ctx}.pad[{num}].size"),
                        "pad missing valid (size w h)",
                    ));
                    continue;
                };
                if psz[0] <= 0.0 || psz[1] <= 0.0 {
                    errors.push(DfError::invalid(
                        format!("{fp_ctx}.pad[{num}].size"),
                        format!("pad size must be > 0 (got {:?})", psz),
                    ));
                    continue;
                }
                let mut pad_extra = Extra::new();
                let drill_node = find_child(sub, "drill").unwrap_or(&[]);
                let is_oval = str_at(drill_node, 1) == Some("oval");
                let drill_nums: Vec<f64> = drill_node
                    .iter()
                    .skip(1)
                    .filter_map(|n| n.atom()?.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .collect();
                // Hole size [w, h]; both sides are equal for a round hole.
                let hole = drill_nums.first().map(|&dw| {
                    let dh = drill_nums.get(1).filter(|_| is_oval).unwrap_or(&dw);
                    [dw, *dh]
                });
                if is_oval {
                    // Kept and exported as a slot, but the editor and DRC treat the hole as round.
                    unsupported.record(&fp_ctx, "pad_drill_oval", child);
                    if let Some(size) = hole {
                        pad_extra.insert(EXTRA_DRILL_OVAL.to_string(), json!(size));
                    }
                }
                for dchild in drill_node.iter().skip(1).filter(|n| n.list().is_some()) {
                    let offset = dchild
                        .list()
                        .filter(|_| dchild.head() == Some("offset"))
                        .and_then(parse_xy_pair);
                    match offset {
                        Some([0.0, 0.0]) => {}
                        Some([ox, oy]) => {
                            pad_extra.insert(
                                EXTRA_DRILL_OFFSET.to_string(),
                                json!([map_local_x(ox), neg_y(oy)]),
                            );
                            warnings.push(format!(
                                "{fp_ctx}: pad '{num}' copper is offset from its hole by ({ox}, {oy}) mm; the offset is kept and applied to Gerber/KiCad export, but the editor and DRC draw the pad centred on the hole"
                            ));
                        }
                        None => {
                            let t = dchild.head().unwrap_or("");
                            unsupported.record(&fp_ctx, &format!("pad.drill.{t}"), dchild);
                        }
                    }
                }
                let roundrect_ratio = find_child(sub, "roundrect_rratio")
                    .and_then(|rr| f64_at(rr, 1))
                    .map(|v| v.clamp(0.0, 0.5));
                let mut layers = Vec::new();
                if let Some(ls) = find_child(sub, "layers") {
                    for ltok in ls.iter().skip(1) {
                        if let Some(raw_l) = ltok.atom() {
                            if let Some(norm) = normalize_layer_name(raw_l) {
                                let stored = if is_bottom {
                                    flip_layer_str(&norm)
                                } else {
                                    norm
                                };
                                if !layers.contains(&stored) {
                                    layers.push(stored);
                                }
                            } else {
                                unsupported.record_text(
                                    &fp_ctx,
                                    &format!("pad_layer:{raw_l}"),
                                    format!("pad {num}: layer {raw_l}"),
                                );
                            }
                        }
                    }
                }
                if let Some(net_node) = find_child(sub, "net") {
                    let net_name = str_at(net_node, 2)
                        .map(str::to_string)
                        .or_else(|| {
                            usize_at(net_node, 1).and_then(|id| net_names.get(&id).cloned())
                        })
                        .unwrap_or_default();
                    if !net_name.trim().is_empty() && !num.is_empty() {
                        pad_nets.insert(num.clone(), net_name);
                    }
                }
                // Keep pad-level overrides; list the ones no DetForge engine applies.
                let mut pad_attrs = serde_json::Map::new();
                for pchild in sub.iter().skip(4) {
                    let (Some(ptag), Some(plist)) = (pchild.head(), pchild.list()) else {
                        continue;
                    };
                    // KiCad 7 name of the same setting.
                    let ptag = match ptag {
                        "solder_paste_ratio" => "solder_paste_margin_ratio",
                        t => t,
                    };
                    if matches!(
                        ptag,
                        "at" | "size"
                            | "drill"
                            | "layers"
                            | "net"
                            | "roundrect_rratio"
                            | "uuid"
                            | "tstamp"
                            | "pinfunction"
                            | "pintype"
                    ) {
                        continue;
                    }
                    let mut applied = false;
                    if PAD_NUM_ATTRS.contains(&ptag) {
                        if let Some(v) = f64_at(plist, 1) {
                            pad_attrs.insert(ptag.to_string(), json!(v));
                            // Mask and paste margins shape the exported Gerber openings.
                            applied = ptag.starts_with("solder_");
                        }
                    } else if PAD_FLAG_ATTRS.contains(&ptag) {
                        let on = str_at(plist, 1) != Some("no");
                        pad_attrs.insert(ptag.to_string(), json!(on));
                        applied = !on;
                    }
                    if !applied {
                        unsupported.record(&fp_ctx, &format!("pad.{ptag}"), pchild);
                    }
                }
                if !pad_attrs.is_empty() {
                    pad_extra.insert(EXTRA_PAD_ATTRS.to_string(), Value::Object(pad_attrs));
                }

                let clean_rot = to_local_rot(prot_abs);
                let (w, h) = (psz[0], psz[1]);
                let drill = match (kind, hole) {
                    (PadKind::ThruHole, Some([dw, dh])) if dw >= w + 1e-9 || dh >= h + 1e-9 => {
                        // Shrinking the hole would hide the error and change the source design.
                        errors.push(DfError::invalid(
                            format!("{fp_ctx}.pad[{num}].drill"),
                            format!(
                                "plated hole ({dw} x {dh} mm) is larger than its pad ({w} x {h} mm); fix the pad or make it np_thru_hole in the source file"
                            ),
                        ));
                        continue;
                    }
                    (PadKind::ThruHole, Some([dw, dh])) if dw >= w - 1e-9 || dh >= h - 1e-9 => {
                        warnings.push(format!(
                            "{fp_ctx}: pad '{num}' hole ({dw} x {dh} mm) reaches the edge of its pad ({w} x {h} mm): zero annular ring, kept as in the source"
                        ));
                        Some(dw.min(dh))
                    }
                    (PadKind::ThruHole | PadKind::NpThruHole, None) => {
                        let d = (w.min(h) * 0.5).clamp(0.05, 0.30);
                        warnings.push(format!(
                            "{fp_ctx}: thru-hole pad '{num}' has no drill in the source; assumed {d:.2} mm, check it before fabrication"
                        ));
                        Some(d)
                    }
                    (_, size) => size.map(|[dw, dh]| dw.min(dh)),
                };

                pads.push(DocPad {
                    num,
                    kind,
                    shape,
                    x: map_local_x(pxy[0]),
                    y: neg_y(pxy[1]),
                    rot: clean_rot,
                    w,
                    h,
                    drill,
                    roundrect_ratio,
                    layers,
                    extra: pad_extra,
                });
            }
            other => {
                unsupported.record(&fp_ctx, other, child);
            }
        }
    }

    let has_any_crtyd =
        !crtyd_lines.is_empty() || !crtyd_rects.is_empty() || !non_rect_crtyd_kinds.is_empty();
    let is_pure_rect_crtyd = non_rect_crtyd_kinds.is_empty()
        && ((crtyd_rects.len() == 1 && crtyd_lines.is_empty())
            || (crtyd_rects.is_empty()
                && crtyd_min_x.is_finite()
                && is_axis_aligned_rect_lines(
                    &crtyd_lines,
                    crtyd_min_x,
                    crtyd_min_y,
                    crtyd_max_x,
                    crtyd_max_y,
                )));

    if has_any_crtyd && !is_pure_rect_crtyd {
        for (layer, a, b, width) in crtyd_rects {
            graphics.push(DocFootprintGraphic {
                kind: "rect".to_string(),
                layer,
                a: Some(a),
                b: Some(b),
                center: None,
                radius: None,
                poly: Vec::new(),
                width,
                extra: BTreeMap::new(),
            });
        }
        for (layer, a, b, width) in crtyd_lines {
            graphics.push(DocFootprintGraphic {
                kind: "line".to_string(),
                layer,
                a: Some(a),
                b: Some(b),
                center: None,
                radius: None,
                poly: Vec::new(),
                width,
                extra: BTreeMap::new(),
            });
        }
        if non_rect_crtyd_kinds.is_empty() {
            non_rect_crtyd_kinds.insert("non_rect_courtyard");
        }
        let kinds = non_rect_crtyd_kinds
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        warnings.push(format!(
            "{fp_ctx}: non-rectangular courtyard ({kinds}) approximated as axis-aligned bounding box in courtyard; exact geometry preserved in footprint graphics"
        ));
    }

    let courtyard =
        if crtyd_min_x.is_finite() && crtyd_max_x > crtyd_min_x && crtyd_max_y > crtyd_min_y {
            Some(DocCourtyard {
                min_x: crtyd_min_x,
                min_y: crtyd_min_y,
                max_x: crtyd_max_x,
                max_y: crtyd_max_y,
                extra: BTreeMap::new(),
            })
        } else {
            None
        };

    Some(ParsedFootprintMeta {
        footprint: DocFootprint {
            name: fp_name,
            description,
            tags,
            pads,
            courtyard,
            graphics,
            extra: BTreeMap::new(),
        },
        version,
        generator,
        reference,
        value,
        datasheet,
        mpn,
        model3d,
        at_xy,
        at_rot,
        side,
        locked,
        pad_nets,
        attrs,
        properties,
    })
}

/// KiCad `hide` flag: bare `hide`, `(hide yes)`, or either one inside `(effects ...)`.
fn node_is_hidden(items: &[SNode]) -> bool {
    let hidden = |n: &[SNode]| {
        n.iter().skip(3).any(|c| c.atom() == Some("hide"))
            || find_child(n, "hide").is_some_and(|h| str_at(h, 1) != Some("no"))
    };
    hidden(items)
        || find_child(items, "effects").is_some_and(|e| {
            e.iter().any(|c| c.atom() == Some("hide"))
                || find_child(e, "hide").is_some_and(|h| str_at(h, 1) != Some("no"))
        })
}

fn is_back_layer(layer: &str) -> bool {
    layer.starts_with("B.")
}

fn is_axis_aligned_rect_lines(
    lines: &[(String, [f64; 2], [f64; 2], f64)],
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> bool {
    const TOL: f64 = 1e-3;
    if lines.len() != 4 || max_x - min_x <= TOL || max_y - min_y <= TOL {
        return false;
    }
    let (mut top, mut bottom, mut left, mut right) = (false, false, false, false);
    for (_, a, b, _) in lines {
        let same_y = (a[1] - b[1]).abs() <= TOL;
        let same_x = (a[0] - b[0]).abs() <= TOL;
        if same_y && !same_x {
            let x0 = a[0].min(b[0]);
            let x1 = a[0].max(b[0]);
            if (x0 - min_x).abs() <= TOL && (x1 - max_x).abs() <= TOL {
                if (a[1] - min_y).abs() <= TOL {
                    bottom = true;
                } else if (a[1] - max_y).abs() <= TOL {
                    top = true;
                } else {
                    return false;
                }
            } else {
                return false;
            }
        } else if same_x && !same_y {
            let y0 = a[1].min(b[1]);
            let y1 = a[1].max(b[1]);
            if (y0 - min_y).abs() <= TOL && (y1 - max_y).abs() <= TOL {
                if (a[0] - min_x).abs() <= TOL {
                    left = true;
                } else if (a[0] - max_x).abs() <= TOL {
                    right = true;
                } else {
                    return false;
                }
            } else {
                return false;
            }
        } else {
            return false;
        }
    }
    top && bottom && left && right
}

fn flip_layer_str(layer: &str) -> String {
    if let Some(rest) = layer.strip_prefix("F.") {
        format!("B.{rest}")
    } else if let Some(rest) = layer.strip_prefix("B.") {
        format!("F.{rest}")
    } else {
        layer.to_string()
    }
}

/// Imports a standalone KiCad `.kicad_mod` file (KiCad 5 `(module ...)`, KiCad 6/7/8/9
/// `(footprint ...)`) into a [`DocFootprint`] with explicit unsupported-element reporting.
pub fn import_kicad_mod(src: &str) -> Result<ImportResult<DocFootprint>, Vec<DfError>> {
    let root = parse_sexpr(src, "kicad_mod").map_err(|e| vec![e])?;
    let items = root.list().ok_or_else(|| {
        vec![DfError::invalid(
            "kicad_mod",
            "root must be an S-expression list",
        )]
    })?;
    let mut unsupported = UnsupportedTracker::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    let empty_nets = BTreeMap::new();

    let Some(meta) = parse_footprint_node(
        items,
        "kicad_mod",
        &empty_nets,
        &mut unsupported,
        &mut warnings,
        &mut errors,
    ) else {
        return Err(if errors.is_empty() {
            vec![DfError::invalid("kicad_mod", "failed parsing footprint")]
        } else {
            errors
        });
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    if meta.footprint.pads.is_empty() {
        warnings.push("footprint contains no pads".to_string());
    }
    let mut footprint = meta.footprint;
    footprint.extra = kicad_meta_extra(meta.attrs, meta.properties);
    Ok(ImportResult {
        value: footprint,
        format_version: meta.version,
        generator: meta.generator,
        unsupported: unsupported.into_vec(),
        warnings,
    })
}

/// Exports a [`DocFootprint`] to a KiCad `.kicad_mod` file in KiCad 8/9 (`V8`) or KiCad 7 (`V7`) syntax.
pub fn export_doc_kicad_mod(
    fp: &DocFootprint,
    version: KicadVersion,
) -> Result<String, Vec<DfError>> {
    if fp.name.trim().is_empty() {
        return Err(vec![DfError::invalid(
            "footprint.name",
            "footprint name must not be empty",
        )]);
    }
    let mut out = String::new();
    let _ = writeln!(out, "(footprint {}", kicad_quote(&fp.name));
    let _ = writeln!(out, "  (version {})", version.mod_version_tag());
    let _ = writeln!(out, "  (generator \"detforge_studio\")");
    let _ = writeln!(out, "  (layer \"F.Cu\")");
    if !fp.description.is_empty() {
        let _ = writeln!(out, "  (descr {})", kicad_quote(&fp.description));
    }
    if !fp.tags.is_empty() {
        let _ = writeln!(out, "  (tags {})", kicad_quote(&fp.tags.join(" ")));
    }
    match version {
        KicadVersion::V8 => {
            let _ = writeln!(
                out,
                "  (property \"Reference\" \"REF**\" (at 0 -1.5 0) (layer \"F.SilkS\") (uuid \"{}\") (effects (font (size 1 1) (thickness 0.15))))",
                deterministic_uuid(&format!("mod:{}:ref", fp.name))
            );
            let _ = writeln!(
                out,
                "  (property \"Value\" {} (at 0 1.5 0) (layer \"F.Fab\") (uuid \"{}\") (effects (font (size 1 1) (thickness 0.15))))",
                kicad_quote(&fp.name),
                deterministic_uuid(&format!("mod:{}:val", fp.name))
            );
        }
        KicadVersion::V7 => {
            let _ = writeln!(
                out,
                "  (fp_text reference \"REF**\" (at 0 -1.5) (layer \"F.SilkS\") (effects (font (size 1 1) (thickness 0.15))))"
            );
            let _ = writeln!(
                out,
                "  (fp_text value {} (at 0 1.5) (layer \"F.Fab\") (effects (font (size 1 1) (thickness 0.15))))",
                kicad_quote(&fp.name)
            );
        }
    }
    let has_th = fp
        .pads
        .iter()
        .any(|p| matches!(p.kind, PadKind::ThruHole | PadKind::NpThruHole));
    let mut attrs = fp
        .extra
        .get(EXTRA_ATTR)
        .map(attr_tokens)
        .unwrap_or_default();
    if attrs.is_empty() {
        attrs.push(if has_th { "through_hole" } else { "smd" }.to_string());
    }
    write_attrs(&mut out, &attrs, version, "  ");
    write_extra_properties(
        &mut out,
        fp.extra.get(EXTRA_PROPERTIES),
        version,
        "F.Fab",
        &format!("mod:{}", fp.name),
        "  ",
    );

    let has_crtyd_graphic = fp
        .graphics
        .iter()
        .any(|g| g.kind != "text" && (g.layer == "F.CrtYd" || g.layer == "B.CrtYd"));
    if let Some(c) = &fp.courtyard {
        if !has_crtyd_graphic {
            let _ = writeln!(
                out,
                "  (fp_rect (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width 0.05) (type solid)) (layer \"F.CrtYd\"))",
                c.min_x,
                neg_y(c.max_y),
                c.max_x,
                neg_y(c.min_y)
            );
        }
    }
    write_fp_graphics(&mut out, &fp.graphics, false, 0.0, version, "  ");
    for p in &fp.pads {
        write_doc_pad(&mut out, p, false, 0.0, None, version, "  ");
    }
    let _ = writeln!(out, ")");
    Ok(out)
}

fn write_attrs(out: &mut String, attrs: &[String], version: KicadVersion, indent: &str) {
    let mut tokens: Vec<&str> = Vec::new();
    for a in attrs {
        // KiCad 7 has no `dnp` footprint attribute; these two carry the same consequence.
        let mapped: &[&str] = match (a.as_str(), version) {
            ("dnp", KicadVersion::V7) => &["exclude_from_pos_files", "exclude_from_bom"],
            (t, _) => &[t],
        };
        for t in mapped {
            if !tokens.contains(t) {
                tokens.push(t);
            }
        }
    }
    if !tokens.is_empty() {
        let _ = writeln!(out, "{indent}(attr {})", tokens.join(" "));
    }
}

/// Writes preserved custom properties (hidden; their values are what matters).
fn write_extra_properties(
    out: &mut String,
    properties: Option<&Value>,
    version: KicadVersion,
    layer: &str,
    uuid_seed: &str,
    indent: &str,
) {
    for (k, v) in properties.and_then(Value::as_object).into_iter().flatten() {
        let Some(v) = v.as_str() else { continue };
        if matches!(k.as_str(), "Reference" | "Value" | "MPN" | "Datasheet") {
            continue; // written from the dedicated fields
        }
        let _ = write!(
            out,
            "{indent}(property {} {}",
            kicad_quote(k),
            kicad_quote(v)
        );
        if version == KicadVersion::V8 {
            let _ = write!(
                out,
                " (at 0 0 0) (layer \"{layer}\") (hide yes) (uuid \"{}\") (effects (font (size 0.8 0.8) (thickness 0.12)))",
                deterministic_uuid(&format!("{uuid_seed}:prop:{k}"))
            );
        }
        let _ = writeln!(out, ")");
    }
}

fn write_fp_graphics(
    out: &mut String,
    graphics: &[DocFootprintGraphic],
    is_bottom: bool,
    fp_rot: f64,
    version: KicadVersion,
    indent: &str,
) {
    let mx = |x: f64| if is_bottom { neg_y(x) } else { x };
    for g in graphics {
        let layer = if is_bottom {
            flip_layer_str(&g.layer)
        } else {
            g.layer.clone()
        };
        let w = g.width.max(0.02);
        match g.kind.as_str() {
            "line" => {
                if let (Some(a), Some(b)) = (g.a, g.b) {
                    let _ = writeln!(
                        out,
                        "{indent}(fp_line (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width {w:.4}) (type solid)) (layer {}))",
                        mx(a[0]),
                        neg_y(a[1]),
                        mx(b[0]),
                        neg_y(b[1]),
                        kicad_quote(&layer)
                    );
                }
            }
            "rect" => {
                if let (Some(a), Some(b)) = (g.a, g.b) {
                    let _ = writeln!(
                        out,
                        "{indent}(fp_rect (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width {w:.4}) (type solid)) (layer {}))",
                        mx(a[0]),
                        neg_y(a[1]),
                        mx(b[0]),
                        neg_y(b[1]),
                        kicad_quote(&layer)
                    );
                }
            }
            "circle" => {
                if let (Some(c), Some(r)) = (g.center, g.radius) {
                    let cx = mx(c[0]);
                    let cy = neg_y(c[1]);
                    let _ = writeln!(
                        out,
                        "{indent}(fp_circle (center {cx:.4} {cy:.4}) (end {:.4} {cy:.4}) (stroke (width {w:.4}) (type solid)) (layer {}))",
                        cx + r,
                        kicad_quote(&layer)
                    );
                }
            }
            "text" => {
                let text = g.extra.get("text").and_then(Value::as_str);
                if let (Some(a), Some(text)) = (g.a, text) {
                    let rot = g.extra.get("rot").and_then(Value::as_f64).unwrap_or(0.0);
                    let abs_rot = if is_bottom {
                        fp_rot - rot
                    } else {
                        fp_rot + rot
                    };
                    let [sh, sw] = extra_pair(&g.extra, "size").unwrap_or([1.0, 1.0]);
                    let hide = match (graphic_is_hidden(g), version) {
                        (false, _) => "",
                        (true, KicadVersion::V8) => " (hide yes)",
                        (true, KicadVersion::V7) => " hide",
                    };
                    let justify = if is_back_layer(&layer) {
                        " (justify mirror)"
                    } else {
                        ""
                    };
                    let _ = writeln!(
                        out,
                        "{indent}(fp_text user {} (at {:.4} {:.4} {:.4}) (layer {}){hide} (effects (font (size {sh:.4} {sw:.4}) (thickness {:.4})){justify}))",
                        kicad_quote(text),
                        mx(a[0]),
                        neg_y(a[1]),
                        ((abs_rot % 360.0) + 360.0) % 360.0,
                        kicad_quote(&layer),
                        g.width
                    );
                }
            }
            "polygon" if g.poly.len() >= 2 => {
                let _ = write!(out, "{indent}(fp_poly (pts");
                for pt in &g.poly {
                    let _ = write!(out, " (xy {:.4} {:.4})", mx(pt[0]), neg_y(pt[1]));
                }
                let _ = writeln!(
                    out,
                    ") (stroke (width {w:.4}) (type solid)) (layer {}))",
                    kicad_quote(&layer)
                );
            }
            "polyline" if g.poly.len() >= 2 => {
                let arc_pt = |key: &str| -> Option<[f64; 2]> {
                    let arr = g.extra.get(key)?.as_array()?;
                    let x = arr.first()?.as_f64()?;
                    let y = arr.get(1)?.as_f64()?;
                    (x.is_finite() && y.is_finite()).then_some([x, y])
                };
                if let (Some(a), Some(m), Some(b)) =
                    (arc_pt("arc_a"), arc_pt("arc_mid"), arc_pt("arc_b"))
                {
                    let _ = writeln!(
                        out,
                        "{indent}(fp_arc (start {:.4} {:.4}) (mid {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width {w:.4}) (type solid)) (layer {}))",
                        mx(a[0]),
                        neg_y(a[1]),
                        mx(m[0]),
                        neg_y(m[1]),
                        mx(b[0]),
                        neg_y(b[1]),
                        kicad_quote(&layer)
                    );
                } else {
                    for seg in g.poly.windows(2) {
                        let _ = writeln!(
                            out,
                            "{indent}(fp_line (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width {w:.4}) (type solid)) (layer {}))",
                            mx(seg[0][0]),
                            neg_y(seg[0][1]),
                            mx(seg[1][0]),
                            neg_y(seg[1][1]),
                            kicad_quote(&layer)
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn write_doc_pad(
    out: &mut String,
    p: &DocPad,
    is_bottom: bool,
    fp_rot: f64,
    net_clause: Option<&str>,
    version: KicadVersion,
    indent: &str,
) {
    let px = if is_bottom { neg_y(p.x) } else { p.x };
    let py = neg_y(p.y);
    let abs_rot = if is_bottom {
        fp_rot - p.rot
    } else {
        fp_rot + p.rot
    };
    let norm_rot = ((abs_rot % 360.0) + 360.0) % 360.0;
    let _ = write!(
        out,
        "{indent}(pad {} {} {} (at {px:.4} {py:.4}",
        kicad_quote(&p.num),
        p.kind.as_kicad_str(),
        p.shape.as_kicad_str()
    );
    if norm_rot.abs() > 1e-6 && (norm_rot - 360.0).abs() > 1e-6 {
        let _ = write!(out, " {norm_rot:.4}");
    }
    let _ = write!(out, ") (size {:.4} {:.4})", p.w, p.h);
    let drill = p.drill.filter(|d| *d > 0.0);
    let offset = pad_drill_offset(p);
    if drill.is_some() || offset.is_some() {
        let _ = write!(out, " (drill");
        if let Some([dw, dh]) = pad_drill_oval(p) {
            let _ = write!(out, " oval {dw:.4} {dh:.4}");
        } else if let Some(d) = drill {
            let _ = write!(out, " {d:.4}");
        }
        if let Some([ox, oy]) = offset {
            let ox = if is_bottom { neg_y(ox) } else { ox };
            let _ = write!(out, " (offset {ox:.4} {:.4})", neg_y(oy));
        }
        let _ = write!(out, ")");
    }
    if let Some(rr) = p.roundrect_ratio {
        if p.shape == PadShape::RoundRect {
            let _ = write!(out, " (roundrect_rratio {rr:.4})");
        }
    }
    let default_layers: Vec<String> = match p.kind {
        PadKind::Smd => vec![
            "F.Cu".to_string(),
            "F.Paste".to_string(),
            "F.Mask".to_string(),
        ],
        PadKind::ThruHole => vec!["*.Cu".to_string(), "*.Mask".to_string()],
        PadKind::NpThruHole => vec!["*.Cu".to_string(), "*.Mask".to_string()],
    };
    let layer_slice = if p.layers.is_empty() {
        default_layers.as_slice()
    } else {
        p.layers.as_slice()
    };
    let _ = write!(out, " (layers");
    for l in layer_slice {
        let mapped = if is_bottom {
            flip_layer_str(l)
        } else {
            l.clone()
        };
        let _ = write!(out, " {}", kicad_quote(&mapped));
    }
    let _ = write!(out, ")");
    for tag in PAD_NUM_ATTRS {
        if let Some(v) = pad_attr_num(p, tag) {
            let name = match (tag, version) {
                ("solder_paste_margin_ratio", KicadVersion::V7) => "solder_paste_ratio",
                (t, _) => t,
            };
            let _ = write!(out, " ({name} {v})");
        }
    }
    for tag in PAD_FLAG_ATTRS {
        let flag = p.extra.get(EXTRA_PAD_ATTRS).and_then(|a| a.get(tag));
        match (flag.and_then(Value::as_bool), version) {
            (Some(on), KicadVersion::V8) => {
                let _ = write!(out, " ({tag} {})", if on { "yes" } else { "no" });
            }
            (Some(true), KicadVersion::V7) => {
                let _ = write!(out, " ({tag})");
            }
            _ => {}
        }
    }
    if let Some(nc) = net_clause {
        let _ = write!(out, "{nc}");
    }
    let _ = writeln!(out, ")");
}

// ---------------------------------------------------------------------------
// 2. `.kicad_pcb` importer & exporter (KiCad 5/6/7/8/9)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum RawEdge {
    Line([f64; 2], [f64; 2]),
    Arc([f64; 2], [f64; 2], [f64; 2]),
}

impl RawEdge {
    fn endpoints(&self) -> ([f64; 2], [f64; 2]) {
        match *self {
            Self::Line(a, b) => (a, b),
            Self::Arc(a, _, b) => (a, b),
        }
    }

    fn to_segment(&self, reversed: bool) -> DocOutlineSegment {
        match *self {
            Self::Line(a, b) => {
                if reversed {
                    DocOutlineSegment::line(b, a)
                } else {
                    DocOutlineSegment::line(a, b)
                }
            }
            Self::Arc(a, mid, b) => {
                if reversed {
                    DocOutlineSegment::arc(b, mid, a)
                } else {
                    DocOutlineSegment::arc(a, mid, b)
                }
            }
        }
    }
}

fn chain_edge_loops(edges: &[RawEdge]) -> (Vec<Vec<DocOutlineSegment>>, usize) {
    const TOL: f64 = 0.05;
    let mut used = vec![false; edges.len()];
    let mut loops: Vec<Vec<DocOutlineSegment>> = Vec::new();
    let mut leftover = 0usize;

    for start_idx in 0..edges.len() {
        if used[start_idx] {
            continue;
        }
        used[start_idx] = true;
        let mut chain = vec![edges[start_idx].to_segment(false)];
        let loop_start = chain[0].a;
        let mut current_end = chain[0].b;

        loop {
            if chain.len() >= 2 && dist2(current_end, loop_start) <= TOL {
                // Snap closing vertex cleanly
                if let Some(last) = chain.last_mut() {
                    last.b = loop_start;
                }
                loops.push(chain);
                break;
            }
            let mut found = None;
            for (idx, e) in edges.iter().enumerate() {
                if used[idx] {
                    continue;
                }
                let (ea, eb) = e.endpoints();
                if dist2(current_end, ea) <= TOL {
                    found = Some((idx, false));
                    break;
                }
                if dist2(current_end, eb) <= TOL {
                    found = Some((idx, true));
                    break;
                }
            }
            match found {
                Some((idx, rev)) => {
                    used[idx] = true;
                    let mut seg = edges[idx].to_segment(rev);
                    seg.a = current_end;
                    current_end = seg.b;
                    chain.push(seg);
                }
                None => {
                    leftover += chain.len();
                    break;
                }
            }
        }
    }
    (loops, leftover)
}

fn ensure_ccw_outline(
    mut segs: Vec<DocOutlineSegment>,
) -> Result<(Vec<DocOutlineSegment>, f64), String> {
    let poly = outline_segments_to_ccw_polygon(&segs, 8)?;
    let area = polygon_signed_area_mm2(&poly).abs();
    // Check raw orientation before polygonization reversal
    let mut raw_pts = Vec::with_capacity(segs.len());
    for s in &segs {
        raw_pts.push(s.a);
    }
    if polygon_signed_area_mm2(&raw_pts) < 0.0 {
        segs.reverse();
        for s in &mut segs {
            std::mem::swap(&mut s.a, &mut s.b);
        }
    }
    Ok((segs, area))
}

/// Imports a KiCad `.kicad_pcb` file (KiCad 5/6/7/8/9) into a validated [`PcbDoc`].
/// Every unsupported S-expression construct is recorded in [`ImportResult::unsupported`].
pub fn import_kicad_pcb(src: &str) -> Result<ImportResult<PcbDoc>, Vec<DfError>> {
    let root = parse_sexpr(src, "kicad_pcb").map_err(|e| vec![e])?;
    let items = root.list().ok_or_else(|| {
        vec![DfError::invalid(
            "kicad_pcb",
            "root must be an S-expression list",
        )]
    })?;
    if items.first().and_then(SNode::atom) != Some("kicad_pcb") {
        return Err(vec![DfError::invalid(
            "kicad_pcb",
            format!(
                "expected root '(kicad_pcb ...)', found '{:?}'",
                items.first().and_then(SNode::atom)
            ),
        )]);
    }

    let mut unsupported = UnsupportedTracker::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    let mut format_version = None;
    let mut generator = None;
    let mut title = String::new();
    let mut thickness_mm = 1.60_f64;
    let mut has_inner_cu = false;
    let mut net_names: BTreeMap<usize, String> = BTreeMap::new();
    let mut raw_nets: Vec<DocNet> = Vec::new();

    // First pass: header metadata, layers, nets, and Y bounding box (for KiCad Y-down -> Y-up flip).
    let mut edge_y_max = f64::NEG_INFINITY;
    let mut any_y_max = f64::NEG_INFINITY;
    let mut bump_y = |y: f64, is_edge: bool| {
        if y.is_finite() {
            any_y_max = any_y_max.max(y);
            if is_edge {
                edge_y_max = edge_y_max.max(y);
            }
        }
    };

    for child in items.iter().skip(1) {
        let Some(sub) = child.list() else {
            continue;
        };
        let Some(tag) = sub.first().and_then(SNode::atom) else {
            continue;
        };
        match tag {
            "version" => format_version = str_at(sub, 1).map(str::to_string),
            "generator" => generator = str_at(sub, 1).map(str::to_string),
            "general" => {
                if let Some(t) = find_child(sub, "thickness").and_then(|n| f64_at(n, 1)) {
                    if t > 0.0 && t <= 20.0 {
                        thickness_mm = t;
                    }
                }
            }
            "title_block" => {
                if let Some(t) = find_child(sub, "title").and_then(|n| str_at(n, 1)) {
                    if !t.trim().is_empty() {
                        title = t.trim().to_string();
                    }
                }
            }
            "layers" => {
                for lnode in sub.iter().skip(1) {
                    if let Some(lsub) = lnode.list() {
                        if let Some(lname) = str_at(lsub, 1) {
                            if lname == "In1.Cu" || lname == "In2.Cu" {
                                has_inner_cu = true;
                            } else if lname.ends_with(".Cu") && !is_copper_layer(lname) {
                                unsupported.record(
                                    "kicad_pcb.layers",
                                    &format!("copper_layer:{lname}"),
                                    lnode,
                                );
                            }
                        }
                    }
                }
            }
            "net" => {
                if let (Some(id), Some(name)) = (usize_at(sub, 1), str_at(sub, 2)) {
                    let trimmed = name.trim();
                    if id > 0 && !trimmed.is_empty() {
                        net_names.insert(id, trimmed.to_string());
                        raw_nets.push(DocNet {
                            id: format!("net-{id}"),
                            name: trimmed.to_string(),
                            class: "default".to_string(),
                            extra: BTreeMap::new(),
                        });
                    }
                }
            }
            "gr_line" | "gr_rect" | "gr_arc" | "gr_poly" => {
                let is_edge = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .is_some_and(|l| l == "Edge.Cuts");
                for k in ["start", "end", "mid", "center"] {
                    if let Some(p) = find_child(sub, k).and_then(parse_xy_pair) {
                        bump_y(p[1], is_edge);
                    }
                }
                if let Some(pts_n) = find_child(sub, "pts") {
                    for p in parse_pts(pts_n) {
                        bump_y(p[1], is_edge);
                    }
                }
            }
            "gr_circle" => {
                let is_edge = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .is_some_and(|l| l == "Edge.Cuts");
                if let Some(c) = find_child(sub, "center").and_then(parse_xy_pair) {
                    if let Some(e) = find_child(sub, "end").and_then(parse_xy_pair) {
                        let r = dist2(c, e);
                        bump_y(c[1] + r, is_edge);
                        bump_y(c[1] - r, is_edge);
                    } else {
                        bump_y(c[1], is_edge);
                    }
                }
            }
            "footprint" | "module" => {
                if let Some((xy, _)) = find_child(sub, "at").and_then(parse_at_xyr) {
                    bump_y(xy[1], false);
                }
            }
            "segment" | "arc" => {
                for k in ["start", "end", "mid"] {
                    if let Some(p) = find_child(sub, k).and_then(parse_xy_pair) {
                        bump_y(p[1], false);
                    }
                }
            }
            "via" => {
                if let Some((xy, _)) = find_child(sub, "at").and_then(parse_at_xyr) {
                    bump_y(xy[1], false);
                }
            }
            _ => {}
        }
    }

    let max_y = if edge_y_max.is_finite() {
        edge_y_max
    } else if any_y_max.is_finite() {
        any_y_max
    } else {
        40.0
    };
    let to_df = |p: [f64; 2]| -> [f64; 2] { [p[0], max_y - p[1]] };

    // Second pass: extract all entities and record unsupported ones.
    let mut edge_segments: Vec<RawEdge> = Vec::new();
    let mut closed_loops: Vec<Vec<DocOutlineSegment>> = Vec::new();
    let mut edge_circles: Vec<([f64; 2], f64)> = Vec::new();
    let mut cutouts: Vec<DocCutout> = Vec::new();
    let mut footprints: BTreeMap<String, DocFootprint> = BTreeMap::new();
    let mut parts: Vec<DocPart> = Vec::new();
    let mut tracks: Vec<DocTrack> = Vec::new();
    let mut vias: Vec<DocVia> = Vec::new();
    let mut zones: Vec<DocZone> = Vec::new();
    let mut texts: Vec<DocText> = Vec::new();
    let mut dims: Vec<DocDim> = Vec::new();
    let mut seen_refdes: BTreeSet<String> = BTreeSet::new();
    let mut vias_without_drill = 0usize;

    for child in items.iter().skip(1) {
        let Some(sub) = child.list() else {
            continue;
        };
        let Some(tag) = sub.first().and_then(SNode::atom) else {
            continue;
        };
        match tag {
            "version" | "generator" | "generator_version" | "general" | "paper" | "title_block"
            | "layers" | "net" | "host" | "uuid" => {}
            "setup" => {
                let margin = find_child(sub, "pad_to_mask_clearance").and_then(|n| f64_at(n, 1));
                if let Some(m) = margin.filter(|m| (m - DEFAULT_MASK_MARGIN_MM).abs() > 1e-9) {
                    warnings.push(format!(
                        "board-level pad_to_mask_clearance ({m} mm) is not imported; Gerber export expands the solder mask by {DEFAULT_MASK_MARGIN_MM} mm unless a pad sets its own solder_mask_margin"
                    ));
                }
            }
            "gr_line" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("");
                if raw_layer == "Edge.Cuts" {
                    if let (Some(a), Some(b)) = (
                        find_child(sub, "start").and_then(parse_xy_pair),
                        find_child(sub, "end").and_then(parse_xy_pair),
                    ) {
                        if dist2(a, b) > 1e-6 {
                            edge_segments.push(RawEdge::Line(to_df(a), to_df(b)));
                        } else {
                            unsupported.record("kicad_pcb", "gr_line_degenerate", child);
                        }
                    } else {
                        unsupported.record("kicad_pcb", "gr_line_malformed", child);
                    }
                } else {
                    unsupported.record("kicad_pcb", &format!("gr_line:{raw_layer}"), child);
                }
            }
            "gr_arc" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("");
                if raw_layer == "Edge.Cuts" {
                    if let (Some(a), Some(m), Some(b)) = (
                        find_child(sub, "start").and_then(parse_xy_pair),
                        find_child(sub, "mid").and_then(parse_xy_pair),
                        find_child(sub, "end").and_then(parse_xy_pair),
                    ) {
                        if dist2(a, b) > 1e-6 {
                            edge_segments.push(RawEdge::Arc(to_df(a), to_df(m), to_df(b)));
                        } else {
                            unsupported.record("kicad_pcb", "gr_arc_degenerate", child);
                        }
                    } else {
                        unsupported.record("kicad_pcb", "gr_arc_legacy", child);
                    }
                } else {
                    unsupported.record("kicad_pcb", &format!("gr_arc:{raw_layer}"), child);
                }
            }
            "gr_rect" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("");
                if raw_layer == "Edge.Cuts" {
                    if let (Some(a), Some(b)) = (
                        find_child(sub, "start").and_then(parse_xy_pair),
                        find_child(sub, "end").and_then(parse_xy_pair),
                    ) {
                        let p0 = to_df(a);
                        let p1 = to_df(b);
                        let x0 = p0[0].min(p1[0]);
                        let x1 = p0[0].max(p1[0]);
                        let y0 = p0[1].min(p1[1]);
                        let y1 = p0[1].max(p1[1]);
                        if x1 - x0 > 1e-6 && y1 - y0 > 1e-6 {
                            closed_loops.push(rect_outline_segments(
                                [x0, y0],
                                x1 - x0,
                                y1 - y0,
                                0.0,
                            ));
                        } else {
                            unsupported.record("kicad_pcb", "gr_rect_degenerate", child);
                        }
                    } else {
                        unsupported.record("kicad_pcb", "gr_rect_malformed", child);
                    }
                } else {
                    unsupported.record("kicad_pcb", &format!("gr_rect:{raw_layer}"), child);
                }
            }
            "gr_poly" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("");
                if raw_layer == "Edge.Cuts" {
                    if let Some(pts_n) = find_child(sub, "pts") {
                        let pts: Vec<[f64; 2]> = parse_pts(pts_n).into_iter().map(to_df).collect();
                        if pts.len() >= 3 {
                            let n = pts.len();
                            let segs: Vec<DocOutlineSegment> = (0..n)
                                .map(|i| DocOutlineSegment::line(pts[i], pts[(i + 1) % n]))
                                .collect();
                            closed_loops.push(segs);
                        } else {
                            unsupported.record("kicad_pcb", "gr_poly_malformed", child);
                        }
                    } else {
                        unsupported.record("kicad_pcb", "gr_poly_malformed", child);
                    }
                } else {
                    unsupported.record("kicad_pcb", &format!("gr_poly:{raw_layer}"), child);
                }
            }
            "gr_circle" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("");
                if raw_layer == "Edge.Cuts" {
                    if let (Some(c), Some(e)) = (
                        find_child(sub, "center").and_then(parse_xy_pair),
                        find_child(sub, "end").and_then(parse_xy_pair),
                    ) {
                        let dia = 2.0 * dist2(c, e);
                        if dia > 0.05 {
                            edge_circles.push((to_df(c), dia));
                        } else {
                            unsupported.record("kicad_pcb", "gr_circle_degenerate", child);
                        }
                    } else {
                        unsupported.record("kicad_pcb", "gr_circle_malformed", child);
                    }
                } else {
                    unsupported.record("kicad_pcb", &format!("gr_circle:{raw_layer}"), child);
                }
            }
            "gr_text" => {
                let text_val = str_at(sub, 1).unwrap_or("").to_string();
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("F.SilkS");
                let Some(layer) = normalize_graphic_layer(raw_layer) else {
                    unsupported.record("kicad_pcb", &format!("gr_text_layer:{raw_layer}"), child);
                    continue;
                };
                if let Some((xy, rot)) = find_child(sub, "at").and_then(parse_at_xyr) {
                    let (size, thickness) = find_child(sub, "effects")
                        .and_then(|eff| find_child(eff, "font"))
                        .map(|font| {
                            let s = find_child(font, "size")
                                .and_then(|n| f64_at(n, 1))
                                .filter(|&v| v > 0.0)
                                .unwrap_or(1.0);
                            let th = find_child(font, "thickness")
                                .and_then(|n| f64_at(n, 1))
                                .filter(|&v| v > 0.0)
                                .unwrap_or(0.15);
                            (s, th)
                        })
                        .unwrap_or((1.0, 0.15));
                    let p = to_df(xy);
                    texts.push(DocText {
                        id: format!("txt-{}", texts.len() + 1),
                        text: text_val,
                        layer,
                        x: p[0],
                        y: p[1],
                        size,
                        thickness,
                        rot,
                        extra: BTreeMap::new(),
                    });
                } else {
                    unsupported.record("kicad_pcb", "gr_text_malformed", child);
                }
            }
            "dimension" => {
                let raw_layer = find_child(sub, "layer")
                    .and_then(|l| str_at(l, 1))
                    .unwrap_or("F.Fab");
                let layer =
                    normalize_graphic_layer(raw_layer).unwrap_or_else(|| "F.Fab".to_string());
                let pts = find_child(sub, "pts").map(parse_pts).unwrap_or_default();
                if pts.len() >= 2 {
                    let offset = find_child(sub, "height")
                        .and_then(|n| f64_at(n, 1))
                        .unwrap_or(2.0);
                    let dim_text = find_child(sub, "gr_text")
                        .and_then(|t| str_at(t, 1))
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string);
                    dims.push(DocDim {
                        id: format!("dim-{}", dims.len() + 1),
                        layer,
                        a: to_df(pts[0]),
                        b: to_df(pts[1]),
                        offset,
                        text: dim_text,
                        extra: BTreeMap::new(),
                    });
                } else {
                    unsupported.record("kicad_pcb", "dimension_variant", child);
                }
            }
            "footprint" | "module" => {
                if let Some(meta) = parse_footprint_node(
                    sub,
                    "kicad_pcb.footprint",
                    &net_names,
                    &mut unsupported,
                    &mut warnings,
                    &mut errors,
                ) {
                    // Check if this footprint is purely a matching NPTH mounting hole already represented
                    let base_refdes = meta
                        .reference
                        .clone()
                        .filter(|r| !r.trim().is_empty())
                        .unwrap_or_else(|| format!("U{}", parts.len() + 1));
                    let mut refdes = base_refdes.clone();
                    if !seen_refdes.insert(refdes.to_ascii_lowercase()) {
                        let mut suffix = 2usize;
                        loop {
                            let cand = format!("{base_refdes}_{suffix}");
                            if seen_refdes.insert(cand.to_ascii_lowercase()) {
                                warnings.push(format!(
                                    "duplicate refdes '{base_refdes}' renamed to '{cand}'"
                                ));
                                refdes = cand;
                                break;
                            }
                            suffix += 1;
                        }
                    }

                    // Deduplicate footprint key
                    let base_fp = meta.footprint.name.clone();
                    let fp_key = if let Some(existing) = footprints.get(&base_fp) {
                        if *existing == meta.footprint {
                            base_fp
                        } else {
                            let unique = format!("{base_fp}_{refdes}");
                            footprints.insert(unique.clone(), meta.footprint);
                            unique
                        }
                    } else {
                        footprints.insert(base_fp.clone(), meta.footprint);
                        base_fp
                    };

                    let pos = to_df(meta.at_xy);
                    parts.push(DocPart {
                        id: format!("part-{}", parts.len() + 1),
                        refdes,
                        value: meta.value.unwrap_or_default(),
                        mpn: meta.mpn.unwrap_or_default(),
                        footprint_ref: fp_key,
                        x: pos[0],
                        y: pos[1],
                        rot: meta.at_rot,
                        side: meta.side,
                        locked: meta.locked,
                        model3d: meta.model3d,
                        datasheet: meta.datasheet,
                        pad_nets: meta.pad_nets,
                        pin_types: BTreeMap::new(),
                        extra: kicad_meta_extra(meta.attrs, meta.properties),
                    });
                }
            }
            "segment" => {
                let Some(a) = find_child(sub, "start").and_then(parse_xy_pair) else {
                    errors.push(DfError::invalid("kicad_pcb.segment", "missing (start x y)"));
                    continue;
                };
                let Some(b) = find_child(sub, "end").and_then(parse_xy_pair) else {
                    errors.push(DfError::invalid("kicad_pcb.segment", "missing (end x y)"));
                    continue;
                };
                let width = find_child(sub, "width")
                    .and_then(|n| f64_at(n, 1))
                    .filter(|&v| v > 0.0)
                    .unwrap_or(0.25);
                let layer = find_child(sub, "layer")
                    .and_then(|n| str_at(n, 1))
                    .unwrap_or("F.Cu");
                if !is_copper_layer(layer) {
                    unsupported.record("kicad_pcb", &format!("segment_layer:{layer}"), child);
                    continue;
                }
                if layer == "In1.Cu" || layer == "In2.Cu" {
                    has_inner_cu = true;
                }
                let net = find_child(sub, "net")
                    .and_then(|n| usize_at(n, 1))
                    .and_then(|id| net_names.get(&id).cloned())
                    .unwrap_or_default();
                tracks.push(DocTrack {
                    id: format!("trk-{}", tracks.len() + 1),
                    net,
                    layer: layer.to_string(),
                    width,
                    a: to_df(a),
                    b: to_df(b),
                    arc_mid: None,
                    extra: BTreeMap::new(),
                });
            }
            "arc" => {
                let (Some(a), Some(m), Some(b)) = (
                    find_child(sub, "start").and_then(parse_xy_pair),
                    find_child(sub, "mid").and_then(parse_xy_pair),
                    find_child(sub, "end").and_then(parse_xy_pair),
                ) else {
                    unsupported.record("kicad_pcb", "arc_malformed", child);
                    continue;
                };
                let width = find_child(sub, "width")
                    .and_then(|n| f64_at(n, 1))
                    .filter(|&v| v > 0.0)
                    .unwrap_or(0.25);
                let layer = find_child(sub, "layer")
                    .and_then(|n| str_at(n, 1))
                    .unwrap_or("F.Cu");
                if !is_copper_layer(layer) {
                    unsupported.record("kicad_pcb", &format!("arc_layer:{layer}"), child);
                    continue;
                }
                if layer == "In1.Cu" || layer == "In2.Cu" {
                    has_inner_cu = true;
                }
                let net = find_child(sub, "net")
                    .and_then(|n| usize_at(n, 1))
                    .and_then(|id| net_names.get(&id).cloned())
                    .unwrap_or_default();
                tracks.push(DocTrack {
                    id: format!("trk-{}", tracks.len() + 1),
                    net,
                    layer: layer.to_string(),
                    width,
                    a: to_df(a),
                    b: to_df(b),
                    arc_mid: Some(to_df(m)),
                    extra: BTreeMap::new(),
                });
            }
            "via" => {
                let Some((xy, _)) = find_child(sub, "at").and_then(parse_at_xyr) else {
                    errors.push(DfError::invalid("kicad_pcb.via", "missing (at x y)"));
                    continue;
                };
                let dia = find_child(sub, "size")
                    .and_then(|n| f64_at(n, 1))
                    .filter(|&v| v > 0.0)
                    .unwrap_or(0.60);
                let drill = match find_child(sub, "drill").and_then(|n| f64_at(n, 1)) {
                    Some(d) if d >= dia => {
                        errors.push(DfError::invalid(
                            "kicad_pcb.via.drill",
                            format!(
                                "via hole ({d} mm) at ({}, {}) is not smaller than its pad ({dia} mm)",
                                xy[0], xy[1]
                            ),
                        ));
                        continue;
                    }
                    Some(d) if d > 0.0 => d,
                    _ => {
                        vias_without_drill += 1;
                        (dia * 0.5).max(0.15)
                    }
                };
                let (from, to) = find_child(sub, "layers")
                    .and_then(|ls| {
                        let a = str_at(ls, 1)?;
                        let b = str_at(ls, 2)?;
                        if is_copper_layer(a) && is_copper_layer(b) && a != b {
                            Some((a.to_string(), b.to_string()))
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| ("F.Cu".to_string(), "B.Cu".to_string()));
                if from == "In1.Cu" || from == "In2.Cu" || to == "In1.Cu" || to == "In2.Cu" {
                    has_inner_cu = true;
                }
                let net = find_child(sub, "net")
                    .and_then(|n| usize_at(n, 1))
                    .and_then(|id| net_names.get(&id).cloned())
                    .unwrap_or_default();
                let p = to_df(xy);
                vias.push(DocVia {
                    id: format!("via-{}", vias.len() + 1),
                    net,
                    x: p[0],
                    y: p[1],
                    drill,
                    dia,
                    from,
                    to,
                    extra: BTreeMap::new(),
                });
            }
            "zone" => {
                let net = find_child(sub, "net_name")
                    .and_then(|n| str_at(n, 1))
                    .map(str::to_string)
                    .or_else(|| {
                        find_child(sub, "net")
                            .and_then(|n| usize_at(n, 1))
                            .and_then(|id| net_names.get(&id).cloned())
                    })
                    .unwrap_or_default();
                let mut zone_layers: Vec<String> = Vec::new();
                let mut had_layer_decl = false;
                if let Some(l) = find_child(sub, "layer").and_then(|n| str_at(n, 1)) {
                    had_layer_decl = true;
                    if is_copper_layer(l) {
                        zone_layers.push(l.to_string());
                    } else {
                        unsupported.record("kicad_pcb", &format!("zone_layer:{l}"), child);
                    }
                } else if let Some(ls) = find_child(sub, "layers") {
                    had_layer_decl = true;
                    for ltok in ls.iter().skip(1) {
                        if let Some(l) = ltok.atom() {
                            if is_copper_layer(l) {
                                zone_layers.push(l.to_string());
                            } else if l == "*.Cu" {
                                zone_layers.push("F.Cu".to_string());
                                zone_layers.push("B.Cu".to_string());
                            } else {
                                unsupported.record("kicad_pcb", &format!("zone_layer:{l}"), child);
                            }
                        }
                    }
                }
                if zone_layers.is_empty() {
                    if !had_layer_decl {
                        unsupported.record("kicad_pcb", "zone_missing_layer", child);
                    }
                    continue;
                }
                let clearance = find_child(sub, "connect_pads")
                    .and_then(|cp| find_child(cp, "clearance"))
                    .and_then(|c| f64_at(c, 1))
                    .filter(|&v| v >= 0.0)
                    .unwrap_or(0.25);
                let min_width = find_child(sub, "min_thickness")
                    .and_then(|c| f64_at(c, 1))
                    .filter(|&v| v > 0.0)
                    .unwrap_or(0.20);
                let priority = find_child(sub, "priority")
                    .and_then(|c| i32_at(c, 1))
                    .unwrap_or(0);
                let thermal_gap = find_child(sub, "fill")
                    .and_then(|f| find_child(f, "thermal_gap"))
                    .and_then(|g| f64_at(g, 1))
                    .filter(|&v| v > 0.0)
                    .unwrap_or(0.25);
                let thermal_spoke = find_child(sub, "fill")
                    .and_then(|f| find_child(f, "thermal_bridge_width"))
                    .and_then(|g| f64_at(g, 1))
                    .filter(|&v| v > 0.0)
                    .unwrap_or(0.30);
                let poly: Vec<[f64; 2]> = find_child(sub, "polygon")
                    .and_then(|p| find_child(p, "pts"))
                    .map(|pts| parse_pts(pts).into_iter().map(to_df).collect())
                    .unwrap_or_default();
                if poly.len() < 3 {
                    unsupported.record("kicad_pcb", "zone_empty_polygon", child);
                    continue;
                }
                let filled_polys: Vec<Vec<[f64; 2]>> = child
                    .children("filled_polygon")
                    .filter_map(|fp| find_child(fp, "pts"))
                    .map(|pts| parse_pts(pts).into_iter().map(to_df).collect::<Vec<_>>())
                    .filter(|p| p.len() >= 3)
                    .collect();
                let fill = (!filled_polys.is_empty()).then_some(filled_polys);

                for layer in zone_layers {
                    if layer == "In1.Cu" || layer == "In2.Cu" {
                        has_inner_cu = true;
                    }
                    zones.push(DocZone {
                        id: format!("zone-{}", zones.len() + 1),
                        net: net.clone(),
                        layer,
                        poly: poly.clone(),
                        clearance,
                        min_width,
                        thermal: DocThermal {
                            gap: thermal_gap,
                            spoke: thermal_spoke,
                            extra: BTreeMap::new(),
                        },
                        priority,
                        fill: fill.clone(),
                        extra: BTreeMap::new(),
                    });
                }
            }
            other => {
                unsupported.record("kicad_pcb", other, child);
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    if vias_without_drill > 0 {
        warnings.push(format!(
            "{vias_without_drill} via(s) have no drill in the source; assumed half the via diameter, check before fabrication"
        ));
    }

    // Resolve Edge.Cuts into closed board outline + polygon cutouts
    let (chained, leftover) = chain_edge_loops(&edge_segments);
    if leftover > 0 {
        warnings.push(format!(
            "Edge.Cuts contained {leftover} unclosed segment(s) that could not form a closed loop"
        ));
    }
    closed_loops.extend(chained);

    let mut ranked_loops: Vec<(Vec<DocOutlineSegment>, f64)> = Vec::new();
    for lp in closed_loops {
        match ensure_ccw_outline(lp) {
            Ok(valid) => ranked_loops.push(valid),
            Err(e) => warnings.push(format!("ignored invalid Edge.Cuts loop: {e}")),
        }
    }
    ranked_loops.sort_by(|a, b| b.1.total_cmp(&a.1));

    let outline = if let Some((outer, _)) = ranked_loops.first() {
        for (inner, _) in ranked_loops.iter().skip(1) {
            if let Ok(poly) = outline_segments_to_ccw_polygon(inner, 8) {
                cutouts.push(DocCutout::polygon(
                    format!("cut-{}", cutouts.len() + 1),
                    poly,
                ));
            }
        }
        for (center, dia) in edge_circles {
            cutouts.push(DocCutout::hole(
                format!("cut-{}", cutouts.len() + 1),
                center,
                dia,
                false,
            ));
        }
        outer.clone()
    } else if !edge_circles.is_empty() {
        edge_circles.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (center, dia) = edge_circles[0];
        let r = 0.5 * dia;
        for &(c, d) in edge_circles.iter().skip(1) {
            cutouts.push(DocCutout::hole(
                format!("cut-{}", cutouts.len() + 1),
                c,
                d,
                false,
            ));
        }
        vec![
            DocOutlineSegment::arc(
                [center[0] - r, center[1]],
                [center[0], center[1] - r],
                [center[0] + r, center[1]],
            ),
            DocOutlineSegment::arc(
                [center[0] + r, center[1]],
                [center[0], center[1] + r],
                [center[0] - r, center[1]],
            ),
        ]
    } else {
        warnings.push(
            "Edge.Cuts outline not found; synthesized bounding box from board contents".to_string(),
        );
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        let mut expand = |x: f64, y: f64| {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        };
        for p in &parts {
            expand(p.x, p.y);
        }
        for t in &tracks {
            expand(t.a[0], t.a[1]);
            expand(t.b[0], t.b[1]);
        }
        for v in &vias {
            expand(v.x, v.y);
        }
        if !min_x.is_finite() {
            rect_outline_segments([0.0, 0.0], 60.0, 40.0, 0.0)
        } else {
            let w = ((max_x - min_x) + 10.0).max(20.0);
            let h = ((max_y - min_y) + 10.0).max(20.0);
            rect_outline_segments([min_x - 5.0, min_y - 5.0], w, h, 0.0)
        }
    };

    // Ensure every referenced net exists in `nets`
    let mut net_set: BTreeSet<String> = raw_nets
        .iter()
        .map(|n| n.name.to_ascii_lowercase())
        .collect();
    let mut add_missing_net = |name: &str| {
        let t = name.trim();
        if !t.is_empty() && net_set.insert(t.to_ascii_lowercase()) {
            raw_nets.push(DocNet {
                id: format!("net-auto-{}", raw_nets.len() + 1),
                name: t.to_string(),
                class: "default".to_string(),
                extra: BTreeMap::new(),
            });
        }
    };
    for p in &parts {
        for n in p.pad_nets.values() {
            add_missing_net(n);
        }
    }
    for t in &tracks {
        add_missing_net(&t.net);
    }
    for v in &vias {
        add_missing_net(&v.net);
    }
    for z in &zones {
        add_missing_net(&z.net);
    }

    let mut stackup_cfg = if has_inner_cu {
        standard_4layer_fr4_stackup()
    } else {
        standard_2layer_fr4_stackup()
    };
    let cur_t = stackup_cfg.total_thickness_mm();
    if (thickness_mm - cur_t).abs() > 0.02 && cur_t > 0.0 {
        let scale = thickness_mm / cur_t;
        for l in &mut stackup_cfg.layers {
            if l.kind != LayerKind::Copper {
                l.thickness_mm = (l.thickness_mm * scale).max(0.05);
            }
        }
    }
    let stackup = DocStackup::from_stackup_config(&stackup_cfg);
    let final_thickness = stackup_cfg.total_thickness_mm();

    let doc = PcbDoc {
        schema: PCB_DOC_SCHEMA.to_string(),
        name: if title.is_empty() {
            "Imported KiCad PCB".to_string()
        } else {
            title
        },
        board: DocBoard {
            outline,
            cutouts,
            thickness_mm: final_thickness,
            stackup,
            extra: BTreeMap::new(),
        },
        rules: DocRules::default(),
        nets: raw_nets,
        parts,
        footprints,
        tracks,
        vias,
        zones,
        texts,
        dims,
        schematic: DocSchematic::default(),
        drc_waivers: Vec::new(),
        extra: BTreeMap::new(),
    };
    doc.validate()?;

    Ok(ImportResult {
        value: doc,
        format_version,
        generator,
        unsupported: unsupported.into_vec(),
        warnings,
    })
}

/// Exports a rich `detforge.pcb/v2` [`PcbDoc`] directly to a KiCad `.kicad_pcb` S-expression
/// file in KiCad 8/9 (`V8`) or KiCad 7 (`V7`) syntax, preserving real pad shapes, rotations,
/// bottom-side parts, straight and arc tracks, vias, copper zones (with fills), cutouts,
/// texts, and dimensions.
pub fn export_doc_kicad_pcb(doc: &PcbDoc, version: KicadVersion) -> Result<String, Vec<DfError>> {
    doc.validate()?;
    let outline_poly = outline_segments_to_ccw_polygon(&doc.board.outline, 16)
        .map_err(|e| vec![DfError::invalid("board.outline", e)])?;
    let mut max_y = f64::NEG_INFINITY;
    for &[_, y] in &outline_poly {
        max_y = max_y.max(y);
    }
    if !max_y.is_finite() {
        max_y = 40.0;
    }
    let to_kicad = |p: [f64; 2]| -> [f64; 2] { [p[0], max_y - p[1]] };

    let cu_names = doc.board.stackup.copper_layer_names();
    let n_cu = cu_names.len().max(2);

    // Deterministic net ID table: 0 = unconnected, 1..=N
    let mut net_ids: BTreeMap<String, usize> = BTreeMap::new();
    for n in &doc.nets {
        if !n.name.trim().is_empty() {
            net_ids.entry(n.name.clone()).or_insert(0);
        }
    }
    for (idx, slot) in net_ids.values_mut().enumerate() {
        *slot = idx + 1;
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "(kicad_pcb (version {}) (generator \"detforge_studio\")",
        version.pcb_version_tag()
    );
    let _ = writeln!(out, "  (general");
    let _ = writeln!(out, "    (thickness {:.3})", doc.board.thickness_mm);
    let _ = writeln!(out, "  )");
    let _ = writeln!(out, "  (paper \"A4\")");
    let _ = writeln!(out, "  (title_block");
    let _ = writeln!(out, "    (title {})", kicad_quote(&doc.name));
    let _ = writeln!(
        out,
        "    (comment 1 \"Generated by DetForge Studio ({} Cu layers, {})\")",
        n_cu,
        doc.board.stackup.surface_finish.replace('"', "'")
    );
    let _ = writeln!(out, "  )");

    let _ = writeln!(out, "  (layers");
    let _ = writeln!(out, "    (0 \"F.Cu\" signal)");
    if n_cu >= 4 || cu_names.iter().any(|l| l == "In1.Cu" || l == "In2.Cu") {
        let _ = writeln!(out, "    (1 \"In1.Cu\" power)");
        let _ = writeln!(out, "    (2 \"In2.Cu\" power)");
    }
    for name in &cu_names {
        let inner = name.strip_prefix("In").and_then(|r| r.strip_suffix(".Cu"));
        if let Some(n) = inner.and_then(|n| n.parse::<usize>().ok()) {
            if n > 2 {
                let _ = writeln!(out, "    ({n} \"{name}\" power)");
            }
        }
    }
    let _ = writeln!(out, "    (31 \"B.Cu\" signal)");
    let _ = writeln!(out, "    (34 \"B.Paste\" user)");
    let _ = writeln!(out, "    (35 \"F.Paste\" user)");
    let _ = writeln!(out, "    (36 \"B.SilkS\" user \"B.Silkscreen\")");
    let _ = writeln!(out, "    (37 \"F.SilkS\" user \"F.Silkscreen\")");
    let _ = writeln!(out, "    (38 \"B.Mask\" user)");
    let _ = writeln!(out, "    (39 \"F.Mask\" user)");
    let _ = writeln!(out, "    (44 \"Edge.Cuts\" user)");
    let _ = writeln!(out, "    (46 \"B.CrtYd\" user \"B.Courtyard\")");
    let _ = writeln!(out, "    (47 \"F.CrtYd\" user \"F.Courtyard\")");
    let _ = writeln!(out, "    (48 \"B.Fab\" user)");
    let _ = writeln!(out, "    (49 \"F.Fab\" user)");
    let _ = writeln!(out, "  )");

    let _ = writeln!(out, "  (setup");
    let _ = writeln!(out, "    (pad_to_mask_clearance 0.05)");
    let _ = writeln!(out, "  )");

    // Nets
    let _ = writeln!(out, "  (net 0 \"\")");
    for (name, &id) in &net_ids {
        let _ = writeln!(out, "  (net {id} {})", kicad_quote(name));
    }

    // Footprints (placed parts)
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        let [cx, cy] = to_kicad([part.x, part.y]);
        let cu_layer = if is_bottom { "B.Cu" } else { "F.Cu" };
        let silk_layer = if is_bottom { "B.SilkS" } else { "F.SilkS" };
        let fab_layer = if is_bottom { "B.Fab" } else { "F.Fab" };
        let crtyd_layer = if is_bottom { "B.CrtYd" } else { "F.CrtYd" };

        let _ = writeln!(
            out,
            "  (footprint {} (layer \"{cu_layer}\")",
            kicad_quote(&fp.name)
        );
        if part.locked {
            match version {
                KicadVersion::V8 => {
                    let _ = writeln!(out, "    (locked yes)");
                }
                KicadVersion::V7 => {
                    let _ = writeln!(out, "    (locked)");
                }
            }
        }
        if part.rot.abs() > 1e-6 {
            let _ = writeln!(out, "    (at {cx:.4} {cy:.4} {:.4})", part.rot);
        } else {
            let _ = writeln!(out, "    (at {cx:.4} {cy:.4})");
        }
        if !fp.description.is_empty() {
            let _ = writeln!(out, "    (descr {})", kicad_quote(&fp.description));
        }
        if !fp.tags.is_empty() {
            let _ = writeln!(out, "    (tags {})", kicad_quote(&fp.tags.join(" ")));
        }

        let val_str = if part.value.is_empty() {
            fp.name.as_str()
        } else {
            part.value.as_str()
        };
        let (ref_y, val_y) = if let Some(c) = &fp.courtyard {
            (neg_y(c.max_y) - 0.8, neg_y(c.min_y) + 0.8)
        } else {
            (-1.5, 1.5)
        };
        match version {
            KicadVersion::V8 => {
                let _ = writeln!(
                    out,
                    "    (property \"Reference\" {} (at 0 {ref_y:.4} 0) (layer \"{silk_layer}\") (uuid \"{}\") (effects (font (size 0.8 0.8) (thickness 0.15))))",
                    kicad_quote(&part.refdes),
                    deterministic_uuid(&format!("pcb:{}:ref", part.id))
                );
                let _ = writeln!(
                    out,
                    "    (property \"Value\" {} (at 0 {val_y:.4} 0) (layer \"{fab_layer}\") (uuid \"{}\") (effects (font (size 0.8 0.8) (thickness 0.12))))",
                    kicad_quote(val_str),
                    deterministic_uuid(&format!("pcb:{}:val", part.id))
                );
                if !part.mpn.is_empty() {
                    let _ = writeln!(
                        out,
                        "    (property \"MPN\" {} (at 0 0 0) (layer \"{fab_layer}\") (hide yes) (uuid \"{}\") (effects (font (size 0.8 0.8) (thickness 0.12))))",
                        kicad_quote(&part.mpn),
                        deterministic_uuid(&format!("pcb:{}:mpn", part.id))
                    );
                }
                if let Some(ds) = &part.datasheet {
                    if !ds.trim().is_empty() {
                        let _ = writeln!(
                            out,
                            "    (property \"Datasheet\" {} (at 0 0 0) (layer \"{fab_layer}\") (hide yes) (uuid \"{}\") (effects (font (size 0.8 0.8) (thickness 0.12))))",
                            kicad_quote(ds),
                            deterministic_uuid(&format!("pcb:{}:ds", part.id))
                        );
                    }
                }
            }
            KicadVersion::V7 => {
                let _ = writeln!(
                    out,
                    "    (fp_text reference {} (at 0 {ref_y:.4}) (layer \"{silk_layer}\") (effects (font (size 0.8 0.8) (thickness 0.15))))",
                    kicad_quote(&part.refdes)
                );
                let _ = writeln!(
                    out,
                    "    (fp_text value {} (at 0 {val_y:.4}) (layer \"{fab_layer}\") (effects (font (size 0.8 0.8) (thickness 0.12))))",
                    kicad_quote(val_str)
                );
                if !part.mpn.is_empty() {
                    let _ = writeln!(out, "    (property \"MPN\" {})", kicad_quote(&part.mpn));
                }
                if let Some(ds) = &part.datasheet {
                    if !ds.trim().is_empty() {
                        let _ = writeln!(out, "    (property \"Datasheet\" {})", kicad_quote(ds));
                    }
                }
            }
        }

        let has_crtyd_graphic = fp
            .graphics
            .iter()
            .any(|g| g.kind != "text" && (g.layer == "F.CrtYd" || g.layer == "B.CrtYd"));
        if let Some(c) = &fp.courtyard {
            if !has_crtyd_graphic {
                let (x0, x1) = if is_bottom {
                    (neg_y(c.max_x), neg_y(c.min_x))
                } else {
                    (c.min_x, c.max_x)
                };
                let _ = writeln!(
                    out,
                    "    (fp_rect (start {x0:.4} {:.4}) (end {x1:.4} {:.4}) (stroke (width 0.05) (type solid)) (layer \"{crtyd_layer}\"))",
                    neg_y(c.max_y),
                    neg_y(c.min_y)
                );
            }
        }
        write_attrs(&mut out, &effective_attrs(part, Some(fp)), version, "    ");
        write_extra_properties(
            &mut out,
            part.extra
                .get(EXTRA_PROPERTIES)
                .or_else(|| fp.extra.get(EXTRA_PROPERTIES)),
            version,
            fab_layer,
            &format!("pcb:{}", part.id),
            "    ",
        );
        write_fp_graphics(&mut out, &fp.graphics, is_bottom, part.rot, version, "    ");

        for pad in &fp.pads {
            let net_clause = match part
                .pad_nets
                .get(&pad.num)
                .and_then(|n| net_ids.get(n).map(|&id| (id, n.as_str())))
            {
                Some((id, name)) => format!(" (net {id} {})", kicad_quote(name)),
                None => " (net 0 \"\")".to_string(),
            };
            write_doc_pad(
                &mut out,
                pad,
                is_bottom,
                part.rot,
                Some(&net_clause),
                version,
                "    ",
            );
        }
        if let Some(m3d) = &part.model3d {
            if !m3d.trim().is_empty() {
                let _ = writeln!(
                    out,
                    "    (model {} (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))",
                    kicad_quote(m3d)
                );
            }
        }
        let _ = writeln!(out, "  )");
    }

    // Board outline on Edge.Cuts (preserving lines and 3-point arcs)
    for seg in &doc.board.outline {
        let a = to_kicad(seg.a);
        let b = to_kicad(seg.b);
        match seg.kind {
            OutlineSegKind::Line => {
                let _ = writeln!(
                    out,
                    "  (gr_line (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))",
                    a[0], a[1], b[0], b[1]
                );
            }
            OutlineSegKind::Arc => {
                if let Some(mid) = seg.mid {
                    let m = to_kicad(mid);
                    let _ = writeln!(
                        out,
                        "  (gr_arc (start {:.4} {:.4}) (mid {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))",
                        a[0], a[1], m[0], m[1], b[0], b[1]
                    );
                }
            }
        }
    }

    // Board cutouts on Edge.Cuts
    for cut in &doc.board.cutouts {
        match cut.kind {
            CutoutKind::Hole => {
                if let (Some(c), Some(dia)) = (cut.center, cut.dia) {
                    let kc = to_kicad(c);
                    let r = 0.5 * dia;
                    let _ = writeln!(
                        out,
                        "  (gr_circle (center {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))",
                        kc[0],
                        kc[1],
                        kc[0] + r,
                        kc[1]
                    );
                }
            }
            CutoutKind::Slot => {
                if let (Some(o), Some(w), Some(h)) = (cut.origin, cut.width, cut.height) {
                    let p0 = to_kicad(o);
                    let p1 = to_kicad([o[0] + w, o[1] + h]);
                    let _ = writeln!(
                        out,
                        "  (gr_rect (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))",
                        p0[0].min(p1[0]),
                        p0[1].min(p1[1]),
                        p0[0].max(p1[0]),
                        p0[1].max(p1[1])
                    );
                }
            }
            CutoutKind::Polygon => {
                if cut.poly.len() >= 3 {
                    let _ = write!(out, "  (gr_poly (pts");
                    for &pt in &cut.poly {
                        let kp = to_kicad(pt);
                        let _ = write!(out, " (xy {:.4} {:.4})", kp[0], kp[1]);
                    }
                    let _ = writeln!(
                        out,
                        ") (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))"
                    );
                }
            }
        }
    }

    // Tracks (straight segments and 3-point arcs)
    for tr in &doc.tracks {
        let a = to_kicad(tr.a);
        let b = to_kicad(tr.b);
        let net_id = net_ids.get(&tr.net).copied().unwrap_or(0);
        if let Some(mid) = tr.arc_mid {
            let m = to_kicad(mid);
            let _ = writeln!(
                out,
                "  (arc (start {:.4} {:.4}) (mid {:.4} {:.4}) (end {:.4} {:.4}) (width {:.4}) (layer {}) (net {net_id}))",
                a[0],
                a[1],
                m[0],
                m[1],
                b[0],
                b[1],
                tr.width.max(0.05),
                kicad_quote(&tr.layer)
            );
        } else {
            let _ = writeln!(
                out,
                "  (segment (start {:.4} {:.4}) (end {:.4} {:.4}) (width {:.4}) (layer {}) (net {net_id}))",
                a[0],
                a[1],
                b[0],
                b[1],
                tr.width.max(0.05),
                kicad_quote(&tr.layer)
            );
        }
    }

    // Vias
    for v in &doc.vias {
        let p = to_kicad([v.x, v.y]);
        let net_id = net_ids.get(&v.net).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "  (via (at {:.4} {:.4}) (size {:.4}) (drill {:.4}) (layers {} {}) (net {net_id}))",
            p[0],
            p[1],
            v.dia,
            v.drill,
            kicad_quote(&v.from),
            kicad_quote(&v.to)
        );
    }

    // Copper zones (+ optional fills)
    for z in &doc.zones {
        let net_id = net_ids.get(&z.net).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "  (zone (net {net_id}) (net_name {}) (layer {}) (priority {})",
            kicad_quote(&z.net),
            kicad_quote(&z.layer),
            z.priority
        );
        let _ = writeln!(out, "    (connect_pads (clearance {:.4}))", z.clearance);
        let _ = writeln!(out, "    (min_thickness {:.4})", z.min_width);
        // Fills are exact outlines. Without this flag KiCad reads them as stroked and grows the
        // copper by half of min_thickness, which breaks clearances and thermal gaps.
        let _ = writeln!(out, "    (filled_areas_thickness no)");
        let _ = writeln!(
            out,
            "    (fill yes (thermal_gap {:.4}) (thermal_bridge_width {:.4}))",
            z.thermal.gap, z.thermal.spoke
        );
        let _ = write!(out, "    (polygon (pts");
        for &pt in &z.poly {
            let kp = to_kicad(pt);
            let _ = write!(out, " (xy {:.4} {:.4})", kp[0], kp[1]);
        }
        let _ = writeln!(out, "))");
        if let Some(fills) = &z.fill {
            for poly in fills {
                if poly.len() < 3 {
                    continue;
                }
                let _ = write!(
                    out,
                    "    (filled_polygon (layer {}) (pts",
                    kicad_quote(&z.layer)
                );
                for &pt in poly {
                    let kp = to_kicad(pt);
                    let _ = write!(out, " (xy {:.4} {:.4})", kp[0], kp[1]);
                }
                let _ = writeln!(out, "))");
            }
        }
        let _ = writeln!(out, "  )");
    }

    // Board texts
    for t in &doc.texts {
        let p = to_kicad([t.x, t.y]);
        let _ = write!(
            out,
            "  (gr_text {} (at {:.4} {:.4}",
            kicad_quote(&t.text),
            p[0],
            p[1]
        );
        if t.rot.abs() > 1e-6 {
            let _ = write!(out, " {:.4}", t.rot);
        }
        let _ = writeln!(
            out,
            ") (layer {}) (effects (font (size {:.4} {:.4}) (thickness {:.4}))))",
            kicad_quote(&t.layer),
            t.size,
            t.size,
            t.thickness
        );
    }

    // Linear dimensions
    for d in &doc.dims {
        let a = to_kicad(d.a);
        let b = to_kicad(d.b);
        let _ = writeln!(
            out,
            "  (dimension (type aligned) (layer {}) (pts (xy {:.4} {:.4}) (xy {:.4} {:.4})) (height {:.4})",
            kicad_quote(&d.layer),
            a[0],
            a[1],
            b[0],
            b[1],
            d.offset
        );
        if let Some(txt) = &d.text {
            let _ = writeln!(
                out,
                "    (gr_text {} (at {:.4} {:.4}) (layer {}) (effects (font (size 1 1) (thickness 0.15))))",
                kicad_quote(txt),
                0.5 * (a[0] + b[0]),
                0.5 * (a[1] + b[1]),
                kicad_quote(&d.layer)
            );
        }
        let _ = writeln!(out, "  )");
    }

    let _ = writeln!(out, ")");
    Ok(out)
}

// ---------------------------------------------------------------------------
// 3. `.kicad_sym` model, importer & exporter (KiCad 6/7/8/9)
// ---------------------------------------------------------------------------

/// Pin inside a KiCad `.kicad_sym` symbol definition (symbol-local Y-up `[mm]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadSymPin {
    pub number: String,
    pub name: String,
    pub electrical: String,
    pub style: String,
    pub x: f64,
    pub y: f64,
    pub rot: f64,
    pub length: f64,
    pub hidden: bool,
}

/// Graphic primitive inside a KiCad `.kicad_sym` symbol definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadSymGraphic {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pts: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub stroke_width: f64,
    pub fill: String,
}

/// One symbol inside a `.kicad_sym` library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadSymbol {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    pub in_bom: bool,
    pub on_board: bool,
    pub properties: BTreeMap<String, String>,
    pub pins: Vec<KicadSymPin>,
    pub graphics: Vec<KicadSymGraphic>,
}

/// Parsed `.kicad_sym` symbol library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadSymbolLib {
    pub symbols: Vec<KicadSymbol>,
}

fn parse_sym_fill(sub: &[SNode]) -> String {
    find_child(sub, "fill")
        .and_then(|f| find_child(f, "type"))
        .and_then(|t| str_at(t, 1))
        .unwrap_or("none")
        .to_string()
}

fn parse_symbol_unit_child(
    child: &SNode,
    ctx: &str,
    pins: &mut Vec<KicadSymPin>,
    graphics: &mut Vec<KicadSymGraphic>,
    unsupported: &mut UnsupportedTracker,
) {
    let Some(sub) = child.list() else {
        return;
    };
    let Some(tag) = sub.first().and_then(SNode::atom) else {
        return;
    };
    match tag {
        "pin" => {
            let electrical = str_at(sub, 1).unwrap_or("passive").to_string();
            let style = str_at(sub, 2).unwrap_or("line").to_string();
            let (xy, rot) = find_child(sub, "at")
                .and_then(parse_at_xyr)
                .unwrap_or(([0.0, 0.0], 0.0));
            let length = find_child(sub, "length")
                .and_then(|n| f64_at(n, 1))
                .filter(|&v| v >= 0.0)
                .unwrap_or(2.54);
            let name = find_child(sub, "name")
                .and_then(|n| str_at(n, 1))
                .unwrap_or("")
                .to_string();
            let number = find_child(sub, "number")
                .and_then(|n| str_at(n, 1))
                .unwrap_or("")
                .to_string();
            let hidden = sub.iter().any(|n| n.atom() == Some("hide"))
                || find_child(sub, "hide").is_some_and(|h| str_at(h, 1) != Some("no"));
            pins.push(KicadSymPin {
                number,
                name,
                electrical,
                style,
                x: xy[0],
                y: xy[1],
                rot,
                length,
                hidden,
            });
        }
        "rectangle" => {
            if let (Some(a), Some(b)) = (
                find_child(sub, "start").and_then(parse_xy_pair),
                find_child(sub, "end").and_then(parse_xy_pair),
            ) {
                graphics.push(KicadSymGraphic {
                    kind: "rectangle".to_string(),
                    a: Some(a),
                    b: Some(b),
                    mid: None,
                    center: None,
                    radius: None,
                    pts: Vec::new(),
                    text: None,
                    stroke_width: parse_stroke_width(sub, 0.254),
                    fill: parse_sym_fill(sub),
                });
            } else {
                unsupported.record(ctx, "rectangle_malformed", child);
            }
        }
        "polyline" => {
            if let Some(pts_n) = find_child(sub, "pts") {
                let pts = parse_pts(pts_n);
                if pts.len() >= 2 {
                    graphics.push(KicadSymGraphic {
                        kind: "polyline".to_string(),
                        a: None,
                        b: None,
                        mid: None,
                        center: None,
                        radius: None,
                        pts,
                        text: None,
                        stroke_width: parse_stroke_width(sub, 0.254),
                        fill: parse_sym_fill(sub),
                    });
                } else {
                    unsupported.record(ctx, "polyline_malformed", child);
                }
            } else {
                unsupported.record(ctx, "polyline_malformed", child);
            }
        }
        "circle" => {
            if let (Some(c), Some(r)) = (
                find_child(sub, "center").and_then(parse_xy_pair),
                find_child(sub, "radius")
                    .and_then(|n| f64_at(n, 1))
                    .filter(|&v| v > 0.0),
            ) {
                graphics.push(KicadSymGraphic {
                    kind: "circle".to_string(),
                    a: None,
                    b: None,
                    mid: None,
                    center: Some(c),
                    radius: Some(r),
                    pts: Vec::new(),
                    text: None,
                    stroke_width: parse_stroke_width(sub, 0.254),
                    fill: parse_sym_fill(sub),
                });
            } else {
                unsupported.record(ctx, "circle_malformed", child);
            }
        }
        "arc" => {
            if let (Some(a), Some(m), Some(b)) = (
                find_child(sub, "start").and_then(parse_xy_pair),
                find_child(sub, "mid").and_then(parse_xy_pair),
                find_child(sub, "end").and_then(parse_xy_pair),
            ) {
                graphics.push(KicadSymGraphic {
                    kind: "arc".to_string(),
                    a: Some(a),
                    b: Some(b),
                    mid: Some(m),
                    center: None,
                    radius: None,
                    pts: Vec::new(),
                    text: None,
                    stroke_width: parse_stroke_width(sub, 0.254),
                    fill: parse_sym_fill(sub),
                });
            } else {
                unsupported.record(ctx, "arc_malformed", child);
            }
        }
        "text" => {
            let txt = str_at(sub, 1).unwrap_or("").to_string();
            let (xy, _) = find_child(sub, "at")
                .and_then(parse_at_xyr)
                .unwrap_or(([0.0, 0.0], 0.0));
            graphics.push(KicadSymGraphic {
                kind: "text".to_string(),
                a: Some(xy),
                b: None,
                mid: None,
                center: None,
                radius: None,
                pts: Vec::new(),
                text: Some(txt),
                stroke_width: 0.254,
                fill: "none".to_string(),
            });
        }
        "symbol" => parse_symbol_unit_children(sub, ctx, pins, graphics, unsupported),
        "unit_name" => {}
        other => unsupported.record(ctx, other, child),
    }
}

fn parse_symbol_unit_children(
    items: &[SNode],
    ctx: &str,
    pins: &mut Vec<KicadSymPin>,
    graphics: &mut Vec<KicadSymGraphic>,
    unsupported: &mut UnsupportedTracker,
) {
    for child in items.iter().skip(2) {
        parse_symbol_unit_child(child, ctx, pins, graphics, unsupported);
    }
}

fn parse_symbol_def(
    sub: &[SNode],
    ctx_prefix: &str,
    unsupported: &mut UnsupportedTracker,
) -> Option<KicadSymbol> {
    let name = str_at(sub, 1)?.to_string();
    let ctx = format!("{ctx_prefix}:{name}");
    let mut extends = None;
    let mut in_bom = true;
    let mut on_board = true;
    let mut properties = BTreeMap::new();
    let mut pins = Vec::new();
    let mut graphics = Vec::new();

    for child in sub.iter().skip(2) {
        let Some(csub) = child.list() else {
            continue;
        };
        let Some(tag) = csub.first().and_then(SNode::atom) else {
            continue;
        };
        match tag {
            "extends" => extends = str_at(csub, 1).map(str::to_string),
            "in_bom" => in_bom = str_at(csub, 1) != Some("no"),
            "on_board" => on_board = str_at(csub, 1) != Some("no"),
            "pin_numbers" | "pin_names" | "power" | "exclude_from_sim" | "embedded_fonts" => {
                if tag == "embedded_fonts" {
                    unsupported.record(&ctx, tag, child);
                }
            }
            "property" => {
                if let (Some(k), Some(v)) = (str_at(csub, 1), str_at(csub, 2)) {
                    properties.insert(k.to_string(), v.to_string());
                }
            }
            "symbol" => {
                parse_symbol_unit_children(csub, &ctx, &mut pins, &mut graphics, unsupported);
            }
            "pin" | "rectangle" | "polyline" | "circle" | "arc" | "text" => {
                parse_symbol_unit_child(child, &ctx, &mut pins, &mut graphics, unsupported);
            }
            other => unsupported.record(&ctx, other, child),
        }
    }

    Some(KicadSymbol {
        name,
        extends,
        in_bom,
        on_board,
        properties,
        pins,
        graphics,
    })
}

/// Imports a KiCad `.kicad_sym` symbol library (KiCad 6/7/8/9).
pub fn import_kicad_sym(src: &str) -> Result<ImportResult<KicadSymbolLib>, Vec<DfError>> {
    let root = parse_sexpr(src, "kicad_sym").map_err(|e| vec![e])?;
    let items = root.list().ok_or_else(|| {
        vec![DfError::invalid(
            "kicad_sym",
            "root must be an S-expression list",
        )]
    })?;
    if items.first().and_then(SNode::atom) != Some("kicad_symbol_lib") {
        return Err(vec![DfError::invalid(
            "kicad_sym",
            "expected root '(kicad_symbol_lib ...)'",
        )]);
    }

    let mut format_version = None;
    let mut generator = None;
    let mut symbols = Vec::new();
    let mut unsupported = UnsupportedTracker::new();
    let mut warnings = Vec::new();

    for child in items.iter().skip(1) {
        let Some(sub) = child.list() else {
            continue;
        };
        let Some(tag) = sub.first().and_then(SNode::atom) else {
            continue;
        };
        match tag {
            "version" => format_version = str_at(sub, 1).map(str::to_string),
            "generator" | "generator_version" => {
                if tag == "generator" {
                    generator = str_at(sub, 1).map(str::to_string);
                }
            }
            "symbol" => {
                if let Some(sym) = parse_symbol_def(sub, "kicad_sym", &mut unsupported) {
                    symbols.push(sym);
                }
            }
            other => unsupported.record("kicad_sym", other, child),
        }
    }

    if symbols.is_empty() {
        warnings.push("symbol library contains no symbols".to_string());
    }

    Ok(ImportResult {
        value: KicadSymbolLib { symbols },
        format_version,
        generator,
        unsupported: unsupported.into_vec(),
        warnings,
    })
}

fn write_kicad_symbol_node(
    out: &mut String,
    sym: &KicadSymbol,
    version: KicadVersion,
    indent: &str,
) {
    let _ = writeln!(out, "{indent}(symbol {}", kicad_quote(&sym.name));
    if let Some(ext) = &sym.extends {
        let _ = writeln!(out, "{indent}  (extends {})", kicad_quote(ext));
    }
    let _ = writeln!(
        out,
        "{indent}  (in_bom {}) (on_board {})",
        if sym.in_bom { "yes" } else { "no" },
        if sym.on_board { "yes" } else { "no" }
    );
    for (prop_idx, (k, v)) in sym.properties.iter().enumerate() {
        let py = 2.54 * (prop_idx as f64);
        match version {
            KicadVersion::V8 => {
                let _ = writeln!(
                    out,
                    "{indent}  (property {} {} (at 0 {py:.2} 0) (effects (font (size 1.27 1.27))))",
                    kicad_quote(k),
                    kicad_quote(v)
                );
            }
            KicadVersion::V7 => {
                let _ = writeln!(
                    out,
                    "{indent}  (property {} {} (id {prop_idx}) (at 0 {py:.2} 0) (effects (font (size 1.27 1.27))))",
                    kicad_quote(k),
                    kicad_quote(v)
                );
            }
        }
    }
    let base_name = sym.name.rsplit(':').next().unwrap_or(&sym.name);
    if !sym.graphics.is_empty() {
        let _ = writeln!(
            out,
            "{indent}  (symbol {}",
            kicad_quote(&format!("{base_name}_0_1"))
        );
        for g in &sym.graphics {
            match g.kind.as_str() {
                "rectangle" => {
                    if let (Some(a), Some(b)) = (g.a, g.b) {
                        let _ = writeln!(
                            out,
                            "{indent}    (rectangle (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width {:.4}) (type default)) (fill (type {})))",
                            a[0], a[1], b[0], b[1], g.stroke_width, g.fill
                        );
                    }
                }
                "polyline" => {
                    if g.pts.len() >= 2 {
                        let _ = write!(out, "{indent}    (polyline (pts");
                        for pt in &g.pts {
                            let _ = write!(out, " (xy {:.4} {:.4})", pt[0], pt[1]);
                        }
                        let _ = writeln!(
                            out,
                            ") (stroke (width {:.4}) (type default)) (fill (type {})))",
                            g.stroke_width, g.fill
                        );
                    }
                }
                "circle" => {
                    if let (Some(c), Some(r)) = (g.center, g.radius) {
                        let _ = writeln!(
                            out,
                            "{indent}    (circle (center {:.4} {:.4}) (radius {:.4}) (stroke (width {:.4}) (type default)) (fill (type {})))",
                            c[0], c[1], r, g.stroke_width, g.fill
                        );
                    }
                }
                "arc" => {
                    if let (Some(a), Some(m), Some(b)) = (g.a, g.mid, g.b) {
                        let _ = writeln!(
                            out,
                            "{indent}    (arc (start {:.4} {:.4}) (mid {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width {:.4}) (type default)) (fill (type {})))",
                            a[0], a[1], m[0], m[1], b[0], b[1], g.stroke_width, g.fill
                        );
                    }
                }
                "text" => {
                    if let (Some(a), Some(txt)) = (g.a, &g.text) {
                        let _ = writeln!(
                            out,
                            "{indent}    (text {} (at {:.4} {:.4} 0) (effects (font (size 1.27 1.27))))",
                            kicad_quote(txt),
                            a[0],
                            a[1]
                        );
                    }
                }
                _ => {}
            }
        }
        let _ = writeln!(out, "{indent}  )");
    }
    if !sym.pins.is_empty() {
        let _ = writeln!(
            out,
            "{indent}  (symbol {}",
            kicad_quote(&format!("{base_name}_1_1"))
        );
        for p in &sym.pins {
            let hide_clause = if p.hidden {
                match version {
                    KicadVersion::V8 => " (hide yes)",
                    KicadVersion::V7 => " hide",
                }
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "{indent}    (pin {} {} (at {:.4} {:.4} {:.4}) (length {:.4}){hide_clause} (name {} (effects (font (size 1.27 1.27)))) (number {} (effects (font (size 1.27 1.27)))))",
                p.electrical,
                p.style,
                p.x,
                p.y,
                p.rot,
                p.length,
                kicad_quote(&p.name),
                kicad_quote(&p.number)
            );
        }
        let _ = writeln!(out, "{indent}  )");
    }
    let _ = writeln!(out, "{indent})");
}

/// Exports a [`KicadSymbolLib`] to `.kicad_sym` text (KiCad 8/9 or KiCad 7).
pub fn export_kicad_sym(lib: &KicadSymbolLib, version: KicadVersion) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "(kicad_symbol_lib (version {}) (generator \"detforge_studio\")",
        version.sym_version_tag()
    );
    for sym in &lib.symbols {
        write_kicad_symbol_node(&mut out, sym, version, "  ");
    }
    let _ = writeln!(out, ")");
    out
}

/// Builds a [`KicadSymbolLib`] from the symbols (or placed parts) of a [`PcbDoc`] and exports it
/// as `.kicad_sym`.
pub fn export_doc_kicad_sym(doc: &PcbDoc, version: KicadVersion) -> Result<String, Vec<DfError>> {
    doc.validate()?;
    let lib = build_symbol_lib_from_doc(doc);
    Ok(export_kicad_sym(&lib, version))
}

/// Electrical type of a KiCad symbol pin. `None` for `passive`, which says nothing to ERC.
fn pin_type_from_kicad(electrical: &str) -> Option<ErcPinType> {
    Some(match electrical {
        "input" => ErcPinType::Input,
        "output" => ErcPinType::Output,
        "bidirectional" => ErcPinType::Bidirectional,
        "tri_state" => ErcPinType::TriState,
        "power_in" => ErcPinType::PowerIn,
        "power_out" => ErcPinType::PowerOut,
        "open_collector" => ErcPinType::OpenCollector,
        "no_connect" => ErcPinType::NoConnect,
        "unspecified" => ErcPinType::Unspecified,
        _ => return None,
    })
}

fn pin_type_to_kicad(pin_type: Option<ErcPinType>) -> &'static str {
    match pin_type {
        Some(ErcPinType::Input) => "input",
        Some(ErcPinType::Output) => "output",
        Some(ErcPinType::Bidirectional) => "bidirectional",
        Some(ErcPinType::TriState) => "tri_state",
        Some(ErcPinType::PowerIn) => "power_in",
        Some(ErcPinType::PowerOut) => "power_out",
        Some(ErcPinType::OpenCollector) => "open_collector",
        Some(ErcPinType::NoConnect) => "no_connect",
        Some(ErcPinType::Unspecified) => "unspecified",
        Some(ErcPinType::Passive) | None => "passive",
    }
}

/// Library name of every schematic symbol. Symbols of one kind share a name only when their pins
/// are the same.
fn symbol_lib_names(doc: &PcbDoc) -> Vec<String> {
    let same = |a: &[DocSchPin], b: &[DocSchPin]| {
        let key = |p: &DocSchPin| (p.num.clone(), p.name.clone(), p.x, p.y, p.pin_type);
        a.len() == b.len() && a.iter().zip(b).all(|(p, q)| key(p) == key(q))
    };
    let mut variants: BTreeMap<String, Vec<&[DocSchPin]>> = BTreeMap::new();
    let mut names = Vec::with_capacity(doc.schematic.symbols.len());
    for sym in &doc.schematic.symbols {
        let base = if sym.kind.trim().is_empty() {
            sym.refdes.clone()
        } else {
            format!("{}_{}", sym.kind, sym.pins.len())
        };
        let known = variants.entry(base.clone()).or_default();
        let n = known
            .iter()
            .position(|v| same(v, &sym.pins))
            .unwrap_or_else(|| {
                known.push(&sym.pins);
                known.len() - 1
            });
        names.push(match n {
            0 => base,
            n => format!("{base}_v{}", n + 1),
        });
    }
    names
}

fn build_symbol_lib_from_doc(doc: &PcbDoc) -> KicadSymbolLib {
    let mut symbols: Vec<KicadSymbol> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    if !doc.schematic.symbols.is_empty() {
        for (sym, lib_name) in doc.schematic.symbols.iter().zip(symbol_lib_names(doc)) {
            if !seen.insert(lib_name.clone()) {
                continue;
            }
            let mut properties = BTreeMap::new();
            properties.insert(
                "Reference".to_string(),
                sym.refdes
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect::<String>()
                    .if_empty_then("U"),
            );
            properties.insert(
                "Value".to_string(),
                if sym.value.is_empty() {
                    lib_name.clone()
                } else {
                    sym.value.clone()
                },
            );
            properties.insert("Footprint".to_string(), sym.footprint_ref.clone());
            properties.insert("Datasheet".to_string(), "~".to_string());

            let pins: Vec<KicadSymPin> = sym
                .pins
                .iter()
                .map(|p| KicadSymPin {
                    number: p.num.clone(),
                    name: if p.name.is_empty() {
                        p.num.clone()
                    } else {
                        p.name.clone()
                    },
                    electrical: pin_type_to_kicad(p.pin_type).to_string(),
                    style: "line".to_string(),
                    x: p.x,
                    y: neg_y(p.y),
                    rot: if p.x < 0.0 { 0.0 } else { 180.0 },
                    length: 2.54,
                    hidden: false,
                })
                .collect();
            // The body covers all pin rows (symbol library coordinates are Y-up)
            let rows = sym.pins.iter().map(|p| neg_y(p.y));
            let top = rows.clone().fold(1.27, f64::max) + 1.27;
            let bottom = rows.fold(-1.27, f64::min) - 1.27;
            let graphics = vec![KicadSymGraphic {
                kind: "rectangle".to_string(),
                a: Some([-2.54, bottom]),
                b: Some([2.54, top]),
                mid: None,
                center: None,
                radius: None,
                pts: Vec::new(),
                text: None,
                stroke_width: 0.254,
                fill: "background".to_string(),
            }];
            symbols.push(KicadSymbol {
                name: lib_name,
                extends: None,
                in_bom: true,
                on_board: true,
                properties,
                pins,
                graphics,
            });
        }
    } else {
        for part in &doc.parts {
            let lib_name = if part.footprint_ref.trim().is_empty() {
                part.refdes.clone()
            } else {
                part.footprint_ref.clone()
            };
            if !seen.insert(lib_name.clone()) {
                continue;
            }
            let mut properties = BTreeMap::new();
            properties.insert(
                "Reference".to_string(),
                part.refdes
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect::<String>()
                    .if_empty_then("U"),
            );
            properties.insert(
                "Value".to_string(),
                if part.value.is_empty() {
                    lib_name.clone()
                } else {
                    part.value.clone()
                },
            );
            properties.insert("Footprint".to_string(), part.footprint_ref.clone());
            properties.insert(
                "Datasheet".to_string(),
                part.datasheet.clone().unwrap_or_else(|| "~".to_string()),
            );
            if !part.mpn.is_empty() {
                properties.insert("MPN".to_string(), part.mpn.clone());
            }
            let mut pins = Vec::new();
            if let Some(fp) = doc.footprints.get(&part.footprint_ref) {
                for (i, pad) in fp
                    .pads
                    .iter()
                    .filter(|p| p.kind != PadKind::NpThruHole && !p.num.trim().is_empty())
                    .enumerate()
                {
                    let left = i % 2 == 0;
                    let row = (i / 2) as f64;
                    pins.push(KicadSymPin {
                        number: pad.num.clone(),
                        name: pad.num.clone(),
                        electrical: "passive".to_string(),
                        style: "line".to_string(),
                        x: if left { -5.08 } else { 5.08 },
                        y: row * 2.54,
                        rot: if left { 0.0 } else { 180.0 },
                        length: 2.54,
                        hidden: false,
                    });
                }
            }
            let height = ((pins.len().div_ceil(2)) as f64 * 2.54).max(2.54);
            let graphics = vec![KicadSymGraphic {
                kind: "rectangle".to_string(),
                a: Some([-2.54, -1.27]),
                b: Some([2.54, height]),
                mid: None,
                center: None,
                radius: None,
                pts: Vec::new(),
                text: None,
                stroke_width: 0.254,
                fill: "background".to_string(),
            }];
            symbols.push(KicadSymbol {
                name: lib_name,
                extends: None,
                in_bom: true,
                on_board: true,
                properties,
                pins,
                graphics,
            });
        }
    }

    KicadSymbolLib { symbols }
}

trait StrExt {
    fn if_empty_then(self, fallback: &str) -> String;
}

impl StrExt for String {
    fn if_empty_then(self, fallback: &str) -> String {
        if self.trim().is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

// ---------------------------------------------------------------------------
// 4. `.kicad_sch` importer & exporter (KiCad 6/7/8/9)
// ---------------------------------------------------------------------------

/// Imports a KiCad `.kicad_sch` schematic file (KiCad 6/7/8/9) into a [`DocSchematic`],
/// resolving `lib_symbols` pin geometry and wire/label connectivity while listing every
/// unsupported construct in [`ImportResult::unsupported`].
pub fn import_kicad_sch(src: &str) -> Result<ImportResult<DocSchematic>, Vec<DfError>> {
    let root = parse_sexpr(src, "kicad_sch").map_err(|e| vec![e])?;
    let items = root.list().ok_or_else(|| {
        vec![DfError::invalid(
            "kicad_sch",
            "root must be an S-expression list",
        )]
    })?;
    if items.first().and_then(SNode::atom) != Some("kicad_sch") {
        return Err(vec![DfError::invalid(
            "kicad_sch",
            "expected root '(kicad_sch ...)'",
        )]);
    }

    let mut format_version = None;
    let mut generator = None;
    let mut unsupported = UnsupportedTracker::new();
    let mut warnings = Vec::new();
    let mut lib_symbols: BTreeMap<String, KicadSymbol> = BTreeMap::new();
    let mut symbols: Vec<DocSchSymbol> = Vec::new();
    let mut wires: Vec<DocSchWire> = Vec::new();
    let mut labels: Vec<DocSchLabel> = Vec::new();

    // First pass: parse lib_symbols and header
    for child in items.iter().skip(1) {
        let Some(sub) = child.list() else {
            continue;
        };
        match sub.first().and_then(SNode::atom) {
            Some("version") => format_version = str_at(sub, 1).map(str::to_string),
            Some("generator") => generator = str_at(sub, 1).map(str::to_string),
            Some("lib_symbols") => {
                for sym_node in sub.iter().skip(1) {
                    if sym_node.head() == Some("symbol") {
                        if let Some(ssub) = sym_node.list() {
                            if let Some(sym) =
                                parse_symbol_def(ssub, "kicad_sch.lib_symbols", &mut unsupported)
                            {
                                lib_symbols.insert(sym.name.clone(), sym);
                            }
                        }
                    } else if let Some(tag) = sym_node.head() {
                        unsupported.record("kicad_sch.lib_symbols", tag, sym_node);
                    }
                }
            }
            _ => {}
        }
    }

    // Second pass: placed symbols, wires, labels, junctions
    for child in items.iter().skip(1) {
        let Some(sub) = child.list() else {
            continue;
        };
        let Some(tag) = sub.first().and_then(SNode::atom) else {
            continue;
        };
        match tag {
            "version" | "generator" | "generator_version" | "uuid" | "paper" | "title_block"
            | "lib_symbols" | "sheet_instances" | "symbol_instances" | "junction"
            | "no_connect" => {}
            "symbol" => {
                let lib_id = find_child(sub, "lib_id")
                    .and_then(|n| str_at(n, 1))
                    .unwrap_or("")
                    .to_string();
                let (xy, rot) = find_child(sub, "at")
                    .and_then(parse_at_xyr)
                    .unwrap_or(([0.0, 0.0], 0.0));
                let mut refdes = String::new();
                let mut value = String::new();
                let mut footprint_ref = String::new();
                let mut placed_pin_nums: Vec<String> = Vec::new();

                for prop in child.children("property") {
                    if let (Some(k), Some(v)) = (str_at(prop, 1), str_at(prop, 2)) {
                        match k {
                            "Reference" => refdes = v.to_string(),
                            "Value" => value = v.to_string(),
                            "Footprint" => footprint_ref = v.to_string(),
                            _ => {}
                        }
                    }
                }
                for pin in child.children("pin") {
                    if let Some(num) = str_at(pin, 1) {
                        placed_pin_nums.push(num.to_string());
                    }
                }
                if refdes.is_empty() {
                    refdes = format!("SYM{}", symbols.len() + 1);
                }

                if let Some(node) = sub.iter().find(|n| n.head() == Some("mirror")) {
                    unsupported.record("kicad_sch.symbol", "mirror", node);
                    warnings.push(format!(
                        "symbol '{refdes}' is mirrored; it is read unmirrored, so check its nets"
                    ));
                }

                // Resolve pin geometry from lib_symbols (fall back to placed pin list)
                let pins = if let Some(def) = lib_symbols.get(&lib_id) {
                    def.pins
                        .iter()
                        .map(|p| DocSchPin {
                            num: p.number.clone(),
                            name: p.name.clone(),
                            x: p.x,
                            y: neg_y(p.y), // KiCad symbol Y-up -> schematic sheet Y-down
                            net: String::new(),
                            pin_type: pin_type_from_kicad(&p.electrical),
                            extra: BTreeMap::new(),
                        })
                        .collect()
                } else {
                    if !lib_id.is_empty() {
                        warnings.push(format!(
                            "symbol '{refdes}' references lib_id '{lib_id}' not found in lib_symbols"
                        ));
                    }
                    placed_pin_nums
                        .into_iter()
                        .enumerate()
                        .map(|(i, num)| DocSchPin {
                            num: num.clone(),
                            name: num,
                            x: if i % 2 == 0 { -2.54 } else { 2.54 },
                            y: (i / 2) as f64 * 2.54,
                            net: String::new(),
                            pin_type: None,
                            extra: BTreeMap::new(),
                        })
                        .collect()
                };

                symbols.push(DocSchSymbol {
                    id: format!("sym-{}", symbols.len() + 1),
                    refdes,
                    value,
                    kind: lib_id,
                    footprint_ref,
                    x: xy[0],
                    y: xy[1],
                    rot,
                    pins,
                    extra: BTreeMap::new(),
                });
            }
            "wire" => {
                if let Some(pts_n) = find_child(sub, "pts") {
                    let pts = parse_pts(pts_n);
                    if pts.len() >= 2 {
                        for seg in pts.windows(2) {
                            wires.push(DocSchWire {
                                id: format!("wire-{}", wires.len() + 1),
                                net: String::new(),
                                a: seg[0],
                                b: seg[1],
                                extra: BTreeMap::new(),
                            });
                        }
                    } else {
                        unsupported.record("kicad_sch", "wire_malformed", child);
                    }
                } else {
                    unsupported.record("kicad_sch", "wire_malformed", child);
                }
            }
            "label" | "global_label" | "hierarchical_label" => {
                let text = str_at(sub, 1).unwrap_or("").to_string();
                let (xy, rot) = find_child(sub, "at")
                    .and_then(parse_at_xyr)
                    .unwrap_or(([0.0, 0.0], 0.0));
                if !text.trim().is_empty() {
                    labels.push(DocSchLabel {
                        id: format!("lbl-{}", labels.len() + 1),
                        text,
                        x: xy[0],
                        y: xy[1],
                        rot,
                        extra: BTreeMap::new(),
                    });
                } else {
                    unsupported.record("kicad_sch", &format!("{tag}_empty"), child);
                }
            }
            other => unsupported.record("kicad_sch", other, child),
        }
    }

    power_symbols_to_labels(&mut symbols, &mut labels, &mut unsupported);
    let mut schematic = DocSchematic {
        symbols,
        wires,
        labels,
        extra: BTreeMap::new(),
    };
    write_schematic_nets(&mut schematic);

    Ok(ImportResult {
        value: schematic,
        format_version,
        generator,
        unsupported: unsupported.into_vec(),
        warnings,
    })
}

/// KiCad power symbols become power labels: their value names the net at the pin. `PWR_FLAG` names
/// no net and is reported as unsupported.
fn power_symbols_to_labels(
    symbols: &mut Vec<DocSchSymbol>,
    labels: &mut Vec<DocSchLabel>,
    unsupported: &mut UnsupportedTracker,
) {
    symbols.retain(|sym| {
        if sym.refdes.starts_with("#FLG") {
            let shown = SNode::Atom {
                text: format!("{} {}", sym.refdes, sym.value),
                quoted: true,
            };
            unsupported.record("kicad_sch.symbol", "power_flag", &shown);
            return false;
        }
        if !sym.refdes.starts_with("#PWR") || sym.value.trim().is_empty() {
            return true;
        }
        let style = if sym.value.to_ascii_uppercase().contains("GND") {
            "gnd"
        } else {
            "supply"
        };
        for pin in &sym.pins {
            let at = sch_pin_position(sym, pin);
            labels.push(DocSchLabel {
                id: format!("lbl-{}", labels.len() + 1),
                text: sym.value.clone(),
                x: at[0],
                y: at[1],
                rot: 0.0,
                extra: BTreeMap::from([(SCH_POWER_KEY.to_string(), json!(style))]),
            });
        }
        false
    });
}

type WirePiece = ([f64; 2], [f64; 2], String);

/// Wire pieces between the points where another wire, a pin or a label touches the wire, and those
/// points. KiCad connects wires only at their ends or at a junction.
fn split_wires(sch: &DocSchematic) -> (Vec<WirePiece>, Vec<[f64; 2]>) {
    let by_xy = |a: &[f64; 2], b: &[f64; 2]| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]));
    let mut points: Vec<[f64; 2]> = sch.wires.iter().flat_map(|w| [w.a, w.b]).collect();
    for sym in &sch.symbols {
        points.extend(sym.pins.iter().map(|p| sch_pin_position(sym, p)));
    }
    points.extend(sch.labels.iter().map(|l| [l.x, l.y]));
    points.sort_by(by_xy);
    points.dedup();

    let mut pieces = Vec::new();
    let mut junctions: Vec<[f64; 2]> = Vec::new();
    for w in &sch.wires {
        let d = [w.b[0] - w.a[0], w.b[1] - w.a[1]];
        let len = d[0].hypot(d[1]).max(1e-9);
        let lo = w.a[0].min(w.b[0]) - TOUCH_TOL;
        let hi = w.a[0].max(w.b[0]) + TOUCH_TOL;
        let start = points.partition_point(|p| p[0] < lo);
        let mut cuts: Vec<(f64, [f64; 2])> = Vec::new();
        for p in points[start..].iter().take_while(|p| p[0] <= hi) {
            let r = [p[0] - w.a[0], p[1] - w.a[1]];
            let along = (r[0] * d[0] + r[1] * d[1]) / len;
            let off = (r[0] * d[1] - r[1] * d[0]).abs() / len;
            if off <= TOUCH_TOL && along > TOUCH_TOL && along < len - TOUCH_TOL {
                cuts.push((along, *p));
            }
        }
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut from = w.a;
        for (n, (_, p)) in cuts.into_iter().enumerate() {
            pieces.push((from, p, format!("{}:{n}", w.id)));
            junctions.push(p);
            from = p;
        }
        pieces.push((from, w.b, w.id.clone()));
    }
    junctions.sort_by(by_xy);
    junctions.dedup();
    (pieces, junctions)
}

/// Exports a [`PcbDoc`]'s schematic (or synthesized symbol view of `parts`) to a KiCad `.kicad_sch`
/// file in KiCad 8/9 (`V8`) or KiCad 7 (`V7`) syntax.
pub fn export_doc_kicad_sch(doc: &PcbDoc, version: KicadVersion) -> Result<String, Vec<DfError>> {
    doc.validate()?;
    let sym_lib = build_symbol_lib_from_doc(doc);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "(kicad_sch (version {}) (generator \"detforge_studio\")",
        version.sch_version_tag()
    );
    let _ = writeln!(
        out,
        "  (uuid \"{}\")",
        deterministic_uuid(&format!("sch:{}", doc.name))
    );
    let _ = writeln!(out, "  (paper \"A4\")");
    let _ = writeln!(out, "  (title_block");
    let _ = writeln!(out, "    (title {})", kicad_quote(&doc.name));
    let _ = writeln!(out, "  )");

    let _ = writeln!(out, "  (lib_symbols");
    for sym in &sym_lib.symbols {
        write_kicad_symbol_node(&mut out, sym, version, "    ");
    }
    let _ = writeln!(out, "  )");

    if !doc.schematic.symbols.is_empty() {
        for (sym, lib_id) in doc.schematic.symbols.iter().zip(symbol_lib_names(doc)) {
            let _ = writeln!(
                out,
                "  (symbol (lib_id {}) (at {:.4} {:.4} {:.4}) (unit 1) (in_bom yes) (on_board yes) (uuid \"{}\")",
                kicad_quote(&lib_id),
                sym.x,
                sym.y,
                sym.rot,
                deterministic_uuid(&format!("sch:sym:{}", sym.id))
            );
            let _ = writeln!(
                out,
                "    (property \"Reference\" {} (at {:.4} {:.4} 0) (effects (font (size 1.27 1.27))))",
                kicad_quote(&sym.refdes),
                sym.x,
                sym.y - 2.54
            );
            let _ = writeln!(
                out,
                "    (property \"Value\" {} (at {:.4} {:.4} 0) (effects (font (size 1.27 1.27))))",
                kicad_quote(if sym.value.is_empty() {
                    &sym.refdes
                } else {
                    &sym.value
                }),
                sym.x,
                sym.y + 2.54
            );
            let _ = writeln!(
                out,
                "    (property \"Footprint\" {} (at {:.4} {:.4} 0) (effects (font (size 1.27 1.27)) (hide yes)))",
                kicad_quote(&sym.footprint_ref),
                sym.x,
                sym.y
            );
            for p in &sym.pins {
                let _ = writeln!(
                    out,
                    "    (pin {} (uuid \"{}\"))",
                    kicad_quote(&p.num),
                    deterministic_uuid(&format!("sch:pin:{}:{}", sym.id, p.num))
                );
            }
            let _ = writeln!(out, "  )");
        }
        let (pieces, junctions) = split_wires(&doc.schematic);
        for (a, b, id) in pieces {
            let _ = writeln!(
                out,
                "  (wire (pts (xy {:.4} {:.4}) (xy {:.4} {:.4})) (stroke (width 0) (type default)) (uuid \"{}\"))",
                a[0],
                a[1],
                b[0],
                b[1],
                deterministic_uuid(&format!("sch:wire:{id}"))
            );
        }
        for p in junctions {
            let at = format!("{:.4} {:.4}", p[0], p[1]);
            let _ = writeln!(
                out,
                "  (junction (at {at}) (diameter 0) (color 0 0 0 0) (uuid \"{}\"))",
                deterministic_uuid(&format!("sch:junction:{at}"))
            );
        }
        for lbl in &doc.schematic.labels {
            let _ = writeln!(
                out,
                "  (label {} (at {:.4} {:.4} {:.4}) (effects (font (size 1.27 1.27))) (uuid \"{}\"))",
                kicad_quote(&lbl.text),
                lbl.x,
                lbl.y,
                lbl.rot,
                deterministic_uuid(&format!("sch:lbl:{}", lbl.id))
            );
        }
    } else {
        // Synthesize schematic symbol placements + net labels from board parts when schematic is empty
        let cols = (doc.parts.len().max(1) as f64).sqrt().ceil().max(1.0) as usize;
        for (idx, part) in doc.parts.iter().enumerate() {
            let r = idx / cols;
            let c = idx % cols;
            let sx = 40.0 + (c as f64) * 35.0;
            let sy = 40.0 + (r as f64) * 30.0;
            let lib_id = if part.footprint_ref.trim().is_empty() {
                part.refdes.clone()
            } else {
                part.footprint_ref.clone()
            };
            let _ = writeln!(
                out,
                "  (symbol (lib_id {}) (at {sx:.4} {sy:.4} 0) (unit 1) (in_bom yes) (on_board yes) (uuid \"{}\")",
                kicad_quote(&lib_id),
                deterministic_uuid(&format!("sch:part:{}", part.id))
            );
            let _ = writeln!(
                out,
                "    (property \"Reference\" {} (at {sx:.4} {:.4} 0) (effects (font (size 1.27 1.27))))",
                kicad_quote(&part.refdes),
                sy - 2.54
            );
            let _ = writeln!(
                out,
                "    (property \"Value\" {} (at {sx:.4} {:.4} 0) (effects (font (size 1.27 1.27))))",
                kicad_quote(if part.value.is_empty() {
                    &part.footprint_ref
                } else {
                    &part.value
                }),
                sy + 2.54
            );
            let _ = writeln!(
                out,
                "    (property \"Footprint\" {} (at {sx:.4} {sy:.4} 0) (effects (font (size 1.27 1.27)) (hide yes)))",
                kicad_quote(&part.footprint_ref)
            );
            if let Some(fp) = doc.footprints.get(&part.footprint_ref) {
                for (pi, pad) in fp
                    .pads
                    .iter()
                    .filter(|p| p.kind != PadKind::NpThruHole && !p.num.trim().is_empty())
                    .enumerate()
                {
                    let _ = writeln!(
                        out,
                        "    (pin {} (uuid \"{}\"))",
                        kicad_quote(&pad.num),
                        deterministic_uuid(&format!("sch:partpin:{}:{pi}", part.id))
                    );
                }
            }
            let _ = writeln!(out, "  )");

            // Emit a short connection wire and net label for every connected pin
            if let Some(fp) = doc.footprints.get(&part.footprint_ref) {
                for (pi, pad) in fp
                    .pads
                    .iter()
                    .filter(|p| p.kind != PadKind::NpThruHole && !p.num.trim().is_empty())
                    .enumerate()
                {
                    if let Some(net_name) = part.pad_nets.get(&pad.num) {
                        if net_name.trim().is_empty() {
                            continue;
                        }
                        let left = pi % 2 == 0;
                        let row = (pi / 2) as f64;
                        let px = sx + if left { -5.08 } else { 5.08 };
                        let py = sy - row * 2.54;
                        let tx = px + if left { -5.08 } else { 5.08 };
                        let _ = writeln!(
                            out,
                            "  (wire (pts (xy {px:.4} {py:.4}) (xy {tx:.4} {py:.4})) (stroke (width 0) (type default)) (uuid \"{}\"))",
                            deterministic_uuid(&format!("sch:pinwire:{}:{pi}", part.id))
                        );
                        let _ = writeln!(
                            out,
                            "  (label {} (at {tx:.4} {py:.4} 0) (effects (font (size 1.27 1.27))) (uuid \"{}\"))",
                            kicad_quote(net_name),
                            deterministic_uuid(&format!("sch:pinlbl:{}:{pi}", part.id))
                        );
                    }
                }
            }
        }
    }

    let _ = writeln!(out, ")");
    Ok(out)
}
