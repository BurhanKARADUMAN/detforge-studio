# Nötron Taşınımı ve Darbe Şekli Ayırımı (PSD) — `df-neutron`

> Çalışan örnek: `cargo run -p df-neutron --example ej309_psd_fom` (hızlı benchmark koşusu için `--release`).
> Sunucu API'si: `POST /api/neutron` (`df-server`, varsayılan port `8787`, `--port` ile değiştirilebilir). UI sekmesi: **Nötron & PSD**.
> Validation against published open detector data is in progress; results will be reported in an upcoming paper.

`df-neutron`, Geant4 gerektirmeden deterministik (`df_core::Rng`, Xoshiro256** + SplitMix64) nötron moderasyonu, elastik geri tepme kinematiği, yakalama tesir kesitleri ve darbe şekli ayırımı (PSD) motorudur.

## 1. API sözleşmesi (`POST /api/neutron`)

Üç çalışma modu vardır (alan `mode`, eksik alanlar `NeutronRequest::default()` ile doldurulur):

| Mod | Motor | Girdi | Çıktı |
|---|---|---|---|
| `psd_density` | `df_neutron::psd` (`EJ309_PARAMS` vs `CLYC_PARAMS`) | `events`, `noise_sigma`, `e_min_mev`, `e_max_mev`, `e_bins`, `ratio_bins`, `seed` | 2B `Q_tail/Q_total` vs enerji [MeV] histogramı (`neutron`, `gamma`), sınıf ortalamaları/σ ve `separation_fom` |
| `fom` | `df_neutron::psd::separation_fom` | `neutron_values[]`, `gamma_values[]` | `FoM = \|μ_n − μ_g\| / (FWHM_n + FWHM_g)`, her sınıf için `count`, `mean`, `std`, `fwhm` (`<2` sonlu değer veya sıfır FWHM durumunda `fom: null`) |
| `moderator_scan` | `df_neutron::moderation` + `df_neutron::simulation` | `material` (`hdpe\|su\|grafit\|custom`), `sigma_s`, `sigma_a`, `d_min_cm`, `d_max_cm`, `d_points`, `e0_mev`, `seed` | Kalınlık taraması: `thermal_flux`, `diffusion_length_cm`, `fermi_age_cm2`, `mc_mean_energy_mev`, `analytic_mean_energy_mev`, `mc_rel_err` |

### Kodda zorlanan girdi sınırları (`crates/df-server/src/neutron_api.rs`)

- Bozuk JSON gövdesi HTTP `400`, sınır dışı veya sonlu olmayan (`NaN`/`Inf`) parametreler HTTP `422` (`df_core::error_body`) döner; sunucu panik vermez.
- `psd_density`: `events ∈ 1..=20 000`, `noise_sigma ∈ [0, 1]`, `0 < e_min_mev < e_max_mev ≤ 1 000` MeV, `e_bins ∈ 4..=256`, `ratio_bins ∈ 4..=256`.
- `fom`: `neutron_values.len() ≤ 100 000`, `gamma_values.len() ≤ 100 000` (sonlu olmayan değerler elenir).
- `moderator_scan`: `material ∈ {hdpe, su, grafit, custom}`, `custom` için `sigma_s ∈ (0, 10]` cm⁻¹ ve `sigma_a ∈ [0, 10]` cm⁻¹, `0 ≤ d_min_cm < d_max_cm ≤ 500` cm, `d_points ∈ 2..=200`, `e0_mev ∈ (0, 100]` MeV.

## 2. UI sekmesi (**Nötron & PSD**)

- **2B PSD Yoğunluk Haritası (`psd_density`)**: Sol grafikte `Q_tail/Q_total` vs enerji [MeV] 2B yoğunluk haritası (nötron camgöbeği, gama kehribar); sağ grafikte 1B `Q_tail/Q_total` projeksiyonu; üstte FoM ve sınıf istatistik kartları.
- **FoM Hesaplayıcı (`fom`)**: Kullanıcı nötron ve gama `Q_tail/Q_total` dizilerini virgül/boşluk/satır sonu ile yapıştırabilir veya tek tıkla örnek EJ-309 / CLYC dizisini yükleyebilir; sol grafik histogram, sağ grafik Gauss yaklaşımı (`μ ± FWHM/2`) ve FoM çizer.
- **Moderatör Kalınlık Tarayıcı (`moderator_scan`)**: HDPE, Su (H₂O), Grafit veya Özel (`Σ_s`, `Σ_a`) seçimiyle kalınlık taraması; sol grafikte termal akı `Φ(d)` + Fermi yaşı `τ_F(d)`, sağ grafikte MC ortalama nötron enerjisi vs analitik `E₀·exp(−Σ_s·d/2)`.
- **Dışa aktarma & dil**: **PNG** ve **CSV** dışa aktarma; tam TR/EN arayüz çevirisi (`crates/df-server/tests/ui_i18n.rs`).

