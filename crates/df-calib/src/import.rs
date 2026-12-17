//! Importers → [`Measurement`]: NPES JSON (v2), CSV, xlsx (first or named sheet) and HDF5
//! (converted inside WSL with h5py from the `detforge` analysis environment).

use crate::measurement::{split_unit, Measurement, Spectrum, Table, Waveform};
use serde::Serialize;
use serde_json::Value;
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

/// Imports a file by extension: .json (NPES), .csv/.tsv/.txt, .xlsx. HDF5 needs [`hdf5_tables`].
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
}
