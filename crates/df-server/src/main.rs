//! Local HTTP API + static workbench page. Binds to 127.0.0.1 only, no auth (local tool).
mod benchboard;
mod jobs;
mod memguard;
#[cfg(test)]
mod smoke_tests;

use df_analysis::script::{ScriptEnv, ScriptRequest};
use df_analysis::ArchiveConfig;
use df_catalog::Catalog;
use df_core::{error_body, DfError, ErrorKind};
use df_orchestrator::{HardwareSummary, Orchestrator, RunHooks, RunOptions};
use df_schema::{FidelityLevel, ProjectFile};
use jobs::{JobConfig, JobManager, PayloadRunner, Runner, FEM_STAGES};
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use tiny_http::{Header, Method, Response, Server};

struct Reply {
    code: u16,
    ctype: &'static str,
    body: Vec<u8>,
    /// Stream this file instead of `body` (large run files, zips).
    file: Option<FileBody>,
    /// `Content-Disposition: attachment; filename=...`
    attachment: Option<String>,
}

struct FileBody {
    path: PathBuf,
    /// Remove the file after it was sent (temporary zips).
    delete_after: bool,
}

/// Run files may come from user scripts or external data: never let them run script in
/// this origin (e.g. an SVG opened directly).
const SANDBOX_CSP: &str =
    "sandbox; default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'";

fn jr(code: u16, v: Value) -> Reply {
    Reply {
        code,
        ctype: "application/json",
        body: v.to_string().into_bytes(),
        file: None,
        attachment: None,
    }
}

fn file_reply(
    path: PathBuf,
    ctype: &'static str,
    delete_after: bool,
    name: Option<String>,
) -> Reply {
    Reply {
        code: 200,
        ctype,
        body: Vec::new(),
        file: Some(FileBody { path, delete_after }),
        attachment: name,
    }
}

/// See [`df_server::local_guard`] (shared with the legacy `df-studio serve`).
fn local_guard(
    method: &Method,
    host: Option<&str>,
    origin: Option<&str>,
    port: u16,
) -> Result<(), String> {
    df_server::local_guard(method.as_str(), host, origin, port)
}

static EXPORT_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn lookup_err(e: df_analysis::export::LookupError) -> Reply {
    use df_analysis::export::LookupError;
    match e {
        LookupError::BadRunId => er(400, e),
        _ => er(404, e),
    }
}

/// `/api/run/{id}/analysis/{aid}[/log|/file/<name>|/export.zip]`.
fn analysis_reply(runs_dir: &Path, run_id: &str, rest: &str) -> Reply {
    use df_analysis::script;
    let (aid, sub) = rest.split_once('/').unwrap_or((rest, ""));
    if !df_analysis::valid_run_id(run_id) || !df_analysis::valid_run_id(aid) {
        return er(400, "invalid run or analysis id");
    }
    let dir = script::analysis_dir(runs_dir, run_id, aid);
    if !dir.is_dir() {
        return er(404, "no such analysis");
    }
    match sub {
        "" => match script::read_record(&dir) {
            Ok(rec) => jr(200, json!(rec)),
            // Reserved or still running: no record yet.
            Err(_) => jr(
                200,
                json!({ "analysis_id": aid, "run_id": run_id, "status": "running" }),
            ),
        },
        "log" => {
            let (stdout, stderr) = script::log_tails(&dir);
            jr(200, json!({ "stdout": stdout, "stderr": stderr }))
        }
        "export.zip" => {
            let n = EXPORT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = runs_dir.join(format!(
                ".export-{run_id}-{aid}-{}-{n}.zip",
                std::process::id()
            ));
            match df_analysis::export::export_analysis_zip(runs_dir, run_id, aid, &tmp) {
                Ok(_) => file_reply(
                    tmp,
                    "application/zip",
                    true,
                    Some(format!("{run_id}-{aid}.zip")),
                ),
                Err(e) => er(e.http_status(), e),
            }
        }
        f if f.starts_with("file/") => {
            let name = &f["file/".len()..];
            match script::analysis_file(runs_dir, run_id, aid, name) {
                Some(p) => file_reply(p, df_server::content_type_for_path(name), false, None),
                None => er(404, "no such file in this analysis"),
            }
        }
        _ => er(404, "not found"),
    }
}

/// `/api/runs` and `/api/run/{id}[/files|/file/<name>|/export.zip|/report[.md|.png]|/pin|/unpin|/analyses|/analysis/…]`.
fn run_reply(method: &Method, path: &str, runs_dir: &Path) -> Option<Reply> {
    use df_analysis::export;
    if path == "/api/runs" {
        return Some(match method {
            Method::Get => jr(200, json!({ "runs": df_analysis::runs::scan(runs_dir) })),
            _ => er(405, "method not allowed"),
        });
    }
    let rest = path.strip_prefix("/api/run/")?;
    let (id, action) = rest.split_once('/').unwrap_or((rest, ""));
    Some(match (method, action) {
        (Method::Get, "") | (Method::Get, "files") => match export::run_manifest(runs_dir, id) {
            Ok(m) => {
                let pinned = runs_dir
                    .join(id)
                    .join(df_analysis::runs::PIN_FILE)
                    .is_file();
                if action == "files" {
                    jr(200, json!({ "run_id": id, "files": m.files }))
                } else {
                    let mut v = json!(m);
                    v["pinned"] = json!(pinned);
                    jr(200, v)
                }
            }
            Err(e) => lookup_err(e),
        },
        (Method::Get, a) if a.starts_with("file/") => {
            let name = &a["file/".len()..];
            match export::run_file(runs_dir, id, name) {
                Ok(p) => file_reply(p, df_server::content_type_for_path(name), false, None),
                Err(e) => lookup_err(e),
            }
        }
        (Method::Get, "export.zip") => {
            if let Err(e) = export::run_manifest(runs_dir, id) {
                return Some(lookup_err(e));
            }
            let n = EXPORT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = runs_dir.join(format!(".export-{id}-{}-{n}.zip", std::process::id()));
            match export::export_run_zip(runs_dir, id, &tmp) {
                Ok(_) => file_reply(tmp, "application/zip", true, Some(format!("{id}.zip"))),
                Err(e) => er(500, e),
            }
        }
        // Run report (A7): built on demand, nothing is written into the run directory.
        (Method::Get, "report") | (Method::Get, "report.md") | (Method::Get, "report.png") => {
            match df_analysis::report::run_report(runs_dir, id) {
                Ok(r) if action == "report" => jr(
                    200,
                    json!({
                        "run_id": id,
                        "provenance": r.provenance,
                        "markdown": r.markdown,
                        "has_png": r.png.is_some(),
                    }),
                ),
                Ok(r) if action == "report.md" => Reply {
                    code: 200,
                    ctype: "text/markdown; charset=utf-8",
                    body: r.markdown.into_bytes(),
                    file: None,
                    attachment: Some(format!("{id}-report.md")),
                },
                Ok(r) => match r.png {
                    Some(png) => Reply {
                        code: 200,
                        ctype: "image/png",
                        body: png,
                        file: None,
                        attachment: Some(format!("{id}-report.png")),
                    },
                    None => er(404, "this run has no plottable data"),
                },
                Err(e) => lookup_err(e),
            }
        }
        // Rust photopeak refit: works without the WSL Python/ROOT environment
        (Method::Get, "builtin/photopeak") => match export::run_manifest(runs_dir, id) {
            Ok(_) => match df_analysis::builtin::photopeak_for_run(&runs_dir.join(id)) {
                Ok(fit) => jr(200, json!({ "run_id": id, "photopeak": fit })),
                Err(e) => er(422, e),
            },
            Err(e) => lookup_err(e),
        },
        (Method::Get, "analyses") => match export::run_manifest(runs_dir, id) {
            Ok(_) => jr(
                200,
                json!({ "run_id": id, "analyses": df_analysis::script::list_records(runs_dir, id) }),
            ),
            Err(e) => lookup_err(e),
        },
        (Method::Get, a) if a.starts_with("analysis/") => {
            analysis_reply(runs_dir, id, &a["analysis/".len()..])
        }
        (Method::Post, "pin") | (Method::Post, "unpin") => {
            match df_analysis::runs::set_pinned(runs_dir, id, action == "pin") {
                Ok(()) => jr(200, json!({ "run_id": id, "pinned": action == "pin" })),
                Err(e) if df_analysis::valid_run_id(id) => er(404, e),
                Err(e) => er(400, e),
            }
        }
        _ => er(404, "not found"),
    })
}

/// Error reply in the shared `df_core::error_body` shape; kind follows the HTTP status.
fn er(code: u16, msg: impl std::fmt::Display) -> Reply {
    let e = DfError::new(ErrorKind::from_http_status(code), msg.to_string());
    jr(code, error_body(&[e]))
}

/// Map an optics API `Result<Value, (status, message)>` to a reply.
fn optics_api_reply(r: Result<Value, (u16, String)>) -> Reply {
    match r {
        Ok(v) => jr(200, v),
        Err((code, msg)) => er(code, msg),
    }
}

