//! Request side of `POST /api/pcb/sim/detector`: the SiPM temperature and supply loss must be the
//! numbers of the board solvers. The detector chain itself is tested in
//! `crates/df-cli/tests/pcb_detector.rs`, next to the server routes it calls.

use df_core::{DfError, ErrorKind};
use df_pcb::sim::dc::simulate_dc;
use df_pcb::sim::detector::{board_inputs, handle_detector_request, DetectorRequest};
use df_pcb::sim::detector_chain::DetectorChain;
use df_pcb::sim::thermal::simulate_thermal;
use df_pcb::PcbDoc;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Every request here must be answered before the chain is asked.
struct NoChain;

impl DetectorChain for NoChain {
    fn chain(&self, _: &Value) -> Result<Value, Vec<DfError>> {
        panic!("chain called");
    }
    fn run(&self, _: &Value) -> Result<Value, Vec<DfError>> {
        panic!("run called");
    }
    fn sensor_parameters(&self, _: &str) -> Result<BTreeMap<String, f64>, Vec<DfError>> {
        panic!("catalog called");
    }
}

fn carrier() -> PcbDoc {
    PcbDoc::from_tia_carrier(2, true).unwrap()
}

/// Inputs of the thermal example of this board; illustrative, not measured.
fn thermal() -> Value {
    json!({
        "ambient_c": [22.0, 26.0],
        "convection_top_w_m2k": 10.0,
        "convection_bottom_w_m2k": 10.0,
        "emissivity_top": 0.85,
        "emissivity_bottom": 0.85,
        "copper_k_w_mk": 385.0,
        "dielectric_k_in_plane_w_mk": 0.8,
        "dielectric_k_through_w_mk": 0.3,
        "via_plating_mm": 0.02,
        "parts": [
            { "refdes": "X_TIA", "power_w": 0.2 },
            { "refdes": "D_SIPM", "power_w": 0.01, "theta_jb_k_w": 40.0 }
        ],
        "dc_nets": [{
            "net": "GND",
            "sources": [{ "pad": "J_BIAS.-", "voltage_v": 0.0 }],
            "loads": [{ "pad": "X_TIA.VEE", "current_a": [-0.05, -0.03] }]
        }],
        "grid_pitch_mm": 2.0
    })
}

fn vcc_drop() -> Value {
    json!({
        "net": "VCC",
        "sources": [{ "pad": "C_DEC.1", "voltage_v": 5.0 }],
        "loads": [{ "pad": "X_TIA.VCC", "current_a": [0.03, 0.05] }],
        "temperature_c": 40.0,
        "via_plating_mm": 0.02
    })
}

fn request(extra: Value) -> DetectorRequest {
    let mut v = json!({ "chain": { "pcb": { "doc": carrier(), "input_net": "det_in" } } });
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    serde_json::from_value(v).unwrap()
}

#[test]
fn temperature_and_loss_are_those_of_the_board_solvers() {
    let doc = carrier();
    let mut cfg = thermal();
    cfg["probe_pads"] = json!(["D_SIPM.K"]);
    let solved = simulate_thermal(&doc, &serde_json::from_value(cfg).unwrap()).unwrap();
    let dc = simulate_dc(&doc, &serde_json::from_value(vcc_drop()).unwrap()).unwrap();
    let gnd = solved.dc_nets[0].load_drop_mv[0];
    let vcc = dc.loads[0].drop_mv;
    assert!(gnd[1] < 0.0 && vcc[0] > 0.0, "{gnd:?} {vcc:?}");

    let got = board_inputs(&request(json!({
        "thermal": thermal(),
        "sipm_temperature": { "kind": "pad", "pad": "D_SIPM.K" },
        "supply_drop": [
            { "kind": "dc", "config": vcc_drop(), "load": "X_TIA.VCC", "rail": "supply" },
            { "kind": "thermal_net", "net": "gnd", "load": "X_TIA.VEE", "rail": "return" },
            { "kind": "given", "loss_mv": [1.0, 2.0], "source": "test value" }
        ]
    })))
    .unwrap();
    assert_eq!(got.sipm_temp_c, Some(solved.probes[0].temp_c));
    assert!(got.sipm_temp_c.unwrap()[0] > 22.0);
    let terms: Vec<[f64; 2]> = got.supply_loss_terms.iter().map(|t| t.loss_mv).collect();
    // the return rail rises, so its loss adds
    assert_eq!(terms, [vcc, [-gnd[1], -gnd[0]], [1.0, 2.0]]);
    let sum = got.supply_loss_mv.unwrap();
    for (k, s) in sum.iter().enumerate() {
        assert!((s - terms.iter().map(|t| t[k]).sum::<f64>()).abs() < 1e-12);
        assert!(*s > terms[2][k]);
    }

    let got = board_inputs(&request(json!({
        "contributions": { "drop": false },
        "thermal": thermal(),
        "sipm_temperature": { "kind": "junction", "refdes": "D_SIPM" }
    })))
    .unwrap();
    let sipm = solved.parts.iter().find(|p| p.refdes == "D_SIPM").unwrap();
    assert_eq!(got.sipm_temp_c, sipm.junction_temp_c);
    assert_eq!(got.supply_loss_mv, None);
}

