//! Request side of `POST /api/pcb/sim/detector`: SiPM temperature and supply loss, given by the
//! user or solved on the board, for [`super::detector_chain`].

use super::dc::{
    check_range, localize_source_tag, missing, same_net, simulate_dc, text, DcConfig, DcResult,
    Range, Text,
};
use super::detector_chain::{
    evaluate_detector, ChainEffect, Contributions, DetectorChain, OperatingInputs,
};
use super::thermal::{simulate_thermal, ThermalConfig, ThermalResult};
use crate::doc::PcbDoc;
use df_core::{DfError, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DETECTOR_SIM_SCHEMA: &str = "detforge.pcb-sim-detector/v1";

type Issues = Vec<DfError>;

/// A user value with the place it comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcedValue {
    pub value: Range,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SipmTemperature {
    /// Known temperature `[degC]`.
    Given { value_c: Range, source: String },
    /// Board temperature at a pad (`refdes.pad`) in the thermal solution.
    Pad { pad: String },
    /// Junction temperature of a part of the thermal solution that has `theta_jb_k_w`.
    Junction { refdes: String },
}

/// Rail on which a voltage is lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rail {
    /// Current flows from the source to the SiPM; the loss is the drop of the net.
    Supply,
    /// Current flows back (negative load current); the loss is the rise of the net.
    Return,
}

/// One part of the supply loss; the parts add up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SupplyDrop {
    /// Known loss `[mV]`, for example over the bias resistor.
    Given { loss_mv: Range, source: String },
    /// Copper loss solved here at one uniform copper temperature.
    Dc {
        config: DcConfig,
        /// Load pad (`refdes.pad`) whose voltage counts.
        load: String,
        rail: Rail,
    },
    /// Copper loss of a net in `thermal.dc_nets`, with the copper at its solved temperature.
    ThermalNet {
        net: String,
        load: String,
        rail: Rail,
    },
}

/// Request body of `POST /api/pcb/sim/detector`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectorRequest {
    /// Body of `POST /api/chain/v1`. `chain.pcb.doc` is also the board of the solvers here.
    pub chain: Value,
    #[serde(default)]
    pub contributions: Contributions,
    #[serde(default)]
    pub sipm_temperature: Option<SipmTemperature>,
    #[serde(default)]
    pub supply_drop: Option<Vec<SupplyDrop>>,
    /// `dV_br/dT` `[mV/K]`; the catalog value when absent.
    #[serde(default)]
    pub breakdown_coeff: Option<SourcedValue>,
    /// Temperature step that doubles the dark rate `[K]`; the catalog value when absent.
    #[serde(default)]
    pub dark_rate_doubling_k: Option<SourcedValue>,
    #[serde(default)]
    pub thermal: Option<ThermalConfig>,
}

/// Supply loss of one entry of `supply_drop`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SupplyLossTerm {
    pub origin: String,
    pub origin_text: Text,
    pub loss_mv: [f64; 2],
}

/// Temperature and supply loss at the SiPM and the solutions they were read from.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BoardInputs {
    pub sipm_temp_c: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sipm_temp_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sipm_temp_origin_text: Option<Text>,
    pub supply_loss_mv: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub supply_loss_terms: Vec<SupplyLossTerm>,
    /// Sources written by the user for `breakdown_coeff` and `dark_rate_doubling_k`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parameter_sources: Vec<[String; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thermal: Option<ThermalResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dc: Vec<DcResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DetectorResult {
    pub schema: &'static str,
    pub board: BoardInputs,
    #[serde(flatten)]
    pub effect: ChainEffect,
}

fn need_source(path: &str, source: &str, issues: &mut Issues) {
    if source.trim().is_empty() {
        issues.push(missing(path));
    }
}

/// Prefixes solver field paths with the place of the solver input in this request.
fn at(place: &str, errs: Issues) -> Issues {
    errs.into_iter()
        .map(|mut e| {
            e.path = e.path.map(|p| match p.strip_prefix("config.") {
                Some(rest) => format!("{place}.{rest}"),
                None => format!("chain.pcb.doc.{p}"),
            });
            e
        })
        .collect()
}

fn loss(rail: Rail, drop_mv: [f64; 2]) -> [f64; 2] {
    match rail {
        Rail::Supply => drop_mv,
        Rail::Return => [-drop_mv[1], -drop_mv[0]],
    }
}

