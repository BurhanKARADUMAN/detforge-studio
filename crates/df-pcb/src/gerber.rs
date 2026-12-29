//! Gerber RS-274X copper/outline/silkscreen export, Excellon NC drill export, and deterministic
//! SVG schematic & PCB layout preview rendering.
//!
//! Produces standard metric RS-274X Gerber (`%MOMM*%`, `%FSLAX46Y46*%`) compatible with `gerbv`
//! and KiCad GerbView, metric Excellon drill files (`M48` / `METRIC,TZ` / `M30`), and standalone
//! SVG previews for both routed boards and parsed SPICE schematics.

use crate::board::{outline_to_ccw_polygon_mm, sipm_tia_carrier_board, Board, BoardCutout};
use crate::drc::{run_drc, DrcConfig, DrcReport};
use crate::model::Schematic;
use crate::parasitics::{
    extract_parasitics, simulate_tia_pulse_impact, ParasiticConfig, ParasiticExtraction,
    TiaPulseImpactReport, TiaPulseParams,
};
use crate::placement::{sipm_tia_carrier_placement_template, BoardSide, Placement};
use crate::router::{route_board, RoutedBoard, RouterConfig};
use crate::zone::ResolvedZone;
use df_core::{sha256_str, DfError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::fmt::Write as _;

/// Schema version tag for `.dffab.json` Gerber + Excellon + SVG fabrication bundles.
pub const PCB_GERBER_SCHEMA_VERSION: &str = "detforge.studio.pcb-gerber/v1";

/// Complete RS-274X Gerber layer set + Excellon drill output for one routed PCB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GerberPackage {
    pub schema_version: String,
    pub board_name: String,
    /// Map of filename (e.g. `"F_Cu.gtl"`, `"B_Cu.gbl"`, `"Edge_Cuts.gm1"`, `"F_SilkS.gto"`) -> RS-274X text.
    pub gerber_layers: BTreeMap<String, String>,
    /// Metric Excellon NC drill file (`"drill.drl"`).
    pub excellon_drill: String,
    /// Total plated/non-plated drill hits recorded in `excellon_drill`.
    pub drill_hit_count: usize,
    /// Deterministic SHA-256 over all layers + drill file.
    pub bundle_sha256: String,
}

/// Options controlling SVG board preview rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SvgPreviewOptions {
    /// Viewport padding around the board outline `[mm]` (default `3.0`).
    #[serde(default = "default_margin_mm")]
    pub margin_mm: f64,
    /// Pixels per millimetre scale factor (default `12.0`).
    #[serde(default = "default_px_per_mm")]
    pub px_per_mm: f64,
    #[serde(default = "default_true")]
    pub show_top_copper: bool,
    #[serde(default = "default_true")]
    pub show_bottom_copper: bool,
    #[serde(default = "default_true")]
    pub show_silkscreen: bool,
    #[serde(default = "default_true")]
    pub show_labels: bool,
}

fn default_margin_mm() -> f64 {
    3.0
}

fn default_px_per_mm() -> f64 {
    12.0
}

fn default_true() -> bool {
    true
}

impl Default for SvgPreviewOptions {
    fn default() -> Self {
        Self {
            margin_mm: default_margin_mm(),
            px_per_mm: default_px_per_mm(),
            show_top_copper: true,
            show_bottom_copper: true,
            show_silkscreen: true,
            show_labels: true,
        }
    }
}

/// End-to-end fabrication + verification bundle for the LYSO SiPM + Fast TIA carrier board.
#[derive(Debug, Clone)]
pub struct TiaCarrierFabBundle {
    pub board: Board,
    pub placement: Placement,
    pub routed: RoutedBoard,
    pub drc: DrcReport,
    pub parasitics: ParasiticExtraction,
    pub tia_impact: TiaPulseImpactReport,
    pub gerber: GerberPackage,
    pub board_svg: String,
}

/// Converts a millimetre value to RS-274X 4.6 integer coordinate (`1e-6 mm` units).
fn mm_to_gerber_46(mm: f64) -> i64 {
    (mm * 1_000_000.0).round() as i64
}

fn fmt_xy_46(p: [f64; 2]) -> String {
    format!("X{}Y{}", mm_to_gerber_46(p[0]), mm_to_gerber_46(p[1]))
}

fn quantize_um(mm: f64) -> i64 {
    (mm * 1000.0).round().max(1.0) as i64
}

struct ApertureTable {
    codes: BTreeMap<i64, usize>,
    next_code: usize,
}

impl ApertureTable {
    fn new() -> Self {
        Self {
            codes: BTreeMap::new(),
            next_code: 10,
        }
    }

    fn circle(&mut self, diameter_mm: f64) -> usize {
        let key = quantize_um(diameter_mm);
        if let Some(&code) = self.codes.get(&key) {
            return code;
        }
        let code = self.next_code;
        self.next_code += 1;
        self.codes.insert(key, code);
        code
    }

    fn write_definitions(&self, out: &mut String) {
        let mut by_code: Vec<(usize, f64)> = self
            .codes
            .iter()
            .map(|(&um, &code)| (code, (um as f64) * 1e-3))
            .collect();
        by_code.sort_by_key(|&(code, _)| code);
        for (code, dia_mm) in by_code {
            let _ = writeln!(out, "%ADD{code}C,{dia_mm:.4}*%");
        }
    }
}

fn gerber_header(board_name: &str, layer_title: &str) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "G04 DetForge Studio RS-274X Gerber ({board_name} - {layer_title})*"
    );
    let _ = writeln!(s, "%FSLAX46Y46*%");
    let _ = writeln!(s, "%MOMM*%");
    let _ = writeln!(s, "%LPD*%");
    s
}

