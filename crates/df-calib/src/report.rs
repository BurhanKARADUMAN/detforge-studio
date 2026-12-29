//! Comparison report exporter (JSON + self-contained XSS-safe HTML).
//!
//! Captures full provenance and comparison metrics for a measurement-vs-simulation comparison:
//! - SHA-256 digests of every input file used (measurement file, archived simulation files, etc.)
//! - DetForge Studio version and build hash (plus archived run version when available)
//! - Input parameters (setup form, compare options, run ID, study ID, simulation seed, extras)
//! - Normalization mode, factor, axis scale/shift, uncertainty model, and comparison window
//! - Goodness of fit (`chi2`, `ndf`, `chi2/ndf`, counting-statistics `chi2/ndf`, KS test)
//! - Photopeak position and FWHM / resolution differences (`meas - sim`)
//! - Calibration ("ayar") vs validation ("sınama") split status and independent validation verdict
//! - Explicit warnings (synthetic data, leakage, closed gate, peak fallback, caller warnings)
//!
//! Every user-supplied or dynamic text string rendered into HTML (including inline SVG labels)
//! passes through [`escape_html`] and the HTML document contains no `<script>` blocks.

use crate::compare::{
    CompareOptions, Comparison, NormalizationMode, Peak, PeakEstimationMethod, UncertaintyMode,
    UncertaintyModel,
};
use crate::split::{DatasetSplit, SplitAudit};
use crate::userdata::{UserGate, UserSetup, NOT_A_MEASUREMENT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

/// Schema identifier for exported JSON comparison reports.
pub const COMPARISON_REPORT_SCHEMA: &str = "detforge.comparison.report/v1";

/// Provenance label attached to client-supplied key/value annotations (`user_notes`) so they are
/// never mistaken for server-computed inputs or provenance.
pub const USER_DECLARATION_LABEL: &str = "kullanıcı beyanı / user-declared";

/// Escapes HTML/XML metacharacters (`&`, `<`, `>`, `"`, `'`) so untrusted user text
/// cannot inject markup, break out of attributes, or execute scripts inside HTML or SVG.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn finite_opt(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

fn now_unix_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns the current report exporter version string (`<version>+<build_hash>`).
pub fn current_exporter_version() -> String {
    format!(
        "{}+{}",
        df_core::version::VERSION,
        df_core::version::BUILD_HASH
    )
}

fn norm_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

fn check_finite(field: &str, v: f64) -> Result<(), String> {
    if v.is_finite() {
        Ok(())
    } else {
        Err(format!(
            "comparison report field '{field}' must be finite, got {v}"
        ))
    }
}

fn check_opt_finite(field: &str, v: Option<f64>) -> Result<(), String> {
    match v {
        Some(x) => check_finite(field, x),
        None => Ok(()),
    }
}

fn check_vec_finite(field: &str, vals: &[f64]) -> Result<(), String> {
    for (i, &v) in vals.iter().enumerate() {
        if !v.is_finite() {
            return Err(format!(
                "comparison report field '{field}[{i}]' must be finite, got {v}"
            ));
        }
    }
    Ok(())
}

fn check_opt_vec_finite(field: &str, vals: &[Option<f64>]) -> Result<(), String> {
    for (i, &v) in vals.iter().enumerate() {
        if let Some(x) = v.filter(|x| !x.is_finite()) {
            return Err(format!(
                "comparison report field '{field}[{i}]' must be finite, got {x}"
            ));
        }
    }
    Ok(())
}

/// Software version provenance recorded in every report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionInfo {
    pub detforge_version: String,
    pub build_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_version: Option<String>,
}

impl VersionInfo {
    pub fn current(run_version: Option<String>) -> Self {
        Self {
            detforge_version: df_core::version::VERSION.to_string(),
            build_hash: df_core::version::BUILD_HASH.to_string(),
            run_version,
        }
    }
}

/// One input file (or reference dataset) with its SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportFileEntry {
    /// Logical role: `"measurement"`, `"simulation_events"`, `"simulation_project"`,
    /// `"simulated_reference"`, etc.
    pub role: String,
    pub name: String,
    pub format: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

/// Serializable snapshot of [`CompareOptions`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompareOptionsSnapshot {
    pub normalization: NormalizationMode,
    pub align_photopeak: bool,
    pub uncertainty_mode: UncertaintyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<(f64, f64)>,
    pub peak_half_width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_guess: Option<f64>,
    pub extra_free_params: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sim_live_time_s: Option<f64>,
    pub has_user_uncertainty: bool,
}

impl From<&CompareOptions> for CompareOptionsSnapshot {
    fn from(o: &CompareOptions) -> Self {
        Self {
            normalization: o.normalization,
            align_photopeak: o.align_photopeak,
            uncertainty_mode: o.uncertainty_mode,
            window: o.window,
            peak_half_width: o.peak_half_width,
            peak_guess: o.peak_guess,
            extra_free_params: o.extra_free_params,
            sim_live_time_s: o.sim_live_time_s,
            has_user_uncertainty: o.user_uncertainty.is_some(),
        }
    }
}

/// Input parameters used to produce the comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportInputs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation_seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<UserSetup>,
    pub compare_options: CompareOptionsSnapshot,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}

/// Normalization and axis-alignment summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizationSummary {
    pub mode: NormalizationMode,
    pub factor: f64,
    pub axis_scale: f64,
    pub axis_shift: f64,
    pub description: String,
    pub uncertainty_model: UncertaintyModel,
    pub n_free_params: usize,
    pub window: (f64, f64),
    pub x_unit: String,
}

/// Goodness-of-fit statistics (`chi2/ndf`, counting-statistics `chi2/ndf`, KS test).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoodnessOfFit {
    pub chi2: Option<f64>,
    pub ndf: usize,
    pub chi2_ndf: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chi2_stat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chi2_ndf_stat: Option<f64>,
    pub used_bins: usize,
    pub n_free_params: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ks_d: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ks_p: Option<f64>,
    pub n_measured: f64,
    pub n_simulated: usize,
}

/// Serializable photopeak summary (non-finite optional values mapped to `None` for clean JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeakSnapshot {
    pub position: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_err: Option<f64>,
    pub sigma: f64,
    pub fwhm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chi2_ndf: Option<f64>,
    pub method: PeakEstimationMethod,
    pub used_fallback: bool,
}

impl From<&Peak> for PeakSnapshot {
    fn from(p: &Peak) -> Self {
        Self {
            position: p.position,
            position_err: finite_opt(p.position_err),
            sigma: p.sigma,
            fwhm: p.fwhm,
            resolution_pct: p.resolution_pct.and_then(finite_opt),
            chi2_ndf: finite_opt(p.chi2_ndf),
            method: p.method,
            used_fallback: p.used_fallback,
        }
    }
}

/// Photopeak position and FWHM differences (`meas - sim`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeakComparison {
    pub x_unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<PeakSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulated: Option<PeakSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d_position: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d_position_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d_fwhm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d_resolution_pp: Option<f64>,
}

/// Calibration ("ayar") vs validation ("sınama") split audit status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_role: Option<DatasetSplit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_role_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_id: Option<String>,
    pub independent_validation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_label: Option<String>,
    pub leakage_detected: bool,
    pub prior_calibration_uses: usize,
    pub prior_validation_uses: usize,
}

impl From<&SplitAudit> for SplitStatus {
    fn from(a: &SplitAudit) -> Self {
        Self {
            dataset_role: Some(a.role),
            dataset_role_label: Some(a.role_label.to_string()),
            study_id: Some(a.study_id.clone()),
            independent_validation: a.independent_validation,
            validation_label: a.validation_label.map(str::to_string),
            leakage_detected: a.leakage_detected,
            prior_calibration_uses: a.prior_calibration_uses,
            prior_validation_uses: a.prior_validation_uses,
        }
    }
}

/// Gate status snapshot for user-measurement comparisons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateStatus {
    pub open: bool,
    #[serde(default)]
    pub reasons: Vec<String>,
}

impl From<&UserGate> for GateStatus {
    fn from(g: &UserGate) -> Self {
        Self {
            open: g.open,
            reasons: g.reasons.clone(),
        }
    }
}

/// Optional binned comparison curves for re-plotting and inline SVG rendering.
///
/// `pull[i]` is `None` when `sigma[i] <= 0` (or non-finite), avoiding division-by-zero or
/// silent `NaN`/`Inf` -> `null` leakage during JSON serialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonSeries {
    pub x: Vec<f64>,
    pub measured: Vec<f64>,
    pub simulated: Vec<f64>,
    pub residuals: Vec<f64>,
    pub sigma: Vec<f64>,
    pub pull: Vec<Option<f64>>,
}

/// Client-supplied key/value annotations kept separate from server-recorded `inputs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserNotes {
    pub label: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
}

/// Complete exported comparison report (JSON schema `detforge.comparison.report/v1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonReport {
    pub schema: String,
    pub title: String,
    pub generated_unix_s: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported_unix_s: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exporter_version: Option<String>,
    pub version: VersionInfo,
    pub files: Vec<ReportFileEntry>,
    pub inputs: ReportInputs,
    pub synthetic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthetic_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<GateStatus>,
    pub split: SplitStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalization: Option<NormalizationSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<GoodnessOfFit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peaks: Option<PeakComparison>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_notes: Option<UserNotes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<ComparisonSeries>,
}

impl ComparisonReport {
    /// Stamps current export timestamp (`exported_unix_s`) and exporter version
    /// (`exporter_version`) onto this report, leaving `generated_unix_s` untouched.
    pub fn stamp_export(&mut self) {
        self.exported_unix_s = Some(now_unix_s());
        self.exporter_version = Some(current_exporter_version());
    }

    /// Returns a clone stamped with the current export timestamp (`exported_unix_s`) and
    /// `exporter_version`, leaving `generated_unix_s` untouched.
    pub fn stamped_for_export(&self) -> Self {
        let mut out = self.clone();
        out.stamp_export();
        out
    }

    /// Populates `exported_unix_s` / `exporter_version` if either is missing.
    pub fn ensure_export_metadata(&mut self) {
        if self.exported_unix_s.is_none() {
            self.exported_unix_s = Some(now_unix_s());
        }
        if self.exporter_version.is_none() {
            self.exporter_version = Some(current_exporter_version());
        }
    }

    /// Appends client-supplied key/value annotations under `user_notes` with the explicit
    /// `"kullanıcı beyanı / user-declared"` label, leaving server-written `inputs.extra` untouched.
    pub fn insert_user_notes(&mut self, fields: BTreeMap<String, String>) {
        if fields.is_empty() {
            return;
        }
        let entry = self.user_notes.get_or_insert_with(|| UserNotes {
            label: USER_DECLARATION_LABEL.to_string(),
            fields: BTreeMap::new(),
        });
        entry.fields.extend(fields);
    }

