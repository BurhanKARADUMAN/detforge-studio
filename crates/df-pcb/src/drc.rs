//! PCB Design Rule Check (DRC) engine: comprehensive continuous-geometry and
//! electrical-connectivity audit for clearance, trace width, short circuits, open circuits,
//! unconnected nets, board/cutout margins, via manufacturability, IPC-2221B voltage spacing,
//! floating copper, and component placement.
//!
//! Produces deterministic structured [`DrcReport`] outputs (JSON `.dfdrc.json` plus Turkish
//! and English Markdown reports) with exact coordinates, measured vs. required values, and
//! actionable remediation recommendations.
//!
//! All coordinates, widths, clearances, and lengths are in millimetres (`mm`).
//! No public function panics on malformed, non-finite, or degenerate input.

use crate::board::{
    ipc2221_min_clearance_mm, standard_2layer_fr4_stackup, standard_design_rules, Board,
    BoardCutout, BoardOutline, ConductorEnvironment, EffectiveNetRules, NetClassRule,
    PcbBoardConfig, RuleKind,
};
use crate::placement::{
    BoardSide, ComponentFootprint, PinOffset, PlacedComponent, Placement, PlacementNet,
    PlacementViolationKind,
};
use crate::router::{RoutedBoard, RoutingAlgorithm, RoutingReport, TraceSegment, Via};
use crate::zone::{
    filled_poly_to_filled_poly_dist, point_to_filled_poly_dist, polygon_area_mm2, polygon_bbox,
    segment_to_filled_poly_dist, PadShort, ResolvedZone,
};
use df_core::DfError;
use df_schema::pcb::{point_in_polygon, point_to_segment_dist};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Schema version tag for standalone `.dfdrc.json` DRC report files.
pub const PCB_DRC_SCHEMA_VERSION: &str = "detforge.studio.pcb-drc/v1";

fn default_true() -> bool {
    true
}

fn default_component_clearance_mm() -> f64 {
    0.50
}

fn default_conductor_env() -> ConductorEnvironment {
    ConductorEnvironment::ExternalCoated
}

fn default_connection_tol_mm() -> f64 {
    1e-4
}

/// Severity level of one DRC finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrcSeverity {
    /// Blocks manufacturing or electrical sign-off.
    Error,
    /// Non-blocking design hygiene or manufacturability advisory.
    Warning,
}

impl DrcSeverity {
    /// Turkish display label for UI and reports.
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Error => "Hata",
            Self::Warning => "Uyarı",
        }
    }

    /// English display label for reports.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
        }
    }
}

/// High-level DRC violation group used for summaries and filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrcCategory {
    ShortCircuit,
    OpenCircuit,
    UnconnectedNet,
    Clearance,
    TraceWidth,
    Manufacturing,
    Placement,
    CopperHygiene,
}

impl DrcCategory {
    /// Turkish display label for UI and reports.
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::ShortCircuit => "Kısa devre",
            Self::OpenCircuit => "Açık devre",
            Self::UnconnectedNet => "Bağlanmamış net",
            Self::Clearance => "Boşluk (clearance)",
            Self::TraceWidth => "İz genişliği",
            Self::Manufacturing => "Üretim / via kuralları",
            Self::Placement => "Yerleşim / dış hat",
            Self::CopperHygiene => "Bakır temizliği",
        }
    }

    /// English display label for reports.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::ShortCircuit => "Short circuit",
            Self::OpenCircuit => "Open circuit",
            Self::UnconnectedNet => "Unconnected net",
            Self::Clearance => "Clearance",
            Self::TraceWidth => "Trace width",
            Self::Manufacturing => "Manufacturing / via rules",
            Self::Placement => "Placement / courtyard",
            Self::CopperHygiene => "Copper hygiene",
        }
    }
}

/// Fine-grained defect identifier detected by [`run_drc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrcViolationKind {
    TraceWidthMin,
    TraceWidthMax,
    TraceToTraceClearance,
    TraceToViaClearance,
    ViaToViaClearance,
    TraceToPadClearance,
    ViaToPadClearance,
    PadToPadClearance,
    ZoneClearance,
    ShortCircuit,
    OpenCircuit,
    UnconnectedNet,
    EdgeClearance,
    CutoutClearance,
    ViaDrill,
    ViaDiameter,
    ViaAnnularRing,
    ViaAspectRatio,
    ViaLayerSpan,
    ViaInPad,
    PadDrill,
    PadAnnularRing,
    SilkscreenToPadClearance,
    VoltageClearance,
    FloatingCopper,
    PlacementViolation,
    InvalidGeometry,
}

impl DrcViolationKind {
    /// High-level [`DrcCategory`] for this defect kind.
    pub fn category(self) -> DrcCategory {
        match self {
            Self::ShortCircuit => DrcCategory::ShortCircuit,
            Self::OpenCircuit => DrcCategory::OpenCircuit,
            Self::UnconnectedNet => DrcCategory::UnconnectedNet,
            Self::TraceWidthMin | Self::TraceWidthMax => DrcCategory::TraceWidth,
            Self::TraceToTraceClearance
            | Self::TraceToViaClearance
            | Self::ViaToViaClearance
            | Self::TraceToPadClearance
            | Self::ViaToPadClearance
            | Self::PadToPadClearance
            | Self::ZoneClearance
            | Self::EdgeClearance
            | Self::CutoutClearance
            | Self::VoltageClearance => DrcCategory::Clearance,
            Self::ViaDrill
            | Self::ViaDiameter
            | Self::ViaAnnularRing
            | Self::ViaAspectRatio
            | Self::ViaLayerSpan
            | Self::ViaInPad
            | Self::PadDrill
            | Self::PadAnnularRing
            | Self::SilkscreenToPadClearance
            | Self::InvalidGeometry => DrcCategory::Manufacturing,
            Self::PlacementViolation => DrcCategory::Placement,
            Self::FloatingCopper => DrcCategory::CopperHygiene,
        }
    }

    /// Stable machine-readable DRC rule code.
    pub fn code(self) -> &'static str {
        match self {
            Self::TraceWidthMin => "DRC-WIDTH-MIN",
            Self::TraceWidthMax => "DRC-WIDTH-MAX",
            Self::TraceToTraceClearance => "DRC-CLR-TT",
            Self::TraceToViaClearance => "DRC-CLR-TV",
            Self::ViaToViaClearance => "DRC-CLR-VV",
            Self::TraceToPadClearance => "DRC-CLR-TP",
            Self::ViaToPadClearance => "DRC-CLR-VP",
            Self::PadToPadClearance => "DRC-CLR-PP",
            Self::ZoneClearance => "DRC-CLR-ZONE",
            Self::ShortCircuit => "DRC-SHORT",
            Self::OpenCircuit => "DRC-OPEN",
            Self::UnconnectedNet => "DRC-UNCONN",
            Self::EdgeClearance => "DRC-EDGE",
            Self::CutoutClearance => "DRC-CUTOUT",
            Self::ViaDrill => "DRC-VIA-DRILL",
            Self::ViaDiameter => "DRC-VIA-DIAM",
            Self::ViaAnnularRing => "DRC-VIA-RING",
            Self::ViaAspectRatio => "DRC-VIA-AR",
            Self::ViaLayerSpan => "DRC-VIA-SPAN",
            Self::ViaInPad => "DRC-VIP",
            Self::PadDrill => "DRC-PAD-DRILL",
            Self::PadAnnularRing => "DRC-PAD-RING",
            Self::SilkscreenToPadClearance => "DRC-SILK-PAD",
            Self::VoltageClearance => "DRC-IPC2221",
            Self::FloatingCopper => "DRC-FLOAT",
            Self::PlacementViolation => "DRC-PLACE",
            Self::InvalidGeometry => "DRC-GEOM",
        }
    }

    /// Turkish human-readable defect name for UI and reports.
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::TraceWidthMin => "Minimum iz genişliği ihlali",
            Self::TraceWidthMax => "Maksimum iz genişliği ihlali",
            Self::TraceToTraceClearance => "İz–iz boşluk ihlali",
            Self::TraceToViaClearance => "İz–via boşluk ihlali",
            Self::ViaToViaClearance => "Via–via boşluk ihlali",
            Self::TraceToPadClearance => "İz–pad boşluk ihlali",
            Self::ViaToPadClearance => "Via–pad boşluk ihlali",
            Self::PadToPadClearance => "Pad–pad boşluk ihlali",
            Self::ZoneClearance => "Bakır alan boşluk ihlali",
            Self::ShortCircuit => "Kısa devre (farklı net bakır teması)",
            Self::OpenCircuit => "Açık devre (kısmi / kopuk net)",
            Self::UnconnectedNet => "Bağlanmamış net (hiç yönlendirilmemiş)",
            Self::EdgeClearance => "Kart kenarı boşluk ihlali",
            Self::CutoutClearance => "Kesik / montaj deliği boşluk ihlali",
            Self::ViaDrill => "Via delik çapı ihlali",
            Self::ViaDiameter => "Via pad çapı ihlali",
            Self::ViaAnnularRing => "Via halka (annular ring) genişliği ihlali",
            Self::ViaAspectRatio => "Via en-boy oranı ihlali",
            Self::ViaLayerSpan => "Via katman aralığı ihlali",
            Self::ViaInPad => "Pad içi via (via-in-pad) ihlali",
            Self::PadDrill => "Pad delik çapı ihlali",
            Self::PadAnnularRing => "Pad halka (annular ring) genişliği ihlali",
            Self::SilkscreenToPadClearance => "Serigrafi–pad boşluk ihlali",
            Self::VoltageClearance => "IPC-2221B gerilim boşluğu ihlali",
            Self::FloatingCopper => "Yüzen / sahipsiz bakır",
            Self::PlacementViolation => "Bileşen yerleşimi ihlali",
            Self::InvalidGeometry => "Geçersiz / sonlu olmayan geometri",
        }
    }

    /// English human-readable defect name for UI and reports.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::TraceWidthMin => "Minimum trace width violation",
            Self::TraceWidthMax => "Maximum trace width violation",
            Self::TraceToTraceClearance => "Trace-to-trace clearance violation",
            Self::TraceToViaClearance => "Trace-to-via clearance violation",
            Self::ViaToViaClearance => "Via-to-via clearance violation",
            Self::TraceToPadClearance => "Trace-to-pad clearance violation",
            Self::ViaToPadClearance => "Via-to-pad clearance violation",
            Self::PadToPadClearance => "Pad-to-pad clearance violation",
            Self::ZoneClearance => "Copper zone clearance violation",
            Self::ShortCircuit => "Short circuit (foreign copper contact)",
            Self::OpenCircuit => "Open circuit (partially routed net)",
            Self::UnconnectedNet => "Unconnected net (unrouted)",
            Self::EdgeClearance => "Board edge clearance violation",
            Self::CutoutClearance => "Cutout / mounting-hole clearance violation",
            Self::ViaDrill => "Via drill diameter violation",
            Self::ViaDiameter => "Via pad diameter violation",
            Self::ViaAnnularRing => "Via annular ring width violation",
            Self::ViaAspectRatio => "Via aspect ratio violation",
            Self::ViaLayerSpan => "Via layer span violation",
            Self::ViaInPad => "Via-in-pad violation",
            Self::PadDrill => "Pad drill diameter violation",
            Self::PadAnnularRing => "Pad annular ring width violation",
            Self::SilkscreenToPadClearance => "Silkscreen-to-pad clearance violation",
            Self::VoltageClearance => "IPC-2221B voltage clearance violation",
            Self::FloatingCopper => "Floating / orphan copper",
            Self::PlacementViolation => "Component placement / courtyard violation",
            Self::InvalidGeometry => "Invalid / non-finite geometry",
        }
    }
}

/// Configuration options for [`run_drc`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrcConfig {
    /// Run component courtyard/outline/cutout/overlap placement checks (default `true`).
    #[serde(default = "default_true")]
    pub check_placement: bool,
    /// Minimum courtyard-to-courtyard spacing `[mm]` when `check_placement` is `true` (default `0.50`).
    #[serde(default = "default_component_clearance_mm")]
    pub component_clearance_mm: f64,
    /// Verify net classes with `max_voltage_v` and HV copper spacing against IPC-2221B Table 6-1
    /// (default `true`).
    #[serde(default = "default_true")]
    pub check_voltage_clearance: bool,
    /// Conductor environment for IPC-2221B Table 6-1 clearance lookup (default `external-coated`).
    #[serde(default = "default_conductor_env")]
    pub voltage_environment: ConductorEnvironment,
    /// Emit warnings for copper segments/vias belonging to unknown nets or disconnected from all pins
    /// (default `true`).
    #[serde(default = "default_true")]
    pub check_floating_copper: bool,
    /// Centerline/pin touch tolerance `[mm]` for electrical continuity (default `1e-4`).
    #[serde(default = "default_connection_tol_mm")]
    pub connection_tol_mm: f64,
    /// Exclude ground nets (`is_ground == true`) from open-circuit and unconnected-net checks
    /// (default `false`; ground pads and traces are still checked for shorts and clearances).
    #[serde(default)]
    pub exclude_ground: bool,
    /// Additional net names excluded from open-circuit and unconnected-net checks
    /// (matched case-insensitively).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_nets: Vec<String>,
}

impl Default for DrcConfig {
    fn default() -> Self {
        Self {
            check_placement: default_true(),
            component_clearance_mm: default_component_clearance_mm(),
            check_voltage_clearance: default_true(),
            voltage_environment: default_conductor_env(),
            check_floating_copper: default_true(),
            connection_tol_mm: default_connection_tol_mm(),
            exclude_ground: false,
            exclude_nets: Vec::new(),
        }
    }
}

impl DrcConfig {
    /// Validates all configuration parameters and returns structured field issues.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if !self.component_clearance_mm.is_finite() || self.component_clearance_mm < 0.0 {
            out.push(DfError::invalid(
                "config.component_clearance_mm",
                format!(
                    "must be finite and >= 0 mm (got {})",
                    self.component_clearance_mm
                ),
            ));
        }
        if !self.connection_tol_mm.is_finite() || !(0.0..=1.0).contains(&self.connection_tol_mm) {
            out.push(DfError::invalid(
                "config.connection_tol_mm",
                format!(
                    "must be finite and in [0, 1] mm (got {})",
                    self.connection_tol_mm
                ),
            ));
        }
        out
    }
}

/// One detailed, actionable DRC violation or warning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrcViolation {
    /// Stable rule identifier (e.g. `"DRC-SHORT"`, `"DRC-CLR-TT"`, `"DRC-OPEN"`).
    pub code: String,
    pub severity: DrcSeverity,
    pub category: DrcCategory,
    pub kind: DrcViolationKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub net: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_net: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refdes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_name: Option<String>,
    /// Primary 2D coordinate `[x_mm, y_mm]` where the violation occurs.
    pub position_mm: [f64; 2],
    /// Optional secondary 2D coordinate `[x_mm, y_mm]` (e.g. shortest open/unconnected airwire target).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_position_mm: Option<[f64; 2]>,
    pub actual_value: f64,
    pub required_value: f64,
    pub unit: String,
    pub message: String,
    pub recommendation: String,
    pub recommendation_tr: String,
}

/// Per-net electrical connectivity status reported by [`run_drc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrcNetConnectivity {
    Connected,
    SinglePin,
    Excluded,
    OpenCircuit,
    Unconnected,
}

impl DrcNetConnectivity {
    /// Turkish display label for UI and reports.
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Connected => "Bağlı",
            Self::SinglePin => "Tek pinli",
            Self::Excluded => "Hariç tutuldu",
            Self::OpenCircuit => "Açık devre (kısmi)",
            Self::Unconnected => "Bağlanmamış",
        }
    }

    /// English display label for reports.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::SinglePin => "Single-pin",
            Self::Excluded => "Excluded",
            Self::OpenCircuit => "Open circuit",
            Self::Unconnected => "Unconnected",
        }
    }
}

/// Connectivity and violation tally for one placement net.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrcNetStatus {
    pub name: String,
    pub net_class: String,
    pub is_ground: bool,
    pub excluded: bool,
    pub pin_count: usize,
    pub trace_count: usize,
    pub via_count: usize,
    pub total_trace_length_mm: f64,
    pub connected_components: usize,
    pub missing_connections: usize,
    pub status: DrcNetConnectivity,
    pub error_count: usize,
    pub warning_count: usize,
}

/// Aggregate DRC pass/fail counters and minimum observed physical margins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrcSummary {
    /// True iff `error_count == 0`.
    pub passed: bool,
    pub total_violations: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub clearance_violations: usize,
    pub trace_width_violations: usize,
    pub short_circuit_violations: usize,
    pub open_circuit_violations: usize,
    pub unconnected_net_violations: usize,
    pub manufacturing_violations: usize,
    pub placement_violations: usize,
    pub copper_hygiene_warnings: usize,
    pub total_nets: usize,
    pub connected_nets: usize,
    pub open_nets: usize,
    pub unconnected_nets: usize,
    pub excluded_nets: usize,
    pub total_traces: usize,
    pub total_vias: usize,
    pub total_pads: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_observed_clearance_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_observed_trace_width_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_observed_edge_clearance_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_observed_cutout_clearance_mm: Option<f64>,
}

/// Complete deterministic DRC report for a PCB board, placement, and routed copper set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrcReport {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub board_name: String,
    pub copper_layers: usize,
    pub pad_radius_mm: f64,
    pub config: DrcConfig,
    pub summary: DrcSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nets: Vec<DrcNetStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<DrcViolation>,
}

/// Standalone versioned `.dfdrc.json` report envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrcReportFile {
    pub schema_version: String,
    pub report: DrcReport,
}

impl DrcReport {
    /// True when zero blocking DRC errors were found (`warning_count` may still be non-zero).
    pub fn passed(&self) -> bool {
        self.summary.passed
    }

    /// True when zero errors AND zero warnings were found.
    pub fn is_clean(&self) -> bool {
        self.summary.error_count == 0 && self.summary.warning_count == 0
    }

    /// Returns all violations belonging to `category`.
    pub fn violations_by_category(&self, category: DrcCategory) -> Vec<&DrcViolation> {
        self.violations
            .iter()
            .filter(|v| v.category == category)
            .collect()
    }

    /// Returns all violations matching `kind`.
    pub fn violations_by_kind(&self, kind: DrcViolationKind) -> Vec<&DrcViolation> {
        self.violations.iter().filter(|v| v.kind == kind).collect()
    }

