//! Ortam doz eşdeğeri H*(10) hızı.
//!
//! Model: her izotop için akı→H*(10) dönüşüm katsayısı `k` (Sv·cm²/foton) ile
//! `Ḣ*(10) = Φ · k · 3600` (Sv/sa), burada Φ foton akısı (foton·cm⁻²·s⁻¹).
//! Katsayılar `library::LIBRARY` içinde **yaklaşık literatür mertebesi** olarak
//! tutulur (ICRP 74 fluorescence-to-H*(10) büyüklük düzeni); referans ölçüm
//! iddiası yoktur. Testler iç tutarlılığı (lineerlik, tablo kapsama) doğrular.

use crate::library::{find_isotope, LIBRARY};

/// Bir izotop için ortam doz eşdeğeri hızı girdisi.
#[derive(Debug, Clone, PartialEq)]
pub struct AmbientDoseItem {
    /// İzotop adı (kütüphane adı; bkz. `library::find_isotope`).
    pub isotope: String,
    /// Foton akısı (foton·cm⁻²·s⁻¹) — dedektör konumunda.
    pub fluence_ph_cm2_s: f64,
}

/// Bir girdi için hesaplanan H*(10) hızı (Sv/sa).
#[derive(Debug, Clone, PartialEq)]
pub struct AmbientDoseRate {
    pub isotope: String,
    /// H*(10) hızı (Sv/sa).
    pub h10_svh: f64,
    /// Kullanılan akı→H*(10) katsayısı (Sv·cm²).
    pub coefficient_sv_cm2: f64,
}

/// Akı→H*(10) dönüşüm katsayısı (Sv·cm²/foton). Bilinmeyen izotop → `None`.
pub fn h10_coefficient(isotope: &str) -> Option<f64> {
    find_isotope(isotope).map(|s| s.h10_fluence_sv_cm2)
}

/// Çoklu izotop girdileri için ortam doz eşdeğeri H*(10) hızı (Sv/sa).
///
/// Toplam = Σ girdi; bilinmeyen izotop adı `Err` döndürür (sayı uydurmamak için
/// sessizce yutmak yerine hata).
pub fn ambient_dose_rate_h10(items: &[AmbientDoseItem]) -> Result<Vec<AmbientDoseRate>, String> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let k = h10_coefficient(&item.isotope)
            .ok_or_else(|| format!("bilinmeyen izotop: {}", item.isotope))?;
        if !(item.fluence_ph_cm2_s.is_finite() && item.fluence_ph_cm2_s >= 0.0) {
            return Err(format!("geçersiz akı: {}", item.fluence_ph_cm2_s));
        }
        out.push(AmbientDoseRate {
            isotope: item.isotope.clone(),
            h10_svh: item.fluence_ph_cm2_s * k * 3600.0,
            coefficient_sv_cm2: k,
        });
    }
    Ok(out)
}

/// Kütüphanedeki tüm izotopların katsayı tablosu kapsaması (test/rapor yardımcı).
pub fn library_coefficient_table() -> Vec<(&'static str, f64)> {
    LIBRARY
        .iter()
        .map(|s| (s.name, s.h10_fluence_sv_cm2))
        .collect()
}
