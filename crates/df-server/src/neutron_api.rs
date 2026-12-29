//! Neutron & PSD API for the workbench UI.
//!
//! - `POST /api/neutron`: one study, answered synchronously. Three modes,
//!   all driven by the `df-neutron` engines:
//!   - `psd_density`: 2-D pulse-shape density map (`Q_tail/Q_total` vs event
//!     energy) for synthetic EJ-309 (neutron) and CLYC (gamma) traces with
//!     additive Gaussian noise, plus the ensemble separation Figure of Merit;
//!   - `fom`: Figure-of-Merit calculator over user-supplied neutron/gamma
//!     value arrays (`df_neutron::psd::separation_fom`);
//!   - `moderator_scan`: moderator thickness scan (thermal flux behind the
//!     stack, Fermi age, MC vs analytic mean neutron energy).
//!
//! The engines live in `df-neutron`; this module only validates and maps the
//! request. Limits are enforced here (event count, bin counts, array sizes,
//! thickness range) so the browser cannot ask for an unbounded run.
//!
//! Honest-modelling notes (also in `docs/manual/notron-psd.md`):
//! - `psd_density` event energies are uniform in `[e_min, e_max]` — a flat
//!   placeholder spectrum, not a physical source spectrum.
//! - The trace amplitude scales linearly with the event energy (`e_ref = 1 MeV`)
//!   while the noise sigma is absolute, so the ratio band widens at low
//!   energy; that is the point of the map.
//! - `moderator_scan` MC mean energy uses equal-mass elastic kinematics
//!   (`E *= (1 + cos) / 2` per scattering) with `k ~ Poisson(sigma_s * d)`
//!   scatterings per chain; the analytic mean is `E0 * exp(-sigma_s * d / 2)`.

use df_core::Rng;
use df_neutron::{
    moderation::{diffusion_length, thermal_flux_at, MODERATORS},
    nuclear::{ATOMIC_MASS_CARBON, ATOMIC_MASS_PROTON},
    psd,
    simulation::simulate_scattering_energies,
};
use serde::Deserialize;
use serde_json::{json, Value};

/// Accepted `mode` values.
pub const MODES: [&str; 4] = ["psd_density", "fom", "moderator_scan", "waveform_csv"];
/// Maximum uploaded waveform CSV size in bytes (5 MB).
pub const MAX_WAVEFORM_CSV_BYTES: usize = 5_000_000;
/// Maximum uploaded pulses in `waveform_csv` mode.
pub const MAX_WAVEFORM_PULSES: usize = 20_000;
/// Accepted `material` values for `moderator_scan`.
pub const MATERIALS: [&str; 4] = ["hdpe", "su", "grafit", "custom"];

// --- hard limits (browser cannot ask for more) -----------------------------
/// Max synthetic events per particle class in `psd_density`.
pub const MAX_EVENTS: usize = 20_000;
/// Max energy / ratio histogram bins per axis.
pub const MAX_BINS: usize = 256;
/// Max user-supplied values per class in `fom` mode.
pub const MAX_FOM_VALUES: usize = 100_000;
/// Max moderator scan points.
pub const MAX_SCAN_POINTS: usize = 200;
/// Max moderator thickness in cm (prevents unbounded Poisson scattering chains).
pub const MAX_THICKNESS_CM: f64 = 500.0;
/// Max event energy in `psd_density` (MeV).
pub const MAX_ENERGY_MEV: f64 = 1_000.0;
/// MC chains per scan point.
const SCAN_CHAINS: usize = 256;
/// Reference energy (MeV) at which a synthetic trace has unit amplitude.
const E_REF_MEV: f64 = 1.0;

