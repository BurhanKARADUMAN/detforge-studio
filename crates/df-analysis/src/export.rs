//! Export of archived runs: safe file lookup and a single zip with everything in a run.
//!
//! Only files listed in a run's manifest (plus the manifest itself) can be served, so a
//! request can never reach anything else on disk regardless of how the name is spelled.

use crate::archive::{read_manifest, valid_run_id, RunManifest, MANIFEST_FILE};
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

const ZIP_COPY_BUF_BYTES: usize = 64 * 1024;

fn copy_buffered(src: &mut File, dst: &mut impl Write, buf: &mut [u8]) -> io::Result<u64> {
    let mut total = 0u64;
    loop {
        let n = src.read(buf)?;
        if n == 0 {
            return Ok(total);
        }
        dst.write_all(&buf[..n])?;
        total += n as u64;
    }
}

/// Why a lookup failed; maps to HTTP 400 / 404.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookupError {
    BadRunId,
    NoSuchRun(String),
    NoSuchFile,
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LookupError::BadRunId => write!(f, "invalid run id"),
            LookupError::NoSuchRun(e) => write!(f, "no such run ({e})"),
            LookupError::NoSuchFile => write!(f, "no such file in this run"),
        }
    }
}

/// The manifest of a run, by id.
pub fn run_manifest(runs_dir: &Path, run_id: &str) -> Result<RunManifest, LookupError> {
    if !valid_run_id(run_id) {
        return Err(LookupError::BadRunId);
    }
    read_manifest(&runs_dir.join(run_id)).map_err(LookupError::NoSuchRun)
}

/// Absolute path of `name` inside a run whose manifest is already loaded.
pub(crate) fn run_file_in_manifest(
    runs_dir: &Path,
    m: &RunManifest,
    name: &str,
) -> Result<PathBuf, LookupError> {
    if !valid_run_id(&m.run_id) {
        return Err(LookupError::BadRunId);
    }
    if name != MANIFEST_FILE && !m.files.iter().any(|f| f.name == name) {
        return Err(LookupError::NoSuchFile);
    }
    let path = name
        .split('/')
        .fold(runs_dir.join(&m.run_id), |p, part| p.join(part));
    if path.is_file() {
        Ok(path)
    } else {
        Err(LookupError::NoSuchFile)
    }
}

/// Absolute path of `name` inside a run, if the manifest lists it.
pub fn run_file(runs_dir: &Path, run_id: &str, name: &str) -> Result<PathBuf, LookupError> {
    let m = run_manifest(runs_dir, run_id)?;
    run_file_in_manifest(runs_dir, &m, name)
}

const README: &str = "DetForge Studio run archive (schema detforge.run/v1).\n\
manifest.json lists every file with format, size, SHA-256, row count and column units.\n\
report.md (+ report.png when there is a spectrum or sweep table) is generated at export time:\n\
seed, DetForge versions, project SHA-256, summary and plot.\n\
Format reference: docs/manual/veri-bicimi.md in the DetForge Studio repository.\n";

