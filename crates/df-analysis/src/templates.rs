//! Analysis templates: `analysis/templates/<id>/{template.json, analysis.py, analysis.C}`.
//!
//! Built-in templates are read-only; user copies (EA.6) use the same layout under
//! `analysis/user/<id>/`.
use crate::script::ScriptLang;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const TEMPLATE_FILE: &str = "template.json";
/// Run kinds a template may target (`RunKind` names).
pub const RUN_KINDS: [&str; 2] = ["study", "sweep"];

/// `template.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateMeta {
    pub id: String,
    pub title: String,
    pub description: String,
    /// Run kinds the template works on.
    pub applies_to: Vec<String>,
    /// Run files the template reads (must be in the run's manifest).
    #[serde(default)]
    pub requires: Vec<String>,
    pub languages: Vec<ScriptLang>,
    /// Files the template writes to its output directory.
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Editable settings at the top of the script → explanation.
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    /// For user copies: the template it was derived from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<String>,
}

/// A template found on disk.
#[derive(Debug, Clone, Serialize)]
pub struct Template {
    #[serde(flatten)]
    pub meta: TemplateMeta,
    /// "builtin" or "user".
    pub origin: &'static str,
    #[serde(skip)]
    pub dir: PathBuf,
}

impl Template {
    pub fn source_path(&self, lang: ScriptLang) -> Option<PathBuf> {
        self.meta
            .languages
            .contains(&lang)
            .then(|| self.dir.join(lang.file_name()))
    }

    pub fn source(&self, lang: ScriptLang) -> Result<String, String> {
        let p = self
            .source_path(lang)
            .ok_or_else(|| format!("template '{}' has no {lang:?} version", self.meta.id))?;
        fs::read_to_string(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))
    }

    /// True if the template can run on a run of this kind.
    pub fn applies_to(&self, kind: &str) -> bool {
        self.meta.applies_to.iter().any(|k| k == kind)
    }
}

/// Template / user-file ids: lowercase ASCII, digits and `_`, 1–48 chars, starting with a letter.
/// Used directly as a directory name, so nothing else is allowed.
pub fn valid_template_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Problems of one template directory (empty = valid).
pub fn check_template(dir: &Path, meta: &TemplateMeta) -> Vec<String> {
    let mut issues = Vec::new();
    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !valid_template_id(&meta.id) {
        issues.push(format!(
            "id '{}' must be lowercase letters, digits and _",
            meta.id
        ));
    }
    if meta.id != dir_name {
        issues.push(format!(
            "id '{}' does not match directory '{dir_name}'",
            meta.id
        ));
    }
    if meta.title.trim().is_empty() {
        issues.push("title is empty".into());
    }
    if meta.applies_to.is_empty() {
        issues.push("applies_to is empty".into());
    }
    for k in &meta.applies_to {
        if !RUN_KINDS.contains(&k.as_str()) {
            issues.push(format!("applies_to: unknown run kind '{k}'"));
        }
    }
    if meta.languages.is_empty() {
        issues.push("languages is empty".into());
    }
    for lang in &meta.languages {
        if !dir.join(lang.file_name()).is_file() {
            issues.push(format!("{} is missing", lang.file_name()));
        }
    }
    for name in meta.requires.iter().chain(&meta.outputs) {
        if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
            issues.push(format!("'{name}' must be a plain file name"));
        }
    }
    issues
}

fn read_meta(dir: &Path) -> Result<TemplateMeta, String> {
    let p = dir.join(TEMPLATE_FILE);
    let text = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

/// Loads every template directory under `root` (missing root → empty list).
/// Invalid templates are returned in the second list with their problems, not silently dropped.
pub fn load_dir(root: &Path, origin: &'static str) -> (Vec<Template>, Vec<(String, Vec<String>)>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    let Ok(rd) = fs::read_dir(root) else {
        return (ok, bad);
    };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match read_meta(&dir) {
            Ok(meta) => {
                let issues = check_template(&dir, &meta);
                if issues.is_empty() {
                    ok.push(Template { meta, origin, dir });
                } else {
                    bad.push((name, issues));
                }
            }
            Err(e) => bad.push((name, vec![e])),
        }
    }
    (ok, bad)
}

