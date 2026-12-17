//! Real-time physics sanity and instrumentation diagnostics for detector studies.
//!
//! Evaluates six experimental sanity checks on every completed study run:
//! 1. Photodetector bias polarity/range (PMT HV vs SiPM breakdown & overvoltage)
//! 2. Front-end TIA output rail clipping fraction
//! 3. SiPM microcell saturation (95th-percentile fired cells / total cells)
//! 4. Dark-count occupancy / pulse pile-up probability in the shaping dead time
//! 5. Photopeak signal-to-noise ratio (SNR) against electronic baseline RMS noise
//! 6. Scintillator-to-sensor spectral overlap (effective weighted QE/PDE)

use df_catalog::LoadedComponent;
use df_schema::ComponentCategory;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Ok,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticItem {
    pub code: String,
    pub title: String,
    pub severity: DiagnosticSeverity,
    pub measured: String,
    pub message: String,
    pub recommendation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhysicsDiagnostics {
    pub overall_status: DiagnosticSeverity,
    pub ok_count: usize,
    pub warning_count: usize,
    pub critical_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub true_rate_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_rate_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_time_loss_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pileup_fraction_pct: Option<f64>,
    /// Numbers behind the `sipm_saturation` item (SiPM sensors only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sipm_saturation: Option<SipmSaturation>,
    /// Separate baseline dark-count metrics (mean dark p.e. in shaping window and
    /// energy-resolution contribution √μ_dark / N_pe), decoupled from dead-time triggers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dcr_baseline: Option<DcrBaselineImpact>,
    pub items: Vec<DiagnosticItem>,
}

/// Separate baseline dark-count contribution inside the pulse shaping window.
///
/// Single-p.e. dark counts below the trigger threshold do not create trigger dead time or
/// pulse pile-up; instead they add a small Poisson dark-charge pedestal `μ_dark = DCR · τ_shaping`
/// and shot-noise resolution term `√μ_dark / N_pe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcrBaselineImpact {
    pub raw_dcr_hz: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_threshold_pe: Option<f64>,
    pub above_threshold_rate_hz: f64,
    pub shaping_window_ns: f64,
    pub mu_dark_pe: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photopeak_pe: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_contrib_frac: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_contrib_pct: Option<f64>,
    pub summary: String,
}

/// Above-threshold dark trigger rate: `DCR · P(≥ N_th p.e.)` under geometric optical crosstalk
/// cascade `P(≥ N_th) = P_ct^(N_th − 1)` for `N_th > 1` (and `1` for `N_th ≤ 1`).
pub fn above_threshold_dark_rate_hz(
    raw_dcr_hz: f64,
    threshold_pe: f64,
    crosstalk_prob: f64,
) -> f64 {
    let dcr = raw_dcr_hz.max(0.0);
    if threshold_pe <= 1.0 {
        return dcr;
    }
    let p_ct = crosstalk_prob.clamp(0.0, 0.99);
    if p_ct <= 0.0 {
        return 0.0;
    }
    dcr * p_ct.powf(threshold_pe - 1.0)
}

/// Microcell occupancy above which the SiPM check warns / turns critical (fraction of cells
/// fired by the 95th-percentile event). 10 % occupancy ≈ 5 % charge non-linearity, 40 % ≈ 22 %
/// (1 - o/(-ln(1 - o)): 5.1 % and 21.7 %; benchmark r2).
pub const SIPM_WARN_OCCUPANCY: f64 = 0.10;
pub const SIPM_CRITICAL_OCCUPANCY: f64 = 0.40;

/// SiPM saturation in numbers. Finite-microcell response (uniform illumination):
/// `N_fired = N_cells · (1 − exp(−N_pe / N_cells))`, so the occupancy `o = N_fired / N_cells`
/// gives `N_pe = −N_cells · ln(1 − o)` and the charge deficit `1 − N_fired / N_pe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SipmSaturation {
    pub occupancy_pct: f64,
    pub p95_fired: f64,
    pub n_cells: f64,
    /// Photoelectrons that produce the p95 fired count (inverse of the response).
    pub p95_pe: f64,
    /// Charge deficit against a linear sensor at the p95 event, percent.
    pub nonlinearity_pct: f64,
    pub warn_occupancy_pct: f64,
    pub critical_occupancy_pct: f64,
    /// Cells needed for the p95 event to stay below the warning occupancy.
    pub cells_needed: f64,
    /// Cell pitch from active area and cell count (square die), and the pitch for `cells_needed`.
    pub pitch_um: Option<f64>,
    pub pitch_needed_um: Option<f64>,
    /// Factor by which detected light must drop to reach the warning occupancy (≤ 1).
    pub light_factor_needed: f64,
    /// The engine simulates saturation; no inverse correction is applied to the spectrum.
    pub correction_applied: bool,
}

impl SipmSaturation {
    pub fn new(p95_fired: f64, n_cells: f64, active_area_mm: Option<f64>) -> Self {
        let n_cells = n_cells.max(1.0);
        let occ = (p95_fired / n_cells).clamp(0.0, 0.999_999);
        let x = -(1.0 - occ).ln();
        let p95_pe = x * n_cells;
        let nonlinearity = if x > 1e-12 { 1.0 - occ / x } else { 0.0 };
        let x_target = -(1.0 - SIPM_WARN_OCCUPANCY).ln();
        let cells_needed = (p95_pe / x_target).ceil();
        let pitch_um = active_area_mm
            .filter(|a| *a > 0.0)
            .map(|a| 1000.0 * a / n_cells.sqrt());
        let pitch_needed_um = active_area_mm
            .filter(|a| *a > 0.0)
            .map(|a| 1000.0 * a / cells_needed.max(1.0).sqrt());
        Self {
            occupancy_pct: 100.0 * occ,
            p95_fired,
            n_cells,
            p95_pe,
            nonlinearity_pct: 100.0 * nonlinearity,
            warn_occupancy_pct: 100.0 * SIPM_WARN_OCCUPANCY,
            critical_occupancy_pct: 100.0 * SIPM_CRITICAL_OCCUPANCY,
            cells_needed,
            pitch_um,
            pitch_needed_um,
            light_factor_needed: if x > x_target { x_target / x } else { 1.0 },
            correction_applied: false,
        }
    }

