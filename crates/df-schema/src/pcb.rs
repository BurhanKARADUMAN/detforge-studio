//! Optional `pcb` board-definition block of a project: layer stackup, board outline,
//! internal cutouts/mounting holes, and manufacturing/routing design rules (trace width,
//! clearance, via geometry, net classes).
//!
//! All lengths are in millimetres (`mm`), areas in `mm^2`, conductivity in `S/m`, and voltage in `V`.
//! Stackup layers are ordered **top-to-bottom** (index `0` is the topmost outer layer).

use df_core::{join_errors, DfError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

/// Schema version tag for standalone `.dfpcb.json` board files.
pub const PCB_BOARD_SCHEMA_VERSION: &str = "detforge.studio.pcb-board/v1";

/// Maximum physical board span accepted by schema validation `[mm]`.
pub const MAX_BOARD_EXTENT_MM: f64 = 2000.0;

/// Maximum vertex count allowed in a single polygon outline or cutout.
pub const MAX_POLYGON_VERTICES: usize = 10_000;

/// Physical material category of one layer in the PCB stackup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayerKind {
    Copper,
    Dielectric,
    SolderMask,
    Silkscreen,
}

/// Electrical routing role of a copper layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CopperRole {
    #[default]
    Signal,
    Plane,
    Mixed,
}

/// One physical layer in a top-to-bottom PCB stackup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StackupLayer {
    /// Unique layer identifier (e.g. `"F.Cu"`, `"Core"`, `"B.Cu"`, `"F.Mask"`).
    pub name: String,
    pub kind: LayerKind,
    /// Physical thickness `[mm]` (`0 < thickness_mm <= 20.0`).
    pub thickness_mm: f64,
    /// Material description (e.g. `"Cu"`, `"FR-4"`, `"Rogers RO4350B"`, `"LPI Solder Mask"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub material: String,
    /// Relative permittivity `ε_r` (`1.0..=100.0`; required for dielectric layers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epsilon_r: Option<f64>,
    /// Dielectric loss tangent `tan δ` (`0.0 <= tan_delta < 1.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_tangent: Option<f64>,
    /// Bulk conductivity `[S/m]` for copper layers (default annealed copper `5.8e7 S/m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conductivity_s_m: Option<f64>,
    /// Copper routing role (`signal`, `plane`, `mixed`); only valid when `kind == Copper`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<CopperRole>,
}

fn default_surface_finish() -> String {
    "ENIG".to_string()
}

fn is_default_surface_finish(s: &str) -> bool {
    s == "ENIG"
}

/// Top-to-bottom PCB layer stackup definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StackupConfig {
    /// Ordered from topmost layer (`layers[0]`) to bottommost layer (`layers[last]`).
    pub layers: Vec<StackupLayer>,
    /// Optional nominal target board thickness `[mm]` checked against summed layer thickness
    /// within IPC-A-600 Class 2 tolerance (`max(10%, 0.10 mm)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_thickness_mm: Option<f64>,
    /// Pad surface finish (default `"ENIG"`, e.g. `"HASL-LF"`, `"OSP"`, `"Immersion Silver"`).
    #[serde(
        default = "default_surface_finish",
        skip_serializing_if = "is_default_surface_finish"
    )]
    pub surface_finish: String,
}

impl StackupConfig {
    /// Sum of all layer thicknesses `[mm]` (returns `0.0` if empty; non-finite entries skipped).
    pub fn total_thickness_mm(&self) -> f64 {
        self.layers
            .iter()
            .filter(|l| l.thickness_mm.is_finite() && l.thickness_mm > 0.0)
            .map(|l| l.thickness_mm)
            .sum()
    }

    /// Number of copper layers in the stackup.
    pub fn copper_layer_count(&self) -> usize {
        self.layers
            .iter()
            .filter(|l| l.kind == LayerKind::Copper)
            .count()
    }
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Outer mechanical contour of the board in 2D board coordinates `[mm]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum BoardOutline {
    /// Axis-aligned rectangle `[origin_mm[0], origin_mm[0] + width_mm] x [origin_mm[1], origin_mm[1] + height_mm]`
    /// with optional uniform corner fillet radius `corner_radius_mm`.
    Rectangle {
        #[serde(default)]
        origin_mm: [f64; 2],
        width_mm: f64,
        height_mm: f64,
        /// Corner fillet radius `[mm]` (`0 <= corner_radius_mm <= min(width_mm, height_mm) / 2`).
        #[serde(default, skip_serializing_if = "is_zero")]
        corner_radius_mm: f64,
    },
    /// Simple closed polygon (closure edge from last vertex to first vertex is implicit).
    Polygon { points_mm: Vec<[f64; 2]> },
}

/// Internal mechanical cutout or mounting hole inside the board outline `[mm]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum BoardCutout {
    /// Circular mounting or alignment hole (NPTH when `plated == false`, PTH when `true`).
    Hole {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
        center_mm: [f64; 2],
        diameter_mm: f64,
        #[serde(default)]
        plated: bool,
    },
    /// Rectangular internal slot or optical/isolation aperture.
    Slot {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
        origin_mm: [f64; 2],
        width_mm: f64,
        height_mm: f64,
    },
    /// Simple closed polygonal cutout.
    Polygon {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
        points_mm: Vec<[f64; 2]>,
    },
}

fn default_min_via_drill_mm() -> f64 {
    0.30
}
fn default_via_drill_mm() -> f64 {
    0.30
}
fn default_min_annular_ring_mm() -> f64 {
    0.125
}
fn default_min_via_diameter_mm() -> f64 {
    0.60
}
fn default_via_diameter_mm() -> f64 {
    0.60
}
fn default_max_aspect_ratio() -> f64 {
    8.0
}

/// Via manufacturability and default geometry rules `[mm]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViaRules {
    /// Minimum finished drill diameter `[mm]` (default `0.30`).
    #[serde(default = "default_min_via_drill_mm")]
    pub min_drill_mm: f64,
    /// Default finished drill diameter `[mm]` (default `0.30`, `>= min_drill_mm`).
    #[serde(default = "default_via_drill_mm")]
    pub default_drill_mm: f64,
    /// Minimum annular copper ring `(diameter - drill) / 2` `[mm]` (default `0.125`).
    #[serde(default = "default_min_annular_ring_mm")]
    pub min_annular_ring_mm: f64,
    /// Minimum via pad outer diameter `[mm]` (default `0.60`).
    #[serde(default = "default_min_via_diameter_mm")]
    pub min_diameter_mm: f64,
    /// Default via pad outer diameter `[mm]` (default `0.60`).
    #[serde(default = "default_via_diameter_mm")]
    pub default_diameter_mm: f64,
    /// Maximum drill aspect ratio `board_thickness_mm / min_drill_mm` (default `8.0`).
    #[serde(default = "default_max_aspect_ratio")]
    pub max_aspect_ratio: f64,
    /// Permit blind and buried vias (requires `>= 4` copper layers).
    #[serde(default)]
    pub allow_blind_buried: bool,
    /// Permit filled/capped via-in-pad.
    #[serde(default)]
    pub allow_via_in_pad: bool,
}

impl Default for ViaRules {
    fn default() -> Self {
        Self {
            min_drill_mm: default_min_via_drill_mm(),
            default_drill_mm: default_via_drill_mm(),
            min_annular_ring_mm: default_min_annular_ring_mm(),
            min_diameter_mm: default_min_via_diameter_mm(),
            default_diameter_mm: default_via_diameter_mm(),
            max_aspect_ratio: default_max_aspect_ratio(),
            allow_blind_buried: false,
            allow_via_in_pad: false,
        }
    }
}

