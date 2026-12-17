//! Hamburg #1 (`uhh_sipm_single_step`, doi:10.25592/uhhfdm.18483, CC-BY-4.0) calibration fits
//! and observable-availability audit.
//!
//! All fits are purely physical (no ML/surrogates), require an admitted [`FitInput`] (never
//! accepting holdout #2 `uhh_sipm_systematic`), and never fabricate observables that are absent
//! from the verified HDF5 schema (`docs/calibration/hamburg_h5_schema.json`). Unmeasured
//! observables (direct dark inter-arrival DCR, individual-event afterpulse probability and time
//! constant) are explicitly reported as [`NOT_MEASURED`] (`"ÖLÇÜLMEDİ"`).
//!
//! Pre-registered acceptance criteria (written before running the extractor on real data,
//! never relaxed):
//! - Corner low-light finger fit (`20 °C, V_ov = 5 V, 120 ns`): `chi2/ndf <= 3.0`.
//! - Matrix gain linearity `G(V_ov)` at `20 °C` (`3.0..5.0 V`): max relative residual `<= 5%`
//!   and `|V_ov_zero_intercept| <= 0.30 V`.
//! - Breakdown voltage temperature slope `dV_bd/dT`: within `22.0 +/- 3.0 mV/K` (JINST 20 C08030
//!   Table 1: `22 +/- 1 mV/K`).
//! - Indirect DC dark-current temperature scaling `I_dark(T)`: `chi2/ndf <= 3.0` (same strict
//!   criterion as benchmark (c); any failure is recorded honestly, never relaxed).

use crate::calibrate::{
    fit_breakdown_temperature, fit_dcr_temperature_weighted, generalized_poisson, ParamFit, Value,
};
use crate::fit::levenberg_marquardt;
use crate::import::csv_table;
use crate::{FitInput, Role};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

/// Canonical marker for observables absent from the measurement files (never invented).
pub const NOT_MEASURED: &str = "ÖLÇÜLMEDİ";
pub const HAMBURG_DATASET_ID: &str = "uhh_sipm_single_step";
pub const HAMBURG_HOLDOUT_ID: &str = "uhh_sipm_systematic";

/// Pre-registered acceptance thresholds (never relaxed).
pub const C4_FINGER_CHI2_NDF_MAX: f64 = 3.0;
pub const C4_GAIN_LINEARITY_REL_MAX: f64 = 0.05;
pub const C4_GAIN_INTERCEPT_MAX_V: f64 = 0.30;
pub const C4_VBD_SLOPE_REF_MV_PER_K: f64 = 22.0;
pub const C4_VBD_SLOPE_TOL_MV_PER_K: f64 = 3.0;
pub const C4_DCR_CURRENT_CHI2_NDF_MAX: f64 = 3.0;
pub const C4_GATE_120NS_MIN_FRAC: f64 = 0.90;

/// Elementary charge [C].
const E_CHARGE: f64 = 1.602_176_634e-19;
/// Upper bound on Vinogradov generalized-Poisson branching parameter λ in bounded LM.
const GP_LAMBDA_MAX: f64 = 0.85;

fn ensure_not_holdout(input: &FitInput) -> Result<(), String> {
    if input.dataset.role == Role::Holdout || input.dataset.id == HAMBURG_HOLDOUT_ID {
        return Err(format!(
            "holdout dataset '{}' can never be used in Hamburg #1 calibration fits",
            input.dataset.id
        ));
    }
    Ok(())
}

fn sigmoid(z: f64) -> f64 {
    let zc = z.clamp(-40.0, 40.0);
    1.0 / (1.0 + (-zc).exp())
}

fn logit(y: f64) -> f64 {
    let yc = y.clamp(1e-9, 1.0 - 1e-9);
    (yc / (1.0 - yc)).ln()
}

/// Bounded generalized-Poisson (Vinogradov) finger spectrum model in `mV·ns` (`pV·s`) units.
/// `q = [ln(N), ln(mu), logit(lambda / 0.85), pedestal, ln(gain), ln(sigma0), ln(sigma1)]`.
fn bounded_finger_model(x: f64, q: &[f64]) -> f64 {
    let norm = q[0].clamp(-30.0, 30.0).exp();
    let mu = q[1].clamp(-12.0, 6.0).exp();
    let lambda = GP_LAMBDA_MAX * sigmoid(q[2]);
    let ped = q[3];
    let gain = q[4].clamp(-12.0, 14.0).exp();
    let s0 = q[5].clamp(-14.0, 12.0).exp();
    let s1 = q[6].clamp(-14.0, 12.0).exp();
    let kmax = ((mu / (1.0 - lambda)) * 3.2 + 8.0).min(64.0) as usize;
    let inv_sqrt_2pi = 1.0 / (2.0 * std::f64::consts::PI).sqrt();
    let mut sum = 0.0;
    for k in 0..=kmax {
        let s = (s0 * s0 + k as f64 * s1 * s1).sqrt().max(1e-9);
        let z = (x - ped - k as f64 * gain) / s;
        if z.abs() < 12.0 {
            sum += generalized_poisson(k, mu, lambda) * (-0.5 * z * z).exp() * inv_sqrt_2pi / s;
        }
    }
    norm * sum
}

/// Result of fitting a low-light SiPM finger charge histogram with the Vinogradov generalized
/// Poisson model.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HamburgFingerFit {
    pub method: String,
    pub axis_scaled_from_vs: bool,
    pub termination_ohm: f64,
    pub gain_mv_ns: Value,
    pub gain_vs: Value,
    /// `gain_vs / (termination_ohm * e)` assuming no unstated external amplifier (`A_amp = 1`).
    pub gain_50ohm_unamplified: Value,
    pub pedestal_mv_ns: Value,
    pub noise_sigma_mv_ns: Value,
    pub spe_sigma_mv_ns: Value,
    pub gain_spread_sigma: Value,
    pub mean_primary_pe: Value,
    pub gp_lambda: Value,
    /// Exact probability of >= 1 prompt crosstalk secondary per primary avalanche: `1 - exp(-λ)`.
    pub crosstalk_prob: Value,
    /// Mean avalanches per primary trigger (Excess Charge Factor): `1 / (1 - λ)`.
    pub excess_charge_factor: Value,
    pub chi2: f64,
    pub ndf: usize,
    pub chi2_ndf: f64,
    pub converged: bool,
    pub passed_chi2_criterion: bool,
    pub notes: Vec<String>,
}

impl HamburgFingerFit {
    /// Converts this fit into a standard [`ParamFit`] compatible with [`crate::calibrate::Suggestion`].
    pub fn to_param_fit(&self) -> ParamFit {
        let mut params = BTreeMap::new();
        params.insert("gain_mv_ns".into(), self.gain_mv_ns);
        params.insert("gain_vs".into(), self.gain_vs);
        params.insert("gain_50ohm_unamplified".into(), self.gain_50ohm_unamplified);
        params.insert("pedestal_mv_ns".into(), self.pedestal_mv_ns);
        params.insert("noise_sigma_mv_ns".into(), self.noise_sigma_mv_ns);
        params.insert("spe_sigma_mv_ns".into(), self.spe_sigma_mv_ns);
        params.insert("gain_spread_sigma".into(), self.gain_spread_sigma);
        params.insert("mean_primary_pe".into(), self.mean_primary_pe);
        params.insert("gp_lambda".into(), self.gp_lambda);
        params.insert("crosstalk_prob".into(), self.crosstalk_prob);
        params.insert("excess_charge_factor".into(), self.excess_charge_factor);
        ParamFit {
            method: self.method.clone(),
            params,
            chi2: self.chi2,
            ndf: self.ndf,
            converged: self.converged,
            notes: self.notes.clone(),
        }
    }
}

/// Estimates initial `(pedestal, gain, sigma0)` from a smoothed finger histogram.
fn estimate_finger_seed(
    x: &[f64],
    counts: &[f64],
    dx: f64,
    gain_guess_mv_ns: Option<f64>,
) -> Result<(f64, f64, f64), String> {
    let n = counts.len();
    let smooth_once = |src: &[f64]| -> Vec<f64> {
        let mut out = vec![0.0_f64; src.len()];
        for (i, slot) in out.iter_mut().enumerate() {
            let mut acc = 0.0;
            let mut wsum = 0.0;
            for (off, w) in [(-2isize, 1.0), (-1, 2.0), (0, 3.0), (1, 2.0), (2, 1.0)] {
                let j = i as isize + off;
                if j >= 0 && (j as usize) < src.len() {
                    acc += w * src[j as usize];
                    wsum += w;
                }
            }
            *slot = acc / wsum;
        }
        out
    };
    let sm = smooth_once(&smooth_once(counts));
    let sm_max = sm.iter().copied().fold(0.0_f64, f64::max);
    if sm_max <= 0.0 {
        return Err("finger spectrum: histogram has no positive counts".into());
    }
    let win: usize = if n >= 120 { 3 } else { 2 };
    let min_sep = if let Some(g) = gain_guess_mv_ns {
        ((0.45 * g / dx).round() as usize).clamp(3, (n / 4).max(3))
    } else {
        (n / 50).max(3)
    };
    let find_peaks = |rel_thresh: f64| -> Vec<usize> {
        let thresh = rel_thresh * sm_max;
        let mut peaks: Vec<usize> = Vec::new();
        if n <= 2 * win {
            return peaks;
        }
        for i in win..(n - win) {
            let c = sm[i];
            let is_local_max = c > thresh
                && (i - win..=i + win).all(|j| sm[j] <= c)
                && (i - win..=i + win).any(|j| sm[j] < c);
            if is_local_max {
                match peaks.last_mut() {
                    Some(last) if i - *last < min_sep => {
                        if c > sm[*last] {
                            *last = i;
                        }
                        continue;
                    }
                    _ => {}
                }
                peaks.push(i);
            }
        }
        peaks
    };
    // Use 6% primary threshold so isolated low-count left-tail Poisson spikes (~1.5% of max)
    // cannot hijack the pedestal seed; fall back to 1.5% only if fewer than two peaks survive.
    let mut raw_peaks = find_peaks(0.06);
    if raw_peaks.len() < 2 {
        let fallback = find_peaks(0.015);
        if fallback.len() > raw_peaks.len() {
            raw_peaks = fallback;
        }
    }
    if raw_peaks.is_empty() {
        return Err("finger spectrum: no peak found".into());
    }
    let ip0 = raw_peaks[0];
    let ped = x[ip0];
    let half = 0.5 * sm[ip0];
    let il = (0..ip0).rev().find(|&i| sm[i] < half).unwrap_or(0);
    let s0_est = ((ped - x[il]) / 1.1774).max(dx);

    let gain = if let Some(g) = gain_guess_mv_ns {
        g
    } else if raw_peaks.len() >= 2 {
        let mut diffs: Vec<f64> = raw_peaks
            .windows(2)
            .take(5)
            .map(|w| x[w[1]] - x[w[0]])
            .filter(|&d| d > 0.0)
            .collect();
        diffs.sort_by(f64::total_cmp);
        diffs[diffs.len() / 2]
    } else {
        // Autocorrelation lag fallback when only one local maximum survived smoothing.
        let mean = sm.iter().sum::<f64>() / n as f64;
        let centered: Vec<f64> = sm.iter().map(|&v| v - mean).collect();
        let max_lag = (n / 3).max(6);
        let mut ac = vec![0.0; max_lag];
        for (lag, slot) in ac.iter_mut().enumerate() {
            *slot = centered[..n - lag]
                .iter()
                .zip(&centered[lag..])
                .map(|(a, b)| a * b)
                .sum();
        }
        let first_min = (1..max_lag.saturating_sub(2))
            .find(|&l| ac[l] <= ac[l - 1] && ac[l] <= ac[l + 1])
            .ok_or_else(|| {
                "finger spectrum: only one peak found; pass an explicit gain guess".to_string()
            })?;
        let best_lag = ((first_min + 1)..max_lag.saturating_sub(1))
            .max_by(|&a, &b| ac[a].total_cmp(&ac[b]))
            .filter(|&l| ac[l] > 0.0)
            .ok_or_else(|| {
                "finger spectrum: could not resolve finger spacing; pass a gain guess".to_string()
            })?;
        best_lag as f64 * dx
    };
    Ok((ped, gain, s0_est.min(0.35 * gain)))
}

