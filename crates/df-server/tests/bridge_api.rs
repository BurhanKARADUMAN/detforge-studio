//! HW.1 end-to-end tests for `df-server::bridge_api` routes:
//! - `POST /api/daq/bridge/ingest` (CAEN binary, DRS4 binary, Red Pitaya CSV/binary,
//!   standard list-mode CSV & `DFLM` binary, and real DATA.2 Zenodo 7754573 + 14305929 CSVs)
//! - `POST /api/daq/bridge/pipeline` (direct `df-neutron` PSD + `df-spectro` peak finding,
//!   quadratic energy calibration, Bayesian isotope identification, Currie MDA)
//! - `GET  /api/daq/bridge/stream`
//! - `POST /api/daq/bridge/stream/clear`
//! - Hostile/malformed payloads rejected cleanly (400 / 422, zero panics).

use std::fs;
use std::path::PathBuf;

use df_core::rng::Rng;
use df_daq::bridge::{
    encode_caen_wavedump_binary, encode_drs4_binary, encode_list_mode_binary,
    encode_red_pitaya_binary, CaenBinaryConfig, ListModeEvent, RedPitayaBinaryConfig,
    WaveformRecord, DRS4_CELLS,
};
use df_server::workbench_route;
use serde_json::{json, Value};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((*chunk.get(1).unwrap_or(&0) as u32) << 8)
            | (*chunk.get(2).unwrap_or(&0) as u32);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn call_route(method: &str, path: &str, body: Value) -> (u16, Value) {
    let raw = if method == "GET" {
        Vec::new()
    } else {
        serde_json::to_vec(&body).expect("serialize request")
    };
    let resp = workbench_route(method, path, &raw, &repo_root())
        .unwrap_or_else(|| panic!("route {method} {path} must exist"));
    let parsed: Value = serde_json::from_slice(&resp.body).unwrap_or_else(|e| {
        panic!(
            "route {method} {path} returned non-JSON ({}): {e}",
            String::from_utf8_lossy(&resp.body)
        )
    });
    (resp.code, parsed)
}

#[derive(Clone, Copy)]
struct SynthPulseSpec {
    n: usize,
    peak: usize,
    amp: f64,
    tau_fast: f64,
    tau_slow: f64,
    slow_frac: f64,
    noise_sigma: f64,
}

fn synth_pulse(spec: &SynthPulseSpec, rng: &mut Rng) -> Vec<f64> {
    (0..spec.n)
        .map(|i| {
            let base = if i < spec.peak.saturating_sub(5) {
                0.04
            } else if i < spec.peak {
                0.04 + spec.amp * ((i - (spec.peak - 5)) as f64 / 5.0)
            } else {
                let dt = (i - spec.peak) as f64;
                0.04 + spec.amp
                    * ((1.0 - spec.slow_frac) * (-dt / spec.tau_fast).exp()
                        + spec.slow_frac * (-dt / spec.tau_slow).exp())
            };
            (base + rng.next_normal(0.0, spec.noise_sigma)).max(0.0)
        })
        .collect()
}

