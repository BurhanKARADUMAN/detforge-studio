//! Calibration ("ayar") vs validation ("sınama") dataset split separation.
//!
//! Tracks exact measurement file SHA-256 digests in an append-only JSONL ledger
//! (`calibration/results/dataset_split_ledger.jsonl`, gitignored) protected by both an in-process
//! mutex and a cross-process OS file lock (`dataset_split_ledger.jsonl.lock`). Whenever the same
//! file digest is used in both calibration (`ayar`) and validation (`sınama`) — in either order,
//! across different `study_id` scopes, or via an explicit `calibration_sha256s` list — the audit
//! flags `leakage_detected = true`, emits an explicit warning naming any prior study scope, sets
//! `independent_validation = false`, and withholds the `"bağımsız sınama"` label. Corrupt JSONL
//! lines are never skipped silently (they emit a warning and withhold `"bağımsız sınama"`), and
//! non-`NotFound` ledger read errors fail explicitly.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// Append-only JSONL ledger of dataset split usage, relative to the workspace root
/// (under gitignored `calibration/results/`).
pub const SPLIT_LEDGER: &str = "calibration/results/dataset_split_ledger.jsonl";

/// Sidecar lock file used for cross-process synchronization of [`SPLIT_LEDGER`].
pub const SPLIT_LEDGER_LOCK: &str = "calibration/results/dataset_split_ledger.jsonl.lock";

/// Label attached ONLY to uncontaminated, non-synthetic validation comparisons.
pub const INDEPENDENT_VALIDATION_LABEL: &str = "bağımsız sınama";

/// Default scope identifier when the caller omits `study_id`.
pub const DEFAULT_STUDY_ID: &str = "default";

static LEDGER_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    /// True while this thread holds the (non-reentrant) ledger lock. Turns a guaranteed
    /// self-deadlock into an explicit error.
    static THREAD_HOLDS_LEDGER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct LedgerGuard {
    lock_file: Option<fs::File>,
    _in_process: MutexGuard<'static, ()>,
}

impl Drop for LedgerGuard {
    fn drop(&mut self) {
        if let Some(ref f) = self.lock_file {
            let _ = f.unlock();
        }
        THREAD_HOLDS_LEDGER.with(|h| h.set(false));
    }
}

fn acquire_ledger_lock(root: &Path, exclusive: bool) -> Result<LedgerGuard, String> {
    if THREAD_HOLDS_LEDGER.with(|h| h.get()) {
        return Err(
            "split ledger is already locked by this thread (an open SplitLedgerTx or \
             audit is still alive); commit or drop it before starting another split audit"
                .to_string(),
        );
    }
    let in_process = LEDGER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The guard sets the flag and clears it on drop, including on early error returns.
    THREAD_HOLDS_LEDGER.with(|h| h.set(true));
    let mut guard = LedgerGuard {
        lock_file: None,
        _in_process: in_process,
    };
    guard.lock_file = open_and_lock(root, exclusive)?;
    Ok(guard)
}

fn open_and_lock(root: &Path, exclusive: bool) -> Result<Option<fs::File>, String> {
    let lock_path = root.join(SPLIT_LEDGER_LOCK);
    if exclusive {
        if let Some(dir) = lock_path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| format!("Cannot open split ledger lock {}: {e}", lock_path.display()))?;
        file.lock()
            .map_err(|e| format!("Cannot lock split ledger {}: {e}", lock_path.display()))?;
        Ok(Some(file))
    } else {
        match fs::OpenOptions::new().read(true).open(&lock_path) {
            Ok(file) => {
                file.lock_shared().map_err(|e| {
                    format!(
                        "Cannot shared-lock split ledger {}: {e}",
                        lock_path.display()
                    )
                })?;
                Ok(Some(file))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!(
                "Cannot open split ledger lock {}: {e}",
                lock_path.display()
            )),
        }
    }
}

/// Declared role of a measurement dataset in a comparison request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetSplit {
    /// Calibration / fitting / tuning data ("ayar").
    Calibration,
    /// Validation / holdout / test data ("sınama").
    Validation,
}

impl DatasetSplit {
    /// Parses a dataset split role from Turkish or English labels.
    ///
    /// Accepted values (case-insensitive):
    /// - Calibration: `"ayar"`, `"calibration"`, `"fit"`
    /// - Validation: `"sınama"`, `"sinama"`, `"validation"`, `"test"`, `"holdout"`
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(
                "dataset_role cannot be empty (expected 'ayar'/'calibration' or 'sınama'/'validation')"
                    .into(),
            );
        }
        let norm: String = trimmed
            .chars()
            .map(|c| match c {
                'İ' | 'I' => 'i',
                'ı' => 'ı',
                other => other.to_ascii_lowercase(),
            })
            .collect();
        match norm.as_str() {
            "ayar" | "calibration" | "fit" => Ok(DatasetSplit::Calibration),
            "sınama" | "sinama" | "validation" | "test" | "holdout" => Ok(DatasetSplit::Validation),
            _ => Err(format!(
                "invalid dataset_role '{trimmed}': expected 'ayar' (calibration) or 'sınama' (validation)"
            )),
        }
    }

    /// Human-readable Turkish role label (`"ayar"` or `"sınama"`).
    pub fn label_tr(self) -> &'static str {
        match self {
            DatasetSplit::Calibration => "ayar",
            DatasetSplit::Validation => "sınama",
        }
    }

    /// Canonical English role label (`"calibration"` or `"validation"`).
    pub fn label_en(self) -> &'static str {
        match self {
            DatasetSplit::Calibration => "calibration",
            DatasetSplit::Validation => "validation",
        }
    }
}

