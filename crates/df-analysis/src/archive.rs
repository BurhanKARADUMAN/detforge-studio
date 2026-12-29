//! Run archive: every finished study or sweep is written to `runs/<run_id>/`.
//!
//! Layout (schema `detforge.run/v1`, documented in `docs/manual/veri-bicimi.md`):
//! `manifest.json` lists every file with format, size, SHA-256, row count and column units.
//! The archive is built in a hidden `runs/.tmp-<id>-<pid>/` directory and renamed into place
//! with the manifest written last, so a directory named like a run id with a parsable
//! manifest is always complete.

use df_orchestrator::{RunOptions, StudyData, StudyReport, SweepReport};
use df_schema::{FidelityLevel, ProjectFile};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub const RUN_SCHEMA: &str = "detforge.run/v1";
pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunKind {
    Study,
    Sweep,
}

/// One CSV column. `unit` is empty for dimensionless or categorical columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(default)]
    pub unit: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Path relative to the run directory, `/`-separated.
    pub name: String,
    /// `csv`, `json`, `root`, `spice` or `text`.
    pub format: String,
    pub description: String,
    pub bytes: u64,
    pub sha256: String,
    /// Data rows (header excluded) for CSV files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Truncation {
    pub file: String,
    pub rows_written: u64,
    pub rows_total: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    pub name: String,
    pub bytes: u64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunOptionsInfo {
    pub lod: Option<FidelityLevel>,
    pub spice: Option<String>,
}

impl From<&RunOptions> for RunOptionsInfo {
    fn from(o: &RunOptions) -> Self {
        Self {
            lod: o.lod_override,
            spice: o.spice_preference.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunManifest {
    pub schema: String,
    pub run_id: String,
    pub kind: RunKind,
    pub created_unix: u64,
    pub df_version: String,
    pub project_name: String,
    pub label: String,
    pub options: RunOptionsInfo,
    /// Headline numbers for listings (backends, photopeak, ...); see the data format manual.
    pub summary: serde_json::Value,
    pub files: Vec<FileEntry>,
    #[serde(default)]
    pub truncated: Vec<Truncation>,
    #[serde(default)]
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
    /// `events.csv` keeps at most this many rows (the rest is reported in `truncated`).
    pub max_event_rows: usize,
    /// Engine side files (ROOT, raw CSV) larger than this are not copied (reported in `skipped`).
    pub max_copied_file_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_event_rows: 1_000_000,
            max_copied_file_bytes: 512 * 1024 * 1024,
        }
    }
}

// ------------------------------------------------------------------ run ids

static SEQ: AtomicU32 = AtomicU32::new(0);

/// UTC civil date/time from unix seconds: (year, month, day, hour, minute, second).
pub(crate) fn civil_utc(unix: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (unix / 86_400) as i64;
    let rem = unix % 86_400;
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        (rem % 3600 / 60) as u32,
        (rem % 60) as u32,
    )
}

/// A fresh id `YYYYMMDD-HHMMSS-NNN` (UTC) that does not exist yet under `runs_dir`.
pub fn new_run_id(runs_dir: &Path, now_unix: u64) -> String {
    let (y, mo, d, h, mi, s) = civil_utc(now_unix);
    let stamp = format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}");
    for _ in 0..1000 {
        let n = SEQ.fetch_add(1, Ordering::Relaxed) % 1000;
        let id = format!("{stamp}-{n:03}");
        if !runs_dir.join(&id).exists() {
            return id;
        }
    }
    format!("{stamp}-{}", std::process::id())
}

/// Run ids are restricted so a request can never leave `runs/`.
pub fn valid_run_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

// ------------------------------------------------------------------ writer

struct Hashing<W: Write> {
    inner: W,
    hasher: Sha256,
    bytes: u64,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn col(name: &str, unit: &str, description: &str) -> Column {
    Column {
        name: name.to_string(),
        unit: unit.to_string(),
        description: description.to_string(),
    }
}

struct CsvNum(f64);

impl std::fmt::Display for CsvNum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_finite() {
            write!(f, "{}", self.0)
        } else {
            Ok(())
        }
    }
}

struct CsvOptNum(Option<f64>);

impl std::fmt::Display for CsvOptNum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(v) = self.0 {
            CsvNum(v).fmt(f)
        } else {
            Ok(())
        }
    }
}

struct CsvText<'a>(&'a str);

