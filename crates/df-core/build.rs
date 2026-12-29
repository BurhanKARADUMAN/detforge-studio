//! Embeds the short git commit hash (or "unknown") as `DF_BUILD_HASH`. No dependencies.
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

fn main() {
    let hash = git(&["rev-parse", "--short=10", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=DF_BUILD_HASH={hash}");
    println!("cargo:rerun-if-changed=build.rs");
    // HEAD alone only names the branch, so a merge or commit left the old hash in the binary.
    // The reflog of HEAD changes on every commit, merge and checkout, also in worktrees and with packed refs.
    for p in ["HEAD", "logs/HEAD"] {
        if let Some(p) = git(&["rev-parse", "--git-path", p]) {
            if std::path::Path::new(&p).exists() {
                println!("cargo:rerun-if-changed={p}");
            }
        }
    }
}
