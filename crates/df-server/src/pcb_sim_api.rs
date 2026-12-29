//! Stateless HTTP API of the board simulations (`df_pcb::sim`).
//!
//! Endpoints (wired via `workbench_route`):
//! - `POST /api/pcb/sim/dc`: voltage drop and current density of one net.
//! - `POST /api/pcb/sim/thermal`: board temperature, optionally with the copper loss of DC nets.
//! - `POST /api/pcb/sim/power-tree`: sources, regulators, and loads.
//! - `POST /api/pcb/sim/detector`: effect on the SiPM, through the routes `/api/chain/v1` and
//!   `/api/run` of this server.
//! - `POST /api/pcb/sim/advice`: recommendations that were re-solved on a changed copy.
//! - `GET /api/pcb/sim/references`: convection intervals with their literature source.
//!
//! Every input comes from the request. A missing one is a `422` that names its field.

use crate::pcb_doc_api::DocApiResult;
use crate::{chain_api, load_catalog_cached, run_sync_route};
use df_core::{DfError, ErrorKind};
use df_pcb::sim::detector_chain::DetectorChain;
use df_pcb::sim::{advice, dc, detector, power_tree, thermal};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

type Issues = Vec<DfError>;

/// The detector routes of this server.
struct ServerChain<'a> {
    root: &'a Path,
}

impl DetectorChain for ServerChain<'_> {
    fn chain(&self, body: &Value) -> Result<Value, Issues> {
        chain_api::handle(self.root, &body.to_string()).map_err(|(_, issues)| issues)
    }

    fn run(&self, body: &Value) -> Result<Value, Issues> {
        let r = run_sync_route(self.root, body.to_string().as_bytes());
        let v: Value = serde_json::from_slice(&r.body)
            .map_err(|e| vec![DfError::new(ErrorKind::Internal, format!("/api/run: {e}"))])?;
        if r.code == 200 {
            return Ok(v);
        }
        let message = v["error"].as_str().unwrap_or("/api/run failed").to_string();
        let kind = ErrorKind::from_http_status(r.code);
        Err(vec![DfError::new(kind, message)])
    }

    fn sensor_parameters(&self, id: &str) -> Result<BTreeMap<String, f64>, Issues> {
        let catalog = load_catalog_cached(self.root)
            .map_err(|e| vec![DfError::new(ErrorKind::Internal, e)])?;
        let sensor = catalog
            .get(id)
            .map_err(|e| vec![DfError::invalid("chain.sensor.component_id", e.to_string())])?;
        Ok(sensor.manifest.parameters.clone().into_iter().collect())
    }
}

fn answer<T: Serialize>(r: Result<T, Issues>) -> DocApiResult {
    match r {
        Ok(v) => serde_json::to_value(v).map_err(|e| {
            let e = DfError::new(ErrorKind::Internal, e.to_string());
            (500, vec![e])
        }),
        Err(issues) => {
            let code = issues.first().map_or(500, |e| e.kind.http_status());
            Err((code, issues))
        }
    }
}

/// `POST /api/pcb/sim/<solver>`.
pub fn handle(root: &Path, path: &str, body: &str) -> DocApiResult {
    match path.strip_prefix("/api/pcb/sim/") {
        Some("dc") => answer(dc::handle_dc_request(body)),
        Some("thermal") => answer(thermal::handle_thermal_request(body)),
        Some("power-tree") => answer(power_tree::handle_power_tree_request(body)),
        Some("detector") => answer(detector::handle_detector_request(
            body,
            &ServerChain { root },
        )),
        Some("advice") => answer(advice::handle_advice_request(body)),
        _ => {
            let e = DfError::new(ErrorKind::NotFound, format!("no such simulation: {path}"));
            Err((404, vec![e]))
        }
    }
}

/// `GET /api/pcb/sim/references`.
pub fn handle_references() -> DocApiResult {
    Ok(json!({ "convection": thermal::convection_reference_intervals() }))
}

