//! PCB board definition engine: validated stackup analysis, 2D board outline and cutout
//! geometry, manufacturing/routing design-rule presets, and IPC-2221B clearance verification.
//!
//! All dimensions are in millimetres (`mm`), areas in `mm^2`, conductivity in `S/m`, and voltage in `V`.
//! No public function panics on malformed or out-of-range user input.

use df_core::{join_errors, DfError};
use df_schema::pcb::polygon_signed_area_mm2;
use df_schema::ProjectFile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, PI};

pub use df_schema::pcb::{
    is_simple_polygon, point_in_polygon, point_to_segment_dist, polygon_perimeter_mm, BoardCutout,
    BoardOutline, CopperRole, DesignRules, EffectiveNetRules, LayerKind, NetClassRule,
    PcbBoardConfig, PcbBoardFile, StackupConfig, StackupLayer, ViaRules, MAX_BOARD_EXTENT_MM,
    MAX_POLYGON_VERTICES, PCB_BOARD_SCHEMA_VERSION,
};

/// IPC-4562 nominal copper foil thickness per ounce per square foot `[mm/oz]` (`35 µm/oz`).
pub const COPPER_MM_PER_OZ: f64 = 0.035;

/// Default annealed copper bulk conductivity `[S/m]` at 20 °C.
pub const DEFAULT_COPPER_CONDUCTIVITY_S_M: f64 = 5.8e7;

/// Converts copper weight `[oz/ft^2]` to nominal thickness `[mm]` (`1 oz = 0.035 mm`).
pub fn copper_oz_to_mm(oz: f64) -> Result<f64, String> {
    if !oz.is_finite() || oz <= 0.0 {
        return Err(format!(
            "copper weight must be finite and > 0 oz (got {oz})"
        ));
    }
    Ok(oz * COPPER_MM_PER_OZ)
}

/// Converts copper thickness `[mm]` to nominal weight `[oz/ft^2]`.
pub fn copper_mm_to_oz(thickness_mm: f64) -> Result<f64, String> {
    if !thickness_mm.is_finite() || thickness_mm <= 0.0 {
        return Err(format!(
            "copper thickness must be finite and > 0 mm (got {thickness_mm})"
        ));
    }
    Ok(thickness_mm / COPPER_MM_PER_OZ)
}

/// Vertical (`z`) span of one stackup layer, measured upward from the bottom face (`z = 0`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSpan {
    /// Index in `StackupConfig::layers` (0 = topmost).
    pub stack_index: usize,
    /// 0-based index among copper layers only (`Some(0)` = top copper, `None` for non-copper).
    pub copper_index: Option<usize>,
    pub name: String,
    pub kind: LayerKind,
    pub role: Option<CopperRole>,
    pub z_bottom_mm: f64,
    pub z_top_mm: f64,
    pub thickness_mm: f64,
    pub epsilon_r: Option<f64>,
    pub loss_tangent: Option<f64>,
    pub conductivity_s_m: Option<f64>,
}

/// Effective dielectric medium separating two copper layers (series-capacitance harmonic mean).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DielectricSpan {
    pub from_copper_index: usize,
    pub to_copper_index: usize,
    /// Total dielectric thickness between the two copper layers `[mm]`.
    pub thickness_mm: f64,
    /// Series-capacitance effective relative permittivity `h_tot / sum(h_i / ε_{r,i})`.
    pub effective_epsilon_r: f64,
    /// Thickness-weighted average loss tangent (or `None` if no dielectric specifies `loss_tangent`).
    pub weighted_loss_tangent: Option<f64>,
}

/// Computes bottom-to-top `z` intervals (`z = 0` at bottom outer face, `z = total_thickness_mm`
/// at top outer face) returned in top-to-bottom stackup order.
pub fn stackup_layer_spans(stackup: &StackupConfig) -> Vec<LayerSpan> {
    let n = stackup.layers.len();
    let mut z_bounds = vec![(0.0_f64, 0.0_f64); n];
    let mut z_cur = 0.0_f64;
    for i in (0..n).rev() {
        let t = stackup.layers[i].thickness_mm;
        let t_pos = if t.is_finite() && t > 0.0 { t } else { 0.0 };
        z_bounds[i] = (z_cur, z_cur + t_pos);
        z_cur += t_pos;
    }

    let mut cu_counter = 0usize;
    stackup
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let copper_index = if l.kind == LayerKind::Copper {
                let idx = cu_counter;
                cu_counter += 1;
                Some(idx)
            } else {
                None
            };
            let (z_bottom_mm, z_top_mm) = z_bounds[i];
            LayerSpan {
                stack_index: i,
                copper_index,
                name: l.name.clone(),
                kind: l.kind,
                role: l.role,
                z_bottom_mm,
                z_top_mm,
                thickness_mm: l.thickness_mm,
                epsilon_r: l.epsilon_r,
                loss_tangent: l.loss_tangent,
                conductivity_s_m: l.conductivity_s_m,
            }
        })
        .collect()
}

/// Returns only the copper layers with their 0-based copper indices and `z` bounds.
pub fn copper_layer_spans(stackup: &StackupConfig) -> Vec<LayerSpan> {
    stackup_layer_spans(stackup)
        .into_iter()
        .filter(|s| s.kind == LayerKind::Copper)
        .collect()
}

