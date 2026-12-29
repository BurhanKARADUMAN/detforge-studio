//! Cramér-Rao lower bound on the time resolution of the LOD-0 timing model, from the same
//! inputs (`TimingParams`, `OpticalTransit`, photoelectron counts).
//!
//! Model: each of N photoelectrons arrives i.i.d. with density g(t - t0), the sum of
//! Exp(scint_decay) + Exp(scint_rise) + N(0, transit_sigma) + optical transit. Every time stamp
//! of the simulator is shift-equivariant in t0, so its variance obeys the bound of an
//! equivariant estimator. Electronics noise, finite threshold and finite bandwidth only add to it.
//!
//! * Regular case (transit_sigma > 0, g smooth): Fisher information per photoelectron
//!   I = ∫ g'(t)² / g(t) dt, computed numerically; var(t0) >= 1 / (N I).
//!   Source: Seifert, van Dam, Schaart, "The lower bound on the timing resolution of
//!   scintillation detectors", Phys. Med. Biol. 57 (2012) 1797-1814,
//!   DOI 10.1088/0031-9155/57/7/1797 (Fisher-information form of the bound for photon arrival
//!   densities). Source and DOI verified (DZ.6).
//! * Pure exponential onset (no rise, no jitter, instantaneous optics): g has a jump at 0, so
//!   the regular Fisher integral does not exist. The sample minimum is the sufficient statistic
//!   of the location: it is Exp(τ/N) shifted by t0, so the unbiased estimator min - τ/N has
//!   variance (τ/N)², the minimum for unbiased estimators (Lehmann-Scheffé). The simulation
//!   reproduces τ/N for the first photoelectron.
//! * Otherwise (rise > 0 or optical transit without jitter): g ~ t near onset, the regular
//!   Fisher integral diverges logarithmically; only the trivial bound 0 is returned.
//! * Long transit tails (TM.8): when the uniform grid would be too large (long scintillation
//!   decay together with a long optical-transit histogram) the Fisher integral is evaluated by an
//!   adaptive Gauss-Legendre rule on the analytic Gaussian-smoothed density (exponentially
//!   modified Gaussian terms), with an exact closed-form exponential tail beyond the last
//!   optical bin: nothing is truncated and the method never falls back to "trivial" because of
//!   the grid size. Method label "adaptive_fisher".

use crate::timing::{cdf_decay_rise, validate_mix, OpticalTransit, TimingParams};
use serde::{Deserialize, Serialize};

pub const CRLB_DOI: &str = "10.1088/0031-9155/57/7/1797";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingBound {
    /// "exponential_closed_form", "numeric_fisher", "adaptive_fisher" or "trivial".
    pub method: String,
    /// Fisher information per photoelectron [1/ns²] (numeric method only).
    pub fisher_per_pe_ns2: Option<f64>,
    /// Lower bound of σ of the time stamp [ps].
    pub sigma_ps: f64,
    /// Lower bound of the CTR, √2 · 2.3548 σ [ps] (same convention as `TimeSpread`).
    pub ctr_fwhm_ps: f64,
    pub doi: String,
}

/// Input check shared by the closed-form and the numeric branch: decay finite and > 0,
/// rise and transit sigma finite and >= 0 (a negative value is an error, never clamped).
fn validate_params(p: &TimingParams) -> Result<(), String> {
    if !(p.scint_decay_ns.is_finite() && p.scint_decay_ns > 0.0) {
        return Err(format!(
            "scint_decay_ns must be finite and > 0, got {}",
            p.scint_decay_ns
        ));
    }
    if !(p.scint_rise_ns.is_finite() && p.scint_rise_ns >= 0.0) {
        return Err(format!(
            "scint_rise_ns must be finite and >= 0, got {}",
            p.scint_rise_ns
        ));
    }
    if !(p.transit_sigma_ns.is_finite() && p.transit_sigma_ns >= 0.0) {
        return Err(format!(
            "transit_sigma_ns must be finite and >= 0, got {}",
            p.transit_sigma_ns
        ));
    }
    Ok(())
}

/// Fisher information per photoelectron [1/ns²] of the arrival density, numerically.
/// `Ok(None)` if the density is not smooth (transit_sigma == 0); a grid that would be too large
/// is handled by the adaptive integrator;
/// `Err` for invalid parameters, a zero/non-finite grid step or a grid size that overflows usize.
pub fn fisher_per_pe(p: &TimingParams, optical: &OpticalTransit) -> Result<Option<f64>, String> {
    fisher_per_pe_mix(p, optical, &[(p.scint_rise_ns, 1.0)], 0.0)
}

/// Generalisation of [`fisher_per_pe`] (post-hoc TM.5): the scintillation rise is a weighted sum
/// of exponentials, `rise = [(τ_k, w_k)]` (a mixture of densities, Σ w_k = 1; `p.scint_rise_ns` is
/// ignored), and a fraction `prompt_frac` of the photoelectrons is prompt (zero scintillation
/// delay, smoothed by `transit_sigma` only). With `rise = [(p.scint_rise_ns, 1.0)]` and
/// `prompt_frac = 0` this is exactly [`fisher_per_pe`]. The Fisher information of a mixture is
/// computed from the mixture density, not as a mean of the component informations.
pub fn fisher_per_pe_mix(
    p: &TimingParams,
    optical: &OpticalTransit,
    rise: &[(f64, f64)],
    prompt_frac: f64,
) -> Result<Option<f64>, String> {
    Ok(fisher_mix_impl(p, optical, rise, prompt_frac, false)?.map(|x| x.0))
}

/// [`fisher_per_pe_mix`] evaluated with the adaptive integrator only (see the module doc);
/// `Ok(None)` only when the density is not smooth (transit_sigma == 0).
pub fn fisher_per_pe_adaptive(
    p: &TimingParams,
    optical: &OpticalTransit,
    rise: &[(f64, f64)],
    prompt_frac: f64,
) -> Result<Option<f64>, String> {
    Ok(fisher_mix_impl(p, optical, rise, prompt_frac, true)?.map(|x| x.0))
}

