//! User-supplied measurement (V2): CSV / NPES JSON / MCA spectrum + setup form → gate →
//! comparison report.
//!
//! The gate is closed while a required setup field (crystal, sensor, bias, temperature) is
//! missing or implausible; the reasons are returned, nothing is guessed. A user import is never
//! a fit input (role `qualitative`): it only feeds the comparison report. Files that declare
//! themselves synthetic ("SYNTHETIC" / "NOT A MEASUREMENT") are labelled "ölçüm değil" in every
//! report artifact.

use crate::compare::{compare, write_report, CompareOptions, Comparison, ReportContext};
use crate::import::{csv_table, npes_json};
use crate::measurement::{Measurement, Spectrum};
use crate::{Dataset, License, Origin, Role, SetupField, DATASET_SCHEMA, OWN_UNPUBLISHED};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// Label put on reports built from synthetic example files.
pub const NOT_A_MEASUREMENT: &str = "ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data";

/// Setup form of a user measurement. `electronics` is optional context; the other four are
/// required.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserSetup {
    #[serde(default)]
    pub crystal: String,
    #[serde(default)]
    pub sensor: String,
    /// SiPM / PMT bias voltage [V].
    #[serde(default)]
    pub bias_v: Option<f64>,
    /// Sensor temperature [°C].
    #[serde(default)]
    pub temperature_c: Option<f64>,
    #[serde(default)]
    pub electronics: String,
}

impl UserSetup {
    /// Why the gate is closed (empty = open).
    pub fn missing(&self) -> Vec<String> {
        let mut r = Vec::new();
        if self.crystal.trim().is_empty() {
            r.push("setup.crystal missing (use \"none\" for a bare sensor)".to_string());
        }
        if self.sensor.trim().is_empty() {
            r.push("setup.sensor missing".to_string());
        }
        match self.bias_v {
            None => r.push("setup.bias_v missing".to_string()),
            Some(v) if !v.is_finite() || v <= 0.0 => {
                r.push(format!("setup.bias_v {v} must be a positive voltage"))
            }
            Some(_) => {}
        }
        match self.temperature_c {
            None => r.push("setup.temperature_c missing".to_string()),
            Some(t) if !t.is_finite() || !(-273.15..=200.0).contains(&t) => r.push(format!(
                "setup.temperature_c {t} is not a plausible °C value"
            )),
            Some(_) => {}
        }
        r
    }
}

/// An imported spectrum plus what is known about the file.
#[derive(Debug, Clone)]
pub struct UserSpectrum {
    pub spectrum: Spectrum,
    /// "csv" | "npes" | "mca"
    pub format: &'static str,
    pub file_name: String,
    pub sha256: String,
    /// The file declares itself synthetic (not a real measurement).
    pub synthetic: bool,
}

/// Outcome of the gate: `open` only if file and form are complete.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserGate {
    pub open: bool,
    pub reasons: Vec<String>,
}

fn looks_synthetic(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("synthetic")
        || t.contains("not a measurement")
        || t.contains("ölçüm değil")
        || t.contains("olcum degil")
}

// ------------------------------------------------------------------ MCA