/// Request body of `POST /api/neutron`.
///
/// Missing fields fall back to [`NeutronRequest::default`] (`#[serde(default)]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NeutronRequest {
    /// Study mode: psd_density | fom | moderator_scan
    pub mode: String,
    /// psd_density: synthetic events per class (1..=20000)
    pub events: usize,
    /// psd_density: additive Gaussian noise sigma, absolute trace units (0..=1)
    pub noise_sigma: f64,
    /// psd_density: flat event energy range in MeV (e_min > 0, e_max > e_min)
    pub e_min_mev: f64,
    /// psd_density: flat event energy range in MeV
    pub e_max_mev: f64,
    /// psd_density: energy histogram bins (4..=256)
    pub e_bins: usize,
    /// psd_density: `Q_tail/Q_total` histogram bins (4..=256)
    pub ratio_bins: usize,
    /// fom: user-supplied neutron values (comma/newline/space separated in UI)
    pub neutron_values: Vec<f64>,
    /// fom: user-supplied gamma values
    pub gamma_values: Vec<f64>,
    /// moderator_scan: material name (hdpe | su | grafit | custom)
    pub material: String,
    /// moderator_scan: custom scattering cross section, cm^-1 (0 < s <= 10)
    pub sigma_s: f64,
    /// moderator_scan: custom absorption cross section, cm^-1 (0..=10)
    pub sigma_a: f64,
    /// moderator_scan: thickness scan range in cm (d_min >= 0, d_max > d_min)
    pub d_min_cm: f64,
    /// moderator_scan: thickness scan range in cm
    pub d_max_cm: f64,
    /// moderator_scan: number of scan points (2..=200)
    pub d_points: usize,
    /// moderator_scan: incident fast neutron energy in MeV (0 < E0 <= 100)
    pub e0_mev: f64,
    /// waveform_csv: uploaded digitizer/oscilloscope waveform CSV (one pulse per row;
    /// optional leading label column `n`/`neutron` or `g`/`gamma`).
    pub waveform_csv: Option<String>,
    /// waveform_csv: number of leading baseline samples subtracted per pulse (0..=256).
    pub baseline_samples: usize,
    /// waveform_csv: short-gate integration width in samples after pulse onset (1..=4096).
    pub short_gate: usize,
    /// waveform_csv: optional manual `Q_tail/Q_total` threshold separating neutron (>= thr)
    /// from gamma (< thr) for unlabeled rows. If omitted, Otsu's 1D threshold is used.
    pub split_ratio: Option<f64>,
    /// Deterministic seed
    pub seed: u64,
}

impl Default for NeutronRequest {
    fn default() -> Self {
        Self {
            mode: "psd_density".to_string(),
            events: 2_000,
            noise_sigma: 0.05,
            e_min_mev: 0.5,
            e_max_mev: 5.0,
            e_bins: 48,
            ratio_bins: 48,
            neutron_values: Vec::new(),
            gamma_values: Vec::new(),
            material: "hdpe".to_string(),
            sigma_s: 0.0006,
            sigma_a: 0.00002,
            d_min_cm: 0.0,
            d_max_cm: 50.0,
            d_points: 40,
            e0_mev: 2.0,
            waveform_csv: None,
            baseline_samples: 8,
            short_gate: 16,
            split_ratio: None,
            seed: 42,
        }
    }
}