/// Example file names are restricted so a request can never leave `examples/`.
fn safe_example_name(n: &str) -> bool {
    n.ends_with(".dfproj.json")
        && !n.starts_with('_')
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

fn parse_opts(query: &str) -> Result<RunOptions, String> {
    let mut o = RunOptions::default();
    for kv in query.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        match k {
            "lod" => {
                o.lod_override = Some(match v {
                    "auto" => FidelityLevel::Auto,
                    "0" => FidelityLevel::Lod0,
                    "1" => FidelityLevel::Lod1,
                    "2" => FidelityLevel::Lod2,
                    "3" => FidelityLevel::Lod3,
                    other => return Err(format!("bad lod '{other}' (auto|0|1|2|3)")),
                })
            }
            "spice" if !v.is_empty() => o.spice_preference = Some(v.to_string()),
            _ => {}
        }
    }
    Ok(o)
}

/// 422 with the joined `error` string (legacy clients) and the structured `issues` list.
fn invalid(issues: &[df_schema::ValidationIssue]) -> Reply {
    jr(422, error_body(issues))
}

fn parse_project(body: &str) -> Result<ProjectFile, Reply> {
    serde_json::from_str(body).map_err(|e| er(400, format!("invalid project JSON: {e}")))
}

fn ser<T: serde::Serialize>(r: Result<T, String>) -> Reply {
    match r {
        Ok(v) => match serde_json::to_value(&v) {
            Ok(j) => jr(200, j),
            Err(e) => er(500, e),
        },
        Err(e) => er(422, e),
    }
}

fn catalog_reply(root: &Path) -> Reply {
    match Catalog::load_from_dir(&root.join("library")) {
        Ok(cat) => {
            let items: Vec<Value> = cat
                .list()
                .iter()
                .map(|c| {
                    json!({
                        "id": c.manifest.id,
                        "category": c.manifest.category,
                        "description": c.manifest.description,
                    })
                })
                .collect();
            jr(200, json!({ "components": items }))
        }
        Err(e) => er(500, e),
    }
}

fn examples_reply(root: &Path) -> Reply {
    let mut names: Vec<String> = std::fs::read_dir(root.join("examples"))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| safe_example_name(n))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    jr(200, json!({ "examples": names }))
}

fn example_reply(root: &Path, name: &str) -> Reply {
    if !safe_example_name(name) {
        return er(400, "bad example name");
    }
    match std::fs::read_to_string(root.join("examples").join(name)) {
        Ok(text) => Reply {
            code: 200,
            ctype: "application/json",
            body: text.into_bytes(),
            file: None,
            attachment: None,
        },
        Err(e) => er(404, e),
    }
}

/// Fast, synchronous endpoints (validate, plan).
fn post_reply(path: &str, query: &str, body: &str, root: &Path) -> Reply {
    let project = match parse_project(body) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let cat = match Catalog::load_from_dir(&root.join("library")) {
        Ok(c) => c,
        Err(e) => return er(500, e),
    };
    if path == "/api/validate" {
        let (m, issues) = cat.validate_project(&project);
        return if issues.is_empty() {
            jr(200, json!({ "ok": true, "resolved_parameters": m }))
        } else {
            invalid(&issues)
        };
    }
    let opts = match parse_opts(query) {
        Ok(o) => o,
        Err(e) => return er(400, e),
    };
    let orch = Orchestrator::new(root.join("cache"), hardware(root));
    ser(orch.plan(&project, &cat, &opts))
}

/// Validates the project and queues it; the study itself runs on the worker thread.
/// An analysis script waiting in or running on the script queue.
struct ScriptJob {
    analysis_id: String,
    req: ScriptRequest,
}

/// A FEM-only job (`POST /api/fem`): the project's `physics` block without the detector chain.
struct FemJob {
    project: ProjectFile,
}

/// The server's job queues. They share one id counter, so `/api/job/{id}` finds any kind.
struct Queues {
    study: JobManager,
    scripts: Option<JobManager<ScriptJob>>,
    fem: Option<JobManager<FemJob>>,
    sweep: Option<JobManager<df_server::SweepJob>>,
    opt: Option<JobManager<df_server::opt_api::OptRequest>>,
}

impl Queues {
    #[cfg(test)]
    fn studies_only(study: JobManager) -> Self {
        Self {
            study,
            scripts: None,
            fem: None,
            sweep: None,
            opt: None,
        }
    }

    fn snapshot(&self, id: u64) -> Option<Value> {
        self.study
            .snapshot(id)
            .or_else(|| self.scripts.as_ref()?.snapshot(id))
            .or_else(|| self.fem.as_ref()?.snapshot(id))
            .or_else(|| self.sweep.as_ref()?.snapshot(id))
            .or_else(|| self.opt.as_ref()?.snapshot(id))
    }

    fn list(&self) -> Vec<Value> {
        let mut all = self.study.list();
        if let Some(s) = &self.scripts {
            all.extend(s.list());
        }
        if let Some(f) = &self.fem {
            all.extend(f.list());
        }
        if let Some(s) = &self.sweep {
            all.extend(s.list());
        }
        if let Some(o) = &self.opt {
            all.extend(o.list());
        }
        all.sort_by_key(|v| std::cmp::Reverse(v["job_id"].as_u64().unwrap_or(0)));
        all
    }

    fn cancel(&self, id: u64) -> Result<&'static str, (u16, String)> {
        let r = match (self.study.cancel(id), &self.scripts) {
            (Err((404, _)), Some(s)) => s.cancel(id),
            (r, _) => r,
        };
        let r = match (r, &self.fem) {
            (Err((404, _)), Some(f)) => f.cancel(id),
            (r, _) => r,
        };
        let r = match (r, &self.sweep) {
            (Err((404, _)), Some(s)) => s.cancel(id),
            (r, _) => r,
        };
        match (r, &self.opt) {
            (Err((404, _)), Some(o)) => o.cancel(id),
            (r, _) => r,
        }
    }
}

/// Endpoints that run code need `X-DetForge-Client`: a custom header makes any cross-origin
/// browser request a CORS preflight, which this server never approves.
fn requires_client_header(method: &Method, path: &str) -> bool {
    *method == Method::Post && path.starts_with("/api/analysis/")
}

/// Template library and user copies:
/// `GET /api/analysis/templates`, `GET /api/analysis/template/{builtin|user}/{id}/{python|cpp}`,
/// `GET /api/analysis/env`, `POST /api/analysis/user`, `POST /api/analysis/user/{id}/delete`.
fn template_reply(method: &Method, path: &str, body: &str, root: &Path) -> Option<Reply> {
    use df_analysis::script::ScriptLang;
    use df_analysis::templates;
    let analysis_dir = root.join("analysis");
    let rest = path.strip_prefix("/api/analysis/")?;
    Some(match (method, rest) {
        (Method::Get, "templates") => {
            let (all, invalid) = templates::list(&analysis_dir);
            let invalid: Vec<Value> = invalid
                .into_iter()
                .map(|(name, issues)| json!({ "name": name, "issues": issues }))
                .collect();
            jr(200, json!({ "templates": all, "invalid": invalid }))
        }
        (Method::Get, "env") => {
            let env = ScriptEnv::load_or_default(&root.join("env_profile.json"));
            // "python3"/"root" are the unconfigured defaults (probe_env.py not run yet).
            jr(
                200,
                json!({
                    "configured": env.python != "python3",
                    "python": env.python,
                    "root": env.root,
                    "default_timeout_s": env.default_timeout_s,
                    "max_timeout_s": env.max_timeout_s,
                    "default_mem_mb": env.default_mem_mb,
                    "min_mem_mb": df_analysis::script::MIN_MEM_MB,
                    "max_mem_mb": env.max_mem_mb,
                    "setup_commands": df_analysis::envcheck::SETUP_COMMANDS,
                }),
            )
        }
        (Method::Get, "env/check") => {
            let env = ScriptEnv::load_or_default(&root.join("env_profile.json"));
            let check = df_analysis::envcheck::check(&env, std::time::Duration::from_secs(40));
            jr(200, json!(check))
        }
        (Method::Get, r) if r.starts_with("template/") => {
            let parts: Vec<&str> = r["template/".len()..].split('/').collect();
            let [origin, id, lang] = parts[..] else {
                return Some(er(
                    400,
                    "expected /api/analysis/template/{origin}/{id}/{lang}",
                ));
            };
            let lang = match lang {
                "python" => ScriptLang::Python,
                "cpp" => ScriptLang::Cpp,
                _ => return Some(er(400, "lang must be python or cpp")),
            };
            match templates::find(&analysis_dir, origin, id) {
                Some(t) => match t.source(lang) {
                    Ok(src) => jr(
                        200,
                        json!({ "id": id, "origin": t.origin, "lang": lang, "source": src, "file": lang.file_name() }),
                    ),
                    Err(e) => er(404, e),
                },
                None => er(404, format!("no {origin} template '{id}'")),
            }
        }
        (Method::Post, "user") => {
            let req: templates::SaveUserRequest = match serde_json::from_str(body) {
                Ok(r) => r,
                Err(e) => return Some(er(400, format!("Invalid save request JSON: {e}"))),
            };
            match templates::save_user(&analysis_dir, &req) {
                Ok(t) => jr(200, json!(t)),
                Err(e) => er(400, e),
            }
        }
        (Method::Post, r) if r.starts_with("user/") && r.ends_with("/delete") => {
            let id = &r["user/".len()..r.len() - "/delete".len()];
            match templates::delete_user(&analysis_dir, id) {
                Ok(()) => jr(200, json!({ "id": id, "deleted": true })),
                Err(e) if templates::valid_template_id(id) => er(404, e),
                Err(e) => er(400, e),
            }
        }
        _ => return None,
    })
}

