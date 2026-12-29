//! Advanced Spectroscopy & ANSI N42.42 API for the workbench UI.
//!
//! - `POST /api/spectro`: synchronous endpoint backed by `df-spectro`.
//!   Four modes:
//!   - `analyze` (default): builds a deterministic synthetic gamma spectrum
//!     from selected `df_spectro::LIBRARY` isotopes (or analyzes user-supplied
//!     channel counts), runs Savitzky-Golay / Mariscotti peak finding, optional
//!     local Hypermet (EMG) peak fitting, naive-Bayes isotope identification
//!     with false-alarm flag, Currie MDA table across all 11 library isotopes,
//!     approximate ambient dose equivalent `H*(10)` rate, and ANSI N42.42-style
//!     XML export.
//!   - `n42_import`: parses an ANSI N42.42-style XML string via
//!     `df_spectro::import_n4242`, rejecting malformed XML with HTTP 422.
//!   - `n42_export`: serializes a structured identification/dose/MDA document
//!     to canonical N42.42-style XML via `df_spectro::export_n4242`.
//!   - `currie_mda`: computes Currie `L_C`, `L_D` (single or paired-blank),
//!     and `MDA (Bq)` for selected or all library isotopes.
//!
//! Hard limits are enforced before calling `df-spectro` so hostile or
//! unbounded requests return HTTP 400/422 and never panic.

use df_core::Rng;
use df_spectro::{
    ambient_dose_rate_h10, apply_filter, backscatter_energy, compton_edge_energy, currie_lc,
    currie_ld, currie_ld_paired, currie_mda, export_n4242, find_isotope, find_peaks, fit_multipeak,
    identify, import_n4242, savgol_coeffs, synth_spectrum, AmbientDoseItem, HypermetPeak,
    IdentifyOptions, IsotopeSpec, LineSpec, MdaLineInput, N4242Document, N4242Identification,
    N4242Line, ObservedPeak, SynthConfig, LIBRARY,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Accepted `mode` values.
pub const MODES: [&str; 4] = ["analyze", "n42_import", "n42_export", "currie_mda"];

// --- hard limits (browser cannot ask for unbounded work) -------------------
/// Minimum channel count for spectral analysis.
pub const MIN_CHANNELS: usize = 64;
/// Maximum channel count for synthetic spectral generation.
pub const MAX_CHANNELS: usize = 4_096;
/// Maximum channel count for uploaded lab spectra (supports 8k/16k ORTEC HPGe `.chn`/`.spe`).
pub const MAX_UPLOAD_CHANNELS: usize = 16_384;
/// Maximum Savitzky-Golay half-window.
pub const MAX_SG_HALF: usize = 64;
/// Maximum peak separation (channels).
pub const MAX_MIN_SEPARATION: usize = 512;
/// Maximum total peak or background counts in synthetic mode.
pub const MAX_SYNTH_COUNTS: f64 = 1.0e9;
/// Maximum Compton single-scatter events (bounds rejection-sampling runtime).
pub const MAX_COMPTON_COUNTS: f64 = 100_000.0;
/// Maximum number of detected peaks fitted with local Hypermet LM.
const MAX_FIT_PEAKS: usize = 8;
/// Maximum XML input payload size in bytes for `n42_import`.
pub const MAX_XML_BYTES: usize = 1_000_000;
/// Maximum number of isotopes in a single `n42_export` document.
pub const MAX_EXPORT_IDENTS: usize = 100;
/// Maximum number of lines per isotope in `n42_export`.
pub const MAX_EXPORT_LINES: usize = 200;

const FWHM_TO_SIGMA_DENOM: f64 = 2.354_820_045_030_949_3;
const DEFAULT_ANALYZE_ISOTOPES: [&str; 2] = ["Cs-137", "Co-60"];

/// Serializable gamma line for `n42_export`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportLineInput {
    pub energy_kev: f64,
    pub area: f64,
    pub intensity: f64,
}

/// Serializable identification entry for `n42_export`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportIdentInput {
    pub name: String,
    pub posterior: f64,
    pub matched_lines: usize,
    pub missed_strong: usize,
    #[serde(default)]
    pub lines: Vec<ExportLineInput>,
}

/// Serializable N42.42 document payload for `n42_export`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportDocInput {
    pub source: String,
    #[serde(default)]
    pub identifications: Vec<ExportIdentInput>,
    #[serde(default)]
    pub h10_svh: Option<f64>,
    #[serde(default)]
    pub mda_bq: Option<f64>,
}

/// Request body of `POST /api/spectro`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SpectroRequest {
    /// Mode: `analyze` | `n42_import` | `n42_export` | `currie_mda`.
    pub mode: String,
    /// Selected library isotopes for synthetic generation or MDA filtering.
    /// When omitted (`None`), `analyze` defaults to `["Cs-137", "Co-60"]` and
    /// `currie_mda` evaluates all `LIBRARY` isotopes.
    pub isotopes: Option<Vec<String>>,
    /// Optional user-supplied channel counts (bypasses synthetic generator).
    pub counts: Option<Vec<f64>>,
    /// Optional raw spectrum file text (ORTEC `.spe`, Amptek `.mca`, or 1/2-column `.csv`/`.txt`).
    /// When set in `analyze` mode, parsed counts (and optional energy calibration) override synthetic generation.
    pub spectrum_text: Option<String>,
    /// Optional base64-encoded binary ORTEC `.chn` (Maestro integer MCA) file.
    pub spectrum_b64: Option<String>,
    /// Automatically fit a linear energy calibration `E = a + b*ch` by matching detected peaks
    /// against reference calibration isotopes (`cal_isotopes`, defaulting to Cs-137 + Co-60).
    pub auto_calibrate: bool,
    /// Optional reference isotope names used by `auto_calibrate` (defaults to `["Cs-137", "Co-60"]`).
    pub cal_isotopes: Option<Vec<String>>,
    /// Channel count for synthetic generation (64..=4096).
    pub n_channels: usize,
    /// Linear calibration slope (keV/channel, 0 < slope <= 100).
    pub kev_per_channel: f64,
    /// Linear calibration offset (keV, -1000..=1000).
    pub e_offset_kev: f64,
    /// Resolution model `FWHM^2 = fwhm_a + fwhm_b * E` (keV^2).
    pub fwhm_a: f64,
    /// Resolution model slope (keV).
    pub fwhm_b: f64,
    /// Synthetic total peak counts (0..=1e9).
    pub total_peak_counts: f64,
    /// Synthetic flat background counts across all channels (0..=1e9).
    pub background_counts: f64,
    /// Synthetic single-scatter Compton continuum counts (0..=100000).
    pub compton_counts: f64,
    /// Deterministic RNG seed.
    pub seed: u64,
    /// Savitzky-Golay half-window (2..=64).
    pub sg_half: usize,
    /// Minimum peak separation in channels (1..=512).
    pub min_separation: usize,
    /// Minimum prominence for peak finding (counts).
    pub min_prominence: f64,
    /// Energy matching tolerance for Bayesian ID (keV, 0 < tol <= 100).
    pub energy_tol_kev: f64,
    /// Log-penalty per missed strong line (0..=50).
    pub missed_penalty: f64,
    /// Intensity threshold for "strong" library lines (0..=1).
    pub min_strong_intensity: f64,
    /// Posterior threshold below which false alarm is flagged (0 < thr <= 1).
    pub false_alarm_threshold: f64,
    /// Run local Hypermet (EMG) fitting on strongest detected peaks.
    pub fit_hypermet: bool,
    /// Full-energy peak efficiency (0 < eff <= 1) for Currie MDA & H*(10).
    pub efficiency: f64,
    /// Measurement live time in seconds (0 < t <= 1e8).
    pub live_time_s: f64,
    /// Detector active area in cm^2 for approximate fluence -> H*(10) estimate.
    pub detector_area_cm2: f64,
    /// Optional paired blank counts for `currie_mda` mode.
    pub paired_blank_counts: Option<f64>,
    /// Background counts per ROI for `currie_mda` mode (when no spectrum is given).
    pub roi_background_counts: f64,
    /// Source label stored in exported N42.42 XML.
    pub source_label: String,
    /// XML payload for `n42_import`.
    pub xml: String,
    /// Structured document payload for `n42_export`.
    pub document: Option<ExportDocInput>,
}

impl Default for SpectroRequest {
    fn default() -> Self {
        Self {
            mode: "analyze".to_string(),
            isotopes: None,
            counts: None,
            spectrum_text: None,
            spectrum_b64: None,
            auto_calibrate: false,
            cal_isotopes: None,
            n_channels: 2048,
            kev_per_channel: 0.73,
            e_offset_kev: 0.0,
            fwhm_a: 4.0,
            fwhm_b: 0.0035,
            total_peak_counts: 2.0e5,
            background_counts: 1.0e4,
            compton_counts: 1.5e4,
            seed: 42,
            sg_half: 8,
            min_separation: 24,
            min_prominence: 80.0,
            energy_tol_kev: 4.0,
            missed_penalty: 2.0,
            min_strong_intensity: 0.05,
            false_alarm_threshold: 0.5,
            fit_hypermet: true,
            efficiency: 0.05,
            live_time_s: 300.0,
            detector_area_cm2: 25.0,
            paired_blank_counts: None,
            roi_background_counts: 100.0,
            source_label: "DetForge Synthetic Gamma Spectrum".to_string(),
            xml: String::new(),
            document: None,
        }
    }
}

