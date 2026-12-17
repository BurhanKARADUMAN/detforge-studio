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

    pub fn total(&self) -> f64 {
        self.counts.iter().sum()
    }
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
}
