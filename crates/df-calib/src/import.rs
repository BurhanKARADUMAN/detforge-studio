//! Importers → [`Measurement`] / [`MeasuredDataset`]: NPES JSON (v2), CSV spectrum & waveform,
//! ORTEC `.chn`, ANSI N42.42 `.n42`/`.xml`, Amptek `.mca`, xlsx (first or named sheet) and HDF5
//! (converted inside WSL with h5py from the `detforge` analysis environment).

use crate::measurement::{
    edges_from_centers, split_unit, validate_bin_edges, MeasuredDataset, Measurement, Spectrum,
    Table, Waveform,
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

// ------------------------------------------------------------------ NPES JSON

/// NPES v2 (https://github.com/OpenGammaProject/NPES-JSON, MIT): every data package yields its
/// energy spectrum and, if present, its background spectrum.
pub fn npes_json(text: &str, name: &str) -> Result<Vec<Measurement>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("NPES: {e}"))?;
    match v.get("schemaVersion").and_then(Value::as_str) {
        Some("NPESv2") => {}
        Some(other) => return Err(format!("NPES: unsupported schemaVersion '{other}'")),
        None => return Err("NPES: missing schemaVersion".into()),
    }
    let data = v
        .get("data")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("NPES: 'data' must be a non-empty array")?;
    let mut out = Vec::new();
    for (i, pkg) in data.iter().enumerate() {
        let rd = pkg
            .get("resultData")
            .ok_or_else(|| format!("NPES: data[{i}] has no resultData"))?;
        let mut meta = BTreeMap::new();
        for (sec, keys) in [
            ("deviceData", &["deviceName", "softwareName"][..]),
            ("sampleInfo", &["name", "location", "time", "note"][..]),
        ] {
            for k in keys {
                if let Some(s) = pkg.get(sec).and_then(|d| d.get(*k)).and_then(Value::as_str) {
                    meta.insert(format!("{sec}.{k}"), s.to_string());
                }
            }
        }
        for k in ["startTime", "endTime"] {
            if let Some(s) = rd.get(k).and_then(Value::as_str) {
                meta.insert(k.to_string(), s.to_string());
            }
        }
        let mut any = false;
        for (key, suffix) in [
            ("energySpectrum", ""),
            ("backgroundEnergySpectrum", " background"),
        ] {
            let Some(es) = rd.get(key) else { continue };
            any = true;
            let path = format!("data[{i}].resultData.{key}");
            let counts: Vec<f64> = es
                .get("spectrum")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("NPES: {path}.spectrum missing"))?
                .iter()
                .map(|c| {
                    c.as_u64()
                        .map(|n| n as f64)
                        .ok_or_else(|| format!("NPES: {path}.spectrum has a non-integer bin"))
                })
                .collect::<Result<_, _>>()?;
            let n = es
                .get("numberOfChannels")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("NPES: {path}.numberOfChannels missing"))?;
            if n as usize != counts.len() {
                return Err(format!(
                    "NPES: {path}: numberOfChannels {n} but {} bins",
                    counts.len()
                ));
            }
            let mut calibration = Vec::new();
            if let Some(cal) = es.get("energyCalibration") {
                calibration = cal
                    .get("coefficients")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("NPES: {path}.energyCalibration.coefficients missing"))?
                    .iter()
                    .map(|c| {
                        c.as_f64()
                            .ok_or("NPES: calibration coefficient is not a number")
                    })
                    .collect::<Result<_, _>>()?;
                let order = cal.get("polynomialOrder").and_then(Value::as_u64);
                if order != Some(calibration.len() as u64 - 1) {
                    return Err(format!(
                        "NPES: {path}: polynomialOrder {order:?} does not match {} coefficients",
                        calibration.len()
                    ));
                }
            }
            let mut m = meta.clone();
            if let Some(p) = es.get("validPulseCount").and_then(Value::as_u64) {
                m.insert("validPulseCount".into(), p.to_string());
            }
            out.push(Measurement::Spectrum(Spectrum {
                name: if data.len() > 1 {
                    format!("{name}[{i}]{suffix}")
                } else {
                    format!("{name}{suffix}")
                },
                x_unit: if calibration.is_empty() {
                    "channel".into()
                } else {
                    "keV".into()
                },
                counts,
                calibration,
                live_time_s: es.get("measurementTime").and_then(Value::as_f64),
                meta: m,
            }));
        }
        if !any {
            return Err(format!(
                "NPES: data[{i}] has neither energySpectrum nor backgroundEnergySpectrum"
            ));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ NPES preview (UI)

/// Spectrum preview for the UI and the curve fits: NPES v2 (`data[]` wrapper) and the older
/// unwrapped shape, metadata + calibrated `[x, counts]` points. Use [`npes_json`] to import
/// NPES v2 as measurements.
#[derive(Debug, Clone, Serialize)]
pub struct NpesImportedSpectrum {
    pub schema_version: String,
    pub title: String,
    pub detector: String,
    pub source_nuclide: String,
    pub measurement_time_s: Option<f64>,
    pub has_background: bool,
    pub points: Vec<[f64; 2]>,
    pub total_counts: f64,
}

pub fn npes_preview(json_text: &str) -> Result<NpesImportedSpectrum, String> {
    let v: serde_json::Value =
        serde_json::from_str(json_text).map_err(|e| format!("Invalid NPES-JSON: {e}"))?;

    let schema_version = v["schemaVersion"].as_str().unwrap_or("legacy").to_string();

    // Official NPESv2 wraps records in `data: [ { deviceData, sampleInfo, resultData } ]`
    let entry = v
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|arr| arr.first())
        .unwrap_or(&v);

    let title = entry["resultSpec"]["name"]
        .as_str()
        .or_else(|| entry["sampleInfo"]["name"].as_str())
        .or_else(|| entry["title"].as_str())
        .unwrap_or("NPES Spectrum")
        .to_string();
    let detector = entry["deviceData"]["deviceName"]
        .as_str()
        .or_else(|| entry["deviceSpec"]["model"].as_str())
        .or_else(|| entry["detector"].as_str())
        .unwrap_or("Open Gamma Detector")
        .to_string();
    let nuclide = entry["sampleInfo"]["name"]
        .as_str()
        .or_else(|| entry["nuclide"].as_str())
        .unwrap_or("Unknown")
        .to_string();

    let es = &entry["resultData"]["energySpectrum"];
    let counts_arr = es["spectrum"]
        .as_array()
        .or_else(|| entry["counts"].as_array())
        .ok_or("NPES-JSON missing resultData.energySpectrum.spectrum or counts array")?;

    let measurement_time_s = es["measurementTime"].as_f64();
    let has_background = entry["resultData"]["backgroundEnergySpectrum"]["spectrum"]
        .as_array()
        .is_some();

    let coeffs: Vec<f64> = es["energyCalibration"]["coefficients"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_default();

    let mut points = Vec::with_capacity(counts_arr.len());
    let mut total_counts = 0.0;
    for (idx, item) in counts_arr.iter().enumerate() {
        let ch = idx as f64;
        let cnt = item.as_f64().unwrap_or(0.0).max(0.0);
        let x = if coeffs.len() >= 2 {
            coeffs
                .iter()
                .enumerate()
                .map(|(pow, &c)| c * ch.powi(pow as i32))
                .sum()
        } else if coeffs.len() == 1 {
            coeffs[0] + ch
        } else {
            ch
        };
        points.push([x, cnt]);
        total_counts += cnt;
    }
    if points.len() < 3 {
        return Err("NPES-JSON spectrum has fewer than 3 bins".to_string());
    }

    Ok(NpesImportedSpectrum {
        schema_version,
        title,
        detector,
        source_nuclide: nuclide,
        measurement_time_s,
        has_background,
        points,
        total_counts,
    })
}

// ------------------------------------------------------------------ CSV

fn parse_cell(s: &str) -> f64 {
    let t = s.trim().trim_matches('"');
    t.parse::<f64>()
        .or_else(|_| t.replace(',', ".").parse::<f64>())
        .unwrap_or(f64::NAN)
}

/// Numeric CSV (`,` `;` tab or whitespace separated; units as `name [unit]`). A first row whose
/// cells are all numeric is data, not a header: the columns are then named c1..cN.
pub fn csv_table(text: &str, name: &str) -> Result<Table, String> {
    let text = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .collect();
    let head = *lines.first().ok_or("CSV: empty")?;
    let sep = [';', '\t', ',']
        .into_iter()
        .max_by_key(|c| head.matches(*c).count())
        .filter(|c| head.contains(*c));
    let split = |l: &str| -> Vec<String> {
        match sep {
            Some(c) => l.split(c).map(str::to_string).collect(),
            None => l.split_whitespace().map(str::to_string).collect(),
        }
    };
    let first = split(head);
    let has_header = first.iter().any(|c| parse_cell(c).is_nan());
    let (columns, units): (Vec<String>, Vec<String>) = if has_header {
        first.iter().map(|h| split_unit(h)).unzip()
    } else {
        (1..=first.len())
            .map(|i| (format!("c{i}"), String::new()))
            .unzip()
    };
    let mut rows = Vec::new();
    for (i, l) in lines.iter().enumerate().skip(usize::from(has_header)) {
        let r: Vec<f64> = split(l).iter().map(|c| parse_cell(c)).collect();
        if r.len() != columns.len() {
            return Err(format!(
                "CSV: row {} has {} cells, header has {}",
                i + 1,
                r.len(),
                columns.len()
            ));
        }
        rows.push(r);
    }
    Ok(Table {
        name: name.to_string(),
        columns,
        units,
        rows,
    })
}

/// Two columns of a table as a waveform (time column in ns, s or us).
pub fn table_to_waveform(t: &Table, time_col: &str, value_col: &str) -> Result<Waveform, String> {
    let i = t
        .columns
        .iter()
        .position(|c| c == time_col)
        .ok_or("no time column")?;
    let j = t
        .columns
        .iter()
        .position(|c| c == value_col)
        .ok_or("no value column")?;
    let scale = match t.units[i].as_str() {
        "s" => 1e9,
        "ms" => 1e6,
        "us" | "µs" => 1e3,
        "ns" | "" => 1.0,
        "ps" => 1e-3,
        u => return Err(format!("unknown time unit '{u}'")),
    };
    if t.units.len() != t.columns.len() || t.rows.iter().any(|r| r.len() != t.columns.len()) {
        return Err(format!(
            "table '{}' is ragged (rows and header differ in width)",
            t.name
        ));
    }
    Ok(Waveform {
        name: format!("{}:{value_col}", t.name),
        t_ns: t.rows.iter().map(|r| r[i] * scale).collect(),
        values: t.rows.iter().map(|r| r[j]).collect(),
        unit: t.units[j].clone(),
    })
}

// ------------------------------------------------------------------ xlsx

fn xml_unescape(s: &str) -> String {
    // numeric character references first (&#176; &#xB0;)
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("&#") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        let end = tail.find(';').unwrap_or(0);
        let code = if let Some(hex) = tail[..end].strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            tail[..end].parse().ok()
        };
        match code.and_then(char::from_u32) {
            Some(c) if end > 0 => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Text of every `<tag ...>…</tag>` element, in order (no nesting of the same tag).
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<(&'a str, &'a str)> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(a) = rest.find(&open) {
        let after = &rest[a + open.len()..];
        // make sure it is exactly <tag followed by space, '>' or '/'
        if !after.starts_with([' ', '>', '/']) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let attrs = &after[..gt];
        if attrs.ends_with('/') {
            out.push((attrs, ""));
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find(&close) else { break };
        out.push((attrs, &body[..end]));
        rest = &body[end + close.len()..];
    }
    out
}

fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let i = attrs.find(&key)? + key.len();
    let j = attrs[i..].find('"')?;
    Some(&attrs[i..i + j])
}

/// Zero-based column of a cell reference such as `C7`; `None` unless it starts with 1–3 letters
/// naming a column within Excel's limit (XFD = 16384). Untrusted input: a reference without
/// letters used to underflow, and a huge one to overflow or allocate gigabytes.
fn col_index(cell_ref: &str) -> Option<usize> {
    let letters: Vec<u8> = cell_ref
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let n = letters.iter().fold(0usize, |acc, b| {
        acc * 26 + (b.to_ascii_uppercase() - b'A' + 1) as usize
    });
    (n <= 16_384).then(|| n - 1)
}

/// Reads one worksheet of an .xlsx (Office Open XML) as a table; the first row is the header.
/// `sheet`: sheet name, or None for the first sheet.
pub fn xlsx_table(bytes: &[u8], sheet: Option<&str>, name: &str) -> Result<Table, String> {
    let mut zip =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("xlsx: {e}"))?;
    let mut read = |path: &str| -> Result<Option<String>, String> {
        match zip.by_name(path) {
            Ok(mut f) => {
                if f.size() > 256 << 20 {
                    return Err(format!("xlsx: {path} larger than 256 MB"));
                }
                let mut s = String::new();
                f.read_to_string(&mut s)
                    .map_err(|e| format!("xlsx: {path}: {e}"))?;
                Ok(Some(s))
            }
            Err(zip::result::ZipError::FileNotFound) => Ok(None),
            Err(e) => Err(format!("xlsx: {path}: {e}")),
        }
    };
    let shared: Vec<String> = match read("xl/sharedStrings.xml")? {
        Some(x) => elements(&x, "si")
            .into_iter()
            .map(|(_, body)| {
                elements(body, "t")
                    .into_iter()
                    .map(|(_, t)| xml_unescape(t))
                    .collect::<String>()
            })
            .collect(),
        None => Vec::new(),
    };
    let workbook = read("xl/workbook.xml")?.ok_or("xlsx: no workbook.xml")?;
    let rels = read("xl/_rels/workbook.xml.rels")?.ok_or("xlsx: no workbook relations")?;
    let sheets = elements(&workbook, "sheet");
    let (_, rid) = sheets
        .iter()
        .map(|(a, _)| (attr(a, "name").unwrap_or(""), attr(a, "r:id").unwrap_or("")))
        .find(|(n, _)| sheet.is_none_or(|s| s == *n))
        .ok_or_else(|| format!("xlsx: no sheet {:?}", sheet))?;
    let target = elements(&rels, "Relationship")
        .iter()
        .find(|(a, _)| attr(a, "Id") == Some(rid))
        .and_then(|(a, _)| attr(a, "Target"))
        .ok_or("xlsx: sheet relation not found")?
        .trim_start_matches('/')
        .trim_start_matches("xl/")
        .to_string();
    let xml = read(&format!("xl/{target}"))?.ok_or("xlsx: worksheet missing")?;
    let mut grid: Vec<Vec<Option<String>>> = Vec::new();
    for (_, row) in elements(&xml, "row") {
        let mut cells = Vec::new();
        for (a, body) in elements(row, "c") {
            let ci = match attr(a, "r") {
                Some(r) => col_index(r).ok_or_else(|| format!("xlsx: bad cell reference '{r}'"))?,
                None => cells.len(),
            };
            let raw = elements(body, "v").first().map(|(_, v)| xml_unescape(v));
            let text = match attr(a, "t") {
                Some("s") => raw
                    .and_then(|i| i.parse::<usize>().ok())
                    .and_then(|i| shared.get(i).cloned()),
                Some("inlineStr") => Some(
                    elements(body, "t")
                        .into_iter()
                        .map(|(_, t)| xml_unescape(t))
                        .collect(),
                ),
                _ => raw,
            };
            if cells.len() <= ci {
                cells.resize(ci + 1, None);
            }
            cells[ci] = text;
        }
        grid.push(cells);
    }
    let head = grid.first().ok_or("xlsx: empty sheet")?;
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    let (columns, units): (Vec<String>, Vec<String>) = (0..width)
        .map(|i| split_unit(head.get(i).cloned().flatten().as_deref().unwrap_or("")))
        .unzip();
    let rows = grid[1..]
        .iter()
        .filter(|r| r.iter().any(Option::is_some))
        .map(|r| {
            (0..width)
                .map(|i| {
                    r.get(i)
                        .cloned()
                        .flatten()
                        .map(|s| parse_cell(&s))
                        .unwrap_or(f64::NAN)
                })
                .collect()
        })
        .collect();
    Ok(Table {
        name: name.to_string(),
        columns,
        units,
        rows,
    })
}