/// Computes the total dielectric thickness and effective relative permittivity between two
/// copper layers (`cu_a`, `cu_b` are 0-based copper indices ordered top-to-bottom).
///
/// For stacked dielectric plies with thicknesses `h_i` and permittivities `ε_{r,i}` in series,
/// parallel-plate capacitance gives `ε_eff = (sum h_i) / sum(h_i / ε_{r,i})`.
pub fn dielectric_between_copper(
    stackup: &StackupConfig,
    cu_a: usize,
    cu_b: usize,
) -> Result<DielectricSpan, String> {
    if cu_a == cu_b {
        return Err(format!(
            "copper layer indices must differ (both were {cu_a})"
        ));
    }
    let cu_spans = copper_layer_spans(stackup);
    let n_cu = cu_spans.len();
    if cu_a >= n_cu || cu_b >= n_cu {
        return Err(format!(
            "copper layer index out of bounds (requested {cu_a} and {cu_b}, board has {n_cu} copper layers)"
        ));
    }
    let (lo_cu, hi_cu) = if cu_a < cu_b {
        (cu_a, cu_b)
    } else {
        (cu_b, cu_a)
    };
    let s_lo = cu_spans[lo_cu].stack_index;
    let s_hi = cu_spans[hi_cu].stack_index;

    let mut h_tot = 0.0_f64;
    let mut inv_cap_sum = 0.0_f64;
    let mut tan_num = 0.0_f64;
    let mut tan_den = 0.0_f64;

    for layer in &stackup.layers[s_lo + 1..s_hi] {
        if layer.kind != LayerKind::Dielectric {
            continue;
        }
        if !layer.thickness_mm.is_finite() || layer.thickness_mm <= 0.0 {
            return Err(format!(
                "dielectric layer '{}' has invalid thickness {}",
                layer.name, layer.thickness_mm
            ));
        }
        let er = layer
            .epsilon_r
            .ok_or_else(|| format!("dielectric layer '{}' is missing epsilon_r", layer.name))?;
        if !er.is_finite() || er < 1.0 {
            return Err(format!(
                "dielectric layer '{}' has invalid epsilon_r {er}",
                layer.name
            ));
        }
        h_tot += layer.thickness_mm;
        inv_cap_sum += layer.thickness_mm / er;
        if let Some(td) = layer.loss_tangent {
            if td.is_finite() && td >= 0.0 {
                tan_num += layer.thickness_mm * td;
                tan_den += layer.thickness_mm;
            }
        }
    }

    if h_tot <= 0.0 || inv_cap_sum <= 0.0 {
        return Err(format!(
            "no valid dielectric layers found between copper layers {lo_cu} and {hi_cu}"
        ));
    }

    Ok(DielectricSpan {
        from_copper_index: lo_cu,
        to_copper_index: hi_cu,
        thickness_mm: h_tot,
        effective_epsilon_r: h_tot / inv_cap_sum,
        weighted_loss_tangent: if tan_den > 0.0 {
            Some(tan_num / tan_den)
        } else {
            None
        },
    })
}

/// Checks whether the stackup is mirror-symmetric in layer kinds and thicknesses about its
/// mid-plane within `tol_mm` (asymmetry promotes bow/twist during reflow).
pub fn is_stackup_symmetric(stackup: &StackupConfig, tol_mm: f64) -> bool {
    if !tol_mm.is_finite() || tol_mm < 0.0 || stackup.layers.is_empty() {
        return false;
    }
    let n = stackup.layers.len();
    for i in 0..n / 2 {
        let top = &stackup.layers[i];
        let bot = &stackup.layers[n - 1 - i];
        if top.kind != bot.kind {
            return false;
        }
        if (top.thickness_mm - bot.thickness_mm).abs() > tol_mm {
            return false;
        }
    }
    true
}

/// Converts a [`BoardOutline`] into a counter-clockwise closed polygon vertex loop `[mm]`
/// suitable for Gerber `Edge.Cuts`, SVG preview, and placement/routing boundaries.
pub fn outline_to_ccw_polygon_mm(
    outline: &BoardOutline,
    arc_segments_per_corner: usize,
) -> Vec<[f64; 2]> {
    match outline {
        BoardOutline::Rectangle {
            origin_mm: [x0, y0],
            width_mm: w,
            height_mm: h,
            corner_radius_mm,
        } => {
            let x1 = x0 + w;
            let y1 = y0 + h;
            let r = corner_radius_mm.clamp(0.0, 0.5 * w.min(*h));
            if r <= 1e-12 {
                return vec![[*x0, *y0], [x1, *y0], [x1, y1], [*x0, y1]];
            }
            let segs = arc_segments_per_corner.max(2);
            let corners = [
                ([x1 - r, y0 + r], -FRAC_PI_2, 0.0),
                ([x1 - r, y1 - r], 0.0, FRAC_PI_2),
                ([x0 + r, y1 - r], FRAC_PI_2, PI),
                ([x0 + r, y0 + r], PI, 1.5 * PI),
            ];
            let mut pts: Vec<[f64; 2]> = Vec::with_capacity(4 * (segs + 1));
            for (center, a0, a1) in corners {
                for k in 0..=segs {
                    let frac = (k as f64) / (segs as f64);
                    let ang = a0 + (a1 - a0) * frac;
                    let (sa, ca) = ang.sin_cos();
                    let p = [center[0] + r * ca, center[1] + r * sa];
                    let dup_prev = pts
                        .last()
                        .is_some_and(|q| (p[0] - q[0]).hypot(p[1] - q[1]) < 1e-9);
                    if !dup_prev {
                        pts.push(p);
                    }
                }
            }
            if pts.len() >= 2 {
                let first = pts[0];
                let last = pts[pts.len() - 1];
                if (first[0] - last[0]).hypot(first[1] - last[1]) < 1e-9 {
                    pts.pop();
                }
            }
            pts
        }
        BoardOutline::Polygon { points_mm } => {
            let mut pts = points_mm.clone();
            if polygon_signed_area_mm2(&pts) < 0.0 {
                pts.reverse();
            }
            pts
        }
    }
}

