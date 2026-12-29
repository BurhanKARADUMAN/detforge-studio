//! HTTP API adapter for the UQ.1 uncertainty budget core (`df-opt`) and its bridge
//! to `/api/resolution-budget` (`df-academic`).
//!
//! Exposes:
//! - `POST /api/uncertainty-budget`: decomposes total uncertainty of an observable
//!   (`energy_fwhm`, `lce`, `ctr`, `efficiency`, or `linear` / custom) into statistical
//!   and Sobol-ranked input-parameter components with provenance labels
//!   (`"veri sayfası"`, `"kullanıcı"`, `"varsayım"`).
//! - Bridge helper used by `POST /api/resolution-budget` so optional parameter
//!   uncertainties can be propagated directly through the Knoll quadrature resolution
//!   model without breaking existing `/api/resolution-budget` callers.

use df_academic::{compute_resolution_budget, ResolutionBudget, ResolutionBudgetRequest};
use df_opt::{
    compute_uncertainty_budget, InputDistribution, InputParameter, ObservableKind, Sampling,
    StatisticalUncertainty, UncertaintyBudget, UncertaintyBudgetConfig, UncertaintySource,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};

const ELEM_CHARGE_C: f64 = 1.602_176_634e-19;
const FWHM_FACTOR: f64 = 2.354_820_045;
const MIN_SAMPLES: usize = 2;
const MAX_SAMPLES: usize = 16_384;
const MAX_PARAMS: usize = 64;

/// JSON input for one uncertain parameter.
#[derive(Debug, Clone, Deserialize)]
pub struct ParameterUncertaintyDto {
    pub name: String,
    #[serde(default)]
    pub unit: String,
    pub nominal: f64,
    /// 1-sigma standard uncertainty when `distribution` is `"normal"` (default).
    #[serde(default)]
    pub sigma: Option<f64>,
    /// Half-width when `distribution` is `"uniform"` or `"triangular"`.
    #[serde(default)]
    pub half_width: Option<f64>,
    /// `"normal"` (default) | `"uniform"` | `"triangular"`.
    #[serde(default)]
    pub distribution: Option<String>,
    /// Provenance: `"veri sayfası"`/`"datasheet"`, `"kullanıcı"`/`"user"`,
    /// `"varsayım"`/`"assumption"`. Omitted, null, or blank -> `"varsayım"`.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub source_note: Option<String>,
    /// Linear slope (used by `model = "linear"`, defaults to `1.0`).
    #[serde(default)]
    pub coefficient: Option<f64>,
}

/// JSON request for `POST /api/uncertainty-budget`.
#[derive(Debug, Clone, Deserialize)]
pub struct UncertaintyBudgetRequestDto {
    /// `"energy_fwhm"` | `"lce"` | `"ctr"` | `"efficiency"` | custom name.
    pub observable: String,
    #[serde(default)]
    pub unit: Option<String>,
    /// Forward model: `"resolution_budget"` | `"lce"` | `"ctr"` | `"efficiency"` | `"linear"`.
    /// Defaults to matching `observable`.
    #[serde(default)]
    pub model: Option<String>,
    /// Additive constant `b` for `"linear"` model (`y = offset + sum_i c_i * x_i`).
    #[serde(default)]
    pub offset: Option<f64>,
    /// Base Knoll resolution budget inputs when using `model = "resolution_budget"`.
    #[serde(default)]
    pub resolution_budget: Option<ResolutionBudgetRequest>,
    /// Direct 1-sigma statistical uncertainty in observable units.
    #[serde(default)]
    pub statistical_sigma: Option<f64>,
    #[serde(default)]
    pub statistical_note: Option<String>,
    /// Optional event/photon count to derive statistical uncertainty when `statistical_sigma` is omitted.
    #[serde(default)]
    pub statistical_counts: Option<u64>,
    #[serde(default)]
    pub parameters: Vec<ParameterUncertaintyDto>,
    #[serde(default)]
    pub n_samples: Option<usize>,
    #[serde(default)]
    pub seed: Option<u64>,
    /// `"sobol"` (default) | `"lhs"` | `"mcm"`.
    #[serde(default)]
    pub sampling: Option<String>,
    /// Optional input correlation in `[0, 1)`.
    #[serde(default)]
    pub rho: Option<f64>,
}

/// Backward-compatible request wrapper for `POST /api/resolution-budget`.
#[derive(Debug, Clone, Deserialize)]
pub struct ResolutionBudgetApiRequest {
    #[serde(flatten)]
    pub base: ResolutionBudgetRequest,
    /// Optional uncertain parameters to propagate through the resolution model.
    #[serde(default)]
    pub parameter_uncertainties: Option<Vec<ParameterUncertaintyDto>>,
    /// Optional 1-sigma statistical uncertainty of the FWHM measurement/fit (%).
    #[serde(default)]
    pub statistical_sigma_pct: Option<f64>,
    #[serde(default)]
    pub statistical_counts: Option<u64>,
    #[serde(default)]
    pub n_samples: Option<usize>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub sampling: Option<String>,
    #[serde(default)]
    pub rho: Option<f64>,
}

