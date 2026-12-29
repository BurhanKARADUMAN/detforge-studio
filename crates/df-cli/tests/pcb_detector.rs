//! `df_pcb::sim::detector_chain` against the real `/api/chain/v1` and `/api/run`.
//!
//! No crate that these tests may touch depends on both `df-pcb` and `df-server`, so the module is
//! compiled here from its source file. It needs three helpers of `sim/dc.rs`, repeated below.
//! Criteria were written before the first run: `.agent/pcb_sim/detector_criteria.md`.

#[path = "."] // else the path below starts in tests/sim, a folder that is not there (Linux refuses that)
mod sim {
    pub mod dc {
        use df_core::DfError;

        #[derive(Debug, Clone, PartialEq, serde::Serialize)]
        pub struct Text {
            pub tr: String,
            pub en: String,
        }
        pub fn text(tr: impl Into<String>, en: impl Into<String>) -> Text {
            Text {
                tr: tr.into(),
                en: en.into(),
            }
        }
        pub fn missing(path: impl Into<String>) -> DfError {
            let path = path.into();
            DfError::invalid(
                path.clone(),
                format!("eksik girdi: {path} (missing input: {path})"),
            )
        }
    }
    #[path = "../../df-pcb/src/sim/detector_chain.rs"]
    pub mod detector_chain;
}

use df_core::{DfError, ErrorKind};
use df_server::{load_catalog_cached, run_sync_route, workbench_route};
use serde_json::{json, Value};
use sim::detector_chain::{
    evaluate_detector, ChainEffect, Contributions, DetectorChain, OperatingInputs, Scenario,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

const S14160: &str = "hamamatsu.s14160_3050hs";
/// Reference temperature of the catalog entry (25 degC).
const T0_K: f64 = 298.15;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn reply(code: u16, body: &[u8]) -> Result<Value, Vec<DfError>> {
    let v: Value = serde_json::from_slice(body).unwrap();
    if code == 200 {
        return Ok(v);
    }
    Err(
        serde_json::from_value(v["issues"].clone()).unwrap_or_else(|_| {
            vec![DfError::new(
                ErrorKind::from_http_status(code),
                v.to_string(),
            )]
        }),
    )
}

/// The routes of the server, as its endpoint would pass them.
struct Server;

impl DetectorChain for Server {
    fn chain(&self, body: &Value) -> Result<Value, Vec<DfError>> {
        let body = serde_json::to_vec(body).unwrap();
        let r = workbench_route("POST", "/api/chain/v1", &body, &root()).unwrap();
        reply(r.code, &r.body)
    }
    fn run(&self, body: &Value) -> Result<Value, Vec<DfError>> {
        let r = run_sync_route(&root(), &serde_json::to_vec(body).unwrap());
        reply(r.code, &r.body)
    }
    fn sensor_parameters(&self, id: &str) -> Result<BTreeMap<String, f64>, Vec<DfError>> {
        let catalog =
            load_catalog_cached(&root()).map_err(|e| vec![DfError::new(ErrorKind::Internal, e)])?;
        let c = catalog
            .get(id)
            .map_err(|e| vec![DfError::invalid("chain.sensor.component_id", e.to_string())])?;
        Ok(c.manifest.parameters.clone().into_iter().collect())
    }
}

/// The same server with some catalog parameters taken away.
struct Without(&'static [&'static str]);

impl DetectorChain for Without {
    fn chain(&self, body: &Value) -> Result<Value, Vec<DfError>> {
        Server.chain(body)
    }
    fn run(&self, body: &Value) -> Result<Value, Vec<DfError>> {
        Server.run(body)
    }
    fn sensor_parameters(&self, id: &str) -> Result<BTreeMap<String, f64>, Vec<DfError>> {
        let mut p = Server.sensor_parameters(id)?;
        p.retain(|k, _| !self.0.contains(&k.as_str()));
        Ok(p)
    }
}