impl std::fmt::Display for CsvText<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.contains([',', '"', '\n', '\r']) {
            f.write_str("\"")?;
            let mut parts = self.0.split('"');
            if let Some(first) = parts.next() {
                f.write_str(first)?;
                for part in parts {
                    f.write_str("\"\"")?;
                    f.write_str(part)?;
                }
            }
            f.write_str("\"")
        } else {
            f.write_str(self.0)
        }
    }
}

/// CSV number: shortest round-trip form; empty for missing or non-finite values.
fn num(v: f64) -> CsvNum {
    CsvNum(v)
}

fn opt_num(v: Option<f64>) -> CsvOptNum {
    CsvOptNum(v)
}

fn csv_text(s: &str) -> CsvText<'_> {
    CsvText(s)
}

fn header(cols: &[Column]) -> String {
    let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
    names.join(",") + "\n"
}

struct Builder {
    tmp: PathBuf,
    files: Vec<FileEntry>,
    truncated: Vec<Truncation>,
    skipped: Vec<Skipped>,
}

impl Builder {
    fn new(runs_dir: &Path, run_id: &str) -> Result<Self, String> {
        if !valid_run_id(run_id) {
            return Err(format!("invalid run id '{run_id}'"));
        }
        if runs_dir.join(run_id).exists() {
            return Err(format!("run '{run_id}' already exists"));
        }
        let tmp = runs_dir.join(format!(".tmp-{run_id}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp)
            .map_err(|e| format!("Failed creating '{}': {e}", tmp.display()))?;
        Ok(Self {
            tmp,
            files: Vec::new(),
            truncated: Vec::new(),
            skipped: Vec::new(),
        })
    }

    fn open(&self, name: &str) -> Result<(PathBuf, File), String> {
        let path = self.tmp.join(name);
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).map_err(|e| format!("Failed creating '{}': {e}", p.display()))?;
        }
        let f = File::create(&path)
            .map_err(|e| format!("Failed creating '{}': {e}", path.display()))?;
        Ok((path, f))
    }

    /// Streams a file through `body`, which returns the CSV data row count (if any).
    ///
    /// Buffering sits outside `Hashing` so `Sha256::update` and file writes run in 64 KiB
    /// chunks rather than once per formatted CSV field.
    fn write_with(
        &mut self,
        name: &str,
        format: &str,
        description: &str,
        columns: Vec<Column>,
        body: impl FnOnce(&mut dyn Write) -> io::Result<Option<u64>>,
    ) -> Result<(), String> {
        let (path, f) = self.open(name)?;
        let mut w = BufWriter::with_capacity(
            64 * 1024,
            Hashing {
                inner: f,
                hasher: Sha256::new(),
                bytes: 0,
            },
        );
        let rows = body(&mut w).map_err(|e| format!("Failed writing '{}': {e}", path.display()))?;
        let h = w
            .into_inner()
            .map_err(|e| format!("Failed writing '{}': {}", path.display(), e.error()))?;
        self.files.push(FileEntry {
            name: name.to_string(),
            format: format.to_string(),
            description: description.to_string(),
            bytes: h.bytes,
            sha256: hex(&h.hasher.finalize()),
            rows,
            columns,
        });
        Ok(())
    }

    fn write_json<T: Serialize>(
        &mut self,
        name: &str,
        description: &str,
        value: &T,
    ) -> Result<(), String> {
        self.write_with(name, "json", description, Vec::new(), |w| {
            serde_json::to_writer_pretty(w, value).map_err(io::Error::from)?;
            Ok(None)
        })
    }

    /// Copies an engine side file. Missing files are ignored; oversized ones are skipped.
    fn copy(
        &mut self,
        src: &Path,
        name: &str,
        format: &str,
        description: &str,
        limit: u64,
    ) -> Result<(), String> {
        let Ok(md) = fs::metadata(src) else {
            return Ok(());
        };
        if !md.is_file() {
            return Ok(());
        }
        if md.len() > limit {
            self.skipped.push(Skipped {
                name: name.to_string(),
                bytes: md.len(),
                reason: format!("larger than the {limit}-byte copy limit"),
            });
            return Ok(());
        }
        let mut input =
            File::open(src).map_err(|e| format!("Failed opening '{}': {e}", src.display()))?;
        self.write_with(name, format, description, Vec::new(), |w| {
            io::copy(&mut input, w)?;
            Ok(None)
        })
    }