/// Backward-compatible response wrapper for `POST /api/resolution-budget`.
#[derive(Debug, Clone, Serialize)]
pub struct ResolutionBudgetApiResponse {
    #[serde(flatten)]
    pub budget: ResolutionBudget,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uncertainty_budget: Option<UncertaintyBudgetDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatisticalContributionDto {
    pub sigma: f64,
    pub variance: f64,
    pub share_of_total_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParameterContributionDto {
    pub rank: usize,
    pub input_index: usize,
    pub name: String,
    pub unit: String,
    pub nominal: f64,
    pub input_sigma: f64,
    pub distribution: &'static str,
    pub source: &'static str,
    pub source_label_tr: &'static str,
    pub source_label_en: &'static str,
    pub source_was_assumed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_note: Option<String>,
    pub sobol_first: f64,
    pub sobol_total: f64,
    pub variance: f64,
    pub sigma: f64,
    pub share_of_parameter_pct: f64,
    pub share_of_total_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UncertaintyBudgetDto {
    pub observable: String,
    pub observable_label_tr: String,
    pub observable_label_en: String,
    pub unit: String,
    pub nominal: f64,
    pub mean: f64,
    pub total_sigma: f64,
    pub total_variance: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_total_pct: Option<f64>,
    pub statistical: StatisticalContributionDto,
    pub parameter_sigma: f64,
    pub parameter_variance: f64,
    pub parameter_share_of_total_pct: f64,
    pub sobol_total_sum: f64,
    pub ci68: [f64; 2],
    pub ci95: [f64; 2],
    pub parameter_ci68: [f64; 2],
    pub parameter_ci95: [f64; 2],
    pub parameters: Vec<ParameterContributionDto>,
    pub dominant_contributor: String,
    pub assumption_count: usize,
    pub unspecified_source_count: usize,
    pub n_samples: usize,
    pub sampling: &'static str,
    pub rho: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_budget: Option<ResolutionBudget>,
}

fn sampling_str(s: Sampling) -> &'static str {
    match s {
        Sampling::Mcm => "mcm",
        Sampling::Lhs => "lhs",
        Sampling::Sobol => "sobol",
    }
}

fn to_dto(
    b: UncertaintyBudget,
    resolution_budget: Option<ResolutionBudget>,
) -> UncertaintyBudgetDto {
    let observable_key = b.observable.key().to_string();
    let observable_label_tr = b.observable.label_tr().to_string();
    let observable_label_en = b.observable.label_en().to_string();
    UncertaintyBudgetDto {
        observable: observable_key,
        observable_label_tr,
        observable_label_en,
        unit: b.unit,
        nominal: b.nominal,
        mean: b.mean,
        total_sigma: b.total_sigma,
        total_variance: b.total_variance,
        relative_total_pct: b.relative_total_pct,
        statistical: StatisticalContributionDto {
            sigma: b.statistical.sigma,
            variance: b.statistical.variance,
            share_of_total_pct: b.statistical.share_of_total_pct,
            note: b.statistical.note,
        },
        parameter_sigma: b.parameter_sigma,
        parameter_variance: b.parameter_variance,
        parameter_share_of_total_pct: b.parameter_share_of_total_pct,
        sobol_total_sum: b.sobol_total_sum,
        ci68: [b.ci.lower68, b.ci.upper68],
        ci95: [b.ci.lower95, b.ci.upper95],
        parameter_ci68: [b.parameter_ci.lower68, b.parameter_ci.upper68],
        parameter_ci95: [b.parameter_ci.lower95, b.parameter_ci.upper95],
        parameters: b
            .parameters
            .into_iter()
            .map(|p| ParameterContributionDto {
                rank: p.rank,
                input_index: p.input_index,
                name: p.name,
                unit: p.unit,
                nominal: p.nominal,
                input_sigma: p.input_sigma,
                distribution: p.distribution.kind_str(),
                source: p.source_label_en,
                source_label_tr: p.source_label_tr,
                source_label_en: p.source_label_en,
                source_was_assumed: p.source_was_assumed,
                source_note: p.source_note,
                sobol_first: p.sobol_first,
                sobol_total: p.sobol_total,
                variance: p.variance,
                sigma: p.sigma,
                share_of_parameter_pct: p.share_of_parameter_pct,
                share_of_total_pct: p.share_of_total_pct,
            })
            .collect(),
        dominant_contributor: b.dominant_contributor,
        assumption_count: b.assumption_count,
        unspecified_source_count: b.unspecified_source_count,
        n_samples: b.n_samples,
        sampling: sampling_str(b.sampling),
        rho: b.rho,
        warnings: b.warnings,
        resolution_budget,
    }
}

fn parse_sampling(raw: Option<&str>) -> Result<Sampling, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("sobol") => Ok(Sampling::Sobol),
        Some("lhs") => Ok(Sampling::Lhs),
        Some("mcm") | Some("mc") => Ok(Sampling::Mcm),
        Some(other) => Err(format!(
            "invalid sampling '{other}': expected 'sobol', 'lhs', or 'mcm'"
        )),
    }
}

fn parse_config(
    n_samples: Option<usize>,
    seed: Option<u64>,
    sampling: Option<&str>,
    rho: Option<f64>,
) -> Result<UncertaintyBudgetConfig, String> {
    let n = n_samples.unwrap_or(4096);
    if !(MIN_SAMPLES..=MAX_SAMPLES).contains(&n) {
        return Err(format!(
            "n_samples must be in [{MIN_SAMPLES}, {MAX_SAMPLES}], got {n}"
        ));
    }
    let sampling = parse_sampling(sampling)?;
    let rho = rho.unwrap_or(0.0);
    if !rho.is_finite() || !(0.0..1.0).contains(&rho) {
        return Err("rho must be finite and in [0, 1)".to_string());
    }
    Ok(UncertaintyBudgetConfig {
        n_samples: n,
        seed: seed.unwrap_or(2026),
        sampling,
        rho,
    })
}

