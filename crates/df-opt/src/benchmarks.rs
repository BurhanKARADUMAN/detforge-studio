//! `benchmarks` standart analitik referans işlevleri.
//!
//! Optimizasyon & UQ makinelerinin (GP/EI, LHS, `pareto_front`,
//! `sobol_indices`) kapalı-form referanslara karşı doğrulanması için
//! kullanılan standart test işlevleri:
//!
//! - [`branin`]: Branin–Hannan (2B). Global minimum `10/(8π) ≈ 0.397887`,
//!   minimum noktaları `(-π, 12.275)`, `(π, 2.275)`, `(3π, 2.475)`;
//!   tanım alanı `x1 ∈ [-5, 10]`, `x2 ∈ [0, 15]`.
//! - [`hartmann6`]: Hartmann-6D (6B), tanım alanı `[0,1]^6`. Global
//!   minimum `-3.32237` (yayınlanmış; `tests/benchmarks.rs` içinde
//!   ölçülerek doğrulanır).
//! - [`ishigami`]: Ishigami (3B), `A = 7`, `B = 0.1`, alan `[-π,π]^3`.
//!   [`ishigami_variance`] ile varyans ayrışımı kapalı formdan verilir.
//! - [`zdt1`]: ZDT1 çok-amaçlı problemi; gerçek Pareto cephesi
//!   `f2 = 1 - sqrt(f1)`, `f1 ∈ [0,1]`.
//!
//! Tüm işlevler deterministiktir; rastgelelik yalnızçağı calling koddan
//! (ör. [`crate::lhs::sample_lhs`]) gelir.

use crate::{OptError, Result};

/// Branin–Hannan global minimum değeri: `10/(8π) ≈ 0.397887`.
/// Minimum noktaları: `(-π, 12.275)`, `(π, 2.275)`, `(3π, 2.475)`.
pub const BRANIN_GLOBAL_MIN: f64 = 0.397887;

/// Hartmann-6D yayınlanmış global minimum değeri.
/// Minimum noktası: `x* ≈ (0.20169, 0.150011, 0.476874, 0.275706,
/// 0.311652, 0.6573)`.
pub const HARTMANN6_GLOBAL_MIN: f64 = -3.32237;

/// Branin–Hannan işlevi. `x = [x1, x2]`, `x1 ∈ [-5, 10]`, `x2 ∈ [0, 15]`.
///
/// `f(x) = (x2 - b·x1² + c·x1 - r)² + s·(1-t)·cos(x1) + s`
/// sabitleri `b = 5.1/(4π²)`, `c = 5/π`, `r = 6`, `s = 10`, `t = 1/(8π)`
/// (yaygın Branin–Hannan parametrisasyonu; global minimum `s·t = 10/(8π)`).
pub fn branin(x: &[f64]) -> f64 {
    let (x1, x2) = (x[0], x[1]);
    let b = 5.1 / (4.0 * std::f64::consts::PI.powi(2));
    let c = 5.0 / std::f64::consts::PI;
    let r = 6.0;
    let s = 10.0;
    // t = 1/(8*pi): cos(x1) = -1 noktalarında (x1 = ±pi, 3*pi) minimum
    // s*(1-t)*cos(x1) + s = s*t = 10/(8*pi) ≈ 0.397887 değerini alır.
    let t = 1.0 / (8.0 * std::f64::consts::PI);
    (x2 - b * x1 * x1 + c * x1 - r).powi(2) + s * (1.0 - t) * x1.cos() + s
}

/// Hartmann-6 parametreleri (Hartmann & Rego 1994; yayınlanmış tanım).
fn hartmann6_params() -> (Vec<f64>, Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let alpha = vec![1.0, 1.2, 3.0, 3.2];
    // Standart Dixon–Szegő (1978) / Horwood–Campbell (2016) tanımları;
    // yayınlanmış global minimum -3.32237 bu parametrelerle ölçüldü.
    let a = vec![
        vec![10.0, 3.0, 17.0, 3.5, 1.7, 8.0],
        vec![0.05, 10.0, 17.0, 0.1, 8.0, 14.0],
        vec![3.0, 3.5, 1.7, 10.0, 17.0, 8.0],
        vec![17.0, 8.0, 0.05, 10.0, 0.1, 14.0],
    ];
    let p = vec![
        vec![1312e-4, 1696e-4, 5569e-4, 124e-4, 8283e-4, 5886e-4],
        vec![2329e-4, 4135e-4, 8307e-4, 3736e-4, 1004e-4, 9991e-4],
        vec![2348e-4, 1451e-4, 3522e-4, 2883e-4, 3047e-4, 6650e-4],
        vec![4047e-4, 8828e-4, 8732e-4, 5743e-4, 1091e-4, 381e-4],
    ];
    (alpha, a, p)
}

