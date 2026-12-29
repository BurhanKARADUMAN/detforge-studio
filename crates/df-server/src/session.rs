//! Work-session helpers: recent projects list and autosave (recovery) file.
//!
//! Both live under `library/user_projects/` (gitignored) as dot-files so they are
//! never listed as projects. Writes are atomic (temp file + rename).

use df_schema::ProjectFile;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_RECENT: usize = 10;
const RECENT_FILE: &str = ".recent.json";
const AUTOSAVE_FILE: &str = ".autosave.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecentEntry {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct AutosaveReq {
    pub project: ProjectFile,
    /// Workspace-relative path the project was loaded from / saved to, if any.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct AutosaveDisk {
    source: Option<String>,
    project: ProjectFile,
}

fn dir(root: &Path) -> PathBuf {
    root.join("library").join("user_projects")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("bad path")?;
    fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    // One name per write: two browser tabs may save at the same time
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{seq}.tmp", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("Cannot write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Cannot replace {}: {e}", path.display())
    })
}

/// Load the recent list, dropping entries whose file no longer exists.
pub fn recent_list(root: &Path) -> Vec<RecentEntry> {
    let raw = fs::read_to_string(dir(root).join(RECENT_FILE)).unwrap_or_default();
    let list: Vec<RecentEntry> = serde_json::from_str(&raw).unwrap_or_default();
    list.into_iter()
        .filter(|e| root.join(&e.path).is_file())
        .collect()
}

/// Move `path` to the front of the recent list (deduplicated, capped).
pub fn recent_touch(root: &Path, path: &str, name: &str) -> Result<(), String> {
    let path = path.trim().replace('\\', "/");
    let mut list = recent_list(root);
    list.retain(|e| e.path != path);
    list.insert(
        0,
        RecentEntry {
            path,
            name: name.to_string(),
        },
    );
    list.truncate(MAX_RECENT);
    let json = serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?;
    write_atomic(&dir(root).join(RECENT_FILE), &json)
}

pub fn autosave_write(root: &Path, req: AutosaveReq) -> Result<(), String> {
    req.project.validate()?;
    let disk = AutosaveDisk {
        source: req.source,
        project: req.project,
    };
    let json = serde_json::to_vec_pretty(&disk).map_err(|e| e.to_string())?;
    write_atomic(&dir(root).join(AUTOSAVE_FILE), &json)
}

/// Returns `{ "exists": bool, "source": .., "project": .. }`.
pub fn autosave_read(root: &Path) -> serde_json::Value {
    let raw = fs::read_to_string(dir(root).join(AUTOSAVE_FILE));
    match raw
        .ok()
        .and_then(|r| serde_json::from_str::<AutosaveDisk>(&r).ok())
    {
        Some(d) => serde_json::json!({ "exists": true, "source": d.source, "project": d.project }),
        None => serde_json::json!({ "exists": false }),
    }
}

pub fn autosave_clear(root: &Path) -> Result<(), String> {
    match fs::remove_file(dir(root).join(AUTOSAVE_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot clear autosave: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("df_session_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("examples")).unwrap();
        p
    }

    fn example() -> ProjectFile {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let raw = fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    #[test]
    fn recent_dedups_caps_and_drops_missing() {
        let root = tmp("recent");
        for i in 0..12 {
            fs::write(root.join(format!("examples/p{i}.dfproj.json")), "{}").unwrap();
            recent_touch(
                &root,
                &format!("examples/p{i}.dfproj.json"),
                &format!("P{i}"),
            )
            .unwrap();
        }
        recent_touch(&root, "examples\\p5.dfproj.json", "P5").unwrap();
        let l = recent_list(&root);
        assert_eq!(l.len(), MAX_RECENT);
        assert_eq!(l[0].path, "examples/p5.dfproj.json");
        assert_eq!(
            l.iter()
                .filter(|e| e.path.ends_with("p5.dfproj.json"))
                .count(),
            1
        );
        fs::remove_file(root.join("examples/p5.dfproj.json")).unwrap();
        assert!(recent_list(&root)
            .iter()
            .all(|e| !e.path.ends_with("/p5.dfproj.json")));
    }

    #[test]
    fn autosave_roundtrip_and_clear() {
        let root = tmp("auto");
        assert_eq!(autosave_read(&root)["exists"], false);
        autosave_write(
            &root,
            AutosaveReq {
                project: example(),
                source: Some("examples/x.dfproj.json".into()),
            },
        )
        .unwrap();
        let r = autosave_read(&root);
        assert_eq!(r["exists"], true);
        assert_eq!(r["source"], "examples/x.dfproj.json");
        autosave_clear(&root).unwrap();
        autosave_clear(&root).unwrap();
        assert_eq!(autosave_read(&root)["exists"], false);
    }
}
