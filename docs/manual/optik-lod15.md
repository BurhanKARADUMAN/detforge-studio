# Optik LOD-1.5 — fizik modelleri, Analitik LUT ve Geant4 RealSurface 2.2 DAVIS LUT

Bu kılavuz `df-optics` LOD-1.5 motorunun fizik modellerini, analitik açısal LUT tabloları ile
gerçek Geant4 RealSurface 2.2 DAVIS LUT okuyucusu arasındaki ayrımı ve model sınırlarını özetler.

## 1. Fizik modelleri

Sürücü: `df_optics::sim::simulate_checked` (`crates/df-optics/src/sim.rs`). Tek koşu sabit bloklu
`Rng::stream(seed, block)` ile çok çekirdekte deterministiktir.

### 1.1 Foton doğuşu ve taşıma
- Konum: kristal kutusu içinde düzgün (veya `emission_pos_mm` ile noktasal), yön izotropik.
- Dalga boyu: kristal tepe dalgaboyu etrafında Gauss (`σ = 0.15 · λ_peak`, 300–700 nm).
- Zaman: üstel dağılım (`τ = scintillation_decay_time_ns`), kristal içi hız `c / n`.
- **Beer–Lambert**: her adımda üstel soğurma yolu (`LYSO:Ce` için `L_abs = 420 mm`).
- **Foton korunumu**: `detected + absorbed + escaped + lost == emitted` tam olarak sağlanır;
  `lost` ayrıca `pde_missed` (dedektör yüzünden geçip PDE testini geçemeyenler),
  `step_limit_lost` (`max_steps = 10 000` sınırına takılanlar; varsayılan Teflon kurulumunda `%0,00`)
  ve `dead_gap_hits` olarak ayrıştırılır.

### 1.2 Yüzey etkileşimleri (`SurfaceInteractionCalculator`)
- **Polished**: Polarsız Fresnel `R_s/R_p` ortalaması + Snell kırılması + TIR.
- **Ground (`sigma_alpha_rad`)**: UNIFIED mikro-faset normali örneklemesi + mikro-fasette Fresnel/TIR/kırılma.
- **Lambertian (`teflon`)**: Kristal içine doğru kosinüs ağırlıklı difüz yansıma.
- **ESR (`reflectivity`)**: Yapılandırılabilir yansıtıcılıklı speküler ayna (kalan `1 - R` soğurulur).
- **AnalyticLut (`analytic_lut`)**: Paketle gelen **analitik** Fresnel/PTFE açısal CSV tabloları
  (`library/optics/analytic_polished_esr.csv`, `library/optics/analytic_rough_teflon.csv` veya
  özel CSV: `theta_deg,reflectivity,transmit_prob,lambertian_fraction,microfacet_sigma_rad`).
  `analytic_rough_teflon`, PTFE arka yansıması için açık bir Lambertian difüz bileşeni içerir.
  Bu tablolar **gerçek UC Davis ölçüm verisi değildir**. Eski `lut_davis` / `davis_*` adları
  geriye dönük uyumluluk için uyarı vererek çalışmaya devam eder.
- **RealSurfaceDavis (`realsurface_davis`)**: Gerçek **Geant4 RealSurface 2.2 DAVIS LUT** okuyucusu
  (`crates/df-optics/src/realsurface.rs`). Hem `*_LUTR.z` (90 açılık yansıtıcılık olasılığı) hem de
  `*_LUT.z` (`91 × 20 000` yansıma `(azimuth, elevation)` yön dağılımı) dosyalarını Geant4
  `G4OpBoundaryProcess::DielectricLUTDAVIS()` ile birebir aynı biçimde okur ve örnekler.
  - Veri seti (`~126 MB`, Geant4 Software License) repoda dağıtılmaz: `python scripts/fetch_realsurface.py`
    komutuyla SHA-256/MD5 doğrulamalı olarak indirilir veya `G4REALSURFACEDATA` / `DF_REALSURFACE_DIR`
    ortam değişkeniyle gösterilir. Veri yoksa açık hata döner; **sessizce analitik tabloya düşmez**.
  - **Kapsam:** DAVIS LUT tabloları yalnızca **LSO/LYSO** (`n = 1.82`) yüzeyleri içindir. Başka
    bir kristal seçildiğinde motor açık uyarı üretir.

### 1.3 Dedektör yüzeyi (+Z kapağı)
- Fresnel optiği kullanılır: `grease = true` için `n₂ = min(1.50, n₁)`, `grease = false` için hava (`n₂ = 1.0`).
- Kırılan foton `pde` olasılığıyla `detected`, aksi hâlde `lost` (`pde_missed`) sayılır.
- İsteğe bağlı `sipm_array` (`[nx, ny]`) ile çoklu-SiPM ışık paylaşımı, ölü boşluk kaybı ve Anger CoG hesaplanır.

## 2. API ve UI bağlantısı
- `POST /api/optics` ve `POST /api/optics/compare` (`crates/df-server/src/optics_api.rs`).
- `finish`: `polished | ground | teflon | esr | analytic_lut | realsurface_davis` (eski `lut_davis` uyarı ile kabul edilir).
- `lut_profile`: `analytic_polished_esr`, `analytic_rough_teflon`, `builtin`, veya RealSurface 2.2 yüzey adları (`PolishedESR`, `RoughTeflon`, `PolishedTeflon`, `RoughESR`, `PolishedESRGrease`, `RoughESRGrease`, `Polished`, `Rough`).
