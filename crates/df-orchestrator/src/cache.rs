//! Stage cache entries: `cache/<stage>/<key16>/artifact.json` plus `meta.json`.
//!
//! An entry is a hit only if `meta.json` names the full cache key and the SHA-256 of the exact
//! `artifact.json` bytes. Both files are written atomically (temp file + rename), artifact
//! first, so a crash or a concurrent reader never sees a half-written entry as valid. Anything
//! else (missing/partial meta, hash or key mismatch, unparsable artifact) is a miss and the
//! stage is recomputed.

use df_core::sha256_bytes;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const ARTIFACT_FILE: &str = "artifact.json";
pub const META_FILE: &str = "meta.json";
/// Bump when the meta layout changes; older entries then become misses.
pub const META_FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheMeta {
    pub format: u32,
    pub stage: String,
    /// Full (untruncated) cache key; the directory name is only its first 16 chars.
    pub key: String,
    pub artifact_sha256: String,
    pub artifact_bytes: u64,
    pub created_unix: u64,
    pub df_version: String,
}

/// Why an existing entry was rejected (`None` from [`read_entry`] with a reason for logs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Miss {
    Absent,
    BadMeta,
    KeyMismatch,
    HashMismatch,
    BadArtifact,
}

/// Numbers the temp files of this process: two threads that write the same entry at the
/// same time must not share one, or the first rename takes the file away from the second.
static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Writes `bytes` to `path` via a sibling temp file and rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("bad cache path '{}'", path.display()))?;
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.{}-{seq}.tmp", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("Failed writing '{}': {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed renaming into '{}': {e}", path.display())
    })
}

/// Checks meta and artifact hash without deserializing; returns the meta and artifact bytes.
fn verify_entry(dir: &Path) -> Result<(CacheMeta, Vec<u8>), Miss> {
    let meta_raw = match fs::read(dir.join(META_FILE)) {
        Ok(b) => b,
        Err(_) if !dir.join(ARTIFACT_FILE).exists() => return Err(Miss::Absent),
        Err(_) => return Err(Miss::BadMeta),
    };
    let meta: CacheMeta = serde_json::from_slice(&meta_raw).map_err(|_| Miss::BadMeta)?;
    if meta.format != META_FORMAT {
        return Err(Miss::BadMeta);
    }
    let bytes = fs::read(dir.join(ARTIFACT_FILE)).map_err(|_| Miss::HashMismatch)?;
    if bytes.len() as u64 != meta.artifact_bytes || sha256_bytes(&bytes) != meta.artifact_sha256 {
        return Err(Miss::HashMismatch);
    }
    Ok((meta, bytes))
}

pub fn read_entry<T: DeserializeOwned>(dir: &Path, key: &str) -> Result<T, Miss> {
    let (meta, bytes) = verify_entry(dir)?;
    if meta.key != key {
        return Err(Miss::KeyMismatch);
    }
    serde_json::from_slice(&bytes).map_err(|_| Miss::BadArtifact)
}

pub fn write_entry<T: Serialize>(
    dir: &Path,
    stage: &str,
    key: &str,
    val: &T,
) -> Result<(), String> {
    write_entry_bytes(dir, stage, key, &serialize_artifact(stage, val)?)
}

/// Compact JSON: pretty-printing 100k-event artifacts cost ~3x the bytes to format, hash and
/// write; readers parse either form and the key/hash contract is unchanged.
pub fn serialize_artifact<T: Serialize>(stage: &str, val: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(val).map_err(|e| format!("Failed serializing stage '{stage}': {e}"))
}

