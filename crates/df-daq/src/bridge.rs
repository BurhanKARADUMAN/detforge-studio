//! `df-daq::bridge` — Laboratory list-mode & digitizer hardware bridge (HW.1).
//!
//! Provides a unified, panic-free ingestion layer for common nuclear-physics
//! digitizers and list-mode streams:
//! - **Standard list-mode record** (`ListModeEvent`: `event_id, t_ns, q_short, q_long, ch`)
//!   with CSV (`parse_list_mode_csv` / `format_list_mode_csv`) and compact
//!   little-endian binary (`DFLM` v1: `parse_list_mode_binary` / `encode_list_mode_binary`).
//! - **CAEN digitizers** (WaveDump binary 24-byte header + `u16` LE ADC codes,
//!   WaveDump ASCII dumps, and CoMPASS delimited waveform/list-mode CSV).
//! - **PSI DRS4 Evaluation Board** (`DRS2` / `TIME` / `B#` / `C00x` / `EHDR` / `T#`
//!   binary `.dat` files, 1024 cells per channel).
//! - **Red Pitaya STEMlab** (CSV with auto time-unit detection and raw `i16` LE
//!   14-bit signed DMA/AXI binary buffers).
//! - **DATA.2 labeled waveform CSV** (`label,pulse_idx,s0,s1,...` matching
//!   Zenodo 7754573 EJ299-33 and Zenodo 14305929 NE213A derived subsets).
//! - **Waveform → list-mode extraction** (`extract_list_mode_event`): baseline
//!   subtraction, optional negative-polarity inversion, dCFD timestamp
//!   refinement, and peak-anchored short/long trapezoidal charge integration
//!   such that `q_tail = q_long - q_short` matches `df-neutron::psd::charge_comparison_window`.
//! - **Bounded streaming ring buffer** (`EventStreamBuffer`) supporting
//!   `DropOldest` or `RejectNew` backpressure, out-of-order timestamp sorting,
//!   per-channel counts, and live event-rate estimation.
//!
//! All public entry points are panic-free: corrupt or out-of-range inputs return
//! `Err(DqError)` rather than panicking.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::dsp::{dcfd_triggers, DcfdConfig};
use crate::{DqError, Result};

/// Magic bytes for the compact DetForge List-Mode binary format (`DFLM` v1).
pub const DFLM_MAGIC: [u8; 4] = *b"DFLM";
/// Current version of the `DFLM` binary list-mode framing format.
pub const DFLM_VERSION: u16 = 1;
/// Header size in bytes for `DFLM` v1 (`magic[4] + version[2] + flags[2] + count[4] + reserved[4]`).
pub const DFLM_HEADER_BYTES: usize = 16;
/// Fixed record size in bytes for `DFLM` v1 (`event_id: u64, t_ns: f64, q_short: f64, q_long: f64, ch: u16`).
pub const DFLM_RECORD_BYTES: usize = 34;

/// Number of capacitor cells per channel in PSI DRS4 chips.
pub const DRS4_CELLS: usize = 1024;
/// CAEN WaveDump binary event header size (6 × `u32` little-endian = 24 bytes).
pub const CAEN_HEADER_BYTES: usize = 24;

/// Hard safety ceiling on events parsed in a single call to protect memory.
pub const MAX_PARSED_EVENTS: usize = 500_000;
/// Hard safety ceiling on samples per single parsed waveform.
pub const MAX_WAVEFORM_SAMPLES: usize = 131_072;
/// Hard safety ceiling on [`EventStreamBuffer`] capacity.
pub const MAX_STREAM_CAPACITY: usize = 1_000_000;

/// Supported laboratory digitizer / list-mode ingestion formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigitizerFormat {
    /// Standard DetForge list-mode CSV (`event_id,t_ns,q_short,q_long,ch`).
    ListModeCsv,
    /// Standard DetForge list-mode binary (`DFLM` v1).
    ListModeBinary,
    /// CAEN WaveDump ASCII or CoMPASS delimited CSV.
    CaenCsv,
    /// CAEN WaveDump binary `.dat` (24-byte LE header + `u16` LE ADC codes).
    CaenBinary,
    /// PSI DRS4 Evaluation Board binary `.dat` (`DRS2`/`TIME`/`EHDR`/`C00x`).
    Drs4Binary,
    /// Red Pitaya STEMlab CSV (`time,ch1[,ch2]`).
    RedPitayaCsv,
    /// Red Pitaya STEMlab raw signed 16-bit LE (`i16` LE) ADC buffer.
    RedPitayaBinary,
    /// DATA.2 labeled waveform CSV (`label,pulse_idx,s0,s1,...`).
    Data2Csv,
}

impl DigitizerFormat {
    /// Parse a case-insensitive format name (supports common aliases).
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "list_mode_csv" | "listmode_csv" | "list_csv" | "csv" => Ok(Self::ListModeCsv),
            "list_mode_binary" | "listmode_binary" | "dflm" | "list_bin" => {
                Ok(Self::ListModeBinary)
            }
            "caen_csv" | "caen_compass" | "caen_wavedump_csv" => Ok(Self::CaenCsv),
            "caen_binary" | "caen_bin" | "caen_wavedump" | "caen" => Ok(Self::CaenBinary),
            "drs4_binary" | "drs4_bin" | "drs4" => Ok(Self::Drs4Binary),
            "red_pitaya_csv" | "redpitaya_csv" | "rp_csv" => Ok(Self::RedPitayaCsv),
            "red_pitaya_binary" | "redpitaya_bin" | "red_pitaya_bin" | "rp_bin" => {
                Ok(Self::RedPitayaBinary)
            }
            "data2_csv" | "data2" | "zenodo_psd_csv" => Ok(Self::Data2Csv),
            other => Err(DqError(format!(
                "unknown digitizer format '{other}' (expected list_mode_csv, list_mode_binary, caen_csv, caen_binary, drs4_binary, red_pitaya_csv, red_pitaya_binary, data2_csv)"
            ))),
        }
    }

    /// Canonical snake_case identifier.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ListModeCsv => "list_mode_csv",
            Self::ListModeBinary => "list_mode_binary",
            Self::CaenCsv => "caen_csv",
            Self::CaenBinary => "caen_binary",
            Self::Drs4Binary => "drs4_binary",
            Self::RedPitayaCsv => "red_pitaya_csv",
            Self::RedPitayaBinary => "red_pitaya_binary",
            Self::Data2Csv => "data2_csv",
        }
    }
}

/// Standard DetForge list-mode event (`event_id, t_ns, q_short, q_long, ch`).
///
/// Follows the CAEN DPP-PSD / nuclear charge-comparison convention where:
/// - `q_short` is the prompt/short-gate charge integral,
/// - `q_long` is the total/long-gate charge integral (energy proxy),
/// - `q_tail = q_long - q_short`, and
/// - `psd_ratio = (q_long - q_short) / q_long = Q_tail / Q_total`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ListModeEvent {
    /// Monotonic or digitizer-assigned event identifier.
    pub event_id: u64,
    /// Event timestamp in nanoseconds.
    pub t_ns: f64,
    /// Short-gate (prompt) charge integral (arbitrary units or V·samples).
    pub q_short: f64,
    /// Long-gate (total) charge integral (energy proxy).
    pub q_long: f64,
    /// Digitizer channel index.
    pub ch: u16,
}

impl ListModeEvent {
    /// Validate finiteness and physical non-negativity of charge integrals.
    pub fn validate(&self) -> Result<()> {
        if !self.t_ns.is_finite() {
            return Err(DqError(format!(
                "event {}: t_ns must be finite, got {}",
                self.event_id, self.t_ns
            )));
        }
        if !(self.q_short.is_finite() && self.q_short >= 0.0) {
            return Err(DqError(format!(
                "event {}: q_short must be finite and >= 0, got {}",
                self.event_id, self.q_short
            )));
        }
        if !(self.q_long.is_finite() && self.q_long >= 0.0) {
            return Err(DqError(format!(
                "event {}: q_long must be finite and >= 0, got {}",
                self.event_id, self.q_long
            )));
        }
        Ok(())
    }

    /// Tail charge `Q_tail = max(0, q_long - q_short)`.
    pub fn q_tail(&self) -> f64 {
        if self.q_long.is_finite() && self.q_short.is_finite() {
            (self.q_long - self.q_short).max(0.0)
        } else {
            0.0
        }
    }