#[test]
fn hw1_caen_binary_and_drs4_and_red_pitaya_ingest_through_psd_and_spectro() {
    let mut rng = Rng::new(0x4857_0001);

    // 1. CAEN WaveDump binary: 30 neutron-like + 30 gamma-like pulses
    let caen_cfg = CaenBinaryConfig::default();
    let caen_n_spec = SynthPulseSpec {
        n: 256,
        peak: 55,
        amp: 0.85,
        tau_fast: 8.0,
        tau_slow: 55.0,
        slow_frac: 0.42,
        noise_sigma: 0.004,
    };
    let caen_g_spec = SynthPulseSpec {
        tau_slow: 18.0,
        slow_frac: 0.05,
        ..caen_n_spec
    };
    let mut caen_recs = Vec::with_capacity(60);
    for i in 0..30 {
        caen_recs.push(WaveformRecord {
            event_id: i as u64,
            t_ns: i as f64 * 800.0,
            ch: 0,
            f_s_hz: caen_cfg.f_s_hz,
            samples_v: synth_pulse(&caen_n_spec, &mut rng),
            label: None,
            source_format: "caen_binary".into(),
        });
    }
    for i in 0..30 {
        caen_recs.push(WaveformRecord {
            event_id: (30 + i) as u64,
            t_ns: (30 + i) as f64 * 800.0,
            ch: 0,
            f_s_hz: caen_cfg.f_s_hz,
            samples_v: synth_pulse(&caen_g_spec, &mut rng),
            label: None,
            source_format: "caen_binary".into(),
        });
    }
    let caen_bin = encode_caen_wavedump_binary(&caen_recs, &caen_cfg).expect("CAEN encode ok");
    let (code, rep) = call_route(
        "POST",
        "/api/daq/bridge/ingest",
        json!({
            "stream_id": "test_caen_hw1",
            "format": "caen_binary",
            "payload_base64": encode_base64(&caen_bin),
            "reset_stream": true,
            "caen": caen_cfg,
            "extract": {
                "baseline_samples": 30,
                "pre_peak_samples": 8,
                "short_gate_samples": 22,
                "long_gate_samples": 120
            },
            "run_psd": true,
            "run_spectro": true
        }),
    );
    assert_eq!(code, 200, "CAEN ingest failed: {rep}");
    assert_eq!(rep["waveforms_parsed"], 60);
    assert_eq!(rep["events_extracted"], 60);
    assert_eq!(rep["psd"]["threshold_mode"], "auto_otsu");
    let fom = rep["psd"]["fom"].as_f64().expect("finite CAEN FoM");
    assert!(
        fom > 2.0,
        "synthetic CAEN neutron/gamma FoM expected > 2.0, got {fom:.3}"
    );
    assert!(
        rep["psd"]["waveform_crosscheck"]["charge_comparison_fom"]
            .as_f64()
            .expect("cc_fom")
            > 2.0
    );

    // 2. DRS4 Evaluation Board binary (DRS2 v5)
    let drs_n_spec = SynthPulseSpec {
        n: DRS4_CELLS,
        peak: 120,
        amp: 0.35,
        tau_fast: 10.0,
        tau_slow: 70.0,
        slow_frac: 0.44,
        noise_sigma: 0.002,
    };
    let drs_g_spec = SynthPulseSpec {
        tau_slow: 18.0,
        slow_frac: 0.05,
        ..drs_n_spec
    };
    let drs_recs = [
        WaveformRecord {
            event_id: 1,
            t_ns: 1_000_000.0,
            ch: 0,
            f_s_hz: 5.0e9,
            samples_v: synth_pulse(&drs_n_spec, &mut rng),
            label: None,
            source_format: "drs4_binary".into(),
        },
        WaveformRecord {
            event_id: 2,
            t_ns: 2_000_000.0,
            ch: 1,
            f_s_hz: 5.0e9,
            samples_v: synth_pulse(&drs_g_spec, &mut rng),
            label: None,
            source_format: "drs4_binary".into(),
        },
    ];
    let drs_bin = encode_drs4_binary(&drs_recs).expect("DRS4 encode ok");
    let (code_drs, rep_drs) = call_route(
        "POST",
        "/api/daq/bridge/ingest",
        json!({
            "stream_id": "test_drs4_hw1",
            "format": "drs4_binary",
            "payload_base64": encode_base64(&drs_bin),
            "reset_stream": true,
            "extract": {
                "baseline_samples": 60,
                "pre_peak_samples": 12,
                "short_gate_samples": 30,
                "long_gate_samples": 200
            }
        }),
    );
    assert_eq!(code_drs, 200, "DRS4 ingest failed: {rep_drs}");
    assert_eq!(rep_drs["waveforms_parsed"], 2);
    assert_eq!(rep_drs["events_extracted"], 2);

    // 3. Red Pitaya raw i16 binary (dual channel)
    let rp_cfg = RedPitayaBinaryConfig {
        n_channels: 2,
        record_len: 200,
        ..RedPitayaBinaryConfig::default()
    };
    let rp_n_spec = SynthPulseSpec {
        n: 200,
        peak: 50,
        amp: 0.60,
        tau_fast: 6.0,
        tau_slow: 48.0,
        slow_frac: 0.42,
        noise_sigma: 0.002,
    };
    let rp_g_spec = SynthPulseSpec {
        tau_slow: 14.0,
        slow_frac: 0.05,
        ..rp_n_spec
    };
    let rp_ch0 = synth_pulse(&rp_n_spec, &mut rng);
    let rp_ch1 = synth_pulse(&rp_g_spec, &mut rng);
    let rp_bin = encode_red_pitaya_binary(&[&rp_ch0, &rp_ch1], &rp_cfg).expect("RP encode ok");
    let (code_rp, rep_rp) = call_route(
        "POST",
        "/api/daq/bridge/ingest",
        json!({
            "stream_id": "test_rp_hw1",
            "format": "red_pitaya_binary",
            "payload_base64": encode_base64(&rp_bin),
            "reset_stream": true,
            "red_pitaya_bin": rp_cfg,
            "extract": {
                "baseline_samples": 25,
                "pre_peak_samples": 8,
                "short_gate_samples": 20,
                "long_gate_samples": 100
            }
        }),
    );
    assert_eq!(code_rp, 200, "Red Pitaya ingest failed: {rep_rp}");
    assert_eq!(rep_rp["events_extracted"], 2);

    // Clean up test streams
    for sid in ["test_caen_hw1", "test_drs4_hw1", "test_rp_hw1"] {
        let (cc, _) = call_route(
            "POST",
            "/api/daq/bridge/stream/clear",
            json!({ "stream_id": sid }),
        );
        assert_eq!(cc, 200);
    }
}

