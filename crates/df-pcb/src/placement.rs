//! PCB component placement and rat's nest engine:
//! - Manual component placement (position, rotation, top/bottom side, lock/unlock, grid snap)
//! - Deterministic seeded force-directed auto-placement respecting locked components, board
//!   outlines (rectangles, rounded corners, circles, concave polygons), and internal cutouts
//! - Pin-level rat's nest computation via exact Euclidean Minimum Spanning Tree (Prim),
//!   half-perimeter wirelength (HPWL), Manhattan wirelength, and airwire crossing count.
//!
//! All coordinates and lengths are in millimetres (`mm`), angles in degrees (`deg`, CCW).
//! No public function panics on malformed, non-finite, or degenerate input.

use crate::board::{Board, BoardCutout, BoardOutline};
use crate::model::{nets_of, Component, ComponentKind, Schematic, Subckt};
use df_core::{join_errors, DfError, Rng};
use df_schema::pcb::{point_in_polygon, point_to_segment_dist};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;

/// Schema version tag for standalone `.dfplace.json` placement files.
pub const PCB_PLACEMENT_SCHEMA_VERSION: &str = "detforge.studio.pcb-placement/v1";

/// Maximum force-directed iterations accepted by [`ForcePlacementConfig`].
pub const MAX_PLACEMENT_ITERATIONS: usize = 50_000;

fn default_true() -> bool {
    true
}

fn default_net_weight() -> f64 {
    1.0
}

fn is_default_net_weight(w: &f64) -> bool {
    (*w - 1.0).abs() <= 1e-12
}

fn default_seed() -> u64 {
    2026
}

fn default_max_iterations() -> usize {
    300
}

fn default_component_clearance_mm() -> f64 {
    0.50
}

fn default_attraction_strength() -> f64 {
    1.0
}

fn default_repulsion_strength() -> f64 {
    8.0
}

fn default_ground_net_weight_scale() -> f64 {
    0.25
}

fn default_convergence_tol_mm() -> f64 {
    1e-3
}

/// Mounting side of a component on the PCB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoardSide {
    #[default]
    Top,
    Bottom,
}

/// One pin pad location in component-local coordinates `[mm]` (Top side, `0 deg`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinOffset {
    pub name: String,
    pub offset_mm: [f64; 2],
}

/// Lightweight courtyard and pin-offset geometry used for placement and rat's nest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentFootprint {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub package: String,
    /// Courtyard width along local X `[mm]` (`> 0`).
    pub width_mm: f64,
    /// Courtyard height along local Y `[mm]` (`> 0`).
    pub height_mm: f64,
    /// Local pin pad centers relative to the component origin `[mm]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<PinOffset>,
}

/// One component placed on the PCB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedComponent {
    pub refdes: String,
    /// Component center `[x, y]` in board coordinates `[mm]`.
    pub position_mm: [f64; 2],
    /// Counter-clockwise rotation angle `[deg]` (normalized to `[0, 360)`).
    #[serde(default)]
    pub rotation_deg: f64,
    #[serde(default)]
    pub side: BoardSide,
    /// When `true`, force-directed auto-placement preserves this component's pose.
    #[serde(default)]
    pub locked: bool,
    pub footprint: ComponentFootprint,
}

/// Manual placement specification applied to a component by reference designator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManualPlacement {
    pub refdes: String,
    pub position_mm: [f64; 2],
    #[serde(default)]
    pub rotation_deg: f64,
    #[serde(default)]
    pub side: BoardSide,
    /// Lock the component against subsequent auto-placement (default `true`).
    #[serde(default = "default_true")]
    pub locked: bool,
}

/// Electrical net connecting two or more component pins during placement and rat's nest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementNet {
    pub name: String,
    #[serde(default)]
    pub is_ground: bool,
    /// Relative attractive spring weight during force-directed placement (default `1.0`).
    #[serde(
        default = "default_net_weight",
        skip_serializing_if = "is_default_net_weight"
    )]
    pub weight: f64,
    /// Connected `(refdes, pin_name)` terminals.
    pub pins: Vec<(String, String)>,
}

/// Configuration for deterministic seeded force-directed auto-placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForcePlacementConfig {
    /// Deterministic PRNG seed (`df_core::Rng`: Xoshiro256** + SplitMix64).
    #[serde(default = "default_seed")]
    pub seed: u64,
    /// Maximum force-directed iterations (`1..=50_000`, default `300`).
    #[serde(default = "default_max_iterations")]
    pub max_iterations: usize,
    /// Minimum courtyard-to-courtyard spacing `[mm]` between same-side components (default `0.50`).
    #[serde(default = "default_component_clearance_mm")]
    pub component_clearance_mm: f64,
    /// Extra inward margin `[mm]` beyond `board.design_rules().edge_clearance_mm` (default `0.0`).
    #[serde(default)]
    pub extra_edge_margin_mm: f64,
    /// Optional placement snap grid `[mm]` applied at finalization (e.g. `Some(0.25)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_mm: Option<f64>,
    /// Attractive spring stiffness along nets (default `1.0`).
    #[serde(default = "default_attraction_strength")]
    pub attraction_strength: f64,
    /// Repulsive stiffness separating overlapping same-side courtyards (default `8.0`).
    #[serde(default = "default_repulsion_strength")]
    pub repulsion_strength: f64,
    /// Attraction multiplier for ground nets (`is_ground == true`, default `0.25`).
    #[serde(default = "default_ground_net_weight_scale")]
    pub ground_net_weight_scale: f64,
    /// Optimize unlocked component rotations over cardinal angles (`0, 90, 180, 270` deg).
    #[serde(default = "default_true")]
    pub optimize_orientation: bool,
    /// Initialize unlocked components from `seed` inside the board before running forces
    /// (default `true`; set `false` to refine existing unlocked positions in place).
    #[serde(default = "default_true")]
    pub randomize_unlocked: bool,
    /// Displacement convergence threshold `[mm]` (default `1e-3`).
    #[serde(default = "default_convergence_tol_mm")]
    pub convergence_tol_mm: f64,
}

impl Default for ForcePlacementConfig {
    fn default() -> Self {
        Self {
            seed: default_seed(),
            max_iterations: default_max_iterations(),
            component_clearance_mm: default_component_clearance_mm(),
            extra_edge_margin_mm: 0.0,
            grid_mm: None,
            attraction_strength: default_attraction_strength(),
            repulsion_strength: default_repulsion_strength(),
            ground_net_weight_scale: default_ground_net_weight_scale(),
            optimize_orientation: true,
            randomize_unlocked: true,
            convergence_tol_mm: default_convergence_tol_mm(),
        }
    }
}

impl ForcePlacementConfig {
    /// Validates all fields and returns structured issues with dotted paths.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if self.max_iterations == 0 || self.max_iterations > MAX_PLACEMENT_ITERATIONS {
            out.push(DfError::invalid(
                "config.max_iterations",
                format!(
                    "must be in 1..={MAX_PLACEMENT_ITERATIONS} (got {})",
                    self.max_iterations
                ),
            ));
        }
        if !self.component_clearance_mm.is_finite() || self.component_clearance_mm < 0.0 {
            out.push(DfError::invalid(
                "config.component_clearance_mm",
                format!(
                    "must be finite and >= 0 mm (got {})",
                    self.component_clearance_mm
                ),
            ));
        }
        if !self.extra_edge_margin_mm.is_finite() || self.extra_edge_margin_mm < 0.0 {
            out.push(DfError::invalid(
                "config.extra_edge_margin_mm",
                format!(
                    "must be finite and >= 0 mm (got {})",
                    self.extra_edge_margin_mm
                ),
            ));
        }
        if self.grid_mm.is_some_and(|g| !g.is_finite() || g <= 0.0) {
            out.push(DfError::invalid(
                "config.grid_mm",
                format!(
                    "must be finite and > 0 mm (got {})",
                    self.grid_mm.unwrap_or(0.0)
                ),
            ));
        }
        if !self.attraction_strength.is_finite() || self.attraction_strength < 0.0 {
            out.push(DfError::invalid(
                "config.attraction_strength",
                format!("must be finite and >= 0 (got {})", self.attraction_strength),
            ));
        }
        if !self.repulsion_strength.is_finite() || self.repulsion_strength <= 0.0 {
            out.push(DfError::invalid(
                "config.repulsion_strength",
                format!("must be finite and > 0 (got {})", self.repulsion_strength),
            ));
        }
        if !self.ground_net_weight_scale.is_finite() || self.ground_net_weight_scale < 0.0 {
            out.push(DfError::invalid(
                "config.ground_net_weight_scale",
                format!(
                    "must be finite and >= 0 (got {})",
                    self.ground_net_weight_scale
                ),
            ));
        }
        if !self.convergence_tol_mm.is_finite() || self.convergence_tol_mm <= 0.0 {
            out.push(DfError::invalid(
                "config.convergence_tol_mm",
                format!(
                    "must be finite and > 0 mm (got {})",
                    self.convergence_tol_mm
                ),
            ));
        }
        out
    }
}

/// Metrics returned by [`Placement::auto_place`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForcePlacementReport {
    pub seed: u64,
    pub iterations: usize,
    pub converged: bool,
    pub initial_hpwl_mm: f64,
    pub final_hpwl_mm: f64,
    pub initial_mst_length_mm: f64,
    pub final_mst_length_mm: f64,
    pub initial_crossings: usize,
    pub final_crossings: usize,
    pub max_final_displacement_mm: f64,
    pub overlap_count: usize,
    pub boundary_violation_count: usize,
}

/// One unrouted point-to-point airwire segment in the rat's nest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RatsNestEdge {
    pub net: String,
    pub from_refdes: String,
    pub from_pin: String,
    pub from_mm: [f64; 2],
    pub to_refdes: String,
    pub to_pin: String,
    pub to_mm: [f64; 2],
    pub length_mm: f64,
    pub manhattan_mm: f64,
}

/// Rat's nest MST and wirelength metrics for one electrical net.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RatsNestNet {
    pub name: String,
    pub is_ground: bool,
    pub pin_count: usize,
    pub edges: Vec<RatsNestEdge>,
    /// Sum of Euclidean MST edge lengths `[mm]`.
    pub mst_length_mm: f64,
    /// Sum of Manhattan (L1) edge lengths along the MST `[mm]`.
    pub manhattan_mst_length_mm: f64,
    /// Half-perimeter wirelength `(max_x - min_x) + (max_y - min_y)` `[mm]`.
    pub hpwl_mm: f64,
}

/// Filtering options for rat's nest construction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatsNestOptions {
    /// Exclude ground nets (`0` / `GND`) from rat's nest edges (e.g. solid ground plane).
    #[serde(default)]
    pub exclude_ground: bool,
    /// Additional net names to exclude (matched case-insensitively).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_nets: Vec<String>,
}

/// Complete rat's nest (unrouted pin-to-pin airwire graph) for a placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RatsNest {
    pub nets: Vec<RatsNestNet>,
    pub total_edges: usize,
    pub total_mst_length_mm: f64,
    pub total_manhattan_length_mm: f64,
    pub total_hpwl_mm: f64,
    /// Count of proper crossings between airwires belonging to distinct nets.
    pub crossing_count: usize,
}

/// Category of a placement rule violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlacementViolationKind {
    OutOfBoard,
    EdgeClearance,
    CutoutOverlap,
    ComponentOverlap,
    InvalidGeometry,
}

/// One structured violation from [`Placement::validate_against_board`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlacementViolation {
    pub kind: PlacementViolationKind,
    pub refdes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_refdes: Option<String>,
    pub actual_mm: f64,
    pub required_mm: f64,
    pub message: String,
}

/// Complete placement state: components with poses/footprints plus net connectivity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub components: Vec<PlacedComponent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nets: Vec<PlacementNet>,
}

/// Versioned standalone `.dfplace.json` placement file envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementFile {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub board_name: String,
    pub placement: Placement,
}

// ---------------------------------------------------------------------------
// Standard IPC-7351-inspired footprint helpers
// ---------------------------------------------------------------------------