## 3. Çalışan örnek ve benchmark durumu (`y_neutron_psd`)

Örnek `crates/df-neutron/examples/ej309_psd_fom.rs`, not included in the public release (see scripts/fetch_and_calibrate.py) içinde sonuçlar görülmeden önce sabitlenmiş ölçütlere karşı `result.json` üretir (ölçütler gevşetilmez):

```bash
cargo run -p df-neutron --example ej309_psd_fom
```

Kaynak: not included in the public release (see scripts/fetch_and_calibrate.py) (yakında yayımlanacak doğrulama makalesi:

| Alt Test | Durum | Ölçülen Sonuç | Kabul Ölçütü |
|---|---|---|---|
| `y1` Moderatör termalizasyon eğrisi (`E₀ = 1 MeV`, `200 000` zincir, `k = 1..12`) | **PASS** | Maks göreli hata `0.01272` (`%1.27`) | `≤ 0.05` |
| `y1` Bonner küresi tepki fonksiyonu (`2"–12"` HDPE analitik yaş-difüzyon) | **PASS** (analitik) | Tepe enerjisi monoton `0.045 → 3.305 MeV`, çıplak termal/`1 MeV` oranı `6286.9` (deneysel MCNP/saha kalibrasyonu kapsam dışı) | Monoton artan tepe enerjisi, `2" ≤ 0.05`, `12" ≥ 1.0 MeV` |
| `y2` PSD FoM en düşük küme değeri (`8 × 4 000` olay/sınıf, `σ = 0.05`) | **PASS** | Min batch FoM `6.205` | `≥ 2.0` |
| `y2` PSD FoM küme-arası göreli std | **PASS** | `0.01160` (`%1.16`) | `≤ 0.10` |
| `y2` Gama→Nötron ve Nötron→Gama sızıntısı (`field::separate`) | **PASS** | `0.0` / `0.0` | `≤ 1e-3` |
| `y3` Hızlı nötron ToF göreli FWHM (`5 MeV`, `10 m`, `1 ns` TDC, `0.1 ns` jitter) | **PASS** | `0.000341` (`%0.034`) | `≤ 0.01` |
| `y3` Hızlı nötron ToF ortalama enerji geri kazanım göreli hatası | **PASS** | `0.001062` (`%0.106`) | `≤ 0.01` |

## 4. Bilinen sınırlar ve dürüst modelleme notları

- **Düz enerji spektrumu (`psd_density`):** Olay enerjileri `[e_min_mev, e_max_mev]` aralığında tekdüze örneklenir; bu bir fiziksel Cf-252 / AmBe kaynak spektrumu değil, enerjiye bağlı bant genişlemesini görmek için yer tutucu dağılımdır.
- **Doğrusal genlik ve mutlak gürültü:** Sentetik iz genliği `E / 1 MeV` ile doğrusal ölçeklenir, Gauss gürültüsü `noise_sigma` mutlak birimdedir; düşük enerjide `Q_tail/Q_total` bandı bu nedenle genişler.
- **Moderatör tarayıcı MC:** Her zincirde `k ~ Poisson(Σ_s·d)` eş-kütleli izotropik elastik saçılma (`E_next = E·(1 + cos θ)/2`) simüle edilir; analitik ortalama `E₀·exp(−Σ_s·d/2)` ile kıyaslanır. Çok-izotoplu esnek/esnek-olmayan taşıma (ENDF/B kesit kütüphanesi) yoktur.
- **Nükleer sabitler:** `MODERATORS` (HDPE/su/grafit) ve yakalama tesir kesitleri (`³He`, `⁶Li`, `¹⁰B`, `CLYC`, `EJ-309`) literatür yaklaşımlı sabitlerdir; `clyc` ve `ej309` yakalama girişleri API uyumluluğu için etkin yer tutucudur.
- **Deneysel Bonner kalibrasyonu ve gerçek dalga formları:** `df_neutron::moderation::bonner_sphere_response` analitik yaş-difüzyon çekirdeğidir; deneysel MCNP/saha Bonner küresi kalibrasyonu ve gerçek deneysel EJ-309 / CLYC sayısallaştırıcı dalga formlarına karşı FoM doğrulaması **ÖLÇÜLMEDİ**.
