//! Advanced interactive PCB routing algorithms for `detforge.pcb/v2` (`PcbDoc`):
//!
//! 1. **Push-and-shove routing** with bounded cascade and automatic fallback to
//!    octagonal / 45-degree A* walk-around whenever fixed obstacles (pads, vias,
//!    zones, cutouts, board edges) or congestion prevent a clean shove.
//! 2. **Differential pair routing** with automatic mate recognition (`_P`/`_N`,
//!    `+`/`-`, `_DP`/`_DN`, `_POS`/`_NEG`), coupled parallel 45-degree geometry
//!    preserving exact edge-to-edge spacing, symmetric pad breakouts, clearance-safe
//!    via-pair transitions, and live length / skew analysis.
//! 3. **Clearance-aware length tuning** generating 45-degree chamfered serpentine
//!    meanders along straight segments while checking every bump against all board
//!    obstacles and same-net copper so zero new clearance violations are introduced.
//! 4. **Atomic undo/redo command stack** (`DocUndoStack`) guaranteeing exact
//!    bit-for-bit restoration of the prior `PcbDoc`.
//!
//! All coordinates, widths, clearances, and lengths are in millimetres (`mm`).

use crate::board::{ipc2221_min_clearance_mm, ConductorEnvironment};
use crate::doc::{
    is_copper_layer, outline_segments_to_ccw_polygon, sample_arc_points, CutoutKind, DocTrack,
    DocVia, PcbDoc,
};
use crate::footprint::{PadKind, PadShape};
use crate::placement::BoardSide;
use df_core::DfError;
use df_schema::pcb::point_in_polygon;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::f64::consts::SQRT_2;

const MIN_SEG_LEN: f64 = 1e-4;
const TOUCH_TOL: f64 = 0.01;
const CLR_SAFETY_MM: f64 = 0.005;
const CLR_EPS: f64 = 1e-5;
const DEFAULT_MAX_CASCADE_DEPTH: usize = 3;
const ASTAR_MAX_EXPANDED: usize = 2000;

fn r6(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let n = (v * 1e6).round() / 1e6;
    if n == 0.0 {
        0.0
    } else {
        n
    }
}

fn dist_pt(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn on_segment(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    orient2d(a, b, p).abs() <= 1e-11
        && p[0] >= a[0].min(b[0]) - 1e-11
        && p[0] <= a[0].max(b[0]) + 1e-11
        && p[1] >= a[1].min(b[1]) - 1e-11
        && p[1] <= a[1].max(b[1]) + 1e-11
}

fn closest_pt_on_seg(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> ([f64; 2], f64) {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let l2 = vx * vx + vy * vy;
    if l2 <= 1e-18 {
        return (a, dist_pt(p, a));
    }
    let t = (((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / l2).clamp(0.0, 1.0);
    let q = [a[0] + t * vx, a[1] + t * vy];
    (q, dist_pt(p, q))
}

fn dist_seg_seg(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> (f64, [f64; 2], [f64; 2]) {
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);

    if o1 * o2 < 0.0 && o3 * o4 < 0.0 {
        let denom = (a[0] - b[0]) * (c[1] - d[1]) - (a[1] - b[1]) * (c[0] - d[0]);
        if denom.abs() > 1e-18 {
            let t = ((a[0] - c[0]) * (c[1] - d[1]) - (a[1] - c[1]) * (c[0] - d[0])) / denom;
            let ix = a[0] + t * (b[0] - a[0]);
            let iy = a[1] + t * (b[1] - a[1]);
            return (0.0, [ix, iy], [ix, iy]);
        }
    }
    if on_segment(a, b, c) {
        return (0.0, c, c);
    }
    if on_segment(a, b, d) {
        return (0.0, d, d);
    }
    if on_segment(c, d, a) {
        return (0.0, a, a);
    }
    if on_segment(c, d, b) {
        return (0.0, b, b);
    }

    let (q1, d1) = closest_pt_on_seg(a, c, d);
    let (q2, d2) = closest_pt_on_seg(b, c, d);
    let (q3, d3) = closest_pt_on_seg(c, a, b);
    let (q4, d4) = closest_pt_on_seg(d, a, b);
    let mut best = (d1, a, q1);
    if d2 < best.0 {
        best = (d2, b, q2);
    }
    if d3 < best.0 {
        best = (d3, q3, c);
    }
    if d4 < best.0 {
        best = (d4, q4, d);
    }
    best
}

fn seg_intersects_aabb(a: [f64; 2], b: [f64; 2], hx: f64, hy: f64) -> bool {
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let checks = [
        (-dx, a[0] + hx),
        (dx, hx - a[0]),
        (-dy, a[1] + hy),
        (dy, hy - a[1]),
    ];
    for (p, q) in checks {
        if p.abs() < 1e-15 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return false;
                }
                t0 = t0.max(t);
            } else {
                if t < t0 {
                    return false;
                }
                t1 = t1.min(t);
            }
        }
    }
    t0 <= t1
}

fn dist_seg_poly_edges(a: [f64; 2], b: [f64; 2], poly: &[[f64; 2]]) -> (f64, [f64; 2], [f64; 2]) {
    let mut best = (f64::INFINITY, a, poly.first().copied().unwrap_or(a));
    let n = poly.len();
    for i in 0..n {
        let res = dist_seg_seg(a, b, poly[i], poly[(i + 1) % n]);
        if res.0 < best.0 {
            best = res;
        }
    }
    best
}

// ---------------------------------------------------------------------------
// Public configuration & result types
// ---------------------------------------------------------------------------

/// Corner style for generated tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouteCornerMode {
    #[default]
    Miter45,
    Arc,
}

/// Obstacle-handling mode for interactive routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShoveMode {
    /// Push movable foreign tracks out of the way; fall back to walk-around when shove fails.
    #[default]
    PushAndShove,
    /// Never move existing tracks; always walk around obstacles.
    WalkAroundOnly,
}

/// Outcome of routing a single leg or differential pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouteResolutionKind {
    Direct,
    Shoved,
    WalkAround,
    Blocked,
}

/// Single clearance obstacle hit detected during routing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteClearanceHit {
    pub kind: String,
    pub position_mm: [f64; 2],
    pub obstacle_mm: [f64; 2],
    pub measured_mm: f64,
    pub required_mm: f64,
    pub other_net: String,
}

/// Configuration for routing one leg with push-and-shove + walk-around fallback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushShoveConfig {
    pub net: String,
    pub layer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_mm: Option<f64>,
    #[serde(default)]
    pub posture: u8,
    #[serde(default)]
    pub corner_mode: RouteCornerMode,
    #[serde(default)]
    pub mode: ShoveMode,
    #[serde(default = "default_cascade_depth")]
    pub max_cascade_depth: usize,
}

fn default_cascade_depth() -> usize {
    DEFAULT_MAX_CASCADE_DEPTH
}

impl PushShoveConfig {
    pub fn new(net: impl Into<String>, layer: impl Into<String>) -> Self {
        Self {
            net: net.into(),
            layer: layer.into(),
            width_mm: None,
            posture: 0,
            corner_mode: RouteCornerMode::Miter45,
            mode: ShoveMode::PushAndShove,
            max_cascade_depth: DEFAULT_MAX_CASCADE_DEPTH,
        }
    }
}

/// Result of routing a single leg via [`route_leg_push_and_shove`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushShoveResult {
    pub resolution: RouteResolutionKind,
    pub new_tracks: Vec<DocTrack>,
    pub modified_tracks: Vec<DocTrack>,
    pub added_breakout_tracks: Vec<DocTrack>,
    pub removed_track_ids: Vec<String>,
    pub shoved_track_ids: Vec<String>,
    pub violations: Vec<RouteClearanceHit>,
}

/// Metadata describing a recognized differential net pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffPairInfo {
    pub net_p: String,
    pub net_n: String,
    pub base_name: String,
    pub class_name: String,
    pub width_mm: f64,
    pub gap_mm: f64,
    pub clearance_mm: f64,
}

/// Live or post-route length and skew indicator for a differential pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffPairSkewReport {
    pub net_p: String,
    pub net_n: String,
    pub length_p_mm: f64,
    pub length_n_mm: f64,
    /// Signed length difference `length_p_mm - length_n_mm` `[mm]`.
    pub delta_mm: f64,
    pub abs_delta_mm: f64,
    pub tolerance_mm: f64,
    pub within_tolerance: bool,
    pub shorter_net: Option<String>,
    pub gap_mm: f64,
}

/// Configuration for coupled differential pair routing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffPairRouteConfig {
    pub net_p: String,
    pub net_n: String,
    pub layer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_mm: Option<f64>,
    #[serde(default)]
    pub posture: u8,
    #[serde(default)]
    pub corner_mode: RouteCornerMode,
    #[serde(default)]
    pub mode: ShoveMode,
    #[serde(default = "default_skew_tol_mm")]
    pub skew_tolerance_mm: f64,
}

fn default_skew_tol_mm() -> f64 {
    0.15
}

impl DiffPairRouteConfig {
    pub fn new(
        net_p: impl Into<String>,
        net_n: impl Into<String>,
        layer: impl Into<String>,
    ) -> Self {
        Self {
            net_p: net_p.into(),
            net_n: net_n.into(),
            layer: layer.into(),
            width_mm: None,
            gap_mm: None,
            posture: 0,
            corner_mode: RouteCornerMode::Miter45,
            mode: ShoveMode::PushAndShove,
            skew_tolerance_mm: default_skew_tol_mm(),
        }
    }
}

/// Result of routing a coupled differential pair via [`route_diff_pair`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffPairRouteResult {
    pub resolution: RouteResolutionKind,
    pub tracks_p: Vec<DocTrack>,
    pub tracks_n: Vec<DocTrack>,
    pub modified_tracks: Vec<DocTrack>,
    pub added_breakout_tracks: Vec<DocTrack>,
    pub shoved_track_ids: Vec<String>,
    pub achieved_min_gap_mm: f64,
    pub target_gap_mm: f64,
    pub skew: DiffPairSkewReport,
    pub violations: Vec<RouteClearanceHit>,
}

/// Symmetric clearance-safe via-pair transition plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffPairViaPlan {
    pub via_p: DocVia,
    pub via_n: DocVia,
    pub fanin_p: Vec<DocTrack>,
    pub fanin_n: Vec<DocTrack>,
    pub center_spacing_mm: f64,
}

/// Configuration for serpentine / trombone length tuning along a straight track segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LengthTuneConfig {
    /// Desired total routed length of the track's net `[mm]`.
    pub target_length_mm: f64,
    /// Maximum perpendicular meander excursion `[mm]` (default `2.0`).
    #[serde(default = "default_max_amp_mm")]
    pub max_amplitude_mm: f64,
    /// Minimum spacing between adjacent meander legs `[mm]` (automatically raised to clear rules).
    #[serde(default = "default_pitch_mm")]
    pub pitch_mm: f64,
    #[serde(default)]
    pub corner_mode: RouteCornerMode,
    /// `+1` starts on `+normal`, `-1` starts on `-normal`, `0` alternates symmetrically.
    #[serde(default)]
    pub preferred_side: i8,
}

fn default_max_amp_mm() -> f64 {
    2.0
}

fn default_pitch_mm() -> f64 {
    0.8
}

impl LengthTuneConfig {
    pub fn target(target_length_mm: f64) -> Self {
        Self {
            target_length_mm,
            max_amplitude_mm: default_max_amp_mm(),
            pitch_mm: default_pitch_mm(),
            corner_mode: RouteCornerMode::Miter45,
            preferred_side: 0,
        }
    }
}

/// Result of tuning a track segment via [`tune_track_length`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LengthTuneResult {
    pub applied: bool,
    pub track_id: String,
    pub net: String,
    pub original_net_length_mm: f64,
    pub target_length_mm: f64,
    pub achieved_net_length_mm: f64,
    pub added_length_mm: f64,
    pub bump_count: usize,
    pub replacement_tracks: Vec<DocTrack>,
}

// ---------------------------------------------------------------------------
// Exact Undo / Redo Command Stack
// ---------------------------------------------------------------------------

/// Command-based undo/redo history for [`PcbDoc`]. Every commit stores an immutable
/// snapshot so `undo()` restores the exact bit-for-bit prior document.
#[derive(Debug, Clone)]
pub struct DocUndoStack {
    current: PcbDoc,
    undo_stack: Vec<(String, PcbDoc)>,
    redo_stack: Vec<(String, PcbDoc)>,
}

impl DocUndoStack {
    pub fn new(initial: PcbDoc) -> Self {
        Self {
            current: initial,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn current(&self) -> &PcbDoc {
        &self.current
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn history_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn commit(&mut self, label: impl Into<String>, next: PcbDoc) {
        if next == self.current {
            return;
        }
        let prev = std::mem::replace(&mut self.current, next);
        self.undo_stack.push((label.into(), prev));
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some((label, prev)) = self.undo_stack.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut self.current, prev);
        self.redo_stack.push((label, cur));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((label, next)) = self.redo_stack.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut self.current, next);
        self.undo_stack.push((label, cur));
        true
    }
}

// ---------------------------------------------------------------------------
// Internal resolved geometry, effective rules & obstacle checks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct EffectiveRules {
    class_name: String,
    trace_width_mm: f64,
    clearance_mm: f64,
    edge_clearance_mm: f64,
    hole_clearance_mm: f64,
    via_dia_mm: f64,
    via_drill_mm: f64,
    diff_pair_gap_mm: Option<f64>,
    allow_via_in_pad: bool,
    allow_blind_buried: bool,
}

fn rules_for_net(doc: &PcbDoc, net: &str) -> EffectiveRules {
    let r = &doc.rules;
    let clean = net.trim();
    let class_name = doc
        .nets
        .iter()
        .find(|n| n.name.eq_ignore_ascii_case(clean))
        .map(|n| n.class.clone())
        .unwrap_or_else(|| "default".to_string());
    let cls = r
        .net_classes
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&class_name))
        .map(|(_, v)| v);

    let raw_w = cls
        .and_then(|c| c.trace_width_mm)
        .unwrap_or(r.default_trace_width_mm);
    let mut trace_width_mm = raw_w.max(r.min_trace_width_mm);
    if let Some(max_w) = r.max_trace_width_mm {
        trace_width_mm = trace_width_mm.min(max_w);
    }
    let ipc_clr = cls
        .and_then(|c| c.max_voltage_v)
        .and_then(|v| ipc2221_min_clearance_mm(v, ConductorEnvironment::ExternalCoated).ok())
        .unwrap_or(0.0);
    let clearance_mm = r
        .min_clearance_mm
        .max(cls.and_then(|c| c.clearance_mm).unwrap_or(0.0))
        .max(ipc_clr);
    let via_drill_mm = r.min_via_drill_mm.max(
        cls.and_then(|c| c.via_drill_mm)
            .unwrap_or(r.default_via_drill_mm),
    );
    let via_dia_mm = r
        .min_via_dia_mm
        .max(via_drill_mm + 2.0 * r.min_annular_ring_mm)
        .max(
            cls.and_then(|c| c.via_dia_mm)
                .unwrap_or(r.default_via_dia_mm),
        );

    EffectiveRules {
        class_name,
        trace_width_mm,
        clearance_mm,
        edge_clearance_mm: r.edge_clearance_mm,
        hole_clearance_mm: r.min_hole_to_copper_mm,
        via_dia_mm,
        via_drill_mm,
        diff_pair_gap_mm: cls.and_then(|c| c.diff_pair_gap_mm),
        allow_via_in_pad: r.allow_via_in_pad,
        allow_blind_buried: r.allow_blind_buried,
    }
}

fn pair_clearance(doc: &PcbDoc, net_a: &str, net_b: &str) -> f64 {
    let ra = rules_for_net(doc, net_a).clearance_mm;
    let rb = if net_b.trim().is_empty() {
        ra
    } else {
        rules_for_net(doc, net_b).clearance_mm
    };
    ra.max(rb)
}

#[derive(Debug, Clone)]
struct ResolvedPad {
    refdes: String,
    num: String,
    net: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    rot_deg: f64,
    shape: PadShape,
    roundrect_ratio: f64,
    layers: Vec<String>,
    bbox: [f64; 4],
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
    cu_names: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    let defaults: Vec<String> = if raw_layers.is_empty() {
        match kind {
            PadKind::ThruHole => vec!["*.Cu".to_string()],
            PadKind::NpThruHole => Vec::new(),
            PadKind::Smd => vec!["F.Cu".to_string()],
        }
    } else {
        raw_layers.to_vec()
    };
    for raw in defaults {
        if raw == "*.Cu" {
            for cu in cu_names {
                if !out.contains(cu) {
                    out.push(cu.clone());
                }
            }
        } else {
            let mapped = flip_layer_name(&raw, is_bottom);
            if is_copper_layer(&mapped) && !out.contains(&mapped) {
                out.push(mapped);
            }
        }
    }
    out
}