#[test]
fn hw1_streaming_buffer_feeds_gamma_gated_df_spectro_and_identifies_cs137_and_co60() {
    let mut rng = Rng::new(0xC513_7060);

    // Batch 1 (DFLM binary): gamma events around Cs-137 (661.7 keV) + Co-60 (1173.2 & 1332.5 keV)
    // mapped into raw charge q_long = E / 2.0 (so linear/quadratic calibration maps 2.0 * q_long -> keV)
    let mut gamma_events = Vec::new();
    let mut id = 1u64;
    for &(e_kev, n_ev) in &[(661.66, 900usize), (1173.23, 850usize), (1332.49, 850usize)] {
        for _ in 0..n_ev {
            let e = (e_kev + rng.next_normal(0.0, 9.0)).max(20.0);
            let q_long = e * 0.5;
            let psd = (0.10 + rng.next_normal(0.0, 0.015)).clamp(0.02, 0.22);
            let q_short = q_long * (1.0 - psd);
            gamma_events.push(ListModeEvent {
                event_id: id,
                t_ns: id as f64 * 120.0,
                q_short,
                q_long,
                ch: 0,
            });
            id += 1;
        }
    }
    // Add flat Compton/background continuum
    for _ in 0..400 {
        let e = 80.0 + rng.next_f64() * 1450.0;
        let q_long = e * 0.5;
        let psd = (0.10 + rng.next_normal(0.0, 0.015)).clamp(0.02, 0.22);
        gamma_events.push(ListModeEvent {
            event_id: id,
            t_ns: id as f64 * 120.0,
            q_short: q_long * (1.0 - psd),
            q_long,
            ch: 0,
        });
        id += 1;
    }

    let dflm_bytes = encode_list_mode_binary(&gamma_events).expect("DFLM encode");
    let (c1, r1) = call_route(
        "POST",
        "/api/daq/bridge/ingest",
        json!({
            "stream_id": "test_spectro_stream",
            "format": "list_mode_binary",
            "payload_base64": encode_base64(&dflm_bytes),
            "reset_stream": true,
            "run_psd": false,
            "run_spectro": false
        }),
    );
    assert_eq!(c1, 200, "batch 1 failed: {r1}");
    assert_eq!(r1["batch_stats"]["accepted"], gamma_events.len());

    // Batch 2 (JSON events): high-PSD neutron band contaminating around 900 keV
    let mut neutron_events = Vec::new();
    for _ in 0..500 {
        let e = (900.0 + rng.next_normal(0.0, 40.0)).max(50.0);
        let q_long = e * 0.5;
        let psd = (0.36 + rng.next_normal(0.0, 0.02)).clamp(0.26, 0.55);
        neutron_events.push(ListModeEvent {
            event_id: id,
            t_ns: id as f64 * 120.0,
            q_short: q_long * (1.0 - psd),
            q_long,
            ch: 0,
        });
        id += 1;
    }
    let (c2, r2) = call_route(
        "POST",
        "/api/daq/bridge/ingest",
        json!({
            "stream_id": "test_spectro_stream",
            "format": "json_events",
            "events": neutron_events,
            "reset_stream": false,
            "run_psd": false,
            "run_spectro": false
        }),
    );
    assert_eq!(c2, 200, "batch 2 failed: {r2}");

    // Inspect stream status
    let (cs, st) = call_route("GET", "/api/daq/bridge/stream", json!({}));
    assert_eq!(cs, 200);
    assert_eq!(
        st["streams"]["test_spectro_stream"]["buffered"].as_u64(),
        Some((gamma_events.len() + neutron_events.len()) as u64)
    );

    // Run combined df-neutron PSD + gamma-gated df-spectro (with quadratic calibration + Currie MDA)
    let (cp, pipe) = call_route(
        "POST",
        "/api/daq/bridge/pipeline",
        json!({
            "stream_id": "test_spectro_stream",
            "channel_filter": 0,
            "drain": true,
            "run_psd": true,
            "run_spectro": true,
            "options": {
                "spectro_gate": "gamma",
                "spectro_bins": 320,
                "calibration_points": [
                    { "x": 100.0, "energy_kev": 200.0 },
                    { "x": 330.83, "energy_kev": 661.66 },
                    { "x": 666.245, "energy_kev": 1332.49 }
                ],
                "energy_min_kev": 0.0,
                "energy_max_kev": 1600.0,
                "savgol_half": 3,
                "min_peak_separation": 10,
                "min_peak_prominence": 25.0,
                "id_energy_tol_kev": 15.0,
                "mda_efficiency": 0.12,
                "mda_live_time_s": 300.0,
                "mda_branching_ratio": 0.851
            }
        }),
    );
    assert_eq!(cp, 200, "pipeline failed: {pipe}");

    // PSD stage separates the 500 neutrons from 3000 gammas cleanly
    let fom = pipe["psd"]["fom"].as_f64().expect("finite PSD FoM");
    assert!(fom > 2.5, "expected PSD FoM > 2.5, got {fom:.3}");
    assert_eq!(pipe["spectro"]["gate"], "gamma");
    assert_eq!(pipe["spectro"]["calibration"]["kind"], "quadratic");

    // Peak detection recovers 662, 1173, 1332 keV peaks and Currie limits
    let peaks = pipe["spectro"]["peaks"].as_array().expect("peaks array");
    let energies: Vec<f64> = peaks
        .iter()
        .filter_map(|p| p["energy_kev"].as_f64())
        .collect();
    for &target in &[661.66, 1173.23, 1332.49] {
        assert!(
            energies.iter().any(|&e| (e - target).abs() < 15.0),
            "missing gamma peak near {target} keV in {energies:?}"
        );
    }
    assert!(peaks[0]["currie_lc"].as_f64().unwrap() >= 0.0);
    assert!(peaks[0]["currie_ld"].as_f64().unwrap() > 2.0);
    assert!(peaks[0]["currie_mda_bq"].as_f64().unwrap() > 0.0);

    // Bayesian isotope ID ranks Co-60 or Cs-137 at the top
    let ids = pipe["spectro"]["identifications"]
        .as_array()
        .expect("identifications array");
    assert!(!ids.is_empty());
    let top_name = ids[0]["name"].as_str().unwrap_or("");
    assert!(
        top_name == "Co-60" || top_name == "Cs-137",
        "expected Co-60 or Cs-137 top ID, got {top_name} ({ids:?})"
    );

    // Buffer was drained
    assert_eq!(pipe["stream"]["buffered"].as_u64(), Some(0));
    let _ = call_route(
        "POST",
        "/api/daq/bridge/stream/clear",
        json!({ "stream_id": "test_spectro_stream" }),
    );
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn hw1_data2_real_zenodos_7754573_and_14305929_end_to_end_via_http_bridge() {
    let data_dir = repo_root().join("calibration/datasets/zenodo_psd_waveforms_7754573/derived");

    // 1. Real DATA.2 Zenodo 7754573 (Liu et al., EJ299-33, 60 real waveforms)
    let liu_csv = fs::read_to_string(data_dir.join("liu_7754573_subset.csv"))
        .expect("missing liu_7754573_subset.csv");
    let (code_liu, rep_liu) = call_route(
        "POST",
        "/api/daq/bridge/ingest",
        json!({
            "stream_id": "data2_liu_7754573",
            "format": "data2_csv",
            "payload_text": liu_csv,
            "reset_stream": true,
            "data2_f_s_hz": 1.0e9,
            "data2_spacing_ns": 500.0,
            "extract": {
                "baseline_samples": 40,
                "auto_invert_negative": false,
                "pre_peak_samples": 10,
                "short_gate_samples": 27,
                "long_gate_samples": 90
            },
            "run_psd": true,
            "run_spectro": true
        }),
    );
    assert_eq!(code_liu, 200, "DATA.2 Liu ingest failed: {rep_liu}");
    assert_eq!(rep_liu["waveforms_parsed"], 60);
    assert_eq!(rep_liu["events_extracted"], 60);
    assert_eq!(rep_liu["psd"]["threshold_mode"], "labeled");
    let liu_fom = rep_liu["psd"]["fom"].as_f64().expect("finite Liu FoM");
    assert!(
        liu_fom > 1.0,
        "Zenodo 7754573 EJ299-33 real FoM expected > 1.0, got {liu_fom:.3}"
    );
    assert!(
        rep_liu["psd"]["neutron"]["mean_ratio"].as_f64().unwrap()
            > rep_liu["psd"]["gamma"]["mean_ratio"].as_f64().unwrap()
    );
    assert_eq!(rep_liu["spectro"]["n_events"].as_u64(), Some(60));

    // 2. Real DATA.2 Zenodo 14305929 (Wang et al., NE213A, 40 real waveforms)
    let wang_csv = fs::read_to_string(data_dir.join("wang_ne213a_14305929_subset.csv"))
        .expect("missing wang_ne213a_14305929_subset.csv");
    let (code_wang, rep_wang) = call_route(
        "POST",
        "/api/daq/bridge/ingest",
        json!({
            "stream_id": "data2_wang_14305929",
            "format": "data2_csv",
            "payload_text": wang_csv,
            "reset_stream": true,
            "data2_f_s_hz": 1.0e9,
            "data2_spacing_ns": 1200.0,
            "extract": {
                "baseline_samples": 100,
                "auto_invert_negative": false,
                "pre_peak_samples": 15,
                "short_gate_samples": 40,
                "long_gate_samples": 250
            },
            "run_psd": true,
            "run_spectro": true
        }),
    );
    assert_eq!(code_wang, 200, "DATA.2 Wang ingest failed: {rep_wang}");
    assert_eq!(rep_wang["waveforms_parsed"], 40);
    let wang_fom = rep_wang["psd"]["fom"].as_f64().expect("finite Wang FoM");
    assert!(
        wang_fom > 0.75,
        "Zenodo 14305929 NE213A real FoM expected > 0.75, got {wang_fom:.3}"
    );

    // Clean up streams
    for sid in ["data2_liu_7754573", "data2_wang_14305929"] {
        let _ = call_route(
            "POST",
            "/api/daq/bridge/stream/clear",
            json!({ "stream_id": sid }),
        );
    }
}

#[test]
fn hw1_hostile_and_invalid_bridge_requests_never_panic() {
    // Malformed JSON -> 400
    let bad = workbench_route("POST", "/api/daq/bridge/ingest", b"{not json", &repo_root())
        .expect("route exists");
    assert_eq!(bad.code, 400);

    // Invalid formats, missing payloads, bad base64, singular calibration, traversal stream_id -> 422
    let cases = [
        json!({ "stream_id": "../escape", "format": "list_mode_csv", "payload_text": "" }),
        json!({ "format": "unknown_digitizer", "payload_text": "" }),
        json!({ "format": "caen_binary", "payload_base64": "!!!not_base64!!!" }),
        json!({ "format": "drs4_binary", "payload_base64": encode_base64(b"BAD_DRS4") }),
        json!({ "format": "red_pitaya_binary", "payload_base64": encode_base64(&[1, 2, 3]) }),
        json!({ "format": "list_mode_binary", "payload_base64": encode_base64(b"DFLM") }),
        json!({ "format": "list_mode_csv", "payload_text": "event_id,t_ns,q_short,q_long,ch\n1,0.0,-5.0,10.0,0\n" }),
        json!({
            "format": "json_events",
            "events": [{ "event_id": 1, "t_ns": 0.0, "q_short": 10.0, "q_long": 20.0, "ch": 0 }],
            "pipeline": {
                "calibration_points": [
                    { "x": 100.0, "energy_kev": 200.0 },
                    { "x": 100.0, "energy_kev": 200.0 },
                    { "x": 100.0, "energy_kev": 200.0 }
                ]
            }
        }),
    ];
    for case in cases {
        let (code, body) = call_route("POST", "/api/daq/bridge/ingest", case.clone());
        assert_eq!(code, 422, "expected 422 for {case}, got {code}: {body}");
    }

    // Non-existent stream on pipeline -> 404
    let (c404, _) = call_route(
        "POST",
        "/api/daq/bridge/pipeline",
        json!({ "stream_id": "nonexistent_stream_xyz" }),
    );
    assert_eq!(c404, 404);
}