    pub fn severity(&self) -> DiagnosticSeverity {
        let o = self.occupancy_pct / 100.0;
        if o >= SIPM_CRITICAL_OCCUPANCY {
            DiagnosticSeverity::Critical
        } else if o >= SIPM_WARN_OCCUPANCY {
            DiagnosticSeverity::Warning
        } else {
            DiagnosticSeverity::Ok
        }
    }
}

pub struct DiagnosticsInput<'a> {
    pub scint: &'a LoadedComponent,
    pub sensor: &'a LoadedComponent,
    pub bias_v: f64,
    pub temp_k: f64,
    pub rf_ohm: f64,
    pub bw_mhz: f64,
    pub rail_mv: f64,
    pub clipped_fraction_pct: f64,
    pub mean_peak_mv: f64,
    pub fit_mean_mv: Option<f64>,
    pub baseline_noise_rms_mv: f64,
    pub effective_qe_or_pde: f64,
    pub fired_counts: &'a [u64],
    pub calibrated_dcr_kcps: Option<f64>,
    pub calibrated_dcr_alpha: Option<f64>,
    pub dead_time: Option<&'a df_engine_lod0::DeadTimeReport>,
    /// Trigger discriminator threshold [mV] (e.g. timing leading-edge threshold), if known.
    pub trigger_threshold_mv: Option<f64>,
    /// Single-photoelectron pulse amplitude [mV] at the discriminator input, if known.
    pub single_pe_mv: Option<f64>,
    /// Effective SiPM optical crosstalk probability at the operating point (falls back to manifest).
    pub crosstalk_prob: Option<f64>,
    /// Mean photopeak photoelectron count `N_pe` for baseline dark-noise ratio `√μ_dark / N_pe`.
    pub photopeak_pe: Option<f64>,
}

fn percentile_u64(values: &[u64], frac: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() - 1) as f64 * frac.clamp(0.0, 1.0)).round() as usize;
    sorted[idx] as f64
}

