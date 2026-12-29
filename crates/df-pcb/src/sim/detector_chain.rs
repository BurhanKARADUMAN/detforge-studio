//! What a warm board and a sagging supply do to the detector.
//!
//! SiPM temperature and supply loss shift the overvoltage; gain, PDE, dark rate, energy peak, and
//! timing then come from the existing detector chain (`/api/chain/v1` and `/api/run`), called
//! through [`DetectorChain`]. There is no second SiPM model here: a scenario only changes the
//! operating point that the chain is asked for,
//!
//! `V_ov = V_bias - V_loss - V_br(T0) - k (T - T0)`,
//!
//! with `T0` the sensor temperature of the chain request and `k` the breakdown coefficient.
//! With no shift the chain gets its own request back unchanged, so its answer is unchanged too.
//!
//! The contributions are switched one by one: heat, supply drop, input-net parasitics, all.

use super::dc::{missing, text, Text};
use df_core::{DfError, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const KELVIN: f64 = 273.15;
/// Sensor temperature range of `/api/chain/v1` `[K]`.
const CHAIN_TEMP_K: [f64; 2] = [200.0, 350.0];
const E_CHARGE_PC: f64 = 1.602_176_634e-7;

type Issues = Vec<DfError>;

/// The engines behind the endpoint. The server passes its own routes.
pub trait DetectorChain {
    /// Answer of `POST /api/chain/v1`.
    fn chain(&self, body: &Value) -> Result<Value, Issues>;
    /// Answer of `POST /api/run`.
    fn run(&self, body: &Value) -> Result<Value, Issues>;
    /// Catalog parameters of a sensor.
    fn sensor_parameters(&self, component_id: &str) -> Result<BTreeMap<String, f64>, Issues>;
}

/// Which contributions act. All are on unless switched off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Contributions {
    pub heat: bool,
    pub drop: bool,
    pub parasitics: bool,
    /// Part of `heat`: temperature effects that do not go through the breakdown voltage (thermal
    /// dark counts, Johnson noise of the feedback resistor). Off leaves the breakdown shift alone.
    pub direct_temperature: bool,
}

impl Default for Contributions {
    fn default() -> Self {
        Self {
            heat: true,
            drop: true,
            parasitics: true,
            direct_temperature: true,
        }
    }
}

/// Board state at the SiPM, `[min, max]` each.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OperatingInputs {
    pub sipm_temp_c: Option<[f64; 2]>,
    /// Supply voltage lost between the source and the SiPM, both rails together `[mV]`.
    pub supply_loss_mv: Option<[f64; 2]>,
    /// `dV_br/dT` `[mV/K]`; the catalog value is used when absent.
    pub breakdown_coeff_mv_k: Option<[f64; 2]>,
    /// Temperature step that doubles the dark count rate `[K]`; the catalog value when absent.
    pub dark_doubling_k: Option<f64>,
}

/// Metric keys with their units, in display order.
pub const METRICS: [(&str, &str); 17] = [
    ("breakdown_v", "V"),
    ("overvoltage_v", "V"),
    ("gain", "1"),
    ("pde", "1"),
    ("crosstalk_prob", "1"),
    ("dark_count_rate_kcps", "kcps"),
    ("single_cell_charge_pc", "pC"),
    ("single_cell_peak_mv", "mV"),
    ("rise_time_10_90_ns", "ns"),
    ("noise_rms_mv", "mV"),
    ("energy_peak_mv", "mV"),
    ("energy_peak_stat_mv", "mV"),
    ("energy_resolution_pct", "%"),
    ("ctr_leading_edge_ps", "ps"),
    ("ctr_leading_edge_stat_ps", "ps"),
    ("ctr_cfd_ps", "ps"),
    ("ctr_cfd_stat_ps", "ps"),
];

