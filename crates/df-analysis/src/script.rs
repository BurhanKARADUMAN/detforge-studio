//! Analysis scripts (Python or C++/ROOT) run against an archived run, inside WSL.
//!
//! Each script gets its own working directory `runs/<run_id>/analysis/<analysis_id>/`:
//! `analysis.py` or `analysis.C`, `stdout.txt`, `stderr.txt`, `progress.txt`, `out/` (results)
//! and finally `analysis.json` (the [`AnalysisRecord`]). The process runs in its own session
//! (`setsid`) under `prlimit --data` (memory) and `timeout` (wall time); cancelling or a missed
//! deadline kills the whole session from the Windows side. Environment for the script:
//! `DETFORGE_RUN_DIR` (the run, treat as read-only), `DETFORGE_OUT_DIR`, `DETFORGE_PROGRESS`,
//! `DETFORGE_RUN_ID`, plus `PYTHONPATH` / `ROOT_INCLUDE_PATH` pointing at `analysis/lib`.

use crate::archive::{new_run_id, valid_run_id};
use crate::export::run_manifest;
use df_core::wsl::{sh_quote, win_path_to_wsl};
use df_orchestrator::RunHooks;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const ANALYSIS_SCHEMA: &str = "detforge.analysis/v1";
pub const RECORD_FILE: &str = "analysis.json";
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
const POLL: Duration = Duration::from_millis(100);
/// Extra time the Windows side waits beyond the in-WSL `timeout` before killing.
const KILL_GRACE: Duration = Duration::from_secs(5);
const TAIL_BYTES: u64 = 16 * 1024;
/// Smallest memory limit: the conda Python stack (OpenBLAS buffers) needs ~300 MB of data.
pub const MIN_MEM_MB: u64 = 512;
const MAX_OUTPUT_FILES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptLang {
    Python,
    Cpp,
}

impl ScriptLang {
    pub fn file_name(self) -> &'static str {
        match self {
            ScriptLang::Python => "analysis.py",
            ScriptLang::Cpp => "analysis.C",
        }
    }
}

/// Body of `POST /api/analysis/run`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRequest {
    pub run_id: String,
    pub lang: ScriptLang,
    pub source: String,
    /// Free-text label (template name, user file name).
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub timeout_s: Option<u64>,
    #[serde(default)]
    pub mem_mb: Option<u64>,
}

/// Interpreters and limits. Read from `env_profile.json` (`analysis` block) when present.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptEnv {
    /// Python interpreter inside WSL (the `detforge` conda env).
    pub python: String,
    /// ROOT executable inside WSL.
    pub root: String,
    pub default_timeout_s: u64,
    pub max_timeout_s: u64,
    pub default_mem_mb: u64,
    pub max_mem_mb: u64,
    /// Total size allowed for `out/`.
    pub max_output_bytes: u64,
}

impl Default for ScriptEnv {
    fn default() -> Self {
        Self {
            python: "python3".to_string(),
            root: "root".to_string(),
            default_timeout_s: 300,
            max_timeout_s: 3600,
            default_mem_mb: 2048,
            max_mem_mb: 16384,
            max_output_bytes: 200 * 1024 * 1024,
        }
    }
}

impl ScriptEnv {
    /// `env_profile.json` → `analysis` object; missing file or keys keep the defaults.
    pub fn load_or_default(env_profile: &Path) -> Self {
        fs::read_to_string(env_profile)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| serde_json::from_value(v.get("analysis")?.clone()).ok())
            .unwrap_or_default()
    }
}