fn is_pos_finite(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

/// Validate every field; the error message names the offending field.
pub fn validate(req: &NeutronRequest) -> Result<(), String> {
    if !MODES.contains(&req.mode.as_str()) {
        return Err(format!("mode '{}' is not one of {MODES:?}", req.mode));
    }
    match req.mode.as_str() {
        "psd_density" => {
            if !(1..=MAX_EVENTS).contains(&req.events) {
                return Err(format!(
                    "events must be in 1..={MAX_EVENTS}, got {}",
                    req.events
                ));
            }
            if !(req.noise_sigma.is_finite() && (0.0..=1.0).contains(&req.noise_sigma)) {
                return Err(format!(
                    "noise_sigma must be in [0, 1], got {}",
                    req.noise_sigma
                ));
            }
            if !is_pos_finite(req.e_min_mev) {
                return Err(format!("e_min_mev must be > 0, got {}", req.e_min_mev));
            }
            if !(req.e_max_mev.is_finite()
                && req.e_max_mev > req.e_min_mev
                && req.e_max_mev <= MAX_ENERGY_MEV)
            {
                return Err(format!(
                    "e_max_mev must be in (e_min_mev, {MAX_ENERGY_MEV}], got {}",
                    req.e_max_mev
                ));
            }
            if !(4..=MAX_BINS).contains(&req.e_bins) {
                return Err(format!(
                    "e_bins must be in 4..={MAX_BINS}, got {}",
                    req.e_bins
                ));
            }
            if !(4..=MAX_BINS).contains(&req.ratio_bins) {
                return Err(format!(
                    "ratio_bins must be in 4..={MAX_BINS}, got {}",
                    req.ratio_bins
                ));
            }
        }
        "fom" => {
            if req.neutron_values.len() > MAX_FOM_VALUES {
                return Err(format!(
                    "neutron_values must have at most {MAX_FOM_VALUES} entries, got {}",
                    req.neutron_values.len()
                ));
            }
            if req.gamma_values.len() > MAX_FOM_VALUES {
                return Err(format!(
                    "gamma_values must have at most {MAX_FOM_VALUES} entries, got {}",
                    req.gamma_values.len()
                ));
            }
        }
        "moderator_scan" => {
            if !MATERIALS.contains(&req.material.as_str()) {
                return Err(format!(
                    "material '{}' is not one of {MATERIALS:?}",
                    req.material
                ));
            }
            if req.material == "custom" {
                if !(req.sigma_s.is_finite() && req.sigma_s > 0.0 && req.sigma_s <= 10.0) {
                    return Err(format!(
                        "custom sigma_s must be in (0, 10] cm^-1, got {}",
                        req.sigma_s
                    ));
                }
                if !(req.sigma_a.is_finite() && (0.0..=10.0).contains(&req.sigma_a)) {
                    return Err(format!(
                        "custom sigma_a must be in [0, 10] cm^-1, got {}",
                        req.sigma_a
                    ));
                }
            }
            if !(req.d_min_cm.is_finite() && req.d_min_cm >= 0.0) {
                return Err(format!("d_min_cm must be >= 0, got {}", req.d_min_cm));
            }
            if !(req.d_max_cm.is_finite()
                && req.d_max_cm > req.d_min_cm
                && req.d_max_cm <= MAX_THICKNESS_CM)
            {
                return Err(format!(
                    "d_max_cm must be in (d_min_cm, {MAX_THICKNESS_CM}], got {}",
                    req.d_max_cm
                ));
            }
            if !(2..=MAX_SCAN_POINTS).contains(&req.d_points) {
                return Err(format!(
                    "d_points must be in 2..={MAX_SCAN_POINTS}, got {}",
                    req.d_points
                ));
            }
            if !(req.e0_mev.is_finite() && req.e0_mev > 0.0 && req.e0_mev <= 100.0) {
                return Err(format!("e0_mev must be in (0, 100], got {}", req.e0_mev));
            }
        }
        "waveform_csv" => {
            let Some(ref csv) = req.waveform_csv else {
                return Err("waveform_csv is required for mode 'waveform_csv'".to_string());
            };
            if csv.trim().is_empty() {
                return Err("waveform_csv must not be empty".to_string());
            }
            if csv.len() > MAX_WAVEFORM_CSV_BYTES {
                return Err(format!(
                    "waveform_csv exceeds {MAX_WAVEFORM_CSV_BYTES} bytes, got {}",
                    csv.len()
                ));
            }
            if req.baseline_samples > 256 {
                return Err(format!(
                    "baseline_samples must be in 0..=256, got {}",
                    req.baseline_samples
                ));
            }
            if !(1..=4096).contains(&req.short_gate) {
                return Err(format!(
                    "short_gate must be in 1..=4096, got {}",
                    req.short_gate
                ));
            }
            if !(4..=MAX_BINS).contains(&req.e_bins) {
                return Err(format!(
                    "e_bins must be in 4..={MAX_BINS}, got {}",
                    req.e_bins
                ));
            }
            if !(4..=MAX_BINS).contains(&req.ratio_bins) {
                return Err(format!(
                    "ratio_bins must be in 4..={MAX_BINS}, got {}",
                    req.ratio_bins
                ));
            }
            if let Some(sr) = req.split_ratio {
                if !(sr.is_finite() && (0.0..=1.0).contains(&sr)) {
                    return Err(format!("split_ratio must be in [0, 1], got {sr}"));
                }
            }
        }
        _ => unreachable!("mode validated above"),
    }
    Ok(())
}

fn mean_std(xs: &[f64]) -> (f64, f64) {
    if xs.is_empty() {
        return (0.0, 0.0);
    }
    let n = xs.len() as f64;
    let mu = xs.iter().sum::<f64>() / n;
    let var = xs.iter().map(|&v| (v - mu) * (v - mu)).sum::<f64>() / (n - 1.0).max(1.0);
    (mu, var.sqrt())
}

/// Deterministic (energy, tail-ratio) pairs for one class, in event order.
fn psd_pairs(
    params: &psd::PulseShapeParams,
    req: &NeutronRequest,
    rng: &mut Rng,
) -> Vec<(f64, f64)> {
    let n = psd::trace_len(params);
    let main_len = params.main_len();
    let e_span = req.e_max_mev - req.e_min_mev;
    let mut out = Vec::with_capacity(req.events);
    for _ in 0..req.events {
        let e = req.e_min_mev + e_span * rng.next_f64();
        let scale = e / E_REF_MEV;
        let trace: Vec<f64> = psd::synthetic_trace(params, n)
            .into_iter()
            .map(|v| v * scale + rng.next_normal(0.0, req.noise_sigma))
            .collect();
        out.push((e, psd::pulse_loads(&trace, main_len).ratio()));
    }
    out
}

/// 2-D histogram of `Q_tail/Q_total` (y) vs event energy (x) for both classes.
fn run_psd_density(req: &NeutronRequest) -> Result<Value, (u16, String)> {
    let mut rng = Rng::new(req.seed);
    let ej = psd::source_params("ej309").expect("ej309 params exist");
    let cl = psd::source_params("clyc").expect("clyc params exist");
    let n_pairs = psd_pairs(ej, req, &mut rng);
    let g_pairs = psd_pairs(cl, req, &mut rng);
    let n_ratios: Vec<f64> = n_pairs.iter().map(|&(_, r)| r).collect();
    let g_ratios: Vec<f64> = g_pairs.iter().map(|&(_, r)| r).collect();

    let e_lo = req.e_min_mev;
    let e_hi = req.e_max_mev;
    let e_width = (e_hi - e_lo) / req.e_bins as f64;
    let r_hi = n_ratios
        .iter()
        .chain(g_ratios.iter())
        .fold(0.0f64, |m, &v| if v.is_finite() && v > m { v } else { m })
        .max(1e-3);
    let r_width = r_hi / req.ratio_bins as f64;

    let w = req.e_bins;
    let h = req.ratio_bins;
    let mut n_counts = vec![0u64; w * h];
    let mut g_counts = vec![0u64; w * h];
    let fill = |counts: &mut [u64], e: f64, r: f64| {
        if !e.is_finite() || !r.is_finite() || r < 0.0 {
            return;
        }
        let i = (((e - e_lo) / e_width).floor() as i64).min(w as i64 - 1);
        let j = ((r / r_width).floor() as i64).min(h as i64 - 1);
        if !(0..w as i64).contains(&i) || !(0..h as i64).contains(&j) {
            return;
        }
        counts[j as usize * w + i as usize] += 1;
    };
    for &(e, r) in &n_pairs {
        fill(&mut n_counts, e, r);
    }
    for &(e, r) in &g_pairs {
        fill(&mut g_counts, e, r);
    }

    let fom = psd::separation_fom(&n_ratios, &g_ratios);
    let (n_mu, n_sd) = mean_std(&n_ratios);
    let (g_mu, g_sd) = mean_std(&g_ratios);
    Ok(json!({
        "mode": "psd_density",
        "histogram": {
            "width": w,
            "height": h,
            "e_edges": (0..=req.e_bins).map(|i| e_lo + i as f64 * e_width).collect::<Vec<_>>(),
            "ratio_edges": (0..=req.ratio_bins).map(|i| i as f64 * r_width).collect::<Vec<_>>(),
            "neutron": n_counts,
            "gamma": g_counts,
        },
        "classes": {
            "neutron": { "source": "ej309", "events": req.events, "mean_ratio": n_mu, "std_ratio": n_sd },
            "gamma": { "source": "clyc", "events": req.events, "mean_ratio": g_mu, "std_ratio": g_sd },
        },
        "fom": fom,
        "seed": req.seed,
    }))
}

/// FoM calculator over user-supplied value arrays.
fn run_fom(req: &NeutronRequest) -> Result<Value, (u16, String)> {
    let finite = |xs: &[f64]| {
        xs.iter()
            .filter(|v| v.is_finite())
            .copied()
            .collect::<Vec<_>>()
    };
    let n_vals = finite(&req.neutron_values);
    let g_vals = finite(&req.gamma_values);
    let fom = psd::separation_fom(&n_vals, &g_vals);
    let class = |vals: &[f64]| {
        let (mu, sd) = mean_std(vals);
        let fwhm = 2.354_820_045_030_949_3 * sd;
        json!({ "count": vals.len(), "mean": mu, "std": sd, "fwhm": fwhm })
    };
    Ok(json!({
        "mode": "fom",
        "fom": fom,
        "neutron": class(&n_vals),
        "gamma": class(&g_vals),
        "note": fom.is_none(),
    }))
}

/// Moderator thickness scan: thermal flux, Fermi age and MC vs analytic mean
/// neutron energy behind the stack.
fn run_moderator_scan(req: &NeutronRequest) -> Result<Value, (u16, String)> {
    let (sigma_s, sigma_a) = if req.material == "custom" {
        (req.sigma_s, req.sigma_a)
    } else {
        let m = MODERATORS
            .iter()
            .find(|m| m.name == req.material)
            .ok_or_else(|| {
                (
                    422u16,
                    format!("material '{}' is not one of {MATERIALS:?}", req.material),
                )
            })?;
        (m.sigma_s, m.sigma_a)
    };
    let sigma_tr = sigma_s + sigma_a;
    let mut rng = Rng::new(req.seed);
    let mut rows = Vec::with_capacity(req.d_points);
    for i in 0..req.d_points {
        let d = req.d_min_cm + (req.d_max_cm - req.d_min_cm) * i as f64 / (req.d_points - 1) as f64;
        let flux = thermal_flux_at(d, sigma_tr);
        let age = df_neutron::moderation::fermi_age(ATOMIC_MASS_PROTON, ATOMIC_MASS_CARBON, d);
        // MC: k ~ Poisson(sigma_s * d) equal-mass scatterings per chain
        let lambda = sigma_s * d;
        let mut sum = 0.0f64;
        for _ in 0..SCAN_CHAINS {
            let k = rng.next_poisson(lambda) as usize;
            let energies = simulate_scattering_energies(req.e0_mev, k, &mut rng);
            sum += energies.last().copied().unwrap_or(req.e0_mev);
        }
        let mc_mean = sum / SCAN_CHAINS as f64;
        let analytic_mean = req.e0_mev * (-lambda / 2.0).exp();
        rows.push(json!({
            "d_cm": d,
            "sigma_tr": sigma_tr,
            "thermal_flux": flux,
            "diffusion_length_cm": if sigma_tr > 0.0 { diffusion_length(sigma_tr) } else { 0.0 },
            "fermi_age_cm2": age,
            "mc_mean_energy_mev": mc_mean,
            "analytic_mean_energy_mev": analytic_mean,
            "mc_rel_err": if analytic_mean > 0.0 { (mc_mean - analytic_mean) / analytic_mean } else { 0.0 },
        }));
    }
    Ok(json!({
        "mode": "moderator_scan",
        "material": req.material,
        "sigma_s": sigma_s,
        "sigma_a": sigma_a,
        "e0_mev": req.e0_mev,
        "rows": rows,
    }))
}

/// Otsu's 1D between-class variance threshold on `values` in `[0, max]`.
fn otsu_threshold(values: &[f64]) -> f64 {
    if values.len() < 4 {
        return values.iter().sum::<f64>() / values.len().max(1) as f64;
    }
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !lo.is_finite() || !hi.is_finite() || hi - lo < 1e-9 {
        return 0.5 * (lo + hi);
    }
    const BINS: usize = 64;
    let mut hist = [0u64; BINS];
    for &v in values {
        let idx = (((v - lo) / (hi - lo)) * (BINS - 1) as f64)
            .round()
            .clamp(0.0, (BINS - 1) as f64) as usize;
        hist[idx] += 1;
    }
    let total = values.len() as f64;
    let sum_all: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, &c)| i as f64 * c as f64)
        .sum();
    let (mut w_b, mut sum_b, mut best_var, mut best_idx) = (0.0, 0.0, -1.0, BINS / 2);
    for (i, &c) in hist.iter().enumerate().take(BINS - 1) {
        w_b += c as f64;
        if w_b <= 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f <= 0.0 {
            break;
        }
        sum_b += i as f64 * c as f64;
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let var = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if var > best_var {
            best_var = var;
            best_idx = i;
        }
    }
    lo + ((best_idx as f64 + 0.5) / BINS as f64) * (hi - lo)
}