// ---------------------------------------------------------------------------
// IPC-2221B Table 6-1 electrical conductor spacing
// ---------------------------------------------------------------------------

/// Conductor environment classification from IPC-2221B Table 6-1 (up to 3050 m altitude).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConductorEnvironment {
    /// Internal copper layers (IPC-2221B Column B1).
    Internal,
    /// External copper layers with permanent polymer solder mask coating (IPC-2221B Column B4).
    ExternalCoated,
    /// Uncoated external copper conductors/pads, sea level to 3050 m (IPC-2221B Column B2).
    ExternalUncoated,
}

/// Minimum conductor-to-conductor clearance `[mm]` per IPC-2221B Table 6-1 for peak DC or AC
/// working voltage `voltage_v` (`>= 0`).
pub fn ipc2221_min_clearance_mm(voltage_v: f64, env: ConductorEnvironment) -> Result<f64, String> {
    if !voltage_v.is_finite() || voltage_v < 0.0 {
        return Err(format!(
            "voltage_v must be finite and >= 0 V (got {voltage_v})"
        ));
    }
    let clr = match env {
        ConductorEnvironment::Internal => {
            if voltage_v <= 30.0 {
                0.05
            } else if voltage_v <= 100.0 {
                0.10
            } else if voltage_v <= 300.0 {
                0.20
            } else if voltage_v <= 500.0 {
                0.25
            } else {
                0.25 + 0.0025 * (voltage_v - 500.0)
            }
        }
        ConductorEnvironment::ExternalCoated => {
            if voltage_v <= 30.0 {
                0.05
            } else if voltage_v <= 100.0 {
                0.13
            } else if voltage_v <= 300.0 {
                0.40
            } else if voltage_v <= 500.0 {
                0.80
            } else {
                0.80 + 0.00305 * (voltage_v - 500.0)
            }
        }
        ConductorEnvironment::ExternalUncoated => {
            if voltage_v <= 30.0 {
                0.10
            } else if voltage_v <= 150.0 {
                0.60
            } else if voltage_v <= 300.0 {
                1.25
            } else if voltage_v <= 500.0 {
                2.50
            } else {
                2.50 + 0.005 * (voltage_v - 500.0)
            }
        }
    };
    Ok(clr)
}

// ---------------------------------------------------------------------------
// Design-rule check diagnostics
// ---------------------------------------------------------------------------

/// Category of a design-rule check violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleKind {
    TraceWidth,
    TraceClearance,
    ViaDrill,
    ViaDiameter,
    ViaAnnularRing,
    ViaAspectRatio,
    ViaLayerSpan,
    EdgeClearance,
    VoltageClearance,
}

/// One structured violation produced when checking a trace, via, point, or net class against
/// the board's design rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleViolation {
    pub kind: RuleKind,
    pub net: String,
    pub actual_mm: f64,
    pub required_mm: f64,
    pub message: String,
}

/// Summary metrics for reporting, CLI inspection, and downstream PCB stages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardSummary {
    pub name: String,
    pub copper_layers: usize,
    pub total_layers: usize,
    pub total_thickness_mm: f64,
    pub is_symmetric: bool,
    pub surface_finish: String,
    pub bounds_min_mm: [f64; 2],
    pub bounds_max_mm: [f64; 2],
    pub width_mm: f64,
    pub height_mm: f64,
    pub outer_area_mm2: f64,
    pub net_area_mm2: f64,
    pub perimeter_mm: f64,
    pub cutout_count: usize,
    pub min_trace_width_mm: f64,
    pub default_trace_width_mm: f64,
    pub min_clearance_mm: f64,
    pub edge_clearance_mm: f64,
    pub min_via_drill_mm: f64,
    pub min_via_diameter_mm: f64,
    pub max_via_aspect_ratio_used: f64,
    pub net_class_count: usize,
}

/// A validated PCB board definition ready for placement, routing, DRC,
/// parasitic extraction, and Gerber/Excellon/SVG export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    config: PcbBoardConfig,
}

impl Board {
    /// Validates `config` and constructs a [`Board`], or returns all structured field issues.
    pub fn new(config: PcbBoardConfig) -> Result<Self, Vec<DfError>> {
        let issues = config.issues();
        if issues.is_empty() {
            Ok(Self { config })
        } else {
            Err(issues)
        }
    }

    /// Validates a standalone [`PcbBoardFile`] and constructs a [`Board`].
    pub fn from_board_file(file: PcbBoardFile) -> Result<Self, Vec<DfError>> {
        let issues = file.validate_issues();
        if issues.is_empty() {
            Ok(Self { config: file.board })
        } else {
            Err(issues)
        }
    }

