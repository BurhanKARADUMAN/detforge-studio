//! User-supplied measurement (V2): CSV / NPES JSON / MCA spectrum + setup form → gate →
//! comparison report.
//!
//! The gate is closed while a required setup field (crystal, sensor, bias, temperature) is
//! missing or implausible; the reasons are returned, nothing is guessed. A user import is never
//! a fit input (role `qualitative`): it only feeds the comparison report. Files that declare
//! themselves synthetic ("SYNTHETIC" / "NOT A MEASUREMENT") are labelled "ölçüm değil" in every
//! report artifact.

use crate::compare::{compare, write_report, CompareOptions, Comparison, ReportContext};
use crate::import::{csv_table, npes_json};
use crate::measurement::{Measurement, Spectrum};
use crate::report::{
    build_comparison_report, write_comparison_reports_stamped, ComparisonReport,
    ComparisonReportBuild, ReportFileEntry,
};
use crate::split::{
    audit_split_readonly, begin_split_audit, normalize_sha256_list, normalize_study_id,
    DatasetSplit, SplitAudit, SplitCheckRequest, SplitLedgerCommit, SplitLedgerTx,
};
use crate::{Dataset, License, Origin, Role, SetupField, DATASET_SCHEMA, OWN_UNPUBLISHED};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

/// Label put on reports built from synthetic example files.
pub const NOT_A_MEASUREMENT: &str = "ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data";

/// Setup form of a user measurement. `electronics` is optional context; the other four are
/// required.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserSetup {
    #[serde(default)]
    pub crystal: String,
    #[serde(default)]
    pub sensor: String,
    /// SiPM / PMT bias voltage [V].
    #[serde(default)]
    pub bias_v: Option<f64>,
    /// Sensor temperature [°C].
    #[serde(default)]
    pub temperature_c: Option<f64>,
    #[serde(default)]
    pub electronics: String,
}

impl UserSetup {
    /// Why the gate is closed (empty = open).
    pub fn missing(&self) -> Vec<String> {
        let mut r = Vec::new();
        if self.crystal.trim().is_empty() {
            r.push("setup.crystal missing (use \"none\" for a bare sensor)".to_string());
        }
        if self.sensor.trim().is_empty() {
            r.push("setup.sensor missing".to_string());
        }
        match self.bias_v {
            None => r.push("setup.bias_v missing".to_string()),
            Some(v) if !v.is_finite() || v <= 0.0 => {
                r.push(format!("setup.bias_v {v} must be a positive voltage"))
            }
            Some(_) => {}
        }
        match self.temperature_c {
            None => r.push("setup.temperature_c missing".to_string()),
            Some(t) if !t.is_finite() || !(-273.15..=200.0).contains(&t) => r.push(format!(
                "setup.temperature_c {t} is not a plausible °C value"
            )),
            Some(_) => {}
        }
        r
    }
}

/// An imported spectrum plus what is known about the file.
#[derive(Debug, Clone)]
pub struct UserSpectrum {
    pub spectrum: Spectrum,
    /// "csv" | "npes" | "mca"
    pub format: &'static str,
    pub file_name: String,
    pub sha256: String,
    /// The file declares itself synthetic (not a real measurement).
    pub synthetic: bool,
}

/// Outcome of the gate: `open` only if file and form are complete.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserGate {
    pub open: bool,
    pub reasons: Vec<String>,
}

fn looks_synthetic(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("synthetic")
        || t.contains("not a measurement")
        || t.contains("ölçüm değil")
        || t.contains("olcum degil")
}

// ------------------------------------------------------------------ MCA

/// Amptek PMCA `.mca` text: `<<PMCA SPECTRUM>>` header (`KEY - value`), optional
/// `<<CALIBRATION>>` (`LABEL - unit` + `channel value` pairs; linear least squares) and
/// `<<DATA>>` (one count per line) up to `<<END>>`.
pub fn parse_mca(text: &str, name: &str) -> Result<Spectrum, String> {
    #[derive(PartialEq)]
    enum Sec {
        Head,
        Cal,
        Data,
        End,
    }
    let mut sec = Sec::Head;
    let (mut counts, mut pairs) = (Vec::<f64>::new(), Vec::<(f64, f64)>::new());
    let mut meta = BTreeMap::new();
    let mut label = String::new();
    let mut live = None;
    let mut seen_header = false;
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() {
            continue;
        }
        let up = l.to_ascii_uppercase();
        match up.as_str() {
            "<<PMCA SPECTRUM>>" => {
                seen_header = true;
                continue;
            }
            "<<CALIBRATION>>" => {
                sec = Sec::Cal;
                continue;
            }
            "<<DATA>>" => {
                sec = Sec::Data;
                continue;
            }
            "<<END>>" => {
                sec = Sec::End;
                break;
            }
            _ if up.starts_with("<<") => {
                // other sections (ROI, DPP STATUS, …) are skipped
                sec = Sec::End;
                continue;
            }
            _ => {}
        }
        match sec {
            Sec::Head => {
                if let Some((k, v)) = l.split_once(" - ") {
                    if k.trim() == "LIVE_TIME" {
                        live = v.trim().parse::<f64>().ok();
                    }
                    meta.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            Sec::Cal => {
                if let Some(v) = l.strip_prefix("LABEL - ") {
                    label = v.trim().to_string();
                } else {
                    let mut it = l.split_whitespace();
                    let (a, b) = (it.next(), it.next());
                    match (
                        a.and_then(|s| s.parse::<f64>().ok()),
                        b.and_then(|s| s.parse::<f64>().ok()),
                    ) {
                        (Some(a), Some(b)) => pairs.push((a, b)),
                        _ => return Err(format!("MCA: line {}: bad calibration pair", i + 1)),
                    }
                }
            }
            Sec::Data => {
                let v = l
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.0 && v.fract() == 0.0)
                    .ok_or_else(|| format!("MCA: line {}: '{l}' is not a count", i + 1))?;
                counts.push(v);
            }
            Sec::End => {}
        }
    }
    if !seen_header {
        return Err("MCA: missing <<PMCA SPECTRUM>> header".into());
    }
    if sec == Sec::Head || counts.is_empty() {
        return Err("MCA: no <<DATA>> section".into());
    }
    let calibration = if pairs.len() >= 2 {
        let n = pairs.len() as f64;
        let (sx, sy) = pairs.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        let (sxx, sxy) = pairs
            .iter()
            .fold((0.0, 0.0), |a, p| (a.0 + p.0 * p.0, a.1 + p.0 * p.1));
        let den = n * sxx - sx * sx;
        if den.abs() < 1e-12 {
            return Err("MCA: calibration channels are identical".into());
        }
        let slope = (n * sxy - sx * sy) / den;
        if slope <= 0.0 {
            return Err("MCA: calibration is not increasing".into());
        }
        vec![(sy - slope * sx) / n, slope]
    } else {
        Vec::new()
    };
    Ok(Spectrum {
        name: name.to_string(),
        counts,
        x_unit: if calibration.is_empty() {
            "channel".into()
        } else if label.is_empty() {
            "keV".into()
        } else {
            label
        },
        calibration,
        live_time_s: live,
        meta: meta.into_iter().collect(),
    })
}

// ------------------------------------------------------------------ CSV

/// CSV spectrum: one column = counts per channel; ≥ 2 columns = x (channel or calibrated, must
/// be evenly spaced) + counts (column named counts/count/n/cnt/y, else the last one).
pub fn csv_spectrum(text: &str, name: &str) -> Result<Spectrum, String> {
    let t = csv_table(text, name)?;
    if t.rows.len() < 10 {
        return Err("CSV: fewer than 10 rows".into());
    }
    let ncol = t.columns.len();
    let cidx = if ncol == 1 {
        0
    } else {
        t.columns
            .iter()
            .position(|c| ["counts", "count", "n", "cnt", "y"].contains(&c.to_lowercase().as_str()))
            .unwrap_or(ncol - 1)
    };
    let counts = t.column(&t.columns[cidx]).unwrap();
    if counts.iter().any(|c| !c.is_finite() || *c < 0.0) {
        return Err("CSV: counts must be finite and non-negative".into());
    }
    let (mut calibration, mut x_unit) = (Vec::new(), "channel".to_string());
    if ncol >= 2 {
        let xi = if cidx == 0 { 1 } else { 0 };
        let x = t.column(&t.columns[xi]).unwrap();
        if x.iter().any(|v| !v.is_finite()) {
            return Err("CSV: x column has non-numeric cells".into());
        }
        let n = x.len();
        let dx = (x[n - 1] - x[0]) / (n - 1) as f64;
        if dx <= 0.0 {
            return Err("CSV: x column is not increasing".into());
        }
        if x.iter()
            .enumerate()
            .any(|(i, v)| (v - (x[0] + dx * i as f64)).abs() > 1e-3 * dx.abs().max(1e-12))
        {
            return Err("CSV: x column is not evenly spaced (rebin first)".into());
        }
        let is_channel = t.units[xi].is_empty()
            && ["channel", "ch", "bin"].contains(&t.columns[xi].to_lowercase().as_str());
        if is_channel {
            // channel numbers: keep 0-based indices, shift only if the file starts elsewhere
            if (dx - 1.0).abs() > 1e-9 {
                return Err("CSV: channel column must step by 1".into());
            }
        } else {
            calibration = vec![x[0], dx];
            x_unit = if t.units[xi].is_empty() {
                t.columns[xi].clone()
            } else {
                t.units[xi].clone()
            };
        }
    }
    Ok(Spectrum {
        name: name.to_string(),
        counts,
        calibration,
        x_unit,
        live_time_s: None,
        meta: BTreeMap::new(),
    })
}

// ------------------------------------------------------------------ dispatch

