//! Measurement vs simulation comparison: photopeak alignment, explicit normalization modes,
//! conservative count-preserving rebinning across differing bin widths, photopeak position /
//! FWHM / resolution differences, χ²/ndf (counting statistics and optional user uncertainties),
//! binned Kolmogorov–Smirnov, residuals, waveform comparison, and report files.

use crate::fit::fit_peak;
use crate::measurement::{
    edges_from_centers, validate_bin_edges, validate_uncertainties, MeasuredDataset, Measurement,
    Spectrum, Waveform,
};
use df_core::peak::FWHM_FACTOR;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

/// Amplitude normalization applied to the simulation before computing residuals and χ²/ndf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalizationMode {
    /// No amplitude scaling (`norm = 1.0`, 0 free parameters).
    None,
    /// Scale simulation so total area (integral / counts) matches measured in window (1 free parameter).
    #[default]
    Area,
    /// Scale simulation so peak height matches measured in window (1 free parameter).
    Peak,
    /// Scale simulation by `meas_live_time_s / sim_live_time_s` (0 free parameters).
    LiveTime,
    /// Weighted least-squares scale factor `c` minimizing the reported
    /// `χ²(c) = Σ (m_i − c·s_i)² / σ_i²(c)` using the active uncertainty model's exact per-bin
    /// variances `σ_i²` (closed-form when `σ_i` is independent of `c`, exact 1D minimization when
    /// `σ_i²` depends on `c`; 1 free parameter).
    LeastSquares,
}

impl NormalizationMode {
    /// Number of free parameters consumed by this normalization mode.
    pub fn free_params(self) -> usize {
        match self {
            NormalizationMode::None | NormalizationMode::LiveTime => 0,
            NormalizationMode::Area | NormalizationMode::Peak | NormalizationMode::LeastSquares => {
                1
            }
        }
    }

    fn describe_base(self, norm: f64) -> String {
        match self {
            NormalizationMode::None => {
                format!("none (unnormalized, norm={norm:.6}, 0 free params)")
            }
            NormalizationMode::Area => {
                format!("area (integral matched in window, norm={norm:.6}, 1 free param)")
            }
            NormalizationMode::Peak => {
                format!("peak (maximum amplitude matched in window, norm={norm:.6}, 1 free param)")
            }
            NormalizationMode::LiveTime => {
                format!("live_time (meas/sim live-time ratio, norm={norm:.6}, 0 free params)")
            }
            NormalizationMode::LeastSquares => {
                format!(
                    "least_squares (weighted χ²-minimizing scale factor, norm={norm:.6}, 1 free param)"
                )
            }
        }
    }

    /// Explicit human-readable statement of the normalization applied.
    pub fn describe(self, norm: f64, axis_aligned: bool, scale: f64) -> String {
        let base = self.describe_base(norm);
        if axis_aligned {
            format!("{base}; axis_aligned (photopeak scale={scale:.6}, +1 free param)")
        } else {
            format!("{base}; axis_fixed (scale={scale:.6})")
        }
    }

    /// Explicit human-readable statement of the normalization and additive time shift applied
    /// to waveforms (`t_aligned = t_sim + shift`).
    pub fn describe_shifted(self, norm: f64, axis_aligned: bool, shift: f64) -> String {
        let base = self.describe_base(norm);
        if axis_aligned {
            format!("{base}; axis_aligned (time shift={shift:+.6} ns, +1 free param)")
        } else {
            format!("{base}; axis_fixed (time shift={shift:+.6} ns)")
        }
    }
}

/// Requested uncertainty weighting policy for χ²/ndf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UncertaintyMode {
    /// Spectra: counting statistics when no user uncertainty is given, else quadrature sum
    /// `σ_stat² + σ_user²`. Waveforms: user uncertainty when given, else estimated baseline noise.
    #[default]
    Auto,
    /// Counting statistics (Poisson) only: `σ_i² = m_i + norm² · Var(s_i)`.
    CountingStatistics,
    /// User-supplied per-bin 1σ uncertainties only: `σ_i² = σ_user,i²`.
    UserOnly,
    /// Quadrature combination of counting statistics and user uncertainty:
    /// `σ_i² = m_i + norm² · Var(s_i) + σ_user,i²`.
    CombinedQuadrature,
}

/// Concrete uncertainty model actually used to compute `chi2`, `ndf`, `sigma`, and `pull`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UncertaintyModel {
    CountingStatistics,
    UserOnly,
    CombinedQuadrature,
    EstimatedNoise,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompareOptions {
    /// Scale the simulated axis so both photopeaks coincide (different gains/calibrations).
    pub align_photopeak: bool,
    /// Comparison window in measured x units; default [0.05, 1.3] × measured photopeak for
    /// event-list `compare`, or full measured range for binned/waveform comparisons.
    pub window: Option<(f64, f64)>,
    /// Half width of the photopeak fit window relative to the peak position.
    pub peak_half_width: f64,
    /// Measured photopeak position guess (x units); automatic when None.
    pub peak_guess: Option<f64>,
    /// Amplitude normalization mode (default: `NormalizationMode::Area`).
    pub normalization: NormalizationMode,
    /// Uncertainty weighting policy (default: `UncertaintyMode::Auto`).
    pub uncertainty_mode: UncertaintyMode,
    /// Optional per-bin (or per-sample) 1σ user uncertainties.
    pub user_uncertainty: Option<Vec<f64>>,
    /// Extra externally fitted free parameters to subtract from `ndf`.
    pub extra_free_params: usize,
    /// Simulated live time [s], required when `normalization == NormalizationMode::LiveTime`.
    pub sim_live_time_s: Option<f64>,
}

impl Default for CompareOptions {
    fn default() -> Self {
        CompareOptions {
            align_photopeak: true,
            window: None,
            peak_half_width: 0.15,
            peak_guess: None,
            normalization: NormalizationMode::Area,
            uncertainty_mode: UncertaintyMode::Auto,
            user_uncertainty: None,
            extra_free_params: 0,
            sim_live_time_s: None,
        }
    }
}

/// Method used to estimate a [`Peak`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeakEstimationMethod {
    /// 5-parameter Gaussian + linear background Levenberg–Marquardt fit.
    GaussianFit,
    /// Direct non-parametric 3-point parabolic vertex + linear half-maximum crossings
    /// (primary estimator for waveforms).
    Direct,
    /// Direct non-parametric fallback used when a Gaussian fit was unavailable or failed.
    DirectFallback,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Peak {
    pub position: f64,
    pub position_err: f64,
    pub sigma: f64,
    pub fwhm: f64,
    /// Relative resolution `100 · FWHM / |position|` [%] for energy/charge spectra;
    /// `None` for time-domain waveforms where `t_peak` depends on an arbitrary trigger offset.
    pub resolution_pct: Option<f64>,
    pub chi2_ndf: f64,
    /// Estimator that produced this peak (`gaussian_fit`, `direct`, or `direct_fallback`).
    pub method: PeakEstimationMethod,
    /// True when direct non-parametric estimation was used as a fallback instead of a Gaussian fit.
    pub used_fallback: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    pub x_unit: String,
    /// Simulated value × scale + axis_shift = measured axis (1 without multiplicative alignment).
    pub scale: f64,
    /// Additive axis shift Δx applied to the simulated axis (0 for spectra; Δt in ns for
    /// peak-aligned waveforms).
    pub axis_shift: f64,
    /// Simulated counts × norm = normalized simulation in the window.
    pub norm: f64,
    /// Explicit normalization mode used.
    pub normalization: NormalizationMode,
    /// Human-readable description of the normalization and axis scaling used.
    pub normalization_description: String,
    /// Concrete uncertainty model used for `chi2`, `ndf`, `sigma`, and `pull`.
    pub uncertainty_model: UncertaintyModel,
    pub window: (f64, f64),
    pub measured_peak: Option<Peak>,
    pub simulated_peak: Option<Peak>,
    /// Absolute peak position difference `meas − sim` (same sign rule as `residuals`/`pull`) in `x_unit` (after scaling).
    pub d_position: Option<f64>,
    /// (meas − sim) / meas of the photopeak position after scaling [%] (0 if aligned).
    pub d_position_pct: Option<f64>,
    /// Absolute FWHM difference `meas − sim` in `x_unit` (after scaling).
    pub d_fwhm: Option<f64>,
    /// Measured − simulated resolution [percentage points] (same sign rule as `residuals`).
    pub d_resolution_pp: Option<f64>,
    pub chi2: f64,
    pub ndf: usize,
    pub chi2_ndf: f64,
    /// Pure counting-statistics χ² (for spectra, `None` for waveforms).
    pub chi2_stat: Option<f64>,
    /// Pure counting-statistics χ²/ndf (for spectra, `None` for waveforms).
    pub chi2_ndf_stat: Option<f64>,
    /// Number of active bins/samples contributing to χ².
    pub used_bins: usize,
    /// Total free parameters subtracted from `used_bins` to obtain `ndf`.
    pub n_free_params: usize,
    pub ks_d: f64,
    pub ks_p: f64,
    pub n_measured: f64,
    pub n_simulated: usize,
    pub x: Vec<f64>,
    pub measured: Vec<f64>,
    pub simulated: Vec<f64>,
    /// Raw residuals `meas − sim` per bin (0 outside the window).
    pub residuals: Vec<f64>,
    /// Per-bin 1σ uncertainty used for `chi2` and `pull` (0 outside window or skipped bins).
    pub sigma: Vec<f64>,
    /// Normalized residuals `(meas − sim) / σ` per bin (0 outside the window or for skipped bins).
    pub pull: Vec<f64>,
    /// Diagnostic warnings emitted during comparison (e.g. non-pre-pulse waveform baseline for
    /// `EstimatedNoise`, or ignored inter-bin covariance after conservative rebinning).
    pub warnings: Vec<String>,
}

/// Simulated reference accepted by [`compare_measured`].
#[derive(Debug, Clone)]
pub enum SimulatedReference<'a> {
    /// Per-event simulated values to histogram onto measured bins.
    Events(&'a [f64]),
    /// Binned simulated spectrum (supports arbitrary / differing bin widths via conservative rebinning).
    BinnedSpectrum {
        x: &'a [f64],
        counts: &'a [f64],
        bin_edges: Option<&'a [f64]>,
        live_time_s: Option<f64>,
    },
    /// Simulated waveform sampled at `t_ns` with amplitudes `values`.
    Waveform { t_ns: &'a [f64], values: &'a [f64] },
}

fn validate_compare_options(opts: &CompareOptions, n: usize) -> Result<(), String> {
    if let Some((w0, w1)) = opts.window {
        if !w0.is_finite() || !w1.is_finite() || w1 <= w0 {
            return Err(format!("invalid comparison window ({w0}, {w1})"));
        }
    }
    if !opts.peak_half_width.is_finite()
        || opts.peak_half_width <= 0.0
        || opts.peak_half_width >= 1.0
    {
        return Err(format!(
            "peak_half_width must be finite in (0, 1), got {}",
            opts.peak_half_width
        ));
    }
    if let Some(g) = opts.peak_guess {
        if !g.is_finite() {
            return Err(format!("peak_guess must be finite, got {g}"));
        }
    }
    if let Some(u) = &opts.user_uncertainty {
        validate_uncertainties(u, n)?;
    }
    if let Some(lt) = opts.sim_live_time_s {
        if !lt.is_finite() || lt <= 0.0 {
            return Err(format!(
                "sim_live_time_s must be finite and positive, got {lt}"
            ));
        }
    }
    Ok(())
}

fn peak_from(x: &[f64], y: &[f64], guess: f64, hw: f64) -> Option<Peak> {
    let r = fit_peak(x, y, guess * (1.0 - hw), guess * (1.0 + hw))?;
    let (mu, s) = (r.params[1], r.params[2]);
    if !mu.is_finite() || !s.is_finite() || s <= 0.0 {
        return None;
    }
    let fwhm = FWHM_FACTOR * s;
    Some(Peak {
        position: mu,
        position_err: r.errors[1],
        sigma: s,
        fwhm,
        resolution_pct: (mu.abs() > 1e-12).then(|| 100.0 * fwhm / mu),
        chi2_ndf: if r.ndf > 0 {
            r.chi2 / r.ndf as f64
        } else {
            f64::NAN
        },
        method: PeakEstimationMethod::GaussianFit,
        used_fallback: false,
    })
}

fn estimate_spectrum_peak(x: &[f64], y: &[f64], guess: Option<f64>, hw: f64) -> Option<Peak> {
    if let Some(p) = guess.and_then(|g| peak_from(x, y, g, hw)) {
        return Some(p);
    }
    estimate_peak_direct(x, y, false).map(|mut p| {
        p.method = PeakEstimationMethod::DirectFallback;
        p.used_fallback = true;
        p
    })
}

/// Direct non-parametric peak position (3-point parabolic vertex) and FWHM (linearly interpolated
/// half-maximum crossings) estimator. Used as a fallback when too few bins exist for a 5-parameter
/// Gaussian LM fit (small hand-calculable spectra) and for waveforms.
///
/// In waveform mode (`allow_negative_pulse == true`), `resolution_pct` is `None` because
/// `FWHM / t_peak` is unphysical in the time domain (arbitrary trigger offset).
pub fn estimate_peak_direct(x: &[f64], y: &[f64], allow_negative_pulse: bool) -> Option<Peak> {
    let n = x.len();
    if n < 3 || n != y.len() {
        return None;
    }
    if x.iter().any(|v| !v.is_finite()) || y.iter().any(|v| !v.is_finite()) {
        return None;
    }

    let work: Vec<f64> = if allow_negative_pulse {
        let bl_n = (n / 10).clamp(1, 8);
        let bl = if n >= 8 {
            y[..bl_n].iter().sum::<f64>() / bl_n as f64
        } else {
            y[0]
        };
        let centered: Vec<f64> = y.iter().map(|&v| v - bl).collect();
        let min_v = centered.iter().copied().fold(0.0_f64, f64::min);
        let max_v = centered.iter().copied().fold(0.0_f64, f64::max);
        let sign = if min_v.abs() > max_v.abs() { -1.0 } else { 1.0 };
        centered.into_iter().map(|v| v * sign).collect()
    } else {
        y.to_vec()
    };

    let (imax, &ymax) = work.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    if !ymax.is_finite() || ymax <= 0.0 {
        return None;
    }

    // 3-point parabolic vertex around imax (handles both uniform and non-uniform x spacing).
    let pos = if imax > 0 && imax + 1 < n {
        let (x0, x1, x2) = (x[imax - 1], x[imax], x[imax + 1]);
        let (y0, y1, y2) = (work[imax - 1], work[imax], work[imax + 1]);
        let num = (x1 - x0).powi(2) * (y1 - y2) - (x1 - x2).powi(2) * (y1 - y0);
        let den = (x1 - x0) * (y1 - y2) - (x1 - x2) * (y1 - y0);
        if den.abs() > 1e-12 {
            let xv = x1 - 0.5 * num / den;
            if xv.is_finite() && xv >= x0 && xv <= x2 {
                xv
            } else {
                x1
            }
        } else {
            x1
        }
    } else {
        x[imax]
    };

    let half = 0.5 * ymax;
    let mut x_left = None;
    for i in (1..=imax).rev() {
        if work[i - 1] <= half && work[i] >= half {
            let dy = work[i] - work[i - 1];
            x_left = Some(if dy.abs() > 1e-12 {
                x[i - 1] + (half - work[i - 1]) / dy * (x[i] - x[i - 1])
            } else {
                x[i]
            });
            break;
        }
    }
    let mut x_right = None;
    for i in imax..(n - 1) {
        if work[i] >= half && work[i + 1] <= half {
            let dy = work[i + 1] - work[i];
            x_right = Some(if dy.abs() > 1e-12 {
                x[i] + (half - work[i]) / dy * (x[i + 1] - x[i])
            } else {
                x[i]
            });
            break;
        }
    }
    let (xl, xr) = (x_left?, x_right?);
    let fwhm = xr - xl;
    if !fwhm.is_finite() || fwhm <= 0.0 {
        return None;
    }
    let sigma = fwhm / FWHM_FACTOR;
    let resolution_pct = if allow_negative_pulse {
        None
    } else {
        (pos.abs() > 1e-12).then(|| 100.0 * fwhm / pos.abs())
    };
    Some(Peak {
        position: pos,
        position_err: 0.0,
        sigma,
        fwhm,
        resolution_pct,
        chi2_ndf: f64::NAN,
        method: PeakEstimationMethod::Direct,
        used_fallback: false,
    })
}

/// Photopeak guess: the rightmost local maximum (3-bin smoothed, ±3 bins) above 10 % of the
/// highest bin beyond `skip` × x_max. The photopeak is the highest-energy prominent peak; the
/// tallest bin is often the low-energy continuum or noise edge.
fn photopeak_guess(x: &[f64], y: &[f64], skip: f64) -> Option<f64> {
    let n = x.len();
    if n == 0 || n != y.len() {
        return None;
    }
    let xmax = x.iter().copied().fold(f64::MIN, f64::max);
    let sm: Vec<f64> = (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(1), (i + 1).min(n - 1));
            y[a..=b].iter().sum::<f64>() / (b - a + 1) as f64
        })
        .collect();
    let top = (0..n)
        .filter(|&i| x[i] > skip * xmax)
        .map(|i| sm[i])
        .fold(0.0, f64::max);
    if top <= 0.0 {
        return None;
    }
    (0..n)
        .rev()
        .find(|&i| {
            x[i] > skip * xmax
                && sm[i] >= 0.1 * top
                && (i.saturating_sub(3)..=(i + 3).min(n - 1)).all(|j| sm[j] <= sm[i])
        })
        .map(|i| x[i])
}

/// Kolmogorov distribution tail Q(λ) = 2 Σ (−1)^{k−1} e^{−2k²λ²}.
fn kolmogorov_q(lambda: f64) -> f64 {
    if !lambda.is_finite() {
        return 0.0;
    }
    if lambda < 0.2 {
        return 1.0;
    }
    let s: f64 = (1..=100)
        .map(|k| {
            let k = k as f64;
            (if k as i64 % 2 == 1 { 1.0 } else { -1.0 }) * (-2.0 * k * k * lambda * lambda).exp()
        })
        .sum();
    (2.0 * s).clamp(0.0, 1.0)
}