    /// Extracts and validates the optional `pcb` block of a [`ProjectFile`].
    pub fn from_project(project: &ProjectFile) -> Result<Self, Vec<DfError>> {
        let Some(cfg) = project.pcb.clone() else {
            return Err(vec![DfError::invalid(
                "pcb",
                "project does not define a 'pcb' board block",
            )]);
        };
        Self::new(cfg)
    }

    /// Parses and validates a bare [`PcbBoardConfig`] JSON string.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let cfg: PcbBoardConfig =
            serde_json::from_str(text).map_err(|e| format!("Invalid PCB board JSON: {e}"))?;
        Self::new(cfg).map_err(|issues| join_errors(&issues))
    }

    /// Parses and validates a standalone `.dfpcb.json` ([`PcbBoardFile`]) string.
    pub fn from_file_json(text: &str) -> Result<Self, String> {
        let file: PcbBoardFile =
            serde_json::from_str(text).map_err(|e| format!("Invalid .dfpcb.json file: {e}"))?;
        Self::from_board_file(file).map_err(|issues| join_errors(&issues))
    }

    /// Wraps this board in a versioned [`PcbBoardFile`] envelope.
    pub fn to_board_file(&self) -> PcbBoardFile {
        PcbBoardFile {
            schema_version: PCB_BOARD_SCHEMA_VERSION.to_string(),
            board: self.config.clone(),
        }
    }

    /// Serializes this board as a pretty-printed standalone `.dfpcb.json` string.
    pub fn to_file_json_pretty(&self) -> Result<String, String> {
        let mut s = serde_json::to_string_pretty(&self.to_board_file())
            .map_err(|e| format!("Failed serializing PCB board: {e}"))?;
        s.push('\n');
        Ok(s)
    }

    pub fn config(&self) -> &PcbBoardConfig {
        &self.config
    }

    pub fn stackup(&self) -> &StackupConfig {
        &self.config.stackup
    }

    pub fn outline(&self) -> &BoardOutline {
        &self.config.outline
    }

    pub fn cutouts(&self) -> &[BoardCutout] {
        &self.config.cutouts
    }

    pub fn design_rules(&self) -> &DesignRules {
        &self.config.design_rules
    }

    pub fn total_thickness_mm(&self) -> f64 {
        self.config.total_thickness_mm()
    }

    pub fn copper_layer_count(&self) -> usize {
        self.config.copper_layer_count()
    }

    pub fn layer_spans(&self) -> Vec<LayerSpan> {
        stackup_layer_spans(&self.config.stackup)
    }

    pub fn copper_layers(&self) -> Vec<LayerSpan> {
        copper_layer_spans(&self.config.stackup)
    }

    pub fn dielectric_between(&self, cu_a: usize, cu_b: usize) -> Result<DielectricSpan, String> {
        dielectric_between_copper(&self.config.stackup, cu_a, cu_b)
    }

    pub fn is_stackup_symmetric(&self) -> bool {
        is_stackup_symmetric(&self.config.stackup, 1e-6)
    }

    pub fn bounds_mm(&self) -> ([f64; 2], [f64; 2]) {
        self.config.outline.bounds_mm()
    }

    pub fn outer_area_mm2(&self) -> f64 {
        self.config.outline.area_mm2()
    }

    pub fn net_area_mm2(&self) -> f64 {
        self.config.net_area_mm2()
    }

    pub fn perimeter_mm(&self) -> f64 {
        self.config.outline.perimeter_mm()
    }

    pub fn outline_polygon_mm(&self, arc_segments_per_corner: usize) -> Vec<[f64; 2]> {
        outline_to_ccw_polygon_mm(&self.config.outline, arc_segments_per_corner)
    }

    /// True if `pt` lies on solid board material (inside outline and outside every cutout).
    pub fn contains_point(&self, pt: [f64; 2]) -> bool {
        self.config.contains_point(pt)
    }

    /// Shortest distance `[mm]` from `pt` to the nearest board edge or cutout boundary
    /// (`0.0` if `pt` lies on or outside the solid board).
    pub fn distance_to_edge_mm(&self, pt: [f64; 2]) -> f64 {
        self.config.signed_clearance_mm(pt).max(0.0)
    }

    /// True if a zero-radius point at `pt` satisfies `design_rules.edge_clearance_mm`.
    pub fn is_inside_copper_keepout(&self, pt: [f64; 2]) -> bool {
        self.config.signed_clearance_mm(pt) >= self.config.design_rules.edge_clearance_mm - 1e-9
    }

    /// Resolves effective design rules for `net_name`.
    pub fn effective_rules_for_net(&self, net_name: &str) -> EffectiveNetRules {
        self.config.effective_net_rules(net_name)
    }

    /// Checks a candidate copper trace segment (`width_mm`, `clearance_mm`) on `net_name`.
    pub fn check_trace(
        &self,
        width_mm: f64,
        clearance_mm: f64,
        net_name: &str,
    ) -> Vec<RuleViolation> {
        let mut out = Vec::new();
        let rules = &self.config.design_rules;
        let eff = self.effective_rules_for_net(net_name);
        let class_min_width = rules
            .net_classes
            .get(&eff.class_name)
            .and_then(|c| c.trace_width_mm)
            .unwrap_or(rules.min_trace_width_mm)
            .max(rules.min_trace_width_mm);

        if !width_mm.is_finite() || width_mm < class_min_width - 1e-9 {
            out.push(RuleViolation {
                kind: RuleKind::TraceWidth,
                net: net_name.to_string(),
                actual_mm: width_mm,
                required_mm: class_min_width,
                message: format!(
                    "net '{net_name}' (class '{}') trace width {width_mm:.4} mm < minimum {class_min_width:.4} mm",
                    eff.class_name
                ),
            });
        } else if let Some(mx) = rules.max_trace_width_mm {
            if width_mm > mx + 1e-9 {
                out.push(RuleViolation {
                    kind: RuleKind::TraceWidth,
                    net: net_name.to_string(),
                    actual_mm: width_mm,
                    required_mm: mx,
                    message: format!(
                        "net '{net_name}' trace width {width_mm:.4} mm > maximum {mx:.4} mm"
                    ),
                });
            }
        }

        if !clearance_mm.is_finite() || clearance_mm < eff.clearance_mm - 1e-9 {
            out.push(RuleViolation {
                kind: RuleKind::TraceClearance,
                net: net_name.to_string(),
                actual_mm: clearance_mm,
                required_mm: eff.clearance_mm,
                message: format!(
                    "net '{net_name}' (class '{}') clearance {clearance_mm:.4} mm < minimum {:.4} mm",
                    eff.class_name, eff.clearance_mm
                ),
            });
        }
        out
    }

    /// Checks a candidate via (`drill_mm`, pad `diameter_mm`, copper layer span `start_cu..end_cu`)
    /// on `net_name` against drill, pad, annular ring, aspect ratio, and blind/buried rules.
    pub fn check_via(
        &self,
        drill_mm: f64,
        diameter_mm: f64,
        start_cu: usize,
        end_cu: usize,
        net_name: &str,
    ) -> Vec<RuleViolation> {
        let mut out = Vec::new();
        let rules = &self.config.design_rules;
        let v = &rules.via;
        let eff = self.effective_rules_for_net(net_name);
        let min_drill = rules
            .net_classes
            .get(&eff.class_name)
            .and_then(|c| c.via_drill_mm)
            .unwrap_or(v.min_drill_mm)
            .max(v.min_drill_mm);
        let min_diam = rules
            .net_classes
            .get(&eff.class_name)
            .and_then(|c| c.via_diameter_mm)
            .unwrap_or(v.min_diameter_mm)
            .max(v.min_diameter_mm);

        if !drill_mm.is_finite() || drill_mm < min_drill - 1e-9 {
            out.push(RuleViolation {
                kind: RuleKind::ViaDrill,
                net: net_name.to_string(),
                actual_mm: drill_mm,
                required_mm: min_drill,
                message: format!(
                    "net '{net_name}' via drill {drill_mm:.4} mm < minimum {min_drill:.4} mm"
                ),
            });
        }
        if !diameter_mm.is_finite() || diameter_mm < min_diam - 1e-9 {
            out.push(RuleViolation {
                kind: RuleKind::ViaDiameter,
                net: net_name.to_string(),
                actual_mm: diameter_mm,
                required_mm: min_diam,
                message: format!(
                    "net '{net_name}' via pad diameter {diameter_mm:.4} mm < minimum {min_diam:.4} mm"
                ),
            });
        }
        if drill_mm.is_finite() && diameter_mm.is_finite() {
            let ring = 0.5 * (diameter_mm - drill_mm);
            if ring < v.min_annular_ring_mm - 1e-9 {
                out.push(RuleViolation {
                    kind: RuleKind::ViaAnnularRing,
                    net: net_name.to_string(),
                    actual_mm: ring,
                    required_mm: v.min_annular_ring_mm,
                    message: format!(
                        "net '{net_name}' via annular ring {ring:.4} mm < minimum {:.4} mm",
                        v.min_annular_ring_mm
                    ),
                });
            }
        }

        let cu_spans = self.copper_layers();
        let n_cu = cu_spans.len();
        if n_cu < 2 || start_cu >= n_cu || end_cu >= n_cu || start_cu == end_cu {
            out.push(RuleViolation {
                kind: RuleKind::ViaLayerSpan,
                net: net_name.to_string(),
                actual_mm: 0.0,
                required_mm: 0.0,
                message: format!(
                    "net '{net_name}' via copper span ({start_cu} -> {end_cu}) is invalid for {n_cu}-copper-layer stackup"
                ),
            });
            return out;
        }

        let (lo, hi) = if start_cu < end_cu {
            (start_cu, end_cu)
        } else {
            (end_cu, start_cu)
        };
        let is_through = lo == 0 && hi == n_cu - 1;
        if !is_through && !v.allow_blind_buried {
            out.push(RuleViolation {
                kind: RuleKind::ViaLayerSpan,
                net: net_name.to_string(),
                actual_mm: 0.0,
                required_mm: 0.0,
                message: format!(
                    "net '{net_name}' blind/buried via ({lo} -> {hi}) is not permitted (allow_blind_buried = false)"
                ),
            });
        }

        let span_mm = if is_through {
            self.total_thickness_mm()
        } else {
            (cu_spans[lo].z_top_mm - cu_spans[hi].z_bottom_mm).abs()
        };
        if drill_mm.is_finite() && drill_mm > 0.0 {
            let aspect = span_mm / drill_mm;
            if aspect > v.max_aspect_ratio + 1e-9 {
                let min_for_aspect = span_mm / v.max_aspect_ratio;
                out.push(RuleViolation {
                    kind: RuleKind::ViaAspectRatio,
                    net: net_name.to_string(),
                    actual_mm: drill_mm,
                    required_mm: min_for_aspect,
                    message: format!(
                        "net '{net_name}' via aspect ratio {aspect:.2}:1 exceeds max {:.2}:1 (need drill >= {min_for_aspect:.4} mm for {span_mm:.3} mm span)",
                        v.max_aspect_ratio
                    ),
                });
            }
        }
        out
    }

    /// Checks whether a circular copper feature of radius `feature_radius_mm` centered at `pt`
    /// respects `design_rules.edge_clearance_mm` from the outer board outline and every cutout.
    pub fn check_copper_point(
        &self,
        pt: [f64; 2],
        feature_radius_mm: f64,
        net_name: &str,
    ) -> Vec<RuleViolation> {
        let mut out = Vec::new();
        let req = self.config.design_rules.edge_clearance_mm;
        if !pt[0].is_finite()
            || !pt[1].is_finite()
            || !feature_radius_mm.is_finite()
            || feature_radius_mm < 0.0
        {
            out.push(RuleViolation {
                kind: RuleKind::EdgeClearance,
                net: net_name.to_string(),
                actual_mm: f64::NAN,
                required_mm: req,
                message: format!(
                    "net '{net_name}' has non-finite point or negative feature radius"
                ),
            });
            return out;
        }
        let actual = self.config.signed_clearance_mm(pt) - feature_radius_mm;
        if actual < req - 1e-9 {
            out.push(RuleViolation {
                kind: RuleKind::EdgeClearance,
                net: net_name.to_string(),
                actual_mm: actual,
                required_mm: req,
                message: format!(
                    "net '{net_name}' copper edge clearance at ({:.3}, {:.3}) is {actual:.4} mm < required {req:.4} mm",
                    pt[0], pt[1]
                ),
            });
        }
        out
    }

    /// Checks every net class with a configured `max_voltage_v` against IPC-2221B Table 6-1
    /// minimum conductor spacing for `env`.
    pub fn check_voltage_clearances(&self, env: ConductorEnvironment) -> Vec<RuleViolation> {
        let mut out = Vec::new();
        let rules = &self.config.design_rules;
        for (cls_name, cls) in &rules.net_classes {
            let Some(v) = cls.max_voltage_v else {
                continue;
            };
            let Ok(req) = ipc2221_min_clearance_mm(v, env) else {
                continue;
            };
            let actual = cls.clearance_mm.unwrap_or(rules.min_clearance_mm);
            if actual < req - 1e-9 {
                out.push(RuleViolation {
                    kind: RuleKind::VoltageClearance,
                    net: cls_name.clone(),
                    actual_mm: actual,
                    required_mm: req,
                    message: format!(
                        "net class '{cls_name}' ({v:.1} V, {env:?}) clearance {actual:.4} mm < IPC-2221B minimum {req:.4} mm"
                    ),
                });
            }
        }
        out
    }

    /// Builds a serializable summary snapshot of this board definition.
    pub fn summary(&self) -> BoardSummary {
        let (mn, mx) = self.bounds_mm();
        let total_t = self.total_thickness_mm();
        let min_drill = self.config.design_rules.via.min_drill_mm;
        let aspect = if min_drill > 0.0 {
            total_t / min_drill
        } else {
            0.0
        };
        BoardSummary {
            name: self.config.name.clone(),
            copper_layers: self.copper_layer_count(),
            total_layers: self.config.stackup.layers.len(),
            total_thickness_mm: total_t,
            is_symmetric: self.is_stackup_symmetric(),
            surface_finish: self.config.stackup.surface_finish.clone(),
            bounds_min_mm: mn,
            bounds_max_mm: mx,
            width_mm: mx[0] - mn[0],
            height_mm: mx[1] - mn[1],
            outer_area_mm2: self.outer_area_mm2(),
            net_area_mm2: self.net_area_mm2(),
            perimeter_mm: self.perimeter_mm(),
            cutout_count: self.config.cutouts.len(),
            min_trace_width_mm: self.config.design_rules.min_trace_width_mm,
            default_trace_width_mm: self.config.design_rules.default_trace_width_mm,
            min_clearance_mm: self.config.design_rules.min_clearance_mm,
            edge_clearance_mm: self.config.design_rules.edge_clearance_mm,
            min_via_drill_mm: min_drill,
            min_via_diameter_mm: self.config.design_rules.via.min_diameter_mm,
            max_via_aspect_ratio_used: aspect,
            net_class_count: self.config.design_rules.net_classes.len(),
        }
    }
}

