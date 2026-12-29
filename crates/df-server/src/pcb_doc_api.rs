//! Stateless HTTP API for unified `detforge.pcb/v2` PCB documents (`df-pcb::doc`).
//!
//! Endpoints (wired via `workbench_route`):
//! - `POST /api/pcb-doc/new`: create an empty rectangular 2- or 4-layer `PcbDoc`.
//! - `POST /api/pcb-doc/validate`: validate a `PcbDoc` (or `{ "doc": ... }`); returns `422` with
//!   structured `issues` when schema/geometry/limit checks (e.g. `> 20_000` pads or `> 100_000`
//!   tracks) fail.
//! - `GET | POST /api/pcb-doc/example`: return a built-in `PcbDoc` example (`tia_carrier`,
//!   `tia_carrier_4layer`, or `empty`).
//! - `GET /api/pcb-doc/footprints`: built-in footprint library as `PcbDoc` footprint bodies.
//! - `POST /api/pcb-doc/convert`: convert from legacy TIA carrier, legacy `(board, placement,
//!   routed_board)`, or SPICE netlist into `PcbDoc`; or run DRC / SVG / Gerber / KiCad export on
//!   a submitted `PcbDoc`.

use df_core::{DfError, ErrorKind};
use df_pcb::board::MAX_BOARD_EXTENT_MM;
use df_pcb::{
    Board, DrcConfig, ParasiticConfig, PcbBoardConfig, PcbDoc, Placement, RoutedBoard,
    SvgPreviewOptions, SyncDirection, ZoneFillConfig, MAX_NETLIST_BYTES,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::OnceLock;

pub type DocApiResult = Result<Value, (u16, Vec<DfError>)>;

fn preview_token(s: &str) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn tia_carrier_example(layers: usize, routed: bool) -> Result<PcbDoc, Vec<DfError>> {
    static CARRIER_2L_ROUTED: OnceLock<Result<PcbDoc, Vec<DfError>>> = OnceLock::new();
    static CARRIER_2L_RAW: OnceLock<Result<PcbDoc, Vec<DfError>>> = OnceLock::new();
    static CARRIER_4L_ROUTED: OnceLock<Result<PcbDoc, Vec<DfError>>> = OnceLock::new();
    static CARRIER_4L_RAW: OnceLock<Result<PcbDoc, Vec<DfError>>> = OnceLock::new();

    match (layers, routed) {
        (2, true) => CARRIER_2L_ROUTED
            .get_or_init(|| PcbDoc::from_tia_carrier(2, true))
            .clone(),
        (2, false) => CARRIER_2L_RAW
            .get_or_init(|| PcbDoc::from_tia_carrier(2, false))
            .clone(),
        (4, true) => CARRIER_4L_ROUTED
            .get_or_init(|| PcbDoc::from_tia_carrier(4, true))
            .clone(),
        (4, false) => CARRIER_4L_RAW
            .get_or_init(|| PcbDoc::from_tia_carrier(4, false))
            .clone(),
        _ => PcbDoc::from_tia_carrier(layers, routed),
    }
}

fn fast_comparator_example(routed: bool) -> Result<PcbDoc, Vec<DfError>> {
    static COMP_ROUTED: OnceLock<Result<PcbDoc, Vec<DfError>>> = OnceLock::new();
    static COMP_RAW: OnceLock<Result<PcbDoc, Vec<DfError>>> = OnceLock::new();
    if routed {
        COMP_ROUTED
            .get_or_init(|| PcbDoc::from_fast_comparator(true))
            .clone()
    } else {
        COMP_RAW
            .get_or_init(|| PcbDoc::from_fast_comparator(false))
            .clone()
    }
}

fn err1(code: u16, msg: impl Into<String>) -> (u16, Vec<DfError>) {
    (
        code,
        vec![DfError::new(ErrorKind::from_http_status(code), msg)],
    )
}

fn bad_req(msg: impl Into<String>) -> (u16, Vec<DfError>) {
    err1(400, msg)
}

fn unprocessable(issues: Vec<DfError>) -> (u16, Vec<DfError>) {
    (422, issues)
}

fn default_new_name() -> String {
    "Untitled PCB".to_string()
}

fn default_new_width_mm() -> f64 {
    60.0
}

fn default_new_height_mm() -> f64 {
    40.0
}

fn default_new_layers() -> usize {
    2
}

/// Request body of `POST /api/pcb-doc/new`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NewDocRequest {
    #[serde(default = "default_new_name")]
    pub name: String,
    #[serde(default = "default_new_width_mm")]
    pub width_mm: f64,
    #[serde(default = "default_new_height_mm")]
    pub height_mm: f64,
    #[serde(default = "default_new_layers")]
    pub layers: usize,
}

impl Default for NewDocRequest {
    fn default() -> Self {
        Self {
            name: default_new_name(),
            width_mm: default_new_width_mm(),
            height_mm: default_new_height_mm(),
            layers: default_new_layers(),
        }
    }
}

/// Request body of `POST /api/pcb-doc/example`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ExampleDocRequest {
    /// `tia_carrier` (default) | `tia_carrier_4layer` | `tlv3501_comparator` | `empty`
    pub kind: String,
    /// Pre-route example boards (default `true`).
    pub routed: bool,
}

