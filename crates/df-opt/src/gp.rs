//! Gaussian process: kurulum, tahmin ve log marjinal olasılığı.

use crate::kernel::Kernel;
use crate::{OptError, Result};
use std::f64::consts::PI;

/// Tahmin: posterior medyan (`mean`) ve varyans; `sigma = sqrt(variance)`.
pub struct Prediction {
    pub mean: f64,
    pub variance: f64,
    pub sigma: f64,
}

/// Cholesky altü üçgen faktörünü ve `L z = rhs` / `Lᵀ u = z` çözümlerini içerir.
fn cholesky(matrix: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, OptError> {
    let n = matrix.len();
    let mut l = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let mut s = matrix[i][j];
            for k in 0..j {
                s -= l[i][k] * l[j][k];
            }
            if i == j {
                if s <= 0.0 {
                    return Err(OptError(
                        "matrix is not positive definite (Cholesky failed)".into(),
                    ));
                }
                l[i][j] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    Ok(l)
}

/// `L z = b` (L altü üçgen), b değerlerini z'a yazar.
fn forward_substitution(l: &[Vec<f64>], b: &mut [f64]) {
    for i in 0..b.len() {
        let mut s = b[i];
        for k in 0..i {
            s -= l[i][k] * b[k];
        }
        b[i] = s / l[i][i];
    }
}

/// `Lᵀ u = b` (Lᵀ üstü üçgen), b değerlerini u'a yazar.
fn back_substitution(l: &[Vec<f64>], b: &mut [f64]) {
    for i in (0..b.len()).rev() {
        let mut s = b[i];
        for k in (i + 1)..b.len() {
            s -= l[k][i] * b[k];
        }
        b[i] = s / l[i][i];
    }
}

/// Gaussian process. `M = K + jitter * I` (K kernel koşuliyet matrisi) için
/// Cholesky faktörü saklanır; alpha = M⁻¹ y; tüm tahminler M ile yapılır.
pub struct GaussianProcess<H: Kernel> {
    xs: Vec<Vec<f64>>,
    ys: Vec<f64>,
    kernel: H,
    chol: Vec<Vec<f64>>,
    alpha: Vec<f64>,
}

impl<H: Kernel> GaussianProcess<H> {
    /// Eğitim noktaları `xs`, gözlemlenenler `ys`, kernel `kernel`,
    /// jitter (0 ile mümkün; yalnızca düşük ranklı K için gerekli).
    pub fn new(xs: &[Vec<f64>], ys: &[f64], kernel: H, jitter: f64) -> Result<Self, OptError> {
        if xs.is_empty() {
            return Err(OptError("at least one training point is required".into()));
        }
        if xs.len() != ys.len() {
            return Err(OptError(format!(
                "xs and ys must have the same length: {} vs {}",
                xs.len(),
                ys.len()
            )));
        }
        if !jitter.is_finite() || jitter < 0.0 {
            return Err(OptError("jitter must be finite and >= 0".into()));
        }
        for x in xs {
            if x.len() != kernel.n() {
                return Err(OptError(format!(
                    "point dimension mismatch: expected {}, got {}",
                    kernel.n(),
                    x.len()
                )));
            }
        }
        let n = xs.len();
        // K = k(x_i, x_j)
        let mut cov = vec![vec![0.0; n]; n];
        for i in 0..n {
            for j in 0..n {
                cov[i][j] = kernel.covariance(&xs[i], &xs[j])?;
            }
        }
        // M = K + jitter * I
        for i in 0..n {
            cov[i][i] += jitter;
        }
        let chol = cholesky(&cov)?;
        // alpha = M^{-1} y: L z = y, L^T alpha = z
        let mut z = ys.to_vec();
        forward_substitution(&chol, &mut z);
        let mut alpha = z;
        back_substitution(&chol, &mut alpha);
        Ok(Self {
            xs: xs.to_vec(),
            ys: ys.to_vec(),
            kernel,
            chol,
            alpha,
        })
    }

    /// Verilen noktada posterior medyanı ve standart sapmasını döner.
    pub fn predict(&self, x: &[f64]) -> Result<Prediction, OptError> {
        if x.len() != self.kernel.n() {
            return Err(OptError(format!(
                "point has {} dimensions, expected {}",
                x.len(),
                self.kernel.n()
            )));
        }
        // k_* = [k(x, x_i)]
        let n = self.xs.len();
        let mut kstar = Vec::with_capacity(n);
        for i in 0..n {
            kstar.push(self.kernel.covariance(x, &self.xs[i])?);
        }
        // w = M^{-1} k_*: L^{-1} k_* ile başla, sonra L^T ile bitir.
        let mut w = kstar.clone();
        forward_substitution(&self.chol, &mut w);
        back_substitution(&self.chol, &mut w);
        let mut mean = 0.0;
        let mut variance = 0.0;
        for i in 0..n {
            mean += kstar[i] * self.alpha[i];
            variance += kstar[i] * w[i];
        }
        if !variance.is_finite() || !mean.is_finite() {
            return Err(OptError("prediction produced non-finite values".into()));
        }
        let sigma = variance.max(0.0).sqrt();
        Ok(Prediction {
            mean,
            variance,
            sigma,
        })
    }

    /// Log marjinal olasılığı:
    /// `log ML = -0.5 * y^T alpha - 0.5 * log|Sigma| - 0.5 * n * log(2 pi)`,
    /// `Sigma = M`, `log|Sigma| = 2 * sum(log L_ii)`.
    pub fn log_marginal_likelihood(&self) -> f64 {
        let n = self.ys.len();
        let mut s = 0.0;
        for i in 0..n {
            s += self.ys[i] * self.alpha[i];
        }
        let mut logdet = 0.0;
        for i in 0..n {
            logdet += self.chol[i][i].ln();
        }
        logdet *= 2.0;
        -0.5 * s - 0.5 * logdet - 0.5 * (n as f64) * (2.0 * PI).ln()
    }
}