// ------------------------------------------------------------------ HDF5 (via WSL h5py)

/// Converter run inside WSL: prints {dataset path: {shape, dtype, data (≤ max_values)}} as JSON.
pub const H5_TO_JSON_PY: &str = r#"
import json, sys
import h5py, numpy as np
path, limit = sys.argv[1], int(sys.argv[2])
out = {}
def visit(name, obj):
    if isinstance(obj, h5py.Dataset) and obj.dtype.kind in "iufb":
        n = int(np.prod(obj.shape)) if obj.shape else 1
        entry = {"shape": list(obj.shape), "dtype": str(obj.dtype), "size": n,
                 "attrs": {k: (v.tolist() if hasattr(v, "tolist") else str(v)) for k, v in obj.attrs.items()}}
        if n <= limit:
            entry["data"] = np.asarray(obj[()], dtype=float).ravel().tolist()
        out[name] = entry
with h5py.File(path, "r") as f:
    f.visititems(visit)
json.dump(out, sys.stdout)
"#;

/// Lists the numeric datasets of an HDF5 file (WSL python with h5py); datasets with at most
/// `max_values` values come back as 1-D tables named after their HDF5 path.
pub fn hdf5_tables(python: &str, path: &Path, max_values: usize) -> Result<Vec<Table>, String> {
    let wsl_path = df_core::wsl::win_path_to_wsl(path)?;
    let script = std::env::temp_dir().join(format!("df_h5_to_json_{}.py", std::process::id()));
    std::fs::write(&script, H5_TO_JSON_PY).map_err(|e| e.to_string())?;
    let script_wsl = df_core::wsl::win_path_to_wsl(&script)?;
    let out = std::process::Command::new("wsl")
        .args([
            "-e",
            python,
            &script_wsl,
            &wsl_path,
            &max_values.to_string(),
        ])
        .output()
        .map_err(|e| format!("wsl: {e}"))?;
    let _ = std::fs::remove_file(&script);
    if !out.status.success() {
        return Err(format!(
            "h5py conversion failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("h5 json: {e}"))?;
    let mut tables = Vec::new();
    for (name, e) in v.as_object().ok_or("h5 json: not an object")? {
        let Some(data) = e.get("data").and_then(Value::as_array) else {
            continue;
        };
        tables.push(Table {
            name: name.clone(),
            columns: vec![name.rsplit('/').next().unwrap_or(name).to_string()],
            units: vec![String::new()],
            rows: data
                .iter()
                .map(|x| vec![x.as_f64().unwrap_or(f64::NAN)])
                .collect(),
        });
    }
    Ok(tables)
}

// ------------------------------------------------------------------ dispatch

/// Header of the coincidence-counter run log (MUON_KALIBRASYON_V1 `measurements.csv`, the
/// project's own two-PMT muon telescope).
pub const COUNTER_HEADER: &[&str] = &[
    "run_id",
    "timestamp_local",
    "mode",
    "target_label",
    "geometry_id",
    "threshold1_mv",
    "threshold2_mv",
    "window_half_ns",
    "delay_ns",
    "duration_s",
    "single1_count",
    "single2_count",
    "coinc_count",
    "temperature_c",
    "notes",
];
const COUNTER_HEADER_START: &str = "run_id,timestamp_local,mode,";

/// Coincidence-counter run log → table with `mode_code` (0 dark, 1 empty, 2 target), the
/// settings, the counts and the derived rates `rate1_hz`, `rate2_hz`, `coinc_rate_hz`.
/// Refuses an empty log (no invented counts), non-integer or negative counts, a non-positive
/// duration and a coincidence count above either single count.
pub fn counter_runs_csv(text: &str, name: &str) -> Result<Table, String> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|l| !l.trim().is_empty());
    let header: Vec<&str> = lines
        .next()
        .ok_or("empty file")?
        .split(',')
        .map(str::trim)
        .collect();
    if header != COUNTER_HEADER {
        return Err(format!(
            "counter log header must be {}",
            COUNTER_HEADER.join(",")
        ));
    }
    let col = |n: &str| COUNTER_HEADER.iter().position(|h| *h == n).unwrap();
    let columns = [
        "mode_code",
        "threshold1_mv",
        "threshold2_mv",
        "window_half_ns",
        "delay_ns",
        "duration_s",
        "single1_count",
        "single2_count",
        "coinc_count",
        "temperature_c",
        "rate1_hz",
        "rate2_hz",
        "coinc_rate_hz",
    ];
    let units = [
        "", "mV", "mV", "ns", "ns", "s", "", "", "", "degC", "Hz", "Hz", "Hz",
    ];
    let mut rows = Vec::new();
    for (k, line) in lines.enumerate() {
        let f: Vec<&str> = line
            .splitn(COUNTER_HEADER.len(), ',')
            .map(str::trim)
            .collect();
        let at = |n: &str| f.get(col(n)).copied().unwrap_or("");
        let row = k + 2;
        let num = |n: &str| -> Result<f64, String> {
            at(n)
                .parse::<f64>()
                .map_err(|_| format!("line {row}: {n} '{}' is not a number", at(n)))
        };
        let count = |n: &str| -> Result<f64, String> {
            let v = num(n)?;
            if v < 0.0 || v.fract() != 0.0 {
                return Err(format!("line {row}: {n} must be a non-negative integer"));
            }
            Ok(v)
        };
        let mode = match at("mode") {
            "dark" => 0.0,
            "empty" => 1.0,
            "target" => 2.0,
            m => return Err(format!("line {row}: mode '{m}' (dark|empty|target)")),
        };
        let dur = num("duration_s")?;
        if dur <= 0.0 {
            return Err(format!("line {row}: duration_s must be positive"));
        }
        let (s1, s2, cc) = (
            count("single1_count")?,
            count("single2_count")?,
            count("coinc_count")?,
        );
        if cc > s1.min(s2) {
            return Err(format!(
                "line {row}: coinc_count {cc} exceeds a single count (check the counter)"
            ));
        }
        let temp = if at("temperature_c").is_empty() {
            f64::NAN
        } else {
            num("temperature_c")?
        };
        rows.push(vec![
            mode,
            num("threshold1_mv")?,
            num("threshold2_mv")?,
            num("window_half_ns")?,
            num("delay_ns")?,
            dur,
            s1,
            s2,
            cc,
            temp,
            s1 / dur,
            s2 / dur,
            cc / dur,
        ]);
    }
    if rows.is_empty() {
        return Err("the counter log has no measurement rows yet (nothing is invented)".into());
    }
    Ok(Table {
        name: name.to_string(),
        columns: columns.iter().map(|s| s.to_string()).collect(),
        units: units.iter().map(|s| s.to_string()).collect(),
        rows,
    })
}

// ------------------------------------------------------------------ ORTEC .chn

const MAX_SPECTRUM_CHANNELS: usize = 1_000_000;

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn looks_synthetic_text(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("synthetic")
        || t.contains("not a measurement")
        || t.contains("ölçüm değil")
        || t.contains("olcum degil")
}

/// Parses a binary ORTEC `.chn` (Maestro integer MCA) file into a [`Spectrum`]:
/// - 32-byte little-endian header (`i16` type `-1`, `u32` real/live ticks at 20 ms, `u16` channel count)
/// - `n_channels` × `u32 LE` counts
/// - Optional 512-byte Maestro `-102` trailer carrying `f32 LE` calibration `[offset, slope, quad]`.
pub fn parse_ortec_chn(bytes: &[u8], name: &str) -> Result<Spectrum, String> {
    if bytes.is_empty() {
        return Err("ORTEC .chn: empty file".into());
    }
    if bytes.len() < 32 {
        return Err(format!(
            "ORTEC .chn: file too short ({} bytes, need >= 32)",
            bytes.len()
        ));
    }
    let rec_type = i16::from_le_bytes([bytes[0], bytes[1]]);
    if rec_type != -1 {
        return Err(format!(
            "ORTEC .chn: header magic mismatch (expected -1, got {rec_type})"
        ));
    }
    let mca_num = i16::from_le_bytes([bytes[2], bytes[3]]);
    let seg_num = i16::from_le_bytes([bytes[4], bytes[5]]);
    let real_ticks = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let live_ticks = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let ch_offset = u16::from_le_bytes([bytes[28], bytes[29]]);
    let n_ch = u16::from_le_bytes([bytes[30], bytes[31]]) as usize;
    if n_ch == 0 {
        return Err("ORTEC .chn: channel count is 0".into());
    }
    let data_bytes = n_ch
        .checked_mul(4)
        .ok_or_else(|| "ORTEC .chn: channel byte length overflow".to_string())?;
    let data_end = 32usize
        .checked_add(data_bytes)
        .ok_or_else(|| "ORTEC .chn: file length overflow".to_string())?;
    if bytes.len() < data_end {
        return Err(format!(
            "ORTEC .chn: truncated file (need at least {data_end} bytes for {n_ch} channels, got {})",
            bytes.len()
        ));
    }
    let mut counts = Vec::with_capacity(n_ch);
    for i in 0..n_ch {
        let off = 32 + i * 4;
        let c = u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        counts.push(c as f64);
    }

    let mut calibration = Vec::new();
    let mut x_unit = "channel".to_string();
    if bytes.len() >= data_end + 512 {
        let trailer_magic = i16::from_le_bytes([bytes[data_end], bytes[data_end + 1]]);
        if trailer_magic == -102 {
            let a = f32::from_le_bytes([
                bytes[data_end + 4],
                bytes[data_end + 5],
                bytes[data_end + 6],
                bytes[data_end + 7],
            ]) as f64;
            let b = f32::from_le_bytes([
                bytes[data_end + 8],
                bytes[data_end + 9],
                bytes[data_end + 10],
                bytes[data_end + 11],
            ]) as f64;
            let c = f32::from_le_bytes([
                bytes[data_end + 12],
                bytes[data_end + 13],
                bytes[data_end + 14],
                bytes[data_end + 15],
            ]) as f64;
            if !a.is_finite() || !b.is_finite() || !c.is_finite() {
                return Err("ORTEC .chn: non-finite energy calibration in Maestro trailer".into());
            }
            if a != 0.0 || b != 0.0 || c != 0.0 {
                if b <= 0.0 {
                    return Err(format!(
                        "ORTEC .chn: energy calibration slope must be positive, got {b}"
                    ));
                }
                calibration = if c != 0.0 { vec![a, b, c] } else { vec![a, b] };
                x_unit = "keV".to_string();
            }
        }
    }

    let live_time_s = (live_ticks > 0).then_some(live_ticks as f64 * 0.02);
    let mut meta = BTreeMap::new();
    meta.insert("format".into(), "ortec_chn".into());
    meta.insert("mca_number".into(), mca_num.to_string());
    meta.insert("segment_number".into(), seg_num.to_string());
    if ch_offset > 0 {
        meta.insert("channel_offset".into(), ch_offset.to_string());
    }
    if real_ticks > 0 {
        meta.insert(
            "real_time_s".into(),
            format!("{:.3}", real_ticks as f64 * 0.02),
        );
    }

    let spec = Spectrum {
        name: name.to_string(),
        counts,
        calibration,
        x_unit,
        live_time_s,
        meta,
    };
    spec.validate()?;
    Ok(spec)
}

// ------------------------------------------------------------------ ANSI N42.42 spectrum

/// Extracts `(attrs, body)` for every XML element whose local tag name matches `local_tag`
/// (case-insensitive, ignoring optional namespace prefixes like `n42:Spectrum`).
fn xml_elements_local<'a>(
    xml: &'a str,
    local_tag: &str,
) -> Result<Vec<(&'a str, &'a str)>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let len = xml.len();
    while pos < len {
        let Some(rel_lt) = xml[pos..].find('<') else {
            break;
        };
        let start = pos + rel_lt;
        let tail = &xml[start..];
        if let Some(rest) = tail.strip_prefix("<!--") {
            let Some(end_c) = rest.find("-->") else {
                return Err("N42: unterminated XML comment".into());
            };
            pos = start + 4 + end_c + 3;
            continue;
        }
        if let Some(rest) = tail.strip_prefix("<?") {
            let Some(end_pi) = rest.find("?>") else {
                return Err("N42: unterminated XML processing instruction".into());
            };
            pos = start + 2 + end_pi + 2;
            continue;
        }
        if let Some(rest) = tail.strip_prefix("<!") {
            let Some(end_d) = rest.find('>') else {
                return Err("N42: unterminated XML declaration".into());
            };
            pos = start + 2 + end_d + 1;
            continue;
        }
        if let Some(rest) = tail.strip_prefix("</") {
            let Some(end_cl) = rest.find('>') else {
                return Err("N42: unterminated closing tag".into());
            };
            pos = start + 2 + end_cl + 1;
            continue;
        }
        let Some(rel_gt) = xml[start + 1..].find('>') else {
            return Err("N42: unterminated opening tag".into());
        };
        let tag_end = start + 1 + rel_gt;
        let tag_inner = &xml[start + 1..tag_end];
        let (tag_clean, self_closing) = match tag_inner.strip_suffix('/') {
            Some(s) => (s, true),
            None => (tag_inner, false),
        };
        let name_len = tag_clean
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(tag_clean.len());
        let full_name = &tag_clean[..name_len];
        if full_name.is_empty() {
            return Err("N42: empty XML tag name".into());
        }
        let attrs = &tag_clean[name_len..];
        let local = full_name.rsplit_once(':').map_or(full_name, |(_, l)| l);
        if local.eq_ignore_ascii_case(local_tag) {
            if self_closing {
                out.push((attrs, ""));
                pos = tag_end + 1;
            } else {
                let body_start = tag_end + 1;
                let close_pat = format!("</{full_name}>");
                let Some(rel_close) = xml[body_start..].find(&close_pat) else {
                    return Err(format!("N42: missing closing tag </{full_name}>"));
                };
                let body = &xml[body_start..body_start + rel_close];
                out.push((attrs, body));
                pos = body_start + rel_close + close_pat.len();
            }
        } else {
            pos = tag_end + 1;
        }
    }
    Ok(out)
}