fn write_region_gerber(out: &mut String, pts: &[[f64; 2]]) {
    if pts.len() < 3 {
        return;
    }
    let _ = writeln!(out, "G36*");
    let _ = writeln!(out, "{}D02*", fmt_xy_46(pts[0]));
    for p in pts.iter().skip(1) {
        let _ = writeln!(out, "{}D01*", fmt_xy_46(*p));
    }
    let _ = writeln!(out, "{}D01*", fmt_xy_46(pts[0]));
    let _ = writeln!(out, "G37*");
}

fn build_copper_layer_gerber(
    board_name: &str,
    layer_title: &str,
    layer_index: usize,
    side: Option<BoardSide>,
    placement: &Placement,
    routed: &RoutedBoard,
    zones: &[ResolvedZone],
) -> String {
    let mut ap = ApertureTable::new();
    let pad_dia = (2.0 * routed.pad_radius_mm).max(0.40);
    let pad_code = ap.circle(pad_dia);

    let mut ops: Vec<(usize, String)> = Vec::new();

    // Pads belonging to this outer side
    if let Some(target_side) = side {
        for comp in &placement.components {
            if comp.side != target_side {
                continue;
            }
            for (_pin, pos) in comp.all_pin_world_positions_mm() {
                ops.push((pad_code, format!("{}D03*", fmt_xy_46(pos))));
            }
        }
    }

    // Via annular rings spanning this layer
    for via in &routed.vias {
        let (lo, hi) = via.layer_span();
        if layer_index >= lo && layer_index <= hi {
            let vcode = ap.circle(via.diameter_mm.max(0.30));
            ops.push((vcode, format!("{}D03*", fmt_xy_46(via.position_mm))));
        }
    }

    // Traces on this layer
    for seg in &routed.traces {
        if seg.layer != layer_index {
            continue;
        }
        let tcode = ap.circle(seg.width_mm.max(0.05));
        ops.push((
            tcode,
            format!(
                "{}D02*\n{}D01*",
                fmt_xy_46(seg.start_mm),
                fmt_xy_46(seg.end_mm)
            ),
        ));
    }

    let mut out = gerber_header(board_name, layer_title);
    ap.write_definitions(&mut out);
    let _ = writeln!(out, "G01*");

    // Filled copper pour regions (RS-274X G36*..G37* dark-polarity polygons)
    for z in zones {
        if z.layer_index != layer_index {
            continue;
        }
        for island in &z.islands {
            write_region_gerber(&mut out, island);
        }
    }

    let mut active_code: Option<usize> = None;
    for (code, cmd) in ops {
        if active_code != Some(code) {
            let _ = writeln!(out, "D{code}*");
            active_code = Some(code);
        }
        let _ = writeln!(out, "{cmd}");
    }
    let _ = writeln!(out, "M02*");
    out
}

fn write_closed_polyline_gerber(out: &mut String, pts: &[[f64; 2]]) {
    if pts.len() < 2 {
        return;
    }
    let _ = writeln!(out, "{}D02*", fmt_xy_46(pts[0]));
    for p in pts.iter().skip(1) {
        let _ = writeln!(out, "{}D01*", fmt_xy_46(*p));
    }
    let _ = writeln!(out, "{}D01*", fmt_xy_46(pts[0]));
}

fn build_edge_cuts_gerber(board: &Board) -> String {
    let mut ap = ApertureTable::new();
    let code = ap.circle(0.10);
    let mut out = gerber_header(&board.config().name, "Edge.Cuts");
    ap.write_definitions(&mut out);
    let _ = writeln!(out, "G01*");
    let _ = writeln!(out, "D{code}*");

    let poly = outline_to_ccw_polygon_mm(&board.config().outline, 8);
    write_closed_polyline_gerber(&mut out, &poly);

    for cutout in &board.config().cutouts {
        match cutout {
            BoardCutout::Hole {
                center_mm,
                diameter_mm,
                ..
            } => {
                let r = 0.5 * diameter_mm;
                let segs = 24usize;
                let pts: Vec<[f64; 2]> = (0..segs)
                    .map(|k| {
                        let a = TAU * (k as f64) / (segs as f64);
                        [center_mm[0] + r * a.cos(), center_mm[1] + r * a.sin()]
                    })
                    .collect();
                write_closed_polyline_gerber(&mut out, &pts);
            }
            BoardCutout::Slot {
                origin_mm,
                width_mm,
                height_mm,
                ..
            } => {
                let [x, y] = *origin_mm;
                write_closed_polyline_gerber(
                    &mut out,
                    &[
                        [x, y],
                        [x + width_mm, y],
                        [x + width_mm, y + height_mm],
                        [x, y + height_mm],
                    ],
                );
            }
            BoardCutout::Polygon { points_mm, .. } => {
                write_closed_polyline_gerber(&mut out, points_mm);
            }
        }
    }

    let _ = writeln!(out, "M02*");
    out
}

fn build_silkscreen_gerber(board_name: &str, placement: &Placement) -> String {
    let mut ap = ApertureTable::new();
    let code = ap.circle(0.12);
    let mut out = gerber_header(board_name, "F.SilkS");
    ap.write_definitions(&mut out);
    let _ = writeln!(out, "G01*");
    let _ = writeln!(out, "D{code}*");
    for comp in &placement.components {
        if comp.side != BoardSide::Top {
            continue;
        }
        let corners = comp.courtyard_corners_mm();
        write_closed_polyline_gerber(&mut out, &corners);
    }
    let _ = writeln!(out, "M02*");
    out
}

