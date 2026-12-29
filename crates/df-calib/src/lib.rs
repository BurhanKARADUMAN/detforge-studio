//! Calibration against open measurement data (EC).
//!
//! The data-set library lives in `calibration/datasets/<id>/dataset.json` (provenance: DOI, URL,
//! license, role, files with checksums, experimental-setup metadata). Downloads go to
//! `calibration/cache/<id>/` (gitignored) and are checked against the published checksums.
//!
//! Two rules are enforced here, not only documented:
//! - **Gate:** a data set enters a fit only if its record was verified, its license is a known open
//!   license that was verified on the record page, and every required setup field is stated with
//!   a source. Anything else is `excluded` (with reasons) and may only be used qualitatively.
//! - **Holdout:** data sets with role `holdout` can never become a [`FitInput`]; they are opened
//!   only through [`HoldoutInput`] for the final validation report.

pub mod calibrate;
pub mod compare;
pub mod curvefit;
pub mod fit;
pub mod hamburg;
pub mod holdout;
pub mod import;
pub mod labscan;
pub mod mapping;
pub mod md5;
pub mod measurement;
pub mod muon;
pub mod report;
pub mod split;
pub mod userdata;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DATASET_SCHEMA: &str = "detforge.calibration.dataset/v1";

/// Open licenses accepted for calibration (SPDX identifiers).
pub const OPEN_LICENSES: &[&str] = &[
    "CC0-1.0",
    "CC-BY-4.0",
    "CC-BY-SA-4.0",
    "CC-BY-3.0",
    "ODC-BY-1.0",
    "PDDL-1.0",
    "MIT",
    "Apache-2.0",
    "BSD-3-Clause",
    "GPL-3.0-only",
    "GPL-3.0-or-later",
];

/// Setup fields every fit data set must state (a bench measurement without a crystal states
/// `"crystal": {"value": "none", ...}`).
pub const REQUIRED_SETUP: &[&str] = &["crystal", "sensor", "bias", "temperature", "electronics"];

/// License id for the project's own, not yet published measurements (accepted only with
/// `origin: "own"`; such data are never redistributed by the tool).
pub const OWN_UNPUBLISHED: &str = "own-unpublished";

/// Where a data set comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// A published open data set (DOI, open license, https download).
    #[default]
    Open,
    /// The project's own laboratory measurement (no DOI; files are linked locally and frozen by
    /// their checksum before any fit).
    Own,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Fit,
    Holdout,
    Qualitative,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct License {
    /// SPDX identifier, or "unknown".
    pub id: String,
    /// True only if the license was read on the record page (`source`).
    pub verified: bool,
    #[serde(default)]
    pub source: String,
}

