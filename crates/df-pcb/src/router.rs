//! Grid-based PCB routing engine: Lee (wavefront) and A* (admissible heuristic)
//! routers supporting 2-layer (and multi-layer) copper stacks, layer-transition vias,
//! per-net-class trace widths and clearances, off-grid pin fanout stubs, preferred H/V
//! layer directions, optional 45-degree octilinear routing, deterministic rip-up-and-reroute
//! with congestion history, and independent geometric + electrical post-route verification.
//!
//! All coordinates, widths, clearances, and lengths are in millimetres (`mm`).
//! No public function panics on malformed, non-finite, or degenerate input.

use crate::board::{
    standard_2layer_fr4_stackup, standard_design_rules, Board, BoardCutout, BoardOutline,
    EffectiveNetRules, PcbBoardConfig, RuleKind,
};
use crate::placement::{
    footprint_smd_0603, footprint_soic8, BoardSide, ComponentFootprint, PinOffset, PlacedComponent,
    Placement, PlacementNet,
};
use df_core::DfError;
use df_schema::pcb::{point_in_polygon, point_to_segment_dist};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

/// Schema version tag for standalone `.dfroute.json` routing files.
pub const PCB_ROUTING_SCHEMA_VERSION: &str = "detforge.studio.pcb-routing/v1";

/// Default upper limit on total routing grid cells (`nx * ny * layers`) to prevent OOM.
pub const MAX_GRID_CELLS: usize = 2_000_000;

/// Maximum rip-up-and-reroute passes accepted by [`RouterConfig`].
pub const MAX_RIPUP_PASSES: usize = 100;

/// Fixed-point cost scale (`10_000` units = `1.0 mm`, i.e., `0.1 um` resolution).
const COST_SCALE: f64 = 10_000.0;

/// Sentinel state index denoting the virtual goal node in the A*/Lee priority queue.
const GOAL_STATE: u32 = u32::MAX;

/// Soft obstacle surcharge `[mm]` used only during relaxed blocker-identification search.
const RIPUP_OBSTACLE_PENALTY_MM: f64 = 50.0;

/// Incremental congestion history penalty `[mm]` added along conflicted cells between passes.
const HISTORY_BUMP_MM: f64 = 0.75;

fn default_true() -> bool {
    true
}

fn default_grid_pitch_mm() -> f64 {
    0.25
}

fn default_via_cost_mm() -> f64 {
    2.5
}

fn default_bend_cost_mm() -> f64 {
    0.15
}

fn default_wrong_way_multiplier() -> f64 {
    1.25
}

fn default_heuristic_weight() -> f64 {
    1.0
}

fn default_pad_radius_mm() -> f64 {
    0.25
}

fn default_max_ripup_passes() -> usize {
    12
}

fn default_pin_keepout_penalty_mm() -> f64 {
    0.30
}

fn default_max_grid_cells() -> usize {
    MAX_GRID_CELLS
}

/// Grid pathfinding algorithm used by [`route_board`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoutingAlgorithm {
    /// Uniform/weighted wavefront expansion (Lee's algorithm, zero heuristic `h = 0`).
    Lee,
    /// Admissible heuristic-guided search (A*, default).
    #[default]
    AStar,
}

/// Preferred trace routing direction for one copper layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayerDirection {
    /// No directional preference.
    #[default]
    Any,
    /// Prefer horizontal (`±X`) traces; vertical moves pay `wrong_way_multiplier`.
    Horizontal,
    /// Prefer vertical (`±Y`) traces; horizontal moves pay `wrong_way_multiplier`.
    Vertical,
}

/// Configuration for the grid-based Lee / A* PCB router.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouterConfig {
    /// Search algorithm (`a-star` default, or `lee`).
    #[serde(default)]
    pub algorithm: RoutingAlgorithm,
    /// Uniform Cartesian grid spacing `[mm]` (default `0.25`).
    #[serde(default = "default_grid_pitch_mm")]
    pub grid_pitch_mm: f64,
    /// Equivalent length penalty `[mm]` for inserting a layer-transition via (default `2.5`).
    #[serde(default = "default_via_cost_mm")]
    pub via_cost_mm: f64,
    /// Equivalent length penalty `[mm]` for changing trace direction (default `0.15`).
    #[serde(default = "default_bend_cost_mm")]
    pub bend_cost_mm: f64,
    /// Multiplicative cost factor for steps perpendicular to a layer's preferred direction
    /// (`>= 1.0`, default `1.25`).
    #[serde(default = "default_wrong_way_multiplier")]
    pub wrong_way_multiplier: f64,
    /// Allow 45-degree octilinear grid moves in addition to 90-degree orthogonal moves
    /// (default `false`).
    #[serde(default)]
    pub allow_diagonal: bool,
    /// Permit layer transitions via vias (default `true`; automatically disabled when `< 2`
    /// routable copper layers are active).
    #[serde(default = "default_true")]
    pub allow_vias: bool,
    /// Heuristic weight for `RoutingAlgorithm::AStar` (`>= 0.0`, default `1.0` = optimal
    /// admissible A*; ignored by `RoutingAlgorithm::Lee` which always uses `0.0`).
    #[serde(default = "default_heuristic_weight")]
    pub heuristic_weight: f64,
    /// Circular copper pad radius `[mm]` modeled around each component pin (default `0.25`).
    #[serde(default = "default_pad_radius_mm")]
    pub pad_radius_mm: f64,
    /// Maximum rip-up-and-reroute passes after the initial pass (`0..=100`, default `12`).
    #[serde(default = "default_max_ripup_passes")]
    pub max_ripup_passes: usize,
    /// Soft cost surcharge `[mm]` on grid cells immediately bordering foreign pins on the same
    /// layer to preserve escape channels (default `0.30`).
    #[serde(default = "default_pin_keepout_penalty_mm")]
    pub pin_keepout_penalty_mm: f64,
    /// Optional preferred direction per active routable layer slot (defaults to alternating
    /// `[Horizontal, Vertical, ...]` on multi-layer boards and `[Any]` on 1-layer boards).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layer_directions: Vec<LayerDirection>,
    /// Optional explicit 0-based copper layer indices to route on (empty = all copper layers).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routable_layers: Vec<usize>,
    /// Exclude ground nets (`is_ground == true`) from routing (default `false`).
    #[serde(default)]
    pub exclude_ground: bool,
    /// Additional net names to exclude from routing (matched case-insensitively).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_nets: Vec<String>,
    /// Hard memory bound on total grid cells (`nx * ny * layers`, default `2_000_000`).
    #[serde(default = "default_max_grid_cells")]
    pub max_grid_cells: usize,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            algorithm: RoutingAlgorithm::AStar,
            grid_pitch_mm: default_grid_pitch_mm(),
            via_cost_mm: default_via_cost_mm(),
            bend_cost_mm: default_bend_cost_mm(),
            wrong_way_multiplier: default_wrong_way_multiplier(),
            allow_diagonal: false,
            allow_vias: true,
            heuristic_weight: default_heuristic_weight(),
            pad_radius_mm: default_pad_radius_mm(),
            max_ripup_passes: default_max_ripup_passes(),
            pin_keepout_penalty_mm: default_pin_keepout_penalty_mm(),
            layer_directions: Vec::new(),
            routable_layers: Vec::new(),
            exclude_ground: false,
            exclude_nets: Vec::new(),
            max_grid_cells: default_max_grid_cells(),
        }
    }
}

impl RouterConfig {
    /// Convenience preset for Lee's wavefront algorithm (`h = 0`) with standard 2-layer defaults.
    pub fn lee() -> Self {
        Self {
            algorithm: RoutingAlgorithm::Lee,
            heuristic_weight: 0.0,
            ..Self::default()
        }
    }

    /// Convenience preset for admissible optimal A* (`h_weight = 1.0`).
    pub fn astar() -> Self {
        Self::default()
    }

    /// Validates all configuration parameters and returns structured field issues.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if !self.grid_pitch_mm.is_finite() || self.grid_pitch_mm <= 0.0 || self.grid_pitch_mm > 50.0
        {
            out.push(DfError::invalid(
                "config.grid_pitch_mm",
                format!("must be in (0, 50] mm (got {})", self.grid_pitch_mm),
            ));
        }
        if !self.via_cost_mm.is_finite() || self.via_cost_mm < 0.0 {
            out.push(DfError::invalid(
                "config.via_cost_mm",
                format!("must be finite and >= 0 mm (got {})", self.via_cost_mm),
            ));
        }
        if !self.bend_cost_mm.is_finite() || self.bend_cost_mm < 0.0 {
            out.push(DfError::invalid(
                "config.bend_cost_mm",
                format!("must be finite and >= 0 mm (got {})", self.bend_cost_mm),
            ));
        }
        if !self.wrong_way_multiplier.is_finite() || self.wrong_way_multiplier < 1.0 {
            out.push(DfError::invalid(
                "config.wrong_way_multiplier",
                format!(
                    "must be finite and >= 1.0 (got {})",
                    self.wrong_way_multiplier
                ),
            ));
        }
        if !self.heuristic_weight.is_finite() || self.heuristic_weight < 0.0 {
            out.push(DfError::invalid(
                "config.heuristic_weight",
                format!("must be finite and >= 0 (got {})", self.heuristic_weight),
            ));
        }
        if !self.pad_radius_mm.is_finite() || !(0.0..=25.0).contains(&self.pad_radius_mm) {
            out.push(DfError::invalid(
                "config.pad_radius_mm",
                format!("must be in [0, 25] mm (got {})", self.pad_radius_mm),
            ));
        }
        if self.max_ripup_passes > MAX_RIPUP_PASSES {
            out.push(DfError::invalid(
                "config.max_ripup_passes",
                format!(
                    "must be <= {MAX_RIPUP_PASSES} (got {})",
                    self.max_ripup_passes
                ),
            ));
        }
        if !self.pin_keepout_penalty_mm.is_finite() || self.pin_keepout_penalty_mm < 0.0 {
            out.push(DfError::invalid(
                "config.pin_keepout_penalty_mm",
                format!(
                    "must be finite and >= 0 mm (got {})",
                    self.pin_keepout_penalty_mm
                ),
            ));
        }
        if !(1..=20_000_000).contains(&self.max_grid_cells) {
            out.push(DfError::invalid(
                "config.max_grid_cells",
                format!("must be in 1..=20000000 (got {})", self.max_grid_cells),
            ));
        }
        let mut seen_layers = BTreeSet::new();
        for (i, &layer) in self.routable_layers.iter().enumerate() {
            if !seen_layers.insert(layer) {
                out.push(DfError::invalid(
                    format!("config.routable_layers[{i}]"),
                    format!("duplicate copper layer index {layer}"),
                ));
            }
        }
        out
    }
}

/// One straight routed copper trace segment on a single copper layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceSegment {
    pub net: String,
    /// 0-based copper layer index (`0` = top copper `F.Cu`, `1` = bottom copper `B.Cu` on 2L).
    pub layer: usize,
    pub start_mm: [f64; 2],
    pub end_mm: [f64; 2],
    pub width_mm: f64,
}

impl TraceSegment {
    /// Euclidean segment length `[mm]`.
    pub fn length_mm(&self) -> f64 {
        dist2(self.start_mm, self.end_mm)
    }
}

/// One plated layer-transition via connecting copper layers `from_layer..=to_layer`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Via {
    pub net: String,
    pub position_mm: [f64; 2],
    pub drill_mm: f64,
    pub diameter_mm: f64,
    /// Topmost connected 0-based copper layer index (`0` for through-hole vias).
    pub from_layer: usize,
    /// Bottommost connected 0-based copper layer index (`n_cu - 1` for through-hole vias).
    pub to_layer: usize,
}

impl Via {
    /// Inclusive `(lo, hi)` copper layer span covered by this via barrel.
    pub fn layer_span(&self) -> (usize, usize) {
        if self.from_layer <= self.to_layer {
            (self.from_layer, self.to_layer)
        } else {
            (self.to_layer, self.from_layer)
        }
    }

    /// True if this via occupies copper layer `layer`.
    pub fn spans_layer(&self, layer: usize) -> bool {
        let (lo, hi) = self.layer_span();
        (lo..=hi).contains(&layer)
    }
}

/// Per-net routing completion and wirelength summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetRoutingStatus {
    pub name: String,
    pub is_ground: bool,
    pub pin_count: usize,
    pub total_connections: usize,
    pub routed_connections: usize,
    pub fully_routed: bool,
    pub trace_length_mm: f64,
    pub segment_count: usize,
    pub via_count: usize,
    pub nodes_expanded: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failure_reasons: Vec<String>,
}

/// Aggregate metrics produced by [`route_board`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingReport {
    pub algorithm: RoutingAlgorithm,
    pub grid_pitch_mm: f64,
    pub grid_cols: usize,
    pub grid_rows: usize,
    pub routable_layers: Vec<usize>,
    pub total_nets: usize,
    pub routed_nets: usize,
    pub unrouted_nets: usize,
    pub total_connections: usize,
    pub routed_connections: usize,
    pub unrouted_connections: usize,
    /// Fraction of required connections completed (`1.0` when all routed or `total_connections == 0`).
    pub completion_ratio: f64,
    pub total_trace_length_mm: f64,
    pub total_segments: usize,
    pub total_vias: usize,
    pub ripup_passes_used: usize,
    pub total_nodes_expanded: usize,
    pub nets: Vec<NetRoutingStatus>,
}

impl RoutingReport {
    /// True when 100% of active nets and pin-to-pin connections are routed.
    pub fn is_complete(&self) -> bool {
        self.unrouted_connections == 0 && self.unrouted_nets == 0
    }
}

/// Category of violation detected by [`RoutedBoard::verify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoutingViolationKind {
    TraceWidth,
    TraceClearance,
    ViaRule,
    ViaInPad,
    EdgeClearance,
    CutoutClearance,
    ShortCircuit,
    UnconnectedNet,
    InvalidGeometry,
}

/// One structured geometric, rule, or connectivity defect returned by [`RoutedBoard::verify`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingViolation {
    pub kind: RoutingViolationKind,
    pub net: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_net: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<usize>,
    pub position_mm: [f64; 2],
    pub actual_mm: f64,
    pub required_mm: f64,
    pub message: String,
}

/// Complete routed PCB copper result (traces, vias, and report).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutedBoard {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub board_name: String,
    pub pad_radius_mm: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traces: Vec<TraceSegment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vias: Vec<Via>,
    pub report: RoutingReport,
}

/// Standalone versioned `.dfroute.json` routing file envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingFile {
    pub schema_version: String,
    pub routing: RoutedBoard,
}

impl RoutedBoard {
    /// Wraps this routed board in a versioned [`RoutingFile`] envelope.
    pub fn to_routing_file(&self) -> RoutingFile {
        RoutingFile {
            schema_version: PCB_ROUTING_SCHEMA_VERSION.to_string(),
            routing: self.clone(),
        }
    }

