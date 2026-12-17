//! Run archive maintenance: `df-studio runs stats|prune|pin|unpin` and the server's size limit.
//!
//! Only directories whose name is a valid run id are considered, so unrelated files under
//! `runs/` are never touched. Pinned runs (a `PINNED` marker file) are never pruned.

use crate::archive::{read_manifest, valid_run_id, RunKind};
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub const PIN_FILE: &str = "PINNED";
/// Leftover `.tmp-*` build directories younger than this may still be in progress.
const TEMP_GRACE_S: u64 = 3600;

#[derive(Debug, Clone, Serialize)]
pub struct RunInfo {
    pub run_id: String,
    pub kind: Option<RunKind>,
    pub project_name: String,
    pub label: String,
    pub created_unix: u64,
    pub bytes: u64,
    pub pinned: bool,
    /// Written by a test run (label `test...`, see [`is_test_label`]), not by the user.
    pub test: bool,
    /// `None` when the manifest is valid, otherwise why not.
    pub problem: Option<String>,
    pub summary: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RunsStats {
    pub runs: usize,
    pub invalid: usize,
    pub pinned: usize,
    pub bytes: u64,
    /// Leftover `.tmp-*` directories from interrupted archive writes.
    pub temp_dirs: usize,
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            Some(if md.is_dir() {
                dir_size(&e.path())
            } else {
                md.len()
            })
        })
        .sum()
}

fn mtime_unix(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Runs written under `DF_TEST_RUN=1` (and unit-test fixtures) carry a label starting with `test`.
pub fn is_test_label(label: &str) -> bool {
    label.trim().to_ascii_lowercase().starts_with("test")
}

fn is_temp_dir(name: &str) -> bool {
    name.starts_with(".tmp-")
}

/// Every run under `runs_dir`, newest first.
pub fn scan(runs_dir: &Path) -> Vec<RunInfo> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(runs_dir) else {
        return out;
    };
    for e in rd.flatten() {
        let run_id = e.file_name().to_string_lossy().into_owned();
        let dir = e.path();
        if !valid_run_id(&run_id) || !dir.is_dir() {
            continue;
        }
        let pinned = dir.join(PIN_FILE).is_file();
        let bytes = dir_size(&dir);
        out.push(match read_manifest(&dir) {
            Ok(m) if m.run_id == run_id => RunInfo {
                test: is_test_label(&m.label),
                run_id,
                kind: Some(m.kind),
                project_name: m.project_name,
                label: m.label,
                created_unix: m.created_unix,
                bytes,
                pinned,
                problem: None,
                summary: m.summary,
            },
            other => RunInfo {
                problem: Some(match other {
                    Ok(_) => "manifest run_id does not match the directory".to_string(),
                    Err(e) => e,
                }),
                created_unix: mtime_unix(&dir),
                run_id,
                kind: None,
                project_name: String::new(),
                label: String::new(),
                test: false,
                bytes,
                pinned,
                summary: serde_json::Value::Null,
            },
        });
    }
    out.sort_by(|a, b| (b.created_unix, &b.run_id).cmp(&(a.created_unix, &a.run_id)));
    out
}

fn temp_dirs(runs_dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(rd) = fs::read_dir(runs_dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| is_temp_dir(&e.file_name().to_string_lossy()) && e.path().is_dir())
        .map(|e| e.path())
        .collect()
}

pub fn stats(runs_dir: &Path) -> RunsStats {
    let runs = scan(runs_dir);
    RunsStats {
        runs: runs.len(),
        invalid: runs.iter().filter(|r| r.problem.is_some()).count(),
        pinned: runs.iter().filter(|r| r.pinned).count(),
        bytes: runs.iter().map(|r| r.bytes).sum(),
        temp_dirs: temp_dirs(runs_dir).len(),
    }
}

/// Which runs `prune` removes: any run matching ANY selected criterion, never a pinned one.
/// With no criterion nothing is removed.
#[derive(Debug, Clone, Default)]
pub struct RunsPruneSpec {
    pub all: bool,
    pub invalid: bool,
    /// Select test runs (see [`RunInfo::test`]).
    pub tests: bool,
    pub older_than_s: Option<u64>,
    /// Keep only the newest N valid unpinned runs.
    pub keep: Option<usize>,
    /// Keep the newest valid runs whose total size (pinned runs included) fits.
    pub max_bytes: Option<u64>,
    /// Run ids treated like pinned ones (e.g. the run that was just written).
    pub protect: Vec<String>,
    pub dry_run: bool,
}