fn request(board: bool) -> Value {
    let mut v = json!({
        "crystal": { "component_id": "scint.lyso_ce", "size_mm": [2.0, 2.0, 3.0] },
        "sensor": { "component_id": S14160, "bias_v": 40.7, "temperature_k": T0_K },
        "coupling": { "optical_collection_eff": 0.45 },
        "preamp": { "rf_ohm": 50.0, "bw_mhz": 300.0, "vcc_v": 5.0 },
        "source": { "energy_kev": 511.0, "events": 1500, "seed": 2026 }
    });
    if board {
        let r = workbench_route("GET", "/api/pcb-doc/example", b"", &root()).unwrap();
        let doc = reply(r.code, &r.body).unwrap();
        let doc = doc.get("doc").cloned().unwrap_or(doc);
        v["pcb"] = json!({ "doc": doc, "input_net": "det_in" });
    }
    v
}

fn only(heat: bool, drop: bool, parasitics: bool) -> Contributions {
    Contributions {
        heat,
        drop,
        parasitics,
        direct_temperature: true,
    }
}

fn value(e: &ChainEffect, scenario: &str, key: &str) -> f64 {
    let cases = &e.scenario(scenario).unwrap().cases;
    assert_eq!(cases.len(), 1);
    cases[0].values[key].unwrap()
}

fn assert_rel(got: f64, want: f64) {
    assert!(
        (got / want - 1.0).abs() <= 1e-9,
        "got {got}, expected {want}"
    );
}

#[test]
fn zero_coefficient_and_zero_drop_return_the_chain_unchanged() {
    // the board is 25 K warmer than the sensor temperature of the chain
    let inputs = OperatingInputs {
        sipm_temp_c: Some([50.0; 2]),
        supply_loss_mv: Some([0.0; 2]),
        breakdown_coeff_mv_k: Some([0.0; 2]),
        dark_doubling_k: None,
    };
    for board in [false, true] {
        let req = request(board);
        let today = Server.chain(&req).unwrap();
        let mut on = only(true, true, board);
        on.direct_temperature = false;
        let e = evaluate_detector(&Server, &req, on, &inputs).unwrap();
        let all = &e.scenario("all").unwrap().cases[0];
        assert_eq!(all.chain, today, "board: {board}");
        assert_eq!(all.sipm_temp_c, 50.0);
        assert_eq!(today["board"].is_null(), !board);
        for m in e.scenario("heat").unwrap().metrics.iter() {
            assert_eq!(m.change, Some([0.0; 2]), "{}", m.key);
        }

        // With the direct temperature effects the SiPM charge is still the same number; the
        // Johnson noise and the unknown dark rate are not.
        let e = evaluate_detector(&Server, &req, only(true, true, board), &inputs).unwrap();
        for key in ["overvoltage_v", "gain", "pde", "single_cell_charge_pc"] {
            let m = e.scenario("all").unwrap().metric(key).unwrap();
            let c = m.change.unwrap();
            assert!(c[0].abs() <= 1e-12 * m.range.unwrap()[0], "{key}: {c:?}");
        }
        let noise = e.scenario("all").unwrap().metric("noise_rms_mv").unwrap();
        assert!(noise.change.unwrap()[0] > 0.0);
        assert_eq!(e.missing, ["dark_rate_doubling_k"]);
        let heat = e.scenario("heat").unwrap();
        assert_eq!(heat.metric("dark_count_rate_kcps").unwrap().range, None);
    }
}