// ---------------------------------------------------------------------------
// Standard stackup, rule, and detector-board presets
// ---------------------------------------------------------------------------

/// Standard symmetric 1.60 mm 2-layer FR-4 stackup (1 oz copper, `ε_r = 4.4`, ENIG finish).
pub fn standard_2layer_fr4_stackup() -> StackupConfig {
    StackupConfig {
        layers: vec![
            StackupLayer {
                name: "F.Mask".to_string(),
                kind: LayerKind::SolderMask,
                thickness_mm: 0.015,
                material: "LPI Solder Mask".to_string(),
                epsilon_r: Some(3.5),
                loss_tangent: Some(0.025),
                conductivity_s_m: None,
                role: None,
            },
            StackupLayer {
                name: "F.Cu".to_string(),
                kind: LayerKind::Copper,
                thickness_mm: COPPER_MM_PER_OZ,
                material: "Cu 1oz".to_string(),
                epsilon_r: None,
                loss_tangent: None,
                conductivity_s_m: Some(DEFAULT_COPPER_CONDUCTIVITY_S_M),
                role: Some(CopperRole::Signal),
            },
            StackupLayer {
                name: "Core".to_string(),
                kind: LayerKind::Dielectric,
                thickness_mm: 1.500,
                material: "FR-4".to_string(),
                epsilon_r: Some(4.4),
                loss_tangent: Some(0.020),
                conductivity_s_m: None,
                role: None,
            },
            StackupLayer {
                name: "B.Cu".to_string(),
                kind: LayerKind::Copper,
                thickness_mm: COPPER_MM_PER_OZ,
                material: "Cu 1oz".to_string(),
                epsilon_r: None,
                loss_tangent: None,
                conductivity_s_m: Some(DEFAULT_COPPER_CONDUCTIVITY_S_M),
                role: Some(CopperRole::Plane),
            },
            StackupLayer {
                name: "B.Mask".to_string(),
                kind: LayerKind::SolderMask,
                thickness_mm: 0.015,
                material: "LPI Solder Mask".to_string(),
                epsilon_r: Some(3.5),
                loss_tangent: Some(0.025),
                conductivity_s_m: None,
                role: None,
            },
        ],
        target_thickness_mm: Some(1.60),
        surface_finish: "ENIG".to_string(),
    }
}

