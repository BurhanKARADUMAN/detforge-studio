//! Steady-state layered-plate PCB thermal solver with bidirectional DC Joule-heating coupling.
//!
//! Each copper layer in the stackup is a 2D thermal sheet whose local in-plane thermal conductance
//! combines the true copper coverage (tracks, pads, vias, and filled zones) with its share of the
//! FR-4 dielectric. Adjacent copper layers couple through the dielectric thickness and through
//! plated via / through-hole copper barrels. Top and bottom outer surfaces reject heat via
//! convection and nonlinear Stefan-Boltzmann radiation; optional fixed-temperature clamps or board
//! edges provide Dirichlet sinks.
//!
//! When `dc_nets` are configured, copper Joule heating comes from [`super::dc`] and the spatially
//! varying board temperature feeds back into local copper resistivity
//! `rho(T) = rho_20 * (1 + alpha * (T - 20))` via Picard fixed-point iteration until temperature
//! and copper power converge (or thermal runaway is detected).
//!
//! Nothing is assumed silently: missing required physical parameters fail with `eksik girdi`, and
//! every value and modelling assumption used is returned in [`ThermalResult::assumptions`].

use super::dc::{
    check_range, missing, same_net, text, DcConfig, DcLoad, DcSource, PreparedDcNet, Range, Text,
    MAX_TERMINALS, MIN_COPPER_TEMP_C,
};
use super::thermal_grid::{
    node_count, CuShape, FixedShape, FixedSpec, GridEdge, LayerSpec, ThermalConductances,
    ThermalCutout, ThermalGrid, ThermalMaterials, ThermalSurfaceBc, ThermalVia,
};
pub use super::thermal_grid::{MAX_THERMAL_NODES, STEFAN_BOLTZMANN_W_M2K4, THERMAL_BYTES_PER_NODE};
use crate::board::{copper_layer_spans, stackup_layer_spans, LayerKind};
use crate::doc::{outline_segments_to_ccw_polygon, sample_arc_points, CutoutKind, PcbDoc};
use crate::footprint::PadKind;
use crate::parasitics::{COPPER_REF_TEMP_C, COPPER_TEMP_COEFF_PER_K};
use crate::placement::BoardSide;
use crate::zone::{extract_world_pads, polygon_bbox, ZoneFillConfig};
use df_core::{DfError, ErrorKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const THERMAL_SIM_SCHEMA: &str = "detforge.pcb-sim-thermal/v1";

const AUTO_THERMAL_NODES: usize = 60_000;
const AUTO_MIN_PITCH_MM: f64 = 0.25;
const MAX_MEMORY_MB: f64 = 500.0;
const MAX_PARTS_INPUT: usize = 2_000;
const MAX_MAP_CELLS: usize = 250_000;
const ARC_STEPS: usize = 32;
const FP_MAX_ITER: usize = 50;
const FP_TEMP_TOL_C: f64 = 1.0e-4;
const FP_POWER_REL_TOL: f64 = 1.0e-6;
const MAX_PHYSICAL_TEMP_C: f64 = 500.0;
const MIN_PHYSICAL_TEMP_C: f64 = MIN_COPPER_TEMP_C;

/// Literature-sourced convection heat-transfer coefficient range `[W/(m^2 K)]`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConvectionReference {
    pub id: &'static str,
    pub label: Text,
    pub h_w_m2k: [f64; 2],
    pub source: &'static str,
}

/// Standard textbook convection coefficient ranges (`[min, max]` in `W/(m^2 K)`).
///
/// Ranges are taken from Bergman, Lavine, Incropera & DeWitt, *Fundamentals of Heat and Mass
/// Transfer*, 7th ed., Table 1.1 ("Typical values of the convection heat transfer coefficient").
pub fn convection_reference_intervals() -> Vec<ConvectionReference> {
    vec![
        ConvectionReference {
            id: "free_convection_gases",
            label: text("Gazlarda doğal taşınım", "Free convection in gases"),
            h_w_m2k: [2.0, 25.0],
            source: "Bergman, Lavine, Incropera & DeWitt, Fundamentals of Heat and Mass Transfer, 7th ed., Table 1.1",
        },
        ConvectionReference {
            id: "forced_convection_gases",
            label: text("Gazlarda zorlanmış taşınım", "Forced convection in gases"),
            h_w_m2k: [25.0, 250.0],
            source: "Bergman, Lavine, Incropera & DeWitt, Fundamentals of Heat and Mass Transfer, 7th ed., Table 1.1",
        },
    ]
}

/// Power dissipation of one placed component on the board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalPart {
    pub refdes: String,
    /// Dissipated power `[W]`, applied uniformly over the component's package footprint area.
    #[serde(default)]
    pub power_w: Option<Range>,
    /// Optional datasheet junction-to-board thermal resistance `theta_JB` `[K/W]`.
    /// When present, `junction_temp_c = board_temp_c + power_w * theta_jb_k_w`.
    #[serde(default)]
    pub theta_jb_k_w: Option<Range>,
}

/// Board edge side for a clamped fixed-temperature boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardEdge {
    Left,
    Right,
    Bottom,
    Top,
}

/// Geometric region on the board used by [`ThermalHeatSource`] and [`ThermalBoundary`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ThermalRegion {
    Rect {
        x0_mm: f64,
        y0_mm: f64,
        x1_mm: f64,
        y1_mm: f64,
    },
    Disc {
        center_mm: [f64; 2],
        radius_mm: f64,
    },
    Edge {
        side: BoardEdge,
    },
}

/// Explicit surface or volumetric heat patch (e.g. bonded crystal heater or test source).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalHeatSource {
    pub label: String,
    pub region: ThermalRegion,
    /// Copper layer name (e.g. `"F.Cu"` or `"B.Cu"`), or `None` to split equally across all layers.
    #[serde(default)]
    pub layer: Option<String>,
    #[serde(default)]
    pub power_w: Option<Range>,
}

/// Fixed-temperature (Dirichlet) thermal boundary such as a cold plate or chassis clamp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalBoundary {
    pub label: String,
    pub region: ThermalRegion,
    /// Copper layer name, or `None` to clamp through the entire board thickness.
    #[serde(default)]
    pub layer: Option<String>,
    #[serde(default)]
    pub temperature_c: Option<f64>,
}

/// One electrical net coupled bidirectionally to [`super::dc`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalDcNet {
    pub net: String,
    pub sources: Vec<DcSource>,
    pub loads: Vec<DcLoad>,
    /// Optional explicit DC solver grid pitch `[mm]`; chosen automatically when absent.
    #[serde(default)]
    pub grid_pitch_mm: Option<f64>,
}

/// Full configuration for [`simulate_thermal`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ThermalConfig {
    /// Ambient air and surrounding enclosure temperature `[degC]`.
    pub ambient_c: Option<Range>,
    /// Convective heat transfer coefficient on the top face `[W/(m^2 K)]`.
    /// Supply a sourced interval (see [`convection_reference_intervals`]) rather than a single value.
    pub convection_top_w_m2k: Option<Range>,
    /// Convective heat transfer coefficient on the bottom face `[W/(m^2 K)]`.
    pub convection_bottom_w_m2k: Option<Range>,
    /// Surface thermal emissivity on the top face `[0, 1]` (`0` disables top radiation).
    pub emissivity_top: Option<Range>,
    /// Surface thermal emissivity on the bottom face `[0, 1]` (`0` disables bottom radiation).
    pub emissivity_bottom: Option<Range>,
    /// Copper thermal conductivity `[W/(m K)]`.
    pub copper_k_w_mk: Option<Range>,
    /// Dielectric (FR-4) in-plane thermal conductivity `[W/(m K)]`.
    pub dielectric_k_in_plane_w_mk: Option<Range>,
    /// Dielectric (FR-4) through-plane thermal conductivity `[W/(m K)]`.
    pub dielectric_k_through_w_mk: Option<Range>,
    /// Barrel plating thickness of vias and plated holes `[mm]`; required when the board has them.
    pub via_plating_mm: Option<Range>,
    /// Powered components mapped onto their footprint package area.
    pub parts: Vec<ThermalPart>,
    /// Optional extra heat patches.
    pub heat_sources: Vec<ThermalHeatSource>,
    /// Coupled DC nets whose copper Joule loss heats the board and whose resistivity follows `T`.
    pub dc_nets: Vec<ThermalDcNet>,
    /// Optional fixed-temperature regions or clamped board edges.
    pub fixed_temperatures: Vec<ThermalBoundary>,
    /// Optional pad labels (`refdes.pad`) at which to report exact sampled temperatures.
    pub probe_pads: Vec<String>,
    /// Explicit thermal grid pitch `[mm]`; chosen automatically when absent.
    pub grid_pitch_mm: Option<f64>,
    /// Return per-layer maps with at most this many cells each (no maps when absent).
    pub map_cells: Option<usize>,
}

/// Request body of `POST /api/pcb/sim/thermal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalRequest {
    pub doc: PcbDoc,
    #[serde(default)]
    pub config: ThermalConfig,
}