/// Final state of one script (`analysis.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalysisRecord {
    pub schema: String,
    pub analysis_id: String,
    pub run_id: String,
    pub lang: ScriptLang,
    pub name: String,
    pub created_unix: u64,
    /// `done`, `failed` (non-zero exit), `timeout`, `memory`, `cancelled`, `output-limit`.
    pub status: String,
    pub exit_code: Option<i32>,
    pub elapsed_ms: f64,
    pub timeout_s: u64,
    pub mem_mb: u64,
    pub outputs: Vec<OutputFile>,
    pub stdout_tail: String,
    pub stderr_tail: String,
    /// True if any file of the input run changed while the script ran.
    pub input_modified: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputFile {
    /// Relative to `out/`, `/`-separated.
    pub name: String,
    /// `image` (png/svg/jpg), `table` (csv), `text` (txt/md/log), `data` (anything else).
    pub kind: String,
    pub bytes: u64,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn analysis_dir(runs_dir: &Path, run_id: &str, analysis_id: &str) -> PathBuf {
    runs_dir.join(run_id).join("analysis").join(analysis_id)
}

/// Validates the request against `env` and returns (timeout_s, mem_mb).
pub fn check_request(
    runs_dir: &Path,
    req: &ScriptRequest,
    env: &ScriptEnv,
) -> Result<(u64, u64), String> {
    run_manifest(runs_dir, &req.run_id).map_err(|e| e.to_string())?;
    if req.source.trim().is_empty() {
        return Err("script source is empty".to_string());
    }
    if req.source.len() > MAX_SOURCE_BYTES {
        return Err(format!("script source exceeds {MAX_SOURCE_BYTES} bytes"));
    }
    let timeout = req.timeout_s.unwrap_or(env.default_timeout_s);
    if timeout == 0 || timeout > env.max_timeout_s {
        return Err(format!("timeout_s must be 1..={}", env.max_timeout_s));
    }
    let mem = req.mem_mb.unwrap_or(env.default_mem_mb);
    if !(MIN_MEM_MB..=env.max_mem_mb).contains(&mem) {
        return Err(format!("mem_mb must be {MIN_MEM_MB}..={}", env.max_mem_mb));
    }
    Ok((timeout, mem))
}

/// Reserves a fresh analysis id (creates its directory).
pub fn new_analysis_id(runs_dir: &Path, run_id: &str) -> Result<String, String> {
    if !valid_run_id(run_id) {
        return Err(format!("invalid run id '{run_id}'"));
    }
    let base = runs_dir.join(run_id).join("analysis");
    fs::create_dir_all(&base).map_err(|e| format!("Failed creating '{}': {e}", base.display()))?;
    loop {
        let id = format!("a{}", new_run_id(&base, now_unix()));
        match fs::create_dir(base.join(&id)) {
            Ok(()) => return Ok(id),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Failed creating analysis dir: {e}")),
        }
    }
}

/// (size, mtime) of every file directly listed by the run manifest, plus the manifest.
fn input_fingerprint(run_dir: &Path) -> Vec<(PathBuf, u64, Option<SystemTime>)> {
    let mut out = Vec::new();
    let mut names = vec![crate::archive::MANIFEST_FILE.to_string()];
    if let Ok(m) = crate::archive::read_manifest(run_dir) {
        names.extend(m.files.into_iter().map(|f| f.name));
    }
    for n in names {
        let p = n.split('/').fold(run_dir.to_path_buf(), |p, s| p.join(s));
        let md = fs::metadata(&p).ok();
        out.push((
            p,
            md.as_ref().map_or(0, |m| m.len()),
            md.and_then(|m| m.modified().ok()),
        ));
    }
    out
}

fn tail(path: &Path) -> String {
    let Ok(bytes) = fs::read(path) else {
        return String::new();
    };
    let start = bytes.len().saturating_sub(TAIL_BYTES as usize);
    let mut s = String::from_utf8_lossy(&bytes[start..]).into_owned();
    if start > 0 {
        s.insert_str(0, "[…]\n");
    }
    s
}

/// Last bytes of stdout and stderr of a (possibly still running) script.
pub fn log_tails(dir: &Path) -> (String, String) {
    (tail(&dir.join("stdout.txt")), tail(&dir.join("stderr.txt")))
}

fn classify(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    match ext {
        "png" | "svg" | "jpg" | "jpeg" | "gif" => "image",
        "csv" => "table",
        "txt" | "md" | "log" => "text",
        _ => "data",
    }
}

fn collect_outputs(out_dir: &Path) -> (Vec<OutputFile>, u64) {
    fn walk(dir: &Path, prefix: &str, acc: &mut Vec<OutputFile>, total: &mut u64) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                walk(&e.path(), &rel, acc, total);
            } else if md.is_file() {
                *total += md.len();
                if acc.len() < MAX_OUTPUT_FILES {
                    acc.push(OutputFile {
                        kind: classify(&name).to_string(),
                        name: rel,
                        bytes: md.len(),
                    });
                }
            }
        }
    }
    let mut acc = Vec::new();
    let mut total = 0;
    walk(out_dir, "", &mut acc, &mut total);
    (acc, total)
}