    /// Serializes this routed board as pretty-printed `.dfroute.json`.
    pub fn to_file_json_pretty(&self) -> Result<String, String> {
        let mut s = serde_json::to_string_pretty(&self.to_routing_file())
            .map_err(|e| format!("Failed serializing PCB routing: {e}"))?;
        s.push('\n');
        Ok(s)
    }

    /// Parses and validates a standalone `.dfroute.json` file.
    pub fn from_file_json(text: &str) -> Result<Self, String> {
        let file: RoutingFile =
            serde_json::from_str(text).map_err(|e| format!("Invalid .dfroute.json file: {e}"))?;
        if file.schema_version != PCB_ROUTING_SCHEMA_VERSION {
            return Err(format!(
                "schema_version: unsupported PCB routing schema_version '{}' \
                 (expected '{PCB_ROUTING_SCHEMA_VERSION}')",
                file.schema_version
            ));
        }
        if !file.routing.pad_radius_mm.is_finite() || file.routing.pad_radius_mm < 0.0 {
            return Err(format!(
                "routing.pad_radius_mm: must be finite and >= 0 (got {})",
                file.routing.pad_radius_mm
            ));
        }
        Ok(file.routing)
    }

    /// Returns all routed trace segments belonging to `net_name` (case-insensitive).
    pub fn traces_for_net(&self, net_name: &str) -> Vec<&TraceSegment> {
        let needle = net_name.trim();
        self.traces
            .iter()
            .filter(|t| t.net.eq_ignore_ascii_case(needle))
            .collect()
    }

    /// Returns all vias belonging to `net_name` (case-insensitive).
    pub fn vias_for_net(&self, net_name: &str) -> Vec<&Via> {
        let needle = net_name.trim();
        self.vias
            .iter()
            .filter(|v| v.net.eq_ignore_ascii_case(needle))
            .collect()
    }

    /// Independent continuous-geometry and electrical verification against `board` and `placement`.
    ///
    /// Verifies:
    /// 1. Trace widths and via dimensions/annular-ring/aspect-ratio/layer-span rules
    /// 2. Continuous copper clearance to the outer board outline and every cutout/hole
    /// 3. Zero shorts and full net-class clearance across all distinct-net pairs
    ///    (trace-trace, trace-via, via-via, trace-pad, via-pad)
    /// 4. `via.allow_via_in_pad` compliance on same-net pads
    /// 5. Exact pin-to-pin electrical continuity (via Union-Find) for every active net
    pub fn verify(&self, board: &Board, placement: &Placement) -> Vec<RoutingViolation> {
        verify_routed_board(self, board, placement)
    }
}

// ---------------------------------------------------------------------------
// 2D continuous geometry helpers (never panic)
// ---------------------------------------------------------------------------