/// Case-insensitive XML attribute lookup supporting single and double quotes.
fn xml_attr_ci<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let b = attrs.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let k_start = i;
        while i < b.len() && !matches!(b[i], b'=' | b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
            i += 1;
        }
        let key = &attrs[k_start..i];
        let local_key = key.rsplit_once(':').map_or(key, |(_, l)| l);
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let quote = b[i];
                i += 1;
                let v_start = i;
                while i < b.len() && b[i] != quote {
                    i += 1;
                }
                if i < b.len() {
                    let val = &attrs[v_start..i];
                    i += 1;
                    if local_key.eq_ignore_ascii_case(name) {
                        return Some(val);
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Parses an ISO-8601 duration (`PT300S`, `PT5M30.5S`, `PT1H2M3S`, `P1DT2S`) or plain numeric
/// seconds string into positive seconds.
fn parse_iso8601_duration_s(raw: &str) -> Result<f64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("N42: empty duration".into());
    }
    if let Ok(v) = s.parse::<f64>() {
        if v.is_finite() && v > 0.0 {
            return Ok(v);
        }
        return Err(format!(
            "N42: duration must be finite and positive, got '{s}'"
        ));
    }
    let up = s.to_ascii_uppercase();
    let Some(rest) = up.strip_prefix('P') else {
        return Err(format!("N42: invalid duration '{s}'"));
    };
    let (date_part, time_part) = rest.split_once('T').unwrap_or((rest, ""));
    let mut total_s = 0.0f64;
    let mut parsed_any = false;
    let mut num = String::new();
    for ch in date_part.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num.push(ch);
        } else {
            let v = num
                .parse::<f64>()
                .map_err(|_| format!("N42: invalid duration '{s}'"))?;
            num.clear();
            match ch {
                'D' => total_s += v * 86_400.0,
                _ => {
                    return Err(format!(
                        "N42: unsupported date unit '{ch}' in duration '{s}'"
                    ))
                }
            }
            parsed_any = true;
        }
    }
    if !num.is_empty() {
        return Err(format!("N42: invalid duration '{s}'"));
    }
    for ch in time_part.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num.push(ch);
        } else {
            let v = num
                .parse::<f64>()
                .map_err(|_| format!("N42: invalid duration '{s}'"))?;
            num.clear();
            match ch {
                'H' => total_s += v * 3_600.0,
                'M' => total_s += v * 60.0,
                'S' => total_s += v,
                _ => {
                    return Err(format!(
                        "N42: unsupported time unit '{ch}' in duration '{s}'"
                    ))
                }
            }
            parsed_any = true;
        }
    }
    if !num.is_empty() || !parsed_any || !total_s.is_finite() || total_s <= 0.0 {
        return Err(format!("N42: invalid duration '{s}'"));
    }
    Ok(total_s)
}

