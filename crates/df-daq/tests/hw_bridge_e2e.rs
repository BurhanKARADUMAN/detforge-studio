//! HW.1 end-to-end tests for `df-daq::bridge`:
//! standard list-mode CSV/binary (`DFLM`), CAEN WaveDump binary & CSV,
//! PSI DRS4 Evaluation Board binary (`DRS2`), Red Pitaya STEMlab CSV & `i16` binary,
//! bounded streaming ring buffer (`EventStreamBuffer`), and real DATA.2
//! (Zenodo 7754573 EJ299-33 + Zenodo 14305929 NE213A) waveform CSV ingestion.

use std::fs;
use std::path::PathBuf;

use df_daq::bridge::{
    encode_caen_wavedump_binary, encode_drs4_binary, encode_list_mode_binary,
    encode_red_pitaya_binary, extract_list_mode_batch, extract_list_mode_event,
    format_list_mode_csv, parse_caen_csv, parse_caen_wavedump_binary, parse_data2_waveform_csv,
    parse_drs4_binary, parse_list_mode_binary, parse_list_mode_csv, parse_red_pitaya_binary,
    parse_red_pitaya_csv, CaenBinaryConfig, DigitizerFormat, Drs4BinaryConfig, EventStreamBuffer,
    ListModeEvent, OverflowPolicy, RedPitayaBinaryConfig, RedPitayaCsvConfig,
    WaveformExtractConfig, WaveformRecord, DRS4_CELLS,
};

fn synthetic_scint_pulse(
    n_samples: usize,
    peak_at: usize,
    amp_v: f64,
    tau_fast: f64,
    tau_slow: f64,
    slow_frac: f64,
    baseline_v: f64,
) -> Vec<f64> {
    let mut out = Vec::with_capacity(n_samples);
    for i in 0..n_samples {
        let v = if i < peak_at.saturating_sub(6) {
            baseline_v
        } else if i < peak_at {
            let frac = (i - (peak_at - 6)) as f64 / 6.0;
            baseline_v + amp_v * frac
        } else {
            let dt = (i - peak_at) as f64;
            let shape =
                (1.0 - slow_frac) * (-dt / tau_fast).exp() + slow_frac * (-dt / tau_slow).exp();
            baseline_v + amp_v * shape
        };
        out.push(v);
    }
    out
}

#[test]
fn list_mode_csv_and_dflm_binary_roundtrip_and_psd_ratio() {
    let events = vec![
        ListModeEvent {
            event_id: 1,
            t_ns: 120.5,
            q_short: 420.0,
            q_long: 600.0,
            ch: 0,
        },
        ListModeEvent {
            event_id: 2,
            t_ns: 450.25,
            q_short: 540.0,
            q_long: 600.0,
            ch: 1,
        },
    ];
    assert!((events[0].psd_ratio() - 0.30).abs() < 1e-12);
    assert!((events[1].psd_ratio() - 0.10).abs() < 1e-12);
    assert!((events[0].q_tail() - 180.0).abs() < 1e-12);

    // CSV round-trip
    let csv = format_list_mode_csv(&events);
    let parsed_csv = parse_list_mode_csv(&csv).expect("CSV round-trip ok");
    assert_eq!(parsed_csv.len(), 2);
    for (a, b) in events.iter().zip(parsed_csv.iter()) {
        assert_eq!(a.event_id, b.event_id);
        assert_eq!(a.ch, b.ch);
        assert!((a.t_ns - b.t_ns).abs() < 1e-6);
        assert!((a.q_short - b.q_short).abs() < 1e-6);
        assert!((a.q_long - b.q_long).abs() < 1e-6);
    }

    // Reordered CAEN CoMPASS alias header (semicolon-delimited)
    let compass = "CHANNEL;TIMETAG;ENERGY;ENERGYSHORT\n2;999.5;800.0;600.0\n";
    let parsed_compass = parse_list_mode_csv(compass).expect("CoMPASS alias CSV ok");
    assert_eq!(parsed_compass.len(), 1);
    assert_eq!(parsed_compass[0].ch, 2);
    assert!((parsed_compass[0].psd_ratio() - 0.25).abs() < 1e-12);

    // DFLM binary round-trip
    let bin = encode_list_mode_binary(&events).expect("DFLM encode ok");
    let parsed_bin = parse_list_mode_binary(&bin).expect("DFLM decode ok");
    assert_eq!(parsed_bin, events);

    // Corrupt/truncated binaries rejected without panic
    assert!(parse_list_mode_binary(b"BAD!").is_err());
    assert!(parse_list_mode_binary(&bin[..bin.len() - 5]).is_err());
    assert!(DigitizerFormat::parse("unknown_hw").is_err());
}