/// Optional per-net-class overrides; every specified limit must be at least as strict as the
/// board's global manufacturing minimums.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetClassRule {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_width_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_drill_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_diameter_mm: Option<f64>,
    /// Optional peak working voltage `[V]` for IPC-2221B clearance verification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_voltage_v: Option<f64>,
    /// Net names assigned to this class (matched case-insensitively).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nets: Vec<String>,
}

fn default_min_trace_width_mm() -> f64 {
    0.15
}
fn default_trace_width_mm() -> f64 {
    0.25
}
fn default_min_clearance_mm() -> f64 {
    0.15
}
fn default_min_hole_to_copper_mm() -> f64 {
    0.25
}
fn default_edge_clearance_mm() -> f64 {
    0.30
}
fn default_silkscreen_clearance_mm() -> f64 {
    0.15
}

/// Global PCB manufacturing and routing design rules `[mm]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignRules {
    /// Minimum copper trace width `[mm]` (default `0.15`, ~6 mil).
    #[serde(default = "default_min_trace_width_mm")]
    pub min_trace_width_mm: f64,
    /// Default routing trace width `[mm]` (default `0.25`, ~10 mil).
    #[serde(default = "default_trace_width_mm")]
    pub default_trace_width_mm: f64,
    /// Optional upper bound on routed trace width `[mm]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_trace_width_mm: Option<f64>,
    /// Minimum copper-to-copper clearance `[mm]` (default `0.15`, ~6 mil).
    #[serde(default = "default_min_clearance_mm")]
    pub min_clearance_mm: f64,
    /// Minimum drill-edge to unrelated copper clearance `[mm]` (default `0.25`).
    #[serde(default = "default_min_hole_to_copper_mm")]
    pub min_hole_to_copper_mm: f64,
    /// Minimum copper-to-board-outline / cutout edge clearance `[mm]` (default `0.30`).
    #[serde(default = "default_edge_clearance_mm")]
    pub edge_clearance_mm: f64,
    /// Minimum silkscreen-to-pad/mask-opening clearance `[mm]` (default `0.15`).
    #[serde(default = "default_silkscreen_clearance_mm")]
    pub silkscreen_clearance_mm: f64,
    /// Via geometry and manufacturability rules.
    #[serde(default)]
    pub via: ViaRules,
    /// Named net classes overriding trace width, clearance, or via dimensions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub net_classes: BTreeMap<String, NetClassRule>,
}

impl Default for DesignRules {
    fn default() -> Self {
        Self {
            min_trace_width_mm: default_min_trace_width_mm(),
            default_trace_width_mm: default_trace_width_mm(),
            max_trace_width_mm: None,
            min_clearance_mm: default_min_clearance_mm(),
            min_hole_to_copper_mm: default_min_hole_to_copper_mm(),
            edge_clearance_mm: default_edge_clearance_mm(),
            silkscreen_clearance_mm: default_silkscreen_clearance_mm(),
            via: ViaRules::default(),
            net_classes: BTreeMap::new(),
        }
    }
}

/// Resolved routing and clearance parameters for a specific net.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectiveNetRules {
    pub class_name: String,
    pub trace_width_mm: f64,
    pub clearance_mm: f64,
    pub via_drill_mm: f64,
    pub via_diameter_mm: f64,
    pub max_voltage_v: Option<f64>,
}

impl DesignRules {
    /// Resolves the active net class and effective parameters for `net_name`
    /// (case-insensitive match; falls back to `"default"`).
    pub fn effective_for_net(&self, net_name: &str) -> EffectiveNetRules {
        let needle = net_name.trim();
        for (class_name, cls) in &self.net_classes {
            if cls
                .nets
                .iter()
                .any(|n| n.trim().eq_ignore_ascii_case(needle))
            {
                let via_drill_mm = cls.via_drill_mm.unwrap_or(self.via.default_drill_mm);
                let min_ring_diam = via_drill_mm + 2.0 * self.via.min_annular_ring_mm;
                let via_diameter_mm = cls
                    .via_diameter_mm
                    .unwrap_or_else(|| self.via.default_diameter_mm.max(min_ring_diam));
                return EffectiveNetRules {
                    class_name: class_name.clone(),
                    trace_width_mm: cls.trace_width_mm.unwrap_or(self.default_trace_width_mm),
                    clearance_mm: cls.clearance_mm.unwrap_or(self.min_clearance_mm),
                    via_drill_mm,
                    via_diameter_mm,
                    max_voltage_v: cls.max_voltage_v,
                };
            }
        }
        EffectiveNetRules {
            class_name: "default".to_string(),
            trace_width_mm: self.default_trace_width_mm,
            clearance_mm: self.min_clearance_mm,
            via_drill_mm: self.via.default_drill_mm,
            via_diameter_mm: self.via.default_diameter_mm,
            max_voltage_v: None,
        }
    }
}

/// Complete PCB board definition embedded as `"pcb"` in a `.dfproj.json` project
/// or wrapped inside a standalone [`PcbBoardFile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PcbBoardConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub stackup: StackupConfig,
    pub outline: BoardOutline,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cutouts: Vec<BoardCutout>,
    #[serde(default)]
    pub design_rules: DesignRules,
}

/// Standalone versioned board definition file (`.dfpcb.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PcbBoardFile {
    pub schema_version: String,
    pub board: PcbBoardConfig,
}

impl PcbBoardFile {
    /// Structural validation with dotted field paths (`schema_version`, `board.stackup...`).
    pub fn validate_issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if self.schema_version != PCB_BOARD_SCHEMA_VERSION {
            out.push(DfError::invalid(
                "schema_version",
                format!(
                    "unsupported PCB board schema_version '{}' (expected '{PCB_BOARD_SCHEMA_VERSION}')",
                    self.schema_version
                ),
            ));
        }
        out.extend(self.board.issues_at("board"));
        out
    }

    /// Validates the standalone board file, returning joined error text on failure.
    pub fn validate(&self) -> Result<(), String> {
        let issues = self.validate_issues();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(join_errors(&issues))
        }
    }
}

// ---------------------------------------------------------------------------
// Pure 2D geometry helpers (never panic)
// ---------------------------------------------------------------------------

fn is_pos(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

fn is_nonneg(v: f64) -> bool {
    v.is_finite() && v >= 0.0
}

fn is_finite_pt(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Signed area `[mm^2]` of a polygon via the shoelace formula (`> 0` CCW, `< 0` CW).
pub fn polygon_signed_area_mm2(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum2 = 0.0_f64;
    for i in 0..n {
        let [x0, y0] = pts[i];
        let [x1, y1] = pts[(i + 1) % n];
        sum2 += x0 * y1 - x1 * y0;
    }
    0.5 * sum2
}

/// Perimeter `[mm]` of a closed polygon.
pub fn polygon_perimeter_mm(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 2 {
        return 0.0;
    }
    (0..n).map(|i| dist2(pts[i], pts[(i + 1) % n])).sum()
}

/// Euclidean distance `[mm]` from point `p` to closed line segment `a`–`b`.
pub fn point_to_segment_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-24 {
        return dist2(p, a);
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    let proj = [a[0] + t * abx, a[1] + t * aby];
    dist2(p, proj)
}

fn point_on_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2], eps: f64) -> bool {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len = abx.hypot(aby);
    if len < 1e-15 {
        return dist2(p, a) <= eps;
    }
    let cross = (p[0] - a[0]) * aby - (p[1] - a[1]) * abx;
    if cross.abs() > eps * len {
        return false;
    }
    let dot = (p[0] - a[0]) * abx + (p[1] - a[1]) * aby;
    dot >= -eps * len && dot <= len * len + eps * len
}

