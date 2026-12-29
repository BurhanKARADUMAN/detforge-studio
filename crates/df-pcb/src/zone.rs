//! Copper pour (zone fill) computation engine for `detforge.pcb/v2` documents.
//!
//! Computes deterministic, DRC-clean copper pour polygons for every [`DocZone`] in a [`PcbDoc`]:
//! - Clips each zone to the board outline inset by `rules.edge_clearance_mm`
//! - Carves clearance cutouts around board internal cutouts/holes, other-net pads (true shape),
//!   other-net tracks (straight & tessellated arcs), other-net vias, and higher-priority zones
//! - Enforces `min_width` via exact Euclidean morphological opening (SDF erosion + Felzenszwalb-
//!   Huttenlocher 1D+1D Euclidean Distance Transform dilation)
//! - Generates 4-spoke thermal relief bridges (`thermal.gap`, `thermal.spoke`) to same-net pads,
//!   clipped strictly against all clearance obstacles so spokes never cause shorts
//! - Extracts exact sub-pixel interpolated contours via Marching Squares with asymptotic decider,
//!   simplifies with collinear/Douglas-Peucker reduction, removes disconnected floating islands
//!   (`remove_islands`), and merges internal holes into each island via horizontal cut-in bridges
//!   so every polygon in `DocZone.fill` is a single self-contained CCW ring compatible with
//!   Canvas2D, ratsnest connectivity, DRC, RS-274X Gerber `G36*`/`G37*`, and KiCad `filled_polygon`.

use crate::board::{
    ipc2221_min_clearance_mm, Board, BoardCutout, BoardOutline, ConductorEnvironment,
    PcbBoardConfig,
};
use crate::doc::{
    is_copper_layer, outline_segments_to_ccw_polygon, sample_arc_points, DocZone, PcbDoc,
};
use crate::footprint::{PadKind, PadShape};
use crate::placement::BoardSide;
use df_core::DfError;
use df_schema::pcb::{point_in_polygon, point_to_segment_dist, polygon_signed_area_mm2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

/// Default maximum grid cell budget per zone (keeps debug-mode pours fast and memory bounded).
pub const DEFAULT_ZONE_MAX_GRID_CELLS: usize = 1_200_000;

fn default_true() -> bool {
    true
}

fn default_max_grid_cells() -> usize {
    DEFAULT_ZONE_MAX_GRID_CELLS
}

fn default_conductor_env() -> ConductorEnvironment {
    ConductorEnvironment::ExternalCoated
}

/// Configuration for [`fill_doc_zones`] / [`PcbDoc::fill_zones`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoneFillConfig {
    /// Optional explicit grid spacing `[mm]` (when `None`, chosen automatically from `min_width`
    /// and bounded by `max_grid_cells`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_pitch_mm: Option<f64>,
    /// Remove copper islands disconnected from any same-net pad, via, or track on the zone's layer
    /// (default `true`; zones with empty `net` keep all islands passing `min_width`).
    #[serde(default = "default_true")]
    pub remove_islands: bool,
    /// Maximum grid cells per zone (`nx * ny`, default `1_200_000`).
    #[serde(default = "default_max_grid_cells")]
    pub max_grid_cells: usize,
    /// Conductor environment used for IPC-2221B voltage clearance checks (default `external-coated`).
    #[serde(default = "default_conductor_env")]
    pub voltage_environment: ConductorEnvironment,
}

impl Default for ZoneFillConfig {
    fn default() -> Self {
        Self {
            grid_pitch_mm: None,
            remove_islands: true,
            max_grid_cells: DEFAULT_ZONE_MAX_GRID_CELLS,
            voltage_environment: ConductorEnvironment::ExternalCoated,
        }
    }
}

impl ZoneFillConfig {
    /// Validates configuration parameters without panicking.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if let Some(p) = self.grid_pitch_mm {
            if !p.is_finite() || !(0.005..=2.0).contains(&p) {
                out.push(DfError::invalid(
                    "zone_fill_config.grid_pitch_mm",
                    format!("must be in [0.005, 2.0] mm (got {p})"),
                ));
            }
        }
        if self.max_grid_cells < 10_000 || self.max_grid_cells > 16_000_000 {
            out.push(DfError::invalid(
                "zone_fill_config.max_grid_cells",
                format!("must be in [10000, 16000000] (got {})", self.max_grid_cells),
            ));
        }
        out
    }
}

/// Per-zone fill diagnostics returned by [`fill_doc_zones`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneFillEntry {
    pub id: String,
    pub net: String,
    pub layer: String,
    pub priority: i32,
    pub outline_area_mm2: f64,
    pub copper_area_mm2: f64,
    pub island_count: usize,
    pub removed_islands: usize,
    pub thermal_pads: usize,
    pub thermal_spokes: usize,
    pub grid_pitch_mm: f64,
}

/// Summary report returned by [`fill_doc_zones`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneFillReport {
    pub elapsed_ms: f64,
    pub total_zones: usize,
    pub total_islands: usize,
    pub total_removed_islands: usize,
    pub total_copper_area_mm2: f64,
    pub zones: Vec<ZoneFillEntry>,
}

/// Resolved copper zone with canonical copper layer index and filled CCW island polygons,
/// passed to DRC, Gerber, KiCad, and SVG exporters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedZone {
    pub id: String,
    pub net: String,
    pub layer_index: usize,
    pub layer_name: String,
    pub clearance_mm: f64,
    pub min_width_mm: f64,
    pub thermal_gap_mm: f64,
    pub thermal_spoke_mm: f64,
    pub priority: i32,
    pub outline: Vec<[f64; 2]>,
    pub islands: Vec<Vec<[f64; 2]>>,
}

// ---------------------------------------------------------------------------
// Shared 2D geometry helpers for filled polygons (used by zone.rs & drc.rs)
// ---------------------------------------------------------------------------

/// Positive area `[mm^2]` of a CCW (or keyhole-bridged CCW) polygon.
pub fn polygon_area_mm2(poly: &[[f64; 2]]) -> f64 {
    polygon_signed_area_mm2(poly).abs()
}

/// Computes `(min_x, min_y, max_x, max_y)` of a polygon, or `None` if empty.
pub fn polygon_bbox(poly: &[[f64; 2]]) -> Option<[f64; 4]> {
    if poly.is_empty() {
        return None;
    }
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for &[x, y] in poly {
        if x < x0 {
            x0 = x;
        }
        if x > x1 {
            x1 = x;
        }
        if y < y0 {
            y0 = y;
        }
        if y > y1 {
            y1 = y;
        }
    }
    Some([x0, y0, x1, y1])
}

#[inline]
fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[inline]
fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn closest_pt_on_seg(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> ([f64; 2], f64) {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let l2 = abx * abx + aby * aby;
    if l2 <= 1e-24 {
        return (a, dist2(p, a));
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / l2).clamp(0.0, 1.0);
    let q = [a[0] + t * abx, a[1] + t * aby];
    (q, dist2(p, q))
}

fn segments_intersect_inclusive(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let eps = 1e-10;
    if a[0].max(b[0]) < c[0].min(d[0]) - eps
        || c[0].max(d[0]) < a[0].min(b[0]) - eps
        || a[1].max(b[1]) < c[1].min(d[1]) - eps
        || c[1].max(d[1]) < a[1].min(b[1]) - eps
    {
        return false;
    }
    if point_to_segment_dist(a, c, d) <= eps
        || point_to_segment_dist(b, c, d) <= eps
        || point_to_segment_dist(c, a, b) <= eps
        || point_to_segment_dist(d, a, b) <= eps
    {
        return true;
    }
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    ((o1 > 0.0 && o2 < 0.0) || (o1 < 0.0 && o2 > 0.0))
        && ((o3 > 0.0 && o4 < 0.0) || (o3 < 0.0 && o4 > 0.0))
}

fn seg_seg_closest(
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    d: [f64; 2],
) -> (f64, [f64; 2], [f64; 2]) {
    if segments_intersect_inclusive(a, b, c, d) {
        let rx = b[0] - a[0];
        let ry = b[1] - a[1];
        let sx = d[0] - c[0];
        let sy = d[1] - c[1];
        let denom = rx * sy - ry * sx;
        if denom.abs() > 1e-12 {
            let t = (((c[0] - a[0]) * sy - (c[1] - a[1]) * sx) / denom).clamp(0.0, 1.0);
            let pt = [a[0] + t * rx, a[1] + t * ry];
            return (0.0, pt, pt);
        }
        let mut best_d = f64::INFINITY;
        let mut best_p = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        for (p, (q, dd)) in [
            (a, closest_pt_on_seg(a, c, d)),
            (b, closest_pt_on_seg(b, c, d)),
            (c, closest_pt_on_seg(c, a, b)),
            (d, closest_pt_on_seg(d, a, b)),
        ] {
            if dd < best_d {
                best_d = dd;
                best_p = [0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1])];
            }
        }
        return (0.0, best_p, best_p);
    }
    let (q1, d1) = closest_pt_on_seg(a, c, d);
    let mut best = (d1, a, q1);
    let (q2, d2) = closest_pt_on_seg(b, c, d);
    if d2 < best.0 {
        best = (d2, b, q2);
    }
    let (p3, d3) = closest_pt_on_seg(c, a, b);
    if d3 < best.0 {
        best = (d3, p3, c);
    }
    let (p4, d4) = closest_pt_on_seg(d, a, b);
    if d4 < best.0 {
        best = (d4, p4, d);
    }
    best
}

/// Minimum Euclidean distance from point `p` to the filled polygon `poly` (`0.0` if inside),
/// returning `(dist_mm, closest_point_on_poly)`.
pub fn point_to_filled_poly_dist(p: [f64; 2], poly: &[[f64; 2]]) -> (f64, [f64; 2]) {
    let n = poly.len();
    if n < 3 {
        return (f64::INFINITY, p);
    }
    if point_in_polygon(p, poly) {
        return (0.0, p);
    }
    let mut best_d = f64::INFINITY;
    let mut best_q = poly[0];
    for i in 0..n {
        let (q, d) = closest_pt_on_seg(p, poly[i], poly[(i + 1) % n]);
        if d < best_d {
            best_d = d;
            best_q = q;
        }
    }
    (best_d, best_q)
}

/// Minimum Euclidean distance from segment `[a, b]` to the filled polygon `poly` (`0.0` if
/// intersecting or inside), returning `(dist_mm, witness_on_seg, witness_on_poly)`.
pub fn segment_to_filled_poly_dist(
    a: [f64; 2],
    b: [f64; 2],
    poly: &[[f64; 2]],
) -> (f64, [f64; 2], [f64; 2]) {
    let n = poly.len();
    if n < 3 {
        return (f64::INFINITY, a, a);
    }
    if point_in_polygon(a, poly) {
        return (0.0, a, a);
    }
    if point_in_polygon(b, poly) {
        return (0.0, b, b);
    }
    let mut best = (f64::INFINITY, a, poly[0]);
    for i in 0..n {
        let (d, p_ab, p_e) = seg_seg_closest(a, b, poly[i], poly[(i + 1) % n]);
        if d < best.0 {
            best = (d, p_ab, p_e);
            if d == 0.0 {
                return best;
            }
        }
    }
    let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    if point_in_polygon(mid, poly) {
        return (0.0, mid, mid);
    }
    best
}

