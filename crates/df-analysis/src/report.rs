//! Run report: Markdown (provenance, reproducibility, summary, files) plus a PNG plot, built
//! on demand from an archived run. Nothing is written into the run directory.
//!
//! Reproducibility block: seed (effective `source.seed` of the archived project), DetForge
//! version that wrote the run and the one that built the report, and the SHA-256 of the
//! archived `project.dfproj.json` (re-hashed and checked against the manifest).

use crate::archive::{RunKind, RunManifest};
use crate::export::{run_file_in_manifest, run_manifest, LookupError};
use crate::plot::{self, Series, Style};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::Path;

pub const REPORT_MD: &str = "report.md";
pub const REPORT_PNG: &str = "report.png";
const PROJECT_FILE: &str = "project.dfproj.json";

/// Reproducibility facts of a run.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Provenance {
    pub seed: Option<u64>,
    /// `true` when the seed is the schema default (project file had no `source.seed`).
    pub seed_is_default: bool,
    pub run_version: String,
    pub report_version: String,
    /// SHA-256 recorded in the manifest for `project.dfproj.json`.
    pub project_sha256: Option<String>,
    /// Whether the file on disk still matches that hash (`None` if no project file).
    pub project_hash_ok: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct RunReport {
    pub manifest: RunManifest,
    pub provenance: Provenance,
    pub markdown: String,
    /// `None` when the run has no plottable data (no spectrum / sweep table).
    pub png: Option<Vec<u8>>,
}

