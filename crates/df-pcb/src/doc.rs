//! Unified PCB document model (`detforge.pcb/v2`) — single source of truth for the
//! DetForge PCB editor, stateless server endpoints, DRC, router, and SVG/Gerber/KiCad export.
//!
//! # Locked Schema Summary (`detforge.pcb/v2`)
//!
//! - **Schema tag:** `"detforge.pcb/v2"` (backward-compatible additions only; existing field
//!   names and semantics are frozen).
//! - **Units & coordinates:** millimetres (`mm`), counter-clockwise angles in degrees (`deg`),
//!   mathematical **Y-up** board frame.
//! - **Persistent IDs:** every entity (`cutouts`, `nets`, `parts`, `tracks`, `vias`, `zones`,
//!   `texts`, `dims`, `schematic.{symbols,wires,labels}`) carries a non-empty unique `id`.
//! - **Top-level fields:**
//!   `PcbDoc { schema, name, board{outline[line|arc], cutouts, thickness_mm, stackup},`
//!   `rules{defaults + net_classes}, nets[{id,name,class}],`
//!   `parts[{id,refdes,value,mpn,footprint_ref,x,y,rot,side,locked,model3d,datasheet,pad_nets}],`
//!   `footprints{ref: body}, tracks[{id,net,layer,width,a,b,arc_mid?}],`
//!   `vias[{id,net,x,y,drill,dia,from,to}],`
//!   `zones[{id,net,layer,poly,clearance,min_width,thermal{gap,spoke},priority,fill?}],`
//!   `texts[], dims[], schematic{symbols,wires,labels} }`
//! - **Parts from the part library (optional, additive):** `parts[].library {id, provider,`
//!   `source_id, license, manufacturer, package, lcsc, mismatch_accepted}` and
//!   `footprints{}.source {provider, license}`. The editor's BOM is derived from `parts[]`.
//! - **NC mark of the schematic editor (optional, additive):** `schematic.symbols[].pins[]`
//!   `.pin_type_before_nc` is the `pin_type` the pin had before it was marked `no_connect`; it is
//!   restored when the mark is removed and has no effect on ERC or export.
//! - **Standard layers:** `F.Cu`, `In1.Cu`, `In2.Cu`, `B.Cu`, `F.SilkS`, `B.SilkS`, `F.Mask`,
//!   `B.Mask`, `F.Paste`, `B.Paste`, `F.CrtYd`, `B.CrtYd`, `F.Fab`, `B.Fab`, `Edge.Cuts`.
//! - **Forward compatibility:** unknown JSON fields at any object level are NEVER rejected;
//!   they are preserved losslessly via `#[serde(flatten)] extra`.
//! - **Hard limits (HTTP 422 when exceeded):** `20_000` pads (`MAX_DOC_PADS`) and `100_000`
//!   track segments (`MAX_DOC_TRACK_SEGMENTS`).

use crate::board::{
    copper_layer_spans, sipm_tia_carrier_board, standard_2layer_fr4_stackup,
    standard_4layer_fr4_stackup, standard_design_rules, Board, BoardCutout, BoardOutline,
    CopperRole, DesignRules, LayerKind, NetClassRule, PcbBoardConfig, StackupConfig, StackupLayer,
    ViaRules, MAX_BOARD_EXTENT_MM,
};
use crate::doc_drc::{collect_doc_extra_violations, run_doc_audit, DocAuditReport};
use crate::doc_library::apply_library_geometry;
use crate::drc::{run_drc_with_pad_shorts, DrcConfig, DrcReport};
use crate::erc::{run_erc, ErcPinType, ErcReport};
use crate::footprint::{Footprint, FootprintBounds, FootprintPad, PadKind, PadShape};
use crate::gerber::{
    export_gerber_rs274x_with_zones, export_kicad_pcb_with_zones, render_board_svg_with_zones,
    GerberPackage, SvgPreviewOptions,
};
use crate::model::{is_ground, Schematic};
use crate::netlist::parse_netlist;
use crate::parasitics::{trace_impedance_by_layer, LayerTraceImpedance, ParasiticConfig};
use crate::placement::{
    sipm_tia_carrier_placement_template, BoardSide, ComponentFootprint, PinOffset, PlacedComponent,
    Placement, PlacementNet,
};
use crate::router::{
    route_board, NetRoutingStatus, RoutedBoard, RouterConfig, RoutingAlgorithm, RoutingReport,
    TraceSegment, Via,
};
use crate::sch_sync::{arrange_symbols, draw_stubs, symbol_pin_layout, SCH_LINK_KEY};
use crate::zone::{
    fill_doc_zones, plated_through_pins, resolve_doc_zones, track_pad_shorts, ZoneFillConfig,
    ZoneFillReport,
};
use df_core::DfError;
use df_schema::pcb::{is_simple_polygon, polygon_signed_area_mm2};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{FRAC_PI_4, TAU};

/// Locked schema identifier for `PcbDoc`.
pub const PCB_DOC_SCHEMA: &str = "detforge.pcb/v2";

/// Hard upper bound on total pads in one document (placed pads or footprint definitions).
pub const MAX_DOC_PADS: usize = 20_000;

/// Hard upper bound on copper track segments in one document.
pub const MAX_DOC_TRACK_SEGMENTS: usize = 100_000;

/// Upper bound on board outline segments.
pub const MAX_DOC_OUTLINE_SEGMENTS: usize = 10_000;

/// Upper bound on copper pour zones.
pub const MAX_DOC_ZONES: usize = 2_000;

/// Upper bound on raw SPICE netlist text length accepted by [`PcbDoc::from_netlist`] (`1 MiB`).
pub const MAX_NETLIST_BYTES: usize = 1_048_576;

/// Upper bound on top-level circuit elements accepted by [`PcbDoc::from_schematic`] / [`PcbDoc::from_netlist`].
pub const MAX_NETLIST_COMPONENTS: usize = 5_000;

/// Standard canonical layer names supported by `detforge.pcb/v2`.
pub const STANDARD_LAYERS: [&str; 15] = [
    "F.Cu",
    "In1.Cu",
    "In2.Cu",
    "B.Cu",
    "F.SilkS",
    "B.SilkS",
    "F.Mask",
    "B.Mask",
    "F.Paste",
    "B.Paste",
    "F.CrtYd",
    "B.CrtYd",
    "F.Fab",
    "B.Fab",
    "Edge.Cuts",
];

/// Copper layers in canonical top-to-bottom order.
pub const COPPER_LAYERS: [&str; 4] = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"];

/// Returns `true` if `layer` is one of the canonical `detforge.pcb/v2` layers.
pub fn is_known_layer(layer: &str) -> bool {
    STANDARD_LAYERS.contains(&layer)
}

/// Returns `true` if `layer` is a canonical copper layer name (`F.Cu`, `In1.Cu`, `In2.Cu`, `B.Cu`).
pub fn is_copper_layer(layer: &str) -> bool {
    COPPER_LAYERS.contains(&layer)
}

/// Returns `true` if `layer` is a valid layer entry on a footprint pad (including KiCad wildcards).
pub fn is_valid_pad_layer(layer: &str) -> bool {
    is_known_layer(layer) || matches!(layer, "*.Cu" | "*.Mask" | "*.Paste" | "*.SilkS")
}

// ---------------------------------------------------------------------------
// Default helpers
// ---------------------------------------------------------------------------

fn default_schema() -> String {
    PCB_DOC_SCHEMA.to_string()
}

fn default_board_thickness_mm() -> f64 {
    1.60
}

fn default_surface_finish() -> String {
    "ENIG".to_string()
}

fn default_doc_stackup() -> DocStackup {
    DocStackup::from_stackup_config(&standard_2layer_fr4_stackup())
}

fn default_net_class() -> String {
    "default".to_string()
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

fn default_min_via_drill_mm() -> f64 {
    0.30
}

fn default_via_drill_mm() -> f64 {
    0.30
}

fn default_min_annular_ring_mm() -> f64 {
    0.125
}

fn default_min_via_dia_mm() -> f64 {
    0.60
}

fn default_via_dia_mm() -> f64 {
    0.60
}

fn default_max_aspect_ratio() -> f64 {
    8.0
}

fn default_thermal_gap_mm() -> f64 {
    0.25
}

fn default_thermal_spoke_mm() -> f64 {
    0.30
}

fn default_zone_clearance_mm() -> f64 {
    0.25
}

fn default_zone_min_width_mm() -> f64 {
    0.20
}

fn default_graphic_width_mm() -> f64 {
    0.12
}

fn default_text_size_mm() -> f64 {
    1.0
}

fn default_text_thickness_mm() -> f64 {
    0.15
}

fn default_dim_layer() -> String {
    "F.Fab".to_string()
}

fn default_dim_offset_mm() -> f64 {
    2.0
}

// ---------------------------------------------------------------------------
// Document data structures (all preserve unknown fields via `extra`)
// ---------------------------------------------------------------------------

/// Segment primitive on `board.outline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutlineSegKind {
    Line,
    Arc,
}

/// One directed segment of the closed board outline (`line` from `a` to `b`, or 3-point `arc`
/// from `a` through `mid` to `b`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocOutlineSegment {
    pub kind: OutlineSegKind,
    pub a: [f64; 2],
    pub b: [f64; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<[f64; 2]>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl DocOutlineSegment {
    pub fn line(a: [f64; 2], b: [f64; 2]) -> Self {
        Self {
            kind: OutlineSegKind::Line,
            a,
            b,
            mid: None,
            extra: BTreeMap::new(),
        }
    }

    pub fn arc(a: [f64; 2], mid: [f64; 2], b: [f64; 2]) -> Self {
        Self {
            kind: OutlineSegKind::Arc,
            a,
            b,
            mid: Some(mid),
            extra: BTreeMap::new(),
        }
    }
}

/// Internal mechanical cutout kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutoutKind {
    Hole,
    Slot,
    Polygon,
}