/// One chain evaluation at a corner of the input intervals.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DetectorCase {
    pub sipm_temp_c: f64,
    pub supply_loss_mv: f64,
    pub breakdown_coeff_mv_k: Option<f64>,
    /// `V_br(T) - V_br(T0)` `[mV]`.
    pub breakdown_shift_mv: f64,
    /// Values given to the chain; the bias also carries a breakdown shift the chain cannot make
    /// itself (user coefficient, or `direct_temperature` off).
    pub chain_bias_v: f64,
    pub chain_temperature_k: f64,
    /// By key of [`METRICS`]; `null` where the chain gives none or an input is missing.
    pub values: BTreeMap<&'static str, Option<f64>>,
    /// Unchanged answer of `/api/chain/v1`.
    pub chain: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricSpan {
    pub key: &'static str,
    pub unit: &'static str,
    /// `[min, max]` over the cases.
    pub range: Option<[f64; 2]>,
    /// `range` minus the nominal value.
    pub change: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Scenario {
    /// `nominal`, `heat`, `drop`, `parasitics`, or `all` (every enabled contribution).
    pub id: &'static str,
    pub label: Text,
    pub metrics: Vec<MetricSpan>,
    pub cases: Vec<DetectorCase>,
}

impl Scenario {
    pub fn metric(&self, key: &str) -> Option<&MetricSpan> {
        self.metrics.iter().find(|m| m.key == key)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DetectorAssumption {
    pub key: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub unit: &'static str,
    pub note: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChainEffect {
    pub validation: Text,
    /// Blind-test warning of the timing model, as the chain returns it.
    pub timing_warning: Value,
    pub contributions: Contributions,
    pub assumptions: Vec<DetectorAssumption>,
    pub warnings: Vec<Text>,
    /// Inputs without which some values above are `null`.
    pub missing: Vec<String>,
    pub scenarios: Vec<Scenario>,
}

impl ChainEffect {
    pub fn scenario(&self, id: &str) -> Option<&Scenario> {
        self.scenarios.iter().find(|s| s.id == id)
    }
}

fn number(v: &Value, pointer: &str) -> Option<f64> {
    v.pointer(pointer)
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
}

/// Finite, ascending, and inside `[lo, hi]`.
fn check(path: &str, b: [f64; 2], lo: f64, hi: f64, issues: &mut Issues) {
    if !(b.iter().all(|v| v.is_finite() && (lo..=hi).contains(v)) && b[0] <= b[1]) {
        issues.push(DfError::invalid(
            path,
            format!("must be a value or ascending [min, max] in [{lo}, {hi}] (got {b:?})"),
        ));
    }
}

fn ends(b: [f64; 2]) -> Vec<f64> {
    if b[0] == b[1] {
        vec![b[0]]
    } else {
        b.to_vec()
    }
}

/// `/api/run` project of the chain request: the chain itself does not return the energy peak, the
/// PDE, or the dark rate. `run_case` checks that both give the same detector.
fn study_project(chain: &Value, dark_rate_kcps: Option<f64>) -> Result<Value, Issues> {
    let mut issues = Vec::new();
    let mut num = |pointer: &str| {
        number(chain, pointer).unwrap_or_else(|| {
            issues.push(missing(format!("chain{}", pointer.replace('/', "."))));
            f64::NAN
        })
    };
    let [x, y, z] = [0, 1, 2].map(|i| num(&format!("/crystal/size_mm/{i}")).to_string());
    let energy = num("/source/energy_kev").to_string();
    let bias = num("/sensor/bias_v").to_string();
    let temperature = num("/sensor/temperature_k").to_string();
    let rf = num("/preamp/rf_ohm").to_string();
    let bw = num("/preamp/bw_mhz").to_string();
    num("/source/events");
    num("/source/seed");
    if !issues.is_empty() {
        return Err(issues);
    }
    let mut overrides = BTreeMap::new();
    if let Some(d) = dark_rate_kcps {
        overrides.insert("dark_count_rate_kcps", d.to_string());
    }
    let crystal = &chain["crystal"]["component_id"];
    Ok(json!({
        "schema_version": "detforge.studio.project/v1",
        "name": "pcb/sim/detector",
        "parameters": {},
        "geometry": [{
            "id": "crystal",
            "role": "scintillator",
            "component_ref": crystal,
            "shape": { "kind": "box", "x_mm": x, "y_mm": y, "z_mm": z },
            "position_mm": [0.0, 0.0, 0.0],
            "rotation_deg": [0.0, 0.0, 0.0]
        }],
        "source": {
            "particle": "gamma",
            "energy_kev": energy,
            "events": chain["source"]["events"],
            "seed": chain["source"]["seed"]
        },
        "scintillator_component_id": crystal,
        "sensor": {
            "component_id": chain["sensor"]["component_id"],
            "bias_v": bias,
            "optical_collection_eff": chain["coupling"]["optical_collection_eff"],
            "parameter_overrides": overrides
        },
        "electronics": {
            "circuit_component_id": "circuit.tia_fast_ideal",
            "feedback_r_ohm": rf,
            "bandwidth_mhz": bw,
            "temperature_k": temperature,
            "rail_v": chain["preamp"]["vcc_v"]
        },
        "study": { "fidelity": "lod0" }
    }))
}

struct Runner<'a> {
    engine: &'a dyn DetectorChain,
    /// Chain request as given, without the board.
    base: Value,
    pcb: Option<Value>,
    bias_v: f64,
    t0_k: f64,
    params: BTreeMap<String, f64>,
    dark_doubling_k: Option<f64>,
    direct: bool,
    /// Answers by chain bias, chain temperature, and board.
    chains: BTreeMap<(u64, u64, bool), Value>,
    /// Reports by chain bias, chain temperature, and dark rate.
    studies: BTreeMap<(u64, u64, u64), Value>,
}

/// Input corner of one case.
#[derive(Clone, Copy)]
struct Corner {
    /// `None`: heat is not acting.
    temp_c: Option<f64>,
    loss_mv: f64,
    coeff: Option<f64>,
    board: bool,
}

impl Runner<'_> {
    fn param(&self, name: &str) -> Option<f64> {
        self.params.get(name).copied().filter(|v| v.is_finite())
    }

    /// Doubling step of the dark rate given by the catalog `[K]`.
    fn catalog_doubling(&self) -> Option<f64> {
        self.param("dcr_doubling_temperature_k")
            .filter(|d| *d > 0.0)
    }

    fn case(&mut self, id: &str, c: Corner) -> Result<DetectorCase, Issues> {
        let dt = c.temp_c.map_or(0.0, |t| t + KELVIN - self.t0_k);
        let coeff = c.coeff.unwrap_or(0.0);
        // the chain makes the catalog shift itself when it is given the real temperature
        let (t_k, made_by_chain) = if self.direct && dt != 0.0 {
            let k = self.param("breakdown_temp_coeff_mv_per_k").unwrap_or(0.0);
            (self.t0_k + dt, k)
        } else {
            (self.t0_k, 0.0)
        };
        let bias = self.bias_v - 1e-3 * c.loss_mv - 1e-3 * (coeff - made_by_chain) * dt;

        let mut body = self.base.clone();
        body["sensor"]["bias_v"] = json!(bias);
        body["sensor"]["temperature_k"] = json!(t_k);
        // a scenario error names the scenario and the field of this request
        let locate = |errs: Issues| -> Issues {
            errs.into_iter()
                .map(|mut e| {
                    e.path = Some(match e.path.take() {
                        Some(p) => format!("chain.{p}"),
                        None => "chain".to_string(),
                    });
                    e.message = format!("[{id}] {}", e.message);
                    e
                })
                .collect()
        };

        let key = (bias.to_bits(), t_k.to_bits(), c.board);
        let chain = match self.chains.get(&key) {
            Some(v) => v.clone(),
            None => {
                let mut with_board = body.clone();
                if let (true, Some(pcb)) = (c.board, &self.pcb) {
                    with_board["pcb"] = pcb.clone();
                }
                let v = self.engine.chain(&with_board).map_err(locate)?;
                self.chains.insert(key, v.clone());
                v
            }
        };

        // Dark rate relative to T0. The chain applies the doubling step of the catalog; a step
        // given by the user replaces it by scaling the catalog rate.
        let warmed = self.direct && dt != 0.0;
        let dark_kcps = match (
            self.dark_doubling_k,
            self.param("dark_count_rate_kcps"),
            warmed,
        ) {
            (Some(user), Some(rate), true) => {
                let catalog = self.catalog_doubling().map_or(0.0, |d| dt / d);
                Some(rate * (dt / user - catalog).exp2())
            }
            _ => None,
        };
        let dark_known = self.param("dark_count_rate_kcps").is_some()
            && (!warmed || self.dark_doubling_k.is_some() || self.catalog_doubling().is_some());
        let key = (
            bias.to_bits(),
            t_k.to_bits(),
            dark_kcps.map_or(u64::MAX, f64::to_bits),
        );
        let study = match self.studies.get(&key) {
            Some(v) => v.clone(),
            None => {
                let project = study_project(&body, dark_kcps)?;
                let mut v = self
                    .engine
                    .run(&json!({ "project": project, "lod": "lod0", "spice": "behavioral" }))
                    .map_err(locate)?;
                let report = v["report"].take();
                self.studies.insert(key, report.clone());
                report
            }
        };
        same_detector(&chain, &study, dark_kcps.is_none())?;

        let over = number(&study, "/sensor_operating_point/overvoltage_v");
        let from_chain = |p: &str| number(&chain, &format!("/result/{p}/value"));
        let op = |p: &str| number(&study, &format!("/sensor_operating_point/{p}"));
        let fit = |p: &str| number(&study, &format!("/analysis/mca/fit/{p}"));
        let values = BTreeMap::from([
            // seen from the SiPM: its own supply voltage minus the overvoltage of the chain
            (
                "breakdown_v",
                over.map(|v| self.bias_v - 1e-3 * c.loss_mv - v),
            ),
            ("overvoltage_v", over),
            ("gain", op("gain")),
            ("pde", op("pde_effective")),
            ("crosstalk_prob", op("crosstalk_prob")),
            (
                "dark_count_rate_kcps",
                op("dark_count_rate_kcps").filter(|_| dark_known),
            ),
            ("single_cell_charge_pc", from_chain("single_cell_charge")),
            ("single_cell_peak_mv", from_chain("single_cell_peak")),
            ("rise_time_10_90_ns", from_chain("rise_time_10_90")),
            ("noise_rms_mv", from_chain("noise_rms")),
            ("energy_peak_mv", fit("mean_mv")),
            ("energy_peak_stat_mv", fit("mean_std_err_mv")),
            ("energy_resolution_pct", fit("resolution_pct")),
            (
                "ctr_leading_edge_ps",
                from_chain("timing/ctr_leading_edge_fwhm"),
            ),
            (
                "ctr_leading_edge_stat_ps",
                from_chain("timing/ctr_leading_edge_stat_sigma"),
            ),
            ("ctr_cfd_ps", from_chain("timing/ctr_cfd_fwhm")),
            ("ctr_cfd_stat_ps", from_chain("timing/ctr_cfd_stat_sigma")),
        ]);
        Ok(DetectorCase {
            sipm_temp_c: c.temp_c.unwrap_or(self.t0_k - KELVIN),
            supply_loss_mv: c.loss_mv,
            breakdown_coeff_mv_k: c.coeff,
            breakdown_shift_mv: coeff * dt,
            chain_bias_v: bias,
            chain_temperature_k: t_k,
            values,
            chain,
        })
    }
}

/// The energy numbers come from `/api/run`, the timing from `/api/chain/v1`. Both must describe
/// the same detector; a difference means the two requests no longer match.
fn same_detector(chain: &Value, study: &Value, same_dark_rate: bool) -> Result<(), Issues> {
    let bare = if chain["without_board"].is_null() {
        &chain["result"]
    } else {
        &chain["without_board"]
    };
    let close = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() <= 1e-12 * a.abs().max(b.abs()),
        (None, None) => true,
        _ => false,
    };
    let mut pairs = vec![
        (
            "noise",
            number(bare, "/noise_rms/value"),
            number(study, "/analysis/baseline_noise_rms_mv"),
        ),
        (
            "cell charge",
            number(bare, "/single_cell_charge/value"),
            number(study, "/sensor_operating_point/gain").map(|g| g * E_CHARGE_PC),
        ),
    ];
    // another dark rate draws other random numbers
    if same_dark_rate {
        for (name, a, b) in [
            (
                "leading-edge CTR",
                "/timing/ctr_leading_edge_fwhm/value",
                "/timing/leading_edge/ctr_fwhm_ps",
            ),
            (
                "constant-fraction CTR",
                "/timing/ctr_cfd_fwhm/value",
                "/timing/cfd/ctr_fwhm_ps",
            ),
        ] {
            pairs.push((name, number(bare, a), number(study, b)));
        }
    }
    match pairs.into_iter().find(|(_, a, b)| !close(*a, *b)) {
        None => Ok(()),
        Some((name, a, b)) => Err(vec![DfError::new(
            ErrorKind::Engine,
            format!("/api/chain/v1 and /api/run disagree on {name}: {a:?} and {b:?}"),
        )]),
    }
}

fn spans(cases: &[DetectorCase], nominal: Option<&DetectorCase>) -> Vec<MetricSpan> {
    METRICS
        .iter()
        .map(|&(key, unit)| {
            let vals: Option<Vec<f64>> = cases.iter().map(|c| c.values[key]).collect();
            let range = vals.map(|v| {
                v.iter()
                    .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], &x| {
                        [lo.min(x), hi.max(x)]
                    })
            });
            let reference = nominal.unwrap_or(&cases[0]).values[key];
            let change = range.zip(reference).map(|([lo, hi], n)| [lo - n, hi - n]);
            MetricSpan {
                key,
                unit,
                range,
                change,
            }
        })
        .collect()
}