/// Writes `<run_id>/manifest.json`, `<run_id>/README.txt` and every manifest file into a zip
/// using an already-loaded manifest (avoiding a second `manifest.json` disk read/parse).
pub fn write_run_zip_with_manifest<W: Write + Seek>(
    runs_dir: &Path,
    m: &RunManifest,
    out: W,
) -> Result<(), String> {
    let run_id = &m.run_id;
    if !valid_run_id(run_id) {
        return Err(LookupError::BadRunId.to_string());
    }
    let dir = runs_dir.join(run_id);
    let mut zip = zip::ZipWriter::new(out);
    let deflate = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    let store = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(true);
    let ze = |e: zip::result::ZipError| format!("zip error: {e}");

    zip.start_file(format!("{run_id}/README.txt"), deflate)
        .map_err(ze)?;
    zip.write_all(README.as_bytes())
        .map_err(|e| e.to_string())?;
    // Generated report (reproducibility info + plot); never part of the manifest itself.
    let (_, report_md, report_png) = crate::report::build_report_parts(runs_dir, m);
    zip.start_file(format!("{run_id}/{}", crate::report::REPORT_MD), deflate)
        .map_err(ze)?;
    zip.write_all(report_md.as_bytes())
        .map_err(|e| e.to_string())?;
    if let Some(png) = &report_png {
        zip.start_file(format!("{run_id}/{}", crate::report::REPORT_PNG), deflate)
            .map_err(ze)?;
        zip.write_all(png).map_err(|e| e.to_string())?;
    }
    let mut names: Vec<(&str, bool)> = Vec::with_capacity(m.files.len() + 1);
    names.push((MANIFEST_FILE, false));
    names.extend(
        m.files
            .iter()
            .map(|f| (f.name.as_str(), f.format == "root")),
    );
    let mut copy_buf = vec![0u8; ZIP_COPY_BUF_BYTES];
    for (name, stored) in names {
        let src = name.split('/').fold(dir.clone(), |p, part| p.join(part));
        let mut f =
            File::open(&src).map_err(|e| format!("Failed opening '{}': {e}", src.display()))?;
        zip.start_file(
            format!("{run_id}/{name}"),
            if stored { store } else { deflate },
        )
        .map_err(ze)?;
        copy_buffered(&mut f, &mut zip, &mut copy_buf)
            .map_err(|e| format!("Failed zipping '{name}': {e}"))?;
    }
    zip.finish().map_err(ze)?;
    Ok(())
}

/// Writes `<run_id>/manifest.json`, `<run_id>/README.txt` and every manifest file into a zip.
/// Already-compressed formats (ROOT) are stored, everything else deflated.
pub fn write_run_zip<W: Write + Seek>(
    runs_dir: &Path,
    run_id: &str,
    out: W,
) -> Result<RunManifest, String> {
    let m = run_manifest(runs_dir, run_id).map_err(|e| e.to_string())?;
    write_run_zip_with_manifest(runs_dir, &m, out)?;
    Ok(m)
}

/// Writes the run zip to `dest` (via a temp file and rename) using an already-loaded manifest.
pub fn export_run_zip_with_manifest(
    runs_dir: &Path,
    m: &RunManifest,
    dest: &Path,
) -> Result<(), String> {
    if !valid_run_id(&m.run_id) {
        return Err(LookupError::BadRunId.to_string());
    }
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("bad output path '{}'", dest.display()))?;
    let tmp = dest.with_file_name(format!(".{file_name}.{}.tmp", tmp_tag()));
    let out =
        File::create(&tmp).map_err(|e| format!("Failed creating '{}': {e}", tmp.display()))?;
    let res = write_run_zip_with_manifest(runs_dir, m, io::BufWriter::new(out)).and_then(|()| {
        std::fs::rename(&tmp, dest).map_err(|e| format!("Failed writing '{}': {e}", dest.display()))
    });
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Writes the run zip to `dest` (via a temp file and rename).
pub fn export_run_zip(runs_dir: &Path, run_id: &str, dest: &Path) -> Result<RunManifest, String> {
    let m = run_manifest(runs_dir, run_id).map_err(|e| e.to_string())?;
    export_run_zip_with_manifest(runs_dir, &m, dest)?;
    Ok(m)
}

// ------------------------------------------------------------------ analysis zip