    /// Appends document-level findings (true pad shapes, THT pad drill/annular ring,
    /// silkscreen-to-pad clearance), removes any weaker round-pad findings superseded by
    /// stricter true-shape defects, re-sorts deterministically, and updates all counters.
    pub(crate) fn merge_extra_violations(
        &mut self,
        extra: Vec<DrcViolation>,
        superseded_indices: &BTreeSet<usize>,
    ) {
        if extra.is_empty() && superseded_indices.is_empty() {
            return;
        }
        if !superseded_indices.is_empty() {
            let mut idx = 0usize;
            self.violations.retain(|_| {
                let keep = !superseded_indices.contains(&idx);
                idx += 1;
                keep
            });
        }
        self.violations.extend(extra);
        sort_violations(&mut self.violations);
        let nets = std::mem::take(&mut self.nets);
        self.nets = attach_per_net_violation_counts(nets, &self.violations);

        let mut error_count = 0usize;
        let mut warning_count = 0usize;
        let mut clearance_violations = 0usize;
        let mut trace_width_violations = 0usize;
        let mut short_circuit_violations = 0usize;
        let mut open_circuit_violations = 0usize;
        let mut unconnected_net_violations = 0usize;
        let mut manufacturing_violations = 0usize;
        let mut placement_violations = 0usize;
        let mut copper_hygiene_warnings = 0usize;

        for v in &self.violations {
            match v.severity {
                DrcSeverity::Error => error_count += 1,
                DrcSeverity::Warning => warning_count += 1,
            }
            match v.category {
                DrcCategory::Clearance => clearance_violations += 1,
                DrcCategory::TraceWidth => trace_width_violations += 1,
                DrcCategory::ShortCircuit => short_circuit_violations += 1,
                DrcCategory::OpenCircuit => open_circuit_violations += 1,
                DrcCategory::UnconnectedNet => unconnected_net_violations += 1,
                DrcCategory::Manufacturing => manufacturing_violations += 1,
                DrcCategory::Placement => placement_violations += 1,
                DrcCategory::CopperHygiene => copper_hygiene_warnings += 1,
            }
        }
        self.summary.passed = error_count == 0;
        self.summary.total_violations = self.violations.len();
        self.summary.error_count = error_count;
        self.summary.warning_count = warning_count;
        self.summary.clearance_violations = clearance_violations;
        self.summary.trace_width_violations = trace_width_violations;
        self.summary.short_circuit_violations = short_circuit_violations;
        self.summary.open_circuit_violations = open_circuit_violations;
        self.summary.unconnected_net_violations = unconnected_net_violations;
        self.summary.manufacturing_violations = manufacturing_violations;
        self.summary.placement_violations = placement_violations;
        self.summary.copper_hygiene_warnings = copper_hygiene_warnings;
    }

    /// Wraps this report in a versioned [`DrcReportFile`] envelope.
    pub fn to_report_file(&self) -> DrcReportFile {
        DrcReportFile {
            schema_version: PCB_DRC_SCHEMA_VERSION.to_string(),
            report: self.clone(),
        }
    }

    /// Serializes this report as pretty-printed `.dfdrc.json`.
    pub fn to_file_json_pretty(&self) -> Result<String, String> {
        let mut s = serde_json::to_string_pretty(&self.to_report_file())
            .map_err(|e| format!("Failed serializing PCB DRC report: {e}"))?;
        s.push('\n');
        Ok(s)
    }

    /// Parses and validates a standalone `.dfdrc.json` report file.
    pub fn from_file_json(text: &str) -> Result<Self, String> {
        let file: DrcReportFile =
            serde_json::from_str(text).map_err(|e| format!("Invalid .dfdrc.json file: {e}"))?;
        if file.schema_version != PCB_DRC_SCHEMA_VERSION {
            return Err(format!(
                "schema_version: unsupported PCB DRC schema_version '{}' \
                 (expected '{PCB_DRC_SCHEMA_VERSION}')",
                file.schema_version
            ));
        }
        if !file.report.pad_radius_mm.is_finite() || file.report.pad_radius_mm < 0.0 {
            return Err(format!(
                "report.pad_radius_mm: must be finite and >= 0 (got {})",
                file.report.pad_radius_mm
            ));
        }
        let cfg_issues = file.report.config.issues();
        if !cfg_issues.is_empty() {
            return Err(df_core::join_errors(&cfg_issues));
        }
        Ok(file.report)
    }

    /// Renders a complete, self-contained Turkish Markdown DRC report including summary counts,
    /// observed physical margins, per-net connectivity status, detailed defects, and concrete
    /// remediation recommendations.
    pub fn to_markdown_tr(&self) -> String {
        let mut out = String::new();
        let board_label = if self.board_name.is_empty() {
            "(adsız kart)"
        } else {
            &self.board_name
        };
        let status_badge = if self.is_clean() {
            "GEÇTİ (TEMİZ)"
        } else if self.passed() {
            "GEÇTİ (UYARILI)"
        } else {
            "KALDI (HATA VAR)"
        };

        let _ = writeln!(out, "# PCB DRC Raporu — {board_label}\n");
        let _ = writeln!(out, "- **Sonuç:** {status_badge}");
        let _ = writeln!(
            out,
            "- **Bakır katman sayısı:** {} · **Pad yarıçapı:** {:.3} mm · **IPC-2221B ortamı:** {:?}",
            self.copper_layers, self.pad_radius_mm, self.config.voltage_environment
        );
        let _ = writeln!(
            out,
            "- **Toplam bulgu:** {} (**{} hata**, **{} uyarı**)\n",
            self.summary.total_violations, self.summary.error_count, self.summary.warning_count
        );

        let _ = writeln!(out, "## 1. Kategori özeti\n");
        let _ = writeln!(out, "| Kategori | Adet |");
        let _ = writeln!(out, "|---|---:|");
        let _ = writeln!(
            out,
            "| Kısa devre | {} |",
            self.summary.short_circuit_violations
        );
        let _ = writeln!(
            out,
            "| Açık devre (kısmi/kopuk net) | {} |",
            self.summary.open_circuit_violations
        );
        let _ = writeln!(
            out,
            "| Bağlanmamış net | {} |",
            self.summary.unconnected_net_violations
        );
        let _ = writeln!(
            out,
            "| Boşluk (clearance / kenar / kesik / IPC-2221B) | {} |",
            self.summary.clearance_violations
        );
        let _ = writeln!(
            out,
            "| İz genişliği | {} |",
            self.summary.trace_width_violations
        );
        let _ = writeln!(
            out,
            "| Üretim / via kuralları | {} |",
            self.summary.manufacturing_violations
        );
        let _ = writeln!(
            out,
            "| Yerleşim / dış hat | {} |",
            self.summary.placement_violations
        );
        let _ = writeln!(
            out,
            "| Bakır temizliği (uyarı) | {} |\n",
            self.summary.copper_hygiene_warnings
        );

        let _ = writeln!(out, "## 2. Gözlenen en küçük fiziksel paylar\n");
        let _ = writeln!(out, "| Ölçüt | Gözlenen en küçük değer |");
        let _ = writeln!(out, "|---|---:|");
        let fmt_opt = |v: Option<f64>| match v {
            Some(x) => format!("{x:.4} mm"),
            None => "—".to_string(),
        };
        let _ = writeln!(
            out,
            "| Bakır–bakır boşluğu | {} |",
            fmt_opt(self.summary.min_observed_clearance_mm)
        );
        let _ = writeln!(
            out,
            "| İz genişliği | {} |",
            fmt_opt(self.summary.min_observed_trace_width_mm)
        );
        let _ = writeln!(
            out,
            "| Kart kenarı boşluğu | {} |",
            fmt_opt(self.summary.min_observed_edge_clearance_mm)
        );
        let _ = writeln!(
            out,
            "| Kesik / montaj deliği boşluğu | {} |\n",
            fmt_opt(self.summary.min_observed_cutout_clearance_mm)
        );

        if !self.nets.is_empty() {
            let _ = writeln!(out, "## 3. Net süreklilik tablosu\n");
            let _ = writeln!(
                out,
                "| Net | Sınıf | Pin | İz | Via | Toplam uzunluk (mm) | Ada | Eksik bağlantı | Durum |"
            );
            let _ = writeln!(out, "|---|---|---:|---:|---:|---:|---:|---:|---|");
            for net in &self.nets {
                let _ = writeln!(
                    out,
                    "| `{}` | `{}` | {} | {} | {} | {:.3} | {} | {} | {} |",
                    net.name,
                    net.net_class,
                    net.pin_count,
                    net.trace_count,
                    net.via_count,
                    net.total_trace_length_mm,
                    net.connected_components,
                    net.missing_connections,
                    net.status.label_tr()
                );
            }
            let _ = writeln!(out);
        }

        let _ = writeln!(out, "## 4. Ayrıntılı bulgular ve önerilen çözümler\n");
        if self.violations.is_empty() {
            let _ = writeln!(out, "Hiçbir DRC hatası veya uyarısı bulunmadı.\n");
        } else {
            for (idx, v) in self.violations.iter().enumerate() {
                let layer_str = match (&v.layer_name, v.layer) {
                    (Some(name), Some(li)) => format!("{name} (katman {li})"),
                    (None, Some(li)) => format!("katman {li}"),
                    _ => "tüm kart".to_string(),
                };
                let net_str = match (v.net.is_empty(), &v.other_net) {
                    (true, _) => "—".to_string(),
                    (false, Some(other)) => format!("`{}` ↔ `{}`", v.net, other),
                    (false, None) => format!("`{}`", v.net),
                };
                let _ = writeln!(
                    out,
                    "{}. **[{} / {}]** `{}` — {}",
                    idx + 1,
                    v.severity.label_tr(),
                    v.code,
                    v.kind.label_tr(),
                    v.message
                );
                let _ = writeln!(
                    out,
                    "   - **Net:** {net_str} · **Katman:** {layer_str} · **Konum:** `({:.3}, {:.3}) mm`",
                    v.position_mm[0], v.position_mm[1]
                );
                if let Some(sec) = v.secondary_position_mm {
                    let _ = writeln!(
                        out,
                        "   - **İkincil konum / kopukluk ucu:** `({:.3}, {:.3}) mm`",
                        sec[0], sec[1]
                    );
                }
                let _ = writeln!(
                    out,
                    "   - **Ölçülen / Gerekli:** `{:.4} {}` / `{:.4} {}`",
                    v.actual_value, v.unit, v.required_value, v.unit
                );
                let _ = writeln!(out, "   - **Önerilen çözüm:** {}", v.recommendation_tr);
            }
            let _ = writeln!(out);
        }

        let _ = writeln!(out, "## 5. Onay özeti\n");
        if self.is_clean() {
            let _ = writeln!(
                out,
                "Kart tüm elektriksel ve üretim DRC kurallarından **hatasız ve uyarısız** geçmiştir."
            );
        } else if self.passed() {
            let _ = writeln!(
                out,
                "Kart engelleyici DRC hatası içermemektedir; ancak üretime geçmeden önce **{} uyarı** gözden geçirilmelidir.",
                self.summary.warning_count
            );
        } else {
            let _ = writeln!(
                out,
                "Kart **{} engelleyici DRC hatası** nedeniyle üretim onayından **KALDI**. Yukarıdaki çözümler uygulandıktan sonra DRC yeniden çalıştırılmalıdır.",
                self.summary.error_count
            );
        }
        out
    }