/// Minimum Euclidean distance between two filled polygons `poly_a` and `poly_b` (`0.0` if
/// overlapping or nested), returning `(dist_mm, midpoint_witness)`.
pub fn filled_poly_to_filled_poly_dist(
    poly_a: &[[f64; 2]],
    poly_b: &[[f64; 2]],
) -> (f64, [f64; 2]) {
    let na = poly_a.len();
    let nb = poly_b.len();
    if na < 3 || nb < 3 {
        return (f64::INFINITY, [0.0, 0.0]);
    }
    if point_in_polygon(poly_a[0], poly_b) {
        return (0.0, poly_a[0]);
    }
    if point_in_polygon(poly_b[0], poly_a) {
        return (0.0, poly_b[0]);
    }
    let mut best_d = f64::INFINITY;
    let mut best_w = poly_a[0];
    for i in 0..na {
        let a0 = poly_a[i];
        let a1 = poly_a[(i + 1) % na];
        for j in 0..nb {
            let b0 = poly_b[j];
            let b1 = poly_b[(j + 1) % nb];
            let (d, pa, pb) = seg_seg_closest(a0, a1, b0, b1);
            if d < best_d {
                best_d = d;
                best_w = [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])];
                if d == 0.0 {
                    return (0.0, best_w);
                }
            }
        }
    }
    (best_d, best_w)
}

