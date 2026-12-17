//! Hypermet (asimetrik Gauss + tek yönlü üstel kuyruk) modeli ve çoklu pik fit'i.
//!
//! Model (pik başına 4 parametre): `[amp, center, sigma, tau]`
//!
//! Gauss çekirdek ile tek yönlü üstel yük-kaybı dağılımının konvolüsyonu
//! (exponentially modified Gaussian, EMG):
//!
//! ```text
//! H(x) = amp · (1/(2τ))·exp(σ²/(2τ²) + (x-μ)/τ)·erfc((σ²/τ + (x-μ))/(σ√2))
//! ```
//!
//! `amp` pik alanıdır (integral), `tau` düşük enerjili kuyruk ölçeğidir;
//! `tau → 0` limitinde simetrik Gauss'a döner. Radford'un klasik Hypermet
//! şekil ailesinin konvolüsyon formudur; tüm x için süreklidir (LM uyumu).

use crate::fit::{fit_model, FitOutcome};

/// Tek bir Hypermet (EMG) pik parametre kümesi.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HypermetPeak {
    /// Pik alanı (toplam sayım).
    pub amp: f64,
    pub center: f64,
    pub sigma: f64,
    /// Düşük enerjili üstel kuyruk ölçeği (keV); > 0.
    pub tau: f64,
}

impl HypermetPeak {
    /// Simetrik Gauss başlangıç değeri (τ = σ; ılıman kuyruk).
    pub fn symmetric(amp: f64, center: f64, sigma: f64) -> Self {
        Self {
            amp,
            center,
            sigma,
            tau: sigma,
        }
    }

    fn to_params(self) -> [f64; 4] {
        [self.amp, self.center, self.sigma, self.tau]
    }

    fn from_params(p: &[f64]) -> Self {
        Self {
            amp: p[0],
            center: p[1],
            sigma: p[2].max(1e-9),
            tau: p[3].max(1e-9),
        }
    }
}

/// erfc (tamamlayıcı hata fonksiyonu); A&S 7.1.26 yaklaşımı, |hata| ≲ 1.5e-7.
fn erfc(x: f64) -> f64 {
    const P: f64 = 0.327_591_1;
    const A: [f64; 5] = [
        0.254_829_592,
        -0.284_496_736,
        1.421_413_741,
        -1.453_152_027,
        1.061_405_429,
    ];
    let z = x.abs();
    let t = 1.0 / (1.0 + P * z);
    let mut poly = A[4];
    for &a in A[..4].iter().rev() {
        poly = poly * t + a;
    }
    let erf = 1.0 - poly * t * (-z * z).exp();
    if x >= 0.0 {
        1.0 - erf
    } else {
        // erfc(-z) = 1 + erf(z)
        1.0 + erf
    }
}

/// Tek Hypermet (EMG) pik modeli: `p = [amp, center, sigma, tau]`.
pub fn hypermet_value(x: f64, p: &[f64]) -> f64 {
    let pk = HypermetPeak::from_params(p);
    if !pk.amp.is_finite() || pk.amp == 0.0 {
        return 0.0;
    }
    let u = x - pk.center;
    let s2t = pk.sigma * pk.sigma / pk.tau; // σ²/τ
                                            // Üstel terim taşmasını engelle (τ << σ limitinde erfc zaten underflow olur).
    let arg = (s2t + u) / (pk.sigma * std::f64::consts::SQRT_2);
    // Üstel terim taşmasını (inf·0 → NaN) log-alanında birim-alanlı EMG için birleştir,
    // sonra doğrusal olarak `pk.amp` ile çarp (böylece LM adımında amp <= 0 denemeleri
    // sıfır-Jacobian düzlüğüne kilitlenmez ve reddedilir).
    let log_exp = u / pk.tau + 0.5 * s2t / pk.tau;
    let z = arg;
    let log_unit = if z > 6.0 {
        // erfc(z) ≈ exp(-z²)/(z√π); log-alanında kararsızlık yok.
        -(2.0 * pk.tau).ln() + log_exp - z * z - z.ln() - 0.5 * (2.0 * std::f64::consts::PI).ln()
    } else {
        let e = erfc(z);
        if e <= 0.0 {
            return 0.0;
        }
        -(2.0 * pk.tau).ln() + log_exp + e.ln()
    };
    if !log_unit.is_finite() {
        return 0.0;
    }
    let unit = log_unit.exp();
    if !unit.is_finite() {
        return 0.0;
    }
    pk.amp * unit
}

/// Çoklu pik + lineer arka plan toplam modeli.
///
/// `p` düzeni: `[pik0(4), pik1(4), ..., bg0, bg1]`; model değeri
/// `Σ pikler + bg0 + bg1·x`.
pub fn sum_peaks_model(x: f64, p: &[f64]) -> f64 {
    let n_peaks = (p.len() - 2) / 4;
    let mut s = 0.0;
    for k in 0..n_peaks {
        s += hypermet_value(x, &p[4 * k..4 * k + 4]);
    }
    s + p[4 * n_peaks] + p[4 * n_peaks + 1] * x
}

/// Çakışan çoklu pik + lineer arka plan fit'i.
///
/// `peaks` başlangıç tahminleri (in-place güncellenir), Poisson ağırlığı
/// `σ_i = sqrt(max(y_i, 1))` ile kullanılır. Arka plan başlangıcı `bg0 + bg1·x`.
pub fn fit_multipeak(
    x: &[f64],
    y: &[f64],
    peaks: &mut [HypermetPeak],
    bg0: f64,
    bg1: f64,
    max_iter: usize,
) -> FitOutcome {
    assert!(!peaks.is_empty(), "en az bir pik gerekli");
    let mut p0: Vec<f64> = Vec::with_capacity(4 * peaks.len() + 2);
    for pk in peaks.iter() {
        p0.extend_from_slice(&pk.to_params());
    }
    p0.push(bg0);
    p0.push(bg1);

    let sigma: Vec<f64> = y.iter().map(|&v| v.max(1.0).sqrt()).collect();
    let outcome = fit_model(sum_peaks_model, x, y, &sigma, &p0, max_iter);

    // Sonuçları başlangıç vektörüne yaz.
    let n_peaks = peaks.len();
    for k in 0..n_peaks {
        peaks[k] = HypermetPeak::from_params(&outcome.params[4 * k..4 * k + 4]);
    }
    outcome
}
