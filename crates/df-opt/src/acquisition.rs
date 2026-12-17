//! Kazanım (acquisition) işlevleri.
//!
//! Konvansiyon (maximizasyon): gözlemlenen değerlerden en iyi
//! `f_best = max_i y_i`; tahmin `f(x) ~ N(mu, sigma^2)`;
//! iyileşme `f(x) - f_best > 0` olduğunda anlamlıdır.

use std::rc::Rc;

/// Standart normal CDF (Abramowitz & Stegun 26.2.17, hata ≤ 1.5e-7).
pub fn norm_cdf(x: f64) -> f64 {
    // A&S 26.2.17: erf(z) ≈ sign(z) * (1 - p(z)),
    // p(z) = poly(t) * exp(-z^2), t = 1/(1 + 0.3275911 * |z|).
    // Φ(x) = 0.5 * (1 + erf(x / sqrt(2))).
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let z = x / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * z.abs());
    let coeffs = [
        0.254829592f64,
        -0.284496736,
        1.421413741,
        -1.453152027,
        1.061405429,
    ];
    let mut poly = 0.0;
    for (i, &a) in coeffs.iter().enumerate() {
        poly += a * t.powi(i as i32 + 1);
    }
    let p = poly * (-z * z).exp();
    0.5 + sign * (1.0 - p) / 2.0
}

/// Standart normal PDF.
pub fn norm_pdf(x: f64) -> f64 {
    (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

/// Beklenti: `f_best` = en iyi gözlenen; iyileşme `f(x) > f_best` olayı.
pub struct ExpectedImprovement {
    f_best: f64,
    epsilon: f64,
}

impl ExpectedImprovement {
    pub fn new(f_best: f64, epsilon: f64) -> Self {
        Self { f_best, epsilon }
    }

    /// Tahmin (mu, sigma) için EI = E[max(f(x) - f_best, 0)].
    pub fn evaluate(&self, mu: f64, sigma: f64) -> f64 {
        if sigma <= 0.0 {
            return if mu > self.f_best {
                mu - self.f_best
            } else {
                0.0
            };
        }
        let diff = mu - self.f_best;
        let delta = diff / (sigma + self.epsilon);
        let cdf = norm_cdf(delta);
        let pdf = norm_pdf(delta);
        (diff * cdf + sigma * pdf).max(0.0)
    }
}

/// UCB: `mu + kappa * sigma`.
pub struct UpperConfidenceBound {
    kappa: f64,
}

impl UpperConfidenceBound {
    pub fn new(kappa: f64) -> Self {
        Self { kappa }
    }

    pub fn evaluate(&self, mu: f64, sigma: f64) -> f64 {
        mu + self.kappa * sigma
    }
}

/// Olasılık of improvement: `P[f(x) > f_best] = Phi((mu - f_best + epsilon) / sigma)`.
pub struct ProbabilityOfImprovement {
    f_best: f64,
    epsilon: f64,
}

impl ProbabilityOfImprovement {
    pub fn new(f_best: f64, epsilon: f64) -> Self {
        Self { f_best, epsilon }
    }

    pub fn evaluate(&self, mu: f64, sigma: f64) -> f64 {
        if sigma <= 0.0 {
            return if mu > self.f_best { 1.0 } else { 0.0 };
        }
        norm_cdf((mu - self.f_best + self.epsilon) / sigma)
    }
}

/// Kısıt; `x` aday noktası için kısıt sağlanıyor mu?
pub trait Constraint {
    fn satisfied(&self, x: &[f64]) -> bool;
}

/// Kısıtlı cEI: kısıt sağlanan adaylarda EI, sağlanmayanada `-inf`.
pub struct ConstrainedEI {
    constraint: Rc<dyn Constraint>,
    ei: ExpectedImprovement,
}

impl ConstrainedEI {
    pub fn new(constraint: Rc<dyn Constraint>, f_best: f64, epsilon: f64) -> Self {
        Self {
            constraint,
            ei: ExpectedImprovement::new(f_best, epsilon),
        }
    }

    /// `mu`, `sigma` ve aday `x` verildiğinde kısıt kontrolü yapılır.
    pub fn evaluate(&self, mu: f64, sigma: f64, x: &[f64]) -> f64 {
        if self.constraint.satisfied(x) {
            self.ei.evaluate(mu, sigma)
        } else {
            f64::NEG_INFINITY
        }
    }
}