/// Standard SMD 0402 2-pin footprint (`1.8 x 1.0 mm` courtyard).
pub fn footprint_smd_0402() -> ComponentFootprint {
    ComponentFootprint {
        package: "SMD-0402".to_string(),
        width_mm: 1.8,
        height_mm: 1.0,
        pins: vec![
            PinOffset {
                name: "1".to_string(),
                offset_mm: [-0.5, 0.0],
            },
            PinOffset {
                name: "2".to_string(),
                offset_mm: [0.5, 0.0],
            },
        ],
    }
}

/// Standard SMD 0603 2-pin footprint (`2.6 x 1.4 mm` courtyard).
pub fn footprint_smd_0603() -> ComponentFootprint {
    ComponentFootprint {
        package: "SMD-0603".to_string(),
        width_mm: 2.6,
        height_mm: 1.4,
        pins: vec![
            PinOffset {
                name: "1".to_string(),
                offset_mm: [-0.8, 0.0],
            },
            PinOffset {
                name: "2".to_string(),
                offset_mm: [0.8, 0.0],
            },
        ],
    }
}

/// Standard SMD 0805 2-pin footprint (`3.2 x 1.8 mm` courtyard).
pub fn footprint_smd_0805() -> ComponentFootprint {
    ComponentFootprint {
        package: "SMD-0805".to_string(),
        width_mm: 3.2,
        height_mm: 1.8,
        pins: vec![
            PinOffset {
                name: "1".to_string(),
                offset_mm: [-0.95, 0.0],
            },
            PinOffset {
                name: "2".to_string(),
                offset_mm: [0.95, 0.0],
            },
        ],
    }
}

/// Standard SOT-23 3-pin transistor/diode footprint (`3.4 x 3.2 mm` courtyard).
pub fn footprint_sot23_3() -> ComponentFootprint {
    ComponentFootprint {
        package: "SOT-23-3".to_string(),
        width_mm: 3.4,
        height_mm: 3.2,
        pins: vec![
            PinOffset {
                name: "1".to_string(),
                offset_mm: [-1.1, 0.95],
            },
            PinOffset {
                name: "2".to_string(),
                offset_mm: [-1.1, -0.95],
            },
            PinOffset {
                name: "3".to_string(),
                offset_mm: [1.1, 0.0],
            },
        ],
    }
}

/// Standard SOIC-8 IC footprint (`6.6 x 5.4 mm` courtyard, `1.27 mm` pin pitch).
pub fn footprint_soic8() -> ComponentFootprint {
    ComponentFootprint {
        package: "SOIC-8".to_string(),
        width_mm: 6.6,
        height_mm: 5.4,
        pins: vec![
            PinOffset {
                name: "1".to_string(),
                offset_mm: [-2.6, 1.905],
            },
            PinOffset {
                name: "2".to_string(),
                offset_mm: [-2.6, 0.635],
            },
            PinOffset {
                name: "3".to_string(),
                offset_mm: [-2.6, -0.635],
            },
            PinOffset {
                name: "4".to_string(),
                offset_mm: [-2.6, -1.905],
            },
            PinOffset {
                name: "5".to_string(),
                offset_mm: [2.6, -1.905],
            },
            PinOffset {
                name: "6".to_string(),
                offset_mm: [2.6, -0.635],
            },
            PinOffset {
                name: "7".to_string(),
                offset_mm: [2.6, 0.635],
            },
            PinOffset {
                name: "8".to_string(),
                offset_mm: [2.6, 1.905],
            },
        ],
    }
}

/// 3 x 3 mm SiPM surface-mount package footprint (e.g. Hamamatsu S14160-3050HS, `3.8 x 3.8 mm`).
pub fn footprint_sipm_3mm() -> ComponentFootprint {
    ComponentFootprint {
        package: "SIPM-3x3".to_string(),
        width_mm: 3.8,
        height_mm: 3.8,
        pins: vec![
            PinOffset {
                name: "K".to_string(),
                offset_mm: [-1.2, 0.0],
            },
            PinOffset {
                name: "A".to_string(),
                offset_mm: [1.2, 0.0],
            },
        ],
    }
}

