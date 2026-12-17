//! Laboratory List-Mode & Digitizer Hardware Bridge API (`df-server`, HW.1).
//!
//! Connects `df-daq::bridge` (CAEN / DRS4 / Red Pitaya / DATA.2 / standard list-mode
//! importers + bounded `EventStreamBuffer`) directly to:
//! - `df-neutron::psd` (`separation_fom`, `baseline_subtract`, `charge_comparison_window`,
//!   `cfd_zero_crossing_time`), and
//! - `df-spectro` (Savitzky-Golay/Mariscotti `find_peaks`, `estimate_fwhm`, quadratic
//!   `fit_energy_calibration`, Bayesian `identify` + `false_alarm`, and Currie `currie_lc`,
//!   `currie_ld`, `currie_mda`).
//!
//! Routes (registered in `df_server::workbench_route`, served by both `df-server` and
//! `df-studio serve`):
//! - `POST /api/daq/bridge/ingest`
//! - `POST /api/daq/bridge/pipeline`
//! - `GET  /api/daq/bridge/stream`
//! - `POST /api/daq/bridge/stream/clear`
//!
//! All public entry points are panic-free: invalid JSON returns `400`, validation
//! errors return `422`, and hard ceilings prevent unbounded memory or CPU use.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use df_daq::bridge::{
    parse_caen_csv, parse_caen_wavedump_binary, parse_data2_waveform_csv, parse_drs4_binary,
    parse_list_mode_binary, parse_list_mode_csv, parse_red_pitaya_binary, parse_red_pitaya_csv,
    CaenBinaryConfig, DigitizerFormat, Drs4BinaryConfig, EventStreamBuffer, ListModeEvent,
    OverflowPolicy, RedPitayaBinaryConfig, RedPitayaCsvConfig, StreamBatchStats,
    WaveformExtractConfig, WaveformRecord,
};
use df_neutron::psd as npsd;
use df_spectro::calibrate::{energy_from_channel, fit_energy_calibration};
use df_spectro::library::{false_alarm, identify, IdentifyOptions, ObservedPeak};
use df_spectro::mda::{currie_lc, currie_ld, currie_mda, MdaLineInput};
use df_spectro::smooth::{apply_filter, estimate_fwhm, find_peaks, savgol_coeffs};
use serde::Deserialize;
use serde_json::{json, Value};

/// Maximum number of concurrent named stream buffers kept in server memory.
pub const MAX_STREAMS: usize = 16;
/// Maximum capacity allowed for a server-managed stream buffer.
pub const MAX_SERVER_STREAM_CAPACITY: usize = 100_000;
/// Maximum events accepted in a single JSON request.
pub const MAX_REQUEST_EVENTS: usize = 100_000;
/// Maximum preview rows returned in `list_mode_preview`.
pub const MAX_PREVIEW_EVENTS: usize = 64;
/// Maximum 2D PSD histogram bins per axis.
pub const MAX_PSD_BINS: usize = 128;
/// Maximum 1D spectroscopy histogram bins.
pub const MAX_SPECTRO_BINS: usize = 4_096;

#[derive(Debug, Clone)]
struct StreamSlot {
    buffer: EventStreamBuffer,
    /// Optional ground-truth labels aligned to buffered events when coming from labeled sources.
    labels: VecDeque<Option<String>>,
}

static STREAM_REGISTRY: OnceLock<Mutex<BTreeMap<String, StreamSlot>>> = OnceLock::new();

fn registry() -> &'static Mutex<BTreeMap<String, StreamSlot>> {
    STREAM_REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn validate_stream_id(id: &str) -> Result<String, String> {
    let s = id.trim();
    if s.is_empty() || s.len() > 64 {
        return Err("stream_id must be 1..=64 characters".to_string());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("stream_id may only contain ASCII letters, digits, '_' and '-'".to_string());
    }
    Ok(s.to_string())
}

fn parse_overflow_policy(raw: &str) -> Result<OverflowPolicy, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "drop_oldest" | "ring" => Ok(OverflowPolicy::DropOldest),
        "reject_new" | "backpressure" => Ok(OverflowPolicy::RejectNew),
        other => Err(format!(
            "unknown overflow_policy '{other}' (expected drop_oldest or reject_new)"
        )),
    }
}

/// Calibration pair `(x_q_or_ch, energy_kev)` for quadratic `df-spectro` energy calibration.
#[derive(Debug, Clone, Deserialize)]
pub struct CalibrationPointDto {
    pub x: f64,
    pub energy_kev: f64,
}

/// Shared options controlling the downstream `df-neutron` (PSD) and `df-spectro` stages.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PipelineOptions {
    /// Optional manual PSD ratio threshold (`Q_tail / Q_total`). When `None` and no
    /// ground-truth labels are present, an automatic Otsu bimodal threshold is computed.
    pub psd_threshold: Option<f64>,
    /// Energy-axis bins in the 2D PSD density histogram (`4..=128`).
    pub psd_e_bins: usize,
    /// Ratio-axis bins in the 2D PSD density histogram (`4..=128`).
    pub psd_ratio_bins: usize,
    /// Particle gate applied before `df-spectro`: `"all"` | `"gamma"` | `"neutron"`.
    pub spectro_gate: String,
    /// Number of energy bins in the `df-spectro` MCA histogram (`16..=4096`).
    pub spectro_bins: usize,
    /// Linear energy scale `E_kev = energy_scale_kev * q_long + energy_offset_kev`
    /// (used when `calibration_points` has fewer than 3 entries).
    pub energy_scale_kev: f64,
    /// Linear energy offset in keV.
    pub energy_offset_kev: f64,
    /// Optional quadratic calibration points (`>= 3` distinct points fit via `df_spectro::fit_energy_calibration`).
    pub calibration_points: Vec<CalibrationPointDto>,
    /// Optional explicit lower energy bound (keV) for the spectroscopy histogram.
    pub energy_min_kev: Option<f64>,
    /// Optional explicit upper energy bound (keV) for the spectroscopy histogram.
    pub energy_max_kev: Option<f64>,
    /// Savitzky-Golay half-window for `df_spectro::find_peaks` (`1..=32`).
    pub savgol_half: usize,
    /// Minimum peak separation in bins (`1..=256`).
    pub min_peak_separation: usize,
    /// Minimum peak prominence in counts (`>= 0`).
    pub min_peak_prominence: f64,
    /// Bayesian isotope identification energy tolerance in keV (`> 0`).
    pub id_energy_tol_kev: f64,
    /// Bayesian missed-strong-line log penalty (`>= 0`).
    pub id_missed_penalty: f64,
    /// False-alarm posterior threshold in `(0, 1]` (default `0.5`).
    pub false_alarm_threshold: f64,
    /// Optional detector efficiency for Currie MDA (`> 0` enables MDA Bq calculation).
    pub mda_efficiency: Option<f64>,
    /// Optional measurement live time in seconds for Currie MDA.
    pub mda_live_time_s: Option<f64>,
    /// Optional gamma branching ratio (`0 < Y <= 1`) for Currie MDA.
    pub mda_branching_ratio: Option<f64>,
}

