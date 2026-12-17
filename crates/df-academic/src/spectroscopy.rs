//! Gamma-ray spectroscopy analysis toolkit:
//! 1. Scaled background subtraction `N_net,i = N_i - alpha * B_i` with exact Poisson
//!    error propagation `sigma_i = sqrt(N_i + alpha^2 * B_i)`.
//! 2. Multi-peak polynomial energy calibration (linear `E = a0 + a1*V` and quadratic
//!    `E = a0 + a1*V + a2*V^2`) via ordinary least squares with `R^2` and residuals \[keV\].
//! 3. Region-of-Interest (ROI) net peak area over a linear Compton continuum sideband
//!    trapezoid, plus Currie (1968) critical limit `L_C`, detection limit `L_D`, and
//!    Minimum Detectable Activity (`MDA` \[Bq\]).

use serde::{Deserialize, Serialize};

/// One-sided 95% normal quantile `Phi^{-1}(0.95)` used by Currie (1968) `L_C` and `L_D`
/// (`alpha = beta = 0.05`, `k^2 = 2.705543454`).
pub const CURRIE_K_95: f64 = 1.644_853_626_951_472_2;

fn default_one() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_sideband_bins() -> usize {
    3
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CalibrationOrder {
    #[default]
    Linear,
    Quadratic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationPeakInput {
    pub x_mv: f64,
    pub energy_kev: f64,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoiMdaInput {
    pub roi_low: f64,
    pub roi_high: f64,
    /// When `true` (default), `roi_low` and `roi_high` are interpreted in calibrated `keV`;
    /// when `false`, in raw `mV`.
    #[serde(default = "default_true")]
    pub roi_in_kev: bool,
    /// Number of sideband channels on each side of `[roi_low, roi_high]` used to estimate
    /// the linear Compton continuum (0 disables sideband continuum subtraction).
    #[serde(default = "default_sideband_bins")]
    pub sideband_bins: usize,
    /// Channels left out between the ROI and each sideband (default 0: the bands touch the ROI),
    /// so the peak tail does not leak into the continuum estimate (, (b); benchmark k3).
    #[serde(default)]
    pub sideband_gap_bins: usize,
    /// Optional absolute full-energy peak efficiency `epsilon` (`0 < epsilon <= 1`).
    #[serde(default)]
    pub efficiency: Option<f64>,
    /// Optional acquisition live time `T_live` \[s\].
    #[serde(default)]
    pub live_time_s: Option<f64>,
    /// Gamma emission probability per nuclear decay `I_gamma` (default `1.0`).
    #[serde(default = "default_one")]
    pub branching_ratio: f64,
    /// Ignore `roi_low`/`roi_high` and place the ROI on the photopeak of the (calibrated,
    /// background-subtracted) spectrum: centroid ± [`AUTO_ROI_FWHM`] · FWHM in keV.
    #[serde(default)]
    pub auto: bool,
}

/// Half-width of the automatic ROI in units of the photopeak FWHM (±1.25 FWHM ≈ ±2.9 σ,
/// 99.7 % of a Gaussian line).
pub const AUTO_ROI_FWHM: f64 = 1.25;

/// ROI in keV around the highest-energy prominent peak (≥ 20 % of the tallest bin).
pub fn auto_roi_kev(x_kev: &[f64], counts: &[f64]) -> Option<(f64, f64)> {
    let (c, fwhm) = df_core::peak::find_photopeak(x_kev, counts, 0.2)?;
    Some((c - AUTO_ROI_FWHM * fwhm, c + AUTO_ROI_FWHM * fwhm))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpectroscopyAnalyzeRequest {
    pub x_mv: Vec<f64>,
    pub counts: Vec<f64>,
    #[serde(default)]
    pub bg_counts: Vec<f64>,
    #[serde(default)]
    pub bg_x_mv: Vec<f64>,
    #[serde(default = "default_one")]
    pub bg_alpha: f64,
    #[serde(default)]
    pub default_kev_per_mv: Option<f64>,
    #[serde(default)]
    pub calibration_order: CalibrationOrder,
    #[serde(default)]
    pub calibration_peaks: Vec<CalibrationPeakInput>,
    #[serde(default)]
    pub roi: Option<RoiMdaInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackgroundSubtractionResult {
    pub alpha: f64,
    pub aligned_bg_counts: Vec<f64>,
    pub net_counts: Vec<f64>,
    pub net_uncertainties: Vec<f64>,
    pub total_gross_counts: f64,
    pub total_scaled_bg_counts: f64,
    pub total_net_counts: f64,
    pub total_net_sigma: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnergyCalibrationResult {
    pub order: CalibrationOrder,
    pub a0_kev: f64,
    pub a1_kev_per_mv: f64,
    pub a2_kev_per_mv2: f64,
    pub r_squared: f64,
    pub rmse_kev: f64,
    pub fitted_energies_kev: Vec<f64>,
    pub residuals_kev: Vec<f64>,
    pub equation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoiMdaResult {
    pub roi_low_kev: f64,
    pub roi_high_kev: f64,
    pub roi_low_mv: f64,
    pub roi_high_mv: f64,
    pub start_bin: usize,
    pub end_bin: usize,
    pub roi_bins: usize,
    pub sideband_bins_used: usize,
    pub gross_counts: f64,
    pub continuum_bg_counts: f64,
    pub continuum_bg_sigma: f64,
    pub continuum_line: Vec<[f64; 2]>,
    pub net_area: f64,
    pub net_sigma: f64,
    pub centroid_kev: f64,
    pub critical_limit_lc: f64,
    pub detection_limit_ld: f64,
    pub signal_detected: bool,
    pub mda_bq: Option<f64>,
    pub estimated_activity_bq: Option<f64>,
    pub estimated_activity_sigma_bq: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpectroscopyAnalyzeReport {
    pub calibrated_x_kev: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundSubtractionResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<EnergyCalibrationResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roi_mda: Option<RoiMdaResult>,
    /// The ROI was placed automatically on the photopeak (`RoiMdaInput::auto`).
    #[serde(default)]
    pub roi_auto: bool,
    pub summary: String,
}

fn solve_linear_system<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    for col in 0..N {
        let mut pivot = col;
        let mut max_val = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > max_val {
                max_val = row[col].abs();
                pivot = r;
            }
        }
        if max_val < 1e-14 || !max_val.is_finite() {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let diag = a[col][col];
        for r in (col + 1)..N {
            let factor = a[r][col] / diag;
            a[r][col] = 0.0;
            for c in (col + 1)..N {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let mut x = [0.0; N];
    for i in (0..N).rev() {
        let mut s = b[i];
        for c in (i + 1)..N {
            s -= a[i][c] * x[c];
        }
        let v = s / a[i][i];
        if !v.is_finite() {
            return None;
        }
        x[i] = v;
    }
    Some(x)
}

fn bin_edges_from_centers(centers: &[f64]) -> Vec<(f64, f64)> {
    let n = centers.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        let w = centers[0].abs().max(1.0) * 0.1;
        return vec![(centers[0] - 0.5 * w, centers[0] + 0.5 * w)];
    }
    let mut edges = Vec::with_capacity(n);
    for i in 0..n {
        let lo = if i == 0 {
            centers[0] - 0.5 * (centers[1] - centers[0])
        } else {
            0.5 * (centers[i - 1] + centers[i])
        };
        let hi = if i + 1 == n {
            centers[n - 1] + 0.5 * (centers[n - 1] - centers[n - 2])
        } else {
            0.5 * (centers[i] + centers[i + 1])
        };
        edges.push((lo, hi.max(lo + 1e-12)));
    }
    edges
}

/// Aligns a background spectrum `(bg_x, bg_counts)` onto foreground bin centers `fg_x`
/// conserving integral counts across overlapping intervals. When grids match, copies `bg_counts`
/// without any rebinning rounding.
fn align_background_counts(
    fg_x: &[f64],
    bg_x: &[f64],
    bg_counts: &[f64],
) -> Result<Vec<f64>, String> {
    if bg_x.is_empty() {
        if bg_counts.len() != fg_x.len() {
            return Err(format!(
                "bg_counts length ({}) must match x_mv length ({}) when bg_x_mv is omitted",
                bg_counts.len(),
                fg_x.len()
            ));
        }
        return Ok(bg_counts.iter().map(|&v| v.max(0.0)).collect());
    }
    if bg_x.len() != bg_counts.len() {
        return Err("bg_x_mv and bg_counts must have identical lengths".to_string());
    }
    if bg_x.len() == fg_x.len()
        && bg_x
            .iter()
            .zip(fg_x.iter())
            .all(|(a, b)| (a - b).abs() <= 1e-6)
    {
        return Ok(bg_counts.iter().map(|&v| v.max(0.0)).collect());
    }

    let fg_edges = bin_edges_from_centers(fg_x);
    let bg_edges = bin_edges_from_centers(bg_x);
    let mut aligned = vec![0.0; fg_x.len()];
    for (i, &(f_lo, f_hi)) in fg_edges.iter().enumerate() {
        let mut acc = 0.0;
        for (&b_cnt, &(b_lo, b_hi)) in bg_counts.iter().zip(bg_edges.iter()) {
            let ov = (f_hi.min(b_hi) - f_lo.max(b_lo)).max(0.0);
            if ov > 0.0 {
                acc += b_cnt.max(0.0) * (ov / (b_hi - b_lo));
            }
        }
        aligned[i] = acc;
    }
    Ok(aligned)
}

/// Subtracts scaled background `N_net,i = N_i - alpha * B_i` with exact Poisson uncertainty
/// `sigma_i = sqrt(N_i + alpha^2 * B_i)`.
pub fn subtract_scaled_background(
    fg_x: &[f64],
    fg_counts: &[f64],
    bg_x: &[f64],
    bg_counts: &[f64],
    alpha: f64,
) -> Result<BackgroundSubtractionResult, String> {
    if !alpha.is_finite() || alpha < 0.0 {
        return Err("Background scaling factor alpha must be finite and >= 0".to_string());
    }
    let aligned_bg = align_background_counts(fg_x, bg_x, bg_counts)?;
    let mut net_counts = Vec::with_capacity(fg_counts.len());
    let mut net_uncertainties = Vec::with_capacity(fg_counts.len());
    let mut total_gross = 0.0;
    let mut total_scaled_bg = 0.0;
    let mut total_net = 0.0;
    let mut total_var = 0.0;

    for (&n_raw, &b_raw) in fg_counts.iter().zip(aligned_bg.iter()) {
        let n_i = n_raw.max(0.0);
        let b_i = b_raw.max(0.0);
        let net_i = n_i - alpha * b_i;
        let var_i = n_i + alpha * alpha * b_i;
        net_counts.push(net_i);
        net_uncertainties.push(var_i.sqrt());
        total_gross += n_i;
        total_scaled_bg += alpha * b_i;
        total_net += net_i;
        total_var += var_i;
    }

    Ok(BackgroundSubtractionResult {
        alpha,
        aligned_bg_counts: aligned_bg,
        net_counts,
        net_uncertainties,
        total_gross_counts: total_gross,
        total_scaled_bg_counts: total_scaled_bg,
        total_net_counts: total_net,
        total_net_sigma: total_var.sqrt(),
    })
}

/// Fits linear (`E = a0 + a1*V`) or quadratic (`E = a0 + a1*V + a2*V^2`) energy calibration
/// from identified photopeak pairs `(V_mv, E_kev)`.
pub fn fit_energy_calibration(
    order: CalibrationOrder,
    peaks: &[CalibrationPeakInput],
) -> Result<EnergyCalibrationResult, String> {
    let valid: Vec<(f64, f64)> = peaks
        .iter()
        .filter(|p| p.x_mv.is_finite() && p.energy_kev.is_finite() && p.energy_kev > 0.0)
        .map(|p| (p.x_mv, p.energy_kev))
        .collect();

    let min_pts = match order {
        CalibrationOrder::Linear => 2,
        CalibrationOrder::Quadratic => 3,
    };
    if valid.len() < min_pts {
        return Err(format!(
            "{:?} energy calibration requires at least {min_pts} valid peak pairs (got {})",
            order,
            valid.len()
        ));
    }

    let (a0, a1, a2) = match order {
        CalibrationOrder::Linear => {
            let mut s0 = 0.0;
            let mut sx = 0.0;
            let mut sxx = 0.0;
            let mut sy = 0.0;
            let mut sxy = 0.0;
            for &(x, y) in &valid {
                s0 += 1.0;
                sx += x;
                sxx += x * x;
                sy += y;
                sxy += x * y;
            }
            let sol = solve_linear_system([[s0, sx], [sx, sxx]], [sy, sxy]).ok_or_else(|| {
                "Degenerate calibration points (distinct pulse heights V required)".to_string()
            })?;
            (sol[0], sol[1], 0.0)
        }
        CalibrationOrder::Quadratic => {
            // Center/scale x for numerical conditioning across mV..kV domains
            let x_scale = valid.iter().map(|(x, _)| x.abs()).fold(1.0_f64, f64::max);
            let mut m = [[0.0; 3]; 3];
            let mut rhs = [0.0; 3];
            for &(x, y) in &valid {
                let u = x / x_scale;
                let p = [1.0, u, u * u];
                for r in 0..3 {
                    rhs[r] += p[r] * y;
                    for c in 0..3 {
                        m[r][c] += p[r] * p[c];
                    }
                }
            }
            let sol = solve_linear_system(m, rhs).ok_or_else(|| {
                "Degenerate quadratic calibration points (>= 3 distinct V values required)"
                    .to_string()
            })?;
            (sol[0], sol[1] / x_scale, sol[2] / (x_scale * x_scale))
        }
    };

    let n = valid.len() as f64;
    let y_mean = valid.iter().map(|(_, y)| *y).sum::<f64>() / n;
    let mut sse = 0.0;
    let mut sst = 0.0;
    let mut fitted = Vec::with_capacity(valid.len());
    let mut residuals = Vec::with_capacity(valid.len());
    for &(x, y) in &valid {
        let pred = a0 + a1 * x + a2 * x * x;
        let res = y - pred;
        fitted.push(pred);
        residuals.push(res);
        sse += res * res;
        let dy = y - y_mean;
        sst += dy * dy;
    }
    let r_squared = if sst > 1e-12 {
        (1.0 - sse / sst).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let rmse_kev = (sse / n).sqrt();
    let equation = match order {
        CalibrationOrder::Linear => format!("E(V) = {a0:+.3} + {a1:.5}·V keV"),
        CalibrationOrder::Quadratic => {
            format!("E(V) = {a0:+.3} + {a1:.5}·V + {a2:+.3e}·V² keV")
        }
    };

    Ok(EnergyCalibrationResult {
        order,
        a0_kev: a0,
        a1_kev_per_mv: a1,
        a2_kev_per_mv2: a2,
        r_squared,
        rmse_kev,
        fitted_energies_kev: fitted,
        residuals_kev: residuals,
        equation,
    })
}

/// Evaluates ROI gross counts, sideband linear Compton continuum background, net peak area
/// `+- sigma_net`, Currie (1968) critical/detection limits `L_C` / `L_D`, and optional `MDA` \[Bq\].
pub fn analyze_roi_and_currie_mda(
    x_mv: &[f64],
    x_kev: &[f64],
    active_counts: &[f64],
    active_variances: &[f64],
    bg_sub: Option<&BackgroundSubtractionResult>,
    roi: &RoiMdaInput,
) -> Result<RoiMdaResult, String> {
    if x_mv.is_empty() || x_mv.len() != x_kev.len() || x_mv.len() != active_counts.len() {
        return Err("Spectrum arrays must be non-empty and equal length".to_string());
    }
    let lo_req = roi.roi_low.min(roi.roi_high);
    let hi_req = roi.roi_low.max(roi.roi_high);
    let axis = if roi.roi_in_kev { x_kev } else { x_mv };
    let unit = if roi.roi_in_kev { "keV" } else { "mV" };
    let (a_min, a_max) = axis
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    // an ROI outside the spectrum used to snap to the last bin: net area of one edge channel
    if hi_req < a_min || lo_req > a_max {
        return Err(format!(
            "ROI [{lo_req:.1}..{hi_req:.1}] {unit} lies outside the spectrum range [{a_min:.1}..{a_max:.1}] {unit}; check the energy calibration or use the automatic ROI"
        ));
    }

    let mut start_bin = None;
    let mut end_bin = None;
    for (i, &val) in axis.iter().enumerate() {
        if val >= lo_req && val <= hi_req {
            if start_bin.is_none() {
                start_bin = Some(i);
            }
            end_bin = Some(i);
        }
    }
    // If interval falls between two bin centers, snap to nearest bin
    let (i_lo, i_hi) = match (start_bin, end_bin) {
        (Some(a), Some(b)) => (a, b),
        _ => {
            let mid = 0.5 * (lo_req + hi_req);
            let nearest = axis
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| ((*a - mid).abs()).total_cmp(&((*b - mid).abs())))
                .map(|(i, _)| i)
                .unwrap_or(0);
            (nearest, nearest)
        }
    };

    let k_bins = i_hi - i_lo + 1;
    let k_f = k_bins as f64;
    let gross_counts: f64 = active_counts[i_lo..=i_hi].iter().sum();
    let gross_var: f64 = active_variances[i_lo..=i_hi].iter().sum();

    let sb = roi.sideband_bins;
    let (continuum_bg, continuum_var, continuum_line, sb_used) = if sb == 0 {
        (
            0.0,
            0.0,
            (i_lo..=i_hi).map(|i| [x_mv[i], 0.0]).collect(),
            0usize,
        )
    } else {
        let gap = roi.sideband_gap_bins;
        let l_end = i_lo.saturating_sub(gap);
        let l_start = l_end.saturating_sub(sb);
        let l_slice = &active_counts[l_start..l_end];
        let l_vars = &active_variances[l_start..l_end];

        let r_start = (i_hi + 1).saturating_add(gap).min(active_counts.len());
        let r_end = r_start.saturating_add(sb).min(active_counts.len());
        let r_slice = &active_counts[r_start..r_end];
        let r_vars = &active_variances[r_start..r_end];

        let (mean_l, var_mean_l, x_l) = if !l_slice.is_empty() {
            let ml = l_slice.len() as f64;
            let s: f64 = l_slice.iter().sum();
            let v: f64 = l_vars.iter().sum();
            let xm: f64 = x_mv[l_start..l_end].iter().sum::<f64>() / ml;
            (s / ml, v / (ml * ml), xm)
        } else {
            (
                active_counts[i_lo].max(0.0),
                active_variances[i_lo].max(0.0),
                x_mv[i_lo],
            )
        };

        let (mean_r, var_mean_r, x_r) = if !r_slice.is_empty() {
            let mr = r_slice.len() as f64;
            let s: f64 = r_slice.iter().sum();
            let v: f64 = r_vars.iter().sum();
            let xm: f64 = x_mv[r_start..r_end].iter().sum::<f64>() / mr;
            (s / mr, v / (mr * mr), xm)
        } else {
            (
                active_counts[i_hi].max(0.0),
                active_variances[i_hi].max(0.0),
                x_mv[i_hi],
            )
        };

        let cont_raw = 0.5 * k_f * (mean_l + mean_r);
        let cont_bg = cont_raw.max(0.0);
        let cont_var = (0.5 * k_f).powi(2) * (var_mean_l + var_mean_r);

        let dx = x_r - x_l;
        let line: Vec<[f64; 2]> = (i_lo..=i_hi)
            .map(|i| {
                let t = if dx.abs() > 1e-12 {
                    ((x_mv[i] - x_l) / dx).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                [x_mv[i], (mean_l + t * (mean_r - mean_l)).max(0.0)]
            })
            .collect();

        (cont_bg, cont_var, line, l_slice.len() + r_slice.len())
    };

    let net_area = gross_counts - continuum_bg;
    let net_sigma = (gross_var + continuum_var).max(0.0).sqrt();

    // Net-subtracted centroid inside ROI (fallback to gross-weighted or midpoint)
    let (mut w_net, mut wx_net, mut w_gross, mut wx_gross) = (0.0, 0.0, 0.0, 0.0);
    for (offset, i) in (i_lo..=i_hi).enumerate() {
        let base = continuum_line.get(offset).map(|p| p[1]).unwrap_or(0.0);
        let c_net = (active_counts[i] - base).max(0.0);
        w_net += c_net;
        wx_net += c_net * x_kev[i];
        let c_gr = active_counts[i].max(0.0);
        w_gross += c_gr;
        wx_gross += c_gr * x_kev[i];
    }
    let centroid_kev = if w_net > 1e-9 {
        wx_net / w_net
    } else if w_gross > 1e-9 {
        wx_gross / w_gross
    } else {
        0.5 * (x_kev[i_lo] + x_kev[i_hi])
    };

    // Currie (1968) blank variance under H0 (no photopeak signal in ROI)
    let ext_bg_null_var = if let Some(bg) = bg_sub {
        let b_roi: f64 = bg.aligned_bg_counts[i_lo..=i_hi]
            .iter()
            .map(|v| v.max(0.0))
            .sum();
        bg.alpha * (1.0 + bg.alpha) * b_roi
    } else {
        0.0
    };
    let sigma0_sq = (continuum_bg + ext_bg_null_var + continuum_var).max(0.0);
    let critical_limit_lc = CURRIE_K_95 * sigma0_sq.sqrt();
    let detection_limit_ld = CURRIE_K_95 * CURRIE_K_95 + 2.0 * critical_limit_lc;
    let signal_detected = net_area > critical_limit_lc;

    let (mda_bq, est_act_bq, est_act_sig_bq) = match (roi.efficiency, roi.live_time_s) {
        (Some(eff), Some(t_live))
            if eff.is_finite()
                && eff > 0.0
                && t_live.is_finite()
                && t_live > 0.0
                && roi.branching_ratio.is_finite()
                && roi.branching_ratio > 0.0 =>
        {
            let denom = eff * roi.branching_ratio * t_live;
            (
                Some(detection_limit_ld / denom),
                Some((net_area / denom).max(0.0)),
                Some(net_sigma / denom),
            )
        }
        _ => (None, None, None),
    };

    Ok(RoiMdaResult {
        roi_low_kev: x_kev[i_lo],
        roi_high_kev: x_kev[i_hi],
        roi_low_mv: x_mv[i_lo],
        roi_high_mv: x_mv[i_hi],
        start_bin: i_lo,
        end_bin: i_hi,
        roi_bins: k_bins,
        sideband_bins_used: sb_used,
        gross_counts,
        continuum_bg_counts: continuum_bg,
        continuum_bg_sigma: continuum_var.sqrt(),
        continuum_line,
        net_area,
        net_sigma,
        centroid_kev,
        critical_limit_lc,
        detection_limit_ld,
        signal_detected,
        mda_bq,
        estimated_activity_bq: est_act_bq,
        estimated_activity_sigma_bq: est_act_sig_bq,
    })
}

/// Runs the combined gamma-spectroscopy workflow: optional scaled background subtraction,
/// multi-peak polynomial energy calibration, and ROI net-area + Currie `L_C / L_D / MDA`.
pub fn analyze_spectroscopy(
    req: &SpectroscopyAnalyzeRequest,
) -> Result<SpectroscopyAnalyzeReport, String> {
    if req.x_mv.len() < 4 || req.x_mv.len() != req.counts.len() {
        return Err(
            "Spectroscopy analysis requires matching x_mv and counts arrays (>= 4 bins)"
                .to_string(),
        );
    }

    let background = if !req.bg_counts.is_empty() {
        Some(subtract_scaled_background(
            &req.x_mv,
            &req.counts,
            &req.bg_x_mv,
            &req.bg_counts,
            req.bg_alpha,
        )?)
    } else {
        None
    };

    let calibration = if !req.calibration_peaks.is_empty() {
        Some(fit_energy_calibration(
            req.calibration_order,
            &req.calibration_peaks,
        )?)
    } else {
        None
    };

    let calibrated_x_kev: Vec<f64> = if let Some(cal) = &calibration {
        req.x_mv
            .iter()
            .map(|&v| cal.a0_kev + cal.a1_kev_per_mv * v + cal.a2_kev_per_mv2 * v * v)
            .collect()
    } else {
        let scale = req
            .default_kev_per_mv
            .filter(|&s| s.is_finite() && s > 0.0)
            .unwrap_or(1.0);
        req.x_mv.iter().map(|&v| v * scale).collect()
    };

    let (active_counts, active_variances): (Vec<f64>, Vec<f64>) = if let Some(bg) = &background {
        let vars = bg
            .net_uncertainties
            .iter()
            .map(|s| s * s)
            .collect::<Vec<_>>();
        (bg.net_counts.clone(), vars)
    } else {
        let clean: Vec<f64> = req.counts.iter().map(|&c| c.max(0.0)).collect();
        (clean.clone(), clean)
    };

    let roi_auto = req.roi.as_ref().is_some_and(|r| r.auto);
    let roi_mda = if let Some(roi_cfg) = &req.roi {
        let mut cfg = roi_cfg.clone();
        if cfg.auto {
            let (lo, hi) = auto_roi_kev(&calibrated_x_kev, &active_counts)
                .ok_or("automatic ROI: no photopeak found in the spectrum")?;
            cfg.roi_low = lo;
            cfg.roi_high = hi;
            cfg.roi_in_kev = true;
        }
        Some(analyze_roi_and_currie_mda(
            &req.x_mv,
            &calibrated_x_kev,
            &active_counts,
            &active_variances,
            background.as_ref(),
            &cfg,
        )?)
    } else {
        None
    };

    let mut parts = Vec::new();
    if let Some(bg) = &background {
        parts.push(format!(
            "Bg subtracted (α={:.3}): net = {:.1} ± {:.1} counts",
            bg.alpha, bg.total_net_counts, bg.total_net_sigma
        ));
    }
    if let Some(cal) = &calibration {
        parts.push(format!(
            "{} (R²={:.6}, RMSE={:.3} keV)",
            cal.equation, cal.r_squared, cal.rmse_kev
        ));
    }
    if let Some(rm) = &roi_mda {
        let mda_txt = rm
            .mda_bq
            .map(|m| format!(", MDA={m:.3} Bq"))
            .unwrap_or_default();
        parts.push(format!(
            "ROI [{:.1}..{:.1} keV]: Net = {:.1} ± {:.1}, L_C = {:.2}, L_D = {:.2}{mda_txt}",
            rm.roi_low_kev,
            rm.roi_high_kev,
            rm.net_area,
            rm.net_sigma,
            rm.critical_limit_lc,
            rm.detection_limit_ld
        ));
    }
    if parts.is_empty() {
        parts.push(format!(
            "Spectrum mapped across {} channels",
            calibrated_x_kev.len()
        ));
    }

    Ok(SpectroscopyAnalyzeReport {
        calibrated_x_kev,
        background,
        calibration,
        roi_mda,
        roi_auto,
        summary: parts.join(" · "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_subtraction_propagates_exact_poisson_uncertainty() {
        let x = vec![10.0, 20.0, 30.0, 40.0];
        let fg = vec![100.0, 250.0, 64.0, 16.0];
        let bg = vec![40.0, 50.0, 20.0, 10.0];
        let alpha = 0.5;
        let res = subtract_scaled_background(&x, &fg, &[], &bg, alpha).unwrap();

        // N_net,0 = 100 - 0.5*40 = 80; sigma_0 = sqrt(100 + 0.25*40) = sqrt(110)
        assert!((res.net_counts[0] - 80.0).abs() < 1e-12);
        assert!((res.net_uncertainties[0] - 110.0_f64.sqrt()).abs() < 1e-12);
        // N_net,1 = 250 - 0.5*50 = 225; sigma_1 = sqrt(250 + 12.5) = sqrt(262.5)
        assert!((res.net_counts[1] - 225.0).abs() < 1e-12);
        assert!((res.net_uncertainties[1] - 262.5_f64.sqrt()).abs() < 1e-12);
        let expected_tot_var: f64 =
            (100.0 + 250.0 + 64.0 + 16.0) + 0.25 * (40.0 + 50.0 + 20.0 + 10.0);
        assert!((res.total_net_sigma - expected_tot_var.sqrt()).abs() < 1e-12);
    }

    #[test]
    fn recovers_linear_and_quadratic_multipeak_energy_calibrations() {
        // True quadratic calibration (e.g. SiPM non-linearity): E(V) = -2.5 + 1.85*V + 4.2e-4*V^2
        let (a0_true, a1_true, a2_true): (f64, f64, f64) = (-2.5, 1.85, 4.2e-4);
        let energies: [f64; 5] = [59.54, 511.0, 661.66, 1173.23, 1332.49];
        let peaks: Vec<CalibrationPeakInput> = energies
            .iter()
            .map(|&e| {
                // Invert a2*V^2 + a1*V + (a0 - E) = 0
                let disc = a1_true * a1_true - 4.0 * a2_true * (a0_true - e);
                let v = (-a1_true + disc.sqrt()) / (2.0 * a2_true);
                CalibrationPeakInput {
                    x_mv: v,
                    energy_kev: e,
                    label: None,
                }
            })
            .collect();

        let quad = fit_energy_calibration(CalibrationOrder::Quadratic, &peaks).unwrap();
        assert!((quad.a0_kev - a0_true).abs() < 1e-8);
        assert!((quad.a1_kev_per_mv - a1_true).abs() < 1e-9);
        assert!((quad.a2_kev_per_mv2 - a2_true).abs() < 1e-11);
        assert!((quad.r_squared - 1.0).abs() < 1e-12);
        assert!(quad.rmse_kev < 1e-8);
        for &r in &quad.residuals_kev {
            assert!(r.abs() < 1e-7);
        }

        // Linear fit on pure linear 2-peak pair (Cs-137 661.66 + Co-60 1332.49)
        let lin_peaks = vec![
            CalibrationPeakInput {
                x_mv: 330.83,
                energy_kev: 661.66,
                label: Some("Cs-137".into()),
            },
            CalibrationPeakInput {
                x_mv: 666.245,
                energy_kev: 1332.49,
                label: Some("Co-60".into()),
            },
        ];
        let lin = fit_energy_calibration(CalibrationOrder::Linear, &lin_peaks).unwrap();
        assert!(lin.a0_kev.abs() < 1e-9);
        assert!((lin.a1_kev_per_mv - 2.0).abs() < 1e-9);
        assert!((lin.r_squared - 1.0).abs() < 1e-12);
    }

    #[test]
    fn computes_exact_roi_continuum_net_area_and_currie_lc_ld_mda() {
        // 40 bins at 10 keV/bin (10..400 keV). Sloped linear Compton continuum B(i) = 50 - 0.5*i
        // plus a Gaussian photopeak of area = 1000 counts centered at bin 20 (210 keV).
        let n = 40usize;
        let x_mv: Vec<f64> = (0..n).map(|i| (i as f64 + 1.0) * 5.0).collect();
        let mut counts: Vec<f64> = (0..n).map(|i| 50.0 - 0.5 * (i as f64)).collect();
        // Deposit exact signal = 1000 counts across bins 18..=22 (5 ROI bins)
        let signal_bins = [80.0, 220.0, 400.0, 220.0, 80.0];
        for (k, &s) in signal_bins.iter().enumerate() {
            counts[18 + k] += s;
        }

        let rep = analyze_spectroscopy(&SpectroscopyAnalyzeRequest {
            x_mv,
            counts,
            bg_counts: Vec::new(),
            bg_x_mv: Vec::new(),
            bg_alpha: 1.0,
            default_kev_per_mv: Some(2.0), // 10 keV/bin -> bin 18 = 190 keV, bin 22 = 230 keV
            calibration_order: CalibrationOrder::Linear,
            calibration_peaks: Vec::new(),
            roi: Some(RoiMdaInput {
                roi_low: 188.0,
                roi_high: 232.0,
                roi_in_kev: true,
                sideband_bins: 3,
                sideband_gap_bins: 0,
                efficiency: Some(0.10),
                live_time_s: Some(200.0),
                branching_ratio: 0.85,
                auto: false,
            }),
        })
        .unwrap();

        let roi = rep.roi_mda.unwrap();
        assert_eq!(roi.roi_bins, 5);
        // True continuum sum over i=18..=22: sum(50 - 0.5*i) = 5*50 - 0.5*(18+19+20+21+22) = 250 - 50 = 200!
        // Sideband trapezoid on exact linear continuum recovers B_cont = 200.000000 and Net = 1000.000000!
        assert!(
            (roi.continuum_bg_counts - 200.0).abs() < 1e-9,
            "continuum_bg = {}",
            roi.continuum_bg_counts
        );
        assert!(
            (roi.net_area - 1000.0).abs() < 1e-9,
            "net_area = {}",
            roi.net_area
        );
        assert!(roi.signal_detected);

        // Verify Currie L_C and L_D formulas:
        // K = 5, m_L = m_R = 3 => (K / (2*3))^2 * (S_L + S_R) = (5/6)^2 * (6/5 * 200) = (5/6) * 200 = 166.6667
        let expected_var_b = (5.0_f64 / 6.0) * 200.0;
        assert!((roi.continuum_bg_sigma.powi(2) - expected_var_b).abs() < 1e-9);
        let expected_lc = CURRIE_K_95 * (200.0 + expected_var_b).sqrt();
        let expected_ld = CURRIE_K_95 * CURRIE_K_95 + 2.0 * expected_lc;
        assert!((roi.critical_limit_lc - expected_lc).abs() < 1e-9);
        assert!((roi.detection_limit_ld - expected_ld).abs() < 1e-9);

        let expected_mda = expected_ld / (0.10 * 0.85 * 200.0);
        assert!((roi.mda_bq.unwrap() - expected_mda).abs() < 1e-9);
    }

    #[test]
    fn paired_blank_background_matches_classic_currie_2_71_plus_4_65_sqrt_b() {
        // Pure paired blank (sideband_bins = 0, bg_alpha = 1.0) -> L_C = 1.645 * sqrt(2*B), L_D = 2.71 + 4.65*sqrt(B)
        let x_mv = vec![10.0, 20.0, 30.0, 40.0];
        let counts = vec![25.0, 25.0, 25.0, 25.0];
        let bg = vec![25.0, 25.0, 25.0, 25.0]; // B_ROI = 100 across all 4 bins
        let rep = analyze_spectroscopy(&SpectroscopyAnalyzeRequest {
            x_mv,
            counts,
            bg_counts: bg,
            bg_x_mv: Vec::new(),
            bg_alpha: 1.0,
            default_kev_per_mv: Some(1.0),
            calibration_order: CalibrationOrder::Linear,
            calibration_peaks: Vec::new(),
            roi: Some(RoiMdaInput {
                roi_low: 5.0,
                roi_high: 45.0,
                roi_in_kev: true,
                sideband_bins: 0,
                sideband_gap_bins: 0,
                efficiency: None,
                live_time_s: None,
                branching_ratio: 1.0,
                auto: false,
            }),
        })
        .unwrap();
        let r = rep.roi_mda.unwrap();
        assert!(r.net_area.abs() < 1e-12);
        assert!(!r.signal_detected);
        let expected_lc = CURRIE_K_95 * (200.0_f64).sqrt(); // 23.2617
        let expected_ld = CURRIE_K_95.powi(2) + 2.0 * expected_lc; // 2.7055 + 46.5235 = 49.229
        assert!((r.critical_limit_lc - expected_lc).abs() < 1e-9);
        assert!((r.detection_limit_ld - expected_ld).abs() < 1e-9);
    }

    /// Regression (EM.7 / ): the UI default ROI 600–720 keV fell outside a spectrum on the
    /// default energy scale and snapped to one edge bin (ROI [571.5..571.5], negative net area).
    /// Now that ROI is refused, and the automatic ROI sits on the photopeak.
    #[test]
    fn roi_outside_spectrum_is_refused_and_auto_roi_finds_the_photopeak() {
        // 0..400 mV at 0.8 keV/mV → 0..320 keV; photopeak at 250 mV (200 keV), σ = 8 mV
        let x_mv: Vec<f64> = (0..100).map(|i| 2.0 + 4.0 * i as f64).collect();
        let line = |v: f64| 5000.0 * (-0.5 * ((v - 250.0) / 8.0f64).powi(2)).exp();
        let counts: Vec<f64> = x_mv
            .iter()
            .map(|&v| line(v) + if v < 200.0 { 300.0 } else { 20.0 })
            .collect();
        let req = |roi: RoiMdaInput| SpectroscopyAnalyzeRequest {
            x_mv: x_mv.clone(),
            counts: counts.clone(),
            bg_counts: Vec::new(),
            bg_x_mv: Vec::new(),
            bg_alpha: 1.0,
            default_kev_per_mv: Some(0.8),
            calibration_order: CalibrationOrder::Linear,
            calibration_peaks: Vec::new(),
            roi: Some(roi),
        };
        let roi = |lo: f64, hi: f64, auto: bool| RoiMdaInput {
            roi_low: lo,
            roi_high: hi,
            roi_in_kev: true,
            sideband_bins: 3,
            sideband_gap_bins: 0,
            efficiency: None,
            live_time_s: None,
            branching_ratio: 1.0,
            auto,
        };
        let err = analyze_spectroscopy(&req(roi(600.0, 720.0, false))).unwrap_err();
        assert!(err.contains("outside the spectrum range"), "{err}");

        let rep = analyze_spectroscopy(&req(roi(0.0, 0.0, true))).unwrap();
        assert!(rep.roi_auto);
        let r = rep.roi_mda.unwrap();
        // centroid 200 keV, FWHM = 2.3548·8·0.8 = 15.1 keV → ROI ≈ 200 ± 18.8 keV
        assert!((r.centroid_kev - 200.0).abs() < 1.0, "{r:?}");
        assert!(
            r.roi_low_kev > 175.0 && r.roi_low_kev < 190.0,
            "{}",
            r.roi_low_kev
        );
        assert!(
            r.roi_high_kev > 210.0 && r.roi_high_kev < 225.0,
            "{}",
            r.roi_high_kev
        );
        // net area: the Gaussian line (Σ over 4 mV bins = 5000·8·√(2π)/4) on a flat continuum
        let expected = 5000.0 * 8.0 * (2.0 * std::f64::consts::PI).sqrt() / 4.0;
        assert!(
            r.net_area > 0.95 * expected && r.net_area < 1.01 * expected,
            "{} vs {expected}",
            r.net_area
        );
        assert!(r.signal_detected);
    }

    #[test]
    fn sideband_gap_keeps_the_peak_tail_out_of_the_continuum() {
        // flat continuum 100/channel + Gaussian peak (area 10 000, sigma 4) at channel 100;
        // ROI = ±2.5 sigma, 8-channel sidebands (the k3 geometry, noise-free)
        let n = 200;
        let x: Vec<f64> = (0..n).map(|i| i as f64).collect();
        let sigma = 4.0;
        let peak = |i: f64| {
            10_000.0 * (-(i - 100.0).powi(2) / (2.0 * sigma * sigma)).exp()
                / (sigma * (2.0 * std::f64::consts::PI).sqrt())
        };
        let c: Vec<f64> = x.iter().map(|&i| 100.0 + peak(i)).collect();
        let in_roi: f64 = (90..=110).map(|i| peak(i as f64)).sum();
        let roi = |gap: usize| RoiMdaInput {
            roi_low: 90.0,
            roi_high: 110.0,
            roi_in_kev: true,
            sideband_bins: 8,
            sideband_gap_bins: gap,
            efficiency: None,
            live_time_s: None,
            branching_ratio: 1.0,
            auto: false,
        };
        let net = |gap: usize| {
            analyze_roi_and_currie_mda(&x, &x, &c, &c, None, &roi(gap))
                .unwrap()
                .net_area
        };
        // default (gap 0) is the old behaviour: the bands at 82..89 / 111..118 hold the tail
        let leak: f64 = (82..90).chain(111..119).map(|i| peak(i as f64)).sum();
        let expect0 = in_roi - leak * 21.0 / 16.0;
        assert!((net(0) - expect0).abs() < 1e-6, "{} vs {expect0}", net(0));
        // a 2-sigma gap moves the bands to where the tail is negligible
        let bias = net(8) - in_roi;
        assert!(bias.abs() < 0.05, "gap 8: bias {bias}");
        assert!((net(0) - in_roi).abs() > 100.0 * bias.abs());
        // gap larger than the spectrum: bands fall back to the ROI edge channels, no panic
        assert!(net(10_000).is_finite());
        // serde default keeps old project files unchanged
        let r: RoiMdaInput = serde_json::from_str(r#"{"roi_low":1,"roi_high":2}"#).unwrap();
        assert_eq!(r.sideband_gap_bins, 0);
    }
}

#[cfg(test)]
#[path = "spectroscopy_mc_tests.rs"]
mod mc_tests;
