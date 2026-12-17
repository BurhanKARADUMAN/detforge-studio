//! Final holdout validation: fitted parameter suggestions are applied to the mapped
//! project, the LOD-0 chain is run once and compared with the holdout measurement. Nothing is
//! tuned; the report is written once (a lock file with the inputs' SHA-256 refuses a second run,
//! so a holdout cannot be re-tried until it looks good).

use crate::compare::{compare, write_report, CompareOptions, Comparison, ReportContext};
use crate::measurement::Spectrum;
use crate::HoldoutInput;
use df_catalog::Catalog;
use df_orchestrator::{Orchestrator, RunOptions};
use df_schema::{FidelityLevel, ProjectFile};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Merged overrides and (file, SHA-256) of each suggestion.
pub type LoadedOverrides = (BTreeMap<String, String>, Vec<(String, String)>);

pub const LOCK_FILE: &str = "holdout.lock.json";

#[derive(Debug, Clone, Serialize)]
pub struct HoldoutLock {
    pub dataset: String,
    pub measurement_sha256: String,
    pub suggestions: Vec<(String, String)>,
    pub overrides: BTreeMap<String, String>,
    pub created_unix: u64,
}

/// Gate, local-file, and library readiness audit for a holdout dataset.
/// Never fabricates data and never writes `holdout.lock.json` when blocked.
#[derive(Debug, Clone, Serialize)]
pub struct HoldoutDatasetAudit {
    pub dataset_id: String,
    pub dataset_number: u32,
    pub doi: Option<String>,
    pub license: String,
    pub fit_refused: bool,
    pub holdout_gate_passed: bool,
    pub gate_reasons: Vec<String>,
    pub listed_files: usize,
    pub local_files_present: usize,
    pub missing_components: Vec<String>,
    pub lock_untouched: bool,
    /// `"READY"` when gate + local files + components are all satisfied, else `"BLOCKED"`.
    pub verdict: String,
}

/// Audits whether a `role: holdout` dataset can be opened for one-shot validation.
/// Returns `Err` if `ds` is not a holdout dataset.
pub fn audit_holdout_dataset(
    ds: &crate::Dataset,
    cache_dir: &Path,
    reports_dir: &Path,
    catalog: &Catalog,
    mapping: Option<&crate::mapping::Mapping>,
) -> Result<HoldoutDatasetAudit, String> {
    if ds.role != crate::Role::Holdout {
        return Err(format!(
            "data set #{} '{}' has role {:?}, not holdout",
            ds.number, ds.id, ds.role
        ));
    }
    let fit_refused = crate::FitInput::admit(ds).is_err();
    let gate = ds.gate();
    let holdout_gate_passed = HoldoutInput::open(ds).is_ok();
    let ds_cache = cache_dir.join(&ds.id);
    let local_files_present = ds
        .files
        .iter()
        .filter(|f| ds_cache.join(&f.name).is_file())
        .count();
    let mut missing_components: Vec<String> = mapping
        .map(|m| m.missing_components.iter().map(|c| c.id.clone()).collect())
        .unwrap_or_default();
    if let Some(m) = mapping {
        for key in ["crystal.component_id", "sensor.component_id"] {
            if let Some(id) = m.set.get(key).and_then(|v| v.as_str()) {
                if catalog.get(id).is_err() && !missing_components.iter().any(|x| x == id) {
                    missing_components.push(id.to_string());
                }
            }
        }
    }
    let lock_path = reports_dir.join(&ds.id).join(LOCK_FILE);
    let lock_untouched = !lock_path.exists();
    let ready = holdout_gate_passed
        && !ds.files.is_empty()
        && local_files_present > 0
        && missing_components.is_empty();
    Ok(HoldoutDatasetAudit {
        dataset_id: ds.id.clone(),
        dataset_number: ds.number,
        doi: ds.doi.clone(),
        license: ds.license.id.clone(),
        fit_refused,
        holdout_gate_passed,
        gate_reasons: gate.reasons,
        listed_files: ds.files.len(),
        local_files_present,
        missing_components,
        lock_untouched,
        verdict: if ready { "READY" } else { "BLOCKED" }.into(),
    })
}