impl Default for PipelineOptions {
    fn default() -> Self {
        Self {
            psd_threshold: None,
            psd_e_bins: 32,
            psd_ratio_bins: 32,
            spectro_gate: "all".to_string(),
            spectro_bins: 256,
            energy_scale_kev: 1.0,
            energy_offset_kev: 0.0,
            calibration_points: Vec::new(),
            energy_min_kev: None,
            energy_max_kev: None,
            savgol_half: 3,
            min_peak_separation: 6,
            min_peak_prominence: 5.0,
            id_energy_tol_kev: 15.0,
            id_missed_penalty: 2.0,
            false_alarm_threshold: 0.5,
            mda_efficiency: None,
            mda_live_time_s: None,
            mda_branching_ratio: None,
        }
    }
}

impl PipelineOptions {
    /// Validate all downstream pipeline options without panicking.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(th) = self.psd_threshold {
            if !(th.is_finite() && (0.0..=1.0).contains(&th)) {
                return Err(format!("psd_threshold must be in [0, 1], got {th}"));
            }
        }
        if !(4..=MAX_PSD_BINS).contains(&self.psd_e_bins) {
            return Err(format!(
                "psd_e_bins must be in 4..={MAX_PSD_BINS}, got {}",
                self.psd_e_bins
            ));
        }
        if !(4..=MAX_PSD_BINS).contains(&self.psd_ratio_bins) {
            return Err(format!(
                "psd_ratio_bins must be in 4..={MAX_PSD_BINS}, got {}",
                self.psd_ratio_bins
            ));
        }
        if !matches!(self.spectro_gate.as_str(), "all" | "gamma" | "neutron") {
            return Err(format!(
                "spectro_gate '{}' must be one of: all, gamma, neutron",
                self.spectro_gate
            ));
        }
        if !(16..=MAX_SPECTRO_BINS).contains(&self.spectro_bins) {
            return Err(format!(
                "spectro_bins must be in 16..={MAX_SPECTRO_BINS}, got {}",
                self.spectro_bins
            ));
        }
        if !(self.energy_scale_kev.is_finite() && self.energy_scale_kev > 0.0) {
            return Err(format!(
                "energy_scale_kev must be finite and > 0, got {}",
                self.energy_scale_kev
            ));
        }
        if !self.energy_offset_kev.is_finite() {
            return Err(format!(
                "energy_offset_kev must be finite, got {}",
                self.energy_offset_kev
            ));
        }
        if !self.calibration_points.is_empty() && self.calibration_points.len() < 3 {
            return Err("calibration_points requires either 0 or >= 3 points".to_string());
        }
        for (i, pt) in self.calibration_points.iter().enumerate() {
            if !pt.x.is_finite() || !pt.energy_kev.is_finite() {
                return Err(format!(
                    "calibration_points[{i}] must contain finite values"
                ));
            }
        }
        if let Some(lo) = self.energy_min_kev {
            if !lo.is_finite() {
                return Err(format!("energy_min_kev must be finite, got {lo}"));
            }
        }
        if let Some(hi) = self.energy_max_kev {
            if !hi.is_finite() {
                return Err(format!("energy_max_kev must be finite, got {hi}"));
            }
        }
        if let (Some(lo), Some(hi)) = (self.energy_min_kev, self.energy_max_kev) {
            if hi <= lo {
                return Err(format!(
                    "energy_max_kev ({hi}) must be > energy_min_kev ({lo})"
                ));
            }
        }
        if !(1..=32).contains(&self.savgol_half) {
            return Err(format!(
                "savgol_half must be in 1..=32, got {}",
                self.savgol_half
            ));
        }
        if !(1..=256).contains(&self.min_peak_separation) {
            return Err(format!(
                "min_peak_separation must be in 1..=256, got {}",
                self.min_peak_separation
            ));
        }
        if !(self.min_peak_prominence.is_finite() && self.min_peak_prominence >= 0.0) {
            return Err(format!(
                "min_peak_prominence must be finite and >= 0, got {}",
                self.min_peak_prominence
            ));
        }
        if !(self.id_energy_tol_kev.is_finite() && self.id_energy_tol_kev > 0.0) {
            return Err(format!(
                "id_energy_tol_kev must be finite and > 0, got {}",
                self.id_energy_tol_kev
            ));
        }
        if !(self.id_missed_penalty.is_finite() && self.id_missed_penalty >= 0.0) {
            return Err(format!(
                "id_missed_penalty must be finite and >= 0, got {}",
                self.id_missed_penalty
            ));
        }
        if !(self.false_alarm_threshold.is_finite()
            && self.false_alarm_threshold > 0.0
            && self.false_alarm_threshold <= 1.0)
        {
            return Err(format!(
                "false_alarm_threshold must be in (0, 1], got {}",
                self.false_alarm_threshold
            ));
        }
        Ok(())
    }
}

/// Request body for `POST /api/daq/bridge/ingest`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BridgeIngestRequest {
    /// Named stream buffer identifier (default `"default"`).
    pub stream_id: String,
    /// Input format: `list_mode_csv` | `list_mode_binary` | `caen_csv` | `caen_binary` |
    /// `drs4_binary` | `red_pitaya_csv` | `red_pitaya_binary` | `data2_csv` | `json_events`.
    pub format: String,
    /// Text payload for CSV/ASCII formats.
    pub payload_text: Option<String>,
    /// Base64-encoded binary payload for binary formats.
    pub payload_base64: Option<String>,
    /// Direct JSON list-mode events (used when `format == "json_events"`).
    pub events: Vec<ListModeEvent>,
    /// Optional ground-truth labels aligned to `events`.
    pub labels: Vec<Option<String>>,
    /// Capacity of the server-side stream buffer (if newly created or reset).
    pub stream_capacity: usize,
    /// Overflow policy: `"drop_oldest"` (ring buffer) or `"reject_new"` (backpressure).
    pub overflow_policy: String,
    /// Whether to append ingested events into the named server stream buffer.
    pub persist_to_stream: bool,
    /// Clear the named stream buffer before ingesting this batch.
    pub reset_stream: bool,
    /// CAEN WaveDump / CoMPASS decoding configuration.
    pub caen: CaenBinaryConfig,
    /// PSI DRS4 Evaluation Board decoding configuration.
    pub drs4: Drs4BinaryConfig,
    /// Red Pitaya CSV decoding configuration.
    pub red_pitaya_csv: RedPitayaCsvConfig,
    /// Red Pitaya raw `i16` LE binary decoding configuration.
    pub red_pitaya_bin: RedPitayaBinaryConfig,
    /// DATA.2 CSV sampling rate in Hz (default `1e9`).
    pub data2_f_s_hz: f64,
    /// DATA.2 synthetic inter-event timestamp spacing in ns (default `500.0`).
    pub data2_spacing_ns: f64,
    /// Waveform → list-mode charge integration & dCFD extraction settings.
    pub extract: WaveformExtractConfig,
    /// Immediately run `df-neutron` PSD analysis on the ingested batch.
    pub run_psd: bool,
    /// Immediately run `df-spectro` spectroscopy analysis on the ingested batch.
    pub run_spectro: bool,
    /// Downstream PSD & spectroscopy options.
    pub pipeline: PipelineOptions,
}