/// Built-in templates (`<analysis>/templates`) followed by user copies (`<analysis>/user`).
pub fn list(analysis_dir: &Path) -> (Vec<Template>, Vec<(String, Vec<String>)>) {
    let (mut all, mut bad) = load_dir(&analysis_dir.join("templates"), "builtin");
    let (user, ubad) = load_dir(&analysis_dir.join("user"), "user");
    all.extend(user);
    bad.extend(ubad);
    (all, bad)
}

/// Finds a template by origin and id (the id is validated before touching the file system).
pub fn find(analysis_dir: &Path, origin: &str, id: &str) -> Option<Template> {
    if !valid_template_id(id) {
        return None;
    }
    let (sub, origin) = match origin {
        "builtin" => ("templates", "builtin"),
        "user" => ("user", "user"),
        _ => return None,
    };
    let dir = analysis_dir.join(sub).join(id);
    let meta = read_meta(&dir).ok()?;
    check_template(&dir, &meta)
        .is_empty()
        .then_some(Template { meta, origin, dir })
}

// ------------------------------------------------------------------ user copies

/// Largest script accepted for a user copy.
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;

/// Body of `POST /api/analysis/user`: save (create or update) one language of a user copy.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveUserRequest {
    pub id: String,
    pub lang: ScriptLang,
    pub source: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Built-in template this copy starts from (only used when the copy is new).
    #[serde(default)]
    pub derived_from: Option<String>,
    #[serde(default)]
    pub applies_to: Option<Vec<String>>,
}

/// Saves a user copy under `<analysis>/user/<id>/`. Built-in templates are never written:
/// they live in a different directory and only their metadata is read for a new copy.
/// The other language file of an existing copy is kept.
pub fn save_user(analysis_dir: &Path, req: &SaveUserRequest) -> Result<Template, String> {
    if !valid_template_id(&req.id) {
        return Err(format!(
            "invalid name '{}': use 1–48 lowercase letters, digits and _, starting with a letter",
            req.id
        ));
    }
    if req.source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "script is larger than {} KiB",
            MAX_SOURCE_BYTES / 1024
        ));
    }
    let dir = analysis_dir.join("user").join(&req.id);
    let mut meta = match read_meta(&dir) {
        Ok(m) => m,
        Err(_) if dir.join(TEMPLATE_FILE).exists() => {
            return Err(format!(
                "user copy '{}' has a broken {TEMPLATE_FILE}",
                req.id
            ))
        }
        Err(_) => match req.derived_from.as_deref() {
            Some(base) => {
                let t = find(analysis_dir, "builtin", base)
                    .ok_or_else(|| format!("no built-in template '{base}'"))?;
                TemplateMeta {
                    id: req.id.clone(),
                    title: format!("{} (copy)", t.meta.title),
                    languages: Vec::new(),
                    derived_from: Some(base.to_string()),
                    ..t.meta
                }
            }
            None => TemplateMeta {
                id: req.id.clone(),
                title: req.id.clone(),
                description: String::new(),
                applies_to: vec!["study".into()],
                requires: Vec::new(),
                languages: Vec::new(),
                outputs: Vec::new(),
                settings: BTreeMap::new(),
                derived_from: None,
            },
        },
    };
    if let Some(t) = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        meta.title = t.chars().take(200).collect();
    }
    if let Some(d) = &req.description {
        meta.description = d.chars().take(4000).collect();
    }
    if let Some(a) = &req.applies_to {
        meta.applies_to = a.clone();
    }
    if !meta.languages.contains(&req.lang) {
        meta.languages.push(req.lang);
        meta.languages.sort_by_key(|l| matches!(l, ScriptLang::Cpp));
    }
    // Validate the result before writing anything (the new source file counts as present).
    let issues: Vec<String> = check_template(&dir, &meta)
        .into_iter()
        .filter(|i| *i != format!("{} is missing", req.lang.file_name()))
        .collect();
    if !issues.is_empty() {
        return Err(issues.join("; "));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    df_orchestrator::cache::atomic_write(&dir.join(req.lang.file_name()), req.source.as_bytes())?;
    let json = serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?;
    df_orchestrator::cache::atomic_write(&dir.join(TEMPLATE_FILE), &json)?;
    Ok(Template {
        meta,
        origin: "user",
        dir,
    })
}