/// Reads or solves the SiPM temperature and the supply loss. A contribution that is switched off
/// needs no input and solves nothing.
pub fn board_inputs(req: &DetectorRequest) -> Result<BoardInputs, Issues> {
    let on = req.contributions;
    let mut issues = Vec::new();
    let temperature = req.sipm_temperature.as_ref().filter(|_| on.heat);
    let drops: &[SupplyDrop] = match (&req.supply_drop, on.drop) {
        (Some(d), true) => d,
        _ => &[],
    };
    if on.heat && temperature.is_none() {
        issues.push(missing("sipm_temperature"));
    }
    if on.drop && drops.is_empty() {
        issues.push(missing("supply_drop"));
    }

    // user values
    let mut out = BoardInputs::default();
    if let Some(SipmTemperature::Given { value_c, source }) = temperature {
        need_source("sipm_temperature.source", source, &mut issues);
        out.sipm_temp_c = Some(check_range(
            "sipm_temperature.value_c",
            Some(*value_c),
            -273.15,
            1e3,
            &mut issues,
        ));
        out.sipm_temp_origin = Some(source.clone());
        out.sipm_temp_origin_text = Some(localize_source_tag(source));
    }
    for (i, d) in drops.iter().enumerate() {
        if let SupplyDrop::Given { loss_mv, source } = d {
            need_source(&format!("supply_drop[{i}].source"), source, &mut issues);
            let path = format!("supply_drop[{i}].loss_mv");
            check_range(&path, Some(*loss_mv), 0.0, 1e5, &mut issues);
        }
    }
    for (name, v) in [
        ("breakdown_coeff", &req.breakdown_coeff),
        ("dark_rate_doubling_k", &req.dark_rate_doubling_k),
    ] {
        if let (true, Some(v)) = (on.heat, v) {
            need_source(&format!("{name}.source"), &v.source, &mut issues);
            out.parameter_sources
                .push([name.to_string(), v.source.clone()]);
        }
    }

    // board solutions
    let wants_thermal = matches!(
        temperature,
        Some(SipmTemperature::Pad { .. } | SipmTemperature::Junction { .. })
    ) || drops
        .iter()
        .any(|d| matches!(d, SupplyDrop::ThermalNet { .. }));
    if wants_thermal && req.thermal.is_none() {
        issues.push(missing("thermal"));
    }
    let wants_doc = wants_thermal || drops.iter().any(|d| matches!(d, SupplyDrop::Dc { .. }));
    let doc = match req.chain.pointer("/pcb/doc") {
        _ if !wants_doc => None,
        None => {
            issues.push(missing("chain.pcb.doc"));
            None
        }
        Some(v) => match serde_json::from_value::<PcbDoc>(v.clone()) {
            Ok(d) => {
                if let Err(e) = d.validate() {
                    issues.extend(at("", e));
                }
                Some(d)
            }
            Err(e) => {
                issues.push(DfError::invalid("chain.pcb.doc", e.to_string()));
                None
            }
        },
    };
    if !issues.is_empty() {
        return Err(issues);
    }

    if let (true, Some(doc), Some(cfg)) = (wants_thermal, &doc, &req.thermal) {
        let mut cfg = cfg.clone();
        if let Some(SipmTemperature::Pad { pad }) = temperature {
            if !cfg.probe_pads.contains(pad) {
                cfg.probe_pads.push(pad.clone());
            }
        }
        let r = simulate_thermal(doc, &cfg).map_err(|e| at("thermal", e))?;
        match temperature {
            Some(SipmTemperature::Pad { pad }) => {
                // a plated-through pad is probed once per layer
                out.sipm_temp_c = r
                    .probes
                    .iter()
                    .filter(|p| p.pad.trim() == pad.trim())
                    .map(|p| p.temp_c)
                    .reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]);
                out.sipm_temp_origin = Some(format!("thermal: {pad}"));
                out.sipm_temp_origin_text = Some(text(
                    format!("ısıl çözüm: {pad}"),
                    format!("thermal: {pad}"),
                ));
                if out.sipm_temp_c.is_none() {
                    issues.push(DfError::invalid(
                        "sipm_temperature.pad",
                        format!("no temperature at pad '{pad}'"),
                    ));
                }
            }
            Some(SipmTemperature::Junction { refdes }) => {
                let part = r.parts.iter().find(|p| p.refdes == *refdes);
                out.sipm_temp_c = part.and_then(|p| p.junction_temp_c);
                out.sipm_temp_origin = Some(format!("thermal: Tj({refdes})"));
                out.sipm_temp_origin_text = Some(text(
                    format!("ısıl çözüm: Tj({refdes})"),
                    format!("thermal: Tj({refdes})"),
                ));
                if out.sipm_temp_c.is_none() {
                    issues.push(missing(format!("thermal.parts[{refdes}].theta_jb_k_w")));
                }
            }
            _ => {}
        }
        out.thermal = Some(r);
    }

    for (i, d) in drops.iter().enumerate() {
        let no_load = |load: &str| {
            DfError::invalid(
                format!("supply_drop[{i}].load"),
                format!("'{load}' is not a load pad of this net"),
            )
        };
        let term = match d {
            SupplyDrop::Given { loss_mv, source } => Some((
                source.clone(),
                localize_source_tag(source),
                loss_mv.bounds(),
            )),
            SupplyDrop::Dc { config, load, rail } => {
                let Some(doc) = &doc else { continue };
                let place = format!("supply_drop[{i}].config");
                let r = simulate_dc(doc, config).map_err(|e| at(&place, e))?;
                let hit = r.loads.iter().find(|l| l.pad.trim() == load.trim());
                let term = hit.map(|l| {
                    (
                        format!("dc: {} {load}", r.net),
                        text(
                            format!("DC çözüm: {} {load}", r.net),
                            format!("DC: {} {load}", r.net),
                        ),
                        loss(*rail, l.drop_mv),
                    )
                });
                if term.is_none() {
                    issues.push(no_load(load));
                }
                out.dc.push(r);
                term
            }
            SupplyDrop::ThermalNet { net, load, rail } => {
                let configured = req.thermal.iter().flat_map(|t| &t.dc_nets);
                let solved = out.thermal.iter().flat_map(|t| &t.dc_nets);
                let hit = configured
                    .zip(solved)
                    .find(|(c, _)| same_net(&c.net, net))
                    .and_then(|(c, s)| {
                        let l = c.loads.iter().position(|l| l.pad.trim() == load.trim())?;
                        Some((
                            format!("thermal: {} {load}", s.net),
                            text(
                                format!("ısıl çözüm: {} {load}", s.net),
                                format!("thermal: {} {load}", s.net),
                            ),
                            loss(*rail, s.load_drop_mv[l]),
                        ))
                    });
                if hit.is_none() {
                    issues.push(no_load(load));
                }
                hit
            }
        };
        if let Some((origin, origin_text, loss_mv)) = term {
            let sum = out.supply_loss_mv.get_or_insert([0.0; 2]);
            sum[0] += loss_mv[0];
            sum[1] += loss_mv[1];
            out.supply_loss_terms.push(SupplyLossTerm {
                origin,
                origin_text,
                loss_mv,
            });
        }
    }
    if issues.is_empty() {
        Ok(out)
    } else {
        Err(issues)
    }
}

