# Sensör modeli (LOD-0): SiPM ve PMT

Sensör aşaması (`3_sensor`) her olay için sintilasyon fotonlarını, foto-elektronları, ateşlenen hücreleri ve
toplanan yükü örnekler. Parametreler bileşen dosyasından (`library/sensors/<id>/component.json` →
`parameters`) gelir; proje bunları `sensor.parameter_overrides` ile geçersiz kılabilir (kalibrasyon fit'lerinin
sonucu buraya yazılır). Simülasyonun kullandığı etkin değerler `report.json` → `sensor_operating_point`'tedir.

## Proje alanları (`sensor`)

| alan | anlamı |
|---|---|
| `component_id` | Sensör bileşeni (`sipm`, `pmt`, `semiconductor`) |
| `bias_v` | Besleme gerilimi [V] (ifade) |
| `optical_collection_eff` | Işık toplama verimi (0, 1] |
| `temperature_k` | Sensör sıcaklığı [K] (ifade); yoksa `electronics.temperature_k` |
| `parameter_overrides` | `{ "ad": "ifade" }`: bileşen parametresini ya da aşağıdaki isteğe bağlı parametreyi değiştirir. Bilinmeyen ad doğrulamada `sensor.parameter_overrides.<ad>` yoluyla reddedilir. |

```json
"sensor": {
  "component_id": "hamamatsu.s14160_3050hs",
  "bias_v": "V_bias",
  "temperature_k": "273.15 + 5",
  "parameter_overrides": { "crosstalk_prob": "0.05", "dcr_doubling_temperature_k": "8" }
}
```

## SiPM

| parametre | birim | etki |
|---|---|---|
| `num_microcells` | — | Sonlu hücre sayısı: n foto-elektronun dolu hücre sayısı (doygunluk), tam ortalama/varyans |
| `gain`, `gain_spread_sigma` | —, oran | Hücre başına yük; Gamma dağılımlı kazanç dalgalanması |
| `crosstalk_prob` | — | Optik çapraz konuşma: Borel–Tanner dallanma (ortalama n/(1−λ)) |
| `afterpulse_prob`, `afterpulse_charge_weight` | —, oran | Ateşlenen her birincil hücre için Binom; her afterpulse bir hücre yükünün bu kesri kadar |
| `dark_count_rate_kcps`, `integration_window_ns` | kcps, ns | Pencere başına Poisson karanlık sayım (ek birincil çığ); pencere varsayılanı 5·τ_fall |
| `breakdown_v`, `nominal_overvoltage_v` | V | Aşırı gerilim V_ov = V_bias − V_br(T); kazanç, crosstalk, afterpulse, DCR ∝ V_ov / V_ov,nom |
| `pde_saturation_voltage_v` | V | PDE ∝ 1 − exp(−V_ov / V_c) (nominal noktaya göre normalize) |
| `breakdown_temp_coeff_mv_per_k` | mV/K | V_br(T) = V_br + k·(T − T_ref) (S14160 veri sayfası: 34 mV/K) |
| `reference_temperature_k` | K | V_br ve DCR'nin verildiği sıcaklık (varsayılan 298.15) |
| `dcr_doubling_temperature_k` | K | DCR(T) = DCR · 2^((T − T_ref)/T_2); verilmezse DCR sıcaklıktan bağımsız |

Sıcaklık parametreleri yoksa model sıcaklıktan bağımsızdır; T = T_ref'te sonuçlar bit düzeyinde değişmez.
Doğrusal V_ov ölçeklemesi ve DCR katlanma sıcaklığı veri sayfasında olmayan varsayımlardır; kalibrasyon (EC)
bunları ölçümden fit eder.

## PMT

Her foto-elektronun yükü tek foto-elektron (SPE) dağılımından çekilir; n foto-elektronun toplamı tam olarak
n SPE çekiliminin toplamıdır (Binom ayrımı + iki Gamma).

| parametre | birim | etki |
|---|---|---|
| `gain` | — | Ortalama SPE kazancı (alt-yükseltilmiş bileşen dahil; ortalama yük her zaman gain·e) |
| `spe_resolution_sigma` | oran | Ana SPE tepesinin göreli genişliği (Polya/Gamma, şekil 1/σ²); varsayılan `gain_spread_sigma` |
| `underamplified_fraction` | — | Alt-yükseltilmiş foto-elektron oranı (ilk dinoda çarpmayan vb.), üstel yük dağılımı |
| `underamplified_mean_frac` | oran | Üstel bileşenin ortalaması / ana tepe yükü (varsayılan 0.2) |
| `dark_count_rate_kcps`, `integration_window_ns` | kcps, ns | Pencere başına Poisson karanlık foto-elektron (SPE yüklü) |
| `afterpulse_prob`, `afterpulse_charge_weight` | —, oran | Foto-elektron başına Binom; her biri ana tepe yükünün bu katı (varsayılan 1) |
| `dcr_doubling_temperature_k`, `reference_temperature_k` | K | DCR(T), SiPM'deki gibi |