/// Conservatively rebins `src_counts` defined on bin edges `src_edges` onto destination bin edges
/// `dst_edges` using exact overlap-fraction integration (assuming uniform density within each
/// source bin).
///
/// Returns `(rebinned_counts, rebinned_poisson_variance)` where:
/// - `out[i] = Σ_j f_{i,j} · src_counts[j]` (strictly conserves total counts inside the overlap)
/// - `var[i] = Σ_j f_{i,j}² · src_counts[j]` (propagated diagonal Poisson variance; off-diagonal
///   inter-bin covariance `Cov(out[i], out[i']) = Σ_j f_{i,j} f_{i',j} src_counts[j]` is non-zero
///   whenever a source bin splits across multiple destination bins and is ignored in diagonal χ²).
pub fn rebin_conservative(
    src_edges: &[f64],
    src_counts: &[f64],
    dst_edges: &[f64],
) -> Result<(Vec<f64>, Vec<f64>), String> {
    let (out, out_var, _) = rebin_conservative_inner(src_edges, src_counts, dst_edges, None)?;
    Ok((out, out_var))
}

fn rebin_conservative_inner(
    src_edges: &[f64],
    src_counts: &[f64],
    dst_edges: &[f64],
    active_dst: Option<&[bool]>,
) -> Result<(Vec<f64>, Vec<f64>, bool), String> {
    if src_counts.is_empty() {
        return Err("rebin_conservative: source histogram is empty".into());
    }
    validate_bin_edges(src_edges, src_counts.len())
        .map_err(|e| format!("rebin_conservative source: {e}"))?;
    if dst_edges.len() < 2 {
        return Err("rebin_conservative: destination needs at least 2 edges (1 bin)".into());
    }
    let n = dst_edges.len() - 1;
    validate_bin_edges(dst_edges, n).map_err(|e| format!("rebin_conservative destination: {e}"))?;
    for (j, &c) in src_counts.iter().enumerate() {
        if !c.is_finite() {
            return Err(format!(
                "rebin_conservative: source count[{j}] is not finite ({c})"
            ));
        }
        if c < 0.0 {
            return Err(format!(
                "rebin_conservative: source count[{j}] is negative ({c})"
            ));
        }
    }

    let m = src_counts.len();
    let mut out = vec![0.0; n];
    let mut out_var = vec![0.0; n];
    let mut src_dst_hits = vec![0usize; m];
    let mut j_start = 0usize;
    for i in 0..n {
        let dl = dst_edges[i];
        let dr = dst_edges[i + 1];
        let dst_active = active_dst.is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
        while j_start < m && src_edges[j_start + 1] <= dl {
            j_start += 1;
        }
        let mut j = j_start;
        while j < m && src_edges[j] < dr {
            let sl = src_edges[j];
            let sr = src_edges[j + 1];
            let ov = (dr.min(sr) - dl.max(sl)).max(0.0);
            if ov > 0.0 {
                let frac = ov / (sr - sl);
                out[i] += frac * src_counts[j];
                out_var[i] += frac * frac * src_counts[j];
                if dst_active && frac > 1e-12 {
                    src_dst_hits[j] += 1;
                }
            }
            j += 1;
        }
    }
    let has_interbin_covariance = src_dst_hits
        .iter()
        .zip(src_counts.iter())
        .any(|(&hits, &c)| hits >= 2 && c > 0.0);
    Ok((out, out_var, has_interbin_covariance))
}