/// Fits a low-light Hamburg SiPM finger charge histogram (`area` in `mV·ns` or raw `V·s`,
/// `counts`) with the bounded Vinogradov generalized-Poisson model.
///
/// If the axis span is `< 1e-6`, the input is assumed to be raw `V·s` and rescaled to `mV·ns`
/// (`* 1e12`) internally to avoid numerical Jacobian / sigma floor distortion.
pub fn fit_hamburg_finger(
    input: &FitInput,
    area: &[f64],
    counts: &[f64],
    gain_guess_mv_ns: Option<f64>,
    termination_ohm: f64,
) -> Result<HamburgFingerFit, String> {
    ensure_not_holdout(input)?;
    if area.len() != counts.len() {
        return Err("hamburg finger: area and counts lengths differ".into());
    }
    let n = area.len();
    if n < 20 {
        return Err(format!("hamburg finger: needs at least 20 bins (got {n})"));
    }
    if !termination_ohm.is_finite() || termination_ohm <= 0.0 {
        return Err("hamburg finger: termination_ohm must be finite and positive".into());
    }
    if area.iter().any(|v| !v.is_finite()) || counts.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err("hamburg finger: non-finite axis/counts or negative counts".into());
    }
    if area.windows(2).any(|w| w[1] <= w[0]) {
        return Err("hamburg finger: bin centers must be strictly increasing".into());
    }
    let total: f64 = counts.iter().sum();
    if total < 50.0 {
        return Err(format!(
            "hamburg finger: total counts {total:.1} below minimum 50"
        ));
    }
    let raw_span = area[n - 1] - area[0];
    let axis_scaled_from_vs = raw_span < 1e-6;
    let scale = if axis_scaled_from_vs { 1e12 } else { 1.0 };
    let x: Vec<f64> = area.iter().map(|&v| v * scale).collect();
    let dx = (x[n - 1] - x[0]) / (n - 1) as f64;

    if gain_guess_mv_ns.is_some_and(|g| !g.is_finite() || g <= 0.0) {
        return Err("hamburg finger: gain_guess_mv_ns must be finite and positive".into());
    }
    let (ped0, gain0, s0_0) = estimate_finger_seed(&x, counts, dx, gain_guess_mv_ns)?;

    // Method-of-moments seed for Generalized Poisson (mean = mu/(1-lam), Fano = 1/(1-lam)^2).
    let mean_x: f64 = x.iter().zip(counts).map(|(a, c)| a * c).sum::<f64>() / total;
    let var_x: f64 = x
        .iter()
        .zip(counts)
        .map(|(a, c)| (a - mean_x).powi(2) * c)
        .sum::<f64>()
        / total;
    let m_pe = ((mean_x - ped0) / gain0).clamp(0.08, 30.0);
    let var_pe = ((var_x - s0_0 * s0_0) / (gain0 * gain0)).max(m_pe);
    let fano = (var_pe / m_pe).max(1.0);
    let lam0 = (1.0 - 1.0 / fano.sqrt()).clamp(0.02, 0.55);
    let mu0 = (m_pe * (1.0 - lam0)).clamp(0.05, 25.0);
    let s1_0 = (0.08 * gain0).max(0.25 * dx);

    let p0 = [
        (total * dx).ln(),
        mu0.ln(),
        logit(lam0 / GP_LAMBDA_MAX),
        ped0,
        gain0.ln(),
        s0_0.ln(),
        s1_0.ln(),
    ];
    // Pass 1: Neyman-floored weights for initial convergence; passes 2-3: Pearson IRLS weights
    // sigma_i = sqrt(max(model_i, 1)) eliminate Neyman's -1/bin downward bias in low-count
    // valleys and high-k crosstalk tail bins.
    let sig_init: Vec<f64> = counts.iter().map(|&c| c.max(1.0).sqrt()).collect();
    let r1 = levenberg_marquardt(&bounded_finger_model, &x, counts, &sig_init, &p0, 300);
    if !r1.chi2.is_finite() || r1.params.iter().any(|v| !v.is_finite()) {
        return Err("hamburg finger: Levenberg-Marquardt produced non-finite parameters".into());
    }
    let sig_pearson: Vec<f64> = x
        .iter()
        .map(|&xi| bounded_finger_model(xi, &r1.params).max(1.0).sqrt())
        .collect();
    let r2 = levenberg_marquardt(
        &bounded_finger_model,
        &x,
        counts,
        &sig_pearson,
        &r1.params,
        300,
    );
    let r = if r2.chi2.is_finite() && r2.params.iter().all(|v| v.is_finite()) {
        let sig_final: Vec<f64> = x
            .iter()
            .map(|&xi| bounded_finger_model(xi, &r2.params).max(1.0).sqrt())
            .collect();
        let r3 = levenberg_marquardt(
            &bounded_finger_model,
            &x,
            counts,
            &sig_final,
            &r2.params,
            200,
        );
        if r3.chi2.is_finite() && r3.params.iter().all(|v| v.is_finite()) {
            r3
        } else {
            r2
        }
    } else {
        r1
    };

    let mu = r.params[1].clamp(-12.0, 6.0).exp();
    let mu_err = mu * r.errors[1];
    let sig_l = sigmoid(r.params[2]);
    let lam = GP_LAMBDA_MAX * sig_l;
    let lam_err = GP_LAMBDA_MAX * sig_l * (1.0 - sig_l) * r.errors[2];
    let ped = r.params[3];
    let ped_err = r.errors[3];
    let gain = r.params[4].clamp(-12.0, 14.0).exp();
    let gain_err = gain * r.errors[4];
    let s0 = r.params[5].clamp(-14.0, 12.0).exp();
    let s0_err = s0 * r.errors[5];
    let s1 = r.params[6].clamp(-14.0, 12.0).exp();
    let s1_err = s1 * r.errors[6];

    let gain_spread = s1 / gain;
    let gain_spread_err = gain_spread * ((s1_err / s1).powi(2) + (gain_err / gain).powi(2)).sqrt();
    let p_ct = 1.0 - (-lam).exp();
    let p_ct_err = (-lam).exp() * lam_err;
    let ecf = 1.0 / (1.0 - lam);
    let ecf_err = lam_err / (1.0 - lam).powi(2);

    let gain_vs = gain * 1e-12;
    let gain_vs_err = gain_err * 1e-12;
    let g_50 = gain_vs / (termination_ohm * E_CHARGE);
    let g_50_err = gain_vs_err / (termination_ohm * E_CHARGE);

    let chi2_ndf = if r.ndf > 0 {
        r.chi2 / r.ndf as f64
    } else {
        f64::NAN
    };
    let mut notes = vec![
        format!(
            "gain_50ohm_unamplified = gain_vs / ({termination_ohm} Ω · e) assumes A_amp = 1; external preamp gain is not stored in HDF5 setup/"
        ),
        "crosstalk_prob = 1 - exp(-gp_lambda) (exact >=1 prompt secondary probability in Vinogradov branching); gp_lambda and ECF = 1/(1-lambda) reported alongside".into(),
    ];
    if axis_scaled_from_vs {
        notes.push("input axis detected as V·s (span < 1e-6) and rescaled by 1e12 to mV·ns".into());
    }

    Ok(HamburgFingerFit {
        method: "hamburg_finger_generalized_poisson".into(),
        axis_scaled_from_vs,
        termination_ohm,
        gain_mv_ns: Value {
            value: gain,
            error: gain_err,
        },
        gain_vs: Value {
            value: gain_vs,
            error: gain_vs_err,
        },
        gain_50ohm_unamplified: Value {
            value: g_50,
            error: g_50_err,
        },
        pedestal_mv_ns: Value {
            value: ped,
            error: ped_err,
        },
        noise_sigma_mv_ns: Value {
            value: s0,
            error: s0_err,
        },
        spe_sigma_mv_ns: Value {
            value: s1,
            error: s1_err,
        },
        gain_spread_sigma: Value {
            value: gain_spread,
            error: gain_spread_err,
        },
        mean_primary_pe: Value {
            value: mu,
            error: mu_err,
        },
        gp_lambda: Value {
            value: lam,
            error: lam_err,
        },
        crosstalk_prob: Value {
            value: p_ct,
            error: p_ct_err,
        },
        excess_charge_factor: Value {
            value: ecf,
            error: ecf_err,
        },
        chi2: r.chi2,
        ndf: r.ndf,
        chi2_ndf,
        converged: r.converged,
        passed_chi2_criterion: chi2_ndf.is_finite() && chi2_ndf <= C4_FINGER_CHI2_NDF_MAX,
        notes,
    })
}

/// Linear gain vs overvoltage fit: `G(V_ov) = intercept + slope * V_ov`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GainOvervoltageFit {
    pub points_used: usize,
    pub slope_mv_ns_per_v: Value,
    pub intercept_mv_ns: Value,
    /// Extrapolated `V_ov` where `G = 0` (`-intercept / slope`); ideal SiPM has `0.0 V`.
    pub v_ov_zero_intercept_v: Value,
    pub gain_at_3v_mv_ns: f64,
    pub gain_at_5v_mv_ns: f64,
    pub max_abs_rel_resid: f64,
    pub chi2: f64,
    pub ndf: usize,
    pub chi2_ndf: f64,
    pub converged: bool,
    pub passed_linearity: bool,
}

