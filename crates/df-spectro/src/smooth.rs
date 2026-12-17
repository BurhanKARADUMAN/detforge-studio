//! Savitzky-Golay süzgeci (sabit katsayılı, polinom en küçük kareler) ve
//! Mariscotti tarzı ikinci türev ile pik bulma.

use crate::fit::invert_matrix;

/// Birim aralıklı örnekleme için Savitzky-Golay katsayıları.
///
/// `order` dereceden polinom, `half` yarı-pencere (toplam `2*half+1` nokta),
/// `deriv` türev mertebesi (0 = süzgeç, 2 = ikinci türev). Katsayılar birim
/// kanal aralığı içindir; fiziksel aralık `h` ise sonuç `h^deriv`'e bölünür.
///
/// # Panics
/// `order < deriv` veya `half == 0` durumunda panikler (Vandermonde normal
/// matrisi singular olur).
pub fn savgol_coeffs(order: usize, half: usize, deriv: usize) -> Vec<f64> {
    assert!(half > 0, "yarı-pencere pozitif olmalı");
    assert!(
        order >= deriv,
        "polinom derecesi türev mertebesinden küçük olamaz"
    );
    let n = 2 * half + 1;
    let m = order + 1;
    let ts: Vec<f64> = (0..n).map(|i| i as f64 - half as f64).collect();
    // Normal matris: AᵀA, A[i][k] = t_i^k
    let mut ata = vec![vec![0.0; m]; m];
    for t in ts.iter() {
        for (k, row) in ata.iter_mut().enumerate() {
            for (l, cell) in row.iter_mut().enumerate() {
                *cell += t.powi((k + l) as i32);
            }
        }
    }
    let inv = invert_matrix(ata).expect("Savitzky-Golay normal matrisi singular");
    // β_d (deriv d türev, birim aralık) = d! * Σ_i inv[d][i] * (Aᵀ y)_i
    let mut fact = 1.0f64;
    for d in 1..=deriv {
        fact *= d as f64;
    }
    // β_d (deriv d türev, birim aralık) = d! · Σ_j Minv[d][j]·(Aᵀy)_j
    // (Aᵀy)_j = Σ_i t_i^j·y_i  ⇒  coeffs[i] = d! · Σ_j Minv[d][j]·t_i^j
    let mut coeffs = vec![0.0; n];
    for (i, c) in coeffs.iter_mut().enumerate() {
        let mut s = 0.0;
        for (j, iv) in inv[deriv].iter().enumerate() {
            s += iv * ts[i].powi(j as i32);
        }
        *c = fact * s;
    }
    coeffs
}

/// Katsayıları veriye uygular (birim aralık). Kenarlarda (`half` nokta)
/// `f64::NAN` döndürür. Fiziksel aralık ölçeklemesi çağıran tarafındadır.
pub fn apply_filter(y: &[f64], coeffs: &[f64]) -> Vec<f64> {
    let n = coeffs.len();
    let half = n / 2;
    assert!(y.len() >= n, "veri pencereden kısa olamaz");
    let mut out = vec![f64::NAN; y.len()];
    for i in half..y.len() - half {
        let mut s = 0.0;
        for (j, &c) in coeffs.iter().enumerate() {
            s += c * y[i + j - half];
        }
        out[i] = s;
    }
    out
}

/// `y` üzerinde ikinci türev (Savitzky-Golay, order 2). Kenarlarda NaN.
///
/// `spacing` kanal aralığı; türev `spacing^2` ile normalize edilir.
pub fn second_derivative(y: &[f64], half: usize, spacing: f64) -> Vec<f64> {
    let coeffs = savgol_coeffs(2, half, 2);
    let mut out = apply_filter(y, &coeffs);
    let s2 = spacing * spacing;
    if s2 != 1.0 {
        for v in out.iter_mut() {
            if v.is_finite() {
                *v /= s2;
            }
        }
    }
    out
}

/// Süzgeç uygulanmış veride bir pik indeksi.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PeakCandidate {
    /// Kanal indeksi (süzcelenmiş veriye).
    pub index: usize,
    /// Süzgeçlenmiş amplitude (pik tepesi değeri).
    pub height: f64,
    /// Yerel çıkıntı: tepe - pencere içindeki minimum.
    pub prominence: f64,
}

/// Mariscotti tarzı pik bulma: ikinci türevin negatif olduğu, süzgeçlenmiş
/// spectrumun yerel maksimumları adaydır; `min_separation` ile ayıklanır.
///
/// Dönen indeksler `y`'nin (ham) indeksleridir; kenar `half` noktası dışlanır.
pub fn find_peaks(
    y: &[f64],
    half: usize,
    min_separation: usize,
    min_prominence: f64,
) -> Vec<PeakCandidate> {
    assert!(half > 0);
    assert!(min_separation > 0);
    let coeffs = savgol_coeffs(2, half, 0);
    let smoothed = apply_filter(y, &coeffs);
    let y2 = second_derivative(y, half, 1.0);

    let mut candidates: Vec<PeakCandidate> = Vec::new();
    for i in half..y.len().saturating_sub(half) {
        let h = smoothed[i];
        if !h.is_finite() {
            continue;
        }
        // Yerel maksimum (kenarlarında katı olmayan karşılaştırma ile).
        let is_max = h >= smoothed[i - 1] && h >= smoothed[i + 1];
        let curved_down = y2[i].is_finite() && y2[i] < 0.0;
        if !is_max || !curved_down {
            continue;
        }
        let w = min_separation.max(1);
        let lo = i.saturating_sub(w);
        let hi = (i + w).min(y.len() - 1);
        let floor = smoothed[lo..=hi]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        let prom = h - floor;
        if prom >= min_prominence {
            candidates.push(PeakCandidate {
                index: i,
                height: h,
                prominence: prom,
            });
        }
    }

    // Çıkıntıya göre azalan sırada, separation kurallarına göre açgözlü ayıkla.
    candidates.sort_by(|a, b| b.prominence.total_cmp(&a.prominence));
    let mut kept: Vec<PeakCandidate> = Vec::new();
    for c in candidates {
        if kept
            .iter()
            .all(|k| k.index.abs_diff(c.index) >= min_separation)
        {
            kept.push(c);
        }
    }
    kept.sort_by_key(|c| c.index);
    kept
}

/// Süzgeçlenmiş spectrumda `index` pikinin yarı yüksek yükseklik genişliğini
/// (FWHM tahmini, kanal cinsinden) döndürür. `floor` taban seviyesidir.
pub fn estimate_fwhm(y_smoothed: &[f64], index: usize, floor: f64, half_prom: f64) -> f64 {
    let target = floor + half_prom;
    let mut lo = index;
    let mut hi = index;
    while lo > 0 && y_smoothed[lo].is_finite() && y_smoothed[lo] >= target {
        lo -= 1;
    }
    while hi + 1 < y_smoothed.len() && y_smoothed[hi].is_finite() && y_smoothed[hi] >= target {
        hi += 1;
    }
    (hi - lo) as f64
}