#[test]
fn caen_wavedump_binary_and_csv_roundtrip_separates_neutron_vs_gamma() {
    let cfg = CaenBinaryConfig {
        f_s_hz: 500.0e6,
        n_bits: 14,
        fsr_v: 2.0,
        tick_ns: 8.0,
        invert_polarity: true,
    };
    let neutron_wf = synthetic_scint_pulse(256, 60, 0.85, 8.0, 55.0, 0.42, 0.05);
    let gamma_wf = synthetic_scint_pulse(256, 60, 0.85, 8.0, 20.0, 0.06, 0.05);

    let recs = vec![
        WaveformRecord {
            event_id: 10,
            t_ns: 800.0,
            ch: 0,
            f_s_hz: cfg.f_s_hz,
            samples_v: neutron_wf,
            label: None,
            source_format: "caen_binary".into(),
        },
        WaveformRecord {
            event_id: 11,
            t_ns: 1600.0,
            ch: 1,
            f_s_hz: cfg.f_s_hz,
            samples_v: gamma_wf,
            label: None,
            source_format: "caen_binary".into(),
        },
    ];
    let bin = encode_caen_wavedump_binary(&recs, &cfg).expect("CAEN encode ok");
    let decoded = parse_caen_wavedump_binary(&bin, &cfg).expect("CAEN decode ok");
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].event_id, 10);
    assert_eq!(decoded[1].ch, 1);

    let ext_cfg = WaveformExtractConfig {
        baseline_samples: 35,
        pre_peak_samples: 10,
        short_gate_samples: 22,
        long_gate_samples: 120,
        ..WaveformExtractConfig::default()
    };
    let ev_n = extract_list_mode_event(&decoded[0], &ext_cfg).expect("extract neutron");
    let ev_g = extract_list_mode_event(&decoded[1], &ext_cfg).expect("extract gamma");
    assert!(
        ev_n.psd_ratio() > ev_g.psd_ratio() + 0.15,
        "CAEN neutron PSD ({:.4}) must strongly exceed gamma ({:.4})",
        ev_n.psd_ratio(),
        ev_g.psd_ratio()
    );

    // CAEN WaveDump ASCII parse
    let mut ascii = String::from(
        "Record Length: 64\nBoardID: 0\nChannel: 2\nEvent Number: 42\nTrigger Time Stamp: 100\n",
    );
    for s in 0..64 {
        let code = if (20..30).contains(&s) { 8000 } else { 100 };
        ascii.push_str(&format!("{code}\n"));
    }
    let ascii_cfg = CaenBinaryConfig {
        invert_polarity: false,
        ..cfg
    };
    let parsed_ascii = parse_caen_csv(&ascii, &ascii_cfg).expect("CAEN ASCII ok");
    assert_eq!(parsed_ascii.len(), 1);
    assert_eq!(parsed_ascii[0].ch, 2);
    assert_eq!(parsed_ascii[0].event_id, 42);
    assert!((parsed_ascii[0].t_ns - 800.0).abs() < 1e-9);

    // Truncated CAEN binary returns Err cleanly
    assert!(parse_caen_wavedump_binary(&bin[..20], &cfg).is_err());
    assert!(parse_caen_wavedump_binary(&bin[..bin.len() - 3], &cfg).is_err());
}

#[test]
fn drs4_binary_drs2_format_roundtrip_and_extraction() {
    let wf_n = synthetic_scint_pulse(DRS4_CELLS, 120, 0.35, 12.0, 80.0, 0.45, 0.0);
    let wf_g = synthetic_scint_pulse(DRS4_CELLS, 120, 0.35, 12.0, 25.0, 0.05, 0.0);

    let recs = vec![
        WaveformRecord {
            event_id: 1,
            t_ns: 1_000_000.0, // 1 ms
            ch: 0,
            f_s_hz: 5.0e9,
            samples_v: wf_n,
            label: None,
            source_format: "drs4_binary".into(),
        },
        WaveformRecord {
            event_id: 2,
            t_ns: 2_000_000.0, // 2 ms
            ch: 1,
            f_s_hz: 5.0e9,
            samples_v: wf_g,
            label: None,
            source_format: "drs4_binary".into(),
        },
    ];
    let bytes = encode_drs4_binary(&recs).expect("DRS4 encode ok");
    let decoded = parse_drs4_binary(&bytes, &Drs4BinaryConfig::default()).expect("DRS4 decode ok");
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].samples_v.len(), DRS4_CELLS);
    assert!((decoded[0].f_s_hz - 5.0e9).abs() / 5.0e9 < 1e-4);
    assert_eq!(decoded[1].ch, 1);

    let ext = WaveformExtractConfig {
        baseline_samples: 80,
        pre_peak_samples: 15,
        short_gate_samples: 30,
        long_gate_samples: 220,
        ..WaveformExtractConfig::default()
    };
    let evs = extract_list_mode_batch(&decoded, &ext).expect("extract DRS4 batch");
    assert!(evs[0].psd_ratio() > evs[1].psd_ratio() + 0.15);

    // Invalid/truncated DRS4 rejected safely
    assert!(parse_drs4_binary(b"NOPE00000000", &Drs4BinaryConfig::default()).is_err());
    assert!(parse_drs4_binary(&bytes[..bytes.len() - 10], &Drs4BinaryConfig::default()).is_err());
}

