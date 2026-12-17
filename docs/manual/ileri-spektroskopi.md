# İleri Gama Spektroskopisi & ANSI N42.42 — `df-spectro`

> Çalışan örnek: `cargo run -p df-spectro --example n42_nuclide_id` (hızlı benchmark koşusu için `--release`).
> Sunucu API'si: `POST /api/spectro` (`df-server`, varsayılan port `8787`, `--port` ile değiştirilebilir). UI sekmesi: **İleri Spektroskopi & N42.42**.
> Validation against published open detector data is in progress; results will be reported in an upcoming paper.

`df-spectro`, Geant4 veya harici kütüphane gerektirmeden deterministik (`df_core::Rng`, Xoshiro256** + SplitMix64) gama spektrumu analizi, pik bulma/uyum, Bayesçi izotop tanıma, ortam doz eşdeğeri `H*(10)`, Currie MDA ve çift yönlü ANSI N42.42 XML alışverişi sunan ileri spektroskopi motorudur.

## 1. API sözleşmesi (`POST /api/spectro`)

Dört çalışma modu vardır (alan `mode`, eksik alanlar `SpectroRequest::default()` ile doldurulur):

| Mod | Motor | Girdi | Çıktı |
|---|---|---|---|
| `analyze` | `df_spectro` (`synth_spectrum` / kullanıcı `counts`, `savgol_coeffs`, `find_peaks`, yerel `fit_multipeak`, `identify`, `false_alarm`, `currie_mda`, `ambient_dose_rate_h10`, `export_n4242`) | `isotopes[]` veya `counts[]`, `n_channels`, `kev_per_channel`, `e_offset_kev`, `fwhm_a`, `fwhm_b`, `total_peak_counts`, `background_counts`, `compton_counts`, `seed`, `sg_half`, `min_separation`, `min_prominence`, `energy_tol_kev`, `missed_penalty`, `min_strong_intensity`, `false_alarm_threshold`, `fit_hypermet`, `efficiency`, `live_time_s`, `detector_area_cm2`, `source_label` | Ham ve SG-düzgünleştirilmiş spektrum, yerel Hypermet EMG uyumlu pikler (`energy_kev`, `area`, `fwhm_kev`, `tau_kev`, Compton kenarı, geri saçılma), 11 izotop için Bayes sonsal olasılıkları + `false_alarm`, 11 izotopluk Currie MDA tablosu, yaklaşık `H*(10)` doz hızı ve kanonik `n4242_xml` |
| `n42_import` | `df_spectro::import_n4242` + `export_n4242` | `xml` (UTF-8 ANSI N42.42 XML metni) | Ayrıştırılmış `document` (`source`, `identifications[]`, `h10_svh`, `mda_bq`), `canonical_xml` ve `roundtrip_ok` bayrağı |
| `n42_export` | `df_spectro::export_n4242` + `import_n4242` | `document` (`source`, `identifications[]`, `h10_svh`, `mda_bq`) | Kanonik ANSI N42.42-tarzı `xml` ve `roundtrip_ok` doğrulama bayrağı |
| `currie_mda` | `df_spectro::currie_lc`, `currie_ld`, `currie_ld_paired`, `currie_mda` | `isotopes[]` (boşsa 11 izotopun tamamı), `efficiency`, `live_time_s`, `roi_background_counts`, isteğe bağlı `paired_blank_counts` | Her izotopun birincil γ çizgisi için `lc_counts`, `ld_counts`, `mda_bq` (`paired: bool`) |

### Kodda zorlanan girdi sınırları (`crates/df-server/src/spectro_api.rs`)