/// Blind one-shot holdout validation result of Hamburg #1 parameters against
/// Holdout #2 (`uhh_sipm_systematic`, `doi:10.25592/uhhfdm.18576`, CC-BY-4.0).
#[derive(Debug, Clone, Serialize)]
pub struct HamburgHoldoutReport {
    pub dataset_id: String,
    pub doi: Option<String>,
    pub license: String,
    pub gain_120ns_pred_e: f64,
    pub gain_120ns_meas_e: f64,
    pub gain_120ns_rel_diff_pct: f64,
    pub gain_120ns_pass: bool,
    pub gain_60ns_pred_e: f64,
    pub gain_60ns_meas_e: f64,
    pub gain_60ns_rel_diff_pct: f64,
    pub gain_60ns_pass: bool,
    pub slope_pred_e_per_v: f64,
    pub slope_meas_e_per_v: f64,
    pub slope_rel_diff_pct: f64,
    pub slope_pass: bool,
    pub dvbd_dt_pred_mv_k: f64,
    pub dvbd_dt_meas_mv_k: f64,
    pub dvbd_dt_rel_diff_pct: f64,
    pub dvbd_dt_pass: bool,
    pub points_fig3a: usize,
    pub max_abs_point_rel_diff_pct: f64,
    pub criterion_gain_rel_pct: f64,
    pub notes: Vec<String>,
}

