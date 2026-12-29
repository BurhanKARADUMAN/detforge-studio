//! Stateless HTTP API for PE.10 PCB Import / Export (KiCad `.kicad_pcb`, `.kicad_mod`,
//! `.kicad_sym`, `.kicad_sch`, Gerber RS-274X + Excellon, CPL CSV, BOM CSV, single ZIP,
//! and pre-export DRC audit).
//!
//! Endpoints (wired via `workbench_route`):
//! - `POST /api/pcb-io/import`: import KiCad `.kicad_pcb`, `.kicad_mod`, `.kicad_sym`, or `.kicad_sch`
//!   (auto-detected by filename/root tag or explicit `format`); never silently drops unsupported items.
//! - `POST /api/pcb-io/preflight`: run pre-export DRC and EasyEDA sharing checks on a `PcbDoc`.
//! - `POST /api/pcb-io/export`: export one artifact (`kicad_pcb`, `kicad_mod`, `kicad_sym`,
//!   `kicad_sch`, `cpl_csv`, `bom_csv`, `gerber`) with pre-export DRC gate.
//! - `POST /api/pcb-io/export-zip`: build a complete single manufacturing & KiCad ZIP archive
//!   (Gerber RS-274X + Excellon + CPL + BOM + SVG + DRC report + KiCad files + SHA-256 manifest)
//!   while enforcing the pre-export DRC warning gate and EasyEDA redistribution guard.
//!
//! Every DRC result names the rules it was run with (`drc_config`), and when EasyEDA parts are
//! stripped from the shared KiCad board that board gets a DRC of its own (`shared_board_drc`).

use df_core::{sha256_bytes, DfError, ErrorKind};
use df_pcb::{
    export_doc_bom_csv, export_doc_cpl_csv, export_doc_excellon_drill_split,
    export_doc_gerber_rs274x, export_doc_ipc356, export_doc_kicad_mod, export_doc_kicad_pcb,
    export_doc_kicad_sch, export_doc_kicad_sym, import_kicad_mod, import_kicad_pcb,
    import_kicad_sch, import_kicad_sym, preflight_fab_export, render_fab_summary_md,
    strip_easyeda_content_for_share, verify_fab_readback, DrcConfig, KicadVersion, PcbDoc,
    SvgPreviewOptions, MAX_KICAD_INPUT_BYTES,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

pub type IoJsonResult = Result<Value, (u16, Value)>;
pub type IoZipResult = Result<Vec<u8>, (u16, Value)>;

const MAX_VIOLATIONS_PREVIEW: usize = 60;

fn err_json(code: u16, msg: impl Into<String>) -> (u16, Value) {
    let e = DfError::new(ErrorKind::from_http_status(code), msg);
    (code, df_core::error_body(&[e]))
}

fn issues_json(code: u16, issues: Vec<DfError>) -> (u16, Value) {
    (code, df_core::error_body(&issues))
}

fn default_auto() -> String {
    "auto".to_string()
}

fn default_kicad8() -> String {
    "kicad8".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct ImportRequest {
    #[serde(default = "default_auto")]
    format: String,
    #[serde(default)]
    filename: Option<String>,
    content: String,
}

#[derive(Debug, Deserialize)]
struct PreflightRequest {
    doc: Value,
    #[serde(default)]
    drc_config: Option<DrcConfig>,
}

#[derive(Debug, Deserialize)]
struct ExportRequest {
    format: String,
    #[serde(default = "default_kicad8")]
    version: String,
    doc: Value,
    #[serde(default)]
    footprint_ref: Option<String>,
    #[serde(default)]
    ignore_drc_errors: bool,
    #[serde(default)]
    drc_override_reason: Option<String>,
    #[serde(default)]
    drc_config: Option<DrcConfig>,
}

#[derive(Debug, Deserialize)]
struct ExportZipRequest {
    doc: Value,
    #[serde(default = "default_kicad8")]
    version: String,
    #[serde(default)]
    ignore_drc_errors: bool,
    #[serde(default)]
    drc_override_reason: Option<String>,
    #[serde(default = "default_true")]
    include_kicad: bool,
    #[serde(default)]
    drc_config: Option<DrcConfig>,
}

fn parse_validated_doc(val: Value) -> Result<PcbDoc, (u16, Value)> {
    let doc: PcbDoc = serde_json::from_value(val)
        .map_err(|e| err_json(400, format!("invalid PcbDoc payload: {e}")))?;
    doc.validate().map_err(|e| issues_json(422, e))?;
    Ok(doc)
}

fn detect_import_format(
    format: &str,
    filename: Option<&str>,
    content: &str,
) -> Result<&'static str, String> {
    let f = format.trim().to_ascii_lowercase();
    match f.as_str() {
        "kicad_pcb" | "pcb" => return Ok("kicad_pcb"),
        "kicad_mod" | "mod" | "footprint" => return Ok("kicad_mod"),
        "kicad_sym" | "sym" | "symbol" => return Ok("kicad_sym"),
        "kicad_sch" | "sch" | "schematic" => return Ok("kicad_sch"),
        "" | "auto" => {}
        other => {
            return Err(format!(
                "unsupported import format '{other}' (expected 'auto', 'kicad_pcb', 'kicad_mod', 'kicad_sym', or 'kicad_sch')"
            ));
        }
    }
    if let Some(name) = filename {
        let low = name.trim().to_ascii_lowercase();
        if low.ends_with(".kicad_pcb") {
            return Ok("kicad_pcb");
        }
        if low.ends_with(".kicad_mod") {
            return Ok("kicad_mod");
        }
        if low.ends_with(".kicad_sym") {
            return Ok("kicad_sym");
        }
        if low.ends_with(".kicad_sch") {
            return Ok("kicad_sch");
        }
    }
    let head = content.trim_start();
    if head.starts_with("(kicad_pcb") {
        Ok("kicad_pcb")
    } else if head.starts_with("(footprint") || head.starts_with("(module") {
        Ok("kicad_mod")
    } else if head.starts_with("(kicad_symbol_lib") {
        Ok("kicad_sym")
    } else if head.starts_with("(kicad_sch") {
        Ok("kicad_sch")
    } else {
        Err("could not detect KiCad format from filename or S-expression header (expected .kicad_pcb, .kicad_mod, .kicad_sym, or .kicad_sch)".to_string())
    }
}

fn safe_filename_stem(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn unique_filename_stem(raw: &str, fallback: &str, used_lower: &mut BTreeSet<String>) -> String {
    let base = safe_filename_stem(raw, fallback);
    if used_lower.insert(base.to_ascii_lowercase()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let tag = format!("_{suffix}");
        let max_prefix = 64usize.saturating_sub(tag.len());
        let prefix: String = base.chars().take(max_prefix).collect();
        let cand = format!("{prefix}{tag}");
        if used_lower.insert(cand.to_ascii_lowercase()) {
            return cand;
        }
        suffix += 1;
    }
}

fn drc_summary_payload(pre: &df_pcb::FabPreflightReport) -> Value {
    let total_violations = pre.drc.violations.len();
    let violations_truncated = total_violations > MAX_VIOLATIONS_PREVIEW;
    let violations: Vec<Value> = pre
        .drc
        .violations
        .iter()
        .take(MAX_VIOLATIONS_PREVIEW)
        .map(|v| {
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
            })
        })
        .collect();
    json!({
        "passed": pre.drc.summary.passed,
        "error_count": pre.error_count,
        "warning_count": pre.warning_count,
        "total_violations": total_violations,
        "violations_truncated": violations_truncated,
        "violations": violations,
    })
}