/// One stated setup property and where it was verified.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupField {
    pub value: String,
    /// Where the value is stated (record page, README section, paper). Empty = not verified.
    #[serde(default)]
    pub source: String,
    /// Hint only (e.g. a file-name token); never satisfies the gate.
    #[serde(default)]
    pub hint: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataFile {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Checksum published by the repository.
    #[serde(default)]
    pub md5: Option<String>,
    /// SHA-256 pinned after the first verified download.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Fetched by default (`data fetch <id>` without `--file`).
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dataset {
    pub schema: String,
    pub id: String,
    /// Number in docs/calibration/DATASETS.md.
    pub number: u32,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub year: Option<u32>,
    #[serde(default)]
    pub doi: Option<String>,
    pub url: String,
    pub role: Role,
    #[serde(default)]
    pub origin: Origin,
    pub license: License,
    /// The record page itself was opened and the metadata here was read from it.
    pub record_verified: bool,
    #[serde(default)]
    pub verified_on: Option<String>,
    /// Model parameters this data set constrains.
    #[serde(default)]
    pub calibrates: Vec<String>,
    #[serde(default)]
    pub files: Vec<DataFile>,
    #[serde(default)]
    pub setup: std::collections::BTreeMap<String, SetupField>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Result of the license / metadata / verification gate.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Gate {
    pub usable_for_fit: bool,
    pub reasons: Vec<String>,
}

impl Dataset {
    /// Reasons why this data set cannot be used quantitatively (empty = it can).
    pub fn gate(&self) -> Gate {
        let mut reasons = Vec::new();
        if !self.record_verified {
            reasons.push("record page not verified".to_string());
        }
        if !self.license.verified {
            reasons.push(format!("license '{}' not verified", self.license.id));
        } else if !(OPEN_LICENSES.contains(&self.license.id.as_str())
            || (self.origin == Origin::Own && self.license.id == OWN_UNPUBLISHED))
        {
            reasons.push(format!(
                "license '{}' is not an accepted open license",
                self.license.id
            ));
        }
        for key in REQUIRED_SETUP {
            match self.setup.get(*key) {
                None => reasons.push(format!("setup.{key} missing")),
                Some(f) if f.hint || f.source.trim().is_empty() => {
                    reasons.push(format!("setup.{key} not verified (\"{}\")", f.value))
                }
                Some(_) => {}
            }
        }
        match self.origin {
            Origin::Open if self.doi.is_none() => {
                reasons.push("no DOI (needed for attribution)".to_string());
            }
            // own data: the measurement must be frozen (checksummed) before it can be fitted
            Origin::Own
                if self.files.is_empty()
                    || self
                        .files
                        .iter()
                        .any(|f| f.md5.is_none() && f.sha256.is_none()) =>
            {
                reasons.push("own measurement not frozen (no checksummed file yet)".to_string());
            }
            _ => {}
        }
        Gate {
            usable_for_fit: reasons.is_empty(),
            reasons,
        }
    }

    /// Status word for listings: fit | holdout | qualitative | excluded.
    pub fn status(&self) -> &'static str {
        match (self.role, self.gate().usable_for_fit) {
            (Role::Qualitative, _) => "qualitative",
            (_, false) => "excluded",
            (Role::Fit, true) => "fit",
            (Role::Holdout, true) => "holdout",
        }
    }

    fn check(&self, dir_name: &str) -> Result<(), String> {
        if self.schema != DATASET_SCHEMA {
            return Err(format!("schema must be {DATASET_SCHEMA}"));
        }
        if self.id != dir_name {
            return Err(format!(
                "id '{}' must equal its directory '{dir_name}'",
                self.id
            ));
        }
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("id must be lowercase letters, digits and _".to_string());
        }
        for f in &self.files {
            if !safe_file_name(&f.name) {
                return Err(format!("file name '{}' is not a plain file name", f.name));
            }
            if !f.url.starts_with("https://") && !(self.origin == Origin::Own && f.url.is_empty()) {
                return Err(format!("file '{}': only https URLs", f.name));
            }
            for (what, h, n) in [("md5", &f.md5, 32), ("sha256", &f.sha256, 64)] {
                if let Some(h) = h {
                    if h.len() != n || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(format!("file '{}': {what} must be {n} hex digits", f.name));
                    }
                }
            }
        }
        Ok(())
    }
}

fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.starts_with('.')
}

/// Loads every `calibration/datasets/<id>/dataset.json`, sorted by number.
pub fn load_library(datasets_dir: &Path) -> Result<Vec<Dataset>, String> {
    let mut out = Vec::new();
    let rd = fs::read_dir(datasets_dir).map_err(|e| format!("{}: {e}", datasets_dir.display()))?;
    for entry in rd.flatten() {
        let path = entry.path().join("dataset.json");
        if !path.is_file() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let ds: Dataset =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        ds.check(&dir_name)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        out.push(ds);
    }
    out.sort_by_key(|d| d.number);
    Ok(out)
}