fn write_record(dir: &Path, rec: &AnalysisRecord) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(rec).map_err(|e| e.to_string())?;
    df_orchestrator::cache::atomic_write(&dir.join(RECORD_FILE), &bytes)
}

pub fn read_record(dir: &Path) -> Result<AnalysisRecord, String> {
    let text = fs::read_to_string(dir.join(RECORD_FILE))
        .map_err(|e| format!("no analysis record: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("bad analysis record: {e}"))
}

/// All finished analyses of a run, newest first.
pub fn list_records(runs_dir: &Path, run_id: &str) -> Vec<AnalysisRecord> {
    let base = runs_dir.join(run_id).join("analysis");
    let mut out: Vec<AnalysisRecord> = fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| read_record(&e.path()).ok())
        .collect();
    out.sort_by(|a, b| b.analysis_id.cmp(&a.analysis_id));
    out
}

/// Bash script run inside WSL (or a Linux host) from the analysis directory.
fn shell_script(
    lang: ScriptLang,
    env: &ScriptEnv,
    dirs: &ShellDirs,
    timeout_s: u64,
    mem_mb: u64,
) -> String {
    let q = |s: &str| sh_quote(s);
    let interp = match lang {
        ScriptLang::Python => format!("{} -u analysis.py", q(&env.python)),
        ScriptLang::Cpp => format!("{} -l -b -q analysis.C", q(&env.root)),
    };
    format!(
        "cd {wd} || exit 90\n\
         echo $$ > pid\n\
         export DETFORGE_RUN_ID={run_id} DETFORGE_RUN_DIR={run} DETFORGE_OUT_DIR={wd}/out \
         DETFORGE_PROGRESS={wd}/progress.txt PYTHONPATH={lib}/python ROOT_INCLUDE_PATH={lib}/cpp \
         MPLBACKEND=Agg PYTHONUNBUFFERED=1 PYTHONNOUSERSITE=1 \
         OPENBLAS_NUM_THREADS=2 OMP_NUM_THREADS=2 MKL_NUM_THREADS=2\n\
         exec prlimit --data={mem} -- timeout -k 5 {timeout_s} {interp} > stdout.txt 2> stderr.txt\n",
        wd = q(&dirs.work),
        run = q(&dirs.run),
        lib = q(&dirs.lib),
        run_id = q(&dirs.run_id),
        mem = mem_mb * 1024 * 1024,
    )
}

struct ShellDirs {
    work: String,
    run: String,
    lib: String,
    run_id: String,
}

fn to_shell_path(p: &Path) -> Result<String, String> {
    if cfg!(windows) {
        win_path_to_wsl(p)
    } else {
        Ok(p.display().to_string())
    }
}

fn shell_command(script: &str) -> Command {
    let mut c = if cfg!(windows) {
        let mut c = Command::new("wsl");
        c.args(["-e", "setsid", "-w", "bash", "-lc", script]);
        c
    } else {
        let mut c = Command::new("setsid");
        c.args(["-w", "bash", "-lc", script]);
        c
    };
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// Kills the whole session started by `setsid` (the PID in `pid` is the session id).
fn kill_session(child: &mut Child, pid_file: &Path) {
    for _ in 0..20 {
        if let Some(pid) = fs::read_to_string(pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            let cmd = format!("pkill -KILL -s {pid}; kill -KILL -- -{pid} 2>/dev/null; true");
            let mut c = if cfg!(windows) {
                let mut c = Command::new("wsl");
                c.args(["-e", "bash", "-c", &cmd]);
                c
            } else {
                let mut c = Command::new("bash");
                c.args(["-c", &cmd]);
                c
            };
            let _ = c.output();
            break;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        thread::sleep(POLL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn parse_progress(text: &str) -> Option<(u64, u64)> {
    let mut it = text.split_whitespace();
    let done = it.next()?.parse().ok()?;
    let total = it.next()?.parse().ok()?;
    Some((done, total))
}

/// ROOT's warning when `analysis.C` has no `analysis()` function.
const ROOT_NO_ENTRY: &str = "Failed to call `analysis()`";

fn memory_error(stderr: &str) -> bool {
    [
        "MemoryError",
        "std::bad_alloc",
        "Cannot allocate memory",
        "out of memory",
        "Memory allocation still failed",
    ]
    .iter()
    .any(|p| stderr.contains(p))
}

/// Runs a script that was reserved with [`new_analysis_id`]. Returns the record (also written
/// to `analysis.json`) for every outcome except cancellation, which is `Err("cancelled")`.
pub fn run_script(
    runs_dir: &Path,
    lib_dir: &Path,
    analysis_id: &str,
    req: &ScriptRequest,
    env: &ScriptEnv,
    hooks: &mut dyn RunHooks,
) -> Result<AnalysisRecord, String> {
    let (timeout_s, mem_mb) = check_request(runs_dir, req, env)?;
    let run_dir = runs_dir.join(&req.run_id);
    let dir = analysis_dir(runs_dir, &req.run_id, analysis_id);
    fs::create_dir_all(dir.join("out")).map_err(|e| format!("Failed creating out/: {e}"))?;
    fs::write(dir.join(req.lang.file_name()), &req.source)
        .map_err(|e| format!("Failed writing script: {e}"))?;
    let pid_file = dir.join("pid");
    let progress_file = dir.join("progress.txt");
    let _ = fs::remove_file(&pid_file);

    let dirs = ShellDirs {
        work: to_shell_path(&dir)?,
        run: to_shell_path(&run_dir)?,
        lib: to_shell_path(lib_dir)?,
        run_id: req.run_id.clone(),
    };
    let script = shell_script(req.lang, env, &dirs, timeout_s, mem_mb);
    let before = input_fingerprint(&run_dir);
    let t0 = Instant::now();
    let mut child = shell_command(&script)
        .spawn()
        .map_err(|e| format!("Failed launching WSL: {e}"))?;
    let deadline = Duration::from_secs(timeout_s) + KILL_GRACE;

    let mut status = String::new();
    let exit = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.code(),
            Ok(None) => {}
            Err(e) => {
                kill_session(&mut child, &pid_file);
                return Err(format!("Cannot poll script process: {e}"));
            }
        }
        let (done, total) = fs::read_to_string(&progress_file)
            .ok()
            .and_then(|t| parse_progress(&t))
            .unwrap_or((0, 0));
        if !hooks.progress("script", done, total) {
            kill_session(&mut child, &pid_file);
            status = "cancelled".to_string();
            break None;
        }
        if t0.elapsed() > deadline {
            kill_session(&mut child, &pid_file);
            status = "timeout".to_string();
            break None;
        }
        thread::sleep(POLL);
    };
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1e3;
    let _ = fs::remove_file(&pid_file);
    let (stdout_tail, stderr_tail) = log_tails(&dir);
    let (outputs, out_bytes) = collect_outputs(&dir.join("out"));

    let mut message = None;
    if status.is_empty() {
        status = match exit {
            Some(0) => "done",
            // GNU timeout: 124 = time limit, 137 = killed after the -k grace.
            Some(124) | Some(137) => "timeout",
            _ if memory_error(&stderr_tail) => "memory",
            _ => "failed",
        }
        .to_string();
    }
    // ROOT only warns (exit 0) when the macro lacks `analysis()` and then merely loads the file.
    if status == "done"
        && req.lang == ScriptLang::Cpp
        && (stderr_tail.contains(ROOT_NO_ENTRY) || stdout_tail.contains(ROOT_NO_ENTRY))
    {
        status = "failed".to_string();
        message = Some(
            "the macro must define void analysis() (ROOT calls the function named like the file)"
                .into(),
        );
    }
    if status == "done" && out_bytes > env.max_output_bytes {
        status = "output-limit".to_string();
        message = Some(format!(
            "out/ holds {out_bytes} bytes, more than the {}-byte limit",
            env.max_output_bytes
        ));
    }
    message = message.or_else(|| match status.as_str() {
        "timeout" => Some(format!("time limit of {timeout_s} s exceeded")),
        "memory" => Some(format!("memory limit of {mem_mb} MB exceeded")),
        "failed" => Some(format!("script exited with status {exit:?}")),
        "cancelled" => Some("cancelled".to_string()),
        _ => None,
    });
    let input_modified = input_fingerprint(&run_dir) != before;
    let rec = AnalysisRecord {
        schema: ANALYSIS_SCHEMA.to_string(),
        analysis_id: analysis_id.to_string(),
        run_id: req.run_id.clone(),
        lang: req.lang,
        name: req.name.clone(),
        created_unix: now_unix(),
        status: status.clone(),
        exit_code: exit,
        elapsed_ms,
        timeout_s,
        mem_mb,
        outputs,
        stdout_tail,
        stderr_tail,
        input_modified,
        message,
    };
    write_record(&dir, &rec)?;
    if status == "cancelled" {
        return Err("cancelled".to_string());
    }
    Ok(rec)
}

/// Path of a file inside an analysis directory, if it may be served: the script, its logs,
/// the record, or an output listed in the record.
pub fn analysis_file(
    runs_dir: &Path,
    run_id: &str,
    analysis_id: &str,
    name: &str,
) -> Option<PathBuf> {
    if !valid_run_id(run_id) || !valid_run_id(analysis_id) {
        return None;
    }
    let dir = analysis_dir(runs_dir, run_id, analysis_id);
    let fixed = [
        "analysis.py",
        "analysis.C",
        "stdout.txt",
        "stderr.txt",
        RECORD_FILE,
    ];
    let path = if fixed.contains(&name) {
        dir.join(name)
    } else {
        let rel = name.strip_prefix("out/")?;
        let rec = read_record(&dir).ok()?;
        if !rec.outputs.iter().any(|o| o.name == rel) {
            return None;
        }
        rel.split('/').fold(dir.join("out"), |p, s| p.join(s))
    };
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_limits_are_enforced() {
        let d = std::env::temp_dir().join(format!("df_script_req_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("r")).unwrap();
        let env = ScriptEnv::default();
        let mut req = ScriptRequest {
            run_id: "r".into(),
            lang: ScriptLang::Python,
            source: "print(1)".into(),
            name: String::new(),
            timeout_s: None,
            mem_mb: None,
        };
        // no manifest yet
        assert!(check_request(&d, &req, &env).is_err());
        crate::write_sweep_run(
            &d,
            "s",
            &serde_json::from_str(
                &fs::read_to_string(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../examples/lyso_sipm_tia.dfproj.json"),
                )
                .unwrap(),
            )
            .unwrap(),
            &df_orchestrator::RunOptions::default(),
            &df_orchestrator::SweepReport {
                project_name: "p".into(),
                parameter: "x".into(),
                unit: String::new(),
                transport_backend: String::new(),
                electronics_backend: String::new(),
                points: Vec::new(),
                total_elapsed_ms: 0.0,
            },
            0,
        )
        .unwrap();
        req.run_id = "s".into();
        assert_eq!(check_request(&d, &req, &env).unwrap(), (300, 2048));
        req.timeout_s = Some(0);
        assert!(check_request(&d, &req, &env).is_err());
        req.timeout_s = Some(env.max_timeout_s + 1);
        assert!(check_request(&d, &req, &env).is_err());
        req.timeout_s = Some(10);
        req.mem_mb = Some(100);
        assert!(check_request(&d, &req, &env).is_err());
        req.mem_mb = Some(512);
        req.source = " ".into();
        assert!(check_request(&d, &req, &env).is_err());
        req.source = "x".repeat(MAX_SOURCE_BYTES + 1);
        assert!(check_request(&d, &req, &env).is_err());
        req.run_id = "../s".into();
        req.source = "print(1)".into();
        assert!(check_request(&d, &req, &env).is_err());

        let a = new_analysis_id(&d, "s").unwrap();
        let b = new_analysis_id(&d, "s").unwrap();
        assert_ne!(a, b);
        assert!(valid_run_id(&a) && a.starts_with('a'));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn shell_script_quotes_and_limits() {
        let env = ScriptEnv {
            python: "/opt/env's/python".into(),
            ..ScriptEnv::default()
        };
        let dirs = ShellDirs {
            work: "/mnt/c/runs/r/analysis/a1".into(),
            run: "/mnt/c/runs/r".into(),
            lib: "/mnt/c/analysis/lib".into(),
            run_id: "r".into(),
        };
        let s = shell_script(ScriptLang::Python, &env, &dirs, 30, 512);
        assert!(s.contains("prlimit --data=536870912 -- timeout -k 5 30 "));
        assert!(s.contains(r"'/opt/env'\''s/python' -u analysis.py"));
        assert!(s.contains("DETFORGE_RUN_DIR='/mnt/c/runs/r'"));
        assert!(s.contains("PYTHONPATH='/mnt/c/analysis/lib'/python"));
        let c = shell_script(ScriptLang::Cpp, &env, &dirs, 30, 512);
        assert!(c.contains("'root' -l -b -q analysis.C"));
    }

    #[test]
    fn outputs_are_classified_and_files_whitelisted() {
        let d = std::env::temp_dir().join(format!("df_script_out_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let dir = analysis_dir(&d, "r", "a1");
        fs::create_dir_all(dir.join("out/sub")).unwrap();
        fs::write(dir.join("out/fit.png"), [1u8; 10]).unwrap();
        fs::write(dir.join("out/sub/t.csv"), "a\n1\n").unwrap();
        fs::write(dir.join("out/notes.md"), "x").unwrap();
        fs::write(dir.join("stdout.txt"), "hello").unwrap();
        fs::write(dir.join("secret"), "no").unwrap();
        let (outs, total) = collect_outputs(&dir.join("out"));
        let kinds: Vec<(&str, &str)> = outs
            .iter()
            .map(|o| (o.name.as_str(), o.kind.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("fit.png", "image"),
                ("notes.md", "text"),
                ("sub/t.csv", "table")
            ]
        );
        assert_eq!(total, 10 + 4 + 1);
        let rec = AnalysisRecord {
            schema: ANALYSIS_SCHEMA.into(),
            analysis_id: "a1".into(),
            run_id: "r".into(),
            lang: ScriptLang::Python,
            name: String::new(),
            created_unix: 0,
            status: "done".into(),
            exit_code: Some(0),
            elapsed_ms: 1.0,
            timeout_s: 1,
            mem_mb: 256,
            outputs: outs,
            stdout_tail: String::new(),
            stderr_tail: String::new(),
            input_modified: false,
            message: None,
        };
        write_record(&dir, &rec).unwrap();
        assert_eq!(list_records(&d, "r"), vec![rec]);
        assert!(analysis_file(&d, "r", "a1", "out/sub/t.csv").is_some());
        assert!(analysis_file(&d, "r", "a1", "stdout.txt").is_some());
        assert!(analysis_file(&d, "r", "a1", "secret").is_none());
        assert!(analysis_file(&d, "r", "a1", "out/../secret").is_none());
        assert!(analysis_file(&d, "r", "..", "stdout.txt").is_none());
        assert_eq!(log_tails(&dir).0, "hello");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn progress_and_memory_detection() {
        assert_eq!(parse_progress("3 10\n"), Some((3, 10)));
        assert_eq!(parse_progress("x"), None);
        assert!(memory_error("Traceback...\nMemoryError\n"));
        assert!(!memory_error("ValueError"));
    }

    /// Cancels as soon as the script reports progress.
    struct CancelOnProgress;
    impl RunHooks for CancelOnProgress {
        fn stage_done(&mut self, _: &df_orchestrator::StageRecord) -> bool {
            true
        }
        fn progress(&mut self, _: &str, done: u64, _: u64) -> bool {
            done == 0
        }
    }

    fn sweep_run(d: &Path) {
        let proj = serde_json::from_str(
            &fs::read_to_string(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../examples/lyso_sipm_tia.dfproj.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let sw = df_orchestrator::SweepReport {
            project_name: "p".into(),
            parameter: "x".into(),
            unit: String::new(),
            transport_backend: String::new(),
            electronics_backend: String::new(),
            points: Vec::new(),
            total_elapsed_ms: 0.0,
        };
        crate::write_sweep_run(d, "s", &proj, &Default::default(), &sw, 0).unwrap();
    }

    /// Needs WSL with python3, setsid, prlimit, timeout, pkill.
    #[test]
    #[ignore]
    fn real_wsl_script_done_cancel_timeout_memory() {
        let d = std::env::temp_dir().join(format!("df_script_wsl_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        sweep_run(&d);
        let lib = d.join("lib");
        let env = ScriptEnv::default();
        let mk = |src: &str, timeout: u64, mem: u64| ScriptRequest {
            run_id: "s".into(),
            lang: ScriptLang::Python,
            source: src.into(),
            name: "t".into(),
            timeout_s: Some(timeout),
            mem_mb: Some(mem),
        };
        let run = |req: &ScriptRequest, hooks: &mut dyn RunHooks| {
            let id = new_analysis_id(&d, "s").unwrap();
            (id.clone(), run_script(&d, &lib, &id, req, &env, hooks))
        };

        let ok = mk(
            "import os\nrun=os.environ['DETFORGE_RUN_DIR']\nprint(sorted(os.listdir(run)))\n\
             open(os.path.join(os.environ['DETFORGE_OUT_DIR'],'r.csv'),'w').write('a,1')\n\
             import sys; print('warn', file=sys.stderr)\n",
            60,
            1024,
        );
        let (_, r) = run(&ok, &mut ());
        let r = r.unwrap();
        assert_eq!(r.status, "done", "{r:?}");
        assert!(r.stdout_tail.contains("manifest.json"), "{r:?}");
        assert!(r.stderr_tail.contains("warn"));
        assert_eq!(r.outputs[0].name, "r.csv");
        assert!(!r.input_modified);

        let fail = mk("raise SystemExit(3)\n", 60, 1024);
        let r = run(&fail, &mut ()).1.unwrap();
        assert_eq!((r.status.as_str(), r.exit_code), ("failed", Some(3)));

        let slow = mk(
            "import os,time\nfor i in range(100):\n    \
             open(os.environ['DETFORGE_PROGRESS'],'w').write(f'{i+1} 100')\n    time.sleep(0.2)\n",
            60,
            1024,
        );
        let t0 = Instant::now();
        let (id, r) = run(&slow, &mut CancelOnProgress);
        assert_eq!(r.unwrap_err(), "cancelled");
        assert!(t0.elapsed() < Duration::from_secs(15), "{:?}", t0.elapsed());
        assert_eq!(
            read_record(&analysis_dir(&d, "s", &id)).unwrap().status,
            "cancelled"
        );
        // the killed process must be gone
        thread::sleep(Duration::from_millis(500));
        let ps = Command::new("wsl")
            .args(["-e", "bash", "-c", "pgrep -f 'time[.]sleep' || true"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&ps.stdout).trim().is_empty());

        let forever = mk("import time\nwhile True: time.sleep(1)\n", 2, 1024);
        let r = run(&forever, &mut ()).1.unwrap();
        assert_eq!(r.status, "timeout", "{r:?}");

        let hog = mk(
            "x = bytearray(1500 * 1024 * 1024)\nprint(len(x))\n",
            60,
            512,
        );
        let r = run(&hog, &mut ()).1.unwrap();
        assert_eq!(r.status, "memory", "{r:?}");
        let _ = fs::remove_dir_all(&d);
    }

    /// Needs the WSL `detforge` env (tools/setup_analysis_env.sh + probe_env.py) and ROOT.
    #[test]
    #[ignore]
    fn real_wsl_detforge_python_module_and_root_header() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let env = ScriptEnv::load_or_default(&repo.join("env_profile.json"));
        assert_ne!(env.python, "python3", "run probe_env.py first");
        let d = std::env::temp_dir().join(format!("df_script_lib_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        // A real LOD-0 study archive.
        let catalog = df_catalog::Catalog::load_from_dir(&repo.join("library")).unwrap();
        let mut proj: df_schema::ProjectFile = serde_json::from_str(
            &fs::read_to_string(repo.join("examples/lyso_sipm_tia.dfproj.json")).unwrap(),
        )
        .unwrap();
        proj.source.events = 2000;
        let opts = df_orchestrator::RunOptions {
            lod_override: Some(df_schema::FidelityLevel::Lod0),
            spice_preference: Some("behavioral".into()),
        };
        let orch = df_orchestrator::Orchestrator::new(d.join("cache"), Default::default());
        let (report, data) = orch.run_detailed(&proj, &catalog, &opts, &mut ()).unwrap();
        let input = crate::StudyRunInput {
            project: &proj,
            opts: &opts,
            report: &report,
            data: &data,
            label: "t",
        };
        crate::write_study_run(&d, "r", &input, &Default::default(), 0).unwrap();
        let lib = repo.join("analysis/lib");
        let mk = |lang, src: &str| ScriptRequest {
            run_id: "r".into(),
            lang,
            source: src.into(),
            name: "lib".into(),
            timeout_s: Some(120),
            mem_mb: None,
        };

        let py = "import detforge as df\nimport matplotlib.pyplot as plt\n\
                  run = df.load_run()\nassert run.verify() == []\nev = run.events()\n\
                  df.save_table(ev[['edep_kev','peak_mv']].describe(), 'stats', index=True)\n\
                  s = run.spectrum()\nplt.step(s.bin_center_mv, s.counts)\ndf.save_figure(name='spectrum')\n\
                  df.report('mean peak %.3f' % ev.peak_mv.mean())\ndf.progress(1, 1)\n\
                  print(len(ev), run.photopeak()['mean_mv'])\n";
        let id = new_analysis_id(&d, "r").unwrap();
        let r = run_script(&d, &lib, &id, &mk(ScriptLang::Python, py), &env, &mut ()).unwrap();
        assert_eq!(r.status, "done", "{r:?}");
        let names: Vec<&str> = r.outputs.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "report.md",
                "spectrum.png",
                "spectrum.svg",
                "stats.csv",
                "tables.json"
            ]
        );
        let first: Vec<&str> = r.stdout_tail.split_whitespace().collect();
        assert_eq!(
            first[0].parse::<usize>().unwrap(),
            data.transport.events.len()
        );
        let fit = report.analysis.mca.fit.as_ref().unwrap();
        assert_eq!(first[1].parse::<f64>().unwrap(), fit.mean_mv);

        let cpp = "#include \"detforge.h\"\nvoid analysis() {\n\
                   auto run = detforge::Run::current();\n\
                   TH1D* h = detforge::spectrum_hist(run);\n\
                   TTree* t = detforge::events_tree(run);\n\
                   TCanvas c; h->Draw(); detforge::save_canvas(&c, \"spec\");\n\
                   detforge::save_table({\"entries\", \"tree_entries\"}, {{h->GetEntries(), (double)t->GetEntries()}}, \"root_stats\");\n\
                   detforge::progress(1, 1);\n\
                   std::cout << (long)t->GetEntries() << \" \" << t->GetMaximum(\"edep_kev\") << std::endl;\n}\n";
        let id = new_analysis_id(&d, "r").unwrap();
        let r = run_script(&d, &lib, &id, &mk(ScriptLang::Cpp, cpp), &env, &mut ()).unwrap();
        assert_eq!(r.status, "done", "{r:?}");
        let names: Vec<&str> = r.outputs.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            ["root_stats.csv", "spec.png", "spec.svg", "tables.json"]
        );
        let last = r.stdout_tail.lines().last().unwrap().to_string();
        let mut it = last.split_whitespace();
        assert_eq!(
            it.next().unwrap().parse::<usize>().unwrap(),
            data.transport.events.len()
        );

        // ROOT (snap launcher, Go runtime) starts at the smallest limit and a hog hits it.
        let mut hog = mk(
            ScriptLang::Cpp,
            "void analysis() { std::vector<char> v(3000000000LL, 1); std::cout << v[9] << std::endl; }\n",
        );
        hog.mem_mb = Some(MIN_MEM_MB);
        let id = new_analysis_id(&d, "r").unwrap();
        let r = run_script(&d, &lib, &id, &hog, &env, &mut ()).unwrap();
        assert_eq!(r.status, "memory", "{r:?}");
        let id = new_analysis_id(&d, "r").unwrap();
        let noentry = mk(ScriptLang::Cpp, "void other() {}\n");
        let r = run_script(&d, &lib, &id, &noentry, &env, &mut ()).unwrap();
        assert_eq!(r.status, "failed", "{r:?}");
        assert!(r.message.as_deref().unwrap().contains("void analysis()"));
        let mut small = mk(
            ScriptLang::Python,
            "import detforge, pandas, matplotlib.pyplot\nprint('ok')\n",
        );
        small.mem_mb = Some(MIN_MEM_MB);
        let id = new_analysis_id(&d, "r").unwrap();
        let r = run_script(&d, &lib, &id, &small, &env, &mut ()).unwrap();
        assert_eq!(r.status, "done", "{r:?}");
        let _ = fs::remove_dir_all(&d);
    }
}