fn segments_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2], eps: f64) -> bool {
    if c[0].max(d[0]) < a[0].min(b[0]) - eps
        || c[0].min(d[0]) > a[0].max(b[0]) + eps
        || c[1].max(d[1]) < a[1].min(b[1]) - eps
        || c[1].min(d[1]) > a[1].max(b[1]) + eps
    {
        return false;
    }
    if point_on_segment(a, c, d, eps)
        || point_on_segment(b, c, d, eps)
        || point_on_segment(c, a, b, eps)
        || point_on_segment(d, a, b, eps)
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

/// Returns `true` if `p` lies inside or on the boundary (within `1e-9 mm`) of a simple polygon.
pub fn point_in_polygon(p: [f64; 2], pts: &[[f64; 2]]) -> bool {
    let n = pts.len();
    if n < 3 || !is_finite_pt(p) {
        return false;
    }
    for i in 0..n {
        if point_to_segment_dist(p, pts[i], pts[(i + 1) % n]) <= 1e-9 {
            return true;
        }
    }
    let mut inside = false;
    for i in 0..n {
        let [x0, y0] = pts[i];
        let [x1, y1] = pts[(i + 1) % n];
        if (y0 > p[1]) != (y1 > p[1]) {
            let x_int = x0 + (p[1] - y0) * (x1 - x0) / (y1 - y0);
            if p[0] < x_int {
                inside = !inside;
            }
        }
    }
    inside
}

fn polygon_min_edge_dist(p: [f64; 2], pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 2 {
        return f64::INFINITY;
    }
    (0..n)
        .map(|i| point_to_segment_dist(p, pts[i], pts[(i + 1) % n]))
        .fold(f64::INFINITY, f64::min)
}

fn rect_inward_clearance(
    p: [f64; 2],
    origin: [f64; 2],
    width: f64,
    height: f64,
    radius: f64,
) -> f64 {
    let hx = 0.5 * width;
    let hy = 0.5 * height;
    let cx = origin[0] + hx;
    let cy = origin[1] + hy;
    let r = radius.clamp(0.0, hx.min(hy));
    let qx = (p[0] - cx).abs() - (hx - r);
    let qy = (p[1] - cy).abs() - (hy - r);
    let sdf = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
    -sdf
}

fn polygon_bounds(pts: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    if pts.is_empty() {
        return ([0.0, 0.0], [0.0, 0.0]);
    }
    let mut mn = [f64::INFINITY; 2];
    let mut mx = [f64::NEG_INFINITY; 2];
    for p in pts {
        if is_finite_pt(*p) {
            mn[0] = mn[0].min(p[0]);
            mn[1] = mn[1].min(p[1]);
            mx[0] = mx[0].max(p[0]);
            mx[1] = mx[1].max(p[1]);
        }
    }
    if mn[0].is_finite() {
        (mn, mx)
    } else {
        ([0.0, 0.0], [0.0, 0.0])
    }
}

/// Checks that `pts` forms a valid, non-degenerate, non-self-intersecting simple polygon.
pub fn is_simple_polygon(pts: &[[f64; 2]]) -> Result<(), String> {
    let n = pts.len();
    if n < 3 {
        return Err(format!("polygon must have at least 3 vertices (got {n})"));
    }
    if n > MAX_POLYGON_VERTICES {
        return Err(format!(
            "polygon has too many vertices (got {n}, max {MAX_POLYGON_VERTICES})"
        ));
    }
    for (i, &p) in pts.iter().enumerate() {
        if !is_finite_pt(p) {
            return Err(format!("vertex {i} has non-finite coordinates"));
        }
    }
    for i in 0..n {
        let j = (i + 1) % n;
        if dist2(pts[i], pts[j]) < 1e-6 {
            return Err(format!(
                "zero-length edge between vertex {i} and vertex {j}"
            ));
        }
    }
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let cur = pts[i];
        let next = pts[(i + 1) % n];
        let ux = prev[0] - cur[0];
        let uy = prev[1] - cur[1];
        let vx = next[0] - cur[0];
        let vy = next[1] - cur[1];
        let lu = ux.hypot(uy);
        let lv = vx.hypot(vy);
        let cross = ux * vy - uy * vx;
        let dot = ux * vx + uy * vy;
        if cross.abs() <= 1e-9 * lu * lv && dot > 0.0 {
            return Err(format!("degenerate 180-degree fold-back at vertex {i}"));
        }
    }
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        for j in (i + 2)..n {
            if i == 0 && j == n - 1 {
                continue;
            }
            let c = pts[j];
            let d = pts[(j + 1) % n];
            if segments_intersect(a, b, c, d, 1e-9) {
                return Err(format!(
                    "polygon self-intersects between edge {i} and edge {j}"
                ));
            }
        }
    }
    if polygon_signed_area_mm2(pts).abs() < 1e-4 {
        return Err("polygon area must be > 0 (vertices are collinear)".to_string());
    }
    Ok(())
}

impl BoardOutline {
    /// Axis-aligned bounding box `(min_mm, max_mm)`.
    pub fn bounds_mm(&self) -> ([f64; 2], [f64; 2]) {
        match self {
            Self::Rectangle {
                origin_mm,
                width_mm,
                height_mm,
                ..
            } => (
                *origin_mm,
                [origin_mm[0] + width_mm, origin_mm[1] + height_mm],
            ),
            Self::Polygon { points_mm } => polygon_bounds(points_mm),
        }
    }

    /// Enclosed outer area `[mm^2]` (ignoring cutouts).
    pub fn area_mm2(&self) -> f64 {
        match *self {
            Self::Rectangle {
                width_mm,
                height_mm,
                corner_radius_mm,
                ..
            } => {
                let r = corner_radius_mm.clamp(0.0, 0.5 * width_mm.min(height_mm));
                (width_mm * height_mm - (4.0 - PI) * r * r).max(0.0)
            }
            Self::Polygon { ref points_mm } => polygon_signed_area_mm2(points_mm).abs(),
        }
    }

    /// Outer perimeter `[mm]`.
    pub fn perimeter_mm(&self) -> f64 {
        match *self {
            Self::Rectangle {
                width_mm,
                height_mm,
                corner_radius_mm,
                ..
            } => {
                let r = corner_radius_mm.clamp(0.0, 0.5 * width_mm.min(height_mm));
                2.0 * (width_mm + height_mm) - (8.0 - 2.0 * PI) * r
            }
            Self::Polygon { ref points_mm } => polygon_perimeter_mm(points_mm),
        }
    }

    /// Signed inward clearance `[mm]` to the outer contour (`> 0` strictly inside,
    /// `0` on boundary, `< 0` outside).
    pub fn signed_inward_clearance_mm(&self, pt: [f64; 2]) -> f64 {
        if !is_finite_pt(pt) {
            return f64::NEG_INFINITY;
        }
        match self {
            Self::Rectangle {
                origin_mm,
                width_mm,
                height_mm,
                corner_radius_mm,
            } => rect_inward_clearance(pt, *origin_mm, *width_mm, *height_mm, *corner_radius_mm),
            Self::Polygon { points_mm } => {
                if points_mm.len() < 3 {
                    return f64::NEG_INFINITY;
                }
                let d = polygon_min_edge_dist(pt, points_mm);
                if point_in_polygon(pt, points_mm) {
                    d
                } else {
                    -d
                }
            }
        }
    }

