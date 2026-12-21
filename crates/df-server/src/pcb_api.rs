//! PCB API for the workbench UI (experimental engine `df-pcb`).
//!
//! - `POST /api/pcb`: one front-end board study, answered synchronously.
//!   - `board = "carrier"`: the built-in LYSO SiPM + fast TIA 2-layer carrier.
//!     Placement → rat's nest → grid router (A* or Lee) → DRC → parasitic
//!     extraction (trace / via R, L, C and net-to-net coupling) → simulated TIA
//!     pulse with and without the extracted parasitics → RS-274X Gerber and
//!     Excellon drill export. The same placement is also routed on a 4-layer
//!     stackup and its pulse impact is reported next to the 2-layer result.
//!   - `board = "faulty"`: a deliberately broken board used to show what the
//!     design rule check reports (shorts, clearance, opens, width, drill).
//!
//! The board, placement and stackup are built-in examples; this module only
//! validates the request, runs the engine and maps the results for display.
//! Coordinates returned for overlays are in the SVG viewBox frame (mm, Y down).

use df_pcb::{
    deliberate_faulty_board_fixture, export_gerber_rs274x, extract_parasitics,
    outline_to_ccw_polygon_mm, render_board_svg, route_board, run_drc, simulate_tia_pulse_impact,
    sipm_tia_carrier_board, sipm_tia_carrier_placement_template, sipm_tia_parasitic_benchmark,
    Board, DrcConfig, ParasiticConfig, Placement, RatsNestOptions, RoutedBoard, RouterConfig,
    SvgPreviewOptions, TiaPulseImpactReport, TiaPulseParams,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Instant;

/// Accepted `board` values.
pub const BOARDS: [&str; 2] = ["carrier", "faulty"];
/// Accepted `router` values.
pub const ROUTERS: [&str; 2] = ["astar", "lee"];
/// Gerber preview lines returned for the top copper layer.
const GERBER_PREVIEW_LINES: usize = 28;
/// Maximum DRC violations returned to the browser.
const MAX_VIOLATIONS: usize = 60;

/// Request body of `POST /api/pcb` (missing fields fall back to defaults).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PcbRequest {
    /// carrier | faulty
    pub board: String,
    /// astar | lee
    pub router: String,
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
}

impl Default for PcbRequest {
    fn default() -> Self {
        let tia = TiaPulseParams::default();
        Self {
            board: "carrier".to_string(),
            router: "astar".to_string(),
            charge_pc: tia.charge_pc,
            feedback_r_ohm: tia.feedback_r_ohm,
            bandwidth_mhz: tia.bandwidth_mhz,
            show_top: true,
            show_bottom: true,
            show_silk: true,
            show_labels: true,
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
            json!({
                "refdes": c.refdes,
                "package": c.footprint.package,
                "x_mm": round3(c.position_mm[0]),
                "y_mm": round3(c.position_mm[1]),
                "rotation_deg": c.rotation_deg,
                "side": format!("{:?}", c.side),
            })
        })
        .collect();
    let summary = board.summary();
    json!({
        "svg": svg,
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
    let board = sipm_tia_carrier_board().map_err(errs)?;
    let placement = sipm_tia_carrier_placement_template().map_err(errs)?;
    let router = if req.router == "lee" {
        RouterConfig::lee()
    } else {
        RouterConfig::astar()
    };
    let routed = route_board(&board, &placement, &router).map_err(errs)?;
    let drc = run_drc(&board, &placement, &routed, &DrcConfig::default()).map_err(errs)?;
    let extraction = extract_parasitics(&board, &placement, &routed, &ParasiticConfig::default())
        .map_err(errs)?;
    let tia = tia_params(req);
    let impact = simulate_tia_pulse_impact(&extraction, &tia).map_err(errs)?;
    let gerber = export_gerber_rs274x(&board, &placement, &routed).map_err(errs)?;
    // same placement on a 4-layer stackup (ground plane under the signal layer)
    let bench = sipm_tia_parasitic_benchmark(&ParasiticConfig::default(), &tia).map_err(errs)?;

    let mut nets: Vec<Value> = extraction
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
    let files: Vec<Value> = gerber
        .gerber_layers
        .iter()
        .map(|(name, text)| json!({ "name": name, "bytes": text.len(), "lines": text.lines().count() }))
        .chain(std::iter::once(json!({
            "name": "drill.drl",
            "bytes": gerber.excellon_drill.len(),
            "lines": gerber.excellon_drill.lines().count(),
        })))
        .collect();
    let preview_name = gerber
        .gerber_layers
        .keys()
        .find(|k| k.starts_with("F_Cu"))
        .or_else(|| gerber.gerber_layers.keys().next())
        .cloned()
        .unwrap_or_default();
    let preview: Vec<&str> = gerber
        .gerber_layers
        .get(&preview_name)
        .map(|t| t.lines().take(GERBER_PREVIEW_LINES).collect())
        .unwrap_or_default();

    let mut out = layout_json(&board, &placement, &routed, req);
    let frame = SvgFrame::of(&board, &SvgPreviewOptions::default());
    out["mode"] = json!("carrier");
    out["drc"] = drc_json(&drc, &frame);
    out["parasitics"] = json!({
        "skin_depth_um": extraction.skin_depth_um,
        "couplings": extraction.couplings.len(),
        "nets": nets,
    });
    out["impact"] = impact_json(&impact);
    out["impact_4layer"] = impact_json(&bench.impact_4layer);
    out["gerber"] = json!({
        "files": files,
        "drill_hits": gerber.drill_hit_count,
        "sha256": gerber.bundle_sha256,
        "preview_name": preview_name,
        "preview": preview,
    });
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

/// `POST /api/pcb`: validate, run, serialize. `Err((status, message))` maps to
/// the server error contract (`df_core::error_body`).
pub fn handle(body: &str) -> Result<Value, (u16, String)> {
    let req: PcbRequest = if body.trim().is_empty() {
        PcbRequest::default()
    } else {
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?
    };
    validate(&req).map_err(|e| (422u16, e))?;
    if req.board == "faulty" {
        run_faulty(&req)
    } else {
        run_carrier(&req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carrier_runs_end_to_end() {
        let out = handle("{}").expect("default carrier study");
        assert_eq!(out["mode"], "carrier");
        assert!(out["svg"].as_str().unwrap().starts_with("<svg"));
        assert!(out["routing"]["traces"].as_u64().unwrap() > 0);
        assert_eq!(out["drc"]["summary"]["passed"], true);
        assert!(!out["parasitics"]["nets"].as_array().unwrap().is_empty());
        let t = out["impact"]["t_ns"].as_array().unwrap().len();
        assert!(t > 10);
        assert_eq!(out["impact"]["parasitic_mv"].as_array().unwrap().len(), t);
        assert!(out["gerber"]["files"].as_array().unwrap().len() >= 3);
        assert!(!out["impact_4layer"]["t_ns"].as_array().unwrap().is_empty());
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
    fn rejects_bad_requests() {
        assert!(handle(r#"{"board":"x"}"#).is_err());
        assert!(handle(r#"{"router":"maze"}"#).is_err());
        assert!(handle(r#"{"bandwidth_mhz":0}"#).is_err());
        assert!(handle("not json").is_err());
    }
}