impl<'de> Deserialize<'de> for DatasetSplit {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        DatasetSplit::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Validates and normalizes a 64-character hexadecimal SHA-256 digest to lowercase.
pub fn normalize_sha256(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "invalid SHA-256 digest '{s}': expected 64 hexadecimal characters"
        ));
    }
    Ok(s.to_ascii_lowercase())
}

/// Validates and normalizes a list of SHA-256 digests.
pub fn normalize_sha256_list(items: &[String]) -> Result<Vec<String>, String> {
    items.iter().map(|s| normalize_sha256(s)).collect()
}

/// Validates an optional `study_id` scope identifier (1..=64 ASCII `[A-Za-z0-9_-]`),
/// defaulting to [`DEFAULT_STUDY_ID`] when `None`.
pub fn normalize_study_id(raw: Option<&str>) -> Result<String, String> {
    match raw {
        None => Ok(DEFAULT_STUDY_ID.to_string()),
        Some(s) => {
            let t = s.trim();
            if t.is_empty()
                || t.len() > 64
                || !t
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(
                    "invalid study_id: expected 1..=64 ASCII letters, digits, '_' or '-'".into(),
                );
            }
            Ok(t.to_string())
        }
    }
}

/// Parameters for evaluating (and optionally recording) a dataset split check.
#[derive(Debug, Clone)]
pub struct SplitCheckRequest<'a> {
    pub sha256: &'a str,
    pub role: DatasetSplit,
    pub file_name: &'a str,
    pub study_id: Option<&'a str>,
    pub endpoint: &'a str,
    pub synthetic: bool,
    pub calibration_sha256s: Option<&'a [String]>,
}

/// Audit verdict for calibration vs validation dataset separation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SplitAudit {
    /// Canonical role (`"calibration"` or `"validation"`).
    pub role: DatasetSplit,
    /// Human-readable Turkish role label (`"ayar"` or `"sınama"`).
    pub role_label: &'static str,
    /// Lowercase 64-hex SHA-256 digest of the uploaded measurement bytes.
    pub sha256: String,
    /// Study/session scope used for split tracking.
    pub study_id: String,
    /// True ONLY when `role == Validation`, no calibration overlap was detected (in this or any
    /// other `study_id`), the ledger has no corrupt JSONL lines, and the measurement is not
    /// synthetic.
    pub independent_validation: bool,
    /// Set to `"bağımsız sınama"` ONLY when `independent_validation` is true; `None` otherwise.
    pub validation_label: Option<&'static str>,
    /// True if this SHA-256 was used in both calibration (`ayar`) and validation (`sınama`),
    /// either in the same `study_id` or across studies.
    pub leakage_detected: bool,
    /// Number of prior ledger records for this SHA-256 in the calibration role (across studies).
    pub prior_calibration_uses: usize,
    /// Number of prior ledger records for this SHA-256 in the validation role (across studies).
    pub prior_validation_uses: usize,
    /// Explicit warnings when leakage is detected, ledger lines are corrupt, or synthetic data
    /// is used in validation.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SplitLedgerEntry {
    sha256: String,
    role: DatasetSplit,
    file_name: String,
    study_id: String,
    endpoint: String,
    unix_time_s: u64,
}

fn current_unix_time_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_corrupt_lines(lines: &[usize]) -> String {
    if lines.len() <= 5 {
        lines
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        let head: Vec<String> = lines[..5].iter().map(usize::to_string).collect();
        format!("{}, ... (toplam {} satır)", head.join(", "), lines.len())
    }
}

