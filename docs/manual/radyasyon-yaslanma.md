# Radyasyon Hasarı & Yaşlanma — `df-radiation`

> Çalışan örnek: `cargo run -p df-radiation --example aging_5yr_lyso_sipm`.
> Sunucu API'si: `POST /api/radiation` (`crates/df-server/src/radiation_api.rs`).
> UI sekmesi: **Radyasyon & Yaşlanma** (`data-tab="radiation"`).
> Validation against published open detector data is in progress; results will be reported in an upcoming paper.

`df-radiation`, SiPM yer değiştirme hasarı (NIEL + Arrhenius ısıl tavlama) ile sintilatör kristal kararmasını (renk merkezi soğurması + çift üstel toparlanma + `df-optics` yaşlanmış ortam bağlaması) tek zaman çizgisinde birleştirir.

## Fizik modeli

1. **NIEL ölçekleme (`df_radiation::niel`):** Her parçacık akısı 1 MeV nötron eşdeğer akısına dönüştürülür:
   `Φ_eq = Φ · κ(parçacık)` (`neutron1mev = 1.0`, `gamma = 0.0` varsayılan; `proton`/`electron` varsayılan `1.0` yer tutucudur / ÖLÇÜLMEDİ).
2. **SiPM hasarı & Arrhenius tavlama (`damage`, `annealing`):**
   - Etkin akı birikimi parçalı-sabit adımlar üzerinde tam ODE ile çözülür:
     `dΦ_eff/dt = r(t) − Φ_eff / τ(T)`, `τ(T) = τ₀ · exp(E_a / (k_B · T))`.
   - Karanlık sayım artışı: `ΔDCR(T) = α_ref · 2^((T − T_ref)/T₂) · Φ_eff · V_eff`.
   - Kırılım kayması `ΔV_bd = k_vbd · Φ_eff` ve PDE kaybı `PDE/PDE₀ = exp(−c · Φ_eff)`.
3. **Sintilatör kararması & toparlanma (`scintillator`):**
   - Etkin doz `D_eff(t)` ısıl (Arrhenius ivmeli `τ_th(T)`) ve optik ağartma (`τ_opt`) kanallarıyla parçalı-sabit ODE üzerinden bütünlenir.
   - İndüklenen soğurma `Δμ_ind(λ, D_eff) = σ_peak · exp(−(λ − λ_peak)² / (2 · w²)) · D_eff` [1/cm] ve ışık verimi oranı `LY/LY₀ = exp(−k_LY · D_eff)`.
   - `aged_medium(&medium, D_eff, 0)` yeni soğurma uzunluğu `1 / (μ₀ + 10⁻⁴ · Δμ_peak)` [µm] ile `df_optics::Medium` üretir; birleşik algılanan foto-elektron oranı `N_pe/N_pe,0 = (LY/LY₀) · exp(−Δμ_ind · L_yol) · (PDE/PDE₀)` üzerinden LOD-0 enerji çözünürlüğü (FWHM %) ve zamanlama çözünürlüğü (CTR ps) `1 / √(N_pe/N_pe,0)` ile ölçeklenir.
4. **Ömür sonu (EOL) eşik uyarısı:** Zaman serisi boyunca `DCR > max_dcr_hz`, `LCE/LCE₀ < min_lce_ratio`, `FWHM > max_energy_res_fwhm_pct` ve `CTR > max_ctr_ps` koşulları kronolojik denetlenir; ilk aşılan metrik ve zamanı (gün/yıl) raporlanır (`0` eşiği ilgili kontrolü kapatır).

## API sözleşmesi (`POST /api/radiation`)