/// Builds a default courtyard and pin-offset footprint matching every pin of a [`Component`].
pub fn default_footprint_for_component(comp: &Component) -> ComponentFootprint {
    let pin_names: Vec<String> = comp.pins.iter().map(|p| p.name.clone()).collect();
    match comp.kind {
        ComponentKind::Resistor
        | ComponentKind::Capacitor
        | ComponentKind::Inductor
        | ComponentKind::Diode => {
            let p0 = pin_names
                .first()
                .cloned()
                .unwrap_or_else(|| "1".to_string());
            let p1 = pin_names.get(1).cloned().unwrap_or_else(|| "2".to_string());
            ComponentFootprint {
                package: "SMD-0603".to_string(),
                width_mm: 2.6,
                height_mm: 1.4,
                pins: vec![
                    PinOffset {
                        name: p0,
                        offset_mm: [-0.8, 0.0],
                    },
                    PinOffset {
                        name: p1,
                        offset_mm: [0.8, 0.0],
                    },
                ],
            }
        }
        ComponentKind::VoltageSource | ComponentKind::CurrentSource => {
            let p0 = pin_names
                .first()
                .cloned()
                .unwrap_or_else(|| "+".to_string());
            let p1 = pin_names.get(1).cloned().unwrap_or_else(|| "-".to_string());
            ComponentFootprint {
                package: "HDR-2P".to_string(),
                width_mm: 3.6,
                height_mm: 2.4,
                pins: vec![
                    PinOffset {
                        name: p0,
                        offset_mm: [-1.27, 0.0],
                    },
                    PinOffset {
                        name: p1,
                        offset_mm: [1.27, 0.0],
                    },
                ],
            }
        }
        ComponentKind::Bjt => {
            let offsets = [[-1.1, 0.95], [-1.1, -0.95], [1.1, 0.0]];
            let pins = pin_names
                .into_iter()
                .zip(offsets)
                .map(|(name, offset_mm)| PinOffset { name, offset_mm })
                .collect();
            ComponentFootprint {
                package: "SOT-23-3".to_string(),
                width_mm: 3.4,
                height_mm: 3.2,
                pins,
            }
        }
        ComponentKind::Mosfet | ComponentKind::Vcvs | ComponentKind::Vccs => {
            let offsets = [[-1.4, 0.95], [-1.4, -0.95], [1.4, 0.95], [1.4, -0.95]];
            let pins = pin_names
                .into_iter()
                .zip(offsets)
                .map(|(name, offset_mm)| PinOffset { name, offset_mm })
                .collect();
            ComponentFootprint {
                package: "SOIC-4".to_string(),
                width_mm: 4.0,
                height_mm: 3.4,
                pins,
            }
        }
        ComponentKind::Subcircuit => {
            let n = pin_names.len().max(2);
            let rows = n.div_ceil(2);
            let pitch = 1.27;
            let width_mm = 5.4;
            let height_mm = ((rows as f64) * pitch + 1.4).max(3.6);
            let half_span = 0.5 * ((rows.saturating_sub(1)) as f64) * pitch;
            let mut pins = Vec::with_capacity(pin_names.len());
            for (idx, name) in pin_names.into_iter().enumerate() {
                if idx < rows {
                    let y = half_span - (idx as f64) * pitch;
                    pins.push(PinOffset {
                        name,
                        offset_mm: [-2.1, y],
                    });
                } else {
                    let r = idx - rows;
                    let y = -half_span + (r as f64) * pitch;
                    pins.push(PinOffset {
                        name,
                        offset_mm: [2.1, y],
                    });
                }
            }
            ComponentFootprint {
                package: format!("IC-{n}P"),
                width_mm,
                height_mm,
                pins,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Geometry primitives for rotated courtyards, outlines, cutouts, and airwires
// ---------------------------------------------------------------------------

struct LegalContext<'a> {
    board: &'a Board,
    component_clearance_mm: f64,
    req_edge: f64,
    req_hole: f64,
    safe_center: [f64; 2],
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

fn sin_cos_deg(deg: f64) -> (f64, f64) {
    let norm = deg.rem_euclid(360.0);
    if norm.abs() < 1e-12 || (norm - 360.0).abs() < 1e-12 {
        (0.0, 1.0)
    } else if (norm - 90.0).abs() < 1e-12 {
        (1.0, 0.0)
    } else if (norm - 180.0).abs() < 1e-12 {
        (0.0, -1.0)
    } else if (norm - 270.0).abs() < 1e-12 {
        (-1.0, 0.0)
    } else {
        norm.to_radians().sin_cos()
    }
}

fn is_cardinal_deg(deg: f64) -> bool {
    let norm = deg.rem_euclid(90.0);
    norm < 1e-9 || (90.0 - norm) < 1e-9
}

fn normalize_deg(deg: f64) -> f64 {
    let n = deg.rem_euclid(360.0);
    if (360.0 - n).abs() < 1e-12 || n.abs() < 1e-12 {
        0.0
    } else {
        n
    }
}

impl PlacedComponent {
    /// Rotation normalized to `[0, 360)` degrees.
    pub fn normalized_rotation_deg(&self) -> f64 {
        normalize_deg(self.rotation_deg)
    }

    /// Axis-aligned bounding box extents `[width_mm, height_mm]` of the rotated courtyard.
    pub fn effective_size_mm(&self) -> [f64; 2] {
        let (s, c) = sin_cos_deg(self.rotation_deg);
        let w = self.footprint.width_mm.abs();
        let h = self.footprint.height_mm.abs();
        [w * c.abs() + h * s.abs(), w * s.abs() + h * c.abs()]
    }

    /// Axis-aligned bounding box `(min_mm, max_mm)` of the rotated courtyard.
    pub fn aabb_mm(&self) -> ([f64; 2], [f64; 2]) {
        let [ew, eh] = self.effective_size_mm();
        let hx = 0.5 * ew;
        let hy = 0.5 * eh;
        (
            [self.position_mm[0] - hx, self.position_mm[1] - hy],
            [self.position_mm[0] + hx, self.position_mm[1] + hy],
        )
    }

    /// Exact 4 courtyard corners in counter-clockwise order `[mm]`.
    pub fn courtyard_corners_mm(&self) -> [[f64; 2]; 4] {
        let (s, c) = sin_cos_deg(self.rotation_deg);
        let ux = [c, s];
        let uy = [-s, c];
        let hx = 0.5 * self.footprint.width_mm;
        let hy = 0.5 * self.footprint.height_mm;
        let [cx, cy] = self.position_mm;
        let pt = |sx: f64, sy: f64| {
            [
                cx + sx * hx * ux[0] + sy * hy * uy[0],
                cy + sx * hx * ux[1] + sy * hy * uy[1],
            ]
        };
        [pt(-1.0, -1.0), pt(1.0, -1.0), pt(1.0, 1.0), pt(-1.0, 1.0)]
    }

    /// Transforms a local `[dx, dy]` offset into board world coordinates `[mm]`
    /// (mirroring local X when `side == BoardSide::Bottom`, then rotating CCW and translating).
    pub fn local_to_world_mm(&self, local_mm: [f64; 2]) -> [f64; 2] {
        let mx = match self.side {
            BoardSide::Top => local_mm[0],
            BoardSide::Bottom => -local_mm[0],
        };
        let my = local_mm[1];
        let (s, c) = sin_cos_deg(self.rotation_deg);
        [
            self.position_mm[0] + mx * c - my * s,
            self.position_mm[1] + mx * s + my * c,
        ]
    }

    /// World coordinates `[mm]` of `pin_name` (falls back to component center if unlisted).
    pub fn pin_world_position_mm(&self, pin_name: &str) -> [f64; 2] {
        let local = self
            .footprint
            .pins
            .iter()
            .find(|p| p.name == pin_name || p.name.eq_ignore_ascii_case(pin_name))
            .map_or([0.0, 0.0], |p| p.offset_mm);
        self.local_to_world_mm(local)
    }

    /// World coordinates `[mm]` of all pins listed on this component's footprint.
    pub fn all_pin_world_positions_mm(&self) -> Vec<(String, [f64; 2])> {
        self.footprint
            .pins
            .iter()
            .map(|p| (p.name.clone(), self.local_to_world_mm(p.offset_mm)))
            .collect()
    }

    fn has_valid_geometry(&self) -> bool {
        is_finite_pt(self.position_mm)
            && self.rotation_deg.is_finite()
            && self.footprint.width_mm.is_finite()
            && self.footprint.width_mm > 0.0
            && self.footprint.height_mm.is_finite()
            && self.footprint.height_mm > 0.0
            && self
                .footprint
                .pins
                .iter()
                .all(|p| is_finite_pt(p.offset_mm))
    }
}

/// Signed distance `[mm]` from point `pt` to component OBB (`< 0` inside, `> 0` outside).
fn obb_signed_distance(comp: &PlacedComponent, pt: [f64; 2]) -> f64 {
    let (s, c) = sin_cos_deg(comp.rotation_deg);
    let dx = pt[0] - comp.position_mm[0];
    let dy = pt[1] - comp.position_mm[1];
    let lx = dx * c + dy * s;
    let ly = -dx * s + dy * c;
    let hx = 0.5 * comp.footprint.width_mm;
    let hy = 0.5 * comp.footprint.height_mm;
    let qx = lx.abs() - hx;
    let qy = ly.abs() - hy;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)
}

/// Unit vector pushing `comp` away from `pt` (shortest normal from `pt` to `comp` OBB).
fn obb_push_away_dir(comp: &PlacedComponent, pt: [f64; 2]) -> [f64; 2] {
    let (s, c) = sin_cos_deg(comp.rotation_deg);
    let dx = pt[0] - comp.position_mm[0];
    let dy = pt[1] - comp.position_mm[1];
    let lx = dx * c + dy * s;
    let ly = -dx * s + dy * c;
    let hx = 0.5 * comp.footprint.width_mm;
    let hy = 0.5 * comp.footprint.height_mm;
    let clx = lx.clamp(-hx, hx);
    let cly = ly.clamp(-hy, hy);
    let nlx = clx - lx;
    let nly = cly - ly;
    let nlen = nlx.hypot(nly);
    if nlen > 1e-9 {
        let wx = nlx * c - nly * s;
        let wy = nlx * s + nly * c;
        let wlen = wx.hypot(wy).max(1e-12);
        return [wx / wlen, wy / wlen];
    }
    let away_x = comp.position_mm[0] - pt[0];
    let away_y = comp.position_mm[1] - pt[1];
    let alen = away_x.hypot(away_y);
    if alen > 1e-9 {
        [away_x / alen, away_y / alen]
    } else {
        [1.0, 0.0]
    }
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

fn segments_properly_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let eps = 1e-9;
    if a[0].max(b[0]) <= c[0].min(d[0]) + eps
        || c[0].max(d[0]) <= a[0].min(b[0]) + eps
        || a[1].max(b[1]) <= c[1].min(d[1]) + eps
        || c[1].max(d[1]) <= a[1].min(b[1]) + eps
    {
        return false;
    }
    if dist2(a, c) <= eps || dist2(a, d) <= eps || dist2(b, c) <= eps || dist2(b, d) <= eps {
        return false;
    }
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    let tol_ab = eps * dist2(a, b).max(1.0);
    let tol_cd = eps * dist2(c, d).max(1.0);
    ((o1 > tol_ab && o2 < -tol_ab) || (o1 < -tol_ab && o2 > tol_ab))
        && ((o3 > tol_cd && o4 < -tol_cd) || (o3 < -tol_cd && o4 > tol_cd))
}

fn project_poly_on_axis(pts: &[[f64; 2]], axis: [f64; 2]) -> (f64, f64) {
    let mut mn = f64::INFINITY;
    let mut mx = f64::NEG_INFINITY;
    for &p in pts {
        let v = p[0] * axis[0] + p[1] * axis[1];
        mn = mn.min(v);
        mx = mx.max(v);
    }
    (mn, mx)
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

/// Signed separation `[mm]` between two components' courtyards (`> 0` gap, `<= 0` overlap depth).
fn components_signed_separation_mm(a: &PlacedComponent, b: &PlacedComponent) -> f64 {
    if is_cardinal_deg(a.rotation_deg) && is_cardinal_deg(b.rotation_deg) {
        let [wa, ha] = a.effective_size_mm();
        let [wb, hb] = b.effective_size_mm();
        let gap_x = (a.position_mm[0] - b.position_mm[0]).abs() - 0.5 * (wa + wb);
        let gap_y = (a.position_mm[1] - b.position_mm[1]).abs() - 0.5 * (ha + hb);
        if gap_x >= 0.0 || gap_y >= 0.0 {
            return gap_x.max(0.0).hypot(gap_y.max(0.0));
        }
        return gap_x.max(gap_y);
    }

    let ca = a.courtyard_corners_mm();
    let cb = b.courtyard_corners_mm();
    let (sa, csa) = sin_cos_deg(a.rotation_deg);
    let (sb, csb) = sin_cos_deg(b.rotation_deg);
    let axes = [[csa, sa], [-sa, csa], [csb, sb], [-sb, csb]];

    let mut min_overlap = f64::INFINITY;
    for ax in axes {
        let (mina, maxa) = project_poly_on_axis(&ca, ax);
        let (minb, maxb) = project_poly_on_axis(&cb, ax);
        let ov = maxa.min(maxb) - mina.max(minb);
        if ov <= 0.0 {
            let mut min_d = f64::INFINITY;
            for &p in &ca {
                min_d = min_d.min(polygon_min_edge_dist(p, &cb));
            }
            for &p in &cb {
                min_d = min_d.min(polygon_min_edge_dist(p, &ca));
            }
            return min_d;
        }
        min_overlap = min_overlap.min(ov);
    }
    -min_overlap
}

/// Signed inward clearance `[mm]` from `comp`'s courtyard to the board outer outline
/// (`> 0` strictly inside, `<= 0` touching or extending outside the board).
fn outline_clearance_for_component(outline: &BoardOutline, comp: &PlacedComponent) -> f64 {
    let corners = comp.courtyard_corners_mm();
    match outline {
        BoardOutline::Rectangle { .. } => corners
            .iter()
            .map(|&p| outline.signed_inward_clearance_mm(p))
            .fold(f64::INFINITY, f64::min),
        BoardOutline::Polygon { points_mm } => {
            let mut min_clr = outline.signed_inward_clearance_mm(comp.position_mm);
            for i in 0..4 {
                let c0 = corners[i];
                let c1 = corners[(i + 1) % 4];
                min_clr = min_clr.min(outline.signed_inward_clearance_mm(c0));
                let mid = [0.5 * (c0[0] + c1[0]), 0.5 * (c0[1] + c1[1])];
                min_clr = min_clr.min(outline.signed_inward_clearance_mm(mid));
            }
            if min_clr <= 0.0 {
                return min_clr;
            }
            let n = points_mm.len();
            for &ov in points_mm {
                min_clr = min_clr.min(obb_signed_distance(comp, ov));
            }
            if min_clr <= 0.0 {
                return min_clr;
            }
            for i in 0..4 {
                let q0 = corners[i];
                let q1 = corners[(i + 1) % 4];
                for j in 0..n {
                    let p0 = points_mm[j];
                    let p1 = points_mm[(j + 1) % n];
                    if segments_intersect_inclusive(q0, q1, p0, p1) {
                        return -1e-4;
                    }
                }
            }
            min_clr
        }
    }
}

/// Signed distance `[mm]` between `comp`'s courtyard and a board cutout
/// (`> 0` clear of cutout, `<= 0` touching or overlapping cutout).
fn cutout_clearance_for_component(cutout: &BoardCutout, comp: &PlacedComponent) -> f64 {
    match cutout {
        BoardCutout::Hole {
            center_mm,
            diameter_mm,
            ..
        } => obb_signed_distance(comp, *center_mm) - 0.5 * diameter_mm,
        BoardCutout::Slot {
            origin_mm: [x, y],
            width_mm: w,
            height_mm: h,
            ..
        } => {
            let slot_comp = PlacedComponent {
                refdes: String::new(),
                position_mm: [x + 0.5 * w, y + 0.5 * h],
                rotation_deg: 0.0,
                side: BoardSide::Top,
                locked: true,
                footprint: ComponentFootprint {
                    package: String::new(),
                    width_mm: *w,
                    height_mm: *h,
                    pins: Vec::new(),
                },
            };
            components_signed_separation_mm(comp, &slot_comp)
        }
        BoardCutout::Polygon { points_mm, .. } => {
            if points_mm.len() < 3 {
                return f64::INFINITY;
            }
            let corners = comp.courtyard_corners_mm();
            let mut min_d = f64::INFINITY;
            for &v in points_mm {
                let d = obb_signed_distance(comp, v);
                if d <= 0.0 {
                    return d;
                }
                min_d = min_d.min(d);
            }
            if point_in_polygon(comp.position_mm, points_mm) {
                return -polygon_min_edge_dist(comp.position_mm, points_mm);
            }
            for &c in &corners {
                if point_in_polygon(c, points_mm) {
                    return -polygon_min_edge_dist(c, points_mm);
                }
                min_d = min_d.min(polygon_min_edge_dist(c, points_mm));
            }
            let n = points_mm.len();
            for i in 0..4 {
                let q0 = corners[i];
                let q1 = corners[(i + 1) % 4];
                for j in 0..n {
                    let p0 = points_mm[j];
                    let p1 = points_mm[(j + 1) % n];
                    if segments_intersect_inclusive(q0, q1, p0, p1) {
                        return -1e-4;
                    }
                }
            }
            min_d
        }
    }
}

fn hole_clearance_req(board: &Board, extra_margin_mm: f64) -> f64 {
    let r = board.design_rules();
    r.edge_clearance_mm.max(r.min_hole_to_copper_mm) + extra_margin_mm
}

fn edge_clearance_req(board: &Board, extra_margin_mm: f64) -> f64 {
    board.design_rules().edge_clearance_mm + extra_margin_mm
}

/// Finds a deep interior point inside `board` (handles concave outlines and central cutouts).
fn find_safe_board_point(board: &Board) -> [f64; 2] {
    let (mn, mx) = board.bounds_mm();
    let mut best = [0.5 * (mn[0] + mx[0]), 0.5 * (mn[1] + mx[1])];
    let mut best_clr = board.config().signed_clearance_mm(best);
    let w = mx[0] - mn[0];
    let h = mx[1] - mn[1];
    for ix in 1..=15 {
        let x = mn[0] + w * (ix as f64) / 16.0;
        for iy in 1..=15 {
            let y = mn[1] + h * (iy as f64) / 16.0;
            let clr = board.config().signed_clearance_mm([x, y]);
            if clr > best_clr {
                best_clr = clr;
                best = [x, y];
            }
        }
    }
    best
}

fn clamp_to_outer_outline(ctx: &LegalContext<'_>, comp: &mut PlacedComponent) {
    let [ew, eh] = comp.effective_size_mm();
    let hx = 0.5 * ew;
    let hy = 0.5 * eh;
    let (mn, mx) = ctx.board.bounds_mm();

    let lo_x = mn[0] + ctx.req_edge + hx;
    let hi_x = mx[0] - ctx.req_edge - hx;
    let lo_y = mn[1] + ctx.req_edge + hy;
    let hi_y = mx[1] - ctx.req_edge - hy;

    comp.position_mm[0] = if lo_x <= hi_x {
        comp.position_mm[0].clamp(lo_x, hi_x)
    } else {
        0.5 * (lo_x + hi_x)
    };
    comp.position_mm[1] = if lo_y <= hi_y {
        comp.position_mm[1].clamp(lo_y, hi_y)
    } else {
        0.5 * (lo_y + hi_y)
    };

    match ctx.board.outline() {
        BoardOutline::Rectangle {
            origin_mm,
            width_mm,
            height_mm,
            corner_radius_mm,
        } => {
            let r = corner_radius_mm.clamp(0.0, 0.5 * width_mm.min(*height_mm));
            if r <= 1e-12 {
                return;
            }
            let x0 = origin_mm[0];
            let y0 = origin_mm[1];
            let x1 = x0 + width_mm;
            let y1 = y0 + height_mm;
            let arc_centers = [
                [x0 + r, y0 + r],
                [x1 - r, y0 + r],
                [x1 - r, y1 - r],
                [x0 + r, y1 - r],
            ];
            for _ in 0..4 {
                let corners = comp.courtyard_corners_mm();
                let mut worst_deficit = 0.0_f64;
                let mut push = [0.0_f64; 2];
                for &pt in &corners {
                    let clr = ctx.board.outline().signed_inward_clearance_mm(pt);
                    let deficit = ctx.req_edge - clr;
                    if deficit > worst_deficit {
                        worst_deficit = deficit;
                        let nearest_arc = arc_centers
                            .iter()
                            .min_by(|a, b| dist2(pt, **a).total_cmp(&dist2(pt, **b)))
                            .copied()
                            .unwrap_or(ctx.safe_center);
                        let dx = nearest_arc[0] - pt[0];
                        let dy = nearest_arc[1] - pt[1];
                        let len = dx.hypot(dy);
                        if len > 1e-9 {
                            push = [dx / len, dy / len];
                        } else {
                            let sx = ctx.safe_center[0] - comp.position_mm[0];
                            let sy = ctx.safe_center[1] - comp.position_mm[1];
                            let slen = sx.hypot(sy).max(1e-9);
                            push = [sx / slen, sy / slen];
                        }
                    }
                }
                if worst_deficit <= 1e-6 {
                    break;
                }
                comp.position_mm[0] += (worst_deficit + 1e-4) * push[0];
                comp.position_mm[1] += (worst_deficit + 1e-4) * push[1];
            }
        }
        BoardOutline::Polygon { .. } => {
            if outline_clearance_for_component(ctx.board.outline(), comp) >= ctx.req_edge - 1e-6 {
                return;
            }
            let orig = comp.position_mm;
            let mut probe = comp.clone();
            probe.position_mm = ctx.safe_center;
            if outline_clearance_for_component(ctx.board.outline(), &probe) < ctx.req_edge - 1e-6 {
                comp.position_mm = ctx.safe_center;
                return;
            }
            let mut lo = 0.0_f64;
            let mut hi = 1.0_f64;
            for _ in 0..16 {
                let mid = 0.5 * (lo + hi);
                probe.position_mm = [
                    orig[0] + mid * (ctx.safe_center[0] - orig[0]),
                    orig[1] + mid * (ctx.safe_center[1] - orig[1]),
                ];
                if outline_clearance_for_component(ctx.board.outline(), &probe)
                    >= ctx.req_edge + 1e-4
                {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            comp.position_mm = [
                orig[0] + hi * (ctx.safe_center[0] - orig[0]),
                orig[1] + hi * (ctx.safe_center[1] - orig[1]),
            ];
        }
    }
}

fn push_out_of_cutouts(ctx: &LegalContext<'_>, comp: &mut PlacedComponent) {
    for _ in 0..4 {
        let mut moved = false;
        for cut in ctx.board.cutouts() {
            let req = match cut {
                BoardCutout::Hole { .. } => ctx.req_hole,
                BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => ctx.req_edge,
            };
            let clr = cutout_clearance_for_component(cut, comp);
            if clr >= req - 1e-6 {
                continue;
            }
            let deficit = req - clr + 1e-4;
            let dir = match cut {
                BoardCutout::Hole { center_mm, .. } => obb_push_away_dir(comp, *center_mm),
                BoardCutout::Slot {
                    origin_mm: [x, y],
                    width_mm: w,
                    height_mm: h,
                    ..
                } => {
                    let scx = x + 0.5 * w;
                    let scy = y + 0.5 * h;
                    let [ew, eh] = comp.effective_size_mm();
                    let dx = comp.position_mm[0] - scx;
                    let dy = comp.position_mm[1] - scy;
                    let pen_x = 0.5 * (ew + w) + req - dx.abs();
                    let pen_y = 0.5 * (eh + h) + req - dy.abs();
                    if pen_x < pen_y {
                        [if dx >= 0.0 { 1.0 } else { -1.0 }, 0.0]
                    } else {
                        [0.0, if dy >= 0.0 { 1.0 } else { -1.0 }]
                    }
                }
                BoardCutout::Polygon { points_mm, .. } => {
                    let n = points_mm.len().max(1) as f64;
                    let cx: f64 = points_mm.iter().map(|p| p[0]).sum::<f64>() / n;
                    let cy: f64 = points_mm.iter().map(|p| p[1]).sum::<f64>() / n;
                    obb_push_away_dir(comp, [cx, cy])
                }
            };
            comp.position_mm[0] += deficit * dir[0];
            comp.position_mm[1] += deficit * dir[1];
            clamp_to_outer_outline(ctx, comp);
            moved = true;
        }
        if !moved {
            break;
        }
    }
}

fn project_component_into_board(ctx: &LegalContext<'_>, comp: &mut PlacedComponent) {
    clamp_to_outer_outline(ctx, comp);
    push_out_of_cutouts(ctx, comp);
}

fn component_fits_board(ctx: &LegalContext<'_>, comp: &PlacedComponent) -> bool {
    if outline_clearance_for_component(ctx.board.outline(), comp) < ctx.req_edge - 1e-6 {
        return false;
    }
    for cut in ctx.board.cutouts() {
        let req = match cut {
            BoardCutout::Hole { .. } => ctx.req_hole,
            BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => ctx.req_edge,
        };
        if cutout_clearance_for_component(cut, comp) < req - 1e-6 {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Placement construction, manual editing, validation, rat's nest, auto-place
// ---------------------------------------------------------------------------

impl Placement {
    /// Validates and constructs a [`Placement`] from components and nets.
    pub fn new(
        components: Vec<PlacedComponent>,
        nets: Vec<PlacementNet>,
    ) -> Result<Self, Vec<DfError>> {
        let mut p = Self { components, nets };
        for c in &mut p.components {
            if c.rotation_deg.is_finite() {
                c.rotation_deg = normalize_deg(c.rotation_deg);
            }
        }
        let issues = p.structural_issues();
        if issues.is_empty() {
            Ok(p)
        } else {
            Err(issues)
        }
    }

    /// Creates an initial placement from top-level components and nets of a [`Schematic`]
    /// using default footprints derived from each component's [`ComponentKind`].
    pub fn from_schematic(sch: &Schematic) -> Result<Self, Vec<DfError>> {
        Self::from_schematic_with_footprints(sch, &BTreeMap::new())
    }

    /// Creates an initial placement from a [`Schematic`] with optional per-refdes footprint
    /// overrides (case-insensitive lookup; falls back to [`default_footprint_for_component`]).
    pub fn from_schematic_with_footprints(
        sch: &Schematic,
        footprints: &BTreeMap<String, ComponentFootprint>,
    ) -> Result<Self, Vec<DfError>> {
        Self::from_components_slice(&sch.components, footprints)
    }

    /// Creates an initial placement from the components inside a SPICE [`Subckt`].
    pub fn from_subckt(
        subckt: &Subckt,
        footprints: &BTreeMap<String, ComponentFootprint>,
    ) -> Result<Self, Vec<DfError>> {
        Self::from_components_slice(&subckt.components, footprints)
    }

    fn from_components_slice(
        comps: &[Component],
        footprints: &BTreeMap<String, ComponentFootprint>,
    ) -> Result<Self, Vec<DfError>> {
        let fp_ci: BTreeMap<String, &ComponentFootprint> = footprints
            .iter()
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v))
            .collect();
        let placed: Vec<PlacedComponent> = comps
            .iter()
            .map(|c| {
                let fp = fp_ci
                    .get(&c.refdes.trim().to_ascii_lowercase())
                    .map(|f| (*f).clone())
                    .unwrap_or_else(|| default_footprint_for_component(c));
                PlacedComponent {
                    refdes: c.refdes.clone(),
                    position_mm: [0.0, 0.0],
                    rotation_deg: 0.0,
                    side: BoardSide::Top,
                    locked: false,
                    footprint: fp,
                }
            })
            .collect();
        let nets: Vec<PlacementNet> = nets_of(comps)
            .into_iter()
            .map(|n| PlacementNet {
                name: n.name,
                is_ground: n.is_ground,
                weight: 1.0,
                pins: n.pins,
            })
            .collect();
        Self::new(placed, nets)
    }

    /// Parses and validates a standalone `.dfplace.json` ([`PlacementFile`]) string.
    pub fn from_file_json(text: &str) -> Result<Self, String> {
        let file: PlacementFile =
            serde_json::from_str(text).map_err(|e| format!("Invalid .dfplace.json file: {e}"))?;
        if file.schema_version != PCB_PLACEMENT_SCHEMA_VERSION {
            return Err(format!(
                "schema_version: unsupported PCB placement schema_version '{}' \
                 (expected '{PCB_PLACEMENT_SCHEMA_VERSION}')",
                file.schema_version
            ));
        }
        Self::new(file.placement.components, file.placement.nets).map_err(|e| join_errors(&e))
    }

    /// Wraps this placement in a versioned [`PlacementFile`] envelope.
    pub fn to_placement_file(&self, board_name: impl Into<String>) -> PlacementFile {
        PlacementFile {
            schema_version: PCB_PLACEMENT_SCHEMA_VERSION.to_string(),
            board_name: board_name.into(),
            placement: self.clone(),
        }
    }

    /// Serializes this placement as a pretty-printed standalone `.dfplace.json` string.
    pub fn to_file_json_pretty(&self, board_name: impl Into<String>) -> Result<String, String> {
        let mut s = serde_json::to_string_pretty(&self.to_placement_file(board_name))
            .map_err(|e| format!("Failed serializing PCB placement: {e}"))?;
        s.push('\n');
        Ok(s)
    }

    /// Structural validation of component metadata, footprints, poses, and net definitions.
    pub fn structural_issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for (i, c) in self.components.iter().enumerate() {
            let base = format!("components[{i}]");
            let trimmed = c.refdes.trim();
            if trimmed.is_empty() {
                out.push(DfError::invalid(
                    format!("{base}.refdes"),
                    "refdes must not be empty",
                ));
            } else if !seen.insert(trimmed.to_ascii_lowercase()) {
                out.push(DfError::invalid(
                    format!("{base}.refdes"),
                    format!("duplicate refdes '{}'", c.refdes),
                ));
            }
            if !is_finite_pt(c.position_mm) {
                out.push(DfError::invalid(
                    format!("{base}.position_mm"),
                    "position coordinates must be finite",
                ));
            }
            if !c.rotation_deg.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.rotation_deg"),
                    "rotation_deg must be finite",
                ));
            }
            if !c.footprint.width_mm.is_finite() || c.footprint.width_mm <= 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.footprint.width_mm"),
                    format!("must be finite and > 0 mm (got {})", c.footprint.width_mm),
                ));
            }
            if !c.footprint.height_mm.is_finite() || c.footprint.height_mm <= 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.footprint.height_mm"),
                    format!("must be finite and > 0 mm (got {})", c.footprint.height_mm),
                ));
            }
            for (pi, pin) in c.footprint.pins.iter().enumerate() {
                if pin.name.trim().is_empty() {
                    out.push(DfError::invalid(
                        format!("{base}.footprint.pins[{pi}].name"),
                        "pin name must not be empty",
                    ));
                }
                if !is_finite_pt(pin.offset_mm) {
                    out.push(DfError::invalid(
                        format!("{base}.footprint.pins[{pi}].offset_mm"),
                        "pin offset coordinates must be finite",
                    ));
                }
            }
        }
        for (ni, net) in self.nets.iter().enumerate() {
            let base = format!("nets[{ni}]");
            if net.name.trim().is_empty() {
                out.push(DfError::invalid(
                    format!("{base}.name"),
                    "net name must not be empty",
                ));
            }
            if !net.weight.is_finite() || net.weight < 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.weight"),
                    format!("must be finite and >= 0 (got {})", net.weight),
                ));
            }
        }
        out
    }

    fn find_index(&self, refdes: &str) -> Option<usize> {
        let needle = refdes.trim();
        self.components
            .iter()
            .position(|c| c.refdes == needle)
            .or_else(|| {
                self.components
                    .iter()
                    .position(|c| c.refdes.eq_ignore_ascii_case(needle))
            })
    }

    /// Looks up a placed component by reference designator (exact, then case-insensitive).
    pub fn component(&self, refdes: &str) -> Option<&PlacedComponent> {
        self.find_index(refdes).map(|i| &self.components[i])
    }

    /// Mutable lookup of a placed component by reference designator.
    pub fn component_mut(&mut self, refdes: &str) -> Option<&mut PlacedComponent> {
        self.find_index(refdes).map(|i| &mut self.components[i])
    }

    /// Applies one [`ManualPlacement`] override (position, rotation, side, lock state).
    pub fn place_manual(&mut self, spec: &ManualPlacement) -> Result<(), DfError> {
        if !is_finite_pt(spec.position_mm) {
            return Err(DfError::invalid(
                format!("manual.{}.position_mm", spec.refdes),
                "manual position coordinates must be finite",
            ));
        }
        if !spec.rotation_deg.is_finite() {
            return Err(DfError::invalid(
                format!("manual.{}.rotation_deg", spec.refdes),
                "manual rotation_deg must be finite",
            ));
        }
        let Some(comp) = self.component_mut(&spec.refdes) else {
            return Err(DfError::invalid(
                format!("manual.{}", spec.refdes),
                format!("unknown component refdes '{}'", spec.refdes),
            ));
        };
        comp.position_mm = spec.position_mm;
        comp.rotation_deg = normalize_deg(spec.rotation_deg);
        comp.side = spec.side;
        comp.locked = spec.locked;
        Ok(())
    }

    /// Validates and applies a slice of [`ManualPlacement`] overrides atomically.
    pub fn apply_manual_placements(
        &mut self,
        specs: &[ManualPlacement],
    ) -> Result<(), Vec<DfError>> {
        let mut issues = Vec::new();
        for (i, s) in specs.iter().enumerate() {
            if !is_finite_pt(s.position_mm) {
                issues.push(DfError::invalid(
                    format!("manual[{i}].position_mm"),
                    format!("'{}' has non-finite position coordinates", s.refdes),
                ));
            }
            if !s.rotation_deg.is_finite() {
                issues.push(DfError::invalid(
                    format!("manual[{i}].rotation_deg"),
                    format!("'{}' has non-finite rotation_deg", s.refdes),
                ));
            }
            if self.find_index(&s.refdes).is_none() {
                issues.push(DfError::invalid(
                    format!("manual[{i}].refdes"),
                    format!("unknown component refdes '{}'", s.refdes),
                ));
            }
        }
        if !issues.is_empty() {
            return Err(issues);
        }
        for s in specs {
            if let Some(comp) = self.component_mut(&s.refdes) {
                comp.position_mm = s.position_mm;
                comp.rotation_deg = normalize_deg(s.rotation_deg);
                comp.side = s.side;
                comp.locked = s.locked;
            }
        }
        Ok(())
    }

    /// Moves a single component to an explicit board coordinate `[x, y]` `[mm]`.
    pub fn move_component(&mut self, refdes: &str, position_mm: [f64; 2]) -> Result<(), DfError> {
        if !is_finite_pt(position_mm) {
            return Err(DfError::invalid(
                format!("components.{refdes}.position_mm"),
                "position coordinates must be finite",
            ));
        }
        let Some(comp) = self.component_mut(refdes) else {
            return Err(DfError::invalid(
                format!("components.{refdes}"),
                format!("unknown component refdes '{refdes}'"),
            ));
        };
        comp.position_mm = position_mm;
        Ok(())
    }

    /// Translates a single component by `[dx, dy]` `[mm]`.
    pub fn translate_component(&mut self, refdes: &str, delta_mm: [f64; 2]) -> Result<(), DfError> {
        if !is_finite_pt(delta_mm) {
            return Err(DfError::invalid(
                format!("components.{refdes}.delta_mm"),
                "translation delta must be finite",
            ));
        }
        let Some(comp) = self.component_mut(refdes) else {
            return Err(DfError::invalid(
                format!("components.{refdes}"),
                format!("unknown component refdes '{refdes}'"),
            ));
        };
        comp.position_mm[0] += delta_mm[0];
        comp.position_mm[1] += delta_mm[1];
        Ok(())
    }

    /// Sets a component's counter-clockwise rotation `[deg]` (normalized to `[0, 360)`).
    pub fn rotate_component(&mut self, refdes: &str, rotation_deg: f64) -> Result<(), DfError> {
        if !rotation_deg.is_finite() {
            return Err(DfError::invalid(
                format!("components.{refdes}.rotation_deg"),
                "rotation_deg must be finite",
            ));
        }
        let Some(comp) = self.component_mut(refdes) else {
            return Err(DfError::invalid(
                format!("components.{refdes}"),
                format!("unknown component refdes '{refdes}'"),
            ));
        };
        comp.rotation_deg = normalize_deg(rotation_deg);
        Ok(())
    }

    /// Moves a component to `BoardSide::Top` or `BoardSide::Bottom`.
    pub fn set_side(&mut self, refdes: &str, side: BoardSide) -> Result<(), DfError> {
        let Some(comp) = self.component_mut(refdes) else {
            return Err(DfError::invalid(
                format!("components.{refdes}"),
                format!("unknown component refdes '{refdes}'"),
            ));
        };
        comp.side = side;
        Ok(())
    }

    /// Locks or unlocks a component against force-directed auto-placement.
    pub fn set_locked(&mut self, refdes: &str, locked: bool) -> Result<(), DfError> {
        let Some(comp) = self.component_mut(refdes) else {
            return Err(DfError::invalid(
                format!("components.{refdes}"),
                format!("unknown component refdes '{refdes}'"),
            ));
        };
        comp.locked = locked;
        Ok(())
    }

    /// Adjusts the relative spring attraction weight of `net_name` (case-insensitive).
    pub fn set_net_weight(&mut self, net_name: &str, weight: f64) -> Result<(), DfError> {
        if !weight.is_finite() || weight < 0.0 {
            return Err(DfError::invalid(
                format!("nets.{net_name}.weight"),
                format!("net weight must be finite and >= 0 (got {weight})"),
            ));
        }
        let needle = net_name.trim();
        let Some(net) = self
            .nets
            .iter_mut()
            .find(|n| n.name == needle || n.name.eq_ignore_ascii_case(needle))
        else {
            return Err(DfError::invalid(
                format!("nets.{net_name}"),
                format!("unknown net '{net_name}'"),
            ));
        };
        net.weight = weight;
        Ok(())
    }

    /// Snaps component centers onto a uniform Cartesian grid of pitch `grid_mm` `[mm]`.
    pub fn snap_to_grid(&mut self, grid_mm: f64, include_locked: bool) -> Result<(), DfError> {
        if !grid_mm.is_finite() || grid_mm <= 0.0 {
            return Err(DfError::invalid(
                "grid_mm",
                format!("grid pitch must be finite and > 0 mm (got {grid_mm})"),
            ));
        }
        for c in &mut self.components {
            if c.locked && !include_locked {
                continue;
            }
            if is_finite_pt(c.position_mm) {
                c.position_mm[0] = (c.position_mm[0] / grid_mm).round() * grid_mm;
                c.position_mm[1] = (c.position_mm[1] / grid_mm).round() * grid_mm;
            }
        }
        Ok(())
    }

    /// Checks every component against board outline, edge clearance, cutouts, and same-side
    /// courtyard-to-courtyard clearance (`component_clearance_mm`).
    pub fn validate_against_board(
        &self,
        board: &Board,
        component_clearance_mm: f64,
    ) -> Vec<PlacementViolation> {
        let mut out = Vec::new();
        let clr_req = if component_clearance_mm.is_finite() && component_clearance_mm >= 0.0 {
            component_clearance_mm
        } else {
            out.push(PlacementViolation {
                kind: PlacementViolationKind::InvalidGeometry,
                refdes: String::new(),
                other_refdes: None,
                actual_mm: component_clearance_mm,
                required_mm: 0.0,
                message: format!(
                    "component_clearance_mm must be finite and >= 0 (got {component_clearance_mm})"
                ),
            });
            0.0
        };

        let req_edge = edge_clearance_req(board, 0.0);
        let req_hole = hole_clearance_req(board, 0.0);
        let valid_flags: Vec<bool> = self
            .components
            .iter()
            .map(PlacedComponent::has_valid_geometry)
            .collect();

        for (i, comp) in self.components.iter().enumerate() {
            if !valid_flags[i] {
                out.push(PlacementViolation {
                    kind: PlacementViolationKind::InvalidGeometry,
                    refdes: comp.refdes.clone(),
                    other_refdes: None,
                    actual_mm: f64::NAN,
                    required_mm: 0.0,
                    message: format!(
                        "component '{}' has non-finite pose or non-positive footprint dimensions",
                        comp.refdes
                    ),
                });
                continue;
            }

            let out_clr = outline_clearance_for_component(board.outline(), comp);
            if out_clr < -1e-6 {
                out.push(PlacementViolation {
                    kind: PlacementViolationKind::OutOfBoard,
                    refdes: comp.refdes.clone(),
                    other_refdes: None,
                    actual_mm: out_clr,
                    required_mm: req_edge,
                    message: format!(
                        "component '{}' extends outside board outline (clearance {out_clr:.4} mm)",
                        comp.refdes
                    ),
                });
            } else if out_clr < req_edge - 1e-6 {
                out.push(PlacementViolation {
                    kind: PlacementViolationKind::EdgeClearance,
                    refdes: comp.refdes.clone(),
                    other_refdes: None,
                    actual_mm: out_clr,
                    required_mm: req_edge,
                    message: format!(
                        "component '{}' edge clearance {out_clr:.4} mm < required {req_edge:.4} mm",
                        comp.refdes
                    ),
                });
            }

            for (ci, cut) in board.cutouts().iter().enumerate() {
                let req = match cut {
                    BoardCutout::Hole { .. } => req_hole,
                    BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => req_edge,
                };
                let c_clr = cutout_clearance_for_component(cut, comp);
                if c_clr < req - 1e-6 {
                    out.push(PlacementViolation {
                        kind: PlacementViolationKind::CutoutOverlap,
                        refdes: comp.refdes.clone(),
                        other_refdes: None,
                        actual_mm: c_clr,
                        required_mm: req,
                        message: format!(
                            "component '{}' clearance to cutouts[{ci}] is {c_clr:.4} mm \
                             < required {req:.4} mm",
                            comp.refdes
                        ),
                    });
                }
            }
        }

        for i in 0..self.components.len() {
            if !valid_flags[i] {
                continue;
            }
            for j in (i + 1)..self.components.len() {
                if !valid_flags[j] || self.components[i].side != self.components[j].side {
                    continue;
                }
                let sep = components_signed_separation_mm(&self.components[i], &self.components[j]);
                if sep < clr_req - 1e-6 {
                    out.push(PlacementViolation {
                        kind: PlacementViolationKind::ComponentOverlap,
                        refdes: self.components[i].refdes.clone(),
                        other_refdes: Some(self.components[j].refdes.clone()),
                        actual_mm: sep,
                        required_mm: clr_req,
                        message: format!(
                            "components '{}' and '{}' ({:?}) separation {sep:.4} mm \
                             < required {clr_req:.4} mm",
                            self.components[i].refdes,
                            self.components[j].refdes,
                            self.components[i].side
                        ),
                    });
                }
            }
        }
        out
    }

    /// Builds the pin-level rat's nest (exact Euclidean MST per net, HPWL, Manhattan length,
    /// and inter-net airwire crossing count). Output order is fully deterministic.
    pub fn ratsnest(&self, options: &RatsNestOptions) -> RatsNest {
        let excluded: BTreeSet<String> = options
            .exclude_nets
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();

        let comp_map: BTreeMap<String, &PlacedComponent> = self
            .components
            .iter()
            .map(|c| (c.refdes.to_ascii_lowercase(), c))
            .collect();

        let mut net_indices: Vec<usize> = (0..self.nets.len()).collect();
        net_indices.sort_by(|&a, &b| self.nets[a].name.cmp(&self.nets[b].name));

        let mut nets_out = Vec::new();
        let mut all_edges: Vec<RatsNestEdge> = Vec::new();
        let mut total_mst = 0.0_f64;
        let mut total_manhattan = 0.0_f64;
        let mut total_hpwl = 0.0_f64;

        for idx in net_indices {
            let net = &self.nets[idx];
            if options.exclude_ground && net.is_ground {
                continue;
            }
            if excluded.contains(&net.name.trim().to_ascii_lowercase()) {
                continue;
            }

            let mut terminals: Vec<(String, String, [f64; 2])> = Vec::new();
            let mut seen_terms: BTreeSet<(String, String)> = BTreeSet::new();
            for (refdes, pin) in &net.pins {
                let Some(&comp) = comp_map.get(&refdes.trim().to_ascii_lowercase()) else {
                    continue;
                };
                if !is_finite_pt(comp.position_mm) || !comp.rotation_deg.is_finite() {
                    continue;
                }
                let key = (
                    comp.refdes.to_ascii_lowercase(),
                    pin.trim().to_ascii_lowercase(),
                );
                if !seen_terms.insert(key) {
                    continue;
                }
                let pt = comp.pin_world_position_mm(pin);
                if is_finite_pt(pt) {
                    terminals.push((comp.refdes.clone(), pin.clone(), pt));
                }
            }
            terminals.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

            let pin_count = terminals.len();
            if pin_count < 2 {
                nets_out.push(RatsNestNet {
                    name: net.name.clone(),
                    is_ground: net.is_ground,
                    pin_count,
                    edges: Vec::new(),
                    mst_length_mm: 0.0,
                    manhattan_mst_length_mm: 0.0,
                    hpwl_mm: 0.0,
                });
                continue;
            }

            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for (_, _, p) in &terminals {
                min_x = min_x.min(p[0]);
                max_x = max_x.max(p[0]);
                min_y = min_y.min(p[1]);
                max_y = max_y.max(p[1]);
            }
            let hpwl_mm = (max_x - min_x) + (max_y - min_y);

            // Prim's exact Euclidean MST with deterministic tie-breaking.
            let mut in_tree = vec![false; pin_count];
            let mut best_dist = vec![f64::INFINITY; pin_count];
            let mut best_parent = vec![0usize; pin_count];
            in_tree[0] = true;
            for v in 1..pin_count {
                best_dist[v] = dist2(terminals[0].2, terminals[v].2);
                best_parent[v] = 0;
            }

            let mut edges = Vec::with_capacity(pin_count - 1);
            let mut mst_length_mm = 0.0_f64;
            let mut manhattan_mst_length_mm = 0.0_f64;

            for _ in 1..pin_count {
                let mut pick: Option<usize> = None;
                for v in 0..pin_count {
                    if in_tree[v] {
                        continue;
                    }
                    pick = match pick {
                        None => Some(v),
                        Some(cur) => {
                            let ord = best_dist[v]
                                .total_cmp(&best_dist[cur])
                                .then_with(|| best_parent[v].cmp(&best_parent[cur]))
                                .then_with(|| v.cmp(&cur));
                            if ord.is_lt() {
                                Some(v)
                            } else {
                                Some(cur)
                            }
                        }
                    };
                }
                let Some(v) = pick else {
                    break;
                };
                in_tree[v] = true;
                let u = best_parent[v];

                let (a, b) = if u < v { (u, v) } else { (v, u) };
                let pa = terminals[a].2;
                let pb = terminals[b].2;
                let len = dist2(pa, pb);
                let man = (pa[0] - pb[0]).abs() + (pa[1] - pb[1]).abs();
                mst_length_mm += len;
                manhattan_mst_length_mm += man;

                edges.push(RatsNestEdge {
                    net: net.name.clone(),
                    from_refdes: terminals[a].0.clone(),
                    from_pin: terminals[a].1.clone(),
                    from_mm: pa,
                    to_refdes: terminals[b].0.clone(),
                    to_pin: terminals[b].1.clone(),
                    to_mm: pb,
                    length_mm: len,
                    manhattan_mm: man,
                });

                for w in 0..pin_count {
                    if !in_tree[w] {
                        let d = dist2(terminals[v].2, terminals[w].2);
                        let better = d
                            .total_cmp(&best_dist[w])
                            .then_with(|| v.cmp(&best_parent[w]))
                            .is_lt();
                        if better {
                            best_dist[w] = d;
                            best_parent[w] = v;
                        }
                    }
                }
            }

            edges.sort_by(|a, b| {
                a.from_refdes
                    .cmp(&b.from_refdes)
                    .then_with(|| a.from_pin.cmp(&b.from_pin))
                    .then_with(|| a.to_refdes.cmp(&b.to_refdes))
                    .then_with(|| a.to_pin.cmp(&b.to_pin))
            });

            total_mst += mst_length_mm;
            total_manhattan += manhattan_mst_length_mm;
            total_hpwl += hpwl_mm;
            all_edges.extend(edges.iter().cloned());

            nets_out.push(RatsNestNet {
                name: net.name.clone(),
                is_ground: net.is_ground,
                pin_count,
                edges,
                mst_length_mm,
                manhattan_mst_length_mm,
                hpwl_mm,
            });
        }

        let mut crossing_count = 0usize;
        for i in 0..all_edges.len() {
            let ei = &all_edges[i];
            for ej in &all_edges[(i + 1)..] {
                if ei.net == ej.net {
                    continue;
                }
                if segments_properly_intersect(ei.from_mm, ei.to_mm, ej.from_mm, ej.to_mm) {
                    crossing_count += 1;
                }
            }
        }

        RatsNest {
            nets: nets_out,
            total_edges: all_edges.len(),
            total_mst_length_mm: total_mst,
            total_manhattan_length_mm: total_manhattan,
            total_hpwl_mm: total_hpwl,
            crossing_count,
        }
    }

    /// Runs deterministic seeded force-directed auto-placement on all unlocked components,
    /// keeping manually locked components strictly fixed, eliminating same-side overlaps,
    /// and enforcing board outline and cutout clearances.
    pub fn auto_place(
        &mut self,
        board: &Board,
        config: &ForcePlacementConfig,
    ) -> Result<ForcePlacementReport, Vec<DfError>> {
        let mut issues = config.issues();
        issues.extend(self.structural_issues());
        if !issues.is_empty() {
            return Err(issues);
        }

        let n = self.components.len();
        let ctx = LegalContext {
            board,
            component_clearance_mm: config.component_clearance_mm,
            req_edge: edge_clearance_req(board, config.extra_edge_margin_mm),
            req_hole: hole_clearance_req(board, config.extra_edge_margin_mm),
            safe_center: find_safe_board_point(board),
        };

        // Canonical refdes ordering makes placement independent of input slice permutation.
        let mut all_sorted: Vec<usize> = (0..n).collect();
        all_sorted.sort_by(|&a, &b| self.components[a].refdes.cmp(&self.components[b].refdes));
        let unlocked_sorted: Vec<usize> = all_sorted
            .iter()
            .copied()
            .filter(|&i| !self.components[i].locked)
            .collect();

        if unlocked_sorted.is_empty() {
            let rn = self.ratsnest(&RatsNestOptions::default());
            let viols = self.validate_against_board(board, config.component_clearance_mm);
            let (ov_cnt, bd_cnt) = count_violation_kinds(&viols);
            return Ok(ForcePlacementReport {
                seed: config.seed,
                iterations: 0,
                converged: true,
                initial_hpwl_mm: rn.total_hpwl_mm,
                final_hpwl_mm: rn.total_hpwl_mm,
                initial_mst_length_mm: rn.total_mst_length_mm,
                final_mst_length_mm: rn.total_mst_length_mm,
                initial_crossings: rn.crossing_count,
                final_crossings: rn.crossing_count,
                max_final_displacement_mm: 0.0,
                overlap_count: ov_cnt,
                boundary_violation_count: bd_cnt,
            });
        }

        // Stage 1: Deterministic seeded initial placement of unlocked components inside board.
        let (bmin, bmax) = board.bounds_mm();
        let bw = (bmax[0] - bmin[0]).max(1e-6);
        let bh = (bmax[1] - bmin[1]).max(1e-6);
        let diag = bw.hypot(bh).max(1.0);

        if config.randomize_unlocked {
            let mut rng = Rng::new(config.seed);
            for &idx in &unlocked_sorted {
                let [ew, eh] = self.components[idx].effective_size_mm();
                let hx = 0.5 * ew;
                let hy = 0.5 * eh;
                let x_lo = (bmin[0] + ctx.req_edge + hx).min(ctx.safe_center[0]);
                let x_hi = (bmax[0] - ctx.req_edge - hx).max(ctx.safe_center[0]);
                let y_lo = (bmin[1] + ctx.req_edge + hy).min(ctx.safe_center[1]);
                let y_hi = (bmax[1] - ctx.req_edge - hy).max(ctx.safe_center[1]);

                let mut placed_ok = false;
                for _ in 0..64 {
                    let x = x_lo + rng.next_f64() * (x_hi - x_lo);
                    let y = y_lo + rng.next_f64() * (y_hi - y_lo);
                    self.components[idx].position_mm = [x, y];
                    if component_fits_board(&ctx, &self.components[idx]) {
                        placed_ok = true;
                        break;
                    }
                }
                if !placed_ok {
                    let angle = TAU * rng.next_f64();
                    let jitter = 0.05 * bw.min(bh);
                    self.components[idx].position_mm = [
                        ctx.safe_center[0] + jitter * angle.cos(),
                        ctx.safe_center[1] + jitter * angle.sin(),
                    ];
                    project_component_into_board(&ctx, &mut self.components[idx]);
                }
            }
        } else {
            for &idx in &unlocked_sorted {
                project_component_into_board(&ctx, &mut self.components[idx]);
            }
        }

        let initial_rn = self.ratsnest(&RatsNestOptions::default());

        // Precompute weighted pin-pair springs across nets (star/clique normalized by k - 1).
        let springs = build_net_springs(&self.components, &self.nets, config);

        // Stage 2: Over-damped Jacobi force-directed equilibrium with cooling & repulsion ramp.
        let mut iterations = 0usize;
        let mut force_converged = false;
        let mut max_final_disp = 0.0_f64;
        let min_iters = (config.max_iterations / 3).clamp(1, config.max_iterations);
        let orient_mid_iter = (config.max_iterations * 3) / 4;
        let mut did_mid_orient = false;

        for iter in 0..config.max_iterations {
            iterations = iter + 1;
            let frac = (iter as f64) / (config.max_iterations.max(1) as f64);

            // Early lower repulsion lets connected clusters pass through each other and untangle;
            // later high repulsion drives residual overlap close to zero.
            let rep_ramp = if frac < 0.35 {
                0.35 + 1.85 * (frac / 0.35)
            } else {
                1.0 + 3.0 * ((frac - 0.35) / 0.65)
            };
            let k_rep = config.repulsion_strength * rep_ramp;

            let max_step = if frac < 0.80 {
                (0.18 * diag * (1.0 - 0.85 * (frac / 0.80))).max(0.05)
            } else {
                let tail = (frac - 0.80) / 0.20;
                (0.05 * (1.0 - 0.90 * tail)).max(0.005)
            };

            let mut fx = vec![0.0_f64; n];
            let mut fy = vec![0.0_f64; n];
            let mut stiff = vec![0.0_f64; n];

            // 2a. Attractive pin-to-pin Hooke springs.
            for sp in &springs {
                let pa = self.components[sp.a].pin_world_position_mm(&sp.pin_a);
                let pb = self.components[sp.b].pin_world_position_mm(&sp.pin_b);
                let dx = pb[0] - pa[0];
                let dy = pb[1] - pa[1];
                let k = sp.stiffness;
                fx[sp.a] += k * dx;
                fy[sp.a] += k * dy;
                stiff[sp.a] += k;
                fx[sp.b] -= k * dx;
                fy[sp.b] -= k * dy;
                stiff[sp.b] += k;
            }

            // 2b. Continuous same-side courtyard repulsion (in canonical refdes order).
            for pos_a in 0..all_sorted.len() {
                let i = all_sorted[pos_a];
                for (offset_b, &j) in all_sorted[(pos_a + 1)..].iter().enumerate() {
                    if self.components[i].side != self.components[j].side {
                        continue;
                    }
                    let [wi, hi] = self.components[i].effective_size_mm();
                    let [wj, hj] = self.components[j].effective_size_mm();
                    let sx = 0.5 * (wi + wj) + config.component_clearance_mm;
                    let sy = 0.5 * (hi + hj) + config.component_clearance_mm;
                    let dx = self.components[j].position_mm[0] - self.components[i].position_mm[0];
                    let dy = self.components[j].position_mm[1] - self.components[i].position_mm[1];
                    let ox = sx - dx.abs();
                    let oy = sy - dy.abs();
                    if ox <= 0.0 || oy <= 0.0 {
                        continue;
                    }
                    if dx.hypot(dy) < 1e-6 {
                        let slot = (pos_a * 31 + (pos_a + 1 + offset_b) * 17 + 1) % 360;
                        let ang = TAU * (slot as f64) / 360.0;
                        let push = k_rep * ox.min(oy);
                        let px = push * ang.cos();
                        let py = push * ang.sin();
                        fx[i] -= px;
                        fy[i] -= py;
                        fx[j] += px;
                        fy[j] += py;
                        stiff[i] += k_rep;
                        stiff[j] += k_rep;
                    } else if ox < oy {
                        let dir = if dx >= 0.0 { 1.0 } else { -1.0 };
                        let push = k_rep * ox;
                        fx[i] -= dir * push;
                        fx[j] += dir * push;
                        let ydir = if dy >= 0.0 { 1.0 } else { -1.0 };
                        let slide = 0.12 * k_rep * ox;
                        fy[i] -= ydir * slide;
                        fy[j] += ydir * slide;
                        stiff[i] += k_rep;
                        stiff[j] += k_rep;
                    } else {
                        let dir = if dy >= 0.0 { 1.0 } else { -1.0 };
                        let push = k_rep * oy;
                        fy[i] -= dir * push;
                        fy[j] += dir * push;
                        let xdir = if dx >= 0.0 { 1.0 } else { -1.0 };
                        let slide = 0.12 * k_rep * oy;
                        fx[i] -= xdir * slide;
                        fx[j] += xdir * slide;
                        stiff[i] += k_rep;
                        stiff[j] += k_rep;
                    }
                }
            }

            // 2c. Over-damped Jacobi update + board/cutout projection for unlocked components.
            let mut max_disp = 0.0_f64;
            for &idx in &unlocked_sorted {
                let denom = 2.0 * stiff[idx].max(1.0);
                let mut step_x = fx[idx] / denom;
                let mut step_y = fy[idx] / denom;
                let slen = step_x.hypot(step_y);
                if slen > max_step {
                    let s = max_step / slen;
                    step_x *= s;
                    step_y *= s;
                }
                let prev = self.components[idx].position_mm;
                self.components[idx].position_mm[0] += step_x;
                self.components[idx].position_mm[1] += step_y;
                project_component_into_board(&ctx, &mut self.components[idx]);
                let actual_disp = dist2(prev, self.components[idx].position_mm);
                if actual_disp > max_disp {
                    max_disp = actual_disp;
                }
            }
            max_final_disp = max_disp;

            // Mid-late cardinal orientation optimization so forces can settle around new aspect.
            if config.optimize_orientation && !did_mid_orient && iter >= orient_mid_iter {
                did_mid_orient = true;
                optimize_cardinal_orientations(
                    &mut self.components,
                    &unlocked_sorted,
                    &springs,
                    &ctx,
                    false,
                );
            }

            if iterations >= min_iters
                && (!config.optimize_orientation || did_mid_orient)
                && max_disp < config.convergence_tol_mm
            {
                force_converged = true;
                break;
            }
        }

        // Stage 3: Deterministic overlap removal & boundary/cutout legalization.
        legalize_placement(&mut self.components, &all_sorted, &unlocked_sorted, &ctx);

        // Stage 4: Final legality-preserving cardinal orientation pass (untwists 180°/90° flips).
        if config.optimize_orientation {
            optimize_cardinal_orientations(
                &mut self.components,
                &unlocked_sorted,
                &springs,
                &ctx,
                true,
            );
        }

        // Stage 5: Optional legality-preserving snap-to-grid.
        if let Some(grid) = config.grid_mm {
            snap_unlocked_to_legal_grid(&mut self.components, &unlocked_sorted, grid, &ctx);
        }

        let final_rn = self.ratsnest(&RatsNestOptions::default());
        let viols = self.validate_against_board(board, config.component_clearance_mm);
        let (ov_cnt, bd_cnt) = count_violation_kinds(&viols);
        let converged = force_converged
            || (max_final_disp < config.convergence_tol_mm && ov_cnt == 0 && bd_cnt == 0);

        Ok(ForcePlacementReport {
            seed: config.seed,
            iterations,
            converged,
            initial_hpwl_mm: initial_rn.total_hpwl_mm,
            final_hpwl_mm: final_rn.total_hpwl_mm,
            initial_mst_length_mm: initial_rn.total_mst_length_mm,
            final_mst_length_mm: final_rn.total_mst_length_mm,
            initial_crossings: initial_rn.crossing_count,
            final_crossings: final_rn.crossing_count,
            max_final_displacement_mm: max_final_disp,
            overlap_count: ov_cnt,
            boundary_violation_count: bd_cnt,
        })
    }
}

