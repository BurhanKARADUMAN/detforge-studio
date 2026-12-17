//! Analysis engine (EA): run archive and export (`runs/<run_id>/`), sandboxed analysis
//! script jobs and the template library (`analysis/templates`, `analysis/user`).
pub mod archive;
pub mod builtin;
pub mod envcheck;
pub mod export;
mod plot;
pub mod report;
pub mod runs;
pub mod script;
pub mod templates;

pub use archive::{
    new_run_id, read_manifest, valid_run_id, write_study_run, write_sweep_run, ArchiveLimits,
    Column, FileEntry, RunKind, RunManifest, RunOptionsInfo, Skipped, StudyRunInput, Truncation,
    MANIFEST_FILE, RUN_SCHEMA,
};

use df_orchestrator::cache::now_unix;
use df_orchestrator::{RunOptions, SweepReport};
use df_schema::ProjectFile;
use std::path::PathBuf;

/// Default total size of `runs/` before the oldest unpinned runs are removed.
pub const DEFAULT_RUNS_MAX_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Where and how finished runs are archived.
#[derive(Debug, Clone)]
pub struct ArchiveConfig {
    pub runs_dir: PathBuf,
    pub limits: ArchiveLimits,
    /// `None` disables the automatic size limit.
    pub max_total_bytes: Option<u64>,
}

impl ArchiveConfig {
    pub fn new(runs_dir: PathBuf) -> Self {
        Self {
            runs_dir,
            limits: ArchiveLimits::default(),
            max_total_bytes: Some(DEFAULT_RUNS_MAX_BYTES),
        }
    }

    fn prepare(&self) -> Result<String, String> {
        std::fs::create_dir_all(&self.runs_dir)
            .map_err(|e| format!("Failed creating '{}': {e}", self.runs_dir.display()))?;
        Ok(new_run_id(&self.runs_dir, now_unix()))
    }

    /// Applies the size limit after a write. A failure only costs disk space, so it is logged.
    fn enforce(&self, keep: &str) {
        if let Some(max) = self.max_total_bytes {
            if let Err(e) = runs::enforce_limit(&self.runs_dir, max, Some(keep), now_unix()) {
                eprintln!("runs size limit: {e}");
            }
        }
    }
}

/// Archives a finished study under a fresh run id, then applies the size limit.
pub fn archive_study(cfg: &ArchiveConfig, input: &StudyRunInput) -> Result<RunManifest, String> {
    let id = cfg.prepare()?;
    let tagged;
    let input = if std::env::var_os("DF_TEST_RUN").is_some_and(|v| v == "1") {
        // Test runs must not mix into the user's history: they are labelled and prunable.
        tagged = StudyRunInput {
            label: "test",
            ..*input
        };
        &tagged
    } else {
        input
    };
    let m = write_study_run(&cfg.runs_dir, &id, input, &cfg.limits, now_unix())?;
    cfg.enforce(&m.run_id);
    Ok(m)
}

/// Archives a finished sweep under a fresh run id, then applies the size limit.
pub fn archive_sweep(
    cfg: &ArchiveConfig,
    project: &ProjectFile,
    opts: &RunOptions,
    sweep: &SweepReport,
) -> Result<RunManifest, String> {
    let id = cfg.prepare()?;
    let m = write_sweep_run(&cfg.runs_dir, &id, project, opts, sweep, now_unix())?;
    cfg.enforce(&m.run_id);
    Ok(m)
}