/// Standard symmetric 1.60 mm 4-layer FR-4 stackup (`F.Cu` / `In1.GND` / `In2.PWR` / `B.Cu`, 1 oz).
pub fn standard_4layer_fr4_stackup() -> StackupConfig {
    StackupConfig {
        layers: vec![
            StackupLayer {
                name: "F.Mask".to_string(),
                kind: LayerKind::SolderMask,
                thickness_mm: 0.015,
                material: "LPI Solder Mask".to_string(),
                epsilon_r: Some(3.5),
                loss_tangent: Some(0.025),
                conductivity_s_m: None,
                role: None,
            },
            StackupLayer {
                name: "F.Cu".to_string(),
                kind: LayerKind::Copper,
                thickness_mm: COPPER_MM_PER_OZ,
                material: "Cu 1oz".to_string(),
                epsilon_r: None,
                loss_tangent: None,
                conductivity_s_m: Some(DEFAULT_COPPER_CONDUCTIVITY_S_M),
                role: Some(CopperRole::Signal),
            },
            StackupLayer {
                name: "Prepreg1".to_string(),
                kind: LayerKind::Dielectric,
                thickness_mm: 0.200,
                material: "FR-4 2116".to_string(),
                epsilon_r: Some(4.2),
                loss_tangent: Some(0.018),
                conductivity_s_m: None,
                role: None,
            },
            StackupLayer {
                name: "In1.GND".to_string(),
                kind: LayerKind::Copper,
                thickness_mm: COPPER_MM_PER_OZ,
                material: "Cu 1oz".to_string(),
                epsilon_r: None,
                loss_tangent: None,
                conductivity_s_m: Some(DEFAULT_COPPER_CONDUCTIVITY_S_M),
                role: Some(CopperRole::Plane),
            },
            StackupLayer {
                name: "Core".to_string(),
                kind: LayerKind::Dielectric,
                thickness_mm: 1.030,
                material: "FR-4 Core".to_string(),
                epsilon_r: Some(4.4),
                loss_tangent: Some(0.020),
                conductivity_s_m: None,
                role: None,
            },
            StackupLayer {
                name: "In2.PWR".to_string(),
                kind: LayerKind::Copper,
                thickness_mm: COPPER_MM_PER_OZ,
                material: "Cu 1oz".to_string(),
                epsilon_r: None,
                loss_tangent: None,
                conductivity_s_m: Some(DEFAULT_COPPER_CONDUCTIVITY_S_M),
                role: Some(CopperRole::Plane),
            },
            StackupLayer {
                name: "Prepreg2".to_string(),
                kind: LayerKind::Dielectric,
                thickness_mm: 0.200,
                material: "FR-4 2116".to_string(),
                epsilon_r: Some(4.2),
                loss_tangent: Some(0.018),
                conductivity_s_m: None,
                role: None,
            },
            StackupLayer {
                name: "B.Cu".to_string(),
                kind: LayerKind::Copper,
                thickness_mm: COPPER_MM_PER_OZ,
                material: "Cu 1oz".to_string(),
                epsilon_r: None,
                loss_tangent: None,
                conductivity_s_m: Some(DEFAULT_COPPER_CONDUCTIVITY_S_M),
                role: Some(CopperRole::Signal),
            },
            StackupLayer {
                name: "B.Mask".to_string(),
                kind: LayerKind::SolderMask,
                thickness_mm: 0.015,
                material: "LPI Solder Mask".to_string(),
                epsilon_r: Some(3.5),
                loss_tangent: Some(0.025),
                conductivity_s_m: None,
                role: None,
            },
        ],
        target_thickness_mm: Some(1.60),
        surface_finish: "ENIG".to_string(),
    }
}