impl RunsPruneSpec {
    pub fn has_criterion(&self) -> bool {
        self.all
            || self.invalid
            || self.tests
            || self.older_than_s.is_some()
            || self.keep.is_some()
            || self.max_bytes.is_some()
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RunsPruneReport {
    pub removed: Vec<RunInfo>,
    pub removed_bytes: u64,
    pub kept: usize,
    pub temp_dirs_removed: usize,
    pub dry_run: bool,
}

pub fn prune(
    runs_dir: &Path,
    spec: &RunsPruneSpec,
    now_unix: u64,
) -> Result<RunsPruneReport, String> {
    let runs = scan(runs_dir);
    let mut report = RunsPruneReport {
        dry_run: spec.dry_run,
        ..Default::default()
    };
    if !spec.has_criterion() {
        report.kept = runs.len();
        return Ok(report);
    }
    let safe = |r: &RunInfo| r.pinned || spec.protect.contains(&r.run_id);
    let mut budget_used: u64 = runs.iter().filter(|r| safe(r)).map(|r| r.bytes).sum();
    let mut kept_valid = 0usize;
    for r in runs {
        if safe(&r) {
            report.kept += 1;
            continue;
        }
        let valid = r.problem.is_none();
        let too_old = spec
            .older_than_s
            .is_some_and(|age| now_unix.saturating_sub(r.created_unix) > age);
        let over_count = valid && spec.keep.is_some_and(|n| kept_valid >= n);
        let over_budget = valid
            && spec.max_bytes.is_some_and(|max| {
                if budget_used + r.bytes <= max {
                    budget_used += r.bytes;
                    false
                } else {
                    true
                }
            });
        let remove = spec.all
            || (spec.invalid && !valid)
            || (spec.tests && r.test)
            || too_old
            || over_count
            || over_budget;
        if !remove {
            report.kept += 1;
            kept_valid += usize::from(valid);
            continue;
        }
        if !spec.dry_run {
            let dir = runs_dir.join(&r.run_id);
            fs::remove_dir_all(&dir)
                .map_err(|e| format!("Failed removing '{}': {e}", dir.display()))?;
        }
        report.removed_bytes += r.bytes;
        report.removed.push(r);
    }
    if !spec.dry_run {
        for t in temp_dirs(runs_dir) {
            if now_unix.saturating_sub(mtime_unix(&t)) > TEMP_GRACE_S
                && fs::remove_dir_all(&t).is_ok()
            {
                report.temp_dirs_removed += 1;
            }
        }
    }
    Ok(report)
}

/// Removes the oldest unpinned runs (never `protect`) until the archive fits in `max_bytes`.
pub fn enforce_limit(
    runs_dir: &Path,
    max_bytes: u64,
    protect: Option<&str>,
    now_unix: u64,
) -> Result<RunsPruneReport, String> {
    prune(
        runs_dir,
        &RunsPruneSpec {
            max_bytes: Some(max_bytes),
            protect: protect.map(str::to_string).into_iter().collect(),
            ..Default::default()
        },
        now_unix,
    )
}

pub fn set_pinned(runs_dir: &Path, run_id: &str, pinned: bool) -> Result<(), String> {
    if !valid_run_id(run_id) {
        return Err(format!("invalid run id '{run_id}'"));
    }
    let dir = runs_dir.join(run_id);
    if !dir.join(crate::archive::MANIFEST_FILE).is_file() {
        return Err(format!("no run '{run_id}'"));
    }
    let marker = dir.join(PIN_FILE);
    if pinned {
        fs::write(&marker, b"").map_err(|e| format!("Failed pinning '{run_id}': {e}"))
    } else {
        match fs::remove_file(&marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("Failed unpinning '{run_id}': {e}"))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{RunManifest, RunOptionsInfo, MANIFEST_FILE, RUN_SCHEMA};
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("df_runs_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A run of `bytes` payload bytes created at `t`.
    fn fake_run(runs: &Path, id: &str, t: u64, bytes: usize) {
        let dir = runs.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("events.csv"), vec![b'x'; bytes]).unwrap();
        let m = RunManifest {
            schema: RUN_SCHEMA.into(),
            run_id: id.into(),
            kind: RunKind::Study,
            created_unix: t,
            df_version: String::new(),
            project_name: "p".into(),
            label: String::new(),
            options: RunOptionsInfo {
                lod: None,
                spice: None,
            },
            summary: serde_json::json!({}),
            files: Vec::new(),
            truncated: Vec::new(),
            skipped: Vec::new(),
        };
        fs::write(dir.join(MANIFEST_FILE), serde_json::to_vec(&m).unwrap()).unwrap();
    }

    fn manifest_len(runs: &Path, id: &str) -> u64 {
        fs::metadata(runs.join(id).join(MANIFEST_FILE))
            .unwrap()
            .len()
    }

    fn ids(r: &RunsPruneReport) -> Vec<&str> {
        r.removed.iter().map(|x| x.run_id.as_str()).collect()
    }

    fn seeded(name: &str) -> PathBuf {
        let d = tmp_dir(name);
        fake_run(&d, "a", 100, 1000);
        fake_run(&d, "b", 200, 1000);
        fake_run(&d, "c", 300, 1000);
        fake_run(&d, "d", 400, 1000);
        // invalid run (no manifest), an unrelated file and a temp dir
        fs::create_dir_all(d.join("broken")).unwrap();
        fs::write(d.join("README.txt"), "keep me").unwrap();
        fs::create_dir_all(d.join(".tmp-x-1")).unwrap();
        d
    }

    #[test]
    fn prune_tests_selects_only_unpinned_test_runs() {
        let d = seeded("prune-tests");
        for id in ["b", "c"] {
            let mut m = read_manifest(&d.join(id)).unwrap();
            m.label = "test".into();
            fs::write(
                d.join(id).join(MANIFEST_FILE),
                serde_json::to_vec(&m).unwrap(),
            )
            .unwrap();
        }
        set_pinned(&d, "c", true).unwrap();
        assert!(scan(&d).iter().any(|r| r.run_id == "b" && r.test));
        let spec = RunsPruneSpec {
            tests: true,
            dry_run: true,
            ..Default::default()
        };
        assert_eq!(ids(&prune(&d, &spec, 1000).unwrap()), ["b"]);
        assert!(d.join("b").exists());
        let spec = RunsPruneSpec {
            dry_run: false,
            ..spec
        };
        assert_eq!(ids(&prune(&d, &spec, 1000).unwrap()), ["b"]);
        assert!(!d.join("b").exists() && d.join("a").exists() && d.join("c").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn scan_and_stats() {
        let d = seeded("stats");
        set_pinned(&d, "a", true).unwrap();
        let runs = scan(&d);
        let order: Vec<&str> = runs.iter().map(|r| r.run_id.as_str()).collect();
        assert_eq!(order, ["broken", "d", "c", "b", "a"]);
        let s = stats(&d);
        assert_eq!((s.runs, s.invalid, s.pinned, s.temp_dirs), (5, 1, 1, 1));
        assert!(s.bytes >= 4000);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn prune_selectors_pins_and_dry_run() {
        let d = seeded("prune");
        set_pinned(&d, "a", true).unwrap();
        assert!(ids(&prune(&d, &RunsPruneSpec::default(), 1000).unwrap()).is_empty());

        let dry = RunsPruneSpec {
            all: true,
            dry_run: true,
            ..Default::default()
        };
        // "broken" has no manifest, so its mtime (now) makes it the newest.
        assert_eq!(
            ids(&prune(&d, &dry, 1000).unwrap()),
            ["broken", "d", "c", "b"]
        );
        assert_eq!(stats(&d).runs, 5, "dry run must not delete");

        let keep = RunsPruneSpec {
            keep: Some(2),
            dry_run: true,
            ..Default::default()
        };
        assert_eq!(ids(&prune(&d, &keep, 1000).unwrap()), ["b"]);

        let old = RunsPruneSpec {
            older_than_s: Some(750),
            ..Default::default()
        };
        // now=1000: b (age 800) goes; a (age 900) is pinned; c, d are younger.
        assert_eq!(ids(&prune(&d, &old, 1000).unwrap()), ["b"]);

        let inv = RunsPruneSpec {
            invalid: true,
            ..Default::default()
        };
        assert_eq!(ids(&prune(&d, &inv, 1000).unwrap()), ["broken"]);
        assert!(d.join("README.txt").exists());
        assert!(d.join("a").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn size_limit_keeps_newest_and_pinned() {
        let d = seeded("limit");
        set_pinned(&d, "a", true).unwrap();
        let run_bytes = 1000 + manifest_len(&d, "b");
        // room for the pinned run (its PINNED marker is empty) plus two more
        let r = enforce_limit(&d, 3 * run_bytes, None, 1000).unwrap();
        assert_eq!(ids(&r), ["b"]);
        assert!(d.join("a").exists() && d.join("c").exists() && d.join("d").exists());
        // limit smaller than the pinned run alone: everything unpinned goes, pinned stays
        let r = enforce_limit(&d, 10, Some("c"), 1000).unwrap();
        assert_eq!(
            ids(&r),
            ["d"],
            "the protected run survives even over the limit"
        );
        assert!(d.join("a").exists() && d.join("c").exists() && d.join("broken").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn pin_validation() {
        let d = seeded("pin");
        assert!(set_pinned(&d, "../a", true).is_err());
        assert!(set_pinned(&d, "nope", true).is_err());
        assert!(set_pinned(&d, "broken", true).is_err());
        set_pinned(&d, "c", true).unwrap();
        assert!(scan(&d).iter().any(|r| r.run_id == "c" && r.pinned));
        set_pinned(&d, "c", false).unwrap();
        set_pinned(&d, "c", false).unwrap();
        assert!(scan(&d).iter().all(|r| !r.pinned));
        let _ = fs::remove_dir_all(&d);
    }
}