/// Names of the DRC settings that differ from the defaults (empty = default rules).
fn drc_config_changes(cfg: &DrcConfig) -> Vec<String> {
    let as_map = |c: &DrcConfig| match serde_json::to_value(c) {
        Ok(Value::Object(m)) => m,
        _ => Default::default(),
    };
    let (used, default) = (as_map(cfg), as_map(&DrcConfig::default()));
    let keys: BTreeSet<&String> = used.keys().chain(default.keys()).collect();
    keys.into_iter()
        .filter(|k| used.get(*k) != default.get(*k))
        .cloned()
        .collect()
}

/// The DRC rules actually used. For custom rules this includes the error count under the default
/// rules, so relaxed settings cannot pass for a clean board.
fn drc_config_payload(doc: &PcbDoc, cfg: &DrcConfig) -> Result<Value, (u16, Value)> {
    let changed = drc_config_changes(cfg);
    let default_errors = if changed.is_empty() {
        None
    } else {
        let report = doc
            .run_drc(&DrcConfig::default())
            .map_err(|e| issues_json(422, e))?;
        Some(report.summary.error_count)
    };
    Ok(json!({
        "custom": !changed.is_empty(),
        "changed": changed,
        "values": cfg,
        "default_rules_error_count": default_errors,
    }))
}

/// DRC of the EasyEDA-stripped board that is actually written to the shared KiCad file.
fn shared_board_drc(share_doc: &PcbDoc, cfg: &DrcConfig, excluded: &[String]) -> Value {
    let parts = excluded.join(", ");
    let (passed, errors, warnings, detail) = match share_doc.run_drc(cfg) {
        Ok(r) => (
            Some(r.summary.passed),
            Some(r.summary.error_count),
            Some(r.summary.warning_count),
            json!(r),
        ),
        Err(e) => (None, None, None, df_core::error_body(&e)),
    };
    let count = errors.map_or("n/a".to_string(), |n| n.to_string());
    json!({
        "passed": passed,
        "error_count": errors,
        "warning_count": warnings,
        "excluded_parts": excluded,
        "notice_tr": format!(
            "KiCad kartı, EasyEDA kaynaklı parçalar ({parts}) çıkarılarak yazıldı; asıl DRC sonucu bu karta ait değildir. Yazılan kartın kendi DRC hata sayısı: {count}."
        ),
        "notice_en": format!(
            "The KiCad board was written without EasyEDA-sourced parts ({parts}); the main DRC result does not describe it. DRC errors of the written board: {count}."
        ),
        "report": detail,
    })
}

/// One manifest line per list entry; user text must not be able to forge extra manifest lines.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn drc_gate_error(
    pre: &df_pcb::FabPreflightReport,
    config: &Value,
    missing_reason: bool,
) -> (u16, Value) {
    let msg = if missing_reason {
        "DRC override requires a non-empty engineering rationale (drc_override_reason). / DRC hatası varken istisna için gerekçe yazılması zorunludur.".to_string()
    } else {
        pre.drc_warning_en.clone().unwrap_or_else(|| {
            format!(
                "Pre-export full DRC failed with {} active error(s); set ignore_drc_errors=true with a non-empty drc_override_reason to export anyway.",
                pre.error_count
            )
        })
    };
    (
        422,
        json!({
            "ok": false,
            "error": msg,
            "requires_drc_override": true,
            "requires_override_reason": true,
            "missing_override_reason": missing_reason,
            "error_count": pre.error_count,
            "raw_error_count": pre.raw_error_count,
            "waived_drc_count": pre.waived_drc_count,
            "waived_drc_findings": pre.waived_drc_findings,
            "warning_count": pre.warning_count,
            "drc_warning_tr": pre.drc_warning_tr,
            "drc_warning_en": pre.drc_warning_en,
            "easyeda_excluded": pre.easyeda_excluded,
            "fab_unsupported": pre.fab_unsupported,
            "bom_excluded": pre.bom_excluded,
            "cpl_excluded": pre.cpl_excluded,
            "drc": drc_summary_payload(pre),
            "drc_config": config,
        }),
    )
}

fn check_drc_override<'a>(
    pre: &df_pcb::FabPreflightReport,
    config: &Value,
    ignore: bool,
    reason: Option<&'a str>,
) -> Result<Option<&'a str>, (u16, Value)> {
    if !pre.has_drc_errors {
        return Ok(None);
    }
    if !ignore {
        return Err(drc_gate_error(pre, config, false));
    }
    let clean = reason.map(str::trim).filter(|s| !s.is_empty());
    match clean {
        Some(r) => Ok(Some(r)),
        None => Err(drc_gate_error(pre, config, true)),
    }
}