fn resolve_spectrum_uncertainty_model(
    mode: UncertaintyMode,
    has_user: bool,
) -> Result<UncertaintyModel, String> {
    match (mode, has_user) {
        (UncertaintyMode::Auto, false) | (UncertaintyMode::CountingStatistics, _) => {
            Ok(UncertaintyModel::CountingStatistics)
        }
        (UncertaintyMode::Auto, true) | (UncertaintyMode::CombinedQuadrature, true) => {
            Ok(UncertaintyModel::CombinedQuadrature)
        }
        (UncertaintyMode::UserOnly, true) => Ok(UncertaintyModel::UserOnly),
        (UncertaintyMode::UserOnly, false) | (UncertaintyMode::CombinedQuadrature, false) => {
            Err("selected uncertainty mode requires per-bin user_uncertainty values".into())
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct OverflowTerm {
    meas: f64,
    sim: f64,
    sim_var: f64,
    user_var: f64,
}

/// Finds `c > 0` minimizing `χ²(c) = Σ (m_k − c·s_k)² / (m_k + c²·v_k + u_k²)`
/// over all active terms `(m_k, s_k, v_k, u_k²)`.
fn solve_weighted_least_squares_scale(terms: &[(f64, f64, f64, f64)]) -> Result<f64, String> {
    let mut c_min_pos = f64::INFINITY;
    let mut c_max = 0.0_f64;
    let mut has_zero_m_weighted = false;
    let mut has_sim_var = false;

    for &(m, s, v, u2) in terms {
        if s > 0.0 {
            if v > 0.0 {
                has_sim_var = true;
            }
            if m > 0.0 {
                let r = m / s;
                c_min_pos = c_min_pos.min(r);
                c_max = c_max.max(r);
            } else if u2 > 0.0 {
                has_zero_m_weighted = true;
            }
        }
    }
    if !c_min_pos.is_finite() || c_max <= 0.0 {
        return Err(
            "least_squares normalization requires positive overlap between measured and simulated counts"
                .into(),
        );
    }

    // Closed-form when variances `m_k + u_k²` do not depend on `c`.
    if !has_sim_var {
        let (mut num, mut den) = (0.0, 0.0);
        for &(m, s, _, u2) in terms {
            let var = m + u2;
            if var > 0.0 {
                let w = 1.0 / var;
                num += w * m * s;
                den += w * s * s;
            }
        }
        if den <= 0.0 || num <= 0.0 {
            return Err(
                "least_squares normalization requires positive overlap between measured and simulated counts"
                    .into(),
            );
        }
        return Ok(num / den);
    }

    if !has_zero_m_weighted && (c_max - c_min_pos) <= 1e-15 * c_max {
        return Ok(c_max);
    }

    let chi2_of = |c: f64| -> f64 {
        let mut sum = 0.0;
        for &(m, s, v, u2) in terms {
            let var = m + c * c * v + u2;
            if var > 0.0 {
                let d = m - c * s;
                sum += d * d / var;
            }
        }
        sum
    };

    // Exact analytic derivative:
    // d/dc [(m - c*s)^2 / (a + c^2*v)] = -2*(m - c*s)*(s*a + m*v*c) / (a + c^2*v)^2, a = m + u^2.
    let dchi2_of = |c: f64| -> f64 {
        let mut sum = 0.0;
        for &(m, s, v, u2) in terms {
            let a = m + u2;
            let var = a + c * c * v;
            if var > 0.0 {
                sum += -2.0 * (m - c * s) * (s * a + m * v * c) / (var * var);
            }
        }
        sum
    };

    let mut lo = if has_zero_m_weighted {
        (c_min_pos * 1e-6).max(1e-300)
    } else {
        c_min_pos
    };
    if has_zero_m_weighted {
        for _ in 0..60 {
            if dchi2_of(lo) <= 0.0 || lo <= 1e-300 {
                break;
            }
            lo *= 0.1;
        }
    }
    let hi = c_max;
    if !(lo.is_finite() && hi.is_finite() && hi > lo) {
        return Ok(c_max);
    }

    const GRID: usize = 256;
    let log_ratio = (hi / lo).ln();
    let mut grid = Vec::with_capacity(GRID + 1 + 64 * 10);
    for k in 0..=GRID {
        let c = if k == 0 {
            lo
        } else if k == GRID {
            hi
        } else {
            lo * (log_ratio * (k as f64 / GRID as f64)).exp()
        };
        grid.push(c);
    }

    // Add critical anchor points of the highest-impact terms (their notch centers r_k = m_k / s_k,
    // tight local brackets around r_k, and denominator knees sqrt(a_k / v_k)) so narrow or
    // multimodal valleys across wide [lo, hi] spans are never stepped over by the global log grid.
    let mut anchors: Vec<(f64, f64, Option<f64>)> = Vec::new();
    for &(m, s, v, u2) in terms {
        let a = m + u2;
        let knee = (v > 0.0 && a > 0.0).then(|| (a / v).sqrt());
        if m > 0.0 && s > 0.0 {
            let r = m / s;
            let left_h = if a > 0.0 { m * m / a } else { f64::INFINITY };
            let right_h = if v > 0.0 { s * s / v } else { f64::INFINITY };
            anchors.push((left_h.min(right_h), r, knee));
        } else if s > 0.0 && u2 > 0.0 {
            if let Some(k_c) = knee {
                anchors.push((s * s / v.max(1e-300), k_c, None));
            }
        }
    }
    anchors.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut kept_centers: Vec<f64> = Vec::with_capacity(64);
    for &(_, r, knee) in &anchors {
        if kept_centers.len() >= 64 {
            break;
        }
        if kept_centers
            .iter()
            .any(|&prev| (r - prev).abs() <= 1e-3 * prev.max(r))
        {
            continue;
        }
        kept_centers.push(r);
        for factor in [0.5, 0.9, 0.99, 0.999, 1.0, 1.001, 1.01, 1.1, 2.0] {
            let c = r * factor;
            if c.is_finite() && c > lo && c < hi {
                grid.push(c);
            }
        }
        if let Some(k_c) = knee {
            if k_c.is_finite() && k_c > lo && k_c < hi {
                grid.push(k_c);
            }
        }
    }
    grid.sort_by(f64::total_cmp);
    grid.dedup_by(|b, a| (*b - *a).abs() <= 1e-14 * a.abs().max(1e-300));

    let grid_chi2: Vec<f64> = grid.iter().map(|&c| chi2_of(c)).collect();
    let grid_d: Vec<f64> = grid.iter().map(|&c| dchi2_of(c)).collect();

    let mut best_c = grid[0];
    let mut best_chi2 = grid_chi2[0];
    let mut best_abs_d = grid_d[0].abs();
    let mut consider = |cand: f64, cand_chi2: f64, cand_abs_d: f64| {
        let tol = 64.0 * f64::EPSILON * best_chi2.max(cand_chi2).max(1.0);
        let is_better = cand_chi2 + tol < best_chi2
            || (best_chi2 + tol >= cand_chi2 && cand_abs_d < best_abs_d);
        if is_better {
            best_c = cand;
            best_chi2 = cand_chi2;
            best_abs_d = cand_abs_d;
        }
    };
    for ((&c, &val), &d) in grid.iter().zip(&grid_chi2).zip(&grid_d).skip(1) {
        consider(c, val, d.abs());
    }

    let bisect_root = |mut a: f64, mut b: f64| -> f64 {
        for _ in 0..80 {
            let mid = 0.5 * (a + b);
            if mid <= a || mid >= b {
                break;
            }
            if dchi2_of(mid) <= 0.0 {
                a = mid;
            } else {
                b = mid;
            }
        }
        if dchi2_of(a).abs() <= dchi2_of(b).abs() {
            a
        } else {
            b
        }
    };

    for k in 1..grid.len() {
        let prev_c = grid[k - 1];
        let curr_c = grid[k];
        if grid_d[k - 1] <= 0.0 && grid_d[k] >= 0.0 {
            let cand = bisect_root(prev_c, curr_c);
            consider(cand, chi2_of(cand), dchi2_of(cand).abs());
        }
    }

    // Refine any strict grid-value local minimum whose adjacent intervals did not already
    // bracket a (-, +) derivative sign change. Once golden-section narrows into the valley
    // and brackets a (-, +) derivative sign change, switch to exact derivative bisection so
    // f64 rounding noise in χ² never degrades stationary-point precision.
    let inv_phi = 0.5 * (5.0_f64.sqrt() - 1.0);
    for k in 1..grid.len().saturating_sub(1) {
        if (grid_d[k - 1] <= 0.0 && grid_d[k] >= 0.0) || (grid_d[k] <= 0.0 && grid_d[k + 1] >= 0.0)
        {
            continue;
        }
        if grid_chi2[k] < grid_chi2[k - 1] && grid_chi2[k] < grid_chi2[k + 1] {
            let (mut a, mut b) = (grid[k - 1], grid[k + 1]);
            let mut c1 = b - inv_phi * (b - a);
            let mut c2 = a + inv_phi * (b - a);
            let mut f1 = chi2_of(c1);
            let mut f2 = chi2_of(c2);
            let mut cand = None;
            for _ in 0..64 {
                if dchi2_of(a) <= 0.0 && dchi2_of(b) >= 0.0 {
                    cand = Some(bisect_root(a, b));
                    break;
                }
                if (b - a) <= 1e-14 * b.abs().max(1e-300) {
                    break;
                }
                if f1 < f2 {
                    b = c2;
                    c2 = c1;
                    f2 = f1;
                    c1 = b - inv_phi * (b - a);
                    f1 = chi2_of(c1);
                } else {
                    a = c1;
                    c1 = c2;
                    f1 = f2;
                    c2 = a + inv_phi * (b - a);
                    f2 = chi2_of(c2);
                }
            }
            let cand = cand.unwrap_or(0.5 * (a + b));
            consider(cand, chi2_of(cand), dchi2_of(cand).abs());
        }
    }

    Ok(best_c)
}

#[allow(clippy::too_many_arguments)]
fn compute_spectrum_norm(
    mode: NormalizationMode,
    meas: &[f64],
    sim_raw: &[f64],
    sim_var: &[f64],
    in_win: &[usize],
    overflow: Option<OverflowTerm>,
    meas_live_time_s: Option<f64>,
    sim_live_time_s: Option<f64>,
    user_unc: Option<&[f64]>,
    unc_model: UncertaintyModel,
) -> Result<f64, String> {
    let area_m: f64 = in_win.iter().map(|&i| meas[i]).sum();
    let area_s: f64 = in_win.iter().map(|&i| sim_raw[i]).sum();
    match mode {
        NormalizationMode::None => Ok(1.0),
        NormalizationMode::Area => {
            let ov = overflow.unwrap_or_default();
            let num = area_m + ov.meas;
            let den = area_s + ov.sim;
            if num <= 0.0 || den <= 0.0 {
                return Err("no counts inside the comparison window for area normalization".into());
            }
            Ok(num / den)
        }
        NormalizationMode::Peak => {
            let max_m = in_win.iter().map(|&i| meas[i]).fold(0.0_f64, f64::max);
            let max_s = in_win.iter().map(|&i| sim_raw[i]).fold(0.0_f64, f64::max);
            if max_m <= 0.0 || max_s <= 0.0 {
                return Err(
                    "no positive peak inside the comparison window for peak normalization".into(),
                );
            }
            Ok(max_m / max_s)
        }
        NormalizationMode::LiveTime => {
            let ml = meas_live_time_s
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or("live_time normalization requires positive measured live_time_s")?;
            let sl = sim_live_time_s
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or("live_time normalization requires positive sim_live_time_s")?;
            Ok(ml / sl)
        }
        NormalizationMode::LeastSquares => match unc_model {
            UncertaintyModel::UserOnly => {
                let (mut num, mut den) = (0.0, 0.0);
                for &i in in_win {
                    let u = user_unc.and_then(|s| s.get(i).copied()).unwrap_or(0.0);
                    if u > 0.0 {
                        let w = 1.0 / (u * u);
                        num += w * meas[i] * sim_raw[i];
                        den += w * sim_raw[i] * sim_raw[i];
                    }
                }
                if den <= 0.0 || num <= 0.0 {
                    return Err(
                        "least_squares normalization requires positive overlap with positive uncertainty"
                            .into(),
                    );
                }
                Ok(num / den)
            }
            UncertaintyModel::CountingStatistics
            | UncertaintyModel::CombinedQuadrature
            | UncertaintyModel::EstimatedNoise => {
                let mut terms = Vec::with_capacity(in_win.len() + usize::from(overflow.is_some()));
                for &i in in_win {
                    let u2 = if unc_model == UncertaintyModel::CombinedQuadrature {
                        let u = user_unc.and_then(|s| s.get(i).copied()).unwrap_or(0.0);
                        u * u
                    } else {
                        0.0
                    };
                    terms.push((meas[i], sim_raw[i], sim_var[i], u2));
                }
                if let Some(ov) = overflow {
                    let ov_u2 = if unc_model == UncertaintyModel::CombinedQuadrature {
                        ov.user_var
                    } else {
                        0.0
                    };
                    terms.push((ov.meas, ov.sim, ov.sim_var, ov_u2));
                }
                solve_weighted_least_squares_scale(&terms)
            }
        },
    }
}

fn peak_diffs(
    m_peak: &Option<Peak>,
    s_peak: &Option<Peak>,
) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
    match (m_peak, s_peak) {
        (Some(m), Some(s)) => {
            let d_pos = m.position - s.position;
            let d_pos_pct = if m.position.abs() > 1e-12 {
                Some(100.0 * d_pos / m.position)
            } else {
                None
            };
            let d_fwhm = m.fwhm - s.fwhm;
            let d_res_pp = match (m.resolution_pct, s.resolution_pct) {
                (Some(mr), Some(sr)) if mr.is_finite() && sr.is_finite() => Some(mr - sr),
                _ => None,
            };
            (Some(d_pos), d_pos_pct, Some(d_fwhm), d_res_pp)
        }
        _ => (None, None, None, None),
    }
}

/// Compares a measured spectrum with simulated per-event pulse heights.
pub fn compare(
    meas: &Spectrum,
    sim_values: &[f64],
    opts: &CompareOptions,
) -> Result<Comparison, String> {
    meas.validate()?;
    let n = meas.counts.len();
    if n < 10 {
        return Err("measured spectrum has fewer than 10 channels".into());
    }
    validate_compare_options(opts, n)?;
    let x: Vec<f64> = (0..n).map(|c| meas.x(c)).collect();
    let dx = (x[n - 1] - x[0]) / (n - 1) as f64;
    if !dx.is_finite() || dx <= 0.0 {
        return Err("measured axis is not increasing".into());
    }
    let m_guess = match opts.peak_guess {
        Some(g) => g,
        None => photopeak_guess(&x, &meas.counts, 0.05).ok_or("empty measured spectrum")?,
    };
    let m_peak = estimate_spectrum_peak(&x, &meas.counts, Some(m_guess), opts.peak_half_width);

    if sim_values.iter().any(|v| !v.is_finite()) {
        return Err("simulated values contain NaN or Inf".into());
    }
    let sim: Vec<f64> = sim_values.iter().copied().filter(|v| *v > 0.0).collect();
    if sim.len() < 100 {
        return Err("fewer than 100 simulated events".into());
    }
    // fine histogram of the simulation for its own photopeak
    let smax = sim.iter().copied().fold(0.0, f64::max);
    let nb = 400;
    let mut sh = vec![0.0; nb];
    for v in &sim {
        sh[((v / smax * nb as f64) as usize).min(nb - 1)] += 1.0;
    }
    let sx: Vec<f64> = (0..nb)
        .map(|i| (i as f64 + 0.5) * smax / nb as f64)
        .collect();
    let s_guess = photopeak_guess(&sx, &sh, 0.05).ok_or("empty simulation")?;
    let s_peak_raw = estimate_spectrum_peak(&sx, &sh, Some(s_guess), opts.peak_half_width);

    let scale = match (&m_peak, &s_peak_raw, opts.align_photopeak) {
        (Some(m), Some(s), true) if s.position.abs() > 1e-12 => m.position / s.position,
        (_, _, true) => return Err("photopeak alignment needs a photopeak in both spectra".into()),
        _ => 1.0,
    };
    let mu_m = m_peak.as_ref().map(|p| p.position).unwrap_or(m_guess);
    let (w0, w1) = opts.window.unwrap_or((0.05 * mu_m, 1.3 * mu_m));
    // clipped to the measured axis: everything above it goes to the overflow bin
    let window = (w0.max(x[0] - 0.5 * dx), w1.min(x[n - 1]));

    // simulated events on the measured binning
    let mut s_counts = vec![0.0; n];
    // Simulated events above the window, including those beyond the measured axis: one overflow
    // bin, so a peak that leaves the measured range is penalized instead of dropped.
    let mut s_over = 0.0;
    for v in &sim {
        let xv = v * scale;
        let i = ((xv - (x[0] - 0.5 * dx)) / dx).floor();
        if i >= 0.0 && (i as usize) < n {
            s_counts[i as usize] += 1.0;
        }
        if xv > window.1 {
            s_over += 1.0;
        }
    }
    let in_win: Vec<usize> = (0..n)
        .filter(|&i| x[i] >= window.0 && x[i] <= window.1)
        .collect();
    let m_over: f64 = (0..n)
        .filter(|&i| x[i] > window.1)
        .map(|i| meas.counts[i])
        .sum();
    let u_over_sq: f64 = opts
        .user_uncertainty
        .as_deref()
        .map(|u| {
            (0..n)
                .filter(|&i| x[i] > window.1)
                .map(|i| u[i] * u[i])
                .sum()
        })
        .unwrap_or(0.0);
    let area_m: f64 = in_win.iter().map(|&i| meas.counts[i]).sum();
    let area_s: f64 = in_win.iter().map(|&i| s_counts[i]).sum();
    if area_m <= 0.0 || area_s <= 0.0 {
        return Err("no counts inside the comparison window".into());
    }

    let unc_model =
        resolve_spectrum_uncertainty_model(opts.uncertainty_mode, opts.user_uncertainty.is_some())?;
    let overflow = OverflowTerm {
        meas: m_over,
        sim: s_over,
        sim_var: s_over,
        user_var: u_over_sq,
    };
    let norm = compute_spectrum_norm(
        opts.normalization,
        &meas.counts,
        &s_counts,
        &s_counts,
        &in_win,
        Some(overflow),
        meas.live_time_s,
        opts.sim_live_time_s,
        opts.user_uncertainty.as_deref(),
        unc_model,
    )?;
    let simulated: Vec<f64> = s_counts.iter().map(|c| c * norm).collect();

    let mut chi2 = 0.0;
    let mut used = 0usize;
    let mut chi2_stat_sum = 0.0;
    let mut used_stat = 0usize;
    let mut residuals = vec![0.0; n];
    let mut sigma = vec![0.0; n];
    let mut pull = vec![0.0; n];
    let user_unc = opts.user_uncertainty.as_deref();
    for &i in &in_win {
        let d = meas.counts[i] - simulated[i];
        residuals[i] = d;
        let var_stat = meas.counts[i] + norm * norm * s_counts[i];
        if var_stat > 0.0 {
            chi2_stat_sum += d * d / var_stat;
            used_stat += 1;
        }
        let var = match unc_model {
            UncertaintyModel::CountingStatistics => var_stat,
            UncertaintyModel::UserOnly => {
                let u = user_unc.and_then(|s| s.get(i).copied()).unwrap_or(0.0);
                u * u
            }
            UncertaintyModel::CombinedQuadrature => {
                let u = user_unc.and_then(|s| s.get(i).copied()).unwrap_or(0.0);
                var_stat + u * u
            }
            UncertaintyModel::EstimatedNoise => var_stat,
        };
        if var > 0.0 {
            let s = var.sqrt();
            sigma[i] = s;
            pull[i] = d / s;
            chi2 += d * d / var;
            used += 1;
        }
    }
    let var_over_stat = m_over + norm * norm * s_over;
    if var_over_stat > 0.0 {
        chi2_stat_sum += (m_over - norm * s_over).powi(2) / var_over_stat;
        used_stat += 1;
    }
    let var_over = match unc_model {
        UncertaintyModel::CountingStatistics | UncertaintyModel::EstimatedNoise => var_over_stat,
        UncertaintyModel::UserOnly => 0.0,
        UncertaintyModel::CombinedQuadrature => var_over_stat + u_over_sq,
    };
    if var_over > 0.0 {
        chi2 += (m_over - norm * s_over).powi(2) / var_over;
        used += 1;
    }
    let n_free_params = opts.normalization.free_params()
        + usize::from(opts.align_photopeak)
        + opts.extra_free_params;
    let ndf = used.saturating_sub(n_free_params);
    let ndf_stat = used_stat.saturating_sub(n_free_params);

    // binned KS inside the window
    let (mut fm, mut fs, mut d) = (0.0, 0.0, 0.0f64);
    for &i in &in_win {
        fm += meas.counts[i] / area_m;
        fs += s_counts[i] / area_s;
        d = d.max((fm - fs).abs());
    }
    let n_eff = area_m * area_s / (area_m + area_s);
    let ks_p = kolmogorov_q((n_eff.sqrt() + 0.12 + 0.11 / n_eff.sqrt()) * d);

    let s_peak = s_peak_raw.map(|p| Peak {
        position: p.position * scale,
        position_err: p.position_err * scale,
        sigma: p.sigma * scale,
        fwhm: p.fwhm * scale,
        ..p
    });
    let (d_position, d_position_pct, d_fwhm, d_resolution_pp) = peak_diffs(&m_peak, &s_peak);
    let normalization_description = opts
        .normalization
        .describe(norm, opts.align_photopeak, scale);

    Ok(Comparison {
        x_unit: meas.x_unit.clone(),
        scale,
        axis_shift: 0.0,
        norm,
        normalization: opts.normalization,
        normalization_description,
        uncertainty_model: unc_model,
        window,
        measured_peak: m_peak,
        simulated_peak: s_peak,
        d_position,
        d_position_pct,
        d_fwhm,
        d_resolution_pp,
        chi2,
        ndf,
        chi2_ndf: if ndf > 0 { chi2 / ndf as f64 } else { f64::NAN },
        chi2_stat: Some(chi2_stat_sum),
        chi2_ndf_stat: Some(if ndf_stat > 0 {
            chi2_stat_sum / ndf_stat as f64
        } else {
            f64::NAN
        }),
        used_bins: used,
        n_free_params,
        ks_d: d,
        ks_p,
        n_measured: meas.total(),
        n_simulated: sim.len(),
        x,
        measured: meas.counts.clone(),
        simulated,
        residuals,
        sigma,
        pull,
        warnings: Vec::new(),
    })
}

/// Compares a measured [`Spectrum`] against a binned simulated spectrum `(sim_x, sim_counts)`.
/// Supports small spectra (`>= 2` bins), arbitrary / differing bin widths (via conservative
/// overlap-preserving rebinning), optional explicit bin edges, explicit normalization modes,
/// and counting-statistics or user-supplied uncertainties.
pub fn compare_binned_spectrum(
    meas: &Spectrum,
    meas_edges: Option<&[f64]>,
    sim_x: &[f64],
    sim_counts: &[f64],
    sim_edges: Option<&[f64]>,
    opts: &CompareOptions,
) -> Result<Comparison, String> {
    let n = meas.counts.len();
    if n < 2 {
        return Err("measured spectrum needs at least 2 bins".into());
    }
    for (i, &c) in meas.counts.iter().enumerate() {
        if !c.is_finite() {
            return Err(format!("measured count at bin {i} is not finite ({c})"));
        }
        if c < 0.0 {
            return Err(format!("measured count at bin {i} is negative ({c})"));
        }
    }
    if let Some(lt) = meas.live_time_s {
        if !lt.is_finite() || lt <= 0.0 {
            return Err(format!(
                "measured live_time_s must be finite and positive ({lt})"
            ));
        }
    }
    validate_compare_options(opts, n)?;

    let (x, m_edges) = match meas_edges {
        Some(e) => {
            validate_bin_edges(e, n).map_err(|err| format!("measured bin_edges: {err}"))?;
            let centers: Vec<f64> = e.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect();
            (centers, e.to_vec())
        }
        None => {
            meas.validate()?;
            let centers = meas.x_centers();
            let edges = edges_from_centers(&centers)?;
            (centers, edges)
        }
    };

    if sim_x.len() != sim_counts.len() {
        return Err(format!(
            "simulated x ({}) and counts ({}) lengths differ",
            sim_x.len(),
            sim_counts.len()
        ));
    }
    if sim_counts.len() < 2 {
        return Err("simulated spectrum needs at least 2 bins".into());
    }
    for (i, &c) in sim_counts.iter().enumerate() {
        if !c.is_finite() {
            return Err(format!("simulated count at bin {i} is not finite ({c})"));
        }
        if c < 0.0 {
            return Err(format!("simulated count at bin {i} is negative ({c})"));
        }
    }
    let (sx_centers, s_edges_raw) = match sim_edges {
        Some(e) => {
            validate_bin_edges(e, sim_counts.len())
                .map_err(|err| format!("simulated bin_edges: {err}"))?;
            let centers: Vec<f64> = e.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect();
            (centers, e.to_vec())
        }
        None => {
            let edges = edges_from_centers(sim_x)?;
            (sim_x.to_vec(), edges)
        }
    };

    let m_guess = opts
        .peak_guess
        .or_else(|| photopeak_guess(&x, &meas.counts, 0.05));
    let m_peak = estimate_spectrum_peak(&x, &meas.counts, m_guess, opts.peak_half_width);

    let s_guess = photopeak_guess(&sx_centers, sim_counts, 0.05);
    let s_peak_raw = estimate_spectrum_peak(&sx_centers, sim_counts, s_guess, opts.peak_half_width);

    let scale = match (&m_peak, &s_peak_raw, opts.align_photopeak) {
        (Some(m), Some(s), true) if s.position.abs() > 1e-12 && m.position / s.position > 0.0 => {
            m.position / s.position
        }
        (_, _, true) => {
            return Err("photopeak alignment needs a positive peak in both spectra".into())
        }
        _ => 1.0,
    };

    let window = match opts.window {
        Some((w0, w1)) => (w0.max(m_edges[0]), w1.min(m_edges[n])),
        None => (x[0], x[n - 1]),
    };
    let in_win: Vec<usize> = (0..n)
        .filter(|&i| x[i] >= window.0 && x[i] <= window.1)
        .collect();
    if in_win.is_empty() {
        return Err("no bins inside the comparison window".into());
    }
    let mut in_win_mask = vec![false; n];
    for &i in &in_win {
        in_win_mask[i] = true;
    }

    let scaled_s_edges: Vec<f64> = s_edges_raw.iter().map(|&e| e * scale).collect();
    let (s_counts, s_var, has_interbin_covariance) =
        rebin_conservative_inner(&scaled_s_edges, sim_counts, &m_edges, Some(&in_win_mask))?;

    let mut warnings = Vec::new();
    if has_interbin_covariance {
        warnings.push(
            "Yeniden gruplamada (rebin) komşu hedef kutular aynı kaynak kutularından pay aldığı için kutular arası kovaryans χ² hesabında yok sayılır (yalnız köşegen varyans kullanılır) / Conservative rebinning shares source bins across adjacent destination bins; inter-bin covariance is ignored in diagonal χ²."
                .to_string(),
        );
    }

    let unc_model =
        resolve_spectrum_uncertainty_model(opts.uncertainty_mode, opts.user_uncertainty.is_some())?;
    let norm = compute_spectrum_norm(
        opts.normalization,
        &meas.counts,
        &s_counts,
        &s_var,
        &in_win,
        None,
        meas.live_time_s,
        opts.sim_live_time_s,
        opts.user_uncertainty.as_deref(),
        unc_model,
    )?;
    let simulated: Vec<f64> = s_counts.iter().map(|c| c * norm).collect();

    let mut chi2 = 0.0;
    let mut used = 0usize;
    let mut chi2_stat_sum = 0.0;
    let mut used_stat = 0usize;
    let mut residuals = vec![0.0; n];
    let mut sigma = vec![0.0; n];
    let mut pull = vec![0.0; n];
    let user_unc = opts.user_uncertainty.as_deref();
    for &i in &in_win {
        let d = meas.counts[i] - simulated[i];
        residuals[i] = d;
        let var_stat = meas.counts[i] + norm * norm * s_var[i];
        if var_stat > 0.0 {
            chi2_stat_sum += d * d / var_stat;
            used_stat += 1;
        }
        let var = match unc_model {
            UncertaintyModel::CountingStatistics => var_stat,
            UncertaintyModel::UserOnly => {
                let u = user_unc.and_then(|s| s.get(i).copied()).unwrap_or(0.0);
                u * u
            }
            UncertaintyModel::CombinedQuadrature => {
                let u = user_unc.and_then(|s| s.get(i).copied()).unwrap_or(0.0);
                var_stat + u * u
            }
            UncertaintyModel::EstimatedNoise => var_stat,
        };
        if var > 0.0 {
            let s = var.sqrt();
            sigma[i] = s;
            pull[i] = d / s;
            chi2 += d * d / var;
            used += 1;
        }
    }
    if used == 0 {
        return Err("no active bins with positive variance inside the comparison window".into());
    }

    let n_free_params = opts.normalization.free_params()
        + usize::from(opts.align_photopeak)
        + opts.extra_free_params;
    let ndf = used.saturating_sub(n_free_params);
    let ndf_stat = used_stat.saturating_sub(n_free_params);

    let area_m: f64 = in_win.iter().map(|&i| meas.counts[i]).sum();
    let area_s: f64 = in_win.iter().map(|&i| s_counts[i]).sum();
    let (ks_d, ks_p) = if area_m > 0.0 && area_s > 0.0 {
        let (mut fm, mut fs, mut d) = (0.0, 0.0, 0.0f64);
        for &i in &in_win {
            fm += meas.counts[i] / area_m;
            fs += s_counts[i] / area_s;
            d = d.max((fm - fs).abs());
        }
        let n_eff = area_m * area_s / (area_m + area_s);
        let p = kolmogorov_q((n_eff.sqrt() + 0.12 + 0.11 / n_eff.sqrt()) * d);
        (d, p)
    } else {
        (f64::NAN, f64::NAN)
    };

    let s_peak = s_peak_raw.map(|p| Peak {
        position: p.position * scale,
        position_err: p.position_err * scale,
        sigma: p.sigma * scale,
        fwhm: p.fwhm * scale,
        ..p
    });
    let (d_position, d_position_pct, d_fwhm, d_resolution_pp) = peak_diffs(&m_peak, &s_peak);
    let normalization_description = opts
        .normalization
        .describe(norm, opts.align_photopeak, scale);
    let sim_total = sim_counts.iter().sum::<f64>();

    Ok(Comparison {
        x_unit: meas.x_unit.clone(),
        scale,
        axis_shift: 0.0,
        norm,
        normalization: opts.normalization,
        normalization_description,
        uncertainty_model: unc_model,
        window,
        measured_peak: m_peak,
        simulated_peak: s_peak,
        d_position,
        d_position_pct,
        d_fwhm,
        d_resolution_pp,
        chi2,
        ndf,
        chi2_ndf: if ndf > 0 { chi2 / ndf as f64 } else { f64::NAN },
        chi2_stat: Some(chi2_stat_sum),
        chi2_ndf_stat: Some(if ndf_stat > 0 {
            chi2_stat_sum / ndf_stat as f64
        } else {
            f64::NAN
        }),
        used_bins: used,
        n_free_params,
        ks_d,
        ks_p,
        n_measured: meas.total(),
        n_simulated: sim_total.round().max(0.0) as usize,
        x,
        measured: meas.counts.clone(),
        simulated,
        residuals,
        sigma,
        pull,
        warnings,
    })
}

fn interp_linear(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    let last = xs.len() - 1;
    if x >= xs[last] {
        return ys[last];
    }
    let idx = xs.partition_point(|&v| v < x);
    let i1 = idx.min(last);
    let i0 = i1.saturating_sub(1);
    let dx = xs[i1] - xs[i0];
    if dx.abs() < 1e-15 {
        return ys[i0];
    }
    let t = (x - xs[i0]) / dx;
    ys[i0] + t * (ys[i1] - ys[i0])
}

fn trapz_abs(x: &[f64], y: &[f64], idxs: &[usize]) -> f64 {
    if idxs.len() < 2 {
        return idxs.iter().map(|&i| y[i].abs()).sum();
    }
    let mut area = 0.0;
    for w in idxs.windows(2) {
        let (a, b) = (w[0], w[1]);
        area += 0.5 * (y[a].abs() + y[b].abs()) * (x[b] - x[a]).abs();
    }
    area
}

fn median_of(vals: &[f64]) -> f64 {
    let mut sorted = vals.to_vec();
    sorted.sort_by(f64::total_cmp);
    let m = sorted.len();
    if m & 1 == 1 {
        sorted[m / 2]
    } else {
        0.5 * (sorted[m / 2 - 1] + sorted[m / 2])
    }
}

/// Verifies that the initial baseline slice `values[..bl_n]` used by
/// [`UncertaintyModel::EstimatedNoise`] is genuinely pre-pulse (before the pulse peak and leading
/// edge, without large DC offset or pulse-onset drift). Returns an explicit warning when the
/// pre-pulse assumption appears violated.
fn check_estimated_noise_baseline(
    t_ns: &[f64],
    values: &[f64],
    bl_n: usize,
    bl_mean: f64,
    bl_sigma: f64,
    peak: Option<&Peak>,
) -> Option<String> {
    let n = values.len();
    let t_end = t_ns[bl_n - 1];
    let mut reasons: Vec<String> = Vec::new();

    if bl_n >= n {
        reasons.push(format!(
            "baseline window covers all {n} samples (no separate pre-pulse region)"
        ));
    }

    if let Some(p) = peak {
        let left_hm = p.position - 0.5 * p.fwhm;
        if p.position <= t_end {
            reasons.push(format!(
                "detected peak at t={:.3} ns lies inside baseline window t <= {t_end:.3} ns",
                p.position
            ));
        } else if left_hm <= t_end {
            reasons.push(format!(
                "pulse half-maximum leading edge at t={left_hm:.3} ns overlaps baseline window t <= {t_end:.3} ns"
            ));
        }
    }

    let med_all = median_of(values);
    let (imax, peak_dev) = values
        .iter()
        .enumerate()
        .map(|(i, &v)| (i, (v - med_all).abs()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0, 0.0));
    if peak_dev > 1e-12 && imax < bl_n {
        reasons.push(format!(
            "maximum waveform excursion occurs at sample index {imax} (< {bl_n})"
        ));
    }

    let bl = &values[..bl_n];
    let bl_min = bl.iter().copied().fold(f64::INFINITY, f64::min);
    let bl_max = bl.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let bl_span = bl_max - bl_min;
    let all_min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let all_max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let all_span = all_max - all_min;

    if peak_dev > 1e-12 && (bl_mean - med_all).abs() > 0.15 * peak_dev {
        reasons.push(format!(
            "baseline mean ({bl_mean:.4}) is offset from trace median ({med_all:.4}) by >15% of pulse excursion"
        ));
    }

    let mut tail_flagged = false;
    if n >= 2 * bl_n && peak_dev > 1e-12 {
        let tail = &values[n - bl_n..];
        let tail_max_dev = tail
            .iter()
            .map(|&v| (v - med_all).abs())
            .fold(0.0_f64, f64::max);
        if tail_max_dev < 0.10 * peak_dev {
            let tail_mean = tail.iter().sum::<f64>() / bl_n as f64;
            let tail_var =
                tail.iter().map(|&v| (v - tail_mean).powi(2)).sum::<f64>() / (bl_n - 1) as f64;
            let tail_sigma = tail_var.sqrt();
            if bl_span > 0.10 * peak_dev && bl_sigma > 3.0 * tail_sigma.max(1e-12) {
                tail_flagged = true;
                reasons.push(format!(
                    "baseline std ({bl_sigma:.4}) exceeds quiet-tail std ({tail_sigma:.4}) by >3x with span >10% of pulse"
                ));
            }
        }
    }

    if !tail_flagged && all_span > 1e-12 && bl_n >= 4 {
        let non_decreasing = bl.windows(2).all(|w| w[1] >= w[0]);
        let non_increasing = bl.windows(2).all(|w| w[1] <= w[0]);
        if (non_decreasing || non_increasing) && (bl[bl_n - 1] - bl[0]).abs() > 0.15 * all_span {
            reasons.push(
                "baseline window shows a monotonic edge/drift exceeding 15% of waveform span"
                    .to_string(),
            );
        } else {
            let mid = bl_n / 2;
            let m1 = bl[..mid].iter().sum::<f64>() / mid as f64;
            let m2 = bl[mid..].iter().sum::<f64>() / (bl_n - mid) as f64;
            let s1 = if mid >= 2 {
                (bl[..mid].iter().map(|&v| (v - m1).powi(2)).sum::<f64>() / (mid - 1) as f64).sqrt()
            } else {
                0.0
            };
            let step = (m2 - m1).abs();
            if step > 0.10 * all_span && step > 3.0 * s1.max(1e-12) {
                reasons.push(
                    "baseline window shifts sharply between its first and second half (>10% of waveform span)"
                        .to_string(),
                );
            }
        }
    }

    if reasons.is_empty() {
        None
    } else {
        let detail = reasons.join("; ");
        Some(format!(
            "UYARI (EstimatedNoise): Taban çizgisi penceresi (ilk {bl_n} örnek, t ≤ {t_end:.3} ns) darbe öncesi görünmüyor ({detail}); gürültü tahmini σ={bl_sigma:.4} darbe tarafından bozulmuş olabilir, örnek başına user_uncertainty sağlayın / EstimatedNoise baseline window (first {bl_n} samples, t <= {t_end:.3} ns) does not appear pre-pulse ({detail}); estimated noise sigma={bl_sigma:.4} may be pulse-contaminated, provide per-sample user_uncertainty."
        ))
    }
}

/// Compares a measured [`Waveform`] against a simulated waveform `(sim_t_ns, sim_values)`
/// on the overlapping time grid (linearly interpolating the simulation onto measured timestamps).
pub fn compare_waveform(
    meas: &Waveform,
    sim_t_ns: &[f64],
    sim_values: &[f64],
    opts: &CompareOptions,
) -> Result<Comparison, String> {
    meas.validate()?;
    let n = meas.t_ns.len();
    validate_compare_options(opts, n)?;

    let sim_wf = Waveform {
        name: "simulated".into(),
        t_ns: sim_t_ns.to_vec(),
        values: sim_values.to_vec(),
        unit: meas.unit.clone(),
    };
    sim_wf.validate()?;

    if opts.normalization == NormalizationMode::LiveTime {
        return Err("live_time normalization is not applicable to waveforms".into());
    }
    let unc_model = match (opts.uncertainty_mode, opts.user_uncertainty.is_some()) {
        (UncertaintyMode::CountingStatistics, _) | (UncertaintyMode::CombinedQuadrature, _) => {
            return Err("counting statistics uncertainty is not applicable to waveforms (use Auto or UserOnly)".into());
        }
        (UncertaintyMode::UserOnly, false) => {
            return Err("UserOnly uncertainty mode requires user_uncertainty values".into());
        }
        (_, true) => UncertaintyModel::UserOnly,
        (UncertaintyMode::Auto, false) => UncertaintyModel::EstimatedNoise,
    };

    let m_peak = estimate_peak_direct(&meas.t_ns, &meas.values, true);
    let s_peak_raw = estimate_peak_direct(sim_t_ns, sim_values, true);

    // Waveform peak alignment translates the time axis (t' = t + Δt) without stretching pulse width.
    let time_shift = match (&m_peak, &s_peak_raw, opts.align_photopeak) {
        (Some(m), Some(s), true) if m.position.is_finite() && s.position.is_finite() => {
            m.position - s.position
        }
        (_, _, true) => {
            return Err(
                "peak alignment on waveforms requires a detectable peak in both traces".into(),
            )
        }
        _ => 0.0,
    };
    let shifted_st: Vec<f64> = sim_t_ns.iter().map(|&t| t + time_shift).collect();

    let ov_lo = meas.t_ns[0].max(shifted_st[0]);
    let ov_hi = meas.t_ns[n - 1].min(shifted_st[shifted_st.len() - 1]);
    if ov_hi <= ov_lo {
        return Err("measured and simulated waveforms do not overlap in time".into());
    }
    let window = match opts.window {
        Some((w0, w1)) => {
            let lo = w0.max(ov_lo);
            let hi = w1.min(ov_hi);
            if hi <= lo {
                return Err("comparison window does not overlap waveforms".into());
            }
            (lo, hi)
        }
        None => (ov_lo, ov_hi),
    };

    let in_win: Vec<usize> = (0..n)
        .filter(|&i| meas.t_ns[i] >= window.0 && meas.t_ns[i] <= window.1)
        .collect();
    if in_win.is_empty() {
        return Err("no waveform samples inside the comparison window".into());
    }

    let mut warnings = Vec::new();
    // Estimate baseline noise σ when user uncertainty is omitted; never fall back silently to 1.0.
    let est_sigma = match unc_model {
        UncertaintyModel::UserOnly => None,
        UncertaintyModel::EstimatedNoise => {
            if n < 4 {
                return Err(
                    "cannot estimate waveform baseline noise with fewer than 4 samples; provide per-sample user_uncertainty"
                        .into(),
                );
            }
            let bl_n = (n / 10).clamp(4, 32.min(n));
            let mean = meas.values[..bl_n].iter().sum::<f64>() / bl_n as f64;
            let var = meas.values[..bl_n]
                .iter()
                .map(|&v| (v - mean).powi(2))
                .sum::<f64>()
                / (bl_n - 1) as f64;
            let s = var.sqrt();
            if !s.is_finite() || s <= 1e-12 {
                return Err(
                    "cannot estimate waveform baseline noise (baseline standard deviation is zero or non-finite); provide per-sample user_uncertainty"
                        .into(),
                );
            }
            if let Some(w) = check_estimated_noise_baseline(
                &meas.t_ns,
                &meas.values,
                bl_n,
                mean,
                s,
                m_peak.as_ref(),
            ) {
                warnings.push(w);
            }
            Some(s)
        }
        _ => unreachable!(),
    };

    let s_interp: Vec<f64> = meas
        .t_ns
        .iter()
        .map(|&t| interp_linear(&shifted_st, sim_values, t))
        .collect();

    let user_unc = opts.user_uncertainty.as_deref();
    let norm = match opts.normalization {
        NormalizationMode::None => 1.0,
        NormalizationMode::Area => {
            let am = trapz_abs(&meas.t_ns, &meas.values, &in_win);
            let as_ = trapz_abs(&meas.t_ns, &s_interp, &in_win);
            if am <= 0.0 || as_ <= 0.0 {
                return Err("zero waveform area inside the comparison window".into());
            }
            am / as_
        }
        NormalizationMode::Peak => {
            let pm = in_win
                .iter()
                .map(|&i| meas.values[i].abs())
                .fold(0.0_f64, f64::max);
            let ps = in_win
                .iter()
                .map(|&i| s_interp[i].abs())
                .fold(0.0_f64, f64::max);
            if pm <= 0.0 || ps <= 0.0 {
                return Err("zero peak amplitude inside the comparison window".into());
            }
            pm / ps
        }
        NormalizationMode::LeastSquares => {
            let (mut num, mut den) = (0.0, 0.0);
            for &i in &in_win {
                let s = match unc_model {
                    UncertaintyModel::UserOnly => {
                        user_unc.and_then(|u| u.get(i).copied()).unwrap_or(0.0)
                    }
                    UncertaintyModel::EstimatedNoise => est_sigma.unwrap_or(0.0),
                    _ => unreachable!(),
                };
                if s > 0.0 {
                    let w = 1.0 / (s * s);
                    num += w * meas.values[i] * s_interp[i];
                    den += w * s_interp[i] * s_interp[i];
                }
            }
            if den <= 1e-30 {
                return Err(
                    "zero simulated waveform energy for least_squares normalization".into(),
                );
            }
            num / den
        }
        NormalizationMode::LiveTime => unreachable!(),
    };
    let simulated: Vec<f64> = s_interp.iter().map(|&v| v * norm).collect();

    let mut chi2 = 0.0;
    let mut used = 0usize;
    let mut residuals = vec![0.0; n];
    let mut sigma = vec![0.0; n];
    let mut pull = vec![0.0; n];
    for &i in &in_win {
        let d = meas.values[i] - simulated[i];
        residuals[i] = d;
        let s = match unc_model {
            UncertaintyModel::UserOnly => user_unc.and_then(|v| v.get(i).copied()).unwrap_or(0.0),
            UncertaintyModel::EstimatedNoise => est_sigma.unwrap_or(0.0),
            _ => unreachable!(),
        };
        if s > 0.0 {
            sigma[i] = s;
            pull[i] = d / s;
            chi2 += (d / s).powi(2);
            used += 1;
        }
    }
    if used == 0 {
        return Err(
            "no waveform samples with positive uncertainty inside the comparison window".into(),
        );
    }
    let n_free_params = opts.normalization.free_params()
        + usize::from(opts.align_photopeak)
        + opts.extra_free_params;
    let ndf = used.saturating_sub(n_free_params);

    // Time-domain waveforms have no physical FWHM/t_peak resolution because t_peak depends on an
    // arbitrary trigger offset; keep resolution_pct and d_resolution_pp as None.
    let s_peak = s_peak_raw.map(|p| Peak {
        position: p.position + time_shift,
        resolution_pct: None,
        ..p
    });
    let (d_position, d_position_pct, d_fwhm, d_resolution_pp) = peak_diffs(&m_peak, &s_peak);
    let normalization_description =
        opts.normalization
            .describe_shifted(norm, opts.align_photopeak, time_shift);

    Ok(Comparison {
        x_unit: "ns".into(),
        scale: 1.0,
        axis_shift: time_shift,
        norm,
        normalization: opts.normalization,
        normalization_description,
        uncertainty_model: unc_model,
        window,
        measured_peak: m_peak,
        simulated_peak: s_peak,
        d_position,
        d_position_pct,
        d_fwhm,
        d_resolution_pp,
        chi2,
        ndf,
        chi2_ndf: if ndf > 0 { chi2 / ndf as f64 } else { f64::NAN },
        chi2_stat: None,
        chi2_ndf_stat: None,
        used_bins: used,
        n_free_params,
        ks_d: f64::NAN,
        ks_p: f64::NAN,
        n_measured: n as f64,
        n_simulated: sim_values.len(),
        x: meas.t_ns.clone(),
        measured: meas.values.clone(),
        simulated,
        residuals,
        sigma,
        pull,
        warnings,
    })
}

/// Unified comparison entry point: compares any imported [`MeasuredDataset`] (CSV spectrum,
/// ORTEC `.chn`, N42 `.n42`/`.xml`, MCA, NPES, or CSV waveform) against a [`SimulatedReference`].
pub fn compare_measured(
    meas: &MeasuredDataset,
    sim: SimulatedReference<'_>,
    opts: &CompareOptions,
) -> Result<Comparison, String> {
    meas.validate()?;
    let mut eff = opts.clone();
    if eff.user_uncertainty.is_none() {
        eff.user_uncertainty = meas.user_uncertainty.clone();
    }
    match (&meas.measurement, sim) {
        (Measurement::Spectrum(s), SimulatedReference::Events(ev)) => compare(s, ev, &eff),
        (
            Measurement::Spectrum(s),
            SimulatedReference::BinnedSpectrum {
                x,
                counts,
                bin_edges,
                live_time_s,
            },
        ) => {
            if eff.sim_live_time_s.is_none() {
                eff.sim_live_time_s = live_time_s;
            }
            let m_edges = if meas.bin_edges.is_some() || meas.x_centers.is_some() {
                Some(meas.spectrum_bin_edges()?)
            } else {
                None
            };
            compare_binned_spectrum(s, m_edges.as_deref(), x, counts, bin_edges, &eff)
        }
        (Measurement::Waveform(w), SimulatedReference::Waveform { t_ns, values }) => {
            compare_waveform(w, t_ns, values, &eff)
        }
        (Measurement::Spectrum(_), SimulatedReference::Waveform { .. }) => {
            Err("cannot compare a measured spectrum against a simulated waveform".into())
        }
        (
            Measurement::Waveform(_),
            SimulatedReference::Events(_) | SimulatedReference::BinnedSpectrum { .. },
        ) => Err("cannot compare a measured waveform against a simulated spectrum".into()),
        (Measurement::Table(_), _) => Err(
            "generic tables cannot be compared directly; convert to Spectrum or Waveform first"
                .into(),
        ),
    }
}

// ------------------------------------------------------------------ report

fn svg_plot(
    title: &str,
    xlab: &str,
    series: &[(&str, &str, &[f64], &[f64])],
    log_y: bool,
) -> String {
    let (w, h, l, r, t, b) = (720.0, 400.0, 70.0, 20.0, 30.0, 50.0);
    let all_x = series.iter().flat_map(|s| s.2.iter().copied());
    let (x0, x1) = all_x.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let tf = |v: f64| if log_y { v.max(0.5).log10() } else { v };
    let ys = series.iter().flat_map(|s| s.3.iter().map(|&v| tf(v)));
    let (mut y0, mut y1) = ys.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    if !log_y {
        y0 = y0.min(0.0);
    }
    if y1 <= y0 {
        y1 = y0 + 1.0;
    }
    let px = |v: f64| l + (v - x0) / (x1 - x0).max(1e-300) * (w - l - r);
    let py = |v: f64| h - b - (tf(v) - y0) / (y1 - y0) * (h - t - b);
    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="sans-serif" font-size="12"><rect width="100%" height="100%" fill="white"/><text x="{l}" y="18">{}</text><rect x="{l}" y="{t}" width="{}" height="{}" fill="none" stroke="#888"/>"##,
        crate::report::escape_html(title),
        w - l - r,
        h - t - b
    );
    for k in 0..=4 {
        let xv = x0 + (x1 - x0) * k as f64 / 4.0;
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="middle">{:.4}</text>"#,
            px(xv),
            h - b + 16.0,
            xv
        );
        let yv = y0 + (y1 - y0) * k as f64 / 4.0;
        let label = if log_y { 10f64.powf(yv) } else { yv };
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end">{:.3}</text>"#,
            l - 4.0,
            h - b - (h - t - b) * k as f64 / 4.0 + 4.0,
            label
        );
    }
    let _ = write!(
        s,
        r#"<text x="{:.1}" y="{:.1}" text-anchor="middle">{}</text>"#,
        (l + w - r) / 2.0,
        h - 8.0,
        crate::report::escape_html(xlab)
    );
    for (k, (name, color, xs, vs)) in series.iter().enumerate() {
        let pts: Vec<String> = xs
            .iter()
            .zip(vs.iter())
            .map(|(&a, &c)| format!("{:.1},{:.1}", px(a), py(c)))
            .collect();
        let _ = write!(
            s,
            r#"<polyline fill="none" stroke="{color}" stroke-width="1.5" points="{}"/>"#,
            pts.join(" ")
        );
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" fill="{color}">{}</text>"#,
            w - r - 160.0,
            t + 16.0 + 16.0 * k as f64,
            crate::report::escape_html(name)
        );
    }
    s.push_str("</svg>\n");
    s
}