#[cfg(test)]
mod tests {
    use crate::workbench_route;
    use serde_json::{json, Value};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn post(path: &str, body: &Value) -> (u16, Value) {
        let r = workbench_route("POST", path, body.to_string().as_bytes(), &root()).unwrap();
        (r.code, serde_json::from_slice(&r.body).unwrap())
    }

    fn carrier() -> Value {
        let (code, v) = post("/api/pcb-doc/example", &json!({ "kind": "tia_carrier" }));
        assert_eq!(code, 200);
        v["doc"].clone()
    }

    /// Illustrative inputs, not measurements.
    fn vcc() -> Value {
        json!({
            "net": "VCC",
            "sources": [{ "pad": "C_DEC.1", "voltage_v": 5.0 }],
            "loads": [{ "pad": "X_TIA.VCC", "current_a": 0.05 }],
            "temperature_c": 25.0,
            "via_plating_mm": 0.02
        })
    }

    #[test]
    fn a_missing_input_names_its_field_and_unknown_solvers_are_404() {
        let mut cfg = vcc();
        cfg.as_object_mut().unwrap().remove("temperature_c");
        let (code, v) = post(
            "/api/pcb/sim/dc",
            &json!({ "doc": carrier(), "config": cfg }),
        );
        assert_eq!(code, 422);
        assert_eq!(v["issues"][0]["path"], "config.temperature_c");
        assert_eq!(post("/api/pcb/sim/none", &json!({})).0, 404);
        let r = workbench_route("POST", "/api/pcb/sim/dc", b"{", &root()).unwrap();
        assert_eq!(r.code, 400);
        let r = workbench_route("GET", "/api/pcb/sim/references", b"", &root()).unwrap();
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert!(v["convection"][0]["source"].as_str().unwrap().len() > 10);
    }

    /// The patch of a recommendation gives the drop that the recommendation states.
    #[test]
    fn applying_the_patch_of_every_dc_recommendation_gives_its_stated_result() {
        let doc = carrier();
        let cfg = vcc();
        let (code, base) = post("/api/pcb/sim/dc", &json!({ "doc": doc, "config": cfg }));
        assert_eq!(code, 200, "{base}");
        let (code, v) = post(
            "/api/pcb/sim/advice",
            &json!({ "doc": doc, "config": { "dc": { "dc": cfg } } }),
        );
        assert_eq!(code, 200, "{v}");
        let items = v["recommendations"].as_array().unwrap();
        assert!(!items.is_empty());
        for item in items {
            let mut changed = doc.clone();
            for kind in ["tracks", "vias", "zones"] {
                for x in item["patch"][kind].as_array().into_iter().flatten() {
                    let list = changed[kind].as_array_mut().unwrap();
                    match list.iter_mut().find(|y| y["id"] == x["id"]) {
                        Some(y) => *y = x.clone(),
                        None => list.push(x.clone()),
                    }
                }
            }
            if !item["patch"]["stackup"].is_null() {
                changed["board"]["stackup"] = item["patch"]["stackup"].clone();
            }
            assert_ne!(changed, doc, "{}", item["id"]);
            let mut cfg = cfg.clone();
            cfg["grid_pitch_mm"] = base["mesh"]["pitch_mm"].clone();
            let (code, r) = post("/api/pcb/sim/dc", &json!({ "doc": changed, "config": cfg }));
            assert_eq!(code, 200, "{r}");
            let got = r["loads"][0]["drop_mv"][1].as_f64().unwrap();
            let want = item["primary_metric"]["after"][1].as_f64().unwrap();
            assert!((got - want).abs() <= 1e-9 * want.abs(), "{got} {want}");
        }
    }