fn parse_n42_float_list(raw: &str, what: &str) -> Result<Vec<f64>, String> {
    let mut out = Vec::new();
    for tok in raw.split_whitespace() {
        let v = tok
            .parse::<f64>()
            .map_err(|_| format!("N42: invalid number '{tok}' in {what}"))?;
        if !v.is_finite() {
            return Err(format!("N42: non-finite number '{tok}' in {what}"));
        }
        out.push(v);
    }
    Ok(out)
}

fn parse_n42_channel_data(attrs: &str, body: &str) -> Result<Vec<f64>, String> {
    let comp = xml_attr_ci(attrs, "compressionCode")
        .unwrap_or("None")
        .trim();
    let counted_zeroes = if comp.is_empty() || comp.eq_ignore_ascii_case("None") {
        false
    } else if comp.eq_ignore_ascii_case("CountedZeroes") {
        true
    } else {
        return Err(format!("N42: unsupported compressionCode '{comp}'"));
    };

    let mut counts = Vec::new();
    let mut it = body.split_whitespace();
    while let Some(tok) = it.next() {
        let v = tok
            .parse::<f64>()
            .map_err(|_| format!("N42: invalid channel count '{tok}'"))?;
        if !v.is_finite() {
            return Err(format!("N42: non-finite channel count '{tok}'"));
        }
        if v < 0.0 {
            return Err(format!("N42: negative channel count ({v})"));
        }
        if counted_zeroes && v == 0.0 {
            let run_tok = it.next().ok_or_else(|| {
                "N42: truncated CountedZeroes run at end of ChannelData".to_string()
            })?;
            let run_f = run_tok
                .parse::<f64>()
                .map_err(|_| format!("N42: invalid CountedZeroes length '{run_tok}'"))?;
            if !run_f.is_finite()
                || run_f < 1.0
                || run_f.fract() != 0.0
                || run_f > MAX_SPECTRUM_CHANNELS as f64
            {
                return Err(format!("N42: invalid CountedZeroes length '{run_tok}'"));
            }
            let run_len = run_f as usize;
            if counts.len().saturating_add(run_len) > MAX_SPECTRUM_CHANNELS {
                return Err(format!(
                    "N42: decompressed channel count exceeds {MAX_SPECTRUM_CHANNELS}"
                ));
            }
            counts.resize(counts.len() + run_len, 0.0);
        } else {
            if counts.len() >= MAX_SPECTRUM_CHANNELS {
                return Err(format!(
                    "N42: channel count exceeds {MAX_SPECTRUM_CHANNELS}"
                ));
            }
            counts.push(v);
        }
    }
    if counts.is_empty() {
        return Err("N42: <ChannelData> is empty".into());
    }
    Ok(counts)
}

#[derive(Debug, Clone, Default)]
struct N42CalEntry {
    coeffs: Vec<f64>,
    boundaries: Option<Vec<f64>>,
}

fn extract_n42_calibrations(
    xml: &str,
) -> Result<(BTreeMap<String, N42CalEntry>, Option<N42CalEntry>), String> {
    let mut by_id = BTreeMap::new();
    let mut first = None;
    for tag in ["EnergyCalibration", "Calibration"] {
        for (attrs, body) in xml_elements_local(xml, tag)? {
            if tag == "Calibration" {
                if let Some(t) = xml_attr_ci(attrs, "type") {
                    if !t.eq_ignore_ascii_case("Energy") {
                        continue;
                    }
                }
            }
            let mut coeffs = Vec::new();
            for ctag in ["CoefficientValues", "Coefficients"] {
                if let Some((_, cbody)) = xml_elements_local(body, ctag)?.first() {
                    coeffs = parse_n42_float_list(cbody, ctag)?;
                    break;
                }
            }
            let mut boundaries = None;
            if let Some((_, bbody)) = xml_elements_local(body, "ChannelBoundaries")?.first() {
                let b = parse_n42_float_list(bbody, "ChannelBoundaries")?;
                if !b.is_empty() {
                    boundaries = Some(b);
                }
            }
            if coeffs.is_empty() && boundaries.is_none() {
                continue;
            }
            let entry = N42CalEntry { coeffs, boundaries };
            if first.is_none() {
                first = Some(entry.clone());
            }
            if let Some(id) = xml_attr_ci(attrs, "id") {
                by_id.insert(id.to_string(), entry);
            }
        }
    }
    Ok((by_id, first))
}

/// Parses ANSI N42.42 (2006 / 2012) XML spectra into [`MeasuredDataset`] records.
/// Supports `<Spectrum>` + `<ChannelData>` (including `compressionCode="CountedZeroes"`),
/// `<EnergyCalibration>` (`<CoefficientValues>` or `<ChannelBoundaries>`), and `<LiveTimeDuration>`/`<LiveTime>`.
pub fn parse_n42_spectra(text: &str, name: &str) -> Result<Vec<MeasuredDataset>, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("N42: empty file".into());
    }
    if !trimmed.contains('<') || !trimmed.contains('>') {
        return Err("N42: input is not valid XML".into());
    }
    let (cal_by_id, default_cal) = extract_n42_calibrations(trimmed)?;
    let spec_elems = xml_elements_local(trimmed, "Spectrum")?;
    let sha256 = sha256_hex_bytes(text.as_bytes());
    let synthetic = looks_synthetic_text(trimmed);

    // Fallback: if no <Spectrum> wrapper exists, try bare <ChannelData>.
    let entries: Vec<(&str, &str)> = if !spec_elems.is_empty() {
        spec_elems
    } else {
        let ch = xml_elements_local(trimmed, "ChannelData")?;
        if ch.is_empty() {
            if trimmed.contains("<N42_42_Spectra") {
                return Err(
                    "N42: document contains isotope identification summary only (no <ChannelData> spectrum)"
                        .into(),
                );
            }
            return Err("N42: no <Spectrum> or <ChannelData> element found".into());
        }
        // Synthesize a single block from the whole document.
        vec![("", trimmed)]
    };

    let mut out = Vec::with_capacity(entries.len());
    for (idx, (s_attrs, s_body)) in entries.iter().enumerate() {
        let ch_elems = xml_elements_local(s_body, "ChannelData")?;
        let Some((ch_attrs, ch_body)) = ch_elems.first() else {
            return Err(format!("N42: <Spectrum> #{idx} has no <ChannelData>"));
        };
        let counts = parse_n42_channel_data(ch_attrs, ch_body)?;

        let mut live_time_s = None;
        for lt_tag in ["LiveTimeDuration", "LiveTime"] {
            if let Some((_, lt_body)) = xml_elements_local(s_body, lt_tag)?.first() {
                if !lt_body.trim().is_empty() {
                    live_time_s = Some(parse_iso8601_duration_s(lt_body)?);
                    break;
                }
            }
        }
        let mut meta = BTreeMap::new();
        meta.insert("format".into(), "n42".into());
        for rt_tag in ["RealTimeDuration", "RealTime"] {
            if let Some((_, rt_body)) = xml_elements_local(s_body, rt_tag)?.first() {
                if !rt_body.trim().is_empty() {
                    if let Ok(rt) = parse_iso8601_duration_s(rt_body) {
                        meta.insert("real_time_s".into(), format!("{rt:.3}"));
                    }
                    break;
                }
            }
        }
        if let Some(id) = xml_attr_ci(s_attrs, "id") {
            meta.insert("spectrum_id".into(), id.to_string());
        }

        // Resolve calibration: inline inside <Spectrum>, referenced by ID, or document default.
        let (_, inline_cal) = extract_n42_calibrations(s_body)?;
        let cal_ref = xml_attr_ci(s_attrs, "energyCalibrationReference")
            .or_else(|| xml_attr_ci(s_attrs, "calibrationID"))
            .or_else(|| xml_attr_ci(s_attrs, "CalibrationID"));
        let cal = inline_cal
            .or_else(|| cal_ref.and_then(|id| cal_by_id.get(id).cloned()))
            .or_else(|| {
                if cal_by_id.len() <= 1 {
                    default_cal.clone()
                } else {
                    None
                }
            });

        let mut calibration = Vec::new();
        let mut x_unit = "channel".to_string();
        let mut x_centers = None;
        let mut bin_edges = None;
        if let Some(c) = cal {
            if let Some(edges) = c.boundaries {
                validate_bin_edges(&edges, counts.len())
                    .map_err(|e| format!("N42: ChannelBoundaries: {e}"))?;
                let centers: Vec<f64> = edges.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect();
                x_centers = Some(centers);
                bin_edges = Some(edges);
                x_unit = "keV".to_string();
            } else if c.coeffs.len() >= 2 {
                calibration = c.coeffs;
                x_unit = "keV".to_string();
            }
        }

        let spec_name = if entries.len() > 1 {
            format!("{name}[{idx}]")
        } else {
            name.to_string()
        };
        let spec = Spectrum {
            name: spec_name,
            counts,
            calibration,
            x_unit,
            live_time_s,
            meta,
        };
        let ds = MeasuredDataset {
            measurement: Measurement::Spectrum(spec),
            format: "n42".into(),
            file_name: name.to_string(),
            sha256: sha256.clone(),
            synthetic,
            user_uncertainty: None,
            x_centers,
            bin_edges,
        };
        ds.validate()?;
        out.push(ds);
    }
    Ok(out)
}

/// Parses the first spectrum from an ANSI N42.42 XML string into [`MeasuredDataset`].
pub fn parse_n42_spectrum(text: &str, name: &str) -> Result<MeasuredDataset, String> {
    parse_n42_spectra(text, name)?
        .into_iter()
        .next()
        .ok_or_else(|| "N42: no spectrum found".into())
}

// ------------------------------------------------------------------ Strict CSV spectrum & waveform

fn is_nonfinite_token(s: &str) -> bool {
    matches!(
        s.trim().trim_matches('"').to_ascii_lowercase().as_str(),
        "nan" | "+nan" | "-nan" | "inf" | "+inf" | "-inf" | "infinity" | "+infinity" | "-infinity"
    )
}

fn parse_strict_f64(cell: &str, allow_comma_decimal: bool, ctx: &str) -> Result<f64, String> {
    let t = cell.trim().trim_matches('"');
    if t.is_empty() {
        return Err(format!("{ctx}: empty numeric cell"));
    }
    let parsed = t.parse::<f64>().or_else(|e| {
        if allow_comma_decimal {
            t.replace(',', ".").parse::<f64>()
        } else {
            Err(e)
        }
    });
    let v = parsed.map_err(|_| format!("{ctx}: '{t}' is not a valid number"))?;
    if !v.is_finite() {
        return Err(format!("{ctx}: non-finite number '{t}'"));
    }
    Ok(v)
}

struct StrictCsvGrid {
    columns: Vec<String>,
    units: Vec<String>,
    rows: Vec<Vec<f64>>,
    has_header: bool,
}

