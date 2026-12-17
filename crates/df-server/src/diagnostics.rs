//! "Report a problem" diagnostics bundle: one local ZIP with version, build hash, recent logs
//! and the (scrubbed) project. Nothing is sent anywhere; the file stays under `diagnostics/`.

use serde_json::{json, Value};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

const MAX_LOGS: usize = 6;
const LOG_TAIL_LINES: usize = 300;
const LOG_SCAN_DEPTH: usize = 6;

/// Replaces personal path segments (`C:\Users\<n>`, `/home/<n>`, `/mnt/c/Users/<n>`), the
/// account name and the workspace root in free text.
pub fn scrub_text(s: &str, root: &Path, user: Option<&str>) -> String {
    let mut out = s.to_string();
    let root_s = root.to_string_lossy().replace("\\\\?\\", "");
    if root_s.len() > 3 {
        for form in [root_s.clone(), root_s.replace('\\', "/")] {
            out = out.replace(&form, "<root>");
        }
    }
    for marker in ["\\Users\\", "/Users/", "/home/"] {
        out = scrub_after(&out, marker);
    }
    if let Some(u) = user.filter(|u| u.len() >= 3) {
        out = out.replace(u, "<user>");
    }
    out
}

fn scrub_after(s: &str, marker: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let m = marker.to_ascii_lowercase();
    let mut out = String::new();
    let mut pos = 0;
    while let Some(i) = lower[pos..].find(&m) {
        let start = pos + i + m.len();
        out.push_str(&s[pos..start]);
        let end = s[start..]
            .find(['\\', '/', '"', '\'', ' ', '\n', '\r', ':'])
            .map_or(s.len(), |e| start + e);
        if end > start {
            out.push_str("<user>");
        }
        pos = end;
    }
    out.push_str(&s[pos..]);
    out
}

fn scrub_value(v: &mut Value, root: &Path, user: Option<&str>) {
    match v {
        Value::String(s) => *s = scrub_text(s, root, user),
        Value::Array(a) => a.iter_mut().for_each(|x| scrub_value(x, root, user)),
        Value::Object(m) => m.values_mut().for_each(|x| scrub_value(x, root, user)),
        _ => {}
    }
}

/// Scrubs a project JSON: project name/description are replaced, all strings path-scrubbed.
pub fn scrub_project(mut project: Value, root: &Path, user: Option<&str>) -> Value {
    scrub_value(&mut project, root, user);
    if let Some(o) = project.as_object_mut() {
        if o.contains_key("name") {
            o.insert("name".into(), json!("<redacted-name>"));
        }
        if o.contains_key("description") {
            o.insert("description".into(), json!(""));
        }
    }
    project
}

fn collect_logs(dir: &Path, depth: usize, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    if depth > LOG_SCAN_DEPTH {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_logs(&p, depth + 1, out);
        } else if p.extension().is_some_and(|x| x == "log") {
            if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                out.push((t, p));
            }
        }
    }
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn username() -> Option<String> {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
}

type Zw = zip::ZipWriter<Cursor<Vec<u8>>>;

fn add(zw: &mut Zw, names: &mut Vec<String>, name: &str, data: &[u8]) -> Result<(), String> {
    zw.start_file(name, SimpleFileOptions::default())
        .map_err(|e| format!("zip {name}: {e}"))?;
    zw.write_all(data).map_err(|e| format!("zip {name}: {e}"))?;
    names.push(name.to_string());
    Ok(())
}

