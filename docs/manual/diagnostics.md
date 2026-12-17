# Fizik denetimi: eşikler

`df-orchestrator::diagnostics::evaluate_physics_diagnostics` her çalışmanın sonunda altı denetim yapar. Her denetim
OK, Uyarı (Warning) ya da Kritik (Critical) verir. Aşağıdaki sınırların iki yanı `diagnostics_thresholds_match_documentation`
testinde denenir (benchmark r, not included in the public release (see scripts/fetch_and_calibrate.py)). "Konvansiyon" fiziksel bir sınır
değil, pratik kural demektir.

| # | Kod | Büyüklük | OK | Uyarı | Kritik | Dayanak |
|---|-----|----------|----|-------|--------|---------|
| 1 | `bias_mismatch` (PMT) | \|V_bias\| | 200–2500 V ve `nominal_hv_v`'nin ±%35'i içinde | 200–2500 V, nominalden %35'ten fazla uzak | < 200 V ya da > 2500 V | Konvansiyon: 200 V altı SiPM aralığı, dinot kazancı çöker; 2500 V üstü tipik PMT sınırlarının dışında |
| 1 | `bias_mismatch` (SiPM) | V_ov = \|V_bias\| − `breakdown_v` | 0.05 < V_ov ≤ 10 V | V_ov > 10 V (ve \|V_bias\| ≤ 120 V) | V_ov ≤ 0.05 V ya da \|V_bias\| > 120 V | Kırılma altında Geiger kazancı yok; 10 V üstü tipik veri sayfalarının dışında; 120 V üstü PMT aralığı |
| 2 | `rail_clipping` | Çıkış rayında kırpılan olay oranı | < %1 | %1–10 | ≥ %10 | Konvansiyon: kırpılan olay genlik bilgisini kaybeder |
| 3 | `sipm_saturation` | Doluluk o = p95 ateşlenen hücre / mikrohücre | < %10 | %10–40 | ≥ %40 | Sonlu mikrohücre yanıtı N_fired = N_cells (1 − e^(−N_pe/N_cells)); yük açığı 1 − o/(−ln(1 − o)): %10'da %5.1, %40'ta %21.7 |
| 4 | `pileup_deadtime` (kaynak hızı var) | Ölü zaman kaybı, üst üste binme olasılığı | kayıp < %5, binme < %3 | kayıp %5–25 ya da binme %3–15 | kayıp ≥ %25, binme ≥ %15 ya da tepe noktasını aşmış paralize sayaç | Konvansiyon; kayıp ve binme ölü zaman modelinden (benchmark i) |
| 4 | `pileup_deadtime` (kaynak hızı yok) | Karanlık sayım binmesi 1 − e^(−R τ_d), τ_d = 3·max(sintilatör sönümü, sensör düşüşü, TIA τ) | < %2 | %2–10 | ≥ %10 | Şekillendirme süresi içinde karanlık darbe gelme olasılığı (Poisson) |
| 5 | `noise_snr` | Fotopik ortalaması / taban çizgisi RMS | ≥ 15 | 5–15 | < 5 (ya da pik yok) | Konvansiyon; 5 Rose algılanabilirlik ölçütü |
| 6 | `spectral_overlap` | Spektral ortalamalı QE/PDE | ≥ 0.15 | 0.08–0.15 | < 0.08 | Konvansiyon: bu değerlerin altında çözünürlüğü foton istatistiği belirler |

Kodda `>=` kullanılan sınırlarda tam sınır değeri kötü olan seviyeye düşer: örneğin kırpılma tam %10 ise Kritik,
SNR tam 5 ise Uyarı verir.

## Tomografide momentum kaybı

Müon tomografisi raporu `estimated_momentum_loss_pct` alanını taşır. Tahmini kayıp %20'yi (`MOMENTUM_LOSS_WARN_FRACTION`)
aşarsa `warnings` listesine uyarı ekler. Tahmin sabit, minimum iyonlaştırıcı durdurma gücünü kullanır (PDG Atomic and
Nuclear Properties). Bu bir alt sınırdır: Geant4'e (benchmark n koşuları) göre %4–23 düşük okur. Uyarı bayrağı 60
noktanın hepsinde Geant4 ile aynıdır. Kayıp %20'nin üstündeyken giriş momentumuyla hesaplanan Highland θ₀ %13–18
küçük kalır (benchmark n).

## Çalışan örnek, benchmark durumu (`r`) ve sınırlar

- **Çalışan örnek ve test:** Her `df-studio run` çalışmasının JSON çıktısında (`diagnostics`) ve arayüz alt durum çubuğunda otomatik çalışır; sınır doğrulama testi: `cargo test -p df-orchestrator diagnostics_thresholds_match_documentation`.
- Doğrulama sonuçları yakında yayımlanacak doğrulama makalesinde raporlanacaktır.
- **Sınırlar:** Tablo maddelerinin çoğu fiziksel mutlak sınır değil, deneysel/pratik konvansiyondur; gerçek dedektör donanımı üzerinde eşik kalibrasyonu **ÖLÇÜLMEDİ**. Momentum kaybı tahmini sabit MIP durdurma gücü kullandığı için yüksek enerjili ışınımsal kayıpları ve enerjiye bağlı Bethe–Bloch artışını içermez (alt sınır).