    /// True if `pt` lies inside or on the outer board boundary (within `1e-9 mm`).
    pub fn contains_point(&self, pt: [f64; 2]) -> bool {
        self.signed_inward_clearance_mm(pt) >= -1e-9
    }
}

impl BoardCutout {
    /// Cutout area `[mm^2]`.
    pub fn area_mm2(&self) -> f64 {
        match *self {
            Self::Hole { diameter_mm, .. } => {
                let r = 0.5 * diameter_mm.max(0.0);
                PI * r * r
            }
            Self::Slot {
                width_mm,
                height_mm,
                ..
            } => (width_mm * height_mm).max(0.0),
            Self::Polygon { ref points_mm, .. } => polygon_signed_area_mm2(points_mm).abs(),
        }
    }

    /// Signed distance `[mm]` OUTSIDE this cutout (`> 0` outside cutout = solid board material,
    /// `<= 0` inside cutout void).
    pub fn signed_outside_clearance_mm(&self, pt: [f64; 2]) -> f64 {
        if !is_finite_pt(pt) {
            return f64::NEG_INFINITY;
        }
        match self {
            Self::Hole {
                center_mm,
                diameter_mm,
                ..
            } => dist2(pt, *center_mm) - 0.5 * diameter_mm,
            Self::Slot {
                origin_mm,
                width_mm,
                height_mm,
                ..
            } => -rect_inward_clearance(pt, *origin_mm, *width_mm, *height_mm, 0.0),
            Self::Polygon { points_mm, .. } => {
                if points_mm.len() < 3 {
                    return f64::INFINITY;
                }
                let d = polygon_min_edge_dist(pt, points_mm);
                if point_in_polygon(pt, points_mm) {
                    -d
                } else {
                    d
                }
            }
        }
    }

    fn as_polygon_corners(&self) -> Option<Vec<[f64; 2]>> {
        match self {
            Self::Hole { .. } => None,
            Self::Slot {
                origin_mm: [x, y],
                width_mm: w,
                height_mm: h,
                ..
            } => Some(vec![[*x, *y], [x + w, *y], [x + w, y + h], [*x, y + h]]),
            Self::Polygon { points_mm, .. } => Some(points_mm.clone()),
        }
    }
}

fn cutouts_overlap(a: &BoardCutout, b: &BoardCutout) -> bool {
    match (a, b) {
        (
            BoardCutout::Hole {
                center_mm: ca,
                diameter_mm: da,
                ..
            },
            BoardCutout::Hole {
                center_mm: cb,
                diameter_mm: db,
                ..
            },
        ) => dist2(*ca, *cb) <= 0.5 * (da + db) + 1e-6,
        (
            BoardCutout::Hole {
                center_mm,
                diameter_mm,
                ..
            },
            other,
        )
        | (
            other,
            BoardCutout::Hole {
                center_mm,
                diameter_mm,
                ..
            },
        ) => {
            let Some(poly) = other.as_polygon_corners() else {
                return false;
            };
            if point_in_polygon(*center_mm, &poly) {
                return true;
            }
            polygon_min_edge_dist(*center_mm, &poly) <= 0.5 * diameter_mm + 1e-6
        }
        (pa, pb) => {
            let (Some(va), Some(vb)) = (pa.as_polygon_corners(), pb.as_polygon_corners()) else {
                return false;
            };
            if va.iter().any(|&p| point_in_polygon(p, &vb))
                || vb.iter().any(|&p| point_in_polygon(p, &va))
            {
                return true;
            }
            for i in 0..va.len() {
                let a0 = va[i];
                let a1 = va[(i + 1) % va.len()];
                for j in 0..vb.len() {
                    let b0 = vb[j];
                    let b1 = vb[(j + 1) % vb.len()];
                    if segments_intersect(a0, a1, b0, b1, 1e-6) {
                        return true;
                    }
                }
            }
            false
        }
    }
}

fn cutout_strictly_inside_outline(cutout: &BoardCutout, outline: &BoardOutline) -> bool {
    match cutout {
        BoardCutout::Hole {
            center_mm,
            diameter_mm,
            ..
        } => outline.signed_inward_clearance_mm(*center_mm) > 0.5 * diameter_mm + 1e-6,
        BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => {
            let Some(verts) = cutout.as_polygon_corners() else {
                return false;
            };
            if verts
                .iter()
                .any(|&v| outline.signed_inward_clearance_mm(v) <= 1e-6)
            {
                return false;
            }
            // A rounded rectangle is convex, so all vertices strictly inside guarantees full
            // containment. For a general polygon outline (which may be concave), also verify no
            // edge crosses the outer boundary.
            if let BoardOutline::Polygon { points_mm: outer } = outline {
                for i in 0..verts.len() {
                    let c0 = verts[i];
                    let c1 = verts[(i + 1) % verts.len()];
                    for j in 0..outer.len() {
                        let o0 = outer[j];
                        let o1 = outer[(j + 1) % outer.len()];
                        if segments_intersect(c0, c1, o0, o1, 1e-6) {
                            return false;
                        }
                    }
                }
            }
            true
        }
    }
}

impl PcbBoardConfig {
    /// Total stacked thickness `[mm]` across all layers in `stackup`.
    pub fn total_thickness_mm(&self) -> f64 {
        self.stackup.total_thickness_mm()
    }

    /// Number of copper layers in `stackup`.
    pub fn copper_layer_count(&self) -> usize {
        self.stackup.copper_layer_count()
    }

    /// Net board surface area `[mm^2]` (outer outline area minus cutout areas).
    pub fn net_area_mm2(&self) -> f64 {
        let cutouts_area: f64 = self.cutouts.iter().map(BoardCutout::area_mm2).sum();
        (self.outline.area_mm2() - cutouts_area).max(0.0)
    }

    /// Signed inward clearance `[mm]` to the nearest board edge or cutout rim
    /// (`> 0` on solid board material, `<= 0` outside board or inside a cutout).
    pub fn signed_clearance_mm(&self, pt: [f64; 2]) -> f64 {
        let mut clr = self.outline.signed_inward_clearance_mm(pt);
        for c in &self.cutouts {
            clr = clr.min(c.signed_outside_clearance_mm(pt));
        }
        clr
    }

    /// True if `pt` lies on solid board material (inside outline and outside every cutout).
    pub fn contains_point(&self, pt: [f64; 2]) -> bool {
        self.signed_clearance_mm(pt) >= -1e-9
    }

    /// Resolves effective design rules for `net_name`.
    pub fn effective_net_rules(&self, net_name: &str) -> EffectiveNetRules {
        self.design_rules.effective_for_net(net_name)
    }

    /// Structural validation with dotted paths prefixed by `pcb.` (matches `PhysicsConfig::issues`).
    pub fn issues(&self) -> Vec<DfError> {
        self.issues_at("pcb")
    }

    /// Structural validation with dotted paths prefixed by `prefix` (empty prefix emits bare paths).
    pub fn issues_at(&self, prefix: &str) -> Vec<DfError> {
        let mut out = Vec::new();
        validate_stackup(&self.stackup, prefix, &mut out);
        let outline_ok = validate_outline(&self.outline, prefix, &mut out);
        validate_cutouts(&self.cutouts, &self.outline, outline_ok, prefix, &mut out);
        validate_design_rules(&self.design_rules, prefix, &mut out);
        validate_cross_checks(self, outline_ok, prefix, &mut out);
        out
    }