/// Fisher information and the name of the method that produced it.
fn fisher_mix_impl(
    p: &TimingParams,
    optical: &OpticalTransit,
    rise: &[(f64, f64)],
    prompt_frac: f64,
    force_adaptive: bool,
) -> Result<Option<(f64, &'static str)>, String> {
    validate_params(p)?;
    validate_mix(rise, prompt_frac)?;
    let s = p.transit_sigma_ns;
    if s == 0.0 {
        return Ok(None);
    }
    let adaptive = || -> Result<Option<(f64, &'static str)>, String> {
        Ok(fisher_adaptive(p, optical, rise, prompt_frac)?.map(|i| (i, "adaptive_fisher")))
    };
    if force_adaptive {
        return adaptive();
    }
    let td = p.scint_decay_ns;
    let tr_max = rise.iter().fold(0.0_f64, |a, r| a.max(r.0));
    let dx = s / 20.0;
    if !(dx.is_finite() && dx > 0.0) {
        return Err(format!("grid step dx = {dx} ns is not finite and > 0"));
    }
    let tail = 40.0 * (td + tr_max) + optical.max_ns();
    let cells = (tail / dx).ceil();
    if !cells.is_finite() || cells >= (usize::MAX / 4) as f64 {
        return Err(format!("grid size {cells} cells overflows usize"));
    }
    let n = cells as usize + 1;
    let km = (7.0 * s / dx).ceil() as usize; // kernel half width
                                             // LYSO (τ_d ≈ 40 ns) with SiPM SPTR σ ≈ 30 ps needs ≈ 1.2 M cells
    if n > 4_000_000 {
        return adaptive();
    }
    // base density on cells [i dx, (i+1) dx): exp(decay) ⊛ exp(rise), cell probability / dx
    let cdf = |t: f64| -> f64 {
        rise.iter()
            .map(|&(tr, w)| w * cdf_decay_rise(t, td, tr))
            .sum()
    };
    let mut base: Vec<f64> = (0..n)
        .map(|i| (cdf((i + 1) as f64 * dx) - cdf(i as f64 * dx)) / dx)
        .collect();
    if prompt_frac > 0.0 {
        for b in base.iter_mut() {
            *b *= 1.0 - prompt_frac;
        }
        base[0] += prompt_frac / dx; // prompt photons: all mass in the first cell
    }
    // optical transit: probability per grid cell from the piecewise-linear cdf
    if !optical.is_instant() {
        let (cen, ocdf, w) = optical.bins();
        let lo0 = cen[0] - 0.5 * w;
        let ocdf_at = |t: f64| -> f64 {
            let u = (t - lo0) / w;
            if u <= 0.0 {
                return 0.0;
            }
            let k = u.floor() as usize;
            if k >= ocdf.len() {
                return 1.0;
            }
            let prev = if k == 0 { 0.0 } else { ocdf[k - 1] };
            prev + (ocdf[k] - prev) * (u - k as f64)
        };
        let nk_f = ((optical.max_ns() - lo0) / dx).ceil();
        if !nk_f.is_finite() || nk_f >= (usize::MAX / 4) as f64 {
            return Err(format!("optical kernel size {nk_f} cells overflows usize"));
        }
        let nk = nk_f as usize + 1;
        if (n as u64).saturating_mul(nk as u64) > 400_000_000 {
            return adaptive();
        }
        // the simulator clamps transit times at 0 (`.max(0.0)`): same here
        let kern: Vec<(usize, f64)> = (0..nk)
            .map(|j| {
                let a = lo0 + j as f64 * dx;
                (
                    (a / dx).round().max(0.0) as usize,
                    ocdf_at(a + dx) - ocdf_at(a),
                )
            })
            .filter(|k| k.1 > 0.0)
            .collect();
        let mut out = vec![0.0; n];
        for (i, &b) in base.iter().enumerate() {
            if b == 0.0 {
                continue;
            }
            for &(o, w) in &kern {
                if i + o < n {
                    out[i + o] += b * w;
                }
            }
        }
        base = out;
    }
    // smooth with the Gaussian and with its derivative (exact derivative of the smoothed density)
    let m = 2 * km + 1;
    let mut gk = vec![0.0; m];
    let mut dk = vec![0.0; m];
    for j in 0..m {
        let x = (j as f64 - km as f64) * dx;
        let g = (-0.5 * (x / s).powi(2)).exp() / (s * (2.0 * std::f64::consts::PI).sqrt());
        gk[j] = g * dx;
        dk[j] = -x / (s * s) * g * dx;
    }
    let mut fisher = 0.0;
    for t in 0..(n + 2 * km) {
        // output point t sits at base index t - km; g(x_t) = Σ_i base[i] k(x_t - x_i)
        let (mut g, mut dg) = (0.0, 0.0);
        for j in 0..m {
            let i = t as i64 - 2 * km as i64 + j as i64;
            if i >= 0 && (i as usize) < n {
                g += base[i as usize] * gk[m - 1 - j];
                dg += base[i as usize] * dk[m - 1 - j];
            }
        }
        if g > 1e-300 {
            fisher += dg * dg / g * dx;
        }
    }
    Ok((fisher > 0.0 && fisher.is_finite()).then_some((fisher, "numeric_fisher")))
}

/// Lower bound for a time stamp built from `n_pe[k]` photoelectrons in event k (events with
/// 0 photoelectrons are skipped). The pooled variance of a mixture of events is at least the
/// mean of the per-event bounds.
pub fn time_resolution_bound(
    p: &TimingParams,
    optical: &OpticalTransit,
    n_pe: &[u64],
) -> Result<TimingBound, String> {
    time_resolution_bound_mix(p, optical, n_pe, &[(p.scint_rise_ns, 1.0)], 0.0)
}

/// [`time_resolution_bound`] with a multi-exponential rise and a prompt fraction (see
/// [`fisher_per_pe_mix`]). `n_pe` is the total photoelectron count including the prompt ones.
pub fn time_resolution_bound_mix(
    p: &TimingParams,
    optical: &OpticalTransit,
    n_pe: &[u64],
    rise: &[(f64, f64)],
    prompt_frac: f64,
) -> Result<TimingBound, String> {
    validate_params(p)?;
    validate_mix(rise, prompt_frac)?;
    let ns: Vec<f64> = n_pe.iter().filter(|&&n| n > 0).map(|&n| n as f64).collect();
    let mk = |method: &str, fisher: Option<f64>, var_ns2: f64| {
        let sigma_ps = var_ns2.sqrt() * 1e3;
        TimingBound {
            method: method.into(),
            fisher_per_pe_ns2: fisher,
            sigma_ps,
            ctr_fwhm_ps: std::f64::consts::SQRT_2 * 2.3548 * sigma_ps,
            doi: CRLB_DOI.into(),
        }
    };
    if ns.is_empty() {
        return Ok(mk("trivial", None, 0.0));
    }
    let mean = |f: &dyn Fn(f64) -> f64| ns.iter().map(|&n| f(n)).sum::<f64>() / ns.len() as f64;
    if p.transit_sigma_ns == 0.0
        && prompt_frac == 0.0
        && rise.iter().all(|r| r.0 == 0.0 || r.1 == 0.0)
        && optical.is_instant()
    {
        let tau = p.scint_decay_ns;
        return Ok(mk(
            "exponential_closed_form",
            None,
            mean(&|n| (tau / n).powi(2)),
        ));
    }
    Ok(
        match fisher_mix_impl(p, optical, rise, prompt_frac, false)? {
            Some((i, method)) => mk(method, Some(i), mean(&|n| 1.0 / (n * i))),
            None => mk("trivial", None, 0.0),
        },
    )
}