Çalışma noktası `spe_peak_to_valley` (SPE spektrumunun tepe/vadi oranı, pedestal olmadan; alt-yükseltilmiş
bileşen yoksa vadi boş → `null`) ve `underamplified_fraction` verir. Yüksek gerilim kazanç ölçeklemesi
`pmt_hv_gain_scale` ile `(V/V₀)^β` biçiminde uygulanır (varsayılan `β = 8.1063`, `V₀ = 1000 V`, üs `[1, 15]`
aralığına kırpılır; `|V| < 100 V` altında ölçek `1`'e düşer). `β` yalnız NNVT N2014 `780–980 V` verisine
kalibredir; başka PMT modelleri için **ÖLÇÜLMEDİ**. Hücre/crosstalk terimleri PMT'ye uygulanmaz. İsteğe bağlı
terimler sıfırken model eski Gamma modeliyle bit düzeyinde aynıdır. Geçiş süresi yayılımı (TTS) zamanlama
modelindedir.

## Zamanlama

Aşama `6_timing` seçilen olaylar için (varsayılan: fotopik ortalaması ± 2σ, en çok 2000 olay) foto-elektron
zamanlarını ve ön yükselteç çıkışını örnekler, her olaya leading-edge (LE) ve sabit kesir (CFD) zaman damgası
verir.

- Foto-elektron zamanı: t = Exp(τ_rise) + Exp(τ_decay) (sintilatör `rise_time_ns`, `decay_time_ns`; bi-üstel
  ışıma) + Gauss geçiş süresi yayılımı σ (sensör `transit_time_spread_ns`: PMT için TTS, SiPM için SPTR).
- Her foto-elektron, olayın foto-elektron başına ortalama yükünü taşıyan bi-üstel akım darbesi (sensör
  `tau_rise_ns`, `tau_fall_ns`) ekler; TIA davranışsal elektronikteki tek kutuplu alçak geçiren (`R_f`, bant
  genişliği) ve aynı rms'li bant sınırlı Gauss gürültü.
- LE: eşiğin ilk aşıldığı an (doğrusal ara değer); varsayılan eşik max(5σ_gürültü, 2 tek-pe genliği).
  CFD: darbe tepesinin `cfd_fraction` kesrinin ilk aşıldığı an (sayısal, tepe-kesri yöntemi).
- Yayılım: 5σ kırpmalı standart sapma; FWHM = 2.3548σ (Gauss yaklaşımı); CTR = √2·FWHM (iki özdeş, bağımsız
  dedektör).
- Modellenmeyen: kristalde optik geçiş yayılımı (etkileşim derinliği), zaman penceresindeki karanlık sayım ve
  crosstalk, SPICE elektroniği (zamanlama her zaman davranışsal zincirle).

Proje ayarları (`study.timing`):

| alan | varsayılan | anlamı |
|---|---|---|
| `enabled` | `true` | Aşamayı kapatınca `report.timing` boş |
| `le_threshold_mv` | otomatik | LE eşiği [mV] |
| `cfd_fraction` | 0.2 | CFD kesri (0, 1) |
| `max_events` | 2000 | Zamanlanan en çok olay (1–100000) |
| `photopeak_only` | `true` | Yalnız fotopik olayları |
| `dt_ns` | 0.01 | Örnekleme adımı [ns] |

Kütüphanedeki LYSO bileşeninde `rise_time_ns`, sensörlerde `transit_time_spread_ns` yoktur (0 kabul edilir →
zaman çözünürlüğü iyimser); doğrulanmış kaynakla eklenene ya da EC'de fit edilene kadar sonuçlar üst sınır değil,
alt sınırdır. Örnek proje (LOD-0, 50 Ω, 150 MHz): LE σ ≈ 58 ps, CTR ≈ 193 ps FWHM; CFD (%20, yavaş darbe
tepesine göre) ≈ 834 ps.

## Kalibrasyon ayarı: `light_yield_scale`

İsteğe bağlı sensör parametresi (varsayılan 1, `sensor.parameter_overrides` ile verilir): algılama olasılığını
(ışık toplama × spektral ağırlıklı PDE) çarpar. Bir darbe yüksekliği spektrumu ışık verimi, ışık toplama ve PDE'yi
ayıramaz; spektrum fit'i yalnız bu çarpımı belirler ve sonucu bu parametreyle önerir. Taşıma önbelleği
yeniden kullanılır (yalnız sensör ve sonraki aşamalar yeniden hesaplanır).

## Çalışan örnekler ve benchmark durumu

- **Örnekler:**
  - SiPM + LYSO + TIA + CTR: `df-studio run examples/lyso_sipm_tia.dfproj.json --lod 0 --spice behavioral`
  - PMT (NNVT N2014) + BGO Cs-137: `df-studio run examples/bgo_n2014_cs137.dfproj.json --lod 0 --spice behavioral`
  - Çalıştırılabilir sınır testi: `cargo test -p df-orchestrator --test motor_sinirlari` (`ex:sipm`, `ex:pmt`)
- Doğrulama sonuçları yakında yayımlanacak doğrulama makalesinde raporlanacaktır.
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
  - `d_cs137_resolution` (**PASS**): `#5` N2014 PMT + BGO Cs-137 Fresnel/TIR optik toplama (`LCE = 0.30`, BGO `n = 2.15`, PTFE, silikon gres `n = 1.465`) LOD-0 `%15.50` vs ölçüm `%15.3 ± 0.1` (`Δ = +0.20 pp ≤ 1.0 pp` **PASS**; ilk `LCE = 0.65` koşusu `%10.97`, `Δ = −4.33 pp` FAIL kaydı `result.json` içinde korundu).
  - `e_ctr_lyso` (**PASS**): Eşlik eden CC-BY-4.0 makale `Zenodo 21915346` (`doi:10.26565/2312-4334-2025-4-71`, Yakymenko et al. 2025) ile 5/5 düzenek alanı doğrulandı (`2×2×3 mm³` LYSO:Ce + Broadcom `AFBR-S4N44P014M` @ 39 V, 293.15 K): LOD-0 (`examples/lyso_2x2x3_afbr_ctr.dfproj.json`) LE **229.1 ps** (`+0.99 %`), CFD **235.4 ps** (`+3.76 % ≤ %15`) vs ölçülen **226.86 ps** (`#4` ham Zenodo 21915527 tek başına `excluded`/`qualitative` ve `14.09 ps` darbe üreteci tabanı korundu; `scint.lyso_ce` `rise_time_ns = 0.070 ns`).
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