- Bozuk JSON gövdesi HTTP `400`, sınır dışı veya sonlu olmayan (`NaN`/`Inf`) alanlar ve bozuk N42.42 XML HTTP `422` (`df_core::error_body`) döner; sunucu panik vermez.
- `analyze`: `n_channels` (veya `counts.len()`) `∈ 64..=4 096`, `counts[i] ∈ [0, 1e9]`, `isotopes` tümü `LIBRARY` içinde (`≤ 11`; belirtilmezse varsayılan `["Cs-137", "Co-60"]`, boş liste `[]` yalnız arka plan), `kev_per_channel ∈ (0, 100]`, `e_offset_kev ∈ [-1 000, 1 000]`, `fwhm_a ∈ [0, 10 000]`, `fwhm_b ∈ [0, 100]` (`fwhm_a + fwhm_b > 0`), `total_peak_counts / background_counts ∈ [0, 1e9]`, `compton_counts ∈ [0, 100 000]`, `sg_half ∈ 2..=64` (`2·sg_half + 1 ≤ n_channels`), `min_separation ∈ 1..=512`, `min_prominence ∈ [0, 1e9]`, `energy_tol_kev ∈ (0, 100]`, `missed_penalty ∈ [0, 50]`, `min_strong_intensity ∈ [0, 1]`, `false_alarm_threshold ∈ (0, 1]`, `efficiency ∈ (0, 1]`, `live_time_s ∈ (0, 1e8]`, `detector_area_cm2 ∈ (0, 1e6]`, `source_label.len() ≤ 256`. Yerel Hypermet EMG uyumu en güçlü 8 pikle (`MAX_FIT_PEAKS = 8`, `±6σ` pencere, en çok 50 LM yinelemesi) sınırlıdır.
- `n42_import`: `xml` boş olamaz ve `≤ 1 000 000` bayt (`MAX_XML_BYTES`); eksik kök/kapanış etiketi, bozuk sayısal değer (`NaN`/`Inf`) veya beklenmeyen yapı HTTP `422` ile reddedilir.
- `n42_export`: `identifications.len() ≤ 100`, izotop başına `lines.len() ≤ 200`, `posterior ∈ [0, 1]`, `energy_kev > 0`, `area ≥ 0`, `intensity ∈ [0, 10]`, `h10_svh ≥ 0`, `mda_bq ≥ 0`.
- `currie_mda`: `efficiency ∈ (0, 1]`, `live_time_s ∈ (0, 1e8]`, `roi_background_counts ∈ [0, 1e9]`, `paired_blank_counts ∈ [0, 1e9]`, `isotopes.len() ≤ 11` (belirtilmez veya boş bırakılırsa 11 izotopun tamamı).

## 2. UI sekmesi (**İleri Spektroskopi & N42.42**)

- **Etkileşimli pik etiketleme:** Sol grafikte ham spektrum, Savitzky–Golay düzgünleştirilmiş eğri, algılanan pik işaretçileri ve seçili pik için Compton kenarı (`CE`) / geri saçılma (`BS`) çizgileri çizilir. Grafik üzerine veya pik tablosundaki herhangi bir satıra tıklandığında ilgili pik seçilir; kütüphanedeki 11 izotoptan biri (`Am-241`, `Cs-137`, `Ba-133`, `K-40`, `Na-22`, `Co-60`, `Eu-152`, `U-235`, `U-238`, `Th-232`, `Ra-226`) veya serbest özel etiket atanabilir. Özel etiketler hem spektrum grafiğini hem de dışa aktarılan ANSI N42.42 XML belgesini günceller.
- **İzotop güven çubukları:** Sağ grafikte 11 izotopun Bayes sonsal olasılıkları yatay çubuklar halinde, `%50` yanlış-alarm eşik çizgisi ve eşleşen/eksik güçlü çizgi sayılarıyla birlikte gösterilir. Üstteki alarm şeridi güvenilir tanıma ile yalnız arka plan / yanlış alarm durumunu ayırır.
- **N42.42 yükle / indir & XML doğrulama:** **↑ N42.42 Yükle** ile yerel `.n42`/`.xml` dosyası seçilip `mode: "n42_import"` üzerinden ayrıştırılır; **XML Doğrula** metin kutusundaki düzenlenmiş XML'i doğrular ve gidiş-dönüş (`roundtrip_ok`) durumunu gösterir; **↓ N42.42 İndir** geçerli tanıma/doz/MDA ve özel pik etiketlerini `mode: "n42_export"` üzerinden `.n42` dosyası olarak indirir.
- **Currie MDA tablosu & dışa aktarma:** 11 izotopun birincil γ çizgisi için yerel kenar-bant arka plan tahmini `B`, kritik düzey `L_C = 1.645√(2B)`, algılama sınırı `L_D = 2.71 + 4.65√B`, `MDA [Bq]` ve tespit durumu tablo halinde sunulur. Doğrusal/Log ölçek geçişi, **PNG** ve **CSV** dışa aktarma ile tam TR/EN dil desteği (`crates/df-server/tests/ui_i18n.rs`) bulunur.