    #[test]
    fn detector_goes_through_the_routes_of_this_server() {
        let body = json!({
            "chain": {
                "crystal": { "component_id": "scint.lyso_ce", "size_mm": [2.0, 2.0, 3.0] },
                "sensor": {
                    "component_id": "hamamatsu.s14160_3050hs",
                    "bias_v": 40.7,
                    "temperature_k": 298.15
                },
                "coupling": { "optical_collection_eff": 0.45 },
                "preamp": { "rf_ohm": 50.0, "bw_mhz": 300.0, "vcc_v": 5.0 },
                "source": { "energy_kev": 511.0, "events": 1000, "seed": 1 }
            },
            "contributions": { "heat": true, "drop": false, "parasitics": false },
            "sipm_temperature": { "kind": "given", "value_c": 35.0, "source": "test value" }
        });
        let (code, v) = post("/api/pcb/sim/detector", &body);
        assert_eq!(code, 200, "{v}");
        // 34 mV/K over 10 K (hand value, see crates/df-cli/tests/pcb_detector.rs)
        let all = v["scenarios"].as_array().unwrap().last().unwrap();
        assert_eq!(all["id"], "all");
        let over = all["metrics"][1]["range"][0].as_f64().unwrap();
        assert!((over - 2.36).abs() < 1e-9, "{over}");
    }

    fn apply_board_patch(doc: &Value, patch: &Value) -> Value {
        let mut changed = doc.clone();
        for kind in ["tracks", "vias", "zones"] {
            for x in patch[kind].as_array().into_iter().flatten() {
                let list = changed[kind].as_array_mut().unwrap();
                match list.iter_mut().find(|y| y["id"] == x["id"]) {
                    Some(y) => *y = x.clone(),
                    None => list.push(x.clone()),
                }
            }
        }
        if !patch["stackup"].is_null() {
            changed["board"]["stackup"] = patch["stackup"].clone();
        }
        changed
    }