impl Default for ExampleDocRequest {
    fn default() -> Self {
        Self {
            kind: "tia_carrier".to_string(),
            routed: true,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_stackup() -> String {
    "2layer".to_string()
}

/// Request body of `POST /api/pcb-doc/convert`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ConvertDocRequest {
    /// `tia_carrier` | `netlist` | `legacy_bundle` | `drc` | `svg` | `gerber` | `kicad` |
    /// `sch_prepare` | `sch_annotate` | `sch_diff` | `sch_apply` | ...
    pub mode: String,
    /// `2layer` | `4layer` (used by `tia_carrier`).
    #[serde(default = "default_stackup")]
    pub stackup: String,
    /// Pre-route carrier board when converting `tia_carrier` (default `true`).
    #[serde(default = "default_true")]
    pub routed: bool,
    /// Raw SPICE netlist text (for `mode == "netlist"`).
    pub netlist: Option<String>,
    /// Optional explicit board width `[mm]` when converting a netlist.
    pub width_mm: Option<f64>,
    /// Optional explicit board height `[mm]` when converting a netlist.
    pub height_mm: Option<f64>,
    /// Legacy board config (for `mode == "legacy_bundle"`).
    pub board: Option<PcbBoardConfig>,
    /// Legacy placement (for `mode == "legacy_bundle"`).
    pub placement: Option<Placement>,
    /// Optional legacy routed copper (for `mode == "legacy_bundle"`).
    pub routed_board: Option<RoutedBoard>,
    /// Submitted `detforge.pcb/v2` document (for `drc`, `svg`, `gerber`, `kicad`).
    pub doc: Option<Value>,
    /// Optional DRC options (for `mode == "drc"`).
    pub drc_config: Option<DrcConfig>,
    /// Optional SVG rendering options (for `mode == "svg"`).
    pub svg_options: Option<SvgPreviewOptions>,
    /// Trace width `[mm]` for `mode == "impedance"` (defaults to `doc.rules.default_trace_width_mm`).
    pub trace_width_mm: Option<f64>,
    /// Optional parasitic extraction config for `mode == "impedance"`.
    pub parasitic_config: Option<ParasiticConfig>,
    /// Optional copper pour configuration for `mode == "fill_zones"`.
    pub zone_fill_config: Option<ZoneFillConfig>,
    /// `to_pcb` | `to_sch` (required by `mode == "sch_diff"` and `"sch_apply"`).
    pub direction: Option<SyncDirection>,
    /// Ids of the approved changes for `mode == "sch_apply"`.
    pub approved: Vec<String>,
    /// Number every symbol again instead of only the open ones (`mode == "sch_annotate"`).
    pub renumber_all: bool,
}

impl Default for ConvertDocRequest {
    fn default() -> Self {
        Self {
            mode: String::new(),
            stackup: default_stackup(),
            routed: true,
            netlist: None,
            width_mm: None,
            height_mm: None,
            board: None,
            placement: None,
            routed_board: None,
            doc: None,
            drc_config: None,
            svg_options: None,
            trace_width_mm: None,
            parasitic_config: None,
            zone_fill_config: None,
            direction: None,
            approved: Vec::new(),
            renumber_all: false,
        }
    }
}

fn parse_doc_from_value(val: Value) -> Result<PcbDoc, (u16, Vec<DfError>)> {
    serde_json::from_value::<PcbDoc>(val)
        .map_err(|e| bad_req(format!("invalid PcbDoc payload: {e}")))
}

fn parse_validated_doc(val: Value) -> Result<PcbDoc, (u16, Vec<DfError>)> {
    let doc = parse_doc_from_value(val)?;
    doc.validate().map_err(unprocessable)?;
    Ok(doc)
}

fn check_optional_netlist_board_dims(
    width_mm: Option<f64>,
    height_mm: Option<f64>,
) -> Result<(), (u16, Vec<DfError>)> {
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
        Err(unprocessable(issues))
    }
}

fn parse_doc_or_envelope(body: &str) -> Result<PcbDoc, (u16, Vec<DfError>)> {
    if body.trim().is_empty() {
        return Err(bad_req("request body must contain a PcbDoc JSON object"));
    }
    let val: Value =
        serde_json::from_str(body).map_err(|e| bad_req(format!("invalid JSON body: {e}")))?;
    let target = match val {
        Value::Object(mut map) => {
            if let Some(inner) = map.remove("doc") {
                inner
            } else {
                Value::Object(map)
            }
        }
        other => other,
    };
    parse_doc_from_value(target)
}

/// `POST /api/pcb-doc/new`: create an empty rectangular 2- or 4-layer `PcbDoc`.
pub fn handle_new(body: &str) -> DocApiResult {
    let req: NewDocRequest = if body.trim().is_empty() {
        NewDocRequest::default()
    } else {
        serde_json::from_str(body)
            .map_err(|e| bad_req(format!("invalid /api/pcb-doc/new JSON: {e}")))?
    };
    let doc = PcbDoc::new_empty(req.name, req.width_mm, req.height_mm, req.layers)
        .map_err(unprocessable)?;
    let summary = doc.summary();
    Ok(json!({ "doc": doc, "summary": summary }))
}

/// `POST /api/pcb-doc/validate`: stateless validation of a `PcbDoc` (returns `422` on violations).
pub fn handle_validate(body: &str) -> DocApiResult {
    let doc = parse_doc_or_envelope(body)?;
    let issues = doc.validate_issues();
    if !issues.is_empty() {
        return Err(unprocessable(issues));
    }
    let summary = doc.summary();
    Ok(json!({
        "ok": true,
        "schema": doc.schema,
        "summary": summary,
        "issues": [],
    }))
}

/// `GET | POST /api/pcb-doc/example`: return a validated example `PcbDoc`.
pub fn handle_example(body: &str) -> DocApiResult {
    let req: ExampleDocRequest = if body.trim().is_empty() {
        ExampleDocRequest::default()
    } else {
        serde_json::from_str(body)
            .map_err(|e| bad_req(format!("invalid /api/pcb-doc/example JSON: {e}")))?
    };
    let kind = req.kind.trim().to_ascii_lowercase();
    let doc = match kind.as_str() {
        "" | "tia_carrier" | "carrier" => tia_carrier_example(2, req.routed),
        "tia_carrier_4layer" | "carrier_4layer" => tia_carrier_example(4, req.routed),
        "tlv3501_comparator" | "fast_comparator" => fast_comparator_example(req.routed),
        "empty" => PcbDoc::new_empty("Empty 2-Layer PCB", 60.0, 40.0, 2),
        other => {
            let shown = preview_token(other);
            return Err(unprocessable(vec![DfError::invalid(
                "kind",
                format!(
                    "unknown example kind '{shown}' (expected 'tia_carrier', 'tia_carrier_4layer', 'tlv3501_comparator', or 'empty')"
                ),
            )]));
        }
    }
    .map_err(unprocessable)?;
    let summary = doc.summary();
    Ok(json!({
        "kind": if kind.is_empty() { "tia_carrier" } else { kind.as_str() },
        "doc": doc,
        "summary": summary,
    }))
}

/// `GET /api/pcb-doc/footprints`: built-in footprint library for the editor's placement tool.
pub fn handle_footprints() -> DocApiResult {
    Ok(json!({ "source": "builtin", "footprints": df_pcb::builtin_doc_footprints() }))
}

/// `POST /api/pcb-doc/convert`: stateless conversion between legacy/netlist formats, `PcbDoc`,
/// and downstream DRC / SVG / Gerber / KiCad outputs.
pub fn handle_convert(body: &str) -> DocApiResult {
    let req: ConvertDocRequest = if body.trim().is_empty() {
        ConvertDocRequest::default()
    } else {
        serde_json::from_str(body)
            .map_err(|e| bad_req(format!("invalid /api/pcb-doc/convert JSON: {e}")))?
    };

    let inferred_mode = if !req.mode.trim().is_empty() {
        req.mode.trim().to_ascii_lowercase()
    } else if req.netlist.is_some() {
        "netlist".to_string()
    } else if req.board.is_some() || req.placement.is_some() {
        "legacy_bundle".to_string()
    } else {
        "tia_carrier".to_string()
    };

    match inferred_mode.as_str() {
        "tia_carrier" | "legacy_carrier" => {
            let layers = match req.stackup.trim().to_ascii_lowercase().as_str() {
                "2layer" | "2" => 2,
                "4layer" | "4" => 4,
                other => {
                    let shown = preview_token(other);
                    return Err(unprocessable(vec![DfError::invalid(
                        "stackup",
                        format!("stackup must be '2layer' or '4layer' (got '{shown}')"),
                    )]));
                }
            };
            let doc = tia_carrier_example(layers, req.routed).map_err(unprocessable)?;
            let summary = doc.summary();
            Ok(json!({ "mode": "tia_carrier", "doc": doc, "summary": summary }))
        }
        "netlist" => {
            let text = req.netlist.as_deref().ok_or_else(|| {
                unprocessable(vec![DfError::invalid(
                    "netlist",
                    "mode 'netlist' requires a non-empty 'netlist' string",
                )])
            })?;
            check_optional_netlist_board_dims(req.width_mm, req.height_mm)?;
            if text.len() > MAX_NETLIST_BYTES {
                return Err(unprocessable(vec![DfError::invalid(
                    "netlist",
                    format!(
                        "SPICE netlist length ({} bytes) exceeds maximum allowed limit ({MAX_NETLIST_BYTES} bytes)",
                        text.len()
                    ),
                )]));
            }
            let doc =
                PcbDoc::from_netlist(text, req.width_mm, req.height_mm).map_err(unprocessable)?;
            let summary = doc.summary();
            Ok(json!({ "mode": "netlist", "doc": doc, "summary": summary }))
        }
        "legacy_bundle" => {
            let bcfg = req.board.ok_or_else(|| {
                unprocessable(vec![DfError::invalid(
                    "board",
                    "mode 'legacy_bundle' requires 'board'",
                )])
            })?;
            let placement = req.placement.ok_or_else(|| {
                unprocessable(vec![DfError::invalid(
                    "placement",
                    "mode 'legacy_bundle' requires 'placement'",
                )])
            })?;
            let board = Board::new(bcfg).map_err(unprocessable)?;
            let doc = PcbDoc::from_legacy(&board, &placement, req.routed_board.as_ref())
                .map_err(unprocessable)?;
            let summary = doc.summary();
            Ok(json!({ "mode": "legacy_bundle", "doc": doc, "summary": summary }))
        }
        "drc" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'drc' requires 'doc'"))?;
            let doc = parse_validated_doc(raw)?;
            let cfg = req.drc_config.unwrap_or_default();
            let drc = doc.run_drc(&cfg).map_err(unprocessable)?;
            Ok(json!({
                "mode": "drc",
                "summary": doc.summary(),
                "drc": drc,
            }))
        }
        "erc" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'erc' requires 'doc'"))?;
            let doc = parse_validated_doc(raw)?;
            let erc = doc.run_erc().map_err(unprocessable)?;
            Ok(json!({
                "mode": "erc",
                "summary": doc.summary(),
                "erc": erc,
            }))
        }
        "audit" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'audit' requires 'doc'"))?;
            let doc = parse_validated_doc(raw)?;
            let cfg = req.drc_config.unwrap_or_default();
            let audit = doc.run_audit(&cfg).map_err(unprocessable)?;
            Ok(json!({
                "mode": "audit",
                "summary": doc.summary(),
                "audit": audit,
            }))
        }
        "svg" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'svg' requires 'doc'"))?;
            let doc = parse_validated_doc(raw)?;
            let opts = req.svg_options.unwrap_or_default();
            let svg = doc.render_svg(&opts).map_err(unprocessable)?;
            Ok(json!({
                "mode": "svg",
                "summary": doc.summary(),
                "svg": svg,
            }))
        }
        "gerber" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'gerber' requires 'doc'"))?;
            let doc = parse_validated_doc(raw)?;
            let gerber = doc.export_gerber().map_err(unprocessable)?;
            Ok(json!({
                "mode": "gerber",
                "summary": doc.summary(),
                "gerber": gerber,
            }))
        }
        "kicad" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'kicad' requires 'doc'"))?;
            let doc = parse_validated_doc(raw)?;
            let kicad = doc.export_kicad_pcb().map_err(unprocessable)?;
            Ok(json!({
                "mode": "kicad",
                "summary": doc.summary(),
                "kicad_pcb": kicad,
            }))
        }
        "impedance" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'impedance' requires 'doc'"))?;
            let doc = parse_validated_doc(raw)?;
            let width_mm = req
                .trace_width_mm
                .unwrap_or(doc.rules.default_trace_width_mm);
            let cfg = req.parasitic_config.unwrap_or_default();
            let layers = doc
                .trace_impedance_by_layer(width_mm, &cfg)
                .map_err(unprocessable)?;
            Ok(json!({
                "mode": "impedance",
                "width_mm": width_mm,
                "layers": layers,
            }))
        }
        "fill_zones" => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req("mode 'fill_zones' requires 'doc'"))?;
            let mut doc = parse_validated_doc(raw)?;
            let cfg = req.zone_fill_config.unwrap_or_default();
            let report = doc.fill_zones(&cfg).map_err(unprocessable)?;
            let summary = doc.summary();
            Ok(json!({
                "mode": "fill_zones",
                "doc": doc,
                "summary": summary,
                "report": report,
            }))
        }
        mode @ ("sch_prepare" | "sch_annotate" | "sch_diff" | "sch_apply") => {
            let raw = req
                .doc
                .ok_or_else(|| bad_req(format!("mode '{mode}' requires 'doc'")))?;
            let mut doc = parse_validated_doc(raw)?;
            match mode {
                "sch_prepare" => {
                    let changed = df_pcb::normalize_schematic(&mut doc).map_err(unprocessable)?;
                    Ok(json!({ "mode": mode, "schematic": doc.schematic, "redrawn": changed }))
                }
                "sch_annotate" => {
                    let n = df_pcb::annotate_schematic(&mut doc, req.renumber_all)
                        .map_err(unprocessable)?;
                    Ok(json!({ "mode": mode, "schematic": doc.schematic, "renamed": n }))
                }
                _ => {
                    let dir = req.direction.ok_or_else(|| {
                        unprocessable(vec![DfError::invalid(
                            "direction",
                            format!("mode '{mode}' requires 'to_pcb' or 'to_sch'"),
                        )])
                    })?;
                    if mode == "sch_diff" {
                        let r = df_pcb::diff_schematic_pcb(&doc, dir).map_err(unprocessable)?;
                        return Ok(json!({ "mode": mode, "report": r }));
                    }
                    let doc =
                        df_pcb::apply_sync(&doc, dir, &req.approved).map_err(unprocessable)?;
                    Ok(json!({ "mode": mode, "summary": doc.summary(), "doc": doc }))
                }
            }
        }
        other => {
            let shown = preview_token(other);
            Err(unprocessable(vec![DfError::invalid(
                "mode",
                format!(
                    "unsupported convert mode '{shown}' (expected 'tia_carrier', 'netlist', 'legacy_bundle', 'drc', 'erc', 'audit', 'svg', 'gerber', 'kicad', 'impedance', 'fill_zones', 'sch_prepare', 'sch_annotate', 'sch_diff', or 'sch_apply')"
                ),
            )]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench_route;
    use df_pcb::{DocFootprint, DocPad, DocPart, PadKind, PadShape, MAX_DOC_PADS, PCB_DOC_SCHEMA};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn schematic_modes_list_and_apply_only_what_is_approved() {
        let root = repo_root();
        let post = |body: Value| {
            let bytes = serde_json::to_vec(&body).unwrap();
            let r = workbench_route("POST", "/api/pcb-doc/convert", &bytes, &root).unwrap();
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            (r.code, v)
        };
        let net = "* t\nV1 a 0 1\nR1 a b 1k\nC1 b 0 1n\n.end\n";
        let (code, v) = post(json!({ "mode": "netlist", "netlist": net }));
        assert_eq!(code, 200, "{v}");
        let mut doc = v["doc"].clone();

        let (_, v) = post(json!({ "mode": "sch_prepare", "doc": doc }));
        assert_eq!(v["redrawn"], false);
        assert_eq!(v["schematic"], doc["schematic"]);

        doc["schematic"]["symbols"][1]["value"] = json!("2k");
        doc["schematic"]["symbols"][2]["refdes"] = json!("C?");
        let ask = json!({ "mode": "sch_diff", "direction": "to_pcb", "doc": doc });
        let (_, v) = post(ask);
        assert_eq!(v["report"]["blockers"][0]["code"], "unnumbered");
        let (_, v) = post(json!({ "mode": "sch_annotate", "doc": doc }));
        assert_eq!(v["renamed"], 1);
        doc["schematic"] = v["schematic"].clone();

        let ask = json!({ "mode": "sch_diff", "direction": "to_pcb", "doc": doc });
        let (_, v) = post(ask);
        let changes = v["report"]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{v}");
        assert_eq!(changes[0]["kind"], "value");
        for (approved, value) in [(json!([]), "1k"), (json!([changes[0]["id"]]), "2k")] {
            let (code, v) = post(json!({
                "mode": "sch_apply", "direction": "to_pcb", "doc": doc, "approved": approved
            }));
            assert_eq!(code, 200, "{v}");
            assert_eq!(v["doc"]["parts"][1]["value"], value);
        }

        // Wrong requests are refused
        for bad in [
            json!({ "mode": "sch_diff", "doc": doc }),
            json!({ "mode": "sch_apply", "direction": "to_pcb", "doc": doc, "approved": ["x"] }),
        ] {
            assert_eq!(post(bad).0, 422);
        }
        assert_eq!(post(json!({ "mode": "sch_prepare" })).0, 400);
    }

    #[test]
    fn pcb_doc_new_example_validate_and_roundtrip_via_routes() {
        let root = repo_root();

        // 1. POST /api/pcb-doc/new
        let new_body = br#"{"name":"Test Board","width_mm":80.0,"height_mm":50.0,"layers":4}"#;
        let r_new = workbench_route("POST", "/api/pcb-doc/new", new_body, &root).unwrap();
        assert_eq!(r_new.code, 200, "{}", String::from_utf8_lossy(&r_new.body));
        let v_new: Value = serde_json::from_slice(&r_new.body).unwrap();
        assert_eq!(v_new["doc"]["schema"], PCB_DOC_SCHEMA);
        assert_eq!(v_new["summary"]["copper_layers"], 4);

        // Validate returned doc (with an added unknown field preserved)
        let mut doc_val = v_new["doc"].clone();
        doc_val["custom_client_note"] = json!("preserved");
        let val_body = serde_json::to_vec(&doc_val).unwrap();
        let r_val = workbench_route("POST", "/api/pcb-doc/validate", &val_body, &root).unwrap();
        assert_eq!(r_val.code, 200, "{}", String::from_utf8_lossy(&r_val.body));
        let v_val: Value = serde_json::from_slice(&r_val.body).unwrap();
        assert_eq!(v_val["ok"], true);

        // 2. GET /api/pcb-doc/example returns routed TIA carrier doc
        let r_ex = workbench_route("GET", "/api/pcb-doc/example", b"", &root).unwrap();
        assert_eq!(r_ex.code, 200, "{}", String::from_utf8_lossy(&r_ex.body));
        let v_ex: Value = serde_json::from_slice(&r_ex.body).unwrap();
        assert_eq!(v_ex["doc"]["schema"], PCB_DOC_SCHEMA);
        assert!(v_ex["summary"]["tracks"].as_u64().unwrap() > 0);

        // 3. Validate the example doc -> 200 OK
        let ex_doc_bytes = serde_json::to_vec(&json!({ "doc": v_ex["doc"] })).unwrap();
        let r_ex_val =
            workbench_route("POST", "/api/pcb-doc/validate", &ex_doc_bytes, &root).unwrap();
        assert_eq!(
            r_ex_val.code,
            200,
            "{}",
            String::from_utf8_lossy(&r_ex_val.body)
        );
    }

    #[test]
    fn pcb_doc_footprint_library_bodies_are_valid_inside_a_document() {
        let root = repo_root();
        let r = workbench_route("GET", "/api/pcb-doc/footprints", b"", &root).unwrap();
        assert_eq!(r.code, 200, "{}", String::from_utf8_lossy(&r.body));
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        let mut doc = PcbDoc::new_empty("Library", 200.0, 100.0, 2).unwrap();
        doc.footprints = serde_json::from_value(v["footprints"].clone()).unwrap();
        assert!(doc.footprints.contains_key("SOT-23"));
        assert!(
            doc.validate_issues().is_empty(),
            "{:?}",
            doc.validate_issues()
        );
    }

    #[test]
    fn pcb_doc_convert_handles_tia_netlist_drc_svg_and_gerber() {
        let root = repo_root();

        // 1. Convert TIA carrier -> PcbDoc
        let r_tia = workbench_route(
            "POST",
            "/api/pcb-doc/convert",
            br#"{"mode":"tia_carrier","stackup":"2layer","routed":true}"#,
            &root,
        )
        .unwrap();
        assert_eq!(r_tia.code, 200, "{}", String::from_utf8_lossy(&r_tia.body));
        let v_tia: Value = serde_json::from_slice(&r_tia.body).unwrap();
        let tia_doc = v_tia["doc"].clone();

        // 2. Run DRC through /api/pcb-doc/convert
        let drc_body = serde_json::to_vec(&json!({ "mode": "drc", "doc": tia_doc })).unwrap();
        let r_drc = workbench_route("POST", "/api/pcb-doc/convert", &drc_body, &root).unwrap();
        assert_eq!(r_drc.code, 200, "{}", String::from_utf8_lossy(&r_drc.body));
        let v_drc: Value = serde_json::from_slice(&r_drc.body).unwrap();
        assert_eq!(v_drc["drc"]["summary"]["passed"], true);

        // 3. Render SVG through /api/pcb-doc/convert
        let svg_body = serde_json::to_vec(&json!({ "mode": "svg", "doc": tia_doc })).unwrap();
        let r_svg = workbench_route("POST", "/api/pcb-doc/convert", &svg_body, &root).unwrap();
        assert_eq!(r_svg.code, 200, "{}", String::from_utf8_lossy(&r_svg.body));
        let v_svg: Value = serde_json::from_slice(&r_svg.body).unwrap();
        assert!(v_svg["svg"].as_str().unwrap().starts_with("<svg "));

        // 4. Export Gerber through /api/pcb-doc/convert
        let gbr_body = serde_json::to_vec(&json!({ "mode": "gerber", "doc": tia_doc })).unwrap();
        let r_gbr = workbench_route("POST", "/api/pcb-doc/convert", &gbr_body, &root).unwrap();
        assert_eq!(r_gbr.code, 200, "{}", String::from_utf8_lossy(&r_gbr.body));
        let v_gbr: Value = serde_json::from_slice(&r_gbr.body).unwrap();
        assert_eq!(v_gbr["gerber"]["bundle_sha256"].as_str().unwrap().len(), 64);

        // 5. Convert SPICE netlist -> PcbDoc
        let nl_body = serde_json::to_vec(&json!({
            "mode": "netlist",
            "netlist": "* RC divider\nV1 in 0 DC 5\nR1 in out 1k\nC1 out 0 10n\n.end\n"
        }))
        .unwrap();
        let r_nl = workbench_route("POST", "/api/pcb-doc/convert", &nl_body, &root).unwrap();
        assert_eq!(r_nl.code, 200, "{}", String::from_utf8_lossy(&r_nl.body));
        let v_nl: Value = serde_json::from_slice(&r_nl.body).unwrap();
        assert_eq!(v_nl["summary"]["parts"], 3);
        assert_eq!(v_nl["summary"]["schematic_symbols"], 3);
    }

    #[test]
    fn pcb_doc_bounds_and_malformed_and_20000_pad_limit_return_400_or_422() {
        let root = repo_root();

        // 1. bounds.rs rejects impossible physical numbers with 400 (bilingual EN/TR)
        let r_oob = workbench_route(
            "POST",
            "/api/pcb-doc/new",
            br#"{"name":"Bad","width_mm":-5.0,"height_mm":40.0,"layers":2}"#,
            &root,
        )
        .unwrap();
        assert_eq!(r_oob.code, 400);
        let msg = String::from_utf8_lossy(&r_oob.body);
        assert!(msg.contains("width_mm") && msg.contains("EN:") && msg.contains("TR:"));

        // 2. Bad JSON -> 400
        let r_bad_json =
            workbench_route("POST", "/api/pcb-doc/validate", b"{broken", &root).unwrap();
        assert_eq!(r_bad_json.code, 400);

        // 3. Invalid schema -> 422
        let mut bad_doc = PcbDoc::new_empty("BadSchema", 40.0, 30.0, 2).unwrap();
        bad_doc.schema = "detforge.pcb/v99".to_string();
        let r_bad_schema = workbench_route(
            "POST",
            "/api/pcb-doc/validate",
            &serde_json::to_vec(&bad_doc).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(r_bad_schema.code, 422);

        // 4. 20,001 pads -> 422
        let mut over = PcbDoc::new_empty("TooManyPads", 500.0, 500.0, 2).unwrap();
        let pads_100: Vec<DocPad> = (0..100)
            .map(|i| DocPad {
                num: format!("{}", i + 1),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x: (i % 10) as f64 * 0.5,
                y: (i / 10) as f64 * 0.5,
                rot: 0.0,
                w: 0.3,
                h: 0.3,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".to_string()],
                extra: BTreeMap::new(),
            })
            .collect();
        over.footprints.insert(
            "BGA100".to_string(),
            DocFootprint {
                name: "BGA100".to_string(),
                description: String::new(),
                tags: Vec::new(),
                pads: pads_100,
                courtyard: None,
                graphics: Vec::new(),
                extra: BTreeMap::new(),
            },
        );
        for i in 0..201 {
            over.parts.push(DocPart {
                id: format!("p-{i}"),
                refdes: format!("U{i}"),
                value: String::new(),
                mpn: String::new(),
                footprint_ref: "BGA100".to_string(),
                x: 10.0 + (i % 20) as f64 * 10.0,
                y: 10.0 + (i / 20) as f64 * 10.0,
                rot: 0.0,
                side: df_pcb::BoardSide::Top,
                locked: false,
                model3d: None,
                datasheet: None,
                pad_nets: BTreeMap::new(),
                pin_types: BTreeMap::new(),
                extra: BTreeMap::new(),
            });
        }
        assert!(over.placed_pad_count() > MAX_DOC_PADS);
        let r_over = workbench_route(
            "POST",
            "/api/pcb-doc/validate",
            &serde_json::to_vec(&over).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(
            r_over.code,
            422,
            "exceeding 20,000 pads must return 422, got {}",
            String::from_utf8_lossy(&r_over.body)
        );
        let v_over: Value = serde_json::from_slice(&r_over.body).unwrap();
        assert!(v_over["error"].as_str().unwrap().contains("20000"));
    }

    #[test]
    fn pcb_doc_convert_validates_drc_svg_gerber_kicad_modes_and_enforces_limits() {
        let root = repo_root();

        // Build a 20,001-pad document
        let mut over_pads = PcbDoc::new_empty("TooManyPads", 500.0, 500.0, 2).unwrap();
        let pads_100: Vec<DocPad> = (0..100)
            .map(|i| DocPad {
                num: format!("{}", i + 1),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x: (i % 10) as f64 * 0.5,
                y: (i / 10) as f64 * 0.5,
                rot: 0.0,
                w: 0.3,
                h: 0.3,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".to_string()],
                extra: BTreeMap::new(),
            })
            .collect();
        over_pads.footprints.insert(
            "BGA100".to_string(),
            DocFootprint {
                name: "BGA100".to_string(),
                description: String::new(),
                tags: Vec::new(),
                pads: pads_100,
                courtyard: None,
                graphics: Vec::new(),
                extra: BTreeMap::new(),
            },
        );
        for i in 0..201 {
            over_pads.parts.push(DocPart {
                id: format!("p-{i}"),
                refdes: format!("U{i}"),
                value: String::new(),
                mpn: String::new(),
                footprint_ref: "BGA100".to_string(),
                x: 10.0 + (i % 20) as f64 * 10.0,
                y: 10.0 + (i / 20) as f64 * 10.0,
                rot: 0.0,
                side: df_pcb::BoardSide::Top,
                locked: false,
                model3d: None,
                datasheet: None,
                pad_nets: BTreeMap::new(),
                pin_types: BTreeMap::new(),
                extra: BTreeMap::new(),
            });
        }
        assert!(over_pads.placed_pad_count() > MAX_DOC_PADS);
        let over_pads_val = serde_json::to_value(&over_pads).unwrap();

        // Build a 100,001-track document
        let mut over_tracks = PcbDoc::new_empty("TooManyTracks", 200.0, 200.0, 2).unwrap();
        over_tracks.tracks = (0..=df_pcb::MAX_DOC_TRACK_SEGMENTS)
            .map(|i| df_pcb::DocTrack {
                id: format!("t-{i}"),
                net: "GND".to_string(),
                layer: "F.Cu".to_string(),
                width: 0.25,
                a: [1.0, 1.0],
                b: [2.0, 1.0],
                arc_mid: None,
                extra: BTreeMap::new(),
            })
            .collect();
        let over_tracks_val = serde_json::to_value(&over_tracks).unwrap();

        // Build an invalid-schema document
        let mut bad_schema = PcbDoc::new_empty("BadSchema", 40.0, 30.0, 2).unwrap();
        bad_schema.schema = "detforge.pcb/v99".to_string();
        let bad_schema_val = serde_json::to_value(&bad_schema).unwrap();

        // Every document-consuming convert mode must enforce full validation and limits.
        for mode in ["drc", "erc", "audit", "svg", "gerber", "kicad"] {
            let body_pads =
                serde_json::to_vec(&json!({ "mode": mode, "doc": over_pads_val })).unwrap();
            let r_pads =
                workbench_route("POST", "/api/pcb-doc/convert", &body_pads, &root).unwrap();
            assert_eq!(
                r_pads.code,
                422,
                "{mode} must reject >20,000 pads with 422, got {}",
                String::from_utf8_lossy(&r_pads.body)
            );
            assert!(String::from_utf8_lossy(&r_pads.body).contains("20000"));

            let body_tracks =
                serde_json::to_vec(&json!({ "mode": mode, "doc": over_tracks_val })).unwrap();
            let r_tracks =
                workbench_route("POST", "/api/pcb-doc/convert", &body_tracks, &root).unwrap();
            assert_eq!(
                r_tracks.code,
                422,
                "{mode} must reject >100,000 tracks with 422, got {}",
                String::from_utf8_lossy(&r_tracks.body)
            );
            assert!(String::from_utf8_lossy(&r_tracks.body).contains("100000"));

            let body_schema =
                serde_json::to_vec(&json!({ "mode": mode, "doc": bad_schema_val })).unwrap();
            let r_schema =
                workbench_route("POST", "/api/pcb-doc/convert", &body_schema, &root).unwrap();
            assert_eq!(r_schema.code, 422, "{mode} must reject bad schema with 422");

            // Raw NaN coordinate token in JSON must be rejected cleanly with 400
            let raw_nan = format!(
                r#"{{"mode":"{mode}","doc":{{"schema":"detforge.pcb/v2","name":"Nan","board":{{"outline":[{{"kind":"line","a":[0,0],"b":[NaN,0]}}]}}}}}}"#
            );
            let r_nan =
                workbench_route("POST", "/api/pcb-doc/convert", raw_nan.as_bytes(), &root).unwrap();
            assert_eq!(r_nan.code, 400, "{mode} must reject NaN JSON with 400");

            // Non-finite graphic radius / out-of-range geometry inside doc must be rejected
            let mut bad_geom = PcbDoc::new_empty("BadGeom", 40.0, 30.0, 2).unwrap();
            bad_geom.board.outline.pop(); // open outline
            let body_geom = serde_json::to_vec(&json!({ "mode": mode, "doc": bad_geom })).unwrap();
            let r_geom =
                workbench_route("POST", "/api/pcb-doc/convert", &body_geom, &root).unwrap();
            assert_eq!(r_geom.code, 422, "{mode} must reject open outline with 422");
        }

        // Positive control: kicad mode succeeds on valid TIA carrier doc
        let tia_doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        let kicad_body = serde_json::to_vec(&json!({ "mode": "kicad", "doc": tia_doc })).unwrap();
        let r_kicad = workbench_route("POST", "/api/pcb-doc/convert", &kicad_body, &root).unwrap();
        assert_eq!(
            r_kicad.code,
            200,
            "{}",
            String::from_utf8_lossy(&r_kicad.body)
        );
        let v_kicad: Value = serde_json::from_slice(&r_kicad.body).unwrap();
        assert!(v_kicad["kicad_pcb"]
            .as_str()
            .unwrap()
            .starts_with("(kicad_pcb "));
    }

    #[test]
    fn pcb_doc_convert_netlist_enforces_dimension_bounds_and_netlist_limits() {
        let root = repo_root();
        let sample_nl = "* RC\nV1 in 0 DC 5\nR1 in out 1k\nC1 out 0 10n\n.end\n";

        // 1. Negative, zero, and >2000 mm dimensions rejected by bounds.rs with HTTP 400 (EN/TR)
        for bad_payload in [
            json!({ "mode": "netlist", "netlist": sample_nl, "width_mm": -5.0 }),
            json!({ "mode": "netlist", "netlist": sample_nl, "height_mm": -1.0 }),
            json!({ "mode": "netlist", "netlist": sample_nl, "width_mm": 0.0 }),
            json!({ "mode": "netlist", "netlist": sample_nl, "height_mm": 0.0 }),
            json!({ "mode": "netlist", "netlist": sample_nl, "width_mm": 2500.0 }),
            json!({ "mode": "netlist", "netlist": sample_nl, "height_mm": 2500.0 }),
        ] {
            let body = serde_json::to_vec(&bad_payload).unwrap();
            let resp = workbench_route("POST", "/api/pcb-doc/convert", &body, &root).unwrap();
            assert_eq!(
                resp.code,
                400,
                "expected 400 for {bad_payload}, got {} ({})",
                resp.code,
                String::from_utf8_lossy(&resp.body)
            );
            let txt = String::from_utf8_lossy(&resp.body);
            assert!(txt.contains("EN:") && txt.contains("TR:"), "{txt}");
        }

        // 2. Raw NaN / Infinity in width_mm or height_mm rejected with HTTP 400
        for raw in [
            r#"{"mode":"netlist","netlist":"* a\nR1 a 0 1k\n.end\n","width_mm":NaN}"#,
            r#"{"mode":"netlist","netlist":"* a\nR1 a 0 1k\n.end\n","height_mm":Infinity}"#,
        ] {
            let resp =
                workbench_route("POST", "/api/pcb-doc/convert", raw.as_bytes(), &root).unwrap();
            assert_eq!(resp.code, 400, "expected 400 for {raw}");
        }

        // 3. Dimensions in [0.1, 5.0) pass bounds.rs (needed for legacy_bundle footprint widths)
        //    but are rejected by netlist board-size validation with HTTP 422
        for sub_min in [
            json!({ "mode": "netlist", "netlist": sample_nl, "width_mm": 2.0 }),
            json!({ "mode": "netlist", "netlist": sample_nl, "height_mm": 4.5 }),
        ] {
            let body = serde_json::to_vec(&sub_min).unwrap();
            let resp = workbench_route("POST", "/api/pcb-doc/convert", &body, &root).unwrap();
            assert_eq!(
                resp.code,
                422,
                "expected 422 for {sub_min}, got {}",
                String::from_utf8_lossy(&resp.body)
            );
        }

        // Direct handle_convert also rejects negative/zero/out-of-range dims without bounds.rs
        let direct_neg = handle_convert(
            r#"{"mode":"netlist","netlist":"* a\nR1 a 0 1k\n.end\n","width_mm":-5.0}"#,
        );
        assert_eq!(direct_neg.unwrap_err().0, 422);

        // 4. Oversized netlist text (> MAX_NETLIST_BYTES) -> HTTP 422
        let mut huge_nl = String::from("* huge\nR1 a 0 1k\n");
        huge_nl.push_str(&"* ".repeat((MAX_NETLIST_BYTES / 2) + 16));
        assert!(huge_nl.len() > MAX_NETLIST_BYTES);
        let huge_body =
            serde_json::to_vec(&json!({ "mode": "netlist", "netlist": huge_nl })).unwrap();
        let r_huge = workbench_route("POST", "/api/pcb-doc/convert", &huge_body, &root).unwrap();
        assert_eq!(
            r_huge.code,
            422,
            "oversized netlist must return 422, got {}",
            String::from_utf8_lossy(&r_huge.body)
        );

        // 5. Netlist exceeding MAX_NETLIST_COMPONENTS -> HTTP 422
        let mut many_nl = String::from("* many\n");
        for i in 0..=df_pcb::MAX_NETLIST_COMPONENTS {
            many_nl.push_str(&format!("R{i} n{i} 0 1k\n"));
        }
        many_nl.push_str(".end\n");
        assert!(many_nl.len() <= MAX_NETLIST_BYTES);
        let many_body =
            serde_json::to_vec(&json!({ "mode": "netlist", "netlist": many_nl })).unwrap();
        let r_many = workbench_route("POST", "/api/pcb-doc/convert", &many_body, &root).unwrap();
        assert_eq!(
            r_many.code,
            422,
            "netlist with too many elements must return 422, got {}",
            String::from_utf8_lossy(&r_many.body)
        );

        // 6. Positive control: valid explicit width_mm & height_mm succeed with HTTP 200
        let ok_body = serde_json::to_vec(&json!({
            "mode": "netlist",
            "netlist": sample_nl,
            "width_mm": 80.0,
            "height_mm": 50.0
        }))
        .unwrap();
        let r_ok = workbench_route("POST", "/api/pcb-doc/convert", &ok_body, &root).unwrap();
        assert_eq!(r_ok.code, 200, "{}", String::from_utf8_lossy(&r_ok.body));
        let v_ok: Value = serde_json::from_slice(&r_ok.body).unwrap();
        assert!((v_ok["summary"]["width_mm"].as_f64().unwrap() - 80.0).abs() < 1e-6);
        assert!((v_ok["summary"]["height_mm"].as_f64().unwrap() - 50.0).abs() < 1e-6);
    }

    #[test]
    fn pcb_doc_convert_impedance_returns_parasitics_and_rejects_invalid_inputs() {
        let root = repo_root();

        // 1. 4-layer TIA carrier: outer layers microstrip, inner layers stripline
        let doc_4l = PcbDoc::from_tia_carrier(4, true).unwrap();
        let body_narrow = serde_json::to_vec(&json!({
            "mode": "impedance",
            "doc": doc_4l,
            "trace_width_mm": 0.20
        }))
        .unwrap();
        let r_narrow =
            workbench_route("POST", "/api/pcb-doc/convert", &body_narrow, &root).unwrap();
        assert_eq!(
            r_narrow.code,
            200,
            "{}",
            String::from_utf8_lossy(&r_narrow.body)
        );
        let v_narrow: Value = serde_json::from_slice(&r_narrow.body).unwrap();
        let layers = v_narrow["layers"].as_array().unwrap();
        assert_eq!(layers.len(), 4);
        assert_eq!(layers[0]["layer_name"], "F.Cu");
        assert_eq!(layers[0]["geometry"], "microstrip");
        assert_eq!(layers[1]["layer_name"], "In1.Cu");
        assert_eq!(layers[1]["geometry"], "stripline");
        assert_eq!(layers[3]["layer_name"], "B.Cu");
        assert_eq!(layers[3]["geometry"], "microstrip");
        let z0_narrow = layers[0]["z0_ohm"].as_f64().unwrap();
        assert!(z0_narrow > 20.0 && z0_narrow < 200.0);
        assert!(layers[0]["delay_ps_per_mm"].as_f64().unwrap() > 3.0);

        // 2. Wider trace lowers Z_0 on the same stackup
        let body_wide = serde_json::to_vec(&json!({
            "mode": "impedance",
            "doc": doc_4l,
            "trace_width_mm": 0.50
        }))
        .unwrap();
        let r_wide = workbench_route("POST", "/api/pcb-doc/convert", &body_wide, &root).unwrap();
        assert_eq!(r_wide.code, 200);
        let v_wide: Value = serde_json::from_slice(&r_wide.body).unwrap();
        let z0_wide = v_wide["layers"][0]["z0_ohm"].as_f64().unwrap();
        assert!(
            z0_wide < z0_narrow,
            "wider trace ({z0_wide} ohm) must have lower Z0 than narrow ({z0_narrow} ohm)"
        );

        // 3. Invalid trace_width_mm -> 422, missing doc -> 400
        let body_bad_w = serde_json::to_vec(&json!({
            "mode": "impedance",
            "doc": doc_4l,
            "trace_width_mm": -0.2
        }))
        .unwrap();
        let r_bad_w = workbench_route("POST", "/api/pcb-doc/convert", &body_bad_w, &root).unwrap();
        assert_eq!(r_bad_w.code, 422);

        let r_no_doc = workbench_route(
            "POST",
            "/api/pcb-doc/convert",
            br#"{"mode":"impedance"}"#,
            &root,
        )
        .unwrap();
        assert_eq!(r_no_doc.code, 400);
    }

    #[test]
    fn pcb_doc_convert_fill_zones_pours_copper_and_validates_inputs() {
        let root = repo_root();
        let mut doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        doc.zones.push(df_pcb::DocZone {
            id: "zone-gnd-top".to_string(),
            net: "0".to_string(),
            layer: "F.Cu".to_string(),
            poly: vec![[0.0, 0.0], [35.0, 0.0], [35.0, 25.0], [0.0, 25.0]],
            clearance: 0.25,
            min_width: 0.20,
            thermal: df_pcb::DocThermal::default(),
            priority: 0,
            fill: None,
            extra: BTreeMap::new(),
        });

        let body = serde_json::to_vec(&json!({
            "mode": "fill_zones",
            "doc": doc,
        }))
        .unwrap();
        let resp = workbench_route("POST", "/api/pcb-doc/convert", &body, &root).unwrap();
        assert_eq!(resp.code, 200, "{}", String::from_utf8_lossy(&resp.body));
        let v: Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(v["mode"], "fill_zones");
        assert!(v["report"]["total_islands"].as_u64().unwrap() >= 1);
        assert!(v["report"]["total_copper_area_mm2"].as_f64().unwrap() > 100.0);
        assert!(v["report"]["elapsed_ms"].as_f64().unwrap() < 2000.0);

        // Filled doc passes DRC cleanly via /api/pcb-doc/convert mode=drc
        let drc_body = serde_json::to_vec(&json!({
            "mode": "drc",
            "doc": v["doc"],
        }))
        .unwrap();
        let r_drc = workbench_route("POST", "/api/pcb-doc/convert", &drc_body, &root).unwrap();
        assert_eq!(r_drc.code, 200, "{}", String::from_utf8_lossy(&r_drc.body));
        let v_drc: Value = serde_json::from_slice(&r_drc.body).unwrap();
        assert_eq!(v_drc["drc"]["summary"]["passed"], true);

        // Invalid grid_pitch_mm -> 422, missing doc -> 400
        let bad_cfg = serde_json::to_vec(&json!({
            "mode": "fill_zones",
            "doc": doc,
            "zone_fill_config": { "grid_pitch_mm": 0.0001 }
        }))
        .unwrap();
        let r_bad = workbench_route("POST", "/api/pcb-doc/convert", &bad_cfg, &root).unwrap();
        assert_eq!(r_bad.code, 422);

        let r_missing = workbench_route(
            "POST",
            "/api/pcb-doc/convert",
            br#"{"mode":"fill_zones"}"#,
            &root,
        )
        .unwrap();
        assert_eq!(r_missing.code, 400);
    }

    #[test]
    fn pcb_doc_convert_audit_and_erc_report_violations_and_apply_waivers() {
        let root = repo_root();
        let mut doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        // Clean carrier audit passes with zero blocking errors
        let ok_body = serde_json::to_vec(&json!({ "mode": "audit", "doc": doc })).unwrap();
        let r_ok = workbench_route("POST", "/api/pcb-doc/convert", &ok_body, &root).unwrap();
        assert_eq!(r_ok.code, 200, "{}", String::from_utf8_lossy(&r_ok.body));
        let v_ok: Value = serde_json::from_slice(&r_ok.body).unwrap();
        assert_eq!(v_ok["audit"]["summary"]["passed"], true);
        assert_eq!(v_ok["audit"]["summary"]["drc_errors"], 0);
        assert_eq!(v_ok["audit"]["summary"]["erc_errors"], 0);

        // Inject a narrow track + an ERC output-output conflict
        doc.tracks[0].width = 0.08;
        doc.parts[0]
            .pin_types
            .insert("+".to_string(), df_pcb::ErcPinType::Output);
        doc.parts
            .iter_mut()
            .find(|p| p.refdes == "R_BIAS")
            .unwrap()
            .pin_types
            .insert("1".to_string(), df_pcb::ErcPinType::Output);

        let bad_body = serde_json::to_vec(&json!({ "mode": "audit", "doc": doc })).unwrap();
        let r_bad = workbench_route("POST", "/api/pcb-doc/convert", &bad_body, &root).unwrap();
        assert_eq!(r_bad.code, 200, "{}", String::from_utf8_lossy(&r_bad.body));
        let v_bad: Value = serde_json::from_slice(&r_bad.body).unwrap();
        assert_eq!(v_bad["audit"]["summary"]["passed"], false);
        assert!(v_bad["audit"]["summary"]["drc_errors"].as_u64().unwrap() >= 1);
        assert!(v_bad["audit"]["summary"]["erc_errors"].as_u64().unwrap() >= 1);

        // Waive all blocking DRC findings and the ERC conflict with explicit rationale -> passes
        let drc_viols = v_bad["audit"]["drc"]["violations"].as_array().unwrap();
        let mut expected_drc_waived = 0usize;
        for (idx, v) in drc_viols.iter().enumerate() {
            if v["severity"] == "error" {
                let drc_fp = v_bad["audit"]["drc_meta"][idx]["fingerprint"]
                    .as_str()
                    .unwrap()
                    .to_string();
                doc.drc_waivers.push(df_pcb::DocDrcWaiver {
                    id: format!("w-api-drc-{idx}"),
                    fingerprint: drc_fp,
                    code: v["code"].as_str().unwrap_or("DRC").to_string(),
                    reason: "Approved narrow test segment".to_string(),
                    note: String::new(),
                    extra: BTreeMap::new(),
                });
                expected_drc_waived += 1;
            }
        }
        let erc_viols = v_bad["audit"]["erc"]["violations"].as_array().unwrap();
        let conflict_idx = erc_viols
            .iter()
            .position(|v| v["code"] == "ERC-OUT-CONFLICT")
            .unwrap();
        let erc_fp = v_bad["audit"]["erc_meta"][conflict_idx]["fingerprint"]
            .as_str()
            .unwrap()
            .to_string();
        doc.drc_waivers.push(df_pcb::DocDrcWaiver {
            id: "w-api-erc".to_string(),
            fingerprint: erc_fp,
            code: "ERC-OUT-CONFLICT".to_string(),
            reason: "Intentional wired test bench".to_string(),
            note: String::new(),
            extra: BTreeMap::new(),
        });
        let waived_body = serde_json::to_vec(&json!({ "mode": "audit", "doc": doc })).unwrap();
        let r_waived =
            workbench_route("POST", "/api/pcb-doc/convert", &waived_body, &root).unwrap();
        assert_eq!(
            r_waived.code,
            200,
            "{}",
            String::from_utf8_lossy(&r_waived.body)
        );
        let v_waived: Value = serde_json::from_slice(&r_waived.body).unwrap();
        assert_eq!(v_waived["audit"]["summary"]["passed"], true);
        assert_eq!(
            v_waived["audit"]["summary"]["drc_waived"].as_u64().unwrap() as usize,
            expected_drc_waived
        );
        assert_eq!(v_waived["audit"]["summary"]["erc_waived"], 1);

        // Standalone mode=erc endpoint works too
        let erc_body = serde_json::to_vec(&json!({ "mode": "erc", "doc": doc })).unwrap();
        let r_erc = workbench_route("POST", "/api/pcb-doc/convert", &erc_body, &root).unwrap();
        assert_eq!(r_erc.code, 200);
        let v_erc: Value = serde_json::from_slice(&r_erc.body).unwrap();
        assert_eq!(v_erc["mode"], "erc");
        assert!(
            v_erc["erc"]["summary"]["output_conflict_violations"]
                .as_u64()
                .unwrap()
                >= 1
        );
    }

    #[test]
    fn tlv3501_comparator_example_passes_audit_and_produces_deterministic_fab_zip() {
        let root = repo_root();
        let r_ex = workbench_route(
            "POST",
            "/api/pcb-doc/example",
            br#"{"kind":"tlv3501_comparator","routed":true}"#,
            &root,
        )
        .unwrap();
        assert_eq!(r_ex.code, 200, "{}", String::from_utf8_lossy(&r_ex.body));
        let v_ex: Value = serde_json::from_slice(&r_ex.body).unwrap();
        assert_eq!(v_ex["kind"], "tlv3501_comparator");
        assert_eq!(v_ex["summary"]["parts"], 10);
        assert_eq!(v_ex["summary"]["schematic_symbols"], 10);

        let audit_body =
            serde_json::to_vec(&json!({ "mode": "audit", "doc": v_ex["doc"] })).unwrap();
        let r_aud = workbench_route("POST", "/api/pcb-doc/convert", &audit_body, &root).unwrap();
        assert_eq!(r_aud.code, 200, "{}", String::from_utf8_lossy(&r_aud.body));
        let v_aud: Value = serde_json::from_slice(&r_aud.body).unwrap();
        assert_eq!(v_aud["audit"]["summary"]["passed"], true);
        assert_eq!(v_aud["audit"]["summary"]["drc_errors"], 0);
        assert_eq!(v_aud["audit"]["summary"]["erc_errors"], 0);

        let zip_req = serde_json::to_vec(&json!({
            "doc": v_ex["doc"],
            "version": "kicad8",
            "ignore_drc_errors": false,
            "include_kicad": true
        }))
        .unwrap();
        let r_z1 = workbench_route("POST", "/api/pcb-io/export-zip", &zip_req, &root).unwrap();
        let r_z2 = workbench_route("POST", "/api/pcb-io/export-zip", &zip_req, &root).unwrap();
        assert_eq!(r_z1.code, 200, "{}", String::from_utf8_lossy(&r_z1.body));
        assert_eq!(r_z1.body, r_z2.body, "fab ZIP must be deterministic");
    }
}