pub(crate) fn utc_text(unix: u64) -> String {
    let (y, mo, d, h, mi, s) = crate::archive::civil_utc(unix);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

/// Short markdown report on top of the analysis zip: provenance, outcome, outputs, then the
/// script's own `out/report.md` (if any).
fn analysis_summary(
    rec: &crate::script::AnalysisRecord,
    run: &RunManifest,
    own_report: Option<&str>,
) -> String {
    let mut t = String::new();
    t.push_str(&format!("# Analysis {}\n\n", rec.analysis_id));
    t.push_str("| | |\n|---|---|\n");
    let rows = [
        ("script", format!("{} ({})", rec.name, rec.lang.file_name())),
        (
            "run",
            format!(
                "{} ({}, {})",
                rec.run_id,
                serde_json::to_value(run.kind)
                    .ok()
                    .and_then(|v| v.as_str().map(String::from))
                    .unwrap_or_default(),
                run.project_name
            ),
        ),
        ("started", utc_text(rec.created_unix)),
        (
            "status",
            match &rec.message {
                Some(m) if rec.status != "done" => format!("{} — {m}", rec.status),
                _ => rec.status.clone(),
            },
        ),
        ("elapsed", format!("{:.1} s", rec.elapsed_ms / 1000.0)),
        ("limits", format!("{} s, {} MB", rec.timeout_s, rec.mem_mb)),
    ];
    for (k, v) in rows {
        t.push_str(&format!("| {k} | {} |\n", v.replace('|', r"\|")));
    }
    if rec.input_modified {
        t.push_str("\n**Warning:** the input run changed while the script ran.\n");
    }
    if !rec.outputs.is_empty() {
        t.push_str("\n## Outputs\n\n");
        for o in &rec.outputs {
            t.push_str(&format!("- `out/{}` ({}, {} B)\n", o.name, o.kind, o.bytes));
        }
        for o in rec
            .outputs
            .iter()
            .filter(|o| o.name.ends_with(".png") || o.name.ends_with(".svg"))
            .filter(|o| {
                !o.name.ends_with(".svg")
                    || !rec
                        .outputs
                        .iter()
                        .any(|p| p.name == o.name.replace(".svg", ".png"))
            })
        {
            t.push_str(&format!("\n![{0}](out/{0})\n", o.name));
        }
    }
    if let Some(r) = own_report {
        t.push_str("\n---\n\n");
        t.push_str(r.trim_end());
        t.push('\n');
    }
    t
}

/// Why an analysis zip could not be built; maps to HTTP 400 / 404 / 409 / 500.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalysisZipError {
    Lookup(LookupError),
    NoSuchAnalysis,
    /// Queued or running: no `analysis.json` yet.
    NotFinished,
    Io(String),
}

impl AnalysisZipError {
    pub fn http_status(&self) -> u16 {
        match self {
            AnalysisZipError::Lookup(LookupError::BadRunId) => 400,
            AnalysisZipError::Lookup(_) | AnalysisZipError::NoSuchAnalysis => 404,
            AnalysisZipError::NotFinished => 409,
            AnalysisZipError::Io(_) => 500,
        }
    }
}

impl std::fmt::Display for AnalysisZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AnalysisZipError::Lookup(e) => e.fmt(f),
            AnalysisZipError::NoSuchAnalysis => write!(f, "no such analysis"),
            AnalysisZipError::NotFinished => write!(f, "the analysis has not finished yet"),
            AnalysisZipError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// Zip of one finished analysis: `<aid>/report.md` (summary), the script, `analysis.json`,