/// Fits `gain_mv_ns(V_ov) = intercept + slope * V_ov` with weighted least squares.
pub fn fit_gain_overvoltage(
    input: &FitInput,
    v_ov: &[f64],
    gain_mv_ns: &[f64],
    gain_err_mv_ns: &[f64],
) -> Result<GainOvervoltageFit, String> {
    ensure_not_holdout(input)?;
    if v_ov.len() != gain_mv_ns.len() || v_ov.len() != gain_err_mv_ns.len() {
        return Err("gain(V_ov): input slice lengths differ".into());
    }
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let mut es = Vec::new();
    for ((&v, &g), &e) in v_ov.iter().zip(gain_mv_ns).zip(gain_err_mv_ns) {
        if v.is_finite() && v > 0.0 && g.is_finite() && g > 0.0 && e.is_finite() && e > 0.0 {
            xs.push(v);
            ys.push(g);
            es.push(e);
        }
    }
    if xs.len() < 3 {
        return Err(format!(
            "gain(V_ov): needs at least 3 finite positive points (got {})",
            xs.len()
        ));
    }
    let lin = |x: f64, p: &[f64]| p[0] + p[1] * x;
    let slope0 = (ys[ys.len() - 1] - ys[0]) / (xs[xs.len() - 1] - xs[0]).max(1e-6);
    let r = levenberg_marquardt(&lin, &xs, &ys, &es, &[0.0, slope0.max(0.1)], 100);
    if !r.params[1].is_finite() || r.params[1] <= 0.0 {
        return Err("gain(V_ov): gain does not grow with overvoltage".into());
    }
    let b = r.params[0];
    let eb = r.errors[0];
    let m = r.params[1];
    let em = r.errors[1];
    let v0 = -b / m;
    let ev0 = ((eb / m).powi(2) + (b * em / (m * m)).powi(2)).sqrt();
    let max_abs_rel_resid = xs
        .iter()
        .zip(&ys)
        .map(|(&x, &y)| ((y - (b + m * x)) / y).abs())
        .fold(0.0_f64, f64::max);
    let chi2_ndf = if r.ndf > 0 {
        r.chi2 / r.ndf as f64
    } else {
        f64::NAN
    };
    let passed_linearity =
        max_abs_rel_resid <= C4_GAIN_LINEARITY_REL_MAX && v0.abs() <= C4_GAIN_INTERCEPT_MAX_V;
    Ok(GainOvervoltageFit {
        points_used: xs.len(),
        slope_mv_ns_per_v: Value {
            value: m,
            error: em,
        },
        intercept_mv_ns: Value {
            value: b,
            error: eb,
        },
        v_ov_zero_intercept_v: Value {
            value: v0,
            error: ev0,
        },
        gain_at_3v_mv_ns: b + 3.0 * m,
        gain_at_5v_mv_ns: b + 5.0 * m,
        max_abs_rel_resid,
        chi2: r.chi2,
        ndf: r.ndf,
        chi2_ndf,
        converged: r.converged,
        passed_linearity,
    })
}

/// Indirect DC dark-current temperature scaling fit (`I_dark(T) = I_ref * 2^((T - T_ref) / T2)`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HamburgDarkCurrentTempFit {
    pub method: String,
    pub min_temp_c_filter: Option<f64>,
    pub t_ref_k: f64,
    pub points_used: usize,
    pub i_dark_at_t_ref_na: Value,
    pub dcr_doubling_temperature_k: Value,
    pub alpha_per_k: Value,
    pub chi2: f64,
    pub ndf: usize,
    pub chi2_ndf: f64,
    pub converged: bool,
    pub passed_chi2_criterion: bool,
    pub notes: Vec<String>,
}

/// Fits DC dark current `I_dark(T)` [A] at fixed overvoltage with the single-exponential
/// doubling-temperature model used by LOD-0 (`fit_dcr_temperature_weighted`).
///
/// This constrains `dcr_doubling_temperature_k` indirectly (at fixed `V_ov`, `G` and `ECF` are
/// nearly constant with `T`), while direct dark-pulse inter-arrival DCR remains [`NOT_MEASURED`].
pub fn fit_dark_current_temperature(
    input: &FitInput,
    temp_k: &[f64],
    i_dark_a: &[f64],
    i_dark_err_a: &[f64],
    t_ref_k: f64,
    min_temp_c: Option<f64>,
) -> Result<HamburgDarkCurrentTempFit, String> {
    ensure_not_holdout(input)?;
    if temp_k.len() != i_dark_a.len() || temp_k.len() != i_dark_err_a.len() {
        return Err("dark-current(T): input lengths differ".into());
    }
    if !t_ref_k.is_finite() || t_ref_k <= 0.0 {
        return Err("dark-current(T): t_ref_k must be finite and positive".into());
    }
    let mut ts = Vec::new();
    let mut ys_na = Vec::new();
    let mut es_na = Vec::new();
    for ((&tk, &ia), &ea) in temp_k.iter().zip(i_dark_a).zip(i_dark_err_a) {
        if !(tk.is_finite() && ia.is_finite() && ia > 0.0 && ea.is_finite() && ea > 0.0) {
            continue;
        }
        if min_temp_c.is_some_and(|t_min| tk - 273.15 < t_min - 1e-6) {
            continue;
        }
        ts.push(tk);
        ys_na.push(ia * 1e9);
        es_na.push(ea * 1e9);
    }
    if ts.len() < 3 {
        return Err(format!(
            "dark-current(T): needs at least 3 valid points after filter (got {})",
            ts.len()
        ));
    }
    let fit = fit_dcr_temperature_weighted(input, &ts, &ys_na, &es_na, t_ref_k)?;
    let i_ref = fit.params["dark_count_rate_kcps"];
    let t2 = fit.params["dcr_doubling_temperature_k"];
    let alpha_v = std::f64::consts::LN_2 / t2.value;
    let alpha_e = alpha_v * (t2.error / t2.value).abs();
    let chi2_ndf = if fit.ndf > 0 {
        fit.chi2 / fit.ndf as f64
    } else {
        f64::NAN
    };
    Ok(HamburgDarkCurrentTempFit {
        method: "indirect_dark_current_temperature_loglinear".into(),
        min_temp_c_filter: min_temp_c,
        t_ref_k,
        points_used: ts.len(),
        i_dark_at_t_ref_na: i_ref,
        dcr_doubling_temperature_k: t2,
        alpha_per_k: Value {
            value: alpha_v,
            error: alpha_e,
        },
        chi2: fit.chi2,
        ndf: fit.ndf,
        chi2_ndf,
        converged: fit.converged,
        passed_chi2_criterion: chi2_ndf.is_finite() && chi2_ndf <= C4_DCR_CURRENT_CHI2_NDF_MAX,
        notes: vec![
            "Indirect DC dark-current temperature scaling at constant overvoltage; includes excess charge factor and any low-T surface leakage floor".into(),
            format!("Direct pulse-counting / inter-arrival DCR: {NOT_MEASURED}"),
        ],
    })
}

/// Converts a DC dark current `I_dark` [A] to an indirect effective DCR proxy [kcps]:
/// `DCR_proxy = I_dark / (e * G * ECF)` where `ECF = 1 / (1 - gp_lambda)`.
pub fn dcr_proxy_from_dark_current(
    i_dark_a: f64,
    i_dark_err_a: f64,
    gain_electrons: f64,
    gain_err: f64,
    gp_lambda: f64,
    gp_lambda_err: f64,
) -> Result<Value, String> {
    for (name, v) in [
        ("i_dark_a", i_dark_a),
        ("i_dark_err_a", i_dark_err_a),
        ("gain_electrons", gain_electrons),
        ("gain_err", gain_err),
        ("gp_lambda", gp_lambda),
        ("gp_lambda_err", gp_lambda_err),
    ] {
        if !v.is_finite() {
            return Err(format!("dcr_proxy: {name} must be finite"));
        }
    }
    if i_dark_a <= 0.0 || i_dark_err_a < 0.0 {
        return Err("dcr_proxy: i_dark_a must be > 0 and i_dark_err_a >= 0".into());
    }
    if gain_electrons <= 0.0 || gain_err < 0.0 {
        return Err("dcr_proxy: gain_electrons must be > 0 and gain_err >= 0".into());
    }
    if !(0.0..0.95).contains(&gp_lambda) || gp_lambda_err < 0.0 {
        return Err("dcr_proxy: gp_lambda must lie in [0, 0.95) with non-negative error".into());
    }
    let one_minus = 1.0 - gp_lambda;
    let ecf = 1.0 / one_minus;
    let dcr_kcps = i_dark_a / (E_CHARGE * gain_electrons * ecf) * 1e-3;
    let rel_err = ((i_dark_err_a / i_dark_a).powi(2)
        + (gain_err / gain_electrons).powi(2)
        + (gp_lambda_err / one_minus).powi(2))
    .sqrt();
    Ok(Value {
        value: dcr_kcps,
        error: dcr_kcps * rel_err,
    })
}

/// Estimates DCR [kcps] from a pre-signal baseline dark-pulse tagger fraction `p = n_tagged / n_events`
/// over a baseline window `baseline_length_ns` via Poisson zero-probability `DCR = -ln(1 - p) / T`.
///
/// Returns `Err` cleanly when `n_tagged == 0` (meaning the tagger did not fire or does not encode
/// baseline dark pulses -> `ÖLÇÜLMEDİ`).
pub fn estimate_dcr_from_baseline_tagger(
    n_tagged: usize,
    n_events: usize,
    baseline_length_ns: f64,
) -> Result<Value, String> {
    if n_events == 0 {
        return Err("baseline tagger: n_events must be > 0".into());
    }
    if !baseline_length_ns.is_finite() || baseline_length_ns <= 0.0 {
        return Err("baseline tagger: baseline_length_ns must be finite and positive".into());
    }
    if n_tagged == 0 {
        return Err(format!(
            "baseline tagger: 0 tagged events in {n_events} triggers ({NOT_MEASURED})"
        ));
    }
    if n_tagged >= n_events {
        return Err("baseline tagger: saturated (n_tagged >= n_events)".into());
    }
    let p = n_tagged as f64 / n_events as f64;
    let p_err = (p * (1.0 - p) / n_events as f64).sqrt();
    let t_s = baseline_length_ns * 1e-9;
    let dcr_kcps = -(1.0 - p).ln() / t_s * 1e-3;
    let dcr_err_kcps = p_err / ((1.0 - p) * t_s) * 1e-3;
    Ok(Value {
        value: dcr_kcps,
        error: dcr_err_kcps,
    })
}

/// Pulse-integration gate diagnostic from the 20-step `integration step` scan (`corner_gate_scan.csv`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HamburgGateScanDiagnostic {
    pub gates_evaluated: usize,
    pub gate_120ns_actual_ns: f64,
    pub max_gate_ns: f64,
    pub charge_fraction_at_120ns: f64,
    pub meets_90pct_readme_claim: bool,
    pub afterpulse_status: String,
}

/// Evaluates the integrated-charge fraction captured at the 120 ns gate relative to the longest
/// recorded integration gate. Never fabricates `afterpulse_prob` or `afterpulse_tau_ns`.
pub fn analyze_gate_scan(
    gate_ns: &[f64],
    mean_vs: &[f64],
) -> Result<HamburgGateScanDiagnostic, String> {
    if gate_ns.len() != mean_vs.len() || gate_ns.len() < 2 {
        return Err("gate scan: requires at least 2 matching (gate_ns, mean_vs) points".into());
    }
    let pts: Vec<(f64, f64)> = gate_ns
        .iter()
        .zip(mean_vs)
        .filter(|(t, q)| t.is_finite() && **t > 0.0 && q.is_finite())
        .map(|(&t, &q)| (t, q))
        .collect();
    if pts.len() < 2 {
        return Err("gate scan: fewer than 2 finite positive gate points".into());
    }
    let &(t_max, q_max) = pts
        .iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .ok_or("gate scan: empty")?;
    if q_max <= 0.0 {
        return Err("gate scan: charge at longest gate is not positive".into());
    }
    let &(t_120, q_120) = pts
        .iter()
        .min_by(|a, b| (a.0 - 120.0).abs().total_cmp(&(b.0 - 120.0).abs()))
        .ok_or("gate scan: empty")?;
    let frac = q_120 / q_max;
    Ok(HamburgGateScanDiagnostic {
        gates_evaluated: pts.len(),
        gate_120ns_actual_ns: t_120,
        max_gate_ns: t_max,
        charge_fraction_at_120ns: frac,
        meets_90pct_readme_claim: frac >= C4_GATE_120NS_MIN_FRAC,
        afterpulse_status: format!(
            "{NOT_MEASURED}: gate scan mixes primary RC recovery tail with any fast delayed correlated noise; multi-event waveforms and inter-arrival timestamps are absent"
        ),
    })
}

