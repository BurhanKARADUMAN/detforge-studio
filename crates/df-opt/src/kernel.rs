//! Gaussian process çekirdekleri: Matérn 5/2 ve RBF, ARD lengthscales.

use crate::{OptError, Result};

/// Kernel trait: objektiler halinde kullanılabilir, giriş boyutunu `n()` ile bildirir.
pub trait Kernel: Send {
    /// Girdi (boyut) sayısı.
    fn n(&self) -> usize;
    /// İki nokta arasındaki ölçeklenmiş mesafe (karakteristik uzunluk ile normalize edilmiş).
    fn distance(&self, x: &[f64], x2: &[f64]) -> Result<f64, OptError>;
    /// İki nokta arasındaki koşuliyet `k(x, x2)`.
    fn covariance(&self, x: &[f64], x2: &[f64]) -> Result<f64, OptError>;
}

fn validate_lengthscales(lengthscales: &[f64]) -> Result<()> {
    if lengthscales.is_empty() {
        return Err(OptError("lengthscales must not be empty".into()));
    }
    for (i, l) in lengthscales.iter().enumerate() {
        if !l.is_finite() || *l <= 0.0 {
            return Err(OptError(format!(
                "lengthscales[{}] must be finite and > 0",
                i
            )));
        }
    }
    Ok(())
}

/// Ölçeklenmiş mesafe: ARD formül `d = sqrt(sum_i ((xi - x'i) / li)^2)` kullanılır;
/// tekil uzunluk skalası `li = l` ise `d = ||x - x'|| / l` olur.
fn scaled_distance(lengthscales: &[f64], x: &[f64], x2: &[f64]) -> Result<f64, OptError> {
    if x.len() != x2.len() {
        return Err(OptError(format!(
            "points must have the same dimension: {} vs {}",
            x.len(),
            x2.len()
        )));
    }
    // ARD (birden fazla skalası) boyut uyuşması şart; isotropic (tek skalalı)
    // çekirdekler tekil scale ile her koordinatı ölçekler.
    if lengthscales.len() > 1 && x.len() != lengthscales.len() {
        return Err(OptError(format!(
            "point dimension mismatch: expected {}, got {}",
            lengthscales.len(),
            x.len()
        )));
    }
    let mut s = 0.0;
    for i in 0..x.len() {
        let l = if lengthscales.len() == 1 {
            lengthscales[0]
        } else {
            lengthscales[i]
        };
        let d = (x[i] - x2[i]) / l;
        s += d * d;
    }
    Ok(s.sqrt())
}

/// Matérn 5/2 çekirdeği (Rasmussen & Williams). Desteklenen ν sabittir: 5/2.
///
/// Kovaryans (t = ölçeklenmiş mesafe, yani t = ||x - x'|| / ρ):
/// `k(t) = (1 + c + c^2/3) * exp(-c)`, `c = sqrt(5) * t`.
#[derive(Debug, Clone)]
pub struct Matérn5_2 {
    pub lengthscales: Vec<f64>,
}

impl Matérn5_2 {
    /// ARD lengthscales ile Matérn 5/2 kur.
    pub fn new(lengthscales: Vec<f64>) -> Result<Self, OptError> {
        validate_lengthscales(&lengthscales)?;
        Ok(Self { lengthscales })
    }

    /// Tekil (isotropic) uzunluk skalası ile Matérn 5/2 kur.
    pub fn isotropic(scale: f64) -> Result<Self, OptError> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(OptError("scale must be finite and > 0".into()));
        }
        Ok(Self {
            lengthscales: vec![scale],
        })
    }
}

impl Kernel for Matérn5_2 {
    fn n(&self) -> usize {
        self.lengthscales.len()
    }

    fn distance(&self, x: &[f64], x2: &[f64]) -> Result<f64, OptError> {
        scaled_distance(&self.lengthscales, x, x2)
    }

    fn covariance(&self, x: &[f64], x2: &[f64]) -> Result<f64, OptError> {
        let d = self.distance(x, x2)?;
        let c = 5.0f64.sqrt() * d;
        Ok((1.0 + c + c * c / 3.0) * (-c).exp())
    }
}

/// RBF (squared exponential) çekirdeği.
///
/// Kovaryans: `k(t) = exp(-t^2 / 2)`, `t` ölçeklenmiş mesafe.
#[derive(Debug, Clone)]
pub struct Rbf {
    pub lengthscales: Vec<f64>,
}

impl Rbf {
    /// ARD lengthscales ile RBF çekirdeği kur.
    pub fn new(lengthscales: Vec<f64>) -> Result<Self, OptError> {
        validate_lengthscales(&lengthscales)?;
        Ok(Self { lengthscales })
    }

    /// Tekil (isotropic) uzunluk skalası ile RBF çekirdeği kur.
    pub fn isotropic(scale: f64) -> Result<Self, OptError> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(OptError("scale must be finite and > 0".into()));
        }
        Ok(Self {
            lengthscales: vec![scale],
        })
    }
}

impl Kernel for Rbf {
    fn n(&self) -> usize {
        self.lengthscales.len()
    }

    fn distance(&self, x: &[f64], x2: &[f64]) -> Result<f64, OptError> {
        scaled_distance(&self.lengthscales, x, x2)
    }

    fn covariance(&self, x: &[f64], x2: &[f64]) -> Result<f64, OptError> {
        let d = self.distance(x, x2)?;
        Ok((-0.5 * d * d).exp())
    }
}