    /// Renders a concise English Markdown DRC report with metrics, findings, and remediations.
    pub fn to_markdown_en(&self) -> String {
        let mut out = String::new();
        let board_label = if self.board_name.is_empty() {
            "(unnamed board)"
        } else {
            &self.board_name
        };
        let status_badge = if self.is_clean() {
            "PASS (CLEAN)"
        } else if self.passed() {
            "PASS (WITH WARNINGS)"
        } else {
            "FAIL"
        };

        let _ = writeln!(out, "# PCB DRC Report — {board_label}\n");
        let _ = writeln!(out, "- **Status:** {status_badge}");
        let _ = writeln!(
            out,
            "- **Copper layers:** {} · **Pad radius:** {:.3} mm · **IPC-2221B env:** {:?}",
            self.copper_layers, self.pad_radius_mm, self.config.voltage_environment
        );
        let _ = writeln!(
            out,
            "- **Findings:** {} (**{} errors**, **{} warnings**)\n",
            self.summary.total_violations, self.summary.error_count, self.summary.warning_count
        );

        let _ = writeln!(out, "## Violations & Recommendations\n");
        if self.violations.is_empty() {
            let _ = writeln!(out, "No DRC errors or warnings detected.");
        } else {
            for (idx, v) in self.violations.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "{}. **[{} / {}]** {} — at `({:.3}, {:.3}) mm` (actual `{:.4} {}`, required `{:.4} {}`)",
                    idx + 1,
                    v.severity.label_en(),
                    v.code,
                    v.message,
                    v.position_mm[0],
                    v.position_mm[1],
                    v.actual_value,
                    v.unit,
                    v.required_value,
                    v.unit
                );
                let _ = writeln!(out, "   - **Recommendation:** {}", v.recommendation);
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// 2D continuous geometry & disjoint-set helpers (never panic)
// ---------------------------------------------------------------------------

fn finite_or_zero(v: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

fn finite_pt_or_zero(p: [f64; 2]) -> [f64; 2] {
    [finite_or_zero(p[0]), finite_or_zero(p[1])]
}

fn is_finite_pt(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn midpoint(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]
}

fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn closest_point_on_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> ([f64; 2], f64) {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-24 {
        return (a, dist2(p, a));
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    let proj = [a[0] + t * abx, a[1] + t * aby];
    (proj, dist2(p, proj))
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

/// Returns `(distance_mm, witness_on_ab, witness_on_cd)` between closed line segments `a`–`b`
/// and `c`–`d`.
fn segment_to_segment_closest(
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
        // Collinear or touching endpoint overlap: find an endpoint lying on the other segment.
        let candidates = [
            (a, closest_point_on_segment(a, c, d)),
            (b, closest_point_on_segment(b, c, d)),
            (c, closest_point_on_segment(c, a, b)),
            (d, closest_point_on_segment(d, a, b)),
        ];
        let mut best_pt = midpoint(a, b);
        let mut best_d = f64::INFINITY;
        for (p, (q, dd)) in candidates {
            if dd < best_d {
                best_d = dd;
                best_pt = midpoint(p, q);
            }
        }
        return (0.0, best_pt, best_pt);
    }

    let mut best = (f64::INFINITY, a, c);
    let mut consider = |d: f64, p: [f64; 2], q: [f64; 2]| {
        if d < best.0 - 1e-12 {
            best = (d, p, q);
        } else if (d - best.0).abs() <= 1e-12 {
            let m_new = midpoint(p, q);
            let m_cur = midpoint(best.1, best.2);
            let ord = m_new[0]
                .total_cmp(&m_cur[0])
                .then_with(|| m_new[1].total_cmp(&m_cur[1]));
            if ord.is_lt() {
                best = (d, p, q);
            }
        }
    };

    let (q1, d1) = closest_point_on_segment(a, c, d);
    consider(d1, a, q1);
    let (q2, d2) = closest_point_on_segment(b, c, d);
    consider(d2, b, q2);
    let (p3, d3) = closest_point_on_segment(c, a, b);
    consider(d3, p3, c);
    let (p4, d4) = closest_point_on_segment(d, a, b);
    consider(d4, p4, d);
    best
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

fn segment_outside_polygon_clearance(
    a: [f64; 2],
    b: [f64; 2],
    poly: &[[f64; 2]],
) -> (f64, [f64; 2]) {
    let n = poly.len();
    if n < 3 {
        return (f64::INFINITY, midpoint(a, b));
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
        return if da <= db { (da, a) } else { (db, b) };
    }
    let mut min_d = f64::INFINITY;
    let mut witness = midpoint(a, b);
    for i in 0..n {
        let (d, p_ab, _) = segment_to_segment_closest(a, b, poly[i], poly[(i + 1) % n]);
        if d < min_d {
            min_d = d;
            witness = p_ab;
        }
    }
    let mid = midpoint(a, b);
    if point_in_polygon(mid, poly) {
        let dm = -polygon_min_edge_dist(mid, poly);
        if dm < min_d {
            return (dm, mid);
        }
    }
    (min_d, witness)
}

fn segment_outline_clearance(outline: &BoardOutline, a: [f64; 2], b: [f64; 2]) -> (f64, [f64; 2]) {
    let ca = outline.signed_inward_clearance_mm(a);
    let cb = outline.signed_inward_clearance_mm(b);
    let (mut min_clr, mut witness) = if ca <= cb { (ca, a) } else { (cb, b) };
    if min_clr <= 0.0 {
        return (min_clr, witness);
    }
    if let BoardOutline::Polygon { points_mm } = outline {
        let n = points_mm.len();
        for i in 0..n {
            let (d, p_ab, _) =
                segment_to_segment_closest(a, b, points_mm[i], points_mm[(i + 1) % n]);
            if d < min_clr {
                min_clr = d;
                witness = p_ab;
            }
        }
        let mid = midpoint(a, b);
        if !point_in_polygon(mid, points_mm) {
            let dm = -polygon_min_edge_dist(mid, points_mm);
            if dm < min_clr {
                return (dm, mid);
            }
        }
    }
    (min_clr, witness)
}

fn segment_cutout_clearance(cutout: &BoardCutout, a: [f64; 2], b: [f64; 2]) -> (f64, [f64; 2]) {
    match cutout {
        BoardCutout::Hole {
            center_mm,
            diameter_mm,
            ..
        } => {
            let (proj, d) = closest_point_on_segment(*center_mm, a, b);
            (d - 0.5 * diameter_mm, proj)
        }
        BoardCutout::Slot {
            origin_mm: [x, y],
            width_mm: w,
            height_mm: h,
            ..
        } => {
            let poly = [[*x, *y], [x + w, *y], [x + w, y + h], [*x, y + h]];
            segment_outside_polygon_clearance(a, b, &poly)
        }
        BoardCutout::Polygon { points_mm, .. } => {
            segment_outside_polygon_clearance(a, b, points_mm)
        }
    }
}

fn cutout_label(cutout: &BoardCutout, idx: usize) -> String {
    match cutout {
        BoardCutout::Hole { id, .. }
        | BoardCutout::Slot { id, .. }
        | BoardCutout::Polygon { id, .. } => {
            if id.trim().is_empty() {
                format!("cutouts[{idx}]")
            } else {
                id.clone()
            }
        }
    }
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

fn update_min(slot: &mut Option<f64>, value: f64) {
    if !value.is_finite() {
        return;
    }
    match slot {
        Some(cur) if value < *cur => *cur = value,
        None => *slot = Some(value),
        _ => {}
    }
}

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
            let p = self.parent[x];
            self.parent[x] = self.parent[p];
            x = p;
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

struct DrcPad {
    refdes: String,
    pin_name: String,
    pos_mm: [f64; 2],
    layer: usize,
    net_name: Option<String>,
    net_lc: Option<String>,
    clearance_mm: f64,
    ipc_voltage_clearance_mm: f64,
}

#[derive(Default)]
struct MarginTracker {
    min_clearance: Option<f64>,
    min_trace_width: Option<f64>,
    min_edge_clearance: Option<f64>,
    min_cutout_clearance: Option<f64>,
}

struct DrcContext<'a> {
    board: &'a Board,
    placement: &'a Placement,
    routed: &'a RoutedBoard,
    config: &'a DrcConfig,
    layer_names: Vec<String>,
    n_cu: usize,
    pad_r: f64,
    rule_cache: BTreeMap<String, EffectiveNetRules>,
    ipc_cache: BTreeMap<String, f64>,
    margins: MarginTracker,
    violations: Vec<DrcViolation>,
}

impl DrcContext<'_> {
    fn layer_name(&self, layer: usize) -> Option<String> {
        self.layer_names.get(layer).cloned()
    }

    fn effective_rules(&mut self, net: &str) -> EffectiveNetRules {
        let key = net.trim().to_ascii_lowercase();
        self.rule_cache
            .entry(key)
            .or_insert_with(|| self.board.effective_rules_for_net(net))
            .clone()
    }

    fn ipc_clearance_for_net(&mut self, net: &str) -> f64 {
        if !self.config.check_voltage_clearance {
            return 0.0;
        }
        let key = net.trim().to_ascii_lowercase();
        if let Some(&cached) = self.ipc_cache.get(&key) {
            return cached;
        }
        let eff = self.effective_rules(net);
        let clr = eff
            .max_voltage_v
            .and_then(|v| ipc2221_min_clearance_mm(v, self.config.voltage_environment).ok())
            .unwrap_or(0.0);
        self.ipc_cache.insert(key, clr);
        clr
    }

    fn is_net_excluded(&self, name: &str, is_ground: bool) -> bool {
        if is_ground && self.config.exclude_ground {
            return true;
        }
        let needle = name.trim();
        self.config
            .exclude_nets
            .iter()
            .any(|e| e.trim().eq_ignore_ascii_case(needle))
    }

    fn push_violation(&mut self, v: DrcViolation) {
        self.violations.push(v);
    }
}

fn add_pad_shape_shorts(ctx: &mut DrcContext<'_>, shorts: &[PadShort]) {
    for s in shorts {
        let desc_b = format!("pad {}", s.pad);
        let named = format!("{desc_b} ('");
        let known = ctx.violations.iter().any(|v| {
            v.kind == DrcViolationKind::ShortCircuit
                && v.net.trim().eq_ignore_ascii_case(&s.net)
                && v.message.contains(&named)
        });
        if known {
            continue;
        }
        let layer = ctx
            .layer_names
            .iter()
            .position(|n| *n == s.layer)
            .unwrap_or(0);
        let mut req = ctx.board.design_rules().min_clearance_mm;
        for net in [&s.net, &s.pad_net] {
            if !net.is_empty() {
                req = req.max(ctx.effective_rules(net).clearance_mm);
            }
        }
        check_copper_pair(
            ctx,
            PairCheckInput {
                clearance_kind: DrcViolationKind::TraceToPadClearance,
                net_a: &s.net,
                net_b: (!s.pad_net.is_empty()).then_some(s.pad_net.as_str()),
                layer,
                pos_mm: s.pos_mm,
                gap_mm: s.gap_mm,
                req_clearance_mm: req,
                ipc_req_mm: 0.0,
                desc_a: "trace",
                desc_b: &desc_b,
            },
        );
    }
}

struct PairCheckInput<'a> {
    clearance_kind: DrcViolationKind,
    net_a: &'a str,
    net_b: Option<&'a str>,
    layer: usize,
    pos_mm: [f64; 2],
    gap_mm: f64,
    req_clearance_mm: f64,
    ipc_req_mm: f64,
    desc_a: &'a str,
    desc_b: &'a str,
}

fn check_copper_pair(ctx: &mut DrcContext<'_>, inp: PairCheckInput<'_>) {
    update_min(&mut ctx.margins.min_clearance, inp.gap_mm);
    let layer_name = ctx.layer_name(inp.layer);
    let other_label = inp.net_b.unwrap_or("(bağlı değil)");
    let other_label_en = inp.net_b.unwrap_or("(unassigned)");

    if inp.gap_mm <= 1e-9 {
        ctx.push_violation(DrcViolation {
            code: DrcViolationKind::ShortCircuit.code().to_string(),
            severity: DrcSeverity::Error,
            category: DrcCategory::ShortCircuit,
            kind: DrcViolationKind::ShortCircuit,
            net: inp.net_a.to_string(),
            other_net: inp.net_b.map(str::to_string),
            refdes: None,
            layer: Some(inp.layer),
            layer_name,
            position_mm: finite_pt_or_zero(inp.pos_mm),
            secondary_position_mm: None,
            actual_value: finite_or_zero(inp.gap_mm),
            required_value: finite_or_zero(inp.req_clearance_mm),
            unit: "mm".to_string(),
            message: format!(
                "short circuit between {} ('{}') and {} ('{}') on layer {}: edge gap {:.4} mm <= 0 mm",
                inp.desc_a, inp.net_a, inp.desc_b, other_label_en, inp.layer, inp.gap_mm
            ),
            recommendation: format!(
                "Reroute or relocate {} ('{}') or {} ('{}') on layer {} (or move one net to another copper layer via a via) so edge-to-edge spacing is at least {:.4} mm.",
                inp.desc_a, inp.net_a, inp.desc_b, other_label_en, inp.layer, inp.req_clearance_mm
            ),
            recommendation_tr: format!(
                "Katman {} üzerinde '{}' ile '{}' arasındaki kısa devreyi gidermek için iz/via/pad konumunu ayırın veya bir net'i via ile diğer bakır katmanına taşıyın; kenar boşluğu en az {:.4} mm olmalıdır.",
                inp.layer, inp.net_a, other_label, inp.req_clearance_mm
            ),
        });
    } else if inp.gap_mm < inp.req_clearance_mm - 1e-9 {
        let deficit = (inp.req_clearance_mm - inp.gap_mm).max(0.0);
        ctx.push_violation(DrcViolation {
            code: inp.clearance_kind.code().to_string(),
            severity: DrcSeverity::Error,
            category: DrcCategory::Clearance,
            kind: inp.clearance_kind,
            net: inp.net_a.to_string(),
            other_net: inp.net_b.map(str::to_string),
            refdes: None,
            layer: Some(inp.layer),
            layer_name,
            position_mm: finite_pt_or_zero(inp.pos_mm),
            secondary_position_mm: None,
            actual_value: finite_or_zero(inp.gap_mm),
            required_value: finite_or_zero(inp.req_clearance_mm),
            unit: "mm".to_string(),
            message: format!(
                "{} ('{}') to {} ('{}') clearance on layer {} is {:.4} mm < required {:.4} mm",
                inp.desc_a,
                inp.net_a,
                inp.desc_b,
                other_label_en,
                inp.layer,
                inp.gap_mm,
                inp.req_clearance_mm
            ),
            recommendation: format!(
                "Increase spacing between {} ('{}') and {} ('{}') by at least {:.4} mm (or narrow trace within min_trace_width / move to another layer).",
                inp.desc_a, inp.net_a, inp.desc_b, other_label_en, deficit
            ),
            recommendation_tr: format!(
                "'{}' ile '{}' arasındaki boşluğu en az {:.4} mm artırın (hedef >= {:.4} mm) veya iletkenlerden birini diğer katmana yönlendirin.",
                inp.net_a, other_label, deficit, inp.req_clearance_mm
            ),
        });
    } else if ctx.config.check_voltage_clearance && inp.gap_mm < inp.ipc_req_mm - 1e-9 {
        let deficit = (inp.ipc_req_mm - inp.gap_mm).max(0.0);
        let env = ctx.config.voltage_environment;
        ctx.push_violation(DrcViolation {
            code: DrcViolationKind::VoltageClearance.code().to_string(),
            severity: DrcSeverity::Error,
            category: DrcCategory::Clearance,
            kind: DrcViolationKind::VoltageClearance,
            net: inp.net_a.to_string(),
            other_net: inp.net_b.map(str::to_string),
            refdes: None,
            layer: Some(inp.layer),
            layer_name,
            position_mm: finite_pt_or_zero(inp.pos_mm),
            secondary_position_mm: None,
            actual_value: finite_or_zero(inp.gap_mm),
            required_value: finite_or_zero(inp.ipc_req_mm),
            unit: "mm".to_string(),
            message: format!(
                "IPC-2221B voltage clearance between {} ('{}') and {} ('{}') on layer {} is {:.4} mm < required {:.4} mm ({:?})",
                inp.desc_a,
                inp.net_a,
                inp.desc_b,
                other_label_en,
                inp.layer,
                inp.gap_mm,
                inp.ipc_req_mm,
                env
            ),
            recommendation: format!(
                "Increase HV conductor spacing by at least {:.4} mm to meet IPC-2221B ({:.4} mm) or add a milled isolation slot.",
                deficit, inp.ipc_req_mm
            ),
            recommendation_tr: format!(
                "Yüksek gerilim iletkenleri ('{}' ↔ '{}') arasındaki boşluğu IPC-2221B sınırına ({:.4} mm) ulaşacak şekilde en az {:.4} mm artırın veya izolasyon yarığı ekleyin.",
                inp.net_a, other_label, inp.ipc_req_mm, deficit
            ),
        });
    }
}

/// Runs a complete, deterministic Design Rule Check (DRC) on `(board, placement, routed)`
/// under `config` and returns a structured [`DrcReport`].
///
/// Validates:
/// 1. Trace widths (global min, net-class min, optional max) and valid geometry
/// 2. Via dimensions (drill, pad diameter, annular ring, aspect ratio, blind/buried span)
/// 3. Outer board outline and internal cutout/hole clearances for traces, vias, and pads
/// 4. Pairwise copper clearances and short circuits across distinct nets
///    (trace–trace, trace–via, via–via, trace–pad, via–pad, pad–pad)
/// 5. `allow_via_in_pad` compliance on same-net pads
/// 6. IPC-2221B Table 6-1 voltage clearances (net-class rules and routed HV copper)
/// 7. Full electrical connectivity per placement net via Union-Find, distinguishing
///    completely unrouted nets ([`DrcViolationKind::UnconnectedNet`]) from partially routed
///    broken nets ([`DrcViolationKind::OpenCircuit`]) and floating/orphan copper
///    ([`DrcViolationKind::FloatingCopper`])
/// 8. Optional component placement courtyard/outline/cutout/overlap checks
pub fn run_drc(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    config: &DrcConfig,
) -> Result<DrcReport, Vec<DfError>> {
    run_drc_with_zones(board, placement, routed, &[], config)
}

/// Runs a complete, deterministic Design Rule Check (DRC) on `(board, placement, routed, zones)`
/// under `config`, auditing filled copper pour clearances, board/cutout margins, short circuits,
/// and copper-pour electrical connectivity alongside traces, vias, and pads.
pub fn run_drc_with_zones(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    zones: &[ResolvedZone],
    config: &DrcConfig,
) -> Result<DrcReport, Vec<DfError>> {
    run_drc_with_pad_shorts(
        board,
        placement,
        routed,
        zones,
        &[],
        &BTreeSet::new(),
        config,
    )
}

/// [`run_drc_with_zones`] plus shorts found on true pad shapes. The placement model has round pads
/// of one radius on one layer; `pad_shorts` adds only what that model did not already report, and
/// `through_pins` names the pins (lowercase refdes, lowercase pin) whose plated barrel joins every
/// copper layer, so copper on any layer connects to them.
pub(crate) fn run_drc_with_pad_shorts(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    zones: &[ResolvedZone],
    pad_shorts: &[PadShort],
    through_pins: &BTreeSet<(String, String)>,
    config: &DrcConfig,
) -> Result<DrcReport, Vec<DfError>> {
    let cfg_issues = config.issues();
    if !cfg_issues.is_empty() {
        return Err(cfg_issues);
    }

    let n_cu = board.copper_layer_count();
    let layer_names: Vec<String> = board.copper_layers().into_iter().map(|s| s.name).collect();
    let rules = board.design_rules();
    let hole_base = rules.edge_clearance_mm.max(rules.min_hole_to_copper_mm);

    let mut ctx = DrcContext {
        board,
        placement,
        routed,
        config,
        layer_names,
        n_cu,
        pad_r: 0.0,
        rule_cache: BTreeMap::new(),
        ipc_cache: BTreeMap::new(),
        margins: MarginTracker::default(),
        violations: Vec::new(),
    };

    if routed.pad_radius_mm.is_finite() && routed.pad_radius_mm >= 0.0 {
        ctx.pad_r = routed.pad_radius_mm;
    } else {
        ctx.push_violation(DrcViolation {
            code: DrcViolationKind::InvalidGeometry.code().to_string(),
            severity: DrcSeverity::Error,
            category: DrcCategory::Manufacturing,
            kind: DrcViolationKind::InvalidGeometry,
            net: String::new(),
            other_net: None,
            refdes: None,
            layer: None,
            layer_name: None,
            position_mm: [0.0, 0.0],
            secondary_position_mm: None,
            actual_value: 0.0,
            required_value: 0.0,
            unit: "mm".to_string(),
            message: format!("invalid pad_radius_mm ({})", routed.pad_radius_mm),
            recommendation: "Set routing.pad_radius_mm to a finite value >= 0 mm.".to_string(),
            recommendation_tr:
                "routing.pad_radius_mm değerini sonlu ve >= 0 mm olacak şekilde düzeltin."
                    .to_string(),
        });
    }

    // 1. Validate traces: geometry, widths, edge clearance, and cutout clearance.
    let mut trace_valid = vec![true; routed.traces.len()];
    let mut trace_clr = vec![0.0_f64; routed.traces.len()];
    let mut trace_ipc = vec![0.0_f64; routed.traces.len()];

    for (i, seg) in routed.traces.iter().enumerate() {
        let seg_layer_name = ctx.layer_name(seg.layer);
        if !is_finite_pt(seg.start_mm)
            || !is_finite_pt(seg.end_mm)
            || !seg.width_mm.is_finite()
            || seg.width_mm <= 0.0
            || seg.layer >= n_cu
        {
            trace_valid[i] = false;
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::InvalidGeometry.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Manufacturing,
                kind: DrcViolationKind::InvalidGeometry,
                net: seg.net.clone(),
                other_net: None,
                refdes: None,
                layer: Some(seg.layer),
                layer_name: seg_layer_name,
                position_mm: finite_pt_or_zero(seg.start_mm),
                secondary_position_mm: None,
                actual_value: finite_or_zero(seg.width_mm),
                required_value: rules.min_trace_width_mm,
                unit: "mm".to_string(),
                message: format!(
                    "trace[{i}] on net '{}' has non-finite geometry, non-positive width ({}), or invalid layer {} (board has {n_cu} copper layers)",
                    seg.net, seg.width_mm, seg.layer
                ),
                recommendation: "Remove or regenerate this trace with finite coordinates, positive width, and a valid copper layer index.".to_string(),
                recommendation_tr: format!(
                    "traces[{i}] izini sonlu koordinatlar, pozitif iz genişliği ve geçerli bakır katman indeksi (0..{n_cu}) ile yeniden oluşturun."
                ),
            });
            continue;
        }

        let eff = ctx.effective_rules(&seg.net);
        trace_clr[i] = eff.clearance_mm;
        trace_ipc[i] = ctx.ipc_clearance_for_net(&seg.net);
        update_min(&mut ctx.margins.min_trace_width, seg.width_mm);

        let mid = midpoint(seg.start_mm, seg.end_mm);
        for rv in board.check_trace(seg.width_mm, eff.clearance_mm, &seg.net) {
            if rv.kind == RuleKind::TraceWidth {
                let is_too_narrow = seg.width_mm < rv.required_mm;
                let kind = if is_too_narrow {
                    DrcViolationKind::TraceWidthMin
                } else {
                    DrcViolationKind::TraceWidthMax
                };
                let (rec_en, rec_tr) = if is_too_narrow {
                    (
                        format!(
                            "Widen trace on net '{}' (class '{}') from {:.4} mm to at least {:.4} mm.",
                            seg.net, eff.class_name, seg.width_mm, rv.required_mm
                        ),
                        format!(
                            "'{}' (sınıf '{}') iz genişliğini {:.4} mm değerinden en az {:.4} mm değerine çıkarın.",
                            seg.net, eff.class_name, seg.width_mm, rv.required_mm
                        ),
                    )
                } else {
                    (
                        format!(
                            "Narrow trace on net '{}' from {:.4} mm to at most {:.4} mm (or raise max_trace_width_mm).",
                            seg.net, seg.width_mm, rv.required_mm
                        ),
                        format!(
                            "'{}' iz genişliğini {:.4} mm değerinden en fazla {:.4} mm değerine düşürün (veya max_trace_width_mm sınırını güncelleyin).",
                            seg.net, seg.width_mm, rv.required_mm
                        ),
                    )
                };
                ctx.push_violation(DrcViolation {
                    code: kind.code().to_string(),
                    severity: DrcSeverity::Error,
                    category: DrcCategory::TraceWidth,
                    kind,
                    net: seg.net.clone(),
                    other_net: None,
                    refdes: None,
                    layer: Some(seg.layer),
                    layer_name: seg_layer_name.clone(),
                    position_mm: mid,
                    secondary_position_mm: None,
                    actual_value: finite_or_zero(rv.actual_mm),
                    required_value: finite_or_zero(rv.required_mm),
                    unit: "mm".to_string(),
                    message: rv.message,
                    recommendation: rec_en,
                    recommendation_tr: rec_tr,
                });
            }
        }

        let r_t = 0.5 * seg.width_mm;
        let (raw_edge, edge_pt) =
            segment_outline_clearance(board.outline(), seg.start_mm, seg.end_mm);
        let edge_clr = raw_edge - r_t;
        update_min(&mut ctx.margins.min_edge_clearance, edge_clr);
        if edge_clr < rules.edge_clearance_mm - 1e-9 {
            let deficit = (rules.edge_clearance_mm - edge_clr).max(0.0);
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::EdgeClearance.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Clearance,
                kind: DrcViolationKind::EdgeClearance,
                net: seg.net.clone(),
                other_net: None,
                refdes: None,
                layer: Some(seg.layer),
                layer_name: seg_layer_name.clone(),
                position_mm: finite_pt_or_zero(edge_pt),
                secondary_position_mm: None,
                actual_value: finite_or_zero(edge_clr),
                required_value: rules.edge_clearance_mm,
                unit: "mm".to_string(),
                message: format!(
                    "trace on net '{}' (layer {}) edge clearance is {:.4} mm < required {:.4} mm",
                    seg.net, seg.layer, edge_clr, rules.edge_clearance_mm
                ),
                recommendation: format!(
                    "Pull trace on net '{}' inward from the board outline by at least {:.4} mm.",
                    seg.net, deficit
                ),
                recommendation_tr: format!(
                    "'{}' izini kart dış çerçevesinden içeri doğru en az {:.4} mm çekin (gerekli kenar boşluğu >= {:.4} mm).",
                    seg.net, deficit, rules.edge_clearance_mm
                ),
            });
        }

