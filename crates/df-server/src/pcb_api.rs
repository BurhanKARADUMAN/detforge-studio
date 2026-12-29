//! PCB API for the workbench UI (experimental engine `df-pcb`).
//!
//! - `POST /api/pcb`: runs placement (with optional per-component coordinate overrides),
//!   rat's nest, grid routing (A* or Lee on 2-layer or 4-layer FR-4 stackup), DRC,
//!   parasitic extraction (trace/via R, L, C and net-to-net coupling), simulated TIA
//!   pulse impact with and without parasitics, and RS-274X Gerber + Excellon metadata.
//! - `POST /api/pcb/export-gerber-zip`: builds and streams a ready-to-fabricate ZIP
//!   bundle containing all RS-274X Gerber layers, Excellon `drill.drl`, `board_preview.svg`,
//!   and `MANIFEST_SHA256.txt`.
//!
//! Coordinates returned for overlays are in the SVG viewBox frame (mm, Y down).

use df_pcb::{
    deliberate_faulty_board_fixture, export_gerber_rs274x, export_kicad_pcb, extract_parasitics,
    outline_to_ccw_polygon_mm, render_board_svg, route_board, run_drc, simulate_tia_pulse_impact,
    sipm_tia_carrier_board, sipm_tia_carrier_placement_template, standard_4layer_fr4_stackup,
    Board, DrcConfig, GerberPackage, ParasiticConfig, Placement, RatsNestOptions, RoutedBoard,
    RouterConfig, SvgPreviewOptions, TiaPulseImpactReport, TiaPulseParams,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Cursor, Write};
use std::time::Instant;
use zip::write::SimpleFileOptions;

/// Accepted `board` values.
pub const BOARDS: [&str; 2] = ["carrier", "faulty"];
/// Accepted `router` values.
pub const ROUTERS: [&str; 2] = ["astar", "lee"];
/// Accepted `stackup` values.
pub const STACKUPS: [&str; 2] = ["2layer", "4layer"];
/// Accepted component override rotation angles `[deg]` (cardinal 90° steps).
pub const VALID_ROTATIONS_DEG: [f64; 4] = [0.0, 90.0, 180.0, 270.0];
/// Gerber preview lines returned for the top copper layer.
const GERBER_PREVIEW_LINES: usize = 28;
/// Maximum DRC violations returned to the browser.
const MAX_VIOLATIONS: usize = 60;

/// Optional user override for one placed component's coordinates (mm, board frame).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ComponentOverride {
    pub refdes: String,
    pub x_mm: f64,
    pub y_mm: f64,
    #[serde(default)]
    pub rotation_deg: Option<f64>,
}

/// Request body of `POST /api/pcb` and `POST /api/pcb/export-gerber-zip`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PcbRequest {
    /// carrier | faulty
    pub board: String,
    /// astar | lee
    pub router: String,
    /// 2layer | 4layer (applies to carrier board)
    pub stackup: String,
    /// Detector pulse charge in pC (0.1..=1000)
    pub charge_pc: f64,
    /// TIA feedback resistance in Ω (10..=1e6)
    pub feedback_r_ohm: f64,
    /// TIA nominal bandwidth in MHz (1..=5000)
    pub bandwidth_mhz: f64,
    pub show_top: bool,
    pub show_bottom: bool,
    pub show_silk: bool,
    pub show_labels: bool,
    /// Optional component placement overrides (carrier board only)
    #[serde(default)]
    pub overrides: Vec<ComponentOverride>,
}

impl Default for PcbRequest {
    fn default() -> Self {
        let tia = TiaPulseParams::default();
        Self {
            board: "carrier".to_string(),
            router: "astar".to_string(),
            stackup: "2layer".to_string(),
            charge_pc: tia.charge_pc,
            feedback_r_ohm: tia.feedback_r_ohm,
            bandwidth_mhz: tia.bandwidth_mhz,
            show_top: true,
            show_bottom: true,
            show_silk: true,
            show_labels: true,
            overrides: Vec::new(),
        }
    }
}