impl Default for BridgeIngestRequest {
    fn default() -> Self {
        Self {
            stream_id: "default".to_string(),
            format: "list_mode_csv".to_string(),
            payload_text: None,
            payload_base64: None,
            events: Vec::new(),
            labels: Vec::new(),
            stream_capacity: 65_536,
            overflow_policy: "drop_oldest".to_string(),
            persist_to_stream: true,
            reset_stream: false,
            caen: CaenBinaryConfig::default(),
            drs4: Drs4BinaryConfig::default(),
            red_pitaya_csv: RedPitayaCsvConfig::default(),
            red_pitaya_bin: RedPitayaBinaryConfig::default(),
            data2_f_s_hz: 1.0e9,
            data2_spacing_ns: 500.0,
            extract: WaveformExtractConfig::default(),
            run_psd: true,
            run_spectro: true,
            pipeline: PipelineOptions::default(),
        }
    }
}

/// Request body for `POST /api/daq/bridge/pipeline`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BridgePipelineRequest {
    /// Named stream buffer to analyze (ignored when `events` is non-empty).
    pub stream_id: String,
    /// Optional inline list-mode events (overrides stream buffer when non-empty).
    pub events: Vec<ListModeEvent>,
    /// Optional ground-truth labels aligned to `events`.
    pub labels: Vec<Option<String>>,
    /// Optional channel filter (`Some(ch)` selects only events from `ch`).
    pub channel_filter: Option<u16>,
    /// Drain events from the stream buffer instead of taking a non-destructive snapshot.
    pub drain: bool,
    /// Sort events by `(t_ns, event_id)` before running the pipeline.
    pub sort_by_time: bool,
    /// Execute the `df-neutron` PSD stage.
    pub run_psd: bool,
    /// Execute the `df-spectro` spectroscopy stage.
    pub run_spectro: bool,
    /// Downstream PSD & spectroscopy options.
    pub options: PipelineOptions,
}

impl Default for BridgePipelineRequest {
    fn default() -> Self {
        Self {
            stream_id: "default".to_string(),
            events: Vec::new(),
            labels: Vec::new(),
            channel_filter: None,
            drain: false,
            sort_by_time: true,
            run_psd: true,
            run_spectro: true,
            options: PipelineOptions::default(),
        }
    }
}

/// Request body for `POST /api/daq/bridge/stream/clear`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BridgeClearRequest {
    pub stream_id: String,
}