fn audit_locked_ledger(
    ledger_path: &Path,
    sha256: String,
    study_id: String,
    explicit_cal: &[String],
    req: &SplitCheckRequest<'_>,
) -> Result<(SplitAudit, bool), String> {
    let ledger_text = match fs::read_to_string(ledger_path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(format!(
                "Cannot read split ledger {}: {e}",
                ledger_path.display()
            ));
        }
    };
    let needs_leading_newline = ledger_text
        .as_deref()
        .is_some_and(|t| !t.is_empty() && !t.ends_with('\n'));

    let mut same_study_cal_uses = 0usize;
    let mut same_study_val_uses = 0usize;
    let mut cross_study_cal_uses = 0usize;
    let mut cross_study_val_uses = 0usize;
    let mut cross_study_cal_studies = BTreeSet::new();
    let mut cross_study_val_studies = BTreeSet::new();
    let mut corrupt_lines = Vec::new();

    if let Some(ref text) = ledger_text {
        for (idx, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(entry) = serde_json::from_str::<SplitLedgerEntry>(trimmed) else {
                corrupt_lines.push(idx + 1);
                continue;
            };
            if normalize_sha256(&entry.sha256).is_err()
                || normalize_study_id(Some(&entry.study_id)).is_err()
            {
                corrupt_lines.push(idx + 1);
                continue;
            }
            if entry.sha256.eq_ignore_ascii_case(&sha256) {
                if entry.study_id == study_id {
                    match entry.role {
                        DatasetSplit::Calibration => same_study_cal_uses += 1,
                        DatasetSplit::Validation => same_study_val_uses += 1,
                    }
                } else {
                    match entry.role {
                        DatasetSplit::Calibration => {
                            cross_study_cal_uses += 1;
                            cross_study_cal_studies.insert(entry.study_id);
                        }
                        DatasetSplit::Validation => {
                            cross_study_val_uses += 1;
                            cross_study_val_studies.insert(entry.study_id);
                        }
                    }
                }
            }
        }
    }

    let prior_calibration_uses = same_study_cal_uses + cross_study_cal_uses;
    let prior_validation_uses = same_study_val_uses + cross_study_val_uses;
    let matched_explicit_cal = explicit_cal.iter().any(|h| h == &sha256);
    let same_study_leakage = match req.role {
        DatasetSplit::Validation => same_study_cal_uses > 0 || matched_explicit_cal,
        DatasetSplit::Calibration => same_study_val_uses > 0,
    };
    let cross_study_leakage = match req.role {
        DatasetSplit::Validation => !cross_study_cal_studies.is_empty(),
        DatasetSplit::Calibration => !cross_study_val_studies.is_empty(),
    };
    let leakage_detected = same_study_leakage || cross_study_leakage;
    let ledger_corrupt = !corrupt_lines.is_empty();

    let mut warnings = Vec::new();
    if same_study_leakage {
        match req.role {
            DatasetSplit::Validation => warnings.push(format!(
                "UYARI: Aynı dosya (SHA-256: {sha256}) bu çalışmada ({study_id}) hem ayar (kalibrasyon) hem sınama verisi olarak kullanıldı; veri sızıntısı nedeniyle bu sonuç bağımsız değerlendirme değildir."
            )),
            DatasetSplit::Calibration => warnings.push(format!(
                "UYARI: Aynı dosya (SHA-256: {sha256}) bu çalışmada ({study_id}) daha önce sınama verisi olarak kullanıldı ve şimdi ayar (kalibrasyon) verisi olarak işaretlendi; veri sızıntısı oluştu ve önceki raporlardaki bağımsızlık etiketi geçersiz kaldı."
            )),
        }
    }
    if cross_study_leakage {
        match req.role {
            DatasetSplit::Validation => {
                let studies: Vec<String> = cross_study_cal_studies.into_iter().collect();
                warnings.push(format!(
                    "UYARI: Aynı dosya (SHA-256: {sha256}) farklı çalışmada ({}) daha önce ayar (kalibrasyon) verisi olarak kullanıldı; veri sızıntısı nedeniyle bu sonuç bağımsız değerlendirme değildir.",
                    studies.join(", ")
                ));
            }
            DatasetSplit::Calibration => {
                let studies: Vec<String> = cross_study_val_studies.into_iter().collect();
                warnings.push(format!(
                    "UYARI: Aynı dosya (SHA-256: {sha256}) farklı çalışmada ({}) daha önce sınama verisi olarak kullanıldı ve şimdi ayar (kalibrasyon) verisi olarak işaretlendi; veri sızıntısı oluştu ve önceki raporlardaki bağımsızlık etiketi geçersiz kaldı.",
                    studies.join(", ")
                ));
            }
        }
    }
    if ledger_corrupt {
        let line_list = format_corrupt_lines(&corrupt_lines);
        warnings.push(format!(
            "UYARI: Veri ayrım defterinde ({SPLIT_LEDGER}) bozuk JSONL satırı tespit edildi (satır: {line_list}); defter bütünlüğü doğrulanamadığından bağımsız değerlendirme etiketi verilmez."
        ));
    }
    if req.role == DatasetSplit::Validation && req.synthetic {
        warnings.push(
            "UYARI: Bu dosya sentetik/örnek veri olarak işaretli (ölçüm değil); bağımsız değerlendirme etiketi verilmez."
                .to_string(),
        );
    }

    let independent_validation = req.role == DatasetSplit::Validation
        && !leakage_detected
        && !req.synthetic
        && !ledger_corrupt;
    let validation_label = independent_validation.then_some(INDEPENDENT_VALIDATION_LABEL);

    Ok((
        SplitAudit {
            role: req.role,
            role_label: req.role.label_tr(),
            sha256,
            study_id,
            independent_validation,
            validation_label,
            leakage_detected,
            prior_calibration_uses,
            prior_validation_uses,
            warnings,
        },
        needs_leading_newline,
    ))
}

/// Active cross-process split-audit transaction.
///
/// Holds the ledger lock from audit evaluation until [`SplitLedgerTx::commit`] appends the
/// entry. Dropping the transaction without calling [`commit`](Self::commit) leaves
/// [`SPLIT_LEDGER`] untouched and releases the lock.
///
/// # Usage restrictions
/// The lock is process-wide and NOT reentrant. While a transaction is open the owning thread
/// must not call [`begin_split_audit`], [`record_and_audit_split`] or [`audit_split_readonly`]
/// (they return an explicit error instead of deadlocking), and every other thread touching the
/// ledger blocks until commit/drop. The transaction is `!Send` (it owns a `MutexGuard`), so it
/// cannot be held across an `.await` in a multi-threaded async task; in async code run the whole
/// begin -> work -> commit sequence inside one synchronous section (e.g. `spawn_blocking`).
pub struct SplitLedgerTx {
    ledger_path: PathBuf,
    needs_leading_newline: bool,
    entry: SplitLedgerEntry,
    audit: SplitAudit,
    _guard: LedgerGuard,
}

impl SplitLedgerTx {
    /// Returns the split audit verdict computed under the active lock.
    pub fn audit(&self) -> &SplitAudit {
        &self.audit
    }