fn resolve_pads(doc: &PcbDoc) -> Vec<ResolvedPad> {
    let cu_names = doc.board.stackup.copper_layer_names();
    let mut out = Vec::new();
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        let rad = part.rot.to_radians();
        let (sin_p, cos_p) = rad.sin_cos();
        for rp in &fp.pads {
            let lx = if is_bottom { -rp.x } else { rp.x };
            let ly = rp.y;
            let wx = part.x + lx * cos_p - ly * sin_p;
            let wy = part.y + lx * sin_p + ly * cos_p;
            let w = rp.w.max(0.05);
            let h = rp.h.max(0.05);
            let rot_deg = (part.rot + if is_bottom { -rp.rot } else { rp.rot }) % 360.0;
            let layers = expand_pad_copper_layers(&rp.layers, rp.kind, is_bottom, &cu_names);
            let net = part
                .pad_nets
                .get(&rp.num)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let half_r = 0.5 * w.hypot(h).max(0.5);
            out.push(ResolvedPad {
                refdes: part.refdes.clone(),
                num: rp.num.clone(),
                net,
                x: wx,
                y: wy,
                w,
                h,
                rot_deg,
                shape: rp.shape,
                roundrect_ratio: rp.roundrect_ratio.unwrap_or(0.25).clamp(0.0, 0.5),
                layers,
                bbox: [wx - half_r, wy - half_r, wx + half_r, wy + half_r],
            });
        }
    }
    out
}

fn dist_pt_pad(p: [f64; 2], pad: &ResolvedPad) -> f64 {
    let rad = (-pad.rot_deg).to_radians();
    let (sin_r, cos_r) = rad.sin_cos();
    let dx = p[0] - pad.x;
    let dy = p[1] - pad.y;
    let lx = dx * cos_r - dy * sin_r;
    let ly = dx * sin_r + dy * cos_r;
    let hw = 0.5 * pad.w;
    let hh = 0.5 * pad.h;

    match pad.shape {
        PadShape::Circle if (pad.w - pad.h).abs() < 1e-4 => (lx.hypot(ly) - hw).max(0.0),
        PadShape::Oval | PadShape::Circle => {
            let r = hw.min(hh);
            if hw >= hh {
                let e = hw - r;
                let cx = lx.clamp(-e, e);
                ((lx - cx).hypot(ly) - r).max(0.0)
            } else {
                let e = hh - r;
                let cy = ly.clamp(-e, e);
                (lx.hypot(ly - cy) - r).max(0.0)
            }
        }
        PadShape::Rect | PadShape::RoundRect => {
            let rc = if pad.shape == PadShape::RoundRect {
                pad.w.min(pad.h) * pad.roundrect_ratio
            } else {
                0.0
            };
            let ix = (hw - rc).max(0.0);
            let iy = (hh - rc).max(0.0);
            let qx = (lx.abs() - ix).max(0.0);
            let qy = (ly.abs() - iy).max(0.0);
            (qx.hypot(qy) - rc).max(0.0)
        }
    }
}

fn dist_seg_pad(a: [f64; 2], b: [f64; 2], pad: &ResolvedPad) -> (f64, [f64; 2], [f64; 2]) {
    let rad = pad.rot_deg.to_radians();
    let (sin_r, cos_r) = rad.sin_cos();
    let to_local = |pt: [f64; 2]| -> [f64; 2] {
        let dx = pt[0] - pad.x;
        let dy = pt[1] - pad.y;
        [dx * cos_r + dy * sin_r, -dx * sin_r + dy * cos_r]
    };
    let to_world = |pt: [f64; 2]| -> [f64; 2] {
        [
            pad.x + pt[0] * cos_r - pt[1] * sin_r,
            pad.y + pt[0] * sin_r + pt[1] * cos_r,
        ]
    };

    let la = to_local(a);
    let lb = to_local(b);
    let hw = 0.5 * pad.w;
    let hh = 0.5 * pad.h;

    let (shape_d, pt1, pt2) = match pad.shape {
        PadShape::Circle if (pad.w - pad.h).abs() < 1e-4 => {
            let (q, d) = closest_pt_on_seg([0.0, 0.0], la, lb);
            ((d - hw).max(0.0), to_world(q), [pad.x, pad.y])
        }
        PadShape::Oval | PadShape::Circle => {
            let r = hw.min(hh);
            let (c0, c1) = if hw >= hh {
                ([-(hw - r), 0.0], [hw - r, 0.0])
            } else {
                ([0.0, -(hh - r)], [0.0, hh - r])
            };
            let (d, p1, p2) = dist_seg_seg(la, lb, c0, c1);
            ((d - r).max(0.0), to_world(p1), to_world(p2))
        }
        PadShape::Rect | PadShape::RoundRect => {
            let rc = if pad.shape == PadShape::RoundRect {
                pad.w.min(pad.h) * pad.roundrect_ratio
            } else {
                0.0
            };
            let ix = (hw - rc).max(0.0);
            let iy = (hh - rc).max(0.0);
            if seg_intersects_aabb(la, lb, ix, iy) {
                let mid = [0.5 * (la[0] + lb[0]), 0.5 * (la[1] + lb[1])];
                (0.0, to_world(mid), [pad.x, pad.y])
            } else {
                let corners = [[-ix, -iy], [ix, -iy], [ix, iy], [-ix, iy]];
                let mut best = (f64::INFINITY, la, [0.0, 0.0]);
                for i in 0..4 {
                    let res = dist_seg_seg(la, lb, corners[i], corners[(i + 1) % 4]);
                    if res.0 < best.0 {
                        best = res;
                    }
                }
                ((best.0 - rc).max(0.0), to_world(best.1), to_world(best.2))
            }
        }
    };

    // Also conservatively enforce the legacy round-pad radius (0.25 mm) used by `drc.rs`.
    let (cl_pt, cl_d) = closest_pt_on_seg([pad.x, pad.y], a, b);
    let legacy_d = (cl_d - 0.25).max(0.0);
    if legacy_d < shape_d {
        (legacy_d, cl_pt, [pad.x, pad.y])
    } else {
        (shape_d, pt1, pt2)
    }
}

fn via_spans_layer(doc: &PcbDoc, via: &DocVia, layer: &str) -> bool {
    let cu = doc.board.stackup.copper_layer_names();
    let i = cu.iter().position(|n| n == layer);
    let f = cu.iter().position(|n| n == &via.from);
    let t = cu.iter().position(|n| n == &via.to);
    match (i, f, t) {
        (Some(i), Some(f), Some(t)) => i >= f.min(t) && i <= f.max(t),
        _ => via.from == layer || via.to == layer,
    }
}

fn track_points(tr: &DocTrack) -> Vec<[f64; 2]> {
    if let Some(mid) = tr.arc_mid {
        sample_arc_points(tr.a, mid, tr.b, 12).unwrap_or_else(|_| vec![tr.a, tr.b])
    } else {
        vec![tr.a, tr.b]
    }
}

fn track_length(tr: &DocTrack) -> f64 {
    let pts = track_points(tr);
    pts.windows(2).map(|w| dist_pt(w[0], w[1])).sum()
}