/// `POST /api/pcb-io/import`
pub fn handle_import(body: &str) -> IoJsonResult {
    if body.trim().is_empty() {
        return Err(err_json(400, "empty /api/pcb-io/import request body"));
    }
    let req: ImportRequest = serde_json::from_str(body)
        .map_err(|e| err_json(400, format!("invalid /api/pcb-io/import JSON: {e}")))?;
    if req.content.trim().is_empty() {
        return Err(err_json(400, "'content' must not be empty"));
    }
    if req.content.len() > MAX_KICAD_INPUT_BYTES {
        return Err(err_json(
            422,
            format!(
                "KiCad file size ({} bytes) exceeds maximum limit ({MAX_KICAD_INPUT_BYTES} bytes)",
                req.content.len()
            ),
        ));
    }
    let fmt = detect_import_format(&req.format, req.filename.as_deref(), &req.content)
        .map_err(|e| err_json(422, e))?;

    match fmt {
        "kicad_pcb" => {
            let res = import_kicad_pcb(&req.content).map_err(|e| issues_json(422, e))?;
            let summary = res.value.summary();
            Ok(json!({
                "format": "kicad_pcb",
                "format_version": res.format_version,
                "generator": res.generator,
                "unsupported": res.unsupported,
                "warnings": res.warnings,
                "summary": summary,
                "doc": res.value,
            }))
        }
        "kicad_mod" => {
            let res = import_kicad_mod(&req.content).map_err(|e| issues_json(422, e))?;
            Ok(json!({
                "format": "kicad_mod",
                "format_version": res.format_version,
                "generator": res.generator,
                "unsupported": res.unsupported,
                "warnings": res.warnings,
                "footprint": res.value,
            }))
        }
        "kicad_sym" => {
            let res = import_kicad_sym(&req.content).map_err(|e| issues_json(422, e))?;
            Ok(json!({
                "format": "kicad_sym",
                "format_version": res.format_version,
                "generator": res.generator,
                "unsupported": res.unsupported,
                "warnings": res.warnings,
                "symbol_lib": res.value,
            }))
        }
        "kicad_sch" => {
            let res = import_kicad_sch(&req.content).map_err(|e| issues_json(422, e))?;
            Ok(json!({
                "format": "kicad_sch",
                "format_version": res.format_version,
                "generator": res.generator,
                "unsupported": res.unsupported,
                "warnings": res.warnings,
                "schematic": res.value,
            }))
        }
        _ => Err(err_json(400, "unsupported import format")),
    }
}

/// `POST /api/pcb-io/preflight`
pub fn handle_preflight(body: &str) -> IoJsonResult {
    if body.trim().is_empty() {
        return Err(err_json(400, "empty /api/pcb-io/preflight request body"));
    }
    let req: PreflightRequest = serde_json::from_str(body)
        .map_err(|e| err_json(400, format!("invalid /api/pcb-io/preflight JSON: {e}")))?;
    let doc = parse_validated_doc(req.doc)?;
    let cfg = req.drc_config.unwrap_or_default();
    let pre = preflight_fab_export(&doc, &cfg).map_err(|e| issues_json(422, e))?;
    Ok(json!({
        "has_drc_errors": pre.has_drc_errors,
        "error_count": pre.error_count,
        "raw_error_count": pre.raw_error_count,
        "waived_drc_count": pre.waived_drc_count,
        "waived_drc_findings": pre.waived_drc_findings,
        "warning_count": pre.warning_count,
        "drc_warning_tr": pre.drc_warning_tr,
        "drc_warning_en": pre.drc_warning_en,
        "easyeda_excluded": pre.easyeda_excluded,
        "fab_unsupported": pre.fab_unsupported,
        "bom_excluded": pre.bom_excluded,
        "cpl_excluded": pre.cpl_excluded,
        "drc": drc_summary_payload(&pre),
        "drc_config": drc_config_payload(&doc, &cfg)?,
    }))
}

/// `POST /api/pcb-io/export`
pub fn handle_export(body: &str) -> IoJsonResult {
    if body.trim().is_empty() {
        return Err(err_json(400, "empty /api/pcb-io/export request body"));
    }
    let req: ExportRequest = serde_json::from_str(body)
        .map_err(|e| err_json(400, format!("invalid /api/pcb-io/export JSON: {e}")))?;
    let doc = parse_validated_doc(req.doc)?;
    let ver = KicadVersion::parse(&req.version).map_err(|e| err_json(422, e))?;
    let fmt = req.format.trim().to_ascii_lowercase();
    let stem = safe_filename_stem(&doc.name, "detforge_board");

    let drc_cfg = req.drc_config.unwrap_or_default();
    let needs_drc = matches!(
        fmt.as_str(),
        "kicad_pcb" | "gerber" | "cpl_csv" | "bom_csv" | "ipc356"
    );
    let pre = if needs_drc {
        let p = preflight_fab_export(&doc, &drc_cfg).map_err(|e| issues_json(422, e))?;
        let config = drc_config_payload(&doc, &drc_cfg)?;
        let _override_reason = check_drc_override(
            &p,
            &config,
            req.ignore_drc_errors,
            req.drc_override_reason.as_deref(),
        )?;
        Some((p, config))
    } else {
        None
    };

    let is_shared_kicad = matches!(
        fmt.as_str(),
        "kicad_pcb" | "kicad_mod" | "kicad_sym" | "kicad_sch"
    );
    let (share_doc_opt, easyeda_excluded) = if is_shared_kicad {
        let (clean, excluded) = strip_easyeda_content_for_share(&doc);
        (Some(clean), excluded)
    } else {
        (None, Vec::new())
    };
    let share_doc = share_doc_opt.as_ref().unwrap_or(&doc);

    let (filename, payload_key, payload_val) = match fmt.as_str() {
        "kicad_pcb" => {
            let txt = export_doc_kicad_pcb(share_doc, ver).map_err(|e| issues_json(422, e))?;
            (format!("{stem}.kicad_pcb"), "content", Value::String(txt))
        }
        "kicad_mod" => {
            let fp = if let Some(r) = req.footprint_ref.as_deref() {
                share_doc.footprints.get(r).ok_or_else(|| {
                    err_json(
                        422,
                        format!("footprint '{r}' not found (or excluded by EasyEDA sharing guard)"),
                    )
                })?
            } else {
                share_doc
                    .footprints
                    .values()
                    .next()
                    .ok_or_else(|| err_json(422, "document contains no exportable footprints"))?
            };
            let txt = export_doc_kicad_mod(fp, ver).map_err(|e| issues_json(422, e))?;
            let fp_stem = safe_filename_stem(&fp.name, "footprint");
            (
                format!("{fp_stem}.kicad_mod"),
                "content",
                Value::String(txt),
            )
        }
        "kicad_sym" => {
            let txt = export_doc_kicad_sym(share_doc, ver).map_err(|e| issues_json(422, e))?;
            (format!("{stem}.kicad_sym"), "content", Value::String(txt))
        }
        "kicad_sch" => {
            let txt = export_doc_kicad_sch(share_doc, ver).map_err(|e| issues_json(422, e))?;
            (format!("{stem}.kicad_sch"), "content", Value::String(txt))
        }
        "cpl_csv" => {
            let txt = export_doc_cpl_csv(&doc).map_err(|e| issues_json(422, e))?;
            (format!("{stem}_CPL.csv"), "content", Value::String(txt))
        }
        "bom_csv" => {
            let txt = export_doc_bom_csv(&doc).map_err(|e| issues_json(422, e))?;
            (format!("{stem}_BOM.csv"), "content", Value::String(txt))
        }
        "ipc356" => {
            let (txt, _) = export_doc_ipc356(&doc).map_err(|e| issues_json(422, e))?;
            (format!("{stem}.ipc"), "content", Value::String(txt))
        }
        "gerber" => {
            let gbr = export_doc_gerber_rs274x(&doc).map_err(|e| issues_json(422, e))?;
            let v = serde_json::to_value(&gbr)
                .map_err(|e| err_json(500, format!("failed serializing GerberPackage: {e}")))?;
            (format!("{stem}_gerber.json"), "gerber", v)
        }
        other => {
            return Err(err_json(
                422,
                format!(
                    "unsupported export format '{other}' (expected kicad_pcb, kicad_mod, kicad_sym, kicad_sch, cpl_csv, bom_csv, ipc356, or gerber)"
                ),
            ));
        }
    };

    let mut out = json!({
        "format": fmt,
        "version": ver.label(),
        "filename": filename,
        "easyeda_excluded": easyeda_excluded,
    });
    out[payload_key] = payload_val;
    if fmt == "kicad_pcb" && !easyeda_excluded.is_empty() {
        out["shared_board_drc"] = shared_board_drc(share_doc, &drc_cfg, &easyeda_excluded);
    }
    if let Some((p, config)) = &pre {
        out["drc"] = drc_summary_payload(p);
        out["drc_config"] = config.clone();
        out["fab_unsupported"] = json!(p.fab_unsupported);
        out["bom_excluded"] = json!(p.bom_excluded);
        out["cpl_excluded"] = json!(p.cpl_excluded);
        out["drc_warning_tr"] = json!(p.drc_warning_tr);
        out["drc_warning_en"] = json!(p.drc_warning_en);
    }
    Ok(out)
}