/// Report metadata and Markdown without rendering the PNG plot.
#[derive(Debug, Clone)]
pub struct RunReportSummary {
    pub manifest: RunManifest,
    pub provenance: Provenance,
    pub markdown: String,
    /// `true` iff [`run_report_png`] would produce a PNG for this run.
    pub has_png: bool,
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn provenance(runs_dir: &Path, m: &RunManifest) -> Provenance {
    let entry = m.files.iter().find(|f| f.name == PROJECT_FILE);
    let bytes = entry
        .and_then(|_| run_file_in_manifest(runs_dir, m, PROJECT_FILE).ok())
        .and_then(|p| std::fs::read(p).ok());
    let (mut seed, mut seed_is_default) = (None, false);
    if let Some(b) = &bytes {
        let raw: Option<serde_json::Value> = serde_json::from_slice(b).ok();
        let explicit = raw
            .as_ref()
            .and_then(|v| v.pointer("/source/seed"))
            .and_then(|v| v.as_u64());
        seed = explicit.or_else(|| {
            serde_json::from_slice::<df_schema::ProjectFile>(b)
                .ok()
                .map(|p| p.source.seed)
        });
        seed_is_default = explicit.is_none() && seed.is_some();
    }
    Provenance {
        seed,
        seed_is_default,
        run_version: m.df_version.clone(),
        report_version: env!("CARGO_PKG_VERSION").to_string(),
        project_sha256: entry.map(|e| e.sha256.clone()),
        project_hash_ok: entry.map(|e| {
            bytes
                .as_deref()
                .is_some_and(|b| hex(&Sha256::digest(b)) == e.sha256)
        }),
    }
}

/// Columns of a manifest-listed CSV by header name; empty cells become NaN.
fn read_csv(runs_dir: &Path, m: &RunManifest, name: &str, cols: &[&str]) -> Option<Vec<Vec<f64>>> {
    let text = std::fs::read_to_string(run_file_in_manifest(runs_dir, m, name).ok()?).ok()?;
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next()?.split(',').map(str::trim).collect();
    let idx: Vec<usize> = cols
        .iter()
        .map(|c| head.iter().position(|h| h == c))
        .collect::<Option<_>>()?;
    let mut out = vec![Vec::new(); cols.len()];
    let mut row_vals = vec![f64::NAN; cols.len()];
    for line in lines.filter(|l| !l.trim().is_empty()) {
        row_vals.fill(f64::NAN);
        for (cell_idx, cell) in line.split(',').enumerate() {
            for (k, &want_idx) in idx.iter().enumerate() {
                if cell_idx == want_idx {
                    if let Ok(v) = cell.trim().parse::<f64>() {
                        row_vals[k] = v;
                    }
                }
            }
        }
        for (k, &v) in row_vals.iter().enumerate() {
            out[k].push(v);
        }
    }
    Some(out)
}

/// Checks whether a plot can be drawn and produces its caption without rendering PNG bytes.
fn plot_caption_for(runs_dir: &Path, m: &RunManifest) -> (Option<String>, Option<Vec<f64>>) {
    match m.kind {
        RunKind::Study => {
            let caption = read_csv(
                runs_dir,
                m,
                "spectrum.csv",
                &["bin_center_mv", "counts", "fit_counts"],
            )
            .filter(|c| plot::has_plottable_points(&c[0], &c[1]))
            .map(|_| {
                "MCA darbe yüksekliği spektrumu (`spectrum.csv`). Yatay eksen: darbe yüksekliği [mV]; \
                 dikey eksen: olay sayısı; mavi: histogram, turuncu: fotopik Gauss fiti."
                    .to_string()
            });
            (caption, None)
        }
        RunKind::Sweep => {
            let param = m
                .summary
                .get("parameter")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let unit = m.summary.get("unit").and_then(|v| v.as_str()).unwrap_or("");
            let Some(mut c) = read_csv(
                runs_dir,
                m,
                "sweep.csv",
                &["value", "resolution_pct", "interaction_eff_pct"],
            ) else {
                return (None, None);
            };
            let (y, what) = if c[1].iter().any(|v| v.is_finite()) {
                (&c[1], "enerji çözünürlüğü FWHM/ortalama [%]")
            } else {
                (&c[2], "etkileşim verimi [%]")
            };
            let caption = plot::has_plottable_points(&c[0], y).then(|| {
                format!(
                    "Tarama (`sweep.csv`). Yatay eksen: `{param}` [{unit}]; dikey eksen: {what}."
                )
            });
            (caption, Some(std::mem::take(&mut c[0])))
        }
    }
}

struct RenderedPlot {
    png: Vec<u8>,
    caption: String,
}

struct PlotOutcome {
    plot: Option<RenderedPlot>,
    sweep_values: Option<Vec<f64>>,
}

/// The plot, its Markdown caption, and (for sweeps) the already-parsed sweep values so
/// `reproduce_command` does not re-read `sweep.csv`.
fn plot_for(runs_dir: &Path, m: &RunManifest) -> PlotOutcome {
    match m.kind {
        RunKind::Study => {
            let plot = read_csv(
                runs_dir,
                m,
                "spectrum.csv",
                &["bin_center_mv", "counts", "fit_counts"],
            )
            .and_then(|c| {
                let png = plot::render(&Series {
                    x: &c[0],
                    y: &c[1],
                    style: Style::Bars,
                    overlay: Some(&c[2]),
                })?;
                Some(RenderedPlot {
                    png,
                    caption: "MCA darbe yüksekliği spektrumu (`spectrum.csv`). Yatay eksen: darbe yüksekliği [mV]; \
                     dikey eksen: olay sayısı; mavi: histogram, turuncu: fotopik Gauss fiti."
                        .to_string(),
                })
            });
            PlotOutcome {
                plot,
                sweep_values: None,
            }
        }
        RunKind::Sweep => {
            let param = m
                .summary
                .get("parameter")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let unit = m.summary.get("unit").and_then(|v| v.as_str()).unwrap_or("");
            let Some(mut c) = read_csv(
                runs_dir,
                m,
                "sweep.csv",
                &["value", "resolution_pct", "interaction_eff_pct"],
            ) else {
                return PlotOutcome {
                    plot: None,
                    sweep_values: None,
                };
            };
            let (y, what) = if c[1].iter().any(|v| v.is_finite()) {
                (&c[1], "enerji çözünürlüğü FWHM/ortalama [%]")
            } else {
                (&c[2], "etkileşim verimi [%]")
            };
            let plot = plot::render(&Series {
                x: &c[0],
                y,
                style: Style::Line,
                overlay: None,
            })
            .map(|png| RenderedPlot {
                png,
                caption: format!(
                    "Tarama (`sweep.csv`). Yatay eksen: `{param}` [{unit}]; dikey eksen: {what}."
                ),
            });
            PlotOutcome {
                plot,
                sweep_values: Some(std::mem::take(&mut c[0])),
            }
        }
    }
}

fn cell(s: &str) -> String {
    s.replace('|', r"\|").replace('\n', " ")
}

fn json_cell(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "—".to_string(),
        serde_json::Value::String(s) => cell(s),
        serde_json::Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => format!("{}", (f * 1e6).round() / 1e6),
            _ => n.to_string(),
        },
        other => cell(&other.to_string()),
    }
}