/// Deletes a user copy. Only `<analysis>/user/<id>/` with a `template.json` can be removed.
pub fn delete_user(analysis_dir: &Path, id: &str) -> Result<(), String> {
    if !valid_template_id(id) {
        return Err(format!("invalid name '{id}'"));
    }
    let dir = analysis_dir.join("user").join(id);
    let meta = dir.join(TEMPLATE_FILE);
    if !meta.is_file() || fs::symlink_metadata(&dir).map_or(true, |m| !m.is_dir()) {
        return Err(format!("no user copy '{id}'"));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("cannot delete {}: {e}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn template_ids_are_safe_directory_names() {
        for ok in ["photopeak_fwhm", "a", "my_fit2"] {
            assert!(valid_template_id(ok), "{ok}");
        }
        for bad in [
            "", "..", "a/b", "a\\b", "A", "1abc", "_x", "a-b", "a.b", "a b", "ä",
        ] {
            assert!(!valid_template_id(bad), "{bad}");
        }
        assert!(!valid_template_id(&"a".repeat(49)));
    }

    #[test]
    fn builtin_templates_are_valid_and_complete() {
        let (all, bad) = list(&repo().join("analysis"));
        assert!(bad.is_empty(), "invalid templates: {bad:?}");
        let ids: Vec<&str> = all
            .iter()
            .filter(|t| t.origin == "builtin")
            .map(|t| t.meta.id.as_str())
            .collect();
        for want in [
            "light_collection",
            "mca_calibration",
            "photopeak_fwhm",
            "pulse_shape",
            "sweep_compare",
        ] {
            assert!(ids.contains(&want), "missing template {want}: {ids:?}");
        }
        for t in all.iter().filter(|t| t.origin == "builtin") {
            // every built-in template ships both a Python and a ROOT version
            assert_eq!(
                t.meta.languages,
                [ScriptLang::Python, ScriptLang::Cpp],
                "{}",
                t.meta.id
            );
            assert!(!t.meta.outputs.is_empty(), "{}", t.meta.id);
            assert!(
                t.meta.outputs.iter().any(|o| o == "report.md"),
                "{}",
                t.meta.id
            );
            let py = t.source(ScriptLang::Python).unwrap();
            let cpp = t.source(ScriptLang::Cpp).unwrap();
            assert!(py.contains("import detforge"), "{}", t.meta.id);
            assert!(cpp.contains("#include \"detforge.h\""), "{}", t.meta.id);
            assert!(cpp.contains("void analysis()"), "{}", t.meta.id);
            // settings documented in template.json exist in the Python source
            for key in t.meta.settings.keys() {
                assert!(py.contains(&format!("{key} =")), "{}: {key}", t.meta.id);
            }
        }
    }

    #[test]
    fn invalid_template_is_reported_not_dropped() {
        let d = std::env::temp_dir().join(format!("df_tpl_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let good = d.join("templates/good_one");
        fs::create_dir_all(&good).unwrap();
        fs::write(
            good.join(TEMPLATE_FILE),
            r#"{"id":"good_one","title":"t","description":"d","applies_to":["study"],"languages":["python"]}"#,
        )
        .unwrap();
        fs::write(good.join("analysis.py"), "import detforge\n").unwrap();
        let bad = d.join("templates/wrong_dir");
        fs::create_dir_all(&bad).unwrap();
        fs::write(
            bad.join(TEMPLATE_FILE),
            r#"{"id":"other","title":"t","description":"d","applies_to":["galaxy"],"languages":["cpp"],"outputs":["../x"]}"#,
        )
        .unwrap();
        let junk = d.join("templates/junk");
        fs::create_dir_all(&junk).unwrap();
        fs::write(junk.join(TEMPLATE_FILE), "{").unwrap();

        let (ok, issues) = list(&d);
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].meta.id, "good_one");
        assert!(ok[0].applies_to("study") && !ok[0].applies_to("sweep"));
        assert!(ok[0].source(ScriptLang::Cpp).is_err());
        assert_eq!(issues.len(), 2);
        let wrong = &issues.iter().find(|(n, _)| n == "wrong_dir").unwrap().1;
        let text = wrong.join("; ");
        for frag in [
            "does not match",
            "galaxy",
            "analysis.C is missing",
            "plain file name",
        ] {
            assert!(text.contains(frag), "{frag} not in {text}");
        }
        assert!(find(&d, "builtin", "good_one").is_some());
        assert!(find(&d, "builtin", "wrong_dir").is_none());
        assert!(find(&d, "builtin", "../templates/good_one").is_none());
        assert!(find(&d, "user", "good_one").is_none());
        assert!(find(&d, "other", "good_one").is_none());
        let _ = fs::remove_dir_all(&d);
    }

    /// Runs every built-in template (Python and ROOT) on a real LOD-0 study and sweep archive.
    /// Needs the WSL `detforge` env + ROOT (tools/setup_analysis_env.sh, probe_env.py).
    #[test]
    #[ignore]
    fn real_wsl_all_templates_run_on_real_archives() {
        use crate::script::{new_analysis_id, run_script, ScriptEnv, ScriptRequest};
        let repo = repo();
        let env = ScriptEnv::load_or_default(&repo.join("env_profile.json"));
        assert_ne!(env.python, "python3", "run probe_env.py first");
        let d = std::env::temp_dir().join(format!("df_tpl_wsl_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let catalog = df_catalog::Catalog::load_from_dir(&repo.join("library")).unwrap();
        let mut proj: df_schema::ProjectFile = serde_json::from_str(
            &fs::read_to_string(repo.join("examples/lyso_sipm_tia.dfproj.json")).unwrap(),
        )
        .unwrap();
        proj.source.events = 3000;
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
        crate::write_study_run(&d, "study", &input, &Default::default(), 0).unwrap();
        let sweep = orch
            .run_sweep(
                &proj,
                &catalog,
                &df_orchestrator::SweepRequest {
                    parameter: "R_f".into(),
                    values: vec![30.0, 60.0, 120.0, 240.0],
                },
                &opts,
            )
            .unwrap();
        crate::write_sweep_run(&d, "sweep", &proj, &opts, &sweep, 0).unwrap();

        let lib = repo.join("analysis/lib");
        let (all, _) = list(&repo.join("analysis"));
        let mut ran = 0;
        for t in all.iter().filter(|t| t.origin == "builtin") {
            let run_id = if t.applies_to("study") {
                "study"
            } else {
                "sweep"
            };
            let mut results = Vec::new();
            for &lang in &t.meta.languages {
                let req = ScriptRequest {
                    run_id: run_id.into(),
                    lang,
                    source: t.source(lang).unwrap(),
                    name: t.meta.id.clone(),
                    timeout_s: Some(300),
                    mem_mb: None,
                };
                let aid = new_analysis_id(&d, run_id).unwrap();
                let rec = run_script(&d, &lib, &aid, &req, &env, &mut ()).unwrap();
                assert_eq!(rec.status, "done", "{} {lang:?}: {rec:?}", t.meta.id);
                assert!(!rec.input_modified, "{} {lang:?}", t.meta.id);
                let names: Vec<&str> = rec.outputs.iter().map(|o| o.name.as_str()).collect();
                for want in &t.meta.outputs {
                    assert!(
                        names.contains(&want.as_str()),
                        "{} {lang:?}: {want} not in {names:?}",
                        t.meta.id
                    );
                }
                // every template prints one summary line of numbers; both languages must agree
                let last = rec
                    .stdout_tail
                    .lines()
                    .rev()
                    .find(|l| {
                        !l.trim().is_empty()
                            && !l.starts_with("Info in")
                            && !l.starts_with("Processing")
                    })
                    .unwrap_or("")
                    .to_string();
                results.push(last);
                ran += 1;
            }
            let nums = |l: &str| -> Vec<f64> {
                l.split_whitespace()
                    .filter_map(|w| w.parse().ok())
                    .collect()
            };
            let (a, b) = (nums(&results[0]), nums(&results[1]));
            assert_eq!(a.len(), b.len(), "{}: {results:?}", t.meta.id);
            for (x, y) in a.iter().zip(&b) {
                let tol = 0.05 * x.abs().max(y.abs()).max(1e-9);
                assert!(
                    (x - y).abs() <= tol,
                    "{}: python {x} vs root {y} ({results:?})",
                    t.meta.id
                );
            }
        }
        assert_eq!(ran, 10);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn user_copies_never_touch_builtin_templates() {
        let d = std::env::temp_dir().join(format!("df_tpl_user_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let b = d.join("templates/base_fit");
        fs::create_dir_all(&b).unwrap();
        let base_meta = r#"{"id":"base_fit","title":"Base","description":"d","applies_to":["sweep"],"languages":["python","cpp"],"outputs":["report.md"],"settings":{"K":"k"}}"#;
        fs::write(b.join(TEMPLATE_FILE), base_meta).unwrap();
        fs::write(b.join("analysis.py"), "ORIGINAL\n").unwrap();
        fs::write(b.join("analysis.C"), "ORIGINAL\n").unwrap();
        let req = |id: &str, lang, src: &str, from: Option<&str>| SaveUserRequest {
            id: id.into(),
            lang,
            source: src.into(),
            title: None,
            description: None,
            derived_from: from.map(String::from),
            applies_to: None,
        };

        // a copy with the same id as the built-in lands in user/, metadata inherited
        let t = save_user(
            &d,
            &req("base_fit", ScriptLang::Python, "K = 2\n", Some("base_fit")),
        )
        .unwrap();
        assert_eq!(t.origin, "user");
        assert_eq!(t.meta.title, "Base (copy)");
        assert_eq!(t.meta.applies_to, ["sweep"]);
        assert_eq!(t.meta.languages, [ScriptLang::Python]);
        assert_eq!(t.meta.derived_from.as_deref(), Some("base_fit"));
        assert_eq!(
            fs::read_to_string(b.join("analysis.py")).unwrap(),
            "ORIGINAL\n"
        );
        assert_eq!(
            fs::read_to_string(b.join(TEMPLATE_FILE)).unwrap(),
            base_meta
        );
        assert_eq!(
            fs::read_to_string(d.join("user/base_fit/analysis.py")).unwrap(),
            "K = 2\n"
        );

        // adding the C++ version keeps the Python file; title override sticks
        let mut r = req("base_fit", ScriptLang::Cpp, "void analysis() {}\n", None);
        r.title = Some("  Mine ".into());
        let t = save_user(&d, &r).unwrap();
        assert_eq!(t.meta.languages, [ScriptLang::Python, ScriptLang::Cpp]);
        assert_eq!(t.meta.title, "Mine");
        assert_eq!(t.source(ScriptLang::Python).unwrap(), "K = 2\n");
        let (all, bad) = list(&d);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(
            all.iter()
                .map(|t| (t.origin, t.meta.id.as_str()))
                .collect::<Vec<_>>(),
            [("builtin", "base_fit"), ("user", "base_fit")]
        );

        // a fresh copy without a base
        let t = save_user(&d, &req("scratch", ScriptLang::Python, "print(1)\n", None)).unwrap();
        assert_eq!(t.meta.applies_to, ["study"]);

        // rejected requests write nothing
        for bad in [
            "../templates/base_fit",
            "Base",
            "",
            "a/b",
            "x".repeat(60).as_str(),
        ] {
            assert!(
                save_user(&d, &req(bad, ScriptLang::Python, "x", None)).is_err(),
                "{bad}"
            );
        }
        assert!(save_user(&d, &req("new_one", ScriptLang::Python, "x", Some("nope"))).is_err());
        assert!(save_user(
            &d,
            &req("new_one", ScriptLang::Python, "x", Some("../user/scratch"))
        )
        .is_err());
        let big = "x".repeat(MAX_SOURCE_BYTES + 1);
        assert!(save_user(&d, &req("new_one", ScriptLang::Python, &big, None)).is_err());
        let mut r = req("new_one", ScriptLang::Python, "x", None);
        r.applies_to = Some(vec!["galaxy".into()]);
        assert!(save_user(&d, &r).is_err());
        assert!(!d.join("user/new_one").exists());
        assert_eq!(
            fs::read_to_string(b.join("analysis.py")).unwrap(),
            "ORIGINAL\n"
        );

        // delete: only user copies
        assert!(delete_user(&d, "../templates/base_fit").is_err());
        assert!(delete_user(&d, "nope").is_err());
        delete_user(&d, "base_fit").unwrap();
        assert!(!d.join("user/base_fit").exists());
        assert!(b.join("analysis.py").is_file());
        let _ = fs::remove_dir_all(&d);
    }
}