    /// Verifies that every `f64` (including `Option<f64>` and vector elements) in this report is
    /// finite so `NaN`/`Inf` can never silently leak into JSON as `null`.
    pub fn validate_finite(&self) -> Result<(), String> {
        if let Some(ref st) = self.inputs.setup {
            check_opt_finite("inputs.setup.bias_v", st.bias_v)?;
            check_opt_finite("inputs.setup.temperature_c", st.temperature_c)?;
        }
        let co = &self.inputs.compare_options;
        if let Some((w0, w1)) = co.window {
            check_finite("inputs.compare_options.window.0", w0)?;
            check_finite("inputs.compare_options.window.1", w1)?;
        }
        check_finite("inputs.compare_options.peak_half_width", co.peak_half_width)?;
        check_opt_finite("inputs.compare_options.peak_guess", co.peak_guess)?;
        check_opt_finite("inputs.compare_options.sim_live_time_s", co.sim_live_time_s)?;

        if let Some(ref n) = self.normalization {
            check_finite("normalization.factor", n.factor)?;
            check_finite("normalization.axis_scale", n.axis_scale)?;
            check_finite("normalization.axis_shift", n.axis_shift)?;
            check_finite("normalization.window.0", n.window.0)?;
            check_finite("normalization.window.1", n.window.1)?;
        }
        if let Some(ref m) = self.metrics {
            check_opt_finite("metrics.chi2", m.chi2)?;
            check_opt_finite("metrics.chi2_ndf", m.chi2_ndf)?;
            check_opt_finite("metrics.chi2_stat", m.chi2_stat)?;
            check_opt_finite("metrics.chi2_ndf_stat", m.chi2_ndf_stat)?;
            check_opt_finite("metrics.ks_d", m.ks_d)?;
            check_opt_finite("metrics.ks_p", m.ks_p)?;
            check_finite("metrics.n_measured", m.n_measured)?;
        }
        if let Some(ref pk) = self.peaks {
            let check_snap = |prefix: &str, snap: &PeakSnapshot| -> Result<(), String> {
                check_finite(&format!("{prefix}.position"), snap.position)?;
                check_opt_finite(&format!("{prefix}.position_err"), snap.position_err)?;
                check_finite(&format!("{prefix}.sigma"), snap.sigma)?;
                check_finite(&format!("{prefix}.fwhm"), snap.fwhm)?;
                check_opt_finite(&format!("{prefix}.resolution_pct"), snap.resolution_pct)?;
                check_opt_finite(&format!("{prefix}.chi2_ndf"), snap.chi2_ndf)?;
                Ok(())
            };
            if let Some(ref mp) = pk.measured {
                check_snap("peaks.measured", mp)?;
            }
            if let Some(ref sp) = pk.simulated {
                check_snap("peaks.simulated", sp)?;
            }
            check_opt_finite("peaks.d_position", pk.d_position)?;
            check_opt_finite("peaks.d_position_pct", pk.d_position_pct)?;
            check_opt_finite("peaks.d_fwhm", pk.d_fwhm)?;
            check_opt_finite("peaks.d_resolution_pp", pk.d_resolution_pp)?;
        }
        if let Some(ref s) = self.series {
            check_vec_finite("series.x", &s.x)?;
            check_vec_finite("series.measured", &s.measured)?;
            check_vec_finite("series.simulated", &s.simulated)?;
            check_vec_finite("series.residuals", &s.residuals)?;
            check_vec_finite("series.sigma", &s.sigma)?;
            check_opt_vec_finite("series.pull", &s.pull)?;
        }
        Ok(())
    }

    fn canonical_core(&self) -> Result<Self, String> {
        self.validate_finite()?;
        let mut c = self.clone();
        c.exported_unix_s = None;
        c.exporter_version = None;
        if let Some(ref mut st) = c.inputs.setup {
            st.bias_v = st.bias_v.map(norm_zero);
            st.temperature_c = st.temperature_c.map(norm_zero);
        }
        let co = &mut c.inputs.compare_options;
        co.window = co.window.map(|(a, b)| (norm_zero(a), norm_zero(b)));
        co.peak_half_width = norm_zero(co.peak_half_width);
        co.peak_guess = co.peak_guess.map(norm_zero);
        co.sim_live_time_s = co.sim_live_time_s.map(norm_zero);
        if let Some(ref mut n) = c.normalization {
            n.factor = norm_zero(n.factor);
            n.axis_scale = norm_zero(n.axis_scale);
            n.axis_shift = norm_zero(n.axis_shift);
            n.window = (norm_zero(n.window.0), norm_zero(n.window.1));
        }
        if let Some(ref mut m) = c.metrics {
            m.chi2 = m.chi2.map(norm_zero);
            m.chi2_ndf = m.chi2_ndf.map(norm_zero);
            m.chi2_stat = m.chi2_stat.map(norm_zero);
            m.chi2_ndf_stat = m.chi2_ndf_stat.map(norm_zero);
            m.ks_d = m.ks_d.map(norm_zero);
            m.ks_p = m.ks_p.map(norm_zero);
            m.n_measured = norm_zero(m.n_measured);
        }
        if let Some(ref mut pk) = c.peaks {
            let norm_snap = |p: &mut PeakSnapshot| {
                p.position = norm_zero(p.position);
                p.position_err = p.position_err.map(norm_zero);
                p.sigma = norm_zero(p.sigma);
                p.fwhm = norm_zero(p.fwhm);
                p.resolution_pct = p.resolution_pct.map(norm_zero);
                p.chi2_ndf = p.chi2_ndf.map(norm_zero);
            };
            if let Some(ref mut mp) = pk.measured {
                norm_snap(mp);
            }
            if let Some(ref mut sp) = pk.simulated {
                norm_snap(sp);
            }
            pk.d_position = pk.d_position.map(norm_zero);
            pk.d_position_pct = pk.d_position_pct.map(norm_zero);
            pk.d_fwhm = pk.d_fwhm.map(norm_zero);
            pk.d_resolution_pp = pk.d_resolution_pp.map(norm_zero);
        }
        if let Some(ref mut s) = c.series {
            for v in &mut s.x {
                *v = norm_zero(*v);
            }
            for v in &mut s.measured {
                *v = norm_zero(*v);
            }
            for v in &mut s.simulated {
                *v = norm_zero(*v);
            }
            for v in &mut s.residuals {
                *v = norm_zero(*v);
            }
            for v in &mut s.sigma {
                *v = norm_zero(*v);
            }
            for v in &mut s.pull {
                *v = v.map(norm_zero);
            }
        }
        Ok(c)
    }
}

/// Computes the deterministic SHA-256 digest of a report's canonical core payload (covering all
/// provenance, metrics, synthetic flags, split audit, warnings, inputs, and series, while
/// excluding export-time metadata `exported_unix_s` / `exporter_version`).
pub fn canonical_report_sha256(report: &ComparisonReport) -> Result<String, String> {
    let core = report.canonical_core()?;
    let bytes = serde_json::to_vec(&core)
        .map_err(|e| format!("comparison report canonical encode error: {e}"))?;
    Ok(df_core::sha256_bytes(&bytes))
}

/// Returns `true` if two reports have identical canonical core payloads (ignoring export-time
/// metadata `exported_unix_s` / `exporter_version` and `-0.0` vs `+0.0`).
pub fn reports_core_equal(a: &ComparisonReport, b: &ComparisonReport) -> Result<bool, String> {
    Ok(a.canonical_core()? == b.canonical_core()?)
}

/// Builder input for [`build_comparison_report`].
pub struct ComparisonReportBuild<'a> {
    pub title: String,
    pub run_version: Option<String>,
    pub files: Vec<ReportFileEntry>,
    pub run_id: Option<String>,
    pub project_name: Option<String>,
    pub simulation_seed: Option<u64>,
    pub study_id: Option<String>,
    pub setup: Option<&'a UserSetup>,
    pub compare_options: &'a CompareOptions,
    pub extra_inputs: BTreeMap<String, String>,
    pub synthetic: bool,
    pub gate: Option<&'a UserGate>,
    pub split_audit: Option<&'a SplitAudit>,
    pub comparison: Option<&'a Comparison>,
    pub extra_warnings: Vec<String>,
    pub notes: Option<String>,
}

fn push_unique_warning(warnings: &mut Vec<String>, msg: String) {
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        return;
    }
    if !warnings.iter().any(|w| w == trimmed) {
        warnings.push(trimmed.to_string());
    }
}

/// Assembles a [`ComparisonReport`] from comparison results, provenance, split audit, and options.
pub fn build_comparison_report(input: ComparisonReportBuild<'_>) -> ComparisonReport {
    let mut warnings = Vec::new();
    let synthetic_label = input.synthetic.then(|| NOT_A_MEASUREMENT.to_string());
    if let Some(ref lbl) = synthetic_label {
        push_unique_warning(&mut warnings, lbl.clone());
    }
    if let Some(g) = input.gate.filter(|g| !g.open) {
        for r in &g.reasons {
            push_unique_warning(&mut warnings, format!("Kapı kapalı / Gate closed: {r}"));
        }
    }
    let split = match input.split_audit {
        Some(a) => {
            for w in &a.warnings {
                push_unique_warning(&mut warnings, w.clone());
            }
            SplitStatus::from(a)
        }
        None => SplitStatus {
            study_id: input.study_id.clone(),
            ..SplitStatus::default()
        },
    };
    let (normalization, metrics, peaks, series) = match input.comparison {
        Some(c) => {
            if c.measured_peak.as_ref().is_some_and(|p| p.used_fallback)
                || c.simulated_peak.as_ref().is_some_and(|p| p.used_fallback)
            {
                push_unique_warning(
                    &mut warnings,
                    "Tepe tahmini doğrudan parametrik olmayan yedek yöntemle (direct_fallback) hesaplandı / Peak estimated via non-parametric direct_fallback."
                        .to_string(),
                );
            }
            if c.ndf == 0 {
                push_unique_warning(
                    &mut warnings,
                    "Serbestlik derecesi ndf = 0; χ²/ndf tanımlı değil / Degrees of freedom ndf = 0; chi2/ndf is undefined."
                        .to_string(),
                );
            }
            for w in &c.warnings {
                push_unique_warning(&mut warnings, w.clone());
            }
            let norm = NormalizationSummary {
                mode: c.normalization,
                factor: c.norm,
                axis_scale: c.scale,
                axis_shift: c.axis_shift,
                description: c.normalization_description.clone(),
                uncertainty_model: c.uncertainty_model,
                n_free_params: c.n_free_params,
                window: c.window,
                x_unit: c.x_unit.clone(),
            };
            let gof = GoodnessOfFit {
                chi2: finite_opt(c.chi2),
                ndf: c.ndf,
                chi2_ndf: finite_opt(c.chi2_ndf),
                chi2_stat: c.chi2_stat.and_then(finite_opt),
                chi2_ndf_stat: c.chi2_ndf_stat.and_then(finite_opt),
                used_bins: c.used_bins,
                n_free_params: c.n_free_params,
                ks_d: finite_opt(c.ks_d),
                ks_p: finite_opt(c.ks_p),
                n_measured: c.n_measured,
                n_simulated: c.n_simulated,
            };
            let pk = PeakComparison {
                x_unit: c.x_unit.clone(),
                measured: c.measured_peak.as_ref().map(PeakSnapshot::from),
                simulated: c.simulated_peak.as_ref().map(PeakSnapshot::from),
                d_position: c.d_position.and_then(finite_opt),
                d_position_pct: c.d_position_pct.and_then(finite_opt),
                d_fwhm: c.d_fwhm.and_then(finite_opt),
                d_resolution_pp: c.d_resolution_pp.and_then(finite_opt),
            };
            let pull = c
                .pull
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    let s = c.sigma.get(i).copied().unwrap_or(0.0);
                    (s.is_finite() && s > 0.0 && p.is_finite()).then_some(p)
                })
                .collect();
            let ser = ComparisonSeries {
                x: c.x.clone(),
                measured: c.measured.clone(),
                simulated: c.simulated.clone(),
                residuals: c.residuals.clone(),
                sigma: c.sigma.clone(),
                pull,
            };
            (Some(norm), Some(gof), Some(pk), Some(ser))
        }
        None => (None, None, None, None),
    };
    for w in input.extra_warnings {
        push_unique_warning(&mut warnings, w);
    }

    ComparisonReport {
        schema: COMPARISON_REPORT_SCHEMA.to_string(),
        title: input.title,
        generated_unix_s: now_unix_s(),
        exported_unix_s: None,
        exporter_version: None,
        version: VersionInfo::current(input.run_version),
        files: input.files,
        inputs: ReportInputs {
            run_id: input.run_id,
            project_name: input.project_name,
            simulation_seed: input.simulation_seed,
            study_id: input.study_id.or_else(|| split.study_id.clone()),
            setup: input.setup.cloned(),
            compare_options: CompareOptionsSnapshot::from(input.compare_options),
            extra: input.extra_inputs,
        },
        synthetic: input.synthetic,
        synthetic_label,
        gate: input.gate.map(GateStatus::from),
        split,
        normalization,
        metrics,
        peaks,
        warnings,
        notes: input.notes,
        user_notes: None,
        series,
    }
}

