pub mod bundle;
pub mod hardware;
pub mod spectroscopy;

pub use bundle::{
    build_reproducible_bundle, build_zip_archive, BundleExportRequest, BundleManifest,
    ManifestEntry,
};
pub use hardware::{
    analyze_hardware_csv, ingest_live_daq_stream, HardwareBridgeReport, HardwareBridgeRequest,
    LiveDaqIngestRequest, LiveDaqReport,
};
pub use spectroscopy::{
    analyze_roi_and_currie_mda, analyze_spectroscopy, fit_energy_calibration,
    subtract_scaled_background, BackgroundSubtractionResult, CalibrationOrder,
    CalibrationPeakInput, EnergyCalibrationResult, RoiMdaInput, RoiMdaResult,
    SpectroscopyAnalyzeReport, SpectroscopyAnalyzeRequest, CURRIE_K_95,
};

use serde::{Deserialize, Serialize};

const ELEM_CHARGE_C: f64 = 1.602_176_634e-19;
const FWHM_FACTOR: f64 = 2.354_820_045;

#[derive(Debug, Clone, Deserialize)]
pub struct ExpCompareRequest {
    pub sim_x: Vec<f64>,
    pub sim_counts: Vec<f64>,
    pub exp_text: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpCompareReport {
    pub label: String,
    pub parsed_points: usize,
    pub scale_factor: f64,
    pub chi2: f64,
    pub dof: usize,
    pub chi2_per_dof: f64,
    pub ks_statistic: f64,
    pub pearson_r: f64,
    pub nrmse_pct: f64,
    pub aligned_exp_counts: Vec<f64>,
    pub scaled_sim_counts: Vec<f64>,
    pub pull_residuals: Vec<f64>,
    pub summary: String,
}

pub fn parse_xy_table(text: &str) -> Result<Vec<(Option<f64>, f64)>, String> {
    let mut rows = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with('%')
            || line.starts_with("//")
        {
            continue;
        }
        let cleaned = line.replace([',', ';', '\t'], " ");
        let nums: Vec<f64> = cleaned
            .split_whitespace()
            .filter_map(|tok| tok.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .collect();
        if nums.len() >= 2 {
            rows.push((Some(nums[0]), nums[1].max(0.0)));
        } else if nums.len() == 1 {
            rows.push((None, nums[0].max(0.0)));
        }
    }
    if rows.len() < 4 {
        return Err(
            "Experimental file requires >= 4 numeric rows ('x, counts' or 1-column counts)."
                .to_string(),
        );
    }
    Ok(rows)
}

fn interp_sorted(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[xs.len() - 1] {
        return ys[ys.len() - 1];
    }
    let idx = xs.partition_point(|&v| v < x);
    let i1 = idx.min(xs.len() - 1);
    let i0 = i1.saturating_sub(1);
    let dx = (xs[i1] - xs[i0]).abs();
    if dx < 1e-12 {
        return ys[i0];
    }
    let frac = (x - xs[i0]) / (xs[i1] - xs[i0]);
    (ys[i0] + frac * (ys[i1] - ys[i0])).max(0.0)
}

pub fn compare_experimental_spectrum(req: &ExpCompareRequest) -> Result<ExpCompareReport, String> {
    let n = req.sim_x.len();
    if n < 4 || n != req.sim_counts.len() {
        return Err(
            "Simulated spectrum needs matching x and counts arrays (>= 4 bins).".to_string(),
        );
    }

    let parsed = parse_xy_table(&req.exp_text)?;
    let has_x = parsed.iter().all(|(ox, _)| ox.is_some());

    let aligned_exp: Vec<f64> = if has_x {
        let mut pairs: Vec<(f64, f64)> = parsed
            .iter()
            .filter_map(|(ox, y)| ox.map(|x| (x, *y)))
            .collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let xs: Vec<f64> = pairs.iter().map(|p| p.0).collect();
        let ys: Vec<f64> = pairs.iter().map(|p| p.1).collect();
        req.sim_x
            .iter()
            .map(|&x| interp_sorted(&xs, &ys, x))
            .collect()
    } else {
        let ys: Vec<f64> = parsed.iter().map(|(_, y)| *y).collect();
        let m = ys.len();
        let x0 = req.sim_x[0];
        let x1 = req.sim_x[n - 1];
        let xs: Vec<f64> = (0..m)
            .map(|i| x0 + (x1 - x0) * (i as f64) / ((m - 1).max(1) as f64))
            .collect();
        req.sim_x
            .iter()
            .map(|&x| interp_sorted(&xs, &ys, x))
            .collect()
    };

    let (mut num, mut den) = (0.0, 0.0);
    for (&s, &o) in req.sim_counts.iter().zip(&aligned_exp) {
        num += s * o;
        den += s * s;
    }
    let scale_factor = if den > 1e-12 && num > 0.0 {
        num / den
    } else {
        1.0
    };
    let scaled_sim: Vec<f64> = req.sim_counts.iter().map(|&s| s * scale_factor).collect();

    let mut chi2 = 0.0;
    let mut active_bins = 0usize;
    let mut pull_residuals = Vec::with_capacity(n);
    let mut sq_err_sum = 0.0;
    for (&o, &e) in aligned_exp.iter().zip(&scaled_sim) {
        let var = o.max(e).max(1.0);
        let diff = o - e;
        pull_residuals.push(diff / var.sqrt());
        sq_err_sum += diff * diff;
        if o > 0.5 || e > 0.5 {
            chi2 += (diff * diff) / var;
            active_bins += 1;
        }
    }
    let dof = active_bins.saturating_sub(1).max(1);
    let chi2_per_dof = chi2 / (dof as f64);

    let mean_o = aligned_exp.iter().sum::<f64>() / (n as f64);
    let mean_e = scaled_sim.iter().sum::<f64>() / (n as f64);
    let (mut cov, mut var_o, mut var_e) = (0.0, 0.0, 0.0);
    for (&o, &e) in aligned_exp.iter().zip(&scaled_sim) {
        let do_ = o - mean_o;
        let de_ = e - mean_e;
        cov += do_ * de_;
        var_o += do_ * do_;
        var_e += de_ * de_;
    }
    let pearson_r = if var_o > 1e-12 && var_e > 1e-12 {
        (cov / (var_o * var_e).sqrt()).clamp(-1.0, 1.0)
    } else {
        0.0
    };

    let peak_o = aligned_exp.iter().copied().fold(1.0_f64, f64::max);
    let nrmse_pct = ((sq_err_sum / (n as f64)).sqrt() / peak_o) * 100.0;

    let sum_o = aligned_exp.iter().sum::<f64>().max(1e-12);
    let sum_e = scaled_sim.iter().sum::<f64>().max(1e-12);
    let (mut cdf_o, mut cdf_e, mut ks_statistic) = (0.0, 0.0, 0.0_f64);
    for (&o, &e) in aligned_exp.iter().zip(&scaled_sim) {
        cdf_o += o / sum_o;
        cdf_e += e / sum_e;
        ks_statistic = ks_statistic.max((cdf_o - cdf_e).abs());
    }

    let label = req
        .label
        .clone()
        .unwrap_or_else(|| "Experimental Dataset".to_string());
    let summary = format!(
        "{label}: chi2/dof = {chi2_per_dof:.3} (dof={dof}), KS D = {ks_statistic:.4}, Pearson r = {pearson_r:.4}, NRMSE = {nrmse_pct:.2}%, scale = {scale_factor:.3}x."
    );

    Ok(ExpCompareReport {
        label,
        parsed_points: parsed.len(),
        scale_factor,
        chi2,
        dof,
        chi2_per_dof,
        ks_statistic,
        pearson_r,
        nrmse_pct,
        aligned_exp_counts: aligned_exp,
        scaled_sim_counts: scaled_sim,
        pull_residuals,
        summary,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolutionBudgetRequest {
    pub total_resolution_pct: f64,
    pub photopeak_mv: f64,
    pub baseline_noise_rms_mv: f64,
    pub mean_charge_pc: f64,
    #[serde(default = "default_gain")]
    pub sensor_gain: f64,
    #[serde(default = "default_enf")]
    pub excess_noise_factor: f64,
}

fn default_gain() -> f64 {
    1.7e6
}

fn default_enf() -> f64 {
    1.18
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolutionBudget {
    pub estimated_n_pe: f64,
    pub r_total_pct: f64,
    pub r_stat_pct: f64,
    pub r_enf_pct: f64,
    pub r_elec_pct: f64,
    pub r_intrinsic_pct: f64,
    pub share_stat_pct: f64,
    pub share_enf_pct: f64,
    pub share_elec_pct: f64,
    pub share_intrinsic_pct: f64,
    pub dominant_source: String,
    pub recommendation: String,
}

pub fn compute_resolution_budget(req: &ResolutionBudgetRequest) -> ResolutionBudget {
    let r_tot = req.total_resolution_pct.max(0.01);
    let gain = req.sensor_gain.max(1.0);
    let enf = req.excess_noise_factor.max(1.0);

    let n_pe = ((req.mean_charge_pc.max(1e-3) * 1e-12) / (ELEM_CHARGE_C * gain)).max(1.0);
    let r_stat = (FWHM_FACTOR / n_pe.sqrt()) * 100.0;
    let r_enf = (FWHM_FACTOR * ((enf - 1.0) / n_pe).sqrt()) * 100.0;
    let r_elec = if req.photopeak_mv > 1e-3 {
        (FWHM_FACTOR * req.baseline_noise_rms_mv.max(0.0) / req.photopeak_mv) * 100.0
    } else {
        0.0
    };

    let known_var = r_stat * r_stat + r_enf * r_enf + r_elec * r_elec;
    let r_intr = (r_tot * r_tot - known_var).max(0.0).sqrt();
    let norm_var = (known_var + r_intr * r_intr).max(1e-9);

    let share_stat = (r_stat * r_stat / norm_var) * 100.0;
    let share_enf = (r_enf * r_enf / norm_var) * 100.0;
    let share_elec = (r_elec * r_elec / norm_var) * 100.0;
    let share_intr = (r_intr * r_intr / norm_var) * 100.0;

    let pairs = [
        ("Photon Statistics (Poisson)", share_stat),
        ("Sensor Excess Noise (ENF / Crosstalk)", share_enf),
        ("Front-End Electronic Noise", share_elec),
        ("Intrinsic / Geometric Non-Uniformity", share_intr),
    ];
    let dominant = pairs
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| *k)
        .unwrap_or("Photon Statistics (Poisson)");

    let recommendation = match dominant {
        "Photon Statistics (Poisson)" => {
            "Photon-statistics limited: improving optical LCE (PTFE/ESR wrap, optical coupling) or PDE/QE gives the strongest FWHM reduction."
        }
        "Sensor Excess Noise (ENF / Crosstalk)" => {
            "Excess-noise limited: lowering SiPM overvoltage reduces optical crosstalk/afterpulsing and narrows FWHM."
        }
        "Front-End Electronic Noise" => {
            "Electronics-noise limited: increase TIA R_f within rail headroom or reduce input capacitance / bandwidth."
        }
        _ => {
            "Intrinsic/geometric non-uniformity dominated: inspect crystal non-proportionality, aspect ratio, or DOI light loss."
        }
    };

    ResolutionBudget {
        estimated_n_pe: n_pe,
        r_total_pct: r_tot,
        r_stat_pct: r_stat,
        r_enf_pct: r_enf,
        r_elec_pct: r_elec,
        r_intrinsic_pct: r_intr,
        share_stat_pct: share_stat,
        share_enf_pct: share_enf,
        share_elec_pct: share_elec,
        share_intrinsic_pct: share_intr,
        dominant_source: dominant.to_string(),
        recommendation: recommendation.to_string(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CoincVcdRequest {
    pub mode: String,
    pub threshold_mv: f64,
    #[serde(default = "default_pulse_width")]
    pub pulse_width_ns: f64,
    pub scatter_sample: Vec<[f64; 4]>,
}

fn default_pulse_width() -> f64 {
    15.0
}

#[derive(Debug, Clone, Serialize)]
pub struct VcdExportResponse {
    pub filename: String,
    pub event_count: usize,
    pub vcd_content: String,
}

pub fn generate_coinc_vcd(req: &CoincVcdRequest) -> VcdExportResponse {
    let pw_ps = (req.pulse_width_ns.clamp(2.0, 500.0) * 1000.0).round() as u64;
    let spacing_ps: u64 = 100_000;
    let mut events: Vec<(u64, char, u8)> = Vec::new();

    for (idx, pt) in req.scatter_sample.iter().take(120).enumerate() {
        let base_ps = 20_000 + (idx as u64) * spacing_ps;
        let dt_ps = (pt[2] * 1000.0).round() as i64;
        let is_true = pt[3] < 0.5;

        let t1_start = base_ps;
        let t1_end = t1_start + pw_ps;
        let t2_start = (base_ps as i64 + dt_ps).max(1_000) as u64;
        let t2_end = t2_start + pw_ps;

        events.push((t1_start, '!', 1));
        events.push((t1_end, '!', 0));
        events.push((t2_start, '"', 1));
        events.push((t2_end, '"', 0));

        let ov_start = t1_start.max(t2_start);
        let ov_end = t1_end.min(t2_end);
        if ov_end > ov_start {
            events.push((ov_start, '#', 1));
            events.push((ov_end, '#', 0));
            if is_true {
                events.push((ov_start, '$', 1));
                events.push((ov_end, '$', 0));
            }
        }
    }
    events.sort_by_key(|e| (e.0, e.1));

    let mut out = String::new();
    out.push_str("$date\n  2026-12-06\n$end\n");
    out.push_str(&format!(
        "$version\n  DetForge Studio v{}\n$end\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(&format!(
        "$comment\n  Digital trigger & coincidence trace (mode={}, threshold={:.1} mV) for GTKWave/STM32/FPGA\n$end\n",
        req.mode, req.threshold_mv
    ));
    out.push_str("$timescale 1ps $end\n");
    out.push_str("$scope module detforge_coinc $end\n");
    out.push_str("$var wire 1 ! CH1_DISC $end\n");
    out.push_str("$var wire 1 \" CH2_DISC $end\n");
    out.push_str("$var wire 1 # COINC_AND $end\n");
    out.push_str("$var wire 1 $ TRUE_EVENT $end\n");
    out.push_str("$upscope $end\n");
    out.push_str("$enddefinitions $end\n");
    out.push_str("#0\n0!\n0\"\n0#\n0$\n");

    let mut cur_t: Option<u64> = None;
    for (t_ps, sym, val) in events {
        if cur_t != Some(t_ps) {
            out.push_str(&format!("#{t_ps}\n"));
            cur_t = Some(t_ps);
        }
        out.push_str(&format!("{val}{sym}\n"));
    }

    VcdExportResponse {
        filename: format!("detforge_{}_logic.vcd", req.mode.replace(' ', "_")),
        event_count: req.scatter_sample.len().min(120),
        vcd_content: out,
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LatexStageDto {
    pub stage: String,
    pub status: String,
    pub cache_key: String,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LatexParamDto {
    pub name: String,
    pub expr: String,
    pub unit: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolutionBudgetDto {
    pub estimated_n_pe: f64,
    pub r_stat_pct: f64,
    pub r_enf_pct: f64,
    pub r_elec_pct: f64,
    pub r_intrinsic_pct: f64,
    pub dominant_source: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LatexReportRequest {
    pub project_name: String,
    pub resolved_lod: String,
    pub transport_backend: String,
    pub electronics_backend: String,
    pub parameters: Vec<LatexParamDto>,
    pub stages: Vec<LatexStageDto>,
    pub detected_fraction_pct: f64,
    pub effective_pde_pct: f64,
    pub mean_charge_pc: f64,
    pub baseline_noise_rms_mv: f64,
    pub photopeak_mv: Option<f64>,
    pub photopeak_err_mv: Option<f64>,
    pub fwhm_mv: Option<f64>,
    pub resolution_pct: Option<f64>,
    pub r_squared: Option<f64>,
    pub mca_x_mv: Vec<f64>,
    pub mca_counts: Vec<f64>,
    pub mca_fit: Vec<f64>,
    #[serde(default)]
    pub budget: Option<ResolutionBudgetDto>,
    #[serde(default)]
    pub exp_summary: Option<String>,
    #[serde(default)]
    pub coinc_summary: Option<String>,
    #[serde(default)]
    pub field_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LatexExportResponse {
    pub filename: String,
    pub tex_content: String,
}

fn tex_escape(s: &str) -> String {
    s.replace('\\', "\\textbackslash{}")
        .replace('&', "\\&")
        .replace('%', "\\%")
        .replace('$', "\\$")
        .replace('#', "\\#")
        .replace('_', "\\_")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .replace('^', "\\^{}")
        .replace('~', "\\~{}")
}

pub fn generate_latex_report(req: &LatexReportRequest) -> LatexExportResponse {
    let proj_esc = tex_escape(&req.project_name);
    let peak_str = match (req.photopeak_mv, req.photopeak_err_mv) {
        (Some(m), Some(e)) => format!("{m:.2} \\pm {e:.2}\\,\\text{{mV}}"),
        (Some(m), None) => format!("{m:.2}\\,\\text{{mV}}"),
        _ => "\\text{N/A}".to_string(),
    };
    let res_str = req
        .resolution_pct
        .map(|r| format!("{r:.2}\\%"))
        .unwrap_or_else(|| "N/A".to_string());
    let fwhm_str = req
        .fwhm_mv
        .map(|f| format!("{f:.2}\\,\\text{{mV}}"))
        .unwrap_or_else(|| "N/A".to_string());
    let r2_str = req
        .r_squared
        .map(|r| format!("{r:.4}"))
        .unwrap_or_else(|| "N/A".to_string());

    let mut param_rows = String::new();
    for p in &req.parameters {
        param_rows.push_str(&format!(
            "    \\texttt{{{}}} & \\texttt{{{}}} & {} \\\\\n",
            tex_escape(&p.name),
            tex_escape(&p.expr),
            tex_escape(&p.unit)
        ));
    }

    let mut stage_rows = String::new();
    for st in &req.stages {
        stage_rows.push_str(&format!(
            "    \\texttt{{{}}} & {} & \\texttt{{{}}} & {:.2} \\\\\n",
            tex_escape(&st.stage),
            tex_escape(&st.status),
            tex_escape(&st.cache_key),
            st.elapsed_ms
        ));
    }

    let mut mca_coords = String::new();
    let mut fit_coords = String::new();
    for (idx, (&x, &c)) in req.mca_x_mv.iter().zip(&req.mca_counts).enumerate() {
        mca_coords.push_str(&format!("({x:.2},{c:.1}) "));
        if let Some(&fv) = req.mca_fit.get(idx) {
            fit_coords.push_str(&format!("({x:.2},{fv:.2}) "));
        }
    }

    let budget_sec = if let Some(b) = &req.budget {
        format!(
            "\n\\section{{Energy Resolution Variance Budget}}\n\
             Using Knoll quadrature decomposition $R_{{\\mathrm{{total}}}}^2 = R_{{\\mathrm{{stat}}}}^2 + R_{{\\mathrm{{ENF}}}}^2 + R_{{\\mathrm{{elec}}}}^2 + R_{{\\mathrm{{intr}}}}^2$ with $N_{{\\mathrm{{pe}}}} \\approx {:.0}$:\n\
             \\begin{{itemize}}\n\
               \\item Photon counting statistics: $R_{{\\mathrm{{stat}}}} = {:.2}\\%$\n\
               \\item Sensor excess noise (ENF): $R_{{\\mathrm{{ENF}}}} = {:.2}\\%$\n\
               \\item Electronic baseline noise: $R_{{\\mathrm{{elec}}}} = {:.3}\\%$\n\
               \\item Intrinsic / geometric residual: $R_{{\\mathrm{{intr}}}} = {:.2}\\%$\n\
               \\item Dominant contributor: \\textbf{{{}}}\n\
             \\end{{itemize}}\n",
            b.estimated_n_pe,
            b.r_stat_pct,
            b.r_enf_pct,
            b.r_elec_pct,
            b.r_intrinsic_pct,
            tex_escape(&b.dominant_source),
        )
    } else {
        String::new()
    };

    let mut extra_sec = String::new();
    if let Some(exp) = &req.exp_summary {
        extra_sec.push_str(&format!(
            "\n\\section{{Experimental Benchmark Comparison}}\n{}\n",
            tex_escape(exp)
        ));
    }
    if let Some(fld) = &req.field_summary {
        extra_sec.push_str(&format!(
            "\n\\section{{COMSOL Field \\& Shockley--Ramo Induction}}\n{}\n",
            tex_escape(fld)
        ));
    }
    if let Some(coinc) = &req.coinc_summary {
        extra_sec.push_str(&format!(
            "\n\\section{{Dual-Channel Coincidence \\& Time-of-Flight (TOF)}}\n{}\n",
            tex_escape(coinc)
        ));
    }

    let tex = format!(
        r#"\documentclass[11pt,a4paper]{{article}}
\usepackage[margin=2.2cm]{{geometry}}
\usepackage{{amsmath,amssymb,booktabs,pgfplots,hyperref}}
\pgfplotsset{{compat=1.18}}

\title{{\textbf{{DetForge Studio Multiphysics Simulation Report}}\\ \large {proj_esc}}}
\author{{DetForge Studio}}
\date{{\today}}

\begin{{document}}
\maketitle

\begin{{abstract}}
Reproducible detector simulation executed in \textbf{{DetForge Studio}} (\texttt{{{lod}}}: \texttt{{{tr}}} $\rightarrow$ \texttt{{{el}}}). Interaction efficiency: {eff:.2}\%, spectral-overlap PDE/QE: {pde:.2}\%, mean charge: {q:.2}\,pC, baseline noise: {noise:.3}\,mV RMS. Gaussian fit: $\mu = {peak_str}$, $\mathrm{{FWHM}} = {fwhm_str}$, $R = {res_str}$, $R^2 = {r2_str}$.
\end{{abstract}}

\section{{Detector Parameters}}
\begin{{table}}[h!]
\centering
\begin{{tabular}}{{lll}}
\toprule
\textbf{{Parameter}} & \textbf{{Expression}} & \textbf{{Unit}} \\
\midrule
{param_rows}\bottomrule
\end{{tabular}}
\end{{table}}

\section{{SHA-256 DAG Provenance}}
\begin{{table}}[h!]
\centering
\begin{{tabular}}{{lllr}}
\toprule
\textbf{{Stage}} & \textbf{{Status}} & \textbf{{SHA-256 Key}} & \textbf{{Runtime (ms)}} \\
\midrule
{stage_rows}\bottomrule
\end{{tabular}}
\end{{table}}

\section{{MCA Pulse-Height Spectroscopy}}
\begin{{figure}}[h!]
\centering
\begin{{tikzpicture}}
\begin{{axis}}[width=0.92\textwidth,height=6.5cm,xlabel={{Pulse Height (mV)}},ylabel={{Counts}},grid=major,legend pos=north east]
\addplot[ybar,bar width=3pt,fill=cyan!45,draw=cyan!80!black] coordinates {{{mca_coords}}};
\addlegendentry{{Simulated MCA}}
\addplot[thick,orange!90!black,smooth] coordinates {{{fit_coords}}};
\addlegendentry{{Gaussian Fit ($R^2={r2_str}$)}}
\end{{axis}}
\end{{tikzpicture}}
\end{{figure}}
{budget_sec}{extra_sec}
\section{{Software Citation}}
\begin{{verbatim}}
@software{{karaduman2026detforge,
  author  = {{Burhan Karaduman}},
  title   = {{DetForge Studio: Local Multiphysics Detector Simulation Workbench}},
  version = {{0.8.0}},
  year    = {{2026}},
  url     = {{https://github.com/BurhanKARADUMAN}}
}}
\end{{verbatim}}
\end{{document}}
"#,
        lod = tex_escape(&req.resolved_lod),
        tr = tex_escape(&req.transport_backend),
        el = tex_escape(&req.electronics_backend),
        eff = req.detected_fraction_pct,
        pde = req.effective_pde_pct,
        q = req.mean_charge_pc,
        noise = req.baseline_noise_rms_mv,
    );

    LatexExportResponse {
        filename: "detforge_academic_report.tex".to_string(),
        tex_content: tex,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_spectrum_has_zero_chi2_and_ks() {
        let xs: Vec<f64> = (0..20).map(|i| 100.0 + (i as f64) * 20.0).collect();
        let ys: Vec<f64> = xs
            .iter()
            .map(|&x| 120.0 * (-0.5 * ((x - 300.0) / 35.0).powi(2)).exp())
            .collect();
        let exp_text: String = xs
            .iter()
            .zip(&ys)
            .map(|(x, y)| format!("{x:.2},{y:.4}"))
            .collect::<Vec<_>>()
            .join("\n");
        let rep = compare_experimental_spectrum(&ExpCompareRequest {
            sim_x: xs,
            sim_counts: ys,
            exp_text,
            label: Some("Self-Test".to_string()),
        })
        .unwrap();
        assert!(rep.chi2_per_dof < 1e-6);
        assert!(rep.ks_statistic < 1e-6);
        assert!(rep.pearson_r > 0.9999);
    }

    #[test]
    fn resolution_budget_sums_in_quadrature() {
        let b = compute_resolution_budget(&ResolutionBudgetRequest {
            total_resolution_pct: 6.75,
            photopeak_mv: 1757.7,
            baseline_noise_rms_mv: 0.024,
            mean_charge_pc: 553.95,
            sensor_gain: 1.7e6,
            excess_noise_factor: 1.18,
        });
        let quad = (b.r_stat_pct.powi(2)
            + b.r_enf_pct.powi(2)
            + b.r_elec_pct.powi(2)
            + b.r_intrinsic_pct.powi(2))
        .sqrt();
        assert!((quad - b.r_total_pct).abs() < 1e-6);
    }

    #[test]
    fn generates_valid_vcd_and_latex_report() {
        let vcd = generate_coinc_vcd(&CoincVcdRequest {
            mode: "muon-hodoscope".to_string(),
            threshold_mv: 25.0,
            pulse_width_ns: 15.0,
            scatter_sample: vec![[120.0, 115.0, 1.05, 0.0], [45.0, 50.0, 9.5, 1.0]],
        });
        assert!(vcd.vcd_content.contains("$timescale 1ps $end"));
        assert!(vcd.vcd_content.contains("COINC_AND"));
        assert!(vcd.vcd_content.contains("DetForge Studio"));
        assert!(!vcd.vcd_content.contains("Made by"));

        let tex = generate_latex_report(&LatexReportRequest {
            project_name: "LYSO_SiPM_Test".to_string(),
            resolved_lod: "Lod2".to_string(),
            transport_backend: "geant4-11.2-wsl2-optical".to_string(),
            electronics_backend: "spice:ltspice-win".to_string(),
            parameters: vec![LatexParamDto {
                name: "R_f".to_string(),
                expr: "150.0".to_string(),
                unit: "Ohm".to_string(),
            }],
            stages: vec![LatexStageDto {
                stage: "2_transport".to_string(),
                status: "CACHE_HIT".to_string(),
                cache_key: "ad53edc25d4a8c36".to_string(),
                elapsed_ms: 7.21,
            }],
            detected_fraction_pct: 78.4,
            effective_pde_pct: 45.4,
            mean_charge_pc: 553.95,
            baseline_noise_rms_mv: 0.024,
            photopeak_mv: Some(1757.73),
            photopeak_err_mv: Some(1.16),
            fwhm_mv: Some(118.64),
            resolution_pct: Some(6.75),
            r_squared: Some(0.9944),
            mca_x_mv: vec![1600.0, 1750.0, 1900.0],
            mca_counts: vec![12.0, 95.0, 14.0],
            mca_fit: vec![11.5, 94.2, 13.8],
            budget: None,
            exp_summary: None,
            coinc_summary: None,
            field_summary: None,
        });
        assert!(tex.tex_content.contains("\\documentclass"));
        assert!(tex.tex_content.contains("Burhan Karaduman")); // BibTeX citation
        assert!(!tex.tex_content.contains("Made by"));
    }
}