/// Exports a metric Excellon NC drill file (`M48` / `METRIC,TZ` / `M30`) containing all routed
/// vias and circular board mounting/cutout holes.
pub fn export_excellon_drill(
    board: &Board,
    routed: &RoutedBoard,
) -> Result<(String, usize), Vec<DfError>> {
    // Group drill hits by quantized diameter in micrometres for deterministic tool ordering.
    let mut by_dia: BTreeMap<i64, Vec<[f64; 2]>> = BTreeMap::new();
    let mut total_hits = 0usize;

    for via in &routed.vias {
        if !via.drill_mm.is_finite() || via.drill_mm <= 0.0 {
            return Err(vec![DfError::invalid(
                "routed.vias.drill_mm",
                format!("via drill must be finite and > 0 mm (got {})", via.drill_mm),
            )]);
        }
        by_dia
            .entry(quantize_um(via.drill_mm))
            .or_default()
            .push(via.position_mm);
        total_hits += 1;
    }

    for cutout in &board.config().cutouts {
        if let BoardCutout::Hole {
            center_mm,
            diameter_mm,
            ..
        } = cutout
        {
            if !diameter_mm.is_finite() || *diameter_mm <= 0.0 {
                return Err(vec![DfError::invalid(
                    "board.cutouts.diameter_mm",
                    format!("hole diameter must be finite and > 0 mm (got {diameter_mm})"),
                )]);
            }
            by_dia
                .entry(quantize_um(*diameter_mm))
                .or_default()
                .push(*center_mm);
            total_hits += 1;
        }
    }

    let mut out = String::new();
    let _ = writeln!(out, "M48");
    let _ = writeln!(
        out,
        "; DetForge Studio Excellon Drill ({})",
        board.config().name
    );
    let _ = writeln!(out, "METRIC,TZ");
    for (idx, &um) in by_dia.keys().enumerate() {
        let _ = writeln!(out, "T{}C{:.4}", idx + 1, (um as f64) * 1e-3);
    }
    let _ = writeln!(out, "%");
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "G05");
    for (idx, hits) in by_dia.values().enumerate() {
        let _ = writeln!(out, "T{}", idx + 1);
        for p in hits {
            let _ = writeln!(out, "X{:.4}Y{:.4}", p[0], p[1]);
        }
    }
    let _ = writeln!(out, "M30");
    Ok((out, total_hits))
}

/// Exports the complete RS-274X Gerber layer bundle + Excellon drill file for a routed board.
pub fn export_gerber_rs274x(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
) -> Result<GerberPackage, Vec<DfError>> {
    export_gerber_rs274x_with_zones(board, placement, routed, &[])
}