fn parse_strict_csv_grid(text: &str, label: &str) -> Result<StrictCsvGrid, String> {
    let clean = text.trim_start_matches('\u{feff}');
    let mut lines: Vec<(usize, &str)> = Vec::new();
    for (idx, raw) in clean.lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('%') || l.starts_with("//") {
            continue;
        }
        lines.push((idx + 1, l));
    }
    let Some(&(first_line_no, head)) = lines.first() else {
        return Err(format!("{label}: empty file"));
    };
    let sep = [';', '\t', ',']
        .into_iter()
        .max_by_key(|c| head.matches(*c).count())
        .filter(|c| head.contains(*c));
    let allow_comma_decimal = sep != Some(',');
    fn split_csv_line(l: &str, sep: Option<char>) -> Vec<&str> {
        match sep {
            Some(c) => l.split(c).collect(),
            None => l.split_whitespace().collect(),
        }
    }
    let first_cells = split_csv_line(head, sep);
    if first_cells.is_empty() {
        return Err(format!("{label}: empty header/first row"));
    }
    // Never treat an explicit NaN/Inf token as a column header.
    if first_cells.iter().any(|c| is_nonfinite_token(c)) {
        return Err(format!(
            "{label}: row {first_line_no} contains non-finite numeric literal"
        ));
    }
    let first_all_numeric = first_cells
        .iter()
        .all(|c| parse_strict_f64(c, allow_comma_decimal, label).is_ok());
    let has_header = !first_all_numeric;
    let (columns, units): (Vec<String>, Vec<String>) = if has_header {
        first_cells.iter().map(|h| split_unit(h)).unzip()
    } else {
        (1..=first_cells.len())
            .map(|i| (format!("c{i}"), String::new()))
            .unzip()
    };
    let mut rows = Vec::new();
    for &(line_no, line) in lines.iter().skip(usize::from(has_header)) {
        let cells = split_csv_line(line, sep);
        if cells.len() != columns.len() {
            return Err(format!(
                "{label}: row {line_no} has {} columns, expected {}",
                cells.len(),
                columns.len()
            ));
        }
        let mut row = Vec::with_capacity(cells.len());
        for (ci, cell) in cells.iter().enumerate() {
            let ctx = format!("{label}: row {line_no} col {}", ci + 1);
            row.push(parse_strict_f64(cell, allow_comma_decimal, &ctx)?);
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(format!("{label}: no numeric data rows"));
    }
    Ok(StrictCsvGrid {
        columns,
        units,
        rows,
        has_header,
    })
}

fn is_uncertainty_col(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "sigma"
            | "err"
            | "error"
            | "unc"
            | "uncertainty"
            | "counts_err"
            | "yerr"
            | "y_err"
            | "dy"
            | "std"
            | "sd"
            | "sigma_counts"
            | "sigma_y"
            | "sigma_mv"
            | "sigma_v"
            | "dcounts"
    ) || low.starts_with("sigma_")
        || low.ends_with("_err")
        || low.ends_with("_sigma")
        || low.ends_with("_unc")
}

fn is_counts_col(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    matches!(low.as_str(), "counts" | "count" | "n" | "cnt" | "y")
}

/// Columns that hold a rate (cps) or normalized intensity rather than raw counts. Treating them
/// as counts would corrupt Poisson sqrt(N) uncertainties and chi² weights, so they are rejected.
fn is_rate_like_col(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "rate" | "intensity" | "cps" | "count_rate" | "counts_per_s" | "counts_per_second"
    )
}

fn is_time_col(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "t" | "time"
            | "t_ns"
            | "t_us"
            | "t_ms"
            | "t_s"
            | "t_ps"
            | "time_ns"
            | "time_us"
            | "time_ms"
            | "time_s"
            | "time_ps"
    )
}

fn time_scale_to_ns(col_name: &str, unit: &str) -> Result<f64, String> {
    let u = unit.trim();
    if !u.is_empty() {
        return match u {
            "s" | "sec" | "S" => Ok(1e9),
            "ms" => Ok(1e6),
            "us" | "µs" | "μs" => Ok(1e3),
            "ns" => Ok(1.0),
            "ps" => Ok(1e-3),
            other => Err(format!("CSV waveform: unknown time unit '{other}'")),
        };
    }
    let low = col_name.trim().to_ascii_lowercase();
    if low.ends_with("_ps") {
        Ok(1e-3)
    } else if low.ends_with("_ns") {
        Ok(1.0)
    } else if low.ends_with("_us") {
        Ok(1e3)
    } else if low.ends_with("_ms") {
        Ok(1e6)
    } else if low.ends_with("_s") {
        Ok(1e9)
    } else {
        Err(format!(
            "CSV waveform: time unit of column '{}' is ambiguous (oscilloscopes often write seconds); \
             give a unit, e.g. 'time [s]' / 'time [ns]' or a suffix like time_ns",
            col_name.trim()
        ))
    }
}

fn infer_axis_unit(col_name: &str, unit: &str) -> String {
    if !unit.trim().is_empty() {
        return unit.trim().to_string();
    }
    let low = col_name.trim().to_ascii_lowercase();
    if low.ends_with("_kev") || low.contains("kev") {
        "keV".into()
    } else if low.ends_with("_mev") || low.contains("mev") {
        "MeV".into()
    } else if low.ends_with("_mv") {
        "mV".into()
    } else if low.ends_with("_v") {
        "V".into()
    } else if low.ends_with("_ma") {
        "mA".into()
    } else if low.ends_with("_ua") {
        "uA".into()
    } else {
        col_name.trim().to_string()
    }
}

/// Strictly parses a CSV spectrum into a [`MeasuredDataset`].
/// Supports:
/// - 1 column: `counts`
/// - 2 columns: `x, counts` (uniform or non-uniform bin spacing)
/// - 3+ columns: `x, counts, sigma/err` (optional per-bin 1σ user uncertainty)
///
/// Rejects empty files, NaN/Inf, negative counts, negative uncertainties, and non-increasing x axes.
pub fn parse_csv_spectrum(text: &str, name: &str) -> Result<MeasuredDataset, String> {
    let grid = parse_strict_csv_grid(text, "CSV spectrum")?;
    let ncol = grid.columns.len();
    if grid.has_header {
        if let Some(c) = grid.columns.iter().find(|c| is_rate_like_col(c)) {
            return Err(format!(
                "CSV spectrum: column '{c}' is a rate/intensity, not raw counts; Poisson uncertainties \
                 and chi² need raw counts. Provide a 'counts' column (and live time) instead"
            ));
        }
    }

    let (x_idx, c_idx, u_idx): (Option<usize>, usize, Option<usize>) = if ncol == 1 {
        (None, 0, None)
    } else if ncol == 2 {
        if grid.has_header && is_counts_col(&grid.columns[0]) && !is_counts_col(&grid.columns[1]) {
            (Some(1), 0, None)
        } else {
            (Some(0), 1, None)
        }
    } else {
        let u_col = if grid.has_header {
            grid.columns.iter().position(|c| is_uncertainty_col(c))
        } else {
            Some(2)
        };
        let c_col = if grid.has_header {
            grid.columns
                .iter()
                .enumerate()
                .find(|&(i, c)| Some(i) != u_col && is_counts_col(c))
                .map(|(i, _)| i)
                .unwrap_or_else(|| if u_col == Some(1) { 2 } else { 1 })
        } else {
            1
        };
        let x_col = (0..ncol)
            .find(|&i| i != c_col && Some(i) != u_col)
            .unwrap_or(0);
        (Some(x_col), c_col, u_col)
    };

    let counts: Vec<f64> = grid.rows.iter().map(|r| r[c_idx]).collect();
    for (i, &c) in counts.iter().enumerate() {
        if !c.is_finite() {
            return Err(format!("CSV spectrum: count at bin {i} is not finite"));
        }
        if c < 0.0 {
            return Err(format!("CSV spectrum: negative count ({c}) at bin {i}"));
        }
    }

    let user_uncertainty = match u_idx {
        Some(ui) => {
            let u: Vec<f64> = grid.rows.iter().map(|r| r[ui]).collect();
            for (i, &v) in u.iter().enumerate() {
                if !v.is_finite() || v < 0.0 {
                    return Err(format!(
                        "CSV spectrum: uncertainty at bin {i} must be finite and non-negative ({v})"
                    ));
                }
            }
            Some(u)
        }
        None => None,
    };

    let mut calibration = Vec::new();
    let mut x_unit = "channel".to_string();
    let mut x_centers = None;
    let mut bin_edges = None;

    if let Some(xi) = x_idx {
        let xs: Vec<f64> = grid.rows.iter().map(|r| r[xi]).collect();
        for i in 1..xs.len() {
            if xs[i] <= xs[i - 1] {
                return Err(format!(
                    "CSV spectrum: x column is not strictly increasing at row {} ({} <= {})",
                    i + 1,
                    xs[i],
                    xs[i - 1]
                ));
            }
        }
        let n = xs.len();
        let is_channel_col = grid.units[xi].is_empty()
            && matches!(
                grid.columns[xi].trim().to_ascii_lowercase().as_str(),
                "channel" | "ch" | "bin"
            );
        if n >= 2 {
            let dx = (xs[n - 1] - xs[0]) / (n - 1) as f64;
            let uniform = xs
                .iter()
                .enumerate()
                .all(|(i, &v)| (v - (xs[0] + dx * i as f64)).abs() <= 1e-3 * dx.abs().max(1e-12));
            if uniform {
                if is_channel_col && xs[0].abs() < 1e-9 && (dx - 1.0).abs() < 1e-9 {
                    // Canonical 0-based channel axis.
                } else {
                    calibration = vec![xs[0], dx];
                    x_unit = if is_channel_col {
                        "channel".into()
                    } else {
                        infer_axis_unit(&grid.columns[xi], &grid.units[xi])
                    };
                }
            } else {
                // Non-uniform bin spacing: preserve exact centers and derived edges.
                bin_edges = Some(edges_from_centers(&xs)?);
                x_centers = Some(xs);
                x_unit = if is_channel_col {
                    "channel".into()
                } else {
                    infer_axis_unit(&grid.columns[xi], &grid.units[xi])
                };
            }
        } else {
            // Single-bin spectrum
            calibration = vec![xs[0], 1.0];
            x_unit = if is_channel_col {
                "channel".into()
            } else {
                infer_axis_unit(&grid.columns[xi], &grid.units[xi])
            };
        }
    }

    let mut meta = BTreeMap::new();
    meta.insert("format".into(), "csv_spectrum".into());
    let ds = MeasuredDataset {
        measurement: Measurement::Spectrum(Spectrum {
            name: name.to_string(),
            counts,
            calibration,
            x_unit,
            live_time_s: None,
            meta,
        }),
        format: "csv_spectrum".into(),
        file_name: name.to_string(),
        sha256: sha256_hex_bytes(text.as_bytes()),
        synthetic: looks_synthetic_text(text),
        user_uncertainty,
        x_centers,
        bin_edges,
    };
    ds.validate()?;
    Ok(ds)
}