    fn finish(self, runs_dir: &Path, mut manifest: RunManifest) -> Result<RunManifest, String> {
        manifest.files = self.files.clone();
        manifest.truncated = self.truncated.clone();
        manifest.skipped = self.skipped.clone();
        let bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        fs::write(self.tmp.join(MANIFEST_FILE), bytes)
            .map_err(|e| format!("Failed writing manifest: {e}"))?;
        let dest = runs_dir.join(&manifest.run_id);
        fs::rename(&self.tmp, &dest).map_err(|e| {
            format!(
                "Failed moving '{}' to '{}': {e}",
                self.tmp.display(),
                dest.display()
            )
        })?;
        Ok(manifest)
    }
}

/// Runs `build`, removing the temp directory if anything fails.
fn build_run(
    runs_dir: &Path,
    run_id: &str,
    build: impl FnOnce(&mut Builder) -> Result<RunManifest, String>,
) -> Result<RunManifest, String> {
    let mut b = Builder::new(runs_dir, run_id)?;
    let tmp = b.tmp.clone();
    let out = build(&mut b).and_then(|m| b.finish(runs_dir, m));
    if out.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    out
}

// ------------------------------------------------------------------ study runs

pub struct StudyRunInput<'a> {
    pub project: &'a ProjectFile,
    pub opts: &'a RunOptions,
    pub report: &'a StudyReport,
    pub data: &'a StudyData,
    pub label: &'a str,
}

fn event_columns() -> Vec<Column> {
    vec![
        col(
            "event_id",
            "",
            "Primary event number (transport engine numbering)",
        ),
        col("edep_kev", "keV", "Energy deposited in the scintillator"),
        col("interaction", "", "Dominant interaction (e.g. phot, compt)"),
        col("n_optical_photons", "", "Scintillation photons produced"),
        col(
            "n_pe",
            "",
            "Detected photoelectrons (PMT) or fired microcells (SiPM)",
        ),
        col("charge_pc", "pC", "Total sensor output charge"),
        col("tau_rise_ns", "ns", "Pulse rise time constant"),
        col("tau_fall_ns", "ns", "Pulse fall time constant"),
        col(
            "peak_mv",
            "mV",
            "Front-end output peak (after noise and rail clipping)",
        ),
    ]
}

fn write_events(b: &mut Builder, data: &StudyData, max_rows: usize) -> Result<(), String> {
    let t = &data.transport.events;
    let s = &data.sensor.events;
    let p = &data.electronics.peak_voltages_mv;
    if s.len() != t.len() || p.len() != t.len() {
        return Err(format!(
            "event lists are not aligned (transport {}, sensor {}, electronics {})",
            t.len(),
            s.len(),
            p.len()
        ));
    }
    let total = t.len();
    let n = total.min(max_rows);
    let cols = event_columns();
    let head = header(&cols);
    b.write_with(
        "events.csv",
        "csv",
        "Per-event chain: transport deposit, sensor response, front-end peak",
        cols,
        |w| {
            w.write_all(head.as_bytes())?;
            for i in 0..n {
                let (te, se) = (&t[i], &s[i]);
                writeln!(
                    w,
                    "{},{},{},{},{},{},{},{},{}",
                    te.event_id,
                    num(te.edep_kev),
                    csv_text(&te.interaction),
                    se.n_optical_photons,
                    se.n_fired_or_pe,
                    num(se.total_charge_pc),
                    num(se.tau_rise_ns),
                    num(se.tau_fall_ns),
                    num(p[i])
                )?;
            }
            Ok(Some(n as u64))
        },
    )?;
    if n < total {
        b.truncated.push(Truncation {
            file: "events.csv".to_string(),
            rows_written: n as u64,
            rows_total: total as u64,
        });
    }
    Ok(())
}

fn write_timing(b: &mut Builder, data: &StudyData) -> Result<(), String> {
    let Some(t) = &data.timing else {
        return Ok(());
    };
    let cols = vec![
        col("event_id", "", "Event index (same as events.csv)"),
        col(
            "n_pe",
            "",
            "Photoelectrons (SiPM: fired cells) used for the time stamp",
        ),
        col(
            "t_le_ns",
            "ns",
            "Leading-edge time (empty = threshold not crossed)",
        ),
        col(
            "t_cfd_ns",
            "ns",
            "Constant-fraction time (empty = no pulse)",
        ),
    ];
    let head = header(&cols);
    b.write_with(
        "timing.csv",
        "csv",
        "Per-event time stamps of the timed events (report.json -> timing)",
        cols,
        |w| {
            w.write_all(head.as_bytes())?;
            for e in &t.events {
                writeln!(
                    w,
                    "{},{},{},{}",
                    e.event_id,
                    e.n_pe,
                    opt_num(e.t_le_ns),
                    opt_num(e.t_cfd_ns)
                )?;
            }
            Ok(Some(t.events.len() as u64))
        },
    )
}