#[test]
fn switched_off_contributions_need_no_input() {
    let got = board_inputs(&request(json!({
        "contributions": { "heat": false, "drop": false }
    })))
    .unwrap();
    assert_eq!(got, Default::default());
}

#[test]
fn missing_and_invalid_inputs_name_their_field() {
    let paths = |v: Value| -> Vec<String> {
        let mut full = json!({ "chain": {} });
        for (k, x) in v.as_object().unwrap() {
            full[k] = x.clone();
        }
        handle_detector_request(&full.to_string(), &NoChain)
            .unwrap_err()
            .into_iter()
            .map(|e| e.path.unwrap_or_default())
            .collect()
    };
    assert_eq!(paths(json!({})), ["sipm_temperature", "supply_drop"]);
    assert_eq!(
        paths(json!({
            "sipm_temperature": { "kind": "pad", "pad": "D_SIPM.K" },
            "supply_drop": [{ "kind": "given", "loss_mv": 3.0, "source": " " }]
        })),
        ["supply_drop[0].source", "thermal", "chain.pcb.doc"]
    );
    let board = json!({ "pcb": { "doc": carrier(), "input_net": "det_in" } });
    let mut no_theta = thermal();
    no_theta["parts"][1]
        .as_object_mut()
        .unwrap()
        .remove("theta_jb_k_w");
    assert_eq!(
        paths(json!({
            "chain": board,
            "contributions": { "drop": false },
            "thermal": no_theta,
            "sipm_temperature": { "kind": "junction", "refdes": "D_SIPM" }
        })),
        ["thermal.parts[D_SIPM].theta_jb_k_w"]
    );
    let mut no_current = vcc_drop();
    no_current["loads"][0]
        .as_object_mut()
        .unwrap()
        .remove("current_a");
    assert_eq!(
        paths(json!({
            "chain": board,
            "contributions": { "heat": false },
            "supply_drop": [
                { "kind": "dc", "config": no_current, "load": "X_TIA.VCC", "rail": "supply" }
            ]
        })),
        ["supply_drop[0].config.loads[0].current_a"]
    );
    assert_eq!(
        paths(json!({
            "chain": board,
            "contributions": { "heat": false },
            "supply_drop": [
                { "kind": "dc", "config": vcc_drop(), "load": "R_BIAS.1", "rail": "supply" }
            ]
        })),
        ["supply_drop[0].load"]
    );

    for bad in ["{", r#"{"chain":{},"extra":1}"#, "{}"] {
        let e = handle_detector_request(bad, &NoChain).unwrap_err();
        assert_eq!(e[0].kind, ErrorKind::BadRequest, "{bad}");
    }
}

#[test]
fn origin_text_is_localized_in_tr_and_en() {
    let got = board_inputs(&request(json!({
        "thermal": thermal(),
        "sipm_temperature": { "kind": "pad", "pad": "D_SIPM.K" },
        "supply_drop": [
            { "kind": "dc", "config": vcc_drop(), "load": "X_TIA.VCC", "rail": "supply" },
            { "kind": "thermal_net", "net": "gnd", "load": "X_TIA.VEE", "rail": "return" },
            { "kind": "given", "loss_mv": [1.0, 2.0], "source": "illustrative" },
            { "kind": "given", "loss_mv": 3.0, "source": "temsilî" }
        ]
    })))
    .unwrap();
    let temp_orig = got.sipm_temp_origin_text.as_ref().unwrap();
    assert_eq!(temp_orig.tr, "ısıl çözüm: D_SIPM.K");
    assert_eq!(temp_orig.en, "thermal: D_SIPM.K");

    assert_eq!(
        got.supply_loss_terms[0].origin_text.tr,
        "DC çözüm: VCC X_TIA.VCC"
    );
    assert_eq!(got.supply_loss_terms[0].origin_text.en, "DC: VCC X_TIA.VCC");
    assert_eq!(got.supply_loss_terms[1].origin, "thermal: 0 X_TIA.VEE");
    assert_eq!(
        got.supply_loss_terms[1].origin_text.tr,
        "ısıl çözüm: 0 X_TIA.VEE"
    );
    assert_eq!(
        got.supply_loss_terms[1].origin_text.en,
        "thermal: 0 X_TIA.VEE"
    );
    assert_eq!(got.supply_loss_terms[2].origin_text.tr, "temsilî");
    assert_eq!(got.supply_loss_terms[2].origin_text.en, "illustrative");
    assert_eq!(got.supply_loss_terms[3].origin_text.tr, "temsilî");
    assert_eq!(got.supply_loss_terms[3].origin_text.en, "illustrative");

    let junc = board_inputs(&request(json!({
        "contributions": { "drop": false },
        "thermal": thermal(),
        "sipm_temperature": { "kind": "junction", "refdes": "D_SIPM" }
    })))
    .unwrap();
    let junc_orig = junc.sipm_temp_origin_text.as_ref().unwrap();
    assert_eq!(junc_orig.tr, "ısıl çözüm: Tj(D_SIPM)");
    assert_eq!(junc_orig.en, "thermal: Tj(D_SIPM)");
}