impl Default for BridgeClearRequest {
    fn default() -> Self {
        Self {
            stream_id: "default".to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// Internal helpers: Otsu threshold, calibration guard, PSD & Spectro pipelines
// ---------------------------------------------------------------------------

fn mean_std(xs: &[f64]) -> (f64, f64) {
    if xs.is_empty() {
        return (0.0, 0.0);
    }
    let n = xs.len() as f64;
    let mu = xs.iter().sum::<f64>() / n;
    let var = xs.iter().map(|&v| (v - mu) * (v - mu)).sum::<f64>() / (n - 1.0).max(1.0);
    (mu, var.sqrt())
}

/// Automatic 1D Otsu bimodal threshold over finite PSD ratios in `[0, 1]`.
fn otsu_threshold(ratios: &[f64]) -> f64 {
    if ratios.len() < 4 {
        return 0.25;
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &r in ratios {
        if r.is_finite() {
            lo = lo.min(r);
            hi = hi.max(r);
        }
    }
    if !lo.is_finite() || !hi.is_finite() || (hi - lo) <= 1e-9 {
        return lo.clamp(0.0, 1.0);
    }
    const BINS: usize = 64;
    let mut hist = [0u64; BINS];
    let width = (hi - lo) / BINS as f64;
    let mut total = 0u64;
    for &r in ratios {
        if r.is_finite() {
            let idx = (((r - lo) / width).floor() as isize).clamp(0, (BINS - 1) as isize) as usize;
            hist[idx] += 1;
            total += 1;
        }
    }
    if total < 2 {
        return 0.5 * (lo + hi);
    }
    let total_f = total as f64;
    let mut sum_all = 0.0;
    for (i, &c) in hist.iter().enumerate() {
        sum_all += (i as f64 + 0.5) * c as f64;
    }
    let mut w_bg = 0.0;
    let mut sum_bg = 0.0;
    let mut best_var = -1.0;
    let mut best_bin = BINS / 2;
    for (i, &c) in hist.iter().enumerate().take(BINS - 1) {
        w_bg += c as f64;
        if w_bg <= 0.0 {
            continue;
        }
        let w_fg = total_f - w_bg;
        if w_fg <= 0.0 {
            break;
        }
        sum_bg += (i as f64 + 0.5) * c as f64;
        let m_bg = sum_bg / w_bg;
        let m_fg = (sum_all - sum_bg) / w_fg;
        let diff = m_bg - m_fg;
        let between = w_bg * w_fg * diff * diff;
        if between > best_var {
            best_var = between;
            best_bin = i + 1;
        }
    }
    lo + best_bin as f64 * width
}

/// 3x3 matrix determinant used to guard `df_spectro::fit_energy_calibration` against
/// singular Vandermonde systems (so invalid user inputs return 422 instead of panicking).
fn det3(m: &[[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// Safely fit quadratic energy calibration via `df_spectro::fit_energy_calibration`.
fn try_fit_quadratic_calibration(
    pts: &[CalibrationPointDto],
) -> Result<Option<df_spectro::EnergyCalibration>, String> {
    if pts.is_empty() {
        return Ok(None);
    }
    if pts.len() < 3 {
        return Err("quadratic energy calibration requires at least 3 points".to_string());
    }
    let mut xtx = [[0.0f64; 3]; 3];
    let mut xs = Vec::with_capacity(pts.len());
    let mut es = Vec::with_capacity(pts.len());
    for pt in pts {
        if !pt.x.is_finite() || !pt.energy_kev.is_finite() {
            return Err("calibration points must be finite".to_string());
        }
        let row = [pt.x * pt.x, pt.x, 1.0];
        for (xtx_row, &rv) in xtx.iter_mut().zip(row.iter()) {
            for (cell, &cv) in xtx_row.iter_mut().zip(row.iter()) {
                *cell += rv * cv;
            }
        }
        xs.push(pt.x);
        es.push(pt.energy_kev);
    }
    if det3(&xtx).abs() <= 1e-12 {
        return Err(
            "calibration_points normal matrix is singular (provide >= 3 distinct x values)"
                .to_string(),
        );
    }
    Ok(Some(fit_energy_calibration(&xs, &es)))
}

/// Classify events into neutron (`true`) / gamma (`false`) using ground-truth labels
/// when present, otherwise manual or Otsu PSD threshold.
fn classify_psd_events(
    events: &[ListModeEvent],
    labels: &[Option<String>],
    manual_threshold: Option<f64>,
) -> (Vec<bool>, f64, &'static str) {
    let ratios: Vec<f64> = events.iter().map(ListModeEvent::psd_ratio).collect();
    let has_labels = labels.len() == events.len()
        && labels
            .iter()
            .any(|l| matches!(l.as_deref(), Some("neutron") | Some("gamma")));
    if has_labels && manual_threshold.is_none() {
        let is_n: Vec<bool> = labels
            .iter()
            .map(|l| l.as_deref() == Some("neutron"))
            .collect();
        let mut n_vals = Vec::new();
        let mut g_vals = Vec::new();
        for (&r, &n) in ratios.iter().zip(is_n.iter()) {
            if n {
                n_vals.push(r);
            } else {
                g_vals.push(r);
            }
        }
        let (mn, _) = mean_std(&n_vals);
        let (mg, _) = mean_std(&g_vals);
        let mid = 0.5 * (mn + mg);
        return (is_n, mid, "labeled");
    }
    let (threshold, mode) = match manual_threshold {
        Some(th) => (th, "manual"),
        None => (otsu_threshold(&ratios), "auto_otsu"),
    };
    let is_n: Vec<bool> = ratios.iter().map(|&r| r >= threshold).collect();
    (is_n, threshold, mode)
}

/// Run the direct `df-neutron` PSD analysis pipeline on list-mode events (plus optional
/// raw waveform verification via `df_neutron::psd::charge_comparison_window` and
/// `cfd_zero_crossing_time`).
fn run_neutron_psd_stage(
    events: &[ListModeEvent],
    labels: &[Option<String>],
    waveforms: Option<&[WaveformRecord]>,
    extract_cfg: Option<&WaveformExtractConfig>,
    opts: &PipelineOptions,
) -> (Value, Vec<bool>) {
    let (is_neutron, threshold_used, threshold_mode) =
        classify_psd_events(events, labels, opts.psd_threshold);

    let mut n_ratios = Vec::new();
    let mut g_ratios = Vec::new();
    let mut e_lo = f64::INFINITY;
    let mut e_hi = f64::NEG_INFINITY;
    let mut r_hi = 0.0f64;

    for (ev, &is_n) in events.iter().zip(is_neutron.iter()) {
        let r = ev.psd_ratio();
        let e = ev.q_long;
        if e.is_finite() {
            e_lo = e_lo.min(e);
            e_hi = e_hi.max(e);
        }
        if r.is_finite() {
            r_hi = r_hi.max(r);
            if is_n {
                n_ratios.push(r);
            } else {
                g_ratios.push(r);
            }
        }
    }

    if !e_lo.is_finite() || !e_hi.is_finite() {
        e_lo = 0.0;
        e_hi = 1.0;
    } else if (e_hi - e_lo).abs() <= 1e-9 {
        e_hi = e_lo + 1.0;
    }
    let r_hi = r_hi.clamp(0.05, 1.0);
    let w = opts.psd_e_bins;
    let h = opts.psd_ratio_bins;
    let e_width = (e_hi - e_lo) / w as f64;
    let r_width = r_hi / h as f64;
    let mut n_grid = vec![0u64; w * h];
    let mut g_grid = vec![0u64; w * h];
    let mut proj_n = vec![0u64; h];
    let mut proj_g = vec![0u64; h];

    for (ev, &is_n) in events.iter().zip(is_neutron.iter()) {
        let e = ev.q_long;
        let r = ev.psd_ratio();
        if !e.is_finite() || !r.is_finite() {
            continue;
        }
        let ix = (((e - e_lo) / e_width).floor() as isize).clamp(0, (w - 1) as isize) as usize;
        let iy = ((r / r_width).floor() as isize).clamp(0, (h - 1) as isize) as usize;
        if is_n {
            n_grid[iy * w + ix] += 1;
            proj_n[iy] += 1;
        } else {
            g_grid[iy * w + ix] += 1;
            proj_g[iy] += 1;
        }
    }

    // Direct call into df-neutron::psd::separation_fom.
    let fom = npsd::separation_fom(&n_ratios, &g_ratios);
    let (n_mu, n_sd) = mean_std(&n_ratios);
    let (g_mu, g_sd) = mean_std(&g_ratios);
    const FWHM_K: f64 = 2.354_820_045_030_949_3;

    // Optional direct df-neutron waveform cross-check (charge_comparison_window + CFD zero-crossing).
    let waveform_crosscheck = match (waveforms, extract_cfg) {
        (Some(wfs), Some(ecfg)) if !wfs.is_empty() => {
            let mut cc_n = Vec::new();
            let mut cc_g = Vec::new();
            let mut zc_n = Vec::new();
            let mut zc_g = Vec::new();
            for (idx, wf) in wfs.iter().enumerate() {
                let mut sub = npsd::baseline_subtract(&wf.samples_v, ecfg.baseline_samples);
                if ecfg.auto_invert_negative {
                    let (mut mn, mut mx) = (f64::INFINITY, f64::NEG_INFINITY);
                    for &v in &sub {
                        mn = mn.min(v);
                        mx = mx.max(v);
                    }
                    if mn < 0.0 && mn.abs() > mx.abs() {
                        for v in &mut sub {
                            *v = -*v;
                        }
                    }
                }
                if let Some(load) = npsd::charge_comparison_window(
                    &sub,
                    ecfg.pre_peak_samples,
                    ecfg.short_gate_samples,
                    ecfg.long_gate_samples,
                ) {
                    let is_n = is_neutron.get(idx).copied().unwrap_or(false);
                    let r = load.ratio();
                    if r.is_finite() {
                        if is_n {
                            cc_n.push(r);
                        } else {
                            cc_g.push(r);
                        }
                    }
                    let zc = npsd::cfd_zero_crossing_time(&sub, 4.0, 0.5);
                    if zc.is_finite() && zc > 0.0 {
                        if is_n {
                            zc_n.push(zc);
                        } else {
                            zc_g.push(zc);
                        }
                    }
                }
            }
            let cc_fom = npsd::separation_fom(&cc_n, &cc_g);
            let (zc_n_mu, _) = mean_std(&zc_n);
            let (zc_g_mu, _) = mean_std(&zc_g);
            Some(json!({
                "charge_comparison_fom": cc_fom,
                "cfd_zero_crossing_mean_samples": {
                    "neutron": if zc_n.is_empty() { Value::Null } else { json!(zc_n_mu) },
                    "gamma": if zc_g.is_empty() { Value::Null } else { json!(zc_g_mu) },
                }
            }))
        }
        _ => None,
    };

    let report = json!({
        "engine": "df-neutron::psd",
        "n_events": events.len(),
        "threshold_mode": threshold_mode,
        "threshold_used": threshold_used,
        "fom": fom,
        "neutron": {
            "count": n_ratios.len(),
            "mean_ratio": n_mu,
            "std_ratio": n_sd,
            "fwhm_ratio": FWHM_K * n_sd,
        },
        "gamma": {
            "count": g_ratios.len(),
            "mean_ratio": g_mu,
            "std_ratio": g_sd,
            "fwhm_ratio": FWHM_K * g_sd,
        },
        "histogram_2d": {
            "width": w,
            "height": h,
            "e_edges": (0..=w).map(|i| e_lo + i as f64 * e_width).collect::<Vec<_>>(),
            "ratio_edges": (0..=h).map(|i| i as f64 * r_width).collect::<Vec<_>>(),
            "neutron": n_grid,
            "gamma": g_grid,
        },
        "projection_1d": {
            "ratio_centers": (0..h).map(|i| (i as f64 + 0.5) * r_width).collect::<Vec<_>>(),
            "neutron": proj_n,
            "gamma": proj_g,
        },
        "waveform_crosscheck": waveform_crosscheck,
    });
    (report, is_neutron)
}

/// Run the direct `df-spectro` energy calibration, peak detection, Bayesian isotope
/// identification, and Currie detection-limit pipeline on list-mode events.
fn run_spectro_stage(
    events: &[ListModeEvent],
    is_neutron: Option<&[bool]>,
    opts: &PipelineOptions,
) -> Result<Value, String> {
    let quad_cal = try_fit_quadratic_calibration(&opts.calibration_points)?;

    // Apply optional PSD gate (`all` | `gamma` | `neutron`).
    let mut energies_kev = Vec::with_capacity(events.len());
    for (idx, ev) in events.iter().enumerate() {
        let keep = match (opts.spectro_gate.as_str(), is_neutron) {
            ("gamma", Some(flags)) => !flags.get(idx).copied().unwrap_or(false),
            ("neutron", Some(flags)) => flags.get(idx).copied().unwrap_or(false),
            _ => true,
        };
        if !keep || !ev.q_long.is_finite() {
            continue;
        }
        let e = match &quad_cal {
            Some(cal) => energy_from_channel(cal, ev.q_long),
            None => opts.energy_scale_kev * ev.q_long + opts.energy_offset_kev,
        };
        if e.is_finite() {
            energies_kev.push(e);
        }
    }

    let n_bins = opts.spectro_bins;
    if energies_kev.is_empty() {
        return Ok(json!({
            "engine": "df-spectro",
            "gate": opts.spectro_gate,
            "n_events": 0,
            "histogram": {
                "bin_centers_kev": vec![0.0; n_bins],
                "counts": vec![0u64; n_bins],
            },
            "peaks": [],
            "identifications": [],
            "false_alarm": true,
        }));
    }

    let mut e_min = f64::INFINITY;
    let mut e_max = f64::NEG_INFINITY;
    for &e in &energies_kev {
        e_min = e_min.min(e);
        e_max = e_max.max(e);
    }
    let lo = opts.energy_min_kev.unwrap_or_else(|| e_min.min(0.0));
    let mut hi = opts.energy_max_kev.unwrap_or(e_max);
    if hi <= lo + 1e-9 {
        hi = lo + 100.0;
    } else if opts.energy_max_kev.is_none() {
        hi += (hi - lo) * 0.05;
    }
    let bin_width = (hi - lo) / n_bins as f64;
    let mut counts = vec![0u64; n_bins];
    for &e in &energies_kev {
        if (lo..=hi).contains(&e) {
            let idx =
                (((e - lo) / bin_width).floor() as isize).clamp(0, (n_bins - 1) as isize) as usize;
            counts[idx] += 1;
        }
    }
    let bin_centers: Vec<f64> = (0..n_bins)
        .map(|i| lo + (i as f64 + 0.5) * bin_width)
        .collect();
    let counts_f64: Vec<f64> = counts.iter().map(|&c| c as f64).collect();

    // Direct call into df-spectro::smooth::find_peaks + savgol_coeffs + estimate_fwhm.
    let safe_half = opts
        .savgol_half
        .clamp(1, (n_bins.saturating_sub(3) / 2).max(1));
    let mut peak_rows = Vec::new();
    let mut observed_peaks = Vec::new();

    if counts_f64.len() > 2 * safe_half {
        let candidates = find_peaks(
            &counts_f64,
            safe_half,
            opts.min_peak_separation.max(1),
            opts.min_peak_prominence,
        );
        let coeffs = savgol_coeffs(2, safe_half, 0);
        let smoothed = apply_filter(&counts_f64, &coeffs);

        for cand in candidates {
            let energy_kev = bin_centers[cand.index];
            let floor = (cand.height - cand.prominence).max(0.0);
            let fwhm_bins = estimate_fwhm(&smoothed, cand.index, floor, cand.prominence * 0.5);
            let fwhm_kev = (fwhm_bins * bin_width).max(bin_width);
            let roi_half = ((fwhm_bins * 1.2).ceil() as usize).clamp(2, 24);
            let r0 = cand.index.saturating_sub(roi_half);
            let r1 = (cand.index + roi_half).min(n_bins - 1);
            let gross: f64 = counts_f64[r0..=r1].iter().sum();
            let roi_len = (r1 - r0 + 1) as f64;
            let bg_per_bin = 0.5 * (counts_f64[r0] + counts_f64[r1]);
            let bg_counts = (bg_per_bin * roi_len).max(0.0);
            let net_area = (gross - bg_counts).max(0.0);

            // Direct calls into df-spectro::mda::{currie_lc, currie_ld, currie_mda}.
            let lc = currie_lc(bg_counts);
            let ld = currie_ld(bg_counts);
            let mda_bq = match (
                opts.mda_efficiency,
                opts.mda_live_time_s,
                opts.mda_branching_ratio,
            ) {
                (Some(eff), Some(lt), Some(br)) => currie_mda(&MdaLineInput {
                    line_intensity: br,
                    efficiency: eff,
                    background_counts: bg_counts,
                    live_time_s: lt,
                })
                .map(|r| r.mda_bq),
                _ => None,
            };

            if energy_kev.is_finite() && energy_kev > 0.0 && net_area.is_finite() {
                observed_peaks.push(ObservedPeak {
                    energy_kev,
                    area: net_area.max(1.0),
                });
            }
            peak_rows.push(json!({
                "bin_index": cand.index,
                "energy_kev": energy_kev,
                "height": cand.height,
                "prominence": cand.prominence,
                "fwhm_kev": fwhm_kev,
                "gross_counts": gross,
                "background_counts": bg_counts,
                "net_area": net_area,
                "currie_lc": lc,
                "currie_ld": ld,
                "currie_mda_bq": mda_bq,
            }));
        }
    }

    // Direct call into df-spectro::library::{identify, false_alarm}.
    let id_opts = IdentifyOptions {
        energy_tol_kev: opts.id_energy_tol_kev,
        missed_penalty: opts.id_missed_penalty,
        ..IdentifyOptions::default()
    };
    let ids = identify(&observed_peaks, &id_opts);
    let is_false_alarm = false_alarm(&ids, opts.false_alarm_threshold);
    let top_ids: Vec<Value> = ids
        .into_iter()
        .take(5)
        .map(|id| {
            json!({
                "name": id.name,
                "posterior": id.posterior,
                "log_evidence": id.log_evidence,
                "matched_line_indices": id.matched_line_indices,
                "missed_strong": id.missed_strong,
            })
        })
        .collect();

    let cal_json = quad_cal.as_ref().map(|c| {
        json!({
            "kind": "quadratic",
            "a": c.a,
            "b": c.b,
            "c": c.c,
        })
    });

    Ok(json!({
        "engine": "df-spectro",
        "gate": opts.spectro_gate,
        "n_events": energies_kev.len(),
        "calibration": cal_json.unwrap_or_else(|| json!({
            "kind": "linear",
            "scale_kev": opts.energy_scale_kev,
            "offset_kev": opts.energy_offset_kev,
        })),
        "histogram": {
            "bin_width_kev": bin_width,
            "bin_centers_kev": bin_centers,
            "counts": counts,
        },
        "peaks": peak_rows,
        "identifications": top_ids,
        "false_alarm": is_false_alarm,
    }))
}

// ---------------------------------------------------------------------------
// Public HTTP handlers
// ---------------------------------------------------------------------------

/// `POST /api/daq/bridge/ingest`: parse CAEN / DRS4 / Red Pitaya / DATA.2 / list-mode
/// CSV or binary payloads, extract standard list-mode events, push into the named
/// bounded streaming ring buffer, and optionally execute `df-neutron` + `df-spectro`.
pub fn handle_ingest(body: &str) -> Result<Value, (u16, String)> {
    let raw: Value = serde_json::from_str(body).map_err(|e| {
        (
            400u16,
            format!("invalid JSON for /api/daq/bridge/ingest: {e}"),
        )
    })?;
    if !raw.is_object() {
        return Err((400u16, "expected JSON object body".to_string()));
    }
    let req: BridgeIngestRequest = serde_json::from_value(raw).map_err(|e| {
        (
            400u16,
            format!("invalid fields for /api/daq/bridge/ingest: {e}"),
        )
    })?;

    let stream_id = validate_stream_id(&req.stream_id).map_err(|e| (422u16, e))?;
    let policy = parse_overflow_policy(&req.overflow_policy).map_err(|e| (422u16, e))?;
    if req.stream_capacity == 0 || req.stream_capacity > MAX_SERVER_STREAM_CAPACITY {
        return Err((
            422u16,
            format!(
                "stream_capacity must be in 1..={MAX_SERVER_STREAM_CAPACITY}, got {}",
                req.stream_capacity
            ),
        ));
    }
    req.pipeline.validate().map_err(|e| (422u16, e))?;

    let fmt_lower = req.format.trim().to_ascii_lowercase();
    let (events, labels, canonical_format, parsed_waveforms) = if fmt_lower == "json_events" {
        if req.events.len() > MAX_REQUEST_EVENTS {
            return Err((
                422u16,
                format!(
                    "events length {} exceeds maximum {MAX_REQUEST_EVENTS}",
                    req.events.len()
                ),
            ));
        }
        for ev in &req.events {
            ev.validate().map_err(|e| (422u16, e.to_string()))?;
        }
        let events = req.events.clone();
        let labels = if req.labels.len() == events.len() {
            req.labels.clone()
        } else {
            vec![None; events.len()]
        };
        (events, labels, "json_events".to_string(), None)
    } else {
        let fmt = DigitizerFormat::parse(&req.format).map_err(|e| (422u16, e.to_string()))?;
        let canonical_format = fmt.as_str().to_string();
        let (events, labels, parsed_waveforms) = match fmt {
            DigitizerFormat::ListModeCsv => {
                let text = req.payload_text.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_text is required for format 'list_mode_csv'".to_string(),
                    )
                })?;
                let events = parse_list_mode_csv(text).map_err(|e| (422u16, e.to_string()))?;
                let labels = if req.labels.len() == events.len() {
                    req.labels.clone()
                } else {
                    vec![None; events.len()]
                };
                (events, labels, None)
            }
            DigitizerFormat::ListModeBinary => {
                let b64 = req.payload_base64.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_base64 is required for format 'list_mode_binary'".to_string(),
                    )
                })?;
                let bytes = crate::decode_base64(b64).map_err(|e| (422u16, e))?;
                let events = parse_list_mode_binary(&bytes).map_err(|e| (422u16, e.to_string()))?;
                let labels = if req.labels.len() == events.len() {
                    req.labels.clone()
                } else {
                    vec![None; events.len()]
                };
                (events, labels, None)
            }
            DigitizerFormat::CaenCsv => {
                let text = req.payload_text.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_text is required for format 'caen_csv'".to_string(),
                    )
                })?;
                let wfs = parse_caen_csv(text, &req.caen).map_err(|e| (422u16, e.to_string()))?;
                let events = df_daq::bridge::extract_list_mode_batch(&wfs, &req.extract)
                    .map_err(|e| (422u16, e.to_string()))?;
                let labels = wfs.iter().map(|w| w.label.clone()).collect();
                (events, labels, Some(wfs))
            }
            DigitizerFormat::CaenBinary => {
                let b64 = req.payload_base64.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_base64 is required for format 'caen_binary'".to_string(),
                    )
                })?;
                let bytes = crate::decode_base64(b64).map_err(|e| (422u16, e))?;
                let wfs = parse_caen_wavedump_binary(&bytes, &req.caen)
                    .map_err(|e| (422u16, e.to_string()))?;
                let events = df_daq::bridge::extract_list_mode_batch(&wfs, &req.extract)
                    .map_err(|e| (422u16, e.to_string()))?;
                let labels = wfs.iter().map(|w| w.label.clone()).collect();
                (events, labels, Some(wfs))
            }
            DigitizerFormat::Drs4Binary => {
                let b64 = req.payload_base64.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_base64 is required for format 'drs4_binary'".to_string(),
                    )
                })?;
                let bytes = crate::decode_base64(b64).map_err(|e| (422u16, e))?;
                let wfs =
                    parse_drs4_binary(&bytes, &req.drs4).map_err(|e| (422u16, e.to_string()))?;
                let events = df_daq::bridge::extract_list_mode_batch(&wfs, &req.extract)
                    .map_err(|e| (422u16, e.to_string()))?;
                let labels = wfs.iter().map(|w| w.label.clone()).collect();
                (events, labels, Some(wfs))
            }
            DigitizerFormat::RedPitayaCsv => {
                let text = req.payload_text.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_text is required for format 'red_pitaya_csv'".to_string(),
                    )
                })?;
                let wfs = parse_red_pitaya_csv(text, &req.red_pitaya_csv)
                    .map_err(|e| (422u16, e.to_string()))?;
                let events = df_daq::bridge::extract_list_mode_batch(&wfs, &req.extract)
                    .map_err(|e| (422u16, e.to_string()))?;
                let labels = wfs.iter().map(|w| w.label.clone()).collect();
                (events, labels, Some(wfs))
            }
            DigitizerFormat::RedPitayaBinary => {
                let b64 = req.payload_base64.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_base64 is required for format 'red_pitaya_binary'".to_string(),
                    )
                })?;
                let bytes = crate::decode_base64(b64).map_err(|e| (422u16, e))?;
                let wfs = parse_red_pitaya_binary(&bytes, &req.red_pitaya_bin)
                    .map_err(|e| (422u16, e.to_string()))?;
                let events = df_daq::bridge::extract_list_mode_batch(&wfs, &req.extract)
                    .map_err(|e| (422u16, e.to_string()))?;
                let labels = wfs.iter().map(|w| w.label.clone()).collect();
                (events, labels, Some(wfs))
            }
            DigitizerFormat::Data2Csv => {
                let text = req.payload_text.as_deref().ok_or_else(|| {
                    (
                        422u16,
                        "payload_text is required for format 'data2_csv'".to_string(),
                    )
                })?;
                let wfs = parse_data2_waveform_csv(text, req.data2_f_s_hz, req.data2_spacing_ns)
                    .map_err(|e| (422u16, e.to_string()))?;
                let events = df_daq::bridge::extract_list_mode_batch(&wfs, &req.extract)
                    .map_err(|e| (422u16, e.to_string()))?;
                let labels = wfs.iter().map(|w| w.label.clone()).collect();
                (events, labels, Some(wfs))
            }
        };
        (events, labels, canonical_format, parsed_waveforms)
    };

    if events.len() > MAX_REQUEST_EVENTS {
        return Err((
            422u16,
            format!(
                "extracted {} events, exceeding single-request limit {MAX_REQUEST_EVENTS}",
                events.len()
            ),
        ));
    }

    // Stream buffer persistence
    let (batch_stats, stream_stats) = if req.persist_to_stream {
        let mut guard = registry()
            .lock()
            .map_err(|_| (500u16, "stream registry lock poisoned".to_string()))?;
        if !guard.contains_key(&stream_id) && guard.len() >= MAX_STREAMS {
            return Err((
                422u16,
                format!("maximum concurrent streams ({MAX_STREAMS}) reached"),
            ));
        }
        if req.reset_stream || !guard.contains_key(&stream_id) {
            let buf = EventStreamBuffer::new(req.stream_capacity, policy)
                .map_err(|e| (422u16, e.to_string()))?;
            guard.insert(
                stream_id.clone(),
                StreamSlot {
                    buffer: buf,
                    labels: VecDeque::new(),
                },
            );
        }
        let slot = guard
            .get_mut(&stream_id)
            .ok_or_else(|| (500u16, "missing stream slot".to_string()))?;
        let mut bstats = StreamBatchStats {
            accepted: 0,
            dropped_overflow: 0,
            rejected_invalid: 0,
        };
        for (ev, lbl) in events.iter().copied().zip(labels.iter().cloned()) {
            let before_drop = slot.buffer.total_dropped();
            match slot.buffer.push(ev) {
                Ok(true) => {
                    bstats.accepted += 1;
                    if slot.buffer.total_dropped() > before_drop {
                        bstats.dropped_overflow += 1;
                        slot.labels.pop_front();
                    }
                    slot.labels.push_back(lbl);
                }
                Ok(false) => bstats.dropped_overflow += 1,
                Err(_) => bstats.rejected_invalid += 1,
            }
        }
        (bstats, Some(slot.buffer.stats()))
    } else {
        (
            StreamBatchStats {
                accepted: events.len(),
                dropped_overflow: 0,
                rejected_invalid: 0,
            },
            None,
        )
    };

    // Downstream df-neutron (PSD) and df-spectro stages
    let (psd_val, is_neutron) = if req.run_psd {
        let (v, flags) = run_neutron_psd_stage(
            &events,
            &labels,
            parsed_waveforms.as_deref(),
            parsed_waveforms.as_ref().map(|_| &req.extract),
            &req.pipeline,
        );
        (Some(v), Some(flags))
    } else {
        (None, None)
    };

    let gate_flags =
        if is_neutron.is_none() && req.run_spectro && req.pipeline.spectro_gate != "all" {
            Some(classify_psd_events(&events, &labels, req.pipeline.psd_threshold).0)
        } else {
            is_neutron
        };

    let spectro_val = if req.run_spectro {
        let v = run_spectro_stage(&events, gate_flags.as_deref(), &req.pipeline)
            .map_err(|e| (422u16, e))?;
        Some(v)
    } else {
        None
    };

    let preview: Vec<ListModeEvent> = events.iter().copied().take(MAX_PREVIEW_EVENTS).collect();
    let wf_count = parsed_waveforms.as_ref().map_or(0, Vec::len);

    Ok(json!({
        "ok": true,
        "stream_id": stream_id,
        "format": canonical_format,
        "waveforms_parsed": wf_count,
        "events_extracted": events.len(),
        "batch_stats": batch_stats,
        "stream": stream_stats,
        "list_mode_preview": preview,
        "psd": psd_val,
        "spectro": spectro_val,
    }))
}