/// Validate every field; the error message names the offending field.
pub fn validate(req: &PcbRequest) -> Result<(), String> {
    if !BOARDS.contains(&req.board.as_str()) {
        return Err(format!("board '{}' is not one of {BOARDS:?}", req.board));
    }
    if !ROUTERS.contains(&req.router.as_str()) {
        return Err(format!("router '{}' is not one of {ROUTERS:?}", req.router));
    }
    if !STACKUPS.contains(&req.stackup.as_str()) {
        return Err(format!(
            "stackup '{}' is not one of {STACKUPS:?}",
            req.stackup
        ));
    }
    let check = |name: &str, v: f64, lo: f64, hi: f64| -> Result<(), String> {
        if v.is_finite() && (lo..=hi).contains(&v) {
            Ok(())
        } else {
            Err(format!("{name} must be in [{lo}, {hi}], got {v}"))
        }
    };
    check("charge_pc", req.charge_pc, 0.1, 1000.0)?;
    check("feedback_r_ohm", req.feedback_r_ohm, 10.0, 1.0e6)?;
    check("bandwidth_mhz", req.bandwidth_mhz, 1.0, 5000.0)?;
    if req.overrides.len() > 32 {
        return Err("too many component overrides (max 32)".to_string());
    }
    for ov in &req.overrides {
        if ov.refdes.trim().is_empty() {
            return Err("override refdes must not be empty".to_string());
        }
        if !ov.x_mm.is_finite() || !ov.y_mm.is_finite() {
            return Err(format!(
                "override '{}' coordinates must be finite",
                ov.refdes
            ));
        }
        if let Some(rot) = ov.rotation_deg {
            if !rot.is_finite() || !VALID_ROTATIONS_DEG.iter().any(|&a| (rot - a).abs() < 1e-9) {
                return Err(format!(
                    "override '{}' rotation_deg must be one of 0, 90, 180, 270 (got {rot})",
                    ov.refdes
                ));
            }
        }
    }
    Ok(())
}

fn errs(v: Vec<df_core::DfError>) -> (u16, String) {
    let msg = v
        .iter()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("; ");
    (422, msg)
}

/// Transform from board millimetres (Y up) to the SVG viewBox (Y down),
/// matching `render_board_svg`.
struct SvgFrame {
    min_x: f64,
    max_y: f64,
    margin: f64,
}

