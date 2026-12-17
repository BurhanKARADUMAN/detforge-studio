//! Integration tests for `POST /api/daq`: analog TIA/SPICE -> ADC ->
//! FPGA DSP -> TDC + M-of-N trigger pipeline, including hostile/invalid inputs.

use df_server::daq_api::handle_daq;
use df_server::workbench_route;
use serde_json::{json, Value};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn daq_default_synthetic_tia_chain_returns_waveforms_and_histograms() {
    let v = handle_daq("{}").expect("default /api/daq request must succeed");
    assert_eq!(v["ok"], Value::Bool(true));
    assert_eq!(v["source_used"], "synthetic_tia");

    let t = v["waveforms"]["t_ns"].as_array().expect("t_ns array");
    let raw = v["waveforms"]["raw_mv"].as_array().expect("raw_mv array");
    let dig = v["waveforms"]["digitized_mv"]
        .as_array()
        .expect("digitized_mv array");
    let filt = v["waveforms"]["filtered_mv"]
        .as_array()
        .expect("filtered_mv array");
    assert!((64..=1024).contains(&t.len()));
    assert_eq!(t.len(), raw.len());
    assert_eq!(t.len(), dig.len());
    assert_eq!(t.len(), filt.len());

    assert!(v["dsp"]["n_triggers_accepted"].as_u64().unwrap_or(0) >= 4);
    assert!(v["adc"]["ideal_snr_db"].as_f64().unwrap() > 70.0);
    assert!(v["adc"]["analytic_fs_enob"].as_f64().unwrap() > 8.0);
    assert!(v["energy_hist"]["mean_mv"].as_f64().unwrap() > 50.0);
    assert!(
        v["energy_hist"]["counts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_u64)
            .sum::<u64>()
            > 0
    );
    assert!(
        v["time_hist"]["counts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_u64)
            .sum::<u64>()
            > 0
    );
    assert!(v["tdc"]["quant_rms_ps"].as_f64().unwrap() > 0.0);
    assert!(v["coinc"]["n_input_hits"].as_u64().unwrap() > 0);
}

#[test]
fn daq_supports_all_fpga_filters_and_triggers() {
    for filter in ["trapezoid", "trapezoid_fixed", "cr_rc_n", "moving_average"] {
        for trigger in ["dcfd", "leading_edge"] {
            let body = json!({
                "filter_kind": filter,
                "trigger_kind": trigger,
                "blr_enabled": true,
                "veto_enabled": true,
            })
            .to_string();
            let v = handle_daq(&body)
                .unwrap_or_else(|e| panic!("filter={filter} trigger={trigger} failed: {e:?}"));
            assert_eq!(v["dsp"]["filter_kind"], filter);
            assert_eq!(v["dsp"]["trigger_kind"], trigger);
            if filter == "trapezoid_fixed" {
                let diff = v["dsp"]["fixed_point_max_diff_mv"]
                    .as_f64()
                    .expect("fixed_point_max_diff_mv must be present for trapezoid_fixed");
                assert!(diff.is_finite() && diff < 2.0, "unexpected Q24 diff {diff}");
            }
            assert!(
                v["dsp"]["filtered_peak_mv"].as_f64().unwrap() > 1.0,
                "filter={filter} produced empty peak"
            );
            assert!(
                v["dsp"]["n_triggers_accepted"].as_u64().unwrap_or(0) >= 1,
                "filter={filter} trigger={trigger} produced zero accepted triggers"
            );
        }
    }
}

#[test]
fn daq_accepts_inverting_analog_tia_spice_waveform_via_route() {
    // Non-uniform SPICE-like timestamps with a negative-going (inverting TIA) pulse.
    let mut t_ns = Vec::new();
    let mut v_mv = Vec::new();
    for i in 0..200 {
        let t = i as f64 * 2.5 + if i > 20 { 0.3 } else { 0.0 };
        let dt = (t - 40.0).max(0.0);
        let pulse = if t > 40.0 {
            -420.0 * ((-dt / 70.0).exp() - (-dt / 10.0).exp())
        } else {
            0.0
        };
        t_ns.push(t);
        v_mv.push(pulse);
    }
    let body = serde_json::to_vec(&json!({
        "source_mode": "analog_trace",
        "analog_t_ns": t_ns,
        "analog_v_mv": v_mv,
        "f_s_mhz": 200.0,
        "n_bits": 12,
        "filter_kind": "trapezoid",
        "trigger_kind": "dcfd"
    }))
    .unwrap();

    let resp = workbench_route("POST", "/api/daq", &body, &repo_root())
        .expect("POST /api/daq must be routed in workbench_route");
    assert_eq!(resp.code, 200);
    let v: Value = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(v["source_used"], "analog_trace");
    assert_eq!(v["polarity_inverted"], Value::Bool(true));
    assert!(v["dsp"]["filtered_peak_mv"].as_f64().unwrap() > 50.0);
    assert!(v["dsp"]["n_triggers_accepted"].as_u64().unwrap() >= 1);
}

#[test]
fn daq_rejects_invalid_and_hostile_payloads_without_panicking() {
    let bad_json = handle_daq("{not json").expect_err("bad JSON must error");
    assert_eq!(bad_json.0, 400);

    let cases = [
        json!({ "f_s_mhz": 1.0 }),
        json!({ "f_s_mhz": 9000.0 }),
        json!({ "n_bits": 7 }),
        json!({ "n_bits": 20 }),
        json!({ "fsr_v": 0.0 }),
        json!({ "filter_kind": "fir_unknown" }),
        json!({ "trigger_kind": "unknown_trig" }),
        json!({ "dcfd_fraction": 1.5 }),
        json!({ "tdc_bin_width_ps": 1.0 }),
        json!({ "tdc_n_codes": 1 }),
        json!({ "n_channels": 4, "m_of_n": 5 }),
        json!({ "analog_t_ns": [0.0, 1.0, 2.0, 3.0], "analog_v_mv": [0.0, 1.0] }),
        json!({ "analog_t_ns": [0.0, 5.0, 2.0, 8.0], "analog_v_mv": [0.0, 1.0, 2.0, 3.0] }),
        json!({ "analog_t_ns": [0.0, 1.0], "analog_v_mv": [0.0, 1.0] }),
    ];
    for case in cases {
        let err = match handle_daq(&case.to_string()) {
            Ok(v) => panic!("invalid payload must be rejected: {case}, got {v}"),
            Err(e) => e,
        };
        assert_eq!(err.0, 422, "expected 422 for {case}, got {err:?}");
    }
}