        for (ci, cutout) in board.cutouts().iter().enumerate() {
            let req = match cutout {
                BoardCutout::Hole { .. } => hole_base,
                BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => rules.edge_clearance_mm,
            };
            let (raw_cut, cut_pt) = segment_cutout_clearance(cutout, seg.start_mm, seg.end_mm);
            let cut_clr = raw_cut - r_t;
            update_min(&mut ctx.margins.min_cutout_clearance, cut_clr);
            if cut_clr < req - 1e-9 {
                let cname = cutout_label(cutout, ci);
                let deficit = (req - cut_clr).max(0.0);
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::CutoutClearance.code().to_string(),
                    severity: DrcSeverity::Error,
                    category: DrcCategory::Clearance,
                    kind: DrcViolationKind::CutoutClearance,
                    net: seg.net.clone(),
                    other_net: None,
                    refdes: None,
                    layer: Some(seg.layer),
                    layer_name: seg_layer_name.clone(),
                    position_mm: finite_pt_or_zero(cut_pt),
                    secondary_position_mm: None,
                    actual_value: finite_or_zero(cut_clr),
                    required_value: req,
                    unit: "mm".to_string(),
                    message: format!(
                        "trace on net '{}' (layer {}) clearance to cutout '{cname}' is {:.4} mm < required {:.4} mm",
                        seg.net, seg.layer, cut_clr, req
                    ),
                    recommendation: format!(
                        "Reroute trace on net '{}' around cutout '{cname}' with at least {:.4} mm additional clearance.",
                        seg.net, deficit
                    ),
                    recommendation_tr: format!(
                        "'{}' izini '{cname}' kesik/montaj deliğinden en az {:.4} mm daha uzağa (hedef >= {:.4} mm) yeniden yönlendirin.",
                        seg.net, deficit, req
                    ),
                });
            }
        }
    }

    // 2. Validate vias: geometry, manufacturing rules, edge clearance, and cutout clearance.
    let mut via_valid = vec![true; routed.vias.len()];
    let mut via_clr = vec![0.0_f64; routed.vias.len()];
    let mut via_ipc = vec![0.0_f64; routed.vias.len()];

    for (i, via) in routed.vias.iter().enumerate() {
        let via_layer_name = ctx.layer_name(via.from_layer);
        if !is_finite_pt(via.position_mm)
            || !via.drill_mm.is_finite()
            || via.drill_mm <= 0.0
            || !via.diameter_mm.is_finite()
            || via.diameter_mm <= 0.0
            || via.from_layer >= n_cu
            || via.to_layer >= n_cu
        {
            via_valid[i] = false;
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::InvalidGeometry.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Manufacturing,
                kind: DrcViolationKind::InvalidGeometry,
                net: via.net.clone(),
                other_net: None,
                refdes: None,
                layer: Some(via.from_layer),
                layer_name: via_layer_name,
                position_mm: finite_pt_or_zero(via.position_mm),
                secondary_position_mm: None,
                actual_value: finite_or_zero(via.diameter_mm),
                required_value: rules.via.min_diameter_mm,
                unit: "mm".to_string(),
                message: format!(
                    "via[{i}] on net '{}' has non-finite geometry, non-positive drill/diameter, or invalid layer span ({}..={})",
                    via.net, via.from_layer, via.to_layer
                ),
                recommendation: "Replace this via with finite coordinates, positive drill/diameter, and valid copper layer indices.".to_string(),
                recommendation_tr: format!(
                    "vias[{i}] yapısını sonlu koordinatlar, pozitif delik/pad çapı ve geçerli bakır katman aralığıyla (0..{n_cu}) düzeltin."
                ),
            });
            continue;
        }

        let eff = ctx.effective_rules(&via.net);
        via_clr[i] = eff.clearance_mm;
        via_ipc[i] = ctx.ipc_clearance_for_net(&via.net);

        for rv in board.check_via(
            via.drill_mm,
            via.diameter_mm,
            via.from_layer,
            via.to_layer,
            &via.net,
        ) {
            let (kind, rec_en, rec_tr) = match rv.kind {
                RuleKind::ViaDrill => (
                    DrcViolationKind::ViaDrill,
                    format!(
                        "Increase via drill on net '{}' to at least {:.4} mm (and adjust pad diameter to preserve annular ring).",
                        via.net, rv.required_mm
                    ),
                    format!(
                        "'{}' üzerindeki via delik çapını en az {:.4} mm yapın ve halka genişliğini koruyacak şekilde pad çapını büyütün.",
                        via.net, rv.required_mm
                    ),
                ),
                RuleKind::ViaDiameter => (
                    DrcViolationKind::ViaDiameter,
                    format!(
                        "Increase via pad diameter on net '{}' to at least {:.4} mm.",
                        via.net, rv.required_mm
                    ),
                    format!(
                        "'{}' üzerindeki via pad dış çapını en az {:.4} mm değerine yükseltin.",
                        via.net, rv.required_mm
                    ),
                ),
                RuleKind::ViaAnnularRing => (
                    DrcViolationKind::ViaAnnularRing,
                    format!(
                        "Increase via pad diameter (or reduce drill within min_drill) so annular ring (diameter - drill)/2 >= {:.4} mm.",
                        rv.required_mm
                    ),
                    format!(
                        "Via halka genişliği (pad - delik)/2 >= {:.4} mm olacak şekilde via pad çapını artırın (en az {:.4} mm).",
                        rv.required_mm,
                        via.drill_mm + 2.0 * rv.required_mm
                    ),
                ),
                RuleKind::ViaAspectRatio => (
                    DrcViolationKind::ViaAspectRatio,
                    format!(
                        "Increase via drill diameter to at least {:.4} mm to satisfy max_aspect_ratio ({:.1}:1).",
                        rv.required_mm, rules.via.max_aspect_ratio
                    ),
                    format!(
                        "Delik kaplama en-boy oranını ({:.1}:1 sınırı) sağlamak için via delik çapını en az {:.4} mm yapın.",
                        rules.via.max_aspect_ratio, rv.required_mm
                    ),
                ),
                _ => (
                    DrcViolationKind::ViaLayerSpan,
                    format!(
                        "Use a through-hole via (0..={}) or enable allow_blind_buried on a >= 4-layer stackup.",
                        n_cu.saturating_sub(1)
                    ),
                    format!(
                        "Tam geçişli via (0..={}) kullanın veya >= 4 katmanlı yığında allow_blind_buried seçeneğini etkinleştirin.",
                        n_cu.saturating_sub(1)
                    ),
                ),
            };
            ctx.push_violation(DrcViolation {
                code: kind.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Manufacturing,
                kind,
                net: via.net.clone(),
                other_net: None,
                refdes: None,
                layer: Some(via.from_layer),
                layer_name: via_layer_name.clone(),
                position_mm: via.position_mm,
                secondary_position_mm: None,
                actual_value: finite_or_zero(rv.actual_mm),
                required_value: finite_or_zero(rv.required_mm),
                unit: "mm".to_string(),
                message: rv.message,
                recommendation: rec_en,
                recommendation_tr: rec_tr,
            });
        }

        let r_v = 0.5 * via.diameter_mm;
        let edge_clr = board.outline().signed_inward_clearance_mm(via.position_mm) - r_v;
        update_min(&mut ctx.margins.min_edge_clearance, edge_clr);
        if edge_clr < rules.edge_clearance_mm - 1e-9 {
            let deficit = (rules.edge_clearance_mm - edge_clr).max(0.0);
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::EdgeClearance.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Clearance,
                kind: DrcViolationKind::EdgeClearance,
                net: via.net.clone(),
                other_net: None,
                refdes: None,
                layer: Some(via.from_layer),
                layer_name: via_layer_name.clone(),
                position_mm: via.position_mm,
                secondary_position_mm: None,
                actual_value: finite_or_zero(edge_clr),
                required_value: rules.edge_clearance_mm,
                unit: "mm".to_string(),
                message: format!(
                    "via on net '{}' edge clearance is {:.4} mm < required {:.4} mm",
                    via.net, edge_clr, rules.edge_clearance_mm
                ),
                recommendation: format!(
                    "Move via on net '{}' inward from the board edge by at least {:.4} mm.",
                    via.net, deficit
                ),
                recommendation_tr: format!(
                    "'{}' üzerindeki via'yı kart kenarından içeri doğru en az {:.4} mm kaydırın.",
                    via.net, deficit
                ),
            });
        }

        for (ci, cutout) in board.cutouts().iter().enumerate() {
            let req = match cutout {
                BoardCutout::Hole { .. } => hole_base,
                BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => rules.edge_clearance_mm,
            };
            let cut_clr = cutout.signed_outside_clearance_mm(via.position_mm) - r_v;
            update_min(&mut ctx.margins.min_cutout_clearance, cut_clr);
            if cut_clr < req - 1e-9 {
                let cname = cutout_label(cutout, ci);
                let deficit = (req - cut_clr).max(0.0);
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::CutoutClearance.code().to_string(),
                    severity: DrcSeverity::Error,
                    category: DrcCategory::Clearance,
                    kind: DrcViolationKind::CutoutClearance,
                    net: via.net.clone(),
                    other_net: None,
                    refdes: None,
                    layer: Some(via.from_layer),
                    layer_name: via_layer_name.clone(),
                    position_mm: via.position_mm,
                    secondary_position_mm: None,
                    actual_value: finite_or_zero(cut_clr),
                    required_value: req,
                    unit: "mm".to_string(),
                    message: format!(
                        "via on net '{}' clearance to cutout '{cname}' is {:.4} mm < required {:.4} mm",
                        via.net, cut_clr, req
                    ),
                    recommendation: format!(
                        "Relocate via on net '{}' at least {:.4} mm farther from cutout '{cname}'.",
                        via.net, deficit
                    ),
                    recommendation_tr: format!(
                        "'{}' üzerindeki via'yı '{cname}' kesik/montaj deliğinden en az {:.4} mm uzağa taşıyın.",
                        via.net, deficit
                    ),
                });
            }
        }
    }

    // 3. Pairwise copper clearances & short circuits: trace-trace, trace-via, via-via.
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
            if a.layer != b.layer || a.net.trim().eq_ignore_ascii_case(b.net.trim()) {
                continue;
            }
            let (d, p_a, p_b) =
                segment_to_segment_closest(a.start_mm, a.end_mm, b.start_mm, b.end_mm);
            let gap = d - 0.5 * (a.width_mm + b.width_mm);
            let req = trace_clr[i].max(trace_clr[j]);
            let ipc_req = trace_ipc[i].max(trace_ipc[j]);
            let (net_first, net_second) =
                if a.net.trim().to_ascii_lowercase() <= b.net.trim().to_ascii_lowercase() {
                    (a.net.as_str(), b.net.as_str())
                } else {
                    (b.net.as_str(), a.net.as_str())
                };
            check_copper_pair(
                &mut ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::TraceToTraceClearance,
                    net_a: net_first,
                    net_b: Some(net_second),
                    layer: a.layer,
                    pos_mm: midpoint(p_a, p_b),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: "trace",
                    desc_b: "trace",
                },
            );
        }

        for (vi, via) in routed.vias.iter().enumerate() {
            if !via_valid[vi]
                || !via.spans_layer(a.layer)
                || a.net.trim().eq_ignore_ascii_case(via.net.trim())
            {
                continue;
            }
            let (proj, d) = closest_point_on_segment(via.position_mm, a.start_mm, a.end_mm);
            let gap = d - 0.5 * (a.width_mm + via.diameter_mm);
            let req = trace_clr[i].max(via_clr[vi]);
            let ipc_req = trace_ipc[i].max(via_ipc[vi]);
            check_copper_pair(
                &mut ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::TraceToViaClearance,
                    net_a: &a.net,
                    net_b: Some(&via.net),
                    layer: a.layer,
                    pos_mm: midpoint(proj, via.position_mm),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: "trace",
                    desc_b: "via",
                },
            );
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
            if a.net.trim().eq_ignore_ascii_case(b.net.trim()) || !spans_overlap(sa, b.layer_span())
            {
                continue;
            }
            let gap = dist2(a.position_mm, b.position_mm) - 0.5 * (a.diameter_mm + b.diameter_mm);
            let req = via_clr[i].max(via_clr[j]);
            let ipc_req = via_ipc[i].max(via_ipc[j]);
            let shared_layer = sa.0.max(b.layer_span().0);
            let (net_first, net_second) =
                if a.net.trim().to_ascii_lowercase() <= b.net.trim().to_ascii_lowercase() {
                    (a.net.as_str(), b.net.as_str())
                } else {
                    (b.net.as_str(), a.net.as_str())
                };
            check_copper_pair(
                &mut ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::ViaToViaClearance,
                    net_a: net_first,
                    net_b: Some(net_second),
                    layer: shared_layer,
                    pos_mm: midpoint(a.position_mm, b.position_mm),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: "via",
                    desc_b: "via",
                },
            );
        }
    }

    // 4. Collect all component pads and check pad-edge, pad-cutout, pad-pad, trace-pad, via-pad.
    let pads = collect_pads(&mut ctx);
    let pad_r = ctx.pad_r;

    for pad in &pads {
        let pad_layer_name = ctx.layer_name(pad.layer);
        let edge_clr = board.outline().signed_inward_clearance_mm(pad.pos_mm) - pad_r;
        update_min(&mut ctx.margins.min_edge_clearance, edge_clr);
        if edge_clr < rules.edge_clearance_mm - 1e-9 {
            let deficit = (rules.edge_clearance_mm - edge_clr).max(0.0);
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::EdgeClearance.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Clearance,
                kind: DrcViolationKind::EdgeClearance,
                net: pad.net_name.clone().unwrap_or_default(),
                other_net: None,
                refdes: Some(pad.refdes.clone()),
                layer: Some(pad.layer),
                layer_name: pad_layer_name.clone(),
                position_mm: pad.pos_mm,
                secondary_position_mm: None,
                actual_value: finite_or_zero(edge_clr),
                required_value: rules.edge_clearance_mm,
                unit: "mm".to_string(),
                message: format!(
                    "pad {}.{} (layer {}) edge clearance is {:.4} mm < required {:.4} mm",
                    pad.refdes, pad.pin_name, pad.layer, edge_clr, rules.edge_clearance_mm
                ),
                recommendation: format!(
                    "Move component '{}' inward by at least {:.4} mm so pad {}.{} clears the board edge.",
                    pad.refdes, deficit, pad.refdes, pad.pin_name
                ),
                recommendation_tr: format!(
                    "'{}.{}' pad'inin kart kenarına boşluğunu sağlamak için '{}' bileşenini içeri doğru en az {:.4} mm taşıyın.",
                    pad.refdes, pad.pin_name, pad.refdes, deficit
                ),
            });
        }

        for (ci, cutout) in board.cutouts().iter().enumerate() {
            let req = match cutout {
                BoardCutout::Hole { .. } => hole_base,
                BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => rules.edge_clearance_mm,
            };
            let cut_clr = cutout.signed_outside_clearance_mm(pad.pos_mm) - pad_r;
            update_min(&mut ctx.margins.min_cutout_clearance, cut_clr);
            if cut_clr < req - 1e-9 {
                let cname = cutout_label(cutout, ci);
                let deficit = (req - cut_clr).max(0.0);
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::CutoutClearance.code().to_string(),
                    severity: DrcSeverity::Error,
                    category: DrcCategory::Clearance,
                    kind: DrcViolationKind::CutoutClearance,
                    net: pad.net_name.clone().unwrap_or_default(),
                    other_net: None,
                    refdes: Some(pad.refdes.clone()),
                    layer: Some(pad.layer),
                    layer_name: pad_layer_name.clone(),
                    position_mm: pad.pos_mm,
                    secondary_position_mm: None,
                    actual_value: finite_or_zero(cut_clr),
                    required_value: req,
                    unit: "mm".to_string(),
                    message: format!(
                        "pad {}.{} (layer {}) clearance to cutout '{cname}' is {:.4} mm < required {:.4} mm",
                        pad.refdes, pad.pin_name, pad.layer, cut_clr, req
                    ),
                    recommendation: format!(
                        "Move component '{}' at least {:.4} mm away from cutout '{cname}'.",
                        pad.refdes, deficit
                    ),
                    recommendation_tr: format!(
                        "'{}' bileşenini '{cname}' kesik/montaj deliğinden en az {:.4} mm uzağa taşıyın.",
                        pad.refdes, deficit
                    ),
                });
            }
        }
    }

    // Pad-to-pad clearances & shorts.
    for (i, a) in pads.iter().enumerate() {
        for b in pads.iter().skip(i + 1) {
            if a.layer != b.layer {
                continue;
            }
            let same_net = match (&a.net_lc, &b.net_lc) {
                (Some(na), Some(nb)) => na == nb,
                _ => false,
            };
            if same_net {
                continue;
            }
            let gap = dist2(a.pos_mm, b.pos_mm) - 2.0 * pad_r;
            let req = a.clearance_mm.max(b.clearance_mm);
            let ipc_req = a.ipc_voltage_clearance_mm.max(b.ipc_voltage_clearance_mm);
            let key_a = (
                a.net_lc.as_deref().unwrap_or(""),
                a.refdes.to_ascii_lowercase(),
                a.pin_name.to_ascii_lowercase(),
            );
            let key_b = (
                b.net_lc.as_deref().unwrap_or(""),
                b.refdes.to_ascii_lowercase(),
                b.pin_name.to_ascii_lowercase(),
            );
            let (first, second) = if key_a <= key_b { (a, b) } else { (b, a) };
            let desc_a = format!("pad {}.{}", first.refdes, first.pin_name);
            let desc_b = format!("pad {}.{}", second.refdes, second.pin_name);
            check_copper_pair(
                &mut ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::PadToPadClearance,
                    net_a: first.net_name.as_deref().unwrap_or(""),
                    net_b: second.net_name.as_deref(),
                    layer: first.layer,
                    pos_mm: midpoint(first.pos_mm, second.pos_mm),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: &desc_a,
                    desc_b: &desc_b,
                },
            );
        }
    }

    // Trace-to-pad and via-to-pad clearances, shorts, and via-in-pad.
    for pad in &pads {
        let pad_desc = format!("pad {}.{}", pad.refdes, pad.pin_name);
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
            let (proj, d) = closest_point_on_segment(pad.pos_mm, seg.start_mm, seg.end_mm);
            let gap = d - (0.5 * seg.width_mm + pad_r);
            let req = trace_clr[ti].max(pad.clearance_mm);
            let ipc_req = trace_ipc[ti].max(pad.ipc_voltage_clearance_mm);
            check_copper_pair(
                &mut ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::TraceToPadClearance,
                    net_a: &seg.net,
                    net_b: pad.net_name.as_deref(),
                    layer: seg.layer,
                    pos_mm: midpoint(proj, pad.pos_mm),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: "trace",
                    desc_b: &pad_desc,
                },
            );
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
                    let vip_layer_name = ctx.layer_name(pad.layer);
                    ctx.push_violation(DrcViolation {
                        code: DrcViolationKind::ViaInPad.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::Manufacturing,
                        kind: DrcViolationKind::ViaInPad,
                        net: via.net.clone(),
                        other_net: None,
                        refdes: Some(pad.refdes.clone()),
                        layer: Some(pad.layer),
                        layer_name: vip_layer_name,
                        position_mm: via.position_mm,
                        secondary_position_mm: Some(pad.pos_mm),
                        actual_value: finite_or_zero(gap),
                        required_value: 0.0,
                        unit: "mm".to_string(),
                        message: format!(
                            "via on net '{}' overlaps same-net pad {}.{} (allow_via_in_pad = false, overlap {:.4} mm)",
                            via.net, pad.refdes, pad.pin_name, -gap
                        ),
                        recommendation: format!(
                            "Fan out the via on net '{}' outside pad {}.{} with a short escape trace, or enable filled/capped allow_via_in_pad.",
                            via.net, pad.refdes, pad.pin_name
                        ),
                        recommendation_tr: format!(
                            "'{}' üzerindeki via'yı kısa bir çıkış iziyle '{}.{}' pad'inin dışına taşıyın veya doldurulmuş/kapaklı via-in-pad (allow_via_in_pad) kuralını etkinleştirin.",
                            via.net, pad.refdes, pad.pin_name
                        ),
                    });
                }
            } else {
                let req = via_clr[vi].max(pad.clearance_mm);
                let ipc_req = via_ipc[vi].max(pad.ipc_voltage_clearance_mm);
                check_copper_pair(
                    &mut ctx,
                    PairCheckInput {
                        clearance_kind: DrcViolationKind::ViaToPadClearance,
                        net_a: &via.net,
                        net_b: pad.net_name.as_deref(),
                        layer: pad.layer,
                        pos_mm: midpoint(via.position_mm, pad.pos_mm),
                        gap_mm: gap,
                        req_clearance_mm: req,
                        ipc_req_mm: ipc_req,
                        desc_a: "via",
                        desc_b: &pad_desc,
                    },
                );
            }
        }
    }

    // 4b. Validate filled copper pour zones: board edge, cutout, trace, via, pad, and zone-zone clearances.
    if !zones.is_empty() {
        check_zones_drc(
            &mut ctx,
            zones,
            &trace_valid,
            &trace_clr,
            &trace_ipc,
            &via_valid,
            &via_clr,
            &via_ipc,
            &pads,
            hole_base,
        );
    }

    // 5. IPC-2221B net-class voltage clearance rule check.
    if config.check_voltage_clearance {
        for rv in board.check_voltage_clearances(config.voltage_environment) {
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::VoltageClearance.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Clearance,
                kind: DrcViolationKind::VoltageClearance,
                net: rv.net.clone(),
                other_net: None,
                refdes: None,
                layer: None,
                layer_name: None,
                position_mm: [0.0, 0.0],
                secondary_position_mm: None,
                actual_value: finite_or_zero(rv.actual_mm),
                required_value: finite_or_zero(rv.required_mm),
                unit: "mm".to_string(),
                message: rv.message,
                recommendation: format!(
                    "Increase design_rules.net_classes.{}.clearance_mm from {:.4} mm to at least {:.4} mm for IPC-2221B ({:?}).",
                    rv.net, rv.actual_mm, rv.required_mm, config.voltage_environment
                ),
                recommendation_tr: format!(
                    "IPC-2221B ({:?}) güvenliği için '{}' net sınıfının clearance_mm kuralını {:.4} mm değerinden en az {:.4} mm değerine yükseltin.",
                    config.voltage_environment, rv.net, rv.actual_mm, rv.required_mm
                ),
            });
        }
    }

    // 6. Optional component placement / courtyard validation.
    if config.check_placement {
        let comp_map: BTreeMap<String, &PlacedComponent> = placement
            .components
            .iter()
            .map(|c| (c.refdes.trim().to_ascii_lowercase(), c))
            .collect();
        for pv in placement.validate_against_board(board, config.component_clearance_mm) {
            let (canon_refdes, canon_other, pos, layer, message) = if pv.kind
                == PlacementViolationKind::ComponentOverlap
            {
                let other_raw = pv.other_refdes.as_deref().unwrap_or("");
                let (r1, r2) = if pv.refdes.trim().to_ascii_lowercase()
                    <= other_raw.trim().to_ascii_lowercase()
                {
                    (pv.refdes.clone(), other_raw.to_string())
                } else {
                    (other_raw.to_string(), pv.refdes.clone())
                };
                let c1 = comp_map.get(&r1.trim().to_ascii_lowercase()).copied();
                let c2 = comp_map.get(&r2.trim().to_ascii_lowercase()).copied();
                let pos = match (c1, c2) {
                    (Some(a), Some(b)) => midpoint(
                        finite_pt_or_zero(a.position_mm),
                        finite_pt_or_zero(b.position_mm),
                    ),
                    (Some(a), None) => finite_pt_or_zero(a.position_mm),
                    (None, Some(b)) => finite_pt_or_zero(b.position_mm),
                    (None, None) => [0.0, 0.0],
                };
                let layer = c1.or(c2).map(|c| component_copper_layer(c.side, n_cu));
                let side_str = c1.or(c2).map(|c| format!("{:?}", c.side));
                let msg = match side_str {
                        Some(s) => format!(
                            "components '{r1}' and '{r2}' ({s}) separation {:.4} mm < required {:.4} mm",
                            pv.actual_mm, pv.required_mm
                        ),
                        None => pv.message,
                    };
                let other_opt = if r2.is_empty() { None } else { Some(r2) };
                (r1, other_opt, pos, layer, msg)
            } else {
                let comp_opt = comp_map
                    .get(&pv.refdes.trim().to_ascii_lowercase())
                    .copied();
                let pos = comp_opt.map_or([0.0, 0.0], |c| finite_pt_or_zero(c.position_mm));
                let layer = comp_opt.map(|c| component_copper_layer(c.side, n_cu));
                (
                    pv.refdes.clone(),
                    pv.other_refdes.clone(),
                    pos,
                    layer,
                    pv.message,
                )
            };
            let (rec_en, rec_tr) = match pv.kind {
                PlacementViolationKind::OutOfBoard | PlacementViolationKind::EdgeClearance => (
                    format!(
                        "Move component '{canon_refdes}' inside the board outline with >= {:.4} mm edge margin.",
                        pv.required_mm
                    ),
                    format!(
                        "'{canon_refdes}' bileşenini kart dış çerçevesinden içeri doğru en az {:.4} mm pay bırakacak şekilde taşıyın.",
                        pv.required_mm
                    ),
                ),
                PlacementViolationKind::CutoutOverlap => (
                    format!(
                        "Relocate component '{canon_refdes}' clear of the mechanical cutout/mounting hole (>= {:.4} mm).",
                        pv.required_mm
                    ),
                    format!(
                        "'{canon_refdes}' bileşenini mekanik kesik/montaj deliğinden en az {:.4} mm uzağa yerleştirin.",
                        pv.required_mm
                    ),
                ),
                PlacementViolationKind::ComponentOverlap => {
                    let other = canon_other.as_deref().unwrap_or("peer");
                    (
                        format!(
                            "Separate components '{canon_refdes}' and '{other}' on the same side to >= {:.4} mm courtyard spacing (or move one to the opposite side).",
                            pv.required_mm
                        ),
                        format!(
                            "Aynı yüzeydeki '{canon_refdes}' ile '{other}' bileşenlerinin gövde boşluğunu en az {:.4} mm olacak şekilde ayırın (veya birini karşı yüzeye alın).",
                            pv.required_mm
                        ),
                    )
                }
                PlacementViolationKind::InvalidGeometry => (
                    format!(
                        "Fix non-finite coordinates or non-positive footprint dimensions on component '{canon_refdes}'."
                    ),
                    format!(
                        "'{canon_refdes}' bileşenindeki geçersiz konum/boyut değerlerini sonlu ve pozitif olacak şekilde düzeltin."
                    ),
                ),
            };
            let pv_layer_name = layer.and_then(|li| ctx.layer_name(li));
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::PlacementViolation.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Placement,
                kind: DrcViolationKind::PlacementViolation,
                net: String::new(),
                other_net: canon_other,
                refdes: Some(canon_refdes),
                layer,
                layer_name: pv_layer_name,
                position_mm: pos,
                secondary_position_mm: None,
                actual_value: finite_or_zero(pv.actual_mm),
                required_value: finite_or_zero(pv.required_mm),
                unit: "mm".to_string(),
                message,
                recommendation: rec_en,
                recommendation_tr: rec_tr,
            });
        }
    }

    add_pad_shape_shorts(&mut ctx, pad_shorts);

    // 7. Electrical connectivity (open circuits, unconnected nets, floating/orphan copper).
    let nets =
        check_connectivity_and_hygiene(&mut ctx, &trace_valid, &via_valid, zones, through_pins);

    // 8. Deterministic sort of violations and tally summary metrics.
    sort_violations(&mut ctx.violations);
    let nets = attach_per_net_violation_counts(nets, &ctx.violations);
    let summary = build_summary(&ctx, &nets, pads.len());

    let board_name = if !routed.board_name.is_empty() {
        routed.board_name.clone()
    } else {
        board.config().name.clone()
    };

    Ok(DrcReport {
        board_name,
        copper_layers: n_cu,
        pad_radius_mm: ctx.pad_r,
        config: config.clone(),
        summary,
        nets,
        violations: ctx.violations,
    })
}

