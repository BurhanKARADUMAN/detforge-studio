//! Çok-amaçlı Pareto optimizasyonu.
//!
//! Amaç: verilen aday çözümlerinin (objektif vektörü satırları) Pareto
//! cephesini çıkarır. Tüm objektif fonksiyonları "düşük değerde iyi"
//! (minimize) kabul edilir; örnek CTR, enerji çözünürlüğü, maliyet/ağırlık.

use crate::{OptError, Result};

/// `a`, `b`'yi domine eder mi? Her koordinatta `a <= b` ve en az birinde
/// `a < b` (tamamen eşitse domine etmez).
pub fn dominates(a: &[f64], b: &[f64]) -> bool {
    let mut strict = false;
    for k in 0..a.len() {
        if a[k] > b[k] {
            return false;
        }
        if a[k] < b[k] {
            strict = true;
        }
    }
    strict
}

/// Nondominated (Pareto) çözümler; `dominated` baskılan (nadir olmayan) aday sayısı.
pub struct ParetoFront {
    /// Nondominated adayların objektif vektörü.
    pub points: Vec<Vec<f64>>,
    /// Nondominated olmayan (baskılan) aday sayısı.
    pub dominated: usize,
}

impl ParetoFront {
    /// `y` hiçbir cephe noktasını dominate etmiyorsa nondominated.
    pub fn is_nondominated(&self, y: &[f64]) -> bool {
        self.points.iter().all(|p| !dominates(p, y))
    }
}

/// `objectives`: her satır bir adayın objektif vektörü (düşük iyi).
/// Dönüş: nondominated satırlar + baskılan sayısı.
pub fn pareto_front(objectives: &[Vec<f64>]) -> Result<ParetoFront, OptError> {
    if objectives.is_empty() {
        return Err(OptError("at least one candidate is required".into()));
    }
    for y in objectives {
        if y.is_empty() {
            return Err(OptError("objective vector must not be empty".into()));
        }
        for v in y {
            if !v.is_finite() {
                return Err(OptError("objective values must be finite".into()));
            }
        }
    }
    let dim = objectives[0].len();
    for y in objectives {
        if y.len() != dim {
            return Err(OptError(format!(
                "objective vectors must have the same length: {} vs {}",
                dim,
                y.len()
            )));
        }
    }
    let mut points: Vec<Vec<f64>> = Vec::new();
    let mut dominated = 0usize;
    for (i, y) in objectives.iter().enumerate() {
        let is_dominated = objectives
            .iter()
            .enumerate()
            .any(|(j, p)| j != i && dominates(p, y));
        if is_dominated {
            dominated += 1;
        } else {
            points.push(y.clone());
        }
    }
    Ok(ParetoFront { points, dominated })
}
