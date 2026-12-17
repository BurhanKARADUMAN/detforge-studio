//! `.dfproj.json` schema versioning and migration.
//!
//! Version tag: `detforge.studio.project/v<N>`. A missing tag is treated as v0 (pre-versioning).
//! Older files are upgraded step by step; newer files are rejected with a clear error.

use crate::ProjectFile;
use df_core::{DfError, ErrorKind};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const SCHEMA_PREFIX: &str = "detforge.studio.project/v";
/// Highest schema version this build understands.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

pub fn schema_tag(version: u32) -> String {
    format!("{SCHEMA_PREFIX}{version}")
}

/// Parse `detforge.studio.project/vN`.
pub fn parse_schema_version(tag: &str) -> Option<u32> {
    tag.strip_prefix(SCHEMA_PREFIX)?.parse().ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub from: u32,
    pub to: u32,
}

impl MigrationReport {
    pub fn migrated(&self) -> bool {
        self.from != self.to
    }
}

/// One upgrade step `from -> from+1`.
fn step(from: u32, v: &mut Value) {
    match from {
        // v0 (no schema_version) -> v1: stamp the tag; field layout is identical.
        0 => {}
        _ => unreachable!("no migration step from v{from}"),
    }
    v["schema_version"] = Value::String(schema_tag(from + 1));
}

/// Upgrade a project JSON value in place to [`CURRENT_SCHEMA_VERSION`].
pub fn migrate_value(v: &mut Value) -> Result<MigrationReport, DfError> {
    let obj = v
        .as_object()
        .ok_or_else(|| DfError::invalid("schema_version", "project file must be a JSON object"))?;
    let from = match obj.get("schema_version") {
        None | Some(Value::Null) => 0,
        Some(Value::String(s)) => parse_schema_version(s).ok_or_else(|| {
            DfError::invalid(
                "schema_version",
                format!("unrecognized schema_version '{s}' (expected '{SCHEMA_PREFIX}N')"),
            )
        })?,
        Some(other) => {
            return Err(DfError::invalid(
                "schema_version",
                format!("schema_version must be a string, got {other}"),
            ))
        }
    };
    if from > CURRENT_SCHEMA_VERSION {
        return Err(DfError::invalid(
            "schema_version",
            format!(
                "project uses schema v{from}, but this DetForge build only supports up to v{CURRENT_SCHEMA_VERSION}. \
                 Update DetForge to open this project (the file was not modified)."
            ),
        ));
    }
    let mut cur = from;
    while cur < CURRENT_SCHEMA_VERSION {
        step(cur, v);
        cur += 1;
    }
    Ok(MigrationReport {
        from,
        to: CURRENT_SCHEMA_VERSION,
    })
}

/// Parse project text, migrating older versions. Does not touch the disk.
pub fn parse_project(text: &str) -> Result<(ProjectFile, MigrationReport), DfError> {
    let mut v: Value = serde_json::from_str(text)
        .map_err(|e| DfError::invalid("$", format!("Invalid project JSON: {e}")))?;
    let report = migrate_value(&mut v)?;
    let proj = serde_json::from_value(v).map_err(|e| {
        let msg = e.to_string();
        DfError::invalid(
            serde_error_path(&msg),
            format!("Invalid project JSON: {msg}"),
        )
    })?;
    Ok((proj, report))
}

/// Best-effort field name from a serde message (``missing field `x` ``, ``unknown field `x` ``).
/// Falls back to `$` (document root) so the error contract always carries a path.
fn serde_error_path(msg: &str) -> String {
    for pre in ["missing field `", "unknown field `"] {
        if let Some(rest) = msg.split(pre).nth(1) {
            if let Some(name) = rest.split('`').next().filter(|n| !n.is_empty()) {
                return name.to_string();
            }
        }
    }
    "$".to_string()
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    let first = path.with_file_name(&name);
    if !first.exists() {
        return first;
    }
    (1..)
        .map(|i| {
            let mut n = name.clone();
            n.push(format!(".{i}"));
            path.with_file_name(n)
        })
        .find(|p| !p.exists())
        .unwrap()
}