fn bbox_within(a: [f64; 4], b: [f64; 4], margin: f64) -> bool {
    a[0] <= b[2] + margin && a[2] >= b[0] - margin && a[1] <= b[3] + margin && a[3] >= b[1] - margin
}

fn cutout_probe_point(cutout: &BoardCutout) -> Option<[f64; 2]> {
    match cutout {
        BoardCutout::Hole { center_mm, .. } => Some(*center_mm),
        BoardCutout::Slot {
            origin_mm,
            width_mm,
            height_mm,
            ..
        } => Some([
            origin_mm[0] + 0.5 * width_mm,
            origin_mm[1] + 0.5 * height_mm,
        ]),
        BoardCutout::Polygon { points_mm, .. } => points_mm.first().copied(),
    }
}

#[allow(clippy::too_many_arguments)]
fn check_zones_drc(
    ctx: &mut DrcContext<'_>,
    zones: &[ResolvedZone],
    trace_valid: &[bool],
    trace_clr: &[f64],
    trace_ipc: &[f64],
    via_valid: &[bool],
    via_clr: &[f64],
    via_ipc: &[f64],
    pads: &[DrcPad],
    hole_base: f64,
) {
    let board = ctx.board;
    let routed = ctx.routed;
    let rules = board.design_rules();
    let n_cu = ctx.n_cu;
    let pad_r = ctx.pad_r;

    struct FlatIsland<'a> {
        zone_id: &'a str,
        net: &'a str,
        net_lc: String,
        layer: usize,
        req_clr: f64,
        ipc_clr: f64,
        poly: &'a [[f64; 2]],
        bbox: [f64; 4],
    }

    let mut flat: Vec<FlatIsland<'_>> = Vec::new();
    for z in zones {
        if z.layer_index >= n_cu {
            continue;
        }
        let eff = ctx.effective_rules(&z.net);
        let req_clr = z.clearance_mm.max(eff.clearance_mm);
        let ipc_clr = ctx.ipc_clearance_for_net(&z.net);
        let net_lc = z.net.trim().to_ascii_lowercase();
        for isl in &z.islands {
            if isl.len() < 3 {
                continue;
            }
            if let Some(bbox) = polygon_bbox(isl) {
                flat.push(FlatIsland {
                    zone_id: &z.id,
                    net: &z.net,
                    net_lc: net_lc.clone(),
                    layer: z.layer_index,
                    req_clr,
                    ipc_clr,
                    poly: isl,
                    bbox,
                });
            }
        }
    }

    for fi in &flat {
        let z_layer_name = ctx.layer_name(fi.layer);
        let m = fi.poly.len();

        // 1. Board outer edge clearance (report single worst point per island)
        let mut worst_edge = (f64::INFINITY, fi.poly[0]);
        for k in 0..m {
            let (clr, pt) =
                segment_outline_clearance(board.outline(), fi.poly[k], fi.poly[(k + 1) % m]);
            if clr < worst_edge.0 {
                worst_edge = (clr, pt);
            }
        }
        update_min(&mut ctx.margins.min_edge_clearance, worst_edge.0);
        if worst_edge.0 < rules.edge_clearance_mm - 1e-4 {
            let deficit = (rules.edge_clearance_mm - worst_edge.0).max(0.0);
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::EdgeClearance.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::Clearance,
                kind: DrcViolationKind::EdgeClearance,
                net: fi.net.to_string(),
                other_net: None,
                refdes: None,
                layer: Some(fi.layer),
                layer_name: z_layer_name.clone(),
                position_mm: finite_pt_or_zero(worst_edge.1),
                secondary_position_mm: None,
                actual_value: finite_or_zero(worst_edge.0),
                required_value: rules.edge_clearance_mm,
                unit: "mm".to_string(),
                message: format!(
                    "copper zone '{}' on net '{}' (layer {}) edge clearance is {:.4} mm < required {:.4} mm",
                    fi.zone_id, fi.net, fi.layer, worst_edge.0, rules.edge_clearance_mm
                ),
                recommendation: format!(
                    "Refill zone '{}' (B) or pull its outline inward by at least {:.4} mm from the board edge.",
                    fi.zone_id, deficit
                ),
                recommendation_tr: format!(
                    "'{}' bakır alanını B ile yenileyin veya kart kenarından en az {:.4} mm içeri çekin.",
                    fi.zone_id, deficit
                ),
            });
        }

        // 2. Cutout / mounting-hole clearance (report single worst point per island per cutout)
        for (ci, cutout) in board.cutouts().iter().enumerate() {
            let req = match cutout {
                BoardCutout::Hole { .. } => hole_base,
                BoardCutout::Slot { .. } | BoardCutout::Polygon { .. } => rules.edge_clearance_mm,
            };
            let mut worst_cut = (f64::INFINITY, fi.poly[0]);
            if let Some(probe) = cutout_probe_point(cutout) {
                if point_in_polygon(probe, fi.poly) {
                    worst_cut = (-req, probe);
                }
            }
            if worst_cut.0 > 0.0 {
                for k in 0..m {
                    let (clr, pt) =
                        segment_cutout_clearance(cutout, fi.poly[k], fi.poly[(k + 1) % m]);
                    if clr < worst_cut.0 {
                        worst_cut = (clr, pt);
                    }
                }
            }
            update_min(&mut ctx.margins.min_cutout_clearance, worst_cut.0);
            if worst_cut.0 < req - 1e-4 {
                let cname = cutout_label(cutout, ci);
                let deficit = (req - worst_cut.0).max(0.0);
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::CutoutClearance.code().to_string(),
                    severity: DrcSeverity::Error,
                    category: DrcCategory::Clearance,
                    kind: DrcViolationKind::CutoutClearance,
                    net: fi.net.to_string(),
                    other_net: None,
                    refdes: None,
                    layer: Some(fi.layer),
                    layer_name: z_layer_name.clone(),
                    position_mm: finite_pt_or_zero(worst_cut.1),
                    secondary_position_mm: None,
                    actual_value: finite_or_zero(worst_cut.0),
                    required_value: req,
                    unit: "mm".to_string(),
                    message: format!(
                        "copper zone '{}' on net '{}' (layer {}) clearance to cutout '{cname}' is {:.4} mm < required {:.4} mm",
                        fi.zone_id, fi.net, fi.layer, worst_cut.0, req
                    ),
                    recommendation: format!(
                        "Refill copper zone '{}' so it clears cutout '{cname}' by at least {:.4} mm more.",
                        fi.zone_id, deficit
                    ),
                    recommendation_tr: format!(
                        "'{}' bakır alanını '{cname}' kesik/deliğinden en az {:.4} mm daha uzak olacak şekilde yenileyin.",
                        fi.zone_id, deficit
                    ),
                });
            }
        }

        // 3. Zone-to-other-net tracks
        let z_desc = format!("zone {}", fi.zone_id);
        for (ti, seg) in routed.traces.iter().enumerate() {
            if !trace_valid[ti] || seg.layer != fi.layer {
                continue;
            }
            let same_net = !fi.net_lc.is_empty() && seg.net.trim().eq_ignore_ascii_case(&fi.net_lc);
            if same_net {
                continue;
            }
            let req = fi.req_clr.max(trace_clr[ti]);
            let ipc_req = fi.ipc_clr.max(trace_ipc[ti]);
            let margin = req.max(ipc_req) + 0.5 * seg.width_mm + 0.05;
            let t_bbox = [
                seg.start_mm[0].min(seg.end_mm[0]),
                seg.start_mm[1].min(seg.end_mm[1]),
                seg.start_mm[0].max(seg.end_mm[0]),
                seg.start_mm[1].max(seg.end_mm[1]),
            ];
            if !bbox_within(fi.bbox, t_bbox, margin) {
                continue;
            }
            let (d, p_s, p_z) = segment_to_filled_poly_dist(seg.start_mm, seg.end_mm, fi.poly);
            let gap = d - 0.5 * seg.width_mm;
            check_copper_pair(
                ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::ZoneClearance,
                    net_a: fi.net,
                    net_b: Some(&seg.net),
                    layer: fi.layer,
                    pos_mm: midpoint(p_s, p_z),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: &z_desc,
                    desc_b: "trace",
                },
            );
        }

        // 4. Zone-to-other-net vias
        for (vi, via) in routed.vias.iter().enumerate() {
            if !via_valid[vi] || !via.spans_layer(fi.layer) {
                continue;
            }
            let same_net = !fi.net_lc.is_empty() && via.net.trim().eq_ignore_ascii_case(&fi.net_lc);
            if same_net {
                continue;
            }
            let req = fi.req_clr.max(via_clr[vi]);
            let ipc_req = fi.ipc_clr.max(via_ipc[vi]);
            let margin = req.max(ipc_req) + 0.5 * via.diameter_mm + 0.05;
            let v_bbox = [
                via.position_mm[0],
                via.position_mm[1],
                via.position_mm[0],
                via.position_mm[1],
            ];
            if !bbox_within(fi.bbox, v_bbox, margin) {
                continue;
            }
            let (d, p_z) = point_to_filled_poly_dist(via.position_mm, fi.poly);
            let gap = d - 0.5 * via.diameter_mm;
            check_copper_pair(
                ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::ZoneClearance,
                    net_a: fi.net,
                    net_b: Some(&via.net),
                    layer: fi.layer,
                    pos_mm: midpoint(via.position_mm, p_z),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: &z_desc,
                    desc_b: "via",
                },
            );
        }

        // 5. Zone-to-other-net pads
        for pad in pads {
            if pad.layer != fi.layer {
                continue;
            }
            let same_net =
                !fi.net_lc.is_empty() && pad.net_lc.as_deref().is_some_and(|n| n == fi.net_lc);
            if same_net {
                continue;
            }
            let req = fi.req_clr.max(pad.clearance_mm);
            let ipc_req = fi.ipc_clr.max(pad.ipc_voltage_clearance_mm);
            let margin = req.max(ipc_req) + pad_r + 0.05;
            let p_bbox = [pad.pos_mm[0], pad.pos_mm[1], pad.pos_mm[0], pad.pos_mm[1]];
            if !bbox_within(fi.bbox, p_bbox, margin) {
                continue;
            }
            let (d, p_z) = point_to_filled_poly_dist(pad.pos_mm, fi.poly);
            let gap = d - pad_r;
            let p_desc = format!("pad {}.{}", pad.refdes, pad.pin_name);
            check_copper_pair(
                ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::ZoneClearance,
                    net_a: fi.net,
                    net_b: pad.net_name.as_deref(),
                    layer: fi.layer,
                    pos_mm: midpoint(pad.pos_mm, p_z),
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: &z_desc,
                    desc_b: &p_desc,
                },
            );
        }
    }

    // 6. Zone-to-other-net zone clearances & shorts on the same layer
    for i in 0..flat.len() {
        let a = &flat[i];
        for b in flat.iter().skip(i + 1) {
            if a.layer != b.layer {
                continue;
            }
            let same_net = !a.net_lc.is_empty() && a.net_lc == b.net_lc;
            if same_net {
                continue;
            }
            let req = a.req_clr.max(b.req_clr);
            let ipc_req = a.ipc_clr.max(b.ipc_clr);
            if !bbox_within(a.bbox, b.bbox, req.max(ipc_req) + 0.05) {
                continue;
            }
            let (gap, witness) = filled_poly_to_filled_poly_dist(a.poly, b.poly);
            let desc_a = format!("zone {}", a.zone_id);
            let desc_b = format!("zone {}", b.zone_id);
            check_copper_pair(
                ctx,
                PairCheckInput {
                    clearance_kind: DrcViolationKind::ZoneClearance,
                    net_a: a.net,
                    net_b: if b.net.is_empty() { None } else { Some(b.net) },
                    layer: a.layer,
                    pos_mm: witness,
                    gap_mm: gap,
                    req_clearance_mm: req,
                    ipc_req_mm: ipc_req,
                    desc_a: &desc_a,
                    desc_b: &desc_b,
                },
            );
        }
    }
}