/// `POST /api/daq/bridge/pipeline`: run `df-neutron` (PSD) and `df-spectro` directly
/// on a server-buffered stream (optionally draining it) or on inline list-mode events.
pub fn handle_pipeline(body: &str) -> Result<Value, (u16, String)> {
    let raw: Value = serde_json::from_str(body).map_err(|e| {
        (
            400u16,
            format!("invalid JSON for /api/daq/bridge/pipeline: {e}"),
        )
    })?;
    if !raw.is_object() {
        return Err((400u16, "expected JSON object body".to_string()));
    }
    let req: BridgePipelineRequest = serde_json::from_value(raw).map_err(|e| {
        (
            400u16,
            format!("invalid fields for /api/daq/bridge/pipeline: {e}"),
        )
    })?;
    req.options.validate().map_err(|e| (422u16, e))?;

    let (events, labels, stream_stats) = if !req.events.is_empty() {
        if req.events.len() > MAX_REQUEST_EVENTS {
            return Err((
                422u16,
                format!(
                    "events length {} exceeds maximum {MAX_REQUEST_EVENTS}",
                    req.events.len()
                ),
            ));
        }
        for ev in &req.events {
            ev.validate().map_err(|e| (422u16, e.to_string()))?;
        }
        let mut evs = req.events.clone();
        let mut lbls = if req.labels.len() == evs.len() {
            req.labels.clone()
        } else {
            vec![None; evs.len()]
        };
        if let Some(ch) = req.channel_filter {
            let mut f_evs = Vec::new();
            let mut f_lbls = Vec::new();
            for (ev, l) in evs.into_iter().zip(lbls) {
                if ev.ch == ch {
                    f_evs.push(ev);
                    f_lbls.push(l);
                }
            }
            evs = f_evs;
            lbls = f_lbls;
        }
        (evs, lbls, None)
    } else {
        let stream_id = validate_stream_id(&req.stream_id).map_err(|e| (422u16, e))?;
        let mut guard = registry()
            .lock()
            .map_err(|_| (500u16, "stream registry lock poisoned".to_string()))?;
        let slot = guard
            .get_mut(&stream_id)
            .ok_or_else(|| (404u16, format!("stream '{stream_id}' not found")))?;

        let raw_evs = if req.drain {
            slot.buffer.drain(0, false)
        } else {
            slot.buffer.snapshot(false)
        };
        let raw_lbls = if req.drain {
            std::mem::take(&mut slot.labels)
        } else {
            slot.labels.clone()
        };

        let mut pairs: Vec<(ListModeEvent, Option<String>)> = raw_evs
            .into_iter()
            .enumerate()
            .map(|(i, ev)| (ev, raw_lbls.get(i).cloned().flatten()))
            .filter(|(ev, _)| req.channel_filter.is_none_or(|ch| ev.ch == ch))
            .collect();
        if req.sort_by_time {
            pairs.sort_by(|a, b| {
                a.0.t_ns
                    .total_cmp(&b.0.t_ns)
                    .then(a.0.event_id.cmp(&b.0.event_id))
            });
        }
        let evs: Vec<ListModeEvent> = pairs.iter().map(|(e, _)| *e).collect();
        let lbls: Vec<Option<String>> = pairs.into_iter().map(|(_, l)| l).collect();
        (evs, lbls, Some(slot.buffer.stats()))
    };

    let (psd_val, is_neutron) = if req.run_psd {
        let (v, flags) = run_neutron_psd_stage(&events, &labels, None, None, &req.options);
        (Some(v), Some(flags))
    } else {
        (None, None)
    };

    let gate_flags = if is_neutron.is_none() && req.run_spectro && req.options.spectro_gate != "all"
    {
        Some(classify_psd_events(&events, &labels, req.options.psd_threshold).0)
    } else {
        is_neutron
    };

    let spectro_val = if req.run_spectro {
        let v = run_spectro_stage(&events, gate_flags.as_deref(), &req.options)
            .map_err(|e| (422u16, e))?;
        Some(v)
    } else {
        None
    };

    Ok(json!({
        "ok": true,
        "stream_id": req.stream_id,
        "n_events": events.len(),
        "channel_filter": req.channel_filter,
        "drained": req.drain,
        "stream": stream_stats,
        "psd": psd_val,
        "spectro": spectro_val,
    }))
}