/// Real waveform CSV PSD analysis: baseline subtraction, auto-polarity normalization,
/// charge-comparison `Q_tail / Q_total` vs integrated pulse charge `Q_total`, 2D density map & FoM.
fn run_waveform_csv(req: &NeutronRequest) -> Result<Value, (u16, String)> {
    let csv = req.waveform_csv.as_deref().unwrap_or("");
    let mut parsed: Vec<(Option<bool>, f64, f64)> = Vec::new(); // (is_neutron, q_total, ratio)

    for (line_idx, raw_line) in csv.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('%') {
            continue;
        }
        let tokens: Vec<&str> = line
            .split([',', ';', '\t', ' '])
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.len() < 4 {
            continue;
        }
        let (label, start_idx) = match tokens[0].to_ascii_lowercase().as_str() {
            "n" | "neutron" | "1" if tokens[1].parse::<f64>().is_ok() && tokens.len() > 6 => {
                // Only treat "1" as numeric unless explicitly text label
                if tokens[0] == "1" {
                    (None, 0)
                } else {
                    (Some(true), 1)
                }
            }
            "g" | "gamma" => (Some(false), 1),
            first if first.parse::<f64>().is_err() => {
                // Skip header row (e.g. "label,s0,s1,...")
                if line_idx == 0 {
                    continue;
                }
                return Err((
                    422,
                    format!(
                        "waveform_csv line {}: unexpected non-numeric token '{}'",
                        line_idx + 1,
                        tokens[0]
                    ),
                ));
            }
            _ => (None, 0),
        };
        let mut samples = Vec::with_capacity(tokens.len() - start_idx);
        for tok in &tokens[start_idx..] {
            let v: f64 = tok.parse().map_err(|_| {
                (
                    422u16,
                    format!(
                        "waveform_csv line {}: invalid sample '{}'",
                        line_idx + 1,
                        tok
                    ),
                )
            })?;
            if !v.is_finite() {
                return Err((
                    422,
                    format!("waveform_csv line {}: non-finite sample", line_idx + 1),
                ));
            }
            samples.push(v);
        }
        if samples.len() <= req.baseline_samples + 2 {
            continue;
        }
        if parsed.len() >= MAX_WAVEFORM_PULSES {
            return Err((
                422,
                format!("waveform_csv exceeds maximum of {MAX_WAVEFORM_PULSES} pulses"),
            ));
        }
        // Baseline subtraction using leading samples
        let baseline = if req.baseline_samples > 0 {
            let b = req.baseline_samples.min(samples.len() / 2);
            samples[..b].iter().sum::<f64>() / b as f64
        } else {
            0.0
        };
        let mut shifted: Vec<f64> = samples.iter().map(|&v| v - baseline).collect();
        // Auto-invert negative-going PMT/SiPM pulses so peak is positive
        let (max_v, min_v) = shifted
            .iter()
            .fold((0.0f64, 0.0f64), |(mx, mn), &v| (mx.max(v), mn.min(v)));
        if min_v.abs() > max_v.abs() {
            for v in &mut shifted {
                *v = -*v;
            }
        }
        // Locate pulse onset (first sample >= 10% of peak, backed up 2 samples)
        let peak_val = shifted.iter().copied().fold(0.0f64, f64::max);
        if peak_val <= 1e-12 {
            continue;
        }
        let onset = shifted
            .iter()
            .position(|&v| v >= 0.1 * peak_val)
            .unwrap_or(0)
            .saturating_sub(2);
        let pulse = &shifted[onset..];
        let short_len = req.short_gate.min(pulse.len().saturating_sub(1)).max(1);
        let q_total: f64 = pulse.iter().map(|&v| v.max(0.0)).sum();
        let q_short: f64 = pulse[..short_len].iter().map(|&v| v.max(0.0)).sum();
        if q_total <= 1e-12 {
            continue;
        }
        let ratio = ((q_total - q_short) / q_total).clamp(0.0, 1.0);
        parsed.push((label, q_total, ratio));
    }

    if parsed.len() < 4 {
        return Err((
            422,
            format!(
                "waveform_csv requires at least 4 valid pulses (got {})",
                parsed.len()
            ),
        ));
    }

    let all_ratios: Vec<f64> = parsed.iter().map(|p| p.2).collect();
    let has_labels = parsed.iter().any(|p| p.0.is_some());
    let split = req
        .split_ratio
        .unwrap_or_else(|| otsu_threshold(&all_ratios));

    let mut n_pairs = Vec::new();
    let mut g_pairs = Vec::new();
    for &(lbl, q_tot, ratio) in &parsed {
        let is_n = match lbl {
            Some(b) => b,
            None => ratio >= split,
        };
        if is_n {
            n_pairs.push((q_tot, ratio));
        } else {
            g_pairs.push((q_tot, ratio));
        }
    }

    let e_lo = parsed
        .iter()
        .map(|p| p.1)
        .fold(f64::INFINITY, f64::min)
        .max(0.0);
    let e_hi_raw = parsed.iter().map(|p| p.1).fold(0.0f64, f64::max);
    let e_hi = if e_hi_raw > e_lo {
        e_hi_raw * 1.01
    } else {
        e_lo + 1.0
    };
    let e_width = (e_hi - e_lo) / req.e_bins as f64;
    let r_hi = all_ratios.iter().fold(0.0f64, |m, &v| m.max(v)).max(1e-3);
    let r_width = r_hi / req.ratio_bins as f64;

    let w = req.e_bins;
    let h = req.ratio_bins;
    let mut n_counts = vec![0u64; w * h];
    let mut g_counts = vec![0u64; w * h];
    let fill = |counts: &mut [u64], e: f64, r: f64| {
        let i = (((e - e_lo) / e_width).floor() as i64).clamp(0, w as i64 - 1) as usize;
        let j = ((r / r_width).floor() as i64).clamp(0, h as i64 - 1) as usize;
        counts[j * w + i] += 1;
    };
    for &(e, r) in &n_pairs {
        fill(&mut n_counts, e, r);
    }
    for &(e, r) in &g_pairs {
        fill(&mut g_counts, e, r);
    }

    let n_ratios: Vec<f64> = n_pairs.iter().map(|&(_, r)| r).collect();
    let g_ratios: Vec<f64> = g_pairs.iter().map(|&(_, r)| r).collect();
    let fom = if n_ratios.len() >= 2 && g_ratios.len() >= 2 {
        psd::separation_fom(&n_ratios, &g_ratios)
    } else {
        None
    };
    let (n_mu, n_sd) = mean_std(&n_ratios);
    let (g_mu, g_sd) = mean_std(&g_ratios);

    Ok(json!({
        "mode": "psd_density",
        "source": "waveform_csv",
        "labeled": has_labels,
        "uploaded_pulses": parsed.len(),
        "baseline_samples": req.baseline_samples,
        "short_gate": req.short_gate,
        "split_ratio": split,
        "histogram": {
            "width": w,
            "height": h,
            "e_edges": (0..=req.e_bins).map(|i| e_lo + i as f64 * e_width).collect::<Vec<_>>(),
            "ratio_edges": (0..=req.ratio_bins).map(|i| i as f64 * r_width).collect::<Vec<_>>(),
            "neutron": n_counts,
            "gamma": g_counts,
        },
        "classes": {
            "neutron": { "source": "uploaded_csv", "events": n_pairs.len(), "mean_ratio": n_mu, "std_ratio": n_sd },
            "gamma": { "source": "uploaded_csv", "events": g_pairs.len(), "mean_ratio": g_mu, "std_ratio": g_sd },
        },
        "fom": fom,
        "seed": req.seed,
    }))
}