fn parse_parameters(dtos: &[ParameterUncertaintyDto]) -> Result<Vec<InputParameter>, String> {
    if dtos.len() > MAX_PARAMS {
        return Err(format!(
            "at most {MAX_PARAMS} uncertain parameters supported"
        ));
    }
    let mut out = Vec::with_capacity(dtos.len());
    for d in dtos {
        let name = d.name.trim();
        if name.is_empty() {
            return Err("parameter name must not be empty".to_string());
        }
        if !d.nominal.is_finite() {
            return Err(format!("parameter '{name}' nominal must be finite"));
        }
        let dist_kind = d
            .distribution
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("normal")
            .to_ascii_lowercase();
        let distribution = match dist_kind.as_str() {
            "normal" | "gaussian" => {
                let sigma = d
                    .sigma
                    .ok_or_else(|| format!("parameter '{name}' (normal) requires 'sigma'"))?;
                if !sigma.is_finite() || sigma < 0.0 {
                    return Err(format!("parameter '{name}' sigma must be finite and >= 0"));
                }
                InputDistribution::Normal { sigma }
            }
            "uniform" | "rectangular" => {
                let hw = d
                    .half_width
                    .or_else(|| d.sigma.map(|s| s * 3.0_f64.sqrt()))
                    .ok_or_else(|| {
                        format!("parameter '{name}' (uniform) requires 'half_width' or 'sigma'")
                    })?;
                if !hw.is_finite() || hw < 0.0 {
                    return Err(format!(
                        "parameter '{name}' half_width must be finite and >= 0"
                    ));
                }
                InputDistribution::Uniform { half_width: hw }
            }
            "triangular" => {
                let hw = d
                    .half_width
                    .or_else(|| d.sigma.map(|s| s * 6.0_f64.sqrt()))
                    .ok_or_else(|| {
                        format!("parameter '{name}' (triangular) requires 'half_width' or 'sigma'")
                    })?;
                if !hw.is_finite() || hw < 0.0 {
                    return Err(format!(
                        "parameter '{name}' half_width must be finite and >= 0"
                    ));
                }
                InputDistribution::Triangular { half_width: hw }
            }
            other => {
                return Err(format!(
                    "parameter '{name}' invalid distribution '{other}': expected normal, uniform, or triangular"
                ));
            }
        };

        let raw_source = d.source.as_deref().map(str::trim).filter(|s| !s.is_empty());
        // None left as None so df-opt explicitly marks `source_was_assumed = true` ("varsayım").
        let source = raw_source
            .map(|s| UncertaintySource::parse(Some(s)).map_err(|e| e.to_string()))
            .transpose()?;
        let source_note = d
            .source_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        out.push(InputParameter {
            name: name.to_string(),
            unit: d.unit.trim().to_string(),
            nominal: d.nominal,
            distribution,
            source,
            source_note,
        });
    }
    Ok(out)
}

/// Tracks physical lower-bound clamps during Monte Carlo / Sobol evaluation of
/// `eval_resolution_forward` so truncated input tails are surfaced in `warnings`.
#[derive(Default)]
struct ResolutionClampStats {
    total_evals: AtomicUsize,
    sensor_gain: AtomicUsize,
    excess_noise_factor: AtomicUsize,
    mean_charge_pc: AtomicUsize,
    photopeak_mv: AtomicUsize,
    baseline_noise_rms_mv: AtomicUsize,
    r_intrinsic_pct: AtomicUsize,
}

impl ResolutionClampStats {
    fn warning_message(&self) -> Option<String> {
        let total = self.total_evals.load(Ordering::Relaxed);
        if total == 0 {
            return None;
        }
        let items = [
            (
                "excess_noise_factor (< 1.0)",
                self.excess_noise_factor.load(Ordering::Relaxed),
            ),
            (
                "sensor_gain (< 1.0)",
                self.sensor_gain.load(Ordering::Relaxed),
            ),
            (
                "mean_charge_pc (< 1e-3)",
                self.mean_charge_pc.load(Ordering::Relaxed),
            ),
            (
                "photopeak_mv (<= 1e-3)",
                self.photopeak_mv.load(Ordering::Relaxed),
            ),
            (
                "baseline_noise_rms_mv (< 0.0)",
                self.baseline_noise_rms_mv.load(Ordering::Relaxed),
            ),
            (
                "r_intrinsic_pct (< 0.0)",
                self.r_intrinsic_pct.load(Ordering::Relaxed),
            ),
        ];
        let clamped: Vec<String> = items
            .into_iter()
            .filter(|&(_, count)| count > 0)
            .map(|(label, count)| format!("{label}: {count}/{total}"))
            .collect();
        if clamped.is_empty() {
            return None;
        }
        Some(format!(
            "Physical lower-bound clamping occurred in resolution_budget ({}); clamped samples truncate the distribution and may underestimate variance (consider a bounded uniform/triangular distribution or smaller sigma).",
            clamped.join(", ")
        ))
    }
}

/// Forward Knoll resolution formula anchored on `df_academic::compute_resolution_budget`.
fn eval_resolution_forward(
    base: &ResolutionBudgetRequest,
    base_intrinsic_pct: f64,
    names: &[String],
    x: &[f64],
    clamp_stats: &ResolutionClampStats,
) -> f64 {
    clamp_stats.total_evals.fetch_add(1, Ordering::Relaxed);
    let mut photopeak_mv = base.photopeak_mv;
    let mut baseline_noise_rms_mv = base.baseline_noise_rms_mv;
    let mut mean_charge_pc = base.mean_charge_pc;
    let mut sensor_gain = base.sensor_gain;
    let mut excess_noise_factor = base.excess_noise_factor;
    let mut r_intr = base_intrinsic_pct;

    for (name, &val) in names.iter().zip(x.iter()) {
        match name.as_str() {
            "photopeak_mv" => photopeak_mv = val,
            "baseline_noise_rms_mv" => baseline_noise_rms_mv = val,
            "mean_charge_pc" => mean_charge_pc = val,
            "sensor_gain" => sensor_gain = val,
            "excess_noise_factor" => excess_noise_factor = val,
            "r_intrinsic_pct" => r_intr = val,
            _ => {}
        }
    }

    if sensor_gain < 1.0 {
        clamp_stats.sensor_gain.fetch_add(1, Ordering::Relaxed);
    }
    if excess_noise_factor < 1.0 {
        clamp_stats
            .excess_noise_factor
            .fetch_add(1, Ordering::Relaxed);
    }
    if mean_charge_pc < 1e-3 {
        clamp_stats.mean_charge_pc.fetch_add(1, Ordering::Relaxed);
    }
    if photopeak_mv <= 1e-3 {
        clamp_stats.photopeak_mv.fetch_add(1, Ordering::Relaxed);
    }
    if baseline_noise_rms_mv < 0.0 {
        clamp_stats
            .baseline_noise_rms_mv
            .fetch_add(1, Ordering::Relaxed);
    }
    if r_intr < 0.0 {
        clamp_stats.r_intrinsic_pct.fetch_add(1, Ordering::Relaxed);
    }

    let gain = sensor_gain.max(1.0);
    let enf = excess_noise_factor.max(1.0);
    let n_pe = ((mean_charge_pc.max(1e-3) * 1e-12) / (ELEM_CHARGE_C * gain)).max(1.0);
    let r_stat = (FWHM_FACTOR / n_pe.sqrt()) * 100.0;
    let r_enf = (FWHM_FACTOR * ((enf - 1.0) / n_pe).sqrt()) * 100.0;
    let r_elec = if photopeak_mv > 1e-3 {
        (FWHM_FACTOR * baseline_noise_rms_mv.max(0.0) / photopeak_mv) * 100.0
    } else {
        0.0
    };
    let r_intr = r_intr.max(0.0);
    (r_stat * r_stat + r_enf * r_enf + r_elec * r_elec + r_intr * r_intr).sqrt()
}

