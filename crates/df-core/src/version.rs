//! Build/version info and CHANGELOG parsing ("Yenilikler" panel, `--version`).

use serde_json::{json, Value};

/// Crate version of the workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Short git commit hash at build time, or "unknown" when git was unavailable.
pub const BUILD_HASH: &str = env!("DF_BUILD_HASH");

/// One `## [x.y.z] - date` section of CHANGELOG.md.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangelogEntry {
    pub version: String,
    pub date: String,
    pub body: String,
}

/// Parses Keep-a-Changelog text; returns at most `max` sections (file order, newest first).
pub fn parse_changelog(text: &str, max: usize) -> Vec<ChangelogEntry> {
    let mut out: Vec<ChangelogEntry> = Vec::new();
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## [") {
            if out.len() >= max {
                break;
            }
            let (ver, rest) = h.split_once(']').unwrap_or((h, ""));
            let date = rest.trim().trim_start_matches('-').trim().to_string();
            out.push(ChangelogEntry {
                version: ver.to_string(),
                date,
                body: String::new(),
            });
        } else if let Some(e) = out.last_mut() {
            e.body.push_str(line);
            e.body.push('\n');
        }
    }
    for e in &mut out {
        e.body = e.body.trim().to_string();
    }
    out
}

/// One-line `--version` text.
pub fn version_line() -> String {
    format!("DetForge Studio v{VERSION} (build {BUILD_HASH})")
}

/// JSON for `/api/version`.
pub fn version_json(changelog_text: Option<&str>, max: usize) -> Value {
    let entries: Vec<Value> = changelog_text
        .map(|t| parse_changelog(t, max))
        .unwrap_or_default()
        .into_iter()
        .map(|e| json!({"version": e.version, "date": e.date, "body": e.body}))
        .collect();
    json!({"version": VERSION, "build": BUILD_HASH,
           "changelog_available": !entries.is_empty(), "changelog": entries})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections() {
        let t = "# Changelog\n\n## [Unreleased]\n\n## [0.2.0] - 2026-01-02\nA\n- x\n\n## [0.1.0] - 2025-01-01\nB\n";
        let v = parse_changelog(t, 10);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].version, "Unreleased");
        assert_eq!(v[1].date, "2026-01-02");
        assert_eq!(v[1].body, "A\n- x");
        assert_eq!(parse_changelog(t, 2).len(), 2);
        assert!(parse_changelog("", 3).is_empty());
    }

    #[test]
    fn build_hash_nonempty_and_line() {
        assert!(!BUILD_HASH.is_empty());
        assert!(version_line().contains(VERSION));
    }
}