/// Verified HDF5 schema audit (`docs/calibration/hamburg_h5_schema.json`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HamburgSchemaAudit {
    pub dataset: String,
    pub doi: String,
    pub corner_conditions: usize,
    pub matrix_conditions: usize,
    pub corner_angles: usize,
    pub matrix_angles: usize,
    pub corner_events_per_angle: usize,
    pub matrix_events_per_angle: usize,
    pub integration_gates: usize,
    pub scope_xstop_ns: f64,
    pub waveforms_per_angle: usize,
    pub observables: BTreeMap<String, String>,
}

/// Audits `docs/calibration/hamburg_h5_schema.json` to programmatically verify what observables
/// exist in `corner`/`matrix` and why direct inter-arrival DCR and afterpulse are `ÖLÇÜLMEDİ`.
pub fn audit_hamburg_schema_json(schema_json_text: &str) -> Result<HamburgSchemaAudit, String> {
    let v: serde_json::Value =
        serde_json::from_str(schema_json_text).map_err(|e| format!("hamburg schema JSON: {e}"))?;
    let dataset = v["dataset"]
        .as_str()
        .ok_or("hamburg schema: missing dataset")?
        .to_string();
    if dataset != HAMBURG_DATASET_ID {
        return Err(format!(
            "hamburg schema: unexpected dataset '{dataset}' (expected '{HAMBURG_DATASET_ID}')"
        ));
    }
    let doi = v["doi"].as_str().unwrap_or_default().to_string();
    let files = v["files"]
        .as_array()
        .ok_or("hamburg schema: missing files array")?;
    let find_file = |prefix: &str| {
        files
            .iter()
            .find(|f| {
                f["file"]
                    .as_str()
                    .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".h5"))
            })
            .ok_or_else(|| format!("hamburg schema: missing {prefix}*.h5 entry"))
    };
    let corner = find_file("corner_")?;
    let matrix = find_file("matrix_")?;

    let c_conds = corner["conditions"]
        .as_array()
        .map(Vec::len)
        .ok_or("hamburg schema: corner conditions missing")?;
    let m_conds = matrix["conditions"]
        .as_array()
        .map(Vec::len)
        .ok_or("hamburg schema: matrix conditions missing")?;

    let shape_of = |file: &serde_json::Value, key: &str| -> Result<Vec<usize>, String> {
        let arr = file["dataset_templates"][key]["shapes"][0]
            .as_array()
            .ok_or_else(|| format!("hamburg schema: missing shape for {key}"))?;
        arr.iter()
            .map(|x| {
                x.as_u64()
                    .map(|u| u as usize)
                    .ok_or_else(|| format!("hamburg schema: non-integer dim in {key}"))
            })
            .collect()
    };
    let c_laser = shape_of(
        corner,
        "measurements/temperature<N>/biasvoltage<N>/timedelta<N>/laser only",
    )?;
    let m_laser = shape_of(
        matrix,
        "measurements/temperature<N>/biasvoltage<N>/timedelta<N>/laser only",
    )?;
    let c_wfmn = shape_of(
        corner,
        "measurements/temperature<N>/biasvoltage<N>/timedelta<N>/wfmn laser only",
    )?;
    if c_laser.len() != 3 || m_laser.len() != 3 || c_wfmn.len() != 3 {
        return Err("hamburg schema: unexpected tensor rank".into());
    }
    let xstop_s = corner["dataset_templates"]["setup/Scope/XStop"]["sample"]
        .as_f64()
        .ok_or("hamburg schema: missing setup/Scope/XStop")?;
    let scope_xstop_ns = xstop_s * 1e9;
    let waveforms_per_angle = c_wfmn[1];

    let mut observables = BTreeMap::new();
    observables.insert(
        "gain_finger_spectrum".into(),
        format!(
            "MEASURABLE: low-light laser-only charge histograms ({} events/angle in corner, {} in matrix, {} gates)",
            c_laser[2], m_laser[2], c_laser[1]
        ),
    );
    observables.insert(
        "crosstalk_prob".into(),
        "MEASURABLE: generalized Poisson (Vinogradov) λ from low-light finger spectra".into(),
    );
    observables.insert(
        "breakdown_voltage_vs_temp".into(),
        format!(
            "MEASURABLE: Keithley control/biasvoltage/mean - overvoltage across {m_conds} matrix conditions"
        ),
    );
    observables.insert(
        "dcr_indirect_dark_current_temp".into(),
        "MEASURABLE (indirect): Keithley DC dark current I_dark(T) at constant overvoltage".into(),
    );
    observables.insert(
        "dcr_direct_interarrival".into(),
        format!(
            "{NOT_MEASURED}: no dark inter-arrival histogram or multi-event dark waveforms (wfmn stores {waveforms_per_angle} waveform/angle)"
        ),
    );
    observables.insert(
        "afterpulse_prob_and_tau".into(),
        format!(
            "{NOT_MEASURED}: only {waveforms_per_angle} waveform/angle ending at +{scope_xstop_ns:.2} ns; no multi-event waveforms or inter-arrival timestamps"
        ),
    );

    Ok(HamburgSchemaAudit {
        dataset,
        doi,
        corner_conditions: c_conds,
        matrix_conditions: m_conds,
        corner_angles: c_laser[0],
        matrix_angles: m_laser[0],
        corner_events_per_angle: c_laser[2],
        matrix_events_per_angle: m_laser[2],
        integration_gates: c_laser[1],
        scope_xstop_ns,
        waveforms_per_angle,
        observables,
    })
}

/// Complete report produced from `calibration/derived/uhh_sipm_single_step/`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HamburgC4Report {
    pub dataset_id: String,
    pub doi: Option<String>,
    pub license: String,
    pub holdout_2_touched: bool,
    pub corner_finger: HamburgFingerFit,
    pub corner_finger_60ns: Option<HamburgFingerFit>,
    pub matrix_20c_gain_overvoltage: Option<GainOvervoltageFit>,
    pub matrix_20c_60ns_gain_overvoltage: Option<GainOvervoltageFit>,
    pub breakdown_voltage_temp: Option<ParamFit>,
    pub breakdown_slope_within_ref: Option<bool>,
    pub dark_current_temp_fits: BTreeMap<String, HamburgDarkCurrentTempFit>,
    pub baseline_tagger_dcr_20c_5v_kcps: Option<Value>,
    pub gate_scan: Option<HamburgGateScanDiagnostic>,
    pub direct_interarrival_dcr: String,
    pub afterpulse_prob: String,
    pub afterpulse_tau_ns: String,
    pub notes: Vec<String>,
}

fn fit_matrix_20c_overvoltage_table(
    input: &FitInput,
    tbl: &crate::measurement::Table,
    gain_5v_ref: f64,
    label: &str,
    notes: &mut Vec<String>,
) -> Result<Option<GainOvervoltageFit>, String> {
    let t_col = tbl
        .column("temperature_set_c")
        .ok_or_else(|| format!("{label}: missing temperature_set_c"))?;
    let v_col = tbl
        .column("overvoltage_v")
        .ok_or_else(|| format!("{label}: missing overvoltage_v"))?;
    let x_col = tbl
        .column("area_mv_ns")
        .or_else(|| tbl.column("area_vs"))
        .ok_or_else(|| format!("{label}: missing area_mv_ns"))?;
    let c_col = tbl
        .column("counts")
        .ok_or_else(|| format!("{label}: missing counts"))?;
    let mut by_vov: BTreeMap<i64, (f64, Vec<f64>, Vec<f64>)> = BTreeMap::new();
    for i in 0..t_col.len() {
        if (t_col[i] - 20.0).abs() <= 0.5 {
            let key = (v_col[i] * 100.0).round() as i64;
            let entry = by_vov
                .entry(key)
                .or_insert_with(|| (v_col[i], Vec::new(), Vec::new()));
            entry.1.push(x_col[i]);
            entry.2.push(c_col[i]);
        }
    }
    let (mut vs, mut gs, mut es) = (Vec::new(), Vec::new(), Vec::new());
    for (vov, xs, cs) in by_vov.into_values() {
        let guess = Some(gain_5v_ref * (vov / 5.0));
        match fit_hamburg_finger(input, &xs, &cs, guess, 50.0) {
            Ok(f) if f.gain_mv_ns.error.is_finite() && f.gain_mv_ns.error > 0.0 => {
                vs.push(vov);
                gs.push(f.gain_mv_ns.value);
                es.push(f.gain_mv_ns.error);
            }
            Ok(_) => notes.push(format!(
                "{label} Vov={vov:.1} V finger fit had non-positive error; skipped in G(V_ov)"
            )),
            Err(e) => notes.push(format!("{label} Vov={vov:.1} V finger fit failed: {e}")),
        }
    }
    if vs.len() >= 3 {
        Ok(Some(fit_gain_overvoltage(input, &vs, &gs, &es)?))
    } else {
        Ok(None)
    }
}