/// Amptek PMCA `.mca` text: `<<PMCA SPECTRUM>>` header (`KEY - value`), optional
/// `<<CALIBRATION>>` (`LABEL - unit` + `channel value` pairs; linear least squares) and
/// `<<DATA>>` (one count per line) up to `<<END>>`.
pub fn parse_mca(text: &str, name: &str) -> Result<Spectrum, String> {
    #[derive(PartialEq)]
    enum Sec {
        Head,
        Cal,
        Data,
        End,
    }
    let mut sec = Sec::Head;
    let (mut counts, mut pairs) = (Vec::<f64>::new(), Vec::<(f64, f64)>::new());
    let mut meta = BTreeMap::new();
    let mut label = String::new();
    let mut live = None;
    let mut seen_header = false;
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() {
            continue;
        }
        let up = l.to_ascii_uppercase();
        match up.as_str() {
            "<<PMCA SPECTRUM>>" => {
                seen_header = true;
                continue;
            }
            "<<CALIBRATION>>" => {
                sec = Sec::Cal;
                continue;
            }
            "<<DATA>>" => {
                sec = Sec::Data;
                continue;
            }
            "<<END>>" => {
                sec = Sec::End;
                break;
            }
            _ if up.starts_with("<<") => {
                // other sections (ROI, DPP STATUS, …) are skipped
                sec = Sec::End;
                continue;
            }
            _ => {}
        }
        match sec {
            Sec::Head => {
                if let Some((k, v)) = l.split_once(" - ") {
                    if k.trim() == "LIVE_TIME" {
                        live = v.trim().parse::<f64>().ok();
                    }
                    meta.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            Sec::Cal => {
                if let Some(v) = l.strip_prefix("LABEL - ") {
                    label = v.trim().to_string();
                } else {
                    let mut it = l.split_whitespace();
                    let (a, b) = (it.next(), it.next());
                    match (
                        a.and_then(|s| s.parse::<f64>().ok()),
                        b.and_then(|s| s.parse::<f64>().ok()),
                    ) {
                        (Some(a), Some(b)) => pairs.push((a, b)),
                        _ => return Err(format!("MCA: line {}: bad calibration pair", i + 1)),
                    }
                }
            }
            Sec::Data => {
                let v = l
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.0 && v.fract() == 0.0)
                    .ok_or_else(|| format!("MCA: line {}: '{l}' is not a count", i + 1))?;
                counts.push(v);
            }
            Sec::End => {}
        }
    }
    if !seen_header {
        return Err("MCA: missing <<PMCA SPECTRUM>> header".into());
    }
    if sec == Sec::Head || counts.is_empty() {
        return Err("MCA: no <<DATA>> section".into());
    }
    let calibration = if pairs.len() >= 2 {
        let n = pairs.len() as f64;
        let (sx, sy) = pairs.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        let (sxx, sxy) = pairs
            .iter()
            .fold((0.0, 0.0), |a, p| (a.0 + p.0 * p.0, a.1 + p.0 * p.1));
        let den = n * sxx - sx * sx;
        if den.abs() < 1e-12 {
            return Err("MCA: calibration channels are identical".into());
        }
        let slope = (n * sxy - sx * sy) / den;
        if slope <= 0.0 {
            return Err("MCA: calibration is not increasing".into());
        }
        vec![(sy - slope * sx) / n, slope]
    } else {
        Vec::new()
    };
    Ok(Spectrum {
        name: name.to_string(),
        counts,
        x_unit: if calibration.is_empty() {
            "channel".into()
        } else if label.is_empty() {
            "keV".into()
        } else {
            label
        },
        calibration,
        live_time_s: live,
        meta: meta.into_iter().collect(),
    })
}

// ------------------------------------------------------------------ CSV

/// CSV spectrum: one column = counts per channel; ≥ 2 columns = x (channel or calibrated, must
/// be evenly spaced) + counts (column named counts/count/n/cnt/y, else the last one).
pub fn csv_spectrum(text: &str, name: &str) -> Result<Spectrum, String> {
    let t = csv_table(text, name)?;
    if t.rows.len() < 10 {
        return Err("CSV: fewer than 10 rows".into());
    }
    let ncol = t.columns.len();
    let cidx = if ncol == 1 {
        0
    } else {
        t.columns
            .iter()
            .position(|c| ["counts", "count", "n", "cnt", "y"].contains(&c.to_lowercase().as_str()))
            .unwrap_or(ncol - 1)
    };
    let counts = t.column(&t.columns[cidx]).unwrap();
    if counts.iter().any(|c| !c.is_finite() || *c < 0.0) {
        return Err("CSV: counts must be finite and non-negative".into());
    }
    let (mut calibration, mut x_unit) = (Vec::new(), "channel".to_string());
    if ncol >= 2 {
        let xi = if cidx == 0 { 1 } else { 0 };
        let x = t.column(&t.columns[xi]).unwrap();
        if x.iter().any(|v| !v.is_finite()) {
            return Err("CSV: x column has non-numeric cells".into());
        }
        let n = x.len();
        let dx = (x[n - 1] - x[0]) / (n - 1) as f64;
        if dx <= 0.0 {
            return Err("CSV: x column is not increasing".into());
        }
        if x.iter()
            .enumerate()
            .any(|(i, v)| (v - (x[0] + dx * i as f64)).abs() > 1e-3 * dx.abs().max(1e-12))
        {
            return Err("CSV: x column is not evenly spaced (rebin first)".into());
        }
        let is_channel = t.units[xi].is_empty()
            && ["channel", "ch", "bin"].contains(&t.columns[xi].to_lowercase().as_str());
        if is_channel {
            // channel numbers: keep 0-based indices, shift only if the file starts elsewhere
            if (dx - 1.0).abs() > 1e-9 {
                return Err("CSV: channel column must step by 1".into());
            }
        } else {
            calibration = vec![x[0], dx];
            x_unit = if t.units[xi].is_empty() {
                t.columns[xi].clone()
            } else {
                t.units[xi].clone()
            };
        }
    }
    Ok(Spectrum {
        name: name.to_string(),
        counts,
        calibration,
        x_unit,
        live_time_s: None,
        meta: BTreeMap::new(),
    })
}