fn polyline_bbox(pts: &[[f64; 2]], half_w: f64) -> [f64; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for &[x, y] in pts {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    [x0 - half_w, y0 - half_w, x1 + half_w, y1 + half_w]
}

#[derive(Debug, Clone)]
struct TrackObs {
    id: String,
    net: String,
    half_w: f64,
    req_clr: f64,
    pts: Vec<[f64; 2]>,
    bbox: [f64; 4],
    movable: bool,
}

#[derive(Debug, Clone)]
struct PadObs {
    pad: ResolvedPad,
    other_net: String,
    req_clr: f64,
}

#[derive(Debug, Clone)]
struct ViaObs {
    cx: f64,
    cy: f64,
    r: f64,
    other_net: String,
    req_clr: f64,
    bbox: [f64; 4],
}

#[derive(Debug, Clone)]
struct ZoneObs {
    poly: Vec<[f64; 2]>,
    other_net: String,
    req_clr: f64,
    bbox: [f64; 4],
}

#[derive(Debug, Clone)]
enum CutoutObs {
    Hole {
        cx: f64,
        cy: f64,
        r: f64,
        req_clr: f64,
        bbox: [f64; 4],
    },
    Poly {
        poly: Vec<[f64; 2]>,
        req_clr: f64,
        bbox: [f64; 4],
    },
}

#[derive(Debug, Clone)]
struct LayerObstacles {
    net: String,
    layer: String,
    rules: EffectiveRules,
    outline_poly: Vec<[f64; 2]>,
    pads: Vec<PadObs>,
    same_net_pads: Vec<ResolvedPad>,
    tracks: Vec<TrackObs>,
    vias: Vec<ViaObs>,
    zones: Vec<ZoneObs>,
    cutouts: Vec<CutoutObs>,
}

#[derive(Debug, Clone)]
struct ObsHit {
    hit: RouteClearanceHit,
    blocking_track_id: Option<String>,
    blocking_bbox: Option<[f64; 4]>,
    blocking_req_clr: f64,
}

fn build_layer_obstacles(
    doc: &PcbDoc,
    net: &str,
    layer: &str,
    exclude_track_ids: &BTreeSet<String>,
    extra_tracks: &[DocTrack],
) -> LayerObstacles {
    let rules = rules_for_net(doc, net);
    let outline_poly = outline_segments_to_ccw_polygon(&doc.board.outline, 12).unwrap_or_default();
    let all_pads = resolve_pads(doc);

    let mut pads = Vec::new();
    let mut same_net_pads = Vec::new();
    for p in all_pads {
        if !p.layers.iter().any(|l| l == layer) {
            continue;
        }
        let is_same = !net.trim().is_empty() && p.net.eq_ignore_ascii_case(net);
        if is_same {
            same_net_pads.push(p);
        } else {
            let other_net = if p.net.is_empty() {
                format!("{}.{}", p.refdes, p.num)
            } else {
                p.net.clone()
            };
            let req_clr = pair_clearance(doc, net, &p.net) + CLR_SAFETY_MM;
            pads.push(PadObs {
                pad: p,
                other_net,
                req_clr,
            });
        }
    }

    let mut tracks = Vec::new();
    for tr in doc.tracks.iter().chain(extra_tracks.iter()) {
        if tr.layer != layer || exclude_track_ids.contains(&tr.id) {
            continue;
        }
        if !net.trim().is_empty() && tr.net.eq_ignore_ascii_case(net) {
            continue;
        }
        let pts = track_points(tr);
        let half_w = 0.5 * tr.width;
        let bbox = polyline_bbox(&pts, half_w);
        let req_clr = pair_clearance(doc, net, &tr.net) + CLR_SAFETY_MM;
        let movable = tr.arc_mid.is_none() && !exclude_track_ids.contains(&tr.id);
        tracks.push(TrackObs {
            id: tr.id.clone(),
            net: tr.net.clone(),
            half_w,
            req_clr,
            pts,
            bbox,
            movable,
        });
    }

    let mut vias = Vec::new();
    for v in &doc.vias {
        if !via_spans_layer(doc, v, layer) {
            continue;
        }
        if !net.trim().is_empty() && v.net.eq_ignore_ascii_case(net) {
            continue;
        }
        let r = 0.5 * v.dia;
        let req_clr = pair_clearance(doc, net, &v.net) + CLR_SAFETY_MM;
        vias.push(ViaObs {
            cx: v.x,
            cy: v.y,
            r,
            other_net: if v.net.is_empty() {
                v.id.clone()
            } else {
                v.net.clone()
            },
            req_clr,
            bbox: [v.x - r, v.y - r, v.x + r, v.y + r],
        });
    }

    let mut zones = Vec::new();
    for z in &doc.zones {
        if z.layer != layer {
            continue;
        }
        if !net.trim().is_empty() && z.net.eq_ignore_ascii_case(net) {
            continue;
        }
        let Some(fills) = &z.fill else {
            continue;
        };
        let req_clr = pair_clearance(doc, net, &z.net).max(z.clearance) + CLR_SAFETY_MM;
        for poly in fills {
            if poly.len() < 3 {
                continue;
            }
            let bbox = polyline_bbox(poly, 0.0);
            zones.push(ZoneObs {
                poly: poly.clone(),
                other_net: if z.net.is_empty() {
                    z.id.clone()
                } else {
                    z.net.clone()
                },
                req_clr,
                bbox,
            });
        }
    }

    let hole_clr = rules.hole_clearance_mm.max(rules.edge_clearance_mm) + CLR_SAFETY_MM;
    let mut cutouts = Vec::new();
    for c in &doc.board.cutouts {
        match c.kind {
            CutoutKind::Hole => {
                if let (Some([cx, cy]), Some(dia)) = (c.center, c.dia) {
                    if dia > 0.0 {
                        let r = 0.5 * dia;
                        cutouts.push(CutoutObs::Hole {
                            cx,
                            cy,
                            r,
                            req_clr: hole_clr,
                            bbox: [cx - r, cy - r, cx + r, cy + r],
                        });
                    }
                }
            }
            CutoutKind::Slot => {
                if let (Some([x0, y0]), Some(w), Some(h)) = (c.origin, c.width, c.height) {
                    if w > 0.0 && h > 0.0 {
                        let x1 = x0 + w;
                        let y1 = y0 + h;
                        cutouts.push(CutoutObs::Poly {
                            poly: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
                            req_clr: rules.edge_clearance_mm + CLR_SAFETY_MM,
                            bbox: [x0, y0, x1, y1],
                        });
                    }
                }
            }
            CutoutKind::Polygon => {
                if c.poly.len() >= 3 {
                    let bbox = polyline_bbox(&c.poly, 0.0);
                    cutouts.push(CutoutObs::Poly {
                        poly: c.poly.clone(),
                        req_clr: rules.edge_clearance_mm + CLR_SAFETY_MM,
                        bbox,
                    });
                }
            }
        }
    }

    LayerObstacles {
        net: net.to_string(),
        layer: layer.to_string(),
        rules,
        outline_poly,
        pads,
        same_net_pads,
        tracks,
        vias,
        zones,
        cutouts,
    }
}

fn check_segment_clearance(
    a: [f64; 2],
    b: [f64; 2],
    half_w: f64,
    obs: &LayerObstacles,
    stop_at_first: bool,
) -> Vec<ObsHit> {
    let mut hits = Vec::new();
    let s_min_x = a[0].min(b[0]) - half_w;
    let s_min_y = a[1].min(b[1]) - half_w;
    let s_max_x = a[0].max(b[0]) + half_w;
    let s_max_y = a[1].max(b[1]) + half_w;

    // 1. Board outline & edge clearance
    if obs.outline_poly.len() >= 3 {
        let edge_req = obs.rules.edge_clearance_mm + CLR_SAFETY_MM;
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let out_a = !point_in_polygon(a, &obs.outline_poly);
        let out_b = !point_in_polygon(b, &obs.outline_poly);
        let out_m = !point_in_polygon(mid, &obs.outline_poly);
        let (ed, pt1, pt2) = dist_seg_poly_edges(a, b, &obs.outline_poly);
        let clr = if out_a || out_b || out_m {
            -ed - half_w
        } else {
            ed - half_w
        };
        if clr < edge_req - CLR_EPS {
            hits.push(ObsHit {
                hit: RouteClearanceHit {
                    kind: "edge".to_string(),
                    position_mm: pt1,
                    obstacle_mm: pt2,
                    measured_mm: clr.max(0.0),
                    required_mm: obs.rules.edge_clearance_mm,
                    other_net: "Edge.Cuts".to_string(),
                },
                blocking_track_id: None,
                blocking_bbox: None,
                blocking_req_clr: edge_req,
            });
            if stop_at_first {
                return hits;
            }
        }
    }

    // 2. Cutouts
    for cut in &obs.cutouts {
        match cut {
            CutoutObs::Hole {
                cx,
                cy,
                r,
                req_clr,
                bbox,
            } => {
                if s_max_x + req_clr < bbox[0]
                    || s_min_x - req_clr > bbox[2]
                    || s_max_y + req_clr < bbox[1]
                    || s_min_y - req_clr > bbox[3]
                {
                    continue;
                }
                let (cl_pt, cl_d) = closest_pt_on_seg([*cx, *cy], a, b);
                let clr = cl_d - *r - half_w;
                if clr < *req_clr - CLR_EPS {
                    hits.push(ObsHit {
                        hit: RouteClearanceHit {
                            kind: "cutout".to_string(),
                            position_mm: cl_pt,
                            obstacle_mm: [*cx, *cy],
                            measured_mm: clr.max(0.0),
                            required_mm: (*req_clr - CLR_SAFETY_MM).max(0.0),
                            other_net: "Cutout".to_string(),
                        },
                        blocking_track_id: None,
                        blocking_bbox: Some(*bbox),
                        blocking_req_clr: *req_clr,
                    });
                    if stop_at_first {
                        return hits;
                    }
                }
            }
            CutoutObs::Poly {
                poly,
                req_clr,
                bbox,
            } => {
                if s_max_x + req_clr < bbox[0]
                    || s_min_x - req_clr > bbox[2]
                    || s_max_y + req_clr < bbox[1]
                    || s_min_y - req_clr > bbox[3]
                {
                    continue;
                }
                let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                let inside = point_in_polygon(a, poly)
                    || point_in_polygon(b, poly)
                    || point_in_polygon(mid, poly);
                let (ed, pt1, pt2) = dist_seg_poly_edges(a, b, poly);
                let clr = if inside { -ed - half_w } else { ed - half_w };
                if clr < *req_clr - CLR_EPS {
                    hits.push(ObsHit {
                        hit: RouteClearanceHit {
                            kind: "cutout".to_string(),
                            position_mm: pt1,
                            obstacle_mm: pt2,
                            measured_mm: clr.max(0.0),
                            required_mm: (*req_clr - CLR_SAFETY_MM).max(0.0),
                            other_net: "Cutout".to_string(),
                        },
                        blocking_track_id: None,
                        blocking_bbox: Some(*bbox),
                        blocking_req_clr: *req_clr,
                    });
                    if stop_at_first {
                        return hits;
                    }
                }
            }
        }
    }

    // 3. Foreign pads
    for o in &obs.pads {
        if s_max_x + o.req_clr < o.pad.bbox[0]
            || s_min_x - o.req_clr > o.pad.bbox[2]
            || s_max_y + o.req_clr < o.pad.bbox[1]
            || s_min_y - o.req_clr > o.pad.bbox[3]
        {
            continue;
        }
        let (d, pt1, pt2) = dist_seg_pad(a, b, &o.pad);
        let clr = d - half_w;
        if clr < o.req_clr - CLR_EPS {
            hits.push(ObsHit {
                hit: RouteClearanceHit {
                    kind: if clr <= 0.0 { "short" } else { "pad" }.to_string(),
                    position_mm: pt1,
                    obstacle_mm: pt2,
                    measured_mm: clr.max(0.0),
                    required_mm: (o.req_clr - CLR_SAFETY_MM).max(0.0),
                    other_net: o.other_net.clone(),
                },
                blocking_track_id: None,
                blocking_bbox: Some(o.pad.bbox),
                blocking_req_clr: o.req_clr,
            });
            if stop_at_first {
                return hits;
            }
        }
    }

    // 4. Foreign tracks
    for o in &obs.tracks {
        if s_max_x + o.req_clr < o.bbox[0]
            || s_min_x - o.req_clr > o.bbox[2]
            || s_max_y + o.req_clr < o.bbox[1]
            || s_min_y - o.req_clr > o.bbox[3]
        {
            continue;
        }
        let mut best: Option<(f64, [f64; 2], [f64; 2])> = None;
        for seg in o.pts.windows(2) {
            let (d, pt1, pt2) = dist_seg_seg(a, b, seg[0], seg[1]);
            let clr = d - half_w - o.half_w;
            let is_better = match best {
                None => true,
                Some((b_clr, _, _)) => clr < b_clr,
            };
            if clr < o.req_clr - CLR_EPS && is_better {
                best = Some((clr, pt1, pt2));
            }
        }
        if let Some((clr, pt1, pt2)) = best {
            hits.push(ObsHit {
                hit: RouteClearanceHit {
                    kind: if clr <= 0.0 { "short" } else { "track" }.to_string(),
                    position_mm: pt1,
                    obstacle_mm: pt2,
                    measured_mm: clr.max(0.0),
                    required_mm: (o.req_clr - CLR_SAFETY_MM).max(0.0),
                    other_net: if o.net.is_empty() {
                        o.id.clone()
                    } else {
                        o.net.clone()
                    },
                },
                blocking_track_id: if o.movable { Some(o.id.clone()) } else { None },
                blocking_bbox: Some(o.bbox),
                blocking_req_clr: o.req_clr,
            });
            if stop_at_first {
                return hits;
            }
        }
    }

    // 5. Foreign vias
    for o in &obs.vias {
        if s_max_x + o.req_clr < o.bbox[0]
            || s_min_x - o.req_clr > o.bbox[2]
            || s_max_y + o.req_clr < o.bbox[1]
            || s_min_y - o.req_clr > o.bbox[3]
        {
            continue;
        }
        let (cl_pt, cl_d) = closest_pt_on_seg([o.cx, o.cy], a, b);
        let clr = cl_d - half_w - o.r;
        if clr < o.req_clr - CLR_EPS {
            hits.push(ObsHit {
                hit: RouteClearanceHit {
                    kind: if clr <= 0.0 { "short" } else { "via" }.to_string(),
                    position_mm: cl_pt,
                    obstacle_mm: [o.cx, o.cy],
                    measured_mm: clr.max(0.0),
                    required_mm: (o.req_clr - CLR_SAFETY_MM).max(0.0),
                    other_net: o.other_net.clone(),
                },
                blocking_track_id: None,
                blocking_bbox: Some(o.bbox),
                blocking_req_clr: o.req_clr,
            });
            if stop_at_first {
                return hits;
            }
        }
    }

    // 6. Foreign filled zones
    for o in &obs.zones {
        if s_max_x + o.req_clr < o.bbox[0]
            || s_min_x - o.req_clr > o.bbox[2]
            || s_max_y + o.req_clr < o.bbox[1]
            || s_min_y - o.req_clr > o.bbox[3]
        {
            continue;
        }
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let inside = point_in_polygon(a, &o.poly)
            || point_in_polygon(b, &o.poly)
            || point_in_polygon(mid, &o.poly);
        let (ed, pt1, pt2) = dist_seg_poly_edges(a, b, &o.poly);
        let clr = if inside { -ed - half_w } else { ed - half_w };
        if clr < o.req_clr - CLR_EPS {
            hits.push(ObsHit {
                hit: RouteClearanceHit {
                    kind: if clr <= 0.0 { "short" } else { "zone" }.to_string(),
                    position_mm: pt1,
                    obstacle_mm: pt2,
                    measured_mm: clr.max(0.0),
                    required_mm: (o.req_clr - CLR_SAFETY_MM).max(0.0),
                    other_net: o.other_net.clone(),
                },
                blocking_track_id: None,
                blocking_bbox: Some(o.bbox),
                blocking_req_clr: o.req_clr,
            });
            if stop_at_first {
                return hits;
            }
        }
    }

    hits
}

fn check_tracks_clearance(
    tracks: &[DocTrack],
    obs: &LayerObstacles,
    stop_at_first: bool,
) -> Vec<ObsHit> {
    let mut all = Vec::new();
    for tr in tracks {
        let pts = track_points(tr);
        let half_w = 0.5 * tr.width;
        for w in pts.windows(2) {
            let hs = check_segment_clearance(w[0], w[1], half_w, obs, stop_at_first);
            if !hs.is_empty() {
                all.extend(hs);
                if stop_at_first {
                    return all;
                }
            }
        }
    }
    all
}

// ---------------------------------------------------------------------------
// 45-degree octilinear & rounded-arc track builders + ID allocation
// ---------------------------------------------------------------------------

struct IdAlloc {
    used: BTreeSet<String>,
    counters: BTreeMap<String, usize>,
}

impl IdAlloc {
    fn from_doc(doc: &PcbDoc) -> Self {
        let mut used = BTreeSet::new();
        for c in &doc.board.cutouts {
            used.insert(c.id.clone());
        }
        for n in &doc.nets {
            used.insert(n.id.clone());
        }
        for p in &doc.parts {
            used.insert(p.id.clone());
        }
        for t in &doc.tracks {
            used.insert(t.id.clone());
        }
        for v in &doc.vias {
            used.insert(v.id.clone());
        }
        for z in &doc.zones {
            used.insert(z.id.clone());
        }
        for tx in &doc.texts {
            used.insert(tx.id.clone());
        }
        for d in &doc.dims {
            used.insert(d.id.clone());
        }
        for w in &doc.drc_waivers {
            used.insert(w.id.clone());
        }
        Self {
            used,
            counters: BTreeMap::new(),
        }
    }

    fn next(&mut self, prefix: &str) -> String {
        let entry = self.counters.entry(prefix.to_string()).or_insert(1);
        loop {
            let cand = format!("{prefix}-{entry}");
            *entry += 1;
            if self.used.insert(cand.clone()) {
                return cand;
            }
        }
    }
}

fn build_octilinear(a: [f64; 2], b: [f64; 2], posture: u8) -> Vec<[f64; 2]> {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    if dx.hypot(dy) < MIN_SEG_LEN {
        return vec![[r6(a[0]), r6(a[1])]];
    }
    let adx = dx.abs();
    let ady = dy.abs();
    let diag = adx.min(ady);
    let straight = (adx - ady).abs();
    if diag < MIN_SEG_LEN || straight < MIN_SEG_LEN {
        return vec![[r6(a[0]), r6(a[1])], [r6(b[0]), r6(b[1])]];
    }
    let sx = if dx >= 0.0 { 1.0 } else { -1.0 };
    let sy = if dy >= 0.0 { 1.0 } else { -1.0 };
    let corner = if posture == 0 {
        if adx > ady {
            [r6(b[0] - sx * diag), r6(a[1])]
        } else {
            [r6(a[0]), r6(b[1] - sy * diag)]
        }
    } else if adx > ady {
        [r6(a[0] + sx * diag), r6(b[1])]
    } else {
        [r6(b[0]), r6(a[1] + sy * diag)]
    };
    vec![[r6(a[0]), r6(a[1])], corner, [r6(b[0]), r6(b[1])]]
}

fn clean_polyline(raw: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut pts: Vec<[f64; 2]> = Vec::new();
    for &p in raw {
        let q = [r6(p[0]), r6(p[1])];
        let keep_pt = match pts.last() {
            None => true,
            Some(last) => dist_pt(*last, q) >= MIN_SEG_LEN,
        };
        if keep_pt {
            pts.push(q);
        }
    }
    if pts.len() <= 2 {
        return pts;
    }
    let mut out = vec![pts[0]];
    for i in 1..pts.len() - 1 {
        let prev = *out.last().unwrap();
        let cur = pts[i];
        let next = pts[i + 1];
        let ux = cur[0] - prev[0];
        let uy = cur[1] - prev[1];
        let vx = next[0] - cur[0];
        let vy = next[1] - cur[1];
        let lu = ux.hypot(uy);
        let lv = vx.hypot(vy);
        if lu < MIN_SEG_LEN || lv < MIN_SEG_LEN {
            continue;
        }
        let cross = ((ux * vy - uy * vx) / (lu * lv)).abs();
        let dot = (ux * vx + uy * vy) / (lu * lv);
        if cross < 1e-4 && dot > 0.0 {
            continue;
        }
        out.push(cur);
    }
    out.push(*pts.last().unwrap());
    out
}

fn make_doc_track(
    ids: &mut IdAlloc,
    net: &str,
    layer: &str,
    width: f64,
    a: [f64; 2],
    b: [f64; 2],
    arc_mid: Option<[f64; 2]>,
) -> DocTrack {
    DocTrack {
        id: ids.next("trk"),
        net: net.to_string(),
        layer: layer.to_string(),
        width: r6(width),
        a: [r6(a[0]), r6(a[1])],
        b: [r6(b[0]), r6(b[1])],
        arc_mid: arc_mid.map(|m| [r6(m[0]), r6(m[1])]),
        extra: BTreeMap::new(),
    }
}

fn polyline_to_tracks(
    raw: &[[f64; 2]],
    net: &str,
    layer: &str,
    width: f64,
    corner_mode: RouteCornerMode,
    ids: &mut IdAlloc,
) -> Vec<DocTrack> {
    let pts = clean_polyline(raw);
    if pts.len() < 2 {
        return Vec::new();
    }
    if corner_mode != RouteCornerMode::Arc || pts.len() < 3 {
        return pts
            .windows(2)
            .filter(|w| dist_pt(w[0], w[1]) >= MIN_SEG_LEN)
            .map(|w| make_doc_track(ids, net, layer, width, w[0], w[1], None))
            .collect();
    }

    let r_target = (width * 2.2).max(0.65);
    let leg_lens: Vec<f64> = pts.windows(2).map(|w| dist_pt(w[0], w[1])).collect();
    let mut trims = vec![0.0_f64; pts.len()];
    for i in 1..pts.len() - 1 {
        let l1 = leg_lens[i - 1];
        let l2 = leg_lens[i];
        if l1 < 0.08 || l2 < 0.08 {
            continue;
        }
        let u1 = [
            (pts[i - 1][0] - pts[i][0]) / l1,
            (pts[i - 1][1] - pts[i][1]) / l1,
        ];
        let u2 = [
            (pts[i + 1][0] - pts[i][0]) / l2,
            (pts[i + 1][1] - pts[i][1]) / l2,
        ];
        let dot = (u1[0] * u2[0] + u1[1] * u2[1]).clamp(-1.0, 1.0);
        if !(-0.995..=0.995).contains(&dot) {
            continue;
        }
        let half = 0.5 * dot.acos();
        let tan_half = half.tan();
        if tan_half <= 1e-4 {
            continue;
        }
        let avail1 = if i == 1 { 0.85 } else { 0.48 } * l1;
        let avail2 = if i == pts.len() - 2 { 0.85 } else { 0.48 } * l2;
        let t_len = (r_target / tan_half).min(avail1).min(avail2);
        if t_len >= 0.04 && t_len * tan_half >= 0.04 {
            trims[i] = t_len;
        }
    }

    let mut out = Vec::new();
    let mut cursor = pts[0];
    for i in 1..pts.len() - 1 {
        let cur = pts[i];
        let t_len = trims[i];
        if t_len <= 0.0 {
            if dist_pt(cursor, cur) >= MIN_SEG_LEN {
                out.push(make_doc_track(ids, net, layer, width, cursor, cur, None));
                cursor = cur;
            }
            continue;
        }
        let l1 = leg_lens[i - 1];
        let l2 = leg_lens[i];
        let u1 = [(pts[i - 1][0] - cur[0]) / l1, (pts[i - 1][1] - cur[1]) / l1];
        let u2 = [(pts[i + 1][0] - cur[0]) / l2, (pts[i + 1][1] - cur[1]) / l2];
        let dot = (u1[0] * u2[0] + u1[1] * u2[1]).clamp(-1.0, 1.0);
        let half = 0.5 * dot.acos();
        let r = t_len * half.tan();
        let t1 = [r6(cur[0] + u1[0] * t_len), r6(cur[1] + u1[1] * t_len)];
        let t2 = [r6(cur[0] + u2[0] * t_len), r6(cur[1] + u2[1] * t_len)];
        let bx = u1[0] + u2[0];
        let by = u1[1] + u2[1];
        let bl = bx.hypot(by);
        if bl < 1e-6 {
            if dist_pt(cursor, cur) >= MIN_SEG_LEN {
                out.push(make_doc_track(ids, net, layer, width, cursor, cur, None));
                cursor = cur;
            }
            continue;
        }
        let bis = [bx / bl, by / bl];
        let center_dist = r / half.sin();
        let ox = cur[0] + bis[0] * center_dist;
        let oy = cur[1] + bis[1] * center_dist;
        let mid = [r6(ox - bis[0] * r), r6(oy - bis[1] * r)];
        let det = (2.0
            * (t1[0] * (mid[1] - t2[1]) + mid[0] * (t2[1] - t1[1]) + t2[0] * (t1[1] - mid[1])))
            .abs();
        if det < 1e-7 {
            if dist_pt(cursor, cur) >= MIN_SEG_LEN {
                out.push(make_doc_track(ids, net, layer, width, cursor, cur, None));
                cursor = cur;
            }
            continue;
        }
        if dist_pt(cursor, t1) >= MIN_SEG_LEN {
            out.push(make_doc_track(ids, net, layer, width, cursor, t1, None));
        }
        out.push(make_doc_track(ids, net, layer, width, t1, t2, Some(mid)));
        cursor = t2;
    }
    let last = *pts.last().unwrap();
    if dist_pt(cursor, last) >= MIN_SEG_LEN {
        out.push(make_doc_track(ids, net, layer, width, cursor, last, None));
    }
    out
}

// ---------------------------------------------------------------------------
// Walk-around solver (octagonal detour + bounded 8-dir 45° A* + smoothing)
// ---------------------------------------------------------------------------

fn crop_obstacles(obs: &LayerObstacles, box_mm: [f64; 4]) -> LayerObstacles {
    let [x0, y0, x1, y1] = box_mm;
    let keep = |bbox: [f64; 4], req: f64| -> bool {
        let m = req + 1.0;
        bbox[2] + m >= x0 && bbox[0] - m <= x1 && bbox[3] + m >= y0 && bbox[1] - m <= y1
    };
    LayerObstacles {
        net: obs.net.clone(),
        layer: obs.layer.clone(),
        rules: obs.rules.clone(),
        outline_poly: obs.outline_poly.clone(),
        pads: obs
            .pads
            .iter()
            .filter(|o| keep(o.pad.bbox, o.req_clr))
            .cloned()
            .collect(),
        same_net_pads: Vec::new(),
        tracks: obs
            .tracks
            .iter()
            .filter(|o| keep(o.bbox, o.req_clr))
            .cloned()
            .collect(),
        vias: obs
            .vias
            .iter()
            .filter(|o| keep(o.bbox, o.req_clr))
            .cloned()
            .collect(),
        zones: obs
            .zones
            .iter()
            .filter(|o| keep(o.bbox, o.req_clr))
            .cloned()
            .collect(),
        cutouts: obs
            .cutouts
            .iter()
            .filter(|c| match c {
                CutoutObs::Hole { bbox, req_clr, .. } | CutoutObs::Poly { bbox, req_clr, .. } => {
                    keep(*bbox, *req_clr)
                }
            })
            .cloned()
            .collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn try_single_obstacle_detour(
    start: [f64; 2],
    end: [f64; 2],
    bbox: [f64; 4],
    req_clr: f64,
    width: f64,
    posture: u8,
    corner_mode: RouteCornerMode,
    obs: &LayerObstacles,
    ids: &mut IdAlloc,
) -> Option<Vec<DocTrack>> {
    let half_w = 0.5 * width;
    let margin = half_w + req_clr + 0.08;
    let x0 = bbox[0] - margin;
    let y0 = bbox[1] - margin;
    let x1 = bbox[2] + margin;
    let y1 = bbox[3] + margin;
    let mx = 0.5 * (x0 + x1);
    let my = 0.5 * (y0 + y1);

    let candidates: &[&[[f64; 2]]] = &[
        &[[x0, my]],
        &[[x1, my]],
        &[[mx, y0]],
        &[[mx, y1]],
        &[[x0, y0]],
        &[[x1, y0]],
        &[[x1, y1]],
        &[[x0, y1]],
        &[[x0, y0], [x1, y0]],
        &[[x0, y1], [x1, y1]],
        &[[x0, y0], [x0, y1]],
        &[[x1, y0], [x1, y1]],
    ];

    let mut best: Option<(f64, Vec<[f64; 2]>)> = None;
    for wps in candidates {
        for p0 in [posture, 1 - posture] {
            let mut chain = vec![start];
            let mut prev = start;
            for &wp in *wps {
                let leg = build_octilinear(prev, wp, p0);
                chain.extend_from_slice(&leg[1..]);
                prev = wp;
            }
            let tail = build_octilinear(prev, end, 1 - p0);
            chain.extend_from_slice(&tail[1..]);
            let cleaned = clean_polyline(&chain);
            let mut ok = cleaned.len() >= 2;
            for w in cleaned.windows(2) {
                if !check_segment_clearance(w[0], w[1], half_w, obs, true).is_empty() {
                    ok = false;
                    break;
                }
            }
            if ok {
                let len: f64 = cleaned.windows(2).map(|w| dist_pt(w[0], w[1])).sum();
                let is_better = match &best {
                    None => true,
                    Some((b_len, _)) => len < *b_len,
                };
                if is_better {
                    best = Some((len, cleaned));
                }
            }
        }
    }

    let (_, poly) = best?;
    let segs = polyline_to_tracks(&poly, &obs.net, &obs.layer, width, corner_mode, ids);
    if !segs.is_empty() && check_tracks_clearance(&segs, obs, true).is_empty() {
        return Some(segs);
    }
    let segs45 = polyline_to_tracks(
        &poly,
        &obs.net,
        &obs.layer,
        width,
        RouteCornerMode::Miter45,
        ids,
    );
    if !segs45.is_empty() && check_tracks_clearance(&segs45, obs, true).is_empty() {
        Some(segs45)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy)]
struct AStarNode {
    ix: i32,
    iy: i32,
    dir: i8,
    g: f64,
    f: f64,
}

impl PartialEq for AStarNode {
    fn eq(&self, other: &Self) -> bool {
        self.f.to_bits() == other.f.to_bits() && self.ix == other.ix && self.iy == other.iy
    }
}

impl Eq for AStarNode {}

impl PartialOrd for AStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .total_cmp(&self.f)
            .then_with(|| other.g.total_cmp(&self.g))
            .then_with(|| self.ix.cmp(&other.ix))
            .then_with(|| self.iy.cmp(&other.iy))
    }
}

fn smooth_octilinear_path(pts: &[[f64; 2]], half_w: f64, obs: &LayerObstacles) -> Vec<[f64; 2]> {
    let cleaned = clean_polyline(pts);
    if cleaned.len() <= 2 {
        return cleaned;
    }
    let mut out = vec![cleaned[0]];
    let mut i = 0usize;
    while i < cleaned.len() - 1 {
        let mut jumped = false;
        for j in (i + 2..cleaned.len()).rev() {
            for p in [0u8, 1u8] {
                let cand = build_octilinear(cleaned[i], cleaned[j], p);
                let ok = cand
                    .windows(2)
                    .all(|w| check_segment_clearance(w[0], w[1], half_w, obs, true).is_empty());
                if ok {
                    out.extend_from_slice(&cand[1..]);
                    i = j;
                    jumped = true;
                    break;
                }
            }
            if jumped {
                break;
            }
        }
        if !jumped {
            out.push(cleaned[i + 1]);
            i += 1;
        }
    }
    clean_polyline(&out)
}

fn astar_walk_around_polyline(
    start: [f64; 2],
    end: [f64; 2],
    half_w: f64,
    obs: &LayerObstacles,
) -> Option<Vec<[f64; 2]>> {
    let dist = dist_pt(start, end);
    let clr = obs.rules.clearance_mm;
    let mut step = ((2.0 * half_w).min(clr) * 1.15).clamp(0.20, 0.50);
    if dist > 18.0 {
        step = step.max(dist / 45.0);
    }
    if dist > 40.0 {
        step = step.max(dist / 60.0);
    }

    let pad = (dist * 0.55).clamp(3.5, 10.0);
    let box_mm = [
        start[0].min(end[0]) - pad,
        start[1].min(end[1]) - pad,
        start[0].max(end[0]) + pad,
        start[1].max(end[1]) + pad,
    ];
    let local_obs = crop_obstacles(obs, box_mm);

    let gx_min = ((box_mm[0] - start[0]) / step).floor() as i32;
    let gx_max = ((box_mm[2] - start[0]) / step).ceil() as i32;
    let gy_min = ((box_mm[1] - start[1]) / step).floor() as i32;
    let gy_max = ((box_mm[3] - start[1]) / step).ceil() as i32;

    let to_world = |ix: i32, iy: i32| {
        [
            start[0] + f64::from(ix) * step,
            start[1] + f64::from(iy) * step,
        ]
    };
    let heur = |wx: f64, wy: f64| {
        let dx = (end[0] - wx).abs();
        let dy = (end[1] - wy).abs();
        dx.max(dy) + (SQRT_2 - 1.0) * dx.min(dy)
    };

    const DIRS_8: [(i32, i32, f64); 8] = [
        (1, 0, 1.0),
        (1, 1, SQRT_2),
        (0, 1, 1.0),
        (-1, 1, SQRT_2),
        (-1, 0, 1.0),
        (-1, -1, SQRT_2),
        (0, -1, 1.0),
        (1, -1, SQRT_2),
    ];

    let mut open = BinaryHeap::new();
    let mut g_score: BTreeMap<(i32, i32), f64> = BTreeMap::new();
    let mut came_from: BTreeMap<(i32, i32), (i32, i32)> = BTreeMap::new();
    g_score.insert((0, 0), 0.0);
    open.push(AStarNode {
        ix: 0,
        iy: 0,
        dir: -1,
        g: 0.0,
        f: heur(start[0], start[1]),
    });

    let bend_cost = step * 0.12;
    let snap_dist = step * 1.65;
    let mut expanded = 0usize;
    let mut goal_key: Option<(i32, i32)> = None;

    while let Some(cur) = open.pop() {
        if expanded >= ASTAR_MAX_EXPANDED {
            break;
        }
        let ck = (cur.ix, cur.iy);
        if cur.g > g_score.get(&ck).copied().unwrap_or(f64::INFINITY) + 1e-9 {
            continue;
        }
        expanded += 1;

        let cp = to_world(cur.ix, cur.iy);
        let d_end = dist_pt(cp, end);
        if d_end <= snap_dist
            && (d_end < MIN_SEG_LEN
                || check_segment_clearance(cp, end, half_w, &local_obs, true).is_empty())
        {
            goal_key = Some(ck);
            break;
        }

        for (d_idx, &(dx, dy, mult)) in DIRS_8.iter().enumerate() {
            let nx = cur.ix + dx;
            let ny = cur.iy + dy;
            if nx < gx_min || nx > gx_max || ny < gy_min || ny > gy_max {
                continue;
            }
            let nk = (nx, ny);
            let dir_i8 = d_idx as i8;
            let ng = cur.g
                + step * mult
                + if cur.dir >= 0 && cur.dir != dir_i8 {
                    bend_cost
                } else {
                    0.0
                };
            if ng >= g_score.get(&nk).copied().unwrap_or(f64::INFINITY) - 1e-9 {
                continue;
            }
            let np = to_world(nx, ny);
            if !check_segment_clearance(cp, np, half_w, &local_obs, true).is_empty() {
                continue;
            }
            g_score.insert(nk, ng);
            came_from.insert(nk, ck);
            open.push(AStarNode {
                ix: nx,
                iy: ny,
                dir: dir_i8,
                g: ng,
                f: ng + heur(np[0], np[1]) * 1.05,
            });
        }
    }

    let mut cur_k = goal_key?;
    let mut rev = vec![end];
    loop {
        rev.push(to_world(cur_k.0, cur_k.1));
        let Some(&prev) = came_from.get(&cur_k) else {
            break;
        };
        cur_k = prev;
    }
    rev.reverse();
    let smoothed = smooth_octilinear_path(&rev, half_w, &local_obs);
    let ok = smoothed.len() >= 2
        && smoothed
            .windows(2)
            .all(|w| check_segment_clearance(w[0], w[1], half_w, obs, true).is_empty());
    if ok {
        Some(smoothed)
    } else {
        None
    }
}

fn solve_walk_around_only(
    start: [f64; 2],
    end: [f64; 2],
    width: f64,
    posture: u8,
    corner_mode: RouteCornerMode,
    obs: &LayerObstacles,
    ids: &mut IdAlloc,
) -> (RouteResolutionKind, Vec<DocTrack>, Vec<ObsHit>) {
    if dist_pt(start, end) < MIN_SEG_LEN {
        return (RouteResolutionKind::Direct, Vec::new(), Vec::new());
    }

    let mk = |p: u8, cm: RouteCornerMode, alloc: &mut IdAlloc| {
        let poly = build_octilinear(start, end, p);
        polyline_to_tracks(&poly, &obs.net, &obs.layer, width, cm, alloc)
    };

    let primary = mk(posture, corner_mode, ids);
    let v_primary = check_tracks_clearance(&primary, obs, false);
    if v_primary.is_empty() {
        return (RouteResolutionKind::Direct, primary, Vec::new());
    }
    if corner_mode == RouteCornerMode::Arc {
        let primary45 = mk(posture, RouteCornerMode::Miter45, ids);
        if check_tracks_clearance(&primary45, obs, true).is_empty() {
            return (RouteResolutionKind::Direct, primary45, Vec::new());
        }
    }

    let alt = mk(1 - posture, corner_mode, ids);
    if check_tracks_clearance(&alt, obs, true).is_empty() {
        return (RouteResolutionKind::WalkAround, alt, Vec::new());
    }
    if corner_mode == RouteCornerMode::Arc {
        let alt45 = mk(1 - posture, RouteCornerMode::Miter45, ids);
        if check_tracks_clearance(&alt45, obs, true).is_empty() {
            return (RouteResolutionKind::WalkAround, alt45, Vec::new());
        }
    }

    let half_w = 0.5 * width;
    if !check_segment_clearance(end, end, half_w, obs, true).is_empty()
        || !check_segment_clearance(start, start, half_w, obs, true).is_empty()
    {
        return (RouteResolutionKind::Blocked, primary, v_primary);
    }

    if let Some(hit) = v_primary.iter().find(|h| h.blocking_bbox.is_some()) {
        if let Some(detour) = try_single_obstacle_detour(
            start,
            end,
            hit.blocking_bbox.unwrap(),
            hit.blocking_req_clr,
            width,
            posture,
            corner_mode,
            obs,
            ids,
        ) {
            return (RouteResolutionKind::WalkAround, detour, Vec::new());
        }
    }

    if let Some(poly) = astar_walk_around_polyline(start, end, half_w, obs) {
        let segs = polyline_to_tracks(&poly, &obs.net, &obs.layer, width, corner_mode, ids);
        if !segs.is_empty() && check_tracks_clearance(&segs, obs, true).is_empty() {
            return (RouteResolutionKind::WalkAround, segs, Vec::new());
        }
        let segs45 = polyline_to_tracks(
            &poly,
            &obs.net,
            &obs.layer,
            width,
            RouteCornerMode::Miter45,
            ids,
        );
        if !segs45.is_empty() && check_tracks_clearance(&segs45, obs, true).is_empty() {
            return (RouteResolutionKind::WalkAround, segs45, Vec::new());
        }
    }

    (RouteResolutionKind::Blocked, primary, v_primary)
}

// ---------------------------------------------------------------------------
// 1. Push-and-Shove Router with Bounded Cascade & Walk-Around Fallback
// ---------------------------------------------------------------------------

fn endpoint_is_pinned(
    doc: &PcbDoc,
    pads: &[ResolvedPad],
    tr: &DocTrack,
    pt: [f64; 2],
    ignore_ids: &BTreeSet<String>,
) -> bool {
    let touches_pad = pads.iter().any(|p| {
        p.layers.iter().any(|l| l == &tr.layer)
            && (p.net.is_empty() || tr.net.is_empty() || p.net.eq_ignore_ascii_case(&tr.net))
            && dist_pt_pad(pt, p) <= TOUCH_TOL
    });
    if touches_pad {
        return true;
    }
    let touches_via = doc.vias.iter().any(|v| {
        via_spans_layer(doc, v, &tr.layer)
            && (v.net.is_empty() || tr.net.is_empty() || v.net.eq_ignore_ascii_case(&tr.net))
            && dist_pt(pt, [v.x, v.y]) <= 0.5 * v.dia + TOUCH_TOL
    });
    if touches_via {
        return true;
    }
    let in_same_net_fill = !tr.net.is_empty()
        && doc
            .zones
            .iter()
            .filter(|z| z.layer == tr.layer && z.net.eq_ignore_ascii_case(&tr.net))
            .flat_map(|z| z.fill.iter().flatten())
            .any(|poly| poly.len() >= 3 && point_in_polygon(pt, poly));
    if in_same_net_fill {
        return true;
    }
    // T-junction onto interior of another same-net track
    doc.tracks.iter().any(|o| {
        o.id != tr.id
            && !ignore_ids.contains(&o.id)
            && o.layer == tr.layer
            && (o.net.is_empty() || tr.net.is_empty() || o.net.eq_ignore_ascii_case(&tr.net))
            && dist_pt(pt, o.a) > TOUCH_TOL
            && dist_pt(pt, o.b) > TOUCH_TOL
            && track_points(o)
                .windows(2)
                .any(|w| closest_pt_on_seg(pt, w[0], w[1]).1 <= 0.5 * o.width + TOUCH_TOL)
    })
}

/// Copper touching the interior of a track: contact span `a..b` (a point unless it is a track
/// segment), its centerline distance, and the contact position along the touched track.
struct Attachment {
    a: [f64; 2],
    b: [f64; 2],
    dist: f64,
    at: f64,
}

/// Same-net copper joined to the interior of straight track `tr` (tee branches, crossings, pads,
/// vias and zone fills away from its endpoints).
/// Endpoint contacts are excluded: those are kept by breakout legs or by moving the neighbor.
fn interior_attachments(doc: &PcbDoc, pads: &[ResolvedPad], tr: &DocTrack) -> Vec<Attachment> {
    let same_net = |net: &str| net.trim().eq_ignore_ascii_case(tr.net.trim());
    let off_ends = |p: [f64; 2]| dist_pt(p, tr.a) > TOUCH_TOL && dist_pt(p, tr.b) > TOUCH_TOL;
    let reach = 0.5 * tr.width + TOUCH_TOL;
    let point = |c: [f64; 2]| {
        let (q, dist) = closest_pt_on_seg(c, tr.a, tr.b);
        Attachment {
            a: c,
            b: c,
            dist,
            at: dist_pt(tr.a, q),
        }
    };
    let mut out = Vec::new();

    for p in pads {
        if same_net(&p.net)
            && p.layers.iter().any(|l| l == &tr.layer)
            && dist_pt_pad(tr.a, p) > TOUCH_TOL
            && dist_pt_pad(tr.b, p) > TOUCH_TOL
            && dist_seg_pad(tr.a, tr.b, p).0 <= reach
        {
            out.push(point([p.x, p.y]));
        }
    }
    for v in &doc.vias {
        let c = [v.x, v.y];
        let r = 0.5 * v.dia;
        if same_net(&v.net)
            && via_spans_layer(doc, v, &tr.layer)
            && dist_pt(tr.a, c) > r + TOUCH_TOL
            && dist_pt(tr.b, c) > r + TOUCH_TOL
            && point(c).dist <= r + reach
        {
            out.push(point(c));
        }
    }
    for o in &doc.tracks {
        if o.id == tr.id || o.layer != tr.layer || !same_net(&o.net) {
            continue;
        }
        for w in track_points(o).windows(2) {
            let (dist, on_tr, _) = dist_seg_seg(tr.a, tr.b, w[0], w[1]);
            if dist <= reach + 0.5 * o.width && off_ends(on_tr) {
                out.push(Attachment {
                    a: w[0],
                    b: w[1],
                    dist,
                    at: dist_pt(tr.a, on_tr),
                });
            }
        }
    }
    for z in &doc.zones {
        if z.layer != tr.layer || !same_net(&z.net) {
            continue;
        }
        for poly in z.fill.iter().flatten().filter(|p| p.len() >= 3) {
            if point_in_polygon(tr.a, poly) || point_in_polygon(tr.b, poly) {
                continue;
            }
            let (d, on_tr, on_z) = dist_seg_poly_edges(tr.a, tr.b, poly);
            if d <= reach && off_ends(on_tr) {
                out.push(point(on_z));
            }
        }
    }
    out
}

/// `true` when straight track `moved` still reaches every contact in `attachments`.
fn keeps_attachments(moved: &DocTrack, attachments: &[Attachment]) -> bool {
    attachments
        .iter()
        .all(|c| dist_seg_seg(moved.a, moved.b, c.a, c.b).0 <= c.dist + 1e-6)
}

#[derive(Debug, Clone)]
struct ShoveState {
    working_doc: PcbDoc,
    modified_by_id: BTreeMap<String, DocTrack>,
    added_breakouts: Vec<DocTrack>,
    shoved_ids: BTreeSet<String>,
}

/// Computes candidate displacement vectors to push `target` clear of all `pusher_tracks`.
fn candidate_shove_vectors(
    target: &DocTrack,
    pusher_tracks: &[DocTrack],
    req_sep: f64,
) -> Vec<[f64; 2]> {
    let mut dirs: Vec<[f64; 2]> = Vec::new();
    let dx = target.b[0] - target.a[0];
    let dy = target.b[1] - target.a[1];
    let len = dx.hypot(dy);
    if len > MIN_SEG_LEN {
        let nx = -dy / len;
        let ny = dx / len;
        dirs.push([nx, ny]);
        dirs.push([-nx, -ny]);
    }
    if let Some(p0) = pusher_tracks.first() {
        let pdx = p0.b[0] - p0.a[0];
        let pdy = p0.b[1] - p0.a[1];
        let plen = pdx.hypot(pdy);
        if plen > MIN_SEG_LEN {
            let pnx = -pdy / plen;
            let pny = pdx / plen;
            let is_dup = |v: [f64; 2]| {
                dirs.iter()
                    .any(|d| (d[0] * v[0] + d[1] * v[1]).abs() > 0.995)
            };
            if !is_dup([pnx, pny]) {
                dirs.push([pnx, pny]);
                dirs.push([-pnx, -pny]);
            }
        }
    }
    if dirs.is_empty() {
        dirs.push([0.0, 1.0]);
        dirs.push([0.0, -1.0]);
        dirs.push([1.0, 0.0]);
        dirs.push([-1.0, 0.0]);
    }

    let mut out = Vec::new();
    for dir in dirs {
        // Compute minimum scalar shift `s > 0` along `dir` so `target + s*dir` clears `pusher_tracks`
        let mut lo = 0.0_f64;
        let mut hi = req_sep.max(0.2);
        let clears = |shift: f64| -> bool {
            let sa = [target.a[0] + dir[0] * shift, target.a[1] + dir[1] * shift];
            let sb = [target.b[0] + dir[0] * shift, target.b[1] + dir[1] * shift];
            pusher_tracks.iter().all(|p| {
                let pts = track_points(p);
                pts.windows(2)
                    .all(|w| dist_seg_seg(sa, sb, w[0], w[1]).0 >= req_sep)
            })
        };
        let mut found = false;
        for _ in 0..8 {
            if clears(hi) {
                found = true;
                break;
            }
            hi *= 1.8;
            if hi > 25.0 {
                break;
            }
        }
        if !found {
            continue;
        }
        for _ in 0..14 {
            let mid = 0.5 * (lo + hi);
            if clears(mid) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let mag = hi + 0.04;
        out.push([r6(dir[0] * mag), r6(dir[1] * mag)]);
    }

    // Try smallest displacements first
    out.sort_by(|a, b| a[0].hypot(a[1]).total_cmp(&b[0].hypot(b[1])));
    out
}

#[allow(clippy::too_many_arguments)]
fn try_shove_track_recursive(
    state: &ShoveState,
    target_id: &str,
    pusher_tracks: &[DocTrack],
    pusher_net: &str,
    locked_track_ids: &BTreeSet<String>,
    depth: usize,
    max_depth: usize,
    ids: &mut IdAlloc,
) -> Option<ShoveState> {
    if depth > max_depth || locked_track_ids.contains(target_id) {
        return None;
    }
    let target = state
        .working_doc
        .tracks
        .iter()
        .find(|t| t.id == target_id)?
        .clone();
    if target.arc_mid.is_some() {
        return None;
    }

    let req_clr = pair_clearance(&state.working_doc, pusher_net, &target.net) + CLR_SAFETY_MM;
    let max_pw = pusher_tracks
        .iter()
        .map(|t| t.width)
        .fold(0.0_f64, f64::max);
    let req_sep = 0.5 * max_pw + 0.5 * target.width + req_clr + 0.02;

    let candidates = candidate_shove_vectors(&target, pusher_tracks, req_sep);
    let pads = resolve_pads(&state.working_doc);

    let mut ignore_self = BTreeSet::new();
    ignore_self.insert(target.id.clone());
    let pin_a = endpoint_is_pinned(&state.working_doc, &pads, &target, target.a, &ignore_self);
    let pin_b = endpoint_is_pinned(&state.working_doc, &pads, &target, target.b, &ignore_self);

    // Find same-net, same-layer neighbor tracks sharing an unpinned endpoint with `target`
    let mut neighbor_edits_base: Vec<(DocTrack, bool, bool)> = Vec::new();
    for other in &state.working_doc.tracks {
        if other.id == target.id || other.layer != target.layer {
            continue;
        }
        if !target.net.is_empty()
            && !other.net.is_empty()
            && !other.net.eq_ignore_ascii_case(&target.net)
        {
            continue;
        }
        let fa = (!pin_a && dist_pt(other.a, target.a) <= TOUCH_TOL)
            || (!pin_b && dist_pt(other.a, target.b) <= TOUCH_TOL);
        let fb = (!pin_a && dist_pt(other.b, target.a) <= TOUCH_TOL)
            || (!pin_b && dist_pt(other.b, target.b) <= TOUCH_TOL);
        if fa || fb {
            if other.arc_mid.is_some() {
                return None;
            }
            neighbor_edits_base.push((other.clone(), fa, fb));
        }
    }

    // Copper teed into the interior of any track that is about to move must stay connected
    let target_att = interior_attachments(&state.working_doc, &pads, &target);
    let neighbor_att: Vec<_> = neighbor_edits_base
        .iter()
        .map(|(n, _, _)| interior_attachments(&state.working_doc, &pads, n))
        .collect();

    'cand: for disp in candidates {
        let na = [r6(target.a[0] + disp[0]), r6(target.a[1] + disp[1])];
        let nb = [r6(target.b[0] + disp[0]), r6(target.b[1] + disp[1])];
        let moved_target = DocTrack {
            a: na,
            b: nb,
            ..target.clone()
        };
        if !keeps_attachments(&moved_target, &target_att) {
            continue 'cand;
        }

        let mut local_ids = IdAlloc::from_doc(&state.working_doc);
        let mut breakouts = Vec::new();
        if pin_a && dist_pt(target.a, na) >= MIN_SEG_LEN {
            let poly = build_octilinear(target.a, na, 0);
            breakouts.extend(polyline_to_tracks(
                &poly,
                &target.net,
                &target.layer,
                target.width,
                RouteCornerMode::Miter45,
                &mut local_ids,
            ));
        }
        if pin_b && dist_pt(target.b, nb) >= MIN_SEG_LEN {
            let poly = build_octilinear(target.b, nb, 0);
            breakouts.extend(polyline_to_tracks(
                &poly,
                &target.net,
                &target.layer,
                target.width,
                RouteCornerMode::Miter45,
                &mut local_ids,
            ));
        }

        let mut moved_neighbors = Vec::new();
        for ((nb_trk, fa, fb), att) in neighbor_edits_base.iter().zip(&neighbor_att) {
            let mut m = nb_trk.clone();
            if *fa {
                m.a = [r6(m.a[0] + disp[0]), r6(m.a[1] + disp[1])];
            }
            if *fb {
                m.b = [r6(m.b[0] + disp[0]), r6(m.b[1] + disp[1])];
            }
            if dist_pt(m.a, m.b) < MIN_SEG_LEN || !keeps_attachments(&m, att) {
                continue 'cand;
            }
            moved_neighbors.push(m);
        }

        // Build candidate tracks belonging to this shove
        let mut candidate_group = vec![moved_target.clone()];
        candidate_group.extend(moved_neighbors.iter().cloned());
        candidate_group.extend(breakouts.iter().cloned());

        // Ensure moved tracks + breakouts clear all pusher_tracks
        let clears_pusher = candidate_group.iter().all(|ct| {
            let ct_pts = track_points(ct);
            pusher_tracks.iter().all(|pt| {
                if pt.layer != ct.layer
                    || (!pt.net.is_empty() && pt.net.eq_ignore_ascii_case(&ct.net))
                {
                    return true;
                }
                let p_pts = track_points(pt);
                let sep = 0.5 * ct.width + 0.5 * pt.width + req_clr;
                ct_pts.windows(2).all(|w1| {
                    p_pts
                        .windows(2)
                        .all(|w2| dist_seg_seg(w1[0], w1[1], w2[0], w2[1]).0 >= sep - CLR_EPS)
                })
            })
        });
        if !clears_pusher {
            continue 'cand;
        }

        // Check `candidate_group` against everything else in `working_doc`
        let mut exclude_ids = BTreeSet::new();
        exclude_ids.insert(target.id.clone());
        for m in &moved_neighbors {
            exclude_ids.insert(m.id.clone());
        }
        let obs = build_layer_obstacles(
            &state.working_doc,
            &target.net,
            &target.layer,
            &exclude_ids,
            pusher_tracks,
        );
        let hits = check_tracks_clearance(&candidate_group, &obs, false);

        // If any hit is non-movable (pad/via/edge/cutout/zone) or a locked track -> cannot use this candidate
        let mut cascade_ids: BTreeSet<String> = BTreeSet::new();
        for h in &hits {
            let Some(tid) = &h.blocking_track_id else {
                continue 'cand;
            };
            if locked_track_ids.contains(tid) {
                continue 'cand;
            }
            cascade_ids.insert(tid.clone());
        }

        // Apply this candidate into a cloned ShoveState
        let mut next_state = state.clone();
        // Replace target & neighbors in working_doc
        let mut rep_map: BTreeMap<String, DocTrack> = BTreeMap::new();
        rep_map.insert(moved_target.id.clone(), moved_target.clone());
        for m in &moved_neighbors {
            rep_map.insert(m.id.clone(), m.clone());
        }
        for tr in &mut next_state.working_doc.tracks {
            if let Some(updated) = rep_map.get(&tr.id) {
                *tr = updated.clone();
            }
        }
        // Re-allocate breakout IDs from master allocator so IDs stay globally unique
        let mut re_breakouts = Vec::with_capacity(breakouts.len());
        for mut b in breakouts {
            b.id = ids.next("trk");
            next_state.working_doc.tracks.push(b.clone());
            re_breakouts.push(b);
        }
        next_state
            .modified_by_id
            .insert(moved_target.id.clone(), moved_target);
        for m in moved_neighbors {
            next_state.modified_by_id.insert(m.id.clone(), m);
        }
        next_state.added_breakouts.extend(re_breakouts);
        next_state.shoved_ids.insert(target.id.clone());

        if cascade_ids.is_empty() {
            return Some(next_state);
        }

        // Cascade shove into secondary blocking tracks
        let mut next_locked = locked_track_ids.clone();
        next_locked.insert(target.id.clone());
        for (m, _, _) in &neighbor_edits_base {
            next_locked.insert(m.id.clone());
        }
        let mut cascaded = next_state;
        let mut cascade_ok = true;
        for cid in cascade_ids {
            if let Some(st) = try_shove_track_recursive(
                &cascaded,
                &cid,
                &candidate_group,
                &target.net,
                &next_locked,
                depth + 1,
                max_depth,
                ids,
            ) {
                cascaded = st;
            } else {
                cascade_ok = false;
                break;
            }
        }
        if cascade_ok {
            return Some(cascaded);
        }
    }

    None
}

/// Verifies that every track in `verify_tracks` has zero clearance/short violations in `doc`.
fn verify_all_tracks_clean(doc: &PcbDoc, verify_ids: &BTreeSet<String>) -> bool {
    let mut by_net_layer: BTreeMap<(String, String), Vec<DocTrack>> = BTreeMap::new();
    for tr in &doc.tracks {
        if verify_ids.contains(&tr.id) {
            by_net_layer
                .entry((tr.net.clone(), tr.layer.clone()))
                .or_default()
                .push(tr.clone());
        }
    }
    let empty_ex = BTreeSet::new();
    for ((net, layer), group) in by_net_layer {
        let obs = build_layer_obstacles(doc, &net, &layer, &empty_ex, &[]);
        if !check_tracks_clearance(&group, &obs, true).is_empty() {
            return false;
        }
    }
    doc.validate_issues().is_empty()
}

/// Attempts to route `direct_tracks` by shoving blocking foreign movable tracks out of the way.
fn attempt_push_and_shove_for_tracks(
    doc: &PcbDoc,
    direct_tracks: &[DocTrack],
    net: &str,
    layer: &str,
    max_cascade_depth: usize,
    ids: &mut IdAlloc,
) -> Option<ShoveState> {
    let empty_ex = BTreeSet::new();
    let obs = build_layer_obstacles(doc, net, layer, &empty_ex, &[]);
    let hits = check_tracks_clearance(direct_tracks, &obs, false);
    if hits.is_empty() {
        return None;
    }

    let mut blocking_ids = BTreeSet::new();
    for h in &hits {
        let tid = h.blocking_track_id.as_ref()?;
        blocking_ids.insert(tid.clone());
    }
    if blocking_ids.is_empty() {
        return None;
    }

    let pads = resolve_pads(doc);
    let mut blocking_list: Vec<String> = blocking_ids.into_iter().collect();
    blocking_list.sort_by(|a_id, b_id| {
        let score = |tid: &str| -> (u8, i64) {
            let Some(tr) = doc.tracks.iter().find(|t| t.id == tid) else {
                return (3, 0);
            };
            let mut ign = BTreeSet::new();
            ign.insert(tr.id.clone());
            let pins = u8::from(endpoint_is_pinned(doc, &pads, tr, tr.a, &ign))
                + u8::from(endpoint_is_pinned(doc, &pads, tr, tr.b, &ign));
            let neg_len = -(dist_pt(tr.a, tr.b) * 1000.0) as i64;
            (pins, neg_len)
        };
        score(a_id).cmp(&score(b_id)).then_with(|| a_id.cmp(b_id))
    });

    let mut state = ShoveState {
        working_doc: doc.clone(),
        modified_by_id: BTreeMap::new(),
        added_breakouts: Vec::new(),
        shoved_ids: BTreeSet::new(),
    };
    let locked_ids = BTreeSet::new();
    for tid in &blocking_list {
        // Re-check whether `tid` still collides with `direct_tracks` (it may already have been
        // pulled clear as a connected neighbor of a previously shoved track).
        let still_collides = state
            .working_doc
            .tracks
            .iter()
            .find(|t| t.id == *tid)
            .is_some_and(|tr| {
                let req = pair_clearance(&state.working_doc, net, &tr.net) + CLR_SAFETY_MM;
                let t_pts = track_points(tr);
                direct_tracks.iter().any(|dt| {
                    if dt.layer != tr.layer {
                        return false;
                    }
                    let d_pts = track_points(dt);
                    let sep = 0.5 * dt.width + 0.5 * tr.width + req;
                    d_pts.windows(2).any(|w1| {
                        t_pts
                            .windows(2)
                            .any(|w2| dist_seg_seg(w1[0], w1[1], w2[0], w2[1]).0 < sep - CLR_EPS)
                    })
                })
            });
        if !still_collides {
            continue;
        }
        state = try_shove_track_recursive(
            &state,
            tid,
            direct_tracks,
            net,
            &locked_ids,
            0,
            max_cascade_depth,
            ids,
        )?;
    }

    // Final atomic verification: add `direct_tracks` into `state.working_doc` and check EVERY
    // new, modified, and breakout track against the full updated board!
    let mut verify_doc = state.working_doc.clone();
    let mut verify_ids: BTreeSet<String> = BTreeSet::new();
    for tr in direct_tracks {
        verify_ids.insert(tr.id.clone());
        verify_doc.tracks.push(tr.clone());
    }
    for id in state.modified_by_id.keys() {
        verify_ids.insert(id.clone());
    }
    for b in &state.added_breakouts {
        verify_ids.insert(b.id.clone());
    }
    if !verify_all_tracks_clean(&verify_doc, &verify_ids) {
        return None;
    }

    Some(state)
}

/// Routes a single leg from `start` to `end` on `cfg.layer` using push-and-shove with
/// automatic fallback to walk-around when shoving is blocked or impossible.
pub fn route_leg_push_and_shove(
    doc: &PcbDoc,
    start: [f64; 2],
    end: [f64; 2],
    cfg: &PushShoveConfig,
) -> PushShoveResult {
    let rules = rules_for_net(doc, &cfg.net);
    let width = cfg
        .width_mm
        .unwrap_or(rules.trace_width_mm)
        .max(doc.rules.min_trace_width_mm);
    let empty_ex = BTreeSet::new();
    let obs = build_layer_obstacles(doc, &cfg.net, &cfg.layer, &empty_ex, &[]);
    let mut ids = IdAlloc::from_doc(doc);

    if dist_pt(start, end) < MIN_SEG_LEN {
        return PushShoveResult {
            resolution: RouteResolutionKind::Direct,
            new_tracks: Vec::new(),
            modified_tracks: Vec::new(),
            added_breakout_tracks: Vec::new(),
            removed_track_ids: Vec::new(),
            shoved_track_ids: Vec::new(),
            violations: Vec::new(),
        };
    }

    // Fast direct check on preferred posture
    let primary_poly = build_octilinear(start, end, cfg.posture);
    let primary = polyline_to_tracks(
        &primary_poly,
        &cfg.net,
        &cfg.layer,
        width,
        cfg.corner_mode,
        &mut ids,
    );
    let v_primary = check_tracks_clearance(&primary, &obs, false);
    if v_primary.is_empty() {
        return PushShoveResult {
            resolution: RouteResolutionKind::Direct,
            new_tracks: primary,
            modified_tracks: Vec::new(),
            added_breakout_tracks: Vec::new(),
            removed_track_ids: Vec::new(),
            shoved_track_ids: Vec::new(),
            violations: Vec::new(),
        };
    }

    // Attempt push-and-shove when enabled and all blockers on the direct leg are movable tracks
    if cfg.mode == ShoveMode::PushAndShove {
        let half_w = 0.5 * width;
        let ends_ok = check_segment_clearance(start, start, half_w, &obs, true).is_empty()
            && check_segment_clearance(end, end, half_w, &obs, true).is_empty();
        if ends_ok {
            if let Some(st) = attempt_push_and_shove_for_tracks(
                doc,
                &primary,
                &cfg.net,
                &cfg.layer,
                cfg.max_cascade_depth,
                &mut ids,
            ) {
                return PushShoveResult {
                    resolution: RouteResolutionKind::Shoved,
                    new_tracks: primary,
                    modified_tracks: st.modified_by_id.into_values().collect(),
                    added_breakout_tracks: st.added_breakouts,
                    removed_track_ids: Vec::new(),
                    shoved_track_ids: st.shoved_ids.into_iter().collect(),
                    violations: Vec::new(),
                };
            }
        }
    }

    // Fallback: walk-around (alternate posture -> single-obstacle detour -> bounded 45° A*)
    let (res_kind, tracks, hits) = solve_walk_around_only(
        start,
        end,
        width,
        cfg.posture,
        cfg.corner_mode,
        &obs,
        &mut ids,
    );
    PushShoveResult {
        resolution: res_kind,
        new_tracks: if res_kind == RouteResolutionKind::Blocked {
            Vec::new()
        } else {
            tracks
        },
        modified_tracks: Vec::new(),
        added_breakout_tracks: Vec::new(),
        removed_track_ids: Vec::new(),
        shoved_track_ids: Vec::new(),
        violations: hits.into_iter().map(|h| h.hit).collect(),
    }
}

/// Applies a push-and-shove (or walk-around fallback) leg to `doc`, returning a new validated
/// [`PcbDoc`] without mutating the original. If blocked, returns the original `doc` unchanged.
pub fn apply_push_and_shove(
    doc: &PcbDoc,
    start: [f64; 2],
    end: [f64; 2],
    cfg: &PushShoveConfig,
) -> Result<(PcbDoc, PushShoveResult), Vec<DfError>> {
    let res = route_leg_push_and_shove(doc, start, end, cfg);
    if res.resolution == RouteResolutionKind::Blocked {
        return Ok((doc.clone(), res));
    }
    let mut next = doc.clone();
    let mod_map: BTreeMap<&str, &DocTrack> = res
        .modified_tracks
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    for tr in &mut next.tracks {
        if let Some(updated) = mod_map.get(tr.id.as_str()) {
            *tr = (*updated).clone();
        }
    }
    let rm_set: BTreeSet<&str> = res.removed_track_ids.iter().map(String::as_str).collect();
    if !rm_set.is_empty() {
        next.tracks.retain(|t| !rm_set.contains(t.id.as_str()));
    }
    next.tracks
        .extend(res.added_breakout_tracks.iter().cloned());
    next.tracks.extend(res.new_tracks.iter().cloned());
    next.validate()?;
    Ok((next, res))
}

// ---------------------------------------------------------------------------
// 2. Differential Pair Recognition, Skew Analysis & Coupled Parallel Routing
// ---------------------------------------------------------------------------

fn parse_diff_suffix(net: &str) -> Option<(String, bool)> {
    let trimmed = net.trim();
    if trimmed.len() < 2 {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    const PAIRS: &[(&str, &str)] = &[("_POS", "_NEG"), ("_DP", "_DN"), ("_P", "_N"), ("+", "-")];
    for &(pos, neg) in PAIRS {
        if upper.ends_with(pos) && trimmed.len() > pos.len() {
            return Some((trimmed[..trimmed.len() - pos.len()].to_string(), true));
        }
        if upper.ends_with(neg) && trimmed.len() > neg.len() {
            return Some((trimmed[..trimmed.len() - neg.len()].to_string(), false));
        }
    }
    None
}

/// Detects the differential pair mate of `net_name` inside `doc.nets` (e.g. `CLK_P` ↔ `CLK_N`,
/// `IN+` ↔ `IN-`, `USB_DP` ↔ `USB_DN`, `SIG_POS` ↔ `SIG_NEG`).
pub fn detect_diff_pair_mate(doc: &PcbDoc, net_name: &str) -> Option<DiffPairInfo> {
    let (base, is_pos) = parse_diff_suffix(net_name)?;
    let canon_self = doc
        .nets
        .iter()
        .find(|n| n.name.eq_ignore_ascii_case(net_name.trim()))?
        .name
        .clone();

    let mate = doc.nets.iter().find(|n| {
        if n.name.eq_ignore_ascii_case(&canon_self) {
            return false;
        }
        parse_diff_suffix(&n.name)
            .is_some_and(|(b, pos)| b.eq_ignore_ascii_case(&base) && pos != is_pos)
    })?;

    let (net_p, net_n) = if is_pos {
        (canon_self, mate.name.clone())
    } else {
        (mate.name.clone(), canon_self)
    };
    let rp = rules_for_net(doc, &net_p);
    let rn = rules_for_net(doc, &net_n);
    let clearance_mm = rp.clearance_mm.max(rn.clearance_mm);
    let width_mm = rp.trace_width_mm.max(rn.trace_width_mm);
    let gap_mm = rp
        .diff_pair_gap_mm
        .or(rn.diff_pair_gap_mm)
        .unwrap_or_else(|| clearance_mm.max(0.20))
        .max(clearance_mm);

    Some(DiffPairInfo {
        net_p,
        net_n,
        base_name: base,
        class_name: rp.class_name,
        width_mm,
        gap_mm,
        clearance_mm,
    })
}

/// Lists all unique differential pairs declared in `doc.nets`.
pub fn list_diff_pairs(doc: &PcbDoc) -> Vec<DiffPairInfo> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for net in &doc.nets {
        if let Some(info) = detect_diff_pair_mate(doc, &net.name) {
            let key = format!(
                "{}|{}",
                info.net_p.to_ascii_lowercase(),
                info.net_n.to_ascii_lowercase()
            );
            if seen.insert(key) {
                out.push(info);
            }
        }
    }
    out
}

/// Computes total routed copper length of `net` across all layers in `doc`.
pub fn net_total_length_mm(doc: &PcbDoc, net: &str) -> f64 {
    doc.tracks
        .iter()
        .filter(|t| t.net.eq_ignore_ascii_case(net.trim()))
        .map(track_length)
        .sum()
}

/// Computes the differential pair length match / skew indicator for `(net_p, net_n)`.
pub fn diff_pair_skew(
    doc: &PcbDoc,
    net_p: &str,
    net_n: &str,
    tolerance_mm: f64,
) -> DiffPairSkewReport {
    let length_p_mm = net_total_length_mm(doc, net_p);
    let length_n_mm = net_total_length_mm(doc, net_n);
    let delta_mm = length_p_mm - length_n_mm;
    let abs_delta_mm = delta_mm.abs();
    let tol = tolerance_mm.max(0.0);
    let shorter_net = if abs_delta_mm <= 1e-6 {
        None
    } else if length_p_mm < length_n_mm {
        Some(net_p.to_string())
    } else {
        Some(net_n.to_string())
    };
    let rp = rules_for_net(doc, net_p);
    let rn = rules_for_net(doc, net_n);
    let gap_mm = rp
        .diff_pair_gap_mm
        .or(rn.diff_pair_gap_mm)
        .unwrap_or_else(|| rp.clearance_mm.max(rn.clearance_mm).max(0.20));

    DiffPairSkewReport {
        net_p: net_p.to_string(),
        net_n: net_n.to_string(),
        length_p_mm: r6(length_p_mm),
        length_n_mm: r6(length_n_mm),
        delta_mm: r6(delta_mm),
        abs_delta_mm: r6(abs_delta_mm),
        tolerance_mm: tol,
        within_tolerance: abs_delta_mm <= tol + 1e-9,
        shorter_net,
        gap_mm,
    }
}

type ParallelPolylines = (Vec<[f64; 2]>, Vec<[f64; 2]>);

/// Offsets a clean polyline symmetrically by `+offset` and `-offset` using exact miter joins.
fn build_parallel_polylines(centerline: &[[f64; 2]], half_pitch: f64) -> Option<ParallelPolylines> {
    let pts = clean_polyline(centerline);
    if pts.len() < 2 {
        return None;
    }

    let mut seg_normals = Vec::with_capacity(pts.len() - 1);
    for w in pts.windows(2) {
        let dx = w[1][0] - w[0][0];
        let dy = w[1][1] - w[0][1];
        let len = dx.hypot(dy);
        if len < MIN_SEG_LEN {
            return None;
        }
        seg_normals.push([-dy / len, dx / len]);
    }

    let mut plus = Vec::with_capacity(pts.len());
    let mut minus = Vec::with_capacity(pts.len());
    for (i, &p) in pts.iter().enumerate() {
        let (mx, my) = if i == 0 {
            (
                seg_normals[0][0] * half_pitch,
                seg_normals[0][1] * half_pitch,
            )
        } else if i == pts.len() - 1 {
            let n = seg_normals[seg_normals.len() - 1];
            (n[0] * half_pitch, n[1] * half_pitch)
        } else {
            let n0 = seg_normals[i - 1];
            let n1 = seg_normals[i];
            let denom = 1.0 + n0[0] * n1[0] + n0[1] * n1[1];
            if denom < 0.25 {
                // Sharp turn (> ~135°): use bisector clamped to 1.5x
                let bx = n0[0] + n1[0];
                let by = n0[1] + n1[1];
                let bl = bx.hypot(by).max(1e-6);
                (bx / bl * half_pitch * 1.4, by / bl * half_pitch * 1.4)
            } else {
                let scale = half_pitch / denom;
                ((n0[0] + n1[0]) * scale, (n0[1] + n1[1]) * scale)
            }
        };
        plus.push([r6(p[0] + mx), r6(p[1] + my)]);
        minus.push([r6(p[0] - mx), r6(p[1] - my)]);
    }

    Some((clean_polyline(&plus), clean_polyline(&minus)))
}

/// Measures minimum edge-to-edge gap between `tracks_p` and `tracks_n`.
fn measure_pair_min_gap(tracks_p: &[DocTrack], tracks_n: &[DocTrack]) -> f64 {
    let mut min_gap = f64::INFINITY;
    for tp in tracks_p {
        let pts_p = track_points(tp);
        for tn in tracks_n {
            if tp.layer != tn.layer {
                continue;
            }
            let pts_n = track_points(tn);
            for wp in pts_p.windows(2) {
                for wn in pts_n.windows(2) {
                    let d = dist_seg_seg(wp[0], wp[1], wn[0], wn[1]).0;
                    let edge_gap = d - 0.5 * tp.width - 0.5 * tn.width;
                    min_gap = min_gap.min(edge_gap);
                }
            }
        }
    }
    if min_gap.is_finite() {
        min_gap
    } else {
        0.0
    }
}

/// Builds coupled parallel P/N polylines from `(start_p, start_n)` to `(end_p, end_n)` along a
/// centerline path, choosing non-crossing polarity automatically.
#[allow(clippy::too_many_arguments)]
fn materialize_diff_pair_from_centerline(
    centerline: &[[f64; 2]],
    start_p: [f64; 2],
    start_n: [f64; 2],
    end_p: [f64; 2],
    end_n: [f64; 2],
    width: f64,
    gap: f64,
    cfg: &DiffPairRouteConfig,
    ids: &mut IdAlloc,
) -> Option<(Vec<DocTrack>, Vec<DocTrack>)> {
    let half_pitch = 0.5 * (width + gap);
    let (plus, minus) = build_parallel_polylines(centerline, half_pitch)?;
    if plus.is_empty() || minus.is_empty() {
        return None;
    }

    // Pick polarity assignment so fan-in / fan-out stubs never cross
    let cost_direct = dist_pt(start_p, plus[0])
        + dist_pt(start_n, minus[0])
        + dist_pt(end_p, *plus.last().unwrap())
        + dist_pt(end_n, *minus.last().unwrap());
    let cost_swapped = dist_pt(start_p, minus[0])
        + dist_pt(start_n, plus[0])
        + dist_pt(end_p, *minus.last().unwrap())
        + dist_pt(end_n, *plus.last().unwrap());

    let (trunk_p, trunk_n) = if cost_direct <= cost_swapped {
        (plus, minus)
    } else {
        (minus, plus)
    };

    let mut poly_p = Vec::with_capacity(trunk_p.len() + 2);
    if dist_pt(start_p, trunk_p[0]) >= MIN_SEG_LEN {
        poly_p.push(start_p);
    }
    poly_p.extend_from_slice(&trunk_p);
    if dist_pt(*trunk_p.last().unwrap(), end_p) >= MIN_SEG_LEN {
        poly_p.push(end_p);
    }

    let mut poly_n = Vec::with_capacity(trunk_n.len() + 2);
    if dist_pt(start_n, trunk_n[0]) >= MIN_SEG_LEN {
        poly_n.push(start_n);
    }
    poly_n.extend_from_slice(&trunk_n);
    if dist_pt(*trunk_n.last().unwrap(), end_n) >= MIN_SEG_LEN {
        poly_n.push(end_n);
    }

    let tracks_p = polyline_to_tracks(&poly_p, &cfg.net_p, &cfg.layer, width, cfg.corner_mode, ids);
    let tracks_n = polyline_to_tracks(&poly_n, &cfg.net_n, &cfg.layer, width, cfg.corner_mode, ids);
    if tracks_p.is_empty() || tracks_n.is_empty() {
        return None;
    }
    Some((tracks_p, tracks_n))
}

/// Checks both P and N track sets against all foreign obstacles AND against each other.
fn check_diff_pair_clean(
    doc: &PcbDoc,
    tracks_p: &[DocTrack],
    tracks_n: &[DocTrack],
    cfg: &DiffPairRouteConfig,
    min_pair_clr: f64,
) -> Vec<ObsHit> {
    let empty_ex = BTreeSet::new();
    let obs_p = build_layer_obstacles(doc, &cfg.net_p, &cfg.layer, &empty_ex, tracks_n);
    let mut hits = check_tracks_clearance(tracks_p, &obs_p, false);
    let obs_n = build_layer_obstacles(doc, &cfg.net_n, &cfg.layer, &empty_ex, tracks_p);
    hits.extend(check_tracks_clearance(tracks_n, &obs_n, false));

    // Also enforce intra-pair spacing >= min_pair_clr
    let gap = measure_pair_min_gap(tracks_p, tracks_n);
    if gap < min_pair_clr - CLR_EPS {
        let pos = tracks_p.first().map(|t| t.a).unwrap_or([0.0, 0.0]);
        hits.push(ObsHit {
            hit: RouteClearanceHit {
                kind: if gap <= 0.0 { "short" } else { "diff_pair_gap" }.to_string(),
                position_mm: pos,
                obstacle_mm: tracks_n.first().map(|t| t.a).unwrap_or(pos),
                measured_mm: gap.max(0.0),
                required_mm: min_pair_clr,
                other_net: cfg.net_n.clone(),
            },
            blocking_track_id: None,
            blocking_bbox: None,
            blocking_req_clr: min_pair_clr,
        });
    }
    hits
}

/// Routes a coupled differential pair from `(start_p, start_n)` to `(end_p, end_n)` on `cfg.layer`.
/// Uses push-and-shove when `cfg.mode == ShoveMode::PushAndShove`, falling back automatically
/// to coupled-corridor walk-around when fixed obstacles block shoving.
pub fn route_diff_pair(
    doc: &PcbDoc,
    start_p: [f64; 2],
    start_n: [f64; 2],
    end_p: [f64; 2],
    end_n: [f64; 2],
    cfg: &DiffPairRouteConfig,
) -> DiffPairRouteResult {
    let rp = rules_for_net(doc, &cfg.net_p);
    let rn = rules_for_net(doc, &cfg.net_n);
    let pair_clr = rp.clearance_mm.max(rn.clearance_mm);
    let width = cfg
        .width_mm
        .unwrap_or_else(|| rp.trace_width_mm.max(rn.trace_width_mm))
        .max(doc.rules.min_trace_width_mm);
    let target_gap = cfg
        .gap_mm
        .or(rp.diff_pair_gap_mm)
        .or(rn.diff_pair_gap_mm)
        .unwrap_or_else(|| pair_clr.max(0.20))
        .max(pair_clr);
    let min_pair_clr = pair_clr;

    let start_mid = [
        0.5 * (start_p[0] + start_n[0]),
        0.5 * (start_p[1] + start_n[1]),
    ];
    let end_mid = [0.5 * (end_p[0] + end_n[0]), 0.5 * (end_p[1] + end_n[1])];

    // Inset the coupled trunk slightly from start/end midpoints when pad spacing differs from coupled pitch
    let travel = [end_mid[0] - start_mid[0], end_mid[1] - start_mid[1]];
    let travel_len = travel[0].hypot(travel[1]);
    let pad_sep_start = dist_pt(start_p, start_n);
    let pad_sep_end = dist_pt(end_p, end_n);
    let coupled_pitch = width + target_gap;
    let lead_start = if travel_len > 2.0 {
        ((pad_sep_start - coupled_pitch).abs() * 0.6).clamp(0.0, (travel_len * 0.2).min(1.5))
    } else {
        0.0
    };
    let lead_end = if travel_len > 2.0 {
        ((pad_sep_end - coupled_pitch).abs() * 0.6).clamp(0.0, (travel_len * 0.2).min(1.5))
    } else {
        0.0
    };
    let (trunk_a, trunk_b) = if travel_len > MIN_SEG_LEN {
        let ux = travel[0] / travel_len;
        let uy = travel[1] / travel_len;
        (
            [
                r6(start_mid[0] + ux * lead_start),
                r6(start_mid[1] + uy * lead_start),
            ],
            [
                r6(end_mid[0] - ux * lead_end),
                r6(end_mid[1] - uy * lead_end),
            ],
        )
    } else {
        (start_mid, end_mid)
    };

    let build_skew = |tp: &[DocTrack], tn: &[DocTrack]| {
        let base_p = net_total_length_mm(doc, &cfg.net_p);
        let base_n = net_total_length_mm(doc, &cfg.net_n);
        let lp = base_p + tp.iter().map(track_length).sum::<f64>();
        let ln = base_n + tn.iter().map(track_length).sum::<f64>();
        let delta = lp - ln;
        let abs_d = delta.abs();
        DiffPairSkewReport {
            net_p: cfg.net_p.clone(),
            net_n: cfg.net_n.clone(),
            length_p_mm: r6(lp),
            length_n_mm: r6(ln),
            delta_mm: r6(delta),
            abs_delta_mm: r6(abs_d),
            tolerance_mm: cfg.skew_tolerance_mm.max(0.0),
            within_tolerance: abs_d <= cfg.skew_tolerance_mm.max(0.0) + 1e-9,
            shorter_net: if abs_d <= 1e-6 {
                None
            } else if lp < ln {
                Some(cfg.net_p.clone())
            } else {
                Some(cfg.net_n.clone())
            },
            gap_mm: target_gap,
        }
    };

    let mut ids = IdAlloc::from_doc(doc);

    // Try direct primary & alternate postures first
    let mut primary_hits: Vec<ObsHit> = Vec::new();
    let mut primary_pair: Option<(Vec<DocTrack>, Vec<DocTrack>)> = None;

    for (idx, p) in [cfg.posture, 1 - cfg.posture].iter().enumerate() {
        let cl = build_octilinear(trunk_a, trunk_b, *p);
        if let Some((tp, tn)) = materialize_diff_pair_from_centerline(
            &cl, start_p, start_n, end_p, end_n, width, target_gap, cfg, &mut ids,
        ) {
            let hits = check_diff_pair_clean(doc, &tp, &tn, cfg, min_pair_clr);
            if hits.is_empty() {
                let min_gap = measure_pair_min_gap(&tp, &tn);
                let skew = build_skew(&tp, &tn);
                return DiffPairRouteResult {
                    resolution: if idx == 0 {
                        RouteResolutionKind::Direct
                    } else {
                        RouteResolutionKind::WalkAround
                    },
                    tracks_p: tp,
                    tracks_n: tn,
                    modified_tracks: Vec::new(),
                    added_breakout_tracks: Vec::new(),
                    shoved_track_ids: Vec::new(),
                    achieved_min_gap_mm: r6(min_gap),
                    target_gap_mm: target_gap,
                    skew,
                    violations: Vec::new(),
                };
            }
            if idx == 0 {
                primary_hits = hits;
                primary_pair = Some((tp, tn));
            }
        }
    }

    // Stage 2: Attempt push-and-shove for the coupled pair if blockers are movable foreign tracks
    if cfg.mode == ShoveMode::PushAndShove {
        if let Some((tp, tn)) = &primary_pair {
            let all_movable = !primary_hits.is_empty()
                && primary_hits.iter().all(|h| h.blocking_track_id.is_some());
            if all_movable {
                let blocking_ids: BTreeSet<String> = primary_hits
                    .iter()
                    .filter_map(|h| h.blocking_track_id.clone())
                    .collect();
                let mut combined_pusher = Vec::with_capacity(tp.len() + tn.len());
                combined_pusher.extend(tp.iter().cloned());
                combined_pusher.extend(tn.iter().cloned());

                let pads = resolve_pads(doc);
                let mut blocking_list: Vec<String> = blocking_ids.into_iter().collect();
                blocking_list.sort_by(|a_id, b_id| {
                    let score = |tid: &str| -> (u8, i64) {
                        let Some(tr) = doc.tracks.iter().find(|t| t.id == tid) else {
                            return (3, 0);
                        };
                        let mut ign = BTreeSet::new();
                        ign.insert(tr.id.clone());
                        let pins = u8::from(endpoint_is_pinned(doc, &pads, tr, tr.a, &ign))
                            + u8::from(endpoint_is_pinned(doc, &pads, tr, tr.b, &ign));
                        let neg_len = -(dist_pt(tr.a, tr.b) * 1000.0) as i64;
                        (pins, neg_len)
                    };
                    score(a_id).cmp(&score(b_id)).then_with(|| a_id.cmp(b_id))
                });

                let mut state = ShoveState {
                    working_doc: doc.clone(),
                    modified_by_id: BTreeMap::new(),
                    added_breakouts: Vec::new(),
                    shoved_ids: BTreeSet::new(),
                };
                let locked = BTreeSet::new();
                let mut shove_ok = true;
                for tid in &blocking_list {
                    let still_collides = state
                        .working_doc
                        .tracks
                        .iter()
                        .find(|t| t.id == *tid)
                        .is_some_and(|tr| {
                            let req = pair_clearance(&state.working_doc, &cfg.net_p, &tr.net)
                                .max(pair_clearance(&state.working_doc, &cfg.net_n, &tr.net))
                                + CLR_SAFETY_MM;
                            let t_pts = track_points(tr);
                            combined_pusher.iter().any(|dt| {
                                if dt.layer != tr.layer {
                                    return false;
                                }
                                let d_pts = track_points(dt);
                                let sep = 0.5 * dt.width + 0.5 * tr.width + req;
                                d_pts.windows(2).any(|w1| {
                                    t_pts.windows(2).any(|w2| {
                                        dist_seg_seg(w1[0], w1[1], w2[0], w2[1]).0 < sep - CLR_EPS
                                    })
                                })
                            })
                        });
                    if !still_collides {
                        continue;
                    }
                    if let Some(st) = try_shove_track_recursive(
                        &state,
                        tid,
                        &combined_pusher,
                        &cfg.net_p,
                        &locked,
                        0,
                        DEFAULT_MAX_CASCADE_DEPTH,
                        &mut ids,
                    ) {
                        state = st;
                    } else {
                        shove_ok = false;
                        break;
                    }
                }
                if shove_ok {
                    let mut verify_doc = state.working_doc.clone();
                    let mut verify_ids = BTreeSet::new();
                    for t in tp.iter().chain(tn.iter()) {
                        verify_ids.insert(t.id.clone());
                        verify_doc.tracks.push(t.clone());
                    }
                    for id in state.modified_by_id.keys() {
                        verify_ids.insert(id.clone());
                    }
                    for b in &state.added_breakouts {
                        verify_ids.insert(b.id.clone());
                    }
                    if check_diff_pair_clean(&state.working_doc, tp, tn, cfg, min_pair_clr)
                        .is_empty()
                        && verify_all_tracks_clean(&verify_doc, &verify_ids)
                    {
                        let min_gap = measure_pair_min_gap(tp, tn);
                        let skew = build_skew(tp, tn);
                        return DiffPairRouteResult {
                            resolution: RouteResolutionKind::Shoved,
                            tracks_p: tp.clone(),
                            tracks_n: tn.clone(),
                            modified_tracks: state.modified_by_id.into_values().collect(),
                            added_breakout_tracks: state.added_breakouts,
                            shoved_track_ids: state.shoved_ids.into_iter().collect(),
                            achieved_min_gap_mm: r6(min_gap),
                            target_gap_mm: target_gap,
                            skew,
                            violations: Vec::new(),
                        };
                    }
                }
            }
        }
    }

    // Stage 3: Fallback to coupled-corridor walk-around (corridor half-width = width + gap/2)
    let corridor_half_w = width + 0.5 * target_gap;
    let empty_ex = BTreeSet::new();
    let mut corridor_obs = build_layer_obstacles(doc, &cfg.net_p, &cfg.layer, &empty_ex, &[]);
    // Exclude mate net's pads/tracks from corridor obstacle set so the pair doesn't dodge itself
    corridor_obs
        .pads
        .retain(|p| !p.pad.net.eq_ignore_ascii_case(&cfg.net_n));
    corridor_obs
        .tracks
        .retain(|t| !t.net.eq_ignore_ascii_case(&cfg.net_n));
    corridor_obs
        .vias
        .retain(|v| !v.other_net.eq_ignore_ascii_case(&cfg.net_n));

    if let Some(cl_poly) =
        astar_walk_around_polyline(trunk_a, trunk_b, corridor_half_w, &corridor_obs)
    {
        if let Some((tp, tn)) = materialize_diff_pair_from_centerline(
            &cl_poly, start_p, start_n, end_p, end_n, width, target_gap, cfg, &mut ids,
        ) {
            if check_diff_pair_clean(doc, &tp, &tn, cfg, min_pair_clr).is_empty() {
                let min_gap = measure_pair_min_gap(&tp, &tn);
                let skew = build_skew(&tp, &tn);
                return DiffPairRouteResult {
                    resolution: RouteResolutionKind::WalkAround,
                    tracks_p: tp,
                    tracks_n: tn,
                    modified_tracks: Vec::new(),
                    added_breakout_tracks: Vec::new(),
                    shoved_track_ids: Vec::new(),
                    achieved_min_gap_mm: r6(min_gap),
                    target_gap_mm: target_gap,
                    skew,
                    violations: Vec::new(),
                };
            }
        }
    }

    // Blocked: return zero added tracks so document remains 100% DRC-clean
    DiffPairRouteResult {
        resolution: RouteResolutionKind::Blocked,
        tracks_p: Vec::new(),
        tracks_n: Vec::new(),
        modified_tracks: Vec::new(),
        added_breakout_tracks: Vec::new(),
        shoved_track_ids: Vec::new(),
        achieved_min_gap_mm: 0.0,
        target_gap_mm: target_gap,
        skew: build_skew(&[], &[]),
        violations: primary_hits.into_iter().map(|h| h.hit).collect(),
    }
}

/// Applies a differential pair route atomically to `doc`, validating the resulting document.
pub fn apply_diff_pair_route(
    doc: &PcbDoc,
    start_p: [f64; 2],
    start_n: [f64; 2],
    end_p: [f64; 2],
    end_n: [f64; 2],
    cfg: &DiffPairRouteConfig,
) -> Result<(PcbDoc, DiffPairRouteResult), Vec<DfError>> {
    let res = route_diff_pair(doc, start_p, start_n, end_p, end_n, cfg);
    if res.resolution == RouteResolutionKind::Blocked {
        return Ok((doc.clone(), res));
    }
    let mut next = doc.clone();
    let mod_map: BTreeMap<&str, &DocTrack> = res
        .modified_tracks
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    for tr in &mut next.tracks {
        if let Some(updated) = mod_map.get(tr.id.as_str()) {
            *tr = (*updated).clone();
        }
    }
    next.tracks
        .extend(res.added_breakout_tracks.iter().cloned());
    next.tracks.extend(res.tracks_p.iter().cloned());
    next.tracks.extend(res.tracks_n.iter().cloned());
    next.validate()?;
    Ok((next, res))
}

/// Plans a symmetric, clearance-safe via pair for transitioning a differential pair between layers.
#[allow(clippy::too_many_arguments)]
pub fn plan_diff_pair_vias(
    doc: &PcbDoc,
    head_p: [f64; 2],
    head_n: [f64; 2],
    travel_dir: [f64; 2],
    net_p: &str,
    net_n: &str,
    from_layer: &str,
    to_layer: &str,
) -> Result<DiffPairViaPlan, DfError> {
    let rp = rules_for_net(doc, net_p);
    let rn = rules_for_net(doc, net_n);
    let via_dia = rp.via_dia_mm.max(rn.via_dia_mm);
    let via_drill = rp.via_drill_mm.max(rn.via_drill_mm);
    let clr = rp.clearance_mm.max(rn.clearance_mm);
    let width = rp.trace_width_mm.max(rn.trace_width_mm);

    let cu = doc.board.stackup.copper_layer_names();
    if cu.len() < 2 {
        return Err(DfError::invalid(
            "board.stackup",
            "at least 2 copper layers required for vias",
        ));
    }
    let (v_from, v_to) = if rp.allow_blind_buried && rn.allow_blind_buried {
        (from_layer.to_string(), to_layer.to_string())
    } else {
        (cu[0].clone(), cu[cu.len() - 1].clone())
    };

    let t_len = travel_dir[0].hypot(travel_dir[1]);
    let (ux, uy) = if t_len > MIN_SEG_LEN {
        (travel_dir[0] / t_len, travel_dir[1] / t_len)
    } else {
        (1.0, 0.0)
    };
    let (nx, ny) = (-uy, ux);

    let mid = [0.5 * (head_p[0] + head_n[0]), 0.5 * (head_p[1] + head_n[1])];
    let min_center_sep = via_dia + clr + 0.06;
    let cur_sep = dist_pt(head_p, head_n);
    let sep = cur_sep.max(min_center_sep);
    let half_sep = 0.5 * sep;
    let advance = ((sep - cur_sep).max(0.0) * 0.5).max(0.0);

    // Match side of P relative to normal so P and N never cross
    let sign_p = if (head_p[0] - mid[0]) * nx + (head_p[1] - mid[1]) * ny >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let vp_pos = [
        r6(mid[0] + ux * advance + nx * sign_p * half_sep),
        r6(mid[1] + uy * advance + ny * sign_p * half_sep),
    ];
    let vn_pos = [
        r6(mid[0] + ux * advance - nx * sign_p * half_sep),
        r6(mid[1] + uy * advance - ny * sign_p * half_sep),
    ];

    let mut ids = IdAlloc::from_doc(doc);
    let via_p = DocVia {
        id: ids.next("via"),
        net: net_p.to_string(),
        x: vp_pos[0],
        y: vp_pos[1],
        drill: r6(via_drill),
        dia: r6(via_dia),
        from: v_from.clone(),
        to: v_to.clone(),
        extra: BTreeMap::new(),
    };
    let via_n = DocVia {
        id: ids.next("via"),
        net: net_n.to_string(),
        x: vn_pos[0],
        y: vn_pos[1],
        drill: r6(via_drill),
        dia: r6(via_dia),
        from: v_from,
        to: v_to,
        extra: BTreeMap::new(),
    };

    // Check both vias across all spanned copper layers
    let empty_ex = BTreeSet::new();
    for layer in &cu {
        if !via_spans_layer(doc, &via_p, layer) {
            continue;
        }
        let obs_p = build_layer_obstacles(doc, net_p, layer, &empty_ex, &[]);
        if !check_segment_clearance(vp_pos, vp_pos, 0.5 * via_dia, &obs_p, true).is_empty() {
            return Err(DfError::invalid(
                "via_p",
                "via_p violates clearance on spanned layer",
            ));
        }
        if !rp.allow_via_in_pad
            && obs_p
                .same_net_pads
                .iter()
                .any(|p| dist_pt_pad(vp_pos, p) < 0.5 * via_drill - CLR_EPS)
        {
            return Err(DfError::invalid("via_p", "via_p violates via-in-pad rule"));
        }
        let obs_n = build_layer_obstacles(doc, net_n, layer, &empty_ex, &[]);
        if !check_segment_clearance(vn_pos, vn_pos, 0.5 * via_dia, &obs_n, true).is_empty() {
            return Err(DfError::invalid(
                "via_n",
                "via_n violates clearance on spanned layer",
            ));
        }
        if !rn.allow_via_in_pad
            && obs_n
                .same_net_pads
                .iter()
                .any(|p| dist_pt_pad(vn_pos, p) < 0.5 * via_drill - CLR_EPS)
        {
            return Err(DfError::invalid("via_n", "via_n violates via-in-pad rule"));
        }
    }

    let fanin_p = if dist_pt(head_p, vp_pos) >= MIN_SEG_LEN {
        vec![make_doc_track(
            &mut ids, net_p, from_layer, width, head_p, vp_pos, None,
        )]
    } else {
        Vec::new()
    };
    let fanin_n = if dist_pt(head_n, vn_pos) >= MIN_SEG_LEN {
        vec![make_doc_track(
            &mut ids, net_n, from_layer, width, head_n, vn_pos, None,
        )]
    } else {
        Vec::new()
    };

    for (net, fanin) in [(net_p, &fanin_p), (net_n, &fanin_n)] {
        let obs = build_layer_obstacles(doc, net, from_layer, &empty_ex, &[]);
        if !check_tracks_clearance(fanin, &obs, true).is_empty() {
            return Err(DfError::invalid(
                "fanin",
                "via fan-in track violates clearance",
            ));
        }
    }

    Ok(DiffPairViaPlan {
        via_p,
        via_n,
        fanin_p,
        fanin_n,
        center_spacing_mm: r6(dist_pt(vp_pos, vn_pos)),
    })
}

// ---------------------------------------------------------------------------
// 3. Clearance-Aware Serpentine / Trombone Length Tuning
// ---------------------------------------------------------------------------

/// Constructs the polyline points for a single 45-degree chamfered meander bump starting at
/// distance `s0` along unit axis `u` with normal `n`, height `h` (`>= 2 * chamfer`), chamfer `c`,
/// and flat top length `w_top`.
#[allow(clippy::too_many_arguments)]
fn meander_bump_points(
    origin: [f64; 2],
    u: [f64; 2],
    n: [f64; 2],
    s0: f64,
    h: f64,
    c: f64,
    w_top: f64,
    side: f64,
) -> Vec<[f64; 2]> {
    let pt = |s: f64, t: f64| -> [f64; 2] {
        [
            r6(origin[0] + u[0] * s + n[0] * t * side),
            r6(origin[1] + u[1] * s + n[1] * t * side),
        ]
    };
    let riser = (h - 2.0 * c).max(0.0);
    let mut pts = Vec::with_capacity(8);
    pts.push(pt(s0, 0.0));
    pts.push(pt(s0 + c, c));
    if riser > MIN_SEG_LEN {
        pts.push(pt(s0 + c, h - c));
    }
    pts.push(pt(s0 + 2.0 * c, h));
    pts.push(pt(s0 + 2.0 * c + w_top, h));
    if riser > MIN_SEG_LEN {
        pts.push(pt(s0 + 3.0 * c + w_top, h - c));
    }
    pts.push(pt(s0 + 3.0 * c + w_top, c));
    pts.push(pt(s0 + 4.0 * c + w_top, 0.0));
    clean_polyline(&pts)
}

fn bump_added_length(h: f64, c: f64) -> f64 {
    // Exact: 4*c*sqrt(2) + 2*(h - 2*c) - 4*c = 2*h - (8 - 4*sqrt(2))*c
    (2.0 * h - (8.0 - 4.0 * SQRT_2) * c).max(0.0)
}

/// Checks a candidate meander bump against all foreign obstacles AND against existing same-net
/// tracks (excluding the segment being tuned) so the meander never creates self-overlap or DRC faults.
fn bump_is_clear(
    bump_pts: &[[f64; 2]],
    half_w: f64,
    obs: &LayerObstacles,
    same_net_other_tracks: &[DocTrack],
    self_clr: f64,
) -> bool {
    for w in bump_pts.windows(2) {
        if !check_segment_clearance(w[0], w[1], half_w, obs, true).is_empty() {
            return false;
        }
        // Keep clear of non-adjacent same-net tracks on the same layer
        for other in same_net_other_tracks {
            let opts = track_points(other);
            let sep = half_w + 0.5 * other.width + self_clr;
            for ow in opts.windows(2) {
                if dist_seg_seg(w[0], w[1], ow[0], ow[1]).0 < sep - CLR_EPS {
                    return false;
                }
            }
        }
    }
    true
}

/// Generates a clearance-aware 45-degree meander replacing straight track `track_id` to bring
/// its net's total length toward `cfg.target_length_mm` with zero new clearance violations.
pub fn tune_track_length(doc: &PcbDoc, track_id: &str, cfg: &LengthTuneConfig) -> LengthTuneResult {
    let Some(tr) = doc.tracks.iter().find(|t| t.id == track_id) else {
        return LengthTuneResult {
            applied: false,
            track_id: track_id.to_string(),
            net: String::new(),
            original_net_length_mm: 0.0,
            target_length_mm: cfg.target_length_mm,
            achieved_net_length_mm: 0.0,
            added_length_mm: 0.0,
            bump_count: 0,
            replacement_tracks: Vec::new(),
        };
    };

    let orig_net_len = if tr.net.is_empty() {
        track_length(tr)
    } else {
        net_total_length_mm(doc, &tr.net)
    };
    let needed = cfg.target_length_mm - orig_net_len;
    if !needed.is_finite() || needed <= 0.01 || tr.arc_mid.is_some() {
        return LengthTuneResult {
            applied: false,
            track_id: tr.id.clone(),
            net: tr.net.clone(),
            original_net_length_mm: r6(orig_net_len),
            target_length_mm: r6(cfg.target_length_mm),
            achieved_net_length_mm: r6(orig_net_len),
            added_length_mm: 0.0,
            bump_count: 0,
            replacement_tracks: Vec::new(),
        };
    }

    let dx = tr.b[0] - tr.a[0];
    let dy = tr.b[1] - tr.a[1];
    let seg_len = dx.hypot(dy);
    if seg_len < 0.8 {
        return LengthTuneResult {
            applied: false,
            track_id: tr.id.clone(),
            net: tr.net.clone(),
            original_net_length_mm: r6(orig_net_len),
            target_length_mm: r6(cfg.target_length_mm),
            achieved_net_length_mm: r6(orig_net_len),
            added_length_mm: 0.0,
            bump_count: 0,
            replacement_tracks: Vec::new(),
        };
    }

    let u = [dx / seg_len, dy / seg_len];
    let n = [-u[1], u[0]];
    let rules = rules_for_net(doc, &tr.net);
    let half_w = 0.5 * tr.width;
    let self_clr = rules.clearance_mm.max(tr.width) + 0.04;

    // Safe meander dimensions: riser-to-faller gap >= width + self_clr
    let base_c = (tr.width * 1.1).clamp(0.15, 0.40);
    let min_top = (tr.width + self_clr).max(cfg.pitch_mm * 0.5);
    let w_top = min_top.max(0.25);
    let gap_between = (tr.width + self_clr - 2.0 * base_c).max(0.15);
    let slot_span = 4.0 * base_c + w_top;
    let lead_margin = (tr.width + rules.clearance_mm + 0.25).min(seg_len * 0.2);

    let mut ex = BTreeSet::new();
    ex.insert(tr.id.clone());
    let obs = build_layer_obstacles(doc, &tr.net, &tr.layer, &ex, &[]);
    let same_net_others: Vec<DocTrack> = doc
        .tracks
        .iter()
        .filter(|o| {
            o.id != tr.id
                && o.layer == tr.layer
                && !tr.net.is_empty()
                && o.net.eq_ignore_ascii_case(&tr.net)
                // Don't treat tracks directly connected at tr.a or tr.b as blocking the middle
                && dist_pt(o.a, tr.a) > TOUCH_TOL
                && dist_pt(o.b, tr.a) > TOUCH_TOL
                && dist_pt(o.a, tr.b) > TOUCH_TOL
                && dist_pt(o.b, tr.b) > TOUCH_TOL
        })
        .cloned()
        .collect();

    // Bumps replace straight copper, so keep them (plus corner-fillet trim) off every spot where a
    // branch, pad, via or fill of the same net joins the segment.
    let keep_out = (0.42 * (tr.width * 2.2).max(0.65)).max(tr.width);
    let contacts: Vec<f64> = interior_attachments(doc, &resolve_pads(doc), tr)
        .iter()
        .map(|c| c.at)
        .collect();

    let max_amp = cfg.max_amplitude_mm.clamp(2.0 * base_c + 0.05, 12.0);
    let min_full_bump_dl = bump_added_length(2.0 * base_c, base_c);

    let mut poly = vec![tr.a];
    let mut s = lead_margin;
    let s_limit = seg_len - lead_margin;
    let mut remaining = needed;
    let mut bump_count = 0usize;
    let mut alt_sign = if cfg.preferred_side < 0 { -1.0 } else { 1.0 };

    while remaining > 0.008 && s + slot_span <= s_limit + 1e-6 {
        let blocking_contact = contacts
            .iter()
            .copied()
            .filter(|&c| c > s - keep_out && c < s + slot_span + keep_out)
            .reduce(f64::max);
        if let Some(c) = blocking_contact {
            s = c + keep_out + 1e-6;
            continue;
        }
        let sides = if cfg.preferred_side == 0 {
            [alt_sign, -alt_sign]
        } else {
            let p = if cfg.preferred_side > 0 { 1.0 } else { -1.0 };
            [p, -p]
        };

        let mut placed = false;
        for side in sides {
            if remaining < min_full_bump_dl {
                // Fine-tuning small 45° jog to hit target length cleanly
                let c_small = (remaining / (4.0 * (SQRT_2 - 1.0))).clamp(0.03, base_c);
                let h_small = 2.0 * c_small;
                let pts = meander_bump_points(tr.a, u, n, s, h_small, c_small, w_top, side);
                if bump_is_clear(&pts, half_w, &obs, &same_net_others, self_clr) {
                    let dl = bump_added_length(h_small, c_small);
                    poly.extend_from_slice(&pts);
                    remaining = (remaining - dl).max(0.0);
                    bump_count += 1;
                    s += 4.0 * c_small + w_top + gap_between;
                    alt_sign = -side;
                    placed = true;
                    break;
                }
            } else {
                let h_needed = (remaining + (8.0 - 4.0 * SQRT_2) * base_c) * 0.5;
                let h_cap = h_needed.min(max_amp);
                // Binary search largest clean amplitude in [2*base_c, h_cap]
                let min_h = 2.0 * base_c;
                let test_min = meander_bump_points(tr.a, u, n, s, min_h, base_c, w_top, side);
                if !bump_is_clear(&test_min, half_w, &obs, &same_net_others, self_clr) {
                    continue;
                }
                let mut best_h = min_h;
                let mut best_pts = test_min;
                let test_cap = meander_bump_points(tr.a, u, n, s, h_cap, base_c, w_top, side);
                if bump_is_clear(&test_cap, half_w, &obs, &same_net_others, self_clr) {
                    best_h = h_cap;
                    best_pts = test_cap;
                } else {
                    let mut lo = min_h;
                    let mut hi = h_cap;
                    for _ in 0..10 {
                        let mid = 0.5 * (lo + hi);
                        let cand = meander_bump_points(tr.a, u, n, s, mid, base_c, w_top, side);
                        if bump_is_clear(&cand, half_w, &obs, &same_net_others, self_clr) {
                            lo = mid;
                            best_h = mid;
                            best_pts = cand;
                        } else {
                            hi = mid;
                        }
                    }
                }
                let dl = bump_added_length(best_h, base_c);
                poly.extend_from_slice(&best_pts);
                remaining = (remaining - dl).max(0.0);
                bump_count += 1;
                s += slot_span + gap_between;
                alt_sign = -side;
                placed = true;
                break;
            }
        }

        if !placed {
            // Advance past local obstacle and retry further down the segment
            s += (w_top * 0.5).max(0.35);
        }
    }

    if bump_count == 0 {
        return LengthTuneResult {
            applied: false,
            track_id: tr.id.clone(),
            net: tr.net.clone(),
            original_net_length_mm: r6(orig_net_len),
            target_length_mm: r6(cfg.target_length_mm),
            achieved_net_length_mm: r6(orig_net_len),
            added_length_mm: 0.0,
            bump_count: 0,
            replacement_tracks: Vec::new(),
        };
    }

    poly.push(tr.b);
    let mut ids = IdAlloc::from_doc(doc);
    let mut replacement = polyline_to_tracks(
        &poly,
        &tr.net,
        &tr.layer,
        tr.width,
        cfg.corner_mode,
        &mut ids,
    );
    if replacement.is_empty() || !check_tracks_clearance(&replacement, &obs, true).is_empty() {
        replacement = polyline_to_tracks(
            &poly,
            &tr.net,
            &tr.layer,
            tr.width,
            RouteCornerMode::Miter45,
            &mut ids,
        );
    }
    if replacement.is_empty() || !check_tracks_clearance(&replacement, &obs, true).is_empty() {
        return LengthTuneResult {
            applied: false,
            track_id: tr.id.clone(),
            net: tr.net.clone(),
            original_net_length_mm: r6(orig_net_len),
            target_length_mm: r6(cfg.target_length_mm),
            achieved_net_length_mm: r6(orig_net_len),
            added_length_mm: 0.0,
            bump_count: 0,
            replacement_tracks: Vec::new(),
        };
    }

    let new_seg_len: f64 = replacement.iter().map(track_length).sum();
    let added = (new_seg_len - seg_len).max(0.0);
    LengthTuneResult {
        applied: true,
        track_id: tr.id.clone(),
        net: tr.net.clone(),
        original_net_length_mm: r6(orig_net_len),
        target_length_mm: r6(cfg.target_length_mm),
        achieved_net_length_mm: r6(orig_net_len + added),
        added_length_mm: r6(added),
        bump_count,
        replacement_tracks: replacement,
    }
}

/// Applies length tuning to `track_id` atomically, returning a new validated [`PcbDoc`].
pub fn apply_length_tuning(
    doc: &PcbDoc,
    track_id: &str,
    cfg: &LengthTuneConfig,
) -> Result<(PcbDoc, LengthTuneResult), Vec<DfError>> {
    let res = tune_track_length(doc, track_id, cfg);
    if !res.applied {
        return Ok((doc.clone(), res));
    }
    let mut next = doc.clone();
    next.tracks.retain(|t| t.id != track_id);
    next.tracks.extend(res.replacement_tracks.iter().cloned());
    next.validate()?;
    Ok((next, res))
}