struct PinNetEntry {
    net_name: String,
    net_lc: String,
    clearance_mm: f64,
    ipc_clearance_mm: f64,
}

fn collect_pads(ctx: &mut DrcContext<'_>) -> Vec<DrcPad> {
    let board = ctx.board;
    let placement = ctx.placement;
    let rules = board.design_rules();
    let n_cu = ctx.n_cu;
    let comp_map: BTreeMap<String, &PlacedComponent> = placement
        .components
        .iter()
        .map(|c| (c.refdes.trim().to_ascii_lowercase(), c))
        .collect();

    let mut pin_net_map: BTreeMap<(String, String), PinNetEntry> = BTreeMap::new();
    for net in &placement.nets {
        let n_lc = net.name.trim().to_ascii_lowercase();
        let clr = ctx.effective_rules(&net.name).clearance_mm;
        let ipc = ctx.ipc_clearance_for_net(&net.name);
        for (refdes, pin) in &net.pins {
            let key = (
                refdes.trim().to_ascii_lowercase(),
                pin.trim().to_ascii_lowercase(),
            );
            pin_net_map.insert(
                key,
                PinNetEntry {
                    net_name: net.name.clone(),
                    net_lc: n_lc.clone(),
                    clearance_mm: clr,
                    ipc_clearance_mm: ipc,
                },
            );
        }
    }

    let mut pads = Vec::new();
    let mut seen = BTreeSet::new();
    for comp in &placement.components {
        let layer = component_copper_layer(comp.side, n_cu);
        let r_lc = comp.refdes.trim().to_ascii_lowercase();
        for pin in &comp.footprint.pins {
            let key = (r_lc.clone(), pin.name.trim().to_ascii_lowercase());
            seen.insert(key.clone());
            let pos = comp.local_to_world_mm(pin.offset_mm);
            if !is_finite_pt(pos) {
                continue;
            }
            let (net_name, net_lc, clearance_mm, ipc_voltage_clearance_mm) =
                match pin_net_map.get(&key) {
                    Some(e) => (
                        Some(e.net_name.clone()),
                        Some(e.net_lc.clone()),
                        e.clearance_mm,
                        e.ipc_clearance_mm,
                    ),
                    None => (None, None, rules.min_clearance_mm, 0.0),
                };
            pads.push(DrcPad {
                refdes: comp.refdes.clone(),
                pin_name: pin.name.clone(),
                pos_mm: pos,
                layer,
                net_name,
                net_lc,
                clearance_mm,
                ipc_voltage_clearance_mm,
            });
        }
    }
    for net in &placement.nets {
        let n_lc = net.name.trim().to_ascii_lowercase();
        let clr = ctx.effective_rules(&net.name).clearance_mm;
        let ipc = ctx.ipc_clearance_for_net(&net.name);
        for (refdes, pin) in &net.pins {
            let r_lc = refdes.trim().to_ascii_lowercase();
            let key = (r_lc.clone(), pin.trim().to_ascii_lowercase());
            if !seen.insert(key) {
                continue;
            }
            if let Some(&comp) = comp_map.get(&r_lc) {
                let pos = comp.pin_world_position_mm(pin);
                if is_finite_pt(pos) {
                    pads.push(DrcPad {
                        refdes: comp.refdes.clone(),
                        pin_name: pin.clone(),
                        pos_mm: pos,
                        layer: component_copper_layer(comp.side, n_cu),
                        net_name: Some(net.name.clone()),
                        net_lc: Some(n_lc.clone()),
                        clearance_mm: clr,
                        ipc_voltage_clearance_mm: ipc,
                    });
                }
            }
        }
    }
    pads
}

struct NetPinNode {
    label: String,
    pos_mm: [f64; 2],
    layer: usize,
    /// Plated through-hole pin: present on every copper layer, not only on `layer`.
    through: bool,
}

impl NetPinNode {
    fn on_layer(&self, layer: usize) -> bool {
        self.through || self.layer == layer
    }
}

fn check_connectivity_and_hygiene(
    ctx: &mut DrcContext<'_>,
    trace_valid: &[bool],
    via_valid: &[bool],
    zones: &[ResolvedZone],
    through_pins: &BTreeSet<(String, String)>,
) -> Vec<DrcNetStatus> {
    let placement = ctx.placement;
    let routed = ctx.routed;
    let check_floating = ctx.config.check_floating_copper;
    let n_cu = ctx.n_cu;
    let tol = ctx.config.connection_tol_mm;
    let comp_map: BTreeMap<String, &PlacedComponent> = placement
        .components
        .iter()
        .map(|c| (c.refdes.trim().to_ascii_lowercase(), c))
        .collect();

    let known_nets: BTreeSet<String> = placement
        .nets
        .iter()
        .map(|n| n.name.trim().to_ascii_lowercase())
        .collect();

    // Detect copper assigned to unknown / orphan nets.
    if check_floating {
        for (ti, seg) in routed.traces.iter().enumerate() {
            if !trace_valid[ti] {
                continue;
            }
            let key = seg.net.trim().to_ascii_lowercase();
            if key.is_empty() || !known_nets.contains(&key) {
                let ln = ctx.layer_name(seg.layer);
                let pos = midpoint(seg.start_mm, seg.end_mm);
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::FloatingCopper.code().to_string(),
                    severity: DrcSeverity::Warning,
                    category: DrcCategory::CopperHygiene,
                    kind: DrcViolationKind::FloatingCopper,
                    net: seg.net.clone(),
                    other_net: None,
                    refdes: None,
                    layer: Some(seg.layer),
                    layer_name: ln,
                    position_mm: pos,
                    secondary_position_mm: None,
                    actual_value: seg.length_mm(),
                    required_value: 0.0,
                    unit: "mm".to_string(),
                    message: format!(
                        "floating trace on layer {} at ({:.3}, {:.3}) mm references unknown net '{}' (no matching placement net)",
                        seg.layer, pos[0], pos[1], seg.net
                    ),
                    recommendation: format!(
                        "Remove orphan trace at ({:.3}, {:.3}) mm or assign it to a valid net defined in placement.nets.",
                        pos[0], pos[1]
                    ),
                    recommendation_tr: format!(
                        "Yerleşimde tanımlı olmayan '{}' net'ine ait ({:.3}, {:.3}) mm konumundaki sahipsiz izi silin veya geçerli bir net'e atayın.",
                        seg.net, pos[0], pos[1]
                    ),
                });
            }
        }
        for (vi, via) in routed.vias.iter().enumerate() {
            if !via_valid[vi] {
                continue;
            }
            let key = via.net.trim().to_ascii_lowercase();
            if key.is_empty() || !known_nets.contains(&key) {
                let ln = ctx.layer_name(via.from_layer);
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::FloatingCopper.code().to_string(),
                    severity: DrcSeverity::Warning,
                    category: DrcCategory::CopperHygiene,
                    kind: DrcViolationKind::FloatingCopper,
                    net: via.net.clone(),
                    other_net: None,
                    refdes: None,
                    layer: Some(via.from_layer),
                    layer_name: ln,
                    position_mm: via.position_mm,
                    secondary_position_mm: None,
                    actual_value: via.diameter_mm,
                    required_value: 0.0,
                    unit: "mm".to_string(),
                    message: format!(
                        "floating via at ({:.3}, {:.3}) mm references unknown net '{}' (no matching placement net)",
                        via.position_mm[0], via.position_mm[1], via.net
                    ),
                    recommendation: format!(
                        "Remove orphan via at ({:.3}, {:.3}) mm or assign it to a valid net defined in placement.nets.",
                        via.position_mm[0], via.position_mm[1]
                    ),
                    recommendation_tr: format!(
                        "Yerleşimde tanımlı olmayan '{}' net'ine ait ({:.3}, {:.3}) mm konumundaki sahipsiz via'yı silin veya geçerli bir net'e atayın.",
                        via.net, via.position_mm[0], via.position_mm[1]
                    ),
                });
            }
        }
        for z in zones {
            if z.layer_index >= n_cu || z.islands.is_empty() {
                continue;
            }
            let key = z.net.trim().to_ascii_lowercase();
            if !key.is_empty() && !known_nets.contains(&key) {
                let ln = ctx.layer_name(z.layer_index);
                let pos = z.islands[0].first().copied().unwrap_or([0.0, 0.0]);
                let area: f64 = z.islands.iter().map(|p| polygon_area_mm2(p)).sum();
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::FloatingCopper.code().to_string(),
                    severity: DrcSeverity::Warning,
                    category: DrcCategory::CopperHygiene,
                    kind: DrcViolationKind::FloatingCopper,
                    net: z.net.clone(),
                    other_net: None,
                    refdes: None,
                    layer: Some(z.layer_index),
                    layer_name: ln,
                    position_mm: pos,
                    secondary_position_mm: None,
                    actual_value: finite_or_zero(area),
                    required_value: 0.0,
                    unit: "mm^2".to_string(),
                    message: format!(
                        "floating copper zone '{}' on layer {} references unknown net '{}' (no matching placement net)",
                        z.id, z.layer_index, z.net
                    ),
                    recommendation: format!(
                        "Assign zone '{}' to a valid placement net or remove its copper pour.",
                        z.id
                    ),
                    recommendation_tr: format!(
                        "'{}' bakır alanını yerleşimde tanımlı bir net'e atayın veya dolgusunu kaldırın.",
                        z.id
                    ),
                });
            }
        }
    }

    // Sort placement nets deterministically by lowercase name.
    let mut net_indices: Vec<usize> = (0..placement.nets.len()).collect();
    net_indices.sort_by(|&a, &b| {
        placement.nets[a]
            .name
            .trim()
            .to_ascii_lowercase()
            .cmp(&placement.nets[b].name.trim().to_ascii_lowercase())
    });

    let mut statuses = Vec::with_capacity(net_indices.len());

    for ni in net_indices {
        let pnet = &placement.nets[ni];
        let excluded = ctx.is_net_excluded(&pnet.name, pnet.is_ground);
        let eff = ctx.effective_rules(&pnet.name);

        let mut net_pins: Vec<NetPinNode> = Vec::new();
        let mut seen = BTreeSet::new();
        for (refdes, pin) in &pnet.pins {
            let r_lc = refdes.trim().to_ascii_lowercase();
            let Some(&comp) = comp_map.get(&r_lc) else {
                continue;
            };
            let key = (r_lc, pin.trim().to_ascii_lowercase());
            let through = through_pins.contains(&key);
            if !seen.insert(key) {
                continue;
            }
            let pos = comp.pin_world_position_mm(pin);
            if is_finite_pt(pos) {
                net_pins.push(NetPinNode {
                    label: format!("{}.{}", comp.refdes, pin),
                    pos_mm: pos,
                    layer: component_copper_layer(comp.side, n_cu),
                    through,
                });
            }
        }
        net_pins.sort_by(|a, b| {
            a.label
                .to_ascii_lowercase()
                .cmp(&b.label.to_ascii_lowercase())
                .then_with(|| a.layer.cmp(&b.layer))
        });

        let mut net_traces: Vec<&TraceSegment> = routed
            .traces
            .iter()
            .enumerate()
            .filter(|&(i, t)| trace_valid[i] && t.net.trim().eq_ignore_ascii_case(pnet.name.trim()))
            .map(|(_, t)| t)
            .collect();
        net_traces.sort_by(|a, b| {
            a.layer
                .cmp(&b.layer)
                .then_with(|| a.start_mm[0].total_cmp(&b.start_mm[0]))
                .then_with(|| a.start_mm[1].total_cmp(&b.start_mm[1]))
                .then_with(|| a.end_mm[0].total_cmp(&b.end_mm[0]))
                .then_with(|| a.end_mm[1].total_cmp(&b.end_mm[1]))
                .then_with(|| a.width_mm.total_cmp(&b.width_mm))
        });
        let mut net_vias: Vec<&Via> = routed
            .vias
            .iter()
            .enumerate()
            .filter(|&(i, v)| via_valid[i] && v.net.trim().eq_ignore_ascii_case(pnet.name.trim()))
            .map(|(_, v)| v)
            .collect();
        net_vias.sort_by(|a, b| {
            a.layer_span()
                .cmp(&b.layer_span())
                .then_with(|| a.position_mm[0].total_cmp(&b.position_mm[0]))
                .then_with(|| a.position_mm[1].total_cmp(&b.position_mm[1]))
                .then_with(|| a.drill_mm.total_cmp(&b.drill_mm))
                .then_with(|| a.diameter_mm.total_cmp(&b.diameter_mm))
        });

        let net_zone_islands: Vec<(usize, &str, &[[f64; 2]])> = zones
            .iter()
            .filter(|z| z.layer_index < n_cu && z.net.trim().eq_ignore_ascii_case(pnet.name.trim()))
            .flat_map(|z| {
                z.islands
                    .iter()
                    .filter(|p| p.len() >= 3)
                    .map(move |p| (z.layer_index, z.id.as_str(), p.as_slice()))
            })
            .collect();

        let total_trace_length_mm: f64 = net_traces.iter().map(|t| t.length_mm()).sum();
        let n_p = net_pins.len();
        let n_t = net_traces.len();
        let n_v = net_vias.len();
        let n_z = net_zone_islands.len();
        let pad_r = ctx.pad_r;

        if excluded {
            statuses.push(DrcNetStatus {
                name: pnet.name.clone(),
                net_class: eff.class_name,
                is_ground: pnet.is_ground,
                excluded: true,
                pin_count: n_p,
                trace_count: n_t,
                via_count: n_v,
                total_trace_length_mm,
                connected_components: 0,
                missing_connections: 0,
                status: DrcNetConnectivity::Excluded,
                error_count: 0,
                warning_count: 0,
            });
            continue;
        }

        // Build Union-Find graph over pins, traces, vias, and filled zone islands of this net.
        let mut dsu = DisjointSet::new(n_p + n_t + n_v + n_z);
        for (pi, p) in net_pins.iter().enumerate() {
            for (pj, q) in net_pins.iter().enumerate().skip(pi + 1) {
                if (p.on_layer(q.layer) || q.on_layer(p.layer)) && dist2(p.pos_mm, q.pos_mm) <= tol
                {
                    dsu.union(pi, pj);
                }
            }
            for (ti, seg) in net_traces.iter().enumerate() {
                if p.on_layer(seg.layer)
                    && point_to_segment_dist(p.pos_mm, seg.start_mm, seg.end_mm) <= tol
                {
                    dsu.union(pi, n_p + ti);
                }
            }
            for (vi, via) in net_vias.iter().enumerate() {
                if (p.through || via.spans_layer(p.layer))
                    && dist2(p.pos_mm, via.position_mm) <= tol
                {
                    dsu.union(pi, n_p + n_t + vi);
                }
            }
            for (zi, &(z_layer, _, z_poly)) in net_zone_islands.iter().enumerate() {
                if p.on_layer(z_layer)
                    && (point_in_polygon(p.pos_mm, z_poly)
                        || point_to_filled_poly_dist(p.pos_mm, z_poly).0 <= pad_r + tol)
                {
                    dsu.union(pi, n_p + n_t + n_v + zi);
                }
            }
        }
        for (ti, a) in net_traces.iter().enumerate() {
            for (tj, b) in net_traces.iter().enumerate().skip(ti + 1) {
                if a.layer == b.layer
                    && segment_to_segment_closest(a.start_mm, a.end_mm, b.start_mm, b.end_mm).0
                        <= tol
                {
                    dsu.union(n_p + ti, n_p + tj);
                }
            }
            for (vi, via) in net_vias.iter().enumerate() {
                if via.spans_layer(a.layer)
                    && point_to_segment_dist(via.position_mm, a.start_mm, a.end_mm) <= tol
                {
                    dsu.union(n_p + ti, n_p + n_t + vi);
                }
            }
            for (zi, &(z_layer, _, z_poly)) in net_zone_islands.iter().enumerate() {
                if z_layer == a.layer
                    && segment_to_filled_poly_dist(a.start_mm, a.end_mm, z_poly).0
                        <= 0.5 * a.width_mm + tol
                {
                    dsu.union(n_p + ti, n_p + n_t + n_v + zi);
                }
            }
        }
        for (vi, a) in net_vias.iter().enumerate() {
            for (vj, b) in net_vias.iter().enumerate().skip(vi + 1) {
                if spans_overlap(a.layer_span(), b.layer_span())
                    && dist2(a.position_mm, b.position_mm) <= tol
                {
                    dsu.union(n_p + n_t + vi, n_p + n_t + vj);
                }
            }
            for (zi, &(z_layer, _, z_poly)) in net_zone_islands.iter().enumerate() {
                if a.spans_layer(z_layer)
                    && point_to_filled_poly_dist(a.position_mm, z_poly).0
                        <= 0.5 * a.diameter_mm + tol
                {
                    dsu.union(n_p + n_t + vi, n_p + n_t + n_v + zi);
                }
            }
        }
        for (zi, &(la, _, pa)) in net_zone_islands.iter().enumerate() {
            for (zj, &(lb, _, pb)) in net_zone_islands.iter().enumerate().skip(zi + 1) {
                if la == lb && filled_poly_to_filled_poly_dist(pa, pb).0 <= tol {
                    dsu.union(n_p + n_t + n_v + zi, n_p + n_t + n_v + zj);
                }
            }
        }

        let mut pin_roots: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for pi in 0..n_p {
            let r = dsu.find(pi);
            pin_roots.entry(r).or_default().push(pi);
        }

        // Check for floating copper islands on this net (copper connected to zero pins).
        if check_floating && (n_t > 0 || n_v > 0 || n_z > 0) {
            struct FloatingRootAcc {
                pos: [f64; 2],
                layer: usize,
                trace_length_mm: f64,
                zone_area_mm2: f64,
                has_trace: bool,
                has_zone: bool,
            }
            let update_anchor = |acc: &mut FloatingRootAcc, pos: [f64; 2], layer: usize| {
                if layer < acc.layer
                    || (layer == acc.layer
                        && (pos[0].total_cmp(&acc.pos[0]).is_lt()
                            || (pos[0].total_cmp(&acc.pos[0]).is_eq()
                                && pos[1].total_cmp(&acc.pos[1]).is_lt())))
                {
                    acc.pos = pos;
                    acc.layer = layer;
                }
            };
            let mut floating_roots: BTreeMap<usize, FloatingRootAcc> = BTreeMap::new();
            for (ti, seg) in net_traces.iter().enumerate() {
                let r = dsu.find(n_p + ti);
                if !pin_roots.contains_key(&r) {
                    let mid = midpoint(seg.start_mm, seg.end_mm);
                    let seg_len = seg.length_mm();
                    floating_roots
                        .entry(r)
                        .and_modify(|e| {
                            e.trace_length_mm += seg_len;
                            e.has_trace = true;
                            update_anchor(e, mid, seg.layer);
                        })
                        .or_insert(FloatingRootAcc {
                            pos: mid,
                            layer: seg.layer,
                            trace_length_mm: seg_len,
                            zone_area_mm2: 0.0,
                            has_trace: true,
                            has_zone: false,
                        });
                }
            }
            for (vi, via) in net_vias.iter().enumerate() {
                let r = dsu.find(n_p + n_t + vi);
                if !pin_roots.contains_key(&r) {
                    floating_roots
                        .entry(r)
                        .and_modify(|e| {
                            update_anchor(e, via.position_mm, via.from_layer);
                        })
                        .or_insert(FloatingRootAcc {
                            pos: via.position_mm,
                            layer: via.from_layer,
                            trace_length_mm: 0.0,
                            zone_area_mm2: 0.0,
                            has_trace: false,
                            has_zone: false,
                        });
                }
            }
            for (zi, &(z_layer, _, z_poly)) in net_zone_islands.iter().enumerate() {
                let r = dsu.find(n_p + n_t + n_v + zi);
                if !pin_roots.contains_key(&r) {
                    let pt = z_poly.first().copied().unwrap_or([0.0, 0.0]);
                    let area = polygon_area_mm2(z_poly);
                    floating_roots
                        .entry(r)
                        .and_modify(|e| {
                            e.zone_area_mm2 += area;
                            e.has_zone = true;
                            update_anchor(e, pt, z_layer);
                        })
                        .or_insert(FloatingRootAcc {
                            pos: pt,
                            layer: z_layer,
                            trace_length_mm: 0.0,
                            zone_area_mm2: area,
                            has_trace: false,
                            has_zone: true,
                        });
                }
            }
            for (_root, acc) in floating_roots {
                let ln = ctx.layer_name(acc.layer);
                let (actual_value, unit, message) = if acc.has_zone && !acc.has_trace {
                    (
                        finite_or_zero(acc.zone_area_mm2),
                        "mm^2".to_string(),
                        format!(
                            "floating copper pour island on net '{}' (layer {}, area {:.3} mm^2) is not connected to any component pin",
                            pnet.name, acc.layer, acc.zone_area_mm2
                        ),
                    )
                } else if acc.has_zone && acc.has_trace {
                    (
                        finite_or_zero(acc.trace_length_mm),
                        "mm".to_string(),
                        format!(
                            "floating copper island on net '{}' (layer {}, trace length {:.3} mm, pour area {:.3} mm^2) is not connected to any component pin",
                            pnet.name, acc.layer, acc.trace_length_mm, acc.zone_area_mm2
                        ),
                    )
                } else {
                    (
                        finite_or_zero(acc.trace_length_mm),
                        "mm".to_string(),
                        format!(
                            "floating copper island on net '{}' (layer {}, length {:.3} mm) is not connected to any component pin",
                            pnet.name, acc.layer, acc.trace_length_mm
                        ),
                    )
                };
                ctx.push_violation(DrcViolation {
                    code: DrcViolationKind::FloatingCopper.code().to_string(),
                    severity: DrcSeverity::Warning,
                    category: DrcCategory::CopperHygiene,
                    kind: DrcViolationKind::FloatingCopper,
                    net: pnet.name.clone(),
                    other_net: None,
                    refdes: None,
                    layer: Some(acc.layer),
                    layer_name: ln,
                    position_mm: acc.pos,
                    secondary_position_mm: None,
                    actual_value,
                    required_value: 0.0,
                    unit,
                    message,
                    recommendation: format!(
                        "Connect this copper island to a pin on net '{}' or delete the unused copper stub.",
                        pnet.name
                    ),
                    recommendation_tr: format!(
                        "'{}' net'indeki hiçbir pine bağlı olmayan bakır adasını (katman {}) ilgili pine bağlayın veya kullanılmayan bakırı silin.",
                        pnet.name, acc.layer
                    ),
                });
            }
        }

        if n_p < 2 {
            statuses.push(DrcNetStatus {
                name: pnet.name.clone(),
                net_class: eff.class_name,
                is_ground: pnet.is_ground,
                excluded: false,
                pin_count: n_p,
                trace_count: n_t,
                via_count: n_v,
                total_trace_length_mm,
                connected_components: n_p,
                missing_connections: 0,
                status: DrcNetConnectivity::SinglePin,
                error_count: 0,
                warning_count: 0,
            });
            continue;
        }

        let num_islands = pin_roots.len();
        let missing = num_islands.saturating_sub(1);
        let status = if num_islands <= 1 {
            DrcNetConnectivity::Connected
        } else if n_t == 0 && n_v == 0 && n_z == 0 {
            let brk = closest_pin_pair_across_islands(&net_pins, &pin_roots);
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::UnconnectedNet.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::UnconnectedNet,
                kind: DrcViolationKind::UnconnectedNet,
                net: pnet.name.clone(),
                other_net: None,
                refdes: None,
                layer: None,
                layer_name: None,
                position_mm: brk.from_mm,
                secondary_position_mm: Some(brk.to_mm),
                actual_value: 0.0,
                required_value: (n_p - 1) as f64,
                unit: "connections".to_string(),
                message: format!(
                    "net '{}' is completely unconnected (0 of {} required connections routed; {n_p} pins, shortest airwire {} <-> {} = {:.3} mm)",
                    pnet.name,
                    n_p - 1,
                    brk.label_a,
                    brk.label_b,
                    brk.gap_mm
                ),
                recommendation: format!(
                    "Route net '{}' across all {n_p} pins (start with shortest airwire {} <-> {}, {:.3} mm) using trace width >= {:.4} mm.",
                    pnet.name, brk.label_a, brk.label_b, brk.gap_mm, eff.trace_width_mm
                ),
                recommendation_tr: format!(
                    "'{}' net'i hiç yönlendirilmemiş ({n_p} pin, {} bağlantı eksik). En kısa hava hattından ({} ↔ {}, {:.3} mm) başlayarak >= {:.4} mm iz genişliğiyle tüm pinleri bağlayın.",
                    pnet.name,
                    n_p - 1,
                    brk.label_a,
                    brk.label_b,
                    brk.gap_mm,
                    eff.trace_width_mm
                ),
            });
            DrcNetConnectivity::Unconnected
        } else {
            let brk = closest_break_across_pin_islands(
                &net_pins,
                &net_traces,
                &net_vias,
                &mut dsu,
                &pin_roots,
            );
            ctx.push_violation(DrcViolation {
                code: DrcViolationKind::OpenCircuit.code().to_string(),
                severity: DrcSeverity::Error,
                category: DrcCategory::OpenCircuit,
                kind: DrcViolationKind::OpenCircuit,
                net: pnet.name.clone(),
                other_net: None,
                refdes: None,
                layer: None,
                layer_name: None,
                position_mm: brk.from_mm,
                secondary_position_mm: Some(brk.to_mm),
                actual_value: num_islands as f64,
                required_value: 1.0,
                unit: "islands".to_string(),
                message: format!(
                    "open circuit on net '{}': {num_islands} disconnected electrical islands ({missing} missing connection(s); shortest break between {} and {} is {:.3} mm)",
                    pnet.name, brk.label_a, brk.label_b, brk.gap_mm
                ),
                recommendation: format!(
                    "Close the {:.3} mm open break on net '{}' between ({:.3}, {:.3}) and ({:.3}, {:.3}) mm (connecting islands containing {} and {}; add a via if layers differ).",
                    brk.gap_mm,
                    pnet.name,
                    brk.from_mm[0],
                    brk.from_mm[1],
                    brk.to_mm[0],
                    brk.to_mm[1],
                    brk.label_a,
                    brk.label_b
                ),
                recommendation_tr: format!(
                    "'{}' net'indeki açık devreyi kapatmak için ({:.3}, {:.3}) mm ile ({:.3}, {:.3}) mm arasındaki {:.3} mm boşluğu iz (farklı katmansa via) ile tamamlayın ({} ↔ {}).",
                    pnet.name,
                    brk.from_mm[0],
                    brk.from_mm[1],
                    brk.to_mm[0],
                    brk.to_mm[1],
                    brk.gap_mm,
                    brk.label_a,
                    brk.label_b
                ),
            });
            DrcNetConnectivity::OpenCircuit
        };

        statuses.push(DrcNetStatus {
            name: pnet.name.clone(),
            net_class: eff.class_name,
            is_ground: pnet.is_ground,
            excluded: false,
            pin_count: n_p,
            trace_count: n_t,
            via_count: n_v,
            total_trace_length_mm,
            connected_components: num_islands,
            missing_connections: missing,
            status,
            error_count: 0,
            warning_count: 0,
        });
    }

    statuses
}