pub fn find<'a>(lib: &'a [Dataset], id: &str) -> Result<&'a Dataset, String> {
    lib.iter()
        .find(|d| d.id == id)
        .ok_or_else(|| format!("unknown data set '{id}'"))
}

/// A data set admitted to parameter fits. The only way to get one is [`FitInput::admit`].
#[derive(Debug, Clone)]
pub struct FitInput<'a> {
    pub dataset: &'a Dataset,
}

impl<'a> FitInput<'a> {
    pub fn admit(ds: &'a Dataset) -> Result<Self, String> {
        match ds.role {
            Role::Holdout => Err(format!(
                "data set #{} '{}' is a holdout set and can never be used in a fit",
                ds.number, ds.id
            )),
            Role::Qualitative => Err(format!(
                "data set #{} '{}' is qualitative only",
                ds.number, ds.id
            )),
            Role::Fit => {
                let g = ds.gate();
                if g.usable_for_fit {
                    Ok(FitInput { dataset: ds })
                } else {
                    Err(format!(
                        "data set #{} '{}' is excluded: {}",
                        ds.number,
                        ds.id,
                        g.reasons.join("; ")
                    ))
                }
            }
        }
    }
}

/// A holdout data set, opened for the final validation report only (never for fitting).
#[derive(Debug, Clone)]
pub struct HoldoutInput<'a> {
    pub dataset: &'a Dataset,
}

impl<'a> HoldoutInput<'a> {
    pub fn open(ds: &'a Dataset) -> Result<Self, String> {
        if ds.role != Role::Holdout {
            return Err(format!("data set '{}' is not a holdout set", ds.id));
        }
        let g = ds.gate();
        if !g.usable_for_fit {
            return Err(format!(
                "holdout set '{}' fails the gate: {}",
                ds.id,
                g.reasons.join("; ")
            ));
        }
        Ok(HoldoutInput { dataset: ds })
    }
}

// ---------------------------------------------------------------- files

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileCheck {
    pub name: String,
    pub present: bool,
    pub size_bytes: Option<u64>,
    pub md5_ok: Option<bool>,
    pub sha256: Option<String>,
    pub sha256_ok: Option<bool>,
}

impl FileCheck {
    pub fn ok(&self) -> bool {
        self.present && self.md5_ok != Some(false) && self.sha256_ok != Some(false)
    }
}

/// MD5 and SHA-256 of a file, streamed.
pub fn hash_file(path: &Path) -> Result<(String, String), String> {
    let mut f = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut m = md5::Md5::new();
    let mut s = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        m.update(&buf[..n]);
        s.update(&buf[..n]);
    }
    let sha: String = s.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((m.hex(), sha))
}

pub fn cache_dir(cache_root: &Path, ds: &Dataset) -> PathBuf {
    cache_root.join(&ds.id)
}

fn check_one(path: &Path, f: &DataFile) -> Result<FileCheck, String> {
    if !path.is_file() {
        return Ok(FileCheck {
            name: f.name.clone(),
            present: false,
            size_bytes: None,
            md5_ok: None,
            sha256: None,
            sha256_ok: None,
        });
    }
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    let (md5, sha) = hash_file(path)?;
    Ok(FileCheck {
        name: f.name.clone(),
        present: true,
        size_bytes: Some(size),
        md5_ok: f.md5.as_ref().map(|h| h.eq_ignore_ascii_case(&md5)),
        sha256_ok: f.sha256.as_ref().map(|h| h.eq_ignore_ascii_case(&sha)),
        sha256: Some(sha),
    })
}

/// Machine-local copies of data set files (`<cache_root>/local_sources.json`, never committed):
/// data set id → file name → absolute path. Large archives stay where they are.
pub const LOCAL_SOURCES: &str = "local_sources.json";

type LocalSources = std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>;