/// stdout/stderr, every recorded output under `out/`, and the input run's manifest and project
/// under `input/` for provenance.
pub fn write_analysis_zip<W: Write + Seek>(
    runs_dir: &Path,
    run_id: &str,
    analysis_id: &str,
    out: W,
) -> Result<crate::script::AnalysisRecord, AnalysisZipError> {
    use crate::script::{analysis_dir, analysis_file, read_record};
    let run = run_manifest(runs_dir, run_id).map_err(AnalysisZipError::Lookup)?;
    if !valid_run_id(analysis_id) {
        return Err(AnalysisZipError::Lookup(LookupError::BadRunId));
    }
    let dir = analysis_dir(runs_dir, run_id, analysis_id);
    if !dir.is_dir() {
        return Err(AnalysisZipError::NoSuchAnalysis);
    }
    let rec = read_record(&dir).map_err(|_| AnalysisZipError::NotFinished)?;
    let own = analysis_file(runs_dir, run_id, analysis_id, "out/report.md")
        .and_then(|p| std::fs::read_to_string(p).ok());

    let fail = AnalysisZipError::Io;
    let ze = |e: zip::result::ZipError| fail(format!("zip error: {e}"));
    let mut zip = zip::ZipWriter::new(out);
    let deflate = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    let base = analysis_id;
    zip.start_file(format!("{base}/report.md"), deflate)
        .map_err(ze)?;
    zip.write_all(analysis_summary(&rec, &run, own.as_deref()).as_bytes())
        .map_err(|e| fail(e.to_string()))?;

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for name in [
        rec.lang.file_name(),
        crate::script::RECORD_FILE,
        "stdout.txt",
        "stderr.txt",
    ] {
        if let Some(p) = analysis_file(runs_dir, run_id, analysis_id, name) {
            entries.push((name.to_string(), p));
        }
    }
    for o in &rec.outputs {
        let name = format!("out/{}", o.name);
        if let Some(p) = analysis_file(runs_dir, run_id, analysis_id, &name) {
            entries.push((name, p));
        }
    }
    for name in [MANIFEST_FILE, "project.dfproj.json"] {
        if let Ok(p) = run_file_in_manifest(runs_dir, &run, name) {
            entries.push((format!("input/{name}"), p));
        }
    }
    let mut copy_buf = vec![0u8; ZIP_COPY_BUF_BYTES];
    for (name, src) in entries {
        let mut f = File::open(&src).map_err(|e| fail(format!("Failed opening '{name}': {e}")))?;
        zip.start_file(format!("{base}/{name}"), deflate)
            .map_err(ze)?;
        copy_buffered(&mut f, &mut zip, &mut copy_buf)
            .map_err(|e| fail(format!("Failed zipping '{name}': {e}")))?;
    }
    zip.finish().map_err(ze)?;
    Ok(rec)
}

/// Names a temp file once per write, so that two exports to one target do not share it.
fn tmp_tag() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}-{seq}", std::process::id())
}