/// Imports a user file given as text (the UI uploads text). Format by extension:
/// `.csv/.tsv/.txt/.dat`, `.json` (NPES v2, first spectrum), `.mca`, `.n42/.xml` (ANSI N42.42).
/// For binary ORTEC `.chn`, use [`import_user_bytes`].
pub fn import_user_spectrum(text: &str, file_name: &str) -> Result<UserSpectrum, String> {
    let base = Path::new(file_name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .ok_or("file name missing")?;
    let stem = Path::new(&base)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = Path::new(&base)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (spectrum, format) = match ext.as_str() {
        "mca" => (parse_mca(text, &stem)?, "mca"),
        "json" => {
            let s = npes_json(text, &stem)?
                .into_iter()
                .find_map(|m| match m {
                    Measurement::Spectrum(s) => Some(s),
                    _ => None,
                })
                .ok_or("NPES: no energy spectrum")?;
            (s, "npes")
        }
        "n42" | "xml" => {
            let ds = crate::import::parse_n42_spectrum(text, &stem)?;
            let Measurement::Spectrum(s) = ds.measurement else {
                return Err("N42: no energy spectrum".into());
            };
            (s, "n42")
        }
        "chn" => {
            return Err(
                "ORTEC .chn is a binary format: upload via base64 (`content_base64`) or `import_user_bytes`"
                    .into(),
            )
        }
        "csv" | "tsv" | "txt" | "dat" => (csv_spectrum(text, &stem)?, "csv"),
        other => {
            return Err(format!(
                "unsupported file type '.{other}' — Desteklenmeyen dosya türü. Desteklenenler: \
                 .csv/.tsv/.txt/.dat (spektrum CSV), .json (NPESv2), .mca (Amptek PMCA), \
                 .chn (ORTEC), .n42/.xml (ANSI N42.42)"
            ))
        }
    };
    let sha256: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(UserSpectrum {
        synthetic: looks_synthetic(text),
        spectrum,
        format,
        file_name: base,
        sha256,
    })
}

/// Imports a user spectrum from raw bytes (supports binary ORTEC `.chn` as well as UTF-8
/// `.csv/.tsv/.txt/.dat`, `.json`, `.mca`, `.n42/.xml`).
pub fn import_user_bytes(bytes: &[u8], file_name: &str) -> Result<UserSpectrum, String> {
    if bytes.is_empty() {
        return Err("empty file".into());
    }
    let base = Path::new(file_name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .ok_or("file name missing")?;
    let stem = Path::new(&base)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = Path::new(&base)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "chn" {
        let spectrum = crate::import::parse_ortec_chn(bytes, &stem)?;
        let sha256: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        return Ok(UserSpectrum {
            spectrum,
            format: "chn",
            file_name: base,
            sha256,
            synthetic: false,
        });
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|e| format!("'{base}': file is not valid UTF-8 ({e})"))?;
    import_user_spectrum(text, file_name)
}

/// Gate for a user import: setup form complete + spectrum usable.
pub fn gate(us: &UserSpectrum, setup: &UserSetup) -> UserGate {
    let mut reasons = setup.missing();
    if us.spectrum.counts.len() < 10 {
        reasons.push("spectrum has fewer than 10 channels".into());
    }
    if us.spectrum.total() <= 0.0 {
        reasons.push("spectrum has no counts".into());
    }
    UserGate {
        open: reasons.is_empty(),
        reasons,
    }
}

/// Dataset record for the report header (qualitative, own, never a fit input).
fn as_dataset(us: &UserSpectrum, setup: &UserSetup) -> Dataset {
    let field = |v: String| SetupField {
        value: v,
        source: "user setup form".into(),
        hint: false,
    };
    let mut s = BTreeMap::new();
    s.insert("crystal".to_string(), field(setup.crystal.clone()));
    s.insert("sensor".to_string(), field(setup.sensor.clone()));
    s.insert(
        "bias".to_string(),
        field(format!("{} V", setup.bias_v.unwrap_or(f64::NAN))),
    );
    s.insert(
        "temperature".to_string(),
        field(format!("{} °C", setup.temperature_c.unwrap_or(f64::NAN))),
    );
    if !setup.electronics.trim().is_empty() {
        s.insert("electronics".to_string(), field(setup.electronics.clone()));
    }
    Dataset {
        schema: DATASET_SCHEMA.into(),
        id: "user_import".into(),
        number: 0,
        title: format!(
            "{}User measurement '{}'",
            if us.synthetic {
                "[NOT A MEASUREMENT] "
            } else {
                ""
            },
            us.file_name
        ),
        authors: vec![],
        year: None,
        doi: None,
        url: "local-file".into(),
        role: Role::Qualitative,
        origin: Origin::Own,
        license: License {
            id: OWN_UNPUBLISHED.into(),
            verified: false,
            source: String::new(),
        },
        record_verified: false,
        verified_on: None,
        calibrates: vec![],
        files: vec![],
        setup: s,
        notes: vec![],
    }
}

/// Optional dataset split-separation configuration for [`compare_user_with_split`].
#[derive(Debug, Clone)]
pub struct UserSplitOptions<'a> {
    /// Workspace root where `calibration/results/dataset_split_ledger.jsonl` is stored.
    pub ledger_root: &'a Path,
    pub role: DatasetSplit,
    pub study_id: Option<&'a str>,
    pub calibration_sha256s: Option<&'a [String]>,
}

/// Optional simulation-run and measurement provenance forwarded into the single
/// `comparison_report.{json,html}` written by [`compare_user_with_provenance`].
#[derive(Debug, Clone, Default)]
pub struct UserRunProvenance {
    pub measurement_size_bytes: Option<u64>,
    pub extra_files: Vec<ReportFileEntry>,
    pub run_version: Option<String>,
    pub project_name: Option<String>,
    pub simulation_seed: Option<u64>,
}

/// Optional split-audit and provenance context for [`compare_user_with_provenance`].
#[derive(Debug, Clone, Default)]
pub struct UserCompareExtras<'a> {
    pub split: Option<&'a UserSplitOptions<'a>>,
    pub provenance: Option<&'a UserRunProvenance>,
}

/// Result of [`compare_user`] / [`compare_user_with_split`].
#[derive(Debug, Clone, Serialize)]
pub struct UserReport {
    pub gate: UserGate,
    pub synthetic: bool,
    pub label: Option<&'static str>,
    pub comparison: Option<Comparison>,
    pub report_dir: Option<String>,
    pub dataset_sha256: String,
    pub dataset_role: Option<DatasetSplit>,
    pub dataset_role_label: Option<&'static str>,
    pub independent_validation: bool,
    pub validation_label: Option<&'static str>,
    pub leakage_detected: bool,
    pub warnings: Vec<String>,
    pub split_audit: Option<SplitAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison_report: Option<ComparisonReport>,
}

impl UserReport {
    /// Builds a [`UserReport`] from its components and an optional [`SplitAudit`].
    pub fn build(
        us: &UserSpectrum,
        gate: UserGate,
        comparison: Option<Comparison>,
        report_dir: Option<String>,
        split_audit: Option<SplitAudit>,
    ) -> Self {
        let label = us.synthetic.then_some(NOT_A_MEASUREMENT);
        let (
            dataset_role,
            dataset_role_label,
            independent_validation,
            validation_label,
            leakage_detected,
            mut warnings,
        ) = match &split_audit {
            Some(a) => (
                Some(a.role),
                Some(a.role_label),
                a.independent_validation,
                a.validation_label,
                a.leakage_detected,
                a.warnings.clone(),
            ),
            None => (None, None, false, None, false, Vec::new()),
        };
        if let Some(ref c) = comparison {
            for w in &c.warnings {
                if !warnings.iter().any(|existing| existing == w) {
                    warnings.push(w.clone());
                }
            }
        }
        UserReport {
            gate,
            synthetic: us.synthetic,
            label,
            comparison,
            report_dir,
            dataset_sha256: us.sha256.clone(),
            dataset_role,
            dataset_role_label,
            independent_validation,
            validation_label,
            leakage_detected,
            warnings,
            split_audit,
            comparison_report: None,
        }
    }
}

/// Gate → comparison → report files in `out_dir` (report.md carries the setup table and, for
/// synthetic files, the "ölçüm değil" banner; `user_import.json` records setup + file checksum).
/// Closed gate: nothing is written and `comparison` is `None`.
pub fn compare_user(
    us: &UserSpectrum,
    setup: &UserSetup,
    sim_values: &[f64],
    run_id: &str,
    out_dir: &Path,
    opts: &CompareOptions,
) -> Result<UserReport, String> {
    compare_user_with_split(us, setup, sim_values, run_id, out_dir, opts, None)
}

/// Same as [`compare_user`], with optional calibration ("ayar") vs validation ("sınama")
/// SHA-256 split separation and ledger recording.
pub fn compare_user_with_split(
    us: &UserSpectrum,
    setup: &UserSetup,
    sim_values: &[f64],
    run_id: &str,
    out_dir: &Path,
    opts: &CompareOptions,
    split_opts: Option<&UserSplitOptions<'_>>,
) -> Result<UserReport, String> {
    compare_user_with_provenance(
        us,
        setup,
        sim_values,
        run_id,
        out_dir,
        opts,
        &UserCompareExtras {
            split: split_opts,
            provenance: None,
        },
    )
}

const USER_REPORT_FILES: &[&str] = &[
    "comparison.json",
    "overlay.csv",
    "overlay.svg",
    "residuals.svg",
    "report.md",
    "comparison_report.json",
    "comparison_report.html",
    "user_import.json",
];

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