/// Standard 6/6 mil (`0.15 mm`) 2-layer prototype design rules.
pub fn standard_design_rules() -> DesignRules {
    DesignRules::default()
}

/// Fine-pitch (`0.10 mm` trace/space, `0.20/0.45 mm` via) design rules for dense SiPM/ASIC boards.
pub fn fine_pitch_design_rules() -> DesignRules {
    DesignRules {
        min_trace_width_mm: 0.10,
        default_trace_width_mm: 0.15,
        max_trace_width_mm: None,
        min_clearance_mm: 0.10,
        min_hole_to_copper_mm: 0.20,
        edge_clearance_mm: 0.25,
        silkscreen_clearance_mm: 0.12,
        via: ViaRules {
            min_drill_mm: 0.20,
            default_drill_mm: 0.25,
            min_annular_ring_mm: 0.10,
            min_diameter_mm: 0.45,
            default_diameter_mm: 0.50,
            max_aspect_ratio: 10.0,
            allow_blind_buried: false,
            allow_via_in_pad: false,
        },
        net_classes: BTreeMap::new(),
    }
}

/// Conservative high-voltage detector front-end rules (e.g. CdTe/PMT HV bias up to ~1000 V,
/// meeting IPC-2221B B4 coated spacing with `"hv_bias"` class at `2.50 mm` clearance).
pub fn high_voltage_detector_rules() -> DesignRules {
    let mut net_classes = BTreeMap::new();
    net_classes.insert(
        "hv_bias".to_string(),
        NetClassRule {
            description: "High-voltage detector bias (up to 1000 V, IPC-2221B B4 >= 2.325 mm)"
                .to_string(),
            trace_width_mm: Some(0.35),
            clearance_mm: Some(2.50),
            via_drill_mm: Some(0.40),
            via_diameter_mm: Some(0.80),
            max_voltage_v: Some(1000.0),
            nets: vec!["HV_BIAS".to_string(), "HV_CATHODE".to_string()],
        },
    );
    DesignRules {
        min_trace_width_mm: 0.25,
        default_trace_width_mm: 0.30,
        max_trace_width_mm: None,
        min_clearance_mm: 0.30,
        min_hole_to_copper_mm: 0.40,
        edge_clearance_mm: 0.50,
        silkscreen_clearance_mm: 0.20,
        via: ViaRules {
            min_drill_mm: 0.35,
            default_drill_mm: 0.40,
            min_annular_ring_mm: 0.15,
            min_diameter_mm: 0.70,
            default_diameter_mm: 0.80,
            max_aspect_ratio: 8.0,
            allow_blind_buried: false,
            allow_via_in_pad: false,
        },
        net_classes,
    }
}