pub fn evaluate_physics_diagnostics(inp: &DiagnosticsInput<'_>) -> PhysicsDiagnostics {
    let mut items = Vec::with_capacity(6);
    let sen_cat = &inp.sensor.manifest.category;
    let sen_params = &inp.sensor.manifest.parameters;
    let scint_params = &inp.scint.manifest.parameters;

    // 1. PMT / SiPM Bias Voltage Sanity
    let bias_abs = inp.bias_v.abs();
    let bias_item = match sen_cat {
        ComponentCategory::Pmt => {
            let nom_hv = sen_params.get("nominal_hv_v").copied().unwrap_or(1000.0);
            if bias_abs < 200.0 {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (HV)".to_string(),
                    severity: DiagnosticSeverity::Critical,
                    measured: format!("{:.1} V (nominal {:.0} V)", inp.bias_v, nom_hv),
                    message: format!(
                        "PMT '{}' is biased at {:.1} V (SiPM range); dynode gain collapses.",
                        inp.sensor.manifest.part_number, inp.bias_v
                    ),
                    recommendation: format!(
                        "Set V_bias near nominal PMT HV ({:.0} V, typical 750–1250 V).",
                        nom_hv
                    ),
                }
            } else if bias_abs > 2500.0 {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (HV)".to_string(),
                    severity: DiagnosticSeverity::Critical,
                    measured: format!("{:.1} V", inp.bias_v),
                    message: "PMT high voltage exceeds 2500 V safe dynode envelope.".to_string(),
                    recommendation: format!("Reduce V_bias toward {nom_hv:.0} V."),
                }
            } else if (bias_abs - nom_hv).abs() / nom_hv.max(1.0) > 0.35 {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (HV)".to_string(),
                    severity: DiagnosticSeverity::Warning,
                    measured: format!("{:.1} V (nominal {:.0} V)", inp.bias_v, nom_hv),
                    message: "PMT HV deviates >35% from nominal operating point.".to_string(),
                    recommendation: format!("Verify HV plateau around {nom_hv:.0} V."),
                }
            } else {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (HV)".to_string(),
                    severity: DiagnosticSeverity::Ok,
                    measured: format!("{:.1} V (PMT)", inp.bias_v),
                    message: "PMT high-voltage bias is inside nominal dynode range.".to_string(),
                    recommendation: "No action required.".to_string(),
                }
            }
        }
        ComponentCategory::Sipm => {
            let v_br = sen_params.get("breakdown_v").copied().unwrap_or(38.0);
            let nom_ov = sen_params
                .get("nominal_overvoltage_v")
                .copied()
                .unwrap_or(3.0);
            let v_ov = bias_abs - v_br;
            if bias_abs > 120.0 {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (V_ov)".to_string(),
                    severity: DiagnosticSeverity::Critical,
                    measured: format!("{:.1} V (V_br = {:.1} V)", inp.bias_v, v_br),
                    message: format!(
                        "SiPM '{}' is biased at {:.1} V (PMT HV range); destructive overvoltage.",
                        inp.sensor.manifest.part_number, inp.bias_v
                    ),
                    recommendation: format!(
                        "Set V_bias to {:.2} V (V_br + {:.1} V).",
                        v_br + nom_ov,
                        nom_ov
                    ),
                }
            } else if v_ov <= 0.05 {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (V_ov)".to_string(),
                    severity: DiagnosticSeverity::Critical,
                    measured: format!("{:.2} V (V_ov = {:.2} V)", inp.bias_v, v_ov),
                    message:
                        "SiPM bias is at or below breakdown voltage V_br (no Geiger avalanche)."
                            .to_string(),
                    recommendation: format!(
                        "Raise V_bias to {:.2} V (V_br + {:.1} V).",
                        v_br + nom_ov,
                        nom_ov
                    ),
                }
            } else if v_ov > 10.0 {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (V_ov)".to_string(),
                    severity: DiagnosticSeverity::Warning,
                    measured: format!("V_ov = {v_ov:.2} V"),
                    message: "Excessive SiPM overvoltage (>10 V) strongly increases DCR and optical crosstalk.".to_string(),
                    recommendation: format!("Operate near nominal V_ov = {:.1} V (V_bias = {:.2} V).", nom_ov, v_br + nom_ov),
                }
            } else {
                DiagnosticItem {
                    code: "bias_mismatch".to_string(),
                    title: "Photodetector Bias (V_ov)".to_string(),
                    severity: DiagnosticSeverity::Ok,
                    measured: format!("{:.2} V (V_ov = +{:.2} V)", inp.bias_v, v_ov),
                    message: "SiPM overvoltage is inside recommended Geiger-mode operating window."
                        .to_string(),
                    recommendation: "No action required.".to_string(),
                }
            }
        }
        _ => DiagnosticItem {
            code: "bias_mismatch".to_string(),
            title: "Photodetector Bias".to_string(),
            severity: DiagnosticSeverity::Ok,
            measured: format!("{:.1} V", inp.bias_v),
            message: "Detector bias recorded.".to_string(),
            recommendation: "No action required.".to_string(),
        },
    };
    items.push(bias_item);

    // 2. Electronics TIA Rail Saturation / Clipping
    let clip_pct = inp.clipped_fraction_pct.max(0.0);
    let rail_item = if clip_pct >= 10.0 {
        DiagnosticItem {
            code: "rail_clipping".to_string(),
            title: "TIA Rail Headroom".to_string(),
            severity: DiagnosticSeverity::Critical,
            measured: format!("{clip_pct:.1}% clipped @ {:.0} mV rail", inp.rail_mv),
            message: format!(
                "{clip_pct:.1}% of pulses saturate the +/-{:.2} V amplifier rail, distorting photopeak energy & FWHM.",
                inp.rail_mv / 1000.0
            ),
            recommendation: format!(
                "Lower TIA feedback resistor R_f below {:.0} Ohm or increase supply rail voltage.",
                (inp.rf_ohm * 0.5).max(10.0)
            ),
        }
    } else if clip_pct >= 1.0 {
        DiagnosticItem {
            code: "rail_clipping".to_string(),
            title: "TIA Rail Headroom".to_string(),
            severity: DiagnosticSeverity::Warning,
            measured: format!("{clip_pct:.1}% clipped @ {:.0} mV rail", inp.rail_mv),
            message: "High-energy tail events approach amplifier rail saturation.".to_string(),
            recommendation: "Consider reducing R_f by 20–30% for full linear dynamic range."
                .to_string(),
        }
    } else {
        DiagnosticItem {
            code: "rail_clipping".to_string(),
            title: "TIA Rail Headroom".to_string(),
            severity: DiagnosticSeverity::Ok,
            measured: format!("{clip_pct:.2}% clipped (rail {:.0} mV)", inp.rail_mv),
            message: "Front-end amplifier operates linearly with adequate headroom.".to_string(),
            recommendation: "No action required.".to_string(),
        }
    };
    items.push(rail_item);

    // 3. SiPM Microcell Saturation Ratio (N_fired / N_cells)
    let mut sipm_saturation = None;
    let sat_item = if *sen_cat == ComponentCategory::Sipm {
        let n_cells = sen_params
            .get("num_microcells")
            .copied()
            .unwrap_or(3600.0)
            .max(1.0);
        let p95_fired = percentile_u64(inp.fired_counts, 0.95);
        let sat = SipmSaturation::new(
            p95_fired,
            n_cells,
            sen_params.get("active_area_mm").copied(),
        );
        let severity = sat.severity();
        let thresholds = format!(
            "Thresholds: OK < {:.0}% occupancy, warning {:.0}–{:.0}%, critical ≥ {:.0}% (p95 event).",
            sat.warn_occupancy_pct, sat.warn_occupancy_pct, sat.critical_occupancy_pct, sat.critical_occupancy_pct
        );
        let correction =
            "Saturation correction: not applied (the engine simulates finite microcells; \
             the energy scale is linear in pulse height).";
        let message = match severity {
            DiagnosticSeverity::Ok => format!(
                "SiPM in its linear range: {:.1}% charge deficit at the p95 event. {thresholds}",
                sat.nonlinearity_pct
            ),
            _ => format!(
                "{} SiPM microcell saturation: the p95 event ({:.0} p.e.) fires {:.0} of {:.0} cells, \
                 its charge is {:.1}% below a linear response and higher-energy lines are compressed. \
                 {thresholds} {correction}",
                if severity == DiagnosticSeverity::Critical { "Severe" } else { "Moderate" },
                sat.p95_pe, sat.p95_fired, sat.n_cells, sat.nonlinearity_pct
            ),
        };
        let pitch = match (sat.pitch_um, sat.pitch_needed_um) {
            (Some(p), Some(q)) => format!(" (pitch {p:.0} → ≤ {q:.0} µm on the same die)"),
            _ => String::new(),
        };
        let recommendation = if severity == DiagnosticSeverity::Ok {
            "No action required.".to_string()
        } else {
            format!(
                "To stay below {:.0}% occupancy: (1) more cells: ≥ {:.0} microcells{pitch}; \
                 (2) less light: scale the detected photons by ×{:.2} (lower overvoltage/PDE, \
                 optical attenuation, lower LCE); (3) correct offline: N_pe = −N_cells·ln(1 − N_fired/N_cells) \
                 before the energy calibration.",
                sat.warn_occupancy_pct, sat.cells_needed, sat.light_factor_needed
            )
        };
        let item = DiagnosticItem {
            code: "sipm_saturation".to_string(),
            title: "SiPM Microcell Saturation".to_string(),
            severity,
            measured: format!(
                "{:.1}% ({:.0} / {:.0} cells p95) · deficit {:.1}%",
                sat.occupancy_pct, sat.p95_fired, sat.n_cells, sat.nonlinearity_pct
            ),
            message,
            recommendation,
        };
        sipm_saturation = Some(sat);
        item
    } else {
        DiagnosticItem {
            code: "sipm_saturation".to_string(),
            title: "Sensor Dynamic Linearity".to_string(),
            severity: DiagnosticSeverity::Ok,
            measured: "Linear dynode chain".to_string(),
            message: "Non-SiPM photodetector: microcell saturation does not apply.".to_string(),
            recommendation: "No action required.".to_string(),
        }
    };
    items.push(sat_item);

    // 4. Dead Time & Dark-Count Pile-Up (threshold-aware R_trig * tau_dead)
    let decay_ns = scint_params.get("decay_time_ns").copied().unwrap_or(40.0);
    let tau_fall_ns = sen_params.get("tau_fall_ns").copied().unwrap_or(30.0);
    let tia_tau_ns = 1000.0 / (2.0 * PI * inp.bw_mhz.max(1.0));
    let tau_dead_ns = 3.0 * decay_ns.max(tau_fall_ns).max(tia_tau_ns);
    let base_dcr_kcps = inp.calibrated_dcr_kcps.unwrap_or_else(|| {
        sen_params
            .get("dark_count_rate_kcps")
            .copied()
            .or_else(|| {
                sen_params
                    .get("dark_count_rate_hz")
                    .copied()
                    .map(|hz| hz.max(0.0) * 1e-3)
            })
            .unwrap_or(100.0)
    });
    let eff_dcr_hz = if *sen_cat == ComponentCategory::Sipm {
        let alpha = inp
            .calibrated_dcr_alpha
            .unwrap_or_else(|| {
                sen_params
                    .get("dcr_temp_coeff_per_k")
                    .copied()
                    .unwrap_or(0.0525)
            })
            .clamp(0.0, 0.25);
        let temp_scale = if inp.calibrated_dcr_kcps.is_some() {
            df_engine_lod0::sipm_dcr_temp_scale(inp.temp_k, alpha)
        } else if alpha <= 0.0 {
            1.0
        } else {
            let t_ref = sen_params
                .get("reference_temperature_k")
                .copied()
                .unwrap_or(298.15);
            df_engine_lod0::dcr_temperature_factor(
                inp.temp_k.clamp(70.0, 420.0),
                t_ref,
                std::f64::consts::LN_2 / alpha,
            )
        };
        base_dcr_kcps * 1e3 * temp_scale
    } else {
        base_dcr_kcps * 1e3
    };

    // (a) Above-threshold dark trigger rate: DCR * P(>= N_th p.e.) using crosstalk cascade.
    //     When trigger threshold or single-p.e. amplitude is unknown, fall back conservatively
    //     to raw DCR and state this explicitly in the diagnostic message.
    let threshold_pe = match (inp.trigger_threshold_mv, inp.single_pe_mv) {
        (Some(v_th), Some(v_spe))
            if v_th.is_finite() && v_spe.is_finite() && v_th > 0.0 && v_spe > 0.0 =>
        {
            Some(v_th / v_spe)
        }
        _ => None,
    };
    let p_ct = inp.crosstalk_prob.unwrap_or_else(|| {
        if *sen_cat == ComponentCategory::Sipm {
            sen_params.get("crosstalk_prob").copied().unwrap_or(0.0)
        } else {
            0.0
        }
    });
    let above_thresh_dcr_hz = match threshold_pe {
        Some(n_th) => above_threshold_dark_rate_hz(eff_dcr_hz, n_th, p_ct),
        None => eff_dcr_hz,
    };
    let r_tau = above_thresh_dcr_hz * tau_dead_ns * 1e-9;
    let dcr_pileup_pct = 100.0 * (1.0 - (-r_tau).exp());
    let max_linear_khz = (0.05 / (tau_dead_ns * 1e-9)) / 1e3;

    // (b) Separate baseline dark-count contribution inside the pulse shaping window:
    //     mu_dark = DCR * tau_shaping [p.e.], resolution contribution = sqrt(mu_dark) / N_pe.
    let mu_dark_pe = eff_dcr_hz * tau_dead_ns * 1e-9;
    let ref_pe = inp
        .photopeak_pe
        .filter(|v| v.is_finite() && *v > 0.0)
        .or_else(|| {
            let p = percentile_u64(inp.fired_counts, 0.90);
            (p > 0.0).then_some(p)
        });
    let baseline_ratio = ref_pe.map(|n| mu_dark_pe / n);
    let resolution_contrib_frac = ref_pe.map(|n| mu_dark_pe.sqrt() / n);
    let resolution_contrib_pct = resolution_contrib_frac.map(|f| 100.0 * f);
    let baseline_summary = match (ref_pe, baseline_ratio, resolution_contrib_pct) {
        (Some(n_pe), Some(ratio), Some(res_pct)) => format!(
            "Baseline dark noise: μ_dark = {mu_dark_pe:.3} p.e. in {tau_dead_ns:.0} ns ({:.4}% of {n_pe:.0} p.e. photopeak; √μ_dark/N_pe = {res_pct:.4}%).",
            ratio * 100.0
        ),
        _ => format!("Baseline dark noise: μ_dark = {mu_dark_pe:.3} p.e. in {tau_dead_ns:.0} ns."),
    };
    let dcr_baseline = Some(DcrBaselineImpact {
        raw_dcr_hz: eff_dcr_hz,
        trigger_threshold_pe: threshold_pe,
        above_threshold_rate_hz: above_thresh_dcr_hz,
        shaping_window_ns: tau_dead_ns,
        mu_dark_pe,
        photopeak_pe: ref_pe,
        baseline_ratio,
        resolution_contrib_frac,
        resolution_contrib_pct,
        summary: baseline_summary.clone(),
    });
    let conservative_note = if threshold_pe.is_none() {
        " (trigger threshold unknown — conservative estimate)"
    } else {
        ""
    };
    let thresh_suffix = match threshold_pe {
        Some(n_th) => format!(" · N_th={n_th:.1} p.e."),
        None => String::new(),
    };

    let src_dt = inp.dead_time.filter(|d| {
        d.true_rate_hz > 0.0
            && (d.model != df_schema::DeadTimeModel::None || d.pileup_resolving_ns > 0.0)
    });
    let pileup_item = if let Some(dt) = src_dt {
        let is_paralyzed = dt.model == df_schema::DeadTimeModel::Paralyzable
            && dt.true_rate_hz > dt.paralyzable_peak_true_rate_hz;
        let loss = dt.dead_time_loss_pct;
        let pu = dt.pileup_probability_pct.max(dcr_pileup_pct);
        if is_paralyzed || loss >= 25.0 || pu >= 15.0 {
            DiagnosticItem {
                code: "pileup_deadtime".to_string(),
                title: "Dead Time & Pulse Pile-Up".to_string(),
                severity: DiagnosticSeverity::Critical,
                measured: format!(
                    "n={:.1} kHz -> m={:.1} kHz (loss {loss:.1}%, pile-up {pu:.1}%)",
                    dt.true_rate_hz / 1e3,
                    dt.analytic_observed_rate_hz / 1e3
                ),
                message: if is_paralyzed {
                    format!(
                        "Paralyzable detector overdrive (n = {:.1} kHz > 1/τ = {:.1} kHz): throughput is collapsing and sum-peak pile-up distorts the MCA.",
                        dt.true_rate_hz / 1e3,
                        dt.paralyzable_peak_true_rate_hz / 1e3
                    )
                } else {
                    format!(
                        "High-rate dead-time loss ({loss:.1}%) and pulse pile-up ({pu:.1}% @ τ_p={:.0} ns) cause severe throughput loss and 2E sum peaks.",
                        dt.pileup_resolving_ns
                    )
                },
                recommendation: "Increase source-to-detector distance, add collimation, shorten shaping time, or use pile-up rejection.".to_string(),
            }
        } else if loss >= 5.0 || pu >= 3.0 {
            DiagnosticItem {
                code: "pileup_deadtime".to_string(),
                title: "Dead Time & Pulse Pile-Up".to_string(),
                severity: DiagnosticSeverity::Warning,
                measured: format!(
                    "n={:.1} kHz -> m={:.1} kHz (loss {loss:.1}%, pile-up {pu:.1}%)",
                    dt.true_rate_hz / 1e3,
                    dt.analytic_observed_rate_hz / 1e3
                ),
                message: "Noticeable counting dead-time loss and random pulse pile-up at current source rate.".to_string(),
                recommendation: "Apply live-time correction m/(1 - m·τ) for quantitative activity/MDA measurements.".to_string(),
            }
        } else {
            DiagnosticItem {
                code: "pileup_deadtime".to_string(),
                title: "Dead Time & Pulse Pile-Up".to_string(),
                severity: DiagnosticSeverity::Ok,
                measured: format!(
                    "n={:.2} kHz · loss {loss:.2}% · pile-up {pu:.2}%",
                    dt.true_rate_hz / 1e3
                ),
                message: "Source count rate and dark trigger occupancy are well inside the linear (<5% dead-time) regime.".to_string(),
                recommendation: "No action required.".to_string(),
            }
        }
    } else if dcr_pileup_pct >= 10.0 {
        DiagnosticItem {
            code: "pileup_deadtime".to_string(),
            title: "Dead Time & Dark Pile-Up".to_string(),
            severity: DiagnosticSeverity::Critical,
            measured: format!(
                "R_trig·τ = {r_tau:.3} ({dcr_pileup_pct:.1}% @ τ_d={tau_dead_ns:.0} ns{thresh_suffix})"
            ),
            message: format!(
                "Above-threshold dark trigger rate ({:.1} kHz) causes {dcr_pileup_pct:.1}% pulse overlap in the {tau_dead_ns:.0} ns window{conservative_note}. {baseline_summary}",
                above_thresh_dcr_hz / 1e3
            ),
            recommendation: "Raise the trigger threshold above single-p.e. crosstalk, cool the SiPM (lower T_op), reduce V_ov, or use a faster shaping window.".to_string(),
        }
    } else if dcr_pileup_pct >= 2.0 {
        DiagnosticItem {
            code: "pileup_deadtime".to_string(),
            title: "Dead Time & Dark Pile-Up".to_string(),
            severity: DiagnosticSeverity::Warning,
            measured: format!(
                "R_trig·τ = {r_tau:.3} ({dcr_pileup_pct:.2}% @ τ_d={tau_dead_ns:.0} ns{thresh_suffix})"
            ),
            message: format!(
                "Moderate above-threshold dark-trigger occupancy ({:.1} kHz) inside the pulse window{conservative_note}. {baseline_summary}",
                above_thresh_dcr_hz / 1e3
            ),
            recommendation: format!(
                "Raise trigger threshold above dark crosstalk, keep source rate below {max_linear_khz:.0} kHz (5% dead-time budget), or cool sensor."
            ),
        }
    } else {
        DiagnosticItem {
            code: "pileup_deadtime".to_string(),
            title: "Dead Time & Dark Pile-Up".to_string(),
            severity: DiagnosticSeverity::Ok,
            measured: format!(
                "τ_d = {tau_dead_ns:.0} ns · dark trig pile-up {dcr_pileup_pct:.2}%{thresh_suffix}"
            ),
            message: format!(
                "Low above-threshold dark trigger occupancy ({:.2} kHz); 5% dead-time linear rate limit is {max_linear_khz:.0} kHz{conservative_note}. {baseline_summary}",
                above_thresh_dcr_hz / 1e3
            ),
            recommendation: "No action required.".to_string(),
        }
    };
    items.push(pileup_item);

    // 5. Photopeak Threshold vs Baseline Noise Floor (SNR)
    let ref_peak_mv = inp.fit_mean_mv.unwrap_or(inp.mean_peak_mv);
    let noise_mv = inp.baseline_noise_rms_mv.max(1e-6);
    let snr = ref_peak_mv / noise_mv;
    let snr_item = if ref_peak_mv <= 0.0 || snr < 5.0 {
        DiagnosticItem {
            code: "noise_snr".to_string(),
            title: "Baseline Noise vs Photopeak".to_string(),
            severity: DiagnosticSeverity::Critical,
            measured: format!("SNR = {snr:.1} ({ref_peak_mv:.1} / {noise_mv:.2} mV RMS)"),
            message:
                "Photopeak amplitude is too close to baseline electronic/dark noise (SNR < 5)."
                    .to_string(),
            recommendation:
                "Increase TIA gain R_f, sensor gain/HV, optical LCE, or narrow amplifier bandwidth."
                    .to_string(),
        }
    } else if snr < 15.0 {
        DiagnosticItem {
            code: "noise_snr".to_string(),
            title: "Baseline Noise vs Photopeak".to_string(),
            severity: DiagnosticSeverity::Warning,
            measured: format!("SNR = {snr:.1} ({ref_peak_mv:.1} / {noise_mv:.2} mV RMS)"),
            message: "Limited signal-to-noise margin (SNR < 15) increases electronic resolution contribution.".to_string(),
            recommendation: "Reduce TIA bandwidth or increase R_f while keeping rail headroom.".to_string(),
        }
    } else {
        DiagnosticItem {
            code: "noise_snr".to_string(),
            title: "Baseline Noise vs Photopeak".to_string(),
            severity: DiagnosticSeverity::Ok,
            measured: format!("SNR = {snr:.0} (noise {noise_mv:.2} mV RMS)"),
            message: "Photopeak is cleanly separated above the electronic baseline noise floor."
                .to_string(),
            recommendation: "No action required.".to_string(),
        }
    };
    items.push(snr_item);

    // 6. Scintillator Emission vs Sensor QE/PDE Spectral Overlap
    let qe_pct = inp.effective_qe_or_pde * 100.0;
    let overlap_item = if inp.effective_qe_or_pde < 0.08 {
        DiagnosticItem {
            code: "spectral_overlap".to_string(),
            title: "Spectral Overlap (QE/PDE)".to_string(),
            severity: DiagnosticSeverity::Critical,
            measured: format!("{qe_pct:.1}% effective QE/PDE"),
            message: format!(
                "Very low spectrally-weighted QE/PDE ({qe_pct:.1}%) between '{}' and '{}'.",
                inp.scint.manifest.part_number, inp.sensor.manifest.part_number
            ),
            recommendation: "Match the photodetector sensitivity peak (UV/Blue/Green) to the scintillator emission wavelength.".to_string(),
        }
    } else if inp.effective_qe_or_pde < 0.15 {
        DiagnosticItem {
            code: "spectral_overlap".to_string(),
            title: "Spectral Overlap (QE/PDE)".to_string(),
            severity: DiagnosticSeverity::Warning,
            measured: format!("{qe_pct:.1}% effective QE/PDE"),
            message: "Sub-optimal optical coupling / spectral overlap limits photon statistics."
                .to_string(),
            recommendation:
                "Consider a higher-PDE SiPM or SBA/Bialkali PMT tuned to the crystal emission peak."
                    .to_string(),
        }
    } else {
        DiagnosticItem {
            code: "spectral_overlap".to_string(),
            title: "Spectral Overlap (QE/PDE)".to_string(),
            severity: DiagnosticSeverity::Ok,
            measured: format!("{qe_pct:.1}% effective QE/PDE"),
            message: "Good spectral match between scintillator emission and sensor QE/PDE curve."
                .to_string(),
            recommendation: "No action required.".to_string(),
        }
    };
    items.push(overlap_item);

    let ok_count = items
        .iter()
        .filter(|i| i.severity == DiagnosticSeverity::Ok)
        .count();
    let warning_count = items
        .iter()
        .filter(|i| i.severity == DiagnosticSeverity::Warning)
        .count();
    let critical_count = items
        .iter()
        .filter(|i| i.severity == DiagnosticSeverity::Critical)
        .count();
    let overall_status = if critical_count > 0 {
        DiagnosticSeverity::Critical
    } else if warning_count > 0 {
        DiagnosticSeverity::Warning
    } else {
        DiagnosticSeverity::Ok
    };

    PhysicsDiagnostics {
        overall_status,
        ok_count,
        warning_count,
        critical_count,
        true_rate_hz: inp.dead_time.map(|d| d.true_rate_hz),
        observed_rate_hz: inp.dead_time.map(|d| d.analytic_observed_rate_hz),
        dead_time_loss_pct: inp.dead_time.map(|d| d.dead_time_loss_pct),
        pileup_fraction_pct: inp.dead_time.map(|d| d.pileup_probability_pct),
        sipm_saturation,
        dcr_baseline,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_catalog::Catalog;
    use std::path::PathBuf;

    fn load_test_catalog() -> Catalog {
        let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("library");
        Catalog::load_from_dir(&lib).unwrap()
    }

    #[test]
    fn catches_pmt_low_hv_bias_mismatch() {
        let cat = load_test_catalog();
        let ej200 = cat.get("scint.ej200").unwrap();
        let pmt = cat.get("nnvt.n2014").unwrap();
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: ej200,
            sensor: pmt,
            bias_v: 40.7,
            temp_k: 300.0,
            rf_ohm: 50.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 200.0,
            fit_mean_mv: Some(200.0),
            baseline_noise_rms_mv: 1.0,
            effective_qe_or_pde: 0.22,
            fired_counts: &[120, 140, 150],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        });
        assert_eq!(diag.overall_status, DiagnosticSeverity::Critical);
        let bias = diag
            .items
            .iter()
            .find(|i| i.code == "bias_mismatch")
            .unwrap();
        assert_eq!(bias.severity, DiagnosticSeverity::Critical);
    }

    #[test]
    fn catches_tia_rail_clipping() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3050hs").unwrap();
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 41.0,
            temp_k: 300.0,
            rf_ohm: 500.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 28.5,
            mean_peak_mv: 3250.0,
            fit_mean_mv: Some(3280.0),
            baseline_noise_rms_mv: 2.0,
            effective_qe_or_pde: 0.38,
            fired_counts: &[300, 320, 340],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        });
        let rail = diag
            .items
            .iter()
            .find(|i| i.code == "rail_clipping")
            .unwrap();
        assert_eq!(rail.severity, DiagnosticSeverity::Critical);
        assert_eq!(diag.overall_status, DiagnosticSeverity::Critical);
    }

    #[test]
    fn catches_sipm_microcell_saturation() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3050hs").unwrap();
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 41.0,
            temp_k: 293.15,
            rf_ohm: 50.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 1200.0,
            fit_mean_mv: Some(1200.0),
            baseline_noise_rms_mv: 1.5,
            effective_qe_or_pde: 0.38,
            fired_counts: &[2200, 2400, 2600, 2800],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        });
        let sat = diag
            .items
            .iter()
            .find(|i| i.code == "sipm_saturation")
            .unwrap();
        assert_eq!(sat.severity, DiagnosticSeverity::Critical);
        assert_eq!(diag.overall_status, DiagnosticSeverity::Critical);
        // message names thresholds, the correction state and concrete fixes
        assert!(sat.message.contains("critical ≥ 40%"), "{}", sat.message);
        assert!(sat.message.contains("not applied"), "{}", sat.message);
        assert!(sat.recommendation.contains("microcells") && sat.recommendation.contains("ln(1"));
        let d = diag.sipm_saturation.as_ref().unwrap();
        assert!(!d.correction_applied);
        assert!(d.cells_needed > d.n_cells && d.light_factor_needed < 1.0);
    }

    /// Finite-microcell response: o = 1 − e^(−x), x = N_pe/N_cells. Checks the inversion,
    /// the charge deficit 1 − o/x against closed-form values and the threshold boundaries.
    #[test]
    fn sipm_saturation_numbers_match_the_microcell_model() {
        let n = 3531.0;
        // x = 1 → o = 1 − 1/e = 63.2 %, deficit 1 − o = 36.8 %
        let fired = n * (1.0 - (-1.0f64).exp());
        let s = SipmSaturation::new(fired, n, Some(3.0));
        assert!((s.p95_pe - n).abs() < 1e-6 * n);
        assert!((s.nonlinearity_pct - 100.0 * (-1.0f64).exp()).abs() < 1e-9);
        assert_eq!(s.severity(), DiagnosticSeverity::Critical);
        // pitch of a 3 mm die with 3531 cells ≈ 50 µm (S14160-3050HS)
        assert!((s.pitch_um.unwrap() - 50.5).abs() < 0.5);
        // cells needed put the p95 event exactly at the 10 % warning occupancy
        let x_new = s.p95_pe / s.cells_needed;
        assert!((1.0 - (-x_new).exp() - SIPM_WARN_OCCUPANCY).abs() < 1e-3);
        assert!((s.light_factor_needed - (-(0.9f64).ln())).abs() < 1e-9);
        // boundaries: 9.9 % ok, 10 % warning, 40 % critical; 10 % occupancy ≈ 5.1 % deficit
        assert_eq!(
            SipmSaturation::new(0.099 * n, n, None).severity(),
            DiagnosticSeverity::Ok
        );
        let w = SipmSaturation::new(0.10 * n, n, None);
        assert_eq!(w.severity(), DiagnosticSeverity::Warning);
        assert!(
            (w.nonlinearity_pct - 5.09).abs() < 0.02,
            "{}",
            w.nonlinearity_pct
        );
        assert_eq!(
            SipmSaturation::new(0.40 * n, n, None).severity(),
            DiagnosticSeverity::Critical
        );
        assert_eq!(SipmSaturation::new(0.0, n, None).nonlinearity_pct, 0.0);
    }

    #[test]
    fn nominal_setup_passes_all_six_checks() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3050hs").unwrap();
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 41.0,
            temp_k: 273.15,
            rf_ohm: 50.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 650.0,
            fit_mean_mv: Some(650.0),
            baseline_noise_rms_mv: 1.5,
            effective_qe_or_pde: 0.38,
            fired_counts: &[220, 260, 280, 310],
            calibrated_dcr_kcps: Some(120.0),
            calibrated_dcr_alpha: Some(0.0525),
            dead_time: None,
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        });
        assert_eq!(diag.overall_status, DiagnosticSeverity::Ok);
        assert_eq!(diag.ok_count, 6);
        assert_eq!(diag.warning_count, 0);
        assert_eq!(diag.critical_count, 0);
    }

    #[test]
    fn catches_high_rate_paralyzable_deadtime_and_exposes_metrics() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3050hs").unwrap();
        let dt_rep = df_engine_lod0::DeadTimeReport {
            model: df_schema::DeadTimeModel::Paralyzable,
            activity_bq: 5.0e7,
            distance_mm: 15.0,
            solid_angle_fraction: 0.02,
            dead_time_ns: 500.0,
            pileup_resolving_ns: 150.0,
            true_rate_hz: 2.5e6,
            analytic_observed_rate_hz: 2.5e6 * (-1.25_f64).exp(),
            mc_observed_rate_hz: 715_000.0,
            dead_time_loss_pct: 71.35,
            pileup_probability_pct: 31.27,
            input_events: 5000,
            recorded_events: 1430,
            pileup_events: 420,
            rejected_dead_events: 3570,
            paralyzable_peak_true_rate_hz: 2.0e6,
            paralyzable_max_observed_rate_hz: 2.0e6 / std::f64::consts::E,
            non_paralyzable_asymptote_hz: 2.0e6,
            curve: Vec::new(),
        };
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 41.0,
            temp_k: 273.15,
            rf_ohm: 50.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 650.0,
            fit_mean_mv: Some(650.0),
            baseline_noise_rms_mv: 1.5,
            effective_qe_or_pde: 0.38,
            fired_counts: &[220, 260, 280, 310],
            calibrated_dcr_kcps: Some(120.0),
            calibrated_dcr_alpha: Some(0.0525),
            dead_time: Some(&dt_rep),
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        });
        assert_eq!(diag.overall_status, DiagnosticSeverity::Critical);
        assert!((diag.dead_time_loss_pct.unwrap() - 71.35).abs() < 1e-6);
        assert!((diag.true_rate_hz.unwrap() - 2.5e6).abs() < 1e-3);
        let item = diag
            .items
            .iter()
            .find(|i| i.code == "pileup_deadtime")
            .unwrap();
        assert_eq!(item.severity, DiagnosticSeverity::Critical);
    }

    #[test]
    fn pmt_dcr_reads_dark_count_rate_hz() {
        let cat = load_test_catalog();
        let bgo = cat.get("scint.bgo").unwrap();
        let pmt = cat.get("nnvt.n2014").unwrap();
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: bgo,
            sensor: pmt,
            bias_v: 950.0,
            temp_k: 293.15,
            rf_ohm: 50.0,
            bw_mhz: 300.0,
            rail_mv: 5000.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 500.0,
            fit_mean_mv: Some(500.0),
            baseline_noise_rms_mv: 1.0,
            effective_qe_or_pde: 0.16,
            fired_counts: &[200, 220, 240],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        });
        let item = diag
            .items
            .iter()
            .find(|i| i.code == "pileup_deadtime")
            .unwrap();
        assert_eq!(item.severity, DiagnosticSeverity::Ok, "{}", item.measured);
        assert_eq!(diag.overall_status, DiagnosticSeverity::Ok);
    }

    #[test]
    fn sipm_datasheet_dcr_uses_reference_temperature_k() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3050hs").unwrap();
        // S14160-3050HS datasheet: 500 kcps at reference_temperature_k = 298.15 K.
        // At T = 273.15 K (dT = -25 K, alpha = 0.0525 /K): DCR = 500 * exp(-1.3125) = 134.6 kcps,
        // tau_dead = 135 ns -> 1 - exp(-0.01817) = 1.80% (< 2% OK).
        // With the old hardcoded 293.15 K reference, dT = -20 K gave 175.0 kcps -> 2.33% (false Warn).
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 40.7,
            temp_k: 273.15,
            rf_ohm: 50.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 650.0,
            fit_mean_mv: Some(650.0),
            baseline_noise_rms_mv: 1.0,
            effective_qe_or_pde: 0.38,
            fired_counts: &[220, 260, 280, 310],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: None,
            photopeak_pe: None,
        });
        let item = diag
            .items
            .iter()
            .find(|i| i.code == "pileup_deadtime")
            .unwrap();
        assert_eq!(item.severity, DiagnosticSeverity::Ok, "{}", item.measured);
    }

    #[test]
    fn default_lyso_sipm_tia_example_passes_all_physics_checks() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cat = Catalog::load_from_dir(&root.join("library")).unwrap();
        let raw = std::fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let proj: df_schema::ProjectFile = serde_json::from_str(&raw).unwrap();
        let cache = std::env::temp_dir().join("df_test_lyso_example_diag_clean");
        let _ = std::fs::remove_dir_all(&cache);
        let orch = crate::Orchestrator::new(cache.clone(), crate::HardwareSummary::default());
        let opts = crate::RunOptions {
            lod_override: Some(df_schema::FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };
        let rep = orch.run(&proj, &cat, &opts).unwrap();
        let _ = std::fs::remove_dir_all(&cache);
        let diag = rep.diagnostics.expect("diagnostics present");
        assert_eq!(
            diag.overall_status,
            DiagnosticSeverity::Ok,
            "expected all 6 physics checks OK, got: {:#?}",
            diag.items
        );
        assert_eq!(diag.ok_count, 6);
        assert_eq!(diag.warning_count, 0);
        assert_eq!(diag.critical_count, 0);
    }

    #[test]
    fn high_threshold_lyso_700kcps_dcr_is_ok() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3015ps").unwrap();
        // 511 keV LYSO (~2075 p.e.) + 700 kcps @ 298.15 K, trigger threshold = 100 p.e.
        let spe_mv = 0.42;
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 42.0,
            temp_k: 298.15,
            rf_ohm: 330.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 850.0,
            fit_mean_mv: Some(850.0),
            baseline_noise_rms_mv: 0.2,
            effective_qe_or_pde: 0.29,
            fired_counts: &[2000, 2050, 2100, 2150],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: Some(100.0 * spe_mv),
            single_pe_mv: Some(spe_mv),
            crosstalk_prob: Some(0.02),
            photopeak_pe: Some(2075.0),
        });
        let item = diag
            .items
            .iter()
            .find(|i| i.code == "pileup_deadtime")
            .unwrap();
        assert_eq!(item.severity, DiagnosticSeverity::Ok, "{}", item.message);
        assert_eq!(diag.overall_status, DiagnosticSeverity::Ok);
        assert!(!item.message.contains("conservative estimate"));
        let base = diag.dcr_baseline.as_ref().expect("dcr_baseline present");
        assert!((base.trigger_threshold_pe.unwrap() - 100.0).abs() < 1e-9);
        assert!(base.above_threshold_rate_hz < 1e-12);
        // mu_dark = 700 kcps * 120 ns = 0.084 p.e.
        assert!(
            (base.mu_dark_pe - 0.084).abs() < 1e-4,
            "{}",
            base.mu_dark_pe
        );
        let expect_res = (0.084_f64).sqrt() / 2075.0;
        assert!(
            (base.resolution_contrib_frac.unwrap() - expect_res).abs() < 1e-6,
            "{base:?}"
        );
        assert!(base.summary.contains("√μ_dark/N_pe"), "{}", base.summary);
    }

    #[test]
    fn low_threshold_half_pe_high_dcr_warns_or_critical() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3015ps").unwrap();
        let spe_mv = 0.42;
        // 0.5 p.e. threshold -> P(>= 0.5 p.e.) = 1.0 -> full 700 kcps triggers -> 8.06% (Warning)
        let diag_warn = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 42.0,
            temp_k: 298.15,
            rf_ohm: 330.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 850.0,
            fit_mean_mv: Some(850.0),
            baseline_noise_rms_mv: 0.2,
            effective_qe_or_pde: 0.29,
            fired_counts: &[2000, 2050, 2100],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: Some(0.5 * spe_mv),
            single_pe_mv: Some(spe_mv),
            crosstalk_prob: Some(0.02),
            photopeak_pe: Some(2050.0),
        });
        let item_w = diag_warn
            .items
            .iter()
            .find(|i| i.code == "pileup_deadtime")
            .unwrap();
        assert_eq!(
            item_w.severity,
            DiagnosticSeverity::Warning,
            "{}",
            item_w.measured
        );
        let base_w = diag_warn.dcr_baseline.as_ref().unwrap();
        assert!((base_w.above_threshold_rate_hz - 700e3).abs() < 1.0);

        // 0.5 p.e. threshold + 1500 kcps -> 16.5% -> Critical
        let diag_crit = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 42.0,
            temp_k: 298.15,
            rf_ohm: 330.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 850.0,
            fit_mean_mv: Some(850.0),
            baseline_noise_rms_mv: 0.2,
            effective_qe_or_pde: 0.29,
            fired_counts: &[2000, 2050, 2100],
            calibrated_dcr_kcps: Some(1500.0),
            calibrated_dcr_alpha: Some(0.0),
            dead_time: None,
            trigger_threshold_mv: Some(0.5 * spe_mv),
            single_pe_mv: Some(spe_mv),
            crosstalk_prob: Some(0.02),
            photopeak_pe: Some(2050.0),
        });
        let item_c = diag_crit
            .items
            .iter()
            .find(|i| i.code == "pileup_deadtime")
            .unwrap();
        assert_eq!(
            item_c.severity,
            DiagnosticSeverity::Critical,
            "{}",
            item_c.measured
        );
    }

    #[test]
    fn unknown_threshold_uses_conservative_dcr_estimate() {
        let cat = load_test_catalog();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3015ps").unwrap();
        let diag = evaluate_physics_diagnostics(&DiagnosticsInput {
            scint: lyso,
            sensor: sipm,
            bias_v: 42.0,
            temp_k: 298.15,
            rf_ohm: 330.0,
            bw_mhz: 150.0,
            rail_mv: 3300.0,
            clipped_fraction_pct: 0.0,
            mean_peak_mv: 850.0,
            fit_mean_mv: Some(850.0),
            baseline_noise_rms_mv: 0.2,
            effective_qe_or_pde: 0.29,
            fired_counts: &[2000, 2050, 2100],
            calibrated_dcr_kcps: None,
            calibrated_dcr_alpha: None,
            dead_time: None,
            trigger_threshold_mv: None,
            single_pe_mv: None,
            crosstalk_prob: Some(0.02),
            photopeak_pe: Some(2050.0),
        });
        let item = diag
            .items
            .iter()
            .find(|i| i.code == "pileup_deadtime")
            .unwrap();
        assert_eq!(
            item.severity,
            DiagnosticSeverity::Warning,
            "{}",
            item.measured
        );
        assert!(
            item.message
                .contains("trigger threshold unknown — conservative estimate"),
            "{}",
            item.message
        );
    }
}

#[cfg(test)]
#[path = "diagnostics_threshold_tests.rs"]
mod diagnostics_threshold_tests;