fn read_local_sources(cache_root: &Path) -> LocalSources {
    fs::read_to_string(cache_root.join(LOCAL_SOURCES))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Path of a data set file: the downloaded copy in the cache, else a linked local copy.
pub fn resolve_file(cache_root: &Path, ds: &Dataset, name: &str) -> Option<PathBuf> {
    let cached = cache_dir(cache_root, ds).join(name);
    if cached.is_file() {
        return Some(cached);
    }
    read_local_sources(cache_root)
        .get(&ds.id)
        .and_then(|m| m.get(name))
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

/// Links a local copy of a registered file after checking it against the published MD5 and
/// the pinned SHA-256 (a mismatch is refused). The file is neither copied nor modified.
pub fn link_local(
    cache_root: &Path,
    ds: &Dataset,
    name: &str,
    path: &Path,
) -> Result<FileCheck, String> {
    let f = ds
        .files
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(|| format!("'{}' has no file '{name}'", ds.id))?;
    if f.md5.is_none() && f.sha256.is_none() {
        return Err(format!(
            "'{name}' has no published checksum; register its MD5 first"
        ));
    }
    let abs = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let c = check_one(&abs, f)?;
    if !c.ok() {
        return Err(format!(
            "checksum mismatch for '{name}' at {}: not linked",
            path.display()
        ));
    }
    let mut all = read_local_sources(cache_root);
    let shown = abs
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string();
    all.entry(ds.id.clone())
        .or_default()
        .insert(name.to_string(), shown);
    fs::create_dir_all(cache_root).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    df_orchestrator::cache::atomic_write(&cache_root.join(LOCAL_SOURCES), text.as_bytes())?;
    Ok(c)
}

/// Checks the cached or linked files of a data set against the published checksums.
pub fn verify(cache_root: &Path, ds: &Dataset) -> Result<Vec<FileCheck>, String> {
    let dir = cache_dir(cache_root, ds);
    ds.files
        .iter()
        .map(|f| {
            let p = resolve_file(cache_root, ds, &f.name).unwrap_or_else(|| dir.join(&f.name));
            check_one(&p, f)
        })
        .collect()
}

/// Downloads `names` (default files when empty) with `curl`, verifies, then moves into place.
/// A file whose checksum does not match is deleted and reported as an error.
pub fn fetch(
    cache_root: &Path,
    ds: &Dataset,
    names: &[String],
    max_bytes: u64,
) -> Result<Vec<FileCheck>, String> {
    let wanted: Vec<&DataFile> = if names.is_empty() {
        ds.files.iter().filter(|f| f.default).collect()
    } else {
        names
            .iter()
            .map(|n| {
                ds.files
                    .iter()
                    .find(|f| &f.name == n)
                    .ok_or_else(|| format!("'{}' has no file '{n}'", ds.id))
            })
            .collect::<Result<_, _>>()?
    };
    if wanted.is_empty() {
        return Err(format!(
            "'{}' has no default files; name them with --file",
            ds.id
        ));
    }
    let total: u64 = wanted.iter().filter_map(|f| f.size_bytes).sum();
    if total > max_bytes {
        return Err(format!(
            "{} files total {:.2} GB, more than the {:.2} GB limit (raise --max-gb)",
            wanted.len(),
            total as f64 / 1e9,
            max_bytes as f64 / 1e9
        ));
    }
    let dir = cache_dir(cache_root, ds);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for f in wanted {
        let dest = dir.join(&f.name);
        if dest.is_file() {
            let c = check_one(&dest, f)?;
            if c.ok() {
                out.push(c);
                continue;
            }
        }
        if f.url.is_empty() {
            return Err(format!(
                "'{}' is an own measurement without a download URL: use `data link`",
                f.name
            ));
        }
        let part = dir.join(format!("{}.part", f.name));
        let status = Command::new("curl")
            .args([
                "-fL",
                "--retry",
                "3",
                "--connect-timeout",
                "30",
                "-C",
                "-",
                "-o",
            ])
            .arg(&part)
            .arg(&f.url)
            .status()
            .map_err(|e| format!("curl: {e}"))?;
        if !status.success() {
            return Err(format!("download of '{}' failed ({status})", f.name));
        }
        let c = check_one(&part, f)?;
        if !c.ok() {
            let _ = fs::remove_file(&part);
            return Err(format!("checksum mismatch for '{}' (deleted)", f.name));
        }
        fs::rename(&part, &dest).map_err(|e| e.to_string())?;
        out.push(FileCheck {
            name: f.name.clone(),
            ..c
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn base() -> Dataset {
        let mut setup = std::collections::BTreeMap::new();
        for k in REQUIRED_SETUP {
            setup.insert(
                k.to_string(),
                SetupField {
                    value: "x".into(),
                    source: "README §2".into(),
                    hint: false,
                },
            );
        }
        Dataset {
            schema: DATASET_SCHEMA.into(),
            id: "t".into(),
            number: 99,
            title: "t".into(),
            authors: vec![],
            year: None,
            doi: Some("10.0/x".into()),
            url: "https://example.org".into(),
            role: Role::Fit,
            origin: Origin::Open,
            license: License {
                id: "CC-BY-4.0".into(),
                verified: true,
                source: "record page".into(),
            },
            record_verified: true,
            verified_on: None,
            calibrates: vec![],
            files: vec![],
            setup,
            notes: vec![],
        }
    }

    #[test]
    fn own_measurements_need_no_doi_but_a_frozen_file() {
        let mut d = base();
        d.origin = Origin::Own;
        d.doi = None;
        d.license = License {
            id: OWN_UNPUBLISHED.into(),
            verified: true,
            source: "project owner".into(),
        };
        let g = d.gate();
        assert!(!g.usable_for_fit);
        assert!(g.reasons.iter().any(|r| r.contains("not frozen")), "{g:?}");
        d.files = vec![DataFile {
            name: "measurements.csv".into(),
            url: String::new(),
            size_bytes: Some(10),
            md5: Some("0".repeat(32)),
            sha256: None,
            default: true,
        }];
        assert!(d.check("t").is_ok());
        assert!(d.gate().usable_for_fit, "{:?}", d.gate());
        // the own-data license is refused for open data sets, and open sets keep needing a DOI
        d.origin = Origin::Open;
        let g = d.gate();
        assert!(g
            .reasons
            .iter()
            .any(|r| r.contains("not an accepted open license")));
        assert!(g.reasons.iter().any(|r| r.contains("DOI")));
        assert!(d.check("t").is_err(), "empty URL only for own data");
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn link_local_checks_checksums_and_resolves_the_file() {
        let base = std::env::temp_dir().join(format!("df-calib-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let data = base.join("data.bin");
        fs::write(&data, b"hello").unwrap();
        let lib = load_library(&repo().join("calibration/datasets")).unwrap();
        let mut ds = lib.into_iter().find(|d| d.number == 3).unwrap();
        ds.files = vec![DataFile {
            name: "data.bin".into(),
            url: "https://example.invalid/data.bin".into(),
            size_bytes: Some(5),
            md5: Some("5d41402abc4b2a76b9719d911017c592".into()),
            sha256: None,
            default: true,
        }];
        let cache = base.join("cache");
        assert!(resolve_file(&cache, &ds, "data.bin").is_none());
        let c = link_local(&cache, &ds, "data.bin", &data).unwrap();
        assert!(c.ok());
        assert_eq!(
            fs::canonicalize(resolve_file(&cache, &ds, "data.bin").unwrap()).unwrap(),
            fs::canonicalize(&data).unwrap()
        );
        assert!(verify(&cache, &ds).unwrap()[0].ok());
        // a different file under the same name is refused and the link is kept
        let other = base.join("other.bin");
        fs::write(&other, b"HELLO").unwrap();
        assert!(link_local(&cache, &ds, "data.bin", &other).is_err());
        assert!(link_local(&cache, &ds, "missing.bin", &data).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn gate_requires_verified_record_license_and_setup() {
        let ok = base();
        assert!(ok.gate().usable_for_fit);
        assert!(FitInput::admit(&ok).is_ok());

        let mut d = base();
        d.license.verified = false;
        assert!(!d.gate().usable_for_fit);
        let mut d = base();
        d.license.id = "proprietary".into();
        assert!(d.gate().reasons[0].contains("not an accepted open license"));
        let mut d = base();
        d.record_verified = false;
        assert_eq!(d.status(), "excluded");
        let mut d = base();
        d.setup.remove("temperature");
        assert!(FitInput::admit(&d)
            .unwrap_err()
            .contains("setup.temperature missing"));
        let mut d = base();
        d.setup.get_mut("sensor").unwrap().hint = true; // file-name token only
        assert!(d.gate().reasons[0].contains("setup.sensor not verified"));
        let mut d = base();
        d.doi = None;
        assert!(!d.gate().usable_for_fit);
    }

    #[test]
    fn holdout_sets_never_become_fit_inputs() {
        let mut d = base();
        d.role = Role::Holdout;
        assert!(
            d.gate().usable_for_fit,
            "a complete holdout set passes the gate"
        );
        let e = FitInput::admit(&d).unwrap_err();
        assert!(
            e.contains("holdout set and can never be used in a fit"),
            "{e}"
        );
        assert!(HoldoutInput::open(&d).is_ok());
        assert!(HoldoutInput::open(&base()).is_err());
        d.role = Role::Qualitative;
        assert!(FitInput::admit(&d).is_err());
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn library_loads_and_marks_the_documented_holdouts() {
        let lib = load_library(&repo().join("calibration/datasets")).unwrap();
        assert!(lib.len() >= 10, "{} data sets", lib.len());
        for n in [2, 10] {
            let d = lib.iter().find(|d| d.number == n).expect("holdout present");
            assert_eq!(
                d.role,
                Role::Holdout,
                "#{n} must be a holdout (DATASETS.md)"
            );
            assert!(FitInput::admit(d).is_err());
        }
        // every excluded set says why
        for d in &lib {
            if d.status() == "excluded" {
                assert!(!d.gate().reasons.is_empty(), "{}", d.id);
            }
        }
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn eh12_candidate_drafts_load_unverified_and_keep_22_excluded() {
        let lib = load_library(&repo().join("calibration/datasets")).unwrap();
        let expected = [
            (17, "jrc_u_labr3_spectra", Role::Fit, "excluded"),
            (18, "jrc_pu_czt_spectra", Role::Qualitative, "qualitative"),
            (19, "kaeri_labr3_liquid_waste", Role::Holdout, "excluded"),
            (
                20,
                "mendeley_labr3_norm_selfabs",
                Role::Qualitative,
                "qualitative",
            ),
            (21, "montagnani_labr3_sr_sipm", Role::Fit, "excluded"),
            (22, "zenodo_photocured_plastic_pmt", Role::Fit, "excluded"),
            (
                23,
                "dryad_sipm_timing_raw",
                Role::Qualitative,
                "qualitative",
            ),
        ];
        for (num, id, role, status) in expected {
            let d = find(&lib, id).unwrap_or_else(|e| panic!("#{num} missing: {e}"));
            assert_eq!(d.number, num, "{id}");
            assert_eq!(d.role, role, "{id}");
            assert_eq!(d.status(), status, "{id}");
            assert!(!d.license.verified, "{id} license must stay unverified");
            assert!(!d.record_verified, "{id} record must stay unverified");
            assert!(!d.url.is_empty(), "{id} url must be populated");
            assert!(d.files.is_empty(), "{id} must not list unverified files");
            assert!(FitInput::admit(d).is_err(), "{id} must not pass gate");
        }
        // #16 (Hamburg neutron-irradiated MPPC), #24 (ePIC SiPM irradiation), #25 (PNS3DET
        // waveforms), #26 (POKER PbWO4) are now live-verified CC-BY-4.0. #16 still fails the
        // gate on setup.electronics (paper behind iopscience, not -allowed) -> status excluded.
        for (num, id) in [
            (16, "uhh_sipm_dcr_mip"),
            (24, "epic_sipm_irradiation_dcr"),
            (25, "pns3det_plastic_scint_waveforms"),
            (26, "pokercal_pbwo4_irradiation"),
        ] {
            let d = find(&lib, id).unwrap_or_else(|e| panic!("#{num} missing: {e}"));
            assert_eq!(d.number, num, "{id}");
            assert_eq!(d.license.id, "CC-BY-4.0", "{id}");
            assert!(d.license.verified, "{id} license must be verified");
            assert!(d.record_verified, "{id} record must be verified");
            assert!(!d.files.is_empty(), "{id} must list verified files");
        }
        let d22 = find(&lib, "zenodo_photocured_plastic_pmt").unwrap();
        assert_eq!(d22.license.id, "unknown");
        assert!(
            d22.gate()
                .reasons
                .iter()
                .any(|r| r.contains("license 'unknown' not verified")),
            "{:?}",
            d22.gate().reasons
        );
    }

    #[test]
    fn rejects_unsafe_file_names_and_bad_checksums() {
        let mut d = base();
        d.files.push(DataFile {
            name: "../x".into(),
            url: "https://e/x".into(),
            size_bytes: None,
            md5: None,
            sha256: None,
            default: true,
        });
        assert!(d.check("t").is_err());
        d.files[0].name = "x.csv".into();
        d.files[0].md5 = Some("abc".into());
        assert!(d.check("t").unwrap_err().contains("md5"));
        d.files[0].md5 = None;
        d.files[0].url = "http://e/x".into();
        assert!(d.check("t").is_err());
        d.files[0].url = "https://e/x".into();
        assert!(d.check("t").is_ok());
        assert!(d.check("other").is_err());
    }

    #[test]
    fn verify_detects_checksum_mismatch() {
        let root = std::env::temp_dir().join("df_calib_verify_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("t")).unwrap();
        fs::write(root.join("t/a.txt"), b"abc").unwrap();
        let mut d = base();
        d.files.push(DataFile {
            name: "a.txt".into(),
            url: "https://e/a.txt".into(),
            size_bytes: Some(3),
            md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
            sha256: Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()),
            default: true,
        });
        d.files.push(DataFile {
            name: "missing.txt".into(),
            url: "https://e/m".into(),
            size_bytes: None,
            md5: None,
            sha256: None,
            default: false,
        });
        let c = verify(&root, &d).unwrap();
        assert!(c[0].ok() && c[0].md5_ok == Some(true) && c[0].sha256_ok == Some(true));
        assert!(!c[1].present);
        d.files[0].md5 = Some("0".repeat(32));
        assert!(!verify(&root, &d).unwrap()[0].ok());
        // too large for the limit → refused before downloading
        assert!(fetch(&root, &d, &[], 1).unwrap_err().contains("limit"));
        let _ = fs::remove_dir_all(&root);
    }
}

/// Test-only helpers shared by the fit modules.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// Turns a library record into a gated fit set **in memory only** (synthetic-data tests of
    /// the fit machinery; the record on disk keeps its real gate status).
    pub fn make_usable(d: &mut Dataset) {
        d.role = Role::Fit;
        d.record_verified = true;
        d.license = License {
            id: "CC-BY-4.0".into(),
            verified: true,
            source: "test".into(),
        };
        for key in REQUIRED_SETUP {
            d.setup.insert(
                key.to_string(),
                SetupField {
                    value: "test".into(),
                    source: "test".into(),
                    hint: false,
                },
            );
        }
        d.doi.get_or_insert_with(|| "10.0/test".into());
    }
}