    /// Appends the audited usage to [`SPLIT_LEDGER`] and releases the lock.
    pub fn commit(self) -> Result<SplitAudit, String> {
        self.commit_revocable().map(|(audit, _)| audit)
    }

    /// Like [`commit`](Self::commit) but keeps the ledger lock and returns a handle that can
    /// undo the append ([`SplitLedgerCommit::rollback`]) if a later step of the caller's
    /// operation fails. Dropping the handle makes the commit final and releases the lock.
    pub fn commit_revocable(self) -> Result<(SplitAudit, SplitLedgerCommit), String> {
        let path = self.ledger_path.clone();
        self.commit_revocable_with(|f, bytes| {
            f.write_all(bytes)
                .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            f.flush()
                .map_err(|e| format!("Cannot flush {}: {e}", path.display()))
        })
    }

    fn commit_revocable_with<W>(
        mut self,
        write_fn: W,
    ) -> Result<(SplitAudit, SplitLedgerCommit), String>
    where
        W: FnOnce(&mut fs::File, &[u8]) -> Result<(), String>,
    {
        if let Some(dir) = self.ledger_path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        self.entry.unix_time_s = current_unix_time_s();
        let line = serde_json::to_string(&self.entry)
            .map_err(|e| format!("Split ledger encode error: {e}"))?;
        let mut payload = String::with_capacity(line.len() + 2);
        if self.needs_leading_newline {
            payload.push('\n');
        }
        payload.push_str(&line);
        payload.push('\n');
        // Open with write(true) (not append(true)) and seek to EOF while holding the exclusive
        // ledger lock: on Windows, OpenOptions::append(true) drops FILE_WRITE_DATA so
        // File::set_len fails with ERROR_ACCESS_DENIED if a partial write must be truncated.
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&self.ledger_path)
            .map_err(|e| format!("Cannot open {}: {e}", self.ledger_path.display()))?;
        let pre_len = f
            .seek(SeekFrom::End(0))
            .map_err(|e| format!("Cannot seek {}: {e}", self.ledger_path.display()))?;
        if let Err(e) = write_fn(&mut f, payload.as_bytes()) {
            if let Err(rb_err) = f.set_len(pre_len) {
                return Err(format!(
                    "{e}; cannot roll back partial write in {} to {pre_len} bytes: {rb_err}",
                    self.ledger_path.display()
                ));
            }
            return Err(e);
        }
        Ok((
            self.audit,
            SplitLedgerCommit {
                ledger_path: self.ledger_path,
                pre_len,
                _guard: self._guard,
            },
        ))
    }
}

/// A committed-but-revocable ledger append. Holds the ledger lock, so no other audit can observe
/// the entry until this handle is dropped (final) or [`rollback`](Self::rollback) removes it.
pub struct SplitLedgerCommit {
    ledger_path: PathBuf,
    pre_len: u64,
    _guard: LedgerGuard,
}

impl SplitLedgerCommit {
    /// Removes the entry appended by the commit (truncates back to the pre-commit length).
    pub fn rollback(self) -> Result<(), String> {
        let f = fs::OpenOptions::new()
            .write(true)
            .open(&self.ledger_path)
            .map_err(|e| {
                format!(
                    "Cannot open {} for rollback: {e}",
                    self.ledger_path.display()
                )
            })?;
        f.set_len(self.pre_len)
            .map_err(|e| format!("Cannot roll back {}: {e}", self.ledger_path.display()))
    }
}

/// Evaluates dataset split separation under an exclusive cross-process lock without writing to
/// [`SPLIT_LEDGER`] yet. Call [`SplitLedgerTx::commit`] only after the caller's operation
/// succeeds; dropping the returned transaction aborts without modifying the ledger.
pub fn begin_split_audit(
    root: &Path,
    req: &SplitCheckRequest<'_>,
) -> Result<SplitLedgerTx, String> {
    let sha256 = normalize_sha256(req.sha256)?;
    let study_id = normalize_study_id(req.study_id)?;
    let explicit_cal = match req.calibration_sha256s {
        Some(list) => normalize_sha256_list(list)?,
        None => Vec::new(),
    };
    let guard = acquire_ledger_lock(root, true)?;
    let ledger_path = root.join(SPLIT_LEDGER);
    let (audit, needs_leading_newline) = audit_locked_ledger(
        &ledger_path,
        sha256.clone(),
        study_id.clone(),
        &explicit_cal,
        req,
    )?;
    let entry = SplitLedgerEntry {
        sha256,
        role: req.role,
        file_name: req.file_name.to_string(),
        study_id,
        endpoint: req.endpoint.to_string(),
        unix_time_s: 0,
    };
    Ok(SplitLedgerTx {
        ledger_path,
        needs_leading_newline,
        entry,
        audit,
        _guard: guard,
    })
}

/// Evaluates dataset split separation against the ledger (and optional `calibration_sha256s`)
/// and appends this usage to the ledger.
pub fn record_and_audit_split(
    root: &Path,
    req: &SplitCheckRequest<'_>,
) -> Result<SplitAudit, String> {
    begin_split_audit(root, req)?.commit()
}