/// Runs the chain for every enabled contribution alone and for all of them together.
///
/// `chain_request` is a body of `/api/chain/v1`; its `pcb` part is the parasitic contribution.
pub fn evaluate_detector(
    engine: &dyn DetectorChain,
    chain_request: &Value,
    on: Contributions,
    inputs: &OperatingInputs,
) -> Result<ChainEffect, Issues> {
    let mut issues = Vec::new();
    let mut base = chain_request.clone();
    let pcb = base
        .as_object_mut()
        .ok_or_else(|| vec![missing("chain")])?
        .remove("pcb")
        .filter(|p| !p.is_null());
    let bias = number(&base, "/sensor/bias_v");
    let t0 = number(&base, "/sensor/temperature_k");
    let sensor_id = base["sensor"]["component_id"].as_str().map(str::to_string);
    for (path, absent) in [
        ("chain.sensor.bias_v", bias.is_none()),
        ("chain.sensor.temperature_k", t0.is_none()),
        ("chain.sensor.component_id", sensor_id.is_none()),
        ("chain.pcb", on.parasitics && pcb.is_none()),
        ("sipm_temperature", on.heat && inputs.sipm_temp_c.is_none()),
        ("supply_drop", on.drop && inputs.supply_loss_mv.is_none()),
    ] {
        if absent {
            issues.push(missing(path));
        }
    }
    let (Some(bias_v), Some(t0_k), Some(sensor_id)) = (bias, t0, sensor_id) else {
        return Err(issues);
    };
    if let (true, Some(t)) = (on.heat, inputs.sipm_temp_c) {
        let [lo, hi] = CHAIN_TEMP_K.map(|t| t - KELVIN);
        check("sipm_temperature", t, lo, hi, &mut issues);
    }
    if let (true, Some(v)) = (on.drop, inputs.supply_loss_mv) {
        check("supply_drop", v, -1e5, 1e5, &mut issues);
    }
    if let (true, Some(k)) = (on.heat, inputs.breakdown_coeff_mv_k) {
        check("breakdown_coeff", k, -1e3, 1e3, &mut issues);
    }
    if let (true, Some(d)) = (on.heat, inputs.dark_doubling_k) {
        check("dark_rate_doubling_k", [d, d], 0.1, 1e3, &mut issues);
    }

    let params = engine.sensor_parameters(&sensor_id)?;
    let has = |name: &str| params.get(name).is_some_and(|v| v.is_finite());
    let catalog_coeff = params
        .get("breakdown_temp_coeff_mv_per_k")
        .copied()
        .filter(|v| v.is_finite());
    let coeff = inputs
        .breakdown_coeff_mv_k
        .or(catalog_coeff.map(|k| [k, k]));
    if on.heat && coeff.is_none() {
        issues.push(missing("breakdown_coeff"));
    }
    if on.heat || on.drop {
        // The engine replaces these by defaults (or ignores the bias) when they are absent.
        for name in [
            "breakdown_v",
            "nominal_overvoltage_v",
            "pde_saturation_voltage_v",
            "gain",
        ] {
            if !has(name) {
                issues.push(missing(format!("sensor.{sensor_id}.{name}")));
            }
        }
        if catalog_coeff.is_some_and(|k| k != 0.0) && !has("reference_temperature_k") {
            issues.push(missing(format!(
                "sensor.{sensor_id}.reference_temperature_k"
            )));
        }
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    let mut runner = Runner {
        engine,
        base,
        pcb,
        bias_v,
        t0_k,
        params,
        dark_doubling_k: inputs.dark_doubling_k,
        direct: on.direct_temperature,
        chains: BTreeMap::new(),
        studies: BTreeMap::new(),
    };
    let temps = inputs.sipm_temp_c.unwrap_or_default();
    let losses = inputs.supply_loss_mv.unwrap_or_default();
    let coeffs = coeff.unwrap_or_default();
    let plan = [
        (
            "nominal",
            "Bugünkü zincir",
            "Chain as it is",
            false,
            false,
            false,
            true,
        ),
        (
            "heat",
            "Yalnız ısı",
            "Heat only",
            true,
            false,
            false,
            on.heat,
        ),
        (
            "drop",
            "Yalnız düşüm",
            "Supply drop only",
            false,
            true,
            false,
            on.drop,
        ),
        (
            "parasitics",
            "Yalnız parazit",
            "Parasitics only",
            false,
            false,
            true,
            on.parasitics,
        ),
        (
            "all",
            "Açık katkıların hepsi",
            "All enabled contributions",
            on.heat,
            on.drop,
            on.parasitics,
            true,
        ),
    ];
    let mut scenarios: Vec<Scenario> = Vec::new();
    for (id, tr, en, heat, drop, board, enabled) in plan {
        if !enabled {
            continue;
        }
        let mut corners = Vec::new();
        let loss_ends = if drop { ends(losses) } else { vec![0.0] };
        for &loss_mv in &loss_ends {
            if heat {
                for temp in ends(temps) {
                    for k in ends(coeffs) {
                        corners.push(Corner {
                            temp_c: Some(temp),
                            loss_mv,
                            coeff: Some(k),
                            board,
                        });
                    }
                }
            } else {
                corners.push(Corner {
                    temp_c: None,
                    loss_mv,
                    coeff: None,
                    board,
                });
            }
        }
        let cases = corners
            .into_iter()
            .map(|c| runner.case(id, c))
            .collect::<Result<Vec<_>, _>>()?;
        let metrics = spans(&cases, scenarios.first().map(|s| &s.cases[0]));
        scenarios.push(Scenario {
            id,
            label: text(tr, en),
            metrics,
            cases,
        });
    }

    let dark_unknown = on.heat
        && on.direct_temperature
        && inputs.dark_doubling_k.is_none()
        && runner.catalog_doubling().is_none()
        && temps.iter().any(|t| t + KELVIN != t0_k);
    let mut missing_inputs = Vec::new();
    let mut warnings = Vec::new();
    if dark_unknown {
        missing_inputs.push("dark_rate_doubling_k".to_string());
        warnings.push(text(
            "eksik girdi: dark_rate_doubling_k. Karanlık sayımın sıcaklıkla artışı ne istekte ne \
             katalogda var; ısılı durumlarda karanlık sayım verilmedi, enerji çözünürlüğü de bu \
             artışı içermez.",
            "missing input: dark_rate_doubling_k. Neither the request nor the catalog says how \
             the dark rate grows with temperature; it is not given for the heated cases, and the \
             energy resolution does not include that growth.",
        ));
    }
    if !runner.params.contains_key("dark_count_rate_kcps") {
        missing_inputs.push(format!("sensor.{sensor_id}.dark_count_rate_kcps"));
    }
    warnings.push(text(
        "Zamanlama ve enerji Monte Carlo sonucudur: istatistik belirsizliğinden (ctr_*_stat, \
         energy_peak_stat) küçük bir değişim, etki olarak okunmamalıdır.",
        "Timing and energy are Monte Carlo results: a change below their statistical uncertainty \
         (ctr_*_stat, energy_peak_stat) must not be read as an effect.",
    ));
    let timing_warning = scenarios[0].cases[0].chain["result"]["timing"]["warning"].clone();

    let t0_c = t0_k - KELVIN;
    let mut assumptions = vec![
        DetectorAssumption {
            key: "nominal_sensor_temperature",
            value: Some([t0_c; 2]),
            unit: "degC",
            note: text(
                "Zincir isteğindeki algılayıcı sıcaklığı; ısı katkısı bundan farktır",
                "Sensor temperature of the chain request; heat is the difference from it",
            ),
        },
        DetectorAssumption {
            key: "nominal_bias",
            value: Some([bias_v; 2]),
            unit: "V",
            note: text(
                "Zincir isteğindeki besleme; düşüm bundan çıkarılır",
                "Bias of the chain request; the supply loss is subtracted from it",
            ),
        },
    ];
    if on.heat {
        assumptions.push(DetectorAssumption {
            key: "sipm_temperature",
            value: Some(temps),
            unit: "degC",
            note: text(
                "SiPM sıcaklığı bütün alıcı yüzeyde aynı alındı",
                "One SiPM temperature over the whole active area",
            ),
        });
        assumptions.push(DetectorAssumption {
            key: "breakdown_coeff",
            value: Some(coeffs),
            unit: "mV/K",
            note: if inputs.breakdown_coeff_mv_k.is_some() {
                text("dVbr/dT: kullanıcı", "dV_br/dT: user")
            } else {
                text(
                    format!("dVbr/dT: katalog, {sensor_id}"),
                    format!("dV_br/dT: catalog, {sensor_id}"),
                )
            },
        });
        if let Some(d) = inputs
            .dark_doubling_k
            .or(runner.catalog_doubling())
            .filter(|_| on.direct_temperature)
        {
            assumptions.push(DetectorAssumption {
                key: "dark_rate_doubling",
                value: Some([d; 2]),
                unit: "K",
                note: text(
                    "Karanlık sayımı ikiye katlayan sıcaklık artışı; zincir yanıtındaki CTR \
                     karanlık sayımı içermez",
                    "Temperature step that doubles the dark rate; the CTR of the chain does not \
                     include dark counts",
                ),
            });
        }
        assumptions.push(DetectorAssumption {
            key: "direct_temperature",
            value: None,
            unit: "",
            note: if on.direct_temperature {
                text(
                    "Zincirde tek sıcaklık var: ön yükselteç geri besleme direnci de SiPM \
                     sıcaklığında sayıldı",
                    "The chain has one temperature: the feedback resistor of the preamplifier is \
                     taken at the SiPM temperature too",
                )
            } else {
                text(
                    "Kapalı: ısı yalnız kırılma gerilimini kaydırır; karanlık sayım ve ön \
                     yükselteç gürültüsü sıcaklıkla doğrudan değişmez",
                    "Off: heat only shifts the breakdown voltage; the dark rate and the \
                     preamplifier noise do not change with temperature directly",
                )
            },
        });
        assumptions.push(DetectorAssumption {
            key: "not_modelled_with_temperature",
            value: None,
            unit: "",
            note: text(
                "Kristal ışık verimi, sönüm direnci, SPTR ve darbe sabitlerinin sıcaklıkla \
                 değişimi modelde yok (ÖLÇÜLMEDİ)",
                "Temperature dependence of the crystal light yield, quenching resistor, SPTR, \
                 and pulse constants is not modelled (NOT MEASURED)",
            ),
        });
    }
    if on.drop {
        assumptions.push(DetectorAssumption {
            key: "supply_loss",
            value: Some(losses),
            unit: "mV",
            note: text(
                "Kaynak ile SiPM arasında iki hattın toplam durağan kaybı; SiPM akımının ısı ve \
                 karanlık sayımla artması düşüme geri beslenmez",
                "Static loss between source and SiPM, both rails together; the growth of the SiPM \
                 current with heat and dark rate is not fed back into it",
            ),
        });
    }
    if on.parasitics {
        assumptions.push(DetectorAssumption {
            key: "parasitics",
            value: None,
            unit: "",
            note: text(
                "Parazitler zincirde yalnız darbe biçimini ve zamanlamayı değiştirir; enerji \
                 tepesi, kazanç ve gürültü değişmez",
                "In the chain the parasitics change only the pulse shape and the timing, not the \
                 energy peak, gain, or noise",
            ),
        });
    }
    assumptions.push(DetectorAssumption {
        key: "interval_corners",
        value: None,
        unit: "",
        note: text(
            "Aralıklar bağımsız sayılır ve uçlarında çözülür. Aşırı gerilim, kazanç ve PDE için \
             sınırlar kesindir; karanlık sayım, enerji ve CTR için aradaki değerlerin sınır içinde \
             kaldığı garanti değildir",
            "Intervals are independent and solved at their corners. The bounds are exact for \
             overvoltage, gain, and PDE; for dark rate, energy, and CTR a value in between may \
             lie outside them",
        ),
    });

    Ok(ChainEffect {
        validation: text("ölçümle doğrulanmadı", "not validated by measurement"),
        timing_warning,
        contributions: on,
        assumptions,
        warnings,
        missing: missing_inputs,
        scenarios,
    })
}
