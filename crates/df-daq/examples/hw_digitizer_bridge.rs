//! HW.1 example: Laboratory list-mode & digitizer hardware bridge (CAEN / DRS4 / Red Pitaya).
//!
//! Demonstrates:
//! 1. Synthesizing neutron-like (long tail) and gamma-like (fast decay) pulses,
//! 2. Encoding & parsing CAEN WaveDump binary, PSI DRS4 `DRS2` binary, and Red Pitaya `i16` binary,
//! 3. Extracting standard list-mode records (`event_id, t_ns, q_short, q_long, ch`),
//! 4. Ingesting into a bounded [`EventStreamBuffer`] and exporting canonical CSV + `DFLM` binary.
//!
//! Run with: `cargo run -p df-daq --example hw_digitizer_bridge`

use df_daq::bridge::{
    encode_caen_wavedump_binary, encode_drs4_binary, encode_list_mode_binary,
    encode_red_pitaya_binary, format_list_mode_csv, parse_caen_wavedump_binary, parse_drs4_binary,
    parse_red_pitaya_binary, CaenBinaryConfig, Drs4BinaryConfig, EventStreamBuffer, OverflowPolicy,
    RedPitayaBinaryConfig, WaveformExtractConfig, WaveformRecord, DRS4_CELLS,
};
use df_daq::DqError;

fn make_pulse(
    n: usize,
    peak: usize,
    amp: f64,
    tau_fast: f64,
    tau_slow: f64,
    slow_f: f64,
) -> Vec<f64> {
    (0..n)
        .map(|i| {
            if i < peak.saturating_sub(5) {
                0.02
            } else if i < peak {
                0.02 + amp * ((i - (peak - 5)) as f64 / 5.0)
            } else {
                let dt = (i - peak) as f64;
                0.02 + amp
                    * ((1.0 - slow_f) * (-dt / tau_fast).exp() + slow_f * (-dt / tau_slow).exp())
            }
        })
        .collect()
}

fn main() -> Result<(), DqError> {
    println!("=== df-daq HW.1 Laboratory Digitizer & List-Mode Bridge ===\n");

    let mut stream = EventStreamBuffer::new(1024, OverflowPolicy::DropOldest)?;
    let extract_cfg = WaveformExtractConfig {
        baseline_samples: 30,
        auto_invert_negative: true,
        pre_peak_samples: 8,
        short_gate_samples: 22,
        long_gate_samples: 120,
        charge_scale: 1.0,
        refine_time_dcfd: true,
        dcfd_fraction: 0.4,
    };

    // 1. CAEN WaveDump binary (DT5730 500 MSPS / 14-bit)
    let caen_cfg = CaenBinaryConfig::default();
    let caen_src = vec![
        WaveformRecord {
            event_id: 1,
            t_ns: 1_000.0,
            ch: 0,
            f_s_hz: caen_cfg.f_s_hz,
            samples_v: make_pulse(256, 55, 0.90, 8.0, 55.0, 0.42),
            label: None,
            source_format: "caen_binary".into(),
        },
        WaveformRecord {
            event_id: 2,
            t_ns: 2_500.0,
            ch: 0,
            f_s_hz: caen_cfg.f_s_hz,
            samples_v: make_pulse(256, 55, 0.90, 8.0, 18.0, 0.05),
            label: None,
            source_format: "caen_binary".into(),
        },
    ];
    let caen_bin = encode_caen_wavedump_binary(&caen_src, &caen_cfg)?;
    let caen_wfs = parse_caen_wavedump_binary(&caen_bin, &caen_cfg)?;
    let caen_stats = stream.push_waveforms(&caen_wfs, &extract_cfg)?;
    println!(
        "1) CAEN WaveDump binary: {} bytes -> {} events ingested",
        caen_bin.len(),
        caen_stats.accepted
    );

    // 2. PSI DRS4 Evaluation Board binary (DRS2 v5, 5 GSPS, 1024 cells)
    let drs_src = vec![WaveformRecord {
        event_id: 3,
        t_ns: 4_000.0,
        ch: 1,
        f_s_hz: 5.0e9,
        samples_v: make_pulse(DRS4_CELLS, 120, 0.35, 10.0, 70.0, 0.40),
        label: None,
        source_format: "drs4_binary".into(),
    }];
    let drs_bin = encode_drs4_binary(&drs_src)?;
    let drs_wfs = parse_drs4_binary(&drs_bin, &Drs4BinaryConfig::default())?;
    let drs_stats = stream.push_waveforms(&drs_wfs, &extract_cfg)?;
    println!(
        "2) DRS4 binary (DRS2): {} bytes -> {} events ingested",
        drs_bin.len(),
        drs_stats.accepted
    );

    // 3. Red Pitaya STEMlab 125-14 raw i16 LE binary
    let rp_cfg = RedPitayaBinaryConfig {
        n_channels: 1,
        record_len: 256,
        ..RedPitayaBinaryConfig::default()
    };
    let rp_pulse = make_pulse(256, 55, 0.65, 8.0, 18.0, 0.06);
    let rp_bin = encode_red_pitaya_binary(&[&rp_pulse], &rp_cfg)?;
    let rp_wfs = parse_red_pitaya_binary(&rp_bin, &rp_cfg)?;
    let rp_stats = stream.push_waveforms(&rp_wfs, &extract_cfg)?;
    println!(
        "3) Red Pitaya binary (14-bit i16): {} bytes -> {} events ingested",
        rp_bin.len(),
        rp_stats.accepted
    );

    // 4. Snapshot stream buffer and export standard list-mode CSV + DFLM binary
    let events = stream.snapshot(true);
    let stats = stream.stats();
    let csv = format_list_mode_csv(&events);
    let dflm = encode_list_mode_binary(&events)?;
    println!(
        "\n4) Stream buffer: buffered={}, dropped={}, rate={:.1} Hz, DFLM={} bytes\n",
        stats.buffered,
        stats.total_dropped,
        stats.estimated_rate_hz,
        dflm.len()
    );
    println!("Standard List-Mode CSV:\n{csv}");
    Ok(())
}
