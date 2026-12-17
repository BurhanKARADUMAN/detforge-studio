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
/// Maximum channel count for spectral analysis.
pub const MAX_CHANNELS: usize = 4_096;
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

/// Validate every field for the selected mode; error messages name the offending field.
pub fn validate(req: &SpectroRequest) -> Result<(), String> {
    if !MODES.contains(&req.mode.as_str()) {
        return Err(format!("mode '{}' is not one of {MODES:?}", req.mode));
    }
    match req.mode.as_str() {
        "analyze" => {
            if req.source_label.len() > 256 {
                return Err("source_label exceeds 256 bytes".to_string());
            }
            let effective_channels = if let Some(ref c) = req.counts {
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
            finite_pos_le(req.kev_per_channel, 100.0, "kev_per_channel")?;
            finite_in(req.e_offset_kev, -1_000.0, 1_000.0, "e_offset_kev")?;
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
            finite_pos_le(req.energy_tol_kev, 100.0, "energy_tol_kev")?;
            finite_in(req.missed_penalty, 0.0, 50.0, "missed_penalty")?;
            finite_in(req.min_strong_intensity, 0.0, 1.0, "min_strong_intensity")?;
            finite_pos_le(req.false_alarm_threshold, 1.0, "false_alarm_threshold")?;
            finite_pos_le(req.efficiency, 1.0, "efficiency")?;
            finite_pos_le(req.live_time_s, 1.0e8, "live_time_s")?;
            finite_pos_le(req.detector_area_cm2, 1.0e6, "detector_area_cm2")?;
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
            finite_pos_le(req.efficiency, 1.0, "efficiency")?;
            finite_pos_le(req.live_time_s, 1.0e8, "live_time_s")?;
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
    Ok(())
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
    let half_win = (6.0 * sigma_ch).ceil().max(10.0) as usize;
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

fn run_analyze(req: &SpectroRequest) -> Result<Value, (u16, String)> {
    let counts: Vec<f64> = if let Some(ref user_counts) = req.counts {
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

    let mut peak_recs: Vec<PeakRecord> = Vec::with_capacity(cands.len());
    for (ci, cand) in cands.iter().enumerate() {
        let energy_est = req.e_offset_kev + cand.index as f64 * req.kev_per_channel;
        let sigma_ch = sigma_ch_at(req, energy_est);
        let area_est = (cand.prominence * sigma_ch * (2.0 * std::f64::consts::PI).sqrt()).max(1.0);
        let fitted = if req.fit_hypermet && fit_indices.contains(&ci) {
            fit_local_hypermet(&counts, cand.index, area_est, sigma_ch)
        } else {
            None
        };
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
        "seed": req.seed,
        "n_channels": n_ch,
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
    let raw: Value =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    if !raw.is_object() {
        return Err((400u16, "bad request body: expected JSON object".to_string()));
    }
    let req: SpectroRequest =
        serde_json::from_value(raw).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;
    match req.mode.as_str() {
        "analyze" => run_analyze(&req),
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
}