    /// Validates the board configuration, returning joined error text on failure.
    pub fn validate(&self) -> Result<(), String> {
        let issues = self.issues();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(join_errors(&issues))
        }
    }
}

fn push_bad(out: &mut Vec<DfError>, prefix: &str, rel: impl AsRef<str>, msg: impl Into<String>) {
    let path = if prefix.is_empty() {
        rel.as_ref().to_string()
    } else {
        format!("{prefix}.{}", rel.as_ref())
    };
    out.push(DfError::invalid(path, msg));
}

fn validate_stackup(st: &StackupConfig, prefix: &str, out: &mut Vec<DfError>) {
    if st.layers.is_empty() {
        push_bad(
            out,
            prefix,
            "stackup.layers",
            "stackup must define at least one layer",
        );
        return;
    }
    if !st.surface_finish.is_empty() && st.surface_finish.trim().is_empty() {
        push_bad(
            out,
            prefix,
            "stackup.surface_finish",
            "surface_finish must not be blank whitespace",
        );
    }

    let mut seen_names = BTreeSet::new();
    let mut cu_indices = Vec::new();
    let mut all_thick_valid = true;

    for (i, layer) in st.layers.iter().enumerate() {
        let base = format!("stackup.layers[{i}]");
        let trimmed = layer.name.trim();
        if trimmed.is_empty() {
            push_bad(out, prefix, format!("{base}.name"), "must not be empty");
        } else if !seen_names.insert(trimmed.to_ascii_lowercase()) {
            push_bad(
                out,
                prefix,
                format!("{base}.name"),
                format!("duplicate layer name '{}'", layer.name),
            );
        }

        if !is_pos(layer.thickness_mm) || layer.thickness_mm > 20.0 {
            all_thick_valid = false;
            push_bad(
                out,
                prefix,
                format!("{base}.thickness_mm"),
                format!("must be in (0, 20] mm (got {})", layer.thickness_mm),
            );
        }

        if let Some(td) = layer.loss_tangent {
            if !td.is_finite() || !(0.0..1.0).contains(&td) {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.loss_tangent"),
                    format!("must be in [0, 1) (got {td})"),
                );
            }
        }

        match layer.kind {
            LayerKind::Copper => {
                cu_indices.push(i);
                if layer.epsilon_r.is_some() {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.epsilon_r"),
                        "copper layers must not specify epsilon_r",
                    );
                }
                if layer.loss_tangent.is_some() {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.loss_tangent"),
                        "copper layers must not specify loss_tangent",
                    );
                }
                if let Some(cond) = layer.conductivity_s_m {
                    if !is_pos(cond) {
                        push_bad(
                            out,
                            prefix,
                            format!("{base}.conductivity_s_m"),
                            format!("must be finite and > 0 S/m (got {cond})"),
                        );
                    }
                }
            }
            LayerKind::Dielectric => {
                match layer.epsilon_r {
                    Some(er) if er.is_finite() && (1.0..=100.0).contains(&er) => {}
                    Some(er) => push_bad(
                        out,
                        prefix,
                        format!("{base}.epsilon_r"),
                        format!("must be in [1, 100] (got {er})"),
                    ),
                    None => push_bad(
                        out,
                        prefix,
                        format!("{base}.epsilon_r"),
                        "dielectric layer requires epsilon_r in [1, 100]",
                    ),
                }
                if layer.role.is_some() {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.role"),
                        "only copper layers may specify a routing role",
                    );
                }
                if layer.conductivity_s_m.is_some() {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.conductivity_s_m"),
                        "only copper layers may specify conductivity_s_m",
                    );
                }
            }
            LayerKind::SolderMask | LayerKind::Silkscreen => {
                if let Some(er) = layer.epsilon_r {
                    if !er.is_finite() || !(1.0..=100.0).contains(&er) {
                        push_bad(
                            out,
                            prefix,
                            format!("{base}.epsilon_r"),
                            format!("must be in [1, 100] (got {er})"),
                        );
                    }
                }
                if layer.role.is_some() {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.role"),
                        "only copper layers may specify a routing role",
                    );
                }
                if layer.conductivity_s_m.is_some() {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.conductivity_s_m"),
                        "only copper layers may specify conductivity_s_m",
                    );
                }
            }
        }
    }

    if cu_indices.is_empty() {
        push_bad(
            out,
            prefix,
            "stackup.layers",
            "stackup must contain at least one copper layer",
        );
    } else {
        let first_cu = cu_indices[0];
        let last_cu = *cu_indices.last().unwrap_or(&first_cu);
        for pair in cu_indices.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let has_dielectric = st.layers[a + 1..b]
                .iter()
                .any(|l| l.kind == LayerKind::Dielectric);
            if !has_dielectric {
                push_bad(
                    out,
                    prefix,
                    format!("stackup.layers[{b}]"),
                    format!(
                        "copper layers '{}' and '{}' must be separated by at least one dielectric layer",
                        st.layers[a].name, st.layers[b].name
                    ),
                );
            }
        }
        for (i, layer) in st.layers.iter().enumerate() {
            if i > first_cu
                && i < last_cu
                && matches!(layer.kind, LayerKind::SolderMask | LayerKind::Silkscreen)
            {
                push_bad(
                    out,
                    prefix,
                    format!("stackup.layers[{i}]"),
                    "solder-mask and silkscreen layers must lie outside the outer copper layers",
                );
            }
        }
    }

    if let Some(target) = st.target_thickness_mm {
        if !is_pos(target) || target > 50.0 {
            push_bad(
                out,
                prefix,
                "stackup.target_thickness_mm",
                format!("must be in (0, 50] mm (got {target})"),
            );
        } else if all_thick_valid {
            let actual = st.total_thickness_mm();
            let tol = (0.10 * target).max(0.10);
            if (actual - target).abs() > tol {
                push_bad(
                    out,
                    prefix,
                    "stackup.target_thickness_mm",
                    format!(
                        "summed layer thickness {actual:.3} mm differs from target {target:.3} mm by more than IPC-A-600 tolerance ±{tol:.3} mm"
                    ),
                );
            }
        }
    }
}