/// `POST /api/analysis/run`: validates, reserves an analysis id and queues the script.
fn analysis_submit(body: &str, root: &Path, queues: &Queues) -> Reply {
    let Some(scripts) = &queues.scripts else {
        return er(404, "analysis scripts are not enabled on this server");
    };
    let req: ScriptRequest = match serde_json::from_str(body) {
        Ok(r) => r,
        Err(e) => return er(400, format!("Invalid analysis request JSON: {e}")),
    };
    let runs_dir = root.join("runs");
    let env = ScriptEnv::load_or_default(&root.join("env_profile.json"));
    if let Err(e) = df_analysis::script::check_request(&runs_dir, &req, &env) {
        let code = if e.starts_with("no such run") {
            404
        } else {
            400
        };
        return er(code, e);
    }
    let aid = match df_analysis::script::new_analysis_id(&runs_dir, &req.run_id) {
        Ok(a) => a,
        Err(e) => return er(500, e),
    };
    let run_id = req.run_id.clone();
    let label = format!(
        "{} {}",
        match req.lang {
            df_analysis::script::ScriptLang::Python => "python",
            df_analysis::script::ScriptLang::Cpp => "cpp",
        },
        req.name
    );
    let job = ScriptJob {
        analysis_id: aid.clone(),
        req,
    };
    match scripts.submit_payload(label.trim().to_string(), job, aid.clone()) {
        Ok((id, _)) => jr(
            202,
            json!({ "job_id": id, "analysis_id": aid, "run_id": run_id }),
        ),
        Err(e) => {
            let _ = std::fs::remove_dir_all(df_analysis::script::analysis_dir(
                &runs_dir, &run_id, &aid,
            ));
            er(429, e)
        }
    }
}

fn script_runner(root: PathBuf) -> PayloadRunner<ScriptJob> {
    Arc::new(move |job: &ScriptJob, hooks: &mut dyn RunHooks| {
        let env = ScriptEnv::load_or_default(&root.join("env_profile.json"));
        let rec = df_analysis::script::run_script(
            &root.join("runs"),
            &root.join("analysis").join("lib"),
            &job.analysis_id,
            &job.req,
            &env,
            hooks,
        )?;
        serde_json::to_value(rec).map_err(|e| e.to_string())
    })
}

/// `POST /api/fem`: validates the project's `physics` block and queues the FEM stages alone.
fn fem_submit(body: &str, jobs: &Queues) -> Reply {
    let Some(fem) = &jobs.fem else {
        return er(404, "FEM jobs are not enabled");
    };
    let project = match parse_project(body) {
        Ok(p) => p,
        Err(r) => return r,
    };
    // Only the physics block runs: the detector components are not needed.
    let issues = match &project.physics {
        Some(ph) => ph.issues(),
        None => vec![DfError::invalid(
            "physics",
            "the project has no physics block",
        )],
    };
    if !issues.is_empty() {
        return invalid(&issues);
    }
    let key = serde_json::from_str::<Value>(body)
        .map(|v| {
            format!(
                "fem
{}",
                v["physics"]
            )
        })
        .unwrap_or_default();
    match fem.submit_payload("fem".to_string(), FemJob { project }, key) {
        Ok((id, dup)) => jr(202, json!({ "job_id": id, "deduplicated": dup })),
        Err(e) => er(429, e),
    }
}

/// FEM job runner: cached `0_fem_*` stages, result `{physics: PhysicsReport}`.
fn fem_runner(root: PathBuf) -> jobs::PayloadRunner<FemJob> {
    Arc::new(move |job: &FemJob, hooks: &mut dyn RunHooks| {
        let orch = Orchestrator::new(root.join("cache"), hardware(&root));
        let (_, report) = orch.run_fem(&job.project, hooks)?;
        Ok(json!({ "physics": report }))
    })
}

/// `POST /api/sweep`: validates the request and queues it; progress and cancellation go
/// through `/api/job/{id}` and `/api/job/{id}/cancel`. The finished job's `result` is the
/// sweep report plus `run_id`.
fn sweep_submit(body: &str, jobs: &Queues) -> Reply {
    let Some(sweep) = &jobs.sweep else {
        return er(404, "sweep jobs are not enabled");
    };
    let job = match df_server::parse_sweep_job(body.as_bytes()) {
        Ok(j) => j,
        Err(e) => return er(400, e),
    };
    let canon = serde_json::from_str::<Value>(body)
        .map(|v| v.to_string())
        .unwrap_or_default();
    let label = format!("{} ×{}", job.request.parameter, job.request.values.len());
    match sweep.submit_payload(label, job, format!("sweep\n{canon}")) {
        Ok((id, dup)) => jr(202, json!({ "job_id": id, "deduplicated": dup })),
        Err(e) => er(429, e),
    }
}

fn sweep_runner(root: PathBuf) -> jobs::PayloadRunner<df_server::SweepJob> {
    Arc::new(move |job: &df_server::SweepJob, hooks: &mut dyn RunHooks| {
        df_server::execute_sweep_job(&root, job, hooks)
    })
}

/// `POST /api/opt`: validates the request and queues it; progress and cancellation go
/// through `/api/job/{id}` and `/api/job/{id}/cancel`. The finished job's `result` is
/// the optimization/UQ report (see `docs/manual/optimizasyon-uq.md`).
fn opt_submit(body: &str, jobs: &Queues) -> Reply {
    let Some(opt) = &jobs.opt else {
        return er(404, "optimization jobs are not enabled");
    };
    let job = match df_server::opt_api::parse_opt_request(body.as_bytes()) {
        Ok(j) => j,
        Err(e) => return er(400, e),
    };
    let label = format!("{} {}", job.mode, job.benchmark);
    let bounds: Vec<String> = job
        .bounds
        .iter()
        .map(|b| format!("{}:{}", b[0], b[1]))
        .collect();
    let key = format!(
        "opt\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        job.mode,
        job.benchmark,
        job.seed,
        job.n_init,
        job.n_iter,
        job.n_samples,
        job.sampling,
        job.acquisition,
        job.rho,
        bounds.join(",")
    );
    match opt.submit_payload(label, job, key) {
        Ok((id, dup)) => jr(202, json!({ "job_id": id, "deduplicated": dup })),
        Err(e) => er(429, e),
    }
}

fn opt_runner() -> jobs::PayloadRunner<df_server::opt_api::OptRequest> {
    Arc::new(
        |job: &df_server::opt_api::OptRequest, hooks: &mut dyn RunHooks| {
            df_server::opt_api::run_opt_job(job, hooks)
        },
    )
}

fn submit_reply(query: &str, body: &str, jobs: &JobManager, root: &Path) -> Reply {
    let project = match parse_project(body) {
        Ok(p) => p,
        Err(r) => return r,
    };
    // Catalog failure here is reported later by the worker; validate structure regardless.
    let issues = match Catalog::load_from_dir(&root.join("library")) {
        Ok(cat) => cat.validate_project(&project).1,
        Err(_) => project.validate_issues().1,
    };
    if !issues.is_empty() {
        return invalid(&issues);
    }
    let opts = match parse_opts(query) {
        Ok(o) => o,
        Err(e) => return er(400, e),
    };
    // Canonical JSON so whitespace differences don't defeat de-duplication.
    let canon = serde_json::from_str::<Value>(body)
        .map(|v| v.to_string())
        .unwrap_or_default();
    let key = format!("{query}\n{canon}");
    let label = if query.is_empty() { "defaults" } else { query };
    let ram = hardware(root).ram_total_gb;
    let mem = match memguard::check(project.source.events, ram) {
        memguard::Verdict::Ok(v) => v,
        memguard::Verdict::Refuse(m) => return er(422, m),
    };
    let high = query.split('&').any(|kv| kv == "priority=high");
    let study = jobs::Study { project, opts };
    match jobs.submit_study_prio(label.to_string(), study, key, high) {
        Ok((id, dup)) => jr(
            202,
            json!({ "job_id": id, "deduplicated": dup, "memory": mem }),
        ),
        Err(e) => er(429, e),
    }
}

fn job_reply(method: &Method, path: &str, jobs: &Queues) -> Option<Reply> {
    let rest = path.strip_prefix("/api/job/")?;
    let (id_str, action) = rest.split_once('/').unwrap_or((rest, ""));
    let Ok(id) = id_str.parse::<u64>() else {
        return Some(er(400, "bad job id"));
    };
    Some(match (method, action) {
        (Method::Get, "") => match jobs.snapshot(id) {
            Some(v) => jr(200, v),
            None => er(
                404,
                "no such job (only the most recent finished jobs are kept)",
            ),
        },
        (Method::Post, "cancel") => match jobs.cancel(id) {
            Ok(state) => jr(200, json!({ "job_id": id, "state": state })),
            Err((code, msg)) => er(code, msg),
        },
        _ => er(404, "not found"),
    })
}