fn write_spectrum(b: &mut Builder, report: &StudyReport) -> Result<(), String> {
    let m = &report.analysis.mca;
    let cols = vec![
        col("bin_center_mv", "mV", "MCA bin center (pulse height)"),
        col("counts", "", "Events in the bin"),
        col(
            "fit_counts",
            "",
            "Photopeak Gaussian fit evaluated at the bin center (0 outside the fit)",
        ),
    ];
    let head = header(&cols);
    b.write_with(
        "spectrum.csv",
        "csv",
        "MCA pulse-height spectrum with photopeak fit",
        cols,
        |w| {
            w.write_all(head.as_bytes())?;
            for (i, c) in m.bin_centers_mv.iter().enumerate() {
                let counts = m.counts.get(i).copied().unwrap_or(0);
                let fit = m.fit_curve.get(i).copied().unwrap_or(0.0);
                writeln!(w, "{},{},{}", num(*c), counts, num(fit))?;
            }
            Ok(Some(m.bin_centers_mv.len() as u64))
        },
    )
}

fn write_waveform(b: &mut Builder, report: &StudyReport) -> Result<(), String> {
    let wf = &report.sample_waveform;
    let cols = vec![
        col("t_ns", "ns", "Time since pulse start"),
        col("current_ua", "uA", "Sensor current into the front end"),
        col("voltage_mv", "mV", "Front-end output voltage"),
    ];
    let head = header(&cols);
    let n = wf
        .t_ns
        .len()
        .min(wf.current_ua.len())
        .min(wf.voltage_mv.len());
    b.write_with(
        "waveform.csv",
        "csv",
        "Representative single pulse (noise-free)",
        cols,
        |w| {
            w.write_all(head.as_bytes())?;
            for i in 0..n {
                writeln!(
                    w,
                    "{},{},{}",
                    num(wf.t_ns[i]),
                    num(wf.current_ua[i]),
                    num(wf.voltage_mv[i])
                )?;
            }
            Ok(Some(n as u64))
        },
    )
}

/// One trajectory point: (event_id, point index, position mm, PDG code).
type TrackPoint = (u64, usize, [f64; 3], i64);

/// `tracks_sample.json` (`[{event_id, points: [[x,y,z,pdg], ...]}]`) as long-form CSV rows.
fn tracks_rows(json_text: &str) -> Result<Vec<TrackPoint>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json_text).map_err(|e| format!("bad tracks JSON: {e}"))?;
    let mut rows = Vec::new();
    for tr in v.as_array().ok_or("tracks JSON is not an array")? {
        let id = tr["event_id"].as_u64().unwrap_or(0);
        let Some(points) = tr["points"].as_array() else {
            continue;
        };
        for (i, p) in points.iter().enumerate() {
            let f = |k: usize| p.get(k).and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
            let pdg = p.get(3).and_then(|x| x.as_i64()).unwrap_or(0);
            rows.push((id, i, [f(0), f(1), f(2)], pdg));
        }
    }
    Ok(rows)
}

fn write_g4(b: &mut Builder, g4_dir: &Path, limit: u64) -> Result<(), String> {
    let side = [
        (
            "events.csv",
            "csv",
            "Geant4 runner raw per-event deposits (event_id, edep_kev, interaction)",
        ),
        (
            "tracks_sample.json",
            "json",
            "Sampled 3D trajectories: [{event_id, points: [[x_mm, y_mm, z_mm, pdg], ...]}]",
        ),
        (
            "step2_hits.root",
            "root",
            "ROOT ntuple 'Events' (event_id, edep_kev, n_steps, first_x_mm, first_y_mm, first_z_mm)",
        ),
        ("summary.txt", "text", "Runner process counters (key=value)"),
        (
            "optical_summary.json",
            "json",
            "LOD-2 optical photon totals and measured light collection efficiency",
        ),
    ];
    for (file, format, desc) in side {
        b.copy(
            &g4_dir.join(file),
            &format!("g4/{file}"),
            format,
            desc,
            limit,
        )?;
    }
    if let Ok(text) = fs::read_to_string(g4_dir.join("tracks_sample.json")) {
        let rows = tracks_rows(&text)?;
        let cols = vec![
            col("event_id", "", "Event the trajectory belongs to"),
            col("point", "", "Point index along the trajectory"),
            col("x_mm", "mm", "Position x"),
            col("y_mm", "mm", "Position y"),
            col("z_mm", "mm", "Position z"),
            col("pdg", "", "PDG particle code"),
        ];
        let head = header(&cols);
        b.write_with(
            "tracks.csv",
            "csv",
            "Sampled Geant4 trajectories, one row per point",
            cols,
            |w| {
                w.write_all(head.as_bytes())?;
                for (id, i, p, pdg) in &rows {
                    writeln!(
                        w,
                        "{id},{i},{},{},{},{pdg}",
                        num(p[0]),
                        num(p[1]),
                        num(p[2])
                    )?;
                }
                Ok(Some(rows.len() as u64))
            },
        )?;
    }
    Ok(())
}