/// Internal cutout or mounting hole inside `board.cutouts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocCutout {
    pub id: String,
    pub kind: CutoutKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dia: Option<f64>,
    #[serde(default)]
    pub plated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub poly: Vec<[f64; 2]>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl DocCutout {
    pub fn hole(id: impl Into<String>, center: [f64; 2], dia: f64, plated: bool) -> Self {
        Self {
            id: id.into(),
            kind: CutoutKind::Hole,
            center: Some(center),
            dia: Some(dia),
            plated,
            origin: None,
            width: None,
            height: None,
            poly: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    pub fn slot(id: impl Into<String>, origin: [f64; 2], width: f64, height: f64) -> Self {
        Self {
            id: id.into(),
            kind: CutoutKind::Slot,
            center: None,
            dia: None,
            plated: false,
            origin: Some(origin),
            width: Some(width),
            height: Some(height),
            poly: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    pub fn polygon(id: impl Into<String>, poly: Vec<[f64; 2]>) -> Self {
        Self {
            id: id.into(),
            kind: CutoutKind::Polygon,
            center: None,
            dia: None,
            plated: false,
            origin: None,
            width: None,
            height: None,
            poly,
            extra: BTreeMap::new(),
        }
    }

    pub fn to_board_cutout(&self) -> Result<BoardCutout, DfError> {
        match self.kind {
            CutoutKind::Hole => {
                let center = self.center.ok_or_else(|| {
                    DfError::invalid(
                        format!("board.cutouts[{}].center", self.id),
                        "hole cutout requires center",
                    )
                })?;
                let dia = self.dia.ok_or_else(|| {
                    DfError::invalid(
                        format!("board.cutouts[{}].dia", self.id),
                        "hole cutout requires dia",
                    )
                })?;
                Ok(BoardCutout::Hole {
                    id: self.id.clone(),
                    center_mm: center,
                    diameter_mm: dia,
                    plated: self.plated,
                })
            }
            CutoutKind::Slot => {
                let origin = self.origin.ok_or_else(|| {
                    DfError::invalid(
                        format!("board.cutouts[{}].origin", self.id),
                        "slot cutout requires origin",
                    )
                })?;
                let width = self.width.ok_or_else(|| {
                    DfError::invalid(
                        format!("board.cutouts[{}].width", self.id),
                        "slot cutout requires width",
                    )
                })?;
                let height = self.height.ok_or_else(|| {
                    DfError::invalid(
                        format!("board.cutouts[{}].height", self.id),
                        "slot cutout requires height",
                    )
                })?;
                Ok(BoardCutout::Slot {
                    id: self.id.clone(),
                    origin_mm: origin,
                    width_mm: width,
                    height_mm: height,
                })
            }
            CutoutKind::Polygon => Ok(BoardCutout::Polygon {
                id: self.id.clone(),
                points_mm: self.poly.clone(),
            }),
        }
    }
}

/// One physical layer in the document stackup (ordered top-to-bottom).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocStackupLayer {
    pub name: String,
    pub kind: LayerKind,
    pub thickness_mm: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub material: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epsilon_r: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_tangent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conductivity_s_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<CopperRole>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Top-to-bottom board stackup inside `board.stackup`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocStackup {
    pub layers: Vec<DocStackupLayer>,
    #[serde(default = "default_surface_finish")]
    pub surface_finish: String,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl DocStackup {
    /// Converts a legacy [`StackupConfig`] into a [`DocStackup`], normalizing copper names to
    /// canonical `F.Cu` / `In1.Cu` / `In2.Cu` / `B.Cu`.
    pub fn from_stackup_config(cfg: &StackupConfig) -> Self {
        let total_cu = cfg.copper_layer_count();
        let mut cu_idx = 0usize;
        let layers = cfg
            .layers
            .iter()
            .map(|l| {
                let name = if l.kind == LayerKind::Copper {
                    let canonical = canonical_copper_name(cu_idx, total_cu);
                    cu_idx += 1;
                    canonical
                } else {
                    l.name.clone()
                };
                DocStackupLayer {
                    name,
                    kind: l.kind,
                    thickness_mm: l.thickness_mm,
                    material: l.material.clone(),
                    epsilon_r: l.epsilon_r,
                    loss_tangent: l.loss_tangent,
                    conductivity_s_m: l.conductivity_s_m,
                    role: l.role,
                    extra: BTreeMap::new(),
                }
            })
            .collect();
        Self {
            layers,
            surface_finish: cfg.surface_finish.clone(),
            extra: BTreeMap::new(),
        }
    }

    /// Converts this document stackup back to [`StackupConfig`].
    pub fn to_stackup_config(&self, target_thickness_mm: Option<f64>) -> StackupConfig {
        StackupConfig {
            layers: self
                .layers
                .iter()
                .map(|l| StackupLayer {
                    name: l.name.clone(),
                    kind: l.kind,
                    thickness_mm: l.thickness_mm,
                    material: l.material.clone(),
                    epsilon_r: l.epsilon_r,
                    loss_tangent: l.loss_tangent,
                    conductivity_s_m: l.conductivity_s_m,
                    role: l.role,
                })
                .collect(),
            target_thickness_mm,
            surface_finish: self.surface_finish.clone(),
        }
    }

    /// Ordered canonical copper layer names present in this stackup.
    pub fn copper_layer_names(&self) -> Vec<String> {
        let total_cu = self
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::Copper)
            .count();
        let mut idx = 0usize;
        let mut out = Vec::with_capacity(total_cu);
        for l in &self.layers {
            if l.kind == LayerKind::Copper {
                let name = if is_copper_layer(&l.name) {
                    l.name.clone()
                } else {
                    canonical_copper_name(idx, total_cu)
                };
                out.push(name);
                idx += 1;
            }
        }
        out
    }

    /// Resolves a copper layer name to its 0-based copper index in this stackup.
    pub fn copper_index(&self, layer_name: &str) -> Option<usize> {
        let cu_names = self.copper_layer_names();
        if let Some(pos) = cu_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(layer_name))
        {
            return Some(pos);
        }
        let n_cu = cu_names.len();
        if n_cu == 0 {
            return None;
        }
        match layer_name {
            "F.Cu" => Some(0),
            "B.Cu" if n_cu >= 2 => Some(n_cu - 1),
            "In1.Cu" if n_cu >= 3 => Some(1),
            "In2.Cu" if n_cu >= 4 => Some(2),
            _ => None,
        }
    }
}

fn canonical_copper_name(cu_idx: usize, total_cu: usize) -> String {
    if cu_idx == 0 {
        "F.Cu".to_string()
    } else if total_cu >= 2 && cu_idx + 1 == total_cu {
        "B.Cu".to_string()
    } else {
        format!("In{cu_idx}.Cu")
    }
}

/// Mechanical board block (`outline`, `cutouts`, `thickness_mm`, `stackup`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocBoard {
    #[serde(default)]
    pub outline: Vec<DocOutlineSegment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cutouts: Vec<DocCutout>,
    #[serde(default = "default_board_thickness_mm")]
    pub thickness_mm: f64,
    #[serde(default = "default_doc_stackup")]
    pub stackup: DocStackup,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Per-net-class overrides inside `rules.net_classes`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DocNetClass {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_width_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_drill_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_dia_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_pair_gap_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_voltage_v: Option<f64>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Global design rules plus named net classes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocRules {
    #[serde(default = "default_min_trace_width_mm")]
    pub min_trace_width_mm: f64,
    #[serde(default = "default_trace_width_mm")]
    pub default_trace_width_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_trace_width_mm: Option<f64>,
    #[serde(default = "default_min_clearance_mm")]
    pub min_clearance_mm: f64,
    #[serde(default = "default_min_hole_to_copper_mm")]
    pub min_hole_to_copper_mm: f64,
    #[serde(default = "default_edge_clearance_mm")]
    pub edge_clearance_mm: f64,
    #[serde(default = "default_silkscreen_clearance_mm")]
    pub silkscreen_clearance_mm: f64,
    #[serde(default = "default_min_via_drill_mm")]
    pub min_via_drill_mm: f64,
    #[serde(default = "default_via_drill_mm")]
    pub default_via_drill_mm: f64,
    #[serde(default = "default_min_annular_ring_mm")]
    pub min_annular_ring_mm: f64,
    #[serde(default = "default_min_via_dia_mm")]
    pub min_via_dia_mm: f64,
    #[serde(default = "default_via_dia_mm")]
    pub default_via_dia_mm: f64,
    #[serde(default = "default_max_aspect_ratio")]
    pub max_via_aspect_ratio: f64,
    #[serde(default)]
    pub allow_blind_buried: bool,
    #[serde(default)]
    pub allow_via_in_pad: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub net_classes: BTreeMap<String, DocNetClass>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl Default for DocRules {
    fn default() -> Self {
        Self::from_design_rules(&standard_design_rules())
    }
}

impl DocRules {
    pub fn from_design_rules(r: &DesignRules) -> Self {
        let net_classes = r
            .net_classes
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    DocNetClass {
                        description: v.description.clone(),
                        trace_width_mm: v.trace_width_mm,
                        clearance_mm: v.clearance_mm,
                        via_drill_mm: v.via_drill_mm,
                        via_dia_mm: v.via_diameter_mm,
                        diff_pair_gap_mm: None,
                        max_voltage_v: v.max_voltage_v,
                        extra: BTreeMap::new(),
                    },
                )
            })
            .collect();
        Self {
            min_trace_width_mm: r.min_trace_width_mm,
            default_trace_width_mm: r.default_trace_width_mm,
            max_trace_width_mm: r.max_trace_width_mm,
            min_clearance_mm: r.min_clearance_mm,
            min_hole_to_copper_mm: r.min_hole_to_copper_mm,
            edge_clearance_mm: r.edge_clearance_mm,
            silkscreen_clearance_mm: r.silkscreen_clearance_mm,
            min_via_drill_mm: r.via.min_drill_mm,
            default_via_drill_mm: r.via.default_drill_mm,
            min_annular_ring_mm: r.via.min_annular_ring_mm,
            min_via_dia_mm: r.via.min_diameter_mm,
            default_via_dia_mm: r.via.default_diameter_mm,
            max_via_aspect_ratio: r.via.max_aspect_ratio,
            allow_blind_buried: r.via.allow_blind_buried,
            allow_via_in_pad: r.via.allow_via_in_pad,
            net_classes,
            extra: BTreeMap::new(),
        }
    }

    pub fn to_design_rules(&self, nets: &[DocNet]) -> DesignRules {
        let mut net_classes = BTreeMap::new();
        for (cls_name, cls) in &self.net_classes {
            let assigned: Vec<String> = nets
                .iter()
                .filter(|n| n.class.eq_ignore_ascii_case(cls_name))
                .map(|n| n.name.clone())
                .collect();
            net_classes.insert(
                cls_name.clone(),
                NetClassRule {
                    description: cls.description.clone(),
                    trace_width_mm: cls.trace_width_mm,
                    clearance_mm: cls.clearance_mm,
                    via_drill_mm: cls.via_drill_mm,
                    via_diameter_mm: cls.via_dia_mm,
                    max_voltage_v: cls.max_voltage_v,
                    nets: assigned,
                },
            );
        }
        DesignRules {
            min_trace_width_mm: self.min_trace_width_mm,
            default_trace_width_mm: self.default_trace_width_mm,
            max_trace_width_mm: self.max_trace_width_mm,
            min_clearance_mm: self.min_clearance_mm,
            min_hole_to_copper_mm: self.min_hole_to_copper_mm,
            edge_clearance_mm: self.edge_clearance_mm,
            silkscreen_clearance_mm: self.silkscreen_clearance_mm,
            via: ViaRules {
                min_drill_mm: self.min_via_drill_mm,
                default_drill_mm: self.default_via_drill_mm,
                min_annular_ring_mm: self.min_annular_ring_mm,
                min_diameter_mm: self.min_via_dia_mm,
                default_diameter_mm: self.default_via_dia_mm,
                max_aspect_ratio: self.max_via_aspect_ratio,
                allow_blind_buried: self.allow_blind_buried,
                allow_via_in_pad: self.allow_via_in_pad,
            },
            net_classes,
        }
    }
}

/// One electrical net declaration (`nets[{id, name, class}]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocNet {
    pub id: String,
    pub name: String,
    #[serde(default = "default_net_class")]
    pub class: String,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// One placed component on the board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocPart {
    pub id: String,
    pub refdes: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mpn: String,
    pub footprint_ref: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub rot: f64,
    #[serde(default)]
    pub side: BoardSide,
    #[serde(default)]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model3d: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datasheet: Option<String>,
    /// Pin/pad number -> net name connectivity for this instance.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pad_nets: BTreeMap<String, String>,
    /// Optional electrical pin role per pad number (for ERC output-conflict / unconnected checks).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pin_types: BTreeMap<String, ErcPinType>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// One pad inside a reusable [`DocFootprint`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocPad {
    pub num: String,
    #[serde(default)]
    pub kind: PadKind,
    #[serde(default)]
    pub shape: PadShape,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub rot: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roundrect_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Courtyard bounding box in footprint-local `[mm]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocCourtyard {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Silkscreen, fab, or courtyard primitive inside a [`DocFootprint`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocFootprintGraphic {
    pub kind: String,
    pub layer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub poly: Vec<[f64; 2]>,
    #[serde(default = "default_graphic_width_mm")]
    pub width: f64,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Reusable footprint body stored under `footprints[ref]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocFootprint {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pads: Vec<DocPad>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub courtyard: Option<DocCourtyard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graphics: Vec<DocFootprintGraphic>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Negates a Y coordinate while normalizing `-0.0` to `+0.0` (preserving `NaN`).
fn neg_y(y: f64) -> f64 {
    let v = -y;
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

impl DocFootprint {
    /// Converts a rich library [`Footprint`] (KiCad Y-down frame, CCW rotation degrees) into a
    /// [`DocFootprint`] (DetForge mathematical Y-up frame, CCW rotation degrees).
    ///
    /// Negates pad Y coordinates and mirrors courtyard Y bounds `(min_y, max_y) -> (-max_y, -min_y)`.
    /// Pad rotation `rot` is preserved without sign flip because both KiCad `.kicad_mod` and
    /// `detforge.pcb/v2` define positive pad angles counter-clockwise in top-view board orientation.
    pub fn from_footprint(fp: &Footprint) -> Self {
        let pads = fp
            .pads
            .iter()
            .map(|p| DocPad {
                num: p.number.clone(),
                kind: p.kind,
                shape: p.shape,
                x: p.position_mm[0],
                y: neg_y(p.position_mm[1]),
                rot: p.rotation_deg,
                w: p.size_mm[0],
                h: p.size_mm[1],
                drill: p.drill_mm,
                roundrect_ratio: p.roundrect_ratio,
                layers: p.layers.clone(),
                extra: BTreeMap::new(),
            })
            .collect();
        let courtyard = fp.courtyard.map(|c| DocCourtyard {
            min_x: c.min_x_mm,
            min_y: neg_y(c.max_y_mm),
            max_x: c.max_x_mm,
            max_y: neg_y(c.min_y_mm),
            extra: BTreeMap::new(),
        });
        Self {
            name: fp.name.clone(),
            description: fp.description.clone(),
            tags: fp.tags.clone(),
            pads,
            courtyard,
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    /// Converts a placement [`ComponentFootprint`] into a [`DocFootprint`] with exact pad centers.
    pub fn from_component_footprint(fp: &ComponentFootprint, pad_dia_mm: f64) -> Self {
        let d = pad_dia_mm.max(0.20);
        let pads = fp
            .pins
            .iter()
            .map(|p| DocPad {
                num: p.name.clone(),
                kind: PadKind::Smd,
                shape: PadShape::Circle,
                x: p.offset_mm[0],
                y: p.offset_mm[1],
                rot: 0.0,
                w: d,
                h: d,
                drill: None,
                roundrect_ratio: None,
                layers: vec![
                    "F.Cu".to_string(),
                    "F.Paste".to_string(),
                    "F.Mask".to_string(),
                ],
                extra: BTreeMap::new(),
            })
            .collect();
        let hw = 0.5 * fp.width_mm;
        let hh = 0.5 * fp.height_mm;
        Self {
            name: if fp.package.is_empty() {
                "Custom".to_string()
            } else {
                fp.package.clone()
            },
            description: String::new(),
            tags: Vec::new(),
            pads,
            courtyard: Some(DocCourtyard {
                min_x: -hw,
                min_y: -hh,
                max_x: hw,
                max_y: hh,
                extra: BTreeMap::new(),
            }),
            graphics: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    /// Converts this document footprint (DetForge mathematical Y-up frame, CCW rotation degrees)
    /// to a [`Footprint`] (KiCad Y-down frame, CCW rotation degrees) for `.kicad_mod` export.
    ///
    /// Negates pad Y coordinates and mirrors courtyard Y bounds `(min_y, max_y) -> (-max_y, -min_y)`.
    /// Pad rotation `rot` is preserved without sign flip because both `detforge.pcb/v2` and KiCad
    /// `.kicad_mod` define positive pad angles counter-clockwise in top-view board orientation.
    pub fn to_footprint(&self) -> Footprint {
        Footprint {
            name: self.name.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            layer: "F.Cu".to_string(),
            pads: self
                .pads
                .iter()
                .map(|p| FootprintPad {
                    number: p.num.clone(),
                    kind: p.kind,
                    shape: p.shape,
                    position_mm: [p.x, neg_y(p.y)],
                    rotation_deg: p.rot,
                    size_mm: [p.w, p.h],
                    drill_mm: p.drill,
                    roundrect_ratio: p.roundrect_ratio,
                    layers: p.layers.clone(),
                })
                .collect(),
            courtyard: self.courtyard.as_ref().map(|c| FootprintBounds {
                min_x_mm: c.min_x,
                min_y_mm: neg_y(c.max_y),
                max_x_mm: c.max_x,
                max_y_mm: neg_y(c.min_y),
            }),
        }
    }

    /// Converts this document footprint to a [`ComponentFootprint`] preserving footprint-local
    /// pad coordinates relative to `(0, 0)` so trace endpoints stay exact.
    pub fn to_component_footprint(&self) -> ComponentFootprint {
        let (w, h) = if let Some(c) = &self.courtyard {
            ((c.max_x - c.min_x).max(0.5), (c.max_y - c.min_y).max(0.5))
        } else {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for p in &self.pads {
                min_x = min_x.min(p.x - 0.5 * p.w);
                max_x = max_x.max(p.x + 0.5 * p.w);
                min_y = min_y.min(p.y - 0.5 * p.h);
                max_y = max_y.max(p.y + 0.5 * p.h);
            }
            if min_x.is_finite() {
                (
                    (max_x - min_x + 0.5).max(0.5),
                    (max_y - min_y + 0.5).max(0.5),
                )
            } else {
                (1.0, 1.0)
            }
        };
        let pins = self
            .pads
            .iter()
            .filter(|p| p.kind != PadKind::NpThruHole && !p.num.trim().is_empty())
            .map(|p| PinOffset {
                name: p.num.clone(),
                offset_mm: [p.x, p.y],
            })
            .collect();
        ComponentFootprint {
            package: self.name.clone(),
            width_mm: w,
            height_mm: h,
            pins,
        }
    }
}

/// One copper track segment (straight or 3-point arc when `arc_mid` is present).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocTrack {
    pub id: String,
    #[serde(default)]
    pub net: String,
    pub layer: String,
    pub width: f64,
    pub a: [f64; 2],
    pub b: [f64; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arc_mid: Option<[f64; 2]>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// One plated via connecting copper layers `from..=to`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocVia {
    pub id: String,
    #[serde(default)]
    pub net: String,
    pub x: f64,
    pub y: f64,
    pub drill: f64,
    pub dia: f64,
    pub from: String,
    pub to: String,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Thermal relief geometry for copper zone connections to pads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocThermal {
    #[serde(default = "default_thermal_gap_mm")]
    pub gap: f64,
    #[serde(default = "default_thermal_spoke_mm")]
    pub spoke: f64,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl Default for DocThermal {
    fn default() -> Self {
        Self {
            gap: default_thermal_gap_mm(),
            spoke: default_thermal_spoke_mm(),
            extra: BTreeMap::new(),
        }
    }
}

/// One copper pour zone on a single copper layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocZone {
    pub id: String,
    #[serde(default)]
    pub net: String,
    pub layer: String,
    pub poly: Vec<[f64; 2]>,
    #[serde(default = "default_zone_clearance_mm")]
    pub clearance: f64,
    #[serde(default = "default_zone_min_width_mm")]
    pub min_width: f64,
    #[serde(default)]
    pub thermal: DocThermal,
    #[serde(default)]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Vec<Vec<[f64; 2]>>>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Board text annotation (`texts[]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocText {
    pub id: String,
    pub text: String,
    pub layer: String,
    pub x: f64,
    pub y: f64,
    #[serde(default = "default_text_size_mm")]
    pub size: f64,
    #[serde(default = "default_text_thickness_mm")]
    pub thickness: f64,
    #[serde(default)]
    pub rot: f64,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Linear dimension annotation (`dims[]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocDim {
    pub id: String,
    #[serde(default = "default_dim_layer")]
    pub layer: String,
    pub a: [f64; 2],
    pub b: [f64; 2],
    #[serde(default = "default_dim_offset_mm")]
    pub offset: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Pin on a schematic symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocSchPin {
    pub num: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub net: String,
    /// Optional electrical pin type for ERC (input, output, power_out, no_connect, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_type: Option<ErcPinType>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Schematic symbol instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocSchSymbol {
    pub id: String,
    pub refdes: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub footprint_ref: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub rot: f64,
    #[serde(default)]
    pub pins: Vec<DocSchPin>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Schematic wire segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocSchWire {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub net: String,
    pub a: [f64; 2],
    pub b: [f64; 2],
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Schematic net label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocSchLabel {
    pub id: String,
    pub text: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub rot: f64,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Embedded schematic block (`schematic{symbols, wires, labels}`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DocSchematic {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<DocSchSymbol>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wires: Vec<DocSchWire>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<DocSchLabel>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Document-persisted DRC/ERC waiver with a mandatory engineering rationale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocDrcWaiver {
    pub id: String,
    /// Deterministic finding fingerprint produced by `violation_fingerprint_drc` / `violation_fingerprint_erc`.
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// Mandatory non-empty engineering rationale explaining why this exception is accepted.
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Complete `detforge.pcb/v2` PCB document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PcbDoc {
    #[serde(default = "default_schema")]
    pub schema: String,
    pub name: String,
    pub board: DocBoard,
    #[serde(default)]
    pub rules: DocRules,
    #[serde(default)]
    pub nets: Vec<DocNet>,
    #[serde(default)]
    pub parts: Vec<DocPart>,
    #[serde(default)]
    pub footprints: BTreeMap<String, DocFootprint>,
    #[serde(default)]
    pub tracks: Vec<DocTrack>,
    #[serde(default)]
    pub vias: Vec<DocVia>,
    #[serde(default)]
    pub zones: Vec<DocZone>,
    #[serde(default)]
    pub texts: Vec<DocText>,
    #[serde(default)]
    pub dims: Vec<DocDim>,
    #[serde(default)]
    pub schematic: DocSchematic,
    /// Backward-compatible list of DRC/ERC waivers persisted with the document.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drc_waivers: Vec<DocDrcWaiver>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

/// Compact summary returned alongside document API responses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PcbDocSummary {
    pub schema: String,
    pub name: String,
    pub copper_layers: usize,
    pub thickness_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub nets: usize,
    pub parts: usize,
    pub footprints: usize,
    pub pads: usize,
    pub tracks: usize,
    pub vias: usize,
    pub zones: usize,
    pub texts: usize,
    pub dims: usize,
    pub schematic_symbols: usize,
}

// ---------------------------------------------------------------------------
// 2D geometry helpers (arc sampling & outline polygonization)
// ---------------------------------------------------------------------------

fn is_finite_pt(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Samples a circular arc passing from `a` through `mid` to `b` into `steps + 1` points
/// (inclusive of `a` and `b`). Returns `Err` if the three points are non-finite or collinear.
pub fn sample_arc_points(
    a: [f64; 2],
    mid: [f64; 2],
    b: [f64; 2],
    steps: usize,
) -> Result<Vec<[f64; 2]>, String> {
    if !is_finite_pt(a) || !is_finite_pt(mid) || !is_finite_pt(b) {
        return Err("arc control points must be finite".to_string());
    }
    let steps = steps.max(2);
    let (ax, ay) = (a[0], a[1]);
    let (mx, my) = (mid[0], mid[1]);
    let (bx, by) = (b[0], b[1]);
    let d = 2.0 * (ax * (my - by) + mx * (by - ay) + bx * (ay - my));
    if d.abs() < 1e-10 {
        return Err("arc control points are collinear or degenerate".to_string());
    }
    let a2 = ax * ax + ay * ay;
    let m2 = mx * mx + my * my;
    let b2 = bx * bx + by * by;
    let ux = (a2 * (my - by) + m2 * (by - ay) + b2 * (ay - my)) / d;
    let uy = (a2 * (bx - mx) + m2 * (ax - bx) + b2 * (mx - ax)) / d;
    let r = (ax - ux).hypot(ay - uy);
    if !r.is_finite() || r <= 1e-6 || r > 1e6 {
        return Err(format!("invalid arc radius {r}"));
    }

    let ta = (ay - uy).atan2(ax - ux);
    let tm = (my - uy).atan2(mx - ux);
    let tb = (by - uy).atan2(bx - ux);
    let d_am = (tm - ta).rem_euclid(TAU);
    let d_ab = (tb - ta).rem_euclid(TAU);
    let sweep = if d_am < d_ab {
        d_ab
    } else {
        -((ta - tb).rem_euclid(TAU))
    };

    let mut pts = Vec::with_capacity(steps + 1);
    for k in 0..=steps {
        if k == 0 {
            pts.push(a);
        } else if k == steps {
            pts.push(b);
        } else {
            let t = ta + sweep * (k as f64) / (steps as f64);
            let (st, ct) = t.sin_cos();
            pts.push([ux + r * ct, uy + r * st]);
        }
    }
    Ok(pts)
}

/// Converts a sequence of closed outline segments (`line` and `arc`) into a CCW vertex polygon.
pub fn outline_segments_to_ccw_polygon(
    segments: &[DocOutlineSegment],
    arc_steps: usize,
) -> Result<Vec<[f64; 2]>, String> {
    if segments.len() < 2 {
        return Err(format!(
            "board outline requires at least 2 segments (got {})",
            segments.len()
        ));
    }
    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(segments.len() * 2);
    for (i, seg) in segments.iter().enumerate() {
        let next = &segments[(i + 1) % segments.len()];
        if !is_finite_pt(seg.a) || !is_finite_pt(seg.b) {
            return Err(format!("outline[{i}] has non-finite endpoint"));
        }
        if dist2(seg.a, seg.b) < 1e-6 {
            return Err(format!("outline[{i}] has zero length"));
        }
        if dist2(seg.b, next.a) > 1e-3 {
            return Err(format!(
                "outline[{i}].b ({:.4}, {:.4}) does not connect to outline[{}].a ({:.4}, {:.4})",
                seg.b[0],
                seg.b[1],
                (i + 1) % segments.len(),
                next.a[0],
                next.a[1]
            ));
        }
        match seg.kind {
            OutlineSegKind::Line => {
                if pts.last().is_none_or(|&q| dist2(q, seg.a) > 1e-7) {
                    pts.push(seg.a);
                }
            }
            OutlineSegKind::Arc => {
                let mid = seg
                    .mid
                    .ok_or_else(|| format!("outline[{i}] arc segment requires 'mid' point"))?;
                let sampled = sample_arc_points(seg.a, mid, seg.b, arc_steps)
                    .map_err(|e| format!("outline[{i}]: {e}"))?;
                // Drop final endpoint because the next segment starts at `seg.b`.
                for &p in sampled.iter().take(sampled.len().saturating_sub(1)) {
                    if pts.last().is_none_or(|&q| dist2(q, p) > 1e-7) {
                        pts.push(p);
                    }
                }
            }
        }
    }
    if pts.len() >= 2 && dist2(pts[0], *pts.last().unwrap()) < 1e-7 {
        pts.pop();
    }
    is_simple_polygon(&pts)?;
    if polygon_signed_area_mm2(&pts) < 0.0 {
        pts.reverse();
    }
    Ok(pts)
}

/// Builds a closed CCW outline for a rectangle (with optional corner radius via `arc` segments).
pub fn rect_outline_segments(
    origin: [f64; 2],
    width_mm: f64,
    height_mm: f64,
    corner_radius_mm: f64,
) -> Vec<DocOutlineSegment> {
    let [x0, y0] = origin;
    let x1 = x0 + width_mm;
    let y1 = y0 + height_mm;
    let r = corner_radius_mm.clamp(0.0, 0.5 * width_mm.min(height_mm));
    if r <= 1e-9 {
        return vec![
            DocOutlineSegment::line([x0, y0], [x1, y0]),
            DocOutlineSegment::line([x1, y0], [x1, y1]),
            DocOutlineSegment::line([x1, y1], [x0, y1]),
            DocOutlineSegment::line([x0, y1], [x0, y0]),
        ];
    }
    let mut segs = Vec::with_capacity(8);
    let c45 = FRAC_PI_4.cos();
    let s45 = FRAC_PI_4.sin();
    // Bottom edge -> BR arc -> Right edge -> TR arc -> Top edge -> TL arc -> Left edge -> BL arc
    if (x1 - r) - (x0 + r) > 1e-9 {
        segs.push(DocOutlineSegment::line([x0 + r, y0], [x1 - r, y0]));
    }
    segs.push(DocOutlineSegment::arc(
        [x1 - r, y0],
        [x1 - r + r * c45, y0 + r - r * s45],
        [x1, y0 + r],
    ));
    if (y1 - r) - (y0 + r) > 1e-9 {
        segs.push(DocOutlineSegment::line([x1, y0 + r], [x1, y1 - r]));
    }
    segs.push(DocOutlineSegment::arc(
        [x1, y1 - r],
        [x1 - r + r * c45, y1 - r + r * s45],
        [x1 - r, y1],
    ));
    if (x1 - r) - (x0 + r) > 1e-9 {
        segs.push(DocOutlineSegment::line([x1 - r, y1], [x0 + r, y1]));
    }
    segs.push(DocOutlineSegment::arc(
        [x0 + r, y1],
        [x0 + r - r * c45, y1 - r + r * s45],
        [x0, y1 - r],
    ));
    if (y1 - r) - (y0 + r) > 1e-9 {
        segs.push(DocOutlineSegment::line([x0, y1 - r], [x0, y0 + r]));
    }
    segs.push(DocOutlineSegment::arc(
        [x0, y0 + r],
        [x0 + r - r * c45, y0 + r - r * s45],
        [x0 + r, y0],
    ));
    segs
}

fn board_outline_to_segments(outline: &BoardOutline) -> Vec<DocOutlineSegment> {
    match outline {
        BoardOutline::Rectangle {
            origin_mm,
            width_mm,
            height_mm,
            corner_radius_mm,
        } => rect_outline_segments(*origin_mm, *width_mm, *height_mm, *corner_radius_mm),
        BoardOutline::Polygon { points_mm } => {
            let mut pts = points_mm.clone();
            if polygon_signed_area_mm2(&pts) < 0.0 {
                pts.reverse();
            }
            let n = pts.len();
            (0..n)
                .map(|i| DocOutlineSegment::line(pts[i], pts[(i + 1) % n]))
                .collect()
        }
    }
}

fn validate_optional_board_dims(
    width_mm: Option<f64>,
    height_mm: Option<f64>,
) -> Result<(), Vec<DfError>> {
    let mut issues = Vec::new();
    if let Some(w) = width_mm {
        if !w.is_finite() || !(5.0..=MAX_BOARD_EXTENT_MM).contains(&w) {
            issues.push(DfError::invalid(
                "width_mm",
                format!("must be in [5.0, {MAX_BOARD_EXTENT_MM}] mm (got {w})"),
            ));
        }
    }
    if let Some(h) = height_mm {
        if !h.is_finite() || !(5.0..=MAX_BOARD_EXTENT_MM).contains(&h) {
            issues.push(DfError::invalid(
                "height_mm",
                format!("must be in [5.0, {MAX_BOARD_EXTENT_MM}] mm (got {h})"),
            ));
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}

// ---------------------------------------------------------------------------
// PcbDoc methods: I/O, validation, constructors, converters, legacy pipeline
// ---------------------------------------------------------------------------

impl PcbDoc {
    /// Parses JSON into a [`PcbDoc`] without running semantic validation (so callers such as
    /// `/api/pcb-doc/validate` can distinguish HTTP 400 syntax errors from HTTP 422 validation errors).
    pub fn parse_json_unvalidated(text: &str) -> Result<Self, DfError> {
        serde_json::from_str::<Self>(text).map_err(|e| {
            DfError::new(
                df_core::ErrorKind::BadRequest,
                format!("invalid PCB document JSON: {e}"),
            )
        })
    }

    /// Parses and validates a `detforge.pcb/v2` JSON string.
    pub fn from_json(text: &str) -> Result<Self, Vec<DfError>> {
        let doc = Self::parse_json_unvalidated(text).map_err(|e| vec![e])?;
        doc.validate()?;
        Ok(doc)
    }

    /// Serializes this document as compact JSON.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("failed serializing PcbDoc: {e}"))
    }

    /// Serializes this document as pretty-printed JSON with a trailing newline.
    pub fn to_json_pretty(&self) -> Result<String, String> {
        let mut s = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed serializing PcbDoc: {e}"))?;
        s.push('\n');
        Ok(s)
    }

    /// Total number of placed pads summed over all `parts` referencing their `footprints`.
    pub fn placed_pad_count(&self) -> usize {
        self.parts
            .iter()
            .map(|p| {
                self.footprints
                    .get(&p.footprint_ref)
                    .map_or(0, |fp| fp.pads.len())
            })
            .sum()
    }

    /// Total number of pad definitions across all `footprints` entries.
    pub fn footprint_pad_count(&self) -> usize {
        self.footprints.values().map(|fp| fp.pads.len()).sum()
    }

    /// Effective pad count checked against [`MAX_DOC_PADS`] (`max(placed, defined)`).
    pub fn total_pad_count(&self) -> usize {
        self.placed_pad_count().max(self.footprint_pad_count())
    }

    /// Validates the entire document without panicking and returns every structured [`DfError`].
    pub fn validate_issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();

        // 1. Schema & name
        if self.schema != PCB_DOC_SCHEMA {
            out.push(DfError::invalid(
                "schema",
                format!(
                    "unsupported schema '{}' (expected '{PCB_DOC_SCHEMA}')",
                    self.schema
                ),
            ));
        }
        if self.name.trim().is_empty() {
            out.push(DfError::invalid("name", "document name must not be empty"));
        }

        // 2. Hard resource limits (422) — short-circuit before expensive traversals if exceeded
        let mut limit_exceeded = false;
        let pad_count = self.total_pad_count();
        if pad_count > MAX_DOC_PADS {
            limit_exceeded = true;
            out.push(DfError::invalid(
                "parts",
                format!(
                    "total pad count ({pad_count}) exceeds maximum allowed limit ({MAX_DOC_PADS})"
                ),
            ));
        }
        if self.tracks.len() > MAX_DOC_TRACK_SEGMENTS {
            limit_exceeded = true;
            out.push(DfError::invalid(
                "tracks",
                format!(
                    "track segment count ({}) exceeds maximum allowed limit ({MAX_DOC_TRACK_SEGMENTS})",
                    self.tracks.len()
                ),
            ));
        }
        if self.board.outline.len() > MAX_DOC_OUTLINE_SEGMENTS {
            limit_exceeded = true;
            out.push(DfError::invalid(
                "board.outline",
                format!(
                    "outline segment count ({}) exceeds maximum ({MAX_DOC_OUTLINE_SEGMENTS})",
                    self.board.outline.len()
                ),
            ));
        }
        if self.zones.len() > MAX_DOC_ZONES {
            limit_exceeded = true;
            out.push(DfError::invalid(
                "zones",
                format!(
                    "zone count ({}) exceeds maximum ({MAX_DOC_ZONES})",
                    self.zones.len()
                ),
            ));
        }
        if limit_exceeded {
            return out;
        }

        // 3. Global persistent ID uniqueness tracker
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();
        let mut check_id = |path: String, id: &str, out: &mut Vec<DfError>| {
            let t = id.trim();
            if t.is_empty() {
                out.push(DfError::invalid(path, "id must not be empty"));
            } else if !seen_ids.insert(t.to_string()) {
                out.push(DfError::invalid(path, format!("duplicate id '{id}'")));
            }
        };

        // 4. Board outline, thickness, cutouts, stackup
        if !self.board.thickness_mm.is_finite()
            || self.board.thickness_mm <= 0.0
            || self.board.thickness_mm > 20.0
        {
            out.push(DfError::invalid(
                "board.thickness_mm",
                format!("must be in (0, 20] mm (got {})", self.board.thickness_mm),
            ));
        }
        let outline_poly = match outline_segments_to_ccw_polygon(&self.board.outline, 12) {
            Ok(poly) => {
                let (mut mn_x, mut mn_y) = (f64::INFINITY, f64::INFINITY);
                let (mut mx_x, mut mx_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                for &[x, y] in &poly {
                    mn_x = mn_x.min(x);
                    mn_y = mn_y.min(y);
                    mx_x = mx_x.max(x);
                    mx_y = mx_y.max(y);
                }
                if (mx_x - mn_x) > MAX_BOARD_EXTENT_MM || (mx_y - mn_y) > MAX_BOARD_EXTENT_MM {
                    out.push(DfError::invalid(
                        "board.outline",
                        format!("board extent exceeds maximum {MAX_BOARD_EXTENT_MM} mm"),
                    ));
                }
                Some(poly)
            }
            Err(e) => {
                out.push(DfError::invalid("board.outline", e));
                None
            }
        };

        let mut board_cutouts = Vec::with_capacity(self.board.cutouts.len());
        for (i, cut) in self.board.cutouts.iter().enumerate() {
            let base = format!("board.cutouts[{i}]");
            check_id(format!("{base}.id"), &cut.id, &mut out);
            match cut.to_board_cutout() {
                Ok(bc) => board_cutouts.push(bc),
                Err(e) => out.push(e),
            }
        }

        let cu_names = self.board.stackup.copper_layer_names();
        let cu_set: BTreeSet<String> = cu_names.iter().cloned().collect();

        // Validate stackup + cutouts + rules via legacy PcbBoardConfig structural rules.
        if let Some(poly) = outline_poly {
            let cfg = PcbBoardConfig {
                name: self.name.clone(),
                stackup: self
                    .board
                    .stackup
                    .to_stackup_config(Some(self.board.thickness_mm)),
                outline: BoardOutline::Polygon { points_mm: poly },
                cutouts: board_cutouts,
                design_rules: self.rules.to_design_rules(&self.nets),
            };
            out.extend(cfg.issues_at("board"));
        } else {
            // Still validate stackup and rules even when outline failed.
            let fallback_cfg = PcbBoardConfig {
                name: self.name.clone(),
                stackup: self
                    .board
                    .stackup
                    .to_stackup_config(Some(self.board.thickness_mm)),
                outline: BoardOutline::Rectangle {
                    origin_mm: [0.0, 0.0],
                    width_mm: 20.0,
                    height_mm: 20.0,
                    corner_radius_mm: 0.0,
                },
                cutouts: Vec::new(),
                design_rules: self.rules.to_design_rules(&self.nets),
            };
            out.extend(fallback_cfg.issues_at("board"));
        }

        for (cls_name, cls) in &self.rules.net_classes {
            if let Some(gap) = cls.diff_pair_gap_mm {
                if !gap.is_finite() || gap <= 0.0 {
                    out.push(DfError::invalid(
                        format!("rules.net_classes.{cls_name}.diff_pair_gap_mm"),
                        format!("must be finite and > 0 mm (got {gap})"),
                    ));
                }
            }
        }

        // 5. Nets
        let mut net_names_ci: BTreeSet<String> = BTreeSet::new();
        for (i, net) in self.nets.iter().enumerate() {
            let base = format!("nets[{i}]");
            check_id(format!("{base}.id"), &net.id, &mut out);
            let name = net.name.trim();
            if name.is_empty() {
                out.push(DfError::invalid(
                    format!("{base}.name"),
                    "net name must not be empty",
                ));
            } else if !net_names_ci.insert(name.to_ascii_lowercase()) {
                out.push(DfError::invalid(
                    format!("{base}.name"),
                    format!("duplicate net name '{}'", net.name),
                ));
            }
            let cls = net.class.trim();
            if !cls.is_empty()
                && !cls.eq_ignore_ascii_case("default")
                && !self.rules.net_classes.contains_key(cls)
            {
                out.push(DfError::invalid(
                    format!("{base}.class"),
                    format!(
                        "unknown net class '{}' (not defined in rules.net_classes)",
                        net.class
                    ),
                ));
            }
        }

        // 6. Footprints
        for (fp_key, fp) in &self.footprints {
            let base = format!("footprints.{fp_key}");
            if fp_key.trim().is_empty() || fp.name.trim().is_empty() {
                out.push(DfError::invalid(
                    format!("{base}.name"),
                    "footprint key and name must not be empty",
                ));
            }
            if let Some(c) = &fp.courtyard {
                if !c.min_x.is_finite()
                    || !c.min_y.is_finite()
                    || !c.max_x.is_finite()
                    || !c.max_y.is_finite()
                    || c.max_x <= c.min_x
                    || c.max_y <= c.min_y
                {
                    out.push(DfError::invalid(
                        format!("{base}.courtyard"),
                        "courtyard must have finite min < max on both X and Y",
                    ));
                }
            }
            for (pi, pad) in fp.pads.iter().enumerate() {
                let pbase = format!("{base}.pads[{pi}]");
                if !pad.x.is_finite() || !pad.y.is_finite() || !pad.rot.is_finite() {
                    out.push(DfError::invalid(
                        format!("{pbase}.x"),
                        "pad position and rotation must be finite",
                    ));
                }
                if !pad.w.is_finite() || !pad.h.is_finite() || pad.w <= 0.0 || pad.h <= 0.0 {
                    out.push(DfError::invalid(
                        format!("{pbase}.w"),
                        format!(
                            "pad dimensions must be finite and > 0 mm (got {}, {})",
                            pad.w, pad.h
                        ),
                    ));
                }
                match pad.kind {
                    PadKind::Smd => {
                        if let Some(d) = pad.drill {
                            if !d.is_finite() || d < 0.0 {
                                out.push(DfError::invalid(
                                    format!("{pbase}.drill"),
                                    "SMD pad drill must be None or >= 0",
                                ));
                            }
                        }
                    }
                    PadKind::ThruHole | PadKind::NpThruHole => match pad.drill {
                        Some(d) if d.is_finite() && d > 0.0 => {
                            let min_dim = pad.w.min(pad.h);
                            if pad.kind == PadKind::ThruHole && d >= min_dim + 1e-9 {
                                out.push(DfError::invalid(
                                    format!("{pbase}.drill"),
                                    format!(
                                        "thru_hole drill ({d} mm) must be smaller than pad size ({min_dim} mm)"
                                    ),
                                ));
                            }
                        }
                        _ => out.push(DfError::invalid(
                            format!("{pbase}.drill"),
                            "thru_hole / np_thru_hole pad requires finite drill > 0",
                        )),
                    },
                }
                if let Some(rr) = pad.roundrect_ratio {
                    if !rr.is_finite() || !(0.0..=0.5).contains(&rr) {
                        out.push(DfError::invalid(
                            format!("{pbase}.roundrect_ratio"),
                            format!("must be in [0.0, 0.5] (got {rr})"),
                        ));
                    }
                }
                for (li, l) in pad.layers.iter().enumerate() {
                    if !is_valid_pad_layer(l) {
                        out.push(DfError::invalid(
                            format!("{pbase}.layers[{li}]"),
                            format!("unsupported pad layer '{l}'"),
                        ));
                    }
                }
            }
            for (gi, g) in fp.graphics.iter().enumerate() {
                let gbase = format!("{base}.graphics[{gi}]");
                if !is_known_layer(&g.layer) {
                    out.push(DfError::invalid(
                        format!("{gbase}.layer"),
                        format!("unknown layer '{}'", g.layer),
                    ));
                }
                if !g.width.is_finite() || g.width <= 0.0 {
                    out.push(DfError::invalid(
                        format!("{gbase}.width"),
                        format!(
                            "graphic stroke width must be finite and > 0 (got {})",
                            g.width
                        ),
                    ));
                }
                if let Some(a) = g.a {
                    if !is_finite_pt(a) {
                        out.push(DfError::invalid(
                            format!("{gbase}.a"),
                            "graphic start point must be finite",
                        ));
                    }
                }
                if let Some(b) = g.b {
                    if !is_finite_pt(b) {
                        out.push(DfError::invalid(
                            format!("{gbase}.b"),
                            "graphic end point must be finite",
                        ));
                    }
                }
                if let Some(c) = g.center {
                    if !is_finite_pt(c) {
                        out.push(DfError::invalid(
                            format!("{gbase}.center"),
                            "graphic center must be finite",
                        ));
                    }
                }
                if let Some(r) = g.radius {
                    if !r.is_finite() || r <= 0.0 {
                        out.push(DfError::invalid(
                            format!("{gbase}.radius"),
                            format!("graphic radius must be finite and > 0 (got {r})"),
                        ));
                    }
                }
                if let Some(pi) = g.poly.iter().position(|&pt| !is_finite_pt(pt)) {
                    out.push(DfError::invalid(
                        format!("{gbase}.poly[{pi}]"),
                        "graphic polygon point must be finite",
                    ));
                }
            }
        }

        // 7. Parts
        let mut seen_refdes: BTreeSet<String> = BTreeSet::new();
        for (i, part) in self.parts.iter().enumerate() {
            let base = format!("parts[{i}]");
            check_id(format!("{base}.id"), &part.id, &mut out);
            let refdes = part.refdes.trim();
            if refdes.is_empty() {
                out.push(DfError::invalid(
                    format!("{base}.refdes"),
                    "refdes must not be empty",
                ));
            } else if !seen_refdes.insert(refdes.to_ascii_lowercase()) {
                out.push(DfError::invalid(
                    format!("{base}.refdes"),
                    format!("duplicate refdes '{}'", part.refdes),
                ));
            }
            if !self.footprints.contains_key(&part.footprint_ref) {
                out.push(DfError::invalid(
                    format!("{base}.footprint_ref"),
                    format!(
                        "footprint '{}' not found in document footprints map",
                        part.footprint_ref
                    ),
                ));
            }
            if !part.x.is_finite() || !part.y.is_finite() || !part.rot.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.x"),
                    "part x, y, and rot must be finite",
                ));
            }
            for (pad_num, net_name) in &part.pad_nets {
                let tn = net_name.trim();
                if !tn.is_empty() && !net_names_ci.contains(&tn.to_ascii_lowercase()) {
                    out.push(DfError::invalid(
                        format!("{base}.pad_nets.{pad_num}"),
                        format!("references undefined net '{net_name}'"),
                    ));
                }
            }
        }

        // 8. Tracks
        for (i, tr) in self.tracks.iter().enumerate() {
            let base = format!("tracks[{i}]");
            check_id(format!("{base}.id"), &tr.id, &mut out);
            if !is_copper_layer(&tr.layer) || (!cu_set.is_empty() && !cu_set.contains(&tr.layer)) {
                out.push(DfError::invalid(
                    format!("{base}.layer"),
                    format!(
                        "layer '{}' is not an active copper layer of this stackup ({cu_names:?})",
                        tr.layer
                    ),
                ));
            }
            if !tr.width.is_finite() || tr.width <= 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.width"),
                    format!("track width must be finite and > 0 mm (got {})", tr.width),
                ));
            }
            if !is_finite_pt(tr.a) || !is_finite_pt(tr.b) {
                out.push(DfError::invalid(
                    format!("{base}.a"),
                    "track endpoints must be finite",
                ));
            }
            if let Some(mid) = tr.arc_mid {
                if let Err(e) = sample_arc_points(tr.a, mid, tr.b, 4) {
                    out.push(DfError::invalid(format!("{base}.arc_mid"), e));
                }
            }
            let tn = tr.net.trim();
            if !tn.is_empty() && !net_names_ci.contains(&tn.to_ascii_lowercase()) {
                out.push(DfError::invalid(
                    format!("{base}.net"),
                    format!("track references undefined net '{}'", tr.net),
                ));
            }
        }

        // 9. Vias
        for (i, via) in self.vias.iter().enumerate() {
            let base = format!("vias[{i}]");
            check_id(format!("{base}.id"), &via.id, &mut out);
            if !via.x.is_finite() || !via.y.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.x"),
                    "via coordinates must be finite",
                ));
            }
            if !via.drill.is_finite() || via.drill <= 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.drill"),
                    format!("via drill must be finite and > 0 mm (got {})", via.drill),
                ));
            }
            if !via.dia.is_finite() || via.dia <= via.drill {
                out.push(DfError::invalid(
                    format!("{base}.dia"),
                    format!(
                        "via diameter ({} mm) must be finite and > drill ({} mm)",
                        via.dia, via.drill
                    ),
                ));
            }
            if !is_copper_layer(&via.from) || (!cu_set.is_empty() && !cu_set.contains(&via.from)) {
                out.push(DfError::invalid(
                    format!("{base}.from"),
                    format!(
                        "via 'from' layer '{}' is not in stackup copper layers",
                        via.from
                    ),
                ));
            }
            if !is_copper_layer(&via.to) || (!cu_set.is_empty() && !cu_set.contains(&via.to)) {
                out.push(DfError::invalid(
                    format!("{base}.to"),
                    format!(
                        "via 'to' layer '{}' is not in stackup copper layers",
                        via.to
                    ),
                ));
            }
            if via.from == via.to {
                out.push(DfError::invalid(
                    format!("{base}.to"),
                    format!(
                        "via 'from' and 'to' layers must differ (both '{}')",
                        via.from
                    ),
                ));
            }
            let tn = via.net.trim();
            if !tn.is_empty() && !net_names_ci.contains(&tn.to_ascii_lowercase()) {
                out.push(DfError::invalid(
                    format!("{base}.net"),
                    format!("via references undefined net '{}'", via.net),
                ));
            }
        }

        // 10. Zones
        for (i, z) in self.zones.iter().enumerate() {
            let base = format!("zones[{i}]");
            check_id(format!("{base}.id"), &z.id, &mut out);
            if !is_copper_layer(&z.layer) || (!cu_set.is_empty() && !cu_set.contains(&z.layer)) {
                out.push(DfError::invalid(
                    format!("{base}.layer"),
                    format!("zone layer '{}' is not an active copper layer", z.layer),
                ));
            }
            if let Err(e) = is_simple_polygon(&z.poly) {
                out.push(DfError::invalid(format!("{base}.poly"), e));
            }
            if !z.clearance.is_finite() || z.clearance < 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.clearance"),
                    format!(
                        "zone clearance must be finite and >= 0 (got {})",
                        z.clearance
                    ),
                ));
            }
            if !z.min_width.is_finite() || z.min_width <= 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.min_width"),
                    format!(
                        "zone min_width must be finite and > 0 (got {})",
                        z.min_width
                    ),
                ));
            }
            if !z.thermal.gap.is_finite() || z.thermal.gap <= 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.thermal.gap"),
                    format!("thermal gap must be finite and > 0 (got {})", z.thermal.gap),
                ));
            }
            if !z.thermal.spoke.is_finite() || z.thermal.spoke <= 0.0 {
                out.push(DfError::invalid(
                    format!("{base}.thermal.spoke"),
                    format!(
                        "thermal spoke must be finite and > 0 (got {})",
                        z.thermal.spoke
                    ),
                ));
            }
            let tn = z.net.trim();
            if !tn.is_empty() && !net_names_ci.contains(&tn.to_ascii_lowercase()) {
                out.push(DfError::invalid(
                    format!("{base}.net"),
                    format!("zone references undefined net '{}'", z.net),
                ));
            }
            if let Some(fill_polys) = &z.fill {
                for (fi, poly) in fill_polys.iter().enumerate() {
                    if poly.iter().any(|&pt| !is_finite_pt(pt)) {
                        out.push(DfError::invalid(
                            format!("{base}.fill[{fi}]"),
                            "zone fill polygon coordinates must be finite",
                        ));
                    }
                }
            }
        }

        // 11. Texts & Dimensions
        for (i, t) in self.texts.iter().enumerate() {
            let base = format!("texts[{i}]");
            check_id(format!("{base}.id"), &t.id, &mut out);
            if !is_known_layer(&t.layer) {
                out.push(DfError::invalid(
                    format!("{base}.layer"),
                    format!("unknown layer '{}'", t.layer),
                ));
            }
            if !t.x.is_finite() || !t.y.is_finite() || !t.rot.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.x"),
                    "text position and rotation must be finite",
                ));
            }
            if !t.size.is_finite()
                || t.size <= 0.0
                || !t.thickness.is_finite()
                || t.thickness <= 0.0
            {
                out.push(DfError::invalid(
                    format!("{base}.size"),
                    "text size and thickness must be finite and > 0 mm",
                ));
            }
        }
        for (i, d) in self.dims.iter().enumerate() {
            let base = format!("dims[{i}]");
            check_id(format!("{base}.id"), &d.id, &mut out);
            if !is_known_layer(&d.layer) {
                out.push(DfError::invalid(
                    format!("{base}.layer"),
                    format!("unknown layer '{}'", d.layer),
                ));
            }
            if !is_finite_pt(d.a) || !is_finite_pt(d.b) || !d.offset.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.a"),
                    "dimension endpoints and offset must be finite",
                ));
            }
        }

        // 12. Embedded schematic
        for (i, sym) in self.schematic.symbols.iter().enumerate() {
            let base = format!("schematic.symbols[{i}]");
            check_id(format!("{base}.id"), &sym.id, &mut out);
            if !sym.x.is_finite() || !sym.y.is_finite() || !sym.rot.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.x"),
                    "schematic symbol coordinates must be finite",
                ));
            }
            for (pi, p) in sym.pins.iter().enumerate() {
                if !p.x.is_finite() || !p.y.is_finite() {
                    out.push(DfError::invalid(
                        format!("{base}.pins[{pi}].x"),
                        "schematic pin coordinates must be finite",
                    ));
                }
            }
        }
        for (i, w) in self.schematic.wires.iter().enumerate() {
            let base = format!("schematic.wires[{i}]");
            check_id(format!("{base}.id"), &w.id, &mut out);
            if !is_finite_pt(w.a) || !is_finite_pt(w.b) {
                out.push(DfError::invalid(
                    format!("{base}.a"),
                    "schematic wire endpoints must be finite",
                ));
            }
        }
        for (i, lbl) in self.schematic.labels.iter().enumerate() {
            let base = format!("schematic.labels[{i}]");
            check_id(format!("{base}.id"), &lbl.id, &mut out);
            if !lbl.x.is_finite() || !lbl.y.is_finite() || !lbl.rot.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.x"),
                    "schematic label coordinates must be finite",
                ));
            }
        }

        // 13. DRC/ERC Waivers (each waiver requires a unique id, fingerprint, and rationale)
        for (i, w) in self.drc_waivers.iter().enumerate() {
            let base = format!("drc_waivers[{i}]");
            check_id(format!("{base}.id"), &w.id, &mut out);
            if w.fingerprint.trim().is_empty() {
                out.push(DfError::invalid(
                    format!("{base}.fingerprint"),
                    "waiver fingerprint must not be empty",
                ));
            }
            if w.reason.trim().is_empty() {
                out.push(DfError::invalid(
                    format!("{base}.reason"),
                    "waiver reason must not be empty",
                ));
            }
        }

        out
    }

    /// Validates this document, returning `Ok(())` or all structured [`DfError`] issues.
    pub fn validate(&self) -> Result<(), Vec<DfError>> {
        let issues = self.validate_issues();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(issues)
        }
    }

    /// Computes a lightweight summary of this document (never panics even on invalid outlines).
    pub fn summary(&self) -> PcbDocSummary {
        let (width_mm, height_mm) = match outline_segments_to_ccw_polygon(&self.board.outline, 8) {
            Ok(poly) => {
                let (mut mn_x, mut mn_y) = (f64::INFINITY, f64::INFINITY);
                let (mut mx_x, mut mx_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                for &[x, y] in &poly {
                    mn_x = mn_x.min(x);
                    mn_y = mn_y.min(y);
                    mx_x = mx_x.max(x);
                    mx_y = mx_y.max(y);
                }
                if mn_x.is_finite() {
                    ((mx_x - mn_x).max(0.0), (mx_y - mn_y).max(0.0))
                } else {
                    (0.0, 0.0)
                }
            }
            Err(_) => (0.0, 0.0),
        };
        PcbDocSummary {
            schema: self.schema.clone(),
            name: self.name.clone(),
            copper_layers: self.board.stackup.copper_layer_names().len(),
            thickness_mm: self.board.thickness_mm,
            width_mm,
            height_mm,
            nets: self.nets.len(),
            parts: self.parts.len(),
            footprints: self.footprints.len(),
            pads: self.total_pad_count(),
            tracks: self.tracks.len(),
            vias: self.vias.len(),
            zones: self.zones.len(),
            texts: self.texts.len(),
            dims: self.dims.len(),
            schematic_symbols: self.schematic.symbols.len(),
        }
    }

    /// Creates a new empty rectangular PCB document (`layers` must be `2` or `4`).
    pub fn new_empty(
        name: impl Into<String>,
        width_mm: f64,
        height_mm: f64,
        layers: usize,
    ) -> Result<Self, Vec<DfError>> {
        let name = name.into();
        let mut issues = Vec::new();
        if name.trim().is_empty() {
            issues.push(DfError::invalid("name", "board name must not be empty"));
        }
        if !width_mm.is_finite() || !(5.0..=MAX_BOARD_EXTENT_MM).contains(&width_mm) {
            issues.push(DfError::invalid(
                "width_mm",
                format!("must be in [5.0, {MAX_BOARD_EXTENT_MM}] mm (got {width_mm})"),
            ));
        }
        if !height_mm.is_finite() || !(5.0..=MAX_BOARD_EXTENT_MM).contains(&height_mm) {
            issues.push(DfError::invalid(
                "height_mm",
                format!("must be in [5.0, {MAX_BOARD_EXTENT_MM}] mm (got {height_mm})"),
            ));
        }
        let stackup_cfg = match layers {
            2 => standard_2layer_fr4_stackup(),
            4 => standard_4layer_fr4_stackup(),
            other => {
                issues.push(DfError::invalid(
                    "layers",
                    format!("supported copper layer counts are 2 or 4 (got {other})"),
                ));
                standard_2layer_fr4_stackup()
            }
        };
        if !issues.is_empty() {
            return Err(issues);
        }

        let doc = Self {
            schema: PCB_DOC_SCHEMA.to_string(),
            name,
            board: DocBoard {
                outline: rect_outline_segments([0.0, 0.0], width_mm, height_mm, 0.0),
                cutouts: Vec::new(),
                thickness_mm: stackup_cfg.total_thickness_mm(),
                stackup: DocStackup::from_stackup_config(&stackup_cfg),
                extra: BTreeMap::new(),
            },
            rules: DocRules::default(),
            nets: vec![DocNet {
                id: "net-1".to_string(),
                name: "GND".to_string(),
                class: "default".to_string(),
                extra: BTreeMap::new(),
            }],
            parts: Vec::new(),
            footprints: BTreeMap::new(),
            tracks: Vec::new(),
            vias: Vec::new(),
            zones: Vec::new(),
            texts: Vec::new(),
            dims: Vec::new(),
            schematic: DocSchematic::default(),
            drc_waivers: Vec::new(),
            extra: BTreeMap::new(),
        };
        doc.validate()?;
        Ok(doc)
    }

    /// Converts legacy [`Board`], [`Placement`], and optional [`RoutedBoard`] into a `PcbDoc`.
    pub fn from_legacy(
        board: &Board,
        placement: &Placement,
        routed: Option<&RoutedBoard>,
    ) -> Result<Self, Vec<DfError>> {
        let bcfg = board.config();
        let stackup = DocStackup::from_stackup_config(&bcfg.stackup);
        let cu_names = stackup.copper_layer_names();
        let total_cu = cu_names.len().max(1);
        let pad_dia_mm = routed
            .map(|r| 2.0 * r.pad_radius_mm)
            .unwrap_or(0.50)
            .max(0.20);

        // Outline & cutouts
        let outline = board_outline_to_segments(&bcfg.outline);
        let cutouts: Vec<DocCutout> = bcfg
            .cutouts
            .iter()
            .enumerate()
            .map(|(i, c)| match c {
                BoardCutout::Hole {
                    id,
                    center_mm,
                    diameter_mm,
                    plated,
                } => {
                    let cid = if id.trim().is_empty() {
                        format!("cut-{}", i + 1)
                    } else {
                        format!("cut-{}-{}", i + 1, id.trim())
                    };
                    DocCutout::hole(cid, *center_mm, *diameter_mm, *plated)
                }
                BoardCutout::Slot {
                    id,
                    origin_mm,
                    width_mm,
                    height_mm,
                } => {
                    let cid = if id.trim().is_empty() {
                        format!("cut-{}", i + 1)
                    } else {
                        format!("cut-{}-{}", i + 1, id.trim())
                    };
                    DocCutout::slot(cid, *origin_mm, *width_mm, *height_mm)
                }
                BoardCutout::Polygon { id, points_mm } => {
                    let cid = if id.trim().is_empty() {
                        format!("cut-{}", i + 1)
                    } else {
                        format!("cut-{}-{}", i + 1, id.trim())
                    };
                    DocCutout::polygon(cid, points_mm.clone())
                }
            })
            .collect();

        // Rules & Nets
        let rules = DocRules::from_design_rules(&bcfg.design_rules);
        let mut net_names_seen: BTreeSet<String> = BTreeSet::new();
        let mut nets: Vec<DocNet> = Vec::new();
        let mut ensure_net = |raw_name: &str| {
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                return;
            }
            if net_names_seen.insert(trimmed.to_ascii_lowercase()) {
                let eff = bcfg.effective_net_rules(trimmed);
                nets.push(DocNet {
                    id: format!("net-{}", nets.len() + 1),
                    name: trimmed.to_string(),
                    class: eff.class_name,
                    extra: BTreeMap::new(),
                });
            }
        };
        for n in &placement.nets {
            ensure_net(&n.name);
        }
        if let Some(rb) = routed {
            for t in &rb.traces {
                ensure_net(&t.net);
            }
            for v in &rb.vias {
                ensure_net(&v.net);
            }
        }

        // Build pin->net lookup per refdes
        let mut refdes_pad_nets: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for net in &placement.nets {
            for (refdes, pin) in &net.pins {
                refdes_pad_nets
                    .entry(refdes.clone())
                    .or_default()
                    .insert(pin.clone(), net.name.clone());
            }
        }

        // Deduplicate footprints by package + geometry signature
        let mut footprints: BTreeMap<String, DocFootprint> = BTreeMap::new();
        let mut parts: Vec<DocPart> = Vec::with_capacity(placement.components.len());
        for (i, comp) in placement.components.iter().enumerate() {
            let candidate = DocFootprint::from_component_footprint(&comp.footprint, pad_dia_mm);
            let base_key = if comp.footprint.package.trim().is_empty() {
                format!("FP_{}", comp.refdes)
            } else {
                comp.footprint.package.trim().to_string()
            };
            let fp_ref = if let Some(existing) = footprints.get(&base_key) {
                if *existing == candidate {
                    base_key
                } else {
                    let unique = format!("{base_key}_{}", comp.refdes);
                    footprints.insert(unique.clone(), candidate);
                    unique
                }
            } else {
                footprints.insert(base_key.clone(), candidate);
                base_key
            };

            let pad_nets = refdes_pad_nets
                .get(&comp.refdes)
                .cloned()
                .unwrap_or_default();
            parts.push(DocPart {
                id: format!("part-{}", i + 1),
                refdes: comp.refdes.clone(),
                value: String::new(),
                mpn: String::new(),
                footprint_ref: fp_ref,
                x: comp.position_mm[0],
                y: comp.position_mm[1],
                rot: comp.rotation_deg,
                side: comp.side,
                locked: comp.locked,
                model3d: None,
                datasheet: None,
                pad_nets,
                pin_types: BTreeMap::new(),
                extra: BTreeMap::new(),
            });
        }

        // Tracks and Vias
        let mut tracks = Vec::new();
        let mut vias = Vec::new();
        if let Some(rb) = routed {
            for (i, seg) in rb.traces.iter().enumerate() {
                let layer = cu_names
                    .get(seg.layer)
                    .cloned()
                    .unwrap_or_else(|| canonical_copper_name(seg.layer, total_cu));
                tracks.push(DocTrack {
                    id: format!("trk-{}", i + 1),
                    net: seg.net.clone(),
                    layer,
                    width: seg.width_mm,
                    a: seg.start_mm,
                    b: seg.end_mm,
                    arc_mid: None,
                    extra: BTreeMap::new(),
                });
            }
            for (i, v) in rb.vias.iter().enumerate() {
                let from = cu_names
                    .get(v.from_layer)
                    .cloned()
                    .unwrap_or_else(|| canonical_copper_name(v.from_layer, total_cu));
                let to = cu_names
                    .get(v.to_layer)
                    .cloned()
                    .unwrap_or_else(|| canonical_copper_name(v.to_layer, total_cu));
                vias.push(DocVia {
                    id: format!("via-{}", i + 1),
                    net: v.net.clone(),
                    x: v.position_mm[0],
                    y: v.position_mm[1],
                    drill: v.drill_mm,
                    dia: v.diameter_mm,
                    from,
                    to,
                    extra: BTreeMap::new(),
                });
            }
        }

        let name = if bcfg.name.trim().is_empty() {
            "DetForge PCB".to_string()
        } else {
            bcfg.name.clone()
        };

        let doc = Self {
            schema: PCB_DOC_SCHEMA.to_string(),
            name,
            board: DocBoard {
                outline,
                cutouts,
                thickness_mm: bcfg.total_thickness_mm(),
                stackup,
                extra: BTreeMap::new(),
            },
            rules,
            nets,
            parts,
            footprints,
            tracks,
            vias,
            zones: Vec::new(),
            texts: Vec::new(),
            dims: Vec::new(),
            schematic: DocSchematic::default(),
            drc_waivers: Vec::new(),
            extra: BTreeMap::new(),
        };
        doc.validate()?;
        Ok(doc)
    }

    /// Builds a validated `PcbDoc` from the built-in LYSO SiPM + Fast TIA carrier board
    /// (`layers` = `2` or `4`, optionally pre-routed with A*).
    pub fn from_tia_carrier(layers: usize, routed: bool) -> Result<Self, Vec<DfError>> {
        let base_2l = sipm_tia_carrier_board()?;
        let board = match layers {
            2 => base_2l,
            4 => {
                let mut cfg = base_2l.config().clone();
                cfg.name = "LYSO SiPM + Fast TIA 4-Layer Carrier".to_string();
                cfg.stackup = standard_4layer_fr4_stackup();
                Board::new(cfg)?
            }
            other => {
                return Err(vec![DfError::invalid(
                    "layers",
                    format!("TIA carrier supports 2 or 4 layers (got {other})"),
                )]);
            }
        };
        let mut placement = sipm_tia_carrier_placement_template()?;
        let bodies = apply_library_geometry(&mut placement);
        // The library SiPM has its anode on the left; turned round, the cathode faces the bias parts
        placement
            .rotate_component("D_SIPM", 180.0)
            .map_err(|e| vec![e])?;
        let routed_board = if routed {
            let mut rcfg = RouterConfig::astar();
            if layers == 4 {
                rcfg.routable_layers = vec![0, 3];
            }
            Some(route_board(&board, &placement, &rcfg)?)
        } else {
            None
        };
        let mut doc = Self::from_legacy(&board, &placement, routed_board.as_ref())?;
        // Explicit no-connect pads on the built-in TIA carrier example: keeps intentional unused
        // package pins distinct from accidental missing net assignments during ERC.
        const TIA_CARRIER_EXPLICIT_NC_PADS: &[(&str, &str)] = &[
            ("X_TIA", "1"),
            ("X_TIA", "5"),
            ("X_TIA", "7"),
            ("D_SIPM", "NC1"),
            ("D_SIPM", "NC2"),
        ];
        for part in &mut doc.parts {
            if let Some(body) = bodies.get(&part.refdes) {
                for &(nc_refdes, nc_pad) in TIA_CARRIER_EXPLICIT_NC_PADS {
                    if part.refdes == nc_refdes
                        && body.pads.iter().any(|p| p.num == nc_pad)
                        && !part.pad_nets.contains_key(nc_pad)
                    {
                        part.pin_types
                            .entry(nc_pad.to_string())
                            .or_insert(ErcPinType::NoConnect);
                    }
                }
                doc.footprints
                    .insert(part.footprint_ref.clone(), body.clone());
            }
        }
        doc.validate()?;
        Ok(doc)
    }

    /// Builds a validated `PcbDoc` for the generic TLV3501 fast comparator example board
    /// (`50 x 30 mm`, 2-layer FR-4, generic single-supply application with embedded schematic,
    /// SMA input, threshold trimmer, supply decoupling, and solid bottom-layer GND pour).
    pub fn from_fast_comparator(routed: bool) -> Result<Self, Vec<DfError>> {
        crate::example_comparator::build_fast_comparator(routed)
    }

    /// Converts a parsed SPICE [`Schematic`] into a placed, validated `PcbDoc` including its
    /// embedded `schematic` block (symbols, wires, labels).
    pub fn from_schematic(
        sch: &Schematic,
        width_mm: Option<f64>,
        height_mm: Option<f64>,
    ) -> Result<Self, Vec<DfError>> {
        validate_optional_board_dims(width_mm, height_mm)?;
        if sch.components.len() > MAX_NETLIST_COMPONENTS {
            return Err(vec![DfError::invalid(
                "netlist",
                format!(
                    "circuit element count ({}) exceeds maximum allowed limit ({MAX_NETLIST_COMPONENTS})",
                    sch.components.len()
                ),
            )]);
        }
        let total_pins: usize = sch.components.iter().map(|c| c.pins.len()).sum();
        if total_pins > MAX_DOC_PADS {
            return Err(vec![DfError::invalid(
                "netlist",
                format!(
                    "total netlist pin count ({total_pins}) exceeds maximum allowed pad limit ({MAX_DOC_PADS})"
                ),
            )]);
        }

        let mut placement = Placement::from_schematic(sch)?;
        let n = placement.components.len();
        let cols = (n as f64).sqrt().ceil().max(1.0) as usize;
        let rows = if n == 0 { 1 } else { n.div_ceil(cols) };

        let max_w = placement
            .components
            .iter()
            .map(|c| c.footprint.width_mm)
            .fold(4.0_f64, f64::max);
        let max_h = placement
            .components
            .iter()
            .map(|c| c.footprint.height_mm)
            .fold(4.0_f64, f64::max);
        let cell_x = max_w + 4.0;
        let cell_y = max_h + 4.0;
        let margin = 5.0;

        let auto_w = ((cols as f64) * cell_x + 2.0 * margin).max(40.0);
        let auto_h = ((rows as f64) * cell_y + 2.0 * margin).max(30.0);
        let board_w = width_mm.unwrap_or(auto_w);
        let board_h = height_mm.unwrap_or(auto_h);

        if !board_w.is_finite() || !(5.0..=MAX_BOARD_EXTENT_MM).contains(&board_w) {
            return Err(vec![DfError::invalid(
                "width_mm",
                format!("must be in [5.0, {MAX_BOARD_EXTENT_MM}] mm (got {board_w})"),
            )]);
        }
        if !board_h.is_finite() || !(5.0..=MAX_BOARD_EXTENT_MM).contains(&board_h) {
            return Err(vec![DfError::invalid(
                "height_mm",
                format!("must be in [5.0, {MAX_BOARD_EXTENT_MM}] mm (got {board_h})"),
            )]);
        }

        // Deterministic grid placement strictly inside board bounds
        let inner_w = (board_w - 2.0 * margin).max(2.0);
        let inner_h = (board_h - 2.0 * margin).max(2.0);
        let step_x = inner_w / (cols as f64);
        let step_y = inner_h / (rows as f64);
        for (idx, comp) in placement.components.iter_mut().enumerate() {
            let r = idx / cols;
            let c = idx % cols;
            comp.position_mm = [
                margin + ((c as f64) + 0.5) * step_x,
                margin + ((r as f64) + 0.5) * step_y,
            ];
            comp.rotation_deg = 0.0;
            comp.side = BoardSide::Top;
        }

        let title = if sch.title.trim().is_empty() {
            "Netlist PCB".to_string()
        } else {
            sch.title.trim().to_string()
        };
        let board = Board::new(PcbBoardConfig {
            name: title,
            stackup: standard_2layer_fr4_stackup(),
            outline: BoardOutline::Rectangle {
                origin_mm: [0.0, 0.0],
                width_mm: board_w,
                height_mm: board_h,
                corner_radius_mm: 0.0,
            },
            cutouts: Vec::new(),
            design_rules: standard_design_rules(),
        })?;

        let mut doc = Self::from_legacy(&board, &placement, None)?;

        // Copy component values & build embedded schematic representation
        let part_idx_by_refdes: BTreeMap<String, usize> = doc
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| (p.refdes.clone(), i))
            .collect();
        let mut symbols = Vec::with_capacity(sch.components.len());
        for (idx, comp) in sch.components.iter().enumerate() {
            let id = format!("sym-{}", idx + 1);
            let fp_ref = if let Some(&pi) = part_idx_by_refdes.get(&comp.refdes) {
                let part = &mut doc.parts[pi];
                part.value = comp.value.clone();
                part.extra
                    .insert(SCH_LINK_KEY.to_string(), Value::String(id.clone()));
                part.footprint_ref.clone()
            } else {
                String::new()
            };
            let layout = symbol_pin_layout(comp.pins.len());
            let pins = comp.pins.iter().zip(layout).map(|(pin, at)| DocSchPin {
                num: pin.name.clone(),
                name: pin.name.clone(),
                x: at[0],
                y: at[1],
                net: pin.net.clone(),
                pin_type: None,
                extra: BTreeMap::new(),
            });
            symbols.push(DocSchSymbol {
                id,
                refdes: comp.refdes.clone(),
                value: comp.value.clone(),
                kind: format!("{:?}", comp.kind),
                footprint_ref: fp_ref,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                pins: pins.collect(),
                extra: BTreeMap::new(),
            });
        }
        // Every pin gets a short labelled wire, so the drawing itself shows the nets
        arrange_symbols(&mut symbols, 25.4);
        let mut drawn: BTreeMap<String, usize> = BTreeMap::new();
        let (wires, labels) = draw_stubs(&symbols, |prefix| {
            let n = drawn.entry(prefix.to_string()).or_insert(0);
            *n += 1;
            format!("{prefix}-{n}")
        });
        doc.schematic = DocSchematic {
            symbols,
            wires,
            labels,
            extra: BTreeMap::new(),
        };

        doc.validate()?;
        Ok(doc)
    }

    /// Parses a SPICE netlist string and converts it into a validated `PcbDoc`.
    pub fn from_netlist(
        netlist_text: &str,
        width_mm: Option<f64>,
        height_mm: Option<f64>,
    ) -> Result<Self, Vec<DfError>> {
        validate_optional_board_dims(width_mm, height_mm)?;
        if netlist_text.len() > MAX_NETLIST_BYTES {
            return Err(vec![DfError::invalid(
                "netlist",
                format!(
                    "SPICE netlist length ({} bytes) exceeds maximum allowed limit ({MAX_NETLIST_BYTES} bytes)",
                    netlist_text.len()
                ),
            )]);
        }
        if netlist_text.trim().is_empty() {
            return Err(vec![DfError::invalid(
                "netlist",
                "SPICE netlist text must not be empty",
            )]);
        }
        let sch = parse_netlist(netlist_text).map_err(|e| {
            vec![DfError::invalid(
                "netlist",
                format!("SPICE parse error: {e}"),
            )]
        })?;
        if sch.components.is_empty() {
            return Err(vec![DfError::invalid(
                "netlist",
                "SPICE netlist contains no top-level circuit elements",
            )]);
        }
        Self::from_schematic(&sch, width_mm, height_mm)
    }

    /// Converts this `PcbDoc` into the validated legacy `(Board, Placement, RoutedBoard)` triple
    /// so all existing DRC, routing, parasitic extraction, SVG, Gerber, and KiCad engines run
    /// directly on `detforge.pcb/v2` documents.
    pub fn to_legacy_pipeline(&self) -> Result<(Board, Placement, RoutedBoard), Vec<DfError>> {
        self.validate()?;

        // 1. Board
        let outline_poly = outline_segments_to_ccw_polygon(&self.board.outline, 12)
            .map_err(|e| vec![DfError::invalid("board.outline", e)])?;
        let mut cutouts = Vec::with_capacity(self.board.cutouts.len());
        for c in &self.board.cutouts {
            cutouts.push(c.to_board_cutout().map_err(|e| vec![e])?);
        }
        let board = Board::new(PcbBoardConfig {
            name: self.name.clone(),
            stackup: self
                .board
                .stackup
                .to_stackup_config(Some(self.board.thickness_mm)),
            outline: BoardOutline::Polygon {
                points_mm: outline_poly,
            },
            cutouts,
            design_rules: self.rules.to_design_rules(&self.nets),
        })?;

        // 2. Placement & effective pad radius
        let mut placed = Vec::with_capacity(self.parts.len());
        let mut min_pad_half = f64::INFINITY;
        let mut net_pins: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for net in &self.nets {
            net_pins.entry(net.name.clone()).or_default();
        }
        let net_canonical: BTreeMap<String, String> = self
            .nets
            .iter()
            .map(|n| (n.name.to_ascii_lowercase(), n.name.clone()))
            .collect();

        for part in &self.parts {
            let fp = self.footprints.get(&part.footprint_ref).ok_or_else(|| {
                vec![DfError::invalid(
                    format!("parts.{}.footprint_ref", part.refdes),
                    format!("missing footprint '{}'", part.footprint_ref),
                )]
            })?;
            for pad in &fp.pads {
                if pad.kind != PadKind::NpThruHole {
                    min_pad_half = min_pad_half.min(0.5 * pad.w.min(pad.h));
                }
            }
            for (pad_num, net_name) in &part.pad_nets {
                let tn = net_name.trim();
                if tn.is_empty() {
                    continue;
                }
                let canon = net_canonical
                    .get(&tn.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| tn.to_string());
                net_pins
                    .entry(canon)
                    .or_default()
                    .push((part.refdes.clone(), pad_num.clone()));
            }
            placed.push(PlacedComponent {
                refdes: part.refdes.clone(),
                position_mm: [part.x, part.y],
                rotation_deg: part.rot,
                side: part.side,
                locked: part.locked,
                footprint: fp.to_component_footprint(),
            });
        }

        let placement_nets: Vec<PlacementNet> = self
            .nets
            .iter()
            .filter_map(|n| {
                let pins = net_pins.get(&n.name).cloned().unwrap_or_default();
                if pins.is_empty() {
                    return None;
                }
                Some(PlacementNet {
                    name: n.name.clone(),
                    is_ground: is_ground(&n.name),
                    weight: 1.0,
                    pins,
                })
            })
            .collect();
        let placement = Placement::new(placed, placement_nets)?;

        // 3. RoutedBoard (straight & tessellated arc tracks + vias)
        let pad_radius_mm = if min_pad_half.is_finite() {
            min_pad_half.clamp(0.10, 0.25)
        } else {
            0.25
        };

        let mut traces: Vec<TraceSegment> = Vec::with_capacity(self.tracks.len());
        for (i, tr) in self.tracks.iter().enumerate() {
            let layer_idx = self.board.stackup.copper_index(&tr.layer).ok_or_else(|| {
                vec![DfError::invalid(
                    format!("tracks[{i}].layer"),
                    format!("layer '{}' not found in stackup", tr.layer),
                )]
            })?;
            if let Some(mid) = tr.arc_mid {
                let pts = sample_arc_points(tr.a, mid, tr.b, 8)
                    .map_err(|e| vec![DfError::invalid(format!("tracks[{i}].arc_mid"), e)])?;
                for seg_pts in pts.windows(2) {
                    traces.push(TraceSegment {
                        net: tr.net.clone(),
                        layer: layer_idx,
                        start_mm: seg_pts[0],
                        end_mm: seg_pts[1],
                        width_mm: tr.width,
                    });
                }
            } else {
                traces.push(TraceSegment {
                    net: tr.net.clone(),
                    layer: layer_idx,
                    start_mm: tr.a,
                    end_mm: tr.b,
                    width_mm: tr.width,
                });
            }
        }

        let mut vias: Vec<Via> = Vec::with_capacity(self.vias.len());
        for (i, v) in self.vias.iter().enumerate() {
            let from_idx = self.board.stackup.copper_index(&v.from).ok_or_else(|| {
                vec![DfError::invalid(
                    format!("vias[{i}].from"),
                    format!("layer '{}' not found in stackup", v.from),
                )]
            })?;
            let to_idx = self.board.stackup.copper_index(&v.to).ok_or_else(|| {
                vec![DfError::invalid(
                    format!("vias[{i}].to"),
                    format!("layer '{}' not found in stackup", v.to),
                )]
            })?;
            vias.push(Via {
                net: v.net.clone(),
                position_mm: [v.x, v.y],
                drill_mm: v.drill,
                diameter_mm: v.dia,
                from_layer: from_idx,
                to_layer: to_idx,
            });
        }

        let n_cu = copper_layer_spans(board.stackup()).len();
        let total_trace_length_mm: f64 = traces.iter().map(TraceSegment::length_mm).sum();
        let net_statuses: Vec<NetRoutingStatus> = placement
            .nets
            .iter()
            .map(|net| {
                let seg_count = traces
                    .iter()
                    .filter(|t| t.net.eq_ignore_ascii_case(&net.name))
                    .count();
                let len: f64 = traces
                    .iter()
                    .filter(|t| t.net.eq_ignore_ascii_case(&net.name))
                    .map(TraceSegment::length_mm)
                    .sum();
                let v_count = vias
                    .iter()
                    .filter(|v| v.net.eq_ignore_ascii_case(&net.name))
                    .count();
                let total_conn = net.pins.len().saturating_sub(1);
                let has_copper = seg_count > 0 || total_conn == 0;
                NetRoutingStatus {
                    name: net.name.clone(),
                    is_ground: net.is_ground,
                    pin_count: net.pins.len(),
                    total_connections: total_conn,
                    routed_connections: if has_copper { total_conn } else { 0 },
                    fully_routed: has_copper,
                    trace_length_mm: len,
                    segment_count: seg_count,
                    via_count: v_count,
                    nodes_expanded: 0,
                    failure_reasons: Vec::new(),
                }
            })
            .collect();
        let total_nets = net_statuses.len();
        let routed_nets = net_statuses.iter().filter(|n| n.fully_routed).count();
        let total_connections: usize = net_statuses.iter().map(|n| n.total_connections).sum();
        let routed_connections: usize = net_statuses.iter().map(|n| n.routed_connections).sum();
        let completion_ratio = if total_connections == 0 {
            1.0
        } else {
            (routed_connections as f64) / (total_connections as f64)
        };

        let report = RoutingReport {
            algorithm: RoutingAlgorithm::AStar,
            grid_pitch_mm: 0.25,
            grid_cols: 0,
            grid_rows: 0,
            routable_layers: (0..n_cu).collect(),
            total_nets,
            routed_nets,
            unrouted_nets: total_nets.saturating_sub(routed_nets),
            total_connections,
            routed_connections,
            unrouted_connections: total_connections.saturating_sub(routed_connections),
            completion_ratio,
            total_trace_length_mm,
            total_segments: traces.len(),
            total_vias: vias.len(),
            ripup_passes_used: 0,
            total_nodes_expanded: 0,
            nets: net_statuses,
        };

        let routed = RoutedBoard {
            board_name: self.name.clone(),
            pad_radius_mm,
            traces,
            vias,
            report,
        };
        Ok((board, placement, routed))
    }

    /// Computes copper pour fills (`zones[].fill`) for all zones in this document in priority order.
    pub fn fill_zones(&mut self, config: &ZoneFillConfig) -> Result<ZoneFillReport, Vec<DfError>> {
        fill_doc_zones(self, config)
    }

    /// Runs the full `df-pcb` Design Rule Check (DRC) directly on this document (including filled zones,
    /// true pad shapes, THT pad drill/annular ring, and silkscreen-to-pad clearance).
    pub fn run_drc(&self, config: &DrcConfig) -> Result<DrcReport, Vec<DfError>> {
        let (board, placement, routed) = self.to_legacy_pipeline()?;
        let zones = resolve_doc_zones(self)?;
        let shorts = track_pad_shorts(self)?;
        let through = plated_through_pins(self);
        let mut report = run_drc_with_pad_shorts(
            &board, &placement, &routed, &zones, &shorts, &through, config,
        )?;
        let extra = collect_doc_extra_violations(self, &report, config)?;
        report.merge_extra_violations(extra.added, &extra.superseded_indices);
        Ok(report)
    }

    /// Runs the Electrical Rules Check (ERC: unconnected pins, output-to-output conflicts) on this document.
    pub fn run_erc(&self) -> Result<ErcReport, Vec<DfError>> {
        self.validate()?;
        Ok(run_erc(self))
    }

    /// Runs combined DRC + ERC on this document and reconciles findings against `drc_waivers`.
    pub fn run_audit(&self, config: &DrcConfig) -> Result<DocAuditReport, Vec<DfError>> {
        run_doc_audit(self, config)
    }

    /// Renders a deterministic SVG layout preview directly from this document (including filled zones).
    pub fn render_svg(&self, options: &SvgPreviewOptions) -> Result<String, Vec<DfError>> {
        let (board, placement, routed) = self.to_legacy_pipeline()?;
        let zones = resolve_doc_zones(self)?;
        Ok(render_board_svg_with_zones(
            &board, &placement, &routed, &zones, options,
        ))
    }

    /// Exports the RS-274X Gerber layer set + Excellon drill package directly from this document
    /// (including filled copper zones as `G36*`..`G37*` regions).
    pub fn export_gerber(&self) -> Result<GerberPackage, Vec<DfError>> {
        let (board, placement, routed) = self.to_legacy_pipeline()?;
        let zones = resolve_doc_zones(self)?;
        export_gerber_rs274x_with_zones(&board, &placement, &routed, &zones)
    }

    /// Exports a KiCad 7/8 `.kicad_pcb` board file directly from this document (including zones).
    pub fn export_kicad_pcb(&self) -> Result<String, Vec<DfError>> {
        let (board, placement, routed) = self.to_legacy_pipeline()?;
        let zones = resolve_doc_zones(self)?;
        Ok(export_kicad_pcb_with_zones(
            &board, &placement, &routed, &zones,
        ))
    }

    /// Computes per-layer characteristic impedance (`Z_0`) and propagation delay from
    /// [`crate::parasitics::trace_impedance_by_layer`] for a trace of `width_mm` on this board's
    /// stackup, with canonical copper layer names (`F.Cu`, `In1.Cu`, `In2.Cu`, `B.Cu`).
    pub fn trace_impedance_by_layer(
        &self,
        width_mm: f64,
        config: &ParasiticConfig,
    ) -> Result<Vec<LayerTraceImpedance>, Vec<DfError>> {
        self.validate()?;
        let outline_poly = outline_segments_to_ccw_polygon(&self.board.outline, 12)
            .map_err(|e| vec![DfError::invalid("board.outline", e)])?;
        let mut cutouts = Vec::with_capacity(self.board.cutouts.len());
        for c in &self.board.cutouts {
            cutouts.push(c.to_board_cutout().map_err(|e| vec![e])?);
        }
        let board = Board::new(PcbBoardConfig {
            name: self.name.clone(),
            stackup: self
                .board
                .stackup
                .to_stackup_config(Some(self.board.thickness_mm)),
            outline: BoardOutline::Polygon {
                points_mm: outline_poly,
            },
            cutouts,
            design_rules: self.rules.to_design_rules(&self.nets),
        })?;
        let cu_names = self.board.stackup.copper_layer_names();
        let mut entries = trace_impedance_by_layer(&board, width_mm, config)?;
        for entry in &mut entries {
            if let Some(canon) = cu_names.get(entry.layer) {
                entry.layer_name = canon.clone();
            }
        }
        Ok(entries)
    }

    /// Runs the grid-based router on this document and replaces `tracks` and `vias` with the result.
    pub fn route(&mut self, config: &RouterConfig) -> Result<RoutingReport, Vec<DfError>> {
        let (board, placement, _) = self.to_legacy_pipeline()?;
        let routed = route_board(&board, &placement, config)?;
        let cu_names = self.board.stackup.copper_layer_names();
        let total_cu = cu_names.len().max(1);
        self.tracks = routed
            .traces
            .iter()
            .enumerate()
            .map(|(i, seg)| DocTrack {
                id: format!("trk-{}", i + 1),
                net: seg.net.clone(),
                layer: cu_names
                    .get(seg.layer)
                    .cloned()
                    .unwrap_or_else(|| canonical_copper_name(seg.layer, total_cu)),
                width: seg.width_mm,
                a: seg.start_mm,
                b: seg.end_mm,
                arc_mid: None,
                extra: BTreeMap::new(),
            })
            .collect();
        self.vias = routed
            .vias
            .iter()
            .enumerate()
            .map(|(i, v)| DocVia {
                id: format!("via-{}", i + 1),
                net: v.net.clone(),
                x: v.position_mm[0],
                y: v.position_mm[1],
                drill: v.drill_mm,
                dia: v.diameter_mm,
                from: cu_names
                    .get(v.from_layer)
                    .cloned()
                    .unwrap_or_else(|| canonical_copper_name(v.from_layer, total_cu)),
                to: cu_names
                    .get(v.to_layer)
                    .cloned()
                    .unwrap_or_else(|| canonical_copper_name(v.to_layer, total_cu)),
                extra: BTreeMap::new(),
            })
            .collect();
        Ok(routed.report)
    }
}