/// Builds the ZIP bytes and the list of entry names.
pub fn build_zip(
    root: &Path,
    project: Option<Value>,
    note: &str,
    user: Option<&str>,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut zw = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut names = Vec::new();

    let manifest = json!({
        "app": "DetForge Studio",
        "version": env!("CARGO_PKG_VERSION"),
        "build_hash": env!("DF_BUILD_HASH"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "project_included": project.is_some(),
        "note": scrub_text(note, root, user),
        "privacy": "Nothing is uploaded. Personal paths, account name and project name are scrubbed.",
    });
    let m = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    add(&mut zw, &mut names, "manifest.json", m.as_bytes())?;

    if let Some(p) = project {
        let p = scrub_project(p, root, user);
        let t = serde_json::to_string_pretty(&p).map_err(|e| e.to_string())?;
        add(&mut zw, &mut names, "project.dfproj.json", t.as_bytes())?;
    }

    if let Ok(raw) = fs::read_to_string(root.join("env_profile.json")) {
        let txt = match serde_json::from_str::<Value>(&raw) {
            Ok(mut v) => {
                scrub_value(&mut v, root, user);
                serde_json::to_string_pretty(&v).unwrap_or_default()
            }
            Err(_) => scrub_text(&raw, root, user),
        };
        add(&mut zw, &mut names, "env_profile.json", txt.as_bytes())?;
    }

    let mut logs = Vec::new();
    for sub in ["cache", "runs"] {
        collect_logs(&root.join(sub), 0, &mut logs);
    }
    logs.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut any_log = false;
    for (i, (_, p)) in logs.into_iter().take(MAX_LOGS).enumerate() {
        let Ok(bytes) = fs::read(&p) else { continue };
        let txt = scrub_text(
            &tail(&String::from_utf8_lossy(&bytes), LOG_TAIL_LINES),
            root,
            user,
        );
        let fname = p.file_name().map_or("log".into(), |f| f.to_string_lossy());
        add(
            &mut zw,
            &mut names,
            &format!("logs/{i:02}_{fname}"),
            txt.as_bytes(),
        )?;
        any_log = true;
    }
    if !any_log {
        add(
            &mut zw,
            &mut names,
            "logs/README.txt",
            b"No log files found.\n",
        )?;
    }

    let cur = zw.finish().map_err(|e| format!("zip finish: {e}"))?;
    Ok((cur.into_inner(), names))
}

/// Handles `POST /api/diagnostics` `{ "project": <ProjectFile>|null, "note": "" }`.
pub fn handle(root: &Path, body: &[u8]) -> Result<Value, String> {
    let req: Value = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/diagnostics JSON: {e}"))?
    };
    let project = req.get("project").filter(|p| !p.is_null()).cloned();
    let note = req.get("note").and_then(|n| n.as_str()).unwrap_or("");
    let user = username();
    let (bytes, names) = build_zip(root, project, note, user.as_deref())?;
    let dir = root.join("diagnostics");
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create diagnostics/: {e}"))?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let file = format!("detforge-diag-{ts}.zip");
    fs::write(dir.join(&file), &bytes).map_err(|e| format!("Cannot write {file}: {e}"))?;
    Ok(json!({
        "file": format!("diagnostics/{file}"),
        "bytes": bytes.len(),
        "entries": names,
        "uploaded": false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn scrubs_paths_user_and_name() {
        let root = Path::new("C:\\Work\\proj");
        let s = scrub_text(
            "C:\\Users\\alice\\x /home/bob/y /mnt/c/Users/Carol/z C:/Work/proj/a",
            root,
            None,
        );
        assert!(!s.contains("alice") && !s.contains("bob") && !s.contains("Carol"));
        assert!(s.contains("<root>/a"));
        let p = scrub_project(
            json!({"name":"Secret","description":"d","src":"C:\\Users\\alice\\f.stl"}),
            root,
            Some("alice"),
        );
        assert_eq!(p["name"], "<redacted-name>");
        assert_eq!(p["src"], "C:\\Users\\<user>\\f.stl");
    }

    #[test]
    fn zip_has_manifest_project_and_no_personal_data() {
        let root = std::env::temp_dir().join("df_diag_test_root");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("cache/x")).unwrap();
        fs::write(
            root.join("cache/x/a.log"),
            "error at C:\\Users\\alice\\proj\\f\n",
        )
        .unwrap();
        let (bytes, names) = build_zip(
            &root,
            Some(json!({"name":"MyLab","p":"/home/alice/f"})),
            "hi",
            Some("alice"),
        )
        .unwrap();
        assert!(names.contains(&"manifest.json".to_string()));
        assert!(names.contains(&"project.dfproj.json".to_string()));
        let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut all = String::new();
        for i in 0..z.len() {
            z.by_index(i).unwrap().read_to_string(&mut all).unwrap();
        }
        assert!(!all.contains("alice") && !all.contains("MyLab"));
        assert!(all.contains(env!("DF_BUILD_HASH")));
        let _ = fs::remove_dir_all(&root);
    }
}