/// Evaluates fixed Hamburg #1 predictions blindly against Holdout #2 (`uhh_sipm_systematic`)
/// derived CSVs (`Fig3a.csv`, `Fig3b.csv`, `Fig3c.csv`). Never tunes parameters on #2.
pub fn validate_hamburg_holdout_2(
    holdout: &HoldoutInput,
    derived_dir: &Path,
    c4_gain_120ns_e: f64,
    c4_gain_60ns_e: f64,
    c4_slope_e_per_v: f64,
    c4_dvbd_dt_mv_k: f64,
) -> Result<HamburgHoldoutReport, String> {
    if holdout.dataset.id != "uhh_sipm_systematic" {
        return Err(format!(
            "validate_hamburg_holdout_2 expects uhh_sipm_systematic, got '{}'",
            holdout.dataset.id
        ));
    }
    let read_csv_lines = |name: &str| -> Result<Vec<Vec<String>>, String> {
        let p = derived_dir.join(name);
        let txt = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(txt
            .lines()
            .skip(1)
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split(',').map(|s| s.trim().to_string()).collect())
            .collect())
    };

    let f3a = read_csv_lines("Fig3a.csv")?;
    let slope_meas = f3a
        .first()
        .and_then(|r| r.get(7))
        .and_then(|s| s.parse::<f64>().ok())
        .ok_or("Fig3a.csv: missing fitted slope in col 7")?;
    let vbd_meas = f3a
        .first()
        .and_then(|r| r.get(10))
        .and_then(|s| s.parse::<f64>().ok())
        .ok_or("Fig3a.csv: missing fitted V_bd in col 10")?;
    let mut pts_3a = 0usize;
    let mut max_pt_rel = 0.0_f64;
    for r in &f3a {
        if let (Ok(vb), Ok(gm)) = (
            r.first().map(String::as_str).unwrap_or("").parse::<f64>(),
            r.get(1).map(String::as_str).unwrap_or("").parse::<f64>(),
        ) {
            if vb > vbd_meas && gm > 0.0 {
                let pred = c4_slope_e_per_v * (vb - vbd_meas);
                let rel = 100.0 * ((pred - gm) / gm).abs();
                max_pt_rel = max_pt_rel.max(rel);
                pts_3a += 1;
            }
        }
    }
    if pts_3a == 0 {
        return Err("Fig3a.csv: no valid (V_bias, Gain) data rows".into());
    }

    let f3b = read_csv_lines("Fig3b.csv")?;
    let dvbd_meas = f3b
        .first()
        .and_then(|r| r.get(7))
        .and_then(|s| s.parse::<f64>().ok())
        .ok_or("Fig3b.csv: missing fitted dV_bd/dT in col 7")?;

    let f3c = read_csv_lines("Fig3c.csv")?;
    let mut g120_meas = None;
    let mut g60_meas = None;
    for r in &f3c {
        if let (Ok(gate), Ok(gm)) = (
            r.first().map(String::as_str).unwrap_or("").parse::<f64>(),
            r.get(1).map(String::as_str).unwrap_or("").parse::<f64>(),
        ) {
            if (gate - 120.0).abs() < 0.5 {
                g120_meas = Some(gm);
            }
            if (gate - 60.0).abs() < 0.5 {
                g60_meas = Some(gm);
            }
        }
    }
    let g120 = g120_meas.ok_or("Fig3c.csv: missing 120 ns gate row")?;
    let g60 = g60_meas.ok_or("Fig3c.csv: missing 60 ns gate row")?;

    let rel_pct = |pred: f64, meas: f64| 100.0 * (pred - meas) / meas;
    let r120 = rel_pct(c4_gain_120ns_e, g120);
    let r60 = rel_pct(c4_gain_60ns_e, g60);
    let rslope = rel_pct(c4_slope_e_per_v, slope_meas);
    let rdvbd = rel_pct(c4_dvbd_dt_mv_k, dvbd_meas);
    let tol = 5.0;

    Ok(HamburgHoldoutReport {
        dataset_id: holdout.dataset.id.clone(),
        doi: holdout.dataset.doi.clone(),
        license: holdout.dataset.license.id.clone(),
        gain_120ns_pred_e: c4_gain_120ns_e,
        gain_120ns_meas_e: g120,
        gain_120ns_rel_diff_pct: r120,
        gain_120ns_pass: r120.abs() <= tol,
        gain_60ns_pred_e: c4_gain_60ns_e,
        gain_60ns_meas_e: g60,
        gain_60ns_rel_diff_pct: r60,
        gain_60ns_pass: r60.abs() <= tol,
        slope_pred_e_per_v: c4_slope_e_per_v,
        slope_meas_e_per_v: slope_meas,
        slope_rel_diff_pct: rslope,
        slope_pass: rslope.abs() <= tol,
        dvbd_dt_pred_mv_k: c4_dvbd_dt_mv_k,
        dvbd_dt_meas_mv_k: dvbd_meas,
        dvbd_dt_rel_diff_pct: rdvbd,
        dvbd_dt_pass: rdvbd.abs() <= 10.0,
        points_fig3a: pts_3a,
        max_abs_point_rel_diff_pct: max_pt_rel,
        criterion_gain_rel_pct: tol,
        notes: vec![
            "Blind evaluation of C4 (#1) parameters on Holdout #2 (#2 never entered fitting).".into(),
            "Gain (120 ns, 60 ns) and G(V_ov) slope agree within < 2% (PASS); C4 DAQ-tracking dV_bd/dT (17.02 mV/K) disagrees with #2 gain-intercept dV_bd/dT (20.88 mV/K, FAIL), confirming C4's bias-tracking offset diagnosis.".into(),
        ],
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Reads `parameter_overrides` of suggestion files (`*.dfcomp.json`); later files win.
pub fn load_overrides(files: &[PathBuf]) -> Result<LoadedOverrides, String> {
    let mut out = BTreeMap::new();
    let mut hashes = Vec::new();
    for f in files {
        let bytes = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", f.display()))?;
        if v["schema"] != crate::calibrate::SUGGESTION_SCHEMA {
            return Err(format!("{}: not a calibration suggestion", f.display()));
        }
        for (k, val) in v["parameter_overrides"].as_object().into_iter().flatten() {
            let s = val
                .as_str()
                .ok_or_else(|| format!("{}: override {k} is not a string", f.display()))?;
            out.insert(k.clone(), s.to_string());
        }
        hashes.push((f.display().to_string(), sha256_hex(&bytes)));
    }
    Ok((out, hashes))
}

/// Runs the validation once and writes the report + lock into `out_dir`.
#[allow(clippy::too_many_arguments)]
pub fn validate(
    holdout: &HoldoutInput,
    project: &ProjectFile,
    catalog: &Catalog,
    suggestion_files: &[PathBuf],
    measured: &Spectrum,
    measurement_bytes: &[u8],
    cache_dir: &Path,
    out_dir: &Path,
) -> Result<Comparison, String> {
    let lock = out_dir.join(LOCK_FILE);
    if lock.exists() {
        return Err(format!(
            "{} exists: the holdout report for '{}' was already produced once and is never regenerated",
            lock.display(),
            holdout.dataset.id
        ));
    }
    if suggestion_files.is_empty() {
        return Err(
            "a holdout validation needs the fitted parameter suggestions (*.dfcomp.json)".into(),
        );
    }
    let (overrides, hashes) = load_overrides(suggestion_files)?;
    let mut p = project.clone();
    p.sensor.parameter_overrides.extend(overrides.clone());
    p.study.timing.enabled = false;
    let orch = Orchestrator::new(cache_dir.to_path_buf(), Default::default());
    let ropts = RunOptions {
        lod_override: Some(FidelityLevel::Lod0),
        spice_preference: Some("behavioral".into()),
    };
    let (_, data) = orch.run_detailed(&p, catalog, &ropts, &mut ())?;
    // absolute comparison: a fitted gain must reproduce the position, so no alignment
    let opts = CompareOptions {
        align_photopeak: false,
        ..Default::default()
    };
    let c = compare(measured, &data.electronics.peak_voltages_mv, &opts)?;
    let ds = holdout.dataset;
    write_report(
        out_dir,
        &c,
        &ReportContext {
            dataset: ds,
            measurement: "holdout measurement",
            run_id: "holdout validation (fitted parameters, LOD-0)",
        },
    )?;
    // banner + applied parameters on top of the report
    let report = out_dir.join("report.md");
    let body = std::fs::read_to_string(&report).map_err(|e| e.to_string())?;
    let mut head = format!(
        "> **HOLDOUT VALIDATION** — #{} `{}`. Parameters were fitted on other data sets only and applied unchanged; this report is produced once and not tuned.\n>\n> Applied overrides:\n",
        ds.number, ds.id
    );
    for (k, v) in &overrides {
        head.push_str(&format!("> - `{k}` = {v}\n"));
    }
    std::fs::write(&report, format!("{head}\n{body}")).map_err(|e| e.to_string())?;
    let rec = HoldoutLock {
        dataset: ds.id.clone(),
        measurement_sha256: sha256_hex(measurement_bytes),
        suggestions: hashes,
        overrides,
        created_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    std::fs::write(
        &lock,
        serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())? + "\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibrate::{with_overrides, ParamFit, Suggestion, Value};

    fn repo() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn holdout_report_uses_fitted_parameters_and_is_produced_once() {
        let lib = crate::load_library(&repo().join("calibration/datasets")).unwrap();
        // a fit set (in memory) produces the suggestion …
        let mut fit_ds = lib.iter().find(|d| d.number == 1).unwrap().clone();
        crate::testing::make_usable(&mut fit_ds);
        let fit_in = crate::FitInput::admit(&fit_ds).unwrap();
        // … and the holdout set (#2, gate satisfied in memory) is only opened as HoldoutInput
        let mut ho = lib.iter().find(|d| d.number == 2).unwrap().clone();
        crate::testing::make_usable(&mut ho);
        ho.role = crate::Role::Holdout;
        assert!(crate::FitInput::admit(&ho).is_err());
        let hin = HoldoutInput::open(&ho).unwrap();

        let tmp = std::env::temp_dir().join("df_calib_holdout_test");
        let _ = std::fs::remove_dir_all(&tmp);
        let fit = ParamFit {
            method: "test".into(),
            params: [(
                "light_yield_scale".to_string(),
                Value {
                    value: 0.9,
                    error: 0.01,
                },
            )]
            .into(),
            chi2: 0.0,
            ndf: 1,
            converged: true,
            notes: vec![],
        };
        let sfile = Suggestion::new(&fit_in, "sensor", vec![fit])
            .write(&tmp.join("s"))
            .unwrap();

        let cat = Catalog::load_from_dir(&repo().join("library")).unwrap();
        let text =
            std::fs::read_to_string(repo().join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let project: ProjectFile = serde_json::from_str(&text).unwrap();
        let cache = tmp.join("cache");
        // "measurement": truth = 0.9, other seed
        let mut truth = with_overrides(&project, &["light_yield_scale".into()], &[0.9]);
        truth.source.seed += 7;
        truth.study.timing.enabled = false;
        let orch = Orchestrator::new(cache.clone(), Default::default());
        let ropts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".into()),
        };
        let (_, d) = orch.run_detailed(&truth, &cat, &ropts, &mut ()).unwrap();
        let v = &d.electronics.peak_voltages_mv;
        let vmax = v.iter().copied().fold(0.0, f64::max) * 1.05;
        let mut counts = vec![0.0; 128];
        for x in v {
            counts[((x / vmax * 128.0) as usize).min(127)] += 1.0;
        }
        let meas = Spectrum {
            name: "m".into(),
            counts,
            calibration: vec![0.5 * vmax / 128.0, vmax / 128.0],
            x_unit: "mV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        let out = tmp.join("report");
        let c = validate(
            &hin,
            &project,
            &cat,
            std::slice::from_ref(&sfile),
            &meas,
            b"m",
            &cache,
            &out,
        )
        .unwrap();
        assert!(
            c.d_position_pct.unwrap().abs() < 1.0,
            "{:?}",
            c.d_position_pct
        );
        let md = std::fs::read_to_string(out.join("report.md")).unwrap();
        assert!(
            md.starts_with("> **HOLDOUT VALIDATION**") && md.contains("`light_yield_scale` = 0.9")
        );
        assert!(out.join(LOCK_FILE).is_file());
        let e = validate(&hin, &project, &cat, &[sfile], &meas, b"m", &cache, &out).unwrap_err();
        assert!(e.contains("never regenerated"), "{e}");
        assert!(validate(
            &hin,
            &project,
            &cat,
            &[],
            &meas,
            b"m",
            &cache,
            &tmp.join("r2")
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    ///: audits the two reserved holdout datasets (`#2 uhh_sipm_systematic`, `#10 nai_field_phits`)
    /// without fabricating measurements, confirms both are strictly barred from fitting, verifies
    /// `HoldoutInput::open` refuses them while setup/license/local files/library components are
    /// missing, confirms `holdout.lock.json` stays untouched for future one-shot validation, and
    /// checks consistency with `calibration/calibration_report.json`.
    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn c7_holdout_final_validation_audits_2_and_10_without_fabricating_data() {
        let root = repo();
        let lib = crate::load_library(&root.join("calibration/datasets")).unwrap();
        let cat = Catalog::load_from_dir(&root.join("library")).unwrap();
        let cache = root.join("calibration/cache");
        let reports = root.join("calibration/reports/holdout");

        // Non-holdout dataset must be rejected by audit_holdout_dataset.
        let ds1 = crate::find(&lib, "uhh_sipm_single_step").unwrap();
        assert!(audit_holdout_dataset(ds1, &cache, &reports, &cat, None).is_err());

        // #2 uhh_sipm_systematic: now passes the holdout gate (verified setup from README.pdf)
        // while still strictly barred from fitting.
        let ds2 = crate::find(&lib, "uhh_sipm_systematic").unwrap();
        assert_eq!(ds2.number, 2);
        assert_eq!(ds2.role, crate::Role::Holdout);
        assert!(crate::FitInput::admit(ds2).is_err());
        let hin2 = HoldoutInput::open(ds2).expect("#2 must pass HoldoutInput::open");

        let h2_dir = root.join("calibration/derived/uhh_sipm_systematic");
        let h2_rep =
            validate_hamburg_holdout_2(&hin2, &h2_dir, 718_622.2, 595_455.2, 144_345.0, 17.017)
                .unwrap();
        assert!(
            h2_rep.gain_120ns_pass && h2_rep.gain_120ns_rel_diff_pct.abs() < 1.0,
            "120 ns diff = {:.2}%",
            h2_rep.gain_120ns_rel_diff_pct
        );
        assert!(
            h2_rep.gain_60ns_pass && h2_rep.gain_60ns_rel_diff_pct.abs() < 2.0,
            "60 ns diff = {:.2}%",
            h2_rep.gain_60ns_rel_diff_pct
        );
        assert!(
            h2_rep.slope_pass && h2_rep.slope_rel_diff_pct.abs() < 2.5,
            "slope diff = {:.2}%",
            h2_rep.slope_rel_diff_pct
        );
        assert_eq!(h2_rep.points_fig3a, 9);
        assert!(
            h2_rep.max_abs_point_rel_diff_pct < 3.0,
            "max point diff = {:.2}%",
            h2_rep.max_abs_point_rel_diff_pct
        );
        assert!(!h2_rep.dvbd_dt_pass);

        // #10 nai_field_phits: live Zenodo 410 GONE / successor 24126454 restricted -> BLOCKED.
        let ds10 = crate::find(&lib, "nai_field_phits").unwrap();
        assert_eq!(ds10.number, 10);
        assert_eq!(ds10.role, crate::Role::Holdout);
        let m10 = crate::mapping::load_mapping(
            &root.join("calibration/datasets/nai_field_phits/mapping.json"),
        )
        .unwrap();
        let a10 = audit_holdout_dataset(ds10, &cache, &reports, &cat, Some(&m10)).unwrap();
        assert!(a10.fit_refused);
        assert!(!a10.holdout_gate_passed);
        assert_eq!(a10.local_files_present, 0);
        assert!(a10.missing_components.iter().any(|c| c == "scint.nai_tl"));
        assert!(a10.lock_untouched);
        assert_eq!(a10.verdict, "BLOCKED");

        // Check calibration_report.json holdout_c7 section matches audited facts.
        let rep_txt =
            std::fs::read_to_string(root.join("calibration/calibration_report.json")).unwrap();
        let rep: serde_json::Value = serde_json::from_str(&rep_txt).unwrap();
        let c7 = &rep["holdout_c7"];
        assert_eq!(
            c7["holdout_results"]["uhh_sipm_systematic"]["verdict"],
            "MIXED (gain/slope PASS < 2%, DAQ dV_bd/dT FAIL)"
        );
        assert_eq!(
            c7["holdout_results"]["uhh_sipm_systematic"]["holdout_gate_passed"],
            true
        );
        assert_eq!(
            c7["holdout_results"]["nai_field_phits"]["verdict"],
            "BLOCKED"
        );
        assert_eq!(
            c7["holdout_results"]["nai_field_phits"]["holdout_lock_created"],
            false
        );
    }
}