/// Writes the analysis zip to `dest` (via a temp file and rename).
pub fn export_analysis_zip(
    runs_dir: &Path,
    run_id: &str,
    analysis_id: &str,
    dest: &Path,
) -> Result<crate::script::AnalysisRecord, AnalysisZipError> {
    let tmp = dest.with_extension(format!("{}.tmp", tmp_tag()));
    let out = File::create(&tmp)
        .map_err(|e| AnalysisZipError::Io(format!("Failed creating '{}': {e}", tmp.display())))?;
    let res = write_analysis_zip(runs_dir, run_id, analysis_id, io::BufWriter::new(out)).and_then(
        |rec| {
            std::fs::rename(&tmp, dest).map_err(|e| {
                AnalysisZipError::Io(format!("Failed writing '{}': {e}", dest.display()))
            })?;
            Ok(rec)
        },
    );
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{RunKind, RunManifest, RunOptionsInfo, RUN_SCHEMA};
    use crate::FileEntry;
    use sha2::{Digest, Sha256};
    use std::fs;

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("df_export_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn entry(name: &str, format: &str, bytes: &[u8]) -> FileEntry {
        FileEntry {
            name: name.into(),
            format: format.into(),
            description: String::new(),
            bytes: bytes.len() as u64,
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            rows: None,
            columns: Vec::new(),
        }
    }

    /// Run "r" with `events.csv` and `g4/hits.root`; plus a secret file not in the manifest.
    fn seeded(name: &str) -> PathBuf {
        let d = tmp_dir(name);
        let run = d.join("r");
        fs::create_dir_all(run.join("g4")).unwrap();
        let csv = b"a,b\n1,2\n".to_vec();
        let root = vec![7u8; 3000];
        fs::write(run.join("events.csv"), &csv).unwrap();
        fs::write(run.join("g4/hits.root"), &root).unwrap();
        fs::write(run.join("secret.txt"), "no").unwrap();
        fs::write(d.join("outside.txt"), "no").unwrap();
        let m = RunManifest {
            schema: RUN_SCHEMA.into(),
            run_id: "r".into(),
            kind: RunKind::Study,
            created_unix: 0,
            df_version: String::new(),
            project_name: String::new(),
            label: String::new(),
            options: RunOptionsInfo {
                lod: None,
                spice: None,
            },
            summary: serde_json::json!({}),
            files: vec![
                entry("events.csv", "csv", &csv),
                entry("g4/hits.root", "root", &root),
            ],
            truncated: Vec::new(),
            skipped: Vec::new(),
        };
        fs::write(run.join(MANIFEST_FILE), serde_json::to_vec(&m).unwrap()).unwrap();
        d
    }

    #[test]
    fn only_manifest_files_are_reachable() {
        let d = seeded("lookup");
        assert!(run_file(&d, "r", "events.csv").is_ok());
        assert!(run_file(&d, "r", "g4/hits.root").is_ok());
        assert!(run_file(&d, "r", MANIFEST_FILE).is_ok());
        for bad in [
            "secret.txt",
            "../outside.txt",
            "g4/../secret.txt",
            "g4\\hits.root",
            "",
        ] {
            assert_eq!(
                run_file(&d, "r", bad),
                Err(LookupError::NoSuchFile),
                "{bad:?}"
            );
        }
        assert_eq!(run_file(&d, "..", "x"), Err(LookupError::BadRunId));
        assert!(matches!(
            run_file(&d, "nope", "events.csv"),
            Err(LookupError::NoSuchRun(_))
        ));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn zip_contains_every_file_with_matching_hashes() {
        let d = seeded("zip");
        let dest = d.join("out.zip");
        let m = export_run_zip(&d, "r", &dest).unwrap();
        let mut z = zip::ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        let mut names: Vec<String> = z.file_names().map(str::to_string).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "r/README.txt",
                "r/events.csv",
                "r/g4/hits.root",
                "r/manifest.json",
                "r/report.md"
            ]
        );
        let mut md = String::new();
        z.by_name("r/report.md")
            .unwrap()
            .read_to_string(&mut md)
            .unwrap();
        assert!(
            md.contains("Tohum (seed)") && md.contains("events.csv"),
            "{md}"
        );
        for f in &m.files {
            let mut e = z.by_name(&format!("r/{}", f.name)).unwrap();
            if f.format == "root" {
                assert_eq!(e.compression(), CompressionMethod::Stored);
            }
            let mut buf = Vec::new();
            e.read_to_end(&mut buf).unwrap();
            let sha: String = Sha256::digest(&buf)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(sha, f.sha256, "{}", f.name);
        }
        assert!(export_run_zip(&d, "../r", &d.join("x.zip")).is_err());
        assert!(!d.join("x.zip").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn analysis_zip_has_script_outputs_report_and_provenance_only() {
        use crate::script::{analysis_dir, AnalysisRecord, OutputFile, ScriptLang, RECORD_FILE};
        let d = seeded("azip");
        let a = analysis_dir(&d, "r", "a1");
        fs::create_dir_all(a.join("out/sub")).unwrap();
        fs::write(a.join("analysis.py"), "print(1)\n").unwrap();
        fs::write(a.join("stdout.txt"), "1\n").unwrap();
        fs::write(a.join("stderr.txt"), "").unwrap();
        fs::write(a.join("out/fit.png"), [1u8, 2, 3]).unwrap();
        fs::write(a.join("out/fit.svg"), "<svg/>").unwrap();
        fs::write(a.join("out/sub/t.csv"), "x\n1\n").unwrap();
        fs::write(a.join("out/report.md"), "# Fit\n\nR = 6 %\n").unwrap();
        fs::write(a.join("out/unlisted.txt"), "no").unwrap();
        // still running: no record yet
        let err = write_analysis_zip(&d, "r", "a1", std::io::Cursor::new(Vec::new())).unwrap_err();
        assert_eq!(err, AnalysisZipError::NotFinished);
        assert_eq!(err.http_status(), 409);
        let out = |n: &str, k: &str| OutputFile {
            name: n.into(),
            kind: k.into(),
            bytes: 3,
        };
        let rec = AnalysisRecord {
            schema: "detforge.analysis/v1".into(),
            analysis_id: "a1".into(),
            run_id: "r".into(),
            lang: ScriptLang::Python,
            name: "photopeak|fit".into(),
            created_unix: 86_400,
            status: "done".into(),
            exit_code: Some(0),
            elapsed_ms: 1500.0,
            timeout_s: 300,
            mem_mb: 2048,
            outputs: vec![
                out("fit.png", "image"),
                out("fit.svg", "image"),
                out("report.md", "text"),
                out("sub/t.csv", "table"),
            ],
            stdout_tail: "1\n".into(),
            stderr_tail: String::new(),
            input_modified: false,
            message: None,
        };
        fs::write(a.join(RECORD_FILE), serde_json::to_vec(&rec).unwrap()).unwrap();

        let dest = d.join("a.zip");
        export_analysis_zip(&d, "r", "a1", &dest).unwrap();
        let mut z = zip::ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        let mut names: Vec<String> = z.file_names().map(str::to_string).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "a1/analysis.json",
                "a1/analysis.py",
                "a1/input/manifest.json",
                "a1/out/fit.png",
                "a1/out/fit.svg",
                "a1/out/report.md",
                "a1/out/sub/t.csv",
                "a1/report.md",
                "a1/stderr.txt",
                "a1/stdout.txt",
            ]
        );
        let mut report = String::new();
        z.by_name("a1/report.md")
            .unwrap()
            .read_to_string(&mut report)
            .unwrap();
        assert!(report.starts_with("# Analysis a1\n"), "{report}");
        assert!(report.contains(r"photopeak\|fit (analysis.py)"), "{report}");
        assert!(report.contains("1970-01-02 00:00:00 UTC"), "{report}");
        assert!(report.contains("| status | done |"), "{report}");
        // PNG embedded once, its SVG twin only listed
        assert_eq!(report.matches("![").count(), 1, "{report}");
        assert!(report.contains("![fit.png](out/fit.png)"), "{report}");
        assert!(report.ends_with("---\n\n# Fit\n\nR = 6 %\n"), "{report}");

        for (run, aid, code) in [
            ("r", "nope", 404),
            ("..", "a1", 400),
            ("x", "a1", 404),
            ("r", "../a1", 400),
        ] {
            let e = write_analysis_zip(&d, run, aid, std::io::Cursor::new(Vec::new())).unwrap_err();
            assert_eq!(e.http_status(), code, "{run} {aid}: {e}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn manifest_helpers_reject_invalid_run_id() {
        let d = seeded("bad_manifest_id");
        let sub = d.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let valid = run_manifest(&d, "r").unwrap();

        for bad_id in ["..", "../r", "", "r/sub", "r\\sub", ".r"] {
            let mut bad = valid.clone();
            bad.run_id = bad_id.into();
            let root = if bad_id == "../r" { &sub } else { &d };

            assert_eq!(
                run_file_in_manifest(root, &bad, MANIFEST_FILE),
                Err(LookupError::BadRunId),
                "{bad_id:?}"
            );
            assert_eq!(
                run_file_in_manifest(root, &bad, "events.csv"),
                Err(LookupError::BadRunId),
                "{bad_id:?}"
            );

            let mut buf = Vec::new();
            let cursor = io::Cursor::new(&mut buf);
            let err = write_run_zip_with_manifest(root, &bad, cursor).unwrap_err();
            assert_eq!(err, LookupError::BadRunId.to_string(), "{bad_id:?}");
            assert!(buf.is_empty(), "{bad_id:?}");

            let dest = d.join("bad.zip");
            let err = export_run_zip_with_manifest(root, &bad, &dest).unwrap_err();
            assert_eq!(err, LookupError::BadRunId.to_string(), "{bad_id:?}");
            assert!(!dest.exists(), "{bad_id:?}");
        }

        let _ = fs::remove_dir_all(&d);
    }
}