struct BreakSpan {
    from_mm: [f64; 2],
    to_mm: [f64; 2],
    gap_mm: f64,
    label_a: String,
    label_b: String,
}

fn canonical_break(pa: [f64; 2], pb: [f64; 2], gap_mm: f64, la: &str, lb: &str) -> BreakSpan {
    let ord = la
        .to_ascii_lowercase()
        .cmp(&lb.to_ascii_lowercase())
        .then_with(|| pa[0].total_cmp(&pb[0]))
        .then_with(|| pa[1].total_cmp(&pb[1]));
    if ord.is_le() {
        BreakSpan {
            from_mm: pa,
            to_mm: pb,
            gap_mm,
            label_a: la.to_string(),
            label_b: lb.to_string(),
        }
    } else {
        BreakSpan {
            from_mm: pb,
            to_mm: pa,
            gap_mm,
            label_a: lb.to_string(),
            label_b: la.to_string(),
        }
    }
}

fn break_better(cand: &BreakSpan, best: &BreakSpan) -> bool {
    if cand.gap_mm < best.gap_mm - 1e-12 {
        return true;
    }
    if (cand.gap_mm - best.gap_mm).abs() <= 1e-12 {
        return cand
            .label_a
            .to_ascii_lowercase()
            .cmp(&best.label_a.to_ascii_lowercase())
            .then_with(|| {
                cand.label_b
                    .to_ascii_lowercase()
                    .cmp(&best.label_b.to_ascii_lowercase())
            })
            .then_with(|| cand.from_mm[0].total_cmp(&best.from_mm[0]))
            .then_with(|| cand.from_mm[1].total_cmp(&best.from_mm[1]))
            .then_with(|| cand.to_mm[0].total_cmp(&best.to_mm[0]))
            .then_with(|| cand.to_mm[1].total_cmp(&best.to_mm[1]))
            .is_lt();
    }
    false
}

fn closest_pin_pair_across_islands(
    pins: &[NetPinNode],
    islands: &BTreeMap<usize, Vec<usize>>,
) -> BreakSpan {
    let groups: Vec<&Vec<usize>> = islands.values().collect();
    let mut best = BreakSpan {
        from_mm: [0.0, 0.0],
        to_mm: [0.0, 0.0],
        gap_mm: f64::INFINITY,
        label_a: String::new(),
        label_b: String::new(),
    };
    for (i, grp_a) in groups.iter().enumerate() {
        for grp_b in groups.iter().skip(i + 1) {
            for &pi in *grp_a {
                for &pj in *grp_b {
                    let d = dist2(pins[pi].pos_mm, pins[pj].pos_mm);
                    let cand = canonical_break(
                        pins[pi].pos_mm,
                        pins[pj].pos_mm,
                        d,
                        &pins[pi].label,
                        &pins[pj].label,
                    );
                    if break_better(&cand, &best) {
                        best = cand;
                    }
                }
            }
        }
    }
    if !best.gap_mm.is_finite() {
        best.gap_mm = 0.0;
    }
    best
}

fn closest_break_across_pin_islands(
    pins: &[NetPinNode],
    traces: &[&TraceSegment],
    vias: &[&Via],
    dsu: &mut DisjointSet,
    pin_islands: &BTreeMap<usize, Vec<usize>>,
) -> BreakSpan {
    let n_p = pins.len();
    let n_t = traces.len();

    // Gather representative copper anchor points (pins, trace endpoints, via centers) per pin island.
    let mut island_points: BTreeMap<usize, Vec<[f64; 2]>> = BTreeMap::new();
    for (&root, pin_list) in pin_islands {
        let entry = island_points.entry(root).or_default();
        for &pi in pin_list {
            entry.push(pins[pi].pos_mm);
        }
    }
    for (ti, seg) in traces.iter().enumerate() {
        let r = dsu.find(n_p + ti);
        if let Some(entry) = island_points.get_mut(&r) {
            entry.push(seg.start_mm);
            entry.push(seg.end_mm);
        }
    }
    for (vi, via) in vias.iter().enumerate() {
        let r = dsu.find(n_p + n_t + vi);
        if let Some(entry) = island_points.get_mut(&r) {
            entry.push(via.position_mm);
        }
    }

    let roots: Vec<usize> = pin_islands.keys().copied().collect();
    let mut best = BreakSpan {
        from_mm: [0.0, 0.0],
        to_mm: [0.0, 0.0],
        gap_mm: f64::INFINITY,
        label_a: String::new(),
        label_b: String::new(),
    };
    for (i, &ra) in roots.iter().enumerate() {
        let la = &pins[pin_islands[&ra][0]].label;
        let pts_a = &island_points[&ra];
        for &rb in roots.iter().skip(i + 1) {
            let lb = &pins[pin_islands[&rb][0]].label;
            let pts_b = &island_points[&rb];
            for &pa in pts_a {
                for &pb in pts_b {
                    let d = dist2(pa, pb);
                    let cand = canonical_break(pa, pb, d, la, lb);
                    if break_better(&cand, &best) {
                        best = cand;
                    }
                }
            }
        }
    }
    if !best.gap_mm.is_finite() {
        best.gap_mm = 0.0;
    }
    best
}

fn sort_violations(violations: &mut [DrcViolation]) {
    violations.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.category.cmp(&b.category))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.net.to_ascii_lowercase().cmp(&b.net.to_ascii_lowercase()))
            .then_with(|| {
                let oa = a.other_net.as_deref().unwrap_or("").to_ascii_lowercase();
                let ob = b.other_net.as_deref().unwrap_or("").to_ascii_lowercase();
                oa.cmp(&ob)
            })
            .then_with(|| a.layer.cmp(&b.layer))
            .then_with(|| {
                a.position_mm[0]
                    .total_cmp(&b.position_mm[0])
                    .then_with(|| a.position_mm[1].total_cmp(&b.position_mm[1]))
            })
            .then_with(|| a.message.cmp(&b.message))
    });
}

fn attach_per_net_violation_counts(
    mut nets: Vec<DrcNetStatus>,
    violations: &[DrcViolation],
) -> Vec<DrcNetStatus> {
    for net in &mut nets {
        let mut errs = 0usize;
        let mut warns = 0usize;
        for v in violations {
            let matches_net = v.net.trim().eq_ignore_ascii_case(net.name.trim())
                || v.other_net
                    .as_deref()
                    .is_some_and(|o| o.trim().eq_ignore_ascii_case(net.name.trim()));
            if matches_net {
                match v.severity {
                    DrcSeverity::Error => errs += 1,
                    DrcSeverity::Warning => warns += 1,
                }
            }
        }
        net.error_count = errs;
        net.warning_count = warns;
    }
    nets
}

fn build_summary(ctx: &DrcContext<'_>, nets: &[DrcNetStatus], total_pads: usize) -> DrcSummary {
    let mut error_count = 0usize;
    let mut warning_count = 0usize;
    let mut clearance_violations = 0usize;
    let mut trace_width_violations = 0usize;
    let mut short_circuit_violations = 0usize;
    let mut open_circuit_violations = 0usize;
    let mut unconnected_net_violations = 0usize;
    let mut manufacturing_violations = 0usize;
    let mut placement_violations = 0usize;
    let mut copper_hygiene_warnings = 0usize;

    for v in &ctx.violations {
        match v.severity {
            DrcSeverity::Error => error_count += 1,
            DrcSeverity::Warning => warning_count += 1,
        }
        match v.category {
            DrcCategory::Clearance => clearance_violations += 1,
            DrcCategory::TraceWidth => trace_width_violations += 1,
            DrcCategory::ShortCircuit => short_circuit_violations += 1,
            DrcCategory::OpenCircuit => open_circuit_violations += 1,
            DrcCategory::UnconnectedNet => unconnected_net_violations += 1,
            DrcCategory::Manufacturing => manufacturing_violations += 1,
            DrcCategory::Placement => placement_violations += 1,
            DrcCategory::CopperHygiene => copper_hygiene_warnings += 1,
        }
    }

    let mut connected_nets = 0usize;
    let mut open_nets = 0usize;
    let mut unconnected_nets = 0usize;
    let mut excluded_nets = 0usize;
    for n in nets {
        match n.status {
            DrcNetConnectivity::Connected | DrcNetConnectivity::SinglePin => connected_nets += 1,
            DrcNetConnectivity::OpenCircuit => open_nets += 1,
            DrcNetConnectivity::Unconnected => unconnected_nets += 1,
            DrcNetConnectivity::Excluded => excluded_nets += 1,
        }
    }

    DrcSummary {
        passed: error_count == 0,
        total_violations: ctx.violations.len(),
        error_count,
        warning_count,
        clearance_violations,
        trace_width_violations,
        short_circuit_violations,
        open_circuit_violations,
        unconnected_net_violations,
        manufacturing_violations,
        placement_violations,
        copper_hygiene_warnings,
        total_nets: nets.len(),
        connected_nets,
        open_nets,
        unconnected_nets,
        excluded_nets,
        total_traces: ctx.routed.traces.len(),
        total_vias: ctx.routed.vias.len(),
        total_pads,
        min_observed_clearance_mm: ctx.margins.min_clearance,
        min_observed_trace_width_mm: ctx.margins.min_trace_width,
        min_observed_edge_clearance_mm: ctx.margins.min_edge_clearance,
        min_observed_cutout_clearance_mm: ctx.margins.min_cutout_clearance,
    }
}