/// Strictly parses a CSV waveform (`t, value[, sigma]`) into a [`MeasuredDataset`].
/// Converts time units (`s`, `ms`, `us`, `ns`, `ps`) to `ns`. Rejects empty files, `< 2`
/// samples, NaN/Inf, non-increasing time, and negative uncertainties.
pub fn parse_csv_waveform(text: &str, name: &str) -> Result<MeasuredDataset, String> {
    let grid = parse_strict_csv_grid(text, "CSV waveform")?;
    let ncol = grid.columns.len();
    if ncol < 2 {
        return Err("CSV waveform: requires at least 2 columns (time, value)".into());
    }
    if grid.rows.len() < 2 {
        return Err("CSV waveform: requires at least 2 samples".into());
    }

    let t_idx = if grid.has_header {
        grid.columns
            .iter()
            .position(|c| is_time_col(c))
            .ok_or_else(|| {
                "CSV waveform: no time column found (expected t/time with a unit, e.g. 'time [s]')"
                    .to_string()
            })?
    } else {
        return Err(
            "CSV waveform: headerless files have no time unit; add a header such as 'time [ns]'"
                .into(),
        );
    };
    let u_idx = if grid.has_header {
        grid.columns
            .iter()
            .enumerate()
            .find(|&(i, c)| i != t_idx && is_uncertainty_col(c))
            .map(|(i, _)| i)
    } else if ncol == 3 {
        Some(2)
    } else {
        None
    };
    let v_idx = (0..ncol)
        .find(|&i| i != t_idx && Some(i) != u_idx)
        .ok_or_else(|| "CSV waveform: no value column found".to_string())?;

    let scale = time_scale_to_ns(&grid.columns[t_idx], &grid.units[t_idx])?;
    let t_ns: Vec<f64> = grid.rows.iter().map(|r| r[t_idx] * scale).collect();
    let values: Vec<f64> = grid.rows.iter().map(|r| r[v_idx]).collect();
    let user_uncertainty = match u_idx {
        Some(ui) => {
            let u: Vec<f64> = grid.rows.iter().map(|r| r[ui]).collect();
            for (i, &v) in u.iter().enumerate() {
                if !v.is_finite() || v < 0.0 {
                    return Err(format!(
                        "CSV waveform: uncertainty at sample {i} must be finite and non-negative ({v})"
                    ));
                }
            }
            Some(u)
        }
        None => None,
    };

    let unit = infer_axis_unit(&grid.columns[v_idx], &grid.units[v_idx]);
    let wf = Waveform {
        name: name.to_string(),
        t_ns,
        values,
        unit,
    };
    wf.validate()?;
    Ok(MeasuredDataset {
        measurement: Measurement::Waveform(wf),
        format: "csv_waveform".into(),
        file_name: name.to_string(),
        sha256: sha256_hex_bytes(text.as_bytes()),
        synthetic: looks_synthetic_text(text),
        user_uncertainty,
        x_centers: None,
        bin_edges: None,
    })
}

fn looks_like_waveform_csv(text: &str) -> bool {
    let clean = text.trim_start_matches('\u{feff}');
    let Some(head) = clean.lines().find(|l| {
        let t = l.trim();
        !t.is_empty() && !t.starts_with('#') && !t.starts_with('%') && !t.starts_with("//")
    }) else {
        return false;
    };
    let low = head.to_ascii_lowercase();
    let has_counts = low.contains("count")
        || low.contains("energy")
        || low.contains("kev")
        || low.contains("channel");
    if has_counts {
        return false;
    }
    low.contains("t_ns")
        || low.contains("t_us")
        || low.contains("t_ms")
        || low.contains("t_s")
        || low.contains("time")
        || low.contains("ch1_")
        || low.contains("volt")
        || low.contains("waveform")
        || low.starts_with("t ")
        || low.starts_with("t[")
        || low.starts_with("t(")
        || low.starts_with("t,")
        || low.starts_with("t;")
        || low.starts_with("t\t")
}

/// Unified measurement reader: reads CSV spectrum, ORTEC `.chn`, ANSI N42.42 (`.n42`/`.xml`),
/// Amptek `.mca`, NPES `.json`, or CSV waveform into a single [`MeasuredDataset`] structure.
/// `kind_hint` may be `Some("spectrum")` or `Some("waveform")` to disambiguate `.csv` files.
pub fn import_measurement_bytes(
    bytes: &[u8],
    file_name: &str,
    kind_hint: Option<&str>,
) -> Result<MeasuredDataset, String> {
    if bytes.is_empty() {
        return Err(format!("'{file_name}': empty file"));
    }
    let base = Path::new(file_name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "file name missing".to_string())?;
    let stem = Path::new(&base)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| base.clone());
    let ext = Path::new(&base)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let sha256 = sha256_hex_bytes(bytes);

    match ext.as_str() {
        "chn" => {
            let spec = parse_ortec_chn(bytes, &stem)?;
            Ok(MeasuredDataset {
                measurement: Measurement::Spectrum(spec),
                format: "ortec_chn".into(),
                file_name: base,
                sha256,
                synthetic: false,
                user_uncertainty: None,
                x_centers: None,
                bin_edges: None,
            })
        }
        "n42" | "xml" => {
            let text = std::str::from_utf8(bytes)
                .map_err(|e| format!("N42: invalid UTF-8 in '{base}': {e}"))?;
            let mut ds = parse_n42_spectrum(text, &stem)?;
            ds.file_name = base;
            ds.sha256 = sha256;
            Ok(ds)
        }
        "mca" => {
            let text = std::str::from_utf8(bytes)
                .map_err(|e| format!("MCA: invalid UTF-8 in '{base}': {e}"))?;
            let spec = crate::userdata::parse_mca(text, &stem)?;
            spec.validate()?;
            Ok(MeasuredDataset {
                measurement: Measurement::Spectrum(spec),
                format: "amptek_mca".into(),
                file_name: base,
                sha256,
                synthetic: looks_synthetic_text(text),
                user_uncertainty: None,
                x_centers: None,
                bin_edges: None,
            })
        }
        "json" => {
            let text = std::str::from_utf8(bytes)
                .map_err(|e| format!("NPES: invalid UTF-8 in '{base}': {e}"))?;
            let spec = npes_json(text, &stem)?
                .into_iter()
                .find_map(|m| match m {
                    Measurement::Spectrum(s) => Some(s),
                    _ => None,
                })
                .ok_or_else(|| "NPES: no energy spectrum found".to_string())?;
            spec.validate()?;
            Ok(MeasuredDataset {
                measurement: Measurement::Spectrum(spec),
                format: "npes_json".into(),
                file_name: base,
                sha256,
                synthetic: looks_synthetic_text(text),
                user_uncertainty: None,
                x_centers: None,
                bin_edges: None,
            })
        }
        "csv" | "tsv" | "txt" | "dat" | "" => {
            let text = std::str::from_utf8(bytes)
                .map_err(|e| format!("CSV: invalid UTF-8 in '{base}': {e}"))?;
            let trimmed = text.trim_start_matches('\u{feff}').trim();
            if trimmed.is_empty() {
                return Err(format!("'{base}': empty file"));
            }
            // Content-based fallback when extension is empty or generic `.txt`:
            if trimmed.starts_with('<') && (trimmed.contains("ChannelData") || trimmed.contains("RadInstrumentData") || trimmed.contains("N42InstrumentData")) {
                let mut ds = parse_n42_spectrum(text, &stem)?;
                ds.file_name = base;
                ds.sha256 = sha256;
                return Ok(ds);
            }
            if trimmed.contains("<<PMCA SPECTRUM>>") {
                let spec = crate::userdata::parse_mca(text, &stem)?;
                spec.validate()?;
                return Ok(MeasuredDataset {
                    measurement: Measurement::Spectrum(spec),
                    format: "amptek_mca".into(),
                    file_name: base,
                    sha256,
                    synthetic: looks_synthetic_text(text),
                    user_uncertainty: None,
                    x_centers: None,
                    bin_edges: None,
                });
            }
            let as_waveform = match kind_hint.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
                Some("waveform") | Some("scope") => true,
                Some("spectrum") => false,
                _ => looks_like_waveform_csv(text),
            };
            let mut ds = if as_waveform {
                parse_csv_waveform(text, &stem)?
            } else {
                parse_csv_spectrum(text, &stem)?
            };
            ds.file_name = base;
            ds.sha256 = sha256;
            Ok(ds)
        }
        other => Err(format!(
            "unsupported measurement file type '.{other}' (supported: .csv/.tsv/.txt/.dat, .chn, .n42/.xml, .mca, .json)"
        )),
    }
}

/// Convenience wrapper around [`import_measurement_bytes`] for UTF-8 text inputs.
pub fn import_measurement_text(
    text: &str,
    file_name: &str,
    kind_hint: Option<&str>,
) -> Result<MeasuredDataset, String> {
    import_measurement_bytes(text.as_bytes(), file_name, kind_hint)
}