fn validate_param_names(
    names: &[String],
    allowed: &[&str],
    model_name: &str,
) -> Result<(), String> {
    for n in names {
        if !allowed.contains(&n.as_str()) {
            return Err(format!(
                "unknown parameter '{n}' for model '{model_name}'; supported: {}",
                allowed.join(", ")
            ));
        }
    }
    Ok(())
}

fn resolve_statistical(
    obs: &ObservableKind,
    nominal_est: f64,
    unit: &str,
    sigma: Option<f64>,
    counts: Option<u64>,
    note: Option<&str>,
) -> Result<StatisticalUncertainty, String> {
    if let Some(s) = sigma {
        if !s.is_finite() || s < 0.0 {
            return Err("statistical_sigma must be finite and >= 0".to_string());
        }
        return Ok(match note.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => StatisticalUncertainty::with_note(s, n),
            None => StatisticalUncertainty::new(s),
        });
    }
    if let Some(n) = counts {
        let mut st = match obs {
            ObservableKind::EnergyFwhm | ObservableKind::Ctr => {
                StatisticalUncertainty::from_fwhm_counts(nominal_est.abs(), n)
            }
            ObservableKind::Lce | ObservableKind::Efficiency => {
                let scale = if unit == "%" { 100.0 } else { 1.0 };
                let frac = (nominal_est / scale).clamp(0.0, 1.0);
                StatisticalUncertainty::from_binomial_trials(frac, n, scale)
            }
            ObservableKind::Custom(_) => {
                StatisticalUncertainty::from_poisson_counts(nominal_est, n)
            }
        }
        .map_err(|e| e.to_string())?;
        if let Some(custom_note) = note.map(str::trim).filter(|s| !s.is_empty()) {
            st.note = Some(custom_note.to_string());
        }
        return Ok(st);
    }
    Ok(StatisticalUncertainty::none())
}

fn validate_resolution_budget_base(base: &ResolutionBudgetRequest) -> Result<(), String> {
    crate::bounds::check_range(
        "total_resolution_pct",
        base.total_resolution_pct,
        0.01,
        1000.0,
        "%",
    )?;
    crate::bounds::check_range("photopeak_mv", base.photopeak_mv, 0.01, 1.0e6, "mV")?;
    crate::bounds::check_range(
        "baseline_noise_rms_mv",
        base.baseline_noise_rms_mv,
        0.0,
        1.0e6,
        "mV",
    )?;
    crate::bounds::check_range("mean_charge_pc", base.mean_charge_pc, 1e-3, 1.0e9, "pC")?;
    crate::bounds::check_range(
        "sensor_gain",
        base.sensor_gain,
        1.0,
        1.0e9,
        "(dimensionless)",
    )?;
    crate::bounds::check_range(
        "excess_noise_factor",
        base.excess_noise_factor,
        1.0,
        100.0,
        "(dimensionless)",
    )?;
    Ok(())
}

/// Handles `POST /api/resolution-budget`, preserving exact backward compatibility when
/// `parameter_uncertainties` and `statistical_sigma_pct` / `statistical_counts` are omitted.
pub fn handle_resolution_budget_api(body: &[u8]) -> Result<ResolutionBudgetApiResponse, String> {
    let req: ResolutionBudgetApiRequest = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/resolution-budget JSON: {e}"))?;
    validate_resolution_budget_base(&req.base)?;
    let base_budget = compute_resolution_budget(&req.base);

    let has_uq = req.parameter_uncertainties.is_some()
        || req.statistical_sigma_pct.is_some()
        || req.statistical_counts.is_some();
    if !has_uq {
        return Ok(ResolutionBudgetApiResponse {
            budget: base_budget,
            uncertainty_budget: None,
        });
    }

    let param_dtos = req.parameter_uncertainties.unwrap_or_default();
    let params = parse_parameters(&param_dtos)?;
    let names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
    validate_param_names(
        &names,
        &[
            "photopeak_mv",
            "baseline_noise_rms_mv",
            "mean_charge_pc",
            "sensor_gain",
            "excess_noise_factor",
            "r_intrinsic_pct",
        ],
        "resolution_budget",
    )?;
    let cfg = parse_config(req.n_samples, req.seed, req.sampling.as_deref(), req.rho)?;
    let stat = resolve_statistical(
        &ObservableKind::EnergyFwhm,
        base_budget.r_total_pct,
        "%",
        req.statistical_sigma_pct,
        req.statistical_counts,
        None,
    )?;
    let base_intr = base_budget.r_intrinsic_pct;
    let clamp_stats = ResolutionClampStats::default();
    let mut uq = compute_uncertainty_budget(
        ObservableKind::EnergyFwhm,
        Some("%"),
        &params,
        stat,
        cfg,
        |x| eval_resolution_forward(&req.base, base_intr, &names, x, &clamp_stats),
    )
    .map_err(|e| e.to_string())?;
    if let Some(msg) = clamp_stats.warning_message() {
        uq.warnings.push(msg);
    }

    Ok(ResolutionBudgetApiResponse {
        budget: base_budget,
        uncertainty_budget: Some(to_dto(uq, None)),
    })
}