fn validate_outline(outline: &BoardOutline, prefix: &str, out: &mut Vec<DfError>) -> bool {
    let start_len = out.len();
    match outline {
        BoardOutline::Rectangle {
            origin_mm,
            width_mm,
            height_mm,
            corner_radius_mm,
        } => {
            if !is_finite_pt(*origin_mm) {
                push_bad(
                    out,
                    prefix,
                    "outline.origin_mm",
                    "origin coordinates must be finite",
                );
            }
            let w_ok = is_pos(*width_mm) && *width_mm <= MAX_BOARD_EXTENT_MM;
            if !w_ok {
                push_bad(
                    out,
                    prefix,
                    "outline.width_mm",
                    format!("must be in (0, {MAX_BOARD_EXTENT_MM}] mm (got {width_mm})"),
                );
            }
            let h_ok = is_pos(*height_mm) && *height_mm <= MAX_BOARD_EXTENT_MM;
            if !h_ok {
                push_bad(
                    out,
                    prefix,
                    "outline.height_mm",
                    format!("must be in (0, {MAX_BOARD_EXTENT_MM}] mm (got {height_mm})"),
                );
            }
            if !is_nonneg(*corner_radius_mm) {
                push_bad(
                    out,
                    prefix,
                    "outline.corner_radius_mm",
                    format!("must be finite and >= 0 (got {corner_radius_mm})"),
                );
            } else if w_ok && h_ok && *corner_radius_mm > 0.5 * width_mm.min(*height_mm) + 1e-12 {
                push_bad(
                    out,
                    prefix,
                    "outline.corner_radius_mm",
                    format!(
                        "corner_radius_mm ({corner_radius_mm}) must be <= min(width, height) / 2 ({:.4})",
                        0.5 * width_mm.min(*height_mm)
                    ),
                );
            }
        }
        BoardOutline::Polygon { points_mm } => {
            if let Err(msg) = is_simple_polygon(points_mm) {
                push_bad(out, prefix, "outline.points_mm", msg);
            } else {
                let (mn, mx) = polygon_bounds(points_mm);
                if mx[0] - mn[0] > MAX_BOARD_EXTENT_MM || mx[1] - mn[1] > MAX_BOARD_EXTENT_MM {
                    push_bad(
                        out,
                        prefix,
                        "outline.points_mm",
                        format!("polygon span exceeds max {MAX_BOARD_EXTENT_MM} mm"),
                    );
                }
            }
        }
    }
    out.len() == start_len
}

fn validate_cutouts(
    cutouts: &[BoardCutout],
    outline: &BoardOutline,
    outline_ok: bool,
    prefix: &str,
    out: &mut Vec<DfError>,
) {
    let mut valid_indices = Vec::new();
    for (i, c) in cutouts.iter().enumerate() {
        let base = format!("cutouts[{i}]");
        let start = out.len();
        match c {
            BoardCutout::Hole {
                center_mm,
                diameter_mm,
                ..
            } => {
                if !is_finite_pt(*center_mm) {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.center_mm"),
                        "center coordinates must be finite",
                    );
                }
                if !is_pos(*diameter_mm) || *diameter_mm > MAX_BOARD_EXTENT_MM {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.diameter_mm"),
                        format!("must be in (0, {MAX_BOARD_EXTENT_MM}] mm (got {diameter_mm})"),
                    );
                }
            }
            BoardCutout::Slot {
                origin_mm,
                width_mm,
                height_mm,
                ..
            } => {
                if !is_finite_pt(*origin_mm) {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.origin_mm"),
                        "origin coordinates must be finite",
                    );
                }
                if !is_pos(*width_mm) || *width_mm > MAX_BOARD_EXTENT_MM {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.width_mm"),
                        format!("must be in (0, {MAX_BOARD_EXTENT_MM}] mm (got {width_mm})"),
                    );
                }
                if !is_pos(*height_mm) || *height_mm > MAX_BOARD_EXTENT_MM {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.height_mm"),
                        format!("must be in (0, {MAX_BOARD_EXTENT_MM}] mm (got {height_mm})"),
                    );
                }
            }
            BoardCutout::Polygon { points_mm, .. } => {
                if let Err(msg) = is_simple_polygon(points_mm) {
                    push_bad(out, prefix, format!("{base}.points_mm"), msg);
                }
            }
        }
        if out.len() == start {
            if outline_ok && !cutout_strictly_inside_outline(c, outline) {
                push_bad(
                    out,
                    prefix,
                    &base,
                    "cutout must lie strictly inside the board outline",
                );
            } else {
                valid_indices.push(i);
            }
        }
    }

    for (pos_a, &idx_a) in valid_indices.iter().enumerate() {
        for &idx_b in &valid_indices[pos_a + 1..] {
            if cutouts_overlap(&cutouts[idx_a], &cutouts[idx_b]) {
                push_bad(
                    out,
                    prefix,
                    format!("cutouts[{idx_b}]"),
                    format!("cutout overlaps or touches cutouts[{idx_a}]"),
                );
            }
        }
    }
}