struct NetSpring {
    a: usize,
    pin_a: String,
    b: usize,
    pin_b: String,
    stiffness: f64,
}

fn build_net_springs(
    components: &[PlacedComponent],
    nets: &[PlacementNet],
    config: &ForcePlacementConfig,
) -> Vec<NetSpring> {
    let idx_map: BTreeMap<String, usize> = components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.refdes.to_ascii_lowercase(), i))
        .collect();

    let mut springs = Vec::new();
    let mut net_order: Vec<usize> = (0..nets.len()).collect();
    net_order.sort_by(|&a, &b| nets[a].name.cmp(&nets[b].name));

    for ni in net_order {
        let net = &nets[ni];
        let w_net = net.weight
            * if net.is_ground {
                config.ground_net_weight_scale
            } else {
                1.0
            };
        if w_net <= 0.0 || config.attraction_strength <= 0.0 {
            continue;
        }
        let mut terms: Vec<(usize, String)> = Vec::new();
        for (refdes, pin) in &net.pins {
            if let Some(&ci) = idx_map.get(&refdes.trim().to_ascii_lowercase()) {
                terms.push((ci, pin.clone()));
            }
        }
        terms.sort_by(|a, b| {
            components[a.0]
                .refdes
                .cmp(&components[b.0].refdes)
                .then_with(|| a.1.cmp(&b.1))
        });
        terms.dedup();
        let k = terms.len();
        if k < 2 {
            continue;
        }
        // Star/clique normalization prevents high-fanout nets from dominating quadratically.
        let pair_k = config.attraction_strength * w_net / ((k - 1) as f64);
        for i in 0..k {
            for j in (i + 1)..k {
                if terms[i].0 == terms[j].0 {
                    continue;
                }
                springs.push(NetSpring {
                    a: terms[i].0,
                    pin_a: terms[i].1.clone(),
                    b: terms[j].0,
                    pin_b: terms[j].1.clone(),
                    stiffness: pair_k,
                });
            }
        }
    }
    springs
}