/// Serializes a [`ComparisonReport`] to pretty-printed JSON with a trailing newline.
///
/// Rejects any non-finite floating-point value (`NaN` / `Inf`) with an explicit error so non-finite
/// numbers can never silently serialize to JSON `null`.
pub fn to_json_pretty(report: &ComparisonReport) -> Result<String, String> {
    report.validate_finite()?;
    let mut s = serde_json::to_string_pretty(report)
        .map_err(|e| format!("comparison report JSON encode error: {e}"))?;
    s.push('\n');
    Ok(s)
}

/// Stamps `exported_unix_s` with the actual export moment and `exporter_version` with the current
/// exporter version (leaving `generated_unix_s` untouched), then serializes to pretty-printed JSON.
pub fn export_json_pretty(report: &ComparisonReport) -> Result<String, String> {
    let out = report.stamped_for_export();
    to_json_pretty(&out)
}

/// Stamps `exported_unix_s` with the actual export moment and `exporter_version` with the current
/// exporter version (leaving `generated_unix_s` untouched), then renders a self-contained XSS-safe
/// HTML5 document.
pub fn export_html(report: &ComparisonReport) -> String {
    let out = report.stamped_for_export();
    render_html(&out)
}

fn fmt_opt(v: Option<f64>, digits: usize) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:.digits$}"),
        _ => "—".to_string(),
    }
}

fn fmt_signed_opt(v: Option<f64>, digits: usize) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:+.digits$}"),
        _ => "—".to_string(),
    }
}

fn fmt_exp_opt(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:.3e}"),
        _ => "—".to_string(),
    }
}

fn mode_name(m: NormalizationMode) -> &'static str {
    match m {
        NormalizationMode::None => "none",
        NormalizationMode::Area => "area",
        NormalizationMode::Peak => "peak",
        NormalizationMode::LiveTime => "live_time",
        NormalizationMode::LeastSquares => "least_squares",
    }
}

fn unc_mode_name(m: UncertaintyMode) -> &'static str {
    match m {
        UncertaintyMode::Auto => "auto",
        UncertaintyMode::CountingStatistics => "counting_statistics",
        UncertaintyMode::UserOnly => "user_only",
        UncertaintyMode::CombinedQuadrature => "combined_quadrature",
    }
}

fn unc_model_name(m: UncertaintyModel) -> &'static str {
    match m {
        UncertaintyModel::CountingStatistics => "counting_statistics",
        UncertaintyModel::UserOnly => "user_only",
        UncertaintyModel::CombinedQuadrature => "combined_quadrature",
        UncertaintyModel::EstimatedNoise => "estimated_noise",
    }
}

fn peak_method_name(m: PeakEstimationMethod) -> &'static str {
    match m {
        PeakEstimationMethod::GaussianFit => "gaussian_fit",
        PeakEstimationMethod::Direct => "direct",
        PeakEstimationMethod::DirectFallback => "direct_fallback",
    }
}

fn render_inline_svg(
    title: &str,
    xlab: &str,
    ylab: &str,
    series: &[(&str, &str, &[f64], &[f64])],
    zero_guides: bool,
) -> String {
    let (w, h, l, r, t, b) = (640.0_f64, 280.0_f64, 62.0_f64, 18.0_f64, 28.0_f64, 42.0_f64);
    let mut x0 = f64::MAX;
    let mut x1 = f64::MIN;
    let mut y0 = f64::MAX;
    let mut y1 = f64::MIN;
    for (_, _, xs, ys) in series {
        for (&xv, &yv) in xs.iter().zip(ys.iter()) {
            if xv.is_finite() && yv.is_finite() {
                x0 = x0.min(xv);
                x1 = x1.max(xv);
                y0 = y0.min(yv);
                y1 = y1.max(yv);
            }
        }
    }
    if !(x0.is_finite() && x1.is_finite() && y0.is_finite() && y1.is_finite()) {
        return String::new();
    }
    if x1 <= x0 {
        x1 = x0 + 1.0;
    }
    if zero_guides {
        let abs_max = y0.abs().max(y1.abs()).max(3.0) * 1.1;
        y0 = -abs_max;
        y1 = abs_max;
    } else {
        y0 = y0.min(0.0);
        if y1 <= y0 {
            y1 = y0 + 1.0;
        } else {
            y1 *= 1.08;
        }
    }
    let pw = w - l - r;
    let ph = h - t - b;
    let px = |v: f64| l + (v - x0) / (x1 - x0) * pw;
    let py = |v: f64| h - b - (v - y0) / (y1 - y0) * ph;

    let mut svg = String::new();
    let _ = write!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" role="img" aria-label="{}" style="width:100%;height:auto;background:#ffffff;border:1px solid #cbd5e1;border-radius:6px;">"##,
        escape_html(title)
    );
    let _ = write!(
        svg,
        r##"<rect width="100%" height="100%" fill="#ffffff"/><text x="{l}" y="18" font-family="sans-serif" font-size="12" font-weight="600" fill="#0f172a">{}</text><rect x="{l}" y="{t}" width="{pw}" height="{ph}" fill="#f8fafc" stroke="#94a3b8"/>"##,
        escape_html(title)
    );
    for k in 0..=4 {
        let frac = k as f64 / 4.0;
        let xv = x0 + (x1 - x0) * frac;
        let yv = y0 + (y1 - y0) * frac;
        let xg = px(xv);
        let yg = py(yv);
        let _ = write!(
            svg,
            r##"<line x1="{xg:.1}" y1="{t}" x2="{xg:.1}" y2="{:.1}" stroke="#e2e8f0" stroke-width="1"/><text x="{xg:.1}" y="{:.1}" text-anchor="middle" font-family="monospace" font-size="10" fill="#475569">{xv:.3}</text>"##,
            h - b,
            h - b + 14.0
        );
        let _ = write!(
            svg,
            r##"<line x1="{l}" y1="{yg:.1}" x2="{:.1}" y2="{yg:.1}" stroke="#e2e8f0" stroke-width="1"/><text x="{:.1}" y="{:.1}" text-anchor="end" font-family="monospace" font-size="10" fill="#475569">{yv:.2}</text>"##,
            w - r,
            l - 5.0,
            yg + 3.0
        );
    }
    if zero_guides {
        for (lvl, color, dash) in [
            (0.0, "#64748b", ""),
            (1.0, "#10b981", "4,3"),
            (-1.0, "#10b981", "4,3"),
            (2.0, "#f59e0b", "4,3"),
            (-2.0, "#f59e0b", "4,3"),
        ] {
            if (y0..=y1).contains(&lvl) {
                let y = py(lvl);
                let _ = write!(
                    svg,
                    r##"<line x1="{l}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="{color}" stroke-width="1" stroke-dasharray="{dash}"/>"##,
                    w - r
                );
            }
        }
    }
    for (idx, (name, color, xs, ys)) in series.iter().enumerate() {
        let pts: Vec<String> = xs
            .iter()
            .zip(ys.iter())
            .filter(|(a, b)| a.is_finite() && b.is_finite())
            .map(|(&a, &c)| format!("{:.1},{:.1}", px(a), py(c)))
            .collect();
        if !pts.is_empty() {
            let _ = write!(
                svg,
                r##"<polyline fill="none" stroke="{color}" stroke-width="1.6" points="{}"/>"##,
                pts.join(" ")
            );
        }
        let _ = write!(
            svg,
            r##"<text x="{:.1}" y="{:.1}" text-anchor="end" font-family="sans-serif" font-size="11" fill="{color}">{}</text>"##,
            w - r - 6.0,
            t + 15.0 + 14.0 * idx as f64,
            escape_html(name)
        );
    }
    let _ = write!(
        svg,
        r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="sans-serif" font-size="11" fill="#334155">{}</text>"##,
        l + pw * 0.5,
        h - 8.0,
        escape_html(xlab)
    );
    let _ = write!(
        svg,
        r##"<text x="14" y="{:.1}" text-anchor="middle" font-family="sans-serif" font-size="11" fill="#334155" transform="rotate(-90 14 {:.1})">{}</text>"##,
        t + ph * 0.5,
        t + ph * 0.5,
        escape_html(ylab)
    );
    svg.push_str("</svg>");
    svg
}