// ------------------------------------------------------------------ dispatch

/// Imports a user file given as text (the UI uploads text). Format by extension:
/// `.csv/.tsv/.txt/.dat`, `.json` (NPES v2, first spectrum), `.mca`.
pub fn import_user_spectrum(text: &str, file_name: &str) -> Result<UserSpectrum, String> {
    let base = Path::new(file_name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .ok_or("file name missing")?;
    let stem = Path::new(&base)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = Path::new(&base)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (spectrum, format) = match ext.as_str() {
        "mca" => (parse_mca(text, &stem)?, "mca"),
        "json" => {
            let s = npes_json(text, &stem)?
                .into_iter()
                .find_map(|m| match m {
                    Measurement::Spectrum(s) => Some(s),
                    _ => None,
                })
                .ok_or("NPES: no energy spectrum")?;
            (s, "npes")
        }
        "csv" | "tsv" | "txt" | "dat" => (csv_spectrum(text, &stem)?, "csv"),
        other => {
            return Err(format!(
                "unsupported file type '.{other}' — Desteklenmeyen dosya türü. Desteklenenler: \
                 .csv/.tsv/.txt/.dat (spektrum CSV), .json (NPESv2), .mca (Amptek PMCA)"
            ))
        }
    };
    let sha256: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(UserSpectrum {
        synthetic: looks_synthetic(text),
        spectrum,
        format,
        file_name: base,
        sha256,
    })
}

/// Gate for a user import: setup form complete + spectrum usable.
pub fn gate(us: &UserSpectrum, setup: &UserSetup) -> UserGate {
    let mut reasons = setup.missing();
    if us.spectrum.counts.len() < 10 {
        reasons.push("spectrum has fewer than 10 channels".into());
    }
    if us.spectrum.total() <= 0.0 {
        reasons.push("spectrum has no counts".into());
    }
    UserGate {
        open: reasons.is_empty(),
        reasons,
    }
}

/// Dataset record for the report header (qualitative, own, never a fit input).
fn as_dataset(us: &UserSpectrum, setup: &UserSetup) -> Dataset {
    let field = |v: String| SetupField {
        value: v,
        source: "user setup form".into(),
        hint: false,
    };
    let mut s = BTreeMap::new();
    s.insert("crystal".to_string(), field(setup.crystal.clone()));
    s.insert("sensor".to_string(), field(setup.sensor.clone()));
    s.insert(
        "bias".to_string(),
        field(format!("{} V", setup.bias_v.unwrap_or(f64::NAN))),
    );
    s.insert(
        "temperature".to_string(),
        field(format!("{} °C", setup.temperature_c.unwrap_or(f64::NAN))),
    );
    if !setup.electronics.trim().is_empty() {
        s.insert("electronics".to_string(), field(setup.electronics.clone()));
    }
    Dataset {
        schema: DATASET_SCHEMA.into(),
        id: "user_import".into(),
        number: 0,
        title: format!(
            "{}User measurement '{}'",
            if us.synthetic {
                "[NOT A MEASUREMENT] "
            } else {
                ""
            },
            us.file_name
        ),
        authors: vec![],
        year: None,
        doi: None,
        url: "local-file".into(),
        role: Role::Qualitative,
        origin: Origin::Own,
        license: License {
            id: OWN_UNPUBLISHED.into(),
            verified: false,
            source: String::new(),
        },
        record_verified: false,
        verified_on: None,
        calibrates: vec![],
        files: vec![],
        setup: s,
        notes: vec![],
    }
}

/// Result of [`compare_user`].
#[derive(Debug, Clone, Serialize)]
pub struct UserReport {
    pub gate: UserGate,
    pub synthetic: bool,
    pub label: Option<&'static str>,
    pub comparison: Option<Comparison>,
    pub report_dir: Option<String>,
}

/// Gate → comparison → report files in `out_dir` (report.md carries the setup table and, for
/// synthetic files, the "ölçüm değil" banner; `user_import.json` records setup + file checksum).
/// Closed gate: nothing is written and `comparison` is `None`.
pub fn compare_user(
    us: &UserSpectrum,
    setup: &UserSetup,
    sim_values: &[f64],
    run_id: &str,
    out_dir: &Path,
    opts: &CompareOptions,
) -> Result<UserReport, String> {
    let g = gate(us, setup);
    let label = us.synthetic.then_some(NOT_A_MEASUREMENT);
    if !g.open {
        return Ok(UserReport {
            gate: g,
            synthetic: us.synthetic,
            label,
            comparison: None,
            report_dir: None,
        });
    }
    let c = compare(&us.spectrum, sim_values, opts)?;
    let ds = as_dataset(us, setup);
    write_report(
        out_dir,
        &c,
        &ReportContext {
            dataset: &ds,
            measurement: &us.file_name,
            run_id,
        },
    )?;
    let md_path = out_dir.join("report.md");
    let body = std::fs::read_to_string(&md_path).map_err(|e| e.to_string())?;
    let mut head = String::new();
    if let Some(l) = label {
        head.push_str(&format!("> **{l}**\n\n"));
    }
    head.push_str(&format!(
        "## Setup (user form)\n\n| field | value |\n|---|---|\n| crystal | {} |\n| sensor | {} |\n| bias | {} V |\n| temperature | {} °C |\n| electronics | {} |\n| file | `{}` ({}, sha256 `{}`) |\n\n",
        setup.crystal,
        setup.sensor,
        setup.bias_v.unwrap_or(f64::NAN),
        setup.temperature_c.unwrap_or(f64::NAN),
        if setup.electronics.trim().is_empty() { "not stated" } else { &setup.electronics },
        us.file_name,
        us.format,
        us.sha256
    ));
    std::fs::write(&md_path, head + &body).map_err(|e| e.to_string())?;
    let rec = serde_json::json!({
        "file": us.file_name, "format": us.format, "sha256": us.sha256,
        "synthetic": us.synthetic, "label": label, "setup": setup, "run_id": run_id,
    });
    std::fs::write(
        out_dir.join("user_import.json"),
        serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())? + "\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(UserReport {
        gate: g,
        synthetic: us.synthetic,
        label,
        comparison: Some(c),
        report_dir: Some(out_dir.display().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(name: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/user_measurement")
                .join(name),
        )
        .unwrap()
    }

    fn setup() -> UserSetup {
        UserSetup {
            crystal: "LYSO 3x3x20 mm".into(),
            sensor: "SiPM 6 mm".into(),
            bias_v: Some(29.5),
            temperature_c: Some(21.0),
            electronics: String::new(),
        }
    }

    /// Deterministic simulated pulse heights [mV]: photopeak 100 mV (7.5 %) + continuum.
    fn sim_events() -> Vec<f64> {
        let mut seed = 99u64;
        let mut u = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut v = Vec::new();
        for _ in 0..60_000 {
            if u() < 0.35 {
                let g: f64 = (0..12).map(|_| u()).sum::<f64>() - 6.0;
                v.push(100.0 + 3.18 * g);
            } else {
                v.push(72.0 * u());
            }
        }
        v
    }

    #[test]
    fn mca_and_csv_examples_agree_and_are_labelled_synthetic() {
        let m =
            import_user_spectrum(&example("synthetic_cs137.mca"), "synthetic_cs137.mca").unwrap();
        let c =
            import_user_spectrum(&example("synthetic_cs137.csv"), "synthetic_cs137.csv").unwrap();
        assert!(m.synthetic && c.synthetic);
        assert_eq!(m.format, "mca");
        assert_eq!(m.spectrum.counts, c.spectrum.counts);
        assert_eq!(m.spectrum.x_unit, "keV");
        assert!((m.spectrum.x(100) - 300.0).abs() < 1e-9);
        assert!((c.spectrum.x(100) - 300.0).abs() < 1e-9);
        assert_eq!(m.spectrum.live_time_s, Some(600.0));
    }

    #[test]
    fn closed_gate_lists_every_missing_field_and_writes_nothing() {
        let us = import_user_spectrum(&example("synthetic_cs137.csv"), "s.csv").unwrap();
        let mut bad = UserSetup::default();
        let g = gate(&us, &bad);
        assert!(!g.open);
        for k in ["crystal", "sensor", "bias_v", "temperature_c"] {
            assert!(
                g.reasons.iter().any(|r| r.contains(k)),
                "{k}: {:?}",
                g.reasons
            );
        }
        bad.bias_v = Some(-3.0);
        assert!(gate(&us, &bad)
            .reasons
            .iter()
            .any(|r| r.contains("positive")));
        let dir = std::env::temp_dir().join(format!("df-user-closed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = compare_user(&us, &bad, &[1.0; 10], "r", &dir, &CompareOptions::default()).unwrap();
        assert!(r.comparison.is_none() && r.report_dir.is_none());
        assert!(!dir.exists());
    }

    #[test]
    fn synthetic_example_produces_a_labelled_report() {
        let us =
            import_user_spectrum(&example("synthetic_cs137.mca"), "synthetic_cs137.mca").unwrap();
        let dir = std::env::temp_dir().join(format!("df-user-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = compare_user(
            &us,
            &setup(),
            &sim_events(),
            "synthetic-run",
            &dir,
            &CompareOptions::default(),
        )
        .unwrap();
        assert!(r.gate.open, "{:?}", r.gate);
        assert_eq!(r.label, Some(NOT_A_MEASUREMENT));
        let c = r.comparison.unwrap();
        assert!(c.measured_peak.is_some() && c.chi2_ndf.is_finite());
        let md = std::fs::read_to_string(dir.join("report.md")).unwrap();
        assert!(md.starts_with("> **ÖLÇÜM DEĞİL"), "{}", &md[..80]);
        assert!(md.contains("LYSO 3x3x20 mm") && md.contains("Qualitative comparison only"));
        let rec = std::fs::read_to_string(dir.join("user_import.json")).unwrap();
        assert!(rec.contains("\"synthetic\": true"));
        assert!(dir.join("overlay.svg").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_looking_file_gets_no_label_and_bad_files_are_errors() {
        let us = import_user_spectrum(
            "energy [keV],counts\n0,1\n1,2\n2,3\n3,4\n4,5\n5,6\n6,7\n7,8\n8,9\n9,10\n",
            "bench.csv",
        )
        .unwrap();
        assert!(!us.synthetic);
        for (t, f, why) in [
            ("a,b\n1,2\n", "x.csv", "fewer than 10"),
            ("x", "x.mca", "header"),
            (
                "<<PMCA SPECTRUM>>\n<<DATA>>\n1.5\n<<END>>",
                "x.mca",
                "not a count",
            ),
            ("", "x.exe", "unsupported"),
        ] {
            let e = import_user_spectrum(t, f).unwrap_err();
            assert!(e.contains(why), "{f}: {e}");
        }
        // uneven x axis is refused, not interpolated
        let uneven = "e,counts\n0,1\n1,1\n2,1\n3,1\n4,1\n5,1\n6,1\n7,1\n8,1\n20,1\n";
        assert!(import_user_spectrum(uneven, "u.csv")
            .unwrap_err()
            .contains("evenly"));
    }
}
