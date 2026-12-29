//! Re-solve-verified engineering recommendations for DC drop, board thermal, and power tree.
//!
//! Every recommendation returned in [`AdviceResult::recommendations`] has been concretely applied
//! to a cloned [`PcbDoc`] or [`PowerTreeConfig`], validated (plus DRC-checked when enabled),
//! re-solved with the exact same physics solver and grid pitch as the baseline, verified for
//! current/energy conservation, and confirmed to strictly improve the target metric. Candidates
//! that fail validation, introduce a new DRC error or worsen an existing one, fail conservation,
//! or do not strictly improve the metric are discarded and never shown.
//!
//! Baseline and candidates start from the same copper pours: zones are refilled with
//! [`ZoneFillConfig::default`] before the baseline solve, so an empty or stale stored fill cannot
//! show up as an improvement of the tested action. DRC errors are compared one by one (rule, nets,
//! part, layer, position), not by their total count.

use super::dc::{
    check_range, localize_source_tag, missing, same_net, simulate_dc, text, DcConfig, DcResult,
    Range, Text,
};
use super::power_tree::{simulate_power_tree, PowerTreeConfig, PowerTreeResult, RegulatorKind};
use super::thermal::{simulate_thermal, ThermalConfig, ThermalResult};
use crate::board::{LayerKind, COPPER_MM_PER_OZ};
use crate::doc::{
    outline_segments_to_ccw_polygon, DocStackup, DocThermal, DocTrack, DocVia, DocZone, PcbDoc,
};
use crate::doc_drc::violation_fingerprint_drc;
use crate::drc::{DrcConfig, DrcReport, DrcSeverity, DrcViolationKind};
use crate::model::is_ground;
use crate::zone::{extract_world_pads, polygon_bbox, ZoneFillConfig};
use df_core::{DfError, ErrorKind};
use df_schema::pcb::{point_in_polygon, point_to_segment_dist};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const ADVICE_SIM_SCHEMA: &str = "detforge.pcb-sim-advice/v1";
pub const MAX_ADVICE_CANDIDATES: usize = 24;
const DEFAULT_MAX_CANDIDATES: usize = 12;

const DC_CURRENT_BAL_TOL: f64 = 1.0e-6;
const DC_POWER_BAL_TOL: f64 = 1.0e-5;
const THERMAL_ENERGY_BAL_TOL: f64 = 1.0e-5;
const POWER_TREE_BAL_TOL: f64 = 1.0e-9;

const MIN_REL_IMPROVEMENT: f64 = 1.0e-3;
const MIN_DROP_IMPROVEMENT_MV: f64 = 1.0e-6;
const MIN_TEMP_IMPROVEMENT_C: f64 = 1.0e-4;
const MIN_LOSS_IMPROVEMENT_W: f64 = 1.0e-6;
const TWO_OZ_COPPER_MM: f64 = 2.0 * COPPER_MM_PER_OZ;

/// User-sourced switching Buck parameters for testing LDO-to-Buck replacement.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReplacementBuckSpec {
    /// Conversion efficiency `(0, 1]` from datasheet or measurement.
    pub efficiency: Option<Range>,
    /// Dropout voltage `[V]` (`>= 0`).
    pub dropout_v: Option<Range>,
    /// Quiescent current `[A]` (`>= 0`).
    pub quiescent_current_a: Option<Range>,
    /// Mandatory citation / origin for the replacement Buck parameters.
    pub source: String,
}

/// DC voltage-drop recommendation settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DcAdviceConfig {
    pub dc: DcConfig,
    /// Optional explicit target track widths `[mm]` to test; when empty, discrete step-ups from
    /// the net's current minimum track width are tested.
    pub candidate_trace_widths_mm: Vec<f64>,
    /// Test placing a parallel via beside the highest-loss via on this net (default `true`).
    pub try_parallel_vias: Option<bool>,
    /// Test upgrading the net's copper layers to 2 oz (`0.070 mm`) (default `true`).
    pub try_copper_thickness: Option<bool>,
}

/// Board thermal recommendation settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ThermalAdviceConfig {
    pub thermal: ThermalConfig,
    /// Test placing a thermal via array under the hottest powered part when `via_plating_mm` is
    /// provided (default `true`).
    pub try_thermal_vias: Option<bool>,
    /// Test adding a filled copper pour on the lowest-coverage copper layer (default `true`).
    pub try_copper_pour: Option<bool>,
    /// Test upgrading outer copper layers to 2 oz (`0.070 mm`) (default `true`).
    pub try_copper_thickness: Option<bool>,
}

/// Power-tree recommendation settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PowerTreeAdviceConfig {
    pub power_tree: PowerTreeConfig,
    /// Optional user-sourced switching Buck parameters for testing LDO replacement.
    pub replacement_buck: Option<ReplacementBuckSpec>,
}

/// Configuration for [`simulate_advice`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AdviceConfig {
    pub dc: Option<DcAdviceConfig>,
    pub thermal: Option<ThermalAdviceConfig>,
    pub power_tree: Option<PowerTreeAdviceConfig>,
    /// Reject board candidates that add a DRC error or worsen an existing one, compared error by
    /// error with the baseline (default `true`).
    pub check_drc: Option<bool>,
    /// Maximum total candidate re-solves (`1..=24`, default `12`).
    pub max_candidates: Option<usize>,
}