fn hardware(root: &Path) -> HardwareSummary {
    HardwareSummary::load_or_default(&root.join("env_profile.json"))
}

fn route(method: &Method, url: &str, body: &str, root: &Path, jobs: &Queues) -> Reply {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    if let Some(r) = job_reply(method, path, jobs) {
        return r;
    }
    if let Some(r) = run_reply(method, path, &root.join("runs")) {
        return r;
    }
    match (method, path) {
        (Method::Get, "/api/health") => jr(
            200,
            json!({ "ok": true, "root": root.display().to_string() }),
        ),
        (Method::Get, "/api/catalog") => catalog_reply(root),
        (Method::Get, "/api/benchmarks") => match benchboard::benchmarks_json(root) {
            Ok(v) => jr(200, v),
            Err(e) => er(500, e),
        },
        (Method::Get, "/api/examples") => examples_reply(root),
        (Method::Get, p) if p.starts_with("/api/example/") => {
            example_reply(root, &p["/api/example/".len()..])
        }
        (Method::Get, "/api/jobs") => jr(200, json!({ "jobs": jobs.list() })),
        (Method::Post, "/api/run") => submit_reply(query, body, &jobs.study, root),
        (Method::Post, "/api/analysis/run") => analysis_submit(body, root, jobs),
        (Method::Post, "/api/fem") => fem_submit(body, jobs),
        (Method::Post, "/api/sweep") if jobs.sweep.is_some() => sweep_submit(body, jobs),
        (Method::Post, "/api/opt") if jobs.opt.is_some() => opt_submit(body, jobs),
        (Method::Post, "/api/optics") => {
            optics_api_reply(df_server::optics_api::handle_single(body))
        }
        (Method::Post, "/api/optics/compare") => {
            optics_api_reply(df_server::optics_api::handle_compare(body))
        }
        (Method::Post, "/api/daq") => optics_api_reply(df_server::daq_api::handle_daq(body)),
        (Method::Post, "/api/imaging") => optics_api_reply(df_server::imaging_api::handle(body)),
        (Method::Post, "/api/neutron") => optics_api_reply(df_server::neutron_api::handle(body)),
        (Method::Post, "/api/spectro") => optics_api_reply(df_server::spectro_api::handle(body)),
        (Method::Post, "/api/radiation") => {
            optics_api_reply(df_server::radiation_api::handle(body))
        }
        (_, p) if p.starts_with("/api/analysis/") => {
            template_reply(method, p, body, root).unwrap_or_else(|| er(404, "not found"))
        }
        (Method::Post, "/api/validate") | (Method::Post, "/api/plan") => {
            post_reply(path, query, body, root)
        }
        // Workbench UI routes and static ui/ files, shared with the legacy server.
        _ => match df_server::workbench_route(method.as_str(), path, body.as_bytes(), root) {
            Some(r) => Reply {
                code: r.code,
                ctype: r.content_type,
                body: r.body,
                file: None,
                attachment: None,
            },
            None => er(404, "not found"),
        },
    }
}

/// Real runner: orchestrator with a per-stage progress callback. The result has the
/// Workbench `/api/run` shape (`{report, tracks, spice_deck}`) plus `run_id` once the run is
/// archived (or `archive_error`; a failed archive does not fail the study).
fn orchestrator_runner(root: PathBuf, cache_dir: PathBuf, archive: ArchiveConfig) -> Runner {
    Arc::new(
        move |project: &ProjectFile,
              opts: &RunOptions,
              on_stage: &mut dyn RunHooks|
              -> Result<Value, String> {
            let cat = Catalog::load_from_dir(&root.join("library"))?;
            let orch = Orchestrator::new(cache_dir.clone(), hardware(&root));
            let (report, data) = orch.run_detailed(project, &cat, opts, on_stage)?;
            let input = df_analysis::StudyRunInput {
                project,
                opts,
                report: &report,
                data: &data,
                label: "job",
            };
            let archived = df_analysis::archive_study(&archive, &input);
            drop(data);
            let mut payload = df_server::run_payload(report)?;
            match archived {
                Ok(m) => payload["run_id"] = json!(m.run_id),
                Err(e) => payload["archive_error"] = json!(e),
            }
            Ok(payload)
        },
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut port = 8787u16;
    let mut root = std::env::current_dir().unwrap_or_else(|e| {
        eprintln!("cannot determine current directory: {e}");
        std::process::exit(1)
    });
    let mut runs_max_gb: Option<f64> = None;
    let mut events_max_rows: Option<usize> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--runs-max-gb" => {
                runs_max_gb = args.get(i + 1).and_then(|s| s.parse().ok());
                i += 1;
            }
            "--events-max-rows" => {
                events_max_rows = args.get(i + 1).and_then(|s| s.parse().ok());
                i += 1;
            }
            "--port" => {
                port = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(port);
                i += 1;
            }
            "--root" => {
                if let Some(r) = args.get(i + 1) {
                    root = r.into();
                }
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    let addr = format!("127.0.0.1:{port}");
    let server = Server::http(&addr).unwrap_or_else(|e| {
        eprintln!("cannot bind {addr}: {e}");
        std::process::exit(1)
    });
    // Isıt: ilk /api/state isteği soğuk-start maliyetini ödemesin (PERF.1).
    let warm_root = root.clone();
    std::thread::spawn(move || df_server::warm_state_cache(&warm_root));
    let mut archive = ArchiveConfig::new(root.join("runs"));
    if let Some(gb) = runs_max_gb {
        // 0 disables the limit.
        archive.max_total_bytes = (gb > 0.0).then_some((gb * 1024.0 * 1024.0 * 1024.0) as u64);
    }
    if let Some(n) = events_max_rows {
        archive.limits.max_event_rows = n;
    }
    let ids = Arc::new(AtomicU64::new(1));
    let jobs = Queues {
        study: JobManager::new_study(
            orchestrator_runner(root.clone(), root.join("cache"), archive),
            jobs::DEFAULT_RETENTION,
            Arc::clone(&ids),
        ),
        scripts: Some(JobManager::with_config(
            script_runner(root.clone()),
            jobs::DEFAULT_RETENTION,
            JobConfig {
                kind: "script",
                stages: &["script"],
                ids: Arc::clone(&ids),
            },
        )),
        fem: Some(JobManager::with_config(
            fem_runner(root.clone()),
            jobs::DEFAULT_RETENTION,
            JobConfig {
                kind: "fem",
                stages: &FEM_STAGES,
                ids: Arc::clone(&ids),
            },
        )),
        sweep: Some(JobManager::with_config(
            sweep_runner(root.clone()),
            jobs::DEFAULT_RETENTION,
            JobConfig {
                kind: "sweep",
                stages: &["sweep"],
                ids: Arc::clone(&ids),
            },
        )),
        opt: Some(JobManager::with_config(
            opt_runner(),
            jobs::DEFAULT_RETENTION,
            JobConfig {
                kind: "opt",
                stages: &df_server::opt_api::OPT_STAGES,
                ids,
            },
        )),
    };
    // Optional wall-clock limit per study job (seconds); unset/0/invalid = unlimited.
    if let Some(s) = std::env::var("DF_JOB_TIME_LIMIT_S")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| s > 0)
    {
        jobs.study
            .set_time_limit(Some(std::time::Duration::from_secs(s)));
        println!("job time limit: {s} s (DF_JOB_TIME_LIMIT_S)");
    }
    println!(
        "DetForge Studio server: http://{addr}  (root {})",
        root.display()
    );
    for mut req in server.incoming_requests() {
        let method = req.method().clone();
        let url = req.url().to_string();
        let header_value = |name: &'static str| {
            req.headers()
                .iter()
                .find(|h| h.field.equiv(name))
                .map(|h| h.value.as_str().to_string())
        };
        let path = url.split('?').next().unwrap_or("");
        let guard = local_guard(
            &method,
            header_value("Host").as_deref(),
            header_value("Origin").as_deref(),
            port,
        )
        .and_then(|()| {
            if requires_client_header(&method, path) && header_value("X-DetForge-Client").is_none()
            {
                Err("this endpoint requires the X-DetForge-Client header".to_string())
            } else {
                Ok(())
            }
        });
        let mut body = String::new();
        let mut body_err = None;
        if guard.is_ok() && method == Method::Post {
            match df_server::read_body_limited(req.as_reader(), df_server::MAX_BODY_BYTES) {
                Ok(b) => body = b,
                Err(df_server::BodyError::TooLarge) => {
                    body_err = Some(er(413, "request body too large"))
                }
                Err(_) => body_err = Some(er(400, "request body must be valid UTF-8")),
            }
        }
        let reply = match guard {
            Err(e) => er(403, e),
            Ok(()) if body_err.is_some() => body_err.unwrap_or_else(|| er(400, "bad request body")),
            Ok(()) => catch_unwind(AssertUnwindSafe(|| {
                route(&method, &url, &body, &root, &jobs)
            }))
            .unwrap_or_else(|_| er(500, "internal error (panic) while handling request")),
        };
        send(req, reply);
    }
}