/// Renders a self-contained, static, XSS-safe HTML5 document for `report`.
///
/// Every dynamic/user-supplied text string is escaped with [`escape_html`] and no `<script>`
/// tags are emitted.
pub fn render_html(report: &ComparisonReport) -> String {
    let mut h = String::with_capacity(8192);
    let title_esc = escape_html(&report.title);

    h.push_str("<!DOCTYPE html>\n<html lang=\"tr\">\n<head>\n<meta charset=\"utf-8\">\n");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    h.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:;\">\n");
    let _ = writeln!(h, "<title>{title_esc} — DetForge Studio</title>");
    h.push_str("<style>\n");
    h.push_str(
        "body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;color:#0f172a;background:#f8fafc;margin:0;padding:24px;line-height:1.5;}\n\
         .wrap{max-width:1020px;margin:0 auto;background:#ffffff;border:1px solid #cbd5e1;border-radius:10px;padding:24px 28px;box-shadow:0 4px 16px rgba(15,23,42,.06);}\n\
         h1{margin:0 0 6px;font-size:22px;color:#0f172a;}\n\
         h2{margin:22px 0 8px;font-size:15px;color:#1e293b;border-bottom:1px solid #e2e8f0;padding-bottom:4px;}\n\
         .meta{font-size:12px;color:#475569;margin-bottom:14px;}\n\
         .badge{display:inline-block;padding:2px 8px;border-radius:999px;font-size:11px;font-weight:700;margin-right:6px;}\n\
         .b-ok{background:#dcfce7;color:#166534;border:1px solid #86efac;}\n\
         .b-warn{background:#fef3c7;color:#92400e;border:1px solid #fcd34d;}\n\
         .b-err{background:#fee2e2;color:#991b1b;border:1px solid #fca5a5;}\n\
         .b-info{background:#e0f2fe;color:#075985;border:1px solid #7dd3fc;}\n\
         .banner{padding:10px 12px;border-radius:6px;margin:10px 0;font-size:13px;}\n\
         .banner-synth{background:#fef3c7;border:1.5px solid #d97706;color:#78350f;font-weight:600;}\n\
         .banner-warn{background:#fee2e2;border:1px solid #dc2626;color:#7f1d1d;}\n\
         .banner-ok{background:#ecfdf5;border:1px solid #10b981;color:#065f46;}\n\
         table{width:100%;border-collapse:collapse;margin:8px 0 12px;font-size:13px;}\n\
         th,td{text-align:left;padding:6px 8px;border-bottom:1px solid #e2e8f0;vertical-align:top;}\n\
         th{background:#f1f5f9;color:#334155;font-weight:600;}\n\
         code{font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:12px;background:#f1f5f9;padding:1px 4px;border-radius:4px;word-break:break-all;}\n\
         .kpi-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:10px;margin:10px 0;}\n\
         .kpi{background:#f8fafc;border:1px solid #e2e8f0;border-radius:8px;padding:10px 12px;}\n\
         .kpi-lbl{font-size:11px;color:#64748b;text-transform:uppercase;letter-spacing:.03em;}\n\
         .kpi-val{font-size:18px;font-weight:700;color:#0f172a;margin:2px 0;}\n\
         .kpi-sub{font-size:11px;color:#475569;}\n\
         .plots{display:grid;grid-template-columns:1fr 1fr;gap:12px;margin:10px 0;}\n\
         @media(max-width:780px){.plots{grid-template-columns:1fr;}}\n\
         ul.warn-list{margin:6px 0;padding-left:20px;}\n\
         ul.warn-list li{margin:4px 0;color:#991b1b;}\n\
         footer{margin-top:20px;padding-top:10px;border-top:1px solid #e2e8f0;font-size:11px;color:#64748b;}\n",
    );
    h.push_str("</style>\n</head>\n<body>\n<div class=\"wrap\">\n");

    let _ = writeln!(h, "<h1>{title_esc}</h1>");
    let _ = writeln!(
        h,
        "<div class=\"meta\">Schema: <code>{}</code> · DetForge Studio <code>v{}</code> (build <code>{}</code>){} · UNIX: {}{}{}</div>",
        escape_html(&report.schema),
        escape_html(&report.version.detforge_version),
        escape_html(&report.version.build_hash),
        report
            .version
            .run_version
            .as_deref()
            .map(|rv| format!(" · Run version: <code>{}</code>", escape_html(rv)))
            .unwrap_or_default(),
        report.generated_unix_s,
        report
            .exported_unix_s
            .map(|ts| format!(" · Exported UNIX: {ts}"))
            .unwrap_or_default(),
        report
            .exporter_version
            .as_deref()
            .map(|ev| format!(" · Exporter: <code>{}</code>", escape_html(ev)))
            .unwrap_or_default()
    );

    // Status badges
    h.push_str("<div>");
    if report.synthetic {
        h.push_str("<span class=\"badge b-warn\">SENTETİK / NOT A MEASUREMENT</span>");
    }
    if report.split.leakage_detected {
        h.push_str("<span class=\"badge b-err\">VERİ SIZINTISI / LEAKAGE</span>");
    } else if report.split.independent_validation {
        let lbl = report
            .split
            .validation_label
            .as_deref()
            .unwrap_or("bağımsız sınama");
        let _ = write!(h, "<span class=\"badge b-ok\">{}</span>", escape_html(lbl));
    } else if let Some(ref role_lbl) = report.split.dataset_role_label {
        let _ = write!(
            h,
            "<span class=\"badge b-info\">Veri Rolü: {}</span>",
            escape_html(role_lbl)
        );
    }
    if let Some(ref g) = report.gate {
        if g.open {
            h.push_str("<span class=\"badge b-ok\">Kapı Açık / Gate Open</span>");
        } else {
            h.push_str("<span class=\"badge b-err\">Kapı Kapalı / Gate Closed</span>");
        }
    }
    h.push_str("</div>\n");

    if let Some(ref sl) = report.synthetic_label {
        let _ = writeln!(
            h,
            "<div class=\"banner banner-synth\">{}</div>",
            escape_html(sl)
        );
    }

    // Warnings section (prominent at top if any exist)
    h.push_str("<h2>Uyarılar / Warnings</h2>\n");
    if report.warnings.is_empty() {
        h.push_str("<div class=\"banner banner-ok\">Uyarı yok / No warnings.</div>\n");
    } else {
        h.push_str("<div class=\"banner banner-warn\"><ul class=\"warn-list\">\n");
        for w in &report.warnings {
            let _ = writeln!(h, "<li>{}</li>", escape_html(w));
        }
        h.push_str("</ul></div>\n");
    }

    // Key metrics summary cards
    h.push_str("<h2>Özet Metrikler / Summary Metrics (χ²/ndf, Tepe &amp; FWHM)</h2>\n");
    h.push_str("<div class=\"kpi-grid\">\n");
    if let Some(ref m) = report.metrics {
        let _ = writeln!(
            h,
            "<div class=\"kpi\"><div class=\"kpi-lbl\">χ² / ndf</div><div class=\"kpi-val\">{}</div><div class=\"kpi-sub\">χ² = {} · ndf = {} · bins = {} · k = {}</div></div>",
            fmt_opt(m.chi2_ndf, 4),
            fmt_opt(m.chi2, 3),
            m.ndf,
            m.used_bins,
            m.n_free_params
        );
    } else {
        h.push_str("<div class=\"kpi\"><div class=\"kpi-lbl\">χ² / ndf</div><div class=\"kpi-val\">—</div><div class=\"kpi-sub\">Karşılaştırma yapılmadı / Not computed</div></div>\n");
    }
    if let Some(ref pk) = report.peaks {
        let u = escape_html(&pk.x_unit);
        let _ = writeln!(
            h,
            "<div class=\"kpi\"><div class=\"kpi-lbl\">Tepe Farkı / Δ Peak (meas − sim)</div><div class=\"kpi-val\">{} {}</div><div class=\"kpi-sub\">Rel: {} %</div></div>",
            fmt_signed_opt(pk.d_position, 4),
            u,
            fmt_signed_opt(pk.d_position_pct, 3)
        );
        let _ = writeln!(
            h,
            "<div class=\"kpi\"><div class=\"kpi-lbl\">FWHM Farkı / Δ FWHM (meas − sim)</div><div class=\"kpi-val\">{} {}</div><div class=\"kpi-sub\">ΔR: {} pp</div></div>",
            fmt_signed_opt(pk.d_fwhm, 4),
            u,
            fmt_signed_opt(pk.d_resolution_pp, 3)
        );
    } else {
        h.push_str("<div class=\"kpi\"><div class=\"kpi-lbl\">Tepe &amp; FWHM Farkı</div><div class=\"kpi-val\">—</div><div class=\"kpi-sub\">Mevcut değil / Unavailable</div></div>\n");
    }
    let role_str = match (&report.split.dataset_role, &report.split.dataset_role_label) {
        (Some(r), Some(lbl)) => format!("{} ({})", lbl, r.label_en()),
        (Some(r), None) => format!("{} ({})", r.label_tr(), r.label_en()),
        _ => "belirtilmedi / unspecified".to_string(),
    };
    let _ = writeln!(
        h,
        "<div class=\"kpi\"><div class=\"kpi-lbl\">Ayar / Sınama Durumu</div><div class=\"kpi-val\">{}</div><div class=\"kpi-sub\">Bağımsız sınama: {} · Sızıntı: {}</div></div>",
        escape_html(&role_str),
        if report.split.independent_validation { "Evet / Yes" } else { "Hayır / No" },
        if report.split.leakage_detected { "EVET / YES" } else { "Hayır / No" }
    );
    h.push_str("</div>\n");

    // Inline plots (when series available)
    if let Some(ser) = report.series.as_ref().filter(|s| s.x.len() >= 2) {
        let x_unit = report
            .normalization
            .as_ref()
            .map(|n| n.x_unit.as_str())
            .unwrap_or("x");
        let ov_svg = render_inline_svg(
            "Üst Üste Spektrum / Overlay Spectrum",
            x_unit,
            "Counts / Value",
            &[
                ("Measured", "#db2777", &ser.x, &ser.measured),
                ("Simulated", "#0284c7", &ser.x, &ser.simulated),
            ],
            false,
        );
        let mut pull_x = Vec::with_capacity(ser.x.len());
        let mut pull_y = Vec::with_capacity(ser.pull.len());
        for (&xv, &py) in ser.x.iter().zip(ser.pull.iter()) {
            if let (true, Some(yv)) = (xv.is_finite(), py.filter(|v| v.is_finite())) {
                pull_x.push(xv);
                pull_y.push(yv);
            }
        }
        let rs_svg = render_inline_svg(
            "Artık / Pull (meas − sim) / σ",
            x_unit,
            "Pull [σ]",
            &[("Pull", "#d97706", &pull_x, &pull_y)],
            true,
        );
        if !ov_svg.is_empty() && !rs_svg.is_empty() {
            h.push_str("<div class=\"plots\"><div>");
            h.push_str(&ov_svg);
            h.push_str("</div><div>");
            h.push_str(&rs_svg);
            h.push_str("</div></div>\n");
        } else if !ov_svg.is_empty() {
            h.push_str("<div class=\"plots\"><div>");
            h.push_str(&ov_svg);
            h.push_str("</div></div>\n");
        }
    }

    // Files and SHA-256 table
    h.push_str("<h2>Kullanılan Dosyalar ve SHA-256 / Used Files &amp; SHA-256</h2>\n");
    h.push_str("<table><thead><tr><th>Rol / Role</th><th>Dosya / File</th><th>Biçim / Format</th><th>Boyut / Size</th><th>SHA-256</th></tr></thead><tbody>\n");
    if report.files.is_empty() {
        h.push_str("<tr><td colspan=\"5\">Dosya kaydı yok / No files recorded</td></tr>\n");
    } else {
        for f in &report.files {
            let sz = f
                .size_bytes
                .map(|b| format!("{b} B"))
                .unwrap_or_else(|| "—".to_string());
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td><code>{}</code></td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
                escape_html(&f.role),
                escape_html(&f.name),
                escape_html(&f.format),
                escape_html(&sz),
                escape_html(&f.sha256)
            );
        }
    }
    h.push_str("</tbody></table>\n");

    // Version & Input parameters
    h.push_str("<h2>Sürüm ve Girdi Parametreleri / Version &amp; Input Parameters</h2>\n");
    h.push_str("<table><thead><tr><th>Parametre / Parameter</th><th>Değer / Value</th></tr></thead><tbody>\n");
    let _ = writeln!(
        h,
        "<tr><td>DetForge Sürümü / Version</td><td><code>{}</code> (build <code>{}</code>)</td></tr>",
        escape_html(&report.version.detforge_version),
        escape_html(&report.version.build_hash)
    );
    if let Some(ref rv) = report.version.run_version {
        let _ = writeln!(
            h,
            "<tr><td>Koşu Sürümü / Run Version</td><td><code>{}</code></td></tr>",
            escape_html(rv)
        );
    }
    if let Some(ref ev) = report.exporter_version {
        let _ = writeln!(
            h,
            "<tr><td>Dışa Aktarıcı Sürümü / Exporter Version</td><td><code>{}</code></td></tr>",
            escape_html(ev)
        );
    }
    let _ = writeln!(
        h,
        "<tr><td>Üretim Zamanı / Generated UNIX</td><td><code>{}</code></td></tr>",
        report.generated_unix_s
    );
    if let Some(ets) = report.exported_unix_s {
        let _ = writeln!(
            h,
            "<tr><td>Dışa Aktarım Zamanı / Exported UNIX</td><td><code>{ets}</code></td></tr>"
        );
    }
    if let Some(ref rid) = report.inputs.run_id {
        let _ = writeln!(
            h,
            "<tr><td>Simülasyon Koşusu / Run ID</td><td><code>{}</code></td></tr>",
            escape_html(rid)
        );
    }
    if let Some(ref pn) = report.inputs.project_name {
        let _ = writeln!(
            h,
            "<tr><td>Proje / Project</td><td>{}</td></tr>",
            escape_html(pn)
        );
    }
    if let Some(seed) = report.inputs.simulation_seed {
        let _ = writeln!(
            h,
            "<tr><td>Simülasyon Tohumu / Seed</td><td><code>{seed}</code></td></tr>"
        );
    }
    if let Some(ref sid) = report.inputs.study_id {
        let _ = writeln!(
            h,
            "<tr><td>Çalışma Kimliği / Study ID</td><td><code>{}</code></td></tr>",
            escape_html(sid)
        );
    }
    if let Some(ref st) = report.inputs.setup {
        let _ = writeln!(
            h,
            "<tr><td>Kurulum: Kristal / Crystal</td><td>{}</td></tr>",
            escape_html(&st.crystal)
        );
        let _ = writeln!(
            h,
            "<tr><td>Kurulum: Sensör / Sensor</td><td>{}</td></tr>",
            escape_html(&st.sensor)
        );
        let _ = writeln!(
            h,
            "<tr><td>Kurulum: Gerilim / Bias [V]</td><td>{}</td></tr>",
            fmt_opt(st.bias_v, 3)
        );
        let _ = writeln!(
            h,
            "<tr><td>Kurulum: Sıcaklık / Temperature [°C]</td><td>{}</td></tr>",
            fmt_opt(st.temperature_c, 2)
        );
        let elec = if st.electronics.trim().is_empty() {
            "belirtilmedi / not stated"
        } else {
            &st.electronics
        };
        let _ = writeln!(
            h,
            "<tr><td>Kurulum: Elektronik / Electronics</td><td>{}</td></tr>",
            escape_html(elec)
        );
    }
    let co = &report.inputs.compare_options;
    let _ = writeln!(
        h,
        "<tr><td>Seçenek: Normalizasyon Modu</td><td><code>{}</code></td></tr>",
        escape_html(mode_name(co.normalization))
    );
    let _ = writeln!(
        h,
        "<tr><td>Seçenek: Fotopik Hizalama / Align Photopeak</td><td>{}</td></tr>",
        if co.align_photopeak { "true" } else { "false" }
    );
    let _ = writeln!(
        h,
        "<tr><td>Seçenek: Belirsizlik Modu / Uncertainty Mode</td><td><code>{}</code> (user_uncertainty: {})</td></tr>",
        escape_html(unc_mode_name(co.uncertainty_mode)),
        if co.has_user_uncertainty { "yes" } else { "no" }
    );
    if let Some((w0, w1)) = co.window {
        let _ = writeln!(
            h,
            "<tr><td>Seçenek: İstenen Pencere / Requested Window</td><td>{w0:.4} – {w1:.4}</td></tr>"
        );
    }
    let _ = writeln!(
        h,
        "<tr><td>Seçenek: Tepe Yarı Genişliği / Peak Half-Width</td><td>{:.4}</td></tr>",
        co.peak_half_width
    );
    if let Some(pg) = co.peak_guess {
        let _ = writeln!(
            h,
            "<tr><td>Seçenek: Tepe Tahmini / Peak Guess</td><td>{pg:.4}</td></tr>"
        );
    }
    let _ = writeln!(
        h,
        "<tr><td>Seçenek: Ek Serbest Parametre / Extra Free Params</td><td>{}</td></tr>",
        co.extra_free_params
    );
    if let Some(lt) = co.sim_live_time_s {
        let _ = writeln!(
            h,
            "<tr><td>Seçenek: Simülasyon Canlı Süresi / Sim Live Time [s]</td><td>{lt:.3}</td></tr>"
        );
    }
    for (k, v) in &report.inputs.extra {
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td></tr>",
            escape_html(k),
            escape_html(v)
        );
    }
    h.push_str("</tbody></table>\n");

    // Normalization & Goodness-of-fit detail table
    h.push_str("<h2>Normalizasyon ve Uyum İyiliği / Normalization &amp; χ²/ndf</h2>\n");
    h.push_str("<table><thead><tr><th>Büyüklük / Quantity</th><th>Değer / Value</th></tr></thead><tbody>\n");
    if let Some(ref n) = report.normalization {
        let _ = writeln!(
            h,
            "<tr><td>Normalizasyon Modu / Mode</td><td><code>{}</code></td></tr>",
            escape_html(mode_name(n.mode))
        );
        let _ = writeln!(
            h,
            "<tr><td>Normalizasyon Açıklaması / Description</td><td>{}</td></tr>",
            escape_html(&n.description)
        );
        let _ = writeln!(
            h,
            "<tr><td>Genlik Çarpanı / Amplitude Norm</td><td>{:.6}</td></tr>",
            n.factor
        );
        let _ = writeln!(
            h,
            "<tr><td>Eksen Ölçeği / Axis Scale (sim → meas)</td><td>{:.6}</td></tr>",
            n.axis_scale
        );
        if n.axis_shift.abs() > 0.0 {
            let _ = writeln!(
                h,
                "<tr><td>Eksen Kayması / Axis Shift</td><td>{:+.6} {}</td></tr>",
                n.axis_shift,
                escape_html(&n.x_unit)
            );
        }
        let _ = writeln!(
            h,
            "<tr><td>Belirsizlik Modeli / Uncertainty Model</td><td><code>{}</code></td></tr>",
            escape_html(unc_model_name(n.uncertainty_model))
        );
        let _ = writeln!(
            h,
            "<tr><td>Karşılaştırma Penceresi / Window</td><td>{:.4} – {:.4} {}</td></tr>",
            n.window.0,
            n.window.1,
            escape_html(&n.x_unit)
        );
    }
    if let Some(ref m) = report.metrics {
        let _ = writeln!(
            h,
            "<tr><td>χ² / ndf</td><td>{} / {} = <strong>{}</strong> (bins = {}, k = {})</td></tr>",
            fmt_opt(m.chi2, 4),
            m.ndf,
            fmt_opt(m.chi2_ndf, 4),
            m.used_bins,
            m.n_free_params
        );
        if m.chi2_stat.is_some() || m.chi2_ndf_stat.is_some() {
            let _ = writeln!(
                h,
                "<tr><td>Sayım İstatistiği χ² / ndf (stat only)</td><td>{} (χ²/ndf = {})</td></tr>",
                fmt_opt(m.chi2_stat, 4),
                fmt_opt(m.chi2_ndf_stat, 4)
            );
        }
        let _ = writeln!(
            h,
            "<tr><td>KS D (binned) / p</td><td>{} / {}</td></tr>",
            fmt_opt(m.ks_d, 4),
            fmt_exp_opt(m.ks_p)
        );
        let _ = writeln!(
            h,
            "<tr><td>Olay Sayısı / Events (meas / sim)</td><td>{:.0} / {}</td></tr>",
            m.n_measured, m.n_simulated
        );
    }
    h.push_str("</tbody></table>\n");

    // Peak and FWHM comparison table
    h.push_str("<h2>Tepe ve FWHM Farkı / Peak &amp; FWHM Comparison</h2>\n");
    if let Some(ref pk) = report.peaks {
        let u = escape_html(&pk.x_unit);
        h.push_str("<table><thead><tr><th>Seri / Series</th><th>Tepe Konumu / Position</th><th>FWHM</th><th>Çözünürlük / Resolution [%]</th><th>Yöntem / Method</th></tr></thead><tbody>\n");
        let write_peak_row = |buf: &mut String, label: &str, snap: &Option<PeakSnapshot>| match snap
        {
            Some(p) => {
                let pos_str = match p.position_err {
                    Some(err) if err.is_finite() => format!("{:.4} ± {:.4} {u}", p.position, err),
                    _ => format!("{:.4} ± — {u}", p.position),
                };
                let _ = writeln!(
                    buf,
                    "<tr><td>{}</td><td>{}</td><td>{:.4} {}</td><td>{}</td><td><code>{}</code>{}</td></tr>",
                    escape_html(label),
                    pos_str,
                    p.fwhm,
                    u,
                    fmt_opt(p.resolution_pct, 2),
                    escape_html(peak_method_name(p.method)),
                    if p.used_fallback { " (fallback)" } else { "" }
                );
            }
            None => {
                let _ = writeln!(
                    buf,
                    "<tr><td>{}</td><td colspan=\"4\">Tepe bulunamadı / No peak</td></tr>",
                    escape_html(label)
                );
            }
        };
        write_peak_row(&mut h, "Ölçüm / Measured", &pk.measured);
        write_peak_row(&mut h, "Simülasyon / Simulated", &pk.simulated);
        let _ = writeln!(
            h,
            "<tr><td><strong>Fark (Ölçüm − Sim)</strong></td><td><strong>{} {} ({} %)</strong></td><td><strong>{} {}</strong></td><td><strong>{} pp</strong></td><td>—</td></tr>",
            fmt_signed_opt(pk.d_position, 4),
            u,
            fmt_signed_opt(pk.d_position_pct, 3),
            fmt_signed_opt(pk.d_fwhm, 4),
            u,
            fmt_signed_opt(pk.d_resolution_pp, 3)
        );
        h.push_str("</tbody></table>\n");
    } else {
        h.push_str("<p>Tepe verisi mevcut değil / Peak comparison unavailable.</p>\n");
    }

    // Split status table
    h.push_str("<h2>Ayar / Sınama Durumu (Split Audit)</h2>\n");
    h.push_str(
        "<table><thead><tr><th>Alan / Field</th><th>Durum / Status</th></tr></thead><tbody>\n",
    );
    let _ = writeln!(
        h,
        "<tr><td>Veri Rolü / Dataset Role</td><td>{}</td></tr>",
        escape_html(&role_str)
    );
    let _ = writeln!(
        h,
        "<tr><td>Çalışma Kimliği / Study ID</td><td><code>{}</code></td></tr>",
        escape_html(report.split.study_id.as_deref().unwrap_or("—"))
    );
    let _ = writeln!(
        h,
        "<tr><td>Bağımsız Sınama / Independent Validation</td><td>{}</td></tr>",
        if report.split.independent_validation {
            format!(
                "<strong>{}</strong>",
                escape_html(
                    report
                        .split
                        .validation_label
                        .as_deref()
                        .unwrap_or("bağımsız sınama")
                )
            )
        } else {
            "Hayır / No".to_string()
        }
    );
    let _ = writeln!(
        h,
        "<tr><td>Veri Sızıntısı / Leakage Detected</td><td>{}</td></tr>",
        if report.split.leakage_detected {
            "<strong>EVET / YES</strong>"
        } else {
            "Hayır / No"
        }
    );
    let _ = writeln!(
        h,
        "<tr><td>Önceki Kullanım / Prior Ledger Uses (ayar / sınama)</td><td>{} / {}</td></tr>",
        report.split.prior_calibration_uses, report.split.prior_validation_uses
    );
    h.push_str("</tbody></table>\n");

    if let Some(notes) = report.notes.as_deref().filter(|s| !s.trim().is_empty()) {
        h.push_str("<h2>Notlar / Notes</h2>\n");
        let _ = writeln!(h, "<p>{}</p>", escape_html(notes));
    }

    if let Some(un) = report.user_notes.as_ref().filter(|u| !u.fields.is_empty()) {
        let label = if un.label.trim().is_empty() {
            USER_DECLARATION_LABEL
        } else {
            un.label.as_str()
        };
        let _ = writeln!(
            h,
            "<h2>Kullanıcı Notları (<code>user_notes</code>) <span class=\"badge b-info\">{}</span></h2>",
            escape_html(label)
        );
        h.push_str(
            "<table><thead><tr><th>Alan / Field</th><th>Değer / Value</th><th>Kaynak / Source</th></tr></thead><tbody>\n",
        );
        for (k, v) in &un.fields {
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape_html(k),
                escape_html(v),
                escape_html(label)
            );
        }
        h.push_str("</tbody></table>\n");
    }

    h.push_str("<footer>DetForge Studio Comparison Report · Static self-contained HTML (no scripts).</footer>\n");
    h.push_str("</div>\n</body>\n</html>\n");
    h
}

