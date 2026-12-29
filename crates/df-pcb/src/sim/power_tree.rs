//! Power tree analysis: sources, linear/switching regulators, loads, rail margins, and
//! user-specified battery life over multi-state duty profiles.
//!
//! Nothing is assumed silently: missing required parameters fail with `eksik girdi: <field>`, and
//! every value and modelling choice is returned in [`PowerTreeResult::assumptions`]. Interval
//! inputs (`[min, max]`) propagate to interval outputs across all corner combinations (for up to 8
//! active interval dimensions) or grouped extreme-axis corners. Grouped corners move all intervals
//! of one axis together, so mixed corners are not tried and currents, powers, losses, their
//! margins, temperatures, and battery life are NOT guaranteed bounds; a warning and an assumption
//! say so. Every solved case checks Kirchhoff current conservation at each node and global power
//! conservation (`P_sources = P_loads + P_reg_losses + P_line_losses`).

use super::dc::{check_range, missing, text, Range, Text};
use df_core::{DfError, ErrorKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const POWER_TREE_SIM_SCHEMA: &str = "detforge.pcb-sim-power-tree/v1";
pub const MAX_POWER_NODES: usize = 1_000;
pub const MAX_DUTY_STATES: usize = 256;
const EXACT_CORNER_MAX_DIMS: usize = 8;
const DUTY_SUM_TOL: f64 = 1.0e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegulatorKind {
    Ldo,
    Buck,
    Boost,
    BuckBoost,
}

impl RegulatorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ldo => "ldo",
            Self::Buck => "buck",
            Self::Boost => "boost",
            Self::BuckBoost => "buck_boost",
        }
    }
}

/// One operating state of a battery load profile (e.g. active, standby, sleep).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DutyState {
    pub name: String,
    /// Fraction of time spent in this state `(0, 1]`; all states in a profile must sum to `1`.
    pub duty_fraction: Option<f64>,
    /// Optional multiplier applied to every load under this battery not listed in `load_scales`.
    pub default_scale: Option<f64>,
    /// Per-load current/power multipliers (`>= 0`) keyed by load `id` (surrounding spaces ignored).
    pub load_scales: BTreeMap<String, f64>,
    /// Regulator IDs disabled (shutdown, zero quiescent and downstream draw) in this state.
    pub disabled_regulators: Vec<String>,
}

/// User-provided battery specification attached to a [`PowerSource`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BatterySpec {
    /// Rated charge capacity `[mAh]`.
    pub capacity_mah: Option<Range>,
    /// Usable capacity fraction `(0, 1]` (depth-of-discharge / cutoff derating, user-supplied).
    pub usable_fraction: Option<Range>,
    /// Optional rated energy `[Wh]` for energy-based runtime alongside charge-based runtime.
    pub energy_wh: Option<Range>,
    /// Optional continuous self-discharge current `[A]` (`>= 0`).
    pub self_discharge_a: Option<Range>,
    /// Duty-cycle load profile; must be non-empty and duty fractions must sum to `1`.
    pub profile: Vec<DutyState>,
}

/// Root power rail (bench PSU, adapter, USB, or battery).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PowerSource {
    pub id: String,
    pub label: Option<String>,
    /// Output voltage `[V]` (`> 0`).
    pub voltage_v: Option<Range>,
    /// Maximum rated output current `[A]` (`> 0`).
    pub max_current_a: Option<f64>,
    /// Optional maximum rated output power `[W]` (`> 0`).
    pub max_power_w: Option<f64>,
    /// Optional battery specification when this source is a battery.
    pub battery: Option<BatterySpec>,
}

/// Linear (LDO) or switching (Buck, Boost, Buck-Boost) voltage regulator.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PowerRegulator {
    pub id: String,
    /// Upstream source or regulator `id`.
    pub upstream: String,
    pub label: Option<String>,
    pub refdes: Option<String>,
    pub kind: Option<RegulatorKind>,
    /// Regulated output voltage `[V]` (`> 0`).
    pub vout_v: Option<Range>,
    /// Rated maximum output current `[A]` (`> 0`).
    pub max_current_a: Option<f64>,
    /// Ground / quiescent current `[A]` (`>= 0`).
    pub quiescent_current_a: Option<Range>,
    /// Dropout voltage `[V]` (`>= 0`), required for `ldo` and `buck`.
    pub dropout_v: Option<Range>,
    /// Conversion efficiency `(0, 1]`, required for `buck`, `boost`, and `buck_boost`.
    pub efficiency: Option<Range>,
    /// Optional feed-line copper voltage drop from `upstream` to this regulator `[mV]` (`>= 0`).
    pub upstream_drop_mv: Option<Range>,
    /// Optional datasheet minimum input voltage `[V]`.
    pub min_vin_v: Option<f64>,
    /// Optional datasheet maximum input voltage `[V]`.
    pub max_vin_v: Option<f64>,
    /// Optional junction-to-ambient thermal resistance `[K/W]` (`> 0`).
    pub theta_ja_k_w: Option<Range>,
}

/// Leaf load on a source or regulator rail.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PowerLoad {
    pub id: String,
    /// Upstream source or regulator `id`.
    pub upstream: String,
    pub label: Option<String>,
    pub refdes: Option<String>,
    /// Constant load current `[A]` (`>= 0`), mutually exclusive with `power_w`.
    pub current_a: Option<Range>,
    /// Constant load power `[W]` (`>= 0`), mutually exclusive with `current_a`.
    pub power_w: Option<Range>,
    /// Optional feed-line copper voltage drop from `upstream` to this load `[mV]` (`>= 0`).
    pub upstream_drop_mv: Option<Range>,
    /// Optional minimum allowable voltage at the load `[V]`.
    pub min_voltage_v: Option<f64>,
    /// Optional maximum allowable voltage at the load `[V]`.
    pub max_voltage_v: Option<f64>,
}

/// Complete power tree configuration for [`simulate_power_tree`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PowerTreeConfig {
    pub sources: Vec<PowerSource>,
    pub regulators: Vec<PowerRegulator>,
    pub loads: Vec<PowerLoad>,
    /// Optional ambient temperature `[degC]` used when regulator `theta_ja_k_w` is provided.
    pub ambient_c: Option<Range>,
}