fn count_violation_kinds(viols: &[PlacementViolation]) -> (usize, usize) {
    let mut overlaps = 0usize;
    let mut boundaries = 0usize;
    for v in viols {
        match v.kind {
            PlacementViolationKind::ComponentOverlap => overlaps += 1,
            PlacementViolationKind::OutOfBoard
            | PlacementViolationKind::EdgeClearance
            | PlacementViolationKind::CutoutOverlap
            | PlacementViolationKind::InvalidGeometry => boundaries += 1,
        }
    }
    (overlaps, boundaries)
}

fn incident_wirelength(components: &[PlacedComponent], idx: usize, springs: &[NetSpring]) -> f64 {
    let mut total = 0.0_f64;
    for sp in springs {
        if sp.a == idx || sp.b == idx {
            let pa = components[sp.a].pin_world_position_mm(&sp.pin_a);
            let pb = components[sp.b].pin_world_position_mm(&sp.pin_b);
            total += sp.stiffness * dist2(pa, pb);
        }
    }
    total
}

fn component_clear_of_peers(
    components: &[PlacedComponent],
    idx: usize,
    component_clearance_mm: f64,
) -> bool {
    let cur = &components[idx];
    for (j, other) in components.iter().enumerate() {
        if j == idx || other.side != cur.side {
            continue;
        }
        if components_signed_separation_mm(cur, other) < component_clearance_mm - 1e-6 {
            return false;
        }
    }
    true
}