impl SvgFrame {
    fn of(board: &Board, opts: &SvgPreviewOptions) -> Self {
        let poly = outline_to_ccw_polygon_mm(&board.config().outline, 8);
        let (mut min_x, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
        for &[x, y] in &poly {
            min_x = min_x.min(x);
            max_y = max_y.max(y);
        }
        if !min_x.is_finite() {
            min_x = 0.0;
            max_y = 30.0;
        }
        Self {
            min_x,
            max_y,
            margin: opts.margin_mm.max(0.5),
        }
    }
    fn map(&self, p: [f64; 2]) -> [f64; 2] {
        [
            p[0] - self.min_x + self.margin,
            self.max_y - p[1] + self.margin,
        ]
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn impact_json(r: &TiaPulseImpactReport) -> Value {
    json!({
        "severity": r.severity.label_en(),
        "input_net_rlc": r.input_net_rlc,
        "output_net_rlc": r.output_net_rlc,
        "feedback_coupling_c_pf": r.feedback_coupling_c_pf,
        "nominal_cf_pf": r.nominal_cf_pf,
        "effective_cf_pf": r.effective_cf_pf,
        "effective_bw_mhz": r.effective_bw_mhz,
        "delta_bw_pct": r.delta_bw_pct,
        "delta_peak_pct": r.delta_peak_pct,
        "delta_rise_time_pct": r.delta_rise_time_pct,
        "delta_fwhm_ns": r.delta_fwhm_ns,
        "timing_shift_ps": r.timing_shift_ps,
        "cfd_shift_ps": r.cfd_shift_ps,
        "jitter_multiplier": r.jitter_multiplier,
        "area_ratio": r.area_ratio,
        "baseline": r.baseline,
        "parasitic": r.parasitic,
        "recommendations_en": r.recommendations_en,
        "recommendations_tr": r.recommendations_tr,
        "t_ns": r.sample_t_ns,
        "baseline_mv": r.sample_baseline_mv,
        "parasitic_mv": r.sample_parasitic_mv,
    })
}

fn tia_params(req: &PcbRequest) -> TiaPulseParams {
    TiaPulseParams {
        charge_pc: req.charge_pc,
        feedback_r_ohm: req.feedback_r_ohm,
        bandwidth_mhz: req.bandwidth_mhz,
        ..TiaPulseParams::default()
    }
}

fn build_carrier_boards() -> Result<(Board, Board), (u16, String)> {
    let board_2l = sipm_tia_carrier_board().map_err(errs)?;
    let mut cfg_4l = board_2l.config().clone();
    cfg_4l.name = "LYSO SiPM + Fast TIA 4-Layer Carrier".to_string();
    cfg_4l.stackup = standard_4layer_fr4_stackup();
    let board_4l = Board::new(cfg_4l).map_err(errs)?;
    Ok((board_2l, board_4l))
}

fn apply_overrides(
    board: &Board,
    placement: &mut Placement,
    overrides: &[ComponentOverride],
) -> Result<(), (u16, String)> {
    if overrides.is_empty() {
        return Ok(());
    }
    let summary = board.summary();
    let margin = 2.0;
    let max_x = (summary.width_mm - margin).max(margin);
    let max_y = (summary.height_mm - margin).max(margin);
    for ov in overrides {
        let Some(comp) = placement
            .components
            .iter_mut()
            .find(|c| c.refdes == ov.refdes)
        else {
            return Err((
                422,
                format!("unknown component refdes '{}' in overrides", ov.refdes),
            ));
        };
        if !(margin..=max_x).contains(&ov.x_mm) || !(margin..=max_y).contains(&ov.y_mm) {
            return Err((
                422,
                format!(
                    "component '{}' position ({:.2}, {:.2}) mm outside safe board region [{margin:.1}..{max_x:.1}] x [{margin:.1}..{max_y:.1}] mm",
                    ov.refdes, ov.x_mm, ov.y_mm
                ),
            ));
        }
        comp.position_mm = [ov.x_mm, ov.y_mm];
        if let Some(rot) = ov.rotation_deg {
            let canonical = VALID_ROTATIONS_DEG
                .iter()
                .copied()
                .find(|&a| (rot - a).abs() < 1e-9)
                .unwrap_or(0.0);
            comp.rotation_deg = canonical;
        }
    }
    Ok(())
}

fn base_router_cfg(req: &PcbRequest) -> RouterConfig {
    if req.router == "lee" {
        RouterConfig::lee()
    } else {
        RouterConfig::astar()
    }
}

struct BuiltCarrier {
    board_active: Board,
    placement: Placement,
    routed_active: RoutedBoard,
    gerber: GerberPackage,
    svg_opts: SvgPreviewOptions,
    drc: df_pcb::DrcReport,
    extraction_active: df_pcb::ParasiticExtraction,
    impact_2l: TiaPulseImpactReport,
    impact_4l: TiaPulseImpactReport,
}

fn build_carrier_solution(req: &PcbRequest) -> Result<BuiltCarrier, (u16, String)> {
    let (board_2l, board_4l) = build_carrier_boards()?;
    let mut placement = sipm_tia_carrier_placement_template().map_err(errs)?;
    apply_overrides(&board_2l, &mut placement, &req.overrides)?;

    let router_2l = base_router_cfg(req);
    let mut router_4l = base_router_cfg(req);
    router_4l.routable_layers = vec![0, 3];

    let routed_2l = route_board(&board_2l, &placement, &router_2l).map_err(errs)?;
    let routed_4l = route_board(&board_4l, &placement, &router_4l).map_err(errs)?;

    let pcfg = ParasiticConfig::default();
    let ext_2l = extract_parasitics(&board_2l, &placement, &routed_2l, &pcfg).map_err(errs)?;
    let ext_4l = extract_parasitics(&board_4l, &placement, &routed_4l, &pcfg).map_err(errs)?;

    let tia = tia_params(req);
    let impact_2l = simulate_tia_pulse_impact(&ext_2l, &tia).map_err(errs)?;
    let impact_4l = simulate_tia_pulse_impact(&ext_4l, &tia).map_err(errs)?;

    let (board_active, routed_active, extraction_active) = if req.stackup == "4layer" {
        (board_4l, routed_4l, ext_4l)
    } else {
        (board_2l, routed_2l, ext_2l)
    };
    let drc = run_drc(
        &board_active,
        &placement,
        &routed_active,
        &DrcConfig::default(),
    )
    .map_err(errs)?;
    let gerber = export_gerber_rs274x(&board_active, &placement, &routed_active).map_err(errs)?;
    let svg_opts = SvgPreviewOptions {
        show_top_copper: req.show_top,
        show_bottom_copper: req.show_bottom,
        show_silkscreen: req.show_silk,
        show_labels: req.show_labels,
        ..SvgPreviewOptions::default()
    };

    Ok(BuiltCarrier {
        board_active,
        placement,
        routed_active,
        gerber,
        svg_opts,
        drc,
        extraction_active,
        impact_2l,
        impact_4l,
    })
}

fn layout_json(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    req: &PcbRequest,
) -> Value {
    let opts = SvgPreviewOptions {
        show_top_copper: req.show_top,
        show_bottom_copper: req.show_bottom,
        show_silkscreen: req.show_silk,
        show_labels: req.show_labels,
        ..SvgPreviewOptions::default()
    };
    let svg = render_board_svg(board, placement, routed, &opts);
    let frame = SvgFrame::of(board, &opts);
    let ratsnest = placement.ratsnest(&RatsNestOptions::default());
    let airwires: Vec<Value> = ratsnest
        .nets
        .iter()
        .flat_map(|n| n.edges.iter())
        .map(|e| {
            let a = frame.map(e.from_mm);
            let b = frame.map(e.to_mm);
            json!({ "net": e.net, "x1": round3(a[0]), "y1": round3(a[1]), "x2": round3(b[0]), "y2": round3(b[1]) })
        })
        .collect();
    let components: Vec<Value> = placement
        .components
        .iter()
        .map(|c| {
            let svg_pt = frame.map(c.position_mm);
            let corners_svg: Vec<[f64; 2]> = c
                .courtyard_corners_mm()
                .iter()
                .map(|&p| {
                    let q = frame.map(p);
                    [round3(q[0]), round3(q[1])]
                })
                .collect();
            json!({
                "refdes": c.refdes,
                "package": c.footprint.package,
                "x_mm": round3(c.position_mm[0]),
                "y_mm": round3(c.position_mm[1]),
                "x_svg": round3(svg_pt[0]),
                "y_svg": round3(svg_pt[1]),
                "width_mm": round3(c.footprint.width_mm),
                "height_mm": round3(c.footprint.height_mm),
                "corners_svg": corners_svg,
                "rotation_deg": c.rotation_deg,
                "side": format!("{:?}", c.side),
            })
        })
        .collect();
    let summary = board.summary();
    json!({
        "svg": svg,
        "svg_frame": {
            "min_x": round3(frame.min_x),
            "max_y": round3(frame.max_y),
            "margin": round3(frame.margin),
        },
        "stackup": req.stackup,
        "board": {
            "name": summary.name,
            "width_mm": summary.width_mm,
            "height_mm": summary.height_mm,
            "copper_layers": summary.copper_layers,
            "total_thickness_mm": summary.total_thickness_mm,
            "surface_finish": summary.surface_finish,
        },
        "components": components,
        "airwires": airwires,
        "ratsnest": {
            "edges": ratsnest.total_edges,
            "mst_length_mm": ratsnest.total_mst_length_mm,
            "crossings": ratsnest.crossing_count,
        },
        "routing": {
            "report": routed.report,
            "traces": routed.traces.len(),
            "vias": routed.vias.len(),
        },
    })
}

fn run_carrier(req: &PcbRequest) -> Result<Value, (u16, String)> {
    let t0 = Instant::now();
    let built = build_carrier_solution(req)?;

    let mut nets: Vec<Value> = built
        .extraction_active
        .nets
        .iter()
        .filter(|n| n.segment_count > 0)
        .map(|n| {
            json!({
                "net": n.name,
                "ground": n.is_ground,
                "length_mm": n.total_length_mm,
                "segments": n.segment_count,
                "vias": n.via_count,
                "r_dc_mohm": n.total_r_dc_ohm * 1000.0,
                "l_nh": n.total_l_nh,
                "c_pf": n.total_c_pf,
                "z0_ohm": n.effective_z0_ohm,
                "delay_ps": n.total_delay_ps,
            })
        })
        .collect();
    nets.sort_by(|a, b| {
        b["length_mm"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["length_mm"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let files: Vec<Value> = built
        .gerber
        .gerber_layers
        .iter()
        .map(|(name, text)| json!({ "name": name, "bytes": text.len(), "lines": text.lines().count() }))
        .chain(std::iter::once(json!({
            "name": "drill.drl",
            "bytes": built.gerber.excellon_drill.len(),
            "lines": built.gerber.excellon_drill.lines().count(),
        })))
        .collect();
    let preview_name = built
        .gerber
        .gerber_layers
        .keys()
        .find(|k| k.starts_with("F_Cu"))
        .or_else(|| built.gerber.gerber_layers.keys().next())
        .cloned()
        .unwrap_or_default();
    let preview: Vec<&str> = built
        .gerber
        .gerber_layers
        .get(&preview_name)
        .map(|t| t.lines().take(GERBER_PREVIEW_LINES).collect())
        .unwrap_or_default();

    let mut out = layout_json(
        &built.board_active,
        &built.placement,
        &built.routed_active,
        req,
    );
    let frame = SvgFrame::of(&built.board_active, &built.svg_opts);
    out["mode"] = json!("carrier");
    out["drc"] = drc_json(&built.drc, &frame);
    out["parasitics"] = json!({
        "skin_depth_um": built.extraction_active.skin_depth_um,
        "couplings": built.extraction_active.couplings.len(),
        "nets": nets,
    });
    let active_impact = if req.stackup == "4layer" {
        &built.impact_4l
    } else {
        &built.impact_2l
    };
    out["impact"] = impact_json(active_impact);
    out["impact_2layer"] = impact_json(&built.impact_2l);
    out["impact_4layer"] = impact_json(&built.impact_4l);
    out["gerber"] = json!({
        "files": files,
        "drill_hits": built.gerber.drill_hit_count,
        "sha256": built.gerber.bundle_sha256,
        "preview_name": preview_name,
        "preview": preview,
    });
    out["overrides_applied"] = json!(req.overrides.len());
    out["elapsed_ms"] = json!(t0.elapsed().as_secs_f64() * 1000.0);
    Ok(out)
}

fn drc_json(drc: &df_pcb::DrcReport, frame: &SvgFrame) -> Value {
    let violations: Vec<Value> = drc
        .violations
        .iter()
        .take(MAX_VIOLATIONS)
        .map(|v| {
            let p = frame.map(v.position_mm);
            json!({
                "code": v.code,
                "severity": format!("{:?}", v.severity),
                "kind": format!("{:?}", v.kind),
                "net": v.net,
                "other_net": v.other_net,
                "refdes": v.refdes,
                "layer": v.layer_name,
                "message": v.message,
                "recommendation": v.recommendation,
                "recommendation_tr": v.recommendation_tr,
                "x_svg": round3(p[0]),
                "y_svg": round3(p[1]),
            })
        })
        .collect();
    json!({ "summary": drc.summary, "violations": violations })
}

fn run_faulty(req: &PcbRequest) -> Result<Value, (u16, String)> {
    let t0 = Instant::now();
    let fx = deliberate_faulty_board_fixture().map_err(errs)?;
    let drc = run_drc(&fx.board, &fx.placement, &fx.routed, &DrcConfig::default()).map_err(errs)?;
    let mut out = layout_json(&fx.board, &fx.placement, &fx.routed, req);
    let frame = SvgFrame::of(&fx.board, &SvgPreviewOptions::default());
    out["mode"] = json!("faulty");
    out["drc"] = drc_json(&drc, &frame);
    out["injected_faults"] = json!(fx
        .injected_faults
        .iter()
        .map(|f| json!({ "id": f.id, "kind": format!("{:?}", f.expected_kind), "net": f.net }))
        .collect::<Vec<_>>());
    out["elapsed_ms"] = json!(t0.elapsed().as_secs_f64() * 1000.0);
    Ok(out)
}

fn parse_request(body: &str) -> Result<PcbRequest, (u16, String)> {
    let req: PcbRequest = if body.trim().is_empty() {
        PcbRequest::default()
    } else {
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?
    };
    validate(&req).map_err(|e| (422u16, e))?;
    Ok(req)
}

/// `POST /api/pcb`: validate, run, serialize. `Err((status, message))` maps to
/// the server error contract (`df_core::error_body`).
pub fn handle(body: &str) -> Result<Value, (u16, String)> {
    let req = parse_request(body)?;
    if req.board == "faulty" {
        run_faulty(&req)
    } else {
        run_carrier(&req)
    }
}

/// `POST /api/pcb/export-gerber-zip`: build the active carrier board and package all
/// RS-274X Gerber layers, Excellon drill file, board preview SVG, and SHA-256 manifest
/// into an in-memory `.zip` archive.
pub fn handle_gerber_zip(body: &str) -> Result<Vec<u8>, (u16, String)> {
    let req = parse_request(body)?;
    if req.board != "carrier" {
        return Err((
            422,
            "Gerber fabrication export is only enabled for the carrier board (not the faulty DRC demo)."
                .to_string(),
        ));
    }
    let built = build_carrier_solution(&req)?;
    let svg = render_board_svg(
        &built.board_active,
        &built.placement,
        &built.routed_active,
        &built.svg_opts,
    );

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        for (name, text) in &built.gerber.gerber_layers {
            zw.start_file(name, opts)
                .map_err(|e| (500u16, format!("zip write error ({name}): {e}")))?;
            zw.write_all(text.as_bytes())
                .map_err(|e| (500u16, format!("zip write error ({name}): {e}")))?;
        }

        zw.start_file("drill.drl", opts)
            .map_err(|e| (500u16, format!("zip write error (drill.drl): {e}")))?;
        zw.write_all(built.gerber.excellon_drill.as_bytes())
            .map_err(|e| (500u16, format!("zip write error (drill.drl): {e}")))?;

        zw.start_file("board_preview.svg", opts)
            .map_err(|e| (500u16, format!("zip write error (board_preview.svg): {e}")))?;
        zw.write_all(svg.as_bytes())
            .map_err(|e| (500u16, format!("zip write error (board_preview.svg): {e}")))?;

        let kicad = export_kicad_pcb(&built.board_active, &built.placement, &built.routed_active);
        zw.start_file("board.kicad_pcb", opts)
            .map_err(|e| (500u16, format!("zip write error (board.kicad_pcb): {e}")))?;
        zw.write_all(kicad.as_bytes())
            .map_err(|e| (500u16, format!("zip write error (board.kicad_pcb): {e}")))?;

        let summary = built.board_active.summary();
        let manifest = format!(
            "DetForge Studio PCB Fabrication Bundle\n\
             Board: {}\n\
             Dimensions: {:.2} x {:.2} mm ({} Cu layers, {:.2} mm thick, {})\n\
             Router: {}\n\
             DRC passed: {} ({} errors, {} warnings)\n\
             Drill hits: {}\n\
             Placement overrides: {}\n\
             Gerber bundle SHA-256: {}\n",
            summary.name,
            summary.width_mm,
            summary.height_mm,
            summary.copper_layers,
            summary.total_thickness_mm,
            summary.surface_finish,
            req.router,
            built.drc.summary.passed,
            built.drc.summary.error_count,
            built.drc.summary.warning_count,
            built.gerber.drill_hit_count,
            req.overrides.len(),
            built.gerber.bundle_sha256,
        );
        zw.start_file("MANIFEST_SHA256.txt", opts)
            .map_err(|e| (500u16, format!("zip write error (manifest): {e}")))?;
        zw.write_all(manifest.as_bytes())
            .map_err(|e| (500u16, format!("zip write error (manifest): {e}")))?;

        zw.finish()
            .map_err(|e| (500u16, format!("zip finish error: {e}")))?;
    }
    Ok(cursor.into_inner())
}

/// `POST /api/pcb/export-kicad`: build the active carrier board and export a valid KiCad 7/8
/// `.kicad_pcb` S-expression board file reflecting the chosen stackup, router, and drag overrides.
pub fn handle_kicad_pcb(body: &str) -> Result<String, (u16, String)> {
    let req = parse_request(body)?;
    if req.board != "carrier" {
        return Err((
            422,
            "KiCad PCB export is only enabled for the carrier board (not the faulty DRC demo)."
                .to_string(),
        ));
    }
    let built = build_carrier_solution(&req)?;
    Ok(export_kicad_pcb(
        &built.board_active,
        &built.placement,
        &built.routed_active,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carrier_runs_end_to_end() {
        let out = handle("{}").expect("default carrier study");
        assert_eq!(out["mode"], "carrier");
        assert_eq!(out["stackup"], "2layer");
        assert_eq!(out["board"]["copper_layers"], 2);
        assert!(out["svg"].as_str().unwrap().starts_with("<svg"));
        assert!(out["routing"]["traces"].as_u64().unwrap() > 0);
        assert_eq!(out["drc"]["summary"]["passed"], true);
        assert!(!out["parasitics"]["nets"].as_array().unwrap().is_empty());
        let t = out["impact"]["t_ns"].as_array().unwrap().len();
        assert!(t > 10);
        assert_eq!(out["impact"]["parasitic_mv"].as_array().unwrap().len(), t);
        assert!(out["gerber"]["files"].as_array().unwrap().len() >= 3);
        assert!(!out["impact_4layer"]["t_ns"].as_array().unwrap().is_empty());
        assert!(!out["impact_2layer"]["t_ns"].as_array().unwrap().is_empty());
    }

    #[test]
    fn four_layer_stackup_and_overrides_update_layout_and_parasitics() {
        let out_2l = handle(r#"{"stackup":"2layer"}"#).expect("2layer");
        let out_4l = handle(r#"{"stackup":"4layer"}"#).expect("4layer");
        assert_eq!(out_4l["board"]["copper_layers"], 4);
        assert_eq!(out_4l["stackup"], "4layer");
        // 4-layer ground plane gives lower det_in inductance than 2-layer
        let din_2l = out_2l["parasitics"]["nets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["net"] == "det_in")
            .unwrap();
        let din_4l = out_4l["parasitics"]["nets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["net"] == "det_in")
            .unwrap();
        assert!(
            din_4l["l_nh"].as_f64().unwrap() < din_2l["l_nh"].as_f64().unwrap(),
            "4-layer det_in inductance should be lower than 2-layer"
        );

        // Moving X_TIA further away changes component coordinates and re-routes
        let moved = handle(
            r#"{"stackup":"2layer","overrides":[{"refdes":"X_TIA","x_mm":21.5,"y_mm":13.0}]}"#,
        )
        .expect("moved X_TIA");
        assert_eq!(moved["overrides_applied"], 1);
        let u1 = moved["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["refdes"] == "X_TIA")
            .unwrap();
        assert!((u1["x_mm"].as_f64().unwrap() - 21.5).abs() < 1e-6);
        assert!((u1["y_mm"].as_f64().unwrap() - 13.0).abs() < 1e-6);
    }

    #[test]
    fn gerber_zip_export_contains_layers_drill_svg_and_manifest() {
        let bytes = handle_gerber_zip(r#"{"stackup":"4layer"}"#).expect("4-layer gerber zip");
        assert_eq!(&bytes[0..4], b"PK\x03\x04");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
        let mut names = Vec::new();
        for i in 0..archive.len() {
            names.push(archive.by_index(i).unwrap().name().to_string());
        }
        assert!(names.iter().any(|n| n.starts_with("F_Cu")));
        assert!(names.iter().any(|n| n == "drill.drl"));
        assert!(names.iter().any(|n| n == "board_preview.svg"));
        assert!(names.iter().any(|n| n == "board.kicad_pcb"));
        assert!(names.iter().any(|n| n == "MANIFEST_SHA256.txt"));
        assert!(handle_gerber_zip(r#"{"board":"faulty"}"#).is_err());
    }

    #[test]
    fn kicad_pcb_export_reflects_stackup_and_overrides() {
        let k2 = handle_kicad_pcb(r#"{"stackup":"2layer"}"#).expect("2L kicad");
        assert!(k2.starts_with("(kicad_pcb (version 20221018)"));
        assert!(!k2.contains("\"In1.Cu\""));
        assert!(k2.contains("(fp_text reference \"X_TIA\""));

        let k4 = handle_kicad_pcb(
            r#"{"stackup":"4layer","overrides":[{"refdes":"X_TIA","x_mm":19.5,"y_mm":12.0}]}"#,
        )
        .expect("4L moved kicad");
        assert!(k4.contains("\"In1.Cu\""));
        assert!(k4.contains("\"In2.Cu\""));
        assert!(k4.contains("(at 19.5000 "));
        assert!(handle_kicad_pcb(r#"{"board":"faulty"}"#).is_err());
    }

    #[test]
    fn lee_router_and_layer_toggles() {
        let out = handle(r#"{"router":"lee","show_bottom":false}"#).expect("lee study");
        assert!(!out["svg"].as_str().unwrap().contains("id=\"B_Cu\""));
    }

    #[test]
    fn faulty_board_reports_violations() {
        let out = handle(r#"{"board":"faulty"}"#).expect("faulty board study");
        assert_eq!(out["drc"]["summary"]["passed"], false);
        assert!(!out["drc"]["violations"].as_array().unwrap().is_empty());
        assert!(!out["injected_faults"].as_array().unwrap().is_empty());
    }

    #[test]
    fn rotation_override_accepts_cardinal_angles_and_rotates_footprint() {
        let span = |out: &Value, refdes: &str| -> (f64, f64, f64) {
            let comp = out["components"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["refdes"] == refdes)
                .unwrap();
            let pts = comp["corners_svg"].as_array().unwrap();
            let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
            for p in pts {
                let x = p[0].as_f64().unwrap();
                let y = p[1].as_f64().unwrap();
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
            (
                comp["rotation_deg"].as_f64().unwrap(),
                max_x - min_x,
                max_y - min_y,
            )
        };

        let r0 = handle(
            r#"{"overrides":[{"refdes":"X_TIA","x_mm":18.5,"y_mm":12.5,"rotation_deg":0}]}"#,
        )
        .expect("rot 0");
        let r90 = handle(
            r#"{"overrides":[{"refdes":"X_TIA","x_mm":18.5,"y_mm":12.5,"rotation_deg":90}]}"#,
        )
        .expect("rot 90");
        let r180 = handle(
            r#"{"overrides":[{"refdes":"X_TIA","x_mm":18.5,"y_mm":12.5,"rotation_deg":180}]}"#,
        )
        .expect("rot 180");
        let r270 = handle(
            r#"{"overrides":[{"refdes":"X_TIA","x_mm":18.5,"y_mm":12.5,"rotation_deg":270}]}"#,
        )
        .expect("rot 270");

        let (deg0, w0, h0) = span(&r0, "X_TIA");
        let (deg90, w90, h90) = span(&r90, "X_TIA");
        let (deg180, w180, h180) = span(&r180, "X_TIA");
        let (deg270, w270, h270) = span(&r270, "X_TIA");

        assert!((deg0 - 0.0).abs() < 1e-6);
        assert!((deg90 - 90.0).abs() < 1e-6);
        assert!((deg180 - 180.0).abs() < 1e-6);
        assert!((deg270 - 270.0).abs() < 1e-6);
        // SOIC-8 is 6.6 x 5.4 mm: rotating by 90/270 swaps SVG courtyard width and height.
        assert!((w0 - 6.6).abs() < 0.02 && (h0 - 5.4).abs() < 0.02);
        assert!((w90 - 5.4).abs() < 0.02 && (h90 - 6.6).abs() < 0.02);
        assert!((w180 - 6.6).abs() < 0.02 && (h180 - 5.4).abs() < 0.02);
        assert!((w270 - 5.4).abs() < 0.02 && (h270 - 6.6).abs() < 0.02);

        // Omitting rotation_deg preserves the template's original angle (R_IN starts at 90 deg).
        let kept = handle(r#"{"overrides":[{"refdes":"R_IN","x_mm":14.0,"y_mm":17.5}]}"#)
            .expect("omit rotation_deg");
        let (deg_rin, _, _) = span(&kept, "R_IN");
        assert!((deg_rin - 90.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_bad_requests() {
        assert!(handle(r#"{"board":"x"}"#).is_err());
        assert!(handle(r#"{"router":"maze"}"#).is_err());
        assert!(handle(r#"{"stackup":"6layer"}"#).is_err());
        assert!(handle(r#"{"bandwidth_mhz":0}"#).is_err());
        assert!(handle(r#"{"overrides":[{"refdes":"NOPE","x_mm":10,"y_mm":10}]}"#).is_err());
        assert!(handle(r#"{"overrides":[{"refdes":"X_TIA","x_mm":999,"y_mm":10}]}"#).is_err());
        assert!(handle(
            r#"{"overrides":[{"refdes":"X_TIA","x_mm":18.5,"y_mm":12.5,"rotation_deg":45}]}"#
        )
        .is_err());
        assert!(handle(
            r#"{"overrides":[{"refdes":"X_TIA","x_mm":18.5,"y_mm":12.5,"rotation_deg":-90}]}"#
        )
        .is_err());
        assert!(handle(
            r#"{"overrides":[{"refdes":"X_TIA","x_mm":18.5,"y_mm":12.5,"rotation_deg":360}]}"#
        )
        .is_err());
        assert!(handle("not json").is_err());
    }
}