/// Stamps `report` with the actual export moment (`exported_unix_s`) and current
/// `exporter_version` (leaving `generated_unix_s` untouched), then writes
/// `comparison_report.json` and `comparison_report.html` into `dir`.
///
/// Validates finiteness and renders both outputs in memory before touching `dir` or updating
/// `report` so a serialization error never leaves partial or empty report files on disk.
pub fn write_comparison_reports_stamped(
    dir: &Path,
    report: &mut ComparisonReport,
) -> Result<(), String> {
    let out = report.stamped_for_export();
    let json = to_json_pretty(&out)?;
    let html = render_html(&out);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(dir.join("comparison_report.json"), json)
        .map_err(|e| format!("comparison_report.json: {e}"))?;
    std::fs::write(dir.join("comparison_report.html"), html)
        .map_err(|e| format!("comparison_report.html: {e}"))?;
    *report = out;
    Ok(())
}

/// Writes `comparison_report.json` and `comparison_report.html` into `dir`.
///
/// Always stamps `exported_unix_s` with the actual export moment and `exporter_version` with the
/// current exporter version while leaving `generated_unix_s` untouched. Validates finiteness and
/// renders both outputs in memory before touching `dir` so a serialization error never leaves
/// partial or empty report files on disk.
pub fn write_comparison_reports(dir: &Path, report: &ComparisonReport) -> Result<(), String> {
    let mut out = report.clone();
    write_comparison_reports_stamped(dir, &mut out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::compare_binned_spectrum;
    use crate::measurement::Spectrum;
    use crate::split::INDEPENDENT_VALIDATION_LABEL;

    fn sample_comparison() -> Comparison {
        let meas = Spectrum {
            name: "meas".into(),
            counts: vec![0.0, 0.0, 50.0, 100.0, 50.0, 0.0, 0.0, 0.0],
            calibration: vec![0.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: Some(300.0),
            meta: BTreeMap::new(),
        };
        let sx: Vec<f64> = (0..8).map(|i| i as f64 * 10.0).collect();
        let sc = [0.0, 0.0, 40.0, 80.0, 100.0, 80.0, 40.0, 0.0];
        compare_binned_spectrum(
            &meas,
            None,
            &sx,
            &sc,
            None,
            &CompareOptions {
                align_photopeak: false,
                normalization: NormalizationMode::Area,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn report_json_and_html_contain_all_required_fields() {
        let cmp = sample_comparison();
        let setup = UserSetup {
            crystal: "LYSO 3x3x20 mm".into(),
            sensor: "Hamamatsu S14160".into(),
            bias_v: Some(42.0),
            temperature_c: Some(21.5),
            electronics: "Fast TIA".into(),
        };
        let gate = UserGate {
            open: true,
            reasons: vec![],
        };
        let split_audit = SplitAudit {
            role: DatasetSplit::Validation,
            role_label: "sınama",
            sha256: "a".repeat(64),
            study_id: "study_mw4".into(),
            independent_validation: true,
            validation_label: Some(INDEPENDENT_VALIDATION_LABEL),
            leakage_detected: false,
            prior_calibration_uses: 0,
            prior_validation_uses: 0,
            warnings: vec![],
        };
        let opts = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::Area,
            ..Default::default()
        };
        let mut extra = BTreeMap::new();
        extra.insert("operator".to_string(), "lab_bench_01".to_string());
        let report = build_comparison_report(ComparisonReportBuild {
            title: "Bench Cs-137 Comparison".into(),
            run_version: Some("1.0.2".into()),
            files: vec![
                ReportFileEntry {
                    role: "measurement".into(),
                    name: "bench_cs137.csv".into(),
                    format: "csv".into(),
                    sha256: "a".repeat(64),
                    size_bytes: Some(1234),
                },
                ReportFileEntry {
                    role: "simulation_events".into(),
                    name: "runs/run_01/events.csv".into(),
                    format: "csv".into(),
                    sha256: "b".repeat(64),
                    size_bytes: Some(5678),
                },
            ],
            run_id: Some("run_01".into()),
            project_name: Some("LYSO SiPM TIA".into()),
            simulation_seed: Some(4242),
            study_id: Some("study_mw4".into()),
            setup: Some(&setup),
            compare_options: &opts,
            extra_inputs: extra,
            synthetic: false,
            gate: Some(&gate),
            split_audit: Some(&split_audit),
            comparison: Some(&cmp),
            extra_warnings: vec!["Custom advisory note".into()],
            notes: Some("Room temperature bench check.".into()),
        });

        // 1) JSON round-trip and required fields
        let json_txt = to_json_pretty(&report).unwrap();
        let parsed: ComparisonReport = serde_json::from_str(&json_txt).unwrap();
        assert_eq!(parsed.schema, COMPARISON_REPORT_SCHEMA);
        assert_eq!(parsed.version.detforge_version, df_core::version::VERSION);
        assert_eq!(parsed.version.build_hash, df_core::version::BUILD_HASH);
        assert_eq!(parsed.version.run_version.as_deref(), Some("1.0.2"));
        assert_eq!(parsed.files.len(), 2);
        assert_eq!(parsed.files[0].sha256, "a".repeat(64));
        assert_eq!(parsed.files[1].sha256, "b".repeat(64));
        assert_eq!(parsed.inputs.simulation_seed, Some(4242));
        assert_eq!(
            parsed.inputs.setup.as_ref().unwrap().crystal,
            "LYSO 3x3x20 mm"
        );
        assert_eq!(
            parsed.normalization.as_ref().unwrap().mode,
            NormalizationMode::Area
        );
        assert!(parsed.metrics.as_ref().unwrap().chi2_ndf.is_some());
        assert!(parsed.peaks.as_ref().unwrap().d_position.is_some());
        assert!(parsed.peaks.as_ref().unwrap().d_fwhm.is_some());
        assert!(parsed.split.independent_validation);
        assert_eq!(
            parsed.split.validation_label.as_deref(),
            Some(INDEPENDENT_VALIDATION_LABEL)
        );
        assert!(parsed.warnings.iter().any(|w| w == "Custom advisory note"));

        // 2) HTML contains every required section & value
        let html = render_html(&report);
        assert!(html.starts_with("<!DOCTYPE html>"));
        for needle in [
            &"a".repeat(64),
            &"b".repeat(64),
            df_core::version::VERSION,
            df_core::version::BUILD_HASH,
            "1.0.2",
            "LYSO 3x3x20 mm",
            "Hamamatsu S14160",
            "4242",
            "lab_bench_01",
            "area",
            "χ² / ndf",
            "Tepe Farkı",
            "FWHM Farkı",
            INDEPENDENT_VALIDATION_LABEL,
            "Custom advisory note",
            "Room temperature bench check.",
            "<svg ",
        ] {
            assert!(html.contains(needle), "missing {needle:?} in HTML report");
        }
        assert!(
            !html.to_ascii_lowercase().contains("<script"),
            "HTML report must never emit <script> tags"
        );
    }

    #[test]
    fn html_escapes_all_user_text_and_blocks_xss() {
        let mut cmp = sample_comparison();
        // Inject XSS payload into axis unit as well (can come from CSV column header!)
        cmp.x_unit = r#"keV"><script>alert('xunit')</script>"#.into();
        cmp.normalization_description = r#"area <img src=x onerror="alert('norm')">"#.into();

        let evil_setup = UserSetup {
            crystal: r#"<script>alert("crystal")</script>"#.into(),
            sensor: r#""><img src=x onerror=alert('sensor')>"#.into(),
            bias_v: Some(30.0),
            temperature_c: Some(20.0),
            electronics: r#"'><svg onload=alert('elec')>"#.into(),
        };
        let evil_gate = UserGate {
            open: false,
            reasons: vec![r#"<iframe src="javascript:alert('gate')"></iframe>"#.into()],
        };
        let evil_split = SplitAudit {
            role: DatasetSplit::Validation,
            role_label: "sınama",
            sha256: "c".repeat(64),
            study_id: r#"s"><script>alert('study')</script>"#.into(),
            independent_validation: false,
            validation_label: None,
            leakage_detected: true,
            prior_calibration_uses: 2,
            prior_validation_uses: 0,
            warnings: vec![r#"UYARI: <script>alert('leak')</script> & "quote" 'apos'"#.into()],
        };
        let mut extra = BTreeMap::new();
        extra.insert(
            r#"<b onmouseover="alert('k')">key</b>"#.into(),
            r#"<script>alert('val')</script>"#.into(),
        );
        let report = build_comparison_report(ComparisonReportBuild {
            title: r#"</title><script>alert('title')</script>"#.into(),
            run_version: Some(r#"1.0<script>alert('ver')</script>"#.into()),
            files: vec![ReportFileEntry {
                role: r#"<script>alert('role')</script>"#.into(),
                name: r#"evil_<img src=x onerror=alert(1)>.csv"#.into(),
                format: r#"csv"><svg onload=alert(2)>"#.into(),
                sha256: "c".repeat(64),
                size_bytes: Some(42),
            }],
            run_id: Some(r#"run"><script>alert('run')</script>"#.into()),
            project_name: Some(r#"Proj & <script>alert('proj')</script>"#.into()),
            simulation_seed: Some(7),
            study_id: Some(r#"id"><script>alert('sid')</script>"#.into()),
            setup: Some(&evil_setup),
            compare_options: &CompareOptions::default(),
            extra_inputs: extra,
            synthetic: true,
            gate: Some(&evil_gate),
            split_audit: Some(&evil_split),
            comparison: Some(&cmp),
            extra_warnings: vec![r#"<img src=x onerror="alert('warn')">"#.into()],
            notes: Some(r#"Note: <script>alert('note')</script> & 'quoted'"#.into()),
        });

        let html = render_html(&report);
        let lower = html.to_ascii_lowercase();

        // No active script / raw HTML tag injection may survive anywhere in output
        for forbidden in [
            "<script",
            "</script>",
            "<img ",
            "<iframe",
            "<svg onload",
            "</title><script",
            "<b onmouseover",
        ] {
            assert!(
                !lower.contains(forbidden),
                "XSS payload {forbidden:?} survived unescaped in HTML:\n{html}"
            );
        }

        // Scan every actual HTML/SVG tag in the rendered output: none may be a dangerous tag
        // or carry any inline event handler (`on*=`) or `javascript:` URI.
        let mut rest = html.as_str();
        while let Some(lt) = rest.find('<') {
            rest = &rest[lt + 1..];
            let gt = rest.find('>').expect("unclosed HTML tag");
            let tag_raw = &rest[..gt];
            let tag_low = tag_raw.to_ascii_lowercase();
            let tag_name = tag_low
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            assert!(
                !matches!(tag_name, "script" | "img" | "iframe" | "object" | "embed"),
                "unexpected dangerous tag <{tag_raw}>"
            );
            assert!(
                !tag_low.contains("onerror")
                    && !tag_low.contains("onload")
                    && !tag_low.contains("onmouseover")
                    && !tag_low.contains("javascript:"),
                "unexpected event handler or javascript URI inside tag <{tag_raw}>"
            );
            rest = &rest[gt + 1..];
        }

        // Verify escaped representations ARE rendered so user text is preserved safely
        for expected in [
            "&lt;script&gt;alert(&quot;crystal&quot;)&lt;/script&gt;",
            "&quot;&gt;&lt;img src=x onerror=alert(&#39;sensor&#39;)&gt;",
            "&#39;&gt;&lt;svg onload=alert(&#39;elec&#39;)&gt;",
            "&lt;/title&gt;&lt;script&gt;alert(&#39;title&#39;)&lt;/script&gt;",
            "&lt;iframe src=&quot;javascript:alert(&#39;gate&#39;)&quot;&gt;&lt;/iframe&gt;",
            "evil_&lt;img src=x onerror=alert(1)&gt;.csv",
            "&amp; &quot;quote&quot; &#39;apos&#39;",
            "keV&quot;&gt;&lt;script&gt;alert(&#39;xunit&#39;)&lt;/script&gt;",
        ] {
            assert!(
                html.contains(expected),
                "expected escaped text {expected:?} missing in HTML"
            );
        }

        // JSON export preserves raw values cleanly without HTML-entity corruption
        let json_txt = to_json_pretty(&report).unwrap();
        let roundtrip: ComparisonReport = serde_json::from_str(&json_txt).unwrap();
        assert_eq!(roundtrip.title, report.title);
        assert_eq!(
            roundtrip.inputs.setup.as_ref().unwrap().crystal,
            evil_setup.crystal
        );
    }

    #[test]
    fn write_comparison_reports_persists_json_and_html() {
        let dir = std::env::temp_dir().join(format!("df_calib_mw4_write_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cmp = sample_comparison();
        let report = build_comparison_report(ComparisonReportBuild {
            title: "Disk Export Test".into(),
            run_version: None,
            files: vec![ReportFileEntry {
                role: "measurement".into(),
                name: "m.csv".into(),
                format: "csv".into(),
                sha256: "d".repeat(64),
                size_bytes: Some(100),
            }],
            run_id: Some("r1".into()),
            project_name: None,
            simulation_seed: None,
            study_id: None,
            setup: None,
            compare_options: &CompareOptions::default(),
            extra_inputs: BTreeMap::new(),
            synthetic: false,
            gate: None,
            split_audit: None,
            comparison: Some(&cmp),
            extra_warnings: vec![],
            notes: None,
        });
        write_comparison_reports(&dir, &report).unwrap();
        let j = std::fs::read_to_string(dir.join("comparison_report.json")).unwrap();
        let h = std::fs::read_to_string(dir.join("comparison_report.html")).unwrap();
        let p: ComparisonReport = serde_json::from_str(&j).unwrap();
        assert_eq!(p.title, "Disk Export Test");
        assert!(p.exported_unix_s.is_some());
        assert_eq!(
            p.exporter_version.as_deref(),
            Some(current_exporter_version().as_str())
        );
        assert!(h.contains(&"d".repeat(64)));
        assert!(h.contains(&current_exporter_version()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_finite_f64_is_rejected_and_never_leaks_as_json_null() {
        let cmp = sample_comparison();
        let setup = UserSetup {
            crystal: "LYSO".into(),
            sensor: "SiPM".into(),
            bias_v: Some(30.0),
            temperature_c: Some(21.0),
            electronics: "TIA".into(),
        };
        let base = build_comparison_report(ComparisonReportBuild {
            title: "Finite Check".into(),
            run_version: None,
            files: vec![],
            run_id: None,
            project_name: None,
            simulation_seed: None,
            study_id: None,
            setup: Some(&setup),
            compare_options: &CompareOptions {
                window: Some((10.0, 60.0)),
                peak_guess: Some(30.0),
                sim_live_time_s: Some(300.0),
                ..Default::default()
            },
            extra_inputs: BTreeMap::new(),
            synthetic: false,
            gate: None,
            split_audit: None,
            comparison: Some(&cmp),
            extra_warnings: vec![],
            notes: None,
        });
        assert!(to_json_pretty(&base).is_ok());

        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut cases: Vec<(&str, ComparisonReport)> = Vec::new();

            let mut r = base.clone();
            r.normalization.as_mut().unwrap().factor = bad;
            cases.push(("normalization.factor", r));

            let mut r = base.clone();
            r.normalization.as_mut().unwrap().axis_scale = bad;
            cases.push(("normalization.axis_scale", r));

            let mut r = base.clone();
            r.normalization.as_mut().unwrap().axis_shift = bad;
            cases.push(("normalization.axis_shift", r));

            let mut r = base.clone();
            r.normalization.as_mut().unwrap().window.0 = bad;
            cases.push(("normalization.window.0", r));

            let mut r = base.clone();
            r.metrics.as_mut().unwrap().chi2 = Some(bad);
            cases.push(("metrics.chi2", r));

            let mut r = base.clone();
            r.metrics.as_mut().unwrap().chi2_ndf = Some(bad);
            cases.push(("metrics.chi2_ndf", r));

            let mut r = base.clone();
            r.metrics.as_mut().unwrap().n_measured = bad;
            cases.push(("metrics.n_measured", r));

            let mut r = base.clone();
            r.peaks
                .as_mut()
                .unwrap()
                .measured
                .as_mut()
                .unwrap()
                .position = bad;
            cases.push(("peaks.measured.position", r));

            let mut r = base.clone();
            r.peaks
                .as_mut()
                .unwrap()
                .measured
                .as_mut()
                .unwrap()
                .position_err = Some(bad);
            cases.push(("peaks.measured.position_err", r));

            let mut r = base.clone();
            r.peaks.as_mut().unwrap().measured.as_mut().unwrap().fwhm = bad;
            cases.push(("peaks.measured.fwhm", r));

            let mut r = base.clone();
            r.series.as_mut().unwrap().x[0] = bad;
            cases.push(("series.x", r));

            let mut r = base.clone();
            r.series.as_mut().unwrap().measured[0] = bad;
            cases.push(("series.measured", r));

            let mut r = base.clone();
            r.series.as_mut().unwrap().sigma[0] = bad;
            cases.push(("series.sigma", r));

            let mut r = base.clone();
            r.series.as_mut().unwrap().pull[2] = Some(bad);
            cases.push(("series.pull", r));

            let mut r = base.clone();
            r.inputs.compare_options.peak_half_width = bad;
            cases.push(("inputs.compare_options.peak_half_width", r));

            let mut r = base.clone();
            r.inputs.setup.as_mut().unwrap().bias_v = Some(bad);
            cases.push(("inputs.setup.bias_v", r));

            for (label, rep) in cases {
                match to_json_pretty(&rep) {
                    Ok(_) => panic!("expected error for non-finite {bad} in {label}"),
                    Err(err) => assert!(
                        err.contains("must be finite"),
                        "unexpected error for {label} ({bad}): {err}"
                    ),
                }
            }
        }
    }

    #[test]
    fn sigma_zero_pull_and_singular_peak_err_roundtrip_cleanly() {
        // UserOnly with sigma = 0 on bin 0 (non-zero residual!) and sigma = 2 on bins 1..3.
        let meas = Spectrum {
            name: "s0".into(),
            counts: vec![10.0, 50.0, 100.0, 50.0, 0.0],
            calibration: vec![10.0, 10.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let sx = [10.0, 20.0, 30.0, 40.0, 50.0];
        let sc = [25.0, 46.0, 100.0, 54.0, 0.0];
        let opts = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::None,
            uncertainty_mode: UncertaintyMode::UserOnly,
            user_uncertainty: Some(vec![0.0, 2.0, 2.0, 2.0, 0.0]),
            ..Default::default()
        };
        let mut cmp = compare_binned_spectrum(&meas, None, &sx, &sc, None, &opts).unwrap();
        // Simulate a singular covariance matrix in Gaussian fit (position_err = NaN)
        if let Some(ref mut mp) = cmp.measured_peak {
            mp.position_err = f64::NAN;
        }
        // Also simulate a non-finite pull on a sigma=0 bin to ensure build_comparison_report maps it to None.
        cmp.pull[0] = f64::INFINITY;
        cmp.pull[4] = f64::NAN;

        let report = build_comparison_report(ComparisonReportBuild {
            title: "Sigma Zero Pull Roundtrip".into(),
            run_version: Some("1.0.3".into()),
            files: vec![ReportFileEntry {
                role: "measurement".into(),
                name: "s0.csv".into(),
                format: "csv".into(),
                sha256: "e".repeat(64),
                size_bytes: Some(55),
            }],
            run_id: None,
            project_name: None,
            simulation_seed: None,
            study_id: None,
            setup: None,
            compare_options: &opts,
            extra_inputs: BTreeMap::new(),
            synthetic: false,
            gate: None,
            split_audit: None,
            comparison: Some(&cmp),
            extra_warnings: vec![],
            notes: None,
        });

        let ser = report.series.as_ref().unwrap();
        // Bin 0 (sigma=0, residual=-15) and bin 4 (sigma=0) must be None, NOT 0.0 / Inf / NaN.
        assert_eq!(ser.sigma[0], 0.0);
        assert_eq!(ser.residuals[0], -15.0);
        assert_eq!(ser.pull[0], None);
        assert_eq!(ser.pull[4], None);
        // Active bins with sigma = 2: pulls = (+4/2 = +2, 0/2 = 0, -4/2 = -2).
        assert_eq!(ser.pull[1], Some(2.0));
        assert_eq!(ser.pull[2], Some(0.0));
        assert_eq!(ser.pull[3], Some(-2.0));
        // Singular peak position_err mapped cleanly to None.
        assert_eq!(
            report
                .peaks
                .as_ref()
                .unwrap()
                .measured
                .as_ref()
                .unwrap()
                .position_err,
            None
        );

        // Full JSON round-trip preserves exact equality (no NaN/Inf leakage).
        let json_txt = to_json_pretty(&report).unwrap();
        let parsed: ComparisonReport = serde_json::from_str(&json_txt).unwrap();
        assert_eq!(parsed, report);

        // HTML renders cleanly with no "NaN" or non-finite numeric text.
        let html = render_html(&report);
        assert!(!html.contains("NaN"), "HTML must not render NaN");
        assert!(
            !html.contains("Infinity") && !html.contains("± inf") && !html.contains("± -inf"),
            "HTML must not render non-finite values"
        );
    }

    #[test]
    fn export_metadata_and_canonical_digest_roundtrip() {
        let cmp = sample_comparison();
        let mut rep = build_comparison_report(ComparisonReportBuild {
            title: "Export Meta Test".into(),
            run_version: Some("1.0.3".into()),
            files: vec![ReportFileEntry {
                role: "measurement".into(),
                name: "m.csv".into(),
                format: "csv".into(),
                sha256: "f".repeat(64),
                size_bytes: Some(80),
            }],
            run_id: Some("r_meta".into()),
            project_name: None,
            simulation_seed: None,
            study_id: None,
            setup: None,
            compare_options: &CompareOptions::default(),
            extra_inputs: BTreeMap::new(),
            synthetic: false,
            gate: None,
            split_audit: None,
            comparison: Some(&cmp),
            extra_warnings: vec![],
            notes: None,
        });

        assert!(rep.generated_unix_s > 0);
        assert_eq!(rep.exported_unix_s, None);
        assert_eq!(rep.exporter_version, None);

        let gen_ts = rep.generated_unix_s;
        rep.stamp_export();
        assert_eq!(rep.generated_unix_s, gen_ts);
        let exp_ts = rep.exported_unix_s.expect("exported_unix_s");
        assert!(exp_ts >= rep.generated_unix_s);
        assert_eq!(
            rep.exporter_version.as_deref(),
            Some(current_exporter_version().as_str())
        );

        let d0 = canonical_report_sha256(&rep).unwrap();
        // Updating export metadata or signing -0.0 does not alter canonical core digest.
        rep.exported_unix_s = Some(rep.generated_unix_s + 123);
        rep.exporter_version = Some("9.9.9+test".into());
        rep.normalization.as_mut().unwrap().axis_shift = -0.0;
        let d1 = canonical_report_sha256(&rep).unwrap();
        assert_eq!(d0, d1);

        // Legacy JSON without exported_unix_s / exporter_version still deserializes cleanly.
        let mut val: serde_json::Value =
            serde_json::from_str(&to_json_pretty(&rep).unwrap()).unwrap();
        val.as_object_mut().unwrap().remove("exported_unix_s");
        val.as_object_mut().unwrap().remove("exporter_version");
        let legacy: ComparisonReport = serde_json::from_value(val).unwrap();
        assert_eq!(legacy.exported_unix_s, None);
        assert_eq!(legacy.exporter_version, None);
        assert_eq!(canonical_report_sha256(&legacy).unwrap(), d0);
        assert!(reports_core_equal(&rep, &legacy).unwrap());

        // stamp_export restores current exporter_version and timestamp.
        let mut restamped = legacy;
        restamped.stamp_export();
        assert!(restamped.exported_unix_s.is_some());
        assert_eq!(
            restamped.exporter_version.as_deref(),
            Some(current_exporter_version().as_str())
        );
    }

    #[test]
    fn report_propagates_rebin_covariance_and_waveform_warnings_without_time_resolution() {
        // 1) Binned spectrum with fractional rebinning (dx=2 -> dx=3): report JSON & HTML must
        //    include the inter-bin covariance warning.
        let meas_dx3 = Spectrum {
            name: "dx3".into(),
            counts: vec![24.0, 48.0, 60.0, 18.0],
            calibration: vec![1.5, 3.0],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let opts = CompareOptions {
            align_photopeak: false,
            normalization: NormalizationMode::None,
            ..Default::default()
        };
        let cmp_rebin = compare_binned_spectrum(
            &meas_dx3,
            None,
            &[1.0, 3.0, 5.0, 7.0, 9.0, 11.0],
            &[12.0, 24.0, 36.0, 48.0, 24.0, 6.0],
            None,
            &opts,
        )
        .unwrap();
        let rep_rebin = build_comparison_report(ComparisonReportBuild {
            title: "Rebinned Covariance Check".into(),
            run_version: None,
            files: vec![],
            run_id: None,
            project_name: None,
            simulation_seed: None,
            study_id: None,
            setup: None,
            compare_options: &opts,
            extra_inputs: BTreeMap::new(),
            synthetic: false,
            gate: None,
            split_audit: None,
            comparison: Some(&cmp_rebin),
            extra_warnings: vec![],
            notes: None,
        });
        assert!(
            rep_rebin
                .warnings
                .iter()
                .any(|w| w.contains("kovaryans") && w.contains("covariance")),
            "{:?}",
            rep_rebin.warnings
        );
        let json_rebin = to_json_pretty(&rep_rebin).unwrap();
        assert!(json_rebin.contains("covariance"));
        let html_rebin = render_html(&rep_rebin);
        assert!(html_rebin.contains("kovaryans") && html_rebin.contains("covariance"));

        // 2) Waveform with pulse leading edge intruding into [0..4] under EstimatedNoise:
        //    peaks are still detected, resolution_pct & d_resolution_pp must be None (omitted in
        //    JSON, rendered as "—" in HTML), and the non-pre-pulse baseline warning must be present.
        let t: Vec<f64> = (0..40).map(|i| i as f64).collect();
        let v: Vec<f64> = t
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let n = if i & 1 == 0 { 0.2 } else { -0.2 };
                n + 100.0 * (-0.5 * ((x - 5.0) / 1.5).powi(2)).exp()
            })
            .collect();
        let wf = crate::measurement::Waveform {
            name: "early_pulse".into(),
            t_ns: t.clone(),
            values: v.clone(),
            unit: "mV".into(),
        };
        let cmp_wf = crate::compare::compare_waveform(&wf, &t, &v, &opts).unwrap();
        let rep_wf = build_comparison_report(ComparisonReportBuild {
            title: "Waveform Baseline Check".into(),
            run_version: None,
            files: vec![],
            run_id: None,
            project_name: None,
            simulation_seed: None,
            study_id: None,
            setup: None,
            compare_options: &opts,
            extra_inputs: BTreeMap::new(),
            synthetic: false,
            gate: None,
            split_audit: None,
            comparison: Some(&cmp_wf),
            extra_warnings: vec![],
            notes: None,
        });
        let pk = rep_wf.peaks.as_ref().unwrap();
        assert_eq!(pk.measured.as_ref().unwrap().resolution_pct, None);
        assert_eq!(pk.simulated.as_ref().unwrap().resolution_pct, None);
        assert_eq!(pk.d_resolution_pp, None);
        assert!(rep_wf.warnings.iter().any(|w| w.contains("EstimatedNoise")));
        let html_wf = render_html(&rep_wf);
        assert!(html_wf.contains("EstimatedNoise"));
        assert!(!html_wf.contains("NaN"));
    }

    #[test]
    fn exported_unix_s_reflects_actual_export_time_while_preserving_generated_unix_s() {
        let dir =
            std::env::temp_dir().join(format!("df_calib_yn1_export_ts_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cmp = sample_comparison();
        let mut rep = build_comparison_report(ComparisonReportBuild {
            title: "Export Timestamp Separation".into(),
            run_version: Some("1.0.3".into()),
            files: vec![],
            run_id: Some("r_ts".into()),
            project_name: None,
            simulation_seed: None,
            study_id: None,
            setup: None,
            compare_options: &CompareOptions::default(),
            extra_inputs: BTreeMap::new(),
            synthetic: false,
            gate: None,
            split_audit: None,
            comparison: Some(&cmp),
            extra_warnings: vec![],
            notes: None,
        });

        // Newly generated report carries only generated_unix_s, not exported_unix_s.
        assert!(rep.generated_unix_s > 0);
        assert_eq!(rep.exported_unix_s, None);
        assert_eq!(rep.exporter_version, None);

        // Simulate a report generated earlier (and even previously exported with stale metadata).
        let old_generated = 1_700_000_000u64;
        let stale_exported = 1_700_000_123u64;
        rep.generated_unix_s = old_generated;
        rep.exported_unix_s = Some(stale_exported);
        rep.exporter_version = Some("0.0.1+stale".into());

        // 1) Disk export via write_comparison_reports must stamp the real export moment.
        let before_disk = now_unix_s();
        write_comparison_reports(&dir, &rep).unwrap();
        let after_disk = now_unix_s();

        let disk_json = std::fs::read_to_string(dir.join("comparison_report.json")).unwrap();
        let disk_html = std::fs::read_to_string(dir.join("comparison_report.html")).unwrap();
        let disk_rep: ComparisonReport = serde_json::from_str(&disk_json).unwrap();
        assert_eq!(disk_rep.generated_unix_s, old_generated);
        let disk_exp = disk_rep.exported_unix_s.expect("disk exported_unix_s");
        assert!(
            (before_disk..=after_disk).contains(&disk_exp),
            "disk exported_unix_s ({disk_exp}) must fall within [{before_disk}, {after_disk}]"
        );
        assert!(disk_exp > stale_exported);
        assert_eq!(
            disk_rep.exporter_version.as_deref(),
            Some(current_exporter_version().as_str())
        );
        assert!(disk_html.contains(&format!("UNIX: {old_generated}")));
        assert!(disk_html.contains(&format!("Exported UNIX: {disk_exp}")));

        // 2) Direct export helpers (export_json_pretty / export_html) stamp actual export time too.
        let before_mem = now_unix_s();
        let exp_json = export_json_pretty(&rep).unwrap();
        let exp_html = export_html(&rep);
        let after_mem = now_unix_s();
        let parsed_exp: ComparisonReport = serde_json::from_str(&exp_json).unwrap();
        assert_eq!(parsed_exp.generated_unix_s, old_generated);
        let mem_exp = parsed_exp
            .exported_unix_s
            .expect("export_json exported_unix_s");
        assert!((before_mem..=after_mem).contains(&mem_exp));
        assert!(mem_exp > stale_exported);
        assert_eq!(
            parsed_exp.exporter_version.as_deref(),
            Some(current_exporter_version().as_str())
        );
        assert!(exp_html.contains(&format!("UNIX: {old_generated}")));
        assert!(exp_html.contains("Exported UNIX: "));
        assert!(!exp_html.contains(&format!("Exported UNIX: {stale_exported}")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