fn file_name_of(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
}

pub fn write_study_run(
    runs_dir: &Path,
    run_id: &str,
    input: &StudyRunInput,
    limits: &ArchiveLimits,
    now_unix: u64,
) -> Result<RunManifest, String> {
    let StudyRunInput {
        project,
        opts,
        report,
        data,
        label,
    } = *input;
    build_run(runs_dir, run_id, |b| {
        b.write_json(
            "project.dfproj.json",
            "Input project as run (overrides applied)",
            project,
        )?;
        b.write_json(
            "report.json",
            "Full study report (same shape as the job result 'report')",
            report,
        )?;
        write_spectrum(b, report)?;
        write_events(b, data, limits.max_event_rows)?;
        write_timing(b, data)?;
        write_waveform(b, report)?;
        if let Some(g4) = &report.g4_summary {
            if let Some(dir) = Path::new(&g4.events_csv_path).parent() {
                write_g4(b, dir, limits.max_copied_file_bytes)?;
            }
        }
        if let Some(sp) = &report.spice_summary {
            for (path, desc) in [
                (&sp.deck_path, "SPICE deck used for the anchor pulses"),
                (&sp.waveform_csv_path, "SPICE anchor-pulse waveforms"),
            ] {
                if let Some(name) = file_name_of(path) {
                    b.copy(
                        Path::new(path),
                        &format!("spice/{name}"),
                        "spice",
                        desc,
                        limits.max_copied_file_bytes,
                    )?;
                }
            }
        }
        let fit = report.analysis.mca.fit.as_ref();
        Ok(RunManifest {
            schema: RUN_SCHEMA.to_string(),
            run_id: run_id.to_string(),
            kind: RunKind::Study,
            created_unix: now_unix,
            df_version: env!("CARGO_PKG_VERSION").to_string(),
            project_name: report.project_name.clone(),
            label: label.to_string(),
            options: opts.into(),
            summary: json!({
                "resolved_lod": report.resolved_lod,
                "transport_backend": report.transport_backend,
                "electronics_backend": report.electronics_backend,
                "source_energy_kev": data.transport.source_energy_kev,
                "total_primaries": data.transport.total_primaries,
                "events": data.transport.events.len(),
                "detected_fraction_pct": report.analysis.detected_fraction_pct,
                "mean_charge_pc": report.analysis.mean_charge_pc,
                "photopeak_mv": fit.map(|f| f.mean_mv),
                "fwhm_mv": fit.map(|f| f.fwhm_mv),
                "resolution_pct": fit.map(|f| f.resolution_pct),
                "ctr_cfd_fwhm_ps": report.timing.as_ref().and_then(|t| t.cfd.as_ref()).map(|c| c.ctr_fwhm_ps),
                "ctr_le_fwhm_ps": report.timing.as_ref().and_then(|t| t.leading_edge.as_ref()).map(|c| c.ctr_fwhm_ps),
            }),
            files: Vec::new(),
            truncated: Vec::new(),
            skipped: Vec::new(),
        })
    })
}

// ------------------------------------------------------------------ sweep runs