/// Load a project file; if it is older than the current schema, back it up as `<file>.bak`
/// (never overwriting an existing backup) and rewrite it upgraded. Returns the backup path if any.
pub fn load_project_file(path: &Path) -> Result<(ProjectFile, Option<PathBuf>), DfError> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        let kind = if e.kind() == std::io::ErrorKind::NotFound {
            ErrorKind::NotFound
        } else {
            ErrorKind::Failed
        };
        DfError::new(kind, format!("Cannot read '{}': {e}", path.display()))
    })?;
    let mut v: Value = serde_json::from_str(&raw).map_err(|e| {
        DfError::invalid(
            "",
            format!("Invalid project JSON '{}': {e}", path.display()),
        )
    })?;
    let report = migrate_value(&mut v)?;
    let mut bak = None;
    if report.migrated() {
        let b = backup_path(path);
        let fail = |what: &str, e: std::io::Error| {
            DfError::new(
                ErrorKind::Failed,
                format!("{what} '{}': {e}", path.display()),
            )
        };
        std::fs::write(&b, &raw).map_err(|e| fail("Cannot write backup for", e))?;
        let mut out = serde_json::to_string_pretty(&v).unwrap();
        out.push('\n');
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, out)
            .and_then(|_| std::fs::rename(&tmp, path))
            .map_err(|e| fail("Cannot write upgraded", e))?;
        bak = Some(b);
    }
    let proj = serde_json::from_value(v).map_err(|e| {
        DfError::invalid(
            "",
            format!("Invalid project JSON '{}': {e}", path.display()),
        )
    })?;
    Ok((proj, bak))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("df_migrate_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn example_files() -> Vec<PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(root().join("examples"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.to_string_lossy().ends_with(".dfproj.json"))
            .collect();
        v.sort();
        assert!(!v.is_empty());
        v
    }

    #[test]
    fn version_tag_roundtrip() {
        assert_eq!(parse_schema_version(&schema_tag(7)), Some(7));
        assert_eq!(parse_schema_version("foo/v1"), None);
        assert_eq!(parse_schema_version("detforge.studio.project/vx"), None);
    }

    #[test]
    fn every_example_is_current_and_parses_without_migration() {
        for p in example_files() {
            let text = std::fs::read_to_string(&p).unwrap();
            let (proj, rep) = parse_project(&text).unwrap_or_else(|e| panic!("{p:?}: {e:?}"));
            assert!(!rep.migrated(), "{p:?} is not at current schema");
            assert_eq!(proj.schema_version, schema_tag(CURRENT_SCHEMA_VERSION));
        }
    }

    #[test]
    fn every_example_migrates_from_v0_with_backup_and_same_content() {
        let dir = tmpdir("v0");
        for p in example_files() {
            let text = std::fs::read_to_string(&p).unwrap();
            let (expected, _) = parse_project(&text).unwrap();
            let mut v: Value = serde_json::from_str(&text).unwrap();
            v.as_object_mut().unwrap().remove("schema_version");
            let old = serde_json::to_string_pretty(&v).unwrap();
            let dst = dir.join(p.file_name().unwrap());
            std::fs::write(&dst, &old).unwrap();

            let (got, bak) = load_project_file(&dst).unwrap();
            let bak = bak.expect("backup expected");
            assert_eq!(std::fs::read_to_string(&bak).unwrap(), old);
            assert_eq!(got.schema_version, schema_tag(CURRENT_SCHEMA_VERSION));
            assert_eq!(
                serde_json::to_value(&got).unwrap(),
                serde_json::to_value(&expected).unwrap(),
                "{p:?}"
            );
            // File on disk is now current; second load does not migrate or back up again.
            let (_, bak2) = load_project_file(&dst).unwrap();
            assert!(bak2.is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_backup_is_never_overwritten() {
        let dir = tmpdir("bak");
        let p = example_files().remove(0);
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("schema_version");
        let dst = dir.join("a.dfproj.json");
        std::fs::write(&dst, serde_json::to_string(&v).unwrap()).unwrap();
        std::fs::write(dir.join("a.dfproj.json.bak"), "KEEP").unwrap();
        let (_, bak) = load_project_file(&dst).unwrap();
        assert!(bak.unwrap().to_string_lossy().ends_with(".bak.1"));
        assert_eq!(
            std::fs::read_to_string(dir.join("a.dfproj.json.bak")).unwrap(),
            "KEEP"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn newer_version_gives_clear_error_and_file_untouched() {
        let dir = tmpdir("new");
        let p = example_files().remove(0);
        let text = std::fs::read_to_string(&p).unwrap().replace(
            &schema_tag(CURRENT_SCHEMA_VERSION),
            &schema_tag(CURRENT_SCHEMA_VERSION + 1),
        );
        let dst = dir.join("n.dfproj.json");
        std::fs::write(&dst, &text).unwrap();
        let err = load_project_file(&dst).unwrap_err();
        let msg = format!("{err:?}");
        assert!(msg.contains("only supports up to"), "{msg}");
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), text);
        assert!(!dir.join("n.dfproj.json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn garbage_versions_rejected() {
        for bad in [
            r#"{"schema_version":"nope"}"#,
            r#"{"schema_version":3}"#,
            "[]",
        ] {
            assert!(parse_project(bad).is_err(), "{bad}");
        }
    }
}
