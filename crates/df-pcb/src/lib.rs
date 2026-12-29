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

pub mod adv_route;
pub mod board;
pub mod doc;
pub mod doc_drc;
pub mod doc_library;
pub mod drc;
pub mod erc;
pub mod example_comparator;
pub mod fab_export;
pub mod fab_verify;
pub mod footprint;
pub mod gerber;
pub mod ipc356;
pub mod kicad_io;
mod model;
mod netlist;
pub mod parasitics;
pub mod placement;
pub mod router;
pub mod sch_sync;
pub mod sim;
pub mod zone;

pub use adv_route::{
    apply_diff_pair_route, apply_length_tuning, apply_push_and_shove, detect_diff_pair_mate,
    diff_pair_skew, list_diff_pairs, net_total_length_mm, plan_diff_pair_vias, route_diff_pair,
    route_leg_push_and_shove, tune_track_length, DiffPairInfo, DiffPairRouteConfig,
    DiffPairRouteResult, DiffPairSkewReport, DiffPairViaPlan, DocUndoStack, LengthTuneConfig,
    LengthTuneResult, PushShoveConfig, PushShoveResult, RouteClearanceHit, RouteCornerMode,
    RouteResolutionKind, ShoveMode,
};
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
pub use doc::{
    is_copper_layer, is_known_layer, is_valid_pad_layer, outline_segments_to_ccw_polygon,
    rect_outline_segments, sample_arc_points, CutoutKind, DocBoard, DocCourtyard, DocCutout,
    DocDim, DocDrcWaiver, DocFootprint, DocFootprintGraphic, DocNet, DocNetClass,
    DocOutlineSegment, DocPad, DocPart, DocRules, DocSchLabel, DocSchPin, DocSchSymbol, DocSchWire,
    DocSchematic, DocStackup, DocStackupLayer, DocText, DocThermal, DocTrack, DocVia, DocZone,
    OutlineSegKind, PcbDoc, PcbDocSummary, COPPER_LAYERS, MAX_DOC_OUTLINE_SEGMENTS, MAX_DOC_PADS,
    MAX_DOC_TRACK_SEGMENTS, MAX_DOC_ZONES, MAX_NETLIST_BYTES, MAX_NETLIST_COMPONENTS,
    PCB_DOC_SCHEMA, STANDARD_LAYERS,
};
pub use doc_drc::{
    run_doc_audit, violation_fingerprint_drc, violation_fingerprint_erc, DocAuditReport,
    DocAuditSummary, FindingAuditMeta,
};
pub use doc_library::{builtin_doc_footprints, doc_footprint_from_library};
pub use drc::{
    deliberate_faulty_board_fixture, run_drc, run_drc_with_zones, DrcCategory, DrcConfig,
    DrcNetConnectivity, DrcNetStatus, DrcReport, DrcReportFile, DrcSeverity, DrcSummary,
    DrcViolation, DrcViolationKind, FaultyBoardFixture, InjectedFault, PCB_DRC_SCHEMA_VERSION,
};
pub use erc::{run_erc, ErcPinType, ErcReport, ErcSummary, ErcViolation, ErcViolationKind};
pub use fab_export::{
    audit_fab_export, detect_easyeda_parts, export_doc_bom_csv, export_doc_cpl_csv,
    export_doc_excellon_drill, export_doc_excellon_drill_split, export_doc_gerber_rs274x,
    gerber_x2_file_function, preflight_fab_export, render_fab_summary_md,
    strip_easyeda_content_for_share, ExcellonDrillSplit, FabPreflightReport, WaivedDrcEntry,
};
pub use fab_verify::{
    compute_doc_copper_area_mm2, compute_gerber_copper_area_mm2, count_doc_drills,
    parse_excellon_drill, parse_gerber_x2, relative_area_diff_pct, verify_fab_readback,
    CopperAreaCheck, DocDrillCounts, FabReadback, GerberApertureShape, MacroPrimitive,
    ParsedDrillHit, ParsedDrillTool, ParsedExcellonDrill, ParsedGerberAperture, ParsedGerberOp,
    ParsedGerberX2,
};
pub use footprint::{
    lib_hdr_2p, lib_sipm_3mm, lib_sma_edge, lib_smd_0402, lib_smd_0603, lib_smd_0805, lib_soic8,
    lib_sot23_3, lib_trimmer_3p, parse_kicad_mod, sipm_array_footprint, write_kicad_mod, Footprint,
    FootprintBounds, FootprintLibrary, FootprintPad, PadKind, PadShape,
    PCB_FOOTPRINT_SCHEMA_VERSION,
};
pub use gerber::{
    export_excellon_drill, export_gerber_rs274x, export_gerber_rs274x_with_zones, export_kicad_pcb,
    export_kicad_pcb_with_zones, export_tia_carrier_fab_bundle, render_board_svg,
    render_board_svg_with_zones, render_schematic_svg, GerberPackage, SvgPreviewOptions,
    TiaCarrierFabBundle, PCB_GERBER_SCHEMA_VERSION,
};
pub use ipc356::{
    export_doc_ipc356, parse_ipc356, Ipc356Summary, ParsedIpc356, ParsedIpc356Record,
};
pub use kicad_io::{
    export_doc_kicad_mod, export_doc_kicad_pcb, export_doc_kicad_sch, export_doc_kicad_sym,
    export_kicad_sym, import_kicad_mod, import_kicad_pcb, import_kicad_sch, import_kicad_sym,
    ImportResult, KicadSymGraphic, KicadSymPin, KicadSymbol, KicadSymbolLib, KicadVersion,
    UnsupportedItem, MAX_KICAD_INPUT_BYTES,
};
pub use model::{Component, ComponentKind, NetInfo, Pin, Schematic, Subckt};
pub use netlist::{parse_netlist, write_netlist};
pub use parasitics::{
    analyze_waveform_metrics, back_annotate_schematic, back_annotate_spice_deck,
    copper_resistivity_ohm_m, extract_parasitics, ipc2152_ampacity_a, microstrip_hammerstad_jensen,
    simulate_tia_pulse_impact, sipm_tia_parasitic_benchmark, skin_depth_m, stripline_cohn_wadell,
    trace_impedance_by_layer, via_parasitics, BackAnnotatedDeck, BackAnnotationOptions,
    CouplingKind, CouplingParasitic, InjectedSpiceElement, LayerTraceImpedance, LumpedModelKind,
    NetParasitic, ParasiticConfig, ParasiticExtraction, ParasiticImpactSeverity,
    ParasiticReportFile, PulseShapeMetrics, SipmTiaParasiticBenchmark, SpiceVerificationResult,
    TiaPulseImpactReport, TiaPulseParams, TraceGeometryKind, TraceParasitic,
    TransmissionLineParams, ViaGeometryInput, ViaParasitic, ViaRlc, COPPER_REF_TEMP_C,
    COPPER_TEMP_COEFF_PER_K, MAX_PI_SECTIONS, PCB_PARASITIC_SCHEMA_VERSION,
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
pub use sch_sync::{
    annotate_schematic, apply_sync, diff_schematic_pcb, normalize_schematic,
    resolve_schematic_nets, sch_pin_position, symbol_pin_layout, SchematicNets, SyncChange,
    SyncChangeKind, SyncDirection, SyncNote, SyncReport, MAX_SCH_ITEMS, SCH_LINK_KEY,
    SCH_POWER_KEY,
};
pub use zone::{
    bridge_holes_into_outer, fill_doc_zones, filled_poly_to_filled_poly_dist,
    point_to_filled_poly_dist, polygon_area_mm2, polygon_bbox, resolve_doc_zones,
    segment_to_filled_poly_dist, zone_filled_area_mm2, ResolvedZone, ZoneFillConfig, ZoneFillEntry,
    ZoneFillReport, DEFAULT_ZONE_MAX_GRID_CELLS,
};