    /// Charge-comparison PSD ratio `Q_tail / Q_total = (q_long - q_short) / q_long`.
    /// Returns `0.0` when `q_long <= 0` or non-finite.
    pub fn psd_ratio(&self) -> f64 {
        if self.q_long.is_finite() && self.q_long > 0.0 && self.q_short.is_finite() {
            ((self.q_long - self.q_short) / self.q_long).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// One imported raw digitizer waveform record prior to list-mode feature extraction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaveformRecord {
    /// Event identifier or trigger counter.
    pub event_id: u64,
    /// Trigger timestamp in nanoseconds.
    pub t_ns: f64,
    /// Digitizer channel index.
    pub ch: u16,
    /// Sampling rate in Hz (`> 0`).
    pub f_s_hz: f64,
    /// Voltage (or normalized ADC) samples.
    pub samples_v: Vec<f64>,
    /// Optional ground-truth label from labeled datasets (e.g. DATA.2 `"neutron"` / `"gamma"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Source digitizer format label.
    pub source_format: String,
}

// ---------------------------------------------------------------------------
// 1. Standard List-Mode CSV & Binary (`DFLM` v1)
// ---------------------------------------------------------------------------

/// Parse standard list-mode CSV (`event_id,t_ns,q_short,q_long,ch`).
///
/// Accepts comma, semicolon, or tab delimiters; skips empty lines and `#`
/// comments; supports either an explicit header (including column reordering
/// and CAEN CoMPASS aliases `TIMETAG`, `ENERGYSHORT`, `ENERGY`, `CHANNEL`)
/// or headerless 5-column rows.
pub fn parse_list_mode_csv(text: &str) -> Result<Vec<ListModeEvent>> {
    let mut events = Vec::new();
    let mut col_map: Option<[Option<usize>; 5]> = None; // [event_id, t_ns, q_short, q_long, ch]
    let mut auto_id: u64 = 0;

    for (line_no, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let delim = if line.contains(';') {
            ';'
        } else if line.contains('\t') {
            '\t'
        } else {
            ','
        };
        let fields: Vec<&str> = line.split(delim).map(str::trim).collect();

        // Detect header row on first non-empty line if any cell is non-numeric.
        if col_map.is_none() && fields.iter().any(|f| f.parse::<f64>().is_err()) {
            let mut map = [None; 5];
            for (idx, h) in fields.iter().enumerate() {
                let key = h.to_ascii_lowercase().replace([' ', '-'], "_");
                match key.as_str() {
                    "event_id" | "event" | "id" | "ev" | "pulse_idx" => map[0] = Some(idx),
                    "t_ns" | "time_ns" | "timestamp_ns" | "timetag" | "t" => map[1] = Some(idx),
                    "q_short" | "qshort" | "energyshort" | "q_fast" => map[2] = Some(idx),
                    "q_long" | "qlong" | "energy" | "q_total" | "q_tot" => map[3] = Some(idx),
                    "ch" | "channel" | "chan" => map[4] = Some(idx),
                    _ => {}
                }
            }
            if map[1].is_none() || map[2].is_none() || map[3].is_none() {
                return Err(DqError(format!(
                    "list-mode CSV line {}: header must include t_ns, q_short, q_long columns (got '{line}')",
                    line_no + 1
                )));
            }
            col_map = Some(map);
            continue;
        }

        let map = col_map.unwrap_or([Some(0), Some(1), Some(2), Some(3), Some(4)]);
        let get_str =
            |slot: usize| -> Option<&str> { map[slot].and_then(|i| fields.get(i).copied()) };

        let event_id = match get_str(0) {
            Some(s) => s.parse::<u64>().map_err(|_| {
                DqError(format!(
                    "list-mode CSV line {}: invalid event_id '{s}'",
                    line_no + 1
                ))
            })?,
            None => {
                let id = auto_id;
                auto_id = auto_id.saturating_add(1);
                id
            }
        };
        let t_ns = get_str(1)
            .ok_or_else(|| {
                DqError(format!(
                    "list-mode CSV line {}: missing t_ns column",
                    line_no + 1
                ))
            })?
            .parse::<f64>()
            .map_err(|_| {
                DqError(format!(
                    "list-mode CSV line {}: invalid t_ns value",
                    line_no + 1
                ))
            })?;
        let q_short = get_str(2)
            .ok_or_else(|| {
                DqError(format!(
                    "list-mode CSV line {}: missing q_short column",
                    line_no + 1
                ))
            })?
            .parse::<f64>()
            .map_err(|_| {
                DqError(format!(
                    "list-mode CSV line {}: invalid q_short value",
                    line_no + 1
                ))
            })?;
        let q_long = get_str(3)
            .ok_or_else(|| {
                DqError(format!(
                    "list-mode CSV line {}: missing q_long column",
                    line_no + 1
                ))
            })?
            .parse::<f64>()
            .map_err(|_| {
                DqError(format!(
                    "list-mode CSV line {}: invalid q_long value",
                    line_no + 1
                ))
            })?;
        let ch = match get_str(4) {
            Some(s) => s.parse::<u16>().map_err(|_| {
                DqError(format!(
                    "list-mode CSV line {}: invalid ch '{s}'",
                    line_no + 1
                ))
            })?,
            None => 0,
        };

        let ev = ListModeEvent {
            event_id,
            t_ns,
            q_short,
            q_long,
            ch,
        };
        ev.validate()?;
        if events.len() >= MAX_PARSED_EVENTS {
            return Err(DqError(format!(
                "list-mode CSV exceeds maximum event limit ({MAX_PARSED_EVENTS})"
            )));
        }
        events.push(ev);
    }

    Ok(events)
}

/// Format list-mode events into canonical `event_id,t_ns,q_short,q_long,ch` CSV.
pub fn format_list_mode_csv(events: &[ListModeEvent]) -> String {
    let mut out = String::with_capacity(32 + events.len() * 48);
    out.push_str("event_id,t_ns,q_short,q_long,ch\n");
    for ev in events {
        out.push_str(&format!(
            "{},{:.6},{:.6},{:.6},{}\n",
            ev.event_id, ev.t_ns, ev.q_short, ev.q_long, ev.ch
        ));
    }
    out
}

/// Encode list-mode events into the compact little-endian `DFLM` v1 binary format.
pub fn encode_list_mode_binary(events: &[ListModeEvent]) -> Result<Vec<u8>> {
    if events.len() > MAX_PARSED_EVENTS {
        return Err(DqError(format!(
            "cannot encode {} events (max {MAX_PARSED_EVENTS})",
            events.len()
        )));
    }
    let mut buf = Vec::with_capacity(DFLM_HEADER_BYTES + events.len() * DFLM_RECORD_BYTES);
    buf.extend_from_slice(&DFLM_MAGIC);
    buf.extend_from_slice(&DFLM_VERSION.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&(events.len() as u32).to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    for ev in events {
        ev.validate()?;
        buf.extend_from_slice(&ev.event_id.to_le_bytes());
        buf.extend_from_slice(&ev.t_ns.to_le_bytes());
        buf.extend_from_slice(&ev.q_short.to_le_bytes());
        buf.extend_from_slice(&ev.q_long.to_le_bytes());
        buf.extend_from_slice(&ev.ch.to_le_bytes());
    }
    Ok(buf)
}

/// Parse a little-endian `DFLM` v1 binary list-mode buffer.
pub fn parse_list_mode_binary(bytes: &[u8]) -> Result<Vec<ListModeEvent>> {
    if bytes.len() < DFLM_HEADER_BYTES {
        return Err(DqError(format!(
            "DFLM binary too short: {} bytes (need >= {DFLM_HEADER_BYTES})",
            bytes.len()
        )));
    }
    if bytes[0..4] != DFLM_MAGIC {
        return Err(DqError("DFLM binary invalid magic header".into()));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != DFLM_VERSION {
        return Err(DqError(format!(
            "unsupported DFLM version {version} (expected {DFLM_VERSION})"
        )));
    }
    let count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if count > MAX_PARSED_EVENTS {
        return Err(DqError(format!(
            "DFLM record count {count} exceeds maximum {MAX_PARSED_EVENTS}"
        )));
    }
    let expected_len = DFLM_HEADER_BYTES
        .checked_add(count.saturating_mul(DFLM_RECORD_BYTES))
        .ok_or_else(|| DqError("DFLM size overflow".into()))?;
    if bytes.len() < expected_len {
        return Err(DqError(format!(
            "DFLM binary truncated: have {} bytes, expected {expected_len} for {count} events",
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(count);
    let mut off = DFLM_HEADER_BYTES;
    for _ in 0..count {
        let event_id = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap_or([0; 8]));
        let t_ns = f64::from_le_bytes(bytes[off + 8..off + 16].try_into().unwrap_or([0; 8]));
        let q_short = f64::from_le_bytes(bytes[off + 16..off + 24].try_into().unwrap_or([0; 8]));
        let q_long = f64::from_le_bytes(bytes[off + 24..off + 32].try_into().unwrap_or([0; 8]));
        let ch = u16::from_le_bytes([bytes[off + 32], bytes[off + 33]]);
        let ev = ListModeEvent {
            event_id,
            t_ns,
            q_short,
            q_long,
            ch,
        };
        ev.validate()?;
        out.push(ev);
        off += DFLM_RECORD_BYTES;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 2. CAEN WaveDump Binary & WaveDump/CoMPASS CSV
// ---------------------------------------------------------------------------

/// Configuration for decoding CAEN WaveDump binary (`.dat`) or ASCII waveforms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaenBinaryConfig {
    /// Digitizer sampling frequency in Hz (e.g. 500e6 for DT5730, 1e9 for DT5751).
    pub f_s_hz: f64,
    /// ADC bit depth (10, 12, 14, or 16; default 14 for DT5730).
    pub n_bits: u32,
    /// Full-scale input voltage span in volts (typically 2.0 Vpp or 0.5 Vpp).
    pub fsr_v: f64,
    /// Trigger time-tag tick duration in nanoseconds (8.0 ns on DT5730, 2.0 ns on DT5751).
    pub tick_ns: f64,
    /// Invert ADC codes (`max_code - code`) for negative-going PMT/SiPM pulses.
    pub invert_polarity: bool,
}

impl Default for CaenBinaryConfig {
    fn default() -> Self {
        Self {
            f_s_hz: 500.0e6,
            n_bits: 14,
            fsr_v: 2.0,
            tick_ns: 8.0,
            invert_polarity: false,
        }
    }
}

impl CaenBinaryConfig {
    /// Validate configuration bounds.
    pub fn validate(&self) -> Result<()> {
        if !(self.f_s_hz.is_finite() && self.f_s_hz > 0.0 && self.f_s_hz <= 20.0e9) {
            return Err(DqError(format!(
                "caen f_s_hz {} must be finite in (0, 20e9]",
                self.f_s_hz
            )));
        }
        if !(8..=16).contains(&self.n_bits) {
            return Err(DqError(format!(
                "caen n_bits {} must be in [8, 16]",
                self.n_bits
            )));
        }
        if !(self.fsr_v.is_finite() && self.fsr_v > 0.0 && self.fsr_v <= 50.0) {
            return Err(DqError(format!(
                "caen fsr_v {} must be finite in (0, 50]",
                self.fsr_v
            )));
        }
        if !(self.tick_ns.is_finite() && self.tick_ns > 0.0) {
            return Err(DqError(format!(
                "caen tick_ns {} must be finite and > 0",
                self.tick_ns
            )));
        }
        Ok(())
    }

    fn lsb_v(&self) -> f64 {
        self.fsr_v / (1u32 << self.n_bits) as f64
    }
}

/// Parse one or more concatenated CAEN WaveDump binary events (24-byte LE header
/// + `u16` LE ADC codes per event).
pub fn parse_caen_wavedump_binary(
    bytes: &[u8],
    cfg: &CaenBinaryConfig,
) -> Result<Vec<WaveformRecord>> {
    cfg.validate()?;
    if bytes.is_empty() {
        return Err(DqError("CAEN binary buffer is empty".into()));
    }
    let lsb = cfg.lsb_v();
    let max_code = (1u32 << cfg.n_bits) - 1;
    let mut records = Vec::new();
    let mut off = 0usize;

    while off < bytes.len() {
        if bytes.len() - off < CAEN_HEADER_BYTES {
            return Err(DqError(format!(
                "CAEN binary truncated header at byte {off} (remaining {} < {CAEN_HEADER_BYTES})",
                bytes.len() - off
            )));
        }
        let read_u32 = |at: usize| -> u32 {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let event_size = read_u32(off) as usize;
        let _board_id = read_u32(off + 4);
        let _pattern = read_u32(off + 8);
        let channel = read_u32(off + 12);
        let event_counter = read_u32(off + 16);
        let trigger_time_tag = read_u32(off + 20);

        if event_size < CAEN_HEADER_BYTES || !(event_size - CAEN_HEADER_BYTES).is_multiple_of(2) {
            return Err(DqError(format!(
                "CAEN binary invalid event_size {event_size} at byte {off}"
            )));
        }
        if event_size > bytes.len() - off {
            return Err(DqError(format!(
                "CAEN binary truncated event payload at byte {off}: need {event_size} bytes, have {}",
                bytes.len() - off
            )));
        }
        let n_samples = (event_size - CAEN_HEADER_BYTES) / 2;
        if n_samples == 0 || n_samples > MAX_WAVEFORM_SAMPLES {
            return Err(DqError(format!(
                "CAEN binary sample count {n_samples} out of [1, {MAX_WAVEFORM_SAMPLES}]"
            )));
        }
        let mut samples_v = Vec::with_capacity(n_samples);
        let payload = &bytes[off + CAEN_HEADER_BYTES..off + event_size];
        for &chunk in payload.as_chunks::<2>().0 {
            let raw = u16::from_le_bytes(chunk) as u32 & max_code;
            let code = if cfg.invert_polarity {
                max_code - raw
            } else {
                raw
            };
            samples_v.push(code as f64 * lsb);
        }

        if records.len() >= MAX_PARSED_EVENTS {
            return Err(DqError(format!(
                "CAEN binary exceeds maximum event limit ({MAX_PARSED_EVENTS})"
            )));
        }
        records.push(WaveformRecord {
            event_id: event_counter as u64,
            t_ns: trigger_time_tag as f64 * cfg.tick_ns,
            ch: (channel & 0xFFFF) as u16,
            f_s_hz: cfg.f_s_hz,
            samples_v,
            label: None,
            source_format: "caen_binary".to_string(),
        });
        off += event_size;
    }

    Ok(records)
}

/// Encode [`WaveformRecord`]s into CAEN WaveDump binary `.dat` format (24-byte LE header
/// + `u16` LE ADC codes) for testing, export, or hardware-in-the-loop replay.
pub fn encode_caen_wavedump_binary(
    records: &[WaveformRecord],
    cfg: &CaenBinaryConfig,
) -> Result<Vec<u8>> {
    cfg.validate()?;
    let lsb = cfg.lsb_v();
    let max_code = (1u32 << cfg.n_bits) - 1;
    let mut out = Vec::new();
    for rec in records {
        if rec.samples_v.is_empty() || rec.samples_v.len() > MAX_WAVEFORM_SAMPLES {
            return Err(DqError(format!(
                "CAEN encode: invalid sample count {}",
                rec.samples_v.len()
            )));
        }
        let event_size = (CAEN_HEADER_BYTES + rec.samples_v.len() * 2) as u32;
        let ttt = (rec.t_ns / cfg.tick_ns).round().clamp(0.0, u32::MAX as f64) as u32;
        out.extend_from_slice(&event_size.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // board_id
        out.extend_from_slice(&0u32.to_le_bytes()); // pattern
        out.extend_from_slice(&(rec.ch as u32).to_le_bytes());
        out.extend_from_slice(&(rec.event_id as u32).to_le_bytes());
        out.extend_from_slice(&ttt.to_le_bytes());
        for &v in &rec.samples_v {
            let v_safe = if v.is_finite() { v } else { 0.0 };
            let raw = (v_safe / lsb).round().clamp(0.0, max_code as f64) as u32;
            let code = if cfg.invert_polarity {
                max_code - raw
            } else {
                raw
            };
            out.extend_from_slice(&(code as u16).to_le_bytes());
        }
    }
    Ok(out)
}

/// Parse CAEN WaveDump ASCII text (multi-event `Record Length:` blocks) or
/// CAEN CoMPASS delimited waveform CSV (`BOARD;CHANNEL;TIMETAG;ENERGY;ENERGYSHORT;FLAGS;SAMPLES...`).
pub fn parse_caen_csv(text: &str, cfg: &CaenBinaryConfig) -> Result<Vec<WaveformRecord>> {
    cfg.validate()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(DqError("CAEN CSV/ASCII input is empty".into()));
    }

    // Mode A: CAEN WaveDump ASCII dump ("Record Length: ...")
    if trimmed.contains("Record Length:") {
        let lsb = cfg.lsb_v();
        let max_code = ((1u32 << cfg.n_bits) - 1) as f64;
        let mut records = Vec::new();
        let mut cur_ch: u16 = 0;
        let mut cur_ev: u64 = 0;
        let mut cur_t_ns: f64 = 0.0;
        let mut cur_samples: Vec<f64> = Vec::new();
        let mut in_event = false;

        let flush = |records: &mut Vec<WaveformRecord>,
                     cur_ev: u64,
                     cur_t_ns: f64,
                     cur_ch: u16,
                     cur_samples: &mut Vec<f64>|
         -> Result<()> {
            if !cur_samples.is_empty() {
                if records.len() >= MAX_PARSED_EVENTS {
                    return Err(DqError(format!(
                        "CAEN ASCII exceeds max event count ({MAX_PARSED_EVENTS})"
                    )));
                }
                records.push(WaveformRecord {
                    event_id: cur_ev,
                    t_ns: cur_t_ns,
                    ch: cur_ch,
                    f_s_hz: cfg.f_s_hz,
                    samples_v: std::mem::take(cur_samples),
                    label: None,
                    source_format: "caen_csv".to_string(),
                });
            }
            Ok(())
        };

        for raw_line in trimmed.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("Record Length:") {
                if in_event {
                    flush(&mut records, cur_ev, cur_t_ns, cur_ch, &mut cur_samples)?;
                }
                in_event = true;
                cur_ch = 0;
                cur_ev = records.len() as u64;
                cur_t_ns = 0.0;
                let _ = rest.trim().parse::<usize>();
            } else if let Some(rest) = line.strip_prefix("Channel:") {
                cur_ch = rest.trim().parse::<u16>().unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("Event Number:") {
                cur_ev = rest.trim().parse::<u64>().unwrap_or(records.len() as u64);
            } else if let Some(rest) = line.strip_prefix("Trigger Time Stamp:") {
                let ttt = rest.trim().parse::<f64>().unwrap_or(0.0);
                cur_t_ns = ttt * cfg.tick_ns;
            } else if line.contains(':') {
                // BoardID, Pattern, DC offset (DAC) — metadata lines
                continue;
            } else {
                let raw = line
                    .parse::<f64>()
                    .map_err(|_| DqError(format!("CAEN WaveDump ASCII invalid sample '{line}'")))?;
                if !raw.is_finite() {
                    return Err(DqError("CAEN WaveDump ASCII non-finite sample".into()));
                }
                let val = if cfg.invert_polarity {
                    (max_code - raw) * lsb
                } else {
                    raw * lsb
                };
                if cur_samples.len() >= MAX_WAVEFORM_SAMPLES {
                    return Err(DqError(format!(
                        "CAEN ASCII waveform exceeds {MAX_WAVEFORM_SAMPLES} samples"
                    )));
                }
                cur_samples.push(val);
            }
        }
        if in_event {
            flush(&mut records, cur_ev, cur_t_ns, cur_ch, &mut cur_samples)?;
        }
        if records.is_empty() {
            return Err(DqError(
                "CAEN WaveDump ASCII contained no waveform samples".into(),
            ));
        }
        return Ok(records);
    }

    // Mode B: CAEN CoMPASS waveform CSV (BOARD;CHANNEL;TIMETAG;ENERGY;ENERGYSHORT;FLAGS;SAMPLES...)
    let lsb = cfg.lsb_v();
    let max_code = ((1u32 << cfg.n_bits) - 1) as f64;
    let mut records = Vec::new();
    let mut header_seen = false;
    let mut sample_start_col = 6usize;
    let mut ch_col = 1usize;
    let mut tt_col = 2usize;

    for (line_no, raw_line) in trimmed.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let delim = if line.contains(';') { ';' } else { ',' };
        let parts: Vec<&str> = line.split(delim).map(str::trim).collect();
        if !header_seen && parts.iter().any(|p| p.parse::<f64>().is_err()) {
            header_seen = true;
            for (i, h) in parts.iter().enumerate() {
                match h.to_ascii_uppercase().as_str() {
                    "CHANNEL" | "CH" => ch_col = i,
                    "TIMETAG" | "T_NS" | "TIME_NS" => tt_col = i,
                    "SAMPLES" | "S0" => {
                        sample_start_col = i;
                        break;
                    }
                    _ => {}
                }
            }
            continue;
        }
        if parts.len() <= sample_start_col + 1 {
            return Err(DqError(format!(
                "CAEN CoMPASS CSV line {}: expected waveform samples starting at column {sample_start_col}",
                line_no + 1
            )));
        }
        let ch = parts
            .get(ch_col)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        let tt_raw = parts
            .get(tt_col)
            .and_then(|s| s.parse::<f64>().ok())
            .ok_or_else(|| {
                DqError(format!(
                    "CAEN CoMPASS CSV line {}: invalid TIMETAG",
                    line_no + 1
                ))
            })?;
        // CoMPASS TIMETAG is in picoseconds when large or ticks; scale via tick_ns (default 1e-3 ns/ps or user config).
        let t_ns = tt_raw * cfg.tick_ns;
        let mut samples_v = Vec::with_capacity(parts.len() - sample_start_col);
        for &tok in &parts[sample_start_col..] {
            if tok.is_empty() {
                continue;
            }
            let raw = tok.parse::<f64>().map_err(|_| {
                DqError(format!(
                    "CAEN CoMPASS CSV line {}: invalid sample '{tok}'",
                    line_no + 1
                ))
            })?;
            if !raw.is_finite() {
                return Err(DqError(format!(
                    "CAEN CoMPASS CSV line {}: non-finite sample",
                    line_no + 1
                )));
            }
            let v = if cfg.invert_polarity {
                (max_code - raw) * lsb
            } else {
                raw * lsb
            };
            samples_v.push(v);
        }
        if samples_v.len() < 2 {
            return Err(DqError(format!(
                "CAEN CoMPASS CSV line {}: waveform must have >= 2 samples",
                line_no + 1
            )));
        }
        if records.len() >= MAX_PARSED_EVENTS {
            return Err(DqError(format!(
                "CAEN CSV exceeds max event limit ({MAX_PARSED_EVENTS})"
            )));
        }
        records.push(WaveformRecord {
            event_id: records.len() as u64,
            t_ns,
            ch,
            f_s_hz: cfg.f_s_hz,
            samples_v,
            label: None,
            source_format: "caen_csv".to_string(),
        });
    }
    if records.is_empty() {
        return Err(DqError("CAEN CSV contained no waveform events".into()));
    }
    Ok(records)
}

// ---------------------------------------------------------------------------
// 3. PSI DRS4 Evaluation Board Binary (`.dat`, DRSOsc v5 `DRS2`)
// ---------------------------------------------------------------------------

/// Configuration for decoding PSI DRS4 Evaluation Board binary `.dat` files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Drs4BinaryConfig {
    /// Fallback sampling rate in Hz if bin-width calibration is degenerate (default 5 GSPS).
    pub fallback_f_s_hz: f64,
    /// Invert polarity for negative-going PMT/SiPM pulses.
    pub invert_polarity: bool,
}

impl Default for Drs4BinaryConfig {
    fn default() -> Self {
        Self {
            fallback_f_s_hz: 5.0e9,
            invert_polarity: false,
        }
    }
}

impl Drs4BinaryConfig {
    /// Validate configuration bounds.
    pub fn validate(&self) -> Result<()> {
        if !(self.fallback_f_s_hz.is_finite()
            && self.fallback_f_s_hz > 0.0
            && self.fallback_f_s_hz <= 20.0e9)
        {
            return Err(DqError(format!(
                "drs4 fallback_f_s_hz {} must be in (0, 20e9]",
                self.fallback_f_s_hz
            )));
        }
        Ok(())
    }
}

fn drs4_channel_index(tag: &[u8]) -> Option<u16> {
    if tag.len() == 4 && tag[0] == b'C' && tag[1..4].iter().all(|b| b.is_ascii_digit()) {
        let s = std::str::from_utf8(&tag[1..4]).ok()?;
        let num = s.parse::<u16>().ok()?;
        if num >= 1 {
            return Some(num - 1);
        }
    }
    None
}

/// Parse a PSI DRS4 Evaluation Board binary `.dat` buffer (`DRS2` v5 header,
/// `TIME` calibration block, and one or more `EHDR` event blocks).
pub fn parse_drs4_binary(bytes: &[u8], cfg: &Drs4BinaryConfig) -> Result<Vec<WaveformRecord>> {
    cfg.validate()?;
    if bytes.len() < 12 {
        return Err(DqError("DRS4 binary too short for file header".into()));
    }
    if &bytes[0..4] != b"DRS2" {
        return Err(DqError("DRS4 binary missing 'DRS2' magic header".into()));
    }
    if &bytes[4..8] != b"TIME" {
        return Err(DqError(
            "DRS4 binary missing 'TIME' calibration block".into(),
        ));
    }

    let mut off = 8usize;
    let mut ch_mean_dt_ns: BTreeMap<u16, f64> = BTreeMap::new();

    // Parse board/channel time calibration table until first `EHDR`.
    while off + 4 <= bytes.len() && &bytes[off..off + 4] != b"EHDR" {
        if &bytes[off..off + 2] == b"B#" {
            off += 4; // B# + u16 board serial
            continue;
        }
        if let Some(ch) = drs4_channel_index(&bytes[off..off + 4]) {
            off += 4;
            let table_bytes = DRS4_CELLS * 4;
            if off + table_bytes > bytes.len() {
                return Err(DqError(format!(
                    "DRS4 binary truncated TIME bin-width table for ch {ch}"
                )));
            }
            let mut sum_dt = 0.0f64;
            let mut valid = 0usize;
            for cell in 0..DRS4_CELLS {
                let p = off + cell * 4;
                let dt =
                    f32::from_le_bytes([bytes[p], bytes[p + 1], bytes[p + 2], bytes[p + 3]]) as f64;
                if dt.is_finite() && dt > 0.0 {
                    sum_dt += dt;
                    valid += 1;
                }
            }
            if valid > 0 {
                ch_mean_dt_ns.insert(ch, sum_dt / valid as f64);
            }
            off += table_bytes;
        } else {
            return Err(DqError(format!(
                "DRS4 binary unexpected token in TIME header at byte {off}"
            )));
        }
    }

    if off + 4 > bytes.len() || &bytes[off..off + 4] != b"EHDR" {
        return Err(DqError(
            "DRS4 binary contains no 'EHDR' event blocks".into(),
        ));
    }

    let mut records = Vec::new();
    while off < bytes.len() {
        // EHDR (4) + serial (4) + 8*u16 timestamp/range (16) = 24 bytes
        if bytes.len() - off < 24 || &bytes[off..off + 4] != b"EHDR" {
            return Err(DqError(format!(
                "DRS4 binary invalid or truncated EHDR at byte {off}"
            )));
        }
        let read_u16 = |at: usize| -> u16 { u16::from_le_bytes([bytes[at], bytes[at + 1]]) };
        let read_u32 = |at: usize| -> u32 {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let event_serial = read_u32(off + 4) as u64;
        let hour = read_u16(off + 14) as f64;
        let minute = read_u16(off + 16) as f64;
        let second = read_u16(off + 18) as f64;
        let millis = read_u16(off + 20) as f64;
        let range_mv = read_u16(off + 22) as i16;
        let range_center_v = range_mv as f64 * 1.0e-3;
        let t_ns = ((hour * 3600.0 + minute * 60.0 + second) * 1.0e3 + millis) * 1.0e6;
        off += 24;

        // Parse one or more board blocks (`B#` + serial, `T#` + trigger_cell, `C00x` channels)
        let mut parsed_any_ch = false;
        while off + 4 <= bytes.len() && &bytes[off..off + 4] != b"EHDR" {
            if &bytes[off..off + 2] == b"B#" {
                off += 4;
                if off + 4 <= bytes.len() && &bytes[off..off + 2] == b"T#" {
                    off += 4; // T# + u16 trigger_cell
                }
                continue;
            }
            if &bytes[off..off + 2] == b"T#" {
                off += 4;
                continue;
            }
            let Some(ch) = drs4_channel_index(&bytes[off..off + 4]) else {
                return Err(DqError(format!(
                    "DRS4 binary unexpected channel tag at byte {off}"
                )));
            };
            off += 4;
            // 4-byte scaler + 1024 * u16 ADC samples
            let payload_bytes = 4 + DRS4_CELLS * 2;
            if off + payload_bytes > bytes.len() {
                return Err(DqError(format!(
                    "DRS4 binary truncated waveform payload for event {event_serial} ch {ch}"
                )));
            }
            let _scaler = read_u32(off);
            off += 4;

            let f_s_hz = ch_mean_dt_ns
                .get(&ch)
                .copied()
                .filter(|&dt| dt.is_finite() && dt > 0.0)
                .map(|dt| 1.0e9 / dt)
                .unwrap_or(cfg.fallback_f_s_hz);

            let mut samples_v = Vec::with_capacity(DRS4_CELLS);
            for cell in 0..DRS4_CELLS {
                let raw = read_u16(off + cell * 2);
                let mut v = (raw as f64 / 65536.0) - 0.5 + range_center_v;
                if cfg.invert_polarity {
                    v = -v;
                }
                samples_v.push(v);
            }
            off += DRS4_CELLS * 2;
            parsed_any_ch = true;

            if records.len() >= MAX_PARSED_EVENTS {
                return Err(DqError(format!(
                    "DRS4 binary exceeds maximum event limit ({MAX_PARSED_EVENTS})"
                )));
            }
            records.push(WaveformRecord {
                event_id: event_serial,
                t_ns,
                ch,
                f_s_hz,
                samples_v,
                label: None,
                source_format: "drs4_binary".to_string(),
            });
        }

        if !parsed_any_ch {
            return Err(DqError(format!(
                "DRS4 binary EHDR event {event_serial} contained no channel waveforms"
            )));
        }
    }

    Ok(records)
}

/// Encode [`WaveformRecord`]s into a valid PSI DRS4 Evaluation Board (`DRS2` v5)
/// binary buffer. Records shorter than 1024 samples are zero-padded to 1024 cells;
/// records longer than 1024 are truncated to 1024 cells.
pub fn encode_drs4_binary(records: &[WaveformRecord]) -> Result<Vec<u8>> {
    if records.is_empty() {
        return Err(DqError("DRS4 encode requires at least one record".into()));
    }
    let mut channels: BTreeMap<u16, f64> = BTreeMap::new();
    for r in records {
        if r.ch >= 4 {
            return Err(DqError(format!(
                "DRS4 supports channels 0..=3, got {}",
                r.ch
            )));
        }
        let dt_ns = if r.f_s_hz.is_finite() && r.f_s_hz > 0.0 {
            1.0e9 / r.f_s_hz
        } else {
            0.2
        };
        channels.entry(r.ch).or_insert(dt_ns);
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"DRS2");
    out.extend_from_slice(b"TIME");
    out.extend_from_slice(b"B#");
    out.extend_from_slice(&1001u16.to_le_bytes());
    for (&ch, &dt_ns) in &channels {
        let tag = format!("C{:03}", ch + 1);
        out.extend_from_slice(tag.as_bytes());
        let dt_f32 = dt_ns as f32;
        for _ in 0..DRS4_CELLS {
            out.extend_from_slice(&dt_f32.to_le_bytes());
        }
    }

    for rec in records {
        out.extend_from_slice(b"EHDR");
        out.extend_from_slice(&(rec.event_id as u32).to_le_bytes());
        // Encode t_ns into hour/minute/second/millisecond (clamped safely)
        let total_ms = (rec.t_ns.max(0.0) * 1.0e-6).round() as u64;
        let ms = (total_ms % 1000) as u16;
        let total_s = total_ms / 1000;
        let sec = (total_s % 60) as u16;
        let min = ((total_s / 60) % 60) as u16;
        let hr = ((total_s / 3600) % 24) as u16;
        out.extend_from_slice(&2026u16.to_le_bytes()); // year
        out.extend_from_slice(&12u16.to_le_bytes()); // month
        out.extend_from_slice(&14u16.to_le_bytes()); // day
        out.extend_from_slice(&hr.to_le_bytes());
        out.extend_from_slice(&min.to_le_bytes());
        out.extend_from_slice(&sec.to_le_bytes());
        out.extend_from_slice(&ms.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // range_mv = 0 (±0.5 V)
        out.extend_from_slice(b"B#");
        out.extend_from_slice(&1001u16.to_le_bytes());
        out.extend_from_slice(b"T#");
        out.extend_from_slice(&0u16.to_le_bytes());
        let tag = format!("C{:03}", rec.ch + 1);
        out.extend_from_slice(tag.as_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // scaler
        for cell in 0..DRS4_CELLS {
            let v = rec.samples_v.get(cell).copied().unwrap_or(0.0);
            let v_safe = if v.is_finite() { v } else { 0.0 };
            let raw = ((v_safe + 0.5) * 65536.0).round().clamp(0.0, 65535.0) as u16;
            out.extend_from_slice(&raw.to_le_bytes());
        }
    }

    Ok(out)
}

// ---------------------------------------------------------------------------
// 4. Red Pitaya STEMlab CSV & Raw `i16` LE Binary
// ---------------------------------------------------------------------------

/// Configuration for decoding Red Pitaya STEMlab CSV waveforms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RedPitayaCsvConfig {
    /// Base ADC sampling rate in Hz (default 125 MSPS for STEMlab 125-14).
    pub f_s_hz: f64,
    /// Decimation factor (>= 1; effective `f_s = f_s_hz / decimation`).
    pub decimation: u32,
    /// Invert voltage polarity.
    pub invert_polarity: bool,
}

impl Default for RedPitayaCsvConfig {
    fn default() -> Self {
        Self {
            f_s_hz: 125.0e6,
            decimation: 1,
            invert_polarity: false,
        }
    }
}

impl RedPitayaCsvConfig {
    /// Validate configuration bounds.
    pub fn validate(&self) -> Result<()> {
        if !(self.f_s_hz.is_finite() && self.f_s_hz > 0.0 && self.f_s_hz <= 20.0e9) {
            return Err(DqError(format!(
                "red_pitaya f_s_hz {} must be in (0, 20e9]",
                self.f_s_hz
            )));
        }
        if self.decimation == 0 {
            return Err(DqError("red_pitaya decimation must be >= 1".into()));
        }
        Ok(())
    }
}

/// Parse Red Pitaya STEMlab CSV (`time,in1[,in2]` or single-column voltage samples).
///
/// Automatically detects time-axis units (`t_s` / `time_s`, `t_us`, `t_ns`)
/// from header names and returns one [`WaveformRecord`] per active channel.
pub fn parse_red_pitaya_csv(text: &str, cfg: &RedPitayaCsvConfig) -> Result<Vec<WaveformRecord>> {
    cfg.validate()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(DqError("Red Pitaya CSV input is empty".into()));
    }

    let mut eff_fs = cfg.f_s_hz / cfg.decimation as f64;
    let mut time_scale_to_ns = 1.0f64;
    let mut has_time_col = false;
    let mut header_parsed = false;
    let mut times_ns: Vec<f64> = Vec::new();
    let mut channels: Vec<Vec<f64>> = Vec::new();

    for (line_no, raw_line) in trimmed.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            // Optional metadata comment: `# f_s_hz=125000000` or `# decimation=8`
            for tok in comment.split([',', ';', ' ']) {
                if let Some((k, v)) = tok.split_once('=') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "f_s_hz" | "fs_hz" => {
                            if let Some(fs) = v
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|fs| fs.is_finite() && *fs > 0.0)
                            {
                                eff_fs = fs;
                            }
                        }
                        "decimation" => {
                            if let Some(d) = v.trim().parse::<u32>().ok().filter(|&d| d > 0) {
                                eff_fs = cfg.f_s_hz / d as f64;
                            }
                        }
                        _ => {}
                    }
                }
            }
            continue;
        }

        let delim = if line.contains(';') {
            ';'
        } else if line.contains('\t') {
            '\t'
        } else {
            ','
        };
        let cols: Vec<&str> = line.split(delim).map(str::trim).collect();

        if !header_parsed && cols.iter().any(|c| c.parse::<f64>().is_err()) {
            header_parsed = true;
            if let Some(first) = cols.first() {
                let h0 = first.to_ascii_lowercase();
                if h0.contains("time") || h0.starts_with("t_") || h0 == "t" {
                    has_time_col = true;
                    if h0.ends_with("_s") || h0 == "time" || h0 == "time_s" {
                        time_scale_to_ns = 1.0e9;
                    } else if h0.ends_with("_ms") {
                        time_scale_to_ns = 1.0e6;
                    } else if h0.ends_with("_us") {
                        time_scale_to_ns = 1.0e3;
                    } else {
                        time_scale_to_ns = 1.0;
                    }
                }
            }
            continue;
        }
        if !header_parsed {
            header_parsed = true;
            has_time_col = cols.len() >= 2;
        }

        let start_ch = if has_time_col { 1 } else { 0 };
        if cols.len() <= start_ch {
            return Err(DqError(format!(
                "Red Pitaya CSV line {}: no channel voltage columns",
                line_no + 1
            )));
        }
        if has_time_col {
            let t_raw = cols[0].parse::<f64>().map_err(|_| {
                DqError(format!(
                    "Red Pitaya CSV line {}: invalid time '{}'",
                    line_no + 1,
                    cols[0]
                ))
            })?;
            if !t_raw.is_finite() {
                return Err(DqError(format!(
                    "Red Pitaya CSV line {}: non-finite time",
                    line_no + 1
                )));
            }
            times_ns.push(t_raw * time_scale_to_ns);
        }

        let n_ch = cols.len() - start_ch;
        if channels.is_empty() {
            channels = vec![Vec::new(); n_ch];
        } else if channels.len() != n_ch {
            return Err(DqError(format!(
                "Red Pitaya CSV line {}: expected {} channels, got {n_ch}",
                line_no + 1,
                channels.len()
            )));
        }

        for (c_idx, &tok) in cols[start_ch..].iter().enumerate() {
            let mut v = tok.parse::<f64>().map_err(|_| {
                DqError(format!(
                    "Red Pitaya CSV line {}: invalid voltage '{tok}'",
                    line_no + 1
                ))
            })?;
            if !v.is_finite() {
                return Err(DqError(format!(
                    "Red Pitaya CSV line {}: non-finite voltage",
                    line_no + 1
                )));
            }
            if cfg.invert_polarity {
                v = -v;
            }
            if channels[c_idx].len() >= MAX_WAVEFORM_SAMPLES {
                return Err(DqError(format!(
                    "Red Pitaya CSV exceeds {MAX_WAVEFORM_SAMPLES} samples"
                )));
            }
            channels[c_idx].push(v);
        }
    }

    if channels.is_empty() || channels[0].len() < 2 {
        return Err(DqError(
            "Red Pitaya CSV must contain at least 2 samples".into(),
        ));
    }

    // Refine sampling rate from time column if present and strictly increasing.
    if times_ns.len() >= 2 {
        let span = times_ns[times_ns.len() - 1] - times_ns[0];
        if span.is_finite() && span > 0.0 {
            let dt_ns = span / (times_ns.len() - 1) as f64;
            if dt_ns > 0.0 {
                eff_fs = 1.0e9 / dt_ns;
            }
        }
    }
    let t0_ns = times_ns.first().copied().unwrap_or(0.0);

    let mut out = Vec::with_capacity(channels.len());
    for (idx, samples_v) in channels.into_iter().enumerate() {
        out.push(WaveformRecord {
            event_id: idx as u64,
            t_ns: t0_ns,
            ch: idx as u16,
            f_s_hz: eff_fs,
            samples_v,
            label: None,
            source_format: "red_pitaya_csv".to_string(),
        });
    }
    Ok(out)
}

/// Configuration for decoding Red Pitaya STEMlab raw `i16` LE DMA/AXI binary buffers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RedPitayaBinaryConfig {
    /// Base ADC sampling rate in Hz (default 125 MSPS).
    pub f_s_hz: f64,
    /// Decimation factor (>= 1).
    pub decimation: u32,
    /// ADC bit depth (default 14 for STEMlab 125-14; signed range `[-2^(N-1), 2^(N-1)-1]`).
    pub n_bits: u32,
    /// Bipolar peak-to-peak full-scale range in volts (2.0 for ±1 V LV jumper, 40.0 for ±20 V HV jumper).
    pub fsr_v: f64,
    /// Number of interleaved channels (1 or 2; default 1).
    pub n_channels: usize,
    /// Samples per channel per waveform record (default 1024; 0 = single record covering whole buffer).
    pub record_len: usize,
    /// Invert voltage polarity.
    pub invert_polarity: bool,
}

impl Default for RedPitayaBinaryConfig {
    fn default() -> Self {
        Self {
            f_s_hz: 125.0e6,
            decimation: 1,
            n_bits: 14,
            fsr_v: 2.0,
            n_channels: 1,
            record_len: 1024,
            invert_polarity: false,
        }
    }
}

impl RedPitayaBinaryConfig {
    /// Validate configuration bounds.
    pub fn validate(&self) -> Result<()> {
        if !(self.f_s_hz.is_finite() && self.f_s_hz > 0.0 && self.f_s_hz <= 20.0e9) {
            return Err(DqError(format!(
                "red_pitaya_bin f_s_hz {} must be in (0, 20e9]",
                self.f_s_hz
            )));
        }
        if self.decimation == 0 {
            return Err(DqError("red_pitaya_bin decimation must be >= 1".into()));
        }
        if !(8..=16).contains(&self.n_bits) {
            return Err(DqError(format!(
                "red_pitaya_bin n_bits {} must be in [8, 16]",
                self.n_bits
            )));
        }
        if !(self.fsr_v.is_finite() && self.fsr_v > 0.0 && self.fsr_v <= 100.0) {
            return Err(DqError(format!(
                "red_pitaya_bin fsr_v {} must be in (0, 100]",
                self.fsr_v
            )));
        }
        if !(1..=2).contains(&self.n_channels) {
            return Err(DqError(format!(
                "red_pitaya_bin n_channels {} must be 1 or 2",
                self.n_channels
            )));
        }
        if self.record_len > MAX_WAVEFORM_SAMPLES {
            return Err(DqError(format!(
                "red_pitaya_bin record_len {} exceeds {MAX_WAVEFORM_SAMPLES}",
                self.record_len
            )));
        }
        Ok(())
    }

    fn v_per_code(&self) -> f64 {
        self.fsr_v / (1u32 << self.n_bits) as f64
    }
}

/// Parse a Red Pitaya raw `i16` little-endian ADC buffer into [`WaveformRecord`]s.
pub fn parse_red_pitaya_binary(
    bytes: &[u8],
    cfg: &RedPitayaBinaryConfig,
) -> Result<Vec<WaveformRecord>> {
    cfg.validate()?;
    let frame_bytes = 2 * cfg.n_channels;
    if bytes.is_empty() || !bytes.len().is_multiple_of(frame_bytes) {
        return Err(DqError(format!(
            "Red Pitaya binary length {} must be a positive multiple of {frame_bytes} bytes",
            bytes.len()
        )));
    }
    let total_frames = bytes.len() / frame_bytes;
    let rec_len = if cfg.record_len == 0 {
        total_frames
    } else {
        cfg.record_len
    };
    if !(2..=MAX_WAVEFORM_SAMPLES).contains(&rec_len) {
        return Err(DqError(format!(
            "Red Pitaya binary record_len {rec_len} must be in [2, {MAX_WAVEFORM_SAMPLES}]"
        )));
    }
    if !total_frames.is_multiple_of(rec_len) {
        return Err(DqError(format!(
            "Red Pitaya binary frame count {total_frames} is not a multiple of record_len {rec_len}"
        )));
    }

    let eff_fs = cfg.f_s_hz / cfg.decimation as f64;
    let dt_ns = 1.0e9 / eff_fs;
    let v_per_code = cfg.v_per_code();
    let sign = if cfg.invert_polarity { -1.0 } else { 1.0 };
    let n_records = total_frames / rec_len;
    let mut out = Vec::with_capacity(n_records * cfg.n_channels);

    for rec_idx in 0..n_records {
        let mut ch_bufs: Vec<Vec<f64>> = (0..cfg.n_channels)
            .map(|_| Vec::with_capacity(rec_len))
            .collect();
        for s in 0..rec_len {
            let frame_off = (rec_idx * rec_len + s) * frame_bytes;
            for (c, buf) in ch_bufs.iter_mut().enumerate() {
                let p = frame_off + c * 2;
                let code = i16::from_le_bytes([bytes[p], bytes[p + 1]]);
                buf.push(sign * code as f64 * v_per_code);
            }
        }
        let t_ns = (rec_idx * rec_len) as f64 * dt_ns;
        for (c, samples_v) in ch_bufs.into_iter().enumerate() {
            if out.len() >= MAX_PARSED_EVENTS {
                return Err(DqError(format!(
                    "Red Pitaya binary exceeds max event limit ({MAX_PARSED_EVENTS})"
                )));
            }
            out.push(WaveformRecord {
                event_id: rec_idx as u64,
                t_ns,
                ch: c as u16,
                f_s_hz: eff_fs,
                samples_v,
                label: None,
                source_format: "red_pitaya_binary".to_string(),
            });
        }
    }

    Ok(out)
}

/// Encode single-channel or dual-channel equal-length voltage slices into a Red Pitaya
/// raw `i16` LE ADC binary buffer.
pub fn encode_red_pitaya_binary(
    channels_v: &[&[f64]],
    cfg: &RedPitayaBinaryConfig,
) -> Result<Vec<u8>> {
    cfg.validate()?;
    if channels_v.len() != cfg.n_channels {
        return Err(DqError(format!(
            "Red Pitaya encode: expected {} channel slices, got {}",
            cfg.n_channels,
            channels_v.len()
        )));
    }
    let n = channels_v[0].len();
    if n < 2 || channels_v.iter().any(|s| s.len() != n) {
        return Err(DqError(
            "Red Pitaya encode: all channel slices must have equal length >= 2".into(),
        ));
    }
    let v_per_code = cfg.v_per_code();
    let half_max = (1i32 << (cfg.n_bits - 1)) - 1;
    let half_min = -(1i32 << (cfg.n_bits - 1));
    let sign = if cfg.invert_polarity { -1.0 } else { 1.0 };

    let mut out = Vec::with_capacity(n * cfg.n_channels * 2);
    for i in 0..n {
        for ch_slice in channels_v {
            let v = ch_slice[i];
            let v_safe = if v.is_finite() { sign * v } else { 0.0 };
            let code = (v_safe / v_per_code)
                .round()
                .clamp(half_min as f64, half_max as f64) as i16;
            out.extend_from_slice(&code.to_le_bytes());
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 5. DATA.2 Labeled Waveform CSV (Zenodo 7754573 & 14305929)
// ---------------------------------------------------------------------------

/// Parse a DATA.2 labeled waveform CSV (`label,pulse_idx,s0,s1,...`) such as
/// `liu_7754573_subset.csv` (EJ299-33, 280 samples @ 1 GSPS) or
/// `wang_ne213a_14305929_subset.csv` (NE213A, 1001 samples @ 1 GSPS).
pub fn parse_data2_waveform_csv(
    text: &str,
    f_s_hz: f64,
    event_spacing_ns: f64,
) -> Result<Vec<WaveformRecord>> {
    if !(f_s_hz.is_finite() && f_s_hz > 0.0) {
        return Err(DqError(format!(
            "data2 f_s_hz must be finite and > 0, got {f_s_hz}"
        )));
    }
    if !(event_spacing_ns.is_finite() && event_spacing_ns >= 0.0) {
        return Err(DqError(format!(
            "data2 event_spacing_ns must be finite and >= 0, got {event_spacing_ns}"
        )));
    }
    let mut out = Vec::new();
    let mut header_skipped = false;

    for (line_no, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split(',');
        let first = parts.next().unwrap_or("").trim();
        if !header_skipped && first.eq_ignore_ascii_case("label") {
            header_skipped = true;
            continue;
        }
        header_skipped = true;
        let pulse_idx_str = parts.next().ok_or_else(|| {
            DqError(format!(
                "DATA.2 CSV line {}: missing pulse_idx column",
                line_no + 1
            ))
        })?;
        let pulse_idx = pulse_idx_str.trim().parse::<u64>().map_err(|_| {
            DqError(format!(
                "DATA.2 CSV line {}: invalid pulse_idx '{pulse_idx_str}'",
                line_no + 1
            ))
        })?;

        let mut samples_v = Vec::new();
        for tok in parts {
            let s = tok.trim();
            if s.is_empty() {
                continue;
            }
            let v = s.parse::<f64>().map_err(|_| {
                DqError(format!(
                    "DATA.2 CSV line {}: invalid sample '{s}'",
                    line_no + 1
                ))
            })?;
            if !v.is_finite() {
                return Err(DqError(format!(
                    "DATA.2 CSV line {}: non-finite sample",
                    line_no + 1
                )));
            }
            if samples_v.len() >= MAX_WAVEFORM_SAMPLES {
                return Err(DqError(format!(
                    "DATA.2 CSV line {}: exceeds {MAX_WAVEFORM_SAMPLES} samples",
                    line_no + 1
                )));
            }
            samples_v.push(v);
        }
        if samples_v.len() < 4 {
            return Err(DqError(format!(
                "DATA.2 CSV line {}: waveform must have >= 4 samples",
                line_no + 1
            )));
        }
        if out.len() >= MAX_PARSED_EVENTS {
            return Err(DqError(format!(
                "DATA.2 CSV exceeds max event limit ({MAX_PARSED_EVENTS})"
            )));
        }
        let t_ns = out.len() as f64 * event_spacing_ns;
        out.push(WaveformRecord {
            event_id: pulse_idx,
            t_ns,
            ch: 0,
            f_s_hz,
            samples_v,
            label: Some(first.to_ascii_lowercase()),
            source_format: "data2_csv".to_string(),
        });
    }
    if out.is_empty() {
        return Err(DqError("DATA.2 CSV contained no waveform rows".into()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 6. Waveform → Standard List-Mode Extraction
// ---------------------------------------------------------------------------

/// Charge-comparison and timing extraction settings converting raw digitizer
/// [`WaveformRecord`]s into standard [`ListModeEvent`]s.
///
/// Integration windows are anchored to the pulse peak sample `p`:
/// - `m0 = p.saturating_sub(pre_peak_samples)`
/// - `m1 = (p + short_gate_samples).min(len - 1)`
/// - `m2 = (p + long_gate_samples + 1).min(len)`
/// - `q_short = trapz(|v|)` over `[m0..=m1]`
/// - `q_long  = trapz(|v|)` over `[m0..m2]`
///
/// By additivity of trapezoidal integration, `q_long - q_short` equals
/// `trapz(|v|)` over `[m1..m2]`, matching `df_neutron::psd::charge_comparison_window`
/// to floating-point precision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaveformExtractConfig {
    /// Leading pre-trigger samples averaged for DC baseline subtraction (`0` disables).
    pub baseline_samples: usize,
    /// Automatically invert waveforms whose negative peak exceeds their positive peak.
    pub auto_invert_negative: bool,
    /// Samples before the waveform peak included in both `q_short` and `q_long`.
    pub pre_peak_samples: usize,
    /// Samples after the waveform peak where `q_short` ends (and the PSD tail begins).
    pub short_gate_samples: usize,
    /// Samples after the waveform peak where `q_long` ends (`> short_gate_samples`).
    pub long_gate_samples: usize,
    /// Scale factor applied to both `q_short` and `q_long` (default `1.0`).
    pub charge_scale: f64,
    /// Refine event timestamp `t_ns` by adding the dCFD crossing offset inside the record.
    pub refine_time_dcfd: bool,
    /// dCFD constant fraction in `(0, 1)` when `refine_time_dcfd` is true.
    pub dcfd_fraction: f64,
}

impl Default for WaveformExtractConfig {
    fn default() -> Self {
        Self {
            baseline_samples: 40,
            auto_invert_negative: true,
            pre_peak_samples: 10,
            short_gate_samples: 27,
            long_gate_samples: 90,
            charge_scale: 1.0,
            refine_time_dcfd: true,
            dcfd_fraction: 0.4,
        }
    }
}

impl WaveformExtractConfig {
    /// Validate extraction parameters.
    pub fn validate(&self) -> Result<()> {
        if self.long_gate_samples <= self.short_gate_samples {
            return Err(DqError(format!(
                "long_gate_samples ({}) must exceed short_gate_samples ({})",
                self.long_gate_samples, self.short_gate_samples
            )));
        }
        if !(self.charge_scale.is_finite() && self.charge_scale > 0.0) {
            return Err(DqError(format!(
                "charge_scale {} must be finite and > 0",
                self.charge_scale
            )));
        }
        if self.refine_time_dcfd
            && !(self.dcfd_fraction.is_finite()
                && self.dcfd_fraction > 0.0
                && self.dcfd_fraction < 1.0)
        {
            return Err(DqError(format!(
                "dcfd_fraction {} must be in (0, 1)",
                self.dcfd_fraction
            )));
        }
        Ok(())
    }
}

/// Trapezoidal integral (`dt = 1`) of `|v|` — identical to `df_neutron::psd::trapz_abs`.
fn trapz_abs(v: &[f64]) -> f64 {
    if v.len() < 2 {
        return 0.0;
    }
    v.windows(2).map(|w| (w[0].abs() + w[1].abs()) * 0.5).sum()
}

/// Extract a standard [`ListModeEvent`] from a raw [`WaveformRecord`].
pub fn extract_list_mode_event(
    rec: &WaveformRecord,
    cfg: &WaveformExtractConfig,
) -> Result<ListModeEvent> {
    cfg.validate()?;
    if rec.samples_v.len() < 4 {
        return Err(DqError(format!(
            "event {}: waveform too short ({} samples, need >= 4)",
            rec.event_id,
            rec.samples_v.len()
        )));
    }
    if !rec.t_ns.is_finite() || !(rec.f_s_hz.is_finite() && rec.f_s_hz > 0.0) {
        return Err(DqError(format!(
            "event {}: non-finite t_ns or invalid f_s_hz",
            rec.event_id
        )));
    }
    if rec.samples_v.iter().any(|v| !v.is_finite()) {
        return Err(DqError(format!(
            "event {}: waveform contains non-finite samples",
            rec.event_id
        )));
    }

    // 1. Baseline subtraction over pre-trigger samples.
    let mut wf = if cfg.baseline_samples > 0 {
        let k = cfg.baseline_samples.min(rec.samples_v.len());
        let base = rec.samples_v[..k].iter().sum::<f64>() / k as f64;
        rec.samples_v
            .iter()
            .map(|&v| v - base)
            .collect::<Vec<f64>>()
    } else {
        rec.samples_v.clone()
    };

    // 2. Optional automatic polarity inversion for negative-going pulses.
    if cfg.auto_invert_negative {
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for &v in &wf {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        if min_v < 0.0 && min_v.abs() > max_v.abs() {
            for v in &mut wf {
                *v = -*v;
            }
        }
    }

    // 3. Peak search.
    let mut peak_idx = 0usize;
    let mut peak_val = f64::NEG_INFINITY;
    for (i, &v) in wf.iter().enumerate() {
        if v > peak_val {
            peak_val = v;
            peak_idx = i;
        }
    }

    // 4. Peak-anchored short/long charge integration.
    let m0 = peak_idx.saturating_sub(cfg.pre_peak_samples);
    let m1 = (peak_idx + cfg.short_gate_samples).min(wf.len() - 1);
    let m2 = (peak_idx + cfg.long_gate_samples + 1).min(wf.len());
    if m2 <= m0 + 1 || m2 <= m1 + 1 {
        return Err(DqError(format!(
            "event {}: integration window [{m0}..{m2}] (short_end={m1}) out of bounds for {} samples (peak={peak_idx})",
            rec.event_id,
            wf.len()
        )));
    }
    let q_long = trapz_abs(&wf[m0..m2]) * cfg.charge_scale;
    let q_short = trapz_abs(&wf[m0..=m1]) * cfg.charge_scale;

    // 5. Optional dCFD sub-sample timestamp refinement.
    let mut t_ns = rec.t_ns;
    if cfg.refine_time_dcfd && peak_val > 0.0 {
        let dcfg = DcfdConfig {
            fraction: cfg.dcfd_fraction,
            threshold: (peak_val * 0.2).max(1e-12),
        };
        if let Some(first_sample) = dcfd_triggers(&wf, &dcfg)
            .ok()
            .and_then(|trigs| trigs.first().copied())
            .filter(|t| t.is_finite())
        {
            t_ns += first_sample * (1.0e9 / rec.f_s_hz);
        }
    }

    let ev = ListModeEvent {
        event_id: rec.event_id,
        t_ns,
        q_short,
        q_long,
        ch: rec.ch,
    };
    ev.validate()?;
    Ok(ev)
}

/// Extract a batch of [`ListModeEvent`]s from [`WaveformRecord`]s.
pub fn extract_list_mode_batch(
    records: &[WaveformRecord],
    cfg: &WaveformExtractConfig,
) -> Result<Vec<ListModeEvent>> {
    cfg.validate()?;
    let mut out = Vec::with_capacity(records.len());
    for rec in records {
        out.push(extract_list_mode_event(rec, cfg)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 7. Bounded Streaming Ingestion Buffer (`EventStreamBuffer`)
// ---------------------------------------------------------------------------

/// Policy applied when [`EventStreamBuffer`] reaches capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverflowPolicy {
    /// Ring-buffer behavior: evict the oldest buffered event to admit the newest.
    DropOldest,
    /// Backpressure behavior: reject incoming events while the buffer is full.
    RejectNew,
}

/// Per-batch ingestion summary returned by [`EventStreamBuffer::push_batch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamBatchStats {
    pub accepted: usize,
    pub dropped_overflow: usize,
    pub rejected_invalid: usize,
}

/// Snapshot of live [`EventStreamBuffer`] metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamBufferStats {
    pub capacity: usize,
    pub buffered: usize,
    pub policy: OverflowPolicy,
    pub total_ingested: u64,
    pub total_dropped: u64,
    pub total_invalid: u64,
    pub total_flushed: u64,
    pub t_min_ns: Option<f64>,
    pub t_max_ns: Option<f64>,
    pub estimated_rate_hz: f64,
    pub per_channel_counts: BTreeMap<u16, u64>,
}

/// Bounded streaming ring buffer for laboratory list-mode events.
#[derive(Debug, Clone)]
pub struct EventStreamBuffer {
    capacity: usize,
    policy: OverflowPolicy,
    queue: VecDeque<ListModeEvent>,
    total_ingested: u64,
    total_dropped: u64,
    total_invalid: u64,
    total_flushed: u64,
    per_channel_counts: BTreeMap<u16, u64>,
}

impl EventStreamBuffer {
    /// Create a new bounded stream buffer (`1..=MAX_STREAM_CAPACITY`).
    pub fn new(capacity: usize, policy: OverflowPolicy) -> Result<Self> {
        if capacity == 0 || capacity > MAX_STREAM_CAPACITY {
            return Err(DqError(format!(
                "stream buffer capacity {capacity} must be in [1, {MAX_STREAM_CAPACITY}]"
            )));
        }
        Ok(Self {
            capacity,
            policy,
            queue: VecDeque::with_capacity(capacity.min(4096)),
            total_ingested: 0,
            total_dropped: 0,
            total_invalid: 0,
            total_flushed: 0,
            per_channel_counts: BTreeMap::new(),
        })
    }

    /// Buffer capacity.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of events currently buffered.
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// True if no events are currently buffered.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Total events dropped due to buffer capacity overflow (`O(1)`).
    pub fn total_dropped(&self) -> u64 {
        self.total_dropped
    }

    /// Push one list-mode event. Validates the event first; returns `Ok(true)` if
    /// admitted, `Ok(false)` if rejected due to [`OverflowPolicy::RejectNew`],
    /// or `Err` if the event is invalid (counting it under `total_invalid`).
    pub fn push(&mut self, event: ListModeEvent) -> Result<bool> {
        if let Err(e) = event.validate() {
            self.total_invalid = self.total_invalid.saturating_add(1);
            return Err(e);
        }
        if self.queue.len() >= self.capacity {
            match self.policy {
                OverflowPolicy::DropOldest => {
                    self.queue.pop_front();
                    self.total_dropped = self.total_dropped.saturating_add(1);
                }
                OverflowPolicy::RejectNew => {
                    self.total_dropped = self.total_dropped.saturating_add(1);
                    return Ok(false);
                }
            }
        }
        self.queue.push_back(event);
        self.total_ingested = self.total_ingested.saturating_add(1);
        *self.per_channel_counts.entry(event.ch).or_default() += 1;
        Ok(true)
    }

    /// Push a batch of list-mode events, skipping invalid entries instead of
    /// aborting the whole stream chunk.
    pub fn push_batch<I>(&mut self, events: I) -> StreamBatchStats
    where
        I: IntoIterator<Item = ListModeEvent>,
    {
        let mut stats = StreamBatchStats {
            accepted: 0,
            dropped_overflow: 0,
            rejected_invalid: 0,
        };
        for ev in events {
            let dropped_before = self.total_dropped;
            match self.push(ev) {
                Ok(true) => {
                    stats.accepted += 1;
                    if self.total_dropped > dropped_before {
                        stats.dropped_overflow += 1;
                    }
                }
                Ok(false) => stats.dropped_overflow += 1,
                Err(_) => stats.rejected_invalid += 1,
            }
        }
        stats
    }

    /// Extract list-mode events from raw waveforms and push them into the stream.
    pub fn push_waveforms(
        &mut self,
        waveforms: &[WaveformRecord],
        cfg: &WaveformExtractConfig,
    ) -> Result<StreamBatchStats> {
        cfg.validate()?;
        let mut stats = StreamBatchStats {
            accepted: 0,
            dropped_overflow: 0,
            rejected_invalid: 0,
        };
        for wf in waveforms {
            match extract_list_mode_event(wf, cfg) {
                Ok(ev) => {
                    let dropped_before = self.total_dropped;
                    match self.push(ev) {
                        Ok(true) => {
                            stats.accepted += 1;
                            if self.total_dropped > dropped_before {
                                stats.dropped_overflow += 1;
                            }
                        }
                        Ok(false) => stats.dropped_overflow += 1,
                        Err(_) => stats.rejected_invalid += 1,
                    }
                }
                Err(_) => {
                    self.total_invalid = self.total_invalid.saturating_add(1);
                    stats.rejected_invalid += 1;
                }
            }
        }
        Ok(stats)
    }

    /// Non-destructive copy of currently buffered events; when `sort_by_time` is
    /// true, events are sorted ascending by `(t_ns, event_id)` (useful for
    /// multi-channel digitizers emitting out-of-order channel packets).
    pub fn snapshot(&self, sort_by_time: bool) -> Vec<ListModeEvent> {
        let mut out: Vec<ListModeEvent> = self.queue.iter().copied().collect();
        if sort_by_time {
            out.sort_by(|a, b| a.t_ns.total_cmp(&b.t_ns).then(a.event_id.cmp(&b.event_id)));
        }
        out
    }

    /// Non-destructive copy of buffered events belonging to channel `ch`.
    pub fn snapshot_channel(&self, ch: u16, sort_by_time: bool) -> Vec<ListModeEvent> {
        let mut out: Vec<ListModeEvent> =
            self.queue.iter().copied().filter(|e| e.ch == ch).collect();
        if sort_by_time {
            out.sort_by(|a, b| a.t_ns.total_cmp(&b.t_ns).then(a.event_id.cmp(&b.event_id)));
        }
        out
    }

    /// Drain up to `max_events` from the front of the buffer (`0` drains all).
    pub fn drain(&mut self, max_events: usize, sort_by_time: bool) -> Vec<ListModeEvent> {
        let take = if max_events == 0 {
            self.queue.len()
        } else {
            max_events.min(self.queue.len())
        };
        let mut out = Vec::with_capacity(take);
        for _ in 0..take {
            if let Some(ev) = self.queue.pop_front() {
                out.push(ev);
            }
        }
        self.total_flushed = self.total_flushed.saturating_add(out.len() as u64);
        if sort_by_time {
            out.sort_by(|a, b| a.t_ns.total_cmp(&b.t_ns).then(a.event_id.cmp(&b.event_id)));
        }
        out
    }

    /// Clear all buffered events (preserving lifetime counters).
    pub fn clear(&mut self) {
        self.total_flushed = self.total_flushed.saturating_add(self.queue.len() as u64);
        self.queue.clear();
    }

    /// Compute live buffer statistics including timestamp span and estimated rate.
    pub fn stats(&self) -> StreamBufferStats {
        let mut t_min = f64::INFINITY;
        let mut t_max = f64::NEG_INFINITY;
        for ev in &self.queue {
            if ev.t_ns.is_finite() {
                t_min = t_min.min(ev.t_ns);
                t_max = t_max.max(ev.t_ns);
            }
        }
        let (t_min_ns, t_max_ns, estimated_rate_hz) = if self.queue.is_empty() || !t_min.is_finite()
        {
            (None, None, 0.0)
        } else {
            let span_s = (t_max - t_min) * 1.0e-9;
            let rate = if self.queue.len() >= 2 && span_s > 0.0 {
                (self.queue.len() - 1) as f64 / span_s
            } else {
                0.0
            };
            (Some(t_min), Some(t_max), rate)
        };
        StreamBufferStats {
            capacity: self.capacity,
            buffered: self.queue.len(),
            policy: self.policy,
            total_ingested: self.total_ingested,
            total_dropped: self.total_dropped,
            total_invalid: self.total_invalid,
            total_flushed: self.total_flushed,
            t_min_ns,
            t_max_ns,
            estimated_rate_hz,
            per_channel_counts: self.per_channel_counts.clone(),
        }
    }
}