/// Runs the full fit suite on a derived directory produced by
/// `python -I tools/calib/extract.py uhh_sipm_single_step target/hamburg`.
pub fn analyze_hamburg_derived_dir(
    input: &FitInput,
    derived_dir: &Path,
) -> Result<HamburgC4Report, String> {
    ensure_not_holdout(input)?;
    let read_csv = |name: &str| -> Result<crate::measurement::Table, String> {
        let p = derived_dir.join(name);
        let txt = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        csv_table(&txt, name)
    };

    // 1. Corner primary finger spectrum (20 C, V_ov = 5 V, 120 ns gate).
    let cf_tbl = read_csv("corner_finger_120ns.csv")?;
    let cf_x = cf_tbl
        .column("area_mv_ns")
        .or_else(|| cf_tbl.column("area_vs"))
        .ok_or("corner_finger_120ns.csv: missing area_mv_ns/area_vs column")?;
    let cf_c = cf_tbl
        .column("counts")
        .ok_or("corner_finger_120ns.csv: missing counts column")?;
    let corner_finger = fit_hamburg_finger(input, &cf_x, &cf_c, None, 50.0)?;

    // 1b. Corner 60 ns cross-check finger spectrum (sharper valleys, ~81.5% of 120 ns charge).
    let corner_finger_60ns = if derived_dir.join("corner_finger_60ns.csv").is_file() {
        let cf60_tbl = read_csv("corner_finger_60ns.csv")?;
        let cf60_x = cf60_tbl
            .column("area_mv_ns")
            .or_else(|| cf60_tbl.column("area_vs"))
            .ok_or("corner_finger_60ns.csv: missing area_mv_ns/area_vs column")?;
        let cf60_c = cf60_tbl
            .column("counts")
            .ok_or("corner_finger_60ns.csv: missing counts column")?;
        Some(fit_hamburg_finger(input, &cf60_x, &cf60_c, None, 50.0)?)
    } else {
        None
    };

    // 2. Matrix +20 C overvoltage scans at 120 ns and 60 ns (if present).
    let mut notes = Vec::new();
    let matrix_20c_gain_overvoltage = if derived_dir.join("matrix_finger_120ns.csv").is_file() {
        let mf_tbl = read_csv("matrix_finger_120ns.csv")?;
        fit_matrix_20c_overvoltage_table(
            input,
            &mf_tbl,
            corner_finger.gain_mv_ns.value,
            "matrix_finger_120ns.csv",
            &mut notes,
        )?
    } else {
        None
    };
    let matrix_20c_60ns_gain_overvoltage =
        if derived_dir.join("matrix_20c_finger_60ns.csv").is_file() {
            let mf60_tbl = read_csv("matrix_20c_finger_60ns.csv")?;
            let gain_5v_60 = corner_finger_60ns
                .as_ref()
                .map_or(corner_finger.gain_mv_ns.value * 0.82, |f| {
                    f.gain_mv_ns.value
                });
            fit_matrix_20c_overvoltage_table(
                input,
                &mf60_tbl,
                gain_5v_60,
                "matrix_20c_finger_60ns.csv",
                &mut notes,
            )?
        } else {
            None
        };

    // 3. Matrix conditions: V_bd(T), indirect I_dark(T), and optional baseline tagger check.
    let mut breakdown_voltage_temp = None;
    let mut breakdown_slope_within_ref = None;
    let mut dark_current_temp_fits = BTreeMap::new();
    let mut baseline_tagger_dcr_20c_5v_kcps = None;

    if derived_dir.join("matrix_conditions.csv").is_file() {
        let mc = read_csv("matrix_conditions.csv")?;
        let src = mc
            .column("source_code")
            .ok_or("matrix_conditions.csv: missing source_code")?;
        let t_set = mc.column("temperature_set_c");
        let t_k = mc
            .column("temperature_meas_k")
            .ok_or("matrix_conditions.csv: missing temperature_meas_k")?;
        let v_ov = mc
            .column("overvoltage_v")
            .ok_or("matrix_conditions.csv: missing overvoltage_v")?;
        let v_bd = mc
            .column("v_bd_inferred_v")
            .ok_or("matrix_conditions.csv: missing v_bd_inferred_v")?;
        let i_d = mc
            .column("i_dark_intercept_a")
            .ok_or("matrix_conditions.csv: missing i_dark_intercept_a")?;
        let i_e = mc
            .column("i_dark_intercept_err_a")
            .ok_or("matrix_conditions.csv: missing i_dark_intercept_err_a")?;
        let tag_f = mc.column("tagger_nonzero_frac_low");
        let n_ev_col = mc.column("n_events_per_angle");
        let bl_col = mc.column("baseline_length_ns");

        // Breakdown voltage V_bd(T) averaged per temperature across matrix rows (source_code == 1).
        type VovGroup = (f64, Vec<f64>, Vec<f64>, Vec<f64>);
        let mut by_t: BTreeMap<i64, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
        let mut by_vov: BTreeMap<i64, VovGroup> = BTreeMap::new();
        for i in 0..src.len() {
            if src[i] == 0.0 {
                // Corner row: check baseline tagger if nonzero.
                let tag_frac = tag_f.as_ref().map(|v| v[i]).unwrap_or(f64::NAN);
                let n_ev_val = n_ev_col.as_ref().map(|v| v[i]).unwrap_or(f64::NAN);
                let bl_val = bl_col.as_ref().map(|v| v[i]).unwrap_or(f64::NAN);
                if tag_frac.is_finite() && tag_frac > 0.0 && n_ev_val.is_finite() && n_ev_val > 0.0
                {
                    let n_ev = n_ev_val.round() as usize;
                    let n_tag = (tag_frac * n_ev_val).round() as usize;
                    baseline_tagger_dcr_20c_5v_kcps =
                        estimate_dcr_from_baseline_tagger(n_tag, n_ev, bl_val).ok();
                }
                continue;
            }
            if src[i] != 1.0 {
                continue;
            }
            if t_k[i].is_finite() && v_bd[i].is_finite() {
                let t_key = match t_set.as_ref() {
                    Some(ts) if ts[i].is_finite() => ts[i].round() as i64,
                    _ => t_k[i].round() as i64,
                };
                let e = by_t.entry(t_key).or_default();
                e.0.push(t_k[i]);
                e.1.push(v_bd[i]);
            }
            if v_ov[i].is_finite() {
                let v_key = (v_ov[i] * 100.0).round() as i64;
                let e = by_vov
                    .entry(v_key)
                    .or_insert_with(|| (v_ov[i], Vec::new(), Vec::new(), Vec::new()));
                e.1.push(t_k[i]);
                e.2.push(i_d[i]);
                e.3.push(i_e[i]);
            }
        }
        let mut vt_k = Vec::new();
        let mut vv_bd = Vec::new();
        for (tks, vbds) in by_t.into_values() {
            vt_k.push(tks.iter().sum::<f64>() / tks.len() as f64);
            vv_bd.push(vbds.iter().sum::<f64>() / vbds.len() as f64);
        }
        if let Some(Ok(vfit)) =
            (vt_k.len() >= 3).then(|| fit_breakdown_temperature(input, &vt_k, &vv_bd, 293.15, 0.01))
        {
            let slope = vfit.params["breakdown_temp_coeff_mv_per_k"].value;
            breakdown_slope_within_ref =
                Some((slope - C4_VBD_SLOPE_REF_MV_PER_K).abs() <= C4_VBD_SLOPE_TOL_MV_PER_K);
            breakdown_voltage_temp = Some(vfit);
        }
        for (vov, ts, ids, ies) in by_vov.into_values() {
            if let Ok(f_full) = fit_dark_current_temperature(input, &ts, &ids, &ies, 293.15, None) {
                dark_current_temp_fits.insert(format!("vov_{vov:.1}v_full"), f_full);
            }
            if let Ok(f_th) =
                fit_dark_current_temperature(input, &ts, &ids, &ies, 293.15, Some(0.0))
            {
                dark_current_temp_fits.insert(format!("vov_{vov:.1}v_ge_0c"), f_th);
            }
        }
    }

    // 4. Gate scan diagnostic (if present).
    let gate_scan = if derived_dir.join("corner_gate_scan.csv").is_file() {
        let gs = read_csv("corner_gate_scan.csv")?;
        if let (Some(t), Some(q)) = (gs.column("gate_ns"), gs.column("low_mean_vs")) {
            analyze_gate_scan(&t, &q).ok()
        } else {
            None
        }
    } else {
        None
    };

    notes.push(format!(
        "Direct pulse-counting / inter-arrival DCR and individual-event afterpulse (prob, tau) are absent from corner/matrix HDF5 files and remain {NOT_MEASURED}."
    ));

    Ok(HamburgC4Report {
        dataset_id: input.dataset.id.clone(),
        doi: input.dataset.doi.clone(),
        license: input.dataset.license.id.clone(),
        holdout_2_touched: false,
        corner_finger,
        corner_finger_60ns,
        matrix_20c_gain_overvoltage,
        matrix_20c_60ns_gain_overvoltage,
        breakdown_voltage_temp,
        breakdown_slope_within_ref,
        dark_current_temp_fits,
        baseline_tagger_dcr_20c_5v_kcps,
        gate_scan,
        direct_interarrival_dcr: format!(
            "{NOT_MEASURED} (no dark inter-arrival timestamps or multi-event dark waveforms)"
        ),
        afterpulse_prob: format!(
            "{NOT_MEASURED} (only 1 single waveform per angle in wfm/wfmn ending at +217.45 ns)"
        ),
        afterpulse_tau_ns: format!(
            "{NOT_MEASURED} (no afterpulse delay histogram or multi-event waveform archive)"
        ),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_core::Rng;
    use std::path::PathBuf;

    fn repo() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn hamburg_dataset() -> crate::Dataset {
        let lib = crate::load_library(&repo().join("calibration/datasets")).unwrap();
        crate::find(&lib, HAMBURG_DATASET_ID).unwrap().clone()
    }

    /// Generates a synthetic KETEK PM1125-like low-light finger histogram with exact branching
    /// crosstalk (Vinogradov generalized Poisson) + Gaussian pedestal/SPE broadening.
    #[allow(clippy::too_many_arguments)]
    fn synthetic_finger_hist(
        seed: u64,
        n_events: usize,
        mu: f64,
        gp_lambda: f64,
        ped: f64,
        gain: f64,
        s0: f64,
        s1: f64,
        n_bins: usize,
    ) -> (Vec<f64>, Vec<f64>) {
        // Exact inverse-CDF sampling from Generalized Poisson P(k; mu, lambda).
        let mut cdf = Vec::with_capacity(64);
        let mut acc = 0.0;
        for k in 0..64 {
            acc += generalized_poisson(k, mu, gp_lambda);
            cdf.push(acc);
        }
        let mut rng = Rng::new(seed);
        let lo = ped - 4.0 * s0;
        let mean_k = mu / (1.0 - gp_lambda);
        let hi = ped + (mean_k + 4.5 * (mean_k / (1.0 - gp_lambda).powi(2)).sqrt() + 2.0) * gain;
        let dx = (hi - lo) / n_bins as f64;
        let mut counts = vec![0.0; n_bins];
        for _ in 0..n_events {
            let u = rng.next_f64() * acc;
            let k = cdf.iter().position(|&c| u <= c).unwrap_or(cdf.len() - 1);
            let s = (s0 * s0 + k as f64 * s1 * s1).sqrt();
            let q = rng.next_normal(ped + k as f64 * gain, s);
            let b = ((q - lo) / dx).floor();
            if b >= 0.0 && (b as usize) < n_bins {
                counts[b as usize] += 1.0;
            }
        }
        let x: Vec<f64> = (0..n_bins).map(|i| lo + (i as f64 + 0.5) * dx).collect();
        (x, counts)
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn gate_admits_hamburg_1_and_refuses_holdout_2() {
        let lib = crate::load_library(&repo().join("calibration/datasets")).unwrap();
        let ds1 = crate::find(&lib, HAMBURG_DATASET_ID).unwrap();
        assert_eq!(ds1.number, 1);
        assert_eq!(ds1.doi.as_deref(), Some("10.25592/uhhfdm.18483"));
        assert_eq!(ds1.license.id, "CC-BY-4.0");
        assert!(FitInput::admit(ds1).is_ok());

        let ds2 = crate::find(&lib, HAMBURG_HOLDOUT_ID).unwrap();
        assert_eq!(ds2.number, 2);
        assert_eq!(ds2.role, Role::Holdout);
        let err = FitInput::admit(ds2).unwrap_err();
        assert!(err.contains("holdout"), "{err}");
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn audited_hamburg_h5_schema_confirms_observables_and_not_measured_items() {
        let text = std::fs::read_to_string(repo().join("docs/calibration/hamburg_h5_schema.json"))
            .unwrap();
        let audit = audit_hamburg_schema_json(&text).unwrap();
        assert_eq!(audit.dataset, HAMBURG_DATASET_ID);
        assert_eq!(audit.doi, "10.25592/uhhfdm.18483");
        assert_eq!(audit.corner_conditions, 1);
        assert_eq!(audit.matrix_conditions, 45);
        assert_eq!(audit.corner_angles, 261);
        assert_eq!(audit.matrix_angles, 131);
        assert_eq!(audit.corner_events_per_angle, 50_000);
        assert_eq!(audit.matrix_events_per_angle, 10_000);
        assert_eq!(audit.integration_gates, 20);
        assert_eq!(audit.waveforms_per_angle, 1);
        assert!((audit.scope_xstop_ns - 217.45).abs() < 0.05);
        assert!(audit.observables["dcr_direct_interarrival"].contains(NOT_MEASURED));
        assert!(audit.observables["afterpulse_prob_and_tau"].contains(NOT_MEASURED));
        assert!(audit.observables["gain_finger_spectrum"].starts_with("MEASURABLE"));
        assert!(audit.observables["crosstalk_prob"].starts_with("MEASURABLE"));
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn finger_fit_recovers_gain_crosstalk_and_scales_vs_identically() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();
        let (mu, lam, ped, gain, s0, s1) = (2.1, 0.14, 0.25, 6.5, 0.55, 0.42);
        let (x_mv_ns, counts) = synthetic_finger_hist(42, 60_000, mu, lam, ped, gain, s0, s1, 320);

        let f1 = fit_hamburg_finger(&input, &x_mv_ns, &counts, None, 50.0).unwrap();
        assert!(!f1.axis_scaled_from_vs);
        assert!(f1.converged);
        assert!(f1.passed_chi2_criterion, "chi2/ndf = {}", f1.chi2_ndf);
        assert!(
            (f1.gain_mv_ns.value - gain).abs() < 0.06,
            "gain = {:?}",
            f1.gain_mv_ns
        );
        assert!(
            (f1.gp_lambda.value - lam).abs() < 0.015,
            "lambda = {:?}",
            f1.gp_lambda
        );
        let expect_pct = 1.0 - (-lam).exp();
        assert!(
            (f1.crosstalk_prob.value - expect_pct).abs() < 0.015,
            "p_ct = {:?} vs {expect_pct}",
            f1.crosstalk_prob
        );
        assert!(
            (f1.gain_spread_sigma.value - s1 / gain).abs() < 0.01,
            "spread = {:?}",
            f1.gain_spread_sigma
        );
        assert!(
            (f1.mean_primary_pe.value - mu).abs() < 0.05,
            "mu = {:?}",
            f1.mean_primary_pe
        );

        // Identical recovery when passed raw V·s axis (~1e-12 scale, where unclamped sigma would fail).
        let x_vs: Vec<f64> = x_mv_ns.iter().map(|&v| v * 1e-12).collect();
        let f2 = fit_hamburg_finger(&input, &x_vs, &counts, None, 50.0).unwrap();
        assert!(f2.axis_scaled_from_vs);
        assert!((f2.gain_mv_ns.value - f1.gain_mv_ns.value).abs() < 1e-6);
        assert!((f2.gp_lambda.value - f1.gp_lambda.value).abs() < 1e-6);
        assert!((f2.gain_vs.value - f1.gain_mv_ns.value * 1e-12).abs() < 1e-18);

        // Compatible with Suggestion parameter_overrides.
        let pf = f1.to_param_fit();
        let sugg = crate::calibrate::Suggestion::new(&input, "ketek.pm1125", vec![pf]);
        assert!(sugg.parameter_overrides.contains_key("crosstalk_prob"));
        assert!(sugg.parameter_overrides.contains_key("gain_spread_sigma"));
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn real_hamburg_v10_matrix_dark_current_temperature_fit_and_dcr_proxy() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();
        let txt = std::fs::read_to_string(repo().join("docs/calibration/hamburg_v10_result.json"))
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
        let conds = v["matrix"]["conditions"].as_array().unwrap();
        assert_eq!(conds.len(), 45);

        // Extract V_ov = -3.0 V across all 9 temperatures (20 C down to -20 C).
        let (mut t_k, mut i_d, mut i_e) = (Vec::new(), Vec::new(), Vec::new());
        for c in conds {
            if (c["bias_V"].as_f64().unwrap() - (-3.0)).abs() < 1e-6 {
                t_k.push(c["temperature_C"].as_f64().unwrap() + 273.15);
                i_d.push(c["I_dark_A"].as_f64().unwrap());
                i_e.push(c["I_dark_err"].as_f64().unwrap());
            }
        }
        assert_eq!(t_k.len(), 9);

        // Thermal regime (T >= 0 C, 5 points): KETEK PM1125 dark current doubles every ~5.5-6 K.
        let f_th =
            fit_dark_current_temperature(&input, &t_k, &i_d, &i_e, 293.15, Some(0.0)).unwrap();
        assert_eq!(f_th.points_used, 5);
        assert!(f_th.converged);
        let t2 = f_th.dcr_doubling_temperature_k.value;
        assert!((4.2..=7.5).contains(&t2), "T2 = {t2:.3} K");
        assert!(
            (f_th.i_dark_at_t_ref_na.value - 15.6).abs() < 1.5,
            "I_dark(20C,3V) = {:.3} nA",
            f_th.i_dark_at_t_ref_na.value
        );
        // Criterion (chi2/ndf <= 3.0) is never relaxed: tiny statistical errors reveal > 3.0.
        assert!(!f_th.passed_chi2_criterion, "chi2/ndf = {}", f_th.chi2_ndf);
        assert!(f_th.notes.iter().any(|n| n.contains(NOT_MEASURED)));

        // Full range (-20..+20 C, 9 points) also fits cleanly without panicking.
        let f_full = fit_dark_current_temperature(&input, &t_k, &i_d, &i_e, 293.15, None).unwrap();
        assert_eq!(f_full.points_used, 9);
        assert!(f_full.dcr_doubling_temperature_k.value > f_th.dcr_doubling_temperature_k.value);

        // Indirect DCR proxy at 20 C, 3 V using JINST 20 C08030 Table 1 gain (439452 +/- 2151).
        let proxy =
            dcr_proxy_from_dark_current(15.881_189e-9, 3.749e-11, 439_452.0, 2_151.0, 0.14, 0.01)
                .unwrap();
        assert!(
            (proxy.value - 194.0).abs() < 2.0,
            "DCR proxy = {:.2} kcps",
            proxy.value
        );
        assert!(proxy.error > 0.0 && proxy.error < 5.0);
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn gain_overvoltage_baseline_tagger_gate_scan_and_degenerate_inputs() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();

        // Linear gain vs V_ov.
        let vov = [3.0, 3.5, 4.0, 4.5, 5.0];
        let g: Vec<f64> = vov.iter().map(|&v| 1.32 * v + 0.02).collect();
        let ge = [0.02; 5];
        let gf = fit_gain_overvoltage(&input, &vov, &g, &ge).unwrap();
        assert!(gf.converged && gf.passed_linearity);
        assert!((gf.slope_mv_ns_per_v.value - 1.32).abs() < 1e-6);
        assert!((gf.v_ov_zero_intercept_v.value - (-0.02 / 1.32)).abs() < 1e-5);

        // Baseline tagger DCR estimator (p = 2000 / 50000 = 0.04 in 150 ns -> 272.14 kcps).
        let tag_dcr = estimate_dcr_from_baseline_tagger(2000, 50_000, 150.0).unwrap();
        let expect = -(0.96_f64).ln() / 150e-9 * 1e-3;
        assert!((tag_dcr.value - expect).abs() < 1e-6);
        assert!(tag_dcr.error > 0.0 && tag_dcr.error < 10.0);

        // Gate scan diagnostic.
        let gates = [20.0, 60.0, 120.0, 200.0];
        let qs = [0.55e-11, 0.82e-11, 0.94e-11, 1.00e-11];
        let diag = analyze_gate_scan(&gates, &qs).unwrap();
        assert!(diag.meets_90pct_readme_claim);
        assert!((diag.charge_fraction_at_120ns - 0.94).abs() < 1e-9);
        assert!(diag.afterpulse_status.contains(NOT_MEASURED));

        // Degenerate / invalid inputs return Err cleanly (never panic).
        assert!(fit_hamburg_finger(&input, &[], &[], None, 50.0).is_err());
        assert!(fit_hamburg_finger(&input, &[0.0; 25], &[1.0; 25], None, 50.0).is_err());
        assert!(fit_hamburg_finger(
            &input,
            &(0..30).map(|i| i as f64).collect::<Vec<_>>(),
            &[0.0; 30],
            None,
            50.0
        )
        .is_err());
        assert!(fit_hamburg_finger(
            &input,
            &(0..30).map(|i| i as f64).collect::<Vec<_>>(),
            &[10.0; 30],
            None,
            50.0
        )
        .is_err());
        assert!(fit_hamburg_finger(
            &input,
            &(0..30).map(|i| i as f64).collect::<Vec<_>>(),
            &[10.0; 30],
            Some(-1.0),
            50.0
        )
        .is_err());
        assert!(fit_hamburg_finger(
            &input,
            &(0..30).map(|i| i as f64).collect::<Vec<_>>(),
            &[10.0; 30],
            None,
            0.0
        )
        .is_err());
        assert!(fit_gain_overvoltage(&input, &[3.0, 4.0], &[1.0, 2.0], &[0.1, 0.1]).is_err());
        assert!(
            fit_gain_overvoltage(&input, &[3.0, 4.0, 5.0], &[5.0, 4.0, 3.0], &[0.1; 3]).is_err()
        );
        assert!(fit_dark_current_temperature(
            &input,
            &[293.15; 3],
            &[0.0; 3],
            &[1e-11; 3],
            293.15,
            None
        )
        .is_err());
        assert!(dcr_proxy_from_dark_current(0.0, 1e-11, 4e5, 1e3, 0.1, 0.01).is_err());
        assert!(dcr_proxy_from_dark_current(1e-8, 1e-11, 4e5, 1e3, 0.99, 0.01).is_err());
        assert!(estimate_dcr_from_baseline_tagger(0, 50_000, 150.0).is_err());
        assert!(estimate_dcr_from_baseline_tagger(50_000, 50_000, 150.0).is_err());
        assert!(estimate_dcr_from_baseline_tagger(10, 0, 150.0).is_err());
        assert!(analyze_gate_scan(&[120.0], &[1e-11]).is_err());
        assert!(analyze_gate_scan(&[60.0, 120.0], &[0.0, 0.0]).is_err());
        assert!(audit_hamburg_schema_json("not json").is_err());
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn end_to_end_derived_directory_pipeline_matches_extract_py_schema() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();
        let tmp = std::env::temp_dir().join(format!("df_calib_hamburg_c4_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. corner_finger_120ns.csv (matching extract.py header exactly).
        let (cx, cc) = synthetic_finger_hist(7, 50_000, 2.0, 0.15, 0.2, 6.5, 0.5, 0.4, 300);
        let mut cf_csv = String::from("area_mv_ns,area_vs,counts\n");
        for (&x, &c) in cx.iter().zip(&cc) {
            cf_csv.push_str(&format!("{x:.9},{:.9e},{c:.0}\n", x * 1e-12));
        }
        std::fs::write(tmp.join("corner_finger_120ns.csv"), cf_csv).unwrap();

        // 2. matrix_finger_120ns.csv (+20 C across 5 overvoltages).
        let mut mf_csv = String::from(
            "temperature_set_c,temperature_meas_c,overvoltage_v,bias_meas_v,angle_deg,area_mv_ns,area_vs,counts\n",
        );
        for (idx, vov) in [3.0_f64, 3.5, 4.0, 4.5, 5.0].iter().enumerate() {
            let g_true = 1.3 * vov;
            let (mx, mc) = synthetic_finger_hist(
                100 + idx as u64,
                20_000,
                1.8,
                0.10 + 0.01 * vov,
                0.15,
                g_true,
                0.45,
                0.06 * g_true,
                250,
            );
            for (&x, &c) in mx.iter().zip(&mc) {
                mf_csv.push_str(&format!(
                    "20,20.4,{vov:.1},{:.3},260,{x:.9},{:.9e},{c:.0}\n",
                    -(27.45 + vov),
                    x * 1e-12
                ));
            }
        }
        std::fs::write(tmp.join("matrix_finger_120ns.csv"), mf_csv).unwrap();

        // 3. matrix_conditions.csv (corner row + 5 temps x 1 overvoltage matrix rows).
        let mut mc_csv = String::from(
            "source,source_code,temperature_set_c,temperature_meas_c,temperature_meas_k,overvoltage_v,bias_meas_v,v_bd_inferred_v,i_dark_intercept_a,i_dark_intercept_err_a,i_dark_min_angle_a,i_sat_max_a,charge_120ns_low_mean_vs,charge_120ns_low_std_vs,charge_120ns_high_mean_vs,tagger_nonzero_frac_low,tagger_nonzero_frac_5dim,n_events_per_angle,gate_ns,baseline_length_ns,low_angle_deg,n_linear_pts\n",
        );
        mc_csv.push_str(
            "corner,0,20,20.4,293.55,5.0,-32.45,27.45,4.6e-8,2e-10,4.65e-8,7.5e-7,1.5e-11,5e-12,2.2e-9,0.03,0.03,50000,120,150,260,65\n",
        );
        for t_c in [20.0_f64, 15.0, 10.0, 5.0, 0.0] {
            let t_k = t_c + 273.15;
            let vbd = 27.45 + 0.022 * (t_c - 20.0);
            let idark = 4.5e-8 * ((t_c - 20.0) / 6.0_f64).exp2();
            mc_csv.push_str(&format!(
                "matrix,1,{t_c:.1},{t_c:.1},{t_k:.2},5.0,{:.4},{vbd:.4},{idark:.6e},{:.6e},{idark:.6e},6.5e-7,1.5e-11,5e-12,2.1e-9,0.0,0.0,10000,120,150,260,33\n",
                -(vbd + 5.0),
                0.02 * idark
            ));
        }
        std::fs::write(tmp.join("matrix_conditions.csv"), mc_csv).unwrap();

        // 4. corner_gate_scan.csv.
        let gs_csv = "\
gate_idx,gate_ns,low_mean_vs,low_std_vs,mid_mean_vs,mid_std_vs,high_mean_vs,high_std_vs,led_mean_vs,led_std_vs
0,20,0.6e-11,1e-12,5e-11,2e-12,1.2e-9,1e-11,2.0e-11,1e-12
1,60,0.85e-11,1e-12,7e-11,2e-12,1.8e-9,1e-11,3.5e-11,1e-12
2,120,0.95e-11,1e-12,9e-11,2e-12,2.1e-9,1e-11,4.3e-11,1e-12
3,200,1.00e-11,1e-12,9.5e-11,2e-12,2.2e-9,1e-11,4.5e-11,1e-12
";
        std::fs::write(tmp.join("corner_gate_scan.csv"), gs_csv).unwrap();

        let rep = analyze_hamburg_derived_dir(&input, &tmp).unwrap();
        assert!(!rep.holdout_2_touched);
        assert!(rep.corner_finger.passed_chi2_criterion);
        assert!((rep.corner_finger.gain_mv_ns.value - 6.5).abs() < 0.08);
        assert!((rep.corner_finger.gp_lambda.value - 0.15).abs() < 0.02);

        let gov = rep.matrix_20c_gain_overvoltage.as_ref().unwrap();
        assert!(gov.passed_linearity);
        assert!((gov.slope_mv_ns_per_v.value - 1.3).abs() < 0.05);

        let vbd = rep.breakdown_voltage_temp.as_ref().unwrap();
        assert!((vbd.params["breakdown_temp_coeff_mv_per_k"].value - 22.0).abs() < 0.1);
        assert_eq!(rep.breakdown_slope_within_ref, Some(true));

        let dcr_t = &rep.dark_current_temp_fits["vov_5.0v_full"];
        assert!(dcr_t.passed_chi2_criterion);
        assert!((dcr_t.dcr_doubling_temperature_k.value - 6.0).abs() < 0.05);

        let tag_dcr = rep.baseline_tagger_dcr_20c_5v_kcps.unwrap();
        assert!((tag_dcr.value - (-(0.97_f64).ln() / 150e-9 * 1e-3)).abs() < 1e-3);

        assert!(rep.gate_scan.as_ref().unwrap().meets_90pct_readme_claim);
        assert!(rep.direct_interarrival_dcr.contains(NOT_MEASURED));
        assert!(rep.afterpulse_prob.contains(NOT_MEASURED));
        assert!(rep.afterpulse_tau_ns.contains(NOT_MEASURED));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn real_hamburg_derived_matrix_conditions_vbd_idark_and_zero_tagger() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();
        let mc_path = repo().join("calibration/derived/uhh_sipm_single_step/matrix_conditions.csv");
        let txt = std::fs::read_to_string(&mc_path).unwrap();
        let mc = csv_table(&txt, "matrix_conditions.csv").unwrap();

        let src = mc.column("source_code").unwrap();
        let t_set = mc.column("temperature_set_c").unwrap();
        let t_k = mc.column("temperature_meas_k").unwrap();
        let v_ov = mc.column("overvoltage_v").unwrap();
        let v_bd = mc.column("v_bd_inferred_v").unwrap();
        let i_d = mc.column("i_dark_intercept_a").unwrap();
        let i_e = mc.column("i_dark_intercept_err_a").unwrap();
        let tag_low = mc.column("tagger_nonzero_frac_low").unwrap();
        let tag_5 = mc.column("tagger_nonzero_frac_5dim").unwrap();
        assert_eq!(src.len(), 46, "1 corner + 45 matrix conditions");

        // Baseline tagger is identically 0 across all 46 conditions -> direct tagger DCR is ÖLÇÜLMEDİ.
        assert!(tag_low.iter().all(|&v| v == 0.0));
        assert!(tag_5.iter().all(|&v| v == 0.0));
        assert!(estimate_dcr_from_baseline_tagger(0, 50_000, 150.0).is_err());

        // Breakdown voltage V_bd(T) across the 9 matrix temperature setpoints.
        let mut by_t: BTreeMap<i64, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
        let (mut ts3, mut id3, mut ie3) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..src.len() {
            if src[i] != 1.0 {
                continue;
            }
            let key = t_set[i].round() as i64;
            let e = by_t.entry(key).or_default();
            e.0.push(t_k[i]);
            e.1.push(v_bd[i]);
            if (v_ov[i] - 3.0).abs() < 1e-6 {
                ts3.push(t_k[i]);
                id3.push(i_d[i]);
                ie3.push(i_e[i]);
            }
        }
        assert_eq!(by_t.len(), 9);
        assert_eq!(ts3.len(), 9);

        let mut vt_k = Vec::with_capacity(9);
        let mut vv_bd = Vec::with_capacity(9);
        for (tks, vbds) in by_t.into_values() {
            vt_k.push(tks.iter().sum::<f64>() / tks.len() as f64);
            vv_bd.push(vbds.iter().sum::<f64>() / vbds.len() as f64);
        }
        let vfit = fit_breakdown_temperature(&input, &vt_k, &vv_bd, 293.15, 0.01).unwrap();
        let vbd_20c = vfit.params["breakdown_v"].value;
        let slope = vfit.params["breakdown_temp_coeff_mv_per_k"].value;
        assert!((vbd_20c - 27.58).abs() < 0.05, "V_bd(20C) = {vbd_20c:.4} V");
        assert!((slope - 17.0).abs() < 0.5, "dV_bd/dT = {slope:.3} mV/K");
        // Pre-registered 22 +/- 3 mV/K criterion is never relaxed: sample KetekPM1125S1W1 bias
        // tracking runs at ~17.0 mV/K, outside [19, 25] mV/K.
        assert!(
            (slope - C4_VBD_SLOPE_REF_MV_PER_K).abs() > C4_VBD_SLOPE_TOL_MV_PER_K,
            "slope = {slope:.3} mV/K"
        );

        // Indirect DC dark-current temperature scaling at V_ov = 3.0 V.
        let f_th =
            fit_dark_current_temperature(&input, &ts3, &id3, &ie3, 293.15, Some(0.0)).unwrap();
        assert_eq!(f_th.points_used, 5);
        assert!(f_th.converged);
        assert!(
            (4.0..=6.5).contains(&f_th.dcr_doubling_temperature_k.value),
            "T2 = {:.3} K",
            f_th.dcr_doubling_temperature_k.value
        );
        assert!(
            (12.5..=16.0).contains(&f_th.i_dark_at_t_ref_na.value),
            "I_dark(20C,3V) = {:.3} nA",
            f_th.i_dark_at_t_ref_na.value
        );
        // Criterion (chi2/ndf <= 3.0) is never relaxed.
        assert!(!f_th.passed_chi2_criterion, "chi2/ndf = {}", f_th.chi2_ndf);
        assert!(f_th.notes.iter().any(|n| n.contains(NOT_MEASURED)));

        let f_full = fit_dark_current_temperature(&input, &ts3, &id3, &ie3, 293.15, None).unwrap();
        assert_eq!(f_full.points_used, 9);
        assert!(!f_full.passed_chi2_criterion);
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn estimate_finger_seed_ignores_left_tail_poisson_spike() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();
        let (x_base, c_base) =
            synthetic_finger_hist(77, 10_000, 2.2, 0.12, 0.18, 5.75, 0.90, 0.65, 250);
        let dx = x_base[1] - x_base[0];
        // Extend left tail by 20 bins (~5 mV*ns) and inject an isolated 7-count Poisson spike
        // ~1 gain spacing left of pedestal, reproducing the matrix_finger_120ns.csv (+20 C, 5 V) edge.
        let x: Vec<f64> = (0..20)
            .map(|i| x_base[0] - (20 - i) as f64 * dx)
            .chain(x_base.iter().copied())
            .collect();
        let mut c: Vec<f64> = vec![0.0; 20].into_iter().chain(c_base).collect();
        c[8] = 1.0;
        c[9] = 2.0;
        c[10] = 7.0;
        c[11] = 2.0;
        c[12] = 1.0;

        let fit = fit_hamburg_finger(&input, &x, &c, Some(5.74), 50.0).unwrap();
        assert!(fit.converged);
        assert!(
            (fit.pedestal_mv_ns.value - 0.18).abs() < 0.25,
            "pedestal hijacked by left-tail spike: {:.3} mV*ns",
            fit.pedestal_mv_ns.value
        );
        assert!(
            (fit.gain_mv_ns.value - 5.75).abs() < 0.15,
            "gain = {:.3} mV*ns",
            fit.gain_mv_ns.value
        );
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn real_hamburg_derived_full_c4_pipeline_and_60ns_crosscheck() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();
        let derived = repo().join("calibration/derived/uhh_sipm_single_step");
        let rep = analyze_hamburg_derived_dir(&input, &derived).unwrap();

        assert!(!rep.holdout_2_touched);
        assert_eq!(rep.dataset_id, HAMBURG_DATASET_ID);

        // 1. Corner 120 ns finger spectrum (+20.49 C, V_ov = 5.0 V, angle 260 deg, 50k events).
        let cf = &rep.corner_finger;
        assert!(cf.converged, "corner 120 ns finger did not converge");
        assert!(cf.chi2_ndf.is_finite() && cf.chi2_ndf > 0.0);
        assert_eq!(
            cf.passed_chi2_criterion,
            cf.chi2_ndf <= C4_FINGER_CHI2_NDF_MAX
        );
        assert!(
            (5.3..=6.2).contains(&cf.gain_mv_ns.value),
            "corner 120 ns gain = {:.4} mV*ns",
            cf.gain_mv_ns.value
        );
        assert!(
            cf.gain_mv_ns.error.is_finite()
                && cf.gain_mv_ns.error > 0.0
                && cf.gain_mv_ns.error < 0.15,
            "corner 120 ns gain_err = {:.4}",
            cf.gain_mv_ns.error
        );
        assert!(
            (6.6e5..=7.8e5).contains(&cf.gain_50ohm_unamplified.value),
            "corner 120 ns gain_50ohm = {:.0}",
            cf.gain_50ohm_unamplified.value
        );
        assert!(
            (-0.6..=0.8).contains(&cf.pedestal_mv_ns.value),
            "corner 120 ns pedestal = {:.4}",
            cf.pedestal_mv_ns.value
        );
        assert!(
            (0.05..=0.25).contains(&cf.gp_lambda.value),
            "corner 120 ns gp_lambda = {:.4}",
            cf.gp_lambda.value
        );
        assert!(
            (0.05..=0.22).contains(&cf.crosstalk_prob.value),
            "corner 120 ns crosstalk_prob = {:.4}",
            cf.crosstalk_prob.value
        );
        assert!(
            (1.9..=2.7).contains(&cf.mean_primary_pe.value),
            "corner 120 ns mu = {:.4}",
            cf.mean_primary_pe.value
        );
        assert!(
            (0.05..=0.25).contains(&cf.gain_spread_sigma.value),
            "corner 120 ns gain_spread_sigma = {:.4}",
            cf.gain_spread_sigma.value
        );

        // 2. Corner 60 ns cross-check finger spectrum (sharper valleys; ~81.5% gate capture).
        let cf60 = rep
            .corner_finger_60ns
            .as_ref()
            .expect("corner_finger_60ns.csv should be fitted");
        assert!(cf60.converged, "corner 60 ns finger did not converge");
        assert!(
            (4.4..=5.1).contains(&cf60.gain_mv_ns.value),
            "corner 60 ns gain = {:.4} mV*ns",
            cf60.gain_mv_ns.value
        );
        let ratio_60_120 = cf60.gain_mv_ns.value / cf.gain_mv_ns.value;
        assert!(
            (0.78..=0.88).contains(&ratio_60_120),
            "G_60 / G_120 = {ratio_60_120:.4}"
        );
        assert!(
            (0.04..=0.25).contains(&cf60.gp_lambda.value),
            "corner 60 ns gp_lambda = {:.4}",
            cf60.gp_lambda.value
        );

        // 3. Matrix +20 C gain-vs-overvoltage linearity (120 ns primary and 60 ns cross-check).
        let gov = rep
            .matrix_20c_gain_overvoltage
            .as_ref()
            .expect("matrix_finger_120ns.csv should yield G(V_ov)");
        assert_eq!(gov.points_used, 4);
        assert!(gov.converged);
        assert!(
            gov.passed_linearity,
            "120 ns G(V_ov) linearity failed: max_rel_resid={:.4}, V0={:.4} V",
            gov.max_abs_rel_resid, gov.v_ov_zero_intercept_v.value
        );
        assert!(
            (1.05..=1.25).contains(&gov.slope_mv_ns_per_v.value),
            "120 ns dG/dV_ov = {:.4} mV*ns/V",
            gov.slope_mv_ns_per_v.value
        );
        assert!(
            (3.1..=3.8).contains(&gov.gain_at_3v_mv_ns),
            "120 ns G(3V) = {:.4} mV*ns",
            gov.gain_at_3v_mv_ns
        );
        assert!(
            (5.4..=6.1).contains(&gov.gain_at_5v_mv_ns),
            "120 ns G(5V) = {:.4} mV*ns",
            gov.gain_at_5v_mv_ns
        );
        assert!(gov.max_abs_rel_resid <= C4_GAIN_LINEARITY_REL_MAX);
        assert!(gov.v_ov_zero_intercept_v.value.abs() <= C4_GAIN_INTERCEPT_MAX_V);

        let gov60 = rep
            .matrix_20c_60ns_gain_overvoltage
            .as_ref()
            .expect("matrix_20c_finger_60ns.csv should yield 60 ns G(V_ov)");
        assert_eq!(gov60.points_used, 5);
        assert!(gov60.converged);
        assert!(
            gov60.passed_linearity,
            "60 ns G(V_ov) linearity failed: max_rel_resid={:.4}, V0={:.4} V",
            gov60.max_abs_rel_resid, gov60.v_ov_zero_intercept_v.value
        );
        assert!(
            (0.85..=1.05).contains(&gov60.slope_mv_ns_per_v.value),
            "60 ns dG/dV_ov = {:.4} mV*ns/V",
            gov60.slope_mv_ns_per_v.value
        );

        // 4. Breakdown voltage V_bd(T) and indirect DC dark current I_dark(T).
        let vbd = rep
            .breakdown_voltage_temp
            .as_ref()
            .expect("matrix_conditions.csv should yield V_bd(T)");
        assert!(
            (27.57..=27.59).contains(&vbd.params["breakdown_v"].value),
            "V_bd(20C) = {:.4} V",
            vbd.params["breakdown_v"].value
        );
        assert!(
            (16.95..=17.10).contains(&vbd.params["breakdown_temp_coeff_mv_per_k"].value),
            "dV_bd/dT = {:.3} mV/K",
            vbd.params["breakdown_temp_coeff_mv_per_k"].value
        );
        // Pre-registered 22 +/- 3 mV/K criterion is never relaxed.
        assert_eq!(rep.breakdown_slope_within_ref, Some(false));

        assert_eq!(rep.dark_current_temp_fits.len(), 10);
        let dcr3_th = &rep.dark_current_temp_fits["vov_3.0v_ge_0c"];
        assert_eq!(dcr3_th.points_used, 5);
        assert!((4.70..=4.90).contains(&dcr3_th.dcr_doubling_temperature_k.value));
        assert!((13.8..=14.5).contains(&dcr3_th.i_dark_at_t_ref_na.value));
        assert!(!dcr3_th.passed_chi2_criterion);
        assert!(dcr3_th.chi2_ndf > 30.0);

        // 5. Gate scan (120 ns / 200 ns = 96.43% >= 90%).
        let gs = rep
            .gate_scan
            .as_ref()
            .expect("corner_gate_scan.csv should yield gate scan diagnostic");
        assert_eq!(gs.gates_evaluated, 20);
        assert!(
            (0.963..=0.966).contains(&gs.charge_fraction_at_120ns),
            "charge_fraction_at_120ns = {:.5}",
            gs.charge_fraction_at_120ns
        );
        assert!(gs.meets_90pct_readme_claim);
        assert!(gs.afterpulse_status.contains(NOT_MEASURED));

        // 6. Unmeasured observables remain explicitly ÖLÇÜLMEDİ.
        assert!(rep.baseline_tagger_dcr_20c_5v_kcps.is_none());
        assert!(rep.direct_interarrival_dcr.contains(NOT_MEASURED));
        assert!(rep.afterpulse_prob.contains(NOT_MEASURED));
        assert!(rep.afterpulse_tau_ns.contains(NOT_MEASURED));
        if std::env::var_os("DF_PRINT_C4").is_some() {
            println!(
                "C4_EXACT_JSON={}",
                serde_json::to_string_pretty(&rep).unwrap()
            );
        }
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn real_hamburg_derived_lowlight_angles_gain_and_crosstalk_invariance() {
        let ds = hamburg_dataset();
        let input = FitInput::admit(&ds).unwrap();
        let path = repo()
            .join("calibration/derived/uhh_sipm_single_step/corner_finger_lowlight_angles.csv");
        let txt = std::fs::read_to_string(&path).unwrap();
        let tbl = csv_table(&txt, "corner_finger_lowlight_angles.csv").unwrap();

        let ang_col = tbl.column("angle_deg").unwrap();
        let tr_col = tbl.column("transmission").unwrap();
        let x_col = tbl.column("area_mv_ns").unwrap();
        let c_col = tbl.column("counts").unwrap();

        // Group by angle and order by increasing filter transmission (260 -> 240 deg).
        let mut by_ang: BTreeMap<i64, (f64, Vec<f64>, Vec<f64>)> = BTreeMap::new();
        for i in 0..ang_col.len() {
            let key = ang_col[i].round() as i64;
            let entry = by_ang
                .entry(key)
                .or_insert_with(|| (tr_col[i], Vec::new(), Vec::new()));
            entry.1.push(x_col[i]);
            entry.2.push(c_col[i]);
        }
        assert_eq!(by_ang.len(), 6);
        let mut series: Vec<(i64, f64, Vec<f64>, Vec<f64>)> = by_ang
            .into_iter()
            .map(|(a, (tr, xs, cs))| (a, tr, xs, cs))
            .collect();
        series.sort_by(|a, b| a.1.total_cmp(&b.1));

        let mut gains = Vec::with_capacity(6);
        let mut mus = Vec::with_capacity(6);
        for (ang, _tr, xs, cs) in series {
            let fit = fit_hamburg_finger(&input, &xs, &cs, Some(5.74), 50.0).unwrap();
            assert!(fit.converged, "angle {ang} deg did not converge");
            assert!(
                (5.3..=6.2).contains(&fit.gain_mv_ns.value),
                "angle {ang} deg gain = {:.4} mV*ns",
                fit.gain_mv_ns.value
            );
            assert!(
                (0.05..=0.25).contains(&fit.gp_lambda.value),
                "angle {ang} deg gp_lambda = {:.4}",
                fit.gp_lambda.value
            );
            gains.push(fit.gain_mv_ns.value);
            mus.push(fit.mean_primary_pe.value);
        }
        // Mean primary p.e. increases monotonically with filter transmission, while single-cell
        // gain remains invariant (< 5% peak-to-peak spread across the 1.72x illumination sweep).
        assert!(
            mus.windows(2).all(|w| w[1] > w[0]),
            "mu not strictly increasing with transmission: {mus:?}"
        );
        let g_min = gains.iter().copied().fold(f64::INFINITY, f64::min);
        let g_max = gains.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let g_mean = gains.iter().sum::<f64>() / gains.len() as f64;
        assert!(
            (g_max - g_min) / g_mean < 0.05,
            "gain spread across low-light angles too large: {gains:?}"
        );
    }
}
