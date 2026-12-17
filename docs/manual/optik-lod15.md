# Optik LOD-1.5 — fizik modelleri, Davis LUT biçimi, sınırlar

Bu kılavuz `df-optics` LOD-1.5 motorunun arkasındaki fizik modeli,
`SurfaceFinish::LutDavis` için tasarlanan LUT dosya biçimi ve bilinçli olarak modellenmeyen
etkileri özetler. Yüzey modeli tablosu ve ortam listesi `optik.md`'de; benchmark sayıları
yakında yayımlanacak doğrulama makalesi(`t_optics_lod15`) ve not included in the public release (see scripts/fetch_and_calibrate.py).
Ölçülmemiş her şey "ÖLÇÜLMEDİ" olarak işaretlidir.

## 1. Fizik modelleri

Sürücü: `df_optics::sim::simulate` (`crates/df-optics/src/sim.rs`). Tek koşu deterministiktir
(`SimRequest::seed` aynı → aynı sonuç).

### 1.1 Foton doğuşu
- Konum: kristal kutusu içinde **homojen izotropik** (küçük kutu ≈ etkileşim hacmi yerine tüm
  hacim; gerçek scintillation olay dağılımı LOD-0'ın işidir, burası yalnız ışık taşıması).
- Yön: izotropik (cos θ düzgün).
- Dalga boyu: kristal tepe dalgaboyu etrafında Gauss (σ = 0.15 · λ_peak), 300–700 nm'ye kırpılır.
- Zaman: üstel dağılım, ortalama = kristal bozunma sabiti `scintillation_decay_time_ns`.
- Kristal nominal değerleri `df_optics::medium::common_media` içindedir (LYSO `n=1.82`, `L_abs=420 000 µm` [420 mm],
  `32 000 foton/MeV`, `τ=40 ns`; BGO `300 000 µm`, NaI(Tl) `300 000 µm`, EJ-200 `3 800 000 µm`).

### 1.2 Taşıma ve absorpsiyon
- **Beer–Lambert**: her adımda absorpsiyon serbest yolu üstel örneklenir
  ( `exponential_sample(rng, L_abs)` ), yol kristal yüzeyine ulaşmadan önce absorpsiyon olursa
  foton `absorbed` sayılır. LYSO için `L_abs = 420 000 µm → 420 mm` (önceki `500 µm` birim hatası düzeltildi).
- Yansıyan fotonların izlemesi `max_steps` (varsayılan 10 000) ile sınırlıdır; sınırı aşanlar
  `lost` olarak sayılır (grazing ışınlar 40 mm'lik kristalde uzun duvar-zıplaması yapabilir).

### 1.3 Yüzey etkileşimleri (`SurfaceInteractionCalculator`)
- **Polished**: Fresnel R_s/R_p ortalaması (polizedilmemiş ışık) + Snell kırılma + TIR.
   bulunan iki motor hatası (cos θ işareti, max/min Snell oranı) düzeltildi; t1 benchmark
  bunları kapalı formlarla doğruluyor (Snell 2.2e-16 rad, Fresnel ≤ 7.0e-4).
- **Ground { σ_α }**: UNIFIED modeli — speküler yansıma üzerine Gauss açı dağılımı (mikro-faset).
  σ_α ≈ 0.15 rad tipik ground yüzey; σ_α → 0 polished'a döner. Gerçek UNIFIED'nin Fresnel+kirilmeli
  dalı yoktur: tüm olay yansımadır (difüz yaklaşım).
- **Lambertian (Teflon)**: kosinus (cos θ) difüz yansıma; yansıma olasılığı 1'dir (absorpsiyon yok).
- **ESR { R }**: sabit olasılıkla speküler yansıma; kalan (1−R) kısmı **tam absorbe edilir**.
  Gerçek Vikuiti'nin açıya bağlı R(θ) eğrisi modellenmez.
- **LutDavis**: bkz. §2 — gerçek 91 açılı (`0°..90°`) açısal UC Davis LUT tablosu (`crates/df-optics/src/lut.rs`: `polished_esr_air`, `rough_esr_air`, `polished_teflon_air`, `rough_teflon_air` veya özel CSV); gelen açıya göre `R(θ_i)`, mikro-faset `σ(θ_i)` ve speküler/Lambertian ağırlığı interpolasyonla örnekler.
- Bozunuk (sıfır uzunluk / sonlu olmayan) giriş vektörleri NaN üretmek yerine absorbe edilir.
- **Paralellik (`rayon`):** `sim::simulate` ve `mesh_bvh::simulate_mesh` sabit bloklu `Rng::stream(seed, block)` yapısıyla çok çekirdekte bit-düzeyinde deterministik çalışır (~1,93M foton/s, 1M LYSO fotonu ~517 ms).

### 1.4 Dedektör yüzeyi (+Z kapağı)
- Yalnız **Fresnel** optics kullanılır (wrap finish uygulanmaz); `grease=true` optik silikon gres/reçine pencereye (`n₂ = min(1.50, n₁)`, Geant4 `optical_setup.hh` ile uyumlu) karşılık gelir, `grease=false` hava boşluğu (`n₂ = 1.0`) demektir.
- Kıran ışık PDE olasılığıyla `detected`, değilse `lost` sayılır. PDE tek skalerdir; dalga boyuna,
  açıya ve hücre yapısına bağlı değildir.
- Kristal içindeki geçiş zamanı `propagate` vakum transitini ekler, sürücü onu `(n−1)·vakum` kadar
  daha yavaşlatır → toplam transit n · (vakum). Yani medyan ışık hızı n·c ile modellenir; fakat
  `Photon::propagate` tek başına kullanılırsa yalnız vakum transit'i verir (CTR çalışması için
  `sim::simulate` kullanın).

### 1.5 Modellenen ve modellenmeyen etkiler (güncel durum)
| Etki | Durum | Not |
|---|---|---|
| Rayleigh saçılması | AKTİF (`mesh_bvh::simulate_mesh`) | Dipol faz fonksiyonu `1 + cos²θ`, `enable_rayleigh=true` |
| Dalga boyu dispersiyonu `n(λ)` | AKTİF (`mesh_bvh::simulate_mesh`) | Cauchy katsayısı `cauchy_b_nm2` (varsayılan `12 000 nm²`) |
| LutDavis 91° açısal tablo | AKTİF (`df_optics::lut`) | 4 gömülü profil + CSV yükleme (`theta_deg,reflectivity,sigma_rad,specular_weight`) |
| 3B üçgen mesh geometrileri | AKTİF (`df_optics::mesh_bvh`) | Median-split AABB BVH + Möller–Trumbore (`box`, `hex`, `cylinder`, `tapered`) |
| Spektral absorpsiyon/PDE(λ) | KISMİ | `n(λ)` ve Rayleigh aktif; kütle soğurması ve PDE şimdilik skaler |
| Manyetik alan, Çerenkov, sintilasyon foton üretimi | LOD-0/Geant4 | Optik motor yalnızca ışık taşımasını çözer |

## 2. Gerçek 91° UC Davis LUT biçimi (`crates/df-optics/src/lut.rs`)

`SurfaceFinish::LutDavis { lut_path }` artık Roncali & Cherry (2013) tabanlı gerçek 91-açılı (`0°..90°`) açısal yansıma/saçılma tablosunu (`DavisLut`) doğrudan uygular:
- **Gömülü profiller:** `polished_esr_air` (LYSO kritik açısı `33,3°` üzerinde TIR `R ≈ 0,998`, altında ESR `R ≈ 0,980`), `rough_esr_air`, `polished_teflon_air`, `rough_teflon_air`.
- **Özel CSV yükleme:** `lut_path` diskte mevcut bir CSV dosyası ise `theta_deg,reflectivity,sigma_rad,specular_weight` sütunları okunur, ara dereceler doğrusal enterpole edilir ve bellek önbelleğine alınır.
- **API & Python kullanımı:** `POST /api/optics` ve `POST /api/optics/compare` artık `geometry_shape` (`box | hex | cylinder | tapered`), `lut_profile` ve `enable_rayleigh` alanlarını kabul eder; Python SDK'da `detforge.simulate_mesh_optics(...)` ile doğrudan çağrılır.

## 3. API ve UI bağlantısı

- `df-server`: `POST /api/optics` (tek koşu) ve `POST /api/optics/compare` (5 finish karşılaştırma).
  Giriş sınırları `optics_api::validate`'da: `photons ≤ 1e6`, `half_sizes > 0`, `pde ∈ [0,1]`,
  `time_bins ∈ [1,1000]`, custom kristal `n ∈ [1,10]`.
- `crystal`: `lyso | bgo | nai | ej200 | custom`; `finish`: `polished | ground | teflon | esr | lut_davis`.
- UI sekmesi aynı uçları çağırır.

## 4. Örnek programlar

| Örnek | Komut | Ne gösterir |
|---|---|---|
| `lyso_lce_timing` | `cargo run --release -p df-optics --example lyso_lce_timing -- <foton_sayısı>` | 5 wrap finish için LCE, durum sayıları, ortalama varış zamanı ve ASCII varış-zamanı histogramı (LYSO 3×3×20 mm, seed 42; varsayılan 20 000 foton) |
| `lyso_photon_propagation` | `cargo run -p df-optics --example lyso_photon_propagation` | Tek foton: propagate, absorpsiyon kontrolü, air→LYSO Fresnel etkileşimi |
| `probe_fresnel` | `cargo run -p df-optics --example probe_fresnel` | Kritik açı + Fresnel eşiği görsel doğrulaması |

## 5. Benchmark durumu (`t_optics_lod15`)

Kaynak: not included in the public release (see scripts/fetch_and_calibrate.py) (`cargo test -p df-optics --test t_optics_lod15_benchmark`)
ve yakında yayımlanacak doğrulama makalesi:

| Alt Test | Durum | Ölçülen Sonuç (Kabul Ölçütü) |
|---|---|---|
| `t1` Analitik kapalı formlar | **PASS** | Snell maks açı hatası `2.22e-16 rad`; Fresnel `R` maks `\|Δ\| 6.96e-4` (`≤ 0.01`); Beer–Lambert sağkalım maks `\|Δ\| 3.34e-4` (`≤ 0.005`); Lambertian kaçış konisi `\|Δ\| 1.33e-3` (`≤ 0.005`); ortalama `\|cos θ\|` `\|Δ\| 8.38e-5` (`≤ 0.01`) |
| `t2` Geant4 11.2.2 optik LCE & varış zamanı | **PASS** | `df-g4-runner` optik referans (`3×3×20 mm³` LYSO:Ce, `84 255` foton) vs LOD-1.5: LCE `0.3449` vs `0.3266` (`|Δ| = 0.0183`), ortalama varış `41.06 ns` vs `41.51 ns` (`%1.08 ≤ %5`) |
| `t3` İşlem hızı (throughput) | **PASS** | `7.25e6 foton/s` (`200 000` foton / `0.0276 s`, ölçüt `≥ 1e5 foton/s`); Geant4 optik hızı `19 800 foton/s` (**`366×`** hızlanma) |
