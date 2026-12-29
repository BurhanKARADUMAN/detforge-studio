//! Embeds the git commit hash (`DF_BUILD_HASH`) so diagnostics can identify the build.
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn collect(
    dir: &std::path::Path,
    base: &std::path::Path,
    dirs: &mut Vec<String>,
    out: &mut Vec<(String, String)>,
) {
    if let Ok(rel) = dir.strip_prefix(base) {
        let rel = rel.to_string_lossy().replace('\\', "/");
        dirs.push(rel);
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect(&p, base, dirs, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            let abs = p.to_string_lossy().replace('\\', "/");
            out.push((rel, abs));
        }
    }
}

/// Generates `$OUT_DIR/embedded_ui.rs`: a `(path, bytes)` table of every `ui/` file.
fn embed_ui() {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ui = manifest.join("../../ui");
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    collect(&ui, &ui, &mut dirs, &mut files);
    let mut src = String::from("pub static EMBEDDED_UI: &[(&str, &[u8])] = &[\n");
    for (rel, abs) in &files {
        src.push_str(&format!("    ({rel:?}, include_bytes!({abs:?})),\n"));
    }
    src.push_str("];\n");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("embedded_ui.rs");
    std::fs::write(out, src).expect("write embedded_ui.rs");
    for d in &dirs {
        if d.is_empty() {
            println!("cargo:rerun-if-changed=../../ui");
        } else {
            println!("cargo:rerun-if-changed=../../ui/{d}");
        }
    }
    for (rel, _) in &files {
        println!("cargo:rerun-if-changed=../../ui/{rel}");
    }
}

fn main() {
    embed_ui();
    let hash = git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=DF_BUILD_HASH={hash}");
    // Works for plain checkouts and worktrees (where `.git` is a file).
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
    if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
        if let Some(p) = git(&["rev-parse", "--git-path", &r]) {
            println!("cargo:rerun-if-changed={p}");
        }
    }
}
