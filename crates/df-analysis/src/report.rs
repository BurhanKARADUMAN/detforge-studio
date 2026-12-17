//! Run report: Markdown (provenance, reproducibility, summary, files) plus a PNG plot, built
//! on demand from an archived run. Nothing is written into the run directory.
//!
//! Reproducibility block: seed (effective `source.seed` of the archived project), DetForge
//! version that wrote the run and the one that built the report, and the SHA-256 of the
//! archived `project.dfproj.json` (re-hashed and checked against the manifest).

use crate::archive::{RunKind, RunManifest};
use crate::export::{run_file, run_manifest, LookupError};
use crate::plot::{self, Series, Style};
use sha2::{Digest, Sha256};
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

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn provenance(runs_dir: &Path, m: &RunManifest) -> Provenance {
    let entry = m.files.iter().find(|f| f.name == PROJECT_FILE);
    let bytes = entry
        .and_then(|_| run_file(runs_dir, &m.run_id, PROJECT_FILE).ok())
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
fn read_csv(runs_dir: &Path, run_id: &str, name: &str, cols: &[&str]) -> Option<Vec<Vec<f64>>> {
    let text = std::fs::read_to_string(run_file(runs_dir, run_id, name).ok()?).ok()?;
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next()?.split(',').map(str::trim).collect();
    let idx: Vec<usize> = cols
        .iter()
        .map(|c| head.iter().position(|h| h == c))
        .collect::<Option<_>>()?;
    let mut out = vec![Vec::new(); cols.len()];
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let cells: Vec<&str> = line.split(',').collect();
        for (k, i) in idx.iter().enumerate() {
            let v = cells
                .get(*i)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(f64::NAN);
            out[k].push(v);
        }
    }
    Some(out)
}

/// The plot and its Markdown caption.
fn plot_for(runs_dir: &Path, m: &RunManifest) -> Option<(Vec<u8>, String)> {
    match m.kind {
        RunKind::Study => {
            let c = read_csv(
                runs_dir,
                &m.run_id,
                "spectrum.csv",
                &["bin_center_mv", "counts", "fit_counts"],
            )?;
            let png = plot::render(&Series {
                x: &c[0],
                y: &c[1],
                style: Style::Bars,
                overlay: Some(&c[2]),
            })?;
            Some((
                png,
                "MCA darbe yüksekliği spektrumu (`spectrum.csv`). Yatay eksen: darbe yüksekliği [mV]; \
                 dikey eksen: olay sayısı; mavi: histogram, turuncu: fotopik Gauss fiti."
                    .to_string(),
            ))
        }
        RunKind::Sweep => {
            let param = m
                .summary
                .get("parameter")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let unit = m.summary.get("unit").and_then(|v| v.as_str()).unwrap_or("");
            let c = read_csv(
                runs_dir,
                &m.run_id,
                "sweep.csv",
                &["value", "resolution_pct", "interaction_eff_pct"],
            )?;
            let (y, what) = if c[1].iter().any(|v| v.is_finite()) {
                (&c[1], "enerji çözünürlüğü FWHM/ortalama [%]")
            } else {
                (&c[2], "etkileşim verimi [%]")
            };
            let png = plot::render(&Series {
                x: &c[0],
                y,
                style: Style::Line,
                overlay: None,
            })?;
            Some((
                png,
                format!(
                    "Tarama (`sweep.csv`). Yatay eksen: `{param}` [{unit}]; dikey eksen: {what}."
                ),
            ))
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

fn reproduce_command(runs_dir: &Path, m: &RunManifest) -> String {
    let flags = option_flags(m);
    match m.kind {
        RunKind::Study => format!("df-studio run {PROJECT_FILE}{flags}"),
        RunKind::Sweep => {
            let param = m
                .summary
                .get("parameter")
                .and_then(|v| v.as_str())
                .unwrap_or("<KEY>");
            let values = read_csv(runs_dir, &m.run_id, "sweep.csv", &["value"])
                .map(|c| {
                    c[0].iter()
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

fn markdown(runs_dir: &Path, m: &RunManifest, p: &Provenance, plot: Option<&str>) -> String {
    let mut t = format!("# DetForge koşu raporu — {}\n\n", m.run_id);
    t.push_str("## Yeniden üretilebilirlik\n\n| Alan | Değer |\n|---|---|\n");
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
        t.push_str(&format!("| {k} | {v} |\n"));
    }
    t.push_str(&format!(
        "\nAynı sonucu yeniden üretmek için arşivdeki proje dosyasıyla (geçersiz kılmalar uygulanmış \
         hâli) depo kökünden:\n\n```\n{}\n```\n",
        reproduce_command(runs_dir, m)
    ));
    if p.run_version != p.report_version && !p.run_version.is_empty() {
        t.push_str(&format!(
            "\n> Not: koşu {} sürümüyle yazıldı, rapor {} sürümüyle oluşturuldu; yeniden üretimde \
             sonuçlar sürüm farkı kadar değişebilir.\n",
            p.run_version, p.report_version
        ));
    }

    if let Some(obj) = m.summary.as_object().filter(|o| !o.is_empty()) {
        t.push_str("\n## Özet\n\n| Büyüklük | Değer |\n|---|---|\n");
        for (k, v) in obj {
            t.push_str(&format!("| `{}` | {} |\n", cell(k), json_cell(v)));
        }
    }

    t.push_str("\n## Grafik\n\n");
    match plot {
        Some(caption) => t.push_str(&format!("![{REPORT_PNG}]({REPORT_PNG})\n\n{caption}\n")),
        None => t.push_str("Bu koşuda çizilecek spektrum veya tarama tablosu yok.\n"),
    }

    t.push_str(
        "\n## Dosyalar\n\n| Dosya | Biçim | Bayt | Satır | SHA-256 |\n|---|---|---:|---:|---|\n",
    );
    for f in &m.files {
        t.push_str(&format!(
            "| `{}` | {} | {} | {} | `{}` |\n",
            cell(&f.name),
            cell(&f.format),
            f.bytes,
            f.rows.map(|r| r.to_string()).unwrap_or_else(|| "—".into()),
            f.sha256
        ));
    }
    if !m.truncated.is_empty() || !m.skipped.is_empty() {
        t.push_str("\n## Sınırlar\n\n");
        for tr in &m.truncated {
            t.push_str(&format!(
                "- `{}` kısaltıldı: {} / {} satır yazıldı.\n",
                cell(&tr.file),
                tr.rows_written,
                tr.rows_total
            ));
        }
        for s in &m.skipped {
            t.push_str(&format!(
                "- `{}` arşive alınmadı ({} B): {}\n",
                cell(&s.name),
                s.bytes,
                cell(&s.reason)
            ));
        }
    }
    t
}

/// Builds the report of `run_id`.
pub fn run_report(runs_dir: &Path, run_id: &str) -> Result<RunReport, LookupError> {
    let m = run_manifest(runs_dir, run_id)?;
    let provenance = provenance(runs_dir, &m);
    let plot = plot_for(runs_dir, &m);
    let markdown = markdown(
        runs_dir,
        &m,
        &provenance,
        plot.as_ref().map(|(_, c)| c.as_str()),
    );
    Ok(RunReport {
        manifest: m,
        provenance,
        markdown,
        png: plot.map(|(p, _)| p),
    })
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
        let _ = fs::remove_dir_all(&d);
    }
}