/// Ready-to-use 2-layer 35 × 25 mm FR-4 carrier board for the LYSO + SiPM + Fast TIA benchmark.
pub fn sipm_tia_carrier_board() -> Result<Board, Vec<DfError>> {
    let mut rules = standard_design_rules();
    rules.net_classes.insert(
        "hv_bias".to_string(),
        NetClassRule {
            description: "SiPM reverse bias (up to 60 V)".to_string(),
            trace_width_mm: Some(0.25),
            clearance_mm: Some(0.40),
            via_drill_mm: Some(0.30),
            via_diameter_mm: Some(0.65),
            max_voltage_v: Some(60.0),
            nets: vec!["V_BIAS".to_string(), "HV_SIPM".to_string()],
        },
    );
    rules.net_classes.insert(
        "power".to_string(),
        NetClassRule {
            description: "Low-impedance supply and ground return".to_string(),
            trace_width_mm: Some(0.50),
            clearance_mm: Some(0.20),
            via_drill_mm: Some(0.35),
            via_diameter_mm: Some(0.70),
            max_voltage_v: Some(5.0),
            nets: vec!["VCC".to_string(), "GND".to_string(), "0".to_string()],
        },
    );
    rules.net_classes.insert(
        "analog_tia".to_string(),
        NetClassRule {
            description: "Sensitive TIA summing node and output".to_string(),
            trace_width_mm: Some(0.20),
            clearance_mm: Some(0.25),
            via_drill_mm: None,
            via_diameter_mm: None,
            max_voltage_v: Some(3.3),
            nets: vec!["det_in".to_string(), "v_out".to_string()],
        },
    );

    Board::new(PcbBoardConfig {
        name: "LYSO SiPM + Fast TIA 2-Layer Carrier".to_string(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 35.0,
            height_mm: 25.0,
            corner_radius_mm: 2.0,
        },
        cutouts: vec![
            BoardCutout::Hole {
                id: "MH1".to_string(),
                center_mm: [3.5, 3.5],
                diameter_mm: 2.7,
                plated: false,
            },
            BoardCutout::Hole {
                id: "MH2".to_string(),
                center_mm: [31.5, 3.5],
                diameter_mm: 2.7,
                plated: false,
            },
            BoardCutout::Hole {
                id: "MH3".to_string(),
                center_mm: [31.5, 21.5],
                diameter_mm: 2.7,
                plated: false,
            },
            BoardCutout::Hole {
                id: "MH4".to_string(),
                center_mm: [3.5, 21.5],
                diameter_mm: 2.7,
                plated: false,
            },
        ],
        design_rules: rules,
    })
}
