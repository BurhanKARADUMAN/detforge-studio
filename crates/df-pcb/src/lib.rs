//! `df-pcb`: PCB design engine — schematic data model & SPICE netlist conversion,
//! footprint library & KiCad `.kicad_mod` importer/exporter,
//! board definition: layer stackup, outline/cutouts, and design rules,
//! component placement + rat's nest, grid-based Lee/A* 2-layer routing with vias,
//! Design Rule Check (DRC) with structured JSON/Markdown reporting, PCB parasitic
//! extraction (trace/via R/L/C) with SPICE deck back-annotation and TIA pulse-shape impact,
//! and Gerber RS-274X + Excellon drill + SVG layout/schematic preview export.
//!
//! The schematic model is lossless for the supported SPICE element set:
//! `parse_netlist(write_netlist(s)) == s`.

pub mod board;
pub mod drc;
pub mod footprint;
pub mod gerber;
mod model;
mod netlist;
pub mod parasitics;
pub mod placement;
pub mod router;

pub use board::{
    copper_layer_spans, copper_mm_to_oz, copper_oz_to_mm, dielectric_between_copper,
    fine_pitch_design_rules, high_voltage_detector_rules, ipc2221_min_clearance_mm,
    is_stackup_symmetric, outline_to_ccw_polygon_mm, sipm_tia_carrier_board, stackup_layer_spans,
    standard_2layer_fr4_stackup, standard_4layer_fr4_stackup, standard_design_rules, Board,
    BoardCutout, BoardOutline, BoardSummary, ConductorEnvironment, CopperRole, DesignRules,
    DielectricSpan, EffectiveNetRules, LayerKind, LayerSpan, NetClassRule, PcbBoardConfig,
    PcbBoardFile, RuleKind, RuleViolation, StackupConfig, StackupLayer, ViaRules, COPPER_MM_PER_OZ,
    DEFAULT_COPPER_CONDUCTIVITY_S_M, PCB_BOARD_SCHEMA_VERSION,
};
pub use drc::{
    deliberate_faulty_board_fixture, run_drc, DrcCategory, DrcConfig, DrcNetConnectivity,
    DrcNetStatus, DrcReport, DrcReportFile, DrcSeverity, DrcSummary, DrcViolation,
    DrcViolationKind, FaultyBoardFixture, InjectedFault, PCB_DRC_SCHEMA_VERSION,
};
pub use footprint::{
    lib_sipm_3mm, lib_smd_0402, lib_smd_0603, lib_smd_0805, lib_soic8, lib_sot23_3,
    parse_kicad_mod, sipm_array_footprint, write_kicad_mod, Footprint, FootprintBounds,
    FootprintLibrary, FootprintPad, PadKind, PadShape, PCB_FOOTPRINT_SCHEMA_VERSION,
};
pub use gerber::{
    export_excellon_drill, export_gerber_rs274x, export_tia_carrier_fab_bundle, render_board_svg,
    render_schematic_svg, GerberPackage, SvgPreviewOptions, TiaCarrierFabBundle,
    PCB_GERBER_SCHEMA_VERSION,
};
pub use model::{Component, ComponentKind, NetInfo, Pin, Schematic, Subckt};
pub use netlist::{parse_netlist, write_netlist};
pub use parasitics::{
    analyze_waveform_metrics, back_annotate_schematic, back_annotate_spice_deck,
    copper_resistivity_ohm_m, extract_parasitics, ipc2152_ampacity_a, microstrip_hammerstad_jensen,
    simulate_tia_pulse_impact, sipm_tia_parasitic_benchmark, skin_depth_m, stripline_cohn_wadell,
    via_parasitics, BackAnnotatedDeck, BackAnnotationOptions, CouplingKind, CouplingParasitic,
    InjectedSpiceElement, LumpedModelKind, NetParasitic, ParasiticConfig, ParasiticExtraction,
    ParasiticImpactSeverity, ParasiticReportFile, PulseShapeMetrics, SipmTiaParasiticBenchmark,
    SpiceVerificationResult, TiaPulseImpactReport, TiaPulseParams, TraceGeometryKind,
    TraceParasitic, TransmissionLineParams, ViaGeometryInput, ViaParasitic, ViaRlc,
    COPPER_REF_TEMP_C, COPPER_TEMP_COEFF_PER_K, MAX_PI_SECTIONS, PCB_PARASITIC_SCHEMA_VERSION,
};
pub use placement::{
    default_footprint_for_component, footprint_sipm_3mm, footprint_smd_0402, footprint_smd_0603,
    footprint_smd_0805, footprint_soic8, footprint_sot23_3, sipm_tia_carrier_placement_template,
    BoardSide, ComponentFootprint, ForcePlacementConfig, ForcePlacementReport, ManualPlacement,
    PinOffset, PlacedComponent, Placement, PlacementFile, PlacementNet, PlacementViolation,
    PlacementViolationKind, RatsNest, RatsNestEdge, RatsNestNet, RatsNestOptions,
    MAX_PLACEMENT_ITERATIONS, PCB_PLACEMENT_SCHEMA_VERSION,
};
pub use router::{
    route_board, small_2layer_crossing_benchmark, LayerDirection, NetRoutingStatus, RoutedBoard,
    RouterConfig, RoutingAlgorithm, RoutingFile, RoutingReport, RoutingViolation,
    RoutingViolationKind, TraceSegment, Via, MAX_GRID_CELLS, MAX_RIPUP_PASSES,
    PCB_ROUTING_SCHEMA_VERSION,
};