/// Context printed at the top of the report.
pub struct ReportContext<'a> {
    pub dataset: &'a crate::Dataset,
    pub measurement: &'a str,
    pub run_id: &'a str,
}

/// Writes comparison.json, overlay.csv, overlay.svg, residuals.svg and report.md into `dir`.
pub fn write_report(dir: &Path, c: &Comparison, ctx: &ReportContext) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let w = |name: &str, text: String| {
        std::fs::write(dir.join(name), text).map_err(|e| format!("{name}: {e}"))
    };
    w(
        "comparison.json",
        serde_json::to_string_pretty(c).map_err(|e| e.to_string())? + "\n",
    )?;
    let mut csv = format!("x_{0},measured,simulated,residual,sigma,pull\n", c.x_unit);
    for i in 0..c.x.len() {
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{}",
            c.x[i], c.measured[i], c.simulated[i], c.residuals[i], c.sigma[i], c.pull[i]
        );
    }
    w("overlay.csv", csv)?;
    let win: Vec<usize> = (0..c.x.len())
        .filter(|&i| c.x[i] >= c.window.0 && c.x[i] <= c.window.1)
        .collect();
    let pick = |v: &[f64]| -> Vec<f64> { win.iter().map(|&i| v[i]).collect() };
    let xw = pick(&c.x);
    w(
        "overlay.svg",
        svg_plot(
            &format!("{} vs run {} (log scale)", ctx.dataset.id, ctx.run_id),
            &c.x_unit,
            &[
                ("measured", "#1f77b4", &xw, &pick(&c.measured)),
                (
                    "simulated (scaled, normalized)",
                    "#d62728",
                    &xw,
                    &pick(&c.simulated),
                ),
            ],
            true,
        ),
    )?;
    w(
        "residuals.svg",
        svg_plot(
            "pull (meas − sim) / σ",
            &c.x_unit,
            &[("pull", "#2ca02c", &xw, &pick(&c.pull))],
            false,
        ),
    )?;

    let d = ctx.dataset;
    let g = d.gate();
    let f = |v: Option<f64>, unit: &str| {
        v.map(|v| format!("{v:.3} {unit}"))
            .unwrap_or_else(|| "—".into())
    };
    let peak = |p: &Option<Peak>| match p {
        Some(p) => {
            let method_label = match p.method {
                PeakEstimationMethod::GaussianFit => "gaussian_fit",
                PeakEstimationMethod::Direct => "direct",
                PeakEstimationMethod::DirectFallback => "direct_fallback (Gaussian fit fallback)",
            };
            let res_str = match p.resolution_pct {
                Some(r) if r.is_finite() => format!("{r:.2} %"),
                _ => "—".into(),
            };
            format!(
                "{:.4} ± {:.4} {} | FWHM {:.4} | R {} | χ²/ndf {:.2} | {}",
                p.position, p.position_err, c.x_unit, p.fwhm, res_str, p.chi2_ndf, method_label
            )
        }
        None => "no photopeak fit".into(),
    };
    let mut md = String::new();
    let _ = writeln!(md, "# Measurement vs simulation: {}\n", d.title);
    let _ = writeln!(
        md,
        "- Data set: #{} `{}` ({}), DOI {}, license {}",
        d.number,
        d.id,
        d.url,
        d.doi.as_deref().unwrap_or("—"),
        d.license.id
    );
    let _ = writeln!(
        md,
        "- Role / gate status: **{:?} / {}**{}",
        d.role,
        d.status(),
        if g.reasons.is_empty() {
            String::new()
        } else {
            format!(" — {}", g.reasons.join("; "))
        }
    );
    if d.status() != "fit" {
        let _ = writeln!(
            md,
            "- **Qualitative comparison only**: this data set does not pass the calibration gate."
        );
    }
    let _ = writeln!(
        md,
        "- Measurement: `{}` · simulation run: `{}`\n",
        ctx.measurement, ctx.run_id
    );
    if !c.warnings.is_empty() {
        for w in &c.warnings {
            let _ = writeln!(md, "> **Warning:** {w}\n");
        }
    }
    let _ = writeln!(md, "| quantity | value |\n|---|---|");
    let _ = writeln!(md, "| normalization | {} |", c.normalization_description);
    let _ = writeln!(md, "| uncertainty model | {:?} |", c.uncertainty_model);
    let _ = writeln!(md, "| free parameters | {} |", c.n_free_params);
    let _ = writeln!(md, "| axis scale sim → meas | {:.6} |", c.scale);
    if c.axis_shift.abs() > 0.0 {
        let _ = writeln!(
            md,
            "| axis shift sim → meas | {:+.6} {} |",
            c.axis_shift, c.x_unit
        );
    }
    let _ = writeln!(md, "| amplitude norm | {:.6} |", c.norm);
    let _ = writeln!(
        md,
        "| window | {:.4} – {:.4} {} |",
        c.window.0, c.window.1, c.x_unit
    );
    let _ = writeln!(md, "| measured photopeak | {} |", peak(&c.measured_peak));
    let _ = writeln!(md, "| simulated photopeak | {} |", peak(&c.simulated_peak));
    let _ = writeln!(
        md,
        "| Δ position (meas − sim) | {} ({}) |",
        f(c.d_position, &c.x_unit),
        f(c.d_position_pct, "%")
    );
    let _ = writeln!(md, "| Δ FWHM (meas − sim) | {} |", f(c.d_fwhm, &c.x_unit));
    let _ = writeln!(
        md,
        "| Δ resolution (meas − sim) | {} |",
        f(c.d_resolution_pp, "pp")
    );
    let _ = writeln!(
        md,
        "| χ² / ndf | {:.3} / {} = {:.3} (bins={}) |",
        c.chi2, c.ndf, c.chi2_ndf, c.used_bins
    );
    let _ = writeln!(md, "| KS D (binned) / p | {:.4} / {:.3e} |", c.ks_d, c.ks_p);
    let _ = writeln!(
        md,
        "| events meas / sim | {} / {} |\n",
        c.n_measured, c.n_simulated
    );
    let _ = writeln!(
        md,
        "![overlay](overlay.svg)\n\n![residuals](residuals.svg)\n"
    );
    let _ = writeln!(md, "Notes: σ² per bin = measured + norm²·Var(simulated) (Poisson on both; when conservative rebinning splits a source bin across adjacent destination bins, inter-bin covariance is ignored in diagonal χ²). The KS test is binned and therefore approximate (conservative for wide bins). With photopeak alignment the position difference is 0 by construction and the scale factor carries the gain/calibration difference.");
    if let Some(doi) = &d.doi {
        let _ = writeln!(
            md,
            "\nData: {} ({}), https://doi.org/{doi}, {}.",
            d.authors.join("; "),
            d.year.map(|y| y.to_string()).unwrap_or_default(),
            d.license.id
        );
    }
    w("report.md", md)
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_core::Rng;
    use std::collections::BTreeMap;

    /// Synthetic "detector": photopeak at `mu` with relative σ, plus a flat Compton shelf.
    fn events(n: usize, mu: f64, rel_sigma: f64, seed: u64) -> Vec<f64> {
        let mut r = Rng::new(seed);
        (0..n)
            .map(|_| {
                if r.next_f64() < 0.5 {
                    r.next_normal(mu, rel_sigma * mu)
                } else {
                    r.next_f64() * 0.7 * mu
                }
            })
            .collect()
    }

    fn spectrum(values: &[f64], bins: usize, max: f64) -> Spectrum {
        let mut c = vec![0.0; bins];
        for v in values {
            let i = (v / max * bins as f64).floor();
            if i >= 0.0 && (i as usize) < bins {
                c[i as usize] += 1.0;
            }
        }
        Spectrum {
            name: "m".into(),
            counts: c,
            calibration: vec![0.5 * max / bins as f64, max / bins as f64],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn same_distribution_agrees_and_gain_difference_is_the_scale() {
        // measurement in keV (peak 662), simulation in mV with a different gain (peak 400)
        let meas = spectrum(&events(40_000, 662.0, 0.03, 1), 256, 1000.0);
        let sim = events(80_000, 400.0, 0.03, 2);
        let c = compare(&meas, &sim, &CompareOptions::default()).unwrap();
        assert!(
            (c.scale - 662.0 / 400.0).abs() < 0.01 * c.scale,
            "scale {}",
            c.scale
        );
        assert!(c.d_position_pct.unwrap().abs() < 1e-9);
        assert!(
            c.d_resolution_pp.unwrap().abs() < 0.3,
            "{:?}",
            c.d_resolution_pp
        );
        assert!(c.chi2_ndf < 1.6, "χ²/ndf {}", c.chi2_ndf);
        assert!(c.ks_p > 0.01, "KS p {}", c.ks_p);
        let m = c.measured_peak.unwrap();
        assert!(
            (m.resolution_pct.unwrap() - 100.0 * FWHM_FACTOR * 0.03).abs() < 0.4,
            "{m:?}"
        );
    }

    #[test]
    fn broader_simulation_is_detected() {
        let meas = spectrum(&events(40_000, 662.0, 0.03, 3), 256, 1000.0);
        let sim = events(80_000, 662.0, 0.05, 4);
        let c = compare(&meas, &sim, &CompareOptions::default()).unwrap();
        let expect = 100.0 * FWHM_FACTOR * 0.02;
        assert!(
            (c.d_resolution_pp.unwrap() + expect).abs() < 0.6,
            "{:?}",
            c.d_resolution_pp
        );
        assert!(
            c.chi2_ndf > 3.0 && c.ks_p < 1e-3,
            "χ²/ndf {} p {}",
            c.chi2_ndf,
            c.ks_p
        );

        // without alignment a gain error shows up as a position difference
        let sim = events(80_000, 700.0, 0.03, 5);
        let o = CompareOptions {
            align_photopeak: false,
            ..CompareOptions::default()
        };
        let c = compare(&meas, &sim, &o).unwrap();
        assert!((c.d_position_pct.unwrap() + 100.0 * 38.0 / 662.0).abs() < 0.5);
        assert_eq!(c.scale, 1.0);
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn report_files_are_written() {
        let meas = spectrum(&events(20_000, 662.0, 0.03, 6), 128, 1000.0);
        let sim = events(20_000, 500.0, 0.03, 7);
        let c = compare(&meas, &sim, &CompareOptions::default()).unwrap();
        let lib = crate::load_library(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../calibration/datasets"),
        )
        .unwrap();
        // #1 passes the gate since regression; drop the record check in memory so the report must flag it
        let mut ds = lib.iter().find(|d| d.number == 1).unwrap().clone();
        ds.record_verified = false;
        let ds = &ds;
        let dir = std::env::temp_dir().join("df_calib_report_test");
        let _ = std::fs::remove_dir_all(&dir);
        write_report(
            &dir,
            &c,
            &ReportContext {
                dataset: ds,
                measurement: "synthetic",
                run_id: "r",
            },
        )
        .unwrap();
        for f in [
            "comparison.json",
            "overlay.csv",
            "overlay.svg",
            "residuals.svg",
            "report.md",
        ] {
            assert!(dir.join(f).is_file(), "{f}");
        }
        let md = std::fs::read_to_string(dir.join("report.md")).unwrap();
        assert!(
            md.contains("Qualitative comparison only"),
            "excluded set must be flagged"
        );
        assert!(md.contains("10.25592/uhhfdm.18483"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hand_calculable_small_spectrum_exact_metrics() {
        let csv = "energy [keV],counts,sigma\n10,0,2\n20,50,2\n30,100,2\n40,50,2\n50,0,2\n";
        let ds = crate::import::import_measurement_text(csv, "hand.csv", None).unwrap();
        let sim_x = [10.0, 20.0, 30.0, 40.0, 50.0];
        let sim_c = [0.0, 40.0, 100.0, 60.0, 0.0];
        let sim_ref = SimulatedReference::BinnedSpectrum {
            x: &sim_x,
            counts: &sim_c,
            bin_edges: None,
            live_time_s: None,
        };

        // 1) Counting statistics, no normalization, no axis alignment: 0 free parameters.
        let c_stat = compare_measured(
            &ds,
            sim_ref.clone(),
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                uncertainty_mode: UncertaintyMode::CountingStatistics,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c_stat.normalization, NormalizationMode::None);
        assert!(c_stat.normalization_description.contains("none"));
        assert_eq!(
            c_stat.uncertainty_model,
            UncertaintyModel::CountingStatistics
        );
        assert_eq!(c_stat.n_free_params, 0);
        assert_eq!(c_stat.used_bins, 3);
        assert_eq!(c_stat.ndf, 3);
        assert_eq!(c_stat.residuals, vec![0.0, 10.0, 0.0, -10.0, 0.0]);
        let expect_chi2 = 100.0 / 90.0 + 100.0 / 110.0; // 200/99
        assert!((c_stat.chi2 - expect_chi2).abs() < 1e-12);
        assert!((c_stat.chi2_ndf - expect_chi2 / 3.0).abs() < 1e-12);
        assert!((c_stat.d_position.unwrap() + 1.0).abs() < 1e-9);
        assert!(c_stat.d_fwhm.unwrap().abs() < 1e-9);

        // 2) Area normalization adds 1 free parameter (ndf = 3 - 1 = 2).
        let c_area = compare_measured(
            &ds,
            sim_ref.clone(),
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::Area,
                uncertainty_mode: UncertaintyMode::CountingStatistics,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c_area.normalization, NormalizationMode::Area);
        assert!(c_area.normalization_description.contains("area"));
        assert_eq!(c_area.n_free_params, 1);
        assert_eq!(c_area.ndf, 2);
        assert!((c_area.norm - 1.0).abs() < 1e-12);
        assert!((c_area.chi2_ndf - expect_chi2 / 2.0).abs() < 1e-12);

        // 3) User-only uncertainty (sigma = 2.0 on all 5 bins): chi2 = (10/2)^2 + (-10/2)^2 = 50.
        let c_user = compare_measured(
            &ds,
            sim_ref.clone(),
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                uncertainty_mode: UncertaintyMode::UserOnly,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c_user.uncertainty_model, UncertaintyModel::UserOnly);
        assert_eq!(c_user.used_bins, 5);
        assert_eq!(c_user.ndf, 5);
        assert!((c_user.chi2 - 50.0).abs() < 1e-12);
        assert!((c_user.chi2_ndf - 10.0).abs() < 1e-12);
        assert_eq!(c_user.pull, vec![0.0, 5.0, 0.0, -5.0, 0.0]);
        assert!((c_user.chi2_stat.unwrap() - expect_chi2).abs() < 1e-12);

        // 4) Auto / CombinedQuadrature: var = m_i + s_i + u_i^2 = [4, 94, 204, 114, 4].
        let c_comb = compare_measured(
            &ds,
            sim_ref,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                uncertainty_mode: UncertaintyMode::Auto,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            c_comb.uncertainty_model,
            UncertaintyModel::CombinedQuadrature
        );
        let expect_comb = 100.0 / 94.0 + 100.0 / 114.0;
        assert!((c_comb.chi2 - expect_comb).abs() < 1e-12);
        assert!((c_comb.chi2_ndf - expect_comb / 5.0).abs() < 1e-12);

        // 5) Exact peak position shift (+10 keV) and FWHM broadening (+20 keV).
        let meas_shift = Spectrum {
            name: "m".into(),
            counts: vec![0.0, 0.0, 50.0, 100.0, 50.0, 0.0, 0.0, 0.0],
            calibration: vec![0.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sx8: Vec<f64> = (0..8).map(|i| i as f64 * 10.0).collect();
        let sc8 = [0.0, 0.0, 50.0, 75.0, 100.0, 75.0, 50.0, 0.0];
        let c_pk = compare_binned_spectrum(
            &meas_shift,
            None,
            &sx8,
            &sc8,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::Peak,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c_pk.normalization, NormalizationMode::Peak);
        assert_eq!(c_pk.n_free_params, 1);
        assert!((c_pk.measured_peak.as_ref().unwrap().position - 30.0).abs() < 1e-9);
        assert!((c_pk.measured_peak.as_ref().unwrap().fwhm - 20.0).abs() < 1e-9);
        assert!((c_pk.simulated_peak.as_ref().unwrap().position - 40.0).abs() < 1e-9);
        assert!((c_pk.simulated_peak.as_ref().unwrap().fwhm - 40.0).abs() < 1e-9);
        assert!((c_pk.d_position.unwrap() + 10.0).abs() < 1e-9);
        assert!((c_pk.d_fwhm.unwrap() + 20.0).abs() < 1e-9);
    }

    #[test]
    fn different_bin_widths_conserve_counts_and_compare_cleanly() {
        // Coarse measured (dx=20) vs fine simulated (dx=10), exact match after conservative rebinning
        let meas_coarse = Spectrum {
            name: "coarse".into(),
            counts: vec![20.0, 100.0, 60.0, 20.0],
            calibration: vec![10.0, 20.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sim_fine_x = [5.0, 15.0, 25.0, 35.0, 45.0, 55.0, 65.0, 75.0];
        let sim_fine_c = [10.0, 10.0, 50.0, 50.0, 30.0, 30.0, 10.0, 10.0];
        let c1 = compare_binned_spectrum(
            &meas_coarse,
            None,
            &sim_fine_x,
            &sim_fine_c,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c1.simulated, vec![20.0, 100.0, 60.0, 20.0]);
        assert!(c1.residuals.iter().all(|r| r.abs() < 1e-12));
        assert!(c1.chi2 < 1e-12);

        // Fine measured (dx=10) vs coarse simulated (dx=20) with 2x total statistics
        let meas_fine = Spectrum {
            name: "fine".into(),
            counts: sim_fine_c.to_vec(),
            calibration: vec![5.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sim_coarse_x = [10.0, 30.0, 50.0, 70.0];
        let sim_coarse_c = [40.0, 200.0, 120.0, 40.0];
        let c2 = compare_binned_spectrum(
            &meas_fine,
            None,
            &sim_coarse_x,
            &sim_coarse_c,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::Area,
                ..Default::default()
            },
        )
        .unwrap();
        assert!((c2.norm - 0.5).abs() < 1e-12);
        assert!(c2.residuals.iter().all(|r| r.abs() < 1e-12));
        assert!(c2.chi2 < 1e-12);
        assert_eq!(c2.n_free_params, 1);

        // Non-integer bin-width ratio (src dx=2 vs dst dx=3 on [0, 12]): strictly conserves counts
        let src_edges = [0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0];
        let src_counts = [12.0, 24.0, 36.0, 48.0, 24.0, 6.0];
        let dst_edges = [0.0, 3.0, 6.0, 9.0, 12.0];
        let (rebinned, rvar) = rebin_conservative(&src_edges, &src_counts, &dst_edges).unwrap();
        let sum_src: f64 = src_counts.iter().sum();
        let sum_dst: f64 = rebinned.iter().sum();
        assert!((sum_src - sum_dst).abs() < 1e-12, "{sum_src} vs {sum_dst}");
        // Bin 0 [0,3] = 12 + 0.5*24 = 24; var = 12 + 0.25*24 = 18
        assert!((rebinned[0] - 24.0).abs() < 1e-12);
        assert!((rvar[0] - 18.0).abs() < 1e-12);
    }

    #[test]
    fn unified_csv_chn_n42_and_waveform_comparison() {
        // Same 5-bin spectrum encoded as CSV, ORTEC .chn, and ANSI N42.42
        let csv = "energy [keV],counts\n10,0\n20,50\n30,100\n40,50\n50,0\n";
        let d_csv = crate::import::import_measurement_text(csv, "s.csv", None).unwrap();

        let mut chn = vec![0u8; 32 + 5 * 4 + 512];
        chn[0..2].copy_from_slice(&(-1i16).to_le_bytes());
        chn[12..16].copy_from_slice(&15_000u32.to_le_bytes()); // 300 s live time
        chn[30..32].copy_from_slice(&5u16.to_le_bytes());
        for (i, &c) in [0u32, 50, 100, 50, 0].iter().enumerate() {
            chn[32 + i * 4..36 + i * 4].copy_from_slice(&c.to_le_bytes());
        }
        let tr = 32 + 5 * 4;
        chn[tr..tr + 2].copy_from_slice(&(-102i16).to_le_bytes());
        chn[tr + 4..tr + 8].copy_from_slice(&10.0f32.to_le_bytes());
        chn[tr + 8..tr + 12].copy_from_slice(&10.0f32.to_le_bytes());
        let d_chn = crate::import::import_measurement_bytes(&chn, "s.chn", None).unwrap();

        let n42 = r#"<RadInstrumentData>
          <EnergyCalibration id="c1"><CoefficientValues>10 10</CoefficientValues></EnergyCalibration>
          <Spectrum energyCalibrationReference="c1">
            <LiveTimeDuration>PT300S</LiveTimeDuration>
            <ChannelData>0 50 100 50 0</ChannelData>
          </Spectrum>
        </RadInstrumentData>"#;
        let d_n42 = crate::import::import_measurement_text(n42, "s.n42", None).unwrap();

        let sim_x = [10.0, 20.0, 30.0, 40.0, 50.0];
        let sim_c = [0.0, 80.0, 200.0, 120.0, 0.0]; // 2x live time (600 s), perturbed bins 1 & 3
        let sim_ref = SimulatedReference::BinnedSpectrum {
            x: &sim_x,
            counts: &sim_c,
            bin_edges: None,
            live_time_s: Some(600.0),
        };

        let opts_area = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::Area,
            ..Default::default()
        };
        let r_csv = compare_measured(&d_csv, sim_ref.clone(), &opts_area).unwrap();
        let r_chn = compare_measured(&d_chn, sim_ref.clone(), &opts_area).unwrap();
        let r_n42 = compare_measured(&d_n42, sim_ref.clone(), &opts_area).unwrap();
        assert!((r_csv.chi2 - r_chn.chi2).abs() < 1e-9);
        assert!((r_csv.chi2 - r_n42.chi2).abs() < 1e-9);
        assert!((r_csv.norm - 0.5).abs() < 1e-9);

        // LiveTime normalization on CHN and N42 uses 0 free parameters (300 / 600 = 0.5)
        let opts_lt = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::LiveTime,
            ..Default::default()
        };
        let r_lt = compare_measured(&d_n42, sim_ref, &opts_lt).unwrap();
        assert_eq!(r_lt.normalization, NormalizationMode::LiveTime);
        assert_eq!(r_lt.n_free_params, 0);
        assert!((r_lt.norm - 0.5).abs() < 1e-12);
        assert!(r_lt.normalization_description.contains("live_time"));

        // CSV waveform comparison with exact hand-calculable chi2
        let wf_csv = "t_ns,ch1_mv,sigma_mv\n0,0,1\n1,50,1\n2,100,1\n3,50,1\n4,0,1\n";
        let d_wf = crate::import::import_measurement_text(wf_csv, "pulse.csv", None).unwrap();
        let sim_t = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0];
        let sim_v = [0.0, 25.0, 50.0, 75.0, 102.0, 75.0, 50.0, 25.0, 0.0];
        let rw = compare_measured(
            &d_wf,
            SimulatedReference::Waveform {
                t_ns: &sim_t,
                values: &sim_v,
            },
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(rw.uncertainty_model, UncertaintyModel::UserOnly);
        assert_eq!(rw.n_free_params, 0);
        assert_eq!(rw.used_bins, 5);
        assert_eq!(rw.ndf, 5);
        assert_eq!(rw.residuals, vec![0.0, 0.0, -2.0, 0.0, 0.0]);
        assert!((rw.chi2 - 4.0).abs() < 1e-12);
        assert!((rw.chi2_ndf - 0.8).abs() < 1e-12);
        assert!((rw.measured_peak.as_ref().unwrap().position - 2.0).abs() < 1e-9);
        assert!((rw.measured_peak.as_ref().unwrap().fwhm - 2.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_empty_corrupt_nan_negative_inputs_without_panic() {
        let good_spec = Spectrum {
            name: "g".into(),
            counts: vec![10.0, 20.0, 10.0],
            calibration: vec![10.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let opts = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::None,
            ..Default::default()
        };

        // Empty spectrum
        let empty = Spectrum {
            counts: vec![],
            ..good_spec.clone()
        };
        assert!(
            compare_binned_spectrum(&empty, None, &[10.0, 20.0], &[1.0, 2.0], None, &opts).is_err()
        );

        // NaN in measured counts / simulated counts / user uncertainty / sim events
        let nan_spec = Spectrum {
            counts: vec![10.0, f64::NAN, 10.0],
            ..good_spec.clone()
        };
        assert!(compare_binned_spectrum(
            &nan_spec,
            None,
            &[10.0, 20.0, 30.0],
            &[10.0, 20.0, 10.0],
            None,
            &opts
        )
        .is_err());
        assert!(compare_binned_spectrum(
            &good_spec,
            None,
            &[10.0, 20.0, 30.0],
            &[10.0, f64::NAN, 10.0],
            None,
            &opts
        )
        .is_err());
        assert!(compare_binned_spectrum(
            &good_spec,
            None,
            &[10.0, f64::NAN, 30.0],
            &[10.0, 20.0, 10.0],
            None,
            &opts
        )
        .is_err());
        assert!(compare_binned_spectrum(
            &good_spec,
            None,
            &[10.0, 20.0, 30.0],
            &[10.0, 20.0, 10.0],
            None,
            &CompareOptions {
                user_uncertainty: Some(vec![1.0, f64::NAN, 1.0]),
                ..opts.clone()
            }
        )
        .is_err());

        // Negative counts in measured and simulated
        let neg_spec = Spectrum {
            counts: vec![10.0, -5.0, 10.0],
            ..good_spec.clone()
        };
        assert!(compare_binned_spectrum(
            &neg_spec,
            None,
            &[10.0, 20.0, 30.0],
            &[10.0, 20.0, 10.0],
            None,
            &opts
        )
        .is_err());
        assert!(compare_binned_spectrum(
            &good_spec,
            None,
            &[10.0, 20.0, 30.0],
            &[10.0, -1.0, 10.0],
            None,
            &opts
        )
        .is_err());
        assert!(rebin_conservative(&[0.0, 1.0, 2.0], &[1.0, -2.0], &[0.0, 2.0]).is_err());

        // Negative / mismatched user uncertainty
        assert!(compare_binned_spectrum(
            &good_spec,
            None,
            &[10.0, 20.0, 30.0],
            &[10.0, 20.0, 10.0],
            None,
            &CompareOptions {
                user_uncertainty: Some(vec![1.0, -1.0, 1.0]),
                ..opts.clone()
            }
        )
        .is_err());
        assert!(compare_binned_spectrum(
            &good_spec,
            None,
            &[10.0, 20.0, 30.0],
            &[10.0, 20.0, 10.0],
            None,
            &CompareOptions {
                user_uncertainty: Some(vec![1.0]),
                ..opts.clone()
            }
        )
        .is_err());

        // Waveform NaN & non-overlapping time
        let wf = Waveform {
            name: "w".into(),
            t_ns: vec![0.0, 1.0, 2.0],
            values: vec![0.0, f64::NAN, 0.0],
            unit: "mV".into(),
        };
        assert!(compare_waveform(&wf, &[0.0, 1.0, 2.0], &[0.0, 1.0, 0.0], &opts).is_err());
        let wf_ok = Waveform {
            values: vec![0.0, 10.0, 0.0],
            ..wf
        };
        assert!(compare_waveform(&wf_ok, &[10.0, 11.0, 12.0], &[0.0, 10.0, 0.0], &opts).is_err());
    }

    #[test]
    fn waveform_peak_alignment_shifts_time_without_changing_fwhm() {
        // Measured triangular pulse: peak at t = 20 ns, half-max at 18 and 22 ns -> FWHM = 4 ns.
        let meas_t: Vec<f64> = (0..=30).map(|i| i as f64).collect();
        let meas_v: Vec<f64> = meas_t
            .iter()
            .map(|&t| (100.0 - 25.0 * (t - 20.0).abs()).max(0.0))
            .collect();
        let meas = Waveform {
            name: "meas_pulse".into(),
            t_ns: meas_t,
            values: meas_v,
            unit: "mV".into(),
        };
        let opts = CompareOptions {
            align_photopeak: true,
            normalization: NormalizationMode::None,
            uncertainty_mode: UncertaintyMode::UserOnly,
            user_uncertainty: Some(vec![1.0; 31]),
            ..Default::default()
        };

        // 1) Identical shape shifted to t = 10 ns (FWHM = 4 ns): shift Δt = +10 ns, scale = 1.
        let sim_t: Vec<f64> = (-10..=20).map(|i| i as f64).collect();
        let sim_v: Vec<f64> = sim_t
            .iter()
            .map(|&t| (100.0 - 25.0 * (t - 10.0).abs()).max(0.0))
            .collect();
        let c = compare_waveform(&meas, &sim_t, &sim_v, &opts).unwrap();
        assert!((c.scale - 1.0).abs() < 1e-12);
        assert!((c.axis_shift - 10.0).abs() < 1e-12);
        assert_eq!(c.n_free_params, 1);
        assert!(c
            .normalization_description
            .contains("time shift=+10.000000 ns"));
        assert!((c.measured_peak.as_ref().unwrap().position - 20.0).abs() < 1e-9);
        assert!((c.measured_peak.as_ref().unwrap().fwhm - 4.0).abs() < 1e-9);
        assert!((c.simulated_peak.as_ref().unwrap().position - 20.0).abs() < 1e-9);
        assert!((c.simulated_peak.as_ref().unwrap().fwhm - 4.0).abs() < 1e-9);
        assert!(c.d_position.unwrap().abs() < 1e-9);
        assert!(c.d_fwhm.unwrap().abs() < 1e-9);
        assert!(c.chi2 < 1e-12);

        // 2) Broader simulated pulse (FWHM = 8 ns at t = 10 ns): alignment must preserve FWHM = 8 ns.
        let sim_v_broad: Vec<f64> = sim_t
            .iter()
            .map(|&t| (100.0 - 12.5 * (t - 10.0).abs()).max(0.0))
            .collect();
        let cb = compare_waveform(&meas, &sim_t, &sim_v_broad, &opts).unwrap();
        assert!((cb.scale - 1.0).abs() < 1e-12);
        assert!((cb.axis_shift - 10.0).abs() < 1e-12);
        assert!((cb.simulated_peak.as_ref().unwrap().position - 20.0).abs() < 1e-9);
        assert!((cb.simulated_peak.as_ref().unwrap().fwhm - 8.0).abs() < 1e-9);
        assert!((cb.d_fwhm.unwrap() + 4.0).abs() < 1e-9);

        // 3) Pre-trigger / t = 0 simulated peak also shifts cleanly without dividing by 0.
        let sim_t_zero: Vec<f64> = (-20..=10).map(|i| i as f64).collect();
        let sim_v_zero: Vec<f64> = sim_t_zero
            .iter()
            .map(|&t| (100.0 - 25.0 * t.abs()).max(0.0))
            .collect();
        let cz = compare_waveform(&meas, &sim_t_zero, &sim_v_zero, &opts).unwrap();
        assert!((cz.scale - 1.0).abs() < 1e-12);
        assert!((cz.axis_shift - 20.0).abs() < 1e-12);
        assert!((cz.simulated_peak.as_ref().unwrap().fwhm - 4.0).abs() < 1e-9);
        assert!(cz.chi2 < 1e-12);
    }

    #[test]
    fn waveform_unestimable_baseline_noise_returns_explicit_error() {
        let t: Vec<f64> = (0..10).map(|i| i as f64).collect();
        let sim = vec![0.0, 0.0, 0.0, 0.0, 50.0, 102.0, 50.0, 0.0, 0.0, 0.0];
        let opts = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::None,
            uncertainty_mode: UncertaintyMode::Auto,
            user_uncertainty: None,
            ..Default::default()
        };

        // Flat zero baseline: must fail explicitly instead of silently using sigma = 1.0.
        let wf_flat = Waveform {
            name: "flat".into(),
            t_ns: t.clone(),
            values: vec![0.0, 0.0, 0.0, 0.0, 50.0, 100.0, 50.0, 0.0, 0.0, 0.0],
            unit: "mV".into(),
        };
        let err = compare_waveform(&wf_flat, &t, &sim, &opts).unwrap_err();
        assert!(
            err.contains("baseline noise") && err.contains("user_uncertainty"),
            "{err}"
        );

        // Flat non-zero baseline: sample variance is 0 -> explicit error.
        let wf_const = Waveform {
            name: "const".into(),
            t_ns: t.clone(),
            values: vec![5.0, 5.0, 5.0, 5.0, 55.0, 105.0, 55.0, 5.0, 5.0, 5.0],
            unit: "mV".into(),
        };
        assert!(compare_waveform(&wf_const, &t, &sim, &opts).is_err());

        // Fewer than 4 samples without user_uncertainty -> explicit error.
        let wf_short = Waveform {
            name: "short".into(),
            t_ns: vec![0.0, 1.0, 2.0],
            values: vec![0.0, 10.0, 0.0],
            unit: "mV".into(),
        };
        assert!(compare_waveform(&wf_short, &[0.0, 1.0, 2.0], &[0.0, 10.0, 0.0], &opts).is_err());

        // Positive control: baseline [1, -1, 1, -1] has sample var = 4/3, sigma = sqrt(4/3).
        // Single residual d = -2 at index 5 -> chi2 = (-2)^2 / (4/3) = 3.0.
        let wf_noisy = Waveform {
            name: "noisy".into(),
            t_ns: t.clone(),
            values: vec![1.0, -1.0, 1.0, -1.0, 50.0, 100.0, 50.0, 0.0, 0.0, 0.0],
            unit: "mV".into(),
        };
        let sim_noisy = vec![1.0, -1.0, 1.0, -1.0, 50.0, 102.0, 50.0, 0.0, 0.0, 0.0];
        let c = compare_waveform(&wf_noisy, &t, &sim_noisy, &opts).unwrap();
        let expect_sigma = (4.0_f64 / 3.0).sqrt();
        assert_eq!(c.uncertainty_model, UncertaintyModel::EstimatedNoise);
        assert!(c.sigma.iter().all(|&s| (s - expect_sigma).abs() < 1e-12));
        assert!((c.chi2 - 3.0).abs() < 1e-12);
        assert_eq!(c.used_bins, 10);
        assert_eq!(c.ndf, 10);
        assert!((c.chi2_ndf - 0.3).abs() < 1e-12);
    }

    #[test]
    fn least_squares_normalization_uses_reported_chi2_weights() {
        // 2-bin hand-calculable spectrum: m = [20, 80], s = [10, 20], u = [1, 10].
        // Unweighted LS would give (20*10 + 80*20) / (10^2 + 20^2) = 1800 / 500 = 3.6.
        let meas = Spectrum {
            name: "ls".into(),
            counts: vec![20.0, 80.0],
            calibration: vec![10.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sx = [10.0, 20.0];
        let sc = [10.0, 20.0];

        // 1) UserOnly: w = [1, 0.01] -> c* = (200 + 16) / (100 + 4) = 216/104 = 27/13.
        // chi2 = (20 - 270/13)^2 / 1 + (80 - 540/13)^2 / 100 = 200/13.
        let c_user = compare_binned_spectrum(
            &meas,
            None,
            &sx,
            &sc,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::LeastSquares,
                uncertainty_mode: UncertaintyMode::UserOnly,
                user_uncertainty: Some(vec![1.0, 10.0]),
                ..Default::default()
            },
        )
        .unwrap();
        assert!((c_user.norm - 27.0 / 13.0).abs() < 1e-12);
        assert!((c_user.chi2 - 200.0 / 13.0).abs() < 1e-12);

        // 2) CountingStatistics: chi2(c) = (20-10c)^2/(20+10c^2) + (80-20c)^2/(80+20c^2).
        // Exact dchi2/dc = 0 <=> (2-c)/(2+c^2)^2 + 4*(4-c)/(4+c^2)^2 = 0.
        let c_stat = compare_binned_spectrum(
            &meas,
            None,
            &sx,
            &sc,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::LeastSquares,
                uncertainty_mode: UncertaintyMode::CountingStatistics,
                ..Default::default()
            },
        )
        .unwrap();
        let chi2_stat = |c: f64| {
            (20.0 - 10.0 * c).powi(2) / (20.0 + 10.0 * c * c)
                + (80.0 - 20.0 * c).powi(2) / (80.0 + 20.0 * c * c)
        };
        let stat_grad =
            |c: f64| (2.0 - c) / (2.0 + c * c).powi(2) + 4.0 * (4.0 - c) / (4.0 + c * c).powi(2);
        assert!(
            (c_stat.norm - 3.6).abs() > 0.05,
            "must differ from unweighted LS"
        );
        assert!(stat_grad(c_stat.norm).abs() < 1e-11, "c={}", c_stat.norm);
        assert!((c_stat.chi2 - chi2_stat(c_stat.norm)).abs() < 1e-12);
        assert!(c_stat.chi2 < chi2_stat(c_stat.norm - 1e-4));
        assert!(c_stat.chi2 < chi2_stat(c_stat.norm + 1e-4));
        assert!(c_stat.chi2 < chi2_stat(3.6));

        // 3) CombinedQuadrature: a = [21, 180], v = [10, 20].
        let c_comb = compare_binned_spectrum(
            &meas,
            None,
            &sx,
            &sc,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::LeastSquares,
                uncertainty_mode: UncertaintyMode::CombinedQuadrature,
                user_uncertainty: Some(vec![1.0, 10.0]),
                ..Default::default()
            },
        )
        .unwrap();
        let chi2_comb = |c: f64| {
            (20.0 - 10.0 * c).powi(2) / (21.0 + 10.0 * c * c)
                + (80.0 - 20.0 * c).powi(2) / (180.0 + 20.0 * c * c)
        };
        let dchi2_comb = |c: f64| {
            -2.0 * (20.0 - 10.0 * c) * (10.0 * 21.0 + 20.0 * 10.0 * c)
                / (21.0 + 10.0 * c * c).powi(2)
                - 2.0 * (80.0 - 20.0 * c) * (20.0 * 180.0 + 80.0 * 20.0 * c)
                    / (180.0 + 20.0 * c * c).powi(2)
        };
        assert!(dchi2_comb(c_comb.norm).abs() < 1e-11, "c={}", c_comb.norm);
        assert!((c_comb.chi2 - chi2_comb(c_comb.norm)).abs() < 1e-12);
        assert!(c_comb.chi2 < chi2_comb(c_comb.norm - 1e-4));
        assert!(c_comb.chi2 < chi2_comb(c_comb.norm + 1e-4));
        assert!(c_comb.chi2 < chi2_comb(3.6));

        // 4) Waveform LeastSquares with UserOnly weights matches closed-form weighted normal eq.
        let wf = Waveform {
            name: "wf_ls".into(),
            t_ns: vec![0.0, 1.0],
            values: vec![20.0, 80.0],
            unit: "mV".into(),
        };
        let cw = compare_waveform(
            &wf,
            &[0.0, 1.0],
            &[10.0, 20.0],
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::LeastSquares,
                uncertainty_mode: UncertaintyMode::UserOnly,
                user_uncertainty: Some(vec![1.0, 10.0]),
                ..Default::default()
            },
        )
        .unwrap();
        assert!((cw.norm - 27.0 / 13.0).abs() < 1e-12);
        assert!((cw.chi2 - 200.0 / 13.0).abs() < 1e-12);
    }

    #[test]
    fn combined_quadrature_overflow_includes_user_uncertainty() {
        // 12 channels at x = 10, 20, ..., 120; window = [10, 100] -> channels 10 & 11 overflow.
        // In-window counts match identically (residuals = 0); overflow has m_over = 30, s_over = 10.
        let mut counts = vec![0.0; 12];
        counts[2] = 50.0; // x = 30
        counts[3] = 100.0; // x = 40
        counts[4] = 50.0; // x = 50
        counts[10] = 20.0; // x = 110 (overflow)
        counts[11] = 10.0; // x = 120 (overflow)
        let meas = Spectrum {
            name: "over".into(),
            counts,
            calibration: vec![10.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let mut sim_events = Vec::with_capacity(210);
        sim_events.extend_from_slice(&[30.0; 50]);
        sim_events.extend_from_slice(&[40.0; 100]);
        sim_events.extend_from_slice(&[50.0; 50]);
        sim_events.extend_from_slice(&[110.0; 10]);

        // User uncertainties: 1.0 in window; 3.0 and 4.0 on overflow bins -> u_over^2 = 9 + 16 = 25.
        let mut user_unc = vec![1.0; 12];
        user_unc[10] = 3.0;
        user_unc[11] = 4.0;

        let c = compare(
            &meas,
            &sim_events,
            &CompareOptions {
                align_photopeak: false,
                window: Some((10.0, 100.0)),
                normalization: NormalizationMode::None,
                uncertainty_mode: UncertaintyMode::CombinedQuadrature,
                user_uncertainty: Some(user_unc.clone()),
                ..Default::default()
            },
        )
        .unwrap();

        // Pure stat overflow: var_stat = 30 + 10 = 40 -> chi2_stat = (30 - 10)^2 / 40 = 10.0.
        // CombinedQuadrature overflow: var = 40 + 25 = 65 -> chi2 = (30 - 10)^2 / 65 = 400 / 65.
        assert_eq!(c.uncertainty_model, UncertaintyModel::CombinedQuadrature);
        assert_eq!(c.used_bins, 11);
        assert_eq!(c.ndf, 11);
        assert!((c.chi2_stat.unwrap() - 10.0).abs() < 1e-12);
        assert!((c.chi2 - 400.0 / 65.0).abs() < 1e-12);

        // LeastSquares with CombinedQuadrature must minimize the same overflow-inclusive chi2.
        let c_ls = compare(
            &meas,
            &sim_events,
            &CompareOptions {
                align_photopeak: false,
                window: Some((10.0, 100.0)),
                normalization: NormalizationMode::LeastSquares,
                uncertainty_mode: UncertaintyMode::CombinedQuadrature,
                user_uncertainty: Some(user_unc),
                ..Default::default()
            },
        )
        .unwrap();
        let total_chi2 = |norm: f64| -> f64 {
            let in_win_sum = (50.0 - 50.0 * norm).powi(2) / (51.0 + 50.0 * norm * norm)
                + (100.0 - 100.0 * norm).powi(2) / (101.0 + 100.0 * norm * norm)
                + (50.0 - 50.0 * norm).powi(2) / (51.0 + 50.0 * norm * norm);
            let over = (30.0 - 10.0 * norm).powi(2) / (30.0 + 10.0 * norm * norm + 25.0);
            in_win_sum + over
        };
        assert!((c_ls.chi2 - total_chi2(c_ls.norm)).abs() < 1e-12);
        assert!(c_ls.chi2 < total_chi2(c_ls.norm - 1e-4));
        assert!(c_ls.chi2 < total_chi2(c_ls.norm + 1e-4));
        assert!(c_ls.chi2 < total_chi2(1.0));
    }

    #[test]
    fn fwhm_constant_is_consistent_from_df_core() {
        let exact = 2.0 * (2.0_f64 * std::f64::consts::LN_2).sqrt();
        assert!((FWHM_FACTOR - exact).abs() < 1e-15);

        // Exact noiseless Gaussian: mu = 500.0, sigma = 10.0 on 100 bins [400..598].
        let xs: Vec<f64> = (0..100).map(|i| 400.0 + 2.0 * i as f64).collect();
        let ys: Vec<f64> = xs
            .iter()
            .map(|&x| 1000.0 * (-0.5 * ((x - 500.0) / 10.0).powi(2)).exp())
            .collect();
        let meas = Spectrum {
            name: "gauss".into(),
            counts: ys.clone(),
            calibration: vec![400.0, 2.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let c = compare_binned_spectrum(
            &meas,
            None,
            &xs,
            &ys,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                ..Default::default()
            },
        )
        .unwrap();
        let p = c.measured_peak.unwrap();
        assert_eq!(p.method, PeakEstimationMethod::GaussianFit);
        assert!((p.sigma - 10.0).abs() < 1e-5);
        assert!((p.fwhm - FWHM_FACTOR * p.sigma).abs() < 1e-12);
        assert!(
            (p.fwhm - 2.3548 * p.sigma).abs() > 1e-4,
            "must use full df_core::peak::FWHM_FACTOR, not truncated 2.3548"
        );
        assert!(
            (p.resolution_pct.unwrap() - 100.0 * FWHM_FACTOR * p.sigma / p.position).abs() < 1e-12
        );

        // Direct estimator must use the exact same FWHM_FACTOR constant.
        let p_dir = estimate_peak_direct(
            &[10.0, 20.0, 30.0, 40.0, 50.0],
            &[0.0, 50.0, 100.0, 50.0, 0.0],
            false,
        )
        .unwrap();
        assert!((p_dir.fwhm - 20.0).abs() < 1e-12);
        assert!((p_dir.sigma - 20.0 / FWHM_FACTOR).abs() < 1e-12);
    }

    #[test]
    fn peak_output_reports_gaussian_fit_vs_direct_fallback() {
        // 1) 5-bin spectrum: too few bins for 5-param Gaussian LM fit -> direct_fallback.
        let small_meas = Spectrum {
            name: "small".into(),
            counts: vec![0.0, 50.0, 100.0, 50.0, 0.0],
            calibration: vec![10.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sx = [10.0, 20.0, 30.0, 40.0, 50.0];
        let sc = [0.0, 50.0, 100.0, 50.0, 0.0];
        let c_fb = compare_binned_spectrum(
            &small_meas,
            None,
            &sx,
            &sc,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                ..Default::default()
            },
        )
        .unwrap();
        let mp_fb = c_fb.measured_peak.as_ref().unwrap();
        let sp_fb = c_fb.simulated_peak.as_ref().unwrap();
        assert_eq!(mp_fb.method, PeakEstimationMethod::DirectFallback);
        assert!(mp_fb.used_fallback);
        assert_eq!(sp_fb.method, PeakEstimationMethod::DirectFallback);
        assert!(sp_fb.used_fallback);
        let json_fb = serde_json::to_string(&c_fb).unwrap();
        assert!(json_fb.contains("\"method\":\"direct_fallback\""));
        assert!(json_fb.contains("\"used_fallback\":true"));

        // 2) Well-resolved 100-bin Gaussian spectrum -> gaussian_fit (not fallback).
        let xs: Vec<f64> = (0..100).map(|i| 400.0 + 2.0 * i as f64).collect();
        let ys: Vec<f64> = xs
            .iter()
            .map(|&x| 1000.0 * (-0.5 * ((x - 500.0) / 12.0).powi(2)).exp() + 10.0)
            .collect();
        let gauss_meas = Spectrum {
            name: "gauss".into(),
            counts: ys.clone(),
            calibration: vec![400.0, 2.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let c_fit = compare_binned_spectrum(
            &gauss_meas,
            None,
            &xs,
            &ys,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                ..Default::default()
            },
        )
        .unwrap();
        let mp_fit = c_fit.measured_peak.as_ref().unwrap();
        let sp_fit = c_fit.simulated_peak.as_ref().unwrap();
        assert_eq!(mp_fit.method, PeakEstimationMethod::GaussianFit);
        assert!(!mp_fit.used_fallback);
        assert_eq!(sp_fit.method, PeakEstimationMethod::GaussianFit);
        assert!(!sp_fit.used_fallback);
        let json_fit = serde_json::to_string(&c_fit).unwrap();
        assert!(json_fit.contains("\"method\":\"gaussian_fit\""));
        assert!(json_fit.contains("\"used_fallback\":false"));

        // 3) Waveform comparison uses direct non-parametric estimation directly (not a fallback).
        let wf = Waveform {
            name: "w".into(),
            t_ns: vec![0.0, 1.0, 2.0, 3.0, 4.0],
            values: vec![0.0, 50.0, 100.0, 50.0, 0.0],
            unit: "mV".into(),
        };
        let c_wf = compare_waveform(
            &wf,
            &[0.0, 1.0, 2.0, 3.0, 4.0],
            &[0.0, 50.0, 100.0, 50.0, 0.0],
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::None,
                uncertainty_mode: UncertaintyMode::UserOnly,
                user_uncertainty: Some(vec![1.0; 5]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            c_wf.measured_peak.as_ref().unwrap().method,
            PeakEstimationMethod::Direct
        );
        assert!(!c_wf.measured_peak.as_ref().unwrap().used_fallback);
    }

    #[test]
    fn waveform_resolution_pct_is_none_in_time_domain() {
        // Positive pulse with non-zero t_peak = 20 ns, FWHM = 4 ns:
        // FWHM / t_peak would arbitrarily depend on trigger offset and is unphysical.
        let t: Vec<f64> = (0..=40).map(|i| i as f64).collect();
        let meas_v: Vec<f64> = t
            .iter()
            .map(|&x| (100.0 - 25.0 * (x - 20.0).abs()).max(0.0))
            .collect();
        let sim_v: Vec<f64> = t
            .iter()
            .map(|&x| (100.0 - 20.0 * (x - 22.0).abs()).max(0.0))
            .collect();
        let wf = Waveform {
            name: "pos_pulse".into(),
            t_ns: t.clone(),
            values: meas_v.clone(),
            unit: "mV".into(),
        };

        for align in [false, true] {
            let c = compare_waveform(
                &wf,
                &t,
                &sim_v,
                &CompareOptions {
                    align_photopeak: align,
                    normalization: NormalizationMode::None,
                    uncertainty_mode: UncertaintyMode::UserOnly,
                    user_uncertainty: Some(vec![1.0; t.len()]),
                    ..Default::default()
                },
            )
            .unwrap();
            let mp = c.measured_peak.as_ref().unwrap();
            let sp = c.simulated_peak.as_ref().unwrap();
            assert_eq!(mp.resolution_pct, None);
            assert_eq!(sp.resolution_pct, None);
            assert_eq!(c.d_resolution_pp, None);
            assert!((mp.fwhm - 4.0).abs() < 1e-9);
            assert!((sp.fwhm - 5.0).abs() < 1e-9);
            assert!((c.d_fwhm.unwrap() + 1.0).abs() < 1e-9);
        }

        // Direct peak helper: waveform mode (allow_negative_pulse=true) -> None;
        // spectrum fallback mode (allow_negative_pulse=false) -> Some(100 * FWHM / pos).
        let p_wf = estimate_peak_direct(&t, &meas_v, true).unwrap();
        assert_eq!(p_wf.resolution_pct, None);
        let p_spec = estimate_peak_direct(&t, &meas_v, false).unwrap();
        assert!((p_spec.resolution_pct.unwrap() - 20.0).abs() < 1e-9);
    }

    #[test]
    fn estimated_noise_checks_pre_pulse_baseline_and_small_n_returns_err() {
        let auto_opts = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::None,
            uncertainty_mode: UncertaintyMode::Auto,
            user_uncertainty: None,
            ..Default::default()
        };

        // 1) Small N (0, 1, 2, 3): must return Err without panicking in clamp(4, 32.min(n)).
        for n in 0..=3 {
            let t: Vec<f64> = (0..n).map(|i| i as f64).collect();
            let v: Vec<f64> = (0..n)
                .map(|i| if i & 1 == 0 { 1.0 } else { -1.0 })
                .collect();
            let wf = Waveform {
                name: format!("tiny_{n}"),
                t_ns: t.clone(),
                values: v.clone(),
                unit: "mV".into(),
            };
            let res = compare_waveform(&wf, &t, &v, &auto_opts);
            assert!(res.is_err(), "n={n} must return Err without panic");
        }

        // N = 4: baseline covers all 4 samples -> Ok (non-zero std) with non-pre-pulse warning.
        let t4 = vec![0.0, 1.0, 2.0, 3.0];
        let v4 = vec![1.0, -1.0, 50.0, 1.0];
        let wf4 = Waveform {
            name: "n4".into(),
            t_ns: t4.clone(),
            values: v4.clone(),
            unit: "mV".into(),
        };
        let c4 = compare_waveform(&wf4, &t4, &v4, &auto_opts).unwrap();
        assert!(
            c4.warnings.iter().any(|w| w.contains("EstimatedNoise")),
            "n=4 full-trace baseline must warn: {:?}",
            c4.warnings
        );

        // 2) Clean pre-pulse baseline (positive and negative pulses): zero warnings.
        let t40: Vec<f64> = (0..40).map(|i| i as f64).collect();
        let make_clean = |sign: f64| -> Vec<f64> {
            t40.iter()
                .enumerate()
                .map(|(i, &x)| {
                    let noise = if i & 1 == 0 { 0.2 } else { -0.2 };
                    noise + sign * 100.0 * (-0.5 * ((x - 20.0) / 2.0).powi(2)).exp()
                })
                .collect()
        };
        for sign in [1.0, -1.0] {
            let v = make_clean(sign);
            let wf = Waveform {
                name: "clean".into(),
                t_ns: t40.clone(),
                values: v.clone(),
                unit: "mV".into(),
            };
            let c = compare_waveform(&wf, &t40, &v, &auto_opts).unwrap();
            assert_eq!(c.uncertainty_model, UncertaintyModel::EstimatedNoise);
            assert!(
                c.warnings.is_empty(),
                "clean pre-pulse waveform (sign={sign}) must not warn: {:?}",
                c.warnings
            );
        }

        // 3) Pulse starting / peaking at t = 0 (no pre-pulse baseline): must warn.
        let v_t0: Vec<f64> = t40
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let noise = if i & 1 == 0 { 0.2 } else { -0.2 };
                noise + 100.0 * (-x / 3.0).exp()
            })
            .collect();
        let wf_t0 = Waveform {
            name: "pulse_at_t0".into(),
            t_ns: t40.clone(),
            values: v_t0.clone(),
            unit: "mV".into(),
        };
        let c_t0 = compare_waveform(&wf_t0, &t40, &v_t0, &auto_opts).unwrap();
        assert!(
            c_t0.warnings.iter().any(|w| w.contains("EstimatedNoise")),
            "pulse at t=0 must warn: {:?}",
            c_t0.warnings
        );

        // UserOnly uncertainty on the same t = 0 pulse must NOT emit an EstimatedNoise warning.
        let c_t0_user = compare_waveform(
            &wf_t0,
            &t40,
            &v_t0,
            &CompareOptions {
                uncertainty_mode: UncertaintyMode::UserOnly,
                user_uncertainty: Some(vec![0.5; t40.len()]),
                ..auto_opts.clone()
            },
        )
        .unwrap();
        assert!(c_t0_user.warnings.is_empty(), "{:?}", c_t0_user.warnings);

        // 4) Pulse rising edge intruding into [0..4] (peak at t = 7, bl_n = 4): must warn.
        let mut v_edge = make_clean(1.0);
        for (i, slot) in v_edge.iter_mut().enumerate() {
            let x = i as f64;
            let noise = if i & 1 == 0 { 0.2 } else { -0.2 };
            *slot = noise + 100.0 * (-0.5 * ((x - 7.0) / 2.2).powi(2)).exp();
        }
        let wf_edge = Waveform {
            name: "edge_in_bl".into(),
            t_ns: t40.clone(),
            values: v_edge.clone(),
            unit: "mV".into(),
        };
        let c_edge = compare_waveform(&wf_edge, &t40, &v_edge, &auto_opts).unwrap();
        assert!(
            c_edge.warnings.iter().any(|w| w.contains("EstimatedNoise")),
            "pulse rising edge inside baseline window must warn: {:?}",
            c_edge.warnings
        );

        // 5) Prior pile-up decaying tail inside [0..4] while main peak is at t = 25: must warn.
        let v_pileup: Vec<f64> = t40
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let noise = if i & 1 == 0 { 0.2 } else { -0.2 };
                let tail = 40.0 * (-x / 2.5).exp();
                let main_pulse = 100.0 * (-0.5 * ((x - 25.0) / 2.0).powi(2)).exp();
                noise + tail + main_pulse
            })
            .collect();
        let wf_pileup = Waveform {
            name: "pileup_tail".into(),
            t_ns: t40.clone(),
            values: v_pileup.clone(),
            unit: "mV".into(),
        };
        let c_pileup = compare_waveform(&wf_pileup, &t40, &v_pileup, &auto_opts).unwrap();
        assert!(
            c_pileup
                .warnings
                .iter()
                .any(|w| w.contains("EstimatedNoise")),
            "pile-up tail in baseline window must warn: {:?}",
            c_pileup.warnings
        );
    }

    #[test]
    fn solve_weighted_least_squares_scale_matches_dense_grid_on_narrow_and_multimodal_chi2() {
        let eval_chi2 = |terms: &[(f64, f64, f64, f64)], c: f64| -> f64 {
            let mut sum = 0.0;
            for &(m, s, v, u2) in terms {
                let var = m + c * c * v + u2;
                if var > 0.0 {
                    let d = m - c * s;
                    sum += d * d / var;
                }
            }
            sum
        };
        let eval_dchi2 = |terms: &[(f64, f64, f64, f64)], c: f64| -> f64 {
            let mut sum = 0.0;
            for &(m, s, v, u2) in terms {
                let a = m + u2;
                let var = a + c * c * v;
                if var > 0.0 {
                    sum += -2.0 * (m - c * s) * (s * a + m * v * c) / (var * var);
                }
            }
            sum
        };
        let dense_grid_best =
            |terms: &[(f64, f64, f64, f64)], lo: f64, hi: f64, n_pts: usize| -> (f64, f64) {
                let lr = (hi / lo).ln();
                let mut best_c = lo;
                let mut best_v = eval_chi2(terms, lo);
                for k in 1..=n_pts {
                    let c = lo * (lr * (k as f64 / n_pts as f64)).exp();
                    let v = eval_chi2(terms, c);
                    if v < best_v {
                        best_v = v;
                        best_c = c;
                    }
                }
                (best_c, best_v)
            };

        // 1) Bimodal χ²(c) with two distinct local minima near c = 1 and c = 100 separated by a
        //    high barrier near c = 10; test both left-deeper and right-deeper global minima.
        let bimodal_right_deeper = vec![
            (1000.0, 1000.0, 1000.0, 0.0), // notch at r = 1.0, height 1000
            (1200.0, 12.0, 0.12, 0.0),     // deeper notch at r = 100.0, height 1200
        ];
        assert!(
            eval_chi2(&bimodal_right_deeper, 10.0) > eval_chi2(&bimodal_right_deeper, 1.0) + 400.0
                && eval_chi2(&bimodal_right_deeper, 10.0)
                    > eval_chi2(&bimodal_right_deeper, 100.0) + 400.0,
            "test case must have a genuine multimodal barrier"
        );
        let c_right = solve_weighted_least_squares_scale(&bimodal_right_deeper).unwrap();
        let (dg_c, dg_v) = dense_grid_best(&bimodal_right_deeper, 0.5, 200.0, 20_000);
        let v_right = eval_chi2(&bimodal_right_deeper, c_right);
        assert!(
            c_right > 50.0,
            "must pick right global minimum, got {c_right}"
        );
        assert!(
            v_right <= dg_v + 1e-10 * dg_v.max(1.0),
            "solved {v_right} vs dense grid {dg_v} at {dg_c}"
        );
        assert!(eval_dchi2(&bimodal_right_deeper, c_right).abs() < 1e-8);

        let bimodal_left_deeper = vec![
            (1200.0, 1200.0, 1200.0, 0.0), // deeper notch at r = 1.0
            (1000.0, 10.0, 0.1, 0.0),      // shallower notch at r = 100.0
        ];
        let c_left = solve_weighted_least_squares_scale(&bimodal_left_deeper).unwrap();
        let (_, dg_v_l) = dense_grid_best(&bimodal_left_deeper, 0.5, 200.0, 20_000);
        let v_left = eval_chi2(&bimodal_left_deeper, c_left);
        assert!(c_left < 5.0, "must pick left global minimum, got {c_left}");
        assert!(v_left <= dg_v_l + 1e-10 * dg_v_l.max(1.0));
        assert!(eval_dchi2(&bimodal_left_deeper, c_left).abs() < 1e-8);

        // 2) Trimodal χ²(c) across 4+ decades where the middle valley (c ~ 2.5) is globally best.
        let trimodal = vec![
            (1000.0, 20_000.0, 400_000.0, 0.0), // notch at r = 0.05, height 1000
            (1500.0, 600.0, 240.0, 0.0),        // deepest notch at r = 2.5, height 1500
            (1000.0, 5.0, 0.025, 0.0),          // notch at r = 200.0, height 1000
        ];
        let c_tri = solve_weighted_least_squares_scale(&trimodal).unwrap();
        let (_, dg_v_tri) = dense_grid_best(&trimodal, 1e-3, 1e3, 25_000);
        let v_tri = eval_chi2(&trimodal, c_tri);
        assert!(
            (1.0..10.0).contains(&c_tri),
            "must pick middle global minimum, got {c_tri}"
        );
        assert!(v_tri <= dg_v_tri + 1e-10 * dg_v_tri.max(1.0));
        assert!(eval_dchi2(&trimodal, c_tri).abs() < 1e-8);

        // 3) Narrow global minimum inside a 24-decade [lo, hi] span (1e-12 .. 1e12) with
        //    competing local minimum: a coarse 64-point log grid steps over the valley, whereas
        //    the anchor-augmented solver matches the dense grid around the valley.
        let wide_narrow = vec![
            (1e-12, 1.0, 1.0, 0.0),             // weak outlier pinning lo = 1e-12
            (1.0, 1e-12, 1e-12, 0.0),           // weak outlier pinning hi = 1e12
            (2000.0, 20_000.0, 200_000.0, 0.0), // competing notch at r = 0.1
            (3650.0, 1000.0, 273.97, 0.0),      // deeper global notch at r = 3.65
            (1500.0, 15.0, 0.15, 0.0),          // third competing notch at r = 100.0
        ];
        let c_wn = solve_weighted_least_squares_scale(&wide_narrow).unwrap();
        let (dg_wn_c, dg_wn_v) = dense_grid_best(&wide_narrow, 0.01, 500.0, 30_000);
        let v_wn = eval_chi2(&wide_narrow, c_wn);
        assert!(
            (c_wn - dg_wn_c).abs() / dg_wn_c < 1e-3,
            "narrow wide-range minimum mismatch: solved c={c_wn} (chi2={v_wn}) vs dense c={dg_wn_c} (chi2={dg_wn_v})"
        );
        assert!(v_wn <= dg_wn_v + 1e-10 * dg_wn_v.max(1.0));
        assert!(eval_dchi2(&wide_narrow, c_wn).abs() < 1e-8);

        // 4) Zero-measured weighted bin (m = 0, u > 0) pulling minimum far below c_min_pos.
        let zero_m = vec![
            (100.0, 10.0, 10.0, 0.0), // r = 10.0
            (200.0, 10.0, 10.0, 0.0), // r = 20.0
            (0.0, 500.0, 10.0, 1.0),  // m = 0 with small u = 1 pulls c << 10
        ];
        let c_zm = solve_weighted_least_squares_scale(&zero_m).unwrap();
        let (dg_zm_c, dg_zm_v) = dense_grid_best(&zero_m, 1e-6, 20.0, 30_000);
        let v_zm = eval_chi2(&zero_m, c_zm);
        assert!(
            c_zm < 10.0,
            "m=0 weighted term must pull c < c_min_pos, got {c_zm}"
        );
        assert!(
            v_zm <= dg_zm_v + 1e-10 * dg_zm_v.max(1.0),
            "solved {v_zm} at {c_zm} vs dense {dg_zm_v} at {dg_zm_c}"
        );
        assert!(eval_dchi2(&zero_m, c_zm).abs() < 1e-7);
    }

    #[test]
    fn rebinning_warns_about_ignored_interbin_covariance_when_bins_split() {
        let opts = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::None,
            ..Default::default()
        };

        // 1) Fractional bin-width ratio (sim dx=2 -> meas dx=3): source bins split across
        //    adjacent destination bins -> inter-bin covariance is non-zero and must warn.
        let meas_dx3 = Spectrum {
            name: "dx3".into(),
            counts: vec![24.0, 48.0, 60.0, 18.0],
            calibration: vec![1.5, 3.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sim_x_dx2 = [1.0, 3.0, 5.0, 7.0, 9.0, 11.0];
        let sim_c_dx2 = [12.0, 24.0, 36.0, 48.0, 24.0, 6.0];
        let c_split =
            compare_binned_spectrum(&meas_dx3, None, &sim_x_dx2, &sim_c_dx2, None, &opts).unwrap();
        assert!(
            c_split
                .warnings
                .iter()
                .any(|w| w.contains("kovaryans") && w.contains("covariance")),
            "split-bin rebinning must warn about ignored inter-bin covariance: {:?}",
            c_split.warnings
        );

        // 2) Exact 2-to-1 integer coalescing (sim dx=10 -> meas dx=20): no source bin is split
        //    across multiple destination bins -> exact zero inter-bin covariance -> no warning.
        let meas_coarse = Spectrum {
            name: "coarse".into(),
            counts: vec![20.0, 100.0, 60.0, 20.0],
            calibration: vec![10.0, 20.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sim_fine_x = [5.0, 15.0, 25.0, 35.0, 45.0, 55.0, 65.0, 75.0];
        let sim_fine_c = [10.0, 10.0, 50.0, 50.0, 30.0, 30.0, 10.0, 10.0];
        let c_coalesce =
            compare_binned_spectrum(&meas_coarse, None, &sim_fine_x, &sim_fine_c, None, &opts)
                .unwrap();
        assert!(
            c_coalesce.warnings.is_empty(),
            "exact integer coalescing has zero inter-bin covariance: {:?}",
            c_coalesce.warnings
        );

        // 3) Identical bin grids: no rebinning split -> no covariance warning.
        let c_ident = compare_binned_spectrum(
            &meas_coarse,
            None,
            &[10.0, 30.0, 50.0, 70.0],
            &[20.0, 100.0, 60.0, 20.0],
            None,
            &opts,
        )
        .unwrap();
        assert!(c_ident.warnings.is_empty(), "{:?}", c_ident.warnings);
    }

    #[test]
    fn d_fwhm_sign_is_meas_minus_sim_for_both_broader_and_narrower_measured() {
        // 1) Event-list compare() (path used by /api/user-compare):
        //    Measured broader than simulated -> d_fwhm > 0 (meas - sim).
        let meas_broad = spectrum(&events(40_000, 662.0, 0.06, 101), 256, 1000.0);
        let sim_narrow = events(60_000, 500.0, 0.025, 102);
        for align in [true, false] {
            let sim_for_mode = if align {
                sim_narrow.clone()
            } else {
                events(60_000, 662.0, 0.025, 103)
            };
            let c = compare(
                &meas_broad,
                &sim_for_mode,
                &CompareOptions {
                    align_photopeak: align,
                    ..CompareOptions::default()
                },
            )
            .unwrap();
            let mp = c.measured_peak.as_ref().expect("measured_peak");
            let sp = c.simulated_peak.as_ref().expect("simulated_peak");
            let df = c.d_fwhm.expect("d_fwhm");
            assert!(
                mp.fwhm > sp.fwhm,
                "align={align}: expected meas FWHM > sim FWHM ({} vs {})",
                mp.fwhm,
                sp.fwhm
            );
            assert!(
                df > 0.0,
                "align={align}: d_fwhm must be positive (meas - sim) when meas FWHM > sim FWHM, got {df}"
            );
            assert!((df - (mp.fwhm - sp.fwhm)).abs() < 1e-12);
            assert!(c.d_resolution_pp.expect("d_resolution_pp") > 0.0);
        }

        // 2) Event-list compare(): measured narrower than simulated -> d_fwhm < 0 (meas - sim).
        let meas_narrow = spectrum(&events(40_000, 662.0, 0.025, 104), 256, 1000.0);
        let sim_broad = events(60_000, 500.0, 0.06, 105);
        let c_neg = compare(&meas_narrow, &sim_broad, &CompareOptions::default()).unwrap();
        let mp_n = c_neg.measured_peak.as_ref().expect("measured_peak");
        let sp_b = c_neg.simulated_peak.as_ref().expect("simulated_peak");
        let df_neg = c_neg.d_fwhm.expect("d_fwhm");
        assert!(mp_n.fwhm < sp_b.fwhm);
        assert!(
            df_neg < 0.0,
            "d_fwhm must be negative (meas - sim) when meas FWHM < sim FWHM, got {df_neg}"
        );
        assert!((df_neg - (mp_n.fwhm - sp_b.fwhm)).abs() < 1e-12);
        assert!(c_neg.d_resolution_pp.expect("d_resolution_pp") < 0.0);

        // 3) Deterministic binned Gaussians: exact magnitude and sign for both directions.
        let xs: Vec<f64> = (0..200).map(|i| 400.0 + 2.0 * i as f64).collect();
        let gauss = |sigma: f64| -> Vec<f64> {
            xs.iter()
                .map(|&x| 2000.0 * (-0.5 * ((x - 600.0) / sigma).powi(2)).exp() + 10.0)
                .collect()
        };
        let y_broad = gauss(20.0);
        let y_narrow = gauss(10.0);
        let mk_spec = |counts: Vec<f64>| Spectrum {
            name: "g".into(),
            counts,
            calibration: vec![400.0, 2.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let opts_bin = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::None,
            ..Default::default()
        };
        let c_pos_bin = compare_binned_spectrum(
            &mk_spec(y_broad.clone()),
            None,
            &xs,
            &y_narrow,
            None,
            &opts_bin,
        )
        .unwrap();
        let c_neg_bin =
            compare_binned_spectrum(&mk_spec(y_narrow), None, &xs, &y_broad, None, &opts_bin)
                .unwrap();
        let expect_delta = FWHM_FACTOR * 10.0;
        assert!(
            (c_pos_bin.d_fwhm.unwrap() - expect_delta).abs() < 1e-3,
            "expected +{expect_delta}, got {:?}",
            c_pos_bin.d_fwhm
        );
        assert!(
            (c_neg_bin.d_fwhm.unwrap() + expect_delta).abs() < 1e-3,
            "expected -{expect_delta}, got {:?}",
            c_neg_bin.d_fwhm
        );
    }

    #[test]
    fn gd2_peak_diffs_sign_is_meas_minus_sim() {
        let pk = |pos: f64, fwhm: f64| Peak {
            position: pos,
            fwhm,
            resolution_pct: Some(100.0 * fwhm / pos),
            position_err: 0.0,
            sigma: fwhm / 2.355,
            chi2_ndf: 1.0,
            method: PeakEstimationMethod::Direct,
            used_fallback: false,
        };
        let (d, pct, df, pp) = peak_diffs(&Some(pk(100.0, 10.0)), &Some(pk(90.0, 18.0)));
        assert!((d.unwrap() - 10.0).abs() < 1e-12);
        assert!((pct.unwrap() - 10.0).abs() < 1e-12); // (meas-sim)/meas > 0 when meas > sim
        assert!((df.unwrap() + 8.0).abs() < 1e-12);
        assert!((pp.unwrap() - (10.0 - 20.0)).abs() < 1e-12); // meas narrower -> negative
    }
}