fn is_finite_pt(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn segments_intersect_inclusive(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let eps = 1e-9;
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

fn segment_to_segment_dist(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    if segments_intersect_inclusive(a, b, c, d) {
        return 0.0;
    }
    point_to_segment_dist(a, c, d)
        .min(point_to_segment_dist(b, c, d))
        .min(point_to_segment_dist(c, a, b))
        .min(point_to_segment_dist(d, a, b))
}

fn polygon_min_edge_dist(p: [f64; 2], poly: &[[f64; 2]]) -> f64 {
    let n = poly.len();
    if n < 2 {
        return f64::INFINITY;
    }
    (0..n)
        .map(|i| point_to_segment_dist(p, poly[i], poly[(i + 1) % n]))
        .fold(f64::INFINITY, f64::min)
}

fn segment_outside_polygon_clearance_mm(a: [f64; 2], b: [f64; 2], poly: &[[f64; 2]]) -> f64 {
    let n = poly.len();
    if n < 3 {
        return f64::INFINITY;
    }
    let a_in = point_in_polygon(a, poly);
    let b_in = point_in_polygon(b, poly);
    if a_in || b_in {
        let da = if a_in {
            -polygon_min_edge_dist(a, poly)
        } else {
            f64::INFINITY
        };
        let db = if b_in {
            -polygon_min_edge_dist(b, poly)
        } else {
            f64::INFINITY
        };
        return da.min(db);
    }
    let mut min_d = f64::INFINITY;
    for i in 0..n {
        let d = segment_to_segment_dist(a, b, poly[i], poly[(i + 1) % n]);
        if d < min_d {
            min_d = d;
        }
    }
    min_d
}

fn segment_outline_clearance_mm(outline: &BoardOutline, a: [f64; 2], b: [f64; 2]) -> f64 {
    let ca = outline.signed_inward_clearance_mm(a);
    let cb = outline.signed_inward_clearance_mm(b);
    let mut min_clr = ca.min(cb);
    if min_clr <= 0.0 {
        return min_clr;
    }
    if let BoardOutline::Polygon { points_mm } = outline {
        let n = points_mm.len();
        for i in 0..n {
            let d = segment_to_segment_dist(a, b, points_mm[i], points_mm[(i + 1) % n]);
            if d < min_clr {
                min_clr = d;
            }
        }
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        if !point_in_polygon(mid, points_mm) {
            return -polygon_min_edge_dist(mid, points_mm);
        }
    }
    min_clr
}

fn segment_cutout_clearance_mm(cutout: &BoardCutout, a: [f64; 2], b: [f64; 2]) -> f64 {
    match cutout {
        BoardCutout::Hole {
            center_mm,
            diameter_mm,
            ..
        } => point_to_segment_dist(*center_mm, a, b) - 0.5 * diameter_mm,
        BoardCutout::Slot {
            origin_mm: [x, y],
            width_mm: w,
            height_mm: h,
            ..
        } => {
            let poly = [[*x, *y], [x + w, *y], [x + w, y + h], [*x, y + h]];
            segment_outside_polygon_clearance_mm(a, b, &poly)
        }
        BoardCutout::Polygon { points_mm, .. } => {
            segment_outside_polygon_clearance_mm(a, b, points_mm)
        }
    }
}

fn segment_clears_board(board: &Board, a: [f64; 2], b: [f64; 2], copper_radius_mm: f64) -> bool {
    let rules = board.design_rules();
    let req_edge = rules.edge_clearance_mm + copper_radius_mm;
    if segment_outline_clearance_mm(board.outline(), a, b) < req_edge - 1e-9 {
        return false;
    }
    let hole_base = rules.edge_clearance_mm.max(rules.min_hole_to_copper_mm);
    for cutout in board.cutouts() {
        let req = match cutout {
            BoardCutout::Hole { .. } => hole_base + copper_radius_mm,
            BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => req_edge,
        };
        if segment_cutout_clearance_mm(cutout, a, b) < req - 1e-9 {
            return false;
        }
    }
    true
}

fn component_copper_layer(side: BoardSide, copper_count: usize) -> usize {
    match side {
        BoardSide::Top => 0,
        BoardSide::Bottom => copper_count.saturating_sub(1),
    }
}

fn spans_overlap(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 <= b.1 && b.0 <= a.1
}

// ---------------------------------------------------------------------------
// Internal routing structures
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct GridSpec {
    x0: f64,
    y0: f64,
    pitch: f64,
    nx: usize,
    ny: usize,
}

#[derive(Debug, Clone)]
struct PadInfo {
    pos_mm: [f64; 2],
    phys_layer: usize,
    /// Active net index if this pad belongs to an active (non-excluded) net, else `None`.
    active_net: Option<usize>,
    /// Effective pad radius used when blocking foreign nets (`max(pad_radius, 0.5 * net_trace_w)`).
    block_radius_mm: f64,
    /// Nominal pad copper radius (`config.pad_radius_mm`).
    pad_radius_mm: f64,
    clearance_mm: f64,
}

#[derive(Debug, Clone)]
struct NetPin {
    refdes: String,
    pin_name: String,
    pos_mm: [f64; 2],
    phys_layer: usize,
}

#[derive(Debug, Clone)]
struct NetTask {
    name: String,
    is_ground: bool,
    rules: EffectiveNetRules,
    pins: Vec<NetPin>,
    hpwl_mm: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EntryCell {
    ix: usize,
    iy: usize,
    li: usize,
    stub_cost: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GridCell {
    ix: usize,
    iy: usize,
    li: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DiagEdgeKey {
    li: usize,
    min_x: usize,
    min_y: usize,
    /// `true` for `/` (`(min_x, min_y) <-> (min_x+1, min_y+1)`),
    /// `false` for `\` (`(min_x, min_y+1) <-> (min_x+1, min_y)`).
    is_slash: bool,
}

#[derive(Debug, Clone)]
struct OffGridStub {
    li: usize,
    start_mm: [f64; 2],
    end_mm: [f64; 2],
}

#[derive(Debug, Clone)]
struct CommittedNet {
    routed_connections: usize,
    fully_routed: bool,
    traces: Vec<TraceSegment>,
    vias: Vec<Via>,
    grid_cells: Vec<GridCell>,
    via_cells: Vec<(usize, usize)>,
    stubs: Vec<OffGridStub>,
    diag_edges: Vec<DiagEdgeKey>,
    nodes_expanded: usize,
    failure_reasons: Vec<String>,
}

impl CommittedNet {
    fn empty() -> Self {
        Self {
            routed_connections: 0,
            fully_routed: false,
            traces: Vec::new(),
            vias: Vec::new(),
            grid_cells: Vec::new(),
            via_cells: Vec::new(),
            stubs: Vec::new(),
            diag_edges: Vec::new(),
            nodes_expanded: 0,
            failure_reasons: Vec::new(),
        }
    }

    fn trace_length_mm(&self) -> f64 {
        self.traces.iter().map(TraceSegment::length_mm).sum()
    }
}

struct NetTreeBuilder {
    sol: CommittedNet,
    tree_cells: Vec<EntryCell>,
    tree_seen: BTreeSet<(usize, usize, usize)>,
    via_seen: BTreeSet<(usize, usize)>,
}

impl NetTreeBuilder {
    fn new() -> Self {
        Self {
            sol: CommittedNet::empty(),
            tree_cells: Vec::new(),
            tree_seen: BTreeSet::new(),
            via_seen: BTreeSet::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeapNode {
    f: u64,
    h: u64,
    g: u64,
    state: u32,
}

impl Ord for HeapNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .cmp(&self.f)
            .then_with(|| other.h.cmp(&self.h))
            .then_with(|| other.g.cmp(&self.g))
            .then_with(|| other.state.cmp(&self.state))
    }
}

impl PartialOrd for HeapNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct SearchWorkspace {
    dist: Vec<u64>,
    parent: Vec<u32>,
    stamp: Vec<u32>,
    cur_stamp: u32,
    target_stamp: Vec<u32>,
    target_exit_cost: Vec<u64>,
    cur_target_stamp: u32,
    heap: BinaryHeap<HeapNode>,
}

impl SearchWorkspace {
    fn new(total_states: usize, total_cells: usize) -> Self {
        Self {
            dist: vec![u64::MAX; total_states],
            parent: vec![u32::MAX; total_states],
            stamp: vec![0; total_states],
            cur_stamp: 0,
            target_stamp: vec![0; total_cells],
            target_exit_cost: vec![0; total_cells],
            cur_target_stamp: 0,
            heap: BinaryHeap::new(),
        }
    }

    fn next_search_stamp(&mut self) -> u32 {
        if self.cur_stamp == u32::MAX {
            self.stamp.fill(0);
            self.cur_stamp = 1;
        } else {
            self.cur_stamp += 1;
        }
        self.heap.clear();
        self.cur_stamp
    }

    fn next_target_stamp(&mut self) -> u32 {
        if self.cur_target_stamp == u32::MAX {
            self.target_stamp.fill(0);
            self.cur_target_stamp = 1;
        } else {
            self.cur_target_stamp += 1;
        }
        self.cur_target_stamp
    }
}

struct ObstacleBuffers {
    trace_blocked: Vec<bool>,
    trace_hard_blocked: Vec<bool>,
    via_blocked: Vec<bool>,
    via_hard_blocked: Vec<bool>,
    pin_penalty: Vec<u64>,
    same_net_via: Vec<bool>,
    foreign_diag_edges: Vec<DiagEdgeKey>,
}

impl ObstacleBuffers {
    fn new(total_cells: usize, n_xy: usize) -> Self {
        Self {
            trace_blocked: vec![false; total_cells],
            trace_hard_blocked: vec![false; total_cells],
            via_blocked: vec![false; n_xy],
            via_hard_blocked: vec![false; n_xy],
            pin_penalty: vec![0; total_cells],
            same_net_via: vec![false; n_xy],
            foreign_diag_edges: Vec::new(),
        }
    }
}

struct SearchCosts {
    step_orth: u64,
    step_diag: u64,
    step_diag_lb: u64,
    via_cost: u64,
    bend_cost: u64,
    wrong_way_orth: u64,
    wrong_way_diag: u64,
    ripup_penalty: u64,
    history_bump: u64,
    pin_keepout_penalty: u64,
}

impl SearchCosts {
    fn from_config(config: &RouterConfig) -> Self {
        let p = config.grid_pitch_mm;
        let step_orth = ((p * COST_SCALE).ceil().max(1.0)) as u64;
        let step_diag = ((p * SQRT_2 * COST_SCALE).ceil().max(1.0)) as u64;
        let step_diag_lb = step_diag.min(step_orth.saturating_mul(2));
        let via_cost = if config.via_cost_mm > 0.0 {
            ((config.via_cost_mm * COST_SCALE).ceil().max(1.0)) as u64
        } else {
            0
        };
        let bend_cost = (config.bend_cost_mm * COST_SCALE).round().max(0.0) as u64;
        let wrong_way_orth =
            (((step_orth as f64) * config.wrong_way_multiplier).ceil() as u64).max(step_orth);
        let diag_mult = 0.5 * (1.0 + config.wrong_way_multiplier);
        let wrong_way_diag = (((step_diag as f64) * diag_mult).ceil() as u64).max(step_diag);
        let ripup_penalty = (RIPUP_OBSTACLE_PENALTY_MM * COST_SCALE).ceil() as u64;
        let history_bump = (HISTORY_BUMP_MM * COST_SCALE).ceil() as u64;
        let pin_keepout_penalty = (config.pin_keepout_penalty_mm * COST_SCALE)
            .round()
            .max(0.0) as u64;
        Self {
            step_orth,
            step_diag,
            step_diag_lb,
            via_cost,
            bend_cost,
            wrong_way_orth,
            wrong_way_diag,
            ripup_penalty,
            history_bump,
            pin_keepout_penalty,
        }
    }
}

struct RouterEngine<'a> {
    board: &'a Board,
    config: &'a RouterConfig,
    x0: f64,
    y0: f64,
    pitch: f64,
    nx: usize,
    ny: usize,
    n_xy: usize,
    n_cu: usize,
    routable_layers: Vec<usize>,
    layer_dirs: Vec<LayerDirection>,
    n_dirs: usize,
    start_dir: usize,
    vias_enabled: bool,
    step_len_max: f64,
    diag_trace_pad: f64,
    outline_is_convex: bool,
    edge_sdf: Vec<f64>,
    non_hole_cutout_sdf: Vec<f64>,
    hole_sdf: Vec<f64>,
    pads: Vec<PadInfo>,
    tasks: Vec<NetTask>,
    costs: SearchCosts,
    history_cost: Vec<u64>,
    ws: SearchWorkspace,
    obs: ObstacleBuffers,
}

impl<'a> RouterEngine<'a> {
    fn cell_pos(&self, ix: usize, iy: usize) -> [f64; 2] {
        [
            self.x0 + (ix as f64) * self.pitch,
            self.y0 + (iy as f64) * self.pitch,
        ]
    }

    fn local_layer_of(&self, phys_layer: usize) -> Option<usize> {
        self.routable_layers.iter().position(|&l| l == phys_layer)
    }

    fn state_id(&self, li: usize, iy: usize, ix: usize, dir: usize) -> usize {
        ((li * self.ny + iy) * self.nx + ix) * self.n_dirs + dir
    }

    fn decode_state(&self, s: usize) -> (usize, usize, usize, usize) {
        let dir = s % self.n_dirs;
        let t = s / self.n_dirs;
        let ix = t % self.nx;
        let t = t / self.nx;
        let iy = t % self.ny;
        let li = t / self.ny;
        (li, iy, ix, dir)
    }

    fn via_span_for_transition(&self, phys_a: usize, phys_b: usize) -> (usize, usize) {
        if self.board.design_rules().via.allow_blind_buried {
            if phys_a <= phys_b {
                (phys_a, phys_b)
            } else {
                (phys_b, phys_a)
            }
        } else {
            (0, self.n_cu.saturating_sub(1))
        }
    }

    fn grid_spec(&self) -> GridSpec {
        GridSpec {
            x0: self.x0,
            y0: self.y0,
            pitch: self.pitch,
            nx: self.nx,
            ny: self.ny,
        }
    }

    fn stamp_disk_on_slice(grid: GridSpec, slice: &mut [bool], center: [f64; 2], radius_mm: f64) {
        if radius_mm <= 0.0 || !is_finite_pt(center) {
            return;
        }
        let r_lim = radius_mm - 1e-9;
        if r_lim <= 0.0 {
            return;
        }
        let r2 = r_lim * r_lim;
        let ix_min =
            (((center[0] - radius_mm - grid.x0) / grid.pitch).floor() as isize).max(0) as usize;
        let ix_max = (((center[0] + radius_mm - grid.x0) / grid.pitch).ceil() as isize)
            .min(grid.nx as isize - 1)
            .max(-1);
        let iy_min =
            (((center[1] - radius_mm - grid.y0) / grid.pitch).floor() as isize).max(0) as usize;
        let iy_max = (((center[1] + radius_mm - grid.y0) / grid.pitch).ceil() as isize)
            .min(grid.ny as isize - 1)
            .max(-1);
        if ix_max < ix_min as isize || iy_max < iy_min as isize {
            return;
        }
        let ix_max = ix_max as usize;
        let iy_max = iy_max as usize;
        for iy in iy_min..=iy_max {
            let dy = (grid.y0 + (iy as f64) * grid.pitch) - center[1];
            let dy2 = dy * dy;
            if dy2 >= r2 {
                continue;
            }
            let row = iy * grid.nx;
            for ix in ix_min..=ix_max {
                let dx = (grid.x0 + (ix as f64) * grid.pitch) - center[0];
                if dx * dx + dy2 < r2 {
                    slice[row + ix] = true;
                }
            }
        }
    }

    fn stamp_segment_on_slice(
        grid: GridSpec,
        slice: &mut [bool],
        a: [f64; 2],
        b: [f64; 2],
        radius_mm: f64,
    ) {
        if radius_mm <= 0.0 || !is_finite_pt(a) || !is_finite_pt(b) {
            return;
        }
        let r_lim = radius_mm - 1e-9;
        if r_lim <= 0.0 {
            return;
        }
        let min_x = a[0].min(b[0]) - radius_mm;
        let max_x = a[0].max(b[0]) + radius_mm;
        let min_y = a[1].min(b[1]) - radius_mm;
        let max_y = a[1].max(b[1]) + radius_mm;
        let ix_min = (((min_x - grid.x0) / grid.pitch).floor() as isize).max(0) as usize;
        let ix_max = (((max_x - grid.x0) / grid.pitch).ceil() as isize)
            .min(grid.nx as isize - 1)
            .max(-1);
        let iy_min = (((min_y - grid.y0) / grid.pitch).floor() as isize).max(0) as usize;
        let iy_max = (((max_y - grid.y0) / grid.pitch).ceil() as isize)
            .min(grid.ny as isize - 1)
            .max(-1);
        if ix_max < ix_min as isize || iy_max < iy_min as isize {
            return;
        }
        let ix_max = ix_max as usize;
        let iy_max = iy_max as usize;
        for iy in iy_min..=iy_max {
            let py = grid.y0 + (iy as f64) * grid.pitch;
            let row = iy * grid.nx;
            for ix in ix_min..=ix_max {
                let px = grid.x0 + (ix as f64) * grid.pitch;
                if point_to_segment_dist([px, py], a, b) < r_lim {
                    slice[row + ix] = true;
                }
            }
        }
    }

    fn stamp_pin_penalty_ring(
        grid: GridSpec,
        slice: &mut [u64],
        center: [f64; 2],
        radius_mm: f64,
        penalty: u64,
    ) {
        if penalty == 0 || radius_mm <= 0.0 {
            return;
        }
        let r2 = radius_mm * radius_mm;
        let ix_min =
            (((center[0] - radius_mm - grid.x0) / grid.pitch).floor() as isize).max(0) as usize;
        let ix_max = (((center[0] + radius_mm - grid.x0) / grid.pitch).ceil() as isize)
            .min(grid.nx as isize - 1)
            .max(-1);
        let iy_min =
            (((center[1] - radius_mm - grid.y0) / grid.pitch).floor() as isize).max(0) as usize;
        let iy_max = (((center[1] + radius_mm - grid.y0) / grid.pitch).ceil() as isize)
            .min(grid.ny as isize - 1)
            .max(-1);
        if ix_max < ix_min as isize || iy_max < iy_min as isize {
            return;
        }
        let ix_max = ix_max as usize;
        let iy_max = iy_max as usize;
        for iy in iy_min..=iy_max {
            let dy = (grid.y0 + (iy as f64) * grid.pitch) - center[1];
            let dy2 = dy * dy;
            if dy2 > r2 {
                continue;
            }
            let row = iy * grid.nx;
            for ix in ix_min..=ix_max {
                let dx = (grid.x0 + (ix as f64) * grid.pitch) - center[0];
                if dx * dx + dy2 <= r2 {
                    slice[row + ix] = slice[row + ix].saturating_add(penalty);
                }
            }
        }
    }

    /// Populates `self.obs` (hard and full trace/via clearance maps + soft pin keepout penalties)
    /// for routing `cur_net_idx` against all other currently committed nets.
    fn prepare_obstacles(&mut self, cur_net_idx: usize, committed: &[Option<CommittedNet>]) {
        let cur = &self.tasks[cur_net_idx];
        let r_trace = 0.5 * cur.rules.trace_width_mm;
        let r_via = 0.5 * cur.rules.via_diameter_mm;
        let clr_cur = cur.rules.clearance_mm;
        let rules = self.board.design_rules();
        let allow_via_in_pad = rules.via.allow_via_in_pad;
        let half_step = 0.5 * self.step_len_max;

        let req_outline_trace = if self.outline_is_convex {
            rules.edge_clearance_mm + r_trace
        } else {
            (rules.edge_clearance_mm + r_trace).hypot(half_step)
        };
        let req_non_hole_trace = (rules.edge_clearance_mm + r_trace).hypot(half_step);
        let hole_base = rules.edge_clearance_mm.max(rules.min_hole_to_copper_mm);
        let req_hole_trace = (hole_base + r_trace).hypot(half_step);

        let req_edge_via = rules.edge_clearance_mm + r_via;
        let req_hole_via = hole_base + r_via;

        self.obs.trace_hard_blocked.fill(false);
        self.obs.via_hard_blocked.fill(false);
        self.obs.pin_penalty.fill(0);
        self.obs.same_net_via.fill(false);
        self.obs.foreign_diag_edges.clear();

        // 1. Static board outline and cutout clearances (hard immovable obstacles).
        for xy in 0..self.n_xy {
            let blocked_trace = self.edge_sdf[xy] < req_outline_trace - 1e-9
                || self.non_hole_cutout_sdf[xy] < req_non_hole_trace - 1e-9
                || self.hole_sdf[xy] < req_hole_trace - 1e-9;
            if blocked_trace {
                for li in 0..self.routable_layers.len() {
                    self.obs.trace_hard_blocked[li * self.n_xy + xy] = true;
                }
            }
            let blocked_via = self.edge_sdf[xy] < req_edge_via - 1e-9
                || self.non_hole_cutout_sdf[xy] < req_edge_via - 1e-9
                || self.hole_sdf[xy] < req_hole_via - 1e-9;
            if blocked_via {
                self.obs.via_hard_blocked[xy] = true;
            }
        }

        // 2. Component pads (hard immovable obstacles).
        let grid = self.grid_spec();
        let pin_pen = self.costs.pin_keepout_penalty;

        for pad in &self.pads {
            let is_same_net = pad.active_net == Some(cur_net_idx);
            if is_same_net {
                if !allow_via_in_pad {
                    let r_vip = pad.pad_radius_mm + r_via;
                    Self::stamp_disk_on_slice(
                        grid,
                        &mut self.obs.via_hard_blocked,
                        pad.pos_mm,
                        r_vip,
                    );
                }
                continue;
            }
            let clr = clr_cur.max(pad.clearance_mm);
            let r_pad_trace = (pad.block_radius_mm + r_trace + clr).hypot(half_step);
            if let Some(li) = self.local_layer_of(pad.phys_layer) {
                let start = li * self.n_xy;
                let end = start + self.n_xy;
                Self::stamp_disk_on_slice(
                    grid,
                    &mut self.obs.trace_hard_blocked[start..end],
                    pad.pos_mm,
                    r_pad_trace,
                );
                if pin_pen > 0 {
                    Self::stamp_pin_penalty_ring(
                        grid,
                        &mut self.obs.pin_penalty[start..end],
                        pad.pos_mm,
                        r_pad_trace + 1.5 * grid.pitch,
                        pin_pen,
                    );
                }
            }
            // Through-hole vias penetrate every copper layer; block foreign pads on all layers
            // when blind/buried vias are disabled (or if pad lies on any active layer).
            if !rules.via.allow_blind_buried || self.local_layer_of(pad.phys_layer).is_some() {
                let r_pad_via = pad.block_radius_mm + r_via + clr;
                Self::stamp_disk_on_slice(
                    grid,
                    &mut self.obs.via_hard_blocked,
                    pad.pos_mm,
                    r_pad_via,
                );
            }
        }

        // Copy hard masks to full masks, then stamp committed foreign traces and vias.
        self.obs
            .trace_blocked
            .copy_from_slice(&self.obs.trace_hard_blocked);
        self.obs
            .via_blocked
            .copy_from_slice(&self.obs.via_hard_blocked);

        for (other_idx, maybe_net) in committed.iter().enumerate() {
            let Some(other) = maybe_net else {
                continue;
            };
            if other_idx == cur_net_idx {
                for &(vx, vy) in &other.via_cells {
                    self.obs.same_net_via[vy * grid.nx + vx] = true;
                }
                continue;
            }
            let other_rules = &self.tasks[other_idx].rules;
            let r_other_trace = 0.5 * other_rules.trace_width_mm;
            let r_other_via = 0.5 * other_rules.via_diameter_mm;
            let clr = clr_cur.max(other_rules.clearance_mm);

            let r_tt = r_other_trace + r_trace + clr + self.diag_trace_pad;
            let r_tv = r_other_trace + r_via + clr + self.diag_trace_pad;
            let r_vt = r_other_via + r_trace + clr;
            let r_vv = r_other_via + r_via + clr;

            for gc in &other.grid_cells {
                let pos = [
                    grid.x0 + (gc.ix as f64) * grid.pitch,
                    grid.y0 + (gc.iy as f64) * grid.pitch,
                ];
                let start = gc.li * self.n_xy;
                let end = start + self.n_xy;
                Self::stamp_disk_on_slice(grid, &mut self.obs.trace_blocked[start..end], pos, r_tt);
                Self::stamp_disk_on_slice(grid, &mut self.obs.via_blocked, pos, r_tv);
            }

            let r_stub_t = (r_other_trace + r_trace + clr).hypot(half_step);
            let r_stub_v = r_other_trace + r_via + clr;
            for stub in &other.stubs {
                let start = stub.li * self.n_xy;
                let end = start + self.n_xy;
                Self::stamp_segment_on_slice(
                    grid,
                    &mut self.obs.trace_blocked[start..end],
                    stub.start_mm,
                    stub.end_mm,
                    r_stub_t,
                );
                Self::stamp_segment_on_slice(
                    grid,
                    &mut self.obs.via_blocked,
                    stub.start_mm,
                    stub.end_mm,
                    r_stub_v,
                );
            }

            for via in &other.vias {
                let v_span = via.layer_span();
                for (li, &phys) in self.routable_layers.iter().enumerate() {
                    if (v_span.0..=v_span.1).contains(&phys) {
                        let start = li * self.n_xy;
                        let end = start + self.n_xy;
                        Self::stamp_disk_on_slice(
                            grid,
                            &mut self.obs.trace_blocked[start..end],
                            via.position_mm,
                            r_vt,
                        );
                    }
                }
                Self::stamp_disk_on_slice(grid, &mut self.obs.via_blocked, via.position_mm, r_vv);
            }

            if self.config.allow_diagonal {
                self.obs
                    .foreign_diag_edges
                    .extend_from_slice(&other.diag_edges);
            }
        }
    }

    fn stub_is_legal(
        &self,
        cur_net_idx: usize,
        phys_layer: usize,
        a: [f64; 2],
        b: [f64; 2],
        committed: &[Option<CommittedNet>],
        relaxed: bool,
    ) -> bool {
        let cur = &self.tasks[cur_net_idx];
        let r_trace = 0.5 * cur.rules.trace_width_mm;
        let clr_cur = cur.rules.clearance_mm;

        if !segment_clears_board(self.board, a, b, r_trace) {
            return false;
        }
        for pad in &self.pads {
            if pad.active_net == Some(cur_net_idx) || pad.phys_layer != phys_layer {
                continue;
            }
            let req = pad.block_radius_mm + r_trace + clr_cur.max(pad.clearance_mm);
            if point_to_segment_dist(pad.pos_mm, a, b) < req - 1e-9 {
                return false;
            }
        }
        if relaxed {
            return true;
        }
        for (other_idx, maybe_net) in committed.iter().enumerate() {
            let Some(other) = maybe_net else {
                continue;
            };
            if other_idx == cur_net_idx {
                continue;
            }
            let other_rules = &self.tasks[other_idx].rules;
            let clr = clr_cur.max(other_rules.clearance_mm);
            for seg in &other.traces {
                if seg.layer != phys_layer {
                    continue;
                }
                let req = 0.5 * seg.width_mm + r_trace + clr;
                if segment_to_segment_dist(seg.start_mm, seg.end_mm, a, b) < req - 1e-9 {
                    return false;
                }
            }
            for via in &other.vias {
                if !via.spans_layer(phys_layer) {
                    continue;
                }
                let req = 0.5 * via.diameter_mm + r_trace + clr;
                if point_to_segment_dist(via.position_mm, a, b) < req - 1e-9 {
                    return false;
                }
            }
        }
        true
    }

    fn find_pin_entry_cells(
        &self,
        cur_net_idx: usize,
        pin: &NetPin,
        committed: &[Option<CommittedNet>],
        relaxed: bool,
    ) -> Vec<EntryCell> {
        let Some(li) = self.local_layer_of(pin.phys_layer) else {
            return Vec::new();
        };
        let blocked_grid = if relaxed {
            &self.obs.trace_hard_blocked
        } else {
            &self.obs.trace_blocked
        };

        let cx = ((pin.pos_mm[0] - self.x0) / self.pitch).round() as isize;
        let cy = ((pin.pos_mm[1] - self.y0) / self.pitch).round() as isize;

        // Fast path: pin already lies exactly on a legal grid node.
        if cx >= 0 && cy >= 0 && (cx as usize) < self.nx && (cy as usize) < self.ny {
            let ix = cx as usize;
            let iy = cy as usize;
            let g_pos = self.cell_pos(ix, iy);
            if dist2(pin.pos_mm, g_pos) <= 1e-6
                && !blocked_grid[li * self.n_xy + iy * self.nx + ix]
                && self.stub_is_legal(
                    cur_net_idx,
                    pin.phys_layer,
                    pin.pos_mm,
                    g_pos,
                    committed,
                    relaxed,
                )
            {
                return vec![EntryCell {
                    ix,
                    iy,
                    li,
                    stub_cost: 0,
                }];
            }
        }

        let mut candidates: Vec<(f64, EntryCell)> = Vec::new();
        for max_ring in [1isize, 2isize] {
            candidates.clear();
            let dist_limit = (max_ring as f64) * SQRT_2 * self.pitch * 1.05;
            for dy in -max_ring..=max_ring {
                let Some(niy) = cy.checked_add(dy) else {
                    continue;
                };
                if niy < 0 || (niy as usize) >= self.ny {
                    continue;
                }
                for dx in -max_ring..=max_ring {
                    let Some(nix) = cx.checked_add(dx) else {
                        continue;
                    };
                    if nix < 0 || (nix as usize) >= self.nx {
                        continue;
                    }
                    let ix = nix as usize;
                    let iy = niy as usize;
                    if blocked_grid[li * self.n_xy + iy * self.nx + ix] {
                        continue;
                    }
                    let g_pos = self.cell_pos(ix, iy);
                    let d = dist2(pin.pos_mm, g_pos);
                    if d > dist_limit {
                        continue;
                    }
                    if !self.stub_is_legal(
                        cur_net_idx,
                        pin.phys_layer,
                        pin.pos_mm,
                        g_pos,
                        committed,
                        relaxed,
                    ) {
                        continue;
                    }
                    let stub_cost = if d <= 1e-9 {
                        0
                    } else {
                        (d * COST_SCALE).ceil() as u64
                    };
                    candidates.push((
                        d,
                        EntryCell {
                            ix,
                            iy,
                            li,
                            stub_cost,
                        },
                    ));
                }
            }
            if !candidates.is_empty() {
                break;
            }
        }

        candidates.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.1.iy.cmp(&b.1.iy))
                .then_with(|| a.1.ix.cmp(&b.1.ix))
        });
        candidates.truncate(4);
        candidates.into_iter().map(|(_, e)| e).collect()
    }

    fn foreign_diag_crosses(
        &self,
        li: usize,
        ix: usize,
        iy: usize,
        nix: usize,
        niy: usize,
    ) -> bool {
        let min_x = ix.min(nix);
        let min_y = iy.min(niy);
        let step_is_slash = (nix > ix) == (niy > iy);
        let cross_key = DiagEdgeKey {
            li,
            min_x,
            min_y,
            is_slash: !step_is_slash,
        };
        self.obs.foreign_diag_edges.contains(&cross_key)
    }

    /// Runs Lee (`h = 0`) or A* (`h >= 0`) from `sources` to `targets`, returning
    /// `(grid_path, nodes_expanded)` when a path exists.
    fn find_grid_path(
        &mut self,
        sources: &[EntryCell],
        targets: &[EntryCell],
        relaxed: bool,
    ) -> Option<(Vec<GridCell>, usize)> {
        if sources.is_empty() || targets.is_empty() {
            return None;
        }

        let t_stamp = self.ws.next_target_stamp();
        let mut tx_min = usize::MAX;
        let mut tx_max = 0usize;
        let mut ty_min = usize::MAX;
        let mut ty_max = 0usize;
        let n_layers = self.routable_layers.len();
        let mut target_has_layer = vec![false; n_layers];

        for t in targets {
            tx_min = tx_min.min(t.ix);
            tx_max = tx_max.max(t.ix);
            ty_min = ty_min.min(t.iy);
            ty_max = ty_max.max(t.iy);
            target_has_layer[t.li] = true;
            let cidx = t.li * self.n_xy + t.iy * self.nx + t.ix;
            if self.ws.target_stamp[cidx] != t_stamp || t.stub_cost < self.ws.target_exit_cost[cidx]
            {
                self.ws.target_stamp[cidx] = t_stamp;
                self.ws.target_exit_cost[cidx] = t.stub_cost;
            }
        }

        let use_heuristic =
            self.config.algorithm == RoutingAlgorithm::AStar && self.config.heuristic_weight > 0.0;
        let h_weight = self.config.heuristic_weight;
        let unit_weight = (h_weight - 1.0).abs() <= 1e-12;
        let allow_diag = self.config.allow_diagonal;
        let step_orth = self.costs.step_orth;
        let step_diag_lb = self.costs.step_diag_lb;
        let via_cost_h = if self.vias_enabled {
            self.costs.via_cost
        } else {
            0
        };

        let compute_h = |ix: usize, iy: usize, li: usize| -> u64 {
            if !use_heuristic {
                return 0;
            }
            let dx = if ix < tx_min {
                (tx_min - ix) as u64
            } else if ix > tx_max {
                (ix - tx_max) as u64
            } else {
                0
            };
            let dy = if iy < ty_min {
                (ty_min - iy) as u64
            } else if iy > ty_max {
                (iy - ty_max) as u64
            } else {
                0
            };
            let planar = if allow_diag {
                let m = dx.min(dy);
                let s = dx.max(dy) - m;
                m.saturating_mul(step_diag_lb)
                    .saturating_add(s.saturating_mul(step_orth))
            } else {
                dx.saturating_add(dy).saturating_mul(step_orth)
            };
            let layer_term = if target_has_layer[li] { 0 } else { via_cost_h };
            let raw = planar.saturating_add(layer_term);
            if unit_weight {
                raw
            } else {
                ((raw as f64) * h_weight).floor().max(0.0) as u64
            }
        };

        let cur_stamp = self.ws.next_search_stamp();
        for src in sources {
            let s = self.state_id(src.li, src.iy, src.ix, self.start_dir);
            if self.ws.stamp[s] != cur_stamp || src.stub_cost < self.ws.dist[s] {
                self.ws.stamp[s] = cur_stamp;
                self.ws.dist[s] = src.stub_cost;
                self.ws.parent[s] = u32::MAX;
                let h = compute_h(src.ix, src.iy, src.li);
                self.ws.heap.push(HeapNode {
                    f: src.stub_cost.saturating_add(h),
                    h,
                    g: src.stub_cost,
                    state: s as u32,
                });
            }
        }

        const MOVES_4: [(isize, isize, usize, bool); 4] = [
            (1, 0, 0, false),
            (-1, 0, 0, false),
            (0, 1, 1, false),
            (0, -1, 1, false),
        ];
        const MOVES_8: [(isize, isize, usize, bool); 8] = [
            (1, 0, 0, false),
            (-1, 0, 1, false),
            (0, 1, 2, false),
            (0, -1, 3, false),
            (1, 1, 4, true),
            (-1, 1, 5, true),
            (1, -1, 6, true),
            (-1, -1, 7, true),
        ];
        let moves: &[(isize, isize, usize, bool)] = if allow_diag { &MOVES_8 } else { &MOVES_4 };

        let mut best_goal_g = u64::MAX;
        let mut best_goal_pred = u32::MAX;
        let mut nodes_expanded = 0usize;

        while let Some(node) = self.ws.heap.pop() {
            if node.state == GOAL_STATE {
                if node.g > best_goal_g {
                    continue;
                }
                break;
            }

            let s = node.state as usize;
            if self.ws.stamp[s] == cur_stamp && node.g > self.ws.dist[s] {
                continue;
            }
            nodes_expanded += 1;

            let (li, iy, ix, dir) = self.decode_state(s);
            let xy = iy * self.nx + ix;
            let cidx = li * self.n_xy + xy;

            if self.ws.target_stamp[cidx] == t_stamp {
                let goal_g = node.g.saturating_add(self.ws.target_exit_cost[cidx]);
                if goal_g < best_goal_g {
                    best_goal_g = goal_g;
                    best_goal_pred = node.state;
                    self.ws.heap.push(HeapNode {
                        f: goal_g,
                        h: 0,
                        g: goal_g,
                        state: GOAL_STATE,
                    });
                }
            }

            let ldir = self.layer_dirs[li];

            // Planar moves on layer `li`.
            for &(mdx, mdy, move_dir, is_diag) in moves {
                let nix_i = ix as isize + mdx;
                let niy_i = iy as isize + mdy;
                if nix_i < 0
                    || niy_i < 0
                    || (nix_i as usize) >= self.nx
                    || (niy_i as usize) >= self.ny
                {
                    continue;
                }
                let nix = nix_i as usize;
                let niy = niy_i as usize;
                let nxy = niy * self.nx + nix;
                let ncidx = li * self.n_xy + nxy;

                if relaxed {
                    if self.obs.trace_hard_blocked[ncidx] {
                        continue;
                    }
                } else {
                    if self.obs.trace_blocked[ncidx] {
                        continue;
                    }
                    if is_diag {
                        let c1 = li * self.n_xy + iy * self.nx + nix;
                        let c2 = li * self.n_xy + niy * self.nx + ix;
                        if (self.obs.trace_blocked[c1] && self.obs.trace_blocked[c2])
                            || self.foreign_diag_crosses(li, ix, iy, nix, niy)
                        {
                            continue;
                        }
                    }
                }

                let wrong_way = match ldir {
                    LayerDirection::Any => false,
                    LayerDirection::Horizontal => mdy != 0,
                    LayerDirection::Vertical => mdx != 0,
                };
                let mut step_cost = match (is_diag, wrong_way) {
                    (false, false) => self.costs.step_orth,
                    (false, true) => self.costs.wrong_way_orth,
                    (true, false) => self.costs.step_diag,
                    (true, true) => self.costs.wrong_way_diag,
                };
                if dir != self.start_dir && dir != move_dir {
                    step_cost = step_cost.saturating_add(self.costs.bend_cost);
                }
                if self.ws.target_stamp[ncidx] != t_stamp {
                    step_cost = step_cost.saturating_add(self.obs.pin_penalty[ncidx]);
                }
                step_cost = step_cost.saturating_add(self.history_cost[ncidx]);
                if relaxed && self.obs.trace_blocked[ncidx] {
                    step_cost = step_cost.saturating_add(self.costs.ripup_penalty);
                }

                let ng = node.g.saturating_add(step_cost);
                let ns = self.state_id(li, niy, nix, move_dir);
                if self.ws.stamp[ns] != cur_stamp || ng < self.ws.dist[ns] {
                    self.ws.stamp[ns] = cur_stamp;
                    self.ws.dist[ns] = ng;
                    self.ws.parent[ns] = node.state;
                    let nh = compute_h(nix, niy, li);
                    self.ws.heap.push(HeapNode {
                        f: ng.saturating_add(nh),
                        h: nh,
                        g: ng,
                        state: ns as u32,
                    });
                }
            }

            // Layer-transition via moves at `(ix, iy)`.
            if self.vias_enabled {
                let can_via = if relaxed {
                    !self.obs.via_hard_blocked[xy]
                } else {
                    !self.obs.via_blocked[xy] || self.obs.same_net_via[xy]
                };
                if can_via {
                    for nli in 0..n_layers {
                        if nli == li {
                            continue;
                        }
                        let ncidx = nli * self.n_xy + xy;
                        let target_blocked = if relaxed {
                            self.obs.trace_hard_blocked[ncidx]
                        } else {
                            self.obs.trace_blocked[ncidx]
                        };
                        if target_blocked {
                            continue;
                        }
                        let base_via = if self.obs.same_net_via[xy] {
                            self.costs.via_cost.min(1)
                        } else {
                            self.costs.via_cost
                        };
                        let mut v_cost = base_via.saturating_add(self.history_cost[ncidx]);
                        if relaxed && (self.obs.via_blocked[xy] || self.obs.trace_blocked[ncidx]) {
                            v_cost = v_cost.saturating_add(self.costs.ripup_penalty);
                        }
                        let ng = node.g.saturating_add(v_cost);
                        let ns = self.state_id(nli, iy, ix, self.start_dir);
                        if self.ws.stamp[ns] != cur_stamp || ng < self.ws.dist[ns] {
                            self.ws.stamp[ns] = cur_stamp;
                            self.ws.dist[ns] = ng;
                            self.ws.parent[ns] = node.state;
                            let nh = compute_h(ix, iy, nli);
                            self.ws.heap.push(HeapNode {
                                f: ng.saturating_add(nh),
                                h: nh,
                                g: ng,
                                state: ns as u32,
                            });
                        }
                    }
                }
            }
        }

        if best_goal_pred == u32::MAX {
            return None;
        }

        let mut rev_cells = Vec::new();
        let mut cur_s = best_goal_pred;
        let max_steps = self.ws.parent.len() + 1;
        let mut steps = 0usize;
        while cur_s != u32::MAX && steps < max_steps {
            let (li, iy, ix, _) = self.decode_state(cur_s as usize);
            rev_cells.push(GridCell { ix, iy, li });
            cur_s = self.ws.parent[cur_s as usize];
            steps += 1;
        }
        rev_cells.reverse();
        Some((rev_cells, nodes_expanded))
    }

    /// Emits collinear merged [`TraceSegment`]s, [`Via`]s, off-grid stubs, and tree cells
    /// for one newly routed path belonging to `net_idx`.
    fn commit_path_to_net(
        &self,
        net_idx: usize,
        path: &[GridCell],
        src_pin: &NetPin,
        dst_pin: Option<&NetPin>,
        builder: &mut NetTreeBuilder,
    ) {
        if path.is_empty() {
            return;
        }
        let task = &self.tasks[net_idx];
        let width_mm = task.rules.trace_width_mm;

        // 1. Source pin entry stub (if pin is off-grid).
        let first = path[0];
        let first_pos = self.cell_pos(first.ix, first.iy);
        let first_phys = self.routable_layers[first.li];
        if dist2(src_pin.pos_mm, first_pos) > 1e-9 {
            builder.sol.traces.push(TraceSegment {
                net: task.name.clone(),
                layer: first_phys,
                start_mm: src_pin.pos_mm,
                end_mm: first_pos,
                width_mm,
            });
            builder.sol.stubs.push(OffGridStub {
                li: first.li,
                start_mm: src_pin.pos_mm,
                end_mm: first_pos,
            });
        }

        // 2. Grid walk with collinear segment merging and via insertion.
        let mut run_start: Option<GridCell> = None;
        let mut run_end: Option<GridCell> = None;
        let mut run_dir: Option<(isize, isize)> = None;

        let flush_run = |rs: &mut Option<GridCell>,
                         re: &mut Option<GridCell>,
                         rd: &mut Option<(isize, isize)>,
                         traces: &mut Vec<TraceSegment>| {
            if let (Some(a), Some(b)) = (*rs, *re) {
                let pa = self.cell_pos(a.ix, a.iy);
                let pb = self.cell_pos(b.ix, b.iy);
                if dist2(pa, pb) > 1e-9 {
                    traces.push(TraceSegment {
                        net: task.name.clone(),
                        layer: self.routable_layers[a.li],
                        start_mm: pa,
                        end_mm: pb,
                        width_mm,
                    });
                }
            }
            *rs = None;
            *re = None;
            *rd = None;
        };

        for pair in path.windows(2) {
            let a = pair[0];
            let b = pair[1];
            if a.li != b.li {
                flush_run(
                    &mut run_start,
                    &mut run_end,
                    &mut run_dir,
                    &mut builder.sol.traces,
                );
                let phys_a = self.routable_layers[a.li];
                let phys_b = self.routable_layers[b.li];
                let (from_layer, to_layer) = self.via_span_for_transition(phys_a, phys_b);
                if builder.via_seen.insert((a.ix, a.iy)) {
                    builder.sol.vias.push(Via {
                        net: task.name.clone(),
                        position_mm: self.cell_pos(a.ix, a.iy),
                        drill_mm: task.rules.via_drill_mm,
                        diameter_mm: task.rules.via_diameter_mm,
                        from_layer,
                        to_layer,
                    });
                    builder.sol.via_cells.push((a.ix, a.iy));
                }
                // A plated via makes contact on every routable layer in its span.
                for (rli, &rphys) in self.routable_layers.iter().enumerate() {
                    if (from_layer..=to_layer).contains(&rphys)
                        && builder.tree_seen.insert((a.ix, a.iy, rli))
                    {
                        builder.tree_cells.push(EntryCell {
                            ix: a.ix,
                            iy: a.iy,
                            li: rli,
                            stub_cost: 0,
                        });
                        builder.sol.grid_cells.push(GridCell {
                            ix: a.ix,
                            iy: a.iy,
                            li: rli,
                        });
                    }
                }
            } else {
                let dx = b.ix as isize - a.ix as isize;
                let dy = b.iy as isize - a.iy as isize;
                if dx != 0 && dy != 0 {
                    builder.sol.diag_edges.push(DiagEdgeKey {
                        li: a.li,
                        min_x: a.ix.min(b.ix),
                        min_y: a.iy.min(b.iy),
                        is_slash: (b.ix > a.ix) == (b.iy > a.iy),
                    });
                }
                if run_dir == Some((dx, dy)) && run_end == Some(a) {
                    run_end = Some(b);
                } else {
                    flush_run(
                        &mut run_start,
                        &mut run_end,
                        &mut run_dir,
                        &mut builder.sol.traces,
                    );
                    run_start = Some(a);
                    run_end = Some(b);
                    run_dir = Some((dx, dy));
                }
            }
        }
        flush_run(
            &mut run_start,
            &mut run_end,
            &mut run_dir,
            &mut builder.sol.traces,
        );

        // 3. Destination pin exit stub (when connecting directly to an unseeded anchor pin).
        if let (Some(dp), Some(&last)) = (dst_pin, path.last()) {
            let last_pos = self.cell_pos(last.ix, last.iy);
            let last_phys = self.routable_layers[last.li];
            if dist2(last_pos, dp.pos_mm) > 1e-9 {
                builder.sol.traces.push(TraceSegment {
                    net: task.name.clone(),
                    layer: last_phys,
                    start_mm: last_pos,
                    end_mm: dp.pos_mm,
                    width_mm,
                });
                builder.sol.stubs.push(OffGridStub {
                    li: last.li,
                    start_mm: last_pos,
                    end_mm: dp.pos_mm,
                });
            }
        }

        // 4. Record all traversed cells into the net's copper tree.
        for &c in path {
            if builder.tree_seen.insert((c.ix, c.iy, c.li)) {
                builder.tree_cells.push(EntryCell {
                    ix: c.ix,
                    iy: c.iy,
                    li: c.li,
                    stub_cost: 0,
                });
                builder.sol.grid_cells.push(c);
            }
        }
    }

    /// Routes one complete multi-pin net strictly on the hard clearance-blocked grid.
    fn route_single_net(
        &mut self,
        net_idx: usize,
        committed: &[Option<CommittedNet>],
    ) -> CommittedNet {
        let pin_count = self.tasks[net_idx].pins.len();
        let mut builder = NetTreeBuilder::new();
        if pin_count < 2 {
            builder.sol.fully_routed = true;
            return builder.sol;
        }

        self.prepare_obstacles(net_idx, committed);

        let pins = self.tasks[net_idx].pins.clone();
        let entries_per_pin: Vec<Vec<EntryCell>> = pins
            .iter()
            .map(|p| self.find_pin_entry_cells(net_idx, p, committed, false))
            .collect();

        // Find the shortest Euclidean pair of pins that both have legal grid entries.
        let mut best_pair: Option<(f64, usize, usize)> = None;
        for i in 0..pin_count {
            if entries_per_pin[i].is_empty() {
                continue;
            }
            for j in (i + 1)..pin_count {
                if entries_per_pin[j].is_empty() {
                    continue;
                }
                let d = dist2(pins[i].pos_mm, pins[j].pos_mm);
                let replace = match best_pair {
                    None => true,
                    Some((bd, bi, bj)) => d
                        .total_cmp(&bd)
                        .then_with(|| i.cmp(&bi))
                        .then_with(|| j.cmp(&bj))
                        .is_lt(),
                };
                if replace {
                    best_pair = Some((d, i, j));
                }
            }
        }

        for (i, ents) in entries_per_pin.iter().enumerate() {
            if ents.is_empty() {
                builder.sol.failure_reasons.push(format!(
                    "pin {}.{} on net '{}' has no legal grid entry cell",
                    pins[i].refdes, pins[i].pin_name, self.tasks[net_idx].name
                ));
            }
        }

        let Some((_, p_a, p_b)) = best_pair else {
            return builder.sol;
        };

        let mut connected = vec![false; pin_count];
        let mut tree_seeded = false;

        // Route initial seed pair (p_a -> p_b).
        if let Some((path, exp)) =
            self.find_grid_path(&entries_per_pin[p_a], &entries_per_pin[p_b], false)
        {
            builder.sol.nodes_expanded += exp;
            builder.sol.routed_connections += 1;
            connected[p_a] = true;
            connected[p_b] = true;
            tree_seeded = true;
            self.commit_path_to_net(net_idx, &path, &pins[p_a], Some(&pins[p_b]), &mut builder);
            for &(vx, vy) in &builder.sol.via_cells {
                self.obs.same_net_via[vy * self.nx + vx] = true;
            }
        } else {
            builder.sol.failure_reasons.push(format!(
                "no clearance-legal path between {}.{} and {}.{} on net '{}'",
                pins[p_a].refdes,
                pins[p_a].pin_name,
                pins[p_b].refdes,
                pins[p_b].pin_name,
                self.tasks[net_idx].name
            ));
            connected[p_a] = true;
        }

        // Grow Steiner-like tree over remaining pins in Prim's closest-first order.
        let mut tried = connected.clone();
        tried[p_b] = true;
        loop {
            let mut next_pin: Option<(f64, usize)> = None;
            for i in 0..pin_count {
                if tried[i] || entries_per_pin[i].is_empty() {
                    continue;
                }
                let min_d = (0..pin_count)
                    .filter(|&c| connected[c])
                    .map(|c| dist2(pins[i].pos_mm, pins[c].pos_mm))
                    .fold(f64::INFINITY, f64::min);
                let replace = match next_pin {
                    None => true,
                    Some((bd, bi)) => min_d.total_cmp(&bd).then_with(|| i.cmp(&bi)).is_lt(),
                };
                if replace {
                    next_pin = Some((min_d, i));
                }
            }
            let Some((_, pi)) = next_pin else {
                break;
            };
            tried[pi] = true;

            let (targets, dst_pin_opt): (&[EntryCell], Option<&NetPin>) = if tree_seeded {
                (&builder.tree_cells, None)
            } else {
                (&entries_per_pin[p_a], Some(&pins[p_a]))
            };

            if let Some((path, exp)) = self.find_grid_path(&entries_per_pin[pi], targets, false) {
                builder.sol.nodes_expanded += exp;
                builder.sol.routed_connections += 1;
                connected[pi] = true;
                tree_seeded = true;
                self.commit_path_to_net(net_idx, &path, &pins[pi], dst_pin_opt, &mut builder);
                for &(vx, vy) in &builder.sol.via_cells {
                    self.obs.same_net_via[vy * self.nx + vx] = true;
                }
            } else {
                builder.sol.failure_reasons.push(format!(
                    "no clearance-legal path from {}.{} to net '{}' tree",
                    pins[pi].refdes, pins[pi].pin_name, self.tasks[net_idx].name
                ));
            }
        }

        builder.sol.fully_routed = builder.sol.routed_connections == pin_count.saturating_sub(1);
        builder.sol
    }

    /// Runs a relaxed (foreign-trace-penetrating) search for failed net `net_idx` to identify
    /// which committed foreign nets block it, and bumps congestion history along conflicted cells.
    fn identify_blockers_and_bump_history(
        &mut self,
        net_idx: usize,
        committed: &[Option<CommittedNet>],
    ) -> Vec<usize> {
        let pin_count = self.tasks[net_idx].pins.len();
        if pin_count < 2 {
            return Vec::new();
        }
        self.prepare_obstacles(net_idx, committed);

        let pins = self.tasks[net_idx].pins.clone();
        let entries: Vec<Vec<EntryCell>> = pins
            .iter()
            .map(|p| self.find_pin_entry_cells(net_idx, p, committed, true))
            .collect();

        let Some(p0) = entries.iter().position(|e| !e.is_empty()) else {
            return Vec::new();
        };

        let mut builder = NetTreeBuilder::new();
        let mut relaxed_seeded = false;
        let mut conflict_cells: Vec<usize> = Vec::new();

        for i in 0..pin_count {
            if i == p0 || entries[i].is_empty() {
                continue;
            }
            let (targets, dst_pin_opt): (&[EntryCell], Option<&NetPin>) = if relaxed_seeded {
                (&builder.tree_cells, None)
            } else {
                (&entries[p0], Some(&pins[p0]))
            };
            if let Some((path, _)) = self.find_grid_path(&entries[i], targets, true) {
                for &c in &path {
                    let cidx = c.li * self.n_xy + c.iy * self.nx + c.ix;
                    if self.obs.trace_blocked[cidx] && !self.obs.trace_hard_blocked[cidx] {
                        conflict_cells.push(cidx);
                    }
                }
                relaxed_seeded = true;
                self.commit_path_to_net(net_idx, &path, &pins[i], dst_pin_opt, &mut builder);
            }
        }

        let relaxed_sol = builder.sol;

        // Bump PathFinder-style congestion history on conflicted cells.
        for cidx in conflict_cells {
            self.history_cost[cidx] =
                self.history_cost[cidx].saturating_add(self.costs.history_bump);
        }

        // Identify every committed foreign net whose copper collides with `relaxed_sol`.
        let cur_rules = &self.tasks[net_idx].rules;
        let r_cur_t = 0.5 * cur_rules.trace_width_mm;
        let r_cur_v = 0.5 * cur_rules.via_diameter_mm;
        let clr_cur = cur_rules.clearance_mm;

        let mut blockers = BTreeSet::new();
        for (other_idx, maybe_other) in committed.iter().enumerate() {
            let Some(other) = maybe_other else {
                continue;
            };
            if other_idx == net_idx {
                continue;
            }
            let other_rules = &self.tasks[other_idx].rules;
            let clr = clr_cur.max(other_rules.clearance_mm);
            let mut hits = false;

            'outer_t: for seg_a in &relaxed_sol.traces {
                for seg_b in &other.traces {
                    if seg_a.layer == seg_b.layer {
                        let req = 0.5 * (seg_a.width_mm + seg_b.width_mm) + clr;
                        if segment_to_segment_dist(
                            seg_a.start_mm,
                            seg_a.end_mm,
                            seg_b.start_mm,
                            seg_b.end_mm,
                        ) < req - 1e-9
                        {
                            hits = true;
                            break 'outer_t;
                        }
                    }
                }
                for via_b in &other.vias {
                    if via_b.spans_layer(seg_a.layer) {
                        let req = r_cur_t + 0.5 * via_b.diameter_mm + clr;
                        if point_to_segment_dist(via_b.position_mm, seg_a.start_mm, seg_a.end_mm)
                            < req - 1e-9
                        {
                            hits = true;
                            break 'outer_t;
                        }
                    }
                }
            }
            if !hits {
                'outer_v: for via_a in &relaxed_sol.vias {
                    let span_a = via_a.layer_span();
                    for seg_b in &other.traces {
                        if (span_a.0..=span_a.1).contains(&seg_b.layer) {
                            let req = r_cur_v + 0.5 * seg_b.width_mm + clr;
                            if point_to_segment_dist(
                                via_a.position_mm,
                                seg_b.start_mm,
                                seg_b.end_mm,
                            ) < req - 1e-9
                            {
                                hits = true;
                                break 'outer_v;
                            }
                        }
                    }
                    for via_b in &other.vias {
                        if spans_overlap(span_a, via_b.layer_span()) {
                            let req = r_cur_v + 0.5 * via_b.diameter_mm + clr;
                            if dist2(via_a.position_mm, via_b.position_mm) < req - 1e-9 {
                                hits = true;
                                break 'outer_v;
                            }
                        }
                    }
                }
            }

            if hits {
                blockers.insert(other_idx);
            }
        }

        blockers.into_iter().collect()
    }

    fn score_solution(&self, committed: &[Option<CommittedNet>]) -> (usize, usize, u64) {
        let mut routed_conns = 0usize;
        let mut routed_nets = 0usize;
        let mut total_cost_mm = 0.0_f64;
        for (i, maybe_sol) in committed.iter().enumerate() {
            let need = self.tasks[i].pins.len().saturating_sub(1);
            if need == 0 {
                routed_nets += 1;
                continue;
            }
            if let Some(s) = maybe_sol {
                routed_conns += s.routed_connections;
                if s.fully_routed {
                    routed_nets += 1;
                }
                total_cost_mm +=
                    s.trace_length_mm() + (s.vias.len() as f64) * self.config.via_cost_mm;
            }
        }
        let cost_u64 = (total_cost_mm * COST_SCALE).round().max(0.0) as u64;
        (routed_conns, routed_nets, cost_u64)
    }

    fn is_better_score(cand: (usize, usize, u64), best: (usize, usize, u64)) -> bool {
        cand.0 > best.0
            || (cand.0 == best.0 && cand.1 > best.1)
            || (cand.0 == best.0 && cand.1 == best.1 && cand.2 < best.2)
    }

    fn all_nets_routed(&self, committed: &[Option<CommittedNet>]) -> bool {
        committed.iter().enumerate().all(|(i, s)| {
            let need = self.tasks[i].pins.len().saturating_sub(1);
            need == 0 || s.as_ref().is_some_and(|c| c.fully_routed)
        })
    }

    fn run(mut self) -> RoutedBoard {
        let n_nets = self.tasks.len();

        // Deterministic initial net order: non-ground shortest HPWL first, ground last.
        let mut base_order: Vec<usize> = (0..n_nets).collect();
        base_order.sort_by(|&a, &b| {
            self.tasks[a]
                .is_ground
                .cmp(&self.tasks[b].is_ground)
                .then_with(|| self.tasks[a].hpwl_mm.total_cmp(&self.tasks[b].hpwl_mm))
                .then_with(|| self.tasks[a].pins.len().cmp(&self.tasks[b].pins.len()))
                .then_with(|| self.tasks[a].name.cmp(&self.tasks[b].name))
        });

        let mut committed: Vec<Option<CommittedNet>> = vec![None; n_nets];
        for &ni in &base_order {
            let sol = self.route_single_net(ni, &committed);
            committed[ni] = Some(sol);
        }

        let mut best_committed = committed.clone();
        let mut best_score = self.score_solution(&best_committed);
        let mut ripup_passes_used = 0usize;

        // Rip-up and reroute loop when initial pass leaves any unrouted connection.
        if !self.all_nets_routed(&committed) && self.config.max_ripup_passes > 0 {
            let targeted_limit = (self.config.max_ripup_passes * 2).div_ceil(3);
            for pass in 0..self.config.max_ripup_passes {
                if self.all_nets_routed(&best_committed) {
                    break;
                }
                ripup_passes_used = pass + 1;

                let unrouted: Vec<usize> = base_order
                    .iter()
                    .copied()
                    .filter(|&ni| {
                        let need = self.tasks[ni].pins.len().saturating_sub(1);
                        need > 0 && !committed[ni].as_ref().is_some_and(|c| c.fully_routed)
                    })
                    .collect();
                if unrouted.is_empty() {
                    break;
                }

                if pass < targeted_limit {
                    let mut any_blocker = false;
                    for &u in &unrouted {
                        if committed[u].as_ref().is_some_and(|c| c.fully_routed) {
                            continue;
                        }
                        let blockers = self.identify_blockers_and_bump_history(u, &committed);
                        if blockers.is_empty() {
                            continue;
                        }
                        any_blocker = true;

                        // Rip up `u` and its direct blockers, then route `u` first.
                        committed[u] = None;
                        for &b in &blockers {
                            committed[b] = None;
                        }
                        committed[u] = Some(self.route_single_net(u, &committed));
                        for &b in &blockers {
                            committed[b] = Some(self.route_single_net(b, &committed));
                        }
                    }

                    // Retry any remaining incomplete nets after conflicts shifted.
                    for &u in &unrouted {
                        if !committed[u].as_ref().is_some_and(|c| c.fully_routed) {
                            committed[u] = None;
                            committed[u] = Some(self.route_single_net(u, &committed));
                        }
                    }

                    let sc = self.score_solution(&committed);
                    if Self::is_better_score(sc, best_score) {
                        best_score = sc;
                        best_committed = committed.clone();
                    }
                    if !any_blocker {
                        break;
                    }
                } else {
                    // Full-order promotion fallback: route failed nets first with accumulated history.
                    for &u in &unrouted {
                        let _ = self.identify_blockers_and_bump_history(u, &committed);
                    }
                    let mut promoted: Vec<usize> = unrouted.clone();
                    for &ni in &base_order {
                        if !promoted.contains(&ni) {
                            promoted.push(ni);
                        }
                    }
                    let mut fresh: Vec<Option<CommittedNet>> = vec![None; n_nets];
                    for &ni in &promoted {
                        fresh[ni] = Some(self.route_single_net(ni, &fresh));
                    }
                    committed = fresh;
                    let sc = self.score_solution(&committed);
                    if Self::is_better_score(sc, best_score) {
                        best_score = sc;
                        best_committed = committed.clone();
                    }
                }
            }
        }

        // Assemble final deterministic RoutedBoard ordered canonically by net name.
        let mut canon_order: Vec<usize> = (0..n_nets).collect();
        canon_order.sort_by(|&a, &b| self.tasks[a].name.cmp(&self.tasks[b].name));

        let mut traces = Vec::new();
        let mut vias = Vec::new();
        let mut net_reports = Vec::with_capacity(n_nets);

        let mut routed_nets = 0usize;
        let mut unrouted_nets = 0usize;
        let mut total_connections = 0usize;
        let mut routed_connections = 0usize;
        let mut total_trace_length_mm = 0.0_f64;
        let mut total_nodes_expanded = 0usize;

        for ni in canon_order {
            let task = &self.tasks[ni];
            let pin_count = task.pins.len();
            let need = pin_count.saturating_sub(1);
            total_connections += need;

            let sol = best_committed[ni]
                .clone()
                .unwrap_or_else(CommittedNet::empty);
            let fully = need == 0 || sol.fully_routed;
            if fully {
                routed_nets += 1;
            } else {
                unrouted_nets += 1;
            }
            routed_connections += sol.routed_connections;
            let len_mm = sol.trace_length_mm();
            total_trace_length_mm += len_mm;
            total_nodes_expanded += sol.nodes_expanded;

            let seg_count = sol.traces.len();
            let via_count = sol.vias.len();
            traces.extend(sol.traces);
            vias.extend(sol.vias);

            net_reports.push(NetRoutingStatus {
                name: task.name.clone(),
                is_ground: task.is_ground,
                pin_count,
                total_connections: need,
                routed_connections: sol.routed_connections,
                fully_routed: fully,
                trace_length_mm: len_mm,
                segment_count: seg_count,
                via_count,
                nodes_expanded: sol.nodes_expanded,
                failure_reasons: sol.failure_reasons,
            });
        }

        let unrouted_connections = total_connections.saturating_sub(routed_connections);
        let completion_ratio = if total_connections == 0 {
            1.0
        } else {
            (routed_connections as f64) / (total_connections as f64)
        };

        let total_segments = traces.len();
        let total_vias = vias.len();

        RoutedBoard {
            board_name: self.board.config().name.clone(),
            pad_radius_mm: self.config.pad_radius_mm,
            traces,
            vias,
            report: RoutingReport {
                algorithm: self.config.algorithm,
                grid_pitch_mm: self.pitch,
                grid_cols: self.nx,
                grid_rows: self.ny,
                routable_layers: self.routable_layers,
                total_nets: n_nets,
                routed_nets,
                unrouted_nets,
                total_connections,
                routed_connections,
                unrouted_connections,
                completion_ratio,
                total_trace_length_mm,
                total_segments,
                total_vias,
                ripup_passes_used,
                total_nodes_expanded,
                nets: net_reports,
            },
        }
    }
}