/// Evaluates dataset split separation without writing to the ledger (used for dry-run / gate checks).
pub fn audit_split_readonly(
    root: &Path,
    req: &SplitCheckRequest<'_>,
) -> Result<SplitAudit, String> {
    let sha256 = normalize_sha256(req.sha256)?;
    let study_id = normalize_study_id(req.study_id)?;
    let explicit_cal = match req.calibration_sha256s {
        Some(list) => normalize_sha256_list(list)?,
        None => Vec::new(),
    };
    let _guard = acquire_ledger_lock(root, false)?;
    let ledger_path = root.join(SPLIT_LEDGER);
    let (audit, _) = audit_locked_ledger(&ledger_path, sha256, study_id, &explicit_cal, req)?;
    Ok(audit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SHA_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    fn tmp_root(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("df_calib_split_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn parses_turkish_and_english_roles_and_rejects_invalid() {
        for ok_cal in ["ayar", "AYAR", "Ayar", " calibration ", "FIT"] {
            assert_eq!(
                DatasetSplit::parse(ok_cal).unwrap(),
                DatasetSplit::Calibration,
                "{ok_cal}"
            );
        }
        for ok_val in [
            "sınama",
            "Sınama",
            "sinama",
            "SINAMA",
            "SİNAMA",
            "validation",
            "test",
            "holdout",
        ] {
            assert_eq!(
                DatasetSplit::parse(ok_val).unwrap(),
                DatasetSplit::Validation,
                "{ok_val}"
            );
        }
        for bad in ["", "   ", "bilinmeyen", "both", "ayar_sinama", "123"] {
            assert!(DatasetSplit::parse(bad).is_err(), "{bad}");
            let j = serde_json::json!(bad);
            assert!(serde_json::from_value::<DatasetSplit>(j).is_err(), "{bad}");
        }
    }

    #[test]
    fn detects_sha256_reuse_between_calibration_and_validation() {
        let root = tmp_root("reuse");

        // 1. File A marked as calibration ("ayar")
        let a_cal = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Calibration,
                file_name: "run1_ayar.csv",
                study_id: None,
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert_eq!(a_cal.role, DatasetSplit::Calibration);
        assert_eq!(a_cal.role_label, "ayar");
        assert!(!a_cal.independent_validation);
        assert_eq!(a_cal.validation_label, None);
        assert!(!a_cal.leakage_detected);
        assert!(a_cal.warnings.is_empty());

        // 2. Distinct file B marked as validation ("sınama") -> labelled "bağımsız sınama"
        let b_val = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_B,
                role: DatasetSplit::Validation,
                file_name: "run2_sinama.csv",
                study_id: None,
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert_eq!(b_val.role, DatasetSplit::Validation);
        assert_eq!(b_val.role_label, "sınama");
        assert!(b_val.independent_validation);
        assert_eq!(b_val.validation_label, Some(INDEPENDENT_VALIDATION_LABEL));
        assert!(!b_val.leakage_detected);
        assert!(b_val.warnings.is_empty());

        // 3. Same SHA-256 as A (under a different file name!) submitted as validation -> leakage
        let a_val = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: &SHA_A.to_uppercase(),
                role: DatasetSplit::Validation,
                file_name: "renamed_copy.csv",
                study_id: None,
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(a_val.leakage_detected);
        assert!(!a_val.independent_validation);
        assert_eq!(a_val.validation_label, None);
        assert_eq!(a_val.prior_calibration_uses, 1);
        assert!(!a_val.warnings.is_empty());
        assert!(a_val.warnings[0].contains(SHA_A));
        assert!(!a_val.warnings[0].contains(INDEPENDENT_VALIDATION_LABEL));

        // 4. Reverse order: C first in validation (clean), then in calibration (leakage),
        //    then again in validation (no longer independent).
        let c_val1 = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_C,
                role: DatasetSplit::Validation,
                file_name: "c.csv",
                study_id: None,
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(c_val1.independent_validation);
        assert_eq!(c_val1.validation_label, Some(INDEPENDENT_VALIDATION_LABEL));

        let c_cal = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_C,
                role: DatasetSplit::Calibration,
                file_name: "c.csv",
                study_id: None,
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(c_cal.leakage_detected);
        assert!(!c_cal.independent_validation);
        assert_eq!(c_cal.validation_label, None);
        assert_eq!(c_cal.prior_validation_uses, 1);
        assert!(!c_cal.warnings.is_empty());

        let c_val2 = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_C,
                role: DatasetSplit::Validation,
                file_name: "c.csv",
                study_id: None,
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(c_val2.leakage_detected);
        assert!(!c_val2.independent_validation);
        assert_eq!(c_val2.validation_label, None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn explicit_calibration_sha256s_and_synthetic_and_bad_inputs() {
        let root = tmp_root("explicit");

        // Explicit calibration_sha256s catches leakage even with an empty ledger
        let list = vec![SHA_B.to_uppercase()];
        let audit = audit_split_readonly(
            &root,
            &SplitCheckRequest {
                sha256: SHA_B,
                role: DatasetSplit::Validation,
                file_name: "b.csv",
                study_id: Some("study_1"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: Some(&list),
            },
        )
        .unwrap();
        assert!(audit.leakage_detected);
        assert!(!audit.independent_validation);
        assert_eq!(audit.validation_label, None);
        assert!(!root.join(SPLIT_LEDGER).exists(), "readonly must not write");

        // Synthetic file in validation is never labelled "bağımsız sınama"
        let syn = audit_split_readonly(
            &root,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Validation,
                file_name: "synthetic.csv",
                study_id: None,
                endpoint: "/api/user-compare",
                synthetic: true,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(!syn.leakage_detected);
        assert!(!syn.independent_validation);
        assert_eq!(syn.validation_label, None);
        assert!(!syn.warnings.is_empty());

        // Bad SHA-256 and bad study_id are rejected
        assert!(normalize_sha256("abcd").is_err());
        assert!(normalize_sha256(&"g".repeat(64)).is_err());
        assert!(normalize_study_id(Some("")).is_err());
        assert!(normalize_study_id(Some("../escape")).is_err());
        assert!(normalize_study_id(Some("a/b")).is_err());
        assert!(normalize_study_id(Some(&"x".repeat(65))).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_cross_study_calibration_reuse_and_names_prior_study() {
        let root = tmp_root("cross_study");

        // 1. Calibration under study_alpha
        let cal = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Calibration,
                file_name: "run_a.csv",
                study_id: Some("study_alpha"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(!cal.leakage_detected);
        assert!(cal.warnings.is_empty());

        // 2. Validation of the same SHA-256 under a DIFFERENT study_id -> leakage, no independent label, names study_alpha
        let val = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Validation,
                file_name: "run_a_other_study.csv",
                study_id: Some("study_beta"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(val.leakage_detected);
        assert!(!val.independent_validation);
        assert_eq!(val.validation_label, None);
        assert_eq!(val.prior_calibration_uses, 1);
        assert!(!val.warnings.is_empty());
        assert!(val.warnings[0].contains("UYARI:"));
        assert!(val.warnings[0].contains(SHA_A));
        assert!(
            val.warnings[0].contains("study_alpha"),
            "warning must name prior calibration study: {:?}",
            val.warnings
        );
        assert!(!val.warnings[0].contains(INDEPENDENT_VALIDATION_LABEL));

        // 3. Second calibration study -> validation under study_delta names both studies
        record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Calibration,
                file_name: "run_a_2.csv",
                study_id: Some("study_gamma"),
                endpoint: "/api/user-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        let val2 = audit_split_readonly(
            &root,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Validation,
                file_name: "run_a_3.csv",
                study_id: Some("study_delta"),
                endpoint: "/api/user-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(val2.leakage_detected);
        assert!(!val2.independent_validation);
        assert_eq!(val2.validation_label, None);
        assert_eq!(val2.prior_calibration_uses, 2);
        assert!(val2.warnings[0].contains("study_alpha"));
        assert!(val2.warnings[0].contains("study_gamma"));

        // 4. Reverse cross-study order: SHA_B validated in study_val_1, then calibrated in study_cal_2
        let b_val = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_B,
                role: DatasetSplit::Validation,
                file_name: "b.csv",
                study_id: Some("study_val_1"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(b_val.independent_validation);
        assert_eq!(b_val.validation_label, Some(INDEPENDENT_VALIDATION_LABEL));

        let b_cal = record_and_audit_split(
            &root,
            &SplitCheckRequest {
                sha256: SHA_B,
                role: DatasetSplit::Calibration,
                file_name: "b.csv",
                study_id: Some("study_cal_2"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(b_cal.leakage_detected);
        assert!(!b_cal.independent_validation);
        assert_eq!(b_cal.validation_label, None);
        assert!(b_cal.warnings[0].contains("study_val_1"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ledger_read_errors_fail_and_corrupt_jsonl_withholds_independent_label() {
        // 1. Directory at SPLIT_LEDGER path (non-NotFound I/O error) must return Err
        let root_dir = tmp_root("ledger_is_dir");
        fs::create_dir_all(root_dir.join(SPLIT_LEDGER)).unwrap();
        let req_a = SplitCheckRequest {
            sha256: SHA_A,
            role: DatasetSplit::Validation,
            file_name: "a.csv",
            study_id: None,
            endpoint: "/api/exp-compare",
            synthetic: false,
            calibration_sha256s: None,
        };
        assert!(audit_split_readonly(&root_dir, &req_a).is_err());
        assert!(record_and_audit_split(&root_dir, &req_a).is_err());
        let _ = fs::remove_dir_all(&root_dir);

        // 2. Invalid UTF-8 bytes in SPLIT_LEDGER (ErrorKind::InvalidData) must return Err
        let root_utf8 = tmp_root("ledger_bad_utf8");
        let ledger_utf8 = root_utf8.join(SPLIT_LEDGER);
        fs::create_dir_all(ledger_utf8.parent().unwrap()).unwrap();
        fs::write(&ledger_utf8, [0xff_u8, 0xfe, 0xfd]).unwrap();
        assert!(audit_split_readonly(&root_utf8, &req_a).is_err());
        assert!(record_and_audit_split(&root_utf8, &req_a).is_err());
        let _ = fs::remove_dir_all(&root_utf8);

        // 3. Corrupt JSONL line (without trailing newline) is not silently skipped
        let root_corrupt = tmp_root("ledger_corrupt_line");
        record_and_audit_split(
            &root_corrupt,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Calibration,
                file_name: "a.csv",
                study_id: Some("s1"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        let ledger_path = root_corrupt.join(SPLIT_LEDGER);
        let mut content = fs::read_to_string(&ledger_path).unwrap();
        content.push_str("{truncated corrupt json");
        fs::write(&ledger_path, content).unwrap();

        // Brand-new SHA_B in validation must NOT get "bağımsız sınama" and must emit a warning
        let b_val = audit_split_readonly(
            &root_corrupt,
            &SplitCheckRequest {
                sha256: SHA_B,
                role: DatasetSplit::Validation,
                file_name: "b.csv",
                study_id: Some("s1"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(!b_val.leakage_detected);
        assert!(!b_val.independent_validation);
        assert_eq!(b_val.validation_label, None);
        assert!(
            b_val
                .warnings
                .iter()
                .any(|w| w.contains("UYARI:") && w.contains("bozuk JSONL") && w.contains('2')),
            "expected corrupt JSONL warning citing line 2: {:?}",
            b_val.warnings
        );
        for w in &b_val.warnings {
            assert!(!w.contains(INDEPENDENT_VALIDATION_LABEL));
        }

        // Valid line 1 (SHA_A calibration) is still detected alongside the corrupt-line warning
        let a_val = audit_split_readonly(
            &root_corrupt,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Validation,
                file_name: "a.csv",
                study_id: Some("s1"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(a_val.leakage_detected);
        assert!(!a_val.independent_validation);
        assert_eq!(a_val.validation_label, None);
        assert!(a_val.warnings.len() >= 2);

        // Appending SHA_C calibration after a corrupt line without trailing '\n' lands on a fresh line
        record_and_audit_split(
            &root_corrupt,
            &SplitCheckRequest {
                sha256: SHA_C,
                role: DatasetSplit::Calibration,
                file_name: "c.csv",
                study_id: Some("s2"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        let c_val = audit_split_readonly(
            &root_corrupt,
            &SplitCheckRequest {
                sha256: SHA_C,
                role: DatasetSplit::Validation,
                file_name: "c.csv",
                study_id: Some("s2"),
                endpoint: "/api/exp-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(
            c_val.leakage_detected,
            "new entry appended after unterminated corrupt line must remain parseable"
        );
        assert!(!c_val.independent_validation);
        assert_eq!(c_val.validation_label, None);

        let _ = fs::remove_dir_all(&root_corrupt);
    }

    #[test]
    fn reentrant_audit_on_same_thread_errors_instead_of_deadlocking() {
        let root = tmp_root("reentrant");
        let req = SplitCheckRequest {
            sha256: SHA_A,
            role: DatasetSplit::Validation,
            file_name: "a.csv",
            study_id: Some("gd3_reentrant"),
            endpoint: "/api/test",
            synthetic: false,
            calibration_sha256s: None,
        };
        let tx = begin_split_audit(&root, &req).unwrap();
        for r in [
            audit_split_readonly(&root, &req).map(|_| ()),
            record_and_audit_split(&root, &req).map(|_| ()),
            begin_split_audit(&root, &req).map(|_| ()),
        ] {
            let e = r.unwrap_err();
            assert!(e.contains("already locked by this thread"), "{e}");
        }
        drop(tx);
        audit_split_readonly(&root, &req).unwrap();
        record_and_audit_split(&root, &req).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn revocable_commit_rollback_restores_ledger_bytes() {
        let root = tmp_root("revocable");
        let mk = |sha| SplitCheckRequest {
            sha256: sha,
            role: DatasetSplit::Validation,
            file_name: "a.csv",
            study_id: Some("gd3_rev"),
            endpoint: "/api/test",
            synthetic: false,
            calibration_sha256s: None,
        };
        record_and_audit_split(&root, &mk(SHA_A)).unwrap();
        let ledger = root.join(SPLIT_LEDGER);
        let before = std::fs::read(&ledger).unwrap();
        let (_, c) = begin_split_audit(&root, &mk(SHA_B))
            .unwrap()
            .commit_revocable()
            .unwrap();
        assert!(std::fs::read(&ledger).unwrap().len() > before.len());
        c.rollback().unwrap();
        assert_eq!(std::fs::read(&ledger).unwrap(), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn partial_write_error_in_commit_revocable_truncates_ledger_back_to_pre_len() {
        // 1. Existing ledger with one valid entry: a partial write followed by an error must
        //    truncate the file back to pre_len (including on Windows where append(true) forbids
        //    File::set_len) and leave subsequent split audits clean.
        let root = tmp_root("partial_write_rb");
        let mk = |sha| SplitCheckRequest {
            sha256: sha,
            role: DatasetSplit::Validation,
            file_name: "a.csv",
            study_id: Some("gd3_partial"),
            endpoint: "/api/test",
            synthetic: false,
            calibration_sha256s: None,
        };
        record_and_audit_split(&root, &mk(SHA_A)).unwrap();
        let ledger = root.join(SPLIT_LEDGER);
        let before = fs::read(&ledger).unwrap();

        let err = begin_split_audit(&root, &mk(SHA_B))
            .unwrap()
            .commit_revocable_with(|f, bytes| {
                let half = (bytes.len() / 2).max(1);
                f.write_all(&bytes[..half]).unwrap();
                Err("simulated partial write failure".to_string())
            })
            .err()
            .expect("simulated write failure must return Err");
        assert!(err.contains("simulated partial write failure"), "{err}");
        assert!(
            !err.contains("cannot roll back partial write"),
            "truncate rollback must succeed on the opened write handle: {err}"
        );
        assert_eq!(
            fs::read(&ledger).unwrap(),
            before,
            "partial JSONL line must be truncated away on write/flush failure"
        );
        let clean = audit_split_readonly(&root, &mk(SHA_B)).unwrap();
        assert!(clean.independent_validation);
        assert_eq!(clean.validation_label, Some(INDEPENDENT_VALIDATION_LABEL));
        assert!(clean.warnings.is_empty(), "{:?}", clean.warnings);
        let _ = fs::remove_dir_all(&root);

        // 2. Brand-new ledger (pre_len == 0): partial write failure truncates back to 0 bytes.
        let root_empty = tmp_root("partial_write_empty_rb");
        let ledger_empty = root_empty.join(SPLIT_LEDGER);
        let err_empty = begin_split_audit(&root_empty, &mk(SHA_C))
            .unwrap()
            .commit_revocable_with(|f, bytes| {
                f.write_all(&bytes[..bytes.len().min(16)]).unwrap();
                Err("simulated flush failure".to_string())
            })
            .err()
            .expect("simulated flush failure must return Err");
        assert!(err_empty.contains("simulated flush failure"), "{err_empty}");
        assert!(
            !err_empty.contains("cannot roll back partial write"),
            "truncate rollback to 0 bytes must succeed: {err_empty}"
        );
        assert!(
            fs::read(&ledger_empty).unwrap().is_empty(),
            "new ledger must be truncated back to 0 bytes after partial write failure"
        );
        let ok = record_and_audit_split(&root_empty, &mk(SHA_C)).unwrap();
        assert!(ok.independent_validation);
        assert_eq!(ok.validation_label, Some(INDEPENDENT_VALIDATION_LABEL));
        assert!(ok.warnings.is_empty(), "{:?}", ok.warnings);
        let _ = fs::remove_dir_all(&root_empty);
    }

    #[test]
    fn transaction_defers_write_until_commit_and_enforces_os_file_lock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::Duration;

        let root = tmp_root("tx_lock");
        let req_a_cal = SplitCheckRequest {
            sha256: SHA_A,
            role: DatasetSplit::Calibration,
            file_name: "a.csv",
            study_id: Some("tx_study"),
            endpoint: "/api/user-compare",
            synthetic: false,
            calibration_sha256s: None,
        };

        // 1. Dropped transaction does NOT write to SPLIT_LEDGER and holds OS lock while alive
        let tx = begin_split_audit(&root, &req_a_cal).unwrap();
        assert!(
            !root.join(SPLIT_LEDGER).exists(),
            "ledger must not be written before commit"
        );
        let probe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(SPLIT_LEDGER_LOCK))
            .unwrap();
        assert!(
            matches!(probe.try_lock(), Err(fs::TryLockError::WouldBlock)),
            "OS file lock must be held exclusively while SplitLedgerTx is active"
        );
        drop(tx);
        assert!(probe.try_lock().is_ok(), "lock must be released on drop");
        probe.unlock().unwrap();
        assert!(
            !root.join(SPLIT_LEDGER).exists(),
            "aborted transaction must never create or append to the ledger"
        );

        // SHA_A is still clean after aborted calibration
        let clean = audit_split_readonly(
            &root,
            &SplitCheckRequest {
                sha256: SHA_A,
                role: DatasetSplit::Validation,
                file_name: "a.csv",
                study_id: Some("tx_study"),
                endpoint: "/api/user-compare",
                synthetic: false,
                calibration_sha256s: None,
            },
        )
        .unwrap();
        assert!(clean.independent_validation);
        assert_eq!(clean.validation_label, Some(INDEPENDENT_VALIDATION_LABEL));

        // 2. External OS file lock blocks record_and_audit_split until released (cross-process guard)
        let ext_lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(SPLIT_LEDGER_LOCK))
            .unwrap();
        ext_lock.lock().unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let done_bg = Arc::clone(&done);
        let root_bg = root.clone();
        let worker = std::thread::spawn(move || {
            let res = record_and_audit_split(
                &root_bg,
                &SplitCheckRequest {
                    sha256: SHA_A,
                    role: DatasetSplit::Calibration,
                    file_name: "a.csv",
                    study_id: Some("tx_study"),
                    endpoint: "/api/exp-compare",
                    synthetic: false,
                    calibration_sha256s: None,
                },
            );
            done_bg.store(true, Ordering::SeqCst);
            res
        });
        std::thread::sleep(Duration::from_millis(60));
        assert!(
            !done.load(Ordering::SeqCst),
            "record_and_audit_split must wait while another process holds the OS file lock"
        );
        ext_lock.unlock().unwrap();
        drop(ext_lock);
        worker.join().unwrap().unwrap();
        assert!(done.load(Ordering::SeqCst));
        assert!(root.join(SPLIT_LEDGER).is_file());

        // 3. Concurrent writers produce exact, uncorrupted JSONL lines
        let mut handles = Vec::new();
        for tid in 0..6usize {
            let r = root.clone();
            handles.push(std::thread::spawn(move || {
                for iter in 0..5usize {
                    let digest = format!("{tid:02x}{iter:02x}{}", "0".repeat(60));
                    record_and_audit_split(
                        &r,
                        &SplitCheckRequest {
                            sha256: &digest,
                            role: DatasetSplit::Validation,
                            file_name: "concurrent.csv",
                            study_id: Some("conc_study"),
                            endpoint: "/api/exp-compare",
                            synthetic: false,
                            calibration_sha256s: None,
                        },
                    )
                    .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let text = fs::read_to_string(root.join(SPLIT_LEDGER)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 31, "1 initial + 30 concurrent ledger lines");
        for (i, line) in lines.iter().enumerate() {
            serde_json::from_str::<SplitLedgerEntry>(line)
                .unwrap_or_else(|e| panic!("corrupt line {}: {e} ({line})", i + 1));
        }

        let _ = fs::remove_dir_all(&root);
    }
}