/// S14160-3050HS: V_br 38.0 V at 25 degC, 34 mV/K, V_ov 2.7 V nominal, gain 2.5e6, 500 kcps.
#[test]
fn gain_shift_matches_the_hand_calculation() {
    let inputs = OperatingInputs {
        sipm_temp_c: Some([35.0; 2]),
        supply_loss_mv: Some([60.0; 2]),
        breakdown_coeff_mv_k: None,
        dark_doubling_k: Some(8.0),
    };
    let e = evaluate_detector(&Server, &request(false), only(true, true, false), &inputs).unwrap();
    // +10 K: 0.34 V less overvoltage; 60 mV drop: 0.06 V less
    for (id, vov, gain, percent) in [
        ("nominal", 2.70, 2_500_000.0, 0.0),
        ("heat", 2.36, 2_185_185.185_185, -12.592_592_593),
        ("drop", 2.64, 2_444_444.444_444, -2.222_222_222),
        ("all", 2.30, 2_129_629.629_630, -14.814_814_815),
    ] {
        assert_rel(value(&e, id, "overvoltage_v"), vov);
        assert_rel(value(&e, id, "gain"), gain);
        assert_rel(
            value(&e, id, "single_cell_charge_pc"),
            gain * 1.602_176_634e-7,
        );
        let change = value(&e, id, "gain") / value(&e, "nominal", "gain") - 1.0;
        assert!((100.0 * change - percent).abs() < 1e-7, "{id}: {change}");
        let pde = (1.0 - (-vov / 3.0_f64).exp()) / (1.0 - (-0.9_f64).exp());
        assert_rel(value(&e, id, "pde") / value(&e, "nominal", "pde"), pde);
    }
    assert_rel(value(&e, "heat", "breakdown_v"), 38.34);
    assert_rel(value(&e, "drop", "breakdown_v"), 38.0);
    let dark = 500.0 * 2.36 / 2.7 * 1.25_f64.exp2();
    assert_rel(value(&e, "heat", "dark_count_rate_kcps"), dark);
    assert_rel(
        value(&e, "drop", "dark_count_rate_kcps"),
        500.0 * 2.64 / 2.7,
    );
    assert!(e.missing.is_empty());

    // The energy peak follows gain x PDE. Microcell saturation and crosstalk also move, so only
    // the direction is a prediction made by hand.
    assert!(value(&e, "heat", "energy_peak_mv") < value(&e, "drop", "energy_peak_mv"));
    assert!(value(&e, "drop", "energy_peak_mv") < value(&e, "nominal", "energy_peak_mv"));
    assert!(value(&e, "all", "ctr_leading_edge_ps") > 0.0);
    assert_eq!(e.timing_warning["severity"], "fail");
}

/// The overvoltage follows the user coefficient (50 mV/K), or the catalog one (34 mV/K) without it,
/// whether the chain or this module makes the shift.
#[test]
fn user_coefficient_replaces_the_catalog_one() {
    let mut inputs = OperatingInputs {
        sipm_temp_c: Some([35.0; 2]),
        breakdown_coeff_mv_k: Some([50.0; 2]),
        ..OperatingInputs::default()
    };
    for direct in [true, false] {
        let mut on = only(true, false, false);
        on.direct_temperature = direct;
        inputs.breakdown_coeff_mv_k = Some([50.0; 2]);
        let e = evaluate_detector(&Server, &request(false), on, &inputs).unwrap();
        assert_rel(value(&e, "heat", "overvoltage_v"), 2.2);
        assert_rel(value(&e, "heat", "breakdown_v"), 38.5);
        inputs.breakdown_coeff_mv_k = None;
        let e = evaluate_detector(&Server, &request(false), on, &inputs).unwrap();
        assert_rel(value(&e, "heat", "overvoltage_v"), 2.36);
    }
}

#[test]
fn contributions_switch_on_and_off_one_by_one() {
    let inputs = OperatingInputs {
        sipm_temp_c: Some([31.0; 2]),
        supply_loss_mv: Some([45.0; 2]),
        ..OperatingInputs::default()
    };
    let req = request(true);
    let full = evaluate_detector(&Server, &req, Contributions::default(), &inputs).unwrap();
    let ids: Vec<&str> = full.scenarios.iter().map(|s| s.id).collect();
    assert_eq!(ids, ["nominal", "heat", "drop", "parasitics", "all"]);

    let mut bare = req.clone();
    bare.as_object_mut().unwrap().remove("pcb");
    let chain = |id: &str| full.scenario(id).unwrap().cases[0].chain.clone();
    assert_eq!(chain("nominal"), Server.chain(&bare).unwrap());
    assert_eq!(chain("parasitics"), Server.chain(&req).unwrap());

    let same = |a: &Scenario, b: &Scenario| {
        assert_eq!(a.cases, b.cases);
        assert_eq!(a.metrics, b.metrics);
    };
    // each one alone: no input of the others is needed, and it equals its part of the full run
    let absent = OperatingInputs::default();
    let heat_only = OperatingInputs {
        supply_loss_mv: None,
        ..inputs.clone()
    };
    let drop_only = OperatingInputs {
        sipm_temp_c: None,
        ..inputs.clone()
    };
    for (id, on, req, inputs) in [
        ("heat", only(true, false, false), &bare, &heat_only),
        ("drop", only(false, true, false), &bare, &drop_only),
        ("parasitics", only(false, false, true), &req, &absent),
    ] {
        let e = evaluate_detector(&Server, req, on, inputs).unwrap();
        assert_eq!(e.scenarios.len(), 3, "{id}");
        same(e.scenario(id).unwrap(), full.scenario(id).unwrap());
        same(e.scenario("all").unwrap(), full.scenario(id).unwrap());
    }
    let none = evaluate_detector(&Server, &req, only(false, false, false), &absent).unwrap();
    same(
        none.scenario("all").unwrap(),
        full.scenario("nominal").unwrap(),
    );

    // and each one really acts
    let v = |id: &str, key: &str| value(&full, id, key);
    assert!(v("heat", "gain") < v("nominal", "gain"));
    assert!(v("drop", "gain") < v("nominal", "gain"));
    assert_eq!(v("parasitics", "gain"), v("nominal", "gain"));
    assert!(v("all", "gain") < v("heat", "gain").min(v("drop", "gain")));
    assert_ne!(
        v("parasitics", "rise_time_10_90_ns"),
        v("nominal", "rise_time_10_90_ns")
    );
}