pub fn write_sweep_run(
    runs_dir: &Path,
    run_id: &str,
    project: &ProjectFile,
    opts: &RunOptions,
    sweep: &SweepReport,
    now_unix: u64,
) -> Result<RunManifest, String> {
    build_run(runs_dir, run_id, |b| {
        b.write_json("project.dfproj.json", "Base project of the sweep", project)?;
        b.write_json("sweep.json", "Full sweep report", sweep)?;
        let cols = vec![
            col(
                "value",
                &sweep.unit,
                &format!("Value of parameter '{}'", sweep.parameter),
            ),
            col("interaction_eff_pct", "%", "Interacting primaries"),
            col("mean_charge_pc", "pC", "Mean sensor charge"),
            col("photopeak_mv", "mV", "Photopeak mean (empty if no fit)"),
            col("fwhm_mv", "mV", "Photopeak FWHM (empty if no fit)"),
            col(
                "resolution_pct",
                "%",
                "Energy resolution FWHM/mean (empty if no fit)",
            ),
            col("r_squared", "", "Photopeak fit R^2 (empty if no fit)"),
            col(
                "clipped_events",
                "",
                "Events clipped at the output rail in the SPICE subset (0 without SPICE)",
            ),
            col(
                "clipped_fraction_pct",
                "%",
                "Pulse peaks within 8 % of the output rail (clipped or compressed)",
            ),
            col("cache_hits", "", "Stages served from the cache"),
            col("total_stages", "", "Stages in the pipeline"),
            col("elapsed_ms", "ms", "Wall time of the point"),
        ];
        let head = header(&cols);
        b.write_with("sweep.csv", "csv", "One row per sweep point", cols, |w| {
            w.write_all(head.as_bytes())?;
            for p in &sweep.points {
                writeln!(
                    w,
                    "{},{},{},{},{},{},{},{},{},{},{},{}",
                    num(p.value),
                    num(p.interaction_eff_pct),
                    num(p.mean_charge_pc),
                    opt_num(p.photopeak_mv),
                    opt_num(p.fwhm_mv),
                    opt_num(p.resolution_pct),
                    opt_num(p.r_squared),
                    p.clipped_events,
                    num(p.clipped_fraction_pct),
                    p.cache_hits,
                    p.total_stages,
                    num(p.elapsed_ms)
                )?;
            }
            Ok(Some(sweep.points.len() as u64))
        })?;
        Ok(RunManifest {
            schema: RUN_SCHEMA.to_string(),
            run_id: run_id.to_string(),
            kind: RunKind::Sweep,
            created_unix: now_unix,
            df_version: env!("CARGO_PKG_VERSION").to_string(),
            project_name: sweep.project_name.clone(),
            label: format!("sweep {}", sweep.parameter),
            options: opts.into(),
            summary: json!({
                "parameter": sweep.parameter,
                "unit": sweep.unit,
                "points": sweep.points.len(),
                "transport_backend": sweep.transport_backend,
                "electronics_backend": sweep.electronics_backend,
            }),
            files: Vec::new(),
            truncated: Vec::new(),
            skipped: Vec::new(),
        })
    })
}