/// `GET /api/daq/bridge/stream`: list active stream buffers and their live statistics.
pub fn handle_stream_status() -> Result<Value, (u16, String)> {
    let guard = registry()
        .lock()
        .map_err(|_| (500u16, "stream registry lock poisoned".to_string()))?;
    let mut streams = serde_json::Map::new();
    for (id, slot) in guard.iter() {
        streams.insert(id.clone(), json!(slot.buffer.stats()));
    }
    Ok(json!({
        "ok": true,
        "stream_count": streams.len(),
        "max_streams": MAX_STREAMS,
        "streams": streams,
    }))
}

/// `POST /api/daq/bridge/stream/clear`: clear a named stream buffer.
pub fn handle_stream_clear(body: &str) -> Result<Value, (u16, String)> {
    let req: BridgeClearRequest = if body.trim().is_empty() {
        BridgeClearRequest::default()
    } else {
        serde_json::from_str(body)
            .map_err(|e| (400u16, format!("invalid JSON for stream/clear: {e}")))?
    };
    let stream_id = validate_stream_id(&req.stream_id).map_err(|e| (422u16, e))?;
    let mut guard = registry()
        .lock()
        .map_err(|_| (500u16, "stream registry lock poisoned".to_string()))?;
    let removed = guard.remove(&stream_id).is_some();
    Ok(json!({
        "ok": true,
        "stream_id": stream_id,
        "cleared": removed,
    }))
}