fn optimize_cardinal_orientations(
    components: &mut [PlacedComponent],
    unlocked_sorted: &[usize],
    springs: &[NetSpring],
    ctx: &LegalContext<'_>,
    require_no_overlap: bool,
) {
    const ANGLES: [f64; 4] = [0.0, 90.0, 180.0, 270.0];
    for _pass in 0..2 {
        let mut changed = false;
        for &idx in unlocked_sorted {
            let orig_deg = components[idx].rotation_deg;
            let mut best_deg = orig_deg;
            let mut best_cost = incident_wirelength(components, idx, springs);
            for &deg in &ANGLES {
                components[idx].rotation_deg = deg;
                if !component_fits_board(ctx, &components[idx]) {
                    continue;
                }
                if require_no_overlap
                    && !component_clear_of_peers(components, idx, ctx.component_clearance_mm)
                {
                    continue;
                }
                let cost = incident_wirelength(components, idx, springs);
                if cost + 1e-9 < best_cost {
                    best_cost = cost;
                    best_deg = deg;
                }
            }
            components[idx].rotation_deg = best_deg;
            if (best_deg - orig_deg).abs() > 1e-9 {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Finds the closest valid board position for an unlocked component `u` to escape a locked
/// component `l` (prevents trapping `u` between `l` and a nearby board edge).
fn escape_locked_overlap(
    u: &mut PlacedComponent,
    l: &PlacedComponent,
    sx: f64,
    sy: f64,
    ctx: &LegalContext<'_>,
) {
    let orig = u.position_mm;
    let eps = 1e-4;
    let candidates = [
        [l.position_mm[0] - sx - eps, orig[1]],
        [l.position_mm[0] + sx + eps, orig[1]],
        [orig[0], l.position_mm[1] - sy - eps],
        [orig[0], l.position_mm[1] + sy + eps],
    ];
    let mut best: Option<([f64; 2], f64)> = None;
    for cand in candidates {
        u.position_mm = cand;
        if !component_fits_board(ctx, u) {
            continue;
        }
        let d = dist2(orig, cand);
        if best.is_none_or(|(_, bd)| d < bd - 1e-12) {
            best = Some((cand, d));
        }
    }
    if let Some((pt, _)) = best {
        u.position_mm = pt;
    } else {
        u.position_mm = ctx.safe_center;
        project_component_into_board(ctx, u);
    }
}

fn search_ring_slot(
    components: &mut [PlacedComponent],
    idx: usize,
    anchor: [f64; 2],
    step: f64,
    max_rings: i32,
    ctx: &LegalContext<'_>,
) -> Option<[f64; 2]> {
    let mut best: Option<([f64; 2], f64)> = None;
    for radius in 0..=max_rings {
        for dx in -radius..=radius {
            for dy in -radius..=radius {
                if dx.abs().max(dy.abs()) != radius {
                    continue;
                }
                let cand = [
                    anchor[0] + (dx as f64) * step,
                    anchor[1] + (dy as f64) * step,
                ];
                components[idx].position_mm = cand;
                if !component_fits_board(ctx, &components[idx]) {
                    continue;
                }
                if !component_clear_of_peers(components, idx, ctx.component_clearance_mm) {
                    continue;
                }
                let d = dist2(anchor, cand);
                if best.is_none_or(|(_, bd)| d < bd - 1e-12) {
                    best = Some((cand, d));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(pt, _)| pt)
}

/// Deterministic expanding-ring fallback to relocate any still-overlapping unlocked component
/// into the nearest valid, non-overlapping slot on the board.
fn relocate_to_nearest_legal_slot(
    components: &mut [PlacedComponent],
    idx: usize,
    ctx: &LegalContext<'_>,
) {
    let orig = components[idx].position_mm;
    let [ew, eh] = components[idx].effective_size_mm();
    let (mn, mx) = ctx.board.bounds_mm();
    let span = (mx[0] - mn[0]).max(mx[1] - mn[1]).max(1.0);
    let step = (0.5 * ew.min(eh)).clamp(0.5, 2.0);
    let max_rings = ((span / step).ceil() as i32).clamp(4, 24);

    if let Some(pt) = search_ring_slot(components, idx, orig, step, max_rings, ctx) {
        components[idx].position_mm = pt;
        return;
    }
    let coarse_step = (span / 16.0).max(step);
    if let Some(pt) = search_ring_slot(components, idx, ctx.safe_center, coarse_step, 12, ctx) {
        components[idx].position_mm = pt;
        return;
    }
    components[idx].position_mm = orig;
}

fn legalize_placement(
    components: &mut [PlacedComponent],
    all_sorted: &[usize],
    unlocked_sorted: &[usize],
    ctx: &LegalContext<'_>,
) {
    for _iter in 0..200 {
        let mut any_fix = false;

        for pos_a in 0..all_sorted.len() {
            let i = all_sorted[pos_a];
            for &j in &all_sorted[(pos_a + 1)..] {
                if components[i].side != components[j].side {
                    continue;
                }
                if components[i].locked && components[j].locked {
                    continue;
                }
                let [wi, hi] = components[i].effective_size_mm();
                let [wj, hj] = components[j].effective_size_mm();
                let sx = 0.5 * (wi + wj) + ctx.component_clearance_mm;
                let sy = 0.5 * (hi + hj) + ctx.component_clearance_mm;
                let dx = components[j].position_mm[0] - components[i].position_mm[0];
                let dy = components[j].position_mm[1] - components[i].position_mm[1];
                let ox = sx - dx.abs();
                let oy = sy - dy.abs();
                if ox <= 1e-6 || oy <= 1e-6 {
                    continue;
                }
                any_fix = true;

                match (components[i].locked, components[j].locked) {
                    (true, false) => {
                        let locked_copy = components[i].clone();
                        escape_locked_overlap(&mut components[j], &locked_copy, sx, sy, ctx);
                    }
                    (false, true) => {
                        let locked_copy = components[j].clone();
                        escape_locked_overlap(&mut components[i], &locked_copy, sx, sy, ctx);
                    }
                    (false, false) => {
                        let (mtv_x, mtv_y) = if dx.hypot(dy) < 1e-9 {
                            let tx = ctx.safe_center[0] - components[i].position_mm[0];
                            let ty = ctx.safe_center[1] - components[i].position_mm[1];
                            if tx.abs() >= ty.abs() {
                                let s = if tx >= 0.0 { 1.0 } else { -1.0 };
                                (s * (ox + 1e-4), 0.0)
                            } else {
                                let s = if ty >= 0.0 { 1.0 } else { -1.0 };
                                (0.0, s * (oy + 1e-4))
                            }
                        } else if ox < oy {
                            let s = if dx >= 0.0 { 1.0 } else { -1.0 };
                            (s * (ox + 1e-4), 0.0)
                        } else {
                            let s = if dy >= 0.0 { 1.0 } else { -1.0 };
                            (0.0, s * (oy + 1e-4))
                        };
                        components[i].position_mm[0] -= 0.5 * mtv_x;
                        components[i].position_mm[1] -= 0.5 * mtv_y;
                        components[j].position_mm[0] += 0.5 * mtv_x;
                        components[j].position_mm[1] += 0.5 * mtv_y;
                    }
                    (true, true) => {}
                }
            }
        }

        for &idx in unlocked_sorted {
            let prev = components[idx].position_mm;
            project_component_into_board(ctx, &mut components[idx]);
            if dist2(prev, components[idx].position_mm) > 1e-6 {
                any_fix = true;
            }
        }

        if !any_fix {
            break;
        }
    }

    // Fallback: if any unlocked component still overlaps or violates bounds, find nearest slot.
    for &idx in unlocked_sorted {
        if !component_fits_board(ctx, &components[idx])
            || !component_clear_of_peers(components, idx, ctx.component_clearance_mm)
        {
            relocate_to_nearest_legal_slot(components, idx, ctx);
        }
    }
}

fn snap_unlocked_to_legal_grid(
    components: &mut [PlacedComponent],
    unlocked_sorted: &[usize],
    grid_mm: f64,
    ctx: &LegalContext<'_>,
) {
    for &idx in unlocked_sorted {
        let orig = components[idx].position_mm;
        let gx0 = (orig[0] / grid_mm).round();
        let gy0 = (orig[1] / grid_mm).round();

        let mut best: Option<([f64; 2], f64)> = None;
        for radius in 0..=8i32 {
            for dx in -radius..=radius {
                for dy in -radius..=radius {
                    if dx.abs().max(dy.abs()) != radius {
                        continue;
                    }
                    let cand = [(gx0 + dx as f64) * grid_mm, (gy0 + dy as f64) * grid_mm];
                    components[idx].position_mm = cand;
                    if !component_fits_board(ctx, &components[idx]) {
                        continue;
                    }
                    if !component_clear_of_peers(components, idx, ctx.component_clearance_mm) {
                        continue;
                    }
                    let d = dist2(orig, cand);
                    if best.is_none_or(|(_, bd)| d < bd - 1e-12) {
                        best = Some((cand, d));
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        components[idx].position_mm = best.map_or(orig, |(pt, _)| pt);
    }
}

/// Builds the ready-to-use LYSO SiPM + Fast TIA carrier placement template (12 components,
/// 7 nets, with `J_BIAS`, `D_SIPM`, and `J_OUT` manually locked and the 9 TIA/filter parts
/// positioned cleanly for manual use or force-directed auto-placement).
pub fn sipm_tia_carrier_placement_template() -> Result<Placement, Vec<DfError>> {
    let hdr_2p = ComponentFootprint {
        package: "HDR-2P".to_string(),
        width_mm: 3.6,
        height_mm: 2.6,
        pins: vec![
            PinOffset {
                name: "+".to_string(),
                offset_mm: [-1.27, 0.0],
            },
            PinOffset {
                name: "-".to_string(),
                offset_mm: [1.27, 0.0],
            },
        ],
    };
    let sma_out = ComponentFootprint {
        package: "SMA-EDGE".to_string(),
        width_mm: 6.0,
        height_mm: 6.0,
        pins: vec![
            PinOffset {
                name: "SIG".to_string(),
                offset_mm: [-2.0, 0.0],
            },
            PinOffset {
                name: "GND".to_string(),
                offset_mm: [2.0, 0.0],
            },
        ],
    };
    let tia_soic8 = ComponentFootprint {
        package: "SOIC-8".to_string(),
        width_mm: 6.6,
        height_mm: 5.4,
        pins: vec![
            PinOffset {
                name: "IN-".to_string(),
                offset_mm: [-2.6, 0.635],
            },
            PinOffset {
                name: "IN+".to_string(),
                offset_mm: [-2.6, -0.635],
            },
            PinOffset {
                name: "VEE".to_string(),
                offset_mm: [-2.6, -1.905],
            },
            PinOffset {
                name: "VCC".to_string(),
                offset_mm: [2.6, 1.905],
            },
            PinOffset {
                name: "OUT".to_string(),
                offset_mm: [2.6, -0.635],
            },
        ],
    };

    let components = vec![
        PlacedComponent {
            refdes: "J_BIAS".to_string(),
            position_mm: [3.0, 12.5],
            rotation_deg: 90.0,
            side: BoardSide::Top,
            locked: true,
            footprint: hdr_2p,
        },
        PlacedComponent {
            refdes: "D_SIPM".to_string(),
            position_mm: [11.0, 12.5],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: true,
            footprint: footprint_sipm_3mm(),
        },
        PlacedComponent {
            refdes: "J_OUT".to_string(),
            position_mm: [30.5, 12.5],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: true,
            footprint: sma_out,
        },
        PlacedComponent {
            refdes: "R_BIAS".to_string(),
            position_mm: [6.8, 10.5],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "C_BIAS".to_string(),
            position_mm: [6.8, 14.5],
            rotation_deg: 90.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0805(),
        },
        PlacedComponent {
            refdes: "R_IN".to_string(),
            position_mm: [13.8, 17.5],
            rotation_deg: 90.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "X_TIA".to_string(),
            position_mm: [18.5, 12.5],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: tia_soic8,
        },
        PlacedComponent {
            refdes: "R_F".to_string(),
            position_mm: [18.5, 7.5],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "C_F".to_string(),
            position_mm: [18.5, 5.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "R_OUT".to_string(),
            position_mm: [24.5, 12.5],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "R_LOAD".to_string(),
            position_mm: [24.5, 16.5],
            rotation_deg: 90.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
        PlacedComponent {
            refdes: "C_DEC".to_string(),
            position_mm: [19.5, 17.5],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: false,
            footprint: footprint_smd_0603(),
        },
    ];

    let nets = vec![
        PlacementNet {
            name: "V_BIAS".to_string(),
            is_ground: false,
            weight: 1.0,
            pins: vec![
                ("J_BIAS".to_string(), "+".to_string()),
                ("R_BIAS".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "HV_SIPM".to_string(),
            is_ground: false,
            weight: 1.5,
            pins: vec![
                ("R_BIAS".to_string(), "2".to_string()),
                ("C_BIAS".to_string(), "1".to_string()),
                ("D_SIPM".to_string(), "K".to_string()),
            ],
        },
        PlacementNet {
            name: "det_in".to_string(),
            is_ground: false,
            weight: 2.5,
            pins: vec![
                ("D_SIPM".to_string(), "A".to_string()),
                ("R_IN".to_string(), "1".to_string()),
                ("X_TIA".to_string(), "IN-".to_string()),
                ("R_F".to_string(), "1".to_string()),
                ("C_F".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "v_out".to_string(),
            is_ground: false,
            weight: 1.5,
            pins: vec![
                ("X_TIA".to_string(), "OUT".to_string()),
                ("R_F".to_string(), "2".to_string()),
                ("C_F".to_string(), "2".to_string()),
                ("R_OUT".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "v_out_sma".to_string(),
            is_ground: false,
            weight: 2.0,
            pins: vec![
                ("R_OUT".to_string(), "2".to_string()),
                ("R_LOAD".to_string(), "1".to_string()),
                ("J_OUT".to_string(), "SIG".to_string()),
            ],
        },
        PlacementNet {
            name: "VCC".to_string(),
            is_ground: false,
            weight: 1.0,
            pins: vec![
                ("X_TIA".to_string(), "VCC".to_string()),
                ("C_DEC".to_string(), "1".to_string()),
            ],
        },
        PlacementNet {
            name: "0".to_string(),
            is_ground: true,
            weight: 1.0,
            pins: vec![
                ("J_BIAS".to_string(), "-".to_string()),
                ("C_BIAS".to_string(), "2".to_string()),
                ("R_IN".to_string(), "2".to_string()),
                ("X_TIA".to_string(), "IN+".to_string()),
                ("X_TIA".to_string(), "VEE".to_string()),
                ("C_DEC".to_string(), "2".to_string()),
                ("R_LOAD".to_string(), "2".to_string()),
                ("J_OUT".to_string(), "GND".to_string()),
            ],
        },
    ];

    Placement::new(components, nets)
}
