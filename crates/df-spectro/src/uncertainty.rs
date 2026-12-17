//! Belirsizlik yayılımı yardımcıları.

use crate::fit::invert_matrix;

/// Poisson sayım için χ² ağırlık σ'si: `sqrt(max(count, 1))`.
///
/// Sıfır kanallarda bölme hatasını önlemek için taban 1 alınır.
pub fn poisson_sigma(counts: &[f64]) -> Vec<f64> {
    counts.iter().map(|&c| c.max(1.0).sqrt()).collect()
}

/// Lineer yayılım: `σ² = gᵀ·Σ·g` (gradyan × kovaryans × gradyan).
///
/// Kovaryans boş ise 0.0 döner (belirsizlik hesaplanamıyor).
pub fn propagate_variance(grad: &[f64], cov: &[Vec<f64>]) -> f64 {
    if cov.is_empty() {
        return 0.0;
    }
    let n = grad.len();
    assert!(
        cov.len() == n && cov.iter().all(|r| r.len() == n),
        "kovaryans boyutu uyumsuz"
    );
    let mut s = 0.0;
    for k in 0..n {
        for l in 0..n {
            s += grad[k] * cov[k][l] * grad[l];
        }
    }
    s
}

/// χ² Hessian'ından kovaryans: `Σ = H⁻¹` (simetriklenir).
///
/// Hessian singular/negatif tanımlı değilse `None`.
pub fn covariance_from_hessian(hessian: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let inv = invert_matrix(hessian.to_vec())?;
    Some(inv)
}