/// Imports a file by extension: .json (NPES), .chn (ORTEC), .n42/.xml (ANSI N42.42),
/// .mca (Amptek), .csv/.tsv/.txt/.dat, .xlsx. HDF5 needs [`hdf5_tables`].
pub fn import_file(path: &Path) -> Result<Vec<Measurement>, String> {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let read_text =
        || std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()));
    match ext.as_str() {
        "json" => npes_json(&read_text()?, &name),
        "chn" => {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(vec![Measurement::Spectrum(parse_ortec_chn(&bytes, &name)?)])
        }
        "n42" | "xml" => {
            let dss = parse_n42_spectra(&read_text()?, &name)?;
            Ok(dss.into_iter().map(|d| d.measurement).collect())
        }
        "mca" => Ok(vec![Measurement::Spectrum(crate::userdata::parse_mca(
            &read_text()?,
            &name,
        )?)]),
        "csv" | "tsv" | "txt" | "dat" => {
            let text = read_text()?;
            if text
                .trim_start_matches('\u{feff}')
                .starts_with(COUNTER_HEADER_START)
            {
                return Ok(vec![Measurement::Table(counter_runs_csv(&text, &name)?)]);
            }
            Ok(vec![Measurement::Table(csv_table(&text, &name)?)])
        }
        "xlsx" => {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(vec![Measurement::Table(xlsx_table(&bytes, None, &name)?)])
        }
        "h5" | "hdf5" => {
            Err("HDF5 needs the WSL analysis environment: use import::hdf5_tables".into())
        }
        other => Err(format!("no importer for '.{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data/npes")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn counter_log_is_validated_and_never_filled_in() {
        let head = COUNTER_HEADER.join(",");
        assert!(counter_runs_csv(&head, "m")
            .unwrap_err()
            .contains("no measurement rows"));
        let ok = format!(
            "{head}\nD1,2026-11-03T18:00:00+03:00,dark,none,nominal,20,20,10,0,300,600,900,3,21.5,first, run\n"
        );
        let t = counter_runs_csv(&ok, "m").unwrap();
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.column("rate1_hz").unwrap(), vec![2.0]);
        assert_eq!(t.column("coinc_rate_hz").unwrap(), vec![0.01]);
        assert_eq!(t.column("mode_code").unwrap(), vec![0.0]);
        for bad in [
            ok.replace(",600,900,3,", ",600,900,700,"),
            ok.replace(",300,600,", ",0,600,"),
            ok.replace(",600,900,", ",60.5,900,"),
            ok.replace(",dark,", ",bright,"),
        ] {
            assert!(counter_runs_csv(&bad, "m").is_err(), "{bad}");
        }
        assert!(counter_runs_csv("a,b\n1,2", "m").is_err());
    }

    #[test]
    fn npes_examples_from_the_specification() {
        let m = npes_json(&fixture("minimal.json"), "minimal").unwrap();
        assert_eq!(m.len(), 1);
        let Measurement::Spectrum(s) = &m[0] else {
            panic!()
        };
        assert_eq!(s.counts.len(), 256);
        assert_eq!(s.x_unit, "channel");
        assert_eq!(s.counts[2], 659.0);
        assert_eq!(*s.counts.last().unwrap(), 1357.0);

        let m = npes_json(&fixture("example1.json"), "ex").unwrap();
        assert_eq!(m.len(), 2, "spectrum + background");
        let Measurement::Spectrum(s) = &m[0] else {
            panic!()
        };
        assert_eq!(s.meta["deviceData.deviceName"], "RadiaCode-101");
        assert_eq!(s.meta["validPulseCount"], "60800");
        assert_eq!(s.live_time_s, Some(86843.0));
        assert_eq!(m[1].name(), "ex background");
    }

    #[test]
    fn npes_calibration_and_errors() {
        let ok = r#"{"schemaVersion":"NPESv2","data":[{"resultData":{"energySpectrum":{
            "numberOfChannels":3,"spectrum":[1,2,3],
            "energyCalibration":{"polynomialOrder":1,"coefficients":[10.0,2.5]}}}}]}"#;
        let Measurement::Spectrum(s) = &npes_json(ok, "c").unwrap()[0] else {
            panic!()
        };
        assert_eq!((s.x_unit.as_str(), s.x(2)), ("keV", 15.0));
        for (bad, why) in [
            (ok.replace("NPESv2", "NPESv1"), "unsupported"),
            (
                ok.replace("\"numberOfChannels\":3", "\"numberOfChannels\":4"),
                "numberOfChannels",
            ),
            (
                ok.replace("\"polynomialOrder\":1", "\"polynomialOrder\":2"),
                "polynomialOrder",
            ),
            (ok.replace("[1,2,3]", "[1,2.5,3]"), "non-integer"),
            (
                r#"{"schemaVersion":"NPESv2","data":[]}"#.to_string(),
                "non-empty",
            ),
        ] {
            let e = npes_json(&bad, "b").unwrap_err();
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn csv_with_units_and_separators() {
        let t = csv_table("\u{feff}T [°C];DCR (kHz)\n-20;12,5\n20;400\n", "dcr").unwrap();
        assert_eq!(t.columns, ["T", "DCR"]);
        assert_eq!(t.units, ["°C", "kHz"]);
        assert_eq!(t.column("DCR").unwrap(), [12.5, 400.0]);
        let w = table_to_waveform(
            &csv_table("t [us],v [mV]\n0,1\n0.5,2\n", "w").unwrap(),
            "t",
            "v",
        )
        .unwrap();
        assert_eq!(w.t_ns, [0.0, 500.0]);
        assert!(csv_table("a,b\n1\n", "x").unwrap_err().contains("row 2"));
        let ws = csv_table("0.0 7.3e-01 1\n1.0 6.3e-01 2\n", "wheel").unwrap();
        assert_eq!(ws.columns, ["c1", "c2", "c3"]);
        assert_eq!(ws.rows[1], [1.0, 0.63, 2.0]);
    }

    fn make_xlsx() -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            let files = [
                (
                    "xl/workbook.xml",
                    r#"<workbook><sheets><sheet name="Info" sheetId="1" r:id="rId1"/><sheet name="DCR" sheetId="2" r:id="rId2"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#,
                ),
                (
                    "xl/sharedStrings.xml",
                    r#"<sst><si><t>Temperature [&#176;C]</t></si><si><r><t>DCR </t></r><r><t>[kcps]</t></r></si><si><t>note &amp; more</t></si></sst>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>2</v></c></row></sheetData></worksheet>"#,
                ),
                (
                    "xl/worksheets/sheet2.xml",
                    r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2"><v>-20</v></c><c r="B2"><v>15.5</v></c></row><row r="3"><c r="A3"><v>25</v></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>30</t></is></c><c r="B4"><v>1.2E3</v></c></row></sheetData></worksheet>"#,
                ),
            ];
            for (p, c) in files {
                z.start_file(p, o).unwrap();
                z.write_all(c.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn hostile_cell_references_and_ragged_tables_are_errors() {
        assert_eq!(col_index("A1"), Some(0));
        assert_eq!(col_index("z9"), Some(25));
        assert_eq!(col_index("AA3"), Some(26));
        assert_eq!(col_index("XFD1"), Some(16_383));
        for bad in ["1", "", "XFE1", "AAAA1", &"Z".repeat(40)] {
            assert_eq!(col_index(bad), None, "{bad}");
        }
        for r in ["7", "ZZZZZZZZZZZZZZZZZZZZZZZZZZ1"] {
            let bytes = {
                let mut buf = std::io::Cursor::new(Vec::new());
                {
                    let mut z = zip::ZipWriter::new(&mut buf);
                    let o = zip::write::SimpleFileOptions::default();
                    for (p, c) in [
                        ("xl/workbook.xml", r#"<workbook><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#.to_string()),
                        ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#.to_string()),
                        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet><sheetData><row r="1"><c r="{r}"><v>1</v></c></row></sheetData></worksheet>"#)),
                    ] {
                        z.start_file(p, o).unwrap();
                        z.write_all(c.as_bytes()).unwrap();
                    }
                    z.finish().unwrap();
                }
                buf.into_inner()
            };
            let e = xlsx_table(&bytes, None, "h").unwrap_err();
            assert!(e.contains("bad cell reference"), "{r}: {e}");
        }
        let ragged = Table {
            name: "r".into(),
            columns: vec!["t".into(), "v".into()],
            units: vec!["ns".into(), "V".into()],
            rows: vec![vec![0.0, 1.0], vec![1.0]],
        };
        assert!(table_to_waveform(&ragged, "t", "v")
            .unwrap_err()
            .contains("ragged"));
    }

    #[test]
    fn xlsx_named_and_first_sheet() {
        let x = make_xlsx();
        let t = xlsx_table(&x, Some("DCR"), "dcr").unwrap();
        assert_eq!(t.columns[1], "DCR");
        assert_eq!(t.units[1], "kcps");
        assert_eq!(t.rows.len(), 3);
        assert_eq!(t.rows[0], [-20.0, 15.5]);
        assert!(t.rows[1][1].is_nan(), "missing cell → NaN");
        assert_eq!(t.rows[2], [30.0, 1200.0]);
        let first = xlsx_table(&x, None, "info").unwrap();
        assert_eq!(first.columns, ["note & more"]);
        assert!(xlsx_table(&x, Some("nope"), "n").is_err());
        assert!(xlsx_table(b"not a zip", None, "n").is_err());
    }

    #[test]
    #[ignore]
    fn real_wsl_hdf5_conversion() {
        let py_owned = std::env::var("DF_WSL_PYTHON").unwrap_or_else(|_| "python3".to_string());
        let py = py_owned.as_str();
        let dir = std::env::temp_dir().join("df_calib_h5_test");
        let _ = std::fs::create_dir_all(&dir);
        let h5 = dir.join("t.h5");
        let mk = format!(
            "import h5py, numpy as np\nwith h5py.File('{}','w') as f:\n    g=f.create_group('run')\n    g['gain']=np.arange(5.0)\n    f['big']=np.zeros(100)\n",
            df_core::wsl::win_path_to_wsl(&h5).unwrap()
        );
        let ok = std::process::Command::new("wsl")
            .args(["-e", py, "-c", &mk])
            .status()
            .unwrap();
        assert!(ok.success());
        let t = hdf5_tables(py, &h5, 10).unwrap();
        assert_eq!(t.len(), 1, "the 100-value dataset exceeds the limit");
        assert_eq!(t[0].name, "run/gain");
        assert_eq!(t[0].column("gain").unwrap(), [0.0, 1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn parses_official_npes_v2_wrapped_schema_with_background() {
        let npes_v2 = r#"{
          "schemaVersion": "NPESv2",
          "data": [{
            "deviceData": { "softwareName": "Gamma MCA", "deviceName": "RadiaCode-101" },
            "sampleInfo": { "name": "Cs-137 Check Source" },
            "resultData": {
              "energySpectrum": {
                "numberOfChannels": 5,
                "measurementTime": 3600,
                "energyCalibration": { "coefficients": [2.0, 3.0, 0.01] },
                "spectrum": [10, 40, 120, 35, 5]
              },
              "backgroundEnergySpectrum": {
                "numberOfChannels": 5,
                "spectrum": [2, 3, 4, 2, 1]
              }
            }
          }]
        }"#;
        let sp = npes_preview(npes_v2).unwrap();
        assert_eq!(sp.schema_version, "NPESv2");
        assert_eq!(sp.detector, "RadiaCode-101");
        assert_eq!(sp.source_nuclide, "Cs-137 Check Source");
        assert_eq!(sp.measurement_time_s, Some(3600.0));
        assert!(sp.has_background);
        assert_eq!(sp.points.len(), 5);
        // idx=2 -> 2.0 + 3.0*2 + 0.01*4 = 8.04
        assert!((sp.points[2][0] - 8.04).abs() < 1e-9);
        assert!((sp.total_counts - 210.0).abs() < 1e-9);
    }

    #[test]
    fn parses_npes_json_calibration_and_spectrum() {
        let sample = r#"{
          "deviceSpec": { "model": "OpenGamma-NaI-SiPM" },
          "sampleInfo": { "name": "Cs-137" },
          "resultData": {
            "energySpectrum": {
              "energyCalibration": { "coefficients": [0.0, 2.5] },
              "spectrum": [10, 25, 140, 210, 85, 15]
            }
          }
        }"#;
        let sp = npes_preview(sample).unwrap();
        assert_eq!(sp.source_nuclide, "Cs-137");
        assert_eq!(sp.points.len(), 6);
        assert!((sp.points[3][0] - 7.5).abs() < 1e-9);
        assert!((sp.total_counts - 485.0).abs() < 1e-9);
    }

    /// Helper to build a valid binary ORTEC `.chn` payload with optional `-102` calibration trailer.
    fn make_ortec_chn(counts: &[u32], live_ticks: u32, cal: Option<(f32, f32, f32)>) -> Vec<u8> {
        let mut out = vec![0u8; 32 + counts.len() * 4];
        out[0..2].copy_from_slice(&(-1i16).to_le_bytes());
        out[8..12].copy_from_slice(&live_ticks.to_le_bytes());
        out[12..16].copy_from_slice(&live_ticks.to_le_bytes());
        out[30..32].copy_from_slice(&(counts.len() as u16).to_le_bytes());
        for (i, &c) in counts.iter().enumerate() {
            let off = 32 + i * 4;
            out[off..off + 4].copy_from_slice(&c.to_le_bytes());
        }
        if let Some((a, b, c)) = cal {
            let mut trailer = vec![0u8; 512];
            trailer[0..2].copy_from_slice(&(-102i16).to_le_bytes());
            trailer[4..8].copy_from_slice(&a.to_le_bytes());
            trailer[8..12].copy_from_slice(&b.to_le_bytes());
            trailer[12..16].copy_from_slice(&c.to_le_bytes());
            out.extend_from_slice(&trailer);
        }
        out
    }

    #[test]
    fn unified_importer_reads_csv_chn_n42_and_waveform_into_common_model() {
        // 1. CSV spectrum with uncertainty column
        let csv_spec =
            "energy [keV],counts,sigma\n10,0,1.5\n20,50,2.0\n30,100,2.5\n40,50,2.0\n50,0,1.5\n";
        let d_csv = import_measurement_text(csv_spec, "small.csv", None).unwrap();
        assert_eq!(d_csv.format, "csv_spectrum");
        let Measurement::Spectrum(s_csv) = &d_csv.measurement else {
            panic!("expected spectrum")
        };
        assert_eq!(s_csv.counts, vec![0.0, 50.0, 100.0, 50.0, 0.0]);
        assert_eq!(s_csv.x_unit, "keV");
        assert!((s_csv.x(2) - 30.0).abs() < 1e-12);
        assert_eq!(
            d_csv.user_uncertainty.as_deref(),
            Some(&[1.5, 2.0, 2.5, 2.0, 1.5][..])
        );

        // 2. Binary ORTEC .chn with Maestro -102 calibration trailer
        let chn = make_ortec_chn(&[0, 50, 100, 50, 0], 15_000, Some((10.0, 10.0, 0.0)));
        let d_chn = import_measurement_bytes(&chn, "lab.chn", None).unwrap();
        assert_eq!(d_chn.format, "ortec_chn");
        let Measurement::Spectrum(s_chn) = &d_chn.measurement else {
            panic!("expected spectrum")
        };
        assert_eq!(s_chn.counts, vec![0.0, 50.0, 100.0, 50.0, 0.0]);
        assert_eq!(s_chn.x_unit, "keV");
        assert_eq!(s_chn.live_time_s, Some(300.0));
        assert!((s_chn.x(2) - 30.0).abs() < 1e-6);

        // 3. ANSI N42.42 XML (with namespace, CountedZeroes, and EnergyCalibration)
        let n42 = r#"<?xml version="1.0" encoding="UTF-8"?>
<n42:RadInstrumentData xmlns:n42="http://physics.nist.gov/N42/2011/N42">
  <n42:EnergyCalibration id="ec1">
    <n42:CoefficientValues>10.0 10.0</n42:CoefficientValues>
  </n42:EnergyCalibration>
  <n42:RadMeasurement>
    <n42:Spectrum id="s1" energyCalibrationReference="ec1">
      <n42:LiveTimeDuration>PT5M</n42:LiveTimeDuration>
      <n42:ChannelData compressionCode="CountedZeroes">0 1 50 100 50 0 1</n42:ChannelData>
    </n42:Spectrum>
  </n42:RadMeasurement>
</n42:RadInstrumentData>"#;
        let d_n42 = import_measurement_text(n42, "sample.n42", None).unwrap();
        assert_eq!(d_n42.format, "n42");
        let Measurement::Spectrum(s_n42) = &d_n42.measurement else {
            panic!("expected spectrum")
        };
        assert_eq!(s_n42.counts, vec![0.0, 50.0, 100.0, 50.0, 0.0]);
        assert_eq!(s_n42.x_unit, "keV");
        assert_eq!(s_n42.live_time_s, Some(300.0));
        assert!((s_n42.x(2) - 30.0).abs() < 1e-9);

        // 3b. ANSI N42.42 with explicit non-uniform ChannelBoundaries
        let n42_bounds = r#"<RadInstrumentData>
  <EnergyCalibration id="cb">
    <ChannelBoundaries>0 10 30 60</ChannelBoundaries>
  </EnergyCalibration>
  <Spectrum energyCalibrationReference="cb">
    <ChannelData>5 15 25</ChannelData>
  </Spectrum>
</RadInstrumentData>"#;
        let d_nb = import_measurement_text(n42_bounds, "bounds.n42", None).unwrap();
        assert_eq!(
            d_nb.spectrum_bin_edges().unwrap(),
            vec![0.0, 10.0, 30.0, 60.0]
        );
        assert_eq!(d_nb.spectrum_x_centers().unwrap(), vec![5.0, 20.0, 45.0]);

        // 4. CSV waveform (microseconds -> ns, negative pulse allowed, optional sigma)
        let csv_wf = "t [us],ch1_mv,sigma_mv\n0.0,0.0,0.5\n0.001,-40.0,0.5\n0.002,-80.0,0.5\n0.003,-40.0,0.5\n0.004,0.0,0.5\n";
        let d_wf = import_measurement_text(csv_wf, "scope.csv", None).unwrap();
        assert_eq!(d_wf.format, "csv_waveform");
        let Measurement::Waveform(wf) = &d_wf.measurement else {
            panic!("expected waveform")
        };
        assert_eq!(wf.t_ns, vec![0.0, 1.0, 2.0, 3.0, 4.0]);
        assert_eq!(wf.values, vec![0.0, -40.0, -80.0, -40.0, 0.0]);
        assert_eq!(wf.unit, "mV");
        assert_eq!(d_wf.user_uncertainty.as_deref(), Some(&[0.5; 5][..]));
    }

    #[test]
    fn importers_reject_empty_corrupt_nan_and_negative_without_panic() {
        // Empty inputs
        for (bytes, name) in [
            (&b""[..], "empty.csv"),
            (&b"   \n# comment\n"[..], "comment_only.csv"),
            (&b""[..], "empty.chn"),
            (&b""[..], "empty.n42"),
            (&b"   "[..], "empty.xml"),
        ] {
            assert!(
                import_measurement_bytes(bytes, name, None).is_err(),
                "{name}"
            );
        }
        assert!(parse_csv_waveform("", "w.csv").is_err());

        // Corrupt ORTEC .chn: too short, bad magic, 0 channels, truncated data, NaN / negative slope trailer
        assert!(parse_ortec_chn(&[0u8; 10], "short").is_err());
        assert!(parse_ortec_chn(&[0u8; 64], "bad_magic").is_err());
        let zero_ch = make_ortec_chn(&[], 100, None);
        assert!(parse_ortec_chn(&zero_ch, "zero_ch").is_err());
        let mut trunc = make_ortec_chn(&[1, 2, 3, 4], 100, None);
        trunc.truncate(40);
        assert!(parse_ortec_chn(&trunc, "trunc").is_err());
        let nan_cal = make_ortec_chn(&[1, 2, 3], 100, Some((0.0, f32::NAN, 0.0)));
        assert!(parse_ortec_chn(&nan_cal, "nan_cal").is_err());
        let neg_slope = make_ortec_chn(&[1, 2, 3], 100, Some((10.0, -2.0, 0.0)));
        assert!(parse_ortec_chn(&neg_slope, "neg_slope").is_err());

        // Corrupt / NaN / negative N42
        for bad_n42 in [
            "not xml at all",
            "<RadInstrumentData><Spectrum><ChannelData>1 2 3",
            "<RadInstrumentData><Spectrum><ChannelData></ChannelData></Spectrum></RadInstrumentData>",
            "<RadInstrumentData><Spectrum><ChannelData>1 NaN 3</ChannelData></Spectrum></RadInstrumentData>",
            "<RadInstrumentData><Spectrum><ChannelData>1 inf 3</ChannelData></Spectrum></RadInstrumentData>",
            "<RadInstrumentData><Spectrum><ChannelData>1 -5 3</ChannelData></Spectrum></RadInstrumentData>",
            "<RadInstrumentData><Spectrum><ChannelData compressionCode=\"CountedZeroes\">1 0</ChannelData></Spectrum></RadInstrumentData>",
            "<RadInstrumentData><Spectrum><ChannelData compressionCode=\"CountedZeroes\">0 999999999</ChannelData></Spectrum></RadInstrumentData>",
            "<RadInstrumentData><Spectrum><ChannelData compressionCode=\"Unknown\">1 2</ChannelData></Spectrum></RadInstrumentData>",
            "<N42_42_Spectra source=\"id-only\"></N42_42_Spectra>",
        ] {
            assert!(parse_n42_spectrum(bad_n42, "bad").is_err(), "{bad_n42}");
        }

        // Corrupt / NaN / negative CSV spectrum
        for bad_csv in [
            "energy,counts\n10,NaN\n20,5\n",
            "10,NaN\n20,5\n",
            "energy,counts\n10,inf\n20,5\n",
            "energy,counts\n10,-1\n20,5\n",
            "energy,counts,sigma\n10,5,-0.5\n20,5,1\n",
            "energy,counts\n20,5\n10,5\n",
            "energy,counts\n10,5\n20\n",
            "energy,counts\n10,abc\n20,5\n",
        ] {
            assert!(parse_csv_spectrum(bad_csv, "bad").is_err(), "{bad_csv}");
        }

        // Corrupt / NaN / non-monotonic CSV waveform
        for bad_wf in [
            "t_ns,v_mv\n0,1\n",
            "t_ns,v_mv\n0,NaN\n1,2\n",
            "0,NaN\n1,2\n",
            "t_ns,v_mv\n0,1\n2,2\n1,3\n",
            "t_ns,v_mv,sigma\n0,1,-1\n1,2,1\n",
            "t_ns,v_mv\n0,inf\n1,2\n",
        ] {
            assert!(parse_csv_waveform(bad_wf, "bad").is_err(), "{bad_wf}");
        }
    }

    #[test]
    fn gd2_ambiguous_time_unit_and_rate_columns_are_rejected() {
        // Bare 'TIME'/'time'/'t' headers (oscilloscope seconds) must not silently become ns.
        for h in ["TIME,V", "time,V", "t,V"] {
            let txt = format!("{h}\n0.0,1.0\n1e-9,2.0\n2e-9,3.0\n");
            let e = parse_csv_waveform(&txt, "w").unwrap_err();
            assert!(e.contains("ambiguous"), "{h}: {e}");
        }
        // Headerless and no-time-column files are errors too.
        assert!(parse_csv_waveform("0,1\n1,2\n2,3\n", "w").is_err());
        assert!(parse_csv_waveform("a,b\n0,1\n1,2\n", "w").is_err());
        // Explicit units still work: seconds -> ns.
        let ok = parse_csv_waveform("time [s],V\n0,1\n1e-9,2\n2e-9,3\n", "w").unwrap();
        let Measurement::Waveform(w) = ok.measurement else {
            panic!()
        };
        assert!((w.t_ns[1] - 1.0).abs() < 1e-9, "{:?}", w.t_ns);
        // Rate / intensity columns are not raw counts.
        for h in ["channel,rate", "channel,intensity", "energy,cps"] {
            let txt = format!("{h}\n0,1\n1,2\n2,3\n");
            let e = parse_csv_spectrum(&txt, "s").unwrap_err();
            assert!(e.contains("not raw counts"), "{h}: {e}");
        }
        assert!(parse_csv_spectrum("channel,counts\n0,1\n1,2\n", "s").is_ok());
    }
}