/// Hartmann-6D işlevi. `x ∈ [0,1]^6`.
///
/// `f(x) = -Σ_i α_i · exp(-Σ_j A_ij·(x_j - P_ij)²)`
pub fn hartmann6(x: &[f64]) -> f64 {
    let (alpha, a, p) = hartmann6_params();
    let mut total = 0.0;
    for i in 0..alpha.len() {
        let mut inner = 0.0;
        for j in 0..x.len() {
            let d = x[j] - p[i][j];
            inner += a[i][j] * d * d;
        }
        total += alpha[i] * (-inner).exp();
    }
    -total
}

/// Hartmann-6D global minimum noktası (Hartmann & Rego 1994; testinde
/// `HARTMANN6_GLOBAL_MIN` değerine karşı doğrulanır).
pub const HARTMANN6_X_STAR: [f64; 6] = [0.20169, 0.150011, 0.476874, 0.275706, 0.311652, 0.6573];

/// Ishigami işlevi, `A = 7`, `B = 0.1`, `x ∈ [-π, π]^3`.
///
/// `f(x) = sin(x1) + A·sin²(x2) + B·x1³·sin(x3)`
pub fn ishigami(x: &[f64]) -> f64 {
    ishigami_ab(x, 7.0, 0.1)
}

/// Parametreli Ishigami: `A`, `B` verilebilir (testlerde kullanışlı).
pub fn ishigami_ab(x: &[f64], a: f64, b: f64) -> f64 {
    let x1 = x[0];
    let x2 = x[1];
    let x3 = x[2];
    x1.sin() + a * x2.sin().powi(2) + b * x1.powi(3) * x3.sin()
}

/// Ishigami'nin kapalı-form varyans ayrışımı (bağımsız `U[-π,π]` girdiler).
///
/// Moment integralinden türetilir (uydurma değil, ölçülebilir):
/// - `V1 = Var(sin x1) = 1/2`
/// - `V2 = Var(A·sin²x2) = A²·(E[sin⁴]-E[sin²]²) = A²/8`
/// - `V13 = Var(B·x1³·sin x3) = B²·E[x1⁶]·E[sin²x3] = B²·π⁶/14`
///   (`E[x1⁶] = π⁶/7`, `E[sin²x3] = 1/2`; `E[x1³] = 0` simetriden.)
/// - Etkileşim yok: `V23 = V12 = V123 = 0`; `x3`'ün birinci-order
///   katkısi sıfırdır (`E[B·x1³·sin x3 | x1] = 0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IshigamiVariance {
    /// `V1 = 1/2`.
    pub v1: f64,
    /// `V2 = A²/8`.
    pub v2: f64,
    /// `V13 = B²·π⁶/14` (x1–x3 etkileşimi).
    pub v13: f64,
    /// Toplam varyans `V = V1 + V2 + V13`.
    pub total: f64,
    /// Kesin birinci-order indeksler: `S1 = V1/V`, `S2 = V2/V`, `S3 = 0`.
    pub s_first: [f64; 3],
    /// Kesin toplam indeksler: `ST1 = (V1+V13)/V`, `ST2 = V2/V`, `ST3 = V13/V`.
    pub s_total: [f64; 3],
}

/// `a`, `b` parametreli Ishigami için kesin varyans ayrışımı.
pub fn ishigami_variance(a: f64, b: f64) -> Result<IshigamiVariance, OptError> {
    if !a.is_finite() || !b.is_finite() {
        return Err(OptError("A and B must be finite".into()));
    }
    let v1 = 0.5;
    let v2 = a * a / 8.0;
    let v13 = b * b * std::f64::consts::PI.powi(6) / 14.0;
    let total = v1 + v2 + v13;
    if total <= 0.0 || !total.is_finite() {
        return Err(OptError("degenerate variance decomposition".into()));
    }
    Ok(IshigamiVariance {
        v1,
        v2,
        v13,
        total,
        s_first: [v1 / total, v2 / total, 0.0],
        s_total: [(v1 + v13) / total, v2 / total, v13 / total],
    })
}

/// ZDT1 çok-amaçlı problemi (Zitzler–Deb–Thiele, 2B amaç).
///
/// `x ∈ [0,1]^n`; `f1 = x1`, `g = 1 + 9·mean(x2..xn)`,
/// `h = 1 - sqrt(f1/g)`, `f2 = g·h`. Gerçek Pareto cephesi
/// `f2 = 1 - sqrt(f1)`, `f1 ∈ [0,1]` (`g = 1`, yani `x2..xn = 0`).
pub fn zdt1(x: &[f64]) -> Result<Vec<f64>, OptError> {
    if x.len() < 2 {
        return Err(OptError("zdt1 needs at least 2 variables".into()));
    }
    for (i, &v) in x.iter().enumerate() {
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(OptError(format!("zdt1 variable {} out of [0,1]", i)));
        }
    }
    let f1 = x[0];
    let g = 1.0 + 9.0 * x[1..].iter().sum::<f64>() / (x.len() - 1) as f64;
    let h = 1.0 - (f1 / g).sqrt();
    Ok(vec![f1, g * h])
}