/// Request body of `POST /api/pcb/sim/advice`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AdviceRequest {
    /// Required when `config.dc` or `config.thermal` is enabled.
    pub doc: Option<PcbDoc>,
    pub config: AdviceConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdviceDomain {
    Dc,
    Thermal,
    PowerTree,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdviceAction {
    WidenTracks {
        net: String,
        from_min_width_mm: f64,
        to_width_mm: f64,
        tracks_modified: usize,
    },
    AddParallelVias {
        net: String,
        near_via_id: String,
        added_vias: usize,
        positions_mm: Vec<[f64; 2]>,
    },
    IncreaseCopperThickness {
        layers: Vec<String>,
        from_mm: f64,
        to_mm: f64,
    },
    AddThermalVias {
        refdes: String,
        added_vias: usize,
        drill_mm: f64,
        dia_mm: f64,
    },
    AddCopperPour {
        layer: String,
        net: String,
    },
    ReplaceLdoWithBuck {
        regulator_id: String,
        source: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricChange {
    pub key: &'static str,
    pub unit: &'static str,
    pub before: [f64; 2],
    pub after: [f64; 2],
    /// `after - before` at `[min, max]`.
    pub delta: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AdviceItem {
    pub id: String,
    pub domain: AdviceDomain,
    pub verified: bool,
    pub action: AdviceAction,
    pub summary: Text,
    /// Scope qualifier when the recommendation evaluates only one aspect (for example, loss only
    /// on a rail that feeds a SiPM or preamplifier).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_note: Option<Text>,
    /// Per-recommendation engineering caveats and unmodelled effects (`ÖLÇÜLMEDİ` / `NOT MEASURED`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Text>,
    pub primary_metric: MetricChange,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secondary_metrics: Vec<MetricChange>,
    pub conservation_rel: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drc_errors_before: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drc_errors_after: Option<usize>,
    /// Document changes of a board action; `None` for [`AdviceDomain::PowerTree`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<BoardPatch>,
}

/// What turns the submitted document into the one that was re-solved. Items replace the item with
/// the same `id`, or are added when there is none; no action removes an item.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BoardPatch {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<DocTrack>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vias: Vec<DocVia>,
    /// Every zone, with the fill that was solved: the stored fills of the submitted document may
    /// differ from it even where the action left the zone alone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<DocZone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stackup: Option<DocStackup>,
}

impl BoardPatch {
    fn between(base: &PcbDoc, cand: &PcbDoc) -> Self {
        let tracks: BTreeMap<&str, &DocTrack> =
            base.tracks.iter().map(|t| (t.id.as_str(), t)).collect();
        let vias: BTreeMap<&str, &DocVia> = base.vias.iter().map(|v| (v.id.as_str(), v)).collect();
        Self {
            tracks: cand
                .tracks
                .iter()
                .filter(|t| tracks.get(t.id.as_str()) != Some(t))
                .cloned()
                .collect(),
            vias: cand
                .vias
                .iter()
                .filter(|v| vias.get(v.id.as_str()) != Some(v))
                .cloned()
                .collect(),
            zones: cand.zones.clone(),
            stackup: (cand.board.stackup != base.board.stackup).then(|| cand.board.stackup.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AdviceAssumption {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Range>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub unit: &'static str,
    pub note: Text,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AdviceBaseline {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dc_max_drop_mv: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dc_copper_power_w: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thermal_max_temp_c: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_total_loss_w: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drc_errors: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AdviceResult {
    pub schema: &'static str,
    pub validation: Text,
    pub assumptions: Vec<AdviceAssumption>,
    pub warnings: Vec<Text>,
    pub baseline: AdviceBaseline,
    pub candidates_tested: usize,
    pub candidates_rejected: usize,
    pub recommendations: Vec<AdviceItem>,
}

struct EvalBudget {
    limit: usize,
    tested: usize,
    rejected: usize,
    check_drc: bool,
    base_drc_errors: Option<usize>,
    base_drc: DrcErrorSet,
}

impl EvalBudget {
    fn take_slot(&mut self) -> bool {
        if self.tested >= self.limit {
            return false;
        }
        self.tested += 1;
        true
    }
}

fn metric_change(
    key: &'static str,
    unit: &'static str,
    before: [f64; 2],
    after: [f64; 2],
) -> MetricChange {
    MetricChange {
        key,
        unit,
        before,
        after,
        delta: [after[0] - before[0], after[1] - before[1]],
    }
}

fn fmt_span(v: [f64; 2], decimals: usize) -> String {
    let lo = v[0];
    let hi = v[1];
    if (hi - lo).abs() <= 1.0e-9 {
        format!("{hi:.decimals$}")
    } else {
        format!("{lo:.decimals$}–{hi:.decimals$}")
    }
}

fn collect_doc_ids(doc: &PcbDoc) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for c in &doc.board.cutouts {
        ids.insert(c.id.clone());
    }
    for n in &doc.nets {
        ids.insert(n.id.clone());
    }
    for p in &doc.parts {
        ids.insert(p.id.clone());
    }
    for t in &doc.tracks {
        ids.insert(t.id.clone());
    }
    for v in &doc.vias {
        ids.insert(v.id.clone());
    }
    for z in &doc.zones {
        ids.insert(z.id.clone());
    }
    for tx in &doc.texts {
        ids.insert(tx.id.clone());
    }
    for d in &doc.dims {
        ids.insert(d.id.clone());
    }
    for w in &doc.drc_waivers {
        ids.insert(w.id.clone());
    }
    ids
}

fn next_unique_id(ids: &mut BTreeSet<String>, prefix: &str) -> String {
    let mut k = 1usize;
    loop {
        let cand = format!("{prefix}-{k}");
        if ids.insert(cand.clone()) {
            return cand;
        }
        k += 1;
    }
}

fn prefix_errors(prefix: &str, errs: Vec<DfError>) -> Vec<DfError> {
    errs.into_iter()
        .map(|mut e| {
            e.path = e.path.map(|p| match p.strip_prefix("config.") {
                Some(rest) => format!("{prefix}.{rest}"),
                None => format!("{prefix}.{p}"),
            });
            e
        })
        .collect()
}

/// Deficits closer than this are equal; the difference is rounding.
const DRC_DEFICIT_TOL: f64 = 1.0e-6;

/// DRC errors keyed by identity; each entry lists rule deficits (`|actual - required|`), largest
/// first.
type DrcErrorSet = BTreeMap<String, Vec<f64>>;

fn drc_error_set(rep: &DrcReport) -> DrcErrorSet {
    let mut set = DrcErrorSet::new();
    for v in &rep.violations {
        if v.severity != DrcSeverity::Error {
            continue;
        }
        let key = match v.kind {
            // At most one per net. Its position is the shortest remaining break, which moves when
            // copper is added, and an unrouted net becomes an open one; the deficit is the number
            // of missing connections in both cases.
            DrcViolationKind::OpenCircuit | DrcViolationKind::UnconnectedNet => {
                format!("connectivity|{}", v.net.trim().to_ascii_lowercase())
            }
            _ => violation_fingerprint_drc(v),
        };
        set.entry(key)
            .or_default()
            .push((v.actual_value - v.required_value).abs());
    }
    for deficits in set.values_mut() {
        deficits.sort_by(|a, b| b.total_cmp(a));
    }
    set
}

/// True when `cand` has an error that `base` lacks, or a larger deficit of a shared one.
fn adds_or_worsens_drc(base: &DrcErrorSet, cand: &DrcErrorSet) -> bool {
    cand.iter().any(|(key, after)| {
        let before = base.get(key).map_or(&[][..], Vec::as_slice);
        after.len() > before.len()
            || after
                .iter()
                .zip(before)
                .any(|(a, b)| *a > *b + DRC_DEFICIT_TOL)
    })
}

fn refill_all_zones(doc: &mut PcbDoc) -> Result<(), Vec<DfError>> {
    if doc.zones.is_empty() {
        return Ok(());
    }
    for z in &mut doc.zones {
        z.fill = None;
    }
    doc.fill_zones(&ZoneFillConfig::default()).map(|_| ())
}

/// `cand` starts as a clone of the baseline and so already carries its fills; `refill_zones` is
/// only needed when the action changes copper geometry.
fn prepare_board_candidate(
    cand: &mut PcbDoc,
    refill_zones: bool,
    budget: &EvalBudget,
) -> Option<Option<usize>> {
    if refill_zones {
        refill_all_zones(cand).ok()?;
    }
    cand.validate().ok()?;
    if budget.check_drc {
        let rep = cand.run_drc(&DrcConfig::default()).ok()?;
        if adds_or_worsens_drc(&budget.base_drc, &drc_error_set(&rep)) {
            return None;
        }
        Some(Some(rep.summary.error_count))
    } else {
        Some(None)
    }
}

fn abs_span(v: [f64; 2]) -> [f64; 2] {
    if v[0] >= 0.0 {
        v
    } else if v[1] <= 0.0 {
        [-v[1], -v[0]]
    } else {
        [0.0, v[0].abs().max(v[1].abs())]
    }
}

fn dc_max_drop_mv(r: &DcResult) -> [f64; 2] {
    let mut lo = 0.0_f64;
    let mut hi = 0.0_f64;
    for l in &r.loads {
        let a = abs_span(l.drop_mv);
        lo = lo.max(a[0]);
        hi = hi.max(a[1]);
    }
    [lo, hi]
}

fn dc_conservation_rel(r: &DcResult) -> Option<f64> {
    let mut max_rel = 0.0_f64;
    for c in &r.cases {
        if !c.current_balance_rel.is_finite()
            || !c.power_balance_rel.is_finite()
            || c.current_balance_rel > DC_CURRENT_BAL_TOL
            || c.power_balance_rel > DC_POWER_BAL_TOL
        {
            return None;
        }
        max_rel = max_rel.max(c.current_balance_rel).max(c.power_balance_rel);
    }
    Some(max_rel)
}

fn thermal_conservation_rel(r: &ThermalResult) -> Option<f64> {
    let mut max_rel = 0.0_f64;
    for c in &r.cases {
        if !c.energy.balance_rel.is_finite() || c.energy.balance_rel > THERMAL_ENERGY_BAL_TOL {
            return None;
        }
        max_rel = max_rel.max(c.energy.balance_rel);
        for dn in &c.dc_nets {
            if !dn.current_balance_rel.is_finite()
                || !dn.power_balance_rel.is_finite()
                || dn.current_balance_rel > DC_CURRENT_BAL_TOL
                || dn.power_balance_rel > DC_POWER_BAL_TOL
            {
                return None;
            }
            max_rel = max_rel
                .max(dn.current_balance_rel)
                .max(dn.power_balance_rel);
        }
    }
    Some(max_rel)
}

fn power_tree_conservation_rel(r: &PowerTreeResult) -> Option<f64> {
    let mut max_rel = 0.0_f64;
    for c in &r.cases {
        if !c.current_balance_rel.is_finite()
            || !c.power_balance_rel.is_finite()
            || c.current_balance_rel > POWER_TREE_BAL_TOL
            || c.power_balance_rel > POWER_TREE_BAL_TOL
        {
            return None;
        }
        max_rel = max_rel.max(c.current_balance_rel).max(c.power_balance_rel);
    }
    for b in &r.batteries {
        if !b.max_power_balance_rel.is_finite() || b.max_power_balance_rel > POWER_TREE_BAL_TOL {
            return None;
        }
        max_rel = max_rel.max(b.max_power_balance_rel);
    }
    Some(max_rel)
}

fn strictly_reduced(before: [f64; 2], after: [f64; 2], min_abs: f64, ref_scale: f64) -> bool {
    let imp = before[1] - after[1];
    let rel = imp / ref_scale.max(1.0e-12);
    imp >= min_abs && rel >= MIN_REL_IMPROVEMENT && after[0] <= before[0] + min_abs
}

fn candidate_dc_widths(doc: &PcbDoc, dc_adv: &DcAdviceConfig, min_w: f64) -> Vec<f64> {
    let max_allowed = doc.rules.max_trace_width_mm.unwrap_or(5.0).min(50.0);
    let mut widths: Vec<f64> = if !dc_adv.candidate_trace_widths_mm.is_empty() {
        dc_adv
            .candidate_trace_widths_mm
            .iter()
            .copied()
            .filter(|&w| w > min_w + 1.0e-6)
            .collect()
    } else {
        [1.5_f64, 2.0_f64, 3.0_f64]
            .into_iter()
            .map(|m| ((min_w * m) * 20.0).round() / 20.0)
            .filter(|&w| w > min_w + 1.0e-6 && w <= max_allowed + 1.0e-9)
            .collect()
    };
    widths.sort_by(f64::total_cmp);
    widths.dedup_by(|a, b| (*a - *b).abs() <= 1.0e-6);
    widths
}

fn evaluate_dc_advice(
    doc: &PcbDoc,
    dc_adv: &DcAdviceConfig,
    base: &DcResult,
    budget: &mut EvalBudget,
    out: &mut Vec<AdviceItem>,
) {
    let base_drop = dc_max_drop_mv(base);
    if base_drop[1] <= MIN_DROP_IMPROVEMENT_MV {
        return;
    }

    let mut cand_cfg = dc_adv.dc.clone();
    cand_cfg.map_cells = None;
    if cand_cfg.grid_pitch_mm.is_none() && (0.001..=5.0).contains(&base.mesh.pitch_mm) {
        cand_cfg.grid_pitch_mm = Some(base.mesh.pitch_mm);
    }

    // 1. Widen tracks on the target net
    let net_min_w = doc
        .tracks
        .iter()
        .filter(|t| same_net(&t.net, &dc_adv.dc.net))
        .map(|t| t.width)
        .fold(f64::INFINITY, f64::min);

    if net_min_w.is_finite() {
        for (idx, target_w) in candidate_dc_widths(doc, dc_adv, net_min_w)
            .into_iter()
            .enumerate()
        {
            if !budget.take_slot() {
                return;
            }
            let mut cand = doc.clone();
            let mut modified = 0usize;
            for t in &mut cand.tracks {
                if same_net(&t.net, &dc_adv.dc.net) && t.width + 1.0e-6 < target_w {
                    t.width = target_w;
                    modified += 1;
                }
            }
            if modified == 0 {
                budget.rejected += 1;
                continue;
            }
            let Some(drc_after) = prepare_board_candidate(&mut cand, true, budget) else {
                budget.rejected += 1;
                continue;
            };
            let Ok(res) = simulate_dc(&cand, &cand_cfg) else {
                budget.rejected += 1;
                continue;
            };
            let Some(cons_rel) = dc_conservation_rel(&res) else {
                budget.rejected += 1;
                continue;
            };
            let after_drop = dc_max_drop_mv(&res);
            if !strictly_reduced(base_drop, after_drop, MIN_DROP_IMPROVEMENT_MV, base_drop[1]) {
                budget.rejected += 1;
                continue;
            }
            let b_str = fmt_span(base_drop, 2);
            let a_str = fmt_span(after_drop, 2);
            out.push(AdviceItem {
                id: format!("dc-widen-{}", idx + 1),
                domain: AdviceDomain::Dc,
                verified: true,
                action: AdviceAction::WidenTracks {
                    net: base.net.clone(),
                    from_min_width_mm: net_min_w,
                    to_width_mm: target_w,
                    tracks_modified: modified,
                },
                summary: text(
                    format!(
                        "{} izlerini {target_w:.2} mm yap: düşüm {b_str} -> {a_str} mV",
                        base.net
                    ),
                    format!(
                        "Widen {} tracks to {target_w:.2} mm: drop {b_str} -> {a_str} mV",
                        base.net
                    ),
                ),
                scope_note: None,
                warnings: Vec::new(),
                primary_metric: metric_change("max_drop_mv", "mV", base_drop, after_drop),
                secondary_metrics: vec![metric_change(
                    "copper_power_w",
                    "W",
                    base.copper_power_w,
                    res.copper_power_w,
                )],
                conservation_rel: cons_rel,
                drc_errors_before: budget.base_drc_errors,
                drc_errors_after: drc_after,
                patch: Some(BoardPatch::between(doc, &cand)),
            });
        }
    }

    // 2. Add a parallel via beside the highest-loss via on this net
    if dc_adv.try_parallel_vias.unwrap_or(true) && dc_adv.dc.via_plating_mm.is_some() {
        let worst_via = base.cases.last().and_then(|c| {
            c.vias
                .iter()
                .filter(|v| v.power_w > 0.0)
                .max_by(|a, b| a.power_w.total_cmp(&b.power_w))
                .and_then(|bv| {
                    doc.vias
                        .iter()
                        .find(|dv| dv.id == bv.id && same_net(&dv.net, &dc_adv.dc.net))
                })
        });
        if let Some(orig) = worst_via {
            if budget.take_slot() {
                let outline = outline_segments_to_ccw_polygon(&doc.board.outline, 16).ok();
                let step = orig.dia + doc.rules.min_clearance_mm.max(0.15) + 0.05;
                let offsets = [[step, 0.0], [-step, 0.0], [0.0, step], [0.0, -step]];
                let mut accepted = false;
                for [dx, dy] in offsets {
                    let pos = [orig.x + dx, orig.y + dy];
                    if let Some(poly) = &outline {
                        if !point_in_polygon(pos, poly) {
                            continue;
                        }
                    }
                    let mut cand = doc.clone();
                    let mut ids = collect_doc_ids(&cand);
                    let via_id = next_unique_id(&mut ids, "adv-via");
                    cand.vias.push(DocVia {
                        id: via_id,
                        net: orig.net.clone(),
                        x: pos[0],
                        y: pos[1],
                        drill: orig.drill,
                        dia: orig.dia,
                        from: orig.from.clone(),
                        to: orig.to.clone(),
                        extra: BTreeMap::new(),
                    });
                    for layer in [&orig.from, &orig.to] {
                        let trk_id = next_unique_id(&mut ids, "adv-trk");
                        cand.tracks.push(DocTrack {
                            id: trk_id,
                            net: orig.net.clone(),
                            layer: layer.clone(),
                            width: orig.dia,
                            a: [orig.x, orig.y],
                            b: pos,
                            arc_mid: None,
                            extra: BTreeMap::new(),
                        });
                    }
                    let Some(drc_after) = prepare_board_candidate(&mut cand, true, budget) else {
                        continue;
                    };
                    let Ok(res) = simulate_dc(&cand, &cand_cfg) else {
                        continue;
                    };
                    let Some(cons_rel) = dc_conservation_rel(&res) else {
                        continue;
                    };
                    let after_drop = dc_max_drop_mv(&res);
                    if !strictly_reduced(
                        base_drop,
                        after_drop,
                        MIN_DROP_IMPROVEMENT_MV,
                        base_drop[1],
                    ) {
                        continue;
                    }
                    let b_str = fmt_span(base_drop, 2);
                    let a_str = fmt_span(after_drop, 2);
                    out.push(AdviceItem {
                        id: "dc-parallel-via-1".to_string(),
                        domain: AdviceDomain::Dc,
                        verified: true,
                        action: AdviceAction::AddParallelVias {
                            net: base.net.clone(),
                            near_via_id: orig.id.clone(),
                            added_vias: 1,
                            positions_mm: vec![pos],
                        },
                        summary: text(
                            format!(
                                "{} ağında {} yanına paralel via ekle: düşüm {b_str} -> {a_str} mV",
                                base.net, orig.id
                            ),
                            format!(
                                "Add parallel via next to {} on {}: drop {b_str} -> {a_str} mV",
                                orig.id, base.net
                            ),
                        ),
                        scope_note: None,
                        warnings: Vec::new(),
                        primary_metric: metric_change("max_drop_mv", "mV", base_drop, after_drop),
                        secondary_metrics: vec![metric_change(
                            "copper_power_w",
                            "W",
                            base.copper_power_w,
                            res.copper_power_w,
                        )],
                        conservation_rel: cons_rel,
                        drc_errors_before: budget.base_drc_errors,
                        drc_errors_after: drc_after,
                        patch: Some(BoardPatch::between(doc, &cand)),
                    });
                    accepted = true;
                    break;
                }
                if !accepted {
                    budget.rejected += 1;
                }
            }
        }
    }

    // 3. Upgrade copper thickness to 2 oz on the net's active layers
    if dc_adv.try_copper_thickness.unwrap_or(true) {
        let active_layers: BTreeSet<String> = base
            .cases
            .last()
            .into_iter()
            .flat_map(|c| c.layers.iter().map(|l| l.layer.clone()))
            .collect();
        let cu_names = doc.board.stackup.copper_layer_names();
        let mut from_mm = f64::INFINITY;
        let mut upgraded = Vec::new();
        let mut cand = doc.clone();
        let mut cu_idx = 0usize;
        for l in &mut cand.board.stackup.layers {
            if l.kind == LayerKind::Copper {
                let cname = cu_names.get(cu_idx).map(String::as_str).unwrap_or(&l.name);
                cu_idx += 1;
                if active_layers.contains(cname) && l.thickness_mm + 1.0e-6 < TWO_OZ_COPPER_MM {
                    from_mm = from_mm.min(l.thickness_mm);
                    l.thickness_mm = TWO_OZ_COPPER_MM;
                    upgraded.push(cname.to_string());
                }
            }
        }
        if !upgraded.is_empty() && budget.take_slot() {
            let mut ok = false;
            if let Some(drc_after) = prepare_board_candidate(&mut cand, false, budget) {
                if let Ok(res) = simulate_dc(&cand, &cand_cfg) {
                    if let Some(cons_rel) = dc_conservation_rel(&res) {
                        let after_drop = dc_max_drop_mv(&res);
                        if strictly_reduced(
                            base_drop,
                            after_drop,
                            MIN_DROP_IMPROVEMENT_MV,
                            base_drop[1],
                        ) {
                            let b_str = fmt_span(base_drop, 2);
                            let a_str = fmt_span(after_drop, 2);
                            out.push(AdviceItem {
                                id: "dc-copper-2oz".to_string(),
                                domain: AdviceDomain::Dc,
                                verified: true,
                                action: AdviceAction::IncreaseCopperThickness {
                                    layers: upgraded,
                                    from_mm,
                                    to_mm: TWO_OZ_COPPER_MM,
                                },
                                summary: text(
                                    format!(
                                        "{} bakır kalınlığını 2 oz ({TWO_OZ_COPPER_MM:.3} mm) yap: \
                                         düşüm {b_str} -> {a_str} mV",
                                        base.net
                                    ),
                                    format!(
                                        "Increase {} copper thickness to 2 oz \
                                         ({TWO_OZ_COPPER_MM:.3} mm): drop {b_str} -> {a_str} mV",
                                        base.net
                                    ),
                                ),
                                scope_note: None,
                                warnings: Vec::new(),
                                primary_metric: metric_change(
                                    "max_drop_mv",
                                    "mV",
                                    base_drop,
                                    after_drop,
                                ),
                                secondary_metrics: vec![metric_change(
                                    "copper_power_w",
                                    "W",
                                    base.copper_power_w,
                                    res.copper_power_w,
                                )],
                                conservation_rel: cons_rel,
                                drc_errors_before: budget.base_drc_errors,
                                drc_errors_after: drc_after,
                                patch: Some(BoardPatch::between(doc, &cand)),
                            });
                            ok = true;
                        }
                    }
                }
            }
            if !ok {
                budget.rejected += 1;
            }
        }
    }
}

fn thermal_ambient_ref(cfg: &ThermalConfig) -> f64 {
    cfg.ambient_c.map_or(0.0, |r| r.bounds()[1])
}

fn evaluate_thermal_advice(
    doc: &PcbDoc,
    th_adv: &ThermalAdviceConfig,
    base: &ThermalResult,
    budget: &mut EvalBudget,
    out: &mut Vec<AdviceItem>,
) {
    let amb_hi = thermal_ambient_ref(&th_adv.thermal);
    let base_max_t = base.max_temp_c;
    let base_rise = (base_max_t[1] - amb_hi).max(1.0);

    let mut cand_cfg = th_adv.thermal.clone();
    cand_cfg.map_cells = None;
    if cand_cfg.grid_pitch_mm.is_none() {
        let p = base.mesh.pitch_x_mm.min(base.mesh.pitch_y_mm);
        if (0.05..=10.0).contains(&p) {
            cand_cfg.grid_pitch_mm = Some(p);
        }
    }

    let cu_names = doc.board.stackup.copper_layer_names();

    // 1. Add thermal via array under the hottest powered part (only when via_plating_mm is given)
    if th_adv.try_thermal_vias.unwrap_or(true)
        && th_adv.thermal.via_plating_mm.is_some()
        && cu_names.len() >= 2
    {
        let hottest = base
            .parts
            .iter()
            .filter(|p| p.power_w[1] > 0.0)
            .max_by(|a, b| a.max_temp_c[1].total_cmp(&b.max_temp_c[1]));
        if let Some(hot_res) = hottest {
            if let Some(doc_part) = doc.parts.iter().find(|p| p.refdes == hot_res.refdes) {
                let drill = doc
                    .rules
                    .default_via_drill_mm
                    .max(doc.rules.min_via_drill_mm);
                let dia = doc
                    .rules
                    .default_via_dia_mm
                    .max(doc.rules.min_via_dia_mm)
                    .max(drill + 2.0 * doc.rules.min_annular_ring_mm);
                let clear = doc.rules.min_clearance_mm.max(0.15);
                let via_spacing = dia + clear + 0.2;
                let pad_min_dist = 0.5 * dia + clear + 0.05;
                let outline = outline_segments_to_ccw_polygon(&doc.board.outline, 16).ok();
                let world_pads = extract_world_pads(doc, &cu_names).unwrap_or_default();

                let half = 0.5 * via_spacing;
                let trial_pts = [
                    [doc_part.x - half, doc_part.y - half],
                    [doc_part.x + half, doc_part.y - half],
                    [doc_part.x - half, doc_part.y + half],
                    [doc_part.x + half, doc_part.y + half],
                    [doc_part.x, doc_part.y],
                ];
                let mut placed = Vec::new();
                for pt in trial_pts {
                    if let Some(poly) = &outline {
                        if !point_in_polygon(pt, poly) {
                            continue;
                        }
                    }
                    let clears_pads = world_pads
                        .iter()
                        .all(|p| p.signed_dist(pt[0], pt[1]) >= pad_min_dist);
                    if !clears_pads {
                        continue;
                    }
                    let clears_vias = doc.vias.iter().all(|v| {
                        (v.x - pt[0]).hypot(v.y - pt[1]) >= 0.5 * (v.dia + dia) + clear + 0.05
                    });
                    if !clears_vias {
                        continue;
                    }
                    let clears_tracks = doc.tracks.iter().all(|t| {
                        let min_d = 0.5 * (t.width + dia) + clear + 0.05;
                        point_to_segment_dist(pt, t.a, t.b) >= min_d
                    });
                    if !clears_tracks {
                        continue;
                    }
                    let clears_new = placed
                        .iter()
                        .all(|q: &[f64; 2]| (q[0] - pt[0]).hypot(q[1] - pt[1]) >= dia + clear);
                    if clears_new {
                        placed.push(pt);
                    }
                }

                if !placed.is_empty() && budget.take_slot() {
                    let mut cand = doc.clone();
                    let mut ids = collect_doc_ids(&cand);
                    let from = cu_names[0].clone();
                    let to = cu_names[cu_names.len() - 1].clone();
                    for &pt in &placed {
                        let id = next_unique_id(&mut ids, "adv-tvia");
                        cand.vias.push(DocVia {
                            id,
                            net: String::new(),
                            x: pt[0],
                            y: pt[1],
                            drill,
                            dia,
                            from: from.clone(),
                            to: to.clone(),
                            extra: BTreeMap::new(),
                        });
                    }
                    let mut ok = false;
                    if let Some(drc_after) = prepare_board_candidate(&mut cand, true, budget) {
                        if let Ok(res) = simulate_thermal(&cand, &cand_cfg) {
                            if let Some(cons_rel) = thermal_conservation_rel(&res) {
                                let after_part = res
                                    .parts
                                    .iter()
                                    .find(|p| p.refdes == hot_res.refdes)
                                    .map_or(res.max_temp_c, |p| p.max_temp_c);
                                let part_rise = (hot_res.max_temp_c[1] - amb_hi).max(1.0);
                                if strictly_reduced(
                                    hot_res.max_temp_c,
                                    after_part,
                                    MIN_TEMP_IMPROVEMENT_C,
                                    part_rise,
                                ) {
                                    let b_str = fmt_span(hot_res.max_temp_c, 2);
                                    let a_str = fmt_span(after_part, 2);
                                    let refdes = &hot_res.refdes;
                                    let n_vias = placed.len();
                                    out.push(AdviceItem {
                                        id: "thermal-vias-1".to_string(),
                                        domain: AdviceDomain::Thermal,
                                        verified: true,
                                        action: AdviceAction::AddThermalVias {
                                            refdes: hot_res.refdes.clone(),
                                            added_vias: n_vias,
                                            drill_mm: drill,
                                            dia_mm: dia,
                                        },
                                        summary: text(
                                            format!(
                                                "{refdes} altına {n_vias} ısıl via ekle: \
                                                 tepe sıcaklık {b_str} -> {a_str} °C"
                                            ),
                                            format!(
                                                "Add {n_vias} thermal vias under {refdes}: \
                                                 peak temperature {b_str} -> {a_str} degC"
                                            ),
                                        ),
                                        scope_note: None,
                                        warnings: Vec::new(),
                                        primary_metric: metric_change(
                                            "part_max_temp_c",
                                            "degC",
                                            hot_res.max_temp_c,
                                            after_part,
                                        ),
                                        secondary_metrics: vec![metric_change(
                                            "board_max_temp_c",
                                            "degC",
                                            base_max_t,
                                            res.max_temp_c,
                                        )],
                                        conservation_rel: cons_rel,
                                        drc_errors_before: budget.base_drc_errors,
                                        drc_errors_after: drc_after,
                                        patch: Some(BoardPatch::between(doc, &cand)),
                                    });
                                    ok = true;
                                }
                            }
                        }
                    }
                    if !ok {
                        budget.rejected += 1;
                    }
                }
            }
        }
    }

    // 2. Add a copper pour on the lowest-coverage copper layer (< 50% coverage)
    if th_adv.try_copper_pour.unwrap_or(true) {
        let low_layer = base.cases.last().and_then(|c| {
            c.layers
                .iter()
                .filter(|l| l.copper_coverage_frac < 0.5)
                .min_by(|a, b| a.copper_coverage_frac.total_cmp(&b.copper_coverage_frac))
                .map(|l| l.layer.clone())
        });
        if let Some(layer_name) = low_layer {
            if let Ok(outline) = outline_segments_to_ccw_polygon(&doc.board.outline, 16) {
                if let Some([x0, y0, x1, y1]) = polygon_bbox(&outline) {
                    let inset = doc.rules.edge_clearance_mm.max(0.3) + 0.5;
                    if x1 - x0 > 2.0 * inset + 1.0
                        && y1 - y0 > 2.0 * inset + 1.0
                        && budget.take_slot()
                    {
                        let pour_net = doc
                            .nets
                            .iter()
                            .find(|n| is_ground(&n.name))
                            .map(|n| n.name.clone())
                            .unwrap_or_default();
                        let mut cand = doc.clone();
                        let mut ids = collect_doc_ids(&cand);
                        let zid = next_unique_id(&mut ids, "adv-pour");
                        cand.zones.push(DocZone {
                            id: zid,
                            net: pour_net.clone(),
                            layer: layer_name.clone(),
                            poly: vec![
                                [x0 + inset, y0 + inset],
                                [x1 - inset, y0 + inset],
                                [x1 - inset, y1 - inset],
                                [x0 + inset, y1 - inset],
                            ],
                            clearance: doc.rules.min_clearance_mm.max(0.25),
                            min_width: 0.25,
                            thermal: DocThermal::default(),
                            priority: 0,
                            fill: None,
                            extra: BTreeMap::new(),
                        });
                        let mut ok = false;
                        if let Some(drc_after) = prepare_board_candidate(&mut cand, true, budget) {
                            if let Ok(res) = simulate_thermal(&cand, &cand_cfg) {
                                if let Some(cons_rel) = thermal_conservation_rel(&res) {
                                    if strictly_reduced(
                                        base_max_t,
                                        res.max_temp_c,
                                        MIN_TEMP_IMPROVEMENT_C,
                                        base_rise,
                                    ) {
                                        let b_str = fmt_span(base_max_t, 2);
                                        let a_str = fmt_span(res.max_temp_c, 2);
                                        out.push(AdviceItem {
                                            id: "thermal-copper-pour-1".to_string(),
                                            domain: AdviceDomain::Thermal,
                                            verified: true,
                                            action: AdviceAction::AddCopperPour {
                                                layer: layer_name.clone(),
                                                net: pour_net,
                                            },
                                            summary: text(
                                                format!(
                                                    "{layer_name} katmanına bakır dolgu ekle: \
                                                     en yüksek sıcaklık {b_str} -> {a_str} °C"
                                                ),
                                                format!(
                                                    "Add copper pour on {layer_name}: \
                                                     max temperature {b_str} -> {a_str} degC"
                                                ),
                                            ),
                                            scope_note: None,
                                            warnings: Vec::new(),
                                            primary_metric: metric_change(
                                                "board_max_temp_c",
                                                "degC",
                                                base_max_t,
                                                res.max_temp_c,
                                            ),
                                            secondary_metrics: Vec::new(),
                                            conservation_rel: cons_rel,
                                            drc_errors_before: budget.base_drc_errors,
                                            drc_errors_after: drc_after,
                                            patch: Some(BoardPatch::between(doc, &cand)),
                                        });
                                        ok = true;
                                    }
                                }
                            }
                        }
                        if !ok {
                            budget.rejected += 1;
                        }
                    }
                }
            }
        }
    }

    // 3. Upgrade outer copper layers to 2 oz
    if th_adv.try_copper_thickness.unwrap_or(true) {
        let mut from_mm = f64::INFINITY;
        let mut upgraded = Vec::new();
        let mut cand = doc.clone();
        for l in &mut cand.board.stackup.layers {
            if l.kind == LayerKind::Copper && l.thickness_mm + 1.0e-6 < TWO_OZ_COPPER_MM {
                from_mm = from_mm.min(l.thickness_mm);
                l.thickness_mm = TWO_OZ_COPPER_MM;
                upgraded.push(l.name.clone());
            }
        }
        if !upgraded.is_empty() && budget.take_slot() {
            let mut ok = false;
            if let Some(drc_after) = prepare_board_candidate(&mut cand, false, budget) {
                if let Ok(res) = simulate_thermal(&cand, &cand_cfg) {
                    if let Some(cons_rel) = thermal_conservation_rel(&res) {
                        if strictly_reduced(
                            base_max_t,
                            res.max_temp_c,
                            MIN_TEMP_IMPROVEMENT_C,
                            base_rise,
                        ) {
                            let b_str = fmt_span(base_max_t, 2);
                            let a_str = fmt_span(res.max_temp_c, 2);
                            out.push(AdviceItem {
                                id: "thermal-copper-2oz".to_string(),
                                domain: AdviceDomain::Thermal,
                                verified: true,
                                action: AdviceAction::IncreaseCopperThickness {
                                    layers: upgraded,
                                    from_mm,
                                    to_mm: TWO_OZ_COPPER_MM,
                                },
                                summary: text(
                                    format!(
                                        "Bakır kalınlığını 2 oz ({TWO_OZ_COPPER_MM:.3} mm) yap: \
                                         en yüksek sıcaklık {b_str} -> {a_str} °C"
                                    ),
                                    format!(
                                        "Increase copper thickness to 2 oz \
                                         ({TWO_OZ_COPPER_MM:.3} mm): max temperature \
                                         {b_str} -> {a_str} degC"
                                    ),
                                ),
                                scope_note: None,
                                warnings: Vec::new(),
                                primary_metric: metric_change(
                                    "board_max_temp_c",
                                    "degC",
                                    base_max_t,
                                    res.max_temp_c,
                                ),
                                secondary_metrics: Vec::new(),
                                conservation_rel: cons_rel,
                                drc_errors_before: budget.base_drc_errors,
                                drc_errors_after: drc_after,
                                patch: Some(BoardPatch::between(doc, &cand)),
                            });
                            ok = true;
                        }
                    }
                }
            }
            if !ok {
                budget.rejected += 1;
            }
        }
    }
}

fn fold_turkish_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'ı' | 'İ' | 'I' => out.push('i'),
            'ğ' | 'Ğ' => out.push('g'),
            'ü' | 'Ü' => out.push('u'),
            'ş' | 'Ş' => out.push('s'),
            'ö' | 'Ö' => out.push('o'),
            'ç' | 'Ç' => out.push('c'),
            '\u{307}' => {}
            _ => {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

fn is_sensitive_detector_name(raw: &str) -> bool {
    let norm = fold_turkish_ascii(raw);
    if norm.contains("on yukseltec") || norm.contains("onyukseltec") || norm.contains("front end") {
        return true;
    }
    norm.split(|c: char| !c.is_ascii_alphanumeric()).any(|tok| {
        let base = tok.trim_end_matches(|c: char| c.is_ascii_digit());
        matches!(
            base,
            "sipm"
                | "mppc"
                | "spad"
                | "apd"
                | "pmt"
                | "vbias"
                | "bias"
                | "tia"
                | "preamp"
                | "preamplifier"
                | "csa"
                | "lna"
                | "afe"
                | "shaper"
                | "frontend"
                | "yukseltec"
                | "detector"
                | "dedektor"
                | "sensor"
                | "algilayici"
        ) || base.starts_with("sipm")
            || base.starts_with("preamp")
    })
}

/// Returns regulator/load IDs in `reg_id`'s subtree that identify a SiPM, photodetector, or
/// preamplifier / analog front-end rail.
fn sensitive_rail_targets(pt: &PowerTreeConfig, reg_id: &str) -> Vec<String> {
    let root = reg_id.trim();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue = VecDeque::new();
    visited.insert(root.to_string());
    queue.push_back(root.to_string());

    let mut targets = Vec::new();
    let mut seen_targets: BTreeSet<String> = BTreeSet::new();
    let mut record = |id: &str, label: Option<&str>, refdes: Option<&str>| {
        if [Some(id), label, refdes]
            .into_iter()
            .flatten()
            .any(is_sensitive_detector_name)
            && seen_targets.insert(id.to_string())
        {
            targets.push(id.to_string());
        }
    };

    if let Some(r) = pt.regulators.iter().find(|r| r.id.trim() == root) {
        record(r.id.trim(), r.label.as_deref(), r.refdes.as_deref());
    }
    while let Some(cur) = queue.pop_front() {
        for r in &pt.regulators {
            let rid = r.id.trim();
            if r.upstream.trim() == cur && visited.insert(rid.to_string()) {
                record(rid, r.label.as_deref(), r.refdes.as_deref());
                queue.push_back(rid.to_string());
            }
        }
        for l in &pt.loads {
            if l.upstream.trim() == cur {
                record(l.id.trim(), l.label.as_deref(), l.refdes.as_deref());
            }
        }
    }
    targets
}

fn evaluate_power_tree_advice(
    pt_adv: &PowerTreeAdviceConfig,
    base: &PowerTreeResult,
    budget: &mut EvalBudget,
    out: &mut Vec<AdviceItem>,
) {
    let Some(spec) = &pt_adv.replacement_buck else {
        return;
    };
    let base_loss = base.totals.total_loss_w;
    if base_loss[1] <= MIN_LOSS_IMPROVEMENT_W {
        return;
    }

    for (idx, reg) in pt_adv.power_tree.regulators.iter().enumerate() {
        if reg.kind != Some(RegulatorKind::Ldo) {
            continue;
        }
        if !budget.take_slot() {
            return;
        }
        let mut cand_cfg = pt_adv.power_tree.clone();
        cand_cfg.regulators[idx].kind = Some(RegulatorKind::Buck);
        cand_cfg.regulators[idx].efficiency = spec.efficiency;
        cand_cfg.regulators[idx].dropout_v = spec.dropout_v;
        cand_cfg.regulators[idx].quiescent_current_a = spec.quiescent_current_a;

        let Ok(res) = simulate_power_tree(&cand_cfg) else {
            budget.rejected += 1;
            continue;
        };
        let Some(cons_rel) = power_tree_conservation_rel(&res) else {
            budget.rejected += 1;
            continue;
        };
        if res.violations.len() > base.violations.len() {
            budget.rejected += 1;
            continue;
        }
        let after_loss = res.totals.total_loss_w;
        if !strictly_reduced(base_loss, after_loss, MIN_LOSS_IMPROVEMENT_W, base_loss[1]) {
            budget.rejected += 1;
            continue;
        }

        let mut secondary = Vec::new();
        for (bb, ab) in base.batteries.iter().zip(&res.batteries) {
            if let (Some(bt), Some(at)) = (bb.charge_runtime_h, ab.charge_runtime_h) {
                secondary.push(metric_change("battery_runtime_h", "h", bt, at));
            }
        }
        let b_str = fmt_span(base_loss, 3);
        let a_str = fmt_span(after_loss, 3);
        let rid = reg.id.trim().to_string();
        let sensitive = sensitive_rail_targets(&pt_adv.power_tree, &rid);
        let (summary, scope_note) = if sensitive.is_empty() {
            (
                text(
                    format!(
                        "'{rid}' LDO düzenleyicisini Buck ile değiştir: \
                         toplam kayıp {b_str} -> {a_str} W"
                    ),
                    format!(
                        "Replace LDO '{rid}' with Buck converter: \
                         total loss {b_str} -> {a_str} W"
                    ),
                ),
                None,
            )
        } else {
            let targets = sensitive.join(", ");
            (
                text(
                    format!(
                        "'{rid}' LDO düzenleyicisini Buck ile değiştir (yalnız kayıp açısından): \
                         toplam kayıp {b_str} -> {a_str} W"
                    ),
                    format!(
                        "Replace LDO '{rid}' with Buck converter (loss only): \
                         total loss {b_str} -> {a_str} W"
                    ),
                ),
                Some(text(
                    format!(
                        "Yalnız kayıp açısından ({targets} beslemesi): anahtarlama dalgalanması \
                         ve gürültü bu öneride değerlendirilmedi (ÖLÇÜLMEDİ)."
                    ),
                    format!(
                        "Loss only (feeds {targets}): switching ripple and noise were not \
                         evaluated in this recommendation (NOT MEASURED)."
                    ),
                )),
            )
        };
        let warnings = vec![text(
            "Anahtarlamalı düzenleyicinin (Buck) çıkış dalgalanması ve gürültüsü SiPM beslemesini \
             ve zamanlamayı bozabilir; gürültü/dalgalanma etkisi hesaplanmadı (ÖLÇÜLMEDİ).",
            "Switching regulator (Buck) output ripple and noise can disturb SiPM bias and timing; \
             ripple/noise impact was not computed (NOT MEASURED).",
        )];
        out.push(AdviceItem {
            id: format!("power-ldo-to-buck-{}", idx + 1),
            domain: AdviceDomain::PowerTree,
            verified: true,
            action: AdviceAction::ReplaceLdoWithBuck {
                regulator_id: rid,
                source: spec.source.trim().to_string(),
            },
            summary,
            scope_note,
            warnings,
            primary_metric: metric_change("total_loss_w", "W", base_loss, after_loss),
            secondary_metrics: secondary,
            conservation_rel: cons_rel,
            drc_errors_before: None,
            drc_errors_after: None,
            patch: None,
        });
    }
}

fn validate_advice_inputs(req: &AdviceRequest) -> Result<usize, Vec<DfError>> {
    let mut issues = Vec::new();
    let cfg = &req.config;
    if cfg.dc.is_none() && cfg.thermal.is_none() && cfg.power_tree.is_none() {
        issues.push(missing("config.dc_or_thermal_or_power_tree"));
    }
    let needs_doc = cfg.dc.is_some() || cfg.thermal.is_some();
    if needs_doc && req.doc.is_none() {
        issues.push(missing("doc"));
    }
    let max_candidates = match cfg.max_candidates {
        None => DEFAULT_MAX_CANDIDATES,
        Some(n) if (1..=MAX_ADVICE_CANDIDATES).contains(&n) => n,
        Some(n) => {
            issues.push(DfError::invalid(
                "config.max_candidates",
                format!("must be in [1, {MAX_ADVICE_CANDIDATES}] (got {n})"),
            ));
            DEFAULT_MAX_CANDIDATES
        }
    };
    if let Some(dc_adv) = &cfg.dc {
        if dc_adv.candidate_trace_widths_mm.len() > MAX_ADVICE_CANDIDATES {
            issues.push(DfError::invalid(
                "config.dc.candidate_trace_widths_mm",
                format!("at most {MAX_ADVICE_CANDIDATES} candidate trace widths"),
            ));
        }
        for (i, &w) in dc_adv.candidate_trace_widths_mm.iter().enumerate() {
            if !w.is_finite() || !(1.0e-3..=50.0).contains(&w) {
                issues.push(DfError::invalid(
                    format!("config.dc.candidate_trace_widths_mm[{i}]"),
                    format!("must be finite and in [0.001, 50] mm (got {w})"),
                ));
            }
        }
    }
    if let Some(pt_adv) = &cfg.power_tree {
        if let Some(spec) = &pt_adv.replacement_buck {
            let base = "config.power_tree.replacement_buck";
            if spec.source.trim().is_empty() {
                issues.push(missing(format!("{base}.source")));
            }
            check_range(
                &format!("{base}.efficiency"),
                spec.efficiency,
                1.0e-6,
                1.0,
                &mut issues,
            );
            check_range(
                &format!("{base}.dropout_v"),
                spec.dropout_v,
                0.0,
                1.0e4,
                &mut issues,
            );
            check_range(
                &format!("{base}.quiescent_current_a"),
                spec.quiescent_current_a,
                0.0,
                100.0,
                &mut issues,
            );
        }
    }
    if !issues.is_empty() {
        return Err(issues);
    }
    if let Some(doc) = &req.doc {
        if needs_doc {
            doc.validate()?;
        }
    }
    Ok(max_candidates)
}

fn build_assumptions(
    cfg: &AdviceConfig,
    max_candidates: usize,
    check_drc: bool,
    zones_refilled: bool,
) -> Vec<AdviceAssumption> {
    let item = |key: &str, value: Option<Range>, unit: &'static str, note: Text| AdviceAssumption {
        key: key.to_string(),
        value,
        unit,
        note,
    };
    let mut out = vec![
        item(
            "verification_gate",
            None,
            "",
            text(
                "Yalnız aynı çözücü ve aynı ızgara adımıyla yeniden çözülüp korunumu geçen ve \
                 ölçütü kesin iyileştiren öneriler döndürülür; doğrulanmayan adaylar gizlenir",
                "Only candidates re-solved with the same solver and grid pitch that pass \
                 conservation and strictly improve the target metric are returned; unverified \
                 candidates are suppressed",
            ),
        ),
        item(
            "max_candidates",
            Some(Range::Value(max_candidates as f64)),
            "",
            text(
                "Aday değerlendirme üst sınırı; adaylar sırayla çözülür (bellek <= 500 MB)",
                "Candidate evaluation cap; candidates run sequentially (memory <= 500 MB)",
            ),
        ),
        item(
            "drc_guard",
            None,
            "",
            if check_drc {
                text(
                    "Etkin: başlangıca göre yeni DRC hatası üreten ya da var olanı kötüleştiren \
                     kart adayları reddedilir; hatalar tek tek karşılaştırılır",
                    "Enabled: board candidates that introduce a new DRC error or worsen an \
                     existing one are rejected; errors are compared one by one",
                )
            } else {
                text(
                    "Kapalı: kullanıcı isteğiyle DRC denetimi atlandı",
                    "Disabled: DRC check skipped at caller request",
                )
            },
        ),
    ];
    if zones_refilled {
        out.push(item(
            "zone_fill_baseline",
            None,
            "",
            text(
                "Bakır dolgular başlangıç ve adaylar için aynı ayarla yeniden hesaplandı; \
                 belgede kayıtlı dolgu kullanılmadı",
                "Copper pours were recomputed with the same settings for the baseline and the \
                 candidates; the fill stored in the document was not used",
            ),
        ));
    }
    if let Some(th_adv) = &cfg.thermal {
        if th_adv.thermal.via_plating_mm.is_none() {
            out.push(item(
                "thermal_via_candidates_skipped",
                None,
                "",
                text(
                    "via_plating_mm girilmediği için ısıl via adayları denenmedi (uydurma \
                     kaplama kalınlığı yok)",
                    "Thermal via candidates were skipped because via_plating_mm was not provided \
                     (no invented plating thickness)",
                ),
            ));
        }
    }
    if let Some(pt_adv) = &cfg.power_tree {
        if let Some(spec) = &pt_adv.replacement_buck {
            let src = localize_source_tag(spec.source.trim());
            out.push(item(
                "replacement_buck_source",
                spec.efficiency,
                "",
                text(
                    format!("LDO -> Buck aday parametre kaynağı: {}", src.tr),
                    format!("LDO -> Buck candidate parameter source: {}", src.en),
                ),
            ));
        } else {
            out.push(item(
                "power_tree_replacement_skipped",
                None,
                "",
                text(
                    "replacement_buck girdisi verilmediği için LDO -> Buck adayı denenmedi \
                     (uydurma verim yok)",
                    "LDO -> Buck candidates were skipped because replacement_buck was not \
                     provided (no invented efficiency)",
                ),
            ));
        }
    }
    out
}

/// Runs baseline solve(s), generates concrete candidates, re-solves each one, and returns only
/// verified recommendations.
pub fn simulate_advice(req: &AdviceRequest) -> Result<AdviceResult, Vec<DfError>> {
    let max_candidates = validate_advice_inputs(req)?;
    let cfg = &req.config;
    let check_drc = cfg.check_drc.unwrap_or(true);

    let mut baseline = AdviceBaseline::default();
    let mut warnings = Vec::new();

    // Candidates refill every zone, so the baseline has to start from the same fills.
    let base_doc = match &req.doc {
        Some(doc) if cfg.dc.is_some() || cfg.thermal.is_some() => {
            let mut filled = doc.clone();
            refill_all_zones(&mut filled)?;
            Some(filled)
        }
        _ => None,
    };
    let zones_refilled = base_doc.as_ref().is_some_and(|d| !d.zones.is_empty());

    let mut base_drc = DrcErrorSet::new();
    let base_drc_errors = match (&base_doc, check_drc) {
        (Some(doc), true) => match doc.run_drc(&DrcConfig::default()) {
            Ok(rep) => {
                base_drc = drc_error_set(&rep);
                baseline.drc_errors = Some(rep.summary.error_count);
                Some(rep.summary.error_count)
            }
            Err(_) => {
                warnings.push(text(
                    "Başlangıç belgesi DRC hattından geçirilemedi; DRC kapısı uygulanamadı.",
                    "Baseline document could not run DRC; DRC guard could not be applied.",
                ));
                None
            }
        },
        _ => None,
    };

    let dc_base = match (&base_doc, &cfg.dc) {
        (Some(doc), Some(dc_adv)) => {
            let mut base_cfg = dc_adv.dc.clone();
            base_cfg.map_cells = None;
            let r = simulate_dc(doc, &base_cfg).map_err(|e| prefix_errors("config.dc.dc", e))?;
            baseline.dc_max_drop_mv = Some(dc_max_drop_mv(&r));
            baseline.dc_copper_power_w = Some(r.copper_power_w);
            Some(r)
        }
        _ => None,
    };

    let th_base = match (&base_doc, &cfg.thermal) {
        (Some(doc), Some(th_adv)) => {
            let mut base_cfg = th_adv.thermal.clone();
            base_cfg.map_cells = None;
            let r = simulate_thermal(doc, &base_cfg)
                .map_err(|e| prefix_errors("config.thermal.thermal", e))?;
            baseline.thermal_max_temp_c = Some(r.max_temp_c);
            Some(r)
        }
        _ => None,
    };

    let pt_base = match &cfg.power_tree {
        Some(pt_adv) => {
            let r = simulate_power_tree(&pt_adv.power_tree)
                .map_err(|e| prefix_errors("config.power_tree.power_tree", e))?;
            baseline.power_total_loss_w = Some(r.totals.total_loss_w);
            Some(r)
        }
        None => None,
    };

    let mut budget = EvalBudget {
        limit: max_candidates,
        tested: 0,
        rejected: 0,
        check_drc: check_drc && base_drc_errors.is_some(),
        base_drc_errors,
        base_drc,
    };
    let mut recommendations = Vec::new();

    if let (Some(doc), Some(dc_adv), Some(base)) = (&base_doc, &cfg.dc, &dc_base) {
        evaluate_dc_advice(doc, dc_adv, base, &mut budget, &mut recommendations);
    }
    if let (Some(doc), Some(th_adv), Some(base)) = (&base_doc, &cfg.thermal, &th_base) {
        evaluate_thermal_advice(doc, th_adv, base, &mut budget, &mut recommendations);
    }
    if let (Some(pt_adv), Some(base)) = (&cfg.power_tree, &pt_base) {
        evaluate_power_tree_advice(pt_adv, base, &mut budget, &mut recommendations);
    }

    // Deterministic ranking: largest relative improvement first, then id ascending
    recommendations.sort_by(|a, b| {
        let rel = |item: &AdviceItem| {
            let denom = item.primary_metric.before[1].abs().max(1.0e-12);
            (-item.primary_metric.delta[1]) / denom
        };
        rel(b).total_cmp(&rel(a)).then_with(|| a.id.cmp(&b.id))
    });

    Ok(AdviceResult {
        schema: ADVICE_SIM_SCHEMA,
        validation: text("ölçümle doğrulanmadı", "not validated by measurement"),
        assumptions: build_assumptions(cfg, max_candidates, budget.check_drc, zones_refilled),
        warnings,
        baseline,
        candidates_tested: budget.tested,
        candidates_rejected: budget.rejected,
        recommendations,
    })
}

/// Body of `POST /api/pcb/sim/advice`: parses JSON and returns only re-solve-verified advice.
/// Malformed JSON gives [`ErrorKind::BadRequest`]; missing or invalid inputs give
/// [`ErrorKind::Invalid`] with a field path.
pub fn handle_advice_request(body: &str) -> Result<AdviceResult, Vec<DfError>> {
    let req: AdviceRequest = serde_json::from_str(body).map_err(|e| {
        vec![DfError::new(
            ErrorKind::BadRequest,
            format!("invalid /api/pcb/sim/advice JSON: {e}"),
        )]
    })?;
    simulate_advice(&req)
}