fn rename_path(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// Temporary staging directory inside `out_dir`. All report files are written here first so
/// `"bağımsız sınama"`-labelled outputs never become visible in `out_dir` until the split-ledger
/// transaction commits. Publishing uses a two-phase backup/install with rollback so a mid-publish
/// rename error never leaves mixed old/new files in `out_dir`; if rollback itself fails, the
/// staging and `.backup` directories are preserved on disk for manual recovery. Dropping the guard
/// otherwise cleans up the staging directory and, if `out_dir` did not exist before this call and
/// was not published, removes the empty `out_dir`.
struct StagingDir {
    _out_dir_lock: OutDirLock,
    out_dir: PathBuf,
    staging_dir: PathBuf,
    created_out_dir: bool,
    published: bool,
    preserve_staging: bool,
}

/// In-process exclusive lock per output directory. Serializes whole staging+publish cycles on the
/// same `out_dir` so concurrent calls can never move each other's files into `.backup` or leave a
/// mix of two runs. Cross-process writers to one `out_dir` are not coordinated.
static OUT_DIR_LOCKS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
static OUT_DIR_CV: Condvar = Condvar::new();

struct OutDirLock(PathBuf);

/// Normalizes an output directory path into a canonical lock key so aliases of the same directory
/// (symlinks, `.`/`..`, `\\?\` verbatim prefixes, or different casing on Windows) share one lock
/// both before and after `out_dir` is created on disk.
fn out_dir_lock_key(out_dir: &Path) -> PathBuf {
    let abs = std::path::absolute(out_dir).unwrap_or_else(|_| out_dir.to_path_buf());
    let resolved = resolve_with_nearest_canonical_ancestor(&abs);
    normalize_lock_key_case(resolved)
}

fn resolve_with_nearest_canonical_ancestor(path: &Path) -> PathBuf {
    use std::path::Component;

    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        if let Ok(mut canon) = std::fs::canonicalize(ancestor) {
            if let Ok(rest) = path.strip_prefix(ancestor) {
                let mut tail: Vec<Component<'_>> = Vec::new();
                for comp in rest.components() {
                    match comp {
                        Component::CurDir => {}
                        Component::ParentDir => {
                            if matches!(tail.last(), Some(Component::Normal(_))) {
                                tail.pop();
                            } else {
                                tail.push(comp);
                            }
                        }
                        other => tail.push(other),
                    }
                }
                for comp in tail {
                    canon.push(comp.as_os_str());
                }
            }
            return canon;
        }
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn normalize_lock_key_case(path: PathBuf) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    if let Some(s) = path.to_str() {
        return PathBuf::from(s.to_lowercase());
    }
    let mut wide = Vec::new();
    for decoded in char::decode_utf16(path.as_os_str().encode_wide()) {
        match decoded {
            Ok(ch) => {
                let mut buf = [0u16; 2];
                for lower in ch.to_lowercase() {
                    wide.extend_from_slice(lower.encode_utf16(&mut buf));
                }
            }
            Err(unpaired) => wide.push(unpaired.unpaired_surrogate()),
        }
    }
    PathBuf::from(std::ffi::OsString::from_wide(&wide))
}

#[cfg(not(windows))]
fn normalize_lock_key_case(path: PathBuf) -> PathBuf {
    path
}

impl OutDirLock {
    fn acquire(out_dir: &Path) -> Self {
        let key = out_dir_lock_key(out_dir);
        let mut held = OUT_DIR_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        while held.contains(&key) {
            held = OUT_DIR_CV.wait(held).unwrap_or_else(|e| e.into_inner());
        }
        held.insert(key.clone());
        Self(key)
    }
}

impl Drop for OutDirLock {
    fn drop(&mut self) {
        OUT_DIR_LOCKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
        OUT_DIR_CV.notify_all();
    }
}

impl StagingDir {
    fn create(out_dir: &Path) -> Result<Self, String> {
        let out_dir_lock = OutDirLock::acquire(out_dir);
        let created_out_dir = !out_dir.exists();
        std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
        let pid = std::process::id();
        let mut attempt = 0u32;
        loop {
            let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
            let staging_dir = out_dir.join(format!(".staging-{pid}-{seq}"));
            match std::fs::create_dir(&staging_dir) {
                Ok(()) => {
                    return Ok(Self {
                        _out_dir_lock: out_dir_lock,
                        out_dir: out_dir.to_path_buf(),
                        staging_dir,
                        created_out_dir,
                        published: false,
                        preserve_staging: false,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 63 => {
                    attempt += 1;
                }
                Err(e) => {
                    if created_out_dir {
                        let _ = std::fs::remove_dir(out_dir);
                    }
                    return Err(format!("{}: {e}", staging_dir.display()));
                }
            }
        }
    }

    fn path(&self) -> &Path {
        &self.staging_dir
    }

    fn verify_ready_to_publish(&self) -> Result<(), String> {
        for name in USER_REPORT_FILES {
            let src = self.staging_dir.join(name);
            if !src.is_file() {
                return Err(format!(
                    "staged report file missing before publish: '{}'",
                    src.display()
                ));
            }
            let dest = self.out_dir.join(name);
            if dest.is_dir() {
                return Err(format!(
                    "cannot write report file '{}': destination is a directory",
                    dest.display()
                ));
            }
            #[cfg(windows)]
            if std::fs::symlink_metadata(&dest).is_ok_and(|md| md.permissions().readonly()) {
                return Err(format!(
                    "cannot overwrite read-only report file '{}'",
                    dest.display()
                ));
            }
        }
        Ok(())
    }

    fn rollback_publish<R>(
        &mut self,
        backup_dir: &Path,
        backed_up: &[&str],
        installed: &[&str],
        rename_fn: &mut R,
        publish_err: String,
    ) -> String
    where
        R: FnMut(&Path, &Path) -> std::io::Result<()>,
    {
        let mut rollback_errors = Vec::new();
        for &name in installed.iter().rev() {
            let dest = self.out_dir.join(name);
            let src = self.staging_dir.join(name);
            if let Err(e) = rename_fn(&dest, &src) {
                rollback_errors.push(format!(
                    "cannot move newly published '{}' back to '{}': {e}",
                    dest.display(),
                    src.display()
                ));
            }
        }
        for &name in backed_up.iter().rev() {
            let backup_path = backup_dir.join(name);
            let dest = self.out_dir.join(name);
            if let Err(e) = rename_fn(&backup_path, &dest) {
                rollback_errors.push(format!(
                    "cannot restore previous report '{}' -> '{}': {e}",
                    backup_path.display(),
                    dest.display()
                ));
            }
        }
        if rollback_errors.is_empty() {
            format!(
                "{publish_err}; rolled back all changes so '{}' remains in its prior state",
                self.out_dir.display()
            )
        } else {
            self.preserve_staging = true;
            format!(
                "{publish_err}; rollback also failed ({}); staged and backup files preserved in '{}' for manual recovery",
                rollback_errors.join("; "),
                self.staging_dir.display()
            )
        }
    }

    fn publish_with<R>(mut self, mut rename_fn: R) -> Result<(), String>
    where
        R: FnMut(&Path, &Path) -> std::io::Result<()>,
    {
        let backup_dir = self.staging_dir.join(".backup");
        std::fs::create_dir(&backup_dir).map_err(|e| {
            format!(
                "cannot create publish backup directory '{}': {e}",
                backup_dir.display()
            )
        })?;

        let mut backed_up: Vec<&str> = Vec::with_capacity(USER_REPORT_FILES.len());

        // Phase 1: move any existing report artifacts out of out_dir into staging/.backup so
        // they can be restored verbatim if a later rename fails.
        for &name in USER_REPORT_FILES {
            let dest = self.out_dir.join(name);
            let backup_path = backup_dir.join(name);
            match std::fs::symlink_metadata(&dest) {
                Ok(_) => {
                    if let Err(e) = rename_fn(&dest, &backup_path) {
                        let msg = format!(
                            "cannot back up existing report '{}' -> '{}': {e}",
                            dest.display(),
                            backup_path.display()
                        );
                        return Err(self.rollback_publish(
                            &backup_dir,
                            &backed_up,
                            &[],
                            &mut rename_fn,
                            msg,
                        ));
                    }
                    backed_up.push(name);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    let msg = format!("cannot inspect destination '{}': {e}", dest.display());
                    return Err(self.rollback_publish(
                        &backup_dir,
                        &backed_up,
                        &[],
                        &mut rename_fn,
                        msg,
                    ));
                }
            }
        }

        // Phase 2: move every newly staged artifact into out_dir. Any failure rolls back both
        // newly installed files and backed-up prior files.
        let mut installed: Vec<&str> = Vec::with_capacity(USER_REPORT_FILES.len());
        for &name in USER_REPORT_FILES {
            let src = self.staging_dir.join(name);
            let dest = self.out_dir.join(name);
            if let Err(e) = rename_fn(&src, &dest) {
                let msg = format!(
                    "cannot publish staged report '{}' -> '{}': {e}",
                    src.display(),
                    dest.display()
                );
                return Err(self.rollback_publish(
                    &backup_dir,
                    &backed_up,
                    &installed,
                    &mut rename_fn,
                    msg,
                ));
            }
            installed.push(name);
        }

        self.published = true;
        let _ = std::fs::remove_dir_all(&self.staging_dir);
        Ok(())
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        if !self.preserve_staging {
            let _ = std::fs::remove_dir_all(&self.staging_dir);
        }
        if self.created_out_dir && !self.published && !self.preserve_staging {
            let _ = std::fs::remove_dir(&self.out_dir);
        }
    }
}

/// Single writer for user comparison artifacts (`report.md`, `comparison.json`, `overlay.*`,
/// `user_import.json`, `comparison_report.json`, `comparison_report.html`).
///
/// Closed gate: nothing is written to `out_dir` and `comparison` / `comparison_report` stay `None`.
/// Artifacts are staged in a temporary subdirectory of `out_dir` and published via a two-phase
/// backup/rename with rollback only after the split-ledger transaction commits, so a failed
/// `tx.commit()` never leaves `"bağımsız sınama"`-labelled outputs visible on disk without a
/// persisted ledger record and a mid-publish rename error never leaves mixed old/new artifacts.
pub fn compare_user_with_provenance(
    us: &UserSpectrum,
    setup: &UserSetup,
    sim_values: &[f64],
    run_id: &str,
    out_dir: &Path,
    opts: &CompareOptions,
    extras: &UserCompareExtras<'_>,
) -> Result<UserReport, String> {
    compare_user_with_provenance_inner(
        us,
        setup,
        sim_values,
        run_id,
        out_dir,
        opts,
        extras,
        SplitLedgerTx::commit_revocable,
        rename_path,
    )
}

#[allow(clippy::too_many_arguments)]
fn compare_user_with_provenance_inner<F, R>(
    us: &UserSpectrum,
    setup: &UserSetup,
    sim_values: &[f64],
    run_id: &str,
    out_dir: &Path,
    opts: &CompareOptions,
    extras: &UserCompareExtras<'_>,
    commit_tx: F,
    rename_fn: R,
) -> Result<UserReport, String>
where
    F: FnOnce(SplitLedgerTx) -> Result<(SplitAudit, SplitLedgerCommit), String>,
    R: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    let split_opts = extras.split;
    let prov = extras.provenance;
    if let Some(so) = split_opts {
        let _ = normalize_study_id(so.study_id)?;
        if let Some(list) = so.calibration_sha256s {
            let _ = normalize_sha256_list(list)?;
        }
    }
    let g = gate(us, setup);
    let label = us.synthetic.then_some(NOT_A_MEASUREMENT);
    if !g.open {
        let audit = match split_opts {
            Some(so) => Some(audit_split_readonly(
                so.ledger_root,
                &SplitCheckRequest {
                    sha256: &us.sha256,
                    role: so.role,
                    file_name: &us.file_name,
                    study_id: so.study_id,
                    endpoint: "/api/user-compare",
                    synthetic: us.synthetic,
                    calibration_sha256s: so.calibration_sha256s,
                },
            )?),
            None => None,
        };
        return Ok(UserReport::build(us, g, None, None, audit));
    }
    let c = compare(&us.spectrum, sim_values, opts)?;
    let split_tx = match split_opts {
        Some(so) => Some(begin_split_audit(
            so.ledger_root,
            &SplitCheckRequest {
                sha256: &us.sha256,
                role: so.role,
                file_name: &us.file_name,
                study_id: so.study_id,
                endpoint: "/api/user-compare",
                synthetic: us.synthetic,
                calibration_sha256s: so.calibration_sha256s,
            },
        )?),
        None => None,
    };
    let audit = split_tx.as_ref().map(|tx| tx.audit().clone());
    let ds = as_dataset(us, setup);
    let staging = StagingDir::create(out_dir)?;
    write_report(
        staging.path(),
        &c,
        &ReportContext {
            dataset: &ds,
            measurement: &us.file_name,
            run_id,
        },
    )?;
    let md_path = staging.path().join("report.md");
    let body = std::fs::read_to_string(&md_path).map_err(|e| e.to_string())?;
    let mut head = String::new();
    if let Some(l) = label {
        head.push_str(&format!("> **{l}**\n\n"));
    }
    if let Some(a) = &audit {
        for w in &a.warnings {
            head.push_str(&format!("> **{w}**\n\n"));
        }
        if let Some(vl) = a.validation_label {
            head.push_str(&format!("> **Doğrulama etiketi: {vl}**\n\n"));
        }
    }
    let split_rows = match &audit {
        Some(a) => format!(
            "| dataset_role | {} ({}) |\n| independent_validation | {} |\n",
            a.role_label,
            a.role.label_en(),
            if a.independent_validation {
                "yes"
            } else {
                "no"
            }
        ),
        None => String::new(),
    };
    head.push_str(&format!(
        "## Setup (user form)\n\n| field | value |\n|---|---|\n| crystal | {} |\n| sensor | {} |\n| bias | {} V |\n| temperature | {} °C |\n| electronics | {} |\n| file | `{}` ({}, sha256 `{}`) |\n{split_rows}\n",
        setup.crystal,
        setup.sensor,
        setup.bias_v.unwrap_or(f64::NAN),
        setup.temperature_c.unwrap_or(f64::NAN),
        if setup.electronics.trim().is_empty() { "not stated" } else { &setup.electronics },
        us.file_name,
        us.format,
        us.sha256
    ));
    std::fs::write(&md_path, head + &body).map_err(|e| e.to_string())?;
    let mut report = UserReport::build(
        us,
        g.clone(),
        Some(c.clone()),
        Some(out_dir.display().to_string()),
        audit.clone(),
    );
    let mut files = vec![ReportFileEntry {
        role: "measurement".to_string(),
        name: us.file_name.clone(),
        format: us.format.to_string(),
        sha256: us.sha256.clone(),
        size_bytes: prov.and_then(|p| p.measurement_size_bytes),
    }];
    if let Some(p) = prov {
        files.extend(p.extra_files.iter().cloned());
    }
    let mut cmp_report = build_comparison_report(ComparisonReportBuild {
        title: format!("Measurement vs simulation: {}", us.file_name),
        run_version: prov.and_then(|p| p.run_version.clone()),
        files,
        run_id: Some(run_id.to_string()),
        project_name: prov.and_then(|p| p.project_name.clone()),
        simulation_seed: prov.and_then(|p| p.simulation_seed),
        study_id: split_opts.and_then(|so| so.study_id.map(str::to_string)),
        setup: Some(setup),
        compare_options: opts,
        extra_inputs: BTreeMap::new(),
        synthetic: us.synthetic,
        gate: Some(&g),
        split_audit: audit.as_ref(),
        comparison: Some(&c),
        extra_warnings: Vec::new(),
        notes: None,
    });
    write_comparison_reports_stamped(staging.path(), &mut cmp_report)?;
    report.comparison_report = Some(cmp_report);
    let rec = serde_json::json!({
        "file": us.file_name,
        "format": us.format,
        "sha256": us.sha256,
        "synthetic": us.synthetic,
        "label": label,
        "setup": setup,
        "run_id": run_id,
        "dataset_role": report.dataset_role,
        "dataset_role_label": report.dataset_role_label,
        "independent_validation": report.independent_validation,
        "validation_label": report.validation_label,
        "leakage_detected": report.leakage_detected,
        "warnings": report.warnings,
        "split_audit": report.split_audit,
    });
    std::fs::write(
        staging.path().join("user_import.json"),
        serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())? + "\n",
    )
    .map_err(|e| e.to_string())?;
    staging.verify_ready_to_publish()?;
    // The ledger append stays revocable (and the ledger lock held) until publish succeeds, so a
    // publish failure never leaves a ledger record without matching files on disk.
    let ledger_commit = match split_tx {
        Some(tx) => Some(commit_tx(tx)?.1),
        None => None,
    };
    if let Err(publish_err) = staging.publish_with(rename_fn) {
        return Err(match ledger_commit {
            Some(c) => match c.rollback() {
                Ok(()) => format!("{publish_err}; split-ledger entry rolled back"),
                Err(e) => format!(
                    "{publish_err}; split-ledger entry could NOT be rolled back ({e}); \
                     the ledger may contain a run with no published report"
                ),
            },
            None => publish_err,
        });
    }
    drop(ledger_commit);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(name: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/user_measurement")
                .join(name),
        )
        .unwrap()
    }

    fn setup() -> UserSetup {
        UserSetup {
            crystal: "LYSO 3x3x20 mm".into(),
            sensor: "SiPM 6 mm".into(),
            bias_v: Some(29.5),
            temperature_c: Some(21.0),
            electronics: String::new(),
        }
    }

    /// Deterministic simulated pulse heights [mV]: photopeak 100 mV (7.5 %) + continuum.
    fn sim_events() -> Vec<f64> {
        let mut seed = 99u64;
        let mut u = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut v = Vec::new();
        for _ in 0..60_000 {
            if u() < 0.35 {
                let g: f64 = (0..12).map(|_| u()).sum::<f64>() - 6.0;
                v.push(100.0 + 3.18 * g);
            } else {
                v.push(72.0 * u());
            }
        }
        v
    }

    #[test]
    fn mca_and_csv_examples_agree_and_are_labelled_synthetic() {
        let m =
            import_user_spectrum(&example("synthetic_cs137.mca"), "synthetic_cs137.mca").unwrap();
        let c =
            import_user_spectrum(&example("synthetic_cs137.csv"), "synthetic_cs137.csv").unwrap();
        assert!(m.synthetic && c.synthetic);
        assert_eq!(m.format, "mca");
        assert_eq!(m.spectrum.counts, c.spectrum.counts);
        assert_eq!(m.spectrum.x_unit, "keV");
        assert!((m.spectrum.x(100) - 300.0).abs() < 1e-9);
        assert!((c.spectrum.x(100) - 300.0).abs() < 1e-9);
        assert_eq!(m.spectrum.live_time_s, Some(600.0));
    }

    #[test]
    fn closed_gate_lists_every_missing_field_and_writes_nothing() {
        let us = import_user_spectrum(&example("synthetic_cs137.csv"), "s.csv").unwrap();
        let mut bad = UserSetup::default();
        let g = gate(&us, &bad);
        assert!(!g.open);
        for k in ["crystal", "sensor", "bias_v", "temperature_c"] {
            assert!(
                g.reasons.iter().any(|r| r.contains(k)),
                "{k}: {:?}",
                g.reasons
            );
        }
        bad.bias_v = Some(-3.0);
        assert!(gate(&us, &bad)
            .reasons
            .iter()
            .any(|r| r.contains("positive")));
        let dir = std::env::temp_dir().join(format!("df-user-closed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = compare_user(&us, &bad, &[1.0; 10], "r", &dir, &CompareOptions::default()).unwrap();
        assert!(r.comparison.is_none() && r.report_dir.is_none());
        assert!(!dir.exists());
    }

    #[test]
    fn synthetic_example_produces_a_labelled_report() {
        let us =
            import_user_spectrum(&example("synthetic_cs137.mca"), "synthetic_cs137.mca").unwrap();
        let dir = std::env::temp_dir().join(format!("df-user-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = compare_user(
            &us,
            &setup(),
            &sim_events(),
            "synthetic-run",
            &dir,
            &CompareOptions::default(),
        )
        .unwrap();
        assert!(r.gate.open, "{:?}", r.gate);
        assert_eq!(r.label, Some(NOT_A_MEASUREMENT));
        let c = r.comparison.unwrap();
        assert!(c.measured_peak.is_some() && c.chi2_ndf.is_finite());
        let md = std::fs::read_to_string(dir.join("report.md")).unwrap();
        assert!(md.starts_with("> **ÖLÇÜM DEĞİL"), "{}", &md[..80]);
        assert!(md.contains("LYSO 3x3x20 mm") && md.contains("Qualitative comparison only"));
        let rec = std::fs::read_to_string(dir.join("user_import.json")).unwrap();
        assert!(rec.contains("\"synthetic\": true"));
        assert!(dir.join("overlay.svg").is_file());
        assert!(dir.join("comparison_report.json").is_file());
        assert!(dir.join("comparison_report.html").is_file());
        let html = std::fs::read_to_string(dir.join("comparison_report.html")).unwrap();
        assert!(html.contains(&us.sha256));
        assert!(html.contains("LYSO 3x3x20 mm"));
        assert!(html.contains(NOT_A_MEASUREMENT));
        assert!(r.comparison_report.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_looking_file_gets_no_label_and_bad_files_are_errors() {
        let us = import_user_spectrum(
            "energy [keV],counts\n0,1\n1,2\n2,3\n3,4\n4,5\n5,6\n6,7\n7,8\n8,9\n9,10\n",
            "bench.csv",
        )
        .unwrap();
        assert!(!us.synthetic);
        for (t, f, why) in [
            ("a,b\n1,2\n", "x.csv", "fewer than 10"),
            ("x", "x.mca", "header"),
            (
                "<<PMCA SPECTRUM>>\n<<DATA>>\n1.5\n<<END>>",
                "x.mca",
                "not a count",
            ),
            ("", "x.exe", "unsupported"),
        ] {
            let e = import_user_spectrum(t, f).unwrap_err();
            assert!(e.contains(why), "{f}: {e}");
        }
        // uneven x axis is refused, not interpolated
        let uneven = "e,counts\n0,1\n1,1\n2,1\n3,1\n4,1\n5,1\n6,1\n7,1\n8,1\n20,1\n";
        assert!(import_user_spectrum(uneven, "u.csv")
            .unwrap_err()
            .contains("evenly"));

        // ANSI N42.42 and binary ORTEC .chn work through userdata
        let n42 = r#"<RadInstrumentData><EnergyCalibration id="e"><CoefficientValues>0 2</CoefficientValues></EnergyCalibration><Spectrum energyCalibrationReference="e"><ChannelData>1 2 3 4 5 6 7 8 9 10</ChannelData></Spectrum></RadInstrumentData>"#;
        let u_n42 = import_user_spectrum(n42, "bench.n42").unwrap();
        assert_eq!(u_n42.format, "n42");
        assert_eq!(u_n42.spectrum.counts.len(), 10);
        assert!(import_user_spectrum("raw", "bench.chn").is_err());

        let mut chn = vec![0u8; 32 + 10 * 4];
        chn[0..2].copy_from_slice(&(-1i16).to_le_bytes());
        chn[30..32].copy_from_slice(&(10u16).to_le_bytes());
        for i in 0..10u32 {
            let off = 32 + (i as usize) * 4;
            chn[off..off + 4].copy_from_slice(&(i + 1).to_le_bytes());
        }
        let u_chn = import_user_bytes(&chn, "bench.chn").unwrap();
        assert_eq!(u_chn.format, "chn");
        assert_eq!(u_chn.spectrum.counts.len(), 10);
    }

    #[test]
    fn compare_user_with_split_labels_independent_and_warns_on_sha256_reuse() {
        let root = std::env::temp_dir().join(format!("df-user-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = sim_events();

        // Build two realistic (non-synthetic) spectra with distinct contents
        let build_csv = |peak_shift: f64| -> String {
            let mut s = String::from("energy [keV],counts\n");
            for ch in 0..120 {
                let x = ch as f64 * 5.0;
                let g = 400.0 * (-0.5 * ((x - (300.0 + peak_shift)) / 18.0).powi(2)).exp();
                let bg = if x < 240.0 { 40.0 } else { 2.0 };
                s.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
            }
            s
        };
        let csv_a = build_csv(0.0);
        let csv_b = build_csv(10.0);
        let us_a = import_user_spectrum(&csv_a, "bench_ayar.csv").unwrap();
        let us_b = import_user_spectrum(&csv_b, "bench_sinama.csv").unwrap();
        assert!(!us_a.synthetic && !us_b.synthetic);
        assert_ne!(us_a.sha256, us_b.sha256);

        // 1) A used as calibration ("ayar")
        let r_cal = compare_user_with_split(
            &us_a,
            &setup(),
            &sim,
            "run-a-cal",
            &root.join("out_a_cal"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Calibration,
                study_id: Some("mw2_unit"),
                calibration_sha256s: None,
            }),
        )
        .unwrap();
        assert_eq!(r_cal.dataset_role, Some(DatasetSplit::Calibration));
        assert_eq!(r_cal.dataset_role_label, Some("ayar"));
        assert!(!r_cal.independent_validation);
        assert_eq!(r_cal.validation_label, None);
        assert!(!r_cal.leakage_detected);
        assert!(r_cal.warnings.is_empty());

        // 2) B used as validation ("sınama") -> labelled "bağımsız sınama"
        let r_val_b = compare_user_with_split(
            &us_b,
            &setup(),
            &sim,
            "run-b-val",
            &root.join("out_b_val"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Validation,
                study_id: Some("mw2_unit"),
                calibration_sha256s: None,
            }),
        )
        .unwrap();
        assert!(r_val_b.independent_validation);
        assert_eq!(
            r_val_b.validation_label,
            Some(crate::split::INDEPENDENT_VALIDATION_LABEL)
        );
        assert!(!r_val_b.leakage_detected);
        assert!(r_val_b.warnings.is_empty());
        let md_b = std::fs::read_to_string(root.join("out_b_val/report.md")).unwrap();
        assert!(md_b.contains("bağımsız sınama"));

        // 3) Same bytes as A (renamed file!) used as validation ("sınama") -> explicit warning, NO independent label
        let us_a_copy = import_user_spectrum(&csv_a, "renamed_for_test.csv").unwrap();
        assert_eq!(us_a_copy.sha256, us_a.sha256);
        let r_val_a = compare_user_with_split(
            &us_a_copy,
            &setup(),
            &sim,
            "run-a-val",
            &root.join("out_a_val"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Validation,
                study_id: Some("mw2_unit"),
                calibration_sha256s: None,
            }),
        )
        .unwrap();
        assert!(!r_val_a.independent_validation);
        assert_eq!(r_val_a.validation_label, None);
        assert!(r_val_a.leakage_detected);
        assert!(!r_val_a.warnings.is_empty());
        assert!(r_val_a.warnings[0].contains(&us_a.sha256));
        let md_a = std::fs::read_to_string(root.join("out_a_val/report.md")).unwrap();
        assert!(md_a.contains("UYARI:"));
        assert!(md_a.contains(&us_a.sha256));
        assert!(!md_a.contains("bağımsız sınama"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compare_user_with_split_defers_ledger_record_until_success() {
        let root = std::env::temp_dir().join(format!("df-user-defer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let sim = sim_events();

        let mut csv = String::from("energy [keV],counts\n");
        for ch in 0..120 {
            let x = ch as f64 * 5.0;
            let g = 400.0 * (-0.5 * ((x - 300.0) / 18.0).powi(2)).exp();
            let bg = if x < 240.0 { 40.0 } else { 2.0 };
            csv.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
        }
        let us = import_user_spectrum(&csv, "bench_defer.csv").unwrap();
        let ledger_path = root.join(crate::split::SPLIT_LEDGER);

        // 1. Failing compare() (too few simulation events) must not write to the split ledger
        let err_cmp = compare_user_with_split(
            &us,
            &setup(),
            &[10.0, 20.0],
            "run-fail-cmp",
            &root.join("out_fail_cmp"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Calibration,
                study_id: Some("defer_study"),
                calibration_sha256s: None,
            }),
        );
        assert!(err_cmp.is_err());
        assert!(
            !ledger_path.exists(),
            "failed compare must not write to split ledger"
        );

        // 2. Failing report write (out_dir is an existing regular file) must not write to the split ledger
        let blocked_out = root.join("blocked_out_file");
        std::fs::write(&blocked_out, b"not a directory").unwrap();
        let err_write = compare_user_with_split(
            &us,
            &setup(),
            &sim,
            "run-fail-write",
            &blocked_out,
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Calibration,
                study_id: Some("defer_study"),
                calibration_sha256s: None,
            }),
        );
        assert!(err_write.is_err());
        assert!(
            !ledger_path.exists(),
            "failed report write must not poison the split ledger"
        );

        // 3. Subsequent successful validation of the same file still earns "bağımsız sınama"
        let ok_val = compare_user_with_split(
            &us,
            &setup(),
            &sim,
            "run-ok-val",
            &root.join("out_ok_val"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Validation,
                study_id: Some("defer_study"),
                calibration_sha256s: None,
            }),
        )
        .unwrap();
        assert!(ok_val.independent_validation);
        assert_eq!(
            ok_val.validation_label,
            Some(crate::split::INDEPENDENT_VALIDATION_LABEL)
        );
        assert!(!ok_val.leakage_detected);
        assert!(ledger_path.is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compare_user_with_split_catches_cross_study_calibration_and_corrupt_ledger() {
        let root = std::env::temp_dir().join(format!("df-user-cross-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = sim_events();

        let build_csv = |peak_shift: f64| -> String {
            let mut s = String::from("energy [keV],counts\n");
            for ch in 0..120 {
                let x = ch as f64 * 5.0;
                let g = 400.0 * (-0.5 * ((x - (300.0 + peak_shift)) / 18.0).powi(2)).exp();
                let bg = if x < 240.0 { 40.0 } else { 2.0 };
                s.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
            }
            s
        };
        let us_a = import_user_spectrum(&build_csv(0.0), "a_cal.csv").unwrap();
        let us_b = import_user_spectrum(&build_csv(15.0), "b_val.csv").unwrap();

        // Calibrate with A in cal_study_1
        compare_user_with_split(
            &us_a,
            &setup(),
            &sim,
            "run-cal-1",
            &root.join("out_cal_1"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Calibration,
                study_id: Some("cal_study_1"),
                calibration_sha256s: None,
            }),
        )
        .unwrap();

        // Validate with A in val_study_2 -> must detect cross-study leakage and name cal_study_1
        let r_cross = compare_user_with_split(
            &us_a,
            &setup(),
            &sim,
            "run-val-2",
            &root.join("out_val_2"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Validation,
                study_id: Some("val_study_2"),
                calibration_sha256s: None,
            }),
        )
        .unwrap();
        assert!(r_cross.leakage_detected);
        assert!(!r_cross.independent_validation);
        assert_eq!(r_cross.validation_label, None);
        assert!(r_cross
            .warnings
            .iter()
            .any(|w| w.contains("cal_study_1") && w.contains(&us_a.sha256)));
        let md_cross = std::fs::read_to_string(root.join("out_val_2/report.md")).unwrap();
        assert!(md_cross.contains("cal_study_1"));
        assert!(!md_cross.contains("bağımsız sınama"));

        // Corrupt ledger line withholds independent validation label even for fresh file B
        let ledger_path = root.join(crate::split::SPLIT_LEDGER);
        let mut ledger_txt = std::fs::read_to_string(&ledger_path).unwrap();
        ledger_txt.push_str("{corrupt_jsonl_entry\n");
        std::fs::write(&ledger_path, ledger_txt).unwrap();

        let r_corrupt = compare_user_with_split(
            &us_b,
            &setup(),
            &sim,
            "run-val-b-corrupt",
            &root.join("out_val_b_corrupt"),
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Validation,
                study_id: Some("val_study_3"),
                calibration_sha256s: None,
            }),
        )
        .unwrap();
        assert!(!r_corrupt.independent_validation);
        assert_eq!(r_corrupt.validation_label, None);
        assert!(r_corrupt
            .warnings
            .iter()
            .any(|w| w.contains("UYARI:") && w.contains("bozuk JSONL")));
        let md_b = std::fs::read_to_string(root.join("out_val_b_corrupt/report.md")).unwrap();
        assert!(md_b.contains("UYARI:"));
        assert!(!md_b.contains("bağımsız sınama"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compare_user_with_provenance_writes_full_provenance_once_and_skips_closed_gate() {
        let root = std::env::temp_dir().join(format!("df-user-prov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let text = example("synthetic_cs137.csv");
        let us = import_user_spectrum(&text, "synthetic_cs137.csv").unwrap();
        let prov = UserRunProvenance {
            measurement_size_bytes: Some(text.len() as u64),
            extra_files: vec![
                ReportFileEntry {
                    role: "simulation_events".into(),
                    name: "runs/r_prov/events.csv".into(),
                    format: "csv".into(),
                    sha256: "a".repeat(64),
                    size_bytes: Some(9000),
                },
                ReportFileEntry {
                    role: "simulation_project".into(),
                    name: "runs/r_prov/project.dfproj.json".into(),
                    format: "json".into(),
                    sha256: "b".repeat(64),
                    size_bytes: Some(450),
                },
            ],
            run_version: Some("1.0.3".into()),
            project_name: Some("LYSO Provenance Test".into()),
            simulation_seed: Some(987654),
        };

        // 1. Closed gate: writes nothing and produces no comparison_report.
        let closed_dir = root.join("closed_out");
        let closed = compare_user_with_provenance(
            &us,
            &UserSetup::default(),
            &sim_events(),
            "r_prov",
            &closed_dir,
            &CompareOptions::default(),
            &UserCompareExtras {
                split: None,
                provenance: Some(&prov),
            },
        )
        .unwrap();
        assert!(!closed.gate.open);
        assert!(closed.comparison.is_none());
        assert!(closed.comparison_report.is_none());
        assert!(!closed_dir.exists());

        // 2. Open gate: writes full provenance (all 3 files, run_version, seed, export metadata) once.
        let open_dir = root.join("open_out");
        let open = compare_user_with_provenance(
            &us,
            &setup(),
            &sim_events(),
            "r_prov",
            &open_dir,
            &CompareOptions::default(),
            &UserCompareExtras {
                split: None,
                provenance: Some(&prov),
            },
        )
        .unwrap();
        assert!(open.gate.open);
        let mem_rep = open.comparison_report.as_ref().unwrap();
        assert_eq!(mem_rep.files.len(), 3);
        assert_eq!(mem_rep.files[0].size_bytes, Some(text.len() as u64));
        assert_eq!(mem_rep.version.run_version.as_deref(), Some("1.0.3"));
        assert_eq!(mem_rep.inputs.simulation_seed, Some(987654));
        assert!(mem_rep.exported_unix_s.is_some());
        assert!(mem_rep.exporter_version.is_some());

        let disk_json = std::fs::read_to_string(open_dir.join("comparison_report.json")).unwrap();
        let disk_rep: ComparisonReport = serde_json::from_str(&disk_json).unwrap();
        assert_eq!(disk_rep, *mem_rep);
        let disk_html = std::fs::read_to_string(open_dir.join("comparison_report.html")).unwrap();
        assert!(disk_html.contains(&"a".repeat(64)));
        assert!(disk_html.contains(&"b".repeat(64)));
        assert!(disk_html.contains("987654"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    fn clear_readonly(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(md) = std::fs::metadata(path) {
            let mut perms = md.permissions();
            perms.set_mode(0o644);
            let _ = std::fs::set_permissions(path, perms);
        }
    }

    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    fn clear_readonly(path: &Path) {
        if let Ok(md) = std::fs::metadata(path) {
            let mut perms = md.permissions();
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }

    #[test]
    fn compare_user_with_provenance_hides_labeled_report_when_commit_fails() {
        let root = std::env::temp_dir().join(format!("df-user-commit-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sim = sim_events();

        let mut csv = String::from("energy [keV],counts\n");
        for ch in 0..120 {
            let x = ch as f64 * 5.0;
            let g = 400.0 * (-0.5 * ((x - 300.0) / 18.0).powi(2)).exp();
            let bg = if x < 240.0 { 40.0 } else { 2.0 };
            csv.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
        }
        let us = import_user_spectrum(&csv, "bench_commit_fail.csv").unwrap();
        let ledger_path = root.join(crate::split::SPLIT_LEDGER);
        let split_opts = UserSplitOptions {
            ledger_root: &root,
            role: DatasetSplit::Validation,
            study_id: Some("dy1_commit_fail"),
            calibration_sha256s: None,
        };
        let extras = UserCompareExtras {
            split: Some(&split_opts),
            provenance: None,
        };

        // 1. Fresh out_dir: simulated tx.commit() failure leaves no labeled output and no ledger entry.
        let out_new = root.join("out_new_fail");
        let err_new = compare_user_with_provenance_inner(
            &us,
            &setup(),
            &sim,
            "run-commit-fail-new",
            &out_new,
            &CompareOptions::default(),
            &extras,
            |tx| {
                assert!(tx.audit().independent_validation);
                assert_eq!(
                    tx.audit().validation_label,
                    Some(crate::split::INDEPENDENT_VALIDATION_LABEL)
                );
                for name in USER_REPORT_FILES {
                    assert!(
                        !out_new.join(name).exists(),
                        "staged file '{name}' must not be visible in out_dir before tx.commit()"
                    );
                }
                drop(tx);
                Err("simulated tx.commit failure".to_string())
            },
            rename_path,
        )
        .unwrap_err();
        assert!(err_new.contains("simulated tx.commit failure"), "{err_new}");
        assert!(
            !out_new.exists(),
            "freshly created out_dir must be removed when tx.commit() fails"
        );
        assert!(
            !ledger_path.exists(),
            "failed tx.commit() must not create the split ledger"
        );

        // 2. Pre-existing out_dir: simulated tx.commit() failure preserves prior files and leaves
        //    neither labeled artifacts nor leftover staging directories behind.
        let out_existing = root.join("out_existing_fail");
        std::fs::create_dir_all(&out_existing).unwrap();
        let sentinel = out_existing.join("existing_note.txt");
        std::fs::write(&sentinel, "prior-content").unwrap();
        let err_existing = compare_user_with_provenance_inner(
            &us,
            &setup(),
            &sim,
            "run-commit-fail-existing",
            &out_existing,
            &CompareOptions::default(),
            &extras,
            |tx| {
                assert!(tx.audit().independent_validation);
                for name in USER_REPORT_FILES {
                    assert!(
                        !out_existing.join(name).exists(),
                        "'{name}' must not appear in existing out_dir before tx.commit()"
                    );
                }
                drop(tx);
                Err("simulated tx.commit failure (existing dir)".to_string())
            },
            rename_path,
        )
        .unwrap_err();
        assert!(
            err_existing.contains("simulated tx.commit failure"),
            "{err_existing}"
        );
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "prior-content");
        for name in USER_REPORT_FILES {
            assert!(
                !out_existing.join(name).exists(),
                "'{name}' must not exist after failed tx.commit()"
            );
        }
        let entries: Vec<_> = std::fs::read_dir(&out_existing)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, ["existing_note.txt"]);
        assert!(!ledger_path.exists());

        // 3. Normal commit succeeds: ledger entry is persisted AND all labeled reports appear cleanly.
        let ok_rep = compare_user_with_provenance(
            &us,
            &setup(),
            &sim,
            "run-commit-ok",
            &out_new,
            &CompareOptions::default(),
            &extras,
        )
        .unwrap();
        assert!(ok_rep.independent_validation);
        assert_eq!(
            ok_rep.validation_label,
            Some(crate::split::INDEPENDENT_VALIDATION_LABEL)
        );
        let ledger_text = std::fs::read_to_string(&ledger_path).unwrap();
        assert!(ledger_text.contains(&us.sha256));
        for name in USER_REPORT_FILES {
            assert!(
                out_new.join(name).is_file(),
                "expected published artifact '{name}'"
            );
        }
        for labeled in [
            "report.md",
            "comparison_report.json",
            "comparison_report.html",
            "user_import.json",
        ] {
            let txt = std::fs::read_to_string(out_new.join(labeled)).unwrap();
            assert!(
                txt.contains(crate::split::INDEPENDENT_VALIDATION_LABEL),
                "{labeled} must carry independent validation label after commit"
            );
        }
        let leftover_staging = std::fs::read_dir(&out_new)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(".staging-"));
        assert!(
            !leftover_staging,
            "no .staging-* directory may remain after publish"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compare_user_with_split_readonly_ledger_commit_error_leaves_no_labeled_report() {
        let root = std::env::temp_dir().join(format!("df-user-ro-ledger-{}", std::process::id()));
        let ledger_path = root.join(crate::split::SPLIT_LEDGER);
        if ledger_path.exists() {
            clear_readonly(&ledger_path);
        }
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(ledger_path.parent().unwrap()).unwrap();
        std::fs::write(&ledger_path, "").unwrap();
        let mut perms = std::fs::metadata(&ledger_path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ledger_path, perms).unwrap();

        let sim = sim_events();
        let mut csv = String::from("energy [keV],counts\n");
        for ch in 0..120 {
            let x = ch as f64 * 5.0;
            let g = 400.0 * (-0.5 * ((x - 300.0) / 18.0).powi(2)).exp();
            let bg = if x < 240.0 { 40.0 } else { 2.0 };
            csv.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
        }
        let us = import_user_spectrum(&csv, "bench_ro_commit.csv").unwrap();
        let out_dir = root.join("out_ro_val");

        let res = compare_user_with_split(
            &us,
            &setup(),
            &sim,
            "run-ro-val",
            &out_dir,
            &CompareOptions::default(),
            Some(&UserSplitOptions {
                ledger_root: &root,
                role: DatasetSplit::Validation,
                study_id: Some("dy1_ro_study"),
                calibration_sha256s: None,
            }),
        );

        let err = res.expect_err("read-only ledger must fail during tx.commit()");
        assert!(
            err.contains("Cannot open"),
            "expected commit open error, got: {err}"
        );
        assert!(
            !out_dir.exists(),
            "failed commit must not leave out_dir or labeled reports on disk"
        );
        assert!(
            std::fs::read_to_string(&ledger_path).unwrap().is_empty(),
            "read-only ledger must remain empty"
        );

        clear_readonly(&ledger_path);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn sample_real_csv(peak_shift: f64) -> String {
        let mut s = String::from("energy [keV],counts\n");
        for ch in 0..120 {
            let x = ch as f64 * 5.0;
            let g = 400.0 * (-0.5 * ((x - (300.0 + peak_shift)) / 18.0).powi(2)).exp();
            let bg = if x < 240.0 { 40.0 } else { 2.0 };
            s.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
        }
        s
    }

    fn snapshot_report_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        USER_REPORT_FILES
            .iter()
            .map(|&name| (name.to_string(), std::fs::read(dir.join(name)).unwrap()))
            .collect()
    }

    #[test]
    fn publish_failure_on_third_file_rolls_back_to_prior_run_without_mixed_files() {
        let root = std::env::temp_dir().join(format!("df-user-pub-rb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let out_dir = root.join("out_shared");
        let sim = sim_events();

        let us_old = import_user_spectrum(&sample_real_csv(0.0), "run1_old.csv").unwrap();
        let us_new = import_user_spectrum(&sample_real_csv(12.0), "run2_new.csv").unwrap();
        assert_ne!(us_old.sha256, us_new.sha256);

        // Seed out_dir with a complete prior run (run-1) and an unrelated sentinel file.
        let split_old = UserSplitOptions {
            ledger_root: &root,
            role: DatasetSplit::Calibration,
            study_id: Some("dz_dy1_rb"),
            calibration_sha256s: None,
        };
        compare_user_with_provenance(
            &us_old,
            &setup(),
            &sim,
            "run-1-old",
            &out_dir,
            &CompareOptions::default(),
            &UserCompareExtras {
                split: Some(&split_old),
                provenance: None,
            },
        )
        .unwrap();
        let sentinel = out_dir.join("existing_note.txt");
        std::fs::write(&sentinel, "keep-me").unwrap();
        let snap_old = snapshot_report_files(&out_dir);

        let split_new = UserSplitOptions {
            ledger_root: &root,
            role: DatasetSplit::Validation,
            study_id: Some("dz_dy1_rb"),
            calibration_sha256s: None,
        };
        let extras_new = UserCompareExtras {
            split: Some(&split_new),
            provenance: None,
        };

        // 1. Phase-2 failure on the 3rd file (overlay.svg): after tx.commit() and 2 new files
        //    moved into out_dir, rename fails -> rollback restores all 8 files from run-1.
        let mut install_count = 0usize;
        let err_p2 = compare_user_with_provenance_inner(
            &us_new,
            &setup(),
            &sim,
            "run-2-fail-p2",
            &out_dir,
            &CompareOptions::default(),
            &extras_new,
            SplitLedgerTx::commit_revocable,
            |from: &Path, to: &Path| {
                let is_install = to.parent() == Some(out_dir.as_path())
                    && from
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|n| n.to_string_lossy().starts_with(".staging-"));
                if is_install {
                    install_count += 1;
                    if install_count == 3 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated locked 3rd file during publish",
                        ));
                    }
                }
                std::fs::rename(from, to)
            },
        )
        .unwrap_err();
        assert!(err_p2.contains("simulated locked 3rd file"), "{err_p2}");
        assert!(err_p2.contains("rolled back"), "{err_p2}");
        assert_eq!(
            snapshot_report_files(&out_dir),
            snap_old,
            "out_dir must match prior run byte-for-byte with no mixed files"
        );
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep-me");
        let has_staging = std::fs::read_dir(&out_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(".staging-"));
        assert!(!has_staging, "clean rollback must remove .staging-*");

        // 2. Phase-1 failure on the 3rd file (backing up out_dir/overlay.svg fails) -> rollback
        //    restores the first 2 backed-up files and leaves run-1 completely intact.
        let mut backup_count = 0usize;
        let err_p1 = compare_user_with_provenance_inner(
            &us_new,
            &setup(),
            &sim,
            "run-2-fail-p1",
            &out_dir,
            &CompareOptions::default(),
            &extras_new,
            SplitLedgerTx::commit_revocable,
            |from: &Path, to: &Path| {
                let is_backup = from.parent() == Some(out_dir.as_path())
                    && to.parent().and_then(Path::file_name)
                        == Some(std::ffi::OsStr::new(".backup"));
                if is_backup {
                    backup_count += 1;
                    if backup_count == 3 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated locked 3rd file during backup",
                        ));
                    }
                }
                std::fs::rename(from, to)
            },
        )
        .unwrap_err();
        assert!(
            err_p1.contains("simulated locked 3rd file during backup"),
            "{err_p1}"
        );
        assert!(err_p1.contains("rolled back"), "{err_p1}");
        assert_eq!(snapshot_report_files(&out_dir), snap_old);
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep-me");

        // 3. Once the lock clears, retrying with the same validation dataset succeeds cleanly
        //    and still earns "bağımsız sınama".
        let ok = compare_user_with_provenance(
            &us_new,
            &setup(),
            &sim,
            "run-2-retry-ok",
            &out_dir,
            &CompareOptions::default(),
            &extras_new,
        )
        .unwrap();
        assert!(ok.independent_validation);
        assert_eq!(
            ok.validation_label,
            Some(crate::split::INDEPENDENT_VALIDATION_LABEL)
        );
        let new_md = std::fs::read_to_string(out_dir.join("report.md")).unwrap();
        assert!(new_md.contains("run-2-retry-ok"));
        assert!(new_md.contains(&us_new.sha256));
        let new_import = std::fs::read_to_string(out_dir.join("user_import.json")).unwrap();
        assert!(new_import.contains("run-2-retry-ok"));
        assert!(new_import.contains(&us_new.sha256));
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep-me");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn publish_failure_rolls_back_split_ledger_entry() {
        let root = std::env::temp_dir().join(format!("df-user-pub-ledger-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let out_dir = root.join("out");
        let sim = sim_events();
        let us = import_user_spectrum(&sample_real_csv(0.0), "ledger_rb.csv").unwrap();
        let split_opts = UserSplitOptions {
            ledger_root: &root,
            role: DatasetSplit::Validation,
            study_id: Some("gd3_ledger_rb"),
            calibration_sha256s: None,
        };
        let extras = UserCompareExtras {
            split: Some(&split_opts),
            provenance: None,
        };
        let err = compare_user_with_provenance_inner(
            &us,
            &setup(),
            &sim,
            "run-ledger-rb",
            &out_dir,
            &CompareOptions::default(),
            &extras,
            SplitLedgerTx::commit_revocable,
            |from: &Path, to: &Path| {
                if to.parent() == Some(out_dir.as_path()) {
                    return Err(std::io::Error::other("simulated publish failure"));
                }
                std::fs::rename(from, to)
            },
        )
        .unwrap_err();
        assert!(err.contains("simulated publish failure"), "{err}");
        assert!(err.contains("split-ledger entry rolled back"), "{err}");
        let ledger = root.join(crate::split::SPLIT_LEDGER);
        let text = std::fs::read_to_string(&ledger).unwrap_or_default();
        assert!(
            !text.contains(&us.sha256),
            "unpublished run must leave no ledger record: {text}"
        );
        // Subsequent successful run records exactly one entry.
        compare_user_with_provenance(
            &us,
            &setup(),
            &sim,
            "run-ledger-ok",
            &out_dir,
            &CompareOptions::default(),
            &extras,
        )
        .unwrap();
        let text = std::fs::read_to_string(&ledger).unwrap();
        assert_eq!(text.matches(&us.sha256).count(), 1, "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_publishes_to_same_out_dir_never_mix_runs() {
        let root = std::env::temp_dir().join(format!("df-user-conc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let out_dir = root.join("out");
        let sim = sim_events();
        let us = import_user_spectrum(&sample_real_csv(0.0), "conc.csv").unwrap();
        std::thread::scope(|sc| {
            for i in 0..6 {
                let (us, sim, out_dir) = (&us, &sim, &out_dir);
                sc.spawn(move || {
                    let run_id = format!("conc-run-{i}");
                    compare_user_with_provenance(
                        us,
                        &setup(),
                        sim,
                        &run_id,
                        out_dir,
                        &CompareOptions::default(),
                        &UserCompareExtras {
                            split: None,
                            provenance: None,
                        },
                    )
                    .unwrap();
                });
            }
        });
        let md = std::fs::read_to_string(out_dir.join("report.md")).unwrap();
        let imp = std::fs::read_to_string(out_dir.join("user_import.json")).unwrap();
        let id_of = |t: &str| {
            (0..6)
                .find(|i| t.contains(&format!("conc-run-{i}")))
                .expect("run id present")
        };
        assert_eq!(
            id_of(&md),
            id_of(&imp),
            "report.md and user_import.json from different runs"
        );
        for name in USER_REPORT_FILES {
            assert!(out_dir.join(name).is_file(), "{name} missing");
        }
        let leftovers = std::fs::read_dir(&out_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".staging-"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn publish_failure_on_fresh_out_dir_rolls_back_and_removes_empty_dir() {
        let root = std::env::temp_dir().join(format!("df-user-pub-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let out_dir = root.join("fresh_out");
        let sim = sim_events();
        let us = import_user_spectrum(&sample_real_csv(0.0), "fresh.csv").unwrap();
        let split_opts = UserSplitOptions {
            ledger_root: &root,
            role: DatasetSplit::Validation,
            study_id: Some("dz_dy1_fresh"),
            calibration_sha256s: None,
        };
        let mut install_count = 0usize;
        let err = compare_user_with_provenance_inner(
            &us,
            &setup(),
            &sim,
            "run-fresh-fail",
            &out_dir,
            &CompareOptions::default(),
            &UserCompareExtras {
                split: Some(&split_opts),
                provenance: None,
            },
            SplitLedgerTx::commit_revocable,
            |from: &Path, to: &Path| {
                if to.parent() == Some(out_dir.as_path()) {
                    install_count += 1;
                    if install_count == 3 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated fresh-dir publish failure",
                        ));
                    }
                }
                std::fs::rename(from, to)
            },
        )
        .unwrap_err();
        assert!(err.contains("simulated fresh-dir publish failure"), "{err}");
        assert!(err.contains("rolled back"), "{err}");
        assert!(
            !out_dir.exists(),
            "failed publish on a freshly created out_dir must roll back and remove the empty dir"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn publish_and_rollback_failure_preserves_staging_and_backup_for_recovery() {
        let root =
            std::env::temp_dir().join(format!("df-user-pub-preserve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let out_dir = root.join("out_preserve");
        let sim = sim_events();
        let us_old = import_user_spectrum(&sample_real_csv(0.0), "old_p.csv").unwrap();
        let us_new = import_user_spectrum(&sample_real_csv(20.0), "new_p.csv").unwrap();

        compare_user(
            &us_old,
            &setup(),
            &sim,
            "run-old-preserve",
            &out_dir,
            &CompareOptions::default(),
        )
        .unwrap();
        let snap_old = snapshot_report_files(&out_dir);

        let mut install_count = 0usize;
        let err = compare_user_with_provenance_inner(
            &us_new,
            &setup(),
            &sim,
            "run-new-preserve",
            &out_dir,
            &CompareOptions::default(),
            &UserCompareExtras::default(),
            SplitLedgerTx::commit_revocable,
            |from: &Path, to: &Path| {
                let is_install = to.parent() == Some(out_dir.as_path())
                    && from
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|n| n.to_string_lossy().starts_with(".staging-"));
                if is_install {
                    install_count += 1;
                    if install_count == 3 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated publish failure on 3rd file",
                        ));
                    }
                }
                let is_restore_report_md = from.parent().and_then(Path::file_name)
                    == Some(std::ffi::OsStr::new(".backup"))
                    && to.file_name() == Some(std::ffi::OsStr::new("report.md"));
                if is_restore_report_md {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "simulated rollback restore failure on report.md",
                    ));
                }
                std::fs::rename(from, to)
            },
        )
        .unwrap_err();

        assert!(
            err.contains("simulated publish failure on 3rd file"),
            "{err}"
        );
        assert!(err.contains("rollback also failed"), "{err}");
        assert!(
            err.contains("preserved in"),
            "error must point to preserved staging directory: {err}"
        );

        let staging_dirs: Vec<PathBuf> = std::fs::read_dir(&out_dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(".staging-"))
            })
            .collect();
        assert_eq!(
            staging_dirs.len(),
            1,
            "Drop must preserve the staging directory when rollback fails"
        );
        let preserved = &staging_dirs[0];
        assert!(err.contains(&preserved.display().to_string()), "{err}");

        // Every newly staged file from run-new-preserve must still be recoverable in staging_dir.
        for &name in USER_REPORT_FILES {
            assert!(
                preserved.join(name).is_file(),
                "staged file '{name}' must remain preserved for recovery"
            );
        }
        let staged_md = std::fs::read_to_string(preserved.join("report.md")).unwrap();
        assert!(staged_md.contains("run-new-preserve"));

        // The un-restored prior report.md must remain intact in staging_dir/.backup/report.md.
        let backup_md = std::fs::read(preserved.join(".backup").join("report.md")).unwrap();
        assert_eq!(backup_md, snap_old["report.md"]);

        // All other 7 files were restored to their exact prior run-1 contents in out_dir.
        for &name in USER_REPORT_FILES {
            if name == "report.md" {
                assert!(!out_dir.join(name).exists());
            } else {
                assert_eq!(std::fs::read(out_dir.join(name)).unwrap(), snap_old[name]);
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn publish_locked_third_file_on_windows_rolls_back_cleanly() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = std::env::temp_dir().join(format!("df-user-win-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let out_dir = root.join("out_locked");
        let sim = sim_events();
        let us_old = import_user_spectrum(&sample_real_csv(0.0), "win_old.csv").unwrap();
        let us_new = import_user_spectrum(&sample_real_csv(15.0), "win_new.csv").unwrap();

        compare_user(
            &us_old,
            &setup(),
            &sim,
            "run-win-old",
            &out_dir,
            &CompareOptions::default(),
        )
        .unwrap();
        let snap_old = snapshot_report_files(&out_dir);

        // Hold an open handle on the 3rd file without FILE_SHARE_DELETE (FILE_SHARE_READ = 1),
        // matching a viewer/editor locking overlay.svg on Windows.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(out_dir.join("overlay.svg"))
            .unwrap();

        let err = compare_user(
            &us_new,
            &setup(),
            &sim,
            "run-win-new",
            &out_dir,
            &CompareOptions::default(),
        )
        .unwrap_err();
        drop(lock);

        assert!(err.contains("rolled back"), "{err}");
        assert_eq!(
            snapshot_report_files(&out_dir),
            snap_old,
            "locked 3rd file on Windows must roll back cleanly to prior run"
        );
        let has_staging = std::fs::read_dir(&out_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(".staging-"));
        assert!(!has_staging);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn out_dir_lock_key_normalizes_existing_and_nonexistent_aliases() {
        let root = std::env::temp_dir().join(format!("df-user-lock-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let canon_root = std::fs::canonicalize(&root).unwrap();

        // 1. Existing directory: plain, canonicalized, `.` and `..` aliases match; sibling differs.
        let existing = root.join("OutDir");
        std::fs::create_dir_all(&existing).unwrap();
        let canon_existing = std::fs::canonicalize(&existing).unwrap();
        let dot_existing = root.join(".").join("OutDir");
        let dotdot_existing = existing.join("..").join("OutDir");
        let k_existing = out_dir_lock_key(&existing);
        assert_eq!(k_existing, out_dir_lock_key(&canon_existing));
        assert_eq!(k_existing, out_dir_lock_key(&dot_existing));
        assert_eq!(k_existing, out_dir_lock_key(&dotdot_existing));
        assert_ne!(k_existing, out_dir_lock_key(&root.join("OtherDir")));

        // 2. Non-existent nested directory: nearest existing ancestor is canonicalized + remaining
        //    components appended, so the key stays identical before and after creation.
        let fresh = root.join("NewParent").join("ChildOut");
        let fresh_via_canon = canon_root.join("NewParent").join("ChildOut");
        let k_before = out_dir_lock_key(&fresh);
        assert_eq!(k_before, out_dir_lock_key(&fresh_via_canon));
        std::fs::create_dir_all(&fresh).unwrap();
        assert_eq!(
            k_before,
            out_dir_lock_key(&fresh),
            "lock key must remain identical before and after out_dir is created"
        );

        // 3. Windows case-insensitivity and verbatim (\\?\) prefix normalization.
        #[cfg(windows)]
        {
            let existing_upper = root.join("OUTDIR");
            let existing_verbatim_upper = canon_root.join("OUTDIR");
            let existing_fwd = PathBuf::from(existing.to_string_lossy().replace('\\', "/"));
            assert_ne!(
                std::path::absolute(&existing).unwrap(),
                std::path::absolute(&existing_upper).unwrap()
            );
            assert_ne!(
                std::path::absolute(&existing).unwrap(),
                std::path::absolute(&existing_verbatim_upper).unwrap()
            );
            assert_eq!(k_existing, out_dir_lock_key(&existing_upper));
            assert_eq!(k_existing, out_dir_lock_key(&existing_verbatim_upper));
            assert_eq!(k_existing, out_dir_lock_key(&existing_fwd));

            let fresh_case = root.join("FreshCase").join("LeafDir");
            let fresh_case_upper = root.join("FRESHCASE").join("LEAFDIR");
            let fresh_case_verbatim_upper = canon_root.join("FRESHCASE").join("LEAFDIR");
            let k_fresh_case = out_dir_lock_key(&fresh_case);
            assert_eq!(k_fresh_case, out_dir_lock_key(&fresh_case_upper));
            assert_eq!(k_fresh_case, out_dir_lock_key(&fresh_case_verbatim_upper));
            std::fs::create_dir_all(&fresh_case).unwrap();
            assert_eq!(k_fresh_case, out_dir_lock_key(&fresh_case));
            assert_eq!(k_fresh_case, out_dir_lock_key(&fresh_case_upper));
            assert_eq!(k_fresh_case, out_dir_lock_key(&fresh_case_verbatim_upper));
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn out_dir_lock_blocks_aliased_paths_across_threads() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        use std::time::Duration;

        let root = std::env::temp_dir().join(format!("df-user-lock-block-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let canon_root = std::fs::canonicalize(&root).unwrap();

        // 1. Lock acquired before target exists, target created while locked, second thread
        //    attempts to lock via canonical / uppercase (on Windows) alias -> must block.
        let target = root.join("SharedOut");
        #[cfg(windows)]
        let alias = canon_root.join("SHAREDOUT");
        #[cfg(not(windows))]
        let alias = canon_root.join("SharedOut");

        let guard = OutDirLock::acquire(&target);
        std::fs::create_dir_all(&target).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let acquired = Arc::new(AtomicBool::new(false));
        let acquired_bg = Arc::clone(&acquired);
        let worker = std::thread::spawn(move || {
            tx.send(()).unwrap();
            let _g = OutDirLock::acquire(&alias);
            acquired_bg.store(true, Ordering::SeqCst);
        });
        rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(60));
        assert!(
            !acquired.load(Ordering::SeqCst),
            "aliased out_dir path must block while the first OutDirLock is held"
        );
        drop(guard);
        worker.join().unwrap();
        assert!(acquired.load(Ordering::SeqCst));

        // 2. Both paths point to a not-yet-existing nested directory via different aliases.
        let target_nested = root.join("NeverCreated").join("Leaf");
        #[cfg(windows)]
        let alias_nested = canon_root.join("NEVERCREATED").join("LEAF");
        #[cfg(not(windows))]
        let alias_nested = canon_root.join("NeverCreated").join("Leaf");

        let guard2 = OutDirLock::acquire(&target_nested);
        let (tx2, rx2) = std::sync::mpsc::channel();
        let acquired2 = Arc::new(AtomicBool::new(false));
        let acquired2_bg = Arc::clone(&acquired2);
        let worker2 = std::thread::spawn(move || {
            tx2.send(()).unwrap();
            let _g = OutDirLock::acquire(&alias_nested);
            acquired2_bg.store(true, Ordering::SeqCst);
        });
        rx2.recv().unwrap();
        std::thread::sleep(Duration::from_millis(60));
        assert!(
            !acquired2.load(Ordering::SeqCst),
            "non-existent aliased out_dir path must share the same OutDirLock"
        );
        drop(guard2);
        worker2.join().unwrap();
        assert!(acquired2.load(Ordering::SeqCst));

        let _ = std::fs::remove_dir_all(&root);
    }
}