/// Resolves all [`DocZone`] entries in `doc` into [`ResolvedZone`] structs with canonical copper
/// layer indices and their current `fill` polygons.
pub fn resolve_doc_zones(doc: &PcbDoc) -> Result<Vec<ResolvedZone>, Vec<DfError>> {
    let mut out = Vec::with_capacity(doc.zones.len());
    for (i, z) in doc.zones.iter().enumerate() {
        let layer_index = doc.board.stackup.copper_index(&z.layer).ok_or_else(|| {
            vec![DfError::invalid(
                format!("zones[{i}].layer"),
                format!("layer '{}' not found in stackup", z.layer),
            )]
        })?;
        let islands = z
            .fill
            .as_ref()
            .map(|list| list.iter().filter(|p| p.len() >= 3).cloned().collect())
            .unwrap_or_default();
        out.push(ResolvedZone {
            id: z.id.clone(),
            net: z.net.clone(),
            layer_index,
            layer_name: z.layer.clone(),
            clearance_mm: z.clearance,
            min_width_mm: z.min_width,
            thermal_gap_mm: z.thermal.gap,
            thermal_spoke_mm: z.thermal.spoke,
            priority: z.priority,
            outline: z.poly.clone(),
            islands,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// World-space obstacle & anchor extraction from PcbDoc
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct WorldPad {
    /// `refdes.pad`
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    cos_neg: f64,
    sin_neg: f64,
    cos_pos: f64,
    sin_pos: f64,
    pub kind: PadKind,
    shape: PadShape,
    roundrect_ratio: f64,
    pub net_lc: String,
    pub layers: Vec<String>,
    pub drill: Option<f64>,
    pub bbox: [f64; 4],
}

impl WorldPad {
    /// Exact signed distance from world point `(px, py)` to this pad's true boundary
    /// (`< 0` inside pad, `0` on boundary, `> 0` outside pad).
    #[inline]
    pub(crate) fn signed_dist(&self, px: f64, py: f64) -> f64 {
        let dx = px - self.x;
        let dy = py - self.y;
        let lx = dx * self.cos_neg - dy * self.sin_neg;
        let ly = dx * self.sin_neg + dy * self.cos_neg;
        let hw = 0.5 * self.w;
        let hh = 0.5 * self.h;
        match self.shape {
            PadShape::Circle if (self.w - self.h).abs() < 1e-4 => lx.hypot(ly) - hw,
            PadShape::Oval | PadShape::Circle => {
                let r = hw.min(hh);
                if hw >= hh {
                    let e = hw - r;
                    let cx = lx.clamp(-e, e);
                    (lx - cx).hypot(ly) - r
                } else {
                    let e = hh - r;
                    let cy = ly.clamp(-e, e);
                    lx.hypot(ly - cy) - r
                }
            }
            PadShape::Rect => {
                let qx = lx.abs() - hw;
                let qy = ly.abs() - hh;
                qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)
            }
            PadShape::RoundRect => {
                let rc = self.w.min(self.h) * self.roundrect_ratio.clamp(0.0, 0.5);
                let ix = (hw - rc).max(0.0);
                let iy = (hh - rc).max(0.0);
                let qx = lx.abs() - ix;
                let qy = ly.abs() - iy;
                qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rc
            }
        }
    }

    #[inline]
    fn to_local(&self, px: f64, py: f64) -> [f64; 2] {
        let dx = px - self.x;
        let dy = py - self.y;
        [
            dx * self.cos_neg - dy * self.sin_neg,
            dx * self.sin_neg + dy * self.cos_neg,
        ]
    }

    #[inline]
    fn to_world(&self, lx: f64, ly: f64) -> [f64; 2] {
        [
            self.x + lx * self.cos_pos - ly * self.sin_pos,
            self.y + lx * self.sin_pos + ly * self.cos_pos,
        ]
    }
}

#[derive(Debug, Clone)]
struct WorldTrackSeg {
    layer: String,
    net_lc: String,
    a: [f64; 2],
    b: [f64; 2],
    half_w: f64,
}

/// A track that joins a pad it must stay apart from, found on the true pad shape.
#[derive(Debug, Clone)]
pub(crate) struct PadShort {
    pub net: String,
    pub pad: String,
    pub pad_net: String,
    pub layer: String,
    pub pos_mm: [f64; 2],
    pub gap_mm: f64,
}

/// Pins (lowercase refdes, lowercase pad number) whose pads are all plated through-holes on every
/// copper layer. A pin that mixes such pads with surface pads is left out.
pub(crate) fn plated_through_pins(doc: &PcbDoc) -> BTreeSet<(String, String)> {
    let cu_layers = doc.board.stackup.copper_layer_names();
    let mut pins: BTreeMap<(String, String), bool> = BTreeMap::new();
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        for pad in &fp.pads {
            let layers = expand_pad_copper_layers(&pad.layers, pad.kind, is_bottom, &cu_layers);
            let through =
                pad.kind == PadKind::ThruHole && cu_layers.iter().all(|cu| layers.contains(cu));
            *pins
                .entry((
                    part.refdes.trim().to_ascii_lowercase(),
                    pad.num.trim().to_ascii_lowercase(),
                ))
                .or_insert(true) &= through;
        }
    }
    pins.into_iter()
        .filter_map(|(pin, through)| through.then_some(pin))
        .collect()
}

/// Smallest signed distance from segment `[a, b]` to a pad, with the point on the segment where it
/// occurs. All pad shapes are convex, so the distance is convex along the segment.
fn segment_to_pad(a: [f64; 2], b: [f64; 2], pad: &WorldPad) -> (f64, [f64; 2]) {
    let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
    let dist = |t: f64| {
        let p = at(t);
        pad.signed_dist(p[0], p[1])
    };
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..80 {
        let (t1, t2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if dist(t1) <= dist(t2) {
            hi = t2;
        } else {
            lo = t1;
        }
    }
    [0.0, 1.0, 0.5 * (lo + hi)]
        .into_iter()
        .map(|t| (dist(t), at(t)))
        .fold((f64::INFINITY, a), |m, v| if v.0 < m.0 { v } else { m })
}

/// Tracks that join pads of another net, and connected tracks without a net that join two or more
/// terminals (pads of different nets, or unconnected pads, also of one part).
pub(crate) fn track_pad_shorts(doc: &PcbDoc) -> Result<Vec<PadShort>, Vec<DfError>> {
    const TOUCH_MM: f64 = 1e-9;
    let mut pads = extract_world_pads(doc, &doc.board.stackup.copper_layer_names())?;
    pads.retain(|p| p.kind != PadKind::NpThruHole);
    pads.sort_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0]));
    let widest = pads
        .iter()
        .map(|p| p.bbox[2] - p.bbox[0])
        .fold(0.0, f64::max);
    let mut segs = extract_world_tracks(doc)?;
    segs.sort_by(|a, b| a.a[0].min(a.b[0]).total_cmp(&b.a[0].min(b.b[0])));

    let hit = |s: &WorldTrackSeg, p: &WorldPad, d: f64, pos_mm: [f64; 2]| PadShort {
        net: s.net_lc.clone(),
        pad: p.label.clone(),
        pad_net: p.net_lc.clone(),
        layer: s.layer.clone(),
        pos_mm,
        gap_mm: d - s.half_w,
    };
    let mut out = Vec::new();
    // Contacts of tracks without a net, by index into `loose`
    let mut loose: Vec<&WorldTrackSeg> = Vec::new();
    let mut contacts: Vec<(usize, String, PadShort)> = Vec::new();
    for s in &segs {
        let x0 = s.a[0].min(s.b[0]) - s.half_w;
        let x1 = s.a[0].max(s.b[0]) + s.half_w;
        let y0 = s.a[1].min(s.b[1]) - s.half_w;
        let y1 = s.a[1].max(s.b[1]) + s.half_w;
        if s.net_lc.is_empty() {
            loose.push(s);
        }
        let first = pads.partition_point(|p| p.bbox[0] < x0 - widest);
        for p in pads[first..].iter().take_while(|p| p.bbox[0] <= x1) {
            let same_net = !s.net_lc.is_empty() && s.net_lc == p.net_lc;
            if same_net
                || p.bbox[2] < x0
                || p.bbox[1] > y1
                || p.bbox[3] < y0
                || !p.layers.contains(&s.layer)
            {
                continue;
            }
            let (d, pos) = segment_to_pad(s.a, s.b, p);
            if d - s.half_w > TOUCH_MM {
                continue;
            }
            if !s.net_lc.is_empty() {
                out.push(hit(s, p, d, pos));
            } else {
                let terminal = if p.net_lc.is_empty() {
                    format!("pad {}", p.label)
                } else {
                    format!("net {}", p.net_lc)
                };
                contacts.push((loose.len() - 1, terminal, hit(s, p, d, pos)));
            }
        }
    }

    // Tracks without a net that touch each other carry one signal
    let mut parent: Vec<usize> = (0..loose.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    if !contacts.is_empty() {
        let widest_half = loose.iter().map(|s| s.half_w).fold(0.0, f64::max);
        for (i, s) in loose.iter().enumerate() {
            let x1 = s.a[0].max(s.b[0]) + s.half_w;
            for (j, o) in loose.iter().enumerate().skip(i + 1) {
                if o.a[0].min(o.b[0]) > x1 + widest_half {
                    break;
                }
                if s.layer == o.layer
                    && seg_seg_closest(s.a, s.b, o.a, o.b).0 - s.half_w - o.half_w <= TOUCH_MM
                {
                    let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                    parent[rj] = ri;
                }
            }
        }
    }
    let mut terminals: HashMap<usize, Vec<String>> = HashMap::new();
    for (i, terminal, _) in &contacts {
        let list = terminals.entry(find(&mut parent, *i)).or_default();
        if !list.contains(terminal) {
            list.push(terminal.clone());
        }
    }
    for (i, _, short) in contacts {
        if terminals[&find(&mut parent, i)].len() > 1 {
            out.push(short);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct WorldVia {
    x: f64,
    y: f64,
    r: f64,
    net_lc: String,
    from_idx: usize,
    to_idx: usize,
}

impl WorldVia {
    #[inline]
    fn spans(&self, layer_idx: usize) -> bool {
        let lo = self.from_idx.min(self.to_idx);
        let hi = self.from_idx.max(self.to_idx);
        layer_idx >= lo && layer_idx <= hi
    }
}

fn flip_layer_name(layer: &str, is_bottom: bool) -> String {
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

fn expand_pad_copper_layers(
    raw_layers: &[String],
    kind: PadKind,
    is_bottom: bool,
    cu_layers: &[String],
) -> Vec<String> {
    if kind == PadKind::NpThruHole {
        // Non-plated mechanical holes affect all copper layers as obstacles
        return cu_layers.to_vec();
    }
    let mut out = Vec::new();
    let defaults: Vec<String> = if raw_layers.is_empty() {
        if kind == PadKind::ThruHole {
            vec!["*.Cu".to_string()]
        } else {
            vec!["F.Cu".to_string()]
        }
    } else {
        raw_layers.to_vec()
    };
    for l in &defaults {
        if l == "*.Cu" {
            for cu in cu_layers {
                if !out.contains(cu) {
                    out.push(cu.clone());
                }
            }
        } else {
            let flipped = flip_layer_name(l, is_bottom);
            if is_copper_layer(&flipped) && !out.contains(&flipped) {
                out.push(flipped);
            }
        }
    }
    out
}

pub(crate) fn extract_world_pads(
    doc: &PcbDoc,
    cu_layers: &[String],
) -> Result<Vec<WorldPad>, Vec<DfError>> {
    let mut pads = Vec::new();
    let mut issues = Vec::new();
    for (i, part) in doc.parts.iter().enumerate() {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            issues.push(DfError::invalid(
                format!("parts[{i}].footprint_ref"),
                format!(
                    "footprint '{}' not found in document footprints map",
                    part.footprint_ref
                ),
            ));
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        let prad = part.rot.to_radians();
        let (ps, pc) = prad.sin_cos();
        for rp in &fp.pads {
            let mx = if is_bottom { -rp.x } else { rp.x };
            let my = rp.y;
            let wx = part.x + mx * pc - my * ps;
            let wy = part.y + mx * ps + my * pc;
            let wrot = part.rot + if is_bottom { -rp.rot } else { rp.rot };
            let rrad = wrot.to_radians();
            let (sin_pos, cos_pos) = rrad.sin_cos();
            let (sin_neg, cos_neg) = (-sin_pos, cos_pos);
            let layers = expand_pad_copper_layers(&rp.layers, rp.kind, is_bottom, cu_layers);
            if layers.is_empty() {
                continue;
            }
            let net_lc = if rp.kind == PadKind::NpThruHole {
                String::new()
            } else {
                part.pad_nets
                    .get(&rp.num)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default()
            };
            let half_diag = 0.5 * rp.w.hypot(rp.h);
            pads.push(WorldPad {
                label: format!("{}.{}", part.refdes, rp.num),
                x: wx,
                y: wy,
                w: rp.w,
                h: rp.h,
                cos_neg,
                sin_neg,
                cos_pos,
                sin_pos,
                kind: rp.kind,
                shape: rp.shape,
                roundrect_ratio: rp.roundrect_ratio.unwrap_or(0.25),
                net_lc,
                layers,
                drill: rp.drill,
                bbox: [
                    wx - half_diag,
                    wy - half_diag,
                    wx + half_diag,
                    wy + half_diag,
                ],
            });
        }
    }
    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(pads)
}

fn extract_world_tracks(doc: &PcbDoc) -> Result<Vec<WorldTrackSeg>, Vec<DfError>> {
    let mut segs = Vec::with_capacity(doc.tracks.len());
    let mut issues = Vec::new();
    for (i, tr) in doc.tracks.iter().enumerate() {
        if doc.board.stackup.copper_index(&tr.layer).is_none() {
            issues.push(DfError::invalid(
                format!("tracks[{i}].layer"),
                format!("layer '{}' not found in stackup", tr.layer),
            ));
            continue;
        }
        let net_lc = tr.net.trim().to_ascii_lowercase();
        let half_w = 0.5 * tr.width;
        if let Some(mid) = tr.arc_mid {
            match sample_arc_points(tr.a, mid, tr.b, 8) {
                Ok(pts) => {
                    for w in pts.windows(2) {
                        let a = w[0];
                        let b = w[1];
                        segs.push(WorldTrackSeg {
                            layer: tr.layer.clone(),
                            net_lc: net_lc.clone(),
                            a,
                            b,
                            half_w,
                        });
                    }
                }
                Err(e) => {
                    issues.push(DfError::invalid(format!("tracks[{i}].arc_mid"), e));
                }
            }
        } else {
            segs.push(WorldTrackSeg {
                layer: tr.layer.clone(),
                net_lc,
                a: tr.a,
                b: tr.b,
                half_w,
            });
        }
    }
    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(segs)
}

fn extract_world_vias(doc: &PcbDoc) -> Result<Vec<WorldVia>, Vec<DfError>> {
    let mut out = Vec::with_capacity(doc.vias.len());
    let mut issues = Vec::new();
    for (i, v) in doc.vias.iter().enumerate() {
        let fi = doc.board.stackup.copper_index(&v.from);
        let ti = doc.board.stackup.copper_index(&v.to);
        if fi.is_none() {
            issues.push(DfError::invalid(
                format!("vias[{i}].from"),
                format!("layer '{}' not found in stackup", v.from),
            ));
        }
        if ti.is_none() {
            issues.push(DfError::invalid(
                format!("vias[{i}].to"),
                format!("layer '{}' not found in stackup", v.to),
            ));
        }
        let (Some(from_idx), Some(to_idx)) = (fi, ti) else {
            continue;
        };
        out.push(WorldVia {
            x: v.x,
            y: v.y,
            r: 0.5 * v.dia,
            net_lc: v.net.trim().to_ascii_lowercase(),
            from_idx,
            to_idx,
        });
    }
    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// High-speed SDF Grid + Exact 1D+1D Euclidean Distance Transform
// ---------------------------------------------------------------------------

struct SdfGrid {
    x0: f64,
    y0: f64,
    h: f64,
    nx: usize,
    ny: usize,
    val: Vec<f32>,
}

impl SdfGrid {
    fn new(x0: f64, y0: f64, h: f64, nx: usize, ny: usize, init: f32) -> Self {
        Self {
            x0,
            y0,
            h,
            nx,
            ny,
            val: vec![init; nx * ny],
        }
    }

    #[inline]
    fn idx(&self, ix: usize, iy: usize) -> usize {
        iy * self.nx + ix
    }

    #[inline]
    fn wx(&self, ix: usize) -> f64 {
        self.x0 + (ix as f64) * self.h
    }

    #[inline]
    fn wy(&self, iy: usize) -> f64 {
        self.y0 + (iy as f64) * self.h
    }

    /// Clamps world bbox `[min_x, min_y, max_x, max_y]` into inclusive grid node index ranges
    /// `(ix0, ix1, iy0, iy1)` inside `[1..nx-2] x [1..ny-2]` (preserving outer padding border).
    fn range_for_bbox(
        &self,
        min_x: f64,
        min_y: f64,
        max_x: f64,
        max_y: f64,
    ) -> Option<(usize, usize, usize, usize)> {
        if self.nx < 3 || self.ny < 3 {
            return None;
        }
        let ix0_f = ((min_x - self.x0) / self.h).floor() as isize;
        let ix1_f = ((max_x - self.x0) / self.h).ceil() as isize;
        let iy0_f = ((min_y - self.y0) / self.h).floor() as isize;
        let iy1_f = ((max_y - self.y0) / self.h).ceil() as isize;
        let max_ix = (self.nx - 2) as isize;
        let max_iy = (self.ny - 2) as isize;
        if ix1_f < 1 || ix0_f > max_ix || iy1_f < 1 || iy0_f > max_iy {
            return None;
        }
        Some((
            ix0_f.max(1) as usize,
            ix1_f.min(max_ix) as usize,
            iy0_f.max(1) as usize,
            iy1_f.min(max_iy) as usize,
        ))
    }

    /// Bilinear interpolation of `val` at world point `(x, y)`.
    fn sample(&self, x: f64, y: f64) -> f64 {
        let fx = (x - self.x0) / self.h;
        let fy = (y - self.y0) / self.h;
        if fx < 0.0 || fy < 0.0 || fx >= (self.nx - 1) as f64 || fy >= (self.ny - 1) as f64 {
            return -1.0;
        }
        let ix = fx.floor() as usize;
        let iy = fy.floor() as usize;
        let tx = fx - (ix as f64);
        let ty = fy - (iy as f64);
        let v00 = self.val[self.idx(ix, iy)] as f64;
        let v10 = self.val[self.idx(ix + 1, iy)] as f64;
        let v01 = self.val[self.idx(ix, iy + 1)] as f64;
        let v11 = self.val[self.idx(ix + 1, iy + 1)] as f64;
        let a = v00 + tx * (v10 - v00);
        let b = v01 + tx * (v11 - v01);
        a + ty * (b - a)
    }

    /// Enforces negative values on the 1-cell perimeter border so every Marching-Squares contour closes.
    fn enforce_border(&mut self) {
        let neg = -(self.h as f32);
        for ix in 0..self.nx {
            let b = self.idx(ix, 0);
            let t = self.idx(ix, self.ny - 1);
            self.val[b] = self.val[b].min(neg);
            self.val[t] = self.val[t].min(neg);
        }
        for iy in 0..self.ny {
            let l = self.idx(0, iy);
            let r = self.idx(self.nx - 1, iy);
            self.val[l] = self.val[l].min(neg);
            self.val[r] = self.val[r].min(neg);
        }
    }
}

/// Scanline-fills a simple (or keyhole-bridged) polygon into a boolean bit-vector over grid nodes.
fn rasterize_polygon_mask(grid: &SdfGrid, poly: &[[f64; 2]]) -> Vec<u8> {
    let mut mask = vec![0u8; grid.nx * grid.ny];
    let n = poly.len();
    if n < 3 {
        return mask;
    }
    let Some([pmin_x, pmin_y, pmax_x, pmax_y]) = polygon_bbox(poly) else {
        return mask;
    };
    let Some((_ix0, _ix1, iy0, iy1)) = grid.range_for_bbox(pmin_x, pmin_y, pmax_x, pmax_y) else {
        return mask;
    };

    let mut xs: Vec<f64> = Vec::with_capacity(32);
    for iy in iy0..=iy1 {
        let y = grid.wy(iy);
        xs.clear();
        for i in 0..n {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            if (a[1] > y) != (b[1] > y) {
                let x_int = a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                xs.push(x_int);
            }
        }
        if xs.len() < 2 {
            continue;
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        let row_off = iy * grid.nx;
        let mut k = 0usize;
        while k + 1 < xs.len() {
            let xa = xs[k];
            let xb = xs[k + 1];
            let c0 = (((xa - grid.x0) / grid.h).ceil() as isize).max(1) as usize;
            let c1 = (((xb - grid.x0) / grid.h).floor() as isize).min((grid.nx - 2) as isize);
            if (c0 as isize) <= c1 {
                mask[row_off + c0..=row_off + (c1 as usize)].fill(1);
            }
            k += 2;
        }
    }
    mask
}

/// Computes bounded signed distance (`> 0` inside `poly`, `< 0` outside `poly`, clamped to `±band`)
/// and intersects it into `grid` via `min`.
fn intersect_polygon_sdf(grid: &mut SdfGrid, poly: &[[f64; 2]], inset: f64, band: f64) {
    let n = poly.len();
    if n < 3 {
        return;
    }
    let mask = rasterize_polygon_mask(grid, poly);
    let r_cap = (band + inset).max(2.0 * grid.h);
    let cap_f32 = r_cap as f32;

    // First initialize a signed distance buffer: +cap inside, -cap outside
    let mut local = vec![-cap_f32; grid.nx * grid.ny];
    for (i, &m) in mask.iter().enumerate() {
        if m != 0 {
            local[i] = cap_f32;
        }
    }

    // Refine exact distance to polygon edges only within band `r_cap` around each edge
    let reach = r_cap + grid.h;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let Some((ix0, ix1, iy0, iy1)) = grid.range_for_bbox(
            a[0].min(b[0]) - reach,
            a[1].min(b[1]) - reach,
            a[0].max(b[0]) + reach,
            a[1].max(b[1]) + reach,
        ) else {
            continue;
        };
        let abx = b[0] - a[0];
        let aby = b[1] - a[1];
        let l2 = abx * abx + aby * aby;
        for iy in iy0..=iy1 {
            let py = grid.wy(iy);
            let row_off = iy * grid.nx;
            for ix in ix0..=ix1 {
                let px = grid.wx(ix);
                let d = if l2 <= 1e-24 {
                    (px - a[0]).hypot(py - a[1])
                } else {
                    let t = (((px - a[0]) * abx + (py - a[1]) * aby) / l2).clamp(0.0, 1.0);
                    (px - (a[0] + t * abx)).hypot(py - (a[1] + t * aby))
                };
                let idx = row_off + ix;
                let signed = if mask[idx] != 0 {
                    d as f32
                } else {
                    -(d as f32)
                };
                if signed.abs() < local[idx].abs() {
                    local[idx] = signed;
                }
            }
        }
    }

    let inset_f32 = inset as f32;
    for (dst, &s) in grid.val.iter_mut().zip(local.iter()) {
        *dst = (*dst).min(s - inset_f32);
    }
}

/// Subtracts a polygon obstacle inflated by `clearance` from `grid` (i.e., `val = min(val, dist_outside - clearance)`).
fn subtract_polygon_obstacle(grid: &mut SdfGrid, poly: &[[f64; 2]], clearance: f64, band: f64) {
    let n = poly.len();
    if n < 3 {
        return;
    }
    let Some([pmin_x, pmin_y, pmax_x, pmax_y]) = polygon_bbox(poly) else {
        return;
    };
    let reach = clearance + band + grid.h;
    if grid
        .range_for_bbox(
            pmin_x - reach,
            pmin_y - reach,
            pmax_x + reach,
            pmax_y + reach,
        )
        .is_none()
    {
        return;
    }
    let mask = rasterize_polygon_mask(grid, poly);
    let inside_val = -(clearance + band) as f32;
    for (i, &m) in mask.iter().enumerate() {
        if m != 0 {
            grid.val[i] = grid.val[i].min(inside_val);
        }
    }
    let clr_f32 = clearance as f32;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let Some((ix0, ix1, iy0, iy1)) = grid.range_for_bbox(
            a[0].min(b[0]) - reach,
            a[1].min(b[1]) - reach,
            a[0].max(b[0]) + reach,
            a[1].max(b[1]) + reach,
        ) else {
            continue;
        };
        let abx = b[0] - a[0];
        let aby = b[1] - a[1];
        let l2 = abx * abx + aby * aby;
        for iy in iy0..=iy1 {
            let py = grid.wy(iy);
            let row_off = iy * grid.nx;
            for ix in ix0..=ix1 {
                let idx = row_off + ix;
                if mask[idx] != 0 {
                    continue;
                }
                let px = grid.wx(ix);
                let d = if l2 <= 1e-24 {
                    (px - a[0]).hypot(py - a[1])
                } else {
                    let t = (((px - a[0]) * abx + (py - a[1]) * aby) / l2).clamp(0.0, 1.0);
                    (px - (a[0] + t * abx)).hypot(py - (a[1] + t * aby))
                };
                let s = (d as f32) - clr_f32;
                if s < grid.val[idx] {
                    grid.val[idx] = s;
                }
            }
        }
    }
}

/// Subtracts a circular obstacle (`center`, `radius`) inflated by `clearance`.
fn subtract_circle_obstacle(
    grid: &mut SdfGrid,
    center: [f64; 2],
    radius: f64,
    clearance: f64,
    band: f64,
) {
    let eff_r = radius + clearance;
    let reach = eff_r + band + grid.h;
    let Some((ix0, ix1, iy0, iy1)) = grid.range_for_bbox(
        center[0] - reach,
        center[1] - reach,
        center[0] + reach,
        center[1] + reach,
    ) else {
        return;
    };
    let eff_r_f32 = eff_r as f32;
    for iy in iy0..=iy1 {
        let dy = grid.wy(iy) - center[1];
        let dy2 = dy * dy;
        let row_off = iy * grid.nx;
        for ix in ix0..=ix1 {
            let dx = grid.wx(ix) - center[0];
            let d = (dx * dx + dy2).sqrt() as f32 - eff_r_f32;
            let idx = row_off + ix;
            if d < grid.val[idx] {
                grid.val[idx] = d;
            }
        }
    }
}

/// Subtracts a capsule segment (`a`, `b`, `half_w`) inflated by `clearance`.
fn subtract_capsule_obstacle(
    grid: &mut SdfGrid,
    a: [f64; 2],
    b: [f64; 2],
    half_w: f64,
    clearance: f64,
    band: f64,
) {
    let eff_r = half_w + clearance;
    let reach = eff_r + band + grid.h;
    let Some((ix0, ix1, iy0, iy1)) = grid.range_for_bbox(
        a[0].min(b[0]) - reach,
        a[1].min(b[1]) - reach,
        a[0].max(b[0]) + reach,
        a[1].max(b[1]) + reach,
    ) else {
        return;
    };
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let l2 = abx * abx + aby * aby;
    let eff_r_f32 = eff_r as f32;
    for iy in iy0..=iy1 {
        let py = grid.wy(iy);
        let row_off = iy * grid.nx;
        for ix in ix0..=ix1 {
            let px = grid.wx(ix);
            let d = if l2 <= 1e-24 {
                (px - a[0]).hypot(py - a[1])
            } else {
                let t = (((px - a[0]) * abx + (py - a[1]) * aby) / l2).clamp(0.0, 1.0);
                (px - (a[0] + t * abx)).hypot(py - (a[1] + t * aby))
            };
            let s = (d as f32) - eff_r_f32;
            let idx = row_off + ix;
            if s < grid.val[idx] {
                grid.val[idx] = s;
            }
        }
    }
}

/// Subtracts a world pad (using its exact shape) inflated by `clearance`.
fn subtract_pad_obstacle(grid: &mut SdfGrid, pad: &WorldPad, clearance: f64, band: f64) {
    let reach = clearance + band + grid.h;
    let Some((ix0, ix1, iy0, iy1)) = grid.range_for_bbox(
        pad.bbox[0] - reach,
        pad.bbox[1] - reach,
        pad.bbox[2] + reach,
        pad.bbox[3] + reach,
    ) else {
        return;
    };
    let clr_f32 = clearance as f32;
    for iy in iy0..=iy1 {
        let py = grid.wy(iy);
        let row_off = iy * grid.nx;
        for ix in ix0..=ix1 {
            let px = grid.wx(ix);
            let s = (pad.signed_dist(px, py) as f32) - clr_f32;
            let idx = row_off + ix;
            if s < grid.val[idx] {
                grid.val[idx] = s;
            }
        }
    }
}

/// Exact 1D squared Euclidean distance transform (Felzenszwalb & Huttenlocher, 2012).
fn edt_1d(f: &[f32], out: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        let fq = f[q];
        if fq >= 1e20 {
            continue;
        }
        let qf = q as f32;
        loop {
            let vk = v[k];
            let fvk = f[vk];
            if fvk >= 1e20 {
                // Replace sentinel at k = 0
                v[k] = q;
                z[k] = f32::NEG_INFINITY;
                z[k + 1] = f32::INFINITY;
                break;
            }
            let vkf = vk as f32;
            let s = ((fq + qf * qf) - (fvk + vkf * vkf)) / (2.0 * (qf - vkf));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f32::NEG_INFINITY;
                    z[1] = f32::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }
    let mut kk = 0usize;
    for (q, dst) in out.iter_mut().enumerate().take(n) {
        let qf = q as f32;
        while z[kk + 1] < qf {
            kk += 1;
        }
        let vk = v[kk];
        let fvk = f[vk];
        if fvk >= 1e20 {
            *dst = 1e24;
        } else {
            let d = qf - (vk as f32);
            *dst = d * d + fvk;
        }
    }
}

/// Applies morphological opening with radius `r = 0.5 * min_width` to eliminate slivers/necks
/// narrower than `min_width` while keeping exact straight-edge boundaries via `min(sdf, opened)`.
fn apply_min_width_opening(grid: &mut SdfGrid, min_width: f64) {
    let r = 0.5 * min_width;
    if r <= 1e-6 {
        return;
    }
    let nx = grid.nx;
    let ny = grid.ny;
    let total = nx * ny;
    let r_erode = (r - 1e-5) as f32;

    // Seed squared distance = 0 at eroded core cells (`val >= r_erode`), INF elsewhere
    let mut has_core = false;
    let mut dt = vec![1e24_f32; total];
    for (i, &val) in grid.val.iter().enumerate() {
        if val >= r_erode {
            dt[i] = 0.0;
            has_core = true;
        }
    }
    if !has_core {
        // Nothing satisfies min_width
        let neg = -(grid.h as f32);
        for v in &mut grid.val {
            *v = (*v).min(neg);
        }
        return;
    }

    let max_dim = nx.max(ny);
    let mut f_buf = vec![0.0_f32; max_dim];
    let mut o_buf = vec![0.0_f32; max_dim];
    let mut v_buf = vec![0usize; max_dim];
    let mut z_buf = vec![0.0_f32; max_dim + 1];

    // Pass 1: along rows (X)
    for iy in 0..ny {
        let row = iy * nx;
        f_buf[..nx].copy_from_slice(&dt[row..row + nx]);
        edt_1d(
            &f_buf[..nx],
            &mut o_buf[..nx],
            &mut v_buf[..nx],
            &mut z_buf[..=nx],
        );
        dt[row..row + nx].copy_from_slice(&o_buf[..nx]);
    }
    // Pass 2: along columns (Y)
    for ix in 0..nx {
        for (iy, dst) in f_buf.iter_mut().enumerate().take(ny) {
            *dst = dt[iy * nx + ix];
        }
        edt_1d(
            &f_buf[..ny],
            &mut o_buf[..ny],
            &mut v_buf[..ny],
            &mut z_buf[..=ny],
        );
        for (iy, &val) in o_buf.iter().enumerate().take(ny) {
            dt[iy * nx + ix] = val;
        }
    }

    // Dilate back by `r + h` and intersect with original SDF so valid boundaries stay exact.
    let h_f32 = grid.h as f32;
    let r_dilate = (r + grid.h) as f32;
    for (v, &d2) in grid.val.iter_mut().zip(dt.iter()) {
        let dist_mm = if d2 >= 1e20 {
            1e12_f32
        } else {
            d2.sqrt() * h_f32
        };
        let opened = r_dilate - dist_mm;
        if opened < *v {
            *v = opened;
        }
    }
}

// ---------------------------------------------------------------------------
// Marching Squares Contour Extraction (exact linear interpolation + asymptotic decider)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum EdgeKey {
    /// Horizontal grid edge between `(ix, iy)` and `(ix + 1, iy)`.
    Horiz(usize, usize),
    /// Vertical grid edge between `(ix, iy)` and `(ix, iy + 1)`.
    Vert(usize, usize),
}

fn extract_marching_squares_loops(grid: &SdfGrid) -> Vec<Vec<[f64; 2]>> {
    let nx = grid.nx;
    let ny = grid.ny;
    if nx < 3 || ny < 3 {
        return Vec::new();
    }

    // Avoid exact zeros so every grid node is strictly positive (inside) or negative (outside).
    let val_at = |ix: usize, iy: usize| -> f64 {
        let v = grid.val[iy * nx + ix] as f64;
        if v == 0.0 {
            -1e-7
        } else {
            v
        }
    };

    let edge_point = |key: EdgeKey| -> [f64; 2] {
        match key {
            EdgeKey::Horiz(ix, iy) => {
                let v0 = val_at(ix, iy);
                let v1 = val_at(ix + 1, iy);
                let t = (v0 / (v0 - v1)).clamp(1e-5, 1.0 - 1e-5);
                [grid.wx(ix) + t * grid.h, grid.wy(iy)]
            }
            EdgeKey::Vert(ix, iy) => {
                let v0 = val_at(ix, iy);
                let v1 = val_at(ix, iy + 1);
                let t = (v0 / (v0 - v1)).clamp(1e-5, 1.0 - 1e-5);
                [grid.wx(ix), grid.wy(iy) + t * grid.h]
            }
        }
    };

    // Directed contour segments oriented with copper (val > 0) strictly on the LEFT.
    // Because every crossed grid edge is entered from one cell and exited to the adjacent cell,
    // each EdgeKey has out-degree 1 and in-degree 1!
    let mut next_edge: HashMap<EdgeKey, EdgeKey> = HashMap::new();

    for iy in 0..(ny - 1) {
        for ix in 0..(nx - 1) {
            let v_bl = val_at(ix, iy);
            let v_br = val_at(ix + 1, iy);
            let v_tr = val_at(ix + 1, iy + 1);
            let v_tl = val_at(ix, iy + 1);

            let mask = ((v_bl > 0.0) as u8)
                | (((v_br > 0.0) as u8) << 1)
                | (((v_tr > 0.0) as u8) << 2)
                | (((v_tl > 0.0) as u8) << 3);

            if mask == 0 || mask == 15 {
                continue;
            }

            let e_bot = EdgeKey::Horiz(ix, iy);
            let e_right = EdgeKey::Vert(ix + 1, iy);
            let e_top = EdgeKey::Horiz(ix, iy + 1);
            let e_left = EdgeKey::Vert(ix, iy);

            // Directed segment `from -> to` leaves positive corners on the LEFT of `(to - from)`,
            // yielding CCW outer boundaries (signed_area > 0) and CW internal holes (signed_area < 0).
            match mask {
                1 => {
                    next_edge.insert(e_bot, e_left);
                }
                2 => {
                    next_edge.insert(e_right, e_bot);
                }
                3 => {
                    next_edge.insert(e_right, e_left);
                }
                4 => {
                    next_edge.insert(e_top, e_right);
                }
                5 => {
                    // Saddle: BL & TR positive
                    let center = 0.25 * (v_bl + v_br + v_tr + v_tl);
                    if center > 0.0 {
                        // Connect positive regions (BR & TL separated)
                        next_edge.insert(e_top, e_left);
                        next_edge.insert(e_bot, e_right);
                    } else {
                        // Separate positive corners
                        next_edge.insert(e_bot, e_left);
                        next_edge.insert(e_top, e_right);
                    }
                }
                6 => {
                    next_edge.insert(e_top, e_bot);
                }
                7 => {
                    next_edge.insert(e_top, e_left);
                }
                8 => {
                    next_edge.insert(e_left, e_top);
                }
                9 => {
                    next_edge.insert(e_bot, e_top);
                }
                10 => {
                    // Saddle: BR & TL positive
                    let center = 0.25 * (v_bl + v_br + v_tr + v_tl);
                    if center > 0.0 {
                        // Connect positive regions (BL & TR separated)
                        next_edge.insert(e_left, e_bot);
                        next_edge.insert(e_right, e_top);
                    } else {
                        // Separate positive corners
                        next_edge.insert(e_right, e_bot);
                        next_edge.insert(e_left, e_top);
                    }
                }
                11 => {
                    next_edge.insert(e_right, e_top);
                }
                12 => {
                    next_edge.insert(e_left, e_right);
                }
                13 => {
                    next_edge.insert(e_bot, e_right);
                }
                14 => {
                    next_edge.insert(e_left, e_bot);
                }
                _ => {}
            }
        }
    }

    // Stitch directed edges deterministically by sorting keys first
    let mut keys: Vec<EdgeKey> = next_edge.keys().copied().collect();
    keys.sort_by_key(|k| match *k {
        EdgeKey::Horiz(x, y) => (0u8, y, x),
        EdgeKey::Vert(x, y) => (1u8, y, x),
    });

    let mut visited: HashMap<EdgeKey, bool> = HashMap::with_capacity(keys.len());
    let mut loops = Vec::new();

    for start in keys {
        if visited.get(&start).copied().unwrap_or(false) {
            continue;
        }
        let mut ring = Vec::new();
        let mut cur = start;
        let max_steps = next_edge.len() + 2;
        for _ in 0..max_steps {
            if visited.insert(cur, true).unwrap_or(false) {
                break;
            }
            ring.push(edge_point(cur));
            match next_edge.get(&cur) {
                Some(&nxt) => {
                    cur = nxt;
                    if cur == start {
                        break;
                    }
                }
                None => break,
            }
        }
        if ring.len() >= 3 && cur == start {
            loops.push(ring);
        }
    }
    loops
}

// ---------------------------------------------------------------------------
// Contour Simplification (Douglas-Peucker on closed ring)
// ---------------------------------------------------------------------------

fn dp_range(pts: &[[f64; 2]], start: usize, end: usize, tol: f64, keep: &mut [bool]) {
    if end <= start + 1 {
        return;
    }
    let a = pts[start];
    let b = pts[end];
    let mut max_d = -1.0_f64;
    let mut max_i = start;
    for (i, &p) in pts.iter().enumerate().take(end).skip(start + 1) {
        let d = point_to_segment_dist(p, a, b);
        if d > max_d {
            max_d = d;
            max_i = i;
        }
    }
    if max_d > tol && max_i > start && max_i < end {
        keep[max_i] = true;
        dp_range(pts, start, max_i, tol, keep);
        dp_range(pts, max_i, end, tol, keep);
    }
}

fn simplify_closed_ring(ring: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    // 1. Deduplicate near-identical consecutive points
    let mut dedup: Vec<[f64; 2]> = Vec::with_capacity(ring.len());
    for &p in ring {
        if dedup.last().is_none_or(|&q| dist2(q, p) > 1e-6) {
            dedup.push(p);
        }
    }
    if dedup.len() >= 2 && dist2(dedup[0], *dedup.last().unwrap()) <= 1e-6 {
        dedup.pop();
    }
    let n = dedup.len();
    if n <= 3 {
        return dedup;
    }

    // 2. Pick two farthest anchor vertices (leftmost and rightmost) so DP splits the ring cleanly
    let mut i_min = 0usize;
    let mut i_max = 0usize;
    for (i, &[x, y]) in dedup.iter().enumerate() {
        if x < dedup[i_min][0] || (x == dedup[i_min][0] && y < dedup[i_min][1]) {
            i_min = i;
        }
        if x > dedup[i_max][0] || (x == dedup[i_max][0] && y > dedup[i_max][1]) {
            i_max = i;
        }
    }
    if i_min == i_max {
        return dedup;
    }

    // Rotate so i_min is at index 0
    let mut rot = Vec::with_capacity(n + 1);
    for k in 0..n {
        rot.push(dedup[(i_min + k) % n]);
    }
    let split = (i_max + n - i_min) % n;
    rot.push(rot[0]);

    let mut keep = vec![false; n + 1];
    keep[0] = true;
    keep[split] = true;
    keep[n] = true;
    dp_range(&rot, 0, split, tol, &mut keep);
    dp_range(&rot, split, n, tol, &mut keep);

    let mut out: Vec<[f64; 2]> = Vec::new();
    for i in 0..n {
        if keep[i] {
            out.push(rot[i]);
        }
    }

    // 3. Final collinear cleanup across wrap-around
    let mut changed = true;
    while changed && out.len() > 3 {
        changed = false;
        let m = out.len();
        let mut next_out = Vec::with_capacity(m);
        for i in 0..m {
            let prev = out[(i + m - 1) % m];
            let cur = out[i];
            let nxt = out[(i + 1) % m];
            if point_to_segment_dist(cur, prev, nxt) <= tol * 0.5 {
                changed = true;
            } else {
                next_out.push(cur);
            }
        }
        if next_out.len() >= 3 {
            out = next_out;
        } else {
            break;
        }
    }

    // Round to 0.0001 mm (0.1 um) for clean JSON / Gerber / KiCad output
    for p in &mut out {
        p[0] = (p[0] * 1e4).round() * 1e-4;
        p[1] = (p[1] * 1e4).round() * 1e-4;
        if p[0] == 0.0 {
            p[0] = 0.0;
        }
        if p[1] == 0.0 {
            p[1] = 0.0;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Island Hierarchy & Horizontal Cut-In Hole Bridging
// ---------------------------------------------------------------------------

struct RawIsland {
    outer: Vec<[f64; 2]>,
    holes: Vec<Vec<[f64; 2]>>,
    area_mm2: f64,
}

impl RawIsland {
    fn contains_point(&self, p: [f64; 2]) -> bool {
        if !point_in_polygon(p, &self.outer) {
            return false;
        }
        for h in &self.holes {
            if point_in_polygon(p, h) {
                return false;
            }
        }
        true
    }

    fn dist_to_point(&self, p: [f64; 2]) -> f64 {
        if self.contains_point(p) {
            return 0.0;
        }
        let mut best = f64::INFINITY;
        for i in 0..self.outer.len() {
            best = best.min(point_to_segment_dist(
                p,
                self.outer[i],
                self.outer[(i + 1) % self.outer.len()],
            ));
        }
        for h in &self.holes {
            for i in 0..h.len() {
                best = best.min(point_to_segment_dist(p, h[i], h[(i + 1) % h.len()]));
            }
        }
        best
    }

    fn dist_to_segment(&self, a: [f64; 2], b: [f64; 2]) -> f64 {
        if self.contains_point(a) || self.contains_point(b) {
            return 0.0;
        }
        let mut best = f64::INFINITY;
        for i in 0..self.outer.len() {
            best = best.min(
                seg_seg_closest(a, b, self.outer[i], self.outer[(i + 1) % self.outer.len()]).0,
            );
            if best == 0.0 {
                return 0.0;
            }
        }
        for h in &self.holes {
            for i in 0..h.len() {
                best = best.min(seg_seg_closest(a, b, h[i], h[(i + 1) % h.len()]).0);
                if best == 0.0 {
                    return 0.0;
                }
            }
        }
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        if self.contains_point(mid) {
            return 0.0;
        }
        best
    }
}

fn group_loops_into_islands(loops: Vec<Vec<[f64; 2]>>) -> Vec<RawIsland> {
    let mut outers: Vec<(Vec<[f64; 2]>, f64)> = Vec::new();
    let mut holes: Vec<(Vec<[f64; 2]>, f64)> = Vec::new();

    for ring in loops {
        if ring.len() < 3 {
            continue;
        }
        let sa = polygon_signed_area_mm2(&ring);
        if sa.abs() < 1e-5 {
            continue;
        }
        if sa > 0.0 {
            outers.push((ring, sa));
        } else {
            holes.push((ring, sa));
        }
    }

    let mut islands: Vec<RawIsland> = outers
        .into_iter()
        .map(|(outer, area)| RawIsland {
            outer,
            holes: Vec::new(),
            area_mm2: area,
        })
        .collect();

    // Assign each CW hole to the smallest-area CCW outer ring that contains it.
    for (hole, h_signed_area) in holes {
        let probe = hole[0];
        let mut parent_idx: Option<usize> = None;
        let mut parent_area = f64::INFINITY;
        for (idx, isl) in islands.iter().enumerate() {
            if isl.area_mm2 < parent_area && point_in_polygon(probe, &isl.outer) {
                parent_area = isl.area_mm2;
                parent_idx = Some(idx);
            }
        }
        if let Some(pi) = parent_idx {
            islands[pi].area_mm2 += h_signed_area;
            islands[pi].holes.push(hole);
        }
    }

    islands
}

/// Returns `true` if direction `dir` points into the interior (left-hand) wedge of a CCW polygon
/// at vertex `v` between predecessor `prev` and successor `next`.
fn dir_in_interior_wedge(prev: [f64; 2], v: [f64; 2], next: [f64; 2], dir: [f64; 2]) -> bool {
    let e1 = [prev[0] - v[0], prev[1] - v[1]];
    let e2 = [next[0] - v[0], next[1] - v[1]];
    let cross = |u: [f64; 2], w: [f64; 2]| u[0] * w[1] - u[1] * w[0];
    let turn = orient2d(prev, v, next);
    if turn >= -1e-12 {
        // Convex or straight corner: interior is CCW from e2 to e1
        cross(e2, dir) >= -1e-12 && cross(dir, e1) >= -1e-12
    } else {
        // Reflex corner: interior spans > 180 deg
        cross(e2, dir) >= -1e-12 || cross(dir, e1) >= -1e-12
    }
}

/// Merges all CW holes into a CCW outer ring using strictly horizontal cut-in bridges from each
/// hole's rightmost vertex to the nearest `+X` intersection on the current boundary.
///
/// Guarantees:
/// - Exact signed area preservation: `signed_area(merged) == area(outer) - sum(area(holes))`
/// - Exact `point_in_polygon` preservation (horizontal bridge edges are never crossed by scanlines)
/// - Single self-contained CCW ring compatible with Canvas2D, Gerber `G36*`, KiCad `filled_polygon`.
pub fn bridge_holes_into_outer(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) -> Vec<[f64; 2]> {
    let mut merged = outer.to_vec();
    if holes.is_empty() {
        return merged;
    }

    // Ensure outer is CCW
    if polygon_signed_area_mm2(&merged) < 0.0 {
        merged.reverse();
    }

    // Prepare holes (ensure CW) and sort by descending rightmost vertex X (ties by Y)
    let mut ordered: Vec<(Vec<[f64; 2]>, usize, [f64; 2])> = holes
        .iter()
        .filter(|h| h.len() >= 3)
        .map(|h| {
            let mut hr = h.clone();
            if polygon_signed_area_mm2(&hr) > 0.0 {
                hr.reverse();
            }
            let mut m_idx = 0usize;
            for (i, &p) in hr.iter().enumerate() {
                if p[0] > hr[m_idx][0] || (p[0] == hr[m_idx][0] && p[1] > hr[m_idx][1]) {
                    m_idx = i;
                }
            }
            let m_pt = hr[m_idx];
            (hr, m_idx, m_pt)
        })
        .collect();

    ordered.sort_by(|a, b| {
        b.2[0]
            .total_cmp(&a.2[0])
            .then_with(|| b.2[1].total_cmp(&a.2[1]))
    });

    for (hole, m_idx, m_pt) in ordered {
        let [mx, my] = m_pt;
        let n = merged.len();

        // Find the closest intersection of horizontal ray `(mx, my) -> +X` with `merged`.
        // Prefer edge interiors or vertices whose interior wedge accepts `(-1, 0)`.
        let mut best_x = f64::INFINITY;
        // (edge_index, hit_is_vertex_a, hit_point)
        let mut best_hit: Option<(usize, bool, [f64; 2])> = None;

        for i in 0..n {
            let a = merged[i];
            let b = merged[(i + 1) % n];
            let dy = b[1] - a[1];

            // Skip strictly horizontal edges (ray can only graze them; vertex hits are handled on non-horizontal edges)
            if dy.abs() <= 1e-12 {
                continue;
            }
            let min_y = a[1].min(b[1]);
            let max_y = a[1].max(b[1]);
            if my < min_y - 1e-12 || my > max_y + 1e-12 {
                continue;
            }
            let t = ((my - a[1]) / dy).clamp(0.0, 1.0);
            let ix = a[0] + t * (b[0] - a[0]);
            if ix < mx - 1e-9 {
                continue;
            }

            let at_a = t <= 1e-9;
            let at_b = t >= 1.0 - 1e-9;
            let (cand_idx, is_vertex, hit_pt) = if at_a {
                let prev = merged[(i + n - 1) % n];
                let next = b;
                if !dir_in_interior_wedge(prev, a, next, [-1.0, 0.0]) {
                    continue;
                }
                (i, true, a)
            } else if at_b {
                let v_idx = (i + 1) % n;
                let prev = a;
                let next = merged[(v_idx + 1) % n];
                if !dir_in_interior_wedge(prev, b, next, [-1.0, 0.0]) {
                    continue;
                }
                (v_idx, true, b)
            } else {
                // Interior of edge `a -> b`: copper is on the LEFT, so the first boundary hit
                // going `+X` from inside copper has `b.y > a.y` (upward edge).
                if dy < 0.0 {
                    continue;
                }
                (i, false, [ix, my])
            };

            if ix < best_x - 1e-9 {
                best_x = ix;
                best_hit = Some((cand_idx, is_vertex, hit_pt));
            }
        }

        // Fallback if numerical tie missed strict wedge test: find nearest vertex of `merged` with x >= mx
        if best_hit.is_none() {
            let mut fb_d = f64::INFINITY;
            let mut fb_idx = 0usize;
            for (i, &p) in merged.iter().enumerate() {
                let d = dist2(p, m_pt);
                if d < fb_d {
                    fb_d = d;
                    fb_idx = i;
                }
            }
            best_hit = Some((fb_idx, true, merged[fb_idx]));
        }

        let (hit_idx, is_vertex, hit_pt) = best_hit.unwrap();

        // Build rotated hole sequence starting and ending at `m_pt`
        let hn = hole.len();
        let mut h_seq = Vec::with_capacity(hn + 1);
        for k in 0..=hn {
            h_seq.push(hole[(m_idx + k) % hn]);
        }

        let mut next_merged = Vec::with_capacity(n + hn + 3);
        if is_vertex {
            // Splice at vertex `hit_idx`: ... V -> M -> H... -> M -> V -> ...
            next_merged.extend_from_slice(&merged[..=hit_idx]);
            next_merged.extend_from_slice(&h_seq);
            next_merged.push(hit_pt);
            next_merged.extend_from_slice(&merged[hit_idx + 1..]);
        } else {
            // Splice on edge `(hit_idx, hit_idx + 1)`: ... A -> I -> M -> H... -> M -> I -> B ...
            next_merged.extend_from_slice(&merged[..=hit_idx]);
            next_merged.push(hit_pt);
            next_merged.extend_from_slice(&h_seq);
            next_merged.push(hit_pt);
            next_merged.extend_from_slice(&merged[hit_idx + 1..]);
        }
        merged = next_merged;
    }

    merged
}

// ---------------------------------------------------------------------------
// Core Copper Pour Computation (`fill_doc_zones`)
// ---------------------------------------------------------------------------

/// Computes and stores the filled copper pour polygons (`DocZone.fill`) for every zone in `doc`,
/// processing zones in descending `priority` order (tie-breaking by document order).
pub fn fill_doc_zones(
    doc: &mut PcbDoc,
    config: &ZoneFillConfig,
) -> Result<ZoneFillReport, Vec<DfError>> {
    let t0 = Instant::now();
    let cfg_issues = config.issues();
    if !cfg_issues.is_empty() {
        return Err(cfg_issues);
    }
    doc.validate()?;

    if doc.zones.is_empty() {
        return Ok(ZoneFillReport {
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            total_zones: 0,
            total_islands: 0,
            total_removed_islands: 0,
            total_copper_area_mm2: 0.0,
            zones: Vec::new(),
        });
    }

    let outline_poly = outline_segments_to_ccw_polygon(&doc.board.outline, 16)
        .map_err(|e| vec![DfError::invalid("board.outline", e)])?;
    let Some(board_bbox) = polygon_bbox(&outline_poly) else {
        return Err(vec![DfError::invalid(
            "board.outline",
            "empty board outline",
        )]);
    };

    let mut cutouts: Vec<BoardCutout> = Vec::with_capacity(doc.board.cutouts.len());
    for c in &doc.board.cutouts {
        cutouts.push(c.to_board_cutout().map_err(|e| vec![e])?);
    }
    let board = Board::new(PcbBoardConfig {
        name: doc.name.clone(),
        stackup: doc
            .board
            .stackup
            .to_stackup_config(Some(doc.board.thickness_mm)),
        outline: BoardOutline::Polygon {
            points_mm: outline_poly.clone(),
        },
        cutouts: cutouts.clone(),
        design_rules: doc.rules.to_design_rules(&doc.nets),
    })?;

    let cu_layers = doc.board.stackup.copper_layer_names();
    let world_pads = extract_world_pads(doc, &cu_layers)?;
    let world_tracks = extract_world_tracks(doc)?;
    let world_vias = extract_world_vias(doc)?;

    // Precompute effective clearance + IPC-2221B voltage clearance per net
    let mut net_clr_map: BTreeMap<String, f64> = BTreeMap::new();
    let base_min_clr = doc.rules.min_clearance_mm;
    for net in &doc.nets {
        let eff = board.effective_rules_for_net(&net.name);
        let ipc = eff
            .max_voltage_v
            .and_then(|v| ipc2221_min_clearance_mm(v, config.voltage_environment).ok())
            .unwrap_or(0.0);
        net_clr_map.insert(
            net.name.trim().to_ascii_lowercase(),
            eff.clearance_mm.max(ipc).max(base_min_clr),
        );
    }
    let net_clr =
        |net_lc: &str| -> f64 { net_clr_map.get(net_lc).copied().unwrap_or(base_min_clr) };

    // Process zones in descending priority order (ties broken by original order in doc.zones)
    let mut order: Vec<usize> = (0..doc.zones.len()).collect();
    order.sort_by(|&a, &b| {
        doc.zones[b]
            .priority
            .cmp(&doc.zones[a].priority)
            .then_with(|| a.cmp(&b))
    });

    // Already-filled higher-priority zones per layer
    struct FilledZoneEntry {
        net_lc: String,
        clearance_mm: f64,
        islands: Vec<Vec<[f64; 2]>>,
    }
    let mut filled_by_layer: BTreeMap<String, Vec<FilledZoneEntry>> = BTreeMap::new();

    let mut entries_by_idx: Vec<Option<ZoneFillEntry>> = vec![None; doc.zones.len()];
    let mut fills_by_idx: Vec<Vec<Vec<[f64; 2]>>> = vec![Vec::new(); doc.zones.len()];

    let edge_clr = doc.rules.edge_clearance_mm;
    let hole_base_clr = doc
        .rules
        .edge_clearance_mm
        .max(doc.rules.min_hole_to_copper_mm);

    for &zi in &order {
        let zone = &doc.zones[zi];
        let layer_idx = doc.board.stackup.copper_index(&zone.layer).ok_or_else(|| {
            vec![DfError::invalid(
                format!("zones[{zi}].layer"),
                format!("layer '{}' not found in stackup", zone.layer),
            )]
        })?;
        let z_net_lc = zone.net.trim().to_ascii_lowercase();
        let z_outline_area = polygon_area_mm2(&zone.poly);

        let Some(z_bbox) = polygon_bbox(&zone.poly) else {
            entries_by_idx[zi] = Some(ZoneFillEntry {
                id: zone.id.clone(),
                net: zone.net.clone(),
                layer: zone.layer.clone(),
                priority: zone.priority,
                outline_area_mm2: 0.0,
                copper_area_mm2: 0.0,
                island_count: 0,
                removed_islands: 0,
                thermal_pads: 0,
                thermal_spokes: 0,
                grid_pitch_mm: 0.05,
            });
            continue;
        };

        // Intersect zone bbox with board bbox
        let min_x = z_bbox[0].max(board_bbox[0]);
        let min_y = z_bbox[1].max(board_bbox[1]);
        let max_x = z_bbox[2].min(board_bbox[2]);
        let max_y = z_bbox[3].min(board_bbox[3]);
        if max_x <= min_x + 1e-4 || max_y <= min_y + 1e-4 {
            entries_by_idx[zi] = Some(ZoneFillEntry {
                id: zone.id.clone(),
                net: zone.net.clone(),
                layer: zone.layer.clone(),
                priority: zone.priority,
                outline_area_mm2: z_outline_area,
                copper_area_mm2: 0.0,
                island_count: 0,
                removed_islands: 0,
                thermal_pads: 0,
                thermal_spokes: 0,
                grid_pitch_mm: 0.05,
            });
            continue;
        }

        // Choose grid pitch `h`: fine enough for `min_width` & thermal spokes, bounded by `max_grid_cells`
        let default_h = (zone.min_width * 0.25)
            .min(zone.thermal.spoke * 0.25)
            .clamp(0.035, 0.08);
        let mut h = config.grid_pitch_mm.unwrap_or(default_h);
        let span_x = max_x - min_x;
        let span_y = max_y - min_y;
        let est_cells = ((span_x / h) + 5.0) * ((span_y / h) + 5.0);
        if est_cells > config.max_grid_cells as f64 {
            let scale = (est_cells / (config.max_grid_cells as f64)).sqrt();
            h = (h * scale).max(h);
        }

        let pad_cells = 2usize;
        let gx0 = min_x - (pad_cells as f64) * h;
        let gy0 = min_y - (pad_cells as f64) * h;
        let nx = ((span_x / h).ceil() as usize) + 2 * pad_cells + 2;
        let ny = ((span_y / h).ceil() as usize) + 2 * pad_cells + 2;

        // Band thickness needed around boundaries for exact min_width erosion + Marching Squares
        let band = (0.5 * zone.min_width + 2.5 * h).max(3.0 * h);
        // Tiny conservative buffer so curved-chord sagitta + Douglas-Peucker simplification
        // never intrude inside DRC clearance minimums.
        let dp_tol = (0.004_f64).min(0.12 * h);
        let chord_margin = (h * h / (8.0 * 0.15)).clamp(0.001, 0.008);
        let clr_safety = chord_margin + dp_tol + 1e-4;

        let z_base_clr = zone.clearance.max(net_clr(&z_net_lc));

        // 1. Build obstacle-free base SDF: zone outline ∩ (board outline inset by edge_clearance)
        let mut sdf_base = SdfGrid::new(gx0, gy0, h, nx, ny, band as f32);
        intersect_polygon_sdf(&mut sdf_base, &zone.poly, 0.0, band);
        intersect_polygon_sdf(&mut sdf_base, &outline_poly, edge_clr + dp_tol + 1e-4, band);

        // 2. Subtract board cutouts (holes, slots, polygons)
        for cut in &cutouts {
            match cut {
                BoardCutout::Hole {
                    center_mm,
                    diameter_mm,
                    ..
                } => {
                    let req = hole_base_clr.max(zone.clearance) + clr_safety;
                    subtract_circle_obstacle(
                        &mut sdf_base,
                        *center_mm,
                        0.5 * diameter_mm,
                        req,
                        band,
                    );
                }
                BoardCutout::Slot {
                    origin_mm: [x, y],
                    width_mm: w,
                    height_mm: ht,
                    ..
                } => {
                    let poly = [[*x, *y], [x + w, *y], [x + w, y + ht], [*x, y + ht]];
                    let req = edge_clr.max(zone.clearance) + clr_safety;
                    subtract_polygon_obstacle(&mut sdf_base, &poly, req, band);
                }
                BoardCutout::Polygon { points_mm, .. } => {
                    let req = edge_clr.max(zone.clearance) + clr_safety;
                    subtract_polygon_obstacle(&mut sdf_base, points_mm, req, band);
                }
            }
        }

        // 3. Subtract higher-priority filled zones on the same layer
        if let Some(prev_zones) = filled_by_layer.get(&zone.layer) {
            for prev in prev_zones {
                let same_net = !z_net_lc.is_empty() && z_net_lc == prev.net_lc;
                let req = if same_net {
                    // Same-net higher-priority zone already owns its copper; carve cleanly at 0 gap
                    0.0
                } else {
                    z_base_clr.max(prev.clearance_mm).max(net_clr(&prev.net_lc)) + clr_safety
                };
                for isl in &prev.islands {
                    subtract_polygon_obstacle(&mut sdf_base, isl, req, band);
                }
            }
        }

        // 4. Subtract other-net pads (and collect same-net pads for thermal relief)
        let mut same_net_pads: Vec<&WorldPad> = Vec::new();
        for pad in &world_pads {
            if !pad.layers.iter().any(|l| l == &zone.layer) {
                continue;
            }
            let same_net =
                pad.kind != PadKind::NpThruHole && !z_net_lc.is_empty() && pad.net_lc == z_net_lc;
            if same_net {
                same_net_pads.push(pad);
            } else {
                let req = if pad.kind == PadKind::NpThruHole {
                    hole_base_clr.max(zone.clearance) + clr_safety
                } else {
                    z_base_clr.max(net_clr(&pad.net_lc)) + clr_safety
                };
                subtract_pad_obstacle(&mut sdf_base, pad, req, band);
            }
        }

        // 5. Subtract other-net tracks on the same layer
        for tr in &world_tracks {
            if tr.layer != zone.layer {
                continue;
            }
            let same_net = !z_net_lc.is_empty() && tr.net_lc == z_net_lc;
            if same_net {
                continue;
            }
            let req = z_base_clr.max(net_clr(&tr.net_lc)) + clr_safety;
            subtract_capsule_obstacle(&mut sdf_base, tr.a, tr.b, tr.half_w, req, band);
        }

        // 6. Subtract other-net vias spanning this layer
        for via in &world_vias {
            if !via.spans(layer_idx) {
                continue;
            }
            let same_net = !z_net_lc.is_empty() && via.net_lc == z_net_lc;
            if same_net {
                continue;
            }
            let req = z_base_clr.max(net_clr(&via.net_lc)) + clr_safety;
            subtract_circle_obstacle(&mut sdf_base, [via.x, via.y], via.r, req, band);
        }

        sdf_base.enforce_border();

        // 7. Carve thermal relief moats around same-net pads into bulk SDF, then apply min_width opening
        let mut sdf_bulk = SdfGrid {
            x0: sdf_base.x0,
            y0: sdf_base.y0,
            h: sdf_base.h,
            nx: sdf_base.nx,
            ny: sdf_base.ny,
            val: sdf_base.val.clone(),
        };
        let t_gap = zone.thermal.gap;
        let t_spoke = zone.thermal.spoke;
        for pad in &same_net_pads {
            subtract_pad_obstacle(&mut sdf_bulk, pad, t_gap, band);
        }
        apply_min_width_opening(&mut sdf_bulk, zone.min_width);
        sdf_bulk.enforce_border();

        // 8. Add 4-spoke thermal relief bridges to same-net pads (strictly clipped to sdf_base!)
        let mut sdf_final = SdfGrid {
            x0: sdf_bulk.x0,
            y0: sdf_bulk.y0,
            h: sdf_bulk.h,
            nx: sdf_bulk.nx,
            ny: sdf_bulk.ny,
            val: sdf_bulk.val.clone(),
        };

        let mut thermal_pads_connected = 0usize;
        let mut thermal_spokes_total = 0usize;
        let overlap = (0.5 * zone.min_width).max(2.0 * h) + h;
        let half_spoke = 0.5 * t_spoke;

        for pad in &same_net_pads {
            // Quick skip if pad is completely outside zone grid
            let reach = t_gap + overlap + h;
            let Some((ix0, ix1, iy0, iy1)) = sdf_final.range_for_bbox(
                pad.bbox[0] - reach,
                pad.bbox[1] - reach,
                pad.bbox[2] + reach,
                pad.bbox[3] + reach,
            ) else {
                continue;
            };
            // Pad center must be inside obstacle-free region to accept a thermal hub
            if sdf_base.sample(pad.x, pad.y) <= 0.0 {
                continue;
            }

            let hw = 0.5 * pad.w;
            let hh = 0.5 * pad.h;
            // Test each of the 4 orthogonal arms (+X, -X, +Y, -Y) in pad local coordinates
            let arm_specs: [([f64; 2], f64, f64); 4] = [
                ([1.0, 0.0], hw, hh),
                ([-1.0, 0.0], hw, hh),
                ([0.0, 1.0], hh, hw),
                ([0.0, -1.0], hh, hw),
            ];
            let mut active = [false; 4];
            let mut active_count = 0usize;
            for (ai, &(dir, axis_half, _perp_half)) in arm_specs.iter().enumerate() {
                // Check outer copper landing zone past the thermal moat
                let probe_near = axis_half + t_gap + 0.5 * h;
                let probe_far = axis_half + t_gap + 0.5 * overlap;
                let p_near = pad.to_world(dir[0] * probe_near, dir[1] * probe_near);
                let p_far = pad.to_world(dir[0] * probe_far, dir[1] * probe_far);
                let reaches_pour = sdf_bulk.sample(p_near[0], p_near[1]) > 0.0
                    || sdf_bulk.sample(p_far[0], p_far[1]) > 0.0;
                if !reaches_pour {
                    continue;
                }
                // Verify the spoke path across the moat stays clear of obstacles (`sdf_base > 0`)
                let mut clear = true;
                for step in 0..=4 {
                    let s = axis_half + (t_gap * (step as f64) / 4.0);
                    let pt = pad.to_world(dir[0] * s, dir[1] * s);
                    if sdf_base.sample(pt[0], pt[1]) <= 0.0 {
                        clear = false;
                        break;
                    }
                }
                if clear {
                    active[ai] = true;
                    active_count += 1;
                }
            }

            if active_count == 0 {
                continue;
            }
            thermal_pads_connected += 1;
            thermal_spokes_total += active_count;

            let reach_x = hw + t_gap + overlap;
            let reach_y = hh + t_gap + overlap;
            let hub = half_spoke;

            for iy in iy0..=iy1 {
                let py = sdf_final.wy(iy);
                let row_off = iy * sdf_final.nx;
                for ix in ix0..=ix1 {
                    let idx = row_off + ix;
                    let base_v = sdf_base.val[idx];
                    if base_v <= -2.0 * (h as f32) {
                        continue;
                    }
                    let px = sdf_final.wx(ix);
                    let [lx, ly] = pad.to_local(px, py);
                    let mut arm_v = f64::NEG_INFINITY;
                    if active[0] {
                        // +X arm: x in [-hub, +reach_x], |y| <= half_spoke
                        let dx = (lx + hub).min(reach_x - lx);
                        let dy = half_spoke - ly.abs();
                        arm_v = arm_v.max(dx.min(dy));
                    }
                    if active[1] {
                        // -X arm: x in [-reach_x, +hub], |y| <= half_spoke
                        let dx = (hub - lx).min(lx + reach_x);
                        let dy = half_spoke - ly.abs();
                        arm_v = arm_v.max(dx.min(dy));
                    }
                    if active[2] {
                        // +Y arm: y in [-hub, +reach_y], |x| <= half_spoke
                        let dy = (ly + hub).min(reach_y - ly);
                        let dx = half_spoke - lx.abs();
                        arm_v = arm_v.max(dx.min(dy));
                    }
                    if active[3] {
                        // -Y arm: y in [-reach_y, +hub], |x| <= half_spoke
                        let dy = (hub - ly).min(ly + reach_y);
                        let dx = half_spoke - lx.abs();
                        arm_v = arm_v.max(dx.min(dy));
                    }
                    let clipped = (arm_v as f32).min(base_v);
                    if clipped > sdf_final.val[idx] {
                        sdf_final.val[idx] = clipped;
                    }
                }
            }
        }
        sdf_final.enforce_border();

        // 9. Extract Marching-Squares contours, simplify, and group into outer+holes islands
        let raw_loops = extract_marching_squares_loops(&sdf_final);
        let simplified: Vec<Vec<[f64; 2]>> = raw_loops
            .into_iter()
            .map(|r| simplify_closed_ring(&r, dp_tol))
            .filter(|r| r.len() >= 3)
            .collect();
        let islands = group_loops_into_islands(simplified);

        // 10. Island removal (`ada temizleme`)
        let min_island_area = 0.25 * zone.min_width * zone.min_width;
        let same_layer_tracks: Vec<&WorldTrackSeg> = if !z_net_lc.is_empty() {
            world_tracks
                .iter()
                .filter(|t| t.layer == zone.layer && t.net_lc == z_net_lc)
                .collect()
        } else {
            Vec::new()
        };
        let same_layer_vias: Vec<&WorldVia> = if !z_net_lc.is_empty() {
            world_vias
                .iter()
                .filter(|v| v.spans(layer_idx) && v.net_lc == z_net_lc)
                .collect()
        } else {
            Vec::new()
        };

        let mut kept_polys: Vec<Vec<[f64; 2]>> = Vec::new();
        let mut kept_area = 0.0_f64;
        let mut removed_count = 0usize;

        for isl in islands {
            if isl.area_mm2 < min_island_area {
                removed_count += 1;
                continue;
            }
            let connected = if !config.remove_islands || z_net_lc.is_empty() {
                true
            } else {
                let touches_pad = same_net_pads.iter().any(|p| {
                    isl.contains_point([p.x, p.y]) || isl.dist_to_point([p.x, p.y]) <= 0.02
                });
                let touches_via = !touches_pad
                    && same_layer_vias.iter().any(|v| {
                        isl.contains_point([v.x, v.y])
                            || isl.dist_to_point([v.x, v.y]) <= v.r + 0.02
                    });
                let touches_track = !touches_pad
                    && !touches_via
                    && same_layer_tracks
                        .iter()
                        .any(|t| isl.dist_to_segment(t.a, t.b) <= t.half_w + 0.02);
                touches_pad || touches_via || touches_track
            };

            if !connected {
                removed_count += 1;
                continue;
            }

            let bridged = bridge_holes_into_outer(&isl.outer, &isl.holes);
            if bridged.len() >= 3 {
                kept_area += polygon_area_mm2(&bridged);
                kept_polys.push(bridged);
            }
        }

        if !kept_polys.is_empty() {
            filled_by_layer
                .entry(zone.layer.clone())
                .or_default()
                .push(FilledZoneEntry {
                    net_lc: z_net_lc,
                    clearance_mm: z_base_clr,
                    islands: kept_polys.clone(),
                });
        }

        fills_by_idx[zi] = kept_polys;
        entries_by_idx[zi] = Some(ZoneFillEntry {
            id: zone.id.clone(),
            net: zone.net.clone(),
            layer: zone.layer.clone(),
            priority: zone.priority,
            outline_area_mm2: z_outline_area,
            copper_area_mm2: kept_area,
            island_count: fills_by_idx[zi].len(),
            removed_islands: removed_count,
            thermal_pads: thermal_pads_connected,
            thermal_spokes: thermal_spokes_total,
            grid_pitch_mm: h,
        });
    }

    // Write computed fills back into doc.zones in original order
    for (zi, z) in doc.zones.iter_mut().enumerate() {
        z.fill = Some(std::mem::take(&mut fills_by_idx[zi]));
    }

    let entries: Vec<ZoneFillEntry> = entries_by_idx.into_iter().flatten().collect();
    let total_islands = entries.iter().map(|e| e.island_count).sum();
    let total_removed_islands = entries.iter().map(|e| e.removed_islands).sum();
    let total_copper_area_mm2 = entries.iter().map(|e| e.copper_area_mm2).sum();

    Ok(ZoneFillReport {
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        total_zones: entries.len(),
        total_islands,
        total_removed_islands,
        total_copper_area_mm2,
        zones: entries,
    })
}

/// Helper for validating and computing a single zone's area summary without mutating `doc`.
pub fn zone_filled_area_mm2(zone: &DocZone) -> f64 {
    zone.fill
        .as_ref()
        .map(|polys| polys.iter().map(|p| polygon_area_mm2(p)).sum())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{DocPart, DocTrack, DocVia};

    #[test]
    fn extract_world_tracks_errors_on_degenerate_arc_and_unknown_layer() {
        let mut doc = PcbDoc::new_empty("BadTracks", 30.0, 20.0, 2).unwrap();
        doc.tracks.push(DocTrack {
            id: "trk-collinear-arc".to_string(),
            net: "GND".to_string(),
            layer: "F.Cu".to_string(),
            width: 0.25,
            a: [5.0, 10.0],
            b: [15.0, 10.0],
            arc_mid: Some([10.0, 10.0]), // strictly collinear -> sample_arc_points fails
            extra: BTreeMap::new(),
        });
        doc.tracks.push(DocTrack {
            id: "trk-bad-layer".to_string(),
            net: "GND".to_string(),
            layer: "In1.Cu".to_string(), // missing in 2-layer stackup
            width: 0.25,
            a: [5.0, 5.0],
            b: [15.0, 5.0],
            arc_mid: None,
            extra: BTreeMap::new(),
        });

        let errs = extract_world_tracks(&doc).expect_err("degenerate arc & unknown layer must err");
        assert!(
            errs.iter()
                .any(|e| e.path.as_deref() == Some("tracks[0].arc_mid")),
            "expected tracks[0].arc_mid error, got {errs:?}"
        );
        assert!(
            errs.iter()
                .any(|e| e.path.as_deref() == Some("tracks[1].layer")),
            "expected tracks[1].layer error, got {errs:?}"
        );
    }

    #[test]
    fn extract_world_pads_errors_on_missing_footprint_ref() {
        let mut doc = PcbDoc::new_empty("MissingFp", 30.0, 20.0, 2).unwrap();
        doc.parts.push(DocPart {
            id: "part-missing-fp".to_string(),
            refdes: "U1".to_string(),
            value: String::new(),
            mpn: String::new(),
            footprint_ref: "NON_EXISTENT_FP".to_string(),
            x: 10.0,
            y: 10.0,
            rot: 0.0,
            side: BoardSide::Top,
            locked: false,
            model3d: None,
            datasheet: None,
            pad_nets: BTreeMap::new(),
            pin_types: BTreeMap::new(),
            extra: BTreeMap::new(),
        });
        let cu_layers = doc.board.stackup.copper_layer_names();
        let errs = extract_world_pads(&doc, &cu_layers)
            .expect_err("missing footprint_ref must return Err rather than silently skipping");
        assert!(
            errs.iter().any(|e| {
                e.path.as_deref() == Some("parts[0].footprint_ref")
                    && e.message.contains("NON_EXISTENT_FP")
            }),
            "unexpected error list: {errs:?}"
        );
    }

    #[test]
    fn extract_world_vias_errors_on_unknown_copper_layer() {
        let mut doc = PcbDoc::new_empty("BadViaLayer", 30.0, 20.0, 2).unwrap();
        doc.vias.push(DocVia {
            id: "via-bad-span".to_string(),
            net: "GND".to_string(),
            x: 10.0,
            y: 10.0,
            drill: 0.30,
            dia: 0.60,
            from: "In1.Cu".to_string(), // not present in 2-layer stackup
            to: "In2.Cu".to_string(),   // not present in 2-layer stackup
            extra: BTreeMap::new(),
        });
        let errs = extract_world_vias(&doc)
            .expect_err("unknown via copper layers must return Err rather than silently skipping");
        assert!(
            errs.iter()
                .any(|e| e.path.as_deref() == Some("vias[0].from")),
            "expected vias[0].from error, got {errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.path.as_deref() == Some("vias[0].to")),
            "expected vias[0].to error, got {errs:?}"
        );
    }
}