/// Reads and parses `runs/<run_id>/manifest.json`.
pub fn read_manifest(run_dir: &Path) -> Result<RunManifest, String> {
    let text = fs::read_to_string(run_dir.join(MANIFEST_FILE))
        .map_err(|e| format!("no manifest in '{}': {e}", run_dir.display()))?;
    let m: RunManifest = serde_json::from_str(&text)
        .map_err(|e| format!("bad manifest in '{}': {e}", run_dir.display()))?;
    if m.schema != RUN_SCHEMA {
        return Err(format!("unsupported run schema '{}'", m.schema));
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_catalog::Catalog;
    use df_orchestrator::{HardwareSummary, Orchestrator};

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("df_analysis_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn study(cache: &Path) -> (ProjectFile, RunOptions, StudyReport, StudyData) {
        let catalog = Catalog::load_from_dir(&root().join("library")).unwrap();
        let text = fs::read_to_string(root().join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: ProjectFile = serde_json::from_str(&text).unwrap();
        proj.source.events = 400;
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };
        let orch = Orchestrator::new(cache.to_path_buf(), HardwareSummary::default());
        let (report, data) = orch.run_detailed(&proj, &catalog, &opts, &mut ()).unwrap();
        (proj, opts, report, data)
    }

    fn sha_file(p: &Path) -> String {
        hex(&Sha256::digest(fs::read(p).unwrap()))
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_utc(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil_utc(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(civil_utc(1_700_000_000), (2023, 11, 14, 22, 13, 20));
    }

    #[test]
    fn run_ids_are_unique_and_safe() {
        let d = tmp_dir("ids");
        let a = new_run_id(&d, 1_700_000_000);
        assert!(a.starts_with("20231114-221320-"), "{a}");
        fs::create_dir_all(d.join(&a)).unwrap();
        let b = new_run_id(&d, 1_700_000_000);
        assert_ne!(a, b);
        assert!(valid_run_id(&a) && valid_run_id(&b));
        for bad in [
            "",
            "..",
            "../x",
            "a/b",
            "a\\b",
            ".tmp-x",
            "-x",
            "a b",
            &"x".repeat(65),
        ] {
            assert!(!valid_run_id(bad), "{bad:?} must be rejected");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn study_archive_files_hashes_and_rows() {
        let d = tmp_dir("study");
        let (proj, opts, report, data) = study(&d.join("cache"));
        let runs = d.join("runs");
        let input = StudyRunInput {
            project: &proj,
            opts: &opts,
            report: &report,
            data: &data,
            label: "test",
        };
        let m = write_study_run(&runs, "r1", &input, &ArchiveLimits::default(), 42).unwrap();
        let dir = runs.join("r1");
        assert_eq!(read_manifest(&dir).unwrap(), m);
        assert_eq!(m.kind, RunKind::Study);
        assert!(m.truncated.is_empty() && m.skipped.is_empty());
        let names: Vec<&str> = m.files.iter().map(|f| f.name.as_str()).collect();
        for want in [
            "project.dfproj.json",
            "report.json",
            "spectrum.csv",
            "events.csv",
            "waveform.csv",
        ] {
            assert!(names.contains(&want), "missing {want}: {names:?}");
        }
        for f in &m.files {
            let p = dir.join(&f.name);
            assert_eq!(fs::metadata(&p).unwrap().len(), f.bytes, "{}", f.name);
            assert_eq!(sha_file(&p), f.sha256, "{}", f.name);
            if f.format == "csv" {
                let text = fs::read_to_string(&p).unwrap();
                let mut lines = text.lines();
                let head: Vec<&str> = lines.next().unwrap().split(',').collect();
                let cols: Vec<&str> = f.columns.iter().map(|c| c.name.as_str()).collect();
                assert_eq!(head, cols, "{}", f.name);
                assert_eq!(lines.count() as u64, f.rows.unwrap(), "{}", f.name);
            }
        }
        let ev = m.files.iter().find(|f| f.name == "events.csv").unwrap();
        assert_eq!(ev.rows.unwrap() as usize, data.transport.events.len());
        // Numbers round-trip exactly.
        let text = fs::read_to_string(dir.join("events.csv")).unwrap();
        let first: Vec<&str> = text.lines().nth(1).unwrap().split(',').collect();
        assert_eq!(
            first[1].parse::<f64>().unwrap(),
            data.transport.events[0].edep_kev
        );
        assert_eq!(
            first[8].parse::<f64>().unwrap(),
            data.electronics.peak_voltages_mv[0]
        );
        assert_eq!(m.summary["events"], data.transport.events.len());
        // No temp directory left behind; the same id cannot be written twice.
        let left: Vec<_> = fs::read_dir(&runs)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["r1".to_string()]);
        assert!(write_study_run(&runs, "r1", &input, &ArchiveLimits::default(), 42).is_err());
        assert!(write_study_run(&runs, "../x", &input, &ArchiveLimits::default(), 42).is_err());

        // A7: report of a real LOD-0 run carries the project's seed, version and project hash,
        // and the run zip ships it together with the plot.
        let rep = crate::report::run_report(&runs, "r1").unwrap();
        let proj_entry = m
            .files
            .iter()
            .find(|f| f.name == "project.dfproj.json")
            .unwrap();
        assert_eq!(rep.provenance.seed, Some(proj.source.seed));
        assert_eq!(rep.provenance.run_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            rep.provenance.project_sha256.as_deref(),
            Some(proj_entry.sha256.as_str())
        );
        assert_eq!(rep.provenance.project_hash_ok, Some(true));
        assert!(rep
            .markdown
            .contains(&format!("| Tohum (seed) | {} |", proj.source.seed)));
        let png = rep.png.as_ref().expect("study run has a spectrum plot");
        let zip_path = d.join("r1.zip");
        crate::export::export_run_zip(&runs, "r1", &zip_path).unwrap();
        let mut z = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let mut zmd = String::new();
        std::io::Read::read_to_string(&mut z.by_name("r1/report.md").unwrap(), &mut zmd).unwrap();
        assert_eq!(zmd, rep.markdown);
        let mut zpng = Vec::new();
        std::io::Read::read_to_end(&mut z.by_name("r1/report.png").unwrap(), &mut zpng).unwrap();
        assert_eq!(&zpng, png);
        if let Ok(out) = std::env::var("DF_DUMP_REPORT_DIR") {
            // Manual inspection only: `DF_DUMP_REPORT_DIR=target/x cargo test ...`
            let _ = fs::create_dir_all(&out);
            let _ = fs::write(Path::new(&out).join("report.md"), &rep.markdown);
            let _ = fs::write(Path::new(&out).join("report.png"), png);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn event_rows_are_truncated_and_reported() {
        let d = tmp_dir("trunc");
        let (proj, opts, report, data) = study(&d.join("cache"));
        let limits = ArchiveLimits {
            max_event_rows: 10,
            ..ArchiveLimits::default()
        };
        let input = StudyRunInput {
            project: &proj,
            opts: &opts,
            report: &report,
            data: &data,
            label: "",
        };
        let m = write_study_run(&d.join("runs"), "r2", &input, &limits, 1).unwrap();
        let ev = m.files.iter().find(|f| f.name == "events.csv").unwrap();
        assert_eq!(ev.rows, Some(10));
        assert_eq!(
            m.truncated,
            vec![Truncation {
                file: "events.csv".into(),
                rows_written: 10,
                rows_total: data.transport.events.len() as u64,
            }]
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn g4_side_files_are_copied_converted_and_size_limited() {
        let d = tmp_dir("g4");
        let g4 = d.join("g4src");
        fs::create_dir_all(&g4).unwrap();
        fs::write(
            g4.join("tracks_sample.json"),
            r#"[{"event_id":3,"points":[[0,0,0,22],[1.5,-2,3.25,11]]},{"event_id":4,"points":[]}]"#,
        )
        .unwrap();
        fs::write(g4.join("step2_hits.root"), vec![0u8; 2048]).unwrap();
        fs::write(g4.join("summary.txt"), "n_primaries=10\n").unwrap();
        let runs = d.join("runs");
        let m = build_run(&runs, "g", |b| {
            write_g4(b, &g4, 1024)?;
            Ok(RunManifest {
                schema: RUN_SCHEMA.into(),
                run_id: "g".into(),
                kind: RunKind::Study,
                created_unix: 0,
                df_version: String::new(),
                project_name: String::new(),
                label: String::new(),
                options: RunOptionsInfo {
                    lod: None,
                    spice: None,
                },
                summary: json!({}),
                files: Vec::new(),
                truncated: Vec::new(),
                skipped: Vec::new(),
            })
        })
        .unwrap();
        let names: Vec<&str> = m.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["g4/tracks_sample.json", "g4/summary.txt", "tracks.csv"]
        );
        assert_eq!(m.skipped.len(), 1);
        assert_eq!(m.skipped[0].name, "g4/step2_hits.root");
        let csv = fs::read_to_string(runs.join("g/tracks.csv")).unwrap();
        assert_eq!(
            csv,
            "event_id,point,x_mm,y_mm,z_mm,pdg\n3,0,0,0,0,22\n3,1,1.5,-2,3.25,11\n"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn failed_build_leaves_nothing() {
        let d = tmp_dir("fail");
        let runs = d.join("runs");
        let r = build_run(&runs, "f", |b| {
            b.write_json("a.json", "", &1)?;
            Err("boom".to_string())
        });
        assert!(r.is_err());
        assert_eq!(fs::read_dir(&runs).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_archive_writes_csv_with_empty_missing_fits() {
        let d = tmp_dir("sweep");
        let text = fs::read_to_string(root().join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let proj: ProjectFile = serde_json::from_str(&text).unwrap();
        let point = |v: f64, pk: Option<f64>| df_orchestrator::SweepPoint {
            value: v,
            interaction_eff_pct: 50.0,
            mean_charge_pc: 1.25,
            photopeak_mv: pk,
            fwhm_mv: pk.map(|p| p / 10.0),
            resolution_pct: pk.map(|_| 10.0),
            r_squared: pk.map(|_| 0.99),
            clipped_events: 0,
            clipped_fraction_pct: 0.0,
            cache_hits: 3,
            total_stages: 5,
            elapsed_ms: 1.5,
        };
        let sw = SweepReport {
            project_name: "p".into(),
            parameter: "R_f".into(),
            unit: "ohm".into(),
            transport_backend: "t".into(),
            electronics_backend: "e".into(),
            points: vec![point(50.0, Some(100.0)), point(100.0, None)],
            total_elapsed_ms: 3.0,
        };
        let m = write_sweep_run(&d, "s", &proj, &RunOptions::default(), &sw, 7).unwrap();
        assert_eq!(m.kind, RunKind::Sweep);
        let csv = fs::read_to_string(d.join("s/sweep.csv")).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[1], "50,50,1.25,100,10,10,0.99,0,0,3,5,1.5");
        assert_eq!(lines[2], "100,50,1.25,,,,,0,0,3,5,1.5");
        assert_eq!(m.files[2].columns[0].unit, "ohm");
        let _ = fs::remove_dir_all(&d);
    }
}