/// Exports the complete RS-274X Gerber layer bundle + Excellon drill file including filled copper
/// pour zones (`G36*`..`G37*` regions) and inner copper layers (`In1_Cu.g1`, `In2_Cu.g2`) on
/// 4-layer boards.
pub fn export_gerber_rs274x_with_zones(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    zones: &[ResolvedZone],
) -> Result<GerberPackage, Vec<DfError>> {
    let issues = placement.structural_issues();
    if !issues.is_empty() {
        return Err(issues);
    }
    let board_name = board.config().name.clone();
    let n_cu = board.copper_layers().len().max(2);
    let bot_idx = n_cu - 1;

    let mut gerber_layers = BTreeMap::new();
    gerber_layers.insert(
        "F_Cu.gtl".to_string(),
        build_copper_layer_gerber(
            &board_name,
            "F.Cu",
            0,
            Some(BoardSide::Top),
            placement,
            routed,
            zones,
        ),
    );
    if n_cu >= 4 {
        gerber_layers.insert(
            "In1_Cu.g1".to_string(),
            build_copper_layer_gerber(&board_name, "In1.Cu", 1, None, placement, routed, zones),
        );
        gerber_layers.insert(
            "In2_Cu.g2".to_string(),
            build_copper_layer_gerber(&board_name, "In2.Cu", 2, None, placement, routed, zones),
        );
    }
    gerber_layers.insert(
        "B_Cu.gbl".to_string(),
        build_copper_layer_gerber(
            &board_name,
            "B.Cu",
            bot_idx,
            Some(BoardSide::Bottom),
            placement,
            routed,
            zones,
        ),
    );
    gerber_layers.insert("Edge_Cuts.gm1".to_string(), build_edge_cuts_gerber(board));
    gerber_layers.insert(
        "F_SilkS.gto".to_string(),
        build_silkscreen_gerber(&board_name, placement),
    );

    let (excellon_drill, drill_hit_count) = export_excellon_drill(board, routed)?;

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
        board_name,
        gerber_layers,
        excellon_drill,
        drill_hit_count,
        bundle_sha256,
    })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Renders a deterministic standalone SVG preview of a routed PCB (outline, cutouts, copper
/// traces, pads, vias, component courtyards, and refdes labels).
pub fn render_board_svg(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    options: &SvgPreviewOptions,
) -> String {
    render_board_svg_with_zones(board, placement, routed, &[], options)
}

/// Renders a deterministic standalone SVG preview including filled copper pour zones.
pub fn render_board_svg_with_zones(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    zones: &[ResolvedZone],
    options: &SvgPreviewOptions,
) -> String {
    let poly = outline_to_ccw_polygon_mm(&board.config().outline, 8);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &[x, y] in &poly {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 40.0;
        max_y = 30.0;
    }

    let margin = options.margin_mm.max(0.5);
    let scale = options.px_per_mm.clamp(1.0, 100.0);
    let vb_w = (max_x - min_x) + 2.0 * margin;
    let vb_h = (max_y - min_y) + 2.0 * margin;
    let width_px = (vb_w * scale).round();
    let height_px = (vb_h * scale).round();

    // Flip Y so mathematical Y-up renders upward in SVG coordinates.
    let to_svg = |p: [f64; 2]| -> (f64, f64) { (p[0] - min_x + margin, max_y - p[1] + margin) };

    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width_px:.0}\" height=\"{height_px:.0}\" viewBox=\"0 0 {vb_w:.3} {vb_h:.3}\">"
    );
    let _ = writeln!(out, "  <title>{}</title>", xml_escape(&board.config().name));
    let _ = writeln!(
        out,
        "  <rect x=\"0\" y=\"0\" width=\"{vb_w:.3}\" height=\"{vb_h:.3}\" fill=\"#0f172a\"/>"
    );

    // Board substrate polygon
    let pts_str: String = poly
        .iter()
        .map(|&p| {
            let (sx, sy) = to_svg(p);
            format!("{sx:.3},{sy:.3}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    let _ = writeln!(
        out,
        "  <polygon points=\"{pts_str}\" fill=\"#14532d\" stroke=\"#eab308\" stroke-width=\"0.20\"/>"
    );

    // Board cutouts / mounting holes
    for cutout in &board.config().cutouts {
        match cutout {
            BoardCutout::Hole {
                center_mm,
                diameter_mm,
                ..
            } => {
                let (cx, cy) = to_svg(*center_mm);
                let _ = writeln!(
                    out,
                    "  <circle cx=\"{cx:.3}\" cy=\"{cy:.3}\" r=\"{:.3}\" fill=\"#0f172a\" stroke=\"#facc15\" stroke-width=\"0.12\"/>",
                    0.5 * diameter_mm
                );
            }
            BoardCutout::Slot {
                origin_mm,
                width_mm,
                height_mm,
                ..
            } => {
                let (x0, y_top) = to_svg([origin_mm[0], origin_mm[1] + height_mm]);
                let _ = writeln!(
                    out,
                    "  <rect x=\"{x0:.3}\" y=\"{y_top:.3}\" width=\"{width_mm:.3}\" height=\"{height_mm:.3}\" fill=\"#0f172a\" stroke=\"#facc15\" stroke-width=\"0.12\"/>"
                );
            }
            BoardCutout::Polygon { points_mm, .. } => {
                let cpts: String = points_mm
                    .iter()
                    .map(|&p| {
                        let (sx, sy) = to_svg(p);
                        format!("{sx:.3},{sy:.3}")
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = writeln!(
                    out,
                    "  <polygon points=\"{cpts}\" fill=\"#0f172a\" stroke=\"#facc15\" stroke-width=\"0.12\"/>"
                );
            }
        }
    }

    // Bottom copper zones & traces (blue)
    if options.show_bottom_copper {
        let _ = writeln!(
            out,
            "  <g id=\"B_Cu\" stroke=\"#38bdf8\" stroke-linecap=\"round\">"
        );
        for z in zones {
            if z.layer_index == 0 {
                continue;
            }
            for island in &z.islands {
                let zpts: String = island
                    .iter()
                    .map(|&p| {
                        let (sx, sy) = to_svg(p);
                        format!("{sx:.3},{sy:.3}")
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = writeln!(
                    out,
                    "    <polygon points=\"{zpts}\" fill=\"#38bdf8\" fill-opacity=\"0.32\" stroke=\"none\" data-net=\"{}\" data-zone=\"{}\"/>",
                    xml_escape(&z.net),
                    xml_escape(&z.id)
                );
            }
        }
        for seg in &routed.traces {
            if seg.layer == 0 {
                continue;
            }
            let (x1, y1) = to_svg(seg.start_mm);
            let (x2, y2) = to_svg(seg.end_mm);
            let _ = writeln!(
                out,
                "    <line x1=\"{x1:.3}\" y1=\"{y1:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\" stroke-width=\"{:.3}\" data-net=\"{}\"/>",
                seg.width_mm.max(0.10),
                xml_escape(&seg.net)
            );
        }
        let _ = writeln!(out, "  </g>");
    }

    // Top copper zones & traces (red)
    if options.show_top_copper {
        let _ = writeln!(
            out,
            "  <g id=\"F_Cu\" stroke=\"#ef4444\" stroke-linecap=\"round\">"
        );
        for z in zones {
            if z.layer_index != 0 {
                continue;
            }
            for island in &z.islands {
                let zpts: String = island
                    .iter()
                    .map(|&p| {
                        let (sx, sy) = to_svg(p);
                        format!("{sx:.3},{sy:.3}")
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = writeln!(
                    out,
                    "    <polygon points=\"{zpts}\" fill=\"#ef4444\" fill-opacity=\"0.32\" stroke=\"none\" data-net=\"{}\" data-zone=\"{}\"/>",
                    xml_escape(&z.net),
                    xml_escape(&z.id)
                );
            }
        }
        for seg in &routed.traces {
            if seg.layer != 0 {
                continue;
            }
            let (x1, y1) = to_svg(seg.start_mm);
            let (x2, y2) = to_svg(seg.end_mm);
            let _ = writeln!(
                out,
                "    <line x1=\"{x1:.3}\" y1=\"{y1:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\" stroke-width=\"{:.3}\" data-net=\"{}\"/>",
                seg.width_mm.max(0.10),
                xml_escape(&seg.net)
            );
        }
        let _ = writeln!(out, "  </g>");
    }

    // Vias
    let _ = writeln!(out, "  <g id=\"Vias\">");
    for via in &routed.vias {
        let (vx, vy) = to_svg(via.position_mm);
        let _ = writeln!(
            out,
            "    <circle cx=\"{vx:.3}\" cy=\"{vy:.3}\" r=\"{:.3}\" fill=\"#cbd5e1\" data-net=\"{}\"/>",
            0.5 * via.diameter_mm,
            xml_escape(&via.net)
        );
        let _ = writeln!(
            out,
            "    <circle cx=\"{vx:.3}\" cy=\"{vy:.3}\" r=\"{:.3}\" fill=\"#0f172a\"/>",
            0.5 * via.drill_mm
        );
    }
    let _ = writeln!(out, "  </g>");

    // Component courtyards, pads, and labels
    if options.show_silkscreen {
        let _ = writeln!(out, "  <g id=\"Components\">");
        let pad_r = routed.pad_radius_mm.max(0.25);
        for comp in &placement.components {
            let corners = comp.courtyard_corners_mm();
            let cpts: String = corners
                .iter()
                .map(|&p| {
                    let (sx, sy) = to_svg(p);
                    format!("{sx:.3},{sy:.3}")
                })
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(
                out,
                "    <polygon points=\"{cpts}\" fill=\"none\" stroke=\"#e2e8f0\" stroke-width=\"0.12\" stroke-dasharray=\"0.35,0.20\"/>"
            );
            for (_pin, ppos) in comp.all_pin_world_positions_mm() {
                let (px, py) = to_svg(ppos);
                let _ = writeln!(
                    out,
                    "    <circle cx=\"{px:.3}\" cy=\"{py:.3}\" r=\"{pad_r:.3}\" fill=\"#f59e0b\"/>"
                );
            }
            if options.show_labels {
                let (lx, ly) = to_svg(comp.position_mm);
                let _ = writeln!(
                    out,
                    "    <text x=\"{lx:.3}\" y=\"{ly:.3}\" fill=\"#f8fafc\" font-family=\"monospace\" font-size=\"1.1\" text-anchor=\"middle\" dominant-baseline=\"central\">{}</text>",
                    xml_escape(&comp.refdes)
                );
            }
        }
        let _ = writeln!(out, "  </g>");
    }

    let _ = writeln!(out, "</svg>");
    out
}

fn kicad_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn kicad_cu_layer(layer_idx: usize, n_cu: usize) -> &'static str {
    if layer_idx == 0 {
        "F.Cu"
    } else if layer_idx + 1 >= n_cu {
        "B.Cu"
    } else if layer_idx == 1 {
        "In1.Cu"
    } else if layer_idx == 2 {
        "In2.Cu"
    } else {
        "B.Cu"
    }
}

/// Exports a valid KiCad 7/8 `.kicad_pcb` S-expression board file containing the board outline
/// (`Edge.Cuts`), copper layer stackup (2-layer or 4-layer), net list, component footprints with
/// pad net assignments, courtyards, silkscreen outlines, routed copper segments, and plated vias.
///
/// DetForge uses mathematical Y-up board coordinates `[mm]`; KiCad uses Y-down coordinates, so
/// every point `(x, y)` is mapped deterministically to `(x, max_y - y)`.
pub fn export_kicad_pcb(board: &Board, placement: &Placement, routed: &RoutedBoard) -> String {
    export_kicad_pcb_with_zones(board, placement, routed, &[])
}

/// Exports a valid KiCad 7/8 `.kicad_pcb` S-expression board file including copper pour zones
/// (`(zone ... (polygon ...) (filled_polygon ...))`).
pub fn export_kicad_pcb_with_zones(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    zones: &[ResolvedZone],
) -> String {
    let poly = outline_to_ccw_polygon_mm(&board.config().outline, 16);
    let mut max_y = f64::NEG_INFINITY;
    for &[_x, y] in &poly {
        max_y = max_y.max(y);
    }
    if !max_y.is_finite() {
        max_y = board.summary().height_mm.max(10.0);
    }
    let to_kicad = |p: [f64; 2]| -> (f64, f64) { (p[0], max_y - p[1]) };

    let summary = board.summary();
    let n_cu = summary.copper_layers.max(2);

    // Build deterministic net ID table: 0 = unconnected, 1..=N sorted by name.
    let mut net_ids: BTreeMap<String, usize> = BTreeMap::new();
    for net in &placement.nets {
        if !net.name.is_empty() {
            net_ids.entry(net.name.clone()).or_insert(0);
        }
    }
    for seg in &routed.traces {
        if !seg.net.is_empty() {
            net_ids.entry(seg.net.clone()).or_insert(0);
        }
    }
    for via in &routed.vias {
        if !via.net.is_empty() {
            net_ids.entry(via.net.clone()).or_insert(0);
        }
    }
    for z in zones {
        if !z.net.is_empty() {
            net_ids.entry(z.net.clone()).or_insert(0);
        }
    }
    for (idx, id_slot) in net_ids.values_mut().enumerate() {
        *id_slot = idx + 1;
    }

    // Lookup (refdes, pin_name) -> (net_id, net_name) for footprint pad net tags.
    let mut pin_net: BTreeMap<(String, String), (usize, String)> = BTreeMap::new();
    for net in &placement.nets {
        if let Some(&id) = net_ids.get(&net.name) {
            for (refdes, pin_name) in &net.pins {
                pin_net.insert((refdes.clone(), pin_name.clone()), (id, net.name.clone()));
            }
        }
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "(kicad_pcb (version 20221018) (generator \"detforge_studio\")"
    );
    let _ = writeln!(out, "  (general");
    let _ = writeln!(out, "    (thickness {:.3})", summary.total_thickness_mm);
    let _ = writeln!(out, "  )");
    let _ = writeln!(out, "  (paper \"A4\")");
    let _ = writeln!(out, "  (title_block");
    let _ = writeln!(out, "    (title \"{}\")", kicad_escape(&summary.name));
    let _ = writeln!(
        out,
        "    (comment 1 \"Generated by DetForge Studio df-pcb ({} Cu layers, {})\")",
        n_cu,
        kicad_escape(&summary.surface_finish)
    );
    let _ = writeln!(out, "  )");

    // Layer definitions
    let _ = writeln!(out, "  (layers");
    let _ = writeln!(out, "    (0 \"F.Cu\" signal)");
    if n_cu >= 4 {
        let _ = writeln!(out, "    (1 \"In1.Cu\" power)");
        let _ = writeln!(out, "    (2 \"In2.Cu\" power)");
    }
    let _ = writeln!(out, "    (31 \"B.Cu\" signal)");
    let _ = writeln!(out, "    (32 \"B.Adhes\" user \"B.Adhesive\")");
    let _ = writeln!(out, "    (33 \"F.Adhes\" user \"F.Adhesive\")");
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
    let _ = writeln!(out, "    (pcbplotparams (layerselection 0x00010fc_ffffffff) (plot_on_all_layers_selection 0x0000000_00000000))");
    let _ = writeln!(out, "  )");

    // Net declarations
    let _ = writeln!(out, "  (net 0 \"\")");
    for (name, &id) in &net_ids {
        let _ = writeln!(out, "  (net {id} \"{}\")", kicad_escape(name));
    }

    // Component footprints (world-transformed pads & courtyard relative to component center so
    // pad positions match routed copper endpoints exactly regardless of rotation or board side).
    let pad_dia = (2.0 * routed.pad_radius_mm).max(0.50);
    for comp in &placement.components {
        let (cx, cy) = to_kicad(comp.position_mm);
        let (cu_layer, silk_layer, crtyd_layer, fab_layer, paste_layer, mask_layer) =
            match comp.side {
                BoardSide::Top => ("F.Cu", "F.SilkS", "F.CrtYd", "F.Fab", "F.Paste", "F.Mask"),
                BoardSide::Bottom => ("B.Cu", "B.SilkS", "B.CrtYd", "B.Fab", "B.Paste", "B.Mask"),
            };
        let pkg = if comp.footprint.package.is_empty() {
            "DetForge_Custom"
        } else {
            comp.footprint.package.as_str()
        };

        // Compute true rotated bounding box in KiCad frame so reference silkscreen text
        // clears both the rotated courtyard and all SMD pads (prevents KiCad DRC
        // silk_over_copper and silk_overlap warnings).
        let corners = comp.courtyard_corners_mm();
        let pins = comp.all_pin_world_positions_mm();
        let mut min_ry = -0.5 * comp.footprint.height_mm;
        let mut max_ry = 0.5 * comp.footprint.height_mm;
        for c in &corners {
            let (_, ay) = to_kicad(*c);
            let ry = ay - cy;
            min_ry = min_ry.min(ry);
            max_ry = max_ry.max(ry);
        }
        for (_, world_pt) in &pins {
            let (_, py) = to_kicad(*world_pt);
            let dy = py - cy;
            min_ry = min_ry.min(dy - 0.5 * pad_dia - 0.15);
            max_ry = max_ry.max(dy + 0.5 * pad_dia + 0.15);
        }

        let _ = writeln!(
            out,
            "  (footprint \"DetForge:{}\" (layer \"{cu_layer}\")",
            kicad_escape(pkg)
        );
        let _ = writeln!(out, "    (at {cx:.4} {cy:.4})");
        let _ = writeln!(
            out,
            "    (fp_text reference \"{}\" (at 0 {:.4}) (layer \"{silk_layer}\") (effects (font (size 0.8 0.8) (thickness 0.15))))",
            kicad_escape(&comp.refdes),
            min_ry - 0.75
        );
        let _ = writeln!(
            out,
            "    (fp_text value \"{}\" (at 0 {:.4}) (layer \"{fab_layer}\") (effects (font (size 0.8 0.8) (thickness 0.12))))",
            kicad_escape(pkg),
            max_ry + 0.75
        );

        // Courtyard (F.CrtYd/B.CrtYd) and fabrication outline (F.Fab/B.Fab) from world corners
        for i in 0..corners.len() {
            let (ax, ay) = to_kicad(corners[i]);
            let (bx, by) = to_kicad(corners[(i + 1) % corners.len()]);
            let (rx1, ry1) = (ax - cx, ay - cy);
            let (rx2, ry2) = (bx - cx, by - cy);
            let _ = writeln!(
                out,
                "    (fp_line (start {rx1:.4} {ry1:.4}) (end {rx2:.4} {ry2:.4}) (stroke (width 0.08) (type solid)) (layer \"{crtyd_layer}\"))"
            );
            let _ = writeln!(
                out,
                "    (fp_line (start {rx1:.4} {ry1:.4}) (end {rx2:.4} {ry2:.4}) (stroke (width 0.10) (type solid)) (layer \"{fab_layer}\"))"
            );
        }

        for (pin_idx, (pin_name, world_pt)) in pins.into_iter().enumerate() {
            let (px, py) = to_kicad(world_pt);
            let (dx, dy) = (px - cx, py - cy);
            let pad_num = if pin_name.is_empty() {
                format!("{}", pin_idx + 1)
            } else {
                pin_name.clone()
            };
            let net_clause = match pin_net.get(&(comp.refdes.clone(), pin_name)) {
                Some((id, name)) => format!(" (net {id} \"{}\")", kicad_escape(name)),
                None => " (net 0 \"\")".to_string(),
            };
            let _ = writeln!(
                out,
                "    (pad \"{}\" smd circle (at {dx:.4} {dy:.4}) (size {pad_dia:.4} {pad_dia:.4}) (layers \"{cu_layer}\" \"{paste_layer}\" \"{mask_layer}\"){net_clause})",
                kicad_escape(&pad_num)
            );
        }
        let _ = writeln!(out, "  )");
    }

    // Board outline on Edge.Cuts
    if poly.len() >= 3 {
        for i in 0..poly.len() {
            let (x1, y1) = to_kicad(poly[i]);
            let (x2, y2) = to_kicad(poly[(i + 1) % poly.len()]);
            let _ = writeln!(
                out,
                "  (gr_line (start {x1:.4} {y1:.4}) (end {x2:.4} {y2:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))"
            );
        }
    }

    // Cutouts and NPTH mounting holes
    for (hole_idx, cutout) in board.config().cutouts.iter().enumerate() {
        match cutout {
            BoardCutout::Hole {
                center_mm,
                diameter_mm,
                ..
            } => {
                let (hx, hy) = to_kicad(*center_mm);
                let dia = *diameter_mm;
                let radius_mm = 0.5 * dia;
                let _ = writeln!(
                    out,
                    "  (footprint \"MountingHole:NPTH_{dia:.2}mm\" (layer \"F.Cu\") (at {hx:.4} {hy:.4})"
                );
                let _ = writeln!(
                    out,
                    "    (fp_text reference \"H{}\" (at 0 {:.4}) (layer \"F.Fab\") (effects (font (size 0.8 0.8) (thickness 0.15))))",
                    hole_idx + 1,
                    -(radius_mm + 0.8)
                );
                let _ = writeln!(
                    out,
                    "    (pad \"\" np_thru_hole circle (at 0 0) (size {dia:.4} {dia:.4}) (drill {dia:.4}) (layers \"*.Cu\" \"*.Mask\"))"
                );
                let _ = writeln!(out, "  )");
                let _ = writeln!(
                    out,
                    "  (gr_circle (center {hx:.4} {hy:.4}) (end {:.4} {hy:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))",
                    hx + radius_mm
                );
            }
            BoardCutout::Slot {
                origin_mm,
                width_mm,
                height_mm,
                ..
            } => {
                let pts = [
                    *origin_mm,
                    [origin_mm[0] + width_mm, origin_mm[1]],
                    [origin_mm[0] + width_mm, origin_mm[1] + height_mm],
                    [origin_mm[0], origin_mm[1] + height_mm],
                ];
                for i in 0..4 {
                    let (x1, y1) = to_kicad(pts[i]);
                    let (x2, y2) = to_kicad(pts[(i + 1) % 4]);
                    let _ = writeln!(
                        out,
                        "  (gr_line (start {x1:.4} {y1:.4}) (end {x2:.4} {y2:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))"
                    );
                }
            }
            BoardCutout::Polygon { points_mm, .. } => {
                if points_mm.len() >= 3 {
                    for i in 0..points_mm.len() {
                        let (x1, y1) = to_kicad(points_mm[i]);
                        let (x2, y2) = to_kicad(points_mm[(i + 1) % points_mm.len()]);
                        let _ = writeln!(
                            out,
                            "  (gr_line (start {x1:.4} {y1:.4}) (end {x2:.4} {y2:.4}) (stroke (width 0.10) (type solid)) (layer \"Edge.Cuts\"))"
                        );
                    }
                }
            }
        }
    }

    // Routed copper trace segments
    for seg in &routed.traces {
        let (x1, y1) = to_kicad(seg.start_mm);
        let (x2, y2) = to_kicad(seg.end_mm);
        let layer = kicad_cu_layer(seg.layer, n_cu);
        let net_id = net_ids.get(&seg.net).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "  (segment (start {x1:.4} {y1:.4}) (end {x2:.4} {y2:.4}) (width {:.4}) (layer \"{layer}\") (net {net_id}))",
            seg.width_mm.max(0.10)
        );
    }

    // Plated through vias
    for via in &routed.vias {
        let (vx, vy) = to_kicad(via.position_mm);
        let net_id = net_ids.get(&via.net).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "  (via (at {vx:.4} {vy:.4}) (size {:.4}) (drill {:.4}) (layers \"F.Cu\" \"B.Cu\") (net {net_id}))",
            via.diameter_mm, via.drill_mm
        );
    }

    // Copper pour zones (outline polygon + filled copper islands)
    for z in zones {
        if z.outline.len() < 3 {
            continue;
        }
        let net_id = net_ids.get(&z.net).copied().unwrap_or(0);
        let layer = kicad_cu_layer(z.layer_index, n_cu);
        let _ = writeln!(
            out,
            "  (zone (net {net_id}) (net_name \"{}\") (layer \"{layer}\") (hatch edge 0.5)",
            kicad_escape(&z.net)
        );
        if z.priority != 0 {
            let _ = writeln!(out, "    (priority {})", z.priority);
        }
        let _ = writeln!(out, "    (connect_pads (clearance {:.4}))", z.clearance_mm);
        let _ = writeln!(out, "    (min_thickness {:.4})", z.min_width_mm);
        // Fills are exact outlines. Without this flag KiCad reads them as stroked and grows the
        // copper by half of min_thickness, which breaks clearances and thermal gaps.
        let _ = writeln!(out, "    (filled_areas_thickness no)");
        let fill_flag = if z.islands.is_empty() { "" } else { " yes" };
        let _ = writeln!(
            out,
            "    (fill{fill_flag} (thermal_gap {:.4}) (thermal_bridge_width {:.4}))",
            z.thermal_gap_mm, z.thermal_spoke_mm
        );
        let _ = writeln!(out, "    (polygon");
        let _ = write!(out, "      (pts");
        for &p in &z.outline {
            let (kx, ky) = to_kicad(p);
            let _ = write!(out, " (xy {kx:.4} {ky:.4})");
        }
        let _ = writeln!(out, ")");
        let _ = writeln!(out, "    )");
        for island in &z.islands {
            if island.len() < 3 {
                continue;
            }
            let _ = writeln!(out, "    (filled_polygon");
            let _ = writeln!(out, "      (layer \"{layer}\")");
            let _ = write!(out, "      (pts");
            for &p in island {
                let (kx, ky) = to_kicad(p);
                let _ = write!(out, " (xy {kx:.4} {ky:.4})");
            }
            let _ = writeln!(out, ")");
            let _ = writeln!(out, "    )");
        }
        let _ = writeln!(out, "  )");
    }

    let _ = writeln!(out, ")");
    out
}

/// Renders a deterministic standalone SVG block-diagram schematic preview for any parsed [`Schematic`].
pub fn render_schematic_svg(schematic: &Schematic) -> String {
    let cols = 4usize;
    let cell_w = 180.0_f64;
    let cell_h = 110.0_f64;
    let n = schematic.components.len().max(1);
    let rows = n.div_ceil(cols);
    let width = (cols as f64) * cell_w + 40.0;
    let height = (rows as f64) * cell_h + 60.0;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.0}\" height=\"{height:.0}\" viewBox=\"0 0 {width:.0} {height:.0}\">"
    );
    let _ = writeln!(
        out,
        "  <title>{}</title>",
        xml_escape(if schematic.title.is_empty() {
            "DetForge Schematic"
        } else {
            &schematic.title
        })
    );
    let _ = writeln!(
        out,
        "  <rect x=\"0\" y=\"0\" width=\"{width:.0}\" height=\"{height:.0}\" fill=\"#0f172a\"/>"
    );
    let _ = writeln!(
        out,
        "  <text x=\"20\" y=\"26\" fill=\"#e2e8f0\" font-family=\"sans-serif\" font-size=\"14\" font-weight=\"bold\">{} ({} bileşen, {} net)</text>",
        xml_escape(&schematic.title),
        schematic.components.len(),
        schematic.nets().len()
    );

    for (idx, comp) in schematic.components.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x = 20.0 + (c as f64) * cell_w;
        let y = 45.0 + (r as f64) * cell_h;
        let _ = writeln!(out, "  <g id=\"comp_{}\">", xml_escape(&comp.refdes));
        let _ = writeln!(
            out,
            "    <rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"155\" height=\"84\" rx=\"6\" fill=\"#1e293b\" stroke=\"#38bdf8\" stroke-width=\"1.5\"/>"
        );
        let _ = writeln!(
            out,
            "    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#f8fafc\" font-family=\"monospace\" font-size=\"12\" font-weight=\"bold\">{}</text>",
            x + 10.0,
            y + 20.0,
            xml_escape(&comp.refdes)
        );
        let short_val: String = comp.value.chars().take(20).collect();
        let _ = writeln!(
            out,
            "    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#94a3b8\" font-family=\"monospace\" font-size=\"10\">{}</text>",
            x + 10.0,
            y + 38.0,
            xml_escape(&short_val)
        );
        let pin_summary: String = comp
            .pins
            .iter()
            .take(3)
            .map(|p| format!("{}:{}", p.name, p.net))
            .collect::<Vec<_>>()
            .join(" ");
        let _ = writeln!(
            out,
            "    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#fbbf24\" font-family=\"monospace\" font-size=\"9\">{}</text>",
            x + 10.0,
            y + 62.0,
            xml_escape(&pin_summary)
        );
        let _ = writeln!(out, "  </g>");
    }
    let _ = writeln!(out, "</svg>");
    out
}

/// Runs the complete end-to-end TIA carrier workflow: Board → Placement → A* Routing → DRC →
/// Parasitic Extraction + TIA Pulse Impact → RS-274X Gerber + Excellon + SVG Preview.
pub fn export_tia_carrier_fab_bundle() -> Result<TiaCarrierFabBundle, Vec<DfError>> {
    let board = sipm_tia_carrier_board()?;
    let placement = sipm_tia_carrier_placement_template()?;
    let routed = route_board(&board, &placement, &RouterConfig::astar())?;
    let drc = run_drc(&board, &placement, &routed, &DrcConfig::default())?;
    let parasitics = extract_parasitics(&board, &placement, &routed, &ParasiticConfig::default())?;
    let tia_impact = simulate_tia_pulse_impact(&parasitics, &TiaPulseParams::default())?;
    let gerber = export_gerber_rs274x(&board, &placement, &routed)?;
    let board_svg = render_board_svg(&board, &placement, &routed, &SvgPreviewOptions::default());

    Ok(TiaCarrierFabBundle {
        board,
        placement,
        routed,
        drc,
        parasitics,
        tia_impact,
        gerber,
        board_svg,
    })
}