/// `POST /api/pcb-io/export-zip`
pub fn handle_export_zip(body: &str) -> IoZipResult {
    if body.trim().is_empty() {
        return Err(err_json(400, "empty /api/pcb-io/export-zip request body"));
    }
    let req: ExportZipRequest = serde_json::from_str(body)
        .map_err(|e| err_json(400, format!("invalid /api/pcb-io/export-zip JSON: {e}")))?;
    let doc = parse_validated_doc(req.doc)?;
    let ver = KicadVersion::parse(&req.version).map_err(|e| err_json(422, e))?;

    let drc_cfg = req.drc_config.unwrap_or_default();
    let pre = preflight_fab_export(&doc, &drc_cfg).map_err(|e| issues_json(422, e))?;
    let drc_config = drc_config_payload(&doc, &drc_cfg)?;
    let override_reason = check_drc_override(
        &pre,
        &drc_config,
        req.ignore_drc_errors,
        req.drc_override_reason.as_deref(),
    )?;

    let gbr = export_doc_gerber_rs274x(&doc).map_err(|e| issues_json(422, e))?;
    let split_drills = export_doc_excellon_drill_split(&doc).map_err(|e| issues_json(422, e))?;
    let (ipc356_txt, ipc356_summary) = export_doc_ipc356(&doc).map_err(|e| issues_json(422, e))?;
    let cpl = export_doc_cpl_csv(&doc).map_err(|e| issues_json(422, e))?;
    let bom = export_doc_bom_csv(&doc).map_err(|e| issues_json(422, e))?;
    let svg = doc
        .render_svg(&SvgPreviewOptions::default())
        .map_err(|e| issues_json(422, e))?;
    let drc_json = serde_json::to_string_pretty(&pre.drc)
        .map_err(|e| err_json(500, format!("DRC JSON serialize error: {e}")))?;

    // Never hand out a package whose own files do not read back as this board.
    let readback = verify_fab_readback(
        &doc,
        &gbr.gerber_layers,
        &split_drills.pth_drill,
        &split_drills.npth_drill,
    )
    .map_err(|errors| {
        err_json(
            500,
            format!(
                "fabrication read-back check failed, no package was produced / üretim dosyaları geri okuma denetiminden geçmedi, paket üretilmedi: {}",
                errors.join("; ")
            ),
        )
    })?;

    let (share_doc, easyeda_excluded) = strip_easyeda_content_for_share(&doc);

    let custom_drc_note = if drc_config["custom"] == true {
        Some(format!(
            "DRC ran with custom rules (changed: {}); under default rules this board has {} error(s).",
            drc_config_changes(&drc_cfg).join(", "),
            drc_config["default_rules_error_count"]
        ))
    } else {
        None
    };

    let summary_md = render_fab_summary_md(
        &doc,
        &pre,
        &gbr,
        &split_drills,
        &ipc356_summary,
        &readback,
        override_reason,
        custom_drc_note.as_deref(),
        &easyeda_excluded,
    );

    let mut shared_notice: Option<String> = None;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, txt) in &gbr.gerber_layers {
        files.push((format!("gerber/{name}"), txt.as_bytes().to_vec()));
    }
    files.push((
        "gerber/drill-PTH.drl".to_string(),
        split_drills.pth_drill.into_bytes(),
    ));
    files.push((
        "gerber/drill-NPTH.drl".to_string(),
        split_drills.npth_drill.into_bytes(),
    ));
    files.push((
        "gerber/drill.drl".to_string(),
        gbr.excellon_drill.as_bytes().to_vec(),
    ));
    files.push(("netlist/ipc356.ipc".to_string(), ipc356_txt.into_bytes()));
    files.push(("assembly/CPL.csv".to_string(), cpl.into_bytes()));
    files.push(("assembly/BOM.csv".to_string(), bom.into_bytes()));
    files.push(("SUMMARY.md".to_string(), summary_md.into_bytes()));
    files.push(("board_preview.svg".to_string(), svg.into_bytes()));
    files.push(("drc_report.json".to_string(), drc_json.into_bytes()));

    if req.include_kicad {
        let kpcb = export_doc_kicad_pcb(&share_doc, ver).map_err(|e| issues_json(422, e))?;
        let ksch = export_doc_kicad_sch(&share_doc, ver).map_err(|e| issues_json(422, e))?;
        let ksym = export_doc_kicad_sym(&share_doc, ver).map_err(|e| issues_json(422, e))?;
        files.push(("kicad/board.kicad_pcb".to_string(), kpcb.into_bytes()));
        if !easyeda_excluded.is_empty() {
            let shared = shared_board_drc(&share_doc, &drc_cfg, &easyeda_excluded);
            shared_notice = shared["notice_en"].as_str().map(str::to_string);
            let txt = serde_json::to_string_pretty(&shared)
                .map_err(|e| err_json(500, format!("DRC JSON serialize error: {e}")))?;
            files.push(("kicad/board_drc_report.json".to_string(), txt.into_bytes()));
        }
        files.push(("kicad/schematic.kicad_sch".to_string(), ksch.into_bytes()));
        files.push(("kicad/symbols.kicad_sym".to_string(), ksym.into_bytes()));
        let mut used_fp_stems: BTreeSet<String> = BTreeSet::new();
        for fp in share_doc.footprints.values() {
            let kmod = export_doc_kicad_mod(fp, ver).map_err(|e| issues_json(422, e))?;
            let fp_name = unique_filename_stem(&fp.name, "footprint", &mut used_fp_stems);
            files.push((
                format!("kicad/footprints/{fp_name}.kicad_mod"),
                kmod.into_bytes(),
            ));
        }
    }

    // Deterministic entry order so identical documents produce byte-for-byte identical ZIPs.
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let summary = doc.summary();
    let mut manifest = format!(
        "DetForge Studio Complete PCB Fabrication & KiCad Bundle (Gerber X2 / UR.1)\n\
         Board: {}\n\
         Schema: {}\n\
         Dimensions: {:.2} x {:.2} mm ({} Cu layers, {:.2} mm thick)\n\
         KiCad format: {}\n\
         DRC passed: {} ({} active error(s), {} warning(s), {} waived)\n\
         Drill hits: {} PTH + {} NPTH = {} total\n\
         IPC-D-356 records: {} ({} net(s))\n\
         Gerber X2 bundle SHA-256: {}\n",
        summary.name,
        summary.schema,
        summary.width_mm,
        summary.height_mm,
        summary.copper_layers,
        summary.thickness_mm,
        ver.label(),
        !pre.has_drc_errors,
        pre.error_count,
        pre.warning_count,
        pre.waived_drc_count,
        split_drills.pth_hit_count,
        split_drills.npth_hit_count,
        gbr.drill_hit_count,
        ipc356_summary.total_records,
        ipc356_summary.distinct_nets,
        gbr.bundle_sha256,
    );
    if drc_config["custom"] == true {
        manifest.push_str(&format!(
            "WARNING: DRC RAN WITH CUSTOM RULES (changed: {}); under the default rules this board has {} error(s)\n",
            drc_config_changes(&drc_cfg).join(", "),
            drc_config["default_rules_error_count"]
        ));
    }
    manifest.push_str(&format!("DRC rules: {}\n", drc_config["values"]));
    if pre.has_drc_errors {
        let reason_line = one_line(override_reason.unwrap_or(""));
        manifest.push_str(&format!(
            "WARNING: EXPORTED WITH {} DRC ERROR(S) (explicit user override; rationale: {reason_line})\n",
            pre.error_count
        ));
    }
    for w in &pre.waived_drc_findings {
        manifest.push_str(&one_line(&format!(
            "DRC WAIVER [{}] ({:.2}, {:.2}): {}",
            w.code, w.position_mm[0], w.position_mm[1], w.reason
        )));
        manifest.push('\n');
    }
    if !easyeda_excluded.is_empty() {
        manifest.push_str(&format!(
            "NOTICE: Excluded EasyEDA-sourced parts from shared KiCad files (non-redistribution policy): {}\n",
            one_line(&easyeda_excluded.join(", "))
        ));
    }
    if let Some(notice) = &shared_notice {
        manifest.push_str(&format!("NOTICE: {}\n", one_line(notice)));
    }
    for item in &pre.fab_unsupported {
        manifest.push_str(&one_line(&format!(
            "NOT IN FABRICATION FILES: {} on {} (x{}), e.g. {}",
            item.tag, item.context, item.count, item.sample
        )));
        manifest.push('\n');
    }
    for (file, refs) in [
        ("BOM.csv", &pre.bom_excluded),
        ("CPL.csv", &pre.cpl_excluded),
    ] {
        if !refs.is_empty() {
            manifest.push_str(&one_line(&format!(
                "NOTICE: Left out of {file} by KiCad attributes: {}",
                refs.join(", ")
            )));
            manifest.push('\n');
        }
    }
    manifest.push_str("\nSHA-256 File Manifest:\n");
    for (path, bytes) in &files {
        manifest.push_str(&format!("  {}  {}\n", sha256_bytes(bytes), path));
    }

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        // Fixed DOS timestamp (1980-01-01 00:00:00) and permissions guarantee byte-for-byte
        // identical ZIP output across repeated exports.
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        for (path, bytes) in &files {
            zw.start_file(path, opts)
                .map_err(|e| err_json(500, format!("zip start_file '{path}': {e}")))?;
            zw.write_all(bytes)
                .map_err(|e| err_json(500, format!("zip write '{path}': {e}")))?;
        }
        zw.start_file("MANIFEST_SHA256.txt", opts)
            .map_err(|e| err_json(500, format!("zip start_file manifest: {e}")))?;
        zw.write_all(manifest.as_bytes())
            .map_err(|e| err_json(500, format!("zip write manifest: {e}")))?;
        zw.finish()
            .map_err(|e| err_json(500, format!("zip finish error: {e}")))?;
    }

    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench_route;
    use df_pcb::deliberate_faulty_board_fixture;
    use std::io::Read;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn pcb_io_export_import_roundtrip_and_zip_via_routes() {
        let root = repo_root();
        let doc = PcbDoc::from_tia_carrier(2, true).expect("TIA carrier");
        let doc_val = serde_json::to_value(&doc).unwrap();

        // 1. Preflight passes cleanly on TIA carrier
        let pre_resp = workbench_route(
            "POST",
            "/api/pcb-io/preflight",
            &serde_json::to_vec(&json!({ "doc": doc_val })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(
            pre_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&pre_resp.body)
        );
        let pre_v: Value = serde_json::from_slice(&pre_resp.body).unwrap();
        assert_eq!(pre_v["has_drc_errors"], false);

        // 2. Export KiCad PCB (V8) then import it back through /api/pcb-io/import
        let exp_resp = workbench_route(
            "POST",
            "/api/pcb-io/export",
            &serde_json::to_vec(&json!({
                "format": "kicad_pcb",
                "version": "kicad8",
                "doc": doc_val
            }))
            .unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(
            exp_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&exp_resp.body)
        );
        let exp_v: Value = serde_json::from_slice(&exp_resp.body).unwrap();
        let kicad_txt = exp_v["content"].as_str().unwrap();
        assert!(kicad_txt.starts_with("(kicad_pcb (version 20240108)"));

        let imp_resp = workbench_route(
            "POST",
            "/api/pcb-io/import",
            &serde_json::to_vec(&json!({
                "format": "auto",
                "filename": "carrier.kicad_pcb",
                "content": kicad_txt
            }))
            .unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(
            imp_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&imp_resp.body)
        );
        let imp_v: Value = serde_json::from_slice(&imp_resp.body).unwrap();
        assert_eq!(imp_v["format"], "kicad_pcb");
        assert_eq!(imp_v["unsupported"].as_array().unwrap().len(), 0);
        assert_eq!(imp_v["summary"]["parts"], doc.parts.len());

        // 3. Export complete single ZIP bundle
        let zip_resp = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({ "doc": doc_val, "version": "kicad8" })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(zip_resp.code, 200);
        assert_eq!(zip_resp.content_type, "application/zip");
        let mut archive = zip::ZipArchive::new(Cursor::new(zip_resp.body)).expect("valid zip");
        let mut names = Vec::new();
        for i in 0..archive.len() {
            names.push(archive.by_index(i).unwrap().name().to_string());
        }
        for need in [
            "gerber/F_Cu.gtl",
            "gerber/B_Cu.gbl",
            "gerber/F_Mask.gts",
            "gerber/B_Mask.gbs",
            "gerber/F_Paste.gtp",
            "gerber/B_Paste.gbp",
            "gerber/F_SilkS.gto",
            "gerber/B_SilkS.gbo",
            "gerber/Edge_Cuts.gm1",
            "gerber/drill-PTH.drl",
            "gerber/drill-NPTH.drl",
            "gerber/drill.drl",
            "netlist/ipc356.ipc",
            "assembly/CPL.csv",
            "assembly/BOM.csv",
            "SUMMARY.md",
            "kicad/board.kicad_pcb",
            "kicad/schematic.kicad_sch",
            "kicad/symbols.kicad_sym",
            "board_preview.svg",
            "drc_report.json",
            "MANIFEST_SHA256.txt",
        ] {
            assert!(
                names.iter().any(|n| n == need),
                "ZIP missing {need}; found {names:?}"
            );
        }

        // 4. Determinism: exporting the same document twice produces byte-for-byte identical ZIPs
        let zip_resp_1 = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({ "doc": doc_val, "version": "kicad8" })).unwrap(),
            &root,
        )
        .unwrap();
        let zip_resp_2 = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({ "doc": doc_val, "version": "kicad8" })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(zip_resp_1.code, 200);
        assert_eq!(zip_resp_2.code, 200);
        assert_eq!(
            zip_resp_1.body, zip_resp_2.body,
            "two exports of the same board must be byte-for-byte identical"
        );
    }

    #[test]
    fn pcb_io_blocks_export_on_drc_errors_until_explicit_override_and_excludes_easyeda() {
        let root = repo_root();
        let fx = deliberate_faulty_board_fixture().unwrap();
        let faulty = PcbDoc::from_legacy(&fx.board, &fx.placement, Some(&fx.routed)).unwrap();
        let faulty_val = serde_json::to_value(&faulty).unwrap();

        // 1. Without ignore_drc_errors, ZIP export returns 422 with requires_drc_override=true
        let blocked = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({ "doc": faulty_val })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(blocked.code, 422);
        let bv: Value = serde_json::from_slice(&blocked.body).unwrap();
        assert_eq!(bv["requires_drc_override"], true);
        assert_eq!(bv["requires_override_reason"], true);
        assert!(bv["error_count"].as_u64().unwrap() > 0);
        assert!(bv["drc_warning_tr"].as_str().unwrap().contains("DRC"));

        // 1b. ignore_drc_errors=true WITHOUT rationale is also blocked (UR.1 rationale gate)
        let no_reason = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({
                "doc": faulty_val,
                "ignore_drc_errors": true,
                "drc_override_reason": "   "
            }))
            .unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(no_reason.code, 422);
        let nr_v: Value = serde_json::from_slice(&no_reason.body).unwrap();
        assert_eq!(nr_v["missing_override_reason"], true);

        // 2. With ignore_drc_errors=true AND rationale, ZIP succeeds and stamps both SUMMARY.md & manifest
        let reason_txt = "Prototype bring-up coupon approved by engineering lead";
        let forced = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({
                "doc": faulty_val,
                "ignore_drc_errors": true,
                "drc_override_reason": reason_txt
            }))
            .unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(forced.code, 200);
        let mut archive = zip::ZipArchive::new(Cursor::new(forced.body)).expect("valid zip");
        let mut manifest_txt = String::new();
        archive
            .by_name("MANIFEST_SHA256.txt")
            .unwrap()
            .read_to_string(&mut manifest_txt)
            .unwrap();
        assert!(manifest_txt.contains("WARNING: EXPORTED WITH"));
        assert!(manifest_txt.contains(reason_txt));
        let mut summary_txt = String::new();
        archive
            .by_name("SUMMARY.md")
            .unwrap()
            .read_to_string(&mut summary_txt)
            .unwrap();
        assert!(summary_txt.contains("WARNING / UYARI"));
        assert!(summary_txt.contains(reason_txt));

        // 3. EasyEDA-tagged part is excluded from shared KiCad files in ZIP
        let mut ee_doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        let target_ref = ee_doc.parts[0].refdes.clone();
        ee_doc.parts[0]
            .extra
            .insert("provider".into(), json!("easyeda"));
        let ee_zip = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({ "doc": ee_doc })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(ee_zip.code, 200);
        let mut ee_arch = zip::ZipArchive::new(Cursor::new(ee_zip.body)).unwrap();
        let mut kicad_board = String::new();
        ee_arch
            .by_name("kicad/board.kicad_pcb")
            .unwrap()
            .read_to_string(&mut kicad_board)
            .unwrap();
        assert!(!kicad_board.contains(&format!("\"{target_ref}\"")));
        let mut ee_manifest = String::new();
        ee_arch
            .by_name("MANIFEST_SHA256.txt")
            .unwrap()
            .read_to_string(&mut ee_manifest)
            .unwrap();
        assert!(ee_manifest.contains("Excluded EasyEDA-sourced parts"));
    }

    #[test]
    fn pcb_io_deduplicates_zip_footprints_honors_drc_config_and_reports_truncation() {
        let root = repo_root();

        // 1. Two footprints whose sanitized stems collide ("Pkg:A/B" and "Pkg/A:B") must both
        //    appear in the ZIP under distinct filenames without error or overwriting.
        let mut doc = PcbDoc::new_empty("Collide Test", 30.0, 20.0, 2).unwrap();
        let make_fp = |name: &str| df_pcb::DocFootprint {
            name: name.to_string(),
            description: String::new(),
            tags: Vec::new(),
            pads: vec![df_pcb::DocPad {
                num: "1".into(),
                kind: df_pcb::PadKind::Smd,
                shape: df_pcb::PadShape::Rect,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                w: 0.8,
                h: 0.8,
                drill: None,
                roundrect_ratio: None,
                layers: vec!["F.Cu".into(), "F.Mask".into(), "F.Paste".into()],
                extra: std::collections::BTreeMap::new(),
            }],
            courtyard: Some(df_pcb::DocCourtyard {
                min_x: -1.0,
                min_y: -1.0,
                max_x: 1.0,
                max_y: 1.0,
                extra: std::collections::BTreeMap::new(),
            }),
            graphics: Vec::new(),
            extra: std::collections::BTreeMap::new(),
        };
        doc.footprints.insert("Pkg:A/B".into(), make_fp("Pkg:A/B"));
        doc.footprints.insert("Pkg/A:B".into(), make_fp("Pkg/A:B"));
        let zip_resp = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({ "doc": doc })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(
            zip_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&zip_resp.body)
        );
        let mut arch = zip::ZipArchive::new(Cursor::new(zip_resp.body)).expect("valid zip");
        let fp_entries: Vec<String> = (0..arch.len())
            .map(|i| arch.by_index(i).unwrap().name().to_string())
            .filter(|n| n.starts_with("kicad/footprints/") && n.ends_with(".kicad_mod"))
            .collect();
        assert_eq!(
            fp_entries.len(),
            2,
            "expected 2 distinct footprint entries, got {fp_entries:?}"
        );
        assert_ne!(fp_entries[0], fp_entries[1]);

        // 2. Custom strict drc_config must block /export and /export-zip consistently with /preflight
        let carrier = PcbDoc::from_tia_carrier(2, true).unwrap();
        let strict_cfg = json!({ "component_clearance_mm": 50.0 });
        let pre_strict = workbench_route(
            "POST",
            "/api/pcb-io/preflight",
            &serde_json::to_vec(&json!({ "doc": carrier, "drc_config": strict_cfg })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(pre_strict.code, 200);
        let pre_v: Value = serde_json::from_slice(&pre_strict.body).unwrap();
        assert_eq!(pre_v["has_drc_errors"], true);
        assert!(pre_v["drc"]["total_violations"].as_u64().unwrap() > 0);
        assert!(pre_v["drc"]["violations_truncated"].is_boolean());

        let exp_strict = workbench_route(
            "POST",
            "/api/pcb-io/export",
            &serde_json::to_vec(&json!({
                "format": "kicad_pcb",
                "doc": carrier,
                "drc_config": strict_cfg
            }))
            .unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(exp_strict.code, 422);
        let exp_sv: Value = serde_json::from_slice(&exp_strict.body).unwrap();
        assert_eq!(exp_sv["requires_drc_override"], true);

        let zip_strict = workbench_route(
            "POST",
            "/api/pcb-io/export-zip",
            &serde_json::to_vec(&json!({ "doc": carrier, "drc_config": strict_cfg })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(zip_strict.code, 422);
        let zip_sv: Value = serde_json::from_slice(&zip_strict.body).unwrap();
        assert_eq!(zip_sv["requires_drc_override"], true);

        // 3. handle_export must only report easyeda_excluded when the exported output actually
        //    stripped EasyEDA parts (KiCad formats), not for cpl_csv / bom_csv / gerber.
        let mut ee_doc = carrier.clone();
        ee_doc.parts[0]
            .extra
            .insert("provider".into(), json!("easyeda"));
        let bom_resp = workbench_route(
            "POST",
            "/api/pcb-io/export",
            &serde_json::to_vec(&json!({ "format": "bom_csv", "doc": ee_doc })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(bom_resp.code, 200);
        let bom_v: Value = serde_json::from_slice(&bom_resp.body).unwrap();
        assert_eq!(bom_v["easyeda_excluded"].as_array().unwrap().len(), 0);

        let kpcb_resp = workbench_route(
            "POST",
            "/api/pcb-io/export",
            &serde_json::to_vec(&json!({ "format": "kicad_pcb", "doc": ee_doc })).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(kpcb_resp.code, 200);
        let kpcb_v: Value = serde_json::from_slice(&kpcb_resp.body).unwrap();
        assert_eq!(kpcb_v["easyeda_excluded"].as_array().unwrap().len(), 1);
    }

    fn post(path: &str, body: Value) -> crate::ApiResponse {
        workbench_route(
            "POST",
            path,
            &serde_json::to_vec(&body).unwrap(),
            &repo_root(),
        )
        .unwrap()
    }

    fn post_json(path: &str, body: Value) -> Value {
        let r = post(path, body);
        assert_eq!(r.code, 200, "{}", String::from_utf8_lossy(&r.body));
        serde_json::from_slice(&r.body).unwrap()
    }

    fn zip_text(body: Vec<u8>, name: &str) -> String {
        let mut arch = zip::ZipArchive::new(Cursor::new(body)).unwrap();
        let mut out = String::new();
        arch.by_name(name)
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn relaxed_drc_config_is_disclosed_in_response_and_manifest() {
        // A removed track leaves an open net: an error by default, hidden by `exclude_nets`.
        let mut doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        let net = doc.tracks[0].net.clone();
        doc.tracks.retain(|t| t.net != net);
        doc.vias.retain(|v| v.net != net);
        let relaxed = json!({ "exclude_nets": [net] });

        let blocked = post(
            "/api/pcb-io/export",
            json!({ "format": "gerber", "doc": doc }),
        );
        assert_eq!(blocked.code, 422);
        let bv: Value = serde_json::from_slice(&blocked.body).unwrap();
        assert_eq!(bv["drc_config"]["custom"], false);

        for path in ["/api/pcb-io/export", "/api/pcb-io/preflight"] {
            let mut body = json!({ "doc": doc, "drc_config": relaxed });
            if path.ends_with("export") {
                body["format"] = json!("gerber");
            }
            let v = post_json(path, body);
            let cfg = &v["drc_config"];
            assert_eq!(cfg["custom"], true, "{path}");
            assert_eq!(cfg["changed"], json!(["exclude_nets"]));
            assert_eq!(cfg["values"]["exclude_nets"], relaxed["exclude_nets"]);
            assert!(cfg["default_rules_error_count"].as_u64().unwrap() > 0);
        }

        let zip = post(
            "/api/pcb-io/export-zip",
            json!({ "doc": doc, "drc_config": relaxed }),
        );
        assert_eq!(zip.code, 200);
        let manifest = zip_text(zip.body, "MANIFEST_SHA256.txt");
        assert!(
            manifest.contains("DRC RAN WITH CUSTOM RULES (changed: exclude_nets)")
                && manifest.contains("\"component_clearance_mm\":"),
            "{manifest}"
        );

        let clean = PcbDoc::from_tia_carrier(2, true).unwrap();
        let zip = post("/api/pcb-io/export-zip", json!({ "doc": clean }));
        let manifest = zip_text(zip.body, "MANIFEST_SHA256.txt");
        assert!(!manifest.contains("CUSTOM RULES") && manifest.contains("DRC rules: {"));
    }

    #[test]
    fn easyeda_stripped_kicad_board_reports_its_own_drc() {
        let mut doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        let clean = post_json(
            "/api/pcb-io/export",
            json!({ "format": "kicad_pcb", "doc": doc }),
        );
        assert!(clean["shared_board_drc"].is_null());

        doc.parts[0]
            .extra
            .insert("provider".into(), json!("easyeda"));
        let refdes = doc.parts[0].refdes.clone();
        let (stripped, _) = strip_easyeda_content_for_share(&doc);
        let want = stripped.run_drc(&DrcConfig::default()).unwrap().summary;

        let v = post_json(
            "/api/pcb-io/export",
            json!({ "format": "kicad_pcb", "doc": doc }),
        );
        let shared = &v["shared_board_drc"];
        assert_eq!(shared["error_count"], json!(want.error_count));
        assert_eq!(shared["warning_count"], json!(want.warning_count));
        assert_eq!(shared["excluded_parts"], json!([refdes]));
        assert!(shared["notice_tr"].as_str().unwrap().contains(&refdes));

        let zip = post("/api/pcb-io/export-zip", json!({ "doc": doc }));
        assert_eq!(zip.code, 200);
        let manifest = zip_text(zip.body.clone(), "MANIFEST_SHA256.txt");
        assert!(
            manifest.contains("the main DRC result does not describe it"),
            "{manifest}"
        );
        let report: Value =
            serde_json::from_str(&zip_text(zip.body, "kicad/board_drc_report.json")).unwrap();
        assert_eq!(report["error_count"], json!(want.error_count));
    }

    #[test]
    fn manifest_lists_missing_fab_elements_and_excluded_parts() {
        let mut doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        doc.parts[0]
            .extra
            .insert("kicad_attr".into(), json!(["smd", "dnp"]));
        let refdes = doc.parts[0].refdes.clone();
        doc.texts.push(df_pcb::DocText {
            id: "txt-dz".into(),
            text: "REV A\nforged line".into(),
            layer: "F.SilkS".into(),
            x: 5.0,
            y: 5.0,
            size: 1.0,
            thickness: 0.15,
            rot: 0.0,
            extra: Default::default(),
        });
        let pre = post_json("/api/pcb-io/preflight", json!({ "doc": doc }));
        assert_eq!(pre["bom_excluded"], json!([refdes]));
        assert_eq!(pre["cpl_excluded"], json!([refdes]));
        assert!(pre["fab_unsupported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["tag"] == "text" && u["context"] == "F.SilkS"));

        let zip = post("/api/pcb-io/export-zip", json!({ "doc": doc }));
        assert_eq!(zip.code, 200);
        let manifest = zip_text(zip.body, "MANIFEST_SHA256.txt");
        assert!(manifest.contains("NOT IN FABRICATION FILES: text on F.SilkS (x1)"));
        assert!(!manifest.lines().any(|l| l.starts_with("forged line")));
        assert!(manifest.contains(&format!(
            "Left out of BOM.csv by KiCad attributes: {refdes}"
        )));
    }

    #[test]
    fn document_drc_waivers_with_rationale_allow_zip_and_appear_in_summary() {
        let mut doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        // Inject a narrow-track DRC error
        doc.tracks[0].width = 0.05;
        let blocked = post("/api/pcb-io/export-zip", json!({ "doc": doc }));
        assert_eq!(blocked.code, 422);

        // Waive all active DRC errors inside the document with an explicit engineering rationale
        let audit = doc.run_audit(&DrcConfig::default()).unwrap();
        let reason = "Narrow feed-in stub verified for 25 mA prototype bench test";
        for (idx, (v, meta)) in audit
            .drc
            .violations
            .iter()
            .zip(audit.drc_meta.iter())
            .enumerate()
        {
            if v.severity == df_pcb::DrcSeverity::Error {
                doc.drc_waivers.push(df_pcb::DocDrcWaiver {
                    id: format!("w-{idx}"),
                    fingerprint: meta.fingerprint.clone(),
                    code: v.code.clone(),
                    reason: reason.to_string(),
                    note: String::new(),
                    extra: Default::default(),
                });
            }
        }

        let allowed = post("/api/pcb-io/export-zip", json!({ "doc": doc }));
        assert_eq!(
            allowed.code,
            200,
            "{}",
            String::from_utf8_lossy(&allowed.body)
        );
        let summary_md = zip_text(allowed.body.clone(), "SUMMARY.md");
        assert!(
            summary_md.contains(reason) && summary_md.contains("Document DRC Waivers"),
            "{summary_md}"
        );

        // Single IPC-D-356 export also works through /api/pcb-io/export
        let ipc_v = post_json(
            "/api/pcb-io/export",
            json!({ "format": "ipc356", "doc": doc }),
        );
        let ipc_txt = ipc_v["content"].as_str().unwrap();
        assert!(ipc_txt.contains("P  UNITS CUST 1") && ipc_txt.trim_end().ends_with("999"));
    }
}