#[test]
fn intervals_are_solved_at_their_corners() {
    let inputs = OperatingInputs {
        sipm_temp_c: Some([30.0, 40.0]),
        supply_loss_mv: Some([10.0, 50.0]),
        breakdown_coeff_mv_k: Some([30.0, 38.0]),
        dark_doubling_k: None,
    };
    let e = evaluate_detector(&Server, &request(false), only(true, true, false), &inputs).unwrap();
    assert_eq!(e.scenario("all").unwrap().cases.len(), 8);
    let vov = e.scenario("all").unwrap().metric("overvoltage_v").unwrap();
    let [lo, hi] = vov.range.unwrap();
    assert_rel(lo, 2.7 - 0.050 - 15.0 * 0.038);
    assert_rel(hi, 2.7 - 0.010 - 5.0 * 0.030);
    let change = vov.change.unwrap();
    assert!((change[0] + 0.62).abs() < 1e-9 && (change[1] + 0.16).abs() < 1e-9);
}

#[test]
fn missing_and_invalid_inputs_name_their_field() {
    let good = OperatingInputs {
        sipm_temp_c: Some([35.0; 2]),
        supply_loss_mv: Some([60.0; 2]),
        ..OperatingInputs::default()
    };
    let paths = |engine: &dyn DetectorChain, req: &Value, on, inputs: &OperatingInputs| {
        evaluate_detector(engine, req, on, inputs)
            .unwrap_err()
            .into_iter()
            .map(|e| (e.path.unwrap_or_default(), e.message))
            .collect::<Vec<_>>()
    };
    let bare = request(false);
    let errs = paths(
        &Server,
        &bare,
        Contributions::default(),
        &OperatingInputs::default(),
    );
    let names: Vec<&str> = errs.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(names, ["chain.pcb", "sipm_temperature", "supply_drop"]);
    assert!(errs.iter().all(|e| e.1.starts_with("eksik girdi: ")));

    let on = only(true, true, false);
    let errs = paths(
        &Without(&["breakdown_temp_coeff_mv_per_k", "nominal_overvoltage_v"]),
        &bare,
        on,
        &good,
    );
    assert_eq!(errs[0].0, "breakdown_coeff");
    assert_eq!(errs[1].0, format!("sensor.{S14160}.nominal_overvoltage_v"));

    let mut no_events = bare.clone();
    no_events["source"]
        .as_object_mut()
        .unwrap()
        .remove("events");
    let errs = paths(&Server, &no_events, on, &good);
    assert_eq!(errs[0].0, "chain.source.events");

    // 3 V of loss leaves no overvoltage: an error of the chain, with the scenario in front
    let dead = OperatingInputs {
        supply_loss_mv: Some([3000.0; 2]),
        ..good.clone()
    };
    let errs = paths(&Server, &bare, on, &dead);
    assert_eq!(errs[0].0, "chain.sensor.bias_v");
    assert!(errs[0].1.starts_with("[drop] "), "{}", errs[0].1);

    let hot = OperatingInputs {
        sipm_temp_c: Some([200.0; 2]),
        ..good
    };
    assert_eq!(paths(&Server, &bare, on, &hot)[0].0, "sipm_temperature");
}