/// Header values must be printable ASCII; run names on disk need not be (a non-ASCII run
/// name used to panic in `Header::from_bytes`, outside the handler's `catch_unwind`).
fn header_safe_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c == ' ' || (c.is_ascii_graphic() && c != '"' && c != '\\') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Builds a header without panicking; an invalid name/value yields `None` (header is skipped).
fn make_header(name: &str, value: &str) -> Option<Header> {
    let name_ok = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !name_ok || !value.is_ascii() || value.bytes().any(|b| b.is_ascii_control()) {
        return None; // CR/LF etc. would allow header injection
    }
    Header::from_bytes(name.as_bytes(), value.as_bytes()).ok()
}

fn send(req: tiny_http::Request, reply: Reply) {
    let mut headers: Vec<Header> = make_header("Content-Type", reply.ctype)
        .into_iter()
        .collect();
    if let Some(name) = &reply.attachment {
        let v = format!("attachment; filename=\"{}\"", header_safe_filename(name));
        headers.extend(make_header("Content-Disposition", &v));
    }
    match reply.file {
        Some(fb) => {
            match std::fs::File::open(&fb.path) {
                Ok(f) => {
                    let mut resp = Response::from_file(f).with_status_code(200);
                    if let Some(h) = make_header("Content-Security-Policy", SANDBOX_CSP) {
                        resp.add_header(h);
                    }
                    for h in headers {
                        resp.add_header(h);
                    }
                    let _ = req.respond(resp);
                }
                Err(e) => {
                    let r = er(500, format!("cannot open file: {e}"));
                    let _ = req.respond(Response::from_data(r.body).with_status_code(500));
                }
            }
            if fb.delete_after {
                let _ = std::fs::remove_file(&fb.path);
            }
        }
        None => {
            let mut resp = Response::from_data(reply.body).with_status_code(reply.code);
            for h in headers {
                resp.add_header(h);
            }
            let _ = req.respond(resp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn attachment_names_become_ascii_header_values() {
        assert_eq!(header_safe_filename("run 1.zip"), "run 1.zip");
        assert_eq!(header_safe_filename("ölçüm\"x\\y\n.zip"), "_l__m_x_y_.zip");
        let v = format!(
            "attachment; filename=\"{}\"",
            header_safe_filename("çalışma.zip")
        );
        assert!(Header::from_bytes(&b"Content-Disposition"[..], v.as_bytes()).is_ok());
    }

    #[test]
    fn make_header_never_panics_on_bad_input() {
        assert!(make_header("Content-Type", "application/json").is_some());
        assert!(make_header("Content-Type", "a\r\nb: c").is_none());
        assert!(make_header("Bad Name", "x").is_none());
        assert!(make_header("X-Y", "çalışma").is_none());
    }

    fn body_json(r: &Reply) -> Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    fn idle_jobs() -> Queues {
        Queues::studies_only(JobManager::new(
            Arc::new(
                |_: &ProjectFile, _: &RunOptions, _: &mut dyn RunHooks| -> Result<Value, String> {
                    Ok(json!({}))
                },
            ),
            20,
        ))
    }

    /// A2: deliberately hostile inputs must be refused, never panic, never leave the workspace.
    #[test]
    fn hostile_paths_and_names_are_refused() {
        for bad in [
            "../Cargo.toml",
            "..%2f..%2fetc%2fpasswd.dfproj.json",
            "a/b.dfproj.json",
            "a\\b.dfproj.json",
            "_hidden.dfproj.json",
            "x.dfproj.json\0",
            "x.dfproj.json ",
            "ünï.dfproj.json",
            "",
            ".dfproj.json.exe",
            "C:\\x.dfproj.json",
        ] {
            assert!(!safe_example_name(bad), "{bad:?}");
        }
        assert!(safe_example_name("lyso_sipm_tia.dfproj.json"));
        let q = idle_jobs();
        for url in [
            "/api/example/..%2f..%2fCargo.toml",
            "/api/example/../../Cargo.toml",
            "/api/example/..\\..\\Cargo.toml",
            "/../Cargo.toml",
            "/..%2fCargo.toml",
            "/ui/../../Cargo.toml",
            "/api/run/..%2f..%2fx/files",
            "/api/run/../x/file/a",
            "/api/run/x/file/../../../Cargo.toml",
            "/api/run/x/analysis/../../y",
        ] {
            let r = route(&Method::Get, url, "", &root(), &q);
            assert!(
                (400..500).contains(&r.code),
                "{url} -> {} (must be refused)",
                r.code
            );
        }
    }

    #[test]
    fn malformed_bodies_do_not_panic() {
        let q = idle_jobs();
        let huge_nested = "[".repeat(100_000);
        for body in [
            "",
            "{",
            "null",
            "[]",
            "\u{0}",
            "{\"a\":",
            huge_nested.as_str(),
        ] {
            for p in ["/api/validate", "/api/plan", "/api/run", "/api/fem"] {
                let r = catch_unwind(AssertUnwindSafe(|| {
                    route(&Method::Post, p, body, &root(), &q)
                }));
                let r = r.unwrap_or_else(|_| {
                    panic!("panic on {p} with {:?}", &body[..body.len().min(8)])
                });
                assert!((400..500).contains(&r.code), "{p} -> {}", r.code);
            }
        }
    }

    #[test]
    fn no_cors_headers_are_ever_emitted() {
        // Deny-by-default CORS: the server must never answer with Access-Control-* headers.
        let src = include_str!("main.rs");
        let needle = ["Access-Control", "-Allow"].concat();
        let hits = src.matches(needle.as_str()).count();
        assert_eq!(hits, 0);
        let lib = include_str!("lib.rs");
        assert_eq!(lib.matches(needle.as_str()).count(), 0);
    }

    fn example_text() -> String {
        let ex = route(
            &Method::Get,
            "/api/example/lyso_sipm_tia.dfproj.json",
            "",
            &root(),
            &idle_jobs(),
        );
        assert_eq!(ex.code, 200);
        String::from_utf8(ex.body).unwrap()
    }

    #[test]
    fn health_and_catalog() {
        let j = idle_jobs();
        assert_eq!(
            route(&Method::Get, "/api/health", "", &root(), &j).code,
            200
        );
        let c = route(&Method::Get, "/api/catalog", "", &root(), &j);
        assert_eq!(c.code, 200);
        let ids: Vec<String> = body_json(&c)["components"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap().to_string())
            .collect();
        assert!(ids.iter().any(|i| i == "scint.lyso_ce"), "{ids:?}");
    }

    #[test]
    fn validates_example_and_rejects_bad_input() {
        let j = idle_jobs();
        let text = example_text();
        let v = route(&Method::Post, "/api/validate", &text, &root(), &j);
        assert_eq!(v.code, 200);
        assert_eq!(body_json(&v)["ok"], true);
        assert_eq!(
            route(&Method::Post, "/api/validate", "{not json", &root(), &j).code,
            400
        );
        assert_eq!(
            route(&Method::Post, "/api/run", "{not json", &root(), &j).code,
            400
        );
        assert_eq!(
            route(
                &Method::Get,
                "/api/example/..%2FCargo.toml",
                "",
                &root(),
                &j
            )
            .code,
            400
        );
        assert_eq!(route(&Method::Get, "/nope", "", &root(), &j).code, 404);
        assert_eq!(
            route(&Method::Get, "/api/job/abc", "", &root(), &j).code,
            400
        );
        assert_eq!(
            route(&Method::Get, "/api/job/12345", "", &root(), &j).code,
            404
        );
    }

    #[test]
    fn invalid_project_returns_issue_paths() {
        let j = idle_jobs();
        let mut p: serde_json::Value = serde_json::from_str(&example_text()).unwrap();
        p["geometry"][0]["shape"]["x_mm"] = json!("-1");
        p["sensor"]["component_id"] = json!("no.such_part");
        let text = p.to_string();
        for path in ["/api/validate", "/api/run"] {
            let r = route(&Method::Post, path, &text, &root(), &j);
            assert_eq!(r.code, 422, "{path}");
            let b = body_json(&r);
            let paths: Vec<&str> = b["issues"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["path"].as_str().unwrap())
                .collect();
            assert_eq!(
                paths,
                vec!["geometry[0].shape.x_mm", "sensor.component_id"],
                "{path}"
            );
            assert!(b["error"].as_str().unwrap().contains("unknown component"));
            assert_eq!(b["kind"], "invalid");
            assert_eq!(b["issues"][0]["kind"], "invalid");
        }
        assert!(j.list().is_empty(), "invalid project must not be queued");
    }

    #[test]
    fn every_error_reply_uses_shared_body() {
        let j = idle_jobs();
        for (method, path, body, code, kind) in [
            (
                Method::Post,
                "/api/validate",
                "{not json",
                400,
                "bad-request",
            ),
            (Method::Get, "/nope", "", 404, "not-found"),
            (Method::Get, "/api/job/12345", "", 404, "not-found"),
            (Method::Get, "/api/job/abc", "", 400, "bad-request"),
        ] {
            let r = route(&method, path, body, &root(), &j);
            assert_eq!(r.code, code, "{path}");
            let b = body_json(&r);
            assert_eq!(b["ok"], false, "{path}");
            assert_eq!(b["kind"], kind, "{path}");
            assert!(b["error"].is_string(), "{path}");
            assert_eq!(b["issues"][0]["kind"], kind, "{path}");
        }
    }

    #[test]
    fn rejects_bad_lod() {
        let j = idle_jobs();
        let text = example_text();
        assert_eq!(
            route(&Method::Post, "/api/plan?lod=9", &text, &root(), &j).code,
            400
        );
        assert_eq!(
            route(&Method::Post, "/api/run?lod=9", &text, &root(), &j).code,
            400
        );
    }

    #[test]
    fn serves_workbench_ui_and_state() {
        let j = idle_jobs();
        for (path, ctype) in [
            ("/", "text/html; charset=utf-8"),
            ("/app.js", "application/javascript; charset=utf-8"),
            ("/styles.css", "text/css; charset=utf-8"),
        ] {
            let r = route(&Method::Get, path, "", &root(), &j);
            assert_eq!(r.code, 200, "{path}");
            assert_eq!(r.ctype, ctype, "{path}");
        }
        assert_eq!(
            route(&Method::Get, "/../Cargo.toml", "", &root(), &j).code,
            400
        );
        let s = route(&Method::Get, "/api/state", "", &root(), &j);
        assert_eq!(s.code, 200);
        assert!(body_json(&s)["default_project"].is_object());
        let lp = route(
            &Method::Post,
            "/api/load-project",
            r#"{"path":"examples/lyso_sipm_tia.dfproj.json"}"#,
            &root(),
            &j,
        );
        assert_eq!(lp.code, 200);
        assert!(body_json(&lp)["project"].is_object());
        assert_eq!(
            route(
                &Method::Post,
                "/api/load-project",
                r#"{"path":"../x.dfproj.json"}"#,
                &root(),
                &j
            )
            .code,
            400
        );
        assert_eq!(route(&Method::Put, "/api/state", "", &root(), &j).code, 404);
    }

    #[test]
    fn progress_callback_can_cancel_orchestrator() {
        let cache = std::env::temp_dir().join("df_server_cancel_test");
        let _ = std::fs::remove_dir_all(&cache);
        let project: ProjectFile = serde_json::from_str(&example_text()).unwrap();
        let cat = Catalog::load_from_dir(&root().join("library")).unwrap();
        let orch = Orchestrator::new(cache.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".into()),
        };
        let mut seen = 0;
        let r = orch.run_with_progress(&project, &cat, &opts, &mut |_| {
            seen += 1;
            seen < 2
        });
        assert_eq!(r.err().as_deref(), Some("cancelled"));
        assert_eq!(seen, 2);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn run_endpoint_queues_polls_and_second_run_hits_cache() {
        let cache = std::env::temp_dir().join("df_server_job_test");
        let _ = std::fs::remove_dir_all(&cache);
        let runs = cache.join("runs");
        let jobs = Queues::studies_only(JobManager::new(
            orchestrator_runner(root(), cache.clone(), ArchiveConfig::new(runs.clone())),
            20,
        ));
        let text = example_text();

        for round in 0..2 {
            let r = route(
                &Method::Post,
                "/api/run?lod=0&spice=behavioral",
                &text,
                &root(),
                &jobs,
            );
            assert_eq!(r.code, 202);
            let id = body_json(&r)["job_id"].as_u64().unwrap();
            let t0 = Instant::now();
            let done = loop {
                let g = route(&Method::Get, &format!("/api/job/{id}"), "", &root(), &jobs);
                let v = body_json(&g);
                match v["status"].as_str().unwrap() {
                    "done" => break v,
                    "error" | "cancelled" => panic!("job failed: {v}"),
                    _ => {
                        assert!(t0.elapsed() < Duration::from_secs(60), "timeout: {v}");
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            };
            let stages = done["stages"].as_array().unwrap();
            assert_eq!(stages.len(), 6);
            assert!(done["result"]["report"]["analysis"].is_object());
            assert!(done["result"]["tracks"].is_array());
            // Each finished job is archived under its own run id.
            let run_id = done["result"]["run_id"].as_str().expect("run_id");
            let m = df_analysis::read_manifest(&runs.join(run_id)).unwrap();
            assert!(m.files.iter().any(|f| f.name == "events.csv"));
            if round == 1 {
                assert!(stages
                    .iter()
                    .all(|s| s["status"].as_str().unwrap().contains("CACHE")));
            }
        }
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn local_guard_checks_host_and_origin() {
        let p = 8787;
        let ok = |m: &Method, h: Option<&str>, o: Option<&str>| local_guard(m, h, o, p).is_ok();
        assert!(ok(&Method::Get, Some("127.0.0.1:8787"), None));
        assert!(ok(
            &Method::Get,
            Some("localhost:8787"),
            Some("http://evil.example")
        ));
        assert!(ok(
            &Method::Post,
            Some("127.0.0.1:8787"),
            Some("http://127.0.0.1:8787")
        ));
        assert!(ok(&Method::Post, Some("localhost:8787"), None));
        // DNS rebinding: attacker's name resolving to 127.0.0.1
        assert!(!ok(&Method::Get, Some("evil.example:8787"), None));
        assert!(!ok(&Method::Get, None, None));
        assert!(!ok(&Method::Get, Some("127.0.0.1:7878"), None));
        // CSRF: a foreign page posting to us
        assert!(!ok(
            &Method::Post,
            Some("127.0.0.1:8787"),
            Some("http://evil.example")
        ));
        assert!(!ok(&Method::Post, Some("127.0.0.1:8787"), Some("null")));
    }

    #[test]
    fn run_routes_list_serve_zip_and_pin() {
        let runs = std::env::temp_dir().join(format!("df_server_runs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&runs);
        let proj: ProjectFile = serde_json::from_str(&example_text()).unwrap();
        let sw = df_orchestrator::SweepReport {
            project_name: "p".into(),
            parameter: "R_f".into(),
            unit: "ohm".into(),
            transport_backend: "t".into(),
            electronics_backend: "e".into(),
            points: Vec::new(),
            total_elapsed_ms: 0.0,
        };
        std::fs::create_dir_all(&runs).unwrap();
        df_analysis::write_sweep_run(&runs, "s1", &proj, &RunOptions::default(), &sw, 5).unwrap();
        let get = |p: &str| run_reply(&Method::Get, p, &runs).expect("handled");

        let list = body_json(&get("/api/runs"));
        assert_eq!(list["runs"][0]["run_id"], "s1");
        let m = body_json(&get("/api/run/s1"));
        assert_eq!(m["kind"], "sweep");
        assert_eq!(m["pinned"], false);
        assert!(body_json(&get("/api/run/s1/files"))["files"].is_array());

        let f = get("/api/run/s1/file/sweep.csv");
        assert_eq!(f.code, 200);
        assert_eq!(f.ctype, "text/csv; charset=utf-8");
        assert!(f.file.as_ref().unwrap().path.ends_with("sweep.csv"));
        assert_eq!(get("/api/run/s1/file/../../Cargo.toml").code, 404);
        assert_eq!(get("/api/run/..%2f/file/x").code, 400);
        assert_eq!(get("/api/run/nope").code, 404);
        // built-in photopeak fit needs a study run: a sweep run answers 422, unknown run 404
        assert_eq!(get("/api/run/s1/builtin/photopeak").code, 422);
        assert_eq!(get("/api/run/nope/builtin/photopeak").code, 404);

        let z = get("/api/run/s1/export.zip");
        assert_eq!(z.code, 200);
        assert_eq!(z.attachment.as_deref(), Some("s1.zip"));
        let fb = z.file.unwrap();
        assert!(fb.delete_after && fb.path.is_file());
        let _ = std::fs::remove_file(&fb.path);

        // Report (A7): JSON, Markdown download; an empty sweep has nothing to plot.
        let rep = body_json(&get("/api/run/s1/report"));
        assert_eq!(rep["provenance"]["seed"], json!(proj.source.seed));
        assert_eq!(rep["provenance"]["project_hash_ok"], true);
        assert_eq!(rep["has_png"], false);
        let md = get("/api/run/s1/report.md");
        assert_eq!(md.code, 200);
        assert_eq!(md.ctype, "text/markdown; charset=utf-8");
        assert_eq!(md.attachment.as_deref(), Some("s1-report.md"));
        assert!(String::from_utf8(md.body).unwrap().contains("Tohum (seed)"));
        assert_eq!(get("/api/run/s1/report.png").code, 404);
        assert_eq!(get("/api/run/nope/report.md").code, 404);
        assert_eq!(get("/api/run/../report").code, 400);

        let pin = run_reply(&Method::Post, "/api/run/s1/pin", &runs).unwrap();
        assert_eq!(pin.code, 200);
        assert_eq!(body_json(&get("/api/run/s1"))["pinned"], true);
        assert_eq!(
            run_reply(&Method::Post, "/api/run/zz/pin", &runs)
                .unwrap()
                .code,
            404
        );
        assert!(run_reply(&Method::Get, "/api/example/x", &runs).is_none());
        let _ = std::fs::remove_dir_all(&runs);
    }

    #[test]
    fn analysis_scripts_queue_alongside_studies() {
        assert!(requires_client_header(&Method::Post, "/api/analysis/run"));
        assert!(!requires_client_header(&Method::Get, "/api/runs"));
        assert!(!requires_client_header(&Method::Post, "/api/run"));

        // Throwaway project root: runs/ with one sweep run.
        let proot = std::env::temp_dir().join(format!("df_server_an_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&proot);
        let runs = proot.join("runs");
        std::fs::create_dir_all(&runs).unwrap();
        let proj: ProjectFile = serde_json::from_str(&example_text()).unwrap();
        let sw = df_orchestrator::SweepReport {
            project_name: "p".into(),
            parameter: "x".into(),
            unit: String::new(),
            transport_backend: String::new(),
            electronics_backend: String::new(),
            points: Vec::new(),
            total_elapsed_ms: 0.0,
        };
        df_analysis::write_sweep_run(&runs, "s1", &proj, &RunOptions::default(), &sw, 0).unwrap();

        let ids = Arc::new(AtomicU64::new(1));
        let fake: PayloadRunner<ScriptJob> = Arc::new(|j: &ScriptJob, _h: &mut dyn RunHooks| {
            Ok(json!({ "analysis_id": j.analysis_id, "status": "done" }))
        });
        let q = Queues {
            study: JobManager::new_study(
                Arc::new(|_: &ProjectFile, _: &RunOptions, _: &mut dyn RunHooks| Ok(json!({}))),
                20,
                Arc::clone(&ids),
            ),
            scripts: Some(JobManager::with_config(
                fake,
                20,
                JobConfig {
                    kind: "script",
                    stages: &["script"],
                    ids,
                },
            )),
            fem: None,
            sweep: None,
            opt: None,
        };
        let post = |b: &str| route(&Method::Post, "/api/analysis/run", b, &proot, &q);
        assert_eq!(post("{").code, 400);
        let bad_run = r#"{"run_id":"nope","lang":"python","source":"print(1)"}"#;
        assert_eq!(post(bad_run).code, 404);
        let empty = r#"{"run_id":"s1","lang":"python","source":"  "}"#;
        assert_eq!(post(empty).code, 400);
        let r = post(r#"{"run_id":"s1","lang":"python","source":"print(1)","name":"t"}"#);
        assert_eq!(r.code, 202);
        let v = body_json(&r);
        let (id, aid) = (
            v["job_id"].as_u64().unwrap(),
            v["analysis_id"].as_str().unwrap().to_string(),
        );

        let t0 = Instant::now();
        let done = loop {
            let g = body_json(&route(
                &Method::Get,
                &format!("/api/job/{id}"),
                "",
                &proot,
                &q,
            ));
            if g["status"] == "done" {
                break g;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "{g}");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(done["kind"], "script");
        assert_eq!(done["result"]["analysis_id"], aid.as_str());
        // a study submitted next gets the next id from the shared counter
        let st = route(
            &Method::Post,
            "/api/run?lod=0",
            &example_text(),
            &super::tests::root(),
            &q,
        );
        assert_eq!(body_json(&st)["job_id"].as_u64().unwrap(), id + 1);
        let kinds: Vec<Value> = body_json(&route(&Method::Get, "/api/jobs", "", &proot, &q))
            ["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| j["kind"].clone())
            .collect();
        assert_eq!(kinds, [json!("study"), json!("script")]);

        // The fake runner wrote no record: the analysis reads as running; logs are empty.
        let get = |p: String| run_reply(&Method::Get, &p, &runs).unwrap();
        assert_eq!(
            body_json(&get(format!("/api/run/s1/analysis/{aid}")))["status"],
            "running"
        );
        assert_eq!(
            body_json(&get(format!("/api/run/s1/analysis/{aid}/log")))["stdout"],
            ""
        );
        assert_eq!(
            get(format!("/api/run/s1/analysis/{aid}/file/secret")).code,
            404
        );
        // not finished yet → no zip
        assert_eq!(
            get(format!("/api/run/s1/analysis/{aid}/export.zip")).code,
            409
        );
        assert_eq!(get("/api/run/s1/analysis/zzz/export.zip".into()).code, 404);
        assert_eq!(get("/api/run/s1/analysis/zzz".into()).code, 404);
        assert_eq!(get("/api/run/s1/analysis/../x".into()).code, 400);
        assert_eq!(
            body_json(&get("/api/run/s1/analyses".into()))["analyses"],
            json!([])
        );
        let _ = std::fs::remove_dir_all(&proot);
    }

    #[test]
    fn template_library_routes() {
        let q = idle_jobs();
        // read-only routes on the real repository
        let real = root();
        let get = |p: &str| route(&Method::Get, p, "", &real, &q);
        let list = body_json(&get("/api/analysis/templates"));
        let ids: Vec<&str> = list["templates"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["origin"] == "builtin")
            .map(|t| t["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"photopeak_fwhm"), "{list}");
        assert_eq!(list["invalid"], json!([]));
        let src = body_json(&get("/api/analysis/template/builtin/photopeak_fwhm/cpp"));
        assert_eq!(src["file"], "analysis.C");
        assert!(src["source"].as_str().unwrap().contains("void analysis()"));
        for (p, code) in [
            ("/api/analysis/template/builtin/photopeak_fwhm/rust", 400),
            ("/api/analysis/template/builtin/nope/python", 404),
            ("/api/analysis/template/builtin/../templates/python", 400),
            ("/api/analysis/template/builtin/..%2Fx/python", 404),
            ("/api/analysis/template/system/photopeak_fwhm/python", 404),
            ("/api/analysis/nothing", 404),
        ] {
            assert_eq!(get(p).code, code, "{p}");
        }
        let env = body_json(&get("/api/analysis/env"));
        assert!(env["max_mem_mb"].as_u64().unwrap() >= env["default_mem_mb"].as_u64().unwrap());

        // writes go to a throwaway root with one built-in template
        let proot = std::env::temp_dir().join(format!("df_server_tpl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&proot);
        let b = proot.join("analysis/templates/base_fit");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            b.join("template.json"),
            r#"{"id":"base_fit","title":"Base","description":"","applies_to":["study"],"languages":["python"]}"#,
        )
        .unwrap();
        std::fs::write(b.join("analysis.py"), "ORIGINAL").unwrap();
        let post = |p: &str, body: &str| route(&Method::Post, p, body, &proot, &q);
        assert!(requires_client_header(&Method::Post, "/api/analysis/user"));
        assert!(requires_client_header(
            &Method::Post,
            "/api/analysis/user/x/delete"
        ));
        let saved = post(
            "/api/analysis/user",
            r#"{"id":"my_fit","lang":"python","source":"X = 1","derived_from":"base_fit"}"#,
        );
        assert_eq!(saved.code, 200, "{}", String::from_utf8_lossy(&saved.body));
        assert_eq!(body_json(&saved)["origin"], "user");
        assert_eq!(body_json(&saved)["derived_from"], "base_fit");
        let src = body_json(&route(
            &Method::Get,
            "/api/analysis/template/user/my_fit/python",
            "",
            &proot,
            &q,
        ));
        assert_eq!(src["source"], "X = 1");
        assert_eq!(
            post(
                "/api/analysis/user",
                r#"{"id":"../templates/base_fit","lang":"python","source":"x"}"#
            )
            .code,
            400
        );
        assert_eq!(
            post(
                "/api/analysis/user",
                r#"{"id":"a","lang":"python","source":"x","evil":1}"#
            )
            .code,
            400
        );
        assert_eq!(
            std::fs::read_to_string(b.join("analysis.py")).unwrap(),
            "ORIGINAL"
        );
        assert_eq!(post("/api/analysis/user/nope/delete", "").code, 404);
        assert_eq!(post("/api/analysis/user/..%2Fx/delete", "").code, 400);
        assert_eq!(post("/api/analysis/user/my_fit/delete", "").code, 200);
        assert!(!proot.join("analysis/user/my_fit").exists());
        assert!(b.join("analysis.py").is_file());
        let _ = std::fs::remove_dir_all(&proot);
    }

    /// `POST /api/fem`: a project without `physics` is invalid; with one, the FEM job runs the
    /// cached FEM stages and returns the physics report (real runner, temporary root).
    #[test]
    fn fem_job_runs_the_physics_block() {
        let troot = std::env::temp_dir().join("df_server_fem_job_test");
        let _ = std::fs::remove_dir_all(&troot);
        std::fs::create_dir_all(&troot).unwrap();
        let ids = Arc::new(AtomicU64::new(1));
        let q = Queues {
            study: JobManager::new_study(
                Arc::new(|_: &ProjectFile, _: &RunOptions, _: &mut dyn RunHooks| Ok(json!({}))),
                20,
                Arc::clone(&ids),
            ),
            scripts: None,
            fem: Some(JobManager::with_config(
                fem_runner(troot.clone()),
                20,
                JobConfig {
                    kind: "fem",
                    stages: &FEM_STAGES,
                    ids,
                },
            )),
            sweep: None,
            opt: None,
        };
        let mut proj: Value = serde_json::from_str(&example_text()).unwrap();
        let post = |b: &str| route(&Method::Post, "/api/fem", b, &troot, &q);
        assert_eq!(post(&proj.to_string()).code, 422);
        proj["physics"] = json!({
            "mesh": {"kind": "box", "size_mm": [4, 4, 2], "cells": [3, 3, 3]},
            "materials": {"1": {"eps_r": 10.9, "k_w_mk": 6.2}},
            "electrostatics": {"electrodes": {"5": 0, "6": -500}},
            "heat": {"boundaries": {"5": {"type": "temperature", "t_k": 300}}}
        });
        let r = post(&proj.to_string());
        assert_eq!(r.code, 202, "{}", String::from_utf8_lossy(&r.body));
        let id = serde_json::from_slice::<Value>(&r.body).unwrap()["job_id"]
            .as_u64()
            .unwrap();
        let mut snap = Value::Null;
        for _ in 0..200 {
            snap = q.snapshot(id).unwrap();
            if snap["status"] != "queued" && snap["status"] != "running" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(snap["status"], "done", "{snap}");
        assert_eq!(snap["kind"], "fem");
        let ph = &snap["result"]["physics"];
        assert_eq!(ph["electrostatics"]["field"]["readout"], 6);
        assert!(ph["heat"]["temperature_k"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&troot);
    }

    /// Queue with a fake sweep runner: 25 ms per point, progress per point, stops on cancel.
    fn sweep_queue() -> Queues {
        let ids = Arc::new(AtomicU64::new(1));
        let fake: PayloadRunner<df_server::SweepJob> =
            Arc::new(|job: &df_server::SweepJob, h: &mut dyn RunHooks| {
                let n = job.request.values.len() as u64;
                for i in 0..n {
                    if !h.progress("sweep", i, n) {
                        return Err(df_orchestrator::sweep::SWEEP_CANCELLED.to_string());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Ok(json!({ "points": n }))
            });
        let mut q = Queues::studies_only(JobManager::new_study(
            Arc::new(|_: &ProjectFile, _: &RunOptions, _: &mut dyn RunHooks| Ok(json!({}))),
            20,
            Arc::clone(&ids),
        ));
        q.sweep = Some(JobManager::with_config(
            fake,
            20,
            JobConfig {
                kind: "sweep",
                stages: &["sweep"],
                ids,
            },
        ));
        q
    }

    fn sweep_body(values: &[f64]) -> String {
        let project: Value = serde_json::from_str(&example_text()).unwrap();
        let parameter = project["parameters"]
            .as_object()
            .unwrap()
            .keys()
            .next()
            .unwrap()
            .clone();
        json!({ "project": project, "parameter": parameter, "values": values }).to_string()
    }

    fn wait_job(q: &Queues, id: u64, want: &str) -> Value {
        let t0 = Instant::now();
        loop {
            let s = q.snapshot(id).unwrap();
            if s["status"] == want {
                return s;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "{s}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// `POST /api/sweep` queues the sweep (202 + job_id) and rejects bad requests up front.
    #[test]
    fn sweep_is_queued_and_reports_progress() {
        let q = sweep_queue();
        let r = root();
        let post = |b: &str| route(&Method::Post, "/api/sweep", b, &r, &q);
        assert_eq!(post("{").code, 400);
        let bad_param = sweep_body(&[1.0]).replace("\"parameter\":\"", "\"parameter\":\"zz_");
        assert_eq!(post(&bad_param).code, 400);
        assert_eq!(post(&sweep_body(&[])).code, 400);
        assert_eq!(post(&sweep_body(&[1.0; 33])).code, 400);

        let sub = post(&sweep_body(&[1.0; 30]));
        assert_eq!(sub.code, 202, "{}", String::from_utf8_lossy(&sub.body));
        let id = body_json(&sub)["job_id"].as_u64().unwrap();
        // identical active request is de-duplicated
        let dup = body_json(&post(&sweep_body(&[1.0; 30])));
        assert_eq!(
            (dup["job_id"].as_u64().unwrap(), &dup["deduplicated"]),
            (id, &json!(true))
        );

        // progress shows up while running
        let t0 = Instant::now();
        let frac = loop {
            let s = q.snapshot(id).unwrap();
            if let Some(f) = s["progress"]["fraction"].as_f64().filter(|f| *f > 0.0) {
                assert_eq!(s["kind"], "sweep");
                assert_eq!(s["progress"]["stage"], "sweep");
                assert_eq!(s["progress"]["total"], 30);
                break f;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "{s}");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(frac > 0.0 && frac < 1.0, "{frac}");
        let done = wait_job(&q, id, "done");
        assert_eq!(done["result"]["points"], 30);
    }

    /// `POST /api/job/{id}/cancel` stops a running sweep and drops a queued one.
    #[test]
    fn sweep_job_can_be_cancelled() {
        let q = sweep_queue();
        let r = root();
        let submit = |b: String| {
            let rep = route(&Method::Post, "/api/sweep", &b, &r, &q);
            assert_eq!(rep.code, 202);
            body_json(&rep)["job_id"].as_u64().unwrap()
        };
        let cancel = |id: u64| {
            let rep = route(&Method::Post, &format!("/api/job/{id}/cancel"), "", &r, &q);
            (rep.code, body_json(&rep))
        };
        let running = submit(sweep_body(&[1.0; 30]));
        let queued = submit(sweep_body(&[2.0; 30]));
        wait_job(&q, running, "running");

        let (code, v) = cancel(queued);
        assert_eq!((code, v["state"].as_str()), (200, Some("cancelled")));
        let (code, v) = cancel(running);
        assert_eq!((code, v["state"].as_str()), (200, Some("cancelling")));
        let s = wait_job(&q, running, "cancelled");
        assert!(s["result"].is_null(), "{s}");
        // a finished job cannot be cancelled again
        assert_eq!(cancel(running).0, 409);
    }

    /// Queue with the real opt runner.
    fn opt_queue() -> Queues {
        let ids = Arc::new(AtomicU64::new(1));
        Queues {
            study: JobManager::new_study(
                Arc::new(|_: &ProjectFile, _: &RunOptions, _: &mut dyn RunHooks| Ok(json!({}))),
                20,
                Arc::clone(&ids),
            ),
            scripts: None,
            fem: None,
            sweep: None,
            opt: Some(JobManager::with_config(
                opt_runner(),
                20,
                JobConfig {
                    kind: "opt",
                    stages: &df_server::opt_api::OPT_STAGES,
                    ids,
                },
            )),
        }
    }

    /// `POST /api/opt` rejects bad bodies up front, queues good ones (202) and
    /// de-duplicates an identical active request.
    #[test]
    fn opt_is_queued_validates_and_dedups() {
        let q = opt_queue();
        let r = root();
        let post = |b: &str| route(&Method::Post, "/api/opt", b, &r, &q);
        assert_eq!(post("{").code, 400);
        assert_eq!(post(r#"{"mode":"zz"}"#).code, 400);
        assert_eq!(post(r#"{"benchmark":"zz"}"#).code, 400);
        // heavy enough to still be active when the duplicate arrives
        let heavy = r#"{"mode":"bayes","benchmark":"branin","seed":1,"n_init":8,"n_iter":256}"#;
        let sub = post(heavy);
        assert_eq!(sub.code, 202, "{}", String::from_utf8_lossy(&sub.body));
        let id = body_json(&sub)["job_id"].as_u64().unwrap();
        let dup = body_json(&post(heavy));
        assert_eq!(
            (dup["job_id"].as_u64().unwrap(), &dup["deduplicated"]),
            (id, &json!(true))
        );
    }

    /// An opt job runs to `done` with a result, and can be cancelled while running.
    #[test]
    fn opt_job_runs_and_can_be_cancelled() {
        let q = opt_queue();
        let r = root();
        let post = |b: &str| route(&Method::Post, "/api/opt", b, &r, &q);
        let uq = r#"{"mode":"uq","benchmark":"ishigami","seed":1,"n_samples":64}"#;
        let sub = post(uq);
        assert_eq!(sub.code, 202);
        let id = body_json(&sub)["job_id"].as_u64().unwrap();
        let done = wait_job(&q, id, "done");
        assert_eq!(done["kind"], "opt");
        assert_eq!(done["result"]["n"], 64);

        let heavy = r#"{"mode":"bayes","benchmark":"branin","seed":2,"n_init":8,"n_iter":256}"#;
        let sub = post(heavy);
        assert_eq!(sub.code, 202);
        let hid = body_json(&sub)["job_id"].as_u64().unwrap();
        wait_job(&q, hid, "running");
        let cancel = route(&Method::Post, &format!("/api/job/{hid}/cancel"), "", &r, &q);
        assert_eq!(cancel.code, 200);
        let s = wait_job(&q, hid, "cancelled");
        assert!(s["result"].is_null(), "{s}");
    }
}