## 3. Çalışan örnek ve benchmark durumu (`z_spectro_nuclide_id`)

Örnek `crates/df-spectro/examples/n42_nuclide_id.rs`, not included in the public release (see scripts/fetch_and_calibrate.py) içinde sonuçlar görülmeden önce sabitlenmiş kabul ölçütlerine karşı `result.json` üretir (ölçütler gevşetilmez):

```bash
cargo run -p df-spectro --example n42_nuclide_id
```

Kaynak: not included in the public release (see scripts/fetch_and_calibrate.py) (`seed_base = 20261213`, yakında yayımlanacak doğrulama makalesi:

| Alt Test | Durum | Ölçülen Sonuç | Kabul Ölçütü |
|---|---|---|---|
| `z1` Düşük sayımlı izotop tanıma duyarlılığı (6 izotop × 40 deneme = 240; `4 000` pik / `4 000` arka plan sayımı: Cs-137 40/40, Co-60 40/40, Am-241 40/40, K-40 40/40, Ba-133 36/40, Na-22 40/40) | **PASS** | `236 / 240 = 0.9833` (`%98.33`) | `≥ 0.95` |
| `z1` Düşük sayımlı yanlış-pozitif oranı | **PASS** | `0.0000` (0 güvenilir FP) | `≤ 0.02` |
| `z2` Çoklu kaynak (Co-60 + Cs-137 + Eu-152, `4×10⁵` pik) örtüşen pik alanları maks göreli hata (661.7 keV `%0.066`, 1173.2 keV `%0.112`, 1332.5 keV `%0.559`) | **PASS** | `0.00559` (`%0.559`) | `≤ 0.03` |
| `z3` ANSI N42.42 dışa/içe aktarma gidiş-dönüş özdeşliği | **PASS** | `true` (birebir eşit) | `true` |
| `z3` Bozuk N42.42 XML reddi (5 kasıtlı hatalı girdi) | **PASS** | `5 / 5` reddedildi (`true`) | `true` |

## 4. Bilinen sınırlar ve dürüst modelleme notları

- **11 izotopluk yerleşik kütüphane:** `df_spectro::LIBRARY` sabit 11 gama yayıcı izotop (`Am-241`, `Cs-137`, `Ba-133`, `K-40`, `Na-22`, `Co-60`, `Eu-152`, `U-235`, `U-238`, `Th-232`, `Ra-226`) içerir; X-ışını kaçış pikleri, toplam (sum) pikler ve kısa ömürlü bozunma zinciri dengesizlikleri ayrı modellenmez.
- **Bağımsız (naive) Bayes izotop puanlaması:** `df_spectro::identify` her izotopu bağımsız hipotez olarak puanlar ve sonsalları normalize eder; çoklu karışım senaryolarında (ör. Cs-137 + Co-60) toplam sonsal olasılık izotoplar arasında paylaşılır, ortak çoklu-izotop dekonvolüsyonu (NNLS/MLEM kütüphane ayrıştırma) henüz yoktur.
- **Sentetik spektrum ve yaklaşık `H*(10)`:** `analyze` modundaki sentetik spektrum Poisson fotopik + tek-saçılmalı Klein–Nishina Compton sürekliliği + düz arka plan kullanır. Ortam doz hızı `H*(10)`, ICRP-74 katsayılarına dayalı noktasal akı yaklaşımıdır (`alan / (ε · t · A_det)`); gerçek dedektör açısal yanıtı ve tam enerji verim eğrisi `ε(E)` saha kalibrasyonu gerektirir.
- **ANSI N42.42 kapsamı:** `df_spectro::n4242` okunabilir bir N42.42-tarzı alt kümeyi (`<N42_42_Spectra>`, `<IsotopeIdentification>`, `<GammaLine>`, `<AmbientDose>`, `<CurrieMda>`) sıfır bağımlılıkla destekler; tam N42.42-2011 XSD şema doğrulaması, kanal dizisi sıkıştırma (`ZeroCompressed`) ve çoklu-dedektör ölçümleri kapsam dışıdır.
- **Gerçek deneysel gama spektrumları:** `z_spectro_nuclide_id` sentetik benchmark tüm ölçütlerden geçti; ancak gerçek HPGe / NaI(Tl) / LaBr₃ deneysel spektrumları ve saha `.n42` dosyalarıyla karşılaştırmalı doğrulama henüz **ÖLÇÜLMEDİ**.