fn validate_design_rules(r: &DesignRules, prefix: &str, out: &mut Vec<DfError>) {
    let min_tw_ok = is_pos(r.min_trace_width_mm) && r.min_trace_width_mm <= 100.0;
    if !min_tw_ok {
        push_bad(
            out,
            prefix,
            "design_rules.min_trace_width_mm",
            format!("must be in (0, 100] mm (got {})", r.min_trace_width_mm),
        );
    }
    let def_tw_ok = is_pos(r.default_trace_width_mm) && r.default_trace_width_mm <= 100.0;
    if !def_tw_ok || (min_tw_ok && r.default_trace_width_mm < r.min_trace_width_mm - 1e-12) {
        push_bad(
            out,
            prefix,
            "design_rules.default_trace_width_mm",
            format!(
                "must be >= min_trace_width_mm ({}) (got {})",
                r.min_trace_width_mm, r.default_trace_width_mm
            ),
        );
    }
    if let Some(mx) = r.max_trace_width_mm {
        if !is_pos(mx) || (def_tw_ok && mx < r.default_trace_width_mm - 1e-12) {
            push_bad(
                out,
                prefix,
                "design_rules.max_trace_width_mm",
                format!(
                    "must be >= default_trace_width_mm ({}) (got {mx})",
                    r.default_trace_width_mm
                ),
            );
        }
    }

    let min_clr_ok = is_pos(r.min_clearance_mm) && r.min_clearance_mm <= 100.0;
    if !min_clr_ok {
        push_bad(
            out,
            prefix,
            "design_rules.min_clearance_mm",
            format!("must be in (0, 100] mm (got {})", r.min_clearance_mm),
        );
    }
    if !is_pos(r.min_hole_to_copper_mm) || r.min_hole_to_copper_mm > 100.0 {
        push_bad(
            out,
            prefix,
            "design_rules.min_hole_to_copper_mm",
            format!("must be in (0, 100] mm (got {})", r.min_hole_to_copper_mm),
        );
    }
    if !is_nonneg(r.edge_clearance_mm) || r.edge_clearance_mm > 100.0 {
        push_bad(
            out,
            prefix,
            "design_rules.edge_clearance_mm",
            format!("must be in [0, 100] mm (got {})", r.edge_clearance_mm),
        );
    }
    if !is_nonneg(r.silkscreen_clearance_mm) || r.silkscreen_clearance_mm > 100.0 {
        push_bad(
            out,
            prefix,
            "design_rules.silkscreen_clearance_mm",
            format!("must be in [0, 100] mm (got {})", r.silkscreen_clearance_mm),
        );
    }

    let v = &r.via;
    let min_drill_ok = is_pos(v.min_drill_mm) && v.min_drill_mm <= 50.0;
    if !min_drill_ok {
        push_bad(
            out,
            prefix,
            "design_rules.via.min_drill_mm",
            format!("must be in (0, 50] mm (got {})", v.min_drill_mm),
        );
    }
    let def_drill_ok = is_pos(v.default_drill_mm) && v.default_drill_mm <= 50.0;
    if !def_drill_ok || (min_drill_ok && v.default_drill_mm < v.min_drill_mm - 1e-12) {
        push_bad(
            out,
            prefix,
            "design_rules.via.default_drill_mm",
            format!(
                "must be >= min_drill_mm ({}) (got {})",
                v.min_drill_mm, v.default_drill_mm
            ),
        );
    }
    let ring_ok = is_pos(v.min_annular_ring_mm) && v.min_annular_ring_mm <= 50.0;
    if !ring_ok {
        push_bad(
            out,
            prefix,
            "design_rules.via.min_annular_ring_mm",
            format!("must be in (0, 50] mm (got {})", v.min_annular_ring_mm),
        );
    }
    let min_diam_ok = is_pos(v.min_diameter_mm) && v.min_diameter_mm <= 100.0;
    if !min_diam_ok {
        push_bad(
            out,
            prefix,
            "design_rules.via.min_diameter_mm",
            format!("must be in (0, 100] mm (got {})", v.min_diameter_mm),
        );
    } else if min_drill_ok
        && ring_ok
        && v.min_diameter_mm < v.min_drill_mm + 2.0 * v.min_annular_ring_mm - 1e-9
    {
        push_bad(
            out,
            prefix,
            "design_rules.via.min_diameter_mm",
            format!(
                "min_diameter_mm ({}) must be >= min_drill_mm + 2 * min_annular_ring_mm ({:.4})",
                v.min_diameter_mm,
                v.min_drill_mm + 2.0 * v.min_annular_ring_mm
            ),
        );
    }
    if !is_pos(v.default_diameter_mm) || v.default_diameter_mm > 100.0 {
        push_bad(
            out,
            prefix,
            "design_rules.via.default_diameter_mm",
            format!("must be in (0, 100] mm (got {})", v.default_diameter_mm),
        );
    } else {
        if min_diam_ok && v.default_diameter_mm < v.min_diameter_mm - 1e-12 {
            push_bad(
                out,
                prefix,
                "design_rules.via.default_diameter_mm",
                format!(
                    "must be >= min_diameter_mm ({}) (got {})",
                    v.min_diameter_mm, v.default_diameter_mm
                ),
            );
        }
        if def_drill_ok
            && ring_ok
            && v.default_diameter_mm < v.default_drill_mm + 2.0 * v.min_annular_ring_mm - 1e-9
        {
            push_bad(
                out,
                prefix,
                "design_rules.via.default_diameter_mm",
                format!(
                    "default_diameter_mm ({}) must be >= default_drill_mm + 2 * min_annular_ring_mm ({:.4})",
                    v.default_diameter_mm,
                    v.default_drill_mm + 2.0 * v.min_annular_ring_mm
                ),
            );
        }
    }
    if !v.max_aspect_ratio.is_finite() || !(1.0..=50.0).contains(&v.max_aspect_ratio) {
        push_bad(
            out,
            prefix,
            "design_rules.via.max_aspect_ratio",
            format!("must be in [1, 50] (got {})", v.max_aspect_ratio),
        );
    }

    let mut assigned_nets: BTreeMap<String, String> = BTreeMap::new();
    for (cls_name, cls) in &r.net_classes {
        let base = format!("design_rules.net_classes.{cls_name}");
        if cls_name.trim().is_empty() {
            push_bad(
                out,
                prefix,
                "design_rules.net_classes",
                "net class name must not be empty",
            );
        }
        if let Some(tw) = cls.trace_width_mm {
            if !is_pos(tw) || (min_tw_ok && tw < r.min_trace_width_mm - 1e-12) {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.trace_width_mm"),
                    format!(
                        "must be >= global min_trace_width_mm ({}) (got {tw})",
                        r.min_trace_width_mm
                    ),
                );
            } else if let Some(mx) = r.max_trace_width_mm {
                if is_pos(mx) && tw > mx + 1e-12 {
                    push_bad(
                        out,
                        prefix,
                        format!("{base}.trace_width_mm"),
                        format!("must be <= max_trace_width_mm ({mx}) (got {tw})"),
                    );
                }
            }
        }
        if let Some(clr) = cls.clearance_mm {
            if !is_pos(clr) || (min_clr_ok && clr < r.min_clearance_mm - 1e-12) {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.clearance_mm"),
                    format!(
                        "must be >= global min_clearance_mm ({}) (got {clr})",
                        r.min_clearance_mm
                    ),
                );
            }
        }
        if let Some(drill) = cls.via_drill_mm {
            if !is_pos(drill) || (min_drill_ok && drill < v.min_drill_mm - 1e-12) {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.via_drill_mm"),
                    format!(
                        "must be >= global via.min_drill_mm ({}) (got {drill})",
                        v.min_drill_mm
                    ),
                );
            }
        }
        if let Some(diam) = cls.via_diameter_mm {
            let ref_drill = cls.via_drill_mm.unwrap_or(v.default_drill_mm);
            if !is_pos(diam) || (min_diam_ok && diam < v.min_diameter_mm - 1e-12) {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.via_diameter_mm"),
                    format!(
                        "must be >= global via.min_diameter_mm ({}) (got {diam})",
                        v.min_diameter_mm
                    ),
                );
            } else if is_pos(ref_drill)
                && ring_ok
                && diam < ref_drill + 2.0 * v.min_annular_ring_mm - 1e-9
            {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.via_diameter_mm"),
                    format!(
                        "via_diameter_mm ({diam}) violates min_annular_ring_mm ({}) for drill {ref_drill}",
                        v.min_annular_ring_mm
                    ),
                );
            }
        }
        if let Some(mv) = cls.max_voltage_v {
            if !is_nonneg(mv) {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.max_voltage_v"),
                    format!("must be finite and >= 0 V (got {mv})"),
                );
            }
        }
        for (ni, net) in cls.nets.iter().enumerate() {
            let trimmed = net.trim();
            if trimmed.is_empty() {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.nets[{ni}]"),
                    "net name must not be empty",
                );
                continue;
            }
            let key = trimmed.to_ascii_lowercase();
            if let Some(prev) = assigned_nets.get(&key) {
                push_bad(
                    out,
                    prefix,
                    format!("{base}.nets[{ni}]"),
                    format!("net '{net}' is already assigned to net class '{prev}'"),
                );
            } else {
                assigned_nets.insert(key, cls_name.clone());
            }
        }
    }
}