#[test]
fn red_pitaya_csv_and_binary_importers_roundtrip() {
    // 1. Red Pitaya dual-channel CSV with time_us header
    let ch0 = synthetic_scint_pulse(200, 50, 0.60, 6.0, 45.0, 0.40, 0.01);
    let ch1 = synthetic_scint_pulse(200, 50, 0.60, 6.0, 15.0, 0.05, 0.01);
    let mut csv = String::from("# decimation=1\nt_us,in1,in2\n");
    for (i, (&v0, &v1)) in ch0.iter().zip(ch1.iter()).enumerate() {
        let t_us = i as f64 * 0.008; // 8 ns = 125 MSPS
        csv.push_str(&format!("{t_us:.6},{v0:.6},{v1:.6}\n"));
    }
    let csv_recs = parse_red_pitaya_csv(&csv, &RedPitayaCsvConfig::default()).expect("RP CSV ok");
    assert_eq!(csv_recs.len(), 2);
    assert!((csv_recs[0].f_s_hz - 125.0e6).abs() / 125.0e6 < 1e-4);

    // 2. Red Pitaya dual-channel raw i16 LE binary
    let bin_cfg = RedPitayaBinaryConfig {
        f_s_hz: 125.0e6,
        decimation: 1,
        n_bits: 14,
        fsr_v: 2.0,
        n_channels: 2,
        record_len: 200,
        invert_polarity: false,
    };
    let bin = encode_red_pitaya_binary(&[&ch0, &ch1], &bin_cfg).expect("RP bin encode ok");
    let bin_recs = parse_red_pitaya_binary(&bin, &bin_cfg).expect("RP bin decode ok");
    assert_eq!(bin_recs.len(), 2);
    assert_eq!(bin_recs[0].samples_v.len(), 200);
    assert_eq!(bin_recs[1].ch, 1);

    let ext = WaveformExtractConfig {
        baseline_samples: 30,
        pre_peak_samples: 8,
        short_gate_samples: 20,
        long_gate_samples: 100,
        ..WaveformExtractConfig::default()
    };
    let ev0 = extract_list_mode_event(&bin_recs[0], &ext).expect("extract ch0");
    let ev1 = extract_list_mode_event(&bin_recs[1], &ext).expect("extract ch1");
    assert!(ev0.psd_ratio() > ev1.psd_ratio() + 0.15);

    // Odd byte length rejected safely
    assert!(parse_red_pitaya_binary(&bin[..bin.len() - 1], &bin_cfg).is_err());
}