/// One value or modelling choice behind the thermal result.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalAssumption {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Range>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub unit: &'static str,
    pub note: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalPartResult {
    pub refdes: String,
    pub side: String,
    pub package_area_mm2: f64,
    pub power_w: [f64; 2],
    /// Area-weighted mean board temperature under the package `[degC]`, `[min, max]` across cases.
    pub board_temp_c: [f64; 2],
    /// Peak board temperature under the package `[degC]`, `[min, max]` across cases.
    pub max_temp_c: [f64; 2],
    /// Estimated junction temperature `[degC]`, present only when `theta_jb_k_w` was provided.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub junction_temp_c: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalProbeResult {
    pub pad: String,
    pub layer: String,
    pub position_mm: [f64; 2],
    pub temp_c: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalDcNetResult {
    pub net: String,
    pub copper_power_w: [f64; 2],
    pub load_voltage_v: Vec<[f64; 2]>,
    pub load_drop_mv: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalLayerResult {
    pub layer: String,
    pub copper_thickness_mm: f64,
    pub copper_coverage_frac: f64,
    pub min_temp_c: f64,
    pub mean_temp_c: f64,
    pub max_temp_c: f64,
    pub heat_w: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalEnergyBalance {
    pub part_heat_w: f64,
    pub source_heat_w: f64,
    pub copper_heat_w: f64,
    pub total_gen_w: f64,
    pub conv_top_w: f64,
    pub conv_bottom_w: f64,
    pub rad_top_w: f64,
    pub rad_bottom_w: f64,
    /// Net heat leaving the board into fixed-temperature boundaries `[W]` (negative when heat enters).
    pub boundary_out_w: f64,
    pub balance_rel: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalCaseDcNet {
    pub net: String,
    pub copper_power_w: f64,
    pub load_voltage_v: Vec<f64>,
    pub load_drop_mv: Vec<f64>,
    pub source_current_a: Vec<f64>,
    pub current_balance_rel: f64,
    pub power_balance_rel: f64,
    pub solver_iterations: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalCase {
    pub ambient_c: f64,
    pub convection_top_w_m2k: f64,
    pub convection_bottom_w_m2k: f64,
    pub emissivity_top: f64,
    pub emissivity_bottom: f64,
    pub copper_k_w_mk: f64,
    pub dielectric_k_in_plane_w_mk: f64,
    pub dielectric_k_through_w_mk: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via_plating_mm: Option<f64>,
    pub min_temp_c: f64,
    pub mean_temp_c: f64,
    pub max_temp_c: f64,
    pub layers: Vec<ThermalLayerResult>,
    pub energy: ThermalEnergyBalance,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dc_nets: Vec<ThermalCaseDcNet>,
    pub newton_iterations: usize,
    pub linear_iterations: usize,
    pub coupling_iterations: usize,
    pub coupling_delta_t_c: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalMesh {
    pub pitch_x_mm: f64,
    pub pitch_y_mm: f64,
    pub nx: usize,
    pub ny: usize,
    pub layers: usize,
    pub active_nodes: usize,
    pub total_nodes: usize,
    pub node_limit: usize,
    pub board_area_mm2: f64,
    pub memory_estimate_mb: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coarse_grid_change_rel: Option<f64>,
}

/// Layer map of the hottest solved case: row by row from `y0_mm`, `null` outside the board.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalMap {
    pub layer: String,
    pub x0_mm: f64,
    pub y0_mm: f64,
    pub cell_x_mm: f64,
    pub cell_y_mm: f64,
    pub nx: usize,
    pub ny: usize,
    pub temp_c: Vec<Option<f64>>,
    pub heat_w: Vec<Option<f32>>,
    pub copper_frac: Vec<Option<f32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalResult {
    pub schema: &'static str,
    pub validation: Text,
    pub assumptions: Vec<ThermalAssumption>,
    pub warnings: Vec<Text>,
    pub min_temp_c: [f64; 2],
    pub mean_temp_c: [f64; 2],
    pub max_temp_c: [f64; 2],
    pub total_power_w: [f64; 2],
    pub copper_power_w: [f64; 2],
    pub parts: Vec<ThermalPartResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub probes: Vec<ThermalProbeResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dc_nets: Vec<ThermalDcNetResult>,
    pub mesh: ThermalMesh,
    pub cases: Vec<ThermalCase>,
    /// Index in [`Self::cases`] of the hottest solved case (shown in [`Self::maps`]).
    pub hottest_case_index: usize,
    /// Index in [`Self::cases`] of the coldest solved case (shown in [`Self::coldest_maps`] when
    /// distinct from `hottest_case_index`).
    pub coldest_case_index: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub maps: Vec<ThermalMap>,
    /// Layer maps of the coldest solved case when multiple distinct cases were solved.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coldest_maps: Vec<ThermalMap>,
}

struct PartGeom {
    refdes: String,
    side: BoardSide,
    layer: usize,
    center: [f64; 2],
    rot_deg: f64,
    local_box: [f64; 4],
    package_area_mm2: f64,
    power_bounds: [f64; 2],
    theta_jb_bounds: Option<[f64; 2]>,
    explicitly_powered: bool,
}

struct SourceGeom {
    layers: Vec<usize>,
    shape: FixedShape,
    power_bounds: [f64; 2],
}

struct ProbeGeom {
    pad: String,
    layer_idx: usize,
    layer_name: String,
    pos: [f64; 2],
}

struct ThermalModel {
    outline: Vec<[f64; 2]>,
    cutouts: Vec<ThermalCutout>,
    layer_names: Vec<String>,
    layers: Vec<LayerSpec>,
    vias: Vec<ThermalVia>,
    parts: Vec<PartGeom>,
    sources: Vec<SourceGeom>,
    fixed: Vec<FixedSpec>,
    probes: Vec<ProbeGeom>,
    dc_nets: Vec<PreparedDcNet>,
    dc_load_bounds: Vec<Vec<[f64; 2]>>,
    min_part_dim_mm: f64,
    total_diel_mm: f64,
    has_solder_mask: bool,
}

#[derive(Clone)]
struct ThermalCorner {
    ambient_c: f64,
    h_top: f64,
    h_bot: f64,
    eps_top: f64,
    eps_bot: f64,
    copper_k: f64,
    diel_k_xy: f64,
    diel_k_z: f64,
    via_plating_mm: Option<f64>,
    part_power_w: Vec<f64>,
    part_theta_jb: Vec<Option<f64>>,
    source_power_w: Vec<f64>,
    dc_loads_a: Vec<Vec<f64>>,
}

struct SolvedCaseData {
    case: ThermalCase,
    part_board_t: Vec<f64>,
    part_max_t: Vec<f64>,
    part_junction_t: Vec<Option<f64>>,
    probe_t: Vec<f64>,
    maps: Vec<ThermalMap>,
}

fn validate_region(
    path: &str,
    region: &ThermalRegion,
    allow_edge: bool,
    issues: &mut Vec<DfError>,
) -> Option<FixedShape> {
    match region {
        ThermalRegion::Rect {
            x0_mm,
            y0_mm,
            x1_mm,
            y1_mm,
        } => {
            if !x0_mm.is_finite()
                || !y0_mm.is_finite()
                || !x1_mm.is_finite()
                || !y1_mm.is_finite()
                || x1_mm <= x0_mm
                || y1_mm <= y0_mm
            {
                issues.push(DfError::invalid(
                    path,
                    "rect region requires finite x0_mm < x1_mm and y0_mm < y1_mm",
                ));
                None
            } else {
                Some(FixedShape::Rect {
                    x0: *x0_mm,
                    y0: *y0_mm,
                    x1: *x1_mm,
                    y1: *y1_mm,
                })
            }
        }
        ThermalRegion::Disc {
            center_mm,
            radius_mm,
        } => {
            if !center_mm[0].is_finite()
                || !center_mm[1].is_finite()
                || !radius_mm.is_finite()
                || *radius_mm <= 0.0
            {
                issues.push(DfError::invalid(
                    path,
                    "disc region requires finite center_mm and radius_mm > 0",
                ));
                None
            } else {
                Some(FixedShape::Disc {
                    center: *center_mm,
                    radius: *radius_mm,
                })
            }
        }
        ThermalRegion::Edge { side } => {
            if !allow_edge {
                issues.push(DfError::invalid(
                    path,
                    "edge region is only supported for fixed_temperatures",
                ));
                None
            } else {
                Some(FixedShape::Edge(match side {
                    BoardEdge::Left => GridEdge::Left,
                    BoardEdge::Right => GridEdge::Right,
                    BoardEdge::Bottom => GridEdge::Bottom,
                    BoardEdge::Top => GridEdge::Top,
                }))
            }
        }
    }
}

fn resolve_layers(
    path: &str,
    layer: Option<&str>,
    doc: &PcbDoc,
    n_layers: usize,
    issues: &mut Vec<DfError>,
) -> Vec<usize> {
    match layer {
        None => (0..n_layers).collect(),
        Some(name) => match doc.board.stackup.copper_index(name) {
            Some(idx) => vec![idx],
            None => {
                issues.push(DfError::invalid(
                    path,
                    format!("copper layer '{name}' not found in stackup"),
                ));
                Vec::new()
            }
        },
    }
}

fn prefix_dc_issues(idx: usize, errs: Vec<DfError>) -> Vec<DfError> {
    errs.into_iter()
        .map(|mut e| {
            if let Some(p) = e.path.take() {
                let prefixed = if let Some(rest) = p.strip_prefix("config.") {
                    format!("config.dc_nets[{idx}].{rest}")
                } else {
                    format!("config.dc_nets[{idx}].{p}")
                };
                e.path = Some(prefixed);
            }
            e
        })
        .collect()
}

fn build_model(doc: &PcbDoc, cfg: &ThermalConfig) -> Result<ThermalModel, Vec<DfError>> {
    let mut issues = Vec::new();
    let outline = outline_segments_to_ccw_polygon(&doc.board.outline, 16)
        .map_err(|e| vec![DfError::invalid("board.outline", e)])?;
    let mut cutouts = Vec::with_capacity(doc.board.cutouts.len());
    for (i, c) in doc.board.cutouts.iter().enumerate() {
        match c.kind {
            CutoutKind::Hole => match (c.center, c.dia) {
                (Some(center), Some(dia)) if dia.is_finite() && dia > 0.0 => {
                    cutouts.push(ThermalCutout::Hole {
                        center,
                        radius: 0.5 * dia,
                    });
                }
                _ => issues.push(DfError::invalid(
                    format!("board.cutouts[{i}]"),
                    "hole cutout requires valid center and dia > 0",
                )),
            },
            CutoutKind::Slot => match (c.origin, c.width, c.height) {
                (Some(origin), Some(width), Some(height))
                    if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 =>
                {
                    cutouts.push(ThermalCutout::Slot {
                        origin,
                        width,
                        height,
                    });
                }
                _ => issues.push(DfError::invalid(
                    format!("board.cutouts[{i}]"),
                    "slot cutout requires valid origin, width > 0, and height > 0",
                )),
            },
            CutoutKind::Polygon => {
                if c.poly.len() >= 3 {
                    cutouts.push(ThermalCutout::Poly(c.poly.clone()));
                } else {
                    issues.push(DfError::invalid(
                        format!("board.cutouts[{i}].poly"),
                        "polygon cutout requires at least 3 vertices",
                    ));
                }
            }
        }
    }

    let stackup = &doc.board.stackup;
    let stackup_cfg = stackup.to_stackup_config(None);
    let all_spans = stackup_layer_spans(&stackup_cfg);
    let cu_spans = copper_layer_spans(&stackup_cfg);
    let layer_names = stackup.copper_layer_names();
    let n_layers = layer_names.len();
    if n_layers == 0 {
        return Err(vec![DfError::invalid(
            "board.stackup",
            "stackup must contain at least one copper layer",
        )]);
    }
    let has_solder_mask = all_spans.iter().any(|s| s.kind == LayerKind::SolderMask);

    // Assign dielectric thickness between and around copper layers
    let mut gap_diel = vec![0.0; n_layers.saturating_sub(1)];
    let mut diel_owned = vec![0.0; n_layers];
    let mut total_diel_mm = 0.0;
    for s in &all_spans {
        if s.kind != LayerKind::Dielectric {
            continue;
        }
        if !s.thickness_mm.is_finite() || s.thickness_mm <= 0.0 {
            issues.push(DfError::invalid(
                format!("board.stackup.{}", s.name),
                format!(
                    "dielectric thickness must be > 0 mm (got {})",
                    s.thickness_mm
                ),
            ));
            continue;
        }
        total_diel_mm += s.thickness_mm;
        if s.stack_index < cu_spans[0].stack_index {
            diel_owned[0] += s.thickness_mm;
        } else if s.stack_index > cu_spans[n_layers - 1].stack_index {
            diel_owned[n_layers - 1] += s.thickness_mm;
        } else {
            for l in 0..n_layers - 1 {
                if s.stack_index > cu_spans[l].stack_index
                    && s.stack_index < cu_spans[l + 1].stack_index
                {
                    gap_diel[l] += s.thickness_mm;
                    diel_owned[l] += 0.5 * s.thickness_mm;
                    diel_owned[l + 1] += 0.5 * s.thickness_mm;
                    break;
                }
            }
        }
    }
    for (l, span) in cu_spans.iter().enumerate() {
        if !span.thickness_mm.is_finite() || span.thickness_mm <= 0.0 {
            issues.push(DfError::invalid(
                format!("board.stackup.{}", layer_names[l]),
                format!(
                    "copper thickness must be > 0 mm (got {})",
                    span.thickness_mm
                ),
            ));
        }
    }
    for (l, &d) in gap_diel.iter().enumerate() {
        if d <= 0.0 {
            issues.push(DfError::invalid(
                "board.stackup",
                format!(
                    "missing dielectric thickness between {} and {}",
                    layer_names[l],
                    layer_names[l + 1]
                ),
            ));
        }
    }

    // Collect copper geometry across all nets for local in-plane thermal conductivity
    let mut layer_shapes: Vec<Vec<CuShape>> = vec![Vec::new(); n_layers];
    for (i, t) in doc.tracks.iter().enumerate() {
        let Some(l) = stackup.copper_index(&t.layer) else {
            issues.push(DfError::invalid(
                format!("tracks[{i}].layer"),
                format!("layer '{}' not found in stackup", t.layer),
            ));
            continue;
        };
        if !(t.width.is_finite() && t.width > 0.0) {
            issues.push(DfError::invalid(
                format!("tracks[{i}].width"),
                format!("must be finite and > 0 mm (got {})", t.width),
            ));
            continue;
        }
        let pts = match t.arc_mid {
            Some(mid) => match sample_arc_points(t.a, mid, t.b, ARC_STEPS) {
                Ok(pts) => pts,
                Err(e) => {
                    issues.push(DfError::invalid(format!("tracks[{i}].arc_mid"), e));
                    continue;
                }
            },
            None => vec![t.a, t.b],
        };
        layer_shapes[l].extend(pts.windows(2).map(|w| CuShape::Capsule {
            a: w[0],
            b: w[1],
            r: 0.5 * t.width,
        }));
    }
    for (i, z) in doc.zones.iter().enumerate() {
        let Some(l) = stackup.copper_index(&z.layer) else {
            issues.push(DfError::invalid(
                format!("zones[{i}].layer"),
                format!("layer '{}' not found in stackup", z.layer),
            ));
            continue;
        };
        if let Some(fill) = &z.fill {
            layer_shapes[l].extend(
                fill.iter()
                    .filter(|p| p.len() >= 3)
                    .map(|p| CuShape::Poly(p.clone())),
            );
        }
    }

    let pads = extract_world_pads(doc, &layer_names)?;
    let mid_z = |l: usize| 0.5 * (cu_spans[l].z_bottom_mm + cu_spans[l].z_top_mm);
    let mut vias = Vec::new();
    for p in &pads {
        if p.kind == PadKind::NpThruHole {
            continue;
        }
        let mut p_layers: Vec<usize> = p
            .layers
            .iter()
            .filter_map(|l| stackup.copper_index(l))
            .collect();
        p_layers.sort_unstable();
        p_layers.dedup();
        let shape = CuShape::Pad(Box::new(p.clone()));
        for &l in &p_layers {
            layer_shapes[l].push(shape.clone());
        }
        if p.kind == PadKind::ThruHole && p_layers.len() > 1 {
            if let Some(drill) = p.drill {
                if drill.is_finite() && drill > 0.0 {
                    let lo = p_layers[0];
                    let hi = p_layers[p_layers.len() - 1];
                    let span_layers: Vec<usize> = (lo..=hi).collect();
                    let lengths_mm = span_layers
                        .windows(2)
                        .map(|w| (mid_z(w[0]) - mid_z(w[1])).abs())
                        .collect();
                    vias.push(ThermalVia {
                        center: [p.x, p.y],
                        drill_mm: drill,
                        layers: span_layers,
                        lengths_mm,
                    });
                }
            }
        }
    }
    for (i, v) in doc.vias.iter().enumerate() {
        let (Some(a), Some(b)) = (stackup.copper_index(&v.from), stackup.copper_index(&v.to))
        else {
            issues.push(DfError::invalid(
                format!("vias[{i}]"),
                "via layers not found in stackup",
            ));
            continue;
        };
        if !(v.drill.is_finite() && v.drill > 0.0) || !(v.dia.is_finite() && v.dia > 0.0) {
            issues.push(DfError::invalid(
                format!("vias[{i}]"),
                "via drill and dia must be finite and > 0 mm",
            ));
            continue;
        }
        let span_layers: Vec<usize> = (a.min(b)..=a.max(b)).collect();
        for &l in &span_layers {
            layer_shapes[l].push(CuShape::Disc {
                c: [v.x, v.y],
                r: 0.5 * v.dia,
            });
        }
        if span_layers.len() > 1 {
            let lengths_mm = span_layers
                .windows(2)
                .map(|w| (mid_z(w[0]) - mid_z(w[1])).abs())
                .collect();
            vias.push(ThermalVia {
                center: [v.x, v.y],
                drill_mm: v.drill,
                layers: span_layers,
                lengths_mm,
            });
        }
    }

    // Validate powered parts & build geometry for every placed part on the board
    if cfg.parts.len() > MAX_PARTS_INPUT {
        issues.push(DfError::invalid(
            "config.parts",
            format!("at most {MAX_PARTS_INPUT} powered parts"),
        ));
    }
    let mut seen_parts: BTreeSet<String> = BTreeSet::new();
    let mut cfg_part_map: BTreeMap<String, ([f64; 2], Option<[f64; 2]>)> = BTreeMap::new();
    for (i, p) in cfg.parts.iter().enumerate() {
        let key = p.refdes.trim().to_string();
        if key.is_empty() {
            issues.push(missing(format!("config.parts[{i}].refdes")));
            continue;
        }
        if !seen_parts.insert(key.clone()) {
            issues.push(DfError::invalid(
                format!("config.parts[{i}].refdes"),
                format!("part '{key}' is listed twice"),
            ));
            continue;
        }
        if !doc.parts.iter().any(|dp| dp.refdes.trim() == key) {
            let known: Vec<&str> = doc.parts.iter().map(|dp| dp.refdes.as_str()).collect();
            issues.push(DfError::invalid(
                format!("config.parts[{i}].refdes"),
                format!("part '{key}' not found; parts: {}", known.join(", ")),
            ));
            continue;
        }
        let pw = check_range(
            &format!("config.parts[{i}].power_w"),
            p.power_w,
            0.0,
            1e4,
            &mut issues,
        );
        let theta = p.theta_jb_k_w.map(|r| {
            check_range(
                &format!("config.parts[{i}].theta_jb_k_w"),
                Some(r),
                0.0,
                1e4,
                &mut issues,
            )
        });
        cfg_part_map.insert(key, (pw, theta));
    }

    let mut parts = Vec::with_capacity(doc.parts.len());
    let mut min_part_dim_mm = f64::INFINITY;
    for dp in &doc.parts {
        let Some(fp) = doc.footprints.get(&dp.footprint_ref) else {
            issues.push(DfError::invalid(
                format!("parts.{}.footprint_ref", dp.refdes),
                format!("missing footprint '{}'", dp.footprint_ref),
            ));
            continue;
        };
        let local_box = if let Some(c) = &fp.courtyard {
            [c.min_x, c.min_y, c.max_x, c.max_y]
        } else if !fp.pads.is_empty() {
            let mut b = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for pad in &fp.pads {
                b[0] = b[0].min(pad.x - 0.5 * pad.w);
                b[1] = b[1].min(pad.y - 0.5 * pad.h);
                b[2] = b[2].max(pad.x + 0.5 * pad.w);
                b[3] = b[3].max(pad.y + 0.5 * pad.h);
            }
            b
        } else {
            // No geometry to take a package area from: only allowed for unpowered parts
            [0.0; 4]
        };
        let w = (local_box[2] - local_box[0]).max(0.0);
        let h = (local_box[3] - local_box[1]).max(0.0);
        if w > 0.0 && h > 0.0 {
            min_part_dim_mm = min_part_dim_mm.min(w.min(h));
        }
        let layer = match dp.side {
            BoardSide::Top => 0,
            BoardSide::Bottom => n_layers - 1,
        };
        let (power_bounds, theta_jb_bounds, explicitly_powered) =
            match cfg_part_map.get(dp.refdes.trim()) {
                Some(&(pw, th)) => (pw, th, true),
                None => ([0.0, 0.0], None, false),
            };
        if power_bounds[1] > 0.0 && !(w > 0.0 && h > 0.0) {
            issues.push(missing(format!(
                "footprints.{}.courtyard",
                dp.footprint_ref
            )));
        }
        parts.push(PartGeom {
            refdes: dp.refdes.clone(),
            side: dp.side,
            layer,
            center: [dp.x, dp.y],
            rot_deg: dp.rot,
            local_box,
            package_area_mm2: w * h,
            power_bounds,
            theta_jb_bounds,
            explicitly_powered,
        });
    }

    // Extra heat sources
    let mut sources = Vec::with_capacity(cfg.heat_sources.len());
    for (i, s) in cfg.heat_sources.iter().enumerate() {
        let shape = validate_region(
            &format!("config.heat_sources[{i}].region"),
            &s.region,
            false,
            &mut issues,
        );
        let s_layers = resolve_layers(
            &format!("config.heat_sources[{i}].layer"),
            s.layer.as_deref(),
            doc,
            n_layers,
            &mut issues,
        );
        let pw = check_range(
            &format!("config.heat_sources[{i}].power_w"),
            s.power_w,
            0.0,
            1e4,
            &mut issues,
        );
        if let Some(shape) = shape {
            sources.push(SourceGeom {
                layers: s_layers,
                shape,
                power_bounds: pw,
            });
        }
    }

    // Fixed-temperature boundaries
    let mut fixed = Vec::with_capacity(cfg.fixed_temperatures.len());
    for (i, f) in cfg.fixed_temperatures.iter().enumerate() {
        let shape = validate_region(
            &format!("config.fixed_temperatures[{i}].region"),
            &f.region,
            true,
            &mut issues,
        );
        let f_layers = resolve_layers(
            &format!("config.fixed_temperatures[{i}].layer"),
            f.layer.as_deref(),
            doc,
            n_layers,
            &mut issues,
        );
        let temp_c = match f.temperature_c {
            None => {
                issues.push(missing(format!(
                    "config.fixed_temperatures[{i}].temperature_c"
                )));
                f64::NAN
            }
            Some(t) if !t.is_finite() || !(-200.0..=300.0).contains(&t) => {
                issues.push(DfError::invalid(
                    format!("config.fixed_temperatures[{i}].temperature_c"),
                    format!("must be in [-200, 300] degC (got {t})"),
                ));
                f64::NAN
            }
            Some(t) => t,
        };
        if let Some(shape) = shape {
            fixed.push(FixedSpec {
                shape,
                layers: f_layers,
                temp_c,
            });
        }
    }

    // Probe pads
    let mut probes = Vec::with_capacity(cfg.probe_pads.len());
    for (i, raw_pad) in cfg.probe_pads.iter().enumerate() {
        let label = raw_pad.trim();
        let Some(wp) = pads.iter().find(|p| p.label == label) else {
            issues.push(DfError::invalid(
                format!("config.probe_pads[{i}]"),
                format!("pad '{label}' not found on board"),
            ));
            continue;
        };
        let layer_idx = wp
            .layers
            .iter()
            .filter_map(|l| stackup.copper_index(l))
            .min()
            .unwrap_or(0);
        probes.push(ProbeGeom {
            pad: label.to_string(),
            layer_idx,
            layer_name: layer_names[layer_idx].clone(),
            pos: [wp.x, wp.y],
        });
    }

    // Coupled DC nets
    let mut dc_nets = Vec::with_capacity(cfg.dc_nets.len());
    let mut dc_load_bounds = Vec::with_capacity(cfg.dc_nets.len());
    let mut seen_nets: Vec<String> = Vec::new();
    for (i, dn) in cfg.dc_nets.iter().enumerate() {
        if dn.net.trim().is_empty() {
            issues.push(missing(format!("config.dc_nets[{i}].net")));
            continue;
        }
        if seen_nets.iter().any(|prev| same_net(prev, &dn.net)) {
            issues.push(DfError::invalid(
                format!("config.dc_nets[{i}].net"),
                format!("net '{}' is listed twice in dc_nets", dn.net),
            ));
            continue;
        }
        seen_nets.push(dn.net.trim().to_string());
        if dn.sources.len() + dn.loads.len() > MAX_TERMINALS {
            issues.push(DfError::invalid(
                format!("config.dc_nets[{i}].loads"),
                format!("at most {MAX_TERMINALS} source and load pads"),
            ));
        }
        if dn.sources.is_empty() {
            issues.push(missing(format!("config.dc_nets[{i}].sources")));
        }
        if dn.loads.is_empty() {
            issues.push(missing(format!("config.dc_nets[{i}].loads")));
        }
        for (j, s) in dn.sources.iter().enumerate() {
            let path = format!("config.dc_nets[{i}].sources[{j}].voltage_v");
            match s.voltage_v {
                None => issues.push(missing(path)),
                Some(v) if !v.is_finite() || v.abs() > 1e5 => issues.push(DfError::invalid(
                    path,
                    format!("must be within +-100000 V (got {v})"),
                )),
                Some(_) => {}
            }
        }
        let mut lb = Vec::with_capacity(dn.loads.len());
        for (j, l) in dn.loads.iter().enumerate() {
            let path = format!("config.dc_nets[{i}].loads[{j}].current_a");
            lb.push(check_range(
                &path,
                l.current_a,
                -1000.0,
                1000.0,
                &mut issues,
            ));
        }
        if let Some(p) = dn.grid_pitch_mm {
            if !p.is_finite() || !(0.001..=5.0).contains(&p) {
                issues.push(DfError::invalid(
                    format!("config.dc_nets[{i}].grid_pitch_mm"),
                    format!("must be in [0.001, 5] mm (got {p})"),
                ));
            }
        }
        dc_load_bounds.push(lb);
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    for (i, dn) in cfg.dc_nets.iter().enumerate() {
        let dc_cfg = DcConfig {
            net: dn.net.clone(),
            sources: dn.sources.clone(),
            loads: dn.loads.clone(),
            temperature_c: None,
            via_plating_mm: cfg.via_plating_mm,
            grid_pitch_mm: dn.grid_pitch_mm,
            map_cells: None,
        };
        let prep = PreparedDcNet::prepare(doc, &dc_cfg).map_err(|e| prefix_dc_issues(i, e))?;
        dc_nets.push(prep);
    }

    let layers: Vec<LayerSpec> = (0..n_layers)
        .map(|l| LayerSpec {
            cu_thickness_mm: cu_spans[l].thickness_mm,
            diel_owned_mm: diel_owned[l],
            gap_below_diel_mm: gap_diel.get(l).copied(),
            shapes: std::mem::take(&mut layer_shapes[l]),
        })
        .collect();

    Ok(ThermalModel {
        outline,
        cutouts,
        layer_names,
        layers,
        vias,
        parts,
        sources,
        fixed,
        probes,
        dc_nets,
        dc_load_bounds,
        min_part_dim_mm,
        total_diel_mm,
        has_solder_mask,
    })
}

/// Picks the minimum-heat or maximum-heat current inside `[lo, hi]` (`P_cu ~ I^2`).
fn extreme_current([lo, hi]: [f64; 2], max_heat: bool) -> f64 {
    if max_heat {
        if hi.abs() >= lo.abs() {
            hi
        } else {
            lo
        }
    } else if lo <= 0.0 && hi >= 0.0 {
        0.0
    } else if lo.abs() <= hi.abs() {
        lo
    } else {
        hi
    }
}

fn build_corners(cfg_bounds: &ConfigBounds, model: &ThermalModel) -> Vec<ThermalCorner> {
    let mut corners: Vec<ThermalCorner> = Vec::new();
    let k_varies = cfg_bounds.cu_k[0] < cfg_bounds.cu_k[1]
        || cfg_bounds.diel_k_xy[0] < cfg_bounds.diel_k_xy[1]
        || cfg_bounds.diel_k_z[0] < cfg_bounds.diel_k_z[1];
    // With a clamp colder or hotter than ambient, more surface cooling may warm the board, so both
    // ends of the surface coefficients are solved at each heat level.
    let surface_flips: &[bool] = if model.fixed.is_empty() {
        &[false]
    } else {
        &[true, false]
    };
    let k_ends: &[usize] = if k_varies { &[1, 0] } else { &[0] };
    for &hot in &[false, true] {
        for (&flip, &ki) in surface_flips
            .iter()
            .flat_map(|f| k_ends.iter().map(move |k| (f, k)))
        {
            let surface = usize::from(hot == flip);
            let c = ThermalCorner {
                ambient_c: cfg_bounds.ambient[usize::from(hot)],
                h_top: cfg_bounds.h_top[surface],
                h_bot: cfg_bounds.h_bot[surface],
                eps_top: cfg_bounds.eps_top[surface],
                eps_bot: cfg_bounds.eps_bot[surface],
                copper_k: cfg_bounds.cu_k[ki],
                diel_k_xy: cfg_bounds.diel_k_xy[ki],
                diel_k_z: cfg_bounds.diel_k_z[ki],
                via_plating_mm: cfg_bounds.plating.map(|p| p[usize::from(!hot)]),
                part_power_w: model
                    .parts
                    .iter()
                    .map(|p| p.power_bounds[usize::from(hot)])
                    .collect(),
                part_theta_jb: model
                    .parts
                    .iter()
                    .map(|p| p.theta_jb_bounds.map(|b| b[usize::from(hot)]))
                    .collect(),
                source_power_w: model
                    .sources
                    .iter()
                    .map(|s| s.power_bounds[usize::from(hot)])
                    .collect(),
                dc_loads_a: model
                    .dc_load_bounds
                    .iter()
                    .map(|net| net.iter().map(|&b| extreme_current(b, hot)).collect())
                    .collect(),
            };
            let seen = corners.iter().any(|o| {
                o.ambient_c == c.ambient_c
                    && o.h_top == c.h_top
                    && o.h_bot == c.h_bot
                    && o.eps_top == c.eps_top
                    && o.eps_bot == c.eps_bot
                    && o.copper_k == c.copper_k
                    && o.diel_k_xy == c.diel_k_xy
                    && o.diel_k_z == c.diel_k_z
                    && o.via_plating_mm == c.via_plating_mm
                    && o.part_power_w == c.part_power_w
                    && o.part_theta_jb == c.part_theta_jb
                    && o.source_power_w == c.source_power_w
                    && o.dc_loads_a == c.dc_loads_a
            });
            if !seen {
                corners.push(c);
            }
        }
    }
    corners
}

struct ConfigBounds {
    ambient: [f64; 2],
    h_top: [f64; 2],
    h_bot: [f64; 2],
    eps_top: [f64; 2],
    eps_bot: [f64; 2],
    cu_k: [f64; 2],
    diel_k_xy: [f64; 2],
    diel_k_z: [f64; 2],
    plating: Option<[f64; 2]>,
}

struct GridProjections {
    part_weights: Vec<Option<Vec<(usize, f64)>>>,
    source_weights: Vec<Vec<(usize, f64)>>,
}

fn build_projections(
    grid: &ThermalGrid,
    model: &ThermalModel,
) -> Result<GridProjections, Vec<DfError>> {
    let mut issues = Vec::new();
    let mut part_weights = Vec::with_capacity(model.parts.len());
    for p in &model.parts {
        let proj = grid.project_part_weights(
            p.layer,
            p.center,
            p.rot_deg,
            p.side == BoardSide::Bottom,
            p.local_box,
        );
        match proj {
            Some((w, _)) => part_weights.push(Some(w)),
            None => {
                if p.explicitly_powered {
                    issues.push(DfError::invalid(
                        format!("parts.{}", p.refdes),
                        format!(
                            "powered part '{}' lies outside the active board area",
                            p.refdes
                        ),
                    ));
                }
                part_weights.push(None);
            }
        }
    }
    let mut source_weights = Vec::with_capacity(model.sources.len());
    for (i, s) in model.sources.iter().enumerate() {
        match grid.project_region_weights(&s.layers, &s.shape) {
            Some(w) => source_weights.push(w),
            None => {
                issues.push(DfError::invalid(
                    format!("config.heat_sources[{i}].region"),
                    "heat source covers no active board cells at this grid pitch",
                ));
                source_weights.push(Vec::new());
            }
        }
    }
    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(GridProjections {
        part_weights,
        source_weights,
    })
}

fn solve_corner(
    model: &ThermalModel,
    grid: &ThermalGrid,
    proj: &GridProjections,
    corner: &ThermalCorner,
    map_cells: Option<usize>,
) -> Result<SolvedCaseData, Vec<DfError>> {
    let mat = ThermalMaterials {
        copper_k_w_mk: corner.copper_k,
        diel_k_xy_w_mk: corner.diel_k_xy,
        diel_k_z_w_mk: corner.diel_k_z,
        via_plating_mm: corner.via_plating_mm,
    };
    let cond: ThermalConductances = grid
        .build_conductances(&mat, &model.fixed)
        .map_err(|m| vec![DfError::invalid("config.fixed_temperatures", m)])?;
    let bc = ThermalSurfaceBc {
        ambient_c: corner.ambient_c,
        h_top_w_m2k: corner.h_top,
        h_bottom_w_m2k: corner.h_bot,
        eps_top: corner.eps_top,
        eps_bottom: corner.eps_bot,
    };

    let total = grid.total_nodes();
    let mut q_fixed = vec![0.0; total];
    let mut part_heat_w = 0.0;
    for (w_opt, &pw) in proj.part_weights.iter().zip(&corner.part_power_w) {
        part_heat_w += pw;
        if pw > 0.0 {
            if let Some(weights) = w_opt {
                for &(u, w) in weights {
                    q_fixed[u] += pw * w;
                }
            }
        }
    }
    let mut source_heat_w = 0.0;
    for (weights, &pw) in proj.source_weights.iter().zip(&corner.source_power_w) {
        source_heat_w += pw;
        if pw > 0.0 {
            for &(u, w) in weights {
                q_fixed[u] += pw * w;
            }
        }
    }

    let (sol, final_heat, dc_case_nets, coupling_iterations, coupling_delta_t_c) = if model
        .dc_nets
        .is_empty()
    {
        let sol = grid
            .solve_steady(&cond, &bc, &q_fixed, None)
            .map_err(|m| vec![DfError::new(ErrorKind::Engine, m)])?;
        (sol, q_fixed, Vec::new(), 0usize, 0.0f64)
    } else {
        let mut prev_temp = vec![corner.ambient_c; total];
        let mut prev_cu_w = f64::NAN;
        let mut total_newton = 0usize;
        let mut total_linear = 0usize;
        let mut last_delta_t = f64::INFINITY;
        let mut converged_out = None;

        for iter in 1..=FP_MAX_ITER {
            let mut heat = q_fixed.clone();
            let mut dc_results = Vec::with_capacity(model.dc_nets.len());
            let mut cu_w = 0.0;
            for (net_idx, prep) in model.dc_nets.iter().enumerate() {
                let temp_fn = |cu_layer: usize, xy: [f64; 2]| -> f64 {
                    grid.sample_temp(&prev_temp, cu_layer, xy)
                };
                let mut deposit = |cu_layer: usize, xy: [f64; 2], w: f64| {
                    grid.deposit_point(cu_layer, xy, w, &mut heat);
                };
                let dc_sol = prep
                    .solve_coupled(
                        &corner.dc_loads_a[net_idx],
                        corner.via_plating_mm,
                        &temp_fn,
                        &mut deposit,
                    )
                    .map_err(|e| prefix_dc_issues(net_idx, e))?;
                cu_w += dc_sol.copper_power_w;
                dc_results.push(ThermalCaseDcNet {
                    net: dc_sol.net,
                    copper_power_w: dc_sol.copper_power_w,
                    load_voltage_v: dc_sol.load_voltage_v,
                    load_drop_mv: dc_sol.load_drop_mv,
                    source_current_a: dc_sol.source_current_a,
                    current_balance_rel: dc_sol.current_balance_rel,
                    power_balance_rel: dc_sol.power_balance_rel,
                    solver_iterations: dc_sol.solver_iterations,
                });
            }

            let init = if iter == 1 {
                None
            } else {
                Some(prev_temp.as_slice())
            };
            let mut sol = grid
                .solve_steady(&cond, &bc, &heat, init)
                .map_err(|m| vec![DfError::new(ErrorKind::Engine, m)])?;
            total_newton += sol.newton_iterations;
            total_linear += sol.linear_iterations;

            let mut min_t = f64::INFINITY;
            let mut max_t = f64::NEG_INFINITY;
            let mut delta_t = 0.0f64;
            let n2d = grid.n2d();
            for l in 0..grid.n_layers {
                let base = l * n2d;
                for ij in 0..n2d {
                    if !grid.is_active_2d(ij) {
                        continue;
                    }
                    let u = base + ij;
                    let t = sol.temp_c[u];
                    if !t.is_finite() {
                        return Err(vec![DfError::new(
                            ErrorKind::Engine,
                            "DC-thermal fixed point produced non-finite temperature",
                        )]);
                    }
                    min_t = min_t.min(t);
                    max_t = max_t.max(t);
                    delta_t = delta_t.max((t - prev_temp[u]).abs());
                }
            }
            if max_t > MAX_PHYSICAL_TEMP_C || min_t < MIN_PHYSICAL_TEMP_C {
                return Err(vec![DfError::new(
                        ErrorKind::Engine,
                        format!(
                            "DC-thermal fixed point diverged (thermal runaway: temperature [{min_t:.1}, {max_t:.1}] degC at iteration {iter})"
                        ),
                    )]);
            }
            let power_rel = if prev_cu_w.is_finite() {
                (cu_w - prev_cu_w).abs() / cu_w.max(1.0e-12)
            } else {
                f64::INFINITY
            };
            last_delta_t = delta_t;
            prev_temp.clone_from(&sol.temp_c);
            prev_cu_w = cu_w;

            if iter >= 2 && delta_t <= FP_TEMP_TOL_C && power_rel <= FP_POWER_REL_TOL {
                sol.newton_iterations = total_newton;
                sol.linear_iterations = total_linear;
                converged_out = Some((sol, heat, dc_results, iter, delta_t));
                break;
            }
        }
        converged_out.ok_or_else(|| {
                vec![DfError::new(
                    ErrorKind::Engine,
                    format!(
                        "DC-thermal fixed point did not converge within {FP_MAX_ITER} iterations (last delta_T = {last_delta_t:.3e} K)"
                    ),
                )]
            })?
    };

    // Per-layer and board-wide statistics
    let n2d = grid.n2d();
    let mut layers = Vec::with_capacity(grid.n_layers);
    let mut board_min = f64::INFINITY;
    let mut board_max = f64::NEG_INFINITY;
    let mut board_sum = 0.0;
    let mut board_weight = 0.0;
    for l in 0..grid.n_layers {
        let base = l * n2d;
        let mut lmin = f64::INFINITY;
        let mut lmax = f64::NEG_INFINITY;
        let mut lsum = 0.0;
        let mut lweight = 0.0;
        let mut lheat = 0.0;
        for ij in 0..n2d {
            if !grid.is_active_2d(ij) {
                continue;
            }
            let u = base + ij;
            let t = sol.temp_c[u];
            let w = f64::from(grid.area_frac[ij]);
            lmin = lmin.min(t);
            lmax = lmax.max(t);
            lsum += w * t;
            lweight += w;
            lheat += final_heat[u];
        }
        board_min = board_min.min(lmin);
        board_max = board_max.max(lmax);
        board_sum += lsum;
        board_weight += lweight;
        layers.push(ThermalLayerResult {
            layer: model.layer_names[l].clone(),
            copper_thickness_mm: grid.cu_thickness_mm[l],
            copper_coverage_frac: grid.layer_cu_coverage[l],
            min_temp_c: lmin,
            mean_temp_c: if lweight > 0.0 {
                lsum / lweight
            } else {
                f64::NAN
            },
            max_temp_c: lmax,
            heat_w: lheat,
        });
    }

    let mut part_board_t = Vec::with_capacity(model.parts.len());
    let mut part_max_t = Vec::with_capacity(model.parts.len());
    let mut part_junction_t = Vec::with_capacity(model.parts.len());
    for (idx, p) in model.parts.iter().enumerate() {
        let (mean_t, max_t) = match &proj.part_weights[idx] {
            Some(weights) if !weights.is_empty() => {
                let mut m = 0.0;
                let mut mx = f64::NEG_INFINITY;
                for &(u, w) in weights {
                    let t = sol.temp_c[u];
                    m += w * t;
                    mx = mx.max(t);
                }
                (m, mx)
            }
            _ => {
                let t = grid.sample_temp(&sol.temp_c, p.layer, p.center);
                (t, t)
            }
        };
        part_board_t.push(mean_t);
        part_max_t.push(max_t);
        part_junction_t
            .push(corner.part_theta_jb[idx].map(|th| mean_t + corner.part_power_w[idx] * th));
    }
    let probe_t: Vec<f64> = model
        .probes
        .iter()
        .map(|pr| grid.sample_temp(&sol.temp_c, pr.layer_idx, pr.pos))
        .collect();

    let copper_heat_w: f64 = dc_case_nets.iter().map(|n| n.copper_power_w).sum();
    // Report the worse of the grid balance and the balance against the requested power, so that
    // heat lost while projecting parts, sources, or copper loss onto cells also shows up.
    let total_gen_w = part_heat_w + source_heat_w + copper_heat_w;
    let flows = [
        sol.energy.conv_top_w,
        sol.energy.conv_bottom_w,
        sol.energy.rad_top_w,
        sol.energy.rad_bottom_w,
        sol.energy.boundary_out_w,
    ];
    let imbalance_w = (total_gen_w - flows.iter().sum::<f64>()).abs();
    let flow_scale = total_gen_w.max(flows.iter().map(|q| q.abs()).sum());
    let energy = ThermalEnergyBalance {
        part_heat_w,
        source_heat_w,
        copper_heat_w,
        total_gen_w,
        conv_top_w: sol.energy.conv_top_w,
        conv_bottom_w: sol.energy.conv_bottom_w,
        rad_top_w: sol.energy.rad_top_w,
        rad_bottom_w: sol.energy.rad_bottom_w,
        boundary_out_w: sol.energy.boundary_out_w,
        balance_rel: sol.energy.balance_rel.max(if flow_scale > 0.0 {
            imbalance_w / flow_scale
        } else {
            imbalance_w
        }),
    };

    let maps = map_cells.map_or_else(Vec::new, |cells| {
        (0..grid.n_layers)
            .map(|l| {
                let m = grid.block_map(l, &sol.temp_c, &final_heat, cells);
                ThermalMap {
                    layer: model.layer_names[l].clone(),
                    x0_mm: m.x0_mm,
                    y0_mm: m.y0_mm,
                    cell_x_mm: m.cell_x_mm,
                    cell_y_mm: m.cell_y_mm,
                    nx: m.nx,
                    ny: m.ny,
                    temp_c: m.temp_c,
                    heat_w: m.heat_w,
                    copper_frac: m.copper_frac,
                }
            })
            .collect()
    });

    let case = ThermalCase {
        ambient_c: corner.ambient_c,
        convection_top_w_m2k: corner.h_top,
        convection_bottom_w_m2k: corner.h_bot,
        emissivity_top: corner.eps_top,
        emissivity_bottom: corner.eps_bot,
        copper_k_w_mk: corner.copper_k,
        dielectric_k_in_plane_w_mk: corner.diel_k_xy,
        dielectric_k_through_w_mk: corner.diel_k_z,
        via_plating_mm: corner.via_plating_mm,
        min_temp_c: board_min,
        mean_temp_c: if board_weight > 0.0 {
            board_sum / board_weight
        } else {
            f64::NAN
        },
        max_temp_c: board_max,
        layers,
        energy,
        dc_nets: dc_case_nets,
        newton_iterations: sol.newton_iterations,
        linear_iterations: sol.linear_iterations,
        coupling_iterations,
        coupling_delta_t_c,
    };

    Ok(SolvedCaseData {
        case,
        part_board_t,
        part_max_t,
        part_junction_t,
        probe_t,
        maps,
    })
}

fn build_assumptions(
    model: &ThermalModel,
    cfg: &ThermalConfig,
    filled_here: bool,
) -> Vec<ThermalAssumption> {
    let item = |key: &str, value: Option<Range>, unit, note| ThermalAssumption {
        key: key.to_string(),
        value,
        unit,
        note,
    };
    let mut out = vec![
        item(
            "ambient_c",
            cfg.ambient_c,
            "degC",
            text(
                "Kullanıcı girdisi; hava ve ışınım çevresi aynı sıcaklıkta",
                "User input; ambient air and radiation enclosure share this temperature",
            ),
        ),
        item(
            "convection_top_w_m2k",
            cfg.convection_top_w_m2k,
            "W/(m^2 K)",
            text(
                "Kullanıcı girdisi; üst yüzeyde düzgün taşınım katsayısı (kaynaklı aralık önerilir)",
                "User input; uniform convection coefficient on top face (sourced interval recommended)",
            ),
        ),
        item(
            "convection_bottom_w_m2k",
            cfg.convection_bottom_w_m2k,
            "W/(m^2 K)",
            text(
                "Kullanıcı girdisi; alt yüzeyde düzgün taşınım katsayısı (kaynaklı aralık önerilir)",
                "User input; uniform convection coefficient on bottom face (sourced interval recommended)",
            ),
        ),
        item(
            "emissivity_top",
            cfg.emissivity_top,
            "",
            text(
                "Kullanıcı girdisi; üst yüzey ışınım yayıcılığı (Stefan-Boltzmann T^4)",
                "User input; top surface radiative emissivity (Stefan-Boltzmann T^4)",
            ),
        ),
        item(
            "emissivity_bottom",
            cfg.emissivity_bottom,
            "",
            text(
                "Kullanıcı girdisi; alt yüzey ışınım yayıcılığı (Stefan-Boltzmann T^4)",
                "User input; bottom surface radiative emissivity (Stefan-Boltzmann T^4)",
            ),
        ),
        item(
            "copper_k_w_mk",
            cfg.copper_k_w_mk,
            "W/(m K)",
            text(
                "Kullanıcı girdisi; bakır düzlemsel ve via kovanı ısı iletkenliği",
                "User input; thermal conductivity of copper sheets and via barrels",
            ),
        ),
        item(
            "dielectric_k_in_plane_w_mk",
            cfg.dielectric_k_in_plane_w_mk,
            "W/(m K)",
            text(
                "Kullanıcı girdisi; FR-4 / yalıtkan düzlemsel ısı iletkenliği",
                "User input; in-plane dielectric (FR-4) thermal conductivity",
            ),
        ),
        item(
            "dielectric_k_through_w_mk",
            cfg.dielectric_k_through_w_mk,
            "W/(m K)",
            text(
                "Kullanıcı girdisi; FR-4 / yalıtkan katmanlar arası (z) ısı iletkenliği",
                "User input; through-plane (z) dielectric thermal conductivity",
            ),
        ),
        item(
            "stefan_boltzmann",
            Some(Range::Value(STEFAN_BOLTZMANN_W_M2K4)),
            "W/(m^2 K^4)",
            text(
                "CODATA 2018 kesin SI Stefan-Boltzmann sabiti",
                "CODATA 2018 exact SI Stefan-Boltzmann constant",
            ),
        ),
        item(
            "dielectric_total_thickness_mm",
            Some(Range::Value(model.total_diel_mm)),
            "mm",
            text(
                "Belgedeki yalıtkan katmanların toplam kalınlığı",
                "Total dielectric thickness from the document stackup",
            ),
        ),
    ];
    for (name, spec) in model.layer_names.iter().zip(&model.layers) {
        out.push(item(
            &format!("copper_thickness_mm.{name}"),
            Some(Range::Value(spec.cu_thickness_mm)),
            "mm",
            text("Belgedeki katman dizilimi", "Stackup of the document"),
        ));
    }
    if !model.vias.is_empty() || model.dc_nets.iter().any(PreparedDcNet::needs_plating) {
        out.push(item(
            "via_plating_mm",
            cfg.via_plating_mm,
            "mm",
            text(
                "Kullanıcı girdisi; via ve kaplı delik kovanı kalınlığı (delik içi dolgu yok)",
                "User input; via and plated-hole barrel thickness (no hole fill)",
            ),
        ));
    }
    if !model.dc_nets.is_empty() {
        out.push(item(
            "dc_thermal_coupling",
            Some(Range::Value(COPPER_TEMP_COEFF_PER_K)),
            "1/K",
            text(
                format!(
                    "SM.1 DC bakır kaybı katmanlara aktarılır; yerel sıcaklık rho(T) = rho_20 \
                     [1 + alpha (T - {COPPER_REF_TEMP_C} °C)] ile sabit noktaya (<= {FP_TEMP_TOL_C} K) geri beslenir"
                ),
                format!(
                    "Copper loss from SM.1 feeds into layers; local temperature feeds back into \
                     rho(T) = rho_20 [1 + alpha (T - {COPPER_REF_TEMP_C} degC)] to fixed-point convergence (<= {FP_TEMP_TOL_C} K)"
                ),
            ),
        ));
    }
    out.push(item(
        "plate_model",
        None,
        "",
        text(
            "Katmanlı levha sonlu hacim modeli; bileşen gücü kılıf alanına (ayak izinin \
             avlusu, yoksa pedlerin sınır kutusu) düzgün dağıtılır; \
             kart kenarlarından (sabit sıcaklık atanmadıkça) ısı kaybı yoktur",
            "Layered-plate finite-volume model; component power is spread uniformly over its \
             package area (footprint courtyard, else the bounding box of its pads); board edges are adiabatic unless clamped",
        ),
    ));
    out.push(item(
        "interval_corners",
        None,
        "",
        text(
            "Sonuç aralıkları, girdi aralıklarının birlikte seçilen uçlarında çözülen durumların en \
             küçük ve en büyüğüdür; ısı iletkenliği ve kaplama uçları için kesin sınır değildir",
            "Result intervals are the extremes of the cases solved at jointly chosen input ends; \
             they are not strict bounds with respect to the conductivity and plating ends",
        ),
    ));
    if model.has_solder_mask {
        out.push(item(
            "solder_mask",
            None,
            "",
            text(
                "Dış lehim maskesinin ince ısıl direnci ihmal edildi",
                "Through-thickness thermal resistance of the thin outer solder mask is neglected",
            ),
        ));
    }
    if filled_here {
        out.push(item(
            "zone_fill",
            None,
            "",
            text(
                "Belgede dolgusu olmayan bakır alanlar varsayılan dolgu ayarıyla burada dolduruldu",
                "Copper zones without a stored fill were filled here with the default settings",
            ),
        ));
    }
    out
}

/// Solves steady-state PCB temperatures (optionally coupled bidirectionally to DC copper losses).
pub fn simulate_thermal(doc: &PcbDoc, cfg: &ThermalConfig) -> Result<ThermalResult, Vec<DfError>> {
    let mut issues = Vec::new();
    let ambient = check_range("config.ambient_c", cfg.ambient_c, -60.0, 200.0, &mut issues);
    let h_top = check_range(
        "config.convection_top_w_m2k",
        cfg.convection_top_w_m2k,
        0.0,
        1e4,
        &mut issues,
    );
    let h_bot = check_range(
        "config.convection_bottom_w_m2k",
        cfg.convection_bottom_w_m2k,
        0.0,
        1e4,
        &mut issues,
    );
    let eps_top = check_range(
        "config.emissivity_top",
        cfg.emissivity_top,
        0.0,
        1.0,
        &mut issues,
    );
    let eps_bot = check_range(
        "config.emissivity_bottom",
        cfg.emissivity_bottom,
        0.0,
        1.0,
        &mut issues,
    );
    let cu_k = check_range(
        "config.copper_k_w_mk",
        cfg.copper_k_w_mk,
        1.0,
        1000.0,
        &mut issues,
    );
    let diel_k_xy = check_range(
        "config.dielectric_k_in_plane_w_mk",
        cfg.dielectric_k_in_plane_w_mk,
        0.01,
        50.0,
        &mut issues,
    );
    let diel_k_z = check_range(
        "config.dielectric_k_through_w_mk",
        cfg.dielectric_k_through_w_mk,
        0.01,
        50.0,
        &mut issues,
    );
    if let Some(p) = cfg.grid_pitch_mm {
        if !p.is_finite() || !(0.05..=10.0).contains(&p) {
            issues.push(DfError::invalid(
                "config.grid_pitch_mm",
                format!("must be in [0.05, 10] mm (got {p})"),
            ));
        }
    }
    if let Some(n) = cfg.map_cells {
        if !(1..=MAX_MAP_CELLS).contains(&n) {
            issues.push(DfError::invalid(
                "config.map_cells",
                format!("must be in [1, {MAX_MAP_CELLS}] (got {n})"),
            ));
        }
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    if h_top[0] == 0.0
        && h_bot[0] == 0.0
        && eps_top[0] == 0.0
        && eps_bot[0] == 0.0
        && cfg.fixed_temperatures.is_empty()
    {
        return Err(vec![DfError::invalid(
            "config.convection_top_w_m2k",
            "at least one heat sink (convection > 0, emissivity > 0, or fixed_temperatures) is required",
        )]);
    }

    let unfilled = doc.zones.iter().any(|z| z.fill.is_none());
    let model = if unfilled {
        let mut filled = doc.clone();
        filled.fill_zones(&ZoneFillConfig::default())?;
        build_model(&filled, cfg)?
    } else {
        build_model(doc, cfg)?
    };

    let needs_plating =
        !model.vias.is_empty() || model.dc_nets.iter().any(PreparedDcNet::needs_plating);
    let plating = if needs_plating {
        let b = check_range(
            "config.via_plating_mm",
            cfg.via_plating_mm,
            0.001,
            0.5,
            &mut issues,
        );
        if !issues.is_empty() {
            return Err(issues);
        }
        Some(b)
    } else {
        None
    };

    let bbox = polygon_bbox(&model.outline)
        .ok_or_else(|| vec![DfError::invalid("board.outline", "board outline is empty")])?;
    let n_layers = model.layers.len();
    let pitch = cfg.grid_pitch_mm.unwrap_or_else(|| {
        let target = if model.min_part_dim_mm.is_finite() {
            (model.min_part_dim_mm / 4.0).max(AUTO_MIN_PITCH_MM)
        } else {
            let span = (bbox[2] - bbox[0]).max(bbox[3] - bbox[1]);
            (span / 80.0).max(AUTO_MIN_PITCH_MM)
        };
        let mut h = target;
        while node_count(bbox, n_layers, h) > AUTO_THERMAL_NODES {
            h *= 1.05;
        }
        h
    });

    let build_grid = |h: f64| {
        ThermalGrid::build(
            &model.outline,
            &model.cutouts,
            &model.layers,
            &model.vias,
            h,
        )
        .map_err(|m| vec![DfError::invalid("config.grid_pitch_mm", m)])
    };

    let grid = build_grid(pitch)?;
    let thermal_mb = (grid.total_nodes() * THERMAL_BYTES_PER_NODE) as f64 / 1e6;
    let dc_mb: f64 = model
        .dc_nets
        .iter()
        .map(PreparedDcNet::memory_estimate_mb)
        .sum();
    let memory_estimate_mb = thermal_mb + dc_mb;
    if memory_estimate_mb > MAX_MEMORY_MB {
        return Err(vec![DfError::invalid(
            "config.grid_pitch_mm",
            format!(
                "estimated peak memory {memory_estimate_mb:.1} MB exceeds the {MAX_MEMORY_MB:.0} MB limit"
            ),
        )]);
    }

    let proj = build_projections(&grid, &model)?;
    let cfg_bounds = ConfigBounds {
        ambient,
        h_top,
        h_bot,
        eps_top,
        eps_bot,
        cu_k,
        diel_k_xy,
        diel_k_z,
        plating,
    };
    let corners = build_corners(&cfg_bounds, &model);
    let mut solved = Vec::with_capacity(corners.len());
    for corner in &corners {
        solved.push(solve_corner(&model, &grid, &proj, corner, cfg.map_cells)?);
    }
    let peak = |k: usize| solved[k].case.max_temp_c;
    let hottest = (0..solved.len())
        .max_by(|&a, &b| {
            peak(a).total_cmp(&peak(b)).then_with(|| {
                solved[a]
                    .case
                    .mean_temp_c
                    .total_cmp(&solved[b].case.mean_temp_c)
            })
        })
        .unwrap_or(0);
    let coldest = (0..solved.len())
        .min_by(|&a, &b| {
            peak(a).total_cmp(&peak(b)).then_with(|| {
                solved[a]
                    .case
                    .mean_temp_c
                    .total_cmp(&solved[b].case.mean_temp_c)
            })
        })
        .unwrap_or(0);

    // Coarse-grid sensitivity check on the hottest corner
    let coarse_dt = build_grid(2.0 * pitch)
        .and_then(|cg| {
            let cproj = build_projections(&cg, &model)?;
            solve_corner(&model, &cg, &cproj, &corners[hottest], None)
        })
        .ok()
        .map(|s| s.case.max_temp_c - corners[hottest].ambient_c);

    let span_vals = |iter: &mut dyn Iterator<Item = f64>| {
        iter.fold([f64::INFINITY, f64::NEG_INFINITY], |m, v| {
            [m[0].min(v), m[1].max(v)]
        })
    };
    let fine_dt = solved[hottest].case.max_temp_c - corners[hottest].ambient_c;
    let coarse_grid_change_rel = coarse_dt.and_then(|cdt| {
        if fine_dt.abs() > 1.0e-6 {
            Some((cdt - fine_dt).abs() / fine_dt.abs())
        } else {
            None
        }
    });

    let mut warnings = Vec::new();
    let scalar_h =
        (h_top[0] > 0.0 && h_top[0] == h_top[1]) || (h_bot[0] > 0.0 && h_bot[0] == h_bot[1]);
    if scalar_h {
        warnings.push(text(
            "Taşınım katsayısı h tek sayı verildi; doğal (2-25 W/(m^2 K)) veya zorlanmış \
             (25-250 W/(m^2 K)) taşınım için kaynaklı aralık kullanılması önerilir \
             (Bergman/Incropera, 7. baskı, Tablo 1.1)",
            "Convection coefficient h was supplied as a single number; a sourced interval is \
             recommended (free convection 2-25 W/(m^2 K), forced 25-250 W/(m^2 K), \
             Bergman/Incropera 7th ed., Table 1.1)",
        ));
    }
    for dn in &cfg.dc_nets {
        let currents: Vec<[f64; 2]> = dn
            .loads
            .iter()
            .filter_map(|l| l.current_a.map(Range::bounds))
            .collect();
        if currents.iter().any(|b| b[0] < b[1])
            && currents.iter().any(|b| b[0] < 0.0)
            && currents.iter().any(|b| b[1] > 0.0)
        {
            warnings.push(text(
                format!(
                    "{} ağında yük akımları iki işaretli: en az ve en çok ısı uçları çözüldü, \
                     gerilim aralığı sınır olmayabilir",
                    dn.net
                ),
                format!(
                    "Net {} has load currents of both signs: the least- and most-heat ends were \
                     solved, so the voltage interval may not be a bound",
                    dn.net
                ),
            ));
        }
        if let Some(v0) = dn.sources.first().and_then(|s| s.voltage_v) {
            if dn
                .sources
                .iter()
                .filter_map(|s| s.voltage_v)
                .any(|v| v != v0)
            {
                let pad = dn.sources[0].pad.trim();
                warnings.push(text(
                    format!(
                        "{} ağında kaynaklar farklı gerilimde: drop_mv ilk kaynağa ({pad}, {v0} V) göredir",
                        dn.net
                    ),
                    format!(
                        "Net {} has sources at different voltages: drop_mv refers to the first source ({pad}, {v0} V)",
                        dn.net
                    ),
                ));
            }
        }
    }

    let parts: Vec<ThermalPartResult> = model
        .parts
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let board_temp_c = span_vals(&mut solved.iter().map(|s| s.part_board_t[idx]));
            let max_temp_c = span_vals(&mut solved.iter().map(|s| s.part_max_t[idx]));
            let junction_temp_c = if p.theta_jb_bounds.is_some() {
                Some(span_vals(
                    &mut solved.iter().filter_map(|s| s.part_junction_t[idx]),
                ))
            } else {
                None
            };
            ThermalPartResult {
                refdes: p.refdes.clone(),
                side: match p.side {
                    BoardSide::Top => "top".to_string(),
                    BoardSide::Bottom => "bottom".to_string(),
                },
                package_area_mm2: p.package_area_mm2,
                power_w: p.power_bounds,
                board_temp_c,
                max_temp_c,
                junction_temp_c,
            }
        })
        .collect();

    let probes: Vec<ThermalProbeResult> = model
        .probes
        .iter()
        .enumerate()
        .map(|(idx, pr)| ThermalProbeResult {
            pad: pr.pad.clone(),
            layer: pr.layer_name.clone(),
            position_mm: pr.pos,
            temp_c: span_vals(&mut solved.iter().map(|s| s.probe_t[idx])),
        })
        .collect();

    let dc_nets: Vec<ThermalDcNetResult> = model
        .dc_nets
        .iter()
        .enumerate()
        .map(|(idx, prep)| {
            let n_loads = cfg.dc_nets[idx].loads.len();
            let load_voltage_v = (0..n_loads)
                .map(|l| {
                    span_vals(&mut solved.iter().map(|s| s.case.dc_nets[idx].load_voltage_v[l]))
                })
                .collect();
            let load_drop_mv = (0..n_loads)
                .map(|l| span_vals(&mut solved.iter().map(|s| s.case.dc_nets[idx].load_drop_mv[l])))
                .collect();
            ThermalDcNetResult {
                net: prep.net.clone(),
                copper_power_w: span_vals(
                    &mut solved.iter().map(|s| s.case.dc_nets[idx].copper_power_w),
                ),
                load_voltage_v,
                load_drop_mv,
            }
        })
        .collect();

    let min_temp_c = span_vals(&mut solved.iter().map(|s| s.case.min_temp_c));
    let mean_temp_c = span_vals(&mut solved.iter().map(|s| s.case.mean_temp_c));
    let max_temp_c = span_vals(&mut solved.iter().map(|s| s.case.max_temp_c));
    let total_power_w = span_vals(&mut solved.iter().map(|s| s.case.energy.total_gen_w));
    let copper_power_w = span_vals(&mut solved.iter().map(|s| s.case.energy.copper_heat_w));

    let maps = std::mem::take(&mut solved[hottest].maps);
    let coldest_maps = if coldest != hottest {
        std::mem::take(&mut solved[coldest].maps)
    } else {
        Vec::new()
    };
    let cases: Vec<ThermalCase> = solved.into_iter().map(|s| s.case).collect();

    Ok(ThermalResult {
        schema: THERMAL_SIM_SCHEMA,
        validation: text("ölçümle doğrulanmadı", "not validated by measurement"),
        assumptions: build_assumptions(&model, cfg, unfilled),
        warnings,
        min_temp_c,
        mean_temp_c,
        max_temp_c,
        total_power_w,
        copper_power_w,
        parts,
        probes,
        dc_nets,
        mesh: ThermalMesh {
            pitch_x_mm: grid.dx,
            pitch_y_mm: grid.dy,
            nx: grid.nx,
            ny: grid.ny,
            layers: grid.n_layers,
            active_nodes: grid.active_nodes(),
            total_nodes: grid.total_nodes(),
            node_limit: MAX_THERMAL_NODES,
            board_area_mm2: grid.board_area_mm2,
            memory_estimate_mb,
            coarse_grid_change_rel,
        },
        cases,
        hottest_case_index: hottest,
        coldest_case_index: coldest,
        maps,
        coldest_maps,
    })
}

/// Body of `POST /api/pcb/sim/thermal`: parses the request, validates the document, and solves it.
/// Malformed JSON gives [`ErrorKind::BadRequest`]; missing or invalid inputs give
/// [`ErrorKind::Invalid`] with a field path.
pub fn handle_thermal_request(body: &str) -> Result<ThermalResult, Vec<DfError>> {
    let req: ThermalRequest = serde_json::from_str(body).map_err(|e| {
        vec![DfError::new(
            ErrorKind::BadRequest,
            format!("invalid /api/pcb/sim/thermal JSON: {e}"),
        )]
    })?;
    req.doc.validate()?;
    simulate_thermal(&req.doc, &req.config)
}