/// Hashes and writes already serialized artifact bytes plus the meta (see [`write_entry`]).
pub fn write_entry_bytes(dir: &Path, stage: &str, key: &str, bytes: &[u8]) -> Result<(), String> {
    // Remove the old meta first: if we crash between the two writes, the entry is a miss.
    let _ = fs::remove_file(dir.join(META_FILE));
    atomic_write(&dir.join(ARTIFACT_FILE), bytes)?;
    let meta = CacheMeta {
        format: META_FORMAT,
        stage: stage.to_string(),
        key: key.to_string(),
        artifact_sha256: sha256_bytes(bytes),
        artifact_bytes: bytes.len() as u64,
        created_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        df_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?;
    atomic_write(&dir.join(META_FILE), &meta_bytes)
}

// ---------------------------------------------------------------------------------------------
// Maintenance: `df-studio cache stats|prune`.

/// One `cache/<stage>/<key16>/` directory.
#[derive(Debug, Clone, Serialize)]
pub struct EntryInfo {
    pub stage: String,
    pub key16: String,
    /// Total size of every file in the entry (artifact, meta, deck/waveform side files).
    pub bytes: u64,
    /// `None` when valid, otherwise why it would be recomputed.
    pub problem: Option<String>,
    /// From meta when valid, else the directory's modification time.
    pub created_unix: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StageStats {
    pub entries: usize,
    pub invalid: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CacheStats {
    pub stages: std::collections::BTreeMap<String, StageStats>,
    pub entries: usize,
    pub invalid: usize,
    pub bytes: u64,
    /// Leftover `.*.tmp` files from interrupted writes.
    pub temp_files: usize,
}

fn is_stage_dir(name: &str) -> bool {
    let mut parts = name.splitn(2, '_');
    matches!(
        (parts.next(), parts.next()),
        (Some(n), Some(rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
            && !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    )
}

fn is_key_dir(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_temp_file(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".tmp")
}

fn dir_size_and_temps(dir: &Path) -> (u64, usize) {
    let mut bytes = 0;
    let mut temps = 0;
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                let (b, t) = dir_size_and_temps(&e.path());
                bytes += b;
                temps += t;
            } else {
                bytes += md.len();
                if is_temp_file(&e.file_name().to_string_lossy()) {
                    temps += 1;
                }
            }
        }
    }
    (bytes, temps)
}

fn mtime_unix(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Lists every entry under `cache_dir`. Only `<digit>_<name>/<16 hex>/` directories are
/// considered, so unrelated files in the cache folder are never touched by `prune`.
pub fn scan(cache_dir: &Path) -> (Vec<EntryInfo>, usize) {
    let mut out = Vec::new();
    let mut temps = 0;
    let Ok(stages) = fs::read_dir(cache_dir) else {
        return (out, 0);
    };
    for st in stages.flatten() {
        let stage = st.file_name().to_string_lossy().into_owned();
        if !is_stage_dir(&stage) || !st.path().is_dir() {
            continue;
        }
        let Ok(keys) = fs::read_dir(st.path()) else {
            continue;
        };
        for k in keys.flatten() {
            let key16 = k.file_name().to_string_lossy().into_owned();
            let dir = k.path();
            if !is_key_dir(&key16) || !dir.is_dir() {
                continue;
            }
            let (bytes, t) = dir_size_and_temps(&dir);
            temps += t;
            let (problem, created_unix) = match verify_entry(&dir) {
                Ok((meta, _)) if !meta.key.starts_with(&key16) => {
                    (Some("KeyMismatch".to_string()), mtime_unix(&dir))
                }
                Ok((meta, _)) if meta.stage != stage => {
                    (Some("StageMismatch".to_string()), mtime_unix(&dir))
                }
                Ok((meta, _)) => (None, meta.created_unix),
                Err(m) => (Some(format!("{m:?}")), mtime_unix(&dir)),
            };
            out.push(EntryInfo {
                stage: stage.clone(),
                key16,
                bytes,
                problem,
                created_unix,
            });
        }
    }
    out.sort_by(|a, b| (&a.stage, &a.key16).cmp(&(&b.stage, &b.key16)));
    (out, temps)
}

pub fn stats(cache_dir: &Path) -> CacheStats {
    let (entries, temp_files) = scan(cache_dir);
    let mut s = CacheStats {
        temp_files,
        ..Default::default()
    };
    for e in &entries {
        let st = s.stages.entry(e.stage.clone()).or_default();
        st.entries += 1;
        st.bytes += e.bytes;
        s.entries += 1;
        s.bytes += e.bytes;
        if e.problem.is_some() {
            st.invalid += 1;
            s.invalid += 1;
        }
    }
    s
}

/// Which entries `prune` removes. An entry is removed if it matches ANY selected criterion
/// (restricted to `stage` when given). With no criterion nothing is removed.
#[derive(Debug, Clone, Default)]
pub struct PruneSpec {
    pub stage: Option<String>,
    pub all: bool,
    pub invalid: bool,
    pub older_than_s: Option<u64>,
    /// Keep the newest entries whose total size fits; remove the rest (oldest first).
    pub max_bytes: Option<u64>,
    pub dry_run: bool,
}

impl PruneSpec {
    pub fn has_criterion(&self) -> bool {
        self.all || self.invalid || self.older_than_s.is_some() || self.max_bytes.is_some()
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PruneReport {
    pub removed: Vec<EntryInfo>,
    pub removed_bytes: u64,
    pub kept: usize,
    pub temp_files_removed: usize,
    pub dry_run: bool,
}

pub fn prune(cache_dir: &Path, spec: &PruneSpec, now_unix: u64) -> Result<PruneReport, String> {
    let (entries, _) = scan(cache_dir);
    let mut candidates: Vec<EntryInfo> = entries
        .into_iter()
        .filter(|e| spec.stage.as_ref().is_none_or(|s| *s == e.stage))
        .collect();
    // Newest first, so the size budget keeps recent results.
    candidates.sort_by_key(|e| std::cmp::Reverse(e.created_unix));

    let mut report = PruneReport {
        dry_run: spec.dry_run,
        ..Default::default()
    };
    if !spec.has_criterion() {
        report.kept = candidates.len();
        return Ok(report);
    }
    let mut budget_used = 0u64;
    for e in candidates {
        let too_old = spec
            .older_than_s
            .is_some_and(|age| now_unix.saturating_sub(e.created_unix) > age);
        let over_budget = spec.max_bytes.is_some_and(|max| {
            if e.problem.is_none() && budget_used + e.bytes <= max {
                budget_used += e.bytes;
                false
            } else {
                true
            }
        });
        let remove = spec.all || (spec.invalid && e.problem.is_some()) || too_old || over_budget;
        if !remove {
            report.kept += 1;
            continue;
        }
        if !spec.dry_run {
            let dir = cache_dir.join(&e.stage).join(&e.key16);
            fs::remove_dir_all(&dir)
                .map_err(|err| format!("Failed removing '{}': {err}", dir.display()))?;
        }
        report.removed_bytes += e.bytes;
        report.removed.push(e);
    }
    if !spec.dry_run {
        report.temp_files_removed = remove_temp_files(cache_dir, spec.stage.as_deref());
    }
    Ok(report)
}

/// Deletes leftover `.*.tmp` files inside kept entries.
fn remove_temp_files(cache_dir: &Path, stage: Option<&str>) -> usize {
    let mut n = 0;
    let (entries, _) = scan(cache_dir);
    for e in entries {
        if stage.is_some_and(|s| s != e.stage) {
            continue;
        }
        if let Ok(rd) = fs::read_dir(cache_dir.join(&e.stage).join(&e.key16)) {
            for f in rd.flatten() {
                if is_temp_file(&f.file_name().to_string_lossy())
                    && fs::remove_file(f.path()).is_ok()
                {
                    n += 1;
                }
            }
        }
    }
    n
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("df_cache_unit_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn parallel_writes_of_one_entry_all_succeed() {
        let dir = std::env::temp_dir().join(format!("df_cache_parallel_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("artifact.json");
        let body = vec![b'x'; 64 * 1024];
        std::thread::scope(|s| {
            let jobs: Vec<_> = (0..8)
                .map(|_| s.spawn(|| (0..40).try_for_each(|_| atomic_write(&path, &body))))
                .collect();
            for j in jobs {
                j.join().unwrap().unwrap();
            }
        });
        assert_eq!(fs::read(&path).unwrap(), body);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "temp files left");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trip_and_every_corruption_is_a_miss() {
        let d = tmp_dir("rt");
        assert_eq!(read_entry::<Vec<f64>>(&d, KEY), Err(Miss::Absent));
        write_entry(&d, "2_transport", KEY, &vec![1.0, 2.5]).unwrap();
        assert_eq!(read_entry::<Vec<f64>>(&d, KEY).unwrap(), vec![1.0, 2.5]);

        // Same 16-char prefix, different full key.
        let other = "0123456789abcdefFFFFFFFFFFFFFFFF";
        assert_eq!(read_entry::<Vec<f64>>(&d, other), Err(Miss::KeyMismatch));

        // Valid JSON, but not the bytes the meta vouches for.
        fs::write(d.join(ARTIFACT_FILE), "[1.0, 9.0]").unwrap();
        assert_eq!(read_entry::<Vec<f64>>(&d, KEY), Err(Miss::HashMismatch));

        // Truncated meta.
        write_entry(&d, "2_transport", KEY, &vec![1.0]).unwrap();
        let m = fs::read(d.join(META_FILE)).unwrap();
        fs::write(d.join(META_FILE), &m[..m.len() / 2]).unwrap();
        assert_eq!(read_entry::<Vec<f64>>(&d, KEY), Err(Miss::BadMeta));

        // Legacy entry: artifact without meta.
        fs::remove_file(d.join(META_FILE)).unwrap();
        assert_eq!(read_entry::<Vec<f64>>(&d, KEY), Err(Miss::BadMeta));

        // Hash-valid artifact that no longer matches the requested type.
        write_entry(&d, "2_transport", KEY, &"text").unwrap();
        assert_eq!(read_entry::<Vec<f64>>(&d, KEY), Err(Miss::BadArtifact));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_files() {
        let d = tmp_dir("aw");
        let p = d.join("x.json");
        atomic_write(&p, b"one").unwrap();
        atomic_write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["x.json"]);
        let _ = fs::remove_dir_all(&d);
    }

    fn seeded(name: &str) -> PathBuf {
        let d = tmp_dir(name);
        let mk = |stage: &str, key: &str, val: &[f64], created: u64| {
            let dir = d.join(stage).join(&key[..16]);
            fs::create_dir_all(&dir).unwrap();
            write_entry(&dir, stage, key, &val.to_vec()).unwrap();
            let p = dir.join(META_FILE);
            let mut m: CacheMeta = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
            m.created_unix = created;
            fs::write(&p, serde_json::to_vec(&m).unwrap()).unwrap();
        };
        mk("2_transport", "aaaaaaaaaaaaaaaa1111", &[1.0; 50], 1_000);
        mk("2_transport", "bbbbbbbbbbbbbbbb2222", &[2.0; 50], 5_000);
        mk("4_electronics", "cccccccccccccccc3333", &[3.0], 9_000);
        // Legacy entry: artifact only.
        let legacy = d.join("3_sensor").join("dddddddddddddddd");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join(ARTIFACT_FILE), "[]").unwrap();
        fs::write(legacy.join(".artifact.json.42.tmp"), "x").unwrap();
        // Things prune must never touch.
        fs::create_dir_all(d.join("2_transport").join("not-a-key")).unwrap();
        fs::write(d.join("README.txt"), "keep").unwrap();
        d
    }

    #[test]
    fn stats_counts_entries_invalid_and_temps() {
        let d = seeded("stats");
        let s = stats(&d);
        assert_eq!(s.entries, 4);
        assert_eq!(s.invalid, 1);
        assert_eq!(s.temp_files, 1);
        assert_eq!(s.stages["2_transport"].entries, 2);
        assert_eq!(s.stages["3_sensor"].invalid, 1);
        assert!(s.bytes > 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn prune_selectors_dry_run_and_safety() {
        let d = seeded("prune");
        let keys = |r: &PruneReport| {
            let mut k: Vec<String> = r.removed.iter().map(|e| e.key16[..1].to_string()).collect();
            k.sort();
            k.join("")
        };
        // No criterion: nothing happens.
        let r = prune(&d, &PruneSpec::default(), 10_000).unwrap();
        assert!(r.removed.is_empty() && r.kept == 4);

        let dry = PruneSpec {
            invalid: true,
            dry_run: true,
            ..Default::default()
        };
        assert_eq!(keys(&prune(&d, &dry, 10_000).unwrap()), "d");
        assert_eq!(stats(&d).entries, 4, "dry run must not delete");

        let old = PruneSpec {
            older_than_s: Some(6_000),
            ..Default::default()
        };
        // b is 5000 s old; legacy d is aged by its (recent) mtime, so it stays.
        assert_eq!(keys(&prune(&d, &old, 10_000).unwrap()), "a");
        let inv = PruneSpec {
            invalid: true,
            ..Default::default()
        };
        let r = prune(&d, &inv, 10_000).unwrap();
        assert_eq!(keys(&r), "d");
        assert_eq!(r.kept, 2);

        let r = prune(
            &d,
            &PruneSpec {
                all: true,
                stage: Some("4_electronics".into()),
                ..Default::default()
            },
            10_000,
        )
        .unwrap();
        assert_eq!(keys(&r), "c");
        assert_eq!(stats(&d).entries, 1);
        assert!(d.join("README.txt").is_file());
        assert!(d.join("2_transport").join("not-a-key").is_dir());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn prune_max_bytes_keeps_newest_valid_entries() {
        let d = seeded("budget");
        let sizes: std::collections::BTreeMap<String, u64> = scan(&d)
            .0
            .into_iter()
            .map(|e| (e.key16[..1].to_string(), e.bytes))
            .collect();
        // Budget fits c (newest) + b, not a.
        let spec = PruneSpec {
            max_bytes: Some(sizes["c"] + sizes["b"]),
            ..Default::default()
        };
        let r = prune(&d, &spec, 10_000).unwrap();
        let mut removed: Vec<String> = r.removed.iter().map(|e| e.key16[..1].to_string()).collect();
        removed.sort();
        assert_eq!(removed, vec!["a", "d"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn stage_and_key_dir_patterns() {
        assert!(is_stage_dir("2_transport") && is_stage_dir("10_fem_heat"));
        assert!(!is_stage_dir("transport") && !is_stage_dir("_x") && !is_stage_dir("2_"));
        assert!(
            is_key_dir("00edfd02b8fb447d")
                && !is_key_dir("00edfd02b8fb447")
                && !is_key_dir("zzzzzzzzzzzzzzzz")
        );
    }
}