İstek alanları (`RadiationRequest`, tümü isteğe bağlı ve `Default`'lı):

| Alan | Varsayılan | Zorlanan sınır (HTTP 422) |
|---|---|---|
| `scintillator` | `"lyso"` | `lyso \| bgo \| pwo4 \| csi_tl \| nai_tl \| ej_200` |
| `particle` | `"neutron1mev"` | `neutron1mev \| proton \| gamma \| electron` |
| `steps` | 5 yıllık 10 adım (335 g ışınım @ 293 K + 30.25 g tavlama @ 353 K) | `1..=360` adım; `duration_days ∈ [0, 36500]` (toplam > 0), `flux_cm2_s ∈ [0, 1e15]`, `dose_rate_gy_s ∈ [0, 1e6]`, `t_k ∈ [50, 600]` |
| `substeps_per_step` | `6` | `1..=64`; `steps.len() * substeps_per_step ≤ 2000` |
| `alpha_ref`, `annealing_tau_ref_s`, `annealing_ea_ev` | `0.08`, `5e7 s`, `0.50 eV` (sentetik) | Sonlu, `≥ 0`; `E_a ∈ [0, 3]`, Arrhenius üssü `≤ 650` |
| `sigma_peak_per_gy`, `ly_loss_coeff_per_gy`, `band_width_nm` | `2e-5`, `3e-5`, `80 nm` (sentetik) | Sonlu, `≥ 0`; `σ_peak > 0` ise `band_width_nm > 0` |
| `crystal_path_cm`, `pristine_lce`, `pristine_energy_res_fwhm_pct`, `pristine_ctr_ps` | `2.0 cm`, `0.65`, `10.0 %`, `180 ps` | Pozitif sonlu; `pristine_lce ∈ [0.01, 1.0]` |
| `eol.{max_dcr_hz, min_lce_ratio, max_energy_res_fwhm_pct, max_ctr_ps}` | `1e6 Hz`, `0.50`, `15.0 %`, `270 ps` | Sonlu, `≥ 0`; `min_lce_ratio ∈ [0, 1]` |

Hata sözleşmesi diğer uçlarla aynıdır: bozuk JSON `400`, aralık dışı girdi `422` (`df_core::error_body`), panik yoktur.

## UI kullanımı (**Radyasyon & Yaşlanma** sekmesi)

- **Üst araç çubuğu:** Sintilatör, parçacık türü, SiPM/sintilatör hasar parametreleri, **Yaşlanma Hesapla**, **5 Yıl LYSO+SiPM** hazır senaryosu ve **CSV / PNG** dışa aktarma.
- **İkinci araç çubuğu:** Başlangıç (`LCE₀`, `FWHM₀`, `CTR₀`) ve ömür sonu (**EOL**) eşik kutuları.
- **Akı / Doz Zaman Profili Editörü:** Her satır `süre_gün, akı_[1/cm²·s], doz_hızı_[Gy/s], sıcaklık_K` biçimindedir (`#` yorum satırları yok sayılır). **+ Adım Ekle** ve **Profili Sıfırla** düğmeleriyle çok dönemli ışınım/tavlama döngüleri kurulabilir.
- **EOL Uyarı Şeridi & 4 Grafik:** Eşik aşıldığında ilk ihlal metriği ve zamanı kırmızı uyarı şeridinde gösterilir; 4 grafikte (`DCR(T_ref)`, `LCE/LY/PDE`, `FWHM`, `CTR`) EOL eşiği kesikli kırmızı çizgiyle çizilir.

## Doğrulama özeti (`w_radiation_aging`) ve bilinen sınırlar

- **Kütüphane katsayıları ÖLÇÜLMEDİ:** `df_radiation::scintillator::library::*` ve `SipmDamageModel::new` tüm hasar katsayılarını `0.0` (ÖLÇÜLMEDİ) olarak tutar. API ve `aging_5yr_lyso_sipm` örneğindeki varsayılan pozitif katsayılar yalnızca **sentetik senaryo** içindir; nicel mühendislik tahmini için ışınım kampanyası kalibrasyonu şarttır.
- **Gerçek veri durumu (`w_radiation_aging/result.json`, `all_pass: true`):**
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
  - `w2` (sintilatör `LY(D)/LY₀` ve `Δμ_ind`): **ÖLÇÜLMEDİ** — POKERCAL `#26` (Zenodo `6566804`) yalnız ışınım-öncesi karakterizasyon içerir; ışınım-sonrası açık sintilatör CSV'si kamuya açık değildir.
  - `w3` (5 yıllık yapısal/analitik senaryo): **PASS** (`w3a` DCR doygunluğu `2.06e-9`, `w3b/w3c` `1/√N` ölçekleme `0.0`, `w3d` `D_eff` kararlı durum `1.76e-7`, `w3e` 60 aylık monoton bozunma).
- **Fiziksel sınırlar:**
  - Tek aktif tavlama zaman sabiti (çok-bileşenli Moll/Hamburg tavlama toplamı veya ters tavlama / reverse annealing YOK).
  - SiPM `ΔV_bd` kayması sabit aşırı gerilim varsayımıyla ayrı raporlanır; dinamik bias geri beslemesi ve artan DCR kaynaklı darbe yığılması / taban çizgisi kayması otomatik olarak `CTR`/`FWHM` içine katılmaz (yalnız `1/√N_pe` foton istatistiği ölçeklenir).
  - Gama toplam iyonlaştırıcı doz (TID) oksit yükü hasarı SiPM modelinde kapsam dışıdır (`niel.gamma = 0.0`).
  - İndüklenen soğurma tek Gauss renk merkezi bandıdır; çok bantlı spektral soğurma veya yeniden ışıma modellenmez.
