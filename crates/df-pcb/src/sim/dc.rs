//! DC voltage drop in the copper of one net.
//!
//! Each copper layer is a two-dimensional conducting sheet built from the true track, pad, and zone
//! fill outlines; via and plated-hole barrels are lumped plating resistances between layers. The
//! caller picks the source pads (with a voltage) and the load pads (with a current). Nothing is
//! assumed silently: a missing input is an error that starts with `eksik girdi`, and every value
//! used is listed in [`DcResult::assumptions`].
//!
//! Load currents, temperature, and plating may be intervals. The model is linear in the load
//! currents and every transfer resistance is non-negative, so the voltage bounds over the current
//! and temperature intervals are exact at the interval corners that are solved here.

use super::dc_grid::{
    node_count, sheets_bbox, Contact, Grid, Shape, Sheet, SolveError, BYTES_PER_NODE,
    MAX_GRID_NODES,
};
use crate::board::copper_layer_spans;
use crate::doc::{sample_arc_points, PcbDoc};
use crate::footprint::PadKind;
use crate::model::is_ground;
use crate::parasitics::{copper_resistivity_ohm_m, COPPER_REF_TEMP_C, COPPER_TEMP_COEFF_PER_K};
use crate::zone::{extract_world_pads, ZoneFillConfig};
use df_core::{DfError, ErrorKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::f64::consts::PI;

pub const DC_SIM_SCHEMA: &str = "detforge.pcb-sim-dc/v1";
/// Node budget of the automatic pitch (an explicit pitch may use up to `MAX_GRID_NODES`).
const AUTO_GRID_NODES: usize = 250_000;
/// Automatic pitch: cells across the narrowest feature.
const AUTO_CELLS_PER_FEATURE: f64 = 8.0;
/// Lower end of the automatic pitch `[mm]`, far below any real feature: the search for a pitch
/// within the node budget has to start above zero to end.
const AUTO_PITCH_MIN_MM: f64 = 1e-6;
/// Fewer cells than this across the narrowest feature raises a warning.
const MIN_CELLS_PER_FEATURE: f64 = 4.0;
const ARC_STEPS: usize = 64;
/// Lower end of the linear copper resistivity law `[degC]`, as in `copper_resistivity_ohm_m`.
pub(crate) const MIN_COPPER_TEMP_C: f64 = -200.0;
pub(crate) const MAX_TERMINALS: usize = 500;
const MAX_MAP_CELLS: usize = 250_000;

/// A single value or a `[min, max]` interval.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Range {
    Value(f64),
    Interval([f64; 2]),
}