/// Request body of `POST /api/pcb/sim/power-tree`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PowerTreeRequest {
    pub config: PowerTreeConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerAssumption {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Range>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub unit: &'static str,
    pub note: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerViolation {
    pub node_id: String,
    pub code: &'static str,
    pub margin: f64,
    pub unit: &'static str,
    pub message: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerSourceResult {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub voltage_v: [f64; 2],
    pub current_a: [f64; 2],
    pub max_current_a: f64,
    /// `[worst_case, best_case]` margin (`max_current_a - current_a`) `[A]`.
    pub current_margin_a: [f64; 2],
    pub utilization_frac: [f64; 2],
    pub power_w: [f64; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_margin_w: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerRegulatorResult {
    pub id: String,
    pub upstream: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refdes: Option<String>,
    pub kind: RegulatorKind,
    pub vin_v: [f64; 2],
    pub vout_v: [f64; 2],
    pub input_current_a: [f64; 2],
    pub output_current_a: [f64; 2],
    pub max_current_a: f64,
    /// `[worst_case, best_case]` margin (`max_current_a - output_current_a`) `[A]`.
    pub current_margin_a: [f64; 2],
    pub utilization_frac: [f64; 2],
    pub input_power_w: [f64; 2],
    pub output_power_w: [f64; 2],
    pub loss_w: [f64; 2],
    pub line_loss_w: [f64; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efficiency: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropout_margin_v: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp_rise_c: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub junction_temp_c: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerLoadResult {
    pub id: String,
    pub upstream: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refdes: Option<String>,
    pub voltage_v: [f64; 2],
    pub current_a: [f64; 2],
    pub power_w: [f64; 2],
    pub line_loss_w: [f64; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undervoltage_margin_v: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overvoltage_margin_v: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatteryStateResult {
    pub name: String,
    pub duty_fraction: f64,
    pub current_a: [f64; 2],
    pub power_w: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatteryLifeResult {
    pub source_id: String,
    pub usable_capacity_mah: [f64; 2],
    pub avg_current_a: [f64; 2],
    pub avg_power_w: [f64; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub charge_runtime_h: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_runtime_h: Option<[f64; 2]>,
    pub states: Vec<BatteryStateResult>,
    pub max_power_balance_rel: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerTotals {
    pub source_power_w: [f64; 2],
    pub load_power_w: [f64; 2],
    pub regulator_loss_w: [f64; 2],
    pub line_loss_w: [f64; 2],
    pub total_loss_w: [f64; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_efficiency: Option<[f64; 2]>,
}

/// One fully consistent corner evaluation with conservation residuals.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerTreeCase {
    pub source_power_w: f64,
    pub load_power_w: f64,
    pub regulator_loss_w: f64,
    pub line_loss_w: f64,
    pub current_balance_rel: f64,
    pub power_balance_rel: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerTreeResult {
    pub schema: &'static str,
    pub validation: Text,
    pub assumptions: Vec<PowerAssumption>,
    pub warnings: Vec<Text>,
    pub violations: Vec<PowerViolation>,
    pub sources: Vec<PowerSourceResult>,
    pub regulators: Vec<PowerRegulatorResult>,
    pub loads: Vec<PowerLoadResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub batteries: Vec<BatteryLifeResult>,
    pub totals: PowerTotals,
    pub cases: Vec<PowerTreeCase>,
}

#[derive(Clone, Copy)]
enum ParentRef {
    Source(usize),
    Regulator(usize),
}

#[derive(Clone, Copy)]
enum LoadKind {
    Current([f64; 2]),
    Power([f64; 2]),
}

struct ParsedSource {
    id: String,
    label: Option<String>,
    voltage_v: [f64; 2],
    max_current_a: f64,
    max_power_w: Option<f64>,
    battery: Option<ParsedBattery>,
}

struct ParsedBattery {
    capacity_mah: [f64; 2],
    usable_fraction: [f64; 2],
    energy_wh: Option<[f64; 2]>,
    self_discharge_a: [f64; 2],
    has_self_discharge: bool,
    states: Vec<ParsedDutyState>,
}

struct ParsedDutyState {
    name: String,
    duty_fraction: f64,
    /// Per-load multiplier aligned with `model.loads` (only loads under this source matter).
    load_scales: Vec<f64>,
    /// Per-regulator disabled flag aligned with `model.regulators`.
    disabled_regs: Vec<bool>,
}

struct ParsedRegulator {
    id: String,
    upstream_id: String,
    parent: ParentRef,
    depth: usize,
    label: Option<String>,
    refdes: Option<String>,
    kind: RegulatorKind,
    vout_v: [f64; 2],
    max_current_a: f64,
    iq_a: [f64; 2],
    dropout_v: Option<[f64; 2]>,
    efficiency: Option<[f64; 2]>,
    upstream_drop_mv: [f64; 2],
    has_upstream_drop: bool,
    min_vin_v: Option<f64>,
    max_vin_v: Option<f64>,
    theta_ja_k_w: Option<[f64; 2]>,
}

struct ParsedLoad {
    id: String,
    upstream_id: String,
    parent: ParentRef,
    label: Option<String>,
    refdes: Option<String>,
    kind: LoadKind,
    upstream_drop_mv: [f64; 2],
    has_upstream_drop: bool,
    min_voltage_v: Option<f64>,
    max_voltage_v: Option<f64>,
}

struct Model {
    sources: Vec<ParsedSource>,
    regulators: Vec<ParsedRegulator>,
    loads: Vec<ParsedLoad>,
    /// Indices into `regulators` ordered parent-before-child.
    topo_regs: Vec<usize>,
    ambient_c: Option<[f64; 2]>,
}

#[derive(Clone)]
struct Corner {
    source_v: Vec<f64>,
    reg_vout: Vec<f64>,
    reg_iq: Vec<f64>,
    reg_eff: Vec<f64>,
    reg_drop_mv: Vec<f64>,
    load_val: Vec<f64>,
    load_drop_mv: Vec<f64>,
}

struct CaseSolve {
    source_v: Vec<f64>,
    source_i: Vec<f64>,
    source_p: Vec<f64>,
    reg_vin: Vec<f64>,
    reg_vout: Vec<f64>,
    reg_i_in: Vec<f64>,
    reg_i_out: Vec<f64>,
    reg_p_in: Vec<f64>,
    reg_p_out: Vec<f64>,
    reg_loss: Vec<f64>,
    reg_line_loss: Vec<f64>,
    reg_eff: Vec<Option<f64>>,
    load_v: Vec<f64>,
    load_i: Vec<f64>,
    load_p: Vec<f64>,
    load_line_loss: Vec<f64>,
    total_source_w: f64,
    total_load_w: f64,
    total_reg_loss_w: f64,
    total_line_loss_w: f64,
    current_balance_rel: f64,
    power_balance_rel: f64,
}

fn check_pos_scalar(
    path: &str,
    val: Option<f64>,
    lo: f64,
    hi: f64,
    required: bool,
    issues: &mut Vec<DfError>,
) -> Option<f64> {
    match val {
        None => {
            if required {
                issues.push(missing(path));
            }
            None
        }
        Some(v) if v.is_finite() && (lo..=hi).contains(&v) => Some(v),
        Some(v) => {
            issues.push(DfError::invalid(
                path,
                format!("must be finite and in [{lo}, {hi}] (got {v})"),
            ));
            None
        }
    }
}

fn check_strict_pos_range(
    path: &str,
    value: Option<Range>,
    hi: f64,
    issues: &mut Vec<DfError>,
) -> [f64; 2] {
    let Some(r) = value else {
        issues.push(missing(path));
        return [f64::NAN; 2];
    };
    let b = r.bounds();
    if !b.iter().all(|v| v.is_finite() && *v > 0.0 && *v <= hi) || b[0] > b[1] {
        issues.push(DfError::invalid(
            path,
            format!("must be a value or ascending [min, max] in (0, {hi}] (got {b:?})"),
        ));
    }
    b
}

fn check_opt_range(
    path: &str,
    value: Option<Range>,
    lo: f64,
    hi: f64,
    strict_lo: bool,
    issues: &mut Vec<DfError>,
) -> Option<[f64; 2]> {
    let r = value?;
    let b = r.bounds();
    let lower_ok = |v: f64| if strict_lo { v > lo } else { v >= lo };
    let ok = b.iter().all(|&v| v.is_finite() && v <= hi && lower_ok(v)) && b[0] <= b[1];
    if !ok {
        let open = if strict_lo { "(" } else { "[" };
        issues.push(DfError::invalid(
            path,
            format!("must be a value or ascending [min, max] in {open}{lo}, {hi}] (got {b:?})"),
        ));
        return None;
    }
    Some(b)
}

fn parse_model(cfg: &PowerTreeConfig) -> Result<Model, Vec<DfError>> {
    let mut issues = Vec::new();
    let total_nodes = cfg.sources.len() + cfg.regulators.len() + cfg.loads.len();
    if total_nodes > MAX_POWER_NODES {
        issues.push(DfError::invalid(
            "config",
            format!("power tree has {total_nodes} nodes, exceeding limit {MAX_POWER_NODES}"),
        ));
    }
    if cfg.sources.is_empty() {
        issues.push(missing("config.sources"));
    }
    if cfg.loads.is_empty() {
        issues.push(missing("config.loads"));
    }

    let ambient_c = check_opt_range(
        "config.ambient_c",
        cfg.ambient_c,
        -60.0,
        200.0,
        false,
        &mut issues,
    );

    // 1. Unique IDs and index tables
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();
    let mut source_idx: BTreeMap<String, usize> = BTreeMap::new();
    let mut reg_idx: BTreeMap<String, usize> = BTreeMap::new();
    let mut load_idx: BTreeMap<String, usize> = BTreeMap::new();

    for (i, s) in cfg.sources.iter().enumerate() {
        let id = s.id.trim();
        let path = format!("config.sources[{i}].id");
        if id.is_empty() {
            issues.push(missing(path));
        } else if !seen_ids.insert(id.to_string()) {
            issues.push(DfError::invalid(path, format!("duplicate node id '{id}'")));
        } else {
            source_idx.insert(id.to_string(), i);
        }
    }
    for (i, r) in cfg.regulators.iter().enumerate() {
        let id = r.id.trim();
        let path = format!("config.regulators[{i}].id");
        if id.is_empty() {
            issues.push(missing(path));
        } else if !seen_ids.insert(id.to_string()) {
            issues.push(DfError::invalid(path, format!("duplicate node id '{id}'")));
        } else {
            reg_idx.insert(id.to_string(), i);
        }
    }
    for (i, l) in cfg.loads.iter().enumerate() {
        let id = l.id.trim();
        let path = format!("config.loads[{i}].id");
        if id.is_empty() {
            issues.push(missing(path));
        } else if !seen_ids.insert(id.to_string()) {
            issues.push(DfError::invalid(path, format!("duplicate node id '{id}'")));
        } else {
            load_idx.insert(id.to_string(), i);
        }
    }

    // 2. Validate scalar/range parameters of sources, regulators, loads
    let mut source_voltages = Vec::with_capacity(cfg.sources.len());
    let mut source_max_i = Vec::with_capacity(cfg.sources.len());
    let mut source_max_p = Vec::with_capacity(cfg.sources.len());
    for (i, s) in cfg.sources.iter().enumerate() {
        let base = format!("config.sources[{i}]");
        let v = check_strict_pos_range(
            &format!("{base}.voltage_v"),
            s.voltage_v,
            1.0e5,
            &mut issues,
        );
        let max_i = check_pos_scalar(
            &format!("{base}.max_current_a"),
            s.max_current_a,
            1.0e-9,
            1.0e5,
            true,
            &mut issues,
        )
        .unwrap_or(f64::NAN);
        let max_p = check_pos_scalar(
            &format!("{base}.max_power_w"),
            s.max_power_w,
            1.0e-9,
            1.0e7,
            false,
            &mut issues,
        );
        source_voltages.push(v);
        source_max_i.push(max_i);
        source_max_p.push(max_p);
    }

    let mut reg_parents: Vec<Option<ParentRef>> = vec![None; cfg.regulators.len()];
    let mut reg_vouts = Vec::with_capacity(cfg.regulators.len());
    let mut reg_max_i = Vec::with_capacity(cfg.regulators.len());
    let mut reg_iqs = Vec::with_capacity(cfg.regulators.len());
    let mut reg_dropouts = Vec::with_capacity(cfg.regulators.len());
    let mut reg_effs = Vec::with_capacity(cfg.regulators.len());
    let mut reg_drops = Vec::with_capacity(cfg.regulators.len());
    let mut reg_has_drop = Vec::with_capacity(cfg.regulators.len());
    let mut reg_thetas = Vec::with_capacity(cfg.regulators.len());
    let mut reg_kinds = Vec::with_capacity(cfg.regulators.len());

    for (i, r) in cfg.regulators.iter().enumerate() {
        let base = format!("config.regulators[{i}]");
        let up = r.upstream.trim();
        if up.is_empty() {
            issues.push(missing(format!("{base}.upstream")));
        } else if let Some(&si) = source_idx.get(up) {
            reg_parents[i] = Some(ParentRef::Source(si));
        } else if let Some(&ri) = reg_idx.get(up) {
            if ri == i {
                issues.push(DfError::invalid(
                    format!("{base}.upstream"),
                    format!("regulator '{}' cannot reference itself", r.id.trim()),
                ));
            } else {
                reg_parents[i] = Some(ParentRef::Regulator(ri));
            }
        } else if load_idx.contains_key(up) {
            issues.push(DfError::invalid(
                format!("{base}.upstream"),
                format!("upstream '{up}' is a load; must be a source or regulator"),
            ));
        } else {
            issues.push(DfError::invalid(
                format!("{base}.upstream"),
                format!("unknown upstream node '{up}'"),
            ));
        }

        let kind = match r.kind {
            Some(k) => k,
            None => {
                issues.push(missing(format!("{base}.kind")));
                RegulatorKind::Ldo
            }
        };
        reg_kinds.push(kind);

        let vout = check_strict_pos_range(&format!("{base}.vout_v"), r.vout_v, 1.0e5, &mut issues);
        let max_i = check_pos_scalar(
            &format!("{base}.max_current_a"),
            r.max_current_a,
            1.0e-9,
            1.0e5,
            true,
            &mut issues,
        )
        .unwrap_or(f64::NAN);
        let iq = check_range(
            &format!("{base}.quiescent_current_a"),
            r.quiescent_current_a,
            0.0,
            100.0,
            &mut issues,
        );

        let (dropout, eff) = match kind {
            RegulatorKind::Ldo => {
                if r.efficiency.is_some() {
                    issues.push(DfError::invalid(
                        format!("{base}.efficiency"),
                        "LDO efficiency is determined by V_out/V_in and I_q; omit efficiency",
                    ));
                }
                let vdo = check_range(
                    &format!("{base}.dropout_v"),
                    r.dropout_v,
                    0.0,
                    1.0e4,
                    &mut issues,
                );
                (Some(vdo), None)
            }
            RegulatorKind::Buck => {
                let vdo = check_range(
                    &format!("{base}.dropout_v"),
                    r.dropout_v,
                    0.0,
                    1.0e4,
                    &mut issues,
                );
                let eta = check_strict_pos_range(
                    &format!("{base}.efficiency"),
                    r.efficiency,
                    1.0,
                    &mut issues,
                );
                (Some(vdo), Some(eta))
            }
            RegulatorKind::Boost | RegulatorKind::BuckBoost => {
                if r.dropout_v.is_some() {
                    issues.push(DfError::invalid(
                        format!("{base}.dropout_v"),
                        format!("dropout_v does not apply to '{}' regulator", kind.as_str()),
                    ));
                }
                let eta = check_strict_pos_range(
                    &format!("{base}.efficiency"),
                    r.efficiency,
                    1.0,
                    &mut issues,
                );
                (None, Some(eta))
            }
        };

        let drop_mv = check_opt_range(
            &format!("{base}.upstream_drop_mv"),
            r.upstream_drop_mv,
            0.0,
            1.0e5,
            false,
            &mut issues,
        );
        let min_vin = check_pos_scalar(
            &format!("{base}.min_vin_v"),
            r.min_vin_v,
            1.0e-9,
            1.0e5,
            false,
            &mut issues,
        );
        let max_vin = check_pos_scalar(
            &format!("{base}.max_vin_v"),
            r.max_vin_v,
            1.0e-9,
            1.0e5,
            false,
            &mut issues,
        );
        if let (Some(lo), Some(hi)) = (min_vin, max_vin) {
            if lo > hi {
                issues.push(DfError::invalid(
                    format!("{base}.min_vin_v"),
                    format!("min_vin_v ({lo}) exceeds max_vin_v ({hi})"),
                ));
            }
        }
        let theta = check_opt_range(
            &format!("{base}.theta_ja_k_w"),
            r.theta_ja_k_w,
            0.0,
            1.0e4,
            true,
            &mut issues,
        );

        reg_vouts.push(vout);
        reg_max_i.push(max_i);
        reg_iqs.push(iq);
        reg_dropouts.push(dropout);
        reg_effs.push(eff);
        reg_has_drop.push(drop_mv.is_some());
        reg_drops.push(drop_mv.unwrap_or([0.0, 0.0]));
        reg_thetas.push(theta);
    }

    let mut load_parents: Vec<Option<ParentRef>> = vec![None; cfg.loads.len()];
    let mut load_kinds: Vec<LoadKind> = Vec::with_capacity(cfg.loads.len());
    let mut load_drops = Vec::with_capacity(cfg.loads.len());
    let mut load_has_drop = Vec::with_capacity(cfg.loads.len());

    for (i, l) in cfg.loads.iter().enumerate() {
        let base = format!("config.loads[{i}]");
        let up = l.upstream.trim();
        if up.is_empty() {
            issues.push(missing(format!("{base}.upstream")));
        } else if let Some(&si) = source_idx.get(up) {
            load_parents[i] = Some(ParentRef::Source(si));
        } else if let Some(&ri) = reg_idx.get(up) {
            load_parents[i] = Some(ParentRef::Regulator(ri));
        } else if load_idx.contains_key(up) {
            issues.push(DfError::invalid(
                format!("{base}.upstream"),
                format!("upstream '{up}' is a load; must be a source or regulator"),
            ));
        } else {
            issues.push(DfError::invalid(
                format!("{base}.upstream"),
                format!("unknown upstream node '{up}'"),
            ));
        }

        let lk = match (l.current_a, l.power_w) {
            (Some(c), None) => {
                let p = format!("{base}.current_a");
                LoadKind::Current(check_range(&p, Some(c), 0.0, 1.0e5, &mut issues))
            }
            (None, Some(pw)) => {
                let p = format!("{base}.power_w");
                LoadKind::Power(check_range(&p, Some(pw), 0.0, 1.0e7, &mut issues))
            }
            (None, None) => {
                issues.push(missing(format!("{base}.current_a_or_power_w")));
                LoadKind::Current([f64::NAN; 2])
            }
            (Some(_), Some(_)) => {
                issues.push(DfError::invalid(
                    base.clone(),
                    "specify either current_a or power_w, not both",
                ));
                LoadKind::Current([f64::NAN; 2])
            }
        };
        load_kinds.push(lk);

        let drop_mv = check_opt_range(
            &format!("{base}.upstream_drop_mv"),
            l.upstream_drop_mv,
            0.0,
            1.0e5,
            false,
            &mut issues,
        );
        let min_v = check_pos_scalar(
            &format!("{base}.min_voltage_v"),
            l.min_voltage_v,
            1.0e-9,
            1.0e5,
            false,
            &mut issues,
        );
        let max_v = check_pos_scalar(
            &format!("{base}.max_voltage_v"),
            l.max_voltage_v,
            1.0e-9,
            1.0e5,
            false,
            &mut issues,
        );
        if let (Some(lo), Some(hi)) = (min_v, max_v) {
            if lo > hi {
                issues.push(DfError::invalid(
                    format!("{base}.min_voltage_v"),
                    format!("min_voltage_v ({lo}) exceeds max_voltage_v ({hi})"),
                ));
            }
        }
        load_has_drop.push(drop_mv.is_some());
        load_drops.push(drop_mv.unwrap_or([0.0, 0.0]));
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    // 3. Topological sort over regulators (detects cycles, finds root_source and depth)
    let n_regs = cfg.regulators.len();
    let mut children_of_reg: Vec<Vec<usize>> = vec![Vec::new(); n_regs];
    let mut queue: VecDeque<usize> = VecDeque::new();
    let mut reg_root = vec![0usize; n_regs];
    let mut reg_depth = vec![0usize; n_regs];

    for (ri, parent) in reg_parents.iter().enumerate() {
        match parent.expect("validated parent") {
            ParentRef::Source(si) => {
                reg_root[ri] = si;
                reg_depth[ri] = 0;
                queue.push_back(ri);
            }
            ParentRef::Regulator(pi) => {
                children_of_reg[pi].push(ri);
            }
        }
    }

    let mut topo_regs = Vec::with_capacity(n_regs);
    while let Some(ri) = queue.pop_front() {
        topo_regs.push(ri);
        for &child in &children_of_reg[ri] {
            reg_root[child] = reg_root[ri];
            reg_depth[child] = reg_depth[ri] + 1;
            queue.push_back(child);
        }
    }
    if topo_regs.len() != n_regs {
        issues.push(DfError::invalid(
            "config.regulators",
            "cycle detected in regulator upstream chain",
        ));
        return Err(issues);
    }

    // 4. Verify line drops never collapse input voltage to <= 0 V
    for &ri in &topo_regs {
        let parent_v_lo = match reg_parents[ri].expect("validated") {
            ParentRef::Source(si) => source_voltages[si][0],
            ParentRef::Regulator(pi) => reg_vouts[pi][0],
        };
        let min_vin = parent_v_lo - 1.0e-3 * reg_drops[ri][1];
        if min_vin <= 0.0 {
            issues.push(DfError::invalid(
                format!("config.regulators[{ri}].upstream_drop_mv"),
                format!(
                    "upstream drop ({} mV) exceeds minimum parent voltage ({parent_v_lo} V)",
                    reg_drops[ri][1]
                ),
            ));
        }
    }
    let mut load_roots = Vec::with_capacity(cfg.loads.len());
    for (li, parent) in load_parents.iter().enumerate() {
        let (parent_v_lo, root) = match parent.expect("validated") {
            ParentRef::Source(si) => (source_voltages[si][0], si),
            ParentRef::Regulator(pi) => (reg_vouts[pi][0], reg_root[pi]),
        };
        load_roots.push(root);
        let min_vl = parent_v_lo - 1.0e-3 * load_drops[li][1];
        if min_vl <= 0.0 {
            issues.push(DfError::invalid(
                format!("config.loads[{li}].upstream_drop_mv"),
                format!(
                    "upstream drop ({} mV) exceeds minimum parent voltage ({parent_v_lo} V)",
                    load_drops[li][1]
                ),
            ));
        }
    }

    // 5. Parse and validate battery specifications & duty profiles
    let mut parsed_batteries: Vec<Option<ParsedBattery>> = Vec::with_capacity(cfg.sources.len());
    for (si, s) in cfg.sources.iter().enumerate() {
        let Some(bat) = &s.battery else {
            parsed_batteries.push(None);
            continue;
        };
        let base = format!("config.sources[{si}].battery");
        let cap = check_strict_pos_range(
            &format!("{base}.capacity_mah"),
            bat.capacity_mah,
            1.0e8,
            &mut issues,
        );
        let uf = check_strict_pos_range(
            &format!("{base}.usable_fraction"),
            bat.usable_fraction,
            1.0,
            &mut issues,
        );
        let ewh = check_opt_range(
            &format!("{base}.energy_wh"),
            bat.energy_wh,
            0.0,
            1.0e9,
            true,
            &mut issues,
        );
        let sd = check_opt_range(
            &format!("{base}.self_discharge_a"),
            bat.self_discharge_a,
            0.0,
            100.0,
            false,
            &mut issues,
        );
        if bat.profile.is_empty() {
            issues.push(missing(format!("{base}.profile")));
        } else if bat.profile.len() > MAX_DUTY_STATES {
            issues.push(DfError::invalid(
                format!("{base}.profile"),
                format!(
                    "battery profile has {} states, exceeding limit {MAX_DUTY_STATES}",
                    bat.profile.len()
                ),
            ));
        }

        let mut duty_sum = 0.0_f64;
        let mut states = Vec::with_capacity(bat.profile.len());
        for (ki, st) in bat.profile.iter().enumerate() {
            let spath = format!("{base}.profile[{ki}]");
            let sname = st.name.trim();
            if sname.is_empty() {
                issues.push(missing(format!("{spath}.name")));
            }
            let duty = check_pos_scalar(
                &format!("{spath}.duty_fraction"),
                st.duty_fraction,
                1.0e-12,
                1.0,
                true,
                &mut issues,
            )
            .unwrap_or(0.0);
            duty_sum += duty;

            if let Some(ds) = st.default_scale {
                if !ds.is_finite() || !(0.0..=1.0e4).contains(&ds) {
                    issues.push(DfError::invalid(
                        format!("{spath}.default_scale"),
                        format!("must be finite and in [0, 10000] (got {ds})"),
                    ));
                }
            }

            let mut load_scales: BTreeMap<&str, f64> = BTreeMap::new();
            for (raw_lid, &sc) in &st.load_scales {
                let lid = raw_lid.trim();
                if !load_idx.contains_key(lid) {
                    issues.push(DfError::invalid(
                        format!("{spath}.load_scales.{lid}"),
                        format!("unknown load id '{lid}'"),
                    ));
                }
                if load_scales.insert(lid, sc).is_some() {
                    issues.push(DfError::invalid(
                        format!("{spath}.load_scales.{lid}"),
                        format!("load id '{lid}' is listed more than once"),
                    ));
                }
                if !sc.is_finite() || !(0.0..=1.0e4).contains(&sc) {
                    issues.push(DfError::invalid(
                        format!("{spath}.load_scales.{lid}"),
                        format!("must be finite and in [0, 10000] (got {sc})"),
                    ));
                }
            }

            let mut disabled_regs = vec![false; n_regs];
            for rid in &st.disabled_regulators {
                match reg_idx.get(rid.trim()) {
                    Some(&idx) => disabled_regs[idx] = true,
                    None => issues.push(DfError::invalid(
                        format!("{spath}.disabled_regulators"),
                        format!("unknown regulator id '{rid}'"),
                    )),
                }
            }

            // Resolve every load belonging to this battery's subtree
            let mut scales = vec![1.0_f64; cfg.loads.len()];
            for (li, l) in cfg.loads.iter().enumerate() {
                if load_roots[li] != si {
                    continue;
                }
                let lid = l.id.trim();
                if let Some(&sc) = load_scales.get(lid) {
                    scales[li] = sc;
                } else if let Some(ds) = st.default_scale {
                    scales[li] = ds;
                } else {
                    // Check whether an ancestor regulator of this load is disabled in this state
                    let mut anc_disabled = false;
                    let mut cur = load_parents[li].expect("validated");
                    while let ParentRef::Regulator(ri) = cur {
                        if disabled_regs[ri] {
                            anc_disabled = true;
                            break;
                        }
                        cur = reg_parents[ri].expect("validated");
                    }
                    if anc_disabled {
                        scales[li] = 0.0;
                    } else {
                        issues.push(missing(format!("{spath}.load_scales.{lid}")));
                    }
                }
            }

            states.push(ParsedDutyState {
                name: sname.to_string(),
                duty_fraction: duty,
                load_scales: scales,
                disabled_regs,
            });
        }
        if !bat.profile.is_empty() && (duty_sum - 1.0).abs() > DUTY_SUM_TOL {
            issues.push(DfError::invalid(
                format!("{base}.profile"),
                format!("duty_fraction values must sum to 1.0 (got {duty_sum:.12})"),
            ));
        }

        parsed_batteries.push(Some(ParsedBattery {
            capacity_mah: cap,
            usable_fraction: uf,
            energy_wh: ewh,
            self_discharge_a: sd.unwrap_or([0.0, 0.0]),
            has_self_discharge: sd.is_some(),
            states,
        }));
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    let sources = cfg
        .sources
        .iter()
        .enumerate()
        .zip(parsed_batteries)
        .map(|((i, s), bat)| ParsedSource {
            id: s.id.trim().to_string(),
            label: s.label.clone(),
            voltage_v: source_voltages[i],
            max_current_a: source_max_i[i],
            max_power_w: source_max_p[i],
            battery: bat,
        })
        .collect();

    let regulators = cfg
        .regulators
        .iter()
        .enumerate()
        .map(|(i, r)| ParsedRegulator {
            id: r.id.trim().to_string(),
            upstream_id: r.upstream.trim().to_string(),
            parent: reg_parents[i].expect("validated"),
            depth: reg_depth[i],
            label: r.label.clone(),
            refdes: r.refdes.clone(),
            kind: reg_kinds[i],
            vout_v: reg_vouts[i],
            max_current_a: reg_max_i[i],
            iq_a: reg_iqs[i],
            dropout_v: reg_dropouts[i],
            efficiency: reg_effs[i],
            upstream_drop_mv: reg_drops[i],
            has_upstream_drop: reg_has_drop[i],
            min_vin_v: r.min_vin_v,
            max_vin_v: r.max_vin_v,
            theta_ja_k_w: reg_thetas[i],
        })
        .collect();

    let loads = cfg
        .loads
        .iter()
        .enumerate()
        .map(|(i, l)| ParsedLoad {
            id: l.id.trim().to_string(),
            upstream_id: l.upstream.trim().to_string(),
            parent: load_parents[i].expect("validated"),
            label: l.label.clone(),
            refdes: l.refdes.clone(),
            kind: load_kinds[i],
            upstream_drop_mv: load_drops[i],
            has_upstream_drop: load_has_drop[i],
            min_voltage_v: l.min_voltage_v,
            max_voltage_v: l.max_voltage_v,
        })
        .collect();

    Ok(Model {
        sources,
        regulators,
        loads,
        topo_regs,
        ambient_c,
    })
}

fn is_span(b: [f64; 2]) -> bool {
    b[1] > b[0]
}

/// Builds electrical corners: all `2^k` exact combinations when `k <= 8`, otherwise deduplicated
/// 6-axis extreme corners.
///
/// The grouped mode can miss the worst case: a switching regulator feeding a constant-current load
/// draws more input current as its `vout` rises, an LDO feeding a constant-power load draws less,
/// yet both `vout` values move together when the regulators have the same depth parity.
fn build_corners(model: &Model) -> (Vec<Corner>, bool) {
    // Collect active interval slots as (axis_group, ref_to_bounds)
    // Axis groups for fallback when > 8 intervals:
    // 0: source_v, 1: even-depth reg_vout, 2: odd-depth reg_vout,
    // 3: upstream_drop_mv, 4: load_val + reg_iq, 5: reg_eff
    let mut active_count = 0usize;
    let mut axis_active = [false; 6];
    let mut mark = |b: [f64; 2], axis: usize| {
        if is_span(b) {
            active_count += 1;
            axis_active[axis] = true;
        }
    };
    for s in &model.sources {
        mark(s.voltage_v, 0);
    }
    for r in &model.regulators {
        mark(r.vout_v, if r.depth & 1 == 0 { 1 } else { 2 });
        mark(r.upstream_drop_mv, 3);
        mark(r.iq_a, 4);
        if let Some(e) = r.efficiency {
            mark(e, 5);
        }
    }
    for l in &model.loads {
        let lv = match l.kind {
            LoadKind::Current(b) | LoadKind::Power(b) => b,
        };
        mark(lv, 4);
        mark(l.upstream_drop_mv, 3);
    }

    let exact_mode = active_count <= EXACT_CORNER_MAX_DIMS;
    let n_bits = if exact_mode {
        active_count
    } else {
        axis_active.iter().filter(|&&a| a).count()
    };
    let mut axis_bit = [0usize; 6];
    let mut cur_bit = 0usize;
    for (ax, &on) in axis_active.iter().enumerate() {
        if on {
            axis_bit[ax] = cur_bit;
            cur_bit += 1;
        }
    }

    let n_corners = 1usize << n_bits;
    let mut corners = Vec::with_capacity(n_corners);
    for mask in 0..n_corners {
        let mut dim = 0usize;
        let mut pick = |b: [f64; 2], axis: usize| -> f64 {
            if !is_span(b) {
                return b[0];
            }
            let bit = if exact_mode {
                let d = dim;
                dim += 1;
                d
            } else {
                axis_bit[axis]
            };
            if (mask >> bit) & 1 == 0 {
                b[0]
            } else {
                b[1]
            }
        };

        let source_v = model.sources.iter().map(|s| pick(s.voltage_v, 0)).collect();
        let mut reg_vout = Vec::with_capacity(model.regulators.len());
        let mut reg_iq = Vec::with_capacity(model.regulators.len());
        let mut reg_eff = Vec::with_capacity(model.regulators.len());
        let mut reg_drop_mv = Vec::with_capacity(model.regulators.len());
        for r in &model.regulators {
            let vout_ax = if r.depth & 1 == 0 { 1 } else { 2 };
            reg_vout.push(pick(r.vout_v, vout_ax));
            reg_drop_mv.push(pick(r.upstream_drop_mv, 3));
            reg_iq.push(pick(r.iq_a, 4));
            reg_eff.push(r.efficiency.map_or(1.0, |e| pick(e, 5)));
        }
        let mut load_val = Vec::with_capacity(model.loads.len());
        let mut load_drop_mv = Vec::with_capacity(model.loads.len());
        for l in &model.loads {
            let lv = match l.kind {
                LoadKind::Current(b) | LoadKind::Power(b) => b,
            };
            load_val.push(pick(lv, 4));
            load_drop_mv.push(pick(l.upstream_drop_mv, 3));
        }

        corners.push(Corner {
            source_v,
            reg_vout,
            reg_iq,
            reg_eff,
            reg_drop_mv,
            load_val,
            load_drop_mv,
        });
    }

    (corners, !exact_mode)
}

fn solve_corner(model: &Model, c: &Corner, state: Option<&ParsedDutyState>) -> CaseSolve {
    let ns = model.sources.len();
    let nr = model.regulators.len();
    let nl = model.loads.len();

    let source_v = c.source_v.clone();
    let mut reg_vin = vec![0.0_f64; nr];
    let mut reg_vout = vec![0.0_f64; nr];
    let mut reg_enabled = vec![true; nr];

    // 1. Top-down voltages and enable propagation
    for &ri in &model.topo_regs {
        let r = &model.regulators[ri];
        let (v_parent, parent_on) = match r.parent {
            ParentRef::Source(si) => (source_v[si], true),
            ParentRef::Regulator(pi) => (reg_vout[pi], reg_enabled[pi]),
        };
        let state_off = state.is_some_and(|st| st.disabled_regs[ri]);
        reg_enabled[ri] = parent_on && !state_off;
        reg_vin[ri] = v_parent - 1.0e-3 * c.reg_drop_mv[ri];
        reg_vout[ri] = c.reg_vout[ri];
    }

    let mut load_v = vec![0.0_f64; nl];
    let mut load_i = vec![0.0_f64; nl];
    let mut load_p = vec![0.0_f64; nl];
    let mut load_line_loss = vec![0.0_f64; nl];

    let mut source_i = vec![0.0_f64; ns];
    let mut reg_i_out = vec![0.0_f64; nr];
    let mut source_child_sum = vec![0.0_f64; ns];
    let mut reg_child_sum = vec![0.0_f64; nr];

    for (li, l) in model.loads.iter().enumerate() {
        let (v_parent, parent_on) = match l.parent {
            ParentRef::Source(si) => (source_v[si], true),
            ParentRef::Regulator(pi) => (reg_vout[pi], reg_enabled[pi]),
        };
        let dv = 1.0e-3 * c.load_drop_mv[li];
        let vl = v_parent - dv;
        load_v[li] = vl;
        let scale = if !parent_on {
            0.0
        } else {
            state.map_or(1.0, |st| st.load_scales[li])
        };
        let (il, pl) = match l.kind {
            LoadKind::Current(_) => {
                let i = c.load_val[li] * scale;
                (i, vl * i)
            }
            LoadKind::Power(_) => {
                let p = c.load_val[li] * scale;
                (p / vl, p)
            }
        };
        load_i[li] = il;
        load_p[li] = pl;
        load_line_loss[li] = dv * il;

        match l.parent {
            ParentRef::Source(si) => {
                source_i[si] += il;
                source_child_sum[si] += il;
            }
            ParentRef::Regulator(pi) => {
                reg_i_out[pi] += il;
                reg_child_sum[pi] += il;
            }
        }
    }

    // 2. Bottom-up currents and powers
    let mut reg_i_in = vec![0.0_f64; nr];
    let mut reg_p_in = vec![0.0_f64; nr];
    let mut reg_p_out = vec![0.0_f64; nr];
    let mut reg_loss = vec![0.0_f64; nr];
    let mut reg_line_loss = vec![0.0_f64; nr];
    let mut reg_eff = vec![None; nr];

    for &ri in model.topo_regs.iter().rev() {
        let r = &model.regulators[ri];
        if !reg_enabled[ri] {
            reg_i_out[ri] = 0.0;
            continue;
        }
        let i_out = reg_i_out[ri];
        let p_out = reg_vout[ri] * i_out;
        let iq = c.reg_iq[ri];
        let vin = reg_vin[ri];
        let i_in = match r.kind {
            RegulatorKind::Ldo => i_out + iq,
            RegulatorKind::Buck | RegulatorKind::Boost | RegulatorKind::BuckBoost => {
                (p_out / c.reg_eff[ri]) / vin + iq
            }
        };
        let p_in = vin * i_in;
        let loss = p_in - p_out;
        let line_loss = (1.0e-3 * c.reg_drop_mv[ri]) * i_in;
        reg_i_in[ri] = i_in;
        reg_p_in[ri] = p_in;
        reg_p_out[ri] = p_out;
        reg_loss[ri] = loss;
        reg_line_loss[ri] = line_loss;
        reg_eff[ri] = if p_in > 0.0 { Some(p_out / p_in) } else { None };

        match r.parent {
            ParentRef::Source(si) => {
                source_i[si] += i_in;
                source_child_sum[si] += i_in;
            }
            ParentRef::Regulator(pi) => {
                reg_i_out[pi] += i_in;
                reg_child_sum[pi] += i_in;
            }
        }
    }

    let source_p: Vec<f64> = source_v
        .iter()
        .zip(&source_i)
        .map(|(&v, &i)| v * i)
        .collect();

    // 3. Explicit Kirchhoff current and global energy conservation residuals
    let mut current_balance_rel = 0.0_f64;
    for si in 0..ns {
        let diff = (source_i[si] - source_child_sum[si]).abs();
        let denom = source_i[si].abs().max(source_child_sum[si].abs());
        let rel = if denom > 0.0 { diff / denom } else { diff };
        current_balance_rel = current_balance_rel.max(rel);
    }
    for ri in 0..nr {
        if !reg_enabled[ri] {
            continue;
        }
        let diff = (reg_i_out[ri] - reg_child_sum[ri]).abs();
        let denom = reg_i_out[ri].abs().max(reg_child_sum[ri].abs());
        let rel = if denom > 0.0 { diff / denom } else { diff };
        current_balance_rel = current_balance_rel.max(rel);
    }

    let total_source_w: f64 = source_p.iter().sum();
    let total_load_w: f64 = load_p.iter().sum();
    let total_reg_loss_w: f64 = reg_loss.iter().sum();
    let total_line_loss_w: f64 =
        reg_line_loss.iter().sum::<f64>() + load_line_loss.iter().sum::<f64>();
    let accounted_w = total_load_w + total_reg_loss_w + total_line_loss_w;
    let power_diff = (total_source_w - accounted_w).abs();
    let power_balance_rel = if total_source_w > 0.0 {
        power_diff / total_source_w
    } else {
        power_diff
    };

    CaseSolve {
        source_v,
        source_i,
        source_p,
        reg_vin,
        reg_vout,
        reg_i_in,
        reg_i_out,
        reg_p_in,
        reg_p_out,
        reg_loss,
        reg_line_loss,
        reg_eff,
        load_v,
        load_i,
        load_p,
        load_line_loss,
        total_source_w,
        total_load_w,
        total_reg_loss_w,
        total_line_loss_w,
        current_balance_rel,
        power_balance_rel,
    }
}

fn span_of(mut it: impl Iterator<Item = f64>) -> [f64; 2] {
    let first = it.next().unwrap_or(0.0);
    it.fold([first, first], |[lo, hi], v| [lo.min(v), hi.max(v)])
}

fn opt_span_of(it: impl Iterator<Item = Option<f64>>) -> Option<[f64; 2]> {
    let mut vals = it.flatten();
    let first = vals.next()?;
    Some(vals.fold([first, first], |[lo, hi], v| [lo.min(v), hi.max(v)]))
}

fn build_assumptions(model: &Model, grouped_corners: bool) -> Vec<PowerAssumption> {
    let item = |key: &str, value: Option<Range>, unit: &'static str, note: Text| PowerAssumption {
        key: key.to_string(),
        value,
        unit,
        note,
    };
    let mut out = vec![
        item(
            "steady_state_tree",
            None,
            "",
            text(
                "Durağan (DC) güç ağacı modeli; anahtarlama dalgalanması, kalkış (inrush) akımı \
                 ve dinamik yük basamağı modellenmez",
                "Steady-state DC power tree model; switching ripple, inrush current, and dynamic \
                 load transients are not modelled",
            ),
        ),
        item(
            "regulator_physics",
            None,
            "",
            text(
                "LDO: I_giriş = I_çıkış + I_q, P_kayıp = (V_giriş - V_çıkış) I_çıkış + V_giriş I_q; \
                 Anahtarlamalı: I_giriş = (V_çıkış I_çıkış) / (eta V_giriş) + I_q",
                "LDO: I_in = I_out + I_q, P_loss = (V_in - V_out) I_out + V_in I_q; \
                 Switching: I_in = (V_out I_out) / (eta V_in) + I_q",
            ),
        ),
    ];

    let any_line_drop = model.regulators.iter().any(|r| r.has_upstream_drop)
        || model.loads.iter().any(|l| l.has_upstream_drop);
    if !any_line_drop {
        out.push(item(
            "upstream_drop_mv",
            Some(Range::Value(0.0)),
            "mV",
            text(
                "Hat bakır gerilim düşümü girilmedi; düğümler arası ideal bağlantı (0 mV) sayıldı",
                "No copper feed-line drop supplied; ideal zero-drop interconnections (0 mV) assumed",
            ),
        ));
    }

    if let Some(amb) = model.ambient_c {
        out.push(item(
            "ambient_c",
            Some(if amb[0] == amb[1] {
                Range::Value(amb[0])
            } else {
                Range::Interval(amb)
            }),
            "degC",
            text(
                "Kullanıcı girdisi; düzenleyici eklem sıcaklığı tahmini için ortam sıcaklığı",
                "User input; ambient temperature used for regulator junction temperature estimate",
            ),
        ));
    }

    if model.sources.iter().any(|s| s.battery.is_some()) {
        out.push(item(
            "battery_model",
            None,
            "",
            text(
                "Pil ömrü kullanıcı kapasitesi, kullanılabilir oran ve yük profili üzerinden sabit \
                 ortalama akım/güçle hesaplanır; Peukert etkisi, sıcaklık kaybı ve yaşlanma yok",
                "Battery runtime uses user capacity, usable fraction, and duty-profile average \
                 current/power; Peukert effect, temperature derating, and aging are not modelled",
            ),
        ));
    }

    out.push(item(
        "interval_evaluation",
        None,
        "",
        if grouped_corners {
            text(
                format!(
                    ">{EXACT_CORNER_MAX_DIMS} belirsiz aralık için 6 fiziksel eksen uçlarında \
                     çözüldü; aynı eksendeki aralıklar birlikte değiştirildi, karışık köşeler \
                     denenmedi. Akım, güç, kayıp, bunların marjları, sıcaklık ve pil ömrü \
                     garantili sınır değildir; gerçek en kötü durum daha kötü olabilir. Yalnız \
                     düğüm gerilimleri ve bırakma gerilimi marjları kesin aralık sınırıdır"
                ),
                format!(
                    "Solved at grouped 6-axis extreme corners for >{EXACT_CORNER_MAX_DIMS} active \
                     intervals; intervals on one axis move together and mixed corners were not \
                     tried. Currents, powers, losses, their margins, temperatures, and battery \
                     life are not guaranteed bounds; the true worst case can be worse. Only node \
                     voltages and dropout margins are exact interval bounds"
                ),
            )
        } else {
            text(
                "Belirsiz girdi aralıklarının tüm köşe bileşimleri çözüldü",
                "Solved across all exact corner combinations of active input intervals",
            )
        },
    ));
    out
}

/// Solves a power tree and optional battery runtime profile.
pub fn simulate_power_tree(cfg: &PowerTreeConfig) -> Result<PowerTreeResult, Vec<DfError>> {
    let model = parse_model(cfg)?;
    let (corners, grouped_corners) = build_corners(&model);
    let solved: Vec<CaseSolve> = corners
        .iter()
        .map(|c| solve_corner(&model, c, None))
        .collect();

    let mut warnings = Vec::new();
    let mut violations = Vec::new();

    if grouped_corners {
        warnings.push(text(
            "8'den fazla aralık girdisi olduğu için gruplanmış uç köşeler kullanıldı; akım, güç ve \
             pil ömrü aralıkları garantili sınır değildir, gerçek en kötü durum daha kötü olabilir.",
            "More than 8 interval inputs were provided; grouped extreme corners were evaluated. \
             Current, power, and battery life ranges are not guaranteed bounds; the true worst \
             case can be worse.",
        ));
    }

    // Sources summary
    let mut sources = Vec::with_capacity(model.sources.len());
    for (si, s) in model.sources.iter().enumerate() {
        let voltage_v = span_of(solved.iter().map(|c| c.source_v[si]));
        let current_a = span_of(solved.iter().map(|c| c.source_i[si]));
        let power_w = span_of(solved.iter().map(|c| c.source_p[si]));
        let current_margin_a = [
            s.max_current_a - current_a[1],
            s.max_current_a - current_a[0],
        ];
        let utilization_frac = [
            current_a[0] / s.max_current_a,
            current_a[1] / s.max_current_a,
        ];
        let power_margin_w = s.max_power_w.map(|mp| [mp - power_w[1], mp - power_w[0]]);

        if current_margin_a[0] < 0.0 {
            violations.push(PowerViolation {
                node_id: s.id.clone(),
                code: "OVERCURRENT",
                margin: current_margin_a[0],
                unit: "A",
                message: text(
                    format!(
                        "Kaynak '{}' akımı ({:.4} A) üst sınırı ({:.4} A) aşıyor",
                        s.id, current_a[1], s.max_current_a
                    ),
                    format!(
                        "Source '{}' current ({:.4} A) exceeds max rating ({:.4} A)",
                        s.id, current_a[1], s.max_current_a
                    ),
                ),
            });
        }
        if let (Some(mp), Some(pm)) = (s.max_power_w, power_margin_w) {
            if pm[0] < 0.0 {
                violations.push(PowerViolation {
                    node_id: s.id.clone(),
                    code: "OVERPOWER",
                    margin: pm[0],
                    unit: "W",
                    message: text(
                        format!(
                            "Kaynak '{}' gücü ({:.4} W) üst sınırı ({mp:.4} W) aşıyor",
                            s.id, power_w[1]
                        ),
                        format!(
                            "Source '{}' power ({:.4} W) exceeds max rating ({mp:.4} W)",
                            s.id, power_w[1]
                        ),
                    ),
                });
            }
        }

        sources.push(PowerSourceResult {
            id: s.id.clone(),
            label: s.label.clone(),
            voltage_v,
            current_a,
            max_current_a: s.max_current_a,
            current_margin_a,
            utilization_frac,
            power_w,
            power_margin_w,
        });
    }

    // Regulators summary
    let mut regulators = Vec::with_capacity(model.regulators.len());
    for (ri, r) in model.regulators.iter().enumerate() {
        let vin_v = span_of(solved.iter().map(|c| c.reg_vin[ri]));
        let vout_v = span_of(solved.iter().map(|c| c.reg_vout[ri]));
        let input_current_a = span_of(solved.iter().map(|c| c.reg_i_in[ri]));
        let output_current_a = span_of(solved.iter().map(|c| c.reg_i_out[ri]));
        let input_power_w = span_of(solved.iter().map(|c| c.reg_p_in[ri]));
        let output_power_w = span_of(solved.iter().map(|c| c.reg_p_out[ri]));
        let loss_w = span_of(solved.iter().map(|c| c.reg_loss[ri]));
        let line_loss_w = span_of(solved.iter().map(|c| c.reg_line_loss[ri]));
        let efficiency = opt_span_of(solved.iter().map(|c| c.reg_eff[ri]));
        let current_margin_a = [
            r.max_current_a - output_current_a[1],
            r.max_current_a - output_current_a[0],
        ];
        let utilization_frac = [
            output_current_a[0] / r.max_current_a,
            output_current_a[1] / r.max_current_a,
        ];

        // Exact independent-interval dropout / headroom margin
        let dropout_margin_v = match r.kind {
            RegulatorKind::Ldo | RegulatorKind::Buck => {
                let vdo = r.dropout_v.unwrap_or([0.0, 0.0]);
                Some([vin_v[0] - vout_v[1] - vdo[1], vin_v[1] - vout_v[0] - vdo[0]])
            }
            RegulatorKind::Boost => Some([vout_v[0] - vin_v[1], vout_v[1] - vin_v[0]]),
            RegulatorKind::BuckBoost => None,
        };

        let temp_rise_c = r
            .theta_ja_k_w
            .map(|th| [loss_w[0] * th[0], loss_w[1] * th[1]]);
        let junction_temp_c = match (temp_rise_c, model.ambient_c) {
            (Some(dt), Some(amb)) => Some([amb[0] + dt[0], amb[1] + dt[1]]),
            _ => None,
        };

        if current_margin_a[0] < 0.0 {
            violations.push(PowerViolation {
                node_id: r.id.clone(),
                code: "OVERCURRENT",
                margin: current_margin_a[0],
                unit: "A",
                message: text(
                    format!(
                        "Düzenleyici '{}' çıkış akımı ({:.4} A) üst sınırı ({:.4} A) aşıyor",
                        r.id, output_current_a[1], r.max_current_a
                    ),
                    format!(
                        "Regulator '{}' output current ({:.4} A) exceeds max rating ({:.4} A)",
                        r.id, output_current_a[1], r.max_current_a
                    ),
                ),
            });
        }
        if let Some(dm) = dropout_margin_v {
            if dm[0] < 0.0 {
                let (code, msg) = match r.kind {
                    RegulatorKind::Boost => (
                        "BOOST_VIN_EXCEEDS_VOUT",
                        text(
                            format!(
                                "Yükseltici '{}' giriş gerilimi ({:.3} V) çıkış gerilimini ({:.3} V) aşıyor",
                                r.id, vin_v[1], vout_v[0]
                            ),
                            format!(
                                "Boost regulator '{}' input voltage ({:.3} V) exceeds output voltage ({:.3} V)",
                                r.id, vin_v[1], vout_v[0]
                            ),
                        ),
                    ),
                    _ => (
                        "DROPOUT",
                        text(
                            format!(
                                "Düzenleyici '{}' bırakma gerilimi marjı negatif ({:.4} V)",
                                r.id, dm[0]
                            ),
                            format!(
                                "Regulator '{}' has negative dropout headroom ({:.4} V)",
                                r.id, dm[0]
                            ),
                        ),
                    ),
                };
                violations.push(PowerViolation {
                    node_id: r.id.clone(),
                    code,
                    margin: dm[0],
                    unit: "V",
                    message: msg,
                });
            }
        }
        if let Some(min_vin) = r.min_vin_v {
            let m = vin_v[0] - min_vin;
            if m < 0.0 {
                violations.push(PowerViolation {
                    node_id: r.id.clone(),
                    code: "VIN_BELOW_MIN",
                    margin: m,
                    unit: "V",
                    message: text(
                        format!(
                            "Düzenleyici '{}' giriş gerilimi ({:.3} V) alt sınırın ({min_vin:.3} V) altında",
                            r.id, vin_v[0]
                        ),
                        format!(
                            "Regulator '{}' input voltage ({:.3} V) is below min_vin_v ({min_vin:.3} V)",
                            r.id, vin_v[0]
                        ),
                    ),
                });
            }
        }
        if let Some(max_vin) = r.max_vin_v {
            let m = max_vin - vin_v[1];
            if m < 0.0 {
                violations.push(PowerViolation {
                    node_id: r.id.clone(),
                    code: "VIN_ABOVE_MAX",
                    margin: m,
                    unit: "V",
                    message: text(
                        format!(
                            "Düzenleyici '{}' giriş gerilimi ({:.3} V) üst sınırın ({max_vin:.3} V) üstünde",
                            r.id, vin_v[1]
                        ),
                        format!(
                            "Regulator '{}' input voltage ({:.3} V) exceeds max_vin_v ({max_vin:.3} V)",
                            r.id, vin_v[1]
                        ),
                    ),
                });
            }
        }

        regulators.push(PowerRegulatorResult {
            id: r.id.clone(),
            upstream: r.upstream_id.clone(),
            label: r.label.clone(),
            refdes: r.refdes.clone(),
            kind: r.kind,
            vin_v,
            vout_v,
            input_current_a,
            output_current_a,
            max_current_a: r.max_current_a,
            current_margin_a,
            utilization_frac,
            input_power_w,
            output_power_w,
            loss_w,
            line_loss_w,
            efficiency,
            dropout_margin_v,
            temp_rise_c,
            junction_temp_c,
        });
    }

    // Loads summary
    let mut loads = Vec::with_capacity(model.loads.len());
    for (li, l) in model.loads.iter().enumerate() {
        let voltage_v = span_of(solved.iter().map(|c| c.load_v[li]));
        let current_a = span_of(solved.iter().map(|c| c.load_i[li]));
        let power_w = span_of(solved.iter().map(|c| c.load_p[li]));
        let line_loss_w = span_of(solved.iter().map(|c| c.load_line_loss[li]));
        let undervoltage_margin_v = l
            .min_voltage_v
            .map(|mn| [voltage_v[0] - mn, voltage_v[1] - mn]);
        let overvoltage_margin_v = l
            .max_voltage_v
            .map(|mx| [mx - voltage_v[1], mx - voltage_v[0]]);

        if let (Some(mn), Some(um)) = (l.min_voltage_v, undervoltage_margin_v) {
            if um[0] < 0.0 {
                violations.push(PowerViolation {
                    node_id: l.id.clone(),
                    code: "LOAD_UNDERVOLTAGE",
                    margin: um[0],
                    unit: "V",
                    message: text(
                        format!(
                            "Yük '{}' gerilimi ({:.3} V) alt sınırın ({mn:.3} V) altında",
                            l.id, voltage_v[0]
                        ),
                        format!(
                            "Load '{}' voltage ({:.3} V) is below min_voltage_v ({mn:.3} V)",
                            l.id, voltage_v[0]
                        ),
                    ),
                });
            }
        }
        if let (Some(mx), Some(om)) = (l.max_voltage_v, overvoltage_margin_v) {
            if om[0] < 0.0 {
                violations.push(PowerViolation {
                    node_id: l.id.clone(),
                    code: "LOAD_OVERVOLTAGE",
                    margin: om[0],
                    unit: "V",
                    message: text(
                        format!(
                            "Yük '{}' gerilimi ({:.3} V) üst sınırın ({mx:.3} V) üstünde",
                            l.id, voltage_v[1]
                        ),
                        format!(
                            "Load '{}' voltage ({:.3} V) exceeds max_voltage_v ({mx:.3} V)",
                            l.id, voltage_v[1]
                        ),
                    ),
                });
            }
        }

        loads.push(PowerLoadResult {
            id: l.id.clone(),
            upstream: l.upstream_id.clone(),
            label: l.label.clone(),
            refdes: l.refdes.clone(),
            voltage_v,
            current_a,
            power_w,
            line_loss_w,
            undervoltage_margin_v,
            overvoltage_margin_v,
        });
    }

    // Battery runtime over user-provided duty profiles
    let mut batteries = Vec::new();
    for (si, s) in model.sources.iter().enumerate() {
        let Some(bat) = &s.battery else { continue };
        let n_states = bat.states.len();
        let mut state_i_min = vec![f64::INFINITY; n_states];
        let mut state_i_max = vec![f64::NEG_INFINITY; n_states];
        let mut state_p_min = vec![f64::INFINITY; n_states];
        let mut state_p_max = vec![f64::NEG_INFINITY; n_states];
        let mut avg_i_lo = f64::INFINITY;
        let mut avg_i_hi = f64::NEG_INFINITY;
        let mut avg_p_lo = f64::INFINITY;
        let mut avg_p_hi = f64::NEG_INFINITY;
        let mut max_bal = 0.0_f64;

        for c in &corners {
            let mut corner_i_avg = 0.0_f64;
            let mut corner_p_avg = 0.0_f64;
            for (ki, st) in bat.states.iter().enumerate() {
                let res = solve_corner(&model, c, Some(st));
                max_bal = max_bal.max(res.power_balance_rel);
                let ii = res.source_i[si];
                let pp = res.source_p[si];
                state_i_min[ki] = state_i_min[ki].min(ii);
                state_i_max[ki] = state_i_max[ki].max(ii);
                state_p_min[ki] = state_p_min[ki].min(pp);
                state_p_max[ki] = state_p_max[ki].max(pp);
                corner_i_avg += st.duty_fraction * ii;
                corner_p_avg += st.duty_fraction * pp;
            }
            avg_i_lo = avg_i_lo.min(corner_i_avg);
            avg_i_hi = avg_i_hi.max(corner_i_avg);
            avg_p_lo = avg_p_lo.min(corner_p_avg);
            avg_p_hi = avg_p_hi.max(corner_p_avg);
        }

        let avg_current_a = [
            avg_i_lo + bat.self_discharge_a[0],
            avg_i_hi + bat.self_discharge_a[1],
        ];
        let avg_power_w = [
            avg_p_lo + bat.self_discharge_a[0] * s.voltage_v[0],
            avg_p_hi + bat.self_discharge_a[1] * s.voltage_v[1],
        ];
        let usable_capacity_mah = [
            bat.capacity_mah[0] * bat.usable_fraction[0],
            bat.capacity_mah[1] * bat.usable_fraction[1],
        ];

        let charge_runtime_h = if avg_current_a[0] > 0.0 {
            Some([
                (usable_capacity_mah[0] * 1.0e-3) / avg_current_a[1],
                (usable_capacity_mah[1] * 1.0e-3) / avg_current_a[0],
            ])
        } else {
            warnings.push(text(
                format!(
                    "Pil '{}' için ortalama akım alt sınırı 0 A; yük tabanlı ömür üst sınırı tanımsız.",
                    s.id
                ),
                format!(
                    "Average current lower bound for battery '{}' is 0 A; charge runtime is unbounded.",
                    s.id
                ),
            ));
            None
        };

        let energy_runtime_h = match bat.energy_wh {
            Some(ewh) if avg_power_w[0] > 0.0 => Some([
                (ewh[0] * bat.usable_fraction[0]) / avg_power_w[1],
                (ewh[1] * bat.usable_fraction[1]) / avg_power_w[0],
            ]),
            _ => None,
        };

        let states = bat
            .states
            .iter()
            .enumerate()
            .map(|(ki, st)| BatteryStateResult {
                name: st.name.clone(),
                duty_fraction: st.duty_fraction,
                current_a: [state_i_min[ki], state_i_max[ki]],
                power_w: [state_p_min[ki], state_p_max[ki]],
            })
            .collect();

        if !bat.has_self_discharge {
            warnings.push(text(
                format!(
                    "Pil '{}' için kendi kendine deşarj akımı girilmedi (0 A sayıldı).",
                    s.id
                ),
                format!(
                    "No self-discharge current was provided for battery '{}' (treated as 0 A).",
                    s.id
                ),
            ));
        }

        batteries.push(BatteryLifeResult {
            source_id: s.id.clone(),
            usable_capacity_mah,
            avg_current_a,
            avg_power_w,
            charge_runtime_h,
            energy_runtime_h,
            states,
            max_power_balance_rel: max_bal,
        });
    }

    // Totals and per-case conservation records
    let source_power_w = span_of(solved.iter().map(|c| c.total_source_w));
    let load_power_w = span_of(solved.iter().map(|c| c.total_load_w));
    let regulator_loss_w = span_of(solved.iter().map(|c| c.total_reg_loss_w));
    let line_loss_w = span_of(solved.iter().map(|c| c.total_line_loss_w));
    let total_loss_w = span_of(
        solved
            .iter()
            .map(|c| c.total_reg_loss_w + c.total_line_loss_w),
    );
    let system_efficiency = opt_span_of(solved.iter().map(|c| {
        if c.total_source_w > 0.0 {
            Some(c.total_load_w / c.total_source_w)
        } else {
            None
        }
    }));

    let cases: Vec<PowerTreeCase> = solved
        .into_iter()
        .map(|c| PowerTreeCase {
            source_power_w: c.total_source_w,
            load_power_w: c.total_load_w,
            regulator_loss_w: c.total_reg_loss_w,
            line_loss_w: c.total_line_loss_w,
            current_balance_rel: c.current_balance_rel,
            power_balance_rel: c.power_balance_rel,
        })
        .collect();

    Ok(PowerTreeResult {
        schema: POWER_TREE_SIM_SCHEMA,
        validation: text("ölçümle doğrulanmadı", "not validated by measurement"),
        assumptions: build_assumptions(&model, grouped_corners),
        warnings,
        violations,
        sources,
        regulators,
        loads,
        batteries,
        totals: PowerTotals {
            source_power_w,
            load_power_w,
            regulator_loss_w,
            line_loss_w,
            total_loss_w,
            system_efficiency,
        },
        cases,
    })
}

/// Body of `POST /api/pcb/sim/power-tree`: parses JSON and solves the power tree.
/// Malformed JSON gives [`ErrorKind::BadRequest`]; missing or invalid inputs give
/// [`ErrorKind::Invalid`] with a field path.
pub fn handle_power_tree_request(body: &str) -> Result<PowerTreeResult, Vec<DfError>> {
    let req: PowerTreeRequest = serde_json::from_str(body).map_err(|e| {
        vec![DfError::new(
            ErrorKind::BadRequest,
            format!("invalid /api/pcb/sim/power-tree JSON: {e}"),
        )]
    })?;
    simulate_power_tree(&req.config)
}