// ---------------------------------------------------------------------------
// Deliberate faulty-board benchmark fixture for DRC verification
// ---------------------------------------------------------------------------

/// Specification of one intentionally injected fault in [`deliberate_faulty_board_fixture`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InjectedFault {
    pub id: String,
    pub expected_kind: DrcViolationKind,
    pub expected_severity: DrcSeverity,
    pub net: String,
    pub description_tr: String,
}

/// Complete deterministic deliberate faulty-board test fixture covering every major DRC defect
/// class in isolated, analytically verified zones on a 32 × 22 mm 2-layer FR-4 PCB.
#[derive(Debug, Clone)]
pub struct FaultyBoardFixture {
    pub board: Board,
    pub placement: Placement,
    pub routed: RoutedBoard,
    pub injected_faults: Vec<InjectedFault>,
}

fn test_pad_footprint() -> ComponentFootprint {
    ComponentFootprint {
        package: "TP-1".to_string(),
        width_mm: 1.0,
        height_mm: 1.0,
        pins: vec![PinOffset {
            name: "1".to_string(),
            offset_mm: [0.0, 0.0],
        }],
    }
}

/// Builds a deterministic 32 × 22 mm 2-layer FR-4 test board with 16 intentionally injected,
/// spatially isolated DRC faults covering trace width (min & max), trace–trace clearance,
/// short circuit, open circuit (broken multi-pin net), completely unconnected net, board edge
/// clearance, mounting-hole cutout clearance, via rules (drill, diameter, annular ring, aspect
/// ratio), via-in-pad, pad–pad clearance, IPC-2221B voltage clearance, and floating/orphan copper.
pub fn deliberate_faulty_board_fixture() -> Result<FaultyBoardFixture, Vec<DfError>> {
    let mut rules = standard_design_rules();
    rules.max_trace_width_mm = Some(1.00);
    rules.net_classes.insert(
        "hv_bias".to_string(),
        NetClassRule {
            description: "Deliberately underspecified 250 V class (0.20 mm < IPC-2221B B4 0.40 mm)"
                .to_string(),
            trace_width_mm: Some(0.25),
            clearance_mm: Some(0.20),
            via_drill_mm: None,
            via_diameter_mm: None,
            max_voltage_v: Some(250.0),
            nets: vec!["HV_LINE".to_string()],
        },
    );

    let board = Board::new(PcbBoardConfig {
        name: "Deliberate Faulty DRC Test Board".to_string(),
        stackup: standard_2layer_fr4_stackup(),
        outline: BoardOutline::Rectangle {
            origin_mm: [0.0, 0.0],
            width_mm: 32.0,
            height_mm: 22.0,
            corner_radius_mm: 0.0,
        },
        cutouts: vec![BoardCutout::Hole {
            id: "MH1".to_string(),
            center_mm: [16.0, 18.0],
            diameter_mm: 2.4,
            plated: false,
        }],
        design_rules: rules,
    })?;

    let tp = test_pad_footprint();
    let mk_tp = |refdes: &str, pos: [f64; 2], side: BoardSide| PlacedComponent {
        refdes: refdes.to_string(),
        position_mm: pos,
        rotation_deg: 0.0,
        side,
        locked: true,
        footprint: tp.clone(),
    };

    let close_hdr = ComponentFootprint {
        package: "HDR-2P-TIGHT".to_string(),
        width_mm: 2.4,
        height_mm: 1.4,
        pins: vec![
            PinOffset {
                name: "1".to_string(),
                offset_mm: [-0.275, 0.0],
            },
            PinOffset {
                name: "2".to_string(),
                offset_mm: [0.275, 0.0],
            },
        ],
    };

    let components = vec![
        // Zone 1: Trace width min (0.08 mm) & max (1.25 mm)
        mk_tp("TP_W1", [3.0, 4.0], BoardSide::Top),
        mk_tp("TP_W2", [11.0, 4.0], BoardSide::Top),
        // Zone 2: Trace-to-trace clearance (0.06 mm < 0.15 mm)
        mk_tp("TP_C1", [3.0, 7.5], BoardSide::Top),
        mk_tp("TP_C2", [11.0, 7.5], BoardSide::Top),
        mk_tp("TP_C3", [3.0, 9.5], BoardSide::Top),
        mk_tp("TP_C4", [11.0, 9.5], BoardSide::Top),
        // Zone 3: Short circuit at (7.0, 14.0) on F.Cu
        mk_tp("TP_S1", [3.0, 14.0], BoardSide::Top),
        mk_tp("TP_S2", [11.0, 14.0], BoardSide::Top),
        mk_tp("TP_S3", [7.0, 12.0], BoardSide::Top),
        mk_tp("TP_S4", [7.0, 16.0], BoardSide::Top),
        // Zone 4: Open circuit (partially routed 3-pin net with 1.50 mm break)
        mk_tp("TP_O1", [14.0, 4.0], BoardSide::Top),
        mk_tp("TP_O2", [18.0, 4.0], BoardSide::Top),
        mk_tp("TP_O3", [22.0, 4.0], BoardSide::Top),
        // Zone 5: Unconnected net (0 routed copper)
        mk_tp("TP_U1", [14.0, 7.5], BoardSide::Top),
        mk_tp("TP_U2", [22.0, 7.5], BoardSide::Top),
        // Zone 6: Bad via (drill/diam/ring/AR) + Via-in-pad on TP_V1
        mk_tp("TP_V1", [14.0, 12.0], BoardSide::Top),
        mk_tp("TP_V2", [22.0, 12.0], BoardSide::Bottom),
        // Zone 7: Mounting hole cutout clearance violation (MH1 at [16, 18], D=2.4 mm)
        mk_tp("TP_H1", [12.5, 18.0], BoardSide::Top),
        mk_tp("TP_H2", [19.5, 18.0], BoardSide::Top),
        // Zone 8: Board outer edge clearance violation near y = 22.0 mm
        mk_tp("TP_E1", [24.0, 20.0], BoardSide::Top),
        mk_tp("TP_E2", [30.0, 20.0], BoardSide::Top),
        // Zone 9: Fine-pitch pad-to-pad clearance (0.05 mm < 0.20 mm) + 250 V IPC-2221B rule
        PlacedComponent {
            refdes: "J_CLOSE".to_string(),
            position_mm: [27.5, 14.0],
            rotation_deg: 0.0,
            side: BoardSide::Top,
            locked: true,
            footprint: close_hdr,
        },
    ];

    let mk_net = |name: &str, pins: &[(&str, &str)]| PlacementNet {
        name: name.to_string(),
        is_ground: false,
        weight: 1.0,
        pins: pins
            .iter()
            .map(|(r, p)| ((*r).to_string(), (*p).to_string()))
            .collect(),
    };

    let nets = vec![
        mk_net("NET_WIDTH", &[("TP_W1", "1"), ("TP_W2", "1")]),
        mk_net("NET_CLR_A", &[("TP_C1", "1"), ("TP_C2", "1")]),
        mk_net("NET_CLR_B", &[("TP_C3", "1"), ("TP_C4", "1")]),
        mk_net("NET_SHORT_A", &[("TP_S1", "1"), ("TP_S2", "1")]),
        mk_net("NET_SHORT_B", &[("TP_S3", "1"), ("TP_S4", "1")]),
        mk_net(
            "NET_OPEN",
            &[("TP_O1", "1"), ("TP_O2", "1"), ("TP_O3", "1")],
        ),
        mk_net("NET_UNCONN", &[("TP_U1", "1"), ("TP_U2", "1")]),
        mk_net("NET_BAD_VIA", &[("TP_V1", "1"), ("TP_V2", "1")]),
        mk_net("NET_HOLE", &[("TP_H1", "1"), ("TP_H2", "1")]),
        mk_net("NET_EDGE", &[("TP_E1", "1"), ("TP_E2", "1")]),
        mk_net("HV_LINE", &[("J_CLOSE", "1")]),
        mk_net("NET_PAD_ADJ", &[("J_CLOSE", "2")]),
    ];

    let placement = Placement::new(components, nets)?;

    let mk_seg = |net: &str, layer: usize, start_mm: [f64; 2], end_mm: [f64; 2], width_mm: f64| {
        TraceSegment {
            net: net.to_string(),
            layer,
            start_mm,
            end_mm,
            width_mm,
        }
    };

    let traces = vec![
        // Zone 1: Narrow (0.08 mm) + Over-wide (1.25 mm)
        mk_seg("NET_WIDTH", 0, [3.0, 4.0], [7.0, 4.0], 0.08),
        mk_seg("NET_WIDTH", 0, [7.0, 4.0], [11.0, 4.0], 1.25),
        // Zone 2: Clearance 0.06 mm (centerlines 7.50 vs 7.81, width 0.25 -> 0.31 - 0.25 = 0.06)
        mk_seg("NET_CLR_A", 0, [3.0, 7.5], [11.0, 7.5], 0.25),
        mk_seg("NET_CLR_B", 0, [3.0, 9.5], [5.0, 7.81], 0.25),
        mk_seg("NET_CLR_B", 0, [5.0, 7.81], [9.0, 7.81], 0.25),
        mk_seg("NET_CLR_B", 0, [9.0, 7.81], [11.0, 9.5], 0.25),
        // Zone 3: Direct crossing short at (7.0, 14.0)
        mk_seg("NET_SHORT_A", 0, [3.0, 14.0], [11.0, 14.0], 0.25),
        mk_seg("NET_SHORT_B", 0, [7.0, 12.0], [7.0, 16.0], 0.25),
        // Zone 4: Partially routed open circuit (1.50 mm break between x=18.0 and x=19.5)
        mk_seg("NET_OPEN", 0, [14.0, 4.0], [18.0, 4.0], 0.25),
        mk_seg("NET_OPEN", 0, [19.5, 4.0], [22.0, 4.0], 0.25),
        // Zone 5: NET_UNCONN has 0 traces and 0 vias
        // Zone 6: Connected top->bottom via bad via at (18.0, 12.0) + VIP at (14.0, 12.0)
        mk_seg("NET_BAD_VIA", 0, [14.0, 12.0], [18.0, 12.0], 0.25),
        mk_seg("NET_BAD_VIA", 1, [18.0, 12.0], [22.0, 12.0], 0.25),
        // Zone 7: Passes at y = 16.60 beneath MH1 [16, 18] (R=1.2) -> gap = 1.40 - 1.20 - 0.125 = 0.075 mm
        mk_seg("NET_HOLE", 0, [12.5, 18.0], [12.5, 16.60], 0.25),
        mk_seg("NET_HOLE", 0, [12.5, 16.60], [19.5, 16.60], 0.25),
        mk_seg("NET_HOLE", 0, [19.5, 16.60], [19.5, 18.0], 0.25),
        // Zone 8: Runs along y = 21.75 near top edge y = 22.0 -> gap = 0.25 - 0.125 = 0.125 mm
        mk_seg("NET_EDGE", 0, [24.0, 20.0], [24.0, 21.75], 0.25),
        mk_seg("NET_EDGE", 0, [24.0, 21.75], [30.0, 21.75], 0.25),
        mk_seg("NET_EDGE", 0, [30.0, 21.75], [30.0, 20.0], 0.25),
        // Zone 10: Orphan / floating copper segment on B.Cu belonging to unknown net
        mk_seg("ORPHAN_NET", 1, [25.0, 3.0], [29.0, 3.0], 0.25),
    ];

    let vias = vec![
        // Undersized drill (0.15 < 0.30), diameter (0.35 < 0.60), annular ring (0.10 < 0.125),
        // and aspect ratio (1.60 / 0.15 = 10.67:1 > 8.0:1).
        Via {
            net: "NET_BAD_VIA".to_string(),
            position_mm: [18.0, 12.0],
            drill_mm: 0.15,
            diameter_mm: 0.35,
            from_layer: 0,
            to_layer: 1,
        },
        // Valid via geometry placed directly inside TP_V1 pad (allow_via_in_pad = false).
        Via {
            net: "NET_BAD_VIA".to_string(),
            position_mm: [14.0, 12.0],
            drill_mm: 0.30,
            diameter_mm: 0.60,
            from_layer: 0,
            to_layer: 1,
        },
    ];

    let total_len: f64 = traces.iter().map(TraceSegment::length_mm).sum();
    let routed = RoutedBoard {
        board_name: board.config().name.clone(),
        pad_radius_mm: 0.25,
        traces: traces.clone(),
        vias: vias.clone(),
        report: RoutingReport {
            algorithm: RoutingAlgorithm::AStar,
            grid_pitch_mm: 0.25,
            grid_cols: 129,
            grid_rows: 89,
            routable_layers: vec![0, 1],
            total_nets: 10,
            routed_nets: 8,
            unrouted_nets: 2,
            total_connections: 11,
            routed_connections: 9,
            unrouted_connections: 2,
            completion_ratio: 9.0 / 11.0,
            total_trace_length_mm: total_len,
            total_segments: traces.len(),
            total_vias: vias.len(),
            ripup_passes_used: 0,
            total_nodes_expanded: 0,
            nets: Vec::new(),
        },
    };

    let injected_faults = vec![
        InjectedFault {
            id: "F01".to_string(),
            expected_kind: DrcViolationKind::TraceWidthMin,
            expected_severity: DrcSeverity::Error,
            net: "NET_WIDTH".to_string(),
            description_tr: "Minimum iz genişliği ihlali: 0.08 mm < 0.15 mm (F.Cu)".to_string(),
        },
        InjectedFault {
            id: "F02".to_string(),
            expected_kind: DrcViolationKind::TraceWidthMax,
            expected_severity: DrcSeverity::Error,
            net: "NET_WIDTH".to_string(),
            description_tr: "Maksimum iz genişliği ihlali: 1.25 mm > 1.00 mm (F.Cu)".to_string(),
        },
        InjectedFault {
            id: "F03".to_string(),
            expected_kind: DrcViolationKind::TraceToTraceClearance,
            expected_severity: DrcSeverity::Error,
            net: "NET_CLR_A".to_string(),
            description_tr: "İz–iz boşluk ihlali: NET_CLR_A ↔ NET_CLR_B 0.06 mm < 0.15 mm"
                .to_string(),
        },
        InjectedFault {
            id: "F04".to_string(),
            expected_kind: DrcViolationKind::ShortCircuit,
            expected_severity: DrcSeverity::Error,
            net: "NET_SHORT_A".to_string(),
            description_tr: "Kısa devre: NET_SHORT_A × NET_SHORT_B (7.0, 14.0) mm F.Cu".to_string(),
        },
        InjectedFault {
            id: "F05".to_string(),
            expected_kind: DrcViolationKind::OpenCircuit,
            expected_severity: DrcSeverity::Error,
            net: "NET_OPEN".to_string(),
            description_tr: "Açık devre: 3 pinli NET_OPEN 1.50 mm kopuklukla 2 adaya bölünmüş"
                .to_string(),
        },
        InjectedFault {
            id: "F06".to_string(),
            expected_kind: DrcViolationKind::UnconnectedNet,
            expected_severity: DrcSeverity::Error,
            net: "NET_UNCONN".to_string(),
            description_tr: "Bağlanmamış net: NET_UNCONN için hiç bakır yönlendirilmemiş"
                .to_string(),
        },
        InjectedFault {
            id: "F07".to_string(),
            expected_kind: DrcViolationKind::ViaDrill,
            expected_severity: DrcSeverity::Error,
            net: "NET_BAD_VIA".to_string(),
            description_tr: "Via delik çapı ihlali: 0.15 mm < 0.30 mm".to_string(),
        },
        InjectedFault {
            id: "F08".to_string(),
            expected_kind: DrcViolationKind::ViaDiameter,
            expected_severity: DrcSeverity::Error,
            net: "NET_BAD_VIA".to_string(),
            description_tr: "Via pad çapı ihlali: 0.35 mm < 0.60 mm".to_string(),
        },
        InjectedFault {
            id: "F09".to_string(),
            expected_kind: DrcViolationKind::ViaAnnularRing,
            expected_severity: DrcSeverity::Error,
            net: "NET_BAD_VIA".to_string(),
            description_tr: "Via halka genişliği ihlali: 0.100 mm < 0.125 mm".to_string(),
        },
        InjectedFault {
            id: "F10".to_string(),
            expected_kind: DrcViolationKind::ViaAspectRatio,
            expected_severity: DrcSeverity::Error,
            net: "NET_BAD_VIA".to_string(),
            description_tr: "Via en-boy oranı ihlali: 10.67:1 > 8.0:1".to_string(),
        },
        InjectedFault {
            id: "F11".to_string(),
            expected_kind: DrcViolationKind::ViaInPad,
            expected_severity: DrcSeverity::Error,
            net: "NET_BAD_VIA".to_string(),
            description_tr: "Pad içi via ihlali: TP_V1.1 üzerinde via (allow_via_in_pad=false)"
                .to_string(),
        },
        InjectedFault {
            id: "F12".to_string(),
            expected_kind: DrcViolationKind::CutoutClearance,
            expected_severity: DrcSeverity::Error,
            net: "NET_HOLE".to_string(),
            description_tr: "Montaj deliği (MH1) boşluk ihlali: 0.075 mm < 0.30 mm".to_string(),
        },
        InjectedFault {
            id: "F13".to_string(),
            expected_kind: DrcViolationKind::EdgeClearance,
            expected_severity: DrcSeverity::Error,
            net: "NET_EDGE".to_string(),
            description_tr: "Kart kenarı boşluk ihlali: 0.125 mm < 0.30 mm".to_string(),
        },
        InjectedFault {
            id: "F14".to_string(),
            expected_kind: DrcViolationKind::PadToPadClearance,
            expected_severity: DrcSeverity::Error,
            net: "HV_LINE".to_string(),
            description_tr: "Pad–pad boşluk ihlali: J_CLOSE.1 ↔ J_CLOSE.2 0.05 mm < 0.20 mm"
                .to_string(),
        },
        InjectedFault {
            id: "F15".to_string(),
            expected_kind: DrcViolationKind::VoltageClearance,
            expected_severity: DrcSeverity::Error,
            net: "hv_bias".to_string(),
            description_tr: "IPC-2221B (250 V, B4) boşluk ihlali: 0.20 mm < 0.40 mm".to_string(),
        },
        InjectedFault {
            id: "F16".to_string(),
            expected_kind: DrcViolationKind::FloatingCopper,
            expected_severity: DrcSeverity::Warning,
            net: "ORPHAN_NET".to_string(),
            description_tr: "Yüzen/sahipsiz bakır uyarısı: B.Cu üzerinde tanımsız ORPHAN_NET izi"
                .to_string(),
        },
    ];

    Ok(FaultyBoardFixture {
        board,
        placement,
        routed,
        injected_faults,
    })
}