/// Board inputs first, then the detector chain for every contribution.
pub fn simulate_detector(
    req: &DetectorRequest,
    engine: &dyn DetectorChain,
) -> Result<DetectorResult, Issues> {
    let board = board_inputs(req)?;
    let dark_doubling_k = match req.dark_rate_doubling_k.as_ref().map(|d| d.value.bounds()) {
        Some([a, b]) if a != b => {
            return Err(vec![DfError::invalid(
                "dark_rate_doubling_k.value",
                "must be a single value",
            )])
        }
        d => d.map(|d| d[0]),
    };
    let inputs = OperatingInputs {
        sipm_temp_c: board.sipm_temp_c,
        supply_loss_mv: board.supply_loss_mv,
        breakdown_coeff_mv_k: req.breakdown_coeff.as_ref().map(|c| c.value.bounds()),
        dark_doubling_k,
    };
    let mut effect = evaluate_detector(engine, &req.chain, req.contributions, &inputs)?;
    let copper_only = !board.supply_loss_terms.is_empty()
        && !req
            .supply_drop
            .iter()
            .flatten()
            .any(|d| matches!(d, SupplyDrop::Given { .. }));
    if copper_only {
        effect.warnings.push(text(
            "Düşüm yalnız bakırdadır. Hatta seri parça (besleme direnci, süzgeç) varsa kaybı \
             'Verilen kayıp' girdisiyle eklenmelidir.",
            "The loss is that of the copper only. If a part sits in series with the rail (bias \
             resistor, filter), add its loss as a 'Given loss' entry.",
        ));
    }
    Ok(DetectorResult {
        schema: DETECTOR_SIM_SCHEMA,
        board,
        effect,
    })
}

/// Body of `POST /api/pcb/sim/detector`. Malformed JSON gives [`ErrorKind::BadRequest`]; missing or
/// invalid inputs give [`ErrorKind::Invalid`] with a field path.
pub fn handle_detector_request(
    body: &str,
    engine: &dyn DetectorChain,
) -> Result<DetectorResult, Issues> {
    let req: DetectorRequest = serde_json::from_str(body).map_err(|e| {
        vec![DfError::new(
            ErrorKind::BadRequest,
            format!("invalid /api/pcb/sim/detector JSON: {e}"),
        )]
    })?;
    simulate_detector(&req, engine)
}
