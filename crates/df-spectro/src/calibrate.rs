//! Enerji ve FWHM kalibrasyonu.
//!
//! - Enerji: doğrusal olmayan (kuadratik) kalibrasyon `E(ch) = a·ch² + b·ch + c`
//! - Çözünürlük: `FWHM²(E) = a + b·E` (elektronik gürültü + istatistiksel/Fano terimi)
//!
//! Her iki fit de parametrelerde doğrusaldır; normal denklemler Gauss-Jordan
//! ile çözülür, kovaryans `s²·(XᵀX)⁻¹` (s² = indirgenmiş χ²) olarak döner.

use crate::fit::invert_matrix;

/// Kuadratik enerji kalibrasyonu: `E = a·ch² + b·ch + c`.
#[derive(Debug, Clone, PartialEq)]
pub struct EnergyCalibration {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    /// Parametre kovaryansı (sıra: a, b, c). Singular ise boş.
    pub cov: Vec<Vec<f64>>,
}

impl EnergyCalibration {
    pub fn energy(&self, channel: f64) -> f64 {
        self.a * channel * channel + self.b * channel + self.c
    }
}

/// `channels` ↔ `energies` çiftlerinden kuadratik kalibrasyon fit'i.
///
/// En az 3 nokta gerekir; design matrisi `[ch², ch, 1]`.
///
/// # Panics
/// Nokta sayısı < 3 veya normal matris singular ise panikler.
pub fn fit_energy_calibration(channels: &[f64], energies: &[f64]) -> EnergyCalibration {
    assert_eq!(channels.len(), energies.len());
    let n = channels.len();
    assert!(n >= 3, "kuadratik kalibrasyon için en az 3 nokta gerekli");
    let mut xtx = vec![vec![0.0; 3]; 3];
    let mut xty = [0.0; 3];
    for (ch, e) in channels.iter().zip(energies.iter()) {
        let row = [ch * ch, *ch, 1.0];
        for k in 0..3 {
            xty[k] += row[k] * e;
            for l in 0..3 {
                xtx[k][l] += row[k] * row[l];
            }
        }
    }
    let inv = invert_matrix(xtx).expect("enerji kalibrasyon normal matrisi singular");
    let mut beta = [0.0; 3];
    for k in 0..3 {
        let mut s = 0.0;
        for l in 0..3 {
            s += inv[k][l] * xty[l];
        }
        beta[k] = s;
    }
    // Kalıntı varyansı s² = RSS/(n-3) ile kovaryansı ölçekle.
    let mut rss = 0.0;
    for (ch, e) in channels.iter().zip(energies.iter()) {
        let pred = beta[0] * ch * ch + beta[1] * ch + beta[2];
        rss += (e - pred).powi(2);
    }
    let s2 = rss / (n - 3) as f64;
    let cov: Vec<Vec<f64>> = inv
        .iter()
        .map(|row| row.iter().map(|&v| v * s2).collect())
        .collect();
    EnergyCalibration {
        a: beta[0],
        b: beta[1],
        c: beta[2],
        cov,
    }
}

/// Kalibrasyondan kanal→enerji dönüşümü.
pub fn energy_from_channel(calib: &EnergyCalibration, channel: f64) -> f64 {
    calib.energy(channel)
}

/// Kalibrasyondan enerji→kanal dönüşümü (kuadratik denklemin pozitif kökü).
///
/// `a ≈ 0` ise lineer ters `E = b·ch + c` kullanılır.
///
/// # Panics
/// Gerçek kök yoksa panikler.
pub fn channel_from_energy(calib: &EnergyCalibration, energy: f64) -> f64 {
    if calib.a.abs() < 1e-12 {
        return (energy - calib.c) / calib.b;
    }
    let disc = calib.b * calib.b - 4.0 * calib.a * (calib.c - energy);
    assert!(disc >= 0.0, "enerji için gerçek kanal kökü yok");
    let sq = disc.sqrt();
    let r1 = (-calib.b + sq) / (2.0 * calib.a);
    let r2 = (-calib.b - sq) / (2.0 * calib.a);
    if r1 >= 0.0 && r2 >= 0.0 {
        r1.min(r2)
    } else if r1 >= 0.0 {
        r1
    } else {
        r2
    }
}

/// Kalibrasyon parametreleri belirsizliğinden kanal için enerji 1σ'si:
/// `σ_E² = J·Σ·Jᵀ`, `J = [ch², ch, 1]`.
pub fn energy_uncertainty(calib: &EnergyCalibration, channel: f64) -> f64 {
    crate::uncertainty::propagate_variance(&[channel * channel, channel, 1.0], &calib.cov)
        .sqrt()
        .max(0.0)
}

/// FWHM kalibrasyonu: `FWHM²(E) = a + b·E`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FwhmCalibration {
    pub a: f64,
    pub b: f64,
}

impl FwhmCalibration {
    /// Verilen enerjide beklenen FWHM (keV).
    pub fn fwhm(&self, energy: f64) -> f64 {
        (self.a + self.b * energy).max(0.0).sqrt()
    }
}

/// `energies` ↔ `fwhm` çiftlerinden `FWHM² = a + b·E` lineer fit'i.
///
/// # Panics
/// Nokta sayısı < 2 veya normal matris singular ise panikler.
pub fn fit_fwhm_calibration(energies: &[f64], fwhms: &[f64]) -> FwhmCalibration {
    assert_eq!(energies.len(), fwhms.len());
    let n = energies.len();
    assert!(n >= 2, "FWHM kalibrasyonu için en az 2 nokta gerekli");
    let mut xtx = [[0.0; 2]; 2];
    let mut xty = [0.0; 2];
    for (e, f) in energies.iter().zip(fwhms.iter()) {
        let f2 = f * f;
        xtx[0][0] += 1.0;
        xtx[0][1] += e;
        xtx[1][0] += e;
        xtx[1][1] += e * e;
        xty[0] += f2;
        xty[1] += e * f2;
    }
    let det = xtx[0][0] * xtx[1][1] - xtx[0][1] * xtx[1][0];
    assert!(
        det.abs() > 1e-12,
        "FWHM kalibrasyon normal matrisi singular"
    );
    let a = (xty[0] * xtx[1][1] - xty[1] * xtx[0][1]) / det;
    let b = (xtx[0][0] * xty[1] - xtx[1][0] * xty[0]) / det;
    FwhmCalibration { a, b }
}

/// FWHM kalibrasyonundan enerji→FWHM.
pub fn fwhm_at(calib: &FwhmCalibration, energy: f64) -> f64 {
    calib.fwhm(energy)
}

/// FWHM → Gaussian σ dönüşümü (FWHM = 2.3548·σ).
pub fn fwhm_to_sigma(fwhm: f64) -> f64 {
    fwhm / 2.354_820_045_030_949_3
}