// ---------------------------------------------------------------------------------------------
// Adaptive evaluation (TM.8)
// ---------------------------------------------------------------------------------------------

/// erfcx(y) = exp(y²) erfc(y) for y >= 0: positive-term erf series below 2.5, continued fraction above.
fn erfcx_pos(y: f64) -> f64 {
    if y < 2.5 {
        // erf(y) = 2/√π e^{-y²} Σ_n 2^n y^{2n+1} / (2n+1)!!   (all terms positive)
        let (mut term, mut sum, mut n) = (y, y, 0.0_f64);
        while term > 1e-18 * sum && n < 500.0 {
            n += 1.0;
            term *= 2.0 * y * y / (2.0 * n + 1.0);
            sum += term;
        }
        (y * y).exp() - std::f64::consts::FRAC_2_SQRT_PI * sum
    } else {
        let mut t = y;
        for k in (1..=80).rev() {
            t = y + 0.5 * k as f64 / t;
        }
        1.0 / (std::f64::consts::PI.sqrt() * t)
    }
}

fn erfc_pos(y: f64) -> f64 {
    erfcx_pos(y) * (-y * y).exp()
}

/// P(Z > z) of a standard normal.
fn phi_c(z: f64) -> f64 {
    // no early cut: erfc_pos is overflow-free and stable far out (underflows to 0 only near z ~ 38),
    // and dens/ddens (Smoothed::gauss) are not truncated at 8σ either.
    let y = z * std::f64::consts::FRAC_1_SQRT_2;
    0.5 * if y >= 0.0 {
        erfc_pos(y)
    } else {
        2.0 - erfc_pos(-y)
    }
}

/// E(x) = exp(σ²/2τ² - x/τ) Φ((x - σ²/τ)/σ): τ times the density of Exp(τ) + N(0, σ), stable
/// for every x (no overflow of the exponential: the Φ → 0 side uses erfcx).
fn e_fn(x: f64, tau: f64, s: f64) -> f64 {
    let b = (x - s * s / tau) / s;
    let a = 0.5 * (s / tau).powi(2) - x / tau;
    if b >= 8.0 {
        a.exp()
    } else if b >= 0.0 {
        a.exp() * (1.0 - 0.5 * erfc_pos(b * std::f64::consts::FRAC_1_SQRT_2))
    } else {
        0.5 * (-0.5 * (x / s).powi(2)).exp() * erfcx_pos(-b * std::f64::consts::FRAC_1_SQRT_2)
    }
}

/// Density, derivative and survival function of the arrival time (scintillation emission +
/// Gaussian jitter, without optical transit): Σ coef_i Exp(τ_i) ⊛ N(0, σ) + q N(0, σ).
struct Smoothed {
    s: f64,
    comps: Vec<(f64, f64)>, // (τ_i, coef_i), Σ coef_i = 1 - q
    q: f64,
}

impl Smoothed {
    fn new(p: &TimingParams, rise: &[(f64, f64)], q: f64) -> Result<Self, String> {
        let td = p.scint_decay_ns;
        let mut comps: Vec<(f64, f64)> = Vec::new();
        let mut add = |tau: f64, c: f64| {
            if let Some(e) = comps.iter_mut().find(|e| e.0 == tau) {
                e.1 += c;
            } else {
                comps.push((tau, c));
            }
        };
        for &(tr, w) in rise {
            let w = (1.0 - q) * w;
            if tr == 0.0 {
                add(td, w);
            } else if ((td - tr) / td).abs() < 1e-4 {
                return Err(format!(
                    "adaptive Fisher: rise {tr} ns too close to decay {td} ns (cancellation)"
                ));
            } else {
                // pdf = (e^{-u/td} - e^{-u/tr}) / (td - tr)
                add(td, w * td / (td - tr));
                add(tr, -w * tr / (td - tr));
            }
        }
        Ok(Self {
            s: p.transit_sigma_ns,
            comps,
            q,
        })
    }

    fn gauss(&self, x: f64) -> f64 {
        (-0.5 * (x / self.s).powi(2)).exp() / (self.s * (2.0 * std::f64::consts::PI).sqrt())
    }

    fn dens(&self, x: f64) -> f64 {
        self.comps
            .iter()
            .map(|&(t, c)| c * e_fn(x, t, self.s) / t)
            .sum::<f64>()
            + self.q * self.gauss(x)
    }

    fn ddens(&self, x: f64) -> f64 {
        let g = self.gauss(x);
        self.comps
            .iter()
            .map(|&(t, c)| c * (g / t - e_fn(x, t, self.s) / (t * t)))
            .sum::<f64>()
            - self.q * x / (self.s * self.s) * g
    }

    fn surv(&self, x: f64) -> f64 {
        phi_c(x / self.s)
            + self
                .comps
                .iter()
                .map(|&(t, c)| c * e_fn(x, t, self.s))
                .sum::<f64>()
    }

    /// Distance beyond which every term except the pure exponential of the decay is negligible
    /// (< 1e-17 relative) for all optical edges.
    fn exp_tail_offset(&self, td: f64) -> f64 {
        let mut x = 12.0 * self.s;
        for &(t, _) in &self.comps {
            x = x.max(12.0 * self.s + self.s * self.s / t);
            if t != td {
                x = x.max(t * (41.0 + 0.5 * (self.s / t).powi(2)));
            }
        }
        x
    }
}

const GL8: [(f64, f64); 4] = [
    (0.183_434_642_495_649_8, 0.362_683_783_378_362),
    (0.525_532_409_916_329, 0.313_706_645_877_887_3),
    (0.7966664774136267, 0.2223810344533745),
    (0.9602898564975363, 0.1012285362903763),
];

fn gl8(f: &dyn Fn(f64) -> f64, a: f64, b: f64) -> f64 {
    let (m, h) = (0.5 * (a + b), 0.5 * (b - a));
    GL8.iter()
        .map(|&(x, w)| w * (f(m + h * x) + f(m - h * x)))
        .sum::<f64>()
        * h
}