#[test]
fn event_stream_buffer_ring_overflow_sorting_and_rate() {
    // DropOldest ring behavior
    let mut ring = EventStreamBuffer::new(3, OverflowPolicy::DropOldest).expect("ring ok");
    let batch = vec![
        ListModeEvent {
            event_id: 1,
            t_ns: 300.0,
            q_short: 10.0,
            q_long: 20.0,
            ch: 0,
        },
        ListModeEvent {
            event_id: 2,
            t_ns: 100.0,
            q_short: 15.0,
            q_long: 20.0,
            ch: 1,
        },
        ListModeEvent {
            event_id: 3,
            t_ns: 200.0,
            q_short: 12.0,
            q_long: 20.0,
            ch: 0,
        },
        ListModeEvent {
            event_id: 4,
            t_ns: 400.0,
            q_short: 11.0,
            q_long: 20.0,
            ch: 1,
        },
        // Invalid NaN event must be counted and skipped cleanly
        ListModeEvent {
            event_id: 5,
            t_ns: f64::NAN,
            q_short: 10.0,
            q_long: 20.0,
            ch: 0,
        },
    ];
    let bstats = ring.push_batch(batch);
    assert_eq!(bstats.accepted, 4);
    assert_eq!(bstats.dropped_overflow, 1);
    assert_eq!(bstats.rejected_invalid, 1);
    assert_eq!(ring.len(), 3);

    let sorted = ring.snapshot(true);
    let ids: Vec<u64> = sorted.iter().map(|e| e.event_id).collect();
    assert_eq!(ids, vec![2, 3, 4]); // event 1 was evicted, remaining sorted by t_ns (100, 200, 400)

    let stats = ring.stats();
    assert_eq!(stats.total_ingested, 4);
    assert_eq!(stats.total_dropped, 1);
    assert_eq!(stats.total_invalid, 1);
    assert_eq!(stats.t_min_ns, Some(100.0));
    assert_eq!(stats.t_max_ns, Some(400.0));
    // 2 intervals across 300 ns = 2 / 3e-7 Hz = 6.6667e6 Hz
    assert!((stats.estimated_rate_hz - (2.0 / 300.0e-9)).abs() < 1.0);

    // RejectNew backpressure behavior
    let mut bp = EventStreamBuffer::new(2, OverflowPolicy::RejectNew).expect("bp ok");
    assert!(bp
        .push(ListModeEvent {
            event_id: 1,
            t_ns: 0.0,
            q_short: 1.0,
            q_long: 2.0,
            ch: 0
        })
        .unwrap());
    assert!(bp
        .push(ListModeEvent {
            event_id: 2,
            t_ns: 10.0,
            q_short: 1.0,
            q_long: 2.0,
            ch: 0
        })
        .unwrap());
    assert!(!bp
        .push(ListModeEvent {
            event_id: 3,
            t_ns: 20.0,
            q_short: 1.0,
            q_long: 2.0,
            ch: 0
        })
        .unwrap());
    assert_eq!(bp.drain(0, true).len(), 2);
    assert!(bp.is_empty());
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data2_real_waveforms_ingest_through_bridge_and_stream_buffer() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../calibration/datasets/zenodo_psd_waveforms_7754573/derived");

    // 1. Liu Zenodo 7754573 (EJ299-33, 60 real waveforms)
    let liu_csv =
        fs::read_to_string(root.join("liu_7754573_subset.csv")).expect("read liu_7754573");
    let liu_wfs = parse_data2_waveform_csv(&liu_csv, 1.0e9, 500.0).expect("parse liu DATA.2");
    assert_eq!(liu_wfs.len(), 60);

    let liu_cfg = WaveformExtractConfig {
        baseline_samples: 40,
        auto_invert_negative: false,
        pre_peak_samples: 10,
        short_gate_samples: 27,
        long_gate_samples: 90,
        charge_scale: 1.0,
        refine_time_dcfd: true,
        dcfd_fraction: 0.4,
    };
    let mut stream = EventStreamBuffer::new(1024, OverflowPolicy::DropOldest).expect("stream ok");
    let bstats = stream
        .push_waveforms(&liu_wfs, &liu_cfg)
        .expect("push DATA.2 waveforms");
    assert_eq!(bstats.accepted, 60);
    assert_eq!(bstats.rejected_invalid, 0);

    let evs = stream.snapshot(false);
    let mut n_ratios = Vec::new();
    let mut g_ratios = Vec::new();
    for (wf, ev) in liu_wfs.iter().zip(evs.iter()) {
        match wf.label.as_deref() {
            Some("neutron") => n_ratios.push(ev.psd_ratio()),
            Some("gamma") => g_ratios.push(ev.psd_ratio()),
            other => panic!("unexpected label {other:?}"),
        }
    }
    let mean_n = n_ratios.iter().sum::<f64>() / n_ratios.len() as f64;
    let mean_g = g_ratios.iter().sum::<f64>() / g_ratios.len() as f64;
    assert!(
        mean_n > mean_g,
        "Liu 7754573 neutron PSD ({mean_n:.4}) must exceed gamma ({mean_g:.4})"
    );

    // 2. Wang Zenodo 14305929 (NE213A, 40 real waveforms)
    let wang_csv = fs::read_to_string(root.join("wang_ne213a_14305929_subset.csv"))
        .expect("read wang_14305929");
    let wang_wfs = parse_data2_waveform_csv(&wang_csv, 1.0e9, 1200.0).expect("parse wang DATA.2");
    assert_eq!(wang_wfs.len(), 40);

    let wang_cfg = WaveformExtractConfig {
        baseline_samples: 100,
        auto_invert_negative: false,
        pre_peak_samples: 15,
        short_gate_samples: 40,
        long_gate_samples: 250,
        charge_scale: 1.0,
        refine_time_dcfd: true,
        dcfd_fraction: 0.4,
    };
    let wang_evs = extract_list_mode_batch(&wang_wfs, &wang_cfg).expect("extract wang batch");
    let mut wn = Vec::new();
    let mut wg = Vec::new();
    for (wf, ev) in wang_wfs.iter().zip(wang_evs.iter()) {
        match wf.label.as_deref() {
            Some("neutron") => wn.push(ev.psd_ratio()),
            Some("gamma") => wg.push(ev.psd_ratio()),
            other => panic!("unexpected label {other:?}"),
        }
    }
    let mean_wn = wn.iter().sum::<f64>() / wn.len() as f64;
    let mean_wg = wg.iter().sum::<f64>() / wg.len() as f64;
    assert!(
        mean_wn > mean_wg,
        "Wang 14305929 NE213A neutron PSD ({mean_wn:.4}) must exceed gamma ({mean_wg:.4})"
    );
}