    fn scenario_metric(det: &Value, scenario_id: &str, key: &str) -> f64 {
        let sc = det["scenarios"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == scenario_id)
            .unwrap();
        sc["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["key"] == key)
            .unwrap()["range"][0]
            .as_f64()
            .unwrap()
    }

    fn faulty_sipm_tia_carrier() -> Value {
        let mut doc = carrier();
        let nets = doc["nets"].as_array_mut().unwrap();
        nets.push(json!({
            "id": "net-vsup-thin",
            "name": "V_SUP_THIN",
            "class": "default"
        }));
        let fps = doc["footprints"].as_object_mut().unwrap();
        fps.insert(
            "LDO_REG".to_string(),
            json!({
                "name": "LDO_REG",
                "description": "Illustrative SMD regulator package for SM.6 acceptance",
                "courtyard": { "min_x": -2.0, "min_y": -2.2, "max_x": 2.0, "max_y": 1.5 },
                "pads": [{
                    "num": "1",
                    "kind": "smd",
                    "shape": "rect",
                    "x": 0.0,
                    "y": -1.7,
                    "rot": 0.0,
                    "w": 0.6,
                    "h": 0.6,
                    "layers": ["F.Cu", "F.Mask", "F.Paste"]
                }]
            }),
        );
        fps.insert(
            "TP_SUP_PAD".to_string(),
            json!({
                "name": "TP_SUP_PAD",
                "description": "Illustrative supply feed tap pad for SM.6 acceptance",
                "courtyard": { "min_x": -0.8, "min_y": -0.8, "max_x": 0.8, "max_y": 0.8 },
                "pads": [{
                    "num": "1",
                    "kind": "smd",
                    "shape": "rect",
                    "x": 0.0,
                    "y": 0.0,
                    "rot": 0.0,
                    "w": 0.6,
                    "h": 0.6,
                    "layers": ["F.Cu", "F.Mask", "F.Paste"]
                }]
            }),
        );
        let parts = doc["parts"].as_array_mut().unwrap();
        parts.push(json!({
            "id": "part-u-reg",
            "refdes": "U_REG",
            "value": "LDO 1.8V",
            "footprint_ref": "LDO_REG",
            "x": 10.5,
            "y": 6.5,
            "rot": 0.0,
            "side": "top",
            "locked": false,
            "pad_nets": { "1": "V_SUP_THIN" }
        }));
        parts.push(json!({
            "id": "part-tp-sup",
            "refdes": "TP_SUP",
            "value": "TP",
            "footprint_ref": "TP_SUP_PAD",
            "x": 26.5,
            "y": 2.0,
            "rot": 0.0,
            "side": "top",
            "locked": false,
            "pad_nets": { "1": "V_SUP_THIN" }
        }));
        let tracks = doc["tracks"].as_array_mut().unwrap();
        tracks.push(json!({
            "id": "trk-vsup-1",
            "net": "V_SUP_THIN",
            "layer": "F.Cu",
            "width": 0.15,
            "a": [10.5, 4.8],
            "b": [10.5, 2.0]
        }));
        tracks.push(json!({
            "id": "trk-vsup-2",
            "net": "V_SUP_THIN",
            "layer": "F.Cu",
            "width": 0.15,
            "a": [10.5, 2.0],
            "b": [26.5, 2.0]
        }));
        doc
    }

    #[test]
    fn sm6_sipm_tia_acceptance_all_three_improve_after_advice() {
        let doc_before = faulty_sipm_tia_carrier();
        let (code, drc_b) = post(
            "/api/pcb-doc/convert",
            &json!({ "mode": "drc", "doc": doc_before }),
        );
        assert_eq!(code, 200, "{drc_b}");
        assert_eq!(drc_b["drc"]["summary"]["error_count"], 0, "{drc_b}");

        // Single consistent physical operating point (illustrative, not a measurement):
        // U_REG regulates 5.0 V -> 1.8 V (max 0.5 A) and supplies the exact same 0.22 A carried
        // by V_SUP_THIN from U_REG.1 to TP_SUP.1 (LDO loss = (5.0 - 1.8) * 0.22 + 5.0 * 0.005
        // = 0.729 W; Buck loss at eta=0.88, Iq=1 mA = 0.059 W).
        let rail_voltage_v = 1.8;
        let rail_current_a = 0.22;
        let reg_max_current_a = 0.5;
        let ldo_vin_v = 5.0;
        let ldo_iq_a = 0.005;

        let dc_cfg = json!({
            "net": "V_SUP_THIN",
            "sources": [{ "pad": "U_REG.1", "voltage_v": rail_voltage_v }],
            "loads": [{ "pad": "TP_SUP.1", "current_a": rail_current_a }],
            "temperature_c": 55.0,
            "via_plating_mm": 0.025
        });
        let pt_ldo = json!({
            "sources": [{ "id": "J_IN", "voltage_v": ldo_vin_v, "max_current_a": 1.0 }],
            "regulators": [{
                "id": "U_REG",
                "upstream": "J_IN",
                "kind": "ldo",
                "vout_v": rail_voltage_v,
                "max_current_a": reg_max_current_a,
                "quiescent_current_a": ldo_iq_a,
                "dropout_v": 1.0,
                "theta_ja_k_w": 50.0
            }],
            "loads": [{ "id": "V_SUP_THIN_LOAD", "upstream": "U_REG", "current_a": rail_current_a }],
            "ambient_c": 25.0
        });
        let th_cfg = |reg_power_w: f64| {
            json!({
                "ambient_c": 25.0,
                "convection_top_w_m2k": 15.0,
                "convection_bottom_w_m2k": 15.0,
                "emissivity_top": 0.85,
                "emissivity_bottom": 0.85,
                "copper_k_w_mk": 385.0,
                "dielectric_k_in_plane_w_mk": 0.8,
                "dielectric_k_through_w_mk": 0.3,
                "via_plating_mm": 0.025,
                "parts": [
                    { "refdes": "U_REG", "power_w": reg_power_w, "theta_jb_k_w": 35.0 },
                    { "refdes": "X_TIA", "power_w": 0.12, "theta_jb_k_w": 35.0 }
                ],
                "dc_nets": [{
                    "net": "V_SUP_THIN",
                    "sources": [{ "pad": "U_REG.1", "voltage_v": rail_voltage_v }],
                    "loads": [{ "pad": "TP_SUP.1", "current_a": rail_current_a }]
                }]
            })
        };
        let det_body = |doc: &Value, reg_power_w: f64| {
            json!({
                "chain": {
                    "crystal": { "component_id": "scint.lyso_ce", "size_mm": [3.0, 3.0, 20.0] },
                    "sensor": {
                        "component_id": "hamamatsu.s14160_3015ps",
                        "bias_v": 42.0,
                        "temperature_k": 298.15
                    },
                    "coupling": { "optical_collection_eff": 0.45 },
                    "preamp": { "rf_ohm": 330.0, "bw_mhz": 150.0, "vcc_v": 3.3 },
                    "source": { "energy_kev": 511.0, "events": 2500, "seed": 2026 },
                    "pcb": { "doc": doc, "input_net": "det_in" }
                },
                "contributions": { "heat": true, "drop": true, "parasitics": true },
                "sipm_temperature": { "kind": "pad", "pad": "D_SIPM.K" },
                // Explicit scenario assumption: V_SUP_THIN terminates at isolated test pad TP_SUP.1
                // and is not electrically wired to the SiPM bias net on the carrier board; its copper
                // drop is manually mapped onto SiPM overvoltage via `rail: "supply"`.
                "supply_drop": [{
                    "kind": "thermal_net",
                    "net": "V_SUP_THIN",
                    "load": "TP_SUP.1",
                    "rail": "supply"
                }],
                "dark_rate_doubling_k": { "value": 8.0, "source": "illustrative" },
                "thermal": th_cfg(reg_power_w)
            })
        };

        // Operating-point consistency: DC rail, coupled thermal rail, and U_REG power tree share
        // the exact same voltage and load current within U_REG's current limit.
        let dc_vsrc = dc_cfg["sources"][0]["voltage_v"].as_f64().unwrap();
        let reg_vout = pt_ldo["regulators"][0]["vout_v"].as_f64().unwrap();
        let dc_iload = dc_cfg["loads"][0]["current_a"].as_f64().unwrap();
        let pt_iload = pt_ldo["loads"][0]["current_a"].as_f64().unwrap();
        assert!((dc_vsrc - reg_vout).abs() <= 1e-12, "{dc_vsrc} {reg_vout}");
        assert!(
            (dc_iload - pt_iload).abs() <= 1e-12,
            "{dc_iload} {pt_iload}"
        );
        assert!(rail_current_a <= reg_max_current_a);

        // Before advice
        let (code, dc_b) = post(
            "/api/pcb/sim/dc",
            &json!({ "doc": doc_before, "config": dc_cfg }),
        );
        assert_eq!(code, 200, "{dc_b}");
        let drop_before = dc_b["loads"][0]["drop_mv"][1].as_f64().unwrap();

        let (code, pt_b) = post("/api/pcb/sim/power-tree", &json!({ "config": pt_ldo }));
        assert_eq!(code, 200, "{pt_b}");
        assert!(
            pt_b["violations"].as_array().unwrap().is_empty(),
            "expected no power-tree limit violations: {pt_b}"
        );
        let reg_iout = pt_b["regulators"][0]["output_current_a"][1]
            .as_f64()
            .unwrap();
        assert!((reg_iout - rail_current_a).abs() <= 1e-12, "{reg_iout}");
        let ldo_loss = pt_b["regulators"][0]["loss_w"][1].as_f64().unwrap();
        let expected_ldo_loss =
            (ldo_vin_v - rail_voltage_v) * rail_current_a + ldo_vin_v * ldo_iq_a;
        assert!(
            (ldo_loss - expected_ldo_loss).abs() <= 1e-12,
            "LDO loss mismatch: {ldo_loss} vs {expected_ldo_loss}"
        );

        let (code, det_b) = post("/api/pcb/sim/detector", &det_body(&doc_before, ldo_loss));
        assert_eq!(code, 200, "{det_b}");
        let loss_origin = det_b["board"]["supply_loss_terms"][0]["origin"]
            .as_str()
            .unwrap();
        assert!(
            loss_origin.contains("V_SUP_THIN") && loss_origin.contains("TP_SUP.1"),
            "expected explicit supply drop origin, got {loss_origin}"
        );
        let tmax_before = det_b["board"]["thermal"]["max_temp_c"][1].as_f64().unwrap();
        let tsipm_before = det_b["board"]["sipm_temp_c"][1].as_f64().unwrap();
        let gain_nom = scenario_metric(&det_b, "nominal", "gain");
        let gain_before = scenario_metric(&det_b, "all", "gain");
        let vov_before = scenario_metric(&det_b, "all", "overvoltage_v");
        let pde_before = scenario_metric(&det_b, "all", "pde");
        let peak_before = scenario_metric(&det_b, "all", "energy_peak_mv");
        let dcr_before = scenario_metric(&det_b, "all", "dark_count_rate_kcps");
        let ctr_le_before = scenario_metric(&det_b, "all", "ctr_leading_edge_ps");
        let ctr_cfd_before = scenario_metric(&det_b, "all", "ctr_cfd_ps");
        assert!(
            tmax_before > 60.0,
            "expected hotspot > 60 C, got {tmax_before}"
        );
        assert!(gain_before < 0.85 * gain_nom, "{gain_before} vs {gain_nom}");

        // Apply verified advice: DC widen + thermal board improvement + LDO -> Buck
        let (code, adv_dc) = post(
            "/api/pcb/sim/advice",
            &json!({ "doc": doc_before, "config": { "dc": { "dc": dc_cfg } } }),
        );
        assert_eq!(code, 200, "{adv_dc}");
        let widen = adv_dc["recommendations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["action"]["kind"] == "widen_tracks")
            .expect("expected verified widen_tracks recommendation");
        assert_eq!(widen["drc_errors_after"], 0);
        let doc_mid = apply_board_patch(&doc_before, &widen["patch"]);

        let (code, adv_th) = post(
            "/api/pcb/sim/advice",
            &json!({ "doc": doc_mid, "config": { "thermal": { "thermal": th_cfg(ldo_loss) } } }),
        );
        assert_eq!(code, 200, "{adv_th}");
        let th_rec = &adv_th["recommendations"].as_array().unwrap()[0];
        assert_eq!(th_rec["drc_errors_after"], 0);
        let doc_after = apply_board_patch(&doc_mid, &th_rec["patch"]);

        let (code, adv_pt) = post(
            "/api/pcb/sim/advice",
            &json!({
                "config": {
                    "power_tree": {
                        "power_tree": pt_ldo,
                        "replacement_buck": {
                            "efficiency": 0.88,
                            "dropout_v": 0.5,
                            "quiescent_current_a": 0.001,
                            "source": "illustrative"
                        }
                    }
                }
            }),
        );
        assert_eq!(code, 200, "{adv_pt}");
        let buck_rec = &adv_pt["recommendations"].as_array().unwrap()[0];
        assert_eq!(buck_rec["action"]["kind"], "replace_ldo_with_buck");
        let buck_loss = buck_rec["primary_metric"]["after"][1].as_f64().unwrap();
        assert!(buck_loss < 0.2 * ldo_loss, "{buck_loss} vs {ldo_loss}");

        // Post-advice board DRC and re-solve
        let (code, drc_a) = post(
            "/api/pcb-doc/convert",
            &json!({ "mode": "drc", "doc": doc_after }),
        );
        assert_eq!(code, 200, "{drc_a}");
        assert_eq!(drc_a["drc"]["summary"]["error_count"], 0, "{drc_a}");

        let (code, dc_a) = post(
            "/api/pcb/sim/dc",
            &json!({ "doc": doc_after, "config": dc_cfg }),
        );
        assert_eq!(code, 200, "{dc_a}");
        let drop_after = dc_a["loads"][0]["drop_mv"][1].as_f64().unwrap();

        let (code, det_a) = post("/api/pcb/sim/detector", &det_body(&doc_after, buck_loss));
        assert_eq!(code, 200, "{det_a}");
        let tmax_after = det_a["board"]["thermal"]["max_temp_c"][1].as_f64().unwrap();
        let tsipm_after = det_a["board"]["sipm_temp_c"][1].as_f64().unwrap();
        let gain_after = scenario_metric(&det_a, "all", "gain");
        let vov_after = scenario_metric(&det_a, "all", "overvoltage_v");
        let pde_after = scenario_metric(&det_a, "all", "pde");
        let peak_after = scenario_metric(&det_a, "all", "energy_peak_mv");
        let dcr_after = scenario_metric(&det_a, "all", "dark_count_rate_kcps");
        let ctr_le_after = scenario_metric(&det_a, "all", "ctr_leading_edge_ps");
        let ctr_cfd_after = scenario_metric(&det_a, "all", "ctr_cfd_ps");

        // All three quantities improved
        assert!(
            drop_after < 0.5 * drop_before,
            "{drop_before} -> {drop_after}"
        );
        assert!(
            tmax_after < tmax_before - 20.0,
            "{tmax_before} -> {tmax_after}"
        );
        assert!(
            tsipm_after < tsipm_before - 10.0,
            "{tsipm_before} -> {tsipm_after}"
        );
        assert!(vov_after > vov_before, "{vov_before} -> {vov_after}");
        assert!(
            gain_after > 1.10 * gain_before,
            "{gain_before} -> {gain_after}"
        );
        assert!(pde_after > pde_before, "{pde_before} -> {pde_after}");
        assert!(peak_after > peak_before, "{peak_before} -> {peak_after}");
        assert!(dcr_after < dcr_before, "{dcr_before} -> {dcr_after}");
        assert!(
            ctr_le_after < ctr_le_before,
            "{ctr_le_before} -> {ctr_le_after}"
        );
        assert!(
            ctr_cfd_after < ctr_cfd_before,
            "{ctr_cfd_before} -> {ctr_cfd_after}"
        );
    }

    #[test]
    fn sm6_manuals_document_all_sim_endpoints_assumptions_and_limits() {
        let tr = fs::read_to_string(root().join("docs/manual/pcb-simulasyon.md")).unwrap();
        let en = fs::read_to_string(root().join("docs/manual/en/pcb-simulation.md")).unwrap();
        for endpoint in [
            "/api/pcb/sim/dc",
            "/api/pcb/sim/thermal",
            "/api/pcb/sim/power-tree",
            "/api/pcb/sim/detector",
            "/api/pcb/sim/advice",
            "/api/pcb/sim/references",
        ] {
            assert!(tr.contains(endpoint), "TR manual missing {endpoint}");
            assert!(en.contains(endpoint), "EN manual missing {endpoint}");
        }
        for token in [
            "playwright_sim_e2e.py",
            "sim_independent_check.py",
            "KS.1",
            "KS.4",
            "MAX_GRID_NODES",
            "MAX_THERMAL_NODES",
            "MAX_POWER_NODES",
        ] {
            assert!(tr.contains(token), "TR manual missing {token}");
            assert!(en.contains(token), "EN manual missing {token}");
        }
        assert!(tr.contains("ölçümle doğrulanmadı") && tr.contains("ÖLÇÜLMEDİ"));
        assert!(en.contains("not validated by measurement") && en.contains("NOT MEASURED"));
        assert!(tr.contains("## 4. Varsayımlar") && tr.contains("## 5. Sınırlar"));
        assert!(en.contains("## 4. Assumptions") && en.contains("## 5. Limits"));

        // DZ.SM.6: manual must not overclaim 'tüm sayılar' against Python, must mark CTR and
        // energy peak independent comparison as ÖLÇÜLMEDİ / NOT MEASURED, and must document the
        // consistent U_REG operating point and manual TP_SUP -> SiPM V_ov mapping assumption.
        assert!(
            !tr.contains("tüm sayılar"),
            "TR manual must not overclaim 'tüm sayılar' for independent Python comparison"
        );
        for token in [
            "ctr_leading_edge_ps",
            "ctr_cfd_ps",
            "energy_peak_mv",
            "TP_SUP",
        ] {
            assert!(tr.contains(token), "TR manual missing {token}");
            assert!(en.contains(token), "EN manual missing {token}");
        }
        assert!(
            tr.contains("0,22 A") && tr.contains("yön kontrolü"),
            "TR manual must state consistent 0,22 A operating point and direction-only CTR check"
        );
        assert!(
            en.contains("0.22 A") && en.contains("direction"),
            "EN manual must state consistent 0.22 A operating point and direction-only CTR check"
        );
    }
}
