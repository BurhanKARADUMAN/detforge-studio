# FX.3 — Grup Tarama Onarımı (2026-12-23)

## Bulgu ve Kök Neden
- Grup `FX` sonu doğrulamasında (`cargo clippy --workspace --all-targets`, `-D warnings`) `crates/df-opt/src/budget.rs:270` satırındaki Acklam ters normal CDF katsayısı `1.383_577_518_672_690e+02` sondaki anlamsız `0` nedeniyle `clippy::excessive_precision` hatası verdi.

## Yapılan Düzeltme ve Kontroller
- `crates/df-opt/src/budget.rs`: `norm_inv_cdf` içindeki `A[3]` sabiti `1.383_577_518_672_69e2` biçimine güncellendi (aynı IEEE-754 `f64` bit değeri korunur, `clippy::excessive_precision` uyarısı giderilir).
- `crates/df-calib/src/compare.rs`: FX.3 kapsamındaki 6 MW.1 çapraz inceleme maddesi kodda ve birim testlerinde doğrulandı:
  1. `compare_waveform` tepe hizalaması zaman eksenini ölçeklemeden kaydırıyor (`t + Δt`), `scale = 1.0`, simülasyon FWHM değeri korunuyor (`waveform_peak_alignment_shifts_time_without_changing_fwhm`).
  2. Taban çizgisi gürültüsü tahmin edilemediğinde (`n < 4` veya `std <= 1e-12` / sonlu değil) `sigma = 1.0` yedek değeri kullanılmadan açık `Err(...)` döndürülüyor (`waveform_unestimable_baseline_noise_returns_explicit_error`).
  3. `NormalizationMode::LeastSquares` belge yorumu ve `compute_spectrum_norm` / `solve_weighted_least_squares_scale` + `compare_waveform` kodu raporlanan `χ²` ile birebir aynı ağırlıkları kullanıyor (`least_squares_normalization_uses_reported_chi2_weights`).
  4. `CombinedQuadrature` taşma terimine `u_over_sq` kullanıcı belirsizliği ekleniyor ve `LeastSquares` çözümüne dahil ediliyor (`combined_quadrature_overflow_includes_user_uncertainty`).
  5. `FWHM_FACTOR` tek kaynaktan (`df_core::peak::FWHM_FACTOR`) alınıyor (`fwhm_constant_is_consistent_from_df_core`).
  6. Gauss fiti yerine yedek tahmin kullanıldığında `Peak.method = DirectFallback`, `Peak.used_fallback = true` ve rapor çıktısında açıkça belirtiliyor (`peak_output_reports_gaussian_fit_vs_direct_fallback`).

## Doğrulama
- `cargo clippy` / `cargo test` / `verify_dfpub.py`: ÖLÇÜLMEDİ (çalışma kuralı gereği kabuk komutu çalıştırılmadı; orkestrator doğrulamayı sonraki adımda koşturacak).
