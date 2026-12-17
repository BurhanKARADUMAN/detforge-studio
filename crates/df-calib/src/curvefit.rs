//! Generic calibration curve fits (from the former `df-calibrate` crate, main branch):
//! SiPM saturation, DCR(T), timing walk, PMT gain vs HV, PMT TTS and DCR vs threshold.
//! Results are parameter suggestions only; the data-set gate lives in the crate root.
//!
//! DCR(T) uses the single temperature model of LOD-0: DCR(T) = DCR(T_ref)·exp(α(T − T_ref))
//! = DCR(T_ref)·2^((T − T_ref)/T₂) with T₂ = ln2/α (see [`crate::calibrate::fit_dcr_temperature`]).

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
pub struct CalibFitRequest {
    pub mode: String,
    #[serde(default)]
    pub dataset_ref: Option<String>,
    pub points: Vec<[f64; 2]>,
    #[serde(default)]
    pub extra_param: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalibFitReport {
    pub mode: String,
    pub dataset_ref: String,
    pub citation: String,
    pub points_used: usize,
    pub fitted_p1: f64,
    pub fitted_p1_name: String,
    pub fitted_p1_unit: String,
    pub fitted_p2: f64,
    pub fitted_p2_name: String,
    pub fitted_p2_unit: String,
    pub rmse: f64,
    pub chi2_red: f64,
    pub r_squared: f64,
    pub y_pred: Vec<f64>,
    pub residuals: Vec<f64>,
    pub summary: String,
    /// Library holdout set that validates this model, if any ([`holdout_set_for_mode`]).
    pub holdout_set: Option<String>,
}

pub fn eval_model(mode: &str, x: f64, p1: f64, p2: f64, extra: f64) -> f64 {
    match mode {
        "sipm-saturation" => {
            let n_tot = p1.max(50.0);
            let eff_pe = (p2.max(0.01) * x.max(0.0)) / n_tot;
            n_tot * (1.0 - (-eff_pe).exp())
        }
        "dcr-temp" => {
            let dcr_20c = p1.max(1.0);
            let alpha = p2.clamp(0.005, 0.25);
            dcr_20c * (alpha * (x - 293.15)).exp()
        }
        "timing-walk" => p1 + p2 / x.max(1.0).sqrt(),
        "pmt-hv" => {
            let v0 = if extra > 50.0 { extra } else { 1000.0 };
            p1.max(0.01) * (x.max(1.0) / v0).powf(p2.clamp(1.0, 15.0))
        }
        "pmt-tts" => {
            let mu = p1;
            let sigma = p2.max(0.02);
            let amp = if extra > 0.5 { extra } else { 100.0 };
            amp * (-0.5 * ((x - mu) / sigma).powi(2)).exp()
        }
        "pmt-dcr" => {
            let dcr0 = p1.max(0.1);
            let v_scale = p2.max(0.5);
            dcr0 * (-x.max(0.0) / v_scale).exp()
        }
        _ => {
            let mu = p1.max(1.0);
            let sigma = p2.max(0.5);
            let amp = if extra > 1.0 { extra } else { 500.0 };
            let bg = if x < mu {
                0.12 * amp * (1.0 - 0.5 * (x / mu).min(1.0))
            } else {
                0.0
            };
            amp * (-0.5 * ((x - mu) / sigma).powi(2)).exp() + bg
        }
    }
}

type FitMetrics = (f64, f64, f64, Vec<f64>, Vec<f64>);

fn fit_metrics(pts: &[[f64; 2]], mode: &str, p1: f64, p2: f64, extra: f64) -> FitMetrics {
    let eff_extra = if mode == "pmt-tts" && extra <= 0.5 {
        let sigma = p2.max(0.02);
        let (mut num, mut den) = (0.0, 0.0);
        for &[x, y] in pts {
            let g = (-0.5 * ((x - p1) / sigma).powi(2)).exp();
            num += y * g;
            den += g * g;
        }
        if den > 1e-12 && num > 0.0 {
            num / den
        } else {
            pts.iter().map(|p| p[1]).fold(10.0_f64, f64::max)
        }
    } else {
        extra
    };
    let n = pts.len() as f64;
    let y_mean = pts.iter().map(|p| p[1]).sum::<f64>() / n;
    let mut y_pred = Vec::with_capacity(pts.len());
    let mut residuals = Vec::with_capacity(pts.len());
    let mut sse = 0.0;
    let mut chi2 = 0.0;
    let mut sst = 0.0;

    for &[x, y] in pts {
        let yp = eval_model(mode, x, p1, p2, eff_extra);
        let res = y - yp;
        y_pred.push(yp);
        residuals.push(res);
        sse += res * res;
        chi2 += (res * res) / y.abs().max(1.0);
        sst += (y - y_mean).powi(2);
    }

    let rmse = (sse / n).sqrt();
    let dof = pts.len().saturating_sub(2).max(1) as f64;
    let chi2_red = chi2 / dof;
    let r_squared = if sst > 1e-12 {
        (1.0 - sse / sst).clamp(-1.0, 1.0)
    } else {
        1.0
    };
    (rmse, chi2_red, r_squared, y_pred, residuals)
}

fn linear_ols(xs: &[f64], ys: &[f64]) -> Option<(f64, f64)> {
    if xs.len() < 2 || xs.len() != ys.len() {
        return None;
    }
    let n = xs.len() as f64;
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (&x, &y) in xs.iter().zip(ys.iter()) {
        let dx = x - mx;
        num += dx * (y - my);
        den += dx * dx;
    }
    if den.abs() < 1e-18 {
        return None;
    }
    let slope = num / den;
    let intercept = my - slope * mx;
    Some((intercept, slope))
}

pub fn fit_calibration_model(req: &CalibFitRequest) -> Result<CalibFitReport, String> {
    if req.points.len() < 3 {
        return Err("Calibration fit requires at least 3 [x, y] measurement points.".to_string());
    }
    let mode = req.mode.trim().to_ascii_lowercase();
    let extra = req.extra_param.unwrap_or(0.0);

    struct ModeSpec {
        p1: f64,
        p2: f64,
        p1_bounds: (f64, f64),
        p2_bounds: (f64, f64),
        n1: &'static str,
        u1: &'static str,
        n2: &'static str,
        u2: &'static str,
        default_ref: &'static str,
        cite: &'static str,
    }
    let spec = match mode.as_str() {
        "sipm-saturation" => ModeSpec {
            p1: 3600.0,
            p2: 0.45,
            p1_bounds: (200.0, 50_000.0),
            p2_bounds: (0.02, 1.0),
            n1: "N_microcells",
            u1: "cells",
            n2: "eff_pde",
            u2: "frac",
            default_ref: "#1 Hamburg JINST 20 C08030",
            cite: "Hamburg Univ. SiPM Single-Step Dynamic Range (doi:10.25592/uhhfdm.18483)",
        },
        "dcr-temp" => ModeSpec {
            p1: 80_000.0,
            p2: 0.075,
            p1_bounds: (10.0, 10_000_000.0),
            p2_bounds: (0.01, 0.22),
            n1: "DCR_293K",
            u1: "cps",
            n2: "temp_coeff",
            u2: "1/K",
            default_ref: "#3 FleX-RAY SiPM DCR(T)",
            cite: "Panagopoulos (2024), FleX-RAY SiPM Dynamic Response & DCR(T) Dataset (doi:10.5281/zenodo.10639136, CC-BY-4.0)",
        },
        "timing-walk" => {
            let t_min = req
                .points
                .iter()
                .map(|p| p[1])
                .fold(f64::INFINITY, f64::min);
            ModeSpec {
                p1: if t_min.is_finite() { t_min * 0.85 } else { 1.0 },
                p2: 8.0,
                p1_bounds: (-50.0, 100.0),
                p2_bounds: (0.0, 200.0),
                n1: "t_asymptotic",
                u1: "ns",
                n2: "walk_coeff",
                u2: "ns*sqrt(mV)",
                default_ref: "#4 LYSO CTR Raw Dataset",
                cite: "LYSO Timing Resolution Raw Dataset (doi:10.5281/zenodo.21915527)",
            }
        }
        "pmt-hv" => ModeSpec {
            p1: 1.5,
            p2: 6.5,
            p1_bounds: (0.01, 100.0),
            p2_bounds: (1.5, 14.0),
            n1: "gain_at_V0",
            u1: "1e6",
            n2: "hv_exponent",
            u2: "dimless",
            default_ref: "#5 NNVT N2014 PMT",
            cite: "NNVT N2014 Dynode PMT Multi-Parameter Dataset (zenodo.org/records/23512976, CC-BY-4.0)",
        },
        "pmt-tts" => {
            let [pk_x, _] = req
                .points
                .iter()
                .copied()
                .max_by(|a, b| a[1].total_cmp(&b[1]))
                .unwrap_or([11.7, 80.0]);
            let x_lo = req
                .points
                .iter()
                .map(|p| p[0])
                .fold(f64::INFINITY, f64::min);
            let x_hi = req
                .points
                .iter()
                .map(|p| p[0])
                .fold(f64::NEG_INFINITY, f64::max);
            let span = (x_hi - x_lo).abs().max(0.5);
            ModeSpec {
                p1: pk_x,
                p2: (span * 0.15).clamp(0.05, 5.0),
                p1_bounds: (x_lo, x_hi),
                p2_bounds: (0.03, span.max(2.0)),
                n1: "t_arrival_mean",
                u1: "ns",
                n2: "tts_sigma",
                u2: "ns",
                default_ref: "#5 NNVT N2014 PMT TTS (950 V)",
                cite: "NNVT N2014 Dynode PMT Multi-Parameter Dataset (zenodo.org/records/23512976, CC-BY-4.0)",
            }
        }
        "pmt-dcr" => ModeSpec {
            p1: 200.0,
            p2: 7.5,
            p1_bounds: (1.0, 1_000_000.0),
            p2_bounds: (0.5, 100.0),
            n1: "DCR_0mV",
            u1: "Hz",
            n2: "v_scale",
            u2: "mV",
            default_ref: "#5 NNVT N2014 PMT DCR (800 V)",
            cite: "NNVT N2014 Dynode PMT Multi-Parameter Dataset (zenodo.org/records/23512976, CC-BY-4.0)",
        },
        "spectrum-scale" => {
            let [pk_x, _] = req
                .points
                .iter()
                .copied()
                .max_by(|a, b| a[1].total_cmp(&b[1]))
                .unwrap_or([662.0, 500.0]);
            ModeSpec {
                p1: pk_x.max(1.0),
                p2: (pk_x * 0.035).max(1.0),
                p1_bounds: (1.0, 10_000.0),
                p2_bounds: (0.5, 1000.0),
                n1: "photopeak_x",
                u1: "keV",
                n2: "sigma_kev",
                u2: "keV",
                default_ref: "#6/#7 CLYC Cs-137 662 keV",
                cite:
                    "CLYC Gamma-Neutron & IAEA NSIL Dataset (zenodo.org/records/24685280; /8037059)",
            }
        }
        other => return Err(format!("Unsupported calibration mode '{other}'")),
    };
    let (mut p1, mut p2) = (spec.p1, spec.p2);
    let (p1_bounds, p2_bounds) = (spec.p1_bounds, spec.p2_bounds);
    let (n1, u1, n2, u2, default_ref, cite) = (
        spec.n1,
        spec.u1,
        spec.n2,
        spec.u2,
        spec.default_ref,
        spec.cite,
    );

    let fit_extra = if mode == "spectrum-scale" && extra <= 1.0 {
        req.points.iter().map(|p| p[1]).fold(10.0_f64, f64::max)
    } else {
        extra
    };

    let mut best_sse = f64::INFINITY;

    // Exact closed-form OLS initialization for log-linear / reciprocal-sqrt models
    let ols_cand: Option<(f64, f64)> = match mode.as_str() {
        "dcr-temp" => {
            let (xs, ys): (Vec<f64>, Vec<f64>) = req
                .points
                .iter()
                .filter(|p| p[1] > 0.0)
                .map(|p| (p[0] - 293.15, p[1].ln()))
                .unzip();
            linear_ols(&xs, &ys).map(|(b, m)| {
                (
                    b.exp().clamp(p1_bounds.0, p1_bounds.1),
                    m.clamp(p2_bounds.0, p2_bounds.1),
                )
            })
        }
        "timing-walk" => {
            let (xs, ys): (Vec<f64>, Vec<f64>) = req
                .points
                .iter()
                .map(|p| (1.0 / p[0].max(1.0).sqrt(), p[1]))
                .unzip();
            linear_ols(&xs, &ys).map(|(b, m)| {
                (
                    b.clamp(p1_bounds.0, p1_bounds.1),
                    m.clamp(p2_bounds.0, p2_bounds.1),
                )
            })
        }
        "pmt-hv" => {
            let v0 = if fit_extra > 50.0 { fit_extra } else { 1000.0 };
            let (xs, ys): (Vec<f64>, Vec<f64>) = req
                .points
                .iter()
                .filter(|p| p[0] > 0.0 && p[1] > 0.0)
                .map(|p| ((p[0] / v0).ln(), p[1].ln()))
                .unzip();
            linear_ols(&xs, &ys).map(|(b, m)| {
                (
                    b.exp().clamp(p1_bounds.0, p1_bounds.1),
                    m.clamp(p2_bounds.0, p2_bounds.1),
                )
            })
        }
        "pmt-tts" => {
            let wsum: f64 = req.points.iter().map(|p| p[1].max(0.0)).sum();
            if wsum > 0.0 {
                let mu = req.points.iter().map(|p| p[0] * p[1].max(0.0)).sum::<f64>() / wsum;
                let var = req
                    .points
                    .iter()
                    .map(|p| p[1].max(0.0) * (p[0] - mu).powi(2))
                    .sum::<f64>()
                    / wsum;
                Some((
                    mu.clamp(p1_bounds.0, p1_bounds.1),
                    var.sqrt().clamp(p2_bounds.0, p2_bounds.1),
                ))
            } else {
                None
            }
        }
        "pmt-dcr" => {
            let (xs, ys): (Vec<f64>, Vec<f64>) = req
                .points
                .iter()
                .filter(|p| p[1] > 0.0)
                .map(|p| (p[0], p[1].ln()))
                .unzip();
            linear_ols(&xs, &ys).and_then(|(b, m)| {
                if m < -1e-6 {
                    Some((
                        b.exp().clamp(p1_bounds.0, p1_bounds.1),
                        (-1.0 / m).clamp(p2_bounds.0, p2_bounds.1),
                    ))
                } else {
                    None
                }
            })
        }
        _ => None,
    };
    if let Some((op1, op2)) = ols_cand {
        let (r, _, _, _, _) = fit_metrics(&req.points, &mode, op1, op2, fit_extra);
        best_sse = r * r;
        p1 = op1;
        p2 = op2;
    }

    // Coarse grid over [p1_bounds, p2_bounds]; include log-spaced p1 samples when bounds span
    // more than two decades (e.g. dcr-temp: 10..1e7 cps), so typical mid-decade values are covered.
    let mut c1_grid: Vec<f64> = (0..=28)
        .map(|i| p1_bounds.0 + ((i as f64) / 28.0) * (p1_bounds.1 - p1_bounds.0))
        .collect();
    if p1_bounds.0 > 0.0 && p1_bounds.1 / p1_bounds.0 > 100.0 {
        let log_lo = p1_bounds.0.ln();
        let log_hi = p1_bounds.1.ln();
        c1_grid.extend((0..=28).map(|i| (log_lo + ((i as f64) / 28.0) * (log_hi - log_lo)).exp()));
    }
    for &c1 in &c1_grid {
        for j in 0..=28 {
            let c2 = p2_bounds.0 + ((j as f64) / 28.0) * (p2_bounds.1 - p2_bounds.0);
            let (rmse, _, _, _, _) = fit_metrics(&req.points, &mode, c1, c2, fit_extra);
            let sse = rmse * rmse;
            if sse < best_sse {
                best_sse = sse;
                p1 = c1;
                p2 = c2;
            }
        }
    }

    // Bounded Nelder-Mead refinement with scale-relative simplex steps (replaces the legacy
    // fixed-bound-span sign descent whose huge p1 step collapsed step2 before p2 could move).
    let bounds = [p1_bounds, p2_bounds];
    let mut mse = |x: &[f64]| -> f64 {
        let (rmse, _, _, _, _) = fit_metrics(&req.points, &mode, x[0], x[1], fit_extra);
        rmse * rmse
    };
    let span1 = (p1_bounds.1 - p1_bounds.0).max(1e-9);
    let span2 = (p2_bounds.1 - p2_bounds.0).max(1e-9);
    let step1 = (p1.abs() * 0.15).clamp(span1 * 1e-6, span1 * 0.25);
    let step2 = (p2.abs() * 0.15).clamp(span2 * 1e-6, span2 * 0.25);
    let tol = 1e-12 * best_sse.max(1e-12);
    let m1 =
        crate::calibrate::nelder_mead(&mut mse, &[p1, p2], &[step1, step2], &bounds, tol, 1500);
    if m1.f < best_sse {
        best_sse = m1.f;
        p1 = m1.x[0];
        p2 = m1.x[1];
    }
    // Second polish pass with tight steps to eliminate any simplex stagnation on curved valleys.
    let p_step1 = (p1.abs() * 0.02).clamp(span1 * 1e-7, span1 * 0.05);
    let p_step2 = (p2.abs() * 0.02).clamp(span2 * 1e-7, span2 * 0.05);
    let m2 = crate::calibrate::nelder_mead(
        &mut mse,
        &[p1, p2],
        &[p_step1, p_step2],
        &bounds,
        1e-14 * best_sse.max(1e-12),
        1000,
    );
    if m2.f < best_sse {
        p1 = m2.x[0];
        p2 = m2.x[1];
    }

    let (rmse, chi2_red, r_squared, y_pred, residuals) =
        fit_metrics(&req.points, &mode, p1, p2, fit_extra);
    let dataset_ref = req
        .dataset_ref
        .clone()
        .unwrap_or_else(|| default_ref.to_string());
    let summary = format!(
        "[{dataset_ref}] {n1} = {p1:.4} {u1}, {n2} = {p2:.4} {u2} | R^2 = {r_squared:.4}, chi2/dof = {chi2_red:.3}, RMSE = {rmse:.4}."
    );

    Ok(CalibFitReport {
        holdout_set: holdout_set_for_mode(&mode).map(str::to_string),
        mode,
        dataset_ref,
        citation: cite.to_string(),
        points_used: req.points.len(),
        fitted_p1: p1,
        fitted_p1_name: n1.to_string(),
        fitted_p1_unit: u1.to_string(),
        fitted_p2: p2,
        fitted_p2_name: n2.to_string(),
        fitted_p2_unit: u2.to_string(),
        rmse,
        chi2_red,
        r_squared,
        y_pred,
        residuals,
        summary,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct HoldoutCheckRequest {
    pub holdout_set: String,
    pub calibrated_p1: f64,
    pub calibrated_p2: f64,
    #[serde(default)]
    pub extra_param: Option<f64>,
    pub holdout_points: Vec<[f64; 2]>,
    /// Model of the fit whose parameters are checked; must match the holdout set's model.
    #[serde(default)]
    pub fit_mode: Option<String>,
}

/// Library holdout set (role "holdout") for a fit model, keyed like `/api/calib-holdout`.
/// Models without an independent holdout data set (DCR(T), walk, PMT HV/TTS/DCR) get `None`.
pub fn holdout_set_for_mode(mode: &str) -> Option<&'static str> {
    match mode {
        "sipm-saturation" => Some("hamburg-sipm"),
        "spectrum-scale" => Some("phits-nai"),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HoldoutCheckReport {
    pub holdout_set: String,
    pub holdout_citation: String,
    pub points_evaluated: usize,
    pub rmse: f64,
    pub nrmse_pct: f64,
    pub r_squared: f64,
    pub passed_benchmark: bool,
    pub summary: String,
    /// Earlier checks of the same holdout set recorded in the ledger (see [`evaluate_holdout_logged`]).
    pub prior_evaluations: usize,
    /// False once the set was already checked with a different parameter set: the result is no
    /// longer an independent validation, because parameters could have been tuned against it.
    pub independent: bool,
}

/// Append-only ledger of `/api/calib-holdout` checks, relative to the repo root (gitignored
/// `calibration/results/`). One JSON object per line.
pub const HOLDOUT_LEDGER: &str = "calibration/results/holdout_ledger.jsonl";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HoldoutLedgerEntry {
    holdout_set: String,
    fit_mode: Option<String>,
    params: [f64; 2],
    extra_param: Option<f64>,
    r_squared: f64,
    unix_time_s: u64,
}

/// [`evaluate_holdout`] plus the ledger: every check is recorded, and a check of a set that was
/// already scored with *different* parameters is marked `independent = false` (in
/// project documentation). Repeating the identical parameters is harmless and keeps independence.
pub fn evaluate_holdout_logged(
    root: &Path,
    req: &HoldoutCheckRequest,
) -> Result<HoldoutCheckReport, String> {
    let mut rep = evaluate_holdout(req)?;
    let path = root.join(HOLDOUT_LEDGER);
    let params = [req.calibrated_p1, req.calibrated_p2];
    let bits = |v: Option<f64>| v.map(f64::to_bits);
    let same = |e: &HoldoutLedgerEntry| {
        e.params[0].to_bits() == params[0].to_bits()
            && e.params[1].to_bits() == params[1].to_bits()
            && bits(e.extra_param) == bits(req.extra_param)
    };
    let prior: Vec<HoldoutLedgerEntry> = fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<HoldoutLedgerEntry>(l).ok())
        .filter(|e| e.holdout_set == rep.holdout_set)
        .collect();
    let other_params = prior.iter().filter(|e| !same(e)).count();
    rep.prior_evaluations = prior.len();
    rep.independent = other_params == 0;
    if !rep.independent {
        rep.passed_benchmark = false;
        rep.summary = format!(
            "NOT INDEPENDENT: holdout '{}' was already scored with {} other parameter set(s); this result can no longer validate the fit. {}",
            rep.holdout_set, other_params, rep.summary
        );
    }
    let entry = HoldoutLedgerEntry {
        holdout_set: rep.holdout_set.clone(),
        fit_mode: req.fit_mode.clone(),
        params,
        extra_param: req.extra_param,
        r_squared: rep.r_squared,
        unix_time_s: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let line = serde_json::to_string(&entry).map_err(|e| format!("Ledger encode failed: {e}"))?;
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
    std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes())
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(rep)
}

pub fn evaluate_holdout(req: &HoldoutCheckRequest) -> Result<HoldoutCheckReport, String> {
    if req.holdout_points.len() < 3 {
        return Err("Holdout validation requires at least 3 [x, y] points.".to_string());
    }
    let set_key = req.holdout_set.trim().to_ascii_lowercase();
    // Only data sets that the df-calib library marks as holdout (role "holdout") are accepted.
    let (model_mode, citation) = match set_key.as_str() {
        "hamburg-sipm" | "uhh_sipm_systematic" => (
            "sipm-saturation",
            "Holdout #2 uhh_sipm_systematic - Hamburg Uni Multi-SiPM Dataset (doi:10.25592/uhhfdm.18576; never used in fit)",
        ),
        "phits-nai" | "nai_field_phits" => (
            "spectrum-scale",
            "Holdout #10 nai_field_phits - 3x3 NaI Field Spectra + PHITS Templates (zenodo.org/records/23908350; never used in fit)",
        ),
        other => return Err(format!("Unknown holdout set '{other}'")),
    };
    // parameters of one model must not be scored with another model's curve
    if let Some(fit_mode) = req.fit_mode.as_deref() {
        if fit_mode != model_mode {
            return Err(format!(
                "Holdout set '{set_key}' validates the '{model_mode}' model, not '{fit_mode}'; {}",
                match holdout_set_for_mode(fit_mode) {
                    Some(s) => format!("use holdout set '{s}'"),
                    None => format!("the library has no holdout set for '{fit_mode}'"),
                }
            ));
        }
    }

    let (rmse, nrmse_pct, r_squared) = curve_agreement(
        &req.holdout_points,
        model_mode,
        req.calibrated_p1,
        req.calibrated_p2,
        req.extra_param.unwrap_or(0.0),
    );
    let passed_benchmark = r_squared >= 0.85 && nrmse_pct <= 25.0;
    let summary = format!(
        "Holdout ({set_key}): R^2 = {r_squared:.4}, NRMSE = {nrmse_pct:.2}%, RMSE = {rmse:.4} -> {}.",
        if passed_benchmark {
            "PASS (generalizes to unseen data)"
        } else {
            "TUNE (re-check physical parameters)"
        }
    );

    Ok(HoldoutCheckReport {
        holdout_set: set_key,
        holdout_citation: citation.to_string(),
        points_evaluated: req.holdout_points.len(),
        rmse,
        nrmse_pct,
        r_squared,
        passed_benchmark,
        summary,
        prior_evaluations: 0,
        independent: true,
    })
}

/// Agreement of a fitted curve with independent points: (RMSE, RMSE / y-span [%], R²).
/// Pass criterion used by [`evaluate_holdout`]: R² ≥ 0.85 and NRMSE ≤ 25 %.
pub fn curve_agreement(
    pts: &[[f64; 2]],
    mode: &str,
    p1: f64,
    p2: f64,
    extra: f64,
) -> (f64, f64, f64) {
    let (rmse, _, r_squared, _, _) = fit_metrics(pts, mode, p1, p2, extra);
    let lo = pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let hi = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
    let y_span = (hi - lo).max(1.0);
    (rmse, (rmse / y_span) * 100.0, r_squared)
}

pub fn load_points_from_file_or_inline(
    root: &Path,
    path_opt: Option<&str>,
) -> Result<Vec<[f64; 2]>, String> {
    let Some(p_str) = path_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("No data file path provided".to_string());
    };
    let pb = {
        let raw = Path::new(p_str);
        if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            root.join(raw)
        }
    };
    let txt = fs::read_to_string(&pb)
        .map_err(|e| format!("Cannot read calibration file '{}': {e}", pb.display()))?;
    if p_str.to_ascii_lowercase().ends_with(".json") {
        if let Ok(npes) = crate::import::npes_preview(&txt) {
            return Ok(npes.points);
        }
    }
    let mut pts = Vec::new();
    for raw in txt.lines() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('%') {
            continue;
        }
        let nums: Vec<f64> = l
            .replace([',', ';', '\t'], " ")
            .split_whitespace()
            .filter_map(|t| t.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .collect();
        if nums.len() >= 2 {
            pts.push([nums[0], nums[1]]);
        }
    }
    if pts.len() < 3 {
        return Err(format!(
            "File '{}' had fewer than 3 [x, y] pairs",
            pb.display()
        ));
    }
    Ok(pts)
}

/// One row of the data-set list shown by `calib-datasets` and `GET /api/calib-datasets`,
/// taken from the df-calib library (`calibration/datasets/<id>/dataset.json`).
#[derive(Debug, Clone, Serialize)]
pub struct DatasetSpec {
    pub id: u32,
    pub key: String,
    pub name: String,
    pub doi_or_url: String,
    pub target_engine: String,
    /// Gate result: `fit`, `holdout`, `qualitative` or `excluded`.
    pub role: String,
}

/// Data-set list from the df-calib library, ordered by number.
pub fn catalog_datasets(datasets_dir: &Path) -> Result<Vec<DatasetSpec>, String> {
    let mut lib = crate::load_library(datasets_dir)?;
    lib.sort_by_key(|d| d.number);
    Ok(lib
        .iter()
        .map(|d| DatasetSpec {
            id: d.number,
            key: d.id.clone(),
            name: d.title.clone(),
            doi_or_url: d
                .doi
                .as_ref()
                .map(|x| format!("https://doi.org/{x}"))
                .unwrap_or_else(|| d.url.clone()),
            target_engine: d.calibrates.join(", "),
            role: d.status().to_string(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic data only: points generated from the model itself are fitted and the fitted
    /// curve reproduces fresh model points (no measured data set is involved).
    #[test]
    fn synthetic_roundtrip() {
        let model = |n_ph: f64| eval_model("sipm-saturation", n_ph, 3600.0, 0.45, 0.0);
        let train_pts: Vec<[f64; 2]> = (1..=12)
            .map(|k| {
                let n_ph = (k as f64) * 1500.0;
                [n_ph, model(n_ph)]
            })
            .collect();
        let fit = fit_calibration_model(&CalibFitRequest {
            mode: "sipm-saturation".to_string(),
            dataset_ref: Some("synthetic".to_string()),
            points: train_pts,
            extra_param: None,
        })
        .unwrap();
        assert!(fit.r_squared > 0.99);

        let fresh: Vec<[f64; 2]> = [1200.0, 4500.0, 9000.0, 15000.0]
            .iter()
            .map(|&x| [x, model(x)])
            .collect();
        let (_, nrmse_pct, r2) =
            curve_agreement(&fresh, "sipm-saturation", fit.fitted_p1, fit.fitted_p2, 0.0);
        assert!(
            r2 >= 0.85 && nrmse_pct <= 25.0,
            "r2 {r2}, nrmse {nrmse_pct} %"
        );
    }

    #[test]
    fn evaluate_holdout_accepts_only_library_holdout_sets() {
        let pts = vec![[1.0, 1.0], [2.0, 2.0], [3.0, 3.0]];
        let req = |set: &str| HoldoutCheckRequest {
            holdout_set: set.to_string(),
            calibrated_p1: 1.0,
            calibrated_p2: 0.0,
            extra_param: None,
            holdout_points: pts.clone(),
            fit_mode: None,
        };
        assert!(evaluate_holdout(&req("uhh_sipm_single_step")).is_err());
        assert!(evaluate_holdout(&req("flexray_sipm_dcr_temperature")).is_err());
    }

    /// Regression (EM.7 / ): DCR(T) fit parameters were scored against the Hamburg SiPM
    /// saturation holdout (R² = −1). The set now follows the fit model, and a mismatch is refused.
    #[test]
    fn holdout_set_follows_the_fit_model() {
        assert_eq!(
            holdout_set_for_mode("sipm-saturation"),
            Some("hamburg-sipm")
        );
        assert_eq!(holdout_set_for_mode("spectrum-scale"), Some("phits-nai"));
        for m in ["dcr-temp", "timing-walk", "pmt-hv", "pmt-tts", "pmt-dcr"] {
            assert_eq!(holdout_set_for_mode(m), None, "{m}");
        }
        let req = |set: &str, mode: &str| HoldoutCheckRequest {
            holdout_set: set.to_string(),
            calibrated_p1: 120_000.0,
            calibrated_p2: 0.08,
            extra_param: None,
            holdout_points: vec![[273.15, 1.0], [293.15, 2.0], [313.15, 3.0]],
            fit_mode: Some(mode.to_string()),
        };
        let err = evaluate_holdout(&req("hamburg-sipm", "dcr-temp")).unwrap_err();
        assert!(err.contains("no holdout set for 'dcr-temp'"), "{err}");
        let err = evaluate_holdout(&req("hamburg-sipm", "spectrum-scale")).unwrap_err();
        assert!(err.contains("use holdout set 'phits-nai'"), "{err}");
        assert!(evaluate_holdout(&req("hamburg-sipm", "sipm-saturation")).is_ok());
        // the fit report names the matching set
        let pts: Vec<[f64; 2]> = [273.15, 283.15, 293.15, 303.15, 313.15]
            .iter()
            .map(|&t| [t, eval_model("dcr-temp", t, 120_000.0, 0.08, 0.0)])
            .collect();
        let fit = fit_calibration_model(&CalibFitRequest {
            mode: "dcr-temp".to_string(),
            dataset_ref: None,
            points: pts,
            extra_param: None,
        })
        .unwrap();
        assert_eq!(fit.holdout_set, None);
    }

    #[test]
    fn fits_dcr_temp_timing_walk_and_pmt_hv_models() {
        let dcr_pts: Vec<[f64; 2]> = [273.15, 283.15, 293.15, 303.15, 313.15]
            .iter()
            .map(|&t| [t, eval_model("dcr-temp", t, 120_000.0, 0.08, 0.0)])
            .collect();
        let f_dcr = fit_calibration_model(&CalibFitRequest {
            mode: "dcr-temp".to_string(),
            dataset_ref: None,
            points: dcr_pts,
            extra_param: None,
        })
        .unwrap();
        assert!(f_dcr.r_squared > 0.99);

        let tw_pts: Vec<[f64; 2]> = [50.0, 100.0, 200.0, 400.0, 800.0]
            .iter()
            .map(|&a| [a, eval_model("timing-walk", a, 2.4, 18.0, 0.0)])
            .collect();
        let f_tw = fit_calibration_model(&CalibFitRequest {
            mode: "timing-walk".to_string(),
            dataset_ref: None,
            points: tw_pts,
            extra_param: None,
        })
        .unwrap();
        assert!(f_tw.r_squared > 0.99);

        let pmt_pts: Vec<[f64; 2]> = [700.0, 800.0, 900.0, 1000.0, 1100.0]
            .iter()
            .map(|&v| [v, eval_model("pmt-hv", v, 2.0, 7.2, 1000.0)])
            .collect();
        let f_pmt = fit_calibration_model(&CalibFitRequest {
            mode: "pmt-hv".to_string(),
            dataset_ref: None,
            points: pmt_pts,
            extra_param: Some(1000.0),
        })
        .unwrap();
        assert!(f_pmt.r_squared > 0.99);

        let tts_pts: Vec<[f64; 2]> = (-15..=15)
            .map(|k| {
                let t = 11.76 + (k as f64) * 0.15;
                [t, eval_model("pmt-tts", t, 11.76, 0.665, 90.0)]
            })
            .collect();
        let f_tts = fit_calibration_model(&CalibFitRequest {
            mode: "pmt-tts".to_string(),
            dataset_ref: Some("#5 N2014 TTS".to_string()),
            points: tts_pts,
            extra_param: None,
        })
        .unwrap();
        assert!(f_tts.r_squared > 0.99);
        assert!((f_tts.fitted_p2 - 0.665).abs() < 0.05);

        let dcr_th_pts = vec![[5.0, 102.72], [10.0, 62.43], [15.0, 28.43], [20.0, 13.41]];
        let f_pdcr = fit_calibration_model(&CalibFitRequest {
            mode: "pmt-dcr".to_string(),
            dataset_ref: Some("#5 N2014 DCR".to_string()),
            points: dcr_th_pts,
            extra_param: None,
        })
        .unwrap();
        assert!(f_pdcr.r_squared > 0.96);
    }

    #[test]
    fn holdout_ledger_marks_rescoring_with_other_parameters_as_not_independent() {
        let root = std::env::temp_dir().join("df_calib_holdout_ledger_test");
        let _ = fs::remove_dir_all(&root);
        let req = |p1: f64| HoldoutCheckRequest {
            holdout_set: "hamburg-sipm".to_string(),
            calibrated_p1: p1,
            calibrated_p2: 0.08,
            extra_param: None,
            holdout_points: vec![[273.15, 1.0], [293.15, 2.0], [313.15, 3.0]],
            fit_mode: Some("sipm-saturation".to_string()),
        };
        let first = evaluate_holdout_logged(&root, &req(120_000.0)).unwrap();
        assert!(first.independent);
        assert_eq!(first.prior_evaluations, 0);
        // identical parameters again: still independent
        let same = evaluate_holdout_logged(&root, &req(120_000.0)).unwrap();
        assert!(same.independent);
        assert_eq!(same.prior_evaluations, 1);
        // different parameters on the same holdout: tuning risk, no longer a validation
        let tuned = evaluate_holdout_logged(&root, &req(90_000.0)).unwrap();
        assert!(!tuned.independent);
        assert!(!tuned.passed_benchmark);
        assert!(
            tuned.summary.starts_with("NOT INDEPENDENT"),
            "{}",
            tuned.summary
        );
        let lines = fs::read_to_string(root.join(HOLDOUT_LEDGER)).unwrap();
        assert_eq!(lines.lines().count(), 3);
        let _ = fs::remove_dir_all(&root);
    }

    /// Regression: legacy fixed-span sign-gradient descent stalled near the log-OLS slope
    /// (alpha ~ 0.0513 /K) on the FleX-RAY S13360-1375CS Tektronix table instead of reaching
    /// the linear-space least-squares optimum (alpha ~ 0.0437 /K). Reproduces both primary
    /// Keysight tables and the Tektronix cross-check directly from the committed derived CSVs.
    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn flexray_dcr_temp_linear_space_fits_converge_without_stalling() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../calibration/derived/flexray_sipm_dcr_temperature");
        let load_cps = |name: &str| -> Vec<[f64; 2]> {
            let txt = fs::read_to_string(dir.join(name)).unwrap();
            let tbl = crate::import::csv_table(&txt, name).unwrap();
            let tk = tbl.column("temperature_k").unwrap();
            let dcr = tbl.column("dcr_kcps").unwrap();
            tk.into_iter()
                .zip(dcr)
                .map(|(t, k)| [t, k * 1000.0])
                .collect()
        };

        // 1) Primary S13360-1375CS (Keysight, 10 points): linear-space LS alpha ~ 0.0924 /K
        let pts_1375_ks = load_cps("dcr_s13360-1375cs_keysight.csv");
        assert_eq!(pts_1375_ks.len(), 10);
        let f_1375_ks = fit_calibration_model(&CalibFitRequest {
            mode: "dcr-temp".into(),
            dataset_ref: Some("S13360-1375CS Keysight".into()),
            points: pts_1375_ks,
            extra_param: None,
        })
        .unwrap();
        assert!(
            (f_1375_ks.fitted_p2 - 0.0924).abs() < 0.001,
            "1375CS Keysight alpha = {}",
            f_1375_ks.fitted_p2
        );
        assert!(
            (f_1375_ks.fitted_p1 - 56_850.0).abs() < 500.0,
            "1375CS Keysight DCR_293K = {}",
            f_1375_ks.fitted_p1
        );
        assert!(f_1375_ks.citation.contains("10.5281/zenodo.10639136"));

        // 2) Cross-check S13360-1375CS (Tektronix, 9 points): true linear-space LS alpha ~ 0.0437 /K
        //    (the stalled legacy optimizer stayed trapped near log-OLS ~ 0.0518 /K).
        let pts_1375_tek = load_cps("dcr_s13360-1375cs_tektronix.csv");
        assert_eq!(pts_1375_tek.len(), 9);
        let f_1375_tek = fit_calibration_model(&CalibFitRequest {
            mode: "dcr-temp".into(),
            dataset_ref: Some("S13360-1375CS Tektronix".into()),
            points: pts_1375_tek,
            extra_param: None,
        })
        .unwrap();
        assert!(
            (f_1375_tek.fitted_p2 - 0.0437).abs() < 0.001,
            "1375CS Tektronix alpha = {} (must converge to ~0.0437, not stall near 0.0518)",
            f_1375_tek.fitted_p2
        );
        assert!(
            (f_1375_tek.fitted_p1 - 88_360.0).abs() < 500.0,
            "1375CS Tektronix DCR_293K = {}",
            f_1375_tek.fitted_p1
        );
        assert!(
            f_1375_tek.r_squared > 0.925,
            "R2 = {}",
            f_1375_tek.r_squared
        );

        // 3) Primary S13360-3075CS (Keysight, 11 points): alpha ~ 0.0526 /K, DCR_293K ~ 140.9 kcps
        let pts_3075_ks = load_cps("dcr_s13360-3075cs_keysight.csv");
        assert_eq!(pts_3075_ks.len(), 11);
        let f_3075_ks = fit_calibration_model(&CalibFitRequest {
            mode: "dcr-temp".into(),
            dataset_ref: Some("S13360-3075CS Keysight".into()),
            points: pts_3075_ks,
            extra_param: None,
        })
        .unwrap();
        assert!(
            (f_3075_ks.fitted_p2 - 0.0526).abs() < 0.001,
            "3075CS Keysight alpha = {}",
            f_3075_ks.fitted_p2
        );
        assert!(
            (f_3075_ks.fitted_p1 - 140_880.0).abs() < 500.0,
            "3075CS Keysight DCR_293K = {}",
            f_3075_ks.fitted_p1
        );
    }
}