/// Handles `POST /api/uncertainty-budget`.
pub fn handle_uncertainty_budget(body: &[u8]) -> Result<UncertaintyBudgetDto, String> {
    let req: UncertaintyBudgetRequestDto = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/uncertainty-budget JSON: {e}"))?;
    let obs = ObservableKind::parse(&req.observable).map_err(|e| e.to_string())?;
    let unit = req
        .unit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| obs.default_unit())
        .to_string();
    let cfg = parse_config(req.n_samples, req.seed, req.sampling.as_deref(), req.rho)?;
    let params = parse_parameters(&req.parameters)?;
    let names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();

    let model_kind = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| match obs {
            ObservableKind::EnergyFwhm => "resolution_budget".to_string(),
            ObservableKind::Lce => "lce".to_string(),
            ObservableKind::Ctr => "ctr".to_string(),
            ObservableKind::Efficiency => "efficiency".to_string(),
            ObservableKind::Custom(_) => "linear".to_string(),
        });

    match model_kind.as_str() {
        "linear" => {
            let offset = req.offset.unwrap_or(0.0);
            if !offset.is_finite() {
                return Err("offset must be finite".to_string());
            }
            let mut coeffs = Vec::with_capacity(req.parameters.len());
            for d in &req.parameters {
                let c = d.coefficient.unwrap_or(1.0);
                if !c.is_finite() {
                    return Err(format!("parameter '{}' coefficient must be finite", d.name));
                }
                coeffs.push(c);
            }
            let nominal_est: f64 = offset
                + coeffs
                    .iter()
                    .zip(params.iter())
                    .map(|(&c, p)| c * p.nominal)
                    .sum::<f64>();
            let stat = resolve_statistical(
                &obs,
                nominal_est,
                &unit,
                req.statistical_sigma,
                req.statistical_counts,
                req.statistical_note.as_deref(),
            )?;
            let uq = compute_uncertainty_budget(obs, Some(&unit), &params, stat, cfg, |x| {
                offset
                    + coeffs
                        .iter()
                        .zip(x.iter())
                        .map(|(&c, &v)| c * v)
                        .sum::<f64>()
            })
            .map_err(|e| e.to_string())?;
            Ok(to_dto(uq, None))
        }
        "resolution_budget" => {
            let base_req = req.resolution_budget.ok_or_else(|| {
                "model 'resolution_budget' requires 'resolution_budget' object".to_string()
            })?;
            validate_resolution_budget_base(&base_req)?;
            validate_param_names(
                &names,
                &[
                    "photopeak_mv",
                    "baseline_noise_rms_mv",
                    "mean_charge_pc",
                    "sensor_gain",
                    "excess_noise_factor",
                    "r_intrinsic_pct",
                ],
                "resolution_budget",
            )?;
            let rb = compute_resolution_budget(&base_req);
            let stat = resolve_statistical(
                &obs,
                rb.r_total_pct,
                &unit,
                req.statistical_sigma,
                req.statistical_counts,
                req.statistical_note.as_deref(),
            )?;
            let intr = rb.r_intrinsic_pct;
            let clamp_stats = ResolutionClampStats::default();
            let mut uq = compute_uncertainty_budget(obs, Some(&unit), &params, stat, cfg, |x| {
                eval_resolution_forward(&base_req, intr, &names, x, &clamp_stats)
            })
            .map_err(|e| e.to_string())?;
            if let Some(msg) = clamp_stats.warning_message() {
                uq.warnings.push(msg);
            }
            Ok(to_dto(uq, Some(rb)))
        }
        "lce" => {
            validate_param_names(
                &names,
                &[
                    "coupling_eff",
                    "reflectivity",
                    "area_fraction",
                    "length_mm",
                    "atten_length_mm",
                ],
                "lce",
            )?;
            let eval_lce = |x: &[f64]| -> f64 {
                let mut coupling = 0.88_f64;
                let mut refl = 0.94_f64;
                let mut area = 1.0_f64;
                let mut len = 20.0_f64;
                let mut atten = 400.0_f64;
                for (name, &v) in names.iter().zip(x.iter()) {
                    match name.as_str() {
                        "coupling_eff" => coupling = v,
                        "reflectivity" => refl = v,
                        "area_fraction" => area = v,
                        "length_mm" => len = v,
                        "atten_length_mm" => atten = v,
                        _ => {}
                    }
                }
                let raw = coupling.clamp(0.0, 1.0)
                    * refl.clamp(0.0, 1.0)
                    * area.clamp(0.0, 1.0)
                    * (-len.max(0.0) / atten.max(1e-3)).exp();
                if unit == "%" {
                    raw * 100.0
                } else {
                    raw
                }
            };
            let nom_vec: Vec<f64> = params.iter().map(|p| p.nominal).collect();
            let stat = resolve_statistical(
                &obs,
                eval_lce(&nom_vec),
                &unit,
                req.statistical_sigma,
                req.statistical_counts,
                req.statistical_note.as_deref(),
            )?;
            let uq = compute_uncertainty_budget(obs, Some(&unit), &params, stat, cfg, eval_lce)
                .map_err(|e| e.to_string())?;
            Ok(to_dto(uq, None))
        }
        "ctr" => {
            validate_param_names(
                &names,
                &[
                    "n_pe",
                    "tau_rise_ns",
                    "tau_decay_ns",
                    "sptr_ps",
                    "elec_jitter_ps",
                ],
                "ctr",
            )?;
            let eval_ctr = |x: &[f64]| -> f64 {
                let mut n_pe = 1500.0_f64;
                let mut tau_rise_ns = 0.07_f64;
                let mut tau_decay_ns = 40.0_f64;
                let mut sptr_ps = 90.0_f64;
                let mut elec_ps = 30.0_f64;
                for (name, &v) in names.iter().zip(x.iter()) {
                    match name.as_str() {
                        "n_pe" => n_pe = v,
                        "tau_rise_ns" => tau_rise_ns = v,
                        "tau_decay_ns" => tau_decay_ns = v,
                        "sptr_ps" => sptr_ps = v,
                        "elec_jitter_ps" => elec_ps = v,
                        _ => {}
                    }
                }
                let n = n_pe.max(1.0);
                let s_phot = 1000.0 * (tau_rise_ns.max(1e-4) * tau_decay_ns.max(1e-4) / n).sqrt();
                let s_sptr = sptr_ps.max(0.0) / n.sqrt();
                let s_elec = elec_ps.max(0.0);
                FWHM_FACTOR * (2.0 * (s_phot * s_phot + s_sptr * s_sptr + s_elec * s_elec)).sqrt()
            };
            let nom_vec: Vec<f64> = params.iter().map(|p| p.nominal).collect();
            let stat = resolve_statistical(
                &obs,
                eval_ctr(&nom_vec),
                &unit,
                req.statistical_sigma,
                req.statistical_counts,
                req.statistical_note.as_deref(),
            )?;
            let uq = compute_uncertainty_budget(obs, Some(&unit), &params, stat, cfg, eval_ctr)
                .map_err(|e| e.to_string())?;
            Ok(to_dto(uq, None))
        }
        "efficiency" => {
            validate_param_names(
                &names,
                &[
                    "geom_eff",
                    "mu_per_cm",
                    "thickness_cm",
                    "photofraction",
                    "live_fraction",
                ],
                "efficiency",
            )?;
            let eval_eff = |x: &[f64]| -> f64 {
                let mut geom = 0.25_f64;
                let mut mu = 0.87_f64;
                let mut thick = 2.0_f64;
                let mut pf = 1.0_f64;
                let mut live = 1.0_f64;
                for (name, &v) in names.iter().zip(x.iter()) {
                    match name.as_str() {
                        "geom_eff" => geom = v,
                        "mu_per_cm" => mu = v,
                        "thickness_cm" => thick = v,
                        "photofraction" => pf = v,
                        "live_fraction" => live = v,
                        _ => {}
                    }
                }
                let raw = geom.clamp(0.0, 1.0)
                    * (1.0 - (-mu.max(0.0) * thick.max(0.0)).exp())
                    * pf.clamp(0.0, 1.0)
                    * live.clamp(0.0, 1.0);
                if unit == "%" {
                    raw * 100.0
                } else {
                    raw
                }
            };
            let nom_vec: Vec<f64> = params.iter().map(|p| p.nominal).collect();
            let stat = resolve_statistical(
                &obs,
                eval_eff(&nom_vec),
                &unit,
                req.statistical_sigma,
                req.statistical_counts,
                req.statistical_note.as_deref(),
            )?;
            let uq = compute_uncertainty_budget(obs, Some(&unit), &params, stat, cfg, eval_eff)
                .map_err(|e| e.to_string())?;
            Ok(to_dto(uq, None))
        }
        other => Err(format!(
            "unknown model '{other}': expected resolution_budget, lce, ctr, efficiency, or linear"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolution_budget_api_keeps_backward_compatibility_and_supports_uq() {
        // 1. Legacy payload (no UQ fields) returns exact ResolutionBudget without uncertainty_budget.
        let legacy = json!({
            "total_resolution_pct": 6.75,
            "photopeak_mv": 1757.7,
            "baseline_noise_rms_mv": 0.024,
            "mean_charge_pc": 553.95,
            "sensor_gain": 1.7e6,
            "excess_noise_factor": 1.18
        });
        let resp = handle_resolution_budget_api(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(resp.uncertainty_budget.is_none());
        let val = serde_json::to_value(&resp).unwrap();
        assert!(val.get("uncertainty_budget").is_none());
        assert!(val["r_stat_pct"].as_f64().unwrap() > 0.0);

        // 2. Extended payload propagates parameter uncertainties + statistical sigma.
        let enriched = json!({
            "total_resolution_pct": 6.75,
            "photopeak_mv": 1757.7,
            "baseline_noise_rms_mv": 0.024,
            "mean_charge_pc": 553.95,
            "sensor_gain": 1.7e6,
            "excess_noise_factor": 1.18,
            "statistical_sigma_pct": 0.08,
            "n_samples": 2048,
            "parameter_uncertainties": [
                { "name": "sensor_gain", "nominal": 1.7e6, "sigma": 1.7e5, "source": "veri sayfası" },
                { "name": "excess_noise_factor", "nominal": 1.18, "sigma": 0.04 },
                { "name": "r_intrinsic_pct", "nominal": 4.2, "sigma": 0.3, "source": "kullanıcı" }
            ]
        });
        let resp2 = handle_resolution_budget_api(&serde_json::to_vec(&enriched).unwrap()).unwrap();
        let uq = resp2
            .uncertainty_budget
            .expect("uncertainty_budget expected");
        assert_eq!(uq.observable, "energy_fwhm");
        assert_eq!(uq.observable_label_tr, "enerji FWHM");
        assert_eq!(uq.parameters.len(), 3);
        assert_eq!(uq.unspecified_source_count, 1);
        let enf = uq
            .parameters
            .iter()
            .find(|p| p.name == "excess_noise_factor")
            .unwrap();
        assert_eq!(enf.source_label_tr, "varsayım");
        assert!(enf.source_was_assumed);
        // Descending Sobol rank order
        assert!(uq.parameters[0].sobol_total >= uq.parameters[1].sobol_total);
        assert!(uq.parameters[1].sobol_total >= uq.parameters[2].sobol_total);
    }

    #[test]
    fn uncertainty_budget_api_linear_analytical_and_observables() {
        // y = 3 * x1 + 1 * x2 + 5; Var(x1)=4 -> 36, Var(x2)=9 -> 9, Var_stat=5 -> Total=50.
        let linear = json!({
            "observable": "y = 3*x1 + x2 + 5",
            "model": "linear",
            "offset": 5.0,
            "statistical_sigma": 5.0_f64.sqrt(),
            "n_samples": 4096,
            "parameters": [
                { "name": "x1", "nominal": 2.0, "sigma": 2.0, "coefficient": 3.0, "source": "datasheet" },
                { "name": "x2", "nominal": 4.0, "sigma": 3.0, "coefficient": 1.0 }
            ]
        });
        let out = handle_uncertainty_budget(&serde_json::to_vec(&linear).unwrap()).unwrap();
        assert!((out.total_variance - 50.0).abs() / 50.0 < 0.02);
        assert_eq!(out.parameters[0].name, "x1");
        assert_eq!(out.parameters[0].source_label_tr, "veri sayfası");
        assert_eq!(out.parameters[1].name, "x2");
        assert_eq!(out.parameters[1].source_label_tr, "varsayım");
        assert!(out.parameters[1].source_was_assumed);

        // LCE, CTR, Efficiency observables all succeed cleanly.
        for req in [
            json!({
                "observable": "lce",
                "statistical_counts": 20000,
                "n_samples": 512,
                "parameters": [
                    { "name": "reflectivity", "nominal": 0.94, "half_width": 0.03, "distribution": "uniform", "source": "veri sayfası" },
                    { "name": "coupling_eff", "nominal": 0.88, "sigma": 0.04 }
                ]
            }),
            json!({
                "observable": "ctr",
                "statistical_counts": 3000,
                "n_samples": 512,
                "parameters": [
                    { "name": "n_pe", "nominal": 1500.0, "sigma": 120.0, "source": "kullanıcı" },
                    { "name": "sptr_ps", "nominal": 90.0, "sigma": 10.0, "source": "veri sayfası" }
                ]
            }),
            json!({
                "observable": "verim",
                "statistical_counts": 10000,
                "n_samples": 512,
                "parameters": [
                    { "name": "geom_eff", "nominal": 0.25, "sigma": 0.02, "source": "kullanıcı" },
                    { "name": "mu_per_cm", "nominal": 0.87, "sigma": 0.015, "source": "veri sayfası" }
                ]
            }),
        ] {
            let r = handle_uncertainty_budget(&serde_json::to_vec(&req).unwrap()).unwrap();
            assert!(r.total_sigma > 0.0);
            let sum_shares = r.statistical.share_of_total_pct
                + r.parameters
                    .iter()
                    .map(|p| p.share_of_total_pct)
                    .sum::<f64>();
            assert!((sum_shares - 100.0).abs() < 1e-6);
        }

        // Invalid inputs rejected cleanly without panic.
        for bad in [
            json!({ "observable": "", "model": "linear" }),
            json!({ "observable": "lce", "n_samples": 1 }),
            json!({ "observable": "lce", "n_samples": 999_999 }),
            json!({ "observable": "lce", "parameters": [{ "name": "unknown_param", "nominal": 1.0, "sigma": 0.1 }] }),
            json!({ "observable": "lce", "parameters": [{ "name": "reflectivity", "nominal": 0.9, "sigma": 0.01, "source": "invalid_src" }] }),
        ] {
            assert!(
                handle_uncertainty_budget(&serde_json::to_vec(&bad).unwrap()).is_err(),
                "expected error for {bad}"
            );
        }
    }

    #[test]
    fn uncertainty_budget_api_emits_sobol_pow2_and_correlated_warnings() {
        // Power-of-two Sobol with rho=0 produces no warnings.
        let pow2_req = json!({
            "observable": "y",
            "model": "linear",
            "sampling": "sobol",
            "n_samples": 1024,
            "parameters": [
                { "name": "x1", "nominal": 1.0, "sigma": 0.5, "source": "user" },
                { "name": "x2", "nominal": 2.0, "sigma": 1.0, "source": "user" }
            ]
        });
        let pow2_out = handle_uncertainty_budget(&serde_json::to_vec(&pow2_req).unwrap()).unwrap();
        assert!(
            pow2_out.warnings.is_empty(),
            "unexpected warnings: {:?}",
            pow2_out.warnings
        );
        let pow2_val = serde_json::to_value(&pow2_out).unwrap();
        assert!(pow2_val.get("warnings").is_none());

        // Non-power-of-two Sobol warns the user with nearest powers of two.
        let non_pow2_req = json!({
            "observable": "y",
            "model": "linear",
            "sampling": "sobol",
            "n_samples": 1000,
            "parameters": [
                { "name": "x1", "nominal": 1.0, "sigma": 0.5, "source": "user" },
                { "name": "x2", "nominal": 2.0, "sigma": 1.0, "source": "user" }
            ]
        });
        let non_pow2_out =
            handle_uncertainty_budget(&serde_json::to_vec(&non_pow2_req).unwrap()).unwrap();
        assert_eq!(non_pow2_out.warnings.len(), 1);
        assert!(
            non_pow2_out.warnings[0].contains("power-of-two")
                && non_pow2_out.warnings[0].contains("512")
                && non_pow2_out.warnings[0].contains("1024"),
            "unexpected warning text: {:?}",
            non_pow2_out.warnings
        );

        // Correlated inputs (rho = 0.6) preserve exact Gaussian-copula correlated linear variance
        // Var(x1 + x2) = sigma1^2 + sigma2^2 + 2*rho*sigma1*sigma2 = 1 + 4 + 2*0.6*1*2 = 7.4
        // and emit the Sobol interpretation caveat warning.
        let corr_req = json!({
            "observable": "y_corr",
            "model": "linear",
            "sampling": "sobol",
            "n_samples": 8192,
            "seed": 17,
            "rho": 0.6,
            "parameters": [
                { "name": "x1", "nominal": 10.0, "sigma": 1.0, "source": "user" },
                { "name": "x2", "nominal": 20.0, "sigma": 2.0, "source": "user" }
            ]
        });
        let corr_out = handle_uncertainty_budget(&serde_json::to_vec(&corr_req).unwrap()).unwrap();
        let expected_var = 1.0 + 4.0 + 2.0 * 0.6 * 1.0 * 2.0;
        assert!(
            (corr_out.total_variance - expected_var).abs() / expected_var < 0.04,
            "correlated variance {} vs expected {}",
            corr_out.total_variance,
            expected_var
        );
        assert!(
            corr_out
                .warnings
                .iter()
                .any(|w| w.contains("Correlated inputs") && w.contains("Sobol")),
            "expected correlated Sobol warning, got {:?}",
            corr_out.warnings
        );
    }

    #[test]
    fn resolution_budget_base_rejects_zero_and_accepts_positive_floor() {
        let base_json = || {
            json!({
                "total_resolution_pct": 6.75,
                "photopeak_mv": 1757.7,
                "baseline_noise_rms_mv": 0.024,
                "mean_charge_pc": 553.95,
                "sensor_gain": 1.7e6,
                "excess_noise_factor": 1.18
            })
        };

        for (field, val, unit) in [
            ("total_resolution_pct", json!(0.0), "%"),
            ("total_resolution_pct", json!(0.005), "%"),
            ("photopeak_mv", json!(0.0), "mV"),
            ("photopeak_mv", json!(1e-3), "mV"),
            ("mean_charge_pc", json!(0.0), "pC"),
            ("mean_charge_pc", json!(1e-6), "pC"),
            ("sensor_gain", json!(0.0), "(dimensionless)"),
            ("sensor_gain", json!(0.5), "(dimensionless)"),
        ] {
            let mut req = base_json();
            req[field] = val;
            let err = handle_resolution_budget_api(&serde_json::to_vec(&req).unwrap()).unwrap_err();
            assert!(
                err.contains(field)
                    && err.contains(unit)
                    && err.contains("EN:")
                    && err.contains("TR:"),
                "{field}: {err}"
            );
        }

        // Exact positive lower floor with finite electronic-noise contribution succeeds cleanly.
        let floor = json!({
            "total_resolution_pct": 0.01,
            "photopeak_mv": 0.01,
            "baseline_noise_rms_mv": 0.001,
            "mean_charge_pc": 1e-3,
            "sensor_gain": 1.0,
            "excess_noise_factor": 1.0
        });
        let ok = handle_resolution_budget_api(&serde_json::to_vec(&floor).unwrap()).unwrap();
        assert!(ok.budget.estimated_n_pe.is_finite() && ok.budget.estimated_n_pe >= 1.0);
        assert!(ok.budget.r_stat_pct.is_finite() && ok.budget.r_stat_pct > 0.0);
        assert!(ok.budget.r_elec_pct.is_finite() && ok.budget.r_elec_pct > 0.0);
        assert!(ok.budget.share_stat_pct.is_finite());

        // Zero baseline noise remains valid when denominator quantities are positive.
        let mut quiet = base_json();
        quiet["baseline_noise_rms_mv"] = json!(0.0);
        let ok_quiet = handle_resolution_budget_api(&serde_json::to_vec(&quiet).unwrap()).unwrap();
        assert!(ok_quiet.budget.r_elec_pct.abs() < 1e-12);
    }

    #[test]
    fn resolution_budget_clamping_warns_for_unphysical_normal_enf_and_clean_for_bounded_triangular()
    {
        let base = json!({
            "total_resolution_pct": 8.8,
            "photopeak_mv": 850.0,
            "baseline_noise_rms_mv": 0.04,
            "mean_charge_pc": 83.0,
            "sensor_gain": 360000.0,
            "excess_noise_factor": 1.05
        });

        // Unbounded Normal(1.05, 0.03) puts ~4.8% of samples below ENF = 1.0 -> must warn on both endpoints.
        let normal_uq = json!({
            "observable": "energy_fwhm",
            "model": "resolution_budget",
            "sampling": "sobol",
            "n_samples": 1024,
            "seed": 2026,
            "resolution_budget": base,
            "parameters": [
                { "name": "excess_noise_factor", "nominal": 1.05, "sigma": 0.03, "distribution": "normal" }
            ]
        });
        let normal_out =
            handle_uncertainty_budget(&serde_json::to_vec(&normal_uq).unwrap()).unwrap();
        assert!(
            normal_out
                .warnings
                .iter()
                .any(|w| w.contains("Physical lower-bound clamping")
                    && w.contains("excess_noise_factor (< 1.0)")),
            "expected clamping warning for Normal(1.05, 0.03), got {:?}",
            normal_out.warnings
        );

        let normal_rb = json!({
            "total_resolution_pct": 8.8,
            "photopeak_mv": 850.0,
            "baseline_noise_rms_mv": 0.04,
            "mean_charge_pc": 83.0,
            "sensor_gain": 360000.0,
            "excess_noise_factor": 1.05,
            "n_samples": 1024,
            "parameter_uncertainties": [
                { "name": "excess_noise_factor", "nominal": 1.05, "sigma": 0.03, "distribution": "normal" }
            ]
        });
        let normal_rb_out = handle_resolution_budget_api(&serde_json::to_vec(&normal_rb).unwrap())
            .unwrap()
            .uncertainty_budget
            .expect("uncertainty_budget expected");
        assert!(
            normal_rb_out
                .warnings
                .iter()
                .any(|w| w.contains("Physical lower-bound clamping")
                    && w.contains("excess_noise_factor (< 1.0)")),
            "expected clamping warning via /api/resolution-budget, got {:?}",
            normal_rb_out.warnings
        );

        // Bounded Triangular(1.05, half_width=0.05) and Uniform(1.05, half_width=0.05) stay inside [1.00, 1.10] -> zero warnings.
        for dist in ["triangular", "uniform"] {
            let bounded_uq = json!({
                "observable": "energy_fwhm",
                "model": "resolution_budget",
                "sampling": "sobol",
                "n_samples": 1024,
                "seed": 2026,
                "resolution_budget": base,
                "parameters": [
                    { "name": "excess_noise_factor", "nominal": 1.05, "half_width": 0.05, "distribution": dist }
                ]
            });
            let bounded_out =
                handle_uncertainty_budget(&serde_json::to_vec(&bounded_uq).unwrap()).unwrap();
            assert!(
                bounded_out.warnings.is_empty(),
                "bounded {dist} [1.00, 1.10] must not trigger clamping warnings, got {:?}",
                bounded_out.warnings
            );
            assert!(bounded_out.total_sigma > 0.0);
            assert_eq!(bounded_out.parameters[0].distribution, dist);
            assert!(bounded_out.parameters[0].source_was_assumed);
        }
    }
}