fn adapt(f: &dyn Fn(f64) -> f64, a: f64, b: f64, whole: f64, tol: f64, min_w: f64) -> f64 {
    let m = 0.5 * (a + b);
    let (l, r) = (gl8(f, a, m), gl8(f, m, b));
    if (l + r - whole).abs() <= tol || b - a <= min_w {
        l + r
    } else {
        adapt(f, a, m, l, tol, min_w) + adapt(f, m, b, r, tol, min_w)
    }
}

/// Fisher information per photoelectron [1/ns²] by adaptive integration (see module doc).
/// `Ok(None)` if σ = 0.
fn fisher_adaptive(
    p: &TimingParams,
    optical: &OpticalTransit,
    rise: &[(f64, f64)],
    q: f64,
) -> Result<Option<f64>, String> {
    fisher_adaptive_opts(p, optical, rise, q, false)
}

/// `coarse = true` is the verification variant: fixed panels of 2σ, no refinement (a deliberately
/// coarse grid; the analytic exponential tail is kept).
fn fisher_adaptive_opts(
    p: &TimingParams,
    optical: &OpticalTransit,
    rise: &[(f64, f64)],
    q: f64,
    coarse: bool,
) -> Result<Option<f64>, String> {
    let s = p.transit_sigma_ns;
    if s == 0.0 {
        return Ok(None);
    }
    let td = p.scint_decay_ns;
    let sm = Smoothed::new(p, rise, q)?;
    // optical edges e_j and Abel coefficients d_j = c_{j-1} - c_j (c_b = mass_b / width)
    let (edges, d, c_at): (Vec<f64>, Vec<f64>, Vec<f64>) = if optical.is_instant() {
        (vec![], vec![], vec![])
    } else {
        let (cen, ocdf, w) = optical.bins();
        let e0 = (cen[0] - 0.5 * w).max(0.0);
        let nb = ocdf.len();
        let c: Vec<f64> = (0..nb)
            .map(|b| (ocdf[b] - if b == 0 { 0.0 } else { ocdf[b - 1] }) / w)
            .collect();
        let edges: Vec<f64> = (0..=nb).map(|j| e0 + j as f64 * w).collect();
        let d: Vec<f64> = (0..=nb)
            .map(|j| (if j == 0 { 0.0 } else { c[j - 1] }) - if j == nb { 0.0 } else { c[j] })
            .collect();
        let mut c_at = vec![0.0; nb + 2]; // c_at[m] = c_{m-1}
        c_at[1..=nb].copy_from_slice(&c);
        (edges, d, c_at)
    };
    let instant = edges.is_empty();
    let e_max = edges.last().copied().unwrap_or(0.0);
    let e_min = edges.first().copied().unwrap_or(0.0);
    let w_opt = if instant { 0.0 } else { edges[1] - edges[0] };
    let g_gp = |t: f64| -> (f64, f64) {
        if instant {
            return (sm.dens(t), sm.ddens(t));
        }
        let jmax = (((t + 12.0 * s - e_min) / w_opt).floor() + 1.0).clamp(0.0, edges.len() as f64)
            as usize;
        let (mut g, mut dg) = (c_at[jmax], 0.0); // edges beyond t+12σ have survival 1
        for j in 0..jmax {
            if d[j] != 0.0 {
                let x = t - edges[j];
                g += d[j] * sm.surv(x);
                dg -= d[j] * sm.dens(x);
            }
        }
        (g, dg)
    };
    let integrand = |t: f64| -> f64 {
        let (g, dg) = g_gp(t);
        if g > 1e-300 {
            dg * dg / g
        } else {
            0.0
        }
    };
    let t_lo = e_min - 12.0 * s;
    let t_exp = e_max + sm.exp_tail_offset(td);
    let w0 = if coarse { 2.0 * s } else { 8.0 * s };
    let npan_f = ((t_exp - t_lo) / w0).ceil();
    if !npan_f.is_finite() || npan_f > 5.0e6 {
        return Err(format!("adaptive Fisher: {npan_f} initial panels"));
    }
    let npan = npan_f.max(1.0) as usize;
    let h = (t_exp - t_lo) / npan as f64;
    let wholes: Vec<f64> = (0..npan)
        .map(|k| gl8(&integrand, t_lo + k as f64 * h, t_lo + (k + 1) as f64 * h))
        .collect();
    let scale: f64 = wholes.iter().sum();
    let mut fisher = 0.0;
    if coarse {
        fisher = scale;
    } else {
        let tol = 1e-10 * scale.abs();
        for (k, &wh) in wholes.iter().enumerate() {
            fisher += adapt(
                &integrand,
                t_lo + k as f64 * h,
                t_lo + (k + 1) as f64 * h,
                wh,
                tol,
                s / 8.0,
            );
        }
    }
    // beyond t_exp the density is exactly g(t_exp) exp(-(t - t_exp)/td): integrand g/td², tail g/td
    let (g_end, _) = g_gp(t_exp);
    fisher += g_end.max(0.0) / td;
    Ok((fisher > 0.0 && fisher.is_finite()).then_some(fisher))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timing::{run_timing_mix, run_timing_optical, ArrivalMix};
    use crate::{SensorArtifact, SensorPulseEvent};

    fn sensor(n_events: usize, n_pe: u64) -> SensorArtifact {
        SensorArtifact {
            sensor_id: "t".into(),
            effective_qe_or_pde: 0.4,
            operating_point: None,
            effective_gain: 0.0,
            tts_sigma_ns: 0.0,
            events: (0..n_events)
                .map(|i| SensorPulseEvent {
                    event_id: i,
                    n_optical_photons: n_pe,
                    n_fired_or_pe: n_pe,
                    total_charge_pc: n_pe as f64 * 1e6 * 1.602e-19 * 1e12,
                    tau_rise_ns: 0.1,
                    tau_fall_ns: 1.0,
                })
                .collect(),
        }
    }

    fn params() -> TimingParams {
        TimingParams {
            scint_rise_ns: 0.0,
            scint_decay_ns: 20.0,
            transit_sigma_ns: 0.0,
            sensor_rise_ns: 0.05,
            sensor_fall_ns: 1.0,
            feedback_r_ohm: 1000.0,
            bandwidth_mhz: 5000.0,
            noise_rms_mv: 0.0,
            le_threshold_mv: None,
            cfd_fraction: 0.5,
            dt_ns: 0.005,
        }
    }

    /// Raw (unclipped) σ of the leading-edge stamps and their count.
    fn raw_sigma_ns(
        p: &TimingParams,
        o: &OpticalTransit,
        n_pe: u64,
        events: usize,
    ) -> (f64, usize) {
        let s = sensor(events, n_pe);
        let idx: Vec<usize> = (0..events).collect();
        let spe = run_timing_optical(&s, &idx[..1], "all", p, o, 2)
            .summary
            .single_pe_amplitude_mv;
        // threshold below one photoelectron: the stamp is the first arrival
        let p1 = TimingParams {
            le_threshold_mv: Some(0.5 * spe),
            ..p.clone()
        };
        let t = run_timing_optical(&s, &idx, "all", &p1, o, 3);
        let ts: Vec<f64> = t.events.iter().filter_map(|e| e.t_le_ns).collect();
        let m = ts.iter().sum::<f64>() / ts.len() as f64;
        let sd = (ts.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (ts.len() - 1) as f64).sqrt();
        (sd, ts.len())
    }

    /// Simulated σ must not fall below the bound by more than 4 statistical errors σ/√(2(n-1)).
    fn assert_above(sd: f64, n: usize, bound_ns: f64, what: &str) {
        let err = sd / (2.0 * (n as f64 - 1.0)).sqrt();
        assert!(
            sd >= bound_ns - 4.0 * err,
            "{what}: σ {sd} < bound {bound_ns} (err {err})"
        );
    }

    #[test]
    fn numeric_fisher_of_gaussian_is_inverse_variance() {
        // near-delta decay smoothed by σ: density ≈ N(0, σ) → I ≈ 1/σ²
        let p = TimingParams {
            scint_decay_ns: 1e-4,
            transit_sigma_ns: 0.3,
            ..params()
        };
        let i = fisher_per_pe(&p, &OpticalTransit::instant())
            .unwrap()
            .unwrap();
        assert!((i * 0.09 - 1.0).abs() < 0.01, "I {i}");
    }

    #[test]
    fn closed_form_matches_first_photon_simulation() {
        for (n, tau) in [(3u64, 20.0), (10, 5.0)] {
            let p = TimingParams {
                scint_decay_ns: tau,
                ..params()
            };
            let o = OpticalTransit::instant();
            let b = time_resolution_bound(&p, &o, &[n]).unwrap();
            assert_eq!(b.method, "exponential_closed_form");
            let (sd, k) = raw_sigma_ns(&p, &o, n, 20000);
            assert_above(sd, k, b.sigma_ps * 1e-3, "exp");
            // the first photoelectron saturates the bound
            assert!(
                (sd / (b.sigma_ps * 1e-3) - 1.0).abs() < 0.05,
                "sd {sd} bound {}",
                b.sigma_ps
            );
        }
    }

    #[test]
    fn simulated_resolution_never_below_numeric_bound() {
        let cases = [
            (5u64, 20.0, 0.0, 0.1),
            (10, 40.0, 0.5, 0.1),
            (20, 10.0, 0.0, 0.3),
        ];
        for (n, tau, rise, sig) in cases {
            let p = TimingParams {
                scint_decay_ns: tau,
                scint_rise_ns: rise,
                transit_sigma_ns: sig,
                noise_rms_mv: 0.05,
                ..params()
            };
            let o = OpticalTransit::instant();
            let b = time_resolution_bound(&p, &o, &[n]).unwrap();
            assert_eq!(b.method, "numeric_fisher");
            let (sd, k) = raw_sigma_ns(&p, &o, n, 12000);
            assert_above(
                sd,
                k,
                b.sigma_ps * 1e-3,
                &format!("n{n} tau{tau} r{rise} s{sig}"),
            );
        }
    }

    #[test]
    fn optical_transit_bound_holds_and_is_looser_than_without() {
        let hist: Vec<(f64, f64)> = (0..8).map(|i| (0.05 + 0.1 * i as f64, 1.0)).collect();
        let o = OpticalTransit::from_hist(&hist).unwrap();
        let p = TimingParams {
            scint_decay_ns: 10.0,
            transit_sigma_ns: 0.1,
            ..params()
        };
        let b0 = time_resolution_bound(&p, &OpticalTransit::instant(), &[8]).unwrap();
        let b1 = time_resolution_bound(&p, &o, &[8]).unwrap();
        assert!(b1.sigma_ps > b0.sigma_ps, "{b1:?} {b0:?}");
        let (sd, k) = raw_sigma_ns(&p, &o, 8, 12000);
        assert_above(sd, k, b1.sigma_ps * 1e-3, "optical");
    }

    #[test]
    fn lyso_decay_with_fast_sptr_gets_a_numeric_bound() {
        let p = TimingParams {
            scint_decay_ns: 40.0,
            scint_rise_ns: 0.07,
            transit_sigma_ns: 0.03,
            ..params()
        };
        let b = time_resolution_bound(&p, &OpticalTransit::instant(), &[4000]).unwrap();
        assert_eq!(b.method, "numeric_fisher");
        assert!(b.ctr_fwhm_ps > 0.0 && b.ctr_fwhm_ps.is_finite(), "{b:?}");
    }

    #[test]
    fn bound_scales_with_photon_count_and_trivial_cases() {
        let p = TimingParams {
            transit_sigma_ns: 0.1,
            ..params()
        };
        let o = OpticalTransit::instant();
        let a = time_resolution_bound(&p, &o, &[4]).unwrap().sigma_ps;
        let b = time_resolution_bound(&p, &o, &[16]).unwrap().sigma_ps;
        assert!((a / b - 2.0).abs() < 1e-9);
        // rise without jitter: only the trivial bound
        let q = TimingParams {
            scint_rise_ns: 0.5,
            ..params()
        };
        assert_eq!(
            time_resolution_bound(&q, &o, &[4]).unwrap().method,
            "trivial"
        );
        assert_eq!(
            time_resolution_bound(&p, &o, &[0, 0]).unwrap().sigma_ps,
            0.0
        );
    }

    fn mix_params(td: f64, s: f64) -> TimingParams {
        TimingParams {
            scint_decay_ns: td,
            transit_sigma_ns: s,
            ..params()
        }
    }

    /// Values of `fisher_per_pe` recorded with the single-exponential code BEFORE the mixture
    /// generalisation (td, tr, σ → I [1/ns²]).
    #[test]
    fn mix_with_weight_one_equals_recorded_single_exponential_result() {
        let o = OpticalTransit::instant();
        let golden = [
            (2.0, 0.05, 0.05, 7.295870578761409),
            (2.0, 0.0, 0.05, 8.932447010271332),
            (0.5, 0.15, 0.05, 18.071423490275876),
        ];
        for (td, tr, s, want) in golden {
            let p = TimingParams {
                scint_rise_ns: tr,
                ..mix_params(td, s)
            };
            let one = fisher_per_pe_mix(&p, &o, &[(tr, 1.0)], 0.0)
                .unwrap()
                .unwrap();
            let old = fisher_per_pe(&p, &o).unwrap().unwrap();
            assert_eq!(one, old, "weight 1 must be bit-identical to the single API");
            assert!((one / want - 1.0).abs() < 1e-12, "{one} vs {want}");
            // splitting one exponential into two equal components of weight 1/2 changes nothing
            let split = fisher_per_pe_mix(&p, &o, &[(tr, 0.5), (tr, 0.5)], 0.0)
                .unwrap()
                .unwrap();
            assert!((split / want - 1.0).abs() < 1e-9, "{split} vs {want}");
            // a zero-weight component is rejected (components must be positive), not ignored
            assert!(fisher_per_pe_mix(&p, &o, &[(tr, 1.0), (0.7, 0.0)], 0.0).is_err());
        }
        // bound API: weight 1 equals the single API, closed form branch included
        let p0 = params();
        let b_old = time_resolution_bound(&p0, &o, &[7]).unwrap();
        let b_new = time_resolution_bound_mix(&p0, &o, &[7], &[(0.0, 1.0)], 0.0).unwrap();
        assert_eq!(b_old, b_new);
        assert_eq!(b_new.method, "exponential_closed_form");
    }

    /// Independent check: brute-force trapezoid quadrature of g(t) = ∫ f(u) φ(t-u) du and
    /// g'(t) = ∫ f(u) φ'(t-u) du from the analytic density f, then I = ∫ g'²/g dt. No shared
    /// code with the grid/cdf implementation.
    fn quadrature_fisher(td: f64, s: f64, rise: &[(f64, f64)], q: f64) -> f64 {
        let f = |u: f64| -> f64 {
            if u <= 0.0 {
                return 0.0;
            }
            rise.iter()
                .map(|&(tr, w)| {
                    w * if tr == 0.0 {
                        (-u / td).exp() / td
                    } else {
                        ((-u / td).exp() - (-u / tr).exp()) / (td - tr)
                    }
                })
                .sum()
        };
        let phi =
            |x: f64| (-0.5 * (x / s).powi(2)).exp() / (s * (2.0 * std::f64::consts::PI).sqrt());
        let (hu, ht) = (s / 50.0, s / 10.0);
        let (u_max, t_lo, t_hi) = (25.0 * td, -8.0 * s, 25.0 * td);
        let nu = (u_max / hu) as usize;
        let us: Vec<(f64, f64)> = (0..=nu)
            .map(|k| {
                let u = k as f64 * hu;
                let wt = if k == 0 || k == nu { 0.5 } else { 1.0 };
                (u, wt * hu * f(u))
            })
            .collect();
        let nt = ((t_hi - t_lo) / ht) as usize;
        let mut fisher = 0.0;
        for k in 0..=nt {
            let t = t_lo + k as f64 * ht;
            let (mut g, mut dg) = (0.0, 0.0);
            for &(u, w) in &us {
                let x = t - u;
                if x.abs() < 9.0 * s {
                    g += w * phi(x);
                    dg += w * (-x / (s * s)) * phi(x);
                }
            }
            // prompt component: delta at 0 smoothed by φ
            g = (1.0 - q) * g + q * phi(t);
            dg = (1.0 - q) * dg + q * (-t / (s * s)) * phi(t);
            if g > 1e-300 {
                let wt = if k == 0 || k == nt { 0.5 } else { 1.0 };
                fisher += wt * ht * dg * dg / g;
            }
        }
        fisher
    }

    #[test]
    fn mix_matches_independent_numerical_integral() {
        let o = OpticalTransit::instant();
        let (td, s) = (0.5, 0.05);
        let rise = [(0.05, 0.4), (0.15, 0.6)];
        for (r, q) in [
            (&rise[..], 0.0),
            (&rise[..], 0.2),
            (&[(0.1, 1.0)][..], 0.0),
            (&[(0.0, 0.3), (0.2, 0.7)][..], 0.1),
        ] {
            let want = quadrature_fisher(td, s, r, q);
            let got = fisher_per_pe_mix(&mix_params(td, s), &o, r, q)
                .unwrap()
                .unwrap();
            assert!(
                (got / want - 1.0).abs() < 0.02,
                "rise {r:?} q {q}: grid {got} vs quadrature {want}"
            );
        }
        // all prompt: the arrival density is the Gaussian itself, I = 1/σ²
        let all = fisher_per_pe_mix(&mix_params(td, s), &o, &rise, 1.0)
            .unwrap()
            .unwrap();
        assert!((all * s * s - 1.0).abs() < 0.01, "{all}");
    }

    #[test]
    fn mixture_changes_bound_in_the_expected_direction_and_is_validated() {
        let o = OpticalTransit::instant();
        let p = mix_params(0.5, 0.05);
        let slow = time_resolution_bound_mix(&p, &o, &[400], &[(0.3, 1.0)], 0.0).unwrap();
        let fast = time_resolution_bound_mix(&p, &o, &[400], &[(0.03, 1.0)], 0.0).unwrap();
        let mixed =
            time_resolution_bound_mix(&p, &o, &[400], &[(0.03, 0.5), (0.3, 0.5)], 0.0).unwrap();
        assert!(fast.sigma_ps < mixed.sigma_ps && mixed.sigma_ps < slow.sigma_ps);
        // prompt photons only help
        let pr = time_resolution_bound_mix(&p, &o, &[400], &[(0.3, 1.0)], 0.1).unwrap();
        assert!(pr.sigma_ps < slow.sigma_ps);
        for (r, q) in [
            (vec![], 0.0),
            (vec![(0.1, 0.5)], 0.0),
            (vec![(0.1, 1.2), (0.2, -0.2)], 0.0),
            (vec![(0.1, 1.0), (0.2, 0.0)], 0.0),
            (vec![(-0.1, 1.0)], 0.0),
            (vec![(f64::NAN, 1.0)], 0.0),
            (vec![(0.1, f64::NAN)], 0.0),
            (vec![(0.1, 1.0)], -0.1),
            (vec![(0.1, 1.0)], 1.1),
            (vec![(0.1, 1.0)], f64::NAN),
        ] {
            assert!(
                time_resolution_bound_mix(&p, &o, &[4], &r, q).is_err(),
                "{r:?} {q}"
            );
            assert!(fisher_per_pe_mix(&p, &o, &r, q).is_err(), "{r:?} {q}");
        }
    }

    #[test]
    fn invalid_parameters_and_grid_errors() {
        let o = OpticalTransit::instant();
        let bad: Vec<TimingParams> = vec![
            TimingParams {
                scint_decay_ns: f64::NAN,
                ..params()
            },
            TimingParams {
                scint_decay_ns: f64::INFINITY,
                ..params()
            },
            TimingParams {
                scint_decay_ns: 0.0,
                ..params()
            },
            TimingParams {
                scint_decay_ns: -1.0,
                ..params()
            },
            TimingParams {
                scint_rise_ns: -0.1,
                ..params()
            },
            TimingParams {
                scint_rise_ns: f64::NAN,
                ..params()
            },
            TimingParams {
                scint_rise_ns: f64::INFINITY,
                ..params()
            },
            TimingParams {
                transit_sigma_ns: -0.1,
                ..params()
            },
            TimingParams {
                transit_sigma_ns: f64::NAN,
                ..params()
            },
            TimingParams {
                transit_sigma_ns: f64::INFINITY,
                ..params()
            },
        ];
        for q in &bad {
            // closed-form branch inputs (no jitter) and numeric-branch inputs (with jitter)
            assert!(time_resolution_bound(q, &o, &[4]).is_err(), "{q:?}");
            let qn = TimingParams {
                transit_sigma_ns: if q.transit_sigma_ns == 0.0 {
                    0.1
                } else {
                    q.transit_sigma_ns
                },
                ..q.clone()
            };
            assert!(time_resolution_bound(&qn, &o, &[4]).is_err(), "{qn:?}");
            assert!(fisher_per_pe(&qn, &o).is_err(), "{qn:?}");
            // even with no photoelectrons the inputs are checked
            assert!(time_resolution_bound(q, &o, &[0]).is_err(), "{q:?}");
        }
        // dx = 0 (denormal sigma underflows s/20)
        let z = TimingParams {
            transit_sigma_ns: 5e-324,
            ..params()
        };
        assert!(fisher_per_pe(&z, &o).is_err());
        assert!(time_resolution_bound(&z, &o, &[4]).is_err());
        // grid size beyond usize
        let big = TimingParams {
            scint_decay_ns: 1e300,
            transit_sigma_ns: 1e-300,
            ..params()
        };
        assert!(fisher_per_pe(&big, &o).is_err());
    }

    /// Raw σ [ns] of the leading-edge stamps of the full simulation with a rise/prompt mixture;
    /// threshold below one photoelectron, so the stamp is the first arrival.
    fn raw_sigma_mix_ns(
        p: &TimingParams,
        mix: &ArrivalMix,
        n_pe: u64,
        events: usize,
    ) -> (f64, usize) {
        let s = sensor(events, n_pe);
        let idx: Vec<usize> = (0..events).collect();
        let o = OpticalTransit::instant();
        let spe = run_timing_mix(&s, &idx[..1], "all", p, &o, mix, 2)
            .unwrap()
            .summary
            .single_pe_amplitude_mv;
        let p1 = TimingParams {
            le_threshold_mv: Some(0.5 * spe),
            ..p.clone()
        };
        let t = run_timing_mix(&s, &idx, "all", &p1, &o, mix, 3).unwrap();
        let ts: Vec<f64> = t.events.iter().filter_map(|e| e.t_le_ns).collect();
        let m = ts.iter().sum::<f64>() / ts.len() as f64;
        let sd = (ts.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (ts.len() - 1) as f64).sqrt();
        (sd, ts.len())
    }

    #[test]
    fn full_simulation_with_multi_exponential_rise_never_below_mixture_bound() {
        let cases = vec![
            (10, 2.0, vec![(0.05, 0.5), (0.4, 0.5)], 0.0, 0.1),
            (20, 0.5, vec![(0.0, 0.3), (0.2, 0.7)], 0.0, 0.05),
            (12, 3.0, vec![(0.1, 0.5), (0.5, 0.5)], 0.2, 0.08),
        ];
        for (n, td, rise, q, sig) in cases {
            let p = TimingParams {
                scint_decay_ns: td,
                transit_sigma_ns: sig,
                noise_rms_mv: 0.05,
                ..params()
            };
            let mix = ArrivalMix::new(rise.clone(), q).unwrap();
            let b =
                time_resolution_bound_mix(&p, &OpticalTransit::instant(), &[n], &rise, q).unwrap();
            assert_eq!(b.method, "numeric_fisher");
            let (sd, k) = raw_sigma_mix_ns(&p, &mix, n, 12000);
            assert_above(
                sd,
                k,
                b.sigma_ps * 1e-3,
                &format!("n{n} td{td} {rise:?} q{q}"),
            );
        }
    }

    // ---- TM.8: adaptive integrator ------------------------------------------------------------

    #[test]
    fn adaptive_erfc_matches_reference_values() {
        // reference erfc values (Abramowitz & Stegun table 7.1 / standard libraries)
        for (y, want) in [
            (0.0, 1.0),
            (0.5, 0.4795001221869535),
            (1.0, 0.15729920705028513),
            (2.0, 0.004677734981047266),
            (3.0, 2.209049699858544e-5),
            (5.0, 1.537_459_794_428_035e-12),
        ] {
            let got = erfc_pos(y);
            assert!(
                (got / want - 1.0).abs() < 1e-10,
                "erfc({y}) {got} vs {want}"
            );
        }
        // the series/continued-fraction switch at 2.5 is continuous
        let (a, b) = (erfcx_pos(2.5 - 1e-9), erfcx_pos(2.5 + 1e-9));
        assert!((a / b - 1.0).abs() < 1e-9, "{a} {b}");
        assert!((phi_c(-3.0) + phi_c(3.0) - 1.0).abs() < 1e-14);
    }

    /// Upper tail beyond 8σ is not clipped (reference values of the normal survival function).
    #[test]
    fn phi_c_has_no_cut_at_8_sigma() {
        for (z, want) in [
            (8.0, 6.220960574271785e-16),
            (9.0, 1.128588e-19),
            (10.0, 7.619853024160527e-24),
            (11.5, 5.0e-31),
        ] {
            let got = phi_c(z);
            assert!(got > 0.0, "phi_c({z}) clipped to {got}");
            assert!(
                (got / want - 1.0).abs() < 1e-2 || z == 11.5 && got > 1e-31,
                "{z}: {got} vs {want}"
            );
        }
        // consistency with the density: -d/dz Q = φ(z) at z in [8, 12)
        let (z, h) = (9.5_f64, 1e-4);
        let dq = -(phi_c(z + h) - phi_c(z - h)) / (2.0 * h);
        let pdf = (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt();
        assert!((dq / pdf - 1.0).abs() < 1e-3, "{dq} vs {pdf}");
    }

    /// Closed form: all photoelectrons prompt, density = N(0, σ) → I = 1/σ² (any decay time).
    #[test]
    fn adaptive_matches_gaussian_closed_form() {
        for s in [0.01, 0.05, 0.3] {
            let p = mix_params(40.0, s);
            let i = fisher_per_pe_adaptive(&p, &OpticalTransit::instant(), &[(0.1, 1.0)], 1.0)
                .unwrap()
                .unwrap();
            assert!((i * s * s - 1.0).abs() < 1e-6, "s {s}: {i}");
        }
        // same with a long optical-transit histogram that carries no mass shift: single narrow bin
        let o = OpticalTransit::from_hist_with_width(&[(0.0005, 1.0)], 0.001).unwrap();
        let p = mix_params(40.0, 0.05);
        let i = fisher_per_pe_adaptive(&p, &o, &[(0.1, 1.0)], 1.0)
            .unwrap()
            .unwrap();
        assert!((i * 0.05 * 0.05 - 1.0).abs() < 1e-3, "{i}");
    }

    #[test]
    fn adaptive_agrees_with_grid_and_quadrature_without_optics() {
        let o = OpticalTransit::instant();
        for (td, s, rise, q) in [
            (0.5, 0.05, vec![(0.05, 0.4), (0.15, 0.6)], 0.0),
            (0.5, 0.05, vec![(0.1, 1.0)], 0.2),
            (2.0, 0.05, vec![(0.0, 1.0)], 0.0),
            (40.0, 0.03, vec![(0.07, 1.0)], 0.0), // LYSO scale, 1.1 M grid cells
        ] {
            let p = mix_params(td, s);
            let ad = fisher_per_pe_adaptive(&p, &o, &rise, q).unwrap().unwrap();
            let grid = fisher_per_pe_mix(&p, &o, &rise, q).unwrap().unwrap();
            // the uniform grid puts the prompt delta into one cell of width σ/20: ~0.3 % error
            assert!(
                (ad / grid - 1.0).abs() < 5e-3,
                "td {td}: adaptive {ad} grid {grid}"
            );
            if td < 5.0 {
                // independent brute-force trapezoid quadrature (step σ/50, jump at u = 0 costs a
                // few 1e-4 of its own): agreement to 5e-4
                let qd = quadrature_fisher(td, s, &rise, q);
                assert!(
                    (ad / qd - 1.0).abs() < 5e-4,
                    "td {td}: adaptive {ad} quad {qd}"
                );
            }
            // a different panel layout (fixed 2σ panels, no refinement) reproduces the integral
            {
                let c = fisher_adaptive_opts(&p, &o, &rise, q, true)
                    .unwrap()
                    .unwrap();
                assert!(
                    (ad / c - 1.0).abs() < 1e-6,
                    "td {td}: adaptive {ad} coarse {c}"
                );
            }
        }
    }

    /// Optical histogram where the grid path still works: both paths see the same density.
    #[test]
    fn adaptive_agrees_with_grid_with_optical_histogram() {
        let hist: Vec<(f64, f64)> = (0..60)
            .map(|i| {
                let t = 0.05 + 0.1 * i as f64;
                (t, (-(t / 1.5)).exp() + 0.3 * (-(t - 2.0).powi(2)).exp())
            })
            .collect();
        let o = OpticalTransit::from_hist(&hist).unwrap();
        for (td, s, rise, q) in [
            (3.0, 0.08, vec![(0.1, 1.0)], 0.0),
            (3.0, 0.08, vec![(0.1, 0.5), (0.4, 0.5)], 0.15),
        ] {
            let p = mix_params(td, s);
            let ad = fisher_per_pe_adaptive(&p, &o, &rise, q).unwrap().unwrap();
            let grid = fisher_per_pe_mix(&p, &o, &rise, q).unwrap().unwrap();
            assert!((ad / grid - 1.0).abs() < 5e-3, "adaptive {ad} grid {grid}");
        }
    }

    /// Verification against a deliberately coarse fixed grid (2σ panels, no refinement).
    #[test]
    fn adaptive_agrees_with_coarse_fixed_grid() {
        let hist: Vec<(f64, f64)> = (0..400)
            .map(|i| {
                (
                    0.005 + 0.01 * i as f64,
                    (-(0.005 + 0.01 * i as f64) / 1.2).exp(),
                )
            })
            .collect();
        let o = OpticalTransit::from_hist(&hist).unwrap();
        let p = mix_params(5.0, 0.04);
        let rise = [(0.07, 1.0)];
        let fine = fisher_adaptive_opts(&p, &o, &rise, 0.0, false)
            .unwrap()
            .unwrap();
        let coarse = fisher_adaptive_opts(&p, &o, &rise, 0.0, true)
            .unwrap()
            .unwrap();
        assert!(
            (fine / coarse - 1.0).abs() < 1e-3,
            "fine {fine} coarse {coarse}"
        );
    }

    /// The long-tail case that used to return "trivial": LYSO decay 40 ns, σ = 30 ps, optical
    /// histogram of 3000 bins out to 45 ns. The bound is evaluated, not truncated, and obeys the
    /// data-processing inequality I(with optical transit) <= I(without).
    #[test]
    fn long_optical_tail_is_evaluated_not_trivial() {
        let nb = 3000;
        let w = 0.015;
        let hist: Vec<(f64, f64)> = (0..nb)
            .map(|i| {
                let t = (i as f64 + 0.5) * w;
                // fast direct peak plus a long reflected tail
                (t, (-(t / 0.1)).exp() / 0.1 + 0.02 * (-(t / 12.0)).exp())
            })
            .collect();
        let o = OpticalTransit::from_hist(&hist).unwrap();
        let p = TimingParams {
            scint_decay_ns: 40.0,
            scint_rise_ns: 0.07,
            transit_sigma_ns: 0.03,
            ..params()
        };
        let b = time_resolution_bound(&p, &o, &[4000]).unwrap();
        assert_eq!(b.method, "adaptive_fisher", "{b:?}");
        assert!(b.ctr_fwhm_ps > 0.0 && b.ctr_fwhm_ps.is_finite());
        let b0 = time_resolution_bound(&p, &OpticalTransit::instant(), &[4000]).unwrap();
        assert!(b.sigma_ps >= b0.sigma_ps * (1.0 - 1e-9), "{b:?} {b0:?}");
        // coarse fixed grid on the same density agrees
        let fine = fisher_per_pe_adaptive(&p, &o, &[(0.07, 1.0)], 0.0)
            .unwrap()
            .unwrap();
        let coarse = fisher_adaptive_opts(&p, &o, &[(0.07, 1.0)], 0.0, true)
            .unwrap()
            .unwrap();
        assert!(
            (fine / coarse - 1.0).abs() < 2e-3,
            "fine {fine} coarse {coarse}"
        );
    }
}