/// Routes all active nets of `placement` on `board` using the grid-based Lee or A* router.
///
/// Guarantees:
/// - Never panics on invalid, non-finite, empty, or over-constrained input.
/// - Every emitted trace and via strictly obeys board outline, cutout, net-class width/clearance,
///   via drill/annular-ring/aspect-ratio, and `allow_via_in_pad` rules.
/// - Fully deterministic output independent of input component or net ordering.
pub fn route_board(
    board: &Board,
    placement: &Placement,
    config: &RouterConfig,
) -> Result<RoutedBoard, Vec<DfError>> {
    let mut issues = config.issues();
    issues.extend(placement.structural_issues());

    let n_cu = board.copper_layer_count();
    if n_cu == 0 {
        issues.push(DfError::invalid(
            "board.stackup",
            "board must contain at least one copper layer",
        ));
    }

    let routable_layers: Vec<usize> = if config.routable_layers.is_empty() {
        (0..n_cu).collect()
    } else {
        for (i, &layer) in config.routable_layers.iter().enumerate() {
            if layer >= n_cu {
                issues.push(DfError::invalid(
                    format!("config.routable_layers[{i}]"),
                    format!(
                        "copper layer index {layer} out of bounds for {n_cu}-copper-layer board"
                    ),
                ));
            }
        }
        let mut layers = config.routable_layers.clone();
        layers.sort_unstable();
        layers.dedup();
        layers
    };

    let mut seen_net_names = BTreeSet::new();
    for (i, net) in placement.nets.iter().enumerate() {
        let key = net.name.trim().to_ascii_lowercase();
        if !key.is_empty() && !seen_net_names.insert(key) {
            issues.push(DfError::invalid(
                format!("placement.nets[{i}].name"),
                format!("duplicate net name '{}'", net.name),
            ));
        }
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    let (bmin, bmax) = board.bounds_mm();
    let pitch = config.grid_pitch_mm;
    let span_x = (bmax[0] - bmin[0]).max(0.0);
    let span_y = (bmax[1] - bmin[1]).max(0.0);
    let nx_f = (span_x / pitch).floor() + 1.0;
    let ny_f = (span_y / pitch).floor() + 1.0;
    if !nx_f.is_finite()
        || !ny_f.is_finite()
        || nx_f < 1.0
        || ny_f < 1.0
        || nx_f > (config.max_grid_cells as f64)
        || ny_f > (config.max_grid_cells as f64)
    {
        return Err(vec![DfError::invalid(
            "config.grid_pitch_mm",
            format!(
                "grid dimensions ({nx_f:.0} x {ny_f:.0}) exceed max_grid_cells ({}); increase grid_pitch_mm",
                config.max_grid_cells
            ),
        )]);
    }
    let nx = nx_f as usize;
    let ny = ny_f as usize;
    let n_layers = routable_layers.len();
    let n_xy = nx.saturating_mul(ny);
    let total_cells = n_xy.saturating_mul(n_layers);
    if total_cells == 0 || total_cells > config.max_grid_cells {
        return Err(vec![DfError::invalid(
            "config.grid_pitch_mm",
            format!(
                "grid {nx}x{ny}x{n_layers} = {total_cells} cells exceeds max_grid_cells ({}); increase grid_pitch_mm",
                config.max_grid_cells
            ),
        )]);
    }

    let layer_dirs: Vec<LayerDirection> = if config.layer_directions.is_empty() {
        if n_layers == 1 {
            vec![LayerDirection::Any]
        } else {
            (0..n_layers)
                .map(|i| {
                    if i & 1 == 0 {
                        LayerDirection::Horizontal
                    } else {
                        LayerDirection::Vertical
                    }
                })
                .collect()
        }
    } else {
        (0..n_layers)
            .map(|i| {
                config
                    .layer_directions
                    .get(i)
                    .copied()
                    .unwrap_or(LayerDirection::Any)
            })
            .collect()
    };

    let n_dirs = if config.allow_diagonal { 9 } else { 3 };
    let start_dir = n_dirs - 1;
    let total_states = total_cells.saturating_mul(n_dirs);
    if total_states > (u32::MAX as usize - 1) {
        return Err(vec![DfError::invalid(
            "config.grid_pitch_mm",
            "state space exceeds 32-bit index limit; increase grid_pitch_mm",
        )]);
    }

    // Precompute static board edge and cutout signed-distance fields once.
    let x0 = bmin[0];
    let y0 = bmin[1];
    let mut edge_sdf = vec![0.0_f64; n_xy];
    let mut non_hole_cutout_sdf = vec![f64::INFINITY; n_xy];
    let mut hole_sdf = vec![f64::INFINITY; n_xy];

    for iy in 0..ny {
        let py = y0 + (iy as f64) * pitch;
        let row = iy * nx;
        for ix in 0..nx {
            let pt = [x0 + (ix as f64) * pitch, py];
            edge_sdf[row + ix] = board.outline().signed_inward_clearance_mm(pt);
            let mut min_nh = f64::INFINITY;
            let mut min_h = f64::INFINITY;
            for c in board.cutouts() {
                let d = c.signed_outside_clearance_mm(pt);
                match c {
                    BoardCutout::Hole { .. } => {
                        if d < min_h {
                            min_h = d;
                        }
                    }
                    BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => {
                        if d < min_nh {
                            min_nh = d;
                        }
                    }
                }
            }
            non_hole_cutout_sdf[row + ix] = min_nh;
            hole_sdf[row + ix] = min_h;
        }
    }

    // Build canonical component map, net tasks, and full pad table (including NC & excluded pins).
    let comp_map: BTreeMap<String, &PlacedComponent> = placement
        .components
        .iter()
        .map(|c| (c.refdes.trim().to_ascii_lowercase(), c))
        .collect();

    let excluded_nets: BTreeSet<String> = config
        .exclude_nets
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();

    let mut net_indices: Vec<usize> = (0..placement.nets.len()).collect();
    net_indices.sort_by(|&a, &b| placement.nets[a].name.cmp(&placement.nets[b].name));

    let mut tasks: Vec<NetTask> = Vec::new();
    // Map `(refdes_lc, pin_lc) -> (active_net_idx_opt, rules)`
    let mut pin_owner: BTreeMap<(String, String), (Option<usize>, EffectiveNetRules)> =
        BTreeMap::new();

    for idx in net_indices {
        let net = &placement.nets[idx];
        let name_lc = net.name.trim().to_ascii_lowercase();
        let eff = board.effective_rules_for_net(&net.name);
        let is_excluded =
            (config.exclude_ground && net.is_ground) || excluded_nets.contains(&name_lc);

        let mut net_pins = Vec::new();
        let mut seen_terms = BTreeSet::new();
        for (refdes, pin_name) in &net.pins {
            let r_lc = refdes.trim().to_ascii_lowercase();
            let Some(&comp) = comp_map.get(&r_lc) else {
                continue;
            };
            let p_lc = pin_name.trim().to_ascii_lowercase();
            let key = (comp.refdes.trim().to_ascii_lowercase(), p_lc);
            if !seen_terms.insert(key.clone()) {
                continue;
            }
            let pos = comp.pin_world_position_mm(pin_name);
            if !is_finite_pt(pos) {
                continue;
            }
            let phys_layer = component_copper_layer(comp.side, n_cu);
            net_pins.push(NetPin {
                refdes: comp.refdes.clone(),
                pin_name: pin_name.clone(),
                pos_mm: pos,
                phys_layer,
            });
        }
        net_pins.sort_by(|a, b| {
            a.refdes
                .cmp(&b.refdes)
                .then_with(|| a.pin_name.cmp(&b.pin_name))
        });

        let active_idx = if is_excluded {
            None
        } else {
            let ti = tasks.len();
            let hpwl_mm = if net_pins.len() < 2 {
                0.0
            } else {
                let mut mnx = f64::INFINITY;
                let mut mxx = f64::NEG_INFINITY;
                let mut mny = f64::INFINITY;
                let mut mxy = f64::NEG_INFINITY;
                for p in &net_pins {
                    mnx = mnx.min(p.pos_mm[0]);
                    mxx = mxx.max(p.pos_mm[0]);
                    mny = mny.min(p.pos_mm[1]);
                    mxy = mxy.max(p.pos_mm[1]);
                }
                (mxx - mnx) + (mxy - mny)
            };
            tasks.push(NetTask {
                name: net.name.clone(),
                is_ground: net.is_ground,
                rules: eff.clone(),
                pins: net_pins.clone(),
                hpwl_mm,
            });
            Some(ti)
        };

        for p in &net_pins {
            let key = (
                p.refdes.trim().to_ascii_lowercase(),
                p.pin_name.trim().to_ascii_lowercase(),
            );
            pin_owner.insert(key, (active_idx, eff.clone()));
        }
    }

    // Collect every physical pad on the board (including unconnected pins and synthesized pins).
    let mut pads: Vec<PadInfo> = Vec::new();
    let mut recorded_pads: BTreeSet<(String, String)> = BTreeSet::new();
    let mut comps_sorted: Vec<&PlacedComponent> = placement.components.iter().collect();
    comps_sorted.sort_by(|a, b| a.refdes.cmp(&b.refdes));

    for comp in comps_sorted {
        let phys_layer = component_copper_layer(comp.side, n_cu);
        let r_lc = comp.refdes.trim().to_ascii_lowercase();
        for pin in &comp.footprint.pins {
            let key = (r_lc.clone(), pin.name.trim().to_ascii_lowercase());
            recorded_pads.insert(key.clone());
            let pos = comp.local_to_world_mm(pin.offset_mm);
            if !is_finite_pt(pos) {
                continue;
            }
            let (active_net, block_radius_mm, clearance_mm) =
                if let Some((act, eff)) = pin_owner.get(&key) {
                    (
                        *act,
                        config.pad_radius_mm.max(0.5 * eff.trace_width_mm),
                        eff.clearance_mm,
                    )
                } else {
                    (
                        None,
                        config.pad_radius_mm,
                        board.design_rules().min_clearance_mm,
                    )
                };
            pads.push(PadInfo {
                pos_mm: pos,
                phys_layer,
                active_net,
                block_radius_mm,
                pad_radius_mm: config.pad_radius_mm,
                clearance_mm,
            });
        }
    }

    // Synthesize pads for any net terminal whose pin name was absent from `footprint.pins`.
    for (ti, task) in tasks.iter().enumerate() {
        for p in &task.pins {
            let key = (
                p.refdes.trim().to_ascii_lowercase(),
                p.pin_name.trim().to_ascii_lowercase(),
            );
            if recorded_pads.insert(key) {
                pads.push(PadInfo {
                    pos_mm: p.pos_mm,
                    phys_layer: p.phys_layer,
                    active_net: Some(ti),
                    block_radius_mm: config.pad_radius_mm.max(0.5 * task.rules.trace_width_mm),
                    pad_radius_mm: config.pad_radius_mm,
                    clearance_mm: task.rules.clearance_mm,
                });
            }
        }
    }

    let step_len_max = if config.allow_diagonal {
        SQRT_2 * pitch
    } else {
        pitch
    };
    let diag_trace_pad = if config.allow_diagonal {
        (1.0 - FRAC_1_SQRT_2) * pitch
    } else {
        0.0
    };
    let outline_is_convex = matches!(board.outline(), BoardOutline::Rectangle { .. });
    let vias_enabled = config.allow_vias && n_layers >= 2;

    let engine = RouterEngine {
        board,
        config,
        x0,
        y0,
        pitch,
        nx,
        ny,
        n_xy,
        n_cu,
        routable_layers,
        layer_dirs,
        n_dirs,
        start_dir,
        vias_enabled,
        step_len_max,
        diag_trace_pad,
        outline_is_convex,
        edge_sdf,
        non_hole_cutout_sdf,
        hole_sdf,
        pads,
        tasks,
        costs: SearchCosts::from_config(config),
        history_cost: vec![0; total_cells],
        ws: SearchWorkspace::new(total_states, total_cells),
        obs: ObstacleBuffers::new(total_cells, n_xy),
    };

    Ok(engine.run())
}

// ---------------------------------------------------------------------------
// Independent continuous geometric + electrical verification
// ---------------------------------------------------------------------------

struct DisjointSet {
    parent: Vec<usize>,
}

impl DisjointSet {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

struct VerifyPad {
    pos_mm: [f64; 2],
    layer: usize,
    net_lc: Option<String>,
    clearance_mm: f64,
}

fn verify_routed_board(
    routed: &RoutedBoard,
    board: &Board,
    placement: &Placement,
) -> Vec<RoutingViolation> {
    let mut out = Vec::new();
    let n_cu = board.copper_layer_count();
    let rules = board.design_rules();
    let hole_base = rules.edge_clearance_mm.max(rules.min_hole_to_copper_mm);
    let pad_r = if routed.pad_radius_mm.is_finite() && routed.pad_radius_mm >= 0.0 {
        routed.pad_radius_mm
    } else {
        out.push(RoutingViolation {
            kind: RoutingViolationKind::InvalidGeometry,
            net: String::new(),
            other_net: None,
            layer: None,
            position_mm: [0.0, 0.0],
            actual_mm: routed.pad_radius_mm,
            required_mm: 0.0,
            message: format!("invalid pad_radius_mm ({})", routed.pad_radius_mm),
        });
        0.0
    };

    // Cache effective rules per net name (case-insensitive).
    let mut rule_cache: BTreeMap<String, EffectiveNetRules> = BTreeMap::new();
    let mut rules_for = |net: &str| -> EffectiveNetRules {
        let key = net.trim().to_ascii_lowercase();
        rule_cache
            .entry(key)
            .or_insert_with(|| board.effective_rules_for_net(net))
            .clone()
    };

    // 1. Validate individual trace segments against rules, outline, and cutouts.
    let mut trace_valid = vec![true; routed.traces.len()];
    let mut trace_clr = vec![0.0_f64; routed.traces.len()];
    for (i, seg) in routed.traces.iter().enumerate() {
        if !is_finite_pt(seg.start_mm)
            || !is_finite_pt(seg.end_mm)
            || !seg.width_mm.is_finite()
            || seg.width_mm <= 0.0
            || seg.layer >= n_cu
        {
            trace_valid[i] = false;
            out.push(RoutingViolation {
                kind: RoutingViolationKind::InvalidGeometry,
                net: seg.net.clone(),
                other_net: None,
                layer: Some(seg.layer),
                position_mm: seg.start_mm,
                actual_mm: seg.width_mm,
                required_mm: rules.min_trace_width_mm,
                message: format!(
                    "trace[{i}] on net '{}' has non-finite geometry or invalid layer {}",
                    seg.net, seg.layer
                ),
            });
            continue;
        }
        let eff = rules_for(&seg.net);
        trace_clr[i] = eff.clearance_mm;

        for rv in board.check_trace(seg.width_mm, eff.clearance_mm, &seg.net) {
            if rv.kind == RuleKind::TraceWidth {
                out.push(RoutingViolation {
                    kind: RoutingViolationKind::TraceWidth,
                    net: seg.net.clone(),
                    other_net: None,
                    layer: Some(seg.layer),
                    position_mm: seg.start_mm,
                    actual_mm: rv.actual_mm,
                    required_mm: rv.required_mm,
                    message: rv.message,
                });
            }
        }

        let r_t = 0.5 * seg.width_mm;
        let edge_clr =
            segment_outline_clearance_mm(board.outline(), seg.start_mm, seg.end_mm) - r_t;
        if edge_clr < rules.edge_clearance_mm - 1e-9 {
            out.push(RoutingViolation {
                kind: RoutingViolationKind::EdgeClearance,
                net: seg.net.clone(),
                other_net: None,
                layer: Some(seg.layer),
                position_mm: seg.start_mm,
                actual_mm: edge_clr,
                required_mm: rules.edge_clearance_mm,
                message: format!(
                    "net '{}' trace on layer {} edge clearance {edge_clr:.4} mm < {:.4} mm",
                    seg.net, seg.layer, rules.edge_clearance_mm
                ),
            });
        }

        for (ci, cutout) in board.cutouts().iter().enumerate() {
            let req = match cutout {
                BoardCutout::Hole { .. } => hole_base,
                BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => rules.edge_clearance_mm,
            };
            let cut_clr = segment_cutout_clearance_mm(cutout, seg.start_mm, seg.end_mm) - r_t;
            if cut_clr < req - 1e-9 {
                out.push(RoutingViolation {
                    kind: RoutingViolationKind::CutoutClearance,
                    net: seg.net.clone(),
                    other_net: None,
                    layer: Some(seg.layer),
                    position_mm: seg.start_mm,
                    actual_mm: cut_clr,
                    required_mm: req,
                    message: format!(
                        "net '{}' trace on layer {} clearance to cutouts[{ci}] is {cut_clr:.4} mm < {req:.4} mm",
                        seg.net, seg.layer
                    ),
                });
            }
        }
    }

    // 2. Validate individual vias against via rules, outline, and cutouts.
    let mut via_valid = vec![true; routed.vias.len()];
    let mut via_clr = vec![0.0_f64; routed.vias.len()];
    for (i, via) in routed.vias.iter().enumerate() {
        if !is_finite_pt(via.position_mm)
            || !via.drill_mm.is_finite()
            || !via.diameter_mm.is_finite()
            || via.from_layer >= n_cu
            || via.to_layer >= n_cu
        {
            via_valid[i] = false;
            out.push(RoutingViolation {
                kind: RoutingViolationKind::InvalidGeometry,
                net: via.net.clone(),
                other_net: None,
                layer: Some(via.from_layer),
                position_mm: via.position_mm,
                actual_mm: via.diameter_mm,
                required_mm: rules.via.min_diameter_mm,
                message: format!(
                    "via[{i}] on net '{}' has invalid geometry or layer",
                    via.net
                ),
            });
            continue;
        }
        let eff = rules_for(&via.net);
        via_clr[i] = eff.clearance_mm;

        for rv in board.check_via(
            via.drill_mm,
            via.diameter_mm,
            via.from_layer,
            via.to_layer,
            &via.net,
        ) {
            out.push(RoutingViolation {
                kind: RoutingViolationKind::ViaRule,
                net: via.net.clone(),
                other_net: None,
                layer: Some(via.from_layer),
                position_mm: via.position_mm,
                actual_mm: rv.actual_mm,
                required_mm: rv.required_mm,
                message: rv.message,
            });
        }

        let r_v = 0.5 * via.diameter_mm;
        let edge_clr = board.outline().signed_inward_clearance_mm(via.position_mm) - r_v;
        if edge_clr < rules.edge_clearance_mm - 1e-9 {
            out.push(RoutingViolation {
                kind: RoutingViolationKind::EdgeClearance,
                net: via.net.clone(),
                other_net: None,
                layer: Some(via.from_layer),
                position_mm: via.position_mm,
                actual_mm: edge_clr,
                required_mm: rules.edge_clearance_mm,
                message: format!(
                    "net '{}' via edge clearance {edge_clr:.4} mm < {:.4} mm",
                    via.net, rules.edge_clearance_mm
                ),
            });
        }
        for (ci, cutout) in board.cutouts().iter().enumerate() {
            let req = match cutout {
                BoardCutout::Hole { .. } => hole_base,
                BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => rules.edge_clearance_mm,
            };
            let cut_clr = cutout.signed_outside_clearance_mm(via.position_mm) - r_v;
            if cut_clr < req - 1e-9 {
                out.push(RoutingViolation {
                    kind: RoutingViolationKind::CutoutClearance,
                    net: via.net.clone(),
                    other_net: None,
                    layer: Some(via.from_layer),
                    position_mm: via.position_mm,
                    actual_mm: cut_clr,
                    required_mm: req,
                    message: format!(
                        "net '{}' via clearance to cutouts[{ci}] is {cut_clr:.4} mm < {req:.4} mm",
                        via.net
                    ),
                });
            }
        }
    }

    // 3. Pairwise copper clearance & short checks: Trace-Trace, Trace-Via, Via-Via.
    for i in 0..routed.traces.len() {
        if !trace_valid[i] {
            continue;
        }
        let a = &routed.traces[i];
        for j in (i + 1)..routed.traces.len() {
            if !trace_valid[j] {
                continue;
            }
            let b = &routed.traces[j];
            if a.layer != b.layer || a.net.eq_ignore_ascii_case(&b.net) {
                continue;
            }
            let req = trace_clr[i].max(trace_clr[j]);
            let gap = segment_to_segment_dist(a.start_mm, a.end_mm, b.start_mm, b.end_mm)
                - 0.5 * (a.width_mm + b.width_mm);
            if gap < req - 1e-9 {
                let kind = if gap <= 1e-9 {
                    RoutingViolationKind::ShortCircuit
                } else {
                    RoutingViolationKind::TraceClearance
                };
                out.push(RoutingViolation {
                    kind,
                    net: a.net.clone(),
                    other_net: Some(b.net.clone()),
                    layer: Some(a.layer),
                    position_mm: a.start_mm,
                    actual_mm: gap,
                    required_mm: req,
                    message: format!(
                        "traces on net '{}' and '{}' (layer {}) gap {gap:.4} mm < required {req:.4} mm",
                        a.net, b.net, a.layer
                    ),
                });
            }
        }

        for (vi, via) in routed.vias.iter().enumerate() {
            if !via_valid[vi] || !via.spans_layer(a.layer) || a.net.eq_ignore_ascii_case(&via.net) {
                continue;
            }
            let req = trace_clr[i].max(via_clr[vi]);
            let gap = point_to_segment_dist(via.position_mm, a.start_mm, a.end_mm)
                - 0.5 * (a.width_mm + via.diameter_mm);
            if gap < req - 1e-9 {
                let kind = if gap <= 1e-9 {
                    RoutingViolationKind::ShortCircuit
                } else {
                    RoutingViolationKind::TraceClearance
                };
                out.push(RoutingViolation {
                    kind,
                    net: a.net.clone(),
                    other_net: Some(via.net.clone()),
                    layer: Some(a.layer),
                    position_mm: via.position_mm,
                    actual_mm: gap,
                    required_mm: req,
                    message: format!(
                        "trace '{}' and via '{}' (layer {}) gap {gap:.4} mm < required {req:.4} mm",
                        a.net, via.net, a.layer
                    ),
                });
            }
        }
    }

    for i in 0..routed.vias.len() {
        if !via_valid[i] {
            continue;
        }
        let a = &routed.vias[i];
        let sa = a.layer_span();
        for j in (i + 1)..routed.vias.len() {
            if !via_valid[j] {
                continue;
            }
            let b = &routed.vias[j];
            if a.net.eq_ignore_ascii_case(&b.net) || !spans_overlap(sa, b.layer_span()) {
                continue;
            }
            let req = via_clr[i].max(via_clr[j]);
            let gap = dist2(a.position_mm, b.position_mm) - 0.5 * (a.diameter_mm + b.diameter_mm);
            if gap < req - 1e-9 {
                let kind = if gap <= 1e-9 {
                    RoutingViolationKind::ShortCircuit
                } else {
                    RoutingViolationKind::TraceClearance
                };
                out.push(RoutingViolation {
                    kind,
                    net: a.net.clone(),
                    other_net: Some(b.net.clone()),
                    layer: Some(a.from_layer),
                    position_mm: a.position_mm,
                    actual_mm: gap,
                    required_mm: req,
                    message: format!(
                        "vias '{}' and '{}' gap {gap:.4} mm < required {req:.4} mm",
                        a.net, b.net
                    ),
                });
            }
        }
    }

    // 4. Trace-Pad and Via-Pad clearances (plus allow_via_in_pad check).
    let comp_map: BTreeMap<String, &PlacedComponent> = placement
        .components
        .iter()
        .map(|c| (c.refdes.trim().to_ascii_lowercase(), c))
        .collect();
    let mut pin_net_map: BTreeMap<(String, String), (String, f64)> = BTreeMap::new();
    for net in &placement.nets {
        let n_lc = net.name.trim().to_ascii_lowercase();
        let clr = rules_for(&net.name).clearance_mm;
        for (refdes, pin) in &net.pins {
            let key = (
                refdes.trim().to_ascii_lowercase(),
                pin.trim().to_ascii_lowercase(),
            );
            pin_net_map.insert(key, (n_lc.clone(), clr));
        }
    }

    let mut verify_pads: Vec<VerifyPad> = Vec::new();
    let mut seen_pads = BTreeSet::new();
    for comp in &placement.components {
        let layer = component_copper_layer(comp.side, n_cu);
        let r_lc = comp.refdes.trim().to_ascii_lowercase();
        for pin in &comp.footprint.pins {
            let key = (r_lc.clone(), pin.name.trim().to_ascii_lowercase());
            seen_pads.insert(key.clone());
            let pos = comp.local_to_world_mm(pin.offset_mm);
            if !is_finite_pt(pos) {
                continue;
            }
            let (net_lc, clearance_mm) = match pin_net_map.get(&key) {
                Some((n, c)) => (Some(n.clone()), *c),
                None => (None, rules.min_clearance_mm),
            };
            verify_pads.push(VerifyPad {
                pos_mm: pos,
                layer,
                net_lc,
                clearance_mm,
            });
        }
    }
    for net in &placement.nets {
        let n_lc = net.name.trim().to_ascii_lowercase();
        let clr = rules_for(&net.name).clearance_mm;
        for (refdes, pin) in &net.pins {
            let r_lc = refdes.trim().to_ascii_lowercase();
            let key = (r_lc.clone(), pin.trim().to_ascii_lowercase());
            if !seen_pads.insert(key) {
                continue;
            }
            if let Some(&comp) = comp_map.get(&r_lc) {
                let pos = comp.pin_world_position_mm(pin);
                if is_finite_pt(pos) {
                    verify_pads.push(VerifyPad {
                        pos_mm: pos,
                        layer: component_copper_layer(comp.side, n_cu),
                        net_lc: Some(n_lc.clone()),
                        clearance_mm: clr,
                    });
                }
            }
        }
    }

    for pad in &verify_pads {
        for (ti, seg) in routed.traces.iter().enumerate() {
            if !trace_valid[ti] || seg.layer != pad.layer {
                continue;
            }
            if pad
                .net_lc
                .as_deref()
                .is_some_and(|n| seg.net.trim().eq_ignore_ascii_case(n))
            {
                continue;
            }
            let req = trace_clr[ti].max(pad.clearance_mm);
            let gap = point_to_segment_dist(pad.pos_mm, seg.start_mm, seg.end_mm)
                - (0.5 * seg.width_mm + pad_r);
            if gap < req - 1e-9 {
                let kind = if gap <= 1e-9 {
                    RoutingViolationKind::ShortCircuit
                } else {
                    RoutingViolationKind::TraceClearance
                };
                out.push(RoutingViolation {
                    kind,
                    net: seg.net.clone(),
                    other_net: pad.net_lc.clone(),
                    layer: Some(seg.layer),
                    position_mm: pad.pos_mm,
                    actual_mm: gap,
                    required_mm: req,
                    message: format!(
                        "trace '{}' to pad clearance on layer {} is {gap:.4} mm < required {req:.4} mm",
                        seg.net, seg.layer
                    ),
                });
            }
        }

        for (vi, via) in routed.vias.iter().enumerate() {
            if !via_valid[vi] || !via.spans_layer(pad.layer) {
                continue;
            }
            let same_net = pad
                .net_lc
                .as_deref()
                .is_some_and(|n| via.net.trim().eq_ignore_ascii_case(n));
            let gap = dist2(via.position_mm, pad.pos_mm) - (0.5 * via.diameter_mm + pad_r);
            if same_net {
                if !rules.via.allow_via_in_pad && gap < -1e-9 {
                    out.push(RoutingViolation {
                        kind: RoutingViolationKind::ViaInPad,
                        net: via.net.clone(),
                        other_net: None,
                        layer: Some(pad.layer),
                        position_mm: via.position_mm,
                        actual_mm: gap,
                        required_mm: 0.0,
                        message: format!(
                            "via on net '{}' overlaps same-net pad (allow_via_in_pad = false)",
                            via.net
                        ),
                    });
                }
            } else {
                let req = via_clr[vi].max(pad.clearance_mm);
                if gap < req - 1e-9 {
                    let kind = if gap <= 1e-9 {
                        RoutingViolationKind::ShortCircuit
                    } else {
                        RoutingViolationKind::TraceClearance
                    };
                    out.push(RoutingViolation {
                        kind,
                        net: via.net.clone(),
                        other_net: pad.net_lc.clone(),
                        layer: Some(pad.layer),
                        position_mm: via.position_mm,
                        actual_mm: gap,
                        required_mm: req,
                        message: format!(
                            "via '{}' to foreign pad clearance is {gap:.4} mm < required {req:.4} mm",
                            via.net
                        ),
                    });
                }
            }
        }
    }

    // 5. True electrical continuity check via Disjoint-Set over pins, traces, and vias per net.
    let touch_tol = 1e-5;
    for net_status in &routed.report.nets {
        let Some(pnet) = placement
            .nets
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(&net_status.name))
        else {
            continue;
        };
        let mut net_pins: Vec<([f64; 2], usize)> = Vec::new();
        let mut seen = BTreeSet::new();
        for (refdes, pin) in &pnet.pins {
            let r_lc = refdes.trim().to_ascii_lowercase();
            let Some(&comp) = comp_map.get(&r_lc) else {
                continue;
            };
            let key = (r_lc, pin.trim().to_ascii_lowercase());
            if !seen.insert(key) {
                continue;
            }
            let pos = comp.pin_world_position_mm(pin);
            if is_finite_pt(pos) {
                net_pins.push((pos, component_copper_layer(comp.side, n_cu)));
            }
        }
        if net_pins.len() < 2 {
            continue;
        }

        let net_traces: Vec<&TraceSegment> = routed
            .traces
            .iter()
            .enumerate()
            .filter(|&(i, t)| trace_valid[i] && t.net.eq_ignore_ascii_case(&net_status.name))
            .map(|(_, t)| t)
            .collect();
        let net_vias: Vec<&Via> = routed
            .vias
            .iter()
            .enumerate()
            .filter(|&(i, v)| via_valid[i] && v.net.eq_ignore_ascii_case(&net_status.name))
            .map(|(_, v)| v)
            .collect();

        let n_p = net_pins.len();
        let n_t = net_traces.len();
        let n_v = net_vias.len();
        let mut dsu = DisjointSet::new(n_p + n_t + n_v);

        for (pi, &(ppos, player)) in net_pins.iter().enumerate() {
            for (pj, &(qpos, qlayer)) in net_pins.iter().enumerate().skip(pi + 1) {
                if player == qlayer && dist2(ppos, qpos) <= touch_tol {
                    dsu.union(pi, pj);
                }
            }
            for (ti, seg) in net_traces.iter().enumerate() {
                if seg.layer == player
                    && point_to_segment_dist(ppos, seg.start_mm, seg.end_mm) <= touch_tol
                {
                    dsu.union(pi, n_p + ti);
                }
            }
            for (vi, via) in net_vias.iter().enumerate() {
                if via.spans_layer(player) && dist2(ppos, via.position_mm) <= touch_tol {
                    dsu.union(pi, n_p + n_t + vi);
                }
            }
        }

        for (ti, a) in net_traces.iter().enumerate() {
            for (tj, b) in net_traces.iter().enumerate().skip(ti + 1) {
                if a.layer == b.layer
                    && segment_to_segment_dist(a.start_mm, a.end_mm, b.start_mm, b.end_mm)
                        <= touch_tol
                {
                    dsu.union(n_p + ti, n_p + tj);
                }
            }
            for (vi, via) in net_vias.iter().enumerate() {
                if via.spans_layer(a.layer)
                    && point_to_segment_dist(via.position_mm, a.start_mm, a.end_mm) <= touch_tol
                {
                    dsu.union(n_p + ti, n_p + n_t + vi);
                }
            }
        }

        for (vi, a) in net_vias.iter().enumerate() {
            for (vj, b) in net_vias.iter().enumerate().skip(vi + 1) {
                if spans_overlap(a.layer_span(), b.layer_span())
                    && dist2(a.position_mm, b.position_mm) <= touch_tol
                {
                    dsu.union(n_p + n_t + vi, n_p + n_t + vj);
                }
            }
        }

        let root0 = dsu.find(0);
        let disconnected: Vec<usize> = (1..n_p).filter(|&pi| dsu.find(pi) != root0).collect();
        if !disconnected.is_empty() {
            out.push(RoutingViolation {
                kind: RoutingViolationKind::UnconnectedNet,
                net: net_status.name.clone(),
                other_net: None,
                layer: None,
                position_mm: net_pins[disconnected[0]].0,
                actual_mm: (n_p - disconnected.len()) as f64,
                required_mm: n_p as f64,
                message: format!(
                    "net '{}' is not electrically connected ({} of {} pins disconnected from pin 0)",
                    net_status.name,
                    disconnected.len(),
                    n_p
                ),
            });
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Ready-to-use small 2-layer routing benchmark preset
// ---------------------------------------------------------------------------

/// Builds a compact 24 x 18 mm 2-layer FR-4 benchmark board and placement (7 components
/// spanning both top and bottom sides, 1 mounting hole cutout, 6 nets / 11 connections
/// with mandatory crossings and multi-pin ground) designed for 100% 2-layer routing tests.
pub fn small_2layer_crossing_benchmark() -> Result<(Board, Placement), Vec<DfError>> {
    let board = Board::new(PcbBoardConfig {
        name: "Small 2-Layer Crossing Benchmark".to_string(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 24.0,
            height_mm: 18.0,
            corner_radius_mm: 1.0,
        },
        cutouts: vec![BoardCutout::Hole {
            id: "MH1".to_string(),
            center_mm: [12.0, 15.0],
            diameter_mm: 2.4,
            plated: false,
        }],
        design_rules: standard_design_rules(),
    })?;

    let hdr_2p = ComponentFootprint {
        package: "HDR-2P".to_string(),
        width_mm: 3.6,
        height_mm: 2.6,
        pins: vec![
            PinOffset {
                name: "1".to_string(),
                offset_mm: [-1.27, 0.0],
            },
            PinOffset {
                name: "2".to_string(),
                offset_mm: [1.27, 0.0],
            },
        ],
    };

    let components = vec![
        PlacedComponent {
            refdes: "J_IN".to_string(),
            position_mm: [3.0, 9.0],
            rotation_deg: 90.0,
            side: BoardSide::Top,
            locked: true,
            footprint: hdr_2p.clone(),
        },
        PlacedComponent {
            refdes: "R1".to_string(),
            position_mm: [7.5, 11.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "R2".to_string(),
            position_mm: [7.5, 7.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "U1".to_string(),
            position_mm: [13.5, 8.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_soic8(),
        },
        PlacedComponent {
            refdes: "C1".to_string(),
            position_mm: [13.5, 3.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "R3".to_string(),
            position_mm: [19.0, 9.0],
            rotation_deg: 90.0,
            side: BoardSide::Bottom,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "J_OUT".to_string(),
            position_mm: [21.5, 9.0],
            rotation_deg: 90.0,
            side: BoardSide::Top,
            locked: true,
            footprint: hdr_2p,
        },
    ];

    let nets = vec![
        PlacementNet {
            name: "IN_P".to_string(),
            is_ground: false,
            weight: 1.0,
            pins: vec![
                ("J_IN".to_string(), "1".to_string()),
                ("R1".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "IN_N".to_string(),
            is_ground: false,
            weight: 1.0,
            pins: vec![
                ("J_IN".to_string(), "2".to_string()),
                ("R2".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "AMP_IN_P".to_string(),
            is_ground: false,
            weight: 1.5,
            pins: vec![
                ("R1".to_string(), "2".to_string()),
                ("U1".to_string(), "3".to_string()),
            ],
        },
        PlacementNet {
            name: "AMP_IN_N".to_string(),
            is_ground: false,
            weight: 1.5,
            pins: vec![
                ("R2".to_string(), "2".to_string()),
                ("U1".to_string(), "2".to_string()),
                ("C1".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "SIG_OUT".to_string(),
            is_ground: false,
            weight: 1.5,
            pins: vec![
                ("U1".to_string(), "7".to_string()),
                ("R3".to_string(), "1".to_string()),
                ("J_OUT".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "GND".to_string(),
            is_ground: true,
            weight: 1.0,
            pins: vec![
                ("U1".to_string(), "4".to_string()),
                ("U1".to_string(), "5".to_string()),
                ("C1".to_string(), "2".to_string()),
                ("R3".to_string(), "2".to_string()),
                ("J_OUT".to_string(), "2".to_string()),
            ],
        },
    ];

    let placement = Placement::new(components, nets)?;
    Ok((board, placement))
}
