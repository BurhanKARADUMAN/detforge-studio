//! Currie Minimum Tespit Edilebilir Aktivite (MDA) raporu.
//!
//! Klasik Currie (k=1.645, eşit zamanlı ölçüm) limitleri:
//! - Karar eşiği: `L_C = 2.33·√B` (B: arka plan sayımı).
//! - Tespit limiti: `L_D = 2.71 + 4.65·√B`.
//! - Eşleştirilmiş boş örnek (paired blank) için varyans `B₁+B₂` olur:
//!   `L_D = 2.71 + 4.65·√(B₁+B₂)`.
//!
//! MDA (Bq) = `L_D / (ε · Y · t)`; burada ε: dedektör verimi, Y: çizgi şiddeti
//! (bozunum başına foton), t: canlı süre (s).

/// Currie karar eşiği `L_C = 2.33·√B` (sayım).
pub fn currie_lc(background_counts: f64) -> f64 {
    assert!(background_counts >= 0.0);
    2.33 * background_counts.sqrt()
}

/// Currie tespit limiti `L_D = 2.71 + 4.65·√B` (sayım, tek arka plan ölçümü).
pub fn currie_ld(background_counts: f64) -> f64 {
    assert!(background_counts >= 0.0);
    2.71 + 4.65 * background_counts.sqrt()
}

/// Eşleştirilmiş boş örnek tespit limiti `L_D = 2.71 + 4.65·√(B₁+B₂)` (sayım).
pub fn currie_ld_paired(sample_region_counts: f64, blank_counts: f64) -> f64 {
    assert!(sample_region_counts >= 0.0 && blank_counts >= 0.0);
    2.71 + 4.65 * (sample_region_counts + blank_counts).sqrt()
}

/// Currie MDA raporu girdisi: bir γ çizgisi için ölçüm koşulları.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MdaLineInput {
    /// Çizgi şiddeti (bozunum başına bağıl şiddet, 0..1).
    pub line_intensity: f64,
    /// Dedektör tam verimi (ε) — bu çizgi enerji için.
    pub efficiency: f64,
    /// Arka plan sayımı (B) — örnek bölgesindeki/boş örnekteki beklenen sayım.
    pub background_counts: f64,
    /// Canlı süre (s).
    pub live_time_s: f64,
}

/// Bir çizgi için hesaplanmış Currie MDA.
#[derive(Debug, Clone, PartialEq)]
pub struct MdaLineResult {
    /// Tespit limiti `L_D` (sayım).
    pub ld_counts: f64,
    /// MDA (Bq).
    pub mda_bq: f64,
}

/// Tek çizgi için Currie MDA (Bq).
///
/// Verim/şiddet/süre ≤ 0 ise `None` döner (tanımsız; sayı uydurulmaz).
pub fn currie_mda(input: &MdaLineInput) -> Option<MdaLineResult> {
    if !(input.efficiency > 0.0
        && input.line_intensity > 0.0
        && input.live_time_s > 0.0
        && input.background_counts.is_finite()
        && input.background_counts >= 0.0)
    {
        return None;
    }
    let ld = currie_ld(input.background_counts);
    Some(MdaLineResult {
        ld_counts: ld,
        mda_bq: ld / (input.efficiency * input.line_intensity * input.live_time_s),
    })
}