fn validate_cross_checks(
    cfg: &PcbBoardConfig,
    outline_ok: bool,
    prefix: &str,
    out: &mut Vec<DfError>,
) {
    let cu_count = cfg.copper_layer_count();
    let v = &cfg.design_rules.via;
    if v.allow_blind_buried && cu_count < 4 {
        push_bad(
            out,
            prefix,
            "design_rules.via.allow_blind_buried",
            format!("blind/buried vias require at least 4 copper layers (stackup has {cu_count})"),
        );
    }

    let total_t = cfg.total_thickness_mm();
    if cu_count >= 2
        && total_t > 0.0
        && is_pos(v.min_drill_mm)
        && v.max_aspect_ratio.is_finite()
        && v.max_aspect_ratio >= 1.0
    {
        let aspect = total_t / v.min_drill_mm;
        if aspect > v.max_aspect_ratio + 1e-9 {
            push_bad(
                out,
                prefix,
                "design_rules.via.min_drill_mm",
                format!(
                    "via drill aspect ratio {aspect:.2}:1 (board {total_t:.3} mm / drill {:.3} mm) exceeds max_aspect_ratio {:.2}:1",
                    v.min_drill_mm, v.max_aspect_ratio
                ),
            );
        }
    }

    let edge_clr = cfg.design_rules.edge_clearance_mm;
    if outline_ok && is_pos(edge_clr) {
        let (mn, mx) = cfg.outline.bounds_mm();
        let dx = mx[0] - mn[0];
        let dy = mx[1] - mn[1];
        if dx <= 2.0 * edge_clr || dy <= 2.0 * edge_clr {
            push_bad(
                out,
                prefix,
                "design_rules.edge_clearance_mm",
                format!(
                    "edge_clearance_mm ({edge_clr} mm) leaves no usable copper interior inside {dx:.2} x {dy:.2} mm outline"
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_2layer_board() -> PcbBoardConfig {
        PcbBoardConfig {
            name: "LYSO SiPM TIA 2L".to_string(),
            stackup: StackupConfig {
                layers: vec![
                    StackupLayer {
                        name: "F.Mask".into(),
                        kind: LayerKind::SolderMask,
                        thickness_mm: 0.015,
                        material: "LPI Green".into(),
                        epsilon_r: Some(3.5),
                        loss_tangent: None,
                        conductivity_s_m: None,
                        role: None,
                    },
                    StackupLayer {
                        name: "F.Cu".into(),
                        kind: LayerKind::Copper,
                        thickness_mm: 0.035,
                        material: "Cu 1oz".into(),
                        epsilon_r: None,
                        loss_tangent: None,
                        conductivity_s_m: Some(5.8e7),
                        role: Some(CopperRole::Signal),
                    },
                    StackupLayer {
                        name: "Core".into(),
                        kind: LayerKind::Dielectric,
                        thickness_mm: 1.50,
                        material: "FR-4".into(),
                        epsilon_r: Some(4.4),
                        loss_tangent: Some(0.02),
                        conductivity_s_m: None,
                        role: None,
                    },
                    StackupLayer {
                        name: "B.Cu".into(),
                        kind: LayerKind::Copper,
                        thickness_mm: 0.035,
                        material: "Cu 1oz".into(),
                        epsilon_r: None,
                        loss_tangent: None,
                        conductivity_s_m: Some(5.8e7),
                        role: Some(CopperRole::Plane),
                    },
                    StackupLayer {
                        name: "B.Mask".into(),
                        kind: LayerKind::SolderMask,
                        thickness_mm: 0.015,
                        material: "LPI Green".into(),
                        epsilon_r: Some(3.5),
                        loss_tangent: None,
                        conductivity_s_m: None,
                        role: None,
                    },
                ],
                target_thickness_mm: Some(1.60),
                surface_finish: "ENIG".into(),
            },
            outline: BoardOutline::Rectangle {
                origin_mm: [0.0, 0.0],
                width_mm: 35.0,
                height_mm: 25.0,
                corner_radius_mm: 2.0,
            },
            cutouts: vec![BoardCutout::Hole {
                id: "MH1".into(),
                center_mm: [3.0, 3.0],
                diameter_mm: 2.7,
                plated: false,
            }],
            design_rules: DesignRules::default(),
        }
    }

    fn issue_paths(issues: &[DfError]) -> Vec<&str> {
        issues.iter().filter_map(|i| i.path.as_deref()).collect()
    }

    #[test]
    fn valid_2layer_board_passes_and_roundtrips_json() {
        let board = sample_2layer_board();
        assert!(board.issues().is_empty(), "{:?}", board.issues());
        assert!((board.total_thickness_mm() - 1.60).abs() < 1e-12);
        assert_eq!(board.copper_layer_count(), 2);

        let file = PcbBoardFile {
            schema_version: PCB_BOARD_SCHEMA_VERSION.to_string(),
            board: board.clone(),
        };
        assert!(file.validate().is_ok());

        let text = serde_json::to_string_pretty(&file).unwrap();
        let back: PcbBoardFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back, file);
    }

    #[test]
    fn unknown_fields_are_rejected_at_every_level() {
        let mut v = serde_json::to_value(sample_2layer_board()).unwrap();
        v["bogus"] = serde_json::json!(1);
        assert!(serde_json::from_value::<PcbBoardConfig>(v).is_err());

        let mut v = serde_json::to_value(sample_2layer_board()).unwrap();
        v["design_rules"]["via"]["mystery"] = serde_json::json!(true);
        assert!(serde_json::from_value::<PcbBoardConfig>(v).is_err());
    }

    #[test]
    fn catches_stackup_outline_cutout_and_rule_violations_with_paths() {
        let mut b = sample_2layer_board();
        // Adjacent copper layers (remove dielectric core) + bad thickness + duplicate name
        b.stackup.layers.remove(2);
        b.stackup.layers[0].thickness_mm = 0.0;
        b.stackup.layers[2].name = "F.Cu".into();
        // Self-intersecting bowtie polygon
        b.outline = BoardOutline::Polygon {
            points_mm: vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]],
        };
        // Annular ring violated + trace default < min + blind vias on 2-layer board
        b.design_rules.default_trace_width_mm = 0.10;
        b.design_rules.via.min_diameter_mm = 0.40;
        b.design_rules.via.allow_blind_buried = true;
        // Duplicate net across classes + looser clearance than global min
        b.design_rules.net_classes.insert(
            "a".into(),
            NetClassRule {
                clearance_mm: Some(0.05),
                nets: vec!["HV_BIAS".into()],
                ..Default::default()
            },
        );
        b.design_rules.net_classes.insert(
            "b".into(),
            NetClassRule {
                nets: vec!["hv_bias".into()],
                ..Default::default()
            },
        );

        let issues = b.issues();
        let ps = issue_paths(&issues);
        for want in [
            "pcb.stackup.layers[0].thickness_mm",
            "pcb.stackup.layers[2].name",
            "pcb.stackup.layers[2]",
            "pcb.outline.points_mm",
            "pcb.design_rules.default_trace_width_mm",
            "pcb.design_rules.via.min_diameter_mm",
            "pcb.design_rules.via.allow_blind_buried",
            "pcb.design_rules.net_classes.a.clearance_mm",
            "pcb.design_rules.net_classes.b.nets[0]",
        ] {
            assert!(ps.contains(&want), "missing {want} in {ps:?}");
        }
    }

    #[test]
    fn catches_cutout_outside_outline_overlapping_holes_and_aspect_ratio() {
        let mut b = sample_2layer_board();
        b.cutouts.push(BoardCutout::Hole {
            id: "MH_OUT".into(),
            center_mm: [1.0, 1.0],
            diameter_mm: 4.0, // sticks outside x=0, y=0
            plated: false,
        });
        b.cutouts.push(BoardCutout::Hole {
            id: "MH_OVL".into(),
            center_mm: [4.5, 3.0], // dist 1.5 <= (2.7 + 2.7)/2 = 2.7
            diameter_mm: 2.7,
            plated: false,
        });
        // Aspect ratio 1.60 / 0.10 = 16 > 8
        b.design_rules.via.min_drill_mm = 0.10;
        let issues = b.issues();
        let ps = issue_paths(&issues);
        for want in [
            "pcb.cutouts[1]",
            "pcb.cutouts[2]",
            "pcb.design_rules.via.min_drill_mm",
        ] {
            assert!(ps.contains(&want), "missing {want} in {ps:?}");
        }
    }

    #[test]
    fn non_finite_inputs_return_errors_without_panicking() {
        let mut b = sample_2layer_board();
        b.stackup.layers[1].thickness_mm = f64::NAN;
        b.outline = BoardOutline::Rectangle {
            origin_mm: [f64::INFINITY, 0.0],
            width_mm: -5.0,
            height_mm: f64::NAN,
            corner_radius_mm: -1.0,
        };
        b.design_rules.min_trace_width_mm = f64::NAN;
        b.design_rules.via.max_aspect_ratio = f64::INFINITY;
        let issues = b.issues();
        assert!(issues.len() >= 6, "{issues:?}");
    }
}
