//! Common measurement model that every importer produces.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Pulse-height (or energy) histogram.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spectrum {
    pub name: String,
    pub counts: Vec<f64>,
    /// Polynomial x(channel) = c0 + c1·ch + c2·ch² …, ch = 0-based channel index.
    #[serde(default)]
    pub calibration: Vec<f64>,
    /// Unit of the calibrated axis ("keV", "mV", …) or "channel" when uncalibrated.
    pub x_unit: String,
    #[serde(default)]
    pub live_time_s: Option<f64>,
    #[serde(default)]
    pub meta: BTreeMap<String, String>,
}

impl Spectrum {
    /// Calibrated value at the center of channel `ch` (the channel index if uncalibrated).
    pub fn x(&self, ch: usize) -> f64 {
        if self.calibration.is_empty() {
            return ch as f64;
        }
        let c = ch as f64;
        self.calibration
            .iter()
            .rev()
            .fold(0.0, |acc, k| acc * c + k)
    }

    /// Calibrated center value for every channel.
    pub fn x_centers(&self) -> Vec<f64> {
        (0..self.counts.len()).map(|c| self.x(c)).collect()
    }

    /// Validates that the spectrum is non-empty, has finite non-negative counts, finite
    /// calibration coefficients, and a strictly increasing calibrated axis (when len >= 2).
    pub fn validate(&self) -> Result<(), String> {
        if self.counts.is_empty() {
            return Err("spectrum is empty".into());
        }
        for (i, &c) in self.counts.iter().enumerate() {
            if !c.is_finite() {
                return Err(format!("spectrum count at bin {i} is not finite ({c})"));
            }
            if c < 0.0 {
                return Err(format!("spectrum count at bin {i} is negative ({c})"));
            }
        }
        for (i, &k) in self.calibration.iter().enumerate() {
            if !k.is_finite() {
                return Err(format!(
                    "spectrum calibration coefficient[{i}] is not finite ({k})"
                ));
            }
        }
        if let Some(lt) = self.live_time_s {
            if !lt.is_finite() || lt <= 0.0 {
                return Err(format!(
                    "spectrum live_time_s must be finite and positive ({lt})"
                ));
            }
        }
        let xs = self.x_centers();
        if xs.iter().any(|v| !v.is_finite()) {
            return Err("spectrum x axis contains non-finite values".into());
        }
        for i in 1..xs.len() {
            if xs[i] <= xs[i - 1] {
                return Err(format!(
                    "spectrum x axis is not strictly increasing at bin {i} ({} <= {})",
                    xs[i],
                    xs[i - 1]
                ));
            }
        }
        Ok(())
    }

    /// Computes monotonically increasing bin edges (length `counts.len() + 1`) from channel centers.
    pub fn bin_edges(&self) -> Result<Vec<f64>, String> {
        edges_from_centers(&self.x_centers())
    }

    pub fn total(&self) -> f64 {
        self.counts.iter().sum()
    }
}

/// Computes `n + 1` strictly increasing bin edges from `n >= 1` strictly increasing bin centers.
pub fn edges_from_centers(centers: &[f64]) -> Result<Vec<f64>, String> {
    let n = centers.len();
    if n == 0 {
        return Err("cannot compute bin edges for an empty axis".into());
    }
    for (i, &v) in centers.iter().enumerate() {
        if !v.is_finite() {
            return Err(format!("axis center[{i}] is not finite ({v})"));
        }
        if i > 0 && v <= centers[i - 1] {
            return Err(format!(
                "axis is not strictly increasing at index {i} ({v} <= {})",
                centers[i - 1]
            ));
        }
    }
    if n == 1 {
        return Ok(vec![centers[0] - 0.5, centers[0] + 0.5]);
    }
    let mut edges = Vec::with_capacity(n + 1);
    edges.push(centers[0] - 0.5 * (centers[1] - centers[0]));
    for i in 1..n {
        edges.push(0.5 * (centers[i - 1] + centers[i]));
    }
    edges.push(centers[n - 1] + 0.5 * (centers[n - 1] - centers[n - 2]));
    validate_bin_edges(&edges, n)?;
    Ok(edges)
}

/// Validates explicit bin edges: length `expected_bins + 1`, all finite, strictly increasing.
pub fn validate_bin_edges(edges: &[f64], expected_bins: usize) -> Result<(), String> {
    if expected_bins == 0 {
        return Err("expected_bins must be >= 1".into());
    }
    if edges.len() != expected_bins + 1 {
        return Err(format!(
            "bin_edges length {} does not match expected {} ({} bins + 1)",
            edges.len(),
            expected_bins + 1,
            expected_bins
        ));
    }
    for (i, &e) in edges.iter().enumerate() {
        if !e.is_finite() {
            return Err(format!("bin_edges[{i}] is not finite ({e})"));
        }
        if i > 0 && e <= edges[i - 1] {
            return Err(format!(
                "bin_edges is not strictly increasing at index {i} ({e} <= {})",
                edges[i - 1]
            ));
        }
    }
    Ok(())
}