/// `POST /api/neutron`: validate, run, serialize. `Err((status, message))`
/// maps to the server error contract (`df_core::error_body`).
pub fn handle(body: &str) -> Result<Value, (u16, String)> {
    let raw: Value =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    if !raw.is_object() {
        return Err((400u16, "bad request body: expected JSON object".to_string()));
    }
    let req: NeutronRequest =
        serde_json::from_value(raw).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;
    match req.mode.as_str() {
        "psd_density" => run_psd_density(&req),
        "fom" => run_fom(&req),
        "moderator_scan" => run_moderator_scan(&req),
        "waveform_csv" => run_waveform_csv(&req),
        _ => unreachable!("mode validated in validate()"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_bad_fields_per_mode() {
        let mut req = NeutronRequest {
            mode: "zz".into(),
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = NeutronRequest {
            mode: "psd_density".into(),
            events: 0,
            ..Default::default()
        };
        assert!(validate(&req).is_err());
        req = NeutronRequest {
            mode: "psd_density".into(),
            noise_sigma: f64::NAN,
            ..Default::default()
        };
        assert!(validate(&req).is_err());
        req = NeutronRequest {
            mode: "psd_density".into(),
            e_min_mev: 0.0,
            ..Default::default()
        };
        assert!(validate(&req).is_err());
        req = NeutronRequest {
            mode: "psd_density".into(),
            e_bins: 3,
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = NeutronRequest {
            mode: "fom".into(),
            neutron_values: vec![f64::NAN; MAX_FOM_VALUES + 1],
            ..Default::default()
        };
        assert!(validate(&req).is_err());

        req = NeutronRequest {
            mode: "moderator_scan".into(),
            material: "lead".into(),
            ..Default::default()
        };
        assert!(validate(&req).is_err());
        req = NeutronRequest {
            mode: "moderator_scan".into(),
            material: "custom".into(),
            sigma_s: 0.0,
            ..Default::default()
        };
        assert!(validate(&req).is_err());
        req = NeutronRequest {
            mode: "moderator_scan".into(),
            d_points: 1,
            ..Default::default()
        };
        assert!(validate(&req).is_err());
        req = NeutronRequest {
            mode: "moderator_scan".into(),
            e0_mev: 0.0,
            ..Default::default()
        };
        assert!(validate(&req).is_err());
    }

    #[test]
    fn mean_std_empty_is_safe() {
        assert_eq!(mean_std(&[]), (0.0, 0.0));
        let (mu, sd) = mean_std(&[2.0, 4.0]);
        assert_eq!(mu, 3.0);
        assert!((sd - std::f64::consts::SQRT_2).abs() < 1e-12);
    }

    #[test]
    fn handle_runs_all_three_modes_and_rejects_bad_json() {
        for bad in ["{", "[]", "null", "123", "true", "\"str\""] {
            assert_eq!(handle(bad).unwrap_err().0, 400, "bad={bad}");
        }
        assert_eq!(handle(r#"{"mode":"zz"}"#).unwrap_err().0, 422);

        let psd_out =
            handle(r#"{"mode":"psd_density","events":100,"e_bins":8,"ratio_bins":8,"seed":7}"#)
                .expect("psd_density ok");
        assert_eq!(psd_out["mode"], "psd_density");
        assert_eq!(
            psd_out["histogram"]["neutron"].as_array().unwrap().len(),
            64
        );

        let fom_out = handle(
            r#"{"mode":"fom","neutron_values":[0.4,0.45,0.5],"gamma_values":[0.1,0.12,0.14]}"#,
        )
        .expect("fom ok");
        assert_eq!(fom_out["mode"], "fom");
        assert!(fom_out["fom"].as_f64().unwrap() > 0.0);

        let scan_out =
            handle(r#"{"mode":"moderator_scan","material":"hdpe","d_points":5,"seed":7}"#)
                .expect("moderator_scan ok");
        assert_eq!(scan_out["mode"], "moderator_scan");
        assert_eq!(scan_out["rows"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn waveform_csv_computes_real_psd_map_and_rejects_bad_input() {
        // Build 12 gamma pulses (fast decay) + 12 neutron pulses (slower tail) with baseline offset
        let mut csv =
            String::from("# waveform pulses (negative-going PMT polarity, baseline=100)\n");
        for k in 0..12 {
            let amp = 50.0 + (k as f64) * 5.0;
            let mut row = Vec::new();
            for t in 0..64 {
                let v = if t < 10 {
                    100.0
                } else {
                    100.0 - amp * (-((t - 10) as f64) / 4.0).exp()
                };
                row.push(format!("{v:.3}"));
            }
            csv.push_str(&row.join(","));
            csv.push('\n');
        }
        for k in 0..12 {
            let amp = 50.0 + (k as f64) * 5.0;
            let mut row = Vec::new();
            for t in 0..64 {
                let v = if t < 10 {
                    100.0
                } else {
                    let dt = (t - 10) as f64;
                    100.0 - amp * (0.55 * (-dt / 4.0).exp() + 0.45 * (-dt / 22.0).exp())
                };
                row.push(format!("{v:.3}"));
            }
            csv.push_str(&row.join(","));
            csv.push('\n');
        }
        let body = serde_json::to_string(&json!({
            "mode": "waveform_csv",
            "waveform_csv": csv,
            "baseline_samples": 8,
            "short_gate": 10,
            "e_bins": 12,
            "ratio_bins": 12
        }))
        .unwrap();
        let out = handle(&body).expect("waveform_csv should succeed");
        assert_eq!(out["mode"], "psd_density");
        assert_eq!(out["source"], "waveform_csv");
        assert_eq!(out["uploaded_pulses"], 24);
        assert!(
            out["fom"].as_f64().unwrap() > 1.5,
            "cleanly separated fast/slow waveforms must have FoM > 1.5, got {}",
            out["fom"]
        );
        assert!(handle(r#"{"mode":"waveform_csv","waveform_csv":""}"#).is_err());
        assert!(handle(r#"{"mode":"waveform_csv","waveform_csv":"1,2,3,4\n"}"#).is_err());
    }
}