impl Range {
    pub fn bounds(self) -> [f64; 2] {
        match self {
            Self::Value(v) => [v, v],
            Self::Interval(b) => b,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DcSource {
    /// `refdes.pad`
    pub pad: String,
    #[serde(default)]
    pub voltage_v: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DcLoad {
    /// `refdes.pad`
    pub pad: String,
    /// Current leaving the net at this pad `[A]`; negative for current fed into the net (the usual
    /// case on a ground net).
    #[serde(default)]
    pub current_a: Option<Range>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DcConfig {
    pub net: String,
    pub sources: Vec<DcSource>,
    pub loads: Vec<DcLoad>,
    /// Uniform copper temperature `[degC]`.
    pub temperature_c: Option<Range>,
    /// Barrel plating thickness of vias and plated holes `[mm]`; needed only when the net has them.
    pub via_plating_mm: Option<Range>,
    /// Grid pitch `[mm]`; chosen from the narrowest feature when absent.
    pub grid_pitch_mm: Option<f64>,
    /// Return per-layer maps with at most this many cells each (no maps when absent).
    pub map_cells: Option<usize>,
}

/// Request body of `POST /api/pcb/sim/dc`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DcRequest {
    pub doc: PcbDoc,
    #[serde(default)]
    pub config: DcConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Text {
    pub tr: String,
    pub en: String,
}

pub(crate) fn text(tr: impl Into<String>, en: impl Into<String>) -> Text {
    Text {
        tr: tr.into(),
        en: en.into(),
    }
}

/// Translates common provenance tags between TR and EN while preserving free-form citations.
pub(crate) fn localize_source_tag(source: &str) -> Text {
    let s = source.trim();
    let key: String = s
        .to_lowercase()
        .chars()
        .filter(|&c| c != '\u{307}')
        .collect();
    match key.as_str() {
        "illustrative" | "example" | "temsilî" | "temsili" | "örnek" | "ornek" => {
            text("temsilî", "illustrative")
        }
        "datasheet" | "veri sayfası" | "veri sayfasi" => text("veri sayfası", "datasheet"),
        "user" | "kullanıcı" | "kullanici" => text("kullanıcı", "user"),
        "measurement" | "measured" | "ölçüm" | "olcum" => text("ölçüm", "measurement"),
        "catalog" | "katalog" => text("katalog", "catalog"),
        "assumption" | "varsayım" | "varsayim" => text("varsayım", "assumption"),
        _ => text(s, s),
    }
}

/// One value or modelling choice behind the result.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcAssumption {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Range>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub unit: &'static str,
    pub note: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcSourceResult {
    pub pad: String,
    pub voltage_v: f64,
    /// Current entering the net here `[A]`, `[min, max]` over the solved cases.
    pub current_a: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcLoadResult {
    pub pad: String,
    pub current_a: [f64; 2],
    pub voltage_v: [f64; 2],
    /// First source voltage minus the voltage at this pad `[mV]`. With sources at different
    /// voltages this also holds the source difference, and a warning names the reference.
    pub drop_mv: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcViaResult {
    /// Via id, or `refdes.pad` for a plated hole.
    pub id: String,
    pub from: String,
    pub to: String,
    pub resistance_mohm: f64,
    /// Current from `from` to `to` `[A]`.
    pub current_a: f64,
    pub power_w: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcLayerResult {
    pub layer: String,
    pub thickness_mm: f64,
    pub sheet_resistance_mohm_sq: f64,
    pub power_w: f64,
    /// Largest current density in the layer `[A/mm^2]`.
    pub max_density_a_mm2: f64,
    /// 99th percentile over the copper nodes that carry current `[A/mm^2]`.
    pub p99_density_a_mm2: f64,
}

/// One solved combination of interval ends.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcCase {
    pub temperature_c: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via_plating_mm: Option<f64>,
    pub load_current_a: Vec<f64>,
    pub load_voltage_v: Vec<f64>,
    pub source_current_a: Vec<f64>,
    pub net_min_v: f64,
    pub net_max_v: f64,
    /// Heat in copper sheets and barrels `[W]`.
    pub copper_power_w: f64,
    pub layers: Vec<DcLayerResult>,
    pub vias: Vec<DcViaResult>,
    /// `|sum(source) - sum(load)|` over the largest terminal current sum.
    pub current_balance_rel: f64,
    /// `|sum(I V) at the terminals - copper_power_w| / copper_power_w`.
    pub power_balance_rel: f64,
    pub solver_iterations: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcMesh {
    pub pitch_mm: f64,
    pub nodes: usize,
    pub unknowns: usize,
    pub node_limit: usize,
    pub memory_estimate_mb: f64,
    pub narrowest_feature_mm: f64,
    /// Largest change of a load voltage between twice the pitch and this pitch, relative to the
    /// largest difference between that voltage and a source; absent when the coarse grid could not
    /// be solved or there is no drop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coarse_grid_change_rel: Option<f64>,
}

/// Layer map of the last case (highest resistance and current): row by row from `y0`, `null` where
/// there is no connected copper. The sum of `power_w` is the heat of the layer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcMap {
    pub layer: String,
    pub x0_mm: f64,
    pub y0_mm: f64,
    pub cell_mm: f64,
    pub nx: usize,
    pub ny: usize,
    pub voltage_v: Vec<Option<f64>>,
    pub density_a_mm2: Vec<Option<f32>>,
    pub power_w: Vec<Option<f32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DcResult {
    pub schema: &'static str,
    pub net: String,
    pub validation: Text,
    pub assumptions: Vec<DcAssumption>,
    pub warnings: Vec<Text>,
    pub sources: Vec<DcSourceResult>,
    pub loads: Vec<DcLoadResult>,
    pub copper_power_w: [f64; 2],
    pub mesh: DcMesh,
    pub cases: Vec<DcCase>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub maps: Vec<DcMap>,
}

struct Barrel {
    id: String,
    center_mm: [f64; 2],
    drill_mm: f64,
    length_mm: f64,
    /// Conductivity at 20 degC `[S/m]`.
    sigma: f64,
    /// Contact indices.
    ends: [usize; 2],
    layers: [usize; 2],
}

impl Barrel {
    /// Resistance at 20 degC `[ohm]`; plating thicker than the hole radius fills the hole.
    fn resistance(&self, plating_mm: f64) -> f64 {
        let t = plating_mm.min(0.5 * self.drill_mm);
        let area_mm2 = PI * t * (self.drill_mm - t);
        1e3 * self.length_mm / (self.sigma * area_mm2)
    }
}

struct Model {
    net: String,
    layer_names: Vec<String>,
    /// Stackup copper index of each sheet.
    sheet_layer: Vec<usize>,
    thickness_mm: Vec<f64>,
    sheets: Vec<Sheet>,
    /// Sources, then loads, then barrel ends.
    contacts: Vec<Contact>,
    barrels: Vec<Barrel>,
    narrowest_mm: f64,
}

pub(crate) fn missing(path: impl Into<String>) -> DfError {
    let path = path.into();
    DfError::invalid(
        path.clone(),
        format!("eksik girdi: {path} (missing input: {path})"),
    )
}

pub(crate) fn check_range(
    path: &str,
    value: Option<Range>,
    lo: f64,
    hi: f64,
    issues: &mut Vec<DfError>,
) -> [f64; 2] {
    let Some(r) = value else {
        issues.push(missing(path));
        return [f64::NAN; 2];
    };
    let b = r.bounds();
    if !b.iter().all(|v| v.is_finite() && (lo..=hi).contains(v)) || b[0] > b[1] {
        issues.push(DfError::invalid(
            path,
            format!("must be a value or ascending [min, max] in [{lo}, {hi}] (got {b:?})"),
        ));
    }
    b
}

/// Copper sizes set the pitch, and `f64::min` would silently skip a NaN.
fn check_size(path: String, v: f64, issues: &mut Vec<DfError>) {
    if !(v.is_finite() && v > 0.0) {
        let msg = format!("must be finite and > 0 mm (got {v})");
        issues.push(DfError::invalid(path, msg));
    }
}

/// Net names match without case; `0` and `GND` are the same net.
pub(crate) fn same_net(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    a.eq_ignore_ascii_case(b) || (is_ground(a) && is_ground(b))
}

fn build_model(doc: &PcbDoc, cfg: &DcConfig) -> Result<Model, Vec<DfError>> {
    let stackup = &doc.board.stackup;
    let layer_names = stackup.copper_layer_names();
    let spans = copper_layer_spans(&stackup.to_stackup_config(None));
    let wanted = cfg.net.trim();
    let same = |n: &str| same_net(n, wanted);
    let net = doc
        .nets
        .iter()
        .find(|n| n.name.trim().eq_ignore_ascii_case(wanted))
        .or_else(|| doc.nets.iter().find(|n| same(&n.name)))
        .map(|n| n.name.trim().to_string())
        .ok_or_else(|| {
            let names: Vec<&str> = doc.nets.iter().map(|n| n.name.as_str()).collect();
            vec![DfError::invalid(
                "config.net",
                format!("net '{wanted}' not found; nets: {}", names.join(", ")),
            )]
        })?;

    let mut layer_shapes: Vec<Vec<Shape>> = vec![Vec::new(); layer_names.len()];
    let mut narrowest = f64::INFINITY;
    let mut issues = Vec::new();

    for (i, t) in doc.tracks.iter().enumerate().filter(|(_, t)| same(&t.net)) {
        let Some(l) = stackup.copper_index(&t.layer) else {
            issues.push(DfError::invalid(
                format!("tracks[{i}].layer"),
                format!("layer '{}' not found in stackup", t.layer),
            ));
            continue;
        };
        let pts = match t.arc_mid {
            Some(mid) => match sample_arc_points(t.a, mid, t.b, ARC_STEPS) {
                Ok(pts) => pts,
                Err(e) => {
                    issues.push(DfError::invalid(format!("tracks[{i}].arc_mid"), e));
                    continue;
                }
            },
            None => vec![t.a, t.b],
        };
        check_size(format!("tracks[{i}].width"), t.width, &mut issues);
        narrowest = narrowest.min(t.width);
        layer_shapes[l].extend(pts.windows(2).map(|w| Shape::Capsule {
            a: w[0],
            b: w[1],
            r: 0.5 * t.width,
        }));
    }
    for (i, z) in doc.zones.iter().enumerate().filter(|(_, z)| same(&z.net)) {
        check_size(format!("zones[{i}].min_width"), z.min_width, &mut issues);
        let Some(l) = stackup.copper_index(&z.layer) else {
            issues.push(DfError::invalid(
                format!("zones[{i}].layer"),
                format!("layer '{}' not found in stackup", z.layer),
            ));
            continue;
        };
        let Some(fill) = &z.fill else {
            issues.push(missing(format!("zones[{i}].fill")));
            continue;
        };
        if !fill.is_empty() {
            narrowest = narrowest.min(z.min_width);
        }
        layer_shapes[l].extend(
            fill.iter()
                .filter(|p| p.len() >= 3)
                .map(|p| Shape::Poly(p.clone())),
        );
    }

    // Terminals and plated holes
    let pads: Vec<_> = extract_world_pads(doc, &layer_names)?
        .into_iter()
        .filter(|p| p.kind != PadKind::NpThruHole && same(&p.net_lc))
        .collect();
    let terminals: Vec<&str> = cfg
        .sources
        .iter()
        .map(|s| s.pad.trim())
        .chain(cfg.loads.iter().map(|l| l.pad.trim()))
        .collect();
    let mut contacts: Vec<Contact> = vec![Contact { shapes: Vec::new() }; terminals.len()];
    // (id, center, drill, copper layers from top to bottom)
    let mut holes: Vec<(String, [f64; 2], f64, Vec<usize>)> = Vec::new();
    for p in &pads {
        check_size(format!("{}.w", p.label), p.w, &mut issues);
        check_size(format!("{}.h", p.label), p.h, &mut issues);
        narrowest = narrowest.min(p.w.min(p.h));
        let mut layers: Vec<usize> = p
            .layers
            .iter()
            .filter_map(|l| stackup.copper_index(l))
            .collect();
        layers.sort_unstable();
        layers.dedup();
        let shape = Shape::Pad(Box::new(p.clone()));
        for &l in &layers {
            layer_shapes[l].push(shape.clone());
        }
        if let Some(t) = terminals.iter().position(|t| *t == p.label) {
            contacts[t]
                .shapes
                .extend(layers.iter().map(|&l| (l, shape.clone())));
        } else if p.kind == PadKind::ThruHole && layers.len() > 1 {
            match p.drill {
                Some(d) => {
                    check_size(format!("{}.drill", p.label), d, &mut issues);
                    holes.push((p.label.clone(), [p.x, p.y], d, layers));
                }
                None => issues.push(missing(format!("{}.drill", p.label))),
            }
        }
    }
    let known = || {
        let names: BTreeSet<&str> = pads.iter().map(|p| p.label.as_str()).collect();
        names.into_iter().collect::<Vec<_>>().join(", ")
    };
    for (t, name) in terminals.iter().enumerate() {
        if contacts[t].shapes.is_empty() {
            let path = match t.checked_sub(cfg.sources.len()) {
                None => format!("config.sources[{t}].pad"),
                Some(k) => format!("config.loads[{k}].pad"),
            };
            issues.push(if terminals[..t].contains(name) {
                DfError::invalid(path, format!("pad '{name}' is used twice"))
            } else {
                let msg = format!("pad '{name}' is not on net '{net}'; pads: {}", known());
                DfError::invalid(path, msg)
            });
        }
    }
    for (i, v) in doc.vias.iter().enumerate().filter(|(_, v)| same(&v.net)) {
        let (Some(a), Some(b)) = (stackup.copper_index(&v.from), stackup.copper_index(&v.to))
        else {
            issues.push(DfError::invalid(
                format!("vias[{i}]"),
                "via layers not found in stackup",
            ));
            continue;
        };
        check_size(format!("vias[{i}].drill"), v.drill, &mut issues);
        check_size(format!("vias[{i}].dia"), v.dia, &mut issues);
        let layers: Vec<usize> = (a.min(b)..=a.max(b)).collect();
        for &l in &layers {
            layer_shapes[l].push(Shape::Disc {
                c: [v.x, v.y],
                r: 0.5 * v.dia,
            });
        }
        holes.push((v.id.clone(), [v.x, v.y], v.drill, layers));
    }

    // Keep only layers with copper of this net
    let sheet_layer: Vec<usize> = (0..layer_names.len())
        .filter(|&l| !layer_shapes[l].is_empty())
        .collect();
    let sheet_of = |l: usize| sheet_layer.iter().position(|&s| s == l).unwrap_or(0);
    let mut sigma = vec![f64::NAN; layer_names.len()];
    for &l in &sheet_layer {
        match spans[l].conductivity_s_m {
            Some(s) if s.is_finite() && s > 0.0 => sigma[l] = s,
            Some(s) => issues.push(DfError::invalid(
                format!("board.stackup.{}.conductivity_s_m", layer_names[l]),
                format!("must be > 0 (got {s})"),
            )),
            None => issues.push(missing(format!(
                "board.stackup.{}.conductivity_s_m",
                layer_names[l]
            ))),
        }
    }
    for c in &mut contacts {
        for s in &mut c.shapes {
            s.0 = sheet_of(s.0);
        }
    }
    let mut barrels = Vec::new();
    for (id, c, drill, layers) in holes {
        narrowest = narrowest.min(drill);
        let first = contacts.len();
        contacts.extend(layers.iter().map(|&l| Contact {
            shapes: vec![(sheet_of(l), Shape::Disc { c, r: 0.5 * drill })],
        }));
        let mid = |l: usize| 0.5 * (spans[l].z_bottom_mm + spans[l].z_top_mm);
        barrels.extend(layers.windows(2).enumerate().map(|(k, w)| Barrel {
            id: id.clone(),
            center_mm: c,
            drill_mm: drill,
            length_mm: (mid(w[0]) - mid(w[1])).abs(),
            sigma: sigma[layers[0]],
            ends: [first + k, first + k + 1],
            layers: [w[0], w[1]],
        }));
    }
    if !issues.is_empty() {
        return Err(issues);
    }
    let thickness_mm: Vec<f64> = sheet_layer.iter().map(|&l| spans[l].thickness_mm).collect();
    let sheets = sheet_layer
        .iter()
        .zip(&thickness_mm)
        .map(|(&l, t)| Sheet {
            sheet_s: sigma[l] * t * 1e-3,
            shapes: std::mem::take(&mut layer_shapes[l]),
        })
        .collect();
    Ok(Model {
        net,
        layer_names,
        sheet_layer,
        thickness_mm,
        sheets,
        contacts,
        barrels,
        narrowest_mm: narrowest,
    })
}

struct Corner {
    temperature_c: f64,
    plating_mm: Option<f64>,
    loads_a: Vec<f64>,
}

fn terminal_error(cfg: &DcConfig, e: SolveError) -> Vec<DfError> {
    let n = cfg.sources.len();
    let name = |c: usize| {
        if c < n {
            (format!("config.sources[{c}].pad"), &cfg.sources[c].pad)
        } else {
            (
                format!("config.loads[{}].pad", c - n),
                &cfg.loads[c - n].pad,
            )
        }
    };
    vec![match e {
        SolveError::Disconnected(c) => {
            let (path, pad) = name(c);
            DfError::invalid(
                path,
                format!("pad '{pad}' is not joined to any source by copper"),
            )
        }
        SolveError::SourcesTouch(c) => {
            let (path, pad) = name(c);
            DfError::invalid(path, format!("pad '{pad}' touches another source pad"))
        }
        SolveError::LoadOnSource(c) => {
            let (path, pad) = name(c);
            DfError::invalid(path, format!("pad '{pad}' touches a source pad"))
        }
        SolveError::NotConverged(r) => DfError::new(
            ErrorKind::Engine,
            format!("DC solver did not converge (relative residual {r:.2e})"),
        ),
    }]
}

fn solve_case(
    model: &Model,
    grid: &Grid,
    cfg: &DcConfig,
    corner: &Corner,
    map_cells: Option<usize>,
) -> Result<(DcCase, Vec<DcMap>, usize), Vec<DfError>> {
    // Uniform temperature scales every conductance by the same factor
    let scale = 1.0
        / copper_resistivity_ohm_m(1.0, corner.temperature_c)
            .map_err(|m| vec![DfError::invalid("config.temperature_c", m)])?;
    let ns = cfg.sources.len();
    // Potentials relative to the first source keep nanovolt drops exact on a high-voltage rail
    let v0 = cfg.sources[0].voltage_v.unwrap_or(f64::NAN);
    let fixed: Vec<(usize, f64)> = cfg
        .sources
        .iter()
        .enumerate()
        .map(|(k, s)| (k, s.voltage_v.unwrap_or(f64::NAN) - v0))
        .collect();
    let drawn: Vec<(usize, f64)> = corner
        .loads_a
        .iter()
        .enumerate()
        .map(|(k, &i)| (ns + k, i))
        .collect();
    let ohm: Vec<f64> = model
        .barrels
        .iter()
        .map(|b| b.resistance(corner.plating_mm.unwrap_or(f64::NAN)) / scale)
        .collect();
    let links: Vec<(usize, usize, f64)> = model
        .barrels
        .iter()
        .zip(&ohm)
        .map(|(b, r)| (b.ends[0], b.ends[1], 1.0 / r))
        .collect();
    let sol = grid
        .solve(&fixed, &drawn, &links, scale)
        .map_err(|e| terminal_error(cfg, e))?;
    let (density, heat, sheet_w) = grid.fields(&sol, scale, &model.thickness_mm);

    let vias: Vec<DcViaResult> = model
        .barrels
        .iter()
        .zip(&ohm)
        .map(|(b, &r)| {
            let du = sol.contact(b.ends[0]) - sol.contact(b.ends[1]);
            let i = if du.is_finite() { du / r } else { 0.0 };
            DcViaResult {
                id: b.id.clone(),
                from: model.layer_names[b.layers[0]].clone(),
                to: model.layer_names[b.layers[1]].clone(),
                resistance_mohm: 1e3 * r,
                current_a: i,
                power_w: i * i * r,
            }
        })
        .collect();
    let per = density.len() / model.sheets.len();
    let layers = (0..model.sheets.len())
        .map(|s| {
            let mut j: Vec<f32> = density[s * per..(s + 1) * per]
                .iter()
                .copied()
                .filter(|&v| v > 0.0)
                .collect();
            let p99 = if j.is_empty() {
                0.0
            } else {
                let k = (j.len() * 99).div_ceil(100) - 1;
                *j.select_nth_unstable_by(k, f32::total_cmp).1
            };
            DcLayerResult {
                layer: model.layer_names[model.sheet_layer[s]].clone(),
                thickness_mm: model.thickness_mm[s],
                sheet_resistance_mohm_sq: 1e3 / (model.sheets[s].sheet_s * scale),
                power_w: sheet_w[s],
                max_density_a_mm2: f64::from(j.iter().copied().fold(0.0, f32::max)),
                p99_density_a_mm2: f64::from(p99),
            }
        })
        .collect();

    let copper_power_w = sheet_w.iter().sum::<f64>() + vias.iter().map(|v| v.power_w).sum::<f64>();
    let load_u: Vec<f64> = drawn.iter().map(|&(c, _)| sol.contact(c)).collect();
    let supplied: f64 = sol.source_a.iter().sum();
    let taken: f64 = corner.loads_a.iter().sum();
    let largest = sol
        .source_a
        .iter()
        .chain(&corner.loads_a)
        .map(|i| i.abs())
        .fold(0.0, f64::max);
    let terminal_w: f64 = fixed
        .iter()
        .zip(&sol.source_a)
        .map(|(f, i)| f.1 * i)
        .sum::<f64>()
        - drawn.iter().zip(&load_u).map(|(d, u)| d.1 * u).sum::<f64>();
    let rel = |a: f64, b: f64| if b > 0.0 { a.abs() / b } else { a.abs() };
    let (u_min, u_max) = sol.range();
    let case = DcCase {
        temperature_c: corner.temperature_c,
        via_plating_mm: corner.plating_mm,
        load_current_a: corner.loads_a.clone(),
        load_voltage_v: load_u.iter().map(|u| v0 + u).collect(),
        current_balance_rel: rel(supplied - taken, largest),
        power_balance_rel: rel(terminal_w - copper_power_w, copper_power_w),
        source_current_a: sol.source_a.clone(),
        net_min_v: v0 + u_min,
        net_max_v: v0 + u_max,
        copper_power_w,
        layers,
        vias,
        solver_iterations: sol.iterations,
    };
    let maps = map_cells.map_or_else(Vec::new, |cells| {
        (0..model.sheets.len())
            .map(|s| {
                let m = grid.map(s, &sol, &density, &heat, cells);
                DcMap {
                    layer: model.layer_names[model.sheet_layer[s]].clone(),
                    x0_mm: m.x0_mm,
                    y0_mm: m.y0_mm,
                    cell_mm: m.cell_mm,
                    nx: m.nx,
                    ny: m.ny,
                    voltage_v: m.u.into_iter().map(|u| u.map(|u| v0 + u)).collect(),
                    density_a_mm2: m.j,
                    power_w: m.heat_w,
                }
            })
            .collect()
    });
    Ok((case, maps, sol.unknowns))
}

fn assumptions(model: &Model, cfg: &DcConfig, filled_here: bool) -> Vec<DcAssumption> {
    let item = |key: &str, value: Option<Range>, unit, note| DcAssumption {
        key: key.to_string(),
        value,
        unit,
        note,
    };
    let mut out = vec![item(
        "temperature_c",
        cfg.temperature_c,
        "degC",
        text(
            "Kullanıcı girdisi; bakırın her yerinde aynı sıcaklık",
            "User input; same temperature everywhere in the copper",
        ),
    )];
    for (sheet, (&l, &t)) in model
        .sheets
        .iter()
        .zip(model.sheet_layer.iter().zip(&model.thickness_mm))
    {
        let name = &model.layer_names[l];
        out.push(item(
            &format!("copper_thickness_mm.{name}"),
            Some(Range::Value(t)),
            "mm",
            text("Belgedeki katman dizilimi", "Stackup of the document"),
        ));
        out.push(item(
            &format!("copper_conductivity_20c.{name}"),
            Some(Range::Value(sheet.sheet_s / (t * 1e-3))),
            "S/m",
            text(
                "Belgedeki katman dizilimi, 20 °C",
                "Stackup of the document, 20 degC",
            ),
        ));
    }
    out.push(item(
        "copper_temperature_coefficient",
        Some(Range::Value(COPPER_TEMP_COEFF_PER_K)),
        "1/K",
        text(
            format!("Doğrusal öz direnç, başvuru {COPPER_REF_TEMP_C} °C"),
            format!("Linear resistivity, reference {COPPER_REF_TEMP_C} degC"),
        ),
    ));
    if !model.barrels.is_empty() {
        out.push(item(
            "via_plating_mm",
            cfg.via_plating_mm,
            "mm",
            text(
                "Kullanıcı girdisi; kovan iletkenliği bağladığı üst katmanınki, boyu katman orta \
                 düzlemleri arası, delik içi dolgu yok",
                "User input; barrel conductivity is that of its upper layer, length is between \
                 layer mid-planes, no hole fill",
            ),
        ));
    }
    out.push(item(
        "terminal_pads",
        None,
        "",
        text(
            "Seçilen pedler eş potansiyel (lehim ve bacak direnci sıfır)",
            "Selected pads are equipotential (no solder or lead resistance)",
        ),
    ));
    out.push(item(
        "excluded",
        None,
        "",
        text(
            "Konnektör, kablo, bileşen ve temas dirençleri hesapta yok; ağı bölen seri bileşenlerin \
             ötesi ayrı ağdır",
            "Connector, cable, component, and contact resistances are not included; copper beyond a \
             series component is another net",
        ),
    ));
    if filled_here {
        out.push(item(
            "zone_fill",
            None,
            "",
            text(
                "Belgede dolgusu olmayan bakır alanlar varsayılan dolgu ayarıyla burada dolduruldu",
                "Copper zones without a stored fill were filled here with the default settings",
            ),
        ));
    }
    out
}

/// Solves the voltage drop described by `cfg` on `doc`.
pub fn simulate_dc(doc: &PcbDoc, cfg: &DcConfig) -> Result<DcResult, Vec<DfError>> {
    let mut issues = Vec::new();
    if cfg.net.trim().is_empty() {
        issues.push(missing("config.net"));
    }
    if cfg.sources.is_empty() {
        issues.push(missing("config.sources"));
    }
    if cfg.loads.is_empty() {
        issues.push(missing("config.loads"));
    }
    if cfg.sources.len() + cfg.loads.len() > MAX_TERMINALS {
        issues.push(DfError::invalid(
            "config.loads",
            format!("at most {MAX_TERMINALS} source and load pads"),
        ));
    }
    for (i, s) in cfg.sources.iter().enumerate() {
        let path = format!("config.sources[{i}].voltage_v");
        match s.voltage_v {
            None => issues.push(missing(path)),
            Some(v) if !v.is_finite() || v.abs() > 1e5 => issues.push(DfError::invalid(
                path,
                format!("must be within +-100000 V (got {v})"),
            )),
            Some(_) => {}
        }
    }
    let loads: Vec<[f64; 2]> = cfg
        .loads
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let path = format!("config.loads[{i}].current_a");
            check_range(&path, l.current_a, -1000.0, 1000.0, &mut issues)
        })
        .collect();
    let temp = check_range(
        "config.temperature_c",
        cfg.temperature_c,
        -60.0,
        200.0,
        &mut issues,
    );
    if let Some(p) = cfg.grid_pitch_mm {
        if !p.is_finite() || !(0.001..=5.0).contains(&p) {
            issues.push(DfError::invalid(
                "config.grid_pitch_mm",
                format!("must be in [0.001, 5] mm (got {p})"),
            ));
        }
    }
    if let Some(n) = cfg.map_cells {
        if !(1..=MAX_MAP_CELLS).contains(&n) {
            issues.push(DfError::invalid(
                "config.map_cells",
                format!("must be in [1, {MAX_MAP_CELLS}] (got {n})"),
            ));
        }
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    let unfilled = doc
        .zones
        .iter()
        .any(|z| z.fill.is_none() && same_net(&z.net, &cfg.net));
    let model = if unfilled {
        let mut filled = doc.clone();
        filled.fill_zones(&ZoneFillConfig::default())?;
        build_model(&filled, cfg)?
    } else {
        build_model(doc, cfg)?
    };
    let plating = if model.barrels.is_empty() {
        None
    } else {
        let b = check_range(
            "config.via_plating_mm",
            cfg.via_plating_mm,
            0.001,
            0.5,
            &mut issues,
        );
        if !issues.is_empty() {
            return Err(issues);
        }
        Some(b)
    };

    let bbox = sheets_bbox(&model.sheets)
        .ok_or_else(|| vec![DfError::invalid("config.net", "no copper on this net")])?;
    if !bbox.iter().all(|v| v.is_finite()) {
        let msg = format!("copper outline of the net must be finite (got {bbox:?})");
        return Err(vec![DfError::invalid("config.net", msg)]);
    }
    let pitch = cfg.grid_pitch_mm.unwrap_or_else(|| {
        let mut h = (model.narrowest_mm / AUTO_CELLS_PER_FEATURE).max(AUTO_PITCH_MIN_MM);
        while node_count(bbox, model.sheets.len(), h) > AUTO_GRID_NODES {
            h *= 1.05;
        }
        h
    });
    let build = |h: f64| {
        Grid::build(&model.sheets, &model.contacts, h)
            .map_err(|m| vec![DfError::invalid("config.grid_pitch_mm", m)])
    };

    // Corners: low resistance first, high resistance and high current last
    let mut corners: Vec<Corner> = Vec::new();
    for (t, p) in [
        (temp[0], plating.map(|p| p[1])),
        (temp[1], plating.map(|p| p[0])),
    ] {
        for end in 0..2 {
            let c = Corner {
                temperature_c: t,
                plating_mm: p,
                loads_a: loads.iter().map(|l| l[end]).collect(),
            };
            let seen = corners.iter().any(|o| {
                o.temperature_c == c.temperature_c
                    && o.plating_mm == c.plating_mm
                    && o.loads_a == c.loads_a
            });
            if !seen {
                corners.push(c);
            }
        }
    }
    let last = corners.len() - 1;

    let coarse = build(2.0 * pitch)
        .and_then(|g| solve_case(&model, &g, cfg, &corners[last], None))
        .ok()
        .map(|(c, ..)| c.load_voltage_v);
    let grid = build(pitch)?;
    let mut cases = Vec::with_capacity(corners.len());
    let mut maps = Vec::new();
    let mut unknowns = 0;
    for (k, corner) in corners.iter().enumerate() {
        let (case, m, n) = solve_case(
            &model,
            &grid,
            cfg,
            corner,
            cfg.map_cells.filter(|_| k == last),
        )?;
        cases.push(case);
        maps = m;
        unknowns = n;
    }

    let span = |f: &dyn Fn(&DcCase) -> f64| {
        cases
            .iter()
            .map(f)
            .fold([f64::INFINITY, f64::NEG_INFINITY], |m, v| {
                [m[0].min(v), m[1].max(v)]
            })
    };
    let v0 = cfg.sources[0].voltage_v.unwrap_or(f64::NAN);
    let source_v = || cfg.sources.iter().filter_map(|s| s.voltage_v);
    let coarse_grid_change_rel = coarse.and_then(|c| {
        c.iter()
            .zip(&cases[last].load_voltage_v)
            .map(|(a, b)| (a - b, source_v().map(|v| (v - b).abs()).fold(0.0, f64::max)))
            .filter(|&(_, scale)| scale > 0.0)
            .map(|(change, scale)| change.abs() / scale)
            .reduce(f64::max)
    });
    let mut warnings = Vec::new();
    if source_v().any(|v| v != v0) {
        let pad = cfg.sources[0].pad.trim();
        warnings.push(text(
            format!(
                "Kaynaklar farklı gerilimde: drop_mv ilk kaynağa ({pad}, {v0} V) göredir ve \
                 kaynaklar arasındaki farkı da içerir; kaynaklar arasında akım dolaşır"
            ),
            format!(
                "Sources are at different voltages: drop_mv refers to the first source ({pad}, \
                 {v0} V) and includes the source difference; current circulates between sources"
            ),
        ));
    }
    let cells = model.narrowest_mm / pitch;
    if cells < MIN_CELLS_PER_FEATURE {
        warnings.push(text(
            format!("Izgara kaba: en dar bakır {cells:.1} hücre; sonuç güvenilir olmayabilir"),
            format!("Coarse grid: narrowest copper is {cells:.1} cells; result may be unreliable"),
        ));
    }
    warnings.push(text(
        "En yüksek akım yoğunluğu keskin iç köşelerde ızgara inceldikçe büyür; p99 değeri daha \
         kararlıdır",
        "The largest current density grows at sharp inner corners as the grid is refined; the p99 \
         value is more stable",
    ));
    if plating.is_some_and(|p| p[0] < p[1]) && cfg.sources.len() + cfg.loads.len() > 2 {
        warnings.push(text(
            "Birden çok uçta kaplama aralığının uçları gerilim için kesin sınır olmayabilir",
            "With several terminals the ends of the plating interval may not bound the voltage",
        ));
    }

    Ok(DcResult {
        schema: DC_SIM_SCHEMA,
        net: model.net.clone(),
        validation: text("ölçümle doğrulanmadı", "not validated by measurement"),
        assumptions: assumptions(&model, cfg, unfilled),
        warnings,
        sources: cfg
            .sources
            .iter()
            .enumerate()
            .map(|(k, s)| DcSourceResult {
                pad: s.pad.trim().to_string(),
                voltage_v: s.voltage_v.unwrap_or(f64::NAN),
                current_a: span(&|c| c.source_current_a[k]),
            })
            .collect(),
        loads: cfg
            .loads
            .iter()
            .enumerate()
            .map(|(k, l)| DcLoadResult {
                pad: l.pad.trim().to_string(),
                current_a: loads[k],
                voltage_v: span(&|c| c.load_voltage_v[k]),
                drop_mv: span(&|c| 1e3 * (v0 - c.load_voltage_v[k])),
            })
            .collect(),
        copper_power_w: span(&|c| c.copper_power_w),
        mesh: DcMesh {
            pitch_mm: grid.pitch(),
            nodes: grid.nodes(),
            unknowns,
            node_limit: MAX_GRID_NODES,
            memory_estimate_mb: (grid.nodes() * BYTES_PER_NODE) as f64 / 1e6,
            narrowest_feature_mm: model.narrowest_mm,
            coarse_grid_change_rel,
        },
        cases,
        maps,
    })
}

/// Copper resistivity at `t_c` relative to 20 degC. NaN and anything below the range of the linear
/// law are errors: clamping them would pass off unknown copper as a very good conductor.
fn copper_resistance_factor(t_c: f64) -> Result<f64, String> {
    if !t_c.is_finite() {
        return Err(format!(
            "no finite copper temperature (got {t_c}); is this copper on the board?"
        ));
    }
    if t_c < MIN_COPPER_TEMP_C {
        return Err(format!(
            "copper temperature {t_c} degC is below {MIN_COPPER_TEMP_C} degC, the limit of the linear resistivity law"
        ));
    }
    Ok(1.0 + COPPER_TEMP_COEFF_PER_K * (t_c - COPPER_REF_TEMP_C))
}

/// Prepared DC net model and finite-volume grid reused across thermal fixed-point iterations.
pub(crate) struct PreparedDcNet {
    pub(crate) net: String,
    model: Model,
    grid: Grid,
    cfg: DcConfig,
}

/// Result of one coupled DC evaluation on a spatially varying temperature field.
pub(crate) struct CoupledDcSolve {
    pub(crate) net: String,
    pub(crate) copper_power_w: f64,
    pub(crate) load_voltage_v: Vec<f64>,
    pub(crate) load_drop_mv: Vec<f64>,
    pub(crate) source_current_a: Vec<f64>,
    pub(crate) current_balance_rel: f64,
    pub(crate) power_balance_rel: f64,
    pub(crate) solver_iterations: usize,
}

impl PreparedDcNet {
    /// Builds the DC model and grid once for `doc` (zones must already be filled).
    pub(crate) fn prepare(doc: &PcbDoc, cfg: &DcConfig) -> Result<Self, Vec<DfError>> {
        let model = build_model(doc, cfg)?;
        let bbox = sheets_bbox(&model.sheets)
            .ok_or_else(|| vec![DfError::invalid("config.net", "no copper on this net")])?;
        if !bbox.iter().all(|v| v.is_finite()) {
            let msg = format!("copper outline of the net must be finite (got {bbox:?})");
            return Err(vec![DfError::invalid("config.net", msg)]);
        }
        let pitch = cfg.grid_pitch_mm.unwrap_or_else(|| {
            let mut h = (model.narrowest_mm / AUTO_CELLS_PER_FEATURE).max(AUTO_PITCH_MIN_MM);
            while node_count(bbox, model.sheets.len(), h) > AUTO_GRID_NODES {
                h *= 1.05;
            }
            h
        });
        let grid = Grid::build(&model.sheets, &model.contacts, pitch)
            .map_err(|m| vec![DfError::invalid("config.grid_pitch_mm", m)])?;
        Ok(Self {
            net: model.net.clone(),
            model,
            grid,
            cfg: cfg.clone(),
        })
    }

    pub(crate) fn needs_plating(&self) -> bool {
        !self.model.barrels.is_empty()
    }

    pub(crate) fn memory_estimate_mb(&self) -> f64 {
        (self.grid.nodes() * BYTES_PER_NODE) as f64 / 1e6
    }

    /// Solves the DC drop with local copper resistivity evaluated at `temp_at(cu_layer, xy)` and
    /// deposits exact per-node and per-barrel Joule heat `[W]` via `deposit_heat`. A temperature
    /// that is not finite or is below [`MIN_COPPER_TEMP_C`] is an error.
    pub(crate) fn solve_coupled(
        &self,
        loads_a: &[f64],
        plating_mm: Option<f64>,
        temp_at: &dyn Fn(usize, [f64; 2]) -> f64,
        deposit_heat: &mut dyn FnMut(usize, [f64; 2], f64),
    ) -> Result<CoupledDcSolve, Vec<DfError>> {
        let ns = self.cfg.sources.len();
        let v0 = self.cfg.sources[0].voltage_v.unwrap_or(f64::NAN);
        let fixed: Vec<(usize, f64)> = self
            .cfg
            .sources
            .iter()
            .enumerate()
            .map(|(k, s)| (k, s.voltage_v.unwrap_or(f64::NAN) - v0))
            .collect();
        let drawn: Vec<(usize, f64)> = loads_a
            .iter()
            .enumerate()
            .map(|(k, &i)| (ns + k, i))
            .collect();
        let res_factor = |t_c: f64, cu_layer: usize, xy: [f64; 2]| {
            copper_resistance_factor(t_c).map_err(|m| {
                let at = format!("copper layer {cu_layer}, ({:.3}, {:.3}) mm", xy[0], xy[1]);
                vec![DfError::invalid("config.net", format!("{at}: {m}"))]
            })
        };
        let face_factor = |a: usize, b: usize| {
            let (s, mid) = self.grid.face_midpoint(a, b);
            let cu_layer = self.model.sheet_layer[s];
            res_factor(temp_at(cu_layer, mid), cu_layer, mid)
        };
        // The solver takes plain numbers, so every face is checked before it starts
        let mut checked = Ok(());
        self.grid.for_faces(|a, b, _| {
            if checked.is_ok() {
                checked = face_factor(a, b).map(|_| ());
            }
        });
        checked?;
        let face_scale = |a: usize, b: usize| face_factor(a, b).map_or(f64::NAN, |f| 1.0 / f);
        let ohm = self
            .model
            .barrels
            .iter()
            .map(|b| {
                let t_via =
                    0.5 * (temp_at(b.layers[0], b.center_mm) + temp_at(b.layers[1], b.center_mm));
                let factor = res_factor(t_via, b.layers[0], b.center_mm)?;
                Ok(b.resistance(plating_mm.unwrap_or(f64::NAN)) * factor)
            })
            .collect::<Result<Vec<f64>, Vec<DfError>>>()?;
        let links: Vec<(usize, usize, f64)> = self
            .model
            .barrels
            .iter()
            .zip(&ohm)
            .map(|(b, r)| (b.ends[0], b.ends[1], 1.0 / r))
            .collect();
        let sol = self
            .grid
            .solve_scaled(&fixed, &drawn, &links, face_scale)
            .map_err(|e| terminal_error(&self.cfg, e))?;
        let (_, heat, sheet_w) =
            self.grid
                .fields_scaled(&sol, face_scale, &self.model.thickness_mm);

        let per = self.grid.nodes() / self.model.sheets.len();
        for (s, &exact_w) in sheet_w.iter().enumerate() {
            if exact_w <= 0.0 {
                continue;
            }
            let raw_sum: f64 = heat[s * per..(s + 1) * per]
                .iter()
                .map(|&p| f64::from(p))
                .sum();
            let norm = if raw_sum > 0.0 {
                exact_w / raw_sum
            } else {
                1.0
            };
            let cu_layer = self.model.sheet_layer[s];
            for (local, &raw_p) in heat[s * per..(s + 1) * per].iter().enumerate() {
                let p = f64::from(raw_p);
                if p > 0.0 {
                    let (_, xy) = self.grid.node_xy(s * per + local);
                    deposit_heat(cu_layer, xy, p * norm);
                }
            }
        }
        let mut via_w = 0.0;
        for (b, &r) in self.model.barrels.iter().zip(&ohm) {
            let du = sol.contact(b.ends[0]) - sol.contact(b.ends[1]);
            let i = if du.is_finite() { du / r } else { 0.0 };
            let p = i * i * r;
            via_w += p;
            if p > 0.0 {
                deposit_heat(b.layers[0], b.center_mm, 0.5 * p);
                deposit_heat(b.layers[1], b.center_mm, 0.5 * p);
            }
        }

        let copper_power_w = sheet_w.iter().sum::<f64>() + via_w;
        let load_u: Vec<f64> = drawn.iter().map(|&(c, _)| sol.contact(c)).collect();
        let supplied: f64 = sol.source_a.iter().sum();
        let taken: f64 = loads_a.iter().sum();
        let largest = sol
            .source_a
            .iter()
            .chain(loads_a)
            .map(|i| i.abs())
            .fold(0.0, f64::max);
        let terminal_w: f64 = fixed
            .iter()
            .zip(&sol.source_a)
            .map(|(f, i)| f.1 * i)
            .sum::<f64>()
            - drawn.iter().zip(&load_u).map(|(d, u)| d.1 * u).sum::<f64>();
        let rel = |a: f64, b: f64| if b > 0.0 { a.abs() / b } else { a.abs() };

        Ok(CoupledDcSolve {
            net: self.net.clone(),
            copper_power_w,
            load_voltage_v: load_u.iter().map(|u| v0 + u).collect(),
            load_drop_mv: load_u.iter().map(|u| -1e3 * u).collect(),
            source_current_a: sol.source_a,
            current_balance_rel: rel(supplied - taken, largest),
            power_balance_rel: rel(terminal_w - copper_power_w, copper_power_w),
            solver_iterations: sol.iterations,
        })
    }
}

/// Body of `POST /api/pcb/sim/dc`: parses the request, validates the document, and solves it.
/// Malformed JSON gives [`ErrorKind::BadRequest`]; everything the user must fix or supply gives
/// [`ErrorKind::Invalid`] with a field path.
pub fn handle_dc_request(body: &str) -> Result<DcResult, Vec<DfError>> {
    let req: DcRequest = serde_json::from_str(body).map_err(|e| {
        vec![DfError::new(
            ErrorKind::BadRequest,
            format!("invalid /api/pcb/sim/dc JSON: {e}"),
        )]
    })?;
    req.doc.validate()?;
    simulate_dc(&req.doc, &req.config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `simulate_dc` fills zones first, so only the model builder can meet an unfilled one.
    #[test]
    fn unfilled_zone_is_a_missing_input_of_the_model() {
        let mut doc = PcbDoc::from_tia_carrier(2, true).unwrap();
        let zone = serde_json::json!({"id": "z1", "net": "GND", "layer": "B.Cu",
            "poly": [[1.0, 1.0], [5.0, 1.0], [5.0, 5.0], [1.0, 5.0]]});
        doc.zones = vec![serde_json::from_value(zone).unwrap()];
        let cfg = DcConfig {
            net: "GND".into(),
            ..DcConfig::default()
        };
        let issues = build_model(&doc, &cfg).err().unwrap();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].path.as_deref(), Some("zones[0].fill"));
        assert!(issues[0].message.starts_with("eksik girdi"));
        doc.zones[0].fill = Some(Vec::new());
        assert!(build_model(&doc, &cfg).is_ok());
    }

    /// Net `N`: F.Cu track, via at (10, 5), B.Cu track; source `A.1`, load `B.1`.
    fn via_net() -> PreparedDcNet {
        let mut v = serde_json::to_value(PcbDoc::new_empty("t", 20.0, 10.0, 2).unwrap()).unwrap();
        let part = |r: &str, x: f64, side: &str| {
            serde_json::json!({"id": r, "refdes": r, "footprint_ref": "P", "x": x, "y": 5.0,
                "rot": 0.0, "side": side, "pad_nets": {"1": "N"}})
        };
        v["nets"] = serde_json::json!([{"id": "n1", "name": "N"}]);
        v["footprints"] = serde_json::json!({"P": {"name": "P", "pads": [
            {"num": "1", "kind": "smd", "shape": "rect", "x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0,
             "layers": ["F.Cu"]}]}});
        v["parts"] = serde_json::json!([part("A", 3.0, "top"), part("B", 17.0, "bottom")]);
        v["tracks"] = serde_json::json!([
            {"id": "t1", "net": "N", "layer": "F.Cu", "width": 0.5, "a": [3.0, 5.0], "b": [10.0, 5.0]},
            {"id": "t2", "net": "N", "layer": "B.Cu", "width": 0.5, "a": [10.0, 5.0], "b": [17.0, 5.0]}
        ]);
        v["vias"] = serde_json::json!([{"id": "v1", "net": "N", "x": 10.0, "y": 5.0,
            "drill": 0.3, "dia": 0.6, "from": "F.Cu", "to": "B.Cu"}]);
        let doc = PcbDoc::from_json(&v.to_string()).unwrap();
        let cfg = DcConfig {
            net: "N".into(),
            sources: vec![DcSource {
                pad: "A.1".into(),
                voltage_v: Some(0.0),
            }],
            loads: vec![DcLoad {
                pad: "B.1".into(),
                current_a: Some(Range::Value(1.0)),
            }],
            grid_pitch_mm: Some(0.1),
            ..DcConfig::default()
        };
        PreparedDcNet::prepare(&doc, &cfg).unwrap()
    }

    fn solve_at(
        net: &PreparedDcNet,
        temp_at: &dyn Fn(usize, [f64; 2]) -> f64,
    ) -> Result<CoupledDcSolve, Vec<DfError>> {
        let mut heat_w = 0.0;
        let out = net.solve_coupled(&[1.0], Some(0.025), temp_at, &mut |_, _, w| heat_w += w);
        if out.is_err() {
            assert_eq!(heat_w, 0.0, "heat deposited by a failed solve");
        }
        out
    }

    #[test]
    fn coupled_solve_rejects_non_finite_copper_temperature() {
        let net = via_net();
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            // Everywhere, on part of one track, and at the via barrel only
            let everywhere = |_: usize, _: [f64; 2]| bad;
            let patch = |l: usize, p: [f64; 2]| {
                if l == 0 && (5.0..6.0).contains(&p[0]) {
                    bad
                } else {
                    25.0
                }
            };
            let barrel = |_: usize, p: [f64; 2]| if p == [10.0, 5.0] { bad } else { 25.0 };
            let fields: [&dyn Fn(usize, [f64; 2]) -> f64; 3] = [&everywhere, &patch, &barrel];
            for (k, f) in fields.into_iter().enumerate() {
                let Err(e) = solve_at(&net, f) else {
                    panic!("field {k} with {bad} was accepted");
                };
                assert_eq!(e[0].path.as_deref(), Some("config.net"), "{e:?}");
                assert!(e[0].message.contains("temperature"), "{e:?}");
            }
        }
    }

    #[test]
    fn coupled_solve_follows_linear_law_down_to_its_limit_and_rejects_colder_copper() {
        let net = via_net();
        let drop = |t: f64| solve_at(&net, &|_, _| t).map(|r| r.load_drop_mv[0]);
        let ref_drop = drop(COPPER_REF_TEMP_C).unwrap();
        for t in [-200.0, -100.0, 25.0, 250.0] {
            let exact = 1.0 + COPPER_TEMP_COEFF_PER_K * (t - COPPER_REF_TEMP_C);
            let got = drop(t).unwrap() / ref_drop;
            assert!((got / exact - 1.0).abs() < 1e-7, "{t}: {got} vs {exact}");
        }
        for t in [-200.1, -230.0, -273.15] {
            assert!(drop(t).is_err(), "{t} degC was accepted");
        }
    }
}