/// Numeric table with named, unit-tagged columns (e.g. DCR vs temperature).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
    pub units: Vec<String>,
    /// Row-major values; NaN for empty or non-numeric cells.
    pub rows: Vec<Vec<f64>>,
}

impl Table {
    pub fn column(&self, name: &str) -> Option<Vec<f64>> {
        let i = self.columns.iter().position(|c| c == name)?;
        Some(self.rows.iter().map(|r| r[i]).collect())
    }
}

/// Sampled waveform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waveform {
    pub name: String,
    pub t_ns: Vec<f64>,
    pub values: Vec<f64>,
    pub unit: String,
}

impl Waveform {
    /// Validates that the waveform has >= 2 samples, matching lengths, finite values,
    /// and a strictly increasing time axis.
    pub fn validate(&self) -> Result<(), String> {
        if self.t_ns.len() != self.values.len() {
            return Err(format!(
                "waveform '{}' t_ns ({}) and values ({}) lengths differ",
                self.name,
                self.t_ns.len(),
                self.values.len()
            ));
        }
        if self.t_ns.len() < 2 {
            return Err(format!(
                "waveform '{}' needs at least 2 samples, got {}",
                self.name,
                self.t_ns.len()
            ));
        }
        for (i, (&t, &v)) in self.t_ns.iter().zip(&self.values).enumerate() {
            if !t.is_finite() {
                return Err(format!(
                    "waveform '{}' time at index {i} is not finite ({t})",
                    self.name
                ));
            }
            if !v.is_finite() {
                return Err(format!(
                    "waveform '{}' value at index {i} is not finite ({v})",
                    self.name
                ));
            }
            if i > 0 && t <= self.t_ns[i - 1] {
                return Err(format!(
                    "waveform '{}' time axis is not strictly increasing at index {i} ({t} <= {})",
                    self.name,
                    self.t_ns[i - 1]
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Measurement {
    Spectrum(Spectrum),
    Table(Table),
    Waveform(Waveform),
}

impl Measurement {
    pub fn name(&self) -> &str {
        match self {
            Measurement::Spectrum(s) => &s.name,
            Measurement::Table(t) => &t.name,
            Measurement::Waveform(w) => &w.name,
        }
    }
}

/// Common parsed measurement container produced by all unified measurement importers
/// (CSV spectrum, ORTEC `.chn`, ANSI N42.42 `.n42`/`.xml`, Amptek `.mca`, NPES `.json`,
/// and CSV waveform).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasuredDataset {
    pub measurement: Measurement,
    /// Detected source format: `"csv_spectrum"`, `"ortec_chn"`, `"n42"`, `"amptek_mca"`,
    /// `"npes_json"`, or `"csv_waveform"`.
    pub format: String,
    pub file_name: String,
    pub sha256: String,
    /// True if file comments/headers declare synthetic / non-measurement example data.
    pub synthetic: bool,
    /// Optional per-bin (spectrum) or per-sample (waveform) 1σ user uncertainties.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_uncertainty: Option<Vec<f64>>,
    /// Optional explicit bin centers (for spectra with non-uniform or tabulated x axes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_centers: Option<Vec<f64>>,
    /// Optional explicit bin edges (length `counts.len() + 1`) when directly provided
    /// (e.g. ANSI N42.42 `<ChannelBoundaries>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin_edges: Option<Vec<f64>>,
}

impl MeasuredDataset {
    /// Returns the bin centers for a spectrum (explicit `x_centers` if present, else `Spectrum::x_centers`).
    pub fn spectrum_x_centers(&self) -> Result<Vec<f64>, String> {
        let Measurement::Spectrum(s) = &self.measurement else {
            return Err("measurement is not a spectrum".into());
        };
        if let Some(xs) = &self.x_centers {
            if xs.len() != s.counts.len() {
                return Err(format!(
                    "x_centers length {} does not match counts length {}",
                    xs.len(),
                    s.counts.len()
                ));
            }
            return Ok(xs.clone());
        }
        if let Some(edges) = &self.bin_edges {
            validate_bin_edges(edges, s.counts.len())?;
            return Ok(edges.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect());
        }
        Ok(s.x_centers())
    }

    /// Returns validated strictly increasing bin edges (length `counts.len() + 1`) for a spectrum.
    pub fn spectrum_bin_edges(&self) -> Result<Vec<f64>, String> {
        let Measurement::Spectrum(s) = &self.measurement else {
            return Err("measurement is not a spectrum".into());
        };
        if let Some(edges) = &self.bin_edges {
            validate_bin_edges(edges, s.counts.len())?;
            return Ok(edges.clone());
        }
        let centers = self.spectrum_x_centers()?;
        edges_from_centers(&centers)
    }

    /// Validates the underlying measurement and any attached uncertainties / bin edges.
    pub fn validate(&self) -> Result<(), String> {
        match &self.measurement {
            Measurement::Spectrum(s) => {
                // Validate counts and live time; if explicit x_centers/bin_edges are given,
                // validate those instead of requiring polynomial calibration.
                if s.counts.is_empty() {
                    return Err("spectrum is empty".into());
                }
                for (i, &c) in s.counts.iter().enumerate() {
                    if !c.is_finite() {
                        return Err(format!("spectrum count at bin {i} is not finite ({c})"));
                    }
                    if c < 0.0 {
                        return Err(format!("spectrum count at bin {i} is negative ({c})"));
                    }
                }
                if let Some(lt) = s.live_time_s {
                    if !lt.is_finite() || lt <= 0.0 {
                        return Err(format!(
                            "spectrum live_time_s must be finite and positive ({lt})"
                        ));
                    }
                }
                if let Some(xs) = &self.x_centers {
                    if xs.len() != s.counts.len() {
                        return Err(format!(
                            "x_centers length {} does not match counts length {}",
                            xs.len(),
                            s.counts.len()
                        ));
                    }
                    let _ = edges_from_centers(xs)?;
                }
                let edges = self.spectrum_bin_edges()?;
                if let Some(xs) = &self.x_centers {
                    if self.bin_edges.is_some() {
                        for (i, &x) in xs.iter().enumerate() {
                            if !(edges[i] < x && x < edges[i + 1]) {
                                return Err(format!(
                                    "x_centers[{i}] = {x} lies outside its bin edges ({}, {}); x_centers and bin_edges are inconsistent",
                                    edges[i],
                                    edges[i + 1]
                                ));
                            }
                        }
                    }
                }
                if let Some(u) = &self.user_uncertainty {
                    validate_uncertainties(u, s.counts.len())?;
                }
                Ok(())
            }
            Measurement::Waveform(w) => {
                w.validate()?;
                if let Some(u) = &self.user_uncertainty {
                    validate_uncertainties(u, w.values.len())?;
                }
                Ok(())
            }
            Measurement::Table(_) => Ok(()),
        }
    }
}

/// Validates a user-supplied 1σ uncertainty slice: matching length, all finite and non-negative.
pub fn validate_uncertainties(u: &[f64], expected_len: usize) -> Result<(), String> {
    if u.len() != expected_len {
        return Err(format!(
            "user uncertainty length {} does not match data length {expected_len}",
            u.len()
        ));
    }
    for (i, &v) in u.iter().enumerate() {
        if !v.is_finite() {
            return Err(format!("user uncertainty at index {i} is not finite ({v})"));
        }
        if v < 0.0 {
            return Err(format!("user uncertainty at index {i} is negative ({v})"));
        }
    }
    Ok(())
}

/// "T [°C]" / "T (degC)" / "T_degC"-free header → (name, unit).
pub(crate) fn split_unit(header: &str) -> (String, String) {
    let h = header.trim();
    for (open, close) in [('[', ']'), ('(', ')')] {
        if let (Some(a), Some(b)) = (h.rfind(open), h.rfind(close)) {
            if a < b && b == h.len() - close.len_utf8() {
                return (h[..a].trim().to_string(), h[a + 1..b].trim().to_string());
            }
        }
    }
    (h.to_string(), String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_polynomial_and_units() {
        let s = Spectrum {
            name: "s".into(),
            counts: vec![1.0, 2.0, 3.0],
            calibration: vec![-1.0, 2.0, 0.5],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        };
        assert_eq!(s.x(0), -1.0);
        assert_eq!(s.x(2), -1.0 + 4.0 + 2.0);
        assert_eq!(s.total(), 6.0);
        assert_eq!(split_unit("T [°C]"), ("T".into(), "°C".into()));
        assert_eq!(split_unit(" DCR (kHz) "), ("DCR".into(), "kHz".into()));
        assert_eq!(split_unit("voltage"), ("voltage".into(), "".into()));
    }

    #[test]
    fn gd2_inconsistent_x_centers_and_bin_edges_rejected() {
        let mk = |xs: Vec<f64>, edges: Vec<f64>| MeasuredDataset {
            measurement: Measurement::Spectrum(Spectrum {
                name: "s".into(),
                counts: vec![1.0, 2.0, 3.0],
                calibration: vec![],
                x_unit: "keV".into(),
                live_time_s: None,
                meta: BTreeMap::new(),
            }),
            format: "t".into(),
            file_name: "t".into(),
            sha256: String::new(),
            synthetic: false,
            user_uncertainty: None,
            x_centers: Some(xs),
            bin_edges: Some(edges),
        };
        assert!(mk(vec![1.0, 2.0, 3.0], vec![0.5, 1.5, 2.5, 3.5])
            .validate()
            .is_ok());
        // Axis shifted by one bin relative to the edges.
        let e = mk(vec![2.0, 3.0, 4.0], vec![0.5, 1.5, 2.5, 3.5])
            .validate()
            .unwrap_err();
        assert!(e.contains("inconsistent"), "{e}");
        // Center exactly on an edge is also invalid (strict).
        assert!(mk(vec![0.5, 2.0, 3.0], vec![0.5, 1.5, 2.5, 3.5])
            .validate()
            .is_err());
    }
}
