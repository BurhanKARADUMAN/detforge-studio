//! Live check of the WSL analysis environment (`GET /api/analysis/env/check`): runs the
//! configured interpreters once and reports what is missing, so the UI can show a precise
//! fix instead of "not configured".
use crate::script::ScriptEnv;
use serde::Serialize;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Python modules the built-in templates import.
pub const REQUIRED_MODULES: [&str; 4] = ["numpy", "scipy", "pandas", "matplotlib"];
/// Installs the conda env, then refreshes `env_profile.json` (run from the repo root).
pub const SETUP_COMMANDS: [&str; 2] = [
    "wsl -e bash tools/setup_analysis_env.sh",
    "py tools/probe_env.py",
];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EnvCheck {
    /// `env_profile.json` names a dedicated interpreter (probe_env.py has run).
    pub configured: bool,
    pub python: String,
    /// The interpreter started and printed its version.
    pub python_ok: bool,
    pub python_version: Option<String>,
    /// Required modules that failed to import (all of them when Python did not start).
    pub missing_modules: Vec<String>,
    pub root_ok: bool,
    pub root_version: Option<String>,
    /// Python templates can run: interpreter up and nothing missing.
    pub ready: bool,
    pub setup_commands: Vec<String>,
    /// Short reason when not ready (stderr tail or timeout).
    pub detail: Option<String>,
}

/// Python snippet: prints `PY <version>` then `MISSING <space-separated modules>`.
fn python_probe() -> String {
    let mods = REQUIRED_MODULES
        .iter()
        .map(|m| format!("'{m}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "import sys, importlib.util as u; print('PY', sys.version.split()[0]); \
         print('MISSING', ' '.join(m for m in [{mods}] if u.find_spec(m) is None))"
    )
}

/// Parses the output of [`python_probe`]; `None` when the interpreter did not answer.
pub fn parse_python_probe(stdout: &str) -> Option<(String, Vec<String>)> {
    let version = stdout
        .lines()
        .find_map(|l| l.strip_prefix("PY "))?
        .trim()
        .to_string();
    let missing = stdout
        .lines()
        .find_map(|l| l.strip_prefix("MISSING"))
        .map(|m| m.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    Some((version, missing))
}

/// Runs `script` in bash (inside WSL on Windows) with a deadline; (exit ok, stdout, stderr).
fn run_bash(script: &str, timeout: Duration) -> Result<(bool, String, String), String> {
    let mut c = if cfg!(windows) {
        let mut c = Command::new("wsl");
        c.args(["-e", "bash", "-lc", script]);
        c
    } else {
        let mut c = Command::new("bash");
        c.args(["-lc", script]);
        c
    };
    let mut child = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start bash: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer within {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn tail(s: &str, n: usize) -> String {
    let t = s.trim();
    let start = t.char_indices().rev().nth(n).map_or(0, |(i, _)| i);
    t[start..].to_string()
}

/// Starts the configured Python and ROOT once (each bounded by `timeout`).
pub fn check(env: &ScriptEnv, timeout: Duration) -> EnvCheck {
    let q = df_core::wsl::sh_quote;
    let mut detail = None;
    let (python_ok, python_version, missing_modules) = match run_bash(
        &format!("{} -c {}", q(&env.python), q(&python_probe())),
        timeout,
    ) {
        Ok((_, stdout, stderr)) => match parse_python_probe(&stdout) {
            Some((v, missing)) => (true, Some(v), missing),
            None => {
                detail = Some(tail(&stderr, 300));
                (false, None, all_modules())
            }
        },
        Err(e) => {
            detail = Some(e);
            (false, None, all_modules())
        }
    };
    let (root_ok, root_version) = match run_bash(&format!("{} --version", q(&env.root)), timeout) {
        Ok((true, stdout, _)) if !stdout.trim().is_empty() => (true, Some(tail(&stdout, 80))),
        _ => (false, None),
    };
    let ready = python_ok && missing_modules.is_empty();
    if python_ok && !ready {
        detail = Some(format!(
            "missing Python modules: {}",
            missing_modules.join(", ")
        ));
    }
    EnvCheck {
        configured: env.python != "python3",
        python: env.python.clone(),
        python_ok,
        python_version,
        missing_modules,
        root_ok,
        root_version,
        ready,
        setup_commands: SETUP_COMMANDS.iter().map(|s| s.to_string()).collect(),
        detail,
    }
}

fn all_modules() -> Vec<String> {
    REQUIRED_MODULES.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_probe_output() {
        let (v, m) = parse_python_probe("PY 3.12.3\nMISSING matplotlib scipy\n").unwrap();
        assert_eq!(v, "3.12.3");
        assert_eq!(m, ["matplotlib", "scipy"]);
        let (_, m) = parse_python_probe("PY 3.12.3\nMISSING \n").unwrap();
        assert!(m.is_empty());
        assert!(parse_python_probe("bash: python9: command not found").is_none());
    }

    #[test]
    fn probe_lists_every_required_module() {
        let p = python_probe();
        for m in REQUIRED_MODULES {
            assert!(p.contains(&format!("'{m}'")), "{p}");
        }
    }

    #[test]
    fn missing_interpreter_is_not_ready() {
        let env = ScriptEnv {
            python: "/nonexistent/detforge-python".into(),
            root: "/nonexistent/root".into(),
            ..ScriptEnv::default()
        };
        let c = check(&env, Duration::from_secs(30));
        assert!(!c.python_ok && !c.ready && !c.root_ok);
        assert_eq!(c.missing_modules.len(), REQUIRED_MODULES.len());
        assert_eq!(c.setup_commands.len(), 2);
    }
}
