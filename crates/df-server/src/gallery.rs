//! Example gallery: `examples/gallery.json` lists one-click examples.
//!
//! `kind: "dfproj"` entries run a project file from `examples/` through the study job API;
//! `kind: "coinc"` entries post `args` to `POST /api/coinc`; `kind: "pcb-sim"` entries open a
//! built-in board with the inputs of the board simulation and run the solvers in `args.run`; `status: "blocked"` entries are
//! listed but cannot run (they name the missing components in `requires`).
use serde_json::Value;
use std::path::Path;

fn is_safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn text<'a>(e: &'a Value, key: &str) -> Option<&'a str> {
    e.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

/// Reads and checks the manifest. Returns `{schema, entries}`; the first problem is an error.
pub fn gallery_json(root: &Path) -> Result<Value, String> {
    let path = root.join("examples").join("gallery.json");
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let v: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid gallery.json: {e}"))?;
    if v.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err("gallery.json: unsupported schema (expected 1)".into());
    }
    let entries = v
        .get("entries")
        .and_then(Value::as_array)
        .ok_or("gallery.json: 'entries' must be an array")?;
    let catalog = crate::load_catalog_cached(root)?;
    let mut seen = std::collections::BTreeSet::new();
    for e in entries {
        let id = text(e, "id").ok_or("gallery.json: entry without id")?;
        if !is_safe_id(id) || !seen.insert(id.to_string()) {
            return Err(format!("gallery.json: bad or duplicate id '{id}'"));
        }
        for k in ["title_tr", "title_en"] {
            text(e, k).ok_or_else(|| format!("gallery.json: '{id}' needs {k}"))?;
        }
        match text(e, "status") {
            Some("ok") => match text(e, "kind") {
                Some("dfproj") => {
                    let p = text(e, "project")
                        .ok_or_else(|| format!("gallery.json: '{id}' needs project"))?;
                    if !p.ends_with(".dfproj.json")
                        || p.contains(['/', '\\', ':'])
                        || p.contains("..")
                    {
                        return Err(format!("gallery.json: '{id}' has unsafe project name"));
                    }
                    if !root.join("examples").join(p).is_file() {
                        return Err(format!("gallery.json: '{id}' project '{p}' not found"));
                    }
                }
                Some("coinc") => {
                    if e.get("args").and_then(|a| a.get("mode")).is_none() {
                        return Err(format!("gallery.json: '{id}' needs args.mode"));
                    }
                }
                Some("pcb-sim") => {
                    let a = e.get("args");
                    let ok = a.and_then(|a| text(a, "board")).is_some()
                        && a.and_then(|a| a.get("simulation"))
                            .is_some_and(Value::is_object)
                        && a.and_then(|a| a.get("run"))
                            .and_then(Value::as_array)
                            .is_some_and(|r| !r.is_empty());
                    if !ok {
                        return Err(format!(
                            "gallery.json: '{id}' needs args.board, args.simulation and args.run"
                        ));
                    }
                }
                _ => return Err(format!("gallery.json: '{id}' has unknown kind")),
            },
            Some("blocked") => {
                text(e, "blocked_reason_tr")
                    .zip(text(e, "blocked_reason_en"))
                    .ok_or_else(|| format!("gallery.json: '{id}' needs blocked_reason_tr/en"))?;
                let req = e
                    .get("requires")
                    .and_then(Value::as_array)
                    .filter(|a| !a.is_empty())
                    .ok_or_else(|| format!("gallery.json: '{id}' needs requires"))?;
                for r in req.iter().filter_map(Value::as_str) {
                    if catalog.get(r).is_ok() {
                        return Err(format!(
                            "gallery.json: '{id}' is blocked but '{r}' now exists; unblock the entry"
                        ));
                    }
                }
            }
            _ => return Err(format!("gallery.json: '{id}' has unknown status")),
        }
    }
    Ok(v)
}