fn finite_in(v: f64, lo: f64, hi: f64, name: &str) -> Result<(), String> {
    if !(v.is_finite() && (lo..=hi).contains(&v)) {
        return Err(format!("{name} must be finite in [{lo}, {hi}], got {v}"));
    }
    Ok(())
}

fn finite_pos_le(v: f64, hi: f64, name: &str) -> Result<(), String> {
    if !(v.is_finite() && v > 0.0 && v <= hi) {
        return Err(format!("{name} must be finite in (0, {hi}], got {v}"));
    }
    Ok(())
}

/// Parsed spectrum file result (`counts` plus optional linear calibration and live time).
pub struct ParsedSpectrumFile {
    pub counts: Vec<f64>,
    pub e_offset_kev: Option<f64>,
    pub kev_per_channel: Option<f64>,
    pub live_time_s: Option<f64>,
    pub format: &'static str,
}

/// Maximum base64 payload size accepted for binary ORTEC `.chn` files (~1.5 MB raw).
pub const MAX_CHN_B64_BYTES: usize = 2_000_000;

/// Strict zero-dependency RFC 4648 base64 decoder (ignores ASCII whitespace).
fn decode_base64_strict(input: &str) -> Result<Vec<u8>, String> {
    if input.len() > MAX_CHN_B64_BYTES {
        return Err(format!(
            "spectrum_b64 exceeds {MAX_CHN_B64_BYTES} bytes, got {}",
            input.len()
        ));
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return Err("spectrum_b64 has invalid base64 length".to_string());
    }
    let val = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("spectrum_b64 contains invalid byte 0x{b:02x}")),
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for (ci, chunk) in clean.as_chunks::<4>().0.iter().enumerate() {
        let is_last = (ci + 1) * 4 == clean.len();
        let pad = if chunk[2] == b'=' && chunk[3] == b'=' {
            if !is_last {
                return Err("spectrum_b64 has padding before end".to_string());
            }
            2
        } else if chunk[3] == b'=' {
            if !is_last {
                return Err("spectrum_b64 has padding before end".to_string());
            }
            1
        } else {
            0
        };
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if pad < 2 {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if pad == 0 {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

/// Parses a binary ORTEC `.chn` (Maestro integer MCA) file:
/// - 32-byte little-endian header (`i16` type `-1`, `u32` real/live ticks at 20 ms, `u16` channel count)
/// - `n_channels` × `u32 LE` counts
/// - Optional 512-byte Maestro `-102` trailer carrying `f32 LE` linear calibration `[offset, slope]`.
pub fn parse_ortec_chn(bytes: &[u8]) -> Result<ParsedSpectrumFile, String> {
    if bytes.len() < 32 {
        return Err(format!(
            "ORTEC .chn file too short ({} bytes, need >= 32)",
            bytes.len()
        ));
    }
    let rec_type = i16::from_le_bytes([bytes[0], bytes[1]]);
    if rec_type != -1 {
        return Err(format!(
            "ORTEC .chn header magic mismatch: expected -1, got {rec_type}"
        ));
    }
    let live_ticks = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let live_time_s = if live_ticks > 0 {
        Some(live_ticks as f64 * 0.02)
    } else {
        None
    };
    let n_ch = u16::from_le_bytes([bytes[30], bytes[31]]) as usize;
    if !(MIN_CHANNELS..=MAX_UPLOAD_CHANNELS).contains(&n_ch) {
        return Err(format!(
            "ORTEC .chn channel count must be in {MIN_CHANNELS}..={MAX_UPLOAD_CHANNELS}, got {n_ch}"
        ));
    }
    let data_end = 32 + n_ch * 4;
    if bytes.len() < data_end {
        return Err(format!(
            "ORTEC .chn truncated: expected at least {data_end} bytes for {n_ch} channels, got {}",
            bytes.len()
        ));
    }
    let mut counts = Vec::with_capacity(n_ch);
    for i in 0..n_ch {
        let off = 32 + i * 4;
        let c = u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        counts.push(c as f64);
    }

    // Optional Maestro 512-byte trailer starting with i16 LE == -102
    let mut e_offset_kev = None;
    let mut kev_per_channel = None;
    if bytes.len() >= data_end + 512 {
        let trailer_magic = i16::from_le_bytes([bytes[data_end], bytes[data_end + 1]]);
        if trailer_magic == -102 {
            let a = f32::from_le_bytes([
                bytes[data_end + 4],
                bytes[data_end + 5],
                bytes[data_end + 6],
                bytes[data_end + 7],
            ]) as f64;
            let b = f32::from_le_bytes([
                bytes[data_end + 8],
                bytes[data_end + 9],
                bytes[data_end + 10],
                bytes[data_end + 11],
            ]) as f64;
            if a.is_finite()
                && (-1_000.0..=1_000.0).contains(&a)
                && b.is_finite()
                && b > 0.0
                && b <= 100.0
            {
                e_offset_kev = Some(a);
                kev_per_channel = Some(b);
            }
        }
    }

    Ok(ParsedSpectrumFile {
        counts,
        e_offset_kev,
        kev_per_channel,
        live_time_s,
        format: "ortec_chn",
    })
}

/// Fitted linear energy calibration result returned when `auto_calibrate == true`.
#[derive(Debug, Clone, Serialize)]
pub struct AutoCalPoint {
    pub channel: f64,
    pub reference_kev: f64,
    pub fitted_kev: f64,
    pub residual_kev: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutoCalResult {
    pub e_offset_kev: f64,
    pub kev_per_channel: f64,
    pub r2: f64,
    pub rms_kev: f64,
    pub matched_points: Vec<AutoCalPoint>,
    pub reference_isotopes: Vec<String>,
}

fn parabolic_centroid(counts: &[f64], idx: usize) -> f64 {
    if idx == 0 || idx + 1 >= counts.len() {
        return idx as f64;
    }
    let y0 = counts[idx - 1];
    let y1 = counts[idx];
    let y2 = counts[idx + 1];
    let denom = y0 - 2.0 * y1 + y2;
    if denom.abs() > 1e-12 {
        let delta = 0.5 * (y0 - y2) / denom;
        if delta.is_finite() && delta.abs() <= 1.0 {
            return idx as f64 + delta;
        }
    }
    idx as f64
}

fn auto_calibrate_spectrum(counts: &[f64], req: &SpectroRequest) -> Result<AutoCalResult, String> {
    let ref_iso_names: Vec<String> = match req.cal_isotopes.as_deref() {
        Some(v) if !v.is_empty() => v.to_vec(),
        _ => match req.isotopes.as_deref() {
            Some(v) if !v.is_empty() => v.to_vec(),
            _ => DEFAULT_ANALYZE_ISOTOPES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        },
    };
    let mut raw_lines: Vec<(f64, f64)> = Vec::new();
    for name in &ref_iso_names {
        if let Some(spec) = find_isotope(name) {
            for ln in spec.lines {
                if ln.intensity >= 0.05 {
                    raw_lines.push((ln.energy, ln.intensity));
                }
            }
        }
    }
    raw_lines.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut ref_energies: Vec<f64> = Vec::new();
    for (e, _) in raw_lines {
        if ref_energies.iter().all(|&ex| (ex - e).abs() > 15.0) {
            ref_energies.push(e);
        }
        if ref_energies.len() >= 8 {
            break;
        }
    }
    ref_energies.sort_by(|a, b| a.total_cmp(b));
    if ref_energies.len() < 2 {
        return Err(
            "auto_calibrate requires calibration isotopes with at least 2 distinct gamma lines"
                .to_string(),
        );
    }

    let max_cnt = counts.iter().copied().fold(0.0f64, f64::max);
    let adaptive_prom = req.min_prominence.min(max_cnt * 0.04).max(5.0);
    let mut cands = find_peaks(counts, req.sg_half, req.min_separation, adaptive_prom);
    cands.sort_by(|a, b| b.prominence.total_cmp(&a.prominence));
    cands.truncate(12);
    if cands.len() < 2 {
        return Err(format!(
            "auto_calibrate found only {} peak(s) in spectrum; need at least 2",
            cands.len()
        ));
    }
    let peaks: Vec<(f64, f64)> = cands
        .iter()
        .map(|c| (parabolic_centroid(counts, c.index), c.prominence))
        .collect();

    let mut best_matches: Vec<(f64, f64, f64)> = Vec::new(); // (ch, ref_e, prom)
    let mut best_score: (usize, f64, f64) = (0, 0.0, f64::NEG_INFINITY);

    for i in 0..peaks.len() {
        for j in 0..peaks.len() {
            if i == j {
                continue;
            }
            let (c1, _) = peaks[i];
            let (c2, _) = peaks[j];
            if c2 <= c1 + 5.0 {
                continue;
            }
            for ei in 0..ref_energies.len() {
                for ej in (ei + 1)..ref_energies.len() {
                    let e1 = ref_energies[ei];
                    let e2 = ref_energies[ej];
                    if e2 <= e1 + 20.0 {
                        continue;
                    }
                    let slope = (e2 - e1) / (c2 - c1);
                    if !(0.05..=50.0).contains(&slope) {
                        continue;
                    }
                    let offset = e1 - slope * c1;
                    if !(-200.0..=200.0).contains(&offset) {
                        continue;
                    }
                    // Match each reference energy to its closest unused detected peak
                    let mut used_peak = vec![false; peaks.len()];
                    let mut matched: Vec<(f64, f64, f64)> = Vec::new();
                    let mut sq_err = 0.0;
                    for &er in &ref_energies {
                        let tol = (0.025 * er).max(18.0);
                        let mut best_p: Option<(usize, f64)> = None;
                        for (pi, &(ch, _)) in peaks.iter().enumerate() {
                            if used_peak[pi] {
                                continue;
                            }
                            let diff = (offset + slope * ch - er).abs();
                            if diff <= tol && best_p.is_none_or(|(_, d)| diff < d) {
                                best_p = Some((pi, diff));
                            }
                        }
                        if let Some((pi, diff)) = best_p {
                            used_peak[pi] = true;
                            matched.push((peaks[pi].0, er, peaks[pi].1));
                            sq_err += diff * diff;
                        }
                    }
                    if matched.len() < 2 {
                        continue;
                    }
                    let prom_sum: f64 = matched.iter().map(|m| m.2).sum();
                    let rms = (sq_err / matched.len() as f64).sqrt();
                    let better = matched.len() > best_score.0
                        || (matched.len() == best_score.0
                            && (prom_sum > best_score.1 * 1.05
                                || ((prom_sum - best_score.1).abs() <= best_score.1 * 0.05
                                    && -rms > best_score.2)));
                    if better {
                        best_score = (matched.len(), prom_sum, -rms);
                        best_matches = matched;
                    }
                }
            }
        }
    }

    if best_matches.len() < 2 {
        return Err(
            "auto_calibrate could not match >= 2 peaks to the selected calibration lines"
                .to_string(),
        );
    }

    // Ordinary least squares linear fit: E = a + b * ch
    let n = best_matches.len() as f64;
    let mx = best_matches.iter().map(|m| m.0).sum::<f64>() / n;
    let my = best_matches.iter().map(|m| m.1).sum::<f64>() / n;
    let sxx: f64 = best_matches.iter().map(|m| (m.0 - mx).powi(2)).sum();
    let sxy: f64 = best_matches.iter().map(|m| (m.0 - mx) * (m.1 - my)).sum();
    if sxx <= 1e-12 {
        return Err("auto_calibrate encountered degenerate peak channels".to_string());
    }
    let slope = sxy / sxx;
    let offset = my - slope * mx;
    if !(slope.is_finite() && (1e-3..=100.0).contains(&slope))
        || !(offset.is_finite() && (-1_000.0..=1_000.0).contains(&offset))
    {
        return Err(format!(
            "auto_calibrate produced out-of-range calibration (offset={offset:.2}, slope={slope:.4})"
        ));
    }

    let mut ss_res = 0.0;
    let mut ss_tot = 0.0;
    let mut pts = Vec::with_capacity(best_matches.len());
    for (ch, ref_e, _) in best_matches {
        let fit_e = offset + slope * ch;
        let res = fit_e - ref_e;
        ss_res += res * res;
        ss_tot += (ref_e - my).powi(2);
        pts.push(AutoCalPoint {
            channel: ch,
            reference_kev: ref_e,
            fitted_kev: fit_e,
            residual_kev: res,
        });
    }
    let r2 = if ss_tot > 1e-12 {
        (1.0 - ss_res / ss_tot).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let rms_kev = (ss_res / n).sqrt();
    Ok(AutoCalResult {
        e_offset_kev: offset,
        kev_per_channel: slope,
        r2,
        rms_kev,
        matched_points: pts,
        reference_isotopes: ref_iso_names,
    })
}

/// Parses an ORTEC `.spe` (`$DATA:` / `$ENER_FIT:`), Amptek `.mca` (`<<DATA>>`..`<<END>>`),
/// or generic 1-/2-column `.csv`/`.txt` spectrum file.
pub fn parse_spectrum_text(text: &str) -> Result<ParsedSpectrumFile, String> {
    if text.len() > MAX_XML_BYTES {
        return Err(format!(
            "spectrum_text exceeds {MAX_XML_BYTES} bytes, got {}",
            text.len()
        ));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("spectrum_text must not be empty".to_string());
    }

    // 1. ORTEC .spe format ($DATA: section, optional $ENER_FIT:)
    if trimmed.contains("$DATA:") {
        let lines: Vec<&str> = trimmed.lines().collect();
        let mut counts = Vec::new();
        let mut e_offset_kev = None;
        let mut kev_per_channel = None;
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i].trim();
            if l.eq_ignore_ascii_case("$DATA:") {
                i += 1;
                // Skip range line "0 2047"
                if i < lines.len() && lines[i].split_whitespace().count() == 2 {
                    i += 1;
                }
                while i < lines.len() && !lines[i].trim().starts_with('$') {
                    for tok in lines[i].split_whitespace() {
                        if let Ok(v) = tok.parse::<f64>() {
                            counts.push(v);
                        }
                    }
                    i += 1;
                }
                continue;
            }
            if l.eq_ignore_ascii_case("$ENER_FIT:") && i + 1 < lines.len() {
                let nums: Vec<f64> = lines[i + 1]
                    .split_whitespace()
                    .filter_map(|t| t.parse::<f64>().ok())
                    .collect();
                if nums.len() >= 2 && nums[1].is_finite() && nums[1] > 0.0 {
                    e_offset_kev = Some(nums[0]);
                    kev_per_channel = Some(nums[1]);
                }
            }
            i += 1;
        }
        return Ok(ParsedSpectrumFile {
            counts,
            e_offset_kev,
            kev_per_channel,
            live_time_s: None,
            format: "ortec_spe",
        });
    }

    // 2. Amptek .mca format (<<DATA>> .. <<END>>)
    if trimmed.contains("<<DATA>>") {
        let mut counts = Vec::new();
        let mut in_data = false;
        for line in trimmed.lines() {
            let l = line.trim();
            if l.eq_ignore_ascii_case("<<DATA>>") {
                in_data = true;
                continue;
            }
            if in_data && l.starts_with("<<") {
                break;
            }
            if in_data {
                for tok in l.split_whitespace() {
                    if let Ok(v) = tok.parse::<f64>() {
                        counts.push(v);
                    }
                }
            }
        }
        return Ok(ParsedSpectrumFile {
            counts,
            e_offset_kev: None,
            kev_per_channel: None,
            live_time_s: None,
            format: "amptek_mca",
        });
    }

    // 3. Generic 1-, 2-, or 3-column CSV/TSV/space-delimited spectrum
    let mut xs = Vec::new();
    let mut counts = Vec::new();
    let mut energy_header = false;
    for raw in trimmed.lines() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('%') {
            continue;
        }
        let toks: Vec<&str> = l
            .split([',', ';', '\t', ' '])
            .filter(|s| !s.is_empty())
            .collect();
        if toks.is_empty() {
            continue;
        }
        let nums: Vec<f64> = toks.iter().filter_map(|t| t.parse::<f64>().ok()).collect();
        if nums.is_empty() {
            let low = l.to_ascii_lowercase();
            if low.contains("kev") || low.contains("energy") {
                energy_header = true;
            }
            continue;
        }
        if nums.len() == 1 {
            counts.push(nums[0]);
        } else if nums.len() == 2 {
            xs.push(nums[0]);
            counts.push(nums[1]);
        } else {
            // e.g. DetForge exported CSV: channel,energy_kev,counts,smoothed
            xs.push(nums[1]);
            counts.push(nums[2]);
            energy_header = true;
        }
    }
    let (e_offset_kev, kev_per_channel) =
        if xs.len() == counts.len() && xs.len() >= 2 && energy_header {
            let slope = (xs[xs.len() - 1] - xs[0]) / (xs.len() - 1) as f64;
            if slope.is_finite() && slope > 0.0 && slope <= 100.0 {
                (Some(xs[0]), Some(slope))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
    Ok(ParsedSpectrumFile {
        counts,
        e_offset_kev,
        kev_per_channel,
        live_time_s: None,
        format: "csv",
    })
}

/// Physical calibration & detector bounds enforced in every mode (matching `bounds::RULES`).
fn validate_physical_bounds(req: &SpectroRequest) -> Result<(), String> {
    crate::bounds::check_range(
        "kev_per_channel",
        req.kev_per_channel,
        1e-3,
        100.0,
        "keV/ch",
    )?;
    crate::bounds::check_range("e_offset_kev", req.e_offset_kev, -1_000.0, 1_000.0, "keV")?;
    crate::bounds::check_range("efficiency", req.efficiency, 1e-6, 1.0, "(fraction)")?;
    crate::bounds::check_range("live_time_s", req.live_time_s, 1e-6, 1.0e8, "s")?;
    crate::bounds::check_range(
        "detector_area_cm2",
        req.detector_area_cm2,
        1e-6,
        1.0e6,
        "cm^2",
    )?;
    crate::bounds::check_range("energy_tol_kev", req.energy_tol_kev, 1e-3, 100.0, "keV")?;
    crate::bounds::check_range(
        "false_alarm_threshold",
        req.false_alarm_threshold,
        1e-6,
        1.0,
        "(fraction)",
    )?;
    Ok(())
}

/// Validate every field for the selected mode; error messages name the offending field.
pub fn validate(req: &SpectroRequest) -> Result<(), String> {
    validate_and_prepare(req).map(|_| ())
}

/// Validates every field and returns any already-parsed uploaded spectrum so `run_analyze`
/// does not decode/parse the payload a second time.
fn validate_and_prepare(req: &SpectroRequest) -> Result<Option<ParsedSpectrumFile>, String> {
    if !MODES.contains(&req.mode.as_str()) {
        return Err(format!("mode '{}' is not one of {MODES:?}", req.mode));
    }
    // Physical calibration & detector bounds apply in every mode so a hostile or stale
    // value (e.g. kev_per_channel = 1e-300 or detector_area_cm2 = 1e-300) cannot ride along
    // or overflow downstream allocations / fluence ratios.
    validate_physical_bounds(req)?;
    let mut pre_parsed: Option<ParsedSpectrumFile> = None;
    match req.mode.as_str() {
        "analyze" => {
            if req.source_label.len() > 256 {
                return Err("source_label exceeds 256 bytes".to_string());
            }
            let effective_channels = if let Some(ref b64) = req.spectrum_b64 {
                let raw = decode_base64_strict(b64)?;
                let parsed = parse_ortec_chn(&raw)?;
                let n = parsed.counts.len();
                pre_parsed = Some(parsed);
                n
            } else if let Some(ref text) = req.spectrum_text {
                let parsed = parse_spectrum_text(text)?;
                if !(MIN_CHANNELS..=MAX_UPLOAD_CHANNELS).contains(&parsed.counts.len()) {
                    return Err(format!(
                        "spectrum_text channel count must be in {MIN_CHANNELS}..={MAX_UPLOAD_CHANNELS}, got {}",
                        parsed.counts.len()
                    ));
                }
                for (idx, &v) in parsed.counts.iter().enumerate() {
                    if !(v.is_finite() && (0.0..=MAX_SYNTH_COUNTS).contains(&v)) {
                        return Err(format!(
                            "spectrum_text counts[{idx}] must be finite in [0, {MAX_SYNTH_COUNTS}], got {v}"
                        ));
                    }
                }
                let n = parsed.counts.len();
                pre_parsed = Some(parsed);
                n
            } else if let Some(ref c) = req.counts {
                if !(MIN_CHANNELS..=MAX_CHANNELS).contains(&c.len()) {
                    return Err(format!(
                        "counts length must be in {MIN_CHANNELS}..={MAX_CHANNELS}, got {}",
                        c.len()
                    ));
                }
                for (idx, &v) in c.iter().enumerate() {
                    if !(v.is_finite() && (0.0..=MAX_SYNTH_COUNTS).contains(&v)) {
                        return Err(format!(
                            "counts[{idx}] must be finite in [0, {MAX_SYNTH_COUNTS}], got {v}"
                        ));
                    }
                }
                c.len()
            } else {
                if !(MIN_CHANNELS..=MAX_CHANNELS).contains(&req.n_channels) {
                    return Err(format!(
                        "n_channels must be in {MIN_CHANNELS}..={MAX_CHANNELS}, got {}",
                        req.n_channels
                    ));
                }
                if let Some(ref isos) = req.isotopes {
                    if isos.len() > LIBRARY.len() {
                        return Err(format!(
                            "isotopes must have at most {} entries, got {}",
                            LIBRARY.len(),
                            isos.len()
                        ));
                    }
                    for name in isos {
                        if find_isotope(name).is_none() {
                            return Err(format!("unknown isotope '{name}' in library"));
                        }
                    }
                }
                req.n_channels
            };
            if let Some(ref cal_isos) = req.cal_isotopes {
                if cal_isos.len() > LIBRARY.len() {
                    return Err(format!(
                        "cal_isotopes must have at most {} entries, got {}",
                        LIBRARY.len(),
                        cal_isos.len()
                    ));
                }
                for name in cal_isos {
                    if find_isotope(name).is_none() {
                        return Err(format!("unknown calibration isotope '{name}' in library"));
                    }
                }
            }
            finite_in(req.fwhm_a, 0.0, 10_000.0, "fwhm_a")?;
            finite_in(req.fwhm_b, 0.0, 100.0, "fwhm_b")?;
            if req.fwhm_a + req.fwhm_b <= 0.0 {
                return Err("fwhm_a + fwhm_b must be > 0".to_string());
            }
            finite_in(
                req.total_peak_counts,
                0.0,
                MAX_SYNTH_COUNTS,
                "total_peak_counts",
            )?;
            finite_in(
                req.background_counts,
                0.0,
                MAX_SYNTH_COUNTS,
                "background_counts",
            )?;
            finite_in(
                req.compton_counts,
                0.0,
                MAX_COMPTON_COUNTS,
                "compton_counts",
            )?;
            if !(2..=MAX_SG_HALF).contains(&req.sg_half) {
                return Err(format!(
                    "sg_half must be in 2..={MAX_SG_HALF}, got {}",
                    req.sg_half
                ));
            }
            if 2 * req.sg_half + 1 > effective_channels {
                return Err(format!(
                    "2*sg_half + 1 ({}) exceeds channel count ({effective_channels})",
                    2 * req.sg_half + 1
                ));
            }
            if !(1..=MAX_MIN_SEPARATION).contains(&req.min_separation) {
                return Err(format!(
                    "min_separation must be in 1..={MAX_MIN_SEPARATION}, got {}",
                    req.min_separation
                ));
            }
            finite_in(req.min_prominence, 0.0, MAX_SYNTH_COUNTS, "min_prominence")?;
            finite_in(req.missed_penalty, 0.0, 50.0, "missed_penalty")?;
            finite_in(req.min_strong_intensity, 0.0, 1.0, "min_strong_intensity")?;
        }
        "n42_import" => {
            if req.xml.trim().is_empty() {
                return Err("xml must not be empty".to_string());
            }
            if req.xml.len() > MAX_XML_BYTES {
                return Err(format!(
                    "xml exceeds {MAX_XML_BYTES} bytes, got {}",
                    req.xml.len()
                ));
            }
        }
        "n42_export" => {
            let Some(ref doc) = req.document else {
                return Err("document is required for n42_export".to_string());
            };
            if doc.source.len() > 512 {
                return Err("document.source exceeds 512 bytes".to_string());
            }
            if doc.identifications.len() > MAX_EXPORT_IDENTS {
                return Err(format!(
                    "document.identifications exceeds {MAX_EXPORT_IDENTS}"
                ));
            }
            for (i, id) in doc.identifications.iter().enumerate() {
                if id.name.trim().is_empty() || id.name.len() > 128 {
                    return Err(format!("identifications[{i}].name must be 1..=128 bytes"));
                }
                finite_in(
                    id.posterior,
                    0.0,
                    1.0,
                    &format!("identifications[{i}].posterior"),
                )?;
                if id.lines.len() > MAX_EXPORT_LINES {
                    return Err(format!(
                        "identifications[{i}].lines exceeds {MAX_EXPORT_LINES}"
                    ));
                }
                for (j, ln) in id.lines.iter().enumerate() {
                    finite_pos_le(
                        ln.energy_kev,
                        1.0e6,
                        &format!("identifications[{i}].lines[{j}].energy_kev"),
                    )?;
                    finite_in(
                        ln.area,
                        0.0,
                        1.0e15,
                        &format!("identifications[{i}].lines[{j}].area"),
                    )?;
                    finite_in(
                        ln.intensity,
                        0.0,
                        10.0,
                        &format!("identifications[{i}].lines[{j}].intensity"),
                    )?;
                }
            }
            if let Some(h) = doc.h10_svh {
                finite_in(h, 0.0, 1.0e6, "document.h10_svh")?;
            }
            if let Some(m) = doc.mda_bq {
                finite_in(m, 0.0, 1.0e18, "document.mda_bq")?;
            }
        }
        "currie_mda" => {
            finite_in(
                req.roi_background_counts,
                0.0,
                MAX_SYNTH_COUNTS,
                "roi_background_counts",
            )?;
            if let Some(blank) = req.paired_blank_counts {
                finite_in(blank, 0.0, MAX_SYNTH_COUNTS, "paired_blank_counts")?;
            }
            if let Some(ref isos) = req.isotopes {
                if isos.len() > LIBRARY.len() {
                    return Err(format!(
                        "isotopes must have at most {} entries, got {}",
                        LIBRARY.len(),
                        isos.len()
                    ));
                }
                for name in isos {
                    if find_isotope(name).is_none() {
                        return Err(format!("unknown isotope '{name}' in library"));
                    }
                }
            }
        }
        _ => unreachable!("mode validated above"),
    }
    Ok(pre_parsed)
}

fn sigma_ch_at(req: &SpectroRequest, energy_kev: f64) -> f64 {
    let fwhm_kev = (req.fwhm_a + req.fwhm_b * energy_kev.max(0.0))
        .max(1e-6)
        .sqrt();
    (fwhm_kev / FWHM_TO_SIGMA_DENOM / req.kev_per_channel).max(0.75)
}

fn strongest_line(spec: &IsotopeSpec) -> LineSpec {
    spec.lines
        .iter()
        .copied()
        .max_by(|a, b| a.intensity.total_cmp(&b.intensity))
        .unwrap_or(LineSpec {
            energy: 661.657,
            intensity: 1.0,
        })
}

/// Estimate background counts inside a ±1.25 FWHM ROI around `energy_kev`
/// using sideband channels outside the peak core.
fn estimate_local_background(counts: &[f64], req: &SpectroRequest, energy_kev: f64) -> (f64, f64) {
    let n = counts.len();
    let ch_f = (energy_kev - req.e_offset_kev) / req.kev_per_channel;
    let sigma_ch = sigma_ch_at(req, energy_kev);
    let fwhm_ch = sigma_ch * FWHM_TO_SIGMA_DENOM;
    let half_roi = (1.25 * fwhm_ch).round().max(2.0) as isize;
    let gap = (2.0 * sigma_ch).round().max(2.0) as isize;
    let side_w = (half_roi / 2).max(3);

    let center = ch_f.round() as isize;
    if center < 0 || center >= n as isize {
        return (0.0, 0.0);
    }

    let roi_lo = (center - half_roi).max(0) as usize;
    let roi_hi = (center + half_roi).min(n as isize - 1) as usize;
    let roi_len = (roi_hi - roi_lo + 1) as f64;
    let gross: f64 = counts[roi_lo..=roi_hi].iter().sum();

    let mut side_sum = 0.0;
    let mut side_n = 0usize;
    let left_hi = center - half_roi - gap;
    let left_lo = left_hi - side_w + 1;
    if left_hi >= 0 {
        let lo = left_lo.max(0) as usize;
        let hi = left_hi.min(n as isize - 1) as usize;
        if lo <= hi {
            side_sum += counts[lo..=hi].iter().sum::<f64>();
            side_n += hi - lo + 1;
        }
    }
    let right_lo = center + half_roi + gap;
    let right_hi = right_lo + side_w - 1;
    if right_lo < n as isize {
        let lo = right_lo.max(0) as usize;
        let hi = right_hi.min(n as isize - 1) as usize;
        if lo <= hi {
            side_sum += counts[lo..=hi].iter().sum::<f64>();
            side_n += hi - lo + 1;
        }
    }

    let bg_per_ch = if side_n > 0 {
        side_sum / side_n as f64
    } else {
        counts
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
            .max(0.0)
    };
    let bg_roi = (bg_per_ch * roi_len).max(0.0);
    let net = (gross - bg_roi).max(0.0);
    (bg_roi, net)
}

/// Fit one peak locally using Hypermet (EMG) + linear background over a narrow ROI.
fn fit_local_hypermet(
    counts: &[f64],
    ch_idx: usize,
    init_amp: f64,
    sigma_ch: f64,
) -> Option<(HypermetPeak, bool)> {
    let half_win = ((6.0 * sigma_ch).ceil().max(10.0) as usize).min(counts.len());
    let lo = ch_idx.saturating_sub(half_win);
    let hi = (ch_idx + half_win).min(counts.len() - 1);
    if hi + 1 < lo + 8 {
        return None;
    }
    let x: Vec<f64> = (lo..=hi).map(|i| i as f64).collect();
    let y: &[f64] = &counts[lo..=hi];
    let bg0 = y[0].min(y[y.len() - 1]).max(0.0);
    let mut peaks = [HypermetPeak::symmetric(
        init_amp.max(1.0),
        ch_idx as f64,
        sigma_ch,
    )];
    let out = fit_multipeak(&x, y, &mut peaks, bg0, 0.0, 50);
    let pk = peaks[0];
    let valid = pk.amp.is_finite()
        && pk.amp > 0.0
        && pk.center.is_finite()
        && (pk.center - ch_idx as f64).abs() <= (3.0 * sigma_ch).max(4.0)
        && pk.sigma.is_finite()
        && pk.sigma > 0.1
        && pk.sigma < 10.0 * sigma_ch
        && pk.tau.is_finite()
        && pk.tau > 0.0;
    if valid {
        Some((pk, out.converged))
    } else {
        None
    }
}

fn library_summary_json() -> Vec<Value> {
    LIBRARY
        .iter()
        .map(|s| {
            let main = strongest_line(s);
            json!({
                "name": s.name,
                "half_life_years": s.half_life_years,
                "h10_fluence_sv_cm2": s.h10_fluence_sv_cm2,
                "primary_energy_kev": main.energy,
                "primary_intensity": main.intensity,
                "lines": s.lines.iter().map(|l| json!({
                    "energy_kev": l.energy,
                    "intensity": l.intensity,
                })).collect::<Vec<_>>(),
            })
        })
        .collect()
}

fn run_analyze(
    req: &SpectroRequest,
    pre_parsed: Option<ParsedSpectrumFile>,
) -> Result<Value, (u16, String)> {
    let mut eff_req = req.clone();
    let mut uploaded_format: Option<&'static str> = None;
    let counts: Vec<f64> = if let Some(parsed) = pre_parsed {
        if let Some(off) = parsed
            .e_offset_kev
            .filter(|o| (-1_000.0..=1_000.0).contains(o))
        {
            eff_req.e_offset_kev = off;
        }
        if let Some(slope) = parsed
            .kev_per_channel
            .filter(|s| (1e-3..=100.0).contains(s))
        {
            eff_req.kev_per_channel = slope;
        }
        if let Some(lt) = parsed.live_time_s.filter(|t| (1e-6..=1.0e8).contains(t)) {
            eff_req.live_time_s = lt;
        }
        uploaded_format = Some(parsed.format);
        parsed.counts
    } else if let Some(ref b64) = req.spectrum_b64 {
        let raw = decode_base64_strict(b64).map_err(|e| (422u16, e))?;
        let parsed = parse_ortec_chn(&raw).map_err(|e| (422u16, e))?;
        if let Some(off) = parsed.e_offset_kev {
            eff_req.e_offset_kev = off;
        }
        if let Some(slope) = parsed.kev_per_channel {
            if (1e-3..=100.0).contains(&slope) {
                eff_req.kev_per_channel = slope;
            }
        }
        if let Some(lt) = parsed.live_time_s {
            if (1e-6..=1.0e8).contains(&lt) {
                eff_req.live_time_s = lt;
            }
        }
        uploaded_format = Some(parsed.format);
        parsed.counts
    } else if let Some(ref text) = req.spectrum_text {
        let parsed = parse_spectrum_text(text).map_err(|e| (422u16, e))?;
        if let Some(off) = parsed.e_offset_kev {
            if (-1_000.0..=1_000.0).contains(&off) {
                eff_req.e_offset_kev = off;
            }
        }
        if let Some(slope) = parsed.kev_per_channel {
            if (1e-3..=100.0).contains(&slope) {
                eff_req.kev_per_channel = slope;
            }
        }
        uploaded_format = Some(parsed.format);
        parsed.counts
    } else if let Some(ref user_counts) = req.counts {
        user_counts.clone()
    } else {
        let mut lines: Vec<LineSpec> = Vec::new();
        match req.isotopes {
            Some(ref isos) => {
                for name in isos {
                    if let Some(spec) = find_isotope(name) {
                        lines.extend_from_slice(spec.lines);
                    }
                }
            }
            None => {
                for name in DEFAULT_ANALYZE_ISOTOPES {
                    if let Some(spec) = find_isotope(name) {
                        lines.extend_from_slice(spec.lines);
                    }
                }
            }
        }
        let max_line_e = lines.iter().map(|l| l.energy).fold(0.0f64, f64::max);
        let compton_source = if req.compton_counts > 0.0 && max_line_e > 0.0 {
            Some(max_line_e)
        } else {
            None
        };
        let cfg = SynthConfig {
            n_channels: req.n_channels,
            kev_per_channel: req.kev_per_channel,
            e_offset: req.e_offset_kev,
            fwhm_a: req.fwhm_a,
            fwhm_b: req.fwhm_b,
            total_peak_counts: if lines.is_empty() {
                0.0
            } else {
                req.total_peak_counts
            },
            compton_source,
            compton_counts: if compton_source.is_some() {
                req.compton_counts
            } else {
                0.0
            },
            background_counts: req.background_counts,
        };
        let mut rng = Rng::new(req.seed);
        synth_spectrum(&cfg, &lines, &mut rng)
    };

    let auto_calibration = if req.auto_calibrate {
        let cal = auto_calibrate_spectrum(&counts, &eff_req).map_err(|e| (422u16, e))?;
        eff_req.e_offset_kev = cal.e_offset_kev;
        eff_req.kev_per_channel = cal.kev_per_channel;
        Some(cal)
    } else {
        None
    };

    let req = &eff_req;
    let n_ch = counts.len();
    let energies_kev: Vec<f64> = (0..n_ch)
        .map(|i| req.e_offset_kev + i as f64 * req.kev_per_channel)
        .collect();
    let total_counts: f64 = counts.iter().sum();

    let sg_coeffs = savgol_coeffs(2, req.sg_half, 0);
    let raw_smoothed = apply_filter(&counts, &sg_coeffs);
    let smoothed: Vec<f64> = raw_smoothed
        .iter()
        .enumerate()
        .map(|(i, &v)| if v.is_finite() { v.max(0.0) } else { counts[i] })
        .collect();

    let cands = find_peaks(&counts, req.sg_half, req.min_separation, req.min_prominence);

    // Choose up to MAX_FIT_PEAKS strongest peaks (by prominence) for local Hypermet fitting.
    let mut fit_indices: Vec<usize> = (0..cands.len()).collect();
    fit_indices.sort_by(|&a, &b| cands[b].prominence.total_cmp(&cands[a].prominence));
    fit_indices.truncate(MAX_FIT_PEAKS);

    struct PeakRecord {
        index: usize,
        energy_kev: f64,
        height: f64,
        prominence: f64,
        area: f64,
        sigma_kev: f64,
        fwhm_kev: f64,
        tau_kev: f64,
        fit_converged: bool,
    }

    // Local Hypermet fits are independent deterministic problems over immutable `counts`;
    // evaluate up to MAX_FIT_PEAKS concurrently and reassemble in original candidate order
    // for bit-identical output.
    let mut fit_mask = vec![false; cands.len()];
    if req.fit_hypermet {
        for &ci in &fit_indices {
            fit_mask[ci] = true;
        }
    }
    let peak_meta: Vec<(f64, f64, f64)> = cands
        .iter()
        .map(|cand| {
            let energy_est = req.e_offset_kev + cand.index as f64 * req.kev_per_channel;
            let sigma_ch = sigma_ch_at(req, energy_est);
            let area_est =
                (cand.prominence * sigma_ch * (2.0 * std::f64::consts::PI).sqrt()).max(1.0);
            (energy_est, sigma_ch, area_est)
        })
        .collect();
    let fit_jobs: Vec<(usize, usize, f64, f64)> = cands
        .iter()
        .enumerate()
        .filter(|(ci, _)| fit_mask[*ci])
        .map(|(ci, cand)| (ci, cand.index, peak_meta[ci].2, peak_meta[ci].1))
        .collect();
    let mut fitted_by_ci: Vec<Option<(HypermetPeak, bool)>> = vec![None; cands.len()];
    if fit_jobs.len() <= 1 {
        for (ci, ch_idx, area_est, sigma_ch) in fit_jobs {
            fitted_by_ci[ci] = fit_local_hypermet(&counts, ch_idx, area_est, sigma_ch);
        }
    } else {
        let results: Vec<(usize, Option<(HypermetPeak, bool)>)> = std::thread::scope(|s| {
            let handles: Vec<_> = fit_jobs
                .iter()
                .map(|&(ci, ch_idx, area_est, sigma_ch)| {
                    let counts_ref = &counts;
                    s.spawn(move || {
                        (
                            ci,
                            fit_local_hypermet(counts_ref, ch_idx, area_est, sigma_ch),
                        )
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or((usize::MAX, None)))
                .collect()
        });
        for (ci, res) in results {
            if ci < fitted_by_ci.len() {
                fitted_by_ci[ci] = res;
            }
        }
    }

    let mut peak_recs: Vec<PeakRecord> = Vec::with_capacity(cands.len());
    for (ci, cand) in cands.iter().enumerate() {
        let (energy_est, sigma_ch, area_est) = peak_meta[ci];
        let fitted = fitted_by_ci[ci];
        if let Some((pk, converged)) = fitted {
            let e_kev = req.e_offset_kev + pk.center * req.kev_per_channel;
            let sig_kev = pk.sigma * req.kev_per_channel;
            let tau_kev = pk.tau * req.kev_per_channel;
            peak_recs.push(PeakRecord {
                index: cand.index,
                energy_kev: e_kev,
                height: cand.height,
                prominence: cand.prominence,
                area: pk.amp,
                sigma_kev: sig_kev,
                fwhm_kev: sig_kev * FWHM_TO_SIGMA_DENOM,
                tau_kev,
                fit_converged: converged,
            });
        } else {
            let sig_kev = sigma_ch * req.kev_per_channel;
            peak_recs.push(PeakRecord {
                index: cand.index,
                energy_kev: energy_est,
                height: cand.height,
                prominence: cand.prominence,
                area: area_est,
                sigma_kev: sig_kev,
                fwhm_kev: sig_kev * FWHM_TO_SIGMA_DENOM,
                tau_kev: sig_kev,
                fit_converged: false,
            });
        }
    }

    let observed: Vec<ObservedPeak> = peak_recs
        .iter()
        .filter(|p| p.energy_kev.is_finite() && p.area.is_finite() && p.area >= 0.0)
        .map(|p| ObservedPeak {
            energy_kev: p.energy_kev,
            area: p.area,
        })
        .collect();

    let id_opts = IdentifyOptions {
        energy_tol_kev: req.energy_tol_kev,
        missed_penalty: req.missed_penalty,
        min_strong_intensity: req.min_strong_intensity,
    };
    let idents = identify(&observed, &id_opts);
    let is_false_alarm = df_spectro::false_alarm(&idents, req.false_alarm_threshold);

    // Match each peak to the best library line (prioritizing higher-posterior isotopes).
    let peaks_json: Vec<Value> = peak_recs
        .iter()
        .map(|p| {
            let mut best: Option<(&str, LineSpec, f64, f64)> = None; // (iso, line, |dE|, posterior)
            for id in &idents {
                if let Some(spec) = find_isotope(&id.name) {
                    for &line in spec.lines {
                        let d = (line.energy - p.energy_kev).abs();
                        if d <= req.energy_tol_kev {
                            let replace = match best {
                                None => true,
                                Some((_, _, bd, bp)) => {
                                    id.posterior > bp + 0.05
                                        || ((id.posterior - bp).abs() <= 0.05 && d < bd)
                                }
                            };
                            if replace {
                                best = Some((spec.name, line, d, id.posterior));
                            }
                        }
                    }
                }
            }
            let (m_iso, m_line, m_int, m_delta) = match best {
                Some((iso, ln, _, _)) => (
                    Some(iso),
                    Some(ln.energy),
                    Some(ln.intensity),
                    Some(p.energy_kev - ln.energy),
                ),
                None => (None, None, None, None),
            };
            let e_pos = p.energy_kev.max(0.0);
            json!({
                "index": p.index,
                "energy_kev": p.energy_kev,
                "height": p.height,
                "prominence": p.prominence,
                "area": p.area,
                "sigma_kev": p.sigma_kev,
                "fwhm_kev": p.fwhm_kev,
                "tau_kev": p.tau_kev,
                "fit_converged": p.fit_converged,
                "matched_isotope": m_iso,
                "matched_line_kev": m_line,
                "matched_intensity": m_int,
                "delta_kev": m_delta,
                "compton_edge_kev": if e_pos > 0.0 { compton_edge_energy(e_pos) } else { 0.0 },
                "backscatter_kev": if e_pos > 0.0 { backscatter_energy(e_pos) } else { 0.0 },
            })
        })
        .collect();

    // Currie MDA table for every isotope in LIBRARY (primary γ line).
    let mut currie_rows: Vec<Value> = Vec::with_capacity(LIBRARY.len());
    let mut primary_mda_bq: Option<f64> = None;
    let top_iso_name = idents.first().map(|i| i.name.as_str());
    for spec in &LIBRARY {
        let main = strongest_line(spec);
        let (bg_roi, net_roi) = estimate_local_background(&counts, req, main.energy);
        let lc = currie_lc(bg_roi);
        let mda_res = currie_mda(&MdaLineInput {
            line_intensity: main.intensity,
            efficiency: req.efficiency,
            background_counts: bg_roi,
            live_time_s: req.live_time_s,
        });
        let (ld, mda_bq) = match mda_res {
            Some(r) => (r.ld_counts, r.mda_bq),
            None => (currie_ld(bg_roi), 0.0),
        };
        if top_iso_name == Some(spec.name) && mda_bq > 0.0 {
            primary_mda_bq = Some(mda_bq);
        }
        let has_matched_peak = peak_recs
            .iter()
            .any(|p| (p.energy_kev - main.energy).abs() <= req.energy_tol_kev);
        currie_rows.push(json!({
            "isotope": spec.name,
            "line_energy_kev": main.energy,
            "line_intensity": main.intensity,
            "background_counts": bg_roi,
            "net_counts": net_roi,
            "lc_counts": lc,
            "ld_counts": ld,
            "mda_bq": mda_bq,
            "detected": has_matched_peak && net_roi > lc,
        }));
    }

    // Approximate ambient dose equivalent H*(10) rate for isotopes with matched peaks.
    let mut dose_inputs: Vec<AmbientDoseItem> = Vec::new();
    for id in &idents {
        if id.matched_line_indices.is_empty() || id.posterior < 0.05 {
            continue;
        }
        let Some(spec) = find_isotope(&id.name) else {
            continue;
        };
        let mut matched_area = 0.0;
        let mut matched_yield = 0.0;
        for &li in &id.matched_line_indices {
            let line = spec.lines[li];
            if let Some(pk) = peak_recs
                .iter()
                .filter(|p| (p.energy_kev - line.energy).abs() <= req.energy_tol_kev)
                .min_by(|a, b| {
                    (a.energy_kev - line.energy)
                        .abs()
                        .total_cmp(&(b.energy_kev - line.energy).abs())
                })
            {
                matched_area += pk.area;
                matched_yield += line.intensity;
            }
        }
        if matched_area > 0.0 && matched_yield > 0.0 {
            let fluence = matched_area / (req.efficiency * req.live_time_s * req.detector_area_cm2);
            if fluence.is_finite() && fluence >= 0.0 {
                dose_inputs.push(AmbientDoseItem {
                    isotope: id.name.clone(),
                    fluence_ph_cm2_s: fluence,
                });
            }
        }
    }
    let dose_rates = ambient_dose_rate_h10(&dose_inputs).unwrap_or_default();
    let total_h10_svh: f64 = dose_rates.iter().map(|d| d.h10_svh).sum();

    // Build N42.42 document (top isotopes with matched lines or posterior >= 0.01).
    let n42_idents: Vec<N4242Identification> = idents
        .iter()
        .filter(|id| !id.matched_line_indices.is_empty() || id.posterior >= 0.01)
        .map(|id| {
            let spec = find_isotope(&id.name);
            let lines = spec
                .map(|s| {
                    id.matched_line_indices
                        .iter()
                        .filter_map(|&li| {
                            let ln = s.lines.get(li)?;
                            let area = peak_recs
                                .iter()
                                .find(|p| (p.energy_kev - ln.energy).abs() <= req.energy_tol_kev)
                                .map_or(0.0, |p| p.area);
                            Some(N4242Line {
                                energy_kev: ln.energy,
                                area,
                                intensity: ln.intensity,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            N4242Identification {
                name: id.name.clone(),
                posterior: id.posterior,
                matched_lines: id.matched_line_indices.len(),
                missed_strong: id.missed_strong,
                lines,
            }
        })
        .collect();
    let n42_doc = N4242Document {
        source: req.source_label.clone(),
        identifications: n42_idents,
        h10_svh: if total_h10_svh > 0.0 {
            Some(total_h10_svh)
        } else {
            None
        },
        mda_bq: primary_mda_bq,
    };
    let n4242_xml = export_n4242(&n42_doc);

    let idents_json: Vec<Value> = idents
        .iter()
        .map(|id| {
            let spec = find_isotope(&id.name);
            let matched_energies: Vec<f64> = spec
                .map(|s| {
                    id.matched_line_indices
                        .iter()
                        .filter_map(|&li| s.lines.get(li).map(|l| l.energy))
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "name": id.name,
                "posterior": id.posterior,
                "log_evidence": id.log_evidence,
                "matched_lines": id.matched_line_indices.len(),
                "matched_line_energies": matched_energies,
                "missed_strong": id.missed_strong,
                "total_lines": spec.map_or(0, |s| s.lines.len()),
                "half_life_years": spec.map_or(0.0, |s| s.half_life_years),
            })
        })
        .collect();

    Ok(json!({
        "mode": "analyze",
        "source": req.source_label,
        "uploaded_format": uploaded_format,
        "auto_calibration": auto_calibration,
        "seed": req.seed,
        "n_channels": n_ch,
        "live_time_s": req.live_time_s,
        "kev_per_channel": req.kev_per_channel,
        "e_offset_kev": req.e_offset_kev,
        "total_counts": total_counts,
        "energies_kev": energies_kev,
        "counts": counts,
        "smoothed": smoothed,
        "peaks": peaks_json,
        "identifications": idents_json,
        "false_alarm": is_false_alarm,
        "false_alarm_threshold": req.false_alarm_threshold,
        "currie_mda": currie_rows,
        "ambient_dose": {
            "total_h10_svh": total_h10_svh,
            "total_h10_usvh": total_h10_svh * 1.0e6,
            "items": dose_rates.iter().map(|d| json!({
                "isotope": d.isotope,
                "h10_svh": d.h10_svh,
                "h10_usvh": d.h10_svh * 1.0e6,
                "coefficient_sv_cm2": d.coefficient_sv_cm2,
            })).collect::<Vec<_>>(),
        },
        "n4242_xml": n4242_xml,
        "library": library_summary_json(),
    }))
}

fn n42_doc_to_json(doc: &N4242Document) -> Value {
    json!({
        "source": doc.source,
        "identifications": doc.identifications.iter().map(|id| json!({
            "name": id.name,
            "posterior": id.posterior,
            "matched_lines": id.matched_lines,
            "missed_strong": id.missed_strong,
            "lines": id.lines.iter().map(|l| json!({
                "energy_kev": l.energy_kev,
                "area": l.area,
                "intensity": l.intensity,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "h10_svh": doc.h10_svh,
        "mda_bq": doc.mda_bq,
    })
}

fn run_n42_import(req: &SpectroRequest) -> Result<Value, (u16, String)> {
    let doc = import_n4242(&req.xml).map_err(|e| (422u16, format!("invalid N42.42 XML: {e}")))?;
    let canonical = export_n4242(&doc);
    let roundtrip_ok = import_n4242(&canonical).ok().as_ref() == Some(&doc);
    Ok(json!({
        "mode": "n42_import",
        "document": n42_doc_to_json(&doc),
        "canonical_xml": canonical,
        "roundtrip_ok": roundtrip_ok,
    }))
}

fn run_n42_export(req: &SpectroRequest) -> Result<Value, (u16, String)> {
    let inp = req
        .document
        .as_ref()
        .ok_or_else(|| (422u16, "document is required for n42_export".to_string()))?;
    let doc = N4242Document {
        source: inp.source.clone(),
        identifications: inp
            .identifications
            .iter()
            .map(|id| N4242Identification {
                name: id.name.clone(),
                posterior: id.posterior,
                matched_lines: id.matched_lines,
                missed_strong: id.missed_strong,
                lines: id
                    .lines
                    .iter()
                    .map(|l| N4242Line {
                        energy_kev: l.energy_kev,
                        area: l.area,
                        intensity: l.intensity,
                    })
                    .collect(),
            })
            .collect(),
        h10_svh: inp.h10_svh,
        mda_bq: inp.mda_bq,
    };
    let xml = export_n4242(&doc);
    let roundtrip_ok = import_n4242(&xml).ok().as_ref() == Some(&doc);
    Ok(json!({
        "mode": "n42_export",
        "xml": xml,
        "roundtrip_ok": roundtrip_ok,
    }))
}

fn run_currie_mda(req: &SpectroRequest) -> Result<Value, (u16, String)> {
    let specs: Vec<&IsotopeSpec> = match req.isotopes.as_deref() {
        None | Some([]) => LIBRARY.iter().collect(),
        Some(isos) => isos.iter().filter_map(|n| find_isotope(n)).collect(),
    };
    let mut rows = Vec::with_capacity(specs.len());
    for spec in specs {
        let main = strongest_line(spec);
        let b = req.roi_background_counts;
        let lc = currie_lc(b);
        let ld = match req.paired_blank_counts {
            Some(blank) => currie_ld_paired(b, blank),
            None => currie_ld(b),
        };
        let denom = req.efficiency * main.intensity * req.live_time_s;
        let mda_bq = ld / denom;
        rows.push(json!({
            "isotope": spec.name,
            "line_energy_kev": main.energy,
            "line_intensity": main.intensity,
            "background_counts": b,
            "paired_blank_counts": req.paired_blank_counts,
            "lc_counts": lc,
            "ld_counts": ld,
            "mda_bq": mda_bq,
        }));
    }
    Ok(json!({
        "mode": "currie_mda",
        "efficiency": req.efficiency,
        "live_time_s": req.live_time_s,
        "paired": req.paired_blank_counts.is_some(),
        "rows": rows,
    }))
}

/// `POST /api/spectro`: validate, run, serialize. `Err((status, message))`
/// maps to the server error contract (`df_core::error_body`).
pub fn handle(body: &str) -> Result<Value, (u16, String)> {
    if !body.trim_start().starts_with('{') {
        return Err((400u16, "bad request body: expected JSON object".to_string()));
    }
    let req: SpectroRequest =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate_physical_bounds(&req).map_err(|e| (400u16, e))?;
    let pre_parsed = validate_and_prepare(&req).map_err(|e| (422u16, e))?;
    match req.mode.as_str() {
        "analyze" => run_analyze(&req, pre_parsed),
        "n42_import" => run_n42_import(&req),
        "n42_export" => run_n42_export(&req),
        "currie_mda" => run_currie_mda(&req),
        _ => unreachable!("mode validated in validate()"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_invalid_fields() {
        let mut req = SpectroRequest {
            mode: "invalid".into(),
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = SpectroRequest {
            n_channels: 10,
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = SpectroRequest {
            isotopes: Some(vec!["NoSuch-999".into()]),
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = SpectroRequest {
            sg_half: 1,
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = SpectroRequest {
            efficiency: 0.0,
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = SpectroRequest {
            mode: "n42_import".into(),
            xml: "   ".into(),
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = SpectroRequest {
            mode: "n42_export".into(),
            document: None,
            ..Default::default()
        };
        assert!(validate(&req).is_err());
    }

    #[test]
    fn handle_runs_all_four_modes() {
        for bad in ["", "{", "[]", "null", "123", "true", "\"s\""] {
            assert_eq!(handle(bad).unwrap_err().0, 400, "bad={bad}");
        }
        assert_eq!(handle(r#"{"mode":"nope"}"#).unwrap_err().0, 422);

        let an = handle("{}").expect("default analyze");
        assert_eq!(an["mode"], "analyze");
        assert!(!an["peaks"].as_array().unwrap().is_empty());
        assert_eq!(
            an["identifications"].as_array().unwrap().len(),
            LIBRARY.len()
        );
        assert_eq!(an["currie_mda"].as_array().unwrap().len(), LIBRARY.len());
        let xml = an["n4242_xml"].as_str().unwrap();

        let imp =
            handle(&json!({ "mode": "n42_import", "xml": xml }).to_string()).expect("n42_import");
        assert_eq!(imp["roundtrip_ok"], true);

        let exp = handle(
            &json!({
                "mode": "n42_export",
                "document": imp["document"],
            })
            .to_string(),
        )
        .expect("n42_export");
        assert_eq!(exp["roundtrip_ok"], true);
        assert_eq!(exp["xml"].as_str().unwrap(), xml);

        let mda = handle(
            r#"{"mode":"currie_mda","efficiency":0.05,"live_time_s":600,"roi_background_counts":100,"paired_blank_counts":100}"#,
        )
        .expect("currie_mda");
        assert_eq!(mda["paired"], true);
        assert_eq!(mda["rows"].as_array().unwrap().len(), LIBRARY.len());
    }

    #[test]
    fn spectrum_text_parses_ortec_spe_amptek_mca_and_csv() {
        // Generate synthetic Cs-137 1024-channel spectrum at 1.0 keV/ch (peak at ch 662)
        let mut counts = vec![50.0; 1024];
        for (ch, slot) in counts.iter_mut().enumerate() {
            let d = ch as f64 - 661.7;
            *slot += 6000.0 * (-0.5 * (d / 4.0).powi(2)).exp();
        }

        // 1. ORTEC .spe with $ENER_FIT and $DATA
        let mut spe = String::from("$SPEC_ID:\nLab Cs-137\n$ENER_FIT:\n0.0 1.0\n$DATA:\n0 1023\n");
        for &c in &counts {
            spe.push_str(&format!("{}\n", c.round() as u64));
        }
        let out_spe = handle(
            &json!({
                "mode": "analyze",
                "spectrum_text": spe,
                "source_label": "lab_cs137.spe"
            })
            .to_string(),
        )
        .expect("ORTEC .spe analyze");
        assert_eq!(out_spe["uploaded_format"], "ortec_spe");
        assert_eq!(out_spe["n_channels"], 1024);
        assert_eq!(out_spe["identifications"][0]["name"], "Cs-137");

        // 2. Amptek .mca with <<DATA>> .. <<END>>
        let mut mca = String::from("<<PMCA SPECTRUM>>\n<<DATA>>\n");
        for &c in &counts {
            mca.push_str(&format!("{}\n", c.round() as u64));
        }
        mca.push_str("<<END>>\n");
        let out_mca = handle(
            &json!({
                "mode": "analyze",
                "spectrum_text": mca,
                "kev_per_channel": 1.0
            })
            .to_string(),
        )
        .expect("Amptek .mca analyze");
        assert_eq!(out_mca["uploaded_format"], "amptek_mca");
        assert_eq!(out_mca["identifications"][0]["name"], "Cs-137");

        // 3. 2-column energy,counts CSV
        let mut csv = String::from("energy_kev,counts\n");
        for (ch, &c) in counts.iter().enumerate() {
            csv.push_str(&format!("{:.2},{:.1}\n", ch as f64, c));
        }
        let out_csv = handle(&json!({ "mode": "analyze", "spectrum_text": csv }).to_string())
            .expect("CSV analyze");
        assert_eq!(out_csv["uploaded_format"], "csv");
        assert_eq!(out_csv["identifications"][0]["name"], "Cs-137");

        // 4. Rejects too-short / empty spectrum text
        assert!(handle(r#"{"mode":"analyze","spectrum_text":"1\n2\n3\n"}"#).is_err());
    }

    fn encode_b64_test(data: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b0 = chunk[0];
            let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
            out.push(TABLE[(b0 >> 2) as usize] as char);
            out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
            if chunk.len() > 1 {
                out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[(b2 & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    #[test]
    fn binary_ortec_chn_and_auto_calibration_recover_isotopes() {
        // Build a synthetic Cs-137 + Co-60 spectrum with true offset=-12.5 keV, slope=1.15 keV/ch
        let true_off = -12.5_f64;
        let true_slope = 1.15_f64;
        let n_ch = 2048usize;
        let mut counts = vec![40u32; n_ch];
        for &(e_kev, amp) in &[(661.657, 8000.0), (1173.228, 5200.0), (1332.492, 4800.0)] {
            let ch_c = (e_kev - true_off) / true_slope;
            for (ch, slot) in counts.iter_mut().enumerate() {
                let d = ch as f64 - ch_c;
                *slot += (amp * (-0.5 * (d / 3.5).powi(2)).exp()).round() as u32;
            }
        }

        // Pack into binary ORTEC .chn (32-byte header + u32 LE channels + 512-byte -102 trailer)
        let mut chn = vec![0u8; 32 + n_ch * 4 + 512];
        chn[0..2].copy_from_slice(&(-1i16).to_le_bytes());
        chn[8..12].copy_from_slice(&(15000u32).to_le_bytes()); // 300 s real time
        chn[12..16].copy_from_slice(&(12000u32).to_le_bytes()); // 240 s live time
        chn[30..32].copy_from_slice(&(n_ch as u16).to_le_bytes());
        for (i, &c) in counts.iter().enumerate() {
            chn[32 + i * 4..36 + i * 4].copy_from_slice(&c.to_le_bytes());
        }
        // Trailer with -102 magic and true calibration
        let t0 = 32 + n_ch * 4;
        chn[t0..t0 + 2].copy_from_slice(&(-102i16).to_le_bytes());
        chn[t0 + 4..t0 + 8].copy_from_slice(&(true_off as f32).to_le_bytes());
        chn[t0 + 8..t0 + 12].copy_from_slice(&(true_slope as f32).to_le_bytes());

        let b64_with_trailer = encode_b64_test(&chn);
        let res = handle(
            &json!({
                "mode": "analyze",
                "spectrum_b64": b64_with_trailer,
                "source_label": "maestro_test.chn"
            })
            .to_string(),
        )
        .expect("ORTEC .chn with trailer");
        assert_eq!(res["uploaded_format"], "ortec_chn");
        assert!((res["e_offset_kev"].as_f64().unwrap() - true_off).abs() < 1e-3);
        assert!((res["kev_per_channel"].as_f64().unwrap() - true_slope).abs() < 1e-3);

        // Now strip trailer so the .chn is UNCALIBRATED, and run auto_calibrate with wrong initial slope!
        let b64_uncal = encode_b64_test(&chn[..t0]);
        let cal_res = handle(
            &json!({
                "mode": "analyze",
                "spectrum_b64": b64_uncal,
                "kev_per_channel": 0.73,
                "e_offset_kev": 0.0,
                "auto_calibrate": true,
                "cal_isotopes": ["Cs-137", "Co-60"]
            })
            .to_string(),
        )
        .expect("uncalibrated .chn with auto_calibrate");
        let ac = &cal_res["auto_calibration"];
        assert!(ac.is_object(), "auto_calibration object expected");
        let fit_off = ac["e_offset_kev"].as_f64().unwrap();
        let fit_slope = ac["kev_per_channel"].as_f64().unwrap();
        let r2 = ac["r2"].as_f64().unwrap();
        assert!(
            (fit_off - true_off).abs() < 3.0,
            "offset recovery {fit_off} vs {true_off}"
        );
        assert!(
            (fit_slope - true_slope).abs() / true_slope < 0.005,
            "slope recovery {fit_slope} vs {true_slope}"
        );
        assert!(r2 > 0.9999, "R^2 should exceed 0.9999, got {r2}");
        assert_eq!(ac["matched_points"].as_array().unwrap().len(), 3);

        // Reject corrupt / bad magic .chn
        assert!(handle(
            &json!({ "mode": "analyze", "spectrum_b64": encode_b64_test(&[0u8; 64]) }).to_string()
        )
        .is_err());

        // Support 16384-channel HPGe ORTEC DSPEC-PRO .chn files (real-world Maestro length)
        let n16k = 16_384usize;
        let mut chn16 = vec![0u8; 32 + n16k * 4 + 512];
        chn16[0..2].copy_from_slice(&(-1i16).to_le_bytes());
        chn16[8..12].copy_from_slice(&(90_000u32).to_le_bytes()); // 1800 s real time
        chn16[12..16].copy_from_slice(&(89_000u32).to_le_bytes()); // 1780 s live time
        chn16[30..32].copy_from_slice(&(n16k as u16).to_le_bytes());
        let pk_ch = 4454usize; // ~661.7 keV at 0.14855 keV/ch
        for i in (pk_ch - 10)..=(pk_ch + 10) {
            let d = i as f64 - pk_ch as f64;
            let c = (10.0 + 4000.0 * (-0.5 * (d / 2.2).powi(2)).exp()).round() as u32;
            chn16[32 + i * 4..36 + i * 4].copy_from_slice(&c.to_le_bytes());
        }
        let t16 = 32 + n16k * 4;
        chn16[t16..t16 + 2].copy_from_slice(&(-102i16).to_le_bytes());
        chn16[t16 + 4..t16 + 8].copy_from_slice(&(0.07f32).to_le_bytes());
        chn16[t16 + 8..t16 + 12].copy_from_slice(&(0.148_55f32).to_le_bytes());
        let parsed16 = parse_ortec_chn(&chn16).expect("16384-channel ORTEC .chn");
        assert_eq!(parsed16.counts.len(), 16_384);
        assert!((parsed16.live_time_s.unwrap() - 1780.0).abs() < 1e-6);
        assert!((parsed16.kev_per_channel.unwrap() - 0.148_55).abs() < 1e-4);
    }

    #[test]
    fn parallel_hypermet_matches_sequential_fits_bit_for_bit() {
        let res = handle(r#"{"mode":"analyze","seed":42,"fit_hypermet":true}"#).unwrap();
        let counts: Vec<f64> = res["counts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        let req = SpectroRequest::default();
        let peaks = res["peaks"].as_array().unwrap();
        assert!(peaks.len() >= 2, "expected multiple peaks for Cs-137+Co-60");
        for p in peaks {
            let idx = p["index"].as_u64().unwrap() as usize;
            let prom = p["prominence"].as_f64().unwrap();
            let energy_est = req.e_offset_kev + idx as f64 * req.kev_per_channel;
            let sigma_ch = sigma_ch_at(&req, energy_est);
            let area_est = (prom * sigma_ch * (2.0 * std::f64::consts::PI).sqrt()).max(1.0);
            if let Some((pk, converged)) = fit_local_hypermet(&counts, idx, area_est, sigma_ch) {
                assert_eq!(p["fit_converged"].as_bool().unwrap(), converged);
                assert_eq!(p["area"].as_f64().unwrap().to_bits(), pk.amp.to_bits());
                assert_eq!(
                    p["energy_kev"].as_f64().unwrap().to_bits(),
                    (req.e_offset_kev + pk.center * req.kev_per_channel).to_bits()
                );
                assert_eq!(
                    p["sigma_kev"].as_f64().unwrap().to_bits(),
                    (pk.sigma * req.kev_per_channel).to_bits()
                );
            }
        }
    }
}