fn kind_text(k: RunKind) -> &'static str {
    match k {
        RunKind::Study => "study (tek koşu)",
        RunKind::Sweep => "sweep (parametre taraması)",
    }
}

/// CLI flags that repeat the run's options (`--lod 0 --spice behavioral`).
fn option_flags(m: &RunManifest) -> String {
    let mut s = String::new();
    if let Some(l) = m.options.lod {
        let v = serde_json::to_value(l)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        s.push_str(&format!(" --lod {}", v.strip_prefix("lod").unwrap_or(&v)));
    }
    if let Some(sp) = &m.options.spice {
        s.push_str(&format!(" --spice {sp}"));
    }
    s
}

fn reproduce_command(runs_dir: &Path, m: &RunManifest, sweep_values: Option<&[f64]>) -> String {
    let flags = option_flags(m);
    match m.kind {
        RunKind::Study => format!("df-studio run {PROJECT_FILE}{flags}"),
        RunKind::Sweep => {
            let param = m
                .summary
                .get("parameter")
                .and_then(|v| v.as_str())
                .unwrap_or("<KEY>");
            let fallback;
            let vals: Option<&[f64]> = match sweep_values {
                Some(v) => Some(v),
                None => {
                    fallback = read_csv(runs_dir, m, "sweep.csv", &["value"]);
                    fallback.as_ref().map(|c| c[0].as_slice())
                }
            };
            let values = vals
                .map(|c| {
                    c.iter()
                        .map(|v| format!("{v}"))
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "<v1,v2,...>".to_string());
            format!("df-studio sweep {PROJECT_FILE} --param {param} --values {values}{flags}")
        }
    }
}

fn markdown(
    runs_dir: &Path,
    m: &RunManifest,
    p: &Provenance,
    plot: Option<&str>,
    sweep_values: Option<&[f64]>,
) -> String {
    let mut t = String::with_capacity(2048 + m.files.len() * 140);
    let _ = write!(
        t,
        "# DetForge koşu raporu — {}\n\n## Yeniden üretilebilirlik\n\n| Alan | Değer |\n|---|---|\n",
        m.run_id
    );
    let seed = match (p.seed, p.seed_is_default) {
        (Some(s), false) => s.to_string(),
        (Some(s), true) => format!("{s} (projede yok; şema varsayılanı)"),
        (None, _) => "ÖLÇÜLMEDİ (arşivde okunabilir proje dosyası yok)".to_string(),
    };
    let or_unknown = |s: &str| {
        if s.is_empty() {
            "kayıtlı değil".to_string()
        } else {
            cell(s)
        }
    };
    let hash = match (&p.project_sha256, p.project_hash_ok) {
        (Some(h), Some(true)) => format!("`{h}` (doğrulandı)"),
        (Some(h), _) => format!("`{h}` (**UYUŞMUYOR**: dosya arşivden sonra değişmiş)"),
        (None, _) => "ÖLÇÜLMEDİ (arşivde proje dosyası yok)".to_string(),
    };
    let rows = [
        ("Koşu kimliği", cell(&m.run_id)),
        ("Tür", kind_text(m.kind).to_string()),
        ("Proje", or_unknown(&m.project_name)),
        ("Etiket", or_unknown(&m.label)),
        ("Oluşturulma", crate::export::utc_text(m.created_unix)),
        ("Tohum (seed)", seed),
        ("DetForge sürümü (koşu)", or_unknown(&p.run_version)),
        ("DetForge sürümü (rapor)", cell(&p.report_version)),
        ("Proje SHA-256 (`project.dfproj.json`)", hash),
        (
            "LOD",
            m.options
                .lod
                .and_then(|l| serde_json::to_value(l).ok())
                .map(|v| json_cell(&v))
                .unwrap_or_else(|| "proje ayarı".to_string()),
        ),
        (
            "SPICE",
            m.options
                .spice
                .as_deref()
                .map(cell)
                .unwrap_or_else(|| "proje ayarı".to_string()),
        ),
        ("Arşiv şeması", cell(&m.schema)),
    ];
    for (k, v) in rows {
        let _ = writeln!(t, "| {k} | {v} |");
    }
    let _ = write!(
        t,
        "\nAynı sonucu yeniden üretmek için arşivdeki proje dosyasıyla (geçersiz kılmalar uygulanmış \
         hâli) depo kökünden:\n\n```\n{}\n```\n",
        reproduce_command(runs_dir, m, sweep_values)
    );
    if p.run_version != p.report_version && !p.run_version.is_empty() {
        let _ = writeln!(
            t,
            "\n> Not: koşu {} sürümüyle yazıldı, rapor {} sürümüyle oluşturuldu; yeniden üretimde \
             sonuçlar sürüm farkı kadar değişebilir.",
            p.run_version, p.report_version
        );
    }

    if let Some(obj) = m.summary.as_object().filter(|o| !o.is_empty()) {
        t.push_str("\n## Özet\n\n| Büyüklük | Değer |\n|---|---|\n");
        for (k, v) in obj {
            let _ = writeln!(t, "| `{}` | {} |", cell(k), json_cell(v));
        }
    }

    t.push_str("\n## Grafik\n\n");
    match plot {
        Some(caption) => {
            let _ = writeln!(t, "![{REPORT_PNG}]({REPORT_PNG})\n\n{caption}");
        }
        None => t.push_str("Bu koşuda çizilecek spektrum veya tarama tablosu yok.\n"),
    }

    t.push_str(
        "\n## Dosyalar\n\n| Dosya | Biçim | Bayt | Satır | SHA-256 |\n|---|---|---:|---:|---|\n",
    );
    for f in &m.files {
        let _ = writeln!(
            t,
            "| `{}` | {} | {} | {} | `{}` |",
            cell(&f.name),
            cell(&f.format),
            f.bytes,
            f.rows.map(|r| r.to_string()).unwrap_or_else(|| "—".into()),
            f.sha256
        );
    }
    if !m.truncated.is_empty() || !m.skipped.is_empty() {
        t.push_str("\n## Sınırlar\n\n");
        for tr in &m.truncated {
            let _ = writeln!(
                t,
                "- `{}` kısaltıldı: {} / {} satır yazıldı.",
                cell(&tr.file),
                tr.rows_written,
                tr.rows_total
            );
        }
        for s in &m.skipped {
            let _ = writeln!(
                t,
                "- `{}` arşive alınmadı ({} B): {}",
                cell(&s.name),
                s.bytes,
                cell(&s.reason)
            );
        }
    }
    t
}

/// Builds report parts from an already-loaded manifest without re-reading `manifest.json`.
pub(crate) fn build_report_parts(
    runs_dir: &Path,
    m: &RunManifest,
) -> (Provenance, String, Option<Vec<u8>>) {
    let provenance = provenance(runs_dir, m);
    let outcome = plot_for(runs_dir, m);
    let markdown = markdown(
        runs_dir,
        m,
        &provenance,
        outcome.plot.as_ref().map(|p| p.caption.as_str()),
        outcome.sweep_values.as_deref(),
    );
    (provenance, markdown, outcome.plot.map(|p| p.png))
}

/// Builds the report of `run_id`.
pub fn run_report(runs_dir: &Path, run_id: &str) -> Result<RunReport, LookupError> {
    let m = run_manifest(runs_dir, run_id)?;
    let (provenance, markdown, png) = build_report_parts(runs_dir, &m);
    Ok(RunReport {
        manifest: m,
        provenance,
        markdown,
        png,
    })
}

/// Builds provenance and Markdown of `run_id` without rasterizing or encoding the PNG plot.
pub fn run_report_summary(runs_dir: &Path, run_id: &str) -> Result<RunReportSummary, LookupError> {
    let m = run_manifest(runs_dir, run_id)?;
    let provenance = provenance(runs_dir, &m);
    let (caption, sweep_values) = plot_caption_for(runs_dir, &m);
    let markdown = markdown(
        runs_dir,
        &m,
        &provenance,
        caption.as_deref(),
        sweep_values.as_deref(),
    );
    Ok(RunReportSummary {
        manifest: m,
        provenance,
        markdown,
        has_png: caption.is_some(),
    })
}

/// Renders only the PNG plot of `run_id`, skipping provenance hashing and Markdown generation.
pub fn run_report_png(runs_dir: &Path, run_id: &str) -> Result<Option<Vec<u8>>, LookupError> {
    let m = run_manifest(runs_dir, run_id)?;
    Ok(plot_for(runs_dir, &m).plot.map(|p| p.png))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{FileEntry, RunOptionsInfo, MANIFEST_FILE, RUN_SCHEMA};
    use df_schema::FidelityLevel;
    use std::fs;
    use std::path::PathBuf;

    fn entry(name: &str, format: &str, bytes: &[u8]) -> FileEntry {
        FileEntry {
            name: name.into(),
            format: format.into(),
            description: String::new(),
            bytes: bytes.len() as u64,
            sha256: hex(&Sha256::digest(bytes)),
            rows: None,
            columns: Vec::new(),
        }
    }

    fn write_run(
        dir: &Path,
        id: &str,
        kind: RunKind,
        files: &[(&str, &str, Vec<u8>)],
        summary: serde_json::Value,
    ) {
        let run = dir.join(id);
        fs::create_dir_all(&run).unwrap();
        for (n, _, b) in files {
            fs::write(run.join(n), b).unwrap();
        }
        let m = RunManifest {
            schema: RUN_SCHEMA.into(),
            run_id: id.into(),
            kind,
            created_unix: 1_765_000_000,
            df_version: "0.9.0".into(),
            project_name: "LYSO | test".into(),
            label: "lbl".into(),
            options: RunOptionsInfo {
                lod: Some(FidelityLevel::Lod0),
                spice: Some("behavioral".into()),
            },
            summary,
            files: files.iter().map(|(n, f, b)| entry(n, f, b)).collect(),
            truncated: Vec::new(),
            skipped: Vec::new(),
        };
        fs::write(run.join(MANIFEST_FILE), serde_json::to_vec(&m).unwrap()).unwrap();
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("df_report_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn spectrum() -> Vec<u8> {
        let mut s = String::from("bin_center_mv,counts,fit_counts\n");
        for i in 0..64 {
            let x = i as f64 * 5.0;
            let g = 80.0 * (-(x - 160.0).powi(2) / 400.0).exp();
            s.push_str(&format!("{x},{},{g}\n", g.round() as u64 + 3));
        }
        s.into_bytes()
    }

    #[test]
    fn study_report_has_seed_versions_hash_and_png() {
        let d = tmp("study");
        let proj = br#"{"source":{"seed":4242,"events":10}}"#.to_vec();
        write_run(
            &d,
            "s1",
            RunKind::Study,
            &[
                ("project.dfproj.json", "json", proj.clone()),
                ("spectrum.csv", "csv", spectrum()),
            ],
            serde_json::json!({"resolution_pct": 9.87654321, "photopeak_mv": null}),
        );
        let r = run_report(&d, "s1").unwrap();
        let sha = hex(&Sha256::digest(&proj));
        assert_eq!(r.provenance.seed, Some(4242));
        assert!(!r.provenance.seed_is_default);
        assert_eq!(r.provenance.project_hash_ok, Some(true));
        let md = &r.markdown;
        for want in [
            "| Tohum (seed) | 4242 |",
            "| DetForge sürümü (koşu) | 0.9.0 |",
            &format!(
                "| DetForge sürümü (rapor) | {} |",
                env!("CARGO_PKG_VERSION")
            ),
            &format!("`{sha}` (doğrulandı)"),
            "df-studio run project.dfproj.json --lod 0 --spice behavioral",
            "![report.png](report.png)",
            "| `resolution_pct` | 9.876543 |",
            "| `photopeak_mv` | — |",
            "LYSO \\| test",
            "2025-12-06",
        ] {
            assert!(md.contains(want), "missing {want:?} in\n{md}");
        }
        let (w, h, px) = crate::plot::tests::decode(r.png.as_ref().unwrap());
        assert_eq!((w, h), (plot::WIDTH, plot::HEIGHT));
        assert!(px.contains(&3) && px.contains(&4));

        // Tampering with the project after archiving is reported, not hidden.
        fs::write(d.join("s1/project.dfproj.json"), b"{}").unwrap();
        let r = run_report(&d, "s1").unwrap();
        assert_eq!(r.provenance.project_hash_ok, Some(false));
        assert!(r.markdown.contains("UYUŞMUYOR"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_report_plots_table_and_repeats_values() {
        let d = tmp("sweep");
        let csv = b"value,interaction_eff_pct,resolution_pct\n10,50,\n20,60,\n30,65,\n".to_vec();
        write_run(
            &d,
            "w1",
            RunKind::Sweep,
            &[
                ("project.dfproj.json", "json", br#"{"source":{}}"#.to_vec()),
                ("sweep.csv", "csv", csv),
            ],
            serde_json::json!({"parameter": "crystal_z", "unit": "mm"}),
        );
        let r = run_report(&d, "w1").unwrap();
        assert!(r.png.is_some());
        let md = &r.markdown;
        assert!(
            md.contains("--param crystal_z --values 10,20,30 --lod 0"),
            "{md}"
        );
        assert!(md.contains("etkileşim verimi"), "{md}");
        // Raw seed missing and the stub does not parse as a project: unknown, not invented.
        assert!(md.contains("ÖLÇÜLMEDİ"), "{md}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn run_without_project_or_plot_data_still_reports() {
        let d = tmp("bare");
        write_run(
            &d,
            "b1",
            RunKind::Study,
            &[("events.csv", "csv", b"a\n1\n".to_vec())],
            serde_json::json!({}),
        );
        let r = run_report(&d, "b1").unwrap();
        assert!(r.png.is_none());
        assert_eq!(r.provenance.project_sha256, None);
        assert!(r
            .markdown
            .contains("çizilecek spektrum veya tarama tablosu yok"));
        assert!(r.markdown.contains("ÖLÇÜLMEDİ (arşivde proje dosyası yok)"));
        assert!(matches!(run_report(&d, ".."), Err(LookupError::BadRunId)));
        assert!(matches!(
            run_report(&d, "nope"),
            Err(LookupError::NoSuchRun(_))
        ));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn real_example_project_seed_is_read() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let proj = fs::read(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let expected = serde_json::from_slice::<df_schema::ProjectFile>(&proj)
            .unwrap()
            .source
            .seed;
        let d = tmp("example");
        write_run(
            &d,
            "e1",
            RunKind::Study,
            &[("project.dfproj.json", "json", proj)],
            serde_json::json!({}),
        );
        let r = run_report(&d, "e1").unwrap();
        assert_eq!(r.provenance.seed, Some(expected));
        let sum = run_report_summary(&d, "e1").unwrap();
        assert_eq!(sum.provenance, r.provenance);
        assert_eq!(sum.markdown, r.markdown);
        assert_eq!(sum.has_png, r.png.is_some());
        assert_eq!(run_report_png(&d, "e1").unwrap(), r.png);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn split_summary_and_png_match_full_report_byte_for_byte() {
        let d = tmp("split");
        let proj = br#"{"source":{"seed":77,"events":10}}"#.to_vec();
        write_run(
            &d,
            "s1",
            RunKind::Study,
            &[
                ("project.dfproj.json", "json", proj.clone()),
                ("spectrum.csv", "csv", spectrum()),
            ],
            serde_json::json!({"resolution_pct": 8.5}),
        );
        let full = run_report(&d, "s1").unwrap();
        let sum = run_report_summary(&d, "s1").unwrap();
        let png = run_report_png(&d, "s1").unwrap();
        assert_eq!(sum.manifest, full.manifest);
        assert_eq!(sum.provenance, full.provenance);
        assert_eq!(sum.markdown, full.markdown);
        assert!(sum.has_png);
        assert_eq!(png, full.png);

        let csv = b"value,interaction_eff_pct,resolution_pct\n10,50,\n20,60,\n".to_vec();
        write_run(
            &d,
            "w1",
            RunKind::Sweep,
            &[
                ("project.dfproj.json", "json", proj),
                ("sweep.csv", "csv", csv),
            ],
            serde_json::json!({"parameter": "crystal_z", "unit": "mm"}),
        );
        let full_w = run_report(&d, "w1").unwrap();
        let sum_w = run_report_summary(&d, "w1").unwrap();
        let png_w = run_report_png(&d, "w1").unwrap();
        assert_eq!(sum_w.markdown, full_w.markdown);
        assert_eq!(sum_w.has_png, full_w.png.is_some());
        assert_eq!(png_w, full_w.png);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn summary_matches_full_report_when_spectrum_lacks_fit_counts() {
        let d = tmp("no_fit_col");
        let proj = br#"{"source":{"seed":7,"events":10}}"#.to_vec();
        let spec_no_fit = b"bin_center_mv,counts\n10.0,5\n20.0,12\n".to_vec();
        write_run(
            &d,
            "nf1",
            RunKind::Study,
            &[
                ("project.dfproj.json", "json", proj),
                ("spectrum.csv", "csv", spec_no_fit),
            ],
            serde_json::json!({}),
        );
        let full = run_report(&d, "nf1").unwrap();
        let sum = run_report_summary(&d, "nf1").unwrap();
        let png = run_report_png(&d, "nf1").unwrap();
        assert!(full.png.is_none());
        assert!(png.is_none());
        assert!(!sum.has_png);
        assert_eq!(sum.markdown, full.markdown);
        let _ = fs::remove_dir_all(&d);
    }
}
